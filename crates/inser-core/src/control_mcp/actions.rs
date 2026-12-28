//! US43 · propositions d'action d'un client MCP : créer une session, envoyer un message,
//! guider le tour observé, demander son arrêt. Quatre outils distincts, jamais une commande
//! générale.
//!
//! - **Droits individuels** : un droit par client, projet et action, avec un plafond. Éteint au
//!   départ, accordé seulement depuis les réglages ([`ControlMcp::set_action_right`]), jamais
//!   déduit d'une catégorie de lecture.
//! - **Proposition seulement** : un outil d'action enregistre une demande en attente et rend un
//!   reçu. Rien ne s'exécute sans **décision locale unique** ([`ControlMcp::decide`]), que seul
//!   le bureau peut rendre : aucun outil, argument ni méthode ne décide.
//! - **Reçu lié** au client, à l'opération, à la clé et à l'empreinte du contenu. La même clé
//!   avec le même contenu rend le reçu connu ; un autre contenu est refusé.
//! - **Revérifié** à la décision puis avant l'effet ([`ControlMcp::take_admissions`]) : serveur,
//!   autorisation, révision du droit, plafond, profil, session et tour exacts. L'effet passe
//!   ensuite par les chemins locaux d'Inser (`inser_agents::store`), qui règlent la demande
//!   ([`ControlMcp::settle`]). Un effet incertain reste « indéterminé », jamais rejoué.
//! - **Retrait** du client, d'un droit, extinction ou expiration : ce qui attend est refusé.

use ring::digest;
use serde_json::{json, Map, Value};

use super::protocol::{tool_result, updated_at, RpcFail, INVALID_PARAMS};
use super::{ClientId, ControlMcp, Inner, ObservedTurn, RefusalReason, SessionRecord, SessionState};

/// Plafond le plus haut d'un droit d'action.
pub const ACTION_LIMIT_MAX: u32 = 10;
/// Une demande non décidée (ou approuvée mais pas encore admise) expire après 10 minutes.
pub const REQUEST_TTL_MS: i64 = 10 * 60_000;
/// Demandes en attente au plus par client.
pub const PENDING_PER_CLIENT: usize = 8;
/// Reçus gardés au plus par client autorisé : jamais oubliés tant qu'il l'est.
pub const REQUESTS_PER_CLIENT: usize = 64;
/// Reçus gardés au plus en tout (ceux des clients retirés partent d'abord).
pub const REQUEST_LOG_CAP: usize = 256;
/// Longueur maximale d'une consigne ou d'un message, en caractères.
pub const TEXT_MAX: usize = 8_000;
/// Longueur maximale d'une clé de demande.
pub const REQUEST_KEY_MAX: usize = 128;
/// L'outil de lecture d'un reçu.
pub const STATUS_TOOL: &str = "get_request_status";

/// Une action qu'un client peut proposer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ActionKind {
    CreateSession,
    SendMessage,
    GuideTurn,
    StopTurn,
}

impl ActionKind {
    pub const ALL: [Self; 4] = [Self::CreateSession, Self::SendMessage, Self::GuideTurn, Self::StopTurn];

    /// Le nom de l'outil MCP.
    pub fn tool(self) -> &'static str {
        match self {
            Self::CreateSession => "create_session",
            Self::SendMessage => "send_message",
            Self::GuideTurn => "guide_turn",
            Self::StopTurn => "stop_turn",
        }
    }

    pub fn from_tool(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.tool() == name)
    }

    /// Vise un tour précis (guider, arrêter).
    pub fn targets_turn(self) -> bool {
        matches!(self, Self::GuideTurn | Self::StopTurn)
    }

    /// Vise une session existante (tout sauf la création).
    pub fn targets_session(self) -> bool {
        self != Self::CreateSession
    }

    fn text_arg(self) -> Option<&'static str> {
        match self {
            Self::CreateSession => Some("prompt"),
            Self::SendMessage | Self::GuideTurn => Some("text"),
            Self::StopTurn => None,
        }
    }

    fn args(self) -> &'static [&'static str] {
        match self {
            Self::CreateSession => &["requestKey", "project", "prompt"],
            Self::SendMessage => &["requestKey", "session", "text"],
            Self::GuideTurn => &["requestKey", "session", "turn", "text"],
            Self::StopTurn => &["requestKey", "session", "turn", "stopTarget"],
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::CreateSession => "Propose a new session",
            Self::SendMessage => "Propose a message",
            Self::GuideTurn => "Propose guidance for the running turn",
            Self::StopTurn => "Propose stopping the running turn",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::CreateSession => "Ask the user to start one session in a granted project with this prompt. Nothing starts until the user approves it once in Inser. Returns a receipt; follow it with get_request_status.",
            Self::SendMessage => "Ask the user to send this message to a granted session (queued if a turn runs). Nothing is sent until the user approves it once in Inser. Returns a receipt.",
            Self::GuideTurn => "Ask the user to guide the running turn you observed (get_session_status.turn). Refused if that turn changed or ended, or if the engine cannot take guidance. Returns a receipt.",
            Self::StopTurn => "Ask the user to stop the running turn. Use turn and stopTarget from the same get_session_status result. Refused if that turn changed or ended. The session stays open. Returns a receipt.",
        }
    }
}

