//! Dossier simulé d'une tâche (port de `harness/mockFiles.ts`), pour `harness_list_dir` et
//! `harness_read_file` du mock : les fichiers du dépôt simulé (ceux que la tâche a changés portent
//! leurs lignes du diff), quelques fichiers ordinaires, un binaire et des dossiers ignorés. Mêmes
//! règles que termorcharness (files.rs, explorer.rs) : rien hors du dossier, jamais `.git`.

use std::collections::BTreeMap;

use indexmap::IndexMap;
use inser_core::tr_format;

use crate::harness::contract::{Changes, DirEntry, DirEntryKind, TaskDir, TaskFile};

/// Un fichier simulé : son texte, ou `None` pour un binaire.
pub type MockFile = Option<String>;

const MAX_ENTRIES: usize = 2000;
/// Dossiers écartés par le `.gitignore` simulé.
const IGNORED: [&str; 4] = ["node_modules", "dist", "target", "__pycache__"];

fn filler(path: &str, i: i64) -> String {
    let ext = path.rsplit_once('.').map(|(_, e)| e.to_lowercase()).unwrap_or_else(|| path.to_lowercase());
    let mark = match ext.as_str() {
        "py" | "toml" => "#",
        "md" => "",
        _ => "//",
    };
    match ext.as_str() {
        "md" => {
            if i % 4 == 0 {
                tr_format!("## Section {}", "## Partie {}", i / 4 + 1)
            } else {
                tr_format!("Line {i}.", "Texte de la ligne {i}.")
            }
        }
        "py" => {
            if i % 5 == 0 { format!("def etape_{i}(valeur):") } else { tr_format!("    {mark} step {i}", "    {mark} étape {i}") }
        }
        "rs" => {
            if i % 5 == 0 { format!("fn etape_{i}(valeur: u32) -> u32 {{") } else { tr_format!("    {mark} step {i}", "    {mark} étape {i}") }
        }
        _ => {
            if i % 5 == 0 { format!("export function etape{i}(valeur: number) {{") } else { tr_format!("  {mark} step {i}", "  {mark} étape {i}") }
        }
    }
}

/// Le texte d'un fichier : du remplissage, et les lignes du nouveau côté de son diff à leur numéro.
fn content_of(path: &str, changes: &Changes) -> String {
    let mut written: BTreeMap<i64, String> = BTreeMap::new();
    if let Some(change) = changes.files.iter().find(|f| f.path == path) {
        for line in &change.lines {
            if let Some(b) = line.b {
                written.insert(b, line.text.clone());
            }
        }
    }
    let last = written.keys().copied().max().unwrap_or(0).max(80) + 6;
    let mut lines = Vec::new();
    for i in 1..=last {
        lines.push(written.get(&i).cloned().unwrap_or_else(|| filler(path, i)));
    }
    format!("{}\n", lines.join("\n"))
}

/// Les fichiers du dossier de la tâche, par chemin relatif.
pub fn mock_folder(repo_files: &[String], changes: &Changes, name: &str) -> IndexMap<String, MockFile> {
    let mut files = IndexMap::new();
    let mut paths: Vec<String> = Vec::new();
    for p in repo_files.iter().chain(changes.files.iter().map(|f| &f.path)) {
        if !paths.contains(p) {
            paths.push(p.clone());
        }
    }
    for path in paths {
        let text = content_of(&path, changes);
        files.insert(path, Some(text));
    }
    files.insert(
        "README.md".into(),
        Some(tr_format!(
            "# {name}\n\nDemo project for the simulated harness.\n\n## Run\n\nSee `package.json`.\n",
            "# {name}\n\nProjet de démonstration du harness simulé.\n\n## Lancer\n\nVoir `package.json`.\n"
        )),
    );
    files.insert(".gitignore".into(), Some(format!("{}\n", IGNORED.map(|d| format!("{d}/")).join("\n"))));
    files.insert("assets/logo.png".into(), None);
    files.insert(
        "node_modules/zustand/package.json".into(),
        Some("{\n  \"name\": \"zustand\",\n  \"version\": \"5.1.0\"\n}\n".into()),
    );
    files.insert("dist/index.js".into(), Some("console.log(\"construit\");\n".into()));
    files
}

