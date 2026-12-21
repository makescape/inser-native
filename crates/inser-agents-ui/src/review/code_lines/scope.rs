//! Portée et présentation du diff de revue (US09, FR-009) dans la vraie vue [`CodeLines`] :
//! en-tête des bornes retenues, choix Session / Dernier tour / Local / Branche / Commit,
//! bascule unifiée / côte à côte, états explicites (binaire, renommage, portion absente,
//! non suivi) et conservation de la ligne logique sélectionnée.
//!
//! L'en-tête n'est pas focalisable ; les commandes suivent les lignes dans l'ordre de
//! tabulation, après les boutons de commentaire. Le modèle : `inser_agents::review::files::compare`.

use std::rc::Rc;

use gpui_kit::base::{Button, TestSupportExt as _};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div, px,
};
use inser_agents::harness::{DiffKind, FileChange};
use inser_agents::review::code_lines::{
    ChangeKind, CodeRow, Detail, DiffFile, DiffRow, LineKey, LineKind, Omission, SplitRow, locate, split_index_of, split_rows,
    split_starts_hunk, starts_hunk,
};
use inser_agents::review::files::compare::{
    DiffCompare, DiffScope, Layout, ScopeState, ScopeView, TaskDiff, bound_text, local_text, session_bounds,
};
use inser_agents::review::syntax::{diff_sides, interleave};
use inser_agents::store::AgentsStore;
use inser_core::git::compare::Part;
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt as _;
use inser_ui::control::{Control, ControlStyle as _};
use inser_ui::primitives::{focus_ring, focus_ring_bordered};
use inser_ui::typography::{self, Typography as _};

use super::{CodeLine, CodeLines, Run, RowTone, Selection, token_lines};

/// Les lignes d'un fichier comparé, prêtes pour les deux présentations.
#[derive(Debug, Clone, PartialEq)]
pub struct DiffModel {
    pub file: DiffFile,
    pub split: Vec<SplitRow>,
    pub tokens: Option<Vec<Vec<Run>>>,
}

impl DiffModel {
    pub fn new(file: DiffFile, cx: &App) -> Self {
        let tokens = rows_tokens(&file.rows, &file.path, cx);
        let split = split_rows(&file.rows);
        Self { file, split, tokens }
    }

    fn rows(&self) -> &[DiffRow] {
        &self.file.rows
    }
}

fn kind_of(kind: LineKind) -> DiffKind {
    match kind {
        LineKind::Context => DiffKind::Context,
        LineKind::Add => DiffKind::Add,
        LineKind::Del => DiffKind::Del,
    }
}

/// La coloration des lignes sources : chaque côté d'un bloc, puis réentrelacée.
pub fn rows_tokens(rows: &[DiffRow], path: &str, cx: &App) -> Option<Vec<Vec<Run>>> {
    let kinds: Vec<DiffKind> = rows.iter().map(|r| kind_of(r.kind)).collect();
    let pairs: Vec<(DiffKind, &str)> = kinds.iter().copied().zip(rows.iter().map(|r| r.text.as_str())).collect();
    let (before, after) = diff_sides(pairs.iter().copied());
    let old = token_lines(&before, path, cx)?;
    let now = token_lines(&after, path, cx)?;
    Some(interleave(&kinds, &old, &now))
}

pub(super) fn tone_of(kind: LineKind) -> Option<RowTone> {
    match kind {
        LineKind::Add => Some(RowTone::Inserted),
        LineKind::Del => Some(RowTone::Deleted),
        LineKind::Context => None,
    }
}

fn prefix_of(kind: LineKind) -> &'static str {
    match kind {
        LineKind::Context => "  ",
        LineKind::Add => "+ ",
        LineKind::Del => "- ",
    }
}

/// Une ligne source peinte (numéro après, sinon avant ; le numéro avant est dans sa colonne).
fn source_line(model: &DiffModel, i: usize, separator: bool) -> CodeLine {
    let row = &model.file.rows[i];
    CodeLine {
        row: CodeRow {
            number: row.new.or(row.old),
            text: row.text.clone(),
            tokens: model.tokens.as_ref().and_then(|t| t.get(i).cloned()),
            prefix: Some(prefix_of(row.kind).into()),
            separator,
        },
        tone: tone_of(row.kind),
    }
}

/// Vue unifiée : une ligne par ligne source.
pub fn unified_lines(model: &DiffModel) -> Vec<CodeLine> {
    (0..model.rows().len()).map(|i| source_line(model, i, starts_hunk(model.rows(), i))).collect()
}

/// Vue côte à côte : une ligne par paire ; son texte (copie, sélection) est celui de droite,
/// sinon de gauche.
pub fn split_lines(model: &DiffModel) -> Vec<CodeLine> {
    model
        .split
        .iter()
        .enumerate()
        .map(|(k, s)| {
            let i = s.right.or(s.left).expect("une paire a au moins un côté");
            source_line(model, i, split_starts_hunk(model.rows(), &model.split, k))
        })
        .collect()
}

/// La ligne source affichée en `row` : à droite d'abord (la version comparée).
pub fn source_of(layout: Layout, model: &DiffModel, row: usize) -> Option<usize> {
    match layout {
        Layout::Unified => (row < model.rows().len()).then_some(row),
        Layout::Split => model.split.get(row).and_then(|s| s.right.or(s.left)),
    }
}

/// La ligne affichée qui montre la ligne source `index`.
pub fn display_of(layout: Layout, model: &DiffModel, index: usize) -> Option<usize> {
    match layout {
        Layout::Unified => (index < model.rows().len()).then_some(index),
        Layout::Split => split_index_of(&model.split, index),
    }
}

