//! DEV-INS-25 : chaque ligne du fil a ses propres identifiants. Une consigne reçue (US01) entre
//! au transcript comme un second message de l'utilisateur dans le même tour ; « Modifier depuis
//! ici » (US06) nomme son bouton `variant-edit-<tour>`, et la liste du fil ne donnait pas
//! d'identifiant à ses lignes : deux boutons au même chemin GPUI, donc au même nœud
//! d'accessibilité (`accesskit::NodeId` = hachage du `GlobalElementId`), et l'arrêt de
//! l'application dans `A11yNodeBuilder::can_push` en build debug.
//!
//! L'arbre d'accessibilité ne s'active pas dans une fenêtre de test (la plateforme de test
//! n'appelle jamais l'activation d'AccessKit). Le test vérifie donc ce dont le nœud dérive : le
//! registre de test, indexé par `GlobalElementId`, garde une entrée par chemin distinct ; deux
//! boutons au même chemin n'y font qu'une entrée.
//!
//! Harness simulé (`MockHarness`, guidage activé), moteur simulé, aucun processus réel, anglais.

use super::*;
use gpui_kit::{AnyWindowHandle, Bounds, TestAppContext, WindowBounds, WindowOptions, size, test::TestWindowExt as _};
use inser_agents::compose::drafts::{Draft, DraftsStore};
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::harness::mock::{MockHarness, MockOptions, MockSteering, SteerReply};
use inser_agents::harness::{HarnessClient, Placement, set_harness_client};
use inser_agents::persist::{Storage, set_storage};
use inser_agents::store::{ComposedMessage, NewTask, SteerOutcome, SteerPhase, TurnChoice};

const GUIDE: &str = "keep the public API";

fn message(text: &str) -> ComposedMessage {
    ComposedMessage { text: text.into(), files: vec![], mode: None, choice: TurnChoice::default() }
}

fn settle(cx: &mut TestAppContext, mock: &MockHarness) {
    for _ in 0..20 {
        cx.run_until_parked();
        cx.executor().advance_clock(std::time::Duration::from_millis(5));
        cx.run_until_parked();
        mock.settle();
        cx.run_until_parked();
    }
}

/// Une session Codex dont le tour 2 travaille, « B en file » en attente si `queued`, le brouillon
/// `GUIDE`, et son fil ouvert dans une fenêtre assez haute pour rendre toutes ses lignes.
async fn running_turn_2(cx: &mut TestAppContext, reply: SteerReply, queued: bool) -> (AnyWindowHandle, Entity<AgentsStore>, MockHarness, String) {
    let mock = MockHarness::new(MockOptions {
        seed: Some(7),
        steering: Some(MockSteering { reply, ..MockSteering::default() }),
        ..MockOptions::instant()
    });
    let store = cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
        crate::init(cx);
        let store = cx.new(|_| {
            let mut s = AgentsStore::empty();
            s.link_retry_ms = 0;
            s.setup_poll_ms = 1;
            s.liveness_ms = None;
            s
        });
        AgentsStore::set_global(cx, store.clone());
        store
    });
    let connect = store.update(cx, |s, cx| s.connect(cx));
    cx.run_until_parked();
    connect.await;
    cx.run_until_parked();
    let task = NewTask {
        repo: Some("/p/inser".into()),
        engine: "codex".into(),
        placement: Some(Placement::Worktree),
        mode: Some(inser_agents::harness::PermissionMode::Auto),
        consigne: "Turn one.".into(),
        ..Default::default()
    };
    let started = store.update(cx, |s, cx| s.start_task(task, cx));
    cx.run_until_parked();
    let id = started.await.expect("session démarrée");
    settle(cx, &mock);
    assert!(store.update(cx, |s, cx| s.queue_message(&id, message("Turn two."), cx)));
    cx.run_until_parked();
    assert_eq!(store.read_with(cx, |s, _| s.visible_turn(&id)), Some(2), "le tour 2 travaille");
    if queued {
        assert!(store.update(cx, |s, cx| s.queue_message(&id, message("B queued"), cx)));
        cx.run_until_parked();
    }
    cx.update(|cx| DraftsStore::global(cx).update(cx, |d, cx| d.set_draft(&id, Draft::text(GUIDE), cx)));
    let window = cx.update(|cx| {
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(900.0), px(1400.0)) })),
            ..Default::default()
        };
        let view_id = id.clone();
        gpui_kit::open_window(options, cx, move |w, cx| cx.new(|cx| crate::thread::view::ThreadView::new(view_id, w, cx)))
            .unwrap()
            .0
    });
    cx.run_until_parked();
    (window, store, mock, id)
}

/// Clique « Guide turn 2 » et rend le fil après l'accusé (ou la réponse perdue).
fn guide(cx: &mut TestAppContext, window: AnyWindowHandle) {
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("steer-guide").label(), Some("Guide turn 2"));
        w.click("steer-guide", cx);
    }).unwrap();
    cx.run_until_parked();
}

