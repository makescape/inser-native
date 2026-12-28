//! Recherche locale dans le texte déjà chargé par l’onglet Fichiers.

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{AnyElement, AppContext as _, Entity, KeyBinding, StatefulInteractiveElement, Subscription, actions, point};
use inser_agents::thread::find::{counter, match_ranges, needle_of, step};
use inser_core::i18n::tr;
use inser_ui::primitives::Lucide;
use inser_ui::typography::{Typography as _, size};

use super::*;
use crate::review::ui::{header_bar, icon_button};

actions!(agents_file_search, [FindInFile, NextMatch, PreviousMatch, CloseFind]);

pub(in crate::review) fn init(cx: &mut App) {
    // Le même composant affiche les changements d’une demande d’autorisation.
    // Seule la prévisualisation d’un fichier reçoit ce raccourci.
    let open = inser_ui::keys::binding("ctrl-f", FindInFile, Some("AgentsFilePreview"), cx);
    let input = Some("AgentsFileFind > Input");
    cx.bind_keys([
        open,
        KeyBinding::new("enter", NextMatch, input),
        KeyBinding::new("shift-enter", PreviousMatch, input),
        KeyBinding::new("escape", CloseFind, Some("AgentsFileFind")),
    ]);
}

pub(super) struct Search {
    input: Entity<InputState>,
    _subscription: Subscription,
    hits: Vec<(usize, Range<usize>)>,
    index: usize,
}

impl Search {
    pub(super) fn current(&self) -> Option<&(usize, Range<usize>)> {
        self.hits.get(self.index)
    }

    fn update(&mut self, query: &str, rows: &[CodeLine]) {
        self.index = 0;
        self.hits.clear();
        let needle = needle_of(query);
        if needle.is_empty() {
            return;
        }
        for (i, line) in rows.iter().enumerate() {
            let text = &line.row.text;
            if text.is_ascii() {
                // Dans le cas courant, le repliement conserve chaque décalage d’octet.
                if text.len() >= needle.len() {
                    self.hits.extend(text.to_ascii_lowercase().match_indices(&needle).map(|(at, s)| (i, at..at + s.len())));
                }
            } else {
                self.hits.extend(match_ranges(text, query).into_iter().map(|(a, b)| (i, a..b)));
            }
        }
    }
}

impl CodeLines {
    pub(in crate::review) fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let find = self.find.get_or_insert_with(|| {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Find in file", "Rechercher dans le fichier")));
            let sub = cx.subscribe(&input, |this, input, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) && let Some(find) = &mut this.find && find.input == input {
                    find.update(input.read(cx).value().as_ref(), &this.rows);
                    this.show_match(cx);
                }
            });
            Search { input, _subscription: sub, hits: Vec::new(), index: 0 }
        });
        find.input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        cx.notify();
    }

    fn show_match(&self, cx: &mut Context<Self>) {
        if let Some((row, range)) = self.find.as_ref().and_then(Search::current) {
            self.scroll.scroll_to_item(*row, ScrollStrategy::Center);
            let scroll = self.scroll.0.borrow().base_handle.clone();
            let offset = scroll.offset();
            let width = scroll.bounds().size.width;
            let text = &self.rows[*row].row.text;
            let column = gutter_chars(self.rows.len()) + text[..range.start].chars().count();
            let left = self.char_w * column as f32;
            let right = left + self.char_w * text[range.clone()].chars().count() as f32;
            if left + offset.x < px(0.) || right + offset.x > width {
                scroll.set_offset(point((width * 0.25 - left).min(px(0.)), offset.y));
            }
        }
        cx.notify();
    }

    fn step_find(&mut self, delta: i8, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(find) = &mut self.find {
            find.index = step(find.index, find.hits.len(), delta);
            find.input.update(cx, |input, cx| input.focus(window, cx));
            self.show_match(cx);
        }
    }

    fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub(super) fn find_bar(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let find = self.find.as_ref()?;
        let empty = find.hits.is_empty();
        let count = if find.input.read(cx).value().trim().is_empty() {
            String::new()
        } else {
            counter(find.index, find.hits.len())
        };
        let arrow = |id: &'static str, icon, label: &'static str, delta| {
            icon_button(id, icon, label, empty, cx.listener(move |this, _, w, cx| this.step_find(delta, w, cx)), cx)
        };
        Some(header_bar(cx)
            .id("file-find")
            .test_support()
            .min_w_0()
            .py(px(4.0))
            .gap(px(2.0))
            .child(div().min_w_0().flex_1().text_color(cx.tokens().fg)
                .child(inser_ui::field::bare_input(&find.input, typography::INPUT.size(size::XS), cx)))
            .child(div().id("file-find-count").test_support().role(gpui_kit::Role::Label)
                .aria_label(count.clone()).whitespace_nowrap().tabular_nums().child(count))
            .child(arrow("file-find-previous", Lucide::ChevronUp, tr("Previous result (Shift+Enter)", "Résultat précédent (Maj+Entrée)"), -1))
            .child(arrow("file-find-next", Lucide::ChevronDown, tr("Next result (Enter)", "Résultat suivant (Entrée)"), 1))
            .child(icon_button("file-find-close", Lucide::X, tr("Close search (Esc)", "Fermer la recherche (Échap)"),
                false, cx.listener(|this, _, w, cx| this.close_find(w, cx)), cx))
            .into_any_element())
    }

    pub(super) fn with_find(&self, body: impl IntoElement, cx: &Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .min_w_0()
            .on_action(cx.listener(|this, _: &FindInFile, w, cx| this.open_find(w, cx)))
            .when(self.find.is_some(), |d| d.key_context("AgentsFileFind")
                .on_action(cx.listener(|this, _: &NextMatch, w, cx| this.step_find(1, w, cx)))
                .on_action(cx.listener(|this, _: &PreviousMatch, w, cx| this.step_find(-1, w, cx)))
                .on_action(cx.listener(|this, _: &CloseFind, w, cx| this.close_find(w, cx))))
            .children(self.find_bar(cx))
            .child(body)
    }
}
