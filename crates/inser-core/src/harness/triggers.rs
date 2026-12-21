//! US41 · Livraison d'événement (`contracts/services.md#us41`).
//!
//! Une **source** relie explicitement un connecteur (GitHub, Linear, Slack ou webhook générique
//! vérifié) et une installation. Une **règle événementielle** vise une source, des types
//! d'événements, un filtre, une destination, les champs admis et des bornes. Chaque livraison est
//! vérifiée (taille, installation, révocation, identité, schéma, version, type, ancienneté,
//! boucle), normalisée, filtrée, puis dédupliquée par installation, livraison et règle. Le résultat
//! est enregistré **avant** l'acquittement ([`Ack`]).
//!
//! Le mode initial d'une règle prépare un **brouillon** (aucune session). L'exécution bornée exige
//! une activation distincte ([`Dispatcher::allow_runs`]), une identité de livraison stable prouvée
//! par le fournisseur et un hôte qui garantit l'admission idempotente (contrat US40 :
//! [`schedule::Host`], [`schedule::check`]). Les étapes aval restent bloquées tant que la
//! précédente n'a pas de reçu ; la révocation d'une source prime sur les événements en attente.
//!
//! Deux garanties, prouvées par le port typé [`Provider`] :
//! - **identité** : la signature de la livraison est vérifiable avec le secret de l'installation ;
//!   sans preuve, l'événement est refusé sans être lu ([`RejectReason::Unverifiable`]) ;
//! - **livraison** : un identifiant stable de livraison est garanti ; sans preuve, le premier
//!   parcours est limité au brouillon et à la revue manuelle ([`Held::NoStableId`]).
//!
//! Le fournisseur réel ([`UpstreamProvider`]) ne relie encore aucun connecteur : il ne prouve rien
//! et tout est refusé. Seul le double déterministe ([`double`], essais et `automation`) prouve les
//! garanties. Aucune connexion externe, aucun webhook réel, aucune publication vers la source.
use crate::i18n::tr;
use crate::tr_format;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

pub mod adapters;
#[cfg(any(test, feature = "automation"))]
pub mod double;
mod engine;
pub mod samples;
mod store;
#[cfg(test)]
mod tests;

pub use engine::{Ack, Dispatcher, Examination, Recovery, Revocation, RuleVerdict};
pub use samples::Sample;
pub use store::{Registry, read_snapshot};

use super::schedule::{self, Destination, HostCapability, RunStatus};

/// Déclencheur explicite du double visuel (avec `--features automation` et le harness simulé).
pub const MOCK_VALUE: &str = "us41";
/// Corps d'une livraison, au plus.
pub const BODY_MAX: usize = 64 * 1024;
/// En-têtes d'une livraison, au plus, et taille de chacun (nom ou valeur).
pub const HEADERS_MAX: usize = 32;
pub const HEADER_MAX: usize = 1024;
/// Identifiants (installation, livraison), au plus.
pub const ID_MAX: usize = 128;
/// Caractères gardés d'une valeur de champ.
pub const VALUE_MAX: usize = 256;
/// Champs extraits d'un événement, au plus (webhook générique compris).
pub const EVENT_FIELDS_MAX: usize = 16;
/// Champs admis par règle, conditions du filtre, types d'événements, étapes dépendantes.
pub const FIELDS_MAX: usize = 8;
pub const CONDITIONS_MAX: usize = 8;
pub const EVENTS_MAX: usize = 4;
pub const FOLLOW_UPS_MAX: usize = 2;
/// Un événement plus ancien est périmé ; plus avancé que l'horloge de plus de [`CLOCK_SKEW_MS`],
/// il est refusé de même.
pub const STALE_AFTER_MS: i64 = 15 * 60_000;
pub const CLOCK_SKEW_MS: i64 = 5 * 60_000;
/// Marque d'origine ajoutée aux consignes préparées : un événement qui la porte vient de la chaîne
/// d'Inser elle-même et reste sans effet.
pub const MARKER: &str = "inser-trigger:";

