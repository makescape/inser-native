//! US17 · Fusion en squash sur une tête vérifiée (T082, T084).
//!
//! Contrat `003-github/contracts/github.md#us17` :
//! - une commande dédiée relit la PR, le compte, la base (référence et révision), la tête, les
//!   revues, les fils, les contrôles requis et leur provenance, les règles du dépôt (révision,
//!   squash permis, file obligatoire) et les droits ([`SquashForge::observe`]) ;
//! - l'aperçu ([`preview`]) ne propose que le squash, avec le message relu, et rend un
//!   consentement ([`SquashConsent`]) lié à toutes ces valeurs par une empreinte ;
//! - la confirmation ([`execute`]) relit tout avant l'unique mutation ; toute dérive (tête, base,
//!   règles, compte, hôte, dépôt, session, profil, voie) ou exigence inconnue arrête l'opération
//!   avec son motif, sans jamais choisir une autre stratégie ;
//! - en voie directe, la mutation est conditionnée par la tête attendue
//!   ([`Capabilities::conditional_head`]). Cette condition ne fige pas la base : si une politique
//!   de la forge impose une base à jour ([`Unproven::BaseLock`]) sans garantie atomique du serveur
//!   ([`Capabilities::atomic_base`]), la voie directe est bloquée ; une base qui a changé depuis
//!   l'aperçu arrête toujours l'opération ([`drift`]). En file obligatoire, seule l'inscription qui
//!   garantit le squash et la tête attendue est utilisée ([`Capabilities::queue_squash_head`]) et
//!   son résultat est différé ;
//! - « fusionnée » n'est rendu qu'après relecture distante du commit fusionné
//!   ([`SquashResult::Merged`]) ; une réponse perdue donne « à vérifier » et seule une relecture
//!   ([`reconcile`]) peut conclure, sans jamais répéter la mutation ;
//! - aucun contournement administrateur, aucune suppression de branche, aucune autre stratégie
//!   n'existe dans les requêtes ([`MergeRequest`], [`QueueRequest`]) ; une politique lue mais non
//!   prouvée sûre ([`Unproven`]) donne un refus motivé.
//!
//! Le transport de production ([`GhSquashForge`], module [`github`]) lit GitHub par les seules
//! lectures du projet (`gh api --method GET`, une requête GraphQL constante) et n'écrit que par
//! `PUT repos/{o}/{r}/pulls/{n}/merge` (`sha` = tête relue, `merge_method=squash`), derrière sa
//! propre garde, avec l'accord exact, une garde relue juste avant, un profil réel et le lien du
//! profil ([`SquashForge::merge_consented`]). Le double de recette ([`recette`]) n'est
//! sélectionnable que sous la feature `automation`, avec `INSER_HARNESS=mock` et
//! `INSER_RECETTE_SQUASH=us17` ([`recette_requested`]). Il ne remplace jamais le double de
//! lecture D33 (`INSER_MOCK_FORGE=review`).

use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use super::super::pr_discussions::Mergeability;
use super::super::forge::ForgeKind;
use super::super::pr_link::{ForgeObservation, PrRef, PrSnapshot};
use super::{clean_char, full_sha};
use crate::session_panel::forge::tr;
use crate::forge_format as tr_format;

pub mod github;
mod gitlab;
#[cfg(any(test, feature = "automation"))]
pub mod recette;

pub use github::{ForgeProfile, GhSquashForge, LinkedPr};

/// La seule stratégie proposée.
pub const STRATEGY: &str = "squash";
/// Borne de bon sens d'Inser pour le titre du commit de squash, « (#N) » compris, en
/// caractères. Ce n'est pas la limite de GitHub : Inser n'en impose pas de plus basse. Au-delà,
/// [`Block::TitleTooLong`] ; un titre n'est jamais coupé.
pub const TITLE_CHARS: usize = 1_024;
/// Longueur maximale du corps du commit de squash, en caractères.
pub const BODY_CHARS: usize = 4_000;
/// Variable de recette dédiée (avec `INSER_HARNESS=mock` et la feature `automation`).
pub const RECETTE_ENV: &str = "INSER_RECETTE_SQUASH";
/// Valeur attendue de [`RECETTE_ENV`].
pub const RECETTE_VALUE: &str = "us17";

// ---------- identité ----------

/// Qui consent, où et pour quelle PR : hôte, dépôt et numéro ([`PrRef`]), compte GitHub,
/// session et profil Inser. Un consentement ne vaut que pour cette portée.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SquashScope {
    pub pr: PrRef,
    pub account: String,
    pub session: String,
    pub profile: String,
}

impl SquashScope {
    /// Une portée sur github.com avec un compte, une session et un profil ; sinon le motif.
    pub fn new(pr: &PrRef, account: &str, session: &str, profile: &str) -> Result<Self, Block> {
        let kind = pr.kind();
        if !pr.is_valid() {
            return Err(Block::Host);
        }
        if !(if kind == ForgeKind::GitHub { super::valid_login(account) } else { kind.valid_login(account) }) {
            return Err(Block::Incomplete(kind.words(tr("The GitHub account is unknown", "Le compte GitHub est inconnu"))));
        }
        if session.trim().is_empty() || profile.trim().is_empty() {
            return Err(Block::Incomplete(tr("The session or profile is unknown", "La session ou le profil est inconnu").into()));
        }
        Ok(Self { pr: pr.clone(), account: account.into(), session: session.into(), profile: profile.into() })
    }

    /// Une seule intention à la fois par PR et compte, quelle que soit la session.
    pub fn key(&self) -> String {
        format!("{}@{}", self.pr.key(), self.account.to_ascii_lowercase())
    }
}

// ---------- observation ----------

/// Un axe vérifié par la forge : satisfait, bloquant, en attente ou inconnu.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Gate {
    Satisfied,
    Blocked,
    Pending,
    Unknown,
}

/// Une exigence des règles : requise, non requise ou inconnue.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Requirement {
    Required,
    NotRequired,
    Unknown,
}

/// Le squash au regard des règles du dépôt.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Allowance {
    Allowed,
    Forbidden,
    Unknown,
}

/// Le droit de fusionner du compte qui répond.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Permission {
    Allowed,
    Denied,
    Unknown,
    /// Seul un contournement administrateur le permettrait : refusé.
    BypassOnly,
}

/// Les contrôles requis et la révision qu'ils ont réellement évaluée.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChecksView {
    pub gate: Gate,
    pub tested_sha: Option<String>,
}

/// Les règles observées de la base.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RulesView {
    /// La révision des règles (protection et ensembles de règles) lue.
    pub revision: String,
    pub squash: Allowance,
    /// File de fusion obligatoire.
    pub queue: Requirement,
    /// Règles lues mais non reconnues, ou politiques non prouvées sûres ([`Unproven::marker`]) :
    /// toujours bloquantes.
    pub unknown: Vec<String>,
}

/// Préfixe des politiques non prouvées dans [`RulesView::unknown`] ; un type de règle GitHub
/// n'a jamais de `:`.
const UNPROVEN_PREFIX: &str = "inser:";

/// Une politique lue sur la forge que le transport ne peut pas prouver sûre : elle est portée par
/// [`RulesView::unknown`] (donc comprise dans la révision des règles) et donne un motif précis.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unproven {
    /// La base doit être à jour avec la tête (contrôles requis stricts) : sans garantie atomique
    /// du serveur, la voie directe est bloquée.
    BaseLock,
    /// On ne sait pas si la base doit être à jour.
    BaseLockUnknown,
    /// La forge supprime la branche source après la fusion.
    SourceDeletion,
    /// On ne sait pas si la forge supprime la branche source.
    SourceDeletionUnknown,
    /// Une fusion automatique est déjà programmée sur la forge.
    AutoMerge,
    /// Ce compte peut contourner les règles, et elles ne sont pas toutes prouvées satisfaites : la
    /// forge pourrait fusionner sans elles.
    BypassPossible,
    /// Les règles du dépôt sont illisibles ou tronquées.
    RulesUnreadable,
    /// GitHub dit que l'offre de ce dépôt n'a pas de règles de branche : aucune ne peut s'appliquer. Rien n'est
    /// bloqué, le récapitulatif le dit.
    PlanWithoutRules,
    /// Un workflow qui n'est pas terminé, dans un dépôt sans règles possibles : un contrôle en cours, même s'il n'a encore
    /// aucune tâche visible.
    PendingWorkflow(String),
    /// Un workflow que GitHub n'a pas pu lancer, dans un dépôt sans règles possibles : un contrôle en échec.
    BrokenWorkflow(String),
    /// Le même quand les règles sont lues et ne l'exigent pas : le récapitulatif le dit, rien n'est bloqué.
    IdleWorkflow(String),
    /// Les exécutions GitHub Actions de la tête ne se lisent pas toutes : un workflow en panne ne se verrait pas. Sans
    /// règles possibles, rien d'autre ne le retiendrait.
    WorkflowsUnknown,
    /// Le même quand les règles sont lues : le récapitulatif le dit, rien n'est bloqué.
    WorkflowsUnread,
    /// Rien n'a tourné sur la tête, mais le dépôt a des workflows.
    WorkflowsNotRun,
    /// Un dépôt sans règles possibles et sans aucune CI, prouvé : aucun contrôle, statut, exécution ni workflow. Le
    /// récapitulatif le dit, et l'absence de contrôle ne bloque plus.
    NoCi,
    /// L'état de fusion calculé par la forge n'est pas « prêt » pour une raison non vérifiable.
    MergeState(String),
}

