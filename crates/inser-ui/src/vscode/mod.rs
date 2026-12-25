//! Le mode Editor reprend l'interface de VS Code : sa disposition « Modern UI », celle par
//! défaut depuis 1.152 (`src/vs/workbench/contrib/modernUI`, MIT). Ce module en donne les mesures,
//! relevées dans ses feuilles de style et dans son rendu, et les briques que partagent les vues.
//! Couleurs : celles du mode Agents, voir [`theme`]. Icônes : [`crate::codicon`].

pub mod theme;

use gpui_kit::component::Icon;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, Div, ElementId, FontWeight, InteractiveElement, IntoElement, ParentElement, PathBuilder, Rgba, Role,
    SharedString, Stateful, StatefulInteractiveElement, Styled, canvas, div, point, px,
};

pub use crate::codicon::Codicon;
use crate::TokensExt;
use crate::primitives::{IconButton, Spin, focus_ring, spin};
use crate::typography::{self, Leading, Typography as _};

/// Barre de titre (`DEFAULT_CUSTOM_TITLEBAR_HEIGHT`).
pub const TITLE_BAR: f32 = 35.0;
/// Ordonnée du centre des contrôles de la barre de titre sous macOS : 2 px de marge en haut.
pub const TITLE_CENTER: f32 = 18.5;
/// Barre d'état : 22 px, et la marge que les cartes flottantes lui ajoutent. Ses éléments y sont
/// centrés, à égale distance des cartes et du bord de la fenêtre.
pub const STATUS_BAR: f32 = 28.0;
const STATUS_ITEM: f32 = 20.0;
/// Un fond plein pèse plus qu'un survol : il est plus bas.
const STATUS_ITEM_FILLED: f32 = 18.0;
/// Marge de la fenêtre et interstice entre deux cartes (`FLOATING_PANEL_MARGIN`).
pub const GAP: f32 = 4.0;
/// Rayon d'une carte (`cornerRadius.large`) et des petits contrôles (`cornerRadius.small`).
pub const RADIUS: f32 = 8.0;
pub const RADIUS_SMALL: f32 = 4.0;
/// Barre d'activités, filets compris ; une vue y occupe 36 px, 8 px avant la suivante.
pub const ACTIVITY_BAR: f32 = 44.0;
pub const ACTIVITY: f32 = 36.0;
pub const ACTIVITY_GAP: f32 = 8.0;
/// Titre d'une vue latérale, en-tête d'une de ses sections, ligne d'un arbre.
pub const VIEW_TITLE: f32 = 32.0;
pub const PANE_HEADER: f32 = 28.0;
pub const ROW: f32 = 22.0;
/// Décalage par niveau d'un arbre (`workbench.tree.indent`).
pub const INDENT: f32 = 8.0;
/// Bande d'onglets de l'éditeur et du panneau du bas, filet du bas compris.
pub const TAB_STRIP: f32 = 32.0;
pub const BREADCRUMB: f32 = 22.0;

/// Le rayon intérieur d'une carte, sous son filet de 1 px. GPUI rogne en rectangle : un fond posé
/// au bord d'une carte arrondit lui-même ses coins.
pub const INNER_RADIUS: f32 = RADIUS - 1.0;

/// Une carte flottante : `fill`, filet `surface_border`, rayon de 8 px.
pub fn card(fill: Rgba, cx: &App) -> Div {
    div()
        .flex()
        .flex_col()
        .overflow_hidden()
        .bg(fill)
        .rounded(px(RADIUS))
        .border_1()
        .border_color(cx.workbench().surface_border)
}

/// Une action de barre d'outils : 22 px, icône de 16 px.
pub fn action(id: impl Into<ElementId>, icon: impl Into<Icon>, label: impl Into<SharedString>) -> IconButton {
    IconButton::new(id, icon, label).size(22.0).icon_size(16.0)
}

