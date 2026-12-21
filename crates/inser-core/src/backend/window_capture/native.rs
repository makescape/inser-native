//! Le sélecteur système de macOS (`SCContentSharingPicker`, fenêtre seule) et la capture
//! `SCScreenshotManager` de la fenêtre choisie, par un pont C écrit en Swift
//! (`ScreenCaptureKitPicker.swift`, à côté). L'application, qui compile et lie ce pont,
//! fournit ses fonctions ([`NativeBridge`]) ; sans pont, la capture est indisponible et l'ajout
//! manuel reste proposé.
//!
//! Contrat du pont : chaque appel rappelle `done` exactement une fois, depuis n'importe quel
//! fil ; les octets passés à `done` ne sont lus que pendant le rappel (ils sont copiés ici).

use std::ffi::c_void;

use futures::channel::oneshot;

use super::{CaptureError, CapturedFrame, UserGesture, WindowPicker, WindowSelection, WindowToken};

/// Codes d'état du pont.
pub const OK: i32 = 0;
pub const CANCELLED: i32 = 1;
pub const DENIED: i32 = 2;
pub const GONE: i32 = 3;
pub const NOT_A_WINDOW: i32 = 4;
pub const UNAVAILABLE: i32 = 5;
pub const BUSY: i32 = 6;

/// `done(ctx, status, selection, scale)`.
pub type PickDone = extern "C" fn(ctx: *mut c_void, status: i32, selection: u64, scale: f64);
/// `done(ctx, status, rgba, len, width, height, scale)` : RGBA 8 bits, lignes contiguës.
pub type CaptureDone = extern "C" fn(ctx: *mut c_void, status: i32, rgba: *const u8, len: usize, width: u32, height: u32, scale: f64);

/// Les fonctions du pont Swift.
#[derive(Clone, Copy)]
pub struct NativeBridge {
    pub pick: unsafe extern "C" fn(ctx: *mut c_void, done: PickDone),
    pub capture: unsafe extern "C" fn(selection: u64, ctx: *mut c_void, done: CaptureDone),
    pub release: unsafe extern "C" fn(selection: u64),
}

pub struct NativePicker(NativeBridge);

impl NativePicker {
    /// # Safety
    /// Les fonctions de `bridge` respectent le contrat du module (un seul rappel par appel,
    /// tampon valable pendant le rappel).
    pub unsafe fn new(bridge: NativeBridge) -> Self {
        Self(bridge)
    }
}

fn error_of(status: i32) -> CaptureError {
    match status {
        CANCELLED => CaptureError::Cancelled,
        DENIED => CaptureError::PermissionDenied,
        GONE => CaptureError::TargetGone,
        NOT_A_WINDOW => CaptureError::NotAWindow,
        UNAVAILABLE => CaptureError::Unavailable,
        BUSY => CaptureError::Busy,
        _ => CaptureError::InvalidFrame,
    }
}

// Le dialogue peut disparaître entre le choix système et la prochaine
// lecture de la tâche. Dans ce cas personne d'autre ne détient la sélection.
struct PendingSelection {
    value: Option<WindowSelection>,
    release: unsafe extern "C" fn(u64),
}

impl Drop for PendingSelection {
    fn drop(&mut self) {
        if let Some(selected) = self.value.take() {
            // SAFETY : jeton reçu du pont et jamais remis à la vue.
            unsafe { (self.release)(selected.window.raw()) };
        }
    }
}

type Picked = Result<PendingSelection, CaptureError>;
type PickContext = (oneshot::Sender<Picked>, unsafe extern "C" fn(u64));
type Captured = Result<CapturedFrame, CaptureError>;

extern "C" fn pick_done(ctx: *mut c_void, status: i32, selection: u64, scale: f64) {
    // SAFETY : `ctx` vient de `Box::into_raw` dans `pick`, rendu une seule fois.
    let (tx, release) = *unsafe { Box::from_raw(ctx.cast::<PickContext>()) };
    let result = match status {
        OK if selection != 0 => Ok(PendingSelection {
            value: Some(WindowSelection { window: WindowToken::from_raw(selection), title: String::new(), scale: scale as f32 }),
            release,
        }),
        other => Err(error_of(other)),
    };
    let _ = tx.send(result);
}

extern "C" fn capture_done(ctx: *mut c_void, status: i32, rgba: *const u8, len: usize, width: u32, height: u32, scale: f64) {
    // SAFETY : `ctx` vient de `Box::into_raw` dans `capture`, rendu une seule fois.
    let tx = unsafe { Box::from_raw(ctx.cast::<(u64, oneshot::Sender<Captured>)>()) };
    let (selection, tx) = *tx;
    let result = match status {
        OK if !rgba.is_null()
            && (1..=super::MAX_SIDE).contains(&width)
            && (1..=super::MAX_SIDE).contains(&height)
            && u64::from(width) * u64::from(height) <= super::MAX_PIXELS
            && len == width as usize * height as usize * 4 => {
            // SAFETY : le pont garantit `len` octets lisibles pendant le rappel.
            let bytes = unsafe { std::slice::from_raw_parts(rgba, len) }.to_vec();
            CapturedFrame::new(WindowToken::from_raw(selection), width, height, scale as f32, bytes)
        }
        OK => Err(CaptureError::InvalidFrame),
        other => Err(error_of(other)),
    };
    let _ = tx.send(result);
}

