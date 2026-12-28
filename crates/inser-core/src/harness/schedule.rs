//! US40 · Règle et occurrence (`contracts/services.md#us40`).
//!
//! Une règle programmée a une identité, des versions immuables (fuseau IANA, calendrier,
//! destination, limites) et un état. Une occurrence est unique par règle et **créneau civil**
//! (`nuit/20261025T0230`), quelle que soit la version ou le nombre de livraisons du réveil.
//!
//! Le registre appartient au **propriétaire du service** (US39), jamais au client : il vit dans le
//! dossier de service du profil (`<profil>.service/schedules/`, privé `0700`, fichiers `0600`) et
//! n'est écrit que par un seul [`Scheduler`] (verrou `schedule.lock`). Une fenêtre lit l'historique
//! par [`read_snapshot`], sans verrou ni écriture.
//!
//! Deux notions distinctes :
//! - la **capacité US39** ([`HostCapability`]) : mode persistant, propriétaire présent, client
//!   écrivain, même profil. Sans elle, rien n'est réservé ni lancé ([`Block`]) ;
//! - la **garantie d'admission** ([`Admission::Guaranteed`]) : l'hôte admet une exécution par clé
//!   idempotente et sait dire après coup si une clé a été admise ([`Host::lookup`]). Le Kernel la
//!   fournit avec le suivi du premier message et l'arrêt du seul tour observé ([`UpstreamHost`]).
//!   Le double strict ([`double`]) sert aux tests et à `automation`.
//!
//! Choix proposés (`research.md`) : une heure absente au printemps est omise et consignée ; une
//! heure double à l'automne ne part qu'à sa première occurrence ; les créneaux manqués hors service
//! ou chevauchant une exécution active sont sautés, sans rattrapage ; trois échecs consécutifs (ou
//! moins, si une borne plus stricte s'applique) suspendent la règle jusqu'à une réactivation
//! explicite. Une édition crée une version et ne lève jamais une pause. Les règles de l'ancien écran
//! sont migrées suspendues, jamais actives.
//!
//! Aucune planification du système, agent de lancement, hook ni appel aux anciennes méthodes
//! `harness_schedules*`.
use crate::i18n::tr;
use crate::tr_format;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

mod calendar;
#[cfg(any(test, feature = "automation"))]
pub mod double;
mod engine;
mod follow;
mod store;
#[cfg(test)]
mod tests;
mod upstream;
mod zone;

pub use calendar::{Planned, SlotKind, simulate};
pub use engine::{Scheduler, Tick};
pub use follow::{FOLLOW_EVERY_MS, Follow};
pub use store::{Registry, read_snapshot};
pub(crate) use upstream::supports_scheduled_turns;
pub use upstream::{KernelCalls, START_ADMISSION_PROTOCOL, UpstreamHost, announces_start_admission, copy_refusal};
pub use zone::{Resolution, Zone, seasonal_rules};

use super::service;

/// Motif écrit par le Kernel pour un arrêt demandé à la durée limite d’une règle.
pub const SCHEDULED_TIME_LIMIT_ERROR: &str = "turn stopped before its end: scheduled time limit reached";

/// Seuil d'échecs consécutifs par défaut avant suspension.
pub const DEFAULT_FAILURE_THRESHOLD: u32 = 3;
/// Taille maximale d'une consigne (comme une nouvelle session).
pub const PROMPT_MAX: usize = 16 * 1024;
/// Heures au plus par règle.
pub const TIMES_MAX: usize = 24;
/// Délai après un créneau pendant lequel il peut encore partir ; au-delà, il est « manqué ».
pub const GRACE_MS: i64 = 120_000;
/// Déclencheur explicite du double visuel (avec `--features automation` et le harness simulé).
pub const MOCK_ENV: &str = "INSER_MOCK_SCHEDULE";
pub const MOCK_VALUE: &str = "us40";

/// Le double visuel US40 est-il demandé ? Compilé (`automation`), harness simulé et déclencheur.
pub fn demo_requested() -> bool {
    cfg!(feature = "automation")
        && std::env::var("INSER_HARNESS").as_deref() == Ok("mock")
        && std::env::var(MOCK_ENV).as_deref() == Ok(MOCK_VALUE)
}

/// Jour de la semaine d'un calendrier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Weekday {
    Mon,
    Tue,
    Wed,
    Thu,
    Fri,
    Sat,
    Sun,
}

