//! US24 · T121 : la preuve web dans la vue d'aperçu montée (640 × 480), sur le contrat natif et le
//! double synthétique `FakeEngine`. Aucun navigateur, processus, réseau, presse-papiers ni capture
//! réelle : les images sont des PNG synthétiques émis par le double.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, App, Entity, Focusable as _, TestAppContext, Window, WindowBounds, WindowOptions, point, size};
use inser_agents::compose::attachments::web_proof::{MediaSupport, data_url_bytes};
use inser_agents::compose::drafts::{DraftFile, DraftsStore};
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::review::preview::double::{FakeControl, FakeEngine};
use inser_agents::review::preview::{PreviewTabs, open_verified, set_preview_host};
use inser_core::backend::preview::proof::{MASK_COLOR, RgbaImage, apng_frames, decode_png, encode_png};
use inser_core::backend::preview::{DiagnosticLevel, EngineCapabilities, EngineCommand, EngineEvent, PreviewHost, PreviewStatus, RawElement, TabId, TabSnapshot};
use inser_core::i18n::{Language, with_language};
use inser_core::session_panel::servers::{LinkMode, ProcessIdentity, VerifiedLink};
use inser_core::{Core, Paths};

use super::super::PreviewPane;
use super::*;
use crate::thread::attachments::set_proof_media_support;

const T0: i64 = 1_800_000_000_000;

struct Env {
    _dir: tempfile::TempDir,
    _core: Arc<Core>,
    engine: FakeControl,
    clock: Rc<Cell<i64>>,
    id: u64,
    tab: TabId,
    window: AnyWindowHandle,
    _pane: Entity<PreviewPane>,
}

fn options() -> WindowOptions {
    WindowOptions { window_bounds: Some(WindowBounds::Windowed(gpui_kit::Bounds { origin: Default::default(), size: size(px(640.0), px(480.0)) })), ..Default::default() }
}

fn render(cx: &mut TestAppContext, window: AnyWindowHandle) {
    cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
    cx.run_until_parked();
}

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

fn click(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) {
    on(cx, window, |w, cx| w.click(id, cx));
    render(cx, window);
}

fn draft(cx: &mut TestAppContext) -> Vec<DraftFile> {
    cx.update(|cx| DraftsStore::global(cx).read(cx).draft("desk-a").files)
}

fn text(file: &DraftFile) -> String {
    String::from_utf8(data_url_bytes(&file.content).unwrap()).unwrap()
}

fn button() -> RawElement {
    RawElement { tag: "button".into(), role: None, name: Some("Save".into()), x: 40.0, y: 30.0, width: 60.0, height: 20.0 }
}

/// Une page synthétique en direct : moteur double, image 320 × 200, taille de surface stable.
fn ready(cx: &mut TestAppContext, caps: EngineCapabilities) -> Env {
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let core = Arc::new(Core::new(Paths { data_dir: Some(dir.path().join("roaming")), local_data_dir: Some(dir.path().join("local")) }).unwrap());
    let (engine, control) = FakeEngine::new(caps);
    let host = Arc::new(PreviewHost::new(Ok(Arc::new(engine)), dir.path().join("profiles")));
    let clock = Rc::new(Cell::new(T0));
    let now = clock.clone();
    cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_local_store(cx, LocalStore::memory());
        cx.set_global(inser_ui::core::CoreHandle(core.clone()));
        inser_agents::review::tabs::ReviewTabs::init(cx);
        set_preview_host(cx, Some(host.clone()));
        PreviewTabs::global(cx).update(cx, |p, _| p.set_clock(Some(Rc::new(move || now.get()))));
    });
    let link = VerifiedLink {
        url: "http://127.0.0.1:3000/form?user=alice".into(),
        mode: LinkMode::Verified,
        task_id: "desk-a".into(),
        process: Some(ProcessIdentity { pid: 3000, started: 1 }),
        checked_at_ms: inser_agents::now_ms(),
    };
    let id = cx.update(|cx| open_verified(cx, "desk-a", link));
    let (window, pane) = cx.update(|cx| gpui_kit::open_window(options(), cx, |w, cx| cx.new(|cx| PreviewPane::new(id, "desk-a", w, cx))).unwrap());
    settle(cx, window, "en direct et à la taille de la surface", |cx| snap(cx, id).is_some_and(|s| s.status == PreviewStatus::Live && s.viewport.width < 640));
    let tab = snap(cx, id).unwrap().tab;
    let env = Env { _dir: dir, _core: core, engine: control, clock, id, tab, window, _pane: pane };
    emit_frame(cx, &env, [250, 250, 250, 255]);
    env
}

