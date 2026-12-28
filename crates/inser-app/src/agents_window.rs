//! La fenêtre Agents : la vue d'`inser-agents-shell` sous sa barre de titre. Celle de l'éditeur est
//! `shell::Shell`.

use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    Action, AnyElement, AppContext, Context, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement, ParentElement, Render,
    Styled, Subscription, Window, div, px,
};
use inser_agents::compose::drafts::DraftsStore;
use inser_agents::store::AgentsStore;
use inser_ui::actions::*;
use inser_ui::appearance::{Surface, paint_surface};
use inser_ui::control::Control;
use inser_ui::primitives::{Lucide, chassis};
use inser_ui::typography::{self, Typography as _};
use inser_ui::window_chrome;

use crate::shell::{place_traffic_lights, title_bar};
use crate::state::{Mode, window_title};
use crate::windows;

/// Marge à droite de la barre rangée au-dessus de la barre latérale : le bord de ses cartes.
const JOINED_END: f32 = 2.0;

pub struct AgentsWindow {
    view: Entity<inser_agents_shell::AgentsView>,
    title: inser_agents_shell::AgentsTitleBar,
    focus: FocusHandle,
    /// Le bouton « IDE » de la barre de titre.
    switch_focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl AgentsWindow {
    /// Crée la vue Agents, qui se connecte au harness : il ne démarre pas pour l'éditeur seul.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let view = cx.new(|cx| inser_agents_shell::AgentsView::new(window, cx));
        let title = inser_agents_shell::AgentsTitleBar::new(window, cx);
        let drafts = DraftsStore::global(cx);
        let update = inser_agents::app_update::AppUpdateModel::global(cx);
        let subscriptions = vec![
            // Une session affichée n'est lue que si la fenêtre est devant : sinon, un tour qui finit
            // s'y signale comme ailleurs.
            cx.observe_window_activation(window, |_, window, cx| {
                let active = window.is_window_active();
                if active {
                    windows::front(Mode::Agents, cx);
                }
                AgentsStore::global(cx).update(cx, |s, cx| s.set_window_focused(active, cx));
            }),
            // Le contrôle qui tenait le clavier a disparu (« Arrêter ce sous-agent » une fois cliqué) :
            // sans repli, les raccourcis de la fenêtre n'atteindraient plus rien. La fiche de session,
            // prévenue avant, a pu déjà le reprendre.
            cx.on_focus_lost(window, |this: &mut Self, window, cx| {
                let target = this.view.read(cx).focus_handle(cx);
                if window.focused(cx).is_none_or(|focus| !focus.is_rendered(window)) {
                    window.focus(&target, cx);
                }
            }),
            // La barre dépend de la place réelle de la navigation et des cibles encore valides.
            cx.observe(&view, |_, _, cx| cx.notify()),
            cx.observe(&drafts, |_, _, cx| cx.notify()),
            cx.observe(&update, |_, _, cx| cx.notify()),
            // Changer de template déplace la barre de titre.
            cx.observe_global_in::<inser_ui::appearance::InserTheme>(window, |_, window, cx| place_traffic_lights(Mode::Agents, window, cx)),
        ];
        // Le thème « Système » suit Windows.
        inser_ui::appearance::follow_window(window, cx);
        window.set_window_title(&window_title(Mode::Agents, None));
        place_traffic_lights(Mode::Agents, window, cx);
        let target = view.read(cx).focus_handle(cx);
        window.focus(&target, cx);
        Self { view, title, focus: cx.focus_handle(), switch_focus: cx.focus_handle().tab_stop(true), _subscriptions: subscriptions }
    }

    #[cfg(test)]
    pub(crate) fn switch_focus(&self) -> &FocusHandle {
        &self.switch_focus
    }

    fn history_available(&self, cx: &mut gpui_kit::App) -> (bool, bool) {
        let dialogs = inser_agents_shell::dialogs::Dialogs::global(cx);
        if dialogs.read(cx).open.is_some()
            || inser_agents_shell::app_update::screen_shown(cx)
            || inser_agents_shell::harness_update::screen_shown(cx)
        {
            return (false, false);
        }
        let drafts = DraftsStore::global(cx);
        let store = self.view.read(cx).store().read(cx);
        if store.adding_project || store.palette_open {
            return (false, false);
        }
        store.history_available(drafts.read(cx))
    }

    fn navigate(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (previous, next) = self.history_available(cx);
        if (back && !previous) || (!back && !next) {
            return;
        }
        let view = self.view.read(cx);
        let store = view.store().clone();
        // Le contrôle qui avait le focus peut appartenir à l'écran qui disparaît.
        window.focus(&view.focus_handle(cx), cx);
        store.update(cx, |s, cx| if back { s.go_back(cx) } else { s.go_forward(cx) });
    }

