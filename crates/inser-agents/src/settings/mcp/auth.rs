//! US38 · Autoriser un serveur MCP dans une session et utiliser ses prompts.
//!
//! Une tentative de connexion (`harness_mcp_login`) appartient à une seule tâche, un seul serveur,
//! un seul hôte, compte, projet et profil : un seul propriétaire par opération. Son lien
//! d'autorisation ne vit qu'en mémoire, n'est ouvert que sur un geste volontaire, et s'oublie dès
//! que la tentative se termine. Inser suit la tentative (`_status`), propose l'annulation
//! (`_cancel`) et, une fois terminée, relit l'état réel de la tâche : seul un serveur
//! correspondant, relu et connecté prouve la présence. La liste des prompts
//! (`harness_mcp_prompts`) n'est alors lue que pour cette tâche.
//!
//! Le rendu d'un prompt (`harness_mcp_prompt`) ne part qu'après validation des arguments
//! obligatoires, avec les seuls arguments fournis. Le texte rendu est du contenu externe : il
//! s'affiche, puis ne rejoint le brouillon du fil que sur une insertion volontaire
//! ([`crate::compose::prompts`]) ; rien n'est jamais envoyé.
//!
//! Invalidation : un changement d'état, d'hôte, de compte, de profil, de projet ou de tâche, une
//! révocation (`harness_mcp_logout`), un échec de prompt ou la fin d'une tentative invalident la
//! tentative, l'aperçu et la liste ; une réponse tardive est écartée. Un effet incertain n'est
//! jamais rejoué : l'état est relu. Aucune erreur distante brute, aucun lien ni URL de retour
//! n'atteint l'état, la vue ou un journal.
//!
//! Entité globale : `McpAuth::global(cx)`.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Weak};
use std::time::Duration;

use gpui_kit::{App, AppContext, Context, Entity, Global, Subscription, Task};
use inser_core::i18n::tr;
use inser_core::tr_format;

use crate::compose::prompts::PromptInserts;
use crate::harness::{
    AuthLink, HarnessClient, HarnessTransport, MCP_PROTOCOL_ERROR, McpAuthScope, McpLogin, McpLoginFailure, McpLoginState, McpPrompt, McpServerStatus,
    McpStatusKind, harness_client, mcp_prompt_field_valid, unknown_method,
};
use crate::store::{AgentsStore, HarnessLink};

use super::presence::{McpPresence, STATUSES, StaleReason};

pub const LOGIN: &str = "harness_mcp_login";
pub const LOGIN_STATUS: &str = "harness_mcp_login_status";
pub const LOGIN_CANCEL: &str = "harness_mcp_login_cancel";
pub const LOGOUT: &str = "harness_mcp_logout";
pub const PROMPTS: &str = "harness_mcp_prompts";
pub const PROMPT: &str = "harness_mcp_prompt";

/// Durée locale d'une tentative : au-delà, elle est annulée une fois et dite expirée.
pub const LOGIN_TTL_MS: i64 = 10 * 60 * 1000;
/// Intervalle de relecture d'une tentative en attente.
pub const POLL_EVERY: Duration = Duration::from_secs(2);

/// Les opérations que le harness connecté annonce. Un lien qui n'est pas prêt, une session Bash
/// ou une présence non lisible (`harness_mcp_statuses`) n'en offrent aucune.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct McpAuthCapabilities {
    /// `harness_mcp_login` et `_status` : démarrer et suivre.
    pub login: bool,
    pub cancel: bool,
    pub logout: bool,
    pub prompts: bool,
    /// `harness_mcp_prompts` et `harness_mcp_prompt`.
    pub prompt: bool,
}

impl McpAuthCapabilities {
    pub fn of(store: &AgentsStore) -> Self {
        let base = store.connected && matches!(store.link, HarnessLink::Ready) && !store.is_bash() && store.harness_announces(STATUSES);
        let has = |m| base && store.harness_announces(m);
        Self { login: has(LOGIN) && has(LOGIN_STATUS), cancel: has(LOGIN_CANCEL), logout: has(LOGOUT), prompts: has(PROMPTS), prompt: has(PROMPTS) && has(PROMPT) }
    }
}

/// Ce qui identifie le propriétaire d'une opération : la tâche telle qu'elle était au départ.
#[derive(Clone)]
struct Owner {
    project: String,
    account: Option<String>,
    instance: String,
    profile: String,
    host: Weak<dyn HarnessTransport>,
}

impl std::fmt::Debug for Owner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Owner(..)")
    }
}

fn owner_of(store: &AgentsStore, client: &HarnessClient, task: &str) -> Option<Owner> {
    store.tasks.get(task).map(|t| Owner {
        project: t.repo.clone(),
        account: t.account.clone(),
        instance: t.instance.clone(),
        profile: store.draft_profile(),
        host: Arc::downgrade(client.transport()),
    })
}

fn current_owner(cx: &mut App, task: &str) -> Option<Owner> {
    let client = harness_client(cx);
    let store = AgentsStore::global(cx);
    let store = store.read(cx);
    owner_of(store, &client, task)
}

fn linked(cx: &mut App) -> bool {
    let store = AgentsStore::global(cx);
    let s = store.read(cx);
    s.connected && matches!(s.link, HarnessLink::Ready)
}

