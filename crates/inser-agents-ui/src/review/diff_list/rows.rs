//! Les éléments peints de la liste : en-tête d'un fichier, séparateur de lignes masquées, ligne de
//! code (unifiée ou côte à côte), remarque du brouillon et saisie. Mesures de T3 Code (FS-07) :
//! en-tête 32, ligne 20, séparateur 24, barre de 4 à gauche des lignes changées, une seule colonne
//! de numéros, ni « + » ni « - ». Couleurs : les jetons d'Inser.

use std::ops::Range;

use gpui_kit::base::{Button, TestSupportExt as _};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Background, Context, Div, HighlightStyle, InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels,
    Rgba, Role, SharedString, StatefulInteractiveElement, Styled, StyledText, canvas, combine_highlights, container_query, div, pattern_slash, px,
    relative,
};
use inser_agents::compose::notes::{NoteSide, hidden};
use inser_agents::harness::{ChangesState, current_harness_client};
use inser_agents::review::code_lines::{path_label, ChangeKind, DiffRow, LineKey, LineKind};
use inser_agents::review::diff_list::{GapEdge, Item, changed_words};
use inser_agents::review::files::compare::{DiffScope, Layout, ScopeState};
use inser_agents::review::links::{FileTarget, safe_repo_path};
use inser_agents::review::open::open_file_link;
use inser_agents::review::tabs::ReviewTab;
use inser_agents::store::{AgentsStore, ChangesSlot};
use inser_core::tr_format;
use inser_core::i18n::tr;
use inser_ui::primitives::{Lucide, focus_ring, tooltip};
use inser_ui::typography::{self, Typography as _, size};
use inser_ui::{Tokens, TokensExt as _};

use super::note::{Side, anchor};
use super::{Body, CODE, DiffList, END_HEIGHT, GAP_HEIGHT, GapRead, HEADER_HEIGHT, texts};
use crate::review::code_lines::Run;
use crate::widgets::copy::use_copy;

/// La barre à gauche d'une ligne changée ou visée (px).
const BAR: f32 = 4.0;
/// Le bouton « + » d'une ligne (px).
const PLUS: f32 = 20.0;
/// Retrait des en-têtes et des séparateurs (px).
const INSET: f32 = 8.0;
const ROW: &str = "diff-line";
const HEADER: &str = "diff-file-header";

fn fade(color: Rgba, a: f32) -> Rgba {
    Rgba { a, ..color }
}

/// Les teintes d'une ligne : fond, numéro, barre.
struct Shade {
    fill: Option<Rgba>,
    number: Rgba,
    bar: Option<Background>,
}

fn shade(kind: LineKind, targeted: bool, t: &Tokens) -> Shade {
    if targeted {
        return Shade { fill: Some(fade(t.accent, 0.10)), number: t.accent, bar: Some(t.accent.into()) };
    }
    match kind {
        LineKind::Add => Shade { fill: Some(t.diff_inserted), number: t.git_added, bar: Some(t.git_added.into()) },
        // Hachurée : un retrait se distingue d'un ajout sans la couleur.
        LineKind::Del => Shade { fill: Some(t.diff_deleted), number: t.git_deleted, bar: Some(pattern_slash(t.git_deleted, 1.5, 1.5)) },
        LineKind::Context => Shade { fill: None, number: t.fg_faint, bar: None },
    }
}

