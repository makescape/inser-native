//! US23 · T117 : la vue d'aperçu montée dans une fenêtre de test GPUI, sur le contrat natif et le
//! double synthétique d'`inser_agents::review::preview::double`. Aucun navigateur, processus,
//! socket ni réseau ; l'ouverture externe est enregistrée, jamais exécutée ; le presse-papiers est
//! celui, simulé, de la plateforme de test.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, Bounds, TestAppContext, WindowBounds, WindowOptions, point, size};
use inser_agents::review::preview::double::{FakeControl, FakeEngine, frame_marker};
use inser_agents::review::preview::{open_verified, set_external_opener, set_preview_host};
use inser_core::backend::preview::{EngineCapabilities, EngineCommand, EngineEvent, NavigationCause, PreviewHost};
use inser_core::i18n::{Language, with_language};
use inser_core::session_panel::servers::{ProcessIdentity, VerifiedLink};
use inser_core::{Core, Paths};

use super::*;

struct Env {
    _dir: tempfile::TempDir,
    _core: Arc<Core>,
    host: Arc<PreviewHost>,
    engine: FakeControl,
    opened: Rc<RefCell<Vec<String>>>,
}

fn setup(cx: &mut TestAppContext, with_host: bool) -> Env {
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let core = Arc::new(
        Core::new(Paths { data_dir: Some(dir.path().join("roaming")), local_data_dir: Some(dir.path().join("local")) }).unwrap(),
    );
    let (engine, control) = FakeEngine::new(EngineCapabilities::full("fake"));
    let host = Arc::new(PreviewHost::new(Ok(Arc::new(engine)), dir.path().join("profiles")));
    let opened: Rc<RefCell<Vec<String>>> = Rc::default();
    cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        cx.set_global(inser_ui::core::CoreHandle(core.clone()));
        inser_agents::review::tabs::ReviewTabs::init(cx);
        set_preview_host(cx, with_host.then(|| host.clone()));
        let record = opened.clone();
        set_external_opener(cx, Rc::new(move |url: &str, _: &mut App| record.borrow_mut().push(url.to_string())));
    });
    Env { _dir: dir, _core: core, host, engine: control, opened }
}

fn link(task: &str, port: u16) -> VerifiedLink {
    VerifiedLink {
        url: format!("http://127.0.0.1:{port}/"),
        mode: LinkMode::Verified,
        task_id: task.into(),
        process: Some(ProcessIdentity { pid: u32::from(port), started: 1 }),
        checked_at_ms: inser_agents::now_ms(),
    }
}

#[gpui_kit::test]
fn us79_releve_fidele_et_nouvelle_image_en_preparation(cx: &mut TestAppContext) {
    let _env = setup(cx, true);
    let id = cx.update(|cx| open_verified(cx, "desk-a", link("desk-a", 3000)));
    let (window, pane) = mount(cx, id, "desk-a");
    settle(cx, window, "ancienne vue peinte", |cx| {
        live(cx, id) && snap(cx, id).unwrap().viewport.width < 640
            && pane.read_with(cx, |p, _| p.painted.is_some() && p.decoding.is_none() && p.ready.is_none())
    });
    // Retenir le décodage de la nouvelle vue durant la mesure de la précédente.
    pane.update(cx, |p, _| p.decoding = Some(Task::ready(())));
    cx.simulate_window_resize(window, size(px(520.0), px(415.0)));
    settle(cx, window, "nouvelle vue reçue", |cx| live(cx, id) && snap(cx, id).unwrap().viewport.width <= 520);
    assert_eq!(label_of(cx, window, "preview-frame"), "Frozen image of the page");
    let status = label_of(cx, window, "preview-status");
    assert!(status.starts_with("Updating image… · "), "{status}");
    assert!(!has(cx, window, "preview-frozen") && !has(cx, window, "preview-resume"));
    pane.update(cx, |p, _| p.decoding = None);
    settle(cx, window, "nouvelle vue peinte", |cx| label_of(cx, window, "preview-status").starts_with("Live · "));
}

#[gpui_kit::test]
fn us79_serveur_remplace_sans_saisie_ni_reprise_de_l_ancien_lien(cx: &mut TestAppContext) {
    use inser_core::session_panel::servers::{Observation, Ownership, Protocol, Provenance, Survey};
    let env = setup(cx, true);
    let id = cx.update(|cx| open_verified(cx, "desk-a", link("desk-a", 3000)));
    let (window, pane) = mount(cx, id, "desk-a");
    settle(cx, window, "page en direct", |cx| live(cx, id));
    on(cx, window, |w, cx| w.click_at("preview-surface", point(px(21.0), px(31.0)), cx));
    settle(cx, window, "champ actif", |cx| label_of(cx, window, "preview-status").contains("typing in"));
    let now = inser_agents::now_ms();
    let mut survey = Survey {
        host: "local".into(), task_id: "desk-a".into(), taken_at_ms: now,
        servers: Vec::new(), doubtful: Vec::new(), unreadable: 0,
    };
    cx.update(|cx| PreviewTabs::global(cx).update(cx, |p, cx| p.survey_seen(&survey, cx)));
    settle(cx, window, "absence temporaire", |cx| has(cx, window, "preview-frozen"));
    assert!(has(cx, window, "preview-resume"));
    on(cx, window, |w, cx| w.click("preview-resume", cx));
    settle(cx, window, "retour du même serveur", |cx| live(cx, id));
    assert!(label_of(cx, window, "preview-status").contains("verified link"));
    survey.servers.push(Observation {
        host: "local".into(), root: "/synth".into(),
        process: ProcessIdentity { pid: 3000, started: 2 },
        name: "bun".into(), address: "127.0.0.1".into(), port: 3000,
        protocol: Protocol::Unknown, provenance: Provenance::OwnFolder,
        ownership: Ownership::Observed, url: Some("http://127.0.0.1:3000".into()), observed_at_ms: now,
    });
    cx.update(|cx| PreviewTabs::global(cx).update(cx, |p, cx| p.survey_seen(&survey, cx)));
    settle(cx, window, "processus remplacé", |cx| has(cx, window, "preview-frozen"));
    on(cx, window, |w, cx| w.click_at("preview-surface", point(px(40.0), px(230.0)), cx));
    render(cx, window);
    let status = label_of(cx, window, "preview-status");
    assert!(!status.contains("verified link"), "{status}");
    assert!(!status.contains("typing in"), "{status}");
    assert!(!has(cx, window, "preview-notice"));
    assert!(!has(cx, window, "preview-resume"));
    assert!(has(cx, window, "preview-frame"));
    on(cx, window, |w, _| {
        assert_eq!(w.find("preview-external").disabled(), Some(true));
        assert_eq!(w.find("preview-reload").disabled(), Some(true));
    });
    assert!(label_of(cx, window, "preview-frozen").contains("server or its terminal changed"));
    with_language(Language::French, || {
        render(cx, window);
        assert!(label_of(cx, window, "preview-status").contains("lien invalide"));
        assert!(label_of(cx, window, "preview-frozen").contains("fiche de session"));
    });

    // Sans fiche montée dans cette fenêtre, aucun bouton inopérant. La cible
    // locale devient disponible seulement quand elle a mesuré la bonne session.
    assert!(!has(cx, window, "preview-server-card"));
    let clicks = Rc::new(Cell::new(0));
    let count = clicks.clone();
    let (panel, _owner) = on(cx, window, |w, cx| {
        inser_agents::persist::set_storage(cx, inser_agents::persist::Storage::memory());
        let panel = inser_agents::review::panel::SessionPanel::secondary(cx);
        panel.update(cx, |p, cx| p.set_inline("desk-b", true, cx));
        let owner = cx.new(|cx| bind_server_panel(w, &panel, cx, move |_: &mut (), task, _, _| {
            assert_eq!(task, "desk-a");
            count.set(count.get() + 1);
        }));
        (panel, owner)
    });
    assert!(!has(cx, window, "preview-server-card"));
    panel.update(cx, |p, cx| p.set_inline("desk-a", true, cx));
    assert!(has(cx, window, "preview-server-card"));
    on(cx, window, |w, cx| w.click("preview-server-card", cx));
    assert_eq!(clicks.get(), 1);
    on(cx, window, |w, cx| w.focus(&pane.read(cx).surface.clone(), cx));
    tab_action(cx, window, "tab", "preview-server-card");
    on(cx, window, |w, cx| w.press("enter", cx));
    assert_eq!(clicks.get(), 2);
    assert!(has(cx, window, "preview-frozen") && !has(cx, window, "preview-resume"));
    assert!(env.opened.borrow().is_empty());
}

fn options() -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(640.0), px(480.0)) })),
        ..Default::default()
    }
}

fn mount(cx: &mut TestAppContext, id: u64, task: &'static str) -> (AnyWindowHandle, Entity<PreviewPane>) {
    cx.update(|cx| gpui_kit::open_window(options(), cx, |window, cx| cx.new(|cx| PreviewPane::new(id, task, window, cx))).unwrap())
}

fn render(cx: &mut TestAppContext, window: AnyWindowHandle) {
    cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
    cx.run_until_parked();
}

/// Rend et attend un état publié par le runtime de `Core` (autre fil), borné à
/// [`crate::test_wait::PATIENCE`].
fn settle(cx: &mut TestAppContext, window: AnyWindowHandle, what: &str, mut done: impl FnMut(&mut TestAppContext) -> bool) {
    let reached = crate::test_wait::until(Duration::from_millis(10), || {
        render(cx, window);
        cx.executor().advance_clock(Duration::from_millis(50));
        render(cx, window);
        done(cx)
    });
    assert!(reached, "délai dépassé : {what}");
}

fn snap(cx: &mut TestAppContext, id: u64) -> Option<TabSnapshot> {
    cx.update(|cx| PreviewTabs::global(cx).read(cx).entry(id).and_then(|e| e.snapshot().cloned()))
}

fn live(cx: &mut TestAppContext, id: u64) -> bool {
    snap(cx, id).is_some_and(|s| s.status == PreviewStatus::Live && !s.frame_is_stale)
}

fn marker(cx: &mut TestAppContext, id: u64) -> String {
    snap(cx, id).and_then(|s| s.frame).and_then(|f| frame_marker(&f.png)).unwrap_or_default()
}

/// Rend la fenêtre puis agit dessus dans la même image (les éléments y sont enregistrés).
fn on<R>(cx: &mut TestAppContext, window: AnyWindowHandle, f: impl FnOnce(&mut Window, &mut App) -> R) -> R {
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        f(w, cx)
    })
    .unwrap()
}

fn has(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) -> bool {
    on(cx, window, |w, _| w.try_find(id).is_some())
}

fn label_of(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) -> String {
    on(cx, window, |w, _| w.find(id).label().map(str::to_string).unwrap_or_default())
}

fn secondary(key: &str) -> String {
    inser_ui::keys::keystrokes_for(key, cfg!(target_os = "macos"))
}

