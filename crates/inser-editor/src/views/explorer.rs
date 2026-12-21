//! Explorateur multi-racines (features/explorer/Explorer.tsx, shell/Sidebar.tsx :
//! `ExplorerHeader`) : une racine repliable par dossier du workspace, dans un seul arbre
//! virtualisé. Les en-têtes se glissent pour réordonner ; un fichier se glisse vers les
//! groupes d'éditeurs.

use std::rc::Rc;

use gpui_kit::component::live_region::LiveRegion;
use gpui_kit::component::{VirtualListScrollHandle, v_virtual_list};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, AppContext, Context, DragMoveEvent, ElementId, Entity, FocusHandle, Focusable, InteractiveElement,
    IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, ParentElement, Pixels, Render, ScrollStrategy, SharedString, Size, StatefulInteractiveElement,
    Anchor, Styled, Subscription, Window, anchored, deferred, div, px, size,
};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt;
use inser_ui::actions::{AddFolder, OpenFolder, PickRemoteFolder, ShowRemote};
use inser_ui::typography::{self, Typography as _};
use inser_ui::hooks::Hooks;
use inser_ui::primitives::{IconButton, Lucide, floating};
use inser_ui::workspace::{FileKey, FolderStatus};

use super::common::{icon, outline_button, small_icon_button};
use super::ghost::new_ghost;
use crate::explorer_logic::{Tone, drop_index, edge_scroll, move_announcement, move_target, next_focusable, step_target};
use crate::icons::{file_icon, folder_icon};
use crate::layout::drop::DragItem;
use crate::model::{Folder, FolderKind, TabKey, remote_label};
use crate::paths::is_inside;
use crate::store::{EditorHandle, EditorStore, StoreEvent};

const ROW_HEIGHT: f32 = 26.0;
const ROOT_HEIGHT: f32 = 28.0;
const STATUS_HEIGHT: f32 = 58.0;
const INDENT: f32 = 14.0;

/// Entrée d'un dossier, telle que l'arbre l'affiche.
#[derive(Clone)]
struct DirEntry {
    name: String,
    path: String,
    is_dir: bool,
}

#[derive(Clone)]
enum Row {
    Root { folder: Folder, index: usize },
    Status { folder: Folder },
    /// `root` : la racine sous laquelle la ligne est affichée (un fichier figure sous chacune
    /// des racines imbriquées qui le contiennent).
    Entry { entry: DirEntry, key: FileKey, depth: usize, root: i64 },
}

/// Identité d'une ligne focalisable (le curseur clavier survit aux changements de l'arbre).
#[derive(Clone, PartialEq)]
enum RowId {
    Root(i64),
    Entry(FileKey),
}

impl Row {
    fn id(&self) -> Option<RowId> {
        match self {
            Row::Root { folder, .. } => Some(RowId::Root(folder.id)),
            Row::Status { .. } => None,
            Row::Entry { key, .. } => Some(RowId::Entry(key.clone())),
        }
    }

    fn height(&self) -> f32 {
        match self {
            Row::Root { .. } => ROOT_HEIGHT,
            Row::Status { .. } => STATUS_HEIGHT,
            Row::Entry { .. } => ROW_HEIGHT,
        }
    }
}

type MenuRun = Box<dyn Fn(&mut Window, &mut App)>;

/// En-tête de racine glissé.
#[derive(Clone)]
struct RootDrag {
    id: i64,
    from: usize,
}

/// Glisser d'un en-tête : rien ne suit le pointeur, le repère d'insertion suffit.
struct NoGhost;

impl Render for NoGhost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

fn state_label(f: &Folder) -> &'static str {
    match f.status {
        FolderStatus::Mounting if f.kind == FolderKind::Ssh => tr("connecting…", "connexion…"),
        FolderStatus::Mounting => tr("mounting…", "montage…"),
        FolderStatus::Offline => tr("offline", "hors ligne"),
        FolderStatus::Missing => tr("not found", "introuvable"),
        FolderStatus::Mounted => "",
    }
}

pub struct Explorer {
    store: Entity<EditorStore>,
    focus: FocusHandle,
    scroll: VirtualListScrollHandle,
    rows: Rc<Vec<Row>>,
    /// Glisser d'une racine : id, position de départ, point d'insertion.
    root_drag: Option<(i64, usize, Option<usize>)>,
    /// Un glisser vient de finir : le clic qui suit ne replie pas la racine.
    dragged: bool,
    menu_open: bool,
    /// Ligne qui a le focus clavier.
    cursor: Option<RowId>,
    /// Annonce du dernier déplacement de racine (lecteur d'écran).
    announce: String,
    _subs: Vec<Subscription>,
}

