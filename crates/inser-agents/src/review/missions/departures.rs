//! US28 · T142 : piloter les départs d'un plan de travailleurs (FR-028, AC-28.1 à .3, SC-028).
//!
//! Le plan (journal du coordinateur, `harness_plan_state`) et les sessions des travailleurs
//! (`harness_workers`, ou la fenêtre) restent deux lectures distinctes : l'état d'une étape n'est
//! jamais remplacé par celui de sa session. La cause d'attente se calcule à partir de faits lus
//! (prérequis, pause, blocage de l'hôte) ; une donnée absente se dit absente, sans déduction.
//! Une tentative n'est reliée à une étape que sur preuve de l'hôte (`worker.spawned`).
//!
//! Commandes : `pause` et `resume` visent l'identité exacte du plan vu (coordinateur, appel,
//! plan, époque du lien) ; `stop` ne part qu'avec l'accord distinct d'une portée relue
//! ([`StopScope`]) identique à celle du moment. Une issue incertaine (réponse perdue, état
//! contraire, lien coupé) fait relire séparément l'état du plan et la liste des travailleurs ;
//! elle survit à la reconnexion, et rien n'est jamais renvoyé de soi-même.

use inser_core::i18n::tr;
use inser_core::tr_format;

use std::collections::HashMap;

use gpui_kit::{App, Context, Task};

use super::{Missions, slot_key};
use crate::harness::{HarnessFuture, PlanAction, PlanControlState, PlanHold, TaskCall, TaskState, WorkerSession as HostWorker, WorkerSessions, harness_client};
use crate::store::{AgentsStore, HarnessLink};
use crate::thread::mission::{MissionView, lost_answer};

#[cfg(test)]
#[path = "departures_tests.rs"]
mod tests;

// ---------- droits (T143) ----------

/// Quatre droits vérifiés séparément ; aucun ne se déduit d'un autre ni d'une liste vide.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanRights {
    /// `workersProtocol=1` et `harness_workers` : la liste des travailleurs se lit.
    pub workers_list: bool,
    /// Un nouveau travailleur peut partir de cette session (moteur, worktree, mode éligibles).
    pub start_workers: Result<(), &'static str>,
    /// `planControlProtocol=1` et `harness_plan_state` : l'état du plan se lit seul.
    pub plan_state: bool,
    /// `planControlProtocol=1` et `harness_plan_control` : pause, reprise et arrêt.
    pub plan_control: bool,
}

impl PlanRights {
    /// Ce que l'hôte ne permet pas, expliqué ; vide : tout est offert.
    pub fn missing(&self) -> Vec<String> {
        let mut out = vec![];
        if !self.workers_list {
            out.push(tr(
                "This host does not list workers: a worker’s session shows only if this window knows it.",
                "Cet hôte ne liste pas les travailleurs : la session d’un travailleur n’apparaît que si cette fenêtre la connaît.",
            ).to_string());
        }
        if !self.plan_state && !self.workers_list {
            out.push(tr(
                "This host does not report plan status: pauses and holds can’t be read here.",
                "Cet hôte ne communique pas l’état du plan : pause et blocages ne se lisent pas ici.",
            ).to_string());
        }
        if !self.plan_control {
            out.push(tr(
                "This host offers no plan commands: pause, resume and stop are unavailable here. Nothing will be sent.",
                "Cet hôte n’offre aucune commande de plan : pause, reprise et arrêt sont indisponibles ici. Rien ne sera envoyé.",
            ).to_string());
        }
        if let Err(reason) = self.start_workers {
            out.push(tr_format!("New workers can’t start from this session. {reason}", "Aucun nouveau travailleur ne peut partir de cette session. {reason}"));
        }
        out
    }
}

// ---------- tableau des départs ----------

/// Le lien entre une étape et un travailleur, tel que le journal le prouve.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Attempt {
    /// Aucun départ journalisé.
    None,
    /// `plan.attempt_intent` sans `worker.spawned` : le départ n'est pas prouvé.
    Unconfirmed,
    /// `worker.spawned` : la tâche du travailleur.
    Worker(String),
    /// L'intention et, s'il est connu, le travailleur du même nœud.
    Numbered(u64, Option<String>),
}

/// La session d'un travailleur, distincte de l'état de l'étape dans le plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionRead {
    /// Aucun travailleur relié à l'étape.
    NoSession,
    /// Telle que `harness_workers` la décrit.
    Host(HostWorker),
    /// La liste de l'hôte ne la cite pas ; la fenêtre connaît la session.
    Local(TaskState),
    /// Ni la liste de l'hôte ni la fenêtre ne disent rien.
    Unknown,
}

