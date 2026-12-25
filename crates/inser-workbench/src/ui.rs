//! Petits éléments communs aux vues du mode Editor, à la mesure de VS Code : champ, bascules et
//! actions de 20 px, boutons plein et cerclé, compteur, texte d'erreur en mono.

use gpui_kit::component::{Icon, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, ClickEvent, Div, ElementId, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use inser_ui::TokensExt;
use inser_ui::typography::{self, Leading, Typography as _};
use inser_ui::vscode;

/// Cadre d'un champ : fond et filet `input.*`, rayon 4 px. Au focus, l'appelant passe le filet à
/// `accent` (`focusBorder`).
pub fn field_frame(cx: &App) -> Div {
    let w = cx.workbench();
    div().flex().items_center().rounded(px(vscode::RADIUS_SMALL)).bg(w.input).border_1().border_color(w.input_border)
}

/// Bouton de 20 px : bascule d'un champ (`in_field`, `inputOption.*` quand elle est enfoncée) ou
/// action d'une ligne.
pub fn small_button(
    id: impl Into<ElementId>,
    icon: impl Into<Icon>,
    label: impl Into<SharedString>,
    pressed: bool,
    in_field: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let t = *cx.tokens();
    let w = *cx.workbench();
    let label: SharedString = label.into();
    div()
        .id(id.into())
        // Bouton sans texte : son nom accessible est le texte de son info-bulle.
        .role(gpui_kit::Role::Button)
        .aria_label(label.clone())
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(20.0))
        .rounded(px(if in_field { 3.0 } else { vscode::RADIUS_SMALL }))
        .cursor_pointer()
        .when(pressed, |d| d.bg(w.option_on).text_color(w.option_on_fg))
        .when(!pressed, |d| d.text_color(t.fg_muted).hover(move |s| s.bg(w.toolbar_hover).text_color(t.fg)))
        .child(icon.into().with_size(px(16.0)))
        .tooltip(move |window, cx| inser_ui::primitives::tooltip(label.clone(), window, cx))
        .on_click(move |e, window, cx| {
            cx.stop_propagation();
            on_click(e, window, cx)
        })
        .into_any_element()
}

/// Bouton plein (Valider, Initialiser un dépôt) : 26 px, `button.*`, pâli quand il est indisponible.
/// Rôle « bouton » ; l'appelant donne le nom (`aria_label`) avec le libellé.
pub fn primary_button(id: impl Into<ElementId>, enabled: bool, cx: &App) -> gpui_kit::Stateful<Div> {
    let w = *cx.workbench();
    div()
        .id(id.into())
        .role(gpui_kit::Role::Button)
        .flex()
        .items_center()
        .justify_center()
        .h(px(26.0))
        .px(px(8.0))
        .rounded(px(vscode::RADIUS_SMALL))
        .bg(w.button)
        .text_role(typography::BUTTON_SM, cx)
        .text_color(w.button_fg)
        .map(|d| if enabled { d.cursor_pointer().hover(move |s| s.bg(w.button_hover)) } else { d.opacity(0.4) })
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
        .rounded(px(vscode::RADIUS_SMALL))
        .border_1()
        .border_color(cx.workbench().input_border)
        .text_role(typography::BUTTON_SM, cx)
        .when(enabled, |d| d.text_color(t.fg).cursor_pointer().hover(move |s| s.bg(t.chrome_hover)))
        .when(!enabled, |d| d.text_color(t.fg_faint))
}

/// Compteur d'une ligne (`badge.*`) : 18 px, 11 px de texte, chiffres tabulaires.
pub fn pill_count(n: usize, cx: &App) -> AnyElement {
    let w = cx.workbench();
    div()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .min_w(px(18.0))
        .h(px(18.0))
        .px(px(6.0))
        .rounded_full()
        .bg(w.badge)
        .text_role(typography::CAPTION.tabular(), cx)
        .text_color(w.badge_fg)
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
    div().flex_none().when(!visible, |d| d.invisible()).child(vscode::twistie(expanded, cx)).into_any_element()
}
