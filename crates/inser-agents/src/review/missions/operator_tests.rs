//! DEV-INS-8 : la mission pilotée contre le double sans coût (`harness::mock::mission::operator`).
//! Chaque essai part d'une session simulée, d'un inventaire explicite et d'un double neuf.

use std::collections::HashSet;
use std::sync::Arc;

use gpui_kit::{Entity, TestAppContext};
use serde_json::{Value, json};

use super::operator::{DecisionScope, MISSION_DECIDE, MISSION_STATE, PermittedAction, stale_view_text, unavailable_text, untargeted_text};
use super::*;
use crate::harness::Placement;
use crate::harness::mock::mission::operator::{MISSIONS_OFF, MissionDouble};
use crate::review::test_env::*;
use crate::thread::mission::revision::{NodeChange, NodeField, node_changes};
use crate::toasts::ToastsStore;

fn missions(cx: &mut TestAppContext) -> Entity<Missions> {
    cx.update(Missions::global)
}

/// L'inventaire du lien : avec ou sans les deux méthodes de mission.
fn announce(s: &Entity<AgentsStore>, cx: &mut TestAppContext, mission: bool) {
    act(s, cx, |s, _| {
        s.link = HarnessLink::Ready;
        s.plan_control_protocol = Some(1);
        let mut methods: HashSet<String> = ["harness_journal", "harness_plan_control", "harness_plan_state"].into_iter().map(String::from).collect();
        if mission {
            methods.extend([MISSION_STATE.to_string(), MISSION_DECIDE.to_string()]);
        }
        s.harness_methods = Some(methods);
    });
}

async fn setup(cx: &mut TestAppContext) -> (Entity<AgentsStore>, String, MissionDouble) {
    let s = fresh_with(cx, options());
    let id = session(&s, cx, "C:/Projets/inser", Placement::Worktree).await;
    let double = MissionDouble::new(&id);
    double.install(&mock(cx));
    announce(&s, cx, true);
    (s, id, double)
}

async fn read_board(cx: &mut TestAppContext, id: &str, route: AlertRoute) {
    let t = missions(cx).update(cx, |m, cx| m.read_board(id, route, cx));
    wait(t, cx).await;
}

fn board(cx: &mut TestAppContext, id: &str) -> MissionBoard {
    missions(cx).read_with(cx, |m, _| m.board(id).cloned().unwrap_or_default())
}

fn shown(cx: &mut TestAppContext, id: &str) -> ShownView {
    ShownView::of(board(cx, id).snapshot.as_ref().expect("instantané"))
}

async fn decide(cx: &mut TestAppContext, id: &str, scope: DecisionScope, action: PermittedAction, view: &ShownView) {
    let t = missions(cx).update(cx, |m, cx| m.decide(id, scope, action, view, cx));
    wait(t, cx).await;
}

/// L'action du nœud `node` telle que l'instantané la permet.
fn node_action(cx: &mut TestAppContext, id: &str, node: &str, action: &str) -> PermittedAction {
    let b = board(cx, id);
    let snap = b.snapshot.expect("instantané");
    snap.nodes.iter().find(|n| n.id == node).and_then(|n| n.actions.iter().find(|a| a.action == action).cloned()).expect("action permise")
}

fn decisions(cx: &mut TestAppContext) -> Vec<Value> {
    mock(cx).calls_to(MISSION_DECIDE)
}

fn toasts(cx: &mut TestAppContext) -> Vec<String> {
    cx.update(|cx| ToastsStore::global(cx).read(cx).items().iter().map(|t| t.text.clone()).collect())
}

fn node_state(cx: &mut TestAppContext, id: &str, node: &str) -> (String, Option<u64>) {
    let snap = board(cx, id).snapshot.expect("instantané");
    let n = snap.nodes.iter().find(|n| n.id == node).expect("nœud");
    (n.state.clone(), n.attempt)
}