fn emit_frame(cx: &mut TestAppContext, env: &Env, color: [u8; 4]) {
    let png = encode_png(&RgbaImage::filled(320, 200, color));
    env.engine.emit(env.tab, EngineEvent::Frame { png: png.clone(), ack: 1 });
    settle(cx, env.window, "image synthétique", |cx| snap(cx, env.id).and_then(|s| s.frame).is_some_and(|f| *f.png == *png));
}

fn pick_in_page(cx: &mut TestAppContext, env: &Env) {
    on(cx, env.window, |w, cx| w.click_at("preview-surface", point(px(61.0), px(41.0)), cx));
    settle(cx, env.window, "relecture", |cx| has(cx, env.window, "preview-proof-review"));
    answered(cx, env);
}

/// La capture vérifiée demandée par le geste précédent est revenue : avant elle, l'ajout est refusé
/// et un changement du moteur porterait sur elle.
fn answered(cx: &mut TestAppContext, env: &Env) {
    settle(cx, env.window, "capture vérifiée", |cx| cx.update(|cx| PreviewTabs::global(cx).read(cx).entry(env.id).and_then(|e| e.proof()).is_some_and(|p| !p.capturing())));
}

#[gpui_kit::test]
fn dev_ins_168_consigne_facultative_du_bouton_lue_masquee_puis_jointe(cx: &mut TestAppContext) {
    let env = ready(cx, EngineCapabilities::full("fake").with_proof(true, true));
    let w = env.window;
    env.engine.set_element(Some(button()));
    click(cx, w, "preview-proof");
    click(cx, w, "preview-proof-pick");
    pick_in_page(cx, &env);
    assert!(has(cx, w, "preview-proof-instruction"), "aucun champ de consigne dans la relecture");
    click(cx, w, "preview-proof-instruction");
    on(cx, w, |w, cx| w.input("Agrandir le bouton. TOKEN=ABRICOT", cx));
    render(cx, w);
    let expected = cx.update(|cx| {
        let proof = PreviewTabs::global(cx).read(cx).entry(env.id).unwrap().proof().unwrap().sheet().unwrap();
        sheet_text(&proof, 1).0
    });
    assert!(expected.contains("Agrandir le bouton. TOKEN=***"));
    assert!(!expected.contains("ABRICOT"));
    assert!(draft(cx).is_empty());
    assert!(!env.engine.commands(env.tab).iter().any(|c| matches!(c, EngineCommand::Text(_) | EngineCommand::Click { .. })));
    click(cx, w, "preview-proof-attach");
    settle(cx, w, "fiche ajoutée", |cx| !draft(cx).is_empty());
    assert_eq!(text(&draft(cx)[0]), expected);
}

#[gpui_kit::test]
fn dev_ins_168_zone_clavier_et_consentement_sur_la_fiche(cx: &mut TestAppContext) {
    let env = ready(cx, EngineCapabilities::full("fake").with_proof(true, true));
    let w = env.window;
    click(cx, w, "preview-proof");
    click(cx, w, "preview-proof-capture");
    answered(cx, &env);
    assert!(label_of(cx, w, "preview-proof-image").contains("no marks."));
    with_language(Language::French, || assert!(label_of(cx, w, "preview-proof-image").contains("aucune marque.")));
    let image = on(cx, w, |w, _| w.find("preview-proof-image").bounds());
    on(cx, w, |w, cx| w.drag(image.origin + point(px(8.), px(8.)), image.origin + point(px(60.), px(50.)), cx));
    render(cx, w);
    assert!(cx.update(|cx| env._pane.read(cx).web_proof(cx).unwrap().crop().is_some()));
    let field = cx.update(|cx| env._pane.read(cx).proof.instruction.as_ref().unwrap().input.clone());
    let surface = cx.update(|cx| env._pane.read(cx).surface_focus().clone());
    on(cx, w, |w, cx| w.focus(&surface, cx));
    let focused = |cx: &mut TestAppContext| on(cx, w, |w, cx| field.read(cx).focus_handle(cx).is_focused(w));
    for _ in 0..15 {
        if focused(cx) { break; }
        on(cx, w, |w, cx| w.press("tab", cx));
    }
    assert!(focused(cx), "Tab doit atteindre la consigne");
    on(cx, w, |w, cx| w.input("Aligner", cx));
    on(cx, w, |w, cx| w.press("enter", cx));
    on(cx, w, |w, cx| w.input("à gauche", cx));
    on(cx, w, |w, cx| w.press("tab", cx));
    assert!(!focused(cx), "Tab doit quitter la consigne");
    on(cx, w, |w, cx| w.press("shift-tab", cx));
    assert!(focused(cx));
    assert_eq!(cx.update(|cx| field.read(cx).value().to_string()), "Aligner\nà gauche");
    assert!(draft(cx).is_empty());
    on(cx, w, |w, cx| w.scroll("preview-proof-image", gpui_kit::ScrollDelta::Pixels(point(px(0.), px(-145.))), cx));
    render(cx, w);
    click(cx, w, "preview-proof-send-sheet");
    assert_eq!(on(cx, w, |w, _| w.find("preview-proof-attach").disabled()), Some(true));
    assert!(!has(cx, w, "preview-proof-sheet"));
    assert!(label_of(cx, w, "preview-proof-notice").contains("Select Sheet"));
    with_language(Language::French, || {
        assert!(label_of(cx, w, "preview-proof-notice").contains("Coche Fiche"));
    });
    assert_eq!(cx.update(|cx| field.read(cx).value().to_string()), "Aligner\nà gauche");
    click(cx, w, "preview-proof-send-sheet");
    assert!(has(cx, w, "preview-proof-sheet"));
    click(cx, w, "preview-proof-attach");
    settle(cx, w, "consigne de la zone jointe", |cx| !draft(cx).is_empty());
    assert!(text(&draft(cx)[0]).contains("    Aligner\n    à gauche\n"));
    assert!(!env.engine.commands(env.tab).iter().any(|c| matches!(c, EngineCommand::Key { .. } | EngineCommand::Text(_))));
}