/// Le témoin d'une attente : `codicon-loading`, un tour en 1,5 s (`codicon-modifier-spin`).
pub fn spinner(size: f32) -> Spin {
    spin(Icon::from(Codicon::Loading).size(px(size)).flex_none(), std::time::Duration::from_millis(1500))
}

/// Le titre d'une vue latérale, 12 px semi-gras. Ses actions s'ajoutent à la suite.
pub fn view_title(id: &'static str, label: impl Into<SharedString>, cx: &App) -> Div {
    let label: SharedString = label.into();
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.0))
        .h(px(VIEW_TITLE))
        .pl(px(12.0))
        .pr(px(4.0))
        .child(
            div()
                .id(id)
                .role(Role::Heading)
                .aria_label(label.clone())
                .flex_1()
                .min_w_0()
                .truncate()
                .text_role(typography::SECTION_HEADER.weight(FontWeight::SEMIBOLD), cx)
                .text_color(cx.tokens().fg)
                .child(label),
        )
}

/// L'en-tête d'une section : chevron de 16 px, libellé de 12 px semi-gras. L'appelant pose le clic
/// et les actions ; le nom de groupe d'éléments sert à les montrer au survol.
pub fn pane_header(id: impl Into<ElementId>, label: impl Into<SharedString>, open: bool, cx: &App) -> Stateful<Div> {
    let label: SharedString = label.into();
    let t = *cx.tokens();
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .aria_expanded(open)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(2.0))
        .h(px(PANE_HEADER))
        .mx(px(4.0))
        .pl(px(6.0))
        .pr(px(2.0))
        .rounded(px(RADIUS_SMALL))
        .cursor_pointer()
        .hover(move |s| s.bg(t.chrome_hover))
        .text_role(typography::SECTION_HEADER.weight(FontWeight::SEMIBOLD), cx)
        .text_color(t.fg)
        .child(twistie(open, cx))
        .child(div().min_w_0().truncate().child(label))
}

/// Le chevron d'un nœud d'arbre ou d'une section.
pub fn twistie(open: bool, cx: &App) -> Icon {
    Icon::from(if open { Codicon::ChevronDown } else { Codicon::ChevronRight }).size(px(16.0)).flex_none().text_color(cx.tokens().fg)
}

/// Bouton plein d'une vue vide (« Open Folder ») : 26 px, libellé centré de 12 px.
pub fn button(id: impl Into<ElementId>, label: impl Into<SharedString>, cx: &App) -> Stateful<Div> {
    let label: SharedString = label.into();
    let w = *cx.workbench();
    let accent = cx.tokens().accent;
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .tab_index(0)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(26.0))
        .px(px(8.0))
        .rounded(px(RADIUS_SMALL))
        .bg(w.button)
        .text_role(typography::BUTTON_SM, cx)
        .text_color(w.button_fg)
        .cursor_pointer()
        .hover(move |s| s.bg(w.button_hover))
        .focus_visible(move |s| s.shadow(crate::primitives::focus_ring_on_fill(accent, w.button_fg)))
        .child(div().min_w_0().truncate().child(label))
}

/// Une phrase d'une vue vide.
pub fn paragraph(id: &'static str, text: impl Into<SharedString>, cx: &App) -> Stateful<Div> {
    let text: SharedString = text.into();
    div()
        .id(id)
        .role(Role::Label)
        .aria_label(text.clone())
        .text_role(typography::BODY, cx)
        .text_color(cx.tokens().fg)
        .child(text)
}

/// Les touches d'un raccourci, une case par touche (`Ctrl+Maj+P` → ⇧ ⌘ P).
pub fn keycaps(shortcut: &str, cx: &App) -> Div {
    let w = *cx.workbench();
    let t = *cx.tokens();
    div().flex().flex_none().items_center().gap(px(4.0)).children(split_keys(&crate::keys::label(shortcut)).into_iter().map(move |key| {
        div()
            .flex()
            .items_center()
            .justify_center()
            .min_w(px(24.0))
            .h(px(18.0))
            .px(px(5.0))
            .rounded(px(3.0))
            .bg(w.key)
            .border_b_1()
            .border_color(w.key_border)
            .text_size(typography::scaled(11.0, cx))
            .text_color(t.fg)
            .child(SharedString::from(key))
    }))
}