/// T117 · AC-23.1 : la page reste interactive dans le panneau. Taille mesurée, clic ramené aux
/// pixels CSS, texte validé, touches, molette, barre d'adresse et retour clavier, historique,
/// copie de l'adresse, sélecteurs accessibles.
#[gpui_kit::test]
fn us23_surface_interactive_barre_et_clavier(cx: &mut TestAppContext) {
    let env = setup(cx, true);
    let id = cx.update(|cx| open_verified(cx, "desk-a", link("desk-a", 3000)));
    let (window, pane) = mount(cx, id, "desk-a");
    settle(cx, window, "en direct", |cx| live(cx, id));
    let tab = snap(cx, id).unwrap().tab;

    // La page prend la taille de la surface (pixels CSS, échelle de la fenêtre).
    let (surface, scale) = cx.update_window(window, |_, w, _| (w.find("preview-surface").bounds(), w.scale_factor())).unwrap();
    let expected = viewport_for(f32::from(surface.size.width) - 2.0, f32::from(surface.size.height) - 2.0, scale);
    settle(cx, window, "taille de la surface", |cx| snap(cx, id).is_some_and(|s| s.viewport == expected));
    assert!(env.engine.commands(tab).contains(&EngineCommand::Resize(expected)));
    assert!(expected.width < 640 && expected.height < 480 - BAR_HEIGHT as u32);

    assert!(label_of(cx, window, "preview-status").contains("Live · http://127.0.0.1:3000 · verified link"));
    assert_eq!(label_of(cx, window, "preview-external"), "Open in external browser");
    assert_eq!(label_of(cx, window, "preview-back"), "Back");
    assert_eq!(label_of(cx, window, "preview-frame"), "Page image");
    assert_eq!(label_of(cx, window, "preview-address"), "Address: http://127.0.0.1:3000/");
    on(cx, window, |w, _| {
        assert_eq!(w.find("preview-back").disabled(), Some(true));
        assert_eq!(w.find("preview-forward").disabled(), Some(true));
        assert_ne!(w.find("preview-reload").disabled(), Some(true));
        assert_ne!(w.find("preview-copy").disabled(), Some(true));
        assert_ne!(w.find("preview-external").disabled(), Some(true));
    });

    // Clic dans la surface : focus, coordonnées CSS (bordure de 1 px), indication du champ focalisé.
    cx.update_window(window, |_, w, cx| w.click_at("preview-surface", point(px(21.0), px(31.0)), cx)).unwrap();
    // US50 · attendre le clic lui-même : le double répond « champ éditable » à chaque `QueryFocus`,
    // envoyé dès `Loaded`, donc avant le clic. Le focus seul laissait l'attente finir pendant que le
    // clic cheminait encore par le runtime de `Core` (« clic transmis » sous charge).
    settle(cx, window, "clic transmis", |cx| {
        env.engine.commands(tab).iter().any(|c| matches!(c, EngineCommand::Click { .. })) && snap(cx, id).is_some_and(|s| s.focus.editable)
    });
    let click = env.engine.commands(tab).into_iter().find_map(|c| match c {
        EngineCommand::Click { x, y, button: PointerButton::Left, count: 1, .. } => Some((x, y)),
        _ => None,
    });
    let (x, y) = click.expect("clic transmis");
    assert!((x - 20.0).abs() < 1.5 && (y - 30.0).abs() < 1.5, "clic en ({x}, {y})");
    cx.update_window(window, |_, w, _| assert_eq!(w.find("preview-surface").focused(), Some(true))).unwrap();
    assert!(label_of(cx, window, "preview-status").contains("typing in input"));

    // Texte validé, puis touches : elles restent à la page (Tab ne quitte pas la surface).
    cx.update_window(window, |_, w, cx| w.input("hello", cx)).unwrap();
    settle(cx, window, "texte transmis", |cx| marker(cx, id).contains("|hello|"));
    cx.update_window(window, |_, w, cx| {
        w.press("backspace", cx);
        w.press("tab", cx);
        w.press(&secondary("ctrl-a"), cx);
    })
    .unwrap();
    // La dernière des trois touches : les attendre toutes, pas le seul effet de la première.
    let last = |c: &EngineCommand| matches!(c, EngineCommand::Key { key: Key::Char('a'), modifiers } if modifiers.ctrl || modifiers.meta);
    settle(cx, window, "touches transmises", |cx| marker(cx, id).contains("|hell|") && env.engine.commands(tab).iter().any(last));
    let commands = env.engine.commands(tab);
    assert!(commands.iter().any(|c| matches!(c, EngineCommand::Key { key: Key::Tab, .. })));
    assert!(commands.iter().any(last));
    cx.update_window(window, |_, w, _| assert_eq!(w.find("preview-surface").focused(), Some(true))).unwrap();

    // Molette : vers le bas pour la page.
    cx.update_window(window, |_, w, cx| w.scroll("preview-surface", ScrollDelta::Pixels(point(px(0.0), px(-120.0))), cx)).unwrap();
    settle(cx, window, "défilement transmis", |cx| {
        env.engine.commands(snap(cx, id).unwrap().tab).iter().any(|c| matches!(c, EngineCommand::Scroll { dy, .. } if (*dy - 120.0).abs() < 0.5))
    });

    // Adresse : Ctrl/⌘+L y va, Entrée charge un chemin de l'origine et rend le focus à la page.
    cx.update_window(window, |_, w, cx| w.press(&secondary("ctrl-l"), cx)).unwrap();
    cx.update_window(window, |_, w, cx| {
        assert!(pane.read(cx).address.focus_handle(cx).is_focused(w));
        pane.read(cx).address.clone().update(cx, |i, cx| i.set_value("/next", w, cx));
        w.press("enter", cx);
    })
    .unwrap();
    settle(cx, window, "navigation par la barre", |cx| live(cx, id) && snap(cx, id).is_some_and(|s| s.url == "http://127.0.0.1:3000/next"));
    cx.update_window(window, |_, w, _| assert_eq!(w.find("preview-surface").focused(), Some(true))).unwrap();
    assert_eq!(label_of(cx, window, "preview-address"), "Address: http://127.0.0.1:3000/next");
    cx.update_window(window, |_, _, cx| assert_eq!(pane.read(cx).address.read(cx).value().as_ref(), "http://127.0.0.1:3000/next")).unwrap();

    // Échap dans la barre : l'adresse courante revient, le focus aussi.
    cx.update_window(window, |_, w, cx| {
        w.press(&secondary("ctrl-l"), cx);
        pane.read(cx).address.clone().update(cx, |i, cx| i.set_value("brouillon", w, cx));
        w.press("escape", cx);
    })
    .unwrap();
    render(cx, window);
    cx.update_window(window, |_, w, cx| {
        assert_eq!(pane.read(cx).address.read(cx).value().as_ref(), "http://127.0.0.1:3000/next");
        assert_eq!(w.find("preview-surface").focused(), Some(true));
    })
    .unwrap();

    // Précédent, puis Suivant.
    cx.update_window(window, |_, w, cx| w.click("preview-back", cx)).unwrap();
    settle(cx, window, "retour", |cx| live(cx, id) && snap(cx, id).is_some_and(|s| s.url == "http://127.0.0.1:3000/" && s.can_go_forward));
    cx.update_window(window, |_, w, cx| w.click("preview-forward", cx)).unwrap();
    settle(cx, window, "suivant", |cx| live(cx, id) && snap(cx, id).is_some_and(|s| s.url == "http://127.0.0.1:3000/next"));

    // Copie de l'adresse (presse-papiers simulé de la plateforme de test).
    cx.update_window(window, |_, w, cx| w.click("preview-copy", cx)).unwrap();
    render(cx, window);
    assert_eq!(cx.read_from_clipboard().and_then(|c| c.text()).as_deref(), Some("http://127.0.0.1:3000/next"));
    assert_eq!(label_of(cx, window, "preview-copy"), "Address copied");
    // L'ouverture externe reste disponible et identifiée, sur geste seulement.
    assert!(env.opened.borrow().is_empty());
    cx.update_window(window, |_, w, cx| w.click("preview-external", cx)).unwrap();
    assert_eq!(*env.opened.borrow(), vec!["http://127.0.0.1:3000/next".to_string()]);
}

/// Un geste depuis une fenêtre détachée ouvre les réglages du bureau sans déplacer le fil.
#[gpui_kit::test]
fn dev_ins_164_moteur_absent_depuis_un_apercu_detache(cx: &mut TestAppContext) {
    use inser_agents::persist::{Storage, set_storage};
    use inser_agents::review::preview::settings::{self, Source};
    use inser_agents::settings::pages::{NamedPage, SettingsPage};
    use inser_agents::store::{AgentsStore, TaskLog, View};
    use inser_core::backend::preview::UnavailableReason;

    let env = setup(cx, false);
    let (store, settings) = cx.update(|cx| {
        set_storage(cx, Storage::memory());
        let store = AgentsStore::global(cx);
        store.update(cx, |s, cx| {
            s.tasks.insert("desk-a".into(), serde_json::from_value(serde_json::json!({
                "taskId":"desk-a","repo":"/exemple","engine":"codex","state":"idle"
            })).unwrap());
            s.logs.insert("desk-a".into(), TaskLog { entries: vec![], delta: None, loaded: true });
            assert!(s.detach_session("desk-a", cx));
        });
        (store, settings::install(cx, Source::Profile, vec![]))
    });
    let (focus, _subscription) = crate::main_activations(&store, cx);
    let id = cx.update(|cx| open_verified(cx, "desk-a", link("desk-a", 3000)));
    let (window, _) = mount(cx, id, "desk-a");
    render(cx, window);
    assert_eq!(label_of(cx, window, "preview-configure-engine"), "Configure engine…");
    with_language(Language::French, || {
        assert_eq!(label_of(cx, window, "preview-configure-engine"), "Configurer le moteur…");
    });
    assert!(has(cx, window, "preview-reopen") && has(cx, window, "preview-external-fallback"));
    assert_eq!(focus.get(), 0);
    on(cx, window, |w, cx| w.click("preview-configure-engine", cx));
    cx.run_until_parked();
    assert_eq!(focus.get(), 1);
    assert!(store.read_with(cx, |s, _| s.is_detached("desk-a") && s.view == View::Settings && s.settings_page == SettingsPage::Named(NamedPage::Engines)));
    assert!(settings.read_with(cx, |s, _| s.path().is_none() && !s.can_clear()));

    let invalid = cx.update(|cx| open_verified(cx, "desk-a", VerifiedLink { url: "file:///test".into(), ..link("desk-a", 3001) }));
    let (refused, _) = mount(cx, invalid, "desk-a");
    assert!(has(cx, refused, "preview-refused"));
    assert!(!has(cx, refused, "preview-configure-engine"));
    cx.update(|cx| settings::install(cx, Source::Command(Err(UnavailableReason::NotTrusted("option".into()))), vec![]));
    assert!(!has(cx, window, "preview-configure-engine"));
    assert!(env.opened.borrow().is_empty());
}

/// T117 · AC-23.2 et AC-23.3 : refus et repli externe explicite, décision hors origine, image
/// figée et reprise, onglet fermé et réouverture ; anglais puis français.
#[gpui_kit::test]
fn us23_etats_refus_decision_figee_fermee_en_et_fr(cx: &mut TestAppContext) {
    let env = setup(cx, false);
    let id = cx.update(|cx| open_verified(cx, "desk-a", link("desk-a", 3000)));
    let (window, _pane) = mount(cx, id, "desk-a");
    render(cx, window);
    assert_eq!(label_of(cx, window, "preview-refused-text"), "No preview engine is configured on this computer");
    assert_eq!(label_of(cx, window, "preview-external-fallback"), "Open in external browser");
    assert!(label_of(cx, window, "preview-status").starts_with("Not opened · http://127.0.0.1:3000"));
    on(cx, window, |w, _| {
        // Rien à piloter sans moteur, sauf l'ouverture externe identifiée.
        for id in ["preview-back", "preview-forward", "preview-reload", "preview-copy"] {
            assert_eq!(w.find(id).disabled(), Some(true), "{id}");
        }
        assert_ne!(w.find("preview-external").disabled(), Some(true));
    });
    with_language(Language::French, || {
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find("preview-refused-text").label(), Some("Aucun moteur d’aperçu n’est configuré sur cet ordinateur"));
            assert_eq!(w.find("preview-external-fallback").label(), Some("Ouvrir dans le navigateur externe"));
            assert_eq!(w.find("preview-back").label(), Some("Précédent"));
            assert_eq!(w.find("preview-reload").label(), Some("Actualiser"));
            assert!(w.find("preview-status").label().unwrap().starts_with("Non ouvert · http://127.0.0.1:3000 · lien vérifié"));
        })
        .unwrap();
    });
    assert!(env.opened.borrow().is_empty(), "jamais automatique");
    cx.update_window(window, |_, w, cx| w.click("preview-external-fallback", cx)).unwrap();
    assert_eq!(*env.opened.borrow(), vec!["http://127.0.0.1:3000/".to_string()]);

    // Le moteur arrive : réessayer ouvre l'aperçu dans le même onglet.
    cx.update(|cx| set_preview_host(cx, Some(env.host.clone())));
    cx.update_window(window, |_, w, cx| w.click("preview-reopen", cx)).unwrap();
    settle(cx, window, "en direct", |cx| live(cx, id));
    assert!(!has(cx, window, "preview-refused"));
    let tab = snap(cx, id).unwrap().tab;

    // Adresse hors origine : décision, « rester ».
    cx.update(|cx| PreviewTabs::global(cx).update(cx, |p, cx| p.navigate(id, "http://example.com/", cx))).unwrap();
    settle(cx, window, "décision", |cx| has(cx, window, "preview-decision"));
    assert_eq!(label_of(cx, window, "preview-decision-cause"), NavigationCause::Typed.text());
    assert_eq!(label_of(cx, window, "preview-decision-origin"), "http://example.com");
    with_language(Language::French, || {
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find("preview-decision-cause").label(), Some("L’adresse saisie quitte l’origine autorisée"));
            assert_eq!(w.find("preview-stay").label(), Some("Rester sur cette page"));
        })
        .unwrap();
    });
    cx.update_window(window, |_, w, cx| w.click("preview-stay", cx)).unwrap();
    settle(cx, window, "rester", |cx| live(cx, id) && !has(cx, window, "preview-decision"));
    assert_eq!(env.opened.borrow().len(), 1);

    // Nouvelle fenêtre demandée par la page : ouverture externe choisie, une fois.
    env.engine.emit(tab, EngineEvent::Popup { url: "http://ads.test/".into() });
    settle(cx, window, "décision fenêtre", |cx| has(cx, window, "preview-decision"));
    assert_eq!(label_of(cx, window, "preview-decision-cause"), NavigationCause::NewWindow.text());
    cx.update_window(window, |_, w, cx| w.click("preview-open-external", cx)).unwrap();
    settle(cx, window, "décision appliquée", |cx| !has(cx, window, "preview-decision"));
    assert_eq!(env.opened.borrow().last().map(String::as_str), Some("http://ads.test/"));
    assert_eq!(env.opened.borrow().len(), 2);

    // Le moteur s'arrête : l'image reste, signalée figée, avec la reprise.
    env.engine.kill(tab);
    settle(cx, window, "figée", |cx| has(cx, window, "preview-frozen"));
    assert_eq!(label_of(cx, window, "preview-frame"), "Frozen image of the page");
    assert!(label_of(cx, window, "preview-status").starts_with("Frozen image · "));
    assert_eq!(label_of(cx, window, "preview-frozen"), "The preview engine stopped. The last image is frozen.");
    with_language(Language::French, || {
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find("preview-resume").label(), Some("Reprendre"));
            assert_eq!(w.find("preview-frame").label(), Some("Image figée de la page"));
        })
        .unwrap();
    });
    cx.update_window(window, |_, w, cx| w.click("preview-resume", cx)).unwrap();
    settle(cx, window, "reprise", |cx| live(cx, id) && !has(cx, window, "preview-frozen"));
    assert_eq!(env.engine.launches_of(tab).len(), 2);

    // Aperçu désactivé : l'onglet fermé propose la réouverture.
    cx.update(|cx| set_preview_host(cx, None));
    render(cx, window);
    assert!(has(cx, window, "preview-closed") && has(cx, window, "preview-reopen"));
    assert_eq!(label_of(cx, window, "preview-closed-text"), "The preview engine changed or was turned off. Reopen to continue.");
}

