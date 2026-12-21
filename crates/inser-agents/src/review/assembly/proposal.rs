//! US33 · T163 : la proposition d'assemblage, immuable. Elle liste les prérequis de chaque
//! dépendant, la tentative retenue de chaque producteur (toutes les tentatives de la mission
//! restent lisibles dans l'instantané de l'hôte), les contrôles, les plafonds globaux et ce qui
//! bloque. Son empreinte couvre tout son contenu ; une autre tentative retenue produit une
//! nouvelle version, jamais une modification de celle-ci.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use super::merge::{FileConflict, MergeIssue, digest_files, merge, sha_hex};
use crate::harness::assembly::{
    AttemptOutcome, AttemptRef, AttemptView, CheckSpec, Digest, Files, LimitOffer, LimitRequest, MissionSnapshot, ProposalKey, ProposalRequest,
};

/// Ce qui empêche de valider la proposition ou d'admettre un dépendant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum Blocker {
    /// Le graphe déclaré contient un cycle.
    Cycle { nodes: Vec<String> },
    /// Un prérequis nommé n'existe pas dans la mission.
    UnknownPrerequisite { node: String, missing: String },
    /// Aucun dépendant à admettre.
    NoDependent,
    /// Un producteur n'a aucune tentative.
    MissingAttempt { node: String },
    /// La dernière tentative d'un producteur n'a pas réussi.
    NotSucceeded { node: String, attempt: u32, outcome: AttemptOutcome },
    /// La tentative n'a pas travaillé sur la base de la mission.
    BaseMismatch { node: String, attempt: u32 },
    /// La tentative n'a pas de point final vérifiable.
    MissingCheckpoint { node: String, attempt: u32 },
    Conflict(FileConflict),
    TooLarge { path: String },
    /// Aucun contrôle n'est prévu sur la copie : aucune preuve ne serait possible.
    NoChecks,
    /// Un plafond obligatoire est inconnu ou non garanti par l'hôte.
    LimitUnavailable { name: String },
}

/// La tentative retenue d'un producteur.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RetainedAttempt {
    pub node: String,
    pub title: String,
    pub attempt: u32,
    pub task_id: String,
    pub checkpoint: Option<String>,
    /// Empreinte des fichiers de la tentative.
    pub digest: Digest,
}

/// Prérequis d'un dépendant (transitifs, triés).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Prerequisites {
    pub dependent: String,
    pub title: String,
    pub after: Vec<String>,
}

/// Une proposition versionnée. Champs privés : aucun code ne la modifie après sa création.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Proposal {
    key: ProposalKey,
    mission: String,
    base: Digest,
    supersedes: Option<u32>,
    prerequisites: Vec<Prerequisites>,
    retained: Vec<RetainedAttempt>,
    checks: Vec<CheckSpec>,
    limits: Vec<LimitOffer>,
    /// Empreinte du contenu assemblé, seulement sans conflit.
    expected: Option<Digest>,
    blockers: Vec<Blocker>,
    #[serde(skip)]
    digest: Digest,
}

/// Le graphe lu : dépendants (puits ayant des prérequis), producteurs (leurs prérequis
/// transitifs) et les défauts du graphe.
struct Graph {
    dependents: Vec<Prerequisites>,
    producers: Vec<String>,
    blockers: Vec<Blocker>,
}

