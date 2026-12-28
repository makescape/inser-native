//! `goals.store.test.ts` : les objectifs dans le store (lot A) sur le mock instantané :
//! `goal_protocol` lu à la connexion, l'objectif relu sur chaque entrée d'objectif, pause et
//! effacement par `harness_goal_control`, reprise d'une session fermée par le message
//! `/goal reprendre`, refus tels quels ; la commande de `flags.json` relit les drapeaux.

use std::collections::BTreeMap;

use gpui_kit::{Entity, Task, TestAppContext};

use super::common::*;
use crate::harness::mock::{MockHarness, MockOptions};
use crate::harness::*;
use crate::store::*;

fn mock(cx: &mut TestAppContext) -> MockHarness {
    cx.update(harness_client).mock().cloned().expect("mock")
}

fn options(goal: bool) -> MockOptions {
    let mut file = BTreeMap::new();
    if goal {
        file.insert("runtime.goal".to_string(), true);
    }
    MockOptions { seed: Some(7), flags_file: Some(file), ..MockOptions::instant() }
}

/// Un store neuf, connecté à un mock dont `runtime.goal` est allumé ou non.
async fn connected(cx: &mut TestAppContext, goal: bool) -> Entity<AgentsStore> {
    let s = fresh_with(cx, options(goal));
    connect(&s, cx).await;
    s
}

async fn connect(s: &Entity<AgentsStore>, cx: &mut TestAppContext) {
    let t = act(s, cx, |s, cx| s.connect(cx));
    settle(s, cx);
    t.await;
    settle(s, cx);
}

async fn run<T: 'static>(s: &Entity<AgentsStore>, cx: &mut TestAppContext, task: Task<T>) -> T {
    settle(s, cx);
    let out = task.await;
    settle(s, cx);
    out
}

fn start(s: &Entity<AgentsStore>, cx: &mut TestAppContext, consigne: &str) -> Task<Option<String>> {
    act(s, cx, |s, cx| {
        s.start_task(
            NewTask {
                repo: Some("C:/Projets/inser".into()),
                engine: "claude".into(),
                placement: Some(Placement::Worktree),
                mode: Some(PermissionMode::Auto),
                consigne: consigne.into(),
                ..Default::default()
            },
            cx,
        )
    })
}

fn goal(s: &Entity<AgentsStore>, cx: &mut TestAppContext, id: &str) -> Option<GoalState> {
    read(s, cx, |s| s.goals.get(id).and_then(|g| g.goal.clone()))
}

// « AC-1.1 : goalProtocol vient de harness_status, et s'oublie à la déconnexion »
#[gpui_kit::test]
async fn goal_protocol_de_harness_status(cx: &mut TestAppContext) {
    let s = connected(cx, false).await;
    assert_eq!(read(&s, cx, |s| s.goal_protocol), None);
    act(&s, cx, |s, cx| s.disconnect(cx));
    install(cx, MockHarness::new(options(true)));
    connect(&s, cx).await;
    assert_eq!(read(&s, cx, |s| s.goal_protocol), Some(2));
    act(&s, cx, |s, cx| s.disconnect(cx));
    assert_eq!(read(&s, cx, |s| s.goal_protocol), None);
}

#[gpui_kit::test]
async fn un_depart_borne_exige_les_deux_annonces_du_kernel(cx: &mut TestAppContext) {
    let s = connected(cx, true).await;
    act(&s, cx, |s, _| {
        s.harness_methods = Some(["harness_goal_set".to_owned()].into_iter().collect());
        let announced = serde_json::json!({
            "available": true, "rpcProtocol": 4,
            "startAdmissionProtocol": 1, "startGoalProtocol": 1
        });
        let mut offered = |fields: serde_json::Value| {
            let status = serde_json::from_value::<HarnessStatus>(fields).unwrap();
            s.session_protocols = SessionProtocols::from_status(&status);
            s.goal_start_offered()
        };
        assert!(offered(announced.clone()));
        for field in ["startAdmissionProtocol", "startGoalProtocol"] {
            for value in [serde_json::json!(null), serde_json::json!(2), serde_json::json!(true), serde_json::json!("1")] {
                let mut invalid = announced.clone();
                invalid[field] = value;
                assert!(!offered(invalid), "{field}");
            }
        }
        let mut bash = announced;
        bash["version"] = serde_json::json!("orcharness-bash dev");
        assert!(!offered(bash));
    });
}

#[gpui_kit::test]
async fn dev_ins_201_identite_uniquement_sur_annonce_et_aucun_repli_apres_refus(cx: &mut TestAppContext) {
    use serde_json::json;
    use std::sync::Arc;
    let s = connected(cx, true).await;
    let t = start(&s, cx, "/goal Un objectif bloqué");
    let id = run(&s, cx, t).await.unwrap();
    let shown = goal(&s, cx, &id).unwrap();
    let m = mock(cx);
    m.set_override("harness_goal_control", Some(Arc::new(|_, _| Box::pin(async { Err("goal: the goal changed".into()) }))));
    for (fields, gated) in [
        (json!({"available":true, "rpcProtocol":4, "goalIdentityProtocol":1}), true),
        (json!({"available":true, "rpcProtocol":4}), false),
        (json!({"available":true, "rpcProtocol":4, "goalIdentityProtocol":2}), false),
        (json!({"available":true, "rpcProtocol":4, "goalIdentityProtocol":"1"}), false),
        (json!({"available":true, "rpcProtocol":4, "goalIdentityProtocol":1, "version":"orcharness-bash dev"}), false),
        (json!({"available":true, "rpcProtocol":3, "goalIdentityProtocol":1}), false),
    ] {
        act(&s, cx, |s, _| {
            let status = serde_json::from_value::<HarnessStatus>(fields).unwrap();
            s.session_protocols = SessionProtocols::from_status(&status);
        });
        for action in [GoalAction::Clear, GoalAction::Pause, GoalAction::Resume] {
            m.clear_calls();
            let send = act(&s, cx, |s, cx| s.goal_card_action(&id, s.epoch, &shown, action, true, cx));
            let refusal = run(&s, cx, send).await;
            let calls = m.calls_to("harness_goal_control");
            assert_eq!(calls.len(), 1, "{action:?} {refusal:?}");
            let call = &calls[0];
            assert_eq!(call.get("expectedGoalId").and_then(|v| v.as_str()), gated.then_some(shown.id.as_str()), "{call}");
            if !gated {
                assert!(call.get("expectedGoalId").is_none());
            }
            assert!(call["idempotencyKey"].is_string());
            assert_eq!(refusal.as_deref(), Some("The goal changed. Check the current goal before trying again."));
            assert!(m.calls_to("harness_goal_get").len() >= 2);
            assert!(m.calls_to("harness_send").is_empty());
        }
    }
}