#[gpui_kit::test]
fn dev_ins_168_abandon_pendant_encodage_ne_joint_rien_ne_ferme_pas_la_preuve_suivante(cx: &mut TestAppContext) {
    let env = ready(cx, EngineCapabilities::full("fake").with_proof(true, true));
    let w = env.window;
    click(cx, w, "preview-proof");
    click(cx, w, "preview-proof-capture");
    answered(cx, &env);
    click(cx, w, "preview-proof-instruction");
    on(cx, w, |w, cx| w.input("Une première consigne", cx));
    cx.update(|cx| env._pane.update(cx, |p, cx| {
        p.proof_attach(cx);
        assert!(p.proof.attaching);
        p.proof_discard(cx);
        p.proof_start(Lucide::Camera, cx);
    }));
    settle(cx, w, "ancien ajout terminé", |cx| cx.update(|cx| !env._pane.read(cx).proof.attaching));
    assert!(draft(cx).is_empty());
    assert!(has(cx, w, "preview-proof-review"));
    assert!(cx.update(|cx| env._pane.read(cx).proof.instruction.as_ref().unwrap().input.read(cx).value().is_empty()));
}

/// AC-24.1 et SC-024 : pointer le bouton décalé, annoter sa zone, masquer une valeur, choisir
/// l'erreur réseau ; la fiche du brouillon porte origine, dimensions, élément, instant et extrait
/// relu, sans paramètre privé, requête non choisie, en-tête ni corps.
#[gpui_kit::test]
fn us24_element_annotation_erreur_choisie_et_brouillon(cx: &mut TestAppContext) {
    let env = ready(cx, EngineCapabilities::full("fake").with_proof(true, true));
    let w = env.window;
    env.engine.set_element(Some(button()));
    env.engine.emit(env.tab, EngineEvent::RequestFailed { method: "GET".into(), url: "http://127.0.0.1:3000/api/save?session=abc123".into(), status: Some(500), failure: None, at_ms: T0 + 1 });
    env.engine.emit(env.tab, EngineEvent::RequestFailed { method: "GET".into(), url: "http://127.0.0.1:3000/api/other?id=9".into(), status: Some(404), failure: None, at_ms: T0 + 2 });
    env.engine.emit(env.tab, EngineEvent::Console { level: DiagnosticLevel::Error, text: "Save failed".into(), at_ms: T0 + 3 });
    settle(cx, w, "diagnostics", |cx| snap(cx, env.id).is_some_and(|s| s.diagnostics.len() == 3));

    // Entrée compacte, puis actions progressives.
    assert_eq!(label_of(cx, w, "preview-proof"), "Prepare a proof for the draft");
    assert!(!has(cx, w, "preview-proof-tray"));
    click(cx, w, "preview-proof");
    assert!(has(cx, w, "preview-proof-pick") && has(cx, w, "preview-proof-capture") && has(cx, w, "preview-proof-record"));
    assert!(!has(cx, w, "preview-proof-unavailable"));
    click(cx, w, "preview-proof-pick");
    assert_eq!(label_of(cx, w, "preview-proof-hint"), "Click an element in the page. Esc cancels.");
    pick_in_page(cx, &env);
    let commands = env.engine.commands(env.tab);
    assert!(commands.iter().any(|c| matches!(c, EngineCommand::Pick { x, y, .. } if (x - 60.0).abs() < 1.5 && (y - 40.0).abs() < 1.5)));
    assert!(!commands.iter().any(|c| matches!(c, EngineCommand::Click { .. })), "le clic de sélection n'atteint pas la page");
    assert!(label_of(cx, w, "preview-proof-target").contains("button “Save”"));
    assert!(label_of(cx, w, "preview-proof-title").contains("http://127.0.0.1:3000"));

    // Erreurs : aucune cochée d'office, la 500 est choisie.
    on(cx, w, |w, _| {
        assert_eq!(w.find("preview-proof-diag-0").checked(), Some(false));
        assert_eq!(w.find("preview-proof-diag-1").checked(), Some(false));
    });
    click(cx, w, "preview-proof-diag-0");
    on(cx, w, |w, _| assert_eq!(w.find("preview-proof-diag-0").checked(), Some(true)));

    // Masque glissé sur l'image finale, projection désactivée pour l'envoyer entière.
    click(cx, w, "preview-proof-tool-mask");
    let image = on(cx, w, |w, _| w.find("preview-proof-image").bounds());
    on(cx, w, |w, cx| w.drag(image.origin + point(px(2.0), px(2.0)), image.origin + point(image.size.width * 0.3, image.size.height * 0.3), cx));
    render(cx, w);
    let masks = cx.update(|cx| PreviewTabs::global(cx).read(cx).entry(env.id).unwrap().proof().unwrap().masks());
    assert_eq!(masks.len(), 1, "un masque glissé");
    assert!(label_of(cx, w, "preview-proof-image").contains("2 marks"));
    with_language(Language::French, || assert!(label_of(cx, w, "preview-proof-image").contains("2 marques.")));
    click(cx, w, "preview-proof-project");
    on(cx, w, |w, _| assert_eq!(w.find("preview-proof-project").checked(), Some(false)));

    click(cx, w, "preview-proof-attach");
    settle(cx, w, "pièces ajoutées", |cx| !draft(cx).is_empty());
    assert!(!has(cx, w, "preview-proof-review"), "la preuve ajoutée est refermée");
    let files = draft(cx);
    assert_eq!(files.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["web-proof-1.md", "web-proof-1.png"]);
    let sheet = text(&files[0]);
    for wanted in ["- Origin: http://127.0.0.1:3000", "- Page: http://127.0.0.1:3000/form?user=***", "CSS px at", "- Captured at: 2027-01-15T08:00:00", "- Element: button “Save”", "request GET http://127.0.0.1:3000/api/save?session=*** -> 500", "- Masked areas: 1"] {
        assert!(sheet.contains(wanted), "manque « {wanted} »\n{sheet}");
    }
    for absent in ["alice", "abc123", "/api/other", "Save failed", "Cookie"] {
        assert!(!sheet.contains(absent), "« {absent} » ne doit pas partir\n{sheet}");
    }
    let png = decode_png(&data_url_bytes(&files[1].content).unwrap()).unwrap();
    assert_eq!((png.width, png.height), (320, 200));
    assert_eq!(png.pixel(3, 3), Some(MASK_COLOR), "masque dans les pixels");
}

