//! Éditeur de code (editor/buffers.ts, extensions CodeMirror de l'original) : police et
//! hauteur de ligne des réglages, ligne active, crochets assortis, occurrences de la
//! sélection, commandes de lignes (commentaire, déplacer, copier, supprimer), occurrences
//! (Ctrl+D, Ctrl+Maj+L), pliage, recherche suivante (F3), complétion par mots sans LSP, et
//! un historique d'annulation par vue (AC-4.2) : Ctrl+Z dans une vue n'annule que les
//! frappes faites dans cette vue, même quand une autre vue du fichier a écrit depuis.
//!
//! La logique pure (lignes, commentaires, mots, historique) est hors des vues et testée.

use std::collections::{HashMap, HashSet, VecDeque};
use std::ops::Range;
use std::rc::Rc;
use std::time::{Duration, Instant};

use anyhow::Result;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::input::{
    CompletionProvider, Editor, EditorState, InputEditsEvent, RangeDecoration, RangeDecorationCollection,
    RangeDecorationStyle, Redo, Rope, ShowCompletions, Undo,
};
use gpui_kit::{
    Action, AnyElement, App, Div, Entity, EntityId, Focusable, Global, Hsla, InteractiveElement, IntoElement,
    ParentElement, Styled, Subscription, Task, WeakEntity, Window, actions, div, px,
};
use inser_ui::TokensExt;
use inser_ui::settings::SettingsHandle;
use inser_ui::workspace::FileKey;
use lsp_types::{CompletionContext, CompletionItem, CompletionItemKind, CompletionResponse};

actions!(
    inser_code,
    [
        /// Ctrl+/ : commenter ou décommenter les lignes.
        ToggleComment,
        /// Alt+↑ / Alt+↓ : déplacer les lignes.
        MoveLineUp,
        MoveLineDown,
        /// Maj+Alt+↑ / Maj+Alt+↓ : copier les lignes.
        CopyLineUp,
        CopyLineDown,
        /// Ctrl+Maj+K : supprimer les lignes.
        DeleteLine,
        /// Ctrl+D : ajouter l'occurrence suivante à la sélection.
        SelectNextOccurrence,
        /// Ctrl+Maj+L : sélectionner toutes les occurrences.
        SelectAllOccurrences,
        /// Ctrl+Maj+[ / Ctrl+Maj+] : plier, déplier ; Ctrl+Alt+[ / ] : tout.
        Fold,
        Unfold,
        FoldAll,
        UnfoldAll,
        /// F3 / Maj+F3 : occurrence suivante / précédente de la recherche.
        FindNext,
        FindPrevious,
    ]
);

pub mod selection;
pub use selection::{SelectionSpan, selection_message, selection_span};

/// Contexte des raccourcis : l'éditeur de code de gpui-component.
const CONTEXT: &str = "Input";
/// Délai de regroupement des frappes dans une même étape d'annulation (newGroupDelay).
const GROUP_DELAY: Duration = Duration::from_millis(500);
/// Distance maximale de recherche du crochet assorti (maxScanDistance de CodeMirror).
const BRACKET_SCAN: usize = 10_000;
/// Occurrences de la sélection surlignées au plus (maxMatches).
const MAX_MATCHES: usize = 100;
/// Étapes d'annulation gardées par vue.
const MAX_STEPS: usize = 500;

// --- Logique pure -------------------------------------------------------------------------

/// Une modification à appliquer : remplacer `range` par `text`, puis sélectionner
/// `selection` (dans le texte obtenu).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextEdit {
    pub range: Range<usize>,
    pub text: String,
    pub selection: Range<usize>,
}

fn line_start(text: &str, i: usize) -> usize {
    text[..i].rfind('\n').map_or(0, |p| p + 1)
}

fn line_end(text: &str, i: usize) -> usize {
    text[i..].find('\n').map_or(text.len(), |p| i + p)
}

/// Lignes couvertes par la sélection : début de la première, fin de la dernière (sans
/// son saut de ligne). Une sélection qui finit au début d'une ligne ne la prend pas.
pub fn line_block(text: &str, sel: &Range<usize>) -> (usize, usize) {
    let start = line_start(text, sel.start);
    let mut last = sel.end;
    if sel.end > sel.start && last > start && line_start(text, last) == last {
        last -= 1;
    }
    (start, line_end(text, last.max(start)))
}

/// Jetons de commentaire d'un langage (grammaire) : ligne, sinon bloc.
pub fn comment_tokens(grammar: &str) -> (Option<&'static str>, Option<(&'static str, &'static str)>) {
    match grammar {
        "rust" | "javascript" | "typescript" | "tsx" => (Some("//"), Some(("/*", "*/"))),
        "python" | "make" => (Some("#"), None),
        "css" => (None, Some(("/*", "*/"))),
        "html" | "markdown" => (None, Some(("<!--", "-->"))),
        _ => (None, None),
    }
}

fn leading_ws(line: &str) -> usize {
    line.len() - line.trim_start_matches([' ', '\t']).len()
}

