//! Double à la forme du Kernel de référence (orcharness 0.6.1, identique en 0.6.8 sur ces
//! points) pour les essais sans coût de DEV-INS-8. Il reprend, d'après
//! `kernel/core/src/harness/mission.rs` :
//! - la vue projetée que rend `harness_mission_state` (`project`) : `null` sans mission, sinon
//!   `revision` (chaîne), `number`, `previous`, `plan.tasks` (champs `done_when`, `max_attempts`),
//!   `state`, `executionAvailable`, `reason`, `pendingRevision` (avec `changes`,
//!   `invalidatedNodes`, `proposalSeq`), `lastDecision`. Ni curseur ni liste d'actions ;
//! - la décision stricte `{taskId, decision:{operator, idempotencyKey, revision, action,
//!   questionId?, answer?, confirmation?, budget?, restrictionPolicy?, attemptId?}}`
//!   (`deny_unknown_fields`) et ses refus textuels (révision périmée, clé déjà prise, état qui
//!   n'admet pas la décision, drapeau `missions` coupé) ;
//! - la règle d'approbation : sans exécuteur certifié, `approve` mène à `held` avec la raison
//!   `STOP_UNAVAILABLE` (essai RPC du Kernel, `rpc.rs`).
//!
//! Simplifications assumées : l'exécution (`execution`) est un objet opaque minimal, l'arrêt et
//! l'annulation se règlent aussitôt, `harness_plan_control` ne touche pas la mission (il porte
//! sur les plans manuels du coordinateur). Les questions et tentatives ne sont pas simulées ici
//! (leur forme dans `execution` n'est pas lue par le client).

use std::collections::HashMap;
use std::sync::Arc;

use parking_lot::Mutex;
use serde_json::{Map, Value, json};

use crate::harness::mock::MockHarness;

/// `STOP_UNAVAILABLE` du Kernel.
pub const STOP_UNAVAILABLE: &str = "No engine and sandbox combination proves that every process stops after a supervisor failure.";
/// Révision visée absente, close ou périmée.
pub const STALE: &str = "mission revision is missing, closed or stale";
/// L'état de la mission n'admet pas la décision.
pub const NOT_ALLOWED: &str = "this mission state does not allow that operator decision";
/// Une clé d'idempotence réutilisée pour une autre décision.
pub const KEY_TAKEN: &str = "idempotency key already belongs to another decision";
/// Le drapeau `missions` coupé (seule la décision le vérifie ; la lecture rend la vue).
pub const UNAVAILABLE: &str = "missions are unavailable for this task";
/// La réponse perdue après l'effet.
pub const LOST: &str = "orcharness did not respond to harness_mission_decide";

const FIELDS: [&str; 10] =
    ["operator", "idempotencyKey", "revision", "action", "questionId", "answer", "confirmation", "budget", "restrictionPolicy", "attemptId"];
const ACTIONS: [&str; 14] = [
    "approve", "reject", "pause", "resume", "revise_budget", "set_restriction_policy", "retry", "abandon", "force_stop", "answer", "stop",
    "cancel", "prepare_apply", "apply",
];

#[derive(Debug, Default)]
pub struct KernelState {
    pub task_id: String,
    /// Le drapeau `missions`.
    pub enabled: bool,
    /// Un exécuteur certifie les arrêts : `approve` lance au lieu de retenir.
    pub executor: bool,
    pub view: Value,
    pub seq: i64,
    number: u64,
    keys: HashMap<String, (Value, Value)>,
    /// Les décisions acceptées (action), une par clé.
    pub applied: Vec<String>,
    pub lose_next: bool,
    /// Démonstration : pas encore de coordinateur ; la première tâche qui lit sa mission le devient.
    pub lazy: bool,
}

fn label_ok(value: &str) -> bool {
    !value.is_empty() && value.len() <= 128 && value.bytes().all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
}

