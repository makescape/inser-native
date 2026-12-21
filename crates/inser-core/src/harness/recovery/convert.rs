//! Conversions vérifiées sur les deux copies du profil 0.2.23. SQLite s'ouvre
//! uniquement dans la préparation privée, y compris pour rejouer son WAL.
use super::{JOURNAL, related};
use crate::i18n::tr;
use rusqlite::{Connection, OpenFlags, params};
use serde_json::{Map, Value, json};
use std::fs;
use std::path::Path;

fn incompatible() -> String {
    tr(
        "This profile needs an Orcharness conversion tool. Only 0.2.23 Codex folder sessions with a private repository can be copied. The original is unchanged.",
        "Ce profil nécessite un outil de conversion Orcharness. Seules les sessions Codex 0.2.23 en dossier avec dépôt privé peuvent être copiées. L'original est intact.",
    ).into()
}

fn unreadable() -> String {
    tr(
        "The copied journal could not be verified. Close termorcharness and try again. Nothing was activated.",
        "Le journal copié n'a pas pu être vérifié. Ferme termorcharness et réessaie. Rien n'a été activé.",
    ).into()
}

pub(super) fn prepare(copy: &Path, source: &Path, destination: &Path) -> Result<Vec<String>, String> {
    let owner = copy.join(".termorcharness-data-owner");
    if !fs::metadata(&owner).is_ok_and(|m| m.is_file() && m.len() == 33)
        || fs::read(owner).as_deref().ok() != Some(b"termorcharness data directory v1\n")
    {
        return Err(incompatible());
    }
    let mut db = Connection::open_with_flags(copy.join(JOURNAL), OpenFlags::SQLITE_OPEN_READ_WRITE)
        .map_err(|_| unreadable())?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA synchronous=FULL;").map_err(|_| unreadable())?;
    let tx = db.transaction().map_err(|_| unreadable())?;
    let version = tx.query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0)).map_err(|_| unreadable())?;
    let table = tx.query_row(
        "SELECT count(*) FROM sqlite_master WHERE (type='table' AND name='events') OR type='trigger'",
        [], |row| row.get::<_, i64>(0),
    ).map_err(|_| unreadable())?;
    if version != 1 || table != 1 {
        return Err(incompatible());
    }
    let mut ids = std::collections::BTreeSet::new();
    let mut changes = Vec::new();
    {
        let mut select = tx.prepare("SELECT seq, task_id, payload FROM events WHERE kind='task.created' ORDER BY seq")
            .map_err(|_| unreadable())?;
        let rows = select.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))
            .map_err(|_| unreadable())?;
        for row in rows {
            let (seq, task, text) = row.map_err(|_| unreadable())?;
            if task.is_empty() || !ids.insert(task) {
                return Err(incompatible());
            }
            let mut payload: Value = serde_json::from_str(&text).map_err(|_| unreadable())?;
            relocate(&mut payload, copy, source, destination)?;
            changes.push((seq, payload.to_string()));
        }
    }
    if ids.is_empty() {
        return Err(incompatible());
    }
    for (seq, text) in changes {
        let n = tx.execute("UPDATE events SET payload=?1 WHERE seq=?2 AND kind='task.created'", params![text, seq])
            .map_err(|_| unreadable())?;
        if n != 1 {
            return Err(unreadable());
        }
    }
    let check = tx.query_row("PRAGMA integrity_check(1)", [], |r| r.get::<_, String>(0)).map_err(|_| unreadable())?;
    if check != "ok" {
        return Err(unreadable());
    }
    tx.commit().map_err(|_| unreadable())?;
    db.close().map_err(|_| unreadable())?;
    translate_mcp(&copy.join("mcp.json"))?;
    Ok(ids.into_iter().collect())
}

fn relocate(v: &mut Value, copy: &Path, source: &Path, destination: &Path) -> Result<(), String> {
    if v["termorcharnessVersion"] != "0.2.23" || v["instance"] != "codex" || v["inPlace"] != true
        || !v["commonDir"].is_null() || v["worktree"] != v["repo"]
    {
        return Err(incompatible());
    }
    let repo = Path::new(v["repo"].as_str().ok_or_else(incompatible)?);
    if !repo.is_absolute() || repo.components().any(|c| c == std::path::Component::ParentDir)
        || related(repo, source)? || related(repo, destination)?
    {
        return Err(incompatible());
    }
    // Une reprise réutilise gitDir pour écrire des checkpoints. Le répertoire est
    // privé pour un simple dossier, mais un worktree exigerait aussi de modifier
    // son dépôt extérieur. Le nom final doit déjà être écrit avant le renommage.
    let git = Path::new(v["gitDir"].as_str().ok_or_else(incompatible)?);
    let rel = git.strip_prefix(source).or_else(|_| {
        let canonical = source.canonicalize().map_err(|_| incompatible())?;
        git.strip_prefix(canonical).map_err(|_| incompatible())
    })?;
    let name = rel.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_prefix("folder-")).ok_or_else(incompatible)?;
    if rel.parent() != Some(Path::new("repos")) || name.len() != 16 || !name.bytes().all(|b| b.is_ascii_hexdigit())
        || !copy.join(rel).join("HEAD").is_file()
    {
        return Err(incompatible());
    }
    v["gitDir"] = Value::String(destination.join(rel).to_str().ok_or_else(incompatible)?.to_owned());
    Ok(())
}

fn mcp_error() -> String {
    tr(
        "mcp.json needs an Orcharness conversion tool. Only simple, disabled local declarations can be translated without changing access. Nothing was activated.",
        "mcp.json nécessite un outil de conversion Orcharness. Seuls les serveurs locaux simples et désactivés sont convertibles sans changer les accès. Rien n'a été activé.",
    ).into()
}

fn translate_mcp(path: &Path) -> Result<(), String> {
    match fs::metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Ok(m) if m.is_file() && m.len() <= 1024 * 1024 => {}
        _ => return Err(mcp_error()),
    }
    let mut doc: Map<String, Value> = serde_json::from_slice(&fs::read(path).map_err(|_| mcp_error())?).map_err(|_| mcp_error())?;
    let Some(legacy) = doc.remove("mcpServers") else {
        return if doc.is_empty() || doc.get("mcp").and_then(|m| m.get("servers")).is_some_and(Value::is_object) {
            Ok(())
        } else {
            Err(mcp_error())
        };
    };
    if doc.contains_key("mcp") {
        return Err(mcp_error());
    }
    let mut servers = Map::new();
    for (key, entry) in legacy.as_object().ok_or_else(mcp_error)? {
        let fields = entry.as_object().ok_or_else(mcp_error)?;
        if entry["disabled"] != true
            || fields.keys().any(|k| !matches!(k.as_str(), "type" | "command" | "args" | "disabled"))
            || fields.get("type").is_some_and(|x| x != "stdio")
        {
            return Err(mcp_error());
        }
        let mut command = vec![entry["command"].as_str().filter(|s| !s.trim().is_empty()).ok_or_else(mcp_error)?];
        if let Some(args) = fields.get("args") {
            for arg in args.as_array().ok_or_else(mcp_error)? {
                command.push(arg.as_str().ok_or_else(mcp_error)?);
            }
        }
        if command.iter().any(|arg| arg.contains(['{', '}', '\0'])) {
            return Err(mcp_error());
        }
        servers.insert(key.clone(), json!({"type":"local","command":command,"disabled":true}));
    }
    doc.insert("mcp".into(), json!({"servers":servers}));
    fs::write(path, serde_json::to_vec_pretty(&doc).map_err(|_| mcp_error())?).map_err(|_| mcp_error())
}