/// Deux suites triées de plages disjointes. Un seul passage, même sur une ligne où chaque
/// caractère correspond. Une sélection sous la couleur de recherche reste soulignée.
pub(super) fn highlight_matches(base: Vec<Run>, matches: impl Iterator<Item = (Range<usize>, bool)>, t: &Tokens) -> Vec<Run> {
    let mut matches = matches.peekable();
    if matches.peek().is_none() {
        return base;
    }
    let mut out: Vec<Run> = Vec::with_capacity(base.len() + 2);
    let mut push = |r: Range<usize>, style| {
        if let Some((prev, _)) = out.last_mut().filter(|(prev, s)| prev.end == r.start && *s == style) {
            prev.end = r.end;
        } else {
            out.push((r, style));
        }
    };
    let mut base = base.into_iter().peekable();
    let style = |bg: Rgba, fg: Rgba| HighlightStyle { background_color: Some(bg.into()), color: Some(fg.into()), ..Default::default() };
    let current = style(t.accent, t.on_accent);
    let other = style(t.accent_line, t.fg);
    for (range, active) in matches {
        let mark = if active { current } else { other };
        let mut at = range.start;
        while let Some((r, s)) = base.peek_mut().filter(|(r, _)| r.start < range.end) {
            if r.start < at {
                push(r.start..at.min(r.end), *s);
            } else if at < r.start {
                push(at..r.start, mark);
            }
            if at < r.end {
                let mut style = s.highlight(mark);
                if s.background_color == Some(t.selection.into()) {
                    style.underline = Some(gpui_kit::UnderlineStyle { thickness: px(1.), ..Default::default() });
                }
                let end = r.end.min(range.end);
                push(at.max(r.start)..end, style);
                at = end;
            }
            if r.end > range.end {
                r.start = range.end;
                break;
            }
            base.next();
        }
        if at < range.end {
            push(at..range.end, mark);
        }
    }
    out.extend(base);
    out
}

/// Une ligne ou un côté de ligne à peindre.
struct Cell<'a> {
    ix: usize,
    file: usize,
    row: usize,
    /// Le côté droit, ou la vue unifiée.
    right: bool,
    body: &'a Body,
    selection: Option<Range<usize>>,
}

impl DiffList {
    pub(super) fn item(&mut self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(item) = self.items.get(ix).copied() else { return div().into_any_element() };
        match item {
            Item::Header { file } => div().h(px(HEADER_HEIGHT)).child(self.header(file, false, cx)).into_any_element(),
            Item::Detail { file } => self.detail(file, cx),
            Item::Gap { file, gap } => self.gap(file, gap, cx),
            Item::Line { file, row } => self.line(ix, file, row, cx),
            Item::Pair { file, pair } => self.pair(ix, file, pair, cx),
            Item::Editor { file } => self.editor(file, cx),
            Item::Comment { file, note } => self.draft_comment(file, note, cx),
            Item::End { .. } => div().h(px(END_HEIGHT)).into_any_element(),
        }
    }

    /// L'en-tête du fichier en cours de lecture, collé en haut et poussé par le suivant.
    pub(super) fn sticky_header(&mut self, file: usize, push: Pixels, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        div()
            .absolute()
            .top(push)
            .left_0()
            .right_0()
            .h(px(HEADER_HEIGHT))
            .bg(t.panel)
            // Les lignes qui passent dessous ne reçoivent ni clic ni survol.
            .occlude()
            .child(self.header(file, true, cx))
            .into_any_element()
    }

    /// Seul le fichier actuel de la session peut s'ouvrir dans Fichiers. Une comparaison
    /// locale, de branche ou de commit peut viser le dépôt source, hors de la copie de travail.
    fn can_preview(&self, file: usize, cx: &App) -> bool {
        let Some(entry) = self.files.get(file) else { return false };
        let f = &entry.file;
        if f.repository.is_some() || f.binary || f.omitted.is_some() || f.rows.is_empty()
            || matches!(f.change, ChangeKind::Deleted | ChangeKind::TypeChanged | ChangeKind::Conflicted)
            || !safe_repo_path(&f.path) || f.path.split('/').any(|p| p.eq_ignore_ascii_case(".git"))
            || self.source.as_ref() != Some(&self.read_source(cx))
            || AgentsStore::try_global(cx).as_ref() != Some(&self.agents)
            || current_harness_client(cx).is_none() || !ReviewTab::Files.offered(cx)
        {
            return false;
        }
        let store = self.agents.read(cx);
        let task = &self.task_id;
        let Some(ChangesSlot::Ready { data }) = store.changes.get(task) else { return false };
        if !store.session_connected(task) || store.deleting.contains(task) || store.switching_harness()
            || !store.harness_offers("harness_read_file") || !store.harness_offers("harness_list_dir")
            || data.state != ChangesState::Ready || data.repo.is_empty()
            || (!store.tasks.get(task).is_some_and(|t| t.repo == data.repo) && store.measured_turns(task).is_none())
        {
            return false;
        }
        let diff = self.compare.read(cx).diff_of(task);
        match (&diff.scope, &diff.state) {
            (DiffScope::Session, ScopeState::Session) => true,
            (DiffScope::LastTurn | DiffScope::Turn(_), ScopeState::Ready(view)) => view.scope == diff.scope && view.repo == data.repo,
            _ => false,
        }
    }