fn caps(cx: &mut App) -> McpAuthCapabilities {
    let store = AgentsStore::global(cx);
    McpAuthCapabilities::of(store.read(cx))
}

/// Pourquoi l'opération de `was` ne vaut plus pour la tâche telle qu'elle est (`now`).
fn stale(was: &Owner, now: Option<&Owner>, linked: bool) -> Option<StaleReason> {
    if !linked {
        return Some(StaleReason::HostLost);
    }
    let Some(now) = now else { return Some(StaleReason::TaskGone) };
    if !std::ptr::addr_eq(was.host.as_ptr(), now.host.as_ptr()) || was.profile != now.profile {
        Some(StaleReason::HostChanged)
    } else if was.project != now.project {
        Some(StaleReason::ProjectChanged)
    } else if was.account != now.account || was.instance != now.instance {
        Some(StaleReason::AccountChanged)
    } else {
        None
    }
}

/// Comment une tentative s'est terminée sans connexion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttemptEnd {
    Cancelled,
    Expired,
    Refused,
    /// Un autre serveur a répondu à la tentative.
    OtherServer,
    /// Terminée, mais la relecture ne montre pas le serveur connecté.
    NotConnected,
    /// L'effet n'est pas confirmé (appel en échec) : relire, rien n'est relancé.
    NotConfirmed,
    Unsupported,
    /// Réponse de forme inattendue.
    Protocol,
    Interrupted(StaleReason),
}

impl AttemptEnd {
    pub fn text(self) -> String {
        match self {
            Self::Cancelled => tr("Authorization cancelled. The server stays disconnected.", "Autorisation annulée. Le serveur reste déconnecté.").into(),
            Self::Expired => tr("The authorization expired. Start a new one if needed.", "L’autorisation a expiré. Relance-en une si besoin.").into(),
            Self::Refused => tr("The authorization was refused.", "L’autorisation a été refusée.").into(),
            Self::OtherServer => tr("Another server answered. This attempt was cancelled.", "Un autre serveur a répondu. Cette tentative est annulée.").into(),
            Self::NotConnected => tr(
                "Authorization finished, but the server is not connected in this session.",
                "Autorisation terminée, mais le serveur n’est pas connecté dans cette session.",
            )
            .into(),
            Self::NotConfirmed => tr("Not confirmed. Read the state again; nothing is retried.", "Non confirmé. Relis l’état ; rien n’est relancé.").into(),
            Self::Unsupported => tr("This harness does not offer authorization for a session.", "Ce harness ne propose pas l’autorisation pour une session.").into(),
            Self::Protocol => tr("The harness answered in an unexpected form. Nothing was used.", "Le harness a répondu sous une forme inattendue. Rien n’a été utilisé.").into(),
            Self::Interrupted(r) => tr_format!("Interrupted: {}. The link is forgotten.", "Interrompue : {}. Le lien est oublié.", r.label()),
        }
    }
}

