//! Une remarque de revue prépare un message dans le brouillon de la session du diff.
//! Le texte ne passe ni par la file des messages ni par un appel au moteur.
//!
//! US10 : quand le diff de session a ses deux bornes établies (base et dernier point), la
//! remarque devient une note ancrée, pièce séparée du brouillon (`compose::notes`) : une plage
//! d'un seul côté (la sélection des lignes, ou une ligne étendue au clavier par « Ajouter la ligne
//! au-dessus / en dessous »), vérifiée au moment de joindre puis avant l'envoi. Une sélection
//! à cheval sur deux côtés ou sur un bloc omis est refusée, avec ses parties à garder. Sinon, la
//! remarque d'une ligne s'ajoute au texte du brouillon, comme avant. Rien n'est publié sur GitHub.
//!
//! AC-10.2 : sur un refus « bloc omis », « Charger les lignes masquées » les lit dans le dépôt
//! local à la borne du côté visé (`compose::notes::hidden`), puis replanifie la sélection. Refus
//! explicite si le dépôt n'est pas local, si la lecture échoue ou si le diff de session change ;
//! la scission reste proposée. Rien n'est écrit dans le dépôt.

use inser_ui::control::{Control, ControlStyle as _};
use std::rc::Rc;

use gpui_kit::base::{Button, TestSupportExt as _};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, ClipboardItem, Context, Entity, FocusHandle, Focusable as _, InteractiveElement, IntoElement,
    KeyDownEvent, MouseButton, ParentElement, Render, Role, SharedString, StatefulInteractiveElement, Styled, Subscription,
    WeakEntity, Window, div, px,
};
use inser_agents::compose::drafts::DraftsStore;
use inser_agents::compose::excerpts::{DraftScope, ExcerptRefusal};
use inser_agents::compose::notes::hidden::{self, HiddenRefusal, Loaded, Pending};
use inser_agents::compose::notes::{self, NoteTarget, SelectionRefusal, plan};
use inser_agents::harness::{ChangesState, DiffKind, DiffLine, FileChange};
use inser_agents::store::{AgentsStore, ChangesSlot, HarnessLink};
use inser_agents::thread::nav::ThreadNav;
use inser_agents::toasts::{ToastAction, ToastOptions, Tone, toast};
use inser_core::i18n::{Language, current, tr};
use inser_core::tr_format;
use inser_ui::TokensExt as _;
use inser_ui::primitives::{Lucide, focus_ring, focus_ring_on_fill, tooltip};
use inser_ui::typography::{self, Typography as _};