/// Relit une racine montée et ses dossiers dépliés ; remonte une racine indisponible.
fn refresh_root(store: &Entity<EditorStore>, folder: &Folder, cx: &mut App) {
    let (id, mounted) = (folder.id, folder.status == FolderStatus::Mounted);
    let (folder_key, machine, root_path) = (folder.key(), folder.machine.clone(), folder.path.clone());
    store.update(cx, |s, cx| {
        if !mounted {
            s.mount_folder(id, cx).detach();
            return;
        }
        // La racine et ses dossiers dépliés sont relus.
        let mut dirs = vec![folder_key];
        dirs.extend(
            s.expanded
                .iter()
                .filter(|(k, open)| **open && k.machine == machine && is_inside(&root_path, &k.path))
                .map(|(k, _)| k.clone()),
        );
        s.refresh_dirs(Some(&dirs), cx);
        s.refresh_git(id, cx);
    })
}

impl Explorer {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = EditorHandle::get(cx);
        store.update(cx, |s, _| s.set_window(window));
        let subs = vec![
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.subscribe(&store, |this: &mut Explorer, _, ev: &StoreEvent, cx| {
                if let StoreEvent::Reveal(file) = ev {
                    this.reveal(file.clone(), cx);
                }
            }),
        ];
        Self {
            store,
            focus: cx.focus_handle(),
            scroll: VirtualListScrollHandle::new(),
            rows: Rc::new(Vec::new()),
            root_drag: None,
            dragged: false,
            menu_open: false,
            cursor: None,
            announce: String::new(),
            _subs: subs,
        }
    }

    /// Arbre aplati en lignes visibles.
    fn build_rows(&self, cx: &App) -> Vec<Row> {
        let s = self.store.read(cx);
        let mut out = Vec::new();
        for (index, folder) in s.folders.iter().enumerate() {
            out.push(Row::Root { folder: folder.clone(), index });
            if s.collapsed_roots.contains(&folder.id) {
                continue;
            }
            match folder.status {
                FolderStatus::Offline | FolderStatus::Missing => {
                    out.push(Row::Status { folder: folder.clone() });
                    continue;
                }
                FolderStatus::Mounted => {}
                _ => continue,
            }
            fn walk(s: &EditorStore, root: i64, machine: &str, dir: &FileKey, depth: usize, out: &mut Vec<Row>) {
                for entry in s.children.get(dir).map(Vec::as_slice).unwrap_or(&[]) {
                    let key = FileKey { machine: machine.to_string(), path: entry.path.clone() };
                    let open = entry.is_dir && s.expanded.get(&key) == Some(&true);
                    let e = DirEntry { name: entry.name.clone(), path: entry.path.clone(), is_dir: entry.is_dir };
                    out.push(Row::Entry { entry: e, key: key.clone(), depth, root });
                    if open {
                        walk(s, root, machine, &key, depth + 1, out);
                    }
                }
            }
            walk(s, folder.id, &folder.machine, &folder.key(), 0, &mut out);
        }
        out
    }

    fn reveal(&mut self, file: FileKey, cx: &mut Context<Self>) {
        let rows = self.build_rows(cx);
        let index = rows.iter().position(|r| match r {
            Row::Entry { key, .. } => *key == file,
            Row::Root { folder, .. } => folder.key() == file,
            _ => false,
        });
        if let Some(i) = index {
            self.scroll.scroll_to_item(i, ScrollStrategy::Center);
            cx.notify();
        }
    }

    fn on_root_drag_move(&mut self, e: &DragMoveEvent<RootDrag>, _: &mut Window, cx: &mut Context<Self>) {
        let drag = e.drag(cx).clone();
        let mut heads = Vec::new();
        let mut y = 0.0;
        for r in self.rows.iter() {
            if matches!(r, Row::Root { .. }) {
                heads.push(y as f64);
            }
            y += r.height();
        }
        // Défilement près des bords.
        let handle = self.scroll.base_handle();
        let step = edge_scroll(
            f64::from(f32::from(e.event.position.y)),
            f64::from(f32::from(e.bounds.origin.y)),
            f64::from(f32::from(e.bounds.origin.y + e.bounds.size.height)),
        );
        if step != 0.0 {
            let mut o = handle.offset();
            let max = f32::from(handle.max_offset().y);
            o.y = px((f32::from(o.y) - step as f32).clamp(-max, 0.0));
            handle.set_offset(o);
        }
        let offset = f32::from(handle.offset().y);
        let pointer = f32::from(e.event.position.y - e.bounds.origin.y) - offset;
        let insert = drop_index(&heads, ROOT_HEIGHT as f64, pointer as f64);
        if self.root_drag != Some((drag.id, drag.from, Some(insert))) {
            self.root_drag = Some((drag.id, drag.from, Some(insert)));
            cx.notify();
        }
    }

    fn on_root_drop(&mut self, drag: &RootDrag, _: &mut Window, cx: &mut Context<Self>) {
        let insert = self.root_drag.take().and_then(|d| d.2);
        self.dragged = true;
        if let Some(to) = insert.and_then(|i| move_target(drag.from, i)) {
            self.move_root(drag.id, to, cx);
        }
        cx.notify();
    }

    /// Déplace une racine et l'annonce.
    fn move_root(&mut self, id: i64, to: usize, cx: &mut Context<Self>) {
        let (label, count) = {
            let s = self.store.read(cx);
            (s.folder_by_id(id).map(|f| f.label.clone()).unwrap_or_default(), s.folders.len())
        };
        self.store.update(cx, |s, cx| s.move_folder(id, to, cx));
        self.announce = move_announcement(&label, to, count);
        cx.notify();
    }

    /// Clic sur une ligne : elle prend le focus clavier.
    fn on_row_down(&mut self, row: RowId, window: &mut Window, cx: &mut Context<Self>) {
        if let RowId::Root(_) = row {
            // Nouvel appui : un glisser précédent ne compte plus.
            self.dragged = false;
        }
        self.cursor = Some(row);
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn cursor_index(&self) -> Option<usize> {
        let c = self.cursor.as_ref()?;
        self.rows.iter().position(|r| r.id().as_ref() == Some(c))
    }

    fn set_cursor(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(id) = self.rows.get(index).and_then(Row::id) {
            self.cursor = Some(id);
            self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
            cx.notify();
        }
    }

    /// Clavier de l'arbre : ↑/↓, ←/→, Entrée/Espace, F5, Alt+↑/↓ (racines), Échap (glisser).
    fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        let m = k.modifiers;
        if k.key == "escape" {
            // Échap annule le glisser d'une racine.
            if self.root_drag.take().is_some() {
                cx.stop_active_drag(window);
                self.dragged = true;
                cx.stop_propagation();
                cx.notify();
            }
            return;
        }
        if m.control || m.platform || m.shift {
            return;
        }
        let focusable: Vec<bool> = self.rows.iter().map(|r| r.id().is_some()).collect();
        let index = self.cursor_index();
        let row = index.and_then(|i| self.rows.get(i).cloned());
        let step = match k.key.as_str() {
            "up" => -1,
            "down" => 1,
            _ => 0,
        };
        if m.alt {
            // Alt+↑/↓ : la racine focalisée change de place.
            if let (Some(Row::Root { folder, index }), true) = (&row, step != 0) {
                let count = self.store.read(cx).folders.len();
                if let Some(to) = step_target(*index, step, count) {
                    let id = folder.id;
                    self.move_root(id, to, cx);
                    self.rows = Rc::new(self.build_rows(cx));
                    if let Some(i) = self.rows.iter().position(|r| r.id() == Some(RowId::Root(id))) {
                        self.set_cursor(i, cx);
                    }
                }
                cx.stop_propagation();
            }
            return;
        }
        if step != 0 {
            let next = match index {
                Some(i) => next_focusable(&focusable, i, step),
                None => focusable.iter().position(|f| *f),
            };
            if let Some(n) = next {
                self.set_cursor(n, cx);
            }
            cx.stop_propagation();
            return;
        }
        let Some(row) = row else { return };
        let store = self.store.clone();
        match (k.key.as_str(), &row) {
            ("enter" | "space", Row::Root { folder, .. }) => {
                let open = !store.read(cx).collapsed_roots.contains(&folder.id);
                store.update(cx, |s, cx| s.set_root_collapsed(folder.id, open, cx));
            }
            ("enter" | "space", Row::Entry { entry, key, .. }) => {
                let k = key.clone();
                let dir = entry.is_dir;
                store.update(cx, |s, cx| if dir { s.toggle_dir(k, cx) } else { s.open_file(k, None, cx).detach() });
            }
            ("right", Row::Root { folder, .. }) => {
                if store.read(cx).collapsed_roots.contains(&folder.id) {
                    store.update(cx, |s, cx| s.set_root_collapsed(folder.id, false, cx));
                } else if let Some(n) = index.and_then(|i| next_focusable(&focusable, i, 1)) {
                    self.set_cursor(n, cx);
                }
            }
            ("left", Row::Root { folder, .. }) => {
                if !store.read(cx).collapsed_roots.contains(&folder.id) {
                    store.update(cx, |s, cx| s.set_root_collapsed(folder.id, true, cx));
                }
            }
            ("right", Row::Entry { entry, key, .. }) if entry.is_dir => {
                if store.read(cx).expanded.get(key) == Some(&true) {
                    if let Some(n) = index.and_then(|i| next_focusable(&focusable, i, 1)) {
                        self.set_cursor(n, cx);
                    }
                } else {
                    let k = key.clone();
                    store.update(cx, |s, cx| s.toggle_dir(k, cx));
                }
            }
            ("left", Row::Entry { entry, key, depth, .. }) => {
                if entry.is_dir && store.read(cx).expanded.get(key) == Some(&true) {
                    let k = key.clone();
                    store.update(cx, |s, cx| s.toggle_dir(k, cx));
                } else if let Some(i) = index {
                    // Vers le dossier parent (ou la racine).
                    let parent = self.rows[..i].iter().rposition(|r| match r {
                        Row::Entry { depth: d, .. } => d < depth,
                        Row::Root { .. } => true,
                        Row::Status { .. } => false,
                    });
                    if let Some(p) = parent {
                        self.set_cursor(p, cx);
                    }
                }
            }
            ("f5", _) => {
                let folder = match &row {
                    Row::Root { folder, .. } => Some(folder.clone()),
                    Row::Entry { key, .. } => store.read(cx).folder_of(key).cloned(),
                    Row::Status { .. } => None,
                };
                if let Some(f) = folder {
                    refresh_root(&store, &f, cx);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn render_row(&self, row: &Row, focused: bool, cx: &mut Context<Self>) -> AnyElement {
        match row {
            Row::Root { folder, index } => self.render_root(folder, *index, focused, cx),
            Row::Status { folder } => self.render_status(folder, cx),
            Row::Entry { entry, key, depth, root } => self.render_entry(entry, key, *depth, *root, focused, cx),
        }
    }

    /// En-tête d'une racine : chevron, nom (en-tête de section, sans capitales), hôte en
    /// suffixe, état, actions au survol.
    fn render_root(&self, folder: &Folder, index: usize, focused: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        // Hôte connecté (inser-remote) : icône en accent. Sans liste des hôtes : monté.
        let connected = if cx.try_global::<Hooks>().is_some_and(|h| h.hosts.is_some()) {
            Hooks::connected_hosts(cx).iter().any(|h| h.machine == folder.machine)
        } else {
            folder.status == FolderStatus::Mounted
        };
        let s = self.store.read(cx);
        let open = !s.collapsed_roots.contains(&folder.id);
        let highlighted = s.highlight == Some(folder.id);
        let count = s.folders.len();
        let dragging = self.root_drag.is_some_and(|d| d.0 == folder.id && d.2.is_some());
        let mounted = folder.status == FolderStatus::Mounted;
        let host = folder.remote.as_ref().map(remote_label);
        let state = state_label(folder);
        let where_ = match &folder.remote {
            Some(r) => format!("{}@{}:{}", r.user, r.host, folder.path),
            None => folder.path.clone(),
        };
        let title: SharedString = [
            Some(where_),
            folder.error.clone().filter(|_| !mounted),
            (count > 1).then(|| tr("Drag to reorder (Alt+↑/↓)", "Glisser pour réordonner (Alt+↑/↓)").to_string()),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("\n")
        .into();
        let id = folder.id;
        let group = SharedString::from(format!("root-{id}"));
        let (refresh_store, remove_store, toggle_store) = (self.store.clone(), self.store.clone(), self.store.clone());
        let refresh_folder = folder.clone();
        let this = cx.entity().downgrade();
        div()
            .id(ElementId::Name(format!("root-row-{id}").into()))
            .role(gpui_kit::Role::TreeItem)
            .aria_label(folder.label.clone())
            .aria_expanded(open)
            .aria_selected(highlighted)
            .group(group.clone())
            .mx(px(6.0))
            .h(px(ROOT_HEIGHT))
            .flex()
            .items_center()
            .gap(px(4.0))
            .pl(px(4.0))
            .pr(px(4.0))
            .rounded(px(6.0))
            .border_1()
            .border_color(if focused { t.accent } else { gpui_kit::transparent_black().into() })
            .text_role(typography::SECTION_HEADER, cx)
            .when(highlighted, |d| d.bg(t.selection).text_color(t.fg))
            .when(!highlighted, |d| d.text_color(t.fg_muted).hover(move |s| s.bg(t.panel_hover)))
            .when(dragging, |d| d.opacity(0.6))
            .when(count > 1, |d| d.cursor_grab())
            .child(icon(if open { Lucide::ChevronDown } else { Lucide::ChevronRight }, 14.0, t.fg_faint))
            .child(div().min_w_0().truncate().when(!mounted, |d| d.text_color(t.fg_faint)).child(folder.label.clone()))
            .when_some(host, |d, host| {
                let offline = folder.status == FolderStatus::Offline;
                d.child(
                    div()
                        .flex()
                        .min_w_0()
                        .flex_shrink_0()
                        .items_center()
                        .gap(px(4.0))
                        .font_weight(gpui_kit::FontWeight::NORMAL)
                        .text_color(t.fg_faint)
                        .child(if offline {
                            icon(Lucide::WifiOff, 11.0, t.danger)
                        } else {
                            icon(Lucide::Server, 11.0, if connected { t.accent } else { t.fg_faint })
                        })
                        .child(div().truncate().child(host)),
                )
            })
            .when(!state.is_empty(), |d| {
                d.child(div().flex_none().font_weight(gpui_kit::FontWeight::NORMAL).text_color(t.fg_faint).child(format!("· {state}")))
            })
            .child(
                div()
                    .ml_auto()
                    .flex()
                    .flex_none()
                    .items_center()
                    .opacity(0.0)
                    .group_hover(group.clone(), |s| s.opacity(1.0))
                    .child(small_icon_button(
                        ElementId::Name(format!("root-refresh-{id}").into()),
                        Lucide::RefreshCw,
                        12.0,
                        22.0,
                        Some(if mounted { tr("Refresh (F5)", "Actualiser (F5)") } else { tr("Retry", "Réessayer") }.into()),
                        move |_, _, cx| refresh_root(&refresh_store, &refresh_folder, cx),
                        cx,
                    ))
                    .child(small_icon_button(
                        ElementId::Name(format!("root-remove-{id}").into()),
                        Lucide::X,
                        13.0,
                        22.0,
                        Some(tr("Remove from workspace", "Retirer du workspace").into()),
                        move |_, _, cx| remove_store.update(cx, |s, cx| s.remove_folders(vec![id], cx).detach()),
                        cx,
                    )),
            )
            .tooltip(move |window, cx| inser_ui::primitives::tooltip(title.clone(), window, cx))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _: &MouseDownEvent, window, cx| this.on_row_down(RowId::Root(id), window, cx)))
            .on_click(move |_, _, cx| {
                let dragged = this.update(cx, |this, _| std::mem::take(&mut this.dragged)).unwrap_or(false);
                if !dragged {
                    toggle_store.update(cx, |s, cx| s.set_root_collapsed(id, open, cx));
                }
            })
            .when(count > 1, |d| d.on_drag(RootDrag { id, from: index }, |_, _, _, cx| cx.new(|_| NoGhost)))
            .into_any_element()
    }

    /// Dossier indisponible : hors ligne (Reconnecter) ou introuvable (Localiser…, Retirer).
    fn render_status(&self, folder: &Folder, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let offline = folder.status == FolderStatus::Offline;
        let message = if offline {
            folder.error.clone().unwrap_or_else(|| tr("Connection lost", "Connexion perdue").into())
        } else if folder.kind == FolderKind::Ssh {
            tr_format!("Not found on host: {}", "Introuvable sur l'hôte : {}", folder.path)
        } else {
            tr_format!("Not found: {}", "Introuvable : {}", folder.path)
        };
        let tip: SharedString = match &folder.error {
            Some(e) if !offline => format!("{message}\n{e}").into(),
            _ => message.clone().into(),
        };
        let id = folder.id;
        let machine = folder.machine.clone();
        let (a, b) = (self.store.clone(), self.store.clone());
        let primary = if offline {
            outline_button(
                ElementId::Name(format!("status-reconnect-{id}").into()),
                Some(Lucide::RefreshCw),
                tr("Reconnect", "Reconnecter"),
                false,
                move |_, _, cx| {
                    let m = machine.clone();
                    a.update(cx, |s, cx| s.remount_machine(&m, cx))
                },
                cx,
            )
        } else if folder.kind == FolderKind::Local {
            outline_button(
                ElementId::Name(format!("status-locate-{id}").into()),
                None,
                tr("Locate…", "Localiser…"),
                false,
                move |_, _, cx| a.update(cx, |s, cx| s.locate_folder(id, cx)),
                cx,
            )
        } else {
            outline_button(
                ElementId::Name(format!("status-retry-{id}").into()),
                Some(Lucide::RefreshCw),
                tr("Retry", "Réessayer"),
                false,
                move |_, _, cx| a.update(cx, |s, cx| s.mount_folder(id, cx).detach()),
                cx,
            )
        };
        div()
            .id(ElementId::Name(format!("status-{id}").into()))
            .mx(px(6.0))
            .h(px(STATUS_HEIGHT))
            .flex()
            .flex_col()
            .justify_center()
            .gap(px(6.0))
            .pl(px(22.0))
            .pr(px(8.0))
            .child(
                div()
                    .id(ElementId::Name(format!("status-msg-{id}").into()))
                    .role(gpui_kit::Role::Label)
                    .aria_label(message.clone())
                    .truncate()
                    .text_size(typography::scaled(typography::size::XS, cx))
                    .text_color(t.fg_muted)
                    .child(message)
                    .tooltip(move |window, cx| inser_ui::primitives::tooltip(tip.clone(), window, cx)),
            )
            .child(
                div().flex().gap(px(6.0)).child(primary).child(outline_button(
                    ElementId::Name(format!("status-remove-{id}").into()),
                    None,
                    tr("Remove", "Retirer"),
                    false,
                    move |_, _, cx| b.update(cx, |s, cx| s.remove_folders(vec![id], cx).detach()),
                    cx,
                )),
            )
            .into_any_element()
    }

    fn render_entry(&self, entry: &DirEntry, key: &FileKey, depth: usize, root: i64, focused: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let s = self.store.read(cx);
        let open = entry.is_dir && s.expanded.get(key) == Some(&true);
        let active = !entry.is_dir && s.g.active_tab() == Some(&TabKey::File(key.clone()));
        let tone = s.tones.for_path(key);
        let tone_color = tone.map(|tone| match tone {
            Tone::Modified => t.git_modified,
            Tone::Added => t.git_added,
            Tone::Untracked => t.git_untracked,
            Tone::Deleted => t.git_deleted,
            Tone::Conflict => t.git_conflict,
            Tone::Ignored => t.git_ignored,
        });
        let title: SharedString = match tone {
            Some(tone) => format!("{} — {}", entry.path, tone.label()).into(),
            None => entry.path.clone().into(),
        };
        let glyph = if entry.is_dir { folder_icon(Some(&entry.name), open, 15.0, cx) } else { file_icon(&entry.name, 15.0, cx) };
        let store = self.store.clone();
        let k = key.clone();
        let is_dir = entry.is_dir;
        div()
            // La racine entre dans l'id : sous des racines imbriquées, la même entrée est affichée deux
            // fois, et un nœud d'accessibilité en double est rejeté (panique en debug).
            .id(ElementId::Name(format!("entry-{root}-{}-{}", key.machine, key.path).into()))
            // Nom : celui du fichier ; le chemin (info-bulle) départage les homonymes.
            .role(gpui_kit::Role::TreeItem)
            .aria_label(entry.name.clone())
            .aria_description(title.clone())
            .aria_selected(active)
            .when(is_dir, |d| d.aria_expanded(open))
            .mx(px(6.0))
            .h(px(ROW_HEIGHT))
            .flex()
            .items_center()
            .gap(px(6.0))
            .pl(px(4.0 + depth as f32 * INDENT))
            .pr(px(8.0))
            .rounded(px(6.0))
            .border_1()
            .border_color(if focused { t.accent } else { gpui_kit::transparent_black().into() })
            .cursor_pointer()
            .text_role(typography::SIDEBAR_ROW, cx)
            .text_color(t.fg)
            .when(active, |d| d.bg(t.panel_active))
            .when(!active, |d| d.hover(move |s| s.bg(t.panel_hover)))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .w(px(16.0))
                    .justify_center()
                    .when(is_dir, |d| d.child(icon(if open { Lucide::ChevronDown } else { Lucide::ChevronRight }, 14.0, t.fg_faint))),
            )
            .child(glyph)
            .child(div().truncate().when_some(tone_color, |d, c| d.text_color(c)).child(entry.name.clone()))
            .tooltip(move |window, cx| inser_ui::primitives::tooltip(title.clone(), window, cx))
            .on_mouse_down(MouseButton::Left, {
                let row = RowId::Entry(key.clone());
                cx.listener(move |this, _: &MouseDownEvent, window, cx| this.on_row_down(row.clone(), window, cx))
            })
            .on_click(move |_, _, cx| {
                let k = k.clone();
                store.update(cx, |s, cx| if is_dir { s.toggle_dir(k, cx) } else { s.open_file(k, None, cx).detach() })
            })
            // Un fichier (pas un dossier) se glisse vers l'éditeur.
            .when(!is_dir, |d| {
                d.on_drag(DragItem::File { file: key.clone() }, |item, grab, _, cx| new_ghost(item, grab, cx))
            })
            .into_any_element()
    }

    /// Bandeau : nom du workspace et « Ajouter un dossier ».
    fn render_header(&self, name: Option<String>, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let open = self.menu_open;
        let this = cx.entity().downgrade();
        let menu = open.then(|| {
            let item = |id: SharedString, glyph: Lucide, color, label: SharedString, run: MenuRun| {
                let this = this.clone();
                div()
                    .id(id)
                    .role(gpui_kit::Role::MenuItem)
                    .aria_label(label.clone())
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .h(px(28.0))
                    .px(px(8.0))
                    .rounded(px(6.0))
                    .text_role(typography::MENU_ITEM, cx)
                    .cursor_pointer()
                    .text_color(t.fg)
                    .hover(move |s| s.bg(t.chrome_hover))
                    .child(icon(glyph, 14.0, color))
                    .child(div().truncate().child(label))
                    .on_click(move |_, window, cx| {
                        this.update(cx, |e, cx| {
                            e.menu_open = false;
                            cx.notify();
                        })
                        .ok();
                        run(window, cx);
                    })
            };
            // Dossier local, un dossier sur chaque hôte connecté, puis un autre hôte.
            let hosts = Hooks::connected_hosts(cx);
            let other = if hosts.is_empty() { tr("Remote folder (SSH)…", "Dossier distant (SSH)…") } else { tr("Folder on another SSH host…", "Dossier sur un autre hôte SSH…") };
            // Peint après l'arbre (`deferred`) et opaque à la souris (`occlude`) : posé en absolu
            // dans le bandeau, le menu laissait voir et attraper les lignes de l'arbre peintes après lui.
            div().absolute().top(px(30.0)).right(px(6.0)).child(deferred(anchored().anchor(Anchor::TopRight).snap_to_window().child(
            floating(cx)
                .occlude()
                .w(px(240.0))
                .p(px(4.0))
                .flex()
                .flex_col()
                .child(item(
                    "add-local".into(),
                    Lucide::FolderPlus,
                    t.fg_muted,
                    tr("Local folder…", "Dossier local…").into(),
                    Box::new(|window, cx| window.dispatch_action(Box::new(AddFolder), cx)),
                ))
                .children(hosts.into_iter().enumerate().map(|(i, h)| {
                    let machine = h.machine.clone();
                    item(
                        format!("add-host-{i}").into(),
                        Lucide::Server,
                        t.accent,
                        tr_format!("Folder on {}…", "Dossier sur {}…", h.label).into(),
                        Box::new(move |window, cx| {
                            window.dispatch_action(Box::new(PickRemoteFolder { machine: machine.clone(), add: true }), cx)
                        }),
                    )
                }))
                .child(item(
                    "add-remote".into(),
                    Lucide::Server,
                    t.fg_muted,
                    other.into(),
                    Box::new(|window, cx| window.dispatch_action(Box::new(ShowRemote), cx)),
                ))
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    this.menu_open = false;
                    cx.notify();
                })),
            )))
        });
        let title: SharedString = match &name {
            Some(n) => tr_format!("Workspace “{n}”", "Workspace « {n} »").into(),
            None => tr("Untitled workspace", "Workspace sans titre").into(),
        };
        let named = name.is_some();
        let heading: SharedString = name.unwrap_or_else(|| tr("Explorer", "Explorateur").into()).into();
        div()
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.0))
            .h(px(32.0))
            .pl(px(12.0))
            .pr(px(6.0))
            .child(
                div()
                    .id("explorer-title")
                    .role(gpui_kit::Role::Heading)
                    .aria_label(heading.clone())
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_role(typography::SECTION_HEADER, cx)
                    .text_color(if named { t.fg_muted } else { t.fg_faint })
                    .child(heading)
                    .tooltip(move |window, cx| inser_ui::primitives::tooltip(title.clone(), window, cx)),
            )
            .child(
                IconButton::new("explorer-add", Lucide::FolderPlus, tr("Add folder to workspace…", "Ajouter un dossier au workspace…"))
                    .size(24.0)
                    .pressed(open)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.menu_open = !this.menu_open;
                        cx.notify();
                    })),
            )
            .children(menu)
            .into_any_element()
    }

    /// Action d'un état vide de l'explorateur : 32 px, icône 15 px, libellé, raccourci centré à
    /// droite. La principale est pleine (`panel-active`), les autres seulement cerclées ; toutes
    /// sont atteintes par Tab.
    fn empty_action(
        id: &'static str,
        glyph: Lucide,
        label: &'static str,
        shortcut: Option<&'static str>,
        primary: bool,
        on_click: impl Fn(&mut Window, &mut App) + 'static,
        cx: &App,
    ) -> AnyElement {
        let t = *cx.tokens();
        div()
            .id(id)
            .role(gpui_kit::Role::Button)
            .aria_label(label)
            .tab_index(0)
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.0))
            .h(px(32.0))
            .px(px(10.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(t.hairline)
            .text_role(typography::LABEL, cx)
            .text_color(t.fg)
            .cursor_pointer()
            .map(|d| if primary { d.bg(t.panel_active).hover(move |s| s.bg(t.fills().strong)) } else { d.hover(move |s| s.bg(t.panel_hover)) })
            .focus_visible(move |s| s.shadow(vec![inser_ui::primitives::focus_ring_bordered(t.accent)]))
            .child(icon(glyph, 15.0, if primary { t.fg_soft } else { t.fg_muted }))
            .child(div().flex_1().min_w_0().truncate().child(label))
            .when_some(shortcut, |d, keys| d.child(div().flex_none().child(inser_ui::primitives::kbd(keys, cx))))
            .on_click(move |_, window, cx| on_click(window, cx))
            .into_any_element()
    }
}

