//! Onglet Fichiers (port de `review/files.ts`, lot 4, AC-4.2) : ce que la colonne a lu du dossier
//! de chaque session, et ce que l'utilisateur y a déplié ou ouvert. Tout passe par termorcharness
//! (`harness_list_dir`, `harness_read_file`), qui refuse ce qui sort du dossier de la tâche :
//! inser ne résout jamais un chemin lui-même. Chaque lecture porte un ticket : une réponse plus
//! ancienne que la dernière demande du même dossier (ou de l'aperçu) de la même session est ignorée.
//!
//! Store : [`TaskFiles`] (`useTaskFiles`), global ; événement [`TaskFilesEvent`].
//! La portée du diff (session, dernier tour, local, branche, commit) : [`compare`].
//! La bibliothèque de projet (US46) : [`library`], ses essais T240/T242 dans `library_tests.rs`.
//! Un document interactif d'une version (US47) : [`document`], lu par la bibliothèque, ses
//! essais T245 (`us47_*`) dans `document/tests.rs`.

pub mod compare;
pub mod document;
pub mod library;
#[cfg(test)]
mod library_tests;

use std::collections::{BTreeSet, HashMap};

use futures::future::join_all;
use gpui_kit::{App, AppContext, Context, Entity, EventEmitter, Global, Task};

use crate::harness::{TaskDir, TaskFile, TaskPathCall, harness_client};

/// Un dossier lu (ou en lecture, ou refusé), l'ancienne liste gardée pendant la relecture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Listing {
    Loading { dir: Option<TaskDir> },
    Ready { dir: TaskDir },
    Error { error: String, dir: Option<TaskDir> },
}

impl Listing {
    pub fn dir(&self) -> Option<&TaskDir> {
        match self {
            Listing::Loading { dir } | Listing::Error { dir, .. } => dir.as_ref(),
            Listing::Ready { dir } => Some(dir),
        }
    }
}

/// L'état de l'aperçu d'un fichier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviewState {
    Loading { file: Option<TaskFile> },
    Ready { file: TaskFile },
    Error { error: String, file: Option<TaskFile> },
}

/// L'aperçu ouvert.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preview {
    /// Le chemin demandé (tel que le lien ou l'arbre le donne) ; celui lu est `file.path`.
    pub path: String,
    /// La ligne à montrer (à partir de 1), ou aucune.
    pub line: Option<u32>,
    /// Change à chaque demande : une même ligne redemandée défile de nouveau.
    pub tick: u64,
    pub state: PreviewState,
    /// Une ligne issue d'une revue appartient à cette version et à elle seule.
    pub revision: Option<String>,
}

impl Preview {
    pub fn file(&self) -> Option<&TaskFile> {
        match &self.state {
            PreviewState::Loading { file } | PreviewState::Error { file, .. } => file.as_ref(),
            PreviewState::Ready { file } => Some(file),
        }
    }
}

/// Ce que la colonne sait des fichiers d'une session.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TaskFilesState {
    /// Dossiers lus, par chemin relatif (`""` : le dossier de la tâche).
    pub listings: HashMap<String, Listing>,
    pub expanded: HashMap<String, bool>,
    pub preview: Option<Preview>,
    /// Chemins relatifs effectivement ouverts dans cette session, le dernier en tête.
    pub recent: Vec<String>,
}

/// Les fichiers d'une session ont changé (`task_id`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskFilesEvent {
    Changed(String),
}

/// Le store de l'onglet Fichiers.
#[derive(Debug, Default)]
pub struct TaskFiles {
    pub tasks: HashMap<String, TaskFilesState>,
    tickets: HashMap<String, u64>,
    next_ticket: u64,
}

impl EventEmitter<TaskFilesEvent> for TaskFiles {}

struct TaskFilesGlobal(Entity<TaskFiles>);
impl Global for TaskFilesGlobal {}

static EMPTY: std::sync::LazyLock<TaskFilesState> = std::sync::LazyLock::new(TaskFilesState::default);

fn dir_key(task_id: &str, path: &str) -> String {
    format!("{task_id}\u{0}dir\u{0}{path}")
}

fn preview_key(task_id: &str) -> String {
    format!("{task_id}\u{0}preview")
}

impl TaskFiles {
    /// Crée le store global (une fois).
    pub fn init(cx: &mut App) {
        if cx.try_global::<TaskFilesGlobal>().is_none() {
            let files = cx.new(|_| TaskFiles::default());
            cx.set_global(TaskFilesGlobal(files));
        }
    }