/// Ce que le détail d'un fichier dit, quand ce ne sont pas (toutes) ses lignes.
pub fn detail_text(file: &DiffFile) -> Option<String> {
    let reason = |o: Omission| match o {
        Omission::Truncated => tr("the harness limited the diff", "le harness a limité le diff"),
        Omission::Limit => tr("the comparison limit was reached", "la limite de la comparaison est atteinte"),
        Omission::Unattributed => tr("the patch could not be matched to this file", "le patch n'a pas pu être rattaché à ce fichier"),
    };
    Some(match file.detail() {
        Detail::Lines => return None,
        Detail::Partial(o) => tr_format!("Partial diff: {}. Lines are missing.", "Diff partiel : {}. Des lignes manquent.", reason(o)),
        Detail::Omitted(o) => tr_format!("Lines not shown: {}.", "Lignes non affichées : {}.", reason(o)),
        Detail::Binary => tr("Binary file: no text diff.", "Fichier binaire : pas de diff texte.").into(),
        Detail::Untracked => tr("Untracked file: contents not compared.", "Fichier non suivi : contenu non comparé.").into(),
        Detail::Conflicted => tr("Merge conflict: no diff shown.", "Conflit de fusion : aucun diff affiché.").into(),
        Detail::NoContentChange if matches!(file.change, ChangeKind::Renamed | ChangeKind::Copied) => {
            tr("Renamed without content change.", "Renommé sans changement de contenu.").into()
        }
        Detail::NoContentChange => tr("No line changed.", "Aucune ligne modifiée.").into(),
    })
}

/// Les deux chemins d'un renommage ; un ancien chemin non transmis est dit tel quel.
pub fn paths_text(file: &DiffFile) -> Option<String> {
    match (&file.old_path, file.change) {
        (Some(old), _) => Some(tr_format!("{} → {}", "{} → {}", old, file.path)),
        (None, ChangeKind::Renamed) => Some(tr_format!("Renamed to {} (previous path not provided)", "Renommé en {} (ancien chemin non transmis)", file.path)),
        _ => None,
    }
}

fn part_text(part: Option<Part>) -> &'static str {
    match part {
        Some(Part::Staged) => tr("Staged", "Indexé"),
        Some(Part::Unstaged) => tr("Modified", "Modifié"),
        Some(Part::Untracked) => tr("Untracked", "Non suivi"),
        Some(Part::Commits) | None => "",
    }
}

/// L'en-tête : les bornes retenues, ou l'état de la portée. `session` : `harness_changes`.
pub fn header_text(diff: &TaskDiff, session: Option<&inser_agents::harness::Changes>) -> String {
    let pair = |base: &str, head: &str| tr_format!("{} → {}", "{} → {}", base, head);
    let scope = diff.scope.label();
    match &diff.state {
        ScopeState::Session => match session.map(session_bounds) {
            Some(Ok((base, head))) => tr_format!("{} · {}", "{} · {}", scope, pair(&bound_text(&base), &bound_text(&head))),
            Some(Err(reason)) => tr_format!("{} · bounds unavailable: {}", "{} · bornes indisponibles : {}", scope, reason),
            None => tr_format!("{} · bounds unavailable", "{} · bornes indisponibles", scope),
        },
        ScopeState::Ready(view) => {
            let bounds = pair(&bound_text(&view.base), &bound_text(&view.head));
            match view.turn {
                Some(turn) => tr_format!("{} {} · {}", "{} {} · {}", scope, turn, bounds),
                None => tr_format!("{} · {}", "{} · {}", scope, bounds),
            }
        }
        ScopeState::Loading { .. } => tr_format!("{} · comparing…", "{} · comparaison…", scope),
        ScopeState::Unavailable(reason) => tr_format!("{} unavailable: {}", "{} indisponible : {}", scope, reason),
        ScopeState::Error { error, .. } => tr_format!("{} failed: {}", "{} en échec : {}", scope, error),
    }
}

/// Le nom à saisir pour une branche ou un commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefKind {
    Branch,
    Commit,
}

/// L'état de revue d'une vue [`CodeLines`] montrant un diff de session.
pub(super) struct ReviewDiff {
    pub(super) task_id: String,
    /// Le fichier choisi dans le diff de session (`set_diff`).
    pub(super) session: Option<FileChange>,
    store: Entity<DiffCompare>,
    applied: Option<TaskDiff>,
    /// Le fichier choisi dans une portée Git : partie et chemin.
    pick: Option<(Option<Part>, String)>,
    pub(super) model: Option<Rc<DiffModel>>,
    pub(super) layout: Layout,
    /// La ligne logique sélectionnée.
    pub(super) logical: Option<LineKey>,
    ref_kind: Option<RefKind>,
    /// La nature du texte saisi dans `ref_input`.
    ref_for: Option<RefKind>,
    ref_input: Option<Entity<InputState>>,
    _subs: Vec<Subscription>,
}

impl ReviewDiff {
    pub(super) fn split(&self) -> bool {
        self.layout == Layout::Split && self.model.is_some()
    }
}

impl CodeLines {
    /// Le diff de session choisi a changé : portée Session comme avant, sinon le même chemin
    /// dans la portée choisie.
    pub(super) fn review_set(&mut self, task_id: &str, file: Option<&FileChange>, cx: &mut Context<Self>) {
        let same_task = self.review.as_ref().is_some_and(|r| r.task_id == task_id);
        if !same_task {
            let store = DiffCompare::global(cx);
            let subs = vec![cx.observe(&store, |this, _, cx| this.review_apply(false, cx))];
            self.review = Some(ReviewDiff {
                task_id: task_id.into(),
                session: file.cloned(),
                store,
                applied: None,
                pick: file.map(|file| (None, file.path.clone())),
                model: None,
                layout: Layout::Unified,
                logical: None,
                ref_kind: None,
                ref_for: None,
                ref_input: None,
                _subs: subs,
            });
        } else if let Some(r) = self.review.as_mut() {
            if r.session.as_ref().map(|f| &f.path) != file.map(|f| &f.path) {
                r.pick = file.map(|f| (None, f.path.clone()));
            }
            r.session = file.cloned();
        }
        self.review_apply(true, cx);
    }

