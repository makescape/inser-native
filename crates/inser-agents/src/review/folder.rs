//! Le dossier où ouvrir le terminal d'une session (port de `review/folder.ts`, lot 4, AC-4.2).
//! Le worktree n'est pas dans la tâche : il se lit au journal (`task.created`, champ `worktree`,
//! aussi dans une charge coupée au-delà de 4 Kio). Sinon il se déduit : session sur place ou sans
//! projet, le dossier de la tâche (`repo`) ; worktree, `<données du harness>/worktrees/<tâche>`.
//! Rien de sûr : introuvable, jamais un autre dossier. Pur.

use inser_core::i18n::tr;

use regex::Regex;
use serde_json::{Map, Value};

use crate::harness::{JournalEvent, Placement};

/// Le dossier du terminal, ou pourquoi il est introuvable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalFolder {
    Folder(String),
    Error(String),
}

/// Un champ texte ou booléen d'une charge du journal, même coupée (`{ truncated }`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Field {
    Text(String),
    Flag(bool),
}

/// Lit `name` dans la charge, ou dans son texte coupé ; `None` : absent ou illisible.
pub fn field(payload: &Map<String, Value>, name: &str) -> Option<Field> {
    match payload.get(name) {
        Some(Value::String(s)) => return Some(Field::Text(s.clone())),
        Some(Value::Bool(b)) => return Some(Field::Flag(*b)),
        _ => {}
    }
    let cut = payload.get("truncated")?.as_str()?;
    let key = regex::escape(name);
    let text = Regex::new(&format!(r#""{key}":("(?:[^"\\]|\\.)*")"#)).ok()?;
    if let Some(m) = text.captures(cut) {
        return serde_json::from_str::<String>(&m[1]).ok().map(Field::Text);
    }
    let flag = Regex::new(&format!(r#""{key}":(true|false)"#)).ok()?;
    flag.captures(cut).map(|m| Field::Flag(&m[1] == "true"))
}

/// Le champ texte `name` (même coupé) ; `None` sinon.
pub fn text_field(payload: &Map<String, Value>, name: &str) -> Option<String> {
    match field(payload, name) {
        Some(Field::Text(s)) => Some(s),
        _ => None,
    }
}

/// Le champ booléen `name` (même coupé) ; `None` sinon.
pub fn flag_field(payload: &Map<String, Value>, name: &str) -> Option<bool> {
    match field(payload, name) {
        Some(Field::Flag(b)) => Some(b),
        _ => None,
    }
}

/// Le séparateur du chemin du harness : `\` s'il en contient, sinon `/`.
fn join(dir: &str, parts: &[&str]) -> String {
    let sep = if dir.contains('\\') { "\\" } else { "/" };
    let mut out = vec![dir.trim_end_matches(['\\', '/']).to_string()];
    out.extend(parts.iter().map(|p| p.to_string()));
    out.join(sep)
}

/// `created` : l'événement `task.created` de la tâche (ou `None`) ; `placement` : celui connu de
/// la fenêtre ; `data_dir` : celui de `harness_status`.
pub fn terminal_folder(
    task_id: &str,
    repo: &str,
    created: Option<&JournalEvent>,
    placement: Option<Placement>,
    data_dir: Option<&str>,
) -> TerminalFolder {
    let empty = Map::new();
    let payload = created.map_or(&empty, |c| &c.payload);
    if let Some(Field::Text(worktree)) = field(payload, "worktree")
        && !worktree.is_empty()
    {
        return TerminalFolder::Folder(worktree);
    }
    let in_place = flag_field(payload, "inPlace");
    if in_place == Some(true) || (in_place.is_none() && placement == Some(Placement::Folder)) {
        return if repo.is_empty() {
            TerminalFolder::Error(
                tr(
                    "Session folder not found. The session does not specify a folder.",
                    "dossier de la session introuvable : la session ne nomme pas son dossier",
                )
                .into(),
            )
        } else {
            TerminalFolder::Folder(repo.into())
        };
    }
    if in_place == Some(false) || placement == Some(Placement::Worktree) {
        return match data_dir {
            Some(dir) => TerminalFolder::Folder(join(dir, &["worktrees", task_id])),
            None => TerminalFolder::Error(
                tr(
                    "Session worktree not found in the log or the harness data folder.",
                    "worktree de la session introuvable : ni le journal ni le dossier de données du harness ne le donnent",
                )
                .into(),
            ),
        };
    }
    // Placement inconnu : une session sans projet a son dossier dans les données du harness.
    if let Some(dir) = data_dir {
        let sessions = join(dir, &["sessions"]).replace('\\', "/").to_lowercase();
        if repo.replace('\\', "/").to_lowercase().starts_with(&format!("{sessions}/")) {
            return TerminalFolder::Folder(repo.into());
        }
    }
    TerminalFolder::Error(
        tr(
            "Session folder not found. The log does not specify one.",
            "dossier de la session introuvable : le journal ne dit pas où elle travaille",
        )
        .into(),
    )
}

/// Un nom de branche Git sûr à montrer et à chercher (règles de `git check-ref-format
/// --branch`) : ni espace ni caractère de contrôle, ni `~^:?*[\`, `..`, `@{`, `//`, ni `-` au
/// début, ni `/`, `.` ou `.lock` à la fin ; ni `HEAD` ni `@`.
fn valid_branch(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && name != "HEAD"
        && name != "@"
        && !name.starts_with(['-', '/', '.'])
        && !name.ends_with(['/', '.'])
        && !name.ends_with(".lock")
        && !name.contains("..")
        && !name.contains("@{")
        && !name.contains("//")
        && !name.contains("/.")
        && !name.chars().any(|c| c.is_whitespace() || c.is_control() || matches!(c, '~' | '^' | ':' | '?' | '*' | '[' | '\\'))
}

/// US75 · La branche d'où vient le worktree de la session : le champ `branch` **de premier
/// niveau** de son `task.created`, seulement pour cette tâche, un worktree du harness nommé au
/// journal (`worktree`, `inPlace: false`) et ouvert dans ce même dossier (`folder`). Jamais lue
/// dans une charge coupée ni déduite d'ailleurs : rien de sûr, `None`.
pub fn origin_branch(task_id: &str, created: Option<&JournalEvent>, folder: &str) -> Option<String> {
    let created = created.filter(|c| c.kind == "task.created" && c.task_id == task_id)?;
    let payload = &created.payload;
    let worktree = payload.get("worktree")?.as_str()?;
    if worktree.is_empty() || worktree != folder || payload.get("inPlace")?.as_bool()? {
        return None;
    }
    let branch = payload.get("branch")?.as_str()?;
    valid_branch(branch).then(|| branch.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// US75 · la branche d'origine ne vient que du `task.created` de premier niveau de la tâche,
    /// d'un worktree identifié et ouvert ; tout le reste ne donne rien.
    #[test]
    fn branche_d_origine_seulement_du_premier_niveau_d_un_worktree_identifie() {
        const WT: &str = "/donnees/orcharness/worktrees/desk-1";
        // Charge relevée sous Kernel 0.6.1 (relevé fr2 du lot 03), chemins remplacés.
        let real = created(json!({"repo": "/p/recette-wt", "worktree": WT, "inPlace": false, "branch": "suivi-worktree", "base": "d03e4de"}));
        assert_eq!(origin_branch(ID, Some(&real), WT).as_deref(), Some("suivi-worktree"));
        assert_eq!(origin_branch(ID, Some(&created(json!({"worktree": WT, "inPlace": false, "branch": "correctif/écran"}))), WT).as_deref(), Some("correctif/écran"));
        // Autre tâche, autre événement, autre dossier ouvert.
        let mut other = real.clone();
        other.task_id = "desk-autre".into();
        assert_eq!(origin_branch(ID, Some(&other), WT), None);
        let mut kind = real.clone();
        kind.kind = "task.changes_published".into();
        assert_eq!(origin_branch(ID, Some(&kind), WT), None);
        assert_eq!(origin_branch(ID, Some(&real), "/p/recette-wt"), None);
        assert_eq!(origin_branch(ID, None, WT), None);
        // Sur place, placement inconnu, worktree absent ou vide.
        for payload in [
            json!({"worktree": WT, "inPlace": true, "branch": "b"}),
            json!({"worktree": WT, "branch": "b"}),
            json!({"worktree": WT, "inPlace": "false", "branch": "b"}),
            json!({"inPlace": false, "branch": "b"}),
            json!({"worktree": "", "inPlace": false, "branch": "b"}),
        ] {
            assert_eq!(origin_branch(ID, Some(&created(payload.clone())), WT), None, "{payload}");
        }
        // Charge coupée : jamais d'expression régulière, même si le texte nomme une branche.
        let cut = created(json!({"truncated": format!("{{\"worktree\":\"{WT}\",\"inPlace\":false,\"branch\":\"suivi\",\"system\":\"…")}));
        assert_eq!(origin_branch(ID, Some(&cut), WT), None);
        // Branche imbriquée, absente, vide, non textuelle ou illisible pour Git.
        for branch in [json!(null), json!(""), json!(3), json!("HEAD"), json!("-x"), json!("a..b"), json!("a@{1}"), json!("a b"), json!("a:b"), json!("a.lock"), json!("a/"), json!("x\u{7}")] {
            let payload = json!({"worktree": WT, "inPlace": false, "branch": branch});
            assert_eq!(origin_branch(ID, Some(&created(payload)), WT), None, "{branch}");
        }
        let nested = created(json!({"worktree": WT, "inPlace": false, "worker": {"branch": "b"}}));
        assert_eq!(origin_branch(ID, Some(&nested), WT), None);
    }

    const ID: &str = "desk-1795942800000-abc123";
    const REPO: &str = "C:\\Projets\\inser";
    const DATA: &str = "C:\\Users\\kev\\.termorcharness\\data";

    fn created(payload: Value) -> JournalEvent {
        JournalEvent { seq: 1, ts_ms: 0, task_id: ID.into(), turn: None, kind: "task.created".into(), payload: payload.as_object().cloned().unwrap_or_default() }
    }

    fn folder(s: &str) -> TerminalFolder {
        TerminalFolder::Folder(s.into())
    }

    /// « le worktree du journal d'abord, même dans une charge coupée »
    #[test]
    fn worktree_du_journal_d_abord() {
        assert_eq!(terminal_folder(ID, REPO, Some(&created(json!({"worktree": "D:\\wt\\a", "inPlace": false}))), None, Some(DATA)), folder("D:\\wt\\a"));
        let cut = created(json!({"truncated": "{\"repo\":\"C:\\\\Projets\\\\inser\",\"worktree\":\"D:\\\\wt\\\\b\",\"system\":\"…"}));
        assert_eq!(terminal_folder(ID, REPO, Some(&cut), None, None), folder("D:\\wt\\b"));
    }

    /// « sans worktree au journal : sur place, le projet ; en worktree, le dossier de données »
    #[test]
    fn sans_worktree_au_journal() {
        assert_eq!(terminal_folder(ID, REPO, Some(&created(json!({"inPlace": true}))), None, None), folder(REPO));
        assert_eq!(terminal_folder(ID, REPO, None, Some(Placement::Folder), None), folder(REPO));
        assert_eq!(terminal_folder(ID, REPO, Some(&created(json!({"inPlace": false}))), None, Some(DATA)), folder(&format!("{DATA}\\worktrees\\{ID}")));
        assert_eq!(terminal_folder(ID, REPO, None, Some(Placement::Worktree), Some("/data/")), folder(&format!("/data/worktrees/{ID}")));
        let cut = created(json!({"truncated": "{\"repo\":\"x\",\"inPlace\":true,\"system\":\"…"}));
        assert_eq!(terminal_folder(ID, REPO, Some(&cut), Some(Placement::Worktree), Some(DATA)), folder(REPO));
    }

    /// « sans projet : le dossier de la session ; rien de sûr : introuvable »
    #[test]
    fn sans_projet() {
        let own = format!("{DATA}\\sessions\\{ID}");
        assert_eq!(terminal_folder(ID, &own, None, None, Some(DATA)), folder(&own));
        assert!(matches!(terminal_folder(ID, REPO, None, None, Some(DATA)), TerminalFolder::Error(_)));
        assert!(matches!(terminal_folder(ID, REPO, None, Some(Placement::Worktree), None), TerminalFolder::Error(_)));
    }
}
