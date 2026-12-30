//! US44 · Rattachement Agents distant, contrat `inser.attach/1` (`contracts/partage.md#us44`).
//!
//! Un **hôte** (la machine qui possède le profil, ses dossiers et ses processus) accorde à un
//! **appareil** (un autre poste ou le client Web dédié) un accès borné à ses sessions Agents. Ce
//! module contient le domaine des deux côtés, sans aucune E/S :
//!
//! - [`Authority`] : ce que l'hôte décide. Consentement local lié à l'appareil, au compte, au
//!   type de client, à l'hôte, au profil, à la génération du propriétaire, aux projets, aux
//!   opérations et à une durée. Chaque appel est relu contre la version, l'association, la
//!   génération, l'échéance, la version d'autorisation et l'opération avant d'être servi.
//! - [`client::Desk`] : ce que l'appareil garde. Un cache par hôte, un curseur par journal, la
//!   relecture de l'autorisation avant chaque mutation, aucune file d'ordres, un seul effet
//!   incertain à rapprocher par reçu, la purge à la révocation.
//! - [`web`] : le rendu HTML sans script du client Web dédié, sur le même contrat.
//!
//! **Un seul transport est servi** : `link`, entre deux copies d'Inser du même utilisateur, fermé par
//! défaut. D'un ordinateur à l'autre, il passe par l'accès SSH que l'utilisateur a déjà. Sans lui,
//! aucun ([`availability`]) : [`Unavailable`] refuse tout avec une explication. Ni le Kernel ni Bash n'annoncent de
//! rattachement distant, le lien de service local d'US39 (`service::Attachment`) ne confère aucun
//! droit hors du profil, et un dossier SSH de l'éditeur (`crate::remote`) aucun droit Agents. Le
//! double en mémoire ([`double`]) n'existe qu'en test ou sous la feature `automation`.
//!
//! Les vues (sessions, instantané, page, demande, bornes) sont celles du contrat mobile
//! `inser.mobile/1`, réutilisées sans le modifier. Les capacités mobiles portent ici le même nom
//! ([`Operation::mobile`]). L'association d'un appareil par invitation à usage unique, le reçu
//! du changement de droits et la dernière synchronisation vivent dans [`pairing`] (DEV-INS-74).

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::mobile::{self, Capability, ErrorCode, RequestState, Resolution, ResolvedBy, SessionSource};
pub use super::mobile::{
    Cursor, Decision, Event, Handling, HostRef, Limits, Page, RequestView, SessionView, Sessions, Snapshot, Timeline,
    LIMITS,
};
use crate::i18n::tr;

pub mod alert;
#[cfg(feature = "host")]
mod bench;
pub mod client;
#[cfg(any(all(test, feature = "host"), feature = "automation"))]
pub mod double;
/// Le transport local authentifié entre deux processus de cette machine.
#[cfg(any(target_os = "macos", target_os = "linux", target_os = "ios"))]
pub mod link;
pub mod live;
pub mod pairing;
pub mod saved;
#[cfg(all(test, feature = "host"))]
mod tests;
#[cfg(feature = "host")]
pub mod web;

#[cfg(feature = "host")]
pub use bench::{recipe_requested, Bench, RECIPE_ENV, RECIPE_VALUE};

const MAX_RECEIPTS: usize = 1024;
/// Clés dites inconnues, gardées au plus par appareil.
const MAX_SPENT_KEYS: usize = 128;
/// Une demande retardée arrive en quelques secondes. Passé ce délai, sa clé peut céder sa place.
const SPENT_MS: i64 = 60 * 60_000;
const MAX_MESSAGE_BYTES: usize = 65536;
const MAX_ID_BYTES: usize = 256;
/// La seule version servie et acceptée. Indépendante de `inser.mobile/<n>` et du protocole du daemon.
pub const CONTRACT: &str = "inser.attach/1";
/// Durée maximale d'une autorisation : 30 jours. Au-delà, le propriétaire consent à nouveau.
pub const GRANT_MAX_MS: i64 = 30 * 24 * 3_600_000;

/// Ce qu'un hôte peut offrir et ce qu'un consentement peut accorder. Les quatre premières
/// portent le nom de la capacité `inser.mobile/1` équivalente.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Operation {
    #[serde(rename = "sessions.read")]
    SessionsRead,
    #[serde(rename = "thread.read")]
    ThreadRead,
    #[serde(rename = "diff.read")]
    DiffRead,
    #[serde(rename = "decision.once")]
    DecisionOnce,
    #[serde(rename = "turn.send")]
    TurnSend,
    #[serde(rename = "session.create")]
    SessionCreate,
}

impl Operation {
    pub const ALL: [Operation; 6] = [
        Self::SessionsRead,
        Self::ThreadRead,
        Self::DiffRead,
        Self::DecisionOnce,
        Self::TurnSend,
        Self::SessionCreate,
    ];

    /// La capacité mobile v1 de même nom, s'il y en a une.
    pub fn mobile(self) -> Option<Capability> {
        match self {
            Self::SessionsRead => Some(Capability::SessionsRead),
            Self::ThreadRead => Some(Capability::ThreadRead),
            Self::DiffRead => Some(Capability::DiffRead),
            Self::DecisionOnce => Some(Capability::DecisionOnce),
            Self::TurnSend | Self::SessionCreate => None,
        }
    }

    /// Les trois mutations : une décision, un message, un nouveau fil.
    pub fn writes(self) -> bool {
        matches!(self, Self::DecisionOnce | Self::TurnSend | Self::SessionCreate)
    }

    /// Ce qu'il faut aussi accorder : on ne décide, n'écrit ni ne crée sans avoir pu relire.
    pub fn requires(self) -> &'static [Operation] {
        match self {
            Self::SessionsRead => &[],
            Self::ThreadRead => &[Self::SessionsRead],
            Self::DiffRead => &[Self::SessionsRead, Self::ThreadRead],
            Self::DecisionOnce => &[Self::SessionsRead, Self::ThreadRead, Self::DiffRead],
            Self::TurnSend | Self::SessionCreate => &[Self::SessionsRead, Self::ThreadRead],
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::SessionsRead => tr("List sessions", "Lister les sessions"),
            Self::ThreadRead => tr("Read threads", "Lire les fils"),
            Self::DiffRead => tr("Read requests and diffs", "Lire les demandes et les diffs"),
            Self::DecisionOnce => tr("Answer a request once", "Répondre une fois à une demande"),
            Self::TurnSend => tr("Send messages", "Envoyer des messages"),
            Self::SessionCreate => tr("Start threads", "Créer des fils"),
        }
    }
}

