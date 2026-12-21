//! US25 (T122) : deux fenêtres homonymes, une cible disparue, un masque irréversible,
//! l'annulation et le changement de fil, sur des fenêtres et des pixels entièrement synthétiques.

use inser_core::backend::window_capture::{CaptureError, CapturedFrame, UserGesture, WindowSelection, WindowToken};
use inser_core::i18n::{Language, with_language};

use super::*;

const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const WHITE: [u8; 4] = [255, 255, 255, 255];

fn dest(task: &str, version: u64) -> Destination {
    Destination { host: "local".into(), profile: "kernel".into(), task: task.into(), draft_version: version }
}

/// Une fenêtre `width` × `height` pixels d'une couleur, avec un repère blanc de 2 × 2 en `mark`.
fn frame(token: u64, width: u32, height: u32, scale: f32, color: [u8; 4], mark: Option<(u32, u32)>) -> CapturedFrame {
    let mut rgba = color.repeat((width * height) as usize);
    if let Some((mx, my)) = mark {
        for y in my..my + 2 {
            for x in mx..mx + 2 {
                let at = ((y * width + x) * 4) as usize;
                rgba[at..at + 4].copy_from_slice(&WHITE);
            }
        }
    }
    CapturedFrame::new(WindowToken::from_raw(token), width, height, scale, rgba).unwrap()
}

fn selection(token: u64, scale: f32) -> WindowSelection {
    WindowSelection { window: WindowToken::from_raw(token), title: "Rapport".into(), scale }
}

fn pixels(rgba: &[u8]) -> impl Iterator<Item = &[u8]> {
    rgba.chunks(4)
}

/// Le parcours jusqu'à l'aperçu de la seconde fenêtre « Rapport » (écran 2, échelle 2, bleue,
/// repère blanc en 4,2).
fn second_window_preview(destination: Destination) -> CaptureFlow {
    let mut flow = CaptureFlow::start(destination, &UserGesture::explicit());
    assert_eq!(flow.stage(), &Stage::Picking);
    flow.picked(Ok(selection(2, 2.0)));
    assert!(matches!(flow.stage(), Stage::Selected(s) if s.window.raw() == 2));
    assert_eq!(flow.confirm_capture().map(|s| s.window.raw()), Some(2));
    assert_eq!(flow.stage(), &Stage::Capturing);
    flow.captured(Ok(frame(2, 8, 6, 2.0, BLUE, Some((4, 2)))));
    assert_eq!(flow.stage(), &Stage::Preview);
    flow
}

/// Les octets d'une URL data en base64.
fn data_url_bytes(url: &str) -> Vec<u8> {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let encoded = url.split_once(";base64,").unwrap().1.trim_end_matches('=');
    let values: Vec<u32> = encoded.bytes().map(|c| T.iter().position(|&t| t == c).unwrap() as u32).collect();
    let mut out = Vec::new();
    for chunk in values.chunks(4) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (i, v)| n | (v << (18 - 6 * i)));
        out.extend_from_slice(&n.to_be_bytes()[1..chunk.len()]);
    }
    out
}

