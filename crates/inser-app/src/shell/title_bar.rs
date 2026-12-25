//! Barre de titre de l'éditeur, celle de VS Code : le bouton vers Agents à gauche, l'historique et le
//! centre de commandes au milieu de la fenêtre, les bascules de disposition à droite. Celle de la
//! fenêtre Agents est dans `agents_window` ; les deux partagent les chevrons de l'historique.

use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, Context, FocusHandle, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled,
    Window, div, px,
};
use inser_core::i18n::tr;
use inser_ui::TokensExt;
use inser_ui::actions::{NavigateBack, NavigateForward, QuickOpen, ToggleBottomPanel, ToggleSidebar};
use inser_ui::control::Control;
use inser_ui::primitives::{IconButton, Lucide, holds_press};
use inser_ui::typography::{self, Typography as _};
use inser_ui::vscode::{self, Codicon};
use inser_ui::window_chrome;
use inser_ui::workspace::WorkspaceHandle;

use super::Shell;

/// Les deux chevrons de la barre Agents ; `focus` : la racine de la fenêtre, qui traite leurs actions.
pub(crate) fn history(focus: &FocusHandle, icons: [Lucide; 2], (back, forward): (bool, bool), cx: &App) -> impl IntoElement + use<> {
    let studio = inser_ui::appearance::studio(cx);
    let button = |id, icon, label, enabled: bool| {
        let button = IconButton::new(id, icon, label).on_chrome().focusable().disabled(!enabled);
        if studio { button.size(Control::SM.size).icon_size(14.0) } else { button }
    };
    let (first, second) = (focus.clone(), focus.clone());
    let [left, right] = icons;
    div()
        .flex()
        .flex_none()
        .items_center()
        .child(
            button("tb-back", left, tr("Go back", "Précédent"), back)
                .shortcut("Ctrl+Alt+←")
                .on_click(move |_, w, cx| first.dispatch_action(&NavigateBack, w, cx)),
        )
        .child(
            button("tb-forward", right, tr("Go forward", "Suivant"), forward)
                .shortcut("Ctrl+Alt+→")
                .on_click(move |_, w, cx| second.dispatch_action(&NavigateForward, w, cx)),
        )
}

/// Largeur du centre de commandes : `min(38vw, 600px)`.
fn command_center_width(window: f32) -> f32 {
    (window * 0.38).min(600.0)
}

/// Ce que montre le centre de commandes : le workspace, sinon son dossier, sinon l'invite.
fn command_center_label(cx: &gpui_kit::App) -> SharedString {
    let ws = WorkspaceHandle::get(cx).read(cx);
    let folder = || match ws.folders.as_slice() {
        [] => None,
        [one] => Some(one.name.clone()),
        [first, rest @ ..] => Some(format!("{} +{}", first.name, rest.len())),
    };
    ws.name.clone().filter(|n| !n.trim().is_empty()).or_else(folder).map_or(tr("Search", "Rechercher").into(), SharedString::from)
}

