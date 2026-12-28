//! Passage entre les sessions visibles depuis l'onglet Changements.

use std::cell::Cell;

use gpui_kit::{AnyWindowHandle, Focusable as _, base::Button};
use inser_agents::derive::{copy_label, is_loose, place_name, shown_project, shown_title, worktree_of};
use inser_agents::harness::{HarnessClient, Placement, current_harness_client};
use inser_agents::store::View;
use inser_ui::primitives::{focus_ring, tooltip};

use super::*;

mod overview;

#[cfg(test)]
mod tests;

pub(super) struct Selector {
    pub(super) focus: FocusHandle,
    at: Rc<Cell<Point<Pixels>>>,
    closing: bool,
    overview: Option<overview::Overview>,
    /// La navigation vers un fichier déjà chargé ne redemande pas le diff qu'elle vient de viser.
    pub(super) cached: Option<(String, u64)>,
}

impl Selector {
    pub(super) fn new(cx: &App) -> Self {
        Self { focus: cx.focus_handle().tab_stop(true), at: Rc::default(), closing: false, overview: None, cached: None }
    }
}

#[derive(PartialEq, Eq)]
struct Pane {
    number: usize,
    task: String,
    repo: String,
    diff_repo: Option<String>,
    label: String,
}

impl Pane {
    fn new(store: &AgentsStore, id: &str, number: usize) -> Option<Self> {
        let task = store.tasks.get(id)?;
        // Un moteur en veille (Closed) reste consultable tant que son volet est affiché.
        if task.task_id != id || task.repo.is_empty()
            || !store.session_connected(id) || !store.can_move_session(id)
            || store.is_detached(id) || store.released_copy(id).is_some()
        {
            return None;
        }
        let folder = if is_loose(id, &task.repo) {
            tr("No project", "Sans projet").to_owned()
        } else if store.meta.get(id).and_then(|m| m.placement) == Some(Placement::Worktree) && worktree_of(&task.repo).is_none() {
            format!("{} · {}", place_name(&task.repo), copy_label())
        } else {
            shown_project(&place_name(&task.repo))
        };
        let title = store.short_title_of(id);
        let title = if title == id || title.trim().is_empty() {
            tr("Untitled session", "Session sans titre").to_owned()
        } else {
            shown_title(&title)
        };
        Some(Self {
            number,
            task: id.to_owned(),
            repo: task.repo.clone(),
            diff_repo: store.changes.get(id).and_then(|slot| slot.data()).map(|data| data.repo.clone()),
            label: format!("{number} · {folder} · {title}"),
        })
    }
}

/// Une destination est un volet précis de cette fenêtre, jamais un chemin à ouvrir.
pub(super) struct Choices {
    window: AnyWindowHandle,
    epoch: u64,
    profile: String,
    client: HarnessClient,
    panes: Vec<Pane>,
    active: usize,
    request: Option<u64>,
}

impl Choices {
    fn read(panel: &ContextPanel, window: &Window, cx: &App) -> Option<Self> {
        let store = panel.store.read(cx);
        if panel.owner.is_some() || !store.context_open || store.view != View::Sessions || !store.is_split()
            || !store.connected || store.switching_harness() || AgentsStore::try_global(cx)? != panel.store
        {
            return None;
        }
        let shown = store.shown_panes();
        let active = shown.get(store.active_pane())?;
        if shown.len() < 2 || *active_tab(&panel.tabs.read(cx).tabs(active)) != ReviewTab::Changes {
            return None;
        }
        // Les numéros suivent l'ordre visuel, y compris si un brouillon s'intercale.
        let panes: Vec<_> = store.pane_order().into_iter().enumerate().filter_map(|(at, index)| {
            let id = shown.get(index)?;
            if shown.iter().filter(|other| *other == id).count() != 1 {
                return None;
            }
            Pane::new(store, id, at + 1)
        }).collect();
        if panes.len() < 2 {
            return None;
        }
        Some(Self {
            window: window.window_handle(),
            epoch: store.epoch,
            profile: store.draft_profile(),
            client: current_harness_client(cx)?,
            active: panes.iter().position(|pane| pane.task == *active)?,
            request: store.changes_focus.as_ref().map(|f| f.tick),
            panes,
        })
    }

    fn same(&self, other: &Self) -> bool {
        self.window == other.window && self.epoch == other.epoch && self.profile == other.profile
            && self.client.same(&other.client) && self.active == other.active && self.panes == other.panes && self.request == other.request
    }
}

impl ContextPanel {
    fn select_change_pane(&mut self, choices: &Rc<Choices>, index: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        if !self.menu.as_ref().and_then(|m| m.choices.as_ref()).is_some_and(|open| Rc::ptr_eq(open, choices))
            || !Choices::read(self, window, cx).is_some_and(|now| choices.same(&now))
        {
            return;
        }
        if let Some(index) = index {
            self.change_panes.overview = None;
            if index != choices.active {
                let task = &choices.panes[index].task;
                self.store.update(cx, |store, cx| store.show_changes(task, None, cx));
            }
            window.focus(&self.change_panes.focus, cx);
        } else {
            let overview = overview::Overview::new(choices.clone(), cx);
            window.focus(&overview.focus, cx);
            self.change_panes.overview = Some(overview);
        }
        cx.notify();
    }