/// Les messages de l'utilisateur rendus, et les chemins distincts de leurs « Modifier depuis
/// ici » du tour 2.
fn user_rows_and_edit_paths(cx: &mut TestAppContext, window: AnyWindowHandle) -> (usize, Vec<Vec<ElementId>>) {
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        let users = gpui_kit::base::test_support::snapshots(w)
            .into_iter()
            .filter(|s| s.path().last().is_some_and(|id| matches!(id, ElementId::Name(n) if n.starts_with("user-msg-"))))
            .count();
        let paths = w.find_all("variant-edit-2").into_iter().map(|s| s.path().to_vec()).collect();
        (users, paths)
    }).unwrap()
}

fn assert_two_distinct_edit_buttons(cx: &mut TestAppContext, window: AnyWindowHandle, case: &str) {
    let (users, paths) = user_rows_and_edit_paths(cx, window);
    assert_eq!(users, 3, "{case} : « Turn one. », « Turn two. » et la consigne sont au fil");
    assert_eq!(paths.len(), 2, "{case} : deux messages du tour 2, deux boutons à des chemins distincts ; chemins vus : {paths:?}");
    assert_ne!(paths[0], paths[1], "{case}");
}

// Parcours nominal (V01, bt2) : l'accusé dit « Turn 2 received », le tour reste actif, et les
// deux messages du tour 2 gardent chacun leur bouton, à des chemins distincts.
#[gpui_kit::test]
async fn consigne_recue_chaque_message_du_tour_a_son_bouton(cx: &mut TestAppContext) {
    let (window, store, mock, id) = running_turn_2(cx, SteerReply::Natural, false).await;
    guide(cx, window);
    assert_eq!(mock.steered().len(), 1, "une seule consigne reçue");
    assert_eq!(store.read_with(cx, |s, _| s.steer_notice(&id).map(|n| n.outcome)), Some(SteerOutcome::Received));
    assert_eq!(store.read_with(cx, |s, _| s.visible_turn(&id)), Some(2), "le tour 2 reste actif");
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.find("steer-headline").label().unwrap().contains("Turn 2 received"));
    }).unwrap();
    assert_two_distinct_edit_buttons(cx, window, "nominal");
    // Toute ligne de la liste est nommée : ce qu'elle rend (cartes, bandeaux, boutons de
    // message) ne peut plus partager son chemin avec la ligne voisine.
    let unscoped: Vec<Vec<ElementId>> = cx.update_window(window, |_, w, _| {
        gpui_kit::base::test_support::snapshots(w)
            .into_iter()
            .map(|s| s.path().to_vec())
            .filter_map(|path| {
                let at = path.iter().position(|id| *id == ElementId::Name("thread-timeline".into()))?;
                let next = path.get(at + 1..)?.iter().find(|id| !matches!(id, ElementId::Name(n) if n.contains("::")))?;
                let outside_list = matches!(next, ElementId::Name(n) if n == "scroll-to-end" || n == "thread-reveal-status");
                let scoped = matches!(next, ElementId::Name(n) if n.starts_with("timeline-"));
                (!outside_list && !scoped).then_some(path)
            })
            .collect()
    }).unwrap();
    assert!(unscoped.is_empty(), "éléments du fil sans ligne nommée : {unscoped:?}");
}

// File non vide : « B queued » attend ; la consigne arrive, B garde sa place (« Queue · 1 »).
#[gpui_kit::test]
async fn consigne_recue_file_non_vide(cx: &mut TestAppContext) {
    let (window, store, mock, id) = running_turn_2(cx, SteerReply::Natural, true).await;
    guide(cx, window);
    assert_eq!(mock.steered().len(), 1);
    assert_eq!(store.read_with(cx, |s, _| s.steer_notice(&id).map(|n| n.outcome)), Some(SteerOutcome::Received));
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("queue-title").label(), Some("Queue · 1"));
    }).unwrap();
    assert_two_distinct_edit_buttons(cx, window, "file non vide");
}

// Réponse perdue : la consigne est reçue par le moteur, la barre la laisse « à vérifier », et le
// second message du tour 2 n'écrase pas le premier.
#[gpui_kit::test]
async fn reponse_perdue_le_message_recu_a_son_bouton(cx: &mut TestAppContext) {
    let (window, store, mock, id) = running_turn_2(cx, SteerReply::Lost, true).await;
    guide(cx, window);
    assert_eq!(mock.steered().len(), 1);
    assert_eq!(store.read_with(cx, |s, _| s.steering.intents.get(&id).map(|i| i.phase)), Some(SteerPhase::Unverified));
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.find("steer-headline").label().unwrap().contains("to verify"));
    }).unwrap();
    assert_two_distinct_edit_buttons(cx, window, "réponse perdue");
}