    /// Le store global (créé au besoin).
    pub fn global(cx: &mut App) -> Entity<TaskFiles> {
        Self::init(cx);
        cx.global::<TaskFilesGlobal>().0.clone()
    }

    /// Ce que la colonne sait des fichiers de `task_id` ; jamais lus : un état vide.
    pub fn files_of(&self, task_id: &str) -> &TaskFilesState {
        self.tasks.get(task_id).unwrap_or(&EMPTY)
    }

    fn unavailable(task_id: &str, cx: &App) -> bool {
        crate::store::AgentsStore::try_global(cx).is_some_and(|s| s.read(cx).copy_file_notice(task_id).is_some())
    }

    fn ticket(&mut self, key: String) -> u64 {
        // Un même identifiant peut revenir après fermeture. Une réponse de l’ancienne
        // session ne doit pas porter le même ticket que sa première lecture.
        self.next_ticket += 1;
        self.tickets.insert(key, self.next_ticket);
        self.next_ticket
    }

    fn latest(&self, key: &str, ticket: u64) -> bool {
        self.tickets.get(key) == Some(&ticket)
    }

    fn patch(&mut self, task_id: &str, change: impl FnOnce(&mut TaskFilesState), cx: &mut Context<Self>) {
        change(self.tasks.entry(task_id.to_string()).or_default());
        cx.emit(TaskFilesEvent::Changed(task_id.to_string()));
        cx.notify();
    }

    /// Lit un dossier (relu s'il l'était déjà ; l'ancienne liste reste affichée pendant la lecture).
    pub fn load_dir(&mut self, task_id: &str, path: &str, cx: &mut Context<Self>) -> Task<()> {
        if Self::unavailable(task_id, cx) { return Task::ready(()) }
        let key = dir_key(task_id, path);
        let ticket = self.ticket(key.clone());
        let (task_id, path) = (task_id.to_string(), path.to_string());
        self.patch(
            &task_id,
            |t| {
                let dir = t.listings.get(&path).and_then(|l| l.dir().cloned());
                t.listings.insert(path.clone(), Listing::Loading { dir });
            },
            cx,
        );
        let read = harness_client(cx).list_dir(TaskPathCall { task_id: task_id.clone(), path: path.clone() });
        cx.spawn(async move |this, cx| {
            let answer = read.await;
            this.update(cx, |files, cx| {
                if !files.latest(&key, ticket) {
                    return;
                }
                files.patch(
                    &task_id,
                    |t| {
                        let listing = match answer {
                            Ok(dir) => Listing::Ready { dir },
                            Err(error) => Listing::Error { error, dir: t.listings.get(&path).and_then(|l| l.dir().cloned()) },
                        };
                        t.listings.insert(path, listing);
                    },
                    cx,
                );
            })
            .ok();
        })
    }

    /// Déplie (et lit la première fois, ou après un refus) ou replie un dossier.
    pub fn toggle_dir(&mut self, task_id: &str, path: &str, cx: &mut Context<Self>) {
        if Self::unavailable(task_id, cx) { return }
        let t = self.files_of(task_id);
        let open = !t.expanded.get(path).copied().unwrap_or(false);
        let read = open && !matches!(t.listings.get(path), Some(Listing::Loading { .. } | Listing::Ready { .. }));
        let owned = path.to_string();
        self.patch(task_id, |x| _ = x.expanded.insert(owned, open), cx);
        if read {
            self.load_dir(task_id, path, cx).detach();
        }
    }

    /// Conserve les répertoires lus pour les rouvrir sans requête supplémentaire.
    pub fn collapse_all(&mut self, task_id: &str, cx: &mut Context<Self>) {
        if self.files_of(task_id).expanded.values().any(|open| *open) {
            self.patch(task_id, |t| t.expanded.clear(), cx);
        }
    }

