//! Onglet Fichiers (`review/FilesTab.tsx`, lot 4, AC-4.2) : l'arbre du dossier de la session, lu
//! dossier par dossier par termorcharness (fichiers ignorés pâles, point sur les fichiers modifiés),
//! puis l'aperçu numéroté et coloré du fichier choisi (1 Mio au plus). Sauf pour une révision de revue figée, relu en fin de tour et sur
//! « Actualiser ». Le modèle : `inser_agents::review::files` (`TaskFiles`).
//! Le document interactif d'une version de la bibliothèque (US47) : [`document`].

mod controls;
pub mod document;
mod mentions;
mod selection;

pub(crate) use mentions::DraggedPath;

#[cfg(test)]
mod mention_tests;
#[cfg(test)]
mod controls_tests;

use inser_ui::control::{Control, ControlStyle as _};
use std::collections::{BTreeSet, HashMap};

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, ParentElement,
    Render, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Subscription, Transformation, Window, div, px,
};
use inser_agents::harness::{DirEntry, DirEntryKind, TaskState};
use inser_agents::review::files::{Listing, Preview, PreviewState, TaskFiles, TaskFilesState, modified_set};
use inser_agents::review::tree_nav::{NavRow, TreeKey, TreeMove, current_row, parent_path, tree_key};
use inser_agents::store::AgentsStore;
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::primitives::Lucide;
use inser_ui::typography::{self, Typography as _, size};
use inser_ui::TokensExt;

use super::code_lines::{CodeLines, Target, file_rows};
use super::ui::{header_bar, icon_button, placeholder, spinning, text_button};
use crate::thread::mentions::paths::PathScope;

/// Une ligne de l'arbre : une entrée, ou une note (chargement, erreur, dossier vide, liste coupée).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TreeItem {
    Entry(DirEntry),
    Note { text: String, error: bool },
}

/// Une ligne visible de l'arbre, à sa profondeur.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeRow {
    pub id: String,
    pub depth: usize,
    pub item: TreeItem,
}

fn note(rows: &mut Vec<TreeRow>, path: &str, depth: usize, text: &str, error: bool) {
    rows.push(TreeRow { id: format!("{path}/\u{0}note"), depth, item: TreeItem::Note { text: text.into(), error } });
}

/// Les lignes visibles de l'arbre à partir des dossiers lus (`buildTree` aplati) ; un dossier
/// déplié non lu montre où en est sa lecture.
pub fn tree_rows(listings: &HashMap<String, Listing>, expanded: &HashMap<String, bool>) -> Vec<TreeRow> {
    let mut rows = vec![];
    if let Some(dir) = listings.get("").and_then(Listing::dir) {
        push_entries(listings, expanded, &dir.entries, 0, &mut rows);
    }
    rows
}

fn push_entries(listings: &HashMap<String, Listing>, expanded: &HashMap<String, bool>, entries: &[DirEntry], depth: usize, rows: &mut Vec<TreeRow>) {
    for entry in entries {
        rows.push(TreeRow { id: entry.path.clone(), depth, item: TreeItem::Entry(entry.clone()) });
        if entry.kind == DirEntryKind::Dir && expanded.get(&entry.path).copied().unwrap_or(false) {
            push_children(listings, expanded, &entry.path, depth + 1, rows);
        }
    }
}

fn push_children(listings: &HashMap<String, Listing>, expanded: &HashMap<String, bool>, path: &str, depth: usize, rows: &mut Vec<TreeRow>) {
    let Some(listing) = listings.get(path) else { return note(rows, path, depth, tr("Loading…", "Chargement…"), false) };
    if let Listing::Error { error, dir: None } = listing {
        return note(rows, path, depth, error, true);
    }
    let Some(dir) = listing.dir() else { return note(rows, path, depth, tr("Loading…", "Chargement…"), false) };
    let before = rows.len();
    push_entries(listings, expanded, &dir.entries, depth, rows);
    if dir.truncated {
        note(rows, path, depth, tr("The list is limited to 2,000 entries.", "Liste coupée à 2000 entrées."), false);
    }
    if rows.len() == before {
        note(rows, path, depth, tr("Empty folder", "Dossier vide"), false);
    }
}