/// Commente ou décommente les lignes de la sélection (toggleLineComment) : toutes
/// commentées, le jeton est retiré ; sinon il est ajouté à l'indentation commune.
pub fn toggle_line_comment(text: &str, sel: &Range<usize>, token: &str) -> Option<TextEdit> {
    let (s, e) = line_block(text, sel);
    let lines: Vec<&str> = text[s..e].split('\n').collect();
    let filled: Vec<&&str> = lines.iter().filter(|l| !l.trim().is_empty()).collect();
    let blank_only = filled.is_empty();
    let commented = !blank_only && filled.iter().all(|l| l[leading_ws(l)..].starts_with(token));
    let indent = if blank_only { 0 } else { filled.iter().map(|l| leading_ws(l)).min().unwrap_or(0) };
    // Par ligne : (début de la ligne dans le texte d'origine, colonne, retiré, ajouté).
    let mut out = String::new();
    let mut ops: Vec<(usize, usize, usize, usize)> = Vec::new();
    let mut at = s;
    for (i, line) in lines.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        if commented && !line.trim().is_empty() {
            let col = leading_ws(line);
            let mut removed = token.len();
            if line[col + removed..].starts_with(' ') {
                removed += 1;
            }
            out.push_str(&line[..col]);
            out.push_str(&line[col + removed..]);
            ops.push((at, col, removed, 0));
        } else if !commented && (blank_only || !line.trim().is_empty()) {
            let col = indent.min(line.len());
            out.push_str(&line[..col]);
            out.push_str(token);
            out.push(' ');
            out.push_str(&line[col..]);
            ops.push((at, col, 0, token.len() + 1));
        } else {
            out.push_str(line);
        }
        at += line.len() + 1;
    }
    let map = |p: usize| -> usize {
        let mut delta: isize = 0;
        for &(ls, col, removed, added) in &ops {
            let k = ls + col;
            if p < k {
                break;
            }
            if added > 0 {
                delta += added as isize;
            } else if p >= k + removed {
                delta -= removed as isize;
            } else {
                delta -= (p - k) as isize;
            }
        }
        (p as isize + delta).max(0) as usize
    };
    let selection = map(sel.start)..map(sel.end);
    Some(TextEdit { range: s..e, text: out, selection })
}

/// Commente ou décommente un bloc (langages sans commentaire de ligne).
pub fn toggle_block_comment(text: &str, sel: &Range<usize>, open: &str, close: &str) -> Option<TextEdit> {
    let (s, e) = line_block(text, sel);
    let from = s + leading_ws(&text[s..e]);
    let to = s + text[s..e].trim_end().len();
    if from > to {
        return None;
    }
    let inner = &text[from..to];
    if inner.starts_with(open) && inner.ends_with(close) && inner.len() >= open.len() + close.len() {
        let mut body = &inner[open.len()..inner.len() - close.len()];
        let lead = usize::from(body.starts_with(' '));
        body = &body[lead..];
        let trail = usize::from(body.ends_with(' '));
        body = &body[..body.len() - trail];
        let cut = open.len() + lead;
        let clip = |p: usize| p.saturating_sub(from).saturating_sub(cut).min(body.len()) + from;
        return Some(TextEdit { range: from..to, text: body.to_string(), selection: clip(sel.start)..clip(sel.end) });
    }
    let added = open.len() + 1;
    let shift = |p: usize| if p >= from { p + added } else { p };
    Some(TextEdit { range: from..to, text: format!("{open} {inner} {close}"), selection: shift(sel.start)..shift(sel.end) })
}

/// Déplace les lignes de la sélection d'une ligne (moveLineUp / moveLineDown).
pub fn move_lines(text: &str, sel: &Range<usize>, up: bool) -> Option<TextEdit> {
    let (s, e) = line_block(text, sel);
    let block = &text[s..e];
    if up {
        if s == 0 {
            return None;
        }
        let prev_s = line_start(text, s - 1);
        let prev = &text[prev_s..s - 1];
        let shift = prev.len() + 1;
        Some(TextEdit { range: prev_s..e, text: format!("{block}\n{prev}"), selection: sel.start - shift..sel.end - shift })
    } else {
        if e >= text.len() {
            return None;
        }
        let next_e = line_end(text, e + 1);
        let next = &text[e + 1..next_e];
        let shift = next.len() + 1;
        Some(TextEdit { range: s..next_e, text: format!("{next}\n{block}"), selection: sel.start + shift..sel.end + shift })
    }
}

/// Copie les lignes de la sélection au-dessus ou au-dessous (copyLineUp / copyLineDown) :
/// la sélection suit la copie du sens demandé.
pub fn copy_lines(text: &str, sel: &Range<usize>, up: bool) -> TextEdit {
    let (s, e) = line_block(text, sel);
    let block = &text[s..e];
    let shift = if up { 0 } else { block.len() + 1 };
    TextEdit { range: e..e, text: format!("\n{block}"), selection: sel.start + shift..sel.end + shift }
}

/// Supprime les lignes de la sélection (deleteLine).
pub fn delete_lines(text: &str, sel: &Range<usize>) -> TextEdit {
    let (s, e) = line_block(text, sel);
    if e < text.len() {
        TextEdit { range: s..e + 1, text: String::new(), selection: s..s }
    } else if s > 0 {
        let c = line_start(text, s - 1);
        TextEdit { range: s - 1..e, text: String::new(), selection: c..c }
    } else {
        TextEdit { range: s..e, text: String::new(), selection: s..s }
    }
}

pub fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Mot autour d'une position, s'il y en a un.
pub fn word_at(text: &str, i: usize) -> Option<Range<usize>> {
    let start = text[..i].char_indices().rev().take_while(|(_, c)| is_word_char(*c)).last().map_or(i, |(p, _)| p);
    let end = text[i..].char_indices().find(|(_, c)| !is_word_char(*c)).map_or(text.len(), |(p, _)| i + p);
    (start < end).then_some(start..end)
}

/// Occurrence suivante de `needle` à partir de `from`, en repartant du début.
pub fn next_occurrence(text: &str, needle: &str, from: usize) -> Option<Range<usize>> {
    if needle.is_empty() {
        return None;
    }
    let from = from.min(text.len());
    let hit = text[from..].find(needle).map(|p| from + p).or_else(|| text.find(needle))?;
    Some(hit..hit + needle.len())
}