impl Unproven {
    /// Sa forme dans [`RulesView::unknown`].
    pub fn marker(&self) -> String {
        let name = match self {
            Self::BaseLock => "base-lock",
            Self::BaseLockUnknown => "base-lock-unknown",
            Self::SourceDeletion => "source-deletion",
            Self::SourceDeletionUnknown => "source-deletion-unknown",
            Self::AutoMerge => "auto-merge",
            Self::BypassPossible => "bypass-possible",
            Self::RulesUnreadable => "rules-unreadable",
            Self::PlanWithoutRules => "plan-without-rules",
            Self::WorkflowsUnknown => "workflows-unknown",
            Self::WorkflowsUnread => "workflows-unread",
            Self::WorkflowsNotRun => "workflows-not-run",
            Self::NoCi => "no-ci",
            Self::PendingWorkflow(file) => return format!("{UNPROVEN_PREFIX}pending-workflow:{file}"),
            Self::BrokenWorkflow(file) => return format!("{UNPROVEN_PREFIX}broken-workflow:{file}"),
            Self::IdleWorkflow(file) => return format!("{UNPROVEN_PREFIX}idle-workflow:{file}"),
            Self::MergeState(state) => return format!("{UNPROVEN_PREFIX}merge-state:{state}"),
        };
        format!("{UNPROVEN_PREFIX}{name}")
    }

    /// La politique d'une entrée de [`RulesView::unknown`], si c'en est une.
    pub fn parse(entry: &str) -> Option<Self> {
        let name = entry.strip_prefix(UNPROVEN_PREFIX)?;
        Some(match name {
            "base-lock" => Self::BaseLock,
            "base-lock-unknown" => Self::BaseLockUnknown,
            "source-deletion" => Self::SourceDeletion,
            "source-deletion-unknown" => Self::SourceDeletionUnknown,
            "auto-merge" => Self::AutoMerge,
            "bypass-possible" => Self::BypassPossible,
            "rules-unreadable" => Self::RulesUnreadable,
            "plan-without-rules" => Self::PlanWithoutRules,
            "workflows-unknown" => Self::WorkflowsUnknown,
            "workflows-unread" => Self::WorkflowsUnread,
            "workflows-not-run" => Self::WorkflowsNotRun,
            "no-ci" => Self::NoCi,
            other => {
                let (kind, detail) = other.split_once(':')?;
                match kind {
                    "pending-workflow" => Self::PendingWorkflow(detail.into()),
                    "broken-workflow" => Self::BrokenWorkflow(detail.into()),
                    "idle-workflow" => Self::IdleWorkflow(detail.into()),
                    "merge-state" => Self::MergeState(detail.into()),
                    _ => return None,
                }
            }
        })
    }

    /// Ne bloque rien, mais se dit avant la confirmation et fait partie de l'accord.
    fn said(&self) -> bool {
        matches!(self, Self::PlanWithoutRules | Self::IdleWorkflow(_) | Self::WorkflowsUnread | Self::NoCi)
    }

    /// Le motif de refus (la base est traitée par [`path_for`]).
    fn block(&self) -> Option<Block> {
        Some(match self {
            Self::BaseLock | Self::BaseLockUnknown => return None,
            Self::PlanWithoutRules | Self::IdleWorkflow(_) | Self::WorkflowsUnread | Self::NoCi => return None,
            Self::WorkflowsUnknown => Block::WorkflowsUnknown,
            Self::WorkflowsNotRun => Block::WorkflowsNotRun,
            Self::SourceDeletion => Block::SourceWouldBeDeleted,
            Self::SourceDeletionUnknown => Block::SourceDeletionUnknown,
            Self::AutoMerge => Block::AutoMergeEnabled,
            Self::BypassPossible => Block::BypassPossible,
            Self::RulesUnreadable => Block::RulesUnknown(Vec::new()),
            Self::PendingWorkflow(file) => Block::PendingWorkflow(file.clone()),
            Self::BrokenWorkflow(file) => Block::BrokenWorkflow(file.clone()),
            Self::MergeState(state) => Block::MergeStateUnproven(state.clone()),
        })
    }
}

impl RulesView {
    /// Les politiques non prouvées et les règles non reconnues, séparées.
    fn split(&self) -> (Vec<Unproven>, Vec<String>) {
        let mut unproven = Vec::new();
        let mut unknown = Vec::new();
        for entry in &self.unknown {
            match Unproven::parse(entry) {
                Some(u) => unproven.push(u),
                None => unknown.push(entry.clone()),
            }
        }
        (unproven, unknown)
    }

    /// Ce que le récapitulatif doit dire ([`Unproven::said`]).
    fn notices(&self) -> Vec<Unproven> {
        self.split().0.into_iter().filter(Unproven::said).collect()
    }

    /// Une base à jour est exigée par la politique lue.
    fn base_lock(&self) -> Requirement {
        let (unproven, _) = self.split();
        if unproven.contains(&Unproven::BaseLock) {
            Requirement::Required
        } else if unproven.contains(&Unproven::BaseLockUnknown) {
            Requirement::Unknown
        } else {
            Requirement::NotRequired
        }
    }
}

/// Le message du commit de squash ; `configurable` : la forge et le transport permettent de
/// le choisir. Texte venu de la forge : une donnée, jamais une instruction.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SquashMessage {
    pub title: String,
    pub body: String,
    pub configurable: bool,
}

/// La place de la PR dans la file de fusion.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueueEntry {
    pub head_sha: String,
    pub position: Option<u32>,
}

/// L'état distant de la PR.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemoteState {
    Open,
    Closed,
    /// Fusionnée en `commit` dont les parents sont `parents`.
    Merged { commit: String, parents: Vec<String> },
}

/// Ce qu'une lecture de la forge donne avant une fusion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForgeView {
    pub host: String,
    /// Le compte qui répond maintenant.
    pub account: String,
    pub pr: PrRef,
    pub state: RemoteState,
    pub draft: bool,
    pub head_sha: String,
    /// La branche source : jamais supprimée.
    pub head_ref: String,
    pub source_exists: bool,
    pub base_ref: String,
    pub base_sha: String,
    pub commits: u32,
    pub mergeable: Mergeability,
    pub reviews: Gate,
    /// Résolutions des fils exigées.
    pub threads: Gate,
    pub checks: ChecksView,
    pub rules: RulesView,
    pub permission: Permission,
    pub message: SquashMessage,
    pub queue: Option<QueueEntry>,
    /// Ce qui n'existe que chez GitLab.
    pub lab: Option<LabMerge>,
}

/// Une fusion GitLab : selon la méthode du projet, un commit de fusion s'ajoute au squash.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LabMerge {
    /// Le projet ajoutera deux commits.
    pub adds_merge: bool,
    /// Le commit de fusion créé, s'il n'est pas le squash.
    pub merge_commit: Option<String>,
    /// GitLab nomme lui-même le commit de squash : son parent n'a pas à le prouver.
    pub squash_named: bool,
}

/// Ce que le transport garantit côté serveur.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capabilities {
    /// La fusion échoue si la tête n'est plus celle attendue.
    pub conditional_head: bool,
    /// La fusion échoue si la base n'est plus celle attendue, dans la même opération. Exigée
    /// seulement si la politique impose une base à jour ([`Unproven::BaseLock`]).
    pub atomic_base: bool,
    /// L'inscription en file garantit le squash et la tête attendue.
    pub queue_squash_head: bool,
    /// Le message du squash peut être fourni.
    pub configurable_message: bool,
}

/// Voie de la mutation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SquashPath {
    /// Fusion conditionnelle en squash (tête et base attendues).
    Direct,
    /// Inscription à la file obligatoire, résultat différé.
    Queue,
}

// ---------- motifs ----------

/// Un refus de la forge à une mutation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ForgeRefusal {
    HeadMismatch,
    BaseMismatch,
    SquashNotAllowed,
    RulesChanged,
    QueueRequired,
    NotMergeable,
    Forbidden,
    Other(String),
}

