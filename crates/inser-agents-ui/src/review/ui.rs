//! Petits éléments communs aux onglets de la colonne de revue (boutons de 24 px, lien
//! « Réessayer », bouton cerclé, barre d'en-tête, texte d'attente). Tokens d'inser seulement.

use inser_ui::control::{Control, ControlStyle as _};
use gpui_kit::base::{Button, TestSupportExt as _};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, ClickEvent, Div, ElementId, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};
use inser_ui::primitives::{Lucide, focus_ring_bordered};
use inser_ui::TokensExt;
use inser_ui::typography::{self, Typography as _, size};

/// Bouton icône de 24 px (`size-6`, icône 12 px), survol `chrome-hover`.
pub fn icon_button(
    id: impl Into<ElementId>,
    icon: Lucide,
    label: impl Into<SharedString>,
    disabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let t = *cx.tokens();
    let label: SharedString = label.into();
    div()
        .id(id)
        .test_support()
        .role(gpui_kit::Role::Button)
        .aria_label(label.clone())
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .size(px(24.0))
        .rounded(px(6.0))
        .text_color(t.fg_muted)
        .when(disabled, |d| d.opacity(0.5))
        .when(!disabled, |d| d.cursor_pointer().hover(move |s| s.bg(t.chrome_hover).text_color(t.fg)).on_click(on_click))
        .tooltip(move |w, cx| inser_ui::primitives::tooltip(label.clone(), w, cx))
        .child(Icon::new(icon).with_size(px(12.0)))
        .into_any_element()
}

/// Icône qui tourne (lecture en cours) : `animate-spin`.
pub fn spinning(id: impl Into<ElementId>, icon: Lucide, size: f32) -> AnyElement {
    let _ = id; // gardé pour les appelants : Spin n'a pas besoin d'id
    inser_ui::primitives::spin(Icon::new(icon).with_size(px(size)), std::time::Duration::from_millis(1000)).into_any_element()
}

/// Lien d'action discret (« Réessayer ») : `px-2 py-0.5`, `fg-muted`, survol `chrome-hover`.
pub fn text_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let t = *cx.tokens();
    let label: SharedString = label.into();
    div()
        .id(id)
        .role(gpui_kit::Role::Button)
        .aria_label(label.clone())
        .flex_none()
        .rounded(px(6.0))
        .px(px(8.0))
        .py(px(2.0))
        .text_color(t.fg_muted)
        .cursor_pointer()
        .hover(move |s| s.bg(t.chrome_hover).text_color(t.fg))
        .on_click(on_click)
        .child(label)
        .into_any_element()
}

/// Bouton cerclé `hairline` de 28 px (`th-ring h-7 rounded-md border px-2.5`).
pub fn outline_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    disabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let t = *cx.tokens();
    let label: SharedString = label.into();
    Button::new(id)
        .accessibility_label(label.clone())
        .disabled(disabled)
        .focus_visible(move |d| d.shadow(vec![focus_ring_bordered(t.accent)]))
        .flex_none()
        .flex()
        .items_center()
        .control(Control::LG, (28.0, 6.0), cx)
        .border_1()
        .border_color(t.hairline)
        .px(px(10.0))
        .text_role(typography::BUTTON_SM, cx)
        .text_color(t.fg_soft)
        .when(disabled, |d| d.opacity(0.5))
        .when(!disabled, |d| d.cursor_pointer().hover(move |s| s.bg(t.chrome_hover).text_color(t.fg)).on_click(on_click))
        .child(label)
        .into_any_element()
}

/// Bouton principal (`bg-fg text-chrome`) de 28 px.
pub fn solid_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    disabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let t = *cx.tokens();
    let label: SharedString = label.into();
    div()
        .id(id)
        .role(gpui_kit::Role::Button)
        .aria_label(label.clone())
        .flex_none()
        .flex()
        .items_center()
        .control(Control::LG, (28.0, 6.0), cx)
        .bg(t.fg)
        .px(px(12.0))
        .text_role(typography::BUTTON_SM.weight(gpui_kit::FontWeight::MEDIUM), cx)
        .text_color(t.chrome)
        .when(disabled, |d| d.opacity(0.6))
        .when(!disabled, |d| d.cursor_pointer().hover(move |s| s.bg(t.fg_soft)).on_click(on_click))
        .child(label)
        .into_any_element()
}

/// Bande d'en-tête d'un onglet : filet `divider` dessous, texte 12 px `fg-muted`.
pub fn header_bar(cx: &App) -> Div {
    let t = cx.tokens();
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.0))
        .border_b_1()
        .border_color(t.divider)
        .px(px(12.0))
        .text_size(typography::scaled(size::XS, cx))
        .text_color(t.fg_muted)
}

/// La copie d'une session fermée peut ne plus exister. Aucune action sur le
/// chemin n'est disponible tant que l'hôte ne l'a pas reconnue.
pub(super) fn copy_status(message: String, cx: &App) -> AnyElement {
    div()
        .id("copy-files-status")
        .role(gpui_kit::Role::Status)
        .aria_label(message.clone())
        .px(px(12.0))
        .py(px(12.0))
        .text_size(typography::scaled(size::XS, cx))
        .text_color(cx.tokens().fg_muted)
        .child(message)
        .test_support()
        .into_any_element()
}

/// Texte d'attente (`px-3 py-3`, 12 px, `fg-faint`).
pub fn placeholder(message: impl Into<SharedString>, cx: &App) -> AnyElement {
    let t = cx.tokens();
    let message: SharedString = message.into();
    // L'id vient du message : deux textes d'attente différents peuvent se côtoyer dans un onglet.
    div()
        .id(ElementId::Name(format!("placeholder-{message}").into()))
        .role(gpui_kit::Role::Label)
        .aria_label(message.clone())
        .px(px(12.0))
        .py(px(12.0))
        .text_size(typography::scaled(size::XS, cx))
        .text_color(t.fg_faint)
        .child(message)
        .into_any_element()
}
