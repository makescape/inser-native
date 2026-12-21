//! Terminaux du mode Agents (modèle de `review/terminals.ts`, lot 4, AC-4.2) : des shells
//! d'inser (`inser_core::commands::terminal_*`, `portable-pty`) avec leurs propres onglets, un jeu
//! par session, sans rien partager avec le panneau du bas du mode Editor. Chaque shell s'ouvre dans
//! le dossier de sa session ([`super::folder::terminal_folder`]) ; introuvable, rien ne s'ouvre
//! ailleurs. Fermés, et attendus, avant la suppression, l'archivage ou la restauration de la
//! session (crochet inscrit par [`TaskTerminals::attach_release`] sur `AgentsStore::on_session_release`).
//!
//! Ce module tient l'état (sessions, pty, file des frappes avant le lancement, vue de l'onglet) et
//! parle à `inser-core`. L'émulateur (xterm dans l'original : grille, thème, police, copier/coller,
//! ajustement à la taille) revient à la vue : elle reçoit la sortie par
//! [`TaskTerminalsEvent::Output`], envoie les frappes par [`TaskTerminals::write`] et la taille par
//! [`TaskTerminals::resize`].
//!
//! Store : [`TaskTerminals`] (`useTaskTerminals`), global.
//!
//! US20 : les actions de projet ([`project_actions`]) suivent le même cycle. Libérer la session
//! arrête aussi les seules exécutions détenues de sa copie, sans rien supprimer.

/// US20 · actions de projet : accords versionnés, journal durable, reprise.
pub mod project_actions;

use inser_core::i18n::tr;
use inser_core::tr_format;

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use futures::StreamExt;
use futures::channel::oneshot;
use gpui_kit::{App, AppContext, Context, Entity, EventEmitter, Global, Task};

use super::folder::{TerminalFolder, origin_branch, terminal_folder};
use super::tabs::{ReviewTab, ReviewTabs, tab_key};
use crate::harness::{JournalCall, harness_client};
use crate::store::AgentsStore;

/// Le temps qu'une fermeture attend la fin du shell tué.
pub const EXIT_WAIT_MS: u64 = 3000;

/// Ce que l'onglet montre d'un terminal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TermView {
    Resolving,
    Running { folder: String, shell: Option<String> },
    Exited { folder: String, code: Option<i32> },
    Error { error: String },
}

/// Ce que la vue d'un terminal reçoit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskTerminalsEvent {
    /// Sortie du shell (UTF-8 recousu), à écrire dans l'émulateur.
    Output { id: u64, data: String },
    /// Une ligne d'information à montrer dans l'émulateur : erreur de lancement (`error`, en
    /// rouge) ou fin du processus (atténuée).
    Notice { id: u64, text: String, error: bool },
    /// La vue de l'onglet a changé (`views[id]`, `None` : fermé).
    View { id: u64 },
}

struct TermSession {
    task_id: String,
    /// Identifiant du shell côté `inser-core`, une fois lancé.
    pty: Option<u32>,
    folder: Option<String>,
    exited: bool,
    disposed: bool,
    /// Frappes reçues avant le lancement du shell.
    queue: Vec<String>,
    /// Prévenus à la fin du shell.
    on_exit: Vec<oneshot::Sender<()>>,
    /// Le lancement, puis la boucle des événements du shell (elle ne finit qu'avec lui).
    starting: Option<futures::future::Shared<Task<()>>>,
    /// US22 : le processus du shell et l'instant au plus tard de sa création (ms Unix), quand
    /// le lancement les donne ([`TaskTerminals::set_terminal_process`]).
    process: Option<(u32, i64)>,
}

/// US22 (T111) : les serveurs que les terminaux d'une session détiennent.
pub mod servers;

/// US78 · D1 : fermer un terminal arrête son shell ; libérer la session rend la main (vrai pty).
#[cfg(test)]
mod close_tests;

