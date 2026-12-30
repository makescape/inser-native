//! Briques des pages de réglages du mode Agents (`settings/ui.tsx`, DESIGN.md « Réglages ») :
//! en-tête de page, section titrée, groupe de lignes sur fond `group` (séparateurs fins, sans
//! contour), étiquette, boutons, champs, interrupteur, liste déroulante, états (chargement,
//! échec, refus), confirmation en ligne.

use inser_ui::control::{Control, ControlStyle as _};
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::component::input::{InputState};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::base::text::{TextView, TextViewStyle};
use gpui_kit::{
    Anchor as Corner, Animation, AnimationExt as _, AnyElement, App, ClickEvent, Div, ElementId, Entity, FocusHandle,
    Focusable as _, Hsla, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Pixels, RenderOnce, Rgba, SharedString,
    StatefulInteractiveElement, Styled, Window, anchored, deferred, div, point, px, relative,
};
use inser_agents::settings::setup::{EngineStatus, StatusDot};
use inser_agents::settings::pages::{NamedPage, SettingsPage};
use inser_agents::store::AgentsStore;
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::appearance::FONT_MONO;
use inser_ui::primitives::{FocusRing, Lucide, floating, focus_ring_for};
use inser_ui::typography::{self, Typography as _, size};
use inser_ui::tokens::mix;
use inser_ui::{InserTheme, Tokens, TokensExt};

use super::copy::use_copy;
use super::provider_icon::provider_icon;
use crate::theme::alpha;

/// Id du titre de la page affichée : le panneau des réglages s'en sert comme nom.
pub const PAGE_TITLE_ID: &str = "agents-settings-title";

/// Le facteur de densité (`--density`).
pub fn density(cx: &App) -> f32 {
    InserTheme::get(cx).appearance.density.scale()
}

/// Taille de texte en px (à l'échelle 1), à l'échelle de la taille du texte
/// (`typography::scaled`). Pour un nouveau texte, préférer un rôle de `inser_ui::typography`,
/// ou une taille de `typography::size`.
pub fn text(size: f32, cx: &App) -> Pixels {
    typography::scaled(size, cx)
}

/// Poignée de focus d'un élément sans vue propre, gardée tant qu'il est rendu (clé : son id).
/// Un arrêt de Tab.
pub fn keyed_focus(id: &ElementId, window: &mut Window, cx: &mut App) -> FocusHandle {
    window.use_keyed_state(ElementId::Name(format!("{id:?}-focus").into()), cx, |_, cx| cx.focus_handle().tab_stop(true)).read(cx).clone()
}

/// Pose la poignée de focus (arrêt de Tab tant que l'élément est actif) et l'anneau commun au
/// clavier, intérieur ([`focus_ring`](inser_ui::primitives::focus_ring)) : un contrôle sans
/// fond ou sur un fond que l'accent domine, libellé à 2 px au moins du bord. Pour un contrôle
/// à fond plein ou sous sa propre bordure, voir [`focusable_ring`].
pub fn focusable<E: InteractiveElement>(el: E, focus: &FocusHandle, enabled: bool, cx: &App) -> E {
    focusable_ring(el, focus, enabled, FocusRing::Plain, cx)
}

/// [`focusable`] avec la variante d'anneau du contrôle (bordure, fond plein, interrupteur).
pub fn focusable_ring<E: InteractiveElement>(el: E, focus: &FocusHandle, enabled: bool, ring: FocusRing, cx: &App) -> E {
    let accent = cx.tokens().accent;
    el.track_focus(&focus.clone().tab_stop(enabled)).focus_visible(move |s| s.shadow(focus_ring_for(ring, accent)))
}

type BuildFocused = Box<dyn FnOnce(FocusHandle, &mut Window, &mut App) -> AnyElement>;

/// Un élément focalisable construit hors d'une vue : sa poignée de focus est gardée par son id.
#[derive(IntoElement)]
pub struct WithFocus {
    id: ElementId,
    build: BuildFocused,
}

impl WithFocus {
    pub fn new(id: impl Into<ElementId>, build: impl FnOnce(FocusHandle, &mut Window, &mut App) -> AnyElement + 'static) -> Self {
        Self { id: id.into(), build: Box::new(build) }
    }
}

impl RenderOnce for WithFocus {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = keyed_focus(&self.id, window, cx);
        (self.build)(focus, window, cx)
    }
}

/// Les actions d'une ligne qui n'apparaissent qu'au survol (`group-hover`) : visibles aussi
/// quand le focus est dedans (`group-focus-within`), sinon Tab tomberait sur des boutons invisibles.
#[derive(IntoElement)]
pub struct RowActions {
    id: ElementId,
    group: SharedString,
    children: Vec<AnyElement>,
}

impl RowActions {
    pub fn new(id: impl Into<ElementId>, group: impl Into<SharedString>) -> Self {
        Self { id: id.into(), group: group.into(), children: Vec::new() }
    }
}

impl ParentElement for RowActions {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for RowActions {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = window
            .use_keyed_state(ElementId::Name(format!("{:?}-within", self.id).into()), cx, |_, cx| cx.focus_handle().tab_stop(false))
            .read(cx)
            .clone();
        let within = focus.contains_focused(window, cx);
        let group = self.group;
        div()
            .id(self.id)
            .track_focus(&focus)
            .flex()
            .items_center()
            .gap(px(2.0))
            .when(!within, |d| d.opacity(0.0).group_hover(group, |s| s.opacity(1.0)))
            .children(self.children)
    }
}

/// Échappe un texte brut pour le `TextView` Markdown : toute ponctuation ASCII protégée, les
/// espaces de tête gardés (insécables), un retour à la ligne forcé par ligne.
pub fn plain_markdown(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + text.len() / 4);
    for (i, line) in text.lines().enumerate() {
        if i > 0 {
            out.push_str("\\\n");
        }
        let body = line.trim_start_matches([' ', '\t']);
        for c in line[..line.len() - body.len()].chars() {
            out.push_str(if c == '\t' { "\u{a0}\u{a0}\u{a0}\u{a0}" } else { "\u{a0}" });
        }
        if body.is_empty() {
            out.push('\u{a0}');
        }
        for c in body.chars() {
            if c.is_ascii_punctuation() {
                out.push('\\');
            }
            out.push(c);
        }
    }
    out
}

/// Id d'un enfant : `parent-suffixe`.
pub fn id_child(parent: &ElementId, suffix: &str) -> ElementId {
    ElementId::Name(format!("{parent:?}-{suffix}").into())
}

/// Texte sélectionnable (`select-text`) : la police, la taille et la couleur du parent ;
/// copie par sélection, comme l'original.
pub fn selectable(id: impl Into<ElementId>, text: &str, _cx: &App) -> AnyElement {
    Selectable { id: id.into(), text: plain_markdown(text) }.into_any_element()
}

#[derive(IntoElement)]
struct Selectable {
    id: ElementId,
    text: String,
}

impl RenderOnce for Selectable {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        // Le style explicite coupe l'héritage du `TextView` : la couleur du parent est reprise ici.
        let color = window.text_style().color;
        let accent = cx.tokens().accent;
        TextView::markdown(self.id, self.text)
            .style(
                TextViewStyle::default()
                    .with_foreground(color)
                    .with_selection(alpha(accent, 0.35).into())
                    .with_paragraph_gap(gpui_kit::rems(0.0)),
            )
            .selectable(true)
    }
}