/// Un prérequis et ce que le plan en dit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prerequisite {
    pub id: String,
    /// Le titre, sinon l'id (prérequis absent du plan lu).
    pub title: String,
    pub state: PrerequisiteState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrerequisiteState {
    /// Accepté par le plan.
    Done,
    /// En échec ou interrompu (plan ou session).
    Failed,
    /// Pas encore accepté.
    Pending,
    /// Absent du plan lu.
    Missing,
}

/// Pourquoi une étape sans départ prouvé ne part pas, ou qu'elle le peut.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WaitCause {
    /// Un prérequis a échoué : l'étape ne partira pas sur ce plan.
    PrerequisiteFailed(Vec<String>),
    /// Des prérequis ne sont pas encore acceptés.
    Prerequisite(Vec<String>),
    /// Les admissions du coordinateur sont suspendues.
    Paused,
    /// L'hôte retient l'étape ; sa raison telle quelle.
    Held(String),
    /// L'état du plan n'a pas pu être lu : rien n'est supposé.
    PlanUnknown,
    /// Un départ a été demandé sans preuve qu'il ait eu lieu.
    Unconfirmed,
    /// Rien n'empêche un départ ; aucun départ n'est pour autant annoncé.
    Eligible,
}

/// Une étape du plan, ses prérequis, sa tentative, ses deux états et sa cause d'attente.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DepartureRow {
    pub node: String,
    pub title: String,
    pub after: Vec<Prerequisite>,
    pub attempt: Attempt,
    /// L'état journalisé par le plan (`plan.node`), vide s'il n'a rien dit.
    pub plan_state: String,
    pub session: SessionRead,
    /// Le point accepté par le plan, distinct du dernier point du travailleur.
    pub accepted: Option<String>,
    /// Le blocage déclaré par l'hôte pour cette étape.
    pub hold: Option<PlanHold>,
    /// `None` : départ prouvé, ou étape terminée.
    pub wait: Option<WaitCause>,
}

impl DepartureRow {
    /// Le worktree communiqué par l'hôte.
    pub fn worktree(&self) -> Option<&str> {
        match &self.session {
            SessionRead::Host(worker) => worker.worktree.as_deref(),
            _ => None,
        }
    }

    /// Le dernier point du travailleur communiqué par l'hôte.
    pub fn last_point(&self) -> Option<&str> {
        match &self.session {
            SessionRead::Host(worker) => worker.checkpoint.as_deref(),
            _ => None,
        }
    }

    /// La tâche du travailleur, une fois le départ prouvé.
    pub fn worker(&self) -> Option<&str> {
        match &self.attempt {
            Attempt::Worker(task) | Attempt::Numbered(_, Some(task)) => Some(task),
            _ => None,
        }
    }
}

fn terminal(state: &str) -> bool {
    matches!(state, "done" | "failed" | "interrupted")
}

fn failed(state: &str) -> bool {
    matches!(state, "failed" | "interrupted")
}

/// Une session de travailleur active selon l'hôte.
pub fn active_worker(state: &str) -> bool {
    matches!(state, "starting" | "working" | "queued" | "waiting_for_user")
}

