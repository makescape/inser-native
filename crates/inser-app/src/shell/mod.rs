//! La coquille (App.tsx) : châssis, barre de titre, panneau latéral, colonne de l'éditeur
//! (éditeur + panneau du bas), barre d'état. Le mode Agents recouvre le corps ; le corps
//! de l'éditeur reste monté (ses vues gardent leur état).

mod bottom;
mod history;
#[cfg(test)]
mod navigation_tests;
mod status_bar;
mod title_bar;

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    Context, CursorStyle, FocusHandle, Focusable, InteractiveElement, IntoElement, KeyContext, StatefulInteractiveElement,
    MouseButton, MouseMoveEvent, ParentElement, Pixels, Point, PromptButton, PromptLevel, Render, Styled,
    Subscription, Window, div, px,
};
use inser_core::i18n::tr;
use inser_ui::actions::*;
use inser_ui::metrics::{BOTTOM_MIN_H, GAP};
use inser_ui::primitives::{IconButton, Lucide, chassis, panel, panel_header};
use inser_ui::workspace::{BottomLayout, ShellLayout, SidebarLayout, WorkspaceEvent, WorkspaceHandle};
use inser_ui::typography::{self, Typography as _};
use inser_ui::TokensExt;

use crate::slots::{BottomView, SidebarView, Slots};
pub use crate::state::Mode;
use crate::state::{self, PanelStep, TerminalStep};

/// La garde de fermeture : vrai quand la fenêtre peut se fermer.
pub(crate) type CloseGuard = Rc<dyn Fn(&mut Window, &mut gpui_kit::App) -> bool>;

/// Poignée tenue : laquelle, et d'où le glisser est parti.
#[derive(Clone, Copy)]
enum Drag {
    Sidebar { origin: Pixels, start: Pixels },
    Bottom { origin: Pixels, start: Pixels },
}

pub struct Shell {
    pub mode: Mode,
    pub sidebar_open: bool,
    pub sidebar_view: SidebarView,
    pub sidebar_width: Pixels,
    pub bottom_open: bool,
    pub bottom_view: BottomView,
    pub bottom_height: Pixels,
    pub settings_open: bool,
    pub(crate) slots: Slots,
    drag: Option<Drag>,
    focus: FocusHandle,
    /// Le panneau latéral et le panneau du bas : savoir si le focus y est.
    sidebar_focus: FocusHandle,
    bottom_focus: FocusHandle,
    /// Un seul arrêt de Tab commun aux deux modes, même barre latérale repliée.
    mode_focus: FocusHandle,
    /// Le champ quitté dans l'autre mode, sans garder en vie un panneau fermé entre-temps.
    other_focus: Option<gpui_kit::WeakFocusHandle>,
    editor_history: history::EditorHistory,
    /// Les onglets de vue du panneau du bas (flèches).
    pub(crate) bottom_tabs_focus: FocusHandle,
    /// `ui.json` : le mode gardé.
    ui_path: Option<PathBuf>,
    title: String,
    /// Pliage animé des deux panneaux (300 ms), et l'avancement du latéral pour l'icône.
    sidebar_fold: state::Fold,
    bottom_fold: state::Fold,
    pub(crate) sidebar_progress: f32,
    _subscriptions: Vec<Subscription>,
}