/// Titre et phrase d'aide de la page, avec `aside` à droite.
pub fn page_head(title: impl Into<SharedString>, help: impl IntoElement, aside: Option<AnyElement>, cx: &App) -> Div {
    let t = cx.tokens();
    let title: SharedString = title.into();
    div()
        .mb(px(18.0 * density(cx)))
        .flex()
        .items_end()
        .justify_between()
        .gap(px(16.0))
        .child(
            div()
                .min_w_0()
                .child(
                    div()
                        .id(PAGE_TITLE_ID)
                        .role(gpui_kit::Role::Heading)
                        .aria_label(title.clone())
                        .text_role(typography::SETTINGS_TITLE, cx)
                        .text_color(t.fg)
                        .child(title),
                )
                .child(
                    div()
                        .mt(px(3.0))
                        .max_w(px(60.0 * 7.0))
                        .text_role(typography::ROW_TITLE, cx)
                        .text_color(t.fg_muted)
                        .child(help),
                ),
        )
        .children(aside)
}

const GROUP_RADIUS: f32 = 12.0;
/// Retrait du fond de survol d'une ligne cliquable par rapport au bord de son groupe.
pub const ROW_INSET: f32 = 4.0;

/// Ligne cliquable d'un [`group`] : son fond de survol se pose en retrait, avec un arrondi qui suit
/// celui du groupe. Bord à bord, il montrerait des coins carrés : GPUI rogne toujours en rectangle
/// (`overflow_hidden`), même un conteneur arrondi. `min_h`, `x` et `y` se comptent depuis le bord du
/// groupe, comme pour [`row`] ; pas de `w_full`, la marge ferait déborder la ligne.
pub fn clickable_row<E: Styled + InteractiveElement>(el: E, min_h: f32, x: f32, y: f32, cx: &App) -> E {
    let hover = cx.tokens().group_hover;
    inset_row(el, min_h, x, y).cursor_pointer().hover(move |s| s.bg(hover))
}

/// La place d'une [`clickable_row`], sans survol ni curseur : une ligne inerte garde la même.
fn inset_row<E: Styled>(el: E, min_h: f32, x: f32, y: f32) -> E {
    el.m(px(ROW_INSET)).min_h(px(min_h - 2.0 * ROW_INSET)).px(px(x - ROW_INSET)).py(px(y - ROW_INSET)).rounded(px(GROUP_RADIUS - ROW_INSET))
}

/// Groupe de lignes : fond un cran plus clair que le panneau, filet entre les lignes.
pub fn group(rows: impl IntoIterator<Item = AnyElement>, cx: &App) -> Div {
    let t = *cx.tokens();
    div().flex().flex_col().overflow_hidden().rounded(px(GROUP_RADIUS)).bg(t.group).children(
        rows.into_iter().enumerate().map(move |(i, row)| div().when(i > 0, |d| d.border_t_1().border_color(t.group_line)).child(row)),
    )
}

/// Section d'une page : titre (`typography::SECTION_HEADER` : 12 px medium), note discrète à droite, puis son contenu. `first` : pas
/// de marge au-dessus (la première section de la page).
pub fn section(
    id: impl Into<ElementId>,
    title: impl Into<SharedString>,
    aside: Option<AnyElement>,
    first: bool,
    content: impl IntoElement,
    cx: &App,
) -> gpui_kit::Stateful<Div> {
    let t = cx.tokens();
    let d = density(cx);
    let title: SharedString = title.into();
    div()
        .id(id)
        .when(!first, |s| s.mt(px(32.0 * d)))
        .child(
            div()
                .mx(px(2.0))
                .mb(px(10.0 * d))
                .flex()
                .items_start()
                .justify_between()
                .gap(px(12.0))
                .child(
                    div()
                        .id("section-title")
                        .role(gpui_kit::Role::Heading)
                        .aria_label(title.clone())
                        .text_role(typography::SECTION_HEADER, cx)
                        .text_color(t.fg)
                        .child(title),
                )
                .when_some(aside, |s, aside| s.child(div().min_w_0().text_size(typography::scaled(size::XS, cx)).text_color(t.fg_faint).child(aside))),
        )
        .child(content)
}

/// Petite étiquette grise (« par défaut », « rapide »).
pub fn tag(label: impl Into<SharedString>, cx: &App) -> Div {
    let t = cx.tokens();
    div()
        .flex_none()
        .flex()
        .items_center()
        .h(px(18.0))
        .rounded(px(5.0))
        .bg(t.fills().field)
        .px(px(6.0))
        .text_role(typography::BADGE, cx)
        .text_color(t.fg_muted)
        .whitespace_nowrap()
        .child(label.into())
}

/// Point de statut de 6 px d'un moteur (connecté, à reconnecter, non installé, inconnu).
pub fn dot(dot: StatusDot, cx: &App) -> Div {
    let t = cx.tokens();
    let d = div().flex_none().size(px(6.0)).rounded_full();
    match dot {
        StatusDot::Ok => d.bg(t.git_added),
        StatusDot::Warn => d.bg(t.diag_warning),
        StatusDot::Missing => d.border(px(1.25)).border_color(t.fg_faint),
        StatusDot::Unknown => d.bg(alpha(t.fg_faint, 0.5)),
    }
}

/// Statut d'un moteur : point et libellé (jaune pour un compte à reconnecter), détail en
/// info-bulle ; `extra` suit le libellé.
pub fn status_line(id: impl Into<ElementId>, status: &EngineStatus, extra: Option<AnyElement>, cx: &App) -> AnyElement {
    let t = cx.tokens();
    let title = status.title.clone();
    div()
        .id(id)
        .role(gpui_kit::Role::Label)
        .aria_label(status.label.clone())
        .flex()
        .min_w_0()
        .items_center()
        .gap(px(7.0))
        .text_size(typography::scaled(size::XS, cx))
        .text_color(t.fg_muted)
        .child(dot(status.dot, cx))
        .child(
            div()
                .min_w_0()
                .truncate()
                .child(
                    div()
                        .when(status.dot == StatusDot::Warn, |d| d.text_color(t.diag_warning))
                        .child(status.label.clone()),
                )
                .children(extra),
        )
        .when_some(title, |d, title| d.tooltip(move |w, cx| inser_ui::primitives::tooltip(title.clone(), w, cx)))
        .into_any_element()
}

/// Ton d'un bouton des réglages ; jamais d'aplat d'accent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Tone {
    #[default]
    Default,
    Raised,
    Ghost,
    Warn,
    Danger,
}

type OnClick = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// Bouton de 26 px des réglages.
#[derive(IntoElement)]
pub struct Button {
    id: ElementId,
    tone: Tone,
    icon: Option<Lucide>,
    label: Option<SharedString>,
    title: Option<SharedString>,
    name: Option<SharedString>,
    description: Option<SharedString>,
    disabled: bool,
    /// Une règle le tient : il garde le clavier, dit pourquoi, et ne fait rien.
    lock: Option<SharedString>,
    focus: Option<FocusHandle>,
    on_click: Option<OnClick>,
    children: Vec<AnyElement>,
}