/// Le store des terminaux du mode Agents.
#[derive(Default)]
pub struct TaskTerminals {
    pub views: HashMap<u64, TermView>,
    sessions: HashMap<u64, TermSession>,
    /// US78 : les fermetures en cours, que rejoint une seconde fermeture (onglet, libération).
    closing: HashMap<u64, futures::future::Shared<oneshot::Receiver<()>>>,
    release_hook: Option<(gpui_kit::WeakEntity<AgentsStore>, u64)>,
}

impl EventEmitter<TaskTerminalsEvent> for TaskTerminals {}

struct TaskTerminalsGlobal(Entity<TaskTerminals>);
impl Global for TaskTerminalsGlobal {}

/// Le dossier de la session : `task.created` au journal, sinon le dossier de données du harness.
pub fn folder_of(task_id: &str, cx: &mut App) -> Task<Result<String, String>> {
    let read = session_folder_of(task_id, cx);
    cx.spawn(async move |_| read.await.0)
}

/// Le dossier de la session et, pour un worktree du harness, sa branche d'origine (US75,
/// [`origin_branch`](super::folder::origin_branch)), lus dans le même `task.created`.
pub fn session_folder_of(task_id: &str, cx: &mut App) -> Task<(Result<String, String>, Option<String>)> {
    let store = AgentsStore::global(cx);
    let Some(task) = store.read(cx).tasks.get(task_id).cloned() else {
        return Task::ready((Err(tr("This window does not know this session", "session inconnue de la fenêtre").into()), None));
    };
    let key = store.read(cx).preview.task_key();
    let placement = store.read(cx).meta.get(task_id).and_then(|m| m.placement);
    let client = harness_client(cx);
    let task_id = task_id.to_string();
    cx.spawn(async move |cx| {
        let created = client
            .journal(JournalCall { limit: 1, kind: Some("task.created".into()), task_id: Some(task_id.clone()), ..Default::default() })
            .await
            .ok()
            .and_then(|e| e.into_iter().next());
        if let Some(event) = &created {
            store.update(cx, |s, cx| {
                s.preview.remember(key, std::slice::from_ref(event), cx);
            });
        }
        if let TerminalFolder::Folder(folder) = terminal_folder(&task_id, &task.repo, created.as_ref(), placement, None) {
            let origin = origin_branch(&task_id, created.as_ref(), &folder);
            return (Ok(folder), origin);
        }
        let data_dir = client.harness_status().await.ok().and_then(|s| s.data_dir);
        match terminal_folder(&task_id, &task.repo, created.as_ref(), placement, data_dir.as_deref()) {
            TerminalFolder::Folder(folder) => {
                let origin = origin_branch(&task_id, created.as_ref(), &folder);
                (Ok(folder), origin)
            }
            TerminalFolder::Error(error) => (Err(error), None),
        }
    })
}

impl TaskTerminals {
    /// Crée le store global et inscrit son crochet de libération auprès du store du mode Agents.
    pub fn init(cx: &mut App) {
        if cx.try_global::<TaskTerminalsGlobal>().is_none() {
            let terminals = cx.new(|_| TaskTerminals::default());
            cx.set_global(TaskTerminalsGlobal(terminals));
        }
        Self::attach_release(cx);
    }

    pub fn global(cx: &mut App) -> Entity<TaskTerminals> {
        if cx.try_global::<TaskTerminalsGlobal>().is_none() {
            Self::init(cx);
        }
        cx.global::<TaskTerminalsGlobal>().0.clone()
    }