    fn title_bar(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let studio = inser_ui::appearance::studio(cx);
        let store = self.view.read(cx).store().clone();
        let viewport = window.viewport_size().width.into();
        let (leading, trailing) = (self.title.leading.clone(), self.title.trailing.clone());
        let (back, forward) = self.history_available(cx);
        let icons = if studio { [Lucide::ArrowLeft, Lucide::ArrowRight] } else { [Lucide::ChevronLeft, Lucide::ChevronRight] };
        let history = title_bar::history(&self.focus, icons, (back, forward), cx);
        // La barre latérale porte le bouton « IDE » ; ici, seulement quand elle ne le montre pas.
        let ide = !inser_agents_shell::sidebar_has_ide(store.read(cx), viewport);
        let switch = |room: f32, cx: &gpui_kit::App| inser_ui::mode::switch(false, &self.switch_focus, room, cx);
        let height = inser_agents_shell::bar_height(cx);
        let bar = div()
            .flex()
            .flex_none()
            .items_center()
            .h(px(height))
            .pt(px(2.0 * inser_agents_shell::bar_center(cx) - height))
            .gap(px(4.0))
            .pl(px(window_chrome::left_padding(window)))
            .pr(px(6.0));
        let s = store.read(cx);
        if inser_agents_shell::bar_joined(s, viewport, cx) {
            // Studio : la barre tient au-dessus de la barre latérale. Les commandes de droite sont
            // dans l'en-tête du volet.
            let width = inser_agents_shell::joined_bar_width(s, cx);
            let room = width - window_chrome::left_padding(window) - Control::MD.size - JOINED_END;
            let named = if ide { inser_ui::mode::switch_width(room, cx) } else { 0.0 };
            let arrows = room >= named + 2.0 * Control::SM.size;
            return bar
                .w(px(width))
                .gap(px(0.0))
                .pr(px(JOINED_END))
                .child(div().flex_none().h_full().child(leading))
                .when(ide, |d| d.child(switch(room, cx)))
                .child(window_chrome::drag_region("tb-agents-joined").min_w_0())
                .when(arrows, |d| d.child(history))
                .into_any_element();
        }
        bar.child(div().flex_none().h_full().child(leading))
            .when(studio, |d| d.gap(px(0.0)))
            .when(ide, |d| d.child(switch(viewport / 3.0, cx)))
            .child(history)
            .child(window_chrome::drag_region("tb-agents-trailing").child(trailing))
            .children(window_chrome::controls())
            .into_any_element()
    }
}

/// Une vue ou un panneau de l'éditeur demandé d'ici : sa fenêtre l'affiche.
fn in_editor<A: Action>(d: gpui_kit::Stateful<gpui_kit::Div>) -> gpui_kit::Stateful<gpui_kit::Div> {
    d.on_action(|action: &A, _, cx| {
        let action = action.boxed_clone();
        windows::show_then(Mode::Editor, cx, move |window, cx| window.dispatch_action(action, cx));
    })
}

impl Focusable for AgentsWindow {
    fn focus_handle(&self, _: &gpui_kit::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for AgentsWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        paint_surface(Surface::Agents, cx);
        let bar = self.title_bar(window, cx);
        let frame = chassis(cx)
            .relative()
            .id("agents-window")
            .key_context("Shell")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            // Les éléments sans rôle propre héritent du corps standard (13/18).
            .text_role(typography::BODY, cx)
            // Une fenêtre pilotée reçoit les clics sans être activée.
            .capture_any_mouse_down(|_, _, cx| windows::front(Mode::Agents, cx))
            // La barre est hors de l'arbre de la vue.
            .on_action(cx.listener(|this, _: &ToggleSidebar, window, cx| {
                this.view.read(cx).focus_handle(cx).dispatch_action(&ToggleSidebar, window, cx);
            }))
            .on_action(cx.listener(|this, _: &NavigateBack, window, cx| this.navigate(true, window, cx)))
            .on_action(cx.listener(|this, _: &NavigateForward, window, cx| this.navigate(false, window, cx)))
            .on_action(cx.listener(|this, _: &OpenSettings, window, cx| {
                let focus = this.view.read(cx).focus_handle(cx);
                window.focus(&focus, cx);
                AgentsStore::global(cx).update(cx, |s, cx| s.open_settings(None, cx));
            }));
        let frame = in_editor::<ToggleBottomPanel>(frame);
        let frame = in_editor::<ToggleTerminal>(frame);
        let frame = in_editor::<ShowExplorer>(frame);
        let frame = in_editor::<FindInFiles>(frame);
        let frame = in_editor::<ShowSearch>(frame);
        let frame = in_editor::<ShowGit>(frame);
        let frame = in_editor::<ShowRemote>(frame);
        let frame = in_editor::<ShowTerminal>(frame);
        let frame = in_editor::<ShowProblems>(frame);
        let frame = in_editor::<ShowReferences>(frame);
        // SP-A02 : le corps est rendu avant la barre (qui garde sa place et sa position, peinte
        // par-dessus) : le bouton de la fiche suit la colonne mesurée dans la même image.
        // Studio, boutons de fenêtre à gauche : la barre flotte sur le corps, qui monte en haut.
        let body = div().relative().flex().flex_col().flex_1().min_h_0().child(self.view.clone());
        inser_agents_shell::bar_over_body(frame, bar, body, cx)
    }
}
