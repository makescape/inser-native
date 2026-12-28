//! Port de `harness/mockGoals.test.ts` (les deux tests purs sont dans `mock::goals`).

use serde_json::json;

use super::*;
use crate::harness::mock::goals::{GoalHost, define_goal, install_goal_host};

const ID: &str = "desk-1795942800000-goal01";

fn goal_fixture(goal: bool) -> Fixture {
    let f = Fixture::new(MockOptions {
        instant: true,
        fixtures: false,
        seed: Some(7),
        flags_file: if goal { flags(&[("runtime.goal", true)]) } else { flags(&[]) },
        ..MockOptions::default()
    });
    f.subscribe();
    f
}

fn start(f: &Fixture, consigne: &str, mode: &str) {
    f.start_with(json!({ "consigne": consigne, "taskId": ID, "permissionMode": mode })).unwrap();
}

fn said(f: &Fixture) -> Vec<String> {
    f.updates()
        .iter()
        .flat_map(|u| match u {
            Update::Entries { entries, .. } => entries.iter().filter(|e| e.role == Role::User).flat_map(|e| texts(&e.content)).collect(),
            _ => vec![],
        })
        .collect()
}

fn goal(f: &Fixture) -> Option<GoalState> {
    b(f.client.goal_get(TaskCall::new(ID))).unwrap()
}

fn control(f: &Fixture, action: GoalAction) -> Result<GoalState, String> {
    b(f.client.goal_control(GoalControl::new(ID, action)))
}

// « harness_status annonce goalProtocol seulement drapeau allumé ; éteint, /goal part comme un message »
#[test]
fn harness_status_annonce_goal_protocol_seulement_drapeau_allume() {
    let f = goal_fixture(false);
    assert_eq!(b(f.client.harness_status()).unwrap().goal_protocol, None);
    start(&f, "/goal Rends la CI verte", "auto");
    f.settle();
    assert_eq!(goal(&f), None);
    assert_eq!(said(&f)[0], "/goal Rends la CI verte");
    assert!(control(&f, GoalAction::Pause).unwrap_err().contains("la boucle d’objectif est désactivée (runtime.goal)"));
}

// « atteint en un tour, posé dès le démarrage : message, premier tour, déclaration, atteint »
#[test]
fn atteint_en_un_tour() {
    let f = goal_fixture(true);
    assert_eq!(b(f.client.harness_status()).unwrap().goal_protocol, Some(2));
    start(&f, "/goal Rends la CI verte", "auto");
    f.settle();
    assert_eq!(said(&f)[0], "/goal Rends la CI verte");
    assert_eq!(
        notices(&f.blocks()),
        [
            "turn.started Objectif : premier tour.",
            "goal.claimed The model marked the goal as reached.",
            "goal.status Objectif atteint : terminé, sans vérification déclarée"
        ]
    );
    let g = goal(&f).unwrap();
    assert_eq!((g.objective.as_str(), g.status, g.continuations, g.limits.continuations, g.limits.seconds), ("Rends la CI verte", GoalStatus::Completed, 0, 40, 14_400));
    assert_eq!(g.claim, None);
    assert_eq!(f.mock.snapshot().tasks[0].state, TaskState::Idle);
}

// « bloqué dès le premier tour, puis repris : la relance suivante l'atteint »
#[test]
fn bloque_des_le_premier_tour_puis_repris() {
    let f = goal_fixture(true);
    start(&f, "/goal Un objectif bloqué", "auto");
    f.settle();
    let g = goal(&f).unwrap();
    assert_eq!(g.status, GoalStatus::Blocked);
    assert!(g.reason.unwrap().contains("network"));
    // Reprendre depuis la carte : la session repart aussitôt.
    assert_eq!(control(&f, GoalAction::Resume).unwrap().status, GoalStatus::Active);
    f.settle();
    assert!(notices(&f.blocks()).iter().any(|i| i == "turn.started Objectif : relance 1."));
    // Ce scénario rebloque au tour suivant : la carte garde la dernière raison.
    assert_eq!(goal(&f).unwrap().status, GoalStatus::Blocked);
}

