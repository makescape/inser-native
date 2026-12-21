//! Poignée de largeur d'un panneau du mode Agents (`ResizeHandle.tsx`, AC-1.4) : l'interstice de
//! 6 px entre deux panneaux, comme celle du panneau latéral du mode Editor. Glisser, double-clic
//! (largeur par défaut), flèches au clavier (16 px, Maj : 64 px), Origine / Fin (bornes),
//! Entrée (largeur par défaut). En option : un retour au défaut propre au panneau (`on_reset`) et
//! le repli quand on glisse nettement sous le minimum (`collapsible`).

use std::rc::Rc;

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::{
    App, AppContext as _, DragMoveEvent, ElementId, Empty, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, ParentElement, Pixels, RenderOnce, SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};
use inser_core::tr_format;
use inser_ui::TokensExt;

/// Pas des flèches, en px.
pub const STEP: f32 = 16.0;

/// Côté du panneau redimensionné : `Left`, la poignée est à sa droite ; `Right`, à sa gauche.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

impl Side {
    /// Vers la droite, la barre latérale s'élargit et le panneau de contexte rétrécit.
    pub fn sign(self) -> f32 {
        match self {
            Side::Left => 1.0,
            Side::Right => -1.0,
        }
    }
}

/// Largeur après une touche (`None` : touche sans effet).
pub fn key_width(key: &str, shift: bool, side: Side, value: f32, min: f32, max: f32, initial: f32) -> Option<f32> {
    let step = if shift { STEP * 4.0 } else { STEP };
    let next = match key {
        "right" => value + side.sign() * step,
        "left" => value - side.sign() * step,
        "home" => min,
        "end" => max,
        "enter" => initial,
        _ => return None,
    };
    Some(next.clamp(min, max))
}

/// Part du minimum sous laquelle un glissement replie un panneau repliable : la moitié. Le
/// pointeur doit dépasser le bord minimal d'une demi-largeur minimale (160 px pour le panneau de
/// contexte) : un geste voulu, pas le léger dépassement de qui cherche la largeur minimale.
pub const COLLAPSE_RATIO: f32 = 0.5;

/// Largeur que demande le pointeur pendant un glissement, avant les bornes : `origin` = abscisse
/// du pointeur au départ − signe × largeur.
pub fn drag_raw(side: Side, origin: f32, x: f32) -> f32 {
    side.sign() * (x - origin)
}

/// Largeur pendant un glissement, bornée.
pub fn drag_width(side: Side, origin: f32, x: f32, min: f32, max: f32) -> f32 {
    drag_raw(side, origin, x).clamp(min, max)
}

/// Un glissement qui demande `raw` replie-t-il un panneau de largeur minimale `min` ?
pub fn collapses(raw: f32, min: f32) -> bool {
    raw < min * COLLAPSE_RATIO
}

/// Le glissement en cours (type du drag GPUI).
#[derive(Clone)]
struct ResizeDrag {
    id: ElementId,
}

type OnChange = Rc<dyn Fn(f32, &mut Window, &mut App)>;
type OnResizing = Rc<dyn Fn(bool, &mut Window, &mut App)>;
type OnAction = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct ResizeHandle {
    id: ElementId,
    label: SharedString,
    side: Side,
    value: f32,
    min: f32,
    max: f32,
    initial: f32,
    focus: Option<FocusHandle>,
    on_change: OnChange,
    on_resizing: Option<OnResizing>,
    on_reset: Option<OnAction>,
    on_collapse: Option<OnAction>,
}

impl ResizeHandle {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        side: Side,
        value: f32,
        min: f32,
        max: f32,
        initial: f32,
        on_change: impl Fn(f32, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            side,
            value,
            min,
            max,
            initial,
            focus: None,
            on_change: Rc::new(on_change),
            on_resizing: None,
            on_reset: None,
            on_collapse: None,
        }
    }

    /// Double-clic et Entrée appellent `f` au lieu de poser `initial` : le panneau revient à un
    /// défaut qu'il calcule lui-même (et qui n'est pas une largeur choisie).
    pub fn on_reset(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_reset = Some(Rc::new(f));
        self
    }

    /// Glisser sous `min × COLLAPSE_RATIO` appelle `f` (replier le panneau), une fois par
    /// glissement ; la suite du glissement ne change plus la largeur.
    pub fn collapsible(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_collapse = Some(Rc::new(f));
        self
    }

    /// Glissement en cours : les transitions de largeur sont coupées pendant ce temps.
    pub fn on_resizing(mut self, f: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_resizing = Some(Rc::new(f));
        self
    }

    /// Le focus de la poignée (pour le clavier), gardé par la vue propriétaire.
    pub fn track_focus(mut self, focus: &FocusHandle) -> Self {
        self.focus = Some(focus.clone());
        self
    }
}