impl Button {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            tone: Tone::Default,
            icon: None,
            label: None,
            title: None,
            name: None,
            description: None,
            disabled: false,
            lock: None,
            focus: None,
            on_click: None,
            children: Vec::new(),
        }
    }

    /// Verrouillé par une règle (`Some` : la raison) : atteignable au clavier, sans effet.
    pub fn locked(mut self, reason: Option<impl Into<SharedString>>) -> Self {
        self.lock = reason.map(Into::into);
        self
    }

    pub fn tone(mut self, tone: Tone) -> Self {
        self.tone = tone;
        self
    }

    pub fn icon(mut self, icon: Lucide) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// Nom accessible, pour un bouton dont le contenu n'est fait que d'enfants ; par défaut
    /// son libellé, sinon son info-bulle.
    pub fn name(mut self, name: impl Into<SharedString>) -> Self {
        self.name = Some(name.into());
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Ce que fait le bouton, lu par l'accessibilité après son nom.
    pub fn description(mut self, description: impl Into<SharedString>) -> Self {
        self.description = Some(description.into());
        self
    }

    pub fn track_focus(mut self, focus: &FocusHandle) -> Self {
        self.focus = Some(focus.clone());
        self
    }

    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }
}

impl ParentElement for Button {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

/// Fond, texte, survol (fond, texte) d'un ton.
fn tone_colors(tone: Tone, t: &Tokens) -> (Option<Rgba>, Rgba, Option<Rgba>, Rgba) {
    match tone {
        Tone::Default => (Some(t.fills().button), t.fg_soft, Some(t.fills().button_hover), t.fg),
        Tone::Raised => (Some(t.fills().strong), t.fg, Some(t.fills().strong_hover), t.fg),
        Tone::Ghost => (None, t.fg_muted, Some(t.panel_hover), t.fg),
        Tone::Warn => (Some(alpha(t.diag_warning, 0.12)), t.diag_warning, Some(alpha(t.diag_warning, 0.18)), t.diag_warning),
        Tone::Danger => (None, t.diag_error, Some(alpha(t.danger, 0.12)), t.diag_error),
    }
}

impl RenderOnce for Button {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = *cx.tokens();
        let (bg, fg, hover_bg, hover_fg) = tone_colors(self.tone, &t);
        let lock = self.lock;
        let disabled = self.disabled && lock.is_none();
        let still = disabled || lock.is_some();
        // Un vrai bouton : arrêt de Tab, Entrée / Espace l'activent (le clic clavier de GPUI).
        let focus = self.focus.clone().unwrap_or_else(|| keyed_focus(&self.id, window, cx));
        let name = self.name.or_else(|| self.label.clone()).or_else(|| self.title.clone());
        let name = match (&name, &lock) {
            (Some(name), Some(why)) => Some(SharedString::from(format!("{name} · {why}"))),
            _ => name,
        };
        let (icon, title) = (if lock.is_some() { Some(Lucide::Lock) } else { self.icon }, lock.or(self.title));
        // À fond (Default, Raised, Warn) : bande du libellé, l'accent seul n'y tient pas 3:1 partout.
        // Libellé à 5 px du bord (26 px, interligne 16), au-delà des 4 px de la variante.
        let ring = if bg.is_some() { FocusRing::OnFill(fg) } else { FocusRing::Plain };
        // Observé avant la poignée : le banc de test voit le focus du bouton.
        focusable_ring(div().id(self.id).test_support(), &focus, !disabled, ring, cx)
            .role(gpui_kit::Role::Button)
            .when_some(name, |d, name| d.aria_label(name))
            .when_some(self.description, |d, description| d.aria_description(description))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(6.0))
            .control(Control::LG, (26.0, 6.0), cx)
            .px(px(10.0))
            // Bouton de 26 px : le petit bouton (12 / 16 px).
            .text_role(typography::BUTTON_SM, cx)
            .whitespace_nowrap()
            .text_color(fg)
            .when_some(bg, |d, bg| d.bg(bg))
            .when(still, |d| d.opacity(0.5))
            .when(!still, |d| {
                d.cursor_pointer().hover(move |s| {
                    let s = s.text_color(hover_fg);
                    match hover_bg {
                        Some(bg) => s.bg(bg),
                        None => s,
                    }
                })
            })
            .when_some(icon, |d, icon| d.child(Icon::new(icon).with_size(px(13.0))))
            .when_some(self.label, |d, label| d.child(label))
            .children(self.children)
            .when_some(title, |d, title| d.tooltip(move |w, cx| inser_ui::primitives::tooltip(title.clone(), w, cx)))
            .when_some(self.on_click.filter(|_| !still), |d, f| d.on_click(move |e, w, cx| f(e, w, cx)))
    }
}

/// Bouton icône de 24 px (actions d'une ligne).
pub fn row_icon_button(
    id: impl Into<ElementId>,
    icon: Lucide,
    label: impl Into<SharedString>,
    disabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    _cx: &App,
) -> AnyElement {
    let id: ElementId = id.into();
    let label: SharedString = label.into();
    WithFocus::new(id.clone(), move |focus, _, cx| {
        let t = *cx.tokens();
        focusable(div().id(id), &focus, !disabled, cx)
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
            .child(Icon::new(icon).with_size(px(13.0)))
            .into_any_element()
    })
    .into_any_element()
}

/// Barre de progression indéterminée (installation : le contrat ne pousse pas d'avancement).
pub fn progress(id: impl Into<ElementId>, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    div()
        .flex_none()
        .relative()
        .h(px(3.0))
        .w(px(120.0))
        .overflow_hidden()
        .rounded_full()
        .bg(t.hairline)
        .child(
            div().absolute().top_0().h_full().w(relative(0.4)).rounded_full().bg(t.fg_muted).with_animation(
                id,
                Animation::new(Duration::from_millis(1400)).repeat(),
                |d, delta| d.left(relative(-0.4 + 1.4 * delta)),
            ),
        )
        .into_any_element()
}

/// Une commande ou un lien en mono, sélectionnable, avec un bouton Copier.
#[derive(IntoElement)]
pub struct CopyLine {
    id: ElementId,
    value: SharedString,
    label: SharedString,
    prompt: bool,
}

impl CopyLine {
    pub fn new(id: impl Into<ElementId>, value: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self { id: id.into(), value: value.into(), label: label.into(), prompt: false }
    }

    /// Préfixe `>` (une commande).
    pub fn prompt(mut self, prompt: bool) -> Self {
        self.prompt = prompt;
        self
    }
}