/// Un droit accordé : plafond d'effets, effets réservés ou consommés, révision.
pub(crate) struct Right {
    pub(crate) limit: u32,
    pub(crate) used: u32,
    /// Change à chaque modification : une demande d'une autre révision n'est plus admise.
    pub(crate) revision: u64,
}

/// Un droit tel que les réglages le montrent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionRightView {
    /// Clé du projet ([`super::ProjectRecord::key`]).
    pub project: String,
    pub action: ActionKind,
    pub limit: u32,
    /// Effets réservés (approuvés) ou consommés, y compris incertains.
    pub used: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RightError {
    UnknownClient,
    /// Le projet n'est pas dans le périmètre de lecture du client.
    ProjectOutOfScope,
    InvalidLimit,
    Closed,
}

impl RightError {
    pub fn code(self) -> &'static str {
        match self {
            Self::UnknownClient => "unknown_client",
            Self::ProjectOutOfScope => "project_out_of_scope",
            Self::InvalidLimit => "invalid_limit",
            Self::Closed => "closed",
        }
    }
}

/// Identifiant d'une demande, tiré au hasard, propre au client qui l'a proposée.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RequestId(String);

impl RequestId {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn from_raw(raw: &str) -> Self {
        Self(raw.to_string())
    }
}

/// Pourquoi une demande n'a pas abouti. Le code part dans le reçu du client.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RequestRefusal {
    /// Refusée par l'utilisateur.
    Denied,
    Expired,
    Revoked,
    ServerOff,
    /// Le droit a été retiré ou modifié depuis la proposition.
    RightsChanged,
    LimitReached,
    /// Le tour visé a été remplacé ou a fini.
    TurnChanged,
    /// La session ou le projet n'est plus disponible, ou Inser ne peut pas le garantir.
    TargetUnavailable,
    ProfileChanged,
    /// Le moteur ne garantit pas cette action.
    NotSupported,
    /// Le chemin local ou le moteur a refusé avant tout effet.
    EngineRefused,
}

impl RequestRefusal {
    pub const ALL: [Self; 11] = [
        Self::Denied,
        Self::Expired,
        Self::Revoked,
        Self::ServerOff,
        Self::RightsChanged,
        Self::LimitReached,
        Self::TurnChanged,
        Self::TargetUnavailable,
        Self::ProfileChanged,
        Self::NotSupported,
        Self::EngineRefused,
    ];

    pub fn code(self) -> &'static str {
        match self {
            Self::Denied => "denied",
            Self::Expired => "expired",
            Self::Revoked => "revoked",
            Self::ServerOff => "server_off",
            Self::RightsChanged => "rights_changed",
            Self::LimitReached => "limit_reached",
            Self::TurnChanged => "turn_changed",
            Self::TargetUnavailable => "target_unavailable",
            Self::ProfileChanged => "profile_changed",
            Self::NotSupported => "not_supported",
            Self::EngineRefused => "engine_refused",
        }
    }
}

/// L'état d'une demande.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestState {
    /// Attend la décision de l'utilisateur.
    Pending,
    /// Approuvée une fois, pas encore admise.
    Approved,
    /// Admise : l'effet est en cours par le chemin local.
    Admitted,
    Done,
    Refused(RequestRefusal),
    /// L'effet a pu avoir lieu ou non ; jamais rejoué.
    Indeterminate,
}

impl RequestState {
    /// L'état rendu au client : en attente, admis, terminé, refusé ou indéterminé.
    pub fn code(self) -> &'static str {
        match self {
            Self::Pending | Self::Approved => "pending",
            Self::Admitted => "admitted",
            Self::Done => "done",
            Self::Refused(_) => "refused",
            Self::Indeterminate => "indeterminate",
        }
    }

    /// Encore retirable : rien n'est parti.
    pub fn open(self) -> bool {
        matches!(self, Self::Pending | Self::Approved)
    }
}

