//! US33 · T166 : fixture rendable de l'assemblage vérifié (double strict en mémoire, aucun accès
//! externe) et parcours GPUI : conflit, nouvelle tentative, proposition révisée, accord au
//! clavier, réponse coupée puis copie retrouvée, contrôle, départ du dépendant ; mode manuel des
//! hôtes réels ; anglais puis français. Les captures restent au coordinateur.

use std::sync::Arc;

use gpui_kit::{AnyWindowHandle, AppContext as _, Bounds, TestAppContext, WindowBounds, WindowOptions, size, test::TestWindowExt as _};
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::harness::assembly::AssemblyHost;
use inser_agents::harness::mock::{MockHarness, MockOptions};
use inser_agents::harness::{HarnessClient, set_harness_client};
use inser_agents::persist::{Storage, set_storage};
use inser_agents::review::missions::assembly::double::{Fault, Us33Host};
use inser_agents::review::missions::assembly::{Assemblies, assembly_mission};
use inser_agents::review::open::open_mission;
use inser_agents::store::{AgentsStore, HarnessLink, TaskLog, View};
use inser_core::i18n::{Language, with_language};
use serde_json::json;

use crate::review::mission_tab::MissionTab;

const COORD: &str = "desk-1795950000000-coord";
const CALL: &str = "plan-call";
const TURN: i64 = 1;

/// La fixture : un coordinateur dont le plan `p1` a deux producteurs (Data schema, Export route)
/// et un dépendant (Export tests). `host` : le double d'assemblage branché, `None` pour un hôte
/// réel (mode manuel). Une seule fenêtre de l'onglet Mission, 760 × 3 000.
pub(crate) fn assembly_fixture(cx: &mut TestAppContext, host: Option<Arc<Us33Host>>) -> (AnyWindowHandle, MockHarness) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        crate::init(cx);
        let mock = MockHarness::new(MockOptions::instant());
        mock.set_override("harness_journal", Some(Arc::new(|_, _| Box::pin(async { Ok(json!([
            {"taskId":COORD,"turn":TURN,"seq":1,"tsMs":1,"kind":"plan.declared",
                "payload":{"plan":"p1","toolId":CALL,"nodes":[
                    {"id":"a","title":"Data schema"},
                    {"id":"b","title":"Export route"},
                    {"id":"c","title":"Export tests","after":["a","b"]}
                ]}}
        ])) }))));
        set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
        let store = cx.new(|_| {
            let mut s = AgentsStore::empty();
            s.link = HarnessLink::Ready;
            s.rpc_protocol = Some(4);
            s.panes = vec![COORD.into()];
            s.view = View::Sessions;
            s.tasks.insert(COORD.into(), serde_json::from_value(json!({
                "taskId":COORD,"repo":"/projet","engine":"codex","state":"running"
            })).unwrap());
            let entry = serde_json::from_value(json!({
                "v":1,"seq":1,"turn":TURN,"tsMs":1,"role":"assistant",
                "content":[{"type":"tool_use","id":CALL,"name":"plan_tasks","executor":"harness"}]
            })).unwrap();
            s.logs.insert(COORD.into(), TaskLog { loaded: true, entries: vec![entry], ..Default::default() });
            s
        });
        AgentsStore::set_global(cx, store);
        let assemblies = Assemblies::global(cx);
        assemblies.update(cx, |a, cx| a.set_host(host.map(|h| h as Arc<dyn AssemblyHost>), cx));
        open_mission(COORD, CALL, Some(TURN), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(gpui_kit::px(760.0), gpui_kit::px(3000.0)) })),
            ..Default::default()
        };
        let window = gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| MissionTab::new(COORD, None, window, cx))).unwrap().0;
        (window, mock)
    })
}

/// Le double rattaché à la mission de la fixture.
pub(crate) fn fixture_host(conflict: bool) -> Arc<Us33Host> {
    let host = if conflict { Us33Host::conflicting() } else { Us33Host::compatible() };
    Arc::new(host.for_mission(&assembly_mission(COORD, CALL)))
}

fn render(cx: &mut TestAppContext, window: AnyWindowHandle) {
    cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
}

fn label(cx: &mut TestAppContext, window: AnyWindowHandle, id: impl Into<gpui_kit::ElementId> + Clone) -> String {
    cx.update_window(window, |_, w, _| w.find(id.clone()).label().map(str::to_string)).unwrap().unwrap_or_default()
}

fn present(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) -> bool {
    cx.update_window(window, |_, w, _| w.try_find(id).is_some()).unwrap()
}

fn click(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) {
    cx.update_window(window, |_, w, cx| w.click(id, cx)).unwrap();
    render(cx, window);
}

