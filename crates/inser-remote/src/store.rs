//! Remote SSH (features/remote/store.ts) : hôtes, connexions par machine (une par hôte,
//! partagée par ses dossiers), dialogues d'authentification un à la fois, choix d'un dossier
//! distant, perte et reprise d'une connexion.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use futures::FutureExt;
use futures::StreamExt;
use futures::channel::oneshot;
use futures::future::LocalBoxFuture;
use gpui_kit::{Action, App, AppContext, AsyncApp, Context, Entity, EventEmitter, Global, WeakEntity};
use inser_core::backend::ssh::{ConnectError, SecretPrompt, SessionEvent, SessionInfo};
use inser_core::remote::{ConnectStep, HostList};
use inser_ui::actions::{AddRemoteFolder, MachineOffline, RemountMachine, RemoveMachineFolders};
use inser_ui::hooks::ConnectOutcome;
use inser_ui::workspace::{WorkspaceEvent, WorkspaceHandle};

use crate::connect_queue::{AttemptInfo, AuthQueue, Inflight, Turn, needs_interactive_retry, stale_attempts};
use crate::model::{self, ConnStatus, Connection, OpenMode, Recent, Target};
use crate::path_complete::Candidate;

/// Dialogue de connexion montré (celui du détenteur de la file d'authentification).
#[derive(Clone, Debug)]
pub enum Flow {
    Connecting {
        label: String,
    },
    HostKey {
        label: String,
        token: u32,
        host: String,
        port: u16,
        fingerprint: String,
        algorithm: String,
        other_types: bool,
    },
    Secret {
        label: String,
        token: u32,
        prompt: SecretPrompt,
    },
    Error {
        label: String,
        error: ConnectError,
    },
}

/// Sélecteur de dossier distant.
#[derive(Clone, Debug)]
pub struct Picker {
    /// Machine rattachée dont on parcourt les dossiers.
    pub machine: String,
    pub info: SessionInfo,
    pub target: Target,
    pub label: String,
    pub mode: OpenMode,
    pub path: String,
    pub entries: Vec<Candidate>,
    pub loading: bool,
    pub error: Option<String>,
}

/// Options d'une connexion. `interactive` : demandée par l'utilisateur (dialogue « Connexion… »
/// et dialogue d'erreur avec « Réessayer ») ; sinon (montage d'un dossier) seuls l'empreinte et
/// les secrets sont demandés.
#[derive(Clone, Debug, Default)]
pub struct ConnectOptions {
    pub label: Option<String>,
    pub interactive: bool,
}

/// Réponse de l'utilisateur au dialogue montré.
#[derive(Debug)]
enum Reply {
    Trust,
    Secret(Option<String>),
    Cancel,
    Retry,
}

/// Tentative qui détient le dialogue.
struct Holder {
    turn: Turn,
    cancelled: Cell<bool>,
    reply: RefCell<Option<oneshot::Sender<Reply>>>,
}

/// Tentative en cours pour une cible (partagée par toutes ses demandes).
#[derive(Default)]
struct AttemptState {
    info: AttemptInfo,
    /// Demande de tour dans la file d'authentification (pour l'abandonner).
    request: Option<u64>,
    /// Dialogue détenu, le cas échéant.
    holder: Option<Rc<Holder>>,
}

/// Connexion aboutie, pas encore rattachée.
struct Established {
    session: u32,
    info: SessionInfo,
    machine: String,
}

enum Attempt {
    Done(Established),
    Cancelled,
    Failed(ConnectError),
}

fn failure(message: impl Into<String>) -> ConnectError {
    ConnectError::Other { message: message.into() }
}

/// Changement notable, pour les vues.
#[derive(Clone, Debug)]
pub enum RemoteEvent {
    Changed,
}

pub struct Remote {
    pub hosts: Option<HostList>,
    pub hosts_error: Option<String>,
    pub recents: Vec<Recent>,
    /// Alias de `~/.ssh/config` supprimés dans inser (la config n'est jamais modifiée).
    pub hidden_hosts: Vec<String>,
    pub flow: Option<Flow>,
    /// Connexions rattachées, dans l'ordre d'ouverture.
    pub connections: Vec<Connection>,
    pub picker: Option<Picker>,
    queue: AuthQueue,
    inflight: Inflight<ConnectOutcome>,
    holder: Option<Rc<Holder>>,
    /// Par `target_key`.
    attempts: HashMap<String, Rc<RefCell<AttemptState>>>,
    /// Lecture de dossier en cours dans le sélecteur (la dernière l'emporte).
    browse_seq: u64,
    recents_path: Option<std::path::PathBuf>,
    hidden_path: Option<std::path::PathBuf>,
    _workspace: Option<gpui_kit::Subscription>,
}

