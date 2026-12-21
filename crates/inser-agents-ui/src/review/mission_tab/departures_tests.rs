//! US28 · T144 : fixture rendable du plan à trois étapes (double typé, aucun accès externe) et
//! parcours GPUI : tableau des départs, pause visible dans une seconde fenêtre, accord distinct
//! de l'arrêt (« Annuler » n'envoie rien), FR et EN. Les captures restent au coordinateur.

use gpui_kit::{AnyWindowHandle, AppContext as _, Bounds, TestAppContext, WindowBounds, WindowOptions, size, test::TestWindowExt as _};
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::harness::mock::mission::departures::{CALL, DepartureDouble, TURN};
use inser_agents::harness::mock::{MockHarness, MockOptions};
use inser_agents::harness::{HarnessClient, PermissionMode, Placement, set_harness_client};
use inser_agents::persist::{Storage, set_storage};
use inser_agents::review::open::open_mission;
use inser_agents::store::{AgentsStore, HarnessLink, TaskLog, View};
use inser_core::i18n::{Language, with_language};
use serde_json::json;

use super::MissionTab;

const COORD: &str = "desk-1795950000000-coord";

/// La fixture : un coordinateur en cours dont le plan `p1` a trois étapes (A tourne, B dépend
/// de A, C attend la seule place), servi par le double typé ; `windows` fenêtres de l'onglet
/// Mission sur ce coordinateur. Rien ne part sans `double.admit()`.
pub(crate) fn departures_fixture(cx: &mut TestAppContext, windows: usize) -> (Vec<AnyWindowHandle>, MockHarness, DepartureDouble) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        crate::init(cx);
        let mock = MockHarness::new(MockOptions::instant());
        let double = DepartureDouble::three_steps(COORD);
        double.install(&mock);
        set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
        let store = cx.new(|_| {
            let mut s = AgentsStore::empty();
            s.link = HarnessLink::Ready;
            s.rpc_protocol = Some(4);
            s.workers_protocol = Some(1);
            s.plan_control_protocol = Some(1);
            s.panes = vec![COORD.into()];
            s.view = View::Sessions;
            s.tasks.insert(COORD.into(), serde_json::from_value(json!({
                "taskId":COORD,"repo":"/projet","engine":"codex","state":"running"
            })).unwrap());
            let meta = s.meta.entry(COORD.into()).or_default();
            meta.placement = Some(Placement::Worktree);
            meta.mode = Some(PermissionMode::Auto);
            let entry = serde_json::from_value(json!({
                "v":1,"seq":1,"turn":TURN,"tsMs":1,"role":"assistant",
                "content":[{"type":"tool_use","id":CALL,"name":"plan_tasks","executor":"harness"}]
            })).unwrap();
            s.logs.insert(COORD.into(), TaskLog { loaded: true, entries: vec![entry], ..Default::default() });
            s
        });
        AgentsStore::set_global(cx, store);
        open_mission(COORD, CALL, Some(TURN), cx);
        let handles = (0..windows)
            .map(|_| {
                let options = WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(gpui_kit::px(760.0), gpui_kit::px(2400.0)) })),
                    ..Default::default()
                };
                gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| MissionTab::new(COORD, None, window, cx))).unwrap().0
            })
            .collect();
        (handles, mock, double)
    })
}

fn render(cx: &mut TestAppContext, windows: &[AnyWindowHandle]) {
    for window in windows {
        cx.update_window(*window, |_, w, cx| w.render_frame(cx)).unwrap();
    }
    cx.run_until_parked();
    for window in windows {
        cx.update_window(*window, |_, w, cx| w.render_frame(cx)).unwrap();
    }
}

fn label(cx: &mut TestAppContext, window: AnyWindowHandle, id: impl Into<gpui_kit::ElementId> + Clone) -> String {
    cx.update_window(window, |_, w, _| w.find(id.clone()).label().map(str::to_string)).unwrap().unwrap_or_default()
}

