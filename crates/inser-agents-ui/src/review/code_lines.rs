//! Lignes de code numérotées et colorées (`review/CodeLines.tsx`) : aperçu d'un fichier, diff.
//! Seules les lignes visibles sont montées (`uniform_list`) : un long fichier ou un long diff
//! reste fluide. Mono 11,5 px sur 20 px. Coloration : `review/syntax.ts` (`tokenLines`,
//! `diffTokens`), ici tree-sitter ([`crate::syntax`]).
//!
//! Comme l'original (`overflow-auto`, `select-text`) : défilement horizontal des longues lignes,
//! sélection à la souris (glisser, double clic : mot, triple clic : ligne ; la gouttière n'en fait
//! pas partie), Ctrl+C copie, Ctrl+A sélectionne tout.
//!
//! Diff de revue (US09) : portée, bornes, vue unifiée (deux numérotations) ou côte à côte, dans
//! [`scope`]. En côte à côte, la sélection se fait par lignes entières.

pub mod scope;

use std::ops::Range;
use std::rc::Rc;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, ClipboardItem, Context, CursorStyle, Entity, FocusHandle, HighlightStyle, InteractiveElement, IntoElement, KeyDownEvent,
    ListHorizontalSizingBehavior, MouseButton, MouseDownEvent, MouseMoveEvent, ParentElement, Pixels, Point, Render, Rgba,
    ScrollStrategy, SharedString, Styled, StyledText, UniformListScrollHandle, Window, div, px, uniform_list,
};
use inser_agents::derive::hunk_start;
use inser_agents::harness::{DiffKind, FileChange};
use inser_agents::review::code_lines::{CodeRow, LineKind, ROW_PX, gutter_chars, split_starts_hunk};
use inser_agents::review::syntax::{MAX_HIGHLIGHT, diff_sides, interleave, lang_of};
use inser_ui::typography;
use inser_ui::{Tokens, TokensExt};

use super::diff_note::{BUTTON_WIDTH, DiffNote, ROW_GROUP};
use crate::syntax::{highlight, language_of};

/// Un morceau coloré d'une ligne : plage en octets dans son texte.
pub type Run = (Range<usize>, HighlightStyle);

/// Teinte d'une ligne de diff.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowTone {
    Inserted,
    Deleted,
}

/// Une ligne prête à peindre.
#[derive(Clone, Debug, PartialEq)]
pub struct CodeLine {
    pub row: CodeRow<Run>,
    pub tone: Option<RowTone>,
}

/// Le langage tree-sitter d'un chemin (`langOf` puis la grammaire).
pub fn path_language(path: &str) -> Option<&'static str> {
    let ext = lang_of(path);
    if ext == "makefile" {
        return Some("make");
    }
    language_of(&ext)
}

/// Découpe des styles d'un texte en styles par ligne (plages relatives à chaque ligne).
pub fn split_lines(text: &str, styles: &[Run]) -> Vec<Vec<Run>> {
    let mut starts = vec![0usize];
    starts.extend(text.match_indices('\n').map(|(i, _)| i + 1));
    let mut lines: Vec<Vec<Run>> = vec![Vec::new(); starts.len()];
    for (range, style) in styles {
        // Première ligne touchée.
        let mut line = starts.partition_point(|s| *s <= range.start).saturating_sub(1);
        let mut at = range.start;
        while at < range.end && line < starts.len() {
            let line_end = starts.get(line + 1).map(|s| s - 1).unwrap_or(text.len());
            let end = range.end.min(line_end);
            if end > at {
                lines[line].push((at - starts[line]..end - starts[line], *style));
            }
            line += 1;
            at = starts.get(line).copied().unwrap_or(range.end);
        }
    }
    lines
}

/// Les lignes de `code` en morceaux colorés ; `None` : langage inconnu ou trop long.
pub fn token_lines(code: &str, path: &str, cx: &App) -> Option<Vec<Vec<Run>>> {
    let lang = path_language(path)?;
    if code.len() > MAX_HIGHLIGHT {
        return None;
    }
    let styles = highlight(lang, code, cx);
    Some(split_lines(code, &styles))
}

