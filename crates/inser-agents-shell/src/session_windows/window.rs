//! Une fenêtre native légère. Les onglets gardent leur défilement, leur recherche
//! et leurs outils. Le texte du brouillon et le travail en cours restent au store.

use inser_agents_ui::thread::dictation::{self, DictationIndicator};
use inser_ui::control::{Control, ControlStyle as _};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::TitleBar;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AnyWindowHandle, App, AppContext as _, Bounds, Context, DisplayId, Entity, FocusHandle, Focusable,
    InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels, Point, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, TitlebarOptions, Window, WindowBounds, WindowOptions, canvas, div, point, px,
    size,
};
use inser_agents::derive::{display_state, shown_title};
use inser_agents::review::panel::SessionPanel;
use inser_agents::store::{AgentsEvent, AgentsStore, CONTEXT_WIDTH};
use inser_agents::thread::nav::ThreadNav;
use inser_agents_ui::thread::ThreadView;
use inser_agents_ui::widgets::modal_focus;
use inser_agents_ui::widgets::{
    provider_icon::provider_icon,
    resize_handle::{ResizeHandle, Side},
    status::session_status,
    toaster::Toaster,
};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt;
use inser_ui::actions::{CloseTab, NextTab, OpenSettings, PreviousTab, SwitchToAgents};
use inser_ui::metrics::{GAP, TITLE_BAR};
use inser_ui::primitives::{IconButton, Lucide, chassis, focus_ring};
use inser_ui::typography::{self, Typography as _};
use inser_ui::window_chrome;

use super::{drag, move_to_main_window, placement};
use crate::context_panel::{ContextPanel, TabKey, TabShortcut, drop_slot, drop_target, tab_key_action};
use crate::session_panel::{SessionPanelView, layout::Canvas};
use crate::view::{THREAD_MIN, context_width};
use crate::{
    DetachSession, FindInThread, NewContextTab, NextContextTab, NextTurn, PreviousContextTab, PreviousTurn,
    SelectContextTab, ToggleContextPanel,
};

type Opened = (AnyWindowHandle, Entity<SessionWindow>);

pub(super) fn open(task: &str, display_id: Option<DisplayId>, bounds: Bounds<Pixels>, cx: &mut App) -> Option<Opened> {
    let options = WindowOptions {
        display_id,
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(px(500.), px(420.))),
        focus: std::env::var_os("MCP_APP_DESKTOP_BRIDGE_PORT").is_none(),
        show: true,
        titlebar: Some(TitlebarOptions {
            traffic_light_position: Some(point(px(13.), px(13.))),
            ..TitleBar::title_bar_options()
        }),
        ..TitleBar::window_options()
    };
    match gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| SessionWindow::new(task, window, cx))) {
        Ok(pair) => Some(pair),
        Err(error) => {
            eprintln!(
                "{}: {error:#}",
                tr("Could not open the session window", "Impossible d’ouvrir la fenêtre de session")
            );
            None
        }
    }
}

struct Tab {
    task: String,
    title: String,
    focus: FocusHandle,
    thread: Option<Entity<ThreadView>>,
    context: Option<Entity<ContextPanel>>,
    context_open: bool,
    zoomed: bool,
}

impl Tab {
    fn new(task: &str, cx: &mut App) -> Self {
        let title = shown_title(&AgentsStore::global(cx).read(cx).title_of(task));
        Self {
            task: task.to_owned(),
            title,
            focus: cx.focus_handle(),
            thread: None,
            context: None,
            context_open: false,
            zoomed: false,
        }
    }

    fn reveal_thread(&mut self, window: &Window) {
        self.zoomed = false;
        if compact(window) {
            self.context_open = false;
        }
    }

    fn panel(&mut self, window: &mut Window, cx: &mut App) -> Entity<ContextPanel> {
        self.context.get_or_insert_with(|| cx.new(|cx| ContextPanel::for_session(self.task.clone(), window, cx))).clone()
    }
}