/// Le tableau des départs : `journal` est le plan tel que le journal seul le dit (sans l'état
/// des sessions), `workers` la dernière liste lue de l'hôte, `plan` l'état lu du plan, `local`
/// l'état des sessions que la fenêtre connaît.
pub fn departure_board(
    journal: &MissionView,
    workers: Option<&WorkerSessions>,
    plan: Option<&PlanControlState>,
    local: impl Fn(&str) -> Option<TaskState>,
) -> Vec<DepartureRow> {
    let host = |task: &str| workers.and_then(|list| list.workers.iter().find(|w| w.task_id == task));
    let session_failed = |task: Option<&String>| task.and_then(|t| host(t.as_str())).is_some_and(|w| failed(&w.state));
    journal
        .nodes
        .iter()
        .map(|node| {
            let after: Vec<Prerequisite> = node
                .after
                .iter()
                .map(|id| match journal.nodes.iter().find(|n| &n.id == id) {
                    None => Prerequisite { id: id.clone(), title: id.clone(), state: PrerequisiteState::Missing },
                    Some(before) => {
                        let state = if before.state == "done" {
                            PrerequisiteState::Done
                        } else if failed(&before.state) || session_failed(before.task.as_ref()) {
                            PrerequisiteState::Failed
                        } else {
                            PrerequisiteState::Pending
                        };
                        Prerequisite { id: id.clone(), title: before.title.clone(), state }
                    }
                })
                .collect();
            let attempt = match (node.attempt, &node.task, node.state.as_str()) {
                (Some(n), _, _) => Attempt::Numbered(n, node.task.clone()),
                (None, Some(task), _) => Attempt::Worker(task.clone()),
                (None, None, "uncertain") => Attempt::Unconfirmed,
                _ => Attempt::None,
            };
            let session = match &node.task {
                None => SessionRead::NoSession,
                Some(task) => match host(task.as_str()) {
                    Some(worker) => SessionRead::Host(worker.clone()),
                    None => local(task.as_str()).map_or(SessionRead::Unknown, SessionRead::Local),
                },
            };
            let hold = plan.and_then(|p| {
                p.holds.iter().find(|h| Some(h.plan.as_str()) == journal.plan.as_deref() && h.node == node.id).cloned()
            });
            let wait = if node.task.is_some() || terminal(&node.state) {
                None
            } else {
                let titles = |wanted: PrerequisiteState| -> Vec<String> {
                    after.iter().filter(|p| p.state == wanted).map(|p| p.title.clone()).collect()
                };
                let broken = titles(PrerequisiteState::Failed);
                let mut waiting = titles(PrerequisiteState::Pending);
                waiting.extend(titles(PrerequisiteState::Missing));
                Some(if !broken.is_empty() {
                    WaitCause::PrerequisiteFailed(broken)
                } else if !waiting.is_empty() {
                    WaitCause::Prerequisite(waiting)
                } else if matches!(attempt, Attempt::Unconfirmed | Attempt::Numbered(_, None)) {
                    WaitCause::Unconfirmed
                } else if plan.is_some_and(|p| p.paused) {
                    WaitCause::Paused
                } else if let Some(hold) = &hold {
                    WaitCause::Held(hold.reason.clone())
                } else if plan.is_none() {
                    WaitCause::PlanUnknown
                } else {
                    WaitCause::Eligible
                })
            };
            DepartureRow {
                node: node.id.clone(),
                title: node.title.clone(),
                after,
                attempt,
                plan_state: node.state.clone(),
                session,
                accepted: node.checkpoint.clone(),
                hold,
                wait,
            }
        })
        .collect()
}

// ---------- libellés ----------

pub fn attempt_label(attempt: &Attempt) -> String {
    match attempt {
        Attempt::None => tr("No departure recorded", "Aucun départ journalisé").into(),
        Attempt::Unconfirmed => tr("Departure requested, not confirmed by the host", "Départ demandé, non confirmé par l’hôte").into(),
        Attempt::Numbered(n, Some(task)) => tr_format!(
            "Worker {} (attempt {n})", "Travailleur {} (tentative {n})", task
        ),
        Attempt::Numbered(n, None) => tr_format!(
            "Attempt {n}, departure not confirmed", "Tentative {n}, départ non confirmé"
        ),
        Attempt::Worker(task) => tr_format!(
            "Worker {} (attempt number not reported by the host)",
            "Travailleur {} (numéro de tentative non communiqué par l’hôte)",
            task
        ),
    }
}

/// L'état de l'étape dans le plan.
pub fn plan_state_label(state: &str) -> String {
    match state {
        "" => tr("Planned", "Prévue").into(),
        "working" => tr("Started", "Lancée").into(),
        "done" => tr("Accepted", "Acceptée").into(),
        "failed" => tr("Failed", "En échec").into(),
        "interrupted" => tr("Interrupted", "Interrompue").into(),
        "uncertain" => tr("Start unconfirmed", "Lancement à confirmer").into(),
        other => other.to_string(),
    }
}

fn host_state_label(state: &str) -> String {
    match state {
        "starting" => tr("Starting", "Démarrage").into(),
        "working" => tr("Running", "En cours").into(),
        "queued" => tr("Queued", "En file").into(),
        "waiting_for_user" => tr("Waiting for an answer", "Attend une réponse").into(),
        "done" => tr("Finished", "Terminée").into(),
        "failed" => tr("Failed", "En échec").into(),
        "interrupted" => tr("Interrupted", "Interrompue").into(),
        other => other.to_string(),
    }
}