    /// La vue suit-elle déjà ce fichier de session ? (hors portée Session : même chemin, même contenu).
    pub(super) fn review_shows(&self, task_id: &str, file: Option<&FileChange>, cx: &App) -> bool {
        let Some(r) = &self.review else { return false };
        if r.task_id != task_id || r.session.as_ref() != file {
            return false;
        }
        match (r.store.read(cx).diff_of(task_id).scope.clone(), file) {
            (DiffScope::Session, Some(file)) if !file.binary => self.note.as_ref().is_some_and(|n| n.read(cx).matches(task_id, file)),
            _ => self.note.is_none(),
        }
    }

    /// Applique la portée et la présentation du store ; `session_changed` : `set_diff` vient
    /// de donner un autre fichier de session.
    pub(super) fn review_apply(&mut self, session_changed: bool, cx: &mut Context<Self>) {
        let Some(r) = self.review.as_ref() else { return };
        let diff = r.store.read(cx).diff_of(&r.task_id).clone();
        if !session_changed && r.applied.as_ref() == Some(&diff) {
            return;
        }
        let layout_only = r.applied.as_ref().is_some_and(|a| a.scope == diff.scope && a.state == diff.state) && !session_changed;
        let task_id = r.task_id.clone();
        let session = r.session.clone();
        let session_path = session.as_ref().map_or("", |s| s.path.as_str());
        if layout_only {
            self.review_layout(diff.layout, cx);
            if let Some(r) = self.review.as_mut() {
                r.applied = Some(diff);
            }
            return;
        }
        let (model, label, note): (Option<DiffModel>, SharedString, bool) = match &diff.state {
            ScopeState::Session => match session.as_ref() {
                Some(file) => {
                    let label = tr_format!("Diff for {}", "Diff de {}", file.path).into();
                    (Some(DiffModel::new(DiffFile::from_harness(file), cx)), label, !file.binary)
                }
                None => (None, tr("Session diff", "Diff de la session").into(), false),
            },
            ScopeState::Ready(view) => {
                let file = pick_file(view, r.pick.as_ref()).cloned();
                let label = tr_format!("{} diff for {}", "Diff {} de {}", diff.scope.label(), file.as_ref().map_or(session_path, |f| f.path.as_str())).into();
                (file.map(|f| DiffModel::new(f, cx)), label, false)
            }
            _ => (None, tr_format!("Diff for {}", "Diff de {}", session_path).into(), false),
        };
        // En portée Session, une relecture du même fichier garde la saisie de la note.
        let keep_note = note && session.as_ref().is_some_and(|f| self.note.as_ref().is_some_and(|n| n.read(cx).matches(&task_id, f)));
        if !keep_note && let Some(n) = self.note.take() {
            n.update(cx, |n, cx| n.invalidate(cx));
        }
        let logical = self.review.as_ref().and_then(|r| r.logical);
        let model = model.map(Rc::new);
        let rows = match (&model, diff.layout) {
            (Some(m), Layout::Unified) => unified_lines(m),
            (Some(m), Layout::Split) => split_lines(m),
            (None, _) => Vec::new(),
        };
        self.rows = Rc::new(rows);
        self.label = label;
        self.scrolled = None;
        self.selecting = false;
        self.selection = None;
        if !keep_note {
            self.target = None;
            if note && let Some(session) = session {
                let focus = self.focus.clone();
                self.note = Some(cx.new(|_| super::DiffNote::new(&task_id, &session, focus)));
            }
        }
        if let Some(r) = self.review.as_mut() {
            r.model = model;
            r.layout = diff.layout;
            r.applied = Some(diff);
        }
        self.reselect(logical);
        cx.notify();
    }

    /// Change de présentation sans relire : mêmes lignes, même ligne logique.
    fn review_layout(&mut self, layout: Layout, cx: &mut Context<Self>) {
        let Some(r) = self.review.as_mut() else { return };
        r.layout = layout;
        let logical = r.logical;
        if let Some(model) = r.model.clone() {
            self.rows = Rc::new(match layout {
                Layout::Unified => unified_lines(&model),
                Layout::Split => split_lines(&model),
            });
        }
        self.scrolled = None;
        self.selection = None;
        self.reselect(logical);
        cx.notify();
    }

    /// Resélectionne la ligne logique `key` si elle existe encore, et la montre.
    fn reselect(&mut self, key: Option<LineKey>) {
        let Some(r) = self.review.as_ref() else { return };
        let (Some(key), Some(model)) = (key, r.model.as_ref()) else { return };
        let Some(row) = locate(model.rows(), key).and_then(|i| display_of(r.layout, model, i)) else {
            // Absente dans cette base : rien n'est sélectionné à sa place.
            return;
        };
        let len = super::line_text(&self.rows[row]).chars().count();
        self.selection = Some(Selection { anchor: (row, 0), head: (row, len) });
        self.scroll.scroll_to_item(row, gpui_kit::ScrollStrategy::Center);
    }

    /// Mémorise la ligne logique sous la tête de la sélection.
    pub(super) fn remember_logical(&mut self) {
        let head = self.selection.map(|s| s.head.0);
        let Some(r) = self.review.as_mut() else { return };
        let key = head.and_then(|row| r.model.as_ref().and_then(|m| source_of(r.layout, m, row).map(|i| LineKey::of(&m.rows()[i]))));
        if key.is_some() {
            r.logical = key;
        }
    }

    /// La ligne logique sélectionnée (tests, capture).
    pub fn selected_line(&self) -> Option<LineKey> {
        self.review.as_ref().and_then(|r| r.logical)
    }

    /// La présentation et la portée affichées (tests, capture).
    pub fn shown_scope(&self) -> Option<(DiffScope, Layout)> {
        self.review.as_ref().and_then(|r| r.applied.as_ref().map(|a| (a.scope.clone(), r.layout)))
    }

