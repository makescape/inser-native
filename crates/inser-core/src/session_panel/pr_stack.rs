//! US18 · T087 · Pile de PR dépendantes : relations confirmées ou déduites, chaîne recalculée
//! après chaque reçu, mises à jour ambiguës refusées.
//!
//! Contrat `003-github/contracts/github.md#us18` :
//! - une lecture ([`StackForge::read`]) donne les PR du dépôt utiles à la pile, datées et liées
//!   au compte qui a répondu ; une pagination inachevée la rend incomplète ([`StackReading::complete`]) ;
//! - la projection ([`project`]) est recalculée à chaque lecture et après chaque reçu. Elle
//!   préfère la relation explicite de la forge (la base d'une PR est la branche source d'une
//!   autre PR du même dépôt, [`Provenance::Declared`]) ; une parenté déduite de la révision de
//!   base qualifiée ([`Provenance::Deduced`]) n'est retenue que si elle est unique et ne donne
//!   aucune autorisation. Cycles, ambiguïtés et relations changées depuis la dernière lecture
//!   acceptée ([`Baseline`]) sont isolés ([`StackProjection::isolated`]) ;
//! - un blocage d'ancêtre se propage à ses descendants ([`StackBlock::AncestorBlocked`]) ; une
//!   couche dont le parent est ouvert n'est jamais proposée à la fusion ([`squash_gate`]) ;
//! - après le squash d'un parent ([`SquashReceipt`], US17), la couche doit être revalidée sur sa
//!   nouvelle base ; une nouvelle base qui réintroduit des commits déjà intégrés exige une
//!   réécriture : le parcours s'arrête et montre la comparaison ([`StackBlock::RewriteRequired`]) ;
//! - chaque changement de base ou création enfant a son propre aperçu ([`prepare`]) lié par une
//!   empreinte ; la confirmation ([`execute`]) relit tout, refuse toute divergence (tête, base,
//!   compte, profil, relations, comparaison) et n'émet qu'une opération. Aucune requête ne sait
//!   pousser, réécrire, fusionner ou supprimer une branche ;
//! - une réponse perdue donne « à vérifier » ; seule une relecture ([`reconcile`]) conclut.
//!
//! Le transport de production ([`GhStackForge`]) lit GitHub par les seules lectures qualifiées
//! d'US11 et US12 et refuse toute écriture : GitHub ne garantit ni la tête ni la base lors d'un
//! changement de cible ([`production_refusal`]). Le double (`double`) n'est sélectionnable que
//! sous la feature `automation`, avec `INSER_HARNESS=mock` et `INSER_MOCK_FORGE=stack` ou
//! `INSER_MOCK_STACK=trois` ([`mock_requested`]).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use super::pr_ci::Verdict;
use super::pr_ci::squash::SquashReceipt;
use super::forge::ForgeKind;
use super::pr_link::{FORGE_HOST, ForgeObservation, ForgeTools, PrRef};
use crate::session_panel::forge::tr;
use crate::forge_format as tr_format;

pub mod github;
/// Toujours compilé pour les tests des autres crates (sans feature `automation`), mais
/// sélectionnable seulement par [`stack_forge_for`] sous `automation` et harness simulé.
#[doc(hidden)]
pub mod double;

pub use github::GhStackForge;

/// Couches lues et montrées au plus.
pub const MAX_LAYERS: usize = 8;
/// Pages de la liste des PR ouvertes lues au plus.
pub const MAX_LIST_PAGES: u32 = 3;
/// PR par page.
pub const PER_PAGE: usize = 100;
/// Fichiers d'une comparaison gardés au plus.
pub const MAX_FILES: usize = 300;
/// Valeur de `INSER_MOCK_FORGE` qui choisit le double de pile.
pub const MOCK_FORGE_VALUE: &str = "stack";
/// Variable dédiée du double de pile.
pub const MOCK_STACK_ENV: &str = "INSER_MOCK_STACK";
/// Valeur attendue de [`MOCK_STACK_ENV`].
pub const MOCK_STACK_VALUE: &str = "trois";

fn login_ok(login: &str) -> bool {
    !login.is_empty() && login.len() <= 100 && login.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

// ---------- identité ----------

/// Qui lit et agit : la PR active (dépôt de base), le compte GitHub et le profil Inser.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct StackScope {
    pub pr: PrRef,
    pub account: String,
    pub profile: String,
}

impl StackScope {
    pub fn new(pr: &PrRef, account: &str, profile: &str) -> Result<Self, StackBlock> {
        if pr.kind() != ForgeKind::GitHub || !pr.is_valid() {
            return Err(StackBlock::Host);
        }
        if !login_ok(account) {
            return Err(StackBlock::Scope(tr("The GitHub account is unknown", "Le compte GitHub est inconnu").into()));
        }
        if profile.trim().is_empty() {
            return Err(StackBlock::Scope(tr("The profile is unknown", "Le profil est inconnu").into()));
        }
        Ok(Self { pr: pr.clone(), account: account.into(), profile: profile.into() })
    }

    /// Une seule opération de pile à la fois par dépôt et compte.
    pub fn key(&self) -> String {
        format!("{}@{}", self.pr.repo_key(), self.account.to_ascii_lowercase())
    }

    pub fn same_repo(&self, pr: &PrRef) -> bool {
        pr.repo_key() == self.pr.repo_key()
    }
}

// ---------- lecture ----------

/// L'état distant d'une PR.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LayerState {
    Open,
    /// Fusionnée ; le commit créé sur la base s'il est connu.
    Merged { commit: Option<String> },
    Closed,
}

/// Une PR telle que lue.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LayerObs {
    pub pr: PrRef,
    pub title: String,
    pub url: String,
    pub state: LayerState,
    pub draft: bool,
    pub base_ref: String,
    /// La révision de base enregistrée par la forge.
    pub base_sha: String,
    pub head_ref: String,
    pub head_sha: String,
    /// Dépôt source ; `None` si la forge ne le donne plus (fork supprimé).
    pub head_owner: Option<String>,
    pub head_repo: Option<String>,
    /// Le verdict des contrôles de la tête (US12) ; `Unknown` sans lecture complète.
    pub verdict: Verdict,
}

impl LayerObs {
    pub fn open(&self) -> bool {
        self.state == LayerState::Open
    }

    pub fn merged(&self) -> bool {
        matches!(self.state, LayerState::Merged { .. })
    }

    /// La branche source est dans le dépôt de base (pas un fork).
    pub fn same_repo_head(&self) -> bool {
        self.head_owner.as_deref().is_some_and(|o| o.eq_ignore_ascii_case(&self.pr.owner))
            && self.head_repo.as_deref().is_some_and(|r| r.eq_ignore_ascii_case(&self.pr.repo))
    }

    pub fn short_head(&self) -> &str {
        self.head_sha.get(..7).unwrap_or(&self.head_sha)
    }
}

/// Une branche du dépôt, sans PR, proposée comme couche enfant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChildCandidate {
    pub head_ref: String,
    pub head_sha: String,
}

/// Une lecture datée de la pile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StackReading {
    pub scope: StackScope,
    /// Le compte qui a répondu.
    pub account: String,
    pub default_branch: String,
    pub layers: Vec<LayerObs>,
    pub candidates: Vec<ChildCandidate>,
    /// Toutes les pages ont été lues, aucune réponse n'a été écartée.
    pub complete: bool,
    pub notes: Vec<String>,
    pub read_at_ms: i64,
}

impl StackReading {
    pub fn layer(&self, pr: &PrRef) -> Option<&LayerObs> {
        self.layers.iter().find(|l| l.pr.same(pr))
    }
}