/// « ⇧⌘P » donne trois touches ; « Ctrl+Maj+P » aussi ; « F1 » reste entière.
fn split_keys(label: &str) -> Vec<String> {
    let mut keys = Vec::new();
    for step in label.split(' ') {
        if step.len() > 1 && step.contains('+') {
            keys.extend(step.split('+').filter(|k| !k.is_empty()).map(str::to_owned));
            continue;
        }
        let symbols = step.chars().take_while(|c| "⌃⌥⇧⌘".contains(*c)).count();
        keys.extend(step.chars().take(symbols).map(String::from));
        let rest: String = step.chars().skip(symbols).collect();
        if !rest.is_empty() {
            keys.push(rest);
        }
    }
    keys
}

/// Une bande d'onglets reliés : fond de 32 px, filet du bas sous les onglets. Ses coins du haut
/// suivent ceux de la carte.
pub fn tab_strip(cx: &App) -> Div {
    let w = *cx.workbench();
    div()
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .h(px(TAB_STRIP))
        .rounded_t(px(INNER_RADIUS))
        .bg(w.tab_strip)
        .child(div().absolute().left_0().right_0().bottom_0().h(px(1.0)).bg(w.surface_border))
}

/// Le fond de l'onglet actif, à poser en premier enfant d'un onglet `relative` : il se fond dans
/// `fill`, la surface qui suit, par deux raccords arrondis. `first` : au bord de la carte, il n'a pas
/// de raccord à gauche.
pub fn tab_cap(fill: Rgba, first: bool, cx: &App) -> Div {
    let line = cx.workbench().surface_border;
    div()
        .absolute()
        .inset_0()
        .child(
            div()
                .absolute()
                .inset_0()
                .rounded_t(px(INNER_RADIUS))
                .bg(fill)
                .border_t_1()
                .border_r_1()
                .when(!first, |d| d.border_l_1())
                .border_color(line),
        )
        // La dernière ligne cache le filet de la bande et les bords de l'onglet.
        .child(div().absolute().left_0().right_0().bottom_0().h(px(1.0)).bg(fill))
        .when(!first, |d| d.child(shoulder(true, fill, line)))
        .child(shoulder(false, fill, line))
}

/// Le raccord entre un onglet actif et la surface sous la bande : un coin creux de 7 px, à gauche
/// ou à droite de l'onglet.
fn shoulder(left: bool, fill: Rgba, line: Rgba) -> impl IntoElement {
    let side = INNER_RADIUS;
    let el = canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let (x, y) = (bounds.origin.x, bounds.origin.y);
            // L'arc, du bas extérieur jusqu'au flanc de l'onglet, autour du coin haut extérieur.
            let arc = |b: &mut PathBuilder, from_corner: bool| {
                const STEPS: usize = 8;
                for i in 0..=STEPS {
                    let a = std::f32::consts::FRAC_PI_2 * (1.0 - i as f32 / STEPS as f32);
                    let (dx, dy) = (side * a.cos(), side * a.sin());
                    let p = point(x + px(if left { dx } else { side - dx }), y + px(dy));
                    if i == 0 && !from_corner { b.move_to(p) } else { b.line_to(p) }
                }
            };
            let corner = point(x + px(if left { side } else { 0.0 }), y + px(side));
            let mut shape = PathBuilder::fill();
            shape.move_to(corner);
            arc(&mut shape, true);
            shape.line_to(corner);
            if let Ok(path) = shape.build() {
                window.paint_path(path, fill);
            }
            let mut edge = PathBuilder::stroke(px(1.0));
            arc(&mut edge, false);
            if let Ok(path) = edge.build() {
                window.paint_path(path, line);
            }
        },
    )
    .absolute()
    .bottom_0()
    .size(px(side));
    if left { el.left(px(-side)) } else { el.right(px(-side)) }
}