fn tab_action(cx: &mut TestAppContext, window: AnyWindowHandle, key: &str, id: &'static str) {
    on(cx, window, |w, cx| w.press(key, cx));
    assert_eq!(on(cx, window, |w, _| w.find(id).focused()), Some(true), "{key} vers {id}");
}

fn page_has_focus(cx: &mut TestAppContext, window: AnyWindowHandle) {
    assert_eq!(on(cx, window, |w, _| w.find("preview-surface").focused()), Some(true));
}

#[gpui_kit::test]
fn dev_ins_287_reessayer_depuis_la_navigation_sans_ouverture_externe(cx: &mut TestAppContext) {
    let env = setup(cx, false);
    let id = cx.update(|cx| open_verified(cx, "desk-a", link("desk-a", 3000)));
    let (window, pane) = mount(cx, id, "desk-a");
    render(cx, window);
    assert!(has(cx, window, "preview-refused"));
    // Retour du réglage validé. Le refus reste affiché jusqu'au geste de réouverture.
    cx.update(|cx| set_preview_host(cx, Some(env.host.clone())));
    on(cx, window, |w, cx| {
        let address = pane.read(cx).address.focus_handle(cx);
        w.focus(&address, cx);
        w.focus_next(cx);
    });
    assert_eq!(on(cx, window, |w, _| w.find("preview-external").focused()), Some(true));
    on(cx, window, |w, cx| w.focus_next(cx));
    page_has_focus(cx, window);
    tab_action(cx, window, "tab", "preview-external-fallback");
    tab_action(cx, window, "tab", "preview-reopen");
    tab_action(cx, window, "shift-tab", "preview-external-fallback");
    tab_action(cx, window, "tab", "preview-reopen");
    on(cx, window, |w, cx| w.press("enter", cx));
    settle(cx, window, "réessai au clavier", |cx| live(cx, id));
    assert!(env.opened.borrow().is_empty());
    page_has_focus(cx, window);
    let tab = snap(cx, id).unwrap().tab;
    on(cx, window, |w, cx| w.press("tab", cx));
    settle(cx, window, "une seule touche reçue par la page", |_| {
        env.engine.commands(tab).iter().any(|c| matches!(c, EngineCommand::Key { key: Key::Tab, .. }))
    });
    let keys: Vec<Key> = env.engine.commands(tab).into_iter().filter_map(|c| {
        if let EngineCommand::Key { key, .. } = c { Some(key) } else { None }
    }).collect();
    assert_eq!(keys, [Key::Tab]);
    page_has_focus(cx, window);
}

#[gpui_kit::test]
fn dev_ins_287_reprendre_et_rouvrir_au_clavier(cx: &mut TestAppContext) {
    let env = setup(cx, true);
    let id = cx.update(|cx| open_verified(cx, "desk-a", link("desk-a", 3000)));
    let (window, pane) = mount(cx, id, "desk-a");
    settle(cx, window, "page en direct", |cx| live(cx, id));
    let tab = snap(cx, id).unwrap().tab;
    on(cx, window, |w, cx| w.focus(&pane.read(cx).surface.clone(), cx));
    env.engine.kill(tab);
    settle(cx, window, "image figée", |cx| has(cx, window, "preview-frozen"));
    tab_action(cx, window, "tab", "preview-resume");
    on(cx, window, |w, cx| w.press("space", cx));
    settle(cx, window, "reprise au clavier", |cx| live(cx, id));
    assert_eq!(env.engine.launches_of(tab).len(), 2);
    page_has_focus(cx, window);
    cx.update(|cx| set_preview_host(cx, None));
    render(cx, window);
    assert!(has(cx, window, "preview-closed"));
    cx.update(|cx| set_preview_host(cx, Some(env.host.clone())));
    tab_action(cx, window, "tab", "preview-reopen");
    on(cx, window, |w, cx| w.press("enter", cx));
    settle(cx, window, "réouverture au clavier", |cx| live(cx, id));
    page_has_focus(cx, window);
    assert!(env.opened.borrow().is_empty());
}

#[gpui_kit::test]
fn dev_ins_287_decision_hors_origine_au_clavier_sans_frappe_dans_la_page(cx: &mut TestAppContext) {
    let env = setup(cx, true);
    let id = cx.update(|cx| open_verified(cx, "desk-a", link("desk-a", 3000)));
    let (window, pane) = mount(cx, id, "desk-a");
    settle(cx, window, "page en direct", |cx| live(cx, id));
    let tab = snap(cx, id).unwrap().tab;
    on(cx, window, |w, cx| w.focus(&pane.read(cx).surface.clone(), cx));
    env.engine.emit(tab, EngineEvent::Popup { url: "http://away.test/".into() });
    settle(cx, window, "décision en attente", |cx| has(cx, window, "preview-decision"));
    tab_action(cx, window, "tab", "preview-stay");
    tab_action(cx, window, "tab", "preview-open-external");
    tab_action(cx, window, "shift-tab", "preview-stay");
    on(cx, window, |w, cx| w.press("enter", cx));
    settle(cx, window, "rester ici", |cx| live(cx, id) && !has(cx, window, "preview-decision"));
    assert!(env.opened.borrow().is_empty());
    page_has_focus(cx, window);
    assert!(!env.engine.commands(tab).iter().any(|c| matches!(c, EngineCommand::Key { .. } | EngineCommand::Text(_))));
}

actions!(preview_tests, [ThreadShortcut]);

struct Thread {
    pane: Entity<PreviewPane>,
    focus: FocusHandle,
    hits: Rc<Cell<usize>>,
}

impl Render for Thread {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let hits = self.hits.clone();
        div()
            .id("thread")
            .key_context("AgentsView")
            .track_focus(&self.focus)
            .size_full()
            .on_action(move |_: &ThreadShortcut, _, _| hits.set(hits.get() + 1))
            .child(self.pane.clone())
    }
}

/// T117 : la surface focalisée garde le clavier ; les raccourcis du fil situés derrière ne se
/// déclenchent pas, mais ils fonctionnent dès que le focus quitte la surface.
#[gpui_kit::test]
fn us23_raccourcis_du_fil_ne_passent_pas_sous_la_surface(cx: &mut TestAppContext) {
    let env = setup(cx, true);
    let id = cx.update(|cx| open_verified(cx, "desk-a", link("desk-a", 3000)));
    let hits = Rc::new(Cell::new(0));
    let thread_hits = hits.clone();
    let (window, thread) = cx.update(|cx| {
        cx.bind_keys(["escape", "enter", "tab", "alt-pagedown"].map(|k| KeyBinding::new(k, ThreadShortcut, Some("AgentsView"))));
        gpui_kit::open_window(options(), cx, |window, cx| {
            cx.new(|cx| Thread { pane: cx.new(|cx| PreviewPane::new(id, "desk-a", window, cx)), focus: cx.focus_handle(), hits: thread_hits })
        })
        .unwrap()
    });
    settle(cx, window, "en direct", |cx| live(cx, id));
    let tab = snap(cx, id).unwrap().tab;
    cx.update_window(window, |_, w, cx| {
        w.click_at("preview-surface", point(px(10.0), px(10.0)), cx);
        for key in ["escape", "enter", "tab", "alt-pagedown"] {
            w.press(key, cx);
        }
    })
    .unwrap();
    settle(cx, window, "touches à la page", |cx| {
        env.engine.commands(snap(cx, id).unwrap().tab).iter().any(|c| matches!(c, EngineCommand::Key { key: Key::PageDown, modifiers } if modifiers.alt))
    });
    assert_eq!(hits.get(), 0, "aucun raccourci du fil sous la surface");
    let keys: Vec<Key> = env.engine.commands(tab).into_iter().filter_map(|c| if let EngineCommand::Key { key, .. } = c { Some(key) } else { None }).collect();
    assert_eq!(keys, vec![Key::Escape, Key::Enter, Key::Tab, Key::PageDown]);
    // Focus sur le fil : ses raccourcis reprennent.
    cx.update_window(window, |_, w, cx| {
        let focus = thread.read(cx).focus.clone();
        w.focus(&focus, cx);
        w.press("escape", cx);
    })
    .unwrap();
    assert_eq!(hits.get(), 1);
}

#[test]
fn us23_conversions_bornees() {
    let origin = point(px(100.0), px(50.0));
    let page = Viewport::clamped(400, 300, 200);
    assert_eq!(to_css(point(px(110.0), px(60.0)), origin, page), Some((10.0, 10.0)));
    assert_eq!(to_css(point(px(500.0), px(350.0)), origin, page), Some((400.0, 300.0)));
    assert_eq!(to_css(point(px(99.0), px(60.0)), origin, page), None);
    assert_eq!(to_css(point(px(110.0), px(351.0)), origin, page), None);
    assert_eq!(viewport_for(640.4, 412.6, 2.0), Viewport { width: 640, height: 413, scale_percent: 200 });
    // Bornes du contrat : côté de 64 à 4096, échelle de 100 à 300 %.
    assert_eq!(viewport_for(10.0, 9000.0, 4.0), Viewport { width: 64, height: 4096, scale_percent: 300 });
    assert_eq!(viewport_for(f32::NAN, -5.0, f32::INFINITY), Viewport { width: 64, height: 64, scale_percent: 100 });
    let retina = viewport_for(640.0, 480.0, 2.0);
    assert_eq!(retina.display_size(1280, 960), (640.0, 480.0));
    assert_eq!(retina.display_size(640, 480), (640.0, 480.0));
    let fractional = viewport_for(481.0, 373.0, 1.25);
    assert_eq!(fractional.display_size(601, 466), (481.0, 373.0));
    assert_eq!(scroll_delta(ScrollDelta::Pixels(point(px(3.0), px(-120.0)))), (-3.0, 120.0));
    assert_eq!(scroll_delta(ScrollDelta::Lines(point(0.0, -2.0))), (0.0, 80.0));
}

#[test]
fn us23_touches_de_la_page() {
    let key = |text: &'static str| page_key(&Keystroke::parse(text).unwrap());
    assert_eq!(key("enter"), Some(PreviewInput::Key { key: Key::Enter, modifiers: Modifiers::default() }));
    assert_eq!(key("shift-tab"), Some(PreviewInput::Key { key: Key::Tab, modifiers: Modifiers { shift: true, ..Modifiers::default() } }));
    assert_eq!(key("alt-pageup"), Some(PreviewInput::Key { key: Key::PageUp, modifiers: Modifiers { alt: true, ..Modifiers::default() } }));
    assert_eq!(key("cmd-a"), Some(PreviewInput::Key { key: Key::Char('a'), modifiers: Modifiers { meta: true, ..Modifiers::default() } }));
    assert_eq!(key("ctrl-z"), Some(PreviewInput::Key { key: Key::Char('z'), modifiers: Modifiers { ctrl: true, ..Modifiers::default() } }));
    // Le texte ordinaire passe par le gestionnaire de saisie.
    assert_eq!(key("a"), None);
    assert_eq!(key("shift-a"), None);
    assert_eq!(key("space"), None);
    assert_eq!(key("f5"), None);
}