impl RenderOnce for CopyLine {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = *cx.tokens();
        let copy = use_copy(ElementId::Name(format!("{:?}-copy", self.id).into()), window, cx);
        let copied = copy.read(cx).copied();
        let value = self.value.clone();
        div()
            .id(self.id)
            .flex()
            .h(px(34.0))
            .min_w_0()
            .items_center()
            .gap(px(8.0))
            .rounded(px(8.0))
            .bg(t.panel)
            .pr(px(4.0))
            .pl(px(12.0))
            .text_role(typography::CODE_INLINE, cx)
            .when(self.prompt, |d| d.child(div().text_color(t.fg_faint).child(">")))
            .child(div().min_w_0().flex_1().overflow_hidden().whitespace_nowrap().text_color(t.fg_soft).child(self.value))
            .child(row_icon_button(
                "copy",
                if copied { Lucide::Check } else { Lucide::Copy },
                if copied { SharedString::from(tr("Copied", "Copié")) } else { self.label },
                false,
                move |_, _, cx| copy.update(cx, |c, cx| c.copy(&value, cx)),
                cx,
            ))
    }
}

/// Logo d'un moteur dans une tuile (30 px dans la liste, 40 px en tête de page).
pub fn engine_tile(engine: &str, large: bool, cx: &App) -> AnyElement {
    let t = cx.tokens();
    let (size, radius, icon) = if large { (40.0, 10.0, 22.0) } else { (30.0, 8.0, 17.0) };
    div()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .size(px(size))
        .rounded(px(radius))
        .bg(t.panel_active)
        .text_color(t.fg)
        .child(provider_icon(engine, icon, t.fg, cx))
        .into_any_element()
}

/// Ligne d'un groupe : 48 px au moins, contenu à gauche, actions à droite.
pub fn row() -> Div {
    div().flex().min_h(px(48.0)).items_center().gap(px(12.0)).px(px(14.0)).py(px(8.0))
}

/// Champ de saisie des réglages (30 px, fond `chrome`, sans filet ni anneau au focus).
pub fn field(input: &Entity<InputState>, window: &Window, cx: &App) -> Div {
    let t = *cx.tokens();
    let focused = input.focus_handle(cx).is_focused(window);
    div()
        .control(Control::LG, (30.0, 6.0), cx)
        .min_w_0()
        .flex()
        .items_center()
        .bg(t.fills().field)
        .px(px(10.0))
        .text_role(typography::INPUT, cx)
        .text_color(t.fg)
        .when(!focused, |d| d.hover(move |s| s.bg(t.chrome_hover)))
        .child(inser_ui::field::bare_input(input, typography::INPUT, cx).w_full())
}

/// Échap dans un champ annule sans quitter la page (le panneau ne voit pas l'événement).
pub fn on_escape(cancel: impl Fn(&mut Window, &mut App) + 'static) -> impl Fn(&KeyDownEvent, &mut Window, &mut App) + 'static {
    move |e, window, cx| {
        if e.keystroke.key == "escape" {
            cx.stop_propagation();
            cancel(window, cx);
        }
    }
}

/// Ligne d'état d'un groupe : chargement, liste vide.
pub fn pending(message: impl Into<SharedString>, cx: &App) -> AnyElement {
    row().text_color(cx.tokens().fg_muted).child(div().min_w_0().flex_1().child(message.into())).into_any_element()
}

/// Lecture en échec : message du harness tel quel, et « Réessayer ».
pub fn failed(
    id: impl Into<ElementId>,
    what: &str,
    error: &str,
    retry: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let t = cx.tokens();
    let id: ElementId = id.into();
    let message = tr_format!("{what}: {error}", "{what} : {error}");
    row()
        .child(
            div()
                .id(id_child(&id, "message"))
                .role(gpui_kit::Role::Label)
                .aria_label(message.clone())
                .min_w_0()
                .flex_1()
                .text_color(t.diag_error)
                .child(selectable(id_child(&id, "error"), &message, cx)),
        )
        .child(Button::new(id).label(tr("Retry", "Réessayer")).on_click(retry))
        .into_any_element()
}

/// Bandeau du refus de la dernière action, tel que le harness l'a dit, avec « Masquer ».
pub fn action_error(
    id: impl Into<ElementId>,
    error: Option<&str>,
    on_dismiss: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Option<AnyElement> {
    let error = error.filter(|e| !e.is_empty())?;
    let t = cx.tokens();
    let id: ElementId = id.into();
    Some(
        div()
            .mb(px(24.0))
            .flex()
            .items_start()
            .gap(px(10.0))
            .rounded(px(12.0))
            .bg(t.group)
            .px(px(14.0))
            .py(px(10.0))
            .child(div().mt(px(2.0)).flex_none().text_color(t.diag_error).child(Icon::new(Lucide::CircleAlert).with_size(px(15.0))))
            .child(
                div()
                    .id(id_child(&id, "message"))
                    .role(gpui_kit::Role::Label)
                    .aria_label(error.to_string())
                    .min_w_0()
                    .flex_1()
                    .text_color(t.fg)
                    .child(selectable(id_child(&id, "text"), error, cx))
                    .test_support(),
            )
            .child(row_icon_button(id, Lucide::X, tr("Dismiss", "Masquer"), false, on_dismiss, cx))
            .into_any_element(),
    )
}

/// Phrase de `FlagNote` (pure) : `None` quand le drapeau est appliqué ou inconnu.
pub fn flag_note_text(flag: &str, what: &str, view: Option<&inser_agents::harness::FlagView>) -> Option<String> {
    let (prefix, suffix) = flag_note_parts(what, view)?;
    Some(format!("{prefix}{flag}{suffix}"))
}

/// Le nom technique du drapeau reste au milieu de la phrase, en monospace dans la vue.
fn flag_note_parts(what: &str, view: Option<&inser_agents::harness::FlagView>) -> Option<(String, String)> {
    let view = view.filter(|v| !v.on)?;
    let prefix = tr_format!("{what} requires the flag ", "{what} est derrière le drapeau ");
    let tail = if view.next {
        tr(
            ", enabled for the next launch. It will take effect when the harness restarts.",
            ", allumé pour le prochain démarrage : il s'applique quand le harness se relance.",
        ).to_string()
    } else {
        let default = if view.source == inser_agents::harness::FlagSource::Default { tr(" (default)", " (son défaut)") } else { "" };
        tr_format!(
            ", disabled on this machine{default}. The harness reads it at startup. Enable it and restart the harness.",
            ", éteint sur cette machine{default}. Le harness le lit à son ouverture : allume-le, puis relance le harness."
        )
    };
    Some((prefix, tail))
}

/// Un module expérimental derrière un drapeau éteint (ou allumé pour le prochain démarrage
/// seulement) : encadré d'information et renvoi vers « Drapeaux ». Rien tant que les drapeaux
/// ne sont pas lus ; rien non plus quand le drapeau est appliqué. Demande les drapeaux au
/// premier rendu.
#[derive(IntoElement)]
pub struct FlagNote {
    flag: SharedString,
    what: SharedString,
}

impl FlagNote {
    pub fn new(flag: impl Into<SharedString>, what: impl Into<SharedString>) -> Self {
        Self { flag: flag.into(), what: what.into() }
    }
}

impl RenderOnce for FlagNote {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let store = AgentsStore::global(cx);
        let asked = window.use_keyed_state(SharedString::from(format!("flag-note-{}", self.flag)), cx, |_, _| false);
        if !*asked.read(cx) {
            asked.update(cx, |a, _| *a = true);
            let s = store.clone();
            cx.defer(move |cx| s.update(cx, |s, cx| s.load_flags(false, cx)).detach());
        }
        let t = *cx.tokens();
        let view = store.read(cx).flags.flags.as_ref().and_then(|f| f.iter().find(|f| f.name == self.flag.as_ref()).cloned());
        let Some((prefix, suffix)) = flag_note_parts(&self.what, view.as_ref()) else { return div().into_any_element() };
        div()
            .mb(px(24.0))
            .flex()
            .items_start()
            .gap(px(10.0))
            .rounded(px(12.0))
            .bg(t.group)
            .px(px(14.0))
            .py(px(10.0))
            .child(div().mt(px(2.0)).flex_none().text_color(t.fg_muted).child(Icon::new(Lucide::Info).with_size(px(15.0))))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .text_role(typography::ROW_TITLE, cx)
                    .child(inser_ui::text::with_mono(
                        &[(&prefix, false), (&self.flag, true), (&suffix, false)],
                        t.fg_soft.into(),
                    )),
            )
            .child(Button::new("flag-note-open").tone(Tone::Ghost).icon(Lucide::ArrowUpRight).label(tr("Flags", "Drapeaux")).on_click(move |_, _, cx| {
                store.update(cx, |s, cx| s.show_settings_page(SettingsPage::Named(NamedPage::Flags), cx));
            }))
            .into_any_element()
    }
}