// « AC-1.3 : un objectif posé au démarrage est relu sur ses entrées, jusqu'à « atteint » »
#[gpui_kit::test]
async fn objectif_relu_jusqu_a_atteint(cx: &mut TestAppContext) {
    let s = connected(cx, true).await;
    let t = start(&s, cx, "/goal Rends la CI verte");
    let id = run(&s, cx, t).await.expect("démarrée");
    settle(&s, cx);
    let g = goal(&s, cx, &id).expect("objectif");
    assert_eq!((g.objective.as_str(), g.status), ("Rends la CI verte", GoalStatus::Completed));
}

// « AC-1.4 : pause et effacement par harness_goal_control ; un refus est rendu tel quel »
#[gpui_kit::test]
async fn pause_et_effacement(cx: &mut TestAppContext) {
    let s = connected(cx, true).await;
    let t = start(&s, cx, "/goal Une tâche longue");
    cx.run_until_parked();
    let id = t.await.expect("démarrée");
    // Le premier tour démarre : on met en pause avant sa fin.
    let m = mock(cx);
    for _ in 0..50 {
        if goal(&s, cx, &id).is_some_and(|g| g.status == GoalStatus::Active) {
            break;
        }
        if !m.step() {
            break;
        }
        cx.run_until_parked();
    }
    let t = act(&s, cx, |s, cx| s.goal_action(&id, GoalAction::Pause, cx));
    assert_eq!(run(&s, cx, t).await, None);
    let g = goal(&s, cx, &id).expect("objectif");
    assert_eq!((g.status, g.reason.as_deref()), (GoalStatus::Paused, Some("mis en pause")));
    let t = act(&s, cx, |s, cx| s.goal_action(&id, GoalAction::Clear, cx));
    assert_eq!(run(&s, cx, t).await, None);
    assert_eq!(goal(&s, cx, &id).map(|g| g.status), Some(GoalStatus::Cleared));
    let t = act(&s, cx, |s, cx| s.goal_action(&id, GoalAction::Clear, cx));
    assert_eq!(run(&s, cx, t).await.as_deref(), Some("No goal in progress."));
    assert_eq!(read(&s, cx, |s| s.goals[&id].error.clone()).as_deref(), Some("No goal in progress."));
    act(&s, cx, |s, cx| s.dismiss_goal_error(&id, cx));
    assert_eq!(read(&s, cx, |s| s.goals[&id].error.clone()), None);
}

/// L'événement fait relire l'objectif, pas sa phrase : l'état montré est celui de `harness_goal_get`,
/// que le harness écrive en anglais, en français ou autrement. Un tour ordinaire ne relit rien.
#[gpui_kit::test]
async fn l_etat_de_l_objectif_ne_depend_pas_du_texte_des_notices(cx: &mut TestAppContext) {
    let s = connected(cx, true).await;
    let t = start(&s, cx, "/goal Un objectif bloqué");
    let id = run(&s, cx, t).await.expect("démarrée");
    let m = mock(cx);
    let mut reads = m.calls_to("harness_goal_get").len();
    for (n, (kind, text, rereads)) in [
        ("turn.started", "Goal: retry 2, checks failed.", true),
        ("turn.started", "Objectif : relance 2.", true),
        // Le texte dit « atteint » : l'état lu, lui, reste bloqué.
        ("goal.status", "Goal reached: checks passed", true),
        ("goal.checked", "???", true),
        ("turn.failed", "Goal blocked: deadline", false),
    ]
    .into_iter()
    .enumerate()
    {
        let seq = 9_000 + n as i64;
        let notice = Entry {
            v: 1, seq, ts_ms: seq, turn: Some(9), role: Role::System, message: None,
            content: vec![Block::Notice { kind: kind.into(), text: text.into() }], origin: None,
        };
        act(&s, cx, |s, cx| s.on_update(Update::Entries { task_id: id.clone(), seq, entries: vec![notice] }, cx));
        settle(&s, cx);
        let now = m.calls_to("harness_goal_get").len();
        assert_eq!(now > reads, rereads, "{kind} {text}");
        reads = now;
        assert_eq!(goal(&s, cx, &id).map(|g| g.status), Some(GoalStatus::Blocked), "{kind} {text}");
    }
}

async fn close(s: &Entity<AgentsStore>, cx: &mut TestAppContext, id: &str) {
    let closed = cx.update(harness_client).close(TaskCall::new(id));
    settle(s, cx);
    closed.await.expect("fermée");
    settle(s, cx);
    assert_eq!(read(s, cx, |s| s.tasks[id].state), TaskState::Closed);
}