/// Le type de client associé. Une autorisation desktop ne sert ni au Web ni au mobile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ClientKind {
    Desktop,
    Web,
    Mobile,
}

impl ClientKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Desktop => tr("Computer", "Poste"),
            Self::Web => tr("Web client", "Client Web"),
            Self::Mobile => tr("Phone or tablet", "Téléphone ou tablette"),
        }
    }
}

/// Le consentement donné **sur l'hôte** par son propriétaire. Tout y est explicite : rien n'est
/// déduit d'une connexion SSH, d'un dossier ouvert ni du lien de service local.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Consent {
    pub device: String,
    pub account: String,
    pub client: ClientKind,
    pub host_id: String,
    pub profile: String,
    pub owner_generation: u64,
    pub projects: BTreeSet<String>,
    pub operations: BTreeSet<Operation>,
    pub duration_ms: i64,
}

/// L'autorisation en vigueur pour un appareil. `grant_version` croît à chaque consentement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Grant {
    pub host_id: String,
    pub device: String,
    pub account: String,
    pub client: ClientKind,
    pub profile: String,
    pub owner_generation: u64,
    pub grant_version: u32,
    pub projects: BTreeSet<String>,
    pub operations: BTreeSet<Operation>,
    pub granted_at_ms: i64,
    pub expires_at_ms: i64,
    pub revoked: bool,
}

impl Grant {
    /// Le périmètre `inser.mobile/1` équivalent : projets accordés, capacités offertes et
    /// accordées, sans extension de droits. **Vue descriptive seulement** : une copie ne sert
    /// jamais une requête. L'hôte relit l'autorisation en vigueur à chaque appel
    /// ([`Authority::answer`]) ; l'association mobile passe par [`pairing`] (DEV-INS-74).
    pub fn mobile_access(&self, offered: &BTreeSet<Operation>) -> mobile::Access {
        mobile::Access {
            projects: self.projects.clone(),
            capabilities: self
                .operations
                .iter()
                .filter(|o| offered.contains(o))
                .filter_map(|o| o.mobile())
                .collect(),
        }
    }
}

/// L'état d'un appareil vu par le propriétaire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DeviceState {
    Active,
    Expired,
    Revoked,
    /// Accordé par une génération de propriétaire précédente : sans effet.
    Stale,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceView {
    pub device: String,
    pub account: String,
    pub client: ClientKind,
    pub grant_version: u32,
    pub projects: Vec<String>,
    pub operations: Vec<Operation>,
    pub expires_at_ms: i64,
    pub state: DeviceState,
}

/// La machine visée par un appel. Aucune valeur par défaut : une cible vide n'atteint rien.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Target {
    pub host_id: String,
    /// 0 seulement pour le premier `hello`, avant de connaître la génération.
    pub owner_generation: u64,
    pub grant_version: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "method", content = "params", rename_all = "snake_case")]
pub enum Command {
    Hello,
    Sessions,
    Snapshot {
        session: String,
    },
    Events {
        session: String,
        after: Cursor,
        limit: u64,
    },
    Request {
        request: String,
    },
    /// Réponse ponctuelle à une demande, liée à la révision relue.
    Decide {
        session: String,
        request: String,
        revision: u32,
        decision: Decision,
        key: String,
    },
    /// Un message sur le tour attendu. Un autre tour courant est refusé : relire d'abord.
    Send {
        session: String,
        turn: u32,
        text: String,
        key: String,
    },
    Create {
        project: String,
        title: String,
        text: String,
        key: String,
    },
    /// Le reçu d'une mutation dont la réponse a été perdue.
    Receipt {
        key: String,
    },
}

impl Command {
    pub(crate) fn fingerprint(&self) -> Result<String, Code> {
        serde_json::to_vec(self)
            .map(|bytes| crate::catalog::sha256_of_bytes(&bytes))
            .map_err(|_| Code::InvalidParams)
    }

    pub(crate) fn bounded(&self) -> bool {
        let message = |s: &str| !blank(s) && s.len() <= MAX_MESSAGE_BYTES;
        match self {
            Self::Hello | Self::Sessions => true,
            Self::Snapshot { session } | Self::Events { session, .. } => valid_id(session),
            Self::Request { request } => valid_id(request),
            Self::Receipt { key } => valid_key(key),
            Self::Decide {
                session,
                request,
                key,
                revision,
                ..
            } => valid_id(session) && valid_id(request) && valid_key(key) && *revision > 0,
            Self::Create {
                project,
                title,
                text,
                key,
            } => valid_id(project) && valid_id(title) && message(text) && valid_key(key),
            Self::Send { session, key, text, .. } => valid_id(session) && message(text) && valid_key(key),
        }
    }

    pub fn needs(&self) -> Option<Operation> {
        match self {
            Self::Hello => None,
            Self::Sessions | Self::Receipt { .. } => Some(Operation::SessionsRead),
            Self::Snapshot { .. } | Self::Events { .. } => Some(Operation::ThreadRead),
            Self::Request { .. } => Some(Operation::DiffRead),
            Self::Decide { .. } => Some(Operation::DecisionOnce),
            Self::Send { .. } => Some(Operation::TurnSend),
            Self::Create { .. } => Some(Operation::SessionCreate),
        }
    }

    pub(crate) fn key(&self) -> Option<&str> {
        match self {
            Self::Decide { key, .. } | Self::Send { key, .. } | Self::Create { key, .. } => Some(key),
            _ => None,
        }
    }
}

/// Un appel. L'appareil, le compte et le type de client viennent de l'authentification du
/// transport, jamais d'un champ saisi.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Call {
    pub contract: String,
    pub device: String,
    pub account: String,
    pub client: ClientKind,
    pub target: Target,
    pub command: Command,
}

/// Réponse de `hello` : ce que l'appareil peut faire sur cet hôte, maintenant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Welcome {
    pub contract: String,
    pub host: HostRef,
    pub profile: String,
    pub owner_generation: u64,
    pub grant_version: u32,
    pub device: String,
    pub account: String,
    pub client: ClientKind,
    pub projects: Vec<String>,
    pub offered: Vec<Operation>,
    /// Offert ∩ accordé.
    pub operations: Vec<Operation>,
    pub expires_at_ms: i64,
    pub limits: Limits,
    /// L'heure de l'hôte : elle seule juge ses échéances. Absente d'un hôte plus ancien.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub now_ms: Option<i64>,
}