impl EventEmitter<RemoteEvent> for Remote {}

/// Le store de l'application : `RemoteHandle::get(cx)`.
pub struct RemoteHandle(pub Entity<Remote>);

impl Global for RemoteHandle {}

impl RemoteHandle {
    pub fn get(cx: &App) -> Entity<Remote> {
        cx.global::<RemoteHandle>().0.clone()
    }

    pub fn try_get(cx: &App) -> Option<Entity<Remote>> {
        cx.try_global::<RemoteHandle>().map(|h| h.0.clone())
    }
}

/// Enregistre une liste dans le dossier de données. Stockage indisponible : la liste reste en
/// mémoire.
fn save_json<T: serde::Serialize + ?Sized>(path: Option<&std::path::Path>, value: &T) {
    let Some(path) = path else { return };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(json) = serde_json::to_string(value) {
        let _ = std::fs::write(path, json);
    }
}

/// Dispatche une action sur la fenêtre active (gérée par le propriétaire du workspace).
pub(crate) fn dispatch(action: Box<dyn Action>, cx: &mut App) {
    let window = cx.active_window().or_else(|| cx.windows().first().copied());
    if let Some(window) = window {
        let _ = window.update(cx, move |_, window, cx| window.dispatch_action(action, cx));
    }
}

impl Remote {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let recents_path = inser_ui::core::paths().data_dir.map(|d| d.join("ssh-recents.json"));
        let recents = recents_path
            .as_ref()
            .and_then(|p| {
                if p.exists() {
                    std::fs::read_to_string(p).ok()
                } else {
                    // Pas encore de fichier natif : récents repris de l'app Tauri (`inser.ssh.recents`).
                    inser_ui::core::archived_local_storage(p.parent()?, "inser.ssh.recents")
                }
            })
            .map(|json| model::parse_recents(&json))
            .unwrap_or_default();
        let hidden_path = inser_ui::core::paths().data_dir.map(|d| d.join("ssh-hidden-hosts.json"));
        // Fichier absent ou illisible : aucun hôte supprimé.
        let hidden_hosts = hidden_path
            .as_ref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .map(|json| model::parse_hidden_hosts(&json))
            .unwrap_or_default();
        let workspace = cx.try_global::<WorkspaceHandle>().map(|h| h.0.clone()).map(|ws| {
            cx.subscribe(&ws, |this, _, event, cx| {
                if matches!(event, WorkspaceEvent::FoldersChanged) {
                    this.prune(cx);
                    cx.notify();
                }
            })
        });
        Self {
            hosts: None,
            hosts_error: None,
            recents,
            hidden_hosts,
            flow: None,
            connections: Vec::new(),
            picker: None,
            queue: AuthQueue::default(),
            inflight: Inflight::default(),
            holder: None,
            attempts: HashMap::new(),
            browse_seq: 0,
            recents_path,
            hidden_path,
            _workspace: workspace,
        }
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        cx.emit(RemoteEvent::Changed);
        cx.notify();
    }

    pub fn connection(&self, machine: &str) -> Option<&Connection> {
        self.connections.iter().find(|c| c.machine == machine)
    }

    fn connection_mut(&mut self, machine: &str) -> Option<&mut Connection> {
        self.connections.iter_mut().find(|c| c.machine == machine)
    }

    /// Connexions perdues (bandeau, commande « reconnecter »).
    pub fn lost_connections(&self) -> Vec<Connection> {
        self.connections.iter().filter(|c| c.status != ConnStatus::Connected).cloned().collect()
    }

    pub fn loaded_hosts(&mut self, cx: &mut Context<Self>) {
        let core = inser_ui::core::CoreHandle::get(cx);
        match inser_core::remote::ssh_hosts(&core.app) {
            Ok(hosts) => {
                self.hosts = Some(hosts);
                self.hosts_error = None;
            }
            Err(e) => self.hosts_error = Some(e.to_string()),
        }
        self.changed(cx);
    }

    // --- Connexion d'une machine --------------------------------------------------------------

    /// Perte d'une connexion : seule la connexion rattachée de sa machine compte.
    fn on_lost(&mut self, session: u32, message: String, cx: &mut Context<Self>) {
        let Some(connection) = self.connections.iter_mut().find(|c| c.session == session) else {
            return;
        };
        if connection.status == ConnStatus::Lost {
            return;
        }
        connection.status = ConnStatus::Lost;
        connection.lost_message = Some(message.clone());
        let machine = connection.machine.clone();
        dispatch(Box::new(MachineOffline { machine, message }), cx);
        self.changed(cx);
    }

    /// Rend le dialogue au suivant de la file.
    fn release_holder(&mut self, h: &Rc<Holder>, cx: &mut Context<Self>) {
        if self.holder.as_ref().is_some_and(|cur| Rc::ptr_eq(cur, h)) {
            self.holder = None;
            self.flow = None;
            self.changed(cx);
        }
        h.turn.release();
    }

    /// Répond au dialogue montré.
    fn answer(&mut self, reply: Reply) {
        if let Some(h) = &self.holder
            && let Some(tx) = h.reply.borrow_mut().take() {
                let _ = tx.send(reply);
            }
    }

    pub fn trust_host(&mut self) {
        self.answer(Reply::Trust);
    }

    pub fn answer_secret(&mut self, secret: Option<String>) {
        self.answer(Reply::Secret(secret));
    }

    pub fn retry(&mut self) {
        self.answer(Reply::Retry);
    }

    pub fn cancel_flow(&mut self, cx: &mut Context<Self>) {
        let Some(h) = self.holder.clone() else {
            return;
        };
        h.cancelled.set(true);
        let tx = h.reply.borrow_mut().take();
        match tx {
            Some(tx) => {
                let _ = tx.send(Reply::Cancel);
            }
            // En attente du Rust : le dialogue se ferme tout de suite, la suite de la tentative
            // constate l'annulation.
            None => self.release_holder(&h, cx),
        }
    }

    /// Connecte (ou réutilise) la machine de `target` et la rattache. Deux demandes pour la
    /// même cible partagent la même tentative.
    pub fn connect_machine(&mut self, target: Target, options: ConnectOptions, cx: &mut Context<Self>) -> LocalBoxFuture<'static, ConnectOutcome> {
        let key = target.key();
        if let Some(open) = self.connections.iter().find(|c| c.status == ConnStatus::Connected && c.target.key() == key) {
            let machine = open.machine.clone();
            return async move { ConnectOutcome::Connected { machine } }.boxed_local();
        }
        let interactive = options.interactive;
        let label = options.label.unwrap_or_else(|| target.text());
        let this = cx.weak_entity();
        let async_cx = cx.to_async();
        let start = {
            let key = key.clone();
            move || start_attempt(this.clone(), async_cx.clone(), target.clone(), label.clone(), interactive, key.clone())
        };
        let running = self.attempts.get(&key).cloned();
        let inflight = self.inflight.clone();
        if let Some(running) = running.filter(|r| interactive && !r.borrow().info.interactive) {
            // Une tentative silencieuse (montage d'un dossier) est en cours : on la rejoint (elle
            // n'est plus abandonnée d'office) ; si elle échoue, l'utilisateur, qui n'a rien vu, a
            // sa propre tentative : dialogue « Connexion… », erreur et « Réessayer ».
            running.borrow_mut().info.interactive = true;
            let shared = inflight.run(&key, start.clone());
            return async move {
                let outcome = shared.await;
                if !needs_interactive_retry(&outcome) {
                    return outcome;
                }
                inflight.run(&key, start).await
            }
            .boxed_local();
        }
        inflight.run(&key, start).boxed_local()
    }

    /// Se connecte à `target` puis propose de choisir un dossier, qui remplace le workspace
    /// (`Replace`) ou s'y ajoute (`Add`).
    pub fn connect(&mut self, target: Target, label: String, root: Option<String>, mode: OpenMode, cx: &mut Context<Self>) {
        let outcome = self.connect_machine(target, ConnectOptions { label: Some(label.clone()), interactive: true }, cx);
        cx.spawn(async move |this, cx| {
            let ConnectOutcome::Connected { machine } = outcome.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if let Some(connection) = this.connection(&machine).cloned() {
                    this.open_picker(connection, label, root, mode, cx);
                }
            });
        })
        .detach();
    }

    /// Abandonne les tentatives lancées pour des dossiers qui n'existent plus (retirés, autre
    /// workspace) : en attente de leur tour, elles quittent la file ; un dialogue montré se ferme.
    fn prune(&mut self, cx: &mut Context<Self>) {
        let Some(ws) = cx.try_global::<WorkspaceHandle>().map(|h| h.0.clone()) else {
            return;
        };
        let wanted: HashSet<String> =
            ws.read(cx).folders.iter().filter_map(|f| f.remote.as_ref()).map(|r| model::remote_target(r).key()).collect();
        let infos: Vec<(String, AttemptInfo)> = self.attempts.iter().map(|(k, a)| (k.clone(), a.borrow().info)).collect();
        let stale = stale_attempts(infos.iter().map(|(k, a)| (k, *a)), &wanted);
        for key in stale {
            let Some(attempt) = self.attempts.get(&key).cloned() else { continue };
            attempt.borrow_mut().info.abandoned = true;
            let (holder, request) = {
                let a = attempt.borrow();
                (a.holder.clone(), a.request)
            };
            match holder {
                Some(h) if self.holder.as_ref().is_some_and(|cur| Rc::ptr_eq(cur, &h)) => {
                    h.cancelled.set(true);
                    let tx = h.reply.borrow_mut().take();
                    match tx {
                        Some(tx) => {
                            let _ = tx.send(Reply::Cancel);
                        }
                        None => self.release_holder(&h, cx),
                    }
                }
                _ => {
                    if let Some(id) = request {
                        self.queue.abandon(id);
                    }
                }
            }
        }
    }

    /// La machine sert-elle encore (dossier ou sélecteur) ?
    pub fn in_use(&self, machine: &str, cx: &App) -> bool {
        let in_folders = cx
            .try_global::<WorkspaceHandle>()
            .is_some_and(|h| h.0.read(cx).folders.iter().any(|f| f.root.machine == machine));
        in_folders || self.picker.as_ref().is_some_and(|p| p.machine == machine)
    }

    pub fn release_machine(&mut self, machine: &str, cx: &mut Context<Self>) {
        self.connections.retain(|c| c.machine != machine);
        let core = inser_ui::core::CoreHandle::get(cx);
        inser_core::remote::machine_release(&core.app, machine.to_string());
        self.changed(cx);
    }

    // --- Sélecteur de dossier -----------------------------------------------------------------

    fn open_picker(&mut self, connection: Connection, label: String, root: Option<String>, mode: OpenMode, cx: &mut Context<Self>) {
        let home = connection.info.home.clone();
        let path = root.clone().unwrap_or_else(|| home.clone());
        self.picker = Some(Picker {
            machine: connection.machine,
            info: connection.info,
            target: connection.target,
            label,
            mode,
            path: path.clone(),
            entries: Vec::new(),
            loading: true,
            error: None,
        });
        self.changed(cx);
        let browse = self.browse(path, cx);
        cx.spawn(async move |this, cx| {
            browse.await;
            // Dossier mémorisé disparu : on repart du dossier personnel.
            let _ = this.update(cx, |this, cx| {
                let gone = this.picker.as_ref().is_some_and(|p| p.error.is_some() && Some(&p.path) == root.as_ref());
                if gone && root.as_deref() != Some(home.as_str()) {
                    this.browse(home, cx).detach();
                }
            });
        })
        .detach();
    }

    /// Liste les sous-dossiers de `path`. Seule la dernière lecture demandée compte : une
    /// réponse lente d'un dossier quitté entre-temps (saisie rapide) n'écrase pas la liste.
    pub fn browse(&mut self, path: String, cx: &mut Context<Self>) -> gpui_kit::Task<()> {
        let Some(picker) = self.picker.as_mut() else {
            return gpui_kit::Task::ready(());
        };
        self.browse_seq += 1;
        let seq = self.browse_seq;
        let machine = picker.machine.clone();
        // Un autre dossier : l'ancienne liste disparaît, elle ne lui correspond pas.
        if picker.path != path {
            picker.entries.clear();
        }
        picker.path = path.clone();
        picker.loading = true;
        picker.error = None;
        self.changed(cx);
        let read = {
            let machine = machine.clone();
            let path = path.clone();
            inser_ui::core::run(cx, move |c| async move {
                inser_core::commands::fs_read_dir(&c.app, machine, path.into()).await
            })
        };
        cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                let current = seq == this.browse_seq && this.picker.as_ref().is_some_and(|p| p.machine == machine);
                if !current {
                    return;
                }
                let Some(picker) = this.picker.as_mut() else { return };
                picker.loading = false;
                match result {
                    Ok(entries) => {
                        picker.path = path;
                        picker.entries = entries
                            .into_iter()
                            .filter(|e| e.is_dir)
                            .map(|e| Candidate { name: e.name, path: e.path })
                            .collect();
                    }
                    Err(e) => {
                        picker.entries.clear();
                        picker.error = Some(e.to_string());
                    }
                }
                this.changed(cx);
            });
        })
    }

    pub fn close_picker(&mut self, cx: &mut Context<Self>) {
        let Some(picker) = self.picker.take() else {
            return;
        };
        self.changed(cx);
        // Une connexion ouverte pour rien est refermée ; celle d'un dossier reste.
        if !self.in_use(&picker.machine, cx) && self.connection(&picker.machine).is_some() {
            self.release_machine(&picker.machine, cx);
        }
    }

    /// Ouvre le dossier choisi ; `mode` remplace celui du sélecteur.
    pub fn open_folder(&mut self, root: String, mode: Option<OpenMode>, cx: &mut Context<Self>) {
        let Some(picker) = self.picker.clone() else {
            return;
        };
        let path = if root.trim().is_empty() { picker.path.clone() } else { root.trim().to_string() };
        let check = {
            let machine = picker.machine.clone();
            let path = path.clone();
            inser_ui::core::run(cx, move |c| async move {
                inser_core::commands::fs_read_dir(&c.app, machine, path.into()).await
            })
        };
        cx.spawn(async move |this, cx| {
            // Vérifié avant de basculer : un chemin faux ne doit rien casser.
            let result = check.await;
            let _ = this.update(cx, |this, cx| {
                if let Err(e) = result {
                    if let Some(p) = this.picker.as_mut() {
                        p.error = Some(e.to_string());
                    }
                    this.changed(cx);
                    return;
                }
                let replace = mode.unwrap_or(picker.mode) == OpenMode::Replace;
                this.picker = None;
                dispatch(
                    Box::new(AddRemoteFolder {
                        machine: picker.machine.clone(),
                        path: path.clone(),
                        remote: model::remote_tag(&picker.info),
                        replace,
                    }),
                    cx,
                );
                this.remember(picker.target.clone(), picker.label.clone(), path);
                this.changed(cx);
            });
        })
        .detach();
    }

    fn remember(&mut self, target: Target, label: String, root: String) {
        // Hôte supprimé rejoint en saisissant son alias : il revient dans la liste.
        if let Some(hidden) = model::restore_host(&self.hidden_hosts, &target.host) {
            self.hidden_hosts = hidden;
            save_json(self.hidden_path.as_deref(), &self.hidden_hosts);
        }
        self.recents = model::remember(&self.recents, Recent { target, label, root: Some(root) });
        save_json(self.recents_path.as_deref(), &self.recents);
    }

    /// Supprime un récent (retiré de la liste et de `ssh-recents.json`).
    pub fn forget_recent(&mut self, target: &Target, cx: &mut Context<Self>) {
        self.recents = model::forget(&self.recents, target);
        save_json(self.recents_path.as_deref(), &self.recents);
        self.changed(cx);
    }

    /// Supprime un hôte de `~/.ssh/config` dans inser seulement (`ssh-hidden-hosts.json`) :
    /// la config, qui sert aussi à git et au ssh du terminal, n'est pas modifiée.
    pub fn remove_host(&mut self, alias: &str, cx: &mut Context<Self>) {
        self.hidden_hosts = model::hide_host(&self.hidden_hosts, alias);
        save_json(self.hidden_path.as_deref(), &self.hidden_hosts);
        self.changed(cx);
    }

    /// Choisit un dossier sur une machine déjà connectée.
    pub fn pick_folder(&mut self, machine: &str, mode: OpenMode, cx: &mut Context<Self>) {
        let Some(connection) = self.connection(machine).filter(|c| c.status == ConnStatus::Connected).cloned() else {
            return;
        };
        let root = cx.try_global::<WorkspaceHandle>().and_then(|h| {
            h.0.read(cx).folders.iter().find(|f| f.root.machine == machine).map(|f| f.root.path.clone())
        });
        let label = model::session_label(&connection.info);
        self.open_picker(connection, label, root, mode, cx);
    }

    /// Retire du workspace les dossiers de `machine` et ferme sa connexion (le dernier dossier
    /// retiré la libère par le crochet `releaser`).
    pub fn disconnect(&mut self, machine: &str, cx: &mut Context<Self>) {
        let has_folders = cx
            .try_global::<WorkspaceHandle>()
            .is_some_and(|h| h.0.read(cx).folders.iter().any(|f| f.root.machine == machine));
        if self.picker.as_ref().is_some_and(|p| p.machine == machine) {
            self.picker = None;
        }
        if has_folders {
            dispatch(Box::new(RemoveMachineFolders { machine: machine.to_string() }), cx);
        } else if self.connection(machine).is_some() {
            self.release_machine(machine, cx);
        }
        self.changed(cx);
    }

    /// Nouvelle connexion pour une machine perdue ; ses dossiers sont remontés (AC-3.5).
    pub fn reconnect(&mut self, machine: &str, cx: &mut Context<Self>) {
        let Some(connection) = self.connection_mut(machine) else {
            return;
        };
        if connection.status != ConnStatus::Lost {
            return;
        }
        connection.status = ConnStatus::Reconnecting;
        let target = connection.target.clone();
        let label = model::session_label(&connection.info);
        let machine = machine.to_string();
        self.changed(cx);
        let outcome = self.connect_machine(target, ConnectOptions { label: Some(label), interactive: true }, cx);
        cx.spawn(async move |this, cx| {
            if matches!(outcome.await, ConnectOutcome::Connected { .. }) {
                return;
            }
            // Échec ou abandon : la machine reste perdue, ses dossiers hors ligne.
            let _ = this.update(cx, |this, cx| {
                if let Some(c) = this.connection_mut(&machine).filter(|c| c.status == ConnStatus::Reconnecting) {
                    c.status = ConnStatus::Lost;
                    this.changed(cx);
                }
            });
        })
        .detach();
    }

    /// Reconnecte toutes les machines perdues (commande « Remote SSH : reconnecter »).
    pub fn reconnect_all(&mut self, cx: &mut Context<Self>) {
        let lost: Vec<String> =
            self.connections.iter().filter(|c| c.status == ConnStatus::Lost).map(|c| c.machine.clone()).collect();
        for machine in lost {
            self.reconnect(&machine, cx);
        }
    }
}

