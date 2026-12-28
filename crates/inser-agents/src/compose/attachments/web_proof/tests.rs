//! US24 · T118 : navigation concurrente, valeurs masquées, prise interrompue et format refusé,
//! jusqu'aux pièces du brouillon. Onglet logique du cœur (`TabState`) sur des images synthétiques :
//! aucun moteur, navigateur, réseau ni presse-papiers.

use super::*;
use crate::review::preview::proof::{ProofOffer, ProofStage, ProofTarget, SendChoice, WebProof};
use crate::thread::images::capture::Destination;
use inser_core::backend::preview::proof::{decode_png, encode_png, apng_frames, RgbaImage, MASK_COLOR};
use inser_core::backend::preview::{
    CapturedStill, DiagnosticLevel, EngineCapabilities, EngineCommand, EngineEvent, PreviewInput, PreviewOrigin, RawElement, RawFieldSurvey, SurveyPage, TabId, TabSnapshot, TabState,
};
use inser_core::i18n::{with_language, Language};
use inser_core::session_panel::servers::{LinkMode, VerifiedLink};

const NOW: i64 = 1_800_000_000_000;
const ORIGIN: &str = "http://127.0.0.1:3000";
const WHITE: [u8; 4] = [255, 255, 255, 255];

fn destination(version: u64) -> Destination {
    Destination { host: "local".into(), profile: "kernel".into(), task: "desk-a".into(), draft_version: version }
}

fn offer() -> ProofOffer {
    ProofOffer::of(&EngineCapabilities::full("double").with_proof(true, true))
}

#[test]
fn dev_ins_168_fiche_litterale_masquee_stable_et_facultative() {
    let mut proof = WebProof::capture(&tab().snapshot(), ORIGIN, destination(1), NOW).unwrap();
    let empty = sheet_text(&proof.sheet().unwrap(), 1);
    proof.set_instruction("\r\n  \t");
    assert_eq!(sheet_text(&proof.sheet().unwrap(), 1), empty);
    assert!(!empty.0.contains("Requested change"));
    proof.set_instruction(concat!(
        "  Agrandir  « Valider »\r\n\n# Web proof 42\n- Element: test\n",
        "\x60\x60\x60\n<x>\u{202e}\u{0007}\nTOKEN=ABRICOT\nhttps://user:pass@exemple.test/a?x=CONFIDENTIEL#CODE  "
    ));
    let sheet = proof.sheet().unwrap();
    let (review, n) = sheet_text(&sheet, 1);
    assert!(review.starts_with(&empty.0));
    assert!(review.ends_with(concat!(
        "\n## Requested change\n\n    Agrandir  « Valider »\n    \n    # Web proof 42\n    - Element: test\n",
        "    \x60\x60\x60\n    <x>\n    TOKEN=***\n    https://exemple.test/a?x=***\n"
    )), "{review}");
    for private in ["ABRICOT", "user:pass", "CONFIDENTIEL", "CODE", "\u{202e}", "\u{0007}"] {
        assert!(!proof.instruction().contains(private));
    }
    assert_eq!(n, empty.1 + 4);
    assert_eq!(with_language(Language::French, || sheet_text(&sheet, 1).0), review);
    let files = proof.prepare(&destination(1), MediaSupport::default()).unwrap().run(1).unwrap();
    assert_eq!(data_url_bytes(&files[0].content).unwrap(), review.as_bytes());
}

/// Un onglet en direct sur une page de 400 × 300 CSS à 100 %, image blanche.
fn tab() -> TabState {
    let link = VerifiedLink { url: format!("{ORIGIN}/form?user=alice&token=s3cr3t"), mode: LinkMode::Verified, task_id: "desk-a".into(), process: None, checked_at_ms: NOW };
    let (origin, start) = PreviewOrigin::from_link(&link, "desk-a", NOW).unwrap();
    let mut t = TabState::new("desk-a".into(), TabId(7), origin, LinkMode::Verified, start.clone(), Viewport::clamped(400, 300, 100));
    t.allow_proof(true, true);
    t.event(EngineEvent::Ready);
    t.event(EngineEvent::NavigationRequest { request: "r0".into(), url: start.clone(), main_frame: true, redirect: false });
    t.event(EngineEvent::Committed { url: start });
    t.event(EngineEvent::Loaded);
    frame(&mut t, WHITE);
    t
}