/// L'état de la session du travailleur, avec sa source.
pub fn session_label(session: &SessionRead) -> String {
    match session {
        SessionRead::NoSession => tr("No worker session", "Aucune session de travailleur").into(),
        SessionRead::Host(worker) => tr_format!("{} · {}", "{} · {}", host_state_label(&worker.state), worker.engine),
        SessionRead::Local(state) => {
            let state = match state {
                TaskState::Starting => tr("Starting", "Démarrage"),
                TaskState::Running => tr("Running", "En cours"),
                TaskState::Idle => tr("Idle", "Inactive"),
                TaskState::Failed => tr("Failed", "En échec"),
                TaskState::Closed => tr("Closed", "Fermée"),
            };
            tr_format!("{state} (seen in this window, not reported by the host)", "{state} (vu dans cette fenêtre, non communiqué par l’hôte)")
        }
        SessionRead::Unknown => tr("Session status not reported", "État de session non communiqué").into(),
    }
}

pub fn wait_label(wait: &WaitCause) -> String {
    match wait {
        WaitCause::PrerequisiteFailed(titles) => tr_format!(
            "Blocked: prerequisite failed ({}). This step won’t start on this plan.",
            "Bloquée : prérequis en échec ({}). Cette étape ne partira pas sur ce plan.",
            titles.join(", ")
        ),
        WaitCause::Prerequisite(titles) => tr_format!("Waiting for {}", "Attend {}", titles.join(", ")),
        WaitCause::Paused => tr("Departures paused", "Départs en pause").into(),
        WaitCause::Held(reason) => tr_format!("Held by the host: {reason}", "Retenue par l’hôte : {reason}"),
        WaitCause::PlanUnknown => tr("Plan status unknown: no cause assumed", "État du plan inconnu : aucune cause supposée").into(),
        WaitCause::Unconfirmed => tr("Departure unconfirmed: check the worker before acting", "Départ non confirmé : vérifie le travailleur avant d’agir").into(),
        WaitCause::Eligible => tr("Eligible, no departure confirmed yet", "Éligible, aucun départ confirmé").into(),
    }
}

pub fn prerequisites_label(after: &[Prerequisite]) -> String {
    if after.is_empty() {
        return tr("No prerequisite declared", "Aucun prérequis déclaré").into();
    }
    let parts: Vec<String> = after
        .iter()
        .map(|p| {
            let state = match p.state {
                PrerequisiteState::Done => tr("accepted", "accepté"),
                PrerequisiteState::Failed => tr("failed", "en échec"),
                PrerequisiteState::Pending => tr("pending", "en attente"),
                PrerequisiteState::Missing => tr("not in the plan read", "absent du plan lu"),
            };
            format!("{} ({state})", p.title)
        })
        .collect();
    tr_format!("After {}", "Après {}", parts.join(", "))
}

pub fn worktree_label(row: &DepartureRow) -> String {
    match row.worktree() {
        Some(path) => tr_format!("Worktree {path}", "Worktree {path}"),
        None if row.worker().is_some() => tr("Worktree not reported by the host", "Worktree non communiqué par l’hôte").into(),
        None => tr("No worktree yet", "Pas encore de worktree").into(),
    }
}

// ---------- identité du plan, portée de l'arrêt, commandes ----------

/// Le plan visé par une commande, tel qu'il était affiché.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanTarget {
    pub task_id: String,
    pub call: String,
    pub plan: String,
    pub epoch: u64,
}

/// Ce qu'un arrêt peut interrompre, montré avant l'accord et revalidé à l'envoi.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StopScope {
    pub target: PlanTarget,
    /// Le tour du coordinateur est en cours (état de sa session dans la fenêtre).
    pub coordinator_running: bool,
    /// Un autre tour peut démarrer sans changement de l'état Running.
    pub coordinator_turn: Option<i64>,
    /// Les travailleurs actifs de ce coordinateur (tâche, titre) selon l'hôte ; `None` : liste
    /// illisible, tous ses travailleurs peuvent être interrompus.
    pub active_workers: Option<Vec<(String, String)>>,
    /// Les étapes qui n'ont pas de départ prouvé et ne partiront pas.
    pub pending: Vec<String>,
}