/// `revision_changes` du Kernel : nœuds et champs du plan qui diffèrent, avant et après.
pub fn revision_changes(previous: &Value, current: &Value) -> Value {
    let tasks_of = |plan: &Value| -> Map<String, Value> {
        plan["tasks"].as_array().into_iter().flatten().filter_map(|t| t["id"].as_str().map(|id| (id.to_owned(), t.clone()))).collect()
    };
    let (before, after) = (tasks_of(previous), tasks_of(current));
    let mut ids: Vec<&String> = before.keys().chain(after.keys()).collect();
    ids.sort();
    ids.dedup();
    let tasks: Map<String, Value> = ids
        .into_iter()
        .filter(|id| before.get(*id) != after.get(*id))
        .map(|id| (id.clone(), json!({ "before": before.get(id), "after": after.get(id) })))
        .collect();
    let mut names: Vec<&String> = [previous, current].into_iter().filter_map(Value::as_object).flat_map(Map::keys).collect();
    names.sort();
    names.dedup();
    let fields: Map<String, Value> = names
        .into_iter()
        .filter(|n| n.as_str() != "tasks" && previous.get(*n) != current.get(*n))
        .map(|n| (n.clone(), json!({ "before": previous.get(n), "after": current.get(n) })))
        .collect();
    json!({ "tasks": tasks, "fields": fields })
}

fn can_replan(view: &Value) -> bool {
    view["execution"].is_object() && matches!(view["state"].as_str(), Some("running" | "paused" | "stopped" | "budget_held" | "held" | "verified"))
}

fn opened(view: &Value) -> bool {
    view["pendingRevision"].is_object()
        || matches!(
            view["state"].as_str(),
            Some(
                "awaiting_approval" | "held" | "running" | "paused" | "stopping" | "stopped" | "budget_held" | "cancelling" | "applying"
                    | "application_uncertain" | "executor_unavailable" | "replanning"
            )
        )
}

/// Une tâche de plan telle que le Kernel la garde après `checked_tasks`.
pub fn task(id: &str, title: &str, prompt: &str, after: &[&str], done_when: &str) -> Value {
    json!({
        "id": id, "title": title, "prompt": prompt, "after": after, "done_when": done_when,
        "max_attempts": 2, "checks": ["unit"], "verify": "checks", "touches": [format!("src/{id}.rs")],
    })
}

impl KernelState {
    fn plan(&self, tasks: Vec<Value>, deadline_secs: u64) -> Value {
        json!({
            "tasks": tasks, "note": "", "unattended": false, "deadlineSecs": deadline_secs,
            "budget": { "costUsd": 5, "tokens": 400000, "turns": 40 }, "finalChecks": ["unit"],
            "repo": "/projet", "base": "b0", "permissionMode": "auto", "limits": { "maxNodes": 8 }, "tainted": false,
        })
    }

    /// `mission.revision_proposed` puis sa projection.
    pub fn propose(&mut self, tasks: Vec<Value>, deadline_secs: u64) -> String {
        self.number += 1;
        self.seq += 1;
        let revision = format!("{:064x}", 0xa11ce_u64 * 1000 + self.number);
        let plan = self.plan(tasks, deadline_secs);
        let previous = self.view["revision"].clone();
        let mut draft = json!({
            "number": self.number, "previous": previous, "revision": revision, "plan": plan,
            "planDigest": format!("digest-{}", self.number), "toolId": "mission-tool", "proposalSeq": self.seq,
        });
        if self.view["revision"].is_string() && self.view["revision"] == draft["previous"] {
            draft["changes"] = revision_changes(&self.view["plan"], &draft["plan"]);
        }
        if can_replan(&self.view) && draft["previous"] == self.view["revision"] {
            let changed: Vec<String> = draft["changes"]["tasks"].as_object().map(|t| t.keys().cloned().collect()).unwrap_or_default();
            draft["invalidatedNodes"] = json!(changed);
            self.view["pendingRevision"] = draft;
        } else {
            self.view = draft;
            self.view["state"] = json!("awaiting_approval");
            self.view["executionAvailable"] = json!(false);
        }
        revision
    }