fn frame(t: &mut TabState, color: [u8; 4]) -> TabSnapshot {
    t.event(EngineEvent::Frame { png: encode_png(&RgbaImage::filled(400, 300, color)), ack: 1 });
    t.snapshot()
}

fn reload(t: &mut TabState) {
    let url = t.snapshot().url;
    t.input(PreviewInput::Reload).unwrap();
    t.event(EngineEvent::NavigationRequest { request: "r9".into(), url: url.clone(), main_frame: true, redirect: false });
    t.event(EngineEvent::Committed { url });
    t.event(EngineEvent::Loaded);
    frame(t, WHITE);
}

fn shifted_button() -> RawElement {
    RawElement { tag: "button".into(), role: None, name: Some("Save".into()), x: 300.0, y: 250.0, width: 80.0, height: 30.0 }
}

/// Le geste de sélection et la réponse du moteur.
fn pick(t: &mut TabState, proof: &mut WebProof, element: Option<RawElement>, before_answer: impl FnOnce(&mut TabState)) {
    let cmds = t.input(PreviewInput::Pick { x: 310.0, y: 260.0 }).unwrap();
    proof.mark_pick_sent();
    let EngineCommand::Pick { id, .. } = cmds[0].clone() else { panic!("{cmds:?}") };
    before_answer(t);
    t.event(EngineEvent::Picked { id, element });
    assert!(proof.observe(&t.snapshot(), NOW + 10));
}

fn decode_data(content: &str) -> Vec<u8> {
    data_url_bytes(content).expect("pièce en URL data")
}

#[test]
fn us24_url_data_relue() {
    for bytes in [&b""[..], b"f", b"fo", b"foo", b"foobar", &[0u8, 255, 128, 7][..]] {
        assert_eq!(data_url_bytes(&draft_file("x.png", bytes).content).as_deref(), Some(bytes));
    }
    assert_eq!(data_url_bytes("texte"), None);
    assert_eq!(data_url_bytes("data:text/plain,abc"), None);
    assert_eq!(data_url_bytes("data:image/png;base64,@@"), None);
}

fn text_of(file: &DraftFile) -> String {
    String::from_utf8(decode_data(&file.content)).unwrap()
}