/// Toutes les occurrences de `needle`, sans chevauchement.
pub fn all_occurrences(text: &str, needle: &str, limit: usize) -> Vec<Range<usize>> {
    if needle.is_empty() {
        return Vec::new();
    }
    text.match_indices(needle).take(limit).map(|(p, _)| p..p + needle.len()).collect()
}

fn bracket_pair(c: char) -> Option<(char, bool)> {
    Some(match c {
        '(' => (')', true),
        '[' => (']', true),
        '{' => ('}', true),
        ')' => ('(', false),
        ']' => ('[', false),
        '}' => ('{', false),
        _ => return None,
    })
}

/// Crochet assorti du crochet à `at` (décalage d'octet), en restant sous `limit` octets.
fn scan_match(text: &str, at: usize, limit: usize) -> Option<Range<usize>> {
    let c = text[at..].chars().next()?;
    let (other, forward) = bracket_pair(c)?;
    let mut depth = 0usize;
    if forward {
        for (p, ch) in text[at..].char_indices() {
            if p > limit {
                break;
            }
            if ch == c {
                depth += 1;
            } else if ch == other {
                depth -= 1;
                if depth == 0 {
                    return Some(at + p..at + p + ch.len_utf8());
                }
            }
        }
    } else {
        for (p, ch) in text[..at + c.len_utf8()].char_indices().rev() {
            if at - p > limit {
                break;
            }
            if ch == c {
                depth += 1;
            } else if ch == other {
                depth -= 1;
                if depth == 0 {
                    return Some(p..p + ch.len_utf8());
                }
            }
        }
    }
    None
}

/// Crochets assortis autour du curseur (bracketMatching) : le crochet avant le curseur,
/// sinon celui après.
pub fn matching_brackets(text: &str, cursor: usize) -> Option<(Range<usize>, Range<usize>)> {
    let before = text[..cursor].chars().next_back().map(|c| cursor - c.len_utf8());
    let candidates = before.into_iter().chain((cursor < text.len()).then_some(cursor));
    for at in candidates {
        if let Some(m) = scan_match(text, at, BRACKET_SCAN) {
            let len = text[at..].chars().next().map_or(1, char::len_utf8);
            return Some((at..at + len, m));
        }
    }
    None
}

/// Mots du document qui commencent par `prefix` (completeAnyWord), sans le mot en cours.
pub fn collect_words(text: &str, prefix: &str, limit: usize) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let lower = prefix.to_lowercase();
    for word in text.split(|c: char| !is_word_char(c)) {
        if word.chars().count() < 2 || word == prefix || word.chars().next().is_some_and(|c| c.is_ascii_digit()) {
            continue;
        }
        if !word.to_lowercase().starts_with(&lower) || !seen.insert(word) {
            continue;
        }
        out.push(word.to_string());
        if out.len() >= limit {
            break;
        }
    }
    out.sort();
    out
}

// --- Historique par vue ---------------------------------------------------------------------

/// Une modification enregistrée : `old` remplacé par `new` à `start` (octets).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub start: usize,
    pub old: String,
    pub new: String,
}

/// La plage `r` après la modification `c` ; `None` si elle la chevauche (conflit).
pub fn map_range(r: Range<usize>, c: &Change) -> Option<Range<usize>> {
    let (s, old_end) = (c.start, c.start + c.old.len());
    let pure_insert_inside = c.old.is_empty() && s > r.start && s < r.end;
    if s >= r.end && !(c.old.is_empty() && s == r.start && r.start == r.end) && !pure_insert_inside {
        Some(r)
    } else if old_end <= r.start {
        let shift = c.new.len() as isize - c.old.len() as isize;
        Some((r.start as isize + shift) as usize..(r.end as isize + shift) as usize)
    } else {
        None
    }
}

/// Annule `changes[span]` sur `current`, en suivant les modifications faites depuis
/// (`changes[span.end..]`) : rend une seule modification à appliquer, ou `None` si rien
/// ne s'applique plus (tout est en conflit).
pub fn revert(changes: &[Change], span: Range<usize>, current: &str) -> Option<Change> {
    let mut doc = current.to_string();
    let mut applied: Vec<Change> = Vec::new();
    for k in span.clone().rev() {
        let c = &changes[k];
        let mut r = Some(c.start..c.start + c.new.len());
        for d in changes[k + 1..].iter().chain(applied.iter()) {
            r = r.and_then(|r| map_range(r, d));
        }
        let Some(r) = r else { continue };
        if doc.get(r.clone()) != Some(c.new.as_str()) {
            continue;
        }
        doc.replace_range(r.clone(), &c.old);
        applied.push(Change { start: r.start, old: c.new.clone(), new: c.old.clone() });
    }
    if applied.is_empty() {
        return None;
    }
    Some(diff_change(current, &doc))
}

/// La plus petite modification qui mène de `a` à `b`.
pub fn diff_change(a: &str, b: &str) -> Change {
    let mut p = a.bytes().zip(b.bytes()).take_while(|(x, y)| x == y).count();
    while !a.is_char_boundary(p) || !b.is_char_boundary(p) {
        p -= 1;
    }
    let max_s = a.len().min(b.len()) - p;
    let mut s = a.bytes().rev().zip(b.bytes().rev()).take(max_s).take_while(|(x, y)| x == y).count();
    while !a.is_char_boundary(a.len() - s) || !b.is_char_boundary(b.len() - s) {
        s -= 1;
    }
    Change { start: p, old: a[p..a.len() - s].to_string(), new: b[p..b.len() - s].to_string() }
}

/// Une étape d'annulation : des modifications consécutives du journal.
#[derive(Clone, Debug, PartialEq)]
struct Step {
    span: Range<usize>,
}

