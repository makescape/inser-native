//! Contrat mobile `inser.mobile/1` (US45 · MOB-01) : ce qu'un téléphone ou une tablette associé
//! reçoit d'un hôte Agents, limité au périmètre accordé à cet appareil. Le poste reste la source de
//! vérité ; ce module ne contient que des types, la projection pure et les règles du client.
//!
//! Rien ici n'écoute, n'authentifie ni n'associe un appareil : l'association et ses droits
//! viennent de US44. Aucune méthode `mobile_*` n'est servie par le daemon actuel. Les vecteurs
//! communs aux clients Apple et Android sont dans `mobile/contract/v1/`, leur documentation dans
//! `mobile/contract/README.md`.

use std::collections::BTreeSet;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// La seule version servie et acceptée.
pub const CONTRACT: &str = "inser.mobile/1";
const PREFIX: &str = "inser.mobile/";

/// Bornes de lecture, identiques pour tous les clients.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Limits {
    pub events_per_page: u32,
    pub snapshot_events: u32,
    pub diff_lines: u32,
    pub diff_bytes: u32,
}

pub const LIMITS: Limits = Limits {
    events_per_page: 50,
    snapshot_events: 50,
    diff_lines: 200,
    diff_bytes: 16_384,
};

/// Version majeure d'une chaîne `inser.mobile/<n>`.
pub fn contract_major(contract: &str) -> Option<u32> {
    contract.strip_prefix(PREFIX)?.parse().ok()
}

/// Ce qu'un hôte peut offrir et ce qu'une association peut accorder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Capability {
    #[serde(rename = "sessions.read")]
    SessionsRead,
    #[serde(rename = "thread.read")]
    ThreadRead,
    #[serde(rename = "diff.read")]
    DiffRead,
    #[serde(rename = "decision.once")]
    DecisionOnce,
}

impl Capability {
    pub const ALL: [Capability; 4] = [
        Self::SessionsRead,
        Self::ThreadRead,
        Self::DiffRead,
        Self::DecisionOnce,
    ];
}

/// Les méthodes proposées. Aucune ne reprend un nom `harness_*`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Hello,
    Sessions,
    Snapshot,
    Events,
    Request,
    AlertOpen,
    Decide,
    Receipt,
}

impl Method {
    pub const ALL: [Method; 8] = [
        Self::Hello,
        Self::Sessions,
        Self::Snapshot,
        Self::Events,
        Self::Request,
        Self::AlertOpen,
        Self::Decide,
        Self::Receipt,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Hello => "mobile_hello",
            Self::Sessions => "mobile_sessions",
            Self::Snapshot => "mobile_snapshot",
            Self::Events => "mobile_events",
            Self::Request => "mobile_request",
            Self::AlertOpen => "mobile_alert_open",
            Self::Decide => "mobile_decide",
            Self::Receipt => "mobile_receipt",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.name() == name)
    }

    /// La capacité effective exigée ; `mobile_hello` n'en demande aucune.
    pub fn needs(self) -> Option<Capability> {
        match self {
            Self::Hello => None,
            Self::Sessions | Self::AlertOpen => Some(Capability::SessionsRead),
            Self::Snapshot | Self::Events => Some(Capability::ThreadRead),
            Self::Request => Some(Capability::DiffRead),
            Self::Decide | Self::Receipt => Some(Capability::DecisionOnce),
        }
    }

    /// La seule écriture du contrat.
    pub fn writes(self) -> bool {
        self == Self::Decide
    }
}

/// Codes d'erreur stables. Un code inconnu (version future) se lit `Unknown`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    ContractIncompatible,
    CapabilityMissing,
    NotPaired,
    Revoked,
    GrantExpired,
    NotFound,
    RequestExpired,
    RequestResolved,
    RevisionChanged,
    DiffIncomplete,
    CursorGap,
    KeyConflict,
    ReceiptUnknown,
    InvalidParams,
    #[serde(other)]
    Unknown,
}