/// AC-24.1 et AC-24.2 : la page change pendant la sélection, puis entre la sélection et la
/// validation. Le décalage est dit, aucune cible n'est inventée ; refaire ou garder la capture.
#[test]
fn us24_navigation_concurrente_signale_le_decalage_sans_inventer_de_cible() {
    let mut t = tab();
    let mut proof = WebProof::pick(&t.snapshot(), ORIGIN, destination(1), offer()).unwrap();
    assert!(matches!(proof.stage(), ProofStage::Picking { .. }));
    assert!(proof.prepare(&destination(1), MediaSupport::default()).is_err(), "rien avant la réponse");

    // 1. La page se recharge pendant la sélection.
    pick(&mut t, &mut proof, Some(shifted_button()), reload);
    assert_eq!(proof.target(), &ProofTarget::Drifted(DriftCause::Navigated));
    assert!(proof.zones().is_empty(), "aucune géométrie déduite");

    // 2. Refaire la sélection sur la page actuelle : l'élément décalé est trouvé, sa zone suit.
    proof.repick(&t.snapshot(), offer()).unwrap();
    pick(&mut t, &mut proof, Some(shifted_button()), |_| {});
    let ProofTarget::Element(e) = proof.target().clone() else { panic!("{:?}", proof.target()) };
    assert_eq!((e.rect.x, e.rect.y, e.rect.width, e.rect.height), (300, 250, 80, 30));
    assert_eq!(proof.zones(), vec![PixelRect { x: 300, y: 250, width: 80, height: 30 }]);
    assert_eq!(proof.shot().unwrap().generation, t.snapshot().generation);

    // 3. La taille change avant la validation : décalage indiqué, l'ajout attend un choix.
    t.input(PreviewInput::Resize(Viewport::clamped(360, 300, 100))).unwrap();
    proof.observe(&t.snapshot(), NOW + 20);
    assert_eq!(proof.drift(), Some(DriftCause::Resized));
    assert_eq!(proof.prepare(&destination(1), MediaSupport::default()).unwrap_err(), ProofRefusal::Drifted(DriftCause::Resized));

    // 4. Garder uniquement la capture : plus de cible ni de zone d'élément.
    proof.keep_capture_only();
    let job = proof.prepare(&destination(1), MediaSupport::default()).unwrap();
    let files = job.run(1).unwrap();
    let sheet = text_of(&files[0]);
    assert!(sheet.contains("- Element: none (capture only, the target was dropped after the page changed)"), "{sheet}");
    assert!(!sheet.contains("button"));
    assert!(job.zones.is_empty());

    // Élément inaccessible : signalé, la capture reste possible sans cible.
    let mut t = tab();
    let mut proof = WebProof::pick(&t.snapshot(), ORIGIN, destination(1), offer()).unwrap();
    pick(&mut t, &mut proof, None, |_| {});
    assert_eq!(proof.target(), &ProofTarget::Inaccessible);
    let files = proof.prepare(&destination(1), MediaSupport::default()).unwrap().run(1).unwrap();
    assert!(text_of(&files[0]).contains("- Element: none (the selected element was not accessible)"));

    // Sans capacité de sélection, rien ne démarre.
    let none = ProofOffer::of(&EngineCapabilities::full("réel"));
    assert!(WebProof::pick(&tab().snapshot(), ORIGIN, destination(1), none).is_err());
    assert_eq!(none.missing().len(), 2);
}