/// Ce qu'une lecture a donné.
#[derive(Clone, Debug, PartialEq, Eq)]
// API publique filtrée par motif dans inser-agents et inser-agents-shell : mettre `Read` en boîte la changerait pour un gain nul sur une valeur de passage.
#[allow(clippy::large_enum_variant)]
pub enum StackOutcome {
    Read(StackReading),
    /// La forge répond maintenant pour un autre compte : rien n'est lu pour lui.
    AccountChanged(String),
    Limited(String),
    Unavailable(String),
    Forbidden(String),
}

// ---------- projection ----------

/// D'où vient une parenté.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Provenance {
    /// La base de la PR est la branche source d'une autre PR du même dépôt.
    Declared,
    /// La révision de base enregistrée est la tête d'une autre PR : suggestion sans autorisation.
    Deduced,
}

/// La relation d'une couche à sa base.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Link {
    /// La base est la branche par défaut du dépôt.
    Trunk,
    Parent { pr: PrRef, provenance: Provenance },
    /// Plusieurs parents possibles.
    Ambiguous(Vec<PrRef>),
    /// La couche appartient à une boucle.
    Cycle(Vec<PrRef>),
    /// Une autre branche longue du dépôt, sans PR.
    External { base_ref: String },
    /// La parenté a changé depuis la dernière lecture acceptée.
    Changed { was: Option<PrRef>, now: Option<PrRef> },
}

impl Link {
    /// Seules ces relations autorisent une opération.
    pub fn certain(&self) -> bool {
        matches!(self, Self::Trunk | Self::External { .. } | Self::Parent { provenance: Provenance::Declared, .. })
    }

    pub fn parent(&self) -> Option<&PrRef> {
        match self {
            Self::Parent { pr, .. } => Some(pr),
            _ => None,
        }
    }

    fn declared_parent(&self) -> Option<&PrRef> {
        match self {
            Self::Parent { pr, provenance: Provenance::Declared } => Some(pr),
            _ => None,
        }
    }

    /// Les PR que la relation incertaine met en jeu.
    pub fn involved(&self) -> Vec<PrRef> {
        match self {
            Self::Parent { pr, provenance: Provenance::Deduced } => vec![pr.clone()],
            Self::Ambiguous(list) | Self::Cycle(list) => list.clone(),
            Self::Changed { was, now } => was.iter().chain(now.iter()).cloned().collect(),
            _ => Vec::new(),
        }
    }
}

/// Les parentés acceptées à la dernière lecture : PR → parent (`None` : racine).
pub type Baseline = BTreeMap<String, Option<PrRef>>;

/// La revalidation d'une couche sur sa nouvelle base après le squash de son parent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Revalidation {
    pub pr: PrRef,
    pub account: String,
    pub parent: PrRef,
    /// Le commit de squash du parent (ou son commit fusionné connu).
    pub parent_commit: String,
    pub base_ref: String,
    pub head_sha: String,
    /// Le diff relu sur la nouvelle base.
    pub files: Vec<String>,
    pub at_ms: i64,
}

/// Pourquoi une couche ou une opération est bloquée.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum StackBlock {
    Failing,
    ChecksPending,
    ChecksUnknown,
    Draft,
    Closed,
    /// Le parent est encore ouvert : la couche attend.
    ParentOpen { parent: PrRef },
    /// Un ancêtre est bloqué ; la cause est la sienne.
    AncestorBlocked { ancestor: PrRef, cause: Box<StackBlock> },
    /// La relation de la couche est déduite, ambiguë, cyclique ou changée.
    Uncertain,
    /// Le parent est fusionné, la base doit être mise à jour.
    ParentMerged { parent: PrRef },
    /// Le parent est fusionné, la couche doit être revalidée sur sa nouvelle base.
    NeedsRevalidation { parent: PrRef },
    /// La nouvelle base réintroduit des commits déjà intégrés : une réécriture serait nécessaire.
    RewriteRequired { reintroduced: usize },
    /// Une liste, une page ou une comparaison est incomplète.
    Incomplete,
    Host,
    Scope(String),
    AccountChanged { expected: String, current: String },
    HeadChanged,
    BaseChanged,
    RelationChanged,
    /// L'opération n'est pas l'étape proposée par la pile.
    NotProposed,
    Busy,
    MustReconcile,
    FingerprintMismatch,
    /// Une PR existe déjà pour cette branche.
    Duplicate { pr: Option<PrRef> },
    NothingToPropose,
    /// La branche ne part pas de la tête de la couche parente.
    NotOnParent,
    /// Une PR basée sur une couche passe par l'aperçu de création enfant.
    ChildPreviewRequired,
    Unsupported(String),
    Unavailable(String),
    Forbidden(String),
    /// Refus certain de la forge.
    Refused(String),
}

impl StackBlock {
    pub fn text(&self) -> String {
        match self {
            Self::Failing => tr("Checks are failing", "Des contrôles échouent").into(),
            Self::ChecksPending => tr("Checks are still running", "Des contrôles sont en cours").into(),
            Self::ChecksUnknown => tr("Checks are unknown", "Contrôles inconnus").into(),
            Self::Draft => tr("Still a draft", "Encore en brouillon").into(),
            Self::Closed => tr("Closed without merge", "Fermée sans fusion").into(),
            Self::ParentOpen { parent } => tr_format!("Waits for {} to merge", "Attend la fusion de {}", parent.label()),
            Self::AncestorBlocked { ancestor, cause } => {
                tr_format!("Blocked by {}: {}", "Bloquée par {} : {}", ancestor.label(), cause.text())
            }
            Self::Uncertain => tr("Uncertain link: fix it on GitHub first", "Lien incertain : corrige-le d’abord sur GitHub").into(),
            Self::ParentMerged { parent } => {
                tr_format!("{} is merged: update the base", "{} est fusionnée : mets la base à jour", parent.label())
            }
            Self::NeedsRevalidation { parent } => {
                tr_format!("{} is merged: review the new diff", "{} est fusionnée : relis le nouveau diff", parent.label())
            }
            Self::RewriteRequired { reintroduced } => tr_format!(
                "The new base brings back {} merged commit(s). A rewrite is needed: nothing is pushed.",
                "La nouvelle base réintroduit {} commit(s) déjà intégré(s). Une réécriture serait nécessaire : rien n’est poussé.",
                reintroduced
            ),
            Self::Incomplete => tr("Incomplete reading: read again", "Lecture incomplète : relis la pile").into(),
            Self::Host => tr("Only github.com pull requests can be stacked", "Seules les pull requests de github.com forment une pile").into(),
            Self::Scope(why) => why.clone(),
            Self::AccountChanged { expected, current } => tr_format!(
                "GitHub now answers as {current}, not {expected}",
                "GitHub répond maintenant pour {current}, pas {expected}"
            ),
            Self::HeadChanged => tr("The head changed since the preview", "La tête a changé depuis l’aperçu").into(),
            Self::BaseChanged => tr("The base changed since the preview", "La base a changé depuis l’aperçu").into(),
            Self::RelationChanged => tr("The stack changed since the preview", "La pile a changé depuis l’aperçu").into(),
            Self::NotProposed => tr("This step is not the next one of the stack", "Cette étape n’est pas la suivante de la pile").into(),
            Self::Busy => tr("Another stack operation is running", "Une autre opération de pile est en cours").into(),
            Self::MustReconcile => tr("Read the stack again first", "Relis d’abord la pile").into(),
            Self::FingerprintMismatch => tr("This preview is no longer valid", "Cet aperçu n’est plus valable").into(),
            Self::Duplicate { pr: Some(pr) } => {
                tr_format!("{} already exists for this branch", "{} existe déjà pour cette branche", pr.label())
            }
            Self::Duplicate { pr: None } => tr("A pull request already exists for this branch", "Une pull request existe déjà pour cette branche").into(),
            Self::NothingToPropose => tr("The branch adds nothing to its parent", "La branche n’ajoute rien à sa couche parente").into(),
            Self::NotOnParent => tr("The branch does not start from the parent head", "La branche ne part pas de la tête parente").into(),
            Self::ChildPreviewRequired => tr("Use the child pull request preview", "Passe par l’aperçu de PR enfant").into(),
            Self::Unsupported(why) | Self::Unavailable(why) | Self::Forbidden(why) => why.clone(),
            Self::Refused(why) => tr_format!("GitHub refused: {why}", "GitHub a refusé : {why}"),
        }
    }