/// Conduite attendue du client pour chaque code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Handling {
    /// État dégradé explicite, action masquée ; rien ne part.
    Degrade,
    /// Réassocier l'appareil depuis le poste.
    Pair,
    /// Purger les données privées en cache et cesser les lectures.
    Purge,
    /// Relire la demande ou la ressource avant tout nouvel essai.
    Reread,
    /// Abandonner le curseur et relire un instantané.
    Snapshot,
    /// Résultat inconnu : lire le reçu avant toute autre décision.
    Receipt,
}

impl ErrorCode {
    pub const KNOWN: [ErrorCode; 14] = [
        Self::ContractIncompatible,
        Self::CapabilityMissing,
        Self::NotPaired,
        Self::Revoked,
        Self::GrantExpired,
        Self::NotFound,
        Self::RequestExpired,
        Self::RequestResolved,
        Self::RevisionChanged,
        Self::DiffIncomplete,
        Self::CursorGap,
        Self::KeyConflict,
        Self::ReceiptUnknown,
        Self::InvalidParams,
    ];

    pub fn handling(self) -> Handling {
        match self {
            Self::ContractIncompatible | Self::CapabilityMissing | Self::InvalidParams => {
                Handling::Degrade
            }
            Self::NotPaired | Self::GrantExpired => Handling::Pair,
            Self::Revoked => Handling::Purge,
            Self::NotFound
            | Self::RequestExpired
            | Self::RequestResolved
            | Self::RevisionChanged
            | Self::DiffIncomplete
            | Self::KeyConflict
            | Self::ReceiptUnknown => Handling::Reread,
            Self::CursorGap => Handling::Snapshot,
            Self::Unknown => Handling::Receipt,
        }
    }

    /// Le refus vient de l'association elle-même : aucune autre méthode ne réussira.
    fn ends_access(self) -> bool {
        matches!(
            self,
            Self::ContractIncompatible | Self::NotPaired | Self::Revoked | Self::GrantExpired
        )
    }
}

/// Corps d'erreur : un code et, selon lui, ce qu'il faut pour relire sans deviner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refusal {
    pub code: ErrorCode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capability: Option<Capability>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supported: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution: Option<Resolution>,
}

impl Refusal {
    pub fn new(code: ErrorCode) -> Self {
        Self {
            code,
            capability: None,
            revision: None,
            supported: None,
            resolution: None,
        }
    }

    pub fn incompatible() -> Self {
        Self {
            supported: Some(vec![CONTRACT.to_string()]),
            ..Self::new(ErrorCode::ContractIncompatible)
        }
    }

    pub fn missing(capability: Capability) -> Self {
        Self {
            capability: Some(capability),
            ..Self::new(ErrorCode::CapabilityMissing)
        }
    }
}

/// Enveloppe de succès.
pub fn ok(value: impl Serialize) -> Value {
    json!({ "contract": CONTRACT, "ok": value })
}

/// Enveloppe d'erreur.
pub fn refused(refusal: &Refusal) -> Value {
    json!({ "contract": CONTRACT, "error": refusal })
}

/// Lit une enveloppe. Une autre version est incompatible ; un contenu illisible est un résultat
/// inconnu, jamais un succès.
pub fn decode<T: DeserializeOwned>(reply: &Value) -> Result<T, Refusal> {
    match reply.get("contract").and_then(Value::as_str) {
        Some(CONTRACT) => {}
        _ => return Err(Refusal::new(ErrorCode::ContractIncompatible)),
    }
    if reply.get("ok").is_some() && reply.get("error").is_some() {
        return Err(Refusal::new(ErrorCode::Unknown));
    }
    if let Some(error) = reply.get("error") {
        return Err(serde_json::from_value(error.clone())
            .unwrap_or_else(|_| Refusal::new(ErrorCode::Unknown)));
    }
    reply
        .get("ok")
        .cloned()
        .and_then(|v| serde_json::from_value(v).ok())
        .ok_or_else(|| Refusal::new(ErrorCode::Unknown))
}

// ---------- identités et vues projetées ----------