    /// Ouvre l'aperçu d'un fichier, sur `line` si elle est donnée.
    pub fn open_file(&mut self, task_id: &str, path: &str, line: Option<u32>, cx: &mut Context<Self>) -> Task<()> {
        if Self::unavailable(task_id, cx) { return Task::ready(()) }
        let key = preview_key(task_id);
        let ticket = self.ticket(key.clone());
        let tick = ticket;
        let (task_id, path) = (task_id.to_string(), path.to_string());
        self.patch(
            &task_id,
            |t| {
                let file = t.preview.as_ref().filter(|p| p.path == path).and_then(|p| p.file().cloned());
                t.preview = Some(Preview { revision: None, path: path.clone(), line, tick, state: PreviewState::Loading { file } });
            },
            cx,
        );
        let read = harness_client(cx).read_file(TaskPathCall { task_id: task_id.clone(), path: path.clone() });
        cx.spawn(async move |this, cx| {
            let answer = read.await;
            this.update(cx, |files, cx| {
                if !files.latest(&key, ticket) {
                    return;
                }
                let state = match answer {
                    Ok(file) => PreviewState::Ready { file },
                    Err(error) => PreviewState::Error { error, file: None },
                };
                files.patch(&task_id, |t| {
                    if let PreviewState::Ready { file } = &state {
                        t.recent.retain(|p| p != &file.path);
                        t.recent.insert(0, file.path.clone());
                        t.recent.truncate(20);
                    }
                    t.preview = Some(Preview { revision: None, path, line, tick, state });
                }, cx);
            })
            .ok();
        })
    }

    /// Réserve cet aperçu sans remplacer celui qui est affiché avant confirmation.
    pub fn reserve_review(&mut self, task_id: &str) -> u64 {
        self.ticket(preview_key(task_id))
    }

    pub(super) fn show_review(
        &mut self,
        task_id: &str,
        ticket: u64,
        revision: String,
        file: TaskFile,
        line: Option<u32>,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.latest(&preview_key(task_id), ticket)
            || file.binary
            || file.truncated
            || line.is_some_and(|n| n == 0 || n as usize > file.content.lines().count())
        {
            return false;
        }
        self.patch(
            task_id,
            |t| {
                t.preview = Some(Preview {
                    path: file.path.clone(),
                    revision: Some(revision),
                    line,
                    tick: ticket,
                    state: PreviewState::Ready { file },
                });
            },
            cx,
        );
        true
    }

    /// Ferme l'aperçu (une lecture en cours est ignorée).
    pub fn close_preview(&mut self, task_id: &str, cx: &mut Context<Self>) {
        self.ticket(preview_key(task_id));
        self.patch(task_id, |t| t.preview = None, cx);
    }

    /// Relit les dossiers déjà lus et l'aperçu (Actualiser, fin de tour).
    pub fn refresh(&mut self, task_id: &str, cx: &mut Context<Self>) -> Task<()> {
        if Self::unavailable(task_id, cx) { return Task::ready(()) }
        let t = self.files_of(task_id);
        let mut dirs: BTreeSet<String> = t.listings.keys().cloned().collect();
        dirs.insert(String::new());
        let preview = t.preview.as_ref().filter(|p| p.revision.is_none()).map(|p| (p.path.clone(), p.line));
        let mut reads: Vec<Task<()>> = dirs.iter().map(|path| self.load_dir(task_id, path, cx)).collect();
        if let Some((path, line)) = preview {
            reads.push(self.open_file(task_id, &path, line, cx));
        }
        cx.spawn(async move |_, _| {
            join_all(reads).await;
        })
    }

    /// Une autre connexion peut servir les mêmes identifiants dans un autre dossier.
    pub(crate) fn disconnect(cx: &mut App) {
        if let Some(files) = cx.try_global::<TaskFilesGlobal>().map(|global| global.0.clone()) {
            files.update(cx, |files, cx| {
                files.tickets.clear();
                for id in files.tasks.drain().map(|(id, _)| id) {
                    cx.emit(TaskFilesEvent::Changed(id));
                }
                cx.notify();
            });
        }
    }

    /// Oublie une session supprimée ou les lectures de sa copie libérée.
    pub fn forget(&mut self, task_id: &str, cx: &mut Context<Self>) {
        let prefix = format!("{task_id}\0");
        self.tickets.retain(|key, _| !key.starts_with(&prefix));
        if self.tasks.remove(task_id).is_some() {
            cx.emit(TaskFilesEvent::Changed(task_id.to_string()));
            cx.notify();
        }
    }
}

/// Les dossiers parents d'un chemin relatif, du plus haut au plus proche (`a/b/c.ts` : `a`, `a/b`).
pub fn parents_of(path: &str) -> Vec<String> {
    let parts: Vec<&str> = path.split('/').collect();
    (1..parts.len()).map(|i| parts[..i].join("/")).collect()
}