// ---------- US79 · T370 : relecture de la preuve ----------

mod us79 {
    use super::*;
    use inser_agents::compose::attachments::web_proof::data_url_bytes;
    use inser_agents::compose::drafts::{DraftFile, DraftsStore};
    use inser_agents::compose::storage::{LocalStore, set_local_store};
    use inser_core::backend::preview::proof::{MASK_COLOR, PixelRect, RgbaImage, decode_png, encode_png};
    use inser_core::backend::preview::{DiagnosticLevel, RawField, RawFieldSurvey, RawFrame, TabId};

    const T0: i64 = 1_800_000_000_000;
    const WHITE: [u8; 4] = [255, 255, 255, 255];

    struct Proofs {
        _env: Env,
        engine: FakeControl,
        id: u64,
        tab: TabId,
        window: AnyWindowHandle,
        _pane: Entity<PreviewPane>,
    }

    /// Une page synthétique en direct sur le double, avec preuve et diagnostics annoncés.
    fn ready(cx: &mut TestAppContext) -> Proofs {
        let env = setup(cx, false);
        let (engine, control) = FakeEngine::new(EngineCapabilities::full("fake").with_proof(true, true));
        let host = Arc::new(PreviewHost::new(Ok(Arc::new(engine)), env._dir.path().join("profils-us79")));
        cx.update(|cx| {
            set_local_store(cx, LocalStore::memory());
            set_preview_host(cx, Some(host));
            PreviewTabs::global(cx).update(cx, |p, _| p.set_clock(Some(Rc::new(|| T0))));
        });
        let id = cx.update(|cx| open_verified(cx, "desk-a", link("desk-a", 3000)));
        // Fenêtre haute : toute la relecture tient sans défilement.
        let tall = WindowOptions { window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(640.0), px(1100.0)) })), ..Default::default() };
        let (window, pane) = cx.update(|cx| gpui_kit::open_window(tall, cx, |window, cx| cx.new(|cx| PreviewPane::new(id, "desk-a", window, cx))).unwrap());
        settle(cx, window, "en direct", |cx| snap(cx, id).is_some_and(|s| s.status == PreviewStatus::Live && s.viewport.width < 640));
        let tab = snap(cx, id).unwrap().tab;
        Proofs { _env: env, engine: control, id, tab, window, _pane: pane }
    }

    /// Rend chaque image émise unique (revue RU79-R01) : sans cela, attendre « l'image » peut
    /// accepter la précédente, identique, avant que la nouvelle et son relevé n'arrivent.
    static SERIAL: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);

    /// Une image blanche de la taille de la vue (pixels = pixels CSS à 100 %), distincte de toutes
    /// les précédentes par son dernier pixel ; l'attente porte sur cette image-ci.
    fn emit_frame(cx: &mut TestAppContext, p: &Proofs) -> (u32, u32) {
        let v = snap(cx, p.id).unwrap().viewport;
        let (w, h) = (v.width * u32::from(v.scale_percent) / 100, v.height * u32::from(v.scale_percent) / 100);
        let mut image = RgbaImage::filled(w, h, WHITE);
        let [_, a, b, c] = SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed).to_be_bytes();
        image.fill(PixelRect { x: w - 1, y: h - 1, width: 1, height: 1 }, [a, b, c, 255]);
        let png = encode_png(&image);
        p.engine.emit(p.tab, EngineEvent::Frame { png: png.clone(), ack: 1 });
        settle(cx, p.window, "image synthétique", |cx| snap(cx, p.id).and_then(|s| s.frame).is_some_and(|f| *f.png == *png));
        (w, h)
    }

    fn click(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) {
        on(cx, window, |w, cx| w.click(id, cx));
        render(cx, window);
    }

    /// La preuve de l'onglet, telle que la vue la lit.
    fn web_proof(cx: &mut TestAppContext, p: &Proofs) -> Option<inser_agents::review::preview::proof::WebProof> {
        cx.update(|cx| PreviewTabs::global(cx).read(cx).entry(p.id).and_then(|e| e.proof().cloned()))
    }

    /// U79-B01 : « Capturer la vue », puis la réponse de la capture vérifiée du double.
    fn capture(cx: &mut TestAppContext, p: &Proofs) {
        click(cx, p.window, "preview-proof");
        click(cx, p.window, "preview-proof-capture");
        assert!(has(cx, p.window, "preview-proof-review"));
        settle(cx, p.window, "capture vérifiée", |cx| web_proof(cx, p).is_some_and(|w| !w.capturing()));
    }

    fn draft(cx: &mut TestAppContext) -> Vec<DraftFile> {
        cx.update(|cx| DraftsStore::global(cx).read(cx).draft("desk-a").files)
    }

    fn left(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) -> f32 {
        on(cx, window, |w, _| f32::from(w.find(id).bounds().origin.x))
    }

    /// T370 : sous « Erreurs à joindre », la case de chaque ligne (console comme requête) est
    /// alignée sur le titre et la note, et toutes les lignes ont le même retrait.
    #[gpui_kit::test]
    fn us79_lignes_console_alignees_sous_erreurs_a_joindre(cx: &mut TestAppContext) {
        let p = ready(cx);
        emit_frame(cx, &p);
        p.engine.emit(p.tab, EngineEvent::Console { level: DiagnosticLevel::Error, text: "Save failed".into(), at_ms: T0 + 1 });
        p.engine.emit(p.tab, EngineEvent::RequestFailed { method: "GET".into(), url: "http://127.0.0.1:3000/api/save".into(), status: Some(500), failure: None, at_ms: T0 + 2 });
        settle(cx, p.window, "diagnostics", |cx| snap(cx, p.id).is_some_and(|s| s.diagnostics.len() == 2));
        capture(cx, &p);
        assert!(label_of(cx, p.window, "preview-proof-diag-0").starts_with("console error: Save failed"));
        assert!(label_of(cx, p.window, "preview-proof-diag-1").starts_with("request GET"));
        let title = left(cx, p.window, "preview-proof-diag-title");
        let note = left(cx, p.window, "preview-proof-diag-note");
        let console = left(cx, p.window, "preview-proof-diag-0-mark");
        let request = left(cx, p.window, "preview-proof-diag-1-mark");
        assert!((console - request).abs() < 0.5, "console {console} / requête {request}");
        assert!((console - title).abs() < 0.5, "case {console} / titre {title}");
        assert!((note - title).abs() < 0.5, "note {note} / titre {title}");
        with_language(Language::French, || assert_eq!(label_of(cx, p.window, "preview-proof-diag-title"), "Erreurs à joindre"));
    }

    /// T370 · AC-79.3 : la relecture signale le champ visible et le montre masqué ; l'image jointe
    /// ne laisse voir aucune valeur. Couverture incertaine (cadre non inspectable) : alerte, ajout
    /// bloqué, puis débloqué par le retrait de l'image. Anglais puis français.
    #[gpui_kit::test]
    fn us79_relecture_signale_un_champ_visible_et_bloque_l_ajout_incertain(cx: &mut TestAppContext) {
        let p = ready(cx);
        let w = p.window;
        p.engine.set_fields(Some(RawFieldSurvey { fields: vec![RawField { id: 1, x: 20.0, y: 30.0, width: 120.0, height: 24.0 }], ..RawFieldSurvey::default() }));
        emit_frame(cx, &p);
        capture(cx, &p);
        assert_eq!(on(cx, w, |w, _| w.find("preview-proof-fields").role()), Some(gpui_kit::Role::Status));
        assert_eq!(label_of(cx, w, "preview-proof-fields"), "1 area is masked automatically on the image.");
        assert!(label_of(cx, w, "preview-proof-image").contains("1 mark."), "{}", label_of(cx, w, "preview-proof-image"));
        with_language(Language::French, || {
            assert_eq!(label_of(cx, w, "preview-proof-fields"), "1 zone est masquée d’office sur l’image.");
            assert!(label_of(cx, w, "preview-proof-image").contains("1 marque."), "{}", label_of(cx, w, "preview-proof-image"));
        });
        click(cx, w, "preview-proof-attach");
        settle(cx, w, "image et fiche", |cx| draft(cx).len() == 2);
        let png = decode_png(&data_url_bytes(&draft(cx)[1].content).unwrap()).unwrap();
        // Le centre du champ (80, 42 en pixels CSS), à l'échelle de l'image.
        let k = png.width / snap(cx, p.id).unwrap().viewport.width;
        assert_eq!(png.pixel(80 * k, 42 * k), Some(MASK_COLOR), "valeur du champ masquée");
        assert_eq!(png.pixel(300 * k, 150 * k), Some(WHITE), "le reste de la page intact");

        // Un cadre intégré non inspectable : la couverture est incertaine.
        p.engine.set_fields(Some(RawFieldSurvey { opaque_frames: 1, ..RawFieldSurvey::default() }));
        emit_frame(cx, &p);
        capture(cx, &p);
        assert_eq!(on(cx, w, |w, _| w.find("preview-proof-fields").role()), Some(gpui_kit::Role::Alert));
        let alert = label_of(cx, w, "preview-proof-fields");
        assert!(alert.starts_with("An embedded frame can’t be inspected for input fields."), "{alert}");
        assert!(alert.contains("Adding the image or the recording is blocked"), "{alert}");
        click(cx, w, "preview-proof-attach");
        assert!(label_of(cx, w, "preview-proof-notice").starts_with("Input fields may be visible"));
        assert_eq!(draft(cx).len(), 2, "rien ajouté");
        with_language(Language::French, || {
            let alert = label_of(cx, w, "preview-proof-fields");
            assert!(alert.contains("L’ajout de l’image ou de l’enregistrement est bloqué"), "{alert}");
            assert!(label_of(cx, w, "preview-proof-notice").starts_with("Des champs de saisie peuvent être visibles"));
        });
        // Retrait de l'image : la fiche seule part.
        click(cx, w, "preview-proof-send-image");
        click(cx, w, "preview-proof-attach");
        settle(cx, w, "fiche seule", |cx| draft(cx).len() == 3);
        assert_eq!(draft(cx)[2].name, "web-proof-2.md");
    }

    /// U79-A02 (revue RU79-R01, constat 5) : un cadre opaque situé est entouré sur l'image relue ;
    /// un masque glissé à côté ne lève rien ; un masque glissé sur tout le cadre lève le blocage,
    /// et l'image jointe est masquée là. Anglais puis français.
    #[gpui_kit::test]
    fn us79_cadre_opaque_entoure_et_leve_par_un_masque_qui_le_couvre(cx: &mut TestAppContext) {
        let p = ready(cx);
        let w = p.window;
        let frame = RawFrame { x: 100.0, y: 60.0, width: 120.0, height: 60.0 };
        p.engine.set_fields(Some(RawFieldSurvey { opaque_frames: 1, opaque: vec![frame], ..RawFieldSurvey::default() }));
        let (iw, ih) = emit_frame(cx, &p);
        let k = iw as f32 / snap(cx, p.id).unwrap().viewport.width as f32;
        capture(cx, &p);
        assert_eq!(on(cx, w, |w, _| w.find("preview-proof-fields").role()), Some(gpui_kit::Role::Alert));
        let alert = label_of(cx, w, "preview-proof-fields");
        assert!(alert.contains("until you mask the whole outlined frame in the sent area"), "{alert}");
        assert!(has(cx, w, "preview-proof-opaque-0"), "le cadre à masquer est entouré");
        with_language(Language::French, || {
            assert!(label_of(cx, w, "preview-proof-fields").contains("tout le cadre entouré dans la zone envoyée"));
            assert_eq!(label_of(cx, w, "preview-proof-opaque-0"), "Cadre intégré 1 à masquer");
        });
        click(cx, w, "preview-proof-attach");
        assert!(label_of(cx, w, "preview-proof-notice").starts_with("An embedded frame that can’t be inspected is visible in the sent area."));
        assert!(draft(cx).is_empty());

        // Glisser un masque, en pixels CSS de la page (convertis vers l'image affichée).
        click(cx, w, "preview-proof-tool-mask");
        let drag = |cx: &mut TestAppContext, from: (f32, f32), to: (f32, f32)| {
            let image = on(cx, w, |w, _| w.find("preview-proof-image").bounds());
            let at = |(x, y): (f32, f32)| image.origin + point(image.size.width * (x * k / iw as f32), image.size.height * (y * k / ih as f32));
            on(cx, w, |w, cx| w.drag(at(from), at(to), cx));
            render(cx, w);
        };
        drag(cx, (300.0, 150.0), (340.0, 180.0));
        assert!(has(cx, w, "preview-proof-opaque-0"), "un masque à côté ne compte pas");
        assert_eq!(on(cx, w, |w, _| w.find("preview-proof-fields").role()), Some(gpui_kit::Role::Alert));
        drag(cx, (90.0, 50.0), (230.0, 130.0));
        assert!(!has(cx, w, "preview-proof-opaque-0"), "cadre couvert");
        assert_eq!(on(cx, w, |w, _| w.find("preview-proof-fields").role()), Some(gpui_kit::Role::Status), "{}", label_of(cx, w, "preview-proof-fields"));
        assert!(label_of(cx, w, "preview-proof-fields").ends_with("It is masked or outside the sent area."));
        click(cx, w, "preview-proof-attach");
        settle(cx, w, "image et fiche", |cx| draft(cx).len() == 2);
        let png = decode_png(&data_url_bytes(&draft(cx)[1].content).unwrap()).unwrap();
        let center = ((frame.x + frame.width / 2.0) * k, (frame.y + frame.height / 2.0) * k);
        assert_eq!(png.pixel(center.0 as u32, center.1 as u32), Some(MASK_COLOR), "le cadre est masqué dans l'image jointe");
    }

    /// U79-A03 (revue RU79-R02, constat 2) : image réduite, cadre opaque au coin inférieur droit.
    /// Un glissement qui part du cadre, sort de l'image et se relâche dehors suit le pointeur
    /// jusqu'au bord : le masque couvre tout le cadre, l'ajout se débloque et l'image jointe est
    /// masquée jusqu'à son dernier pixel. La règle de couverture du cœur reste stricte.
    #[gpui_kit::test]
    fn us79_glisser_hors_de_l_image_couvre_un_cadre_au_bord(cx: &mut TestAppContext) {
        let p = ready(cx);
        let w = p.window;
        let v = snap(cx, p.id).unwrap().viewport;
        let (vw, vh) = (v.width as f32, v.height as f32);
        let frame = RawFrame { x: vw - 120.0, y: vh - 60.0, width: 120.0, height: 60.0 };
        p.engine.set_fields(Some(RawFieldSurvey { opaque_frames: 1, opaque: vec![frame], ..RawFieldSurvey::default() }));
        let (iw, ih) = emit_frame(cx, &p);
        capture(cx, &p);
        assert!(has(cx, w, "preview-proof-opaque-0"));
        click(cx, w, "preview-proof-tool-mask");
        let image = on(cx, w, |w, _| w.find("preview-proof-image").bounds());
        assert!(f32::from(image.size.height) < ih as f32 - 10.0, "image réduite : {image:?} pour {iw}×{ih}");
        // Départ dans l'image, au-dessus et à gauche du cadre ; arrivée hors de l'image, en bas à droite.
        let k = f32::from(image.size.width) / iw as f32;
        let from = image.origin + point(px((frame.x - 10.0) * k), px((frame.y - 10.0) * k));
        let to = image.origin + point(image.size.width + px(12.0), image.size.height + px(16.0));
        on(cx, w, |w, cx| w.drag(from, to, cx));
        render(cx, w);
        assert!(!has(cx, w, "preview-proof-opaque-0"), "le cadre au bord est couvert");
        assert_eq!(on(cx, w, |w, _| w.find("preview-proof-fields").role()), Some(gpui_kit::Role::Status), "{}", label_of(cx, w, "preview-proof-fields"));
        click(cx, w, "preview-proof-attach");
        settle(cx, w, "image et fiche", |cx| draft(cx).len() == 2);
        let png = decode_png(&data_url_bytes(&draft(cx)[1].content).unwrap()).unwrap();
        assert_eq!(png.pixel(png.width - 1, png.height - 1), Some(MASK_COLOR), "dernier pixel du cadre masqué");
        let s = png.width as f32 / vw;
        assert_eq!(png.pixel((frame.x * s) as u32, (frame.y * s) as u32), Some(MASK_COLOR), "premier pixel du cadre masqué");
    }

    /// U79-A03 (revue RU79-R02, constat 3) : la relecture annonce des zones masquées, pas des
    /// champs. U79-B01 : l'image fixe est une capture vérifiée, que deux relevés concordants
    /// encadrent ; un défilement n'y ajoute plus de seconde position, le pluriel vient de deux
    /// champs. Anglais puis français, singulier puis pluriel.
    #[gpui_kit::test]
    fn us79_relecture_annonce_des_zones_masquees(cx: &mut TestAppContext) {
        let p = ready(cx);
        let w = p.window;
        let field = RawField { id: 1, x: 20.0, y: 30.0, width: 120.0, height: 24.0 };
        p.engine.set_fields(Some(RawFieldSurvey { fields: vec![field], ..RawFieldSurvey::default() }));
        emit_frame(cx, &p);
        capture(cx, &p);
        assert_eq!(label_of(cx, w, "preview-proof-fields"), "1 area is masked automatically on the image.");
        with_language(Language::French, || assert_eq!(label_of(cx, w, "preview-proof-fields"), "1 zone est masquée d’office sur l’image."));
        click(cx, w, "preview-proof-cancel");
        let other = RawField { id: 2, x: 20.0, y: 120.0, width: 120.0, height: 24.0 };
        p.engine.set_fields(Some(RawFieldSurvey { fields: vec![field, other], scrolled: Some((0.0, 80.0)), ..RawFieldSurvey::default() }));
        emit_frame(cx, &p);
        capture(cx, &p);
        assert_eq!(on(cx, w, |w, _| w.find("preview-proof-fields").role()), Some(gpui_kit::Role::Status));
        assert_eq!(label_of(cx, w, "preview-proof-fields"), "2 areas are masked automatically on the image.");
        with_language(Language::French, || assert_eq!(label_of(cx, w, "preview-proof-fields"), "2 zones sont masquées d’office sur l’image."));
    }

    /// U79-A02 (revue RU79-R01, constat 3) : prise terminée, image fixe sûre, une autre image sans
    /// relevé, destination sans APNG. La case de l'enregistrement est désactivée : aucune alerte
    /// de blocage n'est affichée, et l'ajout réussit comme annoncé (fiche et image).
    #[gpui_kit::test]
    fn us79_pas_d_alerte_pour_un_enregistrement_qui_ne_partira_pas(cx: &mut TestAppContext) {
        let p = ready(cx);
        let w = p.window;
        emit_frame(cx, &p);
        click(cx, w, "preview-proof");
        click(cx, w, "preview-proof-record");
        settle(cx, w, "capture vérifiée", |cx| web_proof(cx, &p).is_some_and(|x| !x.capturing()));
        p.engine.set_fields(None);
        emit_frame(cx, &p);
        click(cx, w, "preview-proof-stop");
        assert!(has(cx, w, "preview-proof-review"));
        on(cx, w, |w, _| {
            assert_eq!(w.find("preview-proof-send-clip").disabled(), Some(true));
            assert_eq!(w.find("preview-proof-send-clip").checked(), Some(false));
        });
        assert_eq!(on(cx, w, |w, _| w.find("preview-proof-fields").role()), Some(gpui_kit::Role::Status), "{}", label_of(cx, w, "preview-proof-fields"));
        assert!(!label_of(cx, w, "preview-proof-fields").contains("blocked"), "{}", label_of(cx, w, "preview-proof-fields"));
        click(cx, w, "preview-proof-attach");
        settle(cx, w, "fiche et image", |cx| draft(cx).len() == 2);
        assert_eq!(draft(cx).iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["web-proof-1.md", "web-proof-1.png"]);
    }

    /// U79-B01 : image réduite à l'écran, deux cadres opaques à des positions fractionnaires, dont
    /// un au bord inférieur. « Masquer ce cadre » pose exactement chaque rectangle ouvert : plus
    /// aucun contour, l'ajout passe, et dans les pixels du PNG joint chaque pixel de chaque cadre est
    /// masqué, sans une ligne découverte. Libellés et noms accessibles en anglais et en français.
    #[gpui_kit::test]
    fn u79b_bouton_masquer_ce_cadre_sur_une_image_reduite(cx: &mut TestAppContext) {
        use inser_agents::compose::attachments::web_proof::MediaSupport;
        let p = ready(cx);
        let w = p.window;
        let v = snap(cx, p.id).unwrap().viewport;
        let (vw, vh) = (v.width as f32, v.height as f32);
        let bottom = RawFrame { x: 37.3, y: vh - 59.6, width: 140.4, height: 59.6 };
        let middle = RawFrame { x: vw - 200.7, y: 40.2, width: 120.5, height: 33.3 };
        p.engine.set_fields(Some(RawFieldSurvey { opaque_frames: 2, opaque: vec![bottom, middle], ..RawFieldSurvey::default() }));
        let (iw, ih) = emit_frame(cx, &p);
        capture(cx, &p);
        let image = on(cx, w, |w, _| w.find("preview-proof-image").bounds());
        assert!(f32::from(image.size.height) < ih as f32 - 10.0, "image réduite : {image:?} pour {iw}×{ih}");
        let open = web_proof(cx, &p).unwrap().open_frames(MediaSupport::default());
        assert_eq!(open.len(), 2, "{open:?}");
        assert!(open.iter().any(|r| r.y + r.height == ih), "un cadre touche le bord inférieur : {open:?}");
        assert_eq!(label_of(cx, w, "preview-proof-mask-frame-0"), "Mask frame 1");
        assert_eq!(on(cx, w, |w, _| w.find("preview-proof-mask-frame-0").role()), Some(gpui_kit::Role::Button));
        with_language(Language::French, || {
            assert_eq!(label_of(cx, w, "preview-proof-mask-frame-0"), "Masquer le cadre 1");
            assert_eq!(label_of(cx, w, "preview-proof-opaque-0"), "Cadre intégré 1 à masquer");
        });
        click(cx, w, "preview-proof-mask-frame-0");
        assert!(has(cx, w, "preview-proof-opaque-0") && !has(cx, w, "preview-proof-opaque-1"), "un seul cadre reste ouvert");
        assert_eq!(on(cx, w, |w, _| w.find("preview-proof-fields").role()), Some(gpui_kit::Role::Alert));
        click(cx, w, "preview-proof-mask-frame-0");
        assert!(!has(cx, w, "preview-proof-opaque-0"), "les deux cadres sont couverts");
        assert_eq!(web_proof(cx, &p).unwrap().masks(), open, "les rectangles exacts, rien de plus");
        assert_eq!(on(cx, w, |w, _| w.find("preview-proof-fields").role()), Some(gpui_kit::Role::Status), "{}", label_of(cx, w, "preview-proof-fields"));
        click(cx, w, "preview-proof-attach");
        settle(cx, w, "image et fiche", |cx| draft(cx).len() == 2);
        let png = decode_png(&data_url_bytes(&draft(cx)[1].content).unwrap()).unwrap();
        assert_eq!((png.width, png.height), (iw, ih));
        for r in &open {
            let uncovered: Vec<(u32, u32)> = (r.y..r.y + r.height).flat_map(|y| (r.x..r.x + r.width).map(move |x| (x, y))).filter(|(x, y)| png.pixel(*x, *y) != Some(MASK_COLOR)).collect();
            assert!(uncovered.is_empty(), "cadre {r:?} : {} pixels découverts, dont {:?}", uncovered.len(), uncovered.first());
        }
        assert_eq!(png.pixel(iw / 2, ih / 2), Some(WHITE), "le reste de la page intact");
    }

    /// U79-B01 : la capture vérifiée est refusée (la page bougeait) : l'image est retenue, l'alerte
    /// le dit et propose « Refaire la capture » ; l'ajout est refusé. La capture refaite aboutit :
    /// la ligne redevient un statut et l'ajout passe. Anglais puis français.
    #[gpui_kit::test]
    fn u79b_capture_refusee_puis_refaite_dans_la_vue(cx: &mut TestAppContext) {
        use inser_core::backend::preview::CaptureRefusal;
        let p = ready(cx);
        let w = p.window;
        emit_frame(cx, &p);
        p.engine.set_capture_refusal(Some(CaptureRefusal::Moving));
        capture(cx, &p);
        assert_eq!(on(cx, w, |w, _| w.find("preview-proof-fields").role()), Some(gpui_kit::Role::Alert));
        let alert = label_of(cx, w, "preview-proof-fields");
        assert!(alert.starts_with("The page changed while the image was being taken."), "{alert}");
        assert!(alert.contains("a mask can’t make up for it"), "{alert}");
        assert_eq!(label_of(cx, w, "preview-proof-recapture"), "Capture again");
        with_language(Language::French, || {
            assert!(label_of(cx, w, "preview-proof-fields").starts_with("La page a changé pendant la prise de l’image."));
            assert_eq!(label_of(cx, w, "preview-proof-recapture"), "Refaire la capture");
        });
        click(cx, w, "preview-proof-attach");
        assert!(label_of(cx, w, "preview-proof-notice").starts_with("Input fields may be visible"));
        assert!(draft(cx).is_empty());
        p.engine.set_capture_refusal(None);
        click(cx, w, "preview-proof-recapture");
        settle(cx, w, "capture refaite", |cx| web_proof(cx, &p).is_some_and(|x| !x.capturing() && x.field_block(Default::default()).is_none()));
        render(cx, w);
        assert!(!has(cx, w, "preview-proof-recapture"));
        assert_eq!(on(cx, w, |w, _| w.find("preview-proof-fields").role()), Some(gpui_kit::Role::Status), "{}", label_of(cx, w, "preview-proof-fields"));
        click(cx, w, "preview-proof-attach");
        settle(cx, w, "image et fiche", |cx| draft(cx).len() == 2);
    }

    /// Les touches et le texte transmis à la page de l'onglet, dans l'ordre.
    fn page_inputs(p: &Proofs) -> Vec<EngineCommand> {
        p.engine.commands(p.tab).into_iter().filter(|c| matches!(c, EngineCommand::Key { .. } | EngineCommand::Text(_))).collect()
    }

    /// La largeur du bouton `id` : un libellé visible court (« Masquer ») le garde sous 100 px,
    /// quand son nom complet (« Masquer le cadre 2 ») en demanderait plus de 110.
    fn width_of(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) -> f32 {
        on(cx, window, |w, _| f32::from(w.find(id).bounds().size.width))
    }

    /// Tab jusqu'au bouton `id` (au plus 40 fois) ; `true` s'il a le focus.
    fn tab_to(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) -> bool {
        for _ in 0..40 {
            if on(cx, window, |w, _| w.try_find(id).and_then(|e| e.focused())) == Some(true) {
                return true;
            }
            on(cx, window, |w, cx| w.press("tab", cx));
        }
        false
    }

    fn focus_surface(cx: &mut TestAppContext, p: &Proofs) {
        let pane = p._pane.clone();
        on(cx, p.window, |w, cx| {
            let handle = pane.read(cx).surface_focus().clone();
            w.focus(&handle, cx);
        });
    }

    /// Revue RU79B-R01, blocage 3 : pendant la relecture, Tab et Maj+Tab parcourent ses boutons,
    /// dont le « Masquer » de chaque cadre ; Entrée et Espace les activent ; rien n'est transmis
    /// à la page, ni touche ni texte. Le bouton d'un cadre réduit à une bande, au bord droit ou
    /// au bord inférieur de l'image, reste entier dans l'image. Nom accessible distinct par cadre,
    /// libellé visible court. Hors relecture, rien ne change : Tab va à la page. Anglais et
    /// français.
    #[gpui_kit::test]
    fn u79b2_clavier_de_la_relecture_et_boutons_des_cadres(cx: &mut TestAppContext) {
        let p = ready(cx);
        let w = p.window;
        let v = snap(cx, p.id).unwrap().viewport;
        let (vw, vh) = (v.width as f32, v.height as f32);
        let right = RawFrame { x: vw - 2.0, y: 30.0, width: 2.0, height: 120.0 };
        let bottom = RawFrame { x: vw - 90.0, y: vh - 1.5, width: 90.0, height: 1.5 };
        p.engine.set_fields(Some(RawFieldSurvey { opaque_frames: 2, opaque: vec![right, bottom], ..RawFieldSurvey::default() }));
        emit_frame(cx, &p);
        capture(cx, &p);
        let before = page_inputs(&p);

        // Chaque bouton entier dans l'image, même pour une bande d'un ou deux pixels.
        let image = on(cx, w, |w, _| w.find("preview-proof-image").bounds());
        for id in ["preview-proof-mask-frame-0", "preview-proof-mask-frame-1"] {
            let b = on(cx, w, |w, _| w.find(id).bounds());
            let inside = b.origin.x >= image.origin.x
                && b.origin.y >= image.origin.y
                && b.origin.x + b.size.width <= image.origin.x + image.size.width
                && b.origin.y + b.size.height <= image.origin.y + image.size.height;
            assert!(inside, "{id} {b:?} hors de l'image {image:?}");
        }
        // Noms accessibles distincts, libellé visible court.
        assert_eq!(label_of(cx, w, "preview-proof-mask-frame-0"), "Mask frame 1");
        assert_eq!(label_of(cx, w, "preview-proof-mask-frame-1"), "Mask frame 2");
        assert!(width_of(cx, w, "preview-proof-mask-frame-1") < 100.0, "libellé visible court");
        assert_eq!(label_of(cx, w, "preview-proof-opaque-1"), "Embedded frame 2 to mask");
        with_language(Language::French, || {
            assert_eq!(label_of(cx, w, "preview-proof-mask-frame-0"), "Masquer le cadre 1");
            assert_eq!(label_of(cx, w, "preview-proof-mask-frame-1"), "Masquer le cadre 2");
            assert!(width_of(cx, w, "preview-proof-mask-frame-1") < 100.0, "libellé visible court");
            assert_eq!(label_of(cx, w, "preview-proof-opaque-1"), "Cadre intégré 2 à masquer");
        });

        // Focus dans la page (comme après un clic), puis Tab : la relecture, jamais la page.
        focus_surface(cx, &p);
        assert!(tab_to(cx, w, "preview-proof-mask-frame-0"), "Tab atteint « Masquer » du premier cadre");
        on(cx, w, |w, cx| w.press("tab", cx));
        assert_eq!(on(cx, w, |w, _| w.find("preview-proof-mask-frame-1").focused()), Some(true), "Tab : cadre suivant");
        on(cx, w, |w, cx| w.press("shift-tab", cx));
        assert_eq!(on(cx, w, |w, _| w.find("preview-proof-mask-frame-0").focused()), Some(true), "Maj+Tab : cadre précédent");
        let open = web_proof(cx, &p).unwrap().open_frames(Default::default());
        on(cx, w, |w, cx| w.press("enter", cx));
        render(cx, w);
        assert_eq!(web_proof(cx, &p).unwrap().masks(), vec![open[0]], "Entrée masque le premier cadre");
        focus_surface(cx, &p);
        assert!(tab_to(cx, w, "preview-proof-mask-frame-0"), "le cadre restant");
        assert_eq!(label_of(cx, w, "preview-proof-mask-frame-0"), "Mask frame 1");
        on(cx, w, |w, cx| w.press("space", cx));
        render(cx, w);
        assert_eq!(web_proof(cx, &p).unwrap().masks(), open, "Espace masque le second");
        assert!(!has(cx, w, "preview-proof-opaque-0"));
        // Un texte tapé pendant la relecture, focus sur la surface : il ne part pas non plus.
        focus_surface(cx, &p);
        on(cx, w, |w, cx| {
            w.press("enter", cx);
            w.input("x", cx);
        });
        assert_eq!(on(cx, w, |w, _| w.find("preview-proof-fields").role()), Some(gpui_kit::Role::Status), "{}", label_of(cx, w, "preview-proof-fields"));

        // Hors relecture, rien ne change : Tab va à la page. Son arrivée prouve aussi qu'aucune
        // entrée de la relecture n'attendait dans la file.
        click(cx, w, "preview-proof-cancel");
        assert!(!has(cx, w, "preview-proof-review"));
        focus_surface(cx, &p);
        on(cx, w, |w, cx| w.press("tab", cx));
        settle(cx, w, "Tab transmis hors relecture", |_| page_inputs(&p).len() > before.len());
        assert_eq!(page_inputs(&p)[before.len()..], [EngineCommand::Key { key: Key::Tab, modifiers: Modifiers::default() }], "seule la touche hors relecture est transmise");
        assert_eq!(on(cx, w, |w, _| w.find("preview-surface").focused()), Some(true), "Tab reste à la page");
    }

    /// U23-A01 (recette RC79B-A01, écart E1) : « Masquer » activé au clavier fait disparaître son
    /// bouton ; le focus passe au « Masquer » du cadre suivant, puis, le dernier cadre masqué, à
    /// « Ajouter au brouillon ». Il reste dans la relecture : un Tab y parcourt encore ses boutons.
    #[gpui_kit::test]
    fn u23a01_focus_dans_la_relecture_apres_masquer_au_clavier(cx: &mut TestAppContext) {
        let p = ready(cx);
        let w = p.window;
        let v = snap(cx, p.id).unwrap().viewport;
        let (vw, vh) = (v.width as f32, v.height as f32);
        let a = RawFrame { x: 10.0, y: 30.0, width: vw / 3.0, height: vh / 4.0 };
        let b = RawFrame { x: vw / 2.0, y: vh / 2.0, width: vw / 3.0, height: vh / 4.0 };
        p.engine.set_fields(Some(RawFieldSurvey { opaque_frames: 2, opaque: vec![a, b], ..RawFieldSurvey::default() }));
        emit_frame(cx, &p);
        capture(cx, &p);
        let focused = |cx: &mut TestAppContext, id: &'static str| on(cx, w, |w, _| w.try_find(id).and_then(|e| e.focused())) == Some(true);
        focus_surface(cx, &p);
        assert!(tab_to(cx, w, "preview-proof-mask-frame-0"));
        on(cx, w, |w, cx| w.press("enter", cx));
        render(cx, w);
        assert_eq!(web_proof(cx, &p).unwrap().masks().len(), 1, "Entrée masque le premier cadre");
        assert!(focused(cx, "preview-proof-mask-frame-0"), "focus sur « Masquer » du cadre restant");
        on(cx, w, |w, cx| w.press("space", cx));
        render(cx, w);
        assert_eq!(web_proof(cx, &p).unwrap().masks().len(), 2, "Espace masque le second");
        assert!(focused(cx, "preview-proof-attach"), "focus sur « Ajouter au brouillon »");
        // Toujours dans la relecture : Maj+Tab y recule, rien ne part vers la page.
        let before = page_inputs(&p);
        on(cx, w, |w, cx| w.press("shift-tab", cx));
        assert!(focused(cx, "preview-proof-cancel"), "Maj+Tab : « Annuler »");
        assert_eq!(page_inputs(&p), before);
    }

    /// U23-A02 (relecture RU23-R01, constat 5) : masquer d'abord le second de deux cadres. Son
    /// bouton disparaît ; le focus va au « Masquer » restant, puis, le dernier masqué, à « Ajouter
    /// au brouillon ». Rien ne part vers la page.
    #[gpui_kit::test]
    fn u23a02_focus_apres_masquer_le_second_de_deux_cadres(cx: &mut TestAppContext) {
        let p = ready(cx);
        let w = p.window;
        let v = snap(cx, p.id).unwrap().viewport;
        let (vw, vh) = (v.width as f32, v.height as f32);
        let a = RawFrame { x: 10.0, y: 30.0, width: vw / 3.0, height: vh / 4.0 };
        let b = RawFrame { x: vw / 2.0, y: vh / 2.0, width: vw / 3.0, height: vh / 4.0 };
        p.engine.set_fields(Some(RawFieldSurvey { opaque_frames: 2, opaque: vec![a, b], ..RawFieldSurvey::default() }));
        emit_frame(cx, &p);
        capture(cx, &p);
        let focused = |cx: &mut TestAppContext, id: &'static str| on(cx, w, |w, _| w.try_find(id).and_then(|e| e.focused())) == Some(true);
        focus_surface(cx, &p);
        assert!(tab_to(cx, w, "preview-proof-mask-frame-1"));
        let before = page_inputs(&p);
        on(cx, w, |w, cx| w.press("enter", cx));
        render(cx, w);
        assert_eq!(web_proof(cx, &p).unwrap().masks().len(), 1, "Entrée masque le second cadre");
        assert!(on(cx, w, |w, _| w.try_find("preview-proof-mask-frame-1")).is_none(), "son bouton a disparu");
        assert!(focused(cx, "preview-proof-mask-frame-0"), "focus sur le « Masquer » restant");
        on(cx, w, |w, cx| w.press("enter", cx));
        render(cx, w);
        assert_eq!(web_proof(cx, &p).unwrap().masks().len(), 2);
        assert!(focused(cx, "preview-proof-attach"), "focus sur « Ajouter au brouillon »");
        assert_eq!(page_inputs(&p), before);
    }

    /// U23-A03 (relecture RU23-R02, constat 1) : le moteur dit l'image périmée (ses relances
    /// bornées n'ont rien donné). La ligne d'état ne dit plus « En direct » mais « Image périmée »,
    /// l'image est annoncée figée ; la prochaine image de la vue rétablit « En direct ».
    #[gpui_kit::test]
    fn u23a03_image_perimee_jamais_en_direct(cx: &mut TestAppContext) {
        let p = ready(cx);
        let w = p.window;
        emit_frame(cx, &p);
        assert!(label_of(cx, w, "preview-status").starts_with("Live · "));
        p.engine.emit(p.tab, EngineEvent::Outdated);
        settle(cx, w, "image périmée", |cx| snap(cx, p.id).is_some_and(|s| s.frame_is_stale));
        let line = label_of(cx, w, "preview-status");
        assert!(line.starts_with("Outdated image · ") && !line.contains("Live"), "{line}");
        assert_eq!(label_of(cx, w, "preview-frame"), "Frozen image of the page");
        with_language(Language::French, || {
            let line = label_of(cx, w, "preview-status");
            assert!(line.starts_with("Image périmée · ") && !line.contains("En direct"), "{line}");
        });
        emit_frame(cx, &p);
        assert!(label_of(cx, w, "preview-status").starts_with("Live · "), "remplacée");
    }

    /// U23-A03 (relecture RU23-R02, constat 5) : le masque d'un cadre couvre aussi un autre cadre.
    /// Les deux boutons disparaissent ensemble ; le focus va à un bouton qui existe après l'ajout :
    /// le « Masquer » restant, sinon « Ajouter au brouillon ». Jamais à un bouton disparu.
    #[gpui_kit::test]
    fn u23a03_focus_quand_un_masque_couvre_aussi_un_autre_cadre(cx: &mut TestAppContext) {
        let p = ready(cx);
        let w = p.window;
        let v = snap(cx, p.id).unwrap().viewport;
        let (vw, vh) = (v.width as f32, v.height as f32);
        // `grand` contient `petit` ; `loin` est à part.
        let loin = RawFrame { x: 10.0, y: 10.0, width: vw / 6.0, height: vh / 6.0 };
        let grand = RawFrame { x: vw / 3.0, y: vh / 3.0, width: vw / 2.0, height: vh / 2.0 };
        let petit = RawFrame { x: vw / 2.0, y: vh / 2.0, width: vw / 8.0, height: vh / 8.0 };
        p.engine.set_fields(Some(RawFieldSurvey { opaque_frames: 3, opaque: vec![loin, grand, petit], ..RawFieldSurvey::default() }));
        emit_frame(cx, &p);
        capture(cx, &p);
        let focused = |cx: &mut TestAppContext, id: &'static str| on(cx, w, |w, _| w.try_find(id).and_then(|e| e.focused())) == Some(true);
        let shown = |cx: &mut TestAppContext, id: &'static str| on(cx, w, |w, _| w.try_find(id).is_some());
        assert!(shown(cx, "preview-proof-mask-frame-2"), "trois boutons « Masquer »");
        focus_surface(cx, &p);
        assert!(tab_to(cx, w, "preview-proof-mask-frame-1"));
        let before = page_inputs(&p);
        on(cx, w, |w, cx| w.press("enter", cx));
        render(cx, w);
        assert_eq!(web_proof(cx, &p).unwrap().masks().len(), 1, "Entrée masque le grand cadre");
        assert!(!shown(cx, "preview-proof-mask-frame-1"), "le grand et le petit cadre sont couverts : un seul bouton reste");
        assert!(focused(cx, "preview-proof-mask-frame-0"), "focus sur le « Masquer » restant");
        on(cx, w, |w, cx| w.press("enter", cx));
        render(cx, w);
        assert_eq!(web_proof(cx, &p).unwrap().masks().len(), 2);
        assert!(focused(cx, "preview-proof-attach"), "focus sur « Ajouter au brouillon »");
        assert_eq!(page_inputs(&p), before);
    }

    /// U23-A03 : deux cadres, le premier contient le second. Le masquer couvre les deux : le focus
    /// va directement à « Ajouter au brouillon ».
    #[gpui_kit::test]
    fn u23a03_focus_quand_le_masque_couvre_tous_les_cadres(cx: &mut TestAppContext) {
        let p = ready(cx);
        let w = p.window;
        let v = snap(cx, p.id).unwrap().viewport;
        let (vw, vh) = (v.width as f32, v.height as f32);
        let grand = RawFrame { x: vw / 4.0, y: vh / 4.0, width: vw / 2.0, height: vh / 2.0 };
        let petit = RawFrame { x: vw / 3.0, y: vh / 3.0, width: vw / 8.0, height: vh / 8.0 };
        p.engine.set_fields(Some(RawFieldSurvey { opaque_frames: 2, opaque: vec![grand, petit], ..RawFieldSurvey::default() }));
        emit_frame(cx, &p);
        capture(cx, &p);
        let focused = |cx: &mut TestAppContext, id: &'static str| on(cx, w, |w, _| w.try_find(id).and_then(|e| e.focused())) == Some(true);
        focus_surface(cx, &p);
        assert!(tab_to(cx, w, "preview-proof-mask-frame-0"));
        on(cx, w, |w, cx| w.press("enter", cx));
        render(cx, w);
        assert_eq!(web_proof(cx, &p).unwrap().masks().len(), 1);
        assert!(on(cx, w, |w, _| w.try_find("preview-proof-mask-frame-0")).is_none(), "plus aucun bouton « Masquer »");
        assert!(focused(cx, "preview-proof-attach"), "focus sur « Ajouter au brouillon »");
    }

    // ---------- U79-B03 : Retina, bouton « Masquer » borné ----------

    /// Une image blanche de `size` pixels, distincte de toutes les précédentes ; l'attente porte
    /// sur cette image-ci.
    fn emit_sized(cx: &mut TestAppContext, p: &Proofs, (w, h): (u32, u32)) {
        let mut image = RgbaImage::filled(w, h, WHITE);
        let [_, a, b, c] = SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed).to_be_bytes();
        image.fill(PixelRect { x: w - 1, y: h - 1, width: 1, height: 1 }, [a, b, c, 255]);
        let png = encode_png(&image);
        p.engine.emit(p.tab, EngineEvent::Frame { png: png.clone(), ack: 1 });
        settle(cx, p.window, "image synthétique", |cx| snap(cx, p.id).and_then(|s| s.frame).is_some_and(|f| *f.png == *png));
    }

    fn clip_frames(cx: &mut TestAppContext, p: &Proofs) -> usize {
        web_proof(cx, p).and_then(|x| x.clip().map(|c| c.frames().len())).unwrap_or(0)
    }

    /// Revue RU79B-R02, blocage 1, dans la vraie vue : à 200 %, la capture vérifiée a deux fois la
    /// résolution des images de la prise. Les flèches changent d'image dans les deux sens ; le
    /// masque posé suit dans le repère de chaque image de la même page à la même position ; sur
    /// une image défilée, il est retiré et la relecture le dit, en anglais et en français, le
    /// champ restant masqué d'office.
    #[gpui_kit::test]
    fn u79b3_retina_fleches_de_la_prise_dans_la_vue(cx: &mut TestAppContext) {
        use inser_core::backend::preview::SurveyPage;
        let p = ready(cx);
        let w = p.window;
        let now = Rc::new(Cell::new(T0));
        let clock = now.clone();
        cx.update(|cx| PreviewTabs::global(cx).update(cx, |t, _| t.set_clock(Some(Rc::new(move || clock.get())))));
        let v = snap(cx, p.id).unwrap().viewport;
        let (vw, vh) = (v.width, v.height);
        let survey = |scroll_y: f64| RawFieldSurvey {
            fields: vec![RawField { id: 1, x: 20.0, y: 40.0, width: 100.0, height: 20.0 }],
            page: Some(SurveyPage { document: 3.0, width: f64::from(vw), height: f64::from(vh), scroll_x: 0.0, scroll_y }),
            ..RawFieldSurvey::default()
        };
        p.engine.set_fields(Some(survey(0.0)));
        emit_sized(cx, &p, (vw * 2, vh * 2));
        click(cx, w, "preview-proof");
        click(cx, w, "preview-proof-record");
        settle(cx, w, "capture vérifiée", |cx| web_proof(cx, &p).is_some_and(|x| !x.capturing()));
        assert_eq!(web_proof(cx, &p).unwrap().bounds(), Some((vw * 2, vh * 2)), "capture vérifiée à 200 %");
        now.set(T0 + 300);
        emit_sized(cx, &p, (vw, vh));
        settle(cx, w, "deuxième image de la prise", |cx| clip_frames(cx, &p) == 2);
        now.set(T0 + 600);
        p.engine.set_fields(Some(survey(120.0)));
        emit_sized(cx, &p, (vw, vh));
        settle(cx, w, "troisième image, défilée", |cx| clip_frames(cx, &p) == 3);
        click(cx, w, "preview-proof-stop");
        assert!(has(cx, w, "preview-proof-review"));
        let mask = PixelRect { x: 100, y: 60, width: 80, height: 40 };
        let id = p.id;
        cx.update(|cx| PreviewTabs::global(cx).update(cx, |t, cx| t.update_proof(id, |x| x.add_mask(mask), cx)));
        render(cx, w);

        // 2× → 1× : le masque suit, divisé par deux ; aucune alerte.
        click(cx, w, "preview-proof-clip-next");
        assert_eq!(label_of(cx, w, "preview-proof-clip-frame"), "Frame 2 of 3");
        let proof = web_proof(cx, &p).unwrap();
        assert_eq!(proof.bounds(), Some((vw, vh)));
        assert_eq!(proof.masks(), vec![PixelRect { x: 50, y: 30, width: 40, height: 20 }]);
        assert!(label_of(cx, w, "preview-proof-image").contains(&format!("{vw} × {vh} pixels")), "{}", label_of(cx, w, "preview-proof-image"));
        assert!(!has(cx, w, "preview-proof-image-note"));
        // 1× → 2× : retour exact.
        click(cx, w, "preview-proof-clip-prev");
        assert_eq!(label_of(cx, w, "preview-proof-clip-frame"), "Frame 1 of 3");
        assert_eq!(web_proof(cx, &p).unwrap().masks(), vec![mask]);
        assert_eq!(web_proof(cx, &p).unwrap().bounds(), Some((vw * 2, vh * 2)));
        // Image défilée : masque retiré, et c'est dit. La page a un champ : l'image de la prise se
        // regarde mais ne part pas, et la raison se lit (recette RC79B-A01).
        click(cx, w, "preview-proof-clip-next");
        click(cx, w, "preview-proof-clip-next");
        assert_eq!(label_of(cx, w, "preview-proof-clip-frame"), "Frame 3 of 3");
        assert!(web_proof(cx, &p).unwrap().masks().is_empty(), "jamais un masque décalé");
        assert_eq!(on(cx, w, |w, _| w.find("preview-proof-image-note").role()), Some(gpui_kit::Role::Alert));
        assert_eq!(label_of(cx, w, "preview-proof-image-note"), "Your marks were removed: this image doesn’t show the page at the same place. Place them again.");
        assert_eq!(label_of(cx, w, "preview-proof-fields"), "A recording image can be viewed but not added: its input fields can’t be checked. Adding the image or the recording is blocked: a mask can’t make up for it. Remove them or capture again.");
        assert!(has(cx, w, "preview-proof-recapture"), "« Refaire la capture » est proposé");
        with_language(Language::French, || {
            assert_eq!(label_of(cx, w, "preview-proof-image-note"), "Tes marques ont été retirées : cette image ne montre pas la page au même endroit. Pose-les de nouveau.");
            assert_eq!(label_of(cx, w, "preview-proof-fields"), "Une image d’enregistrement se regarde mais ne s’ajoute pas : ses champs de saisie ne peuvent pas être vérifiés. L’ajout de l’image ou de l’enregistrement est bloqué : un masque n’y supplée pas. Retire-les ou refais la capture.");
        });
    }

    /// Le bouton `id` entier dans l'image `image`.
    fn inside(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str, image: Bounds<Pixels>) {
        let b = on(cx, window, |w, _| w.find(id).bounds());
        let ok = b.origin.x >= image.origin.x
            && b.origin.y >= image.origin.y
            && b.origin.x + b.size.width <= image.origin.x + image.size.width
            && b.origin.y + b.size.height <= image.origin.y + image.size.height;
        assert!(ok, "{id} {b:?} hors de l'image {image:?}");
    }

    /// Revue RU79B-R02, blocage 3, dans la vraie vue : une image affichée sur 100 points de large,
    /// une bande au bord inférieur et une bande au milieu, toutes deux entre x = 50 et 54. Chaque
    /// « Masquer » reste entier dans l'image, en anglais et en français, et pose son cadre.
    #[gpui_kit::test]
    fn u79b3_bouton_masquer_borne_sur_une_image_de_100_points(cx: &mut TestAppContext) {
        let p = ready(cx);
        let w = p.window;
        let v = snap(cx, p.id).unwrap().viewport;
        // Image de 100 × 260 pixels, affichée à l'échelle 1 : 100 points de large.
        let (kx, ky) = (v.width as f32 / 100.0, v.height as f32 / 260.0);
        let bottom = RawFrame { x: 50.0 * kx, y: (260.0 - 1.5) * ky, width: 4.0 * kx, height: 1.5 * ky };
        let middle = RawFrame { x: 50.0 * kx, y: 100.0 * ky, width: 4.0 * kx, height: 60.0 * ky };
        p.engine.set_fields(Some(RawFieldSurvey { opaque_frames: 2, opaque: vec![bottom, middle], ..RawFieldSurvey::default() }));
        emit_sized(cx, &p, (100, 260));
        capture(cx, &p);
        let image = on(cx, w, |w, _| w.find("preview-proof-image").bounds());
        assert!((f32::from(image.size.width) - 102.0).abs() < 0.5, "100 points plus la bordure : {image:?}");
        let open = web_proof(cx, &p).unwrap().open_frames(Default::default());
        assert_eq!(open.len(), 2, "{open:?}");
        assert!(open.iter().all(|r| r.x >= 49 && r.x + r.width <= 55), "bandes entre x = 50 et 54 : {open:?}");
        for _ in 0..2 {
            render(cx, w);
        }
        inside(cx, w, "preview-proof-mask-frame-0", image);
        inside(cx, w, "preview-proof-mask-frame-1", image);
        with_language(Language::French, || {
            for _ in 0..2 {
                render(cx, w);
            }
            // Les textes plus longs au-dessus déplacent l'image : ses bornes en français.
            let image = on(cx, w, |w, _| w.find("preview-proof-image").bounds());
            inside(cx, w, "preview-proof-mask-frame-0", image);
            inside(cx, w, "preview-proof-mask-frame-1", image);
        });
        click(cx, w, "preview-proof-mask-frame-0");
        click(cx, w, "preview-proof-mask-frame-0");
        assert_eq!(web_proof(cx, &p).unwrap().masks().len(), 2, "chaque bouton pose son cadre");
        assert!(!has(cx, w, "preview-proof-opaque-0"));
    }
}