// --- Tentative de connexion (fil de l'interface) ----------------------------------------------

async fn start_attempt(this: WeakEntity<Remote>, mut cx: AsyncApp, target: Target, label: String, interactive: bool, key: String) -> ConnectOutcome {
    let attempt = Rc::new(RefCell::new(AttemptState { info: AttemptInfo { interactive, abandoned: false }, ..Default::default() }));
    let _ = this.update(&mut cx, |r, _| r.attempts.insert(key.clone(), attempt.clone()));
    let result = establish(&this, &mut cx, &target, &label, interactive, &attempt).await;
    let outcome = match result {
        Attempt::Cancelled => ConnectOutcome::Cancelled,
        Attempt::Failed(e) => ConnectOutcome::Error(e.message().to_string()),
        Attempt::Done(done) => {
            let session = done.session;
            match adopt(&this, &mut cx, &target, done).await {
                Ok(machine) => ConnectOutcome::Connected { machine },
                Err(e) => {
                    // Connexion non rattachée : refermée (sans effet si elle l'a été).
                    cx.update(|cx| {
                        let core = inser_ui::core::CoreHandle::get(cx);
                        inser_core::remote::ssh_cancel(&core.app, session);
                    });
                    ConnectOutcome::Error(e)
                }
            }
        }
    };
    let _ = this.update(&mut cx, |r, _| {
        if r.attempts.get(&key).is_some_and(|a| Rc::ptr_eq(a, &attempt)) {
            r.attempts.remove(&key);
        }
    });
    outcome
}