    fn set_state(&mut self, state: &str) {
        self.view["state"] = json!(state);
        if self.view["execution"].is_object() {
            self.view["execution"]["state"] = json!(state);
        }
    }

    pub fn decide(&mut self, params: &Value) -> Result<Value, String> {
        let top = params.as_object().ok_or("invalid type: expected struct Call")?;
        if let Some(k) = top.keys().find(|k| !matches!(k.as_str(), "taskId" | "decision")) {
            return Err(format!("unknown field `{k}`, expected `taskId` or `decision`"));
        }
        let decision = top.get("decision").and_then(Value::as_object).ok_or("missing field `decision`")?;
        if let Some(k) = decision.keys().find(|k| !FIELDS.contains(&k.as_str())) {
            return Err(format!("unknown field `{k}`"));
        }
        let text = |k: &str| decision.get(k).and_then(Value::as_str);
        let (Some(operator), Some(key), Some(revision), Some(action)) = (text("operator"), text("idempotencyKey"), text("revision"), text("action"))
        else {
            return Err("missing field or invalid type in decision".into());
        };
        if !ACTIONS.contains(&action) {
            return Err(format!("unknown variant `{action}`"));
        }
        if !self.enabled || top.get("taskId").and_then(Value::as_str) != Some(self.task_id.as_str()) {
            return Err(UNAVAILABLE.into());
        }
        match (action, decision.contains_key("questionId") || decision.contains_key("answer")) {
            ("answer", _) => return Err("invalid mission question or answer".into()),
            (_, true) => return Err("question data requires an answer decision".into()),
            _ => {}
        }
        if matches!(action, "retry" | "abandon" | "force_stop") {
            return Err("this mission control requires an exact attemptId".into());
        }
        if decision.contains_key("attemptId") {
            return Err("attemptId requires a node control".into());
        }
        if !label_ok(operator) || !label_ok(key) {
            return Err("invalid operator or idempotency key".into());
        }
        let fingerprint = json!({ "operator": operator, "revision": revision, "action": action });
        if let Some((seen, payload)) = self.keys.get(key) {
            return if *seen == fingerprint { Ok(payload.clone()) } else { Err(KEY_TAKEN.into()) };
        }
        let pending = self.view["pendingRevision"].clone();
        let pending_decision = pending["revision"] == revision && matches!(action, "approve" | "reject");
        if !pending_decision && (self.view["revision"] != revision || !opened(&self.view)) {
            return Err(STALE.into());
        }
        let execution = self.view["execution"].is_object();
        let state = self.view["state"].as_str().unwrap_or_default().to_string();
        let mut reason = Value::Null;
        let mut approved = false;
        match action {
            "approve" if pending_decision && can_replan(&self.view) && self.executor => {
                let run = self.view["execution"].clone();
                self.view = pending;
                self.view.as_object_mut().map(|o| o.remove("invalidatedNodes"));
                self.view["execution"] = run;
                self.view["executionAvailable"] = json!(true);
                self.set_state("replanning");
                approved = true;
            }
            "reject" if pending_decision => {
                self.view.as_object_mut().map(|o| o.remove("pendingRevision"));
            }
            "approve" if !execution && self.executor => {
                self.view["execution"] = json!({ "revision": revision, "state": "running", "trials": [] });
                self.view["executionAvailable"] = json!(true);
                self.set_state("running");
                approved = true;
            }
            "approve" if !execution => {
                self.set_state("held");
                reason = json!(STOP_UNAVAILABLE);
            }
            "reject" if !execution => self.set_state("rejected"),
            "pause" if self.executor && state == "running" => self.set_state("paused"),
            "resume" if self.executor && matches!(state.as_str(), "paused" | "stopped") => self.set_state("running"),
            "stop" if self.executor && execution => self.set_state("stopped"),
            "cancel" if (self.executor && execution) || !execution => {
                self.set_state("cancelled");
                self.view.as_object_mut().map(|o| o.remove("pendingRevision"));
            }
            _ => return Err(NOT_ALLOWED.into()),
        }
        if approved {
            self.view["approvedBy"] = json!(operator);
        }
        if !reason.is_null() {
            self.view["reason"] = reason.clone();
        }
        self.seq += 1;
        let payload = json!({
            "revision": revision, "operator": operator, "idempotencyKey": key, "action": action,
            "state": self.view["state"], "approved": approved, "reason": reason,
        });
        self.view["lastDecision"] = payload.clone();
        self.keys.insert(key.to_string(), (fingerprint, payload.clone()));
        self.applied.push(action.to_string());
        if std::mem::take(&mut self.lose_next) {
            return Err(LOST.into());
        }
        Ok(payload)
    }
}

