//! US31 · T155 (lecture) : le reçu des preuves dans le profil, la relecture de l'hôte et la vue
//! ouverte.
//!
//! Une clé par groupe (`inser.agents.comparisonEvidence.<profil>.<groupe>`), distincte de
//! l'enveloppe d'US30 : le groupe n'est jamais réécrit ici. Chaque écriture relit le fichier sous
//! verrou, applique la preuve et ne réécrit que si quelque chose a changé ; un fichier illisible
//! ou plus récent n'est jamais remplacé.
//!
//! [`ComparisonProofs::refresh`] relit, en lecture seule, le diff (`harness_changes`, par
//! `AgentsStore::load_changes`) et le journal de chaque tâche démarrée : durées, modèle effectif,
//! et, dans un relevé à part, les contrôles de l'hôte (`goal.checked`) avec les checkpoints qui
//! les suivent. Aucune commande de projet, aucun tour, aucun test n'est lancé. Un contrôle relevé
//! reste une observation sur son propre arbre ([`crate::thread::changes::versions::HostCheck`]).
//! Les résultats de test reliés à une version et les coûts sont joints par
//! [`ComparisonProofs::record_check`] et [`ComparisonProofs::record_cost`], avec leur provenance ;
//! l'hôte n'expose aucun coût par tâche : le tarif reste inconnu.
//! [`ComparisonProofs::simulate_fixture`] n'existe que pour la fixture du coordinateur (double
//! de comparaison sur le harness simulé) et marque chaque preuve « simulation locale ».

use std::collections::{HashMap, HashSet};

use gpui_kit::{App, AppContext, Context, Entity, Global, Task};
use inser_core::i18n::tr;
use serde_json::Value;

use super::evidence::{Board, EVIDENCE_VERSION, EvidenceFile, EvidenceRefusal, SortKey, check_kinds, journal_kinds, project};
use crate::harness::{Changes, JournalCall, JournalEvent, harness_client};
use crate::new_session::comparison::host::double_installed;
use crate::new_session::comparison::{AttemptRef, ComparisonGroup};
use crate::persist::{Storage, storage};
use crate::store::{AgentsStore, ChangesSlot};
use crate::thread::changes::versions::{CheckOutcome, CheckRun, HostCheck, HostVerdict, ProofOrigin, diff_version};
use crate::usage_summary::attempt::{AttemptCost, CostOrigin};

#[cfg(test)]
use crate::thread::changes::versions::CheckStatus;
#[cfg(test)]
use super::evidence::Flag;

const PREFIX: &str = "inser.agents.comparisonEvidence.";
/// Les événements relus par tâche ; au-delà, les plus anciens tours ne sont pas mesurés.
const JOURNAL_LIMIT: u32 = 2000;
/// Les contrôles et checkpoints relus par tâche ; les plus anciens déjà relevés restent gardés.
const CHECKS_LIMIT: u32 = 500;

pub fn evidence_key(profile: &str, group_id: &str) -> String {
    format!("{PREFIX}{profile}.{group_id}")
}

fn unreadable() -> String {
    tr("These proofs can’t be read. They were kept unchanged.", "Ces preuves sont illisibles. Elles restent inchangées.").into()
}

fn context_changed() -> String {
    tr("The profile changed during the reading. Read the proofs again.", "Le profil a changé pendant la lecture. Relis les preuves.").into()
}

/// `Ok(None)` : aucune preuve encore ; `Err` : illisible ou plus récent, gardé tel quel.
fn load(storage: &Storage, group: &ComparisonGroup) -> Result<Option<EvidenceFile>, String> {
    let Some(text) = storage.try_get(&evidence_key(&group.profile, &group.group_id)).map_err(|_| unreadable())? else { return Ok(None) };
    let value: Value = serde_json::from_str(&text).map_err(|_| unreadable())?;
    if value.get("version").and_then(Value::as_u64).is_some_and(|v| v > u64::from(EVIDENCE_VERSION)) {
        return Err(tr(
            "These proofs were saved by a newer version of Inser. They stay read-only.",
            "Ces preuves ont été enregistrées par une version plus récente d’Inser. Elles restent en lecture seule.",
        )
        .into());
    }
    let file: EvidenceFile = serde_json::from_value(value).map_err(|_| unreadable())?;
    if !file.consistent(group) {
        return Err(unreadable());
    }
    Ok(Some(file))
}