fn no_assembly_rpc(mock: &MockHarness) {
    let sent: Vec<String> = mock.calls().into_iter().map(|(m, _)| m).collect();
    assert!(!sent.iter().any(|m| m.contains("assembl") || m.contains("budget_pool")), "{sent:?}");
}

// AC-33.1, AC-33.2, AC-33.3 sur le double : conflit, nouvelle tentative, révision, accord au
// clavier, coupure après création, copie retrouvée, contrôle, départ du dépendant ; FR et EN.
#[gpui_kit::test]
fn mission_us33_parcours_complet_sur_double(cx: &mut TestAppContext) {
    let host = fixture_host(true);
    let (window, mock) = assembly_fixture(cx, Some(host.clone()));
    render(cx, window);
    assert_eq!(label(cx, window, "assembly-verified"), "Verified assembly");
    assert_eq!(label(cx, window, "assembly-status"), "Blocked: dependents can’t start");
    assert!(label(cx, window, "assembly-proposal").starts_with("Proposal v1 · digest "));
    assert_eq!(label(cx, window, ("assembly-prereq", 0usize)), "Export tests after Data schema, Export route");
    assert_eq!(label(cx, window, ("assembly-blocker", 0usize)), "Conflict in src/lib.rs at line 2 between a, b.");
    assert_eq!(label(cx, window, ("assembly-limit", 0usize)), "tokens · ≤ 200000 tokens · guaranteed · required");
    assert_eq!(label(cx, window, ("assembly-limit", 1usize)), "cost · unknown ceiling · not guaranteed · optional");
    assert!(label(cx, window, ("assembly-dependent", 0usize)).starts_with("Export tests · blocked: "));
    assert!(!present(cx, window, "assembly-agree"));
    assert_eq!(label(cx, window, "assembly-retry-b"), "Request a new attempt of Export route");

    click(cx, window, "assembly-retry-b");
    assert!(label(cx, window, "assembly-proposal").ends_with("· replaces v1"));
    assert_eq!(label(cx, window, ("assembly-history", 0usize)), "Proposal v1 · obsolete, replaced by v2");
    assert!(label(cx, window, ("assembly-attempt", 1usize)).starts_with("Export route · attempt 1 · succeeded · point "));
    assert!(label(cx, window, ("assembly-attempt", 1usize)).ends_with("previous attempt"));
    assert!(label(cx, window, ("assembly-attempt", 2usize)).ends_with("· retained"));
    assert_eq!(label(cx, window, "assembly-status"), "Review and validate the proposal");
    assert_eq!(label(cx, window, "assembly-agree"), "Validate proposal v2");

    // Accord au clavier : Tab jusqu'au bouton, puis Entrée.
    cx.update_window(window, |_, w, cx| {
        for _ in 0..60 {
            if w.find("assembly-agree").focused() == Some(true) {
                break;
            }
            w.press("tab", cx);
        }
        assert_eq!(w.find("assembly-agree").focused(), Some(true));
        w.press("enter", cx);
    }).unwrap();
    render(cx, window);
    assert_eq!(label(cx, window, "assembly-status"), "Validated: ready to assemble in a review copy");

    host.fault(Fault::LoseAfterCreate);
    click(cx, window, "assembly-assemble");
    assert!(label(cx, window, "assembly-status").starts_with("The host response was lost"));
    assert!(!present(cx, window, "assembly-assemble"), "aucun second assemblage proposé");
    assert_eq!(label(cx, window, "assembly-reconcile"), "Recheck the copy");
    click(cx, window, "assembly-reconcile");
    assert!(label(cx, window, "assembly-copy").contains("found again by reading, not recreated · project unchanged"));
    assert_eq!((host.count("materialize"), host.copies()), (1, 1));
    assert!(label(cx, window, ("assembly-proof", 0usize)).starts_with("Proof · Data schema · attempt 1 · point "));
    assert!(label(cx, window, ("assembly-proof", 1usize)).starts_with("Proof · Export route · attempt 2 · point "));
    assert!(label(cx, window, ("assembly-check", 0usize)).ends_with("not run on the copy"));

    click(cx, window, "assembly-checks");
    assert!(label(cx, window, ("assembly-check", 0usize)).starts_with("tests (cargo test --offline): passed on copy "));
    assert_eq!(label(cx, window, "assembly-status"), "Copy verified: dependents can start on it");
    assert_eq!(label(cx, window, ("assembly-dependent", 0usize)), "Export tests · can start on the verified copy");
    click(cx, window, "assembly-admit-0");
    assert_eq!(label(cx, window, "assembly-status"), "Dependents started on the verified copy");
    assert!(label(cx, window, ("assembly-dependent", 0usize)).starts_with("Export tests · started on the verified copy ("));
    assert_eq!(host.starts().len(), 1);

    cx.update_window(window, |_, w, cx| {
        with_language(Language::French, || {
            w.render_frame(cx);
            assert_eq!(w.find("assembly-verified").label(), Some("Assemblage vérifié"));
            assert_eq!(w.find("assembly-status").label(), Some("Dépendants démarrés sur la copie vérifiée"));
            assert_eq!(w.find(("assembly-history", 0usize)).label(), Some("Proposition v1 · caduque, remplacée par v2"));
            assert!(w.find("assembly-copy").label().unwrap().contains("retrouvée par lecture, non recréée · projet inchangé"));
            assert!(w.find(("assembly-attempt", 1usize)).label().unwrap().ends_with("tentative précédente"));
            assert_eq!(w.find("assembly-refresh").label(), Some("Relire la mission"));
        });
    }).unwrap();
    no_assembly_rpc(&mock);
}