// « AC-1.4 : une session fermée reprend son objectif ; le harness la rouvre, un plus ancien
// (`goalProtocol: 1`) par le message /goal reprendre »
#[gpui_kit::test]
async fn reprendre_une_session_fermee(cx: &mut TestAppContext) {
    for protocol in [2, 1] {
        let s = connected(cx, true).await;
        let t = start(&s, cx, "/goal Un objectif bloqué");
        let id = run(&s, cx, t).await.expect("démarrée");
        assert_eq!(goal(&s, cx, &id).map(|g| g.status), Some(GoalStatus::Blocked));
        close(&s, cx, &id).await;
        act(&s, cx, |s, _| s.goal_protocol = Some(protocol));
        let m = mock(cx);
        m.clear_calls();
        let t = act(&s, cx, |s, cx| s.goal_action(&id, GoalAction::Resume, cx));
        assert_eq!(run(&s, cx, t).await, None);
        settle(&s, cx);
        let by_message = user_texts(&s, cx, &id).last().is_some_and(|t| t == "/goal reprendre");
        let calls = m.calls_to("harness_goal_control");
        assert_eq!((by_message, calls.len()), (protocol == 1, usize::from(protocol == 2)));
        if let Some(call) = calls.first() {
            assert!(call["attended"] == true && call["idempotencyKey"].is_string(), "{call}");
        }
        // Le scénario rebloque à la relance : l'état relu le dit.
        let g = goal(&s, cx, &id).expect("objectif");
        assert_eq!((g.status, g.continuations), (GoalStatus::Blocked, 1), "protocole {protocol}");
        assert_ne!(read(&s, cx, |s| s.tasks[&id].state), TaskState::Closed);
    }
}

// Vu dans l'app : session fermée, `/goal …`, « Lancer l'objectif » → refus en anglais, sans issue.
#[gpui_kit::test]
async fn definir_un_objectif_rouvre_une_session_fermee(cx: &mut TestAppContext) {
    let s = fresh_with(cx, MockOptions { steering: Some(Default::default()), ..options(true) });
    connect(&s, cx).await;
    let t = start(&s, cx, "Corrige le filtre des sessions fermées.");
    let id = run(&s, cx, t).await.expect("démarrée");
    close(&s, cx, &id).await;
    let m = mock(cx);
    m.clear_calls();
    let d = def("Rends la CI verte", 2);
    act(&s, cx, |s, cx| s.agree_goal(&id, d.clone(), cx));
    // Un harness qui ne la rouvre pas : rien ne part, la phrase dit quoi faire.
    act(&s, cx, |s, _| s.goal_protocol = Some(1));
    let t = define(&s, cx, &id, &d);
    assert!(run(&s, cx, t).await.unwrap_err().contains("Send it a message to reopen it"));
    assert!(m.calls_to("harness_goal_set").is_empty());
    act(&s, cx, |s, _| s.goal_protocol = Some(2));
    let t = define(&s, cx, &id, &d);
    let g = run(&s, cx, t).await.expect("défini");
    settle(&s, cx);
    assert_eq!(g.objective, "Rends la CI verte");
    let calls = m.calls_to("harness_goal_set");
    assert_eq!(calls.len(), 1);
    assert!(calls[0]["attended"] == true && calls[0]["idempotencyKey"].is_string(), "{}", calls[0]);
    assert!(m.calls_to("harness_resume").is_empty(), "une seule ouverture, celle du harness");
    assert_ne!(read(&s, cx, |s| s.tasks[&id].state), TaskState::Closed);
}

// Vu dans l'app : « 0 consommés » sur un objectif bloqué. La consommation est publiée à la fin du
// tour, après sa dernière notice : la fin du tour relit l'objectif.
#[gpui_kit::test]
async fn la_fin_du_tour_relit_la_consommation(cx: &mut TestAppContext) {
    let (s, m, host, id) = bounded(cx).await;
    let d = def("Rends la CI verte", 2);
    act(&s, cx, |s, cx| s.agree_goal(&id, d.clone(), cx));
    let t = define(&s, cx, &id, &d);
    run(&s, cx, t).await.expect("défini");
    let status = |state| Update::Status { task_id: id.clone(), state, error: None };
    act(&s, cx, |s, cx| s.on_update(status(TaskState::Running), cx));
    settle(&s, cx);
    host.lock().end_turn(&id, false, 1_000);
    assert_eq!(goal(&s, cx, &id).map(|g| g.tokens_used), Some(0));
    m.clear_calls();
    act(&s, cx, |s, cx| s.on_update(status(TaskState::Idle), cx));
    settle(&s, cx);
    assert_eq!(goal(&s, cx, &id).map(|g| g.tokens_used), Some(1_000));
    assert_eq!(m.calls_to("harness_goal_get").len(), 1);
    // Le même état annoncé deux fois ne relit rien.
    act(&s, cx, |s, cx| s.on_update(status(TaskState::Idle), cx));
    settle(&s, cx);
    assert_eq!(m.calls_to("harness_goal_get").len(), 1);
}


// « A1 : la commande de flags.json relit les drapeaux ; un refus reste dans actionError »
#[gpui_kit::test]
async fn commande_de_flags_json(cx: &mut TestAppContext) {
    let s = connected(cx, false).await;
    let t = act(&s, cx, |s, cx| s.load_flags(false, cx));
    run(&s, cx, t).await;
    let t = act(&s, cx, |s, cx| s.set_flag_file("runtime.goal", Some(true), cx));
    let written = run(&s, cx, t).await.expect("écrit");
    assert!(written.changed);
    let flag = read(&s, cx, |s| s.flags.flags.as_ref().and_then(|f| f.iter().find(|f| f.name == "runtime.goal").cloned())).expect("drapeau");
    assert_eq!((flag.on, flag.next), (false, true));
    assert_eq!(read(&s, cx, |s| s.flags.saving.clone()), None);
    let t = act(&s, cx, |s, cx| s.set_flag_file("web.access", Some(true), cx));
    assert_eq!(run(&s, cx, t).await, None);
    assert!(read(&s, cx, |s| s.flags.action_error.clone()).is_some_and(|e| e.contains("se règle ailleurs")));
}