/// Le double visuel US41 est-il demandé ? Compilé (`automation`), harness simulé et déclencheur.
pub fn demo_requested() -> bool {
    cfg!(feature = "automation")
        && std::env::var("INSER_HARNESS").as_deref() == Ok("mock")
        && std::env::var(schedule::MOCK_ENV).as_deref() == Ok(MOCK_VALUE)
}

// ---------- sources ----------

/// Le connecteur d'une source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Connector {
    Github,
    Linear,
    Slack,
    Webhook,
}

impl Connector {
    pub const ALL: [Connector; 4] = [Connector::Github, Connector::Linear, Connector::Slack, Connector::Webhook];

    pub fn as_str(self) -> &'static str {
        match self {
            Connector::Github => "github",
            Connector::Linear => "linear",
            Connector::Slack => "slack",
            Connector::Webhook => "webhook",
        }
    }

    /// Le nom affiché.
    pub fn label(self) -> &'static str {
        match self {
            Connector::Github => "GitHub",
            Connector::Linear => "Linear",
            Connector::Slack => "Slack",
            Connector::Webhook => tr("Webhook", "Webhook"),
        }
    }

    /// Les types d'événements qu'une règle peut viser (webhook : libres, `[a-z0-9._-]`).
    pub fn events(self) -> &'static [&'static str] {
        match self {
            Connector::Github => &["workflow_run.completed", "pull_request.opened", "pull_request.closed", "issues.opened"],
            Connector::Linear => &["Issue.create", "Issue.update", "Comment.create"],
            Connector::Slack => &["app_mention", "message"],
            Connector::Webhook => &[],
        }
    }

    /// Les champs que l'adaptateur extrait (webhook : clés `data` libres, `[a-z0-9_]`).
    pub fn fields(self) -> &'static [&'static str] {
        match self {
            Connector::Github => &["repository", "workflow", "branch", "conclusion", "commit", "number", "title", "url", "actor"],
            Connector::Linear => &["team", "identifier", "title", "state", "priority", "labels", "url", "actor"],
            Connector::Slack => &["team", "channel", "user", "text", "thread"],
            Connector::Webhook => &[],
        }
    }

    /// Le webhook générique accepte des types et champs libres, bornés.
    pub fn open_schema(self) -> bool {
        self == Connector::Webhook
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "state")]
pub enum SourceState {
    Linked,
    /// Terminal pour cette révision : plus aucun départ, les événements en attente sont annulés.
    Revoked { at_ms: i64 },
}

/// Une source explicitement reliée. Aucun secret n'est enregistré ici : il reste au fournisseur.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Source {
    pub id: String,
    pub connector: Connector,
    /// L'installation (compte, équipe, point d'entrée) telle que le fournisseur la nomme.
    pub installation: String,
    pub label: String,
    /// L'identité sous laquelle Inser agit sur cette source : ses événements sont des boucles.
    #[serde(default)]
    pub self_actor: Option<String>,
    pub revision: u32,
    pub state: SourceState,
}

impl Source {
    pub fn revoked(&self) -> bool {
        matches!(self.state, SourceState::Revoked { .. })
    }
}

/// Une garantie prouvée ou non par le fournisseur, et pourquoi.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Proof {
    Proven,
    Unproven(String),
}

impl Proof {
    pub fn proven(&self) -> bool {
        *self == Proof::Proven
    }
}

/// Ce que le fournisseur prouve pour une source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Guarantees {
    /// La signature d'une livraison est vérifiable avec le secret de l'installation.
    pub identity: Proof,
    /// Un identifiant de livraison stable est garanti d'une répétition à l'autre.
    pub delivery: Proof,
}

