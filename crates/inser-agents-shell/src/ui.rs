//! Petites briques communes aux vues racines du mode Agents.

use gpui_kit::{AnyView, App, AppContext as _, Context, IntoElement, ParentElement, Render, SharedString, Styled, Window, div, px};
use inser_ui::TokensExt;
use inser_ui::typography::{self, Typography as _};

/// Vue d'attente : un nom centré en `fg-faint` (emplacement non rempli).
pub struct Placeholder {
    title: SharedString,
}

impl Render for Placeholder {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        stub(self.title.clone(), cx)
    }
}

/// Une vue d'attente.
pub fn placeholder(title: impl Into<SharedString>, cx: &mut App) -> AnyView {
    let title = title.into();
    cx.new(|_| Placeholder { title }).into()
}

/// L'élément d'attente seul.
pub fn stub(title: impl Into<SharedString>, cx: &App) -> gpui_kit::Div {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .text_role(typography::BODY, cx)
        .text_color(cx.tokens().fg_faint)
        .child(title.into())
}

/// Icône qui tourne (lecture en cours) : `animate-spin`, un tour par seconde.
pub fn spinning(id: impl Into<gpui_kit::ElementId>, icon: inser_ui::primitives::Lucide, size: f32) -> gpui_kit::AnyElement {
    use gpui_kit::component::{Icon, Sizable as _};
    let _ = id; // gardé pour les appelants : Spin n'a pas besoin d'id
    inser_ui::primitives::spin(Icon::new(icon).with_size(px(size)), std::time::Duration::from_millis(1000)).into_any_element()
}

