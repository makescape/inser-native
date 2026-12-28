//! Emplacements de la dernière disposition, sans remonter les vues des outils.

use super::*;
use gpui_kit::base::Button;
use inser_agents::review::panel::SessionPanel;
use inser_agents::review::tabs::LayoutScope;
use inser_ui::primitives::focus_ring_bordered;

impl ContextPanel {
    pub(super) fn restore_layout(&mut self, task: &str, cx: &mut Context<Self>) {
        #[cfg(test)]
        super::layout_tests::provide_layout(&self.tabs, task, cx);
        let Some(old) = self.tabs.update(cx, |tabs, cx| tabs.bind_session(task, cx)) else { return };
        // Une autre connexion peut reprendre le même identifiant de session.
        self.views.retain(|(owner, _), _| owner != task);
        self.last_focus.borrow_mut().retain(|(owner, _), _| owner != task);
        self.changes.remove(task);
        self.devices.remove(task);
        self.shown = None;
        self.menu = None;
        self.change_panes.leave_overview();
        Self::dispose(old.open, cx);
    }

    fn action(&self, task: &str, tab: &ReviewTab, cx: &App) -> Option<(&'static str, LayoutScope)> {
        let store = self.store.read(cx);
        if self.task(cx).as_deref() != Some(task) || store.is_detached(task) != self.owner.is_some()
            || (self.owner.is_none() && (!store.context_open || crate::view::panel_session(store) != Some(task)))
        {
            return None;
        }
        let scope = self.tabs.read(cx).inactive_target(task, tab, cx)?;
        let label = match tab.tool() {
            TabKind::Terminal if store.released_copy(task).is_some() => None,
            TabKind::Terminal if store.is_bash() => LocalTerminal::for_task(task, cx)
                .map(|_| tr("Open a local terminal", "Ouvrir un terminal local")),
            TabKind::Terminal => Some(tr("Open a terminal", "Ouvrir un terminal")),
            // Une fenêtre secondaire possède sa propre fiche. Ne jamais basculer la principale.
            TabKind::Preview => (self.owner.is_none() && SessionPanel::available(task, cx) && !SessionPanel::shown(task, cx))
                .then(|| tr("Show session panel", "Afficher la fiche de session")),
            tool => tool.entry().filter(|t| t.offered(cx)).map(|_| tr("Open this tool", "Ouvrir cet outil")),
        }?;
        Some((label, scope))
    }

    fn activate(&self, task: &str, tab: &ReviewTab, target: &LayoutScope, window: &mut Window, cx: &mut App) {
        if self.action(task, tab, cx).is_none_or(|(_, current)| &current != target) {
            return;
        }
        self.focus_tabs(window, cx);
        match tab.tool() {
            TabKind::Terminal if LocalTerminal::bash(cx) => {
                if let Some(local) = LocalTerminal::for_task(task, cx) {
                    local.open(cx);
                }
            }
            TabKind::Terminal => {
                self.tabs.update(cx, |tabs, cx| tabs.open_terminal(task, cx));
            }
            TabKind::Preview => crate::view::toggle_session_panel(window, cx),
            tool => {
                if let Some(entry) = tool.entry() {
                    self.tabs.update(cx, |tabs, cx| tabs.show(task, entry, cx));
                }
            }
        }
    }

    pub(super) fn inactive(
        &self, task: &str, tab: &ReviewTab, open: &[ReviewTab], cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = *cx.tokens();
        let title = shown_label(tab, open, cx);
        let action = self.action(task, tab, cx);
        let text = match tab.tool() {
            TabKind::Preview => tr(
                "No page was reopened. Choose a verified server in the session panel to open a new preview.",
                "Aucune page n’a été rouverte. Choisis un serveur vérifié sur la fiche de session pour ouvrir un nouvel aperçu.",
            ),
            TabKind::Terminal if action.is_some() => tr(
                "Start a new terminal in this session’s folder. No previous commands will run.",
                "Ouvre un nouveau terminal dans le dossier de la session. Aucune commande précédente ne sera relancée.",
            ),
            _ if action.is_none() => tr(
                "This tool is currently unavailable for this session.",
                "Cet outil est actuellement indisponible pour cette session.",
            ),
            _ => tr(
                "This tab kept its place. Open the tool to load the session’s current data.",
                "Cet onglet a gardé sa place. Ouvre l’outil pour charger les données actuelles de la session.",
            ),
        };
        let task = task.to_owned();
        let tab = tab.clone();
        div().id("agents-ctx-inactive").flex_1().min_h_0().overflow_y_scroll()
            .child(div().flex().flex_col().items_center().justify_center().min_h_full()
                .gap(px(10.0)).p(px(18.0)).text_center()
                .child(div().id("inactive-tab-title").role(gpui_kit::Role::Heading).aria_label(title.clone())
                    .text_role(typography::EMPTY_TITLE, cx).text_color(t.fg).child(title).test_support())
                .child(div().id("inactive-tab-detail").role(gpui_kit::Role::Label).aria_label(text)
                    .max_w(px(320.0)).text_role(typography::BODY, cx).text_color(t.fg_muted).child(text).test_support())
                .children(action.map(|(label, target)| {
                    Button::new("activate-inactive-tab")
                        .accessibility_label(label)
                        .control(Control::LG, (28.0, 7.0), cx)
                        .px(px(10.0)).border_1().border_color(t.hairline)
                        .cursor_pointer().hover(move |d| d.bg(t.chrome_hover).text_color(t.fg))
                        .focus_visible(move |d| d.shadow(vec![focus_ring_bordered(t.accent)]))
                        .on_click(cx.listener(move |panel, _, window, cx| panel.activate(&task, &tab, &target, window, cx)))
                        .child(label)
                })))
            .into_any_element()
    }
}