/// État propre à une tentative : dialogue détenu, connexion obtenue.
struct Own {
    holder: Option<Rc<Holder>>,
    session: Rc<Cell<Option<u32>>>,
}

/// Ouvre une connexion jusqu'au bout (empreinte, secrets), sans la rattacher. Un dialogue
/// n'est montré qu'à son tour dans la file d'authentification.
async fn establish(
    this: &WeakEntity<Remote>,
    cx: &mut AsyncApp,
    target: &Target,
    label: &str,
    interactive: bool,
    attempt: &Rc<RefCell<AttemptState>>,
) -> Attempt {
    loop {
        let mut own = Own { holder: None, session: Rc::new(Cell::new(None)) };
        let result = run_attempt(this, cx, target, label, interactive, attempt, &mut own).await;
        match result {
            Ok(attempt) => {
                release(this, cx, own.holder.take());
                return attempt;
            }
            Err(message) => {
                let cancelled = attempt.borrow().info.abandoned || own.holder.as_ref().is_some_and(|h| h.cancelled.get());
                if cancelled {
                    release(this, cx, own.holder.take());
                    return Attempt::Cancelled;
                }
                let error = failure(message);
                if !interactive {
                    release(this, cx, own.holder.take());
                    return Attempt::Failed(error);
                }
                let reply = ask(this, cx, attempt, &mut own, Flow::Error { label: label.to_string(), error: error.clone() }).await;
                // Nouvelle tentative : elle reprend sa place dans la file.
                release(this, cx, own.holder.take());
                {
                    let mut a = attempt.borrow_mut();
                    a.holder = None;
                    a.request = None;
                }
                if !matches!(reply, Reply::Retry) {
                    return Attempt::Failed(error);
                }
            }
        }
    }
}