/// Les chemins modifiés et leurs dossiers : le point « modifié » de l'arbre.
pub fn modified_set<S: AsRef<str>>(paths: &[S]) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for path in paths {
        out.insert(path.as_ref().to_string());
        out.extend(parents_of(path.as_ref()));
    }
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::harness::{EventSink, HarnessClient, HarnessFuture, HarnessTransport, Subscription, set_harness_client};
    use futures::FutureExt;
    use futures::channel::oneshot;
    use gpui_kit::TestAppContext;
    use parking_lot::Mutex;
    use serde_json::{Value, json};
    use std::sync::Arc;

    const TASK: &str = "desk-1795942800000-abc123";

    #[gpui_kit::test]
    fn dev_ins_248_le_recu_invalide_les_lectures_et_oublie_les_fichiers(cx: &mut TestAppContext) {
        use crate::harness::release::ReleaseReceipt;
        use crate::persist::{Storage, set_storage};
        use crate::store::AgentsStore;
        let dir = tempfile::tempdir().unwrap();
        let other = "desk-other";
        let path = format!("/exemple.worktrees/kernel-{TASK}");
        cx.update(|cx| {
            set_storage(cx, Storage::dir(dir.path()));
            let files = TaskFiles::global(cx);
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                s.tasks.insert(TASK.into(), serde_json::from_value(json!({
                    "taskId":TASK, "repo":path, "engine":"codex","state":"closed"
                })).unwrap());
                s
            });
            AgentsStore::set_global(cx, store.clone());
            let key = preview_key(TASK);
            let ticket = files.update(cx, |f, cx| {
                for id in [TASK, other] {
                    f.patch(id, |slot| slot.recent.push("avant.txt".into()), cx);
                }
                f.ticket(key.clone())
            });
            let receipt = ReleaseReceipt { receipt: "release-3".into(), path, checkpoint: Some("a".repeat(40)) };
            assert!(store.update(cx, |s, cx| s.record_release(TASK, &receipt, cx)));
            files.update(cx, |f, cx| {
                assert!(!f.latest(&key, ticket), "une réponse tardive remettrait l’aperçu en place");
                assert_eq!(f.files_of(TASK), &TaskFilesState::default());
                assert_eq!(f.files_of(other).recent, ["avant.txt"]);
                f.load_dir(TASK, "", cx).detach();
                f.open_file(TASK, "avant.txt", None, cx).detach();
                f.toggle_dir(TASK, "src", cx);
                f.refresh(TASK, cx).detach();
                assert!(!f.tasks.contains_key(TASK), "aucune lecture après le reçu");
            });
        });
    }

    /// Un harness de test : chaque appel attend sa réponse, donnée par le test (dans l'ordre voulu).
    type Call = (String, Value, Option<oneshot::Sender<Result<Value, String>>>);

    #[derive(Clone, Default)]
    pub(crate) struct Pending {
        pub calls: Arc<Mutex<Vec<Call>>>,
    }

    impl Pending {
        pub fn answer(&self, index: usize, answer: Result<Value, String>) {
            let tx = self.calls.lock()[index].2.take();
            if let Some(tx) = tx {
                let _ = tx.send(answer);
            }
        }
    }

    impl HarnessTransport for Pending {
        fn call(&self, method: &str, params: Value) -> HarnessFuture<Value> {
            let (tx, rx) = oneshot::channel();
            self.calls.lock().push((method.to_string(), params, Some(tx)));
            rx.map(|r| r.unwrap_or_else(|_| Err("annulé".into()))).boxed()
        }
        fn subscribe(&self, _sink: EventSink) -> HarnessFuture<Subscription> {
            futures::future::ready(Err("pas d'abonnement".to_string())).boxed()
        }
    }

    /// Un harness de test qui répond tout de suite, d'après le chemin demandé (le dossier d'une
    /// tâche fictive : `README.md`, `src/`, refus de `.git` et de ce qui sort du dossier).
    pub(crate) struct Folder;

    impl HarnessTransport for Folder {
        fn call(&self, method: &str, params: Value) -> HarnessFuture<Value> {
            let path = params.get("path").and_then(Value::as_str).unwrap_or_default().to_string();
            let answer = if path.starts_with("..") {
                Err(format!("{path} est hors du dossier de la tâche"))
            } else if path == ".git" {
                Err("le dossier .git ne s’affiche pas".into())
            } else if method == "harness_list_dir" {
                let entries = if path.is_empty() {
                    vec![json!({"name": "src", "path": "src", "kind": "dir", "ignored": false}), json!({"name": "README.md", "path": "README.md", "kind": "file", "ignored": false})]
                } else {
                    vec![json!({"name": "a.ts", "path": format!("{path}/a.ts"), "kind": "file", "ignored": false})]
                };
                Ok(json!({"path": path, "entries": entries, "truncated": false}))
            } else {
                Ok(json!({"path": path, "content": "# inser\n\nligne 3\n", "binary": false, "truncated": false}))
            };
            futures::future::ready(answer).boxed()
        }
        fn subscribe(&self, _sink: EventSink) -> HarnessFuture<Subscription> {
            futures::future::ready(Err("pas d'abonnement".to_string())).boxed()
        }
    }

    fn files(store: &Entity<TaskFiles>, cx: &mut TestAppContext) -> TaskFilesState {
        store.read_with(cx, |f, _| f.files_of(TASK).clone())
    }

    fn setup(cx: &mut TestAppContext, transport: impl HarnessTransport) -> Entity<TaskFiles> {
        cx.update(|cx| {
            set_harness_client(cx, Some(HarnessClient::new(transport)));
            TaskFiles::global(cx)
        })
    }

    #[gpui_kit::test]
    fn une_ligne_de_revue_garde_sa_version_et_ne_rouvre_pas_un_apercu_ferme(cx: &mut TestAppContext) {
        let store = setup(cx, Folder);
        let file = TaskFile {
            path: "README.md".into(),
            content: "original\nconnu\n".into(),
            binary: false,
            truncated: false,
        };
        let revision = "a".repeat(40);
        let ticket = store.update(cx, |f, _| f.reserve_review(TASK));
        assert!(store.update(cx, |f, cx| f.show_review(
            TASK,
            ticket,
            revision.clone(),
            file.clone(),
            Some(2),
            cx
        )));
        store.update(cx, |f, cx| f.refresh(TASK, cx)).detach();
        cx.run_until_parked();
        let p = files(&store, cx).preview.unwrap();
        assert_eq!(p.file(), Some(&file));
        assert_eq!(p.revision.as_ref(), Some(&revision));
        let pending = store.update(cx, |f, _| f.reserve_review(TASK));
        store.update(cx, |f, cx| f.close_preview(TASK, cx));
        assert!(!store.update(cx, |f, cx| f.show_review(TASK, pending, revision, file, Some(2), cx)));
        assert!(files(&store, cx).preview.is_none());
    }

    /// « dossiers : lus au dépliage, repliés sans relecture, refus gardé »
    #[gpui_kit::test]
    fn dossiers(cx: &mut TestAppContext) {
        let store = setup(cx, Folder);
        assert!(files(&store, cx).listings.is_empty());
        store.update(cx, |f, cx| f.load_dir(TASK, "", cx)).detach();
        cx.run_until_parked();
        assert!(matches!(files(&store, cx).listings[""], Listing::Ready { .. }));
        store.update(cx, |f, cx| f.toggle_dir(TASK, "src", cx));
        assert!(files(&store, cx).expanded["src"]);
        assert!(matches!(files(&store, cx).listings["src"], Listing::Loading { .. }));
        cx.run_until_parked();
        assert!(matches!(files(&store, cx).listings["src"], Listing::Ready { .. }));
        store.update(cx, |f, cx| f.toggle_dir(TASK, "src", cx));
        assert!(!files(&store, cx).expanded["src"]);
        store.update(cx, |f, cx| f.load_dir(TASK, ".git", cx)).detach();
        cx.run_until_parked();
        assert_eq!(files(&store, cx).listings[".git"], Listing::Error { error: "le dossier .git ne s’affiche pas".into(), dir: None });
    }

    /// « aperçu : le fichier lu par le harness, sa ligne ; un refus est montré tel quel »
    #[gpui_kit::test]
    fn apercu(cx: &mut TestAppContext) {
        let store = setup(cx, Folder);
        store.update(cx, |f, cx| f.open_file(TASK, "README.md", Some(3), cx)).detach();
        cx.run_until_parked();
        let p = files(&store, cx).preview.unwrap();
        assert_eq!((p.path.as_str(), p.line), ("README.md", Some(3)));
        assert!(matches!(&p.state, PreviewState::Ready { file } if file.path == "README.md" && !file.binary));
        store.update(cx, |f, cx| f.open_file(TASK, "../hors.ts", Some(1), cx)).detach();
        cx.run_until_parked();
        let p = files(&store, cx).preview.unwrap();
        assert_eq!(p.path, "../hors.ts");
        assert!(matches!(&p.state, PreviewState::Error { error, .. } if error == "../hors.ts est hors du dossier de la tâche"));
        store.update(cx, |f, cx| f.close_preview(TASK, cx));
        assert_eq!(files(&store, cx).preview, None);
        assert_eq!(files(&store, cx).recent, ["README.md"]);
    }

    /// « une réponse plus ancienne que la dernière demande est ignorée »
    #[gpui_kit::test]
    fn reponse_perimee_ignoree(cx: &mut TestAppContext) {
        let pending = Pending::default();
        let store = setup(cx, pending.clone());
        store.update(cx, |f, cx| f.open_file(TASK, "a.ts", None, cx)).detach();
        store.update(cx, |f, cx| f.open_file(TASK, "b.ts", None, cx)).detach();
        pending.answer(1, Ok(json!({"path": "b.ts", "content": "b", "binary": false, "truncated": false})));
        pending.answer(0, Ok(json!({"path": "a.ts", "content": "a", "binary": false, "truncated": false})));
        cx.run_until_parked();
        let p = files(&store, cx).preview.unwrap();
        assert_eq!(p.path, "b.ts");
        assert_eq!(files(&store, cx).recent, ["b.ts"]);
        assert_eq!(p.file().map(|f| f.content.as_str()), Some("b"));

        store.update(cx, |f, cx| f.load_dir(TASK, "", cx)).detach();
        store.update(cx, |f, cx| f.load_dir(TASK, "", cx)).detach();
        pending.answer(3, Ok(json!({"path": "", "entries": [], "truncated": false})));
        pending.answer(2, Ok(json!({"path": "", "entries": [{"name": "vieux", "path": "vieux", "kind": "file", "ignored": false}], "truncated": false})));
        cx.run_until_parked();
        assert_eq!(files(&store, cx).listings[""], Listing::Ready { dir: TaskDir { path: String::new(), entries: vec![], truncated: false } });
    }

    /// « actualiser relit les dossiers lus et l'aperçu »
    #[gpui_kit::test]
    fn actualiser(cx: &mut TestAppContext) {
        let store = setup(cx, Folder);
        store.update(cx, |f, cx| f.load_dir(TASK, "src", cx)).detach();
        store.update(cx, |f, cx| f.open_file(TASK, "README.md", Some(2), cx)).detach();
        cx.run_until_parked();
        store.update(cx, |f, cx| f.refresh(TASK, cx)).detach();
        cx.run_until_parked();
        let state = files(&store, cx);
        let mut keys: Vec<&String> = state.listings.keys().collect();
        keys.sort();
        assert_eq!(keys, ["", "src"]);
        assert_eq!(state.recent, ["README.md"]);
        let p = state.preview.unwrap();
        assert_eq!((p.path.as_str(), p.line), ("README.md", Some(2)));
        assert!(matches!(p.state, PreviewState::Ready { .. }));
    }

    #[gpui_kit::test]
    fn aucune_lecture_tardive_apres_oubli_ou_deconnexion(cx: &mut TestAppContext) {
        let pending = Pending::default();
        let store = setup(cx, pending.clone());
        store.update(cx, |f, cx| f.open_file(TASK, "ancien.ts", None, cx)).detach();
        store.update(cx, |f, cx| f.forget(TASK, cx));
        store.update(cx, |f, cx| f.open_file(TASK, "nouveau.ts", None, cx)).detach();
        pending.answer(0, Ok(json!({"path":"ancien.ts","content":"a","binary":false,"truncated":false})));
        cx.run_until_parked();
        assert!(files(&store, cx).recent.is_empty());
        assert_eq!(files(&store, cx).preview.unwrap().path, "nouveau.ts");
        cx.update(TaskFiles::disconnect);
        pending.answer(1, Ok(json!({"path":"nouveau.ts","content":"b","binary":false,"truncated":false})));
        cx.run_until_parked();
        assert_eq!(files(&store, cx), TaskFilesState::default());
    }

    /// « chemins modifiés et leurs dossiers »
    #[test]
    fn chemins_modifies() {
        assert_eq!(parents_of("a/b/c.ts"), ["a", "a/b"]);
        assert!(parents_of("c.ts").is_empty());
        assert_eq!(modified_set(&["a/b/c.ts", "d.ts"]).into_iter().collect::<Vec<_>>(), ["a", "a/b", "a/b/c.ts", "d.ts"]);
    }
}