pub(crate) struct ActionRequest {
    pub(crate) id: RequestId,
    pub(crate) client: ClientId,
    client_name: String,
    key: String,
    pub(crate) kind: ActionKind,
    fingerprint: [u8; 32],
    pub(crate) project: String,
    session: Option<String>,
    turn: Option<u32>,
    stop_target: Option<ObservedTurn>,
    text: String,
    profile: String,
    revision: u64,
    created_at_ms: i64,
    expires_at_ms: i64,
    decided_at_ms: Option<i64>,
    pub(crate) state: RequestState,
    result_session: Option<String>,
    /// Une place du plafond est réservée (approuvée, pas encore réglée).
    reserved: bool,
}

/// Une demande telle que le bureau la montre : origine, effet, cible, échéance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestView {
    pub id: RequestId,
    pub client: ClientId,
    /// Nom local du client (gardé après son retrait).
    pub client_name: String,
    pub kind: ActionKind,
    /// Clé du projet.
    pub project: String,
    /// Session visée (clé interne), sauf création.
    pub session: Option<String>,
    pub turn: Option<u32>,
    /// La consigne ou le message proposé (venu du client, jamais d'Inser).
    pub text: String,
    pub created_at_ms: i64,
    pub expires_at_ms: i64,
    pub decided_at_ms: Option<i64>,
    pub state: RequestState,
    /// Session créée, une fois la création faite.
    pub result_session: Option<String>,
}

/// Une demande approuvée et revérifiée, à exécuter par le chemin local.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Admission {
    pub id: RequestId,
    pub kind: ActionKind,
    pub client_name: String,
    pub project: String,
    pub session: Option<String>,
    pub turn: Option<u32>,
    pub stop_target: Option<ObservedTurn>,
    pub text: String,
    /// Le profil de la proposition : le chemin local le compare au profil connecté.
    pub profile: String,
}

/// Le résultat du chemin local pour une demande admise.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Settlement {
    Done { session: Option<String> },
    /// Refusée **avant tout effet** : la place du plafond revient.
    Refused(RequestRefusal),
    /// Effet incertain : compté, jamais rejoué.
    Indeterminate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecideError {
    Unknown,
    /// Déjà décidée, expirée, retirée ou réglée.
    NotPending(RequestState),
    /// La revérification a échoué : la demande est refusée, rien n'est admis.
    Refused(RequestRefusal),
}

fn view(r: &ActionRequest) -> RequestView {
    RequestView {
        id: r.id.clone(),
        client: r.client.clone(),
        client_name: r.client_name.clone(),
        kind: r.kind,
        project: r.project.clone(),
        session: r.session.clone(),
        turn: r.turn,
        text: r.text.clone(),
        created_at_ms: r.created_at_ms,
        expires_at_ms: r.expires_at_ms,
        decided_at_ms: r.decided_at_ms,
        state: r.state,
        result_session: r.result_session.clone(),
    }
}