// ---------- US29 : objectif borné et vérifié (T145) ----------
//
// Le double `GoalHost` tient le rôle de l'hôte pour `harness_goal_set|get|control` : il compte
// les relances qu'il démarre et applique ses bornes. Les résultats de contrôle liés à une
// révision ne sont pas publiés par le contrat : le test les fournit comme le ferait une source
// structurée (`record_goal_check`), jamais en exécutant une commande.

type Host = std::sync::Arc<parking_lot::Mutex<crate::harness::mock::goals::GoalHost>>;

const GOAL_METHODS: [&str; 3] = ["harness_goal_set", "harness_goal_get", "harness_goal_control"];

/// Un store connecté à un mock qui publie son inventaire de méthodes, une session libre, le
/// double des objectifs branché et annoncé. Les appels antérieurs sont oubliés.
async fn bounded(cx: &mut TestAppContext) -> (Entity<AgentsStore>, MockHarness, Host, String) {
    let s = fresh_with(cx, MockOptions { steering: Some(Default::default()), ..options(true) });
    connect(&s, cx).await;
    let t = start(&s, cx, "Corrige le filtre des sessions fermées.");
    let id = run(&s, cx, t).await.expect("démarrée");
    settle(&s, cx);
    let m = mock(cx);
    let host = Host::default();
    crate::harness::mock::goals::install_goal_host(&m, host.clone());
    announce(&s, cx, &GOAL_METHODS);
    m.clear_calls();
    (s, m, host, id)
}

/// L'inventaire lu cite (ou plus) `harness_goal_set` : le raccord que fera le harness simulé.
fn announce(s: &Entity<AgentsStore>, cx: &mut TestAppContext, methods: &[&str]) {
    act(s, cx, |s, _| {
        let known = s.harness_methods.get_or_insert_with(Default::default);
        known.retain(|m| !GOAL_METHODS.contains(&m.as_str()));
        known.extend(methods.iter().map(|m| m.to_string()));
    });
}

fn def(objective: &str, continuations: u32) -> crate::thread::goals::GoalDefinition {
    crate::thread::goals::GoalDefinition {
        objective: objective.into(),
        checks: vec!["cargo test -p inser-agents".into()],
        limits: GoalLimits { continuations: Some(continuations), seconds: Some(1_800), tokens: None },
    }
}

fn define(s: &Entity<AgentsStore>, cx: &mut TestAppContext, id: &str, d: &crate::thread::goals::GoalDefinition) -> Task<Result<GoalState, String>> {
    let d = d.clone();
    act(s, cx, |s, cx| s.define_goal(id, d, cx))
}

async fn reread(s: &Entity<AgentsStore>, cx: &mut TestAppContext, id: &str) {
    let t = act(s, cx, |s, cx| s.refresh_goal(id, cx));
    run(s, cx, t).await;
}

/// Le point de fichiers courant de la session (`harness_changes`).
fn at_revision(s: &Entity<AgentsStore>, cx: &mut TestAppContext, id: &str, revision: &str) {
    let data: Changes = serde_json::from_value(serde_json::json!({
        "state": "ready", "repo": "C:/Projets/inser", "base": "b0", "checkpoint": revision
    }))
    .expect("changements");
    act(s, cx, |s, _| s.changes.insert(id.to_string(), ChangesSlot::Ready { data }));
}

fn check(s: &Entity<AgentsStore>, cx: &mut TestAppContext, id: &str, goal_id: &str, revision: &str, passed: bool, at_ms: i64) {
    let ev = crate::thread::goals::GoalEvidence {
        goal_id: goal_id.into(),
        check: "cargo test -p inser-agents".into(),
        revision: Some(revision.into()),
        passed,
        at_ms,
    };
    act(s, cx, |s, cx| s.record_goal_check(id, ev, cx));
}

/// Aucun message, aucun appel au budget partagé.
fn no_side_calls(m: &MockHarness) {
    for method in ["harness_send", "harness_resume", "harness_budget_pool", "harness_budget_set"] {
        assert!(m.calls_to(method).is_empty(), "{method} : {:?}", m.calls_to(method));
    }
}

