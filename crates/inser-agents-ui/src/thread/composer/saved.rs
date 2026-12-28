//! Mise de côté locale du brouillon d’un fil existant.

use super::*;
use inser_agents::compose::drafts::saved::{DraftAction, DraftStamp, SavedDraft, SavedDrafts, SavedPiece, SavedPreview};
use crate::thread::queue_tray::th_icon_button;
use std::collections::{HashMap, HashSet};

enum Preview {
    Short,
    Loading,
    Ready(SavedPreview),
    Unreadable,
}

struct Selected {
    id: u64,
    action: DraftAction,
    stamp: DraftStamp,
    preview: Preview,
    _reading: Option<Task<()>>,
}

#[derive(Default)]
struct Rows {
    pending: HashSet<u64>,
    previews: HashMap<u64, SavedPreview>,
    scroll: gpui_kit::ScrollHandle,
    reading: Option<Task<()>>,
}

#[derive(Default)]
pub(super) struct SavedMenu {
    scope: Option<DraftScope>,
    version: u64,
    entries: Option<Result<Rc<SavedDrafts>, String>>,
    pub(super) open: bool,
    confirm: Option<Selected>,
    rows: Option<Rows>,
}

fn number(i: usize, total: usize) -> String {
    let n = i + 1;
    tr_format!("Draft {n} of {total}", "Brouillon n° {n} sur {total}")
}

fn description(e: &SavedDraft, preview: Option<&SavedPreview>) -> String {
    let mut parts = Vec::new();
    if preview.is_none() { parts.push(e.preview.clone()); }
    if e.goal { parts.push(tr("Goal", "Objectif").into()); }
    let pieces = e.cards + e.files;
    if pieces == 1 { parts.push(tr("1 attachment", "1 pièce jointe").into()); }
    if pieces > 1 { parts.push(tr_format!("{pieces} attachments", "{pieces} pièces jointes")); }
    if let Some(body) = preview {
        parts.push(match &body.last {
            Some(end) => format!("{} … {end}", body.first),
            None => body.first.clone(),
        });
        if let Some(piece) = body.details.iter().find_map(|piece| match piece {
            SavedPiece::Comment(text) if !text.is_empty() => Some((tr("Comment", "Remarque"), text)),
            SavedPiece::Reference(text) if !text.is_empty() => Some((tr("Reference", "Référence"), text)),
            _ => None,
        }) {
            parts.push(format!("{} · {}", piece.0, piece.1));
        }
    }
    parts.into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ")
}

fn details(e: &SavedDraft, preview: &Preview) -> Vec<String> {
    let body = match preview {
        Preview::Short => return vec![description(e, None)],
        Preview::Loading => return vec![tr("Reading the draft…", "Lecture du brouillon…").into()],
        Preview::Unreadable => return vec![tr("Can’t read this draft. Check local storage.", "Lecture impossible. Vérifie le stockage local.").into()],
        Preview::Ready(body) => body,
    };
    let mut lines = Vec::new();
    if e.goal { lines.push(tr("Goal", "Objectif").into()); }
    if !body.first.is_empty() { lines.push(body.first.clone()); }
    if let Some(end) = body.last.as_ref() {
        let n = body.characters;
        lines.push(tr_format!("… {end} · {n} characters", "… {end} · {n} caractères"));
    }
    for piece in &body.details {
        let (kind, text) = match piece {
            SavedPiece::Comment(text) => (tr("Comment", "Remarque"), text.as_str()),
            SavedPiece::Reference(text) => (tr("Reference", "Référence"), text.as_str()),
            SavedPiece::File(name) => (tr("File", "Fichier"), name.as_str()),
            SavedPiece::Excerpt => (tr("Excerpt", "Extrait"), ""),
        };
        lines.push(if text.is_empty() { kind.into() } else { format!("{kind} · {text}") });
    }
    let more = (e.cards + e.files).saturating_sub(body.details.len());
    if more > 0 { lines.push(tr_format!("+ {more} more", "+ {more} en plus")); }
    lines
}

