//! Menu et glisser interne depuis l'arbre. Une mention ne joint jamais le contenu du fichier.
use std::cell::OnceCell;

use gpui_kit::{AnyWindowHandle, App, ClipboardItem, Pixels, Point, WeakEntity};
use inser_agents::compose::drafts::DraftsStore;
use inser_agents::review::tabs::{ReviewTab, ReviewTabs, active_tab};
use inser_agents::toasts::{ToastOptions, Tone, toast};

use super::*;
use crate::thread::mentions::paths::{mentionable, path_mention};
use crate::widgets::menu::{MenuAlign, MenuItem, MenuKey, MenuPopup, MenuSide, MenuState, step_index};

pub(super) struct MentionMenu {
    entry: DirEntry,
    at: Point<Pixels>,
    state: MenuState,
    edit: u64,
    _blur: Subscription,
}

/// Interne à la fenêtre. Aucune charge de glisser système, ni chemin du poste.
pub(crate) struct DraggedPath {
    source: WeakEntity<FilesTab>,
    entry: DirEntry,
    start: OnceCell<PathStart>,
}

struct PathStart {
    window: AnyWindowHandle,
    drafts: Entity<DraftsStore>,
    edit: u64,
}

struct PathGhost {
    source: AnyWindowHandle,
    label: Option<(String, PathScope)>,
    grab: Point<Pixels>,
}

impl Render for PathGhost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some((label, _)) = self.label.as_ref().filter(|(_, scope)| self.source == window.window_handle() && scope.valid(cx)) else {
            return gpui_kit::Empty.into_any_element();
        };
        let t = *cx.tokens();
        let room = window.viewport_size();
        let pointer = window.mouse_position();
        let x = px(12.).min(room.width - pointer.x - px(256.)).max(-pointer.x);
        let y = if room.height - pointer.y < px(48.) { px(-38.) } else { px(14.) };
        div().id("file-mention-ghost").relative().left(self.grab.x + x).top(self.grab.y + y)
            .max_w(px(256.)).truncate().px(px(8.)).py(px(4.)).rounded_md()
            .bg(t.raised).border_1().border_color(t.hairline)
            .text_size(typography::scaled(size::CONTROL, cx)).text_color(t.fg)
            .child(label.clone()).test_support().into_any_element()
    }
}

impl DraggedPath {
    fn begin(&self, grab: Point<Pixels>, window: &mut Window, cx: &mut App) -> Entity<PathGhost> {
        let source = window.window_handle();
        // Le brouillon a pu changer depuis le dernier rendu de l'arbre.
        let label = self.source.update(cx, |tab, cx| {
            let drafts = DraftsStore::global(cx);
            if !drafts.read(cx).loaded || !tab.current_entry(&self.entry, cx) {
                return None;
            }
            let edit = drafts.read(cx).edit_revision(&tab.task_id);
            self.start.set(PathStart { window: source, drafts, edit }).ok()?;
            Some((self.entry.name.clone(), tab.source.clone()?))
        }).ok().flatten();
        cx.new(|_| PathGhost { source, label, grab })
    }

    pub(crate) fn valid(&self, task: &str, window: &Window, cx: &mut App) -> bool {
        let Some(start) = self.start.get() else { return false };
        start.window == window.window_handle()
            && start.drafts == DraftsStore::global(cx)
            && start.drafts.read(cx).loaded
            && start.drafts.read(cx).edit_revision(task) == start.edit
            && self.source.update(cx, |tab, cx| tab.task_id.as_ref() == task && tab.current_entry(&self.entry, cx)).unwrap_or(false)
    }

    pub(crate) fn link(&self) -> Option<String> {
        path_mention(&self.entry.path)
    }
}

impl FilesTab {
    pub(super) fn draggable_path<E: StatefulInteractiveElement>(&self, row: E, entry: &DirEntry, cx: &Context<Self>) -> E {
        if self.source.is_none() || !mentionable(entry) {
            return row;
        }
        let path = DraggedPath { source: cx.weak_entity(), entry: entry.clone(), start: OnceCell::new() };
        row.on_drag(path, DraggedPath::begin)
    }

    pub(super) fn active_files(&self, cx: &mut App) -> bool {
        self.source.as_ref().is_some_and(|s| s.valid(cx))
            && AgentsStore::try_global(cx).as_ref() == Some(&self.store)
            && TaskFiles::global(cx) == self.files
            && matches!(active_tab(&ReviewTabs::global(cx).read(cx).tabs(&self.task_id)), ReviewTab::Files)
    }

