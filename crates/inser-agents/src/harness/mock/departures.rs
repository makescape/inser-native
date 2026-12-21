//! US28 · double typé d'un coordinateur et de son plan à trois étapes, pour essayer le contrôle
//! des départs sans quota ni moteur : A tourne, B dépend de A, C attend une place (une seule
//! place de travailleur). Rien ne démarre seul : une admission n'a lieu que sur
//! [`DepartureDouble::admit`], déclencheur explicite de la simulation. Aucun fichier, processus,
//! réseau ni moteur n'est touché ; les worktrees sont des chemins fictifs, jamais ouverts.
//!
//! Le double sert les méthodes réelles du Kernel 0.6.1, rien d'autre : `harness_workers`,
//! `harness_plan_state` (`{taskId}`) et `harness_plan_control` (`{taskId, action}`). `stop` y suit
//! la mise en œuvre de référence : les admissions passent en pause, le tour du coordinateur
//! s'arrête et ses travailleurs actifs sont interrompus. [`DepartureDouble::install`] pose ces
//! méthodes (et le journal du coordinateur) sur un [`MockHarness`], selon les droits choisis.

use inser_core::i18n::tr;

use std::collections::HashSet;
use std::sync::Arc;

use futures::FutureExt as _;
use parking_lot::Mutex;
use serde_json::{Value, json};

use crate::harness::HarnessFuture;
use crate::harness::mock::{MockHarness, Override};

/// Le plan déclaré par le coordinateur simulé.
pub const PLAN: &str = "p1";
/// L'appel `plan_tasks` qui l'a déclaré, et son tour.
pub const CALL: &str = "plan-us28";
pub const TURN: i64 = 1;

/// Ce que l'hôte simulé annonce, chaque droit séparément.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostRights {
    pub workers: bool,
    pub plan_state: bool,
    pub plan_control: bool,
}

impl HostRights {
    pub const FULL: Self = Self { workers: true, plan_state: true, plan_control: true };
    /// Hôte en lecture seule : la liste et l'état se lisent, aucune commande.
    pub const READ_ONLY: Self = Self { workers: true, plan_state: true, plan_control: false };
    /// Sans la liste des travailleurs (option Missions absente) : état et commandes du plan seuls.
    pub const PLAN_ONLY: Self = Self { workers: false, plan_state: true, plan_control: true };
    pub const NONE: Self = Self { workers: false, plan_state: false, plan_control: false };

    /// L'inventaire annoncé (`harness_methods`) : le journal, puis les méthodes offertes.
    pub fn inventory(self) -> HashSet<String> {
        let mut methods: HashSet<String> = HashSet::from(["harness_journal".to_string()]);
        for (on, method) in [(self.workers, "harness_workers"), (self.plan_state, "harness_plan_state"), (self.plan_control, "harness_plan_control")] {
            if on {
                methods.insert(method.into());
            }
        }
        methods
    }
}

/// La réponse à la prochaine commande de plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlAnswer {
    /// Appliquée et confirmée.
    Normal,
    /// Refusée, sans effet.
    Refuse(String),
    /// Appliquée, mais la réponse se perd en chemin.
    Lose,
    /// Appliquée, la réponse n'arrive jamais (le lien tombe avant).
    Hang,
}

/// Le message d'une réponse perdue, tel que le client le rapporte.
pub const LOST: &str = "termorcharness n'a pas répondu à harness_plan_control";

#[derive(Debug, Clone)]
struct Step {
    id: &'static str,
    title: &'static str,
    after: Vec<&'static str>,
    /// La tâche du travailleur et son état de session (`working`, `failed`…).
    worker: Option<(String, String)>,
    /// L'état que le plan a journalisé (`plan.node`), vide tant qu'il n'a rien dit.
    plan_state: String,
}

#[derive(Debug)]
struct DoubleState {
    coordinator: String,
    steps: Vec<Step>,
    paused: bool,
    coordinator_running: bool,
    slots: usize,
    events: Vec<Value>,
    spawned: Vec<String>,
    controls: Vec<String>,
    rights: HostRights,
    next: ControlAnswer,
    enabled: bool,
}

impl DoubleState {
    fn push(&mut self, kind: &str, payload: Value) {
        let seq = self.events.len() as i64 + 1;
        self.events.push(json!({"taskId": self.coordinator, "turn": TURN, "seq": seq, "tsMs": seq, "kind": kind, "payload": payload}));
    }

    fn active(&self) -> usize {
        self.steps.iter().filter(|s| s.worker.as_ref().is_some_and(|(_, state)| active_state(state))).count()
    }

    fn step(&mut self, node: &str) -> &mut Step {
        self.steps.iter_mut().find(|s| s.id == node).expect("étape du double")
    }

    /// Les prérequis de `step` : tous acceptés, l'un en échec, ou encore en cours.
    fn prerequisites(&self, step: &Step) -> Prereq {
        let mut pending = false;
        for id in &step.after {
            let Some(before) = self.steps.iter().find(|s| s.id == *id) else { return Prereq::Pending };
            match before.plan_state.as_str() {
                "done" => {}
                "failed" | "interrupted" => return Prereq::Failed,
                _ => pending = true,
            }
        }
        if pending { Prereq::Pending } else { Prereq::Done }
    }

