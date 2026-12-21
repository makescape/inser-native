//! Raccord 5 de DEV-INS-8 : la démonstration native (`INSER_MOCK_MISSION`). Le double choisi
//! se rattache paresseusement à la première tâche qui lit sa mission ; une autre tâche n'a pas de
//! mission. Sans la variable, rien ne change. Chaque essai part d'un harness simulé neuf, joint
//! par la vraie connexion du store : l'inventaire lu est celui que le double annonce.

use gpui_kit::{Entity, TestAppContext};
use serde_json::{Value, json};

use crate::harness::Placement;
use crate::harness::mock::{MockHarness, MockMission, MockOptions, parse_mission};
use crate::review::missions::operator::{MISSION_DECIDE, MISSION_STATE, mission_methods_announced};
use crate::review::missions::{AlertRoute, BoardCapability, MissionBoard, Missions};
use crate::review::test_env::*;
use crate::store::AgentsStore;

fn with(mission: Option<MockMission>) -> MockOptions {
    MockOptions { mission, ..options() }
}

async fn read_board(cx: &mut TestAppContext, id: &str) {
    let t = cx.update(Missions::global).update(cx, |m, cx| m.read_board(id, AlertRoute::Foreground, cx));
    wait(t, cx).await;
}

fn board(cx: &mut TestAppContext, id: &str) -> MissionBoard {
    cx.update(Missions::global).read_with(cx, |m, _| m.board(id).cloned().unwrap_or_default())
}

/// Deux sessions sur le harness simulé : la première lira sa mission, l'autre non.
async fn two_sessions(cx: &mut TestAppContext, mission: Option<MockMission>) -> (Entity<AgentsStore>, String, String) {
    let s = fresh_with(cx, with(mission));
    let first = session(&s, cx, "C:/Projets/inser", Placement::Worktree).await;
    let other = session(&s, cx, "C:/Projets/inser", Placement::Worktree).await;
    assert_ne!(first, other);
    (s, first, other)
}

fn decide_for(mock: &MockHarness, task: &str, revision: Value) -> Result<Value, String> {
    let params = json!({ "taskId": task, "decision": { "operator": "inser", "idempotencyKey": "demo-1", "revision": revision, "action": "approve" } });
    MockHarness::block_on(crate::harness::client::HarnessTransport::call(mock, MISSION_DECIDE, params))
}

#[test]
fn variable_inser_mock_mission_lue() {
    assert_eq!(parse_mission(Some("operator")), Some(MockMission::Operator));
    assert_eq!(parse_mission(Some(" kernel ")), Some(MockMission::Kernel));
    for raw in [None, Some(""), Some("1"), Some("Kernel"), Some("autre")] {
        assert_eq!(parse_mission(raw), None, "{raw:?}");
    }
    assert_eq!(MockOptions::default().mission, None, "sans la variable : aucun double");
}

/// « rattachement paresseux, forme Kernel : première tâche seulement, une autre n'est pas touchée »
#[gpui_kit::test]
async fn kernel_rattache_a_la_premiere_tache_seulement(cx: &mut TestAppContext) {
    let (s, first, other) = two_sessions(cx, Some(MockMission::Kernel)).await;
    assert!(read(&s, cx, mission_methods_announced), "l'inventaire lu à la connexion annonce les deux méthodes");
    assert!(mock(cx).calls_to(MISSION_STATE).is_empty(), "aucune lecture avant la première demande");

    read_board(cx, &first).await;
    let b = board(cx, &first);
    assert!(b.live(), "{b:?}");
    let snap = b.snapshot.expect("instantané");
    assert_eq!(snap.state, "awaiting_approval");
    assert!(snap.derived && snap.cursor.is_none(), "vue projetée du Kernel");
    let proposal = snap.proposal.clone().expect("proposition de démonstration");
    assert_eq!(proposal.nodes.iter().map(|n| n.id.as_str()).collect::<Vec<_>>(), ["schema", "export", "tests"]);

    read_board(cx, &other).await;
    let o = board(cx, &other);
    assert_eq!(o.capability, BoardCapability::Ready);
    assert!(o.snapshot.is_none(), "une autre tâche n'a pas de mission");

    // Le rattachement tient : la première tâche relit la même mission.
    read_board(cx, &first).await;
    assert_eq!(board(cx, &first).snapshot.and_then(|s| s.proposal).map(|p| p.revision), Some(proposal.revision.clone()));
    let reads: Vec<Value> = mock(cx).calls_to(MISSION_STATE);
    assert_eq!(reads, [json!({ "taskId": first }), json!({ "taskId": other }), json!({ "taskId": first })]);

    // Une décision pour l'autre tâche est refusée par le double, sans effet.
    assert_eq!(decide_for(&mock(cx), &other, proposal.revision.clone()), Err(super::UNAVAILABLE.into()));
    read_board(cx, &first).await;
    assert_eq!(board(cx, &first).snapshot.map(|s| s.state), Some("awaiting_approval".into()));
}

/// « rattachement paresseux, forme listée : première tâche seulement, une autre n'est pas touchée »
#[gpui_kit::test]
async fn operateur_rattache_a_la_premiere_tache_seulement(cx: &mut TestAppContext) {
    let (s, first, other) = two_sessions(cx, Some(MockMission::Operator)).await;
    assert!(read(&s, cx, mission_methods_announced));

    read_board(cx, &other).await;
    read_board(cx, &first).await;
    // La première tâche qui lit est `other` : c'est elle qui porte la mission.
    let b = board(cx, &other);
    let snap = b.snapshot.expect("instantané de la première tâche lue");
    assert_eq!((snap.state.as_str(), snap.revision.clone()), ("running", json!(1)));
    assert!(snap.cursor.is_some() && !snap.derived);
    assert_eq!(snap.proposal.as_ref().map(|p| p.revision.clone()), Some(json!(2)), "consigne révisée proposée");
    let f = board(cx, &first);
    assert_eq!(f.capability, BoardCapability::Ready);
    assert!(f.snapshot.is_none());
    let session = snap.nodes.iter().find(|n| n.id == "schema").and_then(|n| n.session.clone());
    assert_eq!(session, Some(format!("{other}-w-schema-1")), "les sessions des travailleurs suivent la tâche rattachée");
    assert!(decide_for(&mock(cx), &first, json!(2)).unwrap_err().contains("unknown mission"));
}

/// « sans `INSER_MOCK_MISSION` : inventaire, lecture et onglet inchangés »
#[gpui_kit::test]
async fn sans_variable_comportement_inchange(cx: &mut TestAppContext) {
    let (s, first, _) = two_sessions(cx, None).await;
    assert!(!read(&s, cx, mission_methods_announced));
    read_board(cx, &first).await;
    assert_eq!(board(cx, &first).capability, BoardCapability::Absent);
    let m = mock(cx);
    assert!(m.calls_to(MISSION_STATE).is_empty());
    assert!(MockHarness::block_on(crate::harness::client::HarnessTransport::call(&m, "harness_methods", Value::Null)).is_err());
    assert!(MockHarness::block_on(crate::harness::client::HarnessTransport::call(&m, MISSION_STATE, json!({ "taskId": first }))).is_err());
}