    fn current_entry(&self, entry: &DirEntry, cx: &mut App) -> bool {
        if !mentionable(entry) || !self.active_files(cx) {
            return false;
        }
        let files = self.files.read(cx).files_of(&self.task_id);
        // Une relecture du parent peut laisser temporairement ses anciennes sous-listes en cache.
        let mut path = entry.path.as_str();
        loop {
            let parent = path.rsplit_once('/').map_or("", |(dir, _)| dir);
            let Some(Listing::Ready { dir }) = files.listings.get(parent) else { return false };
            if dir.path != parent {
                return false;
            }
            let Some(found) = dir.entries.iter().find(|e| e.path == path) else { return false };
            if path == entry.path {
                if found != entry {
                    return false;
                }
            } else if found.kind != DirEntryKind::Dir || !mentionable(found) || files.expanded.get(path) != Some(&true) {
                return false;
            }
            if parent.is_empty() {
                return true;
            }
            path = parent;
        }
    }

    pub(super) fn open_mention(&mut self, entry: &DirEntry, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        if !self.current_entry(entry, cx) {
            return;
        }
        cx.stop_propagation();
        window.prevent_default();
        self.focused = Some(entry.path.clone());
        window.focus(&self.tree_focus, cx);
        let mut state = MenuState::new(cx);
        state.open(Some(0), window, cx);
        let blur = cx.on_blur(&state.focus, window, |this, _, cx| {
            this.menu = None;
            cx.notify();
        });
        let edit = DraftsStore::global(cx).read(cx).edit_revision(&self.task_id);
        self.menu = Some(MentionMenu { state, entry: entry.clone(), at, edit, _blur: blur });
        cx.notify();
    }

    fn finish_mention(&mut self, choice: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut menu) = self.menu.take() else { return };
        menu.state.close(None, window, cx);
        cx.notify();
        let Some(choice) = choice else { return };
        let drafts = DraftsStore::global(cx);
        let task = self.task_id.as_ref();
        if !self.current_entry(&menu.entry, cx) || (choice == 0 && (!drafts.read(cx).loaded || drafts.read(cx).edit_revision(task) != menu.edit)) {
            toast(cx, tr("The session or draft changed. Select the path again.", "La session ou le brouillon a changé. Sélectionne à nouveau le chemin."), Tone::Info, ToastOptions::default());
            return;
        }
        let Some(link) = path_mention(&menu.entry.path) else { return };
        if choice != 0 {
            let text = match choice {
                1 => link,
                2 => menu.entry.path,
                _ => return,
            };
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            return;
        }
        drafts.update(cx, |d, cx| {
            let mut draft = d.draft(task);
            if !draft.text.is_empty() && !draft.text.ends_with(char::is_whitespace) {
                draft.text.push(' ');
            }
            draft.text.push_str(&link);
            draft.text.push(' ');
            let end = draft.text.len();
            d.set_draft(task, draft, cx);
            d.remember_selection(task, self.store.read(cx).epoch, end..end, false);
        });
    }

    pub(super) fn mention_popup(&self, cx: &mut Context<Self>) -> Option<gpui_kit::Div> {
        let menu = self.menu.as_ref()?;
        let (keys, close) = (cx.weak_entity(), cx.weak_entity());
        let items = [
            ("file-mention-add", tr("Add to message", "Ajouter au message")),
            ("file-mention-copy", tr("Copy mention", "Copier la mention")),
            ("file-mention-copy-path", tr("Copy relative path", "Copier le chemin relatif")),
        ];
        let popup = MenuPopup::localized("file-mention-menu", "Path mention", "Mention du chemin")
            .side(MenuSide::Bottom)
            .align(MenuAlign::Start)
            .width(typography::scaled(214.0, cx))
            .track_focus(&menu.state.focus)
            .active_index(menu.state.active)
            .on_close(move |w, cx| {
                let _ = close.update(cx, |this, cx| this.finish_mention(None, w, cx));
            })
            .on_key(move |key, w, cx| {
                let _ = keys.update(cx, |this, cx| {
                    let Some(menu) = this.menu.as_mut() else { return };
                    match key {
                        MenuKey::Step(step) => {
                            menu.state.active = step_index(&[true; 3], menu.state.active, step);
                            cx.notify();
                        }
                        MenuKey::Close => this.finish_mention(None, w, cx),
                        MenuKey::Activate => {
                            let active = menu.state.active;
                            this.finish_mention(active, w, cx);
                        }
                    }
                });
            })
            .child(div().occlude().flex().flex_col().children(items.into_iter().enumerate().map(|(index, (id, name))| {
                MenuItem::new(id)
                    .name(name)
                    .active(menu.state.active == Some(index))
                    .child(div().min_w_0().flex_1().truncate().child(name))
                    .on_select(cx.listener(move |this, _, w, cx| this.finish_mention(Some(index), w, cx)))
            })));
        let position = menu.at - self.tree_scroll.bounds().origin - self.tree_scroll.offset();
        Some(div().absolute().size_0().left(position.x).top(position.y).child(popup))
    }
}