impl Composer {
    fn sync_saved(&mut self, cx: &mut Context<Self>) {
        let scope = AgentsStore::global(cx).read(cx).saved_draft_scope(&self.task_id);
        let version = self.drafts.read(cx).saved_version();
        let menu = &mut self.saved;
        if menu.scope != scope {
            *menu = SavedMenu { scope, ..Default::default() };
        }
        if menu.version != version || menu.entries.is_none() {
            menu.confirm = None;
            menu.rows = None;
            menu.version = version;
            menu.entries = menu.scope.as_ref().map(|scope| SavedDrafts::read(scope, cx).map(Rc::new));
        }
    }

    pub(super) fn dismiss_saved(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.saved.open { return false }
        self.saved.open = false;
        self.saved.confirm = None;
        self.saved.rows = None;
        cx.notify();
        true
    }

    fn unavailable(&self, cx: &mut App) {
        toast(cx, tr("Wait for the session and draft to be ready, then try again.",
            "Attends que la session et le brouillon soient prêts, puis réessaie."), Tone::Info, ToastOptions::default());
    }

    fn same_list(&self, list: &Rc<SavedDrafts>) -> bool {
        self.saved.open && matches!(&self.saved.entries, Some(Ok(seen)) if Rc::ptr_eq(list, seen))
    }

    fn still_current(&mut self, list: &Rc<SavedDrafts>, cx: &mut Context<Self>) -> bool {
        if !self.same_list(list) { return false }
        if self.saved.version == self.drafts.read(cx).saved_version() && list.current(cx) { return true }
        self.saved.entries = None;
        self.saved.rows = None;
        self.saved.confirm = None;
        cx.notify();
        false
    }

