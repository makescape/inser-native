//! US79 : champs de saisie masqués d'office image par image, et ajout bloqué tant que leur
//! couverture est incertaine. Onglet logique du cœur (`TabState`) et images synthétiques : aucun
//! moteur, navigateur ni réseau.

use super::*;
use crate::compose::attachments::web_proof::{data_url_bytes, MediaSupport};
use crate::thread::images::capture::Destination;
use inser_core::backend::preview::proof::{decode_png, encode_png, RgbaImage, MASK_COLOR};
use inser_core::backend::preview::{CaptureRefusal, CapturedStill, EngineEvent, FieldBlock, PreviewInput, PreviewOrigin, RawField, RawFieldSurvey, RawFrame, TabState};
use inser_core::session_panel::servers::{LinkMode, VerifiedLink};

const NOW: i64 = 1_800_000_000_000;
const ORIGIN: &str = "http://127.0.0.1:3000";
const WHITE: [u8; 4] = [255, 255, 255, 255];

fn destination() -> Destination {
    Destination { host: "local".into(), profile: "kernel".into(), task: "desk-a".into(), draft_version: 1 }
}

#[test]
fn dev_ins_168_une_consigne_n_est_jamais_ecartee_en_decochant_la_fiche() {
    let s = frame(&mut tab(true), 1, fields(vec![]));
    let mut proof = WebProof::capture(&s, ORIGIN, destination(), NOW).unwrap();
    let first = proof.instruction_revision();
    proof.set_instruction("Déplacer cette zone");
    assert_ne!(proof.instruction_revision(), first);
    let support = MediaSupport::default();
    proof.set_send(SendChoice { sheet: false, ..proof.send() });
    assert_eq!(proof.prepare_for_draft(&destination(), support).unwrap_err(), ProofRefusal::InstructionWithoutSheet);
    assert_eq!(proof.instruction(), "Déplacer cette zone");
    proof.set_send(SendChoice { sheet: true, image: false, clip: false });
    assert!(proof.prepare_for_draft(&destination(), support).unwrap().sheet.is_some());
    proof.set_instruction(&"à".repeat(crate::compose::excerpts::EXCERPT_MAX_BYTES / 2 + 1));
    assert!(matches!(proof.prepare_for_draft(&destination(), support), Err(ProofRefusal::Limit(_))));
    proof.set_instruction("");
    assert!(proof.instruction_refusal().is_none());
    let other = WebProof::capture(&s, ORIGIN, destination(), NOW).unwrap();
    assert_ne!(proof.instruction_revision(), other.instruction_revision());
    assert!(other.instruction().is_empty());
}

/// Un onglet en direct, 400 × 300 CSS à 100 %, dont le moteur annonce (ou non) le relevé.
fn tab(fields: bool) -> TabState {
    let link = VerifiedLink { url: format!("{ORIGIN}/form"), mode: LinkMode::Verified, task_id: "desk-a".into(), process: None, checked_at_ms: NOW };
    let (origin, start) = PreviewOrigin::from_link(&link, "desk-a", NOW).unwrap();
    let mut t = TabState::new("desk-a".into(), TabId(7), origin, LinkMode::Verified, start.clone(), Viewport::clamped(400, 300, 100));
    t.allow_fields(fields);
    t.event(EngineEvent::Ready);
    t.event(EngineEvent::NavigationRequest { request: "r0".into(), url: start.clone(), main_frame: true, redirect: false });
    t.event(EngineEvent::Committed { url: start });
    t.event(EngineEvent::Loaded);
    t
}

fn token_field(y: f32) -> RawField {
    RawField { id: 1, x: 20.0, y, width: 100.0, height: 20.0 }
}

/// Le relevé (s'il y en a un) puis l'image `ack`.
fn frame(t: &mut TabState, ack: u32, survey: Option<RawFieldSurvey>) -> TabSnapshot {
    if let Some(survey) = survey {
        t.event(EngineEvent::Fields { ack, survey });
    }
    t.event(EngineEvent::Frame { png: encode_png(&RgbaImage::filled(400, 300, WHITE)), ack });
    t.snapshot()
}

fn fields(list: Vec<RawField>) -> Option<RawFieldSurvey> {
    Some(RawFieldSurvey { fields: list, ..RawFieldSurvey::default() })
}

fn image_of(files: &[crate::compose::drafts::DraftFile], name: &str) -> Vec<u8> {
    data_url_bytes(&files.iter().find(|f| f.name == name).unwrap().content).unwrap()
}

/// AC-79.3 : le champ relevé est masqué d'office dans l'image jointe, visible à la relecture
/// (masques de l'image fixe) et compté dans la fiche.
#[test]
fn us79_champ_releve_masque_d_office_dans_l_image_jointe() {
    let mut t = tab(true);
    let s = frame(&mut t, 1, fields(vec![token_field(40.0)]));
    let mut proof = WebProof::capture(&s, ORIGIN, destination(), NOW).unwrap();
    checked(&mut proof);
    assert_eq!(proof.fields(), FieldStatus { masked: 1, image_gap: None, clip_gap: None, manual: false });
    assert_eq!(proof.field_block(MediaSupport::default()), None);
    assert_eq!(proof.masks(), vec![], "aucun masque à la main");
    assert_eq!(proof.all_masks(), vec![PixelRect { x: 18, y: 38, width: 104, height: 24 }]);
    let job = proof.prepare_for_draft(&destination(), MediaSupport::default()).unwrap();
    let files = job.run(1).unwrap();
    let png = decode_png(&image_of(&files, "web-proof-1.png")).unwrap();
    assert_eq!(png.pixel(60, 50), Some(MASK_COLOR), "valeur du champ masquée dans les pixels");
    assert_eq!(png.pixel(200, 200), Some(WHITE));
    let sheet = String::from_utf8(image_of(&files, "web-proof-1.md")).unwrap();
    assert!(sheet.contains("- Masked areas: 1"), "{sheet}");
}

/// FR-079 : couverture incertaine (sans annonce, sans relevé, cadre non situé) : l'ajout de
/// l'image est bloqué ; le retrait de l'image le débloque, la fiche seule part toujours.
/// U79-A02 (revue RU79-R01, constat 5) : ces incertitudes ne sont pas localisables, un masque à
/// la main ne les lève plus (A01 le permettait).
#[test]
fn us79_couverture_incertaine_bloque_jusqu_au_retrait() {
    let opaque = Some(RawFieldSurvey { opaque_frames: 1, ..RawFieldSurvey::default() });
    let none = MediaSupport::default();
    for (fields_announced, survey, gap) in [(false, None, CoverageGap::Unsupported), (true, None, CoverageGap::Missing), (true, opaque, CoverageGap::OpaqueFrame)] {
        let mut t = tab(fields_announced);
        let s = frame(&mut t, 1, survey);
        let mut proof = WebProof::capture(&s, ORIGIN, destination(), NOW).unwrap();
        assert_eq!(proof.fields().image_gap, Some(gap));
        assert_eq!(proof.field_block(none), Some(FieldBlock { gap, maskable: false }));
        assert_eq!(proof.prepare_for_draft(&destination(), none).unwrap_err(), ProofRefusal::Image(ImageRefusal::FieldsUncovered));
        // Un masque à la main ne débloque pas une incertitude non localisable.
        assert!(proof.add_mask(PixelRect { x: 10, y: 30, width: 150, height: 40 }));
        assert_eq!(proof.field_block(none), Some(FieldBlock { gap, maskable: false }));
        // Retrait de l'image : la fiche seule part.
        proof.set_send(SendChoice { sheet: true, image: false, clip: false });
        let files = proof.prepare_for_draft(&destination(), none).unwrap().run(1).unwrap();
        assert_eq!(files.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["web-proof-1.md"]);
    }
}

