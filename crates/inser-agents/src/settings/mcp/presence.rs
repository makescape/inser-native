//! US37 · Présence réelle des serveurs MCP par session : ce que l'hôte rend pour une tâche
//! ouverte (`harness_mcp_statuses`), daté, et la connexion ou la déconnexion de cette seule tâche.
//!
//! Trois niveaux ne se confondent jamais : le réglage global (fichier, `harness_mcp_enable`), les
//! déclarations d'un projet, et la disponibilité réelle d'une tâche. Rien ici n'écrit le réglage
//! global ni un projet. Les outils d'une tâche restent inconnus tant qu'aucune découverte
//! compatible ne les rend : un statut ne prouve aucun inventaire, et aucune sonde ne part d'ici.
//!
//! Une lecture est attachée à l'hôte (transport) et au compte de la tâche du moment de la
//! demande. Une réponse tardive (autre demande depuis, autre hôte, autre compte, lien perdu) est
//! écartée. Une coupure garde la dernière observation, datée et marquée périmée. Une action dont
//! l'effet est incertain n'est jamais rejouée : l'état est relu.
//!
//! Entité globale : `McpPresence::global(cx)` ; `load`, `connect`, `disconnect` ; événement
//! [`McpPresenceEvent::Changed`] (et `notify`).

use inser_core::i18n::tr;
use inser_core::tr_format;

use std::collections::BTreeMap;
use std::sync::{Arc, Weak};

use gpui_kit::{App, AppContext, Context, Entity, EventEmitter, Global, Subscription, Task};

use crate::harness::{HarnessClient, HarnessTransport, McpServerStatus, harness_client, unknown_method};
use crate::store::{AgentsStore, HarnessLink};

pub const STATUSES: &str = "harness_mcp_statuses";
pub const CONNECT: &str = "harness_mcp_connect";
pub const DISCONNECT: &str = "harness_mcp_disconnect";

/// Les opérations par tâche que le harness connecté annonce dans son inventaire. Une découverte
/// en attente ou absente, un lien qui n'est pas prêt et une session Bash n'en prouvent aucune.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct McpTaskCapabilities {
    pub statuses: bool,
    pub connect: bool,
    pub disconnect: bool,
}

impl McpTaskCapabilities {
    pub fn of(store: &AgentsStore) -> Self {
        let base = store.connected && matches!(store.link, HarnessLink::Ready) && !store.is_bash();
        let has = |method| base && store.harness_announces(method);
        Self { statuses: has(STATUSES), connect: has(STATUSES) && has(CONNECT), disconnect: has(STATUSES) && has(DISCONNECT) }
    }

    pub fn none(self) -> bool {
        !self.statuses
    }
}

/// Pourquoi la dernière observation n'est plus l'état actuel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StaleReason {
    /// Le lien avec le harness est perdu.
    HostLost,
    /// Un autre harness ou un autre profil répond désormais.
    HostChanged,
    /// La tâche a changé de compte ou d'instance.
    AccountChanged,
    /// La tâche n'est plus ouverte.
    TaskGone,
    /// La dernière relecture a échoué.
    ReadFailed,
    /// US38 : la tâche a changé de projet.
    ProjectChanged,
}

impl StaleReason {
    pub fn label(self) -> &'static str {
        match self {
            Self::HostLost => tr("harness disconnected", "harness déconnecté"),
            Self::HostChanged => tr("another harness or profile answers now", "un autre harness ou profil répond désormais"),
            Self::AccountChanged => tr("the session changed account", "la session a changé de compte"),
            Self::TaskGone => tr("the session is no longer open", "la session n’est plus ouverte"),
            Self::ReadFailed => tr("the last read failed", "la dernière relecture a échoué"),
            Self::ProjectChanged => tr("the session changed project", "la session a changé de projet"),
        }
    }
}

/// Ce que l'on sait des outils d'un serveur dans une tâche. Aucune découverte compatible n'est
/// offerte par le contrat actuel : l'inconnu est la seule valeur produite ici. US38 pourra y
/// ajouter une variante observée, datée et attachée à la tâche.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolsKnowledge {
    Unknown,
}

impl ToolsKnowledge {
    pub fn text(&self) -> &'static str {
        match self {
            Self::Unknown => tr(
                "This harness does not list the tools available in this session.",
                "Ce harness ne fournit pas la liste des outils disponibles dans cette session.",
            ),
        }
    }
}

