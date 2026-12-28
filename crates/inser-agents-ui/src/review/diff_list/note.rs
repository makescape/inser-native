//! Une remarque de revue prépare un message dans le brouillon de la session du diff. Elle s'écrit
//! sous la ligne visée, dans la liste continue des fichiers ([`super`]) : une seule saisie à la fois,
//! liée au fichier et aux lignes montrées à l'ouverture. Le texte ne passe ni par la file des
//! messages ni par un appel au moteur.
//!
//! US10 : la remarque devient une note ancrée, pièce séparée du brouillon (`compose::notes`) : une plage
//! d'un seul côté (la sélection des lignes, ou une ligne étendue par les flèches de la saisie),
//! vérifiée au moment de joindre puis avant l'envoi. Toute ligne affichée en reçoit une, dans toutes les
//! portées, dépliée ou non : ancrée aux deux bornes du diff de session quand elle est dans ce diff et
//! qu'il les a, sinon à la portée affichée et au texte (`compose::notes::shown`). Une sélection à
//! cheval sur deux côtés ou sur un bloc omis est refusée, avec ses parties à garder. Rien n'est publié
//! sur GitHub.
//!
//! AC-10.2 : sur un refus « bloc omis » du diff de session, « Charger les lignes masquées » les lit à
//! la borne du côté visé ou dans le dossier (`compose::notes::hidden`), puis replanifie la sélection.
//! Refus explicite si le dépôt n'est pas local, si la lecture échoue ou si le diff de session change ;
//! la scission reste proposée. Rien n'est écrit dans le dépôt.

use std::rc::Rc;

use gpui_kit::base::{Button, TestSupportExt as _};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, ClipboardItem, Context, Entity, FocusHandle, Focusable as _, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, Render, Role, SharedString, StatefulInteractiveElement, Styled, Subscription, WeakEntity,
    Window, div, px,
};
use inser_agents::compose::drafts::DraftsStore;
use inser_agents::compose::excerpts::{DraftScope, ExcerptRefusal};
use inser_agents::compose::notes::hidden::{self, HiddenRefusal, Loaded, Pending};
use inser_agents::compose::notes::shown::{Anchor, Compared};
use inser_agents::compose::notes::{self, NoteSide, NoteTarget, SelectionRefusal, plan};
use inser_agents::harness::{ChangesState, DiffLine, FileChange};
use inser_agents::review::code_lines::{DiffFile, DiffRow, LineKey, LineKind};
use inser_agents::review::diff_list::{FileKey, ShownRows};
use inser_agents::review::files::compare::{DiffCompare, ScopeState};
use inser_agents::store::{AgentsStore, ChangesSlot, HarnessLink};
use inser_agents::thread::nav::ThreadNav;
use inser_agents::toasts::{ToastAction, ToastOptions, Tone, toast};
use inser_core::i18n::{Language, current, tr};
use inser_core::tr_format;
use inser_ui::TokensExt as _;
use inser_ui::control::{Control, ControlStyle as _};
use inser_ui::primitives::{Lucide, focus_ring, focus_ring_on_fill, tooltip};
use inser_ui::typography::{self, Typography as _};

/// La saisie (px) : trois lignes de 18, ses marges et son filet.
const FIELD_HEIGHT: f32 = 68.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Side {
    Before,
    After,
}

impl Side {
    fn label(self, language: Language) -> &'static str {
        match (self, language) {
            (Self::Before, Language::English) => "before",
            (Self::Before, Language::French) => "avant",
            (Self::After, Language::English) => "after",
            (Self::After, Language::French) => "après",
        }
    }
}

impl std::fmt::Display for Side {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label(current()))
    }
}

/// Une ligne, ou une plage incluse `number..=last`, d'un côté.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Line {
    pub(super) number: u32,
    pub(super) last: u32,
    pub(super) side: Side,
}

impl Line {
    fn of(target: &NoteTarget) -> Self {
        let side = match target.side {
            notes::NoteSide::Before => Side::Before,
            notes::NoteSide::After => Side::After,
        };
        Self { number: target.first, last: target.last, side }
    }

    /// « 13 » ou « 8-12 ».
    fn numbers(&self) -> String {
        if self.last > self.number { format!("{}-{}", self.number, self.last) } else { self.number.to_string() }
    }
}

/// La ligne que désigne une remarque sur `row` : du côté où elle existe, après d'abord.
pub(super) fn anchor(row: &DiffRow) -> Option<Line> {
    let (number, side) = match row.kind {
        LineKind::Del => (row.old?, Side::Before),
        LineKind::Context if row.new.is_none() => (row.old?, Side::Before),
        LineKind::Add | LineKind::Context => (row.new?, Side::After),
    };
    (number > 0).then_some(Line { number, last: number, side })
}