// ---------- AC-5.2 : capacité absente ou coupée ----------

/// « AC-5.2, AC-5.10 capacité absente : sans annonce (RPC 2, RPC 4, inventaire partiel), aucun
/// appel ; annoncée mais drapeau coupé, une seule lecture refusée par lien, comportement historique »
#[gpui_kit::test]
async fn ac_5_2_capacite_absente_ou_coupee_comportement_historique(cx: &mut TestAppContext) {
    let (s, id, double) = setup(cx).await;
    for rpc in [Some(2), Some(4)] {
        act(&s, cx, |s, _| s.rpc_protocol = rpc);
        for methods in [None, Some(HashSet::from(["harness_journal".to_string(), MISSION_STATE.to_string()]))] {
            act(&s, cx, |s, _| s.harness_methods = methods.clone());
            read_board(cx, &id, AlertRoute::Foreground).await;
            assert_eq!(board(cx, &id).capability, BoardCapability::Absent);
            let view = ShownView { revision: json!(1), cursor: Some(10), state: "running".into(), proposal: None };
            decide(cx, &id, DecisionScope::Mission, PermittedAction::named("cancel"), &view).await;
            assert_eq!(board(cx, &id).notice.as_deref(), Some(unavailable_text()));
        }
    }
    assert!(mock(cx).calls_to(MISSION_STATE).is_empty() && decisions(cx).is_empty());

    // Annoncée, mais le drapeau `missions` est coupé : la lecture est refusée, l'onglet reste historique.
    double.with(|d| d.refuse_reads = Some(MISSIONS_OFF.into()));
    announce(&s, cx, true);
    act(&s, cx, |s, _| s.epoch += 1);
    read_board(cx, &id, AlertRoute::Foreground).await;
    read_board(cx, &id, AlertRoute::Foreground).await;
    let b = board(cx, &id);
    assert_eq!(b.capability, BoardCapability::Refused(MISSIONS_OFF.into()));
    assert!(!b.live() && b.snapshot.is_none());
    assert_eq!(mock(cx).calls_to(MISSION_STATE), [json!({ "taskId": id })], "une seule lecture par lien");
    // Le drapeau rallumé ne compte qu'après un redémarrage du harness, donc une autre époque.
    double.with(|d| d.refuse_reads = None);
    act(&s, cx, |s, _| s.epoch += 1);
    read_board(cx, &id, AlertRoute::Foreground).await;
    assert!(board(cx, &id).live());
    // Bash n'offre pas les missions, même avec l'inventaire.
    act(&s, cx, |s, _| s.bash = true);
    read_board(cx, &id, AlertRoute::Foreground).await;
    assert_eq!(board(cx, &id).capability, BoardCapability::Absent);
    assert_eq!(mock(cx).calls_to(MISSION_STATE).len(), 2);
}

// ---------- AC-5.4 : instantané versionné ----------

/// « AC-5.4 : curseur, révision, état de la mission ; par nœud état, tentative, comptées sur le
/// maximum, retenue, session et actions permises »
#[gpui_kit::test]
async fn ac_5_4_instantane_versionne(cx: &mut TestAppContext) {
    let (_s, id, double) = setup(cx).await;
    double.report_failed("schema");
    read_board(cx, &id, AlertRoute::Foreground).await;
    let b = board(cx, &id);
    assert!(b.live() && b.actions_enabled(read(&_s, cx, |s| s.epoch)));
    let snap = b.snapshot.unwrap();
    // Les dépendants attendent : la mission reste « en cours » (spec-socle, état de la mission).
    assert_eq!((snap.cursor, snap.revision.clone(), snap.state.as_str()), (Some(11), json!(1), "running"));
    let n = &snap.nodes[0];
    assert_eq!((n.state.as_str(), n.attempt, n.attempts_counted, n.max_attempts), ("held", Some(1), Some(1), Some(2)));
    assert_eq!(n.hold_reason.as_deref(), Some("failed_declared"));
    assert_eq!(n.session.as_deref(), Some(format!("{id}-w-schema-1").as_str()));
    assert_eq!(n.actions.iter().map(|a| a.action.as_str()).collect::<Vec<_>>(), ["retry", "cancel_node"]);
    assert_eq!(snap.actions.iter().map(|a| a.action.as_str()).collect::<Vec<_>>(), ["pause", "stop", "cancel"]);
}