fn slashes(path: &str) -> String {
    path.replace('\\', "/")
}

fn is_absolute(path: &str) -> bool {
    let b = path.as_bytes();
    path.starts_with('/') || (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':')
}

/// files.rs `relative_path` puis explorer.rs `folder_path` : le chemin relatif demandé, ou le refus.
fn relative(asked: &str, roots: &[String]) -> Result<String, String> {
    let outside = || format!("{asked} est hors du dossier de la tâche");
    let mut path = slashes(asked);
    if !is_absolute(&path) {
        while let Some(rest) = path.strip_prefix("./") {
            path = rest.to_string();
        }
    } else {
        let lower = path.to_lowercase();
        let root = roots
            .iter()
            .map(|r| slashes(r).trim_end_matches('/').to_string())
            .find(|r| lower.starts_with(&format!("{}/", r.to_lowercase())) || lower == r.to_lowercase())
            .ok_or_else(outside)?;
        path = path.get(root.len() + 1..).unwrap_or_default().to_string();
    }
    let path = path.trim_end_matches('/').to_string();
    if path.is_empty() {
        return Ok(String::new());
    }
    let parts: Vec<&str> = path.split('/').collect();
    if parts.iter().any(|p| p.is_empty() || *p == "." || *p == "..") {
        return Err(outside());
    }
    if parts.iter().any(|p| p.eq_ignore_ascii_case(".git")) {
        return Err("le dossier .git ne s’affiche pas".into());
    }
    Ok(path)
}

fn ignored(path: &str) -> bool {
    IGNORED.contains(&path.split('/').next().unwrap_or_default())
}

/// `harness_list_dir` sur le dossier simulé.
pub fn list_mock_dir(files: &IndexMap<String, MockFile>, roots: &[String], asked: &str) -> Result<TaskDir, String> {
    let path = relative(asked, roots)?;
    let prefix = if path.is_empty() { String::new() } else { format!("{path}/") };
    let mut found: IndexMap<String, DirEntry> = IndexMap::new();
    for file in files.keys() {
        let Some(rest) = file.strip_prefix(&prefix) else { continue };
        let mut parts = rest.split('/');
        let name = parts.next().unwrap_or_default().to_string();
        let deeper = parts.next().is_some();
        let child = format!("{prefix}{name}");
        if !found.contains_key(&name) {
            let entry = DirEntry {
                name: name.clone(),
                ignored: ignored(&child),
                path: child,
                kind: if deeper { DirEntryKind::Dir } else { DirEntryKind::File },
            };
            found.insert(name, entry);
        }
    }
    if !path.is_empty() && found.is_empty() {
        if files.contains_key(&path) {
            return Err(format!("{path} n’est pas un dossier"));
        }
        return Err(format!("{path} n’existe pas dans le dossier de la tâche"));
    }
    let mut entries: Vec<DirEntry> = found.into_values().collect();
    entries.sort_by(|a, b| {
        (a.kind != DirEntryKind::Dir)
            .cmp(&(b.kind != DirEntryKind::Dir))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    let truncated = entries.len() > MAX_ENTRIES;
    entries.truncate(MAX_ENTRIES);
    Ok(TaskDir { path, entries, truncated })
}

/// `harness_read_file` sur le dossier simulé.
pub fn read_mock_file(files: &IndexMap<String, MockFile>, roots: &[String], asked: &str) -> Result<TaskFile, String> {
    let path = relative(asked, roots)?;
    match files.get(&path).filter(|_| !path.is_empty()) {
        Some(content) => Ok(TaskFile {
            path: path.clone(),
            content: content.clone().unwrap_or_default(),
            binary: content.is_none(),
            truncated: false,
        }),
        None => {
            if files.keys().any(|f| f.starts_with(&format!("{path}/"))) {
                return Err(format!("{path} : c’est un dossier"));
            }
            Err(format!("{} n’existe pas dans le dossier de la tâche", if path.is_empty() { asked } else { &path }))
        }
    }
}
