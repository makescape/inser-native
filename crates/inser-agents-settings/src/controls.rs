//! Contrôles partagés par les pages (`features/settings/controls.tsx`) : ligne de réglage,
//! choix segmenté, nombre borné. L'interrupteur est celui d'`inser_agents_ui::widgets::settings_ui::toggle`.
//! Surfaces `chrome` + filet `hairline`, jamais d'aplat d'accent.

use inser_ui::control::{Control, ControlStyle as _};
use std::rc::Rc;

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, ClickEvent, Context, ElementId, Entity, EventEmitter, FocusHandle, Focusable as _,
    InteractiveElement as _, IntoElement, KeyBinding, KeyDownEvent, ParentElement as _, Render, RenderOnce, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, actions, div, px,
};
use inser_agents_ui::widgets::settings_ui::{WithFocus, focusable, keyed_focus};
use inser_core::i18n::tr;
use inser_ui::TokensExt as _;
use inser_ui::primitives::{Lucide, tooltip};
use inser_ui::settings::{format_number, parse_number};
use inser_ui::typography::{self, Typography as _, size};

use crate::roles;

actions!(agents_settings_number, [Increment, Decrement]);

const NUMBER_CONTEXT: &str = "AgentsSettingsNumber";

pub(crate) fn init(cx: &mut App) {
    let ctx = Some("AgentsSettingsNumber > Input");
    cx.bind_keys([KeyBinding::new("up", Increment, ctx), KeyBinding::new("down", Decrement, ctx)]);
}

type OnClick = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// Ligne d'un réglage (`SettingRow`) : libellé (et « Rétablir » s'il est modifié) et description à
/// gauche, contrôle à droite ; filet `divider` dessous sauf la dernière.
#[allow(clippy::too_many_arguments)]
pub fn setting_row(
    id: &str,
    label: impl Into<SharedString>,
    description: impl IntoElement,
    modified: bool,
    on_reset: OnClick,
    control: impl IntoElement,
    last: bool,
    cx: &App,
) -> AnyElement {
    setting_row_with_layout(id, label, description, modified, on_reset, control, last, false, cx)
}

/// Largeur minimale pour conserver côte à côte le texte et les groupes de boutons.
pub(crate) fn stacked_controls(width: gpui_kit::Pixels, rem: gpui_kit::Pixels) -> bool {
    width < rem * 60.0
}

/// Sur une petite fenêtre, un sélecteur large peut prendre toute la place du texte.
/// L’empiler sous la description conserve le même ordre de tabulation.
#[allow(clippy::too_many_arguments)]
pub(crate) fn setting_row_with_layout(
    id: &str,
    label: impl Into<SharedString>,
    description: impl IntoElement,
    modified: bool,
    on_reset: OnClick,
    control: impl IntoElement,
    last: bool,
    stacked: bool,
    cx: &App,
) -> AnyElement {
    let t = *cx.tokens();
    let label: SharedString = label.into();
    let reset_label: SharedString = tr("Reset to default", "Rétablir la valeur par défaut").into();
    // Nom accessible propre à la ligne : plusieurs réglages modifiés peuvent être à l'écran.
    let reset_name: SharedString = format!("{reset_label} · {label}").into();
    div()
        .flex()
        .when(!stacked, |d| d.items_center().gap(px(24.0)))
        .when(stacked, |d| d.flex_col().items_start().gap(px(8.0)))
        .py(px(12.0))
        .when(!last, |d| d.border_b_1().border_color(t.divider))
        .child(
            div()
                .when(!stacked, |d| d.flex_1())
                .when(stacked, |d| d.flex_none().w_full())
                .min_w_0()
                .child(div().flex().items_center().gap(px(6.0)).child(div().text_role(typography::ROW_TITLE, cx).text_color(t.fg).child(label.clone())).when(modified, |d| {
                    let reset_id = ElementId::Name(format!("{id}-reset").into());
                    d.child(WithFocus::new(reset_id.clone(), move |focus, _, cx| {
                        focusable(div().id(reset_id), &focus, true, cx)
                            .role(gpui_kit::Role::Button)
                            .aria_label(reset_name)
                            .size(px(20.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(4.0))
                            .text_color(t.fg_faint)
                            .cursor_pointer()
                            .hover(move |s| s.bg(t.panel_hover).text_color(t.fg))
                            .child(Icon::new(Lucide::RotateCcw).with_size(px(12.0)))
                            .tooltip(move |window, cx| inser_ui::primitives::tooltip(reset_label.clone(), window, cx))
                            .on_click(on_reset)
                            .into_any_element()
                    }))
                }))
                .child(div().mt(px(2.0)).text_role(typography::DESCRIPTION, cx).text_color(t.fg_muted).child(description)),
        )
        .child(div().flex_none().when(stacked, |d| d.min_w_0().max_w(gpui_kit::relative(1.0))).child(control))
        .into_any_element()
}

/// L'option voisine d'un choix segmenté pour une flèche (→ / ↓ : suivante, ← / ↑ : précédente),
/// en boucle ; `None` pour une autre touche.
pub fn segment_step(key: &str, index: usize, len: usize) -> Option<usize> {
    if len == 0 {
        return None;
    }
    match key {
        "right" | "down" => Some((index + 1) % len),
        "left" | "up" => Some((index + len - 1) % len),
        _ => None,
    }
}

/// Choix exclusif entre quelques options, en boutons accolés (`Segmented`, radiogroup) : seule
/// l'option choisie est un arrêt de Tab ; les flèches choisissent la voisine et y portent le focus.
pub fn segmented<T: Clone + PartialEq + 'static>(
    id: impl Into<SharedString>,
    value: &T,
    options: Vec<(T, SharedString)>,
    on_change: impl Fn(T, &mut Window, &mut App) + 'static,
    _cx: &App,
) -> AnyElement {
    Segmented { id: id.into(), value: value.clone(), options, on_change: Rc::new(on_change), disabled: false, locks: Vec::new() }.into_any_element()
}