// ---------- AC-5.3 : révision proposée ; AC-5.10 échec déclaré puis consigne révisée ----------

/// « AC-5.3, AC-5.10 : échec déclaré, consigne révisée proposée avec ses différences et ce qu'elle
/// invalide, approuvée par l'appel d'opérateur sur la révision proposée »
#[gpui_kit::test]
async fn ac_5_3_echec_declare_puis_consigne_revisee_approuvee(cx: &mut TestAppContext) {
    let (_s, id, double) = setup(cx).await;
    double.report_failed("schema");
    double.propose_prompt("schema", "Ajoute le champ d'export, sans migration.");
    read_board(cx, &id, AlertRoute::Foreground).await;
    let snap = board(cx, &id).snapshot.unwrap();
    let proposal = snap.proposal.clone().expect("révision proposée");
    assert_eq!(proposal.invalidates.as_deref(), Some(&["schema".to_string(), "export".into(), "tests".into()][..]));
    let before: Vec<_> = snap.nodes.iter().map(|n| n.def()).collect();
    assert_eq!(node_changes(&before, &proposal.nodes), [NodeChange::Changed { id: "schema".into(), fields: vec![NodeField::Prompt] }]);
    assert_eq!(crate::thread::mission::revision::setting_changes(&snap.settings, &proposal.settings).len(), 1, "échéance");
    let view = shown(cx, &id);
    decide(cx, &id, DecisionScope::Proposal, PermittedAction::named("approve"), &view).await;
    let sent = decisions(cx);
    assert_eq!(sent.len(), 1);
    let key = sent[0]["decision"]["idempotencyKey"].as_str().unwrap().to_string();
    assert_eq!(sent[0], json!({ "taskId": id, "decision": { "operator": "inser", "idempotencyKey": key, "revision": 2, "action": "approve" } }));
    let b = board(cx, &id);
    assert_eq!(b.confirmed.as_deref(), Some("approve"));
    let snap = b.snapshot.unwrap();
    assert_eq!((snap.revision.clone(), snap.proposal.is_none()), (json!(2), true));
    assert_eq!(node_state(cx, &id, "schema"), ("running".into(), Some(2)));
    assert!(toasts(cx).iter().any(|t| t == "Decision recorded by the harness: Approve"));
}

// ---------- AC-5.5 : réponse perdue, reconnexion, redémarrage ----------

/// « AC-5.5, AC-5.10 réponse perdue : l'action reste inactive jusqu'à la relecture ; refaite,
/// elle reprend la même clé et le harness ne l'applique qu'une fois »
#[gpui_kit::test]
async fn ac_5_5_reponse_perdue_relue_puis_meme_cle(cx: &mut TestAppContext) {
    let (s, id, double) = setup(cx).await;
    double.report_failed("schema");
    read_board(cx, &id, AlertRoute::Foreground).await;
    let retry = node_action(cx, &id, "schema", "retry");
    // Perdue avant d'arriver, et la relecture qui suit échoue aussi.
    double.with(|d| {
        d.drop_next = true;
        d.fail_reads = 1;
    });
    let view = shown(cx, &id);
    decide(cx, &id, DecisionScope::Node("schema".into()), retry.clone(), &view).await;
    let b = board(cx, &id);
    assert!(b.uncertain.is_some() && b.read_error.is_some(), "{b:?}");
    assert!(!b.actions_enabled(read(&s, cx, |s| s.epoch)));
    assert!(!toasts(cx).iter().any(|t| t.starts_with("Decision recorded")), "rien n'est dit réussi");
    // Un nouveau clic sur la vue d'avant n'envoie rien : il relit.
    decide(cx, &id, DecisionScope::Node("schema".into()), retry.clone(), &view).await;
    assert_eq!(decisions(cx).len(), 1);
    let b = board(cx, &id);
    assert!(b.uncertain.is_none() && b.read_error.is_none() && b.actions_enabled(read(&s, cx, |s| s.epoch)));
    // Relue : rien n'a été appliqué, la même décision repart avec la même clé.
    let view = shown(cx, &id);
    decide(cx, &id, DecisionScope::Node("schema".into()), retry, &view).await;
    let sent = decisions(cx);
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0]["decision"]["idempotencyKey"], sent[1]["decision"]["idempotencyKey"]);
    assert_eq!(double.with(|d| d.applied.clone()), ["retry"]);
    assert_eq!(node_state(cx, &id, "schema"), ("running".into(), Some(2)));
}

