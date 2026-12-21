//! US33 · T164 : contrat proposé pour l'assemblage vérifié de contributions complémentaires.
//!
//! Aucun hôte de référence ne l'offre : le Kernel étudié a retiré `harness_plan_assembly` et
//! `harness_budget_pool` ([`RETIRED`]), qui ne sont jamais appelés ici. Ce contrat est une
//! interface Rust dédiée ([`AssemblyHost`]), servie aujourd'hui par le seul double strict en
//! mémoire (`review::missions::assembly::double`). Aucun RPC n'est défini ni émis : un futur
//! protocole devra être vérifié sur le paquet cible avant d'être branché (research.md, US33).
//!
//! Garanties demandées à l'hôte :
//! - une proposition liée aux contributions, versionnée par l'hôte et idempotente pour un même
//!   ensemble de tentatives retenues ([`AssemblyHost::propose`]) ;
//! - une réservation atomique (tout ou rien) des plafonds annoncés, idempotente par proposition
//!   ([`AssemblyHost::reserve`]) ;
//! - une matérialisation isolée idempotente par clé, qui n'écrit jamais dans le projet ni dans
//!   les copies des contributions ([`AssemblyHost::materialize`]) ;
//! - une lecture du résultat par identifiant de proposition ([`AssemblyHost::read`]) : une réponse
//!   perdue appelle cette lecture, jamais une seconde matérialisation ;
//! - une preuve de contrôle liée à l'empreinte de la copie ([`AssemblyHost::check`]) ;
//! - un départ du dépendant uniquement sur la copie vérifiée ([`AssemblyHost::start_dependent`]).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Version du contrat proposé (à annoncer par un futur `assemblyProtocol`).
pub const ASSEMBLY_PROTOCOL: u32 = 1;

/// Méthodes historiques retirées du Kernel de référence : jamais appelées (DEV-INS-7).
pub const RETIRED: [&str; 2] = ["harness_plan_assembly", "harness_budget_pool"];

/// Les opérations du contrat, dans l'ordre d'un parcours complet.
pub const OPERATIONS: [&str; 8] = ["snapshot", "propose", "reserve", "materialize", "read", "check", "start_dependent", "retry_attempt"];

/// Empreinte hexadécimale (SHA-256) d'un contenu ou d'une proposition.
pub type Digest = String;

/// Contenu de fichiers en mémoire : chemin relatif → texte complet.
pub type Files = BTreeMap<String, String>;

/// Une étape de la mission et ses prérequis (graphe déclaré par le coordinateur).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeSpec {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub after: Vec<String>,
}

/// Issue d'une tentative, telle que l'hôte la constate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum AttemptOutcome {
    Running,
    Succeeded,
    Failed { reason: String },
    /// Une borne de la tentative a été atteinte (jetons, durée…).
    OverLimit { limit: String },
}

/// Une tentative d'une étape : son point de départ, son point final et les fichiers produits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttemptView {
    pub node: String,
    pub attempt: u32,
    pub task_id: String,
    /// Empreinte de la base sur laquelle la tentative a travaillé.
    pub base: Digest,
    /// Dernier point de la copie de la tentative (commit ou checkpoint).
    pub checkpoint: Option<String>,
    pub outcome: AttemptOutcome,
    /// Contenus complets des fichiers modifiés ou ajoutés par la tentative.
    pub files: Files,
    /// Pour un dépendant : la copie sur laquelle il a démarré.
    #[serde(default)]
    pub started_on: Option<Digest>,
}

/// Un contrôle à exécuter sur la copie assemblée.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckSpec {
    pub name: String,
    pub command: String,
}

/// Unité d'un plafond. Une devise n'est jamais additionnée à une autre.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "unit")]
pub enum LimitUnit {
    Tokens,
    Seconds,
    Continuations,
    Money { currency: String },
}

/// Un plafond global proposé par l'hôte. `ceiling` absent : inconnu, donc jamais garanti.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LimitOffer {
    pub name: String,
    pub unit: LimitUnit,
    pub ceiling: Option<u64>,
    /// Le départ du dépendant exige ce plafond.
    pub mandatory: bool,
    /// L'hôte s'engage à l'imposer (réservation atomique possible).
    pub guaranteed: bool,
}

