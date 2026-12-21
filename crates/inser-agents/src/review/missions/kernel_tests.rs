//! DEV-INS-8 contre le double à la forme du Kernel 0.6.1 (`harness::mock::mission::kernel`) :
//! la vue projetée sans curseur ni actions, la décision stricte et les refus du Kernel.

use std::collections::HashSet;

use gpui_kit::{Entity, TestAppContext};
use serde_json::{Value, json};

use super::operator::{DecisionScope, MISSION_DECIDE, MISSION_STATE, PermittedAction, decode_snapshot, stale_view_text};
use super::*;
use crate::harness::Placement;
use crate::harness::mock::mission::kernel::{KernelDouble, STALE, STOP_UNAVAILABLE, UNAVAILABLE};
use crate::review::test_env::*;
use crate::thread::mission::revision::{NodeChange, NodeField, node_changes, setting_changes};

fn missions(cx: &mut TestAppContext) -> Entity<Missions> {
    cx.update(Missions::global)
}

/// `plan_control` : l'inventaire annonce-t-il `harness_plan_control`.
fn announce(s: &Entity<AgentsStore>, cx: &mut TestAppContext, plan_control: bool) {
    act(s, cx, |s, _| {
        s.link = HarnessLink::Ready;
        s.plan_control_protocol = Some(1);
        let mut methods: HashSet<String> = ["harness_journal", MISSION_STATE, MISSION_DECIDE].into_iter().map(String::from).collect();
        if plan_control {
            methods.insert("harness_plan_control".into());
        }
        s.harness_methods = Some(methods);
    });
}

async fn setup(cx: &mut TestAppContext, plan_control: bool) -> (Entity<AgentsStore>, String, KernelDouble) {
    let s = fresh_with(cx, options());
    let id = session(&s, cx, "C:/Projets/inser", Placement::Worktree).await;
    let double = KernelDouble::new(&id);
    double.install(&mock(cx));
    announce(&s, cx, plan_control);
    (s, id, double)
}

async fn reread(cx: &mut TestAppContext, id: &str) {
    let t = missions(cx).update(cx, |m, cx| m.read_board(id, AlertRoute::Foreground, cx));
    wait(t, cx).await;
}

fn board(cx: &mut TestAppContext, id: &str) -> MissionBoard {
    missions(cx).read_with(cx, |m, _| m.board(id).cloned().unwrap_or_default())
}

fn shown(cx: &mut TestAppContext, id: &str) -> ShownView {
    ShownView::of(board(cx, id).snapshot.as_ref().expect("instantané"))
}

async fn decide(cx: &mut TestAppContext, id: &str, scope: DecisionScope, action: &str, view: &ShownView) {
    let t = missions(cx).update(cx, |m, cx| m.decide(id, scope, PermittedAction::named(action), view, cx));
    wait(t, cx).await;
}

fn decisions(cx: &mut TestAppContext) -> Vec<Value> {
    mock(cx).calls_to(MISSION_DECIDE)
}

fn mission_actions(cx: &mut TestAppContext, id: &str) -> Vec<String> {
    board(cx, id).snapshot.expect("instantané").actions.iter().map(|a| a.action.clone()).collect()
}

/// « AC-5.4 : la vue projetée du Kernel (sans curseur ni liste d'actions) est lisible ; ses
/// tâches (`done_when`, `max_attempts`) deviennent les nœuds, sa raison est gardée »
#[test]
fn kernel_vue_projetee_lisible() {
    let d = KernelDouble::new("desk-1");
    let rev = d.with(|s| s.propose(KernelDouble::tasks("Ajoute le champ."), 86400));
    let snap = decode_snapshot(d.with(|s| s.view.clone())).expect("lisible").expect("une mission");
    assert_eq!((snap.revision.clone(), snap.state.as_str(), snap.cursor), (json!(rev), "awaiting_approval", None));
    assert_eq!(snap.nodes.iter().map(|n| n.id.as_str()).collect::<Vec<_>>(), ["schema", "export", "tests"]);
    let schema = snap.nodes[0].def();
    assert_eq!((schema.done_when.as_deref(), schema.max_attempts), (Some("Le schéma compile."), Some(2)));
    assert_eq!(schema.touches.as_deref(), Some(&["src/schema.rs".to_string()][..]));
    // Première révision : elle est la proposition à approuver ; seule l'annulation vise la mission.
    let p = snap.proposal.as_ref().expect("proposée");
    assert_eq!((p.revision.clone(), p.event_seq), (json!(rev), Some(1)));
    assert_eq!(p.actions.iter().map(|a| a.action.as_str()).collect::<Vec<_>>(), ["approve", "reject"]);
    assert_eq!(snap.actions.iter().map(|a| a.action.as_str()).collect::<Vec<_>>(), ["cancel"]);
    assert_eq!(snap.target_revision(&DecisionScope::Proposal), Some(&json!(rev)));
    // Pas de nœud « avant » : chaque nœud est ajouté.
    let before: Vec<_> = snap.nodes_before().iter().map(|n| n.def()).collect();
    assert_eq!(node_changes(&before, &p.nodes).len(), 3);
    assert!(decode_snapshot(json!({ "plan": {}, "state": "running" })).is_err(), "révision exigée");
}

