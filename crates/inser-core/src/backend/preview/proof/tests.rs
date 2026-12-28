//! US24 · T120 : filtrage avant conservation, sélection et diagnostics qualifiés par la
//! navigation, images masquées dans leurs pixels, prise animée bornée. Données synthétiques
//! seulement : aucun moteur, navigateur ni réseau.

use super::super::{EngineCommand, EngineEvent, InputRefusal, PreviewFrame, PreviewInput, PreviewOrigin, TabState};
use super::*;
use crate::i18n::{with_language, Language};
use crate::session_panel::servers::{LinkMode, VerifiedLink};

const NOW: i64 = 1_800_000_000_000;

fn live_tab(element: bool, diagnostics: bool) -> TabState {
    let link = VerifiedLink { url: "http://127.0.0.1:3000/".into(), mode: LinkMode::Verified, task_id: "a".into(), process: None, checked_at_ms: NOW };
    let (origin, start) = PreviewOrigin::from_link(&link, "a", NOW).unwrap();
    let mut tab = TabState::new("a".into(), TabId(1), origin, LinkMode::Verified, start, Viewport::clamped(800, 600, 200));
    tab.allow_proof(element, diagnostics);
    tab.event(EngineEvent::Ready);
    tab.event(EngineEvent::NavigationRequest { request: "r0".into(), url: "http://127.0.0.1:3000/".into(), main_frame: true, redirect: false });
    tab.event(EngineEvent::Committed { url: "http://127.0.0.1:3000/".into() });
    tab.event(EngineEvent::Loaded);
    tab
}

fn button() -> RawElement {
    RawElement { tag: "BUTTON".into(), role: Some("button".into()), name: Some("Save".into()), x: 40.5, y: 200.0, width: 120.0, height: 32.0 }
}

/// Un PNG RVBA uni, encodé par le module.
fn solid(width: u32, height: u32, color: [u8; 4]) -> Vec<u8> {
    encode_png(&RgbaImage::filled(width, height, color))
}

// ---------- expurgation ----------

#[test]
fn us24_adresse_sans_identifiants_fragment_ni_valeurs_privees() {
    let (url, masked) = redact_url("HTTP://alice:s3cret@127.0.0.1:3000/api/items?id=42&token=abc&flag#section");
    assert_eq!(url, "http://127.0.0.1:3000/api/items?id=***&token=***&flag");
    assert_eq!(masked, 4);
    assert!(!url.contains("s3cret") && !url.contains("abc") && !url.contains("section"));
    let (url, masked) = redact_url("http://127.0.0.1:3000/reset/a1b2c3d4e5f6a7b8c9d0e1f2/done");
    assert_eq!((url.as_str(), masked), ("http://127.0.0.1:3000/reset/***/done", 1));
    assert_eq!(redact_url("data:text/html,<b>secret</b>"), ("data:***".to_string(), 1));
    assert_eq!(redact_url("about:blank"), ("about:blank".to_string(), 0));
    assert_eq!(redact_url("http://127.0.0.1:3000"), ("http://127.0.0.1:3000".to_string(), 0));
    assert_eq!(redact_url("pas une adresse"), ("***".to_string(), 1));
    assert!(redact_url(&format!("http://h/{}", "a".repeat(4000))).0.chars().count() <= MAX_REDACTED_URL);
}

#[test]
fn us24_texte_de_la_page_borne_et_expurge() {
    let (text, masked) = redact_text("Failed (http://127.0.0.1:3000/api?key=zz).\u{7}\nretry", 300);
    assert_eq!(text, "Failed (http://127.0.0.1:3000/api?key=***). retry");
    assert_eq!(masked, 1);
    let (long, _) = redact_text(&"x".repeat(400), 10);
    assert_eq!(long.chars().count(), 10);
    assert!(long.ends_with('…'));
}

// ---------- élément ----------

#[test]
fn us24_element_minimal_visible_et_sans_valeur_de_champ() {
    let v = Viewport::clamped(800, 600, 100);
    let e = PickedElement::filter(&button(), v).unwrap();
    assert_eq!((e.tag.as_str(), e.role.as_deref(), e.name.as_deref()), ("button", Some("button"), Some("Save")));
    assert_eq!(e.rect, CssRect { x: 40, y: 200, width: 121, height: 32 });
    assert_eq!(e.label(), "button “Save”");
    // Un champ : son nom pourrait être sa valeur, il n'est jamais retenu.
    let field = RawElement { tag: "input".into(), role: Some("textbox".into()), name: Some("4111 1111 1111 1111".into()), ..button() };
    assert_eq!(PickedElement::filter(&field, v).unwrap().name, None);
    // Débordement coupé à la page, élément hors de la page ou balise invalide : rien d'inventé.
    let wide = RawElement { x: -10.0, width: 2000.0, ..button() };
    assert_eq!(PickedElement::filter(&wide, v).unwrap().rect, CssRect { x: 0, y: 200, width: 800, height: 32 });
    assert!(PickedElement::filter(&RawElement { y: 900.0, ..button() }, v).is_none());
    assert!(PickedElement::filter(&RawElement { tag: "<script>".into(), ..button() }, v).is_none());
    assert!(PickedElement::filter(&RawElement { width: f32::NAN, ..button() }, v).is_none());
}

#[test]
fn us24_selection_refusee_sans_capacite_puis_qualifiee_par_la_navigation() {
    let mut tab = live_tab(false, false);
    assert_eq!(tab.input(PreviewInput::Pick { x: 50.0, y: 210.0 }), Err(InputRefusal::Unsupported));

    let mut tab = live_tab(true, false);
    assert_eq!(tab.input(PreviewInput::Pick { x: 900.0, y: 10.0 }), Err(InputRefusal::OutOfBounds));
    let cmds = tab.input(PreviewInput::Pick { x: 50.0, y: 210.0 }).unwrap();
    let EngineCommand::Pick { id, x, y } = cmds[0].clone() else { panic!("{cmds:?}") };
    assert_eq!((x, y), (50.0, 210.0));
    assert!(tab.snapshot().picking);
    tab.event(EngineEvent::Picked { id, element: Some(button()) });
    let s = tab.snapshot();
    assert!(!s.picking);
    let pick = s.pick.unwrap();
    assert_eq!(pick.generation, s.generation);
    assert!(matches!(pick.outcome, PickOutcome::Found(ref e) if e.tag == "button"));
    // Une réponse périmée ou répétée ne change rien.
    tab.event(EngineEvent::Picked { id, element: None });
    assert_eq!(tab.snapshot().pick.unwrap().id, id);

    // La page change pendant la sélection : décalage signalé, aucune cible.
    let cmds = tab.input(PreviewInput::Pick { x: 50.0, y: 210.0 }).unwrap();
    let EngineCommand::Pick { id, .. } = cmds[0].clone() else { panic!() };
    tab.input(PreviewInput::Reload).unwrap();
    tab.event(EngineEvent::Picked { id, element: Some(button()) });
    assert_eq!(tab.snapshot().pick.unwrap().outcome, PickOutcome::Drifted(DriftCause::Navigated));

    // La taille change pendant la sélection.
    let mut tab = live_tab(true, false);
    let EngineCommand::Pick { id, .. } = tab.input(PreviewInput::Pick { x: 5.0, y: 5.0 }).unwrap()[0].clone() else { panic!() };
    tab.input(PreviewInput::Resize(Viewport::clamped(640, 600, 200))).unwrap();
    tab.event(EngineEvent::Picked { id, element: Some(button()) });
    assert_eq!(tab.snapshot().pick.unwrap().outcome, PickOutcome::Drifted(DriftCause::Resized));

    // Élément inaccessible : signalé, rien d'inventé.
    let EngineCommand::Pick { id, .. } = tab.input(PreviewInput::Pick { x: 5.0, y: 5.0 }).unwrap()[0].clone() else { panic!() };
    tab.event(EngineEvent::Picked { id, element: None });
    assert_eq!(tab.snapshot().pick.unwrap().outcome, PickOutcome::Inaccessible);

    // Le moteur s'arrête pendant la sélection.
    let EngineCommand::Pick { id, .. } = tab.input(PreviewInput::Pick { x: 5.0, y: 5.0 }).unwrap()[0].clone() else { panic!() };
    tab.engine_lost();
    let s = tab.snapshot();
    assert!(!s.picking);
    assert_eq!(s.pick.as_ref().unwrap().id, id);
    assert_eq!(s.pick.unwrap().outcome, PickOutcome::Drifted(DriftCause::Stopped));
}

// ---------- diagnostics ----------