/// SC-079 : une prise dont le champ défile est masquée image par image ; une image sans relevé
/// bloque l'enregistrement, pas l'image fixe dont le relevé est complet.
#[test]
fn us79_prise_masquee_image_par_image_et_bloquee_si_une_image_n_a_pas_de_releve() {
    let mut t = tab(true);
    let s = frame(&mut t, 1, fields(vec![token_field(20.0)]));
    let mut proof = WebProof::record(&s, ORIGIN, destination(), NOW).unwrap();
    sample(&mut t, &mut proof, 0, vec![token_field(20.0)]);
    sample(&mut t, &mut proof, 1_000, vec![token_field(200.0)]);
    sample(&mut t, &mut proof, 2_000, vec![token_field(200.0)]);
    assert!(proof.stop(NOW + 2_900));
    assert_eq!(proof.fields().clip_gap, None);
    let support = MediaSupport { clip: true };
    assert!(proof.clip_verified());
    assert!(!proof.send().clip, "même vérifiée, une prise n'est jamais jointe par défaut");
    let files = proof.prepare_for_draft(&destination(), support).unwrap().run(1).unwrap();
    assert_eq!(files.len(), 2);
    proof.set_send(SendChoice { clip: true, ..proof.send() });
    let job = proof.prepare_for_draft(&destination(), support).unwrap();
    let files = job.run(1).unwrap();
    assert!(files.iter().any(|f| f.name == "web-proof-1-clip-3s.png"));
    // L'image fixe (première de la prise) : le champ en haut seulement.
    let still = decode_png(&image_of(&files, "web-proof-1.png")).unwrap();
    assert_eq!((still.pixel(60, 30), still.pixel(60, 210)), (Some(MASK_COLOR), Some(WHITE)));
    // La troisième image est elle-même une capture vérifiée avec ses propres masques.
    assert!(proof.use_clip_frame(2));
    assert!(proof.shot().unwrap().verified);
    assert_eq!(proof.field_block(support), None);
    let files = proof.prepare_for_draft(&destination(), support).unwrap().run(1).unwrap();
    let still = decode_png(&image_of(&files, "web-proof-1.png")).unwrap();
    assert_eq!((still.pixel(60, 30), still.pixel(60, 210)), (Some(WHITE), Some(MASK_COLOR)));

    // Une image de la prise arrive sans relevé : l'enregistrement est bloqué, l'image fixe non.
    let mut t = tab(true);
    let s = frame(&mut t, 1, fields(vec![]));
    let mut proof = WebProof::record(&s, ORIGIN, destination(), NOW).unwrap();
    checked(&mut proof);
    proof.observe(&frame(&mut t, 2, None), NOW + 300);
    assert!(proof.stop(NOW + 600));
    assert_eq!(proof.fields().clip_gap, Some(CoverageGap::Missing));
    assert!(!proof.send().clip);
    proof.set_send(SendChoice { clip: true, ..proof.send() });
    assert_eq!(proof.prepare_for_draft(&destination(), support).unwrap_err(), ProofRefusal::Image(ImageRefusal::UnverifiedClip));
    proof.set_send(SendChoice { clip: false, ..proof.send() });
    assert!(proof.prepare_for_draft(&destination(), support).is_ok(), "retrait de l'enregistrement");
    // L'ancien chemin ne doit pas non plus préparer une animation du flux.
    proof.set_send(SendChoice { clip: true, ..proof.send() });
    assert_eq!(proof.prepare(&destination(), support).unwrap_err(), ProofRefusal::Image(ImageRefusal::UnverifiedClip));
}

/// Une page qui change pendant la relecture ne change pas les masques de l'image prise.
#[test]
fn us79_masques_lies_a_l_image_prise() {
    let mut t = tab(true);
    let s = frame(&mut t, 1, fields(vec![token_field(40.0)]));
    let mut proof = WebProof::capture(&s, ORIGIN, destination(), NOW).unwrap();
    let later = frame(&mut t, 2, fields(vec![token_field(250.0)]));
    proof.observe(&later, NOW + 10);
    assert_eq!(proof.field_masks(), vec![PixelRect { x: 18, y: 38, width: 104, height: 24 }]);
    t.input(PreviewInput::Reload).unwrap();
    proof.observe(&t.snapshot(), NOW + 20);
    assert_eq!(proof.field_masks().len(), 1);
}

// ---------- U79-A02 : constats de la revue RU79-R01 ----------

fn apng_frame(bytes: &[u8], index: usize) -> RgbaImage {
    inser_core::backend::preview::proof::apng_frame(bytes, index).unwrap()
}

/// Constat 3 : prise terminée, image fixe sûre, une autre image sans relevé, destination sans
/// APNG. L'enregistrement ne partira pas : rien ne bloque, et l'ajout réussit tel qu'annoncé.
#[test]
fn us79_alerte_seulement_pour_les_pieces_reellement_jointes() {
    let mut t = tab(true);
    let s = frame(&mut t, 1, fields(vec![]));
    let mut proof = WebProof::record(&s, ORIGIN, destination(), NOW).unwrap();
    checked(&mut proof);
    proof.observe(&frame(&mut t, 2, None), NOW + 300);
    assert!(proof.stop(NOW + 600));
    assert!(!proof.send().clip);
    proof.set_send(SendChoice { clip: true, ..proof.send() });
    assert_eq!(proof.fields().clip_gap, Some(CoverageGap::Missing));
    let unsupported = MediaSupport::default();
    assert_eq!(proof.sent(unsupported), SendChoice { sheet: true, image: true, clip: false });
    assert_eq!(proof.field_block(unsupported), None, "l'enregistrement ne sera pas joint : aucune alerte");
    let files = proof.prepare_for_draft(&destination(), unsupported);
    assert!(matches!(files, Err(ProofRefusal::ClipRefused)), "la vue retire d'abord la prise refusée : {files:?}");
    // Destination qui admet l'APNG : l'enregistrement partirait, il bloque.
    let supported = MediaSupport { clip: true };
    assert_eq!(proof.field_block(supported), Some(FieldBlock { gap: CoverageGap::Missing, maskable: false }));
    assert_eq!(proof.prepare_for_draft(&destination(), supported).unwrap_err(), ProofRefusal::Image(ImageRefusal::UnverifiedClip));
}

/// Constat 4 : les champs relevés de l'image fixe ne masquent pas les autres images de la prise ;
/// chaque image n'est masquée que par ses propres champs, plus les masques posés à la main.
#[test]
fn us79_masques_d_office_de_l_image_fixe_hors_des_autres_images_de_la_prise() {
    let mut t = tab(true);
    let s = frame(&mut t, 1, fields(vec![token_field(20.0)]));
    let mut proof = WebProof::record(&s, ORIGIN, destination(), NOW).unwrap();
    sample(&mut t, &mut proof, 0, vec![token_field(20.0)]);
    sample(&mut t, &mut proof, 1_000, vec![]);
    sample(&mut t, &mut proof, 2_000, vec![token_field(200.0)]);
    assert!(proof.stop(NOW + 2_900));
    proof.set_send(SendChoice { clip: true, ..proof.send() });
    assert!(proof.add_mask(PixelRect { x: 300, y: 250, width: 40, height: 20 }));
    let files = proof.prepare_for_draft(&destination(), MediaSupport { clip: true }).unwrap().run(1).unwrap();
    let still = decode_png(&image_of(&files, "web-proof-1.png")).unwrap();
    assert_eq!((still.pixel(60, 30), still.pixel(60, 210), still.pixel(310, 260)), (Some(MASK_COLOR), Some(WHITE), Some(MASK_COLOR)));
    let clip = image_of(&files, "web-proof-1-clip-3s.png");
    // (champ de l'image fixe, champ de la troisième image, masque à la main) pour chaque image.
    let seen: Vec<_> = (0..3).map(|i| apng_frame(&clip, i)).map(|f| (f.pixel(60, 30), f.pixel(60, 210), f.pixel(310, 260))).collect();
    let (m, w) = (Some(MASK_COLOR), Some(WHITE));
    assert_eq!(seen, vec![(m, w, m), (w, w, m), (w, m, m)]);
}

/// Constat 5 (incertitude non localisable) : sans relevé ou sans capacité annoncée, aucun masque
/// à la main ne débloque, même s'il couvre toute l'image ; seul le retrait de la pièce le fait.
#[test]
fn us79_incertitude_non_localisable_jamais_debloquee_par_un_masque() {
    for (announced, gap) in [(false, CoverageGap::Unsupported), (true, CoverageGap::Missing)] {
        let mut t = tab(announced);
        let s = frame(&mut t, 1, None);
        let mut proof = WebProof::capture(&s, ORIGIN, destination(), NOW).unwrap();
        assert!(proof.add_mask(PixelRect { x: 0, y: 0, width: 400, height: 300 }));
        assert_eq!(proof.field_block(MediaSupport::default()), Some(FieldBlock { gap, maskable: false }), "{gap:?} : un masque ne débloque pas");
        assert_eq!(proof.prepare_for_draft(&destination(), MediaSupport::default()).unwrap_err(), ProofRefusal::Image(ImageRefusal::FieldsUncovered));
        proof.set_send(SendChoice { sheet: true, image: false, clip: false });
        assert!(proof.prepare_for_draft(&destination(), MediaSupport::default()).is_ok(), "retrait de l'image");
    }
}