impl Welcome {
    pub fn allows(&self, operation: Operation) -> bool {
        self.operations.contains(&operation)
    }
}

/// Le reçu d'une mutation admise. La même clé avec les mêmes paramètres rend le même reçu.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Receipt {
    pub profile: String,
    pub grant_version: u32,
    pub account: String,
    pub client: ClientKind,
    pub project_id: String,
    pub revision: Option<u32>,
    // L'empreinte permet de relier le reçu aux paramètres sans conserver le message.
    pub command_sha256: String,
    pub key: String,
    pub host_id: String,
    pub owner_generation: u64,
    pub device: String,
    pub operation: Operation,
    pub session_id: String,
    /// Le tour courant après la mutation.
    pub turn: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<Decision>,
    pub at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum Reply {
    Welcome(Welcome),
    Sessions(Sessions),
    Snapshot(Snapshot),
    Page(Page),
    Request(RequestView),
    Receipt(Receipt),
}

/// Codes stables. Un code inconnu (version future) se lit `Unknown` : résultat incertain.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Code {
    ContractIncompatible,
    /// L'appel désigne une autre machine que celle qui le reçoit.
    WrongHost,
    NotPaired,
    Revoked,
    GrantExpired,
    /// Les droits ont changé depuis la dernière relecture : relire `hello`.
    GrantChanged,
    /// Le propriétaire a changé : l'ancienne autorisation est sans effet.
    GenerationChanged,
    OperationMissing,
    ConsentInvalid,
    NotFound,
    /// Le tour attendu n'est plus le tour courant.
    TurnChanged,
    /// Un tour est en cours : aucun message ne part ni n'attend à la place de l'utilisateur.
    AgentBusy,
    /// Le harness de l'hôte a refusé ce message. La raison, qui peut citer l'hôte, y reste.
    HostRefused,
    RequestExpired,
    RequestResolved,
    RevisionChanged,
    DiffIncomplete,
    /// L'accord engage plus que cette demande : il se donne sur l'hôte. Un refus reste possible.
    DecideOnHost,
    CursorGap,
    KeyConflict,
    ReceiptUnknown,
    ReceiptLimit,
    MoreEvents,
    InvalidParams,
    /// Côté client : l'hôte ne répond pas.
    HostOffline,
    /// Côté client : aucun transport de rattachement dans cette version.
    TransportUnavailable,
    #[serde(other)]
    Unknown,
}

impl Code {
    pub const KNOWN: [Code; 26] = [
        Self::ContractIncompatible,
        Self::WrongHost,
        Self::NotPaired,
        Self::Revoked,
        Self::GrantExpired,
        Self::GrantChanged,
        Self::GenerationChanged,
        Self::OperationMissing,
        Self::ConsentInvalid,
        Self::NotFound,
        Self::TurnChanged,
        Self::AgentBusy,
        Self::HostRefused,
        Self::RequestExpired,
        Self::RequestResolved,
        Self::RevisionChanged,
        Self::DiffIncomplete,
        Self::DecideOnHost,
        Self::CursorGap,
        Self::KeyConflict,
        Self::ReceiptUnknown,
        Self::ReceiptLimit,
        Self::MoreEvents,
        Self::InvalidParams,
        Self::HostOffline,
        Self::TransportUnavailable,
    ];

    pub fn handling(self) -> Handling {
        match self {
            Self::ContractIncompatible
            | Self::WrongHost
            | Self::OperationMissing
            | Self::ConsentInvalid
            | Self::ReceiptLimit
            | Self::InvalidParams
            | Self::HostOffline
            | Self::TransportUnavailable => Handling::Degrade,
            Self::NotPaired | Self::GrantExpired => Handling::Pair,
            Self::Revoked | Self::GenerationChanged => Handling::Purge,
            Self::GrantChanged
            | Self::NotFound
            | Self::TurnChanged
            | Self::AgentBusy
            | Self::HostRefused
            | Self::RequestExpired
            | Self::RequestResolved
            | Self::RevisionChanged
            | Self::DiffIncomplete
            | Self::DecideOnHost
            | Self::KeyConflict
            | Self::MoreEvents
            | Self::ReceiptUnknown => Handling::Reread,
            Self::CursorGap => Handling::Snapshot,
            Self::Unknown => Handling::Receipt,
        }
    }

    /// Le même code qu'en `inser.mobile/1` ; `capability_missing` devient `operation_missing`.
    pub fn from_mobile(code: ErrorCode) -> Self {
        match code {
            ErrorCode::ContractIncompatible => Self::ContractIncompatible,
            ErrorCode::CapabilityMissing => Self::OperationMissing,
            ErrorCode::NotPaired => Self::NotPaired,
            ErrorCode::Revoked => Self::Revoked,
            ErrorCode::GrantExpired => Self::GrantExpired,
            ErrorCode::NotFound => Self::NotFound,
            ErrorCode::RequestExpired => Self::RequestExpired,
            ErrorCode::RequestResolved => Self::RequestResolved,
            ErrorCode::RevisionChanged => Self::RevisionChanged,
            ErrorCode::DiffIncomplete => Self::DiffIncomplete,
            ErrorCode::CursorGap => Self::CursorGap,
            ErrorCode::KeyConflict => Self::KeyConflict,
            ErrorCode::ReceiptUnknown => Self::ReceiptUnknown,
            ErrorCode::InvalidParams => Self::InvalidParams,
            ErrorCode::Unknown => Self::Unknown,
        }
    }

    /// Le lien de service local (US39), joignable ou non, ne sert jamais de rattachement distant.
    pub fn from_local_link(_reachable: bool) -> Self {
        Self::TransportUnavailable
    }