/// « AC-5.5 : réponse perdue après l'effet ; la relecture montre l'effet, l'action disparaît »
#[gpui_kit::test]
async fn ac_5_5_reponse_perdue_apres_effet_pas_de_rejeu(cx: &mut TestAppContext) {
    let (_s, id, double) = setup(cx).await;
    double.report_failed("schema");
    read_board(cx, &id, AlertRoute::Foreground).await;
    let retry = node_action(cx, &id, "schema", "retry");
    double.with(|d| d.lose_next = true);
    let view = shown(cx, &id);
    decide(cx, &id, DecisionScope::Node("schema".into()), retry.clone(), &view).await;
    let b = board(cx, &id);
    assert!(b.uncertain.is_none() && b.confirmed.is_none(), "relue aussitôt : {b:?}");
    assert!(b.notice.is_some());
    assert_eq!(node_state(cx, &id, "schema"), ("running".into(), Some(2)));
    // La vue d'avant ne peut plus rien envoyer.
    decide(cx, &id, DecisionScope::Node("schema".into()), retry, &view).await;
    assert_eq!(decisions(cx).len(), 1);
    assert_eq!(board(cx, &id).notice.as_deref(), Some(stale_view_text()));
    assert_eq!(double.with(|d| d.applied.clone()), ["retry"]);
    assert!(!toasts(cx).iter().any(|t| t.starts_with("Decision recorded")));
}

/// « AC-5.5, AC-5.10 : reconnexion puis redémarrage en cours de mission ; rien ne part avant la relecture »
#[gpui_kit::test]
async fn ac_5_5_reconnexion_et_redemarrage_relus_avant_d_agir(cx: &mut TestAppContext) {
    let (s, id, double) = setup(cx).await;
    read_board(cx, &id, AlertRoute::Foreground).await;
    let before = shown(cx, &id);
    // Le daemon redémarre : la tentative ouverte de `schema` est close et remplacée.
    double.restart();
    act(&s, cx, |s, _| s.epoch += 1);
    assert!(!board(cx, &id).actions_enabled(read(&s, cx, |s| s.epoch)));
    decide(cx, &id, DecisionScope::Mission, PermittedAction::named("cancel"), &before).await;
    assert!(decisions(cx).is_empty(), "aucune décision avant relecture");
    assert_eq!(board(cx, &id).notice.as_deref(), Some(stale_view_text()));
    // La relecture a eu lieu ; l'ancienne vue reste périmée (curseur avancé).
    assert_eq!(node_state(cx, &id, "schema"), ("running".into(), Some(2)));
    decide(cx, &id, DecisionScope::Mission, PermittedAction::named("cancel"), &before).await;
    assert!(decisions(cx).is_empty());
    let now = shown(cx, &id);
    decide(cx, &id, DecisionScope::Mission, PermittedAction::named("cancel"), &now).await;
    assert_eq!(decisions(cx).len(), 1);
    assert_eq!(board(cx, &id).snapshot.unwrap().state, "cancelled");
}

