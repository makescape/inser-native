//! Capturer une fenêtre d'application native (US25, T122 et T124) : le parcours, sans vue ni E/S.
//!
//! Geste explicite ([`UserGesture`]) → sélecteur du système (une fenêtre seule) → confirmation
//! → capture de cette seule fenêtre → aperçu, recadrage et masques → ajout au brouillon du fil
//! confirmé. L'original reste en mémoire (effacé à sa libération) et ne fait jamais partie du
//! brouillon : la pièce est l'image finale, recadrée et masquée dans ses pixels, encodée en PNG ;
//! la miniature n'est tirée qu'ensuite, de cette image finale.
//!
//! Refus, annulation, fenêtre disparue ou cadre d'une autre cible ferment la prise : rien ne la
//! remplace et l'ajout manuel d'image reste proposé. Un changement de fil ou de brouillon entre
//! la capture et l'ajout impose de reconfirmer la destination. Rien n'est persisté ici : après
//! une relance, aucune prise ne reprend et seule la pièce déjà ajoutée subsiste, dans le brouillon.

use inser_core::backend::window_capture::{CaptureError, CapturedFrame, UserGesture, WindowSelection};
use inser_core::i18n::tr;

use crate::compose::attachments::{draft_file, limit_error};
use crate::compose::drafts::DraftFile;

/// Couleur d'un masque : opaque, elle remplace les pixels.
pub const MASK_COLOR: [u8; 4] = [0, 0, 0, 255];
/// Plus grand côté de la miniature.
pub const THUMBNAIL_SIDE: u32 = 256;

/// Où ira la pièce : machine, profil du harness, fil et version du brouillon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Destination {
    pub host: String,
    pub profile: String,
    pub task: String,
    pub draft_version: u64,
}

/// Un rectangle en pixels de la fenêtre capturée.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PixelRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl PixelRect {
    /// Un rectangle en points de la fenêtre, à l'échelle `scale`, arrondi vers l'extérieur et
    /// coupé à `bounds` (pixels) ; `None` s'il est vide ou invalide.
    pub fn from_points(x: f32, y: f32, width: f32, height: f32, scale: f32, bounds: (u32, u32)) -> Option<Self> {
        let finite = [x, y, width, height, scale].iter().all(|v| v.is_finite());
        if !finite || width <= 0.0 || height <= 0.0 || scale <= 0.0 {
            return None;
        }
        let side = |start: f32, len: f32, bound: u32| {
            let a = (start * scale).floor().clamp(0.0, bound as f32) as u32;
            let b = ((start + len) * scale).ceil().clamp(0.0, bound as f32) as u32;
            (b > a).then(|| (a, b - a))
        };
        let ((x, width), (y, height)) = (side(x, width, bounds.0)?, side(y, height, bounds.1)?);
        Some(Self { x, y, width, height })
    }

    /// L'intersection avec une image de `bounds` pixels ; `None` si elle est vide.
    fn within(self, bounds: (u32, u32)) -> Option<Self> {
        let (x1, y1) = (self.x.saturating_add(self.width).min(bounds.0), self.y.saturating_add(self.height).min(bounds.1));
        (x1 > self.x && y1 > self.y).then(|| Self { x: self.x, y: self.y, width: x1 - self.x, height: y1 - self.y })
    }
}

/// L'image telle qu'elle sera jointe : recadrée, masquée, RGBA 8 bits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FinalImage {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

impl FinalImage {
    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }
}

/// Copie le recadrage de `frame` puis y écrase les masques : les pixels masqués n'existent plus
/// dans l'image rendue. Un masque hors du recadrage est ignoré.
pub fn render_final(frame: &CapturedFrame, crop: Option<PixelRect>, masks: &[PixelRect]) -> FinalImage {
    let bounds = (frame.width(), frame.height());
    let crop = crop.and_then(|c| c.within(bounds)).unwrap_or(PixelRect { x: 0, y: 0, width: bounds.0, height: bounds.1 });
    let (stride, row) = (bounds.0 as usize * 4, crop.width as usize * 4);
    let mut rgba = Vec::with_capacity(row * crop.height as usize);
    for y in crop.y..crop.y + crop.height {
        let start = y as usize * stride + crop.x as usize * 4;
        rgba.extend_from_slice(&frame.rgba()[start..start + row]);
    }
    for mask in masks {
        let Some(m) = mask.within((crop.x + crop.width, crop.y + crop.height)) else { continue };
        let (x0, y0) = (m.x.max(crop.x), m.y.max(crop.y));
        let (x1, y1) = (m.x + m.width, m.y + m.height);
        for y in y0..y1 {
            for x in x0..x1 {
                let at = ((y - crop.y) as usize * crop.width as usize + (x - crop.x) as usize) * 4;
                rgba[at..at + 4].copy_from_slice(&MASK_COLOR);
            }
        }
    }
    FinalImage { width: crop.width, height: crop.height, rgba }
}