// « AC-29.1 / SC-029 succès : un contrôle et deux relances au plus ; échec puis réussite sur la
// version attendue, la preuve y est rattachée et aucune relance supplémentaire ne part »
#[gpui_kit::test]
async fn deux_relances_au_plus_et_preuve_sur_la_bonne_version(cx: &mut TestAppContext) {
    use crate::thread::goals::GoalVerdict;
    let (s, m, host, id) = bounded(cx).await;
    let d = def("Rends la CI verte", 2);
    // Sans accord sur ces limites, rien ne part.
    let t = define(&s, cx, &id, &d);
    assert!(run(&s, cx, t).await.unwrap_err().contains("agreement"));
    assert!(m.calls_to("harness_goal_set").is_empty());
    act(&s, cx, |s, cx| s.agree_goal(&id, d.clone(), cx));
    let t = define(&s, cx, &id, &d);
    let g = run(&s, cx, t).await.expect("défini");
    assert_eq!((g.status, g.limits.continuations, g.checks.len()), (GoalStatus::Active, 2, 1));
    let sent = m.calls_to("harness_goal_set");
    let key = &sent[0]["idempotencyKey"];
    assert!(key.is_string());
    assert_eq!(
        sent,
        [serde_json::json!({"taskId": id, "objective": "Rends la CI verte", "checks": ["cargo test -p inser-agents"], "limits": {"continuations": 2, "seconds": 1800}, "attended": true, "idempotencyKey": key})]
    );
    // Le démarrage effectif est relu auprès de l'hôte ; aucun `/goal` n'est envoyé en double.
    assert!(!m.calls_to("harness_goal_get").is_empty());
    // Premier contrôle en échec sur r1 : l'hôte relance une fois.
    assert_eq!(host.lock().end_turn(&id, false, 400), Some(GoalStatus::Active));
    check(&s, cx, &id, &g.id, "r1", false, 10);
    at_revision(&s, cx, &id, "r1");
    reread(&s, cx, &id).await;
    assert!(matches!(read(&s, cx, |s| s.goal_verdict_of(&id)), Some(GoalVerdict::Failing { .. })));
    // Second contrôle réussi sur r2 : atteint, la preuve est celle de r2.
    assert_eq!(host.lock().end_turn(&id, true, 400), Some(GoalStatus::Completed));
    check(&s, cx, &id, &g.id, "r2", true, 20);
    at_revision(&s, cx, &id, "r2");
    reread(&s, cx, &id).await;
    assert_eq!(goal(&s, cx, &id).map(|g| g.status), Some(GoalStatus::Completed));
    assert_eq!(read(&s, cx, |s| s.goal_verdict_of(&id)), Some(GoalVerdict::Verified { revision: "r2".into(), at_ms: 20 }));
    // Aucune relance supplémentaire : la reprise est refusée sans appel de pilotage.
    let t = act(&s, cx, |s, cx| s.goal_action(&id, GoalAction::Resume, cx));
    assert!(run(&s, cx, t).await.is_some());
    assert!(m.calls_to("harness_goal_control").is_empty());
    assert_eq!(host.lock().continuations(&id), 1);
    assert_eq!(host.lock().end_turn(&id, false, 0), None);
    // La réussite devient ancienne quand les fichiers changent : à vérifier, jamais « réussi ».
    at_revision(&s, cx, &id, "r3");
    assert_eq!(read(&s, cx, |s| s.goal_verdict_of(&id)), Some(GoalVerdict::Stale { revision: "r2".into() }));
    no_side_calls(&m);
}

// « AC-29.2 / SC-029 plafond : la borne arrête les départs, un coût non publié reste inconnu »
#[gpui_kit::test]
async fn plafond_atteint_et_cout_inconnu(cx: &mut TestAppContext) {
    use crate::thread::goals::{GoalStop, GoalVerdict, LimitBasis, LimitKind};
    let (s, m, host, id) = bounded(cx).await;
    let d = def("Toujours rouge", 2);
    act(&s, cx, |s, cx| s.agree_goal(&id, d.clone(), cx));
    let t = define(&s, cx, &id, &d);
    run(&s, cx, t).await.expect("défini");
    let ends: Vec<_> = (0..4).map(|_| host.lock().end_turn(&id, false, 1_000)).collect();
    assert_eq!(ends, [Some(GoalStatus::Active), Some(GoalStatus::Active), Some(GoalStatus::BudgetLimited), None]);
    reread(&s, cx, &id).await;
    let g = goal(&s, cx, &id).expect("objectif");
    assert_eq!((g.status, g.continuations, g.tokens_used), (GoalStatus::BudgetLimited, 2, 3_000));
    assert!(matches!(read(&s, cx, |s| s.goal_stop_of(&id)), Some(GoalStop::HostLimit(_))));
    let rows = read(&s, cx, |s| s.goal_limit_rows_of(&id));
    let row = |k| rows.iter().find(|r| r.kind == k).cloned().expect("ligne");
    let c = row(LimitKind::Continuations);
    assert_eq!((c.applied, c.used, c.basis), (Some(2), Some(2), LimitBasis::Enforced));
    assert_eq!((row(LimitKind::Tokens).basis, row(LimitKind::Tokens).used), (LimitBasis::NotAnnounced, Some(3_000)));
    // Aucun coût publié : inconnu, jamais zéro.
    assert_eq!(g.cost_usd, None);
    // Atteindre la borne ne vaut pas réussite.
    assert_eq!(read(&s, cx, |s| s.goal_verdict_of(&id)), Some(GoalVerdict::ToVerify));
    // Reprendre : refusé avec la borne, sans appel ni relance.
    let t = act(&s, cx, |s, cx| s.goal_action(&id, GoalAction::Resume, cx));
    let refused = run(&s, cx, t).await.expect("refus");
    assert!(refused.contains("limit"), "{refused}");
    assert!(m.calls_to("harness_goal_control").is_empty());
    assert_eq!(host.lock().continuations(&id), 2);
    no_side_calls(&m);
}