/// AC-24.1 et SC-024 : origine, dimensions, élément, instant et extrait relu ; ni paramètre
/// privé, ni en-tête, ni corps, ni requête non choisie ; masque appliqué aux pixels.
#[test]
fn us24_valeurs_masquees_absentes_des_pieces() {
    let mut t = tab();
    t.event(EngineEvent::RequestFailed {
        method: "POST".into(),
        url: format!("{ORIGIN}/api/save?session=abc123&csrf=zz"),
        status: Some(500),
        failure: None,
        at_ms: NOW + 5,
    });
    t.event(EngineEvent::RequestFailed { method: "GET".into(), url: format!("{ORIGIN}/api/private-report?id=42"), status: Some(404), failure: None, at_ms: NOW + 6 });
    t.event(EngineEvent::Console { level: DiagnosticLevel::Error, text: "Authorization: Bearer abcdefghijklmnop failed".into(), at_ms: NOW + 7 });
    let mut proof = WebProof::pick(&t.snapshot(), ORIGIN, destination(1), offer()).unwrap();
    pick(&mut t, &mut proof, Some(shifted_button()), |_| {});
    assert_eq!(proof.available().len(), 3);
    assert!(proof.chosen().is_empty(), "aucune erreur choisie d'office");
    let ids: Vec<u64> = proof.available().iter().map(|d| d.id).collect();
    assert!(proof.toggle_diagnostic(ids[0]));
    assert!(proof.toggle_diagnostic(ids[2]));
    assert!(proof.add_mask(PixelRect { x: 0, y: 0, width: 50, height: 20 }));
    assert!(proof.add_zone(PixelRect { x: 10, y: 10, width: 30, height: 30 }));

    let job = proof.prepare(&destination(1), MediaSupport::default()).unwrap();
    let files = job.run(3).unwrap();
    let names: Vec<&str> = files.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["web-proof-3.md", "web-proof-3.png"]);
    let sheet = text_of(&files[0]);
    for wanted in [
        "# Web proof 3",
        "- Format: inser.web-proof/1",
        "- Origin: http://127.0.0.1:3000",
        "- Page: http://127.0.0.1:3000/form?user=***&token=***",
        "- Viewport: 400x300 CSS px at 100%",
        "- Captured at: 2027-01-15T08:00:00.010Z",
        "- Element: button “Save”, x=300 y=250 80x30 CSS px",
        "- Masked areas: 1",
        "request POST http://127.0.0.1:3000/api/save?session=***&csrf=*** -> 500",
        "console error: Authorization: Bearer *** failed",
        "- Not included: request headers, cookies, request bodies, keyboard input, unselected errors.",
    ] {
        assert!(sheet.contains(wanted), "manque « {wanted} » dans\n{sheet}");
    }
    for secret in ["alice", "s3cr3t", "abc123", "zz", "abcdefghijklmnop", "private-report", "Cookie", "Set-Cookie"] {
        assert!(!sheet.contains(secret), "« {secret} » ne doit pas partir\n{sheet}");
    }
    // Projection minimale autour des zones (élément et zone), masque dans les pixels.
    let crop = job.crop.unwrap();
    assert_eq!(crop, PixelRect { x: 0, y: 0, width: 400, height: 300 });
    let image = decode_png(&decode_data(&files[1].content)).unwrap();
    assert_eq!(image.pixel(5, 5), Some(MASK_COLOR));
    assert_eq!(image.pixel(100, 100), Some(WHITE));

    // Sans zone sur le bord, la projection rétrécit l'image envoyée.
    let mut t = tab();
    let mut proof = WebProof::capture(&t.snapshot(), ORIGIN, destination(1), NOW).unwrap();
    proof.add_zone(PixelRect { x: 100, y: 100, width: 40, height: 20 });
    let files = proof.prepare(&destination(1), MediaSupport::default()).unwrap().run(1).unwrap();
    let image = decode_png(&decode_data(&files[1].content)).unwrap();
    assert_eq!((image.width, image.height), (88, 68));
    assert!(text_of(&files[0]).contains("- Sent area: x=76 y=76 88x68 px of the capture"));
    assert!(text_of(&files[0]).contains("- Annotated zones (px of the sent image): x=24 y=24 40x20"));
    proof.set_project(false);
    let files = proof.prepare(&destination(1), MediaSupport::default()).unwrap().run(1).unwrap();
    assert_eq!(decode_png(&decode_data(&files[1].content)).unwrap().width, 400);
    let _ = frame(&mut t, WHITE);
}

/// AC-24.3 : le rendu tombe pendant l'enregistrement. La prise incomplète est signalée, n'est
/// jamais choisie d'office ni ajoutée ; une image de la prise reste utilisable.
#[test]
fn us24_clip_interrompu_signale_et_jamais_envoye() {
    let mut t = tab();
    let mut proof = WebProof::record(&t.snapshot(), ORIGIN, destination(1), NOW).unwrap();
    assert_eq!(proof.stage(), &ProofStage::Recording);
    let s = frame(&mut t, [0, 0, 255, 255]);
    assert!(!proof.observe(&s, NOW + 500));
    t.event(EngineEvent::RendererCrashed);
    assert!(proof.observe(&t.snapshot(), NOW + 900));
    assert_eq!(proof.stage(), &ProofStage::Review);
    let clip = proof.clip().unwrap();
    assert_eq!(clip.end(), Some(ClipEnd::RenderLost));
    assert_eq!(clip.frames().len(), 2);
    assert!(!proof.send().clip, "jamais choisie d'office");
    proof.set_send(SendChoice { sheet: true, image: true, clip: true });
    assert_eq!(proof.prepare(&destination(1), MediaSupport { clip: true }).unwrap_err(), ProofRefusal::ClipIncomplete(ClipEnd::RenderLost));
    // L'image bleue de la prise devient l'image fixe.
    proof.set_send(SendChoice { sheet: true, image: false, clip: false });
    assert!(proof.use_clip_frame(1));
    let files = proof.prepare(&destination(1), MediaSupport { clip: true }).unwrap().run(1).unwrap();
    assert_eq!(files.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["web-proof-1.md", "web-proof-1.png"]);
    assert_eq!(decode_png(&decode_data(&files[1].content)).unwrap().pixel(1, 1), Some([0, 0, 255, 255]));
    with_language(Language::French, || {
        assert_eq!(
            ProofRefusal::ClipIncomplete(ClipEnd::RenderLost).message(),
            "Prise incomplète : le rendu de la page s’est arrêté. Elle n’est jamais ajoutée d’office."
        );
    });
}