    fn spawn(&mut self, index: usize) -> String {
        let task = format!("{}-w{}", self.coordinator, self.spawned.len() + 1);
        let node = self.steps[index].id;
        self.steps[index].worker = Some((task.clone(), "working".into()));
        self.steps[index].plan_state = "working".into();
        self.spawned.push(node.to_string());
        self.push("worker.spawned", json!({"plan": PLAN, "toolId": CALL, "node": node, "task": task}));
        node.to_string()
    }

    fn holds(&self) -> Vec<Value> {
        let full = self.active() >= self.slots;
        self.steps
            .iter()
            .filter(|s| s.worker.is_none() && s.plan_state.is_empty())
            .filter(|s| full && self.prerequisites(s) == Prereq::Done)
            .map(|s| json!({
                "plan": PLAN, "node": s.id, "state": "waiting",
                "reason": tr("No free worker slot.", "Aucune place de travailleur libre."),
                "action": tr("Wait for a running worker to finish.", "Attendre la fin d’un travailleur en cours."),
            }))
            .collect()
    }

    fn plan_state(&self) -> Value {
        json!({"paused": self.paused, "holds": self.holds()})
    }

    fn workers(&self) -> Value {
        let workers: Vec<Value> = self
            .steps
            .iter()
            .filter_map(|s| s.worker.as_ref().map(|w| (s, w)))
            .map(|(s, (task, state))| json!({
                "taskId": task, "title": s.title, "engine": "codex", "state": state,
                // Fictif, jamais ouvert : le double ne touche aucun dossier.
                "worktree": format!("worktrees/{task}"),
                // Le dernier point n'est connu que pour une étape acceptée ; ailleurs, absent.
                "checkpoint": (s.plan_state == "done").then(|| format!("{}-checkpoint", s.id)),
                "detail": Value::Null,
            }))
            .collect();
        json!({"enabled": self.enabled, "workers": workers, "plan": self.plan_state()})
    }