/// [`segmented`] qui peut être inactif : rien ne se choisit, ni à la souris ni au clavier, et
/// l'option choisie reste montrée (la raison est dite à côté).
pub fn segmented_enabled<T: Clone + PartialEq + 'static>(
    id: impl Into<SharedString>,
    value: &T,
    options: Vec<(T, SharedString)>,
    enabled: bool,
    on_change: impl Fn(T, &mut Window, &mut App) + 'static,
) -> AnyElement {
    Segmented { id: id.into(), value: value.clone(), options, on_change: Rc::new(on_change), disabled: !enabled, locks: Vec::new() }.into_any_element()
}

/// [`segmented`] dont une règle tient des options (`locks`, dans leur ordre : la raison) : les flèches
/// les rejoignent, leur nom dit pourquoi, et rien ne les choisit.
pub fn segmented_locked<T: Clone + PartialEq + 'static>(
    id: impl Into<SharedString>,
    value: &T,
    options: Vec<(T, SharedString)>,
    locks: Vec<Option<SharedString>>,
    on_change: impl Fn(T, &mut Window, &mut App) + 'static,
) -> AnyElement {
    Segmented { id: id.into(), value: value.clone(), options, on_change: Rc::new(on_change), disabled: false, locks }.into_any_element()
}

type OnSegment<T> = Rc<dyn Fn(T, &mut Window, &mut App)>;

#[derive(IntoElement)]
struct Segmented<T: Clone + PartialEq + 'static> {
    id: SharedString,
    value: T,
    options: Vec<(T, SharedString)>,
    on_change: OnSegment<T>,
    disabled: bool,
    locks: Vec<Option<SharedString>>,
}