/// Le fichier du module ne s'est pas lu : rien n'en est appliqué ; l'enregistrer le garde à côté.
pub fn refused_file(reason: Option<&str>, file: &str, cx: &App) -> AnyElement {
    let t = cx.tokens();
    let message = reason.map(str::to_string).unwrap_or_else(|| tr_format!("{file} rejected", "{file} refusé"));
    row()
        .items_start()
        .child(div().mt(px(2.0)).flex_none().text_color(t.diag_error).child(Icon::new(Lucide::CircleAlert).with_size(px(15.0))))
        .child(
            div()
                .min_w_0()
                .flex_1()
                .child(
                    div()
                        .id(SharedString::from(format!("refused-{file}-message")))
                        .role(gpui_kit::Role::Label)
                        .aria_label(message.clone())
                        .text_color(t.diag_error)
                        .child(selectable(SharedString::from(format!("refused-{file}")), &message, cx)),
                )
                .child(
                    div()
                        .mt(px(1.0))
                        .text_size(typography::scaled(size::XS, cx))
                        .text_color(t.fg_muted)
                        .child(tr(
                            "No changes from this file were applied. Saving here replaces it. The original is kept alongside it (",
                            "Rien n'en est appliqué. Enregistrer depuis cette page remplace le fichier ; l'actuel est gardé à côté (",
                        ))
                        .child(div().font_family(FONT_MONO).child(".illisible"))
                        .child(")."),
                ),
        )
        .into_any_element()
}

/// Refus d'une action, en ligne dans le groupe ou le formulaire d'où elle est partie.
pub fn inline_error(
    id: impl Into<ElementId>,
    error: Option<&str>,
    on_dismiss: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Option<AnyElement> {
    let error = error.filter(|e| !e.is_empty())?;
    let t = cx.tokens();
    let id: ElementId = id.into();
    Some(
        div()
            .flex()
            .items_start()
            .gap(px(8.0))
            .child(
                div()
                    .id(id_child(&id, "message"))
                    .role(gpui_kit::Role::Label)
                    .aria_label(error.to_string())
                    .min_w_0()
                    .flex_1()
                    .text_size(typography::scaled(size::XS, cx))
                    .text_color(t.diag_error)
                    .child(selectable(id_child(&id, "text"), error, cx)),
            )
            .child(row_icon_button(id, Lucide::X, tr("Dismiss", "Masquer"), false, on_dismiss, cx))
            .into_any_element(),
    )
}

/// Confirmation en ligne d'une action qui ne se rattrape pas : la conséquence réelle, Annuler,
/// puis l'action. Échap annule. Raccourci de [`Confirm`] (focus sur Annuler à l'ouverture) ;
/// `cancel_focus` : la poignée d'Annuler si la page veut la garder.
#[allow(clippy::too_many_arguments)]
pub fn confirm(
    id: &str,
    message: impl Into<SharedString>,
    action: impl Into<SharedString>,
    busy: bool,
    cancel_focus: Option<&FocusHandle>,
    on_cancel: impl Fn(&mut Window, &mut App) + 'static,
    on_confirm: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    _cx: &App,
) -> AnyElement {
    Confirm::new(id, message, action)
        .busy(busy)
        .when_some(cancel_focus, |c, f| c.cancel_focus(f))
        .on_cancel(on_cancel)
        .on_confirm(on_confirm)
        .into_any_element()
}

type OnCancel = Rc<dyn Fn(&mut Window, &mut App)>;

/// Ce que garde une confirmation ouverte : ses deux boutons, d'où venait le focus.
struct ConfirmState {
    cancel: FocusHandle,
    action: FocusHandle,
    opened: bool,
    from: Option<FocusHandle>,
}

/// Confirmation en ligne (`Confirm` de settings/ui.tsx, `role="alertdialog"`) : le focus va à
/// Annuler (ou à l'action, `focus_action`) à l'ouverture ; Échap et Annuler la ferment et
/// rendent le focus à ce qui l'avait.
#[derive(IntoElement)]
pub struct Confirm {
    id: SharedString,
    message: SharedString,
    action: SharedString,
    icon: Option<Lucide>,
    busy: bool,
    focus_action: bool,
    cancel_focus: Option<FocusHandle>,
    on_cancel: Option<OnCancel>,
    on_confirm: Option<OnClick>,
    children: Vec<AnyElement>,
}

impl Confirm {
    pub fn new(id: &str, message: impl Into<SharedString>, action: impl Into<SharedString>) -> Self {
        Self {
            id: SharedString::from(id.to_string()),
            message: message.into(),
            action: action.into(),
            icon: None,
            busy: false,
            focus_action: false,
            cancel_focus: None,
            on_cancel: None,
            on_confirm: None,
            children: Vec::new(),
        }
    }

    /// Icône du bouton d'action (`Trash2`, `ShieldOff`).
    pub fn icon(mut self, icon: Lucide) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn busy(mut self, busy: bool) -> Self {
        self.busy = busy;
        self
    }

    /// Le focus va au bouton d'action à l'ouverture (`autoFocus` sur lui dans l'original).
    pub fn focus_action(mut self, on: bool) -> Self {
        self.focus_action = on;
        self
    }

    pub fn cancel_focus(mut self, focus: &FocusHandle) -> Self {
        self.cancel_focus = Some(focus.clone());
        self
    }

    pub fn on_cancel(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_cancel = Some(Rc::new(f));
        self
    }

    pub fn on_confirm(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_confirm = Some(Rc::new(f));
        self
    }
}

impl ParentElement for Confirm {
    /// Lignes en plus sous le message (détail de ce qui part).
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for Confirm {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = *cx.tokens();
        let id = self.id.clone();
        let given = self.cancel_focus.clone();
        let state = window.use_keyed_state(ElementId::Name(format!("{id}-confirm-state").into()), cx, move |window, cx| ConfirmState {
            cancel: given.unwrap_or_else(|| cx.focus_handle()).tab_stop(true),
            action: cx.focus_handle().tab_stop(true),
            opened: false,
            from: window.focused(cx),
        });
        let (cancel_focus, action_focus, opened) = {
            let s = state.read(cx);
            (s.cancel.clone(), s.action.clone(), s.opened)
        };
        if !opened {
            state.update(cx, |s, _| s.opened = true);
            let target = if self.focus_action && !self.busy { action_focus.clone() } else { cancel_focus.clone() };
            window.defer(cx, move |w, cx| target.focus(w, cx));
        }
        let on_cancel = self.on_cancel.clone();
        let restore = state.clone();
        let cancel: OnCancel = Rc::new(move |w: &mut Window, cx: &mut App| {
            // Le focus revient à ce qui l'avait (le bouton qui a ouvert la confirmation).
            if let Some(from) = restore.read(cx).from.clone() {
                from.focus(w, cx);
            }
            if let Some(f) = &on_cancel {
                f(w, cx);
            }
        });
        let esc = cancel.clone();
        let on_confirm = self.on_confirm.clone();
        div()
            .id(SharedString::from(format!("{id}-confirm")))
            .key_context("AgentsSettingsConfirm")
            // `Alert` et non `AlertDialog` : ce dernier devient une fenêtre (AXWindow) sur macOS,
            // or la confirmation reste en ligne dans la page.
            .role(gpui_kit::Role::Alert)
            .aria_label(self.message.clone())
            .mx(px(14.0))
            .mb(px(10.0))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(10.0))
            .rounded(px(8.0))
            .bg(t.panel)
            .px(px(12.0))
            .py(px(8.0))
            .on_key_down(on_escape(move |w, cx| esc(w, cx)))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .text_role(typography::ROW_TITLE, cx)
                    .text_color(t.fg)
                    .child(self.message)
                    .children(self.children),
            )
            .child(
                Button::new(SharedString::from(format!("{id}-cancel")))
                    .tone(Tone::Ghost)
                    .label(tr("Cancel", "Annuler"))
                    .track_focus(&cancel_focus)
                    .on_click(move |_, w, cx| cancel(w, cx)),
            )
            .child(
                Button::new(SharedString::from(format!("{id}-do")))
                    .tone(Tone::Danger)
                    .when_some(self.icon, |b, icon| b.icon(icon))
                    .label(self.action)
                    .disabled(self.busy)
                    .track_focus(&action_focus)
                    .when_some(on_confirm, |b, f| b.on_click(move |e, w, cx| f(e, w, cx))),
            )
    }
}