impl LimitOffer {
    /// Un plafond n'est ferme que s'il est connu et garanti par l'hôte.
    pub fn firm(&self) -> Option<u64> {
        self.ceiling.filter(|_| self.guaranteed)
    }
}

/// Ce que l'hôte sait d'une mission : base, graphe, tentatives (toutes, anciennes comprises),
/// contrôles et plafonds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MissionSnapshot {
    pub mission: String,
    pub base: Digest,
    pub base_files: Files,
    pub nodes: Vec<NodeSpec>,
    pub attempts: Vec<AttemptView>,
    pub checks: Vec<CheckSpec>,
    pub limits: Vec<LimitOffer>,
}

/// Une tentative retenue, identifiée sans ambiguïté : son numéro ne suffit pas, une tentative en
/// cours qui aboutit (même numéro) est un nouveau résultat, donc une autre contribution.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct AttemptRef {
    pub node: String,
    pub attempt: u32,
    /// Point final de la tentative au moment de la proposition.
    #[serde(default)]
    pub checkpoint: Option<String>,
    /// Empreinte des fichiers de la tentative au moment de la proposition.
    #[serde(default)]
    pub digest: Digest,
}

/// Demande de proposition liée aux contributions retenues.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProposalRequest {
    pub mission: String,
    pub retained: Vec<AttemptRef>,
}

/// Identité d'une proposition, attribuée par l'hôte. L'empreinte est calculée localement sur
/// tout le contenu de la proposition.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ProposalKey {
    pub id: String,
    pub version: u32,
}

/// Un plafond à réserver pour une proposition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LimitRequest {
    pub name: String,
    pub unit: LimitUnit,
    pub amount: u64,
}

/// Preuve de réservation : tout ou rien, liée à une proposition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reservation {
    pub id: String,
    pub proposal: ProposalKey,
    pub limits: Vec<LimitRequest>,
}

/// Matérialisation demandée : la proposition exacte, son empreinte attendue et sa réservation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MaterializeCall {
    pub proposal: ProposalKey,
    /// Empreinte du contenu assemblé attendu (calculée localement).
    pub expected: Digest,
    pub reservation: String,
    /// Clé d'idempotence : une même clé ne crée jamais une seconde copie.
    pub idempotency: String,
}

/// La preuve d'une contribution dans la copie.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContributionProof {
    pub node: String,
    pub attempt: u32,
    pub checkpoint: String,
    /// Empreinte des fichiers de la tentative.
    pub digest: Digest,
}

/// Reçu de matérialisation. Tous les champs sont facultatifs : un reçu incomplet n'est jamais
/// pris pour une réussite, il appelle une lecture.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CopyReceipt {
    pub proposal: Option<ProposalKey>,
    pub copy_id: Option<String>,
    /// Emplacement isolé de la copie (jamais le projet).
    pub path: Option<String>,
    pub digest: Option<Digest>,
    pub contributions: Option<Vec<ContributionProof>>,
}

/// Une copie dont le reçu est complet et cohérent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssembledCopy {
    pub proposal: ProposalKey,
    pub copy_id: String,
    pub path: String,
    pub digest: Digest,
    pub contributions: Vec<ContributionProof>,
}

impl CopyReceipt {
    /// Le reçu complet, sinon `None`.
    pub fn complete(&self) -> Option<AssembledCopy> {
        Some(AssembledCopy {
            proposal: self.proposal.clone()?,
            copy_id: self.copy_id.clone().filter(|s| !s.is_empty())?,
            path: self.path.clone().filter(|s| !s.is_empty())?,
            digest: self.digest.clone().filter(|s| !s.is_empty())?,
            contributions: self.contributions.clone().filter(|c| !c.is_empty())?,
        })
    }
}

/// Résultat de la lecture par identifiant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "state")]
pub enum ReadOutcome {
    /// Rien n'a été créé pour cette proposition : un nouvel essai est sûr.
    NotCreated,
    /// La matérialisation est en cours côté hôte.
    Pending,
    Found { receipt: CopyReceipt },
}