impl<T: Clone + PartialEq + 'static> RenderOnce for Segmented<T> {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = *cx.tokens();
        let id = self.id;
        let selected_at = self.options.iter().position(|(v, _)| *v == self.value);
        let handles: Vec<FocusHandle> = (0..self.options.len())
            .map(|i| {
                let stop = selected_at.map_or(i == 0, |s| s == i);
                keyed_focus(&ElementId::Name(format!("{id}-{i}").into()), window, cx).tab_stop(stop)
            })
            .collect();
        let values: Rc<Vec<T>> = Rc::new(self.options.iter().map(|(v, _)| v.clone()).collect());
        let on_change = self.on_change;
        let disabled = self.disabled;
        let locks: Rc<Vec<Option<SharedString>>> = Rc::new(self.locks);
        div()
            .id(ElementId::Name(id.clone()))
            .role(gpui_kit::Role::RadioGroup)
            .when(disabled, |d| d.opacity(0.5))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(2.0))
            .control(Control::LG, (28.0, 6.0), cx)
            .p(px(2.0))
            .border_1()
            .border_color(t.hairline)
            .bg(t.fills().field)
            .children(self.options.into_iter().enumerate().map(|(i, (v, label))| {
                let selected = Some(i) == selected_at;
                let (on_click, on_key) = (on_change.clone(), on_change.clone());
                let (handles_k, values_k) = (handles.clone(), values.clone());
                let stop = handles[i].tab_stop;
                let (lock, locks_k) = (locks.get(i).cloned().flatten(), locks.clone());
                let (locked, name) = (lock.is_some(), lock.as_ref().map_or_else(|| label.clone(), |why| format!("{label} · {why}").into()));
                focusable(div().id(ElementId::Name(format!("{id}-{i}").into())).test_support(), &handles[i], stop && !disabled, cx)
                    .role(gpui_kit::Role::RadioButton)
                    .aria_label(name)
                    .aria_toggled(if selected { gpui_kit::Toggled::True } else { gpui_kit::Toggled::False })
                    .h(px(22.0))
                    .px(px(10.0))
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .rounded(px(4.0))
                    .text_role(typography::TAB_COMPACT, cx)
                    .whitespace_nowrap()
                    .when(!disabled && !locked, |d| d.cursor_pointer())
                    .when(selected, |d| d.bg(t.fills().selected).text_color(t.fg))
                    .when(locked, |d| d.opacity(0.5).child(Icon::new(Lucide::Lock).with_size(px(11.0))))
                    .when_some(lock, |d, why| d.tooltip(move |w, cx| tooltip(why.clone(), w, cx)))
                    .when(!selected && !disabled && locked, |d| d.text_color(t.fg_muted))
                    .when(!selected && !disabled && !locked, |d| d.text_color(t.fg_muted).hover(move |s| s.bg(t.chrome_hover).text_color(t.fg)))
                    .when(!selected && disabled, |d| d.text_color(t.fg_muted))
                    .child(label)
                    .on_click(move |_, w, cx| {
                        if !disabled && !locked {
                            on_click(v.clone(), w, cx)
                        }
                    })
                    .on_key_down(move |e: &KeyDownEvent, w, cx| {
                        if disabled {
                            return;
                        }
                        if e.keystroke.modifiers.modified() {
                            return;
                        }
                        if let Some(next) = segment_step(&e.keystroke.key, i, values_k.len()) {
                            cx.stop_propagation();
                            if locks_k.get(next).is_none_or(Option::is_none) {
                                on_key(values_k[next].clone(), w, cx);
                            }
                            handles_k[next].clone().tab_stop(true).focus(w, cx);
                        }
                    })
            }))
    }
}

/// Nouvelle valeur d'un [`NumberField`] (saisie valide dans les bornes, − / +, flèches).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NumberChanged(pub f64);

/// Nombre borné (`NumberField`) : saisie libre (virgule ou point), flèches haut/bas, boutons −
/// et +. Une saisie invalide est abandonnée à la perte du focus. Émet [`NumberChanged`].
pub struct NumberField {
    value: f64,
    min: f64,
    max: f64,
    step: f64,
    unit: Option<SharedString>,
    input: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<NumberChanged> for NumberField {}

impl NumberField {
    pub fn new(value: f64, min: f64, max: f64, step: f64, unit: Option<SharedString>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| {
            let mut s = InputState::new(window, cx);
            s.set_value(format_number(value), window, cx);
            s
        });
        let subscriptions = vec![cx.subscribe_in(&input, window, move |this, input, ev: &InputEvent, window, cx| match ev {
            InputEvent::Change => {
                if let Some(n) = parse_number(&input.read(cx).value()).filter(|n| *n >= this.min && *n <= this.max)
                    && n != this.value
                {
                    this.value = n;
                    cx.emit(NumberChanged(n));
                    cx.notify();
                }
            }
            InputEvent::Blur | InputEvent::PressEnter { .. } => this.show_value(window, cx),
            _ => {}
        })];
        Self { value, min, max, step, unit, input, _subscriptions: subscriptions }
    }

    pub fn value(&self) -> f64 {
        self.value
    }

    /// Valeur changée ailleurs (rétablir, relecture) : le champ suit, sauf pendant la saisie.
    pub fn set_value(&mut self, value: f64, window: &mut Window, cx: &mut Context<Self>) {
        if self.value == value {
            return;
        }
        self.value = value;
        if !self.input.read(cx).focus_handle(cx).is_focused(window) {
            self.show_value(window, cx);
        }
        cx.notify();
    }

