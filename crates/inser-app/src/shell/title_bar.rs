//! Barre de titre commune aux deux modes. Les chevrons parcourent l'historique du mode
//! affiché. Barre latérale masquée, les deux onglets réapparaissent ici sous forme d'icônes. Studio
//! les y garde toujours, en tête et à la même place dans les deux modes : le pointeur qui vient de
//! changer de mode est déjà sur l'autre onglet.

use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{AnyElement, Context, IntoElement, ParentElement, Styled, Window, div, px};
use inser_core::i18n::tr;
use inser_ui::actions::{NavigateBack, NavigateForward, OpenFolder, ToggleSidebar};
use inser_ui::control::Control;
use inser_ui::metrics::TITLE_BAR;
use inser_ui::primitives::{IconButton, Lucide};
use inser_ui::window_chrome;

use super::{Mode, Shell};

fn history(shell: &Shell, cx: &mut Context<Shell>) -> impl IntoElement + use<> {
    let (back, forward) = shell.history_available(cx);
    let button = |id, icon, label, enabled: bool| {
        let button = IconButton::new(id, icon, label).on_chrome().focusable().disabled(!enabled);
        if inser_ui::appearance::studio(cx) { button.size(Control::MD.size) } else { button }
    };
    let (first, second) = (shell.focus.clone(), shell.focus.clone());
    div()
        .flex()
        .flex_none()
        .child(
            button("tb-back", Lucide::ChevronLeft, tr("Go back", "Précédent"), back)
                .shortcut("Ctrl+Alt+←")
                .on_click(move |_, w, cx| first.dispatch_action(&NavigateBack, w, cx)),
        )
        .child(
            button("tb-forward", Lucide::ChevronRight, tr("Go forward", "Suivant"), forward)
                .shortcut("Ctrl+Alt+→")
                .on_click(move |_, w, cx| second.dispatch_action(&NavigateForward, w, cx)),
        )
}

/// Icône du bouton qui replie le panneau latéral, en miroir quand il est ouvert.
/// `progress` : avancement du pliage (0 replié, 1 ouvert) ; l'échelle passe de 1 à -1.
fn panel_icon(progress: f32) -> gpui_kit::component::Icon {
    let icon = gpui_kit::component::Icon::from(Lucide::PanelLeft);
    let x = 1.0 - 2.0 * progress;
    if x < 1.0 { icon.transform(gpui_kit::Transformation::scale(gpui_kit::size(x, 1.0))) } else { icon }
}

/// Le cadre commun aux deux barres.
fn bar(window: &Window) -> gpui_kit::Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .h(px(TITLE_BAR))
        .gap(px(4.0))
        .pl(px(window_chrome::left_padding(window)))
        .pr(px(6.0))
}

pub fn render(shell: &Shell, window: &mut Window, cx: &mut Context<Shell>) -> AnyElement {
    let studio = inser_ui::appearance::studio(cx);
    if let Some(agents) = shell.slots.agents.as_ref().filter(|_| shell.mode == Mode::Agents) {
        let store = agents.view.read(cx).store().clone();
        let viewport = window.viewport_size().width.into();
        let agents = &agents.title;
        let (leading, trailing) = (agents.leading.clone(), agents.trailing.clone());
        let s = store.read(cx);
        if inser_agents_shell::bar_joined(s, viewport, cx) {
            // Studio : la barre tient au-dessus de la barre latérale, le bouton qui la replie au
            // bout. Les commandes de droite sont dans l'en-tête du volet.
            let width = inser_agents_shell::joined_bar_width(s, cx);
            return bar(window)
                .w(px(width))
                // Le bouton de repli finit au bord des lignes de la barre latérale.
                .pr(px(8.0))
                // Serrée : tout tient dès la largeur minimale de la barre latérale (`NAV_WIDTH.min`).
                .gap(px(2.0))
                .child(inser_ui::mode::tabs(&shell.mode_focus, None, cx))
                .child(history(shell, cx))
                .child(window_chrome::drag_region("tb-agents-joined").min_w_0())
                .child(div().flex_none().h_full().child(leading))
                .into_any_element();
        }
        let nav_shown = inser_agents_shell::nav_shown(s, viewport);
        return bar(window)
            .when(studio, |d| d.gap(px(2.0)).child(inser_ui::mode::tabs(&shell.mode_focus, None, cx)))
            .child(div().flex_none().h_full().child(leading))
            .child(history(shell, cx))
            .when(!nav_shown && !studio, |d| {
                d.child(inser_ui::mode::tabs(&shell.mode_focus, None, cx))
            })
            .child(window_chrome::drag_region("tb-agents-trailing").child(trailing))
            .children(window_chrome::controls())
            .into_any_element();
    }
    bar(window)
        .when(studio, |d| d.gap(px(2.0)).child(inser_ui::mode::tabs(&shell.mode_focus, None, cx)))
        .child(
            // `fold-flip` : l'icône est retournée quand le panneau est ouvert.
            IconButton::new("tb-sidebar", panel_icon(shell.sidebar_progress), tr("Sidebar", "Panneau latéral"))
                .shortcut("Ctrl+B")
                .on_chrome()
                .focusable()
                .pressed(shell.sidebar_open)
                .on_click(|_, window, cx| window.dispatch_action(Box::new(ToggleSidebar), cx)),
        )
        .child(history(shell, cx))
        .when(!shell.sidebar_open && !studio, |d| d.child(inser_ui::mode::tabs(&shell.mode_focus, None, cx)))
        .child(
            IconButton::new("tb-open", Lucide::FolderOpen, tr("Open folder", "Ouvrir un dossier"))
                .shortcut("Ctrl+O")
                .on_chrome()
                .focusable()
                .on_click(|_, window, cx| window.dispatch_action(Box::new(OpenFolder), cx)),
        )
        .child(window_chrome::drag_region("tb-drag"))
        .children(window_chrome::controls())
        .into_any_element()
}