/// Heures murales `HH:MM` et jours ; sans jour : tous les jours.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Calendar {
    pub times: Vec<String>,
    #[serde(default)]
    pub days: Vec<Weekday>,
}

/// Droits limités d'une exécution programmée : jamais Yolo, et chaque demande d'accord attend
/// une décision humaine. Ce sont les modes `plan` et `auto` du Kernel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RunMode {
    /// Lecture et proposition, sans modification.
    Plan,
    /// Modifie sans demander, dans une copie du dépôt ; le reste est soumis aux accords habituels.
    Auto,
}

/// Où et quoi lancer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Destination {
    pub project: String,
    pub prompt: String,
    pub engine: String,
    #[serde(default)]
    pub model: Option<String>,
    pub mode: RunMode,
}

/// Les bornes d'une règle. Le service peut imposer plus strict ([`ServiceLimits`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Limits {
    pub max_runs_per_day: u32,
    #[serde(default)]
    pub max_runs_total: Option<u32>,
    /// Coût cumulé connu, en millionièmes de dollar.
    #[serde(default)]
    pub max_cost_micros: Option<u64>,
    pub failure_threshold: u32,
    /// Durée maximale de travail d'une exécution. Le Kernel n'en connaît pas : le propriétaire du
    /// service la mesure et arrête le tour ([`Follow`]).
    pub max_minutes: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Self { max_runs_per_day: 4, max_runs_total: None, max_cost_micros: None, failure_threshold: DEFAULT_FAILURE_THRESHOLD, max_minutes: 60 }
    }
}

/// Les bornes du service, appliquées par-dessus celles de chaque règle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceLimits {
    pub failure_threshold: u32,
    pub max_runs_per_day: u32,
    pub max_minutes: u32,
    pub max_rules: usize,
    pub max_active_rules: usize,
    /// Créneaux manqués consignés un par un après un arrêt ; au-delà, un résumé.
    pub missed_records: usize,
}

impl Default for ServiceLimits {
    fn default() -> Self {
        Self { failure_threshold: DEFAULT_FAILURE_THRESHOLD, max_runs_per_day: 48, max_minutes: 240, max_rules: 100, max_active_rules: 20, missed_records: 48 }
    }
}

impl ServiceLimits {
    /// Les bornes effectives d'une règle : la plus stricte de chaque paire.
    pub fn apply(&self, limits: &Limits) -> Limits {
        Limits {
            max_runs_per_day: limits.max_runs_per_day.min(self.max_runs_per_day),
            failure_threshold: limits.failure_threshold.min(self.failure_threshold),
            max_minutes: limits.max_minutes.min(self.max_minutes),
            ..*limits
        }
    }
}

/// Une version de règle, telle qu'on la saisit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Spec {
    pub name: String,
    /// Nom IANA, parmi [`Zone::supported`].
    pub zone: String,
    pub calendar: Calendar,
    pub destination: Destination,
    pub limits: Limits,
}

/// D'où vient une version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum Origin {
    Created,
    Edited,
    /// Reprise volontaire d'une planification de l'ancien écran.
    Migrated { legacy_id: String },
}

/// Une version immuable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Version {
    pub revision: u32,
    pub created_ms: i64,
    pub origin: Origin,
    pub spec: Spec,
}

/// Pourquoi une règle est suspendue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum PauseReason {
    Manual,
    Failures { count: u32 },
    RunCap,
    CostCap,
    /// Une admission n'a pas pu être prouvée : à vérifier.
    Uncertain,
    /// Migrée de l'ancien écran : jamais active sans décision.
    Migrated,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "state")]
pub enum RuleState {
    /// Jamais activée.
    Draft,
    /// Active depuis `since_ms`, avec la version `revision` ; aucun créneau antérieur ne part.
    Active { since_ms: i64, revision: u32 },
    Paused { reason: PauseReason, since_ms: i64 },
    /// Terminal : plus aucun créneau, historique gardé.
    Archived { at_ms: i64 },
}

/// Une règle et ses compteurs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rule {
    pub id: String,
    pub versions: Vec<Version>,
    pub state: RuleState,
    #[serde(default)]
    pub consecutive_failures: u32,
    #[serde(default)]
    pub runs_total: u32,
    #[serde(default)]
    pub cost_micros: u64,
    /// L'occurrence admise qui travaille encore.
    #[serde(default)]
    pub running: Option<String>,
    /// La date civile des exécutions comptées par jour.
    #[serde(default)]
    pub day: Option<String>,
    #[serde(default)]
    pub day_runs: u32,
}

