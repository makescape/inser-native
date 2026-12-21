//! Capture d'une fenêtre consentie (US25, lot 04 « Préparer et vérifier les environnements »).
//!
//! Inser n'énumère jamais les fenêtres ni les écrans : le sélecteur du système (sous macOS,
//! `SCContentSharingPicker` limité à une fenêtre seule) désigne la fenêtre que l'utilisateur
//! consent à montrer, et seulement après un geste explicite ([`UserGesture`]). La sélection
//! rendue est éphémère et opaque ([`WindowToken`]) : son titre sert à l'affichage, jamais
//! d'identité (deux fenêtres homonymes restent distinctes).
//!
//! La capture porte sur cette seule fenêtre, au moment où l'utilisateur confirme. Refus,
//! annulation, fenêtre disparue ou cadre d'une autre cible ferment la prise : aucun bureau,
//! écran ou autre fenêtre ne la remplace ([`capture_selected`]). Le cadre reçu
//! ([`CapturedFrame`]) est en pixels RGBA bornés, reste en mémoire et s'efface à sa libération :
//! rien d'original n'est écrit sur le disque.
//!
//! Le pilote de tests d'Inser (`e2e/`) reste indépendant de ce parcours ; la doublure
//! [`synthetic`] ne sert qu'aux tests et au mode `automation` avec harness simulé.

#[cfg(target_os = "macos")]
pub mod native;
#[cfg(any(test, feature = "automation"))]
pub mod synthetic;

use futures::future::BoxFuture;
use zeroize::Zeroize as _;

use crate::i18n::tr;

/// Plus grand côté accepté, en pixels.
pub const MAX_SIDE: u32 = 8192;
/// Au plus 4096 × 4096 pixels (64 Mio en RGBA) : au-delà, le cadre est refusé, jamais réduit.
pub const MAX_PIXELS: u64 = 4096 * 4096;
/// Facteurs d'échelle admis (pixels par point).
pub const SCALES: std::ops::RangeInclusive<f32> = 1.0..=4.0;

/// Une fenêtre choisie dans le sélecteur du système, connue de lui seul. Valable jusqu'à
/// [`WindowPicker::release`] ; elle ne désigne jamais « la fenêtre de même titre ».
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WindowToken(u64);

impl WindowToken {
    pub const fn from_raw(raw: u64) -> Self {
        Self(raw)
    }

    pub const fn raw(self) -> u64 {
        self.0
    }
}

/// Preuve qu'un geste de l'utilisateur (clic, raccourci) ouvre le sélecteur. À construire
/// uniquement dans le gestionnaire de ce geste : jamais à la relance, ni en arrière-plan.
#[derive(Debug)]
pub struct UserGesture(());

impl UserGesture {
    pub fn explicit() -> Self {
        Self(())
    }
}

/// Ce que le sélecteur du système a rendu.
#[derive(Debug, Clone, PartialEq)]
pub struct WindowSelection {
    pub window: WindowToken,
    /// Titre montré par le système, pour l'affichage seulement (peut être vide).
    pub title: String,
    /// Pixels par point de l'écran de la fenêtre.
    pub scale: f32,
}

/// Pourquoi la prise s'arrête. Aucun cas n'élargit la capture ; l'ajout manuel reste possible.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureError {
    /// L'utilisateur a fermé le sélecteur.
    Cancelled,
    /// Le système refuse la capture (permission absente ou retirée).
    PermissionDenied,
    /// La fenêtre choisie n'existe plus, ou la sélection a été libérée.
    TargetGone,
    /// Le système a rendu autre chose qu'une fenêtre seule (écran, application, plusieurs).
    NotAWindow,
    /// Le cadre ne vient pas de la fenêtre choisie ou ne correspond pas à son échelle.
    Mismatch,
    /// Dimensions, échelle ou taille de tampon invalides.
    InvalidFrame,
    /// Pas de sélecteur système sur cette machine ou dans cette version.
    Unavailable,
    /// Une autre sélection est déjà ouverte.
    Busy,
}