#[test]
fn us24_diagnostics_filtres_rattaches_a_la_navigation_et_bornes() {
    let mut off = live_tab(false, false);
    off.event(EngineEvent::Console { level: DiagnosticLevel::Error, text: "x".into(), at_ms: NOW });
    assert!(off.snapshot().diagnostics.is_empty(), "sans capacité, rien n'est gardé");

    let mut tab = live_tab(false, true);
    let g = tab.snapshot().generation;
    tab.event(EngineEvent::RequestFailed { method: "get".into(), url: "http://127.0.0.1:3000/api/save?session=abc".into(), status: Some(500), failure: None, at_ms: NOW });
    tab.event(EngineEvent::RequestFailed { method: "GET".into(), url: "http://127.0.0.1:3000/ok".into(), status: Some(200), failure: None, at_ms: NOW });
    tab.event(EngineEvent::Console { level: DiagnosticLevel::Error, text: "Uncaught TypeError at http://127.0.0.1:3000/app.js?v=9".into(), at_ms: NOW + 1 });
    let s = tab.snapshot();
    assert_eq!(s.diagnostics.len(), 2, "une requête réussie n'est pas un diagnostic");
    assert!(s.diagnostics.iter().all(|d| d.generation == g));
    assert_eq!(s.diagnostics[0].line(), "request GET http://127.0.0.1:3000/api/save?session=*** -> 500");
    assert_eq!(s.diagnostics[1].line(), "console error: Uncaught TypeError at http://127.0.0.1:3000/app.js?v=***");
    assert!(s.diagnostics.iter().all(|d| !d.line().contains("abc")));

    // Une nouvelle navigation validée écarte les diagnostics de l'ancienne.
    tab.input(PreviewInput::Navigate("http://127.0.0.1:3000/b".into())).unwrap();
    // Avant l'envoi du document, l'ancienne page est encore affichée : ce message est le sien.
    tab.event(EngineEvent::Console { level: DiagnosticLevel::Warning, text: "avant l’envoi".into(), at_ms: NOW + 2 });
    tab.event(EngineEvent::NavigationRequest { request: "r1".into(), url: "http://127.0.0.1:3000/b".into(), main_frame: true, redirect: false });
    tab.event(EngineEvent::Console { level: DiagnosticLevel::Warning, text: "pendant le chargement".into(), at_ms: NOW + 3 });
    tab.event(EngineEvent::Committed { url: "http://127.0.0.1:3000/b".into() });
    let s = tab.snapshot();
    assert_eq!(s.diagnostics.len(), 1);
    assert_eq!(s.diagnostics[0].generation, s.generation);

    // Bornés : les plus anciens partent, comptés.
    for i in 0..(MAX_DIAGNOSTICS + 5) {
        tab.event(EngineEvent::Console { level: DiagnosticLevel::Error, text: format!("e{i}"), at_ms: NOW });
    }
    let s = tab.snapshot();
    assert_eq!(s.diagnostics.len(), MAX_DIAGNOSTICS);
    assert_eq!(s.dropped_diagnostics, 6);
    let ids: Vec<u64> = s.diagnostics.iter().map(|d| d.id).collect();
    assert!(ids.windows(2).all(|w| w[0] < w[1]));
}

#[test]
fn us24_requete_sans_echec_ou_methode_douteuse() {
    let g = Generation(3);
    assert!(Diagnostic::request(1, g, NOW, "GET", "http://h/", Some(204), None).is_none());
    let d = Diagnostic::request(1, g, -5, "<x>", "http://h/a?b=c", None, Some("net::ERR_FAILED")).unwrap();
    assert_eq!(d.line(), "request ? http://h/a?b=*** -> net::ERR_FAILED");
    assert_eq!((d.at_ms, d.masked), (0, 1));
    assert!(d.is_request());
}

// ---------- images ----------

#[test]
fn us24_png_decode_encode_et_filtres() {
    let mut image = RgbaImage::filled(5, 3, [10, 20, 30, 255]);
    image.fill(PixelRect { x: 1, y: 1, width: 2, height: 1 }, [200, 0, 0, 128]);
    let png = encode_png(&image);
    assert_eq!(decode_png(&png).unwrap(), image);
    assert_eq!(super::super::png_dimensions(&png), Some((5, 3)));

    // RVB 8 bits avec filtres Sub, Up, Average et Paeth.
    let raw: Vec<u8> = [
        vec![1u8, 10, 20, 30, 5, 5, 5],
        vec![2, 1, 1, 1, 2, 2, 2],
        vec![3, 0, 0, 0, 1, 1, 1],
        vec![4, 3, 3, 3, 0, 0, 0],
    ]
    .concat();
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    z.write_all(&raw).unwrap();
    let mut png = PNG_SIGNATURE.to_vec();
    let mut header = 2u32.to_be_bytes().to_vec();
    header.extend_from_slice(&4u32.to_be_bytes());
    header.extend_from_slice(&[8, 2, 0, 0, 0]);
    chunk(&mut png, b"IHDR", &header);
    chunk(&mut png, b"IDAT", &z.finish().unwrap());
    chunk(&mut png, b"IEND", &[]);
    let decoded = decode_png(&png).unwrap();
    assert_eq!(decoded.pixel(0, 0), Some([10, 20, 30, 255]));
    assert_eq!(decoded.pixel(1, 0), Some([15, 25, 35, 255]));
    assert_eq!(decoded.pixel(0, 1), Some([11, 21, 31, 255]));
    assert_eq!(decoded.pixel(1, 1), Some([17, 27, 37, 255]));
    assert_eq!(decoded.pixel(0, 2), Some([5, 10, 15, 255]));
    assert_eq!(decoded.pixel(0, 3), Some([8, 13, 18, 255]));

    // Refus : autre format, somme de contrôle fausse, profondeur non prise en charge, tronqué.
    assert_eq!(decode_png(b"GIF89a"), Err(ImageRefusal::NotPng));
    let mut bad = encode_png(&image);
    let last = bad.len() - 20;
    bad[last] ^= 0xFF;
    assert_eq!(decode_png(&bad), Err(ImageRefusal::Corrupt));
    let mut sixteen = PNG_SIGNATURE.to_vec();
    let mut header = 1u32.to_be_bytes().to_vec();
    header.extend_from_slice(&1u32.to_be_bytes());
    header.extend_from_slice(&[16, 6, 0, 0, 0]);
    chunk(&mut sixteen, b"IHDR", &header);
    assert_eq!(decode_png(&sixteen), Err(ImageRefusal::Unsupported));
    let good = encode_png(&image);
    assert_eq!(decode_png(&good[..good.len() - 12]), Err(ImageRefusal::Corrupt));
}

#[test]
fn us24_masque_dans_les_pixels_zone_annotee_et_projection_minimale() {
    let image = RgbaImage::filled(100, 80, [250, 250, 250, 255]);
    let mask = PixelRect { x: 10, y: 10, width: 20, height: 10 };
    let zone = PixelRect { x: 40, y: 30, width: 30, height: 20 };
    let crop = PixelRect::around(&[zone, mask], 4, (100, 80)).unwrap();
    assert_eq!(crop, PixelRect { x: 6, y: 6, width: 68, height: 48 });
    let out = compose(&image, &[mask], &[zone], Some(crop));
    assert_eq!((out.width, out.height), (68, 48));
    // Masque : pixels remplacés ; contour de zone ; intérieur intact.
    assert_eq!(out.pixel(10 - 6 + 5, 10 - 6 + 5), Some(MASK_COLOR));
    assert_eq!(out.pixel(40 - 6, 30 - 6 + 10), Some(ZONE_COLOR));
    assert_eq!(out.pixel(40 - 6 + 15, 30 - 6 + 10), Some([250, 250, 250, 255]));
    // Le PNG final relu montre le masque, jamais l'original.
    let (png, w, h) = render_still(&encode_png(&image), &[mask], &[], None).unwrap();
    assert_eq!((w, h), (100, 80));
    let back = decode_png(&png).unwrap();
    for y in 10..20 {
        for x in 10..30 {
            assert_eq!(back.pixel(x, y), Some(MASK_COLOR));
        }
    }
    // Rectangles : depuis le CSS d'une page, selon le rapport réel entre l'image et la vue CSS.
    // Image prise à l'échelle de l'écran (vue 50×40 CSS, image 100×80) : coordonnées doublées.
    assert_eq!(PixelRect::from_css(CssRect { x: 10, y: 5, width: 3, height: 2 }, (50, 40), (100, 80)), Some(PixelRect { x: 20, y: 10, width: 6, height: 4 }));
    // Image livrée à la taille CSS malgré une vue annoncée à 200 % (moteur réel, c48-preview-proof-fr) :
    // le contour reste sur l'élément, jamais décalé du facteur d'échelle.
    assert_eq!(PixelRect::from_css(CssRect { x: 10, y: 5, width: 3, height: 2 }, (100, 80), (100, 80)), Some(PixelRect { x: 10, y: 5, width: 3, height: 2 }));
    assert_eq!(PixelRect::from_css(CssRect { x: 137, y: 296, width: 240, height: 97 }, (514, 689), (514, 689)), Some(PixelRect { x: 137, y: 296, width: 240, height: 97 }));
    // Vue CSS inconnue ou nulle : aucune zone inventée.
    assert_eq!(PixelRect::from_css(CssRect { x: 1, y: 1, width: 1, height: 1 }, (0, 40), (100, 80)), None);
    assert_eq!(PixelRect::between((30.0, 9.5), (10.2, 2.0), (100, 80)), Some(PixelRect { x: 10, y: 2, width: 20, height: 8 }));
    assert_eq!(PixelRect { x: 200, y: 0, width: 5, height: 5 }.within((100, 80)), None);
}