impl Rule {
    pub fn latest(&self) -> Option<&Version> {
        self.versions.last()
    }

    pub fn version(&self, revision: u32) -> Option<&Version> {
        self.versions.iter().find(|v| v.revision == revision)
    }

    pub fn state_reason(&self) -> Option<PauseReason> {
        match self.state {
            RuleState::Paused { reason, .. } => Some(reason),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RunStatus {
    Succeeded,
    Failed,
    Cancelled,
}

/// Ce qui a mis fin à une exécution, quand ce n'est pas le moteur lui-même.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EndReason {
    /// Arrêtée par le service : la durée maximale de la règle était atteinte.
    TimeLimit,
    StoppedByUser,
    /// Le service, le Kernel ou la session s'est arrêté pendant le tour.
    Interrupted,
    /// La session n'a pas pu se préparer : la consigne n'a jamais atteint le moteur.
    NotStarted,
}

/// Pourquoi un créneau n'a pas donné d'exécution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SkipReason {
    /// Heure absente au printemps.
    SpringGap,
    /// Le service ne tournait pas à l'échéance.
    HostDown,
    /// L'exécution précédente travaillait encore.
    Overlap,
    /// Plafond quotidien atteint.
    DailyCap,
    /// Réservé puis interrompu avant l'admission ; l'hôte a prouvé qu'il n'avait rien admis.
    Interrupted,
}

/// Le traitement d'un créneau.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "outcome")]
pub enum Outcome {
    /// Réservé avant l'admission, sans reçu.
    Reserved,
    Admitted { receipt: String, #[serde(default)] pending: Vec<String> },
    Finished {
        receipt: String,
        status: RunStatus,
        #[serde(default)]
        cost_micros: Option<u64>,
        #[serde(default)]
        pending: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<EndReason>,
    },
    /// L'hôte a refusé, sans effet.
    Refused { reason: String },
    /// Effet inconnu : à vérifier, jamais répété.
    Uncertain { reason: String },
    Skipped { reason: SkipReason },
}

/// Une occurrence : un créneau civil d'une règle, une seule fois.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Occurrence {
    pub rule: String,
    /// `règle/AAAAMMJJTHHMM`.
    pub key: String,
    /// « 2026-10-25 02:30 », heure murale du fuseau de la version.
    pub civil: String,
    pub at_ms: i64,
    /// La version appliquée.
    pub revision: u32,
    /// La génération du propriétaire qui a réservé.
    pub generation: u64,
    /// Quand le créneau a été réservé, juste avant l'envoi de sa clé. Absent des réservations
    /// d'une version antérieure.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reserved_ms: Option<i64>,
    /// Heure double : l'instant de la seconde occurrence, jamais lancée.
    #[serde(default)]
    pub fold_second_ms: Option<i64>,
    pub outcome: Outcome,
}

impl Occurrence {
    /// Une réservation sans reçu.
    pub fn reserved(rule: &str, civil_key: &str, civil: &str, at_ms: i64, revision: u32, generation: u64) -> Self {
        Self {
            rule: rule.into(),
            key: format!("{rule}/{civil_key}"),
            civil: civil.into(),
            at_ms,
            revision,
            generation,
            reserved_ms: None,
            fold_second_ms: None,
            outcome: Outcome::Reserved,
        }
    }
}

/// Ce que le journal explique.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "event")]
pub enum Event {
    Created,
    Migrated { legacy_id: String },
    Edited,
    Activated,
    Paused { reason: PauseReason },
    Archived,
    Reserved,
    Admitted,
    Observed { pending: usize },
    Finished { status: RunStatus },
    Refused { reason: String },
    Uncertain { reason: String },
    Skipped { reason: SkipReason },
    /// Le créneau était déjà réservé : aucune seconde admission.
    Duplicate,
    /// Créneaux manqués hors service, résumés au-delà de la borne.
    MissedSummary { count: usize, from_ms: i64, until_ms: i64 },
    /// Relecture d'une réservation sans reçu après une coupure.
    Reconciled { admitted: Option<bool> },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JournalEntry {
    pub at_ms: i64,
    pub rule: String,
    #[serde(default)]
    pub revision: Option<u32>,
    #[serde(default)]
    pub key: Option<String>,
    #[serde(flatten)]
    pub event: Event,
}

/// Le registre tel qu'une fenêtre le lit.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub profile: PathBuf,
    pub rules: Vec<Rule>,
    /// Toutes les occurrences, par instant.
    pub occurrences: Vec<Occurrence>,
    /// Les dernières entrées du journal.
    pub journal: Vec<JournalEntry>,
    /// Les fichiers illisibles, signalés sans être réparés.
    pub unreadable: Vec<String>,
}

// ---------- validation ----------

/// Un identifiant de règle : `a-z`, `0-9`, `-`, une lettre d'abord, 40 au plus.
pub fn valid_id(id: &str) -> bool {
    let mut chars = id.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && id.len() <= 40
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// Ce qui empêche d'enregistrer une version, ou `Ok`.
pub fn validate(spec: &Spec) -> Result<(), String> {
    let name = spec.name.trim();
    if name.is_empty() || name.chars().count() > 80 {
        return Err(tr("Give the rule a name of 80 characters at most.", "Donne à la règle un nom de 80 caractères au plus.").into());
    }
    Zone::parse(&spec.zone)?;
    let times = &spec.calendar.times;
    if times.is_empty() || times.len() > TIMES_MAX {
        return Err(tr_format!("Enter between 1 and {TIMES_MAX} times.", "Saisis entre 1 et {TIMES_MAX} heures."));
    }
    if let Some(bad) = times.iter().find(|t| calendar::parse_time(t).is_none()) {
        return Err(tr_format!("{bad} is not a 24-hour HH:MM time.", "{bad} n'est pas une heure HH:MM sur 24 heures."));
    }
    let d = &spec.destination;
    if !Path::new(&d.project).is_absolute() {
        return Err(tr("The project must be an absolute folder path.", "Le projet doit être un chemin de dossier absolu.").into());
    }
    if d.prompt.trim().is_empty() || d.prompt.len() > PROMPT_MAX {
        return Err(tr("The prompt must be between 1 byte and 16 KiB.", "La consigne doit faire entre 1 octet et 16 Kio.").into());
    }
    if d.engine.trim().is_empty() {
        return Err(tr("Choose an engine.", "Choisis un moteur.").into());
    }
    let l = &spec.limits;
    if !(1..=48).contains(&l.max_runs_per_day) {
        return Err(tr("Runs per day must be between 1 and 48.", "Les exécutions par jour doivent être entre 1 et 48.").into());
    }
    if !(1..=10).contains(&l.failure_threshold) {
        return Err(tr("The failure threshold must be between 1 and 10.", "Le seuil d'échecs doit être entre 1 et 10.").into());
    }
    if !(1..=480).contains(&l.max_minutes) {
        return Err(tr("The run duration must be between 1 and 480 minutes.", "La durée d'une exécution doit être entre 1 et 480 minutes.").into());
    }
    if l.max_runs_total == Some(0) || l.max_cost_micros == Some(0) {
        return Err(tr("A cap must be greater than zero.", "Un plafond doit être supérieur à zéro.").into());
    }
    Ok(())
}

// ---------- hôte ----------

/// L'heure, injectable.
pub trait Clock {
    fn now_ms(&self) -> i64;
}

/// L'horloge du poste.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> i64 {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
    }
}