fn fingerprint(kind: ActionKind, target: &str, turn: Option<u32>, text: &str) -> [u8; 32] {
    let mut ctx = digest::Context::new(&digest::SHA256);
    for part in [kind.tool(), target, &turn.map(|t| t.to_string()).unwrap_or_default(), text] {
        ctx.update(&(part.len() as u64).to_be_bytes());
        ctx.update(part.as_bytes());
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(ctx.finish().as_ref());
    out
}

fn valid_key(key: &str) -> bool {
    (1..=REQUEST_KEY_MAX).contains(&key.len()) && key.chars().all(|c| c.is_ascii_alphanumeric() || "-_.:".contains(c))
}

impl Inner {
    /// Rend la place réservée du plafond, si la révision du droit n'a pas changé.
    fn release(&mut self, i: usize) {
        let r = &mut self.requests[i];
        if !r.reserved {
            return;
        }
        r.reserved = false;
        let (client, key, revision) = (r.client.clone(), (r.project.clone(), r.kind), r.revision);
        if let Some(right) = self.grants.iter_mut().find(|g| g.id == client).and_then(|g| g.rights.get_mut(&key)) {
            if right.revision == revision {
                right.used = right.used.saturating_sub(1);
            }
        }
    }

    fn refuse_request(&mut self, i: usize, reason: RequestRefusal) {
        self.release(i);
        self.requests[i].state = RequestState::Refused(reason);
    }

    /// Refuse les demandes encore retirables qui répondent à `pred`.
    pub(crate) fn withdraw(&mut self, reason: RequestRefusal, pred: impl Fn(&ActionRequest) -> bool) -> bool {
        let mut any = false;
        for i in 0..self.requests.len() {
            if self.requests[i].state.open() && pred(&self.requests[i]) {
                self.refuse_request(i, reason);
                any = true;
            }
        }
        any
    }

    /// Les demandes échues, ou dont l'autorisation a expiré, sont refusées.
    pub(crate) fn sweep(&mut self, now: i64) -> bool {
        let mut any = false;
        for i in 0..self.requests.len() {
            let r = &self.requests[i];
            if !r.state.open() {
                continue;
            }
            let grant_expired = self.grants.iter().find(|g| g.id == r.client).is_some_and(|g| g.expired(now));
            if now >= r.expires_at_ms || grant_expired {
                self.refuse_request(i, RequestRefusal::Expired);
                any = true;
            }
        }
        any
    }

    /// Le client a-t-il accès aux outils d'action (un droit, ou des reçus à suivre) ?
    fn acting(&self, grant: usize) -> bool {
        let g = &self.grants[grant];
        !g.rights.is_empty() || self.requests.iter().any(|r| r.client == g.id)
    }

    fn session(&self, key: &str) -> Option<&SessionRecord> {
        self.snapshot.sessions.iter().find(|s| s.key == key)
    }

    /// Tout ce qui doit encore tenir au moment de décider ou d'admettre.
    fn recheck(&self, i: usize, now: i64, reserve: bool) -> Result<(), RequestRefusal> {
        let r = &self.requests[i];
        if self.shut || !self.enabled {
            return Err(RequestRefusal::ServerOff);
        }
        let Some(g) = self.grants.iter().find(|g| g.id == r.client) else { return Err(RequestRefusal::Revoked) };
        if g.expired(now) || now >= r.expires_at_ms {
            return Err(RequestRefusal::Expired);
        }
        let Some(right) = g.rights.get(&(r.project.clone(), r.kind)).filter(|right| right.revision == r.revision) else {
            return Err(RequestRefusal::RightsChanged);
        };
        if reserve && right.used >= right.limit {
            return Err(RequestRefusal::LimitReached);
        }
        if r.kind == ActionKind::StopTurn {
            let current = r.session.as_deref().and_then(|key| self.session(key)).and_then(SessionRecord::observed_stop);
            if !self.snapshot.complete || self.snapshot.profile.is_none() || current.is_none() || current != r.stop_target {
                return Err(RequestRefusal::TurnChanged);
            }
        }
        match &self.snapshot.profile {
            Some(p) if self.snapshot.complete && *p == r.profile => {}
            Some(p) if *p != r.profile => return Err(RequestRefusal::ProfileChanged),
            _ => return Err(RequestRefusal::TargetUnavailable),
        }
        if !g.projects.contains(&r.project) || !self.snapshot.projects.iter().any(|p| p.key == r.project) {
            return Err(RequestRefusal::TargetUnavailable);
        }
        if let Some(key) = &r.session {
            let Some(s) = self.session(key).filter(|s| s.project == r.project && s.state != SessionState::Archived) else {
                return Err(RequestRefusal::TargetUnavailable);
            };
            if r.kind.targets_turn() && (r.turn.is_none() || s.turn != r.turn) {
                return Err(RequestRefusal::TurnChanged);
            }
            if r.kind == ActionKind::GuideTurn && !s.steerable {
                return Err(RequestRefusal::NotSupported);
            }
        }
        Ok(())
    }
}

/// Un refus d'outil d'action : code et phrase fixes, jamais un argument recopié.
fn action_refusal(code: &str) -> Value {
    let message = match code {
        "not_found" => "Not found or not permitted.",
        "not_permitted" => "This client may not propose this action for this project.",
        "key_conflict" => "This requestKey was already used with different content. Use a new key.",
        "limit_reached" => "The limit for this action is reached.",
        "turn_changed" => "The turn you named is no longer the running turn. Read the session again.",
        "not_supported" => "This session's engine cannot take this action here.",
        "too_many_requests" => "Too many requests are waiting. Follow the existing receipts first.",
        _ => "Inser cannot guarantee the target right now. Try again later.",
    };
    tool_result(json!({ "error": code, "message": message }), true)
}

fn tool_code(reason: RefusalReason) -> &'static str {
    match reason {
        RefusalReason::OutOfScope => "not_found",
        RefusalReason::ActionNotGranted => "not_permitted",
        RefusalReason::KeyConflict => "key_conflict",
        RefusalReason::LimitReached => "limit_reached",
        RefusalReason::TurnChanged => "turn_changed",
        RefusalReason::NotSupported => "not_supported",
        RefusalReason::TooManyRequests => "too_many_requests",
        _ => "unavailable",
    }
}