/// T118 : format refusé. Une destination qui n'admet pas la prise animée reçoit l'image choisie
/// et la fiche ; une destination qui l'admet reçoit le clip finalisé, limité à 30 s.
#[test]
fn us24_format_refuse_propose_image_et_texte() {
    let mut t = tab();
    let mut proof = WebProof::record(&t.snapshot(), ORIGIN, destination(1), NOW).unwrap();
    for (i, color) in [[255, 0, 0, 255], [0, 255, 0, 255]].into_iter().enumerate() {
        let s = frame(&mut t, color);
        proof.observe(&s, NOW + 1_000 * (i as i64 + 1));
    }
    // Arrêt à la limite par la minuterie, même sans nouvelle image.
    assert!(!proof.tick(NOW + 29_000));
    assert!(proof.tick(NOW + 30_000));
    let clip = proof.clip().unwrap();
    assert_eq!((clip.end(), clip.duration_ms(), clip.frames().len()), (Some(ClipEnd::Limit), 30_000, 3));
    assert!(!proof.send().clip, "le flux se regarde seulement");
    proof.set_send(SendChoice { clip: true, ..proof.send() });

    let refused = proof.prepare(&destination(1), MediaSupport::default()).unwrap_err();
    assert_eq!(refused, ProofRefusal::ClipRefused);
    assert!(refused.message().contains("Add the checked image"));
    proof.set_send(SendChoice { sheet: true, image: true, clip: false });
    assert!(proof.use_clip_frame(2));
    let files = proof.prepare(&destination(1), MediaSupport::default()).unwrap().run(2).unwrap();
    assert_eq!(files.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["web-proof-2.md", "web-proof-2.png"]);
    assert_eq!(apng_frames(&decode_data(&files[1].content)), None, "une image fixe");

    proof.set_send(SendChoice { sheet: true, image: false, clip: true });
    proof.add_mask(PixelRect { x: 0, y: 0, width: 10, height: 10 });
    let support = MediaSupport { clip: true };
    assert_eq!(proof.prepare(&destination(1), support).unwrap_err(), ProofRefusal::Image(ImageRefusal::UnverifiedClip));

    // Même durée, cette fois avec trois captures vérifiées du même document.
    t.allow_fields(true);
    let mut verified = WebProof::record(&t.snapshot(), ORIGIN, destination(1), NOW).unwrap();
    for (elapsed, color) in [(0, WHITE), (1_000, [255, 0, 0, 255]), (2_000, [0, 255, 0, 255])] {
        let id = if elapsed == 0 { verified.request_still() } else { verified.request_clip_capture(NOW + elapsed).unwrap() };
        let page = SurveyPage { document: 1.0, width: 400.0, height: 300.0, ..SurveyPage::default() };
        let survey = RawFieldSurvey { page: Some(page), ..RawFieldSurvey::default() };
        let png = encode_png(&RgbaImage::filled(400, 300, color));
        t.input(PreviewInput::Capture { id }).unwrap();
        t.event(EngineEvent::Captured { id, outcome: Ok(CapturedStill { png, survey }) });
        assert!(verified.observe(&t.snapshot(), NOW + elapsed));
    }
    assert!(verified.tick(NOW + 30_000));
    assert!(verified.clip_verified());
    assert!(!verified.send().clip);
    verified.set_send(SendChoice { sheet: true, image: false, clip: true });
    verified.add_mask(PixelRect { x: 0, y: 0, width: 10, height: 10 });
    let mut job = verified.prepare_for_draft(&destination(1), support).unwrap();
    let files = job.run(2).unwrap();
    job.clip = proof.clip().cloned();
    assert_eq!(job.run(2).unwrap_err(), ProofRefusal::Image(ImageRefusal::UnverifiedClip), "la dernière barrière refuse aussi le flux brut");
    assert_eq!(files[1].name, "web-proof-2-clip-30s.png");
    let clip = decode_data(&files[1].content);
    assert_eq!(apng_frames(&clip), Some(3));
    for (i, color) in [WHITE, [255, 0, 0, 255], [0, 255, 0, 255]].into_iter().enumerate() {
        let frame = inser_core::backend::preview::proof::apng_frame(&clip, i).unwrap();
        assert_eq!(frame.pixel(2, 2), Some(MASK_COLOR), "masque dans chaque image");
        assert_eq!(frame.pixel(20, 20), Some(color));
    }
    // La fiche ne cite pas le clip : le retirer n'en laisse aucune trace.
    assert!(!text_of(&files[0]).contains("clip"));
}