/// Bouton « + … » en bas d'un groupe.
pub fn add_row(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    disabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    add_row_focused(id, label, disabled, None, on_click, cx)
}

/// [`add_row`] avec la poignée de l'appelant : le formulaire qui remplace le bouton lui rend le
/// clavier en se fermant.
pub fn add_row_focused(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    disabled: bool,
    given: Option<FocusHandle>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let _ = cx;
    let id: ElementId = id.into();
    let label: SharedString = label.into();
    WithFocus::new(id.clone(), move |focus, _, cx| {
        let focus = given.unwrap_or(focus);
        let t = *cx.tokens();
        // En retrait dans un groupe qui rogne en rectangle, comme [`clickable_row`].
        inset_row(focusable(div().id(id).test_support(), &focus, !disabled, cx), 42.0, 14.0, ROW_INSET)
            .role(gpui_kit::Role::Button)
            .aria_label(label.clone())
            .flex()
            .items_center()
            .gap(px(10.0))
            .text_role(typography::BUTTON, cx)
            .text_color(t.fg_muted)
            .when(disabled, |d| d.opacity(0.5))
            .when(!disabled, |d| d.cursor_pointer().hover(move |s| s.bg(t.group_hover).text_color(t.fg)).on_click(on_click))
            .child(Icon::new(Lucide::Plus).with_size(px(14.0)))
            .child(label)
            .into_any_element()
    })
    .into_any_element()
}

/// Un champ de formulaire : libellé (140 px) à gauche, saisie et aide à droite.
pub fn form_field(label: impl Into<SharedString>, hint: Option<AnyElement>, warn: bool, control: impl IntoElement, cx: &App) -> Div {
    let t = cx.tokens();
    div()
        .flex()
        .items_start()
        .gap(px(12.0))
        .child(div().w(px(140.0)).flex_none().pt(px(6.0)).text_role(typography::ROW_TITLE, cx).text_color(t.fg_soft).child(label.into()))
        .child(
            div().flex().flex_col().min_w_0().flex_1().gap(px(4.0)).child(control).when_some(hint, |d, hint| {
                d.child(div().text_size(typography::scaled(size::XS, cx)).text_color(if warn { t.diag_warning } else { t.fg_faint }).child(hint))
            }),
        )
}

/// Interrupteur 32 × 18 px (`Toggle` de features/settings/controls.tsx) : éteint `chrome` +
/// filet `hairline`, pastille `fg-faint` à gauche ; allumé `switch-on`, pastille `on-switch` à
/// droite. Figé : estompé, sans survol, sa raison en info-bulle.
pub fn toggle(
    id: impl Into<ElementId>,
    checked: bool,
    disabled: bool,
    title: Option<SharedString>,
    on_change: impl Fn(bool, &mut Window, &mut App) + 'static,
    _cx: &App,
) -> AnyElement {
    let id: ElementId = id.into();
    WithFocus::new(id.clone(), move |focus, _, cx| toggle_body(id, focus, None, checked, disabled, title, on_change, cx)).into_any_element()
}

/// [`toggle_named`] tenu par une règle : il garde le clavier, son nom dit pourquoi, il ne bascule pas.
pub fn toggle_locked(id: impl Into<ElementId>, name: &str, checked: bool, why: &str) -> AnyElement {
    let id: ElementId = id.into();
    let (name, why): (SharedString, SharedString) = (format!("{name} · {why}").into(), why.to_string().into());
    WithFocus::new(id.clone(), move |focus, _, cx| {
        let t = *cx.tokens();
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.0))
            .child(div().text_color(t.fg_faint).child(Icon::new(Lucide::Lock).with_size(px(12.0))))
            .child(
                focusable_ring(div().id(id), &focus, true, if checked { FocusRing::OnFillBordered(t.on_switch) } else { FocusRing::Bordered }, cx)
                    .role(gpui_kit::Role::Switch)
                    .aria_toggled(if checked { gpui_kit::Toggled::True } else { gpui_kit::Toggled::False })
                    .aria_label(name)
                    .relative()
                    .w(px(32.0))
                    .h(px(18.0))
                    .rounded_full()
                    .border_1()
                    .opacity(0.5)
                    .when(checked, |d| d.bg(t.switch_on).border_color(t.switch_on))
                    .when(!checked, |d| d.bg(t.fills().field).border_color(t.hairline))
                    .tooltip(move |w, cx| inser_ui::primitives::tooltip(why.clone(), w, cx))
                    .child(
                        div().absolute().top(px(2.0)).left(px(if checked { 15.0 } else { 2.0 })).size(px(12.0)).rounded_full()
                            .bg(if checked { t.on_switch } else { t.fg_faint }),
                    )
                    .test_support(),
            )
            .into_any_element()
    })
    .into_any_element()
}