/// AC-24.2 : la page change après la sélection, l'élément est inaccessible. Le décalage est dit,
/// l'ajout attend un choix ; refaire la sélection ou garder la capture sans inventer de cible.
#[gpui_kit::test]
fn us24_page_changee_refaire_ou_garder_la_capture(cx: &mut TestAppContext) {
    let env = ready(cx, EngineCapabilities::full("fake").with_proof(true, true));
    let w = env.window;
    env.engine.set_element(Some(button()));
    click(cx, w, "preview-proof");
    click(cx, w, "preview-proof-pick");
    pick_in_page(cx, &env);
    let generation = snap(cx, env.id).unwrap().generation;
    on(cx, w, |w, cx| w.click("preview-reload", cx));
    settle(cx, w, "page rechargée", |cx| snap(cx, env.id).is_some_and(|s| s.generation > generation && s.status == PreviewStatus::Live));
    assert_eq!(label_of(cx, w, "preview-proof-drift"), "The page changed during the selection.");
    click(cx, w, "preview-proof-attach");
    assert!(label_of(cx, w, "preview-proof-notice").contains("Select the element again or keep only the capture."));
    assert!(draft(cx).is_empty());

    // Refaire : l'élément est maintenant inaccessible, c'est dit et rien n'est inventé.
    env.engine.set_element(None);
    click(cx, w, "preview-proof-repick");
    assert!(has(cx, w, "preview-proof-hint"));
    pick_in_page(cx, &env);
    assert_eq!(label_of(cx, w, "preview-proof-target"), "The selected element is not accessible. No target is kept.");
    assert!(has(cx, w, "preview-proof-drift"));

    // Refaire encore, trouver, puis la page change : garder uniquement la capture.
    env.engine.set_element(Some(button()));
    click(cx, w, "preview-proof-repick");
    pick_in_page(cx, &env);
    assert!(label_of(cx, w, "preview-proof-target").contains("button “Save”"));
    let generation = snap(cx, env.id).unwrap().generation;
    on(cx, w, |w, cx| w.click("preview-reload", cx));
    settle(cx, w, "page rechargée", |cx| snap(cx, env.id).is_some_and(|s| s.generation > generation) && has(cx, w, "preview-proof-drift"));
    click(cx, w, "preview-proof-keep-capture");
    assert_eq!(label_of(cx, w, "preview-proof-target"), "No element: capture only");
    click(cx, w, "preview-proof-attach");
    settle(cx, w, "capture seule ajoutée", |cx| !draft(cx).is_empty());
    let sheet = text(&draft(cx)[0]);
    assert!(sheet.contains("- Element: none (capture only, the target was dropped after the page changed)"), "{sheet}");
    assert!(!sheet.contains("button"));
}