/// Ajoute au texte du brouillon une remarque reprise après un changement du diff : sa référence, à
/// revérifier, puis ce qui avait été saisi.
pub(super) fn append(text: &mut String, path: &str, line: Line, comment: &str) -> bool {
    let body = comment.trim();
    if body.is_empty() {
        return false;
    }
    let path = path.replace('\r', "\\r").replace('\n', "\\n");
    let header = |language| {
        let side = line.side.label(language);
        let (title, warning) = match language {
            Language::English => ("Review of", "Check the reference again.\n"),
            Language::French => ("Revue de", "Référence à revérifier.\n"),
        };
        format!("{title} {path}:{} ({side})\n{warning}", line.numbers())
    };
    // Un brouillon persiste après un changement de langue. Comparer les en-têtes
    // générés dans les deux langues, sans traduire ni réécrire la saisie.
    let contains = |prefix: &str| {
        text.match_indices(prefix).any(|(i, _)| {
            (i == 0 || text[..i].ends_with('\n'))
                && text[i + prefix.len()..].strip_prefix(body)
                    .is_some_and(|after| after.trim().is_empty() || after.starts_with("\n\n"))
        })
    };
    let language = current();
    let prefix = header(language);
    if contains(&prefix) || Language::ALL.into_iter().any(|other| other != language && contains(&header(other))) {
        return false;
    }
    if !text.is_empty() {
        if !text.ends_with('\n') {
            text.push('\n');
        }
        if !text.ends_with("\n\n") {
            text.push('\n');
        }
    }
    text.push_str(&prefix);
    text.push_str(body);
    true
}

/// Relire au clic. Le fil peut avoir reçu du texte ou des pièces jointes pendant la saisie.
fn add_to_draft(task: &str, path: &str, line: Line, comment: &str, cx: &mut App) -> bool {
    DraftsStore::global(cx).update(cx, |drafts, cx| {
        if !drafts.loaded {
            drafts.load(cx);
        }
        let mut draft = drafts.draft(task);
        if !append(&mut draft.text, path, line, comment) {
            return false;
        }
        drafts.set_draft(task, draft, cx);
        true
    })
}

/// Un bouton secondaire de la saisie (même apparence qu'« Annuler »).
fn small_button(id: impl Into<gpui_kit::ElementId>, label: impl Into<SharedString>, cx: &App) -> Button {
    let t = *cx.tokens();
    let label: SharedString = label.into();
    Button::new(id)
        .accessibility_label(label.clone())
        .flex_none()
        .cursor_pointer()
        .control(Control::MD, (24.0, 6.0), cx)
        .px(px(8.0))
        .text_role(typography::BUTTON_SM, cx)
        .text_color(t.fg_soft)
        .focus_visible(move |s| s.shadow(vec![focus_ring(t.accent)]))
        .hover(move |s| s.bg(t.chrome_hover).text_color(t.fg))
        .child(label)
}

/// Un bouton d'icône de 24 px de la saisie : étendre la plage.
fn step_button(id: &'static str, icon: Lucide, label: &'static str, cx: &App) -> Button {
    let t = *cx.tokens();
    Button::new(id)
        .accessibility_label(label)
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .control_square(Control::MD, (24.0, 6.0), cx)
        .cursor_pointer()
        .text_color(t.fg_muted)
        .focus_visible(move |s| s.shadow(vec![focus_ring(t.accent)]))
        .hover(move |s| s.bg(t.chrome_hover).text_color(t.fg))
        .tooltip(move |w, cx| tooltip(label, w, cx))
        .child(Icon::new(icon).with_size(px(14.0)))
}

/// Une reconnexion démonte la vue et vide temporairement les tâches, même si le diff
/// n'a pas changé. La référence ne peut ensuite être réutilisée qu'après un choix explicite.
pub(super) struct SavedNote {
    pub(super) store: WeakEntity<AgentsStore>,
    pub(super) task: String,
    pub(super) repo: String,
    pub(super) path: String,
    pub(super) line: Line,
    pub(super) text: String,
}

impl SavedNote {
    fn same_session(&self, cx: &App) -> bool {
        let Some(store) = self.store.upgrade() else { return false };
        let s = store.read(cx);
        AgentsStore::try_global(cx).as_ref() == Some(&store)
            && s.session_connected(&self.task)
            && !self.repo.is_empty()
            && s.tasks.get(&self.task).is_some_and(|t| t.task_id == self.task && t.repo == self.repo)
    }

    pub(super) fn offer(self: Rc<Self>, cx: &mut App) {
        let info = tr_format!("Comment needs review · {}:{} ({}).", "Commentaire à vérifier · {}:{} ({}).", self.path, self.line.numbers(), self.line.side);
        let action = if self.same_session(cx) {
            ToastAction::new(tr("Add to draft", "Ajouter au brouillon"), move |cx| {
                if !self.same_session(cx) {
                    // L'activation a fermé la notification. Réoffrir la saisie, même sans session.
                    self.clone().offer(cx);
                    return;
                }
                let added = add_to_draft(&self.task, &self.path, self.line, &self.text, cx);
                if !DraftsStore::global(cx).update(cx, |d, cx| d.flush(&self.task, cx)) {
                    let warning = tr_format!("Comment not saved · {}:{} ({}).", "Commentaire non enregistré · {}:{} ({}).", self.path, self.line.numbers(), self.line.side);
                    self.copy_only(&warning, None, cx);
                    return;
                }
                let message = if added { tr("Comment added to your draft.", "Commentaire ajouté au brouillon.") } else { tr("This comment is already in your draft.", "Ce commentaire est déjà dans le brouillon.") };
                toast(cx, message, Tone::Info, ToastOptions::default());
            })
        } else {
            // Pendant la reconnexion, « Copier » reste disponible. L'abonnement ne dure
            // que le temps de cette notification et rend l'ajout possible dès le snapshot.
            let watch = self.store.upgrade().filter(|s| matches!(s.read(cx).link, HarnessLink::Connecting { .. })).map(|store| {
                let mut pending = Some(self.clone());
                cx.observe(&store, move |_, cx| {
                    if let Some(note) = pending.take_if(|note| note.same_session(cx)) {
                        note.offer(cx);
                    }
                })
            });
            self.copy_only(&info, watch, cx);
            return;
        };
        toast(cx, info, Tone::Warning, ToastOptions { action: Some(action), duration: Some(0) });
    }