/// Le schéma d'un outil d'action.
pub(super) fn action_schema(kind: ActionKind) -> Value {
    let mut props = Map::new();
    for a in kind.args() {
        let schema = match *a {
            "requestKey" => json!({
                "type": "string", "minLength": 1, "maxLength": REQUEST_KEY_MAX, "pattern": "^[A-Za-z0-9._:-]+$",
                "description": "Your idempotency key. The same key with the same content returns the same receipt; other content is refused.",
            }),
            "project" => json!({ "type": "string", "description": "Project id from list_projects." }),
            "session" => json!({ "type": "string", "description": "Session id from list_sessions." }),
            "turn" => json!({ "type": "integer", "minimum": 1, "description": "The running turn you observed (get_session_status.turn)." }),
            "stopTarget" => json!({ "type": "string", "pattern": "^[0-9a-f]{64}$", "description": "Opaque stopTarget from get_session_status for this turn. If missing, targeted stop is unavailable." }),
            _ => json!({ "type": "string", "minLength": 1, "maxLength": TEXT_MAX, "description": "Plain text." }),
        };
        props.insert(a.to_string(), schema);
    }
    json!({
        "name": kind.tool(),
        "title": kind.title(),
        "description": kind.description(),
        "inputSchema": { "type": "object", "properties": props, "required": kind.args(), "additionalProperties": false },
        "annotations": {
            "title": kind.title(),
            "readOnlyHint": false,
            "destructiveHint": kind == ActionKind::StopTurn,
            "idempotentHint": true,
            "openWorldHint": false,
        },
    })
}

