//! US31 · T155 : les preuves de chaque essai d'une comparaison, projetées par version. Pur.
//!
//! S'appuie sur le groupe durable d'US30 ([`ComparisonGroup`], [`ComparisonGroup::attempt_refs`])
//! sans le réécrire : les preuves sont un reçu indépendant ([`EvidenceFile`]), une entrée par
//! tentative, liée à son identifiant de tâche et à la racine de sa copie.
//!
//! - **Base** : la révision Git du groupe, prouvée sur la copie avant l'admission (US30). La base
//!   du dépôt ombre (`Changes.base`, `task.created.base`) n'y est jamais associée.
//! - **Diff** : version = checkpoint du dépôt ombre ([`DiffVersion`]) ; un diff calculé sur une
//!   autre racine que la copie de la tentative est refusé.
//! - **Test** : joint seulement sur une version déjà lue de cette tentative ; ancien dès que la
//!   copie change, non confirmé tant que la version actuelle n'est pas relue. Sa provenance
//!   (hôte ou simulation locale) reste attachée.
//! - **Contrôle relevé** : `goal.checked` du journal ([`HostCheck`]), sur l'arbre Git testé. Faute
//!   de lien démontré entre cet arbre et un checkpoint (commit), il reste une observation sur sa
//!   propre révision : jamais un test à jour, jamais comparable ni classé. Un checkpoint enregistré
//!   ensuite est signalé. « Non relevé » (aucun contrôle lu) et « non exécuté » (ignoré par
//!   l'hôte) sont deux indications distinctes.
//! - **Modèle** : seul le relevé du journal prouve le modèle effectif ; le modèle demandé est
//!   montré à part.
//! - **Coût, durées** : facultatifs ; un inconnu n'est jamais zéro ([`crate::usage_summary::attempt`]).
//!
//! Aucun gagnant : [`rank`] ne classe que les valeurs comparables et dit ce qu'il laisse de côté.
//! Contrat US32 : [`Board::reviewed`].

use std::collections::BTreeMap;

use inser_core::i18n::tr;
use inser_core::tr_format;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::catalog::folder_key;
use crate::harness::{Changes, JournalEvent};
use crate::new_session::comparison::{AttemptRef, AttemptState, ComparisonGroup};
use crate::thread::changes::versions::{
    CHECKPOINT_MOVES, CheckOutcome, CheckRun, CheckStatus, CommandAgreement, DiffVersion, GOAL_CHECKED, HostCheck, HostVerdict,
    ProofOrigin, agreement, check_status, diff_version, host_check,
};
use crate::thread::context_usage::{context_kinds, context_report};
use crate::usage_summary::attempt::{AttemptCost, AttemptDurations, AttemptMeasure, AttemptTotals, CostOrigin, attempt_totals, cost_cmp};

/// Version du fichier de preuves. Un fichier plus récent reste en lecture seule.
pub const EVIDENCE_VERSION: u32 = 1;

const TURN_START: &str = "turn.started";
const TURN_ENDS: [&str; 3] = ["turn.finished", "turn.failed", "turn.interrupted"];
/// Les contrôles relevés gardés par tentative (les plus récents).
const HOST_CHECKS_MAX: usize = 6;

/// Le modèle effectif, tel que le journal de la tâche l'a relevé.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ObservedModel {
    pub id: String,
    pub seq: i64,
    pub kind: String,
}

/// Le diff lu d'une tentative, à une version donnée.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffEvidence {
    pub version: DiffVersion,
    pub files: usize,
    pub add: u64,
    pub del: u64,
    #[serde(default)]
    pub truncated: bool,
    pub read_at_ms: i64,
}

impl DiffEvidence {
    fn same(&self, other: &Self) -> bool {
        (&self.version, self.files, self.add, self.del, self.truncated) == (&other.version, other.files, other.add, other.del, other.truncated)
    }
}