    fn copy_only(&self, info: &str, watch: Option<Subscription>, cx: &mut App) {
        let text = self.text.clone();
        let action = ToastAction::new(tr("Copy", "Copier"), move |cx| {
            let _keep_alive = &watch;
            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
        });
        toast(cx, info, Tone::Warning, ToastOptions { action: Some(action), duration: Some(0) });
    }
}

/// AC-10.2 : le bloc omis de la sélection, lu dans le dépôt local.
enum Hidden {
    None,
    /// Lecture en cours, numérotée : une réponse d'une demande remplacée est écartée.
    Loading(u64),
    Loaded(Box<(Pending, Loaded)>),
    Refused(HiddenRefusal),
}

/// Le fichier affiché qu'une remarque vise.
#[derive(Clone)]
pub(super) struct Target {
    pub(super) anchor: Anchor,
    /// Tel qu'à l'ouverture.
    pub(super) file: Rc<DiffFile>,
    /// Dans le diff de session, tel que le harness l'a transmis.
    pub(super) change: Option<FileChange>,
}

#[derive(Clone, Copy)]
enum Rewrite {
    Lines,
    Origin,
}

struct Edit {
    target: Target,
    /// Ses lignes montrées à l'ouverture. La liste peut changer autour : la plage reste la même.
    shown: Rc<ShownRows>,
    /// Lignes choisies, de la première à la dernière incluses, rangs dans `shown`.
    rows: (usize, usize),
    /// La colonne visée en côte à côte, ou le côté gardé après une scission.
    side: Option<NoteSide>,
    /// La plage que donnent ces lignes, ou son refus.
    planned: Result<NoteTarget, SelectionRefusal>,
    store: WeakEntity<AgentsStore>,
    repo: String,
    revision: u64,
    hidden: Hidden,
    /// La relecture a changé les lignes ou leur origine, et si l'avis en a été montré :
    /// l'ajout l'attend.
    rewritten: Option<Rewrite>,
    warned: bool,
    input: Entity<TextareaState>,
    _subscriptions: [Subscription; 3],
}

impl Edit {
    /// Une ligne d'en face ne peut pas agrandir la plage de cette colonne.
    fn neighbor(&self, up: bool) -> Option<usize> {
        let exists = |&ix: &usize| match self.side {
            Some(NoteSide::Before) => self.shown.rows[ix].old.is_some(),
            Some(NoteSide::After) => self.shown.rows[ix].new.is_some(),
            None => true,
        };
        if up {
            (0..self.rows.0).rev().find(exists)
        } else {
            (self.rows.1 + 1..self.shown.rows.len()).find(exists)
        }
    }

    /// Les lignes d'un côté (les deux si `side` est vide), et la plage choisie parmi elles.
    fn lines(&self, side: Option<NoteSide>) -> (Vec<DiffLine>, (usize, usize)) {
        self.shown.note_lines(self.rows, side)
    }

    /// Replanifie après un changement de la plage ; un bloc chargé pour l'ancienne est oublié.
    fn replan(&mut self) {
        self.hidden = Hidden::None;
        let (lines, rows) = self.lines(self.side);
        self.planned = plan(&lines, rows.0, rows.1);
    }

    /// La plage choisie, normalisée sur un côté, ou pourquoi elle ne donne pas une note. Avec le
    /// bloc omis chargé : la plage replanifiée sur les lignes chargées.
    fn target(&self) -> Result<NoteTarget, SelectionRefusal> {
        match &self.hidden {
            Hidden::Loaded(loaded) => Ok(loaded.1.target),
            _ => self.planned.clone(),
        }
    }

    /// Les lignes choisies dans `now`, leur fichier relu, et si leur texte y est le même : à leur place ou
    /// décalées, à leur seul autre endroit, sinon ce qui est à leurs numéros. `None` : rien de tout cela.
    fn rows_in(&self, now: &ShownRows) -> Option<((usize, usize), bool)> {
        let (first, last) = self.rows;
        let was = self.shown.rows.get(first..=last)?;
        let same = |from: usize| {
            now.rows.get(from..from + was.len()).is_some_and(|rows| {
                rows.iter().zip(was).enumerate().all(|(i, (a, b))| {
                    a.kind == b.kind && if self.side == Some(NoteSide::Before) {
                        now.before_text(from + i).unwrap_or(&a.text) == self.shown.before_text(first + i).unwrap_or(&b.text)
                    } else {
                        a.text == b.text
                    }
                })
            })
        };
        let (key, old) = (LineKey::of(&was[0]), was[0].old);
        let kept = now.rows.iter().position(|r| LineKey::of(r) == key).filter(|at| same(*at));
        let shifted = || now.rows.iter().position(|r| old.is_some() && r.old == old).filter(|at| same(*at));
        let only = || {
            let mut found = (0..now.rows.len()).filter(|from| same(*from));
            found.next().filter(|_| found.next().is_none())
        };
        if let Some(from) = kept.or_else(shifted).or_else(only) {
            return Some(((from, from + was.len() - 1), true));
        }
        let ends = match &self.planned {
            Ok(target) => (now.row_at(target.side, target.first), now.row_at(target.side, target.last)),
            Err(_) => (now.locate(key), now.locate(LineKey::of(&was[was.len() - 1]))),
        };
        ends.0.zip(ends.1).filter(|(first, last)| first <= last).map(|rows| (rows, false))
    }