/// Relit, modifie et réécrit sous verrou ; rien n'est écrit si rien n'a changé.
fn update_file(storage: &Storage, group: &ComparisonGroup, change: impl FnOnce(&mut EvidenceFile) -> Result<bool, String>) -> Result<bool, String> {
    let key = evidence_key(&group.profile, &group.group_id);
    let _lock = storage.guard(&key)?;
    let mut file = load(storage, group)?.unwrap_or_else(|| EvidenceFile::new(group, crate::now_ms()));
    let changed = change(&mut file)?;
    if changed {
        storage.set_durable(&key, &file)?;
    }
    Ok(changed)
}

fn live_changes(s: &AgentsStore, task: &str) -> Option<Changes> {
    match s.changes.get(task) {
        Some(ChangesSlot::Ready { data }) => Some(data.clone()),
        _ => None,
    }
}

/// L'état de la vue des preuves et des relectures en cours.
#[derive(Debug, Default)]
pub struct ComparisonProofs {
    shown: Option<String>,
    sort: SortKey,
    opened: Option<String>,
    reading: HashSet<String>,
    notices: HashMap<String, String>,
}

struct ProofsGlobal(Entity<ComparisonProofs>);
impl Global for ProofsGlobal {}

type Journal = Result<Vec<JournalEvent>, String>;
/// Tentative, moteur, journal des tours et du modèle, relevé des contrôles.
type Read = (AttemptRef, String, Journal, Journal);

impl ComparisonProofs {
    pub fn global(cx: &mut App) -> Entity<Self> {
        if cx.try_global::<ProofsGlobal>().is_none() {
            let entity = cx.new(|_| Self::default());
            cx.set_global(ProofsGlobal(entity));
        }
        cx.global::<ProofsGlobal>().0.clone()
    }

    pub fn try_global(cx: &App) -> Option<Entity<Self>> {
        cx.try_global::<ProofsGlobal>().map(|g| g.0.clone())
    }

    /// Le groupe dont les preuves sont affichées.
    pub fn shown(&self) -> Option<&str> {
        self.shown.as_deref()
    }

    pub fn show(&mut self, group_id: Option<String>, cx: &mut Context<Self>) {
        if self.shown != group_id {
            self.shown = group_id;
            self.opened = None;
            cx.notify();
        }
    }

    pub fn sort(&self) -> SortKey {
        self.sort
    }

    pub fn set_sort(&mut self, key: SortKey, cx: &mut Context<Self>) {
        if self.sort != key {
            self.sort = key;
            cx.notify();
        }
    }

    /// La tentative dont le résultat de test est déplié.
    pub fn opened(&self) -> Option<&str> {
        self.opened.as_deref()
    }

    pub fn toggle_result(&mut self, attempt_id: &str, cx: &mut Context<Self>) {
        self.opened = if self.opened.as_deref() == Some(attempt_id) { None } else { Some(attempt_id.to_string()) };
        cx.notify();
    }

    pub fn reading(&self, group_id: &str) -> bool {
        self.reading.contains(group_id)
    }

    /// La dernière lecture partielle ou refusée du groupe, telle quelle.
    pub fn notice(&self, group_id: &str) -> Option<&str> {
        self.notices.get(group_id).map(String::as_str)
    }

    /// Le tableau du groupe : groupe d'US30, preuves persistées, versions relues maintenant.
    pub fn board(group_id: &str, cx: &App) -> Result<Board, String> {
        let store = AgentsStore::try_global(cx).ok_or_else(unreadable)?;
        let s = store.read(cx);
        let group = s.comparison_group(group_id, cx)?;
        let file = load(&storage(cx), &group)?;
        Ok(project(&group, file.as_ref(), |task| live_changes(s, task).as_ref().and_then(diff_version)))
    }

