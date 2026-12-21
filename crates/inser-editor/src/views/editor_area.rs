//! Corps de l'éditeur (editor/EditorArea.tsx, EditorGroups.tsx, GroupView.tsx,
//! GroupHeader.tsx, GroupTabs.tsx, DropOverlay.tsx) : l'accueil, ou les groupes d'éditeurs
//! placés en absolu d'après l'arbre de disposition, séparés par un interstice de 6 px qui
//! sert de poignée ; glisser-déposer des onglets, des groupes et des fichiers.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, AppContext, Bounds, Context, DragMoveEvent, ElementId, Entity, FocusHandle, Focusable,
    InteractiveElement, IntoElement, MouseButton, MouseMoveEvent, ParentElement, Pixels, Render, ScrollHandle,
    SharedString, StatefulInteractiveElement, Styled, Subscription, WeakEntity, Window, canvas, div, px,
};
use gpui_kit::{DispatchPhase, KeyDownEvent, ModifiersChangedEvent, MouseUpEvent, ScrollEvent};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt;
use inser_ui::metrics::{BREADCRUMB, PANEL_HEADER};
use inser_ui::typography::{self, Typography as _};
use inser_ui::primitives::{IconButton, Lucide, floating, panel};
use inser_ui::workspace::FileKey;

use super::common::{icon, outline_button, small_icon_button};
use super::diff_view::DiffView;
use super::ghost::{DragGhost, new_ghost};
use super::preview_view::PreviewView;
use super::welcome;
use crate::icons::file_icon;
use crate::layout::drop::{DragItem, DropAction, FilePlace, drop_action, marker_rect};
use crate::layout::hit::{DropTarget, GroupMetrics, Point, hit_test};
use crate::layout::tree::{Dir, GAP, GroupId, Path, Rect, layout_boxes, split_boxes};
use crate::model::{DiffSide, Tab, TabDestination, TabKey, TabKind, find_tab, remote_label};
use crate::paths::relative_path;
use crate::recents::{TabFolder, TabInfo, tab_suffixes};
use crate::store::{EditorHandle, EditorStore, NoticeKind};

/// Retrait de l'aperçu de dépôt dans la zone visée.
const INSET: f32 = 4.0;

/// Pas d'un séparateur au clavier, en pixels (Maj : ×4).
const KEY_STEP: f64 = 16.0;

/// Glisser en cours, vu par l'éditeur.
struct DragInfo {
    item: DragItem,
    target: DropTarget,
    copy: bool,
    metrics: Vec<GroupMetrics>,
    /// Dernière position du pointeur (fenêtre) et s'il était dans l'éditeur : la cible est
    /// recalculée quand Ctrl change sans que le pointeur bouge.
    last: Option<(gpui_kit::Point<Pixels>, bool)>,
}

/// Interstice tenu : frontière entre les enfants `index` et `index + 1` du split `path`.
struct Resizing {
    path: Path,
    index: usize,
    dir: Dir,
    /// Écart entre le pointeur et la frontière au moment de la saisie.
    grab: f64,
}

/// Mesures prises au rendu, en coordonnées de la fenêtre.
#[derive(Default)]
struct Measured {
    /// Barre d'onglets de chaque groupe.
    bars: HashMap<GroupId, Bounds<Pixels>>,
    tabs: HashMap<GroupId, Vec<Bounds<Pixels>>>,
}

pub struct EditorArea {
    store: Entity<EditorStore>,
    focus: FocusHandle,
    bounds: Option<Bounds<Pixels>>,
    measured: Rc<RefCell<Measured>>,
    tab_scroll: HashMap<GroupId, ScrollHandle>,
    /// Onglet actif, nombre d'onglets et largeur du groupe au dernier rendu : l'onglet
    /// actif est ramené en vue quand l'un d'eux change.
    revealed: HashMap<GroupId, (Option<TabKey>, usize, i32)>,
    /// Focus clavier de chaque onglet (rôle « tab ») et de chaque séparateur.
    tab_focus: HashMap<(GroupId, TabKey), FocusHandle>,
    sep_focus: HashMap<SharedString, FocusHandle>,
    /// Onglet à qui rendre le focus après sa activation au clavier (←/→).
    focus_tab: Option<(GroupId, TabKey)>,
    /// Onglet fermé sans que le focus soit dans l'éditeur : il n'y est pas ramené.
    quiet_close: Option<(GroupId, TabKey)>,
    drag: Option<DragInfo>,
    ghost: Option<WeakEntity<DragGhost>>,
    resizing: Option<Resizing>,
    diffs: HashMap<(GroupId, TabKey), Entity<DiffView>>,
    previews: HashMap<(GroupId, TabKey), Entity<PreviewView>>,
    pub(crate) recents_expanded: bool,
    _subs: Vec<Subscription>,
}

fn rect_of(b: Bounds<Pixels>) -> Rect {
    Rect::new(f32::from(b.origin.x) as f64, f32::from(b.origin.y) as f64, f32::from(b.size.width) as f64, f32::from(b.size.height) as f64)
}