/// La portée détaillée, ligne par ligne.
pub fn scope_lines(scope: &StopScope) -> Vec<String> {
    let mut lines = vec![];
    lines.push(if scope.coordinator_running {
        tr("The coordinator’s current turn may be interrupted.", "Le tour en cours du coordinateur peut être interrompu.").into()
    } else {
        tr("The coordinator has no turn running now; one starting meanwhile may be interrupted.", "Le coordinateur n’a pas de tour en cours ; un tour lancé entre-temps peut être interrompu.").into()
    });
    if let Some(turn) = scope.coordinator_turn {
        lines.push(tr_format!("Latest observed turn: {turn}.", "Dernier tour observé : {turn}."));
    }
    lines.push(tr(
        "This applies to the whole session, including other plans and workers starting before the host receives the stop.",
        "L'arrêt s'applique à toute la session, y compris aux autres plans et aux travailleurs lancés avant réception de l'ordre.",
    ).into());
    match &scope.active_workers {
        Some(list) if list.is_empty() => lines.push(tr("The host lists no running worker.", "L’hôte ne liste aucun travailleur en cours.").into()),
        Some(list) => {
            let names: Vec<String> = list.iter().map(|(task, title)| format!("{title} ({task})")).collect();
            lines.push(tr_format!(
                "Running workers that may be interrupted: {}.",
                "Travailleurs en cours qui peuvent être interrompus : {}.",
                names.join(", ")
            ));
        }
        None => lines.push(tr(
            "The worker list can’t be read: every worker of this coordinator may be interrupted.",
            "La liste des travailleurs est illisible : tous les travailleurs de ce coordinateur peuvent être interrompus.",
        ).into()),
    }
    if !scope.pending.is_empty() {
        lines.push(tr_format!("Steps with no confirmed start: {}.", "Étapes sans départ confirmé : {}.", scope.pending.join(", ")));
    }
    lines.push(tr(
        "Admissions stay paused afterwards. Resuming does not restart interrupted work.",
        "Les admissions restent ensuite en pause. Reprendre ne relance pas le travail interrompu.",
    ).into());
    lines
}

/// L'issue d'une commande envoyée.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandOutcome {
    InFlight,
    Confirmed,
    Refused(String),
    /// L'hôte a peut-être agi : la réponse s'est perdue, contredit l'action ou le lien a changé.
    Unknown(String),
}

/// La dernière commande envoyée pour un coordinateur.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SentCommand {
    pub action: PlanAction,
    pub plan: String,
    pub epoch: u64,
    ticket: u64,
    pub outcome: CommandOutcome,
}

fn action_name(action: PlanAction) -> &'static str {
    match action {
        PlanAction::Pause => tr("Pause", "pause"),
        PlanAction::Resume => tr("Resume", "reprise"),
        PlanAction::Stop => tr("Stop", "arrêt"),
    }
}

/// Ce que l'issue de la commande permet de dire ; `None` : rien de plus que l'état affiché.
pub fn outcome_line(command: &SentCommand, epoch: u64) -> Option<String> {
    let name = action_name(command.action);
    match &command.outcome {
        CommandOutcome::InFlight | CommandOutcome::Refused(_) => None,
        CommandOutcome::Confirmed if command.epoch != epoch => None,
        CommandOutcome::Confirmed => Some(match command.action {
            PlanAction::Pause => tr("Departures paused, confirmed by the host. Running workers continue.", "Départs en pause, confirmé par l’hôte. Les travailleurs en cours continuent.").into(),
            PlanAction::Resume => tr(
                "Departures resumed, confirmed by the host. No new worker is announced: a departure shows only once the host reports it.",
                "Départs repris, confirmé par l’hôte. Aucun nouveau travailleur n’est annoncé : un départ n’apparaît qu’une fois signalé par l’hôte.",
            ).into(),
            PlanAction::Stop => tr(
                "Stop acknowledged. Check the coordinator and workers below for interruptions.",
                "Arrêt pris en compte. Vérifie ci-dessous si le coordinateur et ses travailleurs ont été interrompus.",
            ).into(),
        }),
        CommandOutcome::Unknown(error) => Some(tr_format!(
            "{name} of plan {} was sent but its outcome is unknown ({error}). Nothing will be resent. Departures and workers below are read again separately.",
            "Commande « {name} » du plan {} envoyée, issue inconnue ({error}). Rien ne sera renvoyé. Départs et travailleurs sont relus séparément ci-dessous.",
            command.plan
        )),
    }
}