/// La poignée du double, partagée avec les remplacements posés sur le mock.
#[derive(Clone)]
pub struct KernelDouble(pub Arc<Mutex<KernelState>>);

impl KernelDouble {
    /// Un coordinateur sans mission, drapeau `missions` allumé, sans exécuteur certifié.
    pub fn new(task_id: &str) -> Self {
        Self(Arc::new(Mutex::new(KernelState { task_id: task_id.into(), enabled: true, view: Value::Null, ..Default::default() })))
    }

    pub fn with<R>(&self, f: impl FnOnce(&mut KernelState) -> R) -> R {
        f(&mut self.0.lock())
    }

    /// Les trois tâches de l'exemple (`schema`, puis `export` et `tests`).
    pub fn tasks(schema_prompt: &str) -> Vec<Value> {
        vec![
            task("schema", "Schéma des données", schema_prompt, &[], "Le schéma compile."),
            task("export", "Route d'export", "Écris la route d'export.", &["schema"], "La route répond."),
            task("tests", "Tests de l'export", "Couvre l'export.", &["schema"], "Les tests passent."),
        ]
    }

    /// Démonstration (`INSER_MOCK_MISSION=kernel`) : une première révision de trois tâches à
    /// approuver, sans coordinateur tant qu'aucune tâche n'a lu sa mission. Un exécuteur certifie
    /// les arrêts : approuvée, la mission passe en cours (pause, reprise, arrêt, annulation).
    pub fn demo() -> Self {
        let double = Self::new("");
        double.with(|s| {
            s.executor = true;
            s.lazy = true;
            s.propose(Self::tasks("Ajoute le champ d'export."), 86400);
        });
        double
    }

    /// [`Self::install`] plus l'annonce des deux méthodes dans l'inventaire du mock.
    pub fn install_demo(&self, mock: &MockHarness) {
        self.install(mock);
        super::operator::announce_mission_methods(mock);
    }

    /// Remplace `harness_mission_state`, `harness_mission_decide` et `harness_plan_control`.
    pub fn install(&self, mock: &MockHarness) {
        let me = self.clone();
        mock.set_override("harness_mission_state", Some(Arc::new(move |params: Value, _: &MockHarness| {
            let mut s = me.0.lock();
            if let Some(task) = super::operator::lazy_owner(s.lazy && s.task_id.is_empty(), &params) {
                s.task_id = task;
            }
            let reply = match params.as_object() {
                Some(o) if o.len() == 1 && params["taskId"] == json!(s.task_id) => Ok(s.view.clone()),
                Some(o) if o.len() == 1 && params["taskId"].is_string() => Ok(Value::Null),
                _ => Err("missing field `taskId`".to_string()),
            };
            Box::pin(futures::future::ready(reply))
        })));
        let me = self.clone();
        mock.set_override("harness_mission_decide", Some(Arc::new(move |params: Value, _: &MockHarness| {
            let reply = me.0.lock().decide(&params);
            Box::pin(futures::future::ready(reply))
        })));
        mock.set_override("harness_plan_control", Some(Arc::new(move |params: Value, _: &MockHarness| {
            let reply = match params["action"].as_str() {
                Some("resume") => Ok(json!({ "paused": false })),
                Some("pause" | "stop") => Ok(json!({ "paused": true })),
                _ => Err("unknown variant".to_string()),
            };
            Box::pin(futures::future::ready(reply))
        })));
    }
}