impl From<McpLoginFailure> for AttemptEnd {
    fn from(f: McpLoginFailure) -> Self {
        match f {
            McpLoginFailure::Cancelled => Self::Cancelled,
            McpLoginFailure::Expired => Self::Expired,
            McpLoginFailure::Refused => Self::Refused,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttemptPhase {
    Starting,
    Waiting,
    Cancelling,
    /// Terminée côté hôte : l'état réel de la tâche est relu.
    Confirming,
    Connected,
    Ended(AttemptEnd),
}

impl AttemptPhase {
    /// Une opération est en cours : rien d'autre ne part pour cette tâche.
    pub fn active(self) -> bool {
        matches!(self, Self::Starting | Self::Waiting | Self::Cancelling | Self::Confirming)
    }

    pub fn text(self) -> String {
        match self {
            Self::Starting => tr("Starting the authorization…", "Démarrage de l’autorisation…").into(),
            Self::Waiting => tr("Waiting for you to finish in the browser.", "En attente de la fin de l’autorisation dans le navigateur.").into(),
            Self::Cancelling => tr("Cancelling…", "Annulation…").into(),
            Self::Confirming => tr("Authorization finished. Reading the session state…", "Autorisation terminée. Relecture de l’état de la session…").into(),
            Self::Connected => tr("Authorized and connected in this session.", "Autorisé et connecté dans cette session.").into(),
            Self::Ended(end) => end.text(),
        }
    }
}

/// Une tentative de connexion, en mémoire seulement.
#[derive(Debug, Clone)]
pub struct Attempt {
    pub server_id: String,
    /// Le nom affiché par la dernière lecture de la tâche.
    pub server_name: String,
    pub phase: AttemptPhase,
    pub registration: String,
    /// La dernière relecture a échoué (lecture seulement : elle se refait).
    pub read_error: bool,
    login: Option<u64>,
    link: Option<AuthLink>,
    started_ms: i64,
    round: u64,
    checking: bool,
    owner: Owner,
}

impl Attempt {
    /// Le lien temporaire, tant que la tentative attend.
    pub fn link(&self) -> Option<&AuthLink> {
        self.link.as_ref().filter(|_| self.phase == AttemptPhase::Waiting)
    }
}

/// La liste lue pour une tâche.
#[derive(Debug, Clone)]
pub struct PromptList {
    pub prompts: Vec<McpPrompt>,
    owner: Owner,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviewPhase {
    Rendering,
    /// Le texte rendu, contenu externe à contrôler.
    Ready(String),
    Failed(&'static str),
}

#[derive(Debug, Clone)]
pub struct Preview {
    pub server: String,
    pub name: String,
    pub phase: PreviewPhase,
    round: u64,
    owner: Owner,
}

/// Pourquoi la liste ou l'aperçu ont été écartés.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Invalidation {
    Revoked,
    PromptFailed,
    AttemptEnded,
    ServerGone,
    Stale(StaleReason),
}

impl Invalidation {
    pub fn text(self) -> String {
        match self {
            Self::Revoked => tr("Authorization revoked: the prompts and preview were discarded.", "Autorisation révoquée : prompts et aperçu écartés.").into(),
            Self::PromptFailed => tr("The prompt failed: the list was discarded. Read it again.", "Le prompt a échoué : la liste est écartée. Relis-la.").into(),
            Self::AttemptEnded => tr("The authorization attempt ended: the prompts were discarded.", "La tentative d’autorisation est terminée : prompts écartés.").into(),
            Self::ServerGone => tr("The server is no longer connected: the preview was discarded.", "Le serveur n’est plus connecté : l’aperçu est écarté.").into(),
            Self::Stale(r) => tr_format!("The session changed ({}): the prompts and preview were discarded.", "La session a changé ({}) : prompts et aperçu écartés.", r.label()),
        }
    }
}

/// L'état US38 d'une tâche.
#[derive(Debug, Clone, Default)]
pub struct AuthSlot {
    pub attempt: Option<Attempt>,
    pub prompts: Option<PromptList>,
    pub prompts_loading: bool,
    pub prompts_error: Option<String>,
    pub prompts_unsupported: bool,
    pub invalidated: Option<Invalidation>,
    pub preview: Option<Preview>,
    /// Le formulaire d'arguments refusé avant tout appel.
    pub form_error: Option<String>,
    pub revoking: bool,
    /// Le dernier refus ou résultat d'une action (révocation…).
    pub notice: Option<String>,
    /// Génération de la liste et de l'aperçu : une réponse d'un autre numéro est écartée.
    round: u64,
}

impl AuthSlot {
    fn invalidate(&mut self, why: Invalidation, round: u64) {
        self.round = round;
        self.prompts = None;
        self.prompts_loading = false;
        self.preview = None;
        self.form_error = None;
        self.invalidated = Some(why);
    }
}

/// « Argument obligatoire manquant : topic ».
pub fn missing_text(names: &[&str]) -> String {
    let list = names.join(", ");
    if names.len() == 1 {
        tr_format!("Missing required argument: {list}", "Argument obligatoire manquant : {list}")
    } else {
        tr_format!("Missing required arguments: {list}", "Arguments obligatoires manquants : {list}")
    }
}

fn not_offered() -> &'static str {
    tr("This harness does not offer this action for a session.", "Ce harness ne propose pas cette action pour une session.")
}

fn busy() -> &'static str {
    tr("Another authorization action is in progress for this session.", "Une autre action d’autorisation est en cours pour cette session.")
}

fn no_state() -> &'static str {
    tr("No current state for this server in this session. Read it again first.", "Aucun état actuel pour ce serveur dans cette session. Relis-le d’abord.")
}

fn prompt_failed() -> &'static str {
    tr("The server could not render this prompt. The list must be read again.", "Le serveur n’a pas pu rendre ce prompt. La liste doit être relue.")
}

pub struct McpAuth {
    slots: BTreeMap<String, AuthSlot>,
    presence: Entity<McpPresence>,
    next: u64,
    clock: fn() -> i64,
    poll: Option<Duration>,
    ttl_ms: i64,
    _subscriptions: Vec<Subscription>,
}

struct McpAuthGlobal(Entity<McpAuth>);
impl Global for McpAuthGlobal {}

/// Une tentative ouverte sans propriétaire : une seule annulation, sans attendre la réponse.
fn cancel_once(client: &HarnessClient, caps: McpAuthCapabilities, login: u64, cx: &mut App) {
    if caps.cancel {
        cx.background_executor().spawn(client.mcp_login_cancel(login)).detach();
    }
}

impl McpAuth {
    pub fn global(cx: &mut App) -> Entity<Self> {
        if let Some(g) = cx.try_global::<McpAuthGlobal>() {
            return g.0.clone();
        }
        let store = AgentsStore::global(cx);
        let presence = McpPresence::global(cx);
        let e = cx.new(|cx| Self {
            slots: BTreeMap::new(),
            presence: presence.clone(),
            next: 0,
            clock: crate::now_ms,
            poll: Some(POLL_EVERY),
            ttl_ms: LOGIN_TTL_MS,
            _subscriptions: vec![cx.observe(&store, |this: &mut Self, _, cx| this.sync(cx)), cx.observe(&presence, |this: &mut Self, _, cx| this.on_presence(cx))],
        });
        cx.set_global(McpAuthGlobal(e.clone()));
        e
    }

    /// Horloge du délai local (tests : heure contrôlée).
    pub fn set_clock(&mut self, clock: fn() -> i64) {
        self.clock = clock;
    }

    /// Relecture automatique d'une tentative en attente ; `None` : seulement sur demande.
    pub fn set_poll(&mut self, every: Option<Duration>) {
        self.poll = every;
    }

    pub fn set_ttl_ms(&mut self, ttl: i64) {
        self.ttl_ms = ttl;
    }