    /// Avant qu'une session soit supprimée, archivée ou restaurée, ses shells sont fermés (sur le
    /// store du mode Agents en service ; réinscrit si ce store a changé).
    pub fn attach_release(cx: &mut App) {
        let this = cx.global::<TaskTerminalsGlobal>().0.clone();
        let store = AgentsStore::global(cx);
        let attached = this.read(cx).release_hook.as_ref().is_some_and(|(s, _)| s.upgrade().as_ref() == Some(&store));
        if attached {
            return;
        }
        let weak = this.downgrade();
        let id = store.update(cx, |s, _| {
            s.on_session_release(Rc::new(move |task_id: String, cx: &mut App| match weak.upgrade() {
                Some(t) => t.update(cx, |t, cx| t.close_task_terminals(&task_id, cx)),
                None => Task::ready(()),
            }))
        });
        let store = store.downgrade();
        this.update(cx, |t, _| t.release_hook = Some((store, id)));
    }

    fn set_view(&mut self, id: u64, view: Option<TermView>, cx: &mut Context<Self>) {
        match view {
            Some(v) => self.views.insert(id, v),
            None => self.views.remove(&id),
        };
        cx.emit(TaskTerminalsEvent::View { id });
        cx.notify();
    }

    /// Les terminaux ouverts de `task_id`, par numéro (sans ceux qui se ferment).
    pub fn terminals_of(&self, task_id: &str) -> Vec<u64> {
        let mut ids: Vec<u64> = self.sessions.iter().filter(|(_, s)| s.task_id == task_id && !s.disposed).map(|(id, _)| *id).collect();
        ids.sort();
        ids
    }

    /// Lance le shell du terminal `id` de `task_id` (une fois), à la taille de son émulateur.
    pub fn start(&mut self, id: u64, task_id: &str, cols: u16, rows: u16, cx: &mut Context<Self>) {
        if self.sessions.contains_key(&id) {
            return;
        }
        self.sessions.insert(
            id,
            TermSession {
                task_id: task_id.into(),
                pty: None,
                folder: None,
                exited: false,
                disposed: false,
                queue: vec![],
                on_exit: vec![],
                starting: None,
                process: None,
            },
        );
        self.set_view(id, Some(TermView::Resolving), cx);
        let found = folder_of(task_id, cx);
        let start = cx.spawn(async move |this, cx| {
            let found = found.await;
            let spawn = this.update(cx, |t, cx| {
                if t.sessions.get(&id).is_none_or(|s| s.disposed) {
                    // Fermé avant d'avoir un shell : il n'en aura pas.
                    t.launch_ended(id);
                    return None;
                }
                match found {
                    Err(error) => {
                        if let Some(s) = t.sessions.get_mut(&id) {
                            s.exited = true;
                        }
                        cx.emit(TaskTerminalsEvent::Notice { id, text: error.clone(), error: true });
                        t.set_view(id, Some(TermView::Error { error }), cx);
                        None
                    }
                    Ok(folder) => {
                        if let Some(s) = t.sessions.get_mut(&id) {
                            s.folder = Some(folder.clone());
                        }
                        t.set_view(id, Some(TermView::Running { folder: folder.clone(), shell: None }), cx);
                        Some((folder, cx.try_global::<inser_ui::core::CoreHandle>().is_some()))
                    }
                }
            });
            let Ok(Some((folder, core))) = spawn else { return };
            let (sink, mut events) = inser_ui::core::sink_channel::<inser_core::commands::TerminalEvent>();
            let launched: Result<inser_core::commands::TerminalInfo, String> = if core {
                let cwd = PathBuf::from(&folder);
                let run = cx.update(|cx| {
                    inser_ui::core::run(cx, move |c| async move {
                        inser_core::commands::terminal_spawn(&c.app, inser_core::commands::LOCAL.into(), Some(cwd), cols, rows, sink)
                            .await
                            .map_err(|e| e.to_string())
                    })
                });
                run.await
            } else {
                Err(tr("Terminal unavailable outside the app", "terminal indisponible hors de l'application").into())
            };
            let keep = this.update(cx, |t, cx| {
                let disposed = t.sessions.get(&id).is_none_or(|s| s.disposed);
                match launched {
                    Ok(info) if disposed => Some(Err(info.id)),
                    Ok(info) => {
                        if let Some(pid) = info.local_pid {
                            t.set_terminal_process(id, pid, crate::now_ms());
                        }
                        let queued = t.sessions.get_mut(&id).map(|s| {
                            s.pty = Some(info.id);
                            std::mem::take(&mut s.queue)
                        });
                        t.set_view(id, Some(TermView::Running { folder: folder.clone(), shell: Some(info.shell) }), cx);
                        for data in queued.unwrap_or_default() {
                            t.write(id, data, cx);
                        }
                        Some(Ok(()))
                    }
                    Err(e) => {
                        if let Some(s) = t.sessions.get_mut(&id) {
                            s.exited = true;
                        }
                        t.launch_ended(id);
                        if !disposed {
                            // Jamais un autre dossier à la place.
                            let error = tr_format!("Could not start the shell in {folder}: {e}", "Impossible de lancer le shell dans {folder} : {e}");
                            cx.emit(TaskTerminalsEvent::Notice { id, text: error.clone(), error: true });
                            t.set_view(id, Some(TermView::Error { error }), cx);
                        }
                        None
                    }
                }
            });
            match keep {
                // Fermé pendant le lancement : le shell part dès qu'il existe, et sa fin prévient la
                // fermeture qui l'attend encore (boucle ci-dessous).
                Ok(Some(Err(pty))) => {
                    let _ = cx.update(|cx| kill(cx, pty)).await;
                }
                Ok(Some(Ok(()))) => {}
                _ => return,
            }
            while let Some(event) = events.next().await {
                let alive = this.update(cx, |t, cx| t.on_event(id, event, cx)).unwrap_or(false);
                if !alive {
                    break;
                }
            }
            let _ = this.update(cx, |t, _| t.launch_ended(id));
        });
        if let Some(s) = self.sessions.get_mut(&id) {
            s.starting = Some(futures::FutureExt::shared(start));
        }
    }

