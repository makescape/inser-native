//! La fenêtre de l'éditeur : châssis, barre de titre, barre d'activités, panneau latéral, colonne de
//! l'éditeur (éditeur + panneau du bas), barre d'état. Elle suit VS Code (`inser_ui::vscode`). Celle des
//! agents est `agents_window`.

mod activity_bar;
mod bottom;
mod history;
#[cfg(test)]
mod navigation_tests;
mod status_bar;
pub(crate) mod title_bar;

use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    Context, CursorStyle, FocusHandle, Focusable, InteractiveElement, IntoElement, KeyContext, StatefulInteractiveElement,
    MouseButton, MouseMoveEvent, ParentElement, Pixels, Point, Render, Styled,
    Subscription, Window, div, px,
};
use inser_core::i18n::tr;
use inser_ui::actions::*;
use inser_ui::appearance::{Surface, paint_surface};
use inser_ui::metrics::BOTTOM_MIN_H;
use inser_ui::primitives::chassis;
use inser_ui::vscode::{self, GAP};
use inser_ui::workspace::{BottomLayout, ShellLayout, SidebarLayout, WorkspaceEvent, WorkspaceHandle};
use inser_ui::typography::{self, Typography as _};
use inser_ui::TokensExt;

use crate::slots::{BottomView, SidebarView, Slots};
pub use crate::state::Mode;
use crate::state::{self, PanelStep, TerminalStep};
use crate::windows;

/// Poignée tenue : laquelle, et d'où le glisser est parti.
#[derive(Clone, Copy)]
enum Drag {
    Sidebar { origin: Pixels, start: Pixels },
    Bottom { origin: Pixels, start: Pixels },
}

pub struct Shell {
    pub sidebar_open: bool,
    pub sidebar_view: SidebarView,
    pub sidebar_width: Pixels,
    pub bottom_open: bool,
    pub bottom_view: BottomView,
    pub bottom_height: Pixels,
    /// Le panneau du bas occupe toute la colonne de l'éditeur.
    pub bottom_maximized: bool,
    pub settings_open: bool,
    pub(crate) slots: Slots,
    drag: Option<Drag>,
    focus: FocusHandle,
    /// Le panneau latéral et le panneau du bas : savoir si le focus y est.
    sidebar_focus: FocusHandle,
    bottom_focus: FocusHandle,
    /// Le bouton vers Agents.
    switch_focus: FocusHandle,
    editor_history: history::EditorHistory,
    /// Les onglets de vue du panneau du bas (flèches).
    pub(crate) bottom_tabs_focus: FocusHandle,
    title: String,
    /// Pliage animé des deux panneaux (300 ms).
    sidebar_fold: state::Fold,
    bottom_fold: state::Fold,
    _subscriptions: Vec<Subscription>,
}