    pub fn explain(self) -> &'static str {
        match self {
            Self::ContractIncompatible => tr(
                "This host speaks another version of remote attachment. Nothing was sent.",
                "Cet hôte parle une autre version du rattachement distant. Rien n'a été envoyé.",
            ),
            Self::WrongHost => tr(
                "The answer came from another machine. It was ignored and nothing was sent elsewhere.",
                "La réponse venait d'une autre machine. Elle est ignorée et rien n'est parti ailleurs.",
            ),
            Self::NotPaired => tr(
                "This device is not paired with this host for this account. Pair it from the host.",
                "Cet appareil n'est pas associé à cet hôte pour ce compte. Associe-le depuis l'hôte.",
            ),
            Self::Revoked => tr(
                "Access was revoked by the host owner. Local copies of its data were cleared.",
                "L'accès a été retiré par le propriétaire de l'hôte. Les copies locales de ses données sont effacées.",
            ),
            Self::GrantExpired => tr(
                "Access expired. Ask the host owner to pair this device again.",
                "L'accès a expiré. Demande au propriétaire de l'hôte d'associer de nouveau cet appareil.",
            ),
            Self::GrantChanged => tr(
                "The rights of this device changed. Read the host again before acting.",
                "Les droits de cet appareil ont changé. Relis l'hôte avant d'agir.",
            ),
            Self::GenerationChanged => tr(
                "The host has a new owner. The previous access no longer applies and was cleared.",
                "L'hôte a changé de propriétaire. L'ancien accès ne vaut plus et a été effacé.",
            ),
            Self::OperationMissing => tr(
                "This device is not allowed to do that on this host.",
                "Cet appareil n'a pas le droit de faire cela sur cet hôte.",
            ),
            Self::ConsentInvalid => tr(
                "The pairing does not match this host, its profile, projects or operations.",
                "L'association ne correspond pas à cet hôte, son profil, ses projets ou ses opérations.",
            ),
            Self::NotFound => tr(
                "Not found on this host, or outside this device's projects.",
                "Introuvable sur cet hôte, ou hors des projets de cet appareil.",
            ),
            Self::TurnChanged => tr(
                "The thread moved on since your last read. Read it again; your text is kept.",
                "Le fil a avancé depuis ta dernière lecture. Relis-le ; ton texte est conservé.",
            ),
            Self::AgentBusy => tr(
                "The agent is still working. Nothing was sent; send your message once it is done.",
                "L'agent travaille encore. Rien n'est parti ; envoie ton message quand il aura fini.",
            ),
            Self::HostRefused => tr(
                "The host could not do this. Nothing was sent; the reason is shown on the host.",
                "L'hôte n'a pas pu le faire. Rien n'est parti ; la raison est affichée sur l'hôte.",
            ),
            Self::RequestExpired => tr("This request expired.", "Cette demande a expiré."),
            Self::RequestResolved => tr(
                "This request was already answered, on the host or another device.",
                "Cette demande a déjà reçu une réponse, sur l'hôte ou un autre appareil.",
            ),
            Self::RevisionChanged => tr(
                "This request changed. Read it again before answering.",
                "Cette demande a changé. Relis-la avant de répondre.",
            ),
            Self::DiffIncomplete => tr(
                "The diff is incomplete for a sensitive request. Answer it on the host.",
                "Le diff est incomplet pour une demande sensible. Réponds sur l'hôte.",
            ),
            Self::DecideOnHost => tr(
                "Approve this request on the host: it commits a folder, a project or a secret of that computer. Nothing was sent. You can still deny it here.",
                "Décide cette demande sur le poste : l'accord engage un dossier, un projet ou un secret de cet ordinateur. Rien n'est parti. Tu peux encore la refuser d'ici.",
            ),
            Self::CursorGap => tr(
                "Part of the log is missing. The thread is read again from a snapshot.",
                "Une partie du journal manque. Le fil est relu depuis un instantané.",
            ),
            Self::KeyConflict => tr(
                "This action key was already used for something else.",
                "Cette clé d'action a déjà servi à autre chose.",
            ),
            Self::ReceiptLimit => tr(
                "This host cannot keep another receipt. Nothing was sent. Check outstanding actions on the host.",
                "L’hôte ne peut plus conserver de reçu. Rien n’est parti. Vérifie les actions en attente sur l’hôte.",
            ),
            Self::MoreEvents => tr(
                "Sync incomplete. Read the next events before continuing.",
                "Synchronisation incomplète. Lis la suite du journal avant de continuer.",
            ),
            Self::ReceiptUnknown => tr(
                "The host did not take the last action. Read the thread before trying again.",
                "L'hôte n'a pas pris en compte la dernière action. Relis le fil avant de réessayer.",
            ),
            Self::InvalidParams => tr("Missing or invalid value.", "Valeur absente ou invalide."),
            Self::HostOffline => tr(
                "The host is not answering. Nothing was sent; your text stays here.",
                "L'hôte ne répond pas. Rien n'est parti ; ton texte reste ici.",
            ),
            Self::TransportUnavailable => tr(
                "This build has no remote attachment transport. Nothing was sent.",
                "Cette version n'a pas de transport de rattachement distant. Rien n'a été envoyé.",
            ),
            Self::Unknown => tr(
                "The outcome is unknown. Read the receipt before doing anything else.",
                "Le résultat est inconnu. Lis le reçu avant toute autre action.",
            ),
        }
    }
}

/// Corps d'erreur : un code et ce qu'il faut pour relire sans deviner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refusal {
    pub code: Code,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation: Option<Operation>,
    /// Le tour ou la révision courante, selon le code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supported: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution: Option<Resolution>,
}

impl Refusal {
    pub fn new(code: Code) -> Self {
        Self {
            code,
            operation: None,
            current: None,
            supported: None,
            resolution: None,
        }
    }

    fn incompatible() -> Self {
        Self {
            supported: Some(vec![CONTRACT.into()]),
            ..Self::new(Code::ContractIncompatible)
        }
    }

    fn missing(operation: Operation) -> Self {
        Self {
            operation: Some(operation),
            ..Self::new(Code::OperationMissing)
        }
    }

    fn from_mobile(refusal: mobile::Refusal) -> Self {
        Self {
            code: Code::from_mobile(refusal.code),
            operation: None,
            current: refusal.revision,
            supported: None,
            resolution: refusal.resolution,
        }
    }
}

/// Échec du transport, distinct d'un refus de l'hôte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// Rien n'a été remis : la connexion n'a pas abouti ou la cible est inconnue.
    Unreachable,
    /// Remis, réponse perdue : l'effet est incertain.
    Lost,
    /// Aucun transport de rattachement dans cette version.
    NoTransport,
}

/// Ce qui porte un appel jusqu'à l'hôte désigné, et seulement lui.
pub trait Transport {
    fn call(&mut self, call: &Call) -> Result<Result<Reply, Refusal>, Failure>;

    /// Une mutation va partir vers `host_id`. Un transport durable garde l'effet incertain
    /// **avant** la remise : un arrêt entre l'envoi et la réponse ne l'oublie pas. Un échec ici
    /// certifie que rien n'est parti.
    fn before_write(&mut self, _host_id: &str, _pending: &client::Pending) -> Result<(), Failure> {
        Ok(())
    }
}

/// L'absence de transport : tout est refusé.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Unavailable;

