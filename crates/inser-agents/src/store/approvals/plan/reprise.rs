//! Rejoue l'ordre du journal D49. L'admission est visible alors que le store
//! voit encore l'ancienne session fermée. Le début du tour vient ensuite.

use super::*;
use gpui_kit::{AppContext, TestAppContext};
use serde_json::{Value, json};

const ID: &str = "desk-plan-en-veille";
const NOTE: &str = "Remplace le titre par Framboise V2.";
const PLAN: &str = "# Abricot V1\n\n1. Vérifier 2+2.\n2. Répondre PLAN_OK.";

fn event(seq: i64, turn: Option<i64>, kind: &str, payload: Value) -> JournalEvent {
    JournalEvent { seq, ts_ms: seq, task_id: ID.into(), turn, kind: kind.into(), payload: payload.as_object().unwrap().clone() }
}

#[gpui_kit::test]
fn une_note_envoyee_en_veille_ne_repart_pas_avec_le_plan_suivant(cx: &mut TestAppContext) {
    for restart in [false, true] {
        for edit in [None, Some("Un autre titre.")] {
            cx.update(|cx| {
                crate::persist::set_storage(cx, crate::persist::Storage::memory());
                let store = cx.new(|_| AgentsStore::empty());
                let id = format!("plan-{}", "a".repeat(64));
                let mut journal = vec![
                    event(1, None, "task.created", json!({"permissionMode":"plan"})),
                    event(29, Some(1), "plan.proposed", json!({"planId":id, "text": PLAN, "revision":"abc", "engine":"claude"})),
                    event(30, Some(1), "turn.finished", json!({"checkpoint":"abc"})),
                    event(32, None, "turn.queued_by_user", json!({"admissionId":"p", "decision":{"plan": id}, "permissionMode":"plan"})),
                ];
                store.update(cx, |s, cx| {
                    s.tasks.insert(ID.into(), TaskView {
                        task_id: ID.into(), state: TaskState::Closed, engine:"claude".into(), repo:"app".into(),
                        account:None, instance:String::new(), isolation:None, error:None,
                    });
                    s.set_plan_note(ID, NOTE.into(), cx);
                    s.plans.entry(ID.into()).or_default().attempt = Some(PlanAttempt {
                        plan_id: id.clone(), kind: PlanDecisionKind::KeepPlanning, phase: PlanPhase::Accepted, error: None,
                    });
                    s.save_plan(ID, cx).unwrap();
                    s.apply_plan_events(ID, &journal, cx);
                    assert_eq!(s.plan_note(ID), NOTE);
                    assert_eq!(s.plans[ID].reading.as_ref().unwrap().waiting, Some(PlanDecisionKind::KeepPlanning));
                    if let Some(text) = edit {
                        s.set_plan_note(ID, text.to_string(), cx);
                    }
                });
                let store = if restart { cx.new(|_| AgentsStore::empty()) } else { store };
                let message = format!("{PLAN_FEEDBACK}{NOTE}{PREVIOUS_PLAN}{PLAN}");
                journal.push(event(39, Some(2), "turn.started", json!({"admissionId":"p", "consigne":message})));
                journal.push(event(56, Some(2), "plan.proposed", json!({"planId":format!("plan-{}", "b".repeat(64)), "text":"# Framboise V2", "revision":"abc", "engine":"claude"})));
                journal.push(event(57, Some(2), "turn.finished", json!({"checkpoint":"abc"})));
                store.update(cx, |s, cx| {
                    s.apply_plan_events(ID, &journal, cx);
                    assert_eq!(s.plan_note(ID), edit.unwrap_or_default(), "relance = {restart}");
                    assert!(s.plans[ID].attempt.is_none());
                    assert!(s.plans[ID].current().is_some_and(|p| p.text == "# Framboise V2"));
                });
            });
        }
    }
}