fn release(this: &WeakEntity<Remote>, cx: &mut AsyncApp, holder: Option<Rc<Holder>>) {
    if let Some(h) = holder
        && this.update(cx, |r, cx| r.release_holder(&h, cx)).is_err() {
            h.turn.release();
        }
}

/// Prend la main dans la file (une fois par tentative).
async fn take(this: &WeakEntity<Remote>, cx: &mut AsyncApp, attempt: &Rc<RefCell<AttemptState>>, own: &mut Own) -> Option<Rc<Holder>> {
    if let Some(h) = &own.holder {
        return Some(h.clone());
    }
    let queue = this.read_with(cx, |r, _| r.queue.clone()).ok()?;
    let request = queue.request();
    attempt.borrow_mut().request = Some(request.id);
    // `Abandoned` si la tentative est abandonnée avant son tour.
    let turn = request.turn.await.ok()?;
    let h = Rc::new(Holder { turn, cancelled: Cell::new(false), reply: RefCell::new(None) });
    let _ = this.update(cx, |r, _| r.holder = Some(h.clone()));
    attempt.borrow_mut().holder = Some(h.clone());
    own.holder = Some(h.clone());
    Some(h)
}

/// Montre `flow` et attend la réponse de l'utilisateur.
async fn ask(this: &WeakEntity<Remote>, cx: &mut AsyncApp, attempt: &Rc<RefCell<AttemptState>>, own: &mut Own, flow: Flow) -> Reply {
    let Some(h) = take(this, cx, attempt, own).await else {
        return Reply::Cancel;
    };
    if h.cancelled.get() || attempt.borrow().info.abandoned {
        return Reply::Cancel;
    }
    let (tx, rx) = oneshot::channel();
    *h.reply.borrow_mut() = Some(tx);
    let _ = this.update(cx, |r, cx| {
        r.flow = Some(flow);
        r.changed(cx);
    });
    rx.await.unwrap_or(Reply::Cancel)
}

