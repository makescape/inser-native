//! Double d'une mission pilotée par l'opérateur (DEV-INS-8, AC-5.10), sans coût ni moteur : un
//! instantané versionné et des décisions strictes, posés sur le harness simulé par
//! [`MissionDouble::install`] (remplacement de `harness_mission_state`, `harness_mission_decide`
//! et `harness_plan_control`). Il ne prétend pas reproduire le Kernel : sa forme est celle que
//! le client lit (`review::missions::operator`). Les cibles de ses actions de nœud (`node`,
//! `attempt`) sont les siennes ; le client les recopie sans les connaître.
//!
//! Il tient : les clés inconnues refusées ; la révision ou la tentative périmée refusée ; la clé
//! d'idempotence qui rend le même résultat sans rejouer l'effet, même après un redémarrage ; la
//! réponse perdue après l'effet ; la lecture refusée (drapeau `missions` coupé) ; les faits de la
//! mission (fin, délai, échec, question, arrêt invérifiable, redémarrage).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use parking_lot::Mutex;
use serde_json::{Map, Value, json};

use crate::harness::mock::MockHarness;

/// Ce que le double répond quand il perd sa réponse (l'effet a eu lieu).
pub const LOST: &str = "orcharness did not respond to harness_mission_decide";
/// Le refus de lecture d'un harness dont le drapeau `missions` est coupé (texte du double).
pub const MISSIONS_OFF: &str = "missions are disabled on this harness";

const OWN: [&str; 3] = ["operator", "idempotencyKey", "revision"];

#[derive(Debug, Clone, PartialEq)]
pub struct DoubleNode {
    pub id: String,
    pub title: String,
    pub prompt: String,
    pub after: Vec<String>,
    pub state: String,
    pub attempt: u64,
    pub counted: u32,
    pub max: u32,
    pub hold: Option<String>,
    pub question: Option<String>,
    pub event_seq: Option<i64>,
}

