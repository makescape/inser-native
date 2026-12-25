//! Tampons des fichiers ouverts (editor/buffers.ts) : un document par fichier, une vue
//! (`EditorState`) par groupe qui l'affiche. Chaque vue garde son historique, sa sélection
//! et son défilement ; les modifications sont recopiées d'une vue à l'autre.
//!
//! Le LSP (crochet `buffer_opened`) est attaché à chaque vue ; `buffer_closed` part à la
//! fermeture de la dernière.

use std::collections::BTreeMap;

use gpui_kit::component::input::{EditorState, InputEditsEvent, Position, RopeExt as _, TabSize};
use gpui_kit::{AppContext, Context, Entity, Subscription, Window};
use inser_ui::hooks::Hooks;
use inser_ui::workspace::FileKey;

use super::{EditorStore, StoreEvent};
use crate::model::{Cursor, GroupId, TabKey, ViewOp};

pub struct Buffer {
    /// Vues par groupe ; créées au premier affichage du fichier dans le groupe.
    pub views: BTreeMap<GroupId, Entity<EditorState>>,
    /// Texte tant qu'aucune vue n'existe (lu sur le disque, ou gardé à la fermeture de la
    /// dernière vue d'un fichier encore ouvert ailleurs).
    pub text: String,
    /// Curseur gardé avec `text`.
    pub cursor: Option<Cursor>,
    /// Vue à laquelle le LSP est attaché.
    pub primary: Option<GroupId>,
    /// Abonnements de chaque vue, par entité (une vue garde les siens quand elle change
    /// de groupe).
    subscriptions: BTreeMap<gpui_kit::EntityId, Vec<Subscription>>,
}

impl Buffer {
    /// Groupe qui affiche la vue `id`.
    fn group_of(&self, id: gpui_kit::EntityId) -> Option<GroupId> {
        self.views.iter().find(|(_, v)| v.entity_id() == id).map(|(g, _)| *g)
    }
}

impl Buffer {
    pub fn new(text: String) -> Self {
        Self { views: BTreeMap::new(), text, cursor: None, primary: None, subscriptions: BTreeMap::new() }
    }
}

/// Curseur d'une vue, à partir de 1.
pub fn cursor_of(view: &Entity<EditorState>, cx: &gpui_kit::App) -> Cursor {
    let p = view.read(cx).cursor_position();
    Cursor { line: p.line + 1, col: p.character + 1 }
}

/// Indentation d'un fichier : les Makefile imposent la tabulation (AC-1.4, makefile.ts),
/// les autres suivent les réglages.
pub fn tab_size_for(path: &str, settings: &inser_ui::settings::Settings) -> TabSize {
    let make = crate::languages::grammar_of(path) == "make";
    TabSize { tab_size: settings.tab_size as usize, hard_tabs: make || !settings.insert_spaces }
}

/// Plage modifiée entre deux textes (préfixe et suffixe communs retirés, aux limites de
/// caractères) : `(début, fin dans l'ancien, fin dans le nouveau)`, `None` s'ils sont égaux.
pub fn changed_range(current: &str, next: &str) -> Option<(usize, usize, usize)> {
    if current == next {
        return None;
    }
    let mut start = current.bytes().zip(next.bytes()).take_while(|(a, b)| a == b).count();
    while !current.is_char_boundary(start) || !next.is_char_boundary(start) {
        start -= 1;
    }
    let (mut end_cur, mut end_next) = (current.len(), next.len());
    while end_cur > start && end_next > start && current.as_bytes()[end_cur - 1] == next.as_bytes()[end_next - 1] {
        end_cur -= 1;
        end_next -= 1;
    }
    while !current.is_char_boundary(end_cur) || !next.is_char_boundary(end_next) {
        end_cur += 1;
        end_next += 1;
    }
    Some((start, end_cur, end_next))
}

/// Nouvelle position d'un décalage après le remplacement de `start..old_end` par un
/// texte qui finit à `new_end`.
pub fn shift_offset(offset: usize, start: usize, old_end: usize, new_end: usize) -> usize {
    if offset <= start {
        offset
    } else if offset >= old_end {
        (offset + new_end).saturating_sub(old_end)
    } else {
        new_end
    }
}