/// Tant qu'on détient le dialogue, il montre « Connexion… ».
fn connecting(this: &WeakEntity<Remote>, cx: &mut AsyncApp, own: &Own, label: &str) {
    if own.holder.as_ref().is_some_and(|h| !h.cancelled.get()) {
        let _ = this.update(cx, |r, cx| {
            r.flow = Some(Flow::Connecting { label: label.to_string() });
            r.changed(cx);
        });
    }
}

/// `ssh_connect`, la perte ultérieure arrivant sur le fil de l'interface.
async fn open(this: &WeakEntity<Remote>, cx: &mut AsyncApp, target: &Target, session: &Rc<Cell<Option<u32>>>) -> Result<ConnectStep, String> {
    let (sink, mut rx) = inser_ui::core::sink_channel::<SessionEvent>();
    let weak = this.clone();
    let session = session.clone();
    cx.spawn(async move |cx| {
        while let Some(SessionEvent::Lost { message }) = rx.next().await {
            if let Some(id) = session.get() {
                let _ = weak.update(cx, |r, cx| r.on_lost(id, message, cx));
            }
        }
    })
    .detach();
    let core_target = target.to_core();
    on_core(cx, move |c| async move { inser_core::remote::ssh_connect(&c.app, core_target, sink).await })
        .await.map_err(|e| e.to_string())
}