/// Revue RU79B-R02, blocage 3 : image de 100 points, bouton de 70 × 24. Bandes aux quatre bords et
/// au milieu (entre x = 50 et 54) : le bouton reste entier dans l'image. Plus étroite que le
/// bouton, l'image le garde contre son bord gauche (limite documentée).
#[test]
fn u79b3_position_du_bouton_masquer_bornee() {
    let (image, button) = ((100.0, 260.0), (70.0, 24.0));
    let bands = [
        ("gauche", (0.0, 20.0, 4.0, 200.0)),
        ("droite", (96.0, 20.0, 100.0, 200.0)),
        ("haut", (50.0, 0.0, 54.0, 1.5)),
        ("bas", (50.0, 258.5, 54.0, 260.0)),
        ("milieu", (50.0, 100.0, 54.0, 160.0)),
        ("coin bas droit", (96.0, 258.5, 100.0, 260.0)),
    ];
    for (name, band) in bands {
        let (x, y) = proof::mask_button_origin(band, image, button);
        assert!(x >= 0.0 && x + button.0 <= image.0 && y >= 0.0 && y + button.1 <= image.1, "{name} : ({x}, {y})");
    }
    // Avec la place, le bouton reste au coin du cadre.
    assert_eq!(proof::mask_button_origin((10.0, 10.0, 40.0, 40.0), image, button), (12.0, 12.0));
    assert_eq!(proof::mask_button_origin((50.0, 200.0, 98.0, 250.0), image, button), (26.0, 224.0));
    // Image plus étroite que le bouton : contre le bord gauche.
    assert_eq!(proof::mask_button_origin((50.0, 10.0, 54.0, 40.0), (60.0, 260.0), button).0, 0.0);
}

