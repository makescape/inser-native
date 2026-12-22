//! Primitives du système de panneaux (DESIGN.md) : châssis, panneau, en-tête, filets,
//! bouton d'icône. Elles lisent les tokens courants ; aucune couleur en dur.

use inser_core::i18n::tr;
use inser_core::tr_format;
use gpui_kit::base::{A11yDisabledExt as _, TestSupportExt as _};
use gpui_kit::component::{Icon, Sizable, tooltip::Tooltip};

/// Le catalogue Lucide complet (celui de lucide-react dans l'app React).
pub use gpui_kit::assets::IconName as Lucide;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, ClickEvent, Div, ElementId, FocusHandle, InteractiveElement, IntoElement, ParentElement, RenderOnce, Role,
    SharedString, StatefulInteractiveElement, Styled, Toggled, Window, div, linear_color_stop, linear_gradient, px,
};

use crate::TokensExt;
use crate::typography::{self, Typography as _};
use crate::metrics::{DIALOG_INSET, DIALOG_RADIUS, PANEL_HEADER, PANEL_RADIUS};

/// Fond du châssis : aplat `chrome`, ou le dégradé de Bordeaux.
pub fn chassis(cx: &App) -> Div {
    let t = cx.tokens();
    let d = div().text_color(t.fg);
    match t.chrome_fill {
        Some((from, to)) => d.bg(linear_gradient(100.0, linear_color_stop(from, 0.0), linear_color_stop(to, 1.0))),
        None => d.bg(t.chrome),
    }
}

/// Un panneau : fond `panel`, rayon 10 px, filet `hairline` de 1 px, pas d'ombre.
pub fn panel(cx: &App) -> Div {
    let t = cx.tokens();
    div()
        .flex()
        .flex_col()
        .overflow_hidden()
        .bg(t.panel)
        .rounded(px(PANEL_RADIUS))
        .border_1()
        .border_color(t.hairline)
}

/// En-tête de panneau : bande de 36 px, `divider` dessous.
pub fn panel_header(cx: &App) -> Div {
    let t = cx.tokens();
    div()
        .flex()
        .flex_row()
        .items_center()
        .flex_none()
        .h(px(PANEL_HEADER))
        .px(px(8.0))
        .gap(px(4.0))
        .border_b_1()
        .border_color(t.divider)
}

/// Filet horizontal interne (`divider`).
pub fn divider_h(cx: &App) -> Div {
    div().h(px(1.0)).w_full().flex_none().bg(cx.tokens().divider)
}

/// Filet vertical interne (`divider`).
pub fn divider_v(cx: &App) -> Div {
    div().w(px(1.0)).h_full().flex_none().bg(cx.tokens().divider)
}

/// Élément flottant (menu, palette, toast) : fond `raised`, ombre `shadow-float`, sans filet.
pub fn floating(cx: &App) -> Div {
    let t = cx.tokens();
    // `shadow-float` : 0,5 / 0,25 ; en Clair, theme.css pose `--tw-shadow-color` à 14 %,
    // qui remplace la couleur des deux couches.
    let (alpha, second) = if crate::InserTheme::get(cx).resolved == crate::tokens::ResolvedTheme::Light {
        (0.14, 0.14)
    } else {
        (t.shadow_alpha, t.shadow_alpha / 2.0)
    };
    div().bg(t.raised).rounded(px(8.0)).shadow(vec![
        gpui_kit::BoxShadow {
            color: gpui_kit::hsla(0., 0., 0., alpha),
            offset: gpui_kit::point(px(0.), px(10.)),
            blur_radius: px(28.),
            spread_radius: px(-6.),
            inset: false,
        },
        gpui_kit::BoxShadow {
            color: gpui_kit::hsla(0., 0., 0., second),
            offset: gpui_kit::point(px(0.), px(2.)),
            blur_radius: px(6.),
            spread_radius: px(0.),
            inset: false,
        },
    ])
}

/// Dialogue modal : carte à deux niveaux, l'en-tête `head` (titre, description, voir
/// [`dialog_title`] et [`dialog_description`]) sur la carte, le contenu et les actions `body`
/// dans le panneau intérieur. L'appelant pose l'id, le focus, les touches et la largeur.
pub fn dialog(head: impl IntoElement, body: impl IntoElement, cx: &App) -> Div {
    dialog_surface(cx).child(dialog_layout(head, body, cx))
}

/// Les niveaux d'un dialogue : fond de la carte, fond du panneau intérieur, filet du panneau.
/// En Clair (la référence), carte grise `chrome` et panneau blanc `raised`. Sur les thèmes
/// sombres, l'inverse : la carte est le niveau relevé (`raised`) et le panneau un cran plus
/// sombre, le fond pour lequel les contrôles (`hairline`, `panel-active`, `selection`…) sont
/// dessinés.
fn dialog_levels(cx: &App) -> (gpui_kit::Rgba, gpui_kit::Rgba, gpui_kit::Rgba) {
    let t = cx.tokens();
    match crate::InserTheme::get(cx).resolved {
        crate::tokens::ResolvedTheme::Light => (t.chrome, t.raised, t.divider),
        // Bordeaux : `chrome` (#2a2927) est trop proche de `raised` (#2f2d2b), le panneau prend `panel`.
        crate::tokens::ResolvedTheme::Bordeaux => (t.raised, t.panel, t.hairline),
        _ => (t.raised, t.chrome, t.hairline),
    }
}

/// La carte d'un dialogue seule : fond du niveau carte ([`dialog_levels`]), rayon
/// `DIALOG_RADIUS`, filet `hairline`, `shadow-float`. Pour un dialogue de gpui-kit, ces
/// réglages vont sur le `Dialog` lui-même (voir [`style_kit_dialog`]) et le contenu est
/// [`dialog_layout`].
pub fn dialog_surface(cx: &App) -> Div {
    let t = cx.tokens();
    let (card, _, _) = dialog_levels(cx);
    floating(cx)
        .relative()
        .flex()
        .flex_col()
        .bg(card)
        .rounded(px(DIALOG_RADIUS))
        .border_1()
        .border_color(t.hairline)
}

/// Habille un dialogue de gpui-kit (`window.open_dialog`) en carte de [`dialog_surface`] :
/// sans marge intérieure, le contenu ([`dialog_layout`]) porte la sienne.
pub fn style_kit_dialog<S: Styled>(dialog: S, cx: &App) -> S {
    let t = cx.tokens();
    let (card, _, _) = dialog_levels(cx);
    dialog.p_0().bg(card).rounded(px(DIALOG_RADIUS)).border_1().border_color(t.hairline)
}

/// L'intérieur d'un dialogue : l'en-tête sur la carte (20 px de côté, 16 px en haut, 10 px
/// avant le panneau), puis le panneau intérieur ([`dialog_levels`]), inséré de `DIALOG_INSET`
/// sur les côtés et en bas, rayon concentrique, cerclé d'un filet de 1 px (`divider` en Clair,
/// avec une ombre légère ; `hairline` ailleurs). Le panneau ne pose pas de marge : le
/// contenu garde la sienne. Les deux niveaux se rétrécissent (`min_h_0`) : un contenu qui
/// défile le fait dans une carte bornée en hauteur.
pub fn dialog_layout(head: impl IntoElement, body: impl IntoElement, cx: &App) -> Div {
    let (_, inner, line) = dialog_levels(cx);
    // Le panneau blanc du Clair est relevé (ombre) ; sombre, il est en creux et n'en a pas.
    let raised = crate::InserTheme::get(cx).resolved == crate::tokens::ResolvedTheme::Light;
    div()
        .flex()
        .flex_col()
        .min_h_0()
        .child(div().flex_none().flex().flex_col().gap(px(4.0)).px(px(20.0)).pt(px(16.0)).pb(px(10.0)).child(head))
        .child(
            div()
                .flex()
                .flex_col()
                .min_h_0()
                .overflow_hidden()
                .mx(px(DIALOG_INSET))
                .mb(px(DIALOG_INSET))
                .rounded(px(DIALOG_RADIUS - DIALOG_INSET))
                .bg(inner)
                .border_1()
                .border_color(line)
                .when(raised, |d| {
                    d.shadow(vec![gpui_kit::BoxShadow {
                        color: gpui_kit::hsla(0., 0., 0., 0.06),
                        offset: gpui_kit::point(px(0.), px(1.)),
                        blur_radius: px(3.),
                        spread_radius: px(0.),
                        inset: false,
                    }])
                })
                .child(body),
        )
}

