//! Petits éléments partagés des vues du Remote SSH : boutons des dialogues, en-tête de
//! dialogue, lignes de détail, menus flottants. Tokens seulement.

use gpui_kit::prelude::FluentBuilder;
use gpui_kit::component::{Icon, Sizable};
use gpui_kit::{
    AnyElement, App, ClickEvent, Div, ElementId, Hsla, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};
use inser_ui::TokensExt;
use inser_ui::appearance::FONT_MONO;
use inser_ui::typography::{self, Typography as _};
use inser_ui::primitives::{Lucide, dialog_title};

type OnClick = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// Bouton principal d'un dialogue (`primary` de RemoteDialogs.tsx).
pub fn primary_button(id: impl Into<ElementId>, label: impl Into<SharedString>, disabled: bool, cx: &App, on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> AnyElement {
    let t = *cx.tokens();
    let label: SharedString = label.into();
    div()
        .id(id)
        .role(gpui_kit::Role::Button)
        .aria_label(label.clone())
        .flex()
        .flex_none()
        .items_center()
        .h(px(32.0))
        .px(px(12.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(t.hairline)
        .bg(t.panel_active)
        .text_role(typography::BUTTON_PRIMARY, cx)
        .text_color(if disabled { t.fg_faint } else { t.fg })
        .when(!disabled, |d| d.cursor_pointer().hover(move |s| s.bg(t.chrome_hover)).on_click(on_click))
        .child(label)
        .into_any_element()
}

/// Bouton secondaire d'un dialogue.
pub fn secondary_button(id: impl Into<ElementId>, label: impl Into<SharedString>, disabled: bool, cx: &App, on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> AnyElement {
    let t = *cx.tokens();
    let label: SharedString = label.into();
    div()
        .id(id)
        .role(gpui_kit::Role::Button)
        .aria_label(label.clone())
        .flex()
        .flex_none()
        .items_center()
        .h(px(32.0))
        .px(px(12.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(t.hairline)
        .text_role(typography::BUTTON, cx)
        .text_color(if disabled { t.fg_faint } else { t.fg_muted })
        .when(!disabled, |d| {
            d.cursor_pointer().hover(move |s| s.bg(t.chrome_hover).text_color(t.fg)).on_click(on_click)
        })
        .child(label)
        .into_any_element()
}

/// Rangée des boutons, alignés à droite.
pub fn actions(children: Vec<AnyElement>) -> Div {
    div().flex().flex_none().justify_end().gap(px(6.0)).px(px(16.0)).pt(px(4.0)).pb(px(16.0)).children(children)
}

/// En-tête d'un dialogue (posé sur la carte par `dialog_layout`) : icône et titre.
pub fn modal_header(icon: Lucide, color: Hsla, title: impl Into<SharedString>, cx: &App) -> Div {
    let title: SharedString = title.into();
    div()
        .flex()
        .items_center()
        .gap(px(10.0))
        .child(div().flex_none().text_color(color).child(Icon::new(icon).with_size(px(16.0))))
        // Un seul dialogue est rendu à la fois : l'id du titre est unique.
        .child(dialog_title(title.clone(), cx).id("modal-title").role(gpui_kit::Role::Heading).aria_label(title))
}

/// Texte en police mono, 12 px (`typography::CODE_INLINE`).
pub fn mono(text: impl Into<SharedString>, cx: &gpui_kit::App) -> Div {
    div().text_role(typography::CODE_INLINE, cx).child(text.into())
}

/// Ligne d'une liste de définitions (`<dl>`) : terme à largeur fixe, valeur en mono.
pub fn dl_row(term: &str, width: f32, value: impl Into<SharedString>, cx: &App) -> Div {
    let t = *cx.tokens();
    div()
        .flex()
        .gap(px(8.0))
        .child(div().w(px(width)).flex_none().text_color(t.fg_muted).child(SharedString::from(term.to_string())))
        .child(div().min_w_0().flex_1().text_role(typography::CODE_INLINE, cx).text_color(t.fg).child(value.into()))
}

/// Bouton bordé des cartes de connexion et du bandeau (`CardButton`).
pub struct SmallButton {
    id: ElementId,
    icon: Lucide,
    label: SharedString,
    disabled: bool,
    hover_chrome: bool,
    on_click: Option<OnClick>,
}

impl SmallButton {
    pub fn new(id: impl Into<ElementId>, icon: Lucide, label: impl Into<SharedString>) -> Self {
        Self { id: id.into(), icon, label: label.into(), disabled: false, hover_chrome: false, on_click: None }
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Survol sur le châssis (bandeau) plutôt que sur un panneau.
    pub fn on_chrome(mut self) -> Self {
        self.hover_chrome = true;
        self
    }

    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(f));
        self
    }

    pub fn render(self, cx: &App) -> AnyElement {
        let t = *cx.tokens();
        let hover = if self.hover_chrome { t.chrome_hover } else { t.panel_hover };
        div()
            .id(self.id)
            .role(gpui_kit::Role::Button)
            .aria_label(self.label.clone())
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.0))
            .h(px(24.0))
            .px(px(8.0))
            .rounded(px(6.0))
            .border_1()
            .border_color(t.hairline)
            .text_role(typography::BUTTON_SM, cx)
            .text_color(if self.disabled { t.fg_faint } else { t.fg })
            .when(!self.disabled, |d| d.cursor_pointer().hover(move |s| s.bg(hover)))
            .when_some(self.on_click.filter(|_| !self.disabled), |d, f| d.on_click(f))
            .child(Icon::new(self.icon).with_size(px(13.0)))
            .child(self.label)
            .into_any_element()
    }
}

type Run = Box<dyn Fn(&mut Window, &mut App) + 'static>;

/// Entrée d'un menu flottant (shell/Menu.tsx).
pub enum MenuEntry {
    Item { label: SharedString, disabled: bool, run: Run },
    Heading(SharedString),
    Separator,
}

impl MenuEntry {
    pub fn item(label: impl Into<SharedString>, run: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self::Item { label: label.into(), disabled: false, run: Box::new(run) }
    }

    pub fn disabled(label: impl Into<SharedString>) -> Self {
        Self::Item { label: label.into(), disabled: true, run: Box::new(|_, _| {}) }
    }
}

/// Contenu d'un menu : `raised`, ombre flottante, lignes de 28 px.
pub fn menu_body(id: impl Into<ElementId>, entries: Vec<MenuEntry>, close: impl Fn(&mut Window, &mut App) + Clone + 'static, cx: &App) -> gpui_kit::Stateful<Div> {
    let t = *cx.tokens();
    let mut body =
        inser_ui::primitives::floating(cx).id(id).role(gpui_kit::Role::Menu).occlude().min_w(px(224.0)).max_w(px(320.0)).py(px(4.0)).flex().flex_col();
    for (i, entry) in entries.into_iter().enumerate() {
        body = match entry {
            MenuEntry::Separator => body.child(div().my(px(4.0)).h(px(1.0)).bg(t.hairline)),
            MenuEntry::Heading(text) => body.child(
                div()
                    .id(("menu-heading", i))
                    .role(gpui_kit::Role::Heading)
                    .aria_label(text.clone())
                    .px(px(14.0))
                    .pt(px(6.0))
                    .pb(px(4.0))
                    .text_role(typography::MENU_GROUP_LABEL, cx)
                    .text_color(t.fg_muted)
                    .truncate()
                    .child(text),
            ),
            MenuEntry::Item { label, disabled, run } => {
                let close = close.clone();
                body.child(
                    div()
                        .id(("menu-item", i))
                        .role(gpui_kit::Role::MenuItem)
                        .aria_label(label.clone())
                        .mx(px(4.0))
                        .flex()
                        .items_center()
                        .h(px(28.0))
                        .px(px(10.0))
                        .rounded(px(6.0))
                        .text_role(typography::MENU_ITEM, cx)
                        .text_color(if disabled { t.fg_faint } else { t.fg })
                        .when(!disabled, |d| {
                            d.cursor_pointer().hover(move |s| s.bg(t.chrome_hover)).on_click(move |_, window, cx| {
                                close(window, cx);
                                run(window, cx);
                            })
                        })
                        .child(div().truncate().child(label)),
                )
            }
        };
    }
    body
}

/// Action de 22 px d'une ligne de liste, révélée au survol de la ligne (`group`), comme les
/// actions des lignes de la vue Git. Le clic ne remonte pas à la ligne (qui se connecte).
pub fn row_action(
    id: impl Into<ElementId>,
    group: impl Into<SharedString>,
    icon: Lucide,
    label: impl Into<SharedString>,
    cx: &App,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let t = *cx.tokens();
    let label: SharedString = label.into();
    div()
        .flex()
        .flex_none()
        .items_center()
        .opacity(0.0)
        .group_hover(group, |s| s.opacity(1.0))
        .child(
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
                .text_color(t.fg_muted)
                .hover(move |s| s.bg(t.panel_active).text_color(t.fg))
                .child(Icon::new(icon).with_size(px(14.0)))
                .tooltip(tooltip(label))
                .on_click(move |e, window, cx| {
                    cx.stop_propagation();
                    on_click(e, window, cx)
                }),
        )
        .into_any_element()
}

/// Info-bulle simple.
pub fn tooltip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> gpui_kit::AnyView + 'static {
    let text = text.into();
    move |window, cx| inser_ui::primitives::tooltip(text.clone(), window, cx)
}

/// Paragraphe qui se replie, avec des passages en police mono (`(texte, mono, couleur)`).
pub fn rich(parts: Vec<(String, bool, Hsla)>) -> gpui_kit::StyledText {
    let mut text = String::new();
    let mut runs = Vec::new();
    for (part, is_mono, color) in parts {
        text.push_str(&part);
        let family = if is_mono { FONT_MONO } else { inser_ui::appearance::FONT_SANS };
        runs.push(gpui_kit::TextRun {
            len: part.len(),
            font: gpui_kit::font(family),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        });
    }
    gpui_kit::StyledText::new(text).with_runs(runs)
}