/// Constat 5 (cadre opaque situé) : seul un masque à la main qui couvre toute sa partie envoyée
/// le lève ; un masque à côté ne compte pas, ni un masque hors de la projection. Sur une prise,
/// les masques à la main valent pour chaque image.
#[test]
fn us79_cadre_opaque_situe_leve_par_un_masque_qui_le_couvre_dans_la_zone_envoyee() {
    let opaque = RawFieldSurvey { opaque_frames: 1, opaque: vec![RawFrame { x: 200.0, y: 100.0, width: 150.0, height: 80.0 }], ..RawFieldSurvey::default() };
    let none = MediaSupport::default();
    let mut t = tab(true);
    let s = frame(&mut t, 1, Some(opaque.clone()));
    let mut proof = WebProof::capture(&s, ORIGIN, destination(), NOW).unwrap();
    checked(&mut proof);
    let frame_px = PixelRect { x: 200, y: 100, width: 150, height: 80 };
    let to_mask = Some(FieldBlock { gap: CoverageGap::OpaqueFrame, maskable: true });
    assert_eq!((proof.field_block(none), proof.open_frames(none)), (to_mask, vec![frame_px]));
    assert_eq!(proof.prepare_for_draft(&destination(), none).unwrap_err(), ProofRefusal::Image(ImageRefusal::FrameUnmasked));
    // Un masque ailleurs : toujours retenu.
    assert!(proof.add_mask(PixelRect { x: 10, y: 10, width: 50, height: 50 }));
    assert_eq!(proof.field_block(none), to_mask);
    // Le cadre entier : levé, et l'image jointe est masquée là.
    assert!(proof.add_mask(PixelRect { x: 195, y: 95, width: 160, height: 90 }));
    assert_eq!((proof.field_block(none), proof.open_frames(none)), (None, vec![]));
    let files = proof.prepare_for_draft(&destination(), none).unwrap().run(1).unwrap();
    assert_eq!(decode_png(&image_of(&files, "web-proof-1.png")).unwrap().pixel(275, 140), Some(MASK_COLOR));

    // Projection autour d'une zone qui n'atteint que la moitié gauche du cadre (x < 250) : un
    // masque de la moitié droite, hors de la zone envoyée, ne compte pas ; la gauche suffit.
    let mut proof = WebProof::capture(&s, ORIGIN, destination(), NOW).unwrap();
    checked(&mut proof);
    proof.set_project(true);
    assert!(proof.add_zone(PixelRect { x: 20, y: 120, width: 206, height: 40 }));
    assert_eq!(proof.crop(), Some(PixelRect { x: 0, y: 96, width: 250, height: 88 }));
    assert!(proof.add_mask(PixelRect { x: 250, y: 100, width: 100, height: 80 }));
    assert_eq!(proof.field_block(none), to_mask, "masque hors de la projection");
    assert!(proof.add_mask(PixelRect { x: 200, y: 100, width: 50, height: 80 }));
    assert_eq!(proof.field_block(none), None);
    // Sans projection, la moitié droite redevient envoyée : couverte aussi par le premier masque.
    proof.set_project(false);
    assert_eq!(proof.field_block(none), None);
    assert!(proof.undo());
    assert_eq!(proof.field_block(none), to_mask, "moitié gauche de nouveau découverte");

    // Prise : le cadre apparaît à la deuxième image ; le masque à la main couvre chaque image.
    let mut t = tab(true);
    let s = frame(&mut t, 1, fields(vec![]));
    let mut proof = WebProof::record(&s, ORIGIN, destination(), NOW).unwrap();
    sample(&mut t, &mut proof, 0, vec![]);
    let id = proof.request_clip_capture(NOW + 1_000).unwrap();
    captured(&mut t, &mut proof, id, 1_000, CapturedStill {
        png: png_of(WHITE), survey: RawFieldSurvey { page: placed(0.0).page, ..opaque },
    });
    assert!(proof.stop(NOW + 1_600));
    proof.set_send(SendChoice { clip: true, ..proof.send() });
    let clip = MediaSupport { clip: true };
    assert_eq!(proof.field_block(none), None, "image fixe sûre, prise non admise");
    assert_eq!(proof.field_block(clip), to_mask);
    assert_eq!(proof.open_frames(clip), vec![frame_px]);
    assert_eq!(proof.prepare_for_draft(&destination(), clip).unwrap_err(), ProofRefusal::Image(ImageRefusal::FrameUnmasked));
    assert!(proof.add_mask(frame_px));
    let files = proof.prepare_for_draft(&destination(), clip).unwrap().run(1).unwrap();
    let take = image_of(&files, "web-proof-1-clip-2s.png");
    assert_eq!(apng_frame(&take, 1).pixel(275, 140), Some(MASK_COLOR));
}

// ---------- U79-B01 : image fixe d'une capture vérifiée ----------

fn png_of(color: [u8; 4]) -> Vec<u8> {
    encode_png(&RgbaImage::filled(400, 300, color))
}

/// Demande la capture vérifiée de la preuve à l'onglet et rend la réponse du moteur.
fn verified(t: &mut TabState, proof: &mut WebProof, outcome: Result<CapturedStill, CaptureRefusal>) -> bool {
    let id = proof.request_still();
    assert_eq!(t.input(PreviewInput::Capture { id }), Ok(vec![inser_core::backend::preview::EngineCommand::Capture { id }]));
    t.event(EngineEvent::Captured { id, outcome });
    proof.observe(&t.snapshot(), NOW)
}

fn captured(t: &mut TabState, proof: &mut WebProof, id: u64, elapsed: i64, image: CapturedStill) {
    assert_eq!(t.input(PreviewInput::Capture { id }), Ok(vec![inser_core::backend::preview::EngineCommand::Capture { id }]));
    t.event(EngineEvent::Captured { id, outcome: Ok(image) });
    assert!(proof.observe(&t.snapshot(), NOW + elapsed));
}

fn sample(t: &mut TabState, proof: &mut WebProof, elapsed: i64, fields: Vec<RawField>) {
    let id = if elapsed == 0 { proof.request_still() } else { proof.request_clip_capture(NOW + elapsed).unwrap() };
    captured(t, proof, id, elapsed, CapturedStill { png: png_of(WHITE), survey: RawFieldSurvey { fields, ..placed(0.0) } });
}