/// Les preuves d'une tentative.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttemptEvidence {
    pub attempt_id: String,
    pub task_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_model: Option<ObservedModel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff: Option<DiffEvidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<CheckRun>,
    #[serde(default)]
    pub durations: AttemptDurations,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<AttemptCost>,
    /// Les contrôles relevés par l'hôte (`goal.checked`), chacun sur son propre arbre.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub host_checks: Vec<HostCheck>,
    pub updated_at_ms: i64,
    /// Champs d'une version ultérieure, gardés tels quels.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// Le reçu persisté des preuves d'un groupe, distinct de l'enveloppe d'US30.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EvidenceFile {
    pub version: u32,
    pub group_id: String,
    pub profile: String,
    #[serde(default)]
    pub attempts: BTreeMap<String, AttemptEvidence>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// Pourquoi une preuve n'est pas jointe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EvidenceRefusal {
    UnknownAttempt,
    NoTask,
    OtherTask,
    NotReady,
    OtherCopy { expected: Option<String>, found: String },
    Incomplete,
    VersionUnseen { ran_on: String },
    InvalidCost,
}

impl EvidenceRefusal {
    pub fn text(&self) -> String {
        match self {
            Self::UnknownAttempt => tr("This trial isn’t part of the comparison.", "Cet essai ne fait pas partie de la comparaison.").into(),
            Self::NoTask => tr("This trial hasn’t started: there is nothing to read.", "Cet essai n’a pas démarré : rien à lire.").into(),
            Self::OtherTask => tr("This proof belongs to another session.", "Cette preuve appartient à une autre session.").into(),
            Self::NotReady => tr("The diff isn’t ready yet.", "Le diff n’est pas encore prêt.").into(),
            Self::OtherCopy { expected, found } => tr_format!(
                "This diff was computed on {found}, not on the trial’s copy ({}).",
                "Ce diff a été calculé sur {found}, pas sur la copie de l’essai ({}).",
                expected.clone().unwrap_or_else(|| tr("none", "aucune").into())
            ),
            Self::Incomplete => tr(
                "A test proof needs its command, environment and version.",
                "Une preuve de test exige sa commande, son environnement et sa version.",
            )
            .into(),
            Self::VersionUnseen { ran_on } => tr_format!(
                "Version {ran_on} of this trial hasn’t been read: the result can’t be linked to its diff.",
                "La version {ran_on} de cet essai n’a pas été lue : le résultat ne peut pas être relié à son diff."
            ),
            Self::InvalidCost => tr("This cost has no valid amount or currency.", "Ce coût n’a pas de montant ou de devise valide.").into(),
        }
    }
}

fn attempt_prefix(group_id: &str, variant: usize) -> String {
    format!("{group_id}-v{}-a", variant + 1)
}

impl EvidenceFile {
    pub fn new(group: &ComparisonGroup, _now: i64) -> Self {
        Self { version: EVIDENCE_VERSION, group_id: group.group_id.clone(), profile: group.profile.clone(), attempts: BTreeMap::new(), extra: Map::new() }
    }

    /// Chaque preuve vise une tentative du groupe et sa tâche exacte.
    pub fn consistent(&self, group: &ComparisonGroup) -> bool {
        self.version == EVIDENCE_VERSION
            && self.group_id == group.group_id
            && self.profile == group.profile
            && self.attempts.iter().all(|(id, e)| {
                id == &e.attempt_id && group.find(id).is_some_and(|(_, a)| a.task_id.as_deref() == Some(e.task_id.as_str()))
            })
    }

    fn entry(&mut self, r: &AttemptRef, now: i64) -> Result<&mut AttemptEvidence, EvidenceRefusal> {
        let suffix = r.attempt_id.strip_prefix(&attempt_prefix(&self.group_id, r.variant));
        if r.group_id != self.group_id || r.profile != self.profile || suffix.is_none_or(|n| n.parse::<usize>().is_err()) {
            return Err(EvidenceRefusal::UnknownAttempt);
        }
        let task = r.task_id.clone().ok_or(EvidenceRefusal::NoTask)?;
        let entry = self.attempts.entry(r.attempt_id.clone()).or_insert_with(|| AttemptEvidence {
            attempt_id: r.attempt_id.clone(),
            task_id: task.clone(),
            observed_model: None,
            diff: None,
            check: None,
            durations: AttemptDurations::default(),
            cost: None,
            host_checks: Vec::new(),
            updated_at_ms: now,
            extra: Map::new(),
        });
        if entry.task_id != task {
            return Err(EvidenceRefusal::OtherTask);
        }
        Ok(entry)
    }