pub(super) const BUTTON_WIDTH: f32 = 22.0;
pub(super) const ROW_GROUP: &str = "diff-review-line";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Side {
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
struct Line {
    number: u32,
    last: u32,
    side: Side,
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

fn anchor(line: &DiffLine) -> Option<Line> {
    let (number, side) = match line.kind {
        DiffKind::Del => (line.a?, Side::Before),
        DiffKind::Context if line.b.is_none() => (line.a?, Side::Before),
        DiffKind::Add | DiffKind::Context => (line.b?, Side::After),
    };
    let number = u32::try_from(number).ok()?;
    (number > 0).then_some(Line { number, last: number, side })
}

enum Comment<'a> {
    New(&'a str),
    Recovered(&'a str),
}

fn append(text: &mut String, path: &str, line: Line, comment: Comment<'_>) -> bool {
    let (body, recovered) = match comment {
        Comment::New(s) => (s.trim(), false),
        Comment::Recovered(s) => (s.trim(), true),
    };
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
        let warning = if recovered { warning } else { "" };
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
fn add_to_draft(task: &str, path: &str, line: Line, comment: Comment<'_>, cx: &mut App) -> bool {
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
        .control(Control::LG, (28.0, 6.0), cx)
        .px(px(9.0))
        .text_role(typography::BUTTON_SM, cx)
        .text_color(t.fg_soft)
        .focus_visible(move |s| s.shadow(vec![focus_ring(t.accent)]))
        .hover(move |s| s.bg(t.chrome_hover))
        .child(label)
}

/// Une reconnexion démonte la vue et vide temporairement les tâches, même si le diff
/// n'a pas changé. La référence ne peut ensuite être réutilisée qu'après un choix explicite.
struct SavedNote {
    store: WeakEntity<AgentsStore>,
    task: String,
    repo: String,
    path: String,
    line: Line,
    text: String,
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

    fn offer(self: Rc<Self>, cx: &mut App) {
        let info = tr_format!("Comment needs review · {}:{} ({}).", "Commentaire à vérifier · {}:{} ({}).", self.path, self.line.numbers(), self.line.side);
        let action = if self.same_session(cx) {
            ToastAction::new(tr("Add to draft", "Ajouter au brouillon"), move |cx| {
                if !self.same_session(cx) {
                    // L'activation a fermé la notification. Réoffrir la saisie, même sans session.
                    self.clone().offer(cx);
                    return;
                }
                let added = add_to_draft(&self.task, &self.path, self.line, Comment::Recovered(&self.text), cx);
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

struct Edit {
    /// Lignes du fichier choisies, de la première à la dernière incluses.
    rows: (usize, usize),
    /// Note ancrée (bornes de session établies à l'ouverture), sinon remarque d'une ligne en texte.
    anchored: bool,
    store: WeakEntity<AgentsStore>,
    repo: String,
    revision: u64,
    hidden: Hidden,
    input: Entity<TextareaState>,
    _subscriptions: [Subscription; 2],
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
    file: FileChange,
    return_to: FocusHandle,
    edit: Option<Edit>,
    closed: bool,
    /// Dernier numéro de lecture du bloc omis.
    loads: u64,
}

impl DiffNote {
    pub(super) fn new(task_id: &str, file: &FileChange, return_to: FocusHandle) -> Self {
        Self { task_id: task_id.into(), file: file.clone(), return_to, edit: None, closed: false, loads: 0 }
    }

    pub(super) fn matches(&self, task_id: &str, file: &FileChange) -> bool {
        !self.closed && self.task_id == task_id && &self.file == file
    }

    fn source(&self, cx: &App) -> Source {
        let Some(store) = AgentsStore::try_global(cx) else { return Source::Changed };
        let store = store.read(cx);
        if self.closed || !store.tasks.contains_key(&self.task_id)
            || self.edit.as_ref().is_some_and(|e| e.repo != store.tasks[&self.task_id].repo)
        {
            return Source::Changed;
        }
        if store.link != HarnessLink::Ready {
            return Source::Unavailable;
        }
        match store.changes.get(&self.task_id) {
            Some(ChangesSlot::Loading { .. }) => Source::Refreshing,
            Some(ChangesSlot::Error { .. }) => Source::Unavailable,
            Some(ChangesSlot::Ready { data }) if data.state == ChangesState::Ready
                && self.edit.as_ref().is_none_or(|edit| edit.revision == store.changes_revision(&self.task_id))
                && data.files.contains(&self.file) => Source::Ready,
            _ => Source::Changed,
        }
    }

    /// Le diff de session a-t-il ses deux bornes établies ? Seul ce diff reçoit des notes ancrées.
    fn anchorable(&self, cx: &App) -> bool {
        AgentsStore::try_global(cx)
            .is_some_and(|s| notes::session_changes(s.read(cx), &self.task_id).and_then(notes::bounds).is_some())
    }

    /// La plage choisie, normalisée sur un côté, ou pourquoi elle ne donne pas une note. Avec le
    /// bloc omis chargé : la plage replanifiée sur les lignes chargées.
    fn target(&self, edit: &Edit) -> Result<NoteTarget, SelectionRefusal> {
        match &edit.hidden {
            Hidden::Loaded(loaded) => Ok(loaded.1.target),
            _ => plan(&self.file.lines, edit.rows.0, edit.rows.1),
        }
    }

    /// La ligne ou la plage montrée et gardée en cas de reprise.
    fn line_of(&self, edit: &Edit) -> Option<Line> {
        match self.target(edit) {
            Ok(target) if edit.anchored => Some(Line::of(&target)),
            _ => self.file.lines.get(edit.rows.0).and_then(anchor),
        }
    }

    /// Une relecture ou un changement de fichier invalide aussi les clics encore en transit.
    pub(super) fn invalidate(&mut self, cx: &mut Context<Self>) {
        self.closed = true;
        if let Some(edit) = self.edit.take() {
            let text = edit.input.read(cx).value().to_string();
            if !text.trim().is_empty() && let Some(line) = self.line_of(&edit) {
                let note = Rc::new(SavedNote {
                    store: edit.store,
                    task: self.task_id.clone(),
                    repo: edit.repo,
                    path: self.file.path.clone(),
                    line,
                    text,
                });
                cx.defer(move |cx| note.offer(cx));
            }
        }
        cx.notify();
    }

    /// Ouvre la saisie sur la ligne `index`, ou sur la sélection `selected` qui la contient
    /// (note ancrée seulement : la remarque en texte reste d'une ligne).
    fn open(&mut self, index: usize, selected: Option<(usize, usize)>, window: &mut Window, cx: &mut Context<Self>) {
        if self.source(cx) == Source::Changed {
            self.invalidate(cx);
            return;
        }
        let anchored = self.anchorable(cx);
        let rows = match selected {
            Some((a, b)) if anchored && a.min(b) <= index && index <= a.max(b) => (a.min(b), a.max(b)),
            _ => (index, index),
        };
        if let Some(edit) = &self.edit
            && (edit.rows == rows || !edit.input.read(cx).value().trim().is_empty())
        {
            if edit.rows != rows {
                toast(cx, tr("Finish or cancel the current comment.", "Termine ou annule le commentaire en cours."), Tone::Info, ToastOptions::default());
            }
            window.focus(&edit.input.focus_handle(cx), cx);
            return;
        }
        let input = cx.new(|cx| TextareaState::new(window, cx).auto_grow(1, 4)
            .submit_on_enter(true).placeholder(tr("Comment for the agent…", "Commentaire pour l’agent…")));
        let store = AgentsStore::global(cx);
        let revision = store.read(cx).changes_revision(&self.task_id);
        let repo = store.read(cx).tasks[&self.task_id].repo.clone();
        let changes = cx.observe(&store, |this, _, cx| {
            if this.source(cx) == Source::Changed {
                this.invalidate(cx);
            } else {
                cx.notify();
            }
        });
        let subscription = cx.subscribe_in(&input, window, |this, input, event: &InputEvent, w, cx| {
            if this.edit.as_ref().is_none_or(|edit| edit.input != *input) {
                return;
            }
            match event {
                InputEvent::Change => cx.notify(),
                InputEvent::PressEnter { shift: false, .. } => this.confirm(w, cx),
                _ => {}
            }
        });
        window.focus(&input.focus_handle(cx), cx);
        self.edit = Some(Edit {
            rows, anchored, store: store.downgrade(), repo, revision, hidden: Hidden::None, input, _subscriptions: [subscription, changes],
        });
        cx.notify();
    }

    /// Ajoute à la plage la ligne au-dessus (`up`) ou en dessous ; le refus éventuel s'affiche.
    /// Un bloc chargé pour l'ancienne plage est oublié.
    fn extend(&mut self, up: bool, cx: &mut Context<Self>) {
        let last = self.file.lines.len().saturating_sub(1);
        let Some(edit) = self.edit.as_mut().filter(|e| e.anchored) else { return };
        if up {
            edit.rows.0 = edit.rows.0.saturating_sub(1);
        } else {
            edit.rows.1 = (edit.rows.1 + 1).min(last);
        }
        edit.hidden = Hidden::None;
        cx.notify();
    }

    /// Scinde une sélection refusée : garde l'une de ses parties.
    fn keep(&mut self, part: NoteTarget, cx: &mut Context<Self>) {
        if let Some(edit) = self.edit.as_mut() {
            edit.rows = part.rows;
            edit.hidden = Hidden::None;
        }
        cx.notify();
    }

    /// AC-10.2 : lit le bloc omis de la sélection refusée dans le dépôt local, à la borne du côté
    /// visé. Rien n'est ajouté au brouillon ici ; le refus éventuel s'affiche sous la sélection.
    fn load_hidden(&mut self, cx: &mut Context<Self>) {
        let changes = AgentsStore::try_global(cx).and_then(|s| notes::session_changes(s.read(cx), &self.task_id).cloned());
        let revision = AgentsStore::try_global(cx).map(|s| s.read(cx).changes_revision(&self.task_id));
        let source = hidden::block_source(cx);
        let Some(edit) = self.edit.as_mut().filter(|e| e.anchored && !matches!(e.hidden, Hidden::Loading(_))) else { return };
        let Err(refusal) = plan(&self.file.lines, edit.rows.0, edit.rows.1) else { return };
        let prepared = changes.ok_or(HiddenRefusal::Changed).and_then(|c| hidden::prepare(&c, &self.file, edit.rows, &refusal));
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
            if self.closed || moved {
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

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = &self.edit else { return };
        let text = edit.input.read(cx).value().to_string();
        if text.trim().is_empty() {
            return;
        }
        match self.source(cx) {
            Source::Refreshing | Source::Unavailable => return,
            Source::Changed => return self.invalidate(cx),
            Source::Ready => {}
        }
        let added = if edit.anchored {
            if self.target(edit).is_err() {
                return;
            }
            // Le diff relu au clic : la note est vérifiée sur ces bornes et ces lignes.
            let Some(changes) = AgentsStore::try_global(cx).and_then(|s| notes::session_changes(s.read(cx), &self.task_id).cloned()) else { return };
            let scope = DraftScope { profile: crate::thread::excerpt_inbox::current_profile(cx), task: self.task_id.clone() };
            let path = self.file.path.clone();
            // Bloc omis chargé : les mêmes bornes et le même fichier qu'à la lecture, sinon rien.
            let (changes, rows) = match &edit.hidden {
                Hidden::Loaded(loaded) if hidden::current(&loaded.0, &changes) => (loaded.1.changes(&changes, &path), loaded.1.rows),
                Hidden::Loaded(_) => {
                    if let Some(edit) = self.edit.as_mut() {
                        edit.hidden = Hidden::Refused(HiddenRefusal::Changed);
                    }
                    return cx.notify();
                }
                _ => (changes, edit.rows),
            };
            let result = DraftsStore::global(cx).update(cx, |drafts, cx| {
                if !drafts.loaded {
                    drafts.load(cx);
                }
                let seen = drafts.excerpts_version(&scope.task);
                drafts.add_note(&scope, seen, &changes, &path, rows, &text, cx)
            });
            match result {
                Ok(_) => true,
                Err(ExcerptRefusal::AlreadyAdded) => false,
                // La saisie reste ouverte avec son texte ; le motif est dit.
                Err(refusal) => {
                    toast(cx, refusal.message(), Tone::Error, ToastOptions::default());
                    return;
                }
            }
        } else {
            let Some(line) = self.line_of(edit) else { return };
            add_to_draft(&self.task_id, &self.file.path, line, Comment::New(&text), cx)
        };
        self.close(window, cx);
        if !added {
            toast(cx, tr("This comment is already in your draft.", "Ce commentaire est déjà dans le brouillon."), Tone::Info, ToastOptions::default());
            return;
        }
        let from = self.return_to.clone();
        ThreadNav::global(cx).update(cx, |nav, cx| nav.request_composer(&self.task_id, from.clone(), cx));
        // Si le fil n'est pas à l'écran, il n'a pas repris le focus. Signaler l'ajout une seule fois.
        window.defer(cx, move |w, cx| {
            if from.is_focused(w) {
                toast(cx, tr("Comment added to your draft.", "Commentaire ajouté au brouillon."), Tone::Info, ToastOptions::default());
            }
        });
    }

    /// Le bouton de remarque de la ligne `index` ; `selected` : les lignes du fichier choisies dans
    /// la vue, de la première à la dernière. Sur une ligne de cette sélection, la note la couvre.
    pub(super) fn button(view: &Entity<Self>, index: usize, number: impl IntoElement, selected: Option<(usize, usize)>, cx: &App) -> gpui_kit::AnyElement {
        let t = *cx.tokens();
        let data = view.read(cx);
        let Some(line) = data.file.lines.get(index).and_then(anchor) else {
            return div().pl(px(BUTTON_WIDTH)).child(number).into_any_element();
        };
        let selected = selected.filter(|(a, b)| a != b && *a <= index && index <= *b && data.anchorable(cx));
        let label: SharedString = match selected {
            Some(_) => tr_format!("Comment on the selected lines of {}", "Commenter les lignes sélectionnées de {}", data.file.path),
            None => tr_format!("Comment on line {} ({}) of {}", "Commenter la ligne {} ({}) de {}", line.number, line.side, data.file.path),
        }
        .into();
        let target = view.downgrade();
        Button::new(("diff-comment", index))
            .accessibility_label(label.clone())
            .flex_none()
            .rounded(px(5.0))
            .cursor_pointer()
            .text_color(if index == 0 { t.fg_muted } else { gpui_kit::transparent_black().into() })
            .group_hover(ROW_GROUP, move |s| s.text_color(t.fg))
            .focus_visible(move |s| s.bg(t.selection).text_color(t.fg))
            .hover(move |s| s.bg(t.panel_active).text_color(t.fg))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(move |_, w, cx| {
                let _ = target.update(cx, |this, cx| this.open(index, selected, w, cx));
            })
            .tooltip(move |w, cx| tooltip(label.clone(), w, cx))
            .child(div().w(px(BUTTON_WIDTH)).flex().justify_center().child(Icon::new(Lucide::Plus).with_size(px(13.0))))
            .child(number)
            .into_any_element()
    }
}

impl Render for DiffNote {
    fn render(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(edit) = &self.edit else { return div().h_0().into_any_element() };
        let t = *cx.tokens();
        let target = edit.anchored.then(|| self.target(edit));
        let (label, place): (String, String) = match (&target, self.line_of(edit)) {
            (Some(Ok(target)), _) => (
                tr_format!("Comment on {} of {}", "Commentaire, {}, {}", target.label(), self.file.path),
                format!("· {}", target.label()),
            ),
            (Some(Err(_)), _) => (
                tr_format!("Comment on {}", "Commentaire sur {}", self.file.path),
                tr("· selection to fix", "· sélection à corriger").into(),
            ),
            (None, Some(line)) => (
                tr_format!("Comment on line {} ({}) of {}", "Commentaire sur la ligne {} ({}) de {}", line.number, line.side, self.file.path),
                tr_format!("· line {} ({})", "· ligne {} ({})", line.number, line.side),
            ),
            (None, None) => return div().h_0().into_any_element(),
        };
        let refusal = target.as_ref().and_then(|t| t.as_ref().err()).cloned();
        let (first_row, last_row) = (edit.rows.0 == 0, edit.rows.1 + 1 >= self.file.lines.len());
        let anchored = edit.anchored;
        let warning = match self.source(cx) {
            Source::Ready => None,
            Source::Refreshing => Some(tr("Rechecking diff…", "Relecture du diff en cours…")),
            Source::Unavailable => Some(tr(
                "Review the diff again before adding the comment. Your text is safe.",
                "Relis le diff avant d’ajouter le commentaire. Ta saisie est conservée.",
            )),
            Source::Changed => return div().h_0().into_any_element(),
        };
        let disabled = warning.is_some() || refusal.is_some() || edit.input.read(cx).value().trim().is_empty();
        let meta = |id: &'static str, text: SharedString, color, cx: &App| {
            div().id(id).role(Role::Label).aria_label(text.clone()).text_role(typography::META, cx).text_color(color).child(text).test_support()
        };
        // AC-10.2 : sur un bloc omis, la commande qui le charge, puis son état.
        let gap = matches!(refusal, Some(SelectionRefusal::Gap { .. }));
        let loading = matches!(edit.hidden, Hidden::Loading(_));
        let hidden_state = match &edit.hidden {
            Hidden::Loading(_) => Some(meta("diff-note-loading", tr("Loading the hidden lines…", "Chargement des lignes masquées…").into(), t.fg_muted, cx)),
            Hidden::Refused(refusal) => Some(meta("diff-note-load-refusal", refusal.message().into(), t.diag_warning, cx)),
            Hidden::Loaded(loaded) => {
                let (pending, loaded) = &**loaded;
                let revision: String = pending.requests.first().map(|r| r.rev.chars().take(10).collect()).unwrap_or_default();
                let side = loaded.target.side.label();
                let text = if loaded.hidden == 1 {
                    tr_format!("1 hidden line loaded at revision {} ({}).", "1 ligne masquée chargée à la révision {} ({}).", revision, side)
                } else {
                    tr_format!("{} hidden lines loaded at revision {} ({}).", "{} lignes masquées chargées à la révision {} ({}).", loaded.hidden, revision, side)
                };
                Some(meta("diff-note-loaded", text.into(), t.fg_muted, cx))
            }
            Hidden::None => None,
        };
        // Note ancrée : plage, refus et parties à garder, extension au clavier, envoi privé.
        let range = anchored.then(|| {
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .when_some(refusal.clone(), |d, refusal| {
                    d.child(meta("diff-note-refusal", refusal.message().into(), t.diag_warning, cx)).child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(6.0))
                            .children(refusal.parts().iter().enumerate().map(|(k, part)| {
                                let part = *part;
                                small_button(("diff-note-part", k), part.keep_label(), cx)
                                    .on_click(cx.listener(move |this, _, _, cx| this.keep(part, cx)))
                            }))
                            .when(gap, |d| {
                                d.child(
                                    small_button("diff-note-load", tr("Load the hidden lines", "Charger les lignes masquées"), cx)
                                        .aria_description(tr(
                                            "Reads them from the local repository at the session’s revision, without writing anything.",
                                            "Les lit dans le dépôt local, à la révision de la session, sans rien écrire.",
                                        ))
                                        .disabled(loading)
                                        .on_click(cx.listener(|this, _, _, cx| this.load_hidden(cx))),
                                )
                            }),
                    )
                })
                .children(hidden_state)
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(6.0))
                        .child(
                            small_button("diff-note-extend-up", tr("Add the line above", "Ajouter la ligne au-dessus"), cx)
                                .disabled(first_row)
                                .on_click(cx.listener(|this, _, _, cx| this.extend(true, cx))),
                        )
                        .child(
                            small_button("diff-note-extend-down", tr("Add the line below", "Ajouter la ligne en dessous"), cx)
                                .disabled(last_row)
                                .on_click(cx.listener(|this, _, _, cx| this.extend(false, cx))),
                        ),
                )
                .child(meta(
                    "diff-note-private",
                    tr(
                        "Added to this session’s draft as a separate note. Sent only to the agent, never published on GitHub.",
                        "Ajoutée au brouillon de la session comme note séparée. Envoyée seulement à l’agent, jamais publiée sur GitHub.",
                    )
                    .into(),
                    t.fg_muted,
                    cx,
                ))
        });
        let text_only = (!anchored).then(|| {
            meta(
                "diff-note-text-only",
                tr(
                    "The session’s base or point is unknown: this comment is added to the draft as text, without an anchor.",
                    "La base ou le point de la session est inconnu : ce commentaire est ajouté au brouillon en texte, sans ancrage.",
                )
                .into(),
                t.fg_muted,
                cx,
            )
        });
        div()
            .id("diff-note")
            .role(Role::Group)
            .aria_label(label.clone())
            .flex()
            .flex_col()
            .flex_none()
            .min_w_0()
            .border_t_1()
            .border_color(t.divider)
            .bg(t.panel)
            .gap(px(8.0))
            .p(px(10.0))
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, w, cx| {
                if e.keystroke.key == "escape" {
                    this.close(w, cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .text_role(typography::META, cx)
                    .text_color(t.fg_muted)
                    .child(Icon::new(Lucide::MessageCircle).with_size(px(13.0)))
                    .child(div().min_w_0().truncate().child(self.file.path.clone()))
                    .child(div().flex_none().text_color(t.fg).child(place)),
            )
            .children(range)
            .children(text_only)
            .child(
                div()
                    .rounded(px(7.0))
                    .border_1()
                    .border_color(t.hairline)
                    .px(px(9.0))
                    .py(px(6.0))
                    .bg(t.thread)
                    .text_color(t.fg)
                    .child(inser_ui::field::flush_textarea(
                        Textarea::new(&edit.input).aria_label(label).appearance(false),
                        typography::COMPOSER,
                        cx,
                    )),
            )
            .when_some(warning, |d, text| {
                d.child(
                    div()
                        .id("diff-note-warning")
                        .role(Role::Label)
                        .aria_label(text)
                        .text_role(typography::META, cx)
                        .text_color(t.diag_warning)
                        .child(text),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .gap(px(6.0))
                    .child(
                        Button::new("diff-note-cancel")
                            .accessibility_label(tr("Cancel comment", "Annuler le commentaire"))
                            .flex_none()
                            .cursor_pointer()
                            .control(Control::LG, (28.0, 6.0), cx)
                            .px(px(9.0))
                            .text_role(typography::BUTTON_SM, cx)
                            .text_color(t.fg_soft)
                            .focus_visible(move |s| s.shadow(vec![focus_ring(t.accent)]))
                            .hover(move |s| s.bg(t.chrome_hover))
                            .on_click(cx.listener(|this, _, w, cx| this.close(w, cx)))
                            .child(tr("Cancel", "Annuler")),
                    )
                    .child(
                        Button::new("diff-note-add")
                            .accessibility_label(tr("Add to draft", "Ajouter au brouillon"))
                            .aria_description(if anchored {
                                tr("You can still edit, move or remove the note in the session’s draft.", "La note reste modifiable, déplaçable et supprimable dans le brouillon de la session.")
                            } else {
                                tr("You can still edit the comment in the session’s message field.", "Le commentaire reste modifiable dans le champ de la session.")
                            })
                            .disabled(disabled)
                            .flex_none()
                            .control(Control::LG, (28.0, 6.0), cx)
                            .px(px(10.0))
                            .text_role(typography::BUTTON_SM, cx)
                            .bg(t.fg)
                            .text_color(t.chrome)
                            .when(disabled, |d| d.opacity(0.5))
                            .when(!disabled, |d| d.cursor_pointer())
                            .focus_visible(move |s| s.shadow(focus_ring_on_fill(t.accent, t.chrome)))
                            .hover(move |s| s.bg(t.fg_soft))
                            .on_click(cx.listener(|this, _, w, cx| this.confirm(w, cx)))
                            .child(tr("Add to draft", "Ajouter au brouillon")),
                    ),
            )
            .test_support()
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::review::CodeLines;
    use gpui_kit::{Bounds, WindowBounds, WindowOptions, size, test::TestWindowExt as _};
    use inser_agents::compose::drafts::{Draft, DraftFile};
    use inser_agents::compose::storage::{LocalStore, set_local_store};
    use inser_agents::harness::{Changes, FileStatus};
    use inser_agents::toasts::{Clock, ToastsStore, activate_toast};

    fn file() -> FileChange {
        FileChange {
            path: "src/écran.ts".into(),
            status: FileStatus::M,
            add: 1,
            del: 1,
            binary: false,
            lines: vec![
                DiffLine { kind: DiffKind::Del, a: Some(12), b: None, text: "avant".into() },
                DiffLine { kind: DiffKind::Add, a: None, b: Some(13), text: "après".into() },
                DiffLine { kind: DiffKind::Context, a: Some(13), b: Some(14), text: "contexte".into() },
            ],
        }
    }

    /// La note du diff, ouverte au clic, garde sa bordure au focus.
    #[gpui_kit::test]
    fn la_note_du_diff_garde_sa_bordure_au_focus(cx: &mut gpui_kit::TestAppContext) {
        let (window, _) = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_local_store(cx, LocalStore::memory());
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                s.link = HarnessLink::Ready;
                let task = serde_json::from_value(serde_json::json!({
                    "taskId": "cible", "repo": "/r", "engine": "codex", "state": "running"
                })).unwrap();
                s.tasks.insert("cible".into(), task);
                let mut data: Changes = serde_json::from_value(serde_json::json!({
                    "state": "ready", "repo": "/r", "base": "origine"
                })).unwrap();
                data.files.push(file());
                s.changes.insert("cible".into(), ChangesSlot::Ready { data });
                s
            });
            AgentsStore::set_global(cx, store);
            DraftsStore::global(cx).update(cx, |d, cx| d.load(cx));
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(312.0), px(380.0)) })),
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| {
                    let mut lines = CodeLines::new(Vec::new(), "Diff", window, cx);
                    lines.set_diff("cible", Some(&file()), cx);
                    lines
                })
            }).unwrap()
        });
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            w.click(("diff-comment", 1usize), cx);
            assert!(w.try_find("diff-note-add").is_some(), "note ouverte");
            inser_ui::assert_focus_keeps_borders!("note du diff", w, cx);
        }).unwrap();
    }

    #[test]
    fn le_numero_vient_du_bon_cote_du_diff() {
        let f = file();
        assert_eq!(anchor(&f.lines[0]).unwrap(), Line { number: 12, last: 12, side: Side::Before });
        assert_eq!(anchor(&f.lines[1]).unwrap(), Line { number: 13, last: 13, side: Side::After });
        assert_eq!(anchor(&f.lines[2]).unwrap(), Line { number: 14, last: 14, side: Side::After });
        let mut bad = f.lines[1].clone();
        for n in [None, Some(-2), Some(0), Some(i64::MAX)] {
            bad.b = n;
            assert_eq!(anchor(&bad), None);
        }
    }

    /// Deux blocs : lignes 6 à 13 (retraits 8 à 10, ajouts 8 à 12), puis un trou, lignes 20 à 22
    /// retirées au milieu d'un contexte.
    fn lines_with_gap() -> Vec<DiffLine> {
        let mut lines = Vec::new();
        let mut push = |kind, a: Option<i64>, b: Option<i64>, text: String| lines.push(DiffLine { kind, a, b, text });
        push(DiffKind::Context, Some(6), Some(6), "c6".into());
        push(DiffKind::Context, Some(7), Some(7), "c7".into());
        for n in 8..=10 {
            push(DiffKind::Del, Some(n), None, format!("ancien {n}"));
        }
        for n in 8..=12 {
            push(DiffKind::Add, None, Some(n), format!("nouveau {n}"));
        }
        push(DiffKind::Context, Some(11), Some(13), "c11".into());
        push(DiffKind::Context, Some(19), Some(21), "c19".into());
        for n in 20..=22 {
            push(DiffKind::Del, Some(n), None, format!("retrait {n}"));
        }
        push(DiffKind::Context, Some(23), Some(22), "c23".into());
        lines
    }

    // T048 : bornes inclusives sur un seul côté, sélection inversée normalisée, côté avant pour un
    // retrait, refus d'une sélection à cheval sur deux côtés ou sur un trou, avec les parties
    // proposées pour la scinder.
    #[test]
    fn plage_normalisee_sur_un_cote_et_refus_avec_scission() {
        use inser_agents::compose::notes::{NoteSide, NoteTarget, SelectionRefusal, plan, side_text};
        let lines = lines_with_gap();
        // Ajouts 8 à 12 : indices 5 à 9, dans les deux sens.
        let added = NoteTarget { side: NoteSide::After, first: 8, last: 12, rows: (5, 9) };
        assert_eq!(plan(&lines, 5, 9), Ok(added));
        assert_eq!(plan(&lines, 9, 5), Ok(added), "sélection inversée");
        assert_eq!(side_text(&lines, &added), "nouveau 8\nnouveau 9\nnouveau 10\nnouveau 11\nnouveau 12");
        // Retraits 20 à 22, choisis de 22 à 20, avec le contexte autour : côté avant, 19 à 23.
        assert_eq!(plan(&lines, 14, 12), Ok(NoteTarget { side: NoteSide::Before, first: 20, last: 22, rows: (12, 14) }));
        assert_eq!(plan(&lines, 15, 11), Ok(NoteTarget { side: NoteSide::Before, first: 19, last: 23, rows: (11, 15) }));
        // Une seule ligne, bornes incluses.
        assert_eq!(plan(&lines, 2, 2), Ok(NoteTarget { side: NoteSide::Before, first: 8, last: 8, rows: (2, 2) }));
        // Contexte seul : la version comparée (après).
        assert_eq!(plan(&lines, 0, 1), Ok(NoteTarget { side: NoteSide::After, first: 6, last: 7, rows: (0, 1) }));
        // Retraits et ajouts : deux côtés, scission proposée côté avant puis côté après.
        assert_eq!(
            plan(&lines, 1, 6),
            Err(SelectionRefusal::TwoSides {
                parts: vec![
                    NoteTarget { side: NoteSide::Before, first: 7, last: 10, rows: (1, 4) },
                    NoteTarget { side: NoteSide::After, first: 7, last: 9, rows: (1, 6) },
                ]
            })
        );
        // Contexte 11/13 puis 19/21 : un bloc omis entre les deux.
        let gap = plan(&lines, 10, 11);
        assert_eq!(
            gap,
            Err(SelectionRefusal::Gap {
                parts: vec![
                    NoteTarget { side: NoteSide::After, first: 13, last: 13, rows: (10, 10) },
                    NoteTarget { side: NoteSide::After, first: 21, last: 21, rows: (11, 11) },
                ]
            })
        );
        // Chaque partie proposée est elle-même une note valide.
        for part in gap.unwrap_err().parts() {
            assert_eq!(plan(&lines, part.rows.0, part.rows.1), Ok(*part));
        }
        assert_eq!(plan(&lines, 40, 41), Err(SelectionRefusal::NoLines));
        let mut bad = lines.clone();
        bad[5].b = Some(0);
        assert_eq!(plan(&bad, 5, 5), Err(SelectionRefusal::NoLines), "numéro invalide");
    }

    #[test]
    fn refus_de_selection_en_deux_langues() {
        use inser_agents::compose::notes::{SelectionRefusal, plan};
        use inser_core::i18n::with_language;
        let lines = lines_with_gap();
        let two = plan(&lines, 1, 6).unwrap_err();
        let gap = plan(&lines, 10, 11).unwrap_err();
        assert_eq!(two.message(), "This selection spans removed and added lines. Keep one side to add a note.");
        assert_eq!(gap.message(), "This selection includes lines hidden from the diff. Keep one part, or open the file to read the missing lines.");
        assert_eq!(SelectionRefusal::NoLines.message(), "No line of this diff can take a note here.");
        assert_eq!(two.parts()[0].label(), "lines 7–10 (before)");
        with_language(Language::French, || {
            assert_eq!(two.message(), "Cette sélection mêle des lignes retirées et ajoutées. Garde un seul côté pour ajouter une note.");
            assert_eq!(gap.message(), "Cette sélection contient des lignes absentes du diff. Garde une partie, ou ouvre le fichier pour lire les lignes manquantes.");
            assert_eq!(SelectionRefusal::NoLines.message(), "Aucune ligne de ce diff ne peut recevoir de note ici.");
            assert_eq!(two.parts()[1].label(), "lignes 7 à 9 (après)");
            assert_eq!(gap.parts()[0].label(), "ligne 13 (après)");
            assert_eq!(two.parts()[0].keep_label(), "Garder les lignes 7 à 10 (avant)");
            assert_eq!(gap.parts()[1].keep_label(), "Garder la ligne 21 (après)");
        });
    }

    #[test]
    fn insertion_du_bloc_une_seule_fois_sans_rogner_le_message() {
        use Comment::New;
        let f = file();
        let line = anchor(&f.lines[1]).unwrap();
        let mut draft = "À conserver  \n".to_string();
        assert!(!append(&mut draft, &f.path, line, New("  ")));
        assert!(append(&mut draft, &f.path, line, New("Vérifie 🙂\nprès du bord")));
        assert_eq!(draft, "À conserver  \n\nReview of src/écran.ts:13 (after)\nVérifie 🙂\nprès du bord");
        assert!(append(&mut draft, &f.path, line, New("Vérifie")));
        assert!(!append(&mut draft, &f.path, line, New("  Vérifie 🙂\nprès du bord ")));
        assert!(append(&mut draft, &f.path, Line { side: Side::Before, ..line }, New("Vérifie")));
    }

    #[test]
    fn changement_de_langue_sans_doublon_ni_traduction_du_brouillon() {
        use Comment::{New, Recovered};
        use inser_core::i18n::with_language;
        let f = file();
        let mut draft = String::new();
        let before = anchor(&f.lines[0]).unwrap();
        let after = anchor(&f.lines[1]).unwrap();
        let body = "Vérifie 🙂\nCheck the reference again.";
        assert!(append(&mut draft, &f.path, after, New(body)));
        with_language(Language::French, || {
            assert!(!append(&mut draft, &f.path, anchor(&f.lines[1]).unwrap(), New(body)));
            assert!(append(&mut draft, &f.path, before, New(body)));
            assert!(append(&mut draft, &f.path, after, Recovered(body)));
        });
        assert!(!append(&mut draft, &f.path, before, New(body)));
        assert!(!append(&mut draft, &f.path, after, Recovered(body)));
        assert_eq!(draft, format!(
            "Review of src/écran.ts:13 (after)\n{body}\n\nRevue de src/écran.ts:12 (avant)\n{body}\n\nRevue de src/écran.ts:13 (après)\nRéférence à revérifier.\n{body}"
        ));
    }

    #[gpui_kit::test]
    fn du_diff_au_brouillon_sans_envoi_ni_ecrasement(cx: &mut gpui_kit::TestAppContext) {
        let (window, lines, drafts, store) = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_local_store(cx, LocalStore::memory());
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                s.link = HarnessLink::Ready;
                let task = serde_json::from_value(serde_json::json!({
                    "taskId": "cible", "repo": "/r", "engine": "codex", "state": "running"
                })).unwrap();
                s.tasks.insert("cible".into(), task);
                let mut data: Changes = serde_json::from_value(serde_json::json!({
                    "state": "ready", "repo": "/r", "base": "origine"
                })).unwrap();
                data.files.push(file());
                s.changes.insert("cible".into(), ChangesSlot::Ready { data });
                s
            });
            AgentsStore::set_global(cx, store.clone());
            let drafts = DraftsStore::global(cx);
            drafts.update(cx, |d, cx| {
                d.load(cx);
                d.set_draft("voisine", Draft::text("autre volet"), cx);
            });
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(312.0), px(380.0)) })),
                ..Default::default()
            };
            let (window, lines) = gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| {
                    let mut lines = CodeLines::new(Vec::new(), "Diff", window, cx);
                    lines.set_diff("cible", Some(&file()), cx);
                    lines
                })
            }).unwrap();
            (window, lines, drafts, store)
        });
        let deleted = ("diff-comment", 0usize);
        let added = ("diff-comment", 1usize);
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find(deleted).label(), Some("Comment on line 12 (before) of src/écran.ts"));
            assert_eq!(w.find(added).label(), Some("Comment on line 13 (after) of src/écran.ts"));
            w.press("tab", cx);
            assert_eq!(w.find(deleted).focused(), Some(true));
            w.press("tab", cx);
            assert_eq!(w.find(added).focused(), Some(true));
            w.press("enter", cx);
            assert_eq!(w.find("diff-note-add").disabled(), Some(true));
            // Bornes de session inconnues : la remarque reste une ligne en texte, et le dit.
            w.render_frame(cx);
            assert_eq!(
                w.find("diff-note-text-only").label(),
                Some("The session’s base or point is unknown: this comment is added to the draft as text, without an anchor.")
            );
            assert!(w.try_find("diff-note-extend-up").is_none() && w.try_find("diff-note-private").is_none());
            w.input("Sans suite", cx);
            w.press("escape", cx);
            assert!(w.find_all("diff-note-add").is_empty());
            assert_eq!(drafts.read(cx).draft("cible"), Draft::default());
            assert!(ToastsStore::global(cx).read(cx).items().is_empty());
            w.click(deleted, cx);
            w.input("Garder ce cas ?", cx);
        }).unwrap();
        cx.run_until_parked();
        let attachment = DraftFile { name: "test.txt".into(), size: 2, content: "ok".into() };
        cx.update_window(window, |_, w, cx| {
            drafts.update(cx, |d, cx| {
                d.set_draft("cible", Draft { text: "Modifié entre-temps".into(), files: vec![attachment.clone()] }, cx);
            });
            let data = store.read(cx).changes["cible"].data().unwrap().clone();
            for (link, slot) in [
                (HarnessLink::Lost { reason: "interrompu".into(), attempts: None }, ChangesSlot::Ready { data: data.clone() }),
                (HarnessLink::Ready, ChangesSlot::Loading { data: Some(data.clone()) }),
                (HarnessLink::Ready, ChangesSlot::Error { error: "relecture impossible".into(), data: Some(data.clone()) }),
            ] {
                store.update(cx, |s, cx| {
                    s.link = link;
                    s.changes.insert("cible".into(), slot);
                    cx.notify();
                });
                w.render_frame(cx);
                assert_eq!(w.find("diff-note-add").disabled(), Some(true));
                w.press("enter", cx);
                assert_eq!(drafts.read(cx).draft("cible").text, "Modifié entre-temps");
                assert!(ToastsStore::global(cx).read(cx).items().is_empty());
            }
            store.update(cx, |s, cx| {
                s.changes.insert("cible".into(), ChangesSlot::Ready { data });
                cx.notify();
            });
            // Relecture du même fichier, la saisie demeure.
            lines.update(cx, |d, cx| d.set_diff("cible", Some(&file()), cx));
            w.render_frame(cx);
            let confirm = w.find("diff-note-add");
            assert_ne!(confirm.disabled(), Some(true));
            assert!(confirm.bounds().right() <= px(312.0) && confirm.bounds().bottom() <= px(380.0));
            w.click("diff-note-add", cx);
            assert!(w.find_all("diff-note-add").is_empty());
            let draft = drafts.read(cx).draft("cible");
            assert_eq!(draft.files, [attachment]);
            assert_eq!(draft.text, "Modifié entre-temps\n\nReview of src/écran.ts:12 (before)\nGarder ce cas ?");
            assert_eq!(drafts.read(cx).draft("voisine").text, "autre volet");
            assert!(store.read(cx).queues.is_empty() && store.read(cx).echoes.is_empty());
        }).unwrap();
        cx.run_until_parked();
        let draft = cx.update_window(window, |_, w, cx| {
            let draft = drafts.read(cx).draft("cible");
            let toasts = ToastsStore::global(cx);
            assert_eq!(toasts.read(cx).items().len(), 1);
            assert_eq!(toasts.read(cx).items()[0].text, "Comment added to your draft.");
            toasts.update(cx, |s, cx| s.clear(cx));
            w.click(deleted, cx);
            w.input("Garder ce cas ?", cx);
            w.press("enter", cx);
            draft
        }).unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            let toasts = ToastsStore::global(cx);
            w.render_frame(cx);
            assert!(w.try_find("diff-note-add").is_none());
            assert_eq!(drafts.read(cx).draft("cible"), draft);
            assert_eq!(toasts.read(cx).items().len(), 1);
            assert_eq!(toasts.read(cx).items()[0].text, "This comment is already in your draft.");
            toasts.update(cx, |s, cx| s.clear(cx));
            w.click(added, cx);
            w.input("Ce texte est périmé", cx);
            let mut changed = file();
            changed.lines[1].text = "version suivante".into();
            store.update(cx, |s, cx| {
                let mut data = s.changes["cible"].data().unwrap().clone();
                data.files = vec![changed.clone()];
                s.changes.insert("cible".into(), ChangesSlot::Ready { data });
                cx.notify();
            });
            // L'événement de relecture peut devancer le rendu du panneau.
            w.press("enter", cx);
            lines.update(cx, |d, cx| d.set_diff("cible", Some(&changed), cx));
            w.render_frame(cx);
            assert!(w.find_all("diff-note-add").is_empty());
            assert_eq!(drafts.read(cx).draft("cible"), draft);
        }).unwrap();
        cx.run_until_parked();
        cx.update(|cx| {
            let toasts = ToastsStore::global(cx);
            assert_eq!(toasts.read(cx).items().len(), 1);
            let warning = toasts.read(cx).items()[0].clone();
            assert_eq!(warning.clock, Clock::Sticky);
            assert_eq!(warning.tone, Tone::Warning);
            assert!(warning.text.contains("src/écran.ts:13 (after)"));
            assert_eq!(warning.action.as_ref().unwrap().label, "Add to draft");
            drafts.update(cx, |d, cx| {
                let mut draft = d.draft("cible");
                draft.text.push_str("\nAjout intermédiaire");
                d.set_draft("cible", draft, cx);
            });
            activate_toast(cx, warning.id);
            let recovered = drafts.read(cx).draft("cible");
            assert_eq!(recovered.files, draft.files);
            assert_eq!(recovered.text, format!("{}\nAjout intermédiaire\n\nReview of src/écran.ts:13 (after)\nCheck the reference again.\nCe texte est périmé", draft.text));
            assert_eq!(drafts.read(cx).draft("voisine").text, "autre volet");
            assert!(store.read(cx).queues.is_empty() && store.read(cx).echoes.is_empty());
            assert!(cx.read_from_clipboard().is_none());
            activate_toast(cx, warning.id);
            assert_eq!(drafts.read(cx).draft("cible"), recovered);
        });
    }

    /// `src/a.rs` : lignes 8 à 12 ajoutées. `src/b.rs` : lignes 20 à 22 retirées, puis un bloc omis
    /// avant la ligne 40 ajoutée.
    fn session_files() -> (FileChange, FileChange) {
        let line = |kind, a: Option<i64>, b: Option<i64>, text: String| DiffLine { kind, a, b, text };
        let mut a = vec![line(DiffKind::Context, Some(7), Some(7), "c7".into())];
        a.extend((1..=5).map(|k| line(DiffKind::Add, None, Some(7 + k), format!("ajout {k}"))));
        a.push(line(DiffKind::Context, Some(8), Some(13), "c8".into()));
        let mut b = vec![line(DiffKind::Context, Some(19), Some(19), "c19".into())];
        b.extend((1..=3).map(|k| line(DiffKind::Del, Some(19 + k), None, format!("retrait {k}"))));
        b.push(line(DiffKind::Context, Some(23), Some(20), "c23".into()));
        b.push(line(DiffKind::Add, None, Some(40), "loin".into()));
        (
            FileChange { path: "src/a.rs".into(), status: FileStatus::M, add: 5, del: 0, binary: false, lines: a },
            FileChange { path: "src/b.rs".into(), status: FileStatus::M, add: 1, del: 3, binary: false, lines: b },
        )
    }

    // T051, AC-10.1 et AC-10.2 dans la vraie vue : la sélection inversée 12 → 8 d'un fichier, puis
    // 22 → 20 étendue au clavier dans l'autre, deviennent deux notes séparées du brouillon, avec
    // leur côté ; une plage à cheval sur un trou ou sur deux côtés est refusée avec ses parties
    // (FR/EN) sans toucher la première note ; le texte du brouillon, l'autre fil et la file restent
    // intacts : rien n'est envoyé ni publié.
    #[gpui_kit::test]
    fn selection_de_deux_fichiers_en_notes_ancrees_et_refus_avec_scission(cx: &mut gpui_kit::TestAppContext) {
        use inser_agents::compose::excerpts::Piece;
        use inser_core::i18n::with_language;
        let (file_a, file_b) = session_files();
        let (window, lines, drafts, store) = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_local_store(cx, LocalStore::memory());
            let (a, b) = (file_a.clone(), file_b.clone());
            let store = cx.new(move |_| {
                let mut s = AgentsStore::empty();
                s.link = HarnessLink::Ready;
                let task = serde_json::from_value(serde_json::json!({"taskId": "cible", "repo": "/r", "engine": "codex", "state": "running"})).unwrap();
                s.tasks.insert("cible".into(), task);
                let mut data: Changes = serde_json::from_value(serde_json::json!({
                    "state": "ready", "repo": "/r",
                    "base": "0000000aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "checkpoint": "1111111bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
                })).unwrap();
                data.files = vec![a, b];
                s.changes.insert("cible".into(), ChangesSlot::Ready { data });
                s
            });
            AgentsStore::set_global(cx, store.clone());
            let drafts = DraftsStore::global(cx);
            drafts.update(cx, |d, cx| {
                d.load(cx);
                d.set_draft("cible", Draft::text("À garder"), cx);
                d.set_draft("voisine", Draft::text("autre volet"), cx);
            });
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(640.0), px(480.0)) })),
                ..Default::default()
            };
            let a = file_a.clone();
            let (window, lines) = gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| {
                    let mut lines = CodeLines::new(Vec::new(), "Diff", window, cx);
                    lines.set_diff("cible", Some(&a), cx);
                    lines
                })
            }).unwrap();
            (window, lines, drafts, store)
        });
        let notes = |cx: &mut gpui_kit::TestAppContext| -> Vec<String> {
            drafts.read_with(cx, |d, _| d.excerpt_set("cible").map(|s| s.notes().map(|n| format!("{} {} {}", n.path, n.range_label(), n.comment)).collect()).unwrap_or_default())
        };
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            // De 12 à 8 : la sélection inversée couvre les lignes ajoutées.
            lines.update(cx, |l, cx| l.select_rows(5, 1, cx));
            w.render_frame(cx);
            assert_eq!(w.find(("diff-comment", 3usize)).label(), Some("Comment on the selected lines of src/a.rs"));
            assert_eq!(w.find(("diff-comment", 6usize)).label(), Some("Comment on line 13 (after) of src/a.rs"));
            with_language(Language::French, || {
                w.render_frame(cx);
                assert_eq!(w.find(("diff-comment", 3usize)).label(), Some("Commenter les lignes sélectionnées de src/a.rs"));
            });
            w.render_frame(cx);
            w.click(("diff-comment", 3usize), cx);
            w.render_frame(cx);
            assert_eq!(w.find("diff-note").label(), Some("Comment on lines 8–12 (after) of src/a.rs"));
            assert_eq!(
                w.find("diff-note-private").label(),
                Some("Added to this session’s draft as a separate note. Sent only to the agent, never published on GitHub.")
            );
            w.input("Nommer mieux", cx);
            w.render_frame(cx);
            w.click("diff-note-add", cx);
            assert!(w.try_find("diff-note-add").is_none());
        }).unwrap();
        cx.run_until_parked();
        assert_eq!(notes(cx), ["src/a.rs lines 8–12 (after) Nommer mieux"]);
        cx.update(|cx| ToastsStore::global(cx).update(cx, |s, cx| s.clear(cx)));
        let b = file_b.clone();
        cx.update_window(window, |_, w, cx| {
            lines.update(cx, |l, cx| l.set_diff("cible", Some(&b), cx));
            w.render_frame(cx);
            // Contexte 20 puis ligne 40 : un bloc omis entre les deux.
            w.click(("diff-comment", 4usize), cx);
            w.render_frame(cx);
            assert_eq!(w.find("diff-note").label(), Some("Comment on line 20 (after) of src/b.rs"));
            w.input("Trou", cx);
            w.render_frame(cx);
            w.click("diff-note-extend-down", cx);
            w.render_frame(cx);
            assert_eq!(
                w.find("diff-note-refusal").label(),
                Some("This selection includes lines hidden from the diff. Keep one part, or open the file to read the missing lines.")
            );
            assert_eq!(w.find(("diff-note-part", 0usize)).label(), Some("Keep line 20 (after)"));
            assert_eq!(w.find(("diff-note-part", 1usize)).label(), Some("Keep line 40 (after)"));
            assert_eq!(w.find("diff-note-add").disabled(), Some(true));
            assert_eq!(w.find("diff-note-extend-down").disabled(), Some(true), "dernière ligne du diff");
            with_language(Language::French, || {
                w.render_frame(cx);
                assert_eq!(
                    w.find("diff-note-refusal").label(),
                    Some("Cette sélection contient des lignes absentes du diff. Garde une partie, ou ouvre le fichier pour lire les lignes manquantes.")
                );
                assert_eq!(w.find(("diff-note-part", 0usize)).label(), Some("Garder la ligne 20 (après)"));
                assert_eq!(w.find("diff-note-extend-up").label(), Some("Ajouter la ligne au-dessus"));
                assert_eq!(w.find("diff-note-extend-down").label(), Some("Ajouter la ligne en dessous"));
                assert_eq!(
                    w.find("diff-note-private").label(),
                    Some("Ajoutée au brouillon de la session comme note séparée. Envoyée seulement à l’agent, jamais publiée sur GitHub.")
                );
            });
            w.render_frame(cx);
            // Scinder : garder la ligne 20, la note redevient possible.
            w.click(("diff-note-part", 0usize), cx);
            w.render_frame(cx);
            assert!(w.try_find("diff-note-refusal").is_none());
            assert_eq!(w.find("diff-note").label(), Some("Comment on line 20 (after) of src/b.rs"));
            assert_ne!(w.find("diff-note-add").disabled(), Some(true));
            with_language(Language::French, || {
                w.render_frame(cx);
                assert_eq!(w.find("diff-note").label(), Some("Commentaire, ligne 20 (après), src/b.rs"));
            });
            w.render_frame(cx);
            // Abandon : la saisie se ferme, rien n'est ajouté.
            w.click("diff-note-cancel", cx);
            w.render_frame(cx);
            assert!(w.try_find("diff-note-add").is_none());
            // Retrait 22 puis contexte et ajout : deux côtés.
            w.click(("diff-comment", 3usize), cx);
            w.render_frame(cx);
            assert_eq!(w.find("diff-note").label(), Some("Comment on line 22 (before) of src/b.rs"));
            w.click("diff-note-extend-down", cx);
            w.click("diff-note-extend-down", cx);
            w.render_frame(cx);
            assert_eq!(
                w.find("diff-note-refusal").label(),
                Some("This selection spans removed and added lines. Keep one side to add a note.")
            );
            assert_eq!(w.find(("diff-note-part", 0usize)).label(), Some("Keep lines 22–23 (before)"));
            with_language(Language::French, || {
                w.render_frame(cx);
                assert_eq!(
                    w.find("diff-note-refusal").label(),
                    Some("Cette sélection mêle des lignes retirées et ajoutées. Garde un seul côté pour ajouter une note.")
                );
                assert_eq!(w.find(("diff-note-part", 0usize)).label(), Some("Garder les lignes 22 à 23 (avant)"));
            });
            w.render_frame(cx);
            w.click("diff-note-cancel", cx);
            w.render_frame(cx);
        }).unwrap();
        assert_eq!(notes(cx), ["src/a.rs lines 8–12 (after) Nommer mieux"], "la première note reste intacte");
        cx.update_window(window, |_, w, cx| {
            // 22 étendue au clavier jusqu'à 20 : côté avant.
            w.click(("diff-comment", 3usize), cx);
            w.render_frame(cx);
            w.input("Pourquoi retirer ?", cx);
            w.render_frame(cx);
            w.click("diff-note-extend-up", cx);
            w.click("diff-note-extend-up", cx);
            w.render_frame(cx);
            assert_eq!(w.find("diff-note").label(), Some("Comment on lines 20–22 (before) of src/b.rs"));
            // Au clavier : depuis « Ajouter la ligne au-dessus », Tab atteint l'ajout, Entrée l'active.
            assert_eq!(w.find("diff-note-extend-up").focused(), Some(true));
            let mut tabs = 0;
            while w.find("diff-note-add").focused() != Some(true) && tabs < 12 {
                w.press("tab", cx);
                tabs += 1;
            }
            assert_eq!(w.find("diff-note-add").focused(), Some(true), "atteint en {tabs} tabulations");
            w.press("enter", cx);
        }).unwrap();
        cx.run_until_parked();
        assert_eq!(notes(cx), ["src/a.rs lines 8–12 (after) Nommer mieux", "src/b.rs lines 20–22 (before) Pourquoi retirer ?"]);
        cx.update(|cx| {
            let d = drafts.read(cx);
            let set = d.excerpt_set("cible").unwrap();
            assert!(set.pieces.iter().all(|p| matches!(p, Piece::Note(_))));
            let sides: Vec<_> = set.notes().map(|n| (n.side, n.excerpt.clone())).collect();
            assert_eq!(sides[1], (inser_agents::compose::notes::NoteSide::Before, "retrait 1\nretrait 2\nretrait 3".to_string()));
            assert_eq!(d.draft("cible").text, "À garder", "le texte du brouillon n'est pas touché");
            assert_eq!(d.draft("voisine").text, "autre volet");
            assert!(d.excerpt_set("voisine").is_none());
            let s = store.read(cx);
            assert!(s.queues.is_empty() && s.echoes.is_empty(), "rien n'est envoyé");
        });
    }

    /// `git` pour préparer la recette, identité fixée, dans un répertoire temporaire neuf.
    fn git(repo: &std::path::Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .args(["-c", "commit.gpgsign=false", "-c", "user.name=Test", "-c", "user.email=test@example.com", "-c", "init.defaultBranch=main"])
            .args(args)
            .current_dir(repo)
            .env("GIT_TERMINAL_PROMPT", "0")
            .output()
            .expect("git doit être installé pour ce test");
        assert!(out.status.success(), "git {args:?} : {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// Dépôt synthétique : `src/b.rs`, 30 lignes, dont 5 et 25 récrites au dernier point, puis une
    /// modification locale. Rend (dossier, racine, base, dernier point).
    fn gap_repo() -> (tempfile::TempDir, std::path::PathBuf, String, String) {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("dépôt");
        std::fs::create_dir_all(repo.join("src")).unwrap();
        let text = |upper: &[u32]| -> String {
            (1..=30u32).map(|n| if upper.contains(&n) { format!("LIGNE {n}\n") } else { format!("ligne {n}\n") }).collect()
        };
        git(&repo, &["init", "-q"]);
        std::fs::write(repo.join("src/b.rs"), text(&[])).unwrap();
        git(&repo, &["add", "-A"]);
        git(&repo, &["commit", "-qm", "base"]);
        let base = git(&repo, &["rev-parse", "HEAD"]);
        std::fs::write(repo.join("src/b.rs"), text(&[5, 25])).unwrap();
        git(&repo, &["commit", "-qam", "tour"]);
        let head = git(&repo, &["rev-parse", "HEAD"]);
        std::fs::write(repo.join("src/b.rs"), "modification locale\n").unwrap();
        (dir, repo, base, head)
    }

    /// Le diff de session de `src/b.rs` : lignes 7 à 23 omises entre les deux blocs.
    fn gap_file() -> FileChange {
        let line = |kind, a: Option<i64>, b: Option<i64>, text: &str| DiffLine { kind, a, b, text: text.into() };
        let lines = vec![
            line(DiffKind::Context, Some(4), Some(4), "ligne 4"),
            line(DiffKind::Del, Some(5), None, "ligne 5"),
            line(DiffKind::Add, None, Some(5), "LIGNE 5"),
            line(DiffKind::Context, Some(6), Some(6), "ligne 6"),
            line(DiffKind::Context, Some(24), Some(24), "ligne 24"),
            line(DiffKind::Del, Some(25), None, "ligne 25"),
            line(DiffKind::Add, None, Some(25), "LIGNE 25"),
            line(DiffKind::Context, Some(26), Some(26), "ligne 26"),
        ];
        FileChange { path: "src/b.rs".into(), status: FileStatus::M, add: 2, del: 2, binary: false, lines }
    }

    /// La vraie source locale (`CoreBlockSource::on_core`, runtime et backend de `Core`), attendue sur
    /// place : le planificateur de test refuse un réveil venu d'un fil tokio.
    struct BlockingCore(std::sync::Arc<inser_core::Core>);

    impl inser_agents::compose::notes::hidden::BlockSource for BlockingCore {
        fn read(&self, request: inser_agents::compose::notes::hidden::BlockRequest, _: &App)
            -> futures::future::LocalBoxFuture<'static, Result<inser_core::git::read_lines::LineBlock, String>> {
            use futures::FutureExt as _;
            let read = inser_agents::compose::notes::hidden::CoreBlockSource::on_core(self.0.clone(), request);
            futures::future::ready(self.0.runtime().block_on(read)).boxed_local()
        }
    }

    type Setup = (gpui_kit::AnyWindowHandle, Entity<CodeLines>, Entity<DraftsStore>, Entity<AgentsStore>, Changes);

    fn gap_setup(cx: &mut gpui_kit::TestAppContext, repo: &std::path::Path, base: &str, head: &str) -> Setup {
        let mut data: Changes = serde_json::from_value(serde_json::json!({
            "state": "ready", "repo": repo.to_string_lossy(), "base": base, "checkpoint": head
        })).unwrap();
        data.files = vec![gap_file()];
        let changes = data.clone();
        let repo = repo.to_string_lossy().to_string();
        let (window, lines, drafts, store) = cx.update(move |cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_local_store(cx, LocalStore::memory());
            let store = cx.new(move |_| {
                let mut s = AgentsStore::empty();
                s.link = HarnessLink::Ready;
                let task = serde_json::from_value(serde_json::json!({"taskId": "cible", "repo": repo, "engine": "codex", "state": "running"})).unwrap();
                s.tasks.insert("cible".into(), task);
                s.changes.insert("cible".into(), ChangesSlot::Ready { data });
                s
            });
            AgentsStore::set_global(cx, store.clone());
            let drafts = DraftsStore::global(cx);
            drafts.update(cx, |d, cx| {
                d.load(cx);
                d.set_draft("cible", Draft::text("À garder"), cx);
            });
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(640.0), px(560.0)) })),
                ..Default::default()
            };
            let (window, lines) = gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| {
                    let mut lines = CodeLines::new(Vec::new(), "Diff", window, cx);
                    lines.set_diff("cible", Some(&gap_file()), cx);
                    lines
                })
            }).unwrap();
            (window, lines, drafts, store)
        });
        (window, lines, drafts, store, changes)
    }

    fn untouched(repo: &std::path::Path, head: &str) {
        assert_eq!(git(repo, &["rev-parse", "HEAD"]), head, "HEAD inchangé");
        assert_eq!(git(repo, &["status", "--porcelain"]), "M src/b.rs", "seule la modification locale de la recette");
        assert_eq!(std::fs::read_to_string(repo.join("src/b.rs")).unwrap(), "modification locale\n");
    }

    // AC-10.2 « charger le bloc omis » dans la vraie vue : la sélection 6 → 24 traverse un bloc omis ;
    // elle est refusée avec ses parties et « Charger les lignes masquées » (FR/EN). Les lignes sont
    // lues dans le dépôt local synthétique au dernier point de la session, `plan` est rappelé, et la
    // note 6 à 24 (après) devient une pièce séparée, vérifiée contre le diff de session. La note déjà
    // présente, le texte du brouillon, la file et le dépôt restent intacts.
    #[gpui_kit::test]
    fn bloc_omis_charge_a_la_revision_de_session_puis_note_separee(cx: &mut gpui_kit::TestAppContext) {
        use inser_agents::compose::notes::hidden::set_block_source;
        use inser_core::i18n::with_language;
        let (dir, repo, base, head) = gap_repo();
        let core = std::sync::Arc::new(inser_core::Core::new(inser_core::Paths {
            data_dir: Some(dir.path().join("roaming")), local_data_dir: Some(dir.path().join("local")),
        }).unwrap());
        let (window, lines, drafts, store, changes) = gap_setup(cx, &repo, &base, &head);
        cx.update(|cx| set_block_source(cx, Some(Rc::new(BlockingCore(core.clone())))));
        // Une note déjà présente sur la ligne 4 : elle ne doit pas bouger.
        let scope = cx.update(|cx| DraftScope { profile: crate::thread::excerpt_inbox::current_profile(cx), task: "cible".into() });
        let first = cx.update(|cx| drafts.update(cx, |d, cx| {
            let seen = d.excerpts_version("cible");
            d.add_note(&scope, seen, &changes, "src/b.rs", (0, 0), "Garder", cx).unwrap();
            d.excerpt_set("cible").unwrap().notes().next().unwrap().clone()
        }));
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            lines.update(cx, |l, cx| l.select_rows(4, 3, cx));
            w.render_frame(cx);
            w.click(("diff-comment", 3usize), cx);
            w.render_frame(cx);
            assert_eq!(
                w.find("diff-note-refusal").label(),
                Some("This selection includes lines hidden from the diff. Keep one part, or open the file to read the missing lines.")
            );
            assert_eq!(w.find(("diff-note-part", 0usize)).label(), Some("Keep line 6 (after)"));
            assert_eq!(w.find(("diff-note-part", 1usize)).label(), Some("Keep line 24 (after)"));
            assert_eq!(w.find("diff-note-load").label(), Some("Load the hidden lines"));
            assert_eq!(w.find("diff-note-add").disabled(), Some(true));
            with_language(Language::French, || {
                w.render_frame(cx);
                assert_eq!(w.find("diff-note-load").label(), Some("Charger les lignes masquées"));
            });
            w.render_frame(cx);
            w.input("Pourquoi ce bloc ?", cx);
            w.render_frame(cx);
            w.click("diff-note-load", cx);
        }).unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("diff-note-refusal").is_none());
            assert!(w.try_find("diff-note-load").is_none());
            assert_eq!(w.find("diff-note").label(), Some("Comment on lines 6–24 (after) of src/b.rs"));
            let short = &head[..10];
            assert_eq!(w.find("diff-note-loaded").label().map(str::to_string), Some(format!("17 hidden lines loaded at revision {short} (after).")));
            with_language(Language::French, || {
                w.render_frame(cx);
                assert_eq!(w.find("diff-note-loaded").label().map(str::to_string), Some(format!("17 lignes masquées chargées à la révision {short} (après).")));
                assert_eq!(w.find("diff-note").label(), Some("Commentaire, lignes 6 à 24 (après), src/b.rs"));
            });
            w.render_frame(cx);
            assert_ne!(w.find("diff-note-add").disabled(), Some(true));
            w.click("diff-note-add", cx);
            assert!(w.try_find("diff-note-add").is_none());
        }).unwrap();
        cx.run_until_parked();
        cx.update(|cx| {
            let d = drafts.read(cx);
            let set = d.excerpt_set("cible").unwrap();
            let all: Vec<_> = set.notes().cloned().collect();
            assert_eq!(all.len(), 2);
            assert_eq!(all[0], first, "l'autre note est intacte");
            let note = &all[1];
            assert_eq!((note.path.as_str(), note.range_label(), note.comment.as_str()), ("src/b.rs", "lines 6–24 (after)".to_string(), "Pourquoi ce bloc ?"));
            assert_eq!((note.base.as_str(), note.head.as_str()), (base.as_str(), head.as_str()));
            assert_eq!(note.excerpt, (6..=24).map(|n| format!("ligne {n}")).collect::<Vec<_>>().join("\n"));
            assert_eq!(inser_agents::compose::notes::check(note, &changes), Ok(()), "vérifiée contre le diff de session réel");
            assert_eq!(d.draft("cible").text, "À garder");
            let s = store.read(cx);
            assert!(s.queues.is_empty() && s.echoes.is_empty(), "rien n'est envoyé");
        });
        // Avant l'envoi, le contrôle des notes accepte la note sur le bloc chargé.
        let profile = scope.profile.clone();
        cx.update(|cx| drafts.update(cx, |d, cx| assert_eq!(d.check_notes("cible", &profile, Some(&changes), cx), Ok(()))));
        untouched(&repo, &head);
    }

    type Answer = futures::channel::oneshot::Sender<Result<inser_core::git::read_lines::LineBlock, String>>;
    type HeldCall = (inser_agents::compose::notes::hidden::BlockRequest, Option<Answer>);

    /// Une source dont la réponse est donnée par le test.
    #[derive(Clone, Default)]
    struct Held(Rc<std::cell::RefCell<Vec<HeldCall>>>);

    impl inser_agents::compose::notes::hidden::BlockSource for Held {
        fn read(&self, request: inser_agents::compose::notes::hidden::BlockRequest, _: &App)
            -> futures::future::LocalBoxFuture<'static, Result<inser_core::git::read_lines::LineBlock, String>> {
            use futures::FutureExt as _;
            let (tx, rx) = futures::channel::oneshot::channel();
            self.0.borrow_mut().push((request, Some(tx)));
            rx.map(|r| r.unwrap_or_else(|_| Err("annulé".into()))).boxed_local()
        }
    }

    // AC-10.2, refus : sans dépôt local, bornes changées pendant la lecture, révision absente du
    // dépôt. Chaque fois, le motif est dit (FR/EN), la scission reste proposée, rien n'est ajouté.
    #[gpui_kit::test]
    fn bloc_omis_refuse_sans_depot_local_ou_si_la_revision_change(cx: &mut gpui_kit::TestAppContext) {
        use inser_agents::compose::notes::hidden::set_block_source;
        use inser_core::git::read_lines::LineBlock;
        use inser_core::i18n::with_language;
        let (dir, repo, base, head) = gap_repo();
        let (window, lines, drafts, store, _) = gap_setup(cx, &repo, &base, &head);
        let no_notes = |cx: &mut gpui_kit::TestAppContext| drafts.read_with(cx, |d, _| d.excerpt_set("cible").is_none_or(|s| s.notes().next().is_none()));
        // 1. Aucun dépôt local déclaré.
        cx.update(|cx| set_block_source(cx, None));
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            lines.update(cx, |l, cx| l.select_rows(3, 4, cx));
            w.render_frame(cx);
            w.click(("diff-comment", 3usize), cx);
            w.input("Bloc", cx);
            w.render_frame(cx);
            w.click("diff-note-load", cx);
        }).unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(
                w.find("diff-note-load-refusal").label(),
                Some("Hidden lines can only be loaded from a local Git repository. Keep one part instead.")
            );
            with_language(Language::French, || {
                w.render_frame(cx);
                assert_eq!(
                    w.find("diff-note-load-refusal").label(),
                    Some("Les lignes masquées ne se chargent que depuis un dépôt Git local. Garde plutôt une partie.")
                );
            });
            w.render_frame(cx);
            assert_eq!(w.find(("diff-note-part", 0usize)).label(), Some("Keep line 6 (after)"), "la scission reste proposée");
            assert_eq!(w.find("diff-note-add").disabled(), Some(true));
        }).unwrap();
        assert!(no_notes(cx));

        // 2. Le dernier point change pendant la lecture : la réponse est écartée.
        let held = Held::default();
        cx.update(|cx| set_block_source(cx, Some(Rc::new(held.clone()))));
        cx.update_window(window, |_, w, cx| {
            w.click("diff-note-load", cx);
            w.render_frame(cx);
            assert_eq!(w.find("diff-note-loading").label(), Some("Loading the hidden lines…"));
            assert_eq!(w.find("diff-note-load").disabled(), Some(true));
            assert!(w.try_find("diff-note-load-refusal").is_none());
        }).unwrap();
        cx.run_until_parked();
        let request = held.0.borrow()[0].0.clone();
        assert_eq!((request.rev.as_str(), request.path.as_str(), request.first, request.last), (head.as_str(), "src/b.rs", 6, 24));
        let moved = "2222222ccccccccccccccccccccccccccccccccc";
        store.update(cx, |s, cx| {
            let mut data = s.changes["cible"].data().unwrap().clone();
            data.checkpoint = Some(moved.into());
            s.changes.insert("cible".into(), ChangesSlot::Ready { data });
            cx.notify();
        });
        let tx = held.0.borrow_mut()[0].1.take().unwrap();
        let _ = tx.send(Ok(LineBlock {
            commit: head.clone(), path: "src/b.rs".into(), first: 6, lines: (6..=24).map(|n| format!("ligne {n}")).collect(), total: 30,
        }));
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(
                w.find("diff-note-load-refusal").label(),
                Some("The session diff changed while loading the hidden lines. Nothing was added; select the lines again.")
            );
            assert!(w.try_find("diff-note-loaded").is_none());
            assert!(w.try_find("diff-note-refusal").is_some(), "la sélection reste refusée");
            assert_eq!(w.find("diff-note-add").disabled(), Some(true));
        }).unwrap();
        assert!(no_notes(cx));

        // 3. Révision absente du dépôt synthétique : refus de Git, dit tel quel.
        let core = std::sync::Arc::new(inser_core::Core::new(inser_core::Paths {
            data_dir: Some(dir.path().join("roaming")), local_data_dir: Some(dir.path().join("local")),
        }).unwrap());
        cx.update(|cx| set_block_source(cx, Some(Rc::new(BlockingCore(core)))));
        let unknown = "0123456789abcdef0123456789abcdef01234567";
        store.update(cx, |s, cx| {
            let mut data = s.changes["cible"].data().unwrap().clone();
            data.checkpoint = Some(unknown.into());
            s.changes.insert("cible".into(), ChangesSlot::Ready { data });
            cx.notify();
        });
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            w.click("diff-note-load", cx);
        }).unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find("diff-note-load-refusal").label(), Some("Hidden lines not loaded: This revision is not in the repository."));
            // Scinder reste possible : garder la ligne 24.
            w.click(("diff-note-part", 1usize), cx);
            w.render_frame(cx);
            assert!(w.try_find("diff-note-refusal").is_none() && w.try_find("diff-note-load-refusal").is_none());
            assert_eq!(w.find("diff-note").label(), Some("Comment on line 24 (after) of src/b.rs"));
        }).unwrap();
        assert!(no_notes(cx));
        cx.update(|cx| assert_eq!(drafts.read(cx).draft("cible").text, "À garder"));
        untouched(&repo, &head);
    }

    // AC-10.2, interruption et reprise : une saisie annulée pendant la lecture écarte la réponse sans
    // rien dire ; un diff relu autrement pendant la lecture ferme la saisie et le dit ; une nouvelle
    // demande sur le diff revenu aboutit, une seule note est ajoutée.
    #[gpui_kit::test]
    fn bloc_omis_interrompu_puis_repris(cx: &mut gpui_kit::TestAppContext) {
        use inser_agents::compose::notes::hidden::set_block_source;
        use inser_agents::toasts::ToastsStore;
        use inser_core::git::read_lines::LineBlock;
        let (dir, repo, base, head) = gap_repo();
        let (window, lines, drafts, store, changes) = gap_setup(cx, &repo, &base, &head);
        let held = Held::default();
        cx.update(|cx| set_block_source(cx, Some(Rc::new(held.clone()))));
        let block = || LineBlock { commit: head.clone(), path: "src/b.rs".into(), first: 6, lines: (6..=24).map(|n| format!("ligne {n}")).collect(), total: 30 };
        let open_and_load = |cx: &mut gpui_kit::TestAppContext| {
            cx.update_window(window, |_, w, cx| {
                w.render_frame(cx);
                lines.update(cx, |l, cx| l.select_rows(3, 4, cx));
                w.render_frame(cx);
                w.click(("diff-comment", 3usize), cx);
                w.input("Bloc", cx);
                w.render_frame(cx);
                w.click("diff-note-load", cx);
            }).unwrap();
            cx.run_until_parked();
        };
        // 1. Annulée pendant la lecture.
        open_and_load(cx);
        cx.update_window(window, |_, w, cx| {
            w.press("escape", cx);
            w.render_frame(cx);
            assert!(w.try_find("diff-note").is_none());
        }).unwrap();
        let _ = held.0.borrow_mut()[0].1.take().unwrap().send(Ok(block()));
        cx.run_until_parked();
        cx.update(|cx| assert!(ToastsStore::global(cx).read(cx).items().is_empty(), "annulation : rien à dire"));
        // 2. Le fichier change pendant la lecture : la saisie se ferme, le refus est dit.
        open_and_load(cx);
        let mut changed = gap_file();
        changed.lines[3].text = "ligne six".into();
        store.update(cx, |s, cx| {
            let mut data = s.changes["cible"].data().unwrap().clone();
            data.files = vec![changed.clone()];
            s.changes.insert("cible".into(), ChangesSlot::Ready { data });
            cx.notify();
        });
        cx.run_until_parked();
        let _ = held.0.borrow_mut()[1].1.take().unwrap().send(Ok(block()));
        cx.run_until_parked();
        cx.update(|cx| {
            let texts: Vec<String> = ToastsStore::global(cx).read(cx).items().iter().map(|t| t.text.to_string()).collect();
            assert!(
                texts.iter().any(|t| t == "The session diff changed while loading the hidden lines. Nothing was added; select the lines again."),
                "{texts:?}"
            );
            ToastsStore::global(cx).update(cx, |s, cx| s.clear(cx));
        });
        assert!(drafts.read_with(cx, |d, _| d.excerpt_set("cible").is_none_or(|s| s.notes().next().is_none())));
        // 3. Reprise sur le diff revenu : la vraie source locale lit le bloc, une seule note.
        let core = std::sync::Arc::new(inser_core::Core::new(inser_core::Paths {
            data_dir: Some(dir.path().join("roaming")), local_data_dir: Some(dir.path().join("local")),
        }).unwrap());
        cx.update(|cx| set_block_source(cx, Some(Rc::new(BlockingCore(core)))));
        store.update(cx, |s, cx| {
            s.changes.insert("cible".into(), ChangesSlot::Ready { data: changes.clone() });
            cx.notify();
        });
        cx.update_window(window, |_, _, cx| lines.update(cx, |l, cx| l.set_diff("cible", Some(&gap_file()), cx))).unwrap();
        open_and_load(cx);
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find("diff-note").label(), Some("Comment on lines 6–24 (after) of src/b.rs"));
            w.click("diff-note-add", cx);
        }).unwrap();
        cx.run_until_parked();
        let ranges: Vec<String> = drafts.read_with(cx, |d, _| d.excerpt_set("cible").map(|s| s.notes().map(|n| n.range_label()).collect()).unwrap_or_default());
        assert_eq!(ranges, ["lines 6–24 (after)"]);
        untouched(&repo, &head);
    }

    #[gpui_kit::test]
    fn reconnexion_et_recuperation_seulement_dans_la_session_d_origine(cx: &mut gpui_kit::TestAppContext) {
        let storage = LocalStore::memory();
        let (store, note) = cx.update(|cx| {
            set_local_store(cx, storage.clone());
            let store = cx.new(|_| AgentsStore::empty());
            AgentsStore::set_global(cx, store.clone());
            let note = Rc::new(SavedNote {
                store: store.downgrade(), task: "cible".into(), repo: "/r".into(), path: "f.rs".into(),
                line: Line { number: 2, last: 2, side: Side::Before }, text: "Ma remarque".into(),
            });
            note.clone().offer(cx);
            (store, note)
        });
        cx.run_until_parked();
        let toasts = cx.update(ToastsStore::global);
        let drafts = cx.update(DraftsStore::global);
        cx.update(|cx| assert_eq!(toasts.read(cx).items()[0].action.as_ref().unwrap().label, "Copy"));
        store.update(cx, |s, cx| {
            s.tasks.insert("cible".into(), serde_json::from_value(serde_json::json!({
                "taskId": "cible", "repo": "/r", "engine": "codex", "state": "idle"
            })).unwrap());
            s.link = HarnessLink::Ready;
            cx.notify();
        });
        cx.run_until_parked();
        cx.update(|cx| {
            assert_eq!(toasts.read(cx).items().len(), 1);
            let warning = toasts.read(cx).items()[0].clone();
            assert_eq!(warning.action.as_ref().unwrap().label, "Add to draft");
            assert!(!warning.text.contains("Diff modifié"));
            // L'identifiant seul ne suffit pas si le projet change avant le clic.
            store.update(cx, |s, _| s.tasks.get_mut("cible").unwrap().repo = "/autre".into());
            activate_toast(cx, warning.id);
            assert_eq!(drafts.read(cx).draft("cible"), Draft::default());
            let fallback = toasts.read(cx).items()[0].clone();
            assert_eq!(fallback.action.as_ref().unwrap().label, "Copy");
            assert_eq!(fallback.clock, Clock::Sticky);
            assert!(cx.read_from_clipboard().is_none());
            // Le presse-papiers de TestPlatform est propre à ce test, en mémoire.
            activate_toast(cx, fallback.id);
            assert_eq!(cx.read_from_clipboard().and_then(|item| item.text()).as_deref(), Some("Ma remarque"));
            assert!(toasts.read(cx).items().is_empty());

            store.update(cx, |s, _| s.tasks.get_mut("cible").unwrap().repo = "/r".into());
            storage.set_failing(Some("échec simulé"));
            note.offer(cx);
            let id = toasts.read(cx).items()[0].id;
            activate_toast(cx, id);
            assert!(drafts.read(cx).draft("cible").text.ends_with("Ma remarque"));
            let fallback = &toasts.read(cx).items()[0];
            assert_eq!(fallback.clock, Clock::Sticky);
            assert_eq!(fallback.action.as_ref().unwrap().label, "Copy");
            assert!(fallback.text.contains("not saved"));
        });
    }
}