    /// Ce blocage relève de la pile (pas des contrôles ni du brouillon, vérifiés par US17).
    fn structural(&self) -> bool {
        matches!(
            self,
            Self::Closed
                | Self::ParentOpen { .. }
                | Self::AncestorBlocked { .. }
                | Self::Uncertain
                | Self::ParentMerged { .. }
                | Self::NeedsRevalidation { .. }
                | Self::Incomplete
        )
    }
}

/// Une couche projetée.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layer {
    pub obs: LayerObs,
    pub link: Link,
    /// Le parent fusionné dont la couche dépend encore, le cas échéant.
    pub merged_parent: Option<PrRef>,
    pub blocks: Vec<StackBlock>,
    /// Proposée à la fusion (US17) : ouverte et sans aucun blocage.
    pub mergeable: bool,
}

/// L'étape suivante proposée : une seule, explicite.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Step {
    /// Fusion en squash par US17.
    Squash { pr: PrRef },
    /// Mise à jour de la base après la fusion du parent.
    Retarget { pr: PrRef, to_base_ref: String },
    /// Relecture du diff sur la nouvelle base, sans effet distant.
    Revalidate { pr: PrRef },
    /// PR enfant basée sur la tête de la couche.
    CreateChild { base: PrRef, head_ref: String },
    /// Le lien doit être corrigé sur la forge.
    FixLink { pr: PrRef },
}

impl Step {
    pub fn pr(&self) -> &PrRef {
        match self {
            Self::Squash { pr } | Self::Retarget { pr, .. } | Self::Revalidate { pr } | Self::FixLink { pr } => pr,
            Self::CreateChild { base, .. } => base,
        }
    }
}

/// La pile recalculée.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StackProjection {
    pub scope: StackScope,
    pub account: String,
    pub default_branch: String,
    /// De la racine à la feuille, PR active comprise.
    pub chain: Vec<Layer>,
    /// Les relations incertaines liées à la chaîne, à part.
    pub isolated: Vec<Layer>,
    /// Les enfants directs confirmés de la PR active.
    pub children: Vec<PrRef>,
    pub steps: Vec<Step>,
    pub complete: bool,
    pub notes: Vec<String>,
    pub read_at_ms: i64,
}

impl StackProjection {
    pub fn layer(&self, pr: &PrRef) -> Option<&Layer> {
        self.chain.iter().chain(self.isolated.iter()).find(|l| l.obs.pr.same(pr))
    }

    /// Les parentés certaines de la chaîne : la future ligne de base.
    pub fn baseline(&self) -> Baseline {
        self.chain
            .iter()
            .filter(|l| l.link.certain())
            .map(|l| (l.obs.pr.key(), l.link.declared_parent().cloned()))
            .collect()
    }

    fn relations(&self) -> Vec<(String, Option<String>)> {
        self.chain
            .iter()
            .map(|l| {
                let parent = match &l.link {
                    Link::Trunk => None,
                    Link::External { base_ref } => Some(format!("branch:{base_ref}")),
                    other => other.parent().map(PrRef::key).or_else(|| Some("uncertain".into())),
                };
                (l.obs.pr.key(), parent)
            })
            .collect()
    }
}

/// Ce que la projection reçoit en plus de la lecture.
#[derive(Clone, Copy, Debug)]
pub struct StackInputs<'a> {
    /// Les fusions confirmées (US17).
    pub squashed: &'a [SquashReceipt],
    pub baseline: &'a Baseline,
    pub revalidated: &'a [Revalidation],
}

fn squash_of<'a>(inputs: &StackInputs<'a>, pr: &PrRef) -> Option<&'a SquashReceipt> {
    inputs.squashed.iter().rev().find(|r| r.pr.same(pr))
}

fn parent_commit(inputs: &StackInputs<'_>, parent: &LayerObs) -> Option<String> {
    squash_of(inputs, &parent.pr).map(|r| r.merged_commit.clone()).or_else(|| match &parent.state {
        LayerState::Merged { commit } => commit.clone(),
        _ => None,
    })
}

/// La relation brute d'une couche, avant cycles et changements.
fn raw_link(layer: &LayerObs, all: &[&LayerObs], default_branch: &str) -> Link {
    // La branche par défaut peut elle-même être la source d'une PR encore ouverte.
    // Ne pas rattacher les PR ordinaires à d'anciennes fusions depuis cette branche.
    if layer.base_ref == default_branch && !all.iter().any(|o| {
        !o.pr.same(&layer.pr) && o.open() && o.same_repo_head() && o.head_ref == layer.base_ref
    }) {
        return Link::Trunk;
    }
    let others = all.iter().filter(|o| !o.pr.same(&layer.pr));
    let declared: Vec<&&LayerObs> = others.clone().filter(|o| o.same_repo_head() && o.head_ref == layer.base_ref).collect();
    // La PR ouverte d'abord, sinon la fusionnée, sinon la fermée : jamais deux à la fois.
    let states: [fn(&LayerObs) -> bool; 3] = [LayerObs::open, LayerObs::merged, |o| o.state == LayerState::Closed];
    for state in states {
        let matching: Vec<&&&LayerObs> = declared.iter().filter(|o| state(o)).collect();
        match matching.as_slice() {
            [] => continue,
            [only] => return Link::Parent { pr: only.pr.clone(), provenance: Provenance::Declared },
            many => return Link::Ambiguous(many.iter().map(|o| o.pr.clone()).collect()),
        }
    }
    // Aucune hypothèse par simple nom de branche : seule la révision de base qualifiée compte.
    let deduced: Vec<&&LayerObs> =
        others.filter(|o| o.state != LayerState::Closed && o.head_sha.eq_ignore_ascii_case(&layer.base_sha)).collect();
    match deduced.len() {
        0 => Link::External { base_ref: layer.base_ref.clone() },
        1 => Link::Parent { pr: deduced[0].pr.clone(), provenance: Provenance::Deduced },
        _ => Link::Ambiguous(deduced.iter().map(|o| o.pr.clone()).collect()),
    }
}