    /// La ligne ou la plage montrée et gardée en cas de reprise.
    fn line(&self) -> Option<Line> {
        match self.target() {
            Ok(target) => Some(Line::of(&target)),
            _ => self.shown.rows.get(self.rows.0).and_then(anchor),
        }
    }
}

/// Où se place la saisie dans la liste : son fichier, la première et la dernière ligne visées.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Place {
    pub(super) file: FileKey,
    pub(super) first: LineKey,
    pub(super) last: LineKey,
    pub(super) side: Option<NoteSide>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    Ready,
    Refreshing,
    Unavailable,
    Changed,
}

/// La source et la session sont celles du diff affiché au clic, y compris en vue partagée.
pub(super) struct DiffNote {
    task_id: String,
    compare: Entity<DiffCompare>,
    return_to: FocusHandle,
    /// Le focus est dans la saisie : la liste la garde montée même hors de vue.
    focus: FocusHandle,
    edit: Option<Edit>,
    /// Dernier numéro de lecture du bloc omis, et celle qu'un changement du diff a interrompue.
    loads: u64,
    interrupted: Option<u64>,
}

impl DiffNote {
    pub(super) fn new(task_id: &str, return_to: FocusHandle, cx: &mut Context<Self>) -> Self {
        Self { task_id: task_id.into(), compare: DiffCompare::global(cx), return_to, focus: cx.focus_handle(), edit: None, loads: 0, interrupted: None }
    }

    pub(super) fn focus(&self) -> &FocusHandle {
        &self.focus
    }

    pub(super) fn place(&self) -> Option<Place> {
        let edit = self.edit.as_ref()?;
        let key = |row: usize| edit.shown.rows.get(row).map(LineKey::of);
        Some(Place { file: FileKey::of(&edit.target.file), first: key(edit.rows.0)?, last: key(edit.rows.1)?, side: edit.side })
    }

    /// L'état de la source pour la saisie en cours, ou pour en ouvrir une sur `target`.
    fn source(&self, target: &Target, cx: &App) -> Source {
        let Some(store) = AgentsStore::try_global(cx) else { return Source::Changed };
        let store = store.read(cx);
        let Some(task) = store.tasks.get(&self.task_id) else { return Source::Changed };
        if self.edit.as_ref().is_some_and(|e| e.repo != task.repo) {
            return Source::Changed;
        }
        if store.link != HarnessLink::Ready {
            return Source::Unavailable;
        }
        if store.changes.get(&self.task_id).and_then(ChangesSlot::data).is_some_and(|data| data.repo != target.anchor.repo) {
            return Source::Changed;
        }
        let Some(change) = &target.change else {
            let diff = self.compare.read(cx).diff_of(&self.task_id);
            return match &diff.state {
                _ if !target.anchor.compared.shown_in(diff) => Source::Changed,
                ScopeState::Loading { .. } => Source::Refreshing,
                ScopeState::Unavailable(_) | ScopeState::Error { .. } => Source::Unavailable,
                ScopeState::Ready(view) if view.current(cx) && view.repo == target.anchor.repo
                    && view.checkout_id() == target.anchor.checkout && view.files.contains(&target.file) => Source::Ready,
                ScopeState::Ready(_) | ScopeState::Session => Source::Changed,
            };
        };
        match store.changes.get(&self.task_id) {
            Some(ChangesSlot::Loading { .. }) => Source::Refreshing,
            Some(ChangesSlot::Error { .. }) => Source::Unavailable,
            Some(ChangesSlot::Ready { data }) if data.state == ChangesState::Ready
                && self.edit.as_ref().is_none_or(|edit| edit.revision == store.changes_revision(&self.task_id))
                && data.files.contains(change) => Source::Ready,
            _ => Source::Changed,
        }
    }

    fn edit_source(&self, cx: &App) -> Option<Source> {
        self.edit.as_ref().map(|edit| self.source(&edit.target, cx))
    }

    /// Le diff a été relu pendant la saisie : elle continue sur ses lignes dans `target`, montrées par
    /// `shown`. Sans lignes où la poser, rien ne change ici : sa source a changé, elle va se fermer.
    pub(super) fn follow_file(&mut self, target: Target, shown: Rc<ShownRows>, cx: &mut Context<Self>) {
        let revision = AgentsStore::try_global(cx).map(|s| s.read(cx).changes_revision(&self.task_id));
        let Some((edit, revision)) = self.edit.as_mut().zip(revision) else { return };
        let (was, now) = (&edit.target.anchor, &target.anchor);
        if was.compared != now.compared || was.repo != now.repo {
            return;
        }
        if edit.target.file != target.file {
            let Some((rows, same)) = edit.rows_in(&shown) else { return };
            (edit.shown, edit.rows) = (shown, rows);
            let origin = edit.target.file.old_path != target.file.old_path
                || edit.target.file.unknown_origin() != target.file.unknown_origin();
            if origin || !same {
                edit.rewritten = Some(if origin { Rewrite::Origin } else { Rewrite::Lines });
                edit.warned = false;
            }
            let loading = matches!(edit.hidden, Hidden::Loading(_));
            edit.replan();
            if loading {
                edit.hidden = Hidden::Refused(HiddenRefusal::Changed);
            }
        }
        (edit.target, edit.revision) = (target, revision);
        cx.notify();
    }