impl EditorArea {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = EditorHandle::get(cx);
        store.update(cx, |s, _| s.set_window(window));
        let weak = cx.entity().downgrade();
        let subs = vec![
            cx.observe(&store, |_, _, cx| cx.notify()),
            // Échap annule le glisser en cours (AC-2.7) : rien ne bouge.
            cx.intercept_keystrokes(move |ev, window, cx| {
                if ev.keystroke.key != "escape" {
                    return;
                }
                let Some(this) = weak.upgrade() else { return };
                if this.read(cx).drag.is_none() || !cx.has_active_drag() {
                    return;
                }
                cx.stop_active_drag(window);
                this.update(cx, |this, cx| {
                    this.drag = None;
                    this.ghost = None;
                    cx.notify();
                });
                cx.stop_propagation();
            }),
            // Retour dans la fenêtre : Git et les fichiers ouverts ont pu changer ailleurs.
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    this.store.update(cx, |s, cx| s.window_activated(cx));
                }
            }),
        ];
        Self {
            store,
            focus: cx.focus_handle(),
            bounds: None,
            measured: Rc::default(),
            tab_scroll: HashMap::new(),
            revealed: HashMap::new(),
            tab_focus: HashMap::new(),
            sep_focus: HashMap::new(),
            focus_tab: None,
            quiet_close: None,
            drag: None,
            ghost: None,
            resizing: None,
            diffs: HashMap::new(),
            previews: HashMap::new(),
            recents_expanded: false,
            _subs: subs,
        }
    }

    fn box_rect(&self) -> Rect {
        self.bounds.map(|b| Rect::new(0.0, 0.0, f32::from(b.size.width) as f64, f32::from(b.size.height) as f64)).unwrap_or_default()
    }

    /// Mesure des groupes, en coordonnées de la fenêtre.
    fn metrics(&self, cx: &App) -> Vec<GroupMetrics> {
        let Some(bounds) = self.bounds else { return Vec::new() };
        let s = self.store.read(cx);
        let (ox, oy) = (f32::from(bounds.origin.x) as f64, f32::from(bounds.origin.y) as f64);
        let measured = self.measured.borrow();
        layout_boxes(&s.g.layout, self.box_rect())
            .into_iter()
            .map(|(id, r)| {
                let rect = Rect::new(r.x + ox, r.y + oy, r.width, r.height);
                let tab_rects: Vec<Rect> = measured.tabs.get(&id).map(|v| v.iter().copied().map(rect_of).collect()).unwrap_or_default();
                // La barre part du premier onglet et va jusqu'au bout de la ligne 1.
                let start = measured.bars.get(&id).map(|b| f32::from(b.origin.x) as f64).unwrap_or(rect.x);
                let tabs_rect = if s.g.groups.get(&id).is_some_and(|g| !g.tabs.is_empty()) || s.g.layout.is_split() {
                    Rect::new(start, rect.y, (rect.x + rect.width - start).max(0.0), PANEL_HEADER as f64)
                } else {
                    Rect::new(rect.x, rect.y, 0.0, 0.0)
                };
                GroupMetrics { id, rect, tabs_rect, tab_rects }
            })
            .collect()
    }

    // --- Glisser-déposer -------------------------------------------------------------

    fn on_drag_move(&mut self, e: &DragMoveEvent<DragItem>, _: &mut Window, cx: &mut Context<Self>) {
        let item = e.drag(cx).clone();
        let inside = e.bounds.contains(&e.event.position);
        self.retarget(item, e.event.position, inside, e.event.modifiers.control, cx);
    }

    /// Cible et mode (copie avec Ctrl) du glisser, pour le pointeur `p`.
    fn retarget(&mut self, item: DragItem, p: gpui_kit::Point<Pixels>, inside: bool, control: bool, cx: &mut Context<Self>) {
        let copy = matches!(item, DragItem::Tab { .. }) && control;
        let metrics = self.metrics(cx);
        let point = Point { x: f32::from(p.x) as f64, y: f32::from(p.y) as f64 };
        let s = self.store.read(cx);
        let visible = s.info.is_some() && !s.welcome_open && !s.starting;
        let target = if visible && inside {
            hit_test(point, &metrics, item.source(copy), &s.g.layout, self.box_rect())
        } else {
            DropTarget::None
        };
        if let Some(ghost) = self.ghost.as_ref().and_then(|g| g.upgrade()) {
            ghost.update(cx, |g, cx| {
                if g.copy != copy {
                    g.copy = copy;
                    cx.notify();
                }
            });
        }
        let changed = self.drag.as_ref().is_none_or(|d| d.target != target || d.copy != copy);
        self.drag = Some(DragInfo { item, target, copy, metrics, last: Some((p, inside)) });
        if changed {
            cx.notify();
        }
    }

    /// Ctrl pressé ou relâché pendant un glisser : le « + » du fantôme et la cible suivent
    /// sans attendre un mouvement du pointeur.
    fn on_modifiers(&mut self, e: &ModifiersChangedEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = &self.drag else { return };
        if !cx.has_active_drag() || !matches!(drag.item, DragItem::Tab { .. }) {
            return;
        }
        let Some((p, inside)) = drag.last else { return };
        let item = drag.item.clone();
        self.retarget(item, p, inside, e.modifiers.control, cx);
    }

    fn on_drop(&mut self, item: &DragItem, _: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.take() else { return };
        self.ghost = None;
        let action = drop_action(item, &drag.target, drag.copy);
        self.perform(action, cx);
        cx.notify();
    }

    /// Exécute l'action d'un dépôt ; le focus revient à l'éditeur.
    fn perform(&mut self, action: DropAction, cx: &mut Context<Self>) {
        self.store.update(cx, |s, cx| match action {
            DropAction::None => {}
            DropAction::MoveTab { from, tab, to, copy } => s.move_tab(from, &tab, to, copy, cx),
            DropAction::MoveGroup { id, target, edge } => s.move_group(id, target, edge, cx),
            DropAction::MergeGroup { id, into } => s.merge_group(id, into, cx),
            DropAction::OpenFile { file, group, place } => open_at(s, file, group, place, cx),
        });
    }

    /// Début d'un glisser : le fantôme et l'objet glissé sont retenus.
    fn drag_ghost(this: WeakEntity<Self>, item: &DragItem, grab: gpui_kit::Point<Pixels>, cx: &mut App) -> Entity<DragGhost> {
        let ghost = new_ghost(item, grab, cx);
        let weak = ghost.downgrade();
        let item = item.clone();
        this.update(cx, |this, cx| {
            this.ghost = Some(weak);
            this.drag = Some(DragInfo { item, target: DropTarget::None, copy: false, metrics: Vec::new(), last: None });
            cx.notify();
        })
        .ok();
        ghost
    }

    // --- Redimensionnement -----------------------------------------------------------

    /// Pointeur déplacé pendant un redimensionnement, même hors de l'éditeur (écouteur de
    /// la fenêtre) : la frontière suit, bornée par les tailles minimales, et repart avec le
    /// pointeur dès qu'il revient.
    fn on_mouse_move(&mut self, e: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(r) = &self.resizing else { return };
        if !e.dragging() {
            self.resizing = None;
            cx.notify();
            return;
        }
        let Some(bounds) = self.bounds else { return };
        let pos = match r.dir {
            Dir::Row => f32::from(e.position.x - bounds.origin.x) as f64,
            Dir::Column => f32::from(e.position.y - bounds.origin.y) as f64,
        };
        let Some(current) = self.boundary(&r.path, r.index, cx) else { return };
        let (path, index, grab) = (r.path.clone(), r.index, r.grab);
        self.store.update(cx, |s, cx| s.resize_split(&path, index, pos - grab - current, cx));
    }

    /// Écouteurs de la fenêtre pendant un redimensionnement : déplacement et relâchement
    /// suivis hors de l'éditeur (capture du pointeur de l'original).
    fn resize_capture(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.resizing.as_ref()?;
        let weak = cx.entity().downgrade();
        Some(
            canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    let w = weak.clone();
                    window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                        if phase == DispatchPhase::Capture {
                            w.update(cx, |this, cx| this.on_mouse_move(e, window, cx)).ok();
                        }
                    });
                    let w = weak.clone();
                    window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                        if phase == DispatchPhase::Capture {
                            w.update(cx, |this, cx| {
                                if this.resizing.take().is_some() {
                                    cx.notify();
                                }
                            })
                            .ok();
                        }
                    });
                },
            )
            .absolute()
            .size_0()
            .into_any_element(),
        )
    }

    /// Frontière (bord droit ou bas de l'enfant `index`) du split `path`.
    fn boundary(&self, path: &Path, index: usize, cx: &App) -> Option<f64> {
        let s = self.store.read(cx);
        let sb = split_boxes(&s.g.layout, self.box_rect()).into_iter().find(|b| &b.path == path)?;
        let r = sb.child_rects.get(index)?;
        Some(if sb.dir == Dir::Row { r.x + r.width } else { r.y + r.height })
    }

    // --- Rendu des groupes -------------------------------------------------------------

    fn render_groups(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let b = self.box_rect();
        let (layout, mut ids) = {
            let s = self.store.read(cx);
            (s.g.layout.clone(), s.g.groups.keys().copied().collect::<Vec<_>>())
        };
        // Ordre stable (par id) : une vue ne se démonte pas quand l'arbre change.
        ids.sort();
        let several = layout.is_split();
        let rects = layout_boxes(&layout, b);
        let mut root = div().relative().size_full();
        if b.width > 0.0 {
            for id in ids {
                if let Some(r) = rects.get(&id) {
                    root = root.child(self.render_group(id, *r, several, window, cx));
                }
            }
            for split in split_boxes(&layout, b) {
                for index in 0..split.child_rects.len().saturating_sub(1) {
                    root = root.child(self.render_separator(&split, index, cx));
                }
            }
        }
        // Aperçu du dépôt : voile ambre sur la zone visée, ou repère dans la barre d'onglets.
        if let (Some(drag), Some(bounds)) = (&self.drag, self.bounds) {
            let (ox, oy) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
            match &drag.target {
                DropTarget::Edge { preview, .. } | DropTarget::Center { preview, .. } => {
                    let mut accent = t.accent;
                    accent.a = 0.1;
                    let mut line = t.accent;
                    line.a = 0.5;
                    root = root.child(
                        div()
                            .absolute()
                            .left(px(preview.x as f32 - ox + INSET))
                            .top(px(preview.y as f32 - oy + INSET))
                            .w(px((preview.width as f32 - 2.0 * INSET).max(0.0)))
                            .h(px((preview.height as f32 - 2.0 * INSET).max(0.0)))
                            .rounded(px(inser_ui::metrics::PANEL_RADIUS))
                            .border_1()
                            .border_color(line)
                            .bg(accent),
                    );
                }
                target => {
                    if let Some(r) = marker_rect(target, &drag.metrics) {
                        root = root.child(
                            div()
                                .absolute()
                                .left(px(r.x as f32 - ox))
                                .top(px(r.y as f32 - oy))
                                .w(px(r.width as f32))
                                .h(px(r.height as f32))
                                .rounded_full()
                                .bg(t.fg_muted),
                        );
                    }
                }
            }
        }
        root.into_any_element()
    }

    /// Interstice entre deux enfants d'un split : poignée de redimensionnement.
    fn render_separator(&mut self, split: &crate::layout::tree::SplitBox, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let row = split.dir == Dir::Row;
        let before = split.child_rects[index];
        let (left, top, w, h) = if row {
            (before.x + before.width, split.rect.y, GAP, split.rect.height)
        } else {
            (split.rect.x, before.y + before.height, split.rect.width, GAP)
        };
        let active = self.resizing.as_ref().is_some_and(|r| r.path == split.path && r.index == index);
        let id = SharedString::from(format!(
            "sep-{}-{index}",
            split.path.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(".")
        ));
        let group = SharedString::from(format!("{id}-g"));
        let focus = self.sep_focus.entry(id.clone()).or_insert_with(|| cx.focus_handle().tab_stop(true)).clone();
        let line = div().rounded_full().when(active, |d| d.bg(t.hairline)).group_hover(group.clone(), move |s| s.bg(t.hairline));
        let line = if row { line.w(px(2.0)).h_full().my(px(12.0)) } else { line.h(px(2.0)).w_full().mx(px(12.0)) };
        let path = split.path.clone();
        let key_path = split.path.clone();
        let dir = split.dir;
        div()
            .id(ElementId::Name(id))
            .track_focus(&focus)
            .group(group)
            .absolute()
            .left(px(left as f32))
            .top(px(top as f32))
            .w(px(w as f32))
            .h(px(h as f32))
            .flex()
            .justify_center()
            .items_center()
            .when(row, |d| d.cursor_col_resize())
            .when(!row, |d| d.flex_col().cursor_row_resize())
            .child(line)
            // Clavier : ←/→ (ou ↑/↓) de 16 px, ×4 avec Maj.
            .on_key_down(cx.listener(move |this, e: &KeyDownEvent, _, cx| {
                let (back, forward) = if row { ("left", "right") } else { ("up", "down") };
                let key = e.keystroke.key.as_str();
                if key != back && key != forward {
                    return;
                }
                cx.stop_propagation();
                let step = if e.keystroke.modifiers.shift { 4.0 * KEY_STEP } else { KEY_STEP };
                let delta = if key == back { -step } else { step };
                let path = key_path.clone();
                this.store.update(cx, |s, cx| s.resize_split(&path, index, delta, cx));
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e: &gpui_kit::MouseDownEvent, _, cx| {
                    let Some(bounds) = this.bounds else { return };
                    let Some(start) = this.boundary(&path, index, cx) else { return };
                    let pos = match dir {
                        Dir::Row => f32::from(e.position.x - bounds.origin.x) as f64,
                        Dir::Column => f32::from(e.position.y - bounds.origin.y) as f64,
                    };
                    this.resizing = Some(Resizing { path: path.clone(), index, dir, grab: pos - start });
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .into_any_element()
    }

    fn render_group(&mut self, id: GroupId, r: Rect, several: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let (info, has_tabs) = {
            let s = self.store.read(cx);
            let info = s.g.groups.get(&id).and_then(|g| g.active.clone()).and_then(|k| s.g.files.get(&k).cloned());
            (info, s.g.groups.get(&id).is_some_and(|g| !g.tabs.is_empty()))
        };
        let lifted = matches!(&self.drag, Some(DragInfo { item: DragItem::Group { group }, .. }) if *group == id);
        let store = self.store.clone();
        let mut section = panel(cx)
            .id(ElementId::Name(format!("group-{id}").into()))
            .absolute()
            .left(px(r.x as f32))
            .top(px(r.y as f32))
            .w(px(r.width as f32))
            .h(px(r.height as f32))
            .when(lifted, |d| d.opacity(0.6))
            // Un clic n'importe où dans le groupe lui donne le focus.
            .capture_any_mouse_down(move |_, _, cx| {
                store.update(cx, |s, cx| s.focus_group(id, cx));
            });
        // Seul groupe sans onglet : l'accueil de l'éditeur, sans en-tête.
        if several || has_tabs {
            section = section.child(self.render_header(id, several, r.width as i32, cx));
        }
        let body: AnyElement = match &info {
            Some(tab) if tab.diff.is_some() => {
                let spec = tab.diff.clone().unwrap_or_else(|| unreachable_spec(tab));
                let key = (id, tab.key.clone());
                let view = self.diffs.entry(key).or_insert_with(|| {
                    let k = tab.key.clone();
                    let s = spec.clone();
                    cx.new(|cx| DiffView::new(id, k, s, cx))
                });
                view.update(cx, |v, cx| v.set_spec(spec, cx));
                view.clone().into_any_element()
            }
            Some(tab) if tab.is_preview() => {
                let key = (id, tab.key.clone());
                let k = tab.key.clone();
                self.previews.entry(key).or_insert_with(|| cx.new(|cx| PreviewView::new(id, k, cx))).clone().into_any_element()
            }
            Some(tab) => {
                let file = tab.file().clone();
                let view = self.store.update(cx, |s, cx| s.ensure_view(id, &file, window, cx));
                match view {
                    Some(view) => {
                        self.store.update(cx, |s, cx| s.apply_reveal(id, &file, &view, window, cx));
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_h_0()
                            .child(self.render_breadcrumb(tab, cx))
                            .child(
                                div().flex_1().min_h_0().child(super::code_editor::render(&view, &file, cx)),
                            )
                            .into_any_element()
                    }
                    None => div().flex_1().into_any_element(),
                }
            }
            None if several => div().flex_1().min_h_0().into_any_element(),
            None => welcome::render(self, false, window, cx),
        };
        section.child(body).into_any_element()
    }

    /// Ligne 1 de l'en-tête : poignée, onglets, puis aperçu, diviser, `×` du groupe.
    fn render_header(&mut self, id: GroupId, several: bool, width: i32, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let s = self.store.read(cx);
        let focused = s.g.active == id;
        let active = s.g.groups.get(&id).and_then(|g| g.active.clone());
        let has_file = active.is_some();
        let markdown = active
            .as_ref()
            .and_then(|k| s.g.files.get(k))
            .is_some_and(|tab| tab.is_file_tab() && crate::languages::is_markdown(&tab.path));
        let weak = cx.entity().downgrade();
        let grip = div()
            .id(ElementId::Name(format!("grip-{id}").into()))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .h(px(28.0))
            .w(px(20.0))
            .rounded(px(6.0))
            .cursor_grab()
            .child(icon(Lucide::GripVertical, 14.0, t.fg_faint))
            .on_drag(DragItem::Group { group: id }, move |item, grab, _, cx| Self::drag_ghost(weak.clone(), item, grab, cx));
        let tabs = self.render_tabs(id, several && focused, focused, width, cx);
        let store = self.store.clone();
        let bars = self.measured.clone();
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.0))
            .h(px(PANEL_HEADER))
            .pl(px(4.0))
            .pr(px(4.0))
            .on_children_prepainted(move |b, _, _| {
                if let Some(list) = b.get(1) {
                    bars.borrow_mut().bars.insert(id, *list);
                }
            })
            .child(grip)
            .child(tabs)
            .child(div().h_full().min_w(px(8.0)).flex_1())
            .when(markdown, |d| {
                let store = store.clone();
                d.child(
                    IconButton::new(ElementId::Name(format!("preview-{id}").into()), Lucide::Eye, tr("Open preview to the right", "Ouvrir l'aperçu à droite"))
                        .shortcut("Ctrl+K V")
                        .on_click(move |_, _, cx| {
                            store.update(cx, |s, cx| {
                                s.focus_group(id, cx);
                                if let Some(TabKey::File(f)) = s.g.active_tab().cloned() {
                                    s.open_preview(f, true, cx);
                                }
                            })
                        }),
                )
            })
            .when(has_file, |d| {
                let store = store.clone();
                d.child(
                    IconButton::new(ElementId::Name(format!("split-{id}").into()), Lucide::Columns2, tr("Split editor right", "Diviser l'éditeur à droite"))
                        .shortcut("Ctrl+\\")
                        .on_click(move |_, _, cx| {
                            store.update(cx, |s, cx| {
                                s.focus_group(id, cx);
                                s.split(id, crate::layout::tree::Edge::Right, cx);
                            })
                        }),
                )
            })
            .when(several, |d| {
                let store = store.clone();
                d.child(
                    IconButton::new(ElementId::Name(format!("close-group-{id}").into()), Lucide::X, tr("Close group", "Fermer le groupe"))
                        .shortcut("Ctrl+K W")
                        .on_click(move |_, _, cx| store.update(cx, |s, cx| s.close_group(id, cx).detach())),
                )
            })
            .into_any_element()
    }

    /// Onglets d'un groupe : pilules de 28 px, liseré ambre sur l'onglet actif du groupe
    /// qui a le focus (plusieurs groupes), point « modifié », croix, glisser.
    fn render_tabs(&mut self, id: GroupId, marked: bool, focused: bool, width: i32, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let s = self.store.read(cx);
        let tabs: Vec<Tab> = s.g.group_tabs(id).into_iter().cloned().collect();
        let active = s.g.groups.get(&id).and_then(|g| g.active.clone());
        let folders = s.folders.clone();
        let alone = tabs.len() == 1;
        let lifted = match &self.drag {
            Some(DragInfo { item: DragItem::Tab { group, tab, .. }, copy: false, .. }) if *group == id => Some(tab.clone()),
            _ => None,
        };
        // Onglets de même nom venus de dossiers différents : suffixés du dossier.
        let infos: Vec<TabInfo<TabKey>> = tabs
            .iter()
            .map(|tab| {
                let folder = crate::model::folder_of(tab.file(), &folders).map(|f| TabFolder {
                    id: f.id,
                    label: f.label.clone(),
                    host: f.remote.as_ref().map(remote_label),
                });
                TabInfo {
                    key: tab.key.clone(),
                    file: format!("{}\u{0}{}", tab.file().machine, tab.file().path),
                    name: tab.name.clone(),
                    path: tab.path.clone(),
                    folder,
                }
            })
            .collect();
        let suffixes = tab_suffixes(&infos);
        let small = typography::scaled(typography::size::XS, cx);
        let scroll = self.tab_scroll.entry(id).or_default().clone();
        // L'onglet actif reste visible, même quand le groupe rétrécit (division, interstice).
        let seen = (active.clone(), tabs.len(), width);
        if self.revealed.get(&id) != Some(&seen) {
            if let Some(i) = active.as_ref().and_then(|a| tabs.iter().position(|t| &t.key == a)) {
                scroll.scroll_to_item(i);
            }
            self.revealed.insert(id, seen);
        }
        let measured = self.measured.clone();
        let wheel = scroll.clone();
        let mut list = div()
            .on_children_prepainted(move |b, _, _| {
                measured.borrow_mut().tabs.insert(id, b);
            })
            .id(ElementId::Name(format!("tabs-{id}").into()))
            .role(gpui_kit::Role::TabList)
            .aria_label(tr("Tabs", "Onglets"))
            .flex()
            .items_center()
            .gap(px(4.0))
            .h_full()
            .min_w_0()
            .overflow_x_scroll()
            .track_scroll(&scroll)
            // La molette verticale fait défiler la barre d'onglets horizontalement.
            .on_scroll(move |e: &ScrollEvent, window, cx| {
                let dy = e.delta.pixel_delta(window.line_height()).y;
                if dy == px(0.0) {
                    return;
                }
                let max = wheel.max_offset().x;
                let mut o = wheel.offset();
                o.x = (o.x + dy).min(px(0.0)).max(-max);
                wheel.set_offset(o);
                cx.stop_propagation();
                window.refresh();
            });
        let keys: Vec<TabKey> = tabs.iter().map(|t| t.key.clone()).collect();
        let count = keys.len();
        for (index, tab) in tabs.into_iter().enumerate() {
            let is_active = active.as_ref() == Some(&tab.key);
            let where_ = {
                let remote = crate::model::folder_of(tab.file(), &folders).and_then(|f| f.remote.clone());
                match remote {
                    Some(r) => format!("{}:{}", remote_label(&r), tab.path),
                    None => tab.path.clone(),
                }
            };
            let title: SharedString = match (&tab.diff, tab.is_preview()) {
                (Some(d), _) => format!("{where_} ({})", d.label).into(),
                (_, true) => tr_format!("{where_} (preview)", "{where_} (aperçu)").into(),
                _ => where_.into(),
            };
            let glyph: AnyElement = if tab.diff.is_some() {
                icon(Lucide::GitCompare, 14.0, t.fg_muted).into_any_element()
            } else if tab.is_preview() {
                icon(Lucide::Eye, 14.0, t.fg_muted).into_any_element()
            } else {
                file_icon(&tab.name, 14.0, cx)
            };
            let tab_id = format!("tab-{id}-{}", tab.key.id_string());
            let hover_group = SharedString::from(format!("{tab_id}-g"));
            let suffix = suffixes.get(&tab.key).cloned().flatten();
            // Nom accessible : le texte visible de l'onglet (nom, dossier en suffixe, nature).
            let kind = if tab.diff.is_some() { Some("diff") } else { tab.is_preview().then_some(tr("preview", "aperçu")) };
            let tab_label: SharedString =
                [Some(tab.name.as_str()), suffix.as_deref(), kind].into_iter().flatten().collect::<Vec<_>>().join(" ").into();
            let key = tab.key.clone();
            let weak = cx.entity().downgrade();
            let store = self.store.clone();
            let store_mid = self.store.clone();
            let key_mid = tab.key.clone();
            let focus = self
                .tab_focus
                .entry((id, tab.key.clone()))
                .or_insert_with(|| cx.focus_handle())
                .clone()
                .tab_stop(is_active);
            let (keys_nav, store_key, key_key) = (keys.clone(), self.store.clone(), tab.key.clone());
            let close_store = self.store.clone();
            let close_key = tab.key.clone();
            let dirty = tab.dirty;
            let close_label: SharedString = inser_ui::keys::in_text(&tr_format!("Close {}{}{} (Ctrl+W)", "Fermer {}{}{} (Ctrl+W)",
                if tab.is_preview() { tr("preview of ", "l'aperçu de ") } else if tab.diff.is_some() { tr("diff for ", "le diff de ") } else { "" },
                tab.name,
                if dirty { tr(" (modified)", " (modifié)") } else { "" }
            ))
            .into();
            let close = small_icon_button(
                ElementId::Name(format!("{tab_id}-x").into()),
                Lucide::X,
                13.0,
                20.0,
                Some(close_label),
                move |_, _, cx| {
                    let key = close_key.clone();
                    close_store.update(cx, |s, cx| s.close_tab(id, key, cx).detach());
                },
                cx,
            );
            let slot = div()
                .relative()
                .flex_none()
                .size(px(20.0))
                .when(dirty, |d| {
                    d.child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .group_hover(hover_group.clone(), |s| s.opacity(0.0))
                            .child(div().size(px(8.0)).rounded_full().bg(t.accent)),
                    )
                })
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .when(dirty || !is_active, |d| d.opacity(0.0).group_hover(hover_group.clone(), |s| s.opacity(1.0)))
                        .child(close),
                );
            let pill = div()
                .id(ElementId::Name(tab_id.into()))
                .role(gpui_kit::Role::Tab)
                .aria_label(tab_label)
                .aria_description(title.clone())
                .aria_selected(is_active)
                .group(hover_group)
                .relative()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(6.0))
                .h(px(28.0))
                .pl(px(10.0))
                .pr(px(4.0))
                .rounded(px(8.0))
                .text_role(typography::TAB, cx)
                .cursor_pointer()
                .when(lifted.as_ref() == Some(&tab.key), |d| d.opacity(0.5))
                .when(is_active, |d| d.bg(t.panel_active).text_color(if focused { t.fg } else { t.fg_muted }))
                .when(!is_active, |d| d.text_color(t.fg_muted).hover(move |s| s.bg(t.panel_hover).text_color(t.fg)))
                .when(is_active && marked, |d| {
                    let mut line = t.accent;
                    line.a *= 0.8;
                    d.child(div().absolute().left(px(10.0)).right(px(10.0)).bottom_0().h(px(2.0)).rounded_full().bg(line))
                })
                .child(glyph)
                .child(div().max_w(px(192.0)).truncate().child(tab.name.clone()))
                .when_some(suffix, |d, s| {
                    d.child(div().flex_none().max_w(px(128.0)).truncate().text_size(small).text_color(t.fg_faint).child(s))
                })
                .when(tab.diff.is_some(), |d| d.child(div().flex_none().text_size(small).text_color(t.fg_faint).child("diff")))
                .when(tab.is_preview(), |d| d.child(div().flex_none().text_size(small).text_color(t.fg_faint).child(tr("preview", "aperçu"))))
                .child(slot)
                .tooltip({
                    let title = title.clone();
                    move |window, cx| inser_ui::primitives::tooltip(title.clone(), window, cx)
                })
                .on_click(move |_, _, cx| {
                    let key = key.clone();
                    store.update(cx, |s, cx| s.activate(id, &key, cx));
                })
                .track_focus(&focus)
                // Le clic du milieu ferme sans prendre le focus.
                .on_mouse_down(MouseButton::Middle, |_, window, _| window.prevent_default())
                .on_mouse_up(
                    MouseButton::Middle,
                    cx.listener(move |this, _, window, cx| {
                        let key = key_mid.clone();
                        // Le focus n'était pas dans l'éditeur : il n'y est pas ramené.
                        if !this.focus.contains_focused(window, cx) {
                            this.quiet_close = Some((id, key.clone()));
                        }
                        store_mid.update(cx, |s, cx| s.close_tab(id, key, cx).detach());
                    }),
                )
                // Clavier (rôle « tab ») : ←/→ passent à l'onglet voisin (en boucle), Entrée ou
                // Espace l'activent.
                .on_key_down(cx.listener(move |this, e: &KeyDownEvent, _, cx| {
                    let step: isize = match e.keystroke.key.as_str() {
                        "right" => 1,
                        "left" => -1,
                        "enter" | "space" => {
                            let key = key_key.clone();
                            store_key.update(cx, |s, cx| s.activate(id, &key, cx));
                            cx.stop_propagation();
                            return;
                        }
                        _ => return,
                    };
                    if e.keystroke.modifiers.control || e.keystroke.modifiers.alt || count == 0 {
                        return;
                    }
                    let next = keys_nav[(index as isize + step).rem_euclid(count as isize) as usize].clone();
                    this.focus_tab = Some((id, next.clone()));
                    store_key.update(cx, |s, cx| s.activate(id, &next, cx));
                    cx.stop_propagation();
                }))
                .on_drag(DragItem::Tab { group: id, tab: tab.key.clone(), alone }, move |item, grab, _, cx| {
                    Self::drag_ghost(weak.clone(), item, grab, cx)
                });
            list = list.child(pill);
        }
        list.into_any_element()
    }

    /// Ligne 2 : fil d'Ariane du fichier actif (chemin relatif à sa racine, préfixe de la
    /// machine distante, pastille « Modifié »).
    fn render_breadcrumb(&self, tab: &Tab, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let s = self.store.read(cx);
        let folder = s.folder_of(tab.file()).cloned();
        let root = folder.as_ref().map(|f| f.path.clone());
        let remote = folder.as_ref().and_then(|f| f.remote.clone());
        let rel = relative_path(root.as_deref(), &tab.path);
        let parts: Vec<String> = rel.split(['/', '\\']).filter(|p| !p.is_empty()).map(str::to_string).collect();
        let name = parts.last().cloned().unwrap_or_else(|| tab.path.clone());
        let title: SharedString = match &remote {
            Some(r) => format!("{}@{}:{}", r.user, r.host, tab.path).into(),
            None => tab.path.clone().into(),
        };
        let mut nav = div().id("breadcrumb").flex().items_center().gap(px(4.0)).min_w_0().flex_1().overflow_hidden().text_color(t.fg_muted);
        if let Some(r) = &remote {
            nav = nav.child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(4.0))
                    .child(icon(Lucide::Server, 12.0, t.accent))
                    .child(remote_label(r))
                    .child(icon(Lucide::ChevronRight, 12.0, t.fg_faint)),
            );
        }
        let n = parts.len();
        for (i, part) in parts.into_iter().enumerate() {
            let last = i + 1 == n;
            nav = nav.when(i > 0, |d| d.child(icon(Lucide::ChevronRight, 12.0, t.fg_faint))).child(
                div()
                    .when(last, |d| d.min_w_0().truncate().text_color(t.fg))
                    .when(!last, |d| d.flex_none())
                    .child(part),
            );
        }
        if tab.dirty {
            nav = nav.child(
                div()
                    .ml(px(4.0))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.0))
                    .child(div().size(px(8.0)).rounded_full().bg(t.accent))
                    .child(tr("Modified", "Modifié")),
            );
        }
        let nav = nav.tooltip(move |window, cx| inser_ui::primitives::tooltip(title.clone(), window, cx));
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.0))
            .h(px(BREADCRUMB))
            .pl(px(12.0))
            .pr(px(8.0))
            .border_b_1()
            .border_color(t.divider)
            .text_size(typography::scaled(typography::size::XS, cx))
            .child(file_icon(&name, 13.0, cx))
            .child(nav)
            .into_any_element()
    }

    /// Messages non bloquants, en bas à droite de l'éditeur.
    fn render_toasts(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = *cx.tokens();
        let s = self.store.read(cx);
        // Avis fermés sans être résolus : plus montrés (un enregistrement les remontre).
        // Laisser toute la comparaison lisible. L'avis reste attaché au fichier
        // et réapparaît en revenant à celui-ci, sans accepter aucune version.
        let notices: Vec<_> = s.notices.iter().filter(|n| {
            !n.hidden && (s.compares.stale(n) || !matches!(s.g.active_tab(), Some(TabKey::Diff(DiffSide::Disk, f)) if f == &n.file))
        }).collect();
        if s.error.is_none() && notices.is_empty() && s.flash.is_none() {
            return None;
        }
        let toast = |cx: &App| floating(cx).flex().items_start().gap(px(10.0)).py(px(8.0)).pl(px(12.0)).pr(px(6.0)).rounded(px(8.0)).max_w(px(448.0));
        let mut col = div().absolute().right(px(12.0)).bottom(px(12.0)).flex().flex_col().items_end().gap(px(8.0)).max_w(px(448.0));
        // Un conflit à la fois pour garder les actions visibles même dans une fenêtre étroite.
        let count = notices.len();
        for (i, n) in notices.into_iter().take(1).enumerate() {
            let (f1, f2, f3) = (n.file.clone(), n.file.clone(), n.file.clone());
            let (s1, s2, s3) = (self.store.clone(), self.store.clone(), self.store.clone());
            // Infobulle : le chemin complet du fichier.
            let path: SharedString = n.file.path.clone().into();
            let deleted = n.kind == NoticeKind::Deleted;
            let seen = n.disk;
            let reconnected = n.reconnected.clone();
            let message = match (reconnected.is_some(), deleted, n.save_failed) {
                (true, _, _) => tr_format!("SSH reconnected. Check the destination for {}.", "SSH reconnecté. Vérifiez la destination de {}.", n.name),
                (false, true, true) => tr_format!("{} was deleted. File not saved.", "{} a été supprimé. Fichier non enregistré.", n.name),
                (false, false, true) => tr_format!("{} changed on disk. File not saved.", "{} a changé sur le disque. Fichier non enregistré.", n.name),
                (false, true, false) => tr_format!("{} was deleted from disk.", "{} a été supprimé du disque.", n.name),
                (false, false, false) => tr_format!("{} changed on disk.", "{} a été modifié sur le disque.", n.name),
            };
            let message: SharedString = if count > 1 { format!("1/{count} · {message}") } else { message }.into();
            col = col.child(
                toast(cx)
                    .child(div().mt(px(2.0)).child(icon(Lucide::FileExclamationPoint, 15.0, if n.save_failed { t.diag_error } else { t.fg_muted })))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .py(px(2.0))
                            .child(
                                div()
                                    .id(ElementId::Name(format!("notice-name-{i}").into()))
                                    .role(gpui_kit::Role::Label)
                                    .aria_label(message.clone())
                                    .text_color(t.fg)
                                    .child(message)
                                    .tooltip(move |window, cx| inser_ui::primitives::tooltip(path.clone(), window, cx)),
                            )
                            .child(div().text_size(typography::scaled(typography::size::XS, cx)).text_color(t.fg_muted).child(if deleted {
                                tr(
                                    "Your unsaved changes are preserved. Keep your version, then save to recreate the file.",
                                    "Vos modifications non enregistrées sont conservées. Gardez votre version puis enregistrez pour recréer le fichier.",
                                )
                            } else if s.compares.stale(n) {
                                tr(
                                    "The file changed since the comparison. Compare again before choosing.",
                                    "Le fichier a changé depuis la comparaison. Comparez à nouveau avant de choisir.",
                                )
                            } else {
                                tr(
                                    "Your unsaved changes are preserved.",
                                    "Vos modifications non enregistrées sont conservées.",
                                )
                            }))
                            .child(
                                div()
                                    .mt(px(6.0))
                                    .flex()
                                    .flex_wrap()
                                    .gap(px(6.0))
                                    .when(!deleted, |row| {
                                        let (f0, s0, reconnected) = (n.file.clone(), self.store.clone(), n.reconnected.clone());
                                        let reload_lease = reconnected.clone();
                                        row.child(outline_button(
                                            ElementId::Name(format!("notice-compare-{i}").into()),
                                            None,
                                            tr("Compare", "Comparer"),
                                            false,
                                            move |_, _, cx| {
                                                let f = f0.clone();
                                                s0.update(cx, |s, cx| {
                                                    if s.notices.iter().any(|n| n.file == f && n.disk == seen && n.reconnected == reconnected) {
                                                        s.compare_with_disk(f, cx);
                                                    }
                                                });
                                            },
                                            cx,
                                        ))
                                        .child(outline_button(
                                            ElementId::Name(format!("notice-reload-{i}").into()),
                                            None,
                                            tr("Reload from disk", "Recharger depuis le disque"),
                                            false,
                                            move |_, _, cx| {
                                                let f = f1.clone();
                                                s1.update(cx, |s, cx| {
                                                    if s.notices.iter().any(|n| n.file == f && n.disk == seen && n.reconnected == reload_lease) {
                                                        s.reload_from_disk(f, cx);
                                                    }
                                                });
                                            },
                                            cx,
                                        ))
                                    })
                                    .child(outline_button(
                                        ElementId::Name(format!("notice-keep-{i}").into()),
                                        None,
                                        tr("Keep my version", "Garder ma version"),
                                        false,
                                        move |_, _, cx| {
                                            let f = f2.clone();
                                            s2.update(cx, |s, cx| {
                                                if s.notices.iter().any(|n| n.file == f && n.disk == seen && n.reconnected == reconnected) {
                                                    s.dismiss_notice(f, cx);
                                                }
                                            });
                                        },
                                        cx,
                                    )),
                            ),
                    )
                    .child(small_icon_button(
                        ElementId::Name(format!("notice-close-{i}").into()),
                        Lucide::X,
                        14.0,
                        24.0,
                        Some(tr("Dismiss message", "Fermer le message").into()),
                        move |_, _, cx| {
                            // Fermer ne tranche pas le conflit.
                            let f = f3.clone();
                            s3.update(cx, |s, cx| s.hide_notice(f, cx));
                        },
                        cx,
                    )),
            );
        }
        if let Some(msg) = s.flash.clone() {
            col = col.child(
                toast(cx).child(div().id("editor-flash").role(gpui_kit::Role::Label).aria_label(msg.clone()).py(px(2.0)).text_color(t.fg).child(msg)),
            );
        }
        if let Some(err) = s.error.clone() {
            let store = self.store.clone();
            col = col.child(
                toast(cx)
                    .child(div().mt(px(2.0)).child(icon(Lucide::CircleAlert, 15.0, t.danger)))
                    // Texte sélectionnable (copier un message d'erreur).
                    .child(
                        div().id("editor-error").role(gpui_kit::Role::Label).aria_label(err.clone()).min_w_0().py(px(2.0)).text_color(t.fg).child(
                            gpui_kit::component::text::TextView::html("editor-error-text", format!("<span>{}</span>", escape_html(&err)))
                                .selectable(true),
                        ),
                    )
                    .child(small_icon_button(
                        "error-close",
                        Lucide::X,
                        14.0,
                        24.0,
                        Some(tr("Dismiss message", "Fermer le message").into()),
                        move |_, _, cx| store.update(cx, |s, cx| s.dismiss_error(cx)),
                        cx,
                    )),
            );
        }
        Some(col.into_any_element())
    }

    /// Le clavier va à l'éditeur du groupe actif (diff ou aperçu de son onglet actif).
    fn apply_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (want, group, key) = {
            let s = self.store.read(cx);
            (s.focus_request, s.g.active, s.g.active_tab().cloned())
        };
        if !want {
            return;
        }
        self.store.update(cx, |s, _| s.focus_request = false);
        // Activation au clavier dans la barre d'onglets : le focus suit l'onglet.
        if let Some(tab) = self.focus_tab.take()
            && let Some(h) = self.tab_focus.get(&tab)
        {
            window.focus(h, cx);
            return;
        }
        // Onglet fermé alors que le focus était ailleurs (terminal, explorateur…) : il y reste.
        if let Some((g, k)) = self.quiet_close.take() {
            let closed = !self.store.read(cx).g.groups.get(&g).is_some_and(|grp| grp.tabs.contains(&k));
            if closed {
                return;
            }
        }
        let Some(key) = key else {
            window.focus(&self.focus, cx);
            return;
        };
        match &key {
            TabKey::Diff(..) => {
                if let Some(v) = self.diffs.get(&(group, key.clone())) {
                    let h = v.focus_handle(cx);
                    window.focus(&h, cx);
                }
            }
            TabKey::Preview(_) => {
                if let Some(v) = self.previews.get(&(group, key.clone())) {
                    let h = v.focus_handle(cx);
                    window.focus(&h, cx);
                }
            }
            TabKey::File(f) => {
                let view = self.store.read(cx).buffers.get(f).and_then(|b| b.views.get(&group).cloned());
                if let Some(v) = view {
                    v.update(cx, |state, cx| state.focus(window, cx));
                }
            }
        }
    }

    /// Oublie les vues de diff et d'aperçu des onglets fermés.
    fn prune_views(&mut self, cx: &App) {
        let s = self.store.read(cx);
        let open: HashSet<(GroupId, TabKey)> =
            s.g.groups.iter().flat_map(|(g, grp)| grp.tabs.iter().map(move |k| (*g, k.clone()))).collect();
        self.diffs.retain(|k, _| open.contains(k));
        self.previews.retain(|k, _| open.contains(k));
        self.tab_scroll.retain(|g, _| s.g.groups.contains_key(g));
        self.revealed.retain(|g, _| s.g.groups.contains_key(g));
        self.tab_focus.retain(|k, _| open.contains(k));
    }
}