/// Recalcule la pile depuis une lecture, les reçus de squash, la ligne de base et les revalidations.
pub fn project(reading: &StackReading, inputs: StackInputs<'_>) -> StackProjection {
    let scope = &reading.scope;
    let all: Vec<&LayerObs> = reading.layers.iter().filter(|l| scope.same_repo(&l.pr)).collect();
    let by_key: BTreeMap<String, &LayerObs> = all.iter().map(|l| (l.pr.key(), *l)).collect();
    let merged = |pr: &PrRef| by_key.get(&pr.key()).is_some_and(|l| l.merged()) || squash_of(&inputs, pr).is_some();
    let mut links: BTreeMap<String, Link> =
        all.iter().map(|l| (l.pr.key(), raw_link(l, &all, &reading.default_branch))).collect();

    // Boucles : toute couche qui revient sur elle-même en suivant ses parents.
    let mut cyclic: BTreeMap<String, Vec<PrRef>> = BTreeMap::new();
    for start in links.keys() {
        let mut path: Vec<String> = vec![start.clone()];
        let mut current = start.clone();
        while let Some(parent) = links.get(&current).and_then(Link::parent) {
            let key = parent.key();
            if let Some(at) = path.iter().position(|k| *k == key) {
                let mut members: Vec<PrRef> = path[at..].iter().filter_map(|k| by_key.get(k).map(|l| l.pr.clone())).collect();
                members.sort_by_key(PrRef::key);
                for member in &members {
                    cyclic.insert(member.key(), members.clone());
                }
                break;
            }
            if path.len() > MAX_LAYERS * 2 || !by_key.contains_key(&key) {
                break;
            }
            path.push(key.clone());
            current = key;
        }
    }
    for (key, members) in cyclic {
        links.insert(key, Link::Cycle(members));
    }

    // Changements depuis la dernière lecture acceptée ; seul un parent fusionné les explique.
    let mut merged_parent: BTreeMap<String, PrRef> = BTreeMap::new();
    for layer in &all {
        let key = layer.pr.key();
        let link = links[&key].clone();
        if let Some(parent) = link.declared_parent().filter(|p| merged(p)) {
            merged_parent.insert(key.clone(), parent.clone());
        }
        let Some(was) = inputs.baseline.get(&key) else { continue };
        let now = match &link {
            Link::Trunk | Link::External { .. } => None,
            Link::Parent { pr, provenance: Provenance::Declared } => Some(pr.clone()),
            _ => continue,
        };
        if was.as_ref().map(PrRef::key) == now.as_ref().map(PrRef::key) {
            continue;
        }
        let explained = was.as_ref().is_some_and(|p| {
            merged(p) && (now.is_none() || inputs.baseline.get(&p.key()).is_some_and(|gp| gp.as_ref().map(PrRef::key) == now.as_ref().map(PrRef::key)))
        });
        match (explained, was) {
            (true, Some(parent)) => {
                merged_parent.insert(key.clone(), parent.clone());
            }
            _ => {
                links.insert(key, Link::Changed { was: was.clone(), now });
            }
        }
    }

    let mut notes = reading.notes.clone();
    let active_key = scope.pr.key();
    let Some(active) = by_key.get(&active_key).copied() else {
        notes.push(tr("The active pull request was not read", "La pull request active n’a pas été lue").into());
        return StackProjection {
            scope: scope.clone(),
            account: reading.account.clone(),
            default_branch: reading.default_branch.clone(),
            chain: Vec::new(),
            isolated: Vec::new(),
            children: Vec::new(),
            steps: Vec::new(),
            complete: false,
            notes,
            read_at_ms: reading.read_at_ms,
        };
    };

    // La chaîne : vers la racine par les parents confirmés, puis vers l'unique enfant confirmé.
    let mut seen: BTreeSet<String> = BTreeSet::from([active_key.clone()]);
    let mut up: Vec<&LayerObs> = vec![active];
    let mut current = active;
    while up.len() < MAX_LAYERS {
        let Some(parent) = links[&current.pr.key()].declared_parent().and_then(|p| by_key.get(&p.key()).copied()) else { break };
        if !seen.insert(parent.pr.key()) {
            break;
        }
        up.push(parent);
        current = parent;
    }
    up.reverse();
    let children_of = |pr: &PrRef| -> Vec<&LayerObs> {
        all.iter()
            .filter(|c| c.open() && links[&c.pr.key()].declared_parent().is_some_and(|p| p.same(pr)))
            .copied()
            .collect()
    };
    let children: Vec<PrRef> = children_of(&active.pr).iter().map(|c| c.pr.clone()).collect();
    let mut chain_obs = up;
    let mut current = active;
    while chain_obs.len() < MAX_LAYERS {
        let next = children_of(&current.pr);
        let [only] = next.as_slice() else { break };
        let only: &LayerObs = only;
        if !seen.insert(only.pr.key()) {
            break;
        }
        chain_obs.push(only);
        current = only;
    }

    // Les relations incertaines liées à la chaîne, à part.
    let chain_keys: BTreeSet<String> = chain_obs.iter().map(|l| l.pr.key()).collect();
    let mut involved: BTreeSet<String> = BTreeSet::new();
    for layer in &chain_obs {
        involved.extend(links[&layer.pr.key()].involved().iter().map(PrRef::key));
    }
    let isolated_obs: Vec<&LayerObs> = all
        .iter()
        .filter(|l| !chain_keys.contains(&l.pr.key()))
        .filter(|l| {
            let link = &links[&l.pr.key()];
            involved.contains(&l.pr.key()) || (!link.certain() && link.involved().iter().any(|p| chain_keys.contains(&p.key())))
        })
        .take(MAX_LAYERS)
        .copied()
        .collect();

    let revalidated = |layer: &LayerObs, parent: &PrRef| {
        let commit = by_key.get(&parent.key()).and_then(|p| parent_commit(&inputs, p));
        inputs.revalidated.iter().any(|r| {
            r.pr.same(&layer.pr)
                && r.parent.same(parent)
                && r.account.eq_ignore_ascii_case(&reading.account)
                && r.base_ref == layer.base_ref
                && r.head_sha.eq_ignore_ascii_case(&layer.head_sha)
                && commit.as_deref().is_none_or(|c| c.eq_ignore_ascii_case(&r.parent_commit))
        })
    };
    let own_blocks = |layer: &LayerObs, link: &Link, merged_parent: Option<&PrRef>| -> Vec<StackBlock> {
        let mut blocks = Vec::new();
        if layer.state == LayerState::Closed {
            blocks.push(StackBlock::Closed);
            return blocks;
        }
        if !layer.open() {
            return blocks;
        }
        if !link.certain() {
            blocks.push(StackBlock::Uncertain);
        }
        if let Some(parent) = merged_parent {
            if link.declared_parent().is_some_and(|p| p.same(parent)) {
                blocks.push(StackBlock::ParentMerged { parent: parent.clone() });
            } else if !revalidated(layer, parent) {
                blocks.push(StackBlock::NeedsRevalidation { parent: parent.clone() });
            }
        }
        if layer.draft {
            blocks.push(StackBlock::Draft);
        }
        match layer.verdict {
            Verdict::Failing => blocks.push(StackBlock::Failing),
            Verdict::Pending => blocks.push(StackBlock::ChecksPending),
            Verdict::Unknown => blocks.push(StackBlock::ChecksUnknown),
            Verdict::Passing => {}
        }
        if !reading.complete {
            blocks.push(StackBlock::Incomplete);
        }
        blocks
    };

    let mut inherited: Option<(PrRef, StackBlock)> = None;
    let mut chain = Vec::new();
    for obs in &chain_obs {
        let key = obs.pr.key();
        let link = links[&key].clone();
        let parent_merged = merged_parent.get(&key);
        let mut blocks = own_blocks(obs, &link, parent_merged);
        if obs.state == LayerState::Closed && inherited.is_none() {
            inherited = Some((obs.pr.clone(), StackBlock::Closed));
        }
        if obs.open() {
            // La cause de l'ancêtre passe avant l'attente du parent : c'est elle qu'il faut traiter.
            let first = blocks.first().cloned();
            if let Some((ancestor, cause)) = &inherited {
                blocks.push(StackBlock::AncestorBlocked { ancestor: ancestor.clone(), cause: Box::new(cause.clone()) });
            } else if let Some(cause) = first {
                inherited = Some((obs.pr.clone(), cause));
            }
            if let Some(parent) = link.declared_parent().filter(|p| by_key.get(&p.key()).is_some_and(|l| l.open())) {
                blocks.push(StackBlock::ParentOpen { parent: parent.clone() });
            }
        }
        let mergeable = obs.open() && blocks.is_empty();
        chain.push(Layer { obs: (*obs).clone(), link, merged_parent: parent_merged.cloned(), blocks, mergeable });
    }
    let isolated: Vec<Layer> = isolated_obs
        .iter()
        .map(|obs| {
            let link = links[&obs.pr.key()].clone();
            let mut blocks = own_blocks(obs, &link, merged_parent.get(&obs.pr.key()));
            if obs.open() && !blocks.contains(&StackBlock::Uncertain) {
                blocks.insert(0, StackBlock::Uncertain);
            }
            Layer { obs: (*obs).clone(), link, merged_parent: None, blocks, mergeable: false }
        })
        .collect();

    // Une seule étape à la fois : celle de la première couche ouverte.
    let mut steps = Vec::new();
    if let Some(first) = chain.iter().find(|l| l.obs.open()) {
        let has = |f: fn(&StackBlock) -> bool| first.blocks.iter().any(f);
        let stuck = has(|b| matches!(b, StackBlock::Uncertain | StackBlock::Incomplete | StackBlock::Closed | StackBlock::AncestorBlocked { .. }));
        let pr = first.obs.pr.clone();
        if has(|b| matches!(b, StackBlock::Uncertain)) {
            steps.push(Step::FixLink { pr });
        } else if stuck {
        } else if let Some(StackBlock::ParentMerged { parent }) = first.blocks.iter().find(|b| matches!(b, StackBlock::ParentMerged { .. })) {
            let to = squash_of(&inputs, parent)
                .map(|r| r.base_ref.clone())
                .or_else(|| by_key.get(&parent.key()).map(|p| p.base_ref.clone()));
            if let Some(to_base_ref) = to {
                steps.push(Step::Retarget { pr, to_base_ref });
            }
        } else if has(|b| matches!(b, StackBlock::NeedsRevalidation { .. })) {
            steps.push(Step::Revalidate { pr });
        } else if first.mergeable {
            steps.push(Step::Squash { pr });
        }
    }
    let active_layer = chain.iter().find(|l| l.obs.pr.key() == active_key);
    let offer = active_layer.filter(|l| l.obs.open() && l.link.certain() && children.is_empty() && reading.complete);
    if let (Some(layer), Some(candidate)) = (offer, reading.candidates.first()) {
        steps.push(Step::CreateChild { base: layer.obs.pr.clone(), head_ref: candidate.head_ref.clone() });
    }

    StackProjection {
        scope: scope.clone(),
        account: reading.account.clone(),
        default_branch: reading.default_branch.clone(),
        chain,
        isolated,
        children,
        steps,
        complete: reading.complete,
        notes,
        read_at_ms: reading.read_at_ms,
    }
}