impl DoubleNode {
    fn new(id: &str, title: &str, prompt: &str, after: &[&str], state: &str, attempt: u64) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            prompt: prompt.into(),
            after: after.iter().map(|s| s.to_string()).collect(),
            state: state.into(),
            attempt,
            counted: 0,
            max: 2,
            hold: None,
            question: None,
            event_seq: None,
        }
    }

    fn open(&self) -> bool {
        matches!(self.state.as_str(), "running" | "question" | "permission" | "stopping")
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DoubleProposal {
    pub revision: u64,
    pub nodes: Vec<DoubleNode>,
    pub settings: Map<String, Value>,
    pub invalidates: Vec<String>,
    pub event_seq: i64,
}

#[derive(Debug, Default)]
pub struct DoubleState {
    pub task_id: String,
    pub cursor: i64,
    pub revision: u64,
    pub state: String,
    pub paused: bool,
    pub nodes: Vec<DoubleNode>,
    pub settings: Map<String, Value>,
    pub proposal: Option<DoubleProposal>,
    pub final_seq: Option<i64>,
    /// Les décisions journalisées (opérateur, clé, action, issue).
    pub journal: Vec<Value>,
    /// Les effets appliqués (une clé rejouée n'en ajoute pas).
    pub applied: Vec<String>,
    /// Le tour du coordinateur interrompu par un arrêt.
    pub coordinator_interrupted: bool,
    /// La prochaine décision est appliquée, puis sa réponse se perd.
    pub lose_next: bool,
    /// La prochaine décision se perd avant d'arriver : rien n'est appliqué ni retenu.
    pub drop_next: bool,
    pub refuse_reads: Option<String>,
    pub fail_reads: u32,
    pub restarts: u32,
    /// Démonstration : pas encore de coordinateur ; la première tâche qui lit sa mission le devient.
    pub lazy: bool,
    keys: HashMap<String, Result<Value, String>>,
    consumed: HashSet<String>,
}

impl DoubleState {
    fn event(&mut self) -> i64 {
        self.cursor += 1;
        self.cursor
    }

    fn node(&mut self, id: &str) -> &mut DoubleNode {
        self.nodes.iter_mut().find(|n| n.id == id).expect("nœud du double")
    }

    fn is_final(&self) -> bool {
        matches!(self.state.as_str(), "completed" | "partial" | "failed" | "cancelled")
    }

    fn recompute(&mut self) {
        if self.is_final() {
            return;
        }
        let all = |f: &dyn Fn(&DoubleNode) -> bool| self.nodes.iter().all(f);
        if all(&|n| n.state == "delivered") {
            self.state = "completed".into();
        } else if all(&|n| matches!(n.state.as_str(), "delivered" | "cancelled")) {
            self.state = "partial".into();
        } else if self.paused {
            self.state = "paused".into();
            return;
        } else if self.nodes.iter().any(|n| n.state == "held") && !self.nodes.iter().any(|n| n.open() || n.state == "pending") {
            self.state = "held".into();
            return;
        } else {
            self.state = "running".into();
            return;
        }
        let seq = self.event();
        self.final_seq = Some(seq);
    }

    fn mission_actions(&self) -> Vec<Value> {
        if self.is_final() {
            return vec![];
        }
        if self.paused { vec![json!("resume"), json!("cancel")] } else { vec![json!("pause"), json!("stop"), json!("cancel")] }
    }

    fn node_actions(&self, n: &DoubleNode) -> Vec<Value> {
        if self.is_final() {
            return vec![];
        }
        let target = |action: &str| json!({ "action": action, "node": n.id, "attempt": n.attempt });
        if let (Some(q), "question") = (&n.question, n.state.as_str()) {
            return vec![json!({ "action": "answer", "node": n.id, "attempt": n.attempt, "questionId": q })];
        }
        match (n.state.as_str(), n.hold.as_deref()) {
            ("held", Some("failed_declared" | "budget_exhausted")) => vec![target("retry"), target("cancel_node")],
            ("held", Some("unverifiable_stop")) => vec![target("force_stop"), target("abandon")],
            ("held", Some(_)) => vec![target("cancel_node")],
            _ => vec![],
        }
    }

    pub fn snapshot(&self) -> Value {
        let node = |n: &DoubleNode, with_state: bool| {
            let mut v = json!({ "id": n.id, "title": n.title, "prompt": n.prompt, "after": n.after, "maxAttempts": n.max });
            if with_state {
                let o = v.as_object_mut().unwrap();
                o.insert("state".into(), json!(n.state));
                o.insert("attempt".into(), json!(n.attempt));
                o.insert("attemptsCounted".into(), json!(n.counted));
                o.insert("holdReason".into(), json!(n.hold));
                o.insert("session".into(), json!(format!("{}-w-{}-{}", self.task_id, n.id, n.attempt)));
                o.insert("worktree".into(), json!(format!("worktrees/{}-{}", n.id, n.attempt)));
                o.insert("question".into(), json!(n.question));
                o.insert("eventSeq".into(), json!(n.event_seq));
                o.insert("actions".into(), Value::Array(self.node_actions(n)));
            }
            v
        };
        json!({
            "cursor": self.cursor,
            "revision": self.revision,
            "state": self.state,
            "settings": self.settings,
            "eventSeq": self.final_seq,
            "actions": self.mission_actions(),
            "nodes": self.nodes.iter().map(|n| node(n, true)).collect::<Vec<_>>(),
            "proposal": self.proposal.as_ref().map(|p| json!({
                "revision": p.revision,
                "nodes": p.nodes.iter().map(|n| node(n, false)).collect::<Vec<_>>(),
                "settings": p.settings,
                "invalidates": p.invalidates,
                "eventSeq": p.event_seq,
                "actions": ["approve", "reject"],
            })),
        })
    }

    /// Les actions permises, avec la révision qu'elles visent.
    fn permitted(&self) -> Vec<(u64, Map<String, Value>)> {
        let as_fields = |v: Value| match v {
            Value::String(s) => Map::from_iter([("action".to_string(), Value::String(s))]),
            Value::Object(o) => o,
            _ => Map::new(),
        };
        let mut out: Vec<(u64, Map<String, Value>)> = self.mission_actions().into_iter().map(|a| (self.revision, as_fields(a))).collect();
        if let Some(p) = &self.proposal {
            out.extend(["approve", "reject"].map(|a| (p.revision, as_fields(json!(a)))));
        }
        for n in &self.nodes {
            out.extend(self.node_actions(n).into_iter().map(|a| (self.revision, as_fields(a))));
        }
        out
    }

    pub fn decide(&mut self, params: &Value) -> Result<Value, String> {
        if std::mem::take(&mut self.drop_next) {
            return Err(LOST.into());
        }
        let top = params.as_object().ok_or("invalid params")?;
        if let Some(k) = top.keys().find(|k| !matches!(k.as_str(), "taskId" | "decision")) {
            return Err(format!("unknown field `{k}`"));
        }
        if top.get("taskId").and_then(Value::as_str) != Some(self.task_id.as_str()) {
            return Err("unknown mission".into());
        }
        let decision = top.get("decision").and_then(Value::as_object).ok_or("missing field `decision`")?;
        let text = |k: &str| decision.get(k).and_then(Value::as_str).filter(|s| !s.is_empty());
        let (Some(operator), Some(key)) = (text("operator"), text("idempotencyKey")) else {
            return Err("missing operator or idempotencyKey".into());
        };
        let (operator, key) = (operator.to_string(), key.to_string());
        if let Some(done) = self.keys.get(&key) {
            return done.clone();
        }
        let revision = decision.get("revision").and_then(Value::as_u64).ok_or("missing field `revision`")?;
        let mut fields: Map<String, Value> = decision.iter().filter(|(k, _)| !OWN.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect();
        // Le texte d'une réponse ne fait pas partie de l'action permise.
        let answer = fields.remove("answer");
        let action = fields.get("action").and_then(Value::as_str).unwrap_or_default().to_string();
        let question = fields.get("questionId").and_then(Value::as_str).map(str::to_string);
        let permitted = self.permitted();
        let outcome = if let Some(k) = fields.keys().find(|k| !matches!(k.as_str(), "action" | "node" | "attempt" | "questionId")) {
            Err(format!("unknown field `{k}`"))
        } else if (action == "answer") != answer.as_ref().and_then(Value::as_str).is_some_and(|t| !t.trim().is_empty()) {
            Err("invalid mission question or answer".into())
        } else if let Some(q) = question.as_ref().filter(|q| self.consumed.contains(*q)) {
            Err(format!("question already answered: {q}"))
        } else if permitted.iter().any(|(r, f)| *r == revision && *f == fields) {
            if let Some(q) = &question {
                self.consumed.insert(q.clone());
            }
            self.apply(&action, &fields);
            Ok(json!({ "accepted": true, "cursor": self.cursor }))
        } else if permitted.iter().any(|(_, f)| f.get("action") == fields.get("action")) {
            Err(format!("stale decision: {action} does not target the current revision or attempt"))
        } else {
            Err(format!("action not permitted: {action}"))
        };
        self.journal.push(json!({ "operator": operator, "key": key, "action": action, "ok": outcome.is_ok() }));
        self.keys.insert(key, outcome.clone());
        if outcome.is_ok() && std::mem::take(&mut self.lose_next) {
            return Err(LOST.into());
        }
        outcome
    }

    fn apply(&mut self, action: &str, fields: &Map<String, Value>) {
        self.applied.push(action.to_string());
        let node = fields.get("node").and_then(Value::as_str).map(str::to_string);
        match action {
            "pause" => self.paused = true,
            "resume" => self.paused = false,
            "stop" => {
                self.paused = true;
                self.coordinator_interrupted = true;
            }
            "cancel" => {
                for n in self.nodes.iter_mut().filter(|n| n.state != "delivered") {
                    n.state = "cancelled".into();
                }
                self.state = "cancelled".into();
                self.event();
                let seq = self.event();
                self.final_seq = Some(seq);
                return;
            }
            "approve" => {
                if let Some(p) = self.proposal.take() {
                    self.revision = p.revision;
                    self.settings = p.settings;
                    let old = std::mem::take(&mut self.nodes);
                    self.nodes = p
                        .nodes
                        .into_iter()
                        .map(|mut n| {
                            let prev = old.iter().find(|o| o.id == n.id);
                            if let Some(prev) = prev {
                                n.attempt = prev.attempt;
                                n.counted = prev.counted;
                                n.state = prev.state.clone();
                                n.hold = prev.hold.clone();
                            }
                            if p.invalidates.contains(&n.id) {
                                n.attempt += 1;
                                n.state = "running".into();
                                n.hold = None;
                            }
                            n
                        })
                        .collect();
                }
            }
            "reject" => self.proposal = None,
            "retry" => {
                let n = self.node(&node.unwrap_or_default());
                n.attempt += 1;
                n.state = "running".into();
                n.hold = None;
            }
            "cancel_node" | "abandon" => self.node(&node.unwrap_or_default()).state = "cancelled".into(),
            "answer" => {
                let n = self.node(&node.unwrap_or_default());
                n.question = None;
                n.state = "running".into();
            }
            "force_stop" => {
                let n = self.node(&node.unwrap_or_default());
                n.state = "stopping".into();
                n.hold = None;
            }
            _ => {}
        }
        self.event();
        self.recompute();
    }
}

/// Rattachement paresseux : la tâche d'une lecture bien formée (`{taskId}` seul), si le double
/// attend encore son coordinateur. Une lecture mal formée ne rattache rien.
pub(crate) fn lazy_owner(waiting: bool, params: &Value) -> Option<String> {
    let task = params.get("taskId").and_then(Value::as_str).filter(|t| !t.is_empty())?;
    (waiting && params.as_object().is_some_and(|o| o.len() == 1)).then(|| task.to_string())
}

/// Démonstration : `harness_methods` cite les deux méthodes de mission, en plus de ce que le
/// harness simulé annonce. Sans inventaire servi (aucune capacité négociée active), il annonce
/// les méthodes qu'il sert, comme `INSER_MOCK_PLAN_DECISION=1`.
pub(crate) fn announce_mission_methods(mock: &MockHarness) {
    const METHODS: &str = crate::harness::client::inser_methods::METHODS;
    mock.set_override(METHODS, Some(Arc::new(|params: Value, mock: &MockHarness| {
        let served = mock.real_call(METHODS, params);
        Box::pin(async move {
            let mut names: Vec<Value> = match served.await {
                Ok(Value::Array(names)) => names,
                _ => crate::harness::mock::steering::SERVED.iter().map(|m| json!(m)).collect(),
            };
            for method in ["harness_mission_state", "harness_mission_decide"] {
                if !names.contains(&json!(method)) {
                    names.push(json!(method));
                }
            }
            Ok(Value::Array(names))
        })
    })));
}

/// La poignée du double ; clonable, partagée avec les remplacements posés sur le mock.
#[derive(Clone)]
pub struct MissionDouble(pub Arc<Mutex<DoubleState>>);

impl MissionDouble {
    /// Trois nœuds (`schema`, puis `export` et `tests`), révision 1 approuvée, `schema` lancé.
    pub fn new(task_id: &str) -> Self {
        let state = DoubleState {
            task_id: task_id.into(),
            cursor: 10,
            revision: 1,
            state: "running".into(),
            nodes: vec![
                DoubleNode::new("schema", "Schéma des données", "Ajoute le champ d'export.", &[], "running", 1),
                DoubleNode::new("export", "Route d'export", "Écris la route d'export.", &["schema"], "pending", 0),
                DoubleNode::new("tests", "Tests de l'export", "Couvre l'export.", &["schema"], "pending", 0),
            ],
            settings: Map::from_iter([("deadline".to_string(), json!("2026-12-20T18:00:00Z")), ("maxWorkers".to_string(), json!(3))]),
            ..Default::default()
        };
        Self(Arc::new(Mutex::new(state)))
    }

    /// Démonstration (`INSER_MOCK_MISSION=operator`) : la mission de [`Self::new`] avec une
    /// consigne révisée à approuver, sans coordinateur tant qu'aucune tâche n'a lu sa mission.
    pub fn demo() -> Self {
        let double = Self::new("");
        double.propose_prompt("schema", "Ajoute le champ d'export, sans migration.");
        double.with(|s| s.lazy = true);
        double
    }

    /// [`Self::install`] plus l'annonce des deux méthodes dans l'inventaire du mock
    /// ([`announce_mission_methods`]).
    pub fn install_demo(&self, mock: &MockHarness) {
        self.install(mock);
        announce_mission_methods(mock);
    }

    /// Remplace les trois méthodes sur `mock`. Les appels restent comptés par le mock.
    pub fn install(&self, mock: &MockHarness) {
        let me = self.clone();
        mock.set_override("harness_mission_state", Some(Arc::new(move |params: Value, _: &MockHarness| {
            let mut s = me.0.lock();
            if let Some(task) = lazy_owner(s.lazy && s.task_id.is_empty(), &params) {
                s.task_id = task;
            }
            let reply = if let Some(off) = s.refuse_reads.clone() {
                Err(off)
            } else if s.fail_reads > 0 {
                s.fail_reads -= 1;
                Err("orcharness is unreachable".into())
            } else if params.as_object().is_some_and(|o| o.len() == 1) && params["taskId"] == json!(s.task_id) {
                Ok(s.snapshot())
            } else if params["taskId"].is_string() {
                Ok(Value::Null)
            } else {
                Err("missing field `taskId`".into())
            };
            Box::pin(futures::future::ready(reply))
        })));
        let me = self.clone();
        mock.set_override("harness_mission_decide", Some(Arc::new(move |params: Value, _: &MockHarness| {
            let reply = me.0.lock().decide(&params);
            Box::pin(futures::future::ready(reply))
        })));
        let me = self.clone();
        mock.set_override("harness_plan_control", Some(Arc::new(move |params: Value, _: &MockHarness| {
            let mut s = me.0.lock();
            let reply = match params["action"].as_str() {
                // L'arrêt suspend la mission et interrompt le tour du coordinateur.
                Some(a @ ("pause" | "resume" | "stop")) if !s.is_final() => {
                    s.apply(a, &Map::new());
                    Ok(json!({ "paused": s.paused }))
                }
                _ => Err("plan control refused".to_string()),
            };
            Box::pin(futures::future::ready(reply))
        })));
    }

    pub fn with<R>(&self, f: impl FnOnce(&mut DoubleState) -> R) -> R {
        f(&mut self.0.lock())
    }

    // ---------- faits de la mission (AC-5.10) ----------

    /// Tous les nœuds rendus : la mission est terminée.
    pub fn complete_all(&self) {
        self.with(|s| {
            for n in &mut s.nodes {
                n.state = "delivered".into();
                n.hold = None;
            }
            s.event();
            s.recompute();
        });
    }

    /// Délai du nœud dépassé : clôture `timeout` comptée, tentative remplacée.
    pub fn timeout(&self, node: &str) {
        self.with(|s| {
            let n = s.node(node);
            n.counted += 1;
            n.attempt += 1;
            n.state = "running".into();
            s.event();
            s.recompute();
        });
    }

    /// Rapport « échec » : clôture `failed` comptée, nœud retenu « échec déclaré ».
    pub fn report_failed(&self, node: &str) {
        self.with(|s| {
            let seq = s.event();
            let n = s.node(node);
            n.counted += 1;
            n.state = "held".into();
            n.hold = Some("failed_declared".into());
            n.event_seq = Some(seq);
            s.recompute();
        });
    }

    /// Le coordinateur propose une consigne révisée pour `node` ; elle invalide ses dépendants.
    pub fn propose_prompt(&self, node: &str, prompt: &str) {
        self.with(|s| {
            let seq = s.event();
            let mut nodes = s.nodes.clone();
            nodes.iter_mut().find(|n| n.id == node).expect("nœud").prompt = prompt.into();
            let mut invalidates = vec![node.to_string()];
            invalidates.extend(s.nodes.iter().filter(|n| n.after.iter().any(|a| a == node)).map(|n| n.id.clone()));
            let mut settings = s.settings.clone();
            settings.insert("deadline".into(), json!("2026-12-21T18:00:00Z"));
            s.proposal = Some(DoubleProposal { revision: s.revision + 1, nodes, settings, invalidates, event_seq: seq });
        });
    }

    /// Rapport « bloqué » : une question à usage unique.
    pub fn ask(&self, node: &str, question: &str) {
        self.with(|s| {
            let seq = s.event();
            let n = s.node(node);
            n.state = "question".into();
            n.question = Some(question.into());
            n.event_seq = Some(seq);
        });
    }

    /// Une réponse (du modèle ou de l'utilisateur) : la première valide consomme la question.
    pub fn answer(&self, question: &str) -> Result<(), String> {
        self.with(|s| {
            if !s.consumed.insert(question.to_string()) {
                return Err(format!("question already answered: {question}"));
            }
            let n = s.nodes.iter_mut().find(|n| n.question.as_deref() == Some(question)).ok_or("unknown question")?;
            n.question = None;
            n.state = "running".into();
            s.event();
            Ok(())
        })
    }

    /// Rapport « réussi » sans preuve d'arrêt : retenu « arrêt invérifiable ».
    pub fn unproven_stop(&self, node: &str) {
        self.with(|s| {
            let seq = s.event();
            let n = s.node(node);
            n.state = "held".into();
            n.hold = Some("unverifiable_stop".into());
            n.event_seq = Some(seq);
            s.recompute();
        });
    }

    /// La preuve d'arrêt arrive après un arrêt forcé : le nœud est rendu.
    pub fn prove_stop(&self, node: &str) {
        self.with(|s| {
            let n = s.node(node);
            if n.state == "stopping" {
                n.state = "delivered".into();
            }
            s.event();
            s.recompute();
        });
    }

    /// Redémarrage du daemon en cours de mission : les tentatives ouvertes sont closes `crash`
    /// (comptées) puis remplacées ; le journal et les clés d'idempotence restent.
    pub fn restart(&self) {
        self.with(|s| {
            s.restarts += 1;
            let seq = s.event();
            for n in s.nodes.iter_mut().filter(|n| n.open()) {
                n.counted += 1;
                n.question = None;
                if n.counted >= n.max {
                    n.state = "held".into();
                    n.hold = Some("attempts_exhausted".into());
                    n.event_seq = Some(seq);
                } else {
                    n.attempt += 1;
                    n.state = "running".into();
                }
            }
            s.recompute();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: &str = "desk-1795942800000-c0ffee";

    fn decide(d: &MissionDouble, key: &str, revision: u64, fields: Value) -> Result<Value, String> {
        let mut decision = json!({ "operator": "inser", "idempotencyKey": key, "revision": revision });
        decision.as_object_mut().unwrap().extend(fields.as_object().unwrap().clone());
        d.with(|s| s.decide(&json!({ "taskId": T, "decision": decision })))
    }

    #[test]
    fn champs_stricts_et_revision_perimee() {
        let d = MissionDouble::new(T);
        assert_eq!(d.with(|s| s.decide(&json!({ "taskId": T, "decision": {}, "extra": 1 }))), Err("unknown field `extra`".into()));
        assert_eq!(decide(&d, "k0", 1, json!({ "action": "pause", "note": "x" })), Err("unknown field `note`".into()));
        assert_eq!(decide(&d, "k1", 1, json!({ "action": "nope" })), Err("action not permitted: nope".into()));
        assert!(decide(&d, "k2", 0, json!({ "action": "pause" })).unwrap_err().starts_with("stale decision"));
        assert!(decide(&d, "k3", 1, json!({ "action": "pause" })).is_ok());
        assert_eq!(d.with(|s| s.applied.clone()), ["pause"]);
    }

    #[test]
    fn cle_rejouee_sans_double_effet_meme_apres_redemarrage_et_perte() {
        let d = MissionDouble::new(T);
        d.report_failed("schema");
        let retry = json!({ "action": "retry", "node": "schema", "attempt": 1 });
        d.with(|s| s.lose_next = true);
        assert_eq!(decide(&d, "k1", 1, retry.clone()), Err(LOST.into()));
        d.restart();
        assert!(decide(&d, "k1", 1, retry.clone()).is_ok(), "même clé : même issue");
        assert_eq!(d.with(|s| s.applied.clone()), ["retry"]);
        // Le redémarrage a clos la tentative 2 (`crash`, comptée) : 2/2, retenu « tentatives épuisées ».
        assert_eq!(d.with(|s| (s.node("schema").hold.clone(), s.node("schema").counted)), (Some("attempts_exhausted".into()), 2));
        // Une autre clé ne relance plus rien.
        assert_eq!(decide(&d, "k2", 1, retry), Err("action not permitted: retry".into()));
        assert_eq!(d.with(|s| s.applied.clone()), ["retry"]);
    }

    #[test]
    fn question_consommee_une_seule_fois() {
        let d = MissionDouble::new(T);
        d.ask("schema", "q1");
        assert_eq!(d.answer("q1"), Ok(()));
        assert_eq!(d.answer("q1"), Err("question already answered: q1".into()));
        assert_eq!(d.with(|s| s.node("schema").state.clone()), "running");
    }

    #[test]
    fn arret_inverifiable_force_puis_prouve_et_fin() {
        let d = MissionDouble::new(T);
        d.unproven_stop("schema");
        assert!(decide(&d, "f", 1, json!({ "action": "force_stop", "node": "schema", "attempt": 1 })).is_ok());
        d.prove_stop("schema");
        assert_eq!(d.with(|s| s.node("schema").state.clone()), "delivered");
        d.complete_all();
        let snap = d.with(|s| s.snapshot());
        assert_eq!(snap["state"], "completed");
        assert!(snap["eventSeq"].is_i64() && snap["actions"] == json!([]));
    }
}
