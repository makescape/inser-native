//! La proposition de plan et sa décision dans le harness simulé, d'après le Kernel
//! (`planDecisionProtocol` 1). Seulement avec [`super::MockOptions::plan_decision`]
//! (`INSER_MOCK_PLAN_DECISION=1`) : sans elle, rien n'est annoncé ni journalisé.
//!
//! Un tour fini en Plan journalise `plan.proposed` (`planId` `plan-` + 64 chiffres
//! hexadécimaux, `text`, `engine`, `revision`) juste avant son `turn.finished`, dont le
//! `checkpoint` est la révision. `harness_plan_decide` refuse une clé de plus, un mélange des
//! deux décisions ou une version qui n'est plus la courante ; il répond `null` et démarre le tour
//! suivant (`approve` : en Auto ; `keep_planning` : en Plan, avec la note).

use inser_core::i18n::tr;
use serde_json::{Map, Value, json};

use super::state::*;
use super::util::sha256_hex;
use crate::harness::client::JournalEvent;
use crate::harness::contract::*;

/// Ce qui rend une proposition périmée, comme le Kernel le lit.
const STALE_AFTER: [&str; 6] = [
    "turn.started",
    "checkpoint.restore_started",
    "checkpoint.restored",
    "task.rebased",
    "task.engine_changed",
    "task.mode_changed",
];

fn map(v: Value) -> Map<String, Value> {
    v.as_object().cloned().unwrap_or_default()
}

impl State {
    /// `harness_journal` d'une tâche par types quand la lecture vise les plans : le journal
    /// général, dans une seule suite de `seq`.
    pub fn plan_journal(&self, task: &str, kinds: &[String], limit: i64) -> Option<Value> {
        if !self.plan_decision || !kinds.iter().any(|k| k == "plan.proposed") {
            return None;
        }
        let events: Vec<&JournalEvent> = self
            .facts
            .iter()
            .filter(|e| e.task_id == task && kinds.contains(&e.kind))
            .rev()
            .take(limit.clamp(1, 2000) as usize)
            .collect();
        Some(to_value(&events))
    }

    /// Fin d'un tour en Plan : sa proposition, juste avant `turn.finished` sur la même révision.
    pub fn propose_plan(&mut self, id: &str) {
        if !self.plan_decision {
            return;
        }
        let Some(rec) = self
            .tasks
            .get(id)
            .filter(|r| r.mode == PermissionMode::Plan && r.turn > 0)
        else {
            return;
        };
        let turn = rec.turn;
        let revision = rec
            .changes
            .checkpoint
            .clone()
            .unwrap_or_else(|| rec.repo.base.clone());
        let text = rec
            .transcript
            .iter()
            .rev()
            .filter(|e| e.turn == Some(turn) && e.role == Role::Assistant)
            .flat_map(|e| e.content.iter().rev())
            .find_map(|b| match b {
                Block::Plan { text } | Block::Text { text } => Some(text.clone()),
                _ => None,
            })
            .unwrap_or_else(|| tr("Proposed plan.", "Plan proposé.").to_string());
        let plan_id = format!(
            "plan-{}",
            sha256_hex(format!("{id}\u{0}{turn}\u{0}{revision}").as_bytes())
        );
        let payload = map(
            json!({ "planId": plan_id, "text": text, "engine": rec.view.engine, "revision": revision }),
        );
        self.fact(id, Some(turn), "plan.proposed", payload);
    }

    /// La dernière proposition de `id`, si elle attend encore une décision.
    fn current_plan(&self, id: &str) -> Option<String> {
        let rec = self.tasks.get(id)?;
        if rec.mode != PermissionMode::Plan
            || rec.run.is_some()
            || !matches!(rec.view.state, TaskState::Idle | TaskState::Closed)
        {
            return None;
        }
        let events: Vec<&JournalEvent> = self.facts.iter().filter(|e| e.task_id == id).collect();
        let at = events.iter().rposition(|e| e.kind == "plan.proposed")?;
        let proposal = &events[at];
        let revision = proposal.payload.get("revision").and_then(Value::as_str)?;
        let after = &events[at + 1..];
        if after.iter().any(|e| STALE_AFTER.contains(&e.kind.as_str())) {
            return None;
        }
        let finished = after.iter().any(|e| {
            e.kind == "turn.finished"
                && e.turn == proposal.turn
                && e.payload.get("checkpoint").and_then(Value::as_str) == Some(revision)
        });
        finished
            .then(|| {
                proposal
                    .payload
                    .get("planId")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .flatten()
    }

    /// `harness_plan_decide` : `null`, puis le tour suivant.
    pub fn plan_decide(&mut self, params: &Value) -> R<Value> {
        if !self.plan_decision {
            return Err("méthode inconnue : harness_plan_decide".into());
        }
        let call: ProposedPlanDecisionCall = parse(params)?;
        let decision = call
            .check()
            .map_err(|e| format!("paramètres invalides : {e}"))?;
        self.task(&call.task_id)?;
        if self.current_plan(&call.task_id).as_deref() != Some(call.plan_id.as_str()) {
            return Err("plan proposal is not current".into());
        }
        let text = self
            .facts
            .iter()
            .rev()
            .find(|e| e.task_id == call.task_id && e.kind == "plan.proposed")
            .and_then(|e| e.payload.get("text"))
            .and_then(Value::as_str)
            .ok_or("missing proposal")?;
        let (consigne, mode) = match decision {
            PlanDecision::Approve => (format!("{PLAN_APPROVAL}{text}"), "auto"),
            PlanDecision::KeepPlanning { note } => {
                let note = note
                    .as_ref()
                    .map(|n| n.as_str().trim())
                    .unwrap_or(EMPTY_FEEDBACK);
                (
                    format!("{PLAN_FEEDBACK}{note}{PREVIOUS_PLAN}{text}"),
                    "plan",
                )
            }
        };
        let view = &self.task(&call.task_id)?.view;
        let (closed, engine) = (view.state == TaskState::Closed, view.engine.clone());
        let mut turn = json!({ "taskId": call.task_id, "consigne": consigne, "permissionMode": mode, "attachments": [] });
        if closed {
            // La décision d'abord, marquée comme telle, puis la session rouverte pour elle.
            let admission = format!("{:032x}", self.facts.back().map_or(0, |e| e.seq) + 1);
            let decided = json!({ "admissionId": admission, "decision": { "plan": call.plan_id }, "permissionMode": mode });
            self.fact(&call.task_id, None, "turn.queued_by_user", map(decided));
            turn["engine"] = json!(engine);
            self.resume(&turn)?;
        } else {
            self.send(&turn)?;
        }
        Ok(Value::Null)
    }
}