    /// Même relevé, davantage de contexte visible. Les bornes de la saisie gardent
    /// leurs numéros et une extension peut désormais rejoindre les lignes dépliées.
    pub(super) fn unfold(&mut self, previous: &Rc<ShownRows>, shown: Rc<ShownRows>, cx: &mut Context<Self>) {
        let Some(place) = self.place() else { return };
        let Some(edit) = self.edit.as_mut().filter(|e| Rc::ptr_eq(&e.shown, previous)) else { return };
        let (Some(first), Some(last)) = (shown.locate(place.first), shown.locate(place.last)) else { return };
        edit.shown = shown;
        edit.rows = (first, last);
        edit.replan();
        cx.notify();
    }

    /// Un changement de portée, ou un diff relu sans ces lignes, ferme la saisie. Son texte est offert.
    pub(super) fn invalidate(&mut self, cx: &mut Context<Self>) {
        let Some(edit) = self.edit.take() else { return };
        if let Hidden::Loading(load) = edit.hidden {
            self.interrupted = Some(load);
        }
        let text = edit.input.read(cx).value().to_string();
        if !text.trim().is_empty() && let Some(line) = edit.line() {
            let note = Rc::new(SavedNote {
                store: edit.store,
                task: self.task_id.clone(),
                repo: edit.repo,
                path: edit.target.file.path.clone(),
                line,
                text,
            });
            cx.defer(move |cx| note.offer(cx));
        }
        cx.notify();
    }

    /// Ouvre la saisie sur la plage montrée, dans la colonne visée.
    pub(super) fn open(
        &mut self, target: Target, shown: Rc<ShownRows>, rows: (usize, usize), side: Option<NoteSide>, window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.edit_source(cx) == Some(Source::Changed) {
            self.invalidate(cx);
        }
        // Un clic encore en transit sur un diff remplacé.
        if self.edit.is_none() && self.source(&target, cx) == Source::Changed {
            return;
        }
        if rows.0 > rows.1 || shown.rows.get(rows.1).is_none() {
            return;
        }
        if let Some(edit) = &self.edit {
            let same = edit.side == side && FileKey::of(&edit.target.file) == FileKey::of(&target.file) && {
                let key = |s: &ShownRows, row: usize| s.rows.get(row).map(LineKey::of);
                (key(&edit.shown, edit.rows.0), key(&edit.shown, edit.rows.1)) == (key(&shown, rows.0), key(&shown, rows.1))
            };
            if same || !edit.input.read(cx).value().trim().is_empty() {
                if !same {
                    toast(cx, tr("Finish or cancel the current comment.", "Termine ou annule le commentaire en cours."), Tone::Info, ToastOptions::default());
                }
                window.focus(&edit.input.focus_handle(cx), cx);
                return;
            }
        }
        let input = cx.new(|cx| TextareaState::new(window, cx).auto_grow(3, 8).placeholder(tr("Add a comment…", "Ajouter un commentaire…")));
        let store = AgentsStore::global(cx);
        let revision = store.read(cx).changes_revision(&self.task_id);
        let Some(repo) = store.read(cx).tasks.get(&self.task_id).map(|t| t.repo.clone()) else { return };
        let follow = |this: &mut Self, cx: &mut Context<Self>| {
            if this.edit_source(cx) == Some(Source::Changed) {
                this.invalidate(cx);
            } else {
                cx.notify();
            }
        };
        let changes = cx.observe(&store, move |this, _, cx| follow(this, cx));
        let compared = cx.observe(&self.compare, move |this, _, cx| follow(this, cx));
        let subscription = cx.subscribe_in(&input, window, |this, input, event: &InputEvent, w, cx| {
            if this.edit.as_ref().is_none_or(|edit| edit.input != *input) {
                return;
            }
            match event {
                InputEvent::Change => cx.notify(),
                InputEvent::PressEnter { secondary: true, .. } => this.confirm(false, w, cx),
                _ => {}
            }
        });
        window.focus(&input.focus_handle(cx), cx);
        let mut edit = Edit {
            target, shown, rows, side, planned: Err(SelectionRefusal::NoLines),
            store: store.downgrade(), repo, revision, hidden: Hidden::None, rewritten: None, warned: false, input, _subscriptions: [subscription, changes, compared],
        };
        edit.replan();
        self.edit = Some(edit);
        cx.notify();
    }

    /// Ajoute à la plage la ligne au-dessus (`up`) ou en dessous ; le refus éventuel s'affiche.
    fn extend(&mut self, up: bool, cx: &mut Context<Self>) {
        let Some(edit) = self.edit.as_mut() else { return };
        let Some(next) = edit.neighbor(up) else { return };
        if up { edit.rows.0 = next; } else { edit.rows.1 = next; }
        edit.replan();
        cx.notify();
    }

    /// Scinde une sélection refusée : garde l'une de ses parties, de son seul côté.
    fn keep(&mut self, part: NoteTarget, cx: &mut Context<Self>) {
        if let Some(edit) = self.edit.as_mut()
            && let (Some(first), Some(last)) = (edit.shown.row_at(part.side, part.first), edit.shown.row_at(part.side, part.last))
        {
            edit.rows = (first, last);
            edit.side = Some(part.side);
            edit.replan();
        }
        cx.notify();
    }