    /// Un lancement fini sans shell à attendre (ou dont les événements se sont tus) : une
    /// fermeture en cours n'attend plus rien.
    fn launch_ended(&mut self, id: u64) {
        if let Some(session) = self.sessions.get_mut(&id).filter(|s| s.disposed) {
            for done in session.on_exit.drain(..) {
                let _ = done.send(());
            }
        }
    }

    /// Un événement du shell ; `false` : il a fini.
    fn on_event(&mut self, id: u64, event: inser_core::commands::TerminalEvent, cx: &mut Context<Self>) -> bool {
        let Some(session) = self.sessions.get_mut(&id) else { return false };
        let code = match event {
            inser_core::commands::TerminalEvent::Output { data } => {
                if !session.disposed {
                    cx.emit(TaskTerminalsEvent::Output { id, data });
                }
                return true;
            }
            inser_core::commands::TerminalEvent::Exit { code } => code,
        };
        session.exited = true;
        for done in session.on_exit.drain(..) {
            let _ = done.send(());
        }
        if session.disposed {
            return false;
        }
        let folder = session.folder.clone().unwrap_or_default();
        if code == Some(0) {
            // Sortie normale (« exit ») : l'onglet se ferme, comme au mode Editor.
            self.close_terminal(id, cx).detach();
            return false;
        }
        let tail = code.map(|c| tr_format!(", exit code {c}", ", code {c}")).unwrap_or_default();
        cx.emit(TaskTerminalsEvent::Notice { id, text: tr_format!("[Process exited{tail}]", "[Processus terminé{tail}]"), error: false });
        self.set_view(id, Some(TermView::Exited { folder, code }), cx);
        false
    }

    /// Les frappes de l'émulateur ; avant le lancement, elles attendent.
    pub fn write(&mut self, id: u64, data: String, cx: &mut Context<Self>) {
        let Some(session) = self.sessions.get_mut(&id) else { return };
        if session.exited || session.disposed {
            return;
        }
        match session.pty {
            None => session.queue.push(data),
            Some(pty) => core_call(cx, move |c| async move { inser_core::commands::terminal_write(&c.app, pty, data).await.map_err(|e| e.to_string()) }),
        }
    }

