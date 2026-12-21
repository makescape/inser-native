//! La proposition de plan et sa décision dans le harness simulé (option `plan_decision`).

use super::*;
use crate::harness::client::{JournalCall, JournalEvent};

const TASK: &str = "desk-1795942800000-abc123";

fn with_plans() -> Fixture {
    let f = Fixture::new(MockOptions {
        instant: true,
        fixtures: false,
        seed: Some(7),
        plan_decision: true,
        ..MockOptions::default()
    });
    f.subscribe();
    f
}

fn events(f: &Fixture) -> Vec<JournalEvent> {
    let kinds = [
        "plan.proposed",
        "turn.started",
        "turn.finished",
        "task.mode_changed",
    ]
    .map(String::from)
    .to_vec();
    let mut events = b(f.client.journal(JournalCall {
        limit: 500,
        kinds: Some(kinds),
        task_id: Some(TASK.into()),
        ..Default::default()
    }))
    .unwrap();
    events.sort_by_key(|e| e.seq);
    events
}

fn last_plan(f: &Fixture) -> String {
    let events = events(f);
    let plan = events
        .iter()
        .rev()
        .find_map(ProposedPlan::from_event)
        .expect("proposition lisible");
    // `turn.finished` du même tour, sur la révision exacte, après la proposition.
    assert!(events.iter().any(|e| e.seq > plan.seq
        && e.kind == "turn.finished"
        && e.turn == Some(plan.turn)
        && e.payload["checkpoint"].as_str() == Some(plan.revision.as_str())));
    plan.plan_id
}

fn decide(f: &Fixture, plan: &str, decision: &str, extra: Value) -> Result<Value, String> {
    let mut params = json!({"taskId": TASK, "planId": plan, "decision": decision});
    if let (Some(p), Some(e)) = (params.as_object_mut(), extra.as_object()) {
        p.extend(e.clone());
    }
    f.call("harness_plan_decide", params)
}

#[test]
fn sans_option_rien_n_est_annonce_ni_journalise() {
    let f = fresh(7);
    let status = f.call("harness_status", Value::Null).unwrap();
    assert!(status.get("planDecisionProtocol").is_none());
    assert!(
        f.call("harness_methods", Value::Null)
            .unwrap_err()
            .contains("harness_methods")
    );
    f.start("plan", TASK).unwrap();
    f.settle();
    let kinds = vec!["plan.proposed".to_string()];
    let read = b(f.client.journal(JournalCall {
        limit: 50,
        kinds: Some(kinds),
        task_id: Some(TASK.into()),
        ..Default::default()
    }))
    .unwrap();
    assert!(read.is_empty());
    let id = format!("plan-{}", "a".repeat(64));
    assert!(
        decide(&f, &id, "keep_planning", json!({}))
            .unwrap_err()
            .contains("harness_plan_decide")
    );
}

#[test]
fn une_version_perimee_ou_un_melange_est_refuse_sans_tour() {
    let f = with_plans();
    assert_eq!(
        f.call("harness_status", Value::Null).unwrap()["planDecisionProtocol"],
        1
    );
    let methods: Vec<String> =
        serde_json::from_value(f.call("harness_methods", Value::Null).unwrap()).unwrap();
    assert!(methods.iter().any(|m| m == "harness_plan_decide"));
    assert!(
        !methods
            .iter()
            .any(|m| m == "harness_plan_assembly" || m == "harness_budget_pool")
    );
    // En Auto : aucune proposition.
    f.start("auto", TASK).unwrap();
    f.settle();
    assert!(events(&f).iter().all(|e| e.kind != "plan.proposed"));
    f.call("harness_delete", json!({"taskId": TASK})).unwrap();

    f.start("plan", TASK).unwrap();
    f.settle();
    let a = last_plan(&f);
    let turns = |f: &Fixture| {
        events(f)
            .iter()
            .filter(|e| e.kind == "turn.started")
            .count()
    };
    let before = turns(&f);
    for (decision, extra) in [
        ("approve", json!({})),
        ("approve", json!({"mode": "auto", "note": "x"})),
        ("keep_planning", json!({"mode": "auto"})),
        ("keep_planning", json!({"note": "a\u{0}b"})),
        ("keep_planning", json!({"expectedTurn": 1})),
    ] {
        assert!(
            decide(&f, &a, decision, extra.clone()).is_err(),
            "{decision} {extra}"
        );
    }
    assert_eq!(turns(&f), before);
    // Une révision : `null`, puis un tour en Plan qui propose B.
    assert_eq!(
        decide(
            &f,
            &a,
            "keep_planning",
            json!({"note": "préserve la migration"})
        ),
        Ok(Value::Null)
    );
    f.settle();
    let b_plan = last_plan(&f);
    assert_ne!(a, b_plan);
    assert_eq!(turns(&f), before + 1);
    assert!(!events(&f).iter().any(|e| e.kind == "task.mode_changed"));
    // A est périmée : refusée, aucun tour ni changement de mode.
    assert!(
        decide(&f, &a, "approve", json!({"mode": "auto"}))
            .unwrap_err()
            .contains("not current")
    );
    assert_eq!(turns(&f), before + 1);
    // B approuvée : un seul tour, en Auto ; une seconde approbation est refusée.
    assert_eq!(
        decide(&f, &b_plan, "approve", json!({"mode": "auto"})),
        Ok(Value::Null)
    );
    assert!(decide(&f, &b_plan, "approve", json!({"mode": "auto"})).is_err());
    f.settle();
    assert_eq!(turns(&f), before + 2);
    let modes: Vec<_> = events(&f)
        .into_iter()
        .filter(|e| e.kind == "task.mode_changed")
        .map(|e| e.payload["to"].clone())
        .collect();
    assert_eq!(modes, vec![json!("auto")]);
}

#[test]
fn guidage_et_plans_partagent_le_meme_inventaire_sans_doublon() {
    for excluded in [false, true] {
        let f = Fixture::new(MockOptions {
            steering: Some(super::super::MockSteering::default()),
            plan_decision: true,
            unknown_methods: if excluded {
                vec!["harness_plan_decide".into()]
            } else {
                vec![]
            },
            ..MockOptions::instant()
        });
        let methods: Vec<String> =
            serde_json::from_value(f.call("harness_methods", Value::Null).unwrap()).unwrap();
        assert_eq!(
            methods
                .iter()
                .filter(|m| *m == "harness_plan_decide")
                .count(),
            usize::from(!excluded)
        );
        assert_eq!(methods.iter().filter(|m| *m == "harness_steer").count(), 1);
        assert!(methods.iter().all(|m| !matches!(
            m.as_str(),
            "harness_plan_assembly" | "harness_budget_set" | "harness_budget_pool"
        )));
    }
}