#[derive(Default)]
struct Stacks {
    undo: Vec<Step>,
    redo: Vec<Step>,
    last: Option<Instant>,
}

/// Historique d'un fichier : journal de toutes les modifications de ses vues, et les
/// étapes de chaque vue.
#[derive(Default)]
struct FileHistory {
    log: Vec<Change>,
    /// Texte après la dernière modification connue.
    text: Option<Rope>,
    views: HashMap<EntityId, Stacks>,
    /// Modifications appliquées par l'annulation, attendues en retour de leur vue.
    expected: HashMap<EntityId, VecDeque<(usize, String)>>,
    /// Compteur des modifications (rafraîchit les décorations).
    version: u64,
}

impl FileHistory {
    fn reset(&mut self, text: Option<Rope>) {
        self.log.clear();
        self.views.values_mut().for_each(|s| *s = Stacks::default());
        self.expected.clear();
        self.text = text;
    }
}

fn typing_like(c: &Change) -> bool {
    let small = |s: &str| s.chars().count() <= 1 && !s.contains('\n');
    (c.old.is_empty() && small(&c.new)) || (c.new.is_empty() && small(&c.old))
}

// --- Vues ---------------------------------------------------------------------------------

struct ViewExtra {
    file: FileKey,
    brackets: RangeDecorationCollection,
    matches: RangeDecorationCollection,
    /// Dernier état décoré : sélection, version du texte, crochets actifs.
    last: Option<(Range<usize>, u64, bool)>,
    /// Ctrl+D : dernière occurrence ajoutée.
    occurrence: Option<Range<usize>>,
    _observe: Subscription,
}

#[derive(Default)]
struct CodeEditors {
    views: HashMap<EntityId, ViewExtra>,
    histories: HashMap<FileKey, FileHistory>,
    ready: bool,
}

impl Global for CodeEditors {}

fn registry(cx: &mut App) -> &mut CodeEditors {
    if !cx.has_global::<CodeEditors>() {
        cx.set_global(CodeEditors::default());
    }
    cx.global_mut::<CodeEditors>()
}

/// Raccourcis de l'éditeur (keymaps CodeMirror de l'original), posés une fois.
fn ensure_init(cx: &mut App) {
    if registry(cx).ready {
        return;
    }
    registry(cx).ready = true;
    // Écrits comme sous Windows : Cmd remplace Ctrl sous macOS, sauf Ctrl+Espace (`inser_ui::keys`).
    use inser_ui::keys::binding;
    let keys = [
        binding("ctrl-/", ToggleComment, Some(CONTEXT), cx),
        binding("alt-up", MoveLineUp, Some(CONTEXT), cx),
        binding("alt-down", MoveLineDown, Some(CONTEXT), cx),
        binding("shift-alt-up", CopyLineUp, Some(CONTEXT), cx),
        binding("shift-alt-down", CopyLineDown, Some(CONTEXT), cx),
        binding("ctrl-shift-k", DeleteLine, Some(CONTEXT), cx),
        binding("ctrl-d", SelectNextOccurrence, Some(CONTEXT), cx),
        binding("ctrl-shift-l", SelectAllOccurrences, Some(CONTEXT), cx),
        binding("ctrl-shift-[", Fold, Some(CONTEXT), cx),
        binding("ctrl-shift-]", Unfold, Some(CONTEXT), cx),
        binding("ctrl-alt-[", FoldAll, Some(CONTEXT), cx),
        binding("ctrl-alt-]", UnfoldAll, Some(CONTEXT), cx),
        binding("ctrl-space", ShowCompletions, Some(CONTEXT), cx),
        binding("ctrl-shift-z", Redo, Some(CONTEXT), cx),
        binding("f3", FindNext, Some(CONTEXT), cx),
        binding("shift-f3", FindPrevious, Some(CONTEXT), cx),
    ];
    cx.bind_keys(keys);
}

/// Ligne active du thème de l'éditeur selon le réglage « Surligner la ligne active »
/// (le thème est commun à toutes les vues, comme le réglage).
fn sync_active_line(cx: &mut App) {
    use gpui_kit::component::Theme;
    let want: Option<Hsla> = SettingsHandle::current(cx).highlight_active_line.then(|| cx.tokens().line.into());
    if Theme::global(cx).highlight_theme.style.editor_active_line == want {
        return;
    }
    let theme = Theme::global_mut(cx);
    let mut highlight = (*theme.highlight_theme).clone();
    highlight.style.editor_active_line = want;
    theme.highlight_theme = std::sync::Arc::new(highlight);
}

/// Taille de police et hauteur de ligne de l'éditeur (Réglages → Éditeur).
pub fn font_metrics(cx: &App) -> (f32, f32) {
    let s = SettingsHandle::current(cx);
    let size = s.editor_font_size as f32;
    (size, (s.editor_font_size * s.editor_line_height).round() as f32)
}

type Command = fn(&Entity<EditorState>, &mut Window, &mut App);

/// Une commande de l'éditeur sur la vue `view`.
fn command<A: Action>(d: Div, view: &WeakEntity<EditorState>, f: Command) -> Div {
    let view = view.clone();
    d.on_action(move |_: &A, window, cx| {
        if let Some(view) = view.upgrade() {
            f(&view, window, cx);
        }
    })
}

/// Annuler / rétablir : pris avant l'éditeur (historique par vue), seulement quand
/// l'éditeur lui-même a le focus (pas son champ de recherche).
fn history_key<A: Action>(d: Div, view: &WeakEntity<EditorState>, file: &FileKey, redo: bool) -> Div {
    let (view, file) = (view.clone(), file.clone());
    d.capture_action(move |_: &A, window, cx| {
        if let Some(view) = view.upgrade()
            && view.focus_handle(cx).is_focused(window)
        {
            cx.stop_propagation();
            undo_redo(&view, &file, redo, window, cx);
        }
    })
}

