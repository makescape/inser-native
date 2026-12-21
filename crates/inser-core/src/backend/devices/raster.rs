//! Décodage des captures d'outils de plateforme (US26), sans codec ni dépendance : BMP non
//! compressé (`simctl io screenshot --type=bmp`) et tampon brut Android (`screencap` sans
//! `-p`). Le résultat est un cadre RGBA opaque, borné comme celui d'US25.

use crate::backend::window_capture::{CaptureError, CapturedFrame, WindowToken, MAX_PIXELS, MAX_SIDE};

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    bytes.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]]))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    bytes.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn fits(width: u32, height: u32) -> bool {
    width > 0 && height > 0 && width <= MAX_SIDE && height <= MAX_SIDE && u64::from(width) * u64::from(height) <= MAX_PIXELS
}

/// Un BMP 24 ou 32 bits, non compressé (ou à masques BGRA standard), de haut en bas ou de bas
/// en haut.
pub fn decode_bmp(bytes: &[u8]) -> Result<CapturedFrame, CaptureError> {
    let bad = CaptureError::InvalidFrame;
    if bytes.get(0..2) != Some(b"BM") {
        return Err(bad);
    }
    let offset = u32_at(bytes, 10).ok_or(bad.clone())? as usize;
    let header = u32_at(bytes, 14).ok_or(bad.clone())?;
    let width = u32_at(bytes, 18).ok_or(bad.clone())? as i32;
    let height = u32_at(bytes, 22).ok_or(bad.clone())? as i32;
    let planes = u16_at(bytes, 26).ok_or(bad.clone())?;
    let bpp = u16_at(bytes, 28).ok_or(bad.clone())?;
    let compression = u32_at(bytes, 30).ok_or(bad.clone())?;
    if header < 40 || planes != 1 || width <= 0 || height == 0 || height == i32::MIN || !matches!(bpp, 24 | 32) {
        return Err(bad);
    }
    match compression {
        0 => {}
        3 if bpp == 32 && (u32_at(bytes, 54), u32_at(bytes, 58), u32_at(bytes, 62)) == (Some(0x00ff_0000), Some(0x0000_ff00), Some(0x0000_00ff)) => {}
        _ => return Err(bad),
    }
    let (w, h) = (width as u32, height.unsigned_abs());
    if !fits(w, h) {
        return Err(bad);
    }
    let channels = usize::from(bpp / 8);
    let stride = (usize::from(bpp) * w as usize).div_ceil(32) * 4;
    if bytes.len() < offset + stride * h as usize {
        return Err(bad);
    }
    let mut rgba = Vec::with_capacity(w as usize * h as usize * 4);
    for y in 0..h as usize {
        let row = if height > 0 { h as usize - 1 - y } else { y };
        let start = offset + row * stride;
        for px in bytes[start..start + w as usize * channels].chunks_exact(channels) {
            rgba.extend_from_slice(&[px[2], px[1], px[0], 255]);
        }
    }
    CapturedFrame::new(WindowToken::from_raw(0), w, h, 1.0, rgba)
}

/// Le tampon brut de `screencap` : largeur, hauteur, format (et espace colorimétrique selon la
/// version), puis les pixels. Formats RGBA_8888 (1), RGBX_8888 (2) et BGRA_8888 (5).
pub fn decode_screencap(bytes: &[u8]) -> Result<CapturedFrame, CaptureError> {
    let bad = CaptureError::InvalidFrame;
    let (w, h, format) = (u32_at(bytes, 0).ok_or(bad.clone())?, u32_at(bytes, 4).ok_or(bad.clone())?, u32_at(bytes, 8).ok_or(bad.clone())?);
    if !fits(w, h) {
        return Err(bad);
    }
    let body = w as usize * h as usize * 4;
    let header = match bytes.len().checked_sub(body) {
        Some(12) => 12,
        Some(16) => 16,
        _ => return Err(bad),
    };
    let mut rgba = bytes[header..].to_vec();
    match format {
        1 | 2 => rgba.as_chunks_mut::<4>().0.iter_mut().for_each(|p| p[3] = 255),
        5 => rgba.as_chunks_mut::<4>().0.iter_mut().for_each(|p| {
            p.swap(0, 2);
            p[3] = 255;
        }),
        _ => return Err(bad),
    }
    CapturedFrame::new(WindowToken::from_raw(0), w, h, 1.0, rgba)
}