#[test]
fn us24_apng_ecrite_image_par_image() {
    let a = RgbaImage::filled(4, 4, [1, 2, 3, 255]);
    let b = RgbaImage::filled(4, 4, [9, 9, 9, 255]);
    let mut w = ApngWriter::new(4, 4, 2);
    assert!(w.push(&a, 100));
    assert!(!w.push(&RgbaImage::filled(3, 4, [0; 4]), 100), "autre taille refusée");
    assert!(w.push(&b, 250));
    assert!(!w.push(&b, 250), "compte atteint");
    let apng = w.finish().unwrap();
    assert_eq!(apng_frames(&apng), Some(2));
    // Sans animation, la première image se lit.
    assert_eq!(decode_png(&apng).unwrap(), a);
    assert_eq!(apng_frames(&encode_png(&a)), None);
    let mut short = ApngWriter::new(4, 4, 3);
    short.push(&a, 1);
    assert!(short.finish().is_none(), "prise incomplète : pas de fichier");
}

// ---------- prise animée ----------

fn frame_snapshot(tab: &mut TabState, png: Vec<u8>) -> TabSnapshot {
    tab.event(EngineEvent::Frame { png, ack: 1 });
    tab.snapshot()
}

#[test]
fn us24_prise_bornee_a_30_s_et_finalisee_a_la_limite() {
    let mut tab = live_tab(false, false);
    let s = tab.snapshot();
    assert_eq!(ClipRecorder::start(&s, NOW), Err(ClipRefusal::NoFrame));
    let s = frame_snapshot(&mut tab, solid(16, 12, [255, 255, 255, 255]));
    let mut clip = ClipRecorder::start(&s, NOW).unwrap();
    assert!(clip.recording());
    // Images trop proches : la plus récente remplace la précédente.
    let s = frame_snapshot(&mut tab, solid(16, 12, [1, 1, 1, 255]));
    assert!(!clip.observe(&s, NOW + 1_000));
    let s = frame_snapshot(&mut tab, solid(16, 12, [2, 2, 2, 255]));
    assert!(!clip.observe(&s, NOW + 1_050));
    assert_eq!(clip.frames().len(), 2);
    assert_eq!(clip.frames()[1].at_ms, 1_050);
    let s = frame_snapshot(&mut tab, solid(16, 12, [3, 3, 3, 255]));
    assert!(!clip.observe(&s, NOW + 2_000));
    assert_eq!(clip.elapsed_ms(NOW + 2_000), 2_000);
    // 30 s : arrêt à la limite, aucune image ajoutée après.
    let s = frame_snapshot(&mut tab, solid(16, 12, [4, 4, 4, 255]));
    assert!(clip.observe(&s, NOW + 31_000));
    assert_eq!(clip.end(), Some(ClipEnd::Limit));
    assert!(clip.complete());
    assert_eq!(clip.duration_ms(), MAX_CLIP_MS);
    assert_eq!(clip.frames().len(), 3);
    assert!(!clip.stop(NOW + 32_000), "pas de second arrêt");
    assert_eq!(clip.delays(), vec![1_050, 950, 28_000]);

    // L'animation finale reprend masques et recadrage dans chaque image.
    let mask = PixelRect { x: 0, y: 0, width: 4, height: 4 };
    let rendered = clip.render(&[mask], &[], Some(PixelRect { x: 0, y: 0, width: 8, height: 8 })).unwrap();
    assert_eq!((rendered.width, rendered.height, rendered.frames, rendered.duration_ms), (8, 8, 3, MAX_CLIP_MS));
    assert_eq!(apng_frames(&rendered.png), Some(3));
    let first = decode_png(&rendered.png).unwrap();
    assert_eq!(first.pixel(1, 1), Some(MASK_COLOR));
    assert_eq!(first.pixel(6, 6), Some([255, 255, 255, 255]));

    // Sans image ni réponse, le minuteur termine à 30 s.
    let s = frame_snapshot(&mut tab, solid(16, 12, [5, 5, 5, 255]));
    let mut idle = ClipRecorder::start(&s, NOW).unwrap();
    assert!(!idle.tick(NOW + 29_999));
    assert!(idle.tick(NOW + 30_000));
    assert_eq!(idle.end(), Some(ClipEnd::Limit));
}

#[test]
fn us24_prise_interrompue_par_navigation_taille_ou_rendu() {
    let mut tab = live_tab(false, false);
    let s = frame_snapshot(&mut tab, solid(8, 8, [0, 0, 0, 255]));
    let mut clip = ClipRecorder::start(&s, NOW).unwrap();
    tab.input(PreviewInput::Reload).unwrap();
    assert!(clip.observe(&tab.snapshot(), NOW + 500));
    assert_eq!(clip.end(), Some(ClipEnd::Navigated));
    assert!(!clip.complete());

    let mut tab = live_tab(false, false);
    let s = frame_snapshot(&mut tab, solid(8, 8, [0, 0, 0, 255]));
    let mut clip = ClipRecorder::start(&s, NOW).unwrap();
    tab.input(PreviewInput::Resize(Viewport::clamped(500, 600, 200))).unwrap();
    assert!(clip.observe(&tab.snapshot(), NOW + 500));
    assert_eq!(clip.end(), Some(ClipEnd::Resized));

    let mut tab = live_tab(false, false);
    let s = frame_snapshot(&mut tab, solid(8, 8, [0, 0, 0, 255]));
    let mut clip = ClipRecorder::start(&s, NOW).unwrap();
    tab.event(EngineEvent::RendererCrashed);
    assert!(clip.observe(&tab.snapshot(), NOW + 500));
    assert_eq!(clip.end(), Some(ClipEnd::RenderLost));
    assert!(!clip.complete());

    let mut tab = live_tab(false, false);
    let s = frame_snapshot(&mut tab, solid(8, 8, [0, 0, 0, 255]));
    let mut clip = ClipRecorder::start(&s, NOW).unwrap();
    assert!(clip.stop(NOW + 1_234));
    assert_eq!((clip.end(), clip.duration_ms()), (Some(ClipEnd::Stopped), 1_234));
    let frozen = PreviewFrame { tab: TabId(1), generation: Generation(99), width: 8, height: 8, png: solid(8, 8, [1; 4]).into(), fields: FieldCover::unsurveyed(tab.snapshot().viewport, CoverageGap::Missing) };
    assert!(!clip.observe(&TabSnapshot { frame: Some(frozen), ..tab.snapshot() }, NOW + 2_000));
}

#[test]
fn us24_libelles_en_et_fr() {
    assert_eq!(ClipEnd::Limit.text(), "Recording reached its limit and was finalized.");
    assert_eq!(DriftCause::Navigated.text(), "The page changed during the selection.");
    assert_eq!(InputRefusal::Recording.text(), "Typing is paused while recording");
    with_language(Language::French, || {
        assert_eq!(ClipEnd::Navigated.text(), "Prise incomplète : la page a changé pendant l’enregistrement.");
        assert_eq!(DriftCause::Resized.text(), "La taille de la page a changé pendant la sélection.");
        assert_eq!(ImageRefusal::Unsupported.text(), "Ce format d’image n’est pas pris en charge.");
        assert_eq!(InputRefusal::Unsupported.text(), "Ce moteur d’aperçu ne le permet pas");
    });
}

#[test]
fn us24_resultat_acquis_invalide_au_changement_de_page_ou_de_taille() {
    for (input, reason) in [
        (PreviewInput::Reload, DriftCause::Navigated),
        (PreviewInput::Resize(Viewport::clamped(640, 600, 200)), DriftCause::Resized),
    ] {
        let mut tab = live_tab(true, false);
        let EngineCommand::Pick { id, .. } = tab.input(PreviewInput::Pick { x: 50.0, y: 210.0 }).unwrap()[0].clone() else { panic!() };
        tab.event(EngineEvent::Picked { id, element: Some(button()) });
        assert!(matches!(tab.snapshot().pick.unwrap().outcome, PickOutcome::Found(_)));
        tab.input(input).unwrap();
        let stale = tab.snapshot().pick.unwrap();
        assert_eq!(stale.id, id, "la réponse reste attribuable");
        assert_eq!(stale.outcome, PickOutcome::Drifted(reason));
    }
}

// ---------- US79 : champs relevés image par image ----------

const WHITE: [u8; 4] = [255, 255, 255, 255];

/// Un onglet en direct dont le moteur annonce le relevé des champs.
fn surveyed_tab() -> TabState {
    let mut tab = live_tab(false, false);
    tab.allow_fields(true);
    tab
}

fn field(id: u64, x: f32, y: f32) -> RawField {
    RawField { id, x, y, width: 60.0, height: 20.0 }
}

/// Le relevé puis l'image `ack`, comme le pilote du moteur réel les livre.
fn surveyed_frame(tab: &mut TabState, ack: u32, fields: Vec<RawField>) -> TabSnapshot {
    tab.event(EngineEvent::Fields { ack, survey: RawFieldSurvey { fields, ..RawFieldSurvey::default() } });
    tab.event(EngineEvent::Frame { png: solid(800, 600, WHITE), ack });
    tab.snapshot()
}