// « relances jusqu'à la pause ; /goal effacer par message, sans tour ; un objectif ouvert refuse le suivant »
#[test]
fn relances_jusqu_a_la_pause() {
    let f = goal_fixture(true);
    start(&f, "/goal Une tâche longue", "ask");
    f.settle();
    // En Ask, la première cellule attend une carte : on met en pause pendant le tour.
    assert_eq!(control(&f, GoalAction::Pause).unwrap().status, GoalStatus::Paused);
    let card = f.cards()[0].clone();
    b(f.client.answer(AnswerCall { root_id: None, card_id: card.id, decision: AnswerDecision::Allow, scope: Scope::Task })).unwrap();
    f.settle();
    // Le tour fini, aucune relance : l'objectif est en pause.
    let started: Vec<String> = notices(&f.blocks()).into_iter().filter(|n| n.starts_with("turn.started")).collect();
    assert_eq!(started, ["turn.started Objectif : premier tour."]);
    let g = goal(&f).unwrap();
    assert_eq!((g.status, g.reason.as_deref()), (GoalStatus::Paused, Some("mis en pause")));
    f.send(ID, "/goal Un autre").unwrap();
    f.settle();
    assert_eq!(notices(&f.blocks()).last().unwrap(), "turn.failed un objectif est déjà en cours (paused) : l’effacer d’abord");
    let before = f.mock.snapshot().tasks[0].state;
    f.send(ID, "/goal effacer").unwrap();
    f.settle();
    assert_eq!(said(&f).last().unwrap(), "/goal effacer");
    assert_eq!(notices(&f.blocks()).last().unwrap(), "goal.status Objectif effacé : effacé");
    assert_eq!(goal(&f).unwrap().status, GoalStatus::Cleared);
    assert_eq!(f.mock.snapshot().tasks[0].state, before);
    assert!(control(&f, GoalAction::Clear).unwrap_err().contains("aucun objectif en cours"));
}

// « limite : deux relances, un tour de bilan, puis « limite atteinte » ; reprendre est refusé »
#[test]
fn limite_deux_relances_puis_bilan() {
    let f = goal_fixture(true);
    start(&f, "/goal Tester la limite", "auto");
    f.settle();
    let started: Vec<String> = notices(&f.blocks()).into_iter().filter(|n| n.starts_with("turn.started")).collect();
    assert_eq!(
        started,
        [
            "turn.started Objectif : premier tour.",
            "turn.started Objectif : relance 1.",
            "turn.started Objectif : relance 2.",
            "turn.started Objectif : relance 2, limite atteinte, bilan demandé."
        ]
    );
    let g = goal(&f).unwrap();
    assert_eq!((g.status, g.continuations), (GoalStatus::BudgetLimited, 2));
    assert!(control(&f, GoalAction::Resume).unwrap_err().contains("limite de l’objectif atteinte"));
}

// « un Stop pendant un tour d'objectif le met en pause ; une session rouverte aussi »
#[test]
fn un_stop_pendant_un_tour_d_objectif_le_met_en_pause() {
    let f = goal_fixture(true);
    start(&f, "/goal Une tâche longue", "ask");
    f.settle();
    b(f.client.stop(TaskCall::new(ID))).unwrap();
    let g = goal(&f).unwrap();
    assert_eq!((g.status, g.reason.as_deref()), (GoalStatus::Paused, Some("tour interrompu")));
    control(&f, GoalAction::Resume).unwrap();
    b(f.client.close(TaskCall::new(ID))).unwrap();
    // Fermée, plus rien ne tourne : l'objectif se lit en pause, à reprendre.
    let g = goal(&f).unwrap();
    assert_eq!((g.status, g.reason.as_deref()), (GoalStatus::Paused, Some("session closed: resume to continue")));
    f.call("harness_resume", json!({ "attachments": [], "consigne": "Où en es-tu ?", "taskId": ID, "engine": "claude" })).unwrap();
    let g = goal(&f).unwrap();
    assert_eq!((g.status, g.reason.as_deref()), (GoalStatus::Paused, Some("session rouverte : reprendre pour continuer")));
}

// « la commande d'inser n'écrit que runtime.goal et plan.auto-advance dans flags.json »
#[test]
fn la_commande_d_inser_n_ecrit_que_deux_drapeaux() {
    let f = goal_fixture(false);
    let set = |name: &str, on: Option<bool>| b(f.client.set_flag_file(FlagSet { name: name.into(), on }));
    let first = set("runtime.goal", Some(true)).unwrap();
    assert_eq!((first.changed, first.backup), (true, None));
    assert!(!set("runtime.goal", Some(true)).unwrap().changed);
    let flag = b(f.client.flags()).unwrap().into_iter().find(|f| f.name == "runtime.goal").unwrap();
    assert_eq!((flag.on, flag.next, flag.settable), (false, true, false));
    assert!(!set("plan.auto-advance", None).unwrap().changed);
    assert!(set("web.access", Some(true)).unwrap_err().contains("se règle ailleurs"));
}

// ---------- US29 : définition bornée (`harness_goal_set`) et double hors ligne ----------

fn goal_set(objective: &str, continuations: Option<u32>) -> GoalSet {
    GoalSet {
        task_id: ID.into(),
        objective: objective.into(),
        checks: vec!["cargo test -p inser-agents".into()],
        limits: GoalLimits { continuations, seconds: Some(1_800), tokens: None },
        ..Default::default()
    }
}

