//! Données du serveur de lecture : ce qu'Inser publie (réduit), ce que l'utilisatrice accorde,
//! ce que le journal garde. Aucune de ces structures ne porte un titre, un message, une sortie
//! ou une variable d'environnement : ce qui n'est pas publié ne peut pas fuir.

use std::collections::BTreeSet;
use std::path::PathBuf;

/// L'heure du serveur, injectée pour les tests (horloge synthétique).
pub trait Clock: Send + Sync {
    fn now_ms(&self) -> i64;
}

/// L'horloge du système.
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> i64 {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
    }
}

// ---------- ce qu'Inser publie ----------

/// L'état d'une session, réduit à ce qu'un suivi externe peut lire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SessionState {
    Starting,
    Running,
    /// Une approbation ou une question attend l'utilisatrice.
    Waiting,
    Idle,
    Failed,
    Closed,
    Archived,
}

impl SessionState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::Running => "running",
            Self::Waiting => "waiting",
            Self::Idle => "idle",
            Self::Failed => "failed",
            Self::Closed => "closed",
            Self::Archived => "archived",
        }
    }
}

/// Le résumé d'activité admis : des nombres, jamais de texte venu d'une session.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ActivitySummary {
    pub pending_approvals: u32,
    pub pending_questions: u32,
    /// Fichiers modifiés, si Inser les a lus.
    pub changed_files: Option<u32>,
}

/// Un projet connu d'Inser. `key` (son chemin) reste en mémoire et n'est jamais rendu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectRecord {
    pub key: String,
    /// Nom montré au client : réduit au dernier segment à la publication.
    pub label: String,
}

/// Cible locale d'un arrêt. La création distingue deux sessions de même clé,
/// le début distingue deux exécutions. Ces valeurs ne quittent pas Inser.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ObservedTurn {
    pub created_seq: i64,
    pub created_ms: i64,
    pub turn: u32,
    pub started_seq: i64,
    pub generation: u64,
}

/// Une session. `key` (l'identifiant interne) n'est jamais rendue telle quelle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionRecord {
    pub key: String,
    /// Clé du projet ([`ProjectRecord::key`]).
    pub project: String,
    pub state: SessionState,
    pub updated_at_ms: Option<i64>,
    pub activity: ActivitySummary,
    /// US43 · le tour qui travaille, tel que le fil le montre ; `None` : aucun tour en cours.
    /// Rendu seulement à un client qui peut guider ou arrêter dans ce projet.
    pub turn: Option<u32>,
    /// US90 · uniquement si le journal et l'hôte permettent un arrêt ciblé.
    pub stop_target: Option<ObservedTurn>,
    /// US43 · le moteur accepte ici un guidage pendant le tour (`steer_offer` prêt).
    pub steerable: bool,
}

impl SessionRecord {
    pub(super) fn observed_stop(&self) -> Option<ObservedTurn> {
        self.stop_target.filter(|t| {
            matches!(self.state, SessionState::Running | SessionState::Waiting)
                && Some(t.turn) == self.turn && t.turn > 0
                && t.created_seq > 0 && t.created_ms > 0 && t.started_seq > t.created_seq
        })
    }
}

/// Ce qu'Inser publie pour le serveur, en mémoire. `complete` : faux si Inser sait qu'il manque
/// des sessions (harness déconnecté, liste en cours de lecture).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ControlSnapshot {
    pub projects: Vec<ProjectRecord>,
    pub sessions: Vec<SessionRecord>,
    pub complete: bool,
    /// US43 · le profil connecté (jamais rendu) : une demande d'action reste liée au profil de
    /// sa proposition. `None` : aucun profil sûr, aucune action admise.
    pub profile: Option<String>,
}

// ---------- autorisations ----------

/// Ce qu'un client peut lire. Aucune catégorie ne donne de droit d'agir : les outils d'action
/// (US43) relèveront d'une autorisation distincte.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Category {
    /// Les projets admis (identifiant opaque et nom).
    Projects,
    /// Les sessions des projets admis : identifiant opaque, état, dernière mise à jour.
    Sessions,
    /// Le résumé chiffré d'activité d'une session.
    Activity,
}

impl Category {
    pub const ALL: [Category; 3] = [Self::Projects, Self::Sessions, Self::Activity];

    pub fn code(self) -> &'static str {
        match self {
            Self::Projects => "projects",
            Self::Sessions => "sessions",
            Self::Activity => "activity",
        }
    }
}

/// Durée d'une autorisation, toujours bornée par la fermeture d'Inser.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrantDuration {
    UntilClose,
    Minutes(u32),
}

/// Plus longue durée nommée : 24 heures.
pub const MAX_GRANT_MINUTES: u32 = 24 * 60;
/// Longueur maximale d'un nom de client.
pub const NAME_MAX: usize = 64;

/// Une autorisation demandée depuis les réglages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrantRequest {
    pub name: String,
    /// Clés de projet ([`ProjectRecord::key`]).
    pub projects: BTreeSet<String>,
    pub categories: BTreeSet<Category>,
    pub duration: GrantDuration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrantError {
    EmptyName,
    NameTooLong,
    DuplicateName,
    NoProject,
    UnknownProject,
    NoCategory,
    InvalidDuration,
    /// Inser se ferme : plus aucune autorisation.
    Closed,
}