/// L'image `index` d'une APNG écrite par [`ApngWriter`], décodée.
fn apng_frame(bytes: &[u8], index: usize) -> RgbaImage {
    let (mut at, mut header, mut frames): (usize, Vec<u8>, Vec<Vec<u8>>) = (8, Vec::new(), Vec::new());
    while at + 12 <= bytes.len() {
        let len = u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
        let (kind, body) = (&bytes[at + 4..at + 8], &bytes[at + 8..at + 8 + len]);
        match kind {
            b"IHDR" => header = body.to_vec(),
            b"IDAT" => frames.push(body.to_vec()),
            b"fdAT" => frames.push(body[4..].to_vec()),
            _ => {}
        }
        at += 12 + len;
    }
    let mut png = PNG_SIGNATURE.to_vec();
    chunk(&mut png, b"IHDR", &header);
    chunk(&mut png, b"IDAT", &frames[index]);
    chunk(&mut png, b"IEND", &[]);
    decode_png(&png).unwrap()
}

fn masked(image: &RgbaImage, x: u32, y: u32) -> bool {
    image.pixel(x, y) == Some(MASK_COLOR)
}

/// SC-079 : un champ qui se déplace, apparaît puis disparaît pendant la prise est masqué sur
/// chaque image où il est, là où il est ; les masques d'une image ne viennent pas d'une autre.
/// U79-A02 (revue RU79-R01) : plus d'enveloppe avec le relevé précédent, chaque image n'est
/// masquée que par son propre relevé.
#[test]
fn us79_masques_releves_et_appliques_image_par_image() {
    let mut tab = surveyed_tab();
    let s = surveyed_frame(&mut tab, 1, vec![field(1, 100.0, 100.0)]);
    assert!(s.frame.as_ref().unwrap().fields.complete());
    let mut clip = ClipRecorder::start(&s, NOW).unwrap();
    // Image 2 : le champ a défilé de 300 px vers le bas.
    let s = surveyed_frame(&mut tab, 2, vec![field(1, 100.0, 400.0)]);
    assert!(!clip.observe(&s, NOW + 200));
    // Image 3 : il reste en bas, un second champ apparaît à droite.
    let s = surveyed_frame(&mut tab, 3, vec![field(1, 100.0, 400.0), field(2, 600.0, 50.0)]);
    assert!(!clip.observe(&s, NOW + 400));
    // Image 4 : plus aucun champ.
    let s = surveyed_frame(&mut tab, 4, vec![]);
    assert!(!clip.observe(&s, NOW + 600));
    // Image 5 : toujours aucun champ.
    let s = surveyed_frame(&mut tab, 5, vec![]);
    assert!(!clip.observe(&s, NOW + 800));
    assert!(clip.stop(NOW + 1_000));
    assert_eq!(clip.coverage_gap(), None);

    let rendered = clip.render(&[], &[], None).unwrap();
    assert_eq!(rendered.frames, 5);
    let frames: Vec<RgbaImage> = (0..5).map(|i| apng_frame(&rendered.png, i)).collect();
    // (haut gauche, bas gauche, haut droite) pour chaque image.
    let seen: Vec<(bool, bool, bool)> = frames.iter().map(|f| (masked(f, 130, 110), masked(f, 130, 410), masked(f, 630, 60))).collect();
    assert_eq!(
        seen,
        vec![
            (true, false, false),  // image 1 : seulement en haut
            (false, true, false),  // image 2 : là où son relevé le situe, rien d'une autre image
            (false, true, true),   // image 3 : en bas, et le champ apparu
            (false, false, false), // image 4 : son relevé n'a plus de champ, rien n'est masqué
            (false, false, false), // image 5 : plus rien à masquer
        ]
    );
    // Hors des champs, l'image reste intacte.
    assert!(frames.iter().all(|f| f.pixel(400, 300) == Some(WHITE)));
}

/// Couverture incertaine : sans annonce, sans relevé, relevé d'une autre image, cadre non
/// inspectable, document modifiable ou trop de champs. Une prise en garde la première raison.
#[test]
fn us79_couverture_incertaine_dite_image_par_image() {
    let gap = |s: &TabSnapshot| s.frame.as_ref().unwrap().fields.gap;
    // Moteur sans annonce : un relevé reçu ne rend pas la couverture complète.
    let mut tab = live_tab(false, false);
    assert_eq!(gap(&surveyed_frame(&mut tab, 1, vec![])), Some(CoverageGap::Unsupported));

    let mut tab = surveyed_tab();
    assert_eq!(gap(&frame_snapshot(&mut tab, solid(800, 600, WHITE))), Some(CoverageGap::Missing));
    tab.event(EngineEvent::Fields { ack: 3, survey: RawFieldSurvey::default() });
    tab.event(EngineEvent::Frame { png: solid(800, 600, WHITE), ack: 4 });
    assert_eq!(gap(&tab.snapshot()), Some(CoverageGap::Stale), "relevé d'une image précédente");
    // Le relevé n'est pas réutilisé pour l'image suivante.
    assert_eq!(gap(&frame_snapshot(&mut tab, solid(800, 600, WHITE))), Some(CoverageGap::Missing));
    for (survey, expected) in [
        (RawFieldSurvey { opaque_frames: 1, ..RawFieldSurvey::default() }, CoverageGap::OpaqueFrame),
        (RawFieldSurvey { editable_document: true, ..RawFieldSurvey::default() }, CoverageGap::EditableDocument),
        (RawFieldSurvey { truncated: true, ..RawFieldSurvey::default() }, CoverageGap::TooMany),
        (RawFieldSurvey { fields: (0..=MAX_FIELDS as u64).map(|i| field(i, 1.0, 1.0)).collect(), ..RawFieldSurvey::default() }, CoverageGap::TooMany),
        // U79-B01 : une géométrie illisible est dite comme telle.
        (RawFieldSurvey { fields: vec![RawField { id: 1, x: f32::NAN, y: 0.0, width: 1.0, height: 1.0 }], ..RawFieldSurvey::default() }, CoverageGap::Unlocated),
        (RawFieldSurvey { unlocated: true, ..RawFieldSurvey::default() }, CoverageGap::Unlocated),
    ] {
        let mut tab = surveyed_tab();
        tab.event(EngineEvent::Fields { ack: 1, survey });
        tab.event(EngineEvent::Frame { png: solid(800, 600, WHITE), ack: 1 });
        assert_eq!(gap(&tab.snapshot()), Some(expected));
    }
    // Les champs situés d'un relevé incomplet restent masqués.
    let mut tab = surveyed_tab();
    tab.event(EngineEvent::Fields { ack: 1, survey: RawFieldSurvey { fields: vec![field(1, 10.0, 10.0)], opaque_frames: 2, ..RawFieldSurvey::default() } });
    tab.event(EngineEvent::Frame { png: solid(800, 600, WHITE), ack: 1 });
    let frame = tab.snapshot().frame.unwrap();
    assert_eq!(frame.fields.pixel_masks((800, 600)), vec![PixelRect { x: 8, y: 8, width: 64, height: 24 }]);

    // Une prise : une seule image sans relevé suffit à rendre sa couverture incertaine.
    let mut tab = surveyed_tab();
    let mut clip = ClipRecorder::start(&surveyed_frame(&mut tab, 1, vec![]), NOW).unwrap();
    assert!(!clip.observe(&frame_snapshot(&mut tab, solid(800, 600, [9, 9, 9, 255])), NOW + 200));
    assert!(!clip.observe(&surveyed_frame(&mut tab, 3, vec![]), NOW + 400));
    clip.stop(NOW + 500);
    assert_eq!(clip.coverage_gap(), Some(CoverageGap::Missing));

    // Une nouvelle navigation ne reprend pas les champs de l'ancien document.
    let mut tab = surveyed_tab();
    surveyed_frame(&mut tab, 1, vec![field(1, 100.0, 100.0)]);
    tab.input(PreviewInput::Reload).unwrap();
    tab.event(EngineEvent::NavigationRequest { request: "r1".into(), url: "http://127.0.0.1:3000/".into(), main_frame: true, redirect: false });
    tab.event(EngineEvent::Committed { url: "http://127.0.0.1:3000/".into() });
    tab.event(EngineEvent::Loaded);
    let s = surveyed_frame(&mut tab, 2, vec![field(1, 100.0, 400.0)]);
    let masks = s.frame.unwrap().fields.pixel_masks((800, 600));
    assert_eq!(masks, vec![PixelRect { x: 98, y: 398, width: 64, height: 24 }], "aucune enveloppe entre deux documents");
}

#[test]
fn us79_libelles_en_et_fr() {
    assert_eq!(CoverageGap::OpaqueFrame.text(), "An embedded frame can’t be inspected for input fields.");
    assert!(ImageRefusal::FieldsUncovered.text().starts_with("Input fields may be visible"));
    with_language(Language::French, || {
        assert_eq!(CoverageGap::Unsupported.text(), "Ce moteur d’aperçu ne sait pas situer les champs de saisie.");
        assert_eq!(CoverageGap::Missing.text(), "Les champs de saisie n’ont pas été situés pour chaque image.");
        // U79-A02 : une incertitude non localisable ne se lève plus par un masque.
        assert!(ImageRefusal::FieldsUncovered.text().contains("Retire l’image ou l’enregistrement concerné, ou refais la capture."));
        assert!(ImageRefusal::FrameUnmasked.text().starts_with("Un cadre intégré qui ne peut pas être inspecté est visible dans la zone envoyée."));
    });
    assert!(ImageRefusal::FrameUnmasked.text().contains("Mask the whole outlined frame"));
}