impl Transport for Unavailable {
    fn call(&mut self, _: &Call) -> Result<Result<Reply, Refusal>, Failure> {
        Err(Failure::NoTransport)
    }
}

/// Un rattachement **direct** à un autre ordinateur, sans accès SSH, est-il servi ? Jamais dans cette
/// version : la raison est montrée, avec le chemin qui existe quand il y en a un.
pub fn availability() -> Result<(), String> {
    Err(if cfg!(any(target_os = "macos", target_os = "linux")) {
        tr(
            "For another computer, use “Follow another copy of Inser” above, with your SSH access. Without SSH, a direct connection (inser.attach/1) is unavailable. Opening an SSH folder in the editor grants no Agents rights.",
            "Pour un autre ordinateur, utilise « Suivre une autre copie d’Inser » ci-dessus, avec ton accès SSH. Sans SSH, la connexion directe (inser.attach/1) est indisponible. Ouvrir un dossier SSH dans l’éditeur ne confère aucun droit Agents.",
        )
    } else {
        tr(
            "Connecting to Inser on another computer (inser.attach/1) is unavailable. Opening an SSH folder in the editor grants no Agents rights.",
            "La connexion à Inser sur un autre ordinateur (inser.attach/1) est indisponible. Ouvrir un dossier SSH dans l’éditeur ne confère aucun droit Agents.",
        )
    }
    .into())
}

/// Clé de cache, de brouillon ou de tâche d'une session distante : toujours qualifiée par l'hôte.
/// La longueur de l'identifiant d'hôte rend la clé non ambiguë quel que soit son contenu.
pub fn remote_key(host_id: &str, session_id: &str) -> String {
    format!("remote:{}:{host_id}:{session_id}", host_id.len())
}

fn valid_id(s: &str) -> bool {
    !blank(s) && s.len() <= MAX_ID_BYTES && !s.chars().any(char::is_control)
}
fn valid_key(s: &str) -> bool {
    !blank(s) && s.len() <= 2 * MAX_ID_BYTES && !s.chars().any(char::is_control)
}
fn blank(s: &str) -> bool {
    s.trim().is_empty()
}

// ---------- côté hôte ----------

/// L'autorité d'un hôte : ses données, son propriétaire, les appareils autorisés et les reçus.
pub struct Authority {
    source: mobile::HostSource,
    profile: String,
    owner_generation: u64,
    offered: BTreeSet<Operation>,
    /// L'horloge de l'hôte : seule elle juge les échéances.
    pub now_ms: i64,
    grants: BTreeMap<String, Grant>,
    next_grant: u32,
    /// Reçus par (appareil, clé), avec la commande admise pour reconnaître un renvoi identique.
    receipts: BTreeMap<(String, String), Receipt>,
    /// Clés que l'hôte a dites inconnues à leur appareil, et quand : elles n'agissent plus jamais.
    spent: BTreeMap<(String, String), i64>,
    /// Par appareil, la date de la dernière action dont le reçu a dû être oublié ([`Self::make_room`]).
    forgot: BTreeMap<String, i64>,
    admitted: u32,
    /// Invitations, reçus de changement de droits et dernière synchronisation (MOB-02).
    pairing: pairing::Ledger,
}

impl Authority {
    pub fn new(
        source: mobile::HostSource,
        profile: &str,
        owner_generation: u64,
        offered: impl IntoIterator<Item = Operation>,
        now_ms: i64,
    ) -> Self {
        Self {
            source,
            profile: profile.into(),
            owner_generation,
            offered: offered.into_iter().collect(),
            now_ms,
            grants: BTreeMap::new(),
            next_grant: 0,
            receipts: BTreeMap::new(),
            spent: BTreeMap::new(),
            forgot: BTreeMap::new(),
            admitted: 0,
            pairing: pairing::Ledger::default(),
        }
    }

    pub fn id(&self) -> &str {
        &self.source.id
    }

    pub fn label(&self) -> &str {
        &self.source.label
    }

    pub fn profile(&self) -> &str {
        &self.profile
    }

    pub fn owner_generation(&self) -> u64 {
        self.owner_generation
    }

    pub fn offered(&self) -> &BTreeSet<Operation> {
        &self.offered
    }

    pub fn source(&self) -> &mobile::HostSource {
        &self.source
    }

    pub fn session(&self, id: &str) -> Option<&SessionSource> {
        self.source.sessions.iter().find(|s| s.id == id)
    }

    /// Mutations admises depuis des appareils (messages, fils, décisions).
    pub fn admitted(&self) -> u32 {
        self.admitted
    }

    /// Projets, opérations et durée qu'un consentement peut accorder à ce type de client sur cet
    /// hôte. Partagé par le consentement direct et l'invitation (`pairing`).
    fn admissible(
        &self,
        client: ClientKind,
        projects: &BTreeSet<String>,
        operations: &BTreeSet<Operation>,
        duration_ms: i64,
    ) -> Result<(), Refusal> {
        let known = |p: &String| valid_id(p) && self.source.projects.iter().any(|s| &s.id == p);
        if projects.is_empty() || !projects.iter().all(known) {
            return Err(Refusal::new(Code::ConsentInvalid));
        }
        if duration_ms <= 0 || duration_ms > GRANT_MAX_MS {
            return Err(Refusal::new(Code::ConsentInvalid));
        }
        if operations.is_empty() {
            return Err(Refusal::new(Code::ConsentInvalid));
        }
        for &op in operations {
            let incomplete = op.requires().iter().any(|r| !operations.contains(r));
            // Un téléphone poursuit un fil ; il n'en crée pas.
            let beyond = client == ClientKind::Mobile && op == Operation::SessionCreate;
            if !self.offered.contains(&op) || incomplete || beyond {
                return Err(Refusal {
                    operation: Some(op),
                    ..Refusal::new(Code::ConsentInvalid)
                });
            }
        }
        Ok(())
    }