    pub fn slot(&self, task: &str) -> Option<&AuthSlot> {
        self.slots.get(task)
    }

    pub fn slots(&self) -> &BTreeMap<String, AuthSlot> {
        &self.slots
    }

    fn bump(&mut self) -> u64 {
        self.next += 1;
        self.next
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        cx.notify();
    }

    fn refuse(&mut self, task: &str, reason: &str, cx: &mut Context<Self>) -> Task<()> {
        self.slots.entry(task.to_string()).or_default().notice = Some(reason.to_string());
        self.changed(cx);
        Task::ready(())
    }

    /// Le serveur `id` dans la lecture actuelle de la tâche.
    fn presence_server(&self, task: &str, id: &str, cx: &App) -> Option<McpServerStatus> {
        let presence = self.presence.read(cx);
        presence.slot(task)?.read.as_ref().filter(|r| r.current())?.server(id).cloned()
    }

    fn reread_presence(&self, task: &str, cx: &mut Context<Self>) {
        let task = task.to_string();
        self.presence.update(cx, |p, cx| p.load(&task, cx)).detach();
    }

    /// Les prompts utilisables : ceux de la liste lue dont le serveur est connecté dans la
    /// lecture actuelle de la tâche.
    pub fn usable_prompts(&self, task: &str, cx: &App) -> Vec<McpPrompt> {
        let Some(list) = self.slots.get(task).and_then(|s| s.prompts.as_ref()) else { return vec![] };
        let presence = self.presence.read(cx);
        let Some(read) = presence.slot(task).and_then(|s| s.read.as_ref()).filter(|r| r.current()) else { return vec![] };
        let connected: BTreeSet<&str> = read.servers.iter().filter(|s| s.status.kind() == McpStatusKind::Connected).map(|s| s.name.as_str()).collect();
        list.prompts.iter().filter(|p| connected.contains(p.server.as_str())).cloned().collect()
    }

    // ---------- connexion ----------

    /// Démarre une tentative pour le serveur `server_id` (identifiant de la dernière lecture) dans
    /// la seule tâche `task`.
    pub fn start(&mut self, task: &str, server_id: &str, cx: &mut Context<Self>) -> Task<()> {
        let caps = caps(cx);
        if !caps.login {
            return self.refuse(task, not_offered(), cx);
        }
        if self.slots.get(task).is_some_and(|s| s.revoking || s.attempt.as_ref().is_some_and(|a| a.phase.active())) {
            return self.refuse(task, busy(), cx);
        }
        let Some(server) = self.presence_server(task, server_id, cx) else { return self.refuse(task, no_state(), cx) };
        if server.status.kind() == McpStatusKind::Connected {
            return self.refuse(task, tr("This server is already connected in this session.", "Ce serveur est déjà connecté dans cette session."), cx);
        }
        let Some(owner) = current_owner(cx, task) else { return self.refuse(task, tr("Unknown session.", "Session inconnue."), cx) };
        let round = self.bump();
        let started_ms = (self.clock)();
        let slot = self.slots.entry(task.to_string()).or_default();
        slot.notice = None;
        slot.attempt = Some(Attempt {
            server_id: server.id.clone(),
            server_name: server.name.clone(),
            phase: AttemptPhase::Starting,
            registration: String::new(),
            read_error: false,
            login: None,
            link: None,
            started_ms,
            round,
            checking: false,
            owner,
        });
        let call = harness_client(cx).mcp_login(&server.id, &McpAuthScope::Task(task.to_string()));
        let task = task.to_string();
        self.changed(cx);
        cx.spawn(async move |this, cx| {
            let result = call.await;
            let _ = this.update(cx, |a, cx| a.on_login(&task, round, result, cx));
        })
    }

    /// L'attempt de `task` au numéro `round`, à la phase `phase`, toujours au même propriétaire.
    fn owned(&mut self, task: &str, round: u64, phase: AttemptPhase, cx: &mut Context<Self>) -> bool {
        let now = current_owner(cx, task);
        let up = linked(cx);
        self.slots
            .get(task)
            .and_then(|s| s.attempt.as_ref())
            .is_some_and(|a| a.round == round && a.phase == phase && stale(&a.owner, now.as_ref(), up).is_none())
    }

    fn attempt_mut(&mut self, task: &str) -> Option<&mut Attempt> {
        self.slots.get_mut(task).and_then(|s| s.attempt.as_mut())
    }