pub(super) struct SessionWindow {
    store: Entity<AgentsStore>,
    epoch: u64,
    panel: Entity<SessionPanel>,
    panel_view: Entity<SessionPanelView>,
    tabs: Vec<Tab>,
    active: usize,
    title: String,
    focus: FocusHandle,
    focus_next: bool,
    strip: ScrollHandle,
    strip_end: Rc<Cell<Pixels>>,
    bounds: Rc<RefCell<Vec<Bounds<Pixels>>>>,
    context_width: Option<f32>,
    context_handle: FocusHandle,
    picker: Option<Entity<crate::palette::PaletteDialog>>,
    toaster: Entity<Toaster>,
    dictation: Entity<DictationIndicator>,
}

impl SessionWindow {
    fn new(task: &str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        let panel = SessionPanel::secondary(cx);
        super::observe(cx);
        cx.observe(&panel, |_, _, cx| cx.notify()).detach();
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        let source = inser_agents::harness::source::HarnessSourceModel::global(cx);
        cx.observe(&source, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(&store, window, |this, _, event, window, cx| {
            if let AgentsEvent::DetachedContext { task_id, open } = event
                && let Some(tab) = this.tabs.iter_mut().find(|t| t.task == *task_id)
            {
                tab.context_open = *open;
                if !open {
                    tab.zoomed = false;
                }
                cx.notify();
            } else if let AgentsEvent::RevealEntry { task, .. } = event
                && let Some(tab) = this.tabs.iter_mut().find(|t| t.task == *task)
            {
                tab.reveal_thread(window);
                cx.notify();
            }
        })
        .detach();
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        // Comme dans la fenêtre principale : une surface montrée garde le clavier d'un contrôle disparu.
        cx.on_focus_lost(window, |_, window, cx| {
            modal_focus::recover(window, cx);
        })
        .detach();
        Self {
            epoch: store.read(cx).epoch,
            panel_view: cx.new(|cx| SessionPanelView::for_window(panel.clone(), window, cx)),
            panel,
            store,
            tabs: vec![Tab::new(task, cx)],
            active: 0,
            title: String::new(),
            focus,
            focus_next: true,
            strip: ScrollHandle::new(),
            strip_end: Rc::default(),
            bounds: Rc::default(),
            context_width: None,
            context_handle: cx.focus_handle(),
            picker: None,
            toaster: cx.new(|cx| Toaster::new(window, cx)),
            dictation: cx.new(|_| DictationIndicator::new(false)),
        }
    }

    pub(super) fn active_id(&self) -> &str {
        &self.tabs[self.active].task
    }

    pub(super) fn reveal_decision(&mut self, task: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.select(task, window, cx);
        self.tabs[self.active].reveal_thread(window);
    }

    pub(super) fn find_text(&mut self, passage: Option<&inser_agents::search::Passage>, window: &mut Window, cx: &mut Context<Self>) {
        if passage.is_some() && (self.picker.is_some() || self.panel_view.read(cx).dialog_shown()) {
            return;
        }
        if let Some(tab) = self.tabs.get_mut(self.active) {
            tab.reveal_thread(window);
            let view = tab.thread.get_or_insert_with(|| super::mount_thread(&tab.task, window, cx));
            self.focus_next = false;
            view.update(cx, |t, cx| match passage {
                Some(p) => t.find_passage(p, window, cx),
                None => t.open_find(window, cx),
            });
            cx.notify();
        }
    }

    pub(super) fn ids(&self) -> impl Iterator<Item = &str> {
        self.tabs.iter().map(|tab| tab.task.as_str())
    }

    pub(super) fn slot(&self, at: Point<Pixels>) -> Option<usize> {
        let visible = self.strip.bounds();
        if at.y < px(0.) || at.y >= px(TITLE_BAR) || at.x < visible.left() || at.x >= self.strip_end.get() {
            return None;
        }
        // La partie vide du bandeau permet d'ajouter à la fin, mais jamais
        // après un onglet masqué par le défilement ou sous les commandes.
        let bounds = self.bounds.borrow();
        if at.x >= visible.right() {
            return bounds.last().filter(|b| b.right() <= visible.right() + px(1.)).map(|_| self.tabs.len());
        }
        let mids = bounds.iter().map(|b| f32::from(b.center().x)).collect::<Vec<_>>();
        let index = drop_slot(&mids, at.x.into()).min(self.tabs.len());
        let marker = bounds.get(index).map(|b| b.left()).or_else(|| bounds.last().map(|b| b.right()))?;
        (marker >= visible.left() - px(1.) && marker <= visible.right() + px(1.)).then_some(index)
    }

    pub(super) fn insert(&mut self, task: &str, slot: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        // Sélectionner avant de déplacer les indices, pour connaître le fil que l’on quitte.
        let at = slot.map(|at| at.min(self.tabs.len()));
        if !self.tabs.iter().any(|t| t.task == task) {
            self.tabs.push(Tab::new(task, cx));
        }
        self.select(task, window, cx);
        if let Some(to) = at.and_then(|at| drop_target(self.active, at)) {
            let tab = self.tabs.remove(self.active);
            self.tabs.insert(to, tab);
            self.active = to;
            self.strip.scroll_to_item(to);
        }
    }

    pub(super) fn select(&mut self, task: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.tabs.iter().position(|tab| tab.task == task) else { return };
        let keep_focus = index == self.active && (self.panel_view.read(cx).dialog_shown()
            || window.context_stack().iter().any(|c| c.contains("AgentsMenu")));
        if index != self.active && let Some(thread) = &self.tabs[self.active].thread {
            thread.update(cx, |t, cx| t.dismiss_menu(window, cx));
        }
        self.picker = None;
        self.active = index;
        self.store.update(cx, |s, cx| s.mark_read(task, cx));
        if !keep_focus {
            window.focus(&self.focus, cx);
        }
        self.focus_next = !keep_focus;
        self.strip.scroll_to_item(index);
        cx.notify();
    }

    fn cycle(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.len() < 2 {
            return;
        }
        let next = (self.active as isize + delta).rem_euclid(self.tabs.len() as isize) as usize;
        let task = self.tabs[next].task.clone();
        self.select(&task, window, cx);
    }

    #[cfg(test)]
    pub(super) fn panel_view(&self) -> Entity<SessionPanelView> {
        self.panel_view.clone()
    }

    /// Une croix ne ferme que la vue. L'agent, sa file et le brouillon continuent à exister.
    fn dismiss(&self, task: &str, cx: &mut App) {
        self.store.update(cx, |s, cx| s.forget_detached(task, cx));
    }

    /// Retourne vrai quand la fenêtre, vide, doit disparaître.
    pub(super) fn retain(&mut self, keep: impl Fn(&str, &App) -> bool, cx: &mut Context<Self>) -> bool {
        let previous = self.tabs.get(self.active).map(|t| t.task.clone());
        let count = self.tabs.len();
        self.tabs.retain(|t| keep(&t.task, cx));
        if self.tabs.is_empty() {
            return true;
        }
        if self.tabs.len() != count {
            self.active = self.tabs.iter().position(|t| Some(&t.task) == previous.as_ref()).unwrap_or_else(|| {
                self.focus_next = true;
                self.active.min(self.tabs.len() - 1)
            });
            if self.focus_next {
                self.picker = None;
                let id = self.active_id();
                self.store.update(cx, |s, cx| s.mark_read(id, cx));
            }
            self.strip.scroll_to_item(self.active);
            cx.notify();
        }
        false
    }

    fn context_action(&mut self, key: TabShortcut, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get_mut(self.active) else { return };
        if self.store.read(cx).is_detached(&tab.task)
            && tab.panel(window, cx).update(cx, |panel, cx| panel.shortcut(key, cx))
        {
            tab.context_open = true;
            cx.notify();
        }
    }

    fn toggle_context(&mut self, cx: &mut Context<Self>) {
        if let Some(tab) = self.tabs.get_mut(self.active) {
            tab.context_open = !tab.context_open;
            tab.zoomed = false;
            cx.notify();
        }
    }

    fn toggle_zoom(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get_mut(self.active) else { return };
        if compact(window) {
            // La revue occupe déjà toute la place en largeur réduite.
            tab.context_open = !tab.context_open;
            tab.zoomed = false;
        } else {
            tab.context_open = true;
            tab.zoomed = !tab.zoomed;
        }
        cx.notify();
    }

    /// Le bouton et Ctrl+Maj+B de cette fenêtre : seul le fil visible peut ouvrir sa fiche.
    fn toggle_panel(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(self.active) else { return };
        if !self.store.read(cx).session_connected(&tab.task) || !self.panel.read(cx).measured(&tab.task) {
            return;
        }
        self.focus_next = false;
        self.panel.update(cx, |p, cx| p.toggle_for(&tab.task, cx));
        cx.notify();
    }

    fn jump(&mut self, direction: i8, window: &Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get_mut(self.active) else { return };
        tab.reveal_thread(window);
        ThreadNav::global(cx).update(cx, |n, cx| n.request_jump(&tab.task, direction, cx));
        cx.notify();
    }

    fn title_bar(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let store = self.store.read(cx);
        // Garder de quoi déplacer la fenêtre, même quand les onglets défilent.
        let wide = window.viewport_size().width > px(760.);
        let available = f32::from(window.viewport_size().width)
            - window_chrome::left_padding(window)
            - 168.
            - if wide { 144. } else { 0. }
            - if cfg!(target_os = "macos") { 0. } else { 116. };
        let tab_width = (available / self.tabs.len() as f32 - 3.).clamp(148., 360.);
        let marker = match placement::current(window, cx) {
            Some(placement::Zone::Tab(slot)) => slot,
            _ => None,
        };
        self.bounds.borrow_mut().resize(self.tabs.len(), Bounds::default());
        let tabs = self
            .tabs
            .iter()
            .enumerate()
            .map(|(index, tab)| {
                let bounds = self.bounds.clone();
                let id = &tab.task;
                let active = index == self.active;
                let title = &tab.title;
                let task = store.tasks.get(id);
                let status = task.map(|task| session_status(display_state(task.state, store.waiting(id)), store.logs.get(id), &t));
                let select = id.clone();
                let middle = id.clone();
                let close = id.clone();
                let control = div()
                    .id(SharedString::from(format!("agents-window-tab-{id}")))
                    .role(gpui_kit::Role::Tab)
                    .aria_label(title.clone())
                    .aria_selected(active)
                    .flex()
                    .min_w_0()
                    .flex_auto()
                    .h_full()
                    .items_center()
                    .gap(px(7.))
                    .pl(px(8.))
                    // Le titre tronqué s'arrête à 2 px du bord : l'anneau de focus ne le touche pas.
                    .pr(px(2.))
                    .cursor_pointer()
                    .rounded(px(Control::LG.or((28., 7.), cx).1))
                    .focus_visible(move |s| s.shadow(vec![focus_ring(t.accent)]))
                    .on_key_down(cx.listener(move |this, e: &gpui_kit::KeyDownEvent, w, cx| {
                        if index >= this.tabs.len() {
                            return;
                        }
                        match tab_key_action(&e.keystroke.key, &e.keystroke.modifiers, index, this.tabs.len()) {
                            Some(TabKey::Select(i)) => {
                                let task = this.tabs[i].task.clone();
                                this.select(&task, w, cx);
                                this.focus_next = false;
                                w.focus(&this.tabs[i].focus, cx);
                            }
                            Some(TabKey::Close) => this.dismiss(&this.tabs[index].task, cx),
                            _ => return,
                        }
                        cx.stop_propagation();
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| this.select(&select, window, cx)))
                    .on_mouse_down(MouseButton::Middle, cx.listener(move |this, _, _, cx| this.dismiss(&middle, cx)))
                    .when_some(task, |d, task| {
                        d.child(
                            div()
                                .relative()
                                .flex_none()
                                .size(px(16.))
                                .child(provider_icon(&task.engine, 15., t.fg_soft, cx))
                                .when_some(status, |d, meta| {
                                    d.child(
                                        div()
                                            .absolute()
                                            .bottom_0()
                                            .right_0()
                                            .size(px(7.))
                                            .rounded_full()
                                            .border_1()
                                            .border_color(t.chrome)
                                            .bg(meta.color),
                                    )
                                }),
                        )
                    })
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .child(inser_agents_ui::widgets::overflow_text("label", title.clone())),
                    );
                div()
                    .relative()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(3.))
                    .min_w(px(112.))
                    .max_w(px(tab_width))
                    .control(Control::LG, (28., 7.), cx)
                    .pr(px(3.))
                    .text_color(t.fg_muted)
                    .when(active, |d| d.bg(t.chrome_hover).text_color(t.fg))
                    .when(!active, |d| d.hover(move |s| s.bg(t.chrome_hover).text_color(t.fg)))
                    .child(
                        canvas(
                            move |b, _, _| {
                                // Les coordonnées de chaque onglet incluent le défilement de la bande.
                                if let Some(slot) = bounds.borrow_mut().get_mut(index) {
                                    *slot = b;
                                }
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    )
                    .child(
                        control
                            .when(store.can_move_session(id), |d| drag::source(d, id.clone(), title.clone(), window))
                            .test_support()
                            .track_focus(&tab.focus.clone().tab_stop(active)),
                    )
                    .child(
                        IconButton::new(
                            SharedString::from(format!("agents-window-close-{id}")),
                            Lucide::X,
                            tr_format!("Close tab · {title}", "Fermer l’onglet · {title}"),
                        )
                        .on_chrome()
                        .size(20.)
                        .icon_size(12.)
                        .focusable()
                        .on_click(cx.listener(move |this, _, _, cx| this.dismiss(&close, cx))),
                    )
                    .when(marker == Some(index), |d| d.child(div().absolute().left_0().h_full().w(px(2.)).bg(t.accent)))
                    .when(index + 1 == self.tabs.len() && marker == Some(index + 1), |d| {
                        d.child(div().absolute().right_0().h_full().w(px(2.)).bg(t.accent))
                    })
            })
            .collect::<Vec<_>>();
        let current = &self.tabs[self.active];
        let to_main = current.task.clone();
        let movable = store.can_move_session(&current.task);
        let return_label = if movable {
            tr("Move to main window", "Ramener à la fenêtre principale")
        } else {
            tr("Show main window", "Afficher la fenêtre principale")
        };
        let strip_end = self.strip_end.clone();
        // Mesurée par `body`, rendu juste avant : le bouton suit le fil dans la même image.
        let panel_open = self.panel.read(cx).visible(&current.task);
        let panel_available = store.session_connected(&current.task) && self.panel.read(cx).measured(&current.task);
        let project = store
            .tasks
            .get(&current.task)
            .map(|task| crate::session_panes::pane_place(&current.task, Some(&task.repo)));
        div()
            .flex()
            .flex_none()
            .items_center()
            .h(px(TITLE_BAR))
            .gap(px(4.))
            .pl(px(window_chrome::left_padding(window)))
            .pr(px(GAP))
            .text_role(typography::TAB, cx)
            .child(
                div()
                    .id("agents-window-tabs")
                    .role(gpui_kit::Role::TabList)
                    .aria_label(tr("Sessions", "Sessions"))
                    .flex()
                    .min_w_0()
                    .items_center()
                    .gap(px(3.))
                    .overflow_x_scroll()
                    .track_scroll(&self.strip)
                    .children(tabs),
            )
            .child(
                window_chrome::drag_region("agents-window-move")
                    .relative()
                    .child(canvas(move |b, _, _| strip_end.set(b.right()), |_, _, _, _| {}).absolute().inset_0()),
            )
            .when(wide, |d| {
                d.child(
                    div()
                        .min_w_0()
                        .max_w(px(144.))
                        .truncate()
                        .text_role(typography::META, cx)
                        .text_color(t.fg_muted)
                        .children(project),
                )
            })
            .child(
                IconButton::new("agents-window-return", Lucide::PanelLeftOpen, return_label)
                    .on_chrome()
                    .focusable()
                    .on_click(move |_, w, cx| {
                        if movable {
                            move_to_main_window(&to_main, w, cx);
                        } else {
                            super::main_command(|w, cx| w.dispatch_action(Box::new(SwitchToAgents), cx), cx);
                        }
                    }),
            )
            .when(panel_available, |d| {
                d.child(
                    IconButton::new("agents-window-panel", Lucide::SquareMenu, tr("Session panel", "Panneau de la session"))
                        .on_chrome()
                        .toggled(panel_open)
                        .shortcut(crate::TOGGLE_SESSION_SHORTCUT)
                        // La fiche sait ainsi que son bouton tient le clavier quand il disparaît.
                        .track_focus(self.panel_view.read(cx).trigger())
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_panel(cx))),
                )
            })
            .child(
                IconButton::new(
                    if current.context_open { "agents-window-context-open" } else { "agents-window-context" },
                    Lucide::PanelRight,
                    crate::title_bar::context_toggle_label(current.context_open),
                )
                .on_chrome()
                .disabled(!store.tasks.contains_key(&current.task))
                .toggled(current.context_open)
                .shortcut(inser_agents::palette::TOGGLE_CONTEXT_SHORTCUT)
                .focusable()
                .on_click(cx.listener(|this, _, _, cx| this.toggle_context(cx))),
            )
            .children(window_chrome::controls())
            .into_any_element()
    }