// « AC-29.3 / SC-029 pause : fermée pendant une pause, la session reste en pause après
// redémarrage ; la reprise relit l'état, un changement de cible exige un nouvel accord, un hôte
// sans l'option l'explique »
#[gpui_kit::test]
async fn pause_conservee_apres_redemarrage_et_reprise_relue(cx: &mut TestAppContext) {
    let (s, m, host, id) = bounded(cx).await;
    let d = def("Une tâche longue", 2);
    act(&s, cx, |s, cx| s.agree_goal(&id, d.clone(), cx));
    let t = define(&s, cx, &id, &d);
    run(&s, cx, t).await.expect("défini");
    let t = act(&s, cx, |s, cx| s.goal_action(&id, GoalAction::Pause, cx));
    assert_eq!(run(&s, cx, t).await, None);
    assert_eq!(goal(&s, cx, &id).map(|g| g.status), Some(GoalStatus::Paused));
    assert_eq!(host.lock().end_turn(&id, false, 0), None);
    // Fermeture et redémarrage : la fenêtre oublie l'accord, l'hôte garde l'objectif.
    act(&s, cx, |s, cx| s.disconnect(cx));
    act(&s, cx, |s, _| s.goal_tracks.clear());
    connect(&s, cx).await;
    announce(&s, cx, &GOAL_METHODS);
    m.clear_calls();
    reread(&s, cx, &id).await;
    assert_eq!(goal(&s, cx, &id).map(|g| g.status), Some(GoalStatus::Paused));
    // Rien n'est reparti seul.
    assert!(m.calls_to("harness_goal_control").is_empty());
    assert_eq!(host.lock().continuations(&id), 0);
    no_side_calls(&m);
    // Reprise demandée : l'état réel est relu avant le pilotage.
    m.clear_calls();
    let t = act(&s, cx, |s, cx| s.goal_action(&id, GoalAction::Resume, cx));
    assert_eq!(run(&s, cx, t).await, None);
    let order: Vec<String> = m.calls().into_iter().map(|(method, _)| method).filter(|m| m.starts_with("harness_goal")).collect();
    assert_eq!(order.first().map(String::as_str), Some("harness_goal_get"));
    assert_eq!(m.calls_to("harness_goal_control").len(), 1);
    assert_eq!(goal(&s, cx, &id).map(|g| g.status), Some(GoalStatus::Active));
    assert_eq!(host.lock().continuations(&id), 1);
    // Une autre fenêtre change la cible, en pause : la reprise exige un nouvel accord.
    let t = act(&s, cx, |s, cx| s.goal_action(&id, GoalAction::Pause, cx));
    run(&s, cx, t).await;
    host.lock().retarget(&id, "Publie la version");
    m.clear_calls();
    let t = act(&s, cx, |s, cx| s.goal_action(&id, GoalAction::Resume, cx));
    let refused = run(&s, cx, t).await.expect("refus");
    assert!(refused.contains("new agreement"), "{refused}");
    assert!(m.calls_to("harness_goal_control").is_empty());
    assert_eq!(goal(&s, cx, &id).map(|g| g.objective), Some("Publie la version".into()));
    // Nouvel hôte sans le protocole des objectifs : la limite est expliquée, rien n'est appelé.
    act(&s, cx, |s, _| s.goal_protocol = None);
    m.clear_calls();
    let t = act(&s, cx, |s, cx| s.goal_action(&id, GoalAction::Resume, cx));
    let refused = run(&s, cx, t).await.expect("refus");
    assert!(refused.contains("protocol"), "{refused}");
    assert!(m.calls().iter().all(|(method, _)| !method.starts_with("harness_goal")));
    no_side_calls(&m);
}

// « refus, ancien hôte, double clic depuis deux fenêtres, réponse perdue : l'objectif antérieur
// et le brouillon restent, rien n'est réessayé à l'aveugle »
#[gpui_kit::test]
async fn refus_ancien_hote_double_clic_et_reponse_perdue(cx: &mut TestAppContext) {
    let (s, m, host, id) = bounded(cx).await;
    let d = def("Rends la CI verte", 2);
    act(&s, cx, |s, cx| s.agree_goal(&id, d.clone(), cx));
    let pending = |s: &Entity<AgentsStore>, cx: &mut TestAppContext| read(s, cx, |s| s.goal_tracks.get(&id).and_then(|t| t.pending.clone()));
    // Ancien hôte : l'inventaire ne cite pas harness_goal_set.
    announce(&s, cx, &["harness_goal_get", "harness_goal_control"]);
    let t = define(&s, cx, &id, &d);
    assert!(run(&s, cx, t).await.unwrap_err().contains("harness_goal_set"));
    assert!(m.calls_to("harness_goal_set").is_empty());
    assert_eq!(pending(&s, cx), Some(d.clone()));
    announce(&s, cx, &GOAL_METHODS);
    // Refus de l'hôte : dit dans une phrase de la fenêtre, brouillon gardé, aucun nouvel essai.
    host.lock().refuse_next_set = Some("paramètres invalides : checks".into());
    let t = define(&s, cx, &id, &d);
    assert_eq!(run(&s, cx, t).await.unwrap_err(), "The goal request failed: Paramètres invalides : checks.");
    assert_eq!(goal(&s, cx, &id), None);
    assert_eq!(pending(&s, cx), Some(d.clone()));
    assert_eq!(m.calls_to("harness_goal_set").len(), 1);
    // Deux fenêtres confirment en même temps, la réponse se perd : un seul appel, l'effet relu.
    host.lock().lose_next_set_reply = true;
    let first = define(&s, cx, &id, &d);
    let second = define(&s, cx, &id, &d);
    assert!(run(&s, cx, second).await.is_err());
    let adopted = run(&s, cx, first).await.expect("effet relu");
    assert_eq!(adopted.objective, "Rends la CI verte");
    assert_eq!(m.calls_to("harness_goal_set").len(), 2);
    assert_eq!(pending(&s, cx), None);
    // Un objectif ouvert est conservé : une nouvelle cible est refusée sans appel.
    let other = def("Publie la version", 1);
    act(&s, cx, |s, cx| s.agree_goal(&id, other.clone(), cx));
    let t = define(&s, cx, &id, &other);
    assert!(run(&s, cx, t).await.is_err());
    assert_eq!(m.calls_to("harness_goal_set").len(), 2);
    assert_eq!(goal(&s, cx, &id).map(|g| g.objective), Some("Rends la CI verte".into()));
    assert_eq!(pending(&s, cx), Some(other.clone()));
    // Interruption : réponse perdue et relecture impossible, l'effet reste inconnu et bloque.
    let t = act(&s, cx, |s, cx| s.goal_action(&id, GoalAction::Clear, cx));
    run(&s, cx, t).await;
    {
        let mut h = host.lock();
        h.lose_next_set_reply = true;
        h.unreadable = true;
    }
    let t = define(&s, cx, &id, &other);
    let unknown = run(&s, cx, t).await.unwrap_err();
    assert!(unknown.contains("unknown"), "{unknown}");
    assert!(read(&s, cx, |s| s.goal_tracks[&id].uncertain));
    // Une autre définition attend la relecture ; la même repart avec sa clé, reconnue par l'hôte.
    let third = def("Autre chose", 1);
    act(&s, cx, |s, cx| s.agree_goal(&id, third.clone(), cx));
    let t = define(&s, cx, &id, &third);
    assert!(run(&s, cx, t).await.is_err());
    assert_eq!(m.calls_to("harness_goal_set").len(), 3);
    act(&s, cx, |s, cx| s.agree_goal(&id, other.clone(), cx));
    let t = define(&s, cx, &id, &other);
    assert_eq!(run(&s, cx, t).await.expect("reconnu").objective, "Publie la version");
    let calls = m.calls_to("harness_goal_set");
    assert_eq!(calls.len(), 4);
    assert!(calls[3]["idempotencyKey"].is_string() && calls[2]["idempotencyKey"] == calls[3]["idempotencyKey"]);
    assert_ne!(calls[1]["idempotencyKey"], calls[2]["idempotencyKey"], "une autre demande, une autre clé");
    // Relecture revenue : l'effet est connu, plus rien d'incertain.
    host.lock().unreadable = false;
    reread(&s, cx, &id).await;
    assert!(!read(&s, cx, |s| s.goal_tracks[&id].uncertain));
    assert_eq!(goal(&s, cx, &id).map(|g| (g.objective, g.status)), Some(("Publie la version".into(), GoalStatus::Active)));
    no_side_calls(&m);
}