/// Constat de la recette réelle : une image peut montrer la page avant un défilement que le
/// relevé, pris après elle, voit déjà. Le champ défilant est masqué à sa place dans l'image
/// (relevé décalé du défilement) comme à sa place relevée (champ fixe).
#[test]
fn us79_defilement_entre_l_image_et_le_releve_compense() {
    let mut tab = surveyed_tab();
    tab.event(EngineEvent::Fields { ack: 1, survey: RawFieldSurvey { fields: vec![field(1, 100.0, 100.0)], scrolled: Some((0.0, 300.0)), ..RawFieldSurvey::default() } });
    tab.event(EngineEvent::Frame { png: solid(800, 600, WHITE), ack: 1 });
    let masks = tab.snapshot().frame.unwrap().fields.pixel_masks((800, 600));
    assert_eq!(masks, vec![PixelRect { x: 98, y: 98, width: 64, height: 24 }, PixelRect { x: 98, y: 398, width: 64, height: 24 }]);
    // Défilement nul ou illisible : aucune position de plus.
    for scrolled in [Some((0.0, 0.0)), Some((f32::NAN, 1.0)), None] {
        let mut tab = surveyed_tab();
        tab.event(EngineEvent::Fields { ack: 1, survey: RawFieldSurvey { fields: vec![field(1, 100.0, 100.0)], scrolled, ..RawFieldSurvey::default() } });
        tab.event(EngineEvent::Frame { png: solid(800, 600, WHITE), ack: 1 });
        assert_eq!(tab.snapshot().frame.unwrap().fields.pixel_masks((800, 600)).len(), 1, "{scrolled:?}");
    }
}

/// U79-A02 (revue RU79-R01, constat 2) : un formulaire remplacé par une confirmation. L'image de
/// la confirmation n'est masquée que par son relevé : rien des champs disparus. Une image sans
/// relevé ou au relevé périmé n'hérite d'aucun ancien rectangle : elle est incertaine (bloquée).
#[test]
fn us79_formulaire_remplace_par_une_confirmation_seul_son_releve_compte() {
    let mut tab = surveyed_tab();
    let form = surveyed_frame(&mut tab, 1, vec![field(1, 100.0, 100.0), field(2, 100.0, 140.0)]);
    assert_eq!(form.frame.unwrap().fields.pixel_masks((800, 600)).len(), 2);
    let done = surveyed_frame(&mut tab, 2, vec![]);
    let fields = done.frame.unwrap().fields;
    assert_eq!((fields.gap, fields.pixel_masks((800, 600))), (None, vec![]), "la confirmation reste visible");
    // Sans relevé : incertaine, sans masque hérité.
    let mut tab = surveyed_tab();
    surveyed_frame(&mut tab, 1, vec![field(1, 100.0, 100.0)]);
    let missing = frame_snapshot(&mut tab, solid(800, 600, WHITE)).frame.unwrap().fields;
    assert_eq!((missing.gap, missing.pixel_masks((800, 600))), (Some(CoverageGap::Missing), vec![]));
    // Relevé d'une autre image : périmé, incertaine, sans masque.
    tab.event(EngineEvent::Fields { ack: 8, survey: RawFieldSurvey { fields: vec![field(1, 100.0, 100.0)], ..RawFieldSurvey::default() } });
    tab.event(EngineEvent::Frame { png: solid(800, 600, WHITE), ack: 9 });
    let stale = tab.snapshot().frame.unwrap().fields;
    assert_eq!((stale.gap, stale.pixel_masks((800, 600))), (Some(CoverageGap::Stale), vec![]));
}

/// U79-A02 (revue RU79-R01, constat 5) : seul un cadre opaque situé se lève par un masque à la
/// main, et seulement si ce masque couvre toute sa partie envoyée. Un masque à côté, ou hors de
/// la projection, ne compte pas ; un cadre hors de la projection ne retient rien.
#[test]
fn us79_masque_a_la_main_leve_seulement_le_cadre_opaque_situe_qu_il_couvre() {
    let frame = RawFrame { x: 100.0, y: 50.0, width: 200.0, height: 100.0 };
    let mut tab = surveyed_tab();
    tab.event(EngineEvent::Fields { ack: 1, survey: RawFieldSurvey { opaque_frames: 1, opaque: vec![frame], ..RawFieldSurvey::default() } });
    tab.event(EngineEvent::Frame { png: solid(800, 600, WHITE), ack: 1 });
    let fields = tab.snapshot().frame.unwrap().fields;
    assert_eq!(fields.gap, Some(CoverageGap::OpaqueFrame));
    let bounds = (800, 600);
    let whole = PixelRect { x: 100, y: 50, width: 200, height: 100 };
    let open = |manual: &[PixelRect], sent: Option<PixelRect>| fields.block(bounds, manual, sent);
    let to_mask = Some(FieldBlock { gap: CoverageGap::OpaqueFrame, maskable: true });
    assert_eq!(fields.open_frames(bounds, &[], None), vec![whole]);
    assert_eq!(open(&[], None), to_mask);
    // À côté, ou presque tout : toujours ouvert.
    assert_eq!(open(&[PixelRect { x: 400, y: 300, width: 100, height: 100 }], None), to_mask);
    assert_eq!(open(&[PixelRect { x: 100, y: 50, width: 200, height: 99 }], None), to_mask);
    // Tout le cadre, d'un masque ou de deux qui se touchent : levé.
    assert_eq!(open(&[PixelRect { x: 90, y: 40, width: 220, height: 120 }], None), None);
    assert_eq!(open(&[PixelRect { x: 100, y: 50, width: 120, height: 100 }, PixelRect { x: 220, y: 50, width: 80, height: 100 }], None), None);
    // Projection sur la moitié gauche du cadre : seule cette moitié doit être couverte ; un masque
    // de la moitié droite (hors de la zone envoyée) ne compte pas.
    let crop = Some(PixelRect { x: 0, y: 0, width: 200, height: 300 });
    assert_eq!(fields.open_frames(bounds, &[], crop), vec![PixelRect { x: 100, y: 50, width: 100, height: 100 }]);
    assert_eq!(open(&[PixelRect { x: 200, y: 50, width: 100, height: 100 }], crop), to_mask);
    assert_eq!(open(&[PixelRect { x: 100, y: 50, width: 100, height: 100 }], crop), None);
    // Projection qui n'atteint pas le cadre : rien de lui n'est envoyé.
    assert_eq!(open(&[], Some(PixelRect { x: 400, y: 300, width: 200, height: 200 })), None);

    // Cadre opaque non situé, ou incertitude non localisable avec un cadre situé : aucun masque.
    let all = [PixelRect { x: 0, y: 0, width: 800, height: 600 }];
    for (survey, gap) in [
        (RawFieldSurvey { opaque_frames: 2, opaque: vec![frame], ..RawFieldSurvey::default() }, CoverageGap::OpaqueFrame),
        (RawFieldSurvey { opaque_frames: 1, opaque: vec![RawFrame { x: f32::NAN, ..frame }], ..RawFieldSurvey::default() }, CoverageGap::OpaqueFrame),
        (RawFieldSurvey { opaque_frames: 1, opaque: vec![frame], truncated: true, ..RawFieldSurvey::default() }, CoverageGap::TooMany),
        (RawFieldSurvey { opaque_frames: 1, opaque: vec![frame], editable_document: true, ..RawFieldSurvey::default() }, CoverageGap::EditableDocument),
    ] {
        let mut tab = surveyed_tab();
        tab.event(EngineEvent::Fields { ack: 1, survey });
        tab.event(EngineEvent::Frame { png: solid(800, 600, WHITE), ack: 1 });
        let fields = tab.snapshot().frame.unwrap().fields;
        assert_eq!(fields.block(bounds, &all, None), Some(FieldBlock { gap, maskable: false }), "{gap:?}");
    }
    for gap in [CoverageGap::Unsupported, CoverageGap::Missing, CoverageGap::Stale] {
        let cover = FieldCover::unsurveyed(Viewport::clamped(800, 600, 100), gap);
        assert_eq!(cover.block(bounds, &all, None), Some(FieldBlock { gap, maskable: false }));
    }
    // Un cadre situé hors de la vue n'est pas visible : il ne retient rien.
    let mut tab = surveyed_tab();
    tab.event(EngineEvent::Fields { ack: 1, survey: RawFieldSurvey { opaque_frames: 1, opaque: vec![RawFrame { x: 900.0, ..frame }], ..RawFieldSurvey::default() } });
    tab.event(EngineEvent::Frame { png: solid(800, 600, WHITE), ack: 1 });
    assert_eq!(tab.snapshot().frame.unwrap().fields.gap, None);

    // Prise : une image au cadre ouvert retient la prise ; une image non localisable l'emporte.
    let mut tab = surveyed_tab();
    let s = surveyed_frame(&mut tab, 1, vec![]);
    let mut clip = ClipRecorder::start(&s, NOW).unwrap();
    tab.event(EngineEvent::Fields { ack: 2, survey: RawFieldSurvey { opaque_frames: 1, opaque: vec![frame], ..RawFieldSurvey::default() } });
    tab.event(EngineEvent::Frame { png: solid(800, 600, [3, 3, 3, 255]), ack: 2 });
    assert!(!clip.observe(&tab.snapshot(), NOW + 200));
    clip.stop(NOW + 400);
    assert_eq!(clip.block(&[], None), to_mask);
    assert_eq!(clip.open_frames(&[], None), vec![whole]);
    assert_eq!(clip.block(&[whole], None), None);
    let mut tab = surveyed_tab();
    let s = surveyed_frame(&mut tab, 1, vec![]);
    let mut clip = ClipRecorder::start(&s, NOW).unwrap();
    tab.event(EngineEvent::Fields { ack: 2, survey: RawFieldSurvey { opaque_frames: 1, opaque: vec![frame], ..RawFieldSurvey::default() } });
    tab.event(EngineEvent::Frame { png: solid(800, 600, [3, 3, 3, 255]), ack: 2 });
    assert!(!clip.observe(&tab.snapshot(), NOW + 200));
    assert!(!clip.observe(&frame_snapshot(&mut tab, solid(800, 600, [4, 4, 4, 255])), NOW + 400));
    clip.stop(NOW + 600);
    assert_eq!(clip.block(&[whole], None), Some(FieldBlock { gap: CoverageGap::Missing, maskable: false }));
}