/// Contrat de blocage pour la fusion réelle (US17) : une couche dépendante, incertaine ou à
/// revalider n'est jamais fusionnée. Les contrôles et le brouillon restent vérifiés par US17.
pub fn squash_gate(projection: &StackProjection, pr: &PrRef) -> Result<(), Vec<StackBlock>> {
    let Some(layer) = projection.layer(pr) else {
        return Err(vec![StackBlock::Incomplete]);
    };
    let mut blocks: Vec<StackBlock> = layer.blocks.iter().filter(|b| b.structural()).cloned().collect();
    if !layer.link.certain() && !blocks.contains(&StackBlock::Uncertain) {
        blocks.push(StackBlock::Uncertain);
    }
    if projection.isolated.iter().any(|l| l.obs.pr.same(pr)) && !blocks.contains(&StackBlock::Uncertain) {
        blocks.push(StackBlock::Uncertain);
    }
    if blocks.is_empty() { Ok(()) } else { Err(blocks) }
}

/// Contrat de blocage pour la publication (US15) : une PR dont la base est la branche d'une
/// couche passe par l'aperçu de création enfant ; jamais sur une couche fusionnée ou incertaine.
pub fn publication_gate(projection: &StackProjection, base_ref: &str) -> Result<(), Vec<StackBlock>> {
    let Some(layer) = projection
        .chain
        .iter()
        .chain(projection.isolated.iter())
        .find(|l| l.obs.same_repo_head() && l.obs.head_ref == base_ref)
    else {
        return Ok(());
    };
    Err(vec![if layer.obs.merged() {
        StackBlock::ParentMerged { parent: layer.obs.pr.clone() }
    } else if !layer.link.certain() || projection.isolated.iter().any(|l| l.obs.pr.same(&layer.obs.pr)) {
        StackBlock::Uncertain
    } else {
        StackBlock::ChildPreviewRequired
    }])
}

// ---------- aperçu ----------

/// Une comparaison `base...tête` lue sur la forge.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Comparison {
    pub base: String,
    pub head_sha: String,
    pub ahead_by: u64,
    pub behind_by: u64,
    pub commits: Vec<String>,
    pub files: Vec<String>,
    pub complete: bool,
}

/// L'opération d'un aperçu.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum OpKind {
    Retarget { to_base_ref: String },
    Revalidate,
    CreateChild { head_ref: String, title: String },
}

impl OpKind {
    /// L'opération écrit sur la forge.
    pub fn remote(&self) -> bool {
        !matches!(self, Self::Revalidate)
    }
}

/// L'aperçu d'une seule opération sur une seule couche ; `blocks` non vide : rien n'est confirmable.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpPreview {
    pub scope: StackScope,
    /// La couche concernée (la parente pour une création enfant).
    pub layer: PrRef,
    pub kind: OpKind,
    pub parent: Option<PrRef>,
    pub parent_commit: Option<String>,
    pub base_ref_before: String,
    pub base_ref_after: String,
    pub head_ref: String,
    pub head_sha: String,
    pub before: Comparison,
    pub after: Comparison,
    /// Fichiers que la nouvelle base ajoute au diff.
    pub added_files: Vec<String>,
    /// Fichiers que la nouvelle base retire du diff (déjà intégrés).
    pub removed_files: Vec<String>,
    /// Commits que la nouvelle base réintroduit.
    pub reintroduced: Vec<String>,
    pub relations: Vec<(String, Option<String>)>,
    pub blocks: Vec<StackBlock>,
    pub at_ms: i64,
    pub fingerprint: String,
}

impl OpPreview {
    fn digest(&self) -> String {
        let fields = serde_json::json!([
            self.scope, self.layer, self.kind, self.parent, self.parent_commit, self.base_ref_before, self.base_ref_after,
            self.head_ref, self.head_sha, self.before, self.after, self.reintroduced, self.relations, self.blocks,
        ]);
        let bytes = serde_json::to_vec(&fields).unwrap_or_default();
        data_encoding::HEXLOWER.encode(ring::digest::digest(&ring::digest::SHA256, &bytes).as_ref())
    }

    pub fn intact(&self) -> bool {
        self.fingerprint == self.digest()
    }

    pub fn confirmable(&self) -> bool {
        self.blocks.is_empty() && self.intact()
    }

    fn step(&self) -> Step {
        match &self.kind {
            OpKind::Retarget { to_base_ref } => Step::Retarget { pr: self.layer.clone(), to_base_ref: to_base_ref.clone() },
            OpKind::Revalidate => Step::Revalidate { pr: self.layer.clone() },
            OpKind::CreateChild { head_ref, .. } => Step::CreateChild { base: self.layer.clone(), head_ref: head_ref.clone() },
        }
    }
}