    /// AC-10.2 : lit le bloc omis de la sélection refusée, à la borne du côté visé ou dans le
    /// dossier de la session. Rien n'est ajouté au brouillon ici ; le refus éventuel s'affiche sous la sélection.
    fn load_hidden(&mut self, cx: &mut Context<Self>) {
        let changes = AgentsStore::try_global(cx).and_then(|s| notes::session_changes(s.read(cx), &self.task_id).cloned());
        let revision = AgentsStore::try_global(cx).map(|s| s.read(cx).changes_revision(&self.task_id));
        let source = hidden::block_source(cx);
        let Some(edit) = self.edit.as_mut().filter(|e| !matches!(e.hidden, Hidden::Loading(_))) else { return };
        let Err(refusal) = &edit.planned else { return };
        // Le texte du côté visé : c'est lui que les lignes lues doivent prolonger.
        let (lines, rows) = edit.lines(refusal.parts().first().map(|p| p.side));
        let Err(refusal) = plan(&lines, rows.0, rows.1) else { return };
        let Some(change) = &edit.target.change else { return };
        let prepared = changes.ok_or(HiddenRefusal::Changed).and_then(|c| hidden::prepare_shown(&c, change, lines, rows, &refusal));
        let (pending, source) = match (prepared, source) {
            (Err(refusal), _) => {
                edit.hidden = Hidden::Refused(refusal);
                return cx.notify();
            }
            (Ok(_), None) => {
                edit.hidden = Hidden::Refused(HiddenRefusal::NotLocal);
                return cx.notify();
            }
            (Ok(pending), Some(source)) => (pending, source),
        };
        self.loads += 1;
        let load = self.loads;
        edit.hidden = Hidden::Loading(load);
        let read = hidden::read_all(source, &pending, cx);
        cx.spawn(async move |this, cx| {
            let read = read.await;
            let _ = this.update(cx, |this, cx| this.hidden_read(load, revision, pending, read, cx));
        })
        .detach();
        cx.notify();
    }

    /// Le retour de la lecture `load`. Une saisie fermée par un changement du diff le dit ; une
    /// saisie annulée ou une plage modifiée entre-temps écarte la réponse.
    fn hidden_read(&mut self, load: u64, revision: Option<u64>, pending: Pending, read: Result<Vec<inser_core::git::read_lines::LineBlock>, HiddenRefusal>, cx: &mut Context<Self>) {
        let now = AgentsStore::try_global(cx).and_then(|s| notes::session_changes(s.read(cx), &self.task_id).cloned());
        let moved = AgentsStore::try_global(cx).map(|s| s.read(cx).changes_revision(&self.task_id)) != revision;
        let Some(edit) = self.edit.as_mut().filter(|e| matches!(e.hidden, Hidden::Loading(n) if n == load)) else {
            // La saisie encore ouverte le dit déjà.
            let said = matches!(&self.edit, Some(Edit { hidden: Hidden::Refused(HiddenRefusal::Changed), .. }));
            if !said && (self.interrupted == Some(load) || moved) {
                toast(cx, HiddenRefusal::Changed.message(), Tone::Warning, ToastOptions::default());
            }
            return;
        };
        edit.hidden = match read.and_then(|read| hidden::finish(&pending, now.as_ref(), &read)) {
            Ok(loaded) => Hidden::Loaded(Box::new((pending, loaded))),
            Err(refusal) => Hidden::Refused(refusal),
        };
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.edit = None;
        window.focus(&self.return_to, cx);
        cx.notify();
    }

    fn confirm(&mut self, allow_quote: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = &self.edit else { return };
        let text = edit.input.read(cx).value().to_string();
        let quote = text.trim().is_empty();
        if quote && !allow_quote {
            return;
        }
        match self.source(&edit.target, cx) {
            Source::Refreshing | Source::Unavailable => return,
            Source::Changed => return self.invalidate(cx),
            // Relues à l'instant, avant toute image : l'avis d'abord.
            Source::Ready if edit.rewritten.is_some() && !edit.warned => return cx.notify(),
            Source::Ready => {}
        }
        let Ok(target) = edit.target() else { return };
        let (file, anchor) = (edit.target.file.clone(), edit.target.anchor.clone());
        // Le diff relu au clic : la note est vérifiée sur ces bornes et ces lignes.
        let session = (anchor.compared == Compared::Session)
            .then(|| AgentsStore::try_global(cx).and_then(|s| notes::session_changes(s.read(cx), &self.task_id).cloned()))
            .flatten();
        // Bloc omis chargé : les mêmes bornes et le même fichier qu'à la lecture, sinon rien.
        let (lines, rows, inside) = match &edit.hidden {
            Hidden::Loaded(loaded) if session.as_ref().is_some_and(|c| hidden::current(&loaded.0, c)) => {
                (loaded.1.lines.clone(), loaded.1.rows, true)
            }
            Hidden::Loaded(_) => {
                if let Some(edit) = self.edit.as_mut() {
                    edit.hidden = Hidden::Refused(HiddenRefusal::Changed);
                }
                return cx.notify();
            }
            // Les lignes montrées, du côté visé et avec son texte : celui du diff transmis.
            _ => {
                let (lines, rows) = edit.lines(Some(target.side));
                let sent = |row: usize| edit.shown.origin.get(row).is_some_and(Option::is_some);
                (lines, rows, sent(edit.rows.0) && sent(edit.rows.1))
            }
        };
        let scope = DraftScope { profile: crate::thread::excerpt_inbox::current_profile(cx), task: self.task_id.clone() };
        let result = DraftsStore::global(cx).update(cx, |drafts, cx| {
            if !drafts.loaded {
                drafts.load(cx);
            }
            let seen = drafts.excerpts_version(&scope.task);
            match session.filter(|c| !quote && inside && notes::bounds(c).is_some()) {
                Some(mut changes) => {
                    for change in changes.files.iter_mut().filter(|f| f.path == file.path) {
                        change.lines = lines.clone();
                    }
                    drafts.add_note(&scope, seen, &changes, &file.path, rows, &text, cx)
                }
                None => drafts.add_shown_note(
                    &scope, seen, &anchor, &file.path, Some(&file), &lines, rows, (!quote).then_some(text.as_str()), cx,
                ),
            }
        });
        let added = match result {
            Ok((id, _)) => Some(id),
            Err(ExcerptRefusal::AlreadyAdded) => None,
            // La saisie reste ouverte avec son texte ; le motif est dit.
            Err(refusal) => {
                toast(cx, refusal.message(), Tone::Error, ToastOptions::default());
                return;
            }
        };
        self.close(window, cx);
        let Some(id) = added else {
            toast(cx, tr("This comment is already in your draft.", "Ce commentaire est déjà dans le brouillon."), Tone::Info, ToastOptions::default());
            return;
        };
        let from = self.return_to.clone();
        crate::thread::excerpt_inbox::ExcerptInbox::global(cx).update(cx, |inbox, cx| {
            inbox.remember_note(&self.task_id, id, &from, cx);
        });
        ThreadNav::global(cx).update(cx, |nav, cx| nav.request_composer(&self.task_id, from.clone(), cx));
        // Si le fil n'est pas à l'écran, il n'a pas repris le focus. Signaler l'ajout une seule fois.
        window.defer(cx, move |w, cx| {
            if from.is_focused(w) {
                toast(cx, tr("Comment added to your draft.", "Commentaire ajouté au brouillon."), Tone::Info, ToastOptions::default());
            }
        });
    }
}