/// Preuve d'un contrôle sur une copie précise.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckProof {
    pub check: String,
    pub command: String,
    pub copy_id: String,
    pub copy_digest: Digest,
    pub passed: bool,
    pub summary: String,
}

/// Départ d'un dépendant sur la copie vérifiée.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DependentStart {
    pub mission: String,
    pub dependent: String,
    pub proposal: ProposalKey,
    pub copy_id: String,
    pub copy_digest: Digest,
    pub reservation: String,
    /// Les preuves passées, liées à cette copie.
    pub proofs: Vec<CheckProof>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DependentStarted {
    pub dependent: String,
    pub task_id: String,
    pub copy_digest: Digest,
}

/// Refus et incertitudes de l'hôte.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum HostError {
    /// L'hôte ne sait pas assembler : mode manuel, aucun appel.
    Unsupported,
    /// Refus explicite, sans effet.
    Refused { reason: String },
    /// La réponse s'est perdue : l'effet est incertain, seule une lecture est permise.
    Lost,
}

impl HostError {
    pub fn refused(reason: impl Into<String>) -> Self {
        Self::Refused { reason: reason.into() }
    }
}

/// L'interface dédiée de l'hôte d'assemblage. Synchrone : le seul hôte qui la sert est en
/// mémoire. Un hôte réel devra d'abord annoncer et prouver [`ASSEMBLY_PROTOCOL`].
pub trait AssemblyHost: Send + Sync {
    fn snapshot(&self, mission: &str) -> Result<MissionSnapshot, HostError>;
    /// Idempotent pour un même ensemble retenu ; une autre tentative crée une nouvelle version.
    fn propose(&self, request: &ProposalRequest) -> Result<ProposalKey, HostError>;
    /// Tout ou rien ; idempotent pour une même proposition.
    fn reserve(&self, proposal: &ProposalKey, limits: &[LimitRequest]) -> Result<Reservation, HostError>;
    fn materialize(&self, call: &MaterializeCall) -> Result<CopyReceipt, HostError>;
    fn read(&self, proposal: &ProposalKey) -> Result<ReadOutcome, HostError>;
    fn check(&self, copy_id: &str, check: &CheckSpec) -> Result<CheckProof, HostError>;
    fn start_dependent(&self, start: &DependentStart) -> Result<DependentStarted, HostError>;
    /// Demande une nouvelle tentative d'une étape ; la précédente reste lisible.
    fn retry_attempt(&self, mission: &str, node: &str) -> Result<u32, HostError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assembly_contrat_sans_methode_historique() {
        for op in OPERATIONS {
            assert!(!RETIRED.contains(&op) && !op.contains("plan_assembly") && !op.contains("budget_pool"), "{op}");
        }
        assert_eq!(RETIRED, ["harness_plan_assembly", "harness_budget_pool"]);
    }

    #[test]
    fn assembly_recu_incomplet_jamais_pris_pour_une_reussite() {
        let full = CopyReceipt {
            proposal: Some(ProposalKey { id: "m/1".into(), version: 1 }),
            copy_id: Some("copy-1".into()),
            path: Some("assemblies/m/1".into()),
            digest: Some("abc".into()),
            contributions: Some(vec![ContributionProof { node: "a".into(), attempt: 1, checkpoint: "c".into(), digest: "d".into() }]),
        };
        assert!(full.complete().is_some());
        for broken in [
            CopyReceipt { digest: None, ..full.clone() },
            CopyReceipt { copy_id: Some(String::new()), ..full.clone() },
            CopyReceipt { contributions: Some(vec![]), ..full.clone() },
            CopyReceipt { proposal: None, ..full.clone() },
            CopyReceipt::default(),
        ] {
            assert!(broken.complete().is_none(), "{broken:?}");
        }
    }

    #[test]
    fn assembly_plafond_inconnu_ou_non_garanti_jamais_ferme() {
        let offer = LimitOffer { name: "tokens".into(), unit: LimitUnit::Tokens, ceiling: Some(10), mandatory: true, guaranteed: true };
        assert_eq!(offer.firm(), Some(10));
        assert_eq!(LimitOffer { guaranteed: false, ..offer.clone() }.firm(), None);
        assert_eq!(LimitOffer { ceiling: None, ..offer }.firm(), None);
    }
}