// ---------- US29 : raccord de la session (I53-A02) ----------

fn user_texts(s: &Entity<AgentsStore>, cx: &mut TestAppContext, id: &str) -> Vec<String> {
    read(s, cx, |s| {
        s.logs
            .get(id)
            .map(|l| {
                l.entries
                    .iter()
                    .filter(|e| e.role == Role::User)
                    .flat_map(|e| e.content.iter().filter_map(|b| if let Block::Text { text } = b { Some(text.clone()) } else { None }))
                    .collect()
            })
            .unwrap_or_default()
    })
}

// « le harness simulé sert et annonce harness_goal_set : l'objectif part par RPC après accord,
// sans message /goal ni second départ »
#[gpui_kit::test]
async fn le_mock_definit_l_objectif_par_rpc_sans_message(cx: &mut TestAppContext) {
    let s = fresh_with(cx, MockOptions { steering: Some(Default::default()), ..options(true) });
    connect(&s, cx).await;
    let t = start(&s, cx, "Corrige le filtre des sessions fermées.");
    let id = run(&s, cx, t).await.expect("démarrée");
    settle(&s, cx);
    // Inventaire, drapeau et protocole relus du harness simulé, sans annonce forcée.
    assert_eq!(read(&s, cx, |s| s.goal_support().define), Ok(()));
    let m = mock(cx);
    m.clear_calls();
    let d = def("Rends la CI verte", 2);
    act(&s, cx, |s, cx| s.agree_goal(&id, d.clone(), cx));
    let t = define(&s, cx, &id, &d);
    let g = run(&s, cx, t).await.expect("défini");
    settle(&s, cx);
    assert_eq!((g.limits.continuations, g.checks.clone()), (2, vec!["cargo test -p inser-agents".to_string()]));
    assert_eq!(m.calls_to("harness_goal_set").len(), 1);
    assert!(goal(&s, cx, &id).is_some_and(|read| read.id == g.id));
    assert!(user_texts(&s, cx, &id).iter().all(|t| !t.starts_with("/goal")), "{:?}", user_texts(&s, cx, &id));
    // Une seconde confirmation de la même définition ne repart pas tant que l'objectif est ouvert.
    let t = define(&s, cx, &id, &d);
    let again = run(&s, cx, t).await;
    if goal(&s, cx, &id).is_some_and(|g| crate::thread::goals::goal_is_open(g.status)) {
        assert!(again.is_err());
        assert_eq!(m.calls_to("harness_goal_set").len(), 1);
    }
    no_side_calls(&m);
}

// « l'ancien transport seul offert (sans inventaire) garde lecture, pilotage et /goal ; aucune
// définition bornée ne lui est attribuée »
#[gpui_kit::test]
async fn ancien_transport_seul_offert_garde_son_comportement(cx: &mut TestAppContext) {
    use crate::thread::goals::GoalMissing;
    let s = connected(cx, true).await;
    let support = read(&s, cx, |s| s.goal_support());
    assert_eq!(support.define, Err(GoalMissing::Method("harness_goal_set")));
    assert_eq!((support.read, support.control), (Ok(()), Ok(())));
    let t = start(&s, cx, "/goal Rends la CI verte");
    let id = run(&s, cx, t).await.expect("démarrée");
    settle(&s, cx);
    let m = mock(cx);
    m.clear_calls();
    let d = def("Rends la CI verte", 2);
    act(&s, cx, |s, cx| s.agree_goal(&id, d.clone(), cx));
    let t = define(&s, cx, &id, &d);
    assert!(run(&s, cx, t).await.unwrap_err().contains("harness_goal_set"));
    assert!(m.calls_to("harness_goal_set").is_empty());
    // L'objectif posé par message reste lu comme avant, sans limite bornée inventée.
    let g = goal(&s, cx, &id).expect("objectif");
    assert_eq!((g.limits.continuations, g.checks.len()), (40, 0));
    assert_eq!(read(&s, cx, |s| s.goal_verdict_of(&id)), Some(crate::thread::goals::GoalVerdict::ToVerify));
}