    /// Chevron, état, chemin, copier, compteurs. Hors du chemin, la barre replie ou déplie.
    fn header(&mut self, file: usize, sticky: bool, cx: &mut Context<Self>) -> Div {
        let t = *cx.tokens();
        let entry = &self.files[file];
        let open = self.is_open(file);
        let (add, del) = self.counts(file);
        let title = path_label(&texts::file_title(&entry.file));
        let part = texts::part_text(entry.key.part);
        let (icon, tone) = texts::change_icon(entry.file.change, &t);
        // Un binaire, ou un fichier sans ligne transmise : un compteur à zéro serait faux, rien n'est annoncé.
        let counted = !entry.file.binary && (entry.announced != (0, 0) || entry.file.detail() == inser_agents::review::code_lines::Detail::NoContentChange);
        let name = if part.is_empty() { title.clone() } else { format!("{part} · {title}") };
        let mut label = format!("{name}, {}", texts::change_text(entry.file.change));
        let repository = entry.file.repository.is_some().then(texts::repository_text);
        if let Some(text) = repository {
            label.push_str(&format!(", {text}"));
        }
        if counted {
            label.push_str(&format!(", +{add} −{del}"));
        }
        let id = |kind: &str| SharedString::from(format!("{}{kind}:{}{}", if sticky { "sticky-" } else { "" }, part_id(entry.key.part), entry.key.path));
        let (toggle_id, title_id, copy_id) = (id("diff-file"), id("diff-file-path"), id("diff-file-copy"));
        let tip = SharedString::from(name);
        let path = entry.key.path.clone();
        let preview = self.can_preview(file, cx).then(|| {
            // Le nom est littéral, jamais interprété comme une URL ou une ancre de ligne.
            let target = FileTarget { path: path.clone(), line: None };
            cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                if this.can_preview(file, cx) && this.files[file].key.path == target.path {
                    open_file_link(&this.task_id, &target, cx);
                }
            })
        });
        div()
            .relative()
            .size_full()
            .cursor_default()
            .group(HEADER)
            .child(
                // Le survol : un fond arrondi, en retrait des bords de la liste.
                Button::new(toggle_id)
                    .accessibility_label(label)
                    .aria_expanded(open)
                    .absolute()
                    .top(px(2.0))
                    .bottom(px(2.0))
                    .left(px(4.0))
                    .right(px(4.0))
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .hover(move |s| s.bg(t.panel_hover))
                    .focus_visible(move |s| s.shadow(vec![focus_ring(t.accent)]))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.set_open(file, !open, cx);
                        if sticky {
                            // Cet en-tête collant disparaît : le clavier reste dans la liste.
                            window.focus(&this.focus, cx);
                        }
                    })),
            )
            .child(container_query(move |size, _, cx| {
                // L'arbre peut ne laisser que 160 px. Le chemin garde la priorité sur les libellés
                // secondaires et les marges d'alignement des compteurs.
                let compact = size.width < px(280.0);
                let tight = size.width < px(210.0);
                let count = |text: String, color: Rgba| {
                    div().when(!compact, |d| d.min_w(px(32.0))).flex().justify_end().text_color(color).child(text)
                };
                div()
                    .relative()
                    .size_full()
                    .flex()
                    .items_center()
                    .gap(px(if tight { 3.0 } else { 8.0 }))
                    .pl(px(if tight { 4.0 } else { INSET }))
                    .pr(px(if tight { 4.0 } else { 12.0 }))
                    .text_role(typography::META, cx)
                    .text_color(t.fg)
                    .child(
                        div()
                            .flex_none()
                            .text_color(t.fg_muted)
                            .child(Icon::new(if open { Lucide::ChevronDown } else { Lucide::ChevronRight }).with_size(px(16.0))),
                    )
                    .when(!tight || !counted, |d| {
                        let icon = if compact && repository.is_some() { Lucide::FolderGit2 } else { icon };
                        d.child(div().flex_none().text_color(tone).child(Icon::new(icon).with_size(px(16.0))))
                    })
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap(px(4.0))
                            // Coupé par le début, comme T3 Code : le nom du fichier reste lisible.
                            .child(if let Some(preview) = preview {
                                let action = tr_format!("Preview current file: {}", "Aperçu du fichier actuel : {}", tip);
                                Button::new(title_id)
                                    .accessibility_label(action.clone())
                                    .min_w_0()
                                    .cursor_pointer()
                                    .hover(move |s| s.text_color(t.accent).underline())
                                    .focus_visible(move |s| s.shadow(vec![focus_ring(t.accent)]))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                    .on_click(preview)
                                    .tooltip(move |w, cx| tooltip(action.clone(), w, cx))
                                    .child(div().min_w_0().truncate().text_ellipsis_start().child(title))
                                    .into_any_element()
                            } else {
                                div().id(title_id).min_w_0().truncate().text_ellipsis_start().child(title)
                                    .tooltip(move |w, cx| tooltip(tip.clone(), w, cx))
                                    .test_support()
                                    .into_any_element()
                            })
                            .children(repository.filter(|_| !compact).map(|text| div().flex_none().pl(px(4.0)).text_color(t.fg_muted).child(text)))
                            .when(!compact && !part.is_empty(), |d| d.child(div().flex_none().pl(px(4.0)).text_color(t.fg_muted).child(part)))
                            .child(CopyPath { id: copy_id, path }),
                    )
                    .when(counted, |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_none()
                                .gap(px(if tight { 2.0 } else { 6.0 }))
                                .text_role(CODE.size(size::XS).leading(typography::Leading::Px(16.0)), cx)
                                .child(count(format!("+{add}"), t.git_added))
                                .child(count(format!("−{del}"), t.git_deleted)),
                        )
                    })
            }))
    }

    /// Ce que dit un fichier déplié quand ses lignes manquent, en tout ou en partie.
    fn detail(&mut self, file: usize, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let entry = &self.files[file];
        let text: SharedString = texts::detail_text(&entry.file).unwrap_or_else(|| texts::only_spaces_text().into()).into();
        div()
            .id(SharedString::from(format!("diff-detail:{}{}", part_id(entry.key.part), entry.key.path)))
            .role(Role::Label)
            .aria_label(text.clone())
            .cursor_default()
            // Aligné sur le chemin de l'en-tête.
            .pl(px(INSET + 48.0))
            .pr(px(12.0))
            .py(px(4.0))
            .text_role(typography::META, cx)
            .text_color(t.fg_muted)
            .child(text)
            .test_support()
            .into_any_element()
    }

    /// « 13 lignes non modifiées » : un clic les retrouve dans le relevé, au commit ou dans le dossier. Entre deux anciens
    /// points de la session, elles ne se lisent nulle part : la ligne les compte et dit pourquoi.
    fn gap(&mut self, file: usize, gap: usize, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let body = self.body(file, cx);
        let Some(shown) = body.shown.gaps.get(gap).copied() else { return div().into_any_element() };
        let entry = &self.files[file];
        let read = self.gap_key(file, gap, cx).and_then(|key| self.reads.get(&key).cloned());
        let loading = matches!(read, Some(GapRead::Loading(_)));
        let count = texts::gap_text(shown.count);
        // Un refus se lit en entier : il prend les lignes qu'il lui faut sous le décompte.
        let reason = if let Some(GapRead::Refused(reason)) = &read { Some(SharedString::from(reason.clone())) } else { None };
        let refused = reason.is_some();
        let text = reason.as_ref().map_or_else(|| count.clone(), |reason| format!("{count} · {reason}"));
        let expandable = entry.turn.is_some() || (body.source.is_some() && hidden::block_source(cx).is_some());
        let id = SharedString::from(format!("diff-gap:{}{}:{}", part_id(entry.key.part), entry.key.path, shown.new));
        let icon = match shown.edge {
            GapEdge::Top => Lucide::ChevronUp,
            GapEdge::Middle => Lucide::ChevronsUpDown,
            GapEdge::Bottom => Lucide::ChevronDown,
        };
        let fill = fade(t.fg, 0.04);
        let side = self.gutter(file, cx) - px(INSET);
        let content = [
            div()
                .flex()
                .flex_none()
                .w(side)
                .items_center()
                .justify_center()
                .rounded_l(px(6.0))
                .bg(fill)
                .when(loading, |d| d.child(crate::review::ui::spinning("diff-gap-spin", Lucide::LoaderCircle, 14.0)))
                .when(expandable && !loading, |d| d.child(Icon::new(icon).with_size(px(14.0)))),
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .justify_center()
                .rounded_r(px(6.0))
                .bg(fill)
                .px(self.char_w)
                .py(px(4.0))
                .child(div().w_full().truncate().child(count))
                .when_some(reason, |d, reason| {
                    let id = SharedString::from(format!("diff-gap-refusal:{}{}:{}", part_id(entry.key.part), entry.key.path, shown.new));
                    d.child(div().id(id).role(Role::Label).aria_label(reason.clone()).w_full().whitespace_normal().text_color(t.diag_warning).child(reason).test_support())
                }),
        ];
        let row = |d: Div| d.flex().gap(px(2.0)).w_full().min_h(px(GAP_HEIGHT)).text_role(typography::META, cx).text_color(t.fg_muted);
        let inner = if expandable {
            let label = if refused { text.clone() } else { tr_format!("Show: {text}", "Afficher : {text}") };
            Button::new(id)
                .accessibility_label(label)
                .disabled(loading)
                .w_full()
                .flex()
                .rounded(px(6.0))
                .cursor_pointer()
                .hover(move |s| s.bg(t.panel_hover))
                .focus_visible(move |s| s.shadow(vec![focus_ring(t.accent)]))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, _, cx| {
                    // Un clic commencé sur un relevé ne peut pas lire le dossier d'une autre portée.
                    if this.files.get(file).and_then(|e| e.body.get()).is_some_and(|now| std::rc::Rc::ptr_eq(now, &body)) {
                        this.expand(file, gap, cx);
                    }
                }))
                .child(row(div()).children(content))
                .into_any_element()
        } else {
            let past = self.scope_view(cx).is_some_and(|v| v.private).then(texts::past_text);
            row(div())
                .id(id)
                .role(Role::Label)
                .aria_label(text)
                .when_some(past, |d, past| d.aria_description(past).tooltip(move |w, cx| tooltip(past, w, cx)))
                .children(content)
                .test_support()
                .into_any_element()
        };
        div().min_h(px(GAP_HEIGHT)).px(px(INSET)).cursor_default().child(inner).into_any_element()
    }

    /// Une ligne visée par la saisie en cours ?
    fn targeted(&self, file: usize, body: &Body, row: usize, right: bool) -> bool {
        let Some(place) = self.place.as_ref().filter(|p| p.file == self.files[file].key) else { return false };
        if let Some(side) = place.side {
            let present = match (self.layout, side) {
                (Layout::Split, _) => right == (side == NoteSide::After),
                (Layout::Unified, NoteSide::Before) => body.shown.rows[row].old.is_some(),
                (Layout::Unified, NoteSide::After) => body.shown.rows[row].new.is_some(),
            };
            if !present {
                return false;
            }
        }
        let at = |key: LineKey| body.shown.locate(key);
        matches!((at(place.first), at(place.last)), (Some(a), Some(b)) if a <= row && row <= b)
    }

    /// Ce que la sélection prend de l'élément `ix`, long de `len` octets.
    fn selected_in(&self, ix: usize, len: usize) -> Option<Range<usize>> {
        let (from, to, _) = self.selection.filter(|s| !s.is_empty())?.span(ix, len)?;
        Some(from..to)
    }

    fn line(&mut self, ix: usize, file: usize, row: usize, cx: &mut Context<Self>) -> AnyElement {
        let body = self.body(file, cx);
        let Some(source) = body.shown.rows.get(row) else { return div().into_any_element() };
        let selection = self.selected_in(ix, source.text.len());
        let cell = self.cell(Cell { ix, file, row, right: true, body: &body, selection }, cx);
        div().w_full().group(ROW).child(cell).into_any_element()
    }

    fn pair(&mut self, ix: usize, file: usize, pair: usize, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let body = self.body(file, cx);
        let Some(sides) = body.shown.split.get(pair).copied() else { return div().into_any_element() };
        let whole = self.selected_in(ix, usize::MAX).is_some();
        let mut half = |row: Option<usize>, right: bool, cx: &mut Context<Self>| -> AnyElement {
            let slot = div().w(relative(0.5)).flex_none().min_w_0();
            let Some(row) = row else {
                // Rien de ce côté : une case hachurée.
                return slot
                    .flex()
                    .gap(px(2.0))
                    .child(div().flex_none().w(self.gutter(file, cx)).bg(fade(t.fg, 0.04)))
                    .child(div().flex_1().bg(pattern_slash(fade(t.fg, 0.08), 2.0, 6.0)))
                    .into_any_element();
            };
            let chosen = self.column.is_some_and(|side| right == (side == NoteSide::After));
            let selection = (whole && chosen).then(|| {
                let before = body.shown.before_text(row).filter(|_| !right);
                0..before.unwrap_or(&body.shown.rows[row].text).len()
            });
            slot.flex().child(self.cell(Cell { ix, file, row, right, body: &body, selection }, cx)).into_any_element()
        };
        let (left, right) = (half(sides.left, false, cx), half(sides.right, true, cx));
        div().w_full().flex().group(ROW).child(left).child(right).into_any_element()
    }

    /// Gouttière (barre et numéro), puis le code.
    fn cell(&mut self, cell: Cell, cx: &mut Context<Self>) -> Div {
        let t = *cx.tokens();
        let Cell { ix, file, row, right, body, selection } = cell;
        let source = &body.shown.rows[row];
        // Côte à côte, un contexte montre à gauche son numéro d'avant.
        let split = self.layout == Layout::Split;
        let number = if split && !right { source.old } else { source.new.or(source.old) };
        let targeted = self.targeted(file, body, row, right);
        let shade = shade(source.kind, targeted, &t);
        let gutter = self.gutter(file, cx);
        let wrap = self.view.read(cx).prefs().wrap;
        let shift = if wrap { 0.0 } else { self.shift.get(&self.files[file].key).copied().unwrap_or(0.0) };
        // Un seul « + » par ligne : à gauche pour un retrait, sinon à droite. Les lignes que la saisie
        // vise n'en ont plus : le champ est déjà dessous.
        let commentable = !targeted
            && self.anchor_of(file, cx).is_some()
            && (!split || right == (source.kind != LineKind::Del));
        let plus = commentable.then(|| self.plus(file, row, source, gutter, cx)).flatten();
        let text = self.code(ix, file, row, right, body, selection.clone(), cx);
        let fill = |d: Div| d.when_some(shade.fill, |d, bg| d.bg(bg));
        div()
            .relative()
            .w_full()
            .min_w_0()
            .flex()
            .gap(px(2.0))
            .min_h(self.line_h)
            .font_family(CODE.family)
            .text_size(CODE.text_size(cx))
            .line_height(self.line_h)
            .child(
                fill(div().relative().flex_none().w(gutter))
                    .when_some(shade.bar, |d, bar| d.child(div().absolute().top_0().bottom_0().left_0().w(px(BAR)).bg(bar)))
                    .child(div().w_full().pr(self.char_w).flex().justify_end().text_color(shade.number).children(number.map(|n| n.to_string()))),
            )
            .child(
                fill(div().relative().flex_1().min_w_0().overflow_hidden().px(self.char_w).text_color(t.fg))
                    // Une ligne vide choisie montre une cellule.
                    .when(selection.is_some() && source.text.is_empty(), |d| {
                        d.child(div().absolute().top_0().left(self.char_w).h(self.line_h).w(self.char_w).bg(t.selection))
                    })
                    .child(if wrap { div().min_w_0().child(text) } else { div().relative().left(px(-shift)).whitespace_nowrap().child(text) }),
            )
            .children(plus)
    }

    /// Le texte d'une ligne : coloration, mot changé, sélection.
    #[allow(clippy::too_many_arguments)]
    fn code(&self, ix: usize, file: usize, row: usize, right: bool, body: &Body, selection: Option<Range<usize>>, cx: &App) -> AnyElement {
        let t = *cx.tokens();
        let source = &body.shown.rows[row];
        let before = body.shown.before_text(row).filter(|_| !right);
        let text: SharedString = before.unwrap_or(&source.text).to_owned().into();
        let fits = |r: &Range<usize>| r.end <= text.len() && text.is_char_boundary(r.start) && text.is_char_boundary(r.end);
        // Les positions des jetons du texte de droite ne s'appliquent pas à une autre indentation.
        let colors: Vec<Run> = body
            .tokens(&self.files[file].key.path, cx).filter(|_| before.is_none())
            .and_then(|tokens| tokens.get(row).cloned())
            .unwrap_or_default()
            .into_iter()
            .filter(|(r, _)| fits(r))
            .collect();
        let back = |color: Rgba| HighlightStyle { background_color: Some(color.into()), ..Default::default() };
        let words: Vec<Run> = match (source.kind, body.mates[row].and_then(|m| body.shown.rows.get(m))) {
            (LineKind::Del, Some(mate)) => changed_words(&source.text, &mate.text).0.into_iter().map(|r| (r, back(t.diff_deleted_strong))).collect(),
            (LineKind::Add, Some(mate)) => changed_words(&mate.text, &source.text).1.into_iter().map(|r| (r, back(t.diff_inserted_strong))).collect(),
            _ => Vec::new(),
        };
        let mut runs: Vec<Run> = combine_highlights(colors, words).collect();
        if let Some(range) = selection.filter(|r| !r.is_empty() && fits(r)) {
            runs = crate::thread::rows_view::overlay_highlight(&runs, range, back(t.selection));
        }
        let mut current = None;
        let matches = self.matches_in(file, LineKey::of(source), right)
            .filter(|(range, _)| fits(range))
            .inspect(|(_, active)| if *active { current = self.search.as_ref().map(|s| s.painted.clone()); });
        let runs = highlight_matches(runs, matches, &t);
        let styled = StyledText::new(text).with_highlights(runs);
        // La souris retrouve un caractère d'après ce texte, une fois posé à l'écran.
        let (layout, painted) = (styled.layout().clone(), self.painted.clone());
        div()
            .relative()
            .child(styled)
            .child(canvas(move |_, _, _| {
                if let Some(cell) = current {
                    cell.set(Some(ix));
                }
                painted.borrow_mut().insert((ix, right), layout);
            }, |_, _, _, _| {}).absolute().size_0())
            .into_any_element()
    }

    /// Le « + » qui ouvre une remarque : au survol de la ligne, ou atteint au clavier.
    fn plus(&self, file: usize, row: usize, source: &DiffRow, gutter: Pixels, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = *cx.tokens();
        let line = anchor(source)?;
        let path = &self.files[file].key.path;
        let target = if line.side == Side::Before { self.files[file].file.path_before() } else { path };
        let column = (self.layout == Layout::Split)
            .then_some(if line.side == Side::Before { NoteSide::Before } else { NoteSide::After });
        let selected = self.selected_rows(file, column, cx).filter(|(a, b)| *a <= row && row <= *b);
        let label: SharedString = match selected {
            Some(_) => tr_format!("Comment on the selected lines of {}", "Commenter les lignes sélectionnées de {}", target),
            None => tr_format!("Comment on line {} ({}) of {}", "Commenter la ligne {} ({}) de {}", line.number, line.side, target),
        }
        .into();
        // L'identité de la ligne, pas sa place : le focus la suit quand la liste change au-dessus.
        let side = if line.side == Side::Before { "L" } else { "R" };
        Some(
            Button::new(SharedString::from(format!("diff-comment:{}{path}:{side}{}", part_id(self.files[file].key.part), line.number)))
                .accessibility_label(label.clone())
                .absolute()
                .top_0()
                .left(gutter - px(PLUS / 2.0))
                .size(px(PLUS))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.0))
                // Sans teinte plutôt que transparent : il reste atteignable et nommé.
                .text_color(gpui_kit::transparent_black())
                .cursor_pointer()
                .group_hover(ROW, move |s| s.bg(t.accent))
                .focus_visible(move |s| s.bg(t.accent).text_color(t.on_accent).shadow(vec![focus_ring(t.accent)]))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, window, cx| this.comment(file, row, column, window, cx)))
                .tooltip(move |w, cx| tooltip(label.clone(), w, cx))
                .child(revealed(Lucide::Plus, px(14.0), ROW, t.on_accent))
                .into_any_element(),
        )
    }

    /// La saisie, dans le bloc teinté de la ligne visée.
    fn editor(&mut self, file: usize, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let fill = fade(t.accent, 0.10);
        div()
            .w_full()
            .flex()
            .gap(px(2.0))
            .cursor_default()
            .child(
                div().relative().flex_none().w(self.gutter(file, cx)).bg(fill)
                    .child(div().absolute().top_0().bottom_0().left_0().w(px(BAR)).bg(t.accent)),
            )
            .child(div().flex_1().min_w_0().bg(fill).pl(px(12.0)).pr(px(12.0)).child(self.note.clone()))
            .into_any_element()
    }

    /// Une remarque déjà dans le brouillon.
    fn draft_comment(&mut self, file: usize, note: usize, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let Some(comment) = self.comments_of(file).nth(note).cloned() else { return div().into_any_element() };
        let label = tr_format!("Comment in your draft on {}: {}", "Commentaire du brouillon, {} : {}", comment.range, comment.text);
        div()
            .id(SharedString::from(format!("diff-draft-comment:{}", comment.id)))
            .role(Role::Label)
            .aria_label(label)
            .w_full()
            .flex()
            .gap(px(2.0))
            .cursor_default()
            .child(div().flex_none().w(self.gutter(file, cx)).bg(fade(t.fg, 0.04)))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(8.0))
                    .border_l_2()
                    .border_color(t.accent)
                    .bg(fade(t.fg, 0.06))
                    .px(px(12.0))
                    .py(px(10.0))
                    .text_role(typography::BODY, cx)
                    .text_color(t.fg)
                    .child(div().flex_none().pt(px(2.0)).text_color(t.accent).child(Icon::new(Lucide::MessageCircle).with_size(px(14.0))))
                    .child(div().min_w_0().flex_1().child(comment.text)),
            )
            .test_support()
            .into_any_element()
    }
}