/// L'éditeur de code d'une vue, avec ses commandes et ses décorations.
pub fn render(view: &Entity<EditorState>, file: &FileKey, cx: &mut App) -> AnyElement {
    ensure_init(cx);
    sync_active_line(cx);
    attach(view, file, cx);
    let (size, line) = font_metrics(cx);
    let v = view.downgrade();
    let mut d = div().size_full();
    d = history_key::<Undo>(d, &v, file, false);
    d = history_key::<Redo>(d, &v, file, true);
    d = command::<ToggleComment>(d, &v, toggle_comment);
    d = command::<MoveLineUp>(d, &v, |v, w, cx| line_command(v, w, cx, |t, s| move_lines(t, s, true)));
    d = command::<MoveLineDown>(d, &v, |v, w, cx| line_command(v, w, cx, |t, s| move_lines(t, s, false)));
    d = command::<CopyLineUp>(d, &v, |v, w, cx| line_command(v, w, cx, |t, s| Some(copy_lines(t, s, true))));
    d = command::<CopyLineDown>(d, &v, |v, w, cx| line_command(v, w, cx, |t, s| Some(copy_lines(t, s, false))));
    d = command::<DeleteLine>(d, &v, |v, w, cx| line_command(v, w, cx, |t, s| Some(delete_lines(t, s))));
    d = command::<SelectNextOccurrence>(d, &v, select_next_occurrence);
    d = command::<SelectAllOccurrences>(d, &v, select_all_occurrences);
    d = command::<Fold>(d, &v, |v, _, cx| fold_here(v, true, cx));
    d = command::<Unfold>(d, &v, |v, _, cx| fold_here(v, false, cx));
    d = command::<FoldAll>(d, &v, |v, _, cx| v.update(cx, |s, cx| s.fold_all(cx)));
    d = command::<UnfoldAll>(d, &v, |v, _, cx| v.update(cx, |s, cx| s.unfold_all(cx)));
    d = command::<FindNext>(d, &v, |v, _, cx| find_step(v, true, cx));
    d = command::<FindPrevious>(d, &v, |v, _, cx| find_step(v, false, cx));
    d = command::<inser_ui::actions::AddToMessage>(d, &v, add_to_message);
    d.child(
        Editor::new(view)
            // VS Code : le texte commence sous le fil d'Ariane (`editor.padding.top` à 0).
            .with_size(gpui_kit::component::Size::XSmall)
            .bordered(false)
            .appearance(false)
            .h_full()
            .font_family(inser_ui::fonts::editor_family())
            .text_size(px(size))
            .line_height(px(line)),
    )
    .into_any_element()
}

/// Décorations et complétion d'une vue, installées à son premier affichage.
fn attach(view: &Entity<EditorState>, file: &FileKey, cx: &mut App) {
    let id = view.entity_id();
    if registry(cx).views.contains_key(&id) {
        return;
    }
    let (brackets, matches) = view.update(cx, |s, cx| {
        // Complétion par mots du document quand aucun serveur de langage n'en fournit
        // (le LSP, attaché ensuite, la remplace).
        if s.lsp().completion_provider.is_none() {
            s.lsp_mut().completion_provider = Some(Rc::new(WordCompletion));
        }
        (s.create_range_decorations_collection(Vec::new(), cx), s.create_range_decorations_collection(Vec::new(), cx))
    });
    let observe = App::observe(cx, view, |view, cx| refresh(&view, cx));
    cx.observe_release(view, move |_, cx| forget(id, cx)).detach();
    let text = view.read(cx).text().clone();
    let r = registry(cx);
    let history = r.histories.entry(file.clone()).or_default();
    if history.text.is_none() {
        history.text = Some(text);
    }
    history.views.entry(id).or_default();
    r.views.insert(id, ViewExtra { file: file.clone(), brackets, matches, last: None, occurrence: None, _observe: observe });
    refresh(view, cx);
}

fn forget(id: EntityId, cx: &mut App) {
    let r = registry(cx);
    let Some(extra) = r.views.remove(&id) else { return };
    let file = extra.file;
    let still = r.views.values().any(|v| v.file == file);
    if let Some(h) = r.histories.get_mut(&file) {
        // La vue restante reprend l'historique de la vue fermée si elle n'en a pas
        // (`inherit` de l'original).
        let gone = h.views.remove(&id);
        h.expected.remove(&id);
        if let Some(gone) = gone
            && let Some(heir) = h.views.values_mut().find(|s| s.undo.is_empty() && s.redo.is_empty())
        {
            *heir = gone;
        }
    }
    if !still {
        r.histories.remove(&file);
    }
}