pub(super) fn status_schema() -> Value {
    json!({
        "name": STATUS_TOOL,
        "title": "Request status",
        "description": "State of one of your requests: pending (waiting for the user), admitted, done, refused (with a reason) or indeterminate (never retried).",
        "inputSchema": {
            "type": "object",
            "properties": { "request": { "type": "string", "description": "Receipt id returned by an action tool." } },
            "required": ["request"],
            "additionalProperties": false,
        },
        "annotations": { "title": "Request status", "readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false },
    })
}

impl ControlMcp {
    pub(crate) fn notify_requests(&self) {
        self.changes.send_modify(|g| *g = g.wrapping_add(1));
    }

    /// Avance à chaque changement d'une demande ou d'un droit : le bureau se met à jour.
    pub fn watch_requests(&self) -> tokio::sync::watch::Receiver<u64> {
        self.changes.subscribe()
    }

    // ---------- droits (réglages) ----------

    /// Accorde (`Some(plafond)`) ou retire (`None`) le droit de proposer `action` dans
    /// `project`. Toute modification change la révision : ce qui attend sous l'ancienne est
    /// refusé (`rights_changed`).
    pub fn set_action_right(&self, client: &ClientId, project: &str, action: ActionKind, limit: Option<u32>) -> Result<(), RightError> {
        let mut inner = self.lock();
        if inner.shut {
            return Err(RightError::Closed);
        }
        let Some(gi) = inner.grants.iter().position(|g| &g.id == client) else { return Err(RightError::UnknownClient) };
        if !inner.grants[gi].projects.contains(project) {
            return Err(RightError::ProjectOutOfScope);
        }
        if limit.is_some_and(|l| !(1..=ACTION_LIMIT_MAX).contains(&l)) {
            return Err(RightError::InvalidLimit);
        }
        let key = (project.to_string(), action);
        if inner.grants[gi].rights.get(&key).map(|r| r.limit) == limit {
            return Ok(());
        }
        inner.withdraw(RequestRefusal::RightsChanged, |r| &r.client == client && r.project == project && r.kind == action);
        inner.next_version += 1;
        let revision = inner.next_version;
        let rights = &mut inner.grants[gi].rights;
        match limit {
            None => {
                rights.remove(&key);
            }
            Some(limit) => {
                let used = rights.get(&key).map_or(0, |r| r.used);
                rights.insert(key, Right { limit, used, revision });
            }
        }
        drop(inner);
        self.notify_requests();
        Ok(())
    }

    // ---------- demandes (bureau) ----------

    /// Toutes les demandes gardées, de la plus ancienne à la plus récente.
    pub fn requests(&self) -> Vec<RequestView> {
        let now = self.clock.now_ms();
        let mut inner = self.lock();
        let changed = inner.sweep(now);
        let out = inner.requests.iter().map(view).collect();
        drop(inner);
        if changed {
            self.notify_requests();
        }
        out
    }

    /// Le nombre de demandes qui attendent une décision.
    pub fn pending_count(&self) -> usize {
        self.requests().iter().filter(|r| r.state == RequestState::Pending).count()
    }

    /// Le client qui a fait créer `session` : la provenance montrée au bureau.
    pub fn origin_of(&self, session: &str) -> Option<String> {
        let inner = self.lock();
        inner
            .requests
            .iter()
            .rev()
            .find(|r| r.kind == ActionKind::CreateSession && r.state == RequestState::Done && r.result_session.as_deref() == Some(session))
            .map(|r| r.client_name.clone())
    }

    /// La décision de l'utilisateur, une seule fois, depuis le bureau. Approuver revérifie tout
    /// et réserve une place du plafond ; refuser clôt la demande.
    pub fn decide(&self, id: &RequestId, approve: bool) -> Result<RequestView, DecideError> {
        let now = self.clock.now_ms();
        let mut inner = self.lock();
        inner.sweep(now);
        let result = (|| {
            let i = inner.requests.iter().position(|r| &r.id == id).ok_or(DecideError::Unknown)?;
            let state = inner.requests[i].state;
            if state != RequestState::Pending {
                return Err(DecideError::NotPending(state));
            }
            inner.requests[i].decided_at_ms = Some(now);
            if !approve {
                inner.refuse_request(i, RequestRefusal::Denied);
                return Ok(view(&inner.requests[i]));
            }
            if let Err(reason) = inner.recheck(i, now, true) {
                inner.refuse_request(i, reason);
                return Err(DecideError::Refused(reason));
            }
            let (client, key) = (inner.requests[i].client.clone(), (inner.requests[i].project.clone(), inner.requests[i].kind));
            if let Some(right) = inner.grants.iter_mut().find(|g| g.id == client).and_then(|g| g.rights.get_mut(&key)) {
                right.used += 1;
            }
            let r = &mut inner.requests[i];
            r.reserved = true;
            r.state = RequestState::Approved;
            Ok(view(r))
        })();
        drop(inner);
        self.notify_requests();
        result
    }

    /// Les demandes approuvées, revérifiées une dernière fois, qui passent à « admise » : chacune
    /// n'est rendue qu'une fois. Celles qui ne tiennent plus sont refusées.
    pub fn take_admissions(&self) -> Vec<Admission> {
        let now = self.clock.now_ms();
        let mut inner = self.lock();
        let mut changed = inner.sweep(now);
        let mut out = Vec::new();
        for i in 0..inner.requests.len() {
            if inner.requests[i].state != RequestState::Approved {
                continue;
            }
            changed = true;
            if let Err(reason) = inner.recheck(i, now, false) {
                inner.refuse_request(i, reason);
                continue;
            }
            let r = &mut inner.requests[i];
            r.state = RequestState::Admitted;
            out.push(Admission {
                id: r.id.clone(),
                kind: r.kind,
                client_name: r.client_name.clone(),
                project: r.project.clone(),
                session: r.session.clone(),
                turn: r.turn,
                stop_target: r.stop_target,
                text: r.text.clone(),
                profile: r.profile.clone(),
            });
        }
        drop(inner);
        if changed {
            self.notify_requests();
        }
        out
    }

    /// Les demandes admises dont l'effet n'est pas encore réglé.
    pub fn in_flight(&self) -> Vec<RequestView> {
        self.lock().requests.iter().filter(|r| r.state == RequestState::Admitted).map(view).collect()
    }

    /// Le résultat du chemin local pour une demande admise ; `false` si elle ne l'était pas.
    pub fn settle(&self, id: &RequestId, outcome: Settlement) -> bool {
        let mut inner = self.lock();
        let Some(i) = inner.requests.iter().position(|r| &r.id == id && r.state == RequestState::Admitted) else { return false };
        match outcome {
            Settlement::Refused(reason) => inner.refuse_request(i, reason),
            Settlement::Done { session } => {
                let r = &mut inner.requests[i];
                r.reserved = false;
                r.state = RequestState::Done;
                if r.kind == ActionKind::CreateSession {
                    r.result_session = session;
                }
            }
            Settlement::Indeterminate => {
                let r = &mut inner.requests[i];
                r.reserved = false;
                r.state = RequestState::Indeterminate;
            }
        }
        drop(inner);
        self.notify_requests();
        true
    }

    // ---------- côté client (canal) ----------

    fn receipt(&self, client: &ClientId, r: &ActionRequest) -> Value {
        let mut o = json!({
            "request": r.id.as_str(),
            "operation": r.kind.tool(),
            "status": r.state.code(),
            "project": self.opaque(client, 'p', &r.project),
            "expiresAt": updated_at(Some(r.expires_at_ms)),
            "readOnly": false,
        });
        match r.state {
            RequestState::Pending | RequestState::Approved => o["awaiting"] = json!("local_decision"),
            RequestState::Refused(reason) => o["reason"] = json!(reason.code()),
            _ => {}
        }
        if let Some(s) = r.session.as_ref().or(r.result_session.as_ref()) {
            o["session"] = json!(self.opaque(client, 's', s));
        }
        if let Some(t) = r.turn {
            o["turn"] = json!(t);
        }
        o
    }

    /// Un outil d'action ou de reçu. `None` : ce n'en est pas un, ou le client n'agit pas (le
    /// chemin de lecture le refuse alors comme avant, `read_only`).
    pub(super) fn call_action(
        &self, inner: &mut Inner, grant: usize, now: i64, client: &ClientId, name: &str, params: &Value,
    ) -> Option<Result<Value, RpcFail>> {
        let kind = ActionKind::from_tool(name);
        if kind.is_none() && name != STATUS_TOOL {
            return None;
        }
        if !inner.acting(grant) {
            return None;
        }
        if inner.sweep(now) {
            self.notify_requests();
        }
        let tool: &'static str = kind.map_or(STATUS_TOOL, ActionKind::tool);
        let invalid = |inner: &mut Inner| -> Result<Value, RpcFail> {
            ControlMcp::refuse(inner, now, client, Some(tool), RefusalReason::InvalidArguments);
            Err(RpcFail(INVALID_PARAMS, "Invalid arguments.", Some("invalid_arguments")))
        };
        let args = match params.get("arguments") {
            None | Some(Value::Null) => Map::new(),
            Some(Value::Object(m)) => m.clone(),
            Some(_) => return Some(invalid(inner)),
        };
        let allowed: &[&str] = match kind {
            Some(k) => k.args(),
            None => &["request"],
        };
        if args.keys().any(|k| !allowed.contains(&k.as_str())) {
            return Some(invalid(inner));
        }
        let text_of = |k: &str| args.get(k).and_then(Value::as_str);
        let refused = |inner: &mut Inner, reason: RefusalReason| -> Result<Value, RpcFail> {
            ControlMcp::refuse(inner, now, client, Some(tool), reason);
            Ok(action_refusal(tool_code(reason)))
        };

        let Some(kind) = kind else {
            let Some(id) = text_of("request") else { return Some(invalid(inner)) };
            let Some(r) = inner.requests.iter().find(|r| r.id.as_str() == id && &r.client == client) else {
                return Some(refused(inner, RefusalReason::OutOfScope));
            };
            let receipt = self.receipt(client, r);
            ControlMcp::note_read(inner, grant, now);
            return Some(Ok(tool_result(receipt, false)));
        };

        // Arguments stricts, avant toute recherche.
        let Some(key) = text_of("requestKey").filter(|k| valid_key(k)) else { return Some(invalid(inner)) };
        let target_arg = if kind.targets_session() { "session" } else { "project" };
        let Some(target) = text_of(target_arg) else { return Some(invalid(inner)) };
        let text = match kind.text_arg() {
            None => String::new(),
            Some(k) => match text_of(k) {
                Some(t) if !t.trim().is_empty() && t.chars().count() <= TEXT_MAX => t.to_string(),
                _ => return Some(invalid(inner)),
            },
        };
        let turn = if kind.targets_turn() {
            match args.get("turn").and_then(Value::as_u64).and_then(|t| u32::try_from(t).ok()).filter(|t| *t > 0) {
                Some(t) => Some(t),
                None => return Some(invalid(inner)),
            }
        } else {
            None
        };
        let token = match args.get("stopTarget") {
            None => None,
            Some(Value::String(value)) if value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()) => {
                Some(value.as_str())
            }
            _ => return Some(invalid(inner)),
        };
        // L'arrêt n'a pas de texte. Sa cible opaque fait partie du contenu de
        // la demande, y compris si le numéro du tour est réutilisé.
        let fp = fingerprint(kind, target, turn, token.unwrap_or(&text));

        // Même client, même opération, même clé : le reçu connu, ou un refus si le contenu diffère.
        if let Some(r) = inner.requests.iter().find(|r| &r.client == client && r.kind == kind && r.key == key) {
            if r.fingerprint == fp {
                let receipt = self.receipt(client, r);
                ControlMcp::note_read(inner, grant, now);
                return Some(Ok(tool_result(receipt, false)));
            }
            return Some(refused(inner, RefusalReason::KeyConflict));
        }

        // La cible, résolue dans le périmètre de ce client seulement.
        let g = &inner.grants[grant];
        if token.is_some() && (!inner.snapshot.complete || inner.snapshot.profile.is_none()) {
            return Some(refused(inner, RefusalReason::TurnChanged));
        }
        let (project, session) = if kind.targets_session() {
            match inner.snapshot.sessions.iter().find(|s| g.projects.contains(&s.project) && self.opaque(client, 's', &s.key) == target) {
                Some(s) => (s.project.clone(), Some(s.clone())),
                None => return Some(refused(inner, RefusalReason::OutOfScope)),
            }
        } else {
            match g.projects.iter().find(|k| self.opaque(client, 'p', k) == target && inner.snapshot.projects.iter().any(|p| &p.key == *k)) {
                Some(k) => (k.clone(), None),
                None => return Some(refused(inner, RefusalReason::OutOfScope)),
            }
        };
        let Some(right) = g.rights.get(&(project.clone(), kind)) else {
            return Some(refused(inner, RefusalReason::ActionNotGranted));
        };
        let (limit, used, revision) = (right.limit, right.used, right.revision);
        let profile = match &inner.snapshot.profile {
            Some(p) if inner.snapshot.complete => p.clone(),
            _ => return Some(refused(inner, RefusalReason::TargetUnavailable)),
        };
        let mut stop_target = None;
        if let Some(s) = &session {
            if s.state == SessionState::Archived {
                return Some(refused(inner, RefusalReason::TargetUnavailable));
            }
            if kind.targets_turn() && s.turn != turn {
                return Some(refused(inner, RefusalReason::TurnChanged));
            }
            if kind == ActionKind::StopTurn {
                let Some(token) = token else {
                    return Some(refused(inner, RefusalReason::NotSupported));
                };
                let Some((observed, expected)) = self.stop_observation(inner, grant, s) else {
                    return Some(refused(inner, RefusalReason::TurnChanged));
                };
                if token != expected {
                    return Some(refused(inner, RefusalReason::TurnChanged));
                }
                stop_target = Some(observed);
            }
            if kind == ActionKind::GuideTurn && !s.steerable {
                return Some(refused(inner, RefusalReason::NotSupported));
            }
        }
        let waiting = inner
            .requests
            .iter()
            .filter(|r| &r.client == client && r.project == project && r.kind == kind && r.state == RequestState::Pending)
            .count() as u32;
        if used + waiting >= limit {
            return Some(refused(inner, RefusalReason::LimitReached));
        }
        let mine = inner.requests.iter().filter(|r| &r.client == client).count();
        let open = inner.requests.iter().filter(|r| &r.client == client && r.state.open()).count();
        if open >= PENDING_PER_CLIENT || mine >= REQUESTS_PER_CLIENT {
            return Some(refused(inner, RefusalReason::TooManyRequests));
        }
        if inner.requests.len() >= REQUEST_LOG_CAP {
            // Seuls les reçus réglés d'un client retiré peuvent partir : un client autorisé
            // retrouve toujours le sien.
            let evict = inner.requests.iter().position(|r| {
                !matches!(r.state, RequestState::Pending | RequestState::Approved | RequestState::Admitted)
                    && !inner.grants.iter().any(|g| g.id == r.client)
            });
            match evict {
                Some(i) => {
                    inner.requests.remove(i);
                }
                None => return Some(refused(inner, RefusalReason::TooManyRequests)),
            }
        }
        let g = &inner.grants[grant];
        let expires_at_ms = g.expires_at_ms.map_or(now + REQUEST_TTL_MS, |at| at.min(now + REQUEST_TTL_MS));
        let request = ActionRequest {
            id: RequestId(format!("r_{}", self.random_hex(12))),
            client: client.clone(),
            client_name: g.name.clone(),
            key: key.to_string(),
            kind,
            fingerprint: fp,
            project,
            session: session.map(|s| s.key),
            turn,
            stop_target,
            text,
            profile,
            revision,
            created_at_ms: now,
            expires_at_ms,
            decided_at_ms: None,
            state: RequestState::Pending,
            result_session: None,
            reserved: false,
        };
        let receipt = self.receipt(client, &request);
        inner.requests.push_back(request);
        ControlMcp::note_read(inner, grant, now);
        self.notify_requests();
        Some(Ok(tool_result(receipt, false)))
    }

    /// Le tour d'une session, rendu seulement à qui peut guider ou arrêter dans son projet.
    pub(super) fn may_target_turns(inner: &Inner, grant: usize, project: &str) -> bool {
        let rights = &inner.grants[grant].rights;
        [ActionKind::GuideTurn, ActionKind::StopTurn].iter().any(|k| rights.contains_key(&(project.to_string(), *k)))
    }

    /// Outils d'action et de reçu offerts à ce client.
    pub(super) fn action_tools(inner: &Inner, grant: usize) -> Vec<Value> {
        if !inner.acting(grant) {
            return Vec::new();
        }
        let rights = &inner.grants[grant].rights;
        let mut out: Vec<Value> =
            ActionKind::ALL.into_iter().filter(|k| rights.keys().any(|(_, a)| a == k)).map(action_schema).collect();
        out.push(status_schema());
        out
    }

    pub(super) fn acting_client(inner: &Inner, grant: usize) -> bool {
        inner.acting(grant)
    }
}