impl Shell {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let slots = Slots::new(window, cx);
        let workspace = WorkspaceHandle::get(cx);
        let editor = inser_editor::EditorHandle::get(cx);
        let mut subscriptions = vec![
            cx.observe_window_activation(window, |_, window, cx| {
                if window.is_window_active() {
                    windows::front(Mode::Editor, cx);
                }
            }),
            // La page des réglages se ferme d'elle-même (× ou Échap) : le clavier revient à l'éditeur.
            cx.subscribe_in(&slots.settings, window, |this, _, _: &gpui_kit::DismissEvent, window, cx| {
                this.close_settings(window, cx);
            }),
            cx.subscribe_in(&workspace, window, |this, _, event: &WorkspaceEvent, window, cx| match event {
                WorkspaceEvent::LayoutRestored => this.apply_layout(cx),
                // Un fichier ouvert ou un autre onglet actif ferme les réglages.
                WorkspaceEvent::ActiveFileChanged if this.settings_open => this.close_settings(window, cx),
                _ => {}
            }),
            // Titre de la fenêtre et barre d'état suivent le workspace.
            cx.observe_in(&workspace, window, |this, _, window, cx| {
                this.update_title(window, cx);
                cx.notify();
            }),
            // Le fichier actif seul ne distingue ni les groupes, ni le texte de son aperçu.
            cx.observe(&editor, |this, editor, cx| {
                if this.editor_history.observe(&editor.read(cx).g, this.settings_open) {
                    cx.notify();
                }
            }),
            // Toute modification de la disposition est remise au workspace (session).
            cx.observe_self(|this, cx| this.publish_layout(cx)),
            // « Ctrl+K… » dans la barre d'état pendant un accord.
            cx.observe_pending_input(window, |_, _, cx| cx.notify()),
        ];
        // L'onglet « Références » et son titre suivent le LSP.
        if let Some(lsp) = inser_lsp::LspStore::global(cx) {
            subscriptions.push(cx.observe(&lsp, |_, _, cx| cx.notify()));
        }
        subscriptions.push(cx.observe(&slots.terminal, |_, _, cx| cx.notify()));
        // Les racines SSH de l'explorateur disent si leur machine est connectée, sans la suivre.
        subscriptions.push(cx.observe(&inser_remote::RemoteHandle::get(cx), |_, _, cx| cx.notify()));
        // Le thème « Système » suit Windows.
        inser_ui::appearance::follow_window(window, cx);

        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let mut this = Self {
            sidebar_open: true,
            sidebar_view: SidebarView::Files,
            sidebar_width: px(state::SIDEBAR_DEFAULT),
            bottom_open: false,
            bottom_view: BottomView::Terminal,
            bottom_height: px(state::BOTTOM_DEFAULT),
            bottom_maximized: false,
            settings_open: false,
            slots,
            drag: None,
            focus,
            sidebar_focus: cx.focus_handle(),
            bottom_focus: cx.focus_handle(),
            switch_focus: cx.focus_handle().tab_stop(true),
            editor_history: history::EditorHistory::default(),
            bottom_tabs_focus: cx.focus_handle(),
            title: String::new(),
            sidebar_fold: state::Fold::new(true),
            bottom_fold: state::Fold::new(false),
            _subscriptions: subscriptions,
        };
        // Une fenêtre rouverte reprend la disposition de la session, déjà restaurée.
        let layout = &WorkspaceHandle::get(cx).read(cx).layout;
        if layout.sidebar.is_some() || layout.bottom.is_some() {
            this.apply_layout(cx);
        }
        place_traffic_lights(Mode::Editor, window, cx);
        this.update_title(window, cx);
        this
    }

    /// Le clavier va à l'éditeur du groupe actif (à son prochain rendu).
    fn focus_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        window.dispatch_action(Box::new(FocusEditor), cx);
        // Tant que l'éditeur ne traite pas `FocusEditor`, sa demande de focus directe.
        if let Some(store) = inser_editor::EditorHandle::try_get(cx) {
            store.update(cx, |s, cx| s.request_focus(cx));
        }
    }

    // --- Panneau latéral -----------------------------------------------------------------

    /// `showView` : ouvre la vue, et lui donne le focus si `focus`.
    fn show_sidebar(&mut self, view: SidebarView, focus: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.settings_open = false;
        self.sidebar_open = true;
        self.sidebar_view = view;
        if focus {
            self.focus_sidebar_view(view, window, cx);
        }
        cx.notify();
    }

    /// Clic dans la barre d'activités : la vue déjà ouverte replie le panneau.
    fn pick_view(&mut self, view: SidebarView, window: &mut Window, cx: &mut Context<Self>) {
        if self.sidebar_open && self.sidebar_view == view && !self.settings_open {
            self.toggle_sidebar(window, cx);
        } else {
            self.show_sidebar(view, true, window, cx);
        }
    }

    /// La demande de focus du Sidebar : arbre de l'explorateur, champ de recherche,
    /// message de commit.
    fn focus_sidebar_view(&mut self, view: SidebarView, window: &mut Window, cx: &mut Context<Self>) {
        match view {
            SidebarView::Files => {
                let focus = self.slots.explorer.read(cx).focus_handle(cx);
                window.focus(&focus, cx);
            }
            SidebarView::Search => self.slots.search.clone().update(cx, |s, cx| s.focus_input(window, cx)),
            SidebarView::Git => self.slots.git.clone().update(cx, |g, cx| g.focus_message(window, cx)),
            SidebarView::Remote => self.slots.remote.clone().update(cx, |r, cx| r.focus_input(window, cx)),
        }
    }

    fn toggle_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let closing = self.sidebar_open;
        // Le focus ne doit pas rester dans un panneau qui disparaît.
        if closing && self.sidebar_focus.contains_focused(window, cx) {
            self.focus_editor(window, cx);
        }
        self.sidebar_open = !closing;
        cx.notify();
    }

    // --- Panneau du bas ------------------------------------------------------------------

    fn terminal_focused(&self, window: &Window, cx: &gpui_kit::App) -> bool {
        self.slots.terminal.read(cx).active_view().is_some_and(|v| v.read(cx).is_focused(window))
    }

    /// Montre le terminal (en crée un s'il n'y en a pas) et le focalise.
    fn show_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.bottom_open = true;
        self.bottom_view = BottomView::Terminal;
        self.slots.terminal.update(cx, |p, cx| {
            if p.tabs().is_empty() {
                p.create(None, None, window, cx);
            }
            p.focus_active(window, cx);
        });
        cx.notify();
    }

    /// Ouvre le panneau du bas sur une vue, sans lui donner le focus.
    fn show_bottom(&mut self, view: BottomView, cx: &mut Context<Self>) {
        self.bottom_open = true;
        self.bottom_view = view;
        cx.notify();
    }

    /// Masque le panneau ; s'il avait le focus (ou `always`), le clavier revient à l'éditeur.
    fn hide_bottom(&mut self, always: bool, window: &mut Window, cx: &mut Context<Self>) {
        if always || self.bottom_focus.contains_focused(window, cx) {
            self.focus_editor(window, cx);
        }
        self.bottom_open = false;
        self.bottom_maximized = false;
        cx.notify();
    }

    /// Agrandit le panneau à toute la colonne, ou lui rend sa hauteur.
    pub(crate) fn toggle_bottom_maximized(&mut self, cx: &mut Context<Self>) {
        self.bottom_maximized = !self.bottom_maximized;
        cx.notify();
    }

    fn toggle_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let step = state::terminal_step(
            self.bottom_open,
            self.bottom_view == BottomView::Terminal,
            self.terminal_focused(window, cx),
        );
        match step {
            TerminalStep::Show => self.show_terminal(window, cx),
            TerminalStep::Hide => self.hide_bottom(true, window, cx),
            TerminalStep::Focus => self.slots.terminal.update(cx, |p, cx| p.focus_active(window, cx)),
        }
    }

    fn toggle_bottom(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match state::panel_step(self.bottom_open, self.bottom_view == BottomView::Terminal) {
            PanelStep::Hide => self.hide_bottom(false, window, cx),
            PanelStep::ShowTerminal => self.show_terminal(window, cx),
            PanelStep::Open => self.show_bottom(self.bottom_view, cx),
        }
    }

    /// Ctrl+Maj+M : montre les problèmes, ou masque le panneau s'ils sont affichés.
    fn toggle_problems(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.bottom_open && self.bottom_view == BottomView::Problems {
            self.hide_bottom(false, window, cx);
        } else {
            self.show_bottom(BottomView::Problems, cx);
        }
    }

    // --- Réglages ------------------------------------------------------------------------

    /// Ctrl+, : ouvre (sans basculer) la page des réglages.
    fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings_open = true;
        // Filtre, défilement et détection repartent à chaque ouverture ; la page prend le focus.
        self.slots.settings.clone().update(cx, |p, cx| p.opened(window, cx));
        let focus = self.slots.settings.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        cx.notify();
    }

    fn close_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings_open {
            self.settings_open = false;
            self.focus_editor(window, cx);
            cx.notify();
        }
    }

    /// La roue dentée de la barre d'état : ouvre ou ferme.
    pub(crate) fn toggle_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings_open {
            self.close_settings(window, cx);
        } else {
            self.open_settings(window, cx);
        }
    }

    // --- Disposition (session) -----------------------------------------------------------

    fn layout(&self) -> ShellLayout {
        ShellLayout {
            sidebar: Some(SidebarLayout {
                width: f32::from(self.sidebar_width),
                view: self.sidebar_view.key().into(),
                visible: self.sidebar_open,
            }),
            bottom: Some(BottomLayout {
                open: self.bottom_open,
                height: f32::from(self.bottom_height),
                view: self.bottom_view.key().into(),
            }),
        }
    }

    /// Remet la disposition au workspace ; il n'émet `LayoutChanged` que si elle change.
    fn publish_layout(&mut self, cx: &mut Context<Self>) {
        let layout = self.layout();
        let workspace = WorkspaceHandle::get(cx);
        if workspace.read(cx).layout != layout {
            workspace.update(cx, |w, cx| w.set_layout(layout, cx));
        }
    }

    /// La session restaurée apporte sa disposition.
    fn apply_layout(&mut self, cx: &mut Context<Self>) {
        let layout = WorkspaceHandle::get(cx).read(cx).layout.clone();
        if let Some(s) = layout.sidebar {
            self.sidebar_width = px(state::clamp_sidebar(s.width));
            self.sidebar_view = SidebarView::from_key(&s.view).unwrap_or(SidebarView::Files);
            self.sidebar_open = s.visible;
        }
        if let Some(b) = layout.bottom {
            self.bottom_open = b.open;
            if b.height.is_finite() {
                self.bottom_height = px(b.height.max(BOTTOM_MIN_H));
            }
            self.bottom_view = BottomView::from_key(&b.view).unwrap_or(BottomView::Terminal);
        }
        // La disposition restaurée s'affiche telle quelle, sans pliage.
        self.sidebar_fold = state::Fold::new(self.sidebar_open);
        self.bottom_fold = state::Fold::new(self.bottom_open);
        cx.notify();
    }

    fn update_title(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ws = WorkspaceHandle::get(cx).read(cx);
        let title = state::window_title(Mode::Editor, ws.name.as_deref());
        if title != self.title {
            window.set_window_title(&title);
            self.title = title;
        }
    }

    // --- Poignées ------------------------------------------------------------------------

    fn on_drag_move(&mut self, e: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.drag else { return };
        if !e.dragging() {
            self.drag = None;
            cx.notify();
            return;
        }
        match drag {
            Drag::Sidebar { origin, start } => {
                let w = start + (e.position.x - origin);
                self.sidebar_width = px(state::clamp_sidebar(f32::from(w)));
            }
            Drag::Bottom { origin, start } => {
                let max = window.viewport_size().height - px(vscode::TITLE_BAR + vscode::STATUS_BAR + BOTTOM_MIN_H + 2.0 * GAP);
                let h = start - (e.position.y - origin);
                self.bottom_height = h.clamp(px(BOTTOM_MIN_H), max.max(px(BOTTOM_MIN_H)));
            }
        }
        cx.notify();
    }

    /// La carte du panneau latéral, qui prolonge la barre d'activités. Chaque vue porte son titre.
    fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        div()
            .id("sidebar")
            .track_focus(&self.sidebar_focus)
            .size_full()
            .overflow_hidden()
            .bg(cx.tokens().chrome)
            .border_t_1()
            .border_r_1()
            .border_b_1()
            .border_color(cx.workbench().surface_border)
            .rounded_r(px(vscode::RADIUS))
            .child(self.slots.sidebar(self.sidebar_view))
    }

    /// Interstice de 4 px entre deux cartes, qui sert de poignée.
    fn handle(&self, vertical: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let base = div().id(if vertical { "handle-sidebar" } else { "handle-bottom" }).flex_none();
        let base = if vertical { base.w(px(GAP)).h_full().cursor_col_resize() } else { base.h(px(GAP)).w_full().cursor_row_resize() };
        base.child(vscode::sash(vertical, cx)).on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, e: &gpui_kit::MouseDownEvent, _, cx| {
                let Point { x, y } = e.position;
                this.drag = Some(if vertical {
                    Drag::Sidebar { origin: x, start: this.sidebar_width }
                } else {
                    Drag::Bottom { origin: y, start: this.bottom_height }
                });
                cx.notify();
            }),
        )
    }

    /// L'éditeur, ou la page des réglages dans sa carte, et le panneau du bas.
    fn column(&self, low: f32, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let maximized = self.bottom_maximized && self.bottom_open && !self.settings_open;
        let editor = div()
            .relative()
            .flex()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .id("editor-content")
                    .role(gpui_kit::Role::Group)
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .when(self.settings_open, |d| d.invisible().a11y_synthetic_children(|b| b.parent_node().set_hidden()))
                    .child(self.slots.editor.clone()),
            )
            .when(self.settings_open, |d| {
                let page = vscode::card(cx.tokens().panel, cx).size_full().child(self.slots.settings.clone());
                d.child(div().absolute().inset_0().child(page))
            });
        let panel = div().id("bottom-panel").track_focus(&self.bottom_focus).child(bottom::render(self, window, cx));
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(self.slots.connection_banner.clone())
            .map(|d| {
                if maximized {
                    return d.child(panel.flex_1().min_h_0());
                }
                d.child(editor).when(low > 0.0, |d| {
                    d.child(
                        div()
                            .flex()
                            .flex_col()
                            .justify_end()
                            .flex_none()
                            .w_full()
                            .overflow_hidden()
                            .h((self.bottom_height + px(GAP)) * low)
                            .opacity(low)
                            .child(self.handle(false, cx))
                            .child(panel.flex_none().h(self.bottom_height)),
                    )
                })
            })
    }
}