/// Les lignes vues du clavier (les notes n'ont ni enfants ni action).
pub fn nav_rows(rows: &[TreeRow], expanded: &HashMap<String, bool>) -> Vec<NavRow> {
    rows.iter()
        .map(|r| {
            let dir = matches!(&r.item, TreeItem::Entry(e) if e.kind == DirEntryKind::Dir);
            let parent = match &r.item {
                TreeItem::Entry(e) => parent_path(&e.path),
                TreeItem::Note { .. } => r.id.strip_suffix("/\u{0}note").map(str::to_string),
            };
            NavRow { id: r.id.clone(), has_children: dir, expanded: dir && expanded.get(&r.id).copied().unwrap_or(false), parent }
        })
        .collect()
}

/// Un tour vient de finir (`running`/`starting` → `idle`/`failed`) : l'arbre se relit.
pub fn turn_ended(before: Option<TaskState>, now: Option<TaskState>) -> bool {
    matches!(before, Some(TaskState::Running | TaskState::Starting)) && matches!(now, Some(TaskState::Idle | TaskState::Failed)) && before != now
}

/// Les lignes d'un aperçu : la ligne vide finale d'un fichier terminé par un saut n'est pas montrée.
pub fn preview_text(content: &str) -> &str {
    match content.strip_suffix('\n') {
        Some(rest) if !content.is_empty() && content != "\n" => rest,
        _ => content,
    }
}

pub struct FilesTab {
    task_id: SharedString,
    files: Entity<TaskFiles>,
    store: Entity<AgentsStore>,
    state: Option<TaskState>,
    copy_blocked: bool,
    /// L'aperçu montré : (chemin lu, texte, tick) et ses lignes.
    shown: Option<(String, String, u64)>,
    lines: Option<Entity<CodeLines>>,
    selection_sub: Option<Subscription>,
    /// L'arbre : son focus (une seule ligne tabulable), la ligne qui l'a, son défilement.
    tree_focus: FocusHandle,
    tree_hidden: bool,
    focused: Option<String>,
    tree_scroll: ScrollHandle,
    source: Option<PathScope>,
    menu: Option<mentions::MentionMenu>,
    _subs: Vec<Subscription>,
}

impl FilesTab {
    pub fn new(task_id: impl Into<SharedString>, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let task_id: SharedString = task_id.into();
        let files = TaskFiles::global(cx);
        let store = AgentsStore::global(cx);
        let id = task_id.to_string();
        // Lu à la première ouverture.
        if !files.read(cx).files_of(&id).listings.contains_key("") {
            files.update(cx, |f, cx| f.load_dir(&id, "", cx)).detach();
        }
        if store.read(cx).changes.get(&id).and_then(|c| c.data()).is_none()
            && store.read(cx).released_copy(&id).is_none() && !store.read(cx).refreshing_changes(&id) {
            store.update(cx, |s, cx| s.load_changes(&id, cx)).detach();
        }
        let copy_blocked = store.read(cx).copy_file_notice(&id).is_some();
        let state = store.read(cx).tasks.get(&id).map(|t| t.state);
        let subs = vec![
            cx.observe(&files, |_, _, cx| cx.notify()),
            // Relu en fin de tour : l'agent a pu tout réécrire.
            cx.observe(&store, |this: &mut Self, store, cx| {
                let now = store.read(cx).tasks.get(this.task_id.as_ref()).map(|t| t.state);
                let blocked = store.read(cx).copy_file_notice(&this.task_id).is_some();
                if this.copy_blocked && !blocked {
                    this.source = PathScope::current(&this.task_id, cx);
                }
                if !blocked && (this.copy_blocked || turn_ended(this.state, now)) {
                    let id = this.task_id.to_string();
                    this.files.update(cx, |f, cx| f.refresh(&id, cx)).detach();
                }
                this.copy_blocked = blocked;
                this.state = now;
                cx.notify();
            }),
        ];
        Self {
            task_id,
            files,
            store,
            state,
            copy_blocked,
            shown: None,
            lines: None,
            selection_sub: None,
            tree_focus: cx.focus_handle(),
            tree_hidden: false,
            focused: None,
            tree_scroll: ScrollHandle::new(),
            source: PathScope::current(&id, cx),
            menu: None,
            _subs: subs,
        }
    }