// « reconnexion : l'objectif défini par RPC (sans message ni notice) est relu seul, toujours en
// pause ; rien ne repart »
#[gpui_kit::test]
async fn reconnexion_relit_l_objectif_defini_par_rpc(cx: &mut TestAppContext) {
    let (s, m, host, id) = bounded(cx).await;
    let d = def("Une tâche longue", 2);
    act(&s, cx, |s, cx| s.agree_goal(&id, d.clone(), cx));
    let t = define(&s, cx, &id, &d);
    run(&s, cx, t).await.expect("défini");
    let t = act(&s, cx, |s, cx| s.goal_action(&id, GoalAction::Pause, cx));
    assert_eq!(run(&s, cx, t).await, None);
    act(&s, cx, |s, cx| s.disconnect(cx));
    assert_eq!(goal(&s, cx, &id), None);
    m.clear_calls();
    connect(&s, cx).await;
    settle(&s, cx);
    // Aucune relecture demandée par le test : la reconnexion la fait.
    let g = goal(&s, cx, &id).expect("relu à la reconnexion");
    assert_eq!((g.objective.as_str(), g.status), ("Une tâche longue", GoalStatus::Paused));
    assert!(!m.calls_to("harness_goal_get").is_empty());
    assert!(m.calls_to("harness_goal_control").is_empty() && m.calls_to("harness_goal_set").is_empty());
    assert_eq!(host.lock().continuations(&id), 0);
    // L'inventaire relu du harness simulé cite la définition : plus besoin de l'annoncer.
    assert_eq!(read(&s, cx, |s| s.goal_support().define), Ok(()));
    no_side_calls(&m);
}

// « aucun effet sans l'accord exact : budget, contrôles ou cible changés après l'accord, accord
// d'une autre session, session inconnue »
#[gpui_kit::test]
async fn aucun_effet_sans_accord_exact(cx: &mut TestAppContext) {
    use crate::thread::goals::GoalDefinition;
    let (s, m, host, id) = bounded(cx).await;
    let d = def("Rends la CI verte", 2);
    act(&s, cx, |s, cx| s.agree_goal(&id, d.clone(), cx));
    let changed = [
        def("Rends la CI verte", 3),
        GoalDefinition { limits: GoalLimits { tokens: Some(10_000), ..d.limits.clone() }, ..d.clone() },
        GoalDefinition { limits: GoalLimits { seconds: None, ..d.limits.clone() }, ..d.clone() },
        GoalDefinition { checks: vec![], ..d.clone() },
        def("Publie la version", 2),
    ];
    for other in &changed {
        let t = define(&s, cx, &id, other);
        let refused = run(&s, cx, t).await.unwrap_err();
        assert!(refused.contains("agreement"), "{other:?} : {refused}");
    }
    // L'accord d'une session ne vaut pas pour une autre (autre projet ou autre fil).
    let t = start(&s, cx, "Une autre session.");
    let other_id = run(&s, cx, t).await.expect("démarrée");
    let t = define(&s, cx, &other_id, &d);
    assert!(run(&s, cx, t).await.unwrap_err().contains("agreement"));
    let t = define(&s, cx, "desk-inconnue", &d);
    assert!(run(&s, cx, t).await.is_err());
    assert!(m.calls_to("harness_goal_set").is_empty());
    assert_eq!(host.lock().get(&id).unwrap(), None);
    assert_eq!(host.lock().get(&other_id).unwrap(), None);
    // L'accord exact, une fois nettoyé, part une seule fois.
    let spaced = GoalDefinition { objective: "  Rends la CI verte ".into(), ..d.clone() };
    let t = define(&s, cx, &id, &spaced);
    run(&s, cx, t).await.expect("défini");
    assert_eq!(m.calls_to("harness_goal_set").len(), 1);
    no_side_calls(&m);
}

// « réponse tardive après une reconnexion : l'effet reste inconnu jusqu'à la relecture, puis
// l'objectif relu est gardé ; aucun second départ »
#[gpui_kit::test]
async fn reponse_tardive_et_reconnexion_sans_second_depart(cx: &mut TestAppContext) {
    let (s, m, host, id) = bounded(cx).await;
    let d = def("Rends la CI verte", 2);
    act(&s, cx, |s, cx| s.agree_goal(&id, d.clone(), cx));
    // La demande part, la connexion change avant que la réponse soit traitée.
    let late = define(&s, cx, &id, &d);
    act(&s, cx, |s, cx| s.disconnect(cx));
    connect(&s, cx).await;
    let out = run(&s, cx, late).await;
    assert!(out.is_err(), "{out:?}");
    // Nouvelle confirmation : refusée (effet inconnu ou objectif déjà ouvert), sans appel.
    let t = define(&s, cx, &id, &d);
    assert!(run(&s, cx, t).await.is_err());
    assert_eq!(m.calls_to("harness_goal_set").len(), 1);
    reread(&s, cx, &id).await;
    assert!(!read(&s, cx, |s| s.goal_tracks[&id].uncertain));
    assert_eq!(goal(&s, cx, &id).map(|g| (g.objective, g.status)), Some(("Rends la CI verte".into(), GoalStatus::Active)));
    let t = define(&s, cx, &id, &d);
    assert!(run(&s, cx, t).await.unwrap_err().contains("open goal"));
    assert_eq!(m.calls_to("harness_goal_set").len(), 1);
    assert_eq!(host.lock().continuations(&id), 0);
    no_side_calls(&m);
}