    fn body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let tab = &mut self.tabs[self.active];
        let id = tab.task.clone();
        let outer = div().relative().flex().min_w_0().flex_1().min_h_0().mx(px(2. * GAP)).mb(px(2. * GAP));
        if !self.store.read(cx).tasks.contains_key(&id) {
            self.panel_view.update(cx, |v, cx| v.suspend(cx));
            if self.focus_next || !self.focus.contains_focused(window, cx) {
                self.focus_next = false;
                window.focus(&self.focus, cx);
            }
            return outer
                .id("agents-window-offline")
                .test_support()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .rounded(px(10.))
                .border_1()
                .border_color(t.hairline)
                .bg(t.thread)
                .text_color(t.fg_muted)
                .text_role(typography::META, cx)
                .children(crate::title_bar::TitleTrailing::harness_link(&self.store, cx))
                .child(tr(
                    "This session is unavailable. Your draft is kept.",
                    "Session indisponible. Ton brouillon est conservé.",
                ))
                .into_any_element();
        }
        let thread = tab.thread.get_or_insert_with(|| super::mount_thread(&id, window, cx)).clone();
        let context = tab.context_open.then(|| tab.panel(window, cx));
        let room = f32::from(window.viewport_size().width) - 4. * GAP;
        let widths = context_width(self.context_width, room);
        // Lors d'un basculement compact, le focus de l'ancien panneau ne doit
        // jamais rester dans un arbre qui vient de disparaître.
        let small = compact(window);
        let full = context.is_some() && (small || tab.zoomed);
        if let Some(context) = &context {
            context.update(cx, |p, cx| p.set_zoom((!small).then_some(tab.zoomed), window, cx));
        }
        let connected = self.store.read(cx).session_connected(&id);
        let available = !full && connected;
        let inset = if available {
            let width = room - 2. - if context.is_some() { widths.width + GAP } else { 0. };
            let height = f32::from(window.viewport_size().height) - TITLE_BAR - 2. * GAP - 2.;
            let canvas = Canvas { width, height, narrowest: width };
            self.panel_view.update(cx, |v, cx| v.place(&id, canvas, &thread, cx))
        } else if connected {
            // SP-A02 : la revue masque le fil et la fiche. Comme sans colonne, la carte reste ;
            // ses dialogues restent montrés et ses envois arrivent. SP-A03 : le clavier qu'ils
            // rendent va aux onglets de la revue, seule cible visible.
            self.panel_view.update(cx, |v, cx| v.vacate(Some(&id), context.as_ref(), cx));
            0.
        } else {
            self.panel_view.update(cx, |v, cx| v.suspend(cx));
            0.
        };
        thread.update(cx, |t, cx| t.set_lane_inset(inset, cx));
        let handle = self.context_handle.is_focused(window);
        if let Some(panel) = context.as_ref().filter(|_| full)
            && (self.focus_next
                || handle
                || thread.focus_handle(cx).contains_focused(window, cx)
                || self.panel_view.read(cx).card_holds_focus(window, cx))
        {
            self.focus_next = false;
            panel.update(cx, |p, cx| p.focus_tabs(window, cx));
        } else if !full
            && (self.focus_next
                || (context.is_none()
                    && (handle || tab.context.as_ref().is_some_and(|p| p.read(cx).contains_focus(window, cx)))))
        {
            if !self.focus_next && let Some(target) = self.panel_view.read(cx).overlay_after_review(window, cx) {
                window.focus(&target, cx);
            } else {
                thread.update(cx, |t, cx| t.resume_input(window, cx));
            }
            self.focus_next = false;
        }
        let resize = cx.weak_entity();
        let reset = resize.clone();
        let collapse = resize.clone();
        outer
            .when(!full, |d| {
                d.child(
                    div()
                        .relative()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .overflow_hidden()
                        .rounded(px(10.))
                        .border_1()
                        .border_color(t.hairline)
                        .bg(t.thread)
                        .when_some(crate::title_bar::TitleTrailing::harness_link(&self.store, cx), |d, link| {
                            d.child(div().flex().flex_none().items_center().justify_center().py(px(6.)).child(link))
                        })
                        .child(div().flex().flex_1().min_h_0().min_w_0().child(thread))
                        .when(available, |d| d.child(self.panel_view.clone())),
                )
            })
            .when_some(context, |d, context| {
                d.when(!full, |d| {
                    d.child(
                        ResizeHandle::new(
                            "agents-window-context-handle",
                            tr("Resize context panel", "Redimensionner le panneau de contexte"),
                            Side::Right,
                            widths.width,
                            CONTEXT_WIDTH.min as f32,
                            widths.widest,
                            widths.default,
                            move |width, _, cx| {
                                let _ = resize.update(cx, |this, cx| {
                                    this.context_width = Some(width);
                                    cx.notify();
                                });
                            },
                        )
                        .track_focus(&self.context_handle)
                        .on_reset(move |_, cx| {
                            let _ = reset.update(cx, |this, cx| {
                                this.context_width = None;
                                cx.notify();
                            });
                        })
                        .collapsible(move |_, cx| {
                            let _ = collapse.update(cx, |this, cx| this.toggle_context(cx));
                        }),
                    )
                })
                .child(div().id("agents-context").test_support().flex().h_full().w(px(if full { room } else { widths.width })).child(context))
            })
            // SP-A02 : revue plein cadre, la fiche n'a pas de place mais reste montée ; elle ne
            // rend que ses surfaces ouvertes, posées sur la fenêtre.
            .when(full && connected, |d| d.child(self.panel_view.clone()))
            .child(super::drop_surface(window, cx))
            .into_any_element()
    }
}