/// Une lecture de `harness_mcp_statuses` pour une tâche, avec ce qui l'identifie.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskPresence {
    pub task_id: String,
    /// Le projet de la tâche au moment de la lecture.
    pub project: String,
    pub account: Option<String>,
    pub instance: String,
    pub servers: Vec<McpServerStatus>,
    /// Heure de la réponse (ms UTC).
    pub observed_at_ms: i64,
    pub stale: Option<StaleReason>,
}

impl TaskPresence {
    /// Un serveur rendu par cette lecture, par identifiant de gestion.
    pub fn server(&self, id: &str) -> Option<&McpServerStatus> {
        self.servers.iter().find(|s| s.id == id)
    }

    pub fn current(&self) -> bool {
        self.stale.is_none()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskAction {
    Connect,
    Disconnect,
}

/// L'état d'une tâche dans la page.
#[derive(Debug, Clone, Default)]
pub struct PresenceSlot {
    pub read: Option<TaskPresence>,
    pub loading: bool,
    pub error: Option<String>,
    /// Le harness a répondu « méthode inconnue » à la lecture.
    pub unsupported: bool,
    /// L'action en cours : une seule à la fois par tâche.
    pub action: Option<(TaskAction, String)>,
    pub action_error: Option<String>,
    /// Chaque demande ou invalidation l'augmente : une réponse d'un autre numéro est écartée.
    round: u64,
    host: Option<Weak<dyn HarnessTransport>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpPresenceEvent {
    Changed,
}

pub struct McpPresence {
    pub slots: BTreeMap<String, PresenceSlot>,
    clock: fn() -> i64,
    _store: Option<Subscription>,
}

impl EventEmitter<McpPresenceEvent> for McpPresence {}

struct McpPresenceGlobal(Entity<McpPresence>);
impl Global for McpPresenceGlobal {}

fn same_host(host: &Option<Weak<dyn HarnessTransport>>, client: &HarnessClient) -> bool {
    host.as_ref().is_some_and(|w| std::ptr::addr_eq(w.as_ptr(), Arc::as_ptr(client.transport())))
}

/// Le compte d'une tâche tel qu'une lecture s'y attache.
fn identity(store: &AgentsStore, task: &str) -> Option<(String, Option<String>, String)> {
    store.tasks.get(task).map(|t| (t.repo.clone(), t.account.clone(), t.instance.clone()))
}

impl McpPresence {
    pub fn global(cx: &mut App) -> Entity<Self> {
        if let Some(g) = cx.try_global::<McpPresenceGlobal>() {
            return g.0.clone();
        }
        let store = AgentsStore::global(cx);
        let e = cx.new(|cx| Self { slots: BTreeMap::new(), clock: crate::now_ms, _store: Some(cx.observe(&store, |this: &mut Self, _, cx| this.sync(cx))) });
        cx.set_global(McpPresenceGlobal(e.clone()));
        e
    }

    /// Horloge des dates d'observation (tests : heure contrôlée).
    pub fn set_clock(&mut self, clock: fn() -> i64) {
        self.clock = clock;
    }

    pub fn slot(&self, task: &str) -> Option<&PresenceSlot> {
        self.slots.get(task)
    }

    /// Les outils d'un serveur dans une tâche : inconnus faute de découverte compatible.
    pub fn tools(&self, _task: &str, _server_id: &str) -> ToolsKnowledge {
        ToolsKnowledge::Unknown
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        cx.emit(McpPresenceEvent::Changed);
        cx.notify();
    }

    /// Le store a changé : lien, harness, comptes et tâches. Une lecture qui ne vaut plus est
    /// gardée, datée, et marquée périmée ; les demandes en vol sont écartées.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let client = harness_client(cx);
        let store = AgentsStore::global(cx);
        let store = store.read(cx);
        let linked = store.connected && matches!(store.link, HarnessLink::Ready);
        let mut touched = false;
        for (task, slot) in self.slots.iter_mut() {
            let reason = if !linked {
                Some(StaleReason::HostLost)
            } else if slot.host.is_some() && !same_host(&slot.host, &client) {
                Some(StaleReason::HostChanged)
            } else {
                match (identity(store, task), &slot.read) {
                    (None, Some(_)) => Some(StaleReason::TaskGone),
                    (Some((_, account, instance)), Some(read)) if read.account != account || read.instance != instance => Some(StaleReason::AccountChanged),
                    _ => None,
                }
            };
            let Some(reason) = reason else { continue };
            let pending = slot.loading || slot.action.is_some();
            let newly = slot.read.as_ref().is_some_and(|r| r.stale.is_none());
            if !pending && !newly {
                continue;
            }
            slot.round += 1;
            slot.loading = false;
            if let Some((_, name)) = slot.action.take() {
                slot.action_error = Some(tr_format!(
                    "Not confirmed for {name}: {}. Read the state again; nothing is retried.",
                    "Non confirmé pour {name} : {}. Relis l’état ; rien n’est relancé.",
                    reason.label()
                ));
            }
            if let Some(read) = slot.read.as_mut().filter(|r| r.stale.is_none()) {
                read.stale = Some(reason);
            }
            touched = true;
        }
        if touched {
            self.changed(cx);
        }
    }

    /// Relit les serveurs de la tâche `task` sur le harness connecté. Sans `harness_mcp_statuses`
    /// annoncé, rien ne part et la page le dit.
    pub fn load(&mut self, task: &str, cx: &mut Context<Self>) -> Task<()> {
        let client = harness_client(cx);
        let store = AgentsStore::global(cx);
        let (caps, who) = {
            let s = store.read(cx);
            (McpTaskCapabilities::of(s), identity(s, task))
        };
        let slot = self.slots.entry(task.to_string()).or_default();
        if !caps.statuses || who.is_none() {
            slot.unsupported = !caps.statuses;
            slot.loading = false;
            if who.is_none() {
                slot.error = Some(tr("Unknown session.", "Session inconnue.").into());
            }
            self.changed(cx);
            return Task::ready(());
        }
        let (project, account, instance) = who.unwrap_or_default();
        slot.round += 1;
        slot.loading = true;
        slot.unsupported = false;
        let round = slot.round;
        let host: Weak<dyn HarnessTransport> = Arc::downgrade(client.transport());
        let call = client.mcp_statuses(task);
        let task = task.to_string();
        self.changed(cx);
        cx.spawn(async move |this, cx| {
            let result = call.await;
            let _ = this.update(cx, |p, cx| {
                let current = harness_client(cx);
                let store = AgentsStore::global(cx);
                let still = {
                    let s = store.read(cx);
                    s.connected
                        && matches!(s.link, HarnessLink::Ready)
                        && identity(s, &task).is_some_and(|(_, a, i)| a == account && i == instance)
                };
                let now = (p.clock)();
                let Some(slot) = p.slots.get_mut(&task) else { return };
                // Réponse tardive : une autre demande, un autre hôte, un autre compte.
                if slot.round != round || !std::ptr::addr_eq(host.as_ptr(), Arc::as_ptr(current.transport())) || !still {
                    if slot.round == round {
                        slot.loading = false;
                        p.changed(cx);
                    }
                    return;
                }
                slot.loading = false;
                match result {
                    Ok(servers) => {
                        slot.error = None;
                        slot.host = Some(host);
                        slot.read = Some(TaskPresence { task_id: task.clone(), project, account, instance, servers, observed_at_ms: now, stale: None });
                    }
                    Err(e) if unknown_method(&e, STATUSES) => {
                        slot.unsupported = true;
                        slot.error = None;
                    }
                    Err(e) => {
                        slot.error = Some(e);
                        if let Some(read) = slot.read.as_mut() {
                            read.stale = Some(StaleReason::ReadFailed);
                        }
                    }
                }
                p.changed(cx);
            });
        })
    }

    /// Connecte le serveur `id` (identifiant de gestion rendu par la dernière lecture) à la seule
    /// tâche `task`.
    pub fn connect(&mut self, task: &str, id: &str, cx: &mut Context<Self>) -> Task<()> {
        self.act(TaskAction::Connect, task, id, cx)
    }

    /// Déconnecte le serveur `id` de la seule tâche `task`.
    pub fn disconnect(&mut self, task: &str, id: &str, cx: &mut Context<Self>) -> Task<()> {
        self.act(TaskAction::Disconnect, task, id, cx)
    }

    /// Pourquoi l'action ne peut pas partir, avant tout appel.
    pub fn refusal(&self, caps: McpTaskCapabilities, action: TaskAction, task: &str, id: &str, client: &HarnessClient) -> Option<&'static str> {
        let offered = match action {
            TaskAction::Connect => caps.connect,
            TaskAction::Disconnect => caps.disconnect,
        };
        if !offered {
            return Some(tr("This harness does not offer this action for a session.", "Ce harness ne propose pas cette action pour une session."));
        }
        let slot = self.slots.get(task);
        if slot.is_some_and(|s| s.action.is_some() || s.loading) {
            return Some(tr("Another action is in progress for this session.", "Une autre action est en cours pour cette session."));
        }
        let read = slot.and_then(|s| s.read.as_ref().filter(|r| r.current()).map(|r| (r, &s.host)));
        match read {
            Some((r, host)) if same_host(host, client) && r.server(id).is_some() => None,
            Some((r, _)) if r.server(id).is_none() => Some(tr(
                "This server was not reported for this session. Read the state again.",
                "Ce serveur n’a pas été rendu pour cette session. Relis l’état.",
            )),
            _ => Some(tr("No current state for this session. Read it again first.", "Aucun état actuel pour cette session. Relis-le d’abord.")),
        }
    }

    fn act(&mut self, action: TaskAction, task: &str, id: &str, cx: &mut Context<Self>) -> Task<()> {
        let client = harness_client(cx);
        let caps = McpTaskCapabilities::of(AgentsStore::global(cx).read(cx));
        if let Some(reason) = self.refusal(caps, action, task, id, &client) {
            // Une action déjà en cours n'est pas doublée ; rien n'est réécrit.
            if let Some(slot) = self.slots.get_mut(task).filter(|s| s.action.is_none()) {
                slot.action_error = Some(reason.into());
                self.changed(cx);
            }
            return Task::ready(());
        }
        let Some(slot) = self.slots.get_mut(task) else { return Task::ready(()) };
        slot.action = Some((action, id.to_string()));
        slot.action_error = None;
        let round = slot.round;
        let method = match action {
            TaskAction::Connect => CONNECT,
            TaskAction::Disconnect => DISCONNECT,
        };
        let call = match action {
            TaskAction::Connect => client.mcp_connect(task, id),
            TaskAction::Disconnect => client.mcp_disconnect(task, id),
        };
        let (task, id) = (task.to_string(), id.to_string());
        self.changed(cx);
        cx.spawn(async move |this, cx| {
            let result = call.await;
            let reread = this
                .update(cx, |p, cx| {
                    let Some(slot) = p.slots.get_mut(&task) else { return false };
                    // Invalidée entre-temps (coupure, autre hôte) : `sync` l'a déjà dite non confirmée.
                    if slot.round != round || slot.action.as_ref().is_none_or(|(_, n)| n != &id) {
                        return false;
                    }
                    slot.action = None;
                    match result {
                        Ok(_) => {}
                        Err(e) if unknown_method(&e, method) => {
                            slot.action_error =
                                Some(tr("This harness does not offer this action for a session.", "Ce harness ne propose pas cette action pour une session.").into());
                        }
                        Err(e) => {
                            slot.action_error = Some(tr_format!(
                                "Not confirmed for {id}: {e}. The state is read again; nothing is retried.",
                                "Non confirmé pour {id} : {e}. L’état est relu ; rien n’est relancé."
                            ));
                        }
                    }
                    p.changed(cx);
                    true
                })
                .unwrap_or(false);
            // L'état réel se relit toujours : l'accusé ne vaut pas statut.
            if reread {
                let _ = this.update(cx, |p, cx| p.load(&task, cx)).map(|t| t.detach());
            }
        })
    }
}

/// « Observé à 14:02 » / « Observé à 14:02 · périmé : harness déconnecté ».
pub fn observed_line(read: &TaskPresence, time: impl Fn(i64) -> String) -> String {
    let at = time(read.observed_at_ms);
    match read.stale {
        None => tr_format!("Observed at {at}", "Observé à {at}"),
        Some(reason) => tr_format!("Last observed at {at} · outdated: {}", "Dernière observation à {at} · périmée : {}", reason.label()),
    }
}