/// La poignée entre deux cartes : trois points, et rien de plus au survol ni pendant le glisser. VS
/// Code y peint un trait `focusBorder` ; inser s'en passe, le curseur suffit. L'appelant pose la
/// taille, le curseur et l'écoute.
pub fn sash(vertical: bool, cx: &App) -> AnyElement {
    let grip = cx.workbench().grip;
    div()
        .flex()
        .size_full()
        .items_center()
        .justify_center()
        .gap(px(3.0))
        .when(vertical, |d| d.flex_col())
        .children((0..3).map(|_| div().flex_none().size(px(2.0)).rounded_full().bg(grip)))
        .into_any_element()
}

/// Un élément cliquable de la barre d'état : 20 px, 12 px de texte, fond au survol.
pub fn status_item(id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
    let (hover, fg) = (cx.workbench().status_hover, cx.tokens().fg);
    status_base(id, cx).hover(move |s| s.bg(hover).text_color(fg))
}

/// Le même sur fond plein (`statusBarItem.remoteBackground`), 18 px et 11 px de texte. GPUI refuse un second `hover` sur un
/// élément : le sien remplace celui de [`status_item`], il ne s'y ajoute pas.
pub fn status_item_filled(id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
    let w = *cx.workbench();
    status_base(id, cx)
        .h(px(STATUS_ITEM_FILLED))
        .text_size(typography::scaled(11.0, cx))
        .bg(w.badge)
        .text_color(w.badge_fg)
        .hover(move |s| s.bg(w.badge_hover).text_color(w.badge_fg))
}

fn status_base(id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Button)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.0))
        .h(px(STATUS_ITEM))
        .px(px(6.0))
        .rounded(px(RADIUS_SMALL))
        .text_size(typography::scaled(typography::size::XS, cx))
        .text_color(cx.tokens().fg_muted)
        .cursor_pointer()
}

/// Un lien de la page d'accueil.
pub fn link(id: impl Into<ElementId>, label: impl Into<SharedString>, cx: &App) -> Stateful<Div> {
    let label: SharedString = label.into();
    let color = cx.workbench().link;
    let accent = cx.tokens().accent;
    div()
        .id(id)
        .role(Role::Link)
        .aria_label(label.clone())
        .tab_index(0)
        .flex()
        .items_center()
        .rounded(px(2.0))
        .text_role(typography::BODY.leading(Leading::Px(24.0)), cx)
        .text_color(color)
        .cursor_pointer()
        .hover(|s| s.underline())
        .focus_visible(move |s| s.shadow(vec![focus_ring(accent)]))
        .child(label)
}

/// Pastille d'une vue de la barre d'activités : 16 px, 10 px de texte ; au-delà de 99, « 99+ ».
pub fn activity_badge(count: usize, cx: &App) -> Option<Div> {
    let w = *cx.workbench();
    (count > 0).then(|| {
        div()
            .absolute()
            .top(px(18.0))
            .right(px(3.0))
            .flex()
            .items_center()
            .justify_center()
            .min_w(px(16.0))
            .h(px(16.0))
            .px(px(4.0))
            .rounded_full()
            .bg(w.badge)
            .text_color(w.badge_fg)
            .text_size(px(10.0))
            .line_height(px(16.0))
            .child(SharedString::from(if count > 99 { "99+".to_string() } else { count.to_string() }))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn une_case_par_touche() {
        assert_eq!(split_keys("⇧⌘P"), ["⇧", "⌘", "P"]);
        assert_eq!(split_keys("Ctrl+Maj+P"), ["Ctrl", "Maj", "P"]);
        assert_eq!(split_keys("⌘K W"), ["⌘", "K", "W"]);
        assert_eq!(split_keys("F1"), ["F1"]);
        assert_eq!(split_keys("⌃`"), ["⌃", "`"]);
    }
}