#[cfg(test)]
mod demo_tests;

#[cfg(test)]
mod tests {
    use super::*;

    const T: &str = "desk-mission";

    fn decide(d: &KernelDouble, key: &str, revision: &str, action: &str) -> Result<Value, String> {
        d.with(|s| s.decide(&json!({ "taskId": T, "decision": { "operator": "inser", "idempotencyKey": key, "revision": revision, "action": action } })))
    }

    /// Les mêmes faits que l'essai RPC du Kernel (`mission_rpc_shows_unavailable_execution_and_replays_the_operator_receipt`).
    #[test]
    fn kernel_approbation_retenue_cle_rejouee_et_revision_perimee() {
        let d = KernelDouble::new(T);
        assert!(d.with(|s| s.view.is_null()));
        let rev = d.with(|s| s.propose(KernelDouble::tasks("Ajoute le champ."), 86400));
        assert_eq!(d.with(|s| s.view["state"].clone()), "awaiting_approval");
        assert_eq!(decide(&d, "k1", "former", "approve"), Err(STALE.into()));
        let held = decide(&d, "k1", &rev, "approve").unwrap();
        assert_eq!((held["state"].clone(), held["approved"].clone()), (json!("held"), json!(false)));
        assert_eq!(d.with(|s| s.view["reason"].clone()), STOP_UNAVAILABLE);
        assert_eq!(decide(&d, "k1", &rev, "approve").unwrap(), held, "même clé : même reçu");
        assert_eq!(decide(&d, "k1", &rev, "cancel"), Err(KEY_TAKEN.into()));
        assert_eq!(d.with(|s| s.applied.clone()), ["approve"]);
        let strict = d.with(|s| s.decide(&json!({ "taskId": T, "decision": { "operator": "inser", "idempotencyKey": "k2", "revision": rev, "action": "cancel", "node": "x" } })));
        assert_eq!(strict, Err("unknown field `node`".into()));
        d.with(|s| s.enabled = false);
        assert_eq!(decide(&d, "k3", &rev, "cancel"), Err(UNAVAILABLE.into()));
    }

    #[test]
    fn kernel_revision_en_cours_porte_ses_differences_et_ce_qu_elle_invalide() {
        let d = KernelDouble::new(T);
        d.with(|s| s.executor = true);
        let rev = d.with(|s| s.propose(KernelDouble::tasks("Ajoute le champ."), 86400));
        assert_eq!(decide(&d, "k1", &rev, "approve").unwrap()["state"], "running");
        let next = d.with(|s| s.propose(KernelDouble::tasks("Ajoute le champ, sans migration."), 172800));
        let view = d.with(|s| s.view.clone());
        assert_eq!((view["revision"].as_str(), view["state"].as_str()), (Some(rev.as_str()), Some("running")));
        let pending = &view["pendingRevision"];
        assert_eq!(pending["revision"], json!(next));
        assert_eq!(pending["invalidatedNodes"], json!(["schema"]));
        assert_eq!(pending["changes"]["fields"]["deadlineSecs"], json!({ "before": 86400, "after": 172800 }));
        assert!(decide(&d, "k2", &next, "approve").is_ok());
        assert_eq!(d.with(|s| (s.view["revision"].clone(), s.view["state"].clone())), (json!(next), json!("replanning")));
    }
}