impl EditorStore {
    /// La vue du fichier `file` dans le groupe `group`, créée au besoin (texte du
    /// document, langage, LSP).
    pub fn ensure_view(
        &mut self,
        group: GroupId,
        file: &FileKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<EditorState>> {
        let buffer = self.buffers.get(file)?;
        if let Some(v) = buffer.views.get(&group) {
            return Some(v.clone());
        }
        let text = match buffer.views.values().next() {
            Some(v) => v.read(cx).value().to_string(),
            None => buffer.text.clone(),
        };
        let start = buffer.views.values().next().map(|v| cursor_of(v, cx)).or(buffer.cursor);
        let grammar = crate::languages::grammar_of(&file.path);
        let settings = inser_ui::settings::SettingsHandle::current(cx);
        let view = cx.new(|cx| {
            EditorState::new(window, cx)
                .language(grammar)
                .line_number(settings.line_numbers)
                .indent_guides(true)
                .folding(true)
                .tab_size(tab_size_for(&file.path, &settings))
                .soft_wrap(settings.word_wrap)
                .default_value(text)
        });
        let edits = cx.subscribe_in(&view, window, {
            let file = file.clone();
            move |this: &mut EditorStore, view, ev: &InputEditsEvent, window, cx| {
                this.on_view_edited(&file, view, ev, window, cx);
            }
        });
        let observe = cx.observe(&view, {
            let file = file.clone();
            move |this: &mut EditorStore, view, cx| {
                let group = this.buffers.get(&file).and_then(|b| b.group_of(view.entity_id()));
                // La barre d'état suit le curseur de la vue active du groupe actif.
                if group == Some(this.g.active) && this.g.active_tab() == Some(&TabKey::File(file.clone())) {
                    let c = cursor_of(&view, cx);
                    if c != this.cursor {
                        this.cursor = c;
                        cx.notify();
                    }
                }
            }
        });
        let buffer = self.buffers.get_mut(file)?;
        buffer.views.insert(group, view.clone());
        buffer.subscriptions.insert(view.entity_id(), vec![edits, observe]);
        if let Some(c) = start.filter(|_| !self.reveals.contains_key(&(group, file.clone()))) {
            self.reveals.insert((group, file.clone()), c);
        }
        // Chaque vue est attachée au LSP (complétion, survol, diagnostics dans chaque
        // groupe, AC-4.3) ; le LSP synchronise le document depuis l'une d'elles.
        if buffer.primary.is_none() {
            buffer.primary = Some(group);
        }
        Hooks::buffer_opened(&view, file, window, cx);
        Some(view)
    }

    /// Une frappe dans une vue : l'onglet devient modifié, les autres vues suivent.
    fn on_view_edited(
        &mut self,
        file: &FileKey,
        source: &Entity<EditorState>,
        ev: &InputEditsEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = TabKey::File(file.clone());
        let Some(buffer) = self.buffers.get(file) else { return };
        let others: Vec<Entity<EditorState>> =
            buffer.views.values().filter(|v| v.entity_id() != source.entity_id()).cloned().collect();
        let text = source.read(cx).text().clone();
        // Écho : la recopie d'une autre vue revient de la vue qui l'a reçue.
        let echo = !others.is_empty() && others.iter().all(|v| *v.read(cx).text() == text);
        // Rechargement depuis le disque (onglet propre, texte du disque) : l'onglet reste
        // propre et l'étape n'est pas annulable.
        let clean = self.g.files.get(&key).is_some_and(|t| !t.dirty);
        let external = clean && self.disk_text.get(file).is_some_and(|d| text == d.as_str());
        crate::views::code_editor::record_edits(file, source.entity_id(), ev, echo, external, cx);
        for view in others {
            // Copie déjà appliquée (écho d'une recopie) : rien à faire.
            if *view.read(cx).text() == text {
                continue;
            }
            view.update(cx, |state, cx| {
                let selected = state.selected_range();
                let reversed = state.is_selection_reversed();
                let scroll = state.scroll_offset();
                let mut sel = selected.clone();
                for (edit, after) in ev.edits() {
                    let (start, old_end, new_end) = (edit.start_byte, edit.old_end_byte, edit.new_end_byte);
                    let inserted = after.slice(start..new_end).to_string();
                    state.set_selected_range(start..old_end, cx);
                    state.replace(inserted, window, cx);
                    sel = shift_offset(sel.start, start, old_end, new_end)..shift_offset(sel.end, start, old_end, new_end);
                }
                state.set_selected_range_with_direction(sel, reversed, cx);
                state.set_scroll_offset(scroll, cx);
            });
        }
        if !external
            && let Some(tab) = self.g.files.get_mut(&key)
            && !tab.dirty
        {
            tab.dirty = true;
            cx.notify();
        }
        cx.emit(StoreEvent::DocChanged(file.clone()));
    }

    /// Texte courant d'un document ouvert.
    pub fn buffer_text(&self, file: &FileKey, cx: &gpui_kit::App) -> Option<String> {
        let b = self.buffers.get(file)?;
        Some(match b.views.values().next() {
            Some(v) => v.read(cx).value().to_string(),
            None => b.text.clone(),
        })
    }

    /// Texte et curseur de la vue d'un groupe (ou du document).
    pub(crate) fn buffer_snapshot(&self, key: &TabKey, group: GroupId, cx: &gpui_kit::App) -> Option<(String, Cursor)> {
        let TabKey::File(file) = key else { return None };
        let b = self.buffers.get(file)?;
        let view = b.views.get(&group).or_else(|| b.views.values().next());
        Some(match view {
            Some(v) => (v.read(cx).value().to_string(), cursor_of(v, cx)),
            None => (b.text.clone(), b.cursor.unwrap_or(Cursor { line: 1, col: 1 })),
        })
    }

    /// Curseur de la vue d'un groupe, s'il est connu.
    pub(crate) fn view_cursor(&self, key: &TabKey, group: GroupId, cx: &gpui_kit::App) -> Option<Cursor> {
        let TabKey::File(file) = key else { return None };
        let b = self.buffers.get(file)?;
        match b.views.get(&group) {
            Some(v) => Some(cursor_of(v, cx)),
            None => self.reveals.get(&(group, file.clone())).copied().or(b.cursor),
        }
    }

    /// Remplace le texte du document (rechargement depuis le disque, modifications
    /// reportées) par une seule modification, la plus petite (buffers.ts `replaceDoc`) :
    /// curseur, sélection et défilement de chaque vue sont gardés. Appliquée à une vue,
    /// recopiée aux autres par `on_view_edited`.
    pub(crate) fn set_buffer_text(&mut self, file: &FileKey, text: &str, cx: &mut Context<Self>) {
        let Some(b) = self.buffers.get_mut(file) else { return };
        b.text = text.to_string();
        let view = b.views.values().next().cloned();
        if let Some(view) = view {
            let window = self.window.or_else(|| cx.active_window());
            if let Some(window) = window {
                let text = text.to_string();
                cx.update_window(window, |_, window, cx| {
                    view.update(cx, |state, cx| {
                        let current = state.value().to_string();
                        let Some((start, old_end, new_end)) = changed_range(&current, &text) else { return };
                        let selected = state.selected_range();
                        let reversed = state.is_selection_reversed();
                        let scroll = state.scroll_offset();
                        state.set_selected_range(start..old_end, cx);
                        state.replace(text[start..new_end].to_string(), window, cx);
                        let sel = shift_offset(selected.start, start, old_end, new_end)
                            ..shift_offset(selected.end, start, old_end, new_end);
                        state.set_selected_range_with_direction(sel, reversed, cx);
                        state.set_scroll_offset(scroll, cx);
                    });
                })
                .ok();
            }
        }
        cx.emit(StoreEvent::DocChanged(file.clone()));
    }

    /// Modifications non enregistrées d'un onglet relocalisé : reportées.
    pub(crate) fn restore_text(&mut self, file: &FileKey, text: String, cx: &mut Context<Self>) {
        if self.buffer_text(file, cx).as_deref() == Some(text.as_str()) {
            return;
        }
        self.set_buffer_text(file, &text, cx);
        self.mark_dirty(&TabKey::File(file.clone()), cx);
    }

    /// Applique les effets d'une opération de groupe aux vues.
    pub(crate) fn apply_view_ops(&mut self, ops: Vec<ViewOp>, cx: &mut Context<Self>) {
        for op in ops {
            match op {
                ViewOp::Drop(group, TabKey::File(file)) => self.drop_view(group, &file, cx),
                ViewOp::Release(TabKey::File(file)) => self.release_buffer(&file, cx),
                ViewOp::Move { from, to, key: TabKey::File(file) } => self.move_view(from, to, &file, cx),
                _ => {}
            }
        }
    }

    /// La vue d'un groupe se ferme ; le document reste ouvert ailleurs.
    fn drop_view(&mut self, group: GroupId, file: &FileKey, cx: &mut Context<Self>) {
        self.reveals.remove(&(group, file.clone()));
        let Some(b) = self.buffers.get_mut(file) else { return };
        let Some(view) = b.views.remove(&group) else { return };
        b.subscriptions.remove(&view.entity_id());
        if b.views.is_empty() {
            // Dernière vue : le texte et le curseur sont gardés pour la prochaine.
            b.text = view.read(cx).value().to_string();
            b.cursor = Some(cursor_of(&view, cx));
        }
        self.reattach_lsp(file, group, cx);
    }

    /// La fenêtre de l'éditeur s'est fermée, l'application continue. Les vues lui appartenaient (focus,
    /// curseur clignotant) : chaque document garde son texte, modifications non enregistrées comprises,
    /// et son curseur dans chaque groupe. La prochaine fenêtre les recrée.
    pub fn window_closed(&mut self, cx: &mut Context<Self>) {
        self.set_window(None);
        let open: Vec<(FileKey, GroupId, Cursor)> = self
            .buffers
            .iter()
            .flat_map(|(file, b)| b.views.iter().map(|(group, view)| (file.clone(), *group, cursor_of(view, cx))))
            .collect();
        for (file, group, cursor) in open {
            self.drop_view(group, &file, cx);
            self.reveals.insert((group, file), cursor);
        }
        cx.notify();
    }

    /// La vue passe d'un groupe à l'autre avec son état ; si la cible affichait déjà le
    /// fichier, sa vue est fermée et la cible reprend la vue quittée.
    fn move_view(&mut self, from: GroupId, to: GroupId, file: &FileKey, _cx: &mut Context<Self>) {
        if from == to {
            return;
        }
        self.reveals.remove(&(from, file.clone()));
        let Some(b) = self.buffers.get_mut(file) else { return };
        let Some(view) = b.views.remove(&from) else { return };
        let replaced = b.views.insert(to, view.clone());
        if let Some(old) = &replaced {
            b.subscriptions.remove(&old.entity_id());
        }
        if b.primary == Some(from) {
            b.primary = Some(to);
        }
    }

    /// La vue principale `gone` a disparu : une autre la remplace (le LSP, attaché à
    /// chaque vue, reste attaché aux autres).
    fn reattach_lsp(&mut self, file: &FileKey, gone: GroupId, _cx: &mut Context<Self>) {
        let Some(b) = self.buffers.get_mut(file) else { return };
        if b.primary != Some(gone) {
            return;
        }
        b.primary = b.views.keys().next().copied();
    }

    /// Dernière vue fermée : le document est libéré.
    fn release_buffer(&mut self, file: &FileKey, cx: &mut Context<Self>) {
        self.reveals.retain(|(_, f), _| f != file);
        self.disk_text.remove(file);
        self.saves.forget(file);
        if self.buffers.remove(file).is_some() {
            Hooks::buffer_closed(file, cx);
        }
        cx.emit(StoreEvent::DocChanged(file.clone()));
    }

    /// Tous les documents libérés (changement de workspace).
    pub(crate) fn clear_buffers(&mut self, cx: &mut Context<Self>) {
        let files: Vec<FileKey> = self.buffers.keys().cloned().collect();
        for f in files {
            self.release_buffer(&f, cx);
        }
        self.reveals.clear();
    }

    /// Réglages de l'éditeur changés : appliqués à toutes les vues, sans les recréer.
    pub fn apply_settings(&mut self, cx: &mut Context<Self>) {
        let settings = inser_ui::settings::SettingsHandle::current(cx);
        let views: Vec<(TabSize, Entity<EditorState>)> = self
            .buffers
            .iter()
            .flat_map(|(f, b)| {
                let size = tab_size_for(&f.path, &settings);
                b.views.values().map(move |v| (size, v.clone()))
            })
            .collect();
        let Some(window) = self.window.or_else(|| cx.active_window()) else { return };
        cx.update_window(window, |_, window, cx| {
            for (size, v) in views {
                v.update(cx, |state, cx| {
                    state.set_line_number(settings.line_numbers, window, cx);
                    state.set_soft_wrap(settings.word_wrap, window, cx);
                    state.set_tab_size(size, cx);
                });
            }
        })
        .ok();
        cx.notify();
    }

    /// Applique une position en attente à une vue affichée (et lui donne le focus si son
    /// groupe est actif). Une vue pas encore mise en page attend l'image suivante : sinon
    /// elle ne défilerait pas jusqu'à la position (groupe en arrière-plan compris).
    pub fn apply_reveal(&mut self, group: GroupId, file: &FileKey, view: &Entity<EditorState>, window: &mut Window, cx: &mut Context<Self>) {
        if !self.reveals.contains_key(&(group, file.clone())) {
            return;
        }
        let laid_out = {
            let state = view.read(cx);
            state.visible_row_range().is_some() && state.text_bounds().is_some()
        };
        if !laid_out {
            window.request_animation_frame();
            return;
        }
        let Some(c) = self.reveals.remove(&(group, file.clone())) else { return };
        let end = match &self.reveal_end {
            Some((f, end)) if f == file => {
                let end = *end;
                self.reveal_end = None;
                Some(end)
            }
            _ => None,
        };
        let focus = self.g.active == group;
        view.update(cx, |state, cx| {
            let p = Position::new(c.line.saturating_sub(1), c.col.saturating_sub(1));
            let start = state.text().position_to_offset(&p);
            let stop = end
                .map(|e| state.text().position_to_offset(&Position::new(e.line.saturating_sub(1), e.col.saturating_sub(1))))
                .filter(|e| *e > start)
                .unwrap_or(start);
            // Le curseur au début d'abord (défilement jusqu'à la position), puis la plage.
            if focus {
                state.set_cursor_position(p, window, cx);
            }
            state.set_selected_range(start..stop, cx);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{changed_range, shift_offset};

    #[test]
    fn plage_modifiee_minimale() {
        assert_eq!(changed_range("abc", "abc"), None);
        assert_eq!(changed_range("hello world", "hello brave world"), Some((6, 6, 12)));
        assert_eq!(changed_range("a
b
c", "a
c"), Some((2, 4, 2)));
        // Caractères multi-octets : la coupe reste sur une limite de caractère.
        let (s, o, n) = changed_range("café", "cafè").unwrap();
        assert_eq!((&"café"[s..o], &"cafè"[s..n]), ("é", "è"));
    }

    #[test]
    fn decalage_des_selections_apres_une_recopie() {
        // « abc » : « b » (1..2) remplacé par « xyz » (fin 4).
        assert_eq!(shift_offset(0, 1, 2, 4), 0);
        assert_eq!(shift_offset(1, 1, 2, 4), 1);
        assert_eq!(shift_offset(3, 1, 2, 4), 5);
        assert_eq!(shift_offset(2, 1, 2, 4), 4);
        // Suppression de 1..3.
        assert_eq!(shift_offset(5, 1, 3, 1), 3);
        assert_eq!(shift_offset(2, 1, 3, 1), 1);
    }
}