    pub fn set_bounds(&mut self, min: f64, max: f64, cx: &mut Context<Self>) {
        self.min = min;
        self.max = max;
        cx.notify();
    }

    fn show_value(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = format_number(self.value);
        if self.input.read(cx).value().as_ref() != text {
            self.input.update(cx, |s, cx| s.set_value(text, window, cx));
        }
    }

    fn nudge(&mut self, direction: f64, window: &mut Window, cx: &mut Context<Self>) {
        let next = nudged(self.value, direction, self.step, self.min, self.max);
        if next != self.value {
            self.value = next;
            cx.emit(NumberChanged(next));
        }
        self.show_value(window, cx);
        cx.notify();
    }
}

/// `value ± step`, arrondi au centième, dans `[min, max]`.
pub fn nudged(value: f64, direction: f64, step: f64, min: f64, max: f64) -> f64 {
    (((value + direction * step) * 100.0).round() / 100.0).clamp(min, max)
}

impl Render for NumberField {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let value = self.value;
        let step = |id: &'static str, name: &'static str, icon: Lucide, enabled: bool, dir: f64, cx: &mut Context<Self>| {
            div()
                .id(id)
                .role(gpui_kit::Role::Button)
                .aria_label(name)
                .size(px(24.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.0))
                .when(enabled, |d| {
                    d.text_color(t.fg_muted)
                        .cursor_pointer()
                        .hover(move |s| s.bg(t.chrome_hover).text_color(t.fg))
                        .on_click(cx.listener(move |this, _, window, cx| this.nudge(dir, window, cx)))
                })
                .when(!enabled, |d| d.text_color(t.fg_faint).opacity(0.6))
                .child(Icon::new(icon).with_size(px(12.0)))
        };
        div()
            .key_context(NUMBER_CONTEXT)
            .on_action(cx.listener(|this, _: &Increment, window, cx| this.nudge(1.0, window, cx)))
            .on_action(cx.listener(|this, _: &Decrement, window, cx| this.nudge(-1.0, window, cx)))
            .flex()
            .items_center()
            .control(Control::LG, (28.0, 6.0), cx)
            .bg(t.fills().field)
            .border_1()
            .border_color(t.hairline)
            .px(px(2.0))
            .child(step("num-minus", tr("Decrease", "Diminuer"), Lucide::Minus, value > self.min, -1.0, cx))
            .child(
                div()
                    .w(px(40.0))
                    .text_role(roles::MONO, cx)
                    .child(Input::new(&self.input).appearance(false).xsmall().text_role(roles::MONO, cx)),
            )
            .when_some(self.unit.clone(), |d, u| d.child(div().pr(px(2.0)).text_size(typography::scaled(size::XS, cx)).text_color(t.fg_faint).child(u)))
            .child(step("num-plus", tr("Increase", "Augmenter"), Lucide::Plus, value < self.max, 1.0, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::{NumberField, nudged, segment_step};

    #[test]
    fn fleches_du_choix_segmente() {
        assert_eq!(segment_step("right", 2, 3), Some(0));
        assert_eq!(segment_step("up", 0, 3), Some(2));
        assert_eq!(segment_step("tab", 0, 3), None);
    }

    #[test]
    fn pas_borne() {
        assert_eq!(nudged(1.0, 1.0, 1.0, 1.0, 4.0), 2.0);
        assert_eq!(nudged(4.0, 1.0, 1.0, 1.0, 4.0), 4.0);
        assert_eq!(nudged(1.0, -1.0, 1.0, 1.0, 4.0), 1.0);
        assert_eq!(nudged(0.1, 1.0, 0.2, 0.0, 1.0), 0.3);
    }

    /// Le champ numérique des réglages garde sa bordure (filet de 1 point) au focus.
    #[gpui_kit::test]
    fn le_champ_numerique_garde_sa_bordure_au_focus(cx: &mut gpui_kit::TestAppContext) {
        crate::test_support::fresh(cx);
        let (field, vcx) = cx.add_window_view(|w, cx| NumberField::new(3.0, 0.0, 10.0, 1.0, None, w, cx));
        let input = field.read_with(vcx, |f, _| f.input.clone());
        vcx.update(|w, cx| {
            input.update(cx, |s, cx| s.focus(w, cx));
            inser_ui::assert_focus_keeps_borders!("champ numérique", w, cx);
        });
    }
}