impl RenderOnce for ResizeHandle {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = *cx.tokens();
        let Self { id, label, side, value, min, max, initial, focus, on_change, on_resizing, on_reset, on_collapse } =
            self;
        let focus = focus.unwrap_or_else(|| window.use_keyed_state(id.clone(), cx, |_, cx| cx.focus_handle()).read(cx).clone());
        let hovered = window.use_keyed_state(ElementId::Name(format!("{id:?}-hover").into()), cx, |_, _| false);
        let start = window.use_keyed_state(ElementId::Name(format!("{id:?}-start").into()), cx, |_, _| 0.0f32);
        // Le glissement en cours a déjà replié le panneau.
        let collapsed = window.use_keyed_state(ElementId::Name(format!("{id:?}-collapsed").into()), cx, |_, _| false);
        let dragging = cx.has_active_drag();
        let tip = SharedString::from(tr_format!("{label} (double-click to reset width)", "{label} (double-clic : largeur par défaut)"));
        let drag_id = id.clone();
        let (on_move, on_dbl, on_key) = (on_change.clone(), on_change.clone(), on_change);
        let resizing_start = on_resizing.clone();
        let resizing_end = on_resizing;
        let reset_key = on_reset.clone();
        let lit = *hovered.read(cx) || (dragging && focus.is_focused(window));
        div()
            .id(id.clone())
            .test_support()
            // Un séparateur réglable : sa largeur courante et ses bornes sont sa valeur.
            .role(gpui_kit::Role::Splitter)
            .aria_label(label)
            .aria_numeric_value(f64::from(value))
            .aria_min_numeric_value(f64::from(min))
            .aria_max_numeric_value(f64::from(max))
            .track_focus(&focus.clone().tab_stop(true))
            .flex()
            .flex_none()
            .w(px(6.0))
            .h_full()
            .justify_center()
            .cursor_col_resize()
            .on_hover({
                let hovered = hovered.clone();
                move |h, _, cx| hovered.update(cx, |v, cx| {
                    *v = *h;
                    cx.notify();
                })
            })
            .tooltip(move |window, cx| inser_ui::primitives::tooltip(tip.clone(), window, cx))
            .on_mouse_down(MouseButton::Left, {
                let focus = focus.clone();
                let start = start.clone();
                let collapsed = collapsed.clone();
                move |e, window, cx| {
                    window.focus(&focus, cx);
                    // Le départ : l'abscisse du pointeur moins la largeur courante.
                    let origin = f32::from(e.position.x) - side.sign() * value;
                    start.update(cx, |s, _| *s = origin);
                    collapsed.update(cx, |c, _| *c = false);
                }
            })
            .on_drag(ResizeDrag { id: drag_id }, move |_, _, window, cx| {
                if let Some(f) = &resizing_start {
                    f(true, window, cx);
                }
                cx.new(|_| DragGhost)
            })
            .on_drag_move::<ResizeDrag>({
                let start = start.clone();
                move |e: &DragMoveEvent<ResizeDrag>, window, cx| {
                    if e.drag(cx).id != id {
                        return;
                    }
                    if *collapsed.read(cx) {
                        return;
                    }
                    let raw = drag_raw(side, *start.read(cx), f32::from(e.event.position.x));
                    if let Some(f) = &on_collapse
                        && collapses(raw, min)
                    {
                        collapsed.update(cx, |c, _| *c = true);
                        f(window, cx);
                        return;
                    }
                    on_move(raw.clamp(min, max), window, cx);
                }
            })
            .on_drop::<ResizeDrag>(move |_, window, cx| {
                if let Some(f) = &resizing_end {
                    f(false, window, cx);
                }
            })
            .on_click(move |e, window, cx| {
                if e.click_count() == 2 {
                    match &on_reset {
                        Some(f) => f(window, cx),
                        None => on_dbl(initial.clamp(min, max), window, cx),
                    }
                }
            })
            .on_key_down(move |e: &KeyDownEvent, window, cx| {
                if let Some(f) = &reset_key
                    && e.keystroke.key == "enter"
                {
                    cx.stop_propagation();
                    f(window, cx);
                    return;
                }
                if let Some(w) = key_width(&e.keystroke.key, e.keystroke.modifiers.shift, side, value, min, max, initial) {
                    cx.stop_propagation();
                    on_key(w, window, cx);
                }
            })
            .child(div().my(px(12.0)).w(px(2.0)).rounded_full().when_lit(lit, t.hairline))
    }
}