/// Les deux côtés d'un diff colorés chacun d'un bloc, réentrelacés (`diffTokens`).
pub fn diff_tokens(file: &FileChange, cx: &App) -> Option<Vec<Vec<Run>>> {
    let pairs: Vec<(DiffKind, &str)> = file.lines.iter().map(|l| (l.kind, l.text.as_str())).collect();
    let (before, after) = diff_sides(pairs.iter().copied());
    let old = token_lines(&before, &file.path, cx)?;
    let now = token_lines(&after, &file.path, cx)?;
    let kinds: Vec<DiffKind> = file.lines.iter().map(|l| l.kind).collect();
    Some(interleave(&kinds, &old, &now))
}

/// Les lignes du diff d'un fichier : numéro (après, sinon avant), repère, filet entre hunks.
pub fn diff_rows(file: &FileChange, cx: &App) -> Vec<CodeLine> {
    let tokens = diff_tokens(file, cx);
    file.lines
        .iter()
        .enumerate()
        .map(|(i, line)| CodeLine {
            row: CodeRow {
                number: line.b.or(line.a).map(|n| n as u32),
                text: line.text.clone(),
                tokens: tokens.as_ref().and_then(|t| t.get(i).cloned()),
                prefix: Some(match line.kind {
                    DiffKind::Context => "  ".into(),
                    DiffKind::Add => "+ ".into(),
                    DiffKind::Del => "- ".into(),
                }),
                separator: hunk_start(&file.lines, i),
            },
            tone: match line.kind {
                DiffKind::Add => Some(RowTone::Inserted),
                DiffKind::Del => Some(RowTone::Deleted),
                DiffKind::Context => None,
            },
        })
        .collect()
}

/// Les lignes d'un fichier entier (aperçu), numérotées à partir de 1.
pub fn file_rows(text: &str, path: &str, cx: &App) -> Vec<CodeLine> {
    let tokens = token_lines(text, path, cx);
    text.split('\n')
        .enumerate()
        .map(|(i, line)| CodeLine {
            row: CodeRow {
                number: Some(i as u32 + 1),
                text: line.strip_suffix('\r').unwrap_or(line).to_string(),
                tokens: tokens.as_ref().and_then(|t| t.get(i).cloned()),
                prefix: None,
                separator: false,
            },
            tone: None,
        })
        .collect()
}

/// Une position dans les lignes : ligne et caractère (repère de diff compris).
pub type Pos = (usize, usize);

/// Une sélection : l'ancre (où le clic a eu lieu) et la tête (où est la souris).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection {
    pub anchor: Pos,
    pub head: Pos,
}

impl Selection {
    /// Début et fin, dans l'ordre.
    pub fn ordered(&self) -> (Pos, Pos) {
        if self.anchor <= self.head { (self.anchor, self.head) } else { (self.head, self.anchor) }
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }

    /// Les caractères sélectionnés de la ligne `row` (de `len` caractères) ; `newline` : la fin
    /// de ligne en fait partie (la sélection continue au-dessous).
    pub fn span(&self, row: usize, len: usize) -> Option<(usize, usize, bool)> {
        let (start, end) = self.ordered();
        if self.is_empty() || row < start.0 || row > end.0 {
            return None;
        }
        let from = if row == start.0 { start.1.min(len) } else { 0 };
        let to = if row == end.0 { end.1.min(len) } else { len };
        Some((from, to.max(from), row < end.0))
    }
}

/// Le texte d'une ligne tel qu'affiché : repère puis texte.
pub fn line_text(line: &CodeLine) -> String {
    format!("{}{}", line.row.prefix.as_deref().unwrap_or(""), line.row.text)
}

/// Le texte sélectionné, lignes jointes par `\n`.
pub fn selected_text(rows: &[CodeLine], sel: &Selection) -> String {
    let (start, end) = sel.ordered();
    let mut out = String::new();
    for (row, line) in rows.iter().enumerate().take(end.0 + 1).skip(start.0) {
        let text = line_text(line);
        let len = text.chars().count();
        if let Some((from, to, newline)) = sel.span(row, len) {
            out.extend(text.chars().skip(from).take(to - from));
            if newline {
                out.push('\n');
            }
        }
    }
    out
}