impl CaptureError {
    pub fn message(&self) -> &'static str {
        match self {
            Self::Cancelled => tr("Window selection cancelled. Nothing was captured.", "Sélection de fenêtre annulée. Rien n’a été capturé."),
            Self::PermissionDenied => tr(
                "Screen capture isn’t allowed for Inser. Nothing was captured. You can still add an image manually.",
                "La capture d’écran n’est pas autorisée pour Inser. Rien n’a été capturé. Tu peux encore ajouter une image manuellement.",
            ),
            Self::TargetGone => tr(
                "The chosen window is no longer available. Nothing else was captured. You can still add an image manually.",
                "La fenêtre choisie n’est plus disponible. Rien d’autre n’a été capturé. Tu peux encore ajouter une image manuellement.",
            ),
            Self::NotAWindow => tr(
                "Choose a single window. Screens and applications aren’t captured.",
                "Choisis une seule fenêtre. Les écrans et applications ne sont pas capturés.",
            ),
            Self::Mismatch => tr(
                "The image didn’t come from the chosen window. It was discarded.",
                "L’image ne provenait pas de la fenêtre choisie. Elle a été écartée.",
            ),
            Self::InvalidFrame => tr(
                "The captured image is too large or unreadable. It was discarded.",
                "L’image capturée est trop grande ou illisible. Elle a été écartée.",
            ),
            Self::Unavailable => tr(
                "Window capture isn’t available here. You can still add an image manually.",
                "La capture de fenêtre n’est pas disponible ici. Tu peux encore ajouter une image manuellement.",
            ),
            Self::Busy => tr("A window selection is already open.", "Une sélection de fenêtre est déjà ouverte."),
        }
    }
}

/// Les pixels d'une seule fenêtre, en RGBA 8 bits, lignes contiguës. Effacés à la libération.
pub struct CapturedFrame {
    window: WindowToken,
    width: u32,
    height: u32,
    scale: f32,
    rgba: Vec<u8>,
}

impl std::fmt::Debug for CapturedFrame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Jamais les pixels : ils peuvent contenir ce que l'utilisateur va masquer.
        f.debug_struct("CapturedFrame").field("window", &self.window).field("width", &self.width).field("height", &self.height).field("scale", &self.scale).finish()
    }
}

impl CapturedFrame {
    /// Vérifie dimensions, échelle et taille du tampon ; sinon le tampon est effacé.
    pub fn new(window: WindowToken, width: u32, height: u32, scale: f32, mut rgba: Vec<u8>) -> Result<Self, CaptureError> {
        let pixels = u64::from(width) * u64::from(height);
        let fits = width > 0 && height > 0 && width <= MAX_SIDE && height <= MAX_SIDE && pixels <= MAX_PIXELS;
        if !fits || !scale.is_finite() || !SCALES.contains(&scale) || rgba.len() as u64 != pixels * 4 {
            rgba.zeroize();
            return Err(CaptureError::InvalidFrame);
        }
        Ok(Self { window, width, height, scale, rgba })
    }

    pub fn window(&self) -> WindowToken {
        self.window
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn scale(&self) -> f32 {
        self.scale
    }

    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }
}

impl Drop for CapturedFrame {
    fn drop(&mut self) {
        self.rgba.zeroize();
    }
}

pub type Picked = BoxFuture<'static, Result<WindowSelection, CaptureError>>;
pub type Captured = BoxFuture<'static, Result<CapturedFrame, CaptureError>>;

/// Le sélecteur de fenêtre du système et la capture de la fenêtre qu'il a rendue.
pub trait WindowPicker: Send + Sync {
    /// Ouvre le sélecteur système, limité à une fenêtre seule. Annulation ou refus : erreur.
    fn pick(&self, gesture: UserGesture) -> Picked;
    /// Capture la seule fenêtre de `selection`, telle qu'elle est maintenant.
    fn capture(&self, selection: &WindowSelection) -> Captured;
    /// Oublie la sélection : toute capture ultérieure est refusée (`TargetGone`).
    fn release(&self, selection: &WindowSelection);
}

/// Capture la fenêtre de `selection` et refuse tout cadre d'une autre cible ou d'une autre
/// échelle : pas de capture de secours, la sélection n'est jamais élargie.
pub async fn capture_selected(picker: &dyn WindowPicker, selection: &WindowSelection) -> Result<CapturedFrame, CaptureError> {
    let frame = picker.capture(selection).await?;
    if frame.window != selection.window || (frame.scale - selection.scale).abs() > 0.01 {
        return Err(CaptureError::Mismatch);
    }
    Ok(frame)
}

#[cfg(test)]
mod tests {
    use super::synthetic::{SyntheticChoice, SyntheticPicker, SyntheticWindow};
    use super::*;
    use crate::i18n::{Language, with_language};

    fn solid(width: u32, height: u32, color: [u8; 4]) -> Vec<u8> {
        color.repeat((width * height) as usize)
    }

    fn twins() -> SyntheticPicker {
        // Deux fenêtres « Rapport », sur deux écrans, d'échelles et de repères différents.
        SyntheticPicker::new(vec![
            SyntheticWindow::new("Rapport", 1, 1.0, 4, 3, solid(4, 3, [255, 0, 0, 255])),
            SyntheticWindow::new("Rapport", 2, 2.0, 8, 6, solid(8, 6, [0, 0, 255, 255])),
        ])
    }