/// Titre d'un dialogue (`typography::DIALOG_TITLE` : 15 px / 20 px, semi-gras), `fg`, tronqué.
/// L'appelant pose l'id et le rôle.
pub fn dialog_title(title: impl Into<SharedString>, cx: &App) -> Div {
    let t = cx.tokens();
    div().min_w_0().truncate().text_role(typography::DIALOG_TITLE, cx).text_color(t.fg).child(title.into())
}

/// Description d'un dialogue, sous le titre (`typography::DIALOG_DESCRIPTION` : 13 px / 18 px),
/// `fg-muted`.
pub fn dialog_description(text: impl Into<SharedString>, cx: &App) -> Div {
    let t = cx.tokens();
    div().text_role(typography::DIALOG_DESCRIPTION, cx).text_color(t.fg_muted).child(text.into())
}

/// Infobulle de texte (`typography::TOOLTIP` : 12 px / 16 px) : la `Tooltip` de gpui-component,
/// dont le `text_sm` (0,875 rem) est remplacé par le rôle. À passer à `.tooltip(...)` :
/// `.tooltip(move |window, cx| primitives::tooltip(tip.clone(), window, cx))`.
pub fn tooltip(text: impl Into<SharedString>, window: &mut Window, cx: &mut App) -> gpui_kit::AnyView {
    Tooltip::new(text.into()).text_role(typography::TOOLTIP, cx).build(window, cx)
}

/// Où se pose le bouton : sur le châssis ou dans un panneau (le survol diffère).
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Surface {
    Chrome,
    #[default]
    Panel,
}

type OnClick = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// Bouton d'icône (shell/IconButton.tsx) : carré de 28 px (`size-7`), rayon 6 px, icône 16 px
/// en `fg-muted` ; survol `chrome-hover` (sur le châssis) ou `panel-hover` (dans un panneau) ;
/// enfoncé en `fg` sur `chrome-hover` ou `panel-active` ; indisponible en `fg-faint` à 60 %,
/// toujours survolable pour garder l'info-bulle ; `danger` : survol `danger-strong` + `on-danger`.
#[derive(IntoElement)]
pub struct IconButton {
    id: ElementId,
    icon: Icon,
    label: SharedString,
    shortcut: Option<SharedString>,
    surface: Surface,
    pressed: bool,
    /// Un bouton bascule : son état est exposé à l'accessibilité.
    toggle: bool,
    /// Enfoncé, il ne garde qu'une icône plus claire, voir [`IconButton::quiet`].
    quiet: bool,
    disabled: bool,
    danger: bool,
    size: f32,
    width: Option<f32>,
    icon_size: f32,
    focusable: bool,
    /// Le focus que suit le bouton, quand son propriétaire doit savoir qu'il tient le clavier.
    focus: Option<FocusHandle>,
    on_click: Option<OnClick>,
}

impl IconButton {
    pub fn new(id: impl Into<ElementId>, icon: impl Into<Icon>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            icon: icon.into(),
            label: label.into(),
            shortcut: None,
            surface: Surface::Panel,
            pressed: false,
            toggle: false,
            quiet: false,
            disabled: false,
            danger: false,
            size: 28.0,
            width: None,
            icon_size: 16.0,
            focusable: false,
            focus: None,
            on_click: None,
        }
    }

    pub fn on_chrome(mut self) -> Self {
        self.surface = Surface::Chrome;
        self
    }

    pub fn pressed(mut self, pressed: bool) -> Self {
        self.pressed = pressed;
        self
    }

    /// Bouton bascule (`aria-pressed`) : enfoncé quand `on`, et cet état exposé à
    /// l'accessibilité (`Toggled`), pour le pilotage et les lecteurs d'écran.
    pub fn toggled(mut self, on: bool) -> Self {
        self.pressed = on;
        self.toggle = true;
        self
    }

    /// Indisponible (`unavailable` de l'original) : pas d'action, info-bulle gardée.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Enfoncé sans fond : ce qu'il ouvre se voit déjà à l'écran, un fond permanent ne dirait rien
    /// de plus. Le survol garde le sien, et l'état reste exposé à l'accessibilité.
    pub fn quiet(mut self) -> Self {
        self.quiet = true;
        self
    }

    /// Survol rouge (bouton Fermer de la fenêtre).
    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }

    /// Côté du carré, en pixels (28 par défaut).
    pub fn size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }

    /// Largeur différente de la hauteur (contrôles de fenêtre : 36 px, `w-9`).
    pub fn width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }

    /// Taille de l'icône, en pixels (16 par défaut).
    pub fn icon_size(mut self, size: f32) -> Self {
        self.icon_size = size;
        self
    }

    /// Atteignable au clavier (Tab), avec l'anneau de focus `accent` de 2 px au clavier
    /// (`focus-visible` de l'original) ; Entrée et Espace l'activent. Un clic le focalise
    /// aussi, comme un `<button>` : à réserver aux barres de la coquille.
    pub fn focusable(mut self) -> Self {
        self.focusable = true;
        self
    }

    /// Atteignable au clavier, avec ce focus (`tab_stop(true)` pour Tab).
    pub fn track_focus(mut self, focus: &FocusHandle) -> Self {
        self.focusable = true;
        self.focus = Some(focus.clone());
        self
    }

    pub fn shortcut(mut self, shortcut: impl Into<SharedString>) -> Self {
        self.shortcut = Some(shortcut.into());
        self
    }

    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(f));
        self
    }
}

impl RenderOnce for IconButton {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = *cx.tokens();
        let (hover, pressed_bg) = match self.surface {
            Surface::Chrome => (t.chrome_hover, t.chrome_hover),
            Surface::Panel => (t.panel_hover, t.panel_active),
        };
        let (hover_bg, hover_fg) = if self.danger { (t.danger_strong, t.on_danger) } else { (hover, t.fg) };
        let tip = match &self.shortcut {
            Some(s) if !s.is_empty() => SharedString::from(format!("{} ({})", self.label, crate::keys::label(s))),
            _ => self.label.clone(),
        };
        div()
            .id(self.id)
            // Un bouton sans texte : son nom est son libellé (lecteurs d'écran, pilotage).
            .role(Role::Button)
            .aria_label(self.label.clone())
            .when(self.toggle, |d| d.aria_toggled(if self.pressed { Toggled::True } else { Toggled::False }))
            .flex()
            .items_center()
            .justify_center()
            .flex_none()
            .h(px(self.size))
            .w(px(self.width.unwrap_or(self.size)))
            .rounded(px(if crate::appearance::studio(cx) { crate::control::Control::radius_for(self.size) } else { 6.0 }))
            .map(|d| {
                if self.disabled {
                    d.text_color(t.fg_faint).opacity(0.6)
                } else if self.pressed && self.quiet {
                    d.text_color(t.fg).cursor_pointer().hover(move |s| s.bg(hover_bg).text_color(hover_fg))
                } else if self.pressed {
                    d.text_color(t.fg).bg(pressed_bg).cursor_pointer()
                } else {
                    d.text_color(t.fg_muted).cursor_pointer().hover(move |s| s.bg(hover_bg).text_color(hover_fg))
                }
            })
            .child(self.icon.with_size(px(self.icon_size)))
            .when_some(self.focus, |d, focus| d.track_focus(&focus))
            .when(self.focusable && !self.disabled, |d| d.tab_index(0).focus_visible(move |s| s.shadow(vec![focus_ring(t.accent)])))
            .tooltip(move |window, cx| tooltip(tip.clone(), window, cx))
            .when_some(self.on_click.filter(|_| !self.disabled), |d, f| d.on_click(f))
            // Sur le châssis, le bouton peut se trouver dans la barre de titre.
            .map(|d| if self.surface == Surface::Chrome { holds_press(d) } else { d })
            // Interrogeable par les tests d'interface (rendu, libellé) ; sans effet hors tests.
            .test_support()
            .a11y_disabled(self.disabled)
    }
}

/// Un fichier journal montré comme un lien : son nom (le chemin entier ne tient pas dans une
/// ligne) et l'infobulle, qui dit ce que fait le clic puis le chemin complet.
pub fn log_link(path: &str) -> (SharedString, SharedString) {
    let name = path.rsplit(['/', '\\']).find(|part| !part.is_empty()).unwrap_or(path);
    let files = if cfg!(target_os = "macos") {
        tr("Finder", "le Finder")
    } else if cfg!(target_os = "windows") {
        tr("File Explorer", "l'Explorateur")
    } else {
        tr("the file manager", "le gestionnaire de fichiers")
    };
    (name.to_owned().into(), tr_format!("Show in {files}: {path}", "Afficher dans {files} : {path}").into())
}