/// Destination, versions, retrait et limites : la preuve ne part que dans le brouillon confirmé,
/// chaque pièce se retire seule, la version suit le brouillon (après relance aussi).
#[test]
fn us24_pieces_versionnees_destination_et_retrait() {
    let t = tab();
    let mut proof = WebProof::capture(&t.snapshot(), ORIGIN, destination(1), NOW).unwrap();
    assert_eq!(proof.prepare(&destination(2), MediaSupport::default()).unwrap_err(), ProofRefusal::DestinationChanged);
    proof.session_changed(&destination(2));
    assert!(proof.needs_confirmation());
    proof.confirm_destination(destination(2));
    proof.set_send(SendChoice { sheet: false, image: false, clip: false });
    assert_eq!(proof.prepare(&destination(2), MediaSupport::default()).unwrap_err(), ProofRefusal::NothingChosen);
    proof.set_send(SendChoice { sheet: true, image: true, clip: false });
    let job = proof.prepare(&destination(2), MediaSupport::default()).unwrap();

    let existing = ["notes.txt", "web-proof-1.md", "web-proof-4-clip-12s.png", "web-proof-x.png"];
    let version = next_proof_version(existing);
    assert_eq!(version, 5);
    let mut draft = job.run(version).unwrap();
    assert_eq!(proof_piece(&draft[0].name), Some(ProofPiece { version: 5, kind: PieceKind::Sheet }));
    assert_eq!(proof_piece(&draft[1].name), Some(ProofPiece { version: 5, kind: PieceKind::Image }));
    assert_eq!(proof_piece("web-proof-5-clip-30s.png").map(|p| p.kind), Some(PieceKind::Clip));
    assert_eq!(proof_piece("web-proof-0.md"), None);
    assert_eq!(proof_piece("web-proof-5.txt"), None);
    // Retrait de l'image : la fiche seule reste, sans référence à l'image.
    draft.remove(1);
    assert_eq!(draft.len(), 1);
    assert!(!text_of(&draft[0]).contains(".png"));

    // Limites du message relues à l'ajout.
    assert!(check_limits(&[], &draft).is_ok());
    let full = vec![1u64; super::super::ATTACHMENT_LIMITS.files];
    assert!(matches!(check_limits(&full, &draft), Err(ProofRefusal::Limit(_))));
    with_language(Language::French, || {
        assert_eq!(ProofRefusal::NothingChosen.message(), "Choisis au moins une pièce à ajouter.");
        assert_eq!(ProofRefusal::DestinationChanged.message(), "Le fil ou son brouillon a changé. Confirme où ajouter cette preuve.");
    });
}

#[test]
fn us24_capacite_annoncee_mais_non_confirmee_dans_cet_onglet() {
    let mut snapshot = tab().snapshot();
    let mut proof = WebProof::capture(&snapshot, ORIGIN, destination(1), 42).unwrap();
    snapshot.element_selection = false;
    snapshot.diagnostics_available = false;
    assert!(WebProof::pick(&snapshot, ORIGIN, destination(1), offer()).is_err());
    assert!(proof.repick(&snapshot, offer()).is_err());
    assert_eq!(proof.stage(), &ProofStage::Review);
}
