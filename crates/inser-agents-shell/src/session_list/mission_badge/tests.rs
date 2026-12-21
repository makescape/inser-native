//! Raccord 3 de DEV-INS-8 (AC-5.9) : la pastille de mission sur la ligne du coordinateur, posée
//! par une alerte au premier plan, effacée à l'ouverture de sa session, jamais reposée pour le
//! même épisode. Harness simulé instantané et double sans coût, aucun service réel.

use std::collections::HashSet;

use gpui_kit::{AnyWindowHandle, TestAppContext, WindowOptions, test::TestWindowExt as _};
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::harness::mock::mission::operator::MissionDouble;
use inser_agents::harness::mock::{MockHarness, MockOptions};
use inser_agents::harness::{HarnessClient, TaskView, set_harness_client};
use inser_agents::persist::{Storage, set_storage};
use inser_agents::review::missions::operator::{MISSION_DECIDE, MISSION_STATE};
use inser_agents::review::missions::{AlertRoute, Missions};
use inser_agents::store::{HarnessLink, TaskLog};
use inser_core::i18n::{Language, with_language};

use super::super::*;

const COORD: &str = "desk-1795942800000-c0ffee";
const OTHER: &str = "desk-1795942900000-beef00";

fn task(id: &str) -> TaskView {
    serde_json::from_value(serde_json::json!({ "taskId": id, "repo": "C:/Projets/inser", "engine": "codex", "state": "idle" })).unwrap()
}

fn setup(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<AgentsStore>, MissionDouble) {
    let mock = MockHarness::new(MockOptions::instant());
    let double = MissionDouble::new(COORD);
    double.propose_prompt("schema", "Ajoute le champ d'export, sans migration.");
    double.install(&mock);
    let (window, store) = cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
        let store = cx.new(|_| {
            let mut s = AgentsStore::empty();
            s.connected = true;
            s.link = HarnessLink::Ready;
            s.epoch = 1;
            s.rpc_protocol = Some(4);
            s.view = View::Sessions;
            s.harness_methods = Some(HashSet::from([MISSION_STATE.to_string(), MISSION_DECIDE.to_string()]));
            for id in [COORD, OTHER] {
                s.tasks.insert(id.into(), task(id));
                s.logs.insert(id.into(), TaskLog { entries: vec![], delta: None, loaded: true });
            }
            s
        });
        AgentsStore::set_global(cx, store.clone());
        let (window, _) = gpui_kit::open_window(WindowOptions::default(), cx, |w, cx| cx.new(|cx| SessionList::new(w, cx))).unwrap();
        (window, store)
    });
    (window, store, double)
}

fn read_foreground(cx: &mut TestAppContext) {
    let read = cx.update(|cx| Missions::global(cx).update(cx, |m, cx| m.read_board(COORD, AlertRoute::Foreground, cx)));
    cx.run_until_parked();
    drop(read);
}

fn badged(cx: &mut TestAppContext, id: &str) -> bool {
    cx.update(|cx| Missions::global(cx).read(cx).badged(id))
}

fn badge_id(id: &str) -> SharedString {
    SharedString::from(format!("agents-session-mission-badge-{id}"))
}

fn card_id(id: &str) -> SharedString {
    SharedString::from(format!("agents-session-card-{id}"))
}

/// « AC-5.9 : pastille posée sur la session du coordinateur, effacée à son ouverture » (EN, FR)
#[gpui_kit::test]
fn pastille_posee_puis_effacee_a_l_ouverture(cx: &mut TestAppContext) {
    let (window, store, _double) = setup(cx);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find(badge_id(COORD)).is_none(), "aucune alerte : aucune pastille");
    })
    .unwrap();

    // Une révision proposée, lue au premier plan : une alerte, une pastille sur le coordinateur.
    read_foreground(cx);
    assert!(badged(cx, COORD) && !badged(cx, OTHER));
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find(badge_id(COORD)).label(), Some("Mission needs your attention"));
        assert!(w.find(card_id(COORD)).description().is_some_and(|d| d.ends_with("Mission needs your attention")));
        assert!(w.try_find(badge_id(OTHER)).is_none());
        with_language(Language::French, || {
            w.render_frame(cx);
            assert_eq!(w.find(badge_id(COORD)).label(), Some("La mission demande ton attention"));
        });
    })
    .unwrap();

    // Ouvrir une autre session ne l'efface pas.
    store.update(cx, |s, cx| s.open_session(OTHER, false, cx));
    cx.run_until_parked();
    assert!(badged(cx, COORD));

    // Ouvrir la session du coordinateur depuis la liste l'efface.
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click(card_id(COORD), cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert!(!badged(cx, COORD));
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find(badge_id(COORD)).is_none());
        assert!(!w.find(card_id(COORD)).description().unwrap().contains("Mission needs"));
    })
    .unwrap();

    // Le même épisode relu (reconnexion comprise) ne repose pas la pastille.
    store.update(cx, |s, cx| {
        s.epoch = 2;
        cx.notify();
    });
    read_foreground(cx);
    assert!(!badged(cx, COORD), "un épisode, une alerte");
}

/// « AC-5.9 : l'ouverture par un autre chemin (palette, notification) efface aussi la pastille »
#[gpui_kit::test]
fn ouverture_hors_liste_efface_aussi(cx: &mut TestAppContext) {
    let (window, store, double) = setup(cx);
    read_foreground(cx);
    assert!(badged(cx, COORD));
    store.update(cx, |s, cx| s.open_session(COORD, false, cx));
    cx.run_until_parked();
    assert!(!badged(cx, COORD));
    // Un nouvel épisode (question d'un nœud) repose la pastille, une fois la session hors de vue
    // (sous les yeux, elle n'en laisse pas : `alerte_sur_la_session_deja_visible_sans_pastille`).
    store.update(cx, |s, cx| s.open_session(OTHER, false, cx));
    cx.run_until_parked();
    assert!(store.read_with(cx, |s, _| !s.shown_panes().iter().any(|p| p == COORD)));
    double.ask("tests", "q1");
    read_foreground(cx);
    assert!(badged(cx, COORD));
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find(badge_id(COORD)).is_some());
    })
    .unwrap();
}

/// Recette I28-A04 : une alerte qui arrive alors que la session du coordinateur est déjà ouverte
/// et visible ne laisse pas de pastille ; masquée (autre vue), elle la garde.
#[gpui_kit::test]
fn alerte_sur_la_session_deja_visible_sans_pastille(cx: &mut TestAppContext) {
    let (window, store, double) = setup(cx);
    store.update(cx, |s, cx| s.open_session(COORD, false, cx));
    cx.run_until_parked();
    assert!(store.read_with(cx, |s, _| s.view == View::Sessions && s.shown_panes().iter().any(|p| p == COORD)));
    read_foreground(cx);
    assert!(!badged(cx, COORD), "la session est sous les yeux : pas de pastille");
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find(badge_id(COORD)).is_none());
    })
    .unwrap();
    // La même session ouverte mais hors de vue (tableau) : un nouvel épisode pose la pastille.
    store.update(cx, |s, cx| {
        s.view = View::Board;
        cx.notify();
    });
    double.ask("tests", "q1");
    read_foreground(cx);
    assert!(badged(cx, COORD), "session masquée : la pastille reste");
}