/// Le mot autour du caractère `col` (lettres, chiffres, `_`) : bornes en caractères.
pub fn word_at(text: &str, col: usize) -> (usize, usize) {
    let chars: Vec<char> = text.chars().collect();
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let col = col.min(chars.len());
    let at = if col < chars.len() { Some(chars[col]) } else { None };
    let Some(c) = at.or_else(|| col.checked_sub(1).map(|i| chars[i])) else { return (col, col) };
    if !word(c) {
        return (col, (col + 1).min(chars.len()));
    }
    let mut start = col.min(chars.len().saturating_sub(1));
    while start > 0 && word(chars[start - 1]) {
        start -= 1;
    }
    let mut end = start;
    while end < chars.len() && word(chars[end]) {
        end += 1;
    }
    (start, end)
}

/// La ligne à amener au milieu et à mettre en avant ; `tick` : redemandée, elle défile de nouveau.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Target {
    pub index: usize,
    pub tick: u64,
}

/// La vue des lignes.
pub struct CodeLines {
    rows: Rc<Vec<CodeLine>>,
    label: SharedString,
    target: Option<Target>,
    scrolled: Option<Target>,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    selection: Option<Selection>,
    selecting: bool,
    note: Option<Entity<DiffNote>>,
    /// Largeur d'un caractère mono, mesurée au rendu.
    char_w: Pixels,
    /// Diff de revue : portée, présentation, ligne logique (US09).
    review: Option<scope::ReviewDiff>,
}