#[test]
fn us79_prise_verifiee_a_200_pour_cent_cadence_bornee_et_reponse_tardive() {
    let mut t = tab(true);
    let s = sized(&mut t, 1, placed(0.0), (400, 300));
    let mut proof = WebProof::record(&s, ORIGIN, destination(), NOW).unwrap();
    let retina = |y| CapturedStill {
        png: encode_png(&RgbaImage::filled(800, 600, WHITE)),
        survey: RawFieldSurvey { fields: vec![token_field(y)], ..placed(0.0) },
    };
    let initial = proof.request_still();
    assert_eq!(proof.request_clip_capture(NOW + 1_000), None, "la capture fixe a priorité");
    captured(&mut t, &mut proof, initial, 1_050, retina(20.0));
    let missed = proof.request_clip_capture(NOW + 1_100).unwrap();
    proof.still_failed(missed);
    assert_eq!(proof.request_clip_capture(NOW + 2_099), None, "pas de rattrapage en rafale");
    let id = proof.request_clip_capture(NOW + 2_100).unwrap();
    assert_eq!(proof.request_clip_capture(NOW + 3_100), None, "une seule capture en vol");
    captured(&mut t, &mut proof, id, 3_200, retina(70.0));
    // Aucun pixel du flux à la résolution CSS ne complète la séquence contrôlée.
    proof.observe(&sized(&mut t, 2, placed(0.0), (400, 300)), NOW + 3_500);
    assert_eq!(proof.request_clip_capture(NOW + 30_000), None, "aucune nouvelle demande à la limite");
    let late = proof.request_clip_capture(NOW + 29_950).unwrap();
    assert!(proof.tick(NOW + 30_000), "la minuterie n'attend pas la capture en vol");
    t.input(PreviewInput::Capture { id: late }).unwrap();
    t.event(EngineEvent::Captured { id: late, outcome: Ok(retina(95.0)) });
    proof.observe(&t.snapshot(), NOW + 30_001);
    assert!(proof.clip_verified());
    assert_eq!(proof.clip().unwrap().frames().len(), 2);
    assert_eq!(proof.clip().unwrap().delays(), [3_200, 26_800]);
    assert!(!proof.send().clip);
    proof.set_send(SendChoice { sheet: false, image: false, clip: true });
    assert!(proof.add_mask(PixelRect { x: 275, y: 80, width: 30, height: 20 }));
    assert!(proof.add_zone(PixelRect { x: 44, y: 40, width: 280, height: 140 }));
    assert_eq!(proof.crop(), Some(PixelRect { x: 20, y: 16, width: 328, height: 188 }));
    let support = MediaSupport { clip: true };
    let files = proof.prepare_for_draft(&destination(), support).unwrap().run(3).unwrap();
    assert_eq!(files.len(), 1);
    let bytes = image_of(&files, "web-proof-3-clip-30s.png");
    for (i, y) in [(0, 60), (1, 160)] {
        let frame = apng_frame(&bytes, i);
        assert_eq!((frame.width, frame.height), (328, 188));
        assert_eq!(frame.pixel(80, y - 16), Some(MASK_COLOR));
        assert_eq!(frame.pixel(260, 74), Some(MASK_COLOR));
        assert_eq!(frame.pixel(80, 104), Some(WHITE));
    }
    // Les marques de l'image refaite à 100 % ne valent plus sur l'APNG à 200 %.
    assert!(verified(&mut t, &mut proof, Ok(CapturedStill { png: png_of(WHITE), survey: placed(0.0) })));
    assert!(!proof.clip_verified());
    assert_eq!(proof.prepare_for_draft(&destination(), support).unwrap_err(), ProofRefusal::Image(ImageRefusal::UnverifiedClip));
    assert!(proof.use_clip_frame(0));
    assert!(proof.clip_verified(), "retour au repère de la prise");
}

#[test]
fn us79_prise_verifiee_refuse_autre_document_ou_resolution() {
    for resized in [false, true] {
        let mut t = tab(true);
        let s = frame(&mut t, 1, fields(vec![]));
        let mut proof = WebProof::record(&s, ORIGIN, destination(), NOW).unwrap();
        sample(&mut t, &mut proof, 0, vec![]);
        sample(&mut t, &mut proof, 1_000, vec![]);
        let id = proof.request_clip_capture(NOW + 2_000).unwrap();
        let mut survey = placed(0.0);
        let png = if resized {
            encode_png(&RgbaImage::filled(800, 600, WHITE))
        } else {
            survey.page.as_mut().unwrap().document += 1.0;
            png_of(WHITE)
        };
        captured(&mut t, &mut proof, id, 2_000, CapturedStill { png, survey });
        let reason = if resized { ClipEnd::Resized } else { ClipEnd::Navigated };
        assert_eq!(*proof.stage(), ProofStage::Review);
        assert_eq!(proof.clip().unwrap().end(), Some(reason));
        assert!(!proof.clip_verified());
        assert!(!proof.send().clip);
        proof.set_send(SendChoice { clip: true, ..proof.send() });
        let result = proof.prepare_for_draft(&destination(), MediaSupport { clip: true });
        assert_eq!(result.unwrap_err(), ProofRefusal::ClipIncomplete(reason));
    }
}

/// L'image fixe reste retenue tant que la capture vérifiée n'est pas revenue ; puis l'image neuve
/// la remplace, masquée par son propre relevé, et l'ajout passe.
#[test]
fn u79b_image_fixe_retenue_puis_remplacee_par_la_capture_verifiee() {
    let none = MediaSupport::default();
    let mut t = tab(true);
    let s = frame(&mut t, 1, fields(vec![token_field(40.0)]));
    let mut proof = WebProof::capture(&s, ORIGIN, destination(), NOW).unwrap();
    let id = proof.request_still();
    assert!(proof.capturing());
    assert_eq!(proof.field_block(none), Some(FieldBlock { gap: CoverageGap::Capturing, maskable: false }));
    assert_eq!(proof.prepare_for_draft(&destination(), none).unwrap_err(), ProofRefusal::Image(ImageRefusal::FieldsUncovered));
    assert_eq!(proof.all_masks().len(), 1, "les masques de l'image montrée restent dessinés");
    // Une réponse pour une autre demande ne change rien.
    t.input(PreviewInput::Capture { id: id + 1000 }).unwrap();
    t.event(EngineEvent::Captured { id: id + 1000, outcome: Ok(CapturedStill { png: png_of([1, 2, 3, 255]), survey: RawFieldSurvey::default() }) });
    assert!(!proof.observe(&t.snapshot(), NOW));
    assert!(proof.capturing());
    // La réponse attendue : image neuve, champ à une autre place.
    let fresh = png_of([200, 200, 200, 255]);
    t.input(PreviewInput::Capture { id }).unwrap();
    t.event(EngineEvent::Captured { id, outcome: Ok(CapturedStill { png: fresh.clone(), survey: RawFieldSurvey { fields: vec![token_field(120.0)], ..RawFieldSurvey::default() } }) });
    assert!(proof.observe(&t.snapshot(), NOW));
    assert!(!proof.capturing());
    assert_eq!(*proof.shot().unwrap().frame.png, *fresh);
    assert_eq!(proof.field_block(none), None);
    assert_eq!(proof.all_masks(), vec![PixelRect { x: 18, y: 118, width: 104, height: 24 }]);
    let png = decode_png(&image_of(&proof.prepare_for_draft(&destination(), none).unwrap().run(1).unwrap(), "web-proof-1.png")).unwrap();
    assert_eq!(png.pixel(60, 130), Some(MASK_COLOR), "champ de l'image neuve masqué");
    assert_eq!(png.pixel(60, 50), Some([200, 200, 200, 255]), "ancienne place du champ, non masquée");
}

/// Refus motivé : l'image reste retenue pour sa raison, sans remède par un masque ; une nouvelle
/// demande qui aboutit la libère (reprise). Une demande qui ne part pas retient aussi l'image.
#[test]
fn u79b_capture_refusee_retenue_puis_reprise() {
    let none = MediaSupport::default();
    let mut t = tab(true);
    let s = frame(&mut t, 1, fields(vec![]));
    let mut proof = WebProof::capture(&s, ORIGIN, destination(), NOW).unwrap();
    assert!(verified(&mut t, &mut proof, Err(CaptureRefusal::Moving)));
    let moving = Some(FieldBlock { gap: CoverageGap::Moving, maskable: false });
    assert_eq!(proof.field_block(none), moving);
    assert_eq!(proof.fields().image_gap, Some(CoverageGap::Moving));
    assert!(proof.add_mask(PixelRect { x: 0, y: 0, width: 400, height: 300 }));
    assert_eq!(proof.field_block(none), moving, "aucun masque n'y supplée");
    assert_eq!(proof.prepare_for_draft(&destination(), none).unwrap_err(), ProofRefusal::Image(ImageRefusal::FieldsUncovered));
    proof.undo();
    assert!(verified(&mut t, &mut proof, Ok(CapturedStill { png: png_of(WHITE), survey: RawFieldSurvey::default() })));
    assert_eq!(proof.field_block(none), None);
    assert!(proof.prepare_for_draft(&destination(), none).is_ok());

    let id = proof.request_still();
    proof.still_failed(id);
    assert!(!proof.capturing());
    assert_eq!(proof.field_block(none), moving, "demande non partie : retenue");
    // Une nouvelle demande qui aboutit la libère.
    assert!(verified(&mut t, &mut proof, Ok(CapturedStill { png: png_of(WHITE), survey: RawFieldSurvey::default() })));
    assert_eq!(proof.field_block(none), None);
}

/// Page sans champ ni cadre : l'image jointe a exactement les pixels de la capture vérifiée.
#[test]
fn u79b_page_sans_champ_ni_cadre_meme_image() {
    let mut t = tab(true);
    let s = frame(&mut t, 1, fields(vec![]));
    let mut proof = WebProof::capture(&s, ORIGIN, destination(), NOW).unwrap();
    let mut image = RgbaImage::filled(400, 300, WHITE);
    image.fill(PixelRect { x: 30, y: 40, width: 50, height: 20 }, [12, 140, 90, 255]);
    let source = encode_png(&image);
    assert!(verified(&mut t, &mut proof, Ok(CapturedStill { png: source.clone(), survey: RawFieldSurvey::default() })));
    assert_eq!(proof.fields(), FieldStatus { masked: 0, image_gap: None, clip_gap: None, manual: false });
    let files = proof.prepare_for_draft(&destination(), MediaSupport::default()).unwrap().run(1).unwrap();
    assert_eq!(decode_png(&image_of(&files, "web-proof-1.png")).unwrap(), decode_png(&source).unwrap(), "mêmes pixels");
}