    fn on_login(&mut self, task: &str, round: u64, result: Result<McpLogin, String>, cx: &mut Context<Self>) {
        let caps = caps(cx);
        let client = harness_client(cx);
        if !self.owned(task, round, AttemptPhase::Starting, cx) {
            // Annulée ou invalidée entre-temps : la tentative ouverte n'a plus de propriétaire.
            if let Ok(l) = &result
                && l.state == McpLoginState::Waiting
            {
                cancel_once(&client, caps, l.login, cx);
            }
            return;
        }
        let Some(attempt) = self.attempt_mut(task) else { return };
        match result {
            Ok(l) if l.server != attempt.server_name && l.server != attempt.server_id => {
                if l.state == McpLoginState::Waiting {
                    cancel_once(&client, caps, l.login, cx);
                }
                self.finish(task, AttemptEnd::OtherServer, cx);
            }
            Ok(l) => {
                attempt.login = Some(l.login);
                attempt.registration = l.registration.clone();
                match (l.state, l.link) {
                    (McpLoginState::Waiting, Some(link)) => {
                        attempt.link = Some(link);
                        attempt.phase = AttemptPhase::Waiting;
                        self.schedule_poll(task, round, cx);
                        self.changed(cx);
                    }
                    (McpLoginState::Done, _) => self.confirm(task, cx),
                    (McpLoginState::Failed(f), _) => self.finish(task, f.into(), cx),
                    (McpLoginState::Waiting | McpLoginState::Unknown, _) => {
                        cancel_once(&client, caps, l.login, cx);
                        self.finish(task, AttemptEnd::Protocol, cx);
                    }
                }
            }
            Err(e) if unknown_method(&e, LOGIN) => self.finish(task, AttemptEnd::Unsupported, cx),
            Err(e) if e == MCP_PROTOCOL_ERROR => self.finish(task, AttemptEnd::Protocol, cx),
            Err(_) => self.finish(task, AttemptEnd::NotConfirmed, cx),
        }
    }

    /// Termine la tentative : le lien est oublié, la liste et l'aperçu écartés, l'état relu.
    fn finish(&mut self, task: &str, end: AttemptEnd, cx: &mut Context<Self>) {
        let round = self.bump();
        let Some(slot) = self.slots.get_mut(task) else { return };
        if let Some(a) = slot.attempt.as_mut() {
            a.phase = AttemptPhase::Ended(end);
            a.link = None;
            a.checking = false;
        }
        slot.invalidate(Invalidation::AttemptEnded, round);
        if !matches!(end, AttemptEnd::Interrupted(_)) {
            self.reread_presence(task, cx);
        }
        self.changed(cx);
    }

