//! Petits éléments partagés des vues : icônes Lucide, boutons de ligne, boutons cerclés.

use gpui_kit::component::Icon;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, ClickEvent, ElementId, InteractiveElement, IntoElement, ParentElement, Rgba, SharedString,
    StatefulInteractiveElement, Styled, TestSupportExt, Window, div, px,
};
use inser_ui::TokensExt;
use inser_ui::typography::{self, Typography as _};
use inser_ui::primitives::Lucide;

/// Icône (Lucide ou codicon) de `size` px, teinte `color`.
pub fn icon(name: impl Into<Icon>, size: f32, color: Rgba) -> Icon {
    name.into().size(px(size)).text_color(color).flex_none()
}

type OnClick = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// Bouton texte de l'en-tête d'un diff ou d'un aperçu (« Ouvrir le fichier ») : 24 px,
/// `fg-muted`, survol `panel-hover`.
pub fn header_button(
    id: impl Into<ElementId>,
    glyph: Lucide,
    label: &'static str,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let t = *cx.tokens();
    div()
        .id(id)
        .role(gpui_kit::Role::Button)
        .aria_label(label)
        .flex()
        .items_center()
        .gap(px(6.0))
        .h(px(24.0))
        .px(px(8.0))
        .rounded(px(6.0))
        .text_color(t.fg_muted)
        .cursor_pointer()
        .hover(move |s| s.bg(t.panel_hover).text_color(t.fg))
        .child(icon(glyph, 13.0, t.fg_muted))
        .child(label)
        .on_click(on_click)
        .test_support()
        .into_any_element()
}

/// Petit bouton icône carré (croix d'un en-tête, action de ligne) : `size` px.
pub fn small_icon_button(
    id: impl Into<ElementId>,
    glyph: impl Into<Icon>,
    glyph_size: f32,
    size: f32,
    tooltip: Option<SharedString>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let t = *cx.tokens();
    let on_click: OnClick = Box::new(on_click);
    div()
        .id(id)
        // Bouton sans texte : son nom accessible est le texte de son info-bulle.
        .role(gpui_kit::Role::Button)
        .when_some(tooltip.clone(), |d, tip| d.aria_label(tip))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(size))
        .rounded(px(4.0))
        .text_color(t.fg_muted)
        .cursor_pointer()
        .hover(move |s| s.bg(t.panel_hover).text_color(t.fg))
        .child(glyph.into().size(px(glyph_size)))
        .when_some(tooltip, |d, tip| {
            d.tooltip(move |window, cx| inser_ui::primitives::tooltip(tip.clone(), window, cx))
        })
        .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |e, w, cx| {
            cx.stop_propagation();
            on_click(e, w, cx)
        })
        .test_support()
        .into_any_element()
}

/// Bouton cerclé de 24 px (« Reconnecter », « Localiser… », « Recharger depuis le disque »).
pub fn outline_button(
    id: impl Into<ElementId>,
    glyph: Option<Lucide>,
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
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.0))
        .h(px(24.0))
        .px(px(8.0))
        .rounded(px(4.0))
        .border_1()
        .border_color(t.hairline)
        .text_role(typography::BUTTON_SM, cx)
        .text_color(if disabled { t.fg_faint } else { t.fg })
        .when(!disabled, |d| d.cursor_pointer().hover(move |s| s.bg(t.panel_hover)))
        .when_some(glyph, |d, g| d.child(Icon::new(g).size(px(12.0))))
        .child(label)
        .when(!disabled, |d| {
            d.on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| cx.stop_propagation()).on_click(move |e, w, cx| {
                cx.stop_propagation();
                on_click(e, w, cx)
            })
        })
        .test_support()
        .into_any_element()
}

/// Taille de texte de l'interface à l'échelle du réglage « Taille du texte » (Apparence) ;
/// telle quelle sans thème. Les vues de ce crate prennent plutôt un rôle de
/// `inser_ui::typography`, ou `typography::scaled` sur une taille de `typography::size`.
pub fn tx(cx: &App, size: f32) -> gpui_kit::Pixels {
    match cx.try_global::<inser_ui::appearance::InserTheme>() {
        Some(_) => typography::scaled(size, cx),
        None => px(size),
    }
}