    /// La taille de l'émulateur (à ne passer qu'après un court délai de stabilisation, 50 ms dans l'original).
    pub fn resize(&mut self, id: u64, cols: u16, rows: u16, cx: &mut Context<Self>) {
        let Some(pty) = self.sessions.get(&id).filter(|s| !s.exited).and_then(|s| s.pty) else { return };
        core_call(cx, move |c| async move { inser_core::commands::terminal_resize(&c.app, pty, cols, rows).await.map_err(|e| e.to_string()) });
    }

    /// Ferme le terminal `id` : son onglet part, son shell est tué et sa fin attendue (3 s au plus).
    ///
    /// US78 · D1 : l'arrêt part tout de suite. La tâche de lancement porte aussi la boucle des
    /// événements du shell, qui ne finit qu'avec lui : l'attendre avant d'envoyer l'arrêt ne
    /// finissait jamais. Pendant le lancement, c'est elle qui arrête le shell dès qu'il existe ; la
    /// session reste alors tenue (fermée) jusqu'à la fin du shell ou de l'attente, pour qu'une
    /// libération de la session l'attende aussi. Une seconde fermeture rejoint la première.
    pub fn close_terminal(&mut self, id: u64, cx: &mut Context<Self>) -> Task<()> {
        let Some(session) = self.sessions.get_mut(&id) else {
            self.set_view(id, None, cx);
            return Task::ready(());
        };
        if let Some(closing) = self.closing.get(&id).cloned() {
            return cx.spawn(async move |_, _| {
                let _ = closing.await;
            });
        }
        session.disposed = true;
        let task_id = session.task_id.clone();
        let launching = session.pty.is_none() && !session.exited;
        let pty = session.pty.filter(|_| !session.exited);
        let exit = (launching || pty.is_some()).then(|| {
            let (tx, rx) = oneshot::channel();
            session.on_exit.push(tx);
            rx
        });
        let starting = session.starting.clone().filter(|_| launching);
        let (closed, closing) = oneshot::channel();
        self.closing.insert(id, futures::FutureExt::shared(closing));
        ReviewTabs::global(cx).update(cx, |t, cx| t.close(&task_id, &tab_key(&ReviewTab::Terminal { id }), cx));
        let stop = pty.map(|pty| kill(cx, pty));
        cx.spawn(async move |this, cx| {
            if let Some(exit) = exit {
                let timer = cx.background_executor().timer(Duration::from_millis(EXIT_WAIT_MS));
                let ended = async move {
                    if let Some(stop) = stop {
                        stop.await;
                    }
                    let _ = exit.await;
                };
                futures::future::select(Box::pin(ended), Box::pin(timer)).await;
            }
            // Lancement pas encore fini au terme de l'attente : il doit aller jusqu'à l'arrêt du
            // shell qu'il fait peut-être naître, même une fois la session oubliée.
            if let Some(starting) = starting.filter(|s| s.peek().is_none()) {
                cx.spawn(async move |_| starting.await).detach();
            }
            let _ = this.update(cx, |t, cx| {
                t.sessions.remove(&id);
                t.closing.remove(&id);
                t.set_view(id, None, cx);
            });
            let _ = closed.send(());
        })
    }