// ---------- transport ----------

/// Ce que le transport garantit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StackCapabilities {
    /// Changement de cible conditionné par la tête et la base attendues.
    pub conditional_retarget: bool,
    /// Création d'une PR brouillon conditionnée par les têtes attendues, sans doublon.
    pub create_child: bool,
}

/// Le changement de cible d'une PR, conditionné. Aucun champ ne pousse ni ne réécrit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RetargetRequest {
    pub pr: PrRef,
    pub account: String,
    pub expected_head_sha: String,
    pub expected_base_ref: String,
    pub to_base_ref: String,
    pub fingerprint: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RetargetReply {
    Retargeted,
    Refused(String),
}

/// La création d'une PR enfant en brouillon.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChildRequest {
    pub parent: PrRef,
    pub account: String,
    pub base_ref: String,
    pub expected_base_sha: String,
    pub head_ref: String,
    pub expected_head_sha: String,
    pub title: String,
    pub draft: bool,
    pub fingerprint: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChildReply {
    Created { number: u64 },
    Refused(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StackForgeError {
    /// Rien n'est parti.
    Unavailable(String),
    Forbidden(String),
    /// Le transport refuse localement, rien n'est parti.
    Unsupported(String),
    /// La demande est partie, la réponse est perdue.
    Lost(String),
}

/// Lectures et opérations de pile, injectées.
#[async_trait]
pub trait StackForge: Send + Sync {
    /// Le transport GitHub spécialise ce raccord pour les réponses intermédiaires.
    async fn read_observed(&self, scope: &StackScope, now_ms: i64, observations: crate::Sink<ForgeObservation>) -> StackOutcome {
        let outcome = self.read(scope, now_ms).await;
        match &outcome {
            StackOutcome::AccountChanged(who) => observations(ForgeObservation::Account(who.clone())),
            StackOutcome::Read(r) if r.scope == *scope => {
                observations(ForgeObservation::Account(r.account.clone()));
                for layer in &r.layers {
                    if scope.same_repo(&layer.pr) && super::pr_ci::full_sha(&layer.head_sha) {
                        observations(ForgeObservation::Head(layer.pr.clone(), r.account.clone(), layer.head_sha.clone()));
                    }
                }
            }
            _ => {}
        }
        outcome
    }

    fn capabilities(&self) -> StackCapabilities;
    async fn read(&self, scope: &StackScope, now_ms: i64) -> StackOutcome;
    async fn compare(&self, scope: &StackScope, base: &str, head_sha: &str) -> Result<Comparison, StackForgeError>;
    async fn retarget(&self, request: &RetargetRequest) -> Result<RetargetReply, StackForgeError>;
    async fn create_child(&self, request: &ChildRequest) -> Result<ChildReply, StackForgeError>;
}

/// Les observations ne vivent que le temps de l’opération qui les demande.
pub struct ObservedStack {
    pub inner: Arc<dyn StackForge>,
    pub observations: crate::Sink<ForgeObservation>,
}

#[async_trait]
impl StackForge for ObservedStack {
    fn capabilities(&self) -> StackCapabilities { self.inner.capabilities() }

    async fn read(&self, scope: &StackScope, now_ms: i64) -> StackOutcome {
        self.inner.read_observed(scope, now_ms, self.observations.clone()).await
    }

    async fn compare(&self, scope: &StackScope, base: &str, head_sha: &str) -> Result<Comparison, StackForgeError> {
        self.inner.compare(scope, base, head_sha).await
    }

    async fn retarget(&self, request: &RetargetRequest) -> Result<RetargetReply, StackForgeError> {
        self.inner.retarget(request).await
    }

    async fn create_child(&self, request: &ChildRequest) -> Result<ChildReply, StackForgeError> {
        self.inner.create_child(request).await
    }
}

/// Pourquoi aucune écriture de pile ne part en production.
pub fn production_refusal() -> String {
    tr(
        "GitHub cannot guarantee the head and base when changing a target or creating a pull request: do it on GitHub",
        "GitHub ne garantit ni la tête ni la base pour changer une cible ou créer une PR : fais-le sur GitHub",
    )
    .into()
}

/// Le double est demandé : feature `automation`, `INSER_HARNESS=mock` et `INSER_MOCK_FORGE=stack`
/// ou `INSER_MOCK_STACK=trois`.
pub fn mock_requested_with(automation: bool, harness: Option<&str>, mock_forge: Option<&str>, mock_stack: Option<&str>) -> bool {
    automation && harness == Some("mock") && (mock_forge == Some(MOCK_FORGE_VALUE) || mock_stack == Some(MOCK_STACK_VALUE))
}

pub fn mock_requested() -> bool {
    mock_requested_with(
        cfg!(feature = "automation"),
        std::env::var("INSER_HARNESS").ok().as_deref(),
        std::env::var("INSER_MOCK_FORGE").ok().as_deref(),
        std::env::var(MOCK_STACK_ENV).ok().as_deref(),
    )
}

/// Le transport de la pile de `pr` : le double seulement s'il est demandé, sinon la lecture
/// GitHub de production (aucune écriture).
pub fn stack_forge_for(pr: &PrRef, account: &str, tools: ForgeTools) -> Arc<dyn StackForge> {
    #[cfg(feature = "automation")]
    if mock_requested() {
        return Arc::new(double::StackDouble::three_around(pr, account));
    }
    let _ = (pr, account);
    Arc::new(GhStackForge::local(tools))
}

// ---------- orchestration ----------

/// Le résultat d'une opération.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
// API publique, sérialisée dans le journal des opérations et filtrée par motif dans inser-agents et inser-agents-shell : mettre `Done` en boîte la changerait sans gain mesuré.
#[allow(clippy::large_enum_variant)]
pub enum OpResult {
    Done(StackReceipt),
    Refused(Vec<StackBlock>),
    /// Effet incertain : relire avant toute autre action.
    ToVerify { reason: String },
    /// Relue après un effet incertain : rien n'a changé.
    NotApplied,
}

impl OpResult {
    pub fn unsettled(&self) -> bool {
        matches!(self, Self::ToVerify { .. })
    }
}

/// Ce que le reçu atteste.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReceiptKind {
    Retargeted { from: String, to: String, revalidation: Revalidation },
    Revalidated(Revalidation),
    ChildCreated { child: PrRef, base_ref: String, head_ref: String },
}

/// Le reçu d'une opération confirmée par relecture.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StackReceipt {
    pub scope_key: String,
    pub account: String,
    pub profile: String,
    pub layer: PrRef,
    pub kind: ReceiptKind,
    pub head_sha: String,
    pub fingerprint: String,
    pub at_ms: i64,
}

impl StackReceipt {
    pub fn revalidation(&self) -> Option<&Revalidation> {
        match &self.kind {
            ReceiptKind::Retargeted { revalidation, .. } | ReceiptKind::Revalidated(revalidation) => Some(revalidation),
            ReceiptKind::ChildCreated { .. } => None,
        }
    }
}

fn forge_block(error: StackForgeError) -> StackBlock {
    match error {
        StackForgeError::Unavailable(why) | StackForgeError::Lost(why) => StackBlock::Unavailable(why),
        StackForgeError::Forbidden(why) => StackBlock::Forbidden(why),
        StackForgeError::Unsupported(why) => StackBlock::Unsupported(why),
    }
}