    fn open_change_panes(&mut self, choices: Rc<Choices>, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.change_panes.closing) || !Choices::read(self, window, cx).is_some_and(|now| choices.same(&now)) {
            return;
        }
        let all = self.change_panes.overview.is_some();
        let mut items: Vec<_> = choices.panes.iter().enumerate().map(|(index, pane)| {
            let label = tr_format!("Pane {}", "Volet {}", pane.label);
            let this = cx.weak_entity();
            let offered = choices.clone();
            MenuItem::action(label.clone(), move |window, cx| {
                let _ = this.update(cx, |panel, cx| panel.select_change_pane(&offered, Some(index), window, cx));
            }).checked(!all && index == choices.active).title(label)
        }).collect();
        let this = cx.weak_entity();
        let offered = choices.clone();
        items.push(MenuItem::Separator);
        items.push(MenuItem::action(tr("All panes", "Tous les volets"), move |window, cx| {
            let _ = this.update(cx, |panel, cx| panel.select_change_pane(&offered, None, window, cx));
        }).checked(all));
        let initial = if all { items.len() - 1 } else { choices.active };
        window.focus(&self.change_panes.focus, cx);
        let label = tr("Show changes in another pane", "Afficher les changements d’un autre volet");
        let menu = cx.new(|cx| Menu::new(label, items, window, cx).starting_at(Some(initial)));
        let dismiss = cx.subscribe(&menu, |this, menu, _: &DismissEvent, cx| {
            if this.menu.as_ref().is_some_and(|m| m.menu == menu) {
                this.menu = None;
                cx.notify();
            }
        });
        self.menu = Some(TabMenu {
            owner: choices.panes[choices.active].task.clone(),
            at: self.change_panes.at.get(),
            choices: Some(choices),
            menu,
            _dismiss: dismiss,
        });
        cx.notify();
    }

    pub(super) fn change_pane_selector(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let current = Choices::read(self, window, cx);
        if let Some(all) = &self.change_panes.overview
            && current.as_ref().is_none_or(|now| !all.choices.same(now))
        {
            if all.focus.is_focused(window) {
                window.focus(if current.is_some() { &self.change_panes.focus } else { &self.focus }, cx);
            }
            self.change_panes.overview = None;
        }
        if let Some(menu) = &self.menu
            && let Some(open) = &menu.choices
            && current.as_ref().is_none_or(|now| !open.same(now))
        {
            if menu.menu.read(cx).focus_handle(cx).is_focused(window) {
                window.focus(if current.is_some() { &self.change_panes.focus } else { &self.focus }, cx);
            }
            self.menu = None;
        }
        let Some(current) = current else {
            if self.change_panes.focus.is_focused(window) {
                window.focus(&self.focus, cx);
            }
            return None;
        };
        let choices = Rc::new(current);
        let t = *cx.tokens();
        let text = choices.panes[choices.active].label.clone();
        let (label, caption, tip) = if self.change_panes.overview.is_some() {
            (
                tr("Changes in all panes", "Changements de tous les volets").to_owned(),
                tr("All panes", "Tous les volets").to_owned(),
                tr("Choose a pane to review its changes", "Choisir un volet pour examiner ses changements").to_owned(),
            )
        } else {
            (
                tr_format!("Changes in pane {text}", "Changements du volet {text}"),
                tr_format!("Pane {text}", "Volet {text}"),
                tr_format!("Show changes in another pane\n{text}", "Afficher les changements d’un autre volet\n{text}"),
            )
        };
        let open = self.menu.as_ref().is_some_and(|menu| menu.choices.is_some());
        let at = self.change_panes.at.clone();
        let button = Button::new("diff-session")
            .track_focus(&self.change_panes.focus)
            .accessibility_label(label)
            .aria_expanded(open)
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(px(6.0))
            .control(Control::LG, (28.0, 8.0), cx)
            .px(px(8.0))
            .text_role(typography::THREAD_META, cx)
            .text_color(t.fg)
            .bg(t.fills().button)
            .cursor_pointer()
            .hover(move |d| d.bg(t.fills().button_hover))
            .focus_visible(move |d| d.shadow(vec![focus_ring(t.accent)]))
            .when(!open, |d| d.tooltip(move |w, cx| tooltip(tip.clone(), w, cx)))
            .on_click(cx.listener(move |panel, _, window, cx| panel.open_change_panes(choices.clone(), window, cx)))
            .child(Icon::new(Lucide::Folder).with_size(px(14.)).flex_none())
            .child(div().min_w_0().flex_1().truncate().child(caption))
            .child(Icon::new(Lucide::ChevronDown).with_size(px(14.)).flex_none());
        Some(div().relative().flex().flex_none().min_w_0().mx(px(8.)).mt(px(6.))
            .on_mouse_down(MouseButton::Left, cx.listener(move |panel, _, _, _| panel.change_panes.closing = open))
            .child(canvas(move |bounds, _, _| at.set(bounds.bottom_right()), |_, _, _, _| {}).absolute().inset_0())
            .child(button)
            .into_any_element())
    }
}