/// Réduction au plus proche de `image` (déjà finale) à `max_side` pixels de côté.
pub fn thumbnail(image: &FinalImage, max_side: u32) -> FinalImage {
    let longest = image.width.max(image.height);
    if longest <= max_side {
        return image.clone();
    }
    let scaled = |side: u32| ((u64::from(side) * u64::from(max_side) + u64::from(longest) / 2) / u64::from(longest)).max(1) as u32;
    let (width, height) = (scaled(image.width), scaled(image.height));
    let mut rgba = Vec::with_capacity(width as usize * height as usize * 4);
    for y in 0..height {
        let sy = (u64::from(y) * u64::from(image.height) / u64::from(height)) as usize;
        for x in 0..width {
            let sx = (u64::from(x) * u64::from(image.width) / u64::from(width)) as usize;
            let at = (sy * image.width as usize + sx) * 4;
            rgba.extend_from_slice(&image.rgba[at..at + 4]);
        }
    }
    FinalImage { width, height, rgba }
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut c = 0xffff_ffffu32;
    for &b in bytes {
        c ^= u32::from(b);
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xedb8_8320 ^ (c >> 1) } else { c >> 1 };
        }
    }
    !c
}

/// PNG RGBA 8 bits, sans filtre, en blocs zlib non compressés : lisible partout, sans codec.
pub fn encode_png(image: &FinalImage) -> Vec<u8> {
    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let start = out.len();
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        let crc = crc32(&out[start..]);
        out.extend_from_slice(&crc.to_be_bytes());
    }
    let row = image.width as usize * 4;
    let mut raw = Vec::with_capacity((row + 1) * image.height as usize);
    for line in image.rgba.chunks_exact(row) {
        raw.push(0);
        raw.extend_from_slice(line);
    }
    let mut zlib = vec![0x78, 0x01];
    let blocks: Vec<&[u8]> = raw.chunks(65_535).collect();
    for (i, block) in blocks.iter().enumerate() {
        zlib.push(u8::from(i + 1 == blocks.len()));
        let len = block.len() as u16;
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&(!len).to_le_bytes());
        zlib.extend_from_slice(block);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in &raw {
        a = (a + u32::from(byte)) % 65_521;
        b = (b + a) % 65_521;
    }
    zlib.extend_from_slice(&((b << 16) | a).to_be_bytes());
    let mut header = image.width.to_be_bytes().to_vec();
    header.extend_from_slice(&image.height.to_be_bytes());
    header.extend_from_slice(&[8, 6, 0, 0, 0]);
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    chunk(&mut out, b"IHDR", &header);
    chunk(&mut out, b"IDAT", &zlib);
    chunk(&mut out, b"IEND", &[]);
    out
}

/// Le nom de la pièce : jamais le titre de la fenêtre, qui peut en dire trop.
pub fn file_name() -> &'static str {
    tr("window-capture.png", "capture-fenetre.png")
}

/// Où en est la prise.
#[derive(Debug, Clone, PartialEq)]
pub enum Stage {
    /// Le sélecteur du système est ouvert.
    Picking,
    /// Une fenêtre est choisie ; la capture attend la confirmation.
    Selected(WindowSelection),
    Capturing,
    /// L'aperçu de l'image finale : recadrer, masquer, puis ajouter.
    Preview,
    Failed(CaptureError),
    Attached,
    Closed,
}

/// Pourquoi l'ajout n'a pas lieu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttachRefusal {
    NoPreview,
    /// Fil, profil, machine ou brouillon différents de la destination confirmée.
    DestinationChanged,
    /// Limites du message (nombre, poids) : le message du compositeur.
    Limit(String),
}

impl AttachRefusal {
    pub fn message(&self) -> String {
        match self {
            Self::NoPreview => tr(
                "Nothing to add. Capture a window again or add an image manually.",
                "Rien à ajouter. Capture de nouveau une fenêtre ou ajoute une image manuellement.",
            )
            .into(),
            Self::DestinationChanged => {
                tr("The thread or its draft changed. Confirm where to add this image.", "Le fil ou son brouillon a changé. Confirme où ajouter cette image.").into()
            }
            Self::Limit(message) => message.clone(),
        }
    }
}

/// Ce qui est ajouté au brouillon de `destination` : la seule image finale, et sa miniature.
pub struct Attachment {
    pub destination: Destination,
    pub file: DraftFile,
    pub thumbnail: FinalImage,
}

/// Une prise de fenêtre, du geste à l'ajout ou à l'abandon.
pub struct CaptureFlow {
    destination: Destination,
    confirmed: bool,
    stage: Stage,
    /// La sélection système, à libérer dès qu'elle ne sert plus ([`Self::take_release`]).
    selection: Option<WindowSelection>,
    original: Option<CapturedFrame>,
    crop: Option<PixelRect>,
    masks: Vec<PixelRect>,
}

impl CaptureFlow {
    /// Le geste de l'utilisateur dans le fil `destination` ouvre le sélecteur.
    pub fn start(destination: Destination, _gesture: &UserGesture) -> Self {
        Self { destination, confirmed: true, stage: Stage::Picking, selection: None, original: None, crop: None, masks: Vec::new() }
    }

    pub fn stage(&self) -> &Stage {
        &self.stage
    }

    pub fn destination(&self) -> &Destination {
        &self.destination
    }