/// Texte brut rendu sûr pour `TextView::html`.
fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Spécification de repli (jamais utilisée : un onglet de diff a toujours sa description).
fn unreachable_spec(tab: &Tab) -> crate::model::DiffSpec {
    crate::model::DiffSpec {
        file: tab.file().clone(),
        repo: String::new(),
        original: crate::model::DiffSource::Empty,
        modified: crate::model::DiffSource::File,
        label: String::new(),
    }
}

/// Ouvre un fichier glissé de l'explorateur dans `group`, puis le place : à l'index visé,
/// ou dans un nouveau groupe du côté visé.
fn open_at(s: &mut EditorStore, file: FileKey, group: GroupId, place: FilePlace, cx: &mut Context<EditorStore>) {
    if !s.g.groups.contains_key(&group) {
        return;
    }
    s.focus_group(group, cx);
    let had = find_tab(s.g.group_tabs(group), &file, TabKind::File).is_some();
    let task = s.open_file(file.clone(), None, cx);
    cx.spawn(async move |this, cx| {
        task.await;
        this.update(cx, |s, cx| {
            let Some(key) = find_tab(s.g.group_tabs(group), &file, TabKind::File).map(|t| t.key.clone()) else { return };
            match place {
                FilePlace::Index(i) => s.move_tab(group, &key, TabDestination::Index(group, i), false, cx),
                // Déjà là : une vue de plus dans le nouveau groupe.
                FilePlace::Edge(edge) => s.move_tab(group, &key, TabDestination::Edge(group, edge), had, cx),
                FilePlace::Center => {}
            }
        })
        .ok();
    })
    .detach();
}