/// Pourquoi une fusion ne part pas ou s'arrête.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Block {
    /// Hôte autre que github.com ou PR mal qualifiée.
    Host,
    Incomplete(String),
    AccountChanged { expected: String, actual: String },
    /// Dépôt, numéro, session ou profil autres que ceux du consentement.
    ScopeChanged,
    NotOpen,
    AlreadyMerged { commit: String },
    AlreadyQueued,
    Draft,
    Conflict,
    MergeabilityUnknown,
    ChecksFailing,
    /// GitHub n'a lancé aucune tâche de ce workflow : aucun contrôle ne le dit.
    BrokenWorkflow(String),
    /// Les exécutions ou les workflows ne se lisent pas tous, et aucune règle ne protège la branche.
    WorkflowsUnknown,
    /// Le dépôt a des workflows, aucun n'a tourné sur cette tête.
    WorkflowsNotRun,
    /// Ce workflow n'est pas terminé sur cette tête.
    PendingWorkflow(String),
    ChecksPending,
    ChecksUnknown,
    /// Les contrôles verts portent sur une autre révision que la tête.
    ChecksOtherRevision { tested: Option<String> },
    ReviewsMissing,
    ReviewsUnknown,
    ThreadsOpen,
    ThreadsUnknown,
    RulesUnknown(Vec<String>),
    SquashForbidden,
    SquashUnknown,
    QueueUnknown,
    /// File obligatoire sans voie qui garantit squash et tête.
    QueueUnsupported,
    /// La forge ne vérifie pas la tête attendue.
    ConditionalMergeUnavailable,
    /// La politique impose une base à jour, que la forge ne fige pas avec la tête : fusion
    /// directe bloquée.
    BaseLockUnavailable,
    /// On ne sait pas si la politique impose une base à jour : fusion directe bloquée.
    BaseLockUnknown,
    /// La forge supprimerait la branche source après la fusion.
    SourceWouldBeDeleted,
    SourceDeletionUnknown,
    /// Une fusion automatique est déjà programmée sur la forge.
    AutoMergeEnabled,
    /// Le compte peut contourner des règles qui ne sont pas toutes satisfaites.
    BypassPossible,
    /// L'état de fusion de la forge n'est pas « prêt » pour une raison non vérifiable.
    MergeStateUnproven(String),
    PermissionDenied,
    PermissionUnknown,
    AdminBypassOnly,
    MessageNotConfigurable,
    /// Le titre du squash est vide.
    MessageInvalid,
    /// Le titre du squash dépasse la borne d'Inser [`TITLE_CHARS`] : refusé, jamais coupé.
    TitleTooLong { chars: usize, max: usize },
    /// Le corps du squash dépasse la borne d'Inser [`BODY_CHARS`].
    BodyTooLong { max: usize },
    HeadChanged { consented: String, current: String },
    /// La tête de la PR a changé entre la lecture du lien (`read`) et le récapitulatif
    /// (`current`) : le lien est à relire, pas le dépôt à mettre en doute.
    LinkHeadMoved { read: String, current: String },
    /// La pointe de la branche cible `base_ref` a bougé depuis le récapitulatif.
    BaseChanged {
        consented: String,
        current: String,
        /// Vide dans un reçu gardé avant que la branche y soit nommée.
        #[serde(default)]
        base_ref: String,
    },
    BaseRefChanged { consented: String, current: String },
    /// Ce que le récapitulatif disait sans bloquer a changé.
    NoticesChanged,
    RulesChanged,
    PathChanged,
    MessageChanged,
    /// Le consentement ne correspond plus à l'aperçu montré.
    FingerprintMismatch,
    /// Une confirmation est déjà en cours pour cette PR.
    Busy,
    /// Un effet incertain attend une relecture.
    MustReconcile,
    Stack(String),
    Unavailable(String),
    Unsupported(String),
    Forge(ForgeRefusal),
}