    /// Consentement du propriétaire, donné sur l'hôte. Remplace l'autorisation de l'appareil et
    /// invalide les ordres préparés sous l'ancienne version.
    pub fn consent(&mut self, consent: Consent) -> Result<Grant, Refusal> {
        if !valid_id(&consent.device)
            || !valid_id(&consent.account)
            || !valid_id(&consent.host_id)
            || !valid_id(&consent.profile)
        {
            return Err(Refusal::new(Code::InvalidParams));
        }
        if consent.host_id != self.source.id {
            return Err(Refusal::new(Code::WrongHost));
        }
        if consent.profile != self.profile {
            return Err(Refusal::new(Code::ConsentInvalid));
        }
        if consent.owner_generation == 0 || consent.owner_generation != self.owner_generation {
            return Err(Refusal::new(Code::GenerationChanged));
        }
        self.admissible(
            consent.client,
            &consent.projects,
            &consent.operations,
            consent.duration_ms,
        )?;
        let expires = self
            .now_ms
            .checked_add(consent.duration_ms)
            .ok_or(Refusal::new(Code::ConsentInvalid))?;
        self.next_grant = self
            .next_grant
            .checked_add(1)
            .ok_or(Refusal::new(Code::ConsentInvalid))?;
        let grant = Grant {
            host_id: consent.host_id,
            device: consent.device.clone(),
            account: consent.account,
            client: consent.client,
            profile: consent.profile,
            owner_generation: consent.owner_generation,
            grant_version: self.next_grant,
            projects: consent.projects,
            operations: consent.operations,
            granted_at_ms: self.now_ms,
            expires_at_ms: expires,
            revoked: false,
        };
        // Renouvellement explicite : les anciens appels porteront une version périmée. Les reçus
        // restent : l'appareil qui a perdu une réponse doit encore apprendre ce qu'elle disait. Un
        // autre compte ou un autre client n'hérite de rien.
        let same = |old: &Grant| old.account == grant.account && old.client == grant.client;
        if !self.grants.get(&consent.device).is_some_and(same) {
            self.receipts.retain(|(device, _), _| device != &consent.device);
            self.spent.retain(|(device, _), _| device != &consent.device);
            self.forgot.remove(&consent.device);
        }
        self.grants.insert(consent.device, grant.clone());
        // Reçu du changement de droits, à relire par le propriétaire (MOB-02).
        self.pairing
            .changed(&grant, pairing::ChangeKind::Granted, self.now_ms);
        Ok(grant)
    }

    /// Retire l'accès d'un appareil. Ses appels suivants reçoivent `revoked`, sans autre donnée.
    /// Le travail de l'hôte continue. Ses reçus restent chez l'hôte, pour le cas où il revient.
    pub fn revoke(&mut self, device: &str) -> bool {
        match self.grants.get_mut(device) {
            Some(grant) if !grant.revoked => {
                grant.revoked = true;
                let withdrawn = grant.clone();
                self.pairing
                    .changed(&withdrawn, pairing::ChangeKind::Revoked, self.now_ms);
                self.pairing.unname(Some(device));
                true
            }
            _ => false,
        }
    }

    /// Nouveau propriétaire : toutes les autorisations antérieures deviennent sans effet.
    pub fn change_owner(&mut self) {
        self.receipts.clear();
        self.spent.clear();
        self.forgot.clear();
        self.pairing.unname(None);
        if let Some(next) = self.owner_generation.checked_add(1) {
            self.owner_generation = next;
        } else {
            // Le marqueur zéro interdit toute réutilisation d'une génération.
            self.grants.clear();
            self.owner_generation = 0;
            self.next_grant = u32::MAX;
        }
    }

    pub fn devices(&self) -> Vec<DeviceView> {
        self.grants
            .values()
            .map(|g| DeviceView {
                device: g.device.clone(),
                account: g.account.clone(),
                client: g.client,
                grant_version: g.grant_version,
                projects: g.projects.iter().cloned().collect(),
                operations: g.operations.iter().copied().collect(),
                expires_at_ms: g.expires_at_ms,
                state: if g.revoked {
                    DeviceState::Revoked
                } else if g.owner_generation != self.owner_generation {
                    DeviceState::Stale
                } else if self.now_ms >= g.expires_at_ms {
                    DeviceState::Expired
                } else {
                    DeviceState::Active
                },
            })
            .collect()
    }

    /// Le propriétaire répond sur l'hôte. Un appareil qui revient voit la demande disparaître.
    pub fn resolve_here(&mut self, request_id: &str, decision: Decision) -> bool {
        let now = self.now_ms;
        let Some(request) = self.source.requests.iter_mut().find(|r| r.id == request_id) else {
            return false;
        };
        if request.state(now) != RequestState::Open {
            return false;
        }
        request.resolution = Some(Resolution {
            decision,
            revision: request.revision,
            at_ms: now,
            by: ResolvedBy::Host,
        });
        let event = mobile::Event::request("request.resolved", request.turn, &request.id, Some(request.revision));
        let session = request.session.clone();
        self.source.append(&session, event);
        true
    }

    /// Contrôle un appel sans exécuter sa commande. L'ordre : version, hôte, association,
    /// révocation, génération, échéance, version d'autorisation, opération, bornes.
    pub fn check(&mut self, call: &Call) -> Result<Grant, Refusal> {
        if call.contract != CONTRACT {
            return Err(Refusal::incompatible());
        }
        if call.target.host_id != self.source.id {
            return Err(Refusal::new(Code::WrongHost));
        }
        let grant = self
            .grants
            .get(&call.device)
            .filter(|g| g.account == call.account && g.client == call.client)
            .ok_or(Refusal::new(Code::NotPaired))?
            .clone();
        if grant.revoked {
            // Le retrait est remis à l'appareil : son reçu est pris en compte.
            self.pairing.told_revoked(&grant, self.now_ms);
            return Err(Refusal::new(Code::Revoked));
        }
        let hello = call.command == Command::Hello;
        let first = hello && call.target.owner_generation == 0;
        if grant.owner_generation != self.owner_generation
            || (!first && call.target.owner_generation != self.owner_generation)
        {
            return Err(Refusal::new(Code::GenerationChanged));
        }
        if self.now_ms < grant.granted_at_ms || self.now_ms >= grant.expires_at_ms {
            return Err(Refusal::new(Code::GrantExpired));
        }
        if !hello && call.target.grant_version != grant.grant_version {
            return Err(Refusal {
                current: Some(grant.grant_version),
                ..Refusal::new(Code::GrantChanged)
            });
        }
        // L'appareil a relu cette version : dernière synchronisation et reçu de droits appliqué.
        self.pairing.seen(&grant, self.now_ms);
        if let Some(op) = call.command.needs() {
            if !self.granted(&grant, op) {
                return Err(Refusal::missing(op));
            }
        }
        if !call.command.bounded() {
            return Err(Refusal::new(Code::InvalidParams));
        }
        Ok(grant)
    }

