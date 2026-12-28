//! Recherche sur la projection du diff, indépendante de la sélection et des remarques.
//! Aucun intervalle n’est demandé au disque, à Git ni à l’hôte par cette recherche.

use std::cell::Cell;
use std::ops::Range;
use std::time::{Duration, Instant};

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{AnyElement, KeyBinding, Size, actions};
use inser_agents::thread::find::{counter, step};
use inser_ui::TokensExt as _;
use inser_ui::primitives::{IconButton, Lucide};
use inser_ui::vscode::Codicon;
use inser_ui::typography::{Typography as _, size};
use regex::{Regex, RegexBuilder};

use super::*;
use crate::review::ui::header_bar;

actions!(agents_diff_search, [FindInChanges, NextMatch, PreviousMatch, CloseFind]);

pub(in crate::review) fn init(cx: &mut App) {
    let list = Some("AgentsDiffList && !Input");
    let bar = Some("AgentsDiffFind");
    let field = Some("AgentsDiffFind > Input");
    // La table générale garde Ctrl+G pour « Aller à la ligne », même sous macOS.
    let (next, previous) = if cfg!(target_os = "macos") { ("cmd-g", "cmd-shift-g") } else { ("ctrl-g", "ctrl-shift-g") };
    cx.bind_keys([
        inser_ui::keys::binding("ctrl-f", FindInChanges, list, cx),
        inser_ui::keys::binding("ctrl-f", FindInChanges, bar, cx),
        KeyBinding::new(next, NextMatch, bar),
        KeyBinding::new(previous, PreviousMatch, bar),
        KeyBinding::new("enter", NextMatch, field),
        KeyBinding::new("shift-enter", PreviousMatch, field),
        KeyBinding::new("escape", CloseFind, bar),
    ]);
}

const MAX_MATCHES: usize = 100_000;
const MAX_QUERY: usize = 4_096;
const MAX_EXPRESSION: usize = 512;
const MAX_REGEX_LINE: usize = 32 * 1024;
const REGEX_BUDGET: Duration = Duration::from_millis(100);

#[derive(Default)]
struct Options {
    case: bool,
    word: bool,
    regex: bool,
}

impl Options {
    fn pattern(&self, query: &str) -> Result<Regex, &'static str> {
        let limit = if self.regex { MAX_EXPRESSION } else { MAX_QUERY };
        if query.len() > limit || query.contains(['\n', '\r']) {
            return Err(tr("Use one short line", "Saisis une ligne courte"));
        }
        let text = if self.regex { query.to_owned() } else { regex::escape(query) };
        RegexBuilder::new(&text)
            .case_insensitive(!self.case)
            .nest_limit(48)
            .size_limit(512 * 1024)
            .dfa_size_limit(256 * 1024)
            .build()
            .map_err(|error| match error {
                regex::Error::CompiledTooBig(_) => tr("Pattern too complex", "Motif trop complexe"),
                _ => tr("Invalid pattern", "Motif invalide"),
            })
    }
}

fn whole(text: &str, found: &regex::Match<'_>) -> bool {
    let word = |c: char| c == '_' || c.is_alphanumeric() || inser_agents::search::is_mark(c);
    !text[..found.start()].chars().next_back().is_some_and(word) && !text[found.end()..].chars().next().is_some_and(word)
}

/// Les numéros restent stables quand une autre ligne du contexte est révélée.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Hit {
    file: usize,
    line: LineKey,
    right: bool,
    start: usize,
    end: usize,
}

pub(super) struct Search {
    pub(super) epoch: u64,
    input: Entity<InputState>,
    _subscription: Subscription,
    hits: Vec<Hit>,
    first: HashMap<(usize, LineKey, bool), usize>,
    index: usize,
    pending: Option<usize>,
    pub(super) painted: Rc<Cell<Option<usize>>>,
    visible: Option<(usize, Size<Pixels>)>,
    options: Options,
    limited: bool,
    issue: Option<&'static str>,
}

impl Search {
    fn current(&self) -> Option<Hit> {
        self.hits.get(self.index).copied()
    }