/// La garantie d'admission d'un hôte, distincte de sa capacité à rester actif.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Admission {
    Unavailable(String),
    /// Admission par clé idempotente, relisible après coupure.
    Guaranteed,
}

/// Ce que l'hôte offre au moteur pour ce profil.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostCapability {
    pub profile: PathBuf,
    pub mode: service::Mode,
    /// La génération du propriétaire présent.
    pub generation: Option<u64>,
    /// Le moteur est l'écrivain du profil.
    pub writer: bool,
    pub admission: Admission,
}

/// Une demande d'admission, identifiée par sa clé de créneau.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdmissionRequest {
    pub key: String,
    pub rule: String,
    pub revision: u32,
    pub civil: String,
    /// L'échéance : la clé n'a pas pu être envoyée avant elle.
    pub at_ms: i64,
    pub destination: Destination,
    pub max_minutes: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdmitError {
    /// Refus certain, sans effet.
    Refused(String),
    /// Effet inconnu : ne jamais répéter sans relecture.
    Uncertain(String),
}

/// Ce que l'hôte sait d'une clé, après coup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lookup {
    Admitted(String),
    Absent,
    Unknown,
}

/// L'hôte qui admet les exécutions. Aucune méthode ne répond à une demande d'accord : les
/// décisions humaines restent en attente.
pub trait Host {
    fn capability(&self) -> HostCapability;
    fn admit(&mut self, request: &AdmissionRequest) -> Result<String, AdmitError>;
    /// `since_ms` : l'instant avant lequel la clé n'a pas pu être envoyée. Un hôte qui oublie les
    /// clés anciennes ne prouve une absence que depuis une certaine date.
    fn lookup(&mut self, key: &str, since_ms: i64) -> Lookup;
}