    /// Ferme tous les terminaux de `task_id` (ouverts ou seulement en onglet), et attend leur fin.
    pub fn close_task_terminals(&mut self, task_id: &str, cx: &mut Context<Self>) -> Task<()> {
        let tabs = ReviewTabs::global(cx);
        // Ceux qui se ferment déjà compris : leur fin est attendue aussi.
        let mut ids: Vec<u64> = self.sessions.iter().filter(|(_, s)| s.task_id == task_id).map(|(id, _)| *id).collect();
        ids.sort();
        if let Some(set) = tabs.read(cx).sets.get(task_id) {
            for tab in &set.open {
                if let ReviewTab::Terminal { id } = tab
                    && !ids.contains(id)
                {
                    ids.push(*id);
                }
            }
        }
        let mut closes = vec![];
        for id in ids {
            if self.sessions.contains_key(&id) {
                closes.push(self.close_terminal(id, cx));
            } else {
                // Un onglet dont le shell n'a jamais été lancé : seul l'onglet part.
                tabs.update(cx, |t, cx| t.close(task_id, &tab_key(&ReviewTab::Terminal { id }), cx));
            }
        }
        // Actions de projet de la copie : arrêt des seuls enfants détenus, fin attendue.
        if let Some(actions) = cx.try_global::<project_actions::ProjectActionsGlobal>().map(|g| g.0.clone()) {
            let stopping = actions.update(cx, |a, cx| a.close(task_id, EXIT_WAIT_MS, cx));
            closes.push(cx.spawn(async move |_, _| {
                stopping.await;
            }));
        }
        cx.spawn(async move |_, _| {
            futures::future::join_all(closes).await;
        })
    }
}

/// Tue le shell `pty` (sans effet hors de l'application).
fn kill(cx: &mut App, pty: u32) -> Task<()> {
    if cx.try_global::<inser_ui::core::CoreHandle>().is_none() {
        return Task::ready(());
    }
    let run = inser_ui::core::run(cx, move |c| async move { inser_core::commands::terminal_kill(&c.app, pty).await.map_err(|e| e.to_string()) });
    cx.spawn(async move |_| {
        let _ = run.await;
    })
}