impl WindowPicker for NativePicker {
    fn pick(&self, _gesture: UserGesture) -> super::Picked {
        let (tx, rx) = oneshot::channel::<Picked>();
        let ctx = Box::into_raw(Box::new((tx, self.0.release))).cast::<c_void>();
        // SAFETY : contrat de `NativePicker::new`.
        unsafe { (self.0.pick)(ctx, pick_done) };
        Box::pin(async move {
            let mut selected = rx.await.map_err(|_| CaptureError::Cancelled)??;
            selected.value.take().ok_or(CaptureError::Cancelled)
        })
    }

    fn capture(&self, selection: &WindowSelection) -> super::Captured {
        let raw = selection.window.raw();
        let (tx, rx) = oneshot::channel::<Captured>();
        let ctx = Box::into_raw(Box::new((raw, tx))).cast::<c_void>();
        // SAFETY : contrat de `NativePicker::new`.
        unsafe { (self.0.capture)(raw, ctx, capture_done) };
        Box::pin(async move { rx.await.unwrap_or(Err(CaptureError::TargetGone)) })
    }

    fn release(&self, selection: &WindowSelection) {
        // SAFETY : contrat de `NativePicker::new`.
        unsafe { (self.0.release)(selection.window.raw()) };
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;
    use crate::backend::window_capture::capture_selected;

    // Un faux pont, sans système de fenêtres : la fenêtre 7 est vivante, 8 a disparu.
    static RELEASED: AtomicU64 = AtomicU64::new(0);
    static PIXELS: [u8; 16] = [1, 2, 3, 255, 4, 5, 6, 255, 7, 8, 9, 255, 10, 11, 12, 255];

    unsafe extern "C" fn pick(ctx: *mut c_void, done: PickDone) {
        done(ctx, OK, 7, 2.0);
    }
    unsafe extern "C" fn pick_cancelled(ctx: *mut c_void, done: PickDone) {
        done(ctx, CANCELLED, 0, 0.0);
    }
    unsafe extern "C" fn capture(selection: u64, ctx: *mut c_void, done: CaptureDone) {
        match selection {
            7 => done(ctx, OK, PIXELS.as_ptr(), 16, 2, 2, 2.0),
            9 => done(ctx, OK, PIXELS.as_ptr(), 12, 2, 2, 2.0),
            _ => done(ctx, GONE, std::ptr::null(), 0, 0, 0, 0.0),
        }
    }
    unsafe extern "C" fn release(selection: u64) {
        RELEASED.store(selection, Ordering::SeqCst);
    }

    #[tokio::test]
    async fn us25_le_pont_natif_rend_la_seule_fenetre_choisie() {
        let picker = unsafe { NativePicker::new(NativeBridge { pick, capture, release }) };
        let chosen = picker.pick(UserGesture::explicit()).await.unwrap();
        assert_eq!((chosen.window.raw(), chosen.scale), (7, 2.0));
        let frame = capture_selected(&picker, &chosen).await.unwrap();
        assert_eq!((frame.width(), frame.height(), frame.rgba()), (2, 2, &PIXELS[..]));
        picker.release(&chosen);
        assert_eq!(RELEASED.load(Ordering::SeqCst), 7);
        let gone = WindowSelection { window: WindowToken::from_raw(8), ..chosen.clone() };
        assert_eq!(capture_selected(&picker, &gone).await.err(), Some(CaptureError::TargetGone));
        let short = WindowSelection { window: WindowToken::from_raw(9), ..chosen };
        assert_eq!(capture_selected(&picker, &short).await.err(), Some(CaptureError::InvalidFrame));
        let cancelled = unsafe { NativePicker::new(NativeBridge { pick: pick_cancelled, capture, release }) };
        assert_eq!(cancelled.pick(UserGesture::explicit()).await.err(), Some(CaptureError::Cancelled));
    }

    #[tokio::test]
    async fn us25_fenetre_abandonnee_avant_lecture_du_resultat_est_liberee() {
        static ABANDONED: AtomicU64 = AtomicU64::new(0);
        unsafe extern "C" fn count_release(selection: u64) {
            ABANDONED.fetch_add(selection, Ordering::SeqCst);
        }
        let picker = unsafe { NativePicker::new(NativeBridge { pick, capture, release: count_release }) };
        drop(picker.pick(UserGesture::explicit()));
        assert_eq!(ABANDONED.load(Ordering::SeqCst), 7);
    }
}