/// DEV-INS-323 : l'avis de blocage, en anglais et en français, et l'accord donné au clic.
#[gpui_kit::test]
fn dev_ins_323_avis_de_blocage_et_accord_en_et_fr(cx: &mut TestAppContext) {
    let env = setup(cx, true);
    let id = cx.update(|cx| open_verified(cx, "desk-a", link("desk-a", 3000)));
    let (window, _pane) = mount(cx, id, "desk-a");
    settle(cx, window, "en direct", |cx| live(cx, id));
    assert!(!has(cx, window, "preview-outside"));
    let tab = snap(cx, id).unwrap().tab;
    env.engine.emit(tab, EngineEvent::HostRequested("polices.invalid".into(), 443));
    settle(cx, window, "avis", |cx| has(cx, window, "preview-outside"));
    assert_eq!(label_of(cx, window, "preview-outside"), "Blocked: this page tried to reach polices.invalid.");
    with_language(Language::French, || {
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find("preview-outside").label(), Some("Bloqué : cette page a voulu joindre polices.invalid."));
            assert_eq!(w.find("preview-outside-allow").label(), Some("Autoriser pour cet onglet"));
            assert_eq!(w.find("preview-outside-dismiss").label(), Some("Masquer et garder bloqué"));
        })
        .unwrap();
    });
    cx.update_window(window, |_, w, cx| w.click("preview-outside-allow", cx)).unwrap();
    settle(cx, window, "autorisé", |cx| live(cx, id) && snap(cx, id).unwrap().outside.allowed);
    assert!(!has(cx, window, "preview-outside"));
    assert!(label_of(cx, window, "preview-status").contains("other sites allowed"));
    assert_eq!(env.engine.launches_of(tab).len(), 2);
}