fn part_id(part: Option<inser_core::git::compare::Part>) -> &'static str {
    use inser_core::git::compare::Part;
    match part {
        Some(Part::Staged) => "staged:",
        Some(Part::Unstaged) => "unstaged:",
        Some(Part::Untracked) => "untracked:",
        Some(Part::Commits) | None => "",
    }
}

/// L'icône d'un bouton montré au survol de `group`, ou quand il a le focus. Le survol se lit à la
/// peinture, avec le fond du bouton : c'est une opacité. La couleur héritée du bouton, elle, est fixée à
/// la mise en page ; elle ne sert qu'au focus, sinon l'icône et son fond se contredisent quand la liste
/// bouge sous le pointeur.
fn revealed(icon: Lucide, size: Pixels, group: &'static str, color: Rgba) -> Div {
    let place = || div().absolute().inset_0();
    div()
        .relative()
        .size(size)
        .child(place().opacity(0.0).group_hover(group, |s| s.opacity(1.0)).child(Icon::new(icon).with_size(size).text_color(color)))
        .child(place().child(Icon::new(icon).with_size(size)))
}

/// Copier le chemin : au survol de l'en-tête, ou atteint au clavier.
#[derive(IntoElement)]
struct CopyPath {
    id: SharedString,
    path: String,
}