fn host_control(host: &mut GoalHost, action: GoalAction) -> Result<GoalState, String> {
    host.control(&GoalControl::new(ID, action))
}

// « la définition applique les limites demandées, les défauts sinon ; refus vide ou déjà ouvert »
#[test]
fn la_definition_applique_les_limites_demandees() {
    let g = define_goal(None, &goal_set(" Rends la CI verte ", Some(2)), "g1", 1_000).unwrap();
    assert_eq!((g.objective.as_str(), g.status, g.continuations, g.created_ms), ("Rends la CI verte", GoalStatus::Active, 0, 1_000));
    assert_eq!(g.limits, GoalStateLimits { continuations: 2, seconds: 1_800, tokens: None });
    assert_eq!(g.checks, ["cargo test -p inser-agents"]);
    let defaults = define_goal(None, &GoalSet { limits: GoalLimits::default(), ..goal_set("x", None) }, "g2", 0).unwrap();
    assert_eq!((defaults.limits.continuations, defaults.limits.seconds), (40, 14_400));
    assert_eq!(define_goal(None, &goal_set("  ", Some(2)), "g3", 0).unwrap_err(), "objectif vide");
    assert!(define_goal(Some(&g), &goal_set("Autre", Some(2)), "g4", 0).unwrap_err().contains("un objectif est déjà en cours (active)"));
    let zero = GoalSet { limits: GoalLimits { seconds: Some(0), ..GoalLimits::default() }, ..goal_set("x", None) };
    assert!(define_goal(None, &zero, "g5", 0).unwrap_err().contains("paramètres invalides"));
    let done = GoalState { status: GoalStatus::Completed, ..g };
    assert!(define_goal(Some(&done), &goal_set("Suivant", Some(1)), "g6", 0).is_ok());
}

// « harness_goal_set du harness simulé : drapeau, champs, refus, aucun message /goal »
#[test]
fn harness_goal_set_du_harness_simule() {
    let options = MockOptions {
        instant: true,
        fixtures: false,
        seed: Some(7),
        flags_file: flags(&[("runtime.goal", true)]),
        ..MockOptions::default()
    };
    let mut s = super::super::state::State::new(&options, None).unwrap();
    s.start(&json!({
        "attachments": [], "consigne": "Corrige le filtre des sessions fermées.", "taskId": ID,
        "repo": "C:/Projets/inser", "engine": "claude", "placement": "worktree", "permissionMode": "auto"
    }))
    .unwrap();
    assert!(s.goal_set(&json!({ "taskId": ID, "objective": "x", "mode": "full" })).unwrap_err().contains("paramètres invalides"));
    let set = serde_json::to_value(goal_set("Rends la CI verte", Some(2))).unwrap();
    let g: GoalState = serde_json::from_value(s.goal_set(&set).unwrap()).unwrap();
    assert_eq!((g.status, g.limits.continuations, g.checks.len()), (GoalStatus::Active, 2, 1));
    let read: GoalState = serde_json::from_value(s.goal_get(ID)).unwrap();
    assert_eq!(read, g);
    assert!(s.goal_set(&set).unwrap_err().contains("un objectif est déjà en cours"));
    // Aucun message `/goal` n'est écrit au nom de l'utilisateur.
    let said: Vec<String> =
        s.task(ID).unwrap().transcript.iter().filter(|e| e.role == Role::User).flat_map(|e| texts(&e.content)).collect();
    assert!(said.iter().all(|t| !t.starts_with("/goal")), "{said:?}");
    let off = MockOptions { flags_file: flags(&[]), ..options };
    let mut s = super::super::state::State::new(&off, None).unwrap();
    assert!(s.goal_set(&set).unwrap_err().contains("runtime.goal"));
}