/// L'hôte est désigné par un identifiant stable ; son libellé peut être homonyme d'un autre.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostRef {
    pub id: String,
    pub label: String,
}

/// Position dans le journal d'une session. Une autre `epoch` invalide le curseur.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cursor {
    pub epoch: String,
    pub seq: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Event {
    pub seq: u64,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

impl Event {
    /// Un événement de demande ; `seq` est attribué à l'ajout au journal.
    pub fn request(kind: &str, turn: u32, request_id: &str, revision: Option<u32>) -> Self {
        Self {
            seq: 0,
            kind: kind.into(),
            turn: Some(turn),
            request_id: Some(request_id.into()),
            revision,
            text: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveRequest {
    pub request_id: String,
    pub revision: u32,
    pub turn: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionView {
    pub host_id: String,
    pub project_id: String,
    pub project_label: String,
    pub session_id: String,
    pub title: String,
    pub state: String,
    pub turn: u32,
    pub active_requests: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sessions {
    pub host: HostRef,
    pub sessions: Vec<SessionView>,
}

/// L'état autorisé d'une session à un curseur donné.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub host: HostRef,
    pub project_id: String,
    pub session_id: String,
    pub cursor: Cursor,
    /// Faux si le début du journal n'est plus conservé ou dépasse la borne : l'historique est incomplet.
    pub complete: bool,
    pub events: Vec<Event>,
    pub active_requests: Vec<ActiveRequest>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Page {
    pub host: HostRef,
    pub session_id: String,
    pub after: Cursor,
    pub limit: u32,
    pub events: Vec<Event>,
    pub next: Cursor,
    pub more: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffPreview {
    pub lines: Vec<String>,
    pub total_lines: u32,
    pub truncated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RequestState {
    Open,
    Expired,
    Resolved,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Decision {
    Allow,
    Deny,
}

/// v1 ne connaît que la réponse ponctuelle ; `turn` et `task` restent au poste.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DecisionScope {
    Once,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ResolvedBy {
    Device,
    Host,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Resolution {
    pub decision: Decision,
    pub revision: u32,
    pub at_ms: i64,
    pub by: ResolvedBy,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestView {
    pub host_id: String,
    pub project_id: String,
    pub session_id: String,
    pub turn: u32,
    pub request_id: String,
    pub revision: u32,
    pub effect: String,
    pub summary: String,
    pub sensitive: bool,
    /// L'accord se donne sur l'hôte : seul un refus est admis d'ici. Absent : les deux le sont.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deny_only: bool,
    pub state: RequestState,
    pub expires_at_ms: i64,
    pub diff: DiffPreview,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution: Option<Resolution>,
}

/// Paramètres de `mobile_decide`. La clé d'idempotence est choisie par l'appareil.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DecideCall {
    pub request_id: String,
    pub revision: u32,
    pub decision: Decision,
    pub scope: DecisionScope,
    pub key: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    Applied,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Receipt {
    pub key: String,
    pub host_id: String,
    pub session_id: String,
    pub request_id: String,
    pub revision: u32,
    pub decision: Decision,
    pub scope: DecisionScope,
    pub outcome: Outcome,
    pub device: String,
    pub at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReceiptReply {
    pub receipt: Receipt,
}

/// Réponse de `mobile_alert_open` : de quoi relire la demande, rien d'autre.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AlertRef {
    pub host_id: String,
    pub session_id: String,
    pub request_id: String,
}

/// Charge utile d'une notification : opaque, aucun champ supplémentaire n'est accepté.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AlertPayload {
    pub contract: String,
    pub alert: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Hello {
    pub host: HostRef,
    pub device: String,
    pub account: String,
    pub grant_version: u32,
    pub projects: Vec<String>,
    /// Ce que l'hôte sait servir.
    pub offered: Vec<Capability>,
    /// Ce que cet appareil peut effectivement faire : offert ∩ accordé.
    pub capabilities: Vec<Capability>,
    pub expires_at_ms: i64,
    pub limits: Limits,
}

// ---------- projection côté hôte ----------

/// Données de l'hôte avant filtrage. Les identifiants de projet, session et demande ne sont
/// uniques qu'au sein d'un hôte.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostSource {
    pub id: String,
    pub label: String,
    pub offered: Vec<Capability>,
    pub projects: Vec<ProjectSource>,
    pub sessions: Vec<SessionSource>,
    pub requests: Vec<RequestSource>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectSource {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSource {
    pub id: String,
    pub project: String,
    pub title: String,
    pub state: String,
    pub turn: u32,
    pub journal: JournalSource,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JournalSource {
    pub epoch: String,
    /// Premier `seq` encore conservé.
    pub retained_from: u64,
    pub events: Vec<Event>,
}

impl JournalSource {
    fn head(&self) -> u64 {
        self.events
            .last()
            .map_or(self.retained_from.saturating_sub(1), |e| e.seq)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestSource {
    pub id: String,
    pub session: String,
    pub turn: u32,
    pub revision: u32,
    pub effect: String,
    pub summary: String,
    pub sensitive: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deny_only: bool,
    pub expires_at_ms: i64,
    pub diff: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution: Option<Resolution>,
}

impl RequestSource {
    pub fn state(&self, now_ms: i64) -> RequestState {
        if self.resolution.is_some() {
            RequestState::Resolved
        } else if now_ms >= self.expires_at_ms {
            RequestState::Expired
        } else {
            RequestState::Open
        }
    }
}

/// Périmètre effectif d'un appareil sur un hôte, déjà authentifié par l'association (US44).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Access {
    pub projects: BTreeSet<String>,
    pub capabilities: BTreeSet<Capability>,
}

impl Access {
    /// Une capacité accordée mais non offerte par l'hôte n'est pas effective.
    pub fn new(offered: &[Capability], granted: &[Capability], projects: &[String]) -> Self {
        Self {
            projects: projects.iter().cloned().collect(),
            capabilities: granted
                .iter()
                .copied()
                .filter(|c| offered.contains(c))
                .collect(),
        }
    }

    fn require(&self, capability: Capability) -> Result<(), Refusal> {
        if self.capabilities.contains(&capability) {
            Ok(())
        } else {
            Err(Refusal::missing(capability))
        }
    }
}

/// Aperçu borné en lignes et en octets, coupé sur une frontière de caractère.
pub fn bound_diff(lines: &[String]) -> DiffPreview {
    let mut budget = LIMITS.diff_bytes as usize;
    let mut kept = Vec::new();
    let mut truncated = false;
    for line in lines {
        if kept.len() == LIMITS.diff_lines as usize || budget == 0 {
            truncated = true;
            break;
        }
        if line.len() <= budget {
            budget -= line.len();
            kept.push(line.clone());
        } else {
            let mut end = budget;
            while !line.is_char_boundary(end) {
                end -= 1;
            }
            kept.push(line[..end].to_string());
            truncated = true;
            break;
        }
    }
    DiffPreview {
        lines: kept,
        total_lines: u32::try_from(lines.len()).unwrap_or(u32::MAX),
        truncated,
    }
}

impl HostSource {
    pub fn host(&self) -> HostRef {
        HostRef {
            id: self.id.clone(),
            label: self.label.clone(),
        }
    }

    fn project_label(&self, id: &str) -> String {
        self.projects
            .iter()
            .find(|p| p.id == id)
            .map(|p| p.label.clone())
            .unwrap_or_default()
    }

    /// Hors périmètre et inexistant donnent la même réponse : l'existence n'est pas révélée.
    fn session(&self, access: &Access, id: &str) -> Result<&SessionSource, Refusal> {
        self.sessions
            .iter()
            .find(|s| s.id == id && access.projects.contains(&s.project))
            .ok_or(Refusal::new(ErrorCode::NotFound))
    }

    fn active(&self, session: &str, now_ms: i64) -> Vec<ActiveRequest> {
        self.requests
            .iter()
            .filter(|r| r.session == session && r.state(now_ms) == RequestState::Open)
            .map(|r| ActiveRequest {
                request_id: r.id.clone(),
                revision: r.revision,
                turn: r.turn,
            })
            .collect()
    }

    pub fn sessions(&self, access: &Access, now_ms: i64) -> Result<Sessions, Refusal> {
        access.require(Capability::SessionsRead)?;
        let sessions = self
            .sessions
            .iter()
            .filter(|s| access.projects.contains(&s.project))
            .map(|s| SessionView {
                host_id: self.id.clone(),
                project_id: s.project.clone(),
                project_label: self.project_label(&s.project),
                session_id: s.id.clone(),
                title: s.title.clone(),
                state: s.state.clone(),
                turn: s.turn,
                active_requests: u32::try_from(self.active(&s.id, now_ms).len())
                    .unwrap_or(u32::MAX),
            })
            .collect();
        Ok(Sessions {
            host: self.host(),
            sessions,
        })
    }

    pub fn snapshot(
        &self,
        access: &Access,
        session_id: &str,
        now_ms: i64,
    ) -> Result<Snapshot, Refusal> {
        access.require(Capability::ThreadRead)?;
        let session = self.session(access, session_id)?;
        let journal = &session.journal;
        let tail = journal
            .events
            .len()
            .saturating_sub(LIMITS.snapshot_events as usize);
        Ok(Snapshot {
            host: self.host(),
            project_id: session.project.clone(),
            session_id: session.id.clone(),
            cursor: Cursor {
                epoch: journal.epoch.clone(),
                seq: journal.head(),
            },
            complete: journal.retained_from <= 1 && tail == 0,
            events: journal.events[tail..].to_vec(),
            active_requests: self.active(&session.id, now_ms),
        })
    }

    /// Une page après `after`. Autre époque, curseur futur ou début purgé : `cursor_gap`.
    pub fn page(
        &self,
        access: &Access,
        session_id: &str,
        after: &Cursor,
        limit: u64,
    ) -> Result<Page, Refusal> {
        access.require(Capability::ThreadRead)?;
        let session = self.session(access, session_id)?;
        let journal = &session.journal;
        if after.epoch != journal.epoch
            || after.seq > journal.head()
            || after.seq.saturating_add(1) < journal.retained_from
        {
            return Err(Refusal::new(ErrorCode::CursorGap));
        }
        let limit = u32::try_from(limit)
            .unwrap_or(u32::MAX)
            .clamp(1, LIMITS.events_per_page);
        let mut pending = journal.events.iter().filter(|e| e.seq > after.seq);
        let events: Vec<Event> = pending.by_ref().take(limit as usize).cloned().collect();
        let more = pending.next().is_some();
        let next = Cursor {
            epoch: journal.epoch.clone(),
            seq: events.last().map_or(after.seq, |e| e.seq),
        };
        Ok(Page {
            host: self.host(),
            session_id: session.id.clone(),
            after: after.clone(),
            limit,
            more,
            events,
            next,
        })
    }

    pub fn request(
        &self,
        access: &Access,
        request_id: &str,
        now_ms: i64,
    ) -> Result<RequestView, Refusal> {
        access.require(Capability::DiffRead)?;
        let request = self
            .requests
            .iter()
            .find(|r| r.id == request_id)
            .ok_or(Refusal::new(ErrorCode::NotFound))?;
        let session = self.session(access, &request.session)?;
        Ok(RequestView {
            host_id: self.id.clone(),
            project_id: session.project.clone(),
            session_id: session.id.clone(),
            turn: request.turn,
            request_id: request.id.clone(),
            revision: request.revision,
            effect: request.effect.clone(),
            summary: request.summary.clone(),
            sensitive: request.sensitive,
            deny_only: request.deny_only,
            state: request.state(now_ms),
            expires_at_ms: request.expires_at_ms,
            diff: bound_diff(&request.diff),
            resolution: request.resolution.clone(),
        })
    }

    /// Cible d'une alerte : de quoi relire la demande, sans son contenu ni aucune action.
    pub fn alert_target(&self, access: &Access, request_id: &str) -> Result<AlertRef, Refusal> {
        access.require(Capability::SessionsRead)?;
        let request = self
            .requests
            .iter()
            .find(|r| r.id == request_id)
            .ok_or(Refusal::new(ErrorCode::NotFound))?;
        let session = self.session(access, &request.session)?;
        Ok(AlertRef {
            host_id: self.id.clone(),
            session_id: session.id.clone(),
            request_id: request.id.clone(),
        })
    }

    /// Ajoute un événement en fin de journal avec le `seq` suivant.
    pub fn append(&mut self, session_id: &str, mut event: Event) {
        if let Some(session) = self.sessions.iter_mut().find(|s| s.id == session_id) {
            event.seq = session.journal.head() + 1;
            session.journal.events.push(event);
        }
    }
}

// ---------- règles du client ----------

/// Le fil suivi par un client : un seul hôte, une seule session, un curseur.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Timeline {
    host_id: String,
    session_id: String,
    cursor: Option<Cursor>,
    events: Vec<Event>,
    active: Vec<ActiveRequest>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Applied {
    /// L'instantané a remplacé l'état local.
    Replaced,
    Applied {
        added: usize,
        duplicates: usize,
    },
    /// Trou, autre époque ou aucun état : relire un instantané. L'état local est inchangé.
    NeedSnapshot,
    /// Réponse d'un autre hôte ou d'une autre session (réponse tardive) : ignorée.
    OtherSource,
}

impl Timeline {
    pub fn new(host_id: &str, session_id: &str) -> Self {
        Self {
            host_id: host_id.into(),
            session_id: session_id.into(),
            cursor: None,
            events: Vec::new(),
            active: Vec::new(),
        }
    }

    pub fn cursor(&self) -> Option<&Cursor> {
        self.cursor.as_ref()
    }

    pub fn events(&self) -> &[Event] {
        &self.events
    }

    pub fn active(&self) -> &[ActiveRequest] {
        &self.active
    }

    fn ours(&self, host: &HostRef, session_id: &str) -> bool {
        host.id == self.host_id && session_id == self.session_id
    }

    pub fn apply_snapshot(&mut self, snapshot: &Snapshot) -> Applied {
        if !self.ours(&snapshot.host, &snapshot.session_id) {
            return Applied::OtherSource;
        }
        let cursor = &snapshot.cursor;
        let mut active_ids = BTreeSet::new();
        if cursor.epoch.is_empty()
            || self
                .cursor
                .as_ref()
                .is_some_and(|c| c.epoch == cursor.epoch && cursor.seq < c.seq)
            || snapshot.events.len() > LIMITS.snapshot_events as usize
            || snapshot.events.last().is_some_and(|e| e.seq != cursor.seq)
            || snapshot
                .events
                .windows(2)
                .any(|p| p[0].seq.checked_add(1) != Some(p[1].seq))
            || snapshot.active_requests.iter().any(|r| {
                r.request_id.is_empty()
                    || r.revision == 0
                    || !active_ids.insert(r.request_id.as_str())
            })
        {
            return Applied::NeedSnapshot;
        }
        self.cursor = Some(snapshot.cursor.clone());
        self.events = snapshot.events.clone();
        self.active = snapshot.active_requests.clone();
        Applied::Replaced
    }

    /// Déduplique par `seq`, refuse tout trou avant de modifier quoi que ce soit.
    pub fn apply_page(&mut self, page: &Page) -> Applied {
        if !self.ours(&page.host, &page.session_id) {
            return Applied::OtherSource;
        }
        let Some(cursor) = &self.cursor else {
            return Applied::NeedSnapshot;
        };
        if page.after.epoch != cursor.epoch
            || page.next.epoch != cursor.epoch
            || page.after.seq > cursor.seq
        {
            return Applied::NeedSnapshot;
        }
        if !(1..=LIMITS.events_per_page).contains(&page.limit)
            || page.events.len() > page.limit as usize
            || page.next.seq != page.events.last().map_or(page.after.seq, |e| e.seq)
            || page.events.is_empty() && page.more
        {
            return Applied::NeedSnapshot;
        }
        let epoch = cursor.epoch.clone();
        let mut head = cursor.seq;
        let mut fresh = Vec::new();
        let mut duplicates = 0;
        let mut expected = page.after.seq;
        for event in &page.events {
            if expected.checked_add(1) != Some(event.seq)
                || matches!(event.kind.as_str(), "request.opened" | "request.revised")
                    && (event.revision.unwrap_or(0) == 0
                        || event.turn.is_none()
                        || event.request_id.as_deref().is_none_or(str::is_empty))
            {
                return Applied::NeedSnapshot;
            }
            expected = event.seq;
            if event.seq <= head {
                if self
                    .events
                    .iter()
                    .find(|e| e.seq == event.seq)
                    .is_some_and(|known| known != event)
                {
                    return Applied::NeedSnapshot;
                }
                duplicates += 1;
            } else if event.seq == head + 1 {
                head = event.seq;
                fresh.push(event.clone());
            } else {
                return Applied::NeedSnapshot;
            }
        }
        for event in &fresh {
            self.fold(event);
        }
        let added = fresh.len();
        self.events.extend(fresh);
        self.cursor = Some(Cursor { epoch, seq: head });
        Applied::Applied { added, duplicates }
    }

    fn fold(&mut self, event: &Event) {
        let Some(id) = &event.request_id else { return };
        let position = self.active.iter().position(|a| &a.request_id == id);
        match (event.kind.as_str(), position) {
            ("request.opened" | "request.revised", Some(i)) => {
                self.active[i].revision = event.revision.unwrap_or(self.active[i].revision);
            }
            ("request.opened" | "request.revised", None) => self.active.push(ActiveRequest {
                request_id: id.clone(),
                revision: event.revision.unwrap_or(1),
                turn: event.turn.unwrap_or(0),
            }),
            ("request.resolved" | "request.expired" | "request.cancelled", Some(i)) => {
                self.active.remove(i);
            }
            _ => {}
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Link {
    Online,
    Offline,
}

/// État dégradé explicite rendu avant tout appel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Degraded {
    Incompatible,
    CapabilityMissing(Capability),
    Refused(ErrorCode),
    /// Aucune commande différée : rien ne part ni n'est mis en file.
    Offline,
    /// Une décision attend son reçu.
    Uncertain,
}

/// Ce que le client peut tenter, d'après `mobile_hello`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gate {
    hello: Option<Hello>,
    access: Result<BTreeSet<Capability>, Degraded>,
}

impl Gate {
    pub fn from_hello(reply: &Value) -> Self {
        let hello = decode::<Hello>(reply);
        let access = match &hello {
            Ok(h) if !h.host.id.is_empty() && !h.device.is_empty() && !h.account.is_empty() => {
                Ok(h.capabilities
                    .iter()
                    .filter(|c| h.offered.contains(c))
                    .copied()
                    .collect())
            }
            Ok(_) => Err(Degraded::Incompatible),
            Err(r) if r.code == ErrorCode::ContractIncompatible || r.code == ErrorCode::Unknown => {
                Err(Degraded::Incompatible)
            }
            Err(r) => Err(Degraded::Refused(r.code)),
        };
        Self {
            access,
            hello: hello.ok(),
        }
    }

    pub fn capabilities(&self) -> BTreeSet<Capability> {
        self.access.clone().unwrap_or_default()
    }

    pub fn check(&self, method: Method, link: Link) -> Result<(), Degraded> {
        if link == Link::Offline {
            return Err(Degraded::Offline);
        }
        let capabilities = self.access.as_ref().map_err(Clone::clone)?;
        match method.needs() {
            Some(needed) if !capabilities.contains(&needed) => {
                Err(Degraded::CapabilityMissing(needed))
            }
            _ => Ok(()),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Slot {
    #[default]
    Idle,
    Sent(DecideCall),
    /// Réponse perdue ou illisible : lire le reçu avant toute autre décision.
    Uncertain(DecideCall),
    Settled(Receipt),
    Refused(Refusal),
}

/// Une décision ponctuelle à la fois, jamais renvoyée à l'aveugle.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DecisionSlot {
    slot: Slot,
    // La clé de reçu est locale à un appareil. Deux hôtes homonymes peuvent réutiliser
    // le même identifiant de session, de demande et de révision.
    target: Option<(String, String, String)>,
}

impl DecisionSlot {
    pub fn slot(&self) -> &Slot {
        &self.slot
    }

    /// Autorise l'envoi, ou rend l'état dégradé sans rien mettre en file.
    pub fn prepare(
        &mut self,
        gate: &Gate,
        link: Link,
        session: &str,
        now_ms: i64,
        call: DecideCall,
    ) -> Result<DecideCall, Degraded> {
        if matches!(self.slot, Slot::Sent(_) | Slot::Uncertain(_)) {
            return Err(Degraded::Uncertain);
        }
        gate.check(Method::Decide, link)?;
        let grant = gate.hello.as_ref().ok_or(Degraded::Incompatible)?;
        if now_ms >= grant.expires_at_ms {
            return Err(Degraded::Refused(ErrorCode::GrantExpired));
        }
        if session.trim().is_empty()
            || call.request_id.trim().is_empty()
            || call.key.trim().is_empty()
            || call.revision == 0
        {
            return Err(Degraded::Refused(ErrorCode::InvalidParams));
        }
        self.target = Some((
            grant.host.id.clone(),
            grant.device.clone(),
            session.to_owned(),
        ));
        self.slot = Slot::Sent(call.clone());
        Ok(call)
    }

    /// Réponse de `mobile_decide` ; `None` si elle est perdue.
    pub fn answered(&mut self, reply: Option<&Value>) {
        let Slot::Sent(call) = &self.slot else { return };
        let call = call.clone();
        self.slot = match reply.map(decode::<ReceiptReply>) {
            Some(Ok(r)) if self.matches(&call, &r.receipt) => Slot::Settled(r.receipt),
            Some(Err(r))
                if r.code != ErrorCode::Unknown && r.code != ErrorCode::ContractIncompatible =>
            {
                Slot::Refused(r)
            }
            _ => Slot::Uncertain(call),
        };
    }

    /// La clé dont le reçu doit être lu.
    pub fn receipt_key(&self) -> Option<&str> {
        match &self.slot {
            Slot::Uncertain(call) => Some(&call.key),
            _ => None,
        }
    }

    /// Réponse de `mobile_receipt` ; `None` si elle n'a pas pu être lue.
    pub fn reconcile(&mut self, reply: Option<&Value>) {
        let Slot::Uncertain(call) = &self.slot else {
            return;
        };
        let call = call.clone();
        self.slot = match reply.map(decode::<ReceiptReply>) {
            Some(Ok(r)) if self.matches(&call, &r.receipt) => Slot::Settled(r.receipt),
            // Non admise : relire la demande avant un nouvel essai.
            Some(Err(r)) if r.code == ErrorCode::ReceiptUnknown => Slot::Idle,
            Some(Err(r)) if r.code.ends_access() || r.code == ErrorCode::CapabilityMissing => {
                Slot::Refused(r)
            }
            _ => Slot::Uncertain(call),
        };
    }

    fn matches(&self, call: &DecideCall, receipt: &Receipt) -> bool {
        self.target.as_ref().is_some_and(|(host, device, session)| {
            *host == receipt.host_id && *device == receipt.device && *session == receipt.session_id
        }) && receipt.scope == call.scope
            && receipt.outcome == Outcome::Applied
            && receipt.key == call.key
            && receipt.request_id == call.request_id
            && receipt.revision == call.revision
            && receipt.decision == call.decision
    }
}

#[cfg(all(test, feature = "host"))]
mod double;
#[cfg(all(test, feature = "host"))]
mod tests;