/// Crochets assortis et occurrences de la sélection, recalculés quand la sélection ou
/// le texte change.
fn refresh(view: &Entity<EditorState>, cx: &mut App) {
    let id = view.entity_id();
    let settings = SettingsHandle::current(cx);
    let (sel, text) = {
        let s = view.read(cx);
        (s.selected_range(), s.text().clone())
    };
    let r = registry(cx);
    let Some(extra) = r.views.get(&id) else { return };
    let version = r.histories.get(&extra.file).map_or(0, |h| h.version);
    let key = (sel.clone(), version, settings.bracket_matching);
    if extra.last.as_ref() == Some(&key) {
        return;
    }
    let (brackets, matches) = (extra.brackets.clone(), extra.matches.clone());
    if let Some(extra) = registry(cx).views.get_mut(&id) {
        extra.last = Some(key);
    }
    // Hors rendu, la dernière fenêtre peinte peut être celle des agents.
    let t = *inser_ui::InserTheme::get(cx).of(inser_ui::appearance::Surface::Editor);
    // Crochets : fenêtre autour du curseur.
    let mut marks = Vec::new();
    if settings.bracket_matching && sel.is_empty() {
        let from = text.floor_char_boundary(sel.end.saturating_sub(BRACKET_SCAN));
        let to = text.ceil_char_boundary((sel.end + BRACKET_SCAN).min(text.len()));
        let window_text = text.slice(from..to).to_string();
        if let Some((a, b)) = matching_brackets(&window_text, sel.end - from) {
            let color: Hsla = t.fg_faint.into();
            for range in [a, b] {
                marks.push(RangeDecoration::new(range.start + from..range.end + from).with_color(color));
            }
        }
    }
    brackets.set(marks, cx);
    // Occurrences de la sélection (highlightSelectionMatches) : sélection sur une ligne.
    let mut found = Vec::new();
    if !sel.is_empty() && sel.len() <= 200 {
        let needle = text.slice(sel.clone()).to_string();
        if !needle.contains('\n') && !needle.trim().is_empty() {
            let color: Hsla = t.panel_active.into();
            let all = text.to_string();
            for m in all_occurrences(&all, &needle, MAX_MATCHES) {
                if m != sel {
                    found.push(RangeDecoration::new(m).with_style(RangeDecorationStyle::Fill).with_color(color));
                }
            }
        }
    }
    matches.set(found, cx);
}

// --- Historique : enregistrement et annulation ----------------------------------------------

/// Une modification d'une vue (appelé par le store pour chaque `InputEditsEvent`).
/// `echo` : recopie d'une autre vue ; `external` : rechargement depuis le disque (dans le
/// journal, mais pas une étape d'annulation).
pub fn record_edits(file: &FileKey, source: EntityId, ev: &InputEditsEvent, echo: bool, external: bool, cx: &mut App) {
    let r = registry(cx);
    let Some(h) = r.histories.get_mut(file) else { return };
    h.version += 1;
    if echo {
        return;
    }
    // Retour d'une annulation appliquée par `undo_redo` : déjà dans le journal.
    if let [(edit, after)] = ev.edits()
        && let Some(queue) = h.expected.get_mut(&source)
        && let Some((start, text)) = queue.front()
    {
        let inserted = after.slice(edit.start_byte..edit.new_end_byte).to_string();
        if *start == edit.start_byte && *text == inserted {
            queue.pop_front();
            h.text = Some(after.clone());
            return;
        }
        queue.clear();
    }
    let mut changes = Vec::new();
    for (edit, after) in ev.edits() {
        let (start, old_end, new_end) = (edit.start_byte, edit.old_end_byte, edit.new_end_byte);
        let consistent = h.text.as_ref().is_some_and(|prev| {
            old_end <= prev.len() && prev.len() + (new_end - start) == after.len() + (old_end - start)
        });
        if !consistent {
            // Texte changé hors des événements (rechargement) : l'historique repart.
            h.reset(Some(after.clone()));
            return;
        }
        let old = h.text.as_ref().map(|p| p.slice(start..old_end).to_string()).unwrap_or_default();
        let new = after.slice(start..new_end).to_string();
        h.text = Some(after.clone());
        changes.push(Change { start, old, new });
    }
    if changes.is_empty() {
        return;
    }
    let first = h.log.len();
    let merge_with_last = changes.len() == 1 && typing_like(&changes[0]) && h.log.last().is_some_and(typing_like);
    h.log.extend(changes);
    let end = h.log.len();
    if external {
        return;
    }
    let now = Instant::now();
    let stacks = h.views.entry(source).or_default();
    stacks.redo.clear();
    let mergeable = merge_with_last
        && stacks.last.is_some_and(|t| now.duration_since(t) < GROUP_DELAY)
        && stacks.undo.last().is_some_and(|s| s.span.end == first);
    if mergeable && let Some(top) = stacks.undo.last_mut() {
        top.span.end = end;
    } else {
        stacks.undo.push(Step { span: first..end });
        if stacks.undo.len() > MAX_STEPS {
            stacks.undo.remove(0);
        }
    }
    stacks.last = Some(now);
}

/// Ctrl+Z / Ctrl+Y dans une vue : annule (rétablit) sa dernière étape.
fn undo_redo(view: &Entity<EditorState>, file: &FileKey, redo: bool, window: &mut Window, cx: &mut App) {
    let id = view.entity_id();
    let current = view.read(cx).text().clone();
    let r = registry(cx);
    let Some(h) = r.histories.get_mut(file) else { return };
    if h.text.as_ref() != Some(&current) {
        h.reset(Some(current));
        return;
    }
    let Some(stacks) = h.views.get_mut(&id) else { return };
    let mut change = None;
    while change.is_none() {
        let step = if redo { stacks.redo.pop() } else { stacks.undo.pop() };
        let Some(step) = step else { break };
        change = revert(&h.log, step.span, &current.to_string());
    }
    let Some(change) = change else { return };
    let at = h.log.len();
    h.log.push(change.clone());
    let stacks = h.views.entry(id).or_default();
    let step = Step { span: at..at + 1 };
    if redo {
        stacks.undo.push(step);
    } else {
        stacks.redo.push(step);
    }
    stacks.last = None;
    h.expected.entry(id).or_default().push_back((change.start, change.new.clone()));
    view.update(cx, |s, cx| {
        s.set_selected_range(change.start..change.start + change.old.len(), cx);
        s.replace(change.new.clone(), window, cx);
    });
}