/// Sélection : la capture vérifiée revenue avant la réponse de la sélection est gardée, puis
/// remplace l'image prise à cette réponse. Choisir une image de la prise l'emporte sur une capture
/// encore attendue.
#[test]
fn u79b_capture_revenue_avant_la_selection() {
    use inser_core::backend::preview::RawElement;
    let none = MediaSupport::default();
    let mut t = tab(true);
    t.allow_proof(true, false);
    let s = frame(&mut t, 1, fields(vec![]));
    let offer = ProofOffer { capture: true, element: true, diagnostics: false };
    let mut proof = WebProof::pick(&s, ORIGIN, destination(), offer).unwrap();
    let fresh = png_of([210, 210, 210, 255]);
    let id = proof.request_still();
    t.input(PreviewInput::Pick { x: 50.0, y: 50.0 }).unwrap();
    t.input(PreviewInput::Capture { id }).unwrap();
    t.event(EngineEvent::Captured { id, outcome: Ok(CapturedStill { png: fresh.clone(), survey: RawFieldSurvey::default() }) });
    assert!(proof.observe(&t.snapshot(), NOW));
    assert!(proof.shot().is_none() && matches!(proof.stage(), ProofStage::Picking { .. }), "gardée jusqu'à l'image");
    let element = RawElement { tag: "BUTTON".into(), role: Some("button".into()), name: Some("Save".into()), x: 40.0, y: 40.0, width: 30.0, height: 20.0 };
    t.event(EngineEvent::Picked { id: 1, element: Some(element) });
    assert!(proof.observe(&t.snapshot(), NOW));
    assert_eq!(*proof.stage(), ProofStage::Review);
    assert_eq!(*proof.shot().unwrap().frame.png, *fresh, "l'image de la capture vérifiée");
    assert_eq!(proof.field_block(none), None);

    // Prise : une image choisie remplace l'image fixe ; la capture attendue n'y touche plus. Sans
    // cette capture, rien ne prouve que la page n'a pas de champ : l'image ne part pas.
    let mut t = tab(true);
    let s = frame(&mut t, 1, fields(vec![]));
    let mut proof = WebProof::record(&s, ORIGIN, destination(), NOW).unwrap();
    let id = proof.request_still();
    frame(&mut t, 2, fields(vec![]));
    proof.observe(&t.snapshot(), NOW + 200);
    proof.stop(NOW + 300);
    assert!(proof.use_clip_frame(0));
    assert!(!proof.capturing());
    t.input(PreviewInput::Capture { id }).unwrap();
    t.event(EngineEvent::Captured { id, outcome: Err(CaptureRefusal::Moving) });
    proof.observe(&t.snapshot(), NOW + 400);
    assert_eq!(proof.field_block(none), Some(FieldBlock { gap: CoverageGap::Recorded, maskable: false }), "jamais vérifiée");
}

// ---------- U79-B02 : capture refaite après navigation, attente purgée ----------

/// Une navigation de l'onglet vers `path`, jusqu'à sa première image.
fn navigate(t: &mut TabState, path: &str, ack: u32) -> TabSnapshot {
    let url = format!("{ORIGIN}{path}");
    t.event(EngineEvent::NavigationRequest { request: format!("r{ack}"), url: url.clone(), main_frame: true, redirect: false });
    t.event(EngineEvent::Committed { url });
    t.event(EngineEvent::Loaded);
    frame(t, ack, fields(vec![]))
}

/// Revue RU79B-R01, blocage 1 : la capture est refusée, la page navigue, « Refaire la capture »
/// reprend une image de la navigation courante. Ses métadonnées suivent (navigation, adresse,
/// vue) ; marques, cible et cadres de l'ancienne page disparaissent ; l'ajout passe. Une réponse
/// d'une navigation déjà quittée n'est jamais posée sur l'image.
#[test]
fn u79b2_refaire_la_capture_apres_navigation() {
    use inser_core::backend::preview::RawElement;
    let none = MediaSupport::default();
    let mut t = tab(true);
    t.allow_proof(true, false);
    let s = frame(&mut t, 1, fields(vec![]));
    let offer = ProofOffer { capture: true, element: true, diagnostics: false };
    let mut proof = WebProof::pick(&s, ORIGIN, destination(), offer).unwrap();
    t.input(PreviewInput::Pick { x: 50.0, y: 50.0 }).unwrap();
    let element = RawElement { tag: "BUTTON".into(), role: Some("button".into()), name: Some("Save".into()), x: 40.0, y: 40.0, width: 30.0, height: 20.0 };
    t.event(EngineEvent::Picked { id: 1, element: Some(element) });
    assert!(proof.observe(&t.snapshot(), NOW));
    assert!(matches!(proof.target(), ProofTarget::Element(_)));
    assert!(verified(&mut t, &mut proof, Err(CaptureRefusal::Moving)));
    assert!(proof.add_mask(PixelRect { x: 10, y: 10, width: 50, height: 50 }));
    assert!(proof.add_zone(PixelRect { x: 100, y: 100, width: 40, height: 40 }));
    let old = proof.shot().unwrap().generation;

    let s = navigate(&mut t, "/autre", 2);
    assert!(proof.observe(&s, NOW + 10));
    assert_eq!(proof.drift(), Some(DriftCause::Navigated));
    let fresh = png_of([180, 190, 200, 255]);
    let survey = RawFieldSurvey { fields: vec![token_field(120.0)], ..RawFieldSurvey::default() };
    assert!(verified(&mut t, &mut proof, Ok(CapturedStill { png: fresh.clone(), survey })));
    let shot = proof.shot().unwrap().clone();
    assert_ne!(shot.generation, old);
    assert_eq!(shot.generation, t.snapshot().generation, "navigation courante");
    assert_eq!(shot.url, format!("{ORIGIN}/autre"));
    assert_eq!(shot.viewport, t.snapshot().viewport);
    assert_eq!(*shot.frame.png, *fresh);
    assert!(proof.masks().is_empty() && proof.zones().is_empty(), "aucune marque de l'ancienne page");
    assert_eq!(*proof.target(), ProofTarget::None, "cible de l'ancienne page retirée");
    assert_eq!(proof.drift(), None);
    assert_eq!(proof.field_block(none), None);
    assert_eq!(proof.all_masks(), vec![PixelRect { x: 18, y: 118, width: 104, height: 24 }], "champs de la nouvelle page seulement");
    let sheet = proof.sheet().unwrap();
    assert_eq!(sheet.url, format!("{ORIGIN}/autre"));
    assert_eq!(sheet.target_note.as_deref(), Some("capture only, the target was dropped after the page changed"));
    let png = decode_png(&image_of(&proof.prepare_for_draft(&destination(), none).unwrap().run(1).unwrap(), "web-proof-1.png")).unwrap();
    assert_eq!(png.pixel(30, 30), Some([180, 190, 200, 255]), "l'ancien masque à la main n'est pas posé");
    assert_eq!(png.pixel(60, 130), Some(MASK_COLOR));

    // Réponse d'une navigation déjà quittée : l'image reste retenue, rien n'est posé.
    let id = proof.request_still();
    t.input(PreviewInput::Capture { id }).unwrap();
    t.event(EngineEvent::Captured { id, outcome: Ok(CapturedStill { png: png_of([1, 1, 1, 255]), survey: RawFieldSurvey::default() }) });
    navigate(&mut t, "/troisieme", 3);
    assert!(proof.observe(&t.snapshot(), NOW + 20));
    assert_eq!(*proof.shot().unwrap().frame.png, *fresh, "image inchangée");
    assert_eq!(proof.field_block(none), Some(FieldBlock { gap: CoverageGap::Moving, maskable: false }));
}