/// La prise animée est proposée uniquement pour une suite de captures vérifiées.
#[gpui_kit::test]
fn dev_ins_166_enregistrement_verifie_sur_choix_explicite(cx: &mut TestAppContext) {
    use inser_core::backend::preview::proof::{RawFieldSurvey, SurveyPage};

    let env = ready(cx, EngineCapabilities::full("fake").with_proof(true, true));
    let w = env.window;
    cx.update(|cx| set_proof_media_support(cx, MediaSupport { clip: true }));
    let viewport = snap(cx, env.id).unwrap().viewport;
    env.engine.set_fields(Some(RawFieldSurvey {
        page: Some(SurveyPage {
            document: 7.0, width: f64::from(viewport.width), height: f64::from(viewport.height), scroll_x: 0.0, scroll_y: 0.0,
        }),
        ..Default::default()
    }));
    // Respecter les proportions de la vue réelle pour chacune des captures.
    let emit = |cx: &mut TestAppContext, color| {
        let png = encode_png(&RgbaImage::filled(viewport.width, viewport.height, color));
        env.engine.emit(env.tab, EngineEvent::Frame { png: png.clone(), ack: 1 });
        settle(cx, w, "image à la taille de la vue", |cx| snap(cx, env.id).and_then(|s| s.frame).is_some_and(|f| *f.png == *png));
    };
    emit(cx, [235, 235, 235, 255]);
    click(cx, w, "preview-proof");
    click(cx, w, "preview-proof-record");
    answered(cx, &env);
    for (i, color) in [[255, 0, 0, 255], [0, 128, 0, 255]].into_iter().enumerate() {
        emit(cx, color);
        let at = 1_000 * (i as i64 + 1);
        let previous = snap(cx, env.id).unwrap().still.unwrap().id;
        env.clock.set(T0 + at);
        settle(cx, w, "capture de la prise", |cx| cx.update(|cx| {
            let tabs = PreviewTabs::global(cx);
            let entry = tabs.read(cx).entry(env.id).unwrap();
            entry.snapshot().and_then(|s| s.still.as_ref()).is_some_and(|s| s.id != previous)
                && entry.proof().and_then(WebProof::clip)
                    .is_some_and(|c| c.frames().len() == i + 2 && c.frames().last().is_some_and(|f| f.at_ms == at))
        }));
    }
    env.clock.set(T0 + 30_500);
    settle(cx, w, "arrêt à 30 s", |cx| has(cx, w, "preview-proof-review"));
    assert_eq!(label_of(cx, w, "preview-proof-clip-status"), "Recording reached its limit and was finalized. 30 s · 3 frames");
    on(cx, w, |w, _| {
        assert_eq!(w.find("preview-proof-send-clip").checked(), Some(false));
        assert_ne!(w.find("preview-proof-send-clip").disabled(), Some(true));
    });
    // Dans 640 × 480, la prise aux proportions réelles pousse les flèches sous le pli.
    on(cx, w, |w, cx| w.scroll("preview-proof-image", gpui_kit::ScrollDelta::Pixels(point(px(0.), px(-145.))), cx));
    render(cx, w);
    click(cx, w, "preview-proof-clip-next");
    assert_eq!(label_of(cx, w, "preview-proof-clip-frame"), "Frame 2 of 3");
    on(cx, w, |w, cx| w.scroll("preview-proof-clip-frame", gpui_kit::ScrollDelta::Pixels(point(px(0.0), px(-2_000.0))), cx));
    render(cx, w);
    click(cx, w, "preview-proof-send-clip");
    on(cx, w, |w, _| assert_eq!(w.find("preview-proof-send-clip").checked(), Some(true)));
    click(cx, w, "preview-proof-attach");
    settle(cx, w, "prise vérifiée ajoutée", |cx| draft(cx).len() == 3);
    let files = draft(cx);
    assert_eq!(files.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["web-proof-1.md", "web-proof-1.png", "web-proof-1-clip-30s.png"]);
    assert_eq!(apng_frames(&data_url_bytes(&files[2].content).unwrap()), Some(3));
    assert_eq!(decode_png(&data_url_bytes(&files[1].content).unwrap()).unwrap().pixel(5, 5), Some([255, 0, 0, 255]));
}