/// Une lecture pour `scope`, refusée si le compte a changé.
pub async fn read_checked(forge: &dyn StackForge, scope: &StackScope, now_ms: i64) -> Result<StackReading, Vec<StackBlock>> {
    match forge.read(scope, now_ms).await {
        StackOutcome::Read(reading) if reading.scope == *scope && reading.account.eq_ignore_ascii_case(&scope.account) => Ok(reading),
        StackOutcome::Read(reading) => {
            Err(vec![StackBlock::AccountChanged { expected: scope.account.clone(), current: reading.account }])
        }
        StackOutcome::AccountChanged(current) => Err(vec![StackBlock::AccountChanged { expected: scope.account.clone(), current }]),
        StackOutcome::Limited(why) | StackOutcome::Unavailable(why) => Err(vec![StackBlock::Unavailable(why)]),
        StackOutcome::Forbidden(why) => Err(vec![StackBlock::Forbidden(why)]),
    }
}

fn files_minus(a: &[String], b: &[String]) -> Vec<String> {
    let b: BTreeSet<&String> = b.iter().collect();
    a.iter().filter(|f| !b.contains(f)).cloned().collect()
}

fn commits_minus(a: &[String], b: &[String]) -> Vec<String> {
    let b: BTreeSet<String> = b.iter().map(|c| c.to_ascii_lowercase()).collect();
    a.iter().filter(|c| !b.contains(&c.to_ascii_lowercase())).cloned().collect()
}

/// Construit l'aperçu de `step` sur une lecture fraîche ; lectures seulement.
async fn build_preview(
    forge: &dyn StackForge,
    reading: &StackReading,
    projection: &StackProjection,
    step: &Step,
    inputs: &StackInputs<'_>,
    now_ms: i64,
) -> Result<OpPreview, Vec<StackBlock>> {
    let scope = &reading.scope;
    if matches!(step, Step::Squash { .. } | Step::FixLink { .. }) || !projection.steps.contains(step) {
        return Err(vec![StackBlock::NotProposed]);
    }
    let Some(layer) = projection.chain.iter().find(|l| l.obs.pr.same(step.pr())) else {
        return Err(vec![StackBlock::NotProposed]);
    };
    let compare = |base: String, head: String| async move { forge.compare(scope, &base, &head).await.map_err(|e| vec![forge_block(e)]) };
    let obs = &layer.obs;
    let parent = layer.merged_parent.clone();
    let parent_obs = parent.as_ref().and_then(|p| reading.layer(p));
    let parent_commit = parent_obs.and_then(|p| parent_commit(inputs, p));
    let mut blocks = Vec::new();
    let (kind, base_before, base_after, head_ref, head_sha, before, after) = match step {
        Step::Retarget { to_base_ref, .. } => {
            let before = compare(obs.base_ref.clone(), obs.head_sha.clone()).await?;
            let after = compare(to_base_ref.clone(), obs.head_sha.clone()).await?;
            let kind = OpKind::Retarget { to_base_ref: to_base_ref.clone() };
            (kind, obs.base_ref.clone(), to_base_ref.clone(), obs.head_ref.clone(), obs.head_sha.clone(), before, after)
        }
        Step::Revalidate { .. } => {
            let Some(parent_obs) = parent_obs else {
                return Err(vec![StackBlock::Incomplete]);
            };
            let old_base = squash_of(inputs, &parent_obs.pr).map(|r| r.head_sha.clone()).unwrap_or_else(|| parent_obs.head_sha.clone());
            let before = compare(old_base, obs.head_sha.clone()).await?;
            let after = compare(obs.base_ref.clone(), obs.head_sha.clone()).await?;
            (OpKind::Revalidate, parent_obs.head_ref.clone(), obs.base_ref.clone(), obs.head_ref.clone(), obs.head_sha.clone(), before, after)
        }
        Step::CreateChild { head_ref, .. } => {
            let Some(candidate) = reading.candidates.iter().find(|c| c.head_ref == *head_ref) else {
                return Err(vec![StackBlock::NotProposed]);
            };
            if let Some(existing) = reading.layers.iter().find(|l| l.open() && l.same_repo_head() && l.head_ref == *head_ref) {
                blocks.push(StackBlock::Duplicate { pr: Some(existing.pr.clone()) });
            }
            let after = compare(obs.head_sha.clone(), candidate.head_sha.clone()).await?;
            if after.behind_by > 0 {
                blocks.push(StackBlock::NotOnParent);
            } else if after.ahead_by == 0 {
                blocks.push(StackBlock::NothingToPropose);
            }
            let title = tr_format!("Stacked on {}", "Empilée sur {}", obs.pr.label());
            let kind = OpKind::CreateChild { head_ref: head_ref.clone(), title };
            let before = Comparison { base: obs.head_sha.clone(), head_sha: obs.head_sha.clone(), complete: true, ..Default::default() };
            (kind, String::new(), obs.head_ref.clone(), head_ref.clone(), candidate.head_sha.clone(), before, after)
        }
        Step::Squash { .. } | Step::FixLink { .. } => return Err(vec![StackBlock::NotProposed]),
    };
    let reintroduced = if matches!(kind, OpKind::CreateChild { .. }) { Vec::new() } else { commits_minus(&after.commits, &before.commits) };
    if !reintroduced.is_empty() {
        blocks.push(StackBlock::RewriteRequired { reintroduced: reintroduced.len() });
    }
    if !before.complete || !after.complete || !reading.complete {
        blocks.push(StackBlock::Incomplete);
    }
    let caps = forge.capabilities();
    let allowed = match kind {
        OpKind::Retarget { .. } => caps.conditional_retarget,
        OpKind::CreateChild { .. } => caps.create_child,
        OpKind::Revalidate => true,
    };
    if !allowed {
        blocks.push(StackBlock::Unsupported(production_refusal()));
    }
    let mut preview = OpPreview {
        scope: scope.clone(),
        layer: obs.pr.clone(),
        kind,
        parent,
        parent_commit,
        base_ref_before: base_before,
        base_ref_after: base_after,
        head_ref,
        head_sha,
        added_files: files_minus(&after.files, &before.files),
        removed_files: files_minus(&before.files, &after.files),
        before,
        after,
        reintroduced,
        relations: projection.relations(),
        blocks,
        at_ms: now_ms,
        fingerprint: String::new(),
    };
    preview.fingerprint = preview.digest();
    Ok(preview)
}

/// Prépare l'aperçu de `step` : lecture fraîche, projection, comparaisons. Aucun effet.
pub async fn prepare(forge: &dyn StackForge, scope: &StackScope, step: &Step, inputs: StackInputs<'_>, now_ms: i64) -> Result<OpPreview, Vec<StackBlock>> {
    let reading = read_checked(forge, scope, now_ms).await?;
    let projection = project(&reading, inputs);
    build_preview(forge, &reading, &projection, step, &inputs, now_ms).await
}

/// Ce qui a divergé entre l'aperçu consenti et une relecture.
pub fn drift(consented: &OpPreview, fresh: &OpPreview) -> Vec<StackBlock> {
    let mut out = Vec::new();
    if !consented.head_sha.eq_ignore_ascii_case(&fresh.head_sha) || consented.head_ref != fresh.head_ref {
        out.push(StackBlock::HeadChanged);
    }
    if consented.base_ref_before != fresh.base_ref_before
        || consented.base_ref_after != fresh.base_ref_after
        || consented.before != fresh.before
        || consented.after != fresh.after
    {
        out.push(StackBlock::BaseChanged);
    }
    if consented.relations != fresh.relations || consented.parent != fresh.parent || consented.parent_commit != fresh.parent_commit {
        out.push(StackBlock::RelationChanged);
    }
    out
}