// « le double : échec puis réussite, borne de deux relances, pause, reprise, réponse perdue »
#[test]
fn le_double_compte_les_relances_et_respecte_la_borne() {
    let mut host = GoalHost::default();
    let g = host.set(&goal_set("Rends la CI verte", Some(2))).unwrap();
    assert_eq!(host.get(ID).unwrap().unwrap(), g);
    // Premier contrôle en échec : une relance ; le second passe : atteint, plus aucune relance.
    assert_eq!(host.end_turn(ID, false, 100), Some(GoalStatus::Active));
    assert_eq!(host.end_turn(ID, true, 100), Some(GoalStatus::Completed));
    assert_eq!(host.end_turn(ID, false, 100), None);
    assert_eq!((host.continuations(ID), host.get(ID).unwrap().unwrap().tokens_used), (1, 200));
    // Plafond : jamais plus de deux relances.
    let mut host = GoalHost::default();
    host.set(&goal_set("Toujours rouge", Some(2))).unwrap();
    let ends: Vec<_> = (0..5).map(|_| host.end_turn(ID, false, 0)).collect();
    assert_eq!(ends, [Some(GoalStatus::Active), Some(GoalStatus::Active), Some(GoalStatus::BudgetLimited), None, None]);
    assert_eq!(host.continuations(ID), 2);
    assert!(host_control(&mut host, GoalAction::Resume).unwrap_err().contains("limite de l’objectif atteinte"));
    assert_eq!(host.continuations(ID), 2);
    // Pause : la fin du tour ne relance pas ; reprise : une relance comptée.
    let mut host = GoalHost::default();
    host.set(&goal_set("Une tâche longue", Some(2))).unwrap();
    host_control(&mut host, GoalAction::Pause).unwrap();
    assert_eq!(host.end_turn(ID, false, 0), None);
    assert_eq!(host.continuations(ID), 0);
    assert_eq!(host_control(&mut host, GoalAction::Resume).unwrap().continuations, 1);
    assert_eq!(host.continuations(ID), 1);
    // Une réponse perdue : l'effet a eu lieu, la relecture le montre.
    let mut host = GoalHost::default();
    host.lose_next_set_reply = true;
    assert!(host.set(&goal_set("Rends la CI verte", Some(2))).is_err());
    assert_eq!(host.get(ID).unwrap().map(|g| g.objective), Some("Rends la CI verte".into()));
    // Option coupée sur ce nouvel hôte.
    let mut host = GoalHost::default();
    host.disabled = true;
    assert!(host.set(&goal_set("x", Some(1))).unwrap_err().contains("runtime.goal"));
}

// « harness_goal_set est servi par le harness simulé et cité dans son inventaire, sans message
// /goal ; drapeau éteint ou session fermée : refus, rien n'est écrit »
#[test]
fn harness_goal_set_servi_et_annonce_par_le_mock() {
    let f = Fixture::new(MockOptions {
        instant: true,
        fixtures: false,
        seed: Some(7),
        flags_file: flags(&[("runtime.goal", true)]),
        steering: Some(Default::default()),
        ..MockOptions::default()
    });
    f.subscribe();
    let methods: Vec<String> = serde_json::from_value(f.call("harness_methods", serde_json::Value::Null).unwrap()).unwrap();
    for m in ["harness_goal_set", "harness_goal_get", "harness_goal_control"] {
        assert!(methods.iter().any(|x| x == m), "{m} : {methods:?}");
    }
    f.start_with(json!({ "taskId": ID, "permissionMode": "auto" })).unwrap();
    f.settle();
    let g = b(f.client.goal_set(goal_set("Rends la CI verte", Some(2)))).unwrap();
    assert_eq!((g.limits.continuations, g.checks.len()), (2, 1));
    f.settle();
    assert_eq!(goal(&f).map(|g| g.id), Some(g.id.clone()));
    assert!(said(&f).iter().all(|t| !t.starts_with("/goal")), "{:?}", said(&f));
    // Un second objectif ouvert est refusé sans effet.
    if goal(&f).is_some_and(|g| matches!(g.status, GoalStatus::Active | GoalStatus::Paused | GoalStatus::Blocked)) {
        assert!(b(f.client.goal_set(goal_set("Autre", Some(1)))).unwrap_err().contains("déjà en cours"));
    }
    let off = goal_fixture(false);
    off.start_with(json!({ "taskId": ID })).unwrap();
    off.settle();
    assert!(b(off.client.goal_set(goal_set("x", Some(1)))).unwrap_err().contains("runtime.goal"));
    assert_eq!(goal(&off), None);
}

// « le double se branche sur le mock par ses trois méthodes, sans autre appel »
#[test]
fn le_double_se_branche_sur_le_mock() {
    let f = goal_fixture(true);
    f.start_with(json!({ "taskId": ID })).unwrap();
    f.settle();
    let host = std::sync::Arc::new(parking_lot::Mutex::new(GoalHost::default()));
    install_goal_host(&f.mock, host.clone());
    let g = b(f.client.goal_set(goal_set("Rends la CI verte", Some(2)))).unwrap();
    assert_eq!(goal(&f), Some(g.clone()));
    assert_eq!(control(&f, GoalAction::Pause).unwrap().status, GoalStatus::Paused);
    assert_eq!(f.mock.calls_to("harness_goal_set"), [serde_json::to_value(goal_set("Rends la CI verte", Some(2))).unwrap()]);
    assert!(f.mock.calls_to("harness_send").is_empty());
    assert_eq!(host.lock().get(ID).unwrap().unwrap().status, GoalStatus::Paused);
}