/// [`toggle`] avec un nom accessible (le libellé de la ligne qu'il règle) : sans lui,
/// l'interrupteur n'a pour nom que son info-bulle, s'il en a une.
pub fn toggle_named(
    id: impl Into<ElementId>,
    name: impl Into<SharedString>,
    checked: bool,
    disabled: bool,
    title: Option<SharedString>,
    on_change: impl Fn(bool, &mut Window, &mut App) + 'static,
    _cx: &App,
) -> AnyElement {
    let id: ElementId = id.into();
    let name: SharedString = name.into();
    WithFocus::new(id.clone(), move |focus, _, cx| toggle_body(id, focus, Some(name), checked, disabled, title, on_change, cx)).into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn toggle_body(
    id: ElementId,
    focus: FocusHandle,
    name: Option<SharedString>,
    checked: bool,
    disabled: bool,
    title: Option<SharedString>,
    on_change: impl Fn(bool, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let t = *cx.tokens();
    let on_hover = mix(t.switch_on, 0.85, t.panel);
    // `role="switch"` : arrêt de Tab, Espace / Entrée basculent. Sous son filet, pastille à 3 px
    // du bord : éteint, l'anneau bordé ; allumé, la bande `on_switch` sur le fond `switch_on`.
    let ring = if checked { FocusRing::OnFillBordered(t.on_switch) } else { FocusRing::Bordered };
    focusable_ring(div().id(id), &focus, !disabled, ring, cx)
        .role(gpui_kit::Role::Switch)
        .aria_toggled(if checked { gpui_kit::Toggled::True } else { gpui_kit::Toggled::False })
        .when_some(name.or_else(|| title.clone()), |d, name| d.aria_label(name))
        .relative()
        .flex_none()
        .w(px(32.0))
        .h(px(18.0))
        .rounded_full()
        .border_1()
        .when(checked, |d| d.bg(t.switch_on).border_color(t.switch_on))
        .when(!checked, |d| d.bg(t.fills().field).border_color(t.hairline))
        .when(disabled, |d| d.opacity(0.5))
        .when(!disabled, |d| {
            d.cursor_pointer()
                .when(checked, |d| d.hover(move |s| s.bg(on_hover).border_color(on_hover)))
                .when(!checked, |d| d.hover(move |s| s.border_color(t.fg_faint)))
                .on_click(move |_, w, cx| on_change(!checked, w, cx))
        })
        .when_some(title, |d, title| d.tooltip(move |w, cx| inser_ui::primitives::tooltip(title.clone(), w, cx)))
        .child(
            div()
                .absolute()
                .top(px(2.0))
                .left(px(if checked { 15.0 } else { 2.0 }))
                .size(px(12.0))
                .rounded_full()
                .bg(if checked { t.on_switch } else { t.fg_faint }),
        )
        .into_any_element()
}

/// Une option d'une liste déroulante.
#[derive(Clone, Debug, PartialEq)]
pub struct SelectOption {
    pub value: SharedString,
    pub label: SharedString,
    pub disabled: bool,
}

impl SelectOption {
    pub fn new(value: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self { value: value.into(), label: label.into(), disabled: false }
    }
}

type OnSelectValue = Rc<dyn Fn(&SharedString, &mut Window, &mut App)>;

/// Liste déroulante au style `FIELD` (le `<select>` des pages) : 30 px, fond `chrome`, chevron ;
/// au clic, la liste flottante (`raised`) sous le champ, l'option choisie cochée.
#[derive(IntoElement)]
pub struct FieldSelect {
    id: ElementId,
    options: Vec<SelectOption>,
    selected: Option<SharedString>,
    placeholder: SharedString,
    name: Option<SharedString>,
    disabled: bool,
    width: Option<Pixels>,
    compact: bool,
    on_change: OnSelectValue,
}

impl FieldSelect {
    pub fn new(
        id: impl Into<ElementId>,
        options: Vec<SelectOption>,
        selected: Option<SharedString>,
        on_change: impl Fn(&SharedString, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self { id: id.into(), options, selected, placeholder: "".into(), name: None, disabled: false, width: None, compact: false, on_change: Rc::new(on_change) }
    }

    pub fn placeholder(mut self, text: impl Into<SharedString>) -> Self {
        self.placeholder = text.into();
        self
    }

    /// Nom accessible de la liste (ce qu'elle règle) ; sans lui, son nom est la valeur affichée.
    pub fn name(mut self, name: impl Into<SharedString>) -> Self {
        self.name = Some(name.into());
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn width(mut self, width: Pixels) -> Self {
        self.width = Some(width);
        self
    }

    /// À la taille des petits boutons voisins (`Button` : 26 px, texte `BUTTON_SM` 12 / 16) au
    /// lieu du champ de formulaire (30 px, `INPUT` 14 / 20) : une liste posée dans une rangée
    /// d'actions.
    pub fn compact(mut self) -> Self {
        self.compact = true;
        self
    }
}

impl RenderOnce for FieldSelect {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = *cx.tokens();
        let open = window.use_keyed_state(ElementId::Name(format!("{:?}-open", self.id).into()), cx, |_, _| false);
        let is_open = *open.read(cx);
        let current = self.options.iter().find(|o| Some(&o.value) == self.selected.as_ref()).map(|o| o.label.clone());
        let shown = current.clone().unwrap_or(self.placeholder.clone());
        let toggle = open.clone();
        let fg: Hsla = if current.is_some() { t.fg.into() } else { t.fg_faint.into() };
        // Au clavier, comme un `<select>` : Entrée / Espace ouvrent, ↑ / ↓ changent la valeur,
        // Échap referme sans quitter la page.
        let focus = keyed_focus(&self.id, window, cx);
        let values: Vec<(SharedString, bool)> = self.options.iter().map(|o| (o.value.clone(), o.disabled)).collect();
        let (keys_open, keys_change, keys_selected) = (open.clone(), self.on_change.clone(), self.selected.clone());
        let disabled = self.disabled;
        focusable(div().id(self.id.clone()), &focus, !disabled, cx)
            .role(gpui_kit::Role::ComboBox)
            .aria_expanded(is_open)
            .map(|d| match self.name {
                Some(name) => d.aria_label(name).aria_value(shown.clone()),
                None => d.aria_label(shown.clone()),
            })
            .on_key_down(move |e: &KeyDownEvent, w, cx| {
                if disabled {
                    return;
                }
                match e.keystroke.key.as_str() {
                    "escape" if *keys_open.read(cx) => {
                        cx.stop_propagation();
                        keys_open.update(cx, |o, cx| {
                            *o = false;
                            cx.notify();
                        });
                    }
                    key @ ("up" | "down") => {
                        cx.stop_propagation();
                        let at = values.iter().position(|(v, _)| Some(v) == keys_selected.as_ref());
                        let step = |i: usize| if key == "down" { i.checked_add(1) } else { i.checked_sub(1) };
                        let mut next = match at {
                            Some(i) => step(i),
                            None => Some(0),
                        };
                        while let Some(i) = next.filter(|i| *i < values.len()) {
                            if !values[i].1 {
                                keys_change(&values[i].0, w, cx);
                                break;
                            }
                            next = step(i);
                        }
                    }
                    _ => {}
                }
            })
            .relative()
            .control(Control::LG, (if self.compact { 26.0 } else { 30.0 }, 6.0), cx)
            .min_w_0()
            .when_some(self.width, |d, w| d.w(w))
            .flex()
            .items_center()
            .gap(px(6.0))
            .bg(t.fills().field)
            .px(px(10.0))
            .text_role(if self.compact { typography::BUTTON_SM } else { typography::INPUT }, cx)
            .text_color(fg)
            .when(self.disabled, |d| d.opacity(0.5))
            .when(!self.disabled, |d| {
                d.cursor_pointer().hover(move |s| s.bg(t.chrome_hover)).on_click(move |_, _, cx| {
                    toggle.update(cx, |o, cx| {
                        *o = !*o;
                        cx.notify();
                    })
                })
            })
            .child(div().min_w_0().flex_1().truncate().child(shown))
            .child(div().flex_none().text_color(t.fg_muted).child(Icon::new(Lucide::ChevronDown).with_size(px(13.0))))
            .when(is_open, |d| {
                let on_change = self.on_change.clone();
                let selected = self.selected.clone();
                let close = open.clone();
                let close_out = open.clone();
                d.child(
                    div().absolute().left_0().bottom_0().size_0().child(
                        deferred(
                            anchored().anchor(Corner::TopLeft).offset(point(px(0.0), px(4.0))).snap_to_window_with_margin(px(8.0)).child(
                                floating(cx)
                                    .id("select-options")
                                    .role(gpui_kit::Role::Menu)
                                    .text_role(typography::MENU_ITEM, cx)
                                    .min_w(px(160.0))
                                    .max_h(px(280.0))
                                    .overflow_y_scroll()
                                    .p(px(4.0))
                                    .on_mouse_down_out(move |_, _, cx| {
                                        close_out.update(cx, |o, cx| {
                                            *o = false;
                                            cx.notify();
                                        })
                                    })
                                    .children(self.options.into_iter().enumerate().map(move |(i, option)| {
                                        let on_change = on_change.clone();
                                        let close = close.clone();
                                        let checked = Some(&option.value) == selected.as_ref();
                                        let value = option.value.clone();
                                        div()
                                            .id(("select-option", i))
                                            .role(gpui_kit::Role::MenuItem)
                                            .aria_label(option.label.clone())
                                            .aria_selected(checked)
                                            .flex()
                                            .items_center()
                                            .gap(px(8.0))
                                            .control(Control::LG, (28.0, 5.0), cx)
                                            .px(px(8.0))
                                            .text_color(t.fg)
                                            .when(option.disabled, |d| d.opacity(0.5))
                                            .when(!option.disabled, |d| {
                                                d.cursor_pointer().hover(move |s| s.bg(t.chrome_hover)).on_click(move |_, w, cx| {
                                                    close.update(cx, |o, cx| {
                                                        *o = false;
                                                        cx.notify();
                                                    });
                                                    on_change(&value, w, cx);
                                                })
                                            })
                                            .child(
                                                div()
                                                    .w(px(14.0))
                                                    .flex_none()
                                                    .when(checked, |d| d.child(Icon::new(Lucide::Check).with_size(px(13.0)))),
                                            )
                                            .child(div().min_w_0().truncate().child(option.label))
                                    })),
                            ),
                        )
                        .with_priority(2),
                    ),
                )
            })
    }
}

/// Le texte d'un champ de saisie (raccourci).
pub fn input_value(input: &Entity<InputState>, cx: &App) -> String {
    input.read(cx).value().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_agents::harness::{FlagSource, FlagView};

    fn flag(on: bool, next: bool, source: FlagSource) -> FlagView {
        FlagView {
            name: "goals".into(),
            summary: String::new(),
            stage: inser_agents::harness::FlagStage::Experimental,
            on,
            source,
            next,
            settable: true,
        }
    }

    /// Le fond de survol d'une ligne cliquable reste en retrait du groupe arrondi, et sa ligne garde
    /// la hauteur et la marge d'une ligne ordinaire.
    #[gpui_kit::test]
    fn ligne_cliquable_en_retrait_du_groupe(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::base::TestSupportExt as _;
        use gpui_kit::test::TestWindowExt as _;
        use gpui_kit::{AppContext as _, Context, Render};
        struct Rows;
        impl Render for Rows {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                let text = |id: &'static str| div().id(id).test_support().child("texte");
                group(
                    [
                        clickable_row(div().id("ligne-1").test_support().flex().items_center(), 48.0, 14.0, 8.0, cx).child(text("texte-1")).into_any_element(),
                        row().id("ligne-2").test_support().child(text("texte-2")).into_any_element(),
                        add_row("ajout", "Ajouter", false, |_, _, _| {}, cx),
                        add_row("ajout-inerte", "Ajouter", true, |_, _, _| {}, cx),
                    ],
                    cx,
                )
                .id("groupe")
                .test_support()
                .w(px(300.0))
            }
        }
        cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
        });
        let window = cx.update(|cx| cx.open_window(Default::default(), |_, cx| cx.new(|_| Rows)).unwrap());
        cx.update_window(window.into(), |_, w, cx| {
            w.render_frame(cx);
            let at = |id: &'static str| w.find(id).bounds();
            let (group, line, plain) = (at("groupe"), at("ligne-1"), at("ligne-2"));
            assert_eq!((line.left() - group.left(), group.right() - line.right(), line.top() - group.top()), (px(4.0), px(4.0), px(4.0)));
            assert_eq!(plain.top() - group.top(), px(49.0), "48 px de ligne et le filet");
            assert_eq!(at("texte-1").left(), at("texte-2").left());
            for id in ["ajout", "ajout-inerte"] {
                let add = at(id);
                assert_eq!((add.left() - group.left(), group.right() - add.right(), add.size.height), (px(4.0), px(4.0), px(34.0)), "{id}");
            }
            assert_eq!(at("ajout-inerte").top() - at("ajout").bottom(), px(9.0), "les deux retraits et le filet");
        })
        .unwrap();
    }

    #[test]
    fn texte_brut_echappe() {
        assert_eq!(plain_markdown("a*b_[c]"), r"a\*b\_\[c\]");
        assert_eq!(plain_markdown("{\n  \"k\": 1\n}"), "\\{\\\n\u{a0}\u{a0}\\\"k\\\"\\: 1\\\n\\}");
        assert_eq!(plain_markdown("a\n\nb"), "a\\\n\u{a0}\\\nb");
    }

    #[test]
    fn note_de_drapeau() {
        assert_eq!(flag_note_text("goals", "Objectif", None), None);
        assert_eq!(flag_note_text("goals", "Objectif", Some(&flag(true, true, FlagSource::Default))), None);
        let off = flag_note_text("goals", "Objectif", Some(&flag(false, false, FlagSource::Default))).unwrap_or_default();
        assert!(off.contains("disabled on this machine (default)"), "{off}");
        let next = flag_note_text("goals", "Objectif", Some(&flag(false, true, FlagSource::Default))).unwrap_or_default();
        assert!(next.contains("enabled for the next launch"), "{next}");
    }
}