impl<T: Host + ?Sized> Host for &mut T {
    fn capability(&self) -> HostCapability {
        (**self).capability()
    }
    fn admit(&mut self, request: &AdmissionRequest) -> Result<String, AdmitError> {
        (**self).admit(request)
    }
    fn lookup(&mut self, key: &str, since_ms: i64) -> Lookup {
        (**self).lookup(key, since_ms)
    }
}

/// Pourquoi le moteur ne réserve ni ne lance rien.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    /// Profil lié à la fenêtre : rien ne part quand elle se ferme.
    BoundProfile,
    NoOwner,
    NotWriter,
    OtherProfile,
    NoGuarantee(String),
}

impl Block {
    pub fn message(&self) -> String {
        match self {
            Block::BoundProfile => tr(
                "This profile is bound to the window. Scheduled rules only run with the background service (Settings › Application).",
                "Ce profil est lié à la fenêtre. Les règles programmées ne partent qu'avec le service en arrière-plan (Réglages › Application).",
            )
            .into(),
            Block::NoOwner => tr(
                "The background service is not running. Missed slots will be skipped, not caught up.",
                "Le service en arrière-plan ne tourne pas. Les créneaux manqués seront sautés, sans rattrapage.",
            )
            .into(),
            Block::NotWriter => tr(
                "Another client writes to this profile. Scheduled rules are read-only here.",
                "Un autre client écrit dans ce profil. Les règles programmées sont en lecture seule ici.",
            )
            .into(),
            Block::OtherProfile => tr(
                "This service belongs to another profile. Nothing was reserved.",
                "Ce service appartient à un autre profil. Rien n'a été réservé.",
            )
            .into(),
            Block::NoGuarantee(reason) => reason.clone(),
        }
    }
}

/// La raison donnée tant que le service ne garantit pas le départ et le suivi du seul tour prévu.
pub fn no_upstream_guarantee() -> String {
    tr(
        "The service has no idempotent admission with a verifiable first turn and targeted stop. You can draft and simulate rules. Nothing will start.",
        "Le service ne garantit pas à la fois un départ unique et l’arrêt du seul tour programmé. Tu peux rédiger et simuler des règles. Rien ne part.",
    )
    .into()
}

/// Un geste sur une règle, tel qu'une fenêtre le demande au moteur.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "action")]
pub enum Action {
    Create { id: String, spec: Spec },
    Migrate { id: String, spec: Spec, legacy_id: String },
    Edit { id: String, expected_revision: u32, spec: Spec },
    Activate { id: String, seen_revision: u32 },
    Pause { id: String },
    Archive { id: String },
}

impl Action {
    pub fn apply(self, console: &mut dyn Console) -> Result<Rule, String> {
        match self {
            Action::Create { id, spec } => console.create(&id, spec),
            Action::Migrate { id, spec, legacy_id } => console.migrate(&id, spec, &legacy_id),
            Action::Edit { id, expected_revision, spec } => console.edit(&id, expected_revision, spec),
            Action::Activate { id, seen_revision } => console.activate(&id, seen_revision),
            Action::Pause { id } => console.pause(&id),
            Action::Archive { id } => console.archive(&id),
        }
    }
}

/// Occurrences rendues par règle dans une [`RegistryView`], les plus récentes.
const VIEW_OCCURRENCES: usize = 60;

/// Le registre du propriétaire, tel qu'il le rend à une fenêtre rattachée.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegistryView {
    pub now_ms: i64,
    pub capability: HostCapability,
    pub limits: ServiceLimits,
    /// Sans le journal explicatif, et avec les occurrences récentes seulement.
    pub registry: Snapshot,
    /// Les erreurs du dernier réveil et du dernier suivi.
    #[serde(default)]
    pub errors: Vec<String>,
}