#[test]
fn us79_rectangle_couvert_par_une_union_de_masques() {
    let r = PixelRect { x: 10, y: 10, width: 10, height: 10 };
    assert!(r.covered_by(&[r]));
    assert!(!r.covered_by(&[]));
    assert!(r.covered_by(&[PixelRect { x: 0, y: 0, width: 15, height: 30 }, PixelRect { x: 15, y: 0, width: 15, height: 30 }]));
    assert!(!r.covered_by(&[PixelRect { x: 0, y: 0, width: 15, height: 30 }, PixelRect { x: 16, y: 0, width: 15, height: 30 }]), "une colonne découverte");
    // Quatre quarts, puis trois : le quatrième manque.
    let quarters = [
        PixelRect { x: 10, y: 10, width: 5, height: 5 },
        PixelRect { x: 15, y: 10, width: 5, height: 5 },
        PixelRect { x: 10, y: 15, width: 5, height: 5 },
        PixelRect { x: 15, y: 15, width: 5, height: 5 },
    ];
    assert!(r.covered_by(&quarters));
    assert!(!r.covered_by(&quarters[..3]));
    assert_eq!(r.intersect(PixelRect { x: 20, y: 10, width: 5, height: 5 }), None, "bord commun : vide");
}

// ---------- U79-B01 : capture fixe vérifiée et images en mouvement ----------

fn still(png: Vec<u8>, survey: RawFieldSurvey) -> Result<CapturedStill, CaptureRefusal> {
    Ok(CapturedStill { png, survey })
}

/// Une réponse publiée par l'onglet, à distinguer du flux d'images.
fn capture_sample(tab: &mut TabState, id: u64, png: Vec<u8>, survey: RawFieldSurvey) -> TabSnapshot {
    let page = SurveyPage { document: 7.0, width: 800.0, height: 600.0, ..SurveyPage::default() };
    tab.input(PreviewInput::Capture { id }).unwrap();
    tab.event(EngineEvent::Captured { id, outcome: still(png, RawFieldSurvey { page: Some(page), ..survey }) });
    tab.snapshot()
}

#[test]
fn us79_prise_controlee_origine_reponse_et_derniere_image() {
    let mut tab = surveyed_tab();
    let mut clip = ClipRecorder::start(&surveyed_frame(&mut tab, 1, vec![]), NOW).unwrap();
    let first = capture_sample(&mut tab, 1, solid(800, 600, WHITE), RawFieldSurvey::default());
    clip.capture(&first, 2, NOW);
    assert!(!clip.can_sample(), "réponse non demandée");
    clip.capture(&first, 1, NOW);
    assert!(clip.can_sample());
    let second = capture_sample(&mut tab, 2, solid(800, 600, [0, 100, 0, 255]), RawFieldSurvey::default());
    for (i, mut unrelated) in [first.clone(), second.clone(), second.clone()].into_iter().enumerate() {
        match i {
            0 => unrelated.still = None,
            1 => unrelated.session.push('x'),
            _ => unrelated.origin.push('x'),
        }
        clip.capture(&unrelated, 2, NOW + 1_000);
    }
    // Même numéro, autres pixels : une réponse répétée ne fait pas une deuxième capture.
    let replay = capture_sample(&mut tab, 1, solid(800, 600, [128, 128, 128, 255]), RawFieldSurvey::default());
    clip.capture(&replay, 1, NOW + 1_500);
    let mut only_one = clip.clone();
    assert!(only_one.stop(NOW + 1_600));
    assert!(!only_one.verified());
    assert_eq!(only_one.render_for_draft(&[], &[], None), Err(ImageRefusal::UnverifiedClip));
    clip.capture(&second, 2, NOW + 2_000);
    assert!(!clip.observe(&surveyed_frame(&mut tab, 2, vec![]), NOW + 3_000));
    let last = capture_sample(&mut tab, 3, solid(800, 600, [0, 0, 100, 255]), RawFieldSurvey::default());
    clip.capture(&last, 3, NOW + 29_999);
    assert!(clip.tick(NOW + 30_200));
    assert!(clip.verified());
    assert_eq!(clip.delays(), [2_000, 27_999, 1]);
    let bad = PixelRect { x: 790, y: 0, width: 11, height: 5 };
    for (masks, zones, crop) in [(vec![bad], vec![], None), (vec![], vec![bad], None), (vec![], vec![], Some(bad))] {
        assert_eq!(clip.render_for_draft(&masks, &zones, crop), Err(ImageRefusal::UnverifiedClip));
    }
    let rendered = clip.render_for_draft(&[], &[], Some(PixelRect { x: 0, y: 0, width: 32, height: 16 })).unwrap();
    assert_eq!((rendered.frames, rendered.duration_ms), (3, 30_000));
    assert_eq!(apng_frame(&rendered.png, 2).pixel(1, 1), Some([0, 0, 100, 255]));
}

#[test]
fn us79_prise_controlee_proportions_et_plafond_avant_ajout() {
    let mut tab = surveyed_tab();
    let mut clip = ClipRecorder::start(&surveyed_frame(&mut tab, 1, vec![]), NOW).unwrap();
    let pixels = solid(800, 600, WHITE);
    let first = capture_sample(&mut tab, 1, pixels.clone(), RawFieldSurvey::default());
    clip.capture(&first, 1, NOW);
    let mut bad = clip.clone();
    let cropped = capture_sample(&mut tab, 2, solid(800, 300, WHITE), RawFieldSurvey::default());
    bad.capture(&cropped, 2, NOW + 1_000);
    assert_eq!(bad.end(), Some(ClipEnd::Resized));
    assert!(!bad.verified());

    let second = capture_sample(&mut tab, 3, pixels.clone(), RawFieldSurvey::default());
    clip.capture(&second, 3, NOW + 1_000);
    // Simule un seul octet en trop sans allouer les 24 Mio du plafond.
    clip.bytes = MAX_CLIP_BYTES - pixels.len() + 1;
    let too_much = capture_sample(&mut tab, 4, pixels, RawFieldSurvey::default());
    clip.capture(&too_much, 4, NOW + 2_000);
    assert_eq!(clip.end(), Some(ClipEnd::Limit));
    assert_eq!(clip.frames().len(), 2);
    assert!(clip.verified());
}

#[test]
fn us79_prise_controlee_refuse_cadre_ou_releve_incomplet_meme_a_l_encodage() {
    let mut tab = surveyed_tab();
    let mut start = ClipRecorder::start(&surveyed_frame(&mut tab, 1, vec![]), NOW).unwrap();
    let first = capture_sample(&mut tab, 1, solid(800, 600, WHITE), RawFieldSurvey::default());
    start.capture(&first, 1, NOW);
    let opaque = RawFrame { x: 40.0, y: 80.0, width: 60.0, height: 40.0 };
    for (survey, refusal) in [
        (RawFieldSurvey { unlocated: true, ..RawFieldSurvey::default() }, ImageRefusal::FieldsUncovered),
        (RawFieldSurvey { opaque_frames: 1, opaque: vec![opaque], ..RawFieldSurvey::default() }, ImageRefusal::FrameUnmasked),
    ] {
        let mut clip = start.clone();
        let second = capture_sample(&mut tab, 2, solid(800, 600, WHITE), survey);
        clip.capture(&second, 2, NOW + 1_000);
        assert!(clip.stop(NOW + 1_000));
        assert_eq!(clip.delays(), [999, 1]);
        assert_eq!(clip.render_for_draft(&[], &[], None), Err(refusal));
        let mask = PixelRect { x: 40, y: 80, width: 60, height: 40 };
        let rendered = clip.render_for_draft(&[mask], &[], None);
        if refusal == ImageRefusal::FrameUnmasked {
            let png = rendered.unwrap().png;
            assert!(masked(&apng_frame(&png, 1), 80, 90));
        } else {
            assert_eq!(rendered, Err(refusal));
        }
    }
}