    /// Sert un appel, une fois contrôlé ([`Self::check`]).
    pub fn answer(&mut self, call: &Call) -> Result<Reply, Refusal> {
        let grant = self.check(call)?;
        let fingerprint = if let Some(key) = call.command.key() {
            let hash = call.command.fingerprint().map_err(Refusal::new)?;
            if let Some(receipt) = self.receipts.get(&(call.device.clone(), key.to_owned())) {
                return if receipt.command_sha256 == hash && self.visible(&grant, receipt) {
                    Ok(Reply::Receipt(receipt.clone()))
                } else {
                    Err(Refusal::new(Code::KeyConflict))
                };
            }
            // Déjà dite inconnue : l'appareil a pu décider autre chose depuis. Elle arrive trop tard.
            if self.is_spent(&call.device, key) {
                return Err(Refusal::new(Code::ReceiptUnknown));
            }
            self.make_room();
            if self.receipts.len() >= MAX_RECEIPTS || self.admitted == u32::MAX {
                return Err(Refusal::new(Code::ReceiptLimit));
            }
            hash
        } else {
            String::new()
        };
        let access = self.access(&grant);
        let now = self.now_ms;
        let mobile = Refusal::from_mobile;
        match &call.command {
            Command::Hello => Ok(Reply::Welcome(self.welcome(&grant))),
            Command::Sessions => self.source.sessions(&access, now).map(Reply::Sessions).map_err(mobile),
            Command::Snapshot { session } => self
                .source
                .snapshot(&access, session, now)
                .map(Reply::Snapshot)
                .map_err(mobile),
            Command::Events { session, after, limit } => self
                .source
                .page(&access, session, after, *limit)
                .map(Reply::Page)
                .map_err(mobile),
            Command::Request { request } => self
                .source
                .request(&access, request, now)
                .map(Reply::Request)
                .map_err(mobile),
            Command::Receipt { key } => self.known(&grant, key).map(Reply::Receipt),
            Command::Send {
                session,
                turn,
                text,
                key,
            } => {
                let receipt = self.send(&grant, session, *turn, text, key)?;
                Ok(self.admit(receipt, fingerprint))
            }
            Command::Create {
                project,
                title,
                text,
                key,
            } => {
                let receipt = self.create(&grant, project, title, text, key)?;
                Ok(self.admit(receipt, fingerprint))
            }
            Command::Decide {
                session,
                request,
                revision,
                decision,
                key,
            } => {
                let receipt = self.decide(&grant, session, request, *revision, *decision, key)?;
                Ok(self.admit(receipt, fingerprint))
            }
        }
    }

    fn granted(&self, grant: &Grant, op: Operation) -> bool {
        grant.operations.contains(&op)
            && self.offered.contains(&op)
            && op
                .requires()
                .iter()
                .all(|required| grant.operations.contains(required) && self.offered.contains(required))
    }

    /// Le reçu d'une clé, ou ce qui peut en être dit sans mentir.
    fn known(&mut self, grant: &Grant, key: &str) -> Result<Receipt, Refusal> {
        if let Some(receipt) = self.receipts.get(&(grant.device.clone(), key.to_owned())) {
            // Admise, mais hors des projets accordés aujourd'hui : ni montrée, ni niée.
            return if self.visible(grant, receipt) { Ok(receipt.clone()) } else { Err(Refusal::new(Code::Unknown)) };
        }
        Err(Refusal::new(if self.spend(&grant.device, key) { Code::ReceiptUnknown } else { Code::Unknown }))
    }

    /// Cette clé a été dite inconnue à cet appareil.
    pub(crate) fn is_spent(&self, device: &str, key: &str) -> bool {
        self.spent.contains_key(&(device.to_owned(), key.to_owned()))
    }

    /// Interdit cette clé pour la suite. `false` : trop de clés récentes pour cet appareil, ou un reçu
    /// oublié dont elle pourrait être la clé. Rien ne peut lui être promis sur celle-ci.
    fn spend(&mut self, device: &str, key: &str) -> bool {
        if self.is_spent(device, key) {
            return true;
        }
        // Le doute dure autant que la plus longue association : au-delà, aucun appareil n'attend encore.
        if self.forgot.get(device).is_some_and(|at| self.now_ms < at.saturating_add(GRANT_MAX_MS)) {
            return false;
        }
        let own = || self.spent.iter().filter(|((d, _), _)| d == device);
        if own().count() >= MAX_SPENT_KEYS {
            let oldest = own().min_by_key(|(_, at)| **at).map(|(id, at)| (id.clone(), *at));
            match oldest {
                Some((id, at)) if self.now_ms.saturating_sub(at) >= SPENT_MS => self.spent.remove(&id),
                _ => return false,
            };
        }
        self.spent.insert((device.to_owned(), key.to_owned()), self.now_ms);
        true
    }

    /// Cette interdiction n'a pas pu être écrite : elle n'a pas été annoncée.
    pub(crate) fn unspend(&mut self, device: &str, key: &str) {
        self.spent.remove(&(device.to_owned(), key.to_owned()));
    }

    /// Registre plein : oublie le plus ancien reçu d'une autorisation retirée, échue ou remplacée. Un
    /// reçu de l'autorisation en vigueur n'est jamais évincé. L'oubli est noté : l'hôte ne dira pas « rien
    /// n'a été pris » d'une action qu'il a faite.
    fn make_room(&mut self) {
        if self.receipts.len() < MAX_RECEIPTS {
            return;
        }
        let past = |r: &Receipt| {
            let grant = self.grants.get(&r.device);
            grant.is_none_or(|g| g.revoked || g.grant_version != r.grant_version || self.now_ms >= g.expires_at_ms)
        };
        let oldest = self.receipts.iter().filter(|(_, r)| past(r)).min_by_key(|(_, r)| r.at_ms).map(|(id, _)| id.clone());
        if let Some(old) = oldest.and_then(|id| self.receipts.remove(&id)) {
            let at = self.forgot.entry(old.device).or_insert(old.at_ms);
            *at = old.at_ms.max(*at);
        }
    }

    /// Un appareil relit ce que ses propres actions sont devenues, même si ses droits ont changé
    /// depuis, tant que leur projet lui est encore accordé.
    fn visible(&self, grant: &Grant, r: &Receipt) -> bool {
        grant.owner_generation == r.owner_generation
            && grant.host_id == r.host_id
            && grant.profile == r.profile
            && grant.account == r.account
            && grant.client == r.client
            && grant.device == r.device
            && grant.projects.contains(&r.project_id)
    }