impl Shell {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let slots = Slots::new(window, cx);
        let workspace = WorkspaceHandle::get(cx);
        let editor = inser_editor::EditorHandle::get(cx);
        let mut subscriptions = vec![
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
        // Le thème « Système » suit Windows.
        inser_ui::appearance::follow_window(window, cx);

        // Fermeture : confirmation s'il reste des modifications non enregistrées (App.tsx).
        // La session est enregistrée ensuite par l'éditeur (`on_app_quit`), avant l'arrêt
        // du backend (`CoreHandle`, dont la tâche de fermeture passe après).
        let confirmed = Rc::new(Cell::new(false));
        let asking = Rc::new(Cell::new(false));
        // La même garde sert au bouton Fermer de la fenêtre et à Quitter (menu, Cmd+Q).
        let may_close: CloseGuard = Rc::new(move |window, cx| {
            if confirmed.get() {
                return true;
            }
            let dirty = !WorkspaceHandle::get(cx).read(cx).dirty.is_empty();
            let turns = inser_agents::store::AgentsStore::global(cx).read(cx).running_turns();
            let attached = inser_ui::core::CoreHandle::get(cx).harness.service_connection().is_some();
            let Some(detail) = close_detail(dirty, turns, attached) else { return true };
            if !asking.replace(true) {
                let answer = window.prompt(
                    PromptLevel::Warning,
                    tr("Quit Inser", "Quitter Inser"),
                    Some(&detail),
                    &[PromptButton::ok(tr("Quit", "Quitter")), PromptButton::cancel(tr("Cancel", "Annuler"))],
                    cx,
                );
                let (confirmed, asking) = (confirmed.clone(), asking.clone());
                window
                    .spawn(cx, async move |cx| {
                        let ok = answer.await.is_ok_and(|i| i == 0);
                        asking.set(false);
                        if ok {
                            confirmed.set(true);
                            let _ = cx.update(|_, cx| cx.quit());
                        }
                    })
                    .detach();
            }
            false
        });
        window.on_window_should_close(cx, {
            let may_close = may_close.clone();
            move |window, cx| may_close(window, cx)
        });
        // Quitter (menu de macOS, Cmd+Q) la consulte aussi, où que soit le focus.
        cx.set_global(crate::menus::QuitGuard(may_close));

        let ui_path = inser_ui::core::paths().data_dir.map(|d| d.join("ui.json"));
        // `inser --agents` démarre en mode Agents ; sinon le mode gardé.
        let mode = if std::env::args().any(|a| a == "--agents") {
            Mode::Agents
        } else {
            state::load_mode(ui_path.as_deref())
        };
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let mut this = Self {
            mode: Mode::Editor,
            sidebar_open: true,
            sidebar_view: SidebarView::Files,
            sidebar_width: px(state::SIDEBAR_DEFAULT),
            bottom_open: false,
            bottom_view: BottomView::Terminal,
            bottom_height: px(state::BOTTOM_DEFAULT),
            settings_open: false,
            slots,
            drag: None,
            focus,
            sidebar_focus: cx.focus_handle(),
            bottom_focus: cx.focus_handle(),
            mode_focus: cx.focus_handle().tab_stop(true),
            other_focus: None,
            editor_history: history::EditorHistory::default(),
            bottom_tabs_focus: cx.focus_handle(),
            ui_path,
            title: String::new(),
            sidebar_fold: state::Fold::new(true),
            bottom_fold: state::Fold::new(false),
            sidebar_progress: 1.0,
            _subscriptions: subscriptions,
        };
        inser_ui::mode::AppMode::set_agents(cx, false);
        if mode == Mode::Agents {
            this.set_mode(Mode::Agents, window, cx);
        }
        this.update_title(window, cx);
        this
    }

    // --- Mode ----------------------------------------------------------------------------

    /// Change de mode et le garde. En mode Agents, sa vue est créée au besoin et prend le
    /// focus (Ctrl+K, Ctrl+F, Ctrl+1…9) ; en mode Editor, le clavier revient à l'éditeur.
    fn set_mode(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        let returning = self.other_focus.as_ref().filter(|_| self.mode != mode).and_then(|f| f.upgrade());
        self.switch_mode(mode, window, cx);
        if let Some(target) = returning {
            window.focus(&target, cx);
            // Une reconnexion ou une session déplacée peut avoir fait disparaître le champ.
            let fallback = match mode {
                Mode::Agents => self.slots.ensure_agents(&self.mode_focus, window, cx).view.read(cx).focus_handle(cx),
                Mode::Editor => self.focus.clone(),
            };
            window.on_next_frame(move |w, _| {
                w.on_next_frame(move |w, cx| {
                    if target.is_focused(w) && !target.is_rendered(w) && fallback.is_rendered(w) {
                        w.focus(&fallback, cx);
                    }
                });
            });
            return;
        }
        match mode {
            Mode::Agents => {
                let agents = self.slots.ensure_agents(&self.mode_focus, window, cx);
                let focus = agents.view.read(cx).focus_handle(cx);
                window.focus(&focus, cx);
            }
            Mode::Editor if self.settings_open => window.focus(&self.slots.settings.read(cx).focus_handle(cx), cx),
            Mode::Editor => self.focus_editor(window, cx),
        }
    }

    fn select_mode(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode_focus.is_focused(window) {
            self.switch_mode(mode, window, cx);
        } else {
            self.set_mode(mode, window, cx);
        }
    }