/// DEV-INS-307 : le bandeau dit qui agit ; un clic dans la page prend la main sans y arriver ; le
/// clavier suffit pour la rendre ; aucun accord ne s'offre dans cet onglet.
#[gpui_kit::test]
fn dev_ins_307_bandeau_de_l_agent_en_et_fr(cx: &mut TestAppContext) {
    let env = setup(cx, true);
    let id = cx.update(|cx| inser_agents::review::preview::double::open_driven(cx, "desk-a", link("desk-a", 3000), &[3000]));
    let (window, _pane) = mount(cx, id, "desk-a");
    settle(cx, window, "page de l'agent", |cx| live(cx, id));
    assert_eq!(label_of(cx, window, "preview-agent"), "The agent is driving this page");
    let tab = snap(cx, id).unwrap().tab;
    let clicks = |env: &Env| env.engine.commands(tab).iter().filter(|c| matches!(c, EngineCommand::Click { .. })).count();
    on(cx, window, |w, cx| w.click_at("preview-surface", point(px(40.0), px(60.0)), cx));
    settle(cx, window, "main prise", |cx| has(cx, window, "preview-agent-return"));
    assert_eq!(clicks(&env), 0, "le clic qui prend la main n'atteint pas la page");
    assert!(!has(cx, window, "preview-agent-take"));

    // La page demande un autre site : dit, sans bouton pour l'autoriser.
    env.engine.emit(tab, EngineEvent::HostRequested("polices.invalid".into(), 443));
    settle(cx, window, "avis", |cx| has(cx, window, "preview-outside"));
    assert!(!has(cx, window, "preview-outside-allow") && has(cx, window, "preview-outside-dismiss"));

    with_language(Language::French, || {
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find("preview-agent").label(), Some("Tu as la main. L’agent attend."));
            assert_eq!(w.find("preview-agent-return").label(), Some("Rendre la main"));
            assert_eq!(w.find("preview-agent-stop").label(), Some("Arrêter"));
        }).unwrap();
    });
    on(cx, window, |w, cx| w.click("preview-agent-return", cx));
    settle(cx, window, "main rendue", |cx| has(cx, window, "preview-agent-take"));
    on(cx, window, |w, cx| w.click("preview-agent-stop", cx));
    settle(cx, window, "arrêté", |cx| has(cx, window, "preview-gone"));

    // L'onglet de l'utilisateur n'a pas de bandeau.
    let mine = cx.update(|cx| open_verified(cx, "desk-a", link("desk-a", 3000)));
    let (window, _pane) = mount(cx, mine, "desk-a");
    settle(cx, window, "page de l'utilisateur", |cx| live(cx, mine));
    assert!(!has(cx, window, "preview-agent"));
}