fn graph(snapshot: &MissionSnapshot) -> Graph {
    let known: BTreeSet<&str> = snapshot.nodes.iter().map(|n| n.id.as_str()).collect();
    let mut blockers = Vec::new();
    for node in &snapshot.nodes {
        for p in &node.after {
            if !known.contains(p.as_str()) {
                blockers.push(Blocker::UnknownPrerequisite { node: node.id.clone(), missing: p.clone() });
            }
        }
    }
    let after: BTreeMap<&str, Vec<&str>> =
        snapshot.nodes.iter().map(|n| (n.id.as_str(), n.after.iter().map(String::as_str).filter(|p| known.contains(p)).collect())).collect();
    // Cycle : parcours en profondeur avec pile des nœuds ouverts.
    fn visit<'a>(n: &'a str, after: &BTreeMap<&'a str, Vec<&'a str>>, open: &mut Vec<&'a str>, done: &mut BTreeSet<&'a str>) -> Option<Vec<String>> {
        if done.contains(n) {
            return None;
        }
        if let Some(i) = open.iter().position(|o| *o == n) {
            return Some(open[i..].iter().map(|s| s.to_string()).collect());
        }
        open.push(n);
        for p in after.get(n).into_iter().flatten() {
            if let Some(cycle) = visit(p, after, open, done) {
                return Some(cycle);
            }
        }
        open.pop();
        done.insert(n);
        None
    }
    let mut done = BTreeSet::new();
    for n in after.keys() {
        if let Some(nodes) = visit(n, &after, &mut vec![], &mut done) {
            blockers.push(Blocker::Cycle { nodes });
            return Graph { dependents: vec![], producers: vec![], blockers };
        }
    }
    let required: BTreeSet<&str> = after.values().flatten().copied().collect();
    let mut dependents = Vec::new();
    let mut producers = BTreeSet::new();
    for node in snapshot.nodes.iter().filter(|n| !n.after.is_empty() && !required.contains(n.id.as_str())) {
        let mut all = BTreeSet::new();
        let mut stack: Vec<&str> = after[node.id.as_str()].clone();
        while let Some(p) = stack.pop() {
            if all.insert(p) {
                stack.extend(after[p].iter().copied());
            }
        }
        producers.extend(all.iter().copied());
        dependents.push(Prerequisites { dependent: node.id.clone(), title: node.title.clone(), after: all.into_iter().map(str::to_string).collect() });
    }
    if dependents.is_empty() {
        blockers.push(Blocker::NoDependent);
    }
    // Ordre de déclaration des producteurs, pour un affichage stable.
    let producers = snapshot.nodes.iter().map(|n| n.id.clone()).filter(|id| producers.contains(id.as_str())).collect();
    Graph { dependents, producers, blockers }
}

/// La dernière tentative d'une étape.
pub fn latest<'a>(snapshot: &'a MissionSnapshot, node: &str) -> Option<&'a AttemptView> {
    snapshot.attempts.iter().filter(|a| a.node == node).max_by_key(|a| a.attempt)
}

/// Toutes les tentatives d'une étape, la plus ancienne d'abord (elles restent lisibles).
pub fn attempts_of<'a>(snapshot: &'a MissionSnapshot, node: &str) -> Vec<&'a AttemptView> {
    let mut all: Vec<&AttemptView> = snapshot.attempts.iter().filter(|a| a.node == node).collect();
    all.sort_by_key(|a| a.attempt);
    all
}

/// L'identité complète d'une tentative : numéro, point final et empreinte de ses fichiers.
pub fn ref_of(a: &AttemptView) -> AttemptRef {
    AttemptRef { node: a.node.clone(), attempt: a.attempt, checkpoint: a.checkpoint.clone(), digest: digest_files(&a.files) }
}

/// La demande à adresser à l'hôte : la dernière tentative de chaque producteur.
pub fn request_for(snapshot: &MissionSnapshot) -> ProposalRequest {
    let retained = graph(snapshot).producers.iter().filter_map(|p| latest(snapshot, p).map(ref_of)).collect();
    ProposalRequest { mission: snapshot.mission.clone(), retained }
}

/// Le contenu assemblé attendu de l'instantané pour les tentatives `retained`.
pub fn assemble(snapshot: &MissionSnapshot, retained: &[AttemptRef]) -> super::merge::Merged {
    let parts: Vec<(String, &Files)> = retained
        .iter()
        .filter_map(|r| snapshot.attempts.iter().find(|a| a.node == r.node && a.attempt == r.attempt).map(|a| (a.node.clone(), &a.files)))
        .collect();
    merge(&snapshot.base_files, &parts)
}