impl CodeLines {
    pub fn new(rows: Vec<CodeLine>, label: impl Into<SharedString>, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            rows: Rc::new(rows),
            label: label.into(),
            target: None,
            scrolled: None,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            selection: None,
            selecting: false,
            note: None,
            char_w: px(7.0),
            review: None,
        }
    }

    /// Colonnes de numéros : deux (avant, après) dans un diff de revue unifié.
    fn gutter_columns(&self) -> f32 {
        if self.review.as_ref().is_some_and(|r| r.model.is_some() && !r.split()) { 2.0 } else { 1.0 }
    }

    /// En côte à côte, la sélection porte sur des lignes entières.
    fn snap_lines(&mut self) {
        if !self.review.as_ref().is_some_and(scope::ReviewDiff::split) {
            return;
        }
        let rows = self.rows.clone();
        if let Some(sel) = self.selection.as_mut() {
            let len = |row: usize| rows.get(row).map_or(0, |l| line_text(l).chars().count());
            let (anchor, head) = (sel.anchor.0, sel.head.0);
            if head >= anchor {
                *sel = Selection { anchor: (anchor, 0), head: (head, len(head)) };
            } else {
                *sel = Selection { anchor: (anchor, len(anchor)), head: (head, 0) };
            }
        }
    }

    /// Le texte sélectionné, s'il y en a.
    pub fn selection_text(&self) -> Option<String> {
        self.selection.filter(|s| !s.is_empty()).map(|s| selected_text(&self.rows, &s))
    }

    /// La position (ligne, caractère) sous `position` (fenêtre).
    fn pos_at(&self, position: Point<Pixels>) -> Option<Pos> {
        if self.rows.is_empty() {
            return None;
        }
        let handle = self.scroll.0.borrow().base_handle.clone();
        let bounds = handle.bounds();
        let offset = handle.offset();
        let y = f32::from(position.y - bounds.origin.y - offset.y).max(0.0);
        let row = ((y / ROW_PX) as usize).min(self.rows.len() - 1);
        let gutter = self.char_w * (gutter_chars(self.rows.len()) as f32 * self.gutter_columns()) + self.note_width();
        let x = f32::from(position.x - bounds.origin.x - offset.x - gutter).max(0.0);
        let len = line_text(&self.rows[row]).chars().count();
        let col = ((x / f32::from(self.char_w)).round() as usize).min(len);
        Some((row, col))
    }

    fn on_mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let Some(at) = self.pos_at(e.position) else { return };
        let text = line_text(&self.rows[at.0]);
        self.selection = Some(match e.click_count {
            2 => {
                let (a, b) = word_at(&text, at.1);
                Selection { anchor: (at.0, a), head: (at.0, b) }
            }
            n if n >= 3 => Selection { anchor: (at.0, 0), head: (at.0, text.chars().count()) },
            _ if e.modifiers.shift && self.selection.is_some() => {
                Selection { anchor: self.selection.map(|s| s.anchor).unwrap_or(at), head: at }
            }
            _ => Selection { anchor: at, head: at },
        });
        self.selecting = e.click_count < 2;
        self.snap_lines();
        self.remember_logical();
        cx.notify();
    }

    fn on_mouse_move(&mut self, e: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selecting || e.pressed_button != Some(MouseButton::Left) {
            return;
        }
        if let (Some(at), Some(sel)) = (self.pos_at(e.position), self.selection.as_mut())
            && sel.head != at
        {
            sel.head = at;
            self.snap_lines();
            self.remember_logical();
            cx.notify();
        }
    }

    fn on_key_down(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        let ctrl = k.modifiers.control || k.modifiers.platform;
        if !ctrl || k.modifiers.alt {
            return;
        }
        match k.key.as_str() {
            "c" => {
                if let Some(text) = self.selection_text() {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                    cx.stop_propagation();
                }
            }
            "a" if !k.modifiers.shift && !self.rows.is_empty() => {
                let last = self.rows.len() - 1;
                let len = line_text(&self.rows[last]).chars().count();
                self.selection = Some(Selection { anchor: (0, 0), head: (last, len) });
                cx.notify();
                cx.stop_propagation();
            }
            _ => {}
        }
    }

    /// Remplace les lignes (même vue : le défilement est gardé).
    pub fn set_rows(&mut self, rows: Vec<CodeLine>, label: impl Into<SharedString>, cx: &mut Context<Self>) {
        if let Some(note) = self.note.take() {
            note.update(cx, |n, cx| n.invalidate(cx));
        }
        self.review = None;
        self.rows = Rc::new(rows);
        self.label = label.into();
        self.scrolled = None;
        self.selection = None;
        self.selecting = false;
        cx.notify();
    }

    /// Évite de recopier le fichier sélectionné à chaque rendu de la colonne.
    pub fn displays_diff(&self, task_id: &str, file: Option<&FileChange>, cx: &App) -> bool {
        self.review_shows(task_id, file, cx)
    }

    /// Diff de revue, dans la portée choisie pour la session (Session par défaut, comme avant).
    /// Garder la saisie si une relecture a rendu exactement le même fichier.
    pub fn set_diff(&mut self, task_id: &str, file: Option<&FileChange>, cx: &mut Context<Self>) {
        if self.review_shows(task_id, file, cx) {
            return;
        }
        self.review_set(task_id, file, cx);
    }

    /// Les lignes du fichier comparé couvertes par une sélection de plusieurs lignes affichées, de
    /// la première à la dernière (côte à côte : les deux côtés de chaque paire). Sert de plage à
    /// une note (US10) ; une seule ligne affichée reste la ligne du bouton choisi.
    fn selected_sources(&self) -> Option<(usize, usize)> {
        let s = self.selection.filter(|s| !s.is_empty())?;
        let r = self.review.as_ref()?;
        let model = r.model.as_ref()?;
        let (a, b) = s.ordered();
        if a.0 == b.0 {
            return None;
        }
        let indices = (a.0..=b.0).flat_map(|row| match r.split() {
            true => model.split.get(row).map_or([None, None], |p| [p.left, p.right]),
            false => [Some(row).filter(|i| *i < model.file.rows.len()), None],
        });
        let (lo, hi) = indices.flatten().fold((usize::MAX, 0), |(lo, hi), i| (lo.min(i), hi.max(i)));
        (lo <= hi).then_some((lo, hi))
    }

    fn note_width(&self) -> Pixels {
        px(if self.note.is_some() { BUTTON_WIDTH } else { 0.0 })
    }

    /// Évite de n'afficher que les en-têtes et le contexte d'un patch. La couleur
    /// de la ligne reste celle du diff, contrairement à un lien vers une ligne.
    pub(crate) fn reveal_first_change(&self) {
        if let Some(i) = self.rows.iter().position(|row| row.tone.is_some()) {
            // Une ligne de contexte entière avant le changement. Centrer une
            // ligne dans quatre lignes visibles couperait les deux extrémités.
            self.scroll.scroll_to_item(i.saturating_sub(1), ScrollStrategy::Top);
        }
    }

    /// La ligne à mettre en avant (défile une fois par `tick`).
    pub fn set_target(&mut self, target: Option<Target>, cx: &mut Context<Self>) {
        self.target = target;
        cx.notify();
    }

    pub fn label(&self) -> &SharedString {
        &self.label
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
}

