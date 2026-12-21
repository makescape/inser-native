//! Contrôles de la page des réglages (features/settings/controls.tsx) : ligne de réglage,
//! bascule, choix segmenté, nombre. Surfaces du champ de recherche (chrome + filet), jamais
//! d'aplat d'accent ; seule la bascule active a un aplat, vert (`switch-on`).

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Icon, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, AppContext, ClickEvent, Context, ElementId, Entity, FocusHandle, Focusable, InteractiveElement,
    IntoElement, KeyBinding, KeyDownEvent, ParentElement, Render, RenderOnce, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Window, actions, div, px,
};
use inser_core::i18n::tr;
use inser_ui::TokensExt;
use inser_ui::typography::{self, Typography as _};
use inser_ui::primitives::{FocusRing, Lucide, focus_ring_for};
use inser_ui::settings::{NumberSetting, SettingsHandle, SettingsStore, coerce_number, format_number, parse_number};

actions!(workbench_settings, [Increment, Decrement]);

pub(crate) fn init(cx: &mut App) {
    let ctx = Some("InserNumber > Input");
    cx.bind_keys([KeyBinding::new("up", Increment, ctx), KeyBinding::new("down", Decrement, ctx)]);
}

type OnClick = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// Poignée de focus d'un contrôle sans vue propre, gardée tant qu'il est rendu (clé : son id).
fn keyed_focus(id: &ElementId, tab_stop: bool, window: &mut Window, cx: &mut App) -> FocusHandle {
    window
        .use_keyed_state(ElementId::Name(format!("{id:?}-focus").into()), cx, |_, cx| cx.focus_handle())
        .read(cx)
        .clone()
        .tab_stop(tab_stop)
}

/// Arrêt de Tab et anneau de focus commun au clavier, intérieur (`focus_ring`, 2 px) : un
/// contrôle sans fond ou sur un fond que l'accent domine, libellé à 2 px au moins du bord.
fn focusable<E: InteractiveElement>(el: E, focus: &FocusHandle, cx: &App) -> E {
    focusable_ring(el, focus, FocusRing::Plain, cx)
}

/// [`focusable`] avec la variante d'anneau du contrôle (l'interrupteur, sous son filet).
fn focusable_ring<E: InteractiveElement>(el: E, focus: &FocusHandle, ring: FocusRing, cx: &App) -> E {
    let accent = cx.tokens().accent;
    el.track_focus(focus).focus_visible(move |s| s.shadow(focus_ring_for(ring, accent)))
}

type Build = Box<dyn FnOnce(&mut Window, &mut App) -> AnyElement>;

/// Un contrôle construit hors d'une vue, rendu là où la fenêtre est connue (poignées de focus).
#[derive(gpui_kit::IntoElement)]
struct Deferred(Build);

impl RenderOnce for Deferred {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        (self.0)(window, cx)
    }
}

fn deferred_element(build: impl FnOnce(&mut Window, &mut App) -> AnyElement + 'static) -> AnyElement {
    Deferred(Box::new(build)).into_any_element()
}