    /// Sélectionne la ligne affichée `row` entière (clavier, tests).
    pub fn select_row(&mut self, row: usize, cx: &mut Context<Self>) {
        if row >= self.rows.len() {
            return;
        }
        let len = super::line_text(&self.rows[row]).chars().count();
        self.selection = Some(Selection { anchor: (row, 0), head: (row, len) });
        self.remember_logical();
        cx.notify();
    }

    /// Sélectionne les lignes affichées de `from` à `to`, entières, dans ce sens (tests, capture).
    pub fn select_rows(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        if from.max(to) >= self.rows.len() {
            return;
        }
        let len = |row: usize| super::line_text(&self.rows[row]).chars().count();
        self.selection = Some(if to >= from {
            Selection { anchor: (from, 0), head: (to, len(to)) }
        } else {
            Selection { anchor: (from, len(from)), head: (to, 0) }
        });
        self.remember_logical();
        cx.notify();
    }

    fn choose(&mut self, scope: DiffScope, cx: &mut Context<Self>) {
        let Some(r) = self.review.as_mut() else { return };
        r.ref_kind = None;
        let (store, id) = (r.store.clone(), r.task_id.clone());
        store.update(cx, |d, cx| d.choose(&id, scope, cx)).detach();
    }

    fn set_layout(&mut self, layout: Layout, cx: &mut Context<Self>) {
        let Some(r) = self.review.as_ref() else { return };
        let (store, id) = (r.store.clone(), r.task_id.clone());
        store.update(cx, |d, cx| d.set_layout(&id, layout, cx));
    }

    fn ask_ref(&mut self, kind: RefKind, window: &mut Window, cx: &mut Context<Self>) {
        let Some(r) = self.review.as_mut() else { return };
        // Un nom de branche ne devient jamais un début d'identifiant de commit.
        let other = r.ref_for.is_some_and(|k| k != kind);
        r.ref_kind = Some(kind);
        r.ref_for = Some(kind);
        let placeholder = match kind {
            RefKind::Branch => tr("Branch, e.g. main", "Branche, par ex. main"),
            RefKind::Commit => tr("Commit id", "Identifiant du commit"),
        };
        let input = match r.ref_input.clone() {
            Some(input) => input,
            None => {
                let input = cx.new(|cx| InputState::new(window, cx));
                let sub = cx.subscribe_in(&input, window, |this: &mut Self, _, ev: &InputEvent, _, cx| {
                    if matches!(ev, InputEvent::PressEnter { .. }) {
                        this.confirm_ref(cx);
                    }
                });
                if let Some(r) = self.review.as_mut() {
                    r._subs.push(sub);
                    r.ref_input = Some(input.clone());
                }
                input
            }
        };
        input.update(cx, |i, cx| {
            if other {
                i.set_value("", window, cx);
            }
            i.set_placeholder(placeholder, window, cx);
            i.focus(window, cx);
        });
        cx.notify();
    }

    fn confirm_ref(&mut self, cx: &mut Context<Self>) {
        let Some(r) = self.review.as_ref() else { return };
        let (Some(kind), Some(input)) = (r.ref_kind, r.ref_input.clone()) else { return };
        let value = input.read(cx).value().trim().to_string();
        if value.is_empty() {
            return;
        }
        let scope = match kind {
            RefKind::Branch => DiffScope::Branch(value),
            RefKind::Commit => DiffScope::Commit(value),
        };
        self.choose(scope, cx);
    }

    fn pick(&mut self, part: Option<Part>, path: String, cx: &mut Context<Self>) {
        if let Some(r) = self.review.as_mut() {
            r.pick = Some((part, path));
        }
        self.review_apply(true, cx);
    }