    /// Change de mode sans toucher au focus.
    fn switch_mode(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode != mode {
            self.other_focus = window.focused(cx)
                .filter(|f| *f != self.mode_focus && *f != self.focus && f.is_rendered(window))
                .map(|f| f.downgrade());
        }
        if mode == Mode::Agents && self.slots.agents.is_none() {
            let agents = self.slots.ensure_agents(&self.mode_focus, window, cx);
            let drafts = inser_agents::compose::drafts::DraftsStore::global(cx);
            let update = inser_agents::app_update::AppUpdateModel::global(cx);
            // La barre dépend de la place réelle de la navigation et des cibles encore valides.
            self._subscriptions.push(cx.observe(&agents.view, |_, _, cx| cx.notify()));
            self._subscriptions.push(cx.observe(&drafts, |_, _, cx| cx.notify()));
            self._subscriptions.push(cx.observe(&update, |_, _, cx| cx.notify()));
        }
        if self.mode != mode {
            self.mode = mode;
            self.update_title(window, cx);
            state::save_mode(self.ui_path.as_deref(), mode);
        }
        inser_ui::mode::AppMode::set_agents(cx, mode == Mode::Agents);
        cx.notify();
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
        self.switch_mode(Mode::Editor, window, cx);
        self.settings_open = false;
        self.sidebar_open = true;
        self.sidebar_view = view;
        if focus {
            self.focus_sidebar_view(view, window, cx);
        }
        cx.notify();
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
        // Les onglets compacts et les chevrons sont hors de l'arbre de la vue Agents.
        if let Some(agents) = self.slots.agents.as_ref().filter(|_| self.mode == Mode::Agents) {
            agents.view.read(cx).focus_handle(cx).dispatch_action(&ToggleSidebar, window, cx);
            return;
        }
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
        self.switch_mode(Mode::Editor, window, cx);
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
    fn show_bottom(&mut self, view: BottomView, window: &mut Window, cx: &mut Context<Self>) {
        self.switch_mode(Mode::Editor, window, cx);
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
        cx.notify();
    }

    fn toggle_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let step = state::terminal_step(
            self.bottom_open && self.mode == Mode::Editor,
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
            PanelStep::Open => self.show_bottom(self.bottom_view, window, cx),
        }
    }

    /// Ctrl+Maj+M : montre les problèmes, ou masque le panneau s'ils sont affichés.
    fn toggle_problems(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.bottom_open && self.bottom_view == BottomView::Problems && self.mode == Mode::Editor {
            self.hide_bottom(false, window, cx);
        } else {
            self.show_bottom(BottomView::Problems, window, cx);
        }
    }

    // --- Réglages ------------------------------------------------------------------------