    fn sync_preview(&mut self, preview: Option<&Preview>, window: &mut Window, cx: &mut Context<Self>) {
        let file = preview.and_then(Preview::file).filter(|f| !f.binary);
        let Some(file) = file else {
            self.shown = None;
            self.lines = None;
            self.selection_sub = None;
            return;
        };
        let tick = preview.map_or(0, |p| p.tick);
        // Une relecture peut remplacer le texte sans changer le nombre d'octets.
        let same_file = self.shown.as_ref().is_some_and(|(path, text, _)| path == &file.path && text == &file.content);
        if same_file && self.shown.as_ref().is_some_and(|(_, _, shown_tick)| *shown_tick == tick) {
            return;
        }
        let target = preview.and_then(|p| p.line.map(|l| Target { index: l.saturating_sub(1) as usize, tick: p.tick }));
        let label = tr_format!("Preview of {}", "Aperçu de {}", file.path);
        match &self.lines {
            Some(lines) if same_file => lines.update(cx, |l, cx| {
                l.clear_selection(cx);
                l.set_target(target, cx);
            }),
            _ => {
                let rows = file_rows(preview_text(&file.content), &file.path, cx);
                let lines = cx.new(|cx| {
                    let mut l = CodeLines::new(rows, label, window, cx);
                    l.set_target(target, cx);
                    l
                });
                // Ne pas reconstruire l'arbre et sa prévisualisation à chaque mouvement de souris.
                let mut last = None;
                self.selection_sub = Some(cx.observe(&lines, move |_, lines, cx| {
                    let current = lines.read(cx).selected_range();
                    if last != current {
                        last = current;
                        cx.notify();
                    }
                }));
                self.lines = Some(lines);
            }
        }
        self.shown = Some((file.path.clone(),file.content.clone(),tick));
    }

    /// Active une ligne : un dossier se plie ou se déplie, un fichier (ou un lien, que termorcharness
    /// refuse : le refus s'affiche tel quel dans l'aperçu) s'ouvre ; une note ne fait rien.
    fn activate(&mut self, row: &TreeRow, cx: &mut Context<Self>) {
        let TreeItem::Entry(entry) = &row.item else { return };
        let task = self.task_id.to_string();
        if entry.kind == DirEntryKind::Dir {
            self.files.update(cx, |f, cx| f.toggle_dir(&task, &entry.path, cx));
        } else {
            self.files.update(cx, |f, cx| f.open_file(&task, &entry.path, None, cx)).detach();
        }
    }