    /// L'en-tête (non focalisable) : bornes, modifications locales hors bornes, chemins, état.
    pub(super) fn review_header(&self, cx: &App) -> Option<AnyElement> {
        let r = self.review.as_ref()?;
        let t = *cx.tokens();
        let diff = r.store.read(cx).diff_of(&r.task_id).clone();
        let session = AgentsStore::try_global(cx).and_then(|s| s.read(cx).changes.get(&r.task_id).and_then(|c| c.data().cloned()));
        let header: SharedString = header_text(&diff, session.as_ref()).into();
        let problem = matches!(diff.state, ScopeState::Unavailable(_) | ScopeState::Error { .. });
        let local = diff.state.view().filter(|v| v.scope != DiffScope::Local).and_then(|v| local_text(&v.local));
        let model = r.model.clone();
        let paths = model.as_ref().and_then(|m| paths_text(&m.file));
        let detail = model.as_ref().and_then(|m| detail_text(&m.file));
        let missing = match (&diff.state, &model) {
            (ScopeState::Ready(view), None) if view.files.is_empty() => Some(tr("No changes in this scope.", "Aucun changement dans cette portée.").into()),
            (ScopeState::Ready(_), None) => Some(tr_format!("{} is unchanged in this scope.", "{} est inchangé dans cette portée.", r.pick.as_ref().map_or_else(|| r.session.as_ref().map_or("", |f| f.path.as_str()), |p| p.1.as_str()))),
            _ => None,
        };
        let line = |id: &'static str, text: String, color| {
            let text: SharedString = text.into();
            div().id(id).role(gpui_kit::Role::Label).aria_label(text.clone()).min_w_0().truncate().text_color(color).child(text).test_support()
        };
        Some(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .gap(px(2.0))
                .px(px(10.0))
                .py(px(4.0))
                .border_b_1()
                .border_color(t.divider)
                .text_role(typography::CAPTION, cx)
                .text_color(t.fg_muted)
                .child(
                    div()
                        .id("diff-bounds")
                        .role(if problem { gpui_kit::Role::Alert } else { gpui_kit::Role::Status })
                        .aria_label(header.clone())
                        .min_w_0()
                        .truncate()
                        .text_color(if problem { t.diag_warning } else { t.fg_soft })
                        .child(header)
                        .test_support(),
                )
                .when_some(local, |d, text| d.child(line("diff-local", text, t.diag_info)))
                .when_some(paths, |d, text| d.child(line("diff-paths", text, t.fg_muted)))
                .when_some(detail.or(missing), |d, text| d.child(line("diff-detail", text, t.diag_warning)))
                .into_any_element(),
        )
    }

    /// Les commandes : portée, nom de branche ou de commit, présentation, fichiers de la portée.
    pub(super) fn review_controls(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let r = self.review.as_ref()?;
        let t = *cx.tokens();
        let diff = r.store.read(cx).diff_of(&r.task_id).clone();
        let chip = |id: (&'static str, usize), label: SharedString, active: bool| {
            Button::new(id)
                .accessibility_label(if active { tr_format!("{} (selected)", "{} (choisi)", label) } else { label.to_string() })
                .flex_none()
                .control(Control::SM, (22.0, 6.0), cx)
                .px(px(7.0))
                .border_1()
                .border_color(if active { t.accent_line } else { t.hairline })
                .when(active, |d| d.bg(t.panel_active).text_color(t.fg))
                .when(!active, |d| d.text_color(t.fg_muted).hover(move |s| s.bg(t.chrome_hover).text_color(t.fg)))
                .cursor_pointer()
                .focus_visible(move |d| d.shadow(vec![focus_ring_bordered(t.accent)]))
                .child(label)
        };
        let scopes: [(SharedString, bool); 5] = [
            (tr("Session", "Session").into(), diff.scope == DiffScope::Session),
            (tr("Last turn", "Dernier tour").into(), diff.scope == DiffScope::LastTurn),
            (tr("Local", "Local").into(), diff.scope == DiffScope::Local),
            (tr("Branch…", "Branche…").into(), matches!(diff.scope, DiffScope::Branch(_)) || r.ref_kind == Some(RefKind::Branch)),
            (tr("Commit…", "Commit…").into(), matches!(diff.scope, DiffScope::Commit(_)) || r.ref_kind == Some(RefKind::Commit)),
        ];
        let scope_row = div()
            .id("diff-scopes")
            .role(gpui_kit::Role::Group)
            .aria_label(tr("Diff scope", "Portée du diff"))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(4.0))
            .children(scopes.into_iter().enumerate().map(|(k, (label, active))| {
                chip(("diff-scope", k), label, active).on_click(cx.listener(move |this, _, window, cx| match k {
                    0 => this.choose(DiffScope::Session, cx),
                    1 => this.choose(DiffScope::LastTurn, cx),
                    2 => this.choose(DiffScope::Local, cx),
                    3 => this.ask_ref(RefKind::Branch, window, cx),
                    _ => this.ask_ref(RefKind::Commit, window, cx),
                }))
            }))
            .child(div().flex_1())
            .child(
                div()
                    .id("diff-layouts")
                    .role(gpui_kit::Role::Group)
                    .aria_label(tr("Diff layout", "Présentation du diff"))
                    .flex()
                    .gap(px(4.0))
                    .child(chip(("diff-layout", 0usize), tr("Unified", "Unifiée").into(), r.layout == Layout::Unified).on_click(cx.listener(|this, _, _, cx| this.set_layout(Layout::Unified, cx))))
                    .child(chip(("diff-layout", 1usize), tr("Side by side", "Côte à côte").into(), r.layout == Layout::Split).on_click(cx.listener(|this, _, _, cx| this.set_layout(Layout::Split, cx)))),
            );
        let ref_row = r.ref_kind.zip(r.ref_input.clone()).map(|(kind, input)| {
            let label = match kind {
                RefKind::Branch => tr("Reference branch", "Branche de référence"),
                RefKind::Commit => tr("Commit to compare from", "Commit de départ"),
            };
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(
                    div()
                        .control(Control::SM, (24.0, 6.0), cx)
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .border_1()
                        .border_color(t.hairline)
                        .bg(t.fills().field)
                        .px(px(6.0))
                        .child(inser_ui::field::bare_input(&input, typography::INPUT.mono(), cx).aria_label(label)),
                )
                .child(chip(("diff-ref-go", 0usize), tr("Compare", "Comparer").into(), false).on_click(cx.listener(|this, _, _, cx| this.confirm_ref(cx))))
        });
        let files = diff.state.view().filter(|_| diff.scope != DiffScope::Session).map(|view| self.scope_files(view, cx));
        Some(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .gap(px(4.0))
                .px(px(8.0))
                .py(px(4.0))
                .border_t_1()
                .border_color(t.divider)
                .text_role(typography::CAPTION, cx)
                .child(scope_row)
                .children(ref_row)
                .children(files)
                .into_any_element(),
        )
    }

    /// Les fichiers de la portée : partie locale, état, chemins (renommage : les deux).
    fn scope_files(&self, view: &ScopeView, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let r = self.review.as_ref().expect("revue");
        let chosen = pick_file(view, r.pick.as_ref()).map(|f| (f.part, f.path.clone()));
        let omitted = view.files_omitted;
        div()
            .id("diff-scope-files")
            .role(gpui_kit::Role::List)
            .aria_label(tr("Files in this scope", "Fichiers de cette portée"))
            .flex()
            .flex_col()
            .max_h(px(96.0))
            .overflow_y_scroll()
            .when(view.files.is_empty(), |d| d.child(tr("No file changed in this scope.", "Aucun fichier modifié dans cette portée.")))
            .children(view.files.iter().enumerate().map(|(i, f)| {
                let active = chosen.as_ref().is_some_and(|(p, path)| *p == f.part && *path == f.path);
                let name = paths_text(f).filter(|_| f.old_path.is_some()).unwrap_or_else(|| f.path.clone());
                let part = part_text(f.part);
                let label: SharedString = if part.is_empty() { name.clone().into() } else { format!("{part} · {name}").into() };
                let (part_v, path) = (f.part, f.path.clone());
                Button::new(("diff-scope-file", i))
                    .accessibility_label(label.clone())
                    .flex_none()
                    // L'interligne du rôle (le bouton de base met 1) et 2 px au-dessus et au-dessous :
                    // l'anneau de focus ne passe pas sous les jambages.
                    .text_role(typography::CAPTION, cx)
                    .px(px(4.0))
                    .py(px(2.0))
                    .rounded(px(4.0))
                    .truncate()
                    .cursor_pointer()
                    .text_color(if active { t.fg } else { t.fg_soft })
                    .when(active, |d| d.bg(t.panel_active))
                    .hover(move |s| s.bg(t.chrome_hover))
                    .focus_visible(move |d| d.shadow(vec![focus_ring(t.accent)]))
                    .on_click(cx.listener(move |this, _, _, cx| this.pick(part_v, path.clone(), cx)))
                    .child(label)
            }))
            .when(omitted > 0, |d| {
                d.child(tr_format!("{} more file(s) not listed (limit reached).", "{} fichier(s) de plus non listé(s) (limite atteinte).", omitted))
            })
            .into_any_element()
    }
}

