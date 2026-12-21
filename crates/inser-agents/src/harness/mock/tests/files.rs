//! Port de `harness/mockFiles.test.ts` : `harness_list_dir` et `harness_read_file` du mock.

use serde_json::json;

use super::*;

const TASK: &str = "desk-1795942800000-abc123";

fn task(placement: &str) -> Fixture {
    let f = fresh(7);
    f.start_with(json!({ "consigne": "Corrige le filtre.", "taskId": TASK, "placement": placement })).unwrap();
    f.settle();
    f
}

fn list(f: &Fixture, path: &str) -> Result<TaskDir, String> {
    b(f.client.list_dir(TaskPathCall { task_id: TASK.into(), path: path.into() }))
}

fn read(f: &Fixture, path: &str) -> Result<TaskFile, String> {
    b(f.client.read_file(TaskPathCall { task_id: TASK.into(), path: path.into() }))
}

fn created(f: &Fixture) -> serde_json::Map<String, serde_json::Value> {
    let events: Vec<crate::harness::client::JournalEvent> =
        serde_json::from_value(f.call("harness_journal", json!({ "limit": 1, "kind": "task.created", "taskId": TASK })).unwrap()).unwrap();
    events[0].payload.clone()
}

// « liste : dossiers d'abord, puis par nom ; ignorés marqués ; sous-dossier »
#[test]
fn liste_dossiers_d_abord() {
    let f = task("worktree");
    let root = list(&f, "").unwrap();
    assert_eq!(root.path, "");
    let names: Vec<String> = root
        .entries
        .iter()
        .map(|e| format!("{}:{}{}", if e.kind == DirEntryKind::Dir { "dir" } else { "file" }, e.name, if e.ignored { " (ignoré)" } else { "" }))
        .collect();
    assert_eq!(names[..2], ["dir:assets", "dir:dist (ignoré)"]);
    assert!(names.iter().any(|i| i == "dir:node_modules (ignoré)"));
    assert!(names.iter().any(|i| i == "file:README.md"));
    let first_file = names.iter().position(|n| n.starts_with("file:")).unwrap();
    let last_dir = names.iter().rposition(|n| n.starts_with("dir:")).unwrap();
    assert!(first_file > last_dir);
    let src = list(&f, "src/features").unwrap();
    assert_eq!(src.entries.iter().map(|e| e.path.as_str()).collect::<Vec<_>>(), ["src/features/agents"]);
    assert!(!root.truncated);
}

// « lecture : texte, binaire sans contenu ; chemin absolu dans le worktree ou le dépôt »
#[test]
fn lecture_texte_binaire_et_chemin_absolu() {
    let f = task("worktree");
    let readme = read(&f, "./README.md").unwrap();
    assert_eq!((readme.path.as_str(), readme.binary, readme.truncated), ("README.md", false, false));
    assert!(readme.content.contains("# inser"));
    assert!(readme.content.contains("Demo project for the simulated harness."));
    inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
        assert!(read(&f, "README.md").unwrap().content.contains("Projet de démonstration du harness simulé."));
    });
    assert_eq!(read(&f, "assets/logo.png").unwrap(), TaskFile { path: "assets/logo.png".into(), content: String::new(), binary: true, truncated: false });
    // Le fichier changé porte les lignes du diff à leur numéro.
    let changed = b(f.client.changes(TaskCall::new(TASK))).unwrap().files[0].clone();
    let added = changed.lines.iter().find(|l| l.kind == DiffKind::Add).unwrap().clone();
    let file = read(&f, &format!("C:\\Projets\\inser\\{}", changed.path.replace('/', "\\"))).unwrap();
    assert_eq!(file.path, changed.path);
    assert_eq!(file.content.split('\n').nth(added.b.unwrap() as usize - 1).unwrap(), added.text);
    let payload = created(&f);
    assert_eq!(payload["inPlace"], json!(false));
    let worktree = payload["worktree"].as_str().unwrap();
    assert_eq!(read(&f, &format!("{worktree}/README.md")).unwrap().path, "README.md");
}

// « refus : hors du dossier, .git, absent, dossier »
#[test]
fn refus_hors_du_dossier_git_absent_dossier() {
    let f = task("worktree");
    assert_eq!(read(&f, "../secret").unwrap_err(), "../secret est hors du dossier de la tâche");
    assert_eq!(read(&f, "C:/Users/kev/a.ts").unwrap_err(), "C:/Users/kev/a.ts est hors du dossier de la tâche");
    assert_eq!(read(&f, ".git/config").unwrap_err(), "le dossier .git ne s’affiche pas");
    assert_eq!(list(&f, ".GIT").unwrap_err(), "le dossier .git ne s’affiche pas");
    assert_eq!(read(&f, "src/none.ts").unwrap_err(), "src/none.ts n’existe pas dans le dossier de la tâche");
    assert_eq!(read(&f, "src").unwrap_err(), "src : c’est un dossier");
    assert_eq!(list(&f, "README.md").unwrap_err(), "README.md n’est pas un dossier");
}

// « une session sur place : son dossier est le projet »
#[test]
fn une_session_sur_place() {
    let f = task("folder");
    let payload = created(&f);
    assert_eq!((payload["worktree"].clone(), payload["inPlace"].clone()), (json!("C:/Projets/inser"), json!(true)));
}