/// Le port typé du fournisseur de livraisons. Le secret n'en sort jamais : seul le verdict de
/// vérification est rendu.
pub trait Provider {
    fn guarantees(&self, source: &Source) -> Guarantees;
    /// La signature `signature` (hexadécimal) couvre-t-elle `message` avec le secret de la source ?
    fn verify(&self, source: &Source, message: &[u8], signature: &str) -> bool;
    /// Double seulement : une livraison synthétique signée pour la recette.
    fn synthetic(&self, _source: &Source, _sample: Sample, _now_ms: i64, _serial: u32) -> Option<RawDelivery> {
        None
    }
}

/// La raison donnée tant qu'aucun connecteur réel n'est relié au service.
pub fn no_upstream_connector() -> String {
    tr(
        "No connector is linked to the background service yet: event deliveries are refused unread and nothing is prepared or started.",
        "Aucun connecteur n'est encore relié au service en arrière-plan : les livraisons d'événements sont refusées sans être lues, rien n'est préparé ni lancé.",
    )
    .into()
}

/// Le fournisseur réel : aucun connecteur relié, aucune garantie prouvée, aucune connexion.
#[derive(Debug, Clone, Copy, Default)]
pub struct UpstreamProvider;

impl Provider for UpstreamProvider {
    fn guarantees(&self, _: &Source) -> Guarantees {
        Guarantees { identity: Proof::Unproven(no_upstream_connector()), delivery: Proof::Unproven(no_upstream_connector()) }
    }
    fn verify(&self, _: &Source, _: &[u8], _: &str) -> bool {
        false
    }
}

// ---------- livraisons brutes et événements normalisés ----------

/// Une livraison telle qu'un point d'entrée la reçoit, routée vers un connecteur et une
/// installation. Rien n'en est gardé hors des champs admis.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawDelivery {
    pub connector: Connector,
    pub installation: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl RawDelivery {
    /// Un en-tête, sans tenir compte de la casse.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

/// Un événement normalisé, en mémoire seulement : seuls les champs admis d'une règle sont gardés.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Normalized {
    pub kind: String,
    /// L'identifiant de livraison donné par la source, s'il existe.
    pub delivery: Option<String>,
    /// Identifiants seulement (dépôt et numéro, ticket, canal) : jamais de contenu libre.
    pub subject: String,
    pub at_ms: i64,
    /// L'instant de signature, quand la source le signe (Slack, webhook).
    pub signed_ms: Option<i64>,
    pub actor: String,
    pub fields: BTreeMap<String, String>,
    /// Le texte libre borné, lu seulement pour reconnaître la marque d'origine.
    pub text: String,
}

/// Pourquoi une livraison reste sans effet. Aucun contenu n'est gardé avec le motif.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RejectReason {
    /// Corps, en-têtes ou champs au-delà des bornes.
    TooLarge,
    /// Aucune source reliée pour ce connecteur et cette installation.
    UnknownOrigin,
    /// La source est révoquée.
    Revoked,
    /// Signature absente, fausse ou non vérifiable par le fournisseur.
    Unverifiable,
    /// Schéma illisible ou champ obligatoire absent.
    Invalid,
    /// Version de schéma non prise en charge.
    UnsupportedVersion,
    /// Type d'événement non prévu par l'adaptateur.
    UnexpectedType,
    /// Hors de la fenêtre de temps admise.
    Stale,
    /// Produit par Inser lui-même (identité de l'intégration ou marque d'origine).
    Loop,
    /// Aucune règle active de la source ne vise ce type avec ce filtre.
    OutOfScope,
}

// ---------- règles ----------

/// Une condition du filtre : `champ=valeur` exact, ou préfixe si la valeur finit par `*`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Condition {
    pub field: String,
    pub value: String,
}

impl Condition {
    pub fn matches(&self, fields: &BTreeMap<String, String>) -> bool {
        let Some(actual) = fields.get(&self.field) else { return false };
        match self.value.strip_suffix('*') {
            Some(prefix) => actual.starts_with(prefix),
            None => *actual == self.value,
        }
    }
}

/// Les bornes d'une règle événementielle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TriggerLimits {
    /// Exécutions admises par jour (UTC), au plus ; au-delà, un brouillon retenu.
    pub max_runs_per_day: u32,
    pub max_minutes: u32,
    pub failure_threshold: u32,
}