/// Fantôme du glissement : rien à dessiner.
struct DragGhost;

impl gpui_kit::Render for DragGhost {
    fn render(&mut self, _: &mut Window, _: &mut gpui_kit::Context<Self>) -> impl IntoElement {
        Empty
    }
}

trait WhenLit {
    fn when_lit(self, lit: bool, color: gpui_kit::Rgba) -> Self;
}

impl WhenLit for gpui_kit::Div {
    fn when_lit(self, lit: bool, color: gpui_kit::Rgba) -> Self {
        if lit { self.bg(color) } else { self }
    }
}

/// Largeur d'une poignée en px.
pub const HANDLE_WIDTH: Pixels = px(6.0);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clavier() {
        assert_eq!(key_width("right", false, Side::Left, 263.0, 224.0, 360.0, 263.0), Some(279.0));
        assert_eq!(key_width("right", true, Side::Left, 263.0, 224.0, 360.0, 263.0), Some(327.0));
        assert_eq!(key_width("right", false, Side::Right, 400.0, 320.0, 960.0, 400.0), Some(384.0));
        // Panneau de contexte sans plafond fixe : Fin va à la borne que donne la fenêtre.
        assert_eq!(key_width("end", false, Side::Right, 400.0, 320.0, 1354.0, 677.0), Some(1354.0));
        assert_eq!(key_width("left", true, Side::Right, 1340.0, 320.0, 1354.0, 677.0), Some(1354.0));
        assert_eq!(key_width("left", false, Side::Left, 230.0, 224.0, 360.0, 263.0), Some(224.0));
        assert_eq!(key_width("home", false, Side::Left, 300.0, 224.0, 360.0, 263.0), Some(224.0));
        assert_eq!(key_width("end", false, Side::Left, 300.0, 224.0, 360.0, 263.0), Some(360.0));
        assert_eq!(key_width("enter", false, Side::Left, 300.0, 224.0, 360.0, 263.0), Some(263.0));
        assert_eq!(key_width("a", false, Side::Left, 300.0, 224.0, 360.0, 263.0), None);
    }

    #[test]
    fn glissement() {
        // Barre latérale : origine 0, pointeur à 300 → 300.
        assert_eq!(drag_width(Side::Left, 0.0, 300.0, 224.0, 360.0), 300.0);
        // Panneau de contexte : origine = x + largeur ; aller à gauche l'élargit.
        assert_eq!(drag_width(Side::Right, 1400.0, 900.0, 320.0, 960.0), 500.0);
        assert_eq!(drag_width(Side::Right, 1400.0, 1300.0, 320.0, 960.0), 320.0);
        // Au-delà de l'ancien plafond de 960 px quand la fenêtre le permet.
        assert_eq!(drag_width(Side::Right, 1400.0, 200.0, 320.0, 1354.0), 1200.0);
    }

    #[test]
    fn repli_sous_la_moitie_du_minimum() {
        // Panneau de contexte, minimum 320 : le repli commence sous 160 px demandés.
        assert_eq!(drag_raw(Side::Right, 1400.0, 1250.0), 150.0);
        assert!(collapses(drag_raw(Side::Right, 1400.0, 1250.0), 320.0));
        // Juste sous le minimum, ou à la moitié pile : pas de repli (la largeur reste au minimum).
        assert!(!collapses(drag_raw(Side::Right, 1400.0, 1100.0), 320.0));
        assert!(!collapses(160.0, 320.0));
        // Pointeur passé de l'autre côté de la poignée : largeur négative, repli.
        assert!(collapses(drag_raw(Side::Right, 1400.0, 1500.0), 320.0));
    }
}