    fn scan(&mut self, list: &DiffList, cx: &App) {
        self.index = 0;
        self.pending = None;
        self.visible = None;
        self.painted.take();
        self.first.clear();
        self.hits.clear();
        self.limited = false;
        self.issue = None;
        let query = self.input.read(cx).value();
        if query.is_empty() {
            return;
        }
        let pattern = match self.options.pattern(&query) {
            Ok(pattern) => pattern,
            Err(error) => {
                self.issue = Some(error);
                return;
            }
        };
        let started = Instant::now();
        for (file, entry) in list.files.iter().enumerate() {
            if entry.file.binary || entry.file.repository.is_some() {
                continue;
            }
            // Un tour mesuré conserve déjà les deux versions intégrales validées. La projection
            // temporaire ne modifie ni les blocs ouverts ni le texte de la saisie.
            let shown = if entry.turn.is_some() {
                let mut all = TurnContext::new(&entry.file);
                let last = entry.file.rows.len() as u32;
                all.reveal(NoteSide::Before, 1, last);
                all.reveal(NoteSide::After, 1, last);
                let ignore = list.source.as_ref().is_some_and(|s| s.ignore_spaces);
                Rc::new(ShownRows::measured(&entry.file, ignore, &all))
            } else {
                list.body(file, cx).shown.clone()
            };
            let mut visit = |row: usize, right: bool| {
                let source = &shown.rows[row];
                let text = if right { &source.text } else { shown.before_text(row).unwrap_or(&source.text) };
                self.scan_line(&pattern, started, text, file, LineKey::of(source), right)
            };
            if list.layout == Layout::Split {
                // Dans le même ordre que les cellules peintes, y compris les contextes des deux côtés.
                for sides in &shown.split {
                    if sides.left.is_some_and(|row| !visit(row, false)) || sides.right.is_some_and(|row| !visit(row, true)) {
                        return;
                    }
                }
            } else {
                for row in 0..shown.rows.len() {
                    if !visit(row, true) {
                        return;
                    }
                }
            }
        }
    }

    fn scan_line(&mut self, pattern: &Regex, started: Instant, text: &str, file: usize, line: LineKey, right: bool) -> bool {
        // Une expression gloutonne peut relire le suffixe de la ligne à chaque résultat.
        // Les recherches littérales restent disponibles même sur les lignes très longues.
        if self.options.regex && text.len() > MAX_REGEX_LINE {
            self.issue = Some(tr("Line too long for regex", "Ligne trop longue pour une expression"));
            self.hits.clear();
            return false;
        }
        let expired = || started.elapsed() > REGEX_BUDGET;
        if self.options.regex && expired() {
            self.issue = Some(tr("Search timed out", "Recherche trop lente"));
            self.hits.clear();
            return false;
        }
        let first = self.hits.len();
        for found in pattern.find_iter(text) {
            if self.options.regex && expired() {
                self.issue = Some(tr("Search timed out", "Recherche trop lente"));
                self.hits.clear();
                return false;
            }
            if found.is_empty() || self.options.word && !whole(text, &found) {
                continue;
            }
            if self.hits.len() == MAX_MATCHES {
                self.limited = true;
                return false;
            }
            if self.hits.len() == first {
                self.first.insert((file, line, right), first);
            }
            self.hits.push(Hit { file, line, right, start: found.start(), end: found.end() });
        }
        true
    }
}