    /// Le diff lu de la tentative. `Ok(false)` : rien de nouveau.
    pub fn note_diff(&mut self, r: &AttemptRef, changes: &Changes, now: i64) -> Result<bool, EvidenceRefusal> {
        self.entry(r, now).map(|_| ())?;
        let version = diff_version(changes).ok_or(EvidenceRefusal::NotReady)?;
        if r.copy_root.as_deref().is_none_or(|root| folder_key(root) != folder_key(&version.root)) {
            return Err(EvidenceRefusal::OtherCopy { expected: r.copy_root.clone(), found: version.root });
        }
        let (add, del) = crate::derive::totals(&changes.files);
        let read = DiffEvidence { version, files: changes.files.len(), add, del, truncated: changes.truncated, read_at_ms: now };
        let e = self.entry(r, now)?;
        if e.diff.as_ref().is_some_and(|d| d.same(&read)) {
            return Ok(false);
        }
        e.diff = Some(read);
        e.updated_at_ms = now;
        Ok(true)
    }

    /// Le modèle effectif et les durées, relevés dans le journal de la tâche.
    pub fn note_journal(&mut self, r: &AttemptRef, events: &[JournalEvent], engine: &str, now: i64) -> Result<bool, EvidenceRefusal> {
        let e = self.entry(r, now)?;
        let task = e.task_id.clone();
        let model = observed_model(events, &task, engine).or_else(|| e.observed_model.clone());
        let read = durations_of(events, &task);
        let durations = AttemptDurations {
            elapsed_ms: read.elapsed_ms.or(e.durations.elapsed_ms),
            agent_ms: read.agent_ms.or(e.durations.agent_ms),
        };
        if model == e.observed_model && durations == e.durations {
            return Ok(false);
        }
        e.observed_model = model;
        e.durations = durations;
        e.updated_at_ms = now;
        Ok(true)
    }

    /// Joint un résultat de test, seulement sur une version déjà lue de cette tentative.
    pub fn attach_check(&mut self, r: &AttemptRef, run: CheckRun, now: i64) -> Result<bool, EvidenceRefusal> {
        let e = self.entry(r, now)?;
        if !run.complete() {
            return Err(EvidenceRefusal::Incomplete);
        }
        if e.diff.as_ref().is_none_or(|d| d.version.key() != run.ran_on) {
            return Err(EvidenceRefusal::VersionUnseen { ran_on: run.ran_on });
        }
        let same = e.check.as_ref().is_some_and(|c| CheckRun { recorded_at_ms: run.recorded_at_ms, ..c.clone() } == run);
        if same {
            return Ok(false);
        }
        e.check = Some(run);
        e.updated_at_ms = now;
        Ok(true)
    }

    /// Les contrôles relevés par l'hôte dans le journal de la tâche (`goal.checked`), et les
    /// checkpoints enregistrés après eux. Rien n'est effacé : un journal plus court (limite,
    /// relance) garde les contrôles déjà relevés ; une charge coupée ne remplace pas une entière.
    pub fn note_checks(&mut self, r: &AttemptRef, events: &[JournalEvent], now: i64) -> Result<bool, EvidenceRefusal> {
        let e = self.entry(r, now)?;
        let mine: Vec<&JournalEvent> = events.iter().filter(|ev| ev.task_id == e.task_id).collect();
        let mut checks = e.host_checks.clone();
        for read in mine.iter().filter_map(|ev| host_check(ev)) {
            match checks.iter_mut().find(|c| c.origin == ProofOrigin::Host && c.seq == read.seq) {
                Some(known) if known.cut && !read.cut => *known = HostCheck { followed_by: known.followed_by, ..read },
                Some(_) => {}
                None => checks.push(read),
            }
        }
        for c in checks.iter_mut().filter(|c| c.origin == ProofOrigin::Host) {
            let later = mine.iter().filter(|ev| CHECKPOINT_MOVES.contains(&ev.kind.as_str()) && ev.seq > c.seq).map(|ev| ev.seq).min();
            if let Some(seq) = later {
                c.followed_by = Some(c.followed_by.map_or(seq, |known| known.min(seq)));
            }
        }
        checks.sort_by_key(|c| c.seq);
        let excess = checks.len().saturating_sub(HOST_CHECKS_MAX);
        checks.drain(..excess);
        if checks == e.host_checks {
            return Ok(false);
        }
        e.host_checks = checks;
        e.updated_at_ms = now;
        Ok(true)
    }