    /// Le clavier de l'arbre (`tree.tsx`) : ↑ ↓ Début Fin, → ←, Entrée et Espace.
    fn on_tree_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let m = &e.keystroke.modifiers;
        if m.control || m.alt || m.platform {
            return;
        }
        let menu = (m.shift && e.keystroke.key == "f10") || e.keystroke.key == "contextmenu";
        let key = TreeKey::parse(&e.keystroke.key);
        if !menu && key.is_none() {
            return;
        }
        let id = self.task_id.to_string();
        let state = self.files.read(cx).files_of(&id).clone();
        let rows = tree_rows(&state.listings, &state.expanded);
        let nav = nav_rows(&rows, &state.expanded);
        let selected = state.preview.as_ref().map(|p| p.path.clone());
        let Some(i) = current_row(&nav, self.focused.as_deref(), selected.as_deref()) else { return };
        if menu && let TreeItem::Entry(entry) = &rows[i].item {
            self.open_mention(entry, self.tree_scroll.bounds().center(), window, cx);
            return;
        }
        let Some(key) = key else { return };
        cx.stop_propagation();
        match tree_key(&nav, i, key) {
            TreeMove::Focus(next) => {
                self.focused = Some(nav[next].id.clone());
                self.tree_scroll.scroll_to_item(next);
            }
            TreeMove::Toggle(at) => {
                self.focused = Some(nav[at].id.clone());
                self.files.update(cx, |f, cx| f.toggle_dir(&id, &nav[at].id, cx));
            }
            TreeMove::Activate(at) => {
                self.focused = Some(nav[at].id.clone());
                self.activate(&rows[at], cx);
            }
            TreeMove::Nothing => {}
        }
        cx.notify();
    }

    fn render_tree(&self, state: &TaskFilesState, modified: &BTreeSet<String>, has_preview: bool, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let root = state.listings.get("");
        let shell = |d: gpui_kit::Stateful<gpui_kit::Div>| {
            d.overflow_y_scroll()
                .when(has_preview, |d| d.flex_none().max_h(gpui_kit::relative(0.4)))
                .when(!has_preview, |d| d.flex_1().min_h_0())
        };
        if root.and_then(Listing::dir).is_none() {
            let inner = if matches!(root, Some(Listing::Error { .. })) { div().into_any_element() } else { placeholder(tr("Reading folder…", "Lecture du dossier…"), cx) };
            return shell(div().id("files-tree")).child(inner).into_any_element();
        }
        let rows = tree_rows(&state.listings, &state.expanded);
        if rows.is_empty() {
            return shell(div().id("files-tree")).child(placeholder(tr("Empty folder.", "Dossier vide."), cx)).into_any_element();
        }
        let selected = state.preview.as_ref().map(|p| p.path.clone());
        let nav = nav_rows(&rows, &state.expanded);
        let current = current_row(&nav, self.focused.as_deref(), selected.as_deref());
        let tree_focused = self.tree_focus.is_focused(window);
        let ring = crate::theme::ThreadTheme::get(cx).ring;
        shell(div().id("files-tree"))
            .role(gpui_kit::Role::Tree)
            .aria_label(tr("Session folder", "Dossier de la session"))
            .track_focus(&self.tree_focus)
            .track_scroll(&self.tree_scroll)
            .on_key_down(cx.listener(Self::on_tree_key))
            .relative()
            .flex()
            .flex_col()
            .p(px(6.0))
            .children(rows.into_iter().enumerate().map(|(i, row)| {
                let indent = px(8.0 + 16.0 * row.depth as f32);
                let ringed = tree_focused && current == Some(i);
                let base = div()
                    .id(("file-row", i))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.0))
                    .control(Control::LG, (28.0, 6.0), cx)
                    .pl(indent)
                    .pr(px(6.0))
                    .border_1()
                    .border_color(if ringed { ring } else { gpui_kit::transparent_black().into() });
                match row.item.clone() {
                    TreeItem::Note { text: message, error } => base
                        .role(gpui_kit::Role::Label)
                        .aria_label(message.clone())
                        .text_size(typography::scaled(size::XS, cx))
                        .text_color(if error { t.diag_error } else { t.fg_faint })
                        .child(div().w(px(12.0)).flex_none())
                        .child(div().min_w_0().truncate().child(message))
                        .into_any_element(),
                    TreeItem::Entry(entry) => {
                        let is_dir = entry.kind == DirEntryKind::Dir;
                        let open = is_dir && state.expanded.get(&entry.path).copied().unwrap_or(false);
                        let active = selected.as_deref() == Some(entry.path.as_str());
                        let (icon, icon_color) = match entry.kind {
                            DirEntryKind::Dir if open => (Lucide::FolderOpen, t.fg_muted),
                            DirEntryKind::Dir => (Lucide::Folder, t.fg_muted),
                            DirEntryKind::Symlink => (Lucide::Link2, t.fg_faint),
                            DirEntryKind::File => (Lucide::File, t.fg_muted),
                        };
                        let title: Option<SharedString> = match entry.kind {
                            DirEntryKind::Symlink => Some(tr("Link · never followed", "Lien : jamais suivi").into()),
                            _ if entry.ignored => Some(tr("Ignored by Git", "Ignoré par git").into()),
                            _ => None,
                        };
                        base.role(gpui_kit::Role::TreeItem)
                            .aria_label(entry.name.clone())
                            .aria_level(row.depth + 1)
                            .aria_selected(active)
                            .when(is_dir, |d| d.aria_expanded(open))
                            .text_size(typography::scaled(size::CONTROL, cx))
                            .text_color(if entry.ignored { t.fg_faint } else { t.fg_soft })
                            .cursor_pointer()
                            .when(active, |d| d.bg(t.panel_active))
                            .when(!active, |d| d.hover(move |s| s.bg(t.panel_hover)))
                            .child(div().w(px(12.0)).flex_none().text_color(t.fg_faint).when(is_dir, |d| {
                                let chevron = Icon::new(Lucide::ChevronRight).with_size(px(12.0));
                                d.child(if open { chevron.transform(Transformation::rotate(gpui_kit::radians(std::f32::consts::FRAC_PI_2))) } else { chevron })
                            }))
                            .child(div().flex_none().text_color(icon_color).child(Icon::new(icon).with_size(px(14.0))))
                            .child(div().min_w_0().flex_1().truncate().child(entry.name.clone()))
                            .when(modified.contains(&entry.path), |d| {
                                d.child(
                                    div()
                                        .id(("file-modified", i))
                                        .mr(px(4.0))
                                        .size(px(6.0))
                                        .flex_none()
                                        .rounded_full()
                                        .bg(t.git_modified)
                                        .tooltip(|w, cx| inser_ui::primitives::tooltip(tr("Changed by this session", "Modifié par la session"), w, cx)),
                                )
                            })
                            .when_some(title, |d, title| d.tooltip(move |w, cx| inser_ui::primitives::tooltip(title.clone(), w, cx)))
                            .map(|d| self.draggable_path(d, &entry, cx))
                            .on_mouse_down(gpui_kit::MouseButton::Right, cx.listener(move |this, e: &gpui_kit::MouseDownEvent, window, cx| {
                                this.open_mention(&entry, e.position, window, cx);
                            }))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.focused = Some(row.id.clone());
                                window.focus(&this.tree_focus, cx);
                                this.activate(&row, cx);
                            }))
                            .test_support()
                            .into_any_element()
                    }
                }
            }))
            .children(self.mention_popup(cx))
            .into_any_element()
    }
    fn render_preview(&self, preview: &Preview, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let file = preview.file();
        let path = file.map(|f| f.path.clone()).unwrap_or_else(|| preview.path.clone());
        let shown = match &preview.revision {
            Some(sha) => format!("{} · {path}", sha.get(..7).unwrap_or(sha)),
            None => path,
        };
        let files = self.files.clone();
        let task = self.task_id.to_string();
        let head = header_bar(cx)
            .py(px(6.0))
            .child(
                div()
                    .id("preview-path")
                    .role(gpui_kit::Role::Heading)
                    .aria_label(shown.clone())
                    .tooltip({
                        let full: SharedString = shown.clone().into();
                        move |w, cx| inser_ui::primitives::tooltip(full.clone(), w, cx)
                    })
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_role(typography::CODE_INLINE, cx)
                    .text_color(t.fg_soft)
                    .child(shown.clone())
                    .when_some(preview.line, |d, line| d.child(div().text_color(t.fg_faint).child(format!(":{line}")))),
            )
            .when(matches!(preview.state, PreviewState::Loading { .. }), |d| {
                d.child(div().text_color(t.fg_faint).child(spinning("preview-spin", Lucide::RefreshCw, 12.0)))
            })
            .children(self.quote_button(cx))
            .children(self.copy_control(preview, cx))
            .when_some(self.lines.clone(), |d, lines| {
                d.child(icon_button("preview-find", Lucide::Search, tr("Find in file", "Rechercher dans le fichier"), false,
                    move |_, window, cx| lines.update(cx, |l, cx| l.open_find(window, cx)), cx))
            })
            .child(icon_button("close-preview", Lucide::X, tr("Close preview", "Fermer l'aperçu"), false,
                cx.listener(|this, _, w, cx| this.close_file(w, cx)), cx));
        let body: AnyElement = match (&preview.state, file) {
            (PreviewState::Error { error, .. }, _) => {
                let (path, line) = (preview.path.clone(), preview.line);
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(px(8.0))
                    .px(px(12.0))
                    .py(px(12.0))
                    .text_size(typography::scaled(size::XS, cx))
                    .text_color(t.diag_error)
                    .child(
                        div()
                            .id("preview-error")
                            .role(gpui_kit::Role::Label)
                            .aria_label(error.clone())
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(Icon::new(Lucide::FileExclamationPoint).with_size(px(14.0)))
                            .child(error.clone()),
                    )
                    .child(div().child(text_button("retry-preview", tr("Retry", "Réessayer"), move |_, _, cx| {
                        files.update(cx, |f, cx| f.open_file(&task, &path, line, cx)).detach();
                    }, cx)))
                    .into_any_element()
            }
            (_, None) => placeholder(tr("Reading file…", "Lecture du fichier…"), cx),
            (_, Some(f)) if f.binary => placeholder(tr("No preview for binary files.", "Fichier binaire : pas d'aperçu."), cx),
            (_, Some(f)) => div()
                .key_context("AgentsFilePreview")
                .on_action(cx.listener(Self::quote_shortcut))
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .children(self.lines.clone().map(|l| div().flex().flex_1().min_h_0().child(l)))
                .when(f.truncated, |d| {
                    d.child(
                        div()
                            .id("preview-truncated")
                            .role(gpui_kit::Role::Label)
                            .aria_label(tr("The file was truncated at 1 MiB.", "Fichier coupé à 1 Mio."))
                            .border_t_1()
                            .border_color(t.divider)
                            .px(px(12.0))
                            .py(px(6.0))
                            .text_size(typography::scaled(size::XS, cx))
                            .text_color(t.fg_faint)
                            .child(tr("The file was truncated at 1 MiB.", "Fichier coupé à 1 Mio.")),
                    )
                })
                .into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .border_t_1()
            .border_color(t.divider)
            .child(head)
            .child(body)
            .into_any_element()
    }
}