fn short(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

impl Block {
    /// Le motif lisible, anglais puis français.
    pub fn text(&self) -> String {
        match self {
            Self::Host => tr("Only github.com pull requests can be merged from Inser", "Seules les pull requests de github.com peuvent être fusionnées depuis Inser").into(),
            Self::Incomplete(why) => why.clone(),
            Self::AccountChanged { expected, actual } => tr_format!(
                "GitHub now answers as {actual}, not {expected}. Nothing was sent.",
                "GitHub répond maintenant avec {actual}, pas {expected}. Rien n’a été envoyé."
            ),
            Self::ScopeChanged => tr("This summary belongs to another repository, session or profile", "Ce récapitulatif appartient à un autre dépôt, une autre session ou un autre profil").into(),
            Self::NotOpen => tr("The pull request is closed", "La pull request est fermée").into(),
            Self::AlreadyMerged { commit } => tr_format!("GitHub already shows this pull request merged as {}", "GitHub montre déjà cette pull request fusionnée en {}", short(commit)),
            Self::AlreadyQueued => tr("The pull request is already in the merge queue", "La pull request est déjà dans la file de fusion").into(),
            Self::Draft => tr("The pull request is a draft", "La pull request est un brouillon").into(),
            Self::Conflict => tr("The pull request has merge conflicts", "La pull request a des conflits de fusion").into(),
            Self::MergeabilityUnknown => tr("GitHub has not computed mergeability yet", "GitHub n’a pas encore calculé la fusionnabilité").into(),
            Self::ChecksFailing => tr("A required check failed", "Un contrôle requis a échoué").into(),
            Self::BrokenWorkflow(file) => tr_format!(
                "Workflow {file} failed to start: GitHub ran none of its jobs. Fix this file and push again.",
                "Le workflow {file} n’a pas démarré : GitHub n’a lancé aucune de ses tâches. Corrige ce fichier et pousse de nouveau."
            ),
            Self::WorkflowsUnknown => tr(
                "Inser cannot read every GitHub Actions workflow run of this revision, and no rule protects this branch, so the merge is refused as a precaution. Merge on GitHub instead.",
                "Inser ne peut pas lire toutes les exécutions GitHub Actions de cette révision, et aucune règle ne protège cette branche ; fusion refusée par prudence. Fusionne sur GitHub.",
            ).into(),
            Self::PendingWorkflow(file) => tr_format!(
                "Workflow {file} has not finished on this revision. Wait for it, then review the summary again.",
                "Le workflow {file} n’est pas terminé sur cette révision. Attends sa fin, puis relis le récapitulatif."
            ),
            Self::WorkflowsNotRun => tr(
                "This repository has GitHub Actions workflows, but none ran on this revision",
                "Ce dépôt a des workflows GitHub Actions, mais aucun n’a tourné sur cette révision",
            ).into(),
            Self::ChecksPending => tr("Required checks are still running", "Des contrôles requis sont en cours").into(),
            Self::ChecksUnknown => tr("Required checks are unknown", "Les contrôles requis sont inconnus").into(),
            Self::ChecksOtherRevision { tested } => match tested {
                Some(sha) => tr_format!("Checks passed on {}, not on the current head", "Les contrôles ont réussi sur {}, pas sur la tête courante", short(sha)),
                None => tr("Checks do not say which revision they tested", "Les contrôles ne disent pas quelle révision ils ont testée").into(),
            },
            Self::ReviewsMissing => tr("Required reviews are missing", "Des revues requises manquent").into(),
            Self::ReviewsUnknown => tr("Required reviews are unknown", "Les revues requises sont inconnues").into(),
            Self::ThreadsOpen => tr("Conversations must be resolved first", "Des discussions doivent d’abord être résolues").into(),
            Self::ThreadsUnknown => tr("Conversation resolution is unknown", "La résolution des discussions est inconnue").into(),
            Self::RulesUnknown(rules) if rules.is_empty() => tr(
                "Inser cannot read the branch rules, so the merge is refused as a precaution. Merge on GitHub instead.",
                "Inser ne peut pas lire les règles de la branche ; fusion refusée par prudence. Fusionne sur GitHub.",
            )
            .into(),
            Self::RulesUnknown(rules) => tr_format!("Unknown repository rules: {}", "Règles du dépôt inconnues : {}", rules.join(", ")),
            Self::SquashForbidden => tr("Squash merging is not allowed on this repository. No other method is used.", "Le squash est interdit sur ce dépôt. Aucune autre méthode n’est utilisée.").into(),
            Self::SquashUnknown => tr("Whether squash is allowed is unknown", "On ne sait pas si le squash est permis").into(),
            Self::QueueUnknown => tr("Whether a merge queue is required is unknown", "On ne sait pas si une file de fusion est obligatoire").into(),
            Self::QueueUnsupported => tr("A merge queue is required, but no path guarantees squash on this head", "Une file de fusion est obligatoire, mais aucune voie ne garantit le squash de cette tête").into(),
            Self::ConditionalMergeUnavailable => tr("GitHub cannot be asked to merge only this head", "On ne peut pas demander à GitHub de fusionner seulement cette tête").into(),
            Self::BaseLockUnavailable => tr(
                "This branch must be up to date, and GitHub cannot lock the base together with the head. Merge on GitHub instead.",
                "Cette branche doit être à jour, et GitHub ne peut pas figer la base avec la tête. Fusionne sur GitHub.",
            )
            .into(),
            Self::BaseLockUnknown => tr(
                "Whether this branch must be up to date is unknown, and GitHub cannot lock the base. Merge on GitHub instead.",
                "On ne sait pas si cette branche doit être à jour, et GitHub ne peut pas figer la base. Fusionne sur GitHub.",
            )
            .into(),
            Self::SourceWouldBeDeleted => tr(
                "GitHub deletes the source branch after a merge on this repository. Inser never deletes branches. Merge on GitHub instead.",
                "GitHub supprime la branche source après une fusion sur ce dépôt. Inser ne supprime jamais de branche. Fusionne sur GitHub.",
            )
            .into(),
            Self::SourceDeletionUnknown => tr(
                "Whether GitHub deletes the source branch after the merge is unknown",
                "On ne sait pas si GitHub supprime la branche source après la fusion",
            )
            .into(),
            Self::AutoMergeEnabled => tr(
                "Auto-merge is already enabled on GitHub for this pull request. Inser does not merge it in parallel.",
                "La fusion automatique est déjà activée sur GitHub pour cette pull request. Inser ne la fusionne pas en parallèle.",
            )
            .into(),
            Self::BypassPossible => tr(
                "This account can bypass the branch rules, and they are not all met. Inser never uses a bypass: it merges once every rule is met.",
                "Ce compte peut contourner les règles de la branche, et elles ne sont pas toutes remplies. Inser n’utilise jamais de contournement : la fusion sera possible une fois toutes les règles remplies.",
            )
            .into(),
            Self::MergeStateUnproven(state) if state == "gitlab:train" => tr("This project merges through a train. Use GitLab.", "Ce projet fusionne par train. Va sur GitLab.").into(),
            Self::MergeStateUnproven(state) if state.starts_with("gitlab:") => {
                crate::session_panel::forge::merge_status(state.trim_start_matches("gitlab:")).1.into()
            }
            Self::MergeStateUnproven(state) => tr_format!(
                "GitHub reports this pull request as “{state}”: a requirement Inser cannot verify is not met",
                "GitHub indique cette pull request « {state} » : une exigence qu’Inser ne peut pas vérifier n’est pas remplie"
            ),
            Self::PermissionDenied => tr("This account cannot merge this pull request", "Ce compte ne peut pas fusionner cette pull request").into(),
            Self::PermissionUnknown => tr("Merge permission is unknown", "Le droit de fusionner est inconnu").into(),
            Self::AdminBypassOnly => tr("Only an administrator bypass would allow this merge. Inser never bypasses rules.", "Seul un contournement administrateur permettrait cette fusion. Inser ne contourne jamais les règles.").into(),
            Self::MessageNotConfigurable => tr("The squash message is set by GitHub and cannot be changed here", "Le message du squash est fixé par GitHub et ne peut pas être changé ici").into(),
            Self::MessageInvalid => tr("The squash title is empty", "Le titre du squash est vide").into(),
            Self::TitleTooLong { chars, max } => tr_format!(
                "The squash title has {} characters, over Inser’s limit of {}. Shorten the pull request title.",
                "Le titre du squash compte {} caractères, au-delà de la borne d’Inser ({}). Raccourcis le titre de la pull request.",
                chars,
                max
            ),
            Self::BodyTooLong { max } => tr_format!(
                "The squash message is over Inser’s limit of {} characters. Shorten the pull request description.",
                "Le message du squash dépasse la borne d’Inser ({} caractères). Raccourcis la description de la pull request.",
                max
            ),
            Self::HeadChanged { consented, current } => tr_format!(
                "The head changed from {} to {}. Review the new summary.",
                "La tête est passée de {} à {}. Relis le nouveau récapitulatif.",
                short(consented),
                short(current)
            ),
            Self::LinkHeadMoved { read, current } => tr_format!(
                "The branch head changed since the linked pull request was read ({} → {}); read it again.",
                "La tête de la branche a changé depuis la lecture de la PR liée ({} → {}) ; relis-la.",
                short(read),
                short(current)
            ),
            Self::BaseChanged { consented, current, base_ref } if base_ref.is_empty() => tr_format!(
                "The base moved since the summary ({} → {}); review it again.",
                "La base a avancé depuis le récapitulatif ({} → {}) ; relis-le.",
                short(consented),
                short(current)
            ),
            Self::BaseChanged { consented, current, base_ref } => tr_format!(
                "Branch {base_ref} moved since the summary ({} → {}); review it again.",
                "La branche {base_ref} a avancé depuis le récapitulatif ({} → {}) ; relis-le.",
                short(consented),
                short(current)
            ),
            Self::BaseRefChanged { consented, current } => tr_format!(
                "The target branch changed from {consented} to {current}",
                "La branche cible est passée de {consented} à {current}"
            ),
            Self::NoticesChanged => tr(
                "What the summary said about checks and workflows changed; review it again.",
                "Ce que le récapitulatif disait des contrôles et des workflows a changé ; relis-le.",
            ).into(),
            Self::RulesChanged => tr("Repository rules changed since the summary", "Les règles du dépôt ont changé depuis le récapitulatif").into(),
            Self::PathChanged => tr("The merge path changed (queue or direct) since the summary", "La voie de fusion (file ou directe) a changé depuis le récapitulatif").into(),
            Self::MessageChanged => tr("The squash message set by GitHub changed", "Le message du squash fixé par GitHub a changé").into(),
            Self::FingerprintMismatch => tr("This confirmation does not match the summary shown", "Cette confirmation ne correspond pas au récapitulatif montré").into(),
            Self::Busy => tr("A merge confirmation is already running for this pull request", "Une confirmation de fusion est déjà en cours pour cette pull request").into(),
            Self::MustReconcile => tr("The last merge request has an unknown outcome. Read the pull request again first.", "L’issue de la dernière demande de fusion est inconnue. Relis d’abord la pull request.").into(),
            Self::Unavailable(why) => tr_format!("GitHub could not be read: {why}", "GitHub est illisible : {why}"),
            Self::Stack(why) | Self::Unsupported(why) => why.clone(),
            Self::Forge(refusal) => match refusal {
                ForgeRefusal::HeadMismatch => tr("GitHub refused: the head is no longer the one confirmed", "GitHub refuse : la tête n’est plus celle confirmée").into(),
                ForgeRefusal::BaseMismatch => tr("GitHub refused: the base is no longer the one confirmed", "GitHub refuse : la base n’est plus celle confirmée").into(),
                ForgeRefusal::SquashNotAllowed => tr("GitHub refused squash merging. No other method is used.", "GitHub refuse le squash. Aucune autre méthode n’est utilisée.").into(),
                ForgeRefusal::RulesChanged => tr("GitHub refused: repository rules changed", "GitHub refuse : les règles du dépôt ont changé").into(),
                ForgeRefusal::QueueRequired => tr("GitHub refused: this branch requires the merge queue", "GitHub refuse : cette branche exige la file de fusion").into(),
                ForgeRefusal::NotMergeable => tr("GitHub refused: the pull request is not mergeable", "GitHub refuse : la pull request n’est pas fusionnable").into(),
                ForgeRefusal::Forbidden => tr("GitHub refused: permission denied", "GitHub refuse : droit refusé").into(),
                ForgeRefusal::Other(why) => tr_format!("GitHub refused: {why}", "GitHub refuse : {why}"),
            },
        }
    }
}

// ---------- texte venu de la forge ----------

/// Contrôles et marques bidirectionnelles retirés, lignes conservées, borné.
fn clean_text(text: &str, max: usize, multiline: bool) -> String {
    let out = clean_lines(text, multiline);
    if out.chars().count() > max {
        let mut cut: String = out.chars().take(max).collect();
        cut.push('…');
        cut
    } else {
        out
    }
}

/// Contrôles et marques bidirectionnelles retirés, lignes jointes, jamais coupé.
fn clean_lines(text: &str, multiline: bool) -> String {
    let mut out = String::new();
    for (n, line) in text.lines().enumerate() {
        if n > 0 {
            out.push(if multiline { '\n' } else { ' ' });
        }
        out.extend(line.chars().filter(|c| clean_char(*c)));
    }
    out.trim().to_string()
}

impl SquashMessage {
    /// Le message nettoyé : titre sur une ligne et jamais coupé, corps borné.
    pub fn cleaned(&self) -> Self {
        Self {
            title: clean_lines(&self.title, false),
            body: clean_text(&self.body, BODY_CHARS, true),
            configurable: self.configurable,
        }
    }

    /// Les motifs qui interdisent d'envoyer ce message tel quel.
    fn refusals(&self) -> Vec<Block> {
        let mut out = Vec::new();
        let chars = self.title.chars().count();
        if self.title.trim().is_empty() {
            out.push(Block::MessageInvalid);
        } else if chars > TITLE_CHARS {
            out.push(Block::TitleTooLong { chars, max: TITLE_CHARS });
        }
        if self.body.chars().count() > BODY_CHARS {
            out.push(Block::BodyTooLong { max: BODY_CHARS });
        }
        out
    }
}

impl ForgeView {
    /// Une lecture cohérente : révisions complètes, références non vides ; textes nettoyés.
    pub fn checked(mut self) -> Result<Self, Block> {
        let refs_ok = !self.head_ref.trim().is_empty() && !self.base_ref.trim().is_empty();
        if !full_sha(&self.head_sha) || !full_sha(&self.base_sha) || !refs_ok || self.rules.revision.trim().is_empty() {
            return Err(Block::Incomplete(tr(
                "GitHub returned an incomplete pull request. Read it again.",
                "GitHub a rendu une pull request incomplète. Relis-la.",
            ).into()));
        }
        self.head_sha = self.head_sha.to_ascii_lowercase();
        self.base_sha = self.base_sha.to_ascii_lowercase();
        self.head_ref = clean_text(&self.head_ref, 255, false);
        self.base_ref = clean_text(&self.base_ref, 255, false);
        self.message = self.message.cleaned();
        self.rules.unknown = self.rules.unknown.iter().map(|r| clean_text(r, 120, false)).collect();
        Ok(self)
    }
}

// ---------- aperçu et consentement ----------

/// Le consentement d'un aperçu : tout ce qui a été montré et confirmé, et son empreinte.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SquashConsent {
    pub scope: SquashScope,
    pub base_ref: String,
    pub base_sha: String,
    pub head_sha: String,
    pub head_ref: String,
    pub commits: u32,
    pub rules_revision: String,
    pub strategy: String,
    pub path: SquashPath,
    pub message: SquashMessage,
    /// Deux commits seront ajoutés, et c'est ce qui a été montré.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub adds_merge: bool,
    /// Ce que le récapitulatif a dit sans bloquer, sous la forme de [`Unproven::marker`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notices: Vec<String>,
    pub fingerprint: String,
}

impl SquashConsent {
    fn digest(&self) -> String {
        let mut fields = serde_json::json!([
            self.scope, self.base_ref, self.base_sha, self.head_sha, self.head_ref, self.commits,
            self.rules_revision, self.strategy, self.path, self.message,
        ]);
        // Ajoutés seulement quand ils comptent : l'empreinte d'un accord ordinaire reste celle d'avant.
        if let Some(list) = fields.as_array_mut() {
            list.extend(self.adds_merge.then(|| true.into()));
            list.extend((!self.notices.is_empty()).then(|| serde_json::json!(self.notices)));
        }
        let bytes = serde_json::to_vec(&fields).unwrap_or_default();
        data_encoding::HEXLOWER.encode(ring::digest::digest(&ring::digest::SHA256, &bytes).as_ref())
    }

    /// Ce que le récapitulatif doit dire avant la confirmation.
    pub fn said(&self) -> Vec<Unproven> {
        self.notices.iter().filter_map(|n| Unproven::parse(n)).collect()
    }

    /// L'empreinte correspond aux valeurs gardées (aucune n'a été modifiée après l'aperçu).
    pub fn intact(&self) -> bool {
        self.strategy == STRATEGY && self.fingerprint == self.digest()
    }
}

