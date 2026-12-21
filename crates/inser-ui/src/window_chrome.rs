//! Contrôles et déplacement des barres de titre des fenêtres d'inser.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::{
    AnyElement, Div, InteractiveElement, IntoElement, MouseButton, ParentElement, Stateful, StatefulInteractiveElement,
    Styled, Window, WindowControlArea, div, px,
};
use inser_core::i18n::tr;

use crate::primitives::{IconButton, Lucide};

const MACOS: bool = cfg!(target_os = "macos");

/// Les boutons de la fenêtre sont ceux du système, à gauche. Le template Studio peut alors
/// ranger la barre de titre au-dessus de la barre latérale. Ailleurs, ils occupent la droite de
/// la barre et elle garde sa ligne.
pub const NATIVE_CONTROLS: bool = MACOS;

/// Marge gauche totale. En plein écran, macOS retire ses feux.
pub fn left_padding(window: &Window) -> f32 {
    if MACOS && !window.is_fullscreen() { 80.0 } else { 6.0 }
}

/// Le mouvement consomme la prise, mais le double-clic arrive après le relâchement.
#[derive(Default)]
struct Press {
    grab: Cell<bool>,
    hit: Cell<bool>,
}

impl Press {
    fn begin(&self, free: bool) {
        self.grab.set(free);
        self.hit.set(free);
    }

    fn take_move(&self, button: Option<MouseButton>) -> bool {
        self.grab.replace(false) && button == Some(MouseButton::Left)
    }
}

/// Windows prend en charge la zone système. Sous macOS, la barre lance elle-même
/// le déplacement et confie le double-clic au réglage système (agrandir, réduire).
/// Les contrôles enfants gardent leur appui via [`crate::primitives::holds_press`].
pub fn drag_region(id: &'static str) -> Stateful<Div> {
    let region = div().h_full().min_w(px(48.0)).flex_1().window_control_area(WindowControlArea::Drag);
    if !MACOS {
        return region.id(id);
    }

    let press = Rc::new(Press::default());
    let (frame, down, outside, up, motion) = (press.clone(), press.clone(), press.clone(), press.clone(), press.clone());
    region
        .on_children_prepainted(move |_, window, _| {
            // Un rendu entre l'appui et le mouvement doit conserver le geste dans cette
            // fenêtre et cette zone, sans partager l'état entre fenêtres.
            window.with_global_id("title-press".into(), |key, window| {
                window.with_element_state(key, |previous: Option<Rc<Press>>, _| {
                    if let Some(previous) = previous {
                        frame.grab.set(previous.grab.get());
                        frame.hit.set(previous.hit.get());
                    }
                    ((), frame.clone())
                });
            });
        })
        .id(id)
        .on_mouse_down(MouseButton::Left, move |_, window, _| down.begin(!window.default_prevented()))
        .on_mouse_down_out(move |_, _, _| outside.begin(false))
        .on_mouse_up(MouseButton::Left, move |_, _, _| up.grab.set(false))
        .on_mouse_move(move |event, window, _| {
            if motion.take_move(event.pressed_button) {
                window.start_window_move();
            }
        })
        .on_click(move |event, window, _| {
            if press.hit.replace(false) && event.click_count() == 2 {
                window.titlebar_double_click();
            }
        })
}

/// Les boutons arrondis gardent leur zone système pour le clic et l'ancrage Windows.
/// Sous macOS les feux du système les remplacent.
pub fn controls() -> Option<AnyElement> {
    if MACOS {
        return None;
    }
    let control = |id: &'static str, icon: Lucide, size: f32, label: &'static str, area: WindowControlArea| {
        div().window_control_area(area).child(IconButton::new(id, icon, label).on_chrome().width(36.0).icon_size(size))
    };
    let controls = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(2.0))
        .child(control("win-min", Lucide::Minus, 15.0, tr("Minimize", "Réduire"), WindowControlArea::Min))
        .child(control("win-max", Lucide::Square, 12.0, tr("Maximize", "Agrandir"), WindowControlArea::Max))
        .child(
            div().window_control_area(WindowControlArea::Close).child(
                IconButton::new("win-close", Lucide::X, tr("Close", "Fermer"))
                    .on_chrome()
                    .width(36.0)
                    .icon_size(16.0)
                    .danger(),
            ),
        );
    Some(controls.into_any_element())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_control_press_neither_drags_nor_zooms() {
        let press = Press::default();
        press.begin(true);
        press.begin(false);
        assert!(!press.take_move(Some(MouseButton::Left)));
        assert!(!press.hit.get());
    }

    #[test]
    fn only_the_first_move_while_held_starts_a_drag() {
        let press = Press::default();
        press.begin(true);
        assert!(press.take_move(Some(MouseButton::Left)));
        assert!(!press.take_move(Some(MouseButton::Left)));
        press.begin(true);
        assert!(!press.take_move(None));
        assert!(!press.take_move(Some(MouseButton::Left)));
        assert!(press.hit.get());
    }
}