impl Proposal {
    /// Rédige la proposition de `snapshot` sous l'identité `key` donnée par l'hôte.
    pub fn draft(snapshot: &MissionSnapshot, key: ProposalKey, supersedes: Option<u32>) -> Self {
        let g = graph(snapshot);
        let mut blockers = g.blockers;
        let title = |id: &str| snapshot.nodes.iter().find(|n| n.id == id).map(|n| n.title.clone()).unwrap_or_else(|| id.to_string());
        let mut retained = Vec::new();
        let mut refs = Vec::new();
        for p in &g.producers {
            let Some(a) = latest(snapshot, p) else {
                blockers.push(Blocker::MissingAttempt { node: p.clone() });
                continue;
            };
            if a.outcome != AttemptOutcome::Succeeded {
                blockers.push(Blocker::NotSucceeded { node: p.clone(), attempt: a.attempt, outcome: a.outcome.clone() });
            }
            if a.base != snapshot.base {
                blockers.push(Blocker::BaseMismatch { node: p.clone(), attempt: a.attempt });
            }
            if a.checkpoint.as_deref().is_none_or(str::is_empty) {
                blockers.push(Blocker::MissingCheckpoint { node: p.clone(), attempt: a.attempt });
            }
            refs.push(ref_of(a));
            retained.push(RetainedAttempt {
                node: p.clone(),
                title: title(p),
                attempt: a.attempt,
                task_id: a.task_id.clone(),
                checkpoint: a.checkpoint.clone(),
                digest: digest_files(&a.files),
            });
        }
        let merged = assemble(snapshot, &refs);
        for issue in &merged.issues {
            blockers.push(match issue {
                MergeIssue::Conflict(c) => Blocker::Conflict(c.clone()),
                MergeIssue::TooLarge { path } => Blocker::TooLarge { path: path.clone() },
            });
        }
        if snapshot.checks.is_empty() {
            blockers.push(Blocker::NoChecks);
        }
        for limit in snapshot.limits.iter().filter(|l| l.mandatory && l.firm().is_none()) {
            blockers.push(Blocker::LimitUnavailable { name: limit.name.clone() });
        }
        let expected = merged.issues.is_empty().then(|| digest_files(&merged.files));
        let mut proposal = Self {
            key,
            mission: snapshot.mission.clone(),
            base: snapshot.base.clone(),
            supersedes,
            prerequisites: g.dependents,
            retained,
            checks: snapshot.checks.clone(),
            limits: snapshot.limits.clone(),
            expected,
            blockers,
            digest: String::new(),
        };
        proposal.digest = proposal.compute_digest();
        proposal
    }

    fn compute_digest(&self) -> Digest {
        sha_hex(serde_json::to_string(self).unwrap_or_default().as_bytes())
    }

    /// L'empreinte correspond toujours au contenu.
    pub fn intact(&self) -> bool {
        self.digest == self.compute_digest()
    }

    pub fn key(&self) -> &ProposalKey {
        &self.key
    }
    pub fn version(&self) -> u32 {
        self.key.version
    }
    pub fn mission(&self) -> &str {
        &self.mission
    }
    pub fn base(&self) -> &str {
        &self.base
    }
    pub fn supersedes(&self) -> Option<u32> {
        self.supersedes
    }
    pub fn prerequisites(&self) -> &[Prerequisites] {
        &self.prerequisites
    }
    pub fn dependents(&self) -> impl Iterator<Item = &str> {
        self.prerequisites.iter().map(|p| p.dependent.as_str())
    }
    pub fn retained(&self) -> &[RetainedAttempt] {
        &self.retained
    }
    pub fn retained_refs(&self) -> Vec<AttemptRef> {
        self.retained
            .iter()
            .map(|r| AttemptRef { node: r.node.clone(), attempt: r.attempt, checkpoint: r.checkpoint.clone(), digest: r.digest.clone() })
            .collect()
    }
    pub fn checks(&self) -> &[CheckSpec] {
        &self.checks
    }
    pub fn limits(&self) -> &[LimitOffer] {
        &self.limits
    }
    pub fn expected(&self) -> Option<&str> {
        self.expected.as_deref()
    }
    pub fn blockers(&self) -> &[Blocker] {
        &self.blockers
    }
    pub fn digest(&self) -> &str {
        &self.digest
    }
    /// Sans blocage : validable.
    pub fn ready(&self) -> bool {
        self.blockers.is_empty() && self.expected.is_some()
    }
    /// Les plafonds fermes à réserver (tous ceux que l'hôte garantit).
    pub fn limit_requests(&self) -> Vec<LimitRequest> {
        self.limits.iter().filter_map(|l| l.firm().map(|amount| LimitRequest { name: l.name.clone(), unit: l.unit.clone(), amount })).collect()
    }
    /// Les étapes dont une nouvelle tentative peut lever un blocage.
    pub fn retryable(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let mut push = |n: &str| {
            if !out.iter().any(|o| o == n) {
                out.push(n.to_string());
            }
        };
        for b in &self.blockers {
            match b {
                Blocker::NotSucceeded { node, outcome, .. } if *outcome != AttemptOutcome::Running => push(node),
                Blocker::BaseMismatch { node, .. } | Blocker::MissingCheckpoint { node, .. } => push(node),
                // Le dernier producteur cité dans un conflit est celui qu'on refait.
                Blocker::Conflict(c) => {
                    if let Some(n) = c.nodes.last() {
                        push(n)
                    }
                }
                _ => {}
            }
        }
        out
    }
}
