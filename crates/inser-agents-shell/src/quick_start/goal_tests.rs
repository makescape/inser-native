//! US29 (DEV-INS-53) : un objectif borné lancé depuis la nouvelle session. Quand l'hôte sait
//! définir l'objectif (`harness_goal_set`), la session démarre sur l'objectif en texte ordinaire,
//! jamais `/goal …`, puis la définition accordée part une seule fois. L'ancien transport garde
//! son message `/goal`. Tout passe par le harness simulé et le double `GoalHost`.

use std::sync::Arc;

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext};
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::harness::mock::goals::install_goal_host;
use inser_agents::harness::mock::{MockHarness, MockOptions};
use inser_agents::harness::{HarnessClient, set_harness_client};
use inser_agents::persist::{Storage, set_storage};
use inser_agents::store::AgentsStore;

const GOAL_METHODS: [&str; 3] = ["harness_goal_set", "harness_goal_get", "harness_goal_control"];

fn settle(cx: &mut TestAppContext, mock: &MockHarness) {
    for _ in 0..6 {
        cx.run_until_parked();
        mock.settle();
    }
    cx.run_until_parked();
}

/// La vraie vue des agents sur la nouvelle session, l'hôte annonçant `methods`.
fn open(cx: &mut TestAppContext, mock: &MockHarness, methods: &[&str]) -> (AnyWindowHandle, Entity<AgentsStore>) {
    let (window, store) = cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
        inser_ui::mode::AppMode::set_agents(cx, true);
        inser_agents_ui::init(cx);
        crate::init(cx);
        let (window, view) = gpui_kit::open_window(Default::default(), cx, |w, cx| cx.new(|cx| crate::AgentsView::new(w, cx))).unwrap();
        (window, view.read(cx).store().clone())
    });
    settle(cx, mock);
    store.update(cx, |s, cx| {
        s.nav_open = false;
        s.context_open = false;
        s.goal_protocol = Some(1);
        s.harness_methods = Some(methods.iter().map(|m| m.to_string()).collect());
        s.new_session(None, cx);
    });
    settle(cx, mock);
    (window, store)
}

/// `/goal` arme la pastille, l'objectif saisi, Entrée : le dialogue de confirmation s'ouvre.
fn ask(cx: &mut TestAppContext, mock: &MockHarness, window: AnyWindowHandle, objective: &str) {
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.input("/goal", cx);
        w.press("enter", cx);
        w.render_frame(cx);
        w.input(objective, cx);
        w.press("enter", cx);
        w.render_frame(cx);
        assert!(w.try_find("goal-confirm-ok").is_some(), "dialogue de confirmation ouvert");
    })
    .unwrap();
    settle(cx, mock);
    assert!(mock.calls_to("harness_start").is_empty(), "rien ne part avant l'accord");
}

fn confirm(cx: &mut TestAppContext, mock: &MockHarness, window: AnyWindowHandle) {
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click("goal-confirm-ok", cx);
    })
    .unwrap();
    settle(cx, mock);
}

#[gpui_kit::test]
fn objectif_borne_depuis_la_nouvelle_session_sans_goal(cx: &mut TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    let host = Arc::default();
    install_goal_host(&mock, Arc::clone(&host));
    let (window, store) = open(cx, &mock, &GOAL_METHODS);
    ask(cx, &mock, window, "Garde la release verte");
    // Les contrôles et limites de l'objectif borné sont proposés avant le départ.
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("goal-field-continuations").is_some(), "formulaire des limites");
    })
    .unwrap();
    confirm(cx, &mock, window);

    let starts = mock.calls_to("harness_start");
    assert_eq!(starts.len(), 1, "{starts:?}");
    assert_eq!(starts[0]["consigne"], "Garde la release verte", "texte ordinaire, jamais « /goal … »");
    let sets = mock.calls_to("harness_goal_set");
    assert_eq!(sets.len(), 1, "{sets:?}");
    assert_eq!(sets[0]["objective"], "Garde la release verte");
    let id = sets[0]["taskId"].as_str().unwrap().to_string();
    assert!(store.read_with(cx, |s, _| s.tasks.contains_key(&id)), "défini sur la session démarrée");
    assert!(store.read_with(cx, |s, _| s.goals_confirmed.contains(&id)), "accord enregistré");
    assert!(mock.calls_to("harness_send").is_empty(), "aucun message `/goal` en plus");

    // Une seconde confirmation (double clic tardif) ne relance rien.
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("goal-confirm-ok").is_none(), "dialogue refermé");
    })
    .unwrap();
    assert_eq!(mock.calls_to("harness_start").len(), 1);
    assert_eq!(mock.calls_to("harness_goal_set").len(), 1);
}

#[gpui_kit::test]
fn ancien_transport_garde_goal_depuis_la_nouvelle_session(cx: &mut TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    let (window, _) = open(cx, &mock, &["harness_goal_get", "harness_goal_control"]);
    ask(cx, &mock, window, "Garde la release verte");
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("goal-field-continuations").is_none(), "pas de formulaire sans harness_goal_set");
    })
    .unwrap();
    confirm(cx, &mock, window);
    let starts = mock.calls_to("harness_start");
    assert_eq!(starts.len(), 1, "{starts:?}");
    assert_eq!(starts[0]["consigne"], "/goal Garde la release verte");
    assert!(mock.calls_to("harness_goal_set").is_empty());
}