    /// Fixture seulement : un contrôle simulé localement, si aucun contrôle n'est encore relevé.
    pub(crate) fn simulate_host_check(&mut self, r: &AttemptRef, check: HostCheck, now: i64) -> Result<bool, EvidenceRefusal> {
        let e = self.entry(r, now)?;
        if check.origin != ProofOrigin::LocalSimulation || !e.host_checks.is_empty() {
            return Ok(false);
        }
        e.host_checks.push(check);
        e.updated_at_ms = now;
        Ok(true)
    }

    /// Joint un coût connu ou estimé, avec son unité et son origine.
    pub fn attach_cost(&mut self, r: &AttemptRef, cost: AttemptCost, now: i64) -> Result<bool, EvidenceRefusal> {
        let e = self.entry(r, now)?;
        if !cost.valid() {
            return Err(EvidenceRefusal::InvalidCost);
        }
        if e.cost.as_ref() == Some(&cost) {
            return Ok(false);
        }
        e.cost = Some(cost);
        e.updated_at_ms = now;
        Ok(true)
    }
}

/// Les événements à lire pour les durées et le modèle effectif d'une tâche.
pub fn journal_kinds(engine: &str) -> Vec<String> {
    let mut kinds: Vec<String> = std::iter::once(TURN_START).chain(TURN_ENDS).map(String::from).collect();
    kinds.extend(context_kinds(engine));
    kinds
}

/// Les événements à lire pour les contrôles relevés par l'hôte et les checkpoints qui les suivent.
pub fn check_kinds() -> Vec<String> {
    std::iter::once(GOAL_CHECKED).chain(CHECKPOINT_MOVES).map(String::from).collect()
}

/// Le dernier modèle relevé par le moteur ; jamais celui de la demande.
pub fn observed_model(events: &[JournalEvent], task_id: &str, engine: &str) -> Option<ObservedModel> {
    let mut mine: Vec<JournalEvent> = events.iter().filter(|e| e.task_id == task_id).cloned().collect();
    mine.sort_by_key(|a| std::cmp::Reverse(a.seq));
    let mut rest = &mine[..];
    while let Some(report) = context_report(rest, engine, None) {
        if let Some(id) = report.model {
            return Some(ObservedModel { id: id.to_string(), seq: report.seq, kind: report.kind.to_string() });
        }
        let at = rest.iter().position(|e| e.seq == report.seq)?;
        rest = &rest[at + 1..];
    }
    None
}

/// Durée cumulée des tours terminés et temps écoulé du premier départ à la dernière fin.
pub fn durations_of(events: &[JournalEvent], task_id: &str) -> AttemptDurations {
    let mut starts: BTreeMap<i64, i64> = BTreeMap::new();
    let mut ends: BTreeMap<i64, i64> = BTreeMap::new();
    for e in events.iter().filter(|e| e.task_id == task_id) {
        let Some(turn) = e.turn else { continue };
        if e.kind == TURN_START {
            starts.entry(turn).and_modify(|t| *t = (*t).min(e.ts_ms)).or_insert(e.ts_ms);
        } else if TURN_ENDS.contains(&e.kind.as_str()) {
            ends.entry(turn).and_modify(|t| *t = (*t).max(e.ts_ms)).or_insert(e.ts_ms);
        }
    }
    let pairs: Vec<(i64, i64)> = starts.iter().filter_map(|(turn, s)| ends.get(turn).filter(|e| **e >= *s).map(|e| (*s, *e))).collect();
    if pairs.is_empty() {
        return AttemptDurations::default();
    }
    let agent: i64 = pairs.iter().map(|(s, e)| e - s).sum();
    let first = pairs.iter().map(|(s, _)| *s).min().unwrap_or_default();
    let last = pairs.iter().map(|(_, e)| *e).max().unwrap_or_default();
    AttemptDurations { elapsed_ms: u64::try_from(last - first).ok(), agent_ms: u64::try_from(agent).ok() }
}