fn still_outcome(tab: &TabState) -> Option<(u64, Result<(), CaptureRefusal>)> {
    tab.snapshot().still.map(|s| (s.id, s.outcome.map(|_| ())))
}

/// La capture fixe demandée part vers le moteur et revient dans `still`, couverte par son seul
/// relevé (une position par champ). Sans annonce, elle est refusée aussitôt ; une navigation, une
/// autre taille ou la perte du moteur pendant la capture la refusent ; la réponse d'une demande
/// remplacée est écartée ; une image illisible est un échec.
#[test]
fn u79b_capture_fixe_publiee_avec_sa_couverture() {
    let mut tab = surveyed_tab();
    assert_eq!(tab.input(PreviewInput::Capture { id: 5 }), Ok(vec![EngineCommand::Capture { id: 5 }]));
    assert!(tab.snapshot().capturing);
    let survey = RawFieldSurvey { fields: vec![field(1, 10.0, 10.0)], scrolled: Some((0.0, 50.0)), moving: true, ..RawFieldSurvey::default() };
    tab.event(EngineEvent::Captured { id: 5, outcome: still(solid(800, 600, WHITE), survey) });
    let s = tab.snapshot();
    assert!(!s.capturing);
    let capture = s.still.unwrap();
    assert_eq!((capture.id, capture.generation), (5, s.generation));
    let frame = capture.outcome.unwrap();
    assert_eq!((frame.width, frame.height, frame.generation), (800, 600, s.generation));
    assert_eq!(frame.fields.pixel_masks((800, 600)), vec![PixelRect { x: 8, y: 8, width: 64, height: 24 }], "une seule position");
    assert!(frame.fields.complete());

    let mut tab = live_tab(false, false);
    assert_eq!(tab.input(PreviewInput::Capture { id: 6 }), Ok(vec![]), "sans annonce, rien ne part");
    assert_eq!(still_outcome(&tab), Some((6, Err(CaptureRefusal::Unsupported))));

    let mut tab = surveyed_tab();
    tab.input(PreviewInput::Capture { id: 7 }).unwrap();
    tab.input(PreviewInput::Reload).unwrap();
    assert_eq!(still_outcome(&tab), Some((7, Err(CaptureRefusal::NotReady))), "navigation pendant la capture");
    tab.event(EngineEvent::Captured { id: 7, outcome: still(solid(800, 600, WHITE), RawFieldSurvey::default()) });
    assert_eq!(still_outcome(&tab), Some((7, Err(CaptureRefusal::NotReady))), "réponse tardive écartée");
    assert_eq!(tab.input(PreviewInput::Capture { id: 8 }), Ok(vec![]), "page en chargement");
    assert_eq!(still_outcome(&tab), Some((8, Err(CaptureRefusal::NotReady))));

    let mut tab = surveyed_tab();
    tab.input(PreviewInput::Capture { id: 9 }).unwrap();
    tab.input(PreviewInput::Resize(Viewport::clamped(700, 600, 200))).unwrap();
    assert_eq!(still_outcome(&tab), Some((9, Err(CaptureRefusal::NotReady))), "taille changée");

    let mut tab = surveyed_tab();
    tab.input(PreviewInput::Capture { id: 10 }).unwrap();
    tab.input(PreviewInput::Capture { id: 11 }).unwrap();
    assert_eq!(still_outcome(&tab), Some((10, Err(CaptureRefusal::NotReady))), "demande remplacée");
    tab.event(EngineEvent::Captured { id: 10, outcome: still(solid(800, 600, WHITE), RawFieldSurvey::default()) });
    assert_eq!(still_outcome(&tab), Some((10, Err(CaptureRefusal::NotReady))));
    assert!(tab.snapshot().capturing);
    tab.event(EngineEvent::Captured { id: 11, outcome: Err(CaptureRefusal::Moving) });
    assert_eq!(still_outcome(&tab), Some((11, Err(CaptureRefusal::Moving))));

    tab.input(PreviewInput::Capture { id: 12 }).unwrap();
    tab.event(EngineEvent::Captured { id: 12, outcome: still(vec![1, 2, 3], RawFieldSurvey::default()) });
    assert_eq!(still_outcome(&tab), Some((12, Err(CaptureRefusal::Failed))), "image illisible");
    tab.input(PreviewInput::Capture { id: 13 }).unwrap();
    tab.engine_lost();
    assert_eq!(still_outcome(&tab), Some((13, Err(CaptureRefusal::NotReady))), "moteur perdu");
}

/// Une image `moving` (relevés qui l'encadrent différents) n'est jamais retenue dans la prise ; la
/// capture vérifiée qui la suit l'est. Une prise qui commence sur une image `moving` est retenue
/// pour ce mouvement, sans remède par un masque.
#[test]
fn u79b_prise_sans_image_en_mouvement() {
    let moving = |fields| RawFieldSurvey { fields, moving: true, ..RawFieldSurvey::default() };
    let mut tab = surveyed_tab();
    let mut clip = ClipRecorder::start(&surveyed_frame(&mut tab, 1, vec![]), NOW).unwrap();
    tab.event(EngineEvent::Fields { ack: 2, survey: moving(vec![field(1, 10.0, 10.0)]) });
    tab.event(EngineEvent::Frame { png: solid(800, 600, [9, 9, 9, 255]), ack: 2 });
    let s = tab.snapshot();
    assert!(s.frame.as_ref().unwrap().fields.moving && !s.frame.as_ref().unwrap().fields.complete());
    assert!(!clip.observe(&s, NOW + 200));
    assert_eq!(clip.frames().len(), 1, "image en mouvement écartée");
    tab.event(EngineEvent::Fields { ack: u32::MAX, survey: RawFieldSurvey { fields: vec![field(1, 10.0, 10.0)], ..RawFieldSurvey::default() } });
    tab.event(EngineEvent::Frame { png: solid(800, 600, [8, 8, 8, 255]), ack: u32::MAX });
    assert!(!clip.observe(&tab.snapshot(), NOW + 400));
    assert_eq!(clip.frames().len(), 2, "la capture vérifiée est retenue");
    clip.stop(NOW + 500);
    assert_eq!((clip.coverage_gap(), clip.block(&[], None)), (None, None));

    let mut tab = surveyed_tab();
    tab.event(EngineEvent::Fields { ack: 1, survey: moving(vec![]) });
    tab.event(EngineEvent::Frame { png: solid(800, 600, WHITE), ack: 1 });
    let mut clip = ClipRecorder::start(&tab.snapshot(), NOW).unwrap();
    clip.stop(NOW + 100);
    assert_eq!(clip.coverage_gap(), Some(CoverageGap::Moving));
    assert_eq!(clip.block(&[PixelRect { x: 0, y: 0, width: 800, height: 600 }], None), Some(FieldBlock { gap: CoverageGap::Moving, maskable: false }), "aucun masque n'y supplée");
}

/// La concordance porte sur la page (document, dimensions, défilement) et la géométrie.
/// U79-B02 (revue RU79B-R01) : deux relevés sans page connue ne concordent pas.
#[test]
fn u79b_concordance_des_releves() {
    let page = SurveyPage { document: 1.5e12, width: 800.0, height: 600.0, scroll_x: 0.0, scroll_y: 0.0 };
    let base = RawFieldSurvey { fields: vec![field(1, 10.0, 10.0)], page: Some(page), ..RawFieldSurvey::default() };
    assert!(base.concordant(&base.clone()));
    assert!(base.concordant(&RawFieldSurvey { moving: true, scrolled: Some((0.0, 4.0)), ..base.clone() }), "marques dérivées ignorées");
    for other in [
        RawFieldSurvey { page: Some(SurveyPage { document: 1.6e12, ..page }), ..base.clone() },
        RawFieldSurvey { page: Some(SurveyPage { width: 801.0, ..page }), ..base.clone() },
        RawFieldSurvey { page: Some(SurveyPage { scroll_y: 1.0, ..page }), ..base.clone() },
        RawFieldSurvey { page: None, ..base.clone() },
        RawFieldSurvey { fields: vec![field(1, 10.0, 10.5)], ..base.clone() },
        RawFieldSurvey { fields: vec![field(2, 10.0, 10.0)], ..base.clone() },
        RawFieldSurvey { opaque_frames: 1, opaque: vec![RawFrame { x: 0.0, y: 0.0, width: 10.0, height: 10.0 }], ..base.clone() },
        RawFieldSurvey { unlocated: true, ..base.clone() },
        RawFieldSurvey { truncated: true, ..base.clone() },
    ] {
        assert!(!base.concordant(&other), "{other:?}");
    }
    let simulated = RawFieldSurvey { fields: vec![field(1, 10.0, 10.0)], ..RawFieldSurvey::default() };
    assert!(!simulated.concordant(&simulated.clone()), "sans dimensions, rien ne dit que la page est la même");
    with_language(Language::French, || {
        assert_eq!(CoverageGap::Moving.text(), "La page a changé pendant la prise de l’image.");
        assert_eq!(CoverageGap::Capturing.text(), "La capture est en cours de vérification.");
        assert_eq!(CoverageGap::Unlocated.text(), "La position d’un champ de saisie ou d’un cadre n’a pas pu être établie.");
    });
}