/// Lectures et commandes des départs, à côté des états généraux de l'onglet.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Departures {
    /// Par appel (`mission_key`) : le plan selon le journal seul, la dernière liste de l'hôte.
    reads: HashMap<String, DepartureRead>,
    /// Par coordinateur : la dernière commande et son issue ; survit à une reconnexion.
    commands: HashMap<String, SentCommand>,
}

#[derive(Debug, Clone, Default, PartialEq)]
struct DepartureRead {
    journal: Option<MissionView>,
    workers: Option<WorkerSessions>,
}

impl Departures {
    /// Un nouveau lien : tout se relit ; une commande sans réponse devient incertaine.
    pub(super) fn new_epoch(&mut self) {
        self.reads.clear();
        for command in self.commands.values_mut() {
            if command.outcome == CommandOutcome::InFlight {
                command.outcome = CommandOutcome::Unknown(tr("the connection changed before the answer", "le lien a changé avant la réponse").into());
            }
        }
    }

    /// Une lecture de `read` : le plan sans l'état des sessions, la liste de l'hôte si elle a été
    /// lue (une liste en échec ou non offerte n'est plus présentée comme actuelle).
    pub(super) fn note_read(&mut self, key: &str, journal: Option<MissionView>, workers: Option<WorkerSessions>) -> bool {
        let entry = self.reads.entry(key.to_string()).or_default();
        let before = entry.clone();
        entry.journal = journal;
        entry.workers = workers;
        *entry != before
    }

    fn sent(&mut self, task_id: &str, action: PlanAction, plan: String, epoch: u64, ticket: u64) {
        self.commands.insert(task_id.into(), SentCommand { action, plan, epoch, ticket, outcome: CommandOutcome::InFlight });
    }

    fn answered(&mut self, task_id: &str, epoch: u64, ticket: u64, outcome: CommandOutcome) {
        if let Some(command) = self.commands.get_mut(task_id)
            && command.epoch == epoch
            && command.ticket == ticket
            && command.outcome == CommandOutcome::InFlight
        {
            command.outcome = outcome;
        }
    }
}

async fn maybe<T>(read: Option<HarnessFuture<T>>) -> Option<Result<T, String>> {
    match read {
        Some(read) => Some(read.await),
        None => None,
    }
}

impl Missions {
    /// La dernière commande envoyée pour `task_id`, même avant une reconnexion.
    pub fn last_command(&self, task_id: &str) -> Option<&SentCommand> {
        self.departures.commands.get(task_id)
    }

    /// Oublie l'issue affichée (aucun effet sur l'hôte).
    pub fn dismiss_command(&mut self, task_id: &str, cx: &mut Context<Self>) {
        if self.departures.commands.get(task_id).is_some_and(|c| c.outcome != CommandOutcome::InFlight) {
            self.departures.commands.remove(task_id);
            cx.notify();
        }
    }

    /// Le plan affiché, s'il est lu sur le lien en service.
    pub fn plan_target(&self, store: &AgentsStore, task_id: &str, call: &str) -> Option<PlanTarget> {
        if self.epoch != store.epoch || store.link != HarnessLink::Ready || !store.tasks.contains_key(task_id) {
            return None;
        }
        let plan = self.departures.reads.get(&slot_key(&self.slots, task_id, call))?.journal.as_ref()?.plan.clone()?;
        Some(PlanTarget { task_id: task_id.into(), call: call.into(), plan, epoch: store.epoch })
    }

    /// Le tableau des départs de l'appel, si son plan est lu.
    pub fn departures(&self, store: &AgentsStore, task_id: &str, call: &str) -> Option<Vec<DepartureRow>> {
        if self.epoch != store.epoch {
            return None;
        }
        let read = self.departures.reads.get(&slot_key(&self.slots, task_id, call))?;
        let journal = read.journal.as_ref().filter(|j| j.plan.is_some())?;
        let plan = self.session_plan(task_id, store.epoch).and_then(|p| p.state.as_ref());
        Some(departure_board(journal, read.workers.as_ref(), plan, |id| store.tasks.get(id).map(|t| t.state)))
    }