/// Contrôle posé dans une zone de déplacement de la barre de titre : il garde son appui,
/// qui ne déplace donc pas la fenêtre. Utile sous macOS, où la barre lance elle-même le
/// déplacement (voir `crate::window_chrome::drag_region`) ; sans effet ailleurs.
pub fn holds_press<E: InteractiveElement>(control: E) -> E {
    if cfg!(target_os = "macos") {
        control.on_mouse_down(gpui_kit::MouseButton::Left, |_, window, _| window.prevent_default())
    } else {
        control
    }
}

/// Anneau de focus clavier : 2 px `accent` au bord intérieur de l'élément (`focus-visible:ring-2`).
///
/// Une ombre `inset` : GPUI la peint après le fond et avant les enfants, rognée à l'élément.
/// Le libellé garde son fond et son contraste. Un parent qui rogne ne la coupe pas, et la mise
/// en page ne bouge pas. Une ombre extérieure, elle, est peinte sous le fond, sur tout le
/// rectangle dilaté : sur un contrôle sans fond, elle remplissait l'élément d'accent.
/// Pour un bouton à fond plein (accent, danger, `fg`, `primary`), voir [`focus_ring_on_fill`].
pub fn focus_ring(accent: gpui_kit::Rgba) -> gpui_kit::BoxShadow {
    ring_shadow(accent, 2.0)
}

/// Anneau de focus d'un bouton à **fond plein** (accent, danger, `fg`, `primary`), où l'accent
/// seul se confondrait avec le fond : 2 px de `label`, la couleur du libellé du bouton, qui a
/// déjà son contraste sur ce fond, au bord ; puis 2 px d'`accent` juste dedans. Tout est
/// intérieur, comme [`focus_ring`] : rien n'est peint sous le fond, que le survol peut rendre
/// translucide (le style de survol s'applique après `focus_visible`), et un parent qui rogne
/// ne coupe rien. Le bouton doit laisser 4 px entre son bord et son libellé.
pub fn focus_ring_on_fill(accent: gpui_kit::Rgba, label: gpui_kit::Rgba) -> Vec<gpui_kit::BoxShadow> {
    // Peintes dans l'ordre de la liste : l'accent (4 px), puis la bande du libellé par-dessus.
    vec![ring_shadow(accent, 4.0), ring_shadow(label, 2.0)]
}

/// [`focus_ring`] pour un contrôle qui porte sa propre bordure de 1 px (`border_1()`, opaque ou
/// non). GPUI peint la bordure après l'ombre `inset`, sur son point extérieur : la bande fait
/// donc 3 px, pour que 2 px d'accent restent visibles sous le filet. Le libellé doit rester à
/// 3 px du bord, bordure comprise.
pub fn focus_ring_bordered(accent: gpui_kit::Rgba) -> gpui_kit::BoxShadow {
    ring_shadow(accent, 3.0)
}

/// [`focus_ring_on_fill`] pour un bouton à fond plein qui porte aussi une bordure de 1 px : les
/// deux bandes sont décalées d'un point (libellé sur 3 px, accent jusqu'à 5 px), pour que la
/// bande du libellé garde 2 px visibles sous le filet. Le libellé doit rester à 5 px du bord.
pub fn focus_ring_on_fill_bordered(accent: gpui_kit::Rgba, label: gpui_kit::Rgba) -> Vec<gpui_kit::BoxShadow> {
    vec![ring_shadow(accent, 5.0), ring_shadow(label, 3.0)]
}

/// L'anneau commun qui convient à un contrôle, pour une brique qui pose elle-même le focus
/// (`settings_ui::focusable_ring`) : la variante se choisit d'après le contrôle, jamais une ombre
/// faite à la main.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FocusRing {
    /// Sans fond, ou sur un fond que l'accent domine : [`focus_ring`].
    Plain,
    /// Sous sa propre bordure de 1 px : [`focus_ring_bordered`].
    Bordered,
    /// Fond plein, avec la couleur de son libellé : [`focus_ring_on_fill`].
    OnFill(gpui_kit::Rgba),
    /// Fond plein sous une bordure de 1 px : [`focus_ring_on_fill_bordered`].
    OnFillBordered(gpui_kit::Rgba),
}

/// Les ombres de l'anneau `ring`, dans la couleur `accent`. Toutes intérieures.
pub fn focus_ring_for(ring: FocusRing, accent: gpui_kit::Rgba) -> Vec<gpui_kit::BoxShadow> {
    match ring {
        FocusRing::Plain => vec![focus_ring(accent)],
        FocusRing::Bordered => vec![focus_ring_bordered(accent)],
        FocusRing::OnFill(label) => focus_ring_on_fill(accent, label),
        FocusRing::OnFillBordered(label) => focus_ring_on_fill_bordered(accent, label),
    }
}

fn ring_shadow(color: gpui_kit::Rgba, width: f32) -> gpui_kit::BoxShadow {
    gpui_kit::BoxShadow {
        color: color.into(),
        offset: gpui_kit::point(px(0.), px(0.)),
        blur_radius: px(0.),
        spread_radius: px(width),
        inset: true,
    }
}

/// Anneau de progression (donut) qui occupe le carré de son parent (`relative`, dimensionné par
/// l'appelant) : la piste `track` en cercle complet, puis l'arc `color` de la part `part` (0 à 1,
/// bornée ; rien à 0 ou non numérique), dans le sens horaire depuis midi. Trait de `stroke`
/// tenu dans le carré ; `round` : bouts de l'arc arrondis (`stroke-linecap: round`).
/// Compteurs d'usage du pied de la barre latérale, usage du contexte sous le compositeur.
pub fn progress_ring(part: f32, stroke: gpui_kit::Pixels, round: bool, color: gpui_kit::Rgba, track: gpui_kit::Rgba) -> impl IntoElement {
    use gpui_kit::{LineCap, PathBuilder, PathStyle, StrokeOptions, canvas, point};
    let part = part.clamp(0.0, 1.0);
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let size = f32::from(bounds.size.width.min(bounds.size.height));
            let r = (size - f32::from(stroke)) / 2.0;
            let c = point(bounds.origin.x + px(size / 2.0), bounds.origin.y + px(size / 2.0));
            let arc = |from: f32, to: f32, cap: LineCap| {
                let options = StrokeOptions { line_width: f32::from(stroke), line_cap: cap, ..Default::default() };
                let mut b = PathBuilder::stroke(stroke).with_style(PathStyle::Stroke(options));
                let steps = ((to - from) / 0.08).ceil().max(2.0) as usize;
                for i in 0..=steps {
                    let a = from + (to - from) * i as f32 / steps as f32;
                    let p = point(c.x + px(r * a.cos()), c.y + px(r * a.sin()));
                    if i == 0 { b.move_to(p) } else { b.line_to(p) }
                }
                b.build().ok()
            };
            let start = -std::f32::consts::FRAC_PI_2;
            if let Some(p) = arc(start, start + std::f32::consts::TAU, LineCap::Butt) {
                window.paint_path(p, track);
            }
            if part > 0.0 {
                let cap = if round { LineCap::Round } else { LineCap::Butt };
                if let Some(p) = arc(start, start + std::f32::consts::TAU * part, cap) {
                    window.paint_path(p, color);
                }
            }
        },
    )
    .absolute()
    .inset_0()
}

