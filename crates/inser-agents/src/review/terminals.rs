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

mod bash;
pub use bash::LocalTerminal;

use inser_core::i18n::tr;
use inser_core::tr_format;

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use futures::StreamExt;
use futures::channel::oneshot;
use gpui_kit::{App, AppContext, Context, Entity, EventEmitter, Global, Task};

use super::folder::{SessionCheckout, TerminalFolder, origin_branch, terminal_folder};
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
    /// Une ligne d'information du processus. Les refus de lancement restent dans l'en-tête.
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
    /// Droits éphémères, non restaurés. Le numéro de l’onglet n’est jamais réutilisé.
    local: HashMap<u64, LocalTerminal>,
    /// Identité vérifiée de la copie distincte du Kernel, jusqu'à la fermeture.
    checkouts: HashMap<u64, SessionCheckout>,
    local_watch: Option<gpui_kit::Subscription>,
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
    let read = resolve_folder(task_id, false, cx);
    cx.spawn(async move |_| match read.await {
        Ok(resolved) => (Ok(resolved.folder), resolved.origin),
        Err(error) => (Err(error), None),
    })
}

struct Resolved {
    folder: String,
    origin: Option<String>,
    checkout: Option<SessionCheckout>,
}

fn unverified_terminal() -> String {
    tr(
        "The local Kernel could not verify this copy. Open a terminal in a verified session.",
        "Le Kernel local n’a pas pu vérifier cette copie. Ouvre un terminal dans une session vérifiée.",
    ).into()
}