    /// Ce qu'un arrêt interromprait maintenant ; `None` : aucun arrêt à proposer (commande non
    /// offerte, état du plan non relu, ou rien à arrêter).
    pub fn stop_scope(&self, store: &AgentsStore, task_id: &str, call: &str) -> Option<StopScope> {
        let target = self.plan_target(store, task_id, call)?;
        if !store.plan_control_offered() {
            return None;
        }
        let control = self.session_plan(task_id, store.epoch)?;
        if control.state.is_none() || control.acting.is_some() {
            return None;
        }
        let rows = self.departures(store, task_id, call)?;
        let read = self.departures.reads.get(&slot_key(&self.slots, task_id, call))?;
        let coordinator_running = store.tasks.get(task_id).is_some_and(|t| matches!(t.state, TaskState::Running | TaskState::Starting));
        let coordinator_turn = store.logs.get(task_id).and_then(|log| log.entries.iter().filter_map(|row| row.turn).max());
        let active_workers: Option<Vec<(String, String)>> = read.workers.as_ref().map(|list| {
            list.workers.iter().filter(|w| active_worker(&w.state)).map(|w| (w.task_id.clone(), w.title.clone())).collect()
        });
        let pending: Vec<String> = rows.iter().filter(|r| r.wait.is_some()).map(|r| r.title.clone()).collect();
        let nothing = !coordinator_running && active_workers.as_ref().is_some_and(Vec::is_empty)
            && (pending.is_empty() || control.state.as_ref().is_some_and(|s| s.paused));
        (!nothing).then_some(StopScope { target, coordinator_running, coordinator_turn, active_workers, pending })
    }

    /// Le refus local d'une commande : rien n'est parti.
    fn refuse(&mut self, task_id: &str, message: &str, cx: &mut Context<Self>) {
        self.plans.entry(task_id.into()).or_default().action_error = Some(message.into());
        cx.notify();
    }

    /// `pause` ou `resume` du plan `target`, tel qu'il était affiché. Un autre plan, un autre
    /// lien ou une autre session : refusé sans appel. `stop` passe par [`Self::stop_plan`].
    pub fn command(&mut self, target: &PlanTarget, action: PlanAction, cx: &mut Context<Self>) -> Task<()> {
        let store = AgentsStore::global(cx);
        let current = self.plan_target(store.read(cx), &target.task_id, &target.call);
        if current.as_ref() != Some(target) {
            self.refuse(&target.task_id, tr("This plan changed since it was shown. Check it again before acting.", "Ce plan a changé depuis son affichage : relis-le avant d’agir."), cx);
            return Task::ready(());
        }
        if action == PlanAction::Stop {
            return Task::ready(());
        }
        self.control_plan(&target.task_id, &target.call, action, cx)
    }

    /// L'arrêt accordé sur la portée `seen` : il part seulement si la portée relue maintenant est
    /// la même (plan, lien, tour du coordinateur, travailleurs actifs, étapes restantes).
    pub fn stop_plan(&mut self, seen: &StopScope, cx: &mut Context<Self>) -> Task<()> {
        let target = &seen.target;
        let store = AgentsStore::global(cx);
        let now = self.stop_scope(store.read(cx), &target.task_id, &target.call);
        if now.as_ref() != Some(seen) {
            self.refuse(
                &target.task_id,
                tr(
                    "What the stop would interrupt has changed. Review the scope again before confirming.",
                    "Ce que l’arrêt interromprait a changé : relis la portée avant de confirmer.",
                ),
                cx,
            );
            return Task::ready(());
        }
        if !self.control_open(&target.task_id, &target.call, cx) {
            return Task::ready(());
        }
        let (task_id, call) = (target.task_id.clone(), target.call.clone());
        self.send_control(&task_id, &call, PlanAction::Stop, cx)
    }

    /// Une commande peut partir : même lien, `harness_plan_control` offert, plan lu, état relu,
    /// aucune commande en vol.
    pub(super) fn control_open(&self, task_id: &str, call: &str, cx: &mut App) -> bool {
        let store = AgentsStore::global(cx);
        let s = store.read(cx);
        let slot = self.slot(task_id, call);
        self.epoch == s.epoch
            && s.plan_control_offered()
            && s.tasks.contains_key(task_id)
            && slot.error.is_none()
            && slot.view.as_ref().is_some_and(|v| v.plan.is_some())
            && self.plans.get(task_id).is_some_and(|c| c.acting.is_none() && c.state.is_some())
    }