/// La voie imposée par les règles, si le transport la garantit.
pub fn path_for(view: &ForgeView, caps: &Capabilities) -> Result<SquashPath, Block> {
    match view.rules.queue {
        Requirement::Unknown => Err(Block::QueueUnknown),
        Requirement::Required if caps.queue_squash_head => Ok(SquashPath::Queue),
        Requirement::Required => Err(Block::QueueUnsupported),
        Requirement::NotRequired if !caps.conditional_head => Err(Block::ConditionalMergeUnavailable),
        // La condition sur la tête ne fige pas la base : si la politique exige une base à jour
        // sans garantie serveur, bloquer.
        Requirement::NotRequired if caps.atomic_base => Ok(SquashPath::Direct),
        Requirement::NotRequired => match view.rules.base_lock() {
            Requirement::NotRequired => Ok(SquashPath::Direct),
            Requirement::Required => Err(Block::BaseLockUnavailable),
            Requirement::Unknown => Err(Block::BaseLockUnknown),
        },
    }
}

/// Toutes les conditions de la forge, dans l'ordre de lecture ; vide : admissible.
pub fn admissibility(view: &ForgeView, caps: &Capabilities) -> Vec<Block> {
    let mut out = Vec::new();
    match &view.state {
        RemoteState::Open => {}
        RemoteState::Closed => out.push(Block::NotOpen),
        RemoteState::Merged { commit, .. } => out.push(Block::AlreadyMerged { commit: commit.clone() }),
    }
    if view.queue.is_some() {
        out.push(Block::AlreadyQueued);
    }
    if view.draft {
        out.push(Block::Draft);
    }
    if view.commits == 0 {
        out.push(Block::Incomplete(tr("The pull request has no commit", "La pull request n’a aucun commit").into()));
    }
    match view.mergeable {
        Mergeability::Mergeable => {}
        Mergeability::Conflicting => out.push(Block::Conflict),
        Mergeability::Unknown => out.push(Block::MergeabilityUnknown),
    }
    let (unproven, unknown) = view.rules.split();
    match view.checks.gate {
        Gate::Satisfied if view.checks.tested_sha.as_deref().is_some_and(|t| t.eq_ignore_ascii_case(&view.head_sha)) => {}
        Gate::Satisfied => out.push(Block::ChecksOtherRevision { tested: view.checks.tested_sha.clone() }),
        Gate::Blocked => out.push(Block::ChecksFailing),
        Gate::Pending => out.push(Block::ChecksPending),
        Gate::Unknown if unproven.contains(&Unproven::NoCi) => {}
        Gate::Unknown => out.push(Block::ChecksUnknown),
    }
    match view.reviews {
        Gate::Satisfied => {}
        Gate::Blocked | Gate::Pending => out.push(Block::ReviewsMissing),
        Gate::Unknown => out.push(Block::ReviewsUnknown),
    }
    match view.threads {
        Gate::Satisfied => {}
        Gate::Blocked | Gate::Pending => out.push(Block::ThreadsOpen),
        Gate::Unknown => out.push(Block::ThreadsUnknown),
    }
    if !unknown.is_empty() {
        out.push(Block::RulesUnknown(unknown));
    }
    for block in unproven.iter().filter_map(Unproven::block) {
        if !out.contains(&block) {
            out.push(block);
        }
    }
    match view.rules.squash {
        Allowance::Allowed => {}
        Allowance::Forbidden => out.push(Block::SquashForbidden),
        Allowance::Unknown => out.push(Block::SquashUnknown),
    }
    match view.permission {
        Permission::Allowed => {}
        Permission::Denied => out.push(Block::PermissionDenied),
        Permission::Unknown => out.push(Block::PermissionUnknown),
        Permission::BypassOnly => out.push(Block::AdminBypassOnly),
    }
    if let Err(block) = path_for(view, caps) {
        out.push(block);
    }
    out
}

/// Le message est configurable si la forge et le transport le permettent tous deux.
pub fn message_configurable(view: &ForgeView, caps: &Capabilities) -> bool {
    view.message.configurable && caps.configurable_message
}

/// L'aperçu : un consentement si tout est admissible pour `scope`, sinon tous les motifs.
/// `message` : le message relu et modifié, seulement s'il est configurable.
pub fn preview(scope: &SquashScope, view: &ForgeView, caps: &Capabilities, message: Option<&SquashMessage>) -> Result<SquashConsent, Vec<Block>> {
    let view = view.clone().checked().map_err(|b| vec![b])?;
    let mut blocks = scope_blocks(scope, &view);
    blocks.extend(admissibility(&view, caps));
    let configurable = message_configurable(&view, caps);
    let message = match message {
        Some(_) if !configurable => {
            blocks.push(Block::MessageNotConfigurable);
            view.message.clone()
        }
        Some(m) => SquashMessage { configurable: true, ..m.cleaned() },
        None => SquashMessage { configurable, ..view.message.clone() },
    };
    blocks.extend(message.refusals());
    if !blocks.is_empty() {
        return Err(blocks);
    }
    let path = path_for(&view, caps).map_err(|b| vec![b])?;
    let mut consent = SquashConsent {
        scope: scope.clone(),
        base_ref: view.base_ref.clone(),
        base_sha: view.base_sha.clone(),
        head_sha: view.head_sha.clone(),
        head_ref: view.head_ref.clone(),
        commits: view.commits,
        rules_revision: view.rules.revision.clone(),
        strategy: STRATEGY.into(),
        path,
        message,
        adds_merge: view.lab.as_ref().is_some_and(|l| l.adds_merge),
        notices: view.rules.notices().iter().map(Unproven::marker).collect(),
        fingerprint: String::new(),
    };
    consent.fingerprint = consent.digest();
    Ok(consent)
}

/// Hôte, dépôt, numéro et compte de la lecture face à la portée.
fn scope_blocks(scope: &SquashScope, view: &ForgeView) -> Vec<Block> {
    let mut out = Vec::new();
    if view.host != scope.pr.host || !scope.pr.is_valid() {
        out.push(Block::Host);
    } else if !view.pr.same(&scope.pr) {
        out.push(Block::ScopeChanged);
    }
    if !view.account.eq_ignore_ascii_case(&scope.account) {
        out.push(Block::AccountChanged { expected: scope.account.clone(), actual: view.account.clone() });
    }
    out
}

/// Ce qui a changé entre le consentement et une nouvelle lecture faite pour `scope`.
pub fn drift(consent: &SquashConsent, scope: &SquashScope, view: &ForgeView, caps: &Capabilities) -> Vec<Block> {
    let mut out = Vec::new();
    if !consent.intact() {
        out.push(Block::FingerprintMismatch);
    }
    if consent.scope.key() != scope.key() || consent.scope.session != scope.session || consent.scope.profile != scope.profile {
        out.push(Block::ScopeChanged);
    }
    out.extend(scope_blocks(&consent.scope, view));
    // Une autre tête change aussi le nombre de commits et le message proposé par GitHub : un seul
    // motif, le vrai.
    let head_moved = !consent.head_sha.eq_ignore_ascii_case(&view.head_sha);
    if consent.head_ref != view.head_ref || (!head_moved && consent.commits != view.commits) {
        out.push(Block::Unsupported(tr(
            "The source branch of the pull request changed since the summary; review it again.",
            "La branche source de la pull request a changé depuis le récapitulatif ; relis-le.",
        ).into()));
    }
    if head_moved {
        out.push(Block::HeadChanged { consented: consent.head_sha.clone(), current: view.head_sha.clone() });
    }
    if consent.base_ref != view.base_ref {
        out.push(Block::BaseRefChanged { consented: consent.base_ref.clone(), current: view.base_ref.clone() });
    }
    if !consent.base_sha.eq_ignore_ascii_case(&view.base_sha) {
        out.push(Block::BaseChanged { consented: consent.base_sha.clone(), current: view.base_sha.clone(), base_ref: consent.base_ref.clone() });
    }
    if consent.rules_revision != view.rules.revision {
        out.push(Block::RulesChanged);
    } else if !head_moved && consent.said() != view.rules.notices() {
        // Un run n'entre pas dans la révision des règles : l'avertissement paru depuis n'a pas été lu.
        out.push(Block::NoticesChanged);
    }
    if path_for(view, caps).is_ok_and(|p| p != consent.path) {
        out.push(Block::PathChanged);
    }
    if !head_moved && !consent.message.configurable && (consent.message.title != view.message.title || consent.message.body != view.message.body) {
        out.push(Block::MessageChanged);
    }
    out
}

/// Le récapitulatif `consent` appartient à la PR liée telle que la fiche l'a lue (`snapshot`) :
/// même PR, même compte, ouverte, pas en brouillon, mêmes branches et même tête. La lecture du
/// lien doit être complète (elle donne la base enregistrée par la PR).
///
/// Les deux révisions de base ne se comparent pas : le lien garde le `base.sha` de la PR, que
/// GitHub fige quand la cible avance, et le consentement la pointe de la cible relue pour le
/// récapitulatif. Cette pointe est revérifiée avant l'envoi ([`drift`], puis la garde relue
/// juste avant l'écriture du transport) : une cible qui avance après le récapitulatif arrête
/// la fusion avec [`Block::BaseChanged`], et un nouveau récapitulatif est exigé.
pub fn summary_matches_link(snapshot: &PrSnapshot, consent: &SquashConsent) -> bool {
    summary_link_blocks(snapshot, consent).is_empty()
}