impl gpui_kit::RenderOnce for CopyPath {
    fn render(self, window: &mut gpui_kit::Window, cx: &mut App) -> impl IntoElement {
        let t = *cx.tokens();
        let copy = use_copy(SharedString::from(format!("{}-state", self.id)), window, cx);
        let copied = copy.read(cx).copied();
        let label = if copied { tr("Path copied", "Chemin copié") } else { tr("Copy path", "Copier le chemin") };
        let path = self.path;
        div().flex_none().occlude().child(
            Button::new(self.id)
                .accessibility_label(tr_format!("{}: {}", "{} : {}", label, path_label(&path)))
                .flex()
                .items_center()
                .justify_center()
                .size(px(20.0))
                .rounded(px(4.0))
                .cursor_pointer()
                .text_color(if copied { t.fg_muted } else { gpui_kit::transparent_black().into() })
                .hover(move |s| s.bg(t.panel_active))
                .focus_visible(move |s| s.text_color(t.fg).shadow(vec![focus_ring(t.accent)]))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, _, cx| copy.update(cx, |c, cx| c.copy(&path, cx)))
                .tooltip(move |w, cx| tooltip(label, w, cx))
                .child(revealed(if copied { Lucide::Check } else { Lucide::Copy }, px(12.0), HEADER, t.fg_muted)),
        )
    }
}