impl Default for TriggerLimits {
    fn default() -> Self {
        Self { max_runs_per_day: 4, max_minutes: 30, failure_threshold: schedule::DEFAULT_FAILURE_THRESHOLD }
    }
}

/// Une version de règle, telle qu'on la saisit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TriggerSpec {
    pub name: String,
    pub source: String,
    pub events: Vec<String>,
    #[serde(default)]
    pub filter: Vec<Condition>,
    /// Les seuls champs gardés, montrés et insérables dans la consigne (`{champ}`).
    pub fields: Vec<String>,
    /// Projet, consigne (modèle), moteur et droits limités (Plan ou Auto, jamais Yolo).
    pub destination: Destination,
    /// Étapes dépendantes, chacune bloquée tant que la précédente n'a pas réussi avec un reçu.
    #[serde(default)]
    pub follow_ups: Vec<String>,
    pub limits: TriggerLimits,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TriggerVersion {
    pub revision: u32,
    pub created_ms: i64,
    pub spec: TriggerSpec,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum TriggerPause {
    Manual,
    Failures { count: u32 },
    /// L'effet d'une étape est inconnu : à vérifier.
    Uncertain,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "state")]
pub enum TriggerState {
    /// Mode initial : chaque événement admis prépare un brouillon, aucune session.
    Drafts,
    /// Exécution bornée activée explicitement pour la version `revision`.
    Runs { since_ms: i64, revision: u32 },
    Paused { reason: TriggerPause, since_ms: i64 },
    Archived { at_ms: i64 },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TriggerRule {
    pub id: String,
    pub versions: Vec<TriggerVersion>,
    pub state: TriggerState,
    #[serde(default)]
    pub consecutive_failures: u32,
    #[serde(default)]
    pub day: Option<String>,
    #[serde(default)]
    pub day_runs: u32,
}

impl TriggerRule {
    pub fn latest(&self) -> Option<&TriggerVersion> {
        self.versions.last()
    }
    pub fn listening(&self) -> bool {
        matches!(self.state, TriggerState::Drafts | TriggerState::Runs { .. })
    }
}

// ---------- livraisons enregistrées ----------

/// Pourquoi un événement admis donne un brouillon retenu au lieu d'une exécution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum Held {
    /// La source ne garantit pas d'identifiant de livraison stable : revue manuelle.
    NoStableId,
    DailyCap,
    /// L'hôte ne garantit pas l'admission (capacité US39 ou admission idempotente).
    Host { block: HostHold },
}

/// [`schedule::Block`], sous une forme enregistrable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HostHold {
    BoundProfile,
    NoOwner,
    NotWriter,
    OtherProfile,
    NoGuarantee,
}

impl HostHold {
    pub fn of(block: &schedule::Block) -> Self {
        match block {
            schedule::Block::BoundProfile => HostHold::BoundProfile,
            schedule::Block::NoOwner => HostHold::NoOwner,
            schedule::Block::NotWriter => HostHold::NotWriter,
            schedule::Block::OtherProfile => HostHold::OtherProfile,
            schedule::Block::NoGuarantee(_) => HostHold::NoGuarantee,
        }
    }

    pub fn message(self) -> String {
        match self {
            HostHold::BoundProfile => schedule::Block::BoundProfile.message(),
            HostHold::NoOwner => schedule::Block::NoOwner.message(),
            HostHold::NotWriter => schedule::Block::NotWriter.message(),
            HostHold::OtherProfile => schedule::Block::OtherProfile.message(),
            HostHold::NoGuarantee => schedule::no_upstream_guarantee(),
        }
    }
}

/// Pourquoi une étape ou un événement en attente ne partira pas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Stop {
    /// La source a été révoquée avant le départ.
    Revoked,
    /// La règle a été suspendue, archivée ou remise en brouillon.
    RuleStopped,
    /// L'étape précédente a échoué, a été refusée ou a un effet inconnu.
    PreviousFailed,
}