/// Pourquoi le récapitulatif `consent` n'appartient pas au lien lu (`snapshot`) ; vide : il lui
/// appartient ([`summary_matches_link`]).
///
/// L'identité (PR, compte, état, branches, lecture complète) passe d'abord et garde son refus
/// [`Block::ScopeChanged`]. Seule une tête différente sur la même PR donne
/// [`Block::LinkHeadMoved`] : la tête a changé depuis la lecture du lien (commits ajoutés ou
/// retour forcé à un commit antérieur), à relire.
pub fn summary_link_blocks(snapshot: &PrSnapshot, consent: &SquashConsent) -> Vec<Block> {
    let same_pr = snapshot.pr.same(&consent.scope.pr)
        && snapshot.account.eq_ignore_ascii_case(&consent.scope.account)
        && snapshot.state.eq_ignore_ascii_case("open")
        && !snapshot.is_draft
        && snapshot.base_ref == consent.base_ref
        && snapshot.head_ref == consent.head_ref
        && snapshot.base_sha.is_some();
    if !same_pr {
        return vec![Block::ScopeChanged];
    }
    if snapshot.head_sha != consent.head_sha {
        return vec![Block::LinkHeadMoved { read: snapshot.head_sha.clone(), current: consent.head_sha.clone() }];
    }
    Vec::new()
}

/// Pourquoi la lecture de la forge `view`, faite pour un récapitulatif que la forge a refusé,
/// ne porte pas la PR liée telle que la fiche l'a lue (`snapshot`) ; vide : elle la porte.
///
/// Sans récapitulatif, [`summary_link_blocks`] ne s'applique pas ; or un refus de la forge
/// (contrôles inconnus sur une tête encore sans statut, par exemple) ne doit pas masquer que la
/// tête a changé depuis la lecture du lien. L'identité (PR, branches, lecture complète) garde son
/// refus [`Block::ScopeChanged`] ; une tête différente donne [`Block::LinkHeadMoved`]. L'état, le
/// brouillon et le compte ont déjà leurs motifs dans le refus de la forge ([`preview`]).
pub fn observed_link_blocks(snapshot: &PrSnapshot, view: &ForgeView) -> Vec<Block> {
    let same_pr = snapshot.pr.same(&view.pr)
        && snapshot.base_ref == view.base_ref
        && snapshot.head_ref == view.head_ref
        && snapshot.base_sha.is_some();
    if !same_pr {
        return vec![Block::ScopeChanged];
    }
    if !snapshot.head_sha.eq_ignore_ascii_case(&view.head_sha) {
        return vec![Block::LinkHeadMoved { read: snapshot.head_sha.clone(), current: view.head_sha.clone() }];
    }
    Vec::new()
}

/// Les motifs du lien d'abord, puis ceux du refus `blocks`, sans doublon : le motif qui dit
/// quoi faire (relire le lien) prime, les refus de la forge restent affichés.
pub fn link_blocks_first(link: Vec<Block>, blocks: Vec<Block>) -> Vec<Block> {
    let mut out = link;
    for block in blocks {
        if !out.contains(&block) {
            out.push(block);
        }
    }
    out
}

// ---------- transport ----------

/// Une demande de fusion directe : squash seulement, tête et base attendues, aucune option de
/// contournement ni de suppression de branche. GitHub ne reçoit que la tête (`sha`) : la base
/// attendue est vérifiée par la garde relue juste avant ([`github::merge_body`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct MergeRequest {
    pub pr: PrRef,
    pub account: String,
    pub expected_head_sha: String,
    pub expected_base_sha: String,
    pub merge_method: &'static str,
    /// Absents si le message n'est pas configurable : celui de la forge s'applique.
    pub commit_title: Option<String>,
    pub commit_message: Option<String>,
    pub rules_revision: String,
    pub fingerprint: String,
}

/// Une inscription à la file obligatoire : squash et tête attendue garantis par la forge.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct QueueRequest {
    pub pr: PrRef,
    pub account: String,
    pub expected_head_sha: String,
    pub expected_base_sha: String,
    pub merge_method: &'static str,
    pub rules_revision: String,
    pub fingerprint: String,
}

/// La réponse à une fusion directe.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MergeReply {
    Merged { commit: String },
    /// Acceptée sans commit encore : attente.
    Accepted,
    Refused(ForgeRefusal),
}

/// La réponse à une inscription en file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QueueReply {
    Queued { position: Option<u32> },
    Refused(ForgeRefusal),
}

/// Pourquoi un appel n'a rien donné.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForgeError {
    /// Rien n'est parti (lecture ou transport indisponible).
    Unavailable(String),
    /// Refus d'authentification ou de droit, réponse certaine.
    Forbidden(String),
    /// Le transport refuse localement, rien n'est parti.
    Unsupported(String),
    /// La demande est partie, la réponse est perdue : effet incertain.
    Lost(String),
}

impl ForgeError {
    /// Le motif, tel qu'il est montré.
    pub fn reason(&self) -> &str {
        match self {
            Self::Unavailable(why) | Self::Forbidden(why) | Self::Unsupported(why) | Self::Lost(why) => why,
        }
    }
}

// ---------- relecture légère de la tête (US66) ----------

/// Ce que rend la relecture légère d'une PR pendant qu'un récapitulatif est ouvert : sa tête,
/// et de quoi vérifier que la PR est encore celle du récapitulatif. L'identité (dépôt, numéro)
/// est vérifiée par le transport.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeadRead {
    pub head_sha: String,
    pub head_ref: String,
    pub base_ref: String,
    pub open: bool,
    pub draft: bool,
    /// L'attente que GitHub a demandée avec cette réponse (dernier crédit épuisé), en
    /// millisecondes comptées à la réception.
    pub wait_ms: Option<u64>,
}

/// Une relecture légère sans réponse exploitable : son motif, et l'attente que GitHub a
/// demandée (quota), en millisecondes comptées à la réception.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeadReadError {
    pub error: ForgeError,
    pub wait_ms: Option<u64>,
}

impl From<ForgeError> for HeadReadError {
    fn from(error: ForgeError) -> Self {
        Self { error, wait_ms: None }
    }
}

/// Lecture et mutations de fusion, injectées.
#[async_trait]
pub trait SquashForge: Send + Sync {
    fn capabilities(&self) -> Capabilities;
    async fn observe(&self, scope: &SquashScope) -> Result<ForgeView, ForgeError>;

    /// L'aperçu transmet les identités lues même si le récapitulatif est ensuite refusé.
    async fn observe_with(&self, scope: &SquashScope, observations: crate::Sink<ForgeObservation>) -> Result<ForgeView, ForgeError> {
        let view = self.observe(scope).await?;
        let known = if scope.pr.kind() == ForgeKind::GitHub { super::valid_login(&view.account) } else { scope.pr.kind().valid_login(&view.account) };
        if view.host == scope.pr.host && view.pr.same(&scope.pr) && known {
            observations(ForgeObservation::Account(view.account.clone()));
            if full_sha(&view.head_sha) {
                observations(ForgeObservation::Head(view.pr.clone(), view.account.clone(), view.head_sha.clone()));
            }
        }
        Ok(view)
    }

    async fn merge_squash(&self, request: &MergeRequest) -> Result<MergeReply, ForgeError>;
    async fn enqueue_squash(&self, request: &QueueRequest) -> Result<QueueReply, ForgeError>;

    /// La fusion directe d'un consentement, appelée par [`execute`] après sa relecture. Un
    /// transport réel la surcharge pour exiger l'accord exact et relire sa propre garde juste
    /// avant l'unique écriture ([`GhSquashForge`]) ; par défaut : [`merge_request`].
    async fn merge_consented(&self, scope: &SquashScope, consent: &SquashConsent) -> Result<MergeReply, ForgeError> {
        let _ = scope;
        self.merge_squash(&merge_request(consent)).await
    }

    /// L'inscription en file d'un consentement ; par défaut : [`queue_request`].
    async fn enqueue_consented(&self, scope: &SquashScope, consent: &SquashConsent) -> Result<QueueReply, ForgeError> {
        let _ = scope;
        self.enqueue_squash(&queue_request(consent)).await
    }

    /// US66 · Relit la tête de la PR de `scope` en une seule lecture, sans rien écrire, pendant
    /// qu'un récapitulatif est ouvert. Ce n'est pas [`Self::observe`] : rien d'autre n'est lu.
    /// Par défaut le transport ne sait pas le faire et ne lit rien.
    async fn read_head(&self, scope: &SquashScope) -> Result<HeadRead, HeadReadError> {
        let _ = scope;
        Err(ForgeError::Unsupported(tr("This transport cannot check the head alone", "Ce transport ne sait pas relire la tête seule").into()).into())
    }
}

/// Pourquoi la fusion depuis Inser est indisponible tant que le transport de production n'est
/// pas rattaché à la PR liée du profil (lectures possibles, aucune écriture).
pub fn production_refusal() -> String {
    github::unlinked_refusal()
}

/// Le double de recette est demandé : feature `automation`, `INSER_HARNESS=mock` et
/// `INSER_RECETTE_SQUASH=us17`, tous trois.
pub fn recette_requested_with(automation: bool, harness: Option<&str>, recette: Option<&str>) -> bool {
    automation && harness == Some("mock") && recette == Some(RECETTE_VALUE)
}

pub fn recette_requested() -> bool {
    recette_requested_with(
        cfg!(feature = "automation"),
        std::env::var("INSER_HARNESS").ok().as_deref(),
        std::env::var(RECETTE_ENV).ok().as_deref(),
    )
}

/// Le transport à utiliser : le double de recette seulement s'il est demandé, sinon celui de
/// production, sans lien : il lit GitHub mais n'écrit jamais ([`production_refusal`]). Le double
/// D33 de lecture (`INSER_MOCK_FORGE=review`) n'est pas concerné.
pub fn squash_forge() -> Arc<dyn SquashForge> {
    #[cfg(feature = "automation")]
    if recette_requested() {
        return Arc::new(recette::RecetteForge::three_commits());
    }
    Arc::new(GhSquashForge::local(None))
}