/// Revue RU79B-R01, blocage 2 : onglet fermé, hôte remplacé ou moteur perdu (`tab_closed`)
/// purgent la capture attendue et la réponse gardée. L'image reste retenue pour une raison dite,
/// sans attente sans fin ; une réponse de l'ancien moteur n'est plus jamais appliquée, même
/// gardée pendant une sélection puis reprise après une autre.
#[test]
fn u79b2_onglet_perdu_purge_l_attente() {
    use inser_core::backend::preview::RawElement;
    let none = MediaSupport::default();
    let mut t = tab(true);
    let s = frame(&mut t, 1, fields(vec![]));
    let mut proof = WebProof::capture(&s, ORIGIN, destination(), NOW).unwrap();
    let id = proof.request_still();
    assert!(proof.capturing());
    assert!(proof.tab_closed(NOW));
    assert!(!proof.capturing(), "attente purgée");
    assert_eq!(proof.field_block(none), Some(FieldBlock { gap: CoverageGap::Moving, maskable: false }), "retenue pour une raison dite");
    t.input(PreviewInput::Capture { id }).unwrap();
    t.event(EngineEvent::Captured { id, outcome: Ok(CapturedStill { png: png_of([5, 5, 5, 255]), survey: RawFieldSurvey::default() }) });
    proof.observe(&t.snapshot(), NOW + 10);
    assert_ne!(*proof.shot().unwrap().frame.png, *png_of([5, 5, 5, 255]), "réponse de l'ancienne demande ignorée");

    // Réponse gardée pendant une sélection, puis moteur perdu : elle ne revient pas plus tard.
    let mut t = tab(true);
    t.allow_proof(true, false);
    let s = frame(&mut t, 1, fields(vec![]));
    let offer = ProofOffer { capture: true, element: true, diagnostics: false };
    let mut proof = WebProof::capture(&s, ORIGIN, destination(), NOW).unwrap();
    assert!(verified(&mut t, &mut proof, Ok(CapturedStill { png: png_of(WHITE), survey: RawFieldSurvey::default() })));
    proof.repick(&t.snapshot(), offer).unwrap();
    let id = proof.request_still();
    let stale = png_of([9, 9, 9, 255]);
    t.input(PreviewInput::Capture { id }).unwrap();
    t.event(EngineEvent::Captured { id, outcome: Ok(CapturedStill { png: stale.clone(), survey: RawFieldSurvey::default() }) });
    proof.observe(&t.snapshot(), NOW);
    assert!(proof.tab_closed(NOW));
    // Nouveau moteur, nouvelle sélection : seule l'image de cette page compte.
    let mut t = tab(true);
    t.allow_proof(true, false);
    frame(&mut t, 1, fields(vec![]));
    proof.repick(&t.snapshot(), offer).unwrap();
    t.input(PreviewInput::Pick { x: 50.0, y: 50.0 }).unwrap();
    let element = RawElement { tag: "BUTTON".into(), role: None, name: None, x: 40.0, y: 40.0, width: 30.0, height: 20.0 };
    t.event(EngineEvent::Picked { id: 1, element: Some(element) });
    proof.observe(&t.snapshot(), NOW + 30);
    assert_eq!(*proof.stage(), ProofStage::Review);
    assert_ne!(*proof.shot().unwrap().frame.png, *stale, "réponse de l'ancien moteur jamais appliquée");
}

// ---------- U79-B03 : Retina, navigation interne ----------

/// La page relevée autour de l'image : même document, vue de 400 × 300, défilée de `scroll_y`.
fn placed(scroll_y: f64) -> RawFieldSurvey {
    let page = inser_core::backend::preview::SurveyPage { document: 7.0, width: 400.0, height: 300.0, scroll_x: 0.0, scroll_y };
    RawFieldSurvey { fields: vec![token_field(40.0)], page: Some(page), ..RawFieldSurvey::default() }
}

/// Le relevé puis l'image `ack` de `size` pixels (la vue reste 400 × 300 CSS).
fn sized(t: &mut TabState, ack: u32, survey: RawFieldSurvey, size: (u32, u32)) -> TabSnapshot {
    t.event(EngineEvent::Fields { ack, survey });
    t.event(EngineEvent::Frame { png: encode_png(&RgbaImage::filled(size.0, size.1, WHITE)), ack });
    t.snapshot()
}

/// DEV-INS-166 : le cadrage d'une capture à 200 % peut tomber entièrement à côté
/// d'une image du flux. Le cadre opaque semblait alors hors champ, tandis que le
/// rendu revenait à la totalité de l'image du flux.
#[test]
fn us79_prise_du_flux_et_cadrage_hors_image_ne_partent_pas() {
    let mut t = tab(true);
    let opaque = RawFieldSurvey {
        opaque_frames: 1,
        opaque: vec![RawFrame { x: 60.0, y: 80.0, width: 100.0, height: 20.0 }],
        ..placed(0.0)
    };
    let s = sized(&mut t, 1, opaque.clone(), (400, 300));
    let mut proof = WebProof::record(&s, ORIGIN, destination(), NOW).unwrap();
    assert!(verified(&mut t, &mut proof, Ok(CapturedStill { png: encode_png(&RgbaImage::filled(800, 600, WHITE)), survey: placed(0.0) })));
    proof.observe(&sized(&mut t, 2, opaque, (400, 300)), NOW + 300);
    assert!(proof.stop(NOW + 900));
    assert!(proof.add_zone(PixelRect { x: 600, y: 60, width: 80, height: 40 }));
    assert_eq!(proof.crop(), Some(PixelRect { x: 576, y: 36, width: 128, height: 88 }));
    proof.set_send(SendChoice { sheet: false, image: false, clip: true });
    let support = MediaSupport { clip: true };
    assert_eq!(proof.prepare_for_draft(&destination(), support).unwrap_err(), ProofRefusal::Image(ImageRefusal::UnverifiedClip));
    assert!(!proof.clip_verified());
    assert_eq!(proof.clip().unwrap().render(&[], &[], proof.crop()), Err(ImageRefusal::UnverifiedClip));
    assert!(proof.use_clip_frame(0), "le flux reste consultable");
    assert!(!proof.shot().unwrap().verified);
    assert!(proof.add_mask(PixelRect { x: 0, y: 0, width: 400, height: 300 }));
    assert_eq!(proof.prepare_for_draft(&destination(), support).unwrap_err(), ProofRefusal::Image(ImageRefusal::UnverifiedClip));
}