impl GrantError {
    pub fn code(self) -> &'static str {
        match self {
            Self::EmptyName => "empty_name",
            Self::NameTooLong => "name_too_long",
            Self::DuplicateName => "duplicate_name",
            Self::NoProject => "no_project",
            Self::UnknownProject => "unknown_project",
            Self::NoCategory => "no_category",
            Self::InvalidDuration => "invalid_duration",
            Self::Closed => "closed",
        }
    }
}

/// Identité d'un client : elle lie un canal local à une autorisation. Ce n'est pas un secret :
/// elle n'est jamais lue dans un message, seulement fixée à l'ouverture du canal.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ClientId(String);

impl ClientId {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Une identité donnée telle quelle (tests, relecture d'une vue).
    pub fn from_raw(raw: &str) -> Self {
        Self(raw.to_string())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientStatus {
    Active,
    Expired,
}

/// Un client tel que les réglages le montrent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientView {
    pub id: ClientId,
    pub name: String,
    pub projects: Vec<String>,
    pub categories: Vec<Category>,
    pub created_at_ms: i64,
    pub expires_at_ms: Option<i64>,
    pub status: ClientStatus,
    /// Lectures servies (trace minimale des consultations).
    pub reads: u64,
    pub refusals: u64,
    pub last_read_at_ms: Option<i64>,
    /// La voie locale ouverte pour ce client, s'il y en a une.
    pub endpoint: Option<PathBuf>,
    /// US43 · ses droits d'action, un par projet et action ; vide par défaut.
    pub rights: Vec<super::ActionRightView>,
}

// ---------- journal des refus ----------

/// Pourquoi une demande a été refusée. Le client n'en voit qu'un code neutre ; la raison reste
/// locale.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RefusalReason {
    ServerOff,
    UnknownClient,
    Revoked,
    Expired,
    NotInitialized,
    /// Projet ou session hors du périmètre, ou inexistant : indiscernables.
    OutOfScope,
    CategoryNotGranted,
    /// Historique, transcript, sortie : jamais offerts.
    HistoryNotOffered,
    /// Une action demandée à un serveur de lecture.
    MutationRefused,
    UnknownMethod,
    UnknownTool,
    InvalidArguments,
    InvalidCursor,
    Malformed,
    TooLarge,
    /// Trop de connexions simultanées sur la voie locale du client.
    TooManyConnections,
    /// Une connexion à la voie locale venue d'un autre compte du système.
    ForeignPeer,
    /// US43 · une action que ce client n'a pas le droit de proposer pour ce projet.
    ActionNotGranted,
    /// US43 · une clé de demande déjà utilisée avec un autre contenu.
    KeyConflict,
    /// US43 · le plafond de cette action est atteint.
    LimitReached,
    /// US43 · le tour visé n'est plus celui qui travaille (remplacé ou fini).
    TurnChanged,
    /// US43 · Inser ne peut pas garantir la cible maintenant (harness pas prêt, profil inconnu).
    TargetUnavailable,
    /// US43 · le moteur de la session ne garantit pas cette action.
    NotSupported,
    /// US43 · trop de demandes en attente ou de reçus pour ce client.
    TooManyRequests,
}

impl RefusalReason {
    pub const ALL: [RefusalReason; 24] = [
        Self::ServerOff,
        Self::UnknownClient,
        Self::Revoked,
        Self::Expired,
        Self::NotInitialized,
        Self::OutOfScope,
        Self::CategoryNotGranted,
        Self::HistoryNotOffered,
        Self::MutationRefused,
        Self::UnknownMethod,
        Self::UnknownTool,
        Self::InvalidArguments,
        Self::InvalidCursor,
        Self::Malformed,
        Self::TooLarge,
        Self::TooManyConnections,
        Self::ForeignPeer,
        Self::ActionNotGranted,
        Self::KeyConflict,
        Self::LimitReached,
        Self::TurnChanged,
        Self::TargetUnavailable,
        Self::NotSupported,
        Self::TooManyRequests,
    ];

    pub fn code(self) -> &'static str {
        match self {
            Self::ServerOff => "server_off",
            Self::UnknownClient => "unknown_client",
            Self::Revoked => "revoked",
            Self::Expired => "expired",
            Self::NotInitialized => "not_initialized",
            Self::OutOfScope => "out_of_scope",
            Self::CategoryNotGranted => "category_not_granted",
            Self::HistoryNotOffered => "history_not_offered",
            Self::MutationRefused => "mutation_refused",
            Self::UnknownMethod => "unknown_method",
            Self::UnknownTool => "unknown_tool",
            Self::InvalidArguments => "invalid_arguments",
            Self::InvalidCursor => "invalid_cursor",
            Self::Malformed => "malformed",
            Self::TooLarge => "too_large",
            Self::TooManyConnections => "too_many_connections",
            Self::ForeignPeer => "foreign_peer",
            Self::ActionNotGranted => "action_not_granted",
            Self::KeyConflict => "key_conflict",
            Self::LimitReached => "limit_reached",
            Self::TurnChanged => "turn_changed",
            Self::TargetUnavailable => "target_unavailable",
            Self::NotSupported => "not_supported",
            Self::TooManyRequests => "too_many_requests",
        }
    }
}

/// Une ligne du journal local : quand, quel client (son nom local), quel outil connu, pourquoi.
/// Jamais d'argument, de nom d'outil inconnu, d'identifiant demandé ni de curseur.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefusalEntry {
    pub at_ms: i64,
    /// Nom local du client ; vide s'il est inconnu.
    pub client: String,
    pub tool: Option<&'static str>,
    pub reason: RefusalReason,
}
