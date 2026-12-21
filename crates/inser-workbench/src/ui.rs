//! Petits éléments communs aux vues : champ « chrome » (recherche, message de commit),
//! boutons de 22 px intégrés, bouton cerclé, texte d'erreur en mono.

use gpui_kit::component::{Icon, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, ClickEvent, Div, ElementId, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use inser_ui::TokensExt;
use inser_ui::typography::{self, Leading, Typography as _};
use inser_ui::primitives::Lucide;

/// Cadre d'un champ dans un panneau : 28 px, fond `chrome`, filet `hairline`, rayon 6 px ;
/// le filet ne change pas au focus, le curseur seul le montre.
pub fn field_frame(cx: &App) -> Div {
    let t = cx.tokens();
    div()
        .flex()
        .items_center()
        .rounded(px(6.0))
        .bg(t.fills().field)
        .border_1()
        .border_color(t.hairline)
}

/// Bouton de 22 px intégré à un champ (bascules de la recherche, Effacer).
/// `on_chrome` : survol `chrome-hover` ; sinon (dans une ligne de panneau) `panel-active`.
pub fn small_button(
    id: impl Into<ElementId>,
    icon: Lucide,
    label: impl Into<SharedString>,
    pressed: bool,
    on_chrome: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let t = *cx.tokens();
    let label: SharedString = label.into();
    let hover = if on_chrome { t.chrome_hover } else { t.panel_active };
    div()
        .id(id.into())
        // Bouton sans texte : son nom accessible est le texte de son info-bulle.
        .role(gpui_kit::Role::Button)
        .aria_label(label.clone())
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(22.0))
        .rounded(px(4.0))
        .cursor_pointer()
        .when(pressed, |d| d.bg(t.raised).text_color(t.fg))
        .when(!pressed, |d| d.text_color(t.fg_muted).hover(move |s| s.bg(hover).text_color(t.fg)))
        .child(Icon::new(icon).with_size(px(if on_chrome { 15.0 } else { 14.0 })))
        .tooltip(move |window, cx| inser_ui::primitives::tooltip(label.clone(), window, cx))
        .on_click(move |e, window, cx| {
            cx.stop_propagation();
            on_click(e, window, cx)
        })
        .into_any_element()
}

/// Bouton cerclé (style « Ouvrir un dossier ») : 32 px, rayon 8 px, `panel-active`, survol `raised`.
/// Jamais d'aplat d'accent. Rôle « bouton » ; l'appelant donne le nom (`aria_label`) avec le libellé.
pub fn outlined_button(id: impl Into<ElementId>, enabled: bool, cx: &App) -> gpui_kit::Stateful<Div> {
    let t = *cx.tokens();
    div()
        .id(id.into())
        .role(gpui_kit::Role::Button)
        .flex()
        .items_center()
        .h(px(32.0))
        .px(px(12.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(t.hairline)
        .text_role(typography::BUTTON, cx)
        .when(enabled, |d| d.bg(t.panel_active).text_color(t.fg).cursor_pointer().hover(move |s| s.bg(t.fills().strong)))
        .when(!enabled, |d| d.text_color(t.fg_faint))
}

/// Petit bouton cerclé de 22 à 24 px (Initialiser, Revérifier, Rétablir…).
/// Rôle « bouton » ; l'appelant donne le nom (`aria_label`) avec le libellé.
pub fn mini_button(id: impl Into<ElementId>, height: f32, enabled: bool, cx: &App) -> gpui_kit::Stateful<Div> {
    let t = *cx.tokens();
    div()
        .id(id.into())
        .role(gpui_kit::Role::Button)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.0))
        .h(px(height))
        .px(px(8.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(t.hairline)
        .text_role(typography::BUTTON_SM, cx)
        .when(enabled, |d| d.text_color(t.fg).cursor_pointer().hover(move |s| s.bg(t.panel_hover)))
        .when(!enabled, |d| d.text_color(t.fg_faint))
}

/// Pastille cerclée de compteur (badge 12 px medium, `fg-muted`, chiffres tabulaires).
pub fn pill_count(n: usize, cx: &App) -> AnyElement {
    let t = cx.tokens();
    div()
        .flex_none()
        .px(px(6.0))
        .h(px(16.0))
        .flex()
        .items_center()
        .rounded_full()
        .border_1()
        .border_color(t.hairline)
        .text_role(typography::BADGE.tabular(), cx)
        .text_color(t.fg_muted)
        .child(n.to_string())
        .into_any_element()
}

/// Texte d'un message technique (erreur du moteur, sortie de Git) : mono 12 px `fg-muted`.
pub fn mono_message(text: impl Into<SharedString>, cx: &App) -> Div {
    let t = cx.tokens();
    div()
        .text_role(typography::CODE_INLINE.leading(Leading::Px(typography::leading::ROW_PX)), cx)
        .text_color(t.fg_muted)
        .child(text.into())
}

/// Chevron de repli, qui pivote d'un quart de tour quand la ligne est dépliée.
pub fn chevron(expanded: bool, visible: bool, cx: &App) -> AnyElement {
    let t = cx.tokens();
    let icon = if expanded { Lucide::ChevronDown } else { Lucide::ChevronRight };
    div()
        .flex_none()
        .size(px(14.0))
        .flex()
        .items_center()
        .justify_center()
        .text_color(t.fg_faint)
        .when(!visible, |d| d.invisible())
        .child(Icon::new(icon).with_size(px(14.0)))
        .into_any_element()
}