// --- Commandes ------------------------------------------------------------------------------

fn apply_edit(view: &Entity<EditorState>, edit: TextEdit, window: &mut Window, cx: &mut App) {
    view.update(cx, |s, cx| {
        s.set_selected_range(edit.range.clone(), cx);
        s.replace(edit.text.clone(), window, cx);
        s.set_selected_range(edit.selection.clone(), cx);
    });
}

fn line_command(
    view: &Entity<EditorState>,
    window: &mut Window,
    cx: &mut App,
    f: impl FnOnce(&str, &Range<usize>) -> Option<TextEdit>,
) {
    let (text, sel) = {
        let s = view.read(cx);
        (s.text().to_string(), s.selected_range())
    };
    if let Some(edit) = f(&text, &sel) {
        apply_edit(view, edit, window, cx);
    }
}

fn file_of(view: &Entity<EditorState>, cx: &mut App) -> Option<FileKey> {
    registry(cx).views.get(&view.entity_id()).map(|v| v.file.clone())
}

fn toggle_comment(view: &Entity<EditorState>, window: &mut Window, cx: &mut App) {
    let Some(file) = file_of(view, cx) else { return };
    let (line, block) = comment_tokens(crate::languages::grammar_of(&file.path));
    line_command(view, window, cx, |t, s| match (line, block) {
        (Some(token), _) => toggle_line_comment(t, s, token),
        (None, Some((open, close))) => toggle_block_comment(t, s, open, close),
        _ => None,
    });
}

fn select_next_occurrence(view: &Entity<EditorState>, _: &mut Window, cx: &mut App) {
    let id = view.entity_id();
    let (text, sel) = {
        let s = view.read(cx);
        (s.text().to_string(), s.selected_range())
    };
    if sel.is_empty() {
        if let Some(w) = word_at(&text, sel.start) {
            view.update(cx, |s, cx| s.set_selected_range(w.clone(), cx));
            if let Some(e) = registry(cx).views.get_mut(&id) {
                e.occurrence = Some(w);
            }
        }
        return;
    }
    let needle = text[sel.clone()].to_string();
    let last = registry(cx).views.get(&id).and_then(|e| e.occurrence.clone());
    let from = last.filter(|l| text.get(l.clone()) == Some(needle.as_str())).map_or(sel.end, |l| l.end.max(sel.end));
    let Some(next) = next_occurrence(&text, &needle, from) else { return };
    if next == sel {
        return;
    }
    view.update(cx, |s, cx| s.add_selection(next.clone(), cx));
    if let Some(e) = registry(cx).views.get_mut(&id) {
        e.occurrence = Some(next);
    }
}

fn select_all_occurrences(view: &Entity<EditorState>, _: &mut Window, cx: &mut App) {
    let (text, sel) = {
        let s = view.read(cx);
        (s.text().to_string(), s.selected_range())
    };
    let range = if sel.is_empty() { word_at(&text, sel.start) } else { Some(sel) };
    let Some(range) = range else { return };
    let all = all_occurrences(&text, &text[range.clone()], 10_000);
    view.update(cx, |s, cx| {
        let mut first = true;
        for m in all {
            if first {
                s.set_selected_range(m, cx);
                first = false;
            } else {
                s.add_selection(m, cx);
            }
        }
    });
}

/// « Ajouter au message » : la sélection principale du tampon tel qu'il est affiché (non
/// sauvegardé compris), émise vers le mode Agents. Sans sélection, rien n'est émis.
fn add_to_message(view: &Entity<EditorState>, window: &mut Window, cx: &mut App) {
    let Some(file) = file_of(view, cx) else { return };
    let (text, sel) = {
        let s = view.read(cx);
        (s.text().to_string(), s.selected_range())
    };
    let Some(span) = selection_span(&text, &sel) else { return };
    let message = selection_message(&file, span, cx);
    window.dispatch_action(Box::new(message), cx);
}

/// Plie (déplie) la région la plus intérieure qui contient la ligne du curseur.
fn fold_here(view: &Entity<EditorState>, fold: bool, cx: &mut App) {
    view.update(cx, |s, cx| {
        let line = s.cursor_position().line as usize;
        let map = s.display_map();
        let target = s
            .fold_candidates()
            .iter()
            .filter(|f| f.start_line <= line && line <= f.end_line && map.is_folded_at(f.start_line) != fold)
            .max_by_key(|f| f.start_line)
            .map(|f| f.start_line);
        if let Some(start) = target {
            s.set_folded(start, fold, cx);
        }
    });
}

/// F3 / Maj+F3 : occurrence suivante ou précédente ; sans recherche, ouvre le panneau.
fn find_step(view: &Entity<EditorState>, next: bool, cx: &mut App) {
    view.update(cx, |s, cx| {
        if s.search_session().is_active() {
            if next {
                s.next_search_match(cx);
            } else {
                s.previous_search_match(cx);
            }
        } else {
            s.open_search(false, cx);
        }
    });
}

// --- Complétion par mots --------------------------------------------------------------------

/// Complète avec les mots du document (completeAnyWord) quand il n'y a pas de LSP.
struct WordCompletion;