impl Focusable for EditorArea {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for EditorArea {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        // Glisser terminé hors d'une cible : l'état est oublié.
        if self.drag.is_some() && !cx.has_active_drag() {
            self.drag = None;
            self.ghost = None;
        }
        self.prune_views(cx);
        // Le store sait si le clavier est dans l'éditeur : fermer un onglet ne l'y ramène
        // que s'il y était (focus.ts `keepEditorFocus`).
        let focused = self.focus.contains_focused(window, cx);
        self.store.update(cx, |s, _| s.editor_focused = focused);
        let (starting, home, overlay) = {
            let s = self.store.read(cx);
            let home = !s.starting && (s.info.is_none() || s.welcome_open);
            (s.starting, home, s.info.is_some())
        };
        let this = cx.entity().downgrade();
        let store = self.store.clone();
        let measure = canvas(
            move |bounds, _, cx| {
                this.update(cx, |this, cx| {
                    if this.bounds != Some(bounds) {
                        this.bounds = Some(bounds);
                        let b = Rect::new(0.0, 0.0, f32::from(bounds.size.width) as f64, f32::from(bounds.size.height) as f64);
                        store.update(cx, |s, cx| {
                            s.groups_box = Some(b);
                            // Disposition restaurée ou fenêtre redimensionnée : recalée.
                            s.fit_layout(cx);
                        });
                        cx.notify();
                    }
                })
                .ok();
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();
        let body: AnyElement = if starting {
            panel(cx).size_full().into_any_element()
        } else if home {
            panel(cx).size_full().child(welcome::render(self, overlay, window, cx)).into_any_element()
        } else {
            self.render_groups(window, cx)
        };
        self.apply_focus(window, cx);
        let toasts = self.render_toasts(cx);
        let capture = self.resize_capture(cx);
        div()
            .id("editor-area")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .text_role(typography::BODY, cx)
            .text_color(t.fg)
            .child(measure)
            .child(body)
            .children(toasts)
            .children(capture)
            .on_drag_move::<DragItem>(cx.listener(Self::on_drag_move))
            .on_drop::<DragItem>(cx.listener(Self::on_drop))
            .on_modifiers_changed(cx.listener(Self::on_modifiers))
    }
}