    /// Envoie `action` une seule fois. Une issue incertaine fait relire l'état du plan et la
    /// liste des travailleurs, séparément, sans jamais renvoyer la commande.
    pub(super) fn send_control(&mut self, task_id: &str, call: &str, action: PlanAction, cx: &mut Context<Self>) -> Task<()> {
        let store = AgentsStore::global(cx);
        let epoch = self.epoch;
        let plan = self.slot(task_id, call).view.as_ref().and_then(|v| v.plan.clone()).unwrap_or_default();
        let control = self.plans.entry(task_id.into()).or_default();
        control.acting = Some(action);
        control.action_error = None;
        let mine = self.ticket(task_id);
        self.departures.sent(task_id, action, plan, epoch, mine);
        let (task_id, call) = (task_id.to_string(), call.to_string());
        let change = harness_client(cx).plan_control(crate::harness::PlanControl { task_id: task_id.clone(), action });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = change.await;
            let reread = this.update(cx, |m, cx| {
                let s = store.read(cx);
                let current = m.epoch == epoch
                    && s.epoch == epoch
                    && s.link == HarnessLink::Ready
                    && s.tasks.contains_key(&task_id)
                    && m.tickets.get(&task_id) == Some(&mine);
                let expected = action.leaves_paused();
                let outcome = match &result {
                    // Une réponse de l'hôte est une preuve, même arrivée après un changement de lien.
                    Ok(state) if state.paused == expected => CommandOutcome::Confirmed,
                    Ok(_) => CommandOutcome::Unknown(tr("the host reported another plan status", "l’hôte a rendu un autre état du plan").into()),
                    Err(error) if current && !lost_answer(error) => CommandOutcome::Refused(error.clone()),
                    Err(error) => CommandOutcome::Unknown(error.clone()),
                };
                // L'arrêt peut avoir suspendu les admissions avant un échec d'interruption.
                let must_read = action == PlanAction::Stop || matches!(outcome, CommandOutcome::Unknown(_));
                m.departures.answered(&task_id, epoch, mine, outcome);
                if !current {
                    cx.notify();
                    return false;
                }
                let control = m.plans.entry(task_id.clone()).or_default();
                control.acting = None;
                match result {
                    Ok(state) if state.paused == expected => control.state = Some(state),
                    other => {
                        control.state = None;
                        control.action_error = Some(other.err().unwrap_or_else(|| tr("Could not confirm plan status.", "État du plan non confirmé.").into()));
                    }
                }
                cx.notify();
                must_read
            });
            if let Ok(true) = reread
                && let Ok(read) = this.update(cx, |m, cx| m.reread_plan(&task_id, &call, cx))
            {
                read.await;
            }
        })
    }

    /// Relit l'état du plan (`harness_plan_state`, sinon celui que joint la liste) et la liste des
    /// travailleurs, chacun seulement s'il est offert. Aucune commande ne part.
    pub fn reread_plan(&mut self, task_id: &str, call: &str, cx: &mut Context<Self>) -> Task<()> {
        let store = AgentsStore::global(cx);
        let s = store.read(cx);
        if s.link != HarnessLink::Ready || s.epoch != self.epoch || !s.tasks.contains_key(task_id)
            || self.plans.get(task_id).is_some_and(|p| p.acting.is_some())
        {
            return Task::ready(());
        }
        let (state_offered, workers_offered, epoch) = (s.plan_state_offered(), s.workers_offered(), s.epoch);
        let client = harness_client(cx);
        let plan = state_offered.then(|| client.plan_state(TaskCall::new(task_id)));
        let workers = workers_offered.then(|| client.workers(TaskCall::new(task_id)));
        let mine = self.ticket(task_id);
        let key = slot_key(&self.slots, task_id, call);
        let task_id = task_id.to_string();
        cx.spawn(async move |this, cx| {
            let (plan, workers) = futures::join!(maybe(plan), maybe(workers));
            let _ = this.update(cx, |m, cx| {
                let s = store.read(cx);
                if m.epoch != epoch || s.epoch != epoch || s.link != HarnessLink::Ready
                    || !s.tasks.contains_key(&task_id) || m.tickets.get(&task_id) != Some(&mine)
                {
                    return;
                }
                let joined = match &workers {
                    Some(Ok(list)) => list.plan.clone().map(Ok),
                    _ => None,
                };
                let control = m.plans.entry(task_id.clone()).or_default();
                match plan.or(joined) {
                    Some(Ok(state)) => {
                        control.state = Some(state);
                        control.error = None;
                    }
                    Some(Err(error)) => {
                        control.state = None;
                        control.error = Some(error);
                    }
                    None => {}
                }
                let read = m.departures.reads.entry(key).or_default();
                read.workers = workers.and_then(Result::ok);
                cx.notify();
            });
        })
    }
}