impl RegistryView {
    pub fn of(console: &dyn Console, errors: Vec<String>) -> Self {
        let mut registry = console.snapshot();
        registry.journal.clear();
        let mut kept: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
        let mut recent: Vec<Occurrence> = std::mem::take(&mut registry.occurrences)
            .into_iter()
            .rev()
            .filter(|o| {
                let count = kept.entry(o.rule.clone()).or_default();
                *count += 1;
                *count <= VIEW_OCCURRENCES
            })
            .collect();
        recent.reverse();
        registry.occurrences = recent;
        Self { now_ms: console.now_ms(), capability: console.capability(), limits: console.limits(), registry, errors }
    }
}

/// Ce qu'une page pilote : le moteur du propriétaire ou, pour la recette visuelle, le double.
pub trait Console {
    fn snapshot(&self) -> Snapshot;
    fn capability(&self) -> HostCapability;
    fn now_ms(&self) -> i64;
    fn limits(&self) -> ServiceLimits;
    fn create(&mut self, id: &str, spec: Spec) -> Result<Rule, String>;
    fn migrate(&mut self, id: &str, spec: Spec, legacy_id: &str) -> Result<Rule, String>;
    fn edit(&mut self, id: &str, expected_revision: u32, spec: Spec) -> Result<Rule, String>;
    fn activate(&mut self, id: &str, seen_revision: u32) -> Result<Rule, String>;
    fn pause(&mut self, id: &str) -> Result<Rule, String>;
    fn archive(&mut self, id: &str) -> Result<Rule, String>;
    fn tick(&mut self) -> Tick;
    /// Double seulement : avance l'horloge contrôlée en réveillant le moteur au fil de l'eau.
    fn advance(&mut self, _ms: i64) -> Option<Tick> {
        None
    }
}

impl<H: Host, C: Clock> Console for Scheduler<H, C> {
    fn snapshot(&self) -> Snapshot {
        Scheduler::snapshot(self)
    }
    fn capability(&self) -> HostCapability {
        self.host().capability()
    }
    fn now_ms(&self) -> i64 {
        Scheduler::now_ms(self)
    }
    fn limits(&self) -> ServiceLimits {
        Scheduler::limits(self)
    }
    fn create(&mut self, id: &str, spec: Spec) -> Result<Rule, String> {
        Scheduler::create(self, id, spec)
    }
    fn migrate(&mut self, id: &str, spec: Spec, legacy_id: &str) -> Result<Rule, String> {
        Scheduler::migrate(self, id, spec, legacy_id)
    }
    fn edit(&mut self, id: &str, expected_revision: u32, spec: Spec) -> Result<Rule, String> {
        Scheduler::edit(self, id, expected_revision, spec)
    }
    fn activate(&mut self, id: &str, seen_revision: u32) -> Result<Rule, String> {
        Scheduler::activate(self, id, seen_revision)
    }
    fn pause(&mut self, id: &str) -> Result<Rule, String> {
        Scheduler::pause(self, id)
    }
    fn archive(&mut self, id: &str) -> Result<Rule, String> {
        Scheduler::archive(self, id)
    }
    fn tick(&mut self) -> Tick {
        Scheduler::tick(self)
    }
}

/// La console de recette visuelle (double strict, horloge contrôlée, dossier temporaire neuf),
/// seulement si [`demo_requested`]. Sinon `None` : la page n'a pas de registre à piloter.
pub fn demo_console() -> Option<Result<Box<dyn Console>, String>> {
    #[cfg(feature = "automation")]
    if demo_requested() {
        return Some(double::demo().map(|c| Box::new(c) as Box<dyn Console>));
    }
    None
}

pub(crate) fn same_path(a: &Path, b: &Path) -> bool {
    let resolved = |p: &Path| p.canonicalize().or_else(|_| std::path::absolute(p)).unwrap_or_else(|_| p.to_path_buf());
    resolved(a) == resolved(b)
}

/// Le moteur peut-il réserver et lancer pour `profile` ?
pub fn check(capability: &HostCapability, profile: &Path) -> Option<Block> {
    if !same_path(&capability.profile, profile) {
        return Some(Block::OtherProfile);
    }
    if capability.mode != service::Mode::Persistent {
        return Some(Block::BoundProfile);
    }
    if capability.generation.is_none() {
        return Some(Block::NoOwner);
    }
    if !capability.writer {
        return Some(Block::NotWriter);
    }
    match &capability.admission {
        Admission::Unavailable(reason) => Some(Block::NoGuarantee(reason.clone())),
        Admission::Guaranteed => None,
    }
}