/// Le transport rattaché à la PR liée du profil (US11, lecture fraîche) : seul il peut écrire,
/// et seulement pour cette PR, ce compte et cette branche source, sur un profil réel.
pub fn squash_forge_for(link: &super::super::pr_link::ActiveLink) -> Arc<dyn SquashForge> {
    #[cfg(feature = "automation")]
    if recette_requested() {
        let scenario = std::env::var("INSER_RECETTE_SQUASH_SCENARIO").unwrap_or_default();
        let demo = if scenario == "queue" {
            recette::RecetteForge::with_queue()
        } else {
            recette::RecetteForge::three_commits()
        };
        demo.with(|w| match scenario.as_str() {
            "lost" => w.faults.lose_reply = Some(recette::Loss::AfterEffect),
            "moved" => w.faults.move_base_after_observe = true,
            "forbidden" => w.forbid_squash(),
            _ => {}
        });
        return Arc::new(demo);
    }
    Arc::new(GhSquashForge::local(LinkedPr::from_active(link)))
}

// ---------- progression d'une confirmation ----------

/// Relectures au plus après une fusion annoncée par GitHub que la PR ne montre pas encore
/// (cohérence différée). Chaque relecture complète prend déjà plusieurs secondes : elles
/// s'enchaînent sans attente ajoutée, puis l'issue reste « à vérifier ».
pub const CONFIRM_READS: usize = 3;

/// Où en est une confirmation, vue du transport : l'interface la montre pendant l'attente.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum SendPhase {
    /// Relectures avant l'envoi : rien n'est parti.
    #[default]
    Checking,
    /// La fusion est demandée au transport (sa garde relue juste avant, puis l'écriture).
    Sending,
    /// GitHub a accepté la fusion ; seule la relecture dira « fusionnée ».
    Accepted { commit: Option<String> },
}

/// Un transport qui signale la progression d'une fusion directe, sans rien changer à ses appels
/// ni à ses réponses.
pub struct PhasedForge {
    inner: Arc<dyn SquashForge>,
    report: Box<dyn Fn(SendPhase) + Send + Sync>,
}

impl PhasedForge {
    pub fn new(inner: Arc<dyn SquashForge>, report: impl Fn(SendPhase) + Send + Sync + 'static) -> Self {
        Self { inner, report: Box::new(report) }
    }
}

#[async_trait]
impl SquashForge for PhasedForge {
    fn capabilities(&self) -> Capabilities {
        self.inner.capabilities()
    }

    async fn observe(&self, scope: &SquashScope) -> Result<ForgeView, ForgeError> {
        self.inner.observe(scope).await
    }

    async fn merge_squash(&self, request: &MergeRequest) -> Result<MergeReply, ForgeError> {
        self.inner.merge_squash(request).await
    }

    async fn enqueue_squash(&self, request: &QueueRequest) -> Result<QueueReply, ForgeError> {
        self.inner.enqueue_squash(request).await
    }

    async fn merge_consented(&self, scope: &SquashScope, consent: &SquashConsent) -> Result<MergeReply, ForgeError> {
        (self.report)(SendPhase::Sending);
        let reply = self.inner.merge_consented(scope, consent).await;
        match &reply {
            Ok(MergeReply::Merged { commit }) => (self.report)(SendPhase::Accepted { commit: Some(commit.clone()) }),
            Ok(MergeReply::Accepted) => (self.report)(SendPhase::Accepted { commit: None }),
            Ok(MergeReply::Refused(_)) | Err(_) => {}
        }
        reply
    }

    async fn enqueue_consented(&self, scope: &SquashScope, consent: &SquashConsent) -> Result<QueueReply, ForgeError> {
        self.inner.enqueue_consented(scope, consent).await
    }

    async fn read_head(&self, scope: &SquashScope) -> Result<HeadRead, HeadReadError> {
        self.inner.read_head(scope).await
    }
}

/// Un transport qui garde sa dernière lecture de la forge, sans rien changer à ses appels ni à
/// ses réponses : un refus de récapitulatif peut ainsi être rapproché de la lecture du lien
/// ([`observed_link_blocks`]) sans relire GitHub.
pub struct ObservingForge {
    observations: Option<crate::Sink<ForgeObservation>>,
    inner: Arc<dyn SquashForge>,
    seen: std::sync::Mutex<Option<ForgeView>>,
}

impl ObservingForge {
    pub fn new(inner: Arc<dyn SquashForge>) -> Self {
        Self { inner, seen: std::sync::Mutex::new(None), observations: None }
    }

    pub fn with_observations(inner: Arc<dyn SquashForge>, observations: crate::Sink<ForgeObservation>) -> Self {
        Self { observations: Some(observations), ..Self::new(inner) }
    }

    /// La dernière lecture réussie ; `None` : aucune lecture n'a abouti.
    pub fn last_view(&self) -> Option<ForgeView> {
        self.seen.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

#[async_trait]
impl SquashForge for ObservingForge {
    fn capabilities(&self) -> Capabilities {
        self.inner.capabilities()
    }

    async fn observe(&self, scope: &SquashScope) -> Result<ForgeView, ForgeError> {
        let view = match &self.observations {
            Some(sink) => self.inner.observe_with(scope, sink.clone()).await,
            None => self.inner.observe(scope).await,
        };
        *self.seen.lock().unwrap_or_else(|e| e.into_inner()) = view.as_ref().ok().cloned();
        view
    }

    async fn merge_squash(&self, request: &MergeRequest) -> Result<MergeReply, ForgeError> {
        self.inner.merge_squash(request).await
    }

    async fn enqueue_squash(&self, request: &QueueRequest) -> Result<QueueReply, ForgeError> {
        self.inner.enqueue_squash(request).await
    }

    async fn merge_consented(&self, scope: &SquashScope, consent: &SquashConsent) -> Result<MergeReply, ForgeError> {
        self.inner.merge_consented(scope, consent).await
    }

    async fn enqueue_consented(&self, scope: &SquashScope, consent: &SquashConsent) -> Result<QueueReply, ForgeError> {
        self.inner.enqueue_consented(scope, consent).await
    }

    async fn read_head(&self, scope: &SquashScope) -> Result<HeadRead, HeadReadError> {
        self.inner.read_head(scope).await
    }
}

// ---------- résultat ----------

/// Le reçu d'une fusion confirmée par relecture ; consommé par US18 (pile de PR).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SquashReceipt {
    pub pr: PrRef,
    pub account: String,
    pub base_ref: String,
    /// La base réelle sous le commit de squash (son unique parent) : la base consentie, sauf si
    /// elle a avancé après la dernière relecture, sans politique de base à jour.
    pub base_sha_before: String,
    pub head_sha: String,
    /// Le commit de squash, créé sur la base.
    pub merged_commit: String,
    /// Le commit de fusion que GitLab ajoute, selon la méthode du projet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merge_commit: Option<String>,
    pub path: SquashPath,
    pub source_ref: String,
    /// La branche source existe encore à la relecture.
    pub source_kept: bool,
    pub at_ms: i64,
}

/// L'issue d'une confirmation ou d'une relecture. Seul `Merged` dit « fusionnée ».
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SquashResult {
    /// Fusionnée, confirmée par relecture distante.
    Merged(SquashReceipt),
    /// Inscrite à la file : résultat différé.
    Queued { head_sha: String, position: Option<u32>, at_ms: i64 },
    /// Acceptée sans commit connu : attente, relire.
    Pending { reason: String },
    /// Rien n'a été fait : motifs.
    Refused(Vec<Block>),
    /// Effet incertain : relire avant toute autre action.
    ToVerify { reason: String },
    /// Relue après un effet incertain : rien n'a été fusionné ni mis en file.
    NotApplied,
}

impl SquashResult {
    pub fn merged(&self) -> bool {
        matches!(self, Self::Merged(_))
    }