/// Les feux de macOS suivent le milieu de la barre de titre, propre à chaque mode et à Studio.
pub(crate) fn place_traffic_lights(mode: Mode, window: &Window, cx: &gpui_kit::App) {
    // GPUI n'a cette méthode que sous macOS : `cfg!` ne suffirait pas ailleurs.
    #[cfg(target_os = "macos")]
    if !window.is_fullscreen() {
        const LIGHT: f32 = 14.0;
        let center = if mode == Mode::Editor { vscode::TITLE_CENTER } else { inser_agents_shell::bar_center(cx) };
        let y = center - LIGHT / 2.0;
        window.set_traffic_light_position(gpui_kit::point(px(13.0), px(y)));
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (mode, window, cx);
}

impl Focusable for Shell {
    fn focus_handle(&self, _: &gpui_kit::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        paint_surface(Surface::Editor, cx);
        self.editor_history.observe(&inser_editor::EditorHandle::get(cx).read(cx).g, self.settings_open);
        // Pliage (`.fold`) : la largeur ou la hauteur du cadre glisse en 300 ms et le contenu
        // s'estompe ; le contenu garde sa taille finale et se laisse rogner (pas de réagencement).
        let (side, side_running) = self.sidebar_fold.sync(self.sidebar_open);
        let (low, low_running) = self.bottom_fold.sync(self.bottom_open);
        if side_running || low_running {
            window.request_animation_frame();
        }
        let editor_body = div()
            .flex()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .px(px(GAP))
            .id("editor-body")
            .role(gpui_kit::Role::Group)
            .aria_label(tr("Editor", "Éditeur"))
            .child(activity_bar::render(self, side > 0.0, cx))
            .when(side > 0.0, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_none()
                        .h_full()
                        .overflow_hidden()
                        .w(self.sidebar_width * side)
                        .opacity(side)
                        .child(div().flex_none().w(self.sidebar_width).h_full().child(self.sidebar(cx))),
                )
            })
            .map(|d| if self.sidebar_open { d.child(self.handle(true, cx)) } else { d.child(div().flex_none().w(px(GAP))) })
            .child(self.column(low, window, cx));

        // `EditorMode` : les raccourcis `when: editorMode` (keymap.rs) n'existent qu'ici.
        let mut context = KeyContext::default();
        context.add("Shell");
        context.add(crate::keymap::EDITOR_MODE);
        let dragging = match self.drag {
            Some(Drag::Sidebar { .. }) => Some(CursorStyle::ResizeColumn),
            Some(Drag::Bottom { .. }) => Some(CursorStyle::ResizeRow),
            None => None,
        };

        let bar = title_bar::render(self, window, cx);
        let frame = chassis(cx)
            .relative()
            .id("shell")
            .key_context(context)
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            // Les éléments sans rôle propre héritent du corps standard (13/18).
            .text_role(typography::BODY, cx)
            // Une fenêtre pilotée reçoit les clics sans être activée.
            .capture_any_mouse_down(|_, _, cx| windows::front(Mode::Editor, cx))
            // Pendant le glisser d'une poignée, le curseur reste celui de la poignée partout.
            .when_some(dragging, |d, cursor| d.cursor(cursor))
            .on_mouse_move(cx.listener(Self::on_drag_move))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.drag = None;
                    cx.notify();
                }),
            )
            .on_action(cx.listener(|this, _: &ToggleSidebar, window, cx| this.toggle_sidebar(window, cx)))
            .on_action(cx.listener(|this, _: &NavigateBack, window, cx| this.navigate(true, window, cx)))
            .on_action(cx.listener(|this, _: &NavigateForward, window, cx| this.navigate(false, window, cx)))
            .on_action(cx.listener(|this, _: &ToggleBottomPanel, window, cx| this.toggle_bottom(window, cx)))
            .on_action(cx.listener(|this, _: &ToggleTerminal, window, cx| this.toggle_terminal(window, cx)))
            .on_action(cx.listener(|this, _: &ShowExplorer, window, cx| this.show_sidebar(SidebarView::Files, true, window, cx)))
            .on_action(cx.listener(|this, _: &FindInFiles, window, cx| {
                // Le texte sélectionné (sur une ligne) devient la requête.
                let text = WorkspaceHandle::get(cx).read(cx).selection_text.clone().filter(|t| !t.is_empty() && !t.contains('\n'));
                if let Some(text) = text {
                    let model = inser_workbench::search::SearchHandle::get(cx);
                    model.update(cx, |m, cx| m.set_query(text, true, cx));
                }
                this.show_sidebar(SidebarView::Search, true, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ShowSearch, window, cx| this.show_sidebar(SidebarView::Search, true, window, cx)))
            .on_action(cx.listener(|this, _: &ShowGit, window, cx| this.show_sidebar(SidebarView::Git, true, window, cx)))
            .on_action(cx.listener(|this, _: &ShowRemote, window, cx| this.show_sidebar(SidebarView::Remote, true, window, cx)))
            .on_action(cx.listener(|this, _: &ShowTerminal, window, cx| this.show_terminal(window, cx)))
            .on_action(cx.listener(|this, _: &ShowProblems, window, cx| this.toggle_problems(window, cx)))
            .on_action(cx.listener(|this, _: &ShowReferences, _, cx| this.show_bottom(BottomView::References, cx)))
            .on_action(cx.listener(|this, _: &OpenSettings, window, cx| this.open_settings(window, cx)));
        frame
            .child(bar)
            .child(div().flex().flex_1().min_h_0().child(editor_body))
            .child(status_bar::render(self, window, cx))
    }
}