// AC-33.2 : B dépasse une borne après la vérification de la copie. La relecture bloque le
// dépendant, montre le blocage et propose la nouvelle tentative de B ; FR et EN.
#[gpui_kit::test]
fn mission_us33_borne_apres_verification_bloque_le_dependant(cx: &mut TestAppContext) {
    use inser_agents::harness::assembly::AttemptOutcome;
    let host = fixture_host(false);
    let (window, mock) = assembly_fixture(cx, Some(host.clone()));
    render(cx, window);
    click(cx, window, "assembly-agree");
    click(cx, window, "assembly-assemble");
    click(cx, window, "assembly-checks");
    assert_eq!(label(cx, window, "assembly-status"), "Copy verified: dependents can start on it");
    assert!(present(cx, window, "assembly-admit-0"));

    host.set_outcome("b", AttemptOutcome::OverLimit { limit: "tokens".into() });
    click(cx, window, "assembly-refresh");
    assert_eq!(label(cx, window, "assembly-status"), "Blocked: dependents can’t start");
    assert_eq!(label(cx, window, ("assembly-blocker", 0usize)), "b attempt 1 limit reached: tokens.");
    assert!(label(cx, window, ("assembly-dependent", 0usize)).starts_with("Export tests · blocked: "));
    assert!(!present(cx, window, "assembly-admit-0"), "aucun départ proposé");
    assert_eq!(label(cx, window, "assembly-retry-b"), "Request a new attempt of Export route");
    assert!(host.starts().is_empty());
    cx.update_window(window, |_, w, cx| {
        with_language(Language::French, || {
            w.render_frame(cx);
            assert_eq!(w.find("assembly-status").label(), Some("Bloquée : les dépendants ne peuvent pas démarrer"));
            assert_eq!(w.find(("assembly-blocker", 0usize)).label(), Some("b tentative 1 borne atteinte : tokens."));
            assert_eq!(w.find("assembly-retry-b").label(), Some("Demander une nouvelle tentative de Export route"));
        });
    }).unwrap();

    host.plan_retry("b", AttemptOutcome::Succeeded, inser_agents::review::missions::assembly::double::compatible_route());
    click(cx, window, "assembly-retry-b");
    assert!(label(cx, window, "assembly-proposal").ends_with("· replaces v1"));
    assert_eq!(label(cx, window, "assembly-status"), "Review and validate the proposal");
    assert!(label(cx, window, ("assembly-check", 0usize)).contains("obsolete, proved copy "));
    no_assembly_rpc(&mock);
}

// AC-33.3 : hôte réel (aucun hôte capable) : mode manuel explicite, aucun bouton d'assemblage,
// aucun appel ; FR et EN.
#[gpui_kit::test]
fn mission_us33_hote_reel_mode_manuel(cx: &mut TestAppContext) {
    let (window, mock) = assembly_fixture(cx, None);
    render(cx, window);
    assert_eq!(label(cx, window, "assembly-status"), "Manual mode");
    assert!(label(cx, window, ("assembly-manual-line", 0usize)).contains("Nothing was sent"));
    assert_eq!(label(cx, window, ("assembly-manual-line", 4usize)), "4. Start the dependent step only on the checked copy.");
    assert_eq!(label(cx, window, ("assembly-manual-node", 0usize)), "Data schema · no accepted checkpoint yet");
    assert_eq!(label(cx, window, ("assembly-manual-node", 1usize)), "Export route · no accepted checkpoint yet");
    for id in ["assembly-agree", "assembly-assemble", "assembly-reconcile", "assembly-checks", "assembly-refresh", "assembly-propose"] {
        assert!(!present(cx, window, id), "{id}");
    }
    cx.update_window(window, |_, w, cx| {
        with_language(Language::French, || {
            w.render_frame(cx);
            assert_eq!(w.find("assembly-status").label(), Some("Mode manuel"));
            assert!(w.find(("assembly-manual-line", 0usize)).label().unwrap().contains("Rien n’a été envoyé"));
        });
    }).unwrap();
    no_assembly_rpc(&mock);
}