/// AC-24.3. La prise du flux reste consultable après 30 s. Même avec un hôte
/// compatible, elle ne part pas. Une prise interrompue est signalée.
#[gpui_kit::test]
fn us24_enregistrement_borne_saisie_suspendue_et_prise_incomplete(cx: &mut TestAppContext) {
    let env = ready(cx, EngineCapabilities::full("fake").with_proof(true, true));
    let w = env.window;
    cx.update(|cx| set_proof_media_support(cx, MediaSupport { clip: true }));
    click(cx, w, "preview-proof");
    click(cx, w, "preview-proof-record");
    assert_eq!(label_of(cx, w, "preview-proof-recording"), "Recording · 0 s of 30 s · typing paused");
    assert_eq!(label_of(cx, w, "preview-proof-stop"), "Stop");
    // Aucune saisie au clavier n'entre dans la prise.
    on(cx, w, |w, cx| w.click_at("preview-surface", point(px(200.0), px(150.0)), cx));
    on(cx, w, |w, cx| w.input("secret", cx));
    render(cx, w);
    assert!(!env.engine.commands(env.tab).iter().any(|c| matches!(c, EngineCommand::Text(_))));
    assert_eq!(label_of(cx, w, "preview-notice"), "Typing is paused while recording");
    for (i, color) in [[255, 0, 0, 255], [0, 128, 0, 255]].into_iter().enumerate() {
        env.clock.set(T0 + 1_000 * (i as i64 + 1));
        emit_frame(cx, &env, color);
    }
    env.clock.set(T0 + 12_000);
    settle(cx, w, "temps affiché", |cx| label_of(cx, w, "preview-proof-recording").contains("12 s of 30 s"));
    // 30 s : la minuterie arrête la prise même sans nouvelle image.
    env.clock.set(T0 + 30_500);
    settle(cx, w, "arrêt à 30 s", |cx| has(cx, w, "preview-proof-review"));
    assert_eq!(label_of(cx, w, "preview-proof-clip-status"), "Recording reached its limit and was finalized. 30 s · 3 frames");
    on(cx, w, |w, _| {
        assert_eq!(w.find("preview-proof-send-clip").checked(), Some(false));
        assert_eq!(w.find("preview-proof-send-clip").disabled(), Some(true));
    });
    assert!(label_of(cx, w, "preview-proof-clip-note").contains("verified captures"));
    let texture = |cx: &mut TestAppContext| on(cx, w, |w, cx| {
        let source = env._pane.read(cx).proof.shown.as_ref().unwrap().1.clone();
        let image = source.read(cx).texture();
        assert!(w.has_image_atlas_entry(&image));
        image
    });
    let first = texture(cx);
    click(cx, w, "preview-proof-clip-next");
    assert_eq!(label_of(cx, w, "preview-proof-clip-frame"), "Frame 2 of 3");
    let second = texture(cx);
    crate::widgets::painted::check_return(cx, w, &env._pane, &second);
    assert_ne!(first.id, second.id);
    assert_eq!(&second.as_bytes(0).unwrap()[..4], &[0, 0, 255, 255]);
    on(cx, w, |w, _| assert!(!w.has_image_atlas_entry(&first)));
    // Une image de la prise se regarde, elle ne part pas (recette RC79B-A01) : la raison se lit.
    assert!(label_of(cx, w, "preview-proof-fields").starts_with("A recording image can be viewed but not added"));
    click(cx, w, "preview-proof-attach");
    render(cx, w);
    assert!(draft(cx).is_empty(), "rien ne part");
    // Le bouton est sous le pli dans cette petite fenêtre.
    on(cx, w, |w, cx| w.scroll("preview-proof-clip-frame", gpui_kit::ScrollDelta::Pixels(point(px(0.0), px(-2_000.0))), cx));
    click(cx, w, "preview-proof-recapture");
    answered(cx, &env);
    let checked = texture(cx);
    assert_eq!(&checked.as_bytes(0).unwrap()[..4], &[0, 128, 0, 255]);
    crate::widgets::painted::check_return(cx, w, &env._pane, &checked);
    // U23-A01 (recette RC79B-A02, défaut 5) : l'image est la capture refaite, plus une image de la
    // prise ; le libellé ne dit plus « Frame 2 of 3 ».
    assert_eq!(label_of(cx, w, "preview-proof-clip-frame"), "Capture · 3 frames");
    with_language(Language::French, || assert_eq!(label_of(cx, w, "preview-proof-clip-frame"), "Capture · 3 images"));
    click(cx, w, "preview-proof-attach");
    settle(cx, w, "fiche et capture vérifiée", |cx| draft(cx).len() == 2);
    on(cx, w, |w, _| {
        assert!(!w.has_image_atlas_entry(&second));
        assert!(!w.has_image_atlas_entry(&checked));
    });
    let files = draft(cx);
    assert_eq!(files.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["web-proof-1.md", "web-proof-1.png"]);
    assert_eq!(decode_png(&data_url_bytes(&files[1].content).unwrap()).unwrap().pixel(5, 5), Some([0, 128, 0, 255]), "la page actuelle, capturée de nouveau");

    // Prise interrompue : le rendu tombe.
    env.clock.set(T0 + 60_000);
    click(cx, w, "preview-proof");
    click(cx, w, "preview-proof-record");
    answered(cx, &env);
    env.engine.kill(env.tab);
    settle(cx, w, "prise interrompue", |cx| has(cx, w, "preview-proof-review"));
    assert_eq!(on(cx, w, |w, _| w.find("preview-proof-clip-status").role()), Some(gpui_kit::Role::Alert));
    assert!(label_of(cx, w, "preview-proof-clip-status").starts_with("Incomplete take: the page stopped rendering."));
    on(cx, w, |w, _| {
        assert_eq!(w.find("preview-proof-send-clip").checked(), Some(false));
        assert_eq!(w.find("preview-proof-send-clip").disabled(), Some(true));
    });
    assert!(label_of(cx, w, "preview-proof-clip-note").contains("It can be viewed, not added."));
    click(cx, w, "preview-proof-attach");
    settle(cx, w, "image et fiche seulement", |cx| draft(cx).len() == 4);
    let names: Vec<String> = draft(cx).iter().map(|f| f.name.clone()).collect();
    assert_eq!(&names[2..], ["web-proof-2.md", "web-proof-2.png"]);
}