/// L'état d'une étape bornée.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "step")]
pub enum StepState {
    /// En attente du reçu et de la réussite de l'étape précédente.
    Waiting,
    /// Réservée avant l'admission, sans reçu.
    Reserved,
    Admitted { receipt: String },
    Finished { receipt: String, status: RunStatus },
    Refused { reason: String },
    /// Effet inconnu : à vérifier, jamais répété.
    Uncertain { reason: String },
    /// Interrompue avant l'admission ; l'hôte a prouvé que rien n'est parti.
    Interrupted,
    Blocked { why: Stop },
}

/// La décision prise pour un événement admis par une règle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "decision")]
pub enum Decision {
    /// Enregistré avant l'acquittement ; décision pas encore prise (reprise après coupure).
    Recorded,
    /// Brouillon qualifié préparé, aucune session ouverte.
    Drafted { prompt: String, #[serde(default)] held: Option<Held> },
    /// Exécution bornée : une étape par consigne, chacune après le reçu de la précédente.
    Run { steps: Vec<StepState> },
    /// Annulé avant tout départ.
    Cancelled { why: Stop },
}

/// Une livraison admise par une règle : le minimum retenu pour la reprise.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Delivery {
    /// `règle/empreinte` : unique par installation, livraison et règle.
    pub key: String,
    pub rule: String,
    pub revision: u32,
    pub source: String,
    pub source_revision: u32,
    pub connector: Connector,
    pub installation: String,
    /// L'identifiant de livraison de la source, ou `content:<empreinte>` sans identité stable.
    pub delivery: String,
    pub stable: bool,
    pub kind: String,
    pub subject: String,
    pub event_ms: i64,
    pub received_ms: i64,
    /// Empreinte du contenu retenu (type, sujet, champs admis).
    pub digest: String,
    pub actor: String,
    /// Les champs admis par la règle, et eux seuls.
    pub fields: BTreeMap<String, String>,
    /// Livraisons identiques reçues ensuite, identifiées et sans effet.
    #[serde(default)]
    pub repeats: u32,
    pub generation: u64,
    pub decision: Decision,
}

impl Delivery {
    /// La clé d'admission de l'étape `index` (à partir de 0).
    pub fn step_key(&self, index: usize) -> String {
        format!("{}/{}", self.key, index + 1)
    }
}