    /// Une relecture est nécessaire avant toute autre mutation.
    pub fn unsettled(&self) -> bool {
        matches!(self, Self::Queued { .. } | Self::Pending { .. } | Self::ToVerify { .. })
    }
}

/// La demande directe d'un consentement : squash, tête et base consenties, message s'il est
/// configurable.
pub fn merge_request(consent: &SquashConsent) -> MergeRequest {
    let configurable = consent.message.configurable;
    MergeRequest {
        pr: consent.scope.pr.clone(),
        account: consent.scope.account.clone(),
        expected_head_sha: consent.head_sha.clone(),
        expected_base_sha: consent.base_sha.clone(),
        merge_method: STRATEGY,
        commit_title: configurable.then(|| consent.message.title.clone()),
        commit_message: configurable.then(|| consent.message.body.clone()),
        rules_revision: consent.rules_revision.clone(),
        fingerprint: consent.fingerprint.clone(),
    }
}

/// L'inscription en file d'un consentement.
pub fn queue_request(consent: &SquashConsent) -> QueueRequest {
    QueueRequest {
        pr: consent.scope.pr.clone(),
        account: consent.scope.account.clone(),
        expected_head_sha: consent.head_sha.clone(),
        expected_base_sha: consent.base_sha.clone(),
        merge_method: STRATEGY,
        rules_revision: consent.rules_revision.clone(),
        fingerprint: consent.fingerprint.clone(),
    }
}

fn read_error(error: ForgeError) -> Block {
    match error {
        ForgeError::Unavailable(why) | ForgeError::Lost(why) => Block::Unavailable(why),
        ForgeError::Forbidden(why) => Block::Unavailable(why),
        ForgeError::Unsupported(why) => Block::Unsupported(why),
    }
}

/// Une erreur après l'envoi d'une mutation : seule une perte rend l'effet incertain.
fn after_send(error: ForgeError) -> SquashResult {
    match error {
        ForgeError::Unsupported(why) => SquashResult::Refused(vec![Block::Unsupported(why)]),
        ForgeError::Forbidden(_) => SquashResult::Refused(vec![Block::Forge(ForgeRefusal::Forbidden)]),
        ForgeError::Unavailable(why) => SquashResult::Refused(vec![Block::Unavailable(why)]),
        ForgeError::Lost(why) => SquashResult::ToVerify {
            reason: tr_format!(
                "GitHub did not answer ({why}). Read the pull request again before any other action.",
                "GitHub n’a pas répondu ({why}). Relis la pull request avant toute autre action."
            ),
        },
    }
}

fn to_verify(reason: &str) -> SquashResult {
    SquashResult::ToVerify { reason: reason.into() }
}

/// Ce que montre une relecture faite pour `consent`. `expected` : le commit annoncé par la
/// forge en réponse à la mutation, s'il y en a un.
fn settle(view: ForgeView, consent: &SquashConsent, expected: Option<&str>, now_ms: i64) -> SquashResult {
    let Ok(view) = view.checked() else {
        return to_verify(tr("GitHub returned an incomplete pull request", "GitHub a rendu une pull request incomplète"));
    };
    if let Some(block) = scope_blocks(&consent.scope, &view).into_iter().next() {
        return SquashResult::ToVerify { reason: block.text() };
    }
    let same_head = view.head_sha.eq_ignore_ascii_case(&consent.head_sha);
    match &view.state {
        RemoteState::Merged { commit, parents } => {
            if expected.is_some_and(|e| !e.eq_ignore_ascii_case(commit)) {
                return to_verify(tr("GitHub shows another merge commit than the one announced", "GitHub montre un autre commit de fusion que celui annoncé"));
            }
            if !same_head {
                return to_verify(tr("The pull request was merged at another head", "La pull request a été fusionnée sur une autre tête"));
            }
            if parents.len() != 1 || !full_sha(&parents[0]) {
                return to_verify(tr("The merge is not a single squash commit", "La fusion n’est pas un unique commit de squash"));
            }
            if view.base_ref != consent.base_ref {
                return to_verify(tr("The pull request was merged into another branch", "La pull request a été fusionnée dans une autre branche"));
            }
            // Sans commit annoncé en voie directe, un seul parent ne prouve pas le squash : la
            // pointe d'un rebase par un tiers n'a aussi qu'un parent (l'avant-dernier commit
            // rebasé). Seuls prouvent un commit unique introduit : une PR d'un seul commit, ou un
            // parent égal à la base consentie. En file, l'inscription garantit le squash.
            let single = (consent.commits == 1 && view.commits == 1) || view.lab.as_ref().is_some_and(|l| l.squash_named);
            if expected.is_none() && consent.path == SquashPath::Direct && !single && !parents[0].eq_ignore_ascii_case(&consent.base_sha) {
                return to_verify(tr(
                    "The pull request was merged, but nothing proves it was a squash: its commit does not sit on the agreed base. Check the merge on GitHub.",
                    "La pull request a été fusionnée, mais rien ne prouve un squash : son commit ne repose pas sur la base consentie. Vérifie la fusion sur GitHub.",
                ));
            }
            // Sans verrou atomique, la base peut avoir avancé entre la dernière relecture et
            // l'écriture : le reçu donne le parent réel du commit, jamais une base supposée.
            SquashResult::Merged(SquashReceipt {
                pr: consent.scope.pr.clone(),
                account: consent.scope.account.clone(),
                base_ref: consent.base_ref.clone(),
                base_sha_before: parents[0].to_ascii_lowercase(),
                head_sha: consent.head_sha.clone(),
                merged_commit: commit.to_ascii_lowercase(),
                merge_commit: view.lab.as_ref().and_then(|l| l.merge_commit.clone()),
                path: consent.path,
                source_ref: view.head_ref.clone(),
                source_kept: view.source_exists,
                at_ms: now_ms,
            })
        }
        RemoteState::Closed => SquashResult::Refused(vec![Block::NotOpen]),
        RemoteState::Open => match &view.queue {
            Some(entry) if entry.head_sha.eq_ignore_ascii_case(&consent.head_sha) => {
                SquashResult::Queued { head_sha: consent.head_sha.clone(), position: entry.position, at_ms: now_ms }
            }
            Some(_) => to_verify(tr("Another head of this pull request is in the merge queue", "Une autre tête de cette pull request est dans la file de fusion")),
            None if !same_head => SquashResult::Refused(vec![Block::HeadChanged { consented: consent.head_sha.clone(), current: view.head_sha.clone() }]),
            None if expected.is_some() => to_verify(tr("GitHub announced a merge the pull request does not show yet", "GitHub a annoncé une fusion que la pull request ne montre pas encore")),
            None => SquashResult::NotApplied,
        },
    }
}

/// La PR relue ne montre pas encore la fusion annoncée : ouverte, sur la tête consentie, hors
/// file. Seul ce retard de GitHub justifie une nouvelle relecture.
fn not_shown_yet(view: &ForgeView, consent: &SquashConsent) -> bool {
    view.state == RemoteState::Open && view.queue.is_none() && view.head_sha.eq_ignore_ascii_case(&consent.head_sha)
}

/// Relit une fusion annoncée par la forge jusqu'à la voir, au plus [`CONFIRM_READS`] fois.
/// Lecture seule : la mutation n'est jamais répétée d'ici.
async fn confirm_announced(forge: &dyn SquashForge, consent: &SquashConsent, commit: &str, now_ms: i64) -> SquashResult {
    let mut last = None;
    for _ in 0..CONFIRM_READS {
        let Ok(view) = forge.observe(&consent.scope).await else {
            return to_verify(tr(
                "GitHub announced the merge but it could not be read back. Read the pull request again.",
                "GitHub a annoncé la fusion mais la relecture a échoué. Relis la pull request.",
            ));
        };
        let lagging = not_shown_yet(&view, consent);
        let result = settle(view, consent, Some(commit), now_ms);
        if !lagging {
            return result;
        }
        last = Some(result);
    }
    last.unwrap_or_else(|| to_verify(tr("GitHub announced a merge the pull request does not show yet", "GitHub a annoncé une fusion que la pull request ne montre pas encore")))
}

/// Voie directe : fusion en squash conditionnée par la tête attendue, puis relecture.
async fn direct(forge: &dyn SquashForge, scope: &SquashScope, consent: &SquashConsent, now_ms: i64) -> SquashResult {
    match forge.merge_consented(scope, consent).await {
        Ok(MergeReply::Merged { commit }) => confirm_announced(forge, consent, &commit, now_ms).await,
        Ok(MergeReply::Accepted) => SquashResult::Pending {
            reason: tr("GitHub accepted the request without a commit yet", "GitHub a accepté la demande, sans commit pour l’instant").into(),
        },
        Ok(MergeReply::Refused(refusal)) => SquashResult::Refused(vec![Block::Forge(refusal)]),
        Err(error) => after_send(error),
    }
}

/// File obligatoire : inscription qui garantit squash et tête, résultat différé, puis relecture.
async fn enqueue(forge: &dyn SquashForge, scope: &SquashScope, consent: &SquashConsent, now_ms: i64) -> SquashResult {
    match forge.enqueue_consented(scope, consent).await {
        Ok(QueueReply::Queued { position }) => match forge.observe(&consent.scope).await {
            Ok(view) => settle(view, consent, None, now_ms),
            // L'inscription est confirmée par la forge ; son issue reste différée.
            Err(_) => SquashResult::Queued { head_sha: consent.head_sha.clone(), position, at_ms: now_ms },
        },
        Ok(QueueReply::Refused(refusal)) => SquashResult::Refused(vec![Block::Forge(refusal)]),
        Err(error) => after_send(error),
    }
}

/// Confirme `consent` pour `scope` : relit, revérifie tout, puis une seule mutation selon la voie
/// consentie ; une fusion n'est rendue qu'après relecture de son commit.
pub async fn execute(forge: &dyn SquashForge, scope: &SquashScope, consent: &SquashConsent, now_ms: i64) -> SquashResult {
    let caps = forge.capabilities();
    let view = match forge.observe(scope).await.map_err(read_error).and_then(ForgeView::checked) {
        Ok(view) => view,
        Err(block) => return SquashResult::Refused(vec![block]),
    };
    let mut blocks = drift(consent, scope, &view, &caps);
    for block in admissibility(&view, &caps) {
        if !blocks.contains(&block) {
            blocks.push(block);
        }
    }
    if consent.message.configurable && !message_configurable(&view, &caps) {
        blocks.push(Block::MessageNotConfigurable);
    }
    if !blocks.is_empty() {
        return SquashResult::Refused(blocks);
    }
    match consent.path {
        SquashPath::Direct => direct(forge, scope, consent, now_ms).await,
        SquashPath::Queue => enqueue(forge, scope, consent, now_ms).await,
    }
}

/// Relit la PR après un effet incertain, une attente ou une inscription en file. Lecture seule :
/// aucune mutation n'est jamais renvoyée d'ici.
pub async fn reconcile(forge: &dyn SquashForge, consent: &SquashConsent, now_ms: i64) -> SquashResult {
    match forge.observe(&consent.scope).await {
        Ok(view) => settle(view, consent, None, now_ms),
        Err(error) => SquashResult::ToVerify { reason: read_error(error).text() },
    }
}

#[cfg(test)]
mod tests;
