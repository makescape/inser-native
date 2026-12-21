//! Le sélecteur reste inactif jusqu'au clic dans le menu des pièces jointes.
//! Le pilote de recette ne voit que des images synthétiques, sur demande explicite.

use gpui_kit::App;
use inser_agents_ui::thread::images::capture::set_window_picker;
use std::sync::Arc;

pub fn init(cx: &mut App) {
    if std::env::var("INSER_HARNESS").as_deref() == Ok("mock") {
        #[cfg(feature = "automation")]
        synthetic(cx);
        return;
    }
    #[cfg(inser_mac_picker)]
    if std::env::var_os("MCP_APP_DESKTOP_BRIDGE_PORT").is_none() {
        native(cx);
    }
}

#[cfg(inser_mac_picker)]
fn native(cx: &mut App) {
    use inser_core::backend::window_capture::native::{
        CaptureDone, NativeBridge, NativePicker, PickDone,
    };
    use std::ffi::c_void;

    unsafe extern "C" {
        fn inser_wc_available() -> bool;
        fn inser_wc_pick(ctx: *mut c_void, done: PickDone);
        fn inser_wc_capture(selection: u64, ctx: *mut c_void, done: CaptureDone);
        fn inser_wc_release(selection: u64);
    }
    // SAFETY : pont ScreenCaptureKitPicker.swift compilé avec le binaire.
    // L'interrogation de version n'ouvre ni sélecteur ni capture.
    if !unsafe { inser_wc_available() } {
        return;
    }
    let bridge = NativeBridge {
        pick: inser_wc_pick,
        capture: inser_wc_capture,
        release: inser_wc_release,
    };
    // SAFETY : chaque appel de ce pont restitue le contexte une fois, les
    // pixels restent lisibles durant le rappel et le filtre jusqu'au release.
    let picker = unsafe { NativePicker::new(bridge) };
    set_window_picker(Some(Arc::new(picker)), cx);
}

#[cfg(feature = "automation")]
fn synthetic(cx: &mut App) {
    use inser_core::backend::window_capture::synthetic::{
        SyntheticChoice as Choice, SyntheticPicker, SyntheticWindow,
    };
    let Ok(scenario) = std::env::var("INSER_MOCK_WINDOW_PICKER") else {
        return;
    };
    let mut image = Vec::with_capacity(640 * 400 * 4);
    for y in 0..400 {
        for x in 0..640 {
            let rgba = match (x, y) {
                (_, 0..36) => [23, 55, 74, 255],
                (40..270, 75..90) => [55, 80, 105, 255],
                (440..600, 68..104) => [214, 125, 45, 255],
                (40..600, 350..352) => [130, 165, 187, 255],
                (40..600, 135..350)
                    if (x - 40) % 80 < 61
                        && y > 350 - [65, 103, 76, 158, 134, 181, 210][(x - 40) / 80] =>
                {
                    [23, 146, 132, 255]
                }
                _ => [240, 245, 249, 255],
            };
            image.extend_from_slice(&rgba);
        }
    }
    let picker = SyntheticPicker::new(vec![
        SyntheticWindow::new(
            "Rapport",
            1,
            1.0,
            320,
            200,
            [187, 38, 45, 255].repeat(320 * 200),
        ),
        SyntheticWindow::new("Rapport", 2, 2.0, 640, 400, image),
    ]);
    match scenario.as_str() {
        "preuve" => (),
        "annulation" => picker.choose(Choice::Cancel),
        "refus" => picker.choose(Choice::Deny),
        "changement" => picker.substitute_next(0),
        _ => return,
    }
    for _ in 0..3 {
        picker.choose(Choice::Window(1));
    }
    set_window_picker(Some(Arc::new(picker)), cx);
}