// ---------- journal ----------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "event")]
pub enum Event {
    SourceLinked,
    SourceRevoked { cancelled: usize, blocked: usize },
    Created,
    Edited,
    RunsAllowed,
    DraftsOnly,
    Paused { reason: TriggerPause },
    Archived,
    /// Livraison sans effet : connecteur, type s'il a pu être lu, empreinte courte de livraison.
    Rejected { reason: RejectReason, connector: Connector, #[serde(default)] kind: Option<String>, #[serde(default)] mark: Option<String> },
    Recorded,
    Duplicate { repeats: u32 },
    Drafted { #[serde(default)] held: Option<Held> },
    Reserved { step: usize },
    Admitted { step: usize },
    Finished { step: usize, status: RunStatus },
    Refused { step: usize },
    Uncertain { step: usize },
    Blocked { step: usize, why: Stop },
    Cancelled { why: Stop },
    /// Reprise d'un événement enregistré sans décision.
    Resumed,
    /// Relecture d'une étape réservée sans reçu après une coupure.
    Reconciled { step: usize, admitted: Option<bool> },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JournalEntry {
    pub at_ms: i64,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub rule: Option<String>,
    #[serde(default)]
    pub key: Option<String>,
    #[serde(flatten)]
    pub event: Event,
}

/// Le registre tel qu'une fenêtre le lit.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub profile: PathBuf,
    pub sources: Vec<Source>,
    pub rules: Vec<TriggerRule>,
    /// Par instant de réception.
    pub deliveries: Vec<Delivery>,
    pub journal: Vec<JournalEntry>,
    pub unreadable: Vec<String>,
}

// ---------- validation ----------

/// Un identifiant d'installation ou de livraison : `[A-Za-z0-9._:-]`, 1 à [`ID_MAX`].
pub fn valid_token(s: &str) -> bool {
    !s.is_empty() && s.len() <= ID_MAX && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
}

/// Un type d'événement : `[A-Za-z0-9._-]`, 1 à 64.
pub fn valid_kind(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

/// Un nom de champ de webhook : `[a-z0-9_]`, 1 à 32.
pub fn valid_field(s: &str) -> bool {
    !s.is_empty() && s.len() <= 32 && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// Les `{champ}` d'un modèle de consigne.
pub fn placeholders(template: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        let after = &rest[start + 1..];
        match after.find('}') {
            Some(end) => {
                let name = &after[..end];
                if valid_field(name) && !out.iter().any(|n| n == name) {
                    out.push(name.to_string());
                }
                rest = &after[end + 1..];
            }
            None => break,
        }
    }
    out
}

/// La consigne d'un modèle avec les champs admis, suivie de la marque d'origine.
pub fn render_prompt(template: &str, fields: &BTreeMap<String, String>, key: &str) -> String {
    let mut prompt = template.to_string();
    for (name, value) in fields {
        prompt = prompt.replace(&format!("{{{name}}}"), value);
    }
    format!("{prompt}\n\n({MARKER}{key})")
}

/// Ce qui empêche d'enregistrer une version, ou `Ok`.
pub fn validate(spec: &TriggerSpec, source: &Source) -> Result<(), String> {
    let name = spec.name.trim();
    if name.is_empty() || name.chars().count() > 80 {
        return Err(tr("Give the rule a name of 80 characters at most.", "Donne à la règle un nom de 80 caractères au plus.").into());
    }
    if spec.source != source.id {
        return Err(tr("The rule must target its linked source.", "La règle doit viser sa source reliée.").into());
    }
    let connector = source.connector;
    if spec.events.is_empty() || spec.events.len() > EVENTS_MAX {
        return Err(tr_format!("Choose between 1 and {EVENTS_MAX} event types.", "Choisis entre 1 et {EVENTS_MAX} types d'événements."));
    }
    let known_event = |e: &str| if connector.open_schema() { valid_kind(e) } else { connector.events().contains(&e) };
    if let Some(bad) = spec.events.iter().find(|e| !known_event(e)) {
        return Err(tr_format!("{bad} is not an event of this source.", "{bad} n'est pas un événement de cette source."));
    }
    let known_field = |f: &str| if connector.open_schema() { valid_field(f) || f == "subject" } else { connector.fields().contains(&f) };
    if spec.filter.len() > CONDITIONS_MAX {
        return Err(tr_format!("{CONDITIONS_MAX} filter conditions at most.", "{CONDITIONS_MAX} conditions de filtre au plus."));
    }
    if let Some(bad) = spec.filter.iter().find(|c| !known_field(&c.field) || c.value.is_empty() || c.value.chars().count() > VALUE_MAX) {
        return Err(tr_format!("The filter on {} is not valid for this source.", "Le filtre sur {} n'est pas valable pour cette source.", bad.field));
    }
    if spec.fields.is_empty() || spec.fields.len() > FIELDS_MAX {
        return Err(tr_format!("Allow between 1 and {FIELDS_MAX} fields.", "Admets entre 1 et {FIELDS_MAX} champs."));
    }
    if let Some(bad) = spec.fields.iter().find(|f| !known_field(f)) {
        return Err(tr_format!("{bad} is not a field of this source.", "{bad} n'est pas un champ de cette source."));
    }
    let d = &spec.destination;
    if !std::path::Path::new(&d.project).is_absolute() {
        return Err(tr("The project must be an absolute folder path.", "Le projet doit être un chemin de dossier absolu.").into());
    }
    if d.engine.trim().is_empty() {
        return Err(tr("Choose an engine.", "Choisis un moteur.").into());
    }
    if spec.follow_ups.len() > FOLLOW_UPS_MAX {
        return Err(tr_format!("{FOLLOW_UPS_MAX} dependent steps at most.", "{FOLLOW_UPS_MAX} étapes dépendantes au plus."));
    }
    for prompt in std::iter::once(&d.prompt).chain(&spec.follow_ups) {
        if prompt.trim().is_empty() || prompt.len() > schedule::PROMPT_MAX {
            return Err(tr("Each prompt must be between 1 byte and 16 KiB.", "Chaque consigne doit faire entre 1 octet et 16 Kio.").into());
        }
        if let Some(bad) = placeholders(prompt).into_iter().find(|p| !spec.fields.contains(p)) {
            return Err(tr_format!(
                "{{{bad}}} is not an allowed field: allow it or remove it from the prompt.",
                "{{{bad}}} n'est pas un champ admis : admets-le ou retire-le de la consigne."
            ));
        }
    }
    let l = &spec.limits;
    if !(1..=24).contains(&l.max_runs_per_day) {
        return Err(tr("Runs per day must be between 1 and 24.", "Les exécutions par jour doivent être entre 1 et 24.").into());
    }
    if !(1..=240).contains(&l.max_minutes) {
        return Err(tr("The run duration must be between 1 and 240 minutes.", "La durée d'une exécution doit être entre 1 et 240 minutes.").into());
    }
    if !(1..=10).contains(&l.failure_threshold) {
        return Err(tr("The failure threshold must be between 1 and 10.", "Le seuil d'échecs doit être entre 1 et 10.").into());
    }
    Ok(())
}

// ---------- console ----------

/// Ce qu'une page pilote : le répartiteur du propriétaire ou, pour la recette visuelle, le double.
pub trait Console {
    fn snapshot(&self) -> Snapshot;
    fn now_ms(&self) -> i64;
    fn capability(&self) -> HostCapability;
    fn guarantees(&self, source: &Source) -> Guarantees;
    /// Une livraison synthétique signée (double seulement).
    fn sample(&self, sample: Sample, serial: u32) -> Option<RawDelivery>;
    /// Ce que le service déciderait, sans rien écrire.
    fn examine(&self, raw: &RawDelivery) -> Examination;
    fn receive(&mut self, raw: RawDelivery) -> Result<Ack, String>;
    /// Une nouvelle règle de l'utilisateur, toujours en mode brouillon. Refusée sans écriture si
    /// la source est inconnue ou révoquée, l'identifiant pris ou la version invalide.
    fn create(&mut self, id: &str, spec: TriggerSpec) -> Result<TriggerRule, String>;
    /// Une nouvelle version, après avoir vu `expected_revision`. La source reste celle de la règle ;
    /// une règle qui exécutait revient au brouillon. Refusée sans écriture sinon.
    fn edit(&mut self, id: &str, expected_revision: u32, spec: TriggerSpec) -> Result<TriggerRule, String>;
    fn allow_runs(&mut self, id: &str, seen_revision: u32) -> Result<TriggerRule, String>;
    fn drafts_only(&mut self, id: &str) -> Result<TriggerRule, String>;
    fn revoke(&mut self, source: &str) -> Result<Revocation, String>;
    /// Double seulement : coupe le service juste après l'enregistrement de `raw`, avant toute
    /// décision, puis le relance et réconcilie.
    fn interrupt_and_restart(&mut self, _raw: RawDelivery) -> Option<Result<Recovery, String>> {
        None
    }
}

/// La console de recette visuelle (double déterministe, horloge contrôlée, dossier temporaire
/// neuf), seulement si [`demo_requested`].
pub fn demo_console() -> Option<Result<Box<dyn Console>, String>> {
    #[cfg(feature = "automation")]
    if demo_requested() {
        return Some(double::demo().map(|c| Box::new(c) as Box<dyn Console>));
    }
    None
}