/// Pastille de compteur cerclée (onglet Problèmes, Git).
pub fn count_badge(count: usize, cx: &App) -> AnyElement {
    let t = cx.tokens();
    div()
        .px(px(5.0))
        .min_w(px(16.0))
        .h(px(16.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .border_1()
        .border_color(t.hairline)
        // Pastille de 16 px : le badge compact (10,5 px / 16 px, medium), chiffres tabulaires.
        .text_role(typography::BADGE_SIDEBAR.tabular(), cx)
        .text_color(t.fg_muted)
        .child(count.to_string())
        .into_any_element()
}

/// Raccourci clavier affiché (palette, menus) : texte `fg-faint`, police d'interface 11 px
/// (`typography::KBD`, comme le `<kbd>` d'Orchestrator).
pub fn kbd(text: impl Into<SharedString>, cx: &App) -> AnyElement {
    let t = cx.tokens();
    div()
        .text_role(typography::KBD, cx)
        .text_color(t.fg_faint)
        .child(SharedString::from(crate::keys::label(&text.into())))
        .into_any_element()
}

/// Durée d'une pulsation du squelette de chargement (`animate-pulse` de Tailwind) : une moitié
/// pour pâlir, une pour revenir.
pub const SKELETON_PULSE: std::time::Duration = std::time::Duration::from_secs(2);

/// Opacité visée par une demi-pulsation : pleine, puis à moitié.
pub fn pulse_target(low: bool) -> f32 {
    if low { 0.5 } else { 1.0 }
}

/// Squelette de chargement (`Skeleton` de shadcn) : `block`, dimensionné par l'appelant aux
/// mesures du contenu attendu, prend l'aplat `hairline` arrondi et pulse doucement ([`pulse`]).
pub fn skeleton(id: impl Into<ElementId>, block: Div, cx: &App) -> AnyElement {
    pulse(id, block.rounded(px(4.0)).bg(cx.tokens().hairline))
}

/// Fait pulser l'opacité de `el` (1 → 0,5 → 1 en [`SKELETON_PULSE`]) tant qu'il est affiché.
///
/// `appearance::apply` force le mouvement réduit de gpui-kit pour que ses transitions soient
/// instantanées, ce qui fige aussi `with_animation`. Une lecture en cours doit pourtant se voir :
/// la pulsation passe donc par une transition de valeur de gpui-base qui garde son rythme sous
/// le mouvement réduit (`ReducedMotion::Continue`, prévu pour les fondus, sans déplacement), en
/// aller-retour. Le réglage « réduire les animations » de l'OS n'est pas lisible par l'API
/// publique du kit (gpui-base le garde pour lui) : il ne fige pas cette pulsation.
pub fn pulse(id: impl Into<ElementId>, el: Div) -> AnyElement {
    Pulse { id: id.into(), el }.into_any_element()
}

#[derive(gpui_kit::IntoElement)]
struct Pulse {
    id: ElementId,
    el: Div,
}

impl RenderOnce for Pulse {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        use gpui_kit::base::{MotionStatus, ReducedMotion, Transition, transition_with_status};
        let phase = window.use_keyed_state(ElementId::NamedChild(std::sync::Arc::new(self.id.clone()), "pulse-phase".into()), cx, |_, _| false);
        let low = *phase.read(cx);
        let policy = || Transition::new(SKELETON_PULSE / 2).ease(gpui_kit::ease_in_out).reduced_motion(ReducedMotion::Continue);
        let key = (self.id, "pulse");
        let mut value = transition_with_status(key.clone(), pulse_target(low), policy(), window, cx);
        // Demi-pulsation finie : repartir aussitôt vers l'autre bout (la transition repart de la
        // valeur atteinte et demande ses images).
        if matches!(value.status, MotionStatus::Finished | MotionStatus::Idle) {
            phase.update(cx, |low, _| *low = !*low);
            value = transition_with_status(key, pulse_target(!low), policy(), window, cx);
        }
        self.el.opacity(value.value)
    }
}

#[cfg(test)]
mod skeleton_tests {
    use super::pulse_target;

    #[test]
    fn la_pulsation_va_de_pleine_a_demi_opacite() {
        assert_eq!(pulse_target(false), 1.0);
        assert_eq!(pulse_target(true), 0.5);
    }
}


#[cfg(test)]
mod log_link_tests {
    use super::log_link;

    #[test]
    fn le_lien_du_journal_montre_le_nom_et_garde_le_chemin() {
        let (name, tip) = log_link("/Users/dev/Library/Application Support/dev.inser.app/codeharness/termorcharnessd.log");
        assert_eq!(name.as_ref(), "termorcharnessd.log");
        assert!(tip.ends_with(": /Users/dev/Library/Application Support/dev.inser.app/codeharness/termorcharnessd.log"));
        assert_eq!(log_link(r"C:\data\termorcharness\termorcharnessd.log").0.as_ref(), "termorcharnessd.log");
        assert_eq!(log_link("seul.log").0.as_ref(), "seul.log");
    }
}

/// Un indicateur d'activité qui tourne (`animate-spin`) : [`spin`].
pub struct Spin {
    icon: Option<Icon>,
    period: std::time::Duration,
}

/// Fait tourner `icon`, un tour par `period`. Un indicateur d'activité dit un état : il tourne
/// même quand le système réduit les animations (`reduce_motion` fige les `with_animation`) ;
/// il lit l'horloge à chaque rendu et redemande une image tant qu'il est affiché. Tous tournent
/// en phase.
pub fn spin(icon: Icon, period: std::time::Duration) -> Spin {
    Spin { icon: Some(icon), period }
}

/// La part de tour (0 à 1) au temps `elapsed` pour un tour par `period`.
pub fn spin_turn(elapsed: std::time::Duration, period: std::time::Duration) -> f32 {
    let period = period.as_nanos().max(1);
    (elapsed.as_nanos() % period) as f32 / period as f32
}

/// Les vues dont l'image suivante est déjà demandée par [`next_spin_frame`].
#[derive(Default)]
struct SpinTimers(std::collections::HashSet<gpui_kit::EntityId>);

impl gpui_kit::Global for SpinTimers {}

/// Demande l'image suivante d'un indicateur. En debug, dessiner la fenêtre coûte assez pour que des
/// images enchaînées à la cadence de l'écran fassent attendre le reste de l'app (jusqu'à 40 s
/// mesurées pour un changement de harness) : 30 images par seconde y suffisent. Une build publiée
/// garde la cadence de l'écran.
fn next_spin_frame(window: &Window, cx: &mut App) {
    if !cfg!(debug_assertions) {
        return window.request_animation_frame();
    }
    let view = window.current_view();
    if !cx.default_global::<SpinTimers>().0.insert(view) {
        return;
    }
    let pause = cx.background_executor().timer(std::time::Duration::from_millis(33));
    cx.spawn(async move |cx| {
        pause.await;
        cx.update(|cx| {
            cx.default_global::<SpinTimers>().0.remove(&view);
            cx.notify(view);
        });
    })
    .detach();
}

impl gpui_kit::Element for Spin {
    type RequestLayoutState = AnyElement;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&gpui_kit::GlobalElementId>,
        _inspector_id: Option<&gpui_kit::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (gpui_kit::LayoutId, Self::RequestLayoutState) {
        static EPOCH: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
        let turn = spin_turn(EPOCH.get_or_init(std::time::Instant::now).elapsed(), self.period);
        let icon = self.icon.take().expect("Spin : un seul rendu par élément");
        let mut element = icon.transform(gpui_kit::Transformation::rotate(gpui_kit::percentage(turn))).into_any_element();
        next_spin_frame(window, cx);
        (element.request_layout(window, cx), element)
    }

    fn prepaint(
        &mut self,
        _id: Option<&gpui_kit::GlobalElementId>,
        _inspector_id: Option<&gpui_kit::InspectorElementId>,
        _bounds: gpui_kit::Bounds<gpui_kit::Pixels>,
        element: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) {
        element.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _id: Option<&gpui_kit::GlobalElementId>,
        _inspector_id: Option<&gpui_kit::InspectorElementId>,
        _bounds: gpui_kit::Bounds<gpui_kit::Pixels>,
        element: &mut Self::RequestLayoutState,
        _: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        element.paint(window, cx);
    }
}

#[cfg(test)]
mod spin_tests {
    use super::spin_turn;
    use std::time::Duration;

    /// « un tour par période, repris à zéro à chaque tour, sans division par zéro »
    #[test]
    fn part_de_tour() {
        let s = Duration::from_millis;
        assert_eq!(spin_turn(s(0), s(1000)), 0.0);
        assert_eq!(spin_turn(s(250), s(1000)), 0.25);
        assert_eq!(spin_turn(s(1750), s(1000)), 0.75);
        assert_eq!(spin_turn(s(800), s(1600)), 0.5);
        assert_eq!(spin_turn(s(5), Duration::ZERO), 0.0);
    }
}

#[cfg(test)]
mod focus_ring_tests {
    //! La règle de l'anneau de focus, vérifiée sur un petit peintre qui suit l'ordre de GPUI
    //! (`Style::paint` de gpui 0.3.15) : ombres extérieures, fond, ombres `inset`, enfants (le
    //! fond éventuel d'un enfant, puis le libellé), puis bordure. Une ombre extérieure couvre tout
    //! le rectangle dilaté, sous le fond ; une ombre `inset` couvre l'élément moins son « trou »,
    //! sur le fond, sous les enfants ; la bordure de 1 px recouvre le point extérieur de l'élément.
    //! Le masque de contenu d'un parent qui rogne s'applique à tout ce que l'élément peint.
    //!
    //! Critères (WCAG 2.4.11 et 2.4.13) : les pixels sous le libellé ne changent pas au focus ;
    //! les pixels qui changent avec un contraste d'au moins 3:1 entre focus et repos forment une
    //! bande de 2 px au moins sur les quatre côtés, d'une aire au moins égale à un anneau de 2 px
    //! posé au bord de ce que l'élément peut repeindre (sous sa bordure, qui ne change pas).
    use super::{FocusRing, focus_ring, focus_ring_bordered, focus_ring_for, focus_ring_on_fill, focus_ring_on_fill_bordered};
    use crate::tokens::{Accent, ResolvedTheme, Template, Tokens};
    use gpui_kit::{BoxShadow, Rgba};

    type C = [f64; 3];
    type R = (i32, i32, i32, i32);

    const W: i32 = 48;
    const H: i32 = 32;

    /// Un contrôle de 32 × 16 px posé en (8, 8) : sa bordure de 1 px éventuelle, son libellé, posé
    /// à une distance donnée du bord (bordure comprise), et le fond opaque éventuel d'un enfant
    /// sous ce libellé.
    #[derive(Clone, Copy)]
    struct Shape {
        el: R,
        label: R,
        border: Option<Rgba>,
        child: Option<Rgba>,
    }

    impl Shape {
        /// Le libellé à `x` px des bords gauche et droit, à `y` px du haut et du bas.
        fn at(x: i32, y: i32) -> Shape {
            let el = (8, 8, 32, 16);
            Shape { el, label: (el.0 + x, el.1 + y, el.2 - 2 * x, el.3 - 2 * y), border: None, child: None }
        }

        fn border(self, color: Rgba) -> Shape {
            Shape { border: Some(color), ..self }
        }

        fn child(self, fill: Rgba) -> Shape {
            Shape { child: Some(fill), ..self }
        }

        fn border_width(&self) -> i32 {
            self.border.map_or(0, |_| 1)
        }
    }

    /// Le libellé au plus près du bord que chaque anneau admet : 2 px pour [`focus_ring`], 4 pour
    /// [`focus_ring_on_fill`], 3 et 5 pour leurs variantes sous une bordure de 1 px.
    fn plain() -> Shape {
        Shape::at(2, 2)
    }

    fn on_fill() -> Shape {
        Shape::at(4, 4)
    }

    fn bordered(color: Rgba) -> Shape {
        Shape::at(3, 3).border(color)
    }

    fn on_fill_bordered(color: Rgba) -> Shape {
        Shape::at(5, 5).border(color)
    }

    fn inside(r: R, grow: i32, x: i32, y: i32) -> bool {
        x >= r.0 - grow && x < r.0 + r.2 + grow && y >= r.1 - grow && y < r.1 + r.3 + grow
    }

    fn over(top: Rgba, bottom: C) -> C {
        let a = top.a as f64;
        [top.r as f64 * a + bottom[0] * (1.0 - a), top.g as f64 * a + bottom[1] * (1.0 - a), top.b as f64 * a + bottom[2] * (1.0 - a)]
    }

    fn luminance(c: C) -> f64 {
        let lin = |c: f64| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
        0.2126 * lin(c[0]) + 0.7152 * lin(c[1]) + 0.0722 * lin(c[2])
    }

    fn ratio(a: C, b: C) -> f64 {
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    /// Une couleur sous l'opacité de l'élément (GPUI la multiplie dans chaque primitive).
    fn faded(c: Rgba, opacity: f32) -> Rgba {
        Rgba { a: c.a * opacity, ..c }
    }

    /// Ce que l'élément laisse sous son libellé, pixel par pixel. `clip` : un parent rogne au bord
    /// de l'élément (ligne de liste pleine largeur, groupe `overflow_hidden`).
    fn paint(shape: &Shape, surface: Rgba, fill: Option<Rgba>, shadows: &[BoxShadow], clip: bool, opacity: f32) -> Vec<C> {
        let el = shape.el;
        let base = over(surface, [0.0; 3]);
        let px = |p: gpui_kit::Pixels| f32::from(p).round() as i32;
        let mut out = Vec::with_capacity((W * H) as usize);
        for y in 0..H {
            for x in 0..W {
                let mut col = base;
                if !clip || inside(el, 0, x, y) {
                    for s in shadows.iter().filter(|s| !s.inset) {
                        let r = (el.0 + px(s.offset.x), el.1 + px(s.offset.y), el.2, el.3);
                        if inside(r, px(s.spread_radius), x, y) {
                            col = over(faded(s.color.into(), opacity), col);
                        }
                    }
                    if let Some(fill) = fill.filter(|_| inside(el, 0, x, y)) {
                        col = over(faded(fill, opacity), col);
                    }
                    for s in shadows.iter().filter(|s| s.inset) {
                        let hole = (el.0 + px(s.offset.x), el.1 + px(s.offset.y), el.2, el.3);
                        if inside(el, 0, x, y) && !inside(hole, -px(s.spread_radius), x, y) {
                            col = over(faded(s.color.into(), opacity), col);
                        }
                    }
                    if let Some(child) = shape.child.filter(|_| inside(shape.label, 0, x, y)) {
                        col = over(faded(child, opacity), col);
                    }
                    if let Some(border) = shape.border.filter(|_| inside(el, 0, x, y) && !inside(el, -shape.border_width(), x, y)) {
                        col = over(faded(border, opacity), col);
                    }
                }
                out.push(col);
            }
        }
        out
    }

    /// Ce qui ne tient pas la règle (vide si tout passe).
    fn check(what: &str, shape: Shape, surface: Rgba, fill: Option<Rgba>, ring: &[BoxShadow], clip: bool) -> Vec<String> {
        check_faded(what, shape, surface, fill, ring, clip, 1.0)
    }

    /// [`check`] pour un élément à l'opacité `opacity` (bouton plein survolé à 0,88).
    fn check_faded(what: &str, shape: Shape, surface: Rgba, fill: Option<Rgba>, ring: &[BoxShadow], clip: bool, opacity: f32) -> Vec<String> {
        let (el, label) = (shape.el, shape.label);
        let rest = paint(&shape, surface, fill, &[], clip, opacity);
        let focus = paint(&shape, surface, fill, ring, clip, opacity);
        let at = |x: i32, y: i32| (y * W + x) as usize;
        let seen = |x: i32, y: i32| ratio(focus[at(x, y)], rest[at(x, y)]) >= 3.0;
        let mut bad = Vec::new();
        let changed = (0..H).flat_map(|y| (0..W).map(move |x| (x, y))).find(|&(x, y)| inside(label, 0, x, y) && focus[at(x, y)] != rest[at(x, y)]);
        if let Some((x, y)) = changed {
            let r = ratio(focus[at(x, y)], rest[at(x, y)]);
            bad.push(format!("{what} : le fond du libellé change au focus ({r:.2}:1)"));
        }
        let (mx, my) = (el.0 + el.2 / 2, el.1 + el.3 / 2);
        let sides = [
            ("haut", (0..my).filter(|&y| seen(mx, y)).count()),
            ("bas", (my..H).filter(|&y| seen(mx, y)).count()),
            ("gauche", (0..mx).filter(|&x| seen(x, my)).count()),
            ("droite", (mx..W).filter(|&x| seen(x, my)).count()),
        ];
        for (side, n) in sides {
            if n < 2 {
                let edge = match side {
                    "haut" => (mx, el.1),
                    "bas" => (mx, el.1 + el.3 - 1),
                    "gauche" => (el.0, my),
                    _ => (el.0 + el.2 - 1, my),
                };
                let r = ratio(focus[at(edge.0, edge.1)], rest[at(edge.0, edge.1)]);
                bad.push(format!("{what} : côté {side}, {n} px à 3:1 (bord {r:.2}:1)"));
            }
        }
        let area = (0..H).flat_map(|y| (0..W).map(move |x| (x, y))).filter(|&(x, y)| seen(x, y)).count() as i32;
        let b = shape.border_width();
        let (iw, ih) = (el.2 - 2 * b, el.3 - 2 * b);
        let ring_area = iw * ih - (iw - 4) * (ih - 4);
        if area < ring_area {
            bad.push(format!("{what} : {area} px à 3:1 (< {ring_area})"));
        }
        bad
    }

    const THEMES: [ResolvedTheme; 4] = [ResolvedTheme::Graphite, ResolvedTheme::Light, ResolvedTheme::Dark, ResolvedTheme::Bordeaux];

    fn each(mut f: impl FnMut(&str, &Tokens) -> Vec<String>) -> Vec<String> {
        let mut bad = Vec::new();
        for template in Template::ALL {
            for theme in THEMES {
                for accent in Accent::ALL {
                    let t = Tokens::for_template(template, theme, accent);
                    let name = format!("{template:?}/{theme:?}/{accent:?}");
                    bad.extend(f(&name, &t));
                }
            }
        }
        bad
    }

    /// Les surfaces où se pose un contrôle sans fond.
    fn surfaces(t: &Tokens) -> Vec<(&'static str, Rgba)> {
        let mut s = vec![("chrome", t.chrome), ("panel", t.panel), ("thread", t.thread), ("raised", t.raised), ("card", t.card), ("group", t.group)];
        if let Some((from, to)) = t.chrome_fill {
            s.push(("châssis (départ)", from));
            s.push(("châssis (arrivée)", to));
        }
        s
    }

    fn clipped(what: &str, clip: bool) -> String {
        format!("{what}{}", if clip { " (rogné)" } else { "" })
    }

    /// Contrôle sans fond, contrôle à fond de survol et bouton à fond plein neutre, libres ou
    /// rognés par leur parent : l'anneau partagé, dans la couleur d'accent.
    #[test]
    fn anneau_lisible_sans_fond_au_survol_et_sur_fond_neutre() {
        let bad = each(|name, t| {
            let ring = [focus_ring(t.accent)];
            let f = t.fills();
            let mut cases: Vec<(String, Rgba, Option<Rgba>)> = Vec::new();
            for (s, surface) in surfaces(t) {
                cases.push((format!("sans fond sur {s}"), surface, None));
            }
            for (s, surface) in [("chrome", t.chrome), ("panel", t.panel), ("raised", t.raised)] {
                for (h, hover) in [("chrome_hover", t.chrome_hover), ("panel_hover", t.panel_hover), ("panel_active", t.panel_active)] {
                    cases.push((format!("survol {h} sur {s}"), surface, Some(hover)));
                }
            }
            cases.push(("sélection sur panel".into(), t.panel, Some(t.selection)));
            // Choix coché d'une question du fil : `primary` (l'accent) à 10 %, 16 % au survol.
            for part in [0.10, 0.16] {
                cases.push((format!("accent à {part} sur thread"), t.thread, Some(Rgba { a: part, ..t.accent })));
            }
            for (n, fill) in [("raised", t.raised), ("fills.button", f.button), ("fills.button_hover", f.button_hover), ("fills.field", f.field), ("fills.strong", f.strong)] {
                cases.push((format!("plein neutre {n} sur panel"), t.panel, Some(fill)));
            }
            let mut bad = Vec::new();
            for (case, surface, fill) in cases {
                for clip in [false, true] {
                    bad.extend(check(&clipped(&format!("{name} {case}"), clip), plain(), surface, fill, &ring, clip));
                }
            }
            bad
        });
        assert_eq!(bad, Vec::<String>::new());
    }

    /// Les couleurs d'anneau que des appels choisissent à la place de l'accent (`fg_soft` sur les
    /// actions neutres des panneaux de PR, `fg` sur les actions du fil) tiennent la même règle.
    #[test]
    fn anneaux_neutres_choisis_par_les_appels() {
        let bad = each(|name, t| {
            let mut bad = Vec::new();
            for (r, color) in [("fg_soft", t.fg_soft), ("fg", t.fg)] {
                for (s, surface, fill) in [("panel", t.panel, None), ("raised", t.raised, None), ("raised au survol", t.raised, Some(t.chrome_hover)), ("thread", t.thread, None)] {
                    for clip in [false, true] {
                        bad.extend(check(&clipped(&format!("{name} anneau {r} sur {s}"), clip), plain(), surface, fill, &[focus_ring(color)], clip));
                    }
                }
            }
            bad
        });
        assert_eq!(bad, Vec::<String>::new());
    }

    /// L'anneau d'avant (ombre extérieure de 2 px) échoue à la règle : le peintre voit bien le
    /// défaut (fond du libellé repeint en accent, anneau perdu dans un parent qui rogne).
    #[test]
    fn l_ancien_anneau_echoue_a_la_regle() {
        let t = Tokens::for_template(Template::Classic, ResolvedTheme::Light, Accent::Blue);
        let old = [BoxShadow { color: t.accent.into(), offset: gpui_kit::point(gpui_kit::px(0.), gpui_kit::px(0.)), blur_radius: gpui_kit::px(0.), spread_radius: gpui_kit::px(2.), inset: false }];
        let free = check("ancien", plain(), t.panel, None, &old, false);
        assert!(free.iter().any(|b| b.contains("fond du libellé")), "{free:?}");
        let clipped = check("ancien", plain(), t.panel, Some(t.raised), &old, true);
        assert!(clipped.iter().any(|b| b.contains("côté")), "{clipped:?}");
    }

    /// Boutons à fond plein : le neutre inversé (`fg`, libellé `raised` ou `chrome`), l'accent
    /// (`on_accent`), le danger (`on_danger`). L'anneau intérieur d'accent y est invisible ; la
    /// variante tient la règle, libre ou rognée.
    #[test]
    fn boutons_a_fond_plein() {
        let mut inset_accent_fails = 0;
        let bad = each(|name, t| {
            let mut bad = Vec::new();
            let fills = [
                ("fg, libellé raised", t.fg, t.raised),
                ("fg, libellé chrome", t.fg, t.chrome),
                ("accent", t.accent, t.on_accent),
                ("danger", t.danger, t.on_danger),
                ("danger_strong", t.danger_strong, t.on_danger),
            ];
            for (n, fill, label) in fills {
                for (s, surface) in [("panel", t.panel), ("raised", t.raised), ("thread", t.thread)] {
                    for clip in [false, true] {
                        let what = clipped(&format!("{name} plein {n} sur {s}"), clip);
                        bad.extend(check(&what, on_fill(), surface, Some(fill), &focus_ring_on_fill(t.accent, label), clip));
                        if !check(&what, on_fill(), surface, Some(fill), &[focus_ring(t.accent)], clip).is_empty() {
                            inset_accent_fails += 1;
                        }
                    }
                }
            }
            bad
        });
        assert_eq!(bad, Vec::<String>::new());
        // Focalisés puis survolés : le style de survol passe après `focus_visible`.
        let hovered = each(|name, t| {
            let mut bad = Vec::new();
            for (s, surface) in [("panel", t.panel), ("raised", t.raised), ("thread", t.thread)] {
                for clip in [false, true] {
                    // `bg(t.fg)` + `hover(opacity(0.88))` (panneaux de PR, dialogue de squash).
                    bad.extend(check_faded(&clipped(&format!("{name} fg survolé à 0,88 sur {s}"), clip), on_fill(), surface, Some(t.fg), &focus_ring_on_fill(t.accent, t.raised), clip, 0.88));
                    // `bg(t.fg)` + `hover(bg(t.fg_soft))` (objectif, compactage, relecture, note de diff).
                    bad.extend(check(&clipped(&format!("{name} fg survolé fg_soft sur {s}"), clip), on_fill(), surface, Some(t.fg_soft), &focus_ring_on_fill(t.accent, t.chrome), clip));
                    // `bg(primary)` + `hover(bg(alpha(primary, 0.9)))` (actions du fil).
                    bad.extend(check(&clipped(&format!("{name} accent survolé à 0,9 sur {s}"), clip), on_fill(), surface, Some(Rgba { a: 0.9, ..t.accent }), &focus_ring_on_fill(t.accent, t.on_accent), clip));
                }
            }
            bad
        });
        assert_eq!(hovered, Vec::<String>::new());
        // Le cas que la variante règle existe bien : l'accent seul, au bord intérieur, échoue.
        assert!(inset_accent_fails > 0);
        let t = Tokens::for_template(Template::Classic, ResolvedTheme::Graphite, Accent::Blue);
        assert!(!check("accent sur accent", on_fill(), t.panel, Some(t.accent), &[focus_ring(t.accent)], false).is_empty());
    }

    /// Les bordures de 1 px posées sur un contrôle focalisable : `hairline` (opaque en Classique,
    /// voile en Studio), `accent_line` (puce de portée choisie), `accent` (choix retenu, lien de
    /// document ouvert). Le filet est peint après l'ombre `inset` et recouvre son point extérieur :
    /// l'anneau de 2 px n'en garde qu'un ; la variante de 3 px en garde deux.
    #[test]
    fn bordure_de_un_point() {
        let mut thin = Vec::new();
        let bad = each(|name, t| {
            let mut bad = Vec::new();
            for (b, border) in [("hairline", t.hairline), ("accent_line", t.accent_line), ("accent", t.accent)] {
                let mut cases: Vec<(String, Rgba, Option<Rgba>)> = Vec::new();
                for (s, surface) in surfaces(t) {
                    cases.push((format!("sans fond sur {s}"), surface, None));
                }
                for (s, surface) in [("chrome", t.chrome), ("panel", t.panel), ("raised", t.raised)] {
                    for (h, hover) in [("chrome_hover", t.chrome_hover), ("panel_hover", t.panel_hover), ("panel_active", t.panel_active)] {
                        cases.push((format!("fond {h} sur {s}"), surface, Some(hover)));
                    }
                }
                // Le sélecteur de mode de la barre de titre : `bg(t.panel)` sous son filet.
                cases.push(("fond panel sur chrome".into(), t.chrome, Some(t.panel)));
                for (case, surface, fill) in cases {
                    for clip in [false, true] {
                        let what = clipped(&format!("{name} filet {b}, {case}"), clip);
                        bad.extend(check(&what, bordered(border), surface, fill, &[focus_ring_bordered(t.accent)], clip));
                        thin.extend(check(&what, bordered(border), surface, fill, &[focus_ring(t.accent)], clip));
                    }
                }
            }
            bad
        });
        assert_eq!(bad, Vec::<String>::new());
        // Sans la variante : un seul point d'accent sous un filet opaque (cas de la revue RUIF-R01).
        let t = Tokens::for_template(Template::Classic, ResolvedTheme::Light, Accent::Amber);
        let review = check("Classic/Light/Amber filet hairline", bordered(t.hairline), t.panel, None, &[focus_ring(t.accent)], false);
        assert!(review.iter().any(|b| b.contains("côté haut, 1 px")), "{review:?}");
        assert!(thin.iter().any(|b| b.contains("Graphite/Amber") && b.contains("côté")), "{} écarts", thin.len());
        // La variante ne vaut que si le libellé reste à 3 px du bord, bordure comprise.
        let tight = check("libellé à 2 px sous un filet", Shape::at(2, 2).border(t.hairline), t.panel, None, &[focus_ring_bordered(t.accent)], false);
        assert!(tight.iter().any(|b| b.contains("fond du libellé")), "{tight:?}");
    }

    /// Le bouton principal de la comparaison : fond et filet d'accent, libellé `on_accent`. La
    /// variante des fonds pleins perd elle aussi un point de sa bande contrastante sous le filet ;
    /// la variante bordée la garde entière.
    #[test]
    fn fond_plein_et_bordure() {
        let mut thin = 0;
        let bad = each(|name, t| {
            let mut bad = Vec::new();
            for (s, surface) in [("panel", t.panel), ("raised", t.raised), ("thread", t.thread)] {
                for clip in [false, true] {
                    let what = clipped(&format!("{name} plein accent, filet accent, sur {s}"), clip);
                    let shape = on_fill_bordered(t.accent);
                    bad.extend(check(&what, shape, surface, Some(t.accent), &focus_ring_on_fill_bordered(t.accent, t.on_accent), clip));
                    if !check(&what, shape, surface, Some(t.accent), &focus_ring_on_fill(t.accent, t.on_accent), clip).is_empty() {
                        thin += 1;
                    }
                    // Focalisé puis survolé : `hover(bg(t.chrome_hover))` retire le fond plein, le
                    // filet d'accent reste. La bande d'accent reste à 3:1 sur les quatre côtés, à
                    // 3 px du bord, mais son aire (128 px ici) passe sous celle d'un anneau de 2 px
                    // sous le filet (160) : la seule exception admise, déjà notée au reçu UIF-A01.
                    let what = clipped(&format!("{name} accent survolé chrome_hover, filet accent, sur {s}"), clip);
                    let hovered = check(&what, shape, surface, Some(t.chrome_hover), &focus_ring_on_fill_bordered(t.accent, t.on_accent), clip);
                    bad.extend(hovered.into_iter().filter(|b| b != &format!("{what} : 128 px à 3:1 (< 160)")));
                }
            }
            bad
        });
        assert_eq!(bad, Vec::<String>::new());
        assert!(thin > 0);
    }

    /// Un libellé plaqué au bord (fichier choisi de la portée du diff, `scope.rs`, sans marge
    /// verticale) : l'anneau passe sous ses jambages. Avec 2 px de marge, plus rien n'est touché.
    #[test]
    fn libelle_plaque_au_bord() {
        let mut before = 0;
        let bad = each(|name, t| {
            let mut bad = Vec::new();
            for (s, surface, fill) in [("panel", t.panel, None), ("panel_active sur panel", t.panel, Some(t.panel_active)), ("chrome_hover sur panel", t.panel, Some(t.chrome_hover))] {
                for clip in [false, true] {
                    let what = clipped(&format!("{name} ligne de fichier, {s}"), clip);
                    bad.extend(check(&what, Shape::at(4, 2), surface, fill, &[focus_ring(t.accent)], clip));
                    if check(&what, Shape::at(4, 0), surface, fill, &[focus_ring(t.accent)], clip).iter().any(|b| b.contains("fond du libellé")) {
                        before += 1;
                    }
                }
            }
            bad
        });
        assert_eq!(bad, Vec::<String>::new());
        // Chaque gabarit, chaque thème et chaque accent, libre ou rogné, échouait sans la marge.
        assert_eq!(before, 2 * 4 * 8 * 3 * 2);
        let t = Tokens::for_template(Template::Classic, ResolvedTheme::Graphite, Accent::Amber);
        let review = check("Classic/Graphite/Amber", Shape::at(4, 0), t.panel, Some(t.panel_active), &[focus_ring(t.accent)], false);
        assert!(review.iter().any(|b| b.contains("fond du libellé")), "{review:?}");
    }

    /// Un enfant opaque plaqué au bord de l'élément focalisé est peint après l'anneau et le cache ;
    /// à la distance que l'anneau admet, il ne cache plus rien.
    #[test]
    fn enfant_opaque_plaque_au_bord() {
        let bad = each(|name, t| {
            let mut bad = Vec::new();
            for clip in [false, true] {
                let what = clipped(&format!("{name} enfant raised sur panel"), clip);
                bad.extend(check(&what, plain().child(t.raised), t.panel, None, &[focus_ring(t.accent)], clip));
                bad.extend(check(&what, bordered(t.hairline).child(t.raised), t.panel, None, &[focus_ring_bordered(t.accent)], clip));
                let hidden = check(&what, Shape::at(0, 0).child(t.raised), t.panel, None, &[focus_ring(t.accent)], clip);
                if !hidden.iter().any(|b| b.contains("côté")) {
                    bad.push(format!("{what} : l'enfant plaqué au bord ne cache pas l'anneau"));
                }
            }
            bad
        });
        assert_eq!(bad, Vec::<String>::new());
    }

    /// Les contrôles des réglages (`settings_ui`, `inser-agents-settings`, réglages du
    /// workbench), qui posaient une ombre extérieure. Sans fond au repos, ou sur un fond que
    /// l'accent domine (lignes de groupe, options segmentées, jours, onglets) : l'anneau partagé.
    /// Les boutons à fond (`Button` des tons Default, Raised et Warn, dont la question
    /// « Éteindre », choix de session MCP) : la variante des fonds pleins, bande du libellé du
    /// ton, car l'accent seul n'y tient pas 3:1 partout (Indigo sur `strong_hover` en Graphite,
    /// teinte d'avertissement sur `raised`). L'interrupteur de 32 × 18 sous son filet, pastille
    /// opaque à 3 px du bord : éteint, l'anneau bordé ; allumé (fond `switch_on`), la variante
    /// bordée des fonds pleins, bande `on_switch`.
    #[test]
    fn controles_des_reglages() {
        let mut accent_alone_fails = 0;
        let bad = each(|name, t| {
            let f = t.fills();
            let warn = |a: f32| Rgba { a, ..t.diag_warning };
            let danger = |a: f32| Rgba { a, ..t.danger };
            let plain_fills: [(&str, Option<Rgba>); 7] = [
                ("Ghost", None),
                ("Ghost survolé", Some(t.panel_hover)),
                ("Danger survolé", Some(danger(0.12))),
                ("ligne survolée", Some(t.group_hover)),
                ("option choisie", Some(f.selected)),
                ("jour éteint", Some(f.field)),
                ("onglet survolé", Some(t.chrome_hover)),
            ];
            let full_fills: [(&str, Rgba, Rgba); 6] = [
                ("Default", f.button, t.fg_soft),
                ("Default survolé", f.button_hover, t.fg_soft),
                ("Raised", f.strong, t.fg),
                ("Raised survolé", f.strong_hover, t.fg),
                ("Warn", warn(0.12), t.diag_warning),
                ("Warn survolé", warn(0.18), t.diag_warning),
            ];
            let mut bad = Vec::new();
            for (s, surface) in [("panel", t.panel), ("group", t.group), ("raised", t.raised), ("thread", t.thread)] {
                for clip in [false, true] {
                    for (n, fill) in plain_fills {
                        bad.extend(check(&clipped(&format!("{name} {n} sur {s}"), clip), plain(), surface, fill, &[focus_ring(t.accent)], clip));
                    }
                    for (n, fill, label) in full_fills {
                        let what = clipped(&format!("{name} {n} sur {s}"), clip);
                        bad.extend(check(&what, on_fill(), surface, Some(fill), &focus_ring_on_fill(t.accent, label), clip));
                        if !check(&what, on_fill(), surface, Some(fill), &[focus_ring(t.accent)], clip).is_empty() {
                            accent_alone_fails += 1;
                        }
                    }
                }
            }
            for (s, surface) in [("panel", t.panel), ("group", t.group)] {
                for clip in [false, true] {
                    let off = bordered(t.hairline).child(t.fg_faint);
                    bad.extend(check(&clipped(&format!("{name} interrupteur éteint sur {s}"), clip), off, surface, Some(f.field), &[focus_ring_bordered(t.accent)], clip));
                    let off_hover = bordered(t.fg_faint).child(t.fg_faint);
                    bad.extend(check(&clipped(&format!("{name} interrupteur éteint survolé sur {s}"), clip), off_hover, surface, Some(f.field), &[focus_ring_bordered(t.accent)], clip));
                    let on = bordered(t.switch_on).child(t.on_switch);
                    let ring = focus_ring_on_fill_bordered(t.accent, t.on_switch);
                    bad.extend(check(&clipped(&format!("{name} interrupteur allumé sur {s}"), clip), on, surface, Some(t.switch_on), &ring, clip));
                    let hover = crate::tokens::mix(t.switch_on, 0.85, t.panel);
                    let on_hover = bordered(hover).child(t.on_switch);
                    bad.extend(check(&clipped(&format!("{name} interrupteur allumé survolé sur {s}"), clip), on_hover, surface, Some(hover), &ring, clip));
                }
            }
            bad
        });
        assert_eq!(bad, Vec::<String>::new());
        // Le cas que la variante règle sur ces boutons existe bien.
        assert!(accent_alone_fails > 0);
    }

    /// Le défaut de la recette RC57G (« Éteindre », 1,20:1) : l'ombre extérieure de 2 px que
    /// posaient les réglages remplit d'accent le bouton teinté d'avertissement, sous son libellé.
    #[test]
    fn l_ombre_exterieure_des_reglages_remplit_le_bouton() {
        let t = Tokens::for_template(Template::Classic, ResolvedTheme::Graphite, Accent::Amber);
        let outer = [BoxShadow { color: t.accent.into(), offset: gpui_kit::point(gpui_kit::px(0.), gpui_kit::px(0.)), blur_radius: gpui_kit::px(0.), spread_radius: gpui_kit::px(2.), inset: false }];
        let warn = Some(Rgba { a: 0.12, ..t.diag_warning });
        let bad = check("Éteindre", Shape::at(10, 5), t.panel, warn, &outer, false);
        assert!(bad.iter().any(|b| b.contains("fond du libellé")), "{bad:?}");
        assert_eq!(check("Éteindre", Shape::at(10, 5), t.panel, warn, &[focus_ring(t.accent)], false), Vec::<String>::new());
    }

    /// Dans tout l'espace de travail, chaque ombre posée au focus clavier (`focus_visible`) passe
    /// par un anneau commun de ce module, toujours intérieur : aucune ombre faite à la main
    /// (`BoxShadow`), aucune ombre extérieure (`inset: false`), aucune copie (`ring(…)`) que GPUI
    /// peindrait sous l'élément, sur le fond de son libellé.
    #[test]
    fn aucune_ombre_de_focus_hors_de_l_element() {
        let needle = concat!(".focus", "_visible(");
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut dirs = vec![root.clone()];
        let mut files = Vec::new();
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    if path.file_name().is_some_and(|n| n != "target") {
                        dirs.push(path);
                    }
                } else if path.extension().is_some_and(|e| e == "rs") {
                    files.push(path);
                }
            }
        }
        files.sort();
        let (mut seen, mut with_shadow) = (0, 0);
        let mut bad = Vec::new();
        for path in &files {
            let src = std::fs::read_to_string(path).unwrap();
            let mut from = 0;
            while let Some(at) = src[from..].find(needle) {
                let start = from + at + needle.len();
                let mut depth = 1;
                let end = src[start..]
                    .char_indices()
                    .find(|&(_, c)| {
                        depth += match c {
                            '(' => 1,
                            ')' => -1,
                            _ => 0,
                        };
                        depth == 0
                    })
                    .map_or(src.len(), |(i, _)| start + i);
                let body = &src[start..end];
                seen += 1;
                if body.contains("shadow") {
                    with_shadow += 1;
                    if !body.contains("focus_ring") || body.contains("BoxShadow") || body.contains("inset: false") {
                        let line = src[..start].lines().count();
                        bad.push(format!("{}:{line}", path.strip_prefix(&root).unwrap_or(path).display()));
                    }
                }
                from = start;
            }
        }
        // Le parcours a bien lu l'application, pas un dossier vide.
        assert!(seen > 80 && with_shadow > 60, "{seen} focus_visible, {with_shadow} avec une ombre");
        assert_eq!(bad, Vec::<String>::new());
    }

    /// La forme rendue : nette, sans décalage, toujours intérieure. L'anneau partagé fait 2 px ;
    /// la variante des fonds pleins peint 4 px d'accent puis, par-dessus, 2 px du libellé au bord.
    /// Sous une bordure de 1 px, chaque bande gagne un point.
    #[test]
    fn forme_des_ombres() {
        let t = Tokens::for_template(Template::Classic, ResolvedTheme::Light, Accent::Blue);
        let shape = |s: &BoxShadow| (f32::from(s.spread_radius), f32::from(s.blur_radius), f32::from(s.offset.x), f32::from(s.offset.y), s.inset);
        let ring = focus_ring(t.accent);
        assert_eq!(shape(&ring), (2.0, 0.0, 0.0, 0.0, true));
        // La couleur passe par `Hsla` : égale à l'octet près.
        let same = |a: gpui_kit::Hsla, b: Rgba| {
            let a = Rgba::from(a);
            [a.r - b.r, a.g - b.g, a.b - b.b, a.a - b.a].iter().all(|d| d.abs() < 0.5 / 255.0)
        };
        assert!(same(ring.color, t.accent));
        let fill = focus_ring_on_fill(t.accent, t.on_accent);
        assert_eq!(fill.iter().map(shape).collect::<Vec<_>>(), vec![(4.0, 0.0, 0.0, 0.0, true), (2.0, 0.0, 0.0, 0.0, true)]);
        assert!(same(fill[0].color, t.accent) && same(fill[1].color, t.on_accent));
        let bordered = focus_ring_bordered(t.accent);
        assert_eq!(shape(&bordered), (3.0, 0.0, 0.0, 0.0, true));
        assert!(same(bordered.color, t.accent));
        let fill = focus_ring_on_fill_bordered(t.accent, t.on_accent);
        assert_eq!(fill.iter().map(shape).collect::<Vec<_>>(), vec![(5.0, 0.0, 0.0, 0.0, true), (3.0, 0.0, 0.0, 0.0, true)]);
        assert!(same(fill[0].color, t.accent) && same(fill[1].color, t.on_accent));
        // Le choix par variante rend exactement l'anneau correspondant.
        let shapes = |v: Vec<BoxShadow>| v.iter().map(shape).collect::<Vec<_>>();
        assert_eq!(shapes(focus_ring_for(FocusRing::Plain, t.accent)), shapes(vec![focus_ring(t.accent)]));
        assert_eq!(shapes(focus_ring_for(FocusRing::Bordered, t.accent)), shapes(vec![focus_ring_bordered(t.accent)]));
        assert_eq!(shapes(focus_ring_for(FocusRing::OnFill(t.on_accent), t.accent)), shapes(focus_ring_on_fill(t.accent, t.on_accent)));
        assert_eq!(shapes(focus_ring_for(FocusRing::OnFillBordered(t.on_accent), t.accent)), shapes(focus_ring_on_fill_bordered(t.accent, t.on_accent)));
    }
}