/// Le fichier choisi dans une portée : partie et chemin, sinon le même chemin, sinon le premier.
fn pick_file<'a>(view: &'a ScopeView, pick: Option<&(Option<Part>, String)>) -> Option<&'a DiffFile> {
    let Some((part, path)) = pick else { return view.files.first() };
    view.files
        .iter()
        .find(|f| f.part == *part && f.path == *path)
        .or_else(|| view.files_for(path).into_iter().next())
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_agents::harness::{Changes, ChangesState, DiffLine, FileStatus};
    use inser_agents::review::code_lines::{Changed, changed_split, changed_unified};
    use inser_agents::review::files::compare::{CompareSource, DiffCompareEvent};
    use inser_agents::store::{ChangesSlot, HarnessLink};
    use inser_core::git::compare::{Bound, ChangeStatus, ComparedFile, ComparedLine, Comparison, LocalSummary, Omitted, Scope};
    use inser_core::i18n::{Language, with_language};
    use futures::FutureExt as _;
    use futures::channel::oneshot;
    use futures::future::LocalBoxFuture;
    use gpui_kit::{Bounds, TestAppContext, WindowBounds, WindowOptions, size, test::TestWindowExt as _};
    use std::cell::RefCell;

    type Call = (Scope, u64, Option<oneshot::Sender<Result<Comparison, String>>>);

    const BASE: &str = "0000000aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const POINT: &str = "1111111bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    fn session_file() -> FileChange {
        let l = |a: Option<i64>, b: Option<i64>, kind, text: &str| DiffLine { a, b, kind, text: text.into() };
        FileChange {
            path: "src/écran.rs".into(),
            status: FileStatus::M,
            add: 2,
            del: 1,
            binary: false,
            lines: vec![
                l(Some(1), Some(1), DiffKind::Context, "un"),
                l(Some(2), None, DiffKind::Del, "deux"),
                l(None, Some(2), DiffKind::Add, "DEUX"),
                l(None, Some(3), DiffKind::Add, "deux bis"),
                l(Some(3), Some(4), DiffKind::Context, "trois"),
            ],
        }
    }

    fn model(file: DiffFile) -> DiffModel {
        DiffModel { split: split_rows(&file.rows), file, tokens: None }
    }

    /// « les deux présentations retrouvent les mêmes lignes modifiées, numéros de chaque côté »
    #[test]
    fn deux_presentations_memes_lignes() {
        let m = model(DiffFile::from_harness(&session_file()));
        let unified = unified_lines(&m);
        let split = split_lines(&m);
        assert_eq!(unified.len(), 5);
        assert_eq!(split.len(), 4);
        // Lignes modifiées lues dans chaque présentation, par leurs tons et numéros.
        let read = |lines: &[CodeLine], layout: Layout| {
            let mut c = Changed::default();
            for (row, line) in lines.iter().enumerate() {
                let pairs: Vec<usize> = match layout {
                    Layout::Unified => vec![row],
                    Layout::Split => m.split[row].left.into_iter().chain(m.split[row].right).collect(),
                };
                for i in pairs {
                    match m.file.rows[i].kind {
                        LineKind::Del => _ = c.removed.insert(m.file.rows[i].old.unwrap()),
                        LineKind::Add => _ = c.added.insert(m.file.rows[i].new.unwrap()),
                        LineKind::Context => {}
                    }
                }
                let _ = line;
            }
            c
        };
        assert_eq!(read(&unified, Layout::Unified), read(&split, Layout::Split));
        assert_eq!(read(&unified, Layout::Unified), changed_unified(&m.file.rows));
        assert_eq!(changed_unified(&m.file.rows), changed_split(&m.file.rows, &m.split));
        // Ligne « DEUX » : 3ᵉ ligne unifiée, 2ᵉ côte à côte, même source.
        assert_eq!(display_of(Layout::Unified, &m, 2), Some(2));
        assert_eq!(display_of(Layout::Split, &m, 2), Some(1));
        assert_eq!(source_of(Layout::Split, &m, 1), Some(2));
        assert_eq!(split[1].row.text, "DEUX");
        assert_eq!(split[1].tone, Some(RowTone::Inserted));
    }

    #[test]
    fn etats_explicites_et_chemins() {
        with_language(Language::French, || {
            let mut h = session_file();
            h.lines.clear();
            assert_eq!(detail_text(&DiffFile::from_harness(&h)).unwrap(), "Lignes non affichées : le harness a limité le diff.");
            h.binary = true;
            assert_eq!(detail_text(&DiffFile::from_harness(&h)).unwrap(), "Fichier binaire : pas de diff texte.");
            let moved = ComparedFile {
                part: Part::Commits,
                status: ChangeStatus::Renamed(100),
                path: "nouveau nom.rs".into(),
                old_path: Some("ancien\nnom.rs".into()),
                binary: false,
                lines: vec![],
                omitted: None,
            };
            let f = DiffFile::from_git(&moved);
            assert_eq!(paths_text(&f).unwrap(), "ancien\nnom.rs → nouveau nom.rs");
            assert_eq!(detail_text(&f).unwrap(), "Renommé sans changement de contenu.");
            let mut cut = moved.clone();
            cut.status = ChangeStatus::Modified;
            cut.lines = vec![ComparedLine { old: None, new: Some(1), text: "a".into() }];
            cut.omitted = Some(Omitted::FileLimit);
            assert!(detail_text(&DiffFile::from_git(&cut)).unwrap().starts_with("Diff partiel"));
        });
        with_language(Language::English, || {
            let mut h = session_file();
            h.status = FileStatus::R;
            assert_eq!(paths_text(&DiffFile::from_harness(&h)).unwrap(), "Renamed to src/écran.rs (previous path not provided)");
        });
    }

    #[test]
    fn en_tetes_des_bornes() {
        let data = Changes {
            state: ChangesState::Ready,
            repo: "/w/depot".into(),
            base: BASE.into(),
            checkpoint: Some(POINT.into()),
            applied: None,
            apply_recovery: None,
            assembly_recovery: None,
            files: vec![],
            truncated: false,
        };
        with_language(Language::English, || {
            assert_eq!(header_text(&TaskDiff::default(), Some(&data)), "Session · session base · 0000000aaa → last point · 1111111bbb");
            let mut no_point = data.clone();
            no_point.checkpoint = None;
            assert_eq!(header_text(&TaskDiff::default(), Some(&no_point)), "Session · bounds unavailable: No point has been recorded since the base.");
            let diff = TaskDiff { scope: DiffScope::LastTurn, layout: Layout::Split, state: ScopeState::Unavailable("The point before turn 3 is unknown.".into()) };
            assert_eq!(header_text(&diff, Some(&data)), "Last turn unavailable: The point before turn 3 is unknown.");
        });
        with_language(Language::French, || {
            assert_eq!(header_text(&TaskDiff::default(), Some(&data)), "Session · base de session · 0000000aaa → dernier point · 1111111bbb");
        });
    }

    /// Une source dont le test donne les réponses dans l'ordre voulu.
    #[derive(Clone, Default)]
    struct Held {
        calls: Rc<RefCell<Vec<Call>>>,
    }

    impl Held {
        fn answer(&self, index: usize, answer: impl FnOnce(u64) -> Comparison) {
            let (generation, tx) = {
                let mut calls = self.calls.borrow_mut();
                (calls[index].1, calls[index].2.take())
            };
            if let Some(tx) = tx {
                let _ = tx.send(Ok(answer(generation)));
            }
        }
    }

    impl CompareSource for Held {
        fn compare(&self, _repo: String, scope: Scope, generation: u64, _cx: &App) -> LocalBoxFuture<'static, Result<Comparison, String>> {
            let (tx, rx) = oneshot::channel();
            self.calls.borrow_mut().push((scope, generation, Some(tx)));
            rx.map(|r| r.unwrap_or_else(|_| Err("annulé".into()))).boxed_local()
        }
    }

    fn comparison(generation: u64, label: &str, files: Vec<ComparedFile>) -> Comparison {
        Comparison {
            repo: "/w/depot".into(),
            scope: Scope::Local,
            generation,
            base: Bound { label: label.into(), oid: Some(BASE.into()), ancestor_of: None },
            head: Bound { label: "HEAD".into(), oid: Some(POINT.into()), ancestor_of: None },
            files,
            files_omitted: 0,
            local: LocalSummary { staged: 1, unstaged: 0, untracked: 2, conflicted: 0 },
            worktree_stamp: None,
        }
    }

    fn git_file(path: &str, lines: &[(Option<u32>, Option<u32>, &str)]) -> ComparedFile {
        ComparedFile {
            part: Part::Commits,
            status: ChangeStatus::Modified,
            path: path.into(),
            old_path: None,
            binary: false,
            lines: lines.iter().map(|(old, new, text)| ComparedLine { old: *old, new: *new, text: (*text).into() }).collect(),
            omitted: None,
        }
    }

    /// Recette de la vue : portée Session, puis branche lente remplacée par un commit, réponse
    /// inversée, bascule côte à côte avec la même ligne logique, binaire et portion absente.
    #[gpui_kit::test]
    fn choix_de_portee_dans_la_vraie_vue(cx: &mut TestAppContext) {
        let held = Held::default();
        let (window, lines, compare) = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                s.link = HarnessLink::Ready;
                let task = serde_json::from_value(serde_json::json!({"taskId": "cible", "repo": "/w/depot", "engine": "codex", "state": "idle"})).unwrap();
                s.tasks.insert("cible".into(), task);
                let mut data: Changes = serde_json::from_value(serde_json::json!({"state": "ready", "repo": "/w/depot", "base": BASE, "checkpoint": POINT})).unwrap();
                data.files.push(session_file());
                s.changes.insert("cible".into(), ChangesSlot::Ready { data });
                s
            });
            AgentsStore::set_global(cx, store);
            let compare = DiffCompare::global(cx);
            compare.update(cx, |d, cx| d.set_source(Some(Rc::new(held.clone())), cx));
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(640.0), px(480.0)) })),
                ..Default::default()
            };
            let (window, lines) = gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| {
                    let mut lines = CodeLines::new(Vec::new(), "Diff", window, cx);
                    lines.set_diff("cible", Some(&session_file()), cx);
                    lines
                })
            })
            .unwrap();
            (window, lines, compare)
        });
        let events = Rc::new(RefCell::new(0usize));
        let seen = events.clone();
        cx.update(|cx| cx.subscribe(&compare, move |_, DiffCompareEvent::Changed(_), _| *seen.borrow_mut() += 1).detach());
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find("diff-bounds").label(), Some("Session · session base · 0000000aaa → last point · 1111111bbb"));
            assert_eq!(w.find(("diff-scope", 0usize)).label(), Some("Session (selected)"));
            assert_eq!(w.find(("diff-layout", 0usize)).label(), Some("Unified (selected)"));
            // Les remarques sur le diff de session restent disponibles, en premier au clavier.
            assert_eq!(w.find(("diff-comment", 1usize)).label(), Some("Comment on line 2 (before) of src/écran.rs"));
            w.press("tab", cx);
            assert_eq!(w.find(("diff-comment", 0usize)).focused(), Some(true));
            // Sélectionner « DEUX » puis passer côte à côte : même ligne logique.
            lines.update(cx, |l, cx| l.select_row(2, cx));
            w.click(("diff-layout", 1usize), cx);
            w.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
        let key = LineKey { old: None, new: Some(2) };
        cx.update(|cx| {
            let l = lines.read(cx);
            assert_eq!(l.shown_scope(), Some((DiffScope::Session, Layout::Split)));
            assert_eq!(l.selected_line(), Some(key));
            assert_eq!(l.selection.map(|s| s.head.0), Some(1));
            assert_eq!(l.len(), 4);
        });
        assert!(held.calls.borrow().is_empty(), "changer de vue ne relit rien");

        // Branche lente, puis commit : la première réponse arrive en dernier.
        cx.update_window(window, |_, w, cx| {
            w.click(("diff-scope", 3usize), cx);
            w.render_frame(cx);
            assert_eq!(w.find(("diff-scope", 3usize)).label(), Some("Branch… (selected)"));
            w.input("main", cx);
            w.press("enter", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find("diff-bounds").label(), Some("Branch main · comparing…"));
            w.click(("diff-scope", 4usize), cx);
            w.input("2222222c", cx);
            w.click(("diff-ref-go", 0usize), cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(held.calls.borrow().len(), 2);
        assert_eq!(held.calls.borrow()[0].0, Scope::Branch { reference: "main".into(), head: POINT.into() });
        // « DEUX » existe aussi dans la base du commit ; « ancien » n'y figure pas.
        held.answer(1, |g| comparison(g, "2222222c", vec![
            git_file("src/écran.rs", &[(Some(1), Some(1), "un"), (Some(2), Some(2), "DEUX"), (Some(3), None, "ancien"), (None, Some(3), "deux bis")]),
            ComparedFile { binary: true, ..git_file("logo.png", &[]) },
            ComparedFile { omitted: Some(Omitted::TotalLimit), ..git_file("gros.txt", &[]) },
        ]));
        held.answer(0, |g| comparison(g, "main", vec![git_file("src/écran.rs", &[(None, Some(1), "obsolète")])]));
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find("diff-bounds").label(), Some("Commit 2222222c · 2222222c · 0000000aaa → HEAD · 1111111bbb"));
            assert_eq!(w.find("diff-local").label(), Some("Local changes not included: 1 staged, 0 modified, 2 untracked"));
            assert_eq!(w.find(("diff-scope", 4usize)).label(), Some("Commit… (selected)"));
            assert_eq!(w.find(("diff-layout", 1usize)).label(), Some("Side by side (selected)"));
            // Aucune note sur une autre portée que la session.
            assert!(w.try_find(("diff-comment", 0usize)).is_none());
        })
        .unwrap();
        cx.update(|cx| {
            let l = lines.read(cx);
            assert_eq!(l.shown_scope(), Some((DiffScope::Commit("2222222c".into()), Layout::Split)));
            assert!(l.rows.iter().all(|r| r.row.text != "obsolète"));
            // La même ligne logique (après : 2) reste sélectionnée dans la nouvelle base.
            assert_eq!(l.selection.map(|s| l.rows[s.head.0].row.text.clone()).as_deref(), Some("DEUX"));
        });
        // Binaire et portion absente : explicites, jamais un diff vide.
        cx.update_window(window, |_, w, cx| {
            w.click(("diff-scope-file", 1usize), cx);
            w.render_frame(cx);
            assert_eq!(w.find("diff-detail").label(), Some("Binary file: no text diff."));
            w.click(("diff-scope-file", 2usize), cx);
            w.render_frame(cx);
            assert_eq!(w.find("diff-detail").label(), Some("Lines not shown: the comparison limit was reached."));
            // Retour à la session : le diff et ses remarques reviennent, sans relecture.
            w.click(("diff-scope", 0usize), cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find(("diff-comment", 1usize)).label(), Some("Comment on line 2 (before) of src/écran.rs"));
            assert_eq!(w.find(("diff-scope", 0usize)).label(), Some("Session (selected)"));
            // Mêmes commandes en français.
            with_language(Language::French, || {
                w.render_frame(cx);
                assert_eq!(w.find(("diff-scope", 0usize)).label(), Some("Session (choisi)"));
                assert_eq!(w.find(("diff-scope", 1usize)).label(), Some("Dernier tour"));
                assert_eq!(w.find(("diff-layout", 1usize)).label(), Some("Côte à côte (choisi)"));
                assert_eq!(w.find("diff-bounds").label(), Some("Session · base de session · 0000000aaa → dernier point · 1111111bbb"));
            });
        })
        .unwrap();
        cx.update_window(window, |_, w, cx| {
            // Les autres bases restent atteignables avec une session vide ou un binaire.
            lines.update(cx, |l, cx| l.set_diff("cible", None, cx));
            w.render_frame(cx);
            assert_eq!(w.find(("diff-scope", 1usize)).label(), Some("Last turn"));
            let mut binary = session_file();
            binary.binary = true;
            binary.lines.clear();
            lines.update(cx, |l, cx| l.set_diff("cible", Some(&binary), cx));
            w.render_frame(cx);
            assert_eq!(w.find("diff-detail").label(), Some("Binary file: no text diff."));
            assert!(lines.read(cx).note.is_none());
        }).unwrap();
        assert_eq!(held.calls.borrow().len(), 2);
        assert!(*events.borrow() > 0);
    }
}