    /// `harness_plan_control` (Kernel 0.6.1) : `paused = action != resume` ; `stop` arrête le tour
    /// du coordinateur et interrompt ses travailleurs actifs.
    fn control(&mut self, action: &str) -> Result<(), String> {
        self.controls.push(action.to_string());
        if let ControlAnswer::Refuse(error) = &self.next {
            let error = error.clone();
            self.next = ControlAnswer::Normal;
            return Err(error);
        }
        match action {
            "pause" | "resume" | "stop" => {}
            other => return Err(format!("unknown plan action {other}")),
        }
        self.paused = action != "resume";
        if action == "stop" {
            self.coordinator_running = false;
            let stopped: Vec<String> = self
                .steps
                .iter_mut()
                .filter_map(|s| {
                    let (task, state) = s.worker.as_mut()?;
                    if !active_state(state) {
                        return None;
                    }
                    *state = "interrupted".into();
                    Some(task.clone())
                })
                .collect();
            for task in stopped {
                self.push("worker.stopped", json!({"task": task, "reason": "plan stopped"}));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Prereq {
    Done,
    Pending,
    Failed,
}

/// Une méthode que l'hôte simulé n'offre pas : refusée comme inconnue, sans effet.
fn unknown(method: &str) -> HarnessFuture<Value> {
    futures::future::ready(Err(format!("unknown method {method}"))).boxed()
}

/// Une session de travailleur encore active selon l'hôte.
fn active_state(state: &str) -> bool {
    matches!(state, "starting" | "working" | "queued" | "waiting_for_user")
}

/// Le double partagé (clonable) entre le test, la vue et les méthodes posées sur le mock.
#[derive(Clone)]
pub struct DepartureDouble(Arc<Mutex<DoubleState>>);

impl DepartureDouble {
    /// A tourne déjà (premier départ), B dépend de A, C attend la seule place.
    pub fn three_steps(coordinator: &str) -> Self {
        let steps = vec![
            Step { id: "a", title: tr("Data schema", "Schéma des données"), after: vec![], worker: None, plan_state: String::new() },
            Step { id: "b", title: tr("Export route", "Route d’export"), after: vec!["a"], worker: None, plan_state: String::new() },
            Step { id: "c", title: tr("Export tests", "Tests de l’export"), after: vec![], worker: None, plan_state: String::new() },
        ];
        let mut state = DoubleState {
            coordinator: coordinator.to_string(),
            steps,
            paused: false,
            coordinator_running: true,
            slots: 1,
            events: vec![],
            spawned: vec![],
            controls: vec![],
            rights: HostRights::FULL,
            next: ControlAnswer::Normal,
            enabled: true,
        };
        let nodes: Vec<Value> = state.steps.iter().map(|s| json!({"id": s.id, "title": s.title, "after": s.after})).collect();
        state.push("plan.declared", json!({"plan": PLAN, "toolId": CALL, "nodes": nodes}));
        state.spawn(0);
        Self(Arc::new(Mutex::new(state)))
    }

    /// Déclencheur explicite : admet les étapes éligibles tant qu'il reste une place. Rien en
    /// pause ; jamais une étape dont un prérequis a échoué. Rend les étapes parties.
    pub fn admit(&self) -> Vec<String> {
        let mut s = self.0.lock();
        let mut started = vec![];
        if s.paused {
            return started;
        }
        for index in 0..s.steps.len() {
            let step = s.steps[index].clone();
            if step.worker.is_some() || !step.plan_state.is_empty() || s.active() >= s.slots {
                continue;
            }
            if s.prerequisites(&step) == Prereq::Done {
                started.push(s.spawn(index));
            }
        }
        started
    }

    /// Le travailleur de `node` échoue (session et plan).
    pub fn fail(&self, node: &str, error: &str) {
        let mut s = self.0.lock();
        let step = s.step(node);
        if let Some((_, state)) = step.worker.as_mut() {
            *state = "failed".into();
        }
        step.plan_state = "failed".into();
        s.push("plan.node", json!({"plan": PLAN, "node": node, "state": "failed", "error": error}));
    }

    /// Le travailleur de `node` finit et le plan accepte son travail.
    pub fn finish(&self, node: &str) {
        let mut s = self.0.lock();
        let step = s.step(node);
        if let Some((_, state)) = step.worker.as_mut() {
            *state = "done".into();
        }
        step.plan_state = "done".into();
        let commit = format!("{node}-checkpoint");
        s.push("plan.node", json!({"plan": PLAN, "node": node, "state": "done", "accepted": {"commit": commit}}));
    }

    pub fn answer_next(&self, answer: ControlAnswer) {
        self.0.lock().next = answer;
    }

    pub fn set_rights(&self, rights: HostRights) {
        self.0.lock().rights = rights;
    }

    /// L'option enregistrée du coordinateur (`WorkerSessions.enabled`).
    pub fn set_enabled(&self, enabled: bool) {
        self.0.lock().enabled = enabled;
    }

    pub fn rights(&self) -> HostRights {
        self.0.lock().rights
    }

    /// Les étapes parties, dans l'ordre (A compris).
    pub fn spawned(&self) -> Vec<String> {
        self.0.lock().spawned.clone()
    }

    /// Les actions reçues par `harness_plan_control`, refusées comprises.
    pub fn controls(&self) -> Vec<String> {
        self.0.lock().controls.clone()
    }

    pub fn paused(&self) -> bool {
        self.0.lock().paused
    }

    pub fn coordinator_running(&self) -> bool {
        self.0.lock().coordinator_running
    }

    /// L'état de session du travailleur de `node` ; `None` : jamais parti.
    pub fn worker_state(&self, node: &str) -> Option<String> {
        self.0.lock().steps.iter().find(|s| s.id == node).and_then(|s| s.worker.as_ref().map(|(_, state)| state.clone()))
    }

    /// La tâche du travailleur de `node`.
    pub fn worker_task(&self, node: &str) -> Option<String> {
        self.0.lock().steps.iter().find(|s| s.id == node).and_then(|s| s.worker.as_ref().map(|(task, _)| task.clone()))
    }

    /// Pose le journal et les trois méthodes du Kernel sur `mock`. Une méthode que les droits
    /// n'offrent pas répond comme une méthode inconnue, sans effet.
    pub fn install(&self, mock: &MockHarness) {
        let double = self.clone();
        let journal: Override = Arc::new(move |_: Value, _: &MockHarness| futures::future::ready(Ok(Value::Array(double.0.lock().events.clone()))).boxed());
        mock.set_override("harness_journal", Some(journal));
        let double = self.clone();
        let workers: Override = Arc::new(move |_: Value, _: &MockHarness| {
            let s = double.0.lock();
            if !s.rights.workers {
                return unknown("harness_workers");
            }
            futures::future::ready(Ok(s.workers())).boxed()
        });
        mock.set_override("harness_workers", Some(workers));
        let double = self.clone();
        let state: Override = Arc::new(move |_: Value, _: &MockHarness| {
            let s = double.0.lock();
            if !s.rights.plan_state {
                return unknown("harness_plan_state");
            }
            futures::future::ready(Ok(s.plan_state())).boxed()
        });
        mock.set_override("harness_plan_state", Some(state));
        let double = self.clone();
        let control: Override = Arc::new(move |params: Value, _: &MockHarness| {
            let mut s = double.0.lock();
            if !s.rights.plan_control {
                return unknown("harness_plan_control");
            }
            let action = params.get("action").and_then(Value::as_str).unwrap_or_default().to_string();
            let answer = s.next.clone();
            if let Err(error) = s.control(&action) {
                return futures::future::ready(Err(error)).boxed();
            }
            s.next = ControlAnswer::Normal;
            match answer {
                ControlAnswer::Lose => futures::future::ready(Err(LOST.to_string())).boxed(),
                ControlAnswer::Hang => futures::future::pending().boxed(),
                _ => futures::future::ready(Ok(s.plan_state())).boxed(),
            }
        });
        mock.set_override("harness_plan_control", Some(control));
    }
}