    pub fn crop(&self) -> Option<PixelRect> {
        self.crop
    }

    pub fn masks(&self) -> &[PixelRect] {
        &self.masks
    }

    /// Dimensions et échelle de l'original, pendant l'aperçu.
    pub fn frame_size(&self) -> Option<(u32, u32, f32)> {
        self.original.as_ref().map(|f| (f.width(), f.height(), f.scale()))
    }

    /// Réponse du sélecteur. Une sélection arrivée après abandon est seulement gardée pour être
    /// libérée.
    pub fn picked(&mut self, result: Result<WindowSelection, CaptureError>) {
        match (result, &self.stage) {
            (Ok(selection), Stage::Picking) => {
                self.selection = Some(selection.clone());
                self.stage = Stage::Selected(selection);
            }
            (Ok(selection), _) => self.selection = Some(selection),
            (Err(error), Stage::Picking) => self.stage = Stage::Failed(error),
            (Err(_), _) => {}
        }
    }

    /// L'utilisateur confirme : la fenêtre à capturer maintenant, et elle seule.
    pub fn confirm_capture(&mut self) -> Option<WindowSelection> {
        let Stage::Selected(selection) = &self.stage else { return None };
        let selection = selection.clone();
        self.stage = Stage::Capturing;
        Some(selection)
    }

    /// Le cadre rendu pour la fenêtre confirmée ; un cadre d'une autre cible est écarté.
    pub fn captured(&mut self, result: Result<CapturedFrame, CaptureError>) {
        if self.stage != Stage::Capturing {
            return;
        }
        let expected = self.selection.as_ref();
        self.stage = match result {
            Ok(frame) if expected.is_some_and(|s| s.window == frame.window() && (s.scale - frame.scale()).abs() <= 0.01) => {
                self.original = Some(frame);
                Stage::Preview
            }
            Ok(_) => Stage::Failed(CaptureError::Mismatch),
            Err(error) => Stage::Failed(error),
        };
    }

    /// Recadre (`None` : la fenêtre entière). Faux hors de l'aperçu ou hors de l'image.
    pub fn set_crop(&mut self, crop: Option<PixelRect>) -> bool {
        let Some((w, h, _)) = self.frame_size().filter(|_| self.stage == Stage::Preview) else { return false };
        match crop.map(|c| c.within((w, h))) {
            Some(None) => false,
            other => {
                self.crop = other.flatten();
                true
            }
        }
    }

    pub fn add_mask(&mut self, mask: PixelRect) -> bool {
        let Some((w, h, _)) = self.frame_size().filter(|_| self.stage == Stage::Preview) else { return false };
        let Some(mask) = mask.within((w, h)) else { return false };
        self.masks.push(mask);
        true
    }

    pub fn undo_mask(&mut self) -> bool {
        self.stage == Stage::Preview && self.masks.pop().is_some()
    }

    /// Exactement l'image qui serait jointe.
    pub fn preview(&self) -> Option<FinalImage> {
        let frame = self.original.as_ref().filter(|_| self.stage == Stage::Preview)?;
        Some(render_final(frame, self.crop, &self.masks))
    }

    pub fn needs_confirmation(&self) -> bool {
        !self.confirmed
    }

    /// Le fil affiché a changé : la destination devra être reconfirmée, même en revenant.
    pub fn session_changed(&mut self, current: &Destination) {
        if *current != self.destination {
            self.confirmed = false;
        }
    }

    pub fn confirm_destination(&mut self, current: Destination) {
        self.destination = current;
        self.confirmed = true;
    }

    /// Ajoute l'image finale au brouillon `current`, s'il est la destination confirmée ;
    /// `attached` : tailles des pièces déjà jointes. L'original est effacé à l'ajout.
    pub fn attach(&mut self, current: &Destination, attached: &[u64]) -> Result<Attachment, AttachRefusal> {
        let image = self.preview().ok_or(AttachRefusal::NoPreview)?;
        if !self.confirmed || *current != self.destination {
            return Err(AttachRefusal::DestinationChanged);
        }
        let png = encode_png(&image);
        if let Some(message) = limit_error(attached, &[png.len() as u64]) {
            return Err(AttachRefusal::Limit(message));
        }
        let thumbnail = thumbnail(&image, THUMBNAIL_SIDE);
        self.original = None;
        self.stage = Stage::Attached;
        Ok(Attachment { destination: self.destination.clone(), file: draft_file(file_name(), &png), thumbnail })
    }

    /// Ferme sans joindre : l'original est effacé, rien n'est ajouté.
    pub fn close(&mut self) {
        self.original = None;
        self.crop = None;
        self.masks.clear();
        if self.stage != Stage::Attached {
            self.stage = Stage::Closed;
        }
    }

    pub fn holds_original(&self) -> bool {
        self.original.is_some()
    }

    /// La sélection système à libérer, une fois qu'aucune capture ne l'attend plus.
    pub fn take_release(&mut self) -> Option<WindowSelection> {
        match self.stage {
            Stage::Selected(_) | Stage::Capturing => None,
            _ => self.selection.take(),
        }
    }
}

#[cfg(test)]
mod tests;