    /// Relit le diff et le journal de chaque tâche démarrée, sans rien exécuter. Un second
    /// appel pendant la lecture est sans effet.
    pub fn refresh(&mut self, group_id: &str, cx: &mut Context<Self>) -> Task<Result<(), String>> {
        if self.reading.contains(group_id) {
            return Task::ready(Ok(()));
        }
        let store = AgentsStore::global(cx);
        let group = match store.read(cx).comparison_group(group_id, cx) {
            Ok(g) => g,
            Err(e) => return Task::ready(Err(e)),
        };
        if let Err(e) = load(&storage(cx), &group) {
            self.notices.insert(group_id.to_string(), e.clone());
            cx.notify();
            return Task::ready(Err(e));
        }
        let profile = group.profile.clone();
        let targets: Vec<(AttemptRef, String)> = {
            let s = store.read(cx);
            group
                .attempt_refs()
                .into_iter()
                .filter_map(|r| {
                    let task = r.task_id.clone().filter(|t| s.session_connected(t))?;
                    let engine = s.tasks.get(&task).map(|t| t.engine.clone()).filter(|e| !e.is_empty())
                        .unwrap_or_else(|| group.variants[r.variant].choice.engine.clone());
                    Some((r, engine))
                })
                .collect()
        };
        let loads: Vec<Task<()>> =
            targets.iter().filter_map(|(r, _)| r.task_id.clone()).map(|t| store.update(cx, |s, cx| s.load_changes(&t, cx))).collect();
        let client = harness_client(cx);
        let journals: Vec<_> = targets
            .iter()
            .map(|(r, engine)| {
                client.journal(JournalCall { limit: JOURNAL_LIMIT, task_id: r.task_id.clone(), kinds: Some(journal_kinds(engine)), ..Default::default() })
            })
            .collect();
        let checks: Vec<_> = targets
            .iter()
            .map(|(r, _)| client.journal(JournalCall { limit: CHECKS_LIMIT, task_id: r.task_id.clone(), kinds: Some(check_kinds()), ..Default::default() }))
            .collect();
        self.reading.insert(group_id.to_string());
        cx.notify();
        let group_id = group_id.to_string();
        cx.spawn(async move |this, cx| {
            futures::future::join_all(loads).await;
            let journals = futures::future::join_all(journals).await;
            let checks = futures::future::join_all(checks).await;
            let reads: Vec<Read> = targets.into_iter().zip(journals).zip(checks).map(|(((r, e), j), c)| (r, e, j, c)).collect();
            this.update(cx, |p, cx| {
                p.reading.remove(&group_id);
                let result = p.apply_reads(&group_id, &profile, reads, cx);
                match &result {
                    Ok(None) => {
                        p.notices.remove(&group_id);
                    }
                    Ok(Some(partial)) => {
                        p.notices.insert(group_id.clone(), partial.clone());
                    }
                    Err(e) => {
                        p.notices.insert(group_id.clone(), e.clone());
                    }
                }
                cx.notify();
                result.map(|_| ())
            })
            .map_err(|e| e.to_string())?
        })
    }

    /// `Ok(Some(_))` : lecture partielle, ce qui a été lu est gardé.
    fn apply_reads(&mut self, group_id: &str, profile: &str, reads: Vec<Read>, cx: &mut Context<Self>) -> Result<Option<String>, String> {
        let store = AgentsStore::global(cx);
        let s = store.read(cx);
        if s.draft_profile() != profile {
            return Err(context_changed());
        }
        let group = s.comparison_group(group_id, cx)?;
        let fresh = group.attempt_refs();
        let now = crate::now_ms();
        let diffs: Vec<Option<Changes>> = reads.iter().map(|(r, _, _, _)| r.task_id.as_deref().and_then(|t| live_changes(s, t))).collect();
        let mut problems: Vec<String> = Vec::new();
        update_file(&storage(cx), &group, |file| {
            let mut changed = false;
            for ((read, engine, journal, checks), diff) in reads.iter().zip(&diffs) {
                // La tentative doit encore porter la même tâche dans le groupe relu.
                let Some(r) = fresh.iter().find(|x| x.attempt_id == read.attempt_id && x.task_id == read.task_id) else { continue };
                if let Some(diff) = diff {
                    match file.note_diff(r, diff, now) {
                        Ok(c) => changed |= c,
                        Err(e) => problems.push(e.text()),
                    }
                }
                match journal {
                    Ok(events) => match file.note_journal(r, events, engine, now) {
                        Ok(c) => changed |= c,
                        Err(e) => problems.push(e.text()),
                    },
                    Err(e) => problems.push(e.clone()),
                }
                // Un relevé refusé ne dit rien des contrôles : ceux déjà relevés restent.
                match checks {
                    Ok(events) => match file.note_checks(r, events, now) {
                        Ok(c) => changed |= c,
                        Err(e) => problems.push(e.text()),
                    },
                    Err(e) => problems.push(e.clone()),
                }
            }
            Ok(changed)
        })?;
        Ok((!problems.is_empty()).then(|| problems.join(" ")))
    }