/// Format refusé : sans prise en charge déclarée, l'enregistrement finalisé n'est pas proposé et
/// l'image choisie et la fiche partent à sa place ; moteur sans capacités de preuve : indisponible
/// et expliqué. Libellés en français.
#[gpui_kit::test]
fn us24_format_refuse_moteur_sans_capacites_et_francais(cx: &mut TestAppContext) {
    let env = ready(cx, EngineCapabilities::full("réel"));
    let w = env.window;
    click(cx, w, "preview-proof");
    assert!(!has(cx, w, "preview-proof-pick"), "pas de sélection sans capacité");
    assert_eq!(label_of(cx, w, "preview-proof-unavailable"), "Not available with this engine: element selection, console and network errors");
    click(cx, w, "preview-proof-record");
    answered(cx, &env);
    click(cx, w, "preview-proof-stop");
    assert!(has(cx, w, "preview-proof-review"));
    assert_eq!(label_of(cx, w, "preview-proof-diag-unavailable"), "Console and network errors aren’t available with this engine.");
    assert!(label_of(cx, w, "preview-proof-clip-note").contains("doesn’t accept recordings"));
    on(cx, w, |w, _| assert_eq!(w.find("preview-proof-send-clip").disabled(), Some(true)));
    with_language(Language::French, || {
        assert_eq!(label_of(cx, w, "preview-proof"), "Préparer une preuve pour le brouillon");
        assert_eq!(label_of(cx, w, "preview-proof-review"), "Preuve pour le brouillon");
        assert_eq!(label_of(cx, w, "preview-proof-attach"), "Ajouter au brouillon");
        assert_eq!(label_of(cx, w, "preview-proof-send"), "Ce qui part dans le brouillon");
        assert!(label_of(cx, w, "preview-proof-clip-note").contains("n’accepte pas les enregistrements"));
        assert_eq!(label_of(cx, w, "preview-proof-diag-unavailable"), "Les erreurs de console et de réseau ne sont pas disponibles avec ce moteur.");
    });
    click(cx, w, "preview-proof-attach");
    settle(cx, w, "image et fiche", |cx| draft(cx).len() == 2);
    assert_eq!(draft(cx).iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["web-proof-1.md", "web-proof-1.png"]);
}