/// Revue RU79B-R02, blocage 1 : à 200 %, la capture vérifiée a deux fois la résolution des images
/// de la prise d'une même vue. Choisir une image de la prise marche dans les deux sens ; les
/// marques suivent dans le repère de la nouvelle image (et dans les pixels joints) quand les deux
/// montrent la même vue, la même page et la même position ; sinon elles sont retirées, et la
/// relecture le dit. Les champs relevés restent masqués d'office. Un refus est dit.
#[test]
fn u79b3_retina_image_de_la_prise_dans_les_deux_sens() {
    let none = MediaSupport::default();
    let mut t = tab(true);
    let s = sized(&mut t, 1, placed(0.0), (400, 300));
    let mut proof = WebProof::record(&s, ORIGIN, destination(), NOW).unwrap();
    assert!(verified(&mut t, &mut proof, Ok(CapturedStill { png: encode_png(&RgbaImage::filled(800, 600, WHITE)), survey: placed(0.0) })));
    assert_eq!(proof.bounds(), Some((800, 600)), "capture vérifiée à 200 %");
    proof.observe(&sized(&mut t, 2, placed(0.0), (800, 600)), NOW + 300);
    proof.observe(&sized(&mut t, 3, placed(120.0), (400, 300)), NOW + 600);
    assert!(proof.stop(NOW + 900));
    assert_eq!(proof.clip().unwrap().frames().iter().map(|f| (f.width, f.height)).collect::<Vec<_>>(), [(400, 300), (800, 600), (400, 300)]);
    assert!(proof.add_mask(PixelRect { x: 100, y: 100, width: 80, height: 40 }));
    assert!(proof.add_zone(PixelRect { x: 300, y: 300, width: 101, height: 61 }));
    // L'image seule, entière (l'enregistrement n'est pas admis ici, la projection est retirée).
    proof.set_send(SendChoice { sheet: true, image: true, clip: false });
    proof.set_project(false);

    // 800 × 600 → 400 × 300, même page, même position : les marques suivent, arrondies au large.
    assert!(proof.use_clip_frame(0));
    assert_eq!(proof.bounds(), Some((400, 300)));
    assert_eq!(proof.masks(), vec![PixelRect { x: 50, y: 50, width: 40, height: 20 }]);
    assert_eq!(proof.zones(), vec![PixelRect { x: 150, y: 150, width: 51, height: 31 }]);
    assert_eq!(proof.note(), None);
    assert_eq!(proof.field_masks(), vec![PixelRect { x: 18, y: 38, width: 104, height: 24 }], "champ masqué d'office");
    // La page a un champ : l'image de la prise ne part pas. Le rendu, lui, garde ses masques.
    assert!(proof.prepare_for_draft(&destination(), none).is_err());
    let png = decode_png(&image_of(&proof.prepare(&destination(), none).unwrap().run(1).unwrap(), "web-proof-1.png")).unwrap();
    assert_eq!((png.width, png.height), (400, 300));
    assert_eq!((png.pixel(50, 50), png.pixel(89, 69), png.pixel(90, 70)), (Some(MASK_COLOR), Some(MASK_COLOR), Some(WHITE)), "masque à sa place, sans décalage");
    // 400 × 300 → 800 × 600 : retour exact.
    assert!(proof.use_clip_frame(1));
    assert_eq!(proof.bounds(), Some((800, 600)));
    assert_eq!(proof.masks(), vec![PixelRect { x: 100, y: 100, width: 80, height: 40 }]);
    assert_eq!(proof.field_masks(), vec![PixelRect { x: 36, y: 76, width: 208, height: 48 }]);
    // Image défilée : les marques sont retirées, la relecture le dit, les champs restent masqués.
    assert!(proof.use_clip_frame(2));
    assert_eq!(proof.bounds(), Some((400, 300)));
    assert!(proof.masks().is_empty() && proof.zones().is_empty(), "jamais un masque décalé");
    assert_eq!(proof.note(), Some(ImageNote::MarksDropped));
    assert_eq!(proof.field_masks().len(), 1, "masque automatique gardé");
    assert!(proof.prepare_for_draft(&destination(), none).is_err());
    assert_eq!(ImageNote::MarksDropped.text(), "Your marks were removed: this image doesn’t show the page at the same place. Place them again.");
    inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
        assert_eq!(ImageNote::MarksDropped.text(), "Tes marques ont été retirées : cette image ne montre pas la page au même endroit. Pose-les de nouveau.");
        assert_eq!(ImageNote::FrameRefused.text(), "Cette image de l’enregistrement ne peut pas devenir l’image.");
    });
    // Une nouvelle marque efface l'avis ; une image absente est refusée, et c'est dit.
    assert!(proof.add_mask(PixelRect { x: 10, y: 10, width: 20, height: 20 }));
    assert_eq!(proof.note(), None);
    assert!(!proof.use_clip_frame(9));
    assert_eq!(proof.note(), Some(ImageNote::FrameRefused));
    assert_eq!(proof.clip_frame(), 2, "image inchangée");
    assert_eq!(proof.masks().len(), 1);

    // Relevés sans page située : au moindre doute, les marques sont retirées.
    let mut t = tab(true);
    let s = sized(&mut t, 1, RawFieldSurvey::default(), (400, 300));
    let mut proof = WebProof::record(&s, ORIGIN, destination(), NOW).unwrap();
    assert!(verified(&mut t, &mut proof, Ok(CapturedStill { png: encode_png(&RgbaImage::filled(800, 600, WHITE)), survey: RawFieldSurvey::default() })));
    assert!(proof.stop(NOW + 300));
    assert!(proof.add_mask(PixelRect { x: 100, y: 100, width: 80, height: 40 }));
    assert!(proof.use_clip_frame(0));
    assert!(proof.masks().is_empty());
    assert_eq!(proof.note(), Some(ImageNote::MarksDropped));
}

/// Revue RU79B-R02, blocage 2 : une navigation interne (`pushState`, ancre) garde la navigation
/// mais change l'adresse. La capture refaite compte comme une autre page : adresse et instant
/// actualisés, cible et marques retirées, et c'est dit.
#[test]
fn u79b3_navigation_interne_page_differente() {
    use inser_core::backend::preview::RawElement;
    let mut t = tab(true);
    t.allow_proof(true, false);
    let s = sized(&mut t, 1, placed(0.0), (400, 300));
    let offer = ProofOffer { capture: true, element: true, diagnostics: false };
    let mut proof = WebProof::pick(&s, ORIGIN, destination(), offer).unwrap();
    t.input(PreviewInput::Pick { x: 50.0, y: 50.0 }).unwrap();
    let element = RawElement { tag: "BUTTON".into(), role: Some("button".into()), name: Some("Save".into()), x: 40.0, y: 40.0, width: 30.0, height: 20.0 };
    t.event(EngineEvent::Picked { id: 1, element: Some(element) });
    assert!(proof.observe(&t.snapshot(), NOW));
    assert!(verified(&mut t, &mut proof, Ok(CapturedStill { png: png_of(WHITE), survey: placed(0.0) })));
    assert!(matches!(proof.target(), ProofTarget::Element(_)));
    assert!(proof.add_mask(PixelRect { x: 10, y: 10, width: 50, height: 50 }));
    let generation = proof.shot().unwrap().generation;

    for (path, now) in [("/form#etape-2", NOW + 50), ("/app/suite", NOW + 90)] {
        t.event(EngineEvent::SameDocument { url: format!("{ORIGIN}{path}") });
        assert_eq!(t.snapshot().generation, generation, "même navigation");
        let id = proof.request_still();
        t.input(PreviewInput::Capture { id }).unwrap();
        t.event(EngineEvent::Captured { id, outcome: Ok(CapturedStill { png: png_of([1, 2, 3, 255]), survey: placed(0.0) }) });
        assert!(proof.observe(&t.snapshot(), now));
        let shot = proof.shot().unwrap();
        assert_eq!(shot.url, format!("{ORIGIN}{path}"), "adresse actualisée");
        assert_eq!(shot.at_ms, now, "instant actualisé");
        assert!(proof.masks().is_empty() && proof.zones().is_empty(), "marques retirées");
        assert_eq!(*proof.target(), ProofTarget::None, "cible retirée");
        assert_eq!(proof.note(), Some(ImageNote::MarksDropped), "retrait dit");
        let sheet = proof.sheet().unwrap();
        assert_eq!(sheet.url, format!("{ORIGIN}{path}"));
        assert_eq!(sheet.target_note.as_deref(), Some("capture only, the target was dropped after the page changed"));
        assert!(proof.add_mask(PixelRect { x: 10, y: 10, width: 50, height: 50 }));
    }
    assert_eq!(proof.note(), None, "la nouvelle marque efface l'avis");
    // Même adresse, même page, même position : la marque reste.
    let id = proof.request_still();
    t.input(PreviewInput::Capture { id }).unwrap();
    t.event(EngineEvent::Captured { id, outcome: Ok(CapturedStill { png: png_of([4, 5, 6, 255]), survey: placed(0.0) }) });
    assert!(proof.observe(&t.snapshot(), NOW + 200));
    assert_eq!(proof.masks(), vec![PixelRect { x: 10, y: 10, width: 50, height: 50 }]);
    assert_eq!(proof.shot().unwrap().at_ms, NOW + 90, "même page : instant de la prise gardé");

    // Une image de la prise publiée après un `pushState` : autre page, même vue et même position.
    let mut t = tab(true);
    let s = sized(&mut t, 1, placed(0.0), (400, 300));
    let mut proof = WebProof::record(&s, ORIGIN, destination(), NOW).unwrap();
    t.event(EngineEvent::SameDocument { url: format!("{ORIGIN}/app/suite") });
    proof.observe(&sized(&mut t, 2, placed(0.0), (400, 300)), NOW + 300);
    assert!(proof.stop(NOW + 600));
    assert!(proof.add_mask(PixelRect { x: 10, y: 10, width: 50, height: 50 }));
    assert!(proof.use_clip_frame(1));
    let shot = proof.shot().unwrap();
    assert_eq!((shot.url.as_str(), shot.at_ms), (format!("{ORIGIN}/app/suite").as_str(), NOW + 300), "adresse et instant de l'image");
    assert!(proof.masks().is_empty());
    assert_eq!(proof.note(), Some(ImageNote::MarksDropped));
    assert!(proof.add_mask(PixelRect { x: 10, y: 10, width: 50, height: 50 }));
    assert!(proof.use_clip_frame(0));
    assert_eq!(proof.shot().unwrap().url, format!("{ORIGIN}/form"), "retour à l'image de la première adresse");
    assert!(proof.masks().is_empty());
}