/// Ligne d'un réglage : libellé (et « Rétablir » s'il est modifié) et description à gauche,
/// contrôle à droite ; filet `divider` dessous sauf la dernière.
#[allow(clippy::too_many_arguments)]
pub fn setting_row(
    id: &str,
    label: &str,
    description: String,
    modified: bool,
    on_reset: OnClick,
    control: AnyElement,
    last: bool,
    cx: &App,
) -> AnyElement {
    let t = *cx.tokens();
    let reset_label: SharedString = tr("Reset to default", "Rétablir la valeur par défaut").into();
    div()
        // Groupe nommé du réglage : situe son contrôle et son « Rétablir » parmi ceux des autres lignes.
        .id(ElementId::Name(format!("{id}-row").into()))
        .role(gpui_kit::Role::Group)
        .aria_label(label.to_string())
        .aria_description(description.clone())
        // La barre latérale et les groupes d'éditeurs peuvent réduire la place
        // disponible même dans une grande fenêtre. Laisser le contrôle passer dessous.
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(px(24.0))
        .gap_y(px(8.0))
        .py(px(12.0))
        .when(!last, |d| d.border_b_1().border_color(t.divider))
        .child(
            div()
                .flex_basis(typography::scaled(185.0, cx))
                .flex_grow(1.0)
                .flex_shrink(1.0)
                .min_w_0()
                .child(
                    div().flex().items_center().gap(px(6.0)).child(div().text_color(t.fg).child(label.to_string())).when(
                        modified,
                        |d| {
                            let reset_id = ElementId::Name(format!("{id}-reset").into());
                            d.child(deferred_element(move |window, cx| {
                                let focus = keyed_focus(&reset_id, true, window, cx);
                                focusable(div().id(reset_id), &focus, cx)
                                    .role(gpui_kit::Role::Button)
                                    .aria_label(reset_label.clone())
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
                        },
                    ),
                )
                .child(
                    div()
                        .mt(px(2.0))
                        .text_role(typography::DESCRIPTION, cx)
                        .text_color(t.fg_muted)
                        .child(description),
                ),
        )
        .child(div().flex_none().child(control))
        .into_any_element()
}

/// Interrupteur 32 × 18 px : éteint `chrome` + filet `hairline`, pastille `fg-faint` à gauche ;
/// allumé `switch-on`, pastille `on-switch` à droite. `label` : son nom accessible (le libellé du réglage).
pub fn toggle(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    checked: bool,
    on_change: impl Fn(bool, &mut App) + 'static,
    _cx: &App,
) -> AnyElement {
    let id: ElementId = id.into();
    let label: SharedString = label.into();
    deferred_element(move |window, cx| {
        let t = *cx.tokens();
        let on_hover = inser_ui::tokens::mix(t.switch_on, 0.85, t.panel);
        // `role="switch"` : arrêt de Tab ; Espace / Entrée basculent (clic clavier). Sous son filet,
        // pastille à 3 px du bord : éteint, l'anneau bordé ; allumé, la bande `on_switch`.
        let focus = keyed_focus(&id, true, window, cx);
        let ring = if checked { FocusRing::OnFillBordered(t.on_switch) } else { FocusRing::Bordered };
        focusable_ring(div().id(id), &focus, ring, cx)
            .role(gpui_kit::Role::Switch)
            .aria_label(label)
            .aria_toggled(if checked { gpui_kit::Toggled::True } else { gpui_kit::Toggled::False })
            .relative()
            .flex_none()
            .w(px(32.0))
            .h(px(18.0))
            .rounded_full()
            .border_1()
            .cursor_pointer()
            .when(checked, |d| d.bg(t.switch_on).border_color(t.switch_on).hover(move |s| s.bg(on_hover).border_color(on_hover)))
            .when(!checked, |d| d.bg(t.fills().field).border_color(t.hairline).hover(move |s| s.border_color(t.fg_faint)))
            .child(
                div()
                    .absolute()
                    .top(px(2.0))
                    .left(px(if checked { 15.0 } else { 2.0 }))
                    .size(px(12.0))
                    .rounded_full()
                    .bg(if checked { t.on_switch } else { t.fg_faint }),
            )
            .on_click(move |_, _, cx| on_change(!checked, cx))
            .into_any_element()
    })
}

/// L'option suivante d'un choix segmenté pour une flèche (`ArrowRight`/`ArrowDown` : +1,
/// `ArrowLeft`/`ArrowUp` : −1), en boucle ; `None` pour une autre touche.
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

/// Choix exclusif entre quelques options, en boutons accolés (`radiogroup`) : seule l'option
/// choisie est un arrêt de Tab ; les flèches choisissent la voisine et y portent le focus.
/// `label` : nom accessible du groupe (le libellé du réglage).
pub fn segmented<T: Copy + PartialEq + 'static>(
    id: &str,
    label: impl Into<SharedString>,
    value: T,
    options: &[(T, &str)],
    on_change: impl Fn(T, &mut App) + Clone + 'static,
    _cx: &App,
) -> AnyElement {
    let id = id.to_string();
    let group_label: SharedString = label.into();
    let options: Vec<(T, String)> = options.iter().map(|(v, l)| (*v, l.to_string())).collect();
    deferred_element(move |window, cx| {
        let t = *cx.tokens();
        let ids: Vec<ElementId> = (0..options.len()).map(|i| ElementId::Name(format!("{id}-{i}").into())).collect();
        let selected_at = options.iter().position(|(v, _)| *v == value);
        let handles: Vec<FocusHandle> = ids
            .iter()
            .enumerate()
            .map(|(i, oid)| keyed_focus(oid, Some(i) == selected_at || (selected_at.is_none() && i == 0), window, cx))
            .collect();
        let values: Vec<T> = options.iter().map(|(v, _)| *v).collect();
        div()
            .id(ElementId::Name(format!("{id}-group").into()))
            .role(gpui_kit::Role::RadioGroup)
            .aria_label(group_label)
            .flex()
            .items_center()
            .gap(px(2.0))
            .h(px(28.0))
            .p(px(2.0))
            .rounded(px(6.0))
            .border_1()
            .border_color(t.hairline)
            .bg(t.fills().field)
            .children(options.into_iter().zip(ids).enumerate().map(|(i, ((v, label), oid))| {
                let selected = v == value;
                let (on_click, on_key) = (on_change.clone(), on_change.clone());
                let (handles_k, values_k) = (handles.clone(), values.clone());
                focusable(div().id(oid), &handles[i], cx)
                    .role(gpui_kit::Role::RadioButton)
                    .aria_label(label.clone())
                    .aria_toggled(if selected { gpui_kit::Toggled::True } else { gpui_kit::Toggled::False })
                    .h(px(22.0))
                    .px(px(10.0))
                    .flex()
                    .items_center()
                    .rounded(px(4.0))
                    .text_role(typography::TAB_COMPACT, cx)
                    .cursor_pointer()
                    .when(selected, |d| d.bg(t.fills().selected).text_color(t.fg))
                    .when(!selected, |d| d.text_color(t.fg_muted).hover(move |s| s.bg(t.chrome_hover).text_color(t.fg)))
                    .child(label)
                    .on_click(move |_, _, cx| on_click(v, cx))
                    .on_key_down(move |e: &KeyDownEvent, window, cx| {
                        if e.keystroke.modifiers.modified() {
                            return;
                        }
                        if let Some(next) = segment_step(&e.keystroke.key, i, values_k.len()) {
                            cx.stop_propagation();
                            on_key(values_k[next], cx);
                            handles_k[next].clone().tab_stop(true).focus(window, cx);
                        }
                    })
            }))
            .into_any_element()
    })
}

/// Nombre borné : saisie libre (virgule ou point), flèches haut/bas, boutons − et +.
/// Une saisie invalide est abandonnée à la perte du focus.
pub struct NumberField {
    key: NumberSetting,
    unit: Option<&'static str>,
    input: Entity<InputState>,
    store: Entity<SettingsStore>,
    _subscriptions: Vec<Subscription>,
}

impl NumberField {
    pub fn new(key: NumberSetting, unit: Option<&'static str>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = SettingsHandle::get(cx);
        let value = key.get(&store.read(cx).settings);
        let input = cx.new(|cx| {
            let mut s = InputState::new(window, cx);
            s.set_value(format_number(value), window, cx);
            s
        });
        let subscriptions = vec![
            cx.subscribe_in(&input, window, move |this, input, ev: &InputEvent, window, cx| match ev {
                InputEvent::Change => {
                    let b = this.key.bounds();
                    if let Some(n) = parse_number(&input.read(cx).value()).filter(|n| *n >= b.min && *n <= b.max) {
                        let key = this.key;
                        this.store.update(cx, |s, cx| s.set_number(key, n, cx));
                    }
                }
                InputEvent::Blur | InputEvent::PressEnter { .. } => this.show_value(window, cx),
                _ => {}
            }),
            // Valeur changée ailleurs (− / +, rétablir) : le champ suit, sauf pendant la saisie.
            cx.observe_in(&store, window, |this, _, window, cx| {
                if !this.input.read(cx).focus_handle(cx).is_focused(window) {
                    this.show_value(window, cx);
                }
                cx.notify();
            }),
        ];
        Self { key, unit, input, store, _subscriptions: subscriptions }
    }

    fn value(&self, cx: &App) -> f64 {
        self.key.get(&self.store.read(cx).settings)
    }

    fn show_value(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = format_number(self.value(cx));
        if self.input.read(cx).value().as_ref() != text {
            self.input.update(cx, |s, cx| s.set_value(text, window, cx));
        }
    }

    fn nudge(&mut self, direction: f64, window: &mut Window, cx: &mut Context<Self>) {
        let b = self.key.bounds();
        let current = self.value(cx);
        let next = coerce_number(self.key, Some(current + direction * b.step), current);
        let key = self.key;
        self.store.update(cx, |s, cx| s.set_number(key, next, cx));
        self.show_value(window, cx);
    }
}

impl Render for NumberField {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let b = self.key.bounds();
        let value = self.value(cx);
        // `name` : nom accessible (bouton sans texte ni info-bulle).
        let step = |id: &'static str, icon: Lucide, name: &'static str, enabled: bool, dir: f64, cx: &mut Context<Self>| {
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
        crate::ui::field_frame(cx)
            .key_context("InserNumber")
            .on_action(cx.listener(|this, _: &Increment, window, cx| this.nudge(1.0, window, cx)))
            .on_action(cx.listener(|this, _: &Decrement, window, cx| this.nudge(-1.0, window, cx)))
            .h(px(28.0))
            .px(px(2.0))
            .child(step("num-minus", Lucide::Minus, tr("Decrease", "Diminuer"), value > b.min, -1.0, cx))
            .child(
                div()
                    .w(px(40.0))
                    .text_role(typography::CODE_INLINE.tabular(), cx)
                    .child(Input::new(&self.input).appearance(false).xsmall().text_role(typography::CODE_INLINE.tabular(), cx)),
            )
            .when_some(self.unit, |d, u| d.child(div().pr(px(2.0)).text_size(typography::scaled(typography::size::XS, cx)).text_color(t.fg_faint).child(u)))
            .child(step("num-plus", Lucide::Plus, tr("Increase", "Augmenter"), value < b.max, 1.0, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::segment_step;

    #[test]
    fn fleches_du_choix_segmente() {
        assert_eq!(segment_step("right", 0, 3), Some(1));
        assert_eq!(segment_step("down", 2, 3), Some(0));
        assert_eq!(segment_step("left", 0, 3), Some(2));
        assert_eq!(segment_step("up", 1, 3), Some(0));
        assert_eq!(segment_step("enter", 1, 3), None);
        assert_eq!(segment_step("left", 0, 0), None);
    }
}