impl Render for SessionWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        inser_ui::appearance::paint_surface(inser_ui::appearance::Surface::Agents, cx);
        dictation::begin_image(window, cx);
        if self.tabs.is_empty() {
            return gpui_kit::Empty.into_any_element();
        }
        let epoch = self.store.read(cx).epoch;
        if epoch != self.epoch {
            self.picker = None;
            self.epoch = epoch;
            for tab in &mut self.tabs {
                tab.thread = None;
                tab.context = None;
                tab.zoomed = false;
            }
            self.panel_view.update(cx, |v, cx| v.suspend(cx));
            self.focus_next = true;
        }
        let store = self.store.read(cx);
        for tab in &mut self.tabs {
            if store.tasks.contains_key(&tab.task) {
                tab.title = shown_title(&store.title_of(&tab.task));
            }
        }
        let name = &self.tabs[self.active].title;
        if self.title != *name {
            window.set_window_title(&format!("{name} — Inser"));
            self.title.clone_from(name);
        }
        let body = self.body(window, cx);
        let title = self.title_bar(window, cx);
        // La palette et le raccourci suivent le fil mesuré par `body` dans cette fenêtre.
        let panel_available = self.tabs.get(self.active).is_some_and(|tab| self.panel.read(cx).measured(&tab.task));
        chassis(cx)
            .id("agents-session-window")
            .key_context(crate::KEY_CONTEXT)
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .text_role(typography::BODY, cx)
            .on_action(cx.listener(|this, _: &CloseTab, _, cx| {
                if let Some(tab) = this.tabs.get(this.active) {
                    this.dismiss(&tab.task, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &NextTab, w, cx| this.cycle(1, w, cx)))
            .on_action(cx.listener(|this, _: &PreviousTab, w, cx| this.cycle(-1, w, cx)))
            .on_action(|_: &OpenSettings, _, cx| {
                super::main_command(
                    |w, cx| {
                        w.dispatch_action(Box::new(SwitchToAgents), cx);
                        AgentsStore::global(cx).update(cx, |s, cx| s.open_settings(None, cx));
                    },
                    cx,
                );
            })
            .on_action(cx.listener(|this, _: &inser_ui::actions::QuickOpen, w, cx| {
                if w.context_stack().iter().any(|c| c.contains("AgentsOverlay")) || this.picker.is_some() {
                    return;
                }
                let task = this.active_id().to_owned();
                if !crate::palette::can_search(this.store.read(cx), &task) {
                    super::main_command(|w, cx| inser_workbench::palette::open("", w, cx), cx);
                    return;
                }
                let picker = cx.new(|cx| crate::palette::PaletteDialog::detached_files(task, this.focus.clone(), w, cx));
                cx.subscribe(&picker, |this, picker, _: &gpui_kit::DismissEvent, cx| {
                    if this.picker.as_ref() == Some(&picker) {
                        this.picker = None;
                        cx.notify();
                    }
                }).detach();
                this.picker = Some(picker);
                cx.notify();
            }))
            .on_action(|_: &crate::OpenAgentsPalette, _, cx| {
                super::main_command(
                    |w, cx| {
                        w.dispatch_action(Box::new(SwitchToAgents), cx);
                        AgentsStore::global(cx).update(cx, |s, cx| s.set_palette_open(true, cx));
                    },
                    cx,
                );
            })
            .on_action(|_: &crate::SwitchSession, _, cx| {
                super::main_command(
                    |w, cx| {
                        w.dispatch_action(Box::new(SwitchToAgents), cx);
                        AgentsStore::global(cx).update(cx, |s, cx| s.open_palette(inser_agents::palette::PalettePage::Sessions, cx));
                    },
                    cx,
                );
            })
            .on_action(cx.listener(|this, _: &crate::NewSessionHere, _, cx| {
                let Some(tab) = this.tabs.get(this.active) else { return };
                let id = tab.task.clone();
                super::main_command(
                    move |w, cx| {
                        w.dispatch_action(Box::new(SwitchToAgents), cx);
                        AgentsStore::global(cx).update(cx, |s, cx| s.new_session_for_task(&id, cx));
                    },
                    cx,
                );
            }))
            .on_action(cx.listener(|this, _: &crate::OpenNextDecision, _, cx| {
                if let Some(tab) = this.tabs.get(this.active) {
                    crate::sidebar::open_next_decision_from(&this.store, &tab.task, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &DetachSession, w, cx| {
                if this.tabs.len() > 1 {
                    super::move_to_new_window(&this.tabs[this.active].task, w, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &FindInThread, w, cx| this.find_text(None, w, cx)))
            .on_action(cx.listener(|this, _: &PreviousTurn, w, cx| this.jump(-1, w, cx)))
            .on_action(cx.listener(|this, _: &NextTurn, w, cx| this.jump(1, w, cx)))
            .when(self.picker.is_none() && !self.panel_view.read(cx).dialog_shown()
                && self.store.read(cx).is_detached(self.active_id()), |d| d
                .on_action(cx.listener(|this, _: &crate::ToggleChanges, _, cx| {
                    let Some(tab) = this.tabs.get(this.active) else { return };
                    crate::context_panel::toggle_changes(&this.store, &tab.task, tab.context_open, cx);
                }))
                .on_action(cx.listener(|this, _: &crate::ToggleContextZoom, w, cx| this.toggle_zoom(w, cx)))
            )
            .on_action(cx.listener(|this, _: &ToggleContextPanel, _, cx| this.toggle_context(cx)))
            .when(panel_available, |d| d.on_action(cx.listener(|this, _: &crate::ToggleSessionPanel, _, cx| this.toggle_panel(cx))))
            .on_action(cx.listener(|this, a: &SelectContextTab, w, cx| {
                this.context_action(TabShortcut::Select(a.n), w, cx);
            }))
            .on_action(cx.listener(|this, _: &NewContextTab, w, cx| {
                this.context_action(TabShortcut::New, w, cx);
            }))
            .on_action(cx.listener(|this, _: &NextContextTab, w, cx| {
                this.context_action(TabShortcut::Cycle(1), w, cx);
            }))
            .on_action(cx.listener(|this, _: &PreviousContextTab, w, cx| {
                this.context_action(TabShortcut::Cycle(-1), w, cx);
            }))
            .child(title)
            .child(body)
            .child(drag::capture())
            .child(self.dictation.clone())
            .child(self.toaster.clone())
            .children(self.picker.clone())
            .into_any_element()
    }
}

fn compact(window: &Window) -> bool {
    window.viewport_size().width < px(4. * GAP + THREAD_MIN + GAP + CONTEXT_WIDTH.min as f32)
}