    /// Un seul corps en lecture hors du fil de rendu, même si plusieurs
    /// lignes ont des pièces lourdes. Reprendre sur les lignes encore visibles.
    fn read_next_row(&mut self, list: &Rc<SavedDrafts>, cx: &mut Context<Self>) {
        if !self.same_list(list) || self.saved.confirm.is_some() { return }
        let Some(rows) = self.saved.rows.as_mut() else { return };
        if rows.reading.is_some() { return }
        let visible = rows.scroll.top_item()..=rows.scroll.bottom_item();
        let Some(id) = list.entries.get(visible).into_iter().flatten()
            .find(|e| rows.pending.contains(&e.id)).map(|e| e.id) else { return };
        let read = list.preview(id, cx);
        let list = list.clone();
        rows.reading = Some(cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |c, cx| {
                if !c.still_current(&list, cx) { return }
                let Some(rows) = c.saved.rows.as_mut() else { return };
                rows.reading = None;
                rows.pending.remove(&id);
                if let Some(preview) = result { rows.previews.insert(id, preview); }
                c.read_next_row(&list, cx);
                cx.notify();
            });
        }));
    }

    /// La liaison globale de l’éditeur donne aussi ⌘S à ce champ. Le menu
    /// Fichier et les raccourcis personnalisés suivent la même action.
    pub(super) fn save_input(&mut self, _: &inser_ui::actions::Save, w: &mut Window, cx: &mut Context<Self>) {
        if !self.input.focus_handle(cx).is_focused(w) { cx.propagate(); return }
        self.sync_saved(cx);
        let Some(list) = self.saved.entries.clone() else { return self.unavailable(cx) };
        match list {
            Err(error) => {
                self.saved.entries = None;
                toast(cx, &error, Tone::Info, ToastOptions::default());
            }
            Ok(list) if !list.entries.is_empty() && !self.drafts.read(cx).has_draft(&self.task_id) => {
                self.saved.open = true;
                cx.notify();
            }
            Ok(list) => {
                let stamp = self.drafts.read(cx).draft_stamp(&self.task_id);
                self.apply_saved(&list, stamp, DraftAction::Save, w, cx);
            }
        }
    }

    fn select_saved(
        &mut self, list: &Rc<SavedDrafts>, stamp: DraftStamp, action: DraftAction, inspect: bool, w: &mut Window, cx: &mut Context<Self>,
    ) {
        let id = match action {
            DraftAction::Restore { id, .. } | DraftAction::Remove(id) => id,
            DraftAction::Save => return,
        };
        let Some(entry) = list.entries.iter().find(|e| e.id == id) else { return };
        let short = entry.cards == 0 && entry.files == 0 && !entry.goal && !entry.preview.is_empty()
            && entry.preview.chars().count() <= 24
            && !list.entries.iter().any(|other| other.id != id && other.preview == entry.preview);
        if !inspect && short && matches!(action, DraftAction::Restore { swap: false, .. }) {
            return self.apply_saved(list, stamp, action, w, cx);
        }
        if let Some(rows) = &mut self.saved.rows { rows.reading = None; }
        let mut selected = Selected { id, action, stamp, preview: Preview::Short, _reading: None };
        if inspect || !short {
            let read = list.preview(id, cx);
            let list = list.clone();
            selected.preview = Preview::Loading;
            selected._reading = Some(cx.spawn(async move |this, cx| {
                let result = read.await;
                let _ = this.update(cx, |c, cx| {
                    if !c.still_current(&list, cx) { return }
                    if let Some(s) = c.saved.confirm.as_mut().filter(|s| s.id == id) {
                        s.preview = result.map_or(Preview::Unreadable, Preview::Ready);
                        cx.notify();
                    }
                });
            }));
        }
        self.saved.confirm = Some(selected);
        cx.notify();
    }

    fn apply_saved(&mut self, seen: &SavedDrafts, stamp: DraftStamp, action: DraftAction, w: &mut Window, cx: &mut Context<Self>) {
        let field = self.input.read(cx);
        if self.syncing || self.asking || self.asked.is_some() || self.defining.is_some() || self.reviewing_relay()
            || self.busy(cx) || self.reading.is_some() || self.editing.is_some() || self.capture_was_open
            || self.attach.read(cx).reading() || !field.is_editable() || field.is_composing()
            || field.text() != self.drafts.read(cx).drafts.get(&self.task_id).map_or("", |d| d.text.as_str())
            || self.epoch != AgentsStore::global(cx).read(cx).epoch
        {
            self.unavailable(cx);
            return;
        }
        self.saved.confirm = None;
        self.saved.entries = None;
        self.saved.rows = None;
        match self.drafts.update(cx, |d, cx| d.change_saved_drafts(seen, stamp, action, cx)) {
            Err(error) => { toast(cx, &error, Tone::Info, ToastOptions::default()); }
            Ok(()) => {
                self.saved.open = matches!(action, DraftAction::Remove(_)) && seen.entries.len() > 1;
                self.clear_queue_selection(cx);
                self.refusal = None;
                self.notes_refusal = None;
                if matches!(action, DraftAction::Restore { .. }) {
                    ExcerptInbox::global(cx).update(cx, |i, cx| i.check_sources(&self.task_id, cx));
                    QuoteDesk::global(cx).update(cx, |d, cx| d.refresh_checks(&self.task_id, cx));
                }
                self.focus(w, cx);
            }
        }
        cx.notify();
    }

    pub(super) fn saved_controls(
        &mut self, th: &ThreadTheme, cx: &mut Context<Self>,
    ) -> (Option<gpui_kit::AnyElement>, Option<gpui_kit::AnyElement>) {
        self.sync_saved(cx);
        let Some(data) = self.saved.entries.clone() else { return (None, None) };
        let occupied = self.drafts.read(cx).has_draft(&self.task_id);
        let stamp = self.drafts.read(cx).draft_stamp(&self.task_id);
        let count = data.as_ref().map_or(0, |list| list.entries.len());
        if data.is_ok() && !occupied && count == 0 {
            self.saved.open = false;
            self.saved.confirm = None;
            return (None, None);
        }
        let shortcut = inser_ui::keys::label("Ctrl+S");
        let title = tr_format!("Saved drafts ({count}) · Save draft ({shortcut})", "Brouillons mis de côté ({count}) · Mettre de côté ({shortcut})");
        let fg = th.foreground;
        let hover = th.accent;
        let ring = th.ring;
        let button = subchip("composer-saved", th)
            .role(gpui_kit::Role::Button).aria_label(title.clone()).tab_index(0).test_support()
            .text_color(th.muted_fg).text_size(th.text(size::XS)).cursor_pointer()
            .focus_visible(move |d| d.shadow(vec![inser_ui::primitives::focus_ring(ring)]))
            .hover(move |d| d.bg(hover).text_color(fg))
            .tooltip(move |w, cx| inser_ui::primitives::tooltip(title.clone(), w, cx))
            .child(Icon::new(Lucide::Files).with_size(th.rem(0.875)))
            .when(count > 0, |d| d.child(count.to_string()))
            .on_click(cx.listener(|c, _, _, cx| {
                c.saved.open = !c.saved.open;
                c.saved.confirm = None;
                c.saved.rows = None;
                c.saved.entries = None;
                cx.notify();
            })).into_any_element();
        if !self.saved.open { return (Some(button), None) }
        let panel = div().id("saved-drafts").min_w_0().flex_none().flex().flex_col().gap(px(4.))
            .mt(px(4.)).mb(px(6.)).p(px(8.)).rounded(px(9.)).bg(th.background).border_1().border_color(th.composer_outline)
            .text_color(th.foreground).th_role(typography::BUTTON_SM, th);
        let list = match data {
            Ok(list) => list,
            Err(error) => return (Some(button), Some(panel.child(error).into_any_element())),
        };
        let selected = self.saved.confirm.as_ref().and_then(|s| list.entries.iter().enumerate()
            .find(|(_, e)| e.id == s.id).map(|(i,e)| (s, number(i, count),e)));
        let title = selected.as_ref().map(|(_, title, _)| title.clone())
            .unwrap_or_else(|| tr("Saved drafts", "Brouillons mis de côté").into());
        let header = div().flex().items_center().min_w_0().gap(px(4.))
            .child(div().min_w_0().flex_1().truncate().child(title))
            .when(occupied && selected.is_none(), |d| {
                let saved = list.clone();
                d.child(th_text_button("saved-draft-add", tr("Save draft", "Mettre de côté"), true, th)
                    .tab_index(0).test_support()
                    .on_click(cx.listener(move |c, _, w, cx| c.apply_saved(&saved, stamp, DraftAction::Save, w, cx))))
            })
            .child(th_icon_button("saved-draft-close", Lucide::X, tr("Close", "Fermer"), th)
                .tab_index(0).test_support().on_click(cx.listener(|c, _, w, cx| { c.dismiss_saved(cx); c.focus(w, cx); })));
        let panel = panel.child(header);
        if let Some((s, title, entry)) = selected {
            let (action, seen) = (s.action, s.stamp);
            let (id, question, label) = match action {
                DraftAction::Remove(_) => ("saved-draft-delete", tr("Delete this saved draft?", "Supprimer ce brouillon ?"), tr("Delete", "Supprimer")),
                DraftAction::Restore { swap:true, .. } => ("saved-draft-swap", tr("Save the current draft first?", "Mettre le brouillon actuel de côté ?"),
                    tr("Save and restore", "Garder et reprendre")),
                _ => ("saved-draft-take", "", tr("Restore", "Reprendre")),
            };
            let ready = matches!(s.preview, Preview::Ready(_) | Preview::Short)
                || matches!(s.preview, Preview::Unreadable) && matches!(action, DraftAction::Remove(_));
            let lines = details(entry, &s.preview);
            let detail = div().id("saved-draft-detail").role(gpui_kit::Role::Group).test_support()
                .aria_label(format!("{title} · {}", lines.join(" · ")))
                .min_w_0().max_h(th.rem(6.)).overflow_y_scroll().text_color(th.muted_fg)
                .children(lines.into_iter().map(|line| div().min_w_0().whitespace_normal().child(line)));
            let panel = panel.child(detail)
                .when(!question.is_empty(), |d| d.child(question))
                .child(div().flex().flex_wrap().items_center().gap(px(4.))
                    .when(ready, |d| d.child(th_text_button(id, label, true, th)
                        .aria_label(format!("{label} · {title}")).tab_index(0).test_support()
                        .on_click(cx.listener(move |c, _, w, cx| c.apply_saved(&list, seen, action, w, cx)))))
                    .child(th_text_button("saved-draft-cancel", tr("Cancel", "Annuler"), false, th).tab_index(0).test_support()
                        .on_click(cx.listener(|c, _, _, cx| { c.saved.confirm = None; cx.notify(); }))));
            return (Some(button), Some(panel.into_any_element()));
        }
        let cache = self.saved.rows.get_or_insert_with(|| Rows { pending: list.similar_rows(), ..Rows::default() });
        let mut rows = div()
            .when(!cache.pending.is_empty() && cache.reading.is_none(), |d| {
                let this = cx.weak_entity();
                let list = list.clone();
                d.on_children_prepainted(move |_, _, cx| {
                    let _ = this.update(cx, |c, cx| c.read_next_row(&list, cx));
                })
            })
            .id("saved-draft-list").max_h(th.rem(8.)).track_scroll(&cache.scroll).overflow_y_scroll();
        for (i, entry) in list.entries.iter().enumerate() {
            let id = entry.id;
            let preview = cache.previews.get(&id);
            let name = description(entry, preview);
            let label = format!("{} · {name}", number(i, count));
            let action = DraftAction::Restore { id, swap: occupied };
            let saved = list.clone();
            let show = div().id(SharedString::from(format!("saved-draft-preview-{i}")))
                .role(gpui_kit::Role::Button).aria_label(tr_format!("Preview · {label}", "Aperçu · {label}"))
                .tab_index(0).test_support().min_w_0().flex_1().flex().items_center().gap(px(6.)).cursor_pointer()
                .focus_visible(move |d| d.shadow(vec![inser_ui::primitives::focus_ring(ring)]))
                .hover(move |d| d.bg(hover))
                .child(div().flex_none().text_color(th.muted_fg).child(format!("{}.", i+1)))
                .child(div().min_w_0().truncate().when(preview.is_some(), |d| d.text_ellipsis_start()).child(name))
                .on_click(cx.listener(move |c, _, w, cx| c.select_saved(&saved, stamp, action, true, w, cx)));
            let saved = list.clone();
            let restore = th_text_button(SharedString::from(format!("saved-draft-restore-{i}")), tr("Restore", "Reprendre"), false, th)
                .aria_label(tr_format!("Restore · {label}", "Reprendre · {label}"))
                .tab_index(0).test_support()
                .on_click(cx.listener(move |c, _, w, cx| c.select_saved(&saved, stamp, action, false, w, cx)));
            let saved = list.clone();
            let remove = th_icon_button(SharedString::from(format!("saved-draft-remove-{i}")), Lucide::X,
                tr_format!("Delete · {label}", "Supprimer · {label}"), th)
                .tab_index(0).test_support().on_click(cx.listener(move |c, _, w, cx|
                    c.select_saved(&saved, stamp, DraftAction::Remove(id), false, w, cx)));
            rows = rows.child(div().flex().items_center().gap(px(4.)).min_w_0().child(show).child(restore).child(remove));
        }
        (Some(button), Some(panel.child(rows).into_any_element()))
    }
}