// ---------- AC-5.8 : refus tel quel ; action périmée ; deux fenêtres ----------

/// « AC-5.8, AC-5.10 action périmée : un autre opérateur a déjà relancé ; le refus du harness est
/// gardé tel quel, rien n'est annoncé réussi, l'instantané est relu »
#[gpui_kit::test]
async fn ac_5_8_refus_tel_quel_sur_action_perimee(cx: &mut TestAppContext) {
    let (_s, id, double) = setup(cx).await;
    double.report_failed("schema");
    read_board(cx, &id, AlertRoute::Foreground).await;
    let retry = node_action(cx, &id, "schema", "retry");
    // Un pilote scripté relance le nœud ; la vue d'inser n'est pas encore relue.
    let other = json!({ "taskId": id, "decision": { "operator": "banc", "idempotencyKey": "banc-1", "revision": 1, "action": "retry", "node": "schema", "attempt": 1 } });
    assert!(double.with(|d| d.decide(&other)).is_ok());
    double.report_failed("schema");
    let view = shown(cx, &id);
    decide(cx, &id, DecisionScope::Node("schema".into()), retry, &view).await;
    let b = board(cx, &id);
    let refusal = b.refusal.clone().expect("refus");
    assert_eq!(refusal, "stale decision: retry does not target the current revision or attempt");
    assert!(super::operator::refusal_text(&refusal).ends_with(&refusal));
    assert!(b.confirmed.is_none() && !toasts(cx).iter().any(|t| t.starts_with("Decision recorded")));
    assert_eq!(node_state(cx, &id, "schema"), ("held".into(), Some(2)), "relu après le refus");
    assert_eq!(double.with(|d| d.applied.clone()), ["retry"]);
}

/// « Deux fenêtres décident en même temps : une seule décision part »
#[gpui_kit::test]
async fn deux_fenetres_une_seule_decision(cx: &mut TestAppContext) {
    let (_s, id, double) = setup(cx).await;
    double.unproven_stop("schema");
    read_board(cx, &id, AlertRoute::Foreground).await;
    let force = node_action(cx, &id, "schema", "force_stop");
    let abandon = node_action(cx, &id, "schema", "abandon");
    let view = shown(cx, &id);
    let m = missions(cx);
    m.update(cx, |m, cx| {
        m.decide(&id, DecisionScope::Node("schema".into()), force.clone(), &view, cx).detach();
        m.decide(&id, DecisionScope::Node("schema".into()), abandon.clone(), &view, cx).detach();
        // Une lecture lancée pendant la décision ne réactive pas l'action.
        m.read_board(&id, AlertRoute::Foreground, cx).detach();
    });
    settle(cx);
    assert_eq!(decisions(cx).len(), 1);
    assert_eq!(double.with(|d| d.applied.clone()), ["force_stop"]);
}

// ---------- AC-5.6 : pause, reprise, arrêt, annulation ----------

/// « AC-5.6 : pause et reprise par `harness_plan_control` ; arrêt par la décision permise, qui
/// interrompt aussi le tour du coordinateur »
#[gpui_kit::test]
async fn ac_5_6_pause_reprise_arret(cx: &mut TestAppContext) {
    let (_s, id, double) = setup(cx).await;
    read_board(cx, &id, AlertRoute::Foreground).await;
    let view = shown(cx, &id);
    let t = missions(cx).update(cx, |m, cx| m.control_mission(&id, PlanAction::Pause, &view, cx));
    wait(t, cx).await;
    assert_eq!(mock(cx).calls_to("harness_plan_control"), [json!({ "taskId": id, "action": "pause" })]);
    let b = board(cx, &id);
    assert_eq!((b.confirmed.as_deref(), b.snapshot.as_ref().unwrap().state.as_str()), (Some("pause"), "paused"));
    // Une pause demandée depuis une vue d'avant n'envoie rien.
    let t = missions(cx).update(cx, |m, cx| m.control_mission(&id, PlanAction::Resume, &view, cx));
    wait(t, cx).await;
    assert_eq!(mock(cx).calls_to("harness_plan_control").len(), 1);
    let view = shown(cx, &id);
    let t = missions(cx).update(cx, |m, cx| m.control_mission(&id, PlanAction::Resume, &view, cx));
    wait(t, cx).await;
    assert_eq!(board(cx, &id).snapshot.unwrap().state, "running");
    let view = shown(cx, &id);
    decide(cx, &id, DecisionScope::Mission, PermittedAction::named("stop"), &view).await;
    assert!(double.with(|d| d.coordinator_interrupted));
    assert_eq!(board(cx, &id).snapshot.unwrap().state, "paused");
}