/// DEV-INS-307 : une espace frappée est une touche (un bouton y répond) et reste une espace dans un
/// champ. Un fichier refusé se dit hors de la page, et l'avis se masque.
#[gpui_kit::test]
fn dev_ins_307_espace_en_touche_et_fichier_refuse_en_et_fr(cx: &mut TestAppContext) {
    let env = setup(cx, true);
    let id = cx.update(|cx| open_verified(cx, "desk-a", link("desk-a", 3000)));
    let (window, _pane) = mount(cx, id, "desk-a");
    settle(cx, window, "en direct", |cx| live(cx, id));
    let tab = snap(cx, id).unwrap().tab;
    on(cx, window, |w, cx| w.click_at("preview-surface", point(px(21.0), px(31.0)), cx));
    for text in ["a", " ", "b"] {
        on(cx, window, |w, cx| w.input(text, cx));
    }
    settle(cx, window, "texte transmis", |cx| marker(cx, id).contains("|a b|"));
    let spaces: Vec<_> = env.engine.commands(tab).into_iter().filter(|c| matches!(c, EngineCommand::Key { key: Key::Space, .. }) || *c == EngineCommand::Text(" ".into())).collect();
    assert_eq!(spaces, [EngineCommand::Key { key: Key::Space, modifiers: Modifiers::default() }]);

    assert!(!has(cx, window, "preview-download"));
    env.engine.emit(tab, EngineEvent::DownloadRefused { name: "rapport.csv".into() });
    settle(cx, window, "avis", |cx| has(cx, window, "preview-download"));
    assert_eq!(label_of(cx, window, "preview-download"), "Download blocked: rapport.csv. The preview never saves files.");
    with_language(Language::French, || {
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find("preview-download").label(), Some("Téléchargement bloqué : rapport.csv. L’aperçu n’enregistre aucun fichier."));
            assert_eq!(w.find("preview-download-dismiss").label(), Some("Masquer"));
        }).unwrap();
    });
    on(cx, window, |w, cx| w.click("preview-download-dismiss", cx));
    settle(cx, window, "avis masqué", |cx| !has(cx, window, "preview-download"));
}

/// DEV-INS-307 : un fichier demandé comme première adresse : ni « En direct », ni « Image figée ». L'avis
/// qui le nomme reste. Une entrée abandonnée avant d'atteindre la page se dit aussi.
#[gpui_kit::test]
fn dev_ins_307_premiere_adresse_sans_page_en_et_fr(cx: &mut TestAppContext) {
    let env = setup(cx, true);
    env.engine.set_blank("http://127.0.0.1:3000", true);
    let id = cx.update(|cx| open_verified(cx, "desk-a", link("desk-a", 3000)));
    let (window, pane) = mount(cx, id, "desk-a");
    settle(cx, window, "sans page", |cx| snap(cx, id).is_some_and(|s| s.outcomes.unopened == 1));
    let tab = snap(cx, id).unwrap().tab;
    env.engine.emit(tab, EngineEvent::DownloadRefused { name: "rapport.csv".into() });
    settle(cx, window, "avis", |cx| has(cx, window, "preview-download"));
    assert!(label_of(cx, window, "preview-status").starts_with("No page · "), "{}", label_of(cx, window, "preview-status"));
    assert!(label_of(cx, window, "preview-frozen").contains("returned no page"));
    with_language(Language::French, || {
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.find("preview-status").label().unwrap().starts_with("Aucune page · "));
        }).unwrap();
    });

    assert!(label_of(cx, window, "preview-status").ends_with(" · verified link"));

    // Une autre adresse se saisit d'ici, comme sur une page.
    env.engine.set_blank("http://127.0.0.1:3000", false);
    let focused = on(cx, window, |w, cx| {
        w.focus(&pane.read(cx).surface.clone(), cx);
        w.press(&secondary("ctrl-l"), cx);
        pane.read(cx).address.focus_handle(cx).is_focused(w)
    });
    assert!(focused, "l'adresse se modifie");
    on(cx, window, |w, cx| {
        pane.read(cx).address.clone().update(cx, |i, cx| i.set_value("/next", w, cx));
        w.press("enter", cx);
    });
    settle(cx, window, "en direct", |cx| live(cx, id));
    assert_eq!(snap(cx, id).unwrap().url, "http://127.0.0.1:3000/next");
    env.engine.emit(tab, EngineEvent::InputDropped(inser_core::backend::preview::InputRefusal::Moved));
    settle(cx, window, "geste abandonné", |cx| has(cx, window, "preview-notice"));
    assert_eq!(label_of(cx, window, "preview-notice"), "The page changed before your action reached it. Try again.");
}