/// « AC-5.2, AC-5.3, AC-5.8 : approuver la première révision envoie les quatre clés du Kernel ;
/// sans exécuteur certifié elle est retenue, sa raison s'affiche ; la vue d'avant est refusée »
#[gpui_kit::test]
async fn kernel_approuver_puis_retenue_et_refus_tel_quel(cx: &mut TestAppContext) {
    let (_s, id, double) = setup(cx, true).await;
    reread(cx, &id).await;
    assert!(board(cx, &id).capability == BoardCapability::Ready && board(cx, &id).snapshot.is_none(), "null : pas de mission");
    let rev = double.with(|d| d.propose(KernelDouble::tasks("Ajoute le champ."), 86400));
    reread(cx, &id).await;
    assert!(board(cx, &id).live());
    let view = shown(cx, &id);
    decide(cx, &id, DecisionScope::Proposal, "approve", &view).await;
    let sent = decisions(cx);
    assert_eq!(sent.len(), 1);
    let key = sent[0]["decision"]["idempotencyKey"].as_str().unwrap().to_string();
    assert_eq!(sent[0], json!({ "taskId": id, "decision": { "operator": "inser", "idempotencyKey": key, "revision": rev, "action": "approve" } }));
    let b = board(cx, &id);
    assert_eq!(b.confirmed.as_deref(), Some("approve"));
    let snap = b.snapshot.unwrap();
    assert_eq!((snap.state.as_str(), snap.reason.as_deref()), ("held", Some(STOP_UNAVAILABLE)));
    assert!(snap.proposal.is_none());
    assert_eq!(mission_actions(cx, &id), ["cancel"]);
    // La vue d'avant (proposition) n'envoie rien.
    decide(cx, &id, DecisionScope::Proposal, "approve", &view).await;
    assert_eq!((decisions(cx).len(), board(cx, &id).notice.as_deref()), (1, Some(stale_view_text())));
    // Un autre opérateur a déjà annulé : le refus du Kernel est montré tel quel.
    let other = json!({ "taskId": id, "decision": { "operator": "banc", "idempotencyKey": "banc-1", "revision": rev, "action": "cancel" } });
    assert!(double.with(|d| d.decide(&other)).is_ok());
    let view = shown(cx, &id);
    decide(cx, &id, DecisionScope::Mission, "cancel", &view).await;
    let b = board(cx, &id);
    assert_eq!(b.refusal.as_deref(), Some(STALE));
    assert_eq!(b.snapshot.unwrap().state, "cancelled", "relu après le refus");
    assert!(mission_actions(cx, &id).is_empty());
}