/// Lance `f(core)` sur le runtime de `Core` depuis une tâche de l'interface.
async fn on_core<T, F, Fut>(cx: &mut AsyncApp, f: F) -> T
where
    T: Send + 'static,
    F: FnOnce(std::sync::Arc<inser_core::Core>) -> Fut,
    Fut: std::future::Future<Output = T> + Send + 'static,
{
    let core = cx.update(|cx| inser_ui::core::CoreHandle::get(cx));
    let handle = core.runtime().spawn(f(core.clone()));
    match handle.await {
        Ok(v) => v,
        Err(e) => std::panic::resume_unwind(e.into_panic()),
    }
}

fn cancel_token(cx: &mut AsyncApp, token: u32) {
    cx.update(|cx| {
        let core = inser_ui::core::CoreHandle::get(cx);
        inser_core::remote::ssh_cancel(&core.app, token);
    });
}

/// Une tentative ; `Err` : erreur inattendue du backend (traitée par `establish`).
async fn run_attempt(
    this: &WeakEntity<Remote>,
    cx: &mut AsyncApp,
    target: &Target,
    label: &str,
    interactive: bool,
    attempt: &Rc<RefCell<AttemptState>>,
    own: &mut Own,
) -> Result<Attempt, String> {
    if interactive {
        if take(this, cx, attempt, own).await.is_none() {
            return Ok(Attempt::Cancelled);
        }
        connecting(this, cx, own, label);
    }
    let mut step = open(this, cx, target, &own.session).await?;
    loop {
        // Annulé pendant l'attente du Rust : la connexion obtenue est refermée.
        let cancelled = attempt.borrow().info.abandoned || own.holder.as_ref().is_some_and(|h| h.cancelled.get());
        if cancelled {
            match &step {
                ConnectStep::Connected { session, .. } => cancel_token(cx, *session),
                ConnectStep::UnknownHost { token, .. } | ConnectStep::NeedSecret { token, .. } => cancel_token(cx, *token),
                ConnectStep::Failed { .. } => {}
            }
            return Ok(Attempt::Cancelled);
        }
        match step {
            ConnectStep::Connected { session, info, machine } => {
                own.session.set(Some(session));
                return Ok(Attempt::Done(Established { session, info, machine }));
            }
            ConnectStep::UnknownHost { token, host, port, fingerprint, algorithm, other_types } => {
                let flow = Flow::HostKey { label: label.to_string(), token, host, port, fingerprint, algorithm, other_types };
                let reply = ask(this, cx, attempt, own, flow).await;
                if !matches!(reply, Reply::Trust) {
                    cancel_token(cx, token);
                    return Ok(Attempt::Cancelled);
                }
                let trusted = cx.update(|cx| {
                    let core = inser_ui::core::CoreHandle::get(cx);
                    inser_core::remote::ssh_trust_host(&core.app, token)
                });
                if let Err(e) = trusted {
                    step = ConnectStep::Failed { error: failure(e.to_string()) };
                    continue;
                }
                // La clé est enregistrée : on reprend la connexion depuis le début.
                connecting(this, cx, own, label);
                step = open(this, cx, target, &own.session).await?;
            }
            ConnectStep::NeedSecret { token, prompt } => {
                let reply = ask(this, cx, attempt, own, Flow::Secret { label: label.to_string(), token, prompt }).await;
                let Reply::Secret(secret) = reply else {
                    cancel_token(cx, token);
                    return Ok(Attempt::Cancelled);
                };
                connecting(this, cx, own, label);
                step = on_core(cx, move |c| async move { inser_core::remote::ssh_answer(&c.app, token, secret).await })
                    .await.map_err(|e| e.to_string())?;
            }
            ConnectStep::Failed { error } => {
                if !interactive {
                    return Ok(Attempt::Failed(error));
                }
                let reply = ask(this, cx, attempt, own, Flow::Error { label: label.to_string(), error: error.clone() }).await;
                if !matches!(reply, Reply::Retry) {
                    return Ok(Attempt::Failed(error));
                }
                connecting(this, cx, own, label);
                step = open(this, cx, target, &own.session).await?;
            }
        }
    }
}