fn revalidation_of(preview: &OpPreview, now_ms: i64) -> Option<Revalidation> {
    Some(Revalidation {
        pr: preview.layer.clone(),
        account: preview.scope.account.clone(),
        parent: preview.parent.clone()?,
        parent_commit: preview.parent_commit.clone()?,
        base_ref: preview.base_ref_after.clone(),
        head_sha: preview.head_sha.clone(),
        files: preview.after.files.clone(),
        at_ms: now_ms,
    })
}

fn receipt(preview: &OpPreview, kind: ReceiptKind, now_ms: i64) -> StackReceipt {
    StackReceipt {
        scope_key: preview.scope.key(),
        account: preview.scope.account.clone(),
        profile: preview.scope.profile.clone(),
        layer: preview.layer.clone(),
        kind,
        head_sha: preview.head_sha.clone(),
        fingerprint: preview.fingerprint.clone(),
        at_ms: now_ms,
    }
}

fn to_verify(reason: impl Into<String>) -> OpResult {
    OpResult::ToVerify { reason: reason.into() }
}

fn lost(why: &str) -> OpResult {
    to_verify(tr_format!(
        "GitHub did not answer ({why}). Read the stack again before any other action.",
        "GitHub n’a pas répondu ({why}). Relis la pile avant toute autre action."
    ))
}

/// Ce qu'une relecture montre de l'opération de `preview` ; `announced` : la forge l'a confirmée.
fn settle(reading: &StackReading, preview: &OpPreview, announced: bool, now_ms: i64) -> OpResult {
    match &preview.kind {
        OpKind::Revalidate => OpResult::NotApplied,
        OpKind::Retarget { to_base_ref } => {
            let Some(layer) = reading.layer(&preview.layer) else {
                return to_verify(tr("The pull request could not be read back", "La pull request n’a pas pu être relue"));
            };
            let same_head = layer.head_sha.eq_ignore_ascii_case(&preview.head_sha);
            if layer.base_ref == *to_base_ref && same_head {
                match revalidation_of(preview, now_ms) {
                    Some(revalidation) => OpResult::Done(receipt(
                        preview,
                        ReceiptKind::Retargeted { from: preview.base_ref_before.clone(), to: to_base_ref.clone(), revalidation },
                        now_ms,
                    )),
                    None => to_verify(tr("The parent merge is unknown", "La fusion du parent est inconnue")),
                }
            } else if layer.base_ref == preview.base_ref_before && same_head && !announced {
                OpResult::NotApplied
            } else {
                to_verify(tr("GitHub shows another base or head than expected", "GitHub montre une autre base ou une autre tête que prévu"))
            }
        }
        OpKind::CreateChild { head_ref, .. } => {
            let found: Vec<&LayerObs> = reading
                .layers
                .iter()
                .filter(|l| l.open() && l.same_repo_head() && l.head_ref == *head_ref && l.base_ref == preview.base_ref_after)
                .collect();
            match found.as_slice() {
                [child] if child.head_sha.eq_ignore_ascii_case(&preview.head_sha) => OpResult::Done(receipt(
                    preview,
                    ReceiptKind::ChildCreated { child: child.pr.clone(), base_ref: preview.base_ref_after.clone(), head_ref: head_ref.clone() },
                    now_ms,
                )),
                [] if !announced => OpResult::NotApplied,
                _ => to_verify(tr("GitHub shows another child pull request than expected", "GitHub montre une autre PR enfant que prévu")),
            }
        }
    }
}

/// Confirme `preview` : relit, revérifie tout, puis une seule opération ; un effet n'est rendu
/// qu'après relecture.
pub async fn execute(forge: &dyn StackForge, scope: &StackScope, preview: &OpPreview, inputs: StackInputs<'_>, now_ms: i64) -> OpResult {
    if !preview.intact() {
        return OpResult::Refused(vec![StackBlock::FingerprintMismatch]);
    }
    if preview.scope != *scope {
        return OpResult::Refused(vec![StackBlock::Scope(
            tr("The account, profile or pull request changed", "Le compte, le profil ou la pull request a changé").into(),
        )]);
    }
    if !preview.blocks.is_empty() {
        return OpResult::Refused(preview.blocks.clone());
    }
    let reading = match read_checked(forge, scope, now_ms).await {
        Ok(reading) => reading,
        Err(blocks) => return OpResult::Refused(blocks),
    };
    let projection = project(&reading, inputs);
    let fresh = match build_preview(forge, &reading, &projection, &preview.step(), &inputs, now_ms).await {
        Ok(fresh) => fresh,
        Err(mut blocks) => {
            if blocks == [StackBlock::NotProposed] {
                blocks.push(StackBlock::RelationChanged);
            }
            return OpResult::Refused(blocks);
        }
    };
    let mut blocks = drift(preview, &fresh);
    for block in fresh.blocks {
        if !blocks.contains(&block) {
            blocks.push(block);
        }
    }
    if !blocks.is_empty() {
        return OpResult::Refused(blocks);
    }
    let announced = match &preview.kind {
        OpKind::Revalidate => {
            return match revalidation_of(preview, now_ms) {
                Some(r) => OpResult::Done(receipt(preview, ReceiptKind::Revalidated(r), now_ms)),
                None => OpResult::Refused(vec![StackBlock::Incomplete]),
            };
        }
        OpKind::Retarget { to_base_ref } => {
            let request = RetargetRequest {
                pr: preview.layer.clone(),
                account: scope.account.clone(),
                expected_head_sha: preview.head_sha.clone(),
                expected_base_ref: preview.base_ref_before.clone(),
                to_base_ref: to_base_ref.clone(),
                fingerprint: preview.fingerprint.clone(),
            };
            match forge.retarget(&request).await {
                Ok(RetargetReply::Retargeted) => true,
                Ok(RetargetReply::Refused(why)) => return OpResult::Refused(vec![StackBlock::Refused(why)]),
                Err(StackForgeError::Lost(why)) => return lost(&why),
                Err(error) => return OpResult::Refused(vec![forge_block(error)]),
            }
        }
        OpKind::CreateChild { head_ref, title } => {
            let parent_head = reading.layer(&preview.layer).map(|l| l.head_sha.clone()).unwrap_or_default();
            let request = ChildRequest {
                parent: preview.layer.clone(),
                account: scope.account.clone(),
                base_ref: preview.base_ref_after.clone(),
                expected_base_sha: parent_head,
                head_ref: head_ref.clone(),
                expected_head_sha: preview.head_sha.clone(),
                title: title.clone(),
                draft: true,
                fingerprint: preview.fingerprint.clone(),
            };
            match forge.create_child(&request).await {
                Ok(ChildReply::Created { .. }) => true,
                Ok(ChildReply::Refused(why)) => return OpResult::Refused(vec![StackBlock::Refused(why)]),
                Err(StackForgeError::Lost(why)) => return lost(&why),
                Err(error) => return OpResult::Refused(vec![forge_block(error)]),
            }
        }
    };
    match read_checked(forge, scope, now_ms).await {
        Ok(reading) => settle(&reading, preview, announced, now_ms),
        Err(_) => to_verify(tr(
            "GitHub accepted the operation but it could not be read back. Read the stack again.",
            "GitHub a accepté l’opération mais la relecture a échoué. Relis la pile.",
        )),
    }
}

/// Relit après un effet incertain. Lecture seule : aucune opération n'est renvoyée d'ici.
pub async fn reconcile(forge: &dyn StackForge, scope: &StackScope, preview: &OpPreview, now_ms: i64) -> OpResult {
    match read_checked(forge, scope, now_ms).await {
        Ok(reading) => settle(&reading, preview, false, now_ms),
        Err(blocks) => to_verify(blocks.first().map(StackBlock::text).unwrap_or_default()),
    }
}

#[cfg(test)]
mod tests;