    /// Ctrl+, : ouvre (sans basculer) la page des réglages ; en mode Agents, celle des agents.
    fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode == Mode::Agents {
            let agents = self.slots.ensure_agents(&self.mode_focus, window, cx);
            let focus = agents.view.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
            let store = inser_agents::store::AgentsStore::global(cx);
            store.update(cx, |s, cx| s.open_settings(None, cx));
            return;
        }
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
        let title = state::window_title(self.mode, ws.name.as_deref());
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
                let max = window.viewport_size().height - px(40.0 + 26.0 + BOTTOM_MIN_H + 3.0 * GAP);
                let h = start - (e.position.y - origin);
                self.bottom_height = h.clamp(px(BOTTOM_MIN_H), max.max(px(BOTTOM_MIN_H)));
            }
        }
        cx.notify();
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let view = self.sidebar_view;
        let tab = |id: &'static str, icon: Lucide, label: &'static str, key: &'static str, v: SidebarView| {
            IconButton::new(id, icon, label)
                .shortcut(key)
                .icon_size(15.0)
                .pressed(view == v)
                .focusable()
                .on_click(cx.listener(move |this, _, window, cx| this.show_sidebar(v, true, window, cx)))
        };
        panel(cx)
            .id("sidebar")
            .track_focus(&self.sidebar_focus)
            .size_full()
            // Garder la hauteur du contenu, même derrière Agents ou pendant le repli. Studio a ses
            // onglets dans la barre de titre.
            .when(!inser_ui::appearance::studio(cx), |d| d.child(
                div().flex_none().px(px(6.)).pt(px(6.)).h(px(inser_ui::control::Control::XL.size + 6.))
                    .when(self.mode == Mode::Editor && self.sidebar_open, |d| {
                        let width = f32::from(self.sidebar_width) - 14.;
                        d.child(inser_ui::mode::tabs(&self.mode_focus, Some(width), cx))
                    }),
            ))
            .child(
                panel_header(cx)
                    .px(px(4.0))
                    .gap(px(2.0))
                    .child(tab("sb-files", Lucide::Files, tr("Files", "Fichiers"), "Ctrl+Maj+E", SidebarView::Files))
                    .child(tab("sb-search", Lucide::Search, tr("Search", "Recherche"), "Ctrl+Maj+F", SidebarView::Search))
                    .child(tab("sb-git", Lucide::GitBranch, "Git", "Ctrl+Maj+G", SidebarView::Git))
                    .child(tab("sb-remote", Lucide::Server, "Remote SSH", "", SidebarView::Remote)),
            )
            .child(div().flex_1().min_h_0().child(self.slots.sidebar(view)))
    }

    /// Interstice de 6 px servant de poignée : filet `hairline` de 2 px au survol et pendant le glisser.
    fn handle(&self, vertical: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let active = matches!(
            (self.drag, vertical),
            (Some(Drag::Sidebar { .. }), true) | (Some(Drag::Bottom { .. }), false)
        );
        let line = div().rounded_full().when(active, |d| d.bg(t.hairline));
        let line = if vertical { line.w(px(2.0)).my(px(12.0)) } else { line.h(px(2.0)).mx(px(12.0)) };
        let base = div()
            .id(if vertical { "handle-sidebar" } else { "handle-bottom" })
            .flex()
            .flex_none()
            .group("handle")
            .justify_center()
            .items_center();
        let base = if vertical { base.w(px(GAP)).h_full().cursor_col_resize() } else { base.h(px(GAP)).w_full().cursor_row_resize() };
        base.child(line.group_hover("handle", move |s| s.bg(t.hairline))).on_mouse_down(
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
}

impl Focusable for Shell {
    fn focus_handle(&self, _: &gpui_kit::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let agents = self.mode == Mode::Agents;
        self.editor_history.observe(&inser_editor::EditorHandle::get(cx).read(cx).g, self.settings_open);
        // Pliage (`.fold`) : la largeur ou la hauteur du cadre glisse en 300 ms et le contenu
        // s'estompe ; le contenu garde sa taille finale et se laisse rogner (pas de réagencement).
        let (side, side_running) = self.sidebar_fold.sync(self.sidebar_open);
        let (low, low_running) = self.bottom_fold.sync(self.bottom_open);
        self.sidebar_progress = side;
        if side_running || low_running {
            window.request_animation_frame();
        }
        let editor_body = div()
            .flex()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .px(px(GAP))
            // Masqué en mode Agents (gardé monté) : hors de l'arbre d'accessibilité aussi, sinon
            // ses boutons (« Ouvrir un dossier », « Réglages »…) doublent ceux du mode Agents.
            .id("editor-body")
            .role(gpui_kit::Role::Group)
            .aria_label(tr("Editor", "Éditeur"))
            .when(agents, |d| d.invisible().a11y_synthetic_children(|b| b.parent_node().set_hidden()))
            .when(side > 0.0, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_none()
                        .h_full()
                        .overflow_hidden()
                        .w((self.sidebar_width + px(GAP)) * side)
                        .opacity(side)
                        .child(div().flex_none().w(self.sidebar_width).h_full().child(self.sidebar(cx)))
                        .child(self.handle(true, cx)),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(self.slots.connection_banner.clone())
                    // Chaque groupe d'éditeurs est son propre panneau : pas de cadre autour.
                    // Les réglages couvrent tout le corps, par-dessus les groupes.
                    .child(
                        div()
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
                                d.child(div().absolute().inset_0().child(panel(cx).size_full().child(self.slots.settings.clone())))
                            }),
                    )
                    .when(low > 0.0, |d| {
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
                                .child(
                                    div()
                                        .id("bottom-panel")
                                        .track_focus(&self.bottom_focus)
                                        .flex_none()
                                        .h(self.bottom_height)
                                        .child(bottom::render(self, window, cx)),
                                ),
                        )
                    }),
            );

        // `EditorMode` : les raccourcis `when: editorMode` (keymap.rs) n'existent qu'ici.
        let mut context = KeyContext::default();
        context.add("Shell");
        if !agents {
            context.add(crate::keymap::EDITOR_MODE);
        }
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
            .on_action(cx.listener(|this, _: &ShowReferences, window, cx| this.show_bottom(BottomView::References, window, cx)))
            .on_action(cx.listener(|this, _: &OpenSettings, window, cx| this.open_settings(window, cx)))
            .on_action(cx.listener(|this, _: &crate::menus::ReviewUpdates, window, cx| {
                use inser_agents::settings::pages::{NamedPage, SettingsPage};
                this.set_mode(Mode::Agents, window, cx);
                let store = inser_agents::store::AgentsStore::global(cx);
                store.update(cx, |s, cx| s.open_settings(Some(SettingsPage::Named(NamedPage::Harness)), cx));
            }))
            .on_action(cx.listener(|this, _: &ToggleMode, window, cx| {
                let next = if this.mode == Mode::Agents { Mode::Editor } else { Mode::Agents };
                this.set_mode(next, window, cx);
            }))
            .on_action(cx.listener(|this, action: &AddSelectionToMessage, window, cx| {
                use inser_agents_ui::thread::excerpt_inbox::{active_task, receive_selection};
                this.set_mode(Mode::Agents, window, cx);
                if active_task(cx).is_some() {
                    receive_selection(action, cx);
                } else {
                    inser_agents::toasts::toast(cx,
                        tr("Open a thread, then add your selection again.", "Ouvre un fil, puis ajoute à nouveau la sélection."),
                        inser_agents::toasts::Tone::Error, Default::default());
                }
            }))
            .on_action(cx.listener(|this, _: &SwitchToAgents, window, cx| this.select_mode(Mode::Agents, window, cx)))
            .on_action(cx.listener(|this, a: &OpenFolderAlone, window, cx| {
                this.set_mode(Mode::Editor, window, cx);
                if let Some(store) = inser_editor::EditorHandle::try_get(cx) {
                    let spec = inser_editor::model::FolderSpec::Local { path: a.path.clone() };
                    store.update(cx, |s, cx| s.open_folder_alone(spec, cx)).detach();
                }
            }))
            .on_action(cx.listener(|this, _: &SwitchToEditor, window, cx| this.select_mode(Mode::Editor, window, cx)));
        // Le mode Agents recouvre aussi la barre d'état : masquée mais gardée en place (le corps
        // de l'éditeur ne change pas de taille au changement de mode), elle laisserait sinon sa
        // hauteur vide sous les panneaux. AgentsView pose déjà les marges latérales et basse.
        let body = div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(div().flex().flex_1().min_h_0().child(editor_body))
            .child(status_bar::render(self, window, cx))
            .when_some(self.slots.agents.as_ref().filter(|_| agents), |d, a| {
                d.child(div().absolute().inset_0().child(a.view.clone()))
            });
        if agents {
            // SP-A02 : le corps est rendu avant la barre (qui garde sa place et sa position, peinte
            // par-dessus) : le bouton de la fiche suit la colonne mesurée dans la même image.
            // Studio, boutons de fenêtre à gauche : la barre flotte sur le corps, qui monte en haut.
            inser_agents_shell::bar_over_body(frame, bar, body, cx)
        } else {
            frame.child(bar).child(body)
        }
    }
}

fn close_detail(dirty: bool, turns: usize, attached: bool) -> Option<String> {
    let mut effects = Vec::new();
    if dirty {
        effects.push(tr("Some files have unsaved changes.", "Des fichiers ont des modifications non enregistrées.").to_owned());
    }
    if !attached {
        effects.extend(inser_agents::harness::update::running_sentence(turns));
    }
    if effects.is_empty() {
        return None;
    }
    effects.push(tr("Quit anyway?", "Quitter quand même ?").to_owned());
    Some(effects.join(" "))
}

#[cfg(test)]
mod service_close_tests {
    #[test]
    fn closing_checks_the_active_connection_not_just_the_chosen_mode() {
        assert_eq!(super::close_detail(false, 0, false), None);
        assert!(super::close_detail(false, 2, false).unwrap().contains('2'));
        assert!(super::close_detail(true, 1, false).unwrap().contains('1'));
        assert_eq!(super::close_detail(false, 2, true), None);
        assert!(super::close_detail(true, 2, true).is_some_and(|s| !s.contains('2')));
    }
}
