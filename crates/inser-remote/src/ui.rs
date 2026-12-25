//! Petits éléments partagés des vues du Remote SSH : titre, champ et boutons des dialogues, lignes
//! de détail, menus flottants. Tokens seulement.

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::component::{Icon, Sizable};
use gpui_kit::{
    AnyElement, App, ClickEvent, Div, ElementId, Hsla, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};
use inser_ui::TokensExt;
use inser_ui::appearance::FONT_MONO;
use inser_ui::typography::{self, Typography as _};
use inser_ui::primitives::Lucide;
use inser_ui::vscode::{self, Codicon};

type OnClick = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// Bouton principal d'un dialogue : le bouton plein de VS Code. Indisponible, il pâlit sur place.
pub fn primary_button(id: impl Into<ElementId>, label: impl Into<SharedString>, disabled: bool, cx: &App, on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> AnyElement {
    vscode::button(id, label, cx)
        .map(|d| if disabled { d.opacity(0.5).cursor_default() } else { d.on_click(on_click) })
        .into_any_element()
}

/// Bouton secondaire d'un dialogue, à la mesure du principal.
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
        .h(px(26.0))
        .px(px(8.0))
        .rounded(px(vscode::RADIUS_SMALL))
        .border_1()
        .border_color(t.hairline)
        .text_role(typography::BUTTON_SM, cx)
        .text_color(t.fg)
        .map(|d| if disabled { d.opacity(0.5) } else { d.cursor_pointer().hover(move |s| s.bg(t.panel_hover)).on_click(on_click) })
        .child(label)
        .into_any_element()
}

/// Dernière ligne d'un dialogue : une précision à gauche, les boutons à droite.
pub fn footer(hint: Option<AnyElement>, buttons: Vec<AnyElement>, cx: &App) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(12.0))
        .px(px(8.0))
        .pt(px(4.0))
        .pb(px(8.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .pl(px(4.0))
                .text_size(typography::scaled(typography::size::XS, cx))
                .text_color(cx.tokens().fg_faint)
                .children(hint),
        )
        .child(div().flex().flex_none().gap(px(6.0)).children(buttons))
}

/// Titre d'une saisie rapide de VS Code : centré, 30 px. Le témoin d'attente se pose à droite, sans
/// déplacer le titre.
pub fn title(text: impl Into<SharedString>, danger: bool, busy: bool, cx: &App) -> Div {
    let text: SharedString = text.into();
    let t = *cx.tokens();
    div()
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .h(px(30.0))
        .px(px(32.0))
        .when(danger, |d| d.child(Icon::from(Codicon::Error).with_size(px(16.0)).flex_none().text_color(t.danger)))
        .child(
            div()
                // Un seul dialogue est rendu à la fois : l'id du titre est unique.
                .id("modal-title")
                .role(gpui_kit::Role::Heading)
                .aria_label(text.clone())
                .min_w_0()
                .truncate()
                .text_role(typography::BODY, cx)
                .text_color(t.fg)
                .child(text),
        )
        .when(busy, |d| {
            d.child(
                div().absolute().right(px(10.0)).top_0().bottom_0().flex().items_center().text_color(t.fg_muted).child(vscode::spinner(16.0)),
            )
        })
}

/// Cadre d'un champ, comme ceux des vues latérales : 26 px.
pub fn field(cx: &App) -> Div {
    let w = *cx.workbench();
    div()
        .flex()
        .items_center()
        .h(px(26.0))
        .px(px(6.0))
        .rounded(px(vscode::RADIUS_SMALL))
        .bg(w.input)
        .border_1()
        .border_color(w.input_border)
        .text_role(typography::BODY, cx)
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

/// Bouton bordé du bandeau (`CardButton`).
pub struct SmallButton {
    id: ElementId,
    icon: Lucide,
    label: SharedString,
    busy: bool,
    hover_chrome: bool,
    on_click: Option<OnClick>,
}

impl SmallButton {
    pub fn new(id: impl Into<ElementId>, icon: Lucide, label: impl Into<SharedString>) -> Self {
        Self { id: id.into(), icon, label: label.into(), busy: false, hover_chrome: false, on_click: None }
    }

    /// Son action est en cours : l'icône tourne, le clic attend.
    pub fn busy(mut self, busy: bool) -> Self {
        self.busy = busy;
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
            .text_color(if self.busy { t.fg_muted } else { t.fg })
            .when(!self.busy, |d| d.cursor_pointer().hover(move |s| s.bg(hover)))
            .when_some(self.on_click.filter(|_| !self.busy), |d, f| d.on_click(f))
            .child(if self.busy { vscode::spinner(13.0).into_any_element() } else { Icon::new(self.icon).with_size(px(13.0)).into_any_element() })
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

/// Côté d'une action de ligne, et l'interstice entre deux.
const ROW_ACTION: f32 = 20.0;
const ROW_ACTION_GAP: f32 = 2.0;

/// Action de 20 px d'une ligne de liste ([`list_row`]). Le clic ne remonte pas à la ligne.
pub fn row_action(
    id: impl Into<ElementId>,
    icon: impl Into<Icon>,
    label: impl Into<SharedString>,
    cx: &App,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let t = *cx.tokens();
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
        .size(px(ROW_ACTION))
        .rounded(px(vscode::RADIUS_SMALL))
        .cursor_pointer()
        .text_color(t.fg_muted)
        .hover(move |s| s.bg(t.chrome_hover).text_color(t.fg))
        .child(icon.into().with_size(px(16.0)))
        .tooltip(tooltip(label))
        .on_click(move |e, window, cx| {
            cx.stop_propagation();
            on_click(e, window, cx)
        })
        .test_support()
        .into_any_element()
}

/// Une ligne de 22 px de l'explorateur distant et ses actions, à droite. `pinned` : toujours
/// montrées ; sinon au survol, et c'est seulement alors qu'elles prennent leur place au texte.
pub fn list_row(id: impl Into<SharedString>, actions: Vec<AnyElement>, pinned: bool, cx: &App) -> gpui_kit::Stateful<Div> {
    let t = *cx.tokens();
    let id: SharedString = id.into();
    let room = px(8.0 + actions.len() as f32 * (ROW_ACTION + ROW_ACTION_GAP));
    div()
        .id(id.clone())
        .group(id.clone())
        .relative()
        .mx(px(4.0))
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.0))
        .h(px(vscode::ROW))
        .min_w_0()
        .pl(px(8.0))
        .pr(if pinned { room } else { px(8.0) })
        .rounded(px(vscode::RADIUS_SMALL))
        .hover(move |s| s.bg(t.chrome_hover).pr(room))
        .child(
            div()
                .absolute()
                .right(px(2.0))
                .top_0()
                .bottom_0()
                .flex()
                .items_center()
                .gap(px(ROW_ACTION_GAP))
                .when(!pinned, |d| d.opacity(0.0).group_hover(id, |s| s.opacity(1.0)))
                .children(actions),
        )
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