    fn access(&self, grant: &Grant) -> mobile::Access {
        mobile::Access {
            projects: grant.projects.clone(),
            capabilities: grant
                .operations
                .iter()
                .filter(|o| self.granted(grant, **o))
                .filter_map(|o| o.mobile())
                .collect(),
        }
    }

    fn welcome(&self, grant: &Grant) -> Welcome {
        Welcome {
            contract: CONTRACT.into(),
            host: self.source.host(),
            profile: self.profile.clone(),
            owner_generation: self.owner_generation,
            grant_version: grant.grant_version,
            device: grant.device.clone(),
            account: grant.account.clone(),
            client: grant.client,
            projects: grant.projects.iter().cloned().collect(),
            offered: self.offered.iter().copied().collect(),
            operations: grant
                .operations
                .iter()
                .filter(|o| self.granted(grant, **o))
                .copied()
                .collect(),
            expires_at_ms: grant.expires_at_ms,
            limits: LIMITS,
            now_ms: Some(self.now_ms),
        }
    }

    fn admit(&mut self, mut receipt: Receipt, fingerprint: String) -> Reply {
        self.admitted += 1;
        receipt.command_sha256 = fingerprint;
        self.receipts
            .insert((receipt.device.clone(), receipt.key.clone()), receipt.clone());
        Reply::Receipt(receipt)
    }

    fn receipt(
        &self,
        grant: &Grant,
        operation: Operation,
        project_id: &str,
        session: &str,
        turn: u32,
        key: &str,
    ) -> Receipt {
        Receipt {
            profile: grant.profile.clone(),
            account: grant.account.clone(),
            grant_version: grant.grant_version,
            client: grant.client,
            project_id: project_id.into(),
            revision: None,
            command_sha256: String::new(),
            key: key.into(),
            host_id: self.source.id.clone(),
            owner_generation: self.owner_generation,
            device: grant.device.clone(),
            operation,
            session_id: session.into(),
            turn,
            request_id: None,
            decision: None,
            at_ms: self.now_ms,
        }
    }

    /// Hors périmètre et inexistant donnent la même réponse.
    fn scoped(&mut self, grant: &Grant, session: &str) -> Result<&mut SessionSource, Refusal> {
        self.source
            .sessions
            .iter_mut()
            .find(|s| s.id == session && grant.projects.contains(&s.project))
            .ok_or(Refusal::new(Code::NotFound))
    }

    fn send(&mut self, grant: &Grant, session: &str, turn: u32, text: &str, key: &str) -> Result<Receipt, Refusal> {
        if blank(text) || blank(session) {
            return Err(Refusal::new(Code::InvalidParams));
        }
        let current = self.scoped(grant, session)?;
        if current.turn != turn {
            return Err(Refusal {
                current: Some(current.turn),
                ..Refusal::new(Code::TurnChanged)
            });
        }
        let project = current.project.clone();
        let next = turn.checked_add(1).ok_or(Refusal::new(Code::InvalidParams))?;
        current.turn = next;
        current.state = "running".into();
        self.source.append(session, turn_started(next));
        self.source.append(session, message(next, text));
        Ok(self.receipt(grant, Operation::TurnSend, &project, session, next, key))
    }

    fn create(&mut self, grant: &Grant, project: &str, title: &str, text: &str, key: &str) -> Result<Receipt, Refusal> {
        if blank(title) || blank(text) {
            return Err(Refusal::new(Code::InvalidParams));
        }
        if !grant.projects.contains(project) || !self.source.projects.iter().any(|p| p.id == project) {
            return Err(Refusal::new(Code::NotFound));
        }
        let mut n = self.source.sessions.len() + 1;
        let id = loop {
            let id = format!("ses-{n}");
            if self.session(&id).is_none() {
                break id;
            }
            n += 1;
        };
        self.source.sessions.push(SessionSource {
            id: id.clone(),
            project: project.into(),
            title: title.into(),
            state: "running".into(),
            turn: 1,
            journal: mobile::JournalSource {
                epoch: format!("ep-{}-{id}", self.source.id),
                retained_from: 1,
                events: Vec::new(),
            },
        });
        self.source.append(&id, turn_started(1));
        self.source.append(&id, message(1, text));
        Ok(self.receipt(grant, Operation::SessionCreate, project, &id, 1, key))
    }

    fn decide(
        &mut self,
        grant: &Grant,
        session: &str,
        request_id: &str,
        revision: u32,
        decision: Decision,
        key: &str,
    ) -> Result<Receipt, Refusal> {
        let now = self.now_ms;
        let current = self.scoped(grant, session)?;
        let turn = current.turn;
        let project = current.project.clone();
        let request = self
            .source
            .requests
            .iter_mut()
            .find(|r| r.id == request_id && r.session == session)
            .ok_or(Refusal::new(Code::NotFound))?;
        match request.state(now) {
            RequestState::Resolved => {
                return Err(Refusal {
                    resolution: request.resolution.clone(),
                    ..Refusal::new(Code::RequestResolved)
                });
            }
            RequestState::Expired => return Err(Refusal::new(Code::RequestExpired)),
            RequestState::Open => {}
        }
        if request.turn != turn {
            return Err(Refusal {
                current: Some(turn),
                ..Refusal::new(Code::TurnChanged)
            });
        }
        if request.revision != revision {
            return Err(Refusal {
                current: Some(request.revision),
                ..Refusal::new(Code::RevisionChanged)
            });
        }
        if request.sensitive && mobile::bound_diff(&request.diff).truncated {
            return Err(Refusal::new(Code::DiffIncomplete));
        }
        if request.deny_only && decision == Decision::Allow {
            return Err(Refusal::new(Code::DecideOnHost));
        }
        request.resolution = Some(Resolution {
            decision,
            revision,
            at_ms: now,
            by: ResolvedBy::Device,
        });
        let event = mobile::Event::request("request.resolved", request.turn, request_id, Some(revision));
        self.source.append(session, event);
        Ok(Receipt {
            request_id: Some(request_id.into()),
            decision: Some(decision),
            revision: Some(revision),
            ..self.receipt(grant, Operation::DecisionOnce, &project, session, turn, key)
        })
    }
}

fn turn_started(turn: u32) -> Event {
    Event {
        seq: 0,
        kind: "turn.started".into(),
        turn: Some(turn),
        request_id: None,
        revision: None,
        text: None,
    }
}

fn message(turn: u32, text: &str) -> Event {
    Event {
        seq: 0,
        kind: "message".into(),
        turn: Some(turn),
        request_id: None,
        revision: None,
        text: Some(text.into()),
    }
}