impl Render for FilesTab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let id = self.task_id.to_string();
        if let Some(message) = self.store.read(cx).copy_file_notice(&id) {
            self.sync_preview(None, window, cx);
            self.focused = None;
            self.tree_hidden = false;
            self.menu = None;
            self.source = None;
            return super::ui::copy_status(message, cx);
        }
        let state = self.files.read(cx).files_of(&id).clone();
        self.sync_preview(state.preview.as_ref(), window, cx);
        let changed: Vec<String> = self
            .store
            .read(cx)
            .changes
            .get(&id)
            .and_then(|c| c.data())
            .map(|c| c.files.iter().map(|f| f.path.clone()).collect())
            .unwrap_or_default();
        let modified = modified_set(&changed);
        let reading = state.listings.values().any(|l| matches!(l, Listing::Loading { .. }));
        let root_error = match state.listings.get("") {
            Some(Listing::Error { error, .. }) => Some(error.clone()),
            _ => None,
        };
        let files = self.files.clone();
        let refresh = {
            let files = files.clone();
            let id = id.clone();
            move |_: &gpui_kit::ClickEvent, _: &mut Window, cx: &mut gpui_kit::App| files.update(cx, |f, cx| f.refresh(&id, cx)).detach()
        };
        let has_preview = state.preview.is_some();
        self.tree_hidden &= has_preview;
        let tree = (!self.tree_hidden).then(|| self.render_tree(&state, &modified, has_preview, window, cx));
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .size_full()
            .child(
                header_bar(cx)
                    .py(px(9.0))
                    .child(div().flex_1().min_w_0().truncate().child(tr("Session folder", "Dossier de la session")))
                    .child(self.folder_controls(&state, cx))
                    .child(if reading {
                        div()
                            .id("refresh-files")
                            .role(gpui_kit::Role::Button)
                            .aria_label(tr("Refresh", "Actualiser"))
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(24.0))
                            .rounded(px(6.0))
                            .cursor_pointer()
                            .hover(move |s| s.bg(t.chrome_hover).text_color(t.fg))
                            .tooltip(|w, cx| inser_ui::primitives::tooltip(tr("Refresh", "Actualiser"), w, cx))
                            .on_click(refresh)
                            .child(spinning("files-spin", Lucide::RefreshCw, 12.0))
                            .into_any_element()
                    } else {
                        icon_button("refresh-files", Lucide::RefreshCw, tr("Refresh", "Actualiser"), false, refresh, cx)
                    }),
            )
            .when_some(root_error, |d, error| {
                let files = files.clone();
                let id = id.clone();
                d.child(
                    header_bar(cx)
                        .py(px(6.0))
                        .text_color(t.diag_error)
                        .child(div().id("files-root-error").role(gpui_kit::Role::Label).aria_label(error.clone()).min_w_0().flex_1().child(error))
                        .child(text_button("retry-root", tr("Retry", "Réessayer"), move |_, _, cx| files.update(cx, |f, cx| f.load_dir(&id, "", cx)).detach(), cx)),
                )
            })
            .children(tree)
            .when_some(state.preview.as_ref(), |d, preview| d.child(self.render_preview(preview, cx)))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_agents::harness::TaskDir;

    #[gpui_kit::test]
    fn dev_ins_248_les_deux_onglets_expliquent_la_liberation_sans_recherche(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        use inser_agents::compose::storage::{LocalStore, set_local_store};
        use inser_agents::persist::{Storage, set_storage};
        use inser_agents::store::ChangesSlot;
        let temp = tempfile::tempdir().unwrap();
        let id = "desk-tulipe";
        let (files, home) = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, Storage::dir(temp.path()));
            set_local_store(cx, LocalStore::dir(temp.path()));
            crate::init(cx);
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                s.connected = true;
                s.tasks.insert(id.into(), serde_json::from_value(serde_json::json!({
                    "taskId":id, "engine":"codex","repo":"/exemple","state":"closed"
                })).unwrap());
                s.changes.insert(id.into(), ChangesSlot::Released {
                    origin: "/exemple".into(), path: "/exemple.worktrees/kernel-desk-tulipe".into(), remade: true, managed: None,
                });
                s
            });
            AgentsStore::set_global(cx, store);
            let (f, _) = gpui_kit::open_window(Default::default(), cx, |w, cx| cx.new(|cx| FilesTab::new(id, w, cx))).unwrap();
            let (h, _) = gpui_kit::open_window(Default::default(), cx, |w, cx| cx.new(|cx| super::super::NewTab::new(id, w, cx))).unwrap();
            (f, h)
        });
        cx.run_until_parked();
        for window in [files, home] {
            cx.update_window(window, |_, w, cx| {
                w.render_frame(cx);
                let notice = inser_agents::review::actions::release::released_text(true);
                assert_eq!(w.find("copy-files-status").label(), Some(notice.as_str()));
                for button in ["home-tool-Terminal", "files-search", "refresh-files", "retry-root"] {
                    assert!(w.try_find(button).is_none());
                }
                assert!(TaskFiles::global(cx).read(cx).tasks.is_empty());
            }).unwrap();
        }
    }

    fn entry(path: &str, kind: DirEntryKind) -> DirEntry {
        DirEntry { name: path.rsplit('/').next().unwrap_or(path).into(), path: path.into(), kind, ignored: false }
    }

    fn ready(path: &str, entries: Vec<DirEntry>, truncated: bool) -> (String, Listing) {
        (path.into(), Listing::Ready { dir: TaskDir { path: path.into(), entries, truncated } })
    }

    #[test]
    fn arbre_deplie_avec_notes() {
        let mut listings: HashMap<String, Listing> = [ready("", vec![entry("src", DirEntryKind::Dir), entry("doc", DirEntryKind::Dir), entry("a.rs", DirEntryKind::File)], false)].into();
        let mut expanded = HashMap::new();
        // Replié : trois lignes.
        assert_eq!(tree_rows(&listings, &expanded).len(), 3);
        // Déplié, non lu : « Chargement… ».
        expanded.insert("src".to_string(), true);
        let rows = tree_rows(&listings, &expanded);
        assert_eq!(rows[1].item, TreeItem::Note { text: "Loading…".into(), error: false });
        assert_eq!(rows[1].depth, 1);
        // Lu, coupé : ses entrées et la note de coupe ; un dossier vide le dit.
        listings.extend([ready("src", vec![entry("src/main.rs", DirEntryKind::File)], true), ready("doc", vec![], false)]);
        expanded.insert("doc".to_string(), true);
        let rows = tree_rows(&listings, &expanded);
        let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["src", "src/main.rs", "src/\u{0}note", "doc", "doc/\u{0}note", "a.rs"]);
        assert_eq!(rows[4].item, TreeItem::Note { text: "Empty folder".into(), error: false });
        // Refus sans liste : l'erreur telle quelle.
        listings.insert("doc".into(), Listing::Error { error: "refusé".into(), dir: None });
        let rows = tree_rows(&listings, &expanded);
        assert_eq!(rows[4].item, TreeItem::Note { text: "refusé".into(), error: true });
    }

    #[test]
    fn relecture_en_fin_de_tour() {
        assert!(turn_ended(Some(TaskState::Running), Some(TaskState::Idle)));
        assert!(turn_ended(Some(TaskState::Starting), Some(TaskState::Failed)));
        assert!(!turn_ended(Some(TaskState::Idle), Some(TaskState::Idle)));
        assert!(!turn_ended(None, Some(TaskState::Idle)));
        assert!(!turn_ended(Some(TaskState::Running), Some(TaskState::Closed)));
    }

    #[test]
    fn derniere_ligne_vide_retiree() {
        assert_eq!(preview_text("a\nb\n"), "a\nb");
        assert_eq!(preview_text("a"), "a");
        assert_eq!(preview_text(""), "");
        assert_eq!(preview_text("\n"), "\n");
    }
}