impl CompletionProvider for WordCompletion {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        _trigger: CompletionContext,
        _: &mut Window,
        _: &mut App,
    ) -> Task<Result<CompletionResponse>> {
        let all = text.to_string();
        let offset = offset.min(all.len());
        let start = all[..offset].char_indices().rev().take_while(|(_, c)| is_word_char(*c)).last().map_or(offset, |(p, _)| p);
        let prefix = &all[start..offset];
        let items = collect_words(&all, prefix, 200)
            .into_iter()
            .map(|w| CompletionItem { label: w, kind: Some(CompletionItemKind::TEXT), ..Default::default() })
            .collect();
        Task::ready(Ok(CompletionResponse::Array(items)))
    }

    fn is_completion_trigger(&self, _offset: usize, new_text: &str, _: &mut App) -> bool {
        new_text.chars().last().is_some_and(is_word_char)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sel(r: Range<usize>) -> Range<usize> {
        r
    }

    #[test]
    fn commentaire_de_ligne_ajoute_puis_retire() {
        let text = "fn a() {\n    x;\n    y;\n}";
        let e = toggle_line_comment(text, &sel(13..13), "//").unwrap();
        assert_eq!(e.range, 9..15);
        assert_eq!(e.text, "    // x;");
        assert_eq!(e.selection, 16..16);
        // Deux lignes à l'indentation commune.
        let e = toggle_line_comment("  a\n    b", &(0..9), "#").unwrap();
        assert_eq!(e.text, "  # a\n  #   b");
        let back = toggle_line_comment(&e.text, &(0..e.text.len()), "#").unwrap();
        assert_eq!(back.text, "  a\n    b");
    }

    #[test]
    fn selection_finissant_en_debut_de_ligne() {
        let text = "a\nb\nc";
        assert_eq!(line_block(text, &(0..2)), (0, 1));
        assert_eq!(line_block(text, &(2..2)), (2, 3));
    }

    #[test]
    fn commentaire_de_bloc() {
        let e = toggle_block_comment("  <p>x</p>", &(4..4), "<!--", "-->").unwrap();
        assert_eq!(e.text, "<!-- <p>x</p> -->");
        let back = toggle_block_comment("  <!-- <p>x</p> -->", &(8..8), "<!--", "-->").unwrap();
        assert_eq!(back.text, "<p>x</p>");
    }

    #[test]
    fn deplacer_copier_supprimer() {
        let text = "un\ndeux\ntrois";
        let e = move_lines(text, &(4..4), true).unwrap();
        assert_eq!((e.range.clone(), e.text.as_str(), e.selection.clone()), (0..7, "deux\nun", 1..1));
        let e = move_lines(text, &(4..4), false).unwrap();
        assert_eq!((e.range.clone(), e.text.as_str(), e.selection.clone()), (3..13, "trois\ndeux", 10..10));
        assert!(move_lines(text, &(0..0), true).is_none());
        assert!(move_lines(text, &(9..9), false).is_none());
        let e = copy_lines(text, &(4..4), false);
        assert_eq!((e.range.clone(), e.text.as_str(), e.selection.clone()), (7..7, "\ndeux", 9..9));
        assert_eq!(copy_lines(text, &(4..4), true).selection, 4..4);
        assert_eq!(delete_lines(text, &(4..4)).range, 3..8);
        assert_eq!(delete_lines(text, &(10..10)).range, 7..13);
    }

    #[test]
    fn mots_et_occurrences() {
        assert_eq!(word_at("let total = 1", 6), Some(4..9));
        assert_eq!(word_at("a  b", 2), None);
        assert_eq!(next_occurrence("ab ab ab", "ab", 3), Some(3..5));
        assert_eq!(next_occurrence("ab ab", "ab", 5), Some(0..2));
        assert_eq!(all_occurrences("aaa", "a", 2).len(), 2);
        assert_eq!(collect_words("total totem tot t2 1x", "to", 10), vec!["tot", "total", "totem"]);
    }

    #[test]
    fn crochets_assortis() {
        let t = "f(a[1], {b})";
        assert_eq!(matching_brackets(t, 2), Some((1..2, 11..12)));
        assert_eq!(matching_brackets(t, 12), Some((11..12, 1..2)));
        assert_eq!(matching_brackets(t, 9), Some((8..9, 10..11)));
        assert_eq!(matching_brackets("abc", 1), None);
    }

    fn apply(doc: &mut String, c: &Change) {
        doc.replace_range(c.start..c.start + c.old.len(), &c.new);
    }

    #[test]
    fn annuler_suit_les_modifications_des_autres_vues() {
        // Vue A tape « X » à 0, puis vue B tape « Y » à la fin ; A annule.
        let mut doc = String::from("abc");
        let log = vec![
            Change { start: 0, old: String::new(), new: "X".into() },
            Change { start: 4, old: String::new(), new: "Y".into() },
        ];
        for c in &log {
            apply(&mut doc, c);
        }
        assert_eq!(doc, "XabcY");
        let undo = revert(&log, 0..1, &doc).unwrap();
        apply(&mut doc, &undo);
        assert_eq!(doc, "abcY");
        // B annule ensuite sa frappe, malgré l'annulation de A entre-temps.
        let mut log2 = log.clone();
        log2.push(undo);
        let undo_b = revert(&log2, 1..2, &doc).unwrap();
        apply(&mut doc, &undo_b);
        assert_eq!(doc, "abc");
    }

    #[test]
    fn conflit_ignore() {
        // A remplace « b », B supprime toute la ligne : l'annulation de A ne s'applique plus.
        let mut doc = String::from("abc");
        let log = vec![
            Change { start: 1, old: "b".into(), new: "Z".into() },
            Change { start: 0, old: "aZc".into(), new: String::new() },
        ];
        for c in &log {
            apply(&mut doc, c);
        }
        assert!(revert(&log, 0..1, &doc).is_none());
    }

    #[test]
    fn plus_petite_difference() {
        assert_eq!(diff_change("abcdef", "abXef"), Change { start: 2, old: "cd".into(), new: "X".into() });
        assert_eq!(diff_change("é", "è"), Change { start: 0, old: "é".into(), new: "è".into() });
        assert_eq!(diff_change("aa", "aaa").new, "a");
    }
}