#[test]
fn us24_ajustement_et_glisser() {
    assert_eq!(fit((800, 600), 400.0), (346.66666, 260.0));
    assert_eq!(fit((100, 50), 400.0), (100.0, 50.0));
    assert_eq!(drag_rect((0.0, 0.0), (2.0, 50.0), (400.0, 300.0), (800, 600)), None);
    assert_eq!(drag_rect((10.0, 20.0), (5.0, 5.0), (400.0, 300.0), (800, 600)), Some(PixelRect { x: 10, y: 10, width: 10, height: 30 }));
}

#[gpui_kit::test]
fn ani_fermer_onglet_libere_la_relecture_meme_si_la_vue_survit(cx: &mut TestAppContext) {
    let env = ready(cx, EngineCapabilities::full("fake").with_proof(true, true));
    click(cx, env.window, "preview-proof");
    click(cx, env.window, "preview-proof-capture");
    answered(cx, &env);
    let decoded = on(cx, env.window, |w, cx| {
        let image = env._pane.read(cx).proof.shown.as_ref().unwrap().1.read(cx).texture();
        assert!(w.has_image_atlas_entry(&image));
        Arc::downgrade(&image)
    });
    cx.update(|cx| PreviewTabs::global(cx).update(cx, |p, cx| p.close(env.id, cx)));
    render(cx, env.window);
    assert!(decoded.upgrade().is_none(), "la vue fermée a gardé le décodage de la preuve");
}

#[gpui_kit::test]
fn ani_abandon_dans_la_fenetre_detachee_libere_la_preuve_masquee(cx: &mut TestAppContext) {
    let env = ready(cx, EngineCapabilities::full("fake").with_proof(true, true));
    let capture = |cx: &mut TestAppContext| {
        click(cx, env.window, "preview-proof");
        click(cx, env.window, "preview-proof-capture");
        answered(cx, &env);
    };
    let decoded = |cx: &mut TestAppContext, window, pane: &Entity<PreviewPane>| on(cx, window, |w, cx| {
        let image = pane.read(cx).proof.shown.as_ref().unwrap().1.read(cx).texture();
        assert!(w.has_image_atlas_entry(&image));
        Arc::downgrade(&image)
    });
    capture(cx);
    let first = decoded(cx, env.window, &env._pane);
    click(cx, env.window, "preview-proof-instruction");
    on(cx, env.window, |w, cx| w.input("À droite. TOKEN=PRIVE", cx));
    let raw = cx.update(|cx| env._pane.read(cx).proof.instruction.as_ref().unwrap().input.downgrade());
    // La colonne principale conserve la vue de la session détachée, hors du dessin.
    cx.update_window(env.window, |_, w, cx| w.replace_root(cx, |_, _| gpui_kit::EmptyView)).unwrap();
    render(cx, env.window);
    on(cx, env.window, |w, _| assert!(!w.has_image_atlas_entry(&first.upgrade().unwrap())));
    let (other, pane) = cx.update(|cx| gpui_kit::open_window(options(), cx, |w, cx| cx.new(|cx| PreviewPane::new(env.id, "desk-a", w, cx))).unwrap());
    render(cx, other);
    let second = decoded(cx, other, &pane);
    assert!(!first.ptr_eq(&second));
    assert_eq!(
        cx.update(|cx| pane.read(cx).proof.instruction.as_ref().unwrap().input.read(cx).value().to_string()),
        "À droite. TOKEN=***",
        "la fenêtre détachée ne reçoit que la consigne expurgée"
    );
    click(cx, other, "preview-proof-discard");
    assert!(cx.update(|cx| PreviewTabs::global(cx).read(cx).entry(env.id).unwrap().proof().is_none()));
    assert!(second.upgrade().is_none());
    assert!(first.upgrade().is_none(), "la vue masquée a gardé le décodage après abandon");
    assert!(raw.upgrade().is_none(), "la vue masquée a gardé le champ de saisie après abandon");

    cx.update_window(other, |_, w, _| w.remove_window()).unwrap();
    cx.update_window(env.window, |_, w, cx| {
        w.replace_root(cx, |w, cx| gpui_kit::base::Root::new(env._pane.clone(), w, cx));
        w.render_frame(cx);
        assert!(w.try_find("preview-proof-review").is_none());
        assert!(env._pane.read(cx).proof.shown.is_none());
    }).unwrap();
    emit_frame(cx, &env, [12, 34, 56, 255]);
    capture(cx);
    let replacement = decoded(cx, env.window, &env._pane).upgrade().unwrap();
    assert_eq!(&replacement.as_bytes(0).unwrap()[..4], &[56, 34, 12, 255]);
}