/// « AC-5.6 : l'arrêt réutilise `harness_plan_control` (`stop`) et interrompt le tour du
/// coordinateur ; sans la commande annoncée, il passe par la décision permise ; une vue
/// d'avant n'envoie rien »
#[gpui_kit::test]
async fn ac_5_6_arret_par_plan_control_puis_repli_sur_decision(cx: &mut TestAppContext) {
    let (s, id, double) = setup(cx).await;
    read_board(cx, &id, AlertRoute::Foreground).await;
    let snap = board(cx, &id).snapshot.unwrap();
    assert_eq!(mission_route(&snap, "stop", true), MissionRoute::PlanControl(PlanAction::Stop));
    assert_eq!(mission_route(&snap, "stop", false), MissionRoute::Decision);
    assert_eq!(mission_route(&snap, "cancel", true), MissionRoute::Decision);
    let view = shown(cx, &id);
    let t = missions(cx).update(cx, |m, cx| m.control_mission(&id, PlanAction::Stop, &view, cx));
    wait(t, cx).await;
    assert_eq!(mock(cx).calls_to("harness_plan_control"), [json!({ "taskId": id, "action": "stop" })]);
    assert!(double.with(|d| d.coordinator_interrupted));
    let b = board(cx, &id);
    assert_eq!((b.confirmed.as_deref(), b.snapshot.as_ref().unwrap().state.as_str()), (Some("stop"), "paused"));
    assert!(decisions(cx).is_empty());
    // La vue d'avant l'arrêt ne relance rien.
    let t = missions(cx).update(cx, |m, cx| m.control_mission(&id, PlanAction::Stop, &view, cx));
    wait(t, cx).await;
    assert_eq!(mock(cx).calls_to("harness_plan_control").len(), 1);
    // Sans `harness_plan_control` annoncé : l'action passe par la décision permise.
    let view = shown(cx, &id);
    let t = missions(cx).update(cx, |m, cx| m.control_mission(&id, PlanAction::Resume, &view, cx));
    wait(t, cx).await;
    assert_eq!(mock(cx).calls_to("harness_plan_control").len(), 2);
    act(&s, cx, |s, _| {
        s.harness_methods.as_mut().unwrap().remove("harness_plan_control");
    });
    let snap = board(cx, &id).snapshot.unwrap();
    assert_eq!(mission_route(&snap, "pause", read(&s, cx, |s| s.plan_control_offered())), MissionRoute::Decision);
    let view = shown(cx, &id);
    decide(cx, &id, DecisionScope::Mission, PermittedAction::named("pause"), &view).await;
    assert_eq!(decisions(cx)[0]["decision"]["action"], "pause");
    assert_eq!(board(cx, &id).snapshot.unwrap().state, "paused");
}