/// U79-B02 (revue RU79B-R01, limite) : les dimensions relevées sont comparées à celles de la vue
/// qui convertit les masques. Un écart (autre écran, autre taille, réglages restaurés par le
/// moteur) suit le chemin « la page a bougé » : image du flux `moving`, capture fixe refusée.
#[test]
fn u79b2_dimensions_relevees_comparees_a_la_vue() {
    let page = SurveyPage { document: 1.5e12, width: 800.0, height: 600.0, scroll_x: 0.0, scroll_y: 0.0 };
    let view = Viewport::clamped(800, 600, 200);
    let same = RawFieldSurvey { fields: vec![field(1, 10.0, 10.0)], page: Some(page), ..RawFieldSurvey::default() };
    assert!(FieldCover::from_survey(&same, view).complete());
    for other in [SurveyPage { width: 1024.0, ..page }, SurveyPage { height: 599.0, ..page }] {
        let survey = RawFieldSurvey { page: Some(other), ..same.clone() };
        let cover = FieldCover::from_survey(&survey, view);
        assert!(cover.moving, "{other:?}");
        assert_eq!(cover.reason(), Some(CoverageGap::Moving));
    }
    let resized = RawFieldSurvey { page: Some(SurveyPage { width: 1024.0, ..page }), ..same.clone() };
    let mut tab = surveyed_tab();
    tab.event(EngineEvent::Fields { ack: 1, survey: resized.clone() });
    tab.event(EngineEvent::Frame { png: solid(800, 600, WHITE), ack: 1 });
    assert!(tab.snapshot().frame.unwrap().fields.moving, "image du flux");
    tab.input(PreviewInput::Capture { id: 1 }).unwrap();
    tab.event(EngineEvent::Captured { id: 1, outcome: still(solid(800, 600, WHITE), resized) });
    assert_eq!(still_outcome(&tab), Some((1, Err(CaptureRefusal::Resized))), "capture fixe : U23-A01, le vrai motif");
    tab.input(PreviewInput::Capture { id: 2 }).unwrap();
    tab.event(EngineEvent::Captured { id: 2, outcome: still(solid(800, 600, WHITE), same) });
    assert_eq!(still_outcome(&tab), Some((2, Ok(()))), "mêmes dimensions : admise");
}

/// U23-A01 : après un changement de taille, l'image de l'ancienne vue reste affichée, mais périmée
/// (ni prise pour une preuve, ni présentée comme la page en direct) jusqu'à la première image de
/// la nouvelle vue. Revenir à l'ancienne taille la rend de nouveau valable.
#[test]
fn u23a01_image_de_l_ancienne_vue_perimee_apres_un_changement_de_taille() {
    let mut tab = surveyed_tab();
    assert!(!surveyed_frame(&mut tab, 1, vec![]).frame_is_stale);
    tab.input(PreviewInput::Resize(Viewport::clamped(556, 797, 200))).unwrap();
    let s = tab.snapshot();
    assert!(s.frame.is_some(), "l'ancienne image reste affichée");
    assert!(s.frame_is_stale, "mais périmée");
    tab.event(EngineEvent::Fields { ack: 2, survey: RawFieldSurvey::default() });
    tab.event(EngineEvent::Frame { png: solid(556, 797, WHITE), ack: 2 });
    assert!(!tab.snapshot().frame_is_stale, "image de la nouvelle vue");
    tab.input(PreviewInput::Resize(Viewport::clamped(800, 600, 200))).unwrap();
    assert!(tab.snapshot().frame_is_stale);
    tab.input(PreviewInput::Resize(Viewport::clamped(556, 797, 200))).unwrap();
    assert!(!tab.snapshot().frame_is_stale, "retour à la vue de l'image");
}

/// U23-A02, constat 2 (bloquant) : l'époque de la vue. Une image partie du pilote avant qu'il
/// prenne la nouvelle taille arrive après elle ; de mêmes proportions (1024 × 768 à 100 %, puis
/// 512 × 384 à 200 % : 1024 × 768 pixels dans les deux cas), elle n'est pourtant pas de cette vue.
/// Elle est écartée jusqu'à ce que le pilote annonce la vue ([`EngineEvent::Resized`]). Sur
/// l'image périmée, la sélection est refusée et dit pourquoi, en anglais et en français ; la
/// sélection se termine sur la cause, sans attendre de réponse. Ensuite tout repart.
#[test]
fn u23a02_image_d_une_ancienne_vue_de_memes_proportions_ecartee_et_selection_refusee() {
    let link = VerifiedLink { url: "http://127.0.0.1:3000/".into(), mode: LinkMode::Verified, task_id: "a".into(), process: None, checked_at_ms: NOW };
    let (origin, start) = PreviewOrigin::from_link(&link, "a", NOW).unwrap();
    let (opening, wanted) = (Viewport::clamped(1024, 768, 100), Viewport::clamped(512, 384, 200));
    let mut tab = TabState::new("a".into(), TabId(1), origin, LinkMode::Verified, start, opening);
    tab.allow_proof(true, false);
    tab.allow_fields(true);
    assert_eq!(tab.event(EngineEvent::Ready)[0], EngineCommand::Resize(opening));
    tab.event(EngineEvent::Resized(opening));
    tab.event(EngineEvent::NavigationRequest { request: "r0".into(), url: "http://127.0.0.1:3000/".into(), main_frame: true, redirect: false });
    tab.event(EngineEvent::Committed { url: "http://127.0.0.1:3000/".into() });
    tab.event(EngineEvent::Loaded);
    let frame = |tab: &mut TabState, ack: u32, color: [u8; 4]| {
        tab.event(EngineEvent::Fields { ack, survey: RawFieldSurvey::default() });
        tab.event(EngineEvent::Frame { png: solid(1024, 768, color), ack });
        tab.snapshot()
    };
    let old = frame(&mut tab, 1, WHITE).frame.unwrap();
    assert_eq!(tab.input(PreviewInput::Resize(wanted)), Ok(vec![EngineCommand::Resize(wanted)]));
    // Partie avant que le pilote prenne la nouvelle taille : mêmes pixels, autre vue.
    let s = frame(&mut tab, 2, [1, 2, 3, 255]);
    assert_eq!(s.frame.as_ref().map(|f| f.png.clone()), Some(old.png.clone()), "image de l'ancienne vue écartée");
    assert!(s.frame_is_stale);
    assert_eq!(s.dropped_frames, 1);
    // Sélection sur l'image périmée : refusée, avec sa raison ; la sélection en attente se
    // termine sur la cause (aucune réponse du moteur n'est attendue).
    assert_eq!(tab.input(PreviewInput::Pick { x: 100.0, y: 100.0 }), Err(InputRefusal::StaleFrame));
    let s = tab.snapshot();
    assert!(!s.picking);
    assert_eq!(s.pick.as_ref().map(|p| p.outcome.clone()), Some(PickOutcome::Drifted(DriftCause::Resized)));
    assert_eq!(s.refusal, Some(InputRefusal::StaleFrame));
    assert_eq!(InputRefusal::StaleFrame.text(), "The image isn’t up to date yet. Wait for it to refresh, then click again.");
    with_language(Language::French, || {
        assert_eq!(InputRefusal::StaleFrame.text(), "L’image n’est pas encore à jour. Attends qu’elle se rafraîchisse, puis clique à nouveau.");
    });
    // Le pilote annonce la vue : ses images sont de nouveau prises, la sélection repart.
    tab.event(EngineEvent::Resized(wanted));
    let s = frame(&mut tab, 3, [9, 9, 9, 255]);
    assert_ne!(s.frame.as_ref().map(|f| f.png.clone()), Some(old.png.clone()));
    assert!(!s.frame_is_stale);
    assert_eq!(s.frame.unwrap().fields.viewport, wanted);
    assert!(matches!(tab.input(PreviewInput::Pick { x: 100.0, y: 100.0 }).as_deref(), Ok([EngineCommand::Pick { .. }])));
    // Un moteur qui n'annonce jamais sa vue (doubles) n'est pas jugé ainsi.
    let mut tab = surveyed_tab();
    surveyed_frame(&mut tab, 1, vec![]);
    tab.input(PreviewInput::Resize(Viewport::clamped(556, 797, 200))).unwrap();
    tab.event(EngineEvent::Fields { ack: 2, survey: RawFieldSurvey::default() });
    tab.event(EngineEvent::Frame { png: solid(556, 797, WHITE), ack: 2 });
    assert!(!tab.snapshot().frame_is_stale);
}