/// « ⌘ + Entrée », ou « Ctrl + Entrée ».
fn send_hint(cx: &App) -> String {
    let key = if cx.platform_info().is_mac() { "⌘" } else { "Ctrl" };
    tr_format!("{} + Enter to add a comment", "{} + Entrée pour commenter", key)
}

impl Render for DiffNote {
    fn render(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(edit) = &mut self.edit {
            edit.warned = edit.rewritten.is_some();
        }
        let Some(edit) = &self.edit else { return div().into_any_element() };
        let t = *cx.tokens();
        let path = super::texts::file_title(&edit.target.file);
        let target = edit.target();
        let label = match &target {
            Ok(target) => tr_format!("Comment on {} of {}", "Commentaire, {}, {}", target.label(), path),
            Err(_) => tr_format!("Comment on {}", "Commentaire sur {}", path),
        };
        let refusal = target.err();
        let (more_above, more_below) = (edit.neighbor(true).is_some(), edit.neighbor(false).is_some());
        let warning = match self.source(&edit.target, cx) {
            Source::Ready => None,
            Source::Refreshing => Some(tr("Rechecking diff…", "Relecture du diff en cours…")),
            Source::Unavailable => Some(tr(
                "Review the diff again before adding the comment. Your text is safe.",
                "Relis le diff avant d’ajouter le commentaire. Ta saisie est conservée.",
            )),
            Source::Changed => return div().into_any_element(),
        };
        let blocked = warning.is_some() || refusal.is_some();
        let disabled = blocked || edit.input.read(cx).value().trim().is_empty();
        let meta = |id: &'static str, text: SharedString, color, cx: &App| {
            div().id(id).role(Role::Label).aria_label(text.clone()).text_role(typography::META, cx).text_color(color).child(text).test_support()
        };
        // AC-10.2 : sur un bloc omis, la commande qui le charge, puis son état.
        let gap = edit.target.change.is_some() && matches!(refusal, Some(SelectionRefusal::Gap { .. }));
        let loading = matches!(edit.hidden, Hidden::Loading(_));
        let hidden_state = match &edit.hidden {
            Hidden::Loading(_) => Some(meta("diff-note-loading", tr("Loading the hidden lines…", "Chargement des lignes masquées…").into(), t.fg_muted, cx)),
            Hidden::Refused(refusal) => Some(meta("diff-note-load-refusal", refusal.message().into(), t.diag_warning, cx)),
            Hidden::Loaded(loaded) => {
                let (_, loaded) = &**loaded;
                let side = loaded.target.side.label();
                let from = match &loaded.revision {
                    Some(commit) => tr_format!("at revision {}", "à la révision {}", commit.chars().take(10).collect::<String>()),
                    None => tr("from the session folder", "depuis le dossier de la session").into(),
                };
                let text = if loaded.hidden == 1 {
                    tr_format!("1 hidden line loaded {} ({}).", "1 ligne masquée chargée {} ({}).", from, side)
                } else {
                    tr_format!("{} hidden lines loaded {} ({}).", "{} lignes masquées chargées {} ({}).", loaded.hidden, from, side)
                };
                Some(meta("diff-note-loaded", text.into(), t.fg_muted, cx))
            }
            Hidden::None => None,
        };
        // Le refus, les parties à garder et le chargement du bloc omis : seulement quand il y en a un.
        let refused = refusal.map(|refusal| {
            div().flex().flex_col().gap(px(6.0)).child(meta("diff-note-refusal", refusal.message().into(), t.diag_warning, cx)).child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(4.0))
                    .children(refusal.parts().iter().enumerate().map(|(k, part)| {
                        let part = *part;
                        small_button(("diff-note-part", k), part.keep_label(), cx).on_click(cx.listener(move |this, _, _, cx| this.keep(part, cx)))
                    }))
                    .when(gap, |d| {
                        d.child(
                            small_button("diff-note-load", tr("Load the hidden lines", "Charger les lignes masquées"), cx)
                                .aria_description(tr(
                                    "Reads them at the session’s revision, or from its folder, without writing anything.",
                                    "Les lit à la révision de la session, ou dans son dossier, sans rien écrire.",
                                ))
                                .disabled(loading)
                                .on_click(cx.listener(|this, _, _, cx| this.load_hidden(cx))),
                        )
                    }),
            )
        });
        // Ce que fait l'ajout : dit par l'infobulle et aux lecteurs d'écran, sans texte permanent.
        let effect = tr(
            "Added to this session’s draft as a separate note. Sent only to the agent, with your next message, never published on GitHub.",
            "Ajoutée au brouillon de la session comme note séparée. Envoyée seulement à l’agent, avec ton prochain message, jamais publiée sur GitHub.",
        );
        div()
            .id("diff-note")
            .role(Role::Group)
            .aria_label(label.clone())
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .min_w_0()
            .gap(px(6.0))
            .py(px(12.0))
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, w, cx| {
                if e.keystroke.key == "escape" {
                    this.close(w, cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .min_h(px(FIELD_HEIGHT))
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(t.hairline)
                    .px(px(10.0))
                    .py(px(6.0))
                    .bg(t.fills().field)
                    .text_color(t.fg)
                    .child(inser_ui::field::flush_textarea(Textarea::new(&edit.input).aria_label(label).appearance(false), typography::INPUT, cx)),
            )
            .children(refused)
            .children(hidden_state)
            .when_some(edit.rewritten, |d, reason| {
                let text = match reason {
                    Rewrite::Lines => tr(
                        "These lines changed while you were writing. Check them before adding the comment.",
                        "Ces lignes ont changé pendant la saisie. Vérifie-les avant d’ajouter le commentaire.",
                    ),
                    Rewrite::Origin => tr(
                        "The previous path changed while you were writing. Check the file and lines before adding the comment.",
                        "L’ancien chemin a changé pendant la saisie. Vérifie le fichier et les lignes avant d’ajouter le commentaire.",
                    ),
                };
                d.child(meta("diff-note-rewritten", text.into(), t.diag_warning, cx))
            })
            .when_some(warning, |d, text| d.child(meta("diff-note-warning", text.into(), t.diag_warning, cx)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    // L'aide est entière ou absente : trop longue, elle passe à une seconde ligne, hors du cadre.
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .flex_wrap()
                            .min_w_0()
                            .h(px(16.0))
                            .overflow_hidden()
                            .text_role(typography::CAPTION.leading(typography::Leading::Px(16.0)), cx)
                            .text_color(t.fg_muted)
                            .child(div().w(px(1.0)).h_full())
                            .child(div().id("diff-note-hint").flex_none().whitespace_nowrap().child(send_hint(cx)).test_support()),
                    )
                    .child(
                        step_button("diff-note-extend-up", Lucide::ChevronUp, tr("Add the line above", "Ajouter la ligne au-dessus"), cx)
                            .disabled(!more_above)
                            .when(!more_above, |b| b.opacity(0.4))
                            .on_click(cx.listener(|this, _, _, cx| this.extend(true, cx))),
                    )
                    .child(
                        step_button("diff-note-extend-down", Lucide::ChevronDown, tr("Add the line below", "Ajouter la ligne en dessous"), cx)
                            .disabled(!more_below)
                            .when(!more_below, |b| b.opacity(0.4))
                            .on_click(cx.listener(|this, _, _, cx| this.extend(false, cx))),
                    )
                    .child(
                        small_button("diff-note-cancel", tr("Cancel", "Annuler"), cx)
                            .accessibility_label(tr("Cancel comment", "Annuler le commentaire"))
                            .on_click(cx.listener(|this, _, w, cx| this.close(w, cx))),
                    )
                    .child(
                        small_button("diff-note-quote", tr("Quote", "Citer"), cx)
                            .accessibility_label(tr("Quote code", "Citer le code"))
                            .aria_description(effect)
                            .disabled(blocked)
                            .when(blocked, |b| b.opacity(0.5))
                            .tooltip(move |w, cx| tooltip(effect, w, cx))
                            .on_click(cx.listener(|this, _, w, cx| this.confirm(true, w, cx))),
                    )
                    .child(
                        Button::new("diff-note-add")
                            .accessibility_label(tr("Comment", "Commenter"))
                            .aria_description(effect)
                            .disabled(disabled)
                            .flex_none()
                            .control(Control::MD, (24.0, 6.0), cx)
                            .px(px(8.0))
                            .text_role(typography::BUTTON_SM.weight(gpui_kit::FontWeight::MEDIUM), cx)
                            .bg(t.accent)
                            .text_color(t.on_accent)
                            .when(disabled, |d| d.opacity(0.5))
                            .when(!disabled, |d| d.cursor_pointer().hover(|s| s.opacity(0.9)))
                            .focus_visible(move |s| s.shadow(focus_ring_on_fill(t.accent, t.on_accent)))
                            .tooltip(move |w, cx| tooltip(effect, w, cx))
                            .on_click(cx.listener(|this, _, w, cx| this.confirm(false, w, cx)))
                            .child(tr("Comment", "Commenter")),
                    ),
            )
            .test_support()
            .into_any_element()
    }
}