/// Un appel au terminal d'`inser-core`, sans attendre ni signaler d'échec (comme `.catch(() => {})`).
fn core_call<F, Fut>(cx: &mut App, f: F)
where
    F: FnOnce(std::sync::Arc<inser_core::Core>) -> Fut,
    Fut: std::future::Future<Output = Result<(), String>> + Send + 'static,
{
    if cx.try_global::<inser_ui::core::CoreHandle>().is_none() {
        return;
    }
    let run = inser_ui::core::run(cx, f);
    cx.spawn(async move |_| {
        let _ = run.await;
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;

    use super::*;
    use crate::harness::Placement;
    use crate::review::test_env::*;

    /// Hors de l'application : le dossier est résolu, le lancement le dit ; fermer emporte l'onglet.
    #[gpui_kit::test]
    async fn dossier_resolu_puis_fermeture(cx: &mut TestAppContext) {
        let s = fresh_with(cx, options());
        let id = session(&s, cx, "C:/Projets/inser", Placement::Worktree).await;
        let terms = cx.update(TaskTerminals::global);
        let tabs = cx.update(ReviewTabs::global);
        let n = tabs.update(cx, |t, cx| t.open_terminal(&id, cx));
        terms.update(cx, |t, cx| t.start(n, &id, 80, 24, cx));
        assert_eq!(terms.read_with(cx, |t, _| t.views.get(&n).cloned()), Some(TermView::Resolving));
        settle(cx);
        let view = terms.read_with(cx, |t, _| t.views.get(&n).cloned());
        assert!(matches!(&view, Some(TermView::Error { error }) if error.contains("Terminal unavailable outside the app") && error.contains("worktrees")), "{view:?}");
        assert_eq!(terms.read_with(cx, |t, _| t.terminals_of(&id)), [n]);
        let t = terms.update(cx, |t, cx| t.close_task_terminals(&id, cx));
        wait(t, cx).await;
        assert!(terms.read_with(cx, |t, _| t.views.is_empty() && t.terminals_of(&id).is_empty()));
        assert!(!tabs.read_with(cx, |t, _| t.tabs(&id).open.contains(&ReviewTab::Terminal { id: n })));
    }

    /// US78 · la borne : un shell dont la fin n'arrive jamais (7), et un lancement qui ne finit
    /// jamais (8), ne retiennent une fermeture qu'`EXIT_WAIT_MS`. Une seconde fermeture et la
    /// libération de la session rejoignent celles en cours, sans finir avant elles. Double : des
    /// sessions posées à la main, sans `Core` (aucun signal ne part).
    #[gpui_kit::test]
    async fn fermetures_bornees_et_rejointes(cx: &mut TestAppContext) {
        fresh_with(cx, options());
        let terms = cx.update(TaskTerminals::global);
        let never = cx.update(|cx| cx.spawn(async move |_| futures::future::pending::<()>().await));
        let never = futures::FutureExt::shared(never);
        terms.update(cx, |t, _| {
            for (id, pty, starting) in [(7, Some(1), None), (8, None, Some(never))] {
                t.sessions.insert(id, TermSession {
                    task_id: "t".into(),
                    pty,
                    folder: Some("/tmp".into()),
                    exited: false,
                    disposed: false,
                    queue: vec![],
                    on_exit: vec![],
                    starting,
                    process: None,
                });
                t.views.insert(id, TermView::Running { folder: "/tmp".into(), shell: None });
            }
        });
        let ended = |task: Task<()>, cx: &mut TestAppContext| {
            let flag = Rc::new(std::cell::Cell::new(false));
            let set = flag.clone();
            cx.update(|cx| {
                cx.spawn(async move |_| {
                    task.await;
                    set.set(true);
                })
                .detach()
            });
            flag
        };
        let first = terms.update(cx, |t, cx| t.close_terminal(7, cx));
        let second = terms.update(cx, |t, cx| t.close_terminal(7, cx));
        let release = terms.update(cx, |t, cx| t.close_task_terminals("t", cx));
        let flags = [ended(first, cx), ended(second, cx), ended(release, cx)];
        assert!(terms.read_with(cx, |t, _| t.terminals_of("t").is_empty()), "plus comptés dès la fermeture");
        // Sans avancer l'horloge, rien ne finit (`run_until_parked` l'avancerait jusqu'à l'échéance).
        while cx.executor().tick() {}
        cx.executor().advance_clock(Duration::from_millis(EXIT_WAIT_MS - 1));
        while cx.executor().tick() {}
        assert!(flags.iter().all(|f| !f.get()), "rendue avant la fin ou l'échéance");
        assert_eq!(terms.read_with(cx, |t, _| t.sessions.len()), 2, "tenues jusqu'à l'échéance");
        cx.executor().advance_clock(Duration::from_millis(1));
        while cx.executor().tick() {}
        assert!(flags.iter().all(|f| f.get()), "rendues à l'échéance");
        assert!(terms.read_with(cx, |t, _| t.sessions.is_empty() && t.views.is_empty() && t.closing.is_empty()));
    }

    /// Une session inconnue : rien ne s'ouvre ailleurs.
    #[gpui_kit::test]
    async fn session_inconnue(cx: &mut TestAppContext) {
        fresh_with(cx, options());
        let t = cx.update(|cx| folder_of("desk-1795942800000-zzzzzz", cx));
        assert_eq!(wait(t, cx).await, Err("This window does not know this session".into()));
    }

    /// release.test.ts « archiver ferme aussi les terminaux de la session » (par le crochet du store).
    #[gpui_kit::test]
    async fn archiver_ferme_les_terminaux(cx: &mut TestAppContext) {
        let s = fresh_with(cx, options());
        cx.update(TaskTerminals::init);
        let id = session(&s, cx, "C:/Projets/inser", Placement::Worktree).await;
        let tabs = cx.update(ReviewTabs::global);
        let n = tabs.update(cx, |t, cx| t.open_terminal(&id, cx));
        assert!(act(&s, cx, |s, cx| s.archive_session(&id, cx)));
        settle(cx);
        assert!(!tabs.read_with(cx, |t, _| t.tabs(&id).open.contains(&ReviewTab::Terminal { id: n })));
    }
}