/// Décode le PNG produit (blocs zlib non compressés) en vérifiant CRC et Adler-32.
fn decode_png(png: &[u8]) -> (u32, u32, Vec<u8>) {
    fn crc(bytes: &[u8]) -> u32 {
        let mut c = 0xffff_ffffu32;
        for &b in bytes {
            c ^= u32::from(b);
            for _ in 0..8 {
                c = if c & 1 != 0 { 0xedb8_8320 ^ (c >> 1) } else { c >> 1 };
            }
        }
        !c
    }
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    let (mut at, mut size, mut zlib) = (8, (0, 0), Vec::new());
    loop {
        let len = u32::from_be_bytes(png[at..at + 4].try_into().unwrap()) as usize;
        let (kind, data) = (&png[at + 4..at + 8], &png[at + 8..at + 8 + len]);
        assert_eq!(u32::from_be_bytes(png[at + 8 + len..at + 12 + len].try_into().unwrap()), crc(&png[at + 4..at + 8 + len]));
        match kind {
            b"IHDR" => {
                size = (u32::from_be_bytes(data[..4].try_into().unwrap()), u32::from_be_bytes(data[4..8].try_into().unwrap()));
                assert_eq!(&data[8..], [8, 6, 0, 0, 0], "RGBA 8 bits");
            }
            b"IDAT" => zlib.extend_from_slice(data),
            b"IEND" => break,
            other => panic!("bloc inattendu {other:?}"),
        }
        at += 12 + len;
    }
    let mut raw = Vec::new();
    let mut i = 2;
    loop {
        let last = zlib[i] & 1 == 1;
        let len = u16::from_le_bytes([zlib[i + 1], zlib[i + 2]]) as usize;
        assert_eq!(!u16::from_le_bytes([zlib[i + 3], zlib[i + 4]]) as usize, len);
        raw.extend_from_slice(&zlib[i + 5..i + 5 + len]);
        i += 5 + len;
        if last {
            break;
        }
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in &raw {
        a = (a + u32::from(byte)) % 65521;
        b = (b + a) % 65521;
    }
    assert_eq!(u32::from_be_bytes(zlib[i..i + 4].try_into().unwrap()), (b << 16) | a);
    let row = size.0 as usize * 4 + 1;
    assert_eq!(raw.len(), row * size.1 as usize);
    let rgba = raw.chunks_exact(row).flat_map(|r| {
        assert_eq!(r[0], 0, "filtre None");
        r[1..].to_vec()
    });
    (size.0, size.1, rgba.collect())
}

#[test]
fn us25_rectangles_en_points_convertis_a_l_echelle_et_bornes() {
    assert_eq!(PixelRect::from_points(1.0, 0.5, 2.0, 2.0, 2.0, (8, 6)), Some(PixelRect { x: 2, y: 1, width: 4, height: 4 }));
    // Coupé au bord de la fenêtre ; arrondi vers l'extérieur.
    assert_eq!(PixelRect::from_points(3.2, 2.0, 5.0, 5.0, 2.0, (8, 6)), Some(PixelRect { x: 6, y: 4, width: 2, height: 2 }));
    for (x, y, w, h) in [(0.0, 0.0, 0.0, 2.0), (9.0, 0.0, 1.0, 1.0), (0.0, 0.0, f32::NAN, 1.0), (-4.0, -4.0, 1.0, 1.0)] {
        assert_eq!(PixelRect::from_points(x, y, w, h, 2.0, (8, 6)), None, "{x},{y} {w}×{h}");
    }
}

#[test]
fn us25_deux_fenetres_homonymes_seule_la_seconde_recadree_et_masquee() {
    let mut flow = second_window_preview(dest("t1", 0));
    // Recadrer (points) puis masquer le repère blanc.
    assert!(flow.set_crop(PixelRect::from_points(1.0, 0.0, 3.0, 3.0, 2.0, (8, 6))));
    assert!(flow.add_mask(PixelRect { x: 4, y: 2, width: 2, height: 2 }));
    let shown = flow.preview().unwrap();
    assert_eq!((shown.width(), shown.height()), (6, 6));
    assert!(pixels(shown.rgba()).all(|p| p != RED && p != WHITE), "ni l'autre fenêtre ni le repère");
    assert_eq!(pixels(shown.rgba()).filter(|p| *p == MASK_COLOR).count(), 4);
    let added = flow.attach(&dest("t1", 0), &[]).ok().unwrap();
    assert_eq!(added.destination, dest("t1", 0));
    let png = data_url_bytes(&added.file.content);
    assert_eq!(added.file.size, png.len() as u64);
    let (w, h, rgba) = decode_png(&png);
    assert_eq!((w, h), (6, 6));
    assert_eq!(rgba, shown.rgba(), "le fichier final est l'aperçu exact");
    assert_eq!(imagesize::blob_size(&png).map(|s| (s.width, s.height)).ok(), Some((6, 6)));
    assert!(added.file.content.starts_with("data:image/png;base64,"));
    assert!(pixels(added.thumbnail.rgba()).all(|p| p != WHITE), "miniature tirée de l'image masquée");
    assert!(!flow.holds_original());
    assert_eq!(flow.stage(), &Stage::Attached);
    assert!(flow.attach(&dest("t1", 0), &[]).is_err(), "une seule pièce");
}

#[test]
fn us25_le_masque_est_irreversible_dans_les_pixels() {
    let image = frame(1, 4, 4, 1.0, BLUE, Some((1, 1)));
    let masked = render_final(&image, None, &[PixelRect { x: 1, y: 1, width: 2, height: 2 }]);
    let again = render_final(&frame(1, 4, 4, 1.0, BLUE, None), None, &[PixelRect { x: 1, y: 1, width: 2, height: 2 }]);
    // Masquer le repère ou une zone vierge donne les mêmes octets : rien ne subsiste dessous.
    assert_eq!(masked, again);
    assert_eq!(decode_png(&encode_png(&masked)).2, masked.rgba());
    // Un masque hors du recadrage n'agrandit rien et ne déborde pas.
    let cropped = render_final(&image, Some(PixelRect { x: 0, y: 0, width: 1, height: 1 }), &[PixelRect { x: 3, y: 3, width: 1, height: 1 }]);
    assert_eq!((cropped.width(), cropped.rgba()), (1, &BLUE[..]));
    // Plusieurs blocs zlib (plus de 65 535 octets bruts) : relu à l'identique.
    let large = render_final(&frame(1, 200, 100, 1.0, BLUE, Some((150, 50))), None, &[PixelRect { x: 150, y: 50, width: 2, height: 2 }]);
    assert_eq!(decode_png(&encode_png(&large)), (200, 100, large.rgba().to_vec()));
    assert!(pixels(large.rgba()).all(|p| p != WHITE));
    let small = thumbnail(&render_final(&frame(1, 600, 300, 1.0, BLUE, None), None, &[]), THUMBNAIL_SIDE);
    assert_eq!((small.width(), small.height()), (256, 128));
}

#[test]
fn us25_cible_disparue_ou_refusee_aucune_capture_de_secours() {
    for error in [CaptureError::TargetGone, CaptureError::PermissionDenied] {
        let mut flow = CaptureFlow::start(dest("t1", 0), &UserGesture::explicit());
        flow.picked(Ok(selection(2, 2.0)));
        flow.confirm_capture();
        flow.captured(Err(error.clone()));
        assert_eq!(flow.stage(), &Stage::Failed(error));
        assert!(flow.preview().is_none() && !flow.holds_original());
        assert_eq!(flow.attach(&dest("t1", 0), &[]).err(), Some(AttachRefusal::NoPreview));
        assert_eq!(flow.take_release().map(|s| s.window.raw()), Some(2), "la sélection système est libérée");
    }
    // Le cadre d'une autre fenêtre (même titre) ne remplace jamais la cible.
    let mut flow = CaptureFlow::start(dest("t1", 0), &UserGesture::explicit());
    flow.picked(Ok(selection(2, 2.0)));
    flow.confirm_capture();
    flow.captured(Ok(frame(1, 4, 3, 1.0, RED, None)));
    assert_eq!(flow.stage(), &Stage::Failed(CaptureError::Mismatch));
    assert!(flow.preview().is_none() && !flow.holds_original());
    // Refus dès le sélecteur : rien à capturer.
    let mut flow = CaptureFlow::start(dest("t1", 0), &UserGesture::explicit());
    flow.picked(Err(CaptureError::PermissionDenied));
    assert_eq!(flow.confirm_capture(), None);
    assert_eq!(flow.stage(), &Stage::Failed(CaptureError::PermissionDenied));
}

#[test]
fn us25_fermer_l_apercu_ne_joint_rien_et_efface_l_original() {
    let mut flow = second_window_preview(dest("t1", 0));
    assert!(flow.holds_original());
    flow.close();
    assert_eq!(flow.stage(), &Stage::Closed);
    assert!(!flow.holds_original() && flow.preview().is_none());
    assert_eq!(flow.attach(&dest("t1", 0), &[]).err(), Some(AttachRefusal::NoPreview));
    assert_eq!(flow.take_release().map(|s| s.window.raw()), Some(2));
    assert_eq!(flow.take_release(), None);
    // Annulée dans le sélecteur.
    let mut flow = CaptureFlow::start(dest("t1", 0), &UserGesture::explicit());
    flow.picked(Err(CaptureError::Cancelled));
    assert_eq!(flow.stage(), &Stage::Failed(CaptureError::Cancelled));
    assert_eq!(flow.take_release(), None);
}

#[test]
fn us25_changer_de_fil_impose_de_reconfirmer_la_destination() {
    let mut flow = second_window_preview(dest("t1", 0));
    flow.session_changed(&dest("t2", 0));
    assert!(flow.needs_confirmation());
    assert_eq!(flow.attach(&dest("t2", 0), &[]).err(), Some(AttachRefusal::DestinationChanged));
    // Revenir au fil d'origine ne suffit pas : la destination doit être reconfirmée.
    assert_eq!(flow.attach(&dest("t1", 0), &[]).err(), Some(AttachRefusal::DestinationChanged));
    assert!(flow.holds_original(), "rien n'est perdu ni joint en attendant");
    flow.confirm_destination(dest("t2", 0));
    assert!(!flow.needs_confirmation());
    // Le brouillon a changé depuis la confirmation : à reconfirmer.
    assert_eq!(flow.attach(&dest("t2", 1), &[]).err(), Some(AttachRefusal::DestinationChanged));
    let added = flow.attach(&dest("t2", 0), &[]).ok().unwrap();
    assert_eq!(added.destination.task, "t2");
}

#[test]
fn us25_les_limites_du_message_sont_respectees() {
    let mut flow = second_window_preview(dest("t1", 0));
    let refused = flow.attach(&dest("t1", 0), &[1; 20]).err();
    assert!(matches!(refused, Some(AttachRefusal::Limit(ref m)) if m.contains("20")), "{refused:?}");
    assert!(flow.holds_original(), "l'aperçu reste ouvert pour retirer une pièce");
    with_language(Language::French, || {
        assert!(AttachRefusal::DestinationChanged.message().contains("Confirme"));
        assert_eq!(super::file_name(), "capture-fenetre.png");
    });
    assert_eq!(super::file_name(), "window-capture.png");
}