pub fn render(shell: &Shell, window: &mut Window, cx: &mut Context<Shell>) -> AnyElement {
    let t = *cx.tokens();
    let w = *cx.workbench();
    let (back, forward) = shell.history_available();
    let (first, second) = (shell.focus.clone(), shell.focus.clone());
    let label = command_center_label(cx);
    let hint = tr("Search files and commands", "Rechercher des fichiers et des commandes");
    let tip = SharedString::from(format!("{hint} ({})", inser_ui::keys::label("Ctrl+P")));
    let center = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.0))
        .child(
            vscode::action("tb-back", Codicon::ArrowLeft, tr("Go back", "Précédent"))
                .on_chrome()
                .focusable()
                .disabled(!back)
                .shortcut("Ctrl+Alt+←")
                .on_click(move |_, w, cx| first.dispatch_action(&NavigateBack, w, cx)),
        )
        .child(
            vscode::action("tb-forward", Codicon::ArrowRight, tr("Go forward", "Suivant"))
                .on_chrome()
                .focusable()
                .disabled(!forward)
                .shortcut("Ctrl+Alt+→")
                .on_click(move |_, w, cx| second.dispatch_action(&NavigateForward, w, cx)),
        )
        .child(holds_press(
            div()
                .id("command-center")
                .role(gpui_kit::Role::Button)
                .aria_label(hint)
                .aria_description(label.clone())
                .ml(px(6.0))
                .flex()
                .items_center()
                .w(px(command_center_width(window.viewport_size().width.into())))
                .h(px(24.0))
                .px(px(8.0))
                .rounded(px(6.0))
                .border_1()
                .border_color(w.command_border)
                .bg(w.command)
                .text_role(typography::BUTTON_SM, cx)
                .text_color(t.fg)
                .cursor_pointer()
                .hover(move |s| s.bg(w.command_hover).border_color(w.command_hover_border))
                .child(div().min_w_0().truncate().child(label))
                .tooltip(move |window, cx| inser_ui::primitives::tooltip(tip.clone(), window, cx))
                .on_click(|_, window, cx| window.dispatch_action(Box::new(QuickOpen), cx)),
        ));
    let toggles = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.0))
        .pr(px(12.0))
        .child(
            vscode::action(
                "tb-sidebar",
                if shell.sidebar_open { Codicon::SidebarLeft } else { Codicon::SidebarLeftOff },
                tr("Sidebar", "Panneau latéral"),
            )
            .shortcut("Ctrl+B")
            .on_chrome()
            .focusable()
            .toggled(shell.sidebar_open)
            .quiet()
            .on_click(|_, window, cx| window.dispatch_action(Box::new(ToggleSidebar), cx)),
        )
        .child(
            vscode::action(
                "tb-panel",
                if shell.bottom_open { Codicon::Panel } else { Codicon::PanelOff },
                tr("Bottom panel", "Panneau du bas"),
            )
            .shortcut("Ctrl+J")
            .on_chrome()
            .focusable()
            .toggled(shell.bottom_open)
            .quiet()
            .on_click(|_, window, cx| window.dispatch_action(Box::new(ToggleBottomPanel), cx)),
        );
    // Les deux côtés se partagent la place : le centre reste au milieu de la fenêtre. Leur contenu
    // est dans un élément à part, car un retrait posé sur le côté compterait dans son partage.
    let side = |content: gpui_kit::Div| {
        div().flex_1().min_w_0().h_full().child(content.flex().size_full().items_center())
    };
    let inset = window_chrome::left_padding(window);
    let viewport: f32 = window.viewport_size().width.into();
    // Le côté gauche, avant l'historique et le centre de commandes.
    let room = (viewport - command_center_width(viewport) - 58.0) / 2.0 - inset;
    let switch = inser_ui::mode::switch(true, &shell.switch_focus, room, cx);
    div()
        .flex()
        .flex_none()
        .items_center()
        .h(px(vscode::TITLE_BAR))
        .when(cfg!(target_os = "macos"), |d| d.pt(px(2.0)))
        .child(side(
            div()
                .pl(px(inset))
                .child(switch)
                .child(window_chrome::drag_region("tb-drag-left").min_w_0()),
        ))
        .child(center)
        .child(side(div().child(window_chrome::drag_region("tb-drag").min_w_0()).child(toggles).children(window_chrome::controls())))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn le_centre_de_commandes_suit_la_fenetre_jusqu_a_600_px() {
        assert_eq!(command_center_width(1000.0), 380.0);
        assert_eq!(command_center_width(3000.0), 600.0);
        // Fenêtre minimale : les feux, les onglets de mode et l'historique tiennent à gauche.
        let left = (720.0 - (22.0 * 2.0 + 4.0 * 2.0 + 6.0) - command_center_width(720.0)) / 2.0;
        assert!(left >= 80.0 + 26.0 + 56.0, "{left}");
    }
}
