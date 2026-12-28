//! Port de `harness/mockMission.test.ts` : plan de trois tâches, un travailleur qui demande une
//! autorisation, un travailleur seul en échec, puis l'assemblage du plan automatique.

use serde_json::json;

use super::*;
use crate::harness::client::JournalEvent;
use crate::thread::mission::{MISSION_EVENTS, assembly_ready, read_mission};

const TASK: &str = "desk-1795942800000-c0ffee";

fn coordinator(workers: bool, auto: bool, consigne: &str) -> Fixture {
    let f = Fixture::new(MockOptions {
        instant: true,
        fixtures: false,
        live: false,
        seed: Some(3),
        flags_file: if auto { flags(&[("plan.auto-advance", true)]) } else { flags(&[]) },
        ..MockOptions::default()
    });
    f.subscribe();
    let mut call = json!({ "taskId": TASK, "consigne": consigne });
    if workers {
        call["workers"] = json!(true);
    }
    f.start_with(call).unwrap();
    f.settle();
    f
}

const CONSIGNE: &str = "Lance une mission avec des travailleurs pour l'export CSV";

fn journal(f: &Fixture, task: &str, kinds: Vec<&str>, limit: u32) -> Vec<JournalEvent> {
    serde_json::from_value(f.call("harness_journal", json!({ "limit": limit, "taskId": task, "kinds": kinds })).unwrap()).unwrap()
}

fn mission_journal(f: &Fixture) -> Vec<JournalEvent> {
    journal(f, TASK, MISSION_EVENTS.to_vec(), 2000)
}

fn propose(f: &Fixture, plan: &str) -> Result<PlanAssemblyProposalView, String> {
    b(f.client.plan_assembly_propose(TASK.into(), plan.into()))
}

/// Les appels d'outil du coordinateur, avec leur tour.
fn calls(f: &Fixture) -> Vec<(String, String, Option<i64>)> {
    b(f.client.transcript(TaskCall::new(TASK)))
        .unwrap()
        .iter()
        .flat_map(|e| e.content.iter().filter_map(|b| if let Block::ToolUse { id, name, .. } = b { Some((id.clone(), name.clone(), e.turn)) } else { None }).collect::<Vec<_>>())
        .collect()
}

// « sans le réglage Travailleurs, le coordinateur le dit et ne lance personne »
#[test]
fn sans_le_reglage_travailleurs() {
    let f = coordinator(false, true, CONSIGNE);
    assert_eq!(f.mock.snapshot().tasks.iter().map(|t| t.task_id.as_str()).collect::<Vec<_>>(), [TASK]);
    let said: Vec<String> = b(f.client.transcript(TaskCall::new(TASK))).unwrap().iter().flat_map(|e| texts(&e.content)).collect();
    assert!(said.iter().any(|t| t.contains("Workers enabled")));
}