/// « AC-5.7, AC-5.10 question : la réponse humaine part par l'appel d'opérateur avec la question
/// visée ; après la réponse du modèle, celle de l'utilisateur est refusée par le harness et le
/// refus s'affiche tel quel ; un texte vide n'envoie rien »
#[gpui_kit::test]
async fn ac_5_7_repondre_a_la_question_du_noeud(cx: &mut TestAppContext) {
    let (_s, id, double) = setup(cx).await;
    double.ask("schema", "q1");
    read_board(cx, &id, AlertRoute::Foreground).await;
    let answer = node_action(cx, &id, "schema", "answer");
    assert_eq!(answer.fields.get("questionId"), Some(&json!("q1")));
    let view = shown(cx, &id);
    let t = missions(cx).update(cx, |m, cx| m.answer(&id, "schema", answer.clone(), "   ", &view, cx));
    wait(t, cx).await;
    assert!(decisions(cx).is_empty());
    assert_eq!(board(cx, &id).notice.as_deref(), Some(super::operator::answer_invalid_text()));
    // Le modèle répond le premier ; la vue d'inser n'est pas encore relue.
    assert_eq!(double.answer("q1"), Ok(()));
    let t = missions(cx).update(cx, |m, cx| m.answer(&id, "schema", answer.clone(), "Garde la colonne.", &view, cx));
    wait(t, cx).await;
    let sent = decisions(cx);
    assert_eq!(sent.len(), 1);
    assert_eq!((sent[0]["decision"]["questionId"].clone(), sent[0]["decision"]["answer"].clone()), (json!("q1"), json!("Garde la colonne.")));
    let b = board(cx, &id);
    assert_eq!(b.refusal.as_deref(), Some("question already answered: q1"));
    assert!(b.confirmed.is_none() && !toasts(cx).iter().any(|t| t.starts_with("Decision recorded")));
    assert_eq!(node_state(cx, &id, "schema").0, "running", "relu après le refus");
    // Une question suivante, répondue par l'utilisateur : acceptée une fois.
    double.ask("schema", "q2");
    read_board(cx, &id, AlertRoute::Foreground).await;
    let answer = node_action(cx, &id, "schema", "answer");
    let view = shown(cx, &id);
    let t = missions(cx).update(cx, |m, cx| m.answer(&id, "schema", answer, "Oui, sans migration.", &view, cx));
    wait(t, cx).await;
    assert_eq!(board(cx, &id).confirmed.as_deref(), Some("answer"));
    assert_eq!(double.with(|d| d.applied.clone()), ["answer"]);
    assert_eq!(node_state(cx, &id, "schema").0, "running");
}

// ---------- AC-5.7 : actions de nœud ; AC-5.10 arrêt invérifiable ----------

/// « AC-5.7, AC-5.10 : arrêt invérifiable, forcé puis prouvé ; une action sans cible n'est jamais envoyée »
#[gpui_kit::test]
async fn ac_5_7_arret_inverifiable_force_puis_prouve(cx: &mut TestAppContext) {
    let (_s, id, double) = setup(cx).await;
    double.unproven_stop("schema");
    read_board(cx, &id, AlertRoute::Foreground).await;
    let force = node_action(cx, &id, "schema", "force_stop");
    assert!(force.targeted());
    let view = shown(cx, &id);
    decide(cx, &id, DecisionScope::Node("schema".into()), force, &view).await;
    let sent = decisions(cx);
    assert_eq!(sent[0]["decision"]["node"], "schema");
    assert_eq!(sent[0]["decision"]["attempt"], 1);
    assert_eq!(sent[0]["decision"].as_object().unwrap().len(), 6, "trois clés d'inser et les trois de l'action");
    assert_eq!(node_state(cx, &id, "schema").0, "stopping");
    double.prove_stop("schema");
    read_board(cx, &id, AlertRoute::Foreground).await;
    assert_eq!(node_state(cx, &id, "schema").0, "delivered");

    // Un harness qui ne donne que le nom de l'action d'un nœud : rien ne part.
    double.unproven_stop("export");
    let snap = double.with(|d| {
        let mut v = d.snapshot();
        v["nodes"][1]["actions"] = json!(["abandon"]);
        v
    });
    mock(cx).set_override(MISSION_STATE, Some(Arc::new(move |_, _| Box::pin(futures::future::ready(Ok(snap.clone()))))));
    read_board(cx, &id, AlertRoute::Foreground).await;
    let view = shown(cx, &id);
    decide(cx, &id, DecisionScope::Node("export".into()), PermittedAction::named("abandon"), &view).await;
    assert_eq!(decisions(cx).len(), 1);
    assert_eq!(board(cx, &id).notice.as_deref(), Some(untargeted_text()));
}