// AC-28.1, FR-028 : tableau des départs ; la pause demandée dans une fenêtre se lit dans l'autre ;
// zéro départ pendant la pause ; libellés en anglais puis en français.
#[gpui_kit::test]
fn mission_rpc4_us28_tableau_et_pause_visible_depuis_une_autre_fenetre(cx: &mut TestAppContext) {
    let (windows, mock, double) = departures_fixture(cx, 2);
    render(cx, &windows);
    let (one, two) = (windows[0], windows[1]);
    assert!(label(cx, one, ("mission-departure", 0usize)).starts_with("Data schema · Started · Running · codex"));
    assert_eq!(label(cx, one, ("mission-departure-attempt", 0usize)), format!("Worker {COORD}-w1 (attempt number not reported by the host)"));
    assert_eq!(label(cx, one, ("mission-departure-worktree", 0usize)), format!("Worktree worktrees/{COORD}-w1"));
    assert_eq!(label(cx, one, ("mission-departure-point", 0usize)), "No last point reported by the host");
    assert_eq!(label(cx, one, ("mission-departure-wait", 1usize)), "Waiting for Data schema");
    assert_eq!(label(cx, one, ("mission-departure-after", 1usize)), "After Data schema (pending)");
    assert_eq!(label(cx, one, ("mission-departure-session", 1usize)), "Session: No worker session");
    assert_eq!(label(cx, one, ("mission-departure-wait", 2usize)), "Held by the host: No free worker slot.");
    assert_eq!(label(cx, one, "mission-plan-control"), "Pause");
    assert_eq!(label(cx, one, "mission-plan-stop"), "Stop plan…");

    cx.update_window(one, |_, w, cx| w.click("mission-plan-control", cx)).unwrap();
    cx.run_until_parked();
    assert_eq!(mock.calls_to("harness_plan_control"), [json!({"taskId": COORD, "action": "pause"})]);
    assert!(double.admit().is_empty(), "aucun départ pendant la pause");
    // L'autre fenêtre lit le même état, sans nouvelle commande.
    cx.update_window(two, |_, w, cx| w.render_frame(cx)).unwrap();
    assert_eq!(label(cx, two, "mission-plan-status"), "Launches paused");
    assert_eq!(label(cx, two, ("mission-departure-wait", 2usize)), "Departures paused");
    assert!(label(cx, two, ("mission-departure", 0usize)).contains("Running"), "A reste suivie");
    assert!(label(cx, two, "mission-command-outcome").contains("Running workers continue"));
    assert_eq!(label(cx, two, "mission-plan-control"), "Resume");

    cx.update_window(two, |_, w, cx| {
        with_language(Language::French, || {
            w.render_frame(cx);
            assert_eq!(w.find(("mission-departure-wait", 2usize)).label(), Some("Départs en pause"));
            assert_eq!(w.find(("mission-departure-after", 1usize)).label(), Some("Après Data schema (en attente)"));
            assert_eq!(w.find("mission-plan-stop").label(), Some("Arrêter le plan…"));
            assert!(w.find("mission-command-outcome").label().unwrap().contains("Les travailleurs en cours continuent"));
        });
    }).unwrap();
    assert_eq!(mock.calls_to("harness_plan_control").len(), 1);
    assert_eq!(double.spawned(), ["a"]);
}

// SC-028 : l'arrêt demande un accord distinct qui détaille les interruptions ; « Annuler »
// n'envoie rien ; confirmé, il part une fois et l'issue se lit.
#[gpui_kit::test]
fn mission_rpc4_us28_arret_accord_distinct_annuler_puis_confirmer(cx: &mut TestAppContext) {
    let (windows, mock, double) = departures_fixture(cx, 1);
    let window = windows[0];
    render(cx, &windows);
    cx.update_window(window, |_, w, cx| {
        assert!(w.try_find("mission-stop-confirm").is_none());
        w.click("mission-plan-stop", cx);
        w.render_frame(cx);
        assert_eq!(w.find("mission-stop-confirm").label(), Some("Stop plan p1?"));
        assert_eq!(w.find(("mission-stop-scope", 0usize)).label(), Some("The coordinator’s current turn may be interrupted."));
        assert_eq!(w.find(("mission-stop-scope", 1usize)).label(), Some("Latest observed turn: 1."));
        assert!(w.find(("mission-stop-scope", 2usize)).label().unwrap().contains("whole session"));
        assert!(w.find(("mission-stop-scope", 3usize)).label().unwrap().starts_with("Running workers that may be interrupted: Data schema"));
        assert_eq!(w.find(("mission-stop-scope", 4usize)).label(), Some("Steps with no confirmed start: Export route, Export tests."));
        assert_eq!(w.find("mission-stop-confirm-button").label(), Some("Stop plan and workers"));
        with_language(Language::French, || {
            w.render_frame(cx);
            assert_eq!(w.find(("mission-stop-scope", 0usize)).label(), Some("Le tour en cours du coordinateur peut être interrompu."));
            assert_eq!(w.find("mission-stop-cancel").label(), Some("Annuler"));
        });
        w.render_frame(cx);
        w.click("mission-stop-cancel", cx);
        w.render_frame(cx);
        assert!(w.try_find("mission-stop-confirm").is_none());
    }).unwrap();
    cx.run_until_parked();
    assert!(mock.calls_to("harness_plan_control").is_empty(), "annuler n'envoie rien");

    cx.update_window(window, |_, w, cx| {
        w.click("mission-plan-stop", cx);
        w.render_frame(cx);
        w.click("mission-stop-confirm-button", cx);
    }).unwrap();
    cx.run_until_parked();
    render(cx, &windows);
    assert_eq!(mock.calls_to("harness_plan_control"), [json!({"taskId": COORD, "action": "stop"})]);
    assert!(!double.coordinator_running());
    assert_eq!(double.worker_state("a").as_deref(), Some("interrupted"));
    assert!(label(cx, window, "mission-command-outcome").starts_with("Stop acknowledged."));
    assert!(double.admit().is_empty());
}