/// Ce qu'une colonne signale. Chaque indication a son propre libellé.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Flag {
    Incomplete,
    BaseUnproven,
    BaseDiffers,
    DiffUnread,
    DiffOutdated,
    /// Prouvé non exécuté : l'hôte a ignoré le contrôle (ou la fixture le simule).
    NotRun,
    /// Aucun contrôle relevé : rien ne dit s'il a été exécuté.
    CheckUnreported,
    /// Un contrôle relevé sur son propre arbre, sans lien démontré avec la version du diff.
    CheckOwnTree,
    /// Un checkpoint a été enregistré après ce contrôle relevé.
    CheckSuperseded,
    /// Des résultats du contrôle relevé manquent (charge coupée par le journal).
    CheckCut,
    Stale,
    Unconfirmed,
    CommandDiffers,
    ModelUnobserved,
    PriceUnknown,
    CostEstimated,
    DurationUnmeasured,
}

impl Flag {
    pub fn label(self) -> &'static str {
        match self {
            Self::Incomplete => tr("Incomplete trial", "Essai incomplet"),
            Self::BaseUnproven => tr("Base not proven", "Base non prouvée"),
            Self::BaseDiffers => tr("Different base", "Base différente"),
            Self::DiffUnread => tr("Diff not read", "Diff non lu"),
            Self::DiffOutdated => tr("Diff changed since it was read", "Diff modifié depuis sa lecture"),
            Self::NotRun => tr("Test not run", "Test non exécuté"),
            Self::CheckUnreported => tr("Test not reported", "Test non relevé"),
            Self::CheckOwnTree => tr("Check on its own tree, not linked to the diff", "Contrôle sur son propre arbre, non relié au diff"),
            Self::CheckSuperseded => tr("Checkpoint saved after this check", "Checkpoint enregistré après ce contrôle"),
            Self::CheckCut => tr("Check results cut in the journal", "Résultats du contrôle coupés dans le journal"),
            Self::Stale => tr("Outdated result", "Résultat ancien"),
            Self::Unconfirmed => tr("Current version not read", "Version actuelle non relue"),
            Self::CommandDiffers => tr("Different test command", "Commande de test différente"),
            Self::ModelUnobserved => tr("Model used not reported", "Modèle utilisé non relevé"),
            Self::PriceUnknown => tr("Price unknown", "Tarif inconnu"),
            Self::CostEstimated => tr("Estimated cost", "Coût estimé"),
            Self::DurationUnmeasured => tr("Duration not measured", "Durée non mesurée"),
        }
    }
}

/// Une tentative précédente de la même variante, avec ses preuves.
#[derive(Debug, Clone, PartialEq)]
pub struct Earlier {
    pub attempt_id: String,
    pub state: AttemptState,
    pub reason: Option<String>,
    pub evidence: Option<AttemptEvidence>,
}

/// Une colonne : la tentative courante d'une variante.
#[derive(Debug, Clone, PartialEq)]
pub struct Column {
    pub variant: usize,
    pub label: String,
    pub attempt_id: String,
    pub task_id: Option<String>,
    pub state: AttemptState,
    pub reason: Option<String>,
    pub requested_model: Option<String>,
    pub observed_model: Option<ObservedModel>,
    /// La révision Git prouvée sur la copie ; `None` : non prouvée.
    pub base_revision: Option<String>,
    pub diff: Option<DiffEvidence>,
    /// La version relue maintenant ; `None` : pas relue depuis le démarrage.
    pub live: Option<DiffVersion>,
    pub check: Option<CheckRun>,
    pub status: CheckStatus,
    /// Le dernier contrôle relevé par l'hôte, sur son propre arbre ; jamais relié au diff.
    pub host_check: Option<HostCheck>,
    pub durations: AttemptDurations,
    pub cost: Option<AttemptCost>,
    pub flags: Vec<Flag>,
    /// Comparable directement à au moins une autre colonne : même base, test à jour, même commande.
    pub comparable: bool,
    pub earlier: Vec<Earlier>,
}