// ---------- AC-5.9 : alertes ; AC-5.10 question, fin de mission ----------

/// « AC-5.9, AC-5.10 : même alerte au premier plan puis en arrière-plan, puis après une
/// reconnexion : une seule ; question consommée par le modèle, réponse humaine refusée ; fin »
#[gpui_kit::test]
async fn ac_5_9_alerte_unique_question_et_fin(cx: &mut TestAppContext) {
    let (s, id, double) = setup(cx).await;
    double.ask("schema", "q1");
    read_board(cx, &id, AlertRoute::Foreground).await;
    let asked = toasts(cx).iter().filter(|t| t.contains("has a question")).count();
    assert_eq!(asked, 1);
    assert!(missions(cx).read_with(cx, |m, _| m.badged(&id)));
    read_board(cx, &id, AlertRoute::Background).await;
    act(&s, cx, |s, _| s.epoch += 1);
    read_board(cx, &id, AlertRoute::Background).await;
    assert!(missions(cx).update(cx, |m, _| m.take_system_alerts()).is_empty(), "même épisode : pas de notification système");
    // Le modèle répond le premier ; la réponse humaine qui suit est refusée par le harness.
    assert_eq!(double.answer("q1"), Ok(()));
    assert_eq!(double.answer("q1"), Err("question already answered: q1".into()));
    read_board(cx, &id, AlertRoute::Background).await;
    assert_eq!(node_state(cx, &id, "schema").0, "running");
    // Fin de mission en arrière-plan : une notification système, une seule.
    double.complete_all();
    read_board(cx, &id, AlertRoute::Background).await;
    read_board(cx, &id, AlertRoute::Foreground).await;
    let system = missions(cx).update(cx, |m, _| m.take_system_alerts());
    assert_eq!(system.iter().map(|a| a.kind).collect::<Vec<_>>(), [AlertKind::Finished]);
    assert_eq!(toasts(cx).iter().filter(|t| t.contains("Mission finished")).count(), 0);
    let snap = board(cx, &id).snapshot.unwrap();
    assert!(snap.is_final() && snap.actions.is_empty());
    missions(cx).update(cx, |m, cx| m.clear_badge(&id, cx));
    assert!(!missions(cx).read_with(cx, |m, _| m.badged(&id)));
}

/// « AC-5.10 : tentative remplacée après un délai dépassé ; lecture perdue sans instantané, retentée »
#[gpui_kit::test]
async fn ac_5_10_delai_depasse_et_lecture_perdue(cx: &mut TestAppContext) {
    let (s, id, double) = setup(cx).await;
    double.with(|d| d.fail_reads = 1);
    read_board(cx, &id, AlertRoute::Foreground).await;
    let b = board(cx, &id);
    assert_eq!(b.capability, BoardCapability::Unknown, "une lecture perdue ne vaut pas refus");
    assert!(b.read_error.is_some() && !b.actions_enabled(read(&s, cx, |s| s.epoch)));
    double.timeout("schema");
    read_board(cx, &id, AlertRoute::Foreground).await;
    let snap = board(cx, &id).snapshot.unwrap();
    let n = &snap.nodes[0];
    assert_eq!((n.state.as_str(), n.attempt, n.attempts_counted), ("running", Some(2), Some(1)));
    assert!(board(cx, &id).read_error.is_none());
}