impl Focusable for Explorer {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Explorer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let (info, empty) = {
            let s = self.store.read(cx);
            (s.info.clone(), s.folders.is_empty())
        };
        let root = div()
            .id("explorer")
            .key_context("Explorer")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .flex()
            .flex_col()
            .size_full()
            .text_role(typography::SIDEBAR_ROW, cx)
            .text_color(t.fg);
        let Some(info) = info else {
            // Aucun workspace : ouvrir un dossier local ou se connecter à un hôte.
            return root
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .px(px(12.0))
                        .pt(px(14.0))
                        .child(
                            div()
                                .id("explorer-empty-title")
                                .role(gpui_kit::Role::Heading)
                                .aria_label(tr("No folder open", "Aucun dossier ouvert"))
                                .text_role(typography::SIDEBAR_NAV, cx)
                                .text_color(t.fg)
                                .child(tr("No folder open", "Aucun dossier ouvert")),
                        )
                        .child(
                            div()
                                .mt(px(2.0))
                                .text_role(typography::DESCRIPTION, cx)
                                .text_color(t.fg_muted)
                                .child(tr(
                                    "Open a local or remote folder to browse and edit its files.",
                                    "Ouvrez un dossier local ou distant pour parcourir et éditer ses fichiers.",
                                )),
                        )
                        .child(
                            div()
                                .mt(px(14.0))
                                .flex()
                                .flex_col()
                                .gap(px(6.0))
                                .child(Self::empty_action(
                                    "explorer-open",
                                    Lucide::FolderOpen,
                                    tr("Open folder", "Ouvrir un dossier"),
                                    Some("Ctrl+O"),
                                    true,
                                    |window, cx| window.dispatch_action(Box::new(OpenFolder), cx),
                                    cx,
                                ))
                                .child(Self::empty_action(
                                    "explorer-connect",
                                    Lucide::Server,
                                    tr("Connect via SSH…", "Se connecter en SSH…"),
                                    None,
                                    false,
                                    |window, cx| window.dispatch_action(Box::new(ShowRemote), cx),
                                    cx,
                                )),
                        ),
                )
                .into_any_element();
        };
        let header = self.render_header(info.name.clone(), cx);
        if empty {
            // Workspace ouvert mais vide.
            return root
                .child(header)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(12.0))
                        .px(px(12.0))
                        .pt(px(8.0))
                        .child({
                            let message = tr(
                                "This workspace is empty. Add a folder to browse its files.",
                                "Ce workspace ne contient aucun dossier. Ajoutez-en un pour parcourir ses fichiers.",
                            );
                            div()
                                .id("explorer-empty")
                                .role(gpui_kit::Role::Label)
                                .aria_label(message)
                                .text_role(typography::DESCRIPTION, cx)
                                .text_color(t.fg_muted)
                                .child(message)
                        })
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(6.0))
                                .child(Self::empty_action(
                                    "explorer-add-local",
                                    Lucide::FolderPlus,
                                    tr("Add folder", "Ajouter un dossier"),
                                    None,
                                    true,
                                    |window, cx| window.dispatch_action(Box::new(AddFolder), cx),
                                    cx,
                                ))
                                .child(Self::empty_action(
                                    "explorer-add-remote",
                                    Lucide::Server,
                                    tr("Remote folder (SSH)…", "Dossier distant (SSH)…"),
                                    None,
                                    false,
                                    |window, cx| window.dispatch_action(Box::new(ShowRemote), cx),
                                    cx,
                                )),
                        ),
                )
                .into_any_element();
        }
        self.rows = Rc::new(self.build_rows(cx));
        let sizes: Rc<Vec<Size<Pixels>>> = Rc::new(self.rows.iter().map(|r| size(px(100.0), px(r.height()))).collect());
        let list = v_virtual_list(cx.entity(), "explorer-rows", sizes, |this: &mut Explorer, range, _, cx| {
            let rows = this.rows.clone();
            let cursor = this.cursor.clone();
            let focused = |r: &Row| cursor.is_some() && r.id() == cursor;
            range.filter_map(|i| rows.get(i).map(|r| this.render_row(r, focused(r), cx))).collect::<Vec<_>>()
        })
        .track_scroll(&self.scroll)
        .size_full()
        .pb(px(8.0));
        // Repère d'insertion d'une racine glissée.
        let indicator = self.root_drag.and_then(|(_, from, insert)| {
            let insert = insert?;
            move_target(from, insert)?;
            let mut y = 0.0;
            let mut roots_seen = 0;
            for r in self.rows.iter() {
                if matches!(r, Row::Root { .. }) {
                    if roots_seen == insert {
                        break;
                    }
                    roots_seen += 1;
                }
                y += r.height();
            }
            Some(y - f32::from(self.scroll.base_handle().offset().y).abs())
        });
        root.child(header)
            .child(
                div()
                    .id("explorer-tree")
                    .role(gpui_kit::Role::Tree)
                    .aria_label(tr("Explorer", "Explorateur"))
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(list)
                    .when_some(indicator, |d, y| {
                        d.child(div().absolute().left(px(8.0)).right(px(8.0)).top(px((y - 1.0).max(0.0))).h(px(2.0)).rounded_full().bg(t.fg_muted))
                    })
                    // Annonce des déplacements de racine (lecteur d'écran), sans rien afficher.
                    .child(LiveRegion::new("explorer-announce", self.announce.clone()).absolute().size_0().overflow_hidden())
                    .on_drag_move::<RootDrag>(cx.listener(Self::on_root_drag_move))
                    .on_drop::<RootDrag>(cx.listener(Self::on_root_drop))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            if this.root_drag.take().is_some() {
                                cx.notify();
                            }
                        }),
                    ),
            )
            .into_any_element()
    }
}