/// Le tableau des preuves d'un groupe.
#[derive(Debug, Clone, PartialEq)]
pub struct Board {
    pub group_id: String,
    pub base_revision: String,
    pub branch: Option<String>,
    pub columns: Vec<Column>,
    pub agreement: CommandAgreement,
    /// La commande et l'environnement partagés par la majorité stricte des tests.
    pub reference: Option<(String, String)>,
    /// Sur toutes les tentatives, précédentes comprises, une fois chacune.
    pub totals: AttemptTotals,
}

/// Ce qu'US32 relit avant toute application : la tentative, sa base, sa version et son test.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewedAttempt {
    pub group_id: String,
    pub attempt_id: String,
    pub task_id: Option<String>,
    pub base_revision: Option<String>,
    pub diff_version: Option<String>,
    pub status: CheckStatus,
    pub flags: Vec<Flag>,
}

impl Board {
    pub fn column(&self, attempt_id: &str) -> Option<&Column> {
        self.columns.iter().find(|c| c.attempt_id == attempt_id)
    }

    /// Contrat US32 : l'état relu d'une tentative courante.
    pub fn reviewed(&self, attempt_id: &str) -> Option<ReviewedAttempt> {
        self.column(attempt_id).map(|c| ReviewedAttempt {
            group_id: self.group_id.clone(),
            attempt_id: c.attempt_id.clone(),
            task_id: c.task_id.clone(),
            base_revision: c.base_revision.clone(),
            diff_version: c.diff.as_ref().map(|d| d.version.key().to_string()),
            status: c.status.clone(),
            flags: c.flags.clone(),
        })
    }
}

fn reference_command<'a>(runs: impl IntoIterator<Item = &'a CheckRun>) -> Option<(String, String)> {
    let mut counts: BTreeMap<(String, String), usize> = BTreeMap::new();
    let mut total = 0;
    for run in runs {
        *counts.entry(run.command_key()).or_default() += 1;
        total += 1;
    }
    counts.into_iter().find(|(_, n)| *n * 2 > total).map(|(k, _)| k)
}