    fn schedule_poll(&mut self, task: &str, round: u64, cx: &mut Context<Self>) {
        let Some(every) = self.poll else { return };
        let task = task.to_string();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(every).await;
                let waiting = this
                    .update(cx, |a, cx| {
                        let waiting = a.slots.get(&task).and_then(|s| s.attempt.as_ref()).is_some_and(|t| t.round == round && t.phase == AttemptPhase::Waiting);
                        if waiting {
                            a.check(&task, cx).detach();
                        }
                        waiting
                    })
                    .unwrap_or(false);
                if !waiting {
                    break;
                }
            }
        })
        .detach();
    }

    /// Relit la tentative en attente de `task`. Au-delà du délai local, elle est annulée une fois
    /// et dite expirée.
    pub fn check(&mut self, task: &str, cx: &mut Context<Self>) -> Task<()> {
        let caps = caps(cx);
        let client = harness_client(cx);
        let (now, ttl) = ((self.clock)(), self.ttl_ms);
        let Some(attempt) = self.attempt_mut(task).filter(|a| a.phase == AttemptPhase::Waiting && !a.checking) else { return Task::ready(()) };
        let (Some(login), round) = (attempt.login, attempt.round) else { return Task::ready(()) };
        if now - attempt.started_ms >= ttl {
            cancel_once(&client, caps, login, cx);
            self.finish(task, AttemptEnd::Expired, cx);
            return Task::ready(());
        }
        if !caps.login {
            return Task::ready(());
        }
        attempt.checking = true;
        let call = client.mcp_login_status(login);
        let task = task.to_string();
        self.changed(cx);
        cx.spawn(async move |this, cx| {
            let result = call.await;
            let _ = this.update(cx, |a, cx| a.on_status(&task, round, login, result, cx));
        })
    }

    fn on_status(&mut self, task: &str, round: u64, login: u64, result: Result<McpLogin, String>, cx: &mut Context<Self>) {
        // Réponse tardive : autre tentative, annulée, interrompue ou autre propriétaire.
        if !self.owned(task, round, AttemptPhase::Waiting, cx) {
            return;
        }
        let caps = caps(cx);
        let client = harness_client(cx);
        let Some(attempt) = self.attempt_mut(task) else { return };
        attempt.checking = false;
        match result {
            Ok(l) if l.login != login => self.finish(task, AttemptEnd::Protocol, cx),
            Ok(l) => match l.state {
                McpLoginState::Waiting => {
                    attempt.read_error = false;
                    self.changed(cx);
                }
                McpLoginState::Done => self.confirm(task, cx),
                McpLoginState::Failed(f) => self.finish(task, f.into(), cx),
                McpLoginState::Unknown => {
                    cancel_once(&client, caps, login, cx);
                    self.finish(task, AttemptEnd::Protocol, cx);
                }
            },
            Err(e) if unknown_method(&e, LOGIN_STATUS) => {
                cancel_once(&client, caps, login, cx);
                self.finish(task, AttemptEnd::Unsupported, cx);
            }
            Err(_) => {
                attempt.read_error = true;
                self.changed(cx);
            }
        }
    }

    /// Terminée côté hôte : le lien s'oublie, l'état réel de la tâche est relu.
    fn confirm(&mut self, task: &str, cx: &mut Context<Self>) {
        let Some(attempt) = self.attempt_mut(task) else { return };
        attempt.phase = AttemptPhase::Confirming;
        attempt.link = None;
        attempt.checking = false;
        let round = attempt.round;
        let owned = task.to_string();
        let load = self.presence.update(cx, |p, cx| p.load(&owned, cx));
        self.changed(cx);
        cx.spawn(async move |this, cx| {
            load.await;
            let _ = this.update(cx, |a, cx| a.on_confirmed(&owned, round, cx));
        })
        .detach();
    }

    fn on_confirmed(&mut self, task: &str, round: u64, cx: &mut Context<Self>) {
        if !self.owned(task, round, AttemptPhase::Confirming, cx) {
            return;
        }
        let id = self.slots.get(task).and_then(|s| s.attempt.as_ref()).map(|a| a.server_id.clone()).unwrap_or_default();
        let connected = self.presence_server(task, &id, cx).is_some_and(|s| s.status.kind() == McpStatusKind::Connected);
        if !connected {
            self.finish(task, AttemptEnd::NotConnected, cx);
            return;
        }
        if let Some(a) = self.attempt_mut(task) {
            a.phase = AttemptPhase::Connected;
        }
        self.changed(cx);
        self.load_prompts(task, cx).detach();
    }

    /// Annule la tentative de `task`. Un second clic ne refait rien.
    pub fn cancel(&mut self, task: &str, cx: &mut Context<Self>) -> Task<()> {
        let caps = caps(cx);
        let client = harness_client(cx);
        let Some(attempt) = self.attempt_mut(task) else { return Task::ready(()) };
        match attempt.phase {
            // Pas encore de numéro : la réponse sera annulée dès son arrivée.
            AttemptPhase::Starting => {
                self.finish(task, AttemptEnd::Cancelled, cx);
                Task::ready(())
            }
            AttemptPhase::Waiting => {
                attempt.link = None;
                let (Some(login), round) = (attempt.login, attempt.round) else { return Task::ready(()) };
                if !caps.cancel {
                    // Rien ne peut l'annuler côté hôte : le lien est oublié, la tentative n'est
                    // plus suivie.
                    self.finish(task, AttemptEnd::Cancelled, cx);
                    return Task::ready(());
                }
                attempt.phase = AttemptPhase::Cancelling;
                attempt.checking = false;
                let call = client.mcp_login_cancel(login);
                let task = task.to_string();
                self.changed(cx);
                cx.spawn(async move |this, cx| {
                    let result = call.await;
                    let _ = this.update(cx, |a, cx| {
                        if !a.owned(&task, round, AttemptPhase::Cancelling, cx) {
                            return;
                        }
                        match result {
                            // Terminée juste avant l'annulation : l'état réel décide.
                            Ok(l) if l.state == McpLoginState::Done => a.confirm(&task, cx),
                            Ok(_) => a.finish(&task, AttemptEnd::Cancelled, cx),
                            Err(_) => a.finish(&task, AttemptEnd::NotConfirmed, cx),
                        }
                    });
                })
            }
            _ => Task::ready(()),
        }
    }

    /// Retire une tentative terminée et le dernier avis.
    pub fn dismiss(&mut self, task: &str, cx: &mut Context<Self>) {
        if let Some(slot) = self.slots.get_mut(task) {
            if slot.attempt.as_ref().is_some_and(|a| !a.phase.active()) {
                slot.attempt = None;
            }
            slot.notice = None;
            self.changed(cx);
        }
    }

    /// Révoque l'autorisation du serveur `server_id` pour la tâche (`harness_mcp_logout`). Ce
    /// n'est pas la déconnexion de la tâche. La liste et l'aperçu sont écartés tout de suite.
    pub fn revoke(&mut self, task: &str, server_id: &str, cx: &mut Context<Self>) -> Task<()> {
        if !caps(cx).logout {
            return self.refuse(task, not_offered(), cx);
        }
        if self.slots.get(task).is_some_and(|s| s.revoking || s.attempt.as_ref().is_some_and(|a| a.phase.active())) {
            return self.refuse(task, busy(), cx);
        }
        let Some(server) = self.presence_server(task, server_id, cx) else { return self.refuse(task, no_state(), cx) };
        let Some(owner) = current_owner(cx, task) else { return self.refuse(task, tr("Unknown session.", "Session inconnue."), cx) };
        let round = self.bump();
        let slot = self.slots.entry(task.to_string()).or_default();
        slot.invalidate(Invalidation::Revoked, round);
        slot.attempt = None;
        slot.revoking = true;
        slot.notice = None;
        let call = harness_client(cx).mcp_logout(&server.id, &McpAuthScope::Task(task.to_string()));
        let task = task.to_string();
        self.changed(cx);
        cx.spawn(async move |this, cx| {
            let result = call.await;
            let _ = this.update(cx, |a, cx| {
                let now = current_owner(cx, &task);
                let up = linked(cx);
                let Some(slot) = a.slots.get_mut(&task) else { return };
                slot.revoking = false;
                let name = server.name.clone();
                slot.notice = Some(if let Some(reason) = stale(&owner, now.as_ref(), up) {
                    tr_format!("Not confirmed for {name}: {}. Read the state again; nothing is retried.", "Non confirmé pour {name} : {}. Relis l’état ; rien n’est relancé.", reason.label())
                } else {
                    match result {
                        Ok(r) if r.removed => tr_format!("Authorization removed for {name}.", "Autorisation retirée pour {name}."),
                        Ok(_) => tr_format!("No authorization to remove for {name}.", "Aucune autorisation à retirer pour {name}."),
                        Err(e) if unknown_method(&e, LOGOUT) => not_offered().into(),
                        Err(_) => tr_format!("Not confirmed for {name}. Read the state again; nothing is retried.", "Non confirmé pour {name}. Relis l’état ; rien n’est relancé."),
                    }
                });
                if stale(&owner, now.as_ref(), up).is_none() {
                    a.reread_presence(&task, cx);
                }
                a.changed(cx);
            });
        })
    }

    // ---------- prompts ----------

    /// Lit la liste des prompts de la tâche, si sa présence est relue.
    pub fn load_prompts(&mut self, task: &str, cx: &mut Context<Self>) -> Task<()> {
        if !caps(cx).prompts {
            self.slots.entry(task.to_string()).or_default().prompts_unsupported = true;
            self.changed(cx);
            return Task::ready(());
        }
        let current = self.presence.read(cx).slot(task).and_then(|s| s.read.as_ref()).is_some_and(|r| r.current());
        if !current {
            return self.refuse(task, no_state(), cx);
        }
        let Some(owner) = current_owner(cx, task) else { return self.refuse(task, tr("Unknown session.", "Session inconnue."), cx) };
        let round = self.bump();
        let slot = self.slots.entry(task.to_string()).or_default();
        slot.round = round;
        slot.prompts_loading = true;
        slot.prompts_error = None;
        slot.prompts_unsupported = false;
        slot.preview = None;
        let call = harness_client(cx).mcp_prompts(task);
        let task = task.to_string();
        self.changed(cx);
        cx.spawn(async move |this, cx| {
            let result = call.await;
            let _ = this.update(cx, |a, cx| {
                let now = current_owner(cx, &task);
                let up = linked(cx);
                let Some(slot) = a.slots.get_mut(&task) else { return };
                if slot.round != round || stale(&owner, now.as_ref(), up).is_some() {
                    return;
                }
                slot.prompts_loading = false;
                match result {
                    Ok(prompts) => {
                        slot.prompts = Some(PromptList { prompts, owner });
                        slot.invalidated = None;
                    }
                    Err(e) if unknown_method(&e, PROMPTS) => slot.prompts_unsupported = true,
                    Err(e) if e == MCP_PROTOCOL_ERROR => slot.prompts_error = Some(AttemptEnd::Protocol.text()),
                    Err(_) => slot.prompts_error = Some(tr("Could not read the prompts. Read them again.", "Lecture des prompts impossible. Relis-les.").into()),
                }
                a.changed(cx);
            });
        })
    }

    /// Rend le prompt `name` de `server` avec les arguments saisis (`values`). Les obligatoires
    /// sont vérifiés avant tout appel ; seuls les arguments déclarés et remplis partent.
    pub fn render(&mut self, task: &str, server: &str, name: &str, values: Vec<(String, String)>, cx: &mut Context<Self>) -> Task<()> {
        if !caps(cx).prompt {
            return self.refuse(task, not_offered(), cx);
        }
        let Some(owner) = current_owner(cx, task) else { return self.refuse(task, tr("Unknown session.", "Session inconnue."), cx) };
        let prompt = self.usable_prompts(task, cx).into_iter().find(|p| p.server == server && p.name == name);
        let slot = self.slots.entry(task.to_string()).or_default();
        let Some(prompt) = prompt else {
            slot.form_error = Some(tr("This prompt is no longer offered. Read the list again.", "Ce prompt n’est plus proposé. Relis la liste.").into());
            self.changed(cx);
            return Task::ready(());
        };
        if slot.preview.as_ref().is_some_and(|p| p.phase == PreviewPhase::Rendering) {
            return self.refuse(task, busy(), cx);
        }
        let provided: BTreeMap<String, String> = prompt
            .arguments
            .iter()
            .filter_map(|a| values.iter().find(|(k, v)| k == &a.name && !v.trim().is_empty()).cloned())
            .collect();
        let missing: Vec<&str> = prompt.required().filter(|r| !provided.contains_key(*r)).collect();
        if !missing.is_empty() {
            slot.form_error = Some(missing_text(&missing));
            slot.preview = None;
            self.changed(cx);
            return Task::ready(());
        }
        if !provided.values().all(|v| mcp_prompt_field_valid(v)) {
            slot.form_error = Some(tr("An argument is too long or contains a forbidden character.", "Un argument est trop long ou contient un caractère interdit.").into());
            self.changed(cx);
            return Task::ready(());
        }
        let round = self.bump();
        let slot = self.slots.entry(task.to_string()).or_default();
        slot.form_error = None;
        slot.round = round;
        slot.preview = Some(Preview { server: prompt.server.clone(), name: prompt.name.clone(), phase: PreviewPhase::Rendering, round, owner: owner.clone() });
        let call = harness_client(cx).mcp_prompt(task, &prompt.server, &prompt.name, &provided);
        let task = task.to_string();
        self.changed(cx);
        cx.spawn(async move |this, cx| {
            let result = call.await;
            let _ = this.update(cx, |a, cx| {
                let now = current_owner(cx, &task);
                let up = linked(cx);
                let next = a.bump();
                let Some(slot) = a.slots.get_mut(&task) else { return };
                // Réponse tardive : révoquée, invalidée, autre demande ou autre propriétaire.
                let current = slot.round == round && slot.preview.as_ref().is_some_and(|p| p.round == round) && stale(&owner, now.as_ref(), up).is_none();
                if !current {
                    return;
                }
                let Some(preview) = slot.preview.as_mut() else { return };
                match result {
                    Ok(text) => preview.phase = PreviewPhase::Ready(text),
                    Err(e) if unknown_method(&e, PROMPT) => preview.phase = PreviewPhase::Failed(not_offered()),
                    Err(_) => {
                        // L'échec invalide la liste : elle se relit avant tout autre rendu.
                        preview.phase = PreviewPhase::Failed(prompt_failed());
                        slot.round = next;
                        slot.prompts = None;
                        slot.invalidated = Some(Invalidation::PromptFailed);
                    }
                }
                a.changed(cx);
            });
        })
    }

    /// Écarte l'aperçu (et l'erreur du formulaire) sans toucher au brouillon.
    pub fn discard(&mut self, task: &str, cx: &mut Context<Self>) {
        if let Some(slot) = self.slots.get_mut(task) {
            slot.preview = None;
            slot.form_error = None;
            self.changed(cx);
        }
    }

    /// Insère le texte de l'aperçu prêt dans le brouillon de `task`, sur geste volontaire. Rien
    /// n'est envoyé ; l'aperçu est consommé (pas de double insertion).
    pub fn insert(&mut self, task: &str, cx: &mut Context<Self>) -> Result<(), String> {
        let now = current_owner(cx, task);
        let up = linked(cx);
        let usable = self.usable_prompts(task, cx);
        let nothing = || tr("Nothing to insert.", "Rien à insérer.").to_string();
        let slot = self.slots.get_mut(task).ok_or_else(nothing)?;
        let preview = slot.preview.as_ref().ok_or_else(nothing)?;
        let PreviewPhase::Ready(text) = &preview.phase else { return Err(nothing()) };
        let valid = preview.round == slot.round
            && stale(&preview.owner, now.as_ref(), up).is_none()
            && usable.iter().any(|p| p.server == preview.server && p.name == preview.name);
        if !valid {
            slot.preview = None;
            cx.notify();
            return Err(tr("This preview is no longer valid. Render it again.", "Cet aperçu n’est plus valable. Rends-le de nouveau.").into());
        }
        let (server, name, text) = (preview.server.clone(), preview.name.clone(), text.clone());
        let owned = task.to_string();
        PromptInserts::global(cx).update(cx, |i, cx| i.insert(&owned, &server, &name, &text, cx)).map_err(|r| r.text().to_string())?;
        if let Some(slot) = self.slots.get_mut(task) {
            slot.preview = None;
        }
        self.changed(cx);
        Ok(())
    }

    // ---------- invalidation ----------

    /// Le store a changé : une opération dont le propriétaire ne vaut plus est interrompue, la
    /// liste et l'aperçu écartés.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let up = linked(cx);
        let tasks: Vec<String> = self.slots.keys().cloned().collect();
        let mut touched = false;
        for task in tasks {
            let now = current_owner(cx, &task);
            let round = self.next + 1;
            let Some(slot) = self.slots.get_mut(&task) else { continue };
            if let Some(a) = slot.attempt.as_mut().filter(|a| a.phase.active())
                && let Some(reason) = stale(&a.owner, now.as_ref(), up)
            {
                a.phase = AttemptPhase::Ended(AttemptEnd::Interrupted(reason));
                a.link = None;
                a.checking = false;
                touched = true;
            }
            let held = slot.prompts.as_ref().map(|p| p.owner.clone()).or_else(|| slot.preview.as_ref().map(|p| p.owner.clone()));
            if let Some(reason) = held.and_then(|o| stale(&o, now.as_ref(), up)) {
                self.next = round;
                slot.invalidate(Invalidation::Stale(reason), round);
                touched = true;
            } else if slot.prompts_loading && now.is_none() {
                slot.prompts_loading = false;
                touched = true;
            }
        }
        if touched {
            self.changed(cx);
        }
    }

    /// La présence a changé : un aperçu dont le serveur n'est plus connecté est écarté ; une
    /// tentative « connectée » qui ne l'est plus est oubliée.
    fn on_presence(&mut self, cx: &mut Context<Self>) {
        let mut touched = false;
        let tasks: Vec<String> = self.slots.keys().cloned().collect();
        for task in tasks {
            let (connected, current): (BTreeSet<String>, bool) = {
                let presence = self.presence.read(cx);
                match presence.slot(&task).and_then(|s| s.read.as_ref()) {
                    Some(r) => (r.servers.iter().filter(|s| s.status.kind() == McpStatusKind::Connected).flat_map(|s| [s.name.clone(), s.id.clone()]).collect(), r.current()),
                    None => (BTreeSet::new(), false),
                }
            };
            let round = self.next + 1;
            let Some(slot) = self.slots.get_mut(&task) else { continue };
            if slot.preview.as_ref().is_some_and(|p| !current || !connected.contains(&p.server)) {
                self.next = round;
                slot.round = round;
                slot.preview = None;
                slot.invalidated = Some(Invalidation::ServerGone);
                touched = true;
            }
            if slot.attempt.as_ref().is_some_and(|a| a.phase == AttemptPhase::Connected && current && !connected.contains(&a.server_id)) {
                slot.attempt = None;
                touched = true;
            }
        }
        if touched {
            self.changed(cx);
        }
    }
}