fn tone_colors(tone: Option<RowTone>, t: &Tokens) -> (Option<Rgba>, Rgba) {
    match tone {
        Some(RowTone::Inserted) => (Some(t.diff_inserted), t.diff_inserted_fg),
        Some(RowTone::Deleted) => (Some(t.diff_deleted), t.diff_deleted_fg),
        None => (None, t.fg_soft),
    }
}

impl Render for CodeLines {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Code et diff : le bloc de code d'Orchestrator (mono 12 px), sur des lignes de `ROW_PX`
        // (20 px, non mises à l'échelle : la position de la souris en dépend). À 17 px de taille
        // du texte, le code fait 14,6 px et tient encore dans 20 px.
        let role = typography::CODE_BLOCK;
        let text_size = role.text_size(cx);
        // Largeur d'une cellule mono : positions de la souris et de la sélection (la police du rendu).
        let char_w = {
            let text = window.text_system();
            let id = text.resolve_font(&role.font());
            text.advance(id, text_size, 'm').map(|s| s.width).unwrap_or(text_size * 0.6)
        };
        self.char_w = char_w;
        let selection = self.selection.filter(|s| !s.is_empty());
        // Défile vers la cible une fois par demande, quand les lignes sont là.
        if let Some(target) = self.target
            && self.scrolled != Some(target)
            && target.index < self.rows.len()
        {
            self.scroll.scroll_to_item(target.index, ScrollStrategy::Center);
            self.scrolled = Some(target);
        }
        let rows = self.rows.clone();
        let marked = self.target.map(|t| t.index);
        let gutter = gutter_chars(rows.len());
        // Largeur de la plus longue ligne : le défilement horizontal reste possible.
        let char_w = f32::from(char_w);
        let longest = rows.iter().map(|l| l.row.text.chars().count() + l.row.prefix.as_ref().map_or(0, |p| p.chars().count())).max().unwrap_or(0);
        let columns = self.gutter_columns();
        let width = px((longest as f32 + gutter as f32 * columns) * char_w + 24.0) + self.note_width();
        let count = rows.len();
        let note = self.note.clone();
        let note_w = self.note_width();
        let selected = self.selected_sources();
        // Diff de revue : lignes sources (deux numérotations) et présentation.
        let model = self.review.as_ref().and_then(|r| r.model.clone());
        let split = self.review.as_ref().is_some_and(scope::ReviewDiff::split);
        let header = self.review_header(cx);
        let controls = self.review_controls(cx);
        let body = match model.clone().filter(|_| split) {
            Some(model) => {
                let longest = model.file.rows.iter().map(|r| r.text.chars().count()).max().unwrap_or(0);
                let half = px((longest + gutter) as f32 * char_w + 16.0) + note_w;
                let note = note.clone();
                uniform_list("code-lines-split", count, move |range, _window, cx| {
                    let t = *cx.tokens();
                    range
                        .map(|k| {
                            let pair = model.split[k];
                            let chosen = selection.is_some_and(|s| {
                                let (a, b) = s.ordered();
                                a.0 <= k && k <= b.0
                            });
                            let cell = |index: Option<usize>, left: bool, cx: &App| -> gpui_kit::AnyElement {
                                let Some(i) = index else {
                                    return div().flex_none().w(half).h(px(ROW_PX)).bg(t.panel_hover).into_any_element();
                                };
                                let r = &model.file.rows[i];
                                let changed = (left && r.kind == LineKind::Del) || (!left && r.kind == LineKind::Add);
                                let (bg, fg) = tone_colors(if changed { scope::tone_of(r.kind) } else { None }, &t);
                                let n = if left { r.old } else { r.new };
                                let number = div()
                                    .flex_none()
                                    .w(px(gutter as f32 * char_w))
                                    .pr(px(10.0))
                                    .flex()
                                    .justify_end()
                                    .text_color(t.git_ignored)
                                    .child(n.map(|n| n.to_string()).unwrap_or_default());
                                // Un seul bouton de remarque par ligne source : à gauche pour un retrait.
                                let commentable = if left { r.kind == LineKind::Del } else { r.kind != LineKind::Del };
                                let number = match (&note, commentable) {
                                    (Some(view), true) => DiffNote::button(view, i, number, selected, cx),
                                    _ => div().flex_none().pl(note_w).child(number).into_any_element(),
                                };
                                let text: SharedString = r.text.clone().into();
                                let runs: Vec<Run> = model
                                    .tokens
                                    .as_ref()
                                    .and_then(|t| t.get(i))
                                    .into_iter()
                                    .flatten()
                                    .filter(|(range, _)| range.end <= text.len())
                                    .cloned()
                                    .collect();
                                div()
                                    .flex()
                                    .flex_none()
                                    .w(half)
                                    .h(px(ROW_PX))
                                    .overflow_hidden()
                                    .when_some(bg, |d, bg| d.bg(bg))
                                    .text_color(fg)
                                    .child(number)
                                    .child(div().whitespace_nowrap().child(StyledText::new(text).with_highlights(runs)))
                                    .into_any_element()
                            };
                            div()
                                .id(k)
                                .group(ROW_GROUP)
                                .flex()
                                .h(px(ROW_PX))
                                .min_w(half * 2.0 + px(1.0))
                                .w_full()
                                .when(split_starts_hunk(&model.file.rows, &model.split, k), |d| d.border_t_1().border_color(t.divider))
                                .when(chosen || marked == Some(k), |d| d.bg(t.selection))
                                .child(cell(pair.left, true, cx))
                                .child(div().flex_none().w(px(1.0)).h(px(ROW_PX)).bg(t.divider))
                                .child(cell(pair.right, false, cx))
                        })
                        .collect()
                })
                .size_full()
                .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
                .track_scroll(&self.scroll)
                .into_any_element()
            }
            None => {
                // Vue unifiée d'un diff de revue : numéro avant puis numéro après.
                let dual = model.filter(|_| columns > 1.0);
                uniform_list("code-lines-list", count, move |range, _window, cx| {
                    let t = *cx.tokens();
                    range
                        .map(|i| {
                            let line = &rows[i];
                            let (bg, fg) = tone_colors(line.tone, &t);
                            let row = &line.row;
                            let prefix = row.prefix.clone().unwrap_or_default();
                            let full: SharedString = format!("{prefix}{}", row.text).into();
                            let shift = prefix.len();
                            let chars = full.chars().count();
                            let gutter_cell = |n: Option<u32>| {
                                div()
                                    .flex_none()
                                    .w(px(gutter as f32 * char_w))
                                    .pr(px(10.0))
                                    .flex()
                                    .justify_end()
                                    .text_color(t.git_ignored)
                                    .child(n.map(|n| n.to_string()).unwrap_or_default())
                            };
                            let number = match dual.as_ref().and_then(|m| m.file.rows.get(i)) {
                                Some(source) => div().flex().flex_none().child(gutter_cell(source.old)).child(gutter_cell(source.new)),
                                None => gutter_cell(row.number),
                            };
                            let span = selection.and_then(|s| s.span(i, chars));
                            let runs: Vec<Run> = row
                                .tokens
                                .iter()
                                .flatten()
                                .map(|(r, s)| (r.start + shift..r.end + shift, *s))
                                .filter(|(r, _)| r.end <= full.len())
                                .collect();
                            div()
                                .id(i)
                                .group(ROW_GROUP)
                                .flex()
                                .h(px(ROW_PX))
                                .min_w(width)
                                .w_full()
                                .pr(px(12.0))
                                .when(row.separator, |d| d.border_t_1().border_color(t.divider))
                                .map(|d| {
                                    if marked == Some(i) {
                                        d.bg(t.selection).text_color(t.fg_soft)
                                    } else {
                                        d.when_some(bg, |d, bg| d.bg(bg)).text_color(fg)
                                    }
                                })
                                .child(match &note {
                                    Some(view) => DiffNote::button(view, i, number, selected, cx),
                                    None => number.into_any_element(),
                                })
                                .child(
                                    div()
                                        .relative()
                                        .whitespace_nowrap()
                                        // La sélection, sous le texte (la fin de ligne : une cellule).
                                        .when_some(span, |d, (from, to, newline)| {
                                            let cells = (to - from) as f32 + if newline { 1.0 } else { 0.0 };
                                            d.child(
                                                div()
                                                    .absolute()
                                                    .top_0()
                                                    .h(px(ROW_PX))
                                                    .left(px(from as f32 * char_w))
                                                    .w(px(cells * char_w))
                                                    .bg(t.selection),
                                            )
                                        })
                                        .child(div().relative().child(StyledText::new(full).with_highlights(runs))),
                                )
                        })
                        .collect()
                })
                .size_full()
                // Les lignes gardent leur largeur : défilement horizontal des longues lignes.
                .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
                .track_scroll(&self.scroll)
                .into_any_element()
            }
        };
        let list = div()
            .id("code-lines")
            .track_focus(&self.focus)
            .cursor(CursorStyle::IBeam)
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| this.selecting = false))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, _| this.selecting = false))
            .on_key_down(cx.listener(Self::on_key_down))
            .min_h_0()
            .flex_1()
            .size_full()
            .font_family(role.family)
            .text_size(text_size)
            .line_height(px(ROW_PX))
            .child(body);
        if header.is_some() || controls.is_some() || self.note.is_some() {
            // L'en-tête n'est pas focalisable ; les commandes suivent les lignes au clavier.
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .size_full()
                .children(header)
                .child(list)
                .children(controls)
                .children(self.note.clone())
                .into_any_element()
        } else {
            list.into_any_element()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn style() -> HighlightStyle {
        HighlightStyle::default()
    }

    #[test]
    fn decoupe_par_ligne() {
        let text = "ab\ncd\nef";
        // Une plage qui couvre de « b » à « e ».
        let lines = split_lines(text, &[(1..7, style())]);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].iter().map(|(r, _)| r.clone()).collect::<Vec<_>>(), vec![1..2]);
        assert_eq!(lines[1].iter().map(|(r, _)| r.clone()).collect::<Vec<_>>(), vec![0..2]);
        assert_eq!(lines[2].iter().map(|(r, _)| r.clone()).collect::<Vec<_>>(), vec![0..1]);
    }

    fn line(prefix: Option<&str>, text: &str) -> CodeLine {
        CodeLine {
            row: CodeRow { number: None, text: text.into(), tokens: None, prefix: prefix.map(Into::into), separator: false },
            tone: None,
        }
    }

    #[test]
    fn selection_sur_plusieurs_lignes() {
        let rows = vec![line(Some("+ "), "alpha"), line(None, "beta"), line(None, "gamma")];
        // De « pha » (après le repère) jusqu'à « ga ».
        let sel = Selection { anchor: (2, 2), head: (0, 4) };
        assert_eq!(selected_text(&rows, &sel), "pha\nbeta\nga");
        assert_eq!(sel.span(1, 4), Some((0, 4, true)));
        assert_eq!(sel.span(2, 5), Some((0, 2, false)));
        assert_eq!(Selection { anchor: (1, 1), head: (1, 1) }.span(1, 4), None);
    }

    #[test]
    fn mot_sous_le_curseur() {
        assert_eq!(word_at("let foo_bar = 1;", 6), (4, 11));
        assert_eq!(word_at("a = b", 2), (2, 3));
        assert_eq!(word_at("abc", 3), (0, 3));
        assert_eq!(word_at("", 0), (0, 0));
    }

    #[test]
    fn langage_d_un_chemin() {
        assert_eq!(path_language("src/main.rs"), Some("rust"));
        assert_eq!(path_language("Makefile"), Some("make"));
        assert_eq!(path_language("a.unknown"), None);
    }
}