/// « AC-5.3 : une révision proposée pendant l'exécution montre ses nœuds, ses différences (selon
/// `changes` du Kernel), l'échéance avant et après, et ce qu'elle invalide »
#[gpui_kit::test]
async fn kernel_revision_en_cours_differences_et_invalidation(cx: &mut TestAppContext) {
    let (_s, id, double) = setup(cx, true).await;
    double.with(|d| d.executor = true);
    let rev = double.with(|d| d.propose(KernelDouble::tasks("Ajoute le champ."), 86400));
    reread(cx, &id).await;
    let view = shown(cx, &id);
    decide(cx, &id, DecisionScope::Proposal, "approve", &view).await;
    assert_eq!(board(cx, &id).snapshot.unwrap().state, "running");
    let next = double.with(|d| d.propose(KernelDouble::tasks("Ajoute le champ, sans migration."), 172800));
    reread(cx, &id).await;
    let snap = board(cx, &id).snapshot.unwrap();
    assert_eq!(snap.revision, json!(rev));
    let p = snap.proposal.clone().expect("révision proposée");
    assert_eq!(p.revision, json!(next));
    assert_eq!(p.invalidates.as_deref(), Some(&["schema".to_string()][..]));
    let before: Vec<_> = snap.nodes_before().iter().map(|n| n.def()).collect();
    assert_eq!(node_changes(&before, &p.nodes), [NodeChange::Changed { id: "schema".into(), fields: vec![NodeField::Prompt] }]);
    let settings = setting_changes(&snap.settings, &p.settings);
    assert_eq!(settings.iter().map(|c| (c.name.as_str(), c.before.as_deref(), c.after.as_deref())).collect::<Vec<_>>(), [(
        "deadlineSecs",
        Some("86400"),
        Some("172800")
    )]);
    let view = shown(cx, &id);
    decide(cx, &id, DecisionScope::Proposal, "reject", &view).await;
    assert_eq!(decisions(cx).last().unwrap()["decision"]["revision"], json!(next));
    assert!(board(cx, &id).snapshot.unwrap().proposal.is_none());
}

/// « AC-5.5, AC-5.6 : sur le Kernel, pause, reprise et arrêt passent par la décision d'opérateur
/// (`harness_plan_control` ne pilote pas la mission du Kernel) ; une vue d'un autre état est
/// périmée même à révision égale »
#[gpui_kit::test]
async fn kernel_pause_reprise_arret_par_decision(cx: &mut TestAppContext) {
    let (_s, id, double) = setup(cx, true).await;
    double.with(|d| d.executor = true);
    let rev = double.with(|d| d.propose(KernelDouble::tasks("Ajoute le champ."), 86400));
    reread(cx, &id).await;
    let view = shown(cx, &id);
    decide(cx, &id, DecisionScope::Proposal, "approve", &view).await;
    assert_eq!(mission_actions(cx, &id), ["pause", "stop", "cancel"]);
    let running = shown(cx, &id);
    let snap = board(cx, &id).snapshot.unwrap();
    assert_eq!(mission_route(&snap, "pause", true), MissionRoute::Decision);
    decide(cx, &id, DecisionScope::Mission, "pause", &running).await;
    assert_eq!(board(cx, &id).snapshot.unwrap().state, "paused");
    assert_eq!(mission_actions(cx, &id), ["resume", "stop", "cancel"]);
    // Même révision, autre état : la vue « en cours » ne peut plus rien envoyer.
    decide(cx, &id, DecisionScope::Mission, "stop", &running).await;
    assert_eq!(decisions(cx).len(), 2);
    let paused = shown(cx, &id);
    decide(cx, &id, DecisionScope::Mission, "stop", &paused).await;
    assert_eq!(board(cx, &id).snapshot.unwrap().state, "stopped");
    let view = shown(cx, &id);
    decide(cx, &id, DecisionScope::Mission, "resume", &view).await;
    assert_eq!(board(cx, &id).snapshot.unwrap().state, "running");
    let sent: Vec<Value> = decisions(cx).iter().map(|d| d["decision"]["action"].clone()).collect();
    assert_eq!(sent, [json!("approve"), json!("pause"), json!("stop"), json!("resume")]);
    assert!(decisions(cx).iter().all(|d| d["decision"]["revision"] == json!(rev)));
    assert!(mock(cx).calls_to("harness_plan_control").is_empty());
}

/// « AC-5.2 : drapeau coupé côté Kernel : la lecture rend `null` (aucune mission), la décision
/// est refusée telle quelle ; l'onglet garde son comportement »
#[gpui_kit::test]
async fn kernel_drapeau_coupe_refus_de_decision(cx: &mut TestAppContext) {
    let (_s, id, double) = setup(cx, false).await;
    double.with(|d| d.enabled = false);
    reread(cx, &id).await;
    assert!(!board(cx, &id).live());
    let rev = double.with(|d| d.propose(KernelDouble::tasks("Ajoute le champ."), 86400));
    reread(cx, &id).await;
    let view = shown(cx, &id);
    decide(cx, &id, DecisionScope::Proposal, "approve", &view).await;
    assert_eq!(board(cx, &id).refusal.as_deref(), Some(UNAVAILABLE));
    assert_eq!(decisions(cx)[0]["decision"]["revision"], json!(rev));
    assert!(board(cx, &id).confirmed.is_none());
}