    #[test]
    fn us25_un_cadre_invalide_est_refuse() {
        let w = WindowToken::from_raw(1);
        assert!(CapturedFrame::new(w, 2, 2, 1.0, vec![0; 16]).is_ok());
        for (width, height, scale, len) in [(2, 2, 1.0, 15), (0, 2, 1.0, 0), (2, 2, 0.5, 16), (2, 2, f32::NAN, 16), (2, 2, 5.0, 16), (MAX_SIDE + 1, 1, 1.0, (MAX_SIDE as usize + 1) * 4)] {
            assert_eq!(CapturedFrame::new(w, width, height, scale, vec![0; len]).err(), Some(CaptureError::InvalidFrame), "{width}×{height} @{scale}");
        }
        assert_eq!(CapturedFrame::new(w, 4097, 4096, 1.0, Vec::new()).err(), Some(CaptureError::InvalidFrame));
        let frame = CapturedFrame::new(w, 1, 1, 2.0, vec![9, 9, 9, 9]).unwrap();
        assert!(!format!("{frame:?}").contains('9'), "les pixels ne sont jamais journalisés");
    }

    #[tokio::test]
    async fn us25_deux_fenetres_homonymes_restent_distinctes() {
        let picker = twins();
        picker.choose(SyntheticChoice::Window(1));
        let chosen = picker.pick(UserGesture::explicit()).await.unwrap();
        assert_eq!((chosen.title.as_str(), chosen.scale), ("Rapport", 2.0));
        let frame = capture_selected(&picker, &chosen).await.unwrap();
        assert_eq!((frame.width(), frame.height(), frame.window()), (8, 6, chosen.window));
        assert!(frame.rgba().chunks(4).all(|p| p == [0, 0, 255, 255]), "seule la seconde fenêtre");
        assert_eq!((picker.picks(), picker.captures()), (1, 1));
    }

    #[tokio::test]
    async fn us25_refus_annulation_et_disparition_ne_capturent_rien() {
        let picker = twins();
        for (choice, error) in [
            (SyntheticChoice::Cancel, CaptureError::Cancelled),
            (SyntheticChoice::Deny, CaptureError::PermissionDenied),
            (SyntheticChoice::Display, CaptureError::NotAWindow),
        ] {
            picker.choose(choice);
            assert_eq!(picker.pick(UserGesture::explicit()).await.err(), Some(error));
        }
        // Choisie puis fermée avant la confirmation : aucune autre fenêtre ne la remplace.
        picker.choose(SyntheticChoice::Window(1));
        let chosen = picker.pick(UserGesture::explicit()).await.unwrap();
        picker.close(1);
        assert_eq!(capture_selected(&picker, &chosen).await.err(), Some(CaptureError::TargetGone));
        // Permission retirée entre sélection et capture.
        picker.choose(SyntheticChoice::Window(0));
        let first = picker.pick(UserGesture::explicit()).await.unwrap();
        picker.deny_permission();
        assert_eq!(capture_selected(&picker, &first).await.err(), Some(CaptureError::PermissionDenied));
        assert_eq!(picker.captures(), 0, "zéro capture de secours");
    }

    #[tokio::test]
    async fn us25_une_selection_liberee_ou_un_cadre_etranger_est_refuse() {
        let picker = twins();
        picker.choose(SyntheticChoice::Window(0));
        let chosen = picker.pick(UserGesture::explicit()).await.unwrap();
        picker.release(&chosen);
        assert_eq!(capture_selected(&picker, &chosen).await.err(), Some(CaptureError::TargetGone));
        assert_eq!(picker.live_selections(), 0);
        // Un sélecteur fautif qui rendrait l'autre fenêtre : écarté.
        picker.choose(SyntheticChoice::Window(0));
        let chosen = picker.pick(UserGesture::explicit()).await.unwrap();
        picker.substitute_next(1);
        assert_eq!(capture_selected(&picker, &chosen).await.err(), Some(CaptureError::Mismatch));
    }

    #[test]
    fn us25_messages_en_anglais_et_en_francais() {
        assert!(CaptureError::TargetGone.message().contains("add an image manually"));
        with_language(Language::French, || {
            assert!(CaptureError::PermissionDenied.message().contains("ajouter une image manuellement"));
            assert!(CaptureError::NotAWindow.message().starts_with("Choisis une seule fenêtre"));
        });
    }
}