/// Projette le groupe et ses preuves. `live` : la version relue maintenant pour une tâche.
pub fn project(group: &ComparisonGroup, file: Option<&EvidenceFile>, live: impl Fn(&str) -> Option<DiffVersion>) -> Board {
    let refs = group.attempt_refs();
    let evidence = |r: &AttemptRef| -> Option<&AttemptEvidence> {
        let e = file?.attempts.get(&r.attempt_id)?;
        (r.task_id.as_deref() == Some(e.task_id.as_str())).then_some(e)
    };
    let mut columns: Vec<Column> = group
        .variants
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let current = v.current();
            let r = refs.iter().find(|r| r.attempt_id == current.attempt_id).expect("référence de la tentative courante");
            let e = evidence(r);
            let copy = current.copy.as_ref();
            let base_revision = copy
                .filter(|c| current.state == AttemptState::Started && c.verified_before_admission && c.head == group.base.revision)
                .map(|c| c.head.clone());
            let live = r
                .task_id
                .as_deref()
                .and_then(&live)
                .filter(|l| r.copy_root.as_deref().is_some_and(|root| folder_key(root) == folder_key(&l.root)));
            let diff = e.and_then(|e| e.diff.clone());
            let check = e.and_then(|e| e.check.clone());
            let host_check = e.and_then(|e| e.host_checks.iter().max_by_key(|c| c.seq).cloned());
            let status = match (&check, &live, &diff) {
                (Some(_), Some(_), _) => check_status(check.as_ref(), live.as_ref()),
                (Some(c), None, Some(d)) if d.version.key() != c.ran_on => check_status(check.as_ref(), Some(&d.version)),
                _ => check_status(check.as_ref(), None),
            };
            let earlier = v.attempts[..v.attempts.len() - 1]
                .iter()
                .map(|a| Earlier {
                    attempt_id: a.attempt_id.clone(),
                    state: a.state,
                    reason: a.reason.clone(),
                    evidence: refs.iter().find(|r| r.attempt_id == a.attempt_id).and_then(evidence).cloned(),
                })
                .collect();
            let mut flags = Vec::new();
            if current.state != AttemptState::Started {
                flags.push(Flag::Incomplete);
            }
            if current.state == AttemptState::Refused && copy.is_some_and(|c| c.head != group.base.revision) {
                flags.push(Flag::BaseDiffers);
            } else if current.state == AttemptState::Started && base_revision.is_none() {
                flags.push(Flag::BaseUnproven);
            }
            match (&diff, &live) {
                (None, _) => flags.push(Flag::DiffUnread),
                (Some(d), Some(l)) if d.version.key() != l.key() => flags.push(Flag::DiffOutdated),
                _ => {}
            }
            match status {
                CheckStatus::NotRun => match &host_check {
                    None => flags.push(Flag::CheckUnreported),
                    Some(h) if h.verdict == HostVerdict::Skipped => flags.push(Flag::NotRun),
                    Some(h) => {
                        flags.push(Flag::CheckOwnTree);
                        if h.followed_by.is_some() {
                            flags.push(Flag::CheckSuperseded);
                        }
                        if h.cut {
                            flags.push(Flag::CheckCut);
                        }
                    }
                },
                CheckStatus::Stale { .. } => flags.push(Flag::Stale),
                CheckStatus::Unconfirmed { .. } => flags.push(Flag::Unconfirmed),
                CheckStatus::Current => {}
            }
            let observed_model = e.and_then(|e| e.observed_model.clone());
            if observed_model.is_none() {
                flags.push(Flag::ModelUnobserved);
            }
            let cost = e.and_then(|e| e.cost.clone()).filter(AttemptCost::valid);
            match &cost {
                None => flags.push(Flag::PriceUnknown),
                Some(c) if c.origin == CostOrigin::Estimated => flags.push(Flag::CostEstimated),
                Some(_) => {}
            }
            Column {
                variant: i,
                label: v.label.clone(),
                attempt_id: current.attempt_id.clone(),
                task_id: current.task_id.clone(),
                state: current.state,
                reason: current.reason.clone(),
                requested_model: v.choice.model.clone(),
                observed_model,
                base_revision,
                diff,
                live,
                check,
                status,
                host_check,
                durations: e.map(|e| e.durations).unwrap_or_default(),
                cost,
                flags,
                comparable: false,
                earlier,
            }
        })
        .collect();
    let runs: Vec<&CheckRun> = columns.iter().filter_map(|c| c.check.as_ref()).collect();
    let agreement = agreement(runs.iter().copied());
    let reference = reference_command(runs.iter().copied());
    for c in &mut columns {
        let differs = c.check.as_ref().is_some_and(|run| reference.as_ref().is_none_or(|r| *r != run.command_key()));
        if differs && agreement == CommandAgreement::Different {
            c.flags.push(Flag::CommandDiffers);
        }
    }
    let eligible: Vec<bool> = columns
        .iter()
        .map(|c| c.base_revision.is_some() && c.status == CheckStatus::Current && !c.flags.contains(&Flag::CommandDiffers))
        .collect();
    let many = eligible.iter().filter(|e| **e).count() >= 2;
    for (c, e) in columns.iter_mut().zip(&eligible) {
        c.comparable = many && *e;
    }
    let measures: Vec<AttemptMeasure<'_>> = refs
        .iter()
        .map(|r| {
            let e = evidence(r);
            AttemptMeasure { attempt_id: &r.attempt_id, cost: e.and_then(|e| e.cost.as_ref()), durations: e.map(|e| e.durations).unwrap_or_default() }
        })
        .collect();
    let totals = attempt_totals(&measures);
    Board {
        group_id: group.group_id.clone(),
        base_revision: group.base.revision.clone(),
        branch: group.base.branch.clone(),
        columns,
        agreement,
        reference,
        totals,
    }
}

/// L'ordre demandé à l'écran.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SortKey {
    #[default]
    Variant,
    Cost,
    Elapsed,
    Check,
}

impl SortKey {
    pub const ALL: [SortKey; 4] = [Self::Variant, Self::Cost, Self::Elapsed, Self::Check];

    pub fn label(self) -> &'static str {
        match self {
            Self::Variant => tr("Launch order", "Ordre de lancement"),
            Self::Cost => tr("Cost", "Coût"),
            Self::Elapsed => tr("Elapsed time", "Temps écoulé"),
            Self::Check => tr("Test result", "Résultat du test"),
        }
    }
}