/// Revue RU79B-R03 : une adresse changée (`pushState`) pendant la capture vérifiée du début d'un
/// enregistrement ne retire pas la prise. « Arrêter » et la limite de 30 s marchent encore. Une
/// autre navigation, elle, termine l'enregistrement au lieu de le laisser sans prise.
#[test]
fn u79b3_enregistrement_toujours_arretable_apres_un_push_state() {
    for auto in [false, true] {
        let mut t = tab(true);
        let s = sized(&mut t, 1, placed(0.0), (400, 300));
        let mut proof = WebProof::record(&s, ORIGIN, destination(), NOW).unwrap();
        let id = proof.request_still();
        t.input(PreviewInput::Capture { id }).unwrap();
        t.event(EngineEvent::SameDocument { url: format!("{ORIGIN}/app/suite") });
        t.event(EngineEvent::Captured { id, outcome: Ok(CapturedStill { png: png_of(WHITE), survey: placed(0.0) }) });
        proof.observe(&t.snapshot(), NOW + 100);
        assert_eq!(proof.shot().unwrap().url, format!("{ORIGIN}/app/suite"));
        assert_eq!(*proof.stage(), ProofStage::Recording, "l'enregistrement continue");
        assert!(proof.clip().is_some(), "la prise reste");
        assert!(if auto { proof.tick(NOW + 60_000) } else { proof.stop(NOW + 600) }, "auto={auto}");
        assert_eq!(*proof.stage(), ProofStage::Review, "auto={auto}");
    }

    let mut t = tab(true);
    let s = sized(&mut t, 1, placed(0.0), (400, 300));
    let mut proof = WebProof::record(&s, ORIGIN, destination(), NOW).unwrap();
    let url = format!("{ORIGIN}/autre");
    t.event(EngineEvent::NavigationRequest { request: "autre".into(), url: url.clone(), main_frame: true, redirect: false });
    t.event(EngineEvent::Committed { url });
    t.event(EngineEvent::Loaded);
    let s = sized(&mut t, 2, placed(0.0), (400, 300));
    let id = proof.request_still();
    t.input(PreviewInput::Capture { id }).unwrap();
    t.event(EngineEvent::Captured { id, outcome: Ok(CapturedStill { png: png_of(WHITE), survey: placed(0.0) }) });
    assert_ne!(proof.shot().unwrap().generation, s.generation);
    proof.observe(&t.snapshot(), NOW + 100);
    assert_eq!(*proof.stage(), ProofStage::Review, "jamais un enregistrement sans prise");
}

/// L'image fixe tenue pour une capture vérifiée, pour les tests qui ne jouent pas la capture.
fn checked(proof: &mut WebProof) {
    proof.shot.as_mut().unwrap().verified = true;
}

/// Revue RU79B-R07 : la sélection aboutit mais la capture vérifiée n'a pas pu partir (pilote
/// occupé), avant que l'image existe. L'image du flux, au relevé complet et sans champ, ne part pas.
#[test]
fn u79b5_selection_sans_capture_verifiee_ne_part_pas() {
    use inser_core::backend::preview::RawElement;
    let none = MediaSupport::default();
    let mut t = tab(true);
    t.allow_proof(true, false);
    let s = frame(&mut t, 1, fields(vec![]));
    let mut proof = WebProof::pick(&s, ORIGIN, destination(), ProofOffer { capture: true, element: true, diagnostics: false }).unwrap();
    let id = proof.request_still();
    proof.still_failed(id);
    t.input(PreviewInput::Pick { x: 50.0, y: 50.0 }).unwrap();
    let element = RawElement { tag: "BUTTON".into(), role: Some("button".into()), name: Some("Save".into()), x: 40.0, y: 40.0, width: 30.0, height: 20.0 };
    t.event(EngineEvent::Picked { id: 1, element: Some(element) });
    assert!(proof.observe(&t.snapshot(), NOW));
    assert_eq!(*proof.stage(), ProofStage::Review);
    let held = Some(FieldBlock { gap: CoverageGap::Moving, maskable: false });
    assert_eq!(proof.field_block(none), held);
    assert!(proof.prepare_for_draft(&destination(), none).is_err());
    assert!(verified(&mut t, &mut proof, Ok(CapturedStill { png: png_of(WHITE), survey: RawFieldSurvey::default() })));
    assert_eq!(proof.field_block(none), None);
}

/// Recette RC79B-A01 : le relevé d'une image du flux peut dater d'un autre instant qu'elle, et son
/// masque tomber à côté du champ. Une image de la prise ne part donc jamais, même sans champ vu,
/// et un masque à la main ne la libère pas. Seule une capture vérifiée part.
#[test]
fn u79b4_image_de_prise_jamais_jointe_si_un_champ_a_ete_vu() {
    let none = MediaSupport::default();
    let still_only = SendChoice { sheet: true, image: true, clip: false };
    let recorded = Some(FieldBlock { gap: CoverageGap::Recorded, maskable: false });
    // Le champ n'apparaît que dans une image du milieu : les autres ne partent pas non plus.
    let mut t = tab(true);
    let s = frame(&mut t, 1, fields(vec![]));
    let mut proof = WebProof::record(&s, ORIGIN, destination(), NOW).unwrap();
    proof.observe(&frame(&mut t, 2, fields(vec![token_field(20.0)])), NOW + 300);
    proof.observe(&frame(&mut t, 3, fields(vec![])), NOW + 600);
    assert!(proof.stop(NOW + 900));
    proof.set_send(still_only);
    for index in [0, 1, 2] {
        assert!(proof.use_clip_frame(index), "elle se regarde");
        let (w, h) = proof.bounds().unwrap();
        assert!(proof.add_mask(PixelRect { x: 0, y: 0, width: w, height: h }));
        assert_eq!(proof.field_block(none), recorded, "image {index}");
        assert!(proof.prepare_for_draft(&destination(), none).is_err(), "image {index}");
    }
    // « Refaire la capture » : la page actuelle, vérifiée, part.
    assert!(verified(&mut t, &mut proof, Ok(CapturedStill { png: png_of(WHITE), survey: placed(0.0) })));
    assert!(proof.prepare_for_draft(&destination(), none).is_ok());

    // Champ vu seulement par la capture vérifiée du début.
    let mut t = tab(true);
    let s = sized(&mut t, 1, RawFieldSurvey { fields: vec![], ..placed(0.0) }, (400, 300));
    let mut proof = WebProof::record(&s, ORIGIN, destination(), NOW).unwrap();
    assert!(verified(&mut t, &mut proof, Ok(CapturedStill { png: png_of(WHITE), survey: placed(0.0) })));
    assert!(proof.stop(NOW + 300));
    proof.set_send(still_only);
    assert!(proof.use_clip_frame(0));
    assert_eq!(proof.field_block(none), recorded);

    // Page sans champ : pas davantage, que la capture du début soit vérifiée, attendue, refusée,
    // ou refaite après l'arrêt. L'image vérifiée, elle, part.
    let empty = || RawFieldSurvey { fields: vec![], ..placed(0.0) };
    for case in ["vérifiée", "attendue", "refusée", "refaite"] {
        let mut t = tab(true);
        let s = sized(&mut t, 1, empty(), (400, 300));
        let mut proof = WebProof::record(&s, ORIGIN, destination(), NOW).unwrap();
        match case {
            "attendue" => {
                proof.request_still();
            }
            "refusée" => {
                verified(&mut t, &mut proof, Err(CaptureRefusal::Moving));
            }
            _ => assert!(verified(&mut t, &mut proof, Ok(CapturedStill { png: png_of(WHITE), survey: empty() }))),
        }
        assert!(proof.stop(NOW + 600), "{case}");
        proof.set_send(still_only);
        if matches!(case, "vérifiée" | "refaite") {
            assert!(proof.prepare_for_draft(&destination(), none).is_ok(), "{case} : l'image vérifiée part");
        }
        assert!(proof.use_clip_frame(0), "{case}");
        assert_eq!(proof.field_block(none), recorded, "{case}");
        assert!(proof.prepare_for_draft(&destination(), none).is_err(), "{case}");
        if case == "refaite" {
            assert!(verified(&mut t, &mut proof, Ok(CapturedStill { png: png_of(WHITE), survey: empty() })));
            assert!(proof.prepare_for_draft(&destination(), none).is_ok());
            assert!(proof.use_clip_frame(0));
            assert_eq!(proof.field_block(none), recorded, "une capture refaite ne libère pas la prise");
        }
    }
}