// « le plan part, attend l'autorisation du travailleur d'export, puis s'assemble une fois dans le worktree »
#[test]
fn le_plan_part_attend_puis_s_assemble() {
    let f = coordinator(true, true, CONSIGNE);
    let calls = calls(&f);
    let plan = calls.iter().find(|c| c.1 == "plan_tasks").unwrap().clone();
    let solo = calls.iter().find(|c| c.1 == "spawn_task").unwrap().clone();
    // Les travailleurs : de vraies sessions, `<coordinateur>-w<n>`, annoncées chez le coordinateur.
    let ids: Vec<String> = f.mock.snapshot().tasks.iter().map(|t| t.task_id.clone()).collect();
    for n in 1..=4 {
        assert!(ids.contains(&format!("{TASK}-w{n}")));
    }
    let transcript = b(f.client.transcript(TaskCall::new(TASK))).unwrap();
    assert!(transcript.iter().any(|e| e.content.iter().any(|b| matches!(b, Block::Notice { kind, .. } if kind == "worker.spawned"))));
    let view = read_mission(&mission_journal(&f), TASK, plan.2, &plan.0);
    assert!(view.automatic);
    assert_eq!(
        view.nodes.iter().map(|n| (n.id.clone(), n.after.clone())).collect::<Vec<_>>(),
        vec![("schema".to_string(), vec![]), ("export".to_string(), vec!["schema".to_string()]), ("tests".to_string(), vec!["schema".to_string()])]
    );
    assert!(view.nodes[0].checkpoint.is_some());
    // Le travailleur d'export attend une décision (chemin protégé, même en Auto) : le plan n'est pas prêt.
    let card = f.cards().into_iter().find(|c| c.name == "fs.write").unwrap();
    assert_eq!(Some(card.task_id.clone()), view.nodes[1].task);
    assert!(!assembly_ready(&view));
    // Le travailleur seul n'a pas démarré.
    let lone = read_mission(&mission_journal(&f), TASK, solo.2, &solo.0);
    assert_eq!(lone.nodes.len(), 1);
    let lone_task = lone.nodes[0].task.clone().unwrap();
    assert_eq!(f.mock.snapshot().tasks.iter().find(|t| t.task_id == lone_task).unwrap().state, TaskState::Failed);
    // Le worker du nœud d'export a son `task.created` avec le lien au coordinateur.
    let created: Vec<JournalEvent> =
        serde_json::from_value(f.call("harness_journal", json!({ "limit": 1, "kind": "task.created", "taskId": card.task_id })).unwrap()).unwrap();
    let p = &created[0].payload;
    assert_eq!((p["instance"].clone(), p["inPlace"].clone(), p["worker"]["coordinator"].clone(), p["worker"]["node"].clone()), (json!("claude"), json!(false), json!(TASK), json!("export")));

    b(f.client.answer(AnswerCall { root_id: None, card_id: card.id, decision: AnswerDecision::Allow, scope: Scope::Once })).unwrap();
    f.settle();
    let view = read_mission(&mission_journal(&f), TASK, plan.2, &plan.0);
    assert!(view.nodes.iter().all(|n| n.state == "done" && n.checkpoint.is_some()));
    assert!(assembly_ready(&view));

    assert!(propose(&f, "p9").unwrap_err().contains("seul le dernier plan peut être assemblé"));
    let proposed = propose(&f, view.plan.as_deref().unwrap()).unwrap();
    assert!(!proposed.files.is_empty());
    assert!(!proposed.truncated);
    assert!(err(f.client.plan_assembly_materialize(TASK.into(), json!({ "autre": 1 }))).contains("proposition absente du journal"));
    let checkpoint = b(f.client.plan_assembly_materialize(TASK.into(), proposed.proposal.clone())).unwrap();
    assert_eq!(Some(checkpoint.commit.as_str()), proposed.proposal["candidate"].as_str());
    assert!(b(f.client.changes(TaskCall::new(TASK))).unwrap().files.len() >= proposed.files.len());
    assert!(err(f.client.plan_assembly_materialize(TASK.into(), proposed.proposal.clone())).contains("périmée"));
    assert_eq!(b(f.client.plan_assembly_reconcile(TASK.into())).unwrap(), AssemblyRecovery::NothingPending);
}

// « sans plan.auto-advance, le plan n'est pas automatique : l'assemblage est refusé »
#[test]
fn sans_auto_advance_l_assemblage_est_refuse() {
    let f = coordinator(true, false, "Lance une mission (mode Auto)");
    let plan = mission_journal(&f).into_iter().find(|e| e.kind == "plan.declared").unwrap();
    assert!(plan.payload.get("automatic").is_none());
    assert!(propose(&f, plan.payload["plan"].as_str().unwrap()).unwrap_err().contains("pas automatique"));
}

// « « réponse perdue » : le premier assemblage écrit, mais sa réponse se perd »
#[test]
fn reponse_perdue() {
    let f = coordinator(true, true, "Lance une mission, réponse perdue");
    let card = f.cards().into_iter().find(|c| c.name == "fs.write").unwrap();
    b(f.client.answer(AnswerCall { root_id: None, card_id: card.id, decision: AnswerDecision::Allow, scope: Scope::Once })).unwrap();
    f.settle();
    let proposed = propose(&f, "p1").unwrap();
    assert!(err(f.client.plan_assembly_materialize(TASK.into(), proposed.proposal)).contains("n'a pas répondu"));
    assert_eq!(journal(&f, TASK, vec!["plan.assembly_materialized"], 10).len(), 1);
}

// « supprimer le coordinateur arrête ses travailleurs sans les supprimer »
#[test]
fn supprimer_le_coordinateur_arrete_ses_travailleurs() {
    let f = coordinator(true, true, CONSIGNE);
    b(f.client.delete(TaskCall::new(TASK))).unwrap();
    let tasks = f.mock.snapshot().tasks;
    assert!(!tasks.iter().any(|t| t.task_id == TASK));
    assert_eq!(tasks.iter().filter(|t| t.task_id.starts_with(&format!("{TASK}-w"))).count(), 4);
    assert_eq!(tasks.iter().find(|t| t.task_id == format!("{TASK}-w2")).unwrap().state, TaskState::Closed);
}