/// Rattache une connexion aboutie : nouvelle machine, connexion en double (la nouvelle est
/// fermée par le Rust), ou remplacement d'une machine perdue.
async fn adopt(this: &WeakEntity<Remote>, cx: &mut AsyncApp, target: &Target, done: Established) -> Result<String, String> {
    let target = target.clone();
    this.update(cx, move |r, cx| {
        let core = inser_ui::core::CoreHandle::get(cx);
        let existing = r.connection(&done.machine).map(|c| c.status);
        match existing {
            // Machine déjà ouverte : le Rust ferme la nouvelle connexion et garde l'ancienne.
            Some(ConnStatus::Connected) => {
                inser_core::remote::machine_attach(&core.app, done.session).map_err(|e| e.to_string())
            }
            // Machine perdue : la nouvelle connexion prend sa place sous la même clé ; terminaux,
            // surveillances et serveurs de l'ancienne s'arrêtent, ses dossiers se remontent.
            Some(_) => {
                inser_core::remote::machine_replace(&core.app, done.machine.clone(), done.session)
                    .map_err(|e| e.to_string())?;
                if let Some(c) = r.connection_mut(&done.machine) {
                    c.session = done.session;
                    c.info = done.info;
                    c.status = ConnStatus::Connected;
                    c.lost_message = None;
                }
                dispatch(Box::new(RemountMachine { machine: done.machine.clone() }), cx);
                r.changed(cx);
                Ok(done.machine)
            }
            None => {
                let machine = inser_core::remote::machine_attach(&core.app, done.session).map_err(|e| e.to_string())?;
                r.connections.push(Connection {
                    session: done.session,
                    machine: machine.clone(),
                    info: done.info,
                    target,
                    status: ConnStatus::Connected,
                    lost_message: None,
                });
                r.changed(cx);
                Ok(machine)
            }
        }
    })
    .map_err(|e| e.to_string())?
}

/// Crée le store global.
pub fn init_store(cx: &mut App) -> Entity<Remote> {
    let entity = cx.new(Remote::new);
    cx.set_global(RemoteHandle(entity.clone()));
    entity
}