fn resolve_folder(task_id: &str, manual: bool, cx: &mut App) -> Task<Result<Resolved, String>> {
    let store = AgentsStore::global(cx);
    let s = store.read(cx);
    let Some(task) = s.tasks.get(task_id).cloned() else {
        return Task::ready(Err(tr("This window does not know this session", "session inconnue de la fenêtre").into()));
    };
    if manual && let Some(remade) = s.released_copy(task_id) {
        return Task::ready(Err(super::actions::release::released_text(remade)));
    }
    let key = s.preview.task_key();
    let epoch = s.epoch;
    let connection = s.connection_generation();
    let profile = s.draft_profile();
    let placement = s.meta.get(task_id).and_then(|m| m.placement);
    let client = harness_client(cx);
    let managed = super::folder::own_kernel_copy(task_id, &task.repo);
    if managed {
        // Les dossiers de démonstration sont ceux de la machine simulée.
        let valid = if client.mock().is_some() {
            crate::harness::mock::modules::is_absolute_path(&task.repo)
                && !task.repo.chars().any(char::is_control)
                && !task.repo.split(['/', '\\']).any(|s| matches!(s, "." | ".."))
        } else {
            super::folder::local_folder_path(&task.repo)
        };
        if !valid {
            return Task::ready(Err(super::folder::unverified_folder()));
        }
    }
    let task_id = task_id.to_string();
    cx.spawn(async move |cx| {
        let records = client.journal(JournalCall {
            limit: if manual { 2 } else { 1 }, kind: Some("task.created".into()), task_id: Some(task_id.clone()), ..Default::default()
        }).await.ok().unwrap_or_default();
        if manual && records.len() > 1 {
            return Err(unverified_terminal());
        }
        let created = records.first();
        if let Some(event) = created {
            store.update(cx, |s, cx| {
                s.preview.remember(key, std::slice::from_ref(event), cx);
            });
        }
        // Un chemin lu ou reconstitué n'autorise jamais le lancement d'un shell
        // dans une copie distincte. La variante sur place, elle, travaille dans repo.
        let in_place = created.and_then(|e| e.payload.get("inPlace")).and_then(|v| v.as_bool());
        if manual && !managed && in_place.is_none() && placement == Some(crate::harness::Placement::Worktree) {
            return Err(unverified_terminal());
        }
        let mut folder = terminal_folder(&task_id, &task.repo, created, placement, None);
        let linked = in_place == Some(false) || matches!(&folder, TerminalFolder::Folder(path) if path != &task.repo);
        let checkout = if manual && linked {
            let event = created.ok_or_else(unverified_terminal)?;
            // Le journal de création peut précéder le contrat d'identité du dossier.
            // Il permet de reconnaître une libération, jamais de lancer le shell.
            if let Some(checked) = super::actions::release::linked_release(&task_id, &task.repo, Some(event), None, cx).await {
                store.update(cx, |s, cx| {
                    if s.epoch == epoch && s.connection_generation() == connection && s.draft_profile() == profile {
                        s.record_linked_release(&task_id, checked, cx);
                    }
                });
            }
            if let Some(remade) = store.read_with(cx, |s, _| s.released_copy(&task_id)) {
                return Err(super::actions::release::released_text(remade));
            }
            let copy = SessionCheckout::session(&task_id, &task.repo, event, &client, epoch, connection, cx)
                .await.ok_or_else(unverified_terminal)?;
            folder = TerminalFolder::Folder(copy.folder().to_owned());
            Some(copy)
        } else {
            // Bash ne nomme au journal aucun dossier pour une session sans projet : ce n'est pas la
            // copie d'un projet, et lui seul sait où elle travaille.
            let loose = !manual && task.repo.is_empty() && matches!(folder, TerminalFolder::Error(_));
            if loose && let Ok(path) = client.session_folder(crate::harness::TaskCall::new(&task_id)).await && super::folder::local_folder_path(&path) {
                folder = TerminalFolder::Folder(path);
            }
            if matches!(folder, TerminalFolder::Error(_)) && !managed {
                let data_dir = client.harness_status().await.ok().and_then(|s| s.data_dir);
                folder = terminal_folder(&task_id, &task.repo, created, placement, data_dir.as_deref());
            }
            if manual && matches!(&folder, TerminalFolder::Folder(path) if path != &task.repo) {
                return Err(unverified_terminal());
            }
            None
        };
        let current = store.read_with(cx, |s, cx| {
            AgentsStore::try_global(cx).as_ref() == Some(&store)
                && crate::harness::current_harness_client(cx).is_some_and(|c| c.same(&client))
                && s.epoch == epoch && s.draft_profile() == profile && s.released_copy(&task_id).is_none()
                && s.tasks.get(&task_id).is_some_and(|t| t.repo == task.repo)
        });
        if !current {
            return Err(tr("Session changed. Reopen it.", "La session a changé. Rouvre-la.").into());
        }
        match folder {
            TerminalFolder::Folder(folder) => {
                let origin = origin_branch(&task_id, created, &folder);
                Ok(Resolved { folder, origin, checkout })
            }
            TerminalFolder::Error(error) => Err(error),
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
        this.update(cx, |t, cx| {
            t.release_hook = Some((store.downgrade(), id));
            t.local_watch = Some(cx.observe(&store, |t, _, cx| t.revoke_stale(cx)));
            t.revoke_stale(cx);
        });
    }

    fn current(&self, id: u64, cx: &App) -> bool {
        match self.local.get(&id) {
            Some(local) => local.current(cx),
            None => !LocalTerminal::bash(cx) && self.checkouts.get(&id).is_none_or(|copy| copy.session_current(cx)),
        }
    }

    fn selected_copy(copy: &SessionCheckout, id: u64, cx: &mut App) -> bool {
        let task = &copy.proof.task_id;
        if !copy.session_current(cx) || !LocalTerminal::task_visible(task, cx) {
            return false;
        }
        crate::review::tabs::active_tab(&ReviewTabs::global(cx).read(cx).tabs(task)) == &ReviewTab::Terminal { id }
    }

    fn revoke_stale(&mut self, cx: &mut Context<Self>) {
        let mut stale: Vec<_> = self.local.iter().filter_map(|(&id, local)| {
            let pending = self.sessions.get(&id).is_none_or(|s| s.pty.is_none() && !s.exited);
            (!local.current(cx) || (pending && !local.selected(id, cx))).then_some(id)
        }).collect();
        if LocalTerminal::bash(cx) {
            stale.extend(self.sessions.keys().filter(|id| !self.local.contains_key(id)).copied());
        } else {
            stale.extend(self.checkouts.iter().filter_map(|(&id, copy)| (!copy.session_current(cx)).then_some(id)));
        }
        for id in stale {
            self.close_terminal(id, cx).detach();
        }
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

    /// L’émulateur et sa sélection ne suivent jamais un changement de session ou de profil.
    pub fn can_interact(&self, id: u64, task_id: &str, cx: &App) -> bool {
        if matches!(self.views.get(&id), Some(TermView::Error { .. })) {
            return false;
        }
        match self.local.get(&id) {
            Some(local) => local.task_id == task_id && local.current(cx)
                && self.sessions.get(&id).is_some_and(|s| s.task_id == task_id && !s.disposed && s.pty.is_some()),
            None => self.current(id, cx) && self.checkouts.get(&id).is_none_or(|copy| copy.proof.task_id == task_id),
        }
    }

    /// Lance le shell du terminal `id` de `task_id` (une fois), à la taille de son émulateur.
    pub fn start(&mut self, id: u64, task_id: &str, cols: u16, rows: u16, cx: &mut Context<Self>) {
        if self.sessions.contains_key(&id) {
            return;
        }
        let local = self.local.get(&id).cloned();
        if !self.current(id, cx) || local.as_ref().is_some_and(|l| l.task_id != task_id || !l.selected(id, cx)) {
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
        let found = match local {
            Some(local) => cx.spawn(async move |_, _| local.folder().await.map(|(folder, identity)| (folder, identity, None))),
            None => {
                let folder = resolve_folder(task_id, true, cx);
                cx.spawn(async move |_, _| folder.await.map(|resolved| {
                    let identity = resolved.checkout.as_ref().map(|copy| copy.proof.identity.clone());
                    (resolved.folder, identity, resolved.checkout)
                }))
            }
        };
        let timeout = cx.background_executor().timer(Duration::from_secs(8));
        let start = cx.spawn(async move |this, cx| {
            let found = match futures::future::select(found, timeout).await {
                futures::future::Either::Left((found, _)) => found,
                futures::future::Either::Right(_) => Err(tr(
                    "Folder verification timed out. Try opening a new terminal.",
                    "Le délai de vérification du dossier est dépassé. Rouvre un terminal.",
                ).into()),
            };
            let spawn = this.update(cx, |t, cx| {
                if !t.current(id, cx) || t.local.get(&id).is_some_and(|l| !l.selected(id, cx))
                    || matches!(&found, Ok((_, _, Some(copy))) if !Self::selected_copy(copy, id, cx))
                {
                    t.close_terminal(id, cx).detach();
                }
                if t.sessions.get(&id).is_none_or(|s| s.disposed) {
                    // Fermé avant d'avoir un shell : il n'en aura pas.
                    t.launch_ended(id);
                    return None;
                }
                match found {
                    Err(error) => {
                        if let Some(s) = t.sessions.get_mut(&id) {
                            s.exited = true;
                            s.queue.clear();
                        }
                        t.set_view(id, Some(TermView::Error { error }), cx);
                        None
                    }
                    Ok((folder, identity, checkout)) => {
                        if let Some(s) = t.sessions.get_mut(&id) {
                            s.folder = Some(folder.clone());
                            if let Some(copy) = checkout {
                                s.queue.clear();
                                t.checkouts.insert(id, copy);
                            }
                        }
                        t.set_view(id, Some(TermView::Running { folder: folder.clone(), shell: None }), cx);
                        Some((folder, identity, cx.try_global::<inser_ui::core::CoreHandle>().is_some()))
                    }
                }
            });
            let Ok(Some((folder, identity, core))) = spawn else { return };
            let (sink, mut events) = inser_ui::core::sink_channel::<inser_core::commands::TerminalEvent>();
            let launched: Result<inser_core::commands::TerminalInfo, String> = if core {
                let cwd = folder.clone();
                let run = cx.update(|cx| {
                    inser_ui::core::run(cx, move |c| async move {
                        match identity {
                            #[cfg(any(target_os = "linux", target_os = "macos"))]
                            Some(id) => inser_core::commands::terminal_spawn_verified(&c.app, cwd, id, cols, rows, sink).await,
                            #[cfg(not(any(target_os = "linux", target_os = "macos")))]
                            Some(_) => return Err(tr("Local terminal unavailable", "Terminal local indisponible").into()),
                            None => inser_core::commands::terminal_spawn(&c.app, inser_core::commands::LOCAL.into(), Some(PathBuf::from(cwd)), cols, rows, sink).await,
                        }.map_err(|e| e.to_string())
                    })
                });
                run.await
            } else {
                Err(tr("Terminal unavailable outside the app", "terminal indisponible hors de l'application").into())
            };
            let keep = this.update(cx, |t, cx| {
                if !t.current(id, cx) || t.checkouts.get(&id).is_some_and(|copy| !Self::selected_copy(copy, id, cx)) {
                    t.close_terminal(id, cx).detach();
                }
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
                            s.queue.clear();
                        }
                        t.launch_ended(id);
                        if !disposed {
                            // Jamais un autre dossier à la place.
                            let error = tr_format!("Could not start the shell in {folder}: {e}", "Impossible de lancer le shell dans {folder} : {e}");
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
        if !self.current(id, cx) {
            self.close_terminal(id, cx).detach();
        }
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

    /// Les frappes de l’émulateur n’attendent jamais l’attestation de Bash.
    pub fn write(&mut self, id: u64, data: String, cx: &mut Context<Self>) {
        if !self.current(id, cx) || self.local.get(&id).is_some_and(|l| !l.selected(id, cx)) {
            return;
        }
        let Some(session) = self.sessions.get_mut(&id) else { return };
        if session.exited || session.disposed {
            return;
        }
        match session.pty {
            None if self.local.contains_key(&id) || self.checkouts.contains_key(&id) => {}
            None => session.queue.push(data),
            Some(pty) => core_call(cx, move |c| async move { inser_core::commands::terminal_write(&c.app, pty, data).await.map_err(|e| e.to_string()) }),
        }
    }

    /// La taille de l'émulateur (à ne passer qu'après un court délai de stabilisation, 50 ms dans l'original).
    pub fn resize(&mut self, id: u64, cols: u16, rows: u16, cx: &mut Context<Self>) {
        if !self.current(id, cx) { return }
        let Some(pty) = self.sessions.get(&id).filter(|s| !s.exited && !s.disposed).and_then(|s| s.pty) else { return };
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
            if let Some(local) = self.local.remove(&id) {
                ReviewTabs::global(cx).update(cx, |tabs, cx| tabs.close(&local.task_id, &tab_key(&ReviewTab::Terminal { id }), cx));
            }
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
                t.local.remove(&id);
                t.checkouts.remove(&id);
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
                self.local.remove(&id);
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

    #[gpui_kit::test]
    async fn dev_ins_182_un_onglet_bash_restaure_n_ouvre_rien_et_ne_retient_aucune_frappe(cx: &mut TestAppContext) {
        let store = fresh_with(cx, options());
        let id = session(&store, cx, "/projet", Placement::Folder).await;
        store.update(cx, |s, _| s.bash = true);
        let terms = cx.update(TaskTerminals::global);
        terms.update(cx, |t, cx| {
            t.start(42, &id, 80, 24, cx);
            t.write(42, "texte ancien".into(), cx);
            assert!(t.sessions.is_empty(), "Aucun shell, aucune frappe sans clic ni attestation");
        });
    }

    #[gpui_kit::test]
    async fn dev_ins_212_un_chemin_lu_ne_suffit_pas_a_lancer_un_terminal_local(cx: &mut TestAppContext) {
        let s = fresh_with(cx, options());
        let id = session(&s, cx, "C:/Projets/inser", Placement::Worktree).await;
        // La fiche sait afficher le chemin issu du journal même avant le contrat de preuve.
        let display = cx.update(|cx| folder_of(&id, cx));
        assert!(wait(display, cx).await.unwrap().contains("worktrees"));
        let launch = cx.update(|cx| resolve_folder(&id, true, cx));
        assert_eq!(wait(launch, cx).await.err(), Some(unverified_terminal()));
        // Une session sur place continue à utiliser son propre projet, sans preuve de copie.
        let direct = session(&s, cx, "/direct", Placement::Folder).await;
        let launch = cx.update(|cx| resolve_folder(&direct, true, cx));
        let direct = wait(launch, cx).await.unwrap();
        assert_eq!(direct.folder, "/direct");
        assert!(direct.checkout.is_none());
    }

    /// DEV-INS-307 : Bash annonce une session sans projet avec un dépôt vide et `inPlace: false`. La
    /// fiche et le navigateur de l'agent lisaient alors `<données>/worktrees/<id>`, qui n'existe pas.
    #[gpui_kit::test]
    async fn dev_ins_307_une_session_bash_sans_projet_travaille_ou_bash_le_dit(cx: &mut TestAppContext) {
        let s = fresh_with(cx, options());
        let id = session(&s, cx, "/projet", Placement::Folder).await;
        s.update(cx, |s, _| {
            s.bash = true;
            s.tasks.get_mut(&id).unwrap().repo = String::new();
            s.meta.remove(&id);
        });
        let mock = cx.update(|cx| harness_client(cx).mock().unwrap().clone());
        let task = id.clone();
        mock.set_override("harness_journal", Some(std::sync::Arc::new(move |_, _| {
            let event = serde_json::json!([{ "seq": 1, "tsMs": 1, "taskId": task, "kind": "task.created", "payload": { "repo": "", "inPlace": false, "worktree": null, "base": null } }]);
            Box::pin(async move { Ok(event) })
        })));
        let answer = |mock: &crate::harness::mock::MockHarness, path: &'static str| {
            mock.set_override("harness_session_folder", Some(std::sync::Arc::new(move |_, _| Box::pin(async move { Ok(serde_json::Value::from(path)) }))));
        };
        answer(&mock, "/donnees/scratch/fil");
        let read = cx.update(|cx| folder_of(&id, cx));
        assert_eq!(wait(read, cx).await.unwrap(), "/donnees/scratch/fil");
        // Un chemin douteux n'est pas suivi, et aucun shell ne part d'un chemin lu.
        answer(&mock, "/donnees/../ailleurs");
        let read = cx.update(|cx| folder_of(&id, cx));
        assert_ne!(wait(read, cx).await.ok().as_deref(), Some("/donnees/../ailleurs"));
        answer(&mock, "/donnees/scratch/fil");
        let launch = cx.update(|cx| resolve_folder(&id, true, cx));
        assert!(wait(launch, cx).await.is_err());
    }

    #[gpui_kit::test]
    async fn dev_ins_212_copie_liberee_sans_saisie_ni_lancement(cx: &mut TestAppContext) {
        let s = fresh_with(cx, options());
        let id = session(&s, cx, "/projet", Placement::Worktree).await;
        s.update(cx, |s, _| {
            let task = s.tasks.get_mut(&id).unwrap();
            task.state = crate::harness::TaskState::Closed;
            s.changes.insert(id.clone(), crate::store::ChangesSlot::Released { origin: task.repo.clone(), path: task.repo.clone(), remade: true, managed: None });
            assert_eq!(s.released_copy(&id), Some(true));
        });
        let terms = cx.update(TaskTerminals::global);
        let tabs = cx.update(ReviewTabs::global);
        let n = tabs.update(cx, |t, cx| t.open_terminal(&id, cx));
        terms.update(cx, |t, cx| {
            t.start(n, &id, 80, 24, cx);
            t.write(n, "frappe".into(), cx);
        });
        settle(cx);
        terms.read_with(cx, |t, cx| {
            let view = t.views.get(&n);
            assert!(matches!(view, Some(TermView::Error { error }) if error.contains("Worktree freed")), "{view:?}");
            assert!(!t.can_interact(n, &id, cx));
            let session = &t.sessions[&n];
            assert!(session.folder.is_none() && session.pty.is_none() && session.queue.is_empty());
        });
    }

    /// Hors de l'application : le dossier est résolu, le lancement le dit ; fermer emporte l'onglet.
    #[gpui_kit::test]
    async fn dossier_resolu_puis_fermeture(cx: &mut TestAppContext) {
        let s = fresh_with(cx, options());
        let id = session(&s, cx, "C:/Projets/inser", Placement::Folder).await;
        let terms = cx.update(TaskTerminals::global);
        let tabs = cx.update(ReviewTabs::global);
        let n = tabs.update(cx, |t, cx| t.open_terminal(&id, cx));
        terms.update(cx, |t, cx| t.start(n, &id, 80, 24, cx));
        assert_eq!(terms.read_with(cx, |t, _| t.views.get(&n).cloned()), Some(TermView::Resolving));
        settle(cx);
        let view = terms.read_with(cx, |t, _| t.views.get(&n).cloned());
        assert!(matches!(&view, Some(TermView::Error { error }) if error.contains("Terminal unavailable outside the app") && error.contains("C:/Projets/inser")), "{view:?}");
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

    #[gpui_kit::test]
    async fn dev_ins_187_dossier_de_la_variante_apres_relance_sans_meta(cx: &mut TestAppContext) {
        use crate::harness::{ForkView, TaskView};
        use serde_json::json;
        let s = fresh_with(cx, options());
        let mock = mock(cx);
        let id = "desk-1795942800000-variante";
        let folder = format!("/projet.worktrees/kernel-{id}/interface");
        s.update(cx, |s, cx| {
            s.link = crate::store::HarnessLink::Ready;
            let source: TaskView = serde_json::from_value(json!({
                "taskId":"desk-source", "repo":"/projet/interface", "engine":"claude", "state":"idle"
            })).unwrap();
            s.tasks.insert(source.task_id.clone(), source);
            s.adopt_fork("desk-source", ForkView {
                task_id: id.into(), source: "desk-source".into(), checkpoint: String::new(),
                turn: Some(12), repo: folder.clone(), worktree: true,
            }, cx);
        });
        settle(cx);
        assert!(s.read_with(cx, |s, _| s.works_in_copy(id)));
        assert_eq!(s.read_with(cx, |s, _| s.meta[id].placement), Some(Placement::Folder));
        mock.set_override("harness_journal", Some(std::sync::Arc::new(move |_, _| {
            Box::pin(std::future::ready(Ok(json!([{
                "taskId":id, "seq":854, "tsMs":1, "kind":"task.created",
                "payload":{"truncated":format!(r#"{{"forkedFrom":{{"recap":"{}"#, "é".repeat(4072))}
            }]))))
        })));
        mock.clear_calls();
        s.update(cx, |s, _| { s.meta.remove(id); });
        let read = cx.update(|cx| session_folder_of(id, cx));
        assert_eq!(wait(read, cx).await, (Ok(folder.clone()), None));
        assert!(mock.calls_to("harness_status").is_empty());
        mock.set_override("harness_journal", Some(std::sync::Arc::new(|_, _| {
            Box::pin(std::future::ready(Err("charge".into())))
        })));
        let read = cx.update(|cx| folder_of(id, cx));
        assert_eq!(wait(read, cx).await, Ok(folder));
        let stale = cx.update(|cx| folder_of(id, cx));
        s.update(cx, |s, _| s.epoch += 1);
        assert!(wait(stale, cx).await.is_err(), "une lecture d’une autre connexion doit être ignorée");
        s.update(cx, |s, _| s.tasks.get_mut(id).unwrap().repo.push_str("/../ailleurs"));
        let invalid = cx.update(|cx| folder_of(id, cx));
        assert!(wait(invalid, cx).await.is_err());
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