/// Un ordre d'affichage : les colonnes classées d'abord, puis les autres avec leur raison.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ranking {
    pub order: Vec<usize>,
    pub ranked: usize,
    pub unranked: Vec<(usize, Flag)>,
    pub note: Option<String>,
}

fn outcome_rank(o: CheckOutcome) -> u8 {
    match o {
        CheckOutcome::Passed => 0,
        CheckOutcome::Failed => 1,
        CheckOutcome::Error => 2,
    }
}

fn unranked_note(unranked: &[(usize, Flag)]) -> Option<String> {
    if unranked.is_empty() {
        return None;
    }
    let mut reasons: Vec<&str> = Vec::new();
    for (_, f) in unranked {
        if !reasons.contains(&f.label()) {
            reasons.push(f.label());
        }
    }
    let n = unranked.len();
    let reasons = reasons.join(", ");
    Some(if n == 1 {
        tr_format!("1 trial not ranked: {reasons}.", "1 essai non classé : {reasons}.")
    } else {
        tr_format!("{n} trials not ranked: {reasons}.", "{n} essais non classés : {reasons}.")
    })
}

/// Trie sans jamais traiter un inconnu comme zéro, ni classer des valeurs incompatibles.
pub fn rank(board: &Board, key: SortKey) -> Ranking {
    let all: Vec<usize> = (0..board.columns.len()).collect();
    let cols = &board.columns;
    let (mut ranked, unranked): (Vec<usize>, Vec<(usize, Flag)>) = match key {
        SortKey::Variant => return Ranking { order: all, ranked: 0, unranked: vec![], note: None },
        SortKey::Cost => {
            let currencies: std::collections::BTreeSet<&str> = cols.iter().filter_map(|c| c.cost.as_ref().map(|c| c.currency.as_str())).collect();
            if currencies.len() > 1 {
                let note = tr("Not ranked by cost: currencies differ.", "Aucun classement par coût : devises différentes.").to_string();
                return Ranking { order: all, ranked: 0, unranked: vec![], note: Some(note) };
            }
            let mut known: Vec<usize> = all.iter().copied().filter(|i| cols[*i].cost.is_some()).collect();
            known.sort_by(|a, b| cost_cmp(cols[*a].cost.as_ref(), cols[*b].cost.as_ref()).unwrap_or(std::cmp::Ordering::Equal).then(a.cmp(b)));
            (known, all.iter().copied().filter(|i| cols[*i].cost.is_none()).map(|i| (i, Flag::PriceUnknown)).collect())
        }
        SortKey::Elapsed => {
            let mut known: Vec<usize> = all.iter().copied().filter(|i| cols[*i].durations.elapsed_ms.is_some()).collect();
            known.sort_by_key(|i| (cols[*i].durations.elapsed_ms, *i));
            (known, all.iter().copied().filter(|i| cols[*i].durations.elapsed_ms.is_none()).map(|i| (i, Flag::DurationUnmeasured)).collect())
        }
        SortKey::Check => {
            let reason = |c: &Column| -> Option<Flag> {
                [Flag::NotRun, Flag::CheckUnreported, Flag::CheckOwnTree, Flag::Stale, Flag::Unconfirmed, Flag::CommandDiffers, Flag::BaseDiffers, Flag::BaseUnproven, Flag::Incomplete]
                    .into_iter()
                    .find(|f| c.flags.contains(f))
            };
            let mut known: Vec<usize> = all.iter().copied().filter(|i| reason(&cols[*i]).is_none()).collect();
            known.sort_by_key(|i| (cols[*i].check.as_ref().map(|c| outcome_rank(c.outcome)), *i));
            (known, all.iter().copied().filter_map(|i| reason(&cols[i]).map(|f| (i, f))).collect())
        }
    };
    let count = ranked.len();
    let note = unranked_note(&unranked);
    ranked.extend(unranked.iter().map(|(i, _)| *i));
    Ranking { order: ranked, ranked: count, unranked, note }
}

#[cfg(test)]
#[path = "evidence_tests.rs"]
mod tests;