    fn attach(
        &mut self,
        group_id: &str,
        attempt_id: &str,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut EvidenceFile, &AttemptRef, i64) -> Result<bool, EvidenceRefusal>,
    ) -> Result<bool, String> {
        let store = AgentsStore::global(cx);
        let group = store.read(cx).comparison_group(group_id, cx)?;
        let r = group.attempt_refs().into_iter().find(|r| r.attempt_id == attempt_id).ok_or_else(|| EvidenceRefusal::UnknownAttempt.text())?;
        let changed = update_file(&storage(cx), &group, |file| change(file, &r, crate::now_ms()).map_err(|e| e.text()))?;
        if changed {
            cx.notify();
        }
        Ok(changed)
    }

    /// Joint un résultat de test à la version lue d'une tentative. `Ok(false)` : déjà joint.
    pub fn record_check(&mut self, group_id: &str, attempt_id: &str, run: CheckRun, cx: &mut Context<Self>) -> Result<bool, String> {
        self.attach(group_id, attempt_id, cx, |file, r, now| file.attach_check(r, run, now))
    }

    /// Joint un coût connu ou estimé. `Ok(false)` : déjà joint.
    pub fn record_cost(&mut self, group_id: &str, attempt_id: &str, cost: AttemptCost, cx: &mut Context<Self>) -> Result<bool, String> {
        self.attach(group_id, attempt_id, cx, |file, r, now| file.attach_cost(r, cost, now))
    }

    /// Fixture du coordinateur seulement : des preuves simulées localement sur les versions déjà
    /// lues, jamais sur une tentative qui a déjà un test ou un coût. Rend le nombre d'essais
    /// complétés. A : test réussi et coût mesuré ; B : même test échoué, tarif absent ; C : test
    /// ignoré (non exécuté), coût estimé ; D : autre commande.
    pub fn simulate_fixture(&mut self, group_id: &str, cx: &mut Context<Self>) -> Result<usize, String> {
        if !double_installed(cx) {
            return Err(tr(
                "Simulated proofs are only available with the comparison fixture.",
                "Les preuves simulées n’existent qu’avec la fixture de comparaison.",
            )
            .into());
        }
        let store = AgentsStore::global(cx);
        let group = store.read(cx).comparison_group(group_id, cx)?;
        let refs = group.attempt_refs();
        let now = crate::now_ms();
        let mut count = 0;
        let changed = update_file(&storage(cx), &group, |file| {
            for v in &group.variants {
                let current = v.current();
                let Some(r) = refs.iter().find(|r| r.attempt_id == current.attempt_id) else { continue };
                let Some(e) = file.attempts.get(&r.attempt_id) else { continue };
                // Un contrôle déjà relevé par l'hôte est une preuve existante : rien n'est simulé par-dessus.
                let has_check = e.check.is_some() || !e.host_checks.is_empty();
                let (Some(diff), has_cost) = (e.diff.clone(), e.cost.is_some()) else { continue };
                let check = |command: &str, outcome, ms, summary: &str| CheckRun {
                    command: command.into(),
                    environment: tr("fixture, simulated", "fixture, simulée").into(),
                    ran_on: diff.version.key().to_string(),
                    outcome,
                    duration_ms: Some(ms),
                    recorded_at_ms: now,
                    origin: ProofOrigin::LocalSimulation,
                    summary: Some(summary.into()),
                };
                let cost = |amount, origin| AttemptCost { amount, currency: "USD".into(), origin, source: Some(tr("local simulation", "simulation locale").into()) };
                let (run, price) = match r.variant {
                    0 => (Some(check("cargo test -p demo", CheckOutcome::Passed, 41_000, "12 passed")), Some(cost(0.42, CostOrigin::Measured))),
                    1 => (Some(check("cargo test -p demo", CheckOutcome::Failed, 37_000, "11 passed, 1 failed")), None),
                    2 => (None, Some(cost(0.30, CostOrigin::Estimated))),
                    _ => (Some(check("bun test", CheckOutcome::Passed, 12_000, "8 passed")), None),
                };
                let mut touched = false;
                if let Some(run) = run.filter(|_| !has_check) {
                    touched |= file.attach_check(r, run, now).map_err(|e| e.text())?;
                }
                if let Some(price) = price.filter(|_| !has_cost) {
                    touched |= file.attach_cost(r, price, now).map_err(|e| e.text())?;
                }
                if r.variant == 2 && !has_check {
                    let skipped = HostCheck {
                        seq: 0,
                        ts_ms: now,
                        goal_id: None,
                        tree: None,
                        verdict: HostVerdict::Skipped,
                        results: vec![],
                        cut: false,
                        followed_by: None,
                        origin: ProofOrigin::LocalSimulation,
                    };
                    touched |= file.simulate_host_check(r, skipped, now).map_err(|e| e.text())?;
                }
                count += usize::from(touched);
            }
            Ok(count > 0)
        })?;
        if changed {
            cx.notify();
        }
        Ok(count)
    }
}

#[cfg(test)]
#[path = "proofs_tests.rs"]
mod tests;