impl DiffList {
    pub fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.files.is_empty() {
            return;
        }
        if self.search.is_none() {
            let selected = self.selection.filter(|s| s.anchor.0 == s.head.0)
                .and_then(|_| self.selection_text(cx)).filter(|q| q.len() <= MAX_QUERY && !q.contains(['\n', '\r']));
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Find in changes", "Rechercher dans les changements")));
            if let Some(text) = selected {
                input.update(cx, |input, cx| input.set_value(text, window, cx));
            }
            let sub = cx.subscribe(&input, |this, input, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) && this.search.as_ref().is_some_and(|s| s.input == input) {
                    this.refresh_search(true, cx);
                }
            });
            self.search = Some(Search {
                epoch: self.agents.read(cx).epoch, input, _subscription: sub, hits: Vec::new(), index: 0,
                first: HashMap::new(), pending: None, painted: Rc::default(), visible: None,
                options: Options::default(), limited: false, issue: None,
            });
            self.refresh_search(true, cx);
        }
        if let Some(find) = &self.search {
            find.input.update(cx, |input, cx| {
                input.focus(window, cx);
                input.select_all(window, cx);
            });
        }
        cx.notify();
    }

    pub(super) fn refresh_search(&mut self, navigate: bool, cx: &mut Context<Self>) {
        let Some(mut search) = self.search.take() else { return };
        if self.files.is_empty() || search.epoch != self.agents.read(cx).epoch {
            cx.notify();
            return;
        }
        let current = search.current();
        search.scan(self, cx);
        if !navigate && let Some(hit) = current {
            search.index = search.hits.iter().position(|h| *h == hit).unwrap_or(0);
        }
        self.search = Some(search);
        if navigate {
            self.reveal_match(cx);
        }
        cx.notify();
    }

    /// La cellule ne parcourt que ses résultats contigus, même si le diff en contient 100 000.
    pub(super) fn matches_in(&self, file: usize, line: LineKey, right: bool) -> impl Iterator<Item = (Range<usize>, bool)> + '_ {
        let key = (file, line, right);
        let (hits, current) = self.search.as_ref().and_then(|s| {
            let first = *s.first.get(&key)?;
            Some((s.hits.get(first..)?, s.current()))
        }).unwrap_or_default();
        hits.iter().take_while(move |h| (h.file, h.line, h.right) == key)
            .map(move |h| (h.start..h.end, Some(*h) == current))
    }

    pub(super) fn forget_match_position(&mut self) {
        if let Some(search) = &mut self.search {
            search.pending = None;
            search.visible = None;
            search.painted.take();
        }
    }

    fn reveal_match(&mut self, cx: &mut Context<Self>) {
        let Some(hit) = self.search.as_ref().and_then(Search::current) else { return };
        let file = hit.file;
        if !self.is_open(file) {
            self.set_open(file, true, cx);
        }
        let previous = self.body(file, cx).shown.clone();
        let entry = &mut self.files[file];
        if previous.locate(hit.line).is_none() && let Some(turn) = &mut entry.turn
            && let Some(n) = hit.line.new && turn.reveal(NoteSide::After, n, n)
        {
            entry.body.take();
            if self.place.as_ref().is_some_and(|p| p.file == entry.key) {
                let shown = self.body(file, cx).shown.clone();
                self.note.update(cx, |note, cx| note.unfold(&previous, shown, cx));
            }
            self.arrange(false, cx);
        }
        let body = self.body(file, cx);
        let Some(row) = body.shown.locate(hit.line) else { return };
        let Some(ix) = self.row_item(file, row, cx) else { return };
        self.show_match(ix);
    }

    fn show_match(&mut self, ix: usize) {
        let viewport = self.list.viewport_bounds();
        let sticky = px(HEADER_HEIGHT);
        if !self.list.bounds_for_item(ix).is_some_and(|r| r.top() >= viewport.top() + sticky && r.bottom() <= viewport.bottom()) {
            self.list.scroll_to(ListOffset { item_ix: ix, offset_in_item: -sticky });
        }
        if let Some(search) = &mut self.search {
            search.pending = Some(ix);
            search.visible = None;
        }
    }

    /// Le panneau peut rétrécir sans que la fenêtre change (arbre, options sur deux lignes).
    /// Un mot qui était déjà hors écran, ou dont le fichier a été replié, n'attire pas la vue.
    fn after_layout(&mut self, cx: &mut Context<Self>) {
        let Some(search) = &mut self.search else { return };
        let Some(hit) = search.current() else { return };
        let area = self.list.viewport_bounds();
        let pending = search.pending.take();
        let resized = search.visible.take().filter(|(_, size)| *size != area.size).map(|(ix, _)| ix);
        let painted = search.painted.take();
        if self.selecting || self.list.is_scrollbar_dragging() {
            return;
        }
        let Some(ix) = painted else {
            // Après réduction, la ligne peut même ne plus faire partie des éléments montés.
            if let Some(ix) = resized {
                self.show_match(ix);
                cx.notify();
            }
            return;
        };
        let Some(layout) = self.painted.borrow().get(&(ix, hit.right)).cloned() else { return };
        let Some(pos) = layout.position_for_index(hit.start) else { return };
        let end = layout.position_for_index(hit.end).unwrap_or(pos);
        let top = area.top() + px(HEADER_HEIGHT);
        let split = self.layout == Layout::Split;
        let left = if split && hit.right { area.center().x } else { area.left() };
        let right = if split && !hit.right { area.center().x } else { area.right() };
        let text = left + self.gutter(hit.file, cx) + self.char_w;
        // Si le résultat dépasse la cellule, son début reste le repère.
        let height = end.y - pos.y + self.line_h;
        let height = if height <= area.bottom() - top { height } else { self.line_h };
        let dy = pos.y < top || pos.y + height > area.bottom();
        let space = right - text - (end.x - pos.x);
        let dx = !self.view.read(cx).prefs().wrap
            && (pos.x < text || pos.x >= right || (space >= px(0.) && end.x > right));
        if !dy && !dx {
            if let Some(search) = &mut self.search {
                search.visible = Some((ix, area.size));
            }
        } else if pending == Some(ix) || resized == Some(ix) {
            if dy {
                self.list.scroll_by(pos.y + height * 0.5 - (top + area.bottom()) * 0.5);
                cx.notify();
            }
            if dx {
                let margin = space.min((right - text) * 0.25).max(px(0.));
                self.slide(hit.file, f32::from(pos.x - text - margin), cx);
            }
        }
    }

    fn step_find(&mut self, delta: i8, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(find) = &mut self.search {
            find.index = step(find.index, find.hits.len(), delta);
            find.input.update(cx, |input, cx| input.focus(window, cx));
            self.reveal_match(cx);
            cx.notify();
        }
    }

    pub(super) fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn find_bar(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let find = self.search.as_ref()?;
        let empty = find.hits.is_empty();
        let mut count = if let Some(issue) = find.issue {
            issue.into()
        } else if find.input.read(cx).value().is_empty() {
            String::new()
        } else {
            counter(find.index, find.hits.len())
        };
        if find.limited {
            count.push('+');
        }
        let option = |id: &'static str, icon: Codicon, label: &'static str, on, flip: fn(&mut Options)| {
            IconButton::new(id, icon, label).size(22.).icon_size(16.).focusable().toggled(on)
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(find) = &mut this.search {
                        flip(&mut find.options);
                        find.input.update(cx, |input, cx| input.focus(window, cx));
                        this.refresh_search(true, cx);
                    }
                }))
        };
        let arrow = |id: &'static str, icon: Lucide, label: &'static str, delta| {
            IconButton::new(id, icon, label).size(22.).icon_size(14.).focusable().disabled(empty)
                .on_click(cx.listener(move |this, _, w, cx| this.step_find(delta, w, cx)))
        };
        Some(header_bar(cx)
            .id("diff-find")
            .test_support()
            .key_context("AgentsDiffFind")
            .min_w_0()
            .flex_wrap()
            .px(px(4.0))
            .py(px(4.0))
            .gap(px(2.0))
            .child(div().min_w(px(76.)).flex_1().text_color(cx.tokens().fg)
                .child(inser_ui::field::bare_input(&find.input, typography::INPUT.size(size::XS), cx)))
            .child(div().flex().flex_none()
                .child(option("diff-find-case", Codicon::CaseSensitive, tr("Match case", "Respecter la casse"), find.options.case, |o| o.case = !o.case))
                .child(option("diff-find-word", Codicon::WholeWord, tr("Whole word", "Mot entier"), find.options.word, |o| o.word = !o.word))
                .child(option("diff-find-regex", Codicon::Regex, tr("Regular expression", "Expression régulière"), find.options.regex, |o| o.regex = !o.regex)))
            .child(div().id("diff-find-count").test_support().role(Role::Label).min_w_0()
                .aria_label(count.clone()).tabular_nums().when(find.issue.is_some(), |d| d.text_color(cx.tokens().diag_warning)).child(count))
            .child(div().flex().flex_none()
                .child(arrow("diff-find-previous", Lucide::ChevronUp, tr("Previous result (Shift+Enter)", "Résultat précédent (Maj+Entrée)"), -1))
                .child(arrow("diff-find-next", Lucide::ChevronDown, tr("Next result (Enter)", "Résultat suivant (Entrée)"), 1))
                .child(IconButton::new("diff-find-close", Lucide::X, tr("Close search (Esc)", "Fermer la recherche (Échap)"))
                    .size(22.).icon_size(14.).focusable().on_click(cx.listener(|this, _, w, cx| this.close_find(w, cx)))))
            .into_any_element())
    }

    pub(super) fn with_find(&self, list: impl IntoElement, cx: &Context<Self>) -> impl IntoElement {
        let this = cx.weak_entity();
        div()
            .size_full()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .on_action(cx.listener(|this, _: &FindInChanges, w, cx| this.open_find(w, cx)))
            .when(self.search.is_some(), |d| d
                .on_children_prepainted(move |_, _, cx| {
                    let _ = this.update(cx, |l, cx| l.after_layout(cx));
                })
                .on_action(cx.listener(|this, _: &NextMatch, w, cx| this.step_find(1, w, cx)))
                .on_action(cx.listener(|this, _: &PreviousMatch, w, cx| this.step_find(-1, w, cx)))
                .on_action(cx.listener(|this, _: &CloseFind, w, cx| this.close_find(w, cx))))
            .children(self.find_bar(cx))
            .child(list)
    }
}
