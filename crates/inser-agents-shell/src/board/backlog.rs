//! US35 · Le backlog du Board (T180) : tâches locales, issues GitHub et tickets Linear qui
//! attendent avant toute session. Créer, importer en lecture seule, dater, rattacher un fil
//! existant, prévisualiser puis confirmer une délégation. La consigne externe (texte du
//! ticket) reste présentée à part du texte modifiable ; rien ne part sans confirmation.
//!
//! Lectures : `gh api --method GET` et Linear par requêtes constantes (`inser_core::backend::
//! tickets`). Sous harness simulé, seuls les doubles de recette sont lus, et seulement avec
//! `--features automation` et `INSER_MOCK_TICKETS=us35` ; sinon la source est indisponible.

use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::input::{InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Task, Window, div, px,
};
use inser_agents::backlog::{
    AddOutcome, BacklogState, BacklogStore, BacklogTask, DelegateOutcome, DelegationChoice, DelegationPreview, TicketFailure,
    TicketProvider, TicketSnapshot, VersionChoice, due_presets, has_ticket_reader, parse_github_repo, parse_linear_team,
    set_ticket_reader,
};
use inser_agents::catalog::folder_key;
use inser_agents::derive::{repo_name, shown_project, shown_title};
use inser_agents::harness::current_harness_client;
use inser_agents::store::AgentsStore;
use inser_agents::zone::LocalZone;
use inser_agents_ui::widgets::settings_ui::{Button, FieldSelect, SelectOption, Tone};
use inser_core::backend::tickets::{
    GhTools, LinearHttp, LinearTransport, LocalTicketRunner, NoLinearAccess, TicketPage, linear_demo, list_github, list_linear, read_ticket,
};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt;
use inser_ui::typography::{self, Typography as _};

/// D'où vient la tâche à ajouter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Local,
    Github,
    Linear,
}

impl Source {
    const ALL: [Source; 3] = [Source::Local, Source::Github, Source::Linear];

    fn value(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Github => "github",
            Self::Linear => "linear",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Local => tr("Local task", "Tâche locale"),
            Self::Github => tr("GitHub issues", "Issues GitHub"),
            Self::Linear => tr("Linear tickets", "Tickets Linear"),
        }
    }

    pub fn placeholder(self) -> &'static str {
        match self {
            Self::Local => tr("Task title", "Titre de la tâche"),
            Self::Github => tr("owner/repo", "propriétaire/dépôt"),
            Self::Linear => tr("Team key (ENG)", "Clé d’équipe (ENG)"),
        }
    }
}

// ---------- accès aux tickets (lecture seule) ----------

#[derive(Clone)]
struct Access {
    gh: Option<GhTools>,
    linear: Arc<dyn LinearTransport>,
}

/// GitHub CLI et la lecture Linear sur autorisation explicite avec le runtime de
/// `Core` ; sous harness simulé, seulement les doubles de recette demandés explicitement.
fn access(cx: &App) -> Option<Access> {
    if !cx.has_global::<inser_ui::core::CoreHandle>() {
        return None;
    }
    if current_harness_client(cx).is_some_and(|c| c.mock().is_some()) {
        let gh = GhTools::demo();
        let linear: Option<Arc<dyn LinearTransport>> = linear_demo().map(Arc::from);
        return (gh.is_some() || linear.is_some()).then(|| Access { gh, linear: linear.unwrap_or_else(|| Arc::new(NoLinearAccess)) });
    }
    Some(Access { gh: Some(GhTools::default()), linear: Arc::new(LinearHttp) })
}

/// Pose le lecteur de tickets du store (relecture avant aperçu et avant départ).
pub fn install_ticket_reader(cx: &mut App) {
    if !cx.has_global::<inser_ui::core::CoreHandle>() || has_ticket_reader(cx) {
        return;
    }
    set_ticket_reader(
        cx,
        Rc::new(move |reference, cx| {
            let Some(access) = access(cx) else {
                return Task::ready(Err(TicketFailure::Unavailable(tr(
                    "Ticket sources are unavailable", "Les sources de tickets sont indisponibles"
                ).into())));
            };
            let reference = reference.clone();
            let now = inser_agents::now_ms();
            let read = inser_ui::core::run(cx, move |_| async move {
                read_ticket(&LocalTicketRunner, access.gh.as_ref(), access.linear.as_ref(), &reference, now).await
            });
            cx.background_executor().spawn(read)
        }),
    );
}

fn list_tickets(source: Source, query: &str, cx: &App) -> Task<Result<TicketPage, TicketFailure>> {
    let unavailable = |e: &str| Task::ready(Err(TicketFailure::Unavailable(e.to_string())));
    let Some(access) = access(cx) else {
        return unavailable(tr("Ticket sources are not available in this window", "Les sources de tickets sont indisponibles dans cette fenêtre"));
    };
    let now = inser_agents::now_ms();
    match source {
        Source::Local => unavailable(""),
        Source::Github => {
            let Some((owner, repo)) = parse_github_repo(query) else {
                return Task::ready(Err(TicketFailure::Forbidden(tr("Enter owner/repo", "Saisis propriétaire/dépôt").into())));
            };
            let Some(gh) = access.gh else {
                return unavailable(tr("GitHub reading is not available here", "Lecture GitHub indisponible ici"));
            };
            let read = inser_ui::core::run(cx, move |_| async move { list_github(&LocalTicketRunner, &gh, &owner, &repo, now).await });
            cx.background_executor().spawn(read)
        }
        Source::Linear => {
            let Some(team) = parse_linear_team(query) else {
                return Task::ready(Err(TicketFailure::Forbidden(tr("Enter a Linear team key", "Saisis une clé d’équipe Linear").into())));
            };
            let linear = access.linear;
            let read = inser_ui::core::run(cx, move |_| async move { list_linear(linear.as_ref(), &team, now).await });
            cx.background_executor().spawn(read)
        }
    }
}

// ---------- présentation pure ----------

/// La ligne d'une tâche : origine, projet, échéance et état, pour le lecteur d'écran.
pub fn task_description(task: &BacklogTask, state: BacklogState) -> String {
    let due = task.due.as_ref().map(|d| tr_format!(" · due {}", " · échéance {}", d.label())).unwrap_or_default();
    format!("{} · {} · {}{due}", task.origin_label(), shown_project(&repo_name(&task.project)), state.label())
}

/// Ce que dit le résultat d'une validation.
pub fn outcome_text(outcome: &DelegateOutcome) -> (String, bool) {
    match outcome {
        DelegateOutcome::Started(_) => (tr("Delegated: the session started.", "Déléguée : la session a démarré.").into(), false),
        DelegateOutcome::Uncertain(_) => (
            tr(
                "No admission received. The task stays to verify; nothing will be sent again automatically.",
                "Aucun retour d’admission. La tâche reste à vérifier ; rien ne sera renvoyé automatiquement.",
            )
            .into(),
            true,
        ),
        DelegateOutcome::NeedsChoice(e) | DelegateOutcome::Refused(e) => (e.clone(), true),
    }
}

// ---------- vue ----------

struct PreviewUi {
    preview: DelegationPreview,
    editor: Entity<TextareaState>,
    choice: DelegationChoice,
    busy: bool,
    note: Option<(String, bool)>,
    /// Sessions et journal consultés : `Some(false)`, aucune trace.
    verified: Option<bool>,
}

pub struct BacklogPanel {
    store: Entity<AgentsStore>,
    backlog: Entity<BacklogStore>,
    open: bool,
    source: Source,
    project: Option<String>,
    input: Option<(Entity<InputState>, Subscription)>,
    results: Option<Result<TicketPage, String>>,
    reading: bool,
    read_serial: Option<u64>,
    preview_serial: u64,
    connection: Option<(String, u64)>,
    preview: Option<PreviewUi>,
    attaching: Option<String>,
    message: Option<(String, bool)>,
    _observe: [Subscription; 2],
}

impl BacklogPanel {
    pub fn new(cx: &mut Context<Self>) -> Self {
        install_ticket_reader(cx);
        let store = AgentsStore::global(cx);
        let backlog = BacklogStore::global(cx);
        let observe = [
            cx.observe(&store, |this, store, cx| {
                let s = store.read(cx);
                let scope = s.connected.then(|| (s.draft_profile(), s.epoch));
                if this.connection != scope {
                    this.connection = scope;
                    this.clear_read();
                    this.preview_serial = this.preview_serial.wrapping_add(1);
                    this.preview = None;
                    this.message = None;
                    this.attaching = None;
                    this.project = None;
                    this.input = None;
                }
                // Une délégation à vérifier est rapprochée dès que sa session apparaît. Rien n'est relancé.
                let pending = this.backlog.read(cx).tasks().iter().any(|t| t.delegation.as_ref().is_some_and(|d| d.pending()));
                if pending {
                    store.update(cx, |s, cx| s.reconcile_backlog(cx));
                }
                cx.notify();
            }),
            cx.observe(&backlog, |_, _, cx| cx.notify()),
        ];
        // Premier chargement hors de toute mise à jour du store en cours.
        let first = store.clone();
        cx.defer(move |cx| {
            first.update(cx, |s, cx| {
                s.backlog(cx);
            })
        });
        Self {
            store,
            backlog,
            open: true,
            source: Source::Local,
            project: None,
            input: None,
            results: None,
            reading: false,
            read_serial: None,
            preview_serial: 0,
            connection: None,
            preview: None,
            attaching: None,
            message: None,
            _observe: observe,
        }
    }

    /// Les projets proposés : ceux ajoutés, puis ceux des sessions, sans doublon.
    fn projects(&self, cx: &App) -> Vec<String> {
        let s = self.store.read(cx);
        let mut out: Vec<String> = Vec::new();
        let sessions = s.listed_tasks().into_iter().filter(|t| !inser_agents::derive::is_loose(&t.task_id, &t.repo)).map(|t| t.repo.clone());
        let candidates = s.projects.iter().cloned().chain(s.draft_repo.clone()).chain(sessions);
        for repo in candidates {
            if !repo.trim().is_empty() && !out.iter().any(|p| folder_key(p) == folder_key(&repo)) {
                out.push(repo);
            }
        }
        out
    }

    fn current_project(&self, cx: &App) -> Option<String> {
        let projects = self.projects(cx);
        self.project.clone().filter(|p| projects.iter().any(|q| folder_key(q) == folder_key(p))).or_else(|| projects.first().cloned())
    }

    fn clear_read(&mut self) {
        self.results = None;
        self.reading = false;
        self.read_serial = None;
    }

    fn ensure_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.input.is_some() {
            return;
        }
        let placeholder = self.source.placeholder();
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let sub = cx.subscribe_in(&input, window, |this, _, e: &InputEvent, _, cx| {
            match e {
                InputEvent::PressEnter { .. } => this.submit(cx),
                InputEvent::Change => {
                    this.clear_read();
                    this.message = None;
                    cx.notify();
                }
                _ => {}
            }
        });
        self.input = Some((input, sub));
    }

    fn set_source(&mut self, source: Source, cx: &mut Context<Self>) {
        if self.source != source {
            self.source = source;
            self.input = None;
            self.clear_read();
            self.message = None;
            cx.notify();
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let Some((input, _)) = &self.input else { return };
        let text = input.read(cx).value().to_string();
        let Some(project) = self.current_project(cx) else {
            self.message = Some((tr("Add a project first", "Ajoute d’abord un projet").into(), true));
            cx.notify();
            return;
        };
        match self.source {
            Source::Local => {
                let added = self.store.update(cx, |s, cx| s.add_backlog_task(&project, &text, "", cx));
                self.message = Some(match added {
                    Ok(_) => (tr("Task added. Nothing was started.", "Tâche ajoutée. Rien n’a démarré.").into(), false),
                    Err(e) => (e, true),
                });
                if self.message.as_ref().is_some_and(|(_, err)| !err) {
                    self.input = None;
                }
            }
            source => {
                if self.reading {
                    return;
                }
                self.reading = true;
                self.results = None;
                let serial = self.backlog.update(cx, |b, cx| {
                    let serial = b.begin_ticket_read();
                    cx.notify();
                    serial
                });
                self.read_serial = Some(serial);
                let read = list_tickets(source, &text, cx);
                cx.spawn(async move |this, cx| {
                    let page = read.await;
                    let _ = this.update(cx, |this, cx| {
                        if this.read_serial != Some(serial) || this.source != source { return; }
                        this.reading = false;
                        if this.backlog.read(cx).latest_ticket_read() != serial {
                            this.results = None;
                            this.message = Some((tr("Reload the tickets in this window.", "Recharge les tickets dans cette fenêtre.").into(), true));
                            cx.notify();
                            return;
                        }
                        let provider = if source == Source::Github { TicketProvider::Github } else { TicketProvider::Linear };
                        this.backlog.update(cx, |b, _| match &page {
                            Ok(page) => b.cache.observe(provider, &page.account, &page.items),
                            Err(TicketFailure::Forbidden(_)) => b.cache.forget(provider),
                            Err(_) => {}
                        });
                        this.results = Some(page.map_err(|e| e.to_string()));
                        cx.notify();
                    });
                })
                .detach();
            }
        }
        cx.notify();
    }

    fn add_ticket(&mut self, snapshot: TicketSnapshot, duplicate: bool, cx: &mut Context<Self>) {
        let Some(project) = self.current_project(cx) else { return };
        let backlog = self.backlog.read(cx);
        if self.read_serial != Some(backlog.latest_ticket_read())
            || backlog.cache.get(&snapshot.account, &snapshot.reference) != Some(&snapshot) {
            self.message = Some((tr("Reload the tickets before adding.", "Recharge les tickets avant l’ajout.").into(), true));
            cx.notify();
            return;
        }
        let added = self.store.update(cx, |s, cx| s.add_ticket_task(&project, &snapshot, duplicate, cx));
        self.message = Some(match added {
            Ok(AddOutcome::Added(_)) => (tr_format!("{} added. Nothing was started.", "{} ajouté. Rien n’a démarré.", snapshot.reference.label()), false),
            Ok(AddOutcome::Existing(_)) => (
                tr_format!(
                    "{} is already in this project’s backlog. Use Duplicate to add it again.",
                    "{} est déjà dans le backlog de ce projet. « Dupliquer » l’ajoute de nouveau.",
                    snapshot.reference.label()
                ),
                true,
            ),
            Err(e) => (e, true),
        });
        cx.notify();
    }

    fn open_preview(&mut self, id: String, engine: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if self.preview.as_ref().is_some_and(|ui| ui.busy) { return; }
        self.preview_serial = self.preview_serial.wrapping_add(1);
        let serial = self.preview_serial;
        let prepare = self.store.update(cx, |s, cx| s.prepare_delegation(&id, engine, cx));
        self.attaching = None;
        cx.spawn_in(window, async move |this, cx| {
            let result = prepare.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.preview_serial != serial { return; }
                match result {
                    Ok(preview) => {
                        let store = this.store.read(cx);
                        if !store.connected || store.epoch != preview.epoch || store.draft_profile() != preview.profile {
                            return;
                        }
                        let text = this.preview.as_ref().filter(|ui| ui.preview.task_id == preview.task_id)
                            .map(|ui| ui.editor.read(cx).value().to_string()).unwrap_or_else(|| preview.text.clone());
                        let editor = cx.new(|cx| {
                            let mut state = TextareaState::new(window, cx).auto_grow(3, 10);
                            state.set_value(text, window, cx);
                            state
                        });
                        this.preview = Some(PreviewUi { preview, editor, choice: DelegationChoice::default(), busy: false, note: None, verified: None });
                    }
                    Err(e) => this.message = Some((e, true)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn confirm(&mut self, cx: &mut Context<Self>) {
        let Some(ui) = &mut self.preview else { return };
        if ui.busy {
            return;
        }
        self.preview_serial = self.preview_serial.wrapping_add(1);
        let serial = self.preview_serial;
        ui.busy = true;
        let mut preview = ui.preview.clone();
        preview.text = ui.editor.read(cx).value().to_string();
        let choice = ui.choice.clone();
        let task = self.store.update(cx, |s, cx| s.confirm_delegation(preview, choice, cx));
        cx.spawn(async move |this, cx| {
            let outcome = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.preview_serial != serial { return; }
                let note = outcome_text(&outcome);
                match outcome {
                    DelegateOutcome::Started(_) | DelegateOutcome::Uncertain(_) => {
                        this.preview = None;
                        this.message = Some(note);
                    }
                    _ => {
                        if let Some(ui) = &mut this.preview {
                            ui.busy = false;
                            ui.note = Some(note);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn verify(&mut self, cx: &mut Context<Self>) {
        let Some(ui) = &mut self.preview else { return };
        if ui.busy {
            return;
        }
        self.preview_serial = self.preview_serial.wrapping_add(1);
        let serial = self.preview_serial;
        ui.busy = true;
        let id = ui.preview.task_id.clone();
        let task = self.store.update(cx, |s, cx| s.verify_delegation(&id, cx));
        cx.spawn(async move |this, cx| {
            let found = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.preview_serial != serial { return; }
                match found {
                    Ok(true) => {
                        this.preview = None;
                        this.message = Some((tr("The session exists: the task is linked to it.", "La session existe : la tâche y est liée.").into(), false));
                    }
                    Ok(false) => {
                        if let Some(ui) = &mut this.preview {
                            ui.busy = false;
                            ui.verified = Some(false);
                            ui.note = Some((
                                tr(
                                    "No session or log entry found. You can relaunch explicitly.",
                                    "Aucune session ni entrée de journal. Tu peux relancer explicitement.",
                                )
                                .into(),
                                true,
                            ));
                        }
                    }
                    Err(e) => {
                        if let Some(ui) = &mut this.preview {
                            ui.busy = false;
                            ui.note = Some((e, true));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn task_action(&mut self, id: &str, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        let result = match action {
            Action::Preview => {
                self.open_preview(id.to_string(), None, window, cx);
                return;
            }
            Action::Due(due) => self.store.update(cx, |s, cx| s.set_backlog_due(id, due, cx)),
            Action::Done => self.store.update(cx, |s, cx| s.complete_backlog_task(id, cx)),
            Action::Close => self.store.update(cx, |s, cx| s.close_backlog_task(id, cx)),
            Action::Attach(None) => {
                self.attaching = if self.attaching.as_deref() == Some(id) { None } else { Some(id.to_string()) };
                cx.notify();
                return;
            }
            Action::Attach(Some(session)) => {
                self.attaching = None;
                self.store.update(cx, |s, cx| s.attach_backlog_session(id, &session, cx))
            }
            Action::Open(session) => {
                self.store.update(cx, |s, cx| s.open_session(&session, false, cx));
                return;
            }
        };
        if let Err(e) = result {
            self.message = Some((e, true));
        }
        cx.notify();
    }
}

#[derive(Clone)]
enum Action {
    Preview,
    Due(Option<inser_agents::backlog::Due>),
    Done,
    Close,
    Attach(Option<String>),
    Open(String),
}

fn note_line(id: &'static str, note: &(String, bool), cx: &App) -> AnyElement {
    let t = *cx.tokens();
    div()
        .id(id)
        .role(gpui_kit::Role::Status)
        .aria_label(note.0.clone())
        .text_role(typography::CAPTION_SM, cx)
        .text_color(if note.1 { t.diag_warning } else { t.fg_muted })
        .child(note.0.clone())
        .into_any_element()
}

impl BacklogPanel {
    fn task_row(&self, task: &BacklogTask, i: usize, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let b = self.backlog.read(cx);
        let state = b.state_of(&task.id).unwrap_or(BacklogState::Open);
        let me = cx.entity();
        let id = task.id.clone();
        let act = move |action: Action| {
            let (me, id) = (me.clone(), id.clone());
            move |_: &gpui_kit::ClickEvent, window: &mut Window, cx: &mut App| {
                me.update(cx, |p, cx| p.task_action(&id, action.clone(), window, cx))
            }
        };
        let busy = state == BacklogState::Delegating;
        let origin = task.origin_label();
        let mut actions = div().flex().flex_wrap().items_center().gap(px(6.0));
        if matches!(state, BacklogState::Open | BacklogState::Delegated | BacklogState::ToVerify) {
            let label = if state == BacklogState::ToVerify { tr("Verify…", "Vérifier…") } else { tr("Preview delegation…", "Prévisualiser la délégation…") };
            actions = actions.child(Button::new(("backlog-preview", i)).tone(Tone::Raised).label(label).name(format!("{label} {origin} · {}", task.title)).disabled(busy).on_click(act(Action::Preview)));
        }
        if let Some(session) = task.session.clone() {
            actions = actions.child(Button::new(("backlog-open", i)).tone(Tone::Ghost).label(tr("Open thread", "Ouvrir le fil")).on_click(act(Action::Open(session))));
        }
        for (k, preset) in due_presets(inser_agents::now_ms(), &LocalZone).into_iter().enumerate() {
            actions = actions.child(
                Button::new(SharedString::from(format!("backlog-due-{i}-{k}")))
                    .tone(Tone::Ghost)
                    .label(preset.label.clone())
                    .name(tr_format!("Due {}", "Échéance {}", preset.label))
                    .disabled(busy)
                    .on_click(act(Action::Due(Some(preset.due)))),
            );
        }
        if task.due.is_some() {
            actions = actions.child(Button::new(("backlog-undue", i)).tone(Tone::Ghost).label(tr("No due date", "Sans échéance")).disabled(busy).on_click(act(Action::Due(None))));
        }
        actions = actions
            .child(Button::new(("backlog-attach", i)).tone(Tone::Ghost).label(tr("Attach a thread…", "Rattacher un fil…")).disabled(busy).on_click(act(Action::Attach(None))))
            .child(Button::new(("backlog-done", i)).tone(Tone::Ghost).label(tr("Mark done", "Marquer terminée")).disabled(busy).on_click(act(Action::Done)))
            .child(
                Button::new(("backlog-close", i))
                    .tone(Tone::Ghost)
                    .label(tr("Close locally", "Fermer localement"))
                    .name(tr("Close locally (the external ticket is not closed)", "Fermer localement (le ticket externe n’est pas fermé)"))
                    .disabled(busy)
                    .on_click(act(Action::Close)),
            );
        let attach = (self.attaching.as_deref() == Some(task.id.as_str())).then(|| {
            let s = self.store.read(cx);
            let project = folder_key(&task.project);
            let sessions: Vec<(String, String)> =
                s.listed_tasks().into_iter().filter(|v| folder_key(&v.repo) == project).map(|v| (v.task_id.clone(), shown_title(&s.title_of(&v.task_id)))).collect();
            let mut list = div().flex().flex_wrap().gap(px(6.0)).pt(px(6.0));
            if sessions.is_empty() {
                list = list.child(note_line("backlog-attach-empty", &(tr("No thread in this project", "Aucun fil dans ce projet").into(), true), cx));
            }
            for (k, (session, title)) in sessions.into_iter().enumerate() {
                list = list.child(
                    Button::new(SharedString::from(format!("backlog-attach-{i}-{k}")))
                        .label(title.clone())
                        .name(tr_format!("Attach to {title} (no turn is started)", "Rattacher à {title} (aucun tour ne démarre)"))
                        .on_click(act(Action::Attach(Some(session)))),
                );
            }
            list
        });
        let description = task_description(task, state);
        div()
            .id(SharedString::from(format!("backlog-task-{}", task.id)))
            .role(gpui_kit::Role::Group)
            .aria_label(format!("{origin} · {}", task.title))
            .aria_description(description.clone())
            .flex()
            .flex_col()
            .gap(px(6.0))
            .rounded(px(10.0))
            .border_1()
            .border_color(if state == BacklogState::ToVerify { t.diag_warning } else { t.card_line })
            .bg(t.card)
            .px(px(12.0))
            .py(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).text_size(typography::scaled(typography::size::CONTROL, cx)).child(task.title.clone()))
                    .child(div().flex_none().text_role(typography::CAPTION_SM, cx).text_color(if state == BacklogState::ToVerify { t.diag_warning } else { t.fg_muted }).child(state.label())),
            )
            .child(div().text_role(typography::CAPTION_SM, cx).text_color(t.fg_muted).truncate().child(description))
            .child(actions)
            .when_some(attach, |d, list| d.child(list))
            .into_any_element()
    }

    fn preview_card(&self, ui: &PreviewUi, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let me = cx.entity();
        let p = &ui.preview;
        let set = move |change: fn(&mut DelegationChoice)| {
            let me = me.clone();
            move |_: &gpui_kit::ClickEvent, _: &mut Window, cx: &mut App| {
                me.update(cx, |this, cx| {
                    if let Some(ui) = &mut this.preview && !ui.busy {
                        change(&mut ui.choice);
                        ui.note = None;
                    }
                    cx.notify();
                })
            }
        };
        let me = cx.entity();
        let engines: Vec<SelectOption> = self.store.read(cx).engines.iter().map(|e| SelectOption::new(e.id.clone(), e.name.clone())).collect();
        let task_id = p.task_id.clone();
        let engine_select = FieldSelect::new("backlog-preview-engine", engines, Some(p.engine.clone().into()), {
            let me = me.clone();
            move |value, window, cx| {
                let (value, id) = (value.to_string(), task_id.clone());
                me.update(cx, |this, cx| this.open_preview(id, Some(value), window, cx))
            }
        })
        .name(tr("Engine", "Moteur"))
        .compact();
        let chosen = |on: bool, label: &'static str| if on { tr_format!("{label} ✓", "{label} ✓") } else { label.to_string() };
        let mut choices = div().flex().flex_wrap().gap(px(6.0));
        if p.divergence || p.unreadable.is_some() {
            choices = choices.child(
                Button::new("backlog-version-stored")
                    .tone(if ui.choice.version == Some(VersionChoice::Stored) { Tone::Raised } else { Tone::Default })
                    .label(chosen(ui.choice.version == Some(VersionChoice::Stored), tr("Use the saved version", "Reprendre la version gardée")))
                    .on_click(set(|c| c.version = Some(VersionChoice::Stored))),
            );
        }
        if p.divergence && p.remote.is_some() {
            choices = choices.child(
                Button::new("backlog-version-remote")
                    .tone(if ui.choice.version == Some(VersionChoice::Remote) { Tone::Raised } else { Tone::Default })
                    .label(chosen(ui.choice.version == Some(VersionChoice::Remote), tr("Use the current ticket", "Reprendre le ticket actuel")))
                    .on_click(set(|c| c.version = Some(VersionChoice::Remote))),
            );
        }
        if p.linked.is_some() && p.pending.is_none() {
            choices = choices.child(
                Button::new("backlog-second-thread")
                    .tone(if ui.choice.second_thread { Tone::Warn } else { Tone::Default })
                    .label(chosen(ui.choice.second_thread, tr("Open a second thread", "Ouvrir un deuxième fil")))
                    .on_click(set(|c| c.second_thread = !c.second_thread)),
            );
        }
        if p.external.is_some() {
            choices = choices.child(
                Button::new("backlog-omit-external")
                    .tone(Tone::Ghost)
                    .label(if ui.choice.omit_external { tr("Include the external instruction", "Joindre la consigne externe") } else { tr("Leave out the external instruction", "Ne pas joindre la consigne externe") })
                    .on_click(set(|c| c.omit_external = !c.omit_external)),
            );
        }
        let to_verify = p.pending == Some(BacklogState::ToVerify);
        let mut notes: Vec<AnyElement> = Vec::new();
        if p.divergence {
            notes.push(note_line("backlog-divergence", &(tr("The ticket changed since it was added (or was read with another account). Choose which version to delegate.", "Le ticket a changé depuis son ajout (ou a été lu avec un autre compte). Choisis la version à déléguer.").into(), true), cx));
        }
        if let Some(e) = &p.unreadable {
            notes.push(note_line("backlog-unreadable", &(tr_format!("The ticket can’t be read: {e}", "Le ticket est illisible : {e}"), true), cx));
        }
        if let Some(session) = &p.linked {
            let title = shown_title(&self.store.read(cx).title_of(session));
            notes.push(note_line("backlog-linked", &(tr_format!("Already linked to {title}.", "Déjà liée à {title}."), true), cx));
        }
        if to_verify {
            notes.push(note_line("backlog-to-verify", &(tr("A previous delegation has no admission. Check the sessions and the log first.", "Une délégation précédente n’a pas de retour d’admission. Vérifie d’abord les sessions et le journal.").into(), true), cx));
        }
        let account = p.account.clone().unwrap_or_else(|| tr("default account", "compte par défaut").into());
        let mode = format!("{:?}", p.mode);
        let me2 = me.clone();
        let me3 = me.clone();
        let me4 = me.clone();
        let mut buttons = div().flex().flex_wrap().gap(px(6.0));
        if to_verify {
            buttons = buttons.child(Button::new("backlog-verify").label(tr("Check sessions and log", "Vérifier sessions et journal")).disabled(ui.busy).on_click(move |_, _, cx| me2.update(cx, |p, cx| p.verify(cx))));
            if ui.verified == Some(false) {
                buttons = buttons.child(
                    Button::new("backlog-relaunch")
                        .tone(Tone::Warn)
                        .label(chosen(ui.choice.relaunch, tr("Relaunch explicitly", "Relancer explicitement")))
                        .on_click(set(|c| c.relaunch = !c.relaunch)),
                );
            }
        }
        buttons = buttons
            .child(Button::new("backlog-confirm").tone(Tone::Raised).label(tr("Confirm and start", "Confirmer le départ")).disabled(ui.busy).on_click(move |_, _, cx| me3.update(cx, |p, cx| p.confirm(cx))))
            .child(Button::new("backlog-cancel").disabled(ui.busy).tone(Tone::Ghost).label(tr("Cancel", "Annuler")).on_click(move |_, _, cx| {
                me4.update(cx, |p, cx| {
                    if p.preview.as_ref().is_some_and(|ui| ui.busy) { return; }
                    p.preview_serial = p.preview_serial.wrapping_add(1);
                    p.preview = None;
                    cx.notify();
                })
            }));
        div()
            .id("backlog-preview")
            .role(gpui_kit::Role::Dialog)
            .aria_label(tr_format!("Delegation preview: {} · {}", "Aperçu de la délégation : {} · {}", p.origin_label(), p.title))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .rounded(px(10.0))
            .border_1()
            .border_color(t.hairline)
            .bg(t.panel)
            .p(px(12.0))
            .child(div().id("backlog-preview-title").role(gpui_kit::Role::Heading).font_weight(FontWeight::SEMIBOLD).child(tr_format!("Delegate “{}” — nothing is sent yet", "Déléguer « {} » — rien n’est encore envoyé", p.title)))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0))
                    .text_role(typography::CAPTION_SM, cx)
                    .text_color(t.fg_muted)
                    .child(engine_select)
                    .child(tr_format!("Project {} · account {} · mode {}", "Projet {} · compte {} · mode {}", shown_project(&p.project), account, mode)),
            )
            .child(div().text_role(typography::CAPTION_SM, cx).text_color(t.fg_muted).child(tr("Your request (editable)", "Ta demande (modifiable)")))
            .child(
                div().rounded(px(6.0)).border_1().border_color(t.hairline).bg(t.card).px(px(8.0)).py(px(4.0)).child(inser_ui::field::flush_textarea(
                    Textarea::new(&ui.editor).appearance(false).aria_label(tr("Your request (editable)", "Ta demande (modifiable)")),
                    typography::INPUT,
                    cx,
                )),
            )
            .when_some(p.selected_external(&ui.choice), |d, external| {
                d.child(
                    div()
                        .id("backlog-external")
                        .role(gpui_kit::Role::Group)
                        .aria_label(tr("External instruction from the ticket, read-only, not written by you", "Consigne externe du ticket, en lecture seule, non écrite par toi"))
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .rounded(px(6.0))
                        .border_1()
                        .border_color(t.diag_warning)
                        .px(px(8.0))
                        .py(px(6.0))
                        .max_h(px(180.0))
                        .overflow_y_scroll()
                        .child(div().text_role(typography::CAPTION_SM, cx).text_color(t.diag_warning).child(tr("External instruction — from the ticket, read-only, not written by you", "Consigne externe — issue du ticket, en lecture seule, non écrite par toi")))
                        .child(div().text_role(typography::CAPTION_SM, cx).text_color(t.fg_soft).child(external)),
                )
            })
            .children(notes)
            .child(choices)
            .when_some(ui.note.clone(), |d, note| d.child(note_line("backlog-preview-note", &note, cx)))
            .child(buttons)
            .into_any_element()
    }
}

impl Render for BacklogPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        if self.open {
            self.ensure_input(window, cx);
        }
        let me = cx.entity();
        let b = self.backlog.read(cx);
        let error = b.error().map(str::to_string);
        let tasks: Vec<BacklogTask> = b.open_tasks().into_iter().cloned().collect();
        let count = tasks.len();
        let toggle = {
            let me = me.clone();
            move |_: &gpui_kit::ClickEvent, _: &mut Window, cx: &mut App| {
                me.update(cx, |p, cx| {
                    p.open = !p.open;
                    cx.notify();
                })
            }
        };
        let header = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(
                div()
                    .id("backlog-title")
                    .role(gpui_kit::Role::Heading)
                    .aria_label(tr("Backlog", "Backlog"))
                    .text_role(typography::BOARD_SECTION_TITLE, cx)
                    .child(tr("Backlog", "Backlog")),
            )
            .child(div().text_size(typography::scaled(typography::size::XS, cx)).tabular_nums().text_color(t.fg_faint).child(count.to_string()))
            .child(div().flex_1())
            .child(
                Button::new("backlog-toggle")
                    .tone(Tone::Ghost)
                    .label(if self.open { tr("Hide", "Masquer") } else { tr("Show", "Afficher") })
                    .name(if self.open { tr("Hide the backlog", "Masquer le backlog") } else { tr("Show the backlog", "Afficher le backlog") })
                    .on_click(toggle),
            );
        let max_height = window.viewport_size().height * if self.preview.is_some() { 0.79 } else { 0.56 };
        let mut body = div().id("backlog").flex_none().max_h(max_height).overflow_y_scroll().flex().flex_col().gap(px(8.0)).px(px(12.0)).py(px(8.0)).border_b_1().border_color(t.divider).child(header);
        if !self.open {
            return body.into_any_element();
        }
        if let Some(e) = &error {
            body = body.child(note_line("backlog-error", &(e.clone(), true), cx));
        }
        // L'aperçu reste accessible dans une petite fenêtre. Les commandes de la liste
        // ne doivent pas changer sa cible pendant une validation.
        if let Some(ui) = &self.preview {
            return body.child(self.preview_card(ui, cx)).into_any_element();
        }
        // Source, projet, saisie.
        let sources: Vec<SelectOption> = Source::ALL.iter().map(|s| SelectOption::new(s.value(), s.label())).collect();
        let source_select = FieldSelect::new("backlog-source", sources, Some(self.source.value().into()), {
            let me = me.clone();
            move |value, _, cx| {
                let source = Source::ALL.into_iter().find(|s| s.value() == value.as_ref()).unwrap_or(Source::Local);
                me.update(cx, |p, cx| p.set_source(source, cx))
            }
        })
        .name(tr("Source", "Source"))
        .compact();
        let projects = self.projects(cx);
        let project = self.current_project(cx);
        let project_select = FieldSelect::new(
            "backlog-project",
            projects.iter().map(|p| SelectOption::new(p.clone(), shown_project(&repo_name(p)))).collect(),
            project.clone().map(SharedString::from),
            {
                let me = me.clone();
                move |value, _, cx| {
                    let value = value.to_string();
                    me.update(cx, |p, cx| {
                        p.project = Some(value);
                        cx.notify();
                    })
                }
            },
        )
        .name(tr("Project", "Projet"))
        .placeholder(tr("No project", "Aucun projet"))
        .compact();
        let submit_label = if self.source == Source::Local { tr("Add", "Ajouter") } else if self.reading { tr("Reading…", "Lecture…") } else { tr("Read (read-only)", "Lire (lecture seule)") };
        let me_submit = me.clone();
        let input = self.input.as_ref().map(|(i, _)| i.clone());
        body = body.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.0))
                .child(source_select)
                .child(project_select)
                .when_some(input, |d, input| {
                    d.child(
                        div()
                            .min_w(px(160.0))
                            .flex_1()
                            .h(px(26.0))
                            .flex()
                            .items_center()
                            .rounded(px(6.0))
                            .border_1()
                            .border_color(t.hairline)
                            .px(px(8.0))
                            .child(inser_ui::field::bare_input(&input, typography::INPUT, cx)),
                    )
                })
                .child(
                    Button::new("backlog-submit")
                        .tone(Tone::Raised)
                        .label(submit_label)
                        .disabled(self.reading || project.is_none() || error.is_some())
                        .on_click(move |_, _, cx| me_submit.update(cx, |p, cx| p.submit(cx))),
                ),
        );
        if let Some(note) = &self.message {
            body = body.child(note_line("backlog-message", note, cx));
        }
        // Résultats d'une lecture (compte qui a lu, liste bornée).
        if let Some(results) = &self.results && self.read_serial == Some(b.latest_ticket_read()) {
            match results {
                Err(e) => body = body.child(note_line("backlog-read-error", &(e.clone(), true), cx)),
                Ok(page) => {
                    let provider = if self.source == Source::Github { TicketProvider::Github } else { TicketProvider::Linear };
                    let listed: Vec<TicketSnapshot> = page.items.iter()
                        .filter(|item| item.reference.provider == provider && b.cache.get(&page.account, &item.reference) == Some(*item))
                        .cloned().collect();
                    let mut list = div().id("backlog-results").role(gpui_kit::Role::List).flex().flex_col().gap(px(4.0)).max_h(px(200.0)).overflow_y_scroll();
                    list = list.child(note_line(
                        "backlog-read-account",
                        &(
                            if listed.len() == 1 && !page.truncated {
                                tr_format!("1 ticket read as {}", "1 ticket lu avec {}", page.account)
                            } else {
                                tr_format!("{} tickets read as {}{}", "{} tickets lus avec {}{}", listed.len(), page.account, if page.truncated { tr(" (list cut)", " (liste coupée)") } else { "" })
                            },
                            false,
                        ),
                        cx,
                    ));
                    for (k, snap) in listed.into_iter().enumerate() {
                        let (add, dup) = (me.clone(), me.clone());
                        let (one, two) = (snap.clone(), snap.clone());
                        list = list.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .text_role(typography::CAPTION_SM, cx)
                                .child(div().flex_none().text_color(t.fg_muted).child(snap.reference.label()))
                                .child(div().flex_1().min_w_0().truncate().child(snap.title.clone()))
                                .child(Button::new(("backlog-result-add", k)).label(tr("Add", "Ajouter")).name(tr_format!("Add {}", "Ajouter {}", snap.reference.label())).on_click(move |_, _, cx| add.update(cx, |p, cx| p.add_ticket(one.clone(), false, cx))))
                                .child(Button::new(("backlog-result-dup", k)).tone(Tone::Ghost).label(tr("Duplicate", "Dupliquer")).name(tr_format!("Duplicate {}", "Dupliquer {}", snap.reference.label())).on_click(move |_, _, cx| dup.update(cx, |p, cx| p.add_ticket(two.clone(), true, cx)))),
                        );
                    }
                    body = body.child(list);
                }
            }
        }
        let rows: Vec<AnyElement> = tasks.iter().enumerate().map(|(i, task)| self.task_row(task, i, cx)).collect();
        body.child(
            div()
                .id("backlog-tasks")
                .role(gpui_kit::Role::List)
                .aria_label(tr("Backlog tasks", "Tâches du backlog"))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .max_h(window.viewport_size().height * 0.35)
                .overflow_y_scroll()
                .when(rows.is_empty(), |d| d.child(note_line("backlog-empty", &(tr("No task waiting. Tasks start nothing until you delegate them.", "Aucune tâche en attente. Une tâche ne lance rien avant sa délégation.").into(), false), cx)))
                .children(rows),
        )
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_agents::backlog::{BacklogTask, Due, TicketRef};
    use inser_agents::zone::FixedZone;
    use inser_core::i18n::{Language, with_language};

    #[test]
    fn backlog_la_ligne_dit_origine_projet_echeance_et_etat_en_deux_langues() {
        let mut task = BacklogTask::local("/synth/inser", "Préparer la démo", "", 1);
        task.due = Some(Due::at(1_797_440_400_000, &FixedZone(60)));
        let text = task_description(&task, BacklogState::Open);
        assert!(text.starts_with("Local · inser · To do · due "), "{text}");
        assert!(text.ends_with("UTC+01:00"));
        with_language(Language::French, || {
            let text = task_description(&task, BacklogState::ToVerify);
            assert!(text.starts_with("Locale · inser · À vérifier · échéance "), "{text}");
        });
        let snap = TicketSnapshot {
            reference: TicketRef::linear("synth-org", "ENG", 12, "lin-12").unwrap(),
            account: "u".into(),
            title: "T".into(),
            body: String::new(),
            url: String::new(),
            state: "Todo".into(),
            updated_at: String::new(),
            revision: "r".into(),
            observed_at_ms: 1,
        };
        let ticket = BacklogTask::from_ticket("/synth/inser", &snap, 1);
        assert!(task_description(&ticket, BacklogState::Delegated).starts_with("Linear ENG-12 · inser · Delegated"));
    }

    #[test]
    fn backlog_les_resultats_de_validation_sont_distincts() {
        assert!(!outcome_text(&DelegateOutcome::Started("desk-1".into())).1);
        let (text, warn) = outcome_text(&DelegateOutcome::Uncertain("desk-1".into()));
        assert!(warn && text.contains("to verify"));
        with_language(Language::French, || assert!(outcome_text(&DelegateOutcome::Uncertain("x".into())).0.contains("à vérifier")));
        assert_eq!(outcome_text(&DelegateOutcome::NeedsChoice("choisis".into())), ("choisis".into(), true));
        assert_eq!(Source::ALL.map(|s| s.value()), ["local", "github", "linear"]);
        with_language(Language::French, || assert_eq!(Source::Linear.label(), "Tickets Linear"));
    }

    /// Fumée de rendu (pas une validation visuelle) : trois sources, une échéance, l'aperçu
    /// ouvert avec sa consigne externe, en anglais puis en français ; aucun démarrage.
    #[gpui_kit::test]
    async fn backlog_le_panneau_se_rend_avec_apercu_sans_rien_lancer(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        use inser_agents::compose::storage::{LocalStore, set_local_store};
        use inser_agents::harness::mock::{MockHarness, MockOptions};
        use inser_agents::harness::{HarnessClient, set_harness_client};
        use inser_agents::persist::{Storage, set_storage};

        let mock = MockHarness::new(MockOptions::instant());
        let store = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, Storage::memory());
            set_local_store(cx, LocalStore::memory());
            set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
            inser_agents_ui::init(cx);
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                s.link_retry_ms = 0;
                s.setup_poll_ms = 1;
                s.liveness_ms = None;
                s
            });
            AgentsStore::set_global(cx, store.clone());
            store
        });
        let settle = |cx: &mut gpui_kit::TestAppContext| {
            for _ in 0..10 {
                cx.run_until_parked();
                cx.executor().advance_clock(std::time::Duration::from_millis(5));
                mock.settle();
                cx.run_until_parked();
            }
        };
        let connecting = store.update(cx, |s, cx| s.connect(cx));
        settle(cx);
        connecting.await;
        settle(cx);
        let gh = TicketSnapshot {
            reference: TicketRef::github("acme", "app", 12).unwrap(),
            account: "synth-user".into(),
            title: "Filtre".into(),
            body: "Texte du ticket synthétique.".into(),
            url: "https://github.com/acme/app/issues/12".into(),
            state: "open".into(),
            updated_at: "2026-12-14T09:00:00Z".into(),
            revision: "r1".into(),
            observed_at_ms: 1,
        };
        let lin = TicketSnapshot { reference: TicketRef::linear("synth-org", "ENG", 12, "lin-12").unwrap(), ..gh.clone() };
        let served = gh.clone();
        cx.update(|cx| set_ticket_reader(cx, Rc::new(move |_, _| Task::ready(Ok(served.clone())))));
        let ids = store.update(cx, |s, cx| {
            let local = s.add_backlog_task("C:/Projets/inser", "Préparer la démo", "", cx).unwrap();
            s.set_backlog_due(&local, Some(Due::at(1_797_440_400_000, &FixedZone(60))), cx).unwrap();
            let gh_id = match s.add_ticket_task("C:/Projets/inser", &gh, false, cx).unwrap() {
                AddOutcome::Added(id) => id,
                other => panic!("{other:?}"),
            };
            s.add_ticket_task("C:/Projets/site", &lin, false, cx).unwrap();
            gh_id
        });
        let (window, view) = cx.update(|cx| gpui_kit::open_window(Default::default(), cx, |_, cx| cx.new(BacklogPanel::new)).unwrap());
        let render = |cx: &mut gpui_kit::TestAppContext| {
            cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
            cx.run_until_parked();
        };
        render(cx);
        assert_eq!(cx.update(|cx| BacklogStore::global(cx).read(cx).open_tasks().len()), 3);
        cx.update_window(window, |_, w, cx| view.update(cx, |p, cx| p.open_preview(ids.clone(), None, w, cx))).unwrap();
        settle(cx);
        render(cx);
        let external = view.read_with(cx, |p, _| p.preview.as_ref().and_then(|ui| ui.preview.external.clone()));
        assert!(external.is_some_and(|e| e.contains("Texte du ticket synthétique.")));
        with_language(Language::French, || render(cx));
        assert!(mock.calls_to("harness_start").is_empty(), "rien n'est parti sans confirmation");
    }

    #[gpui_kit::test]
    fn backlog_sans_core_aucune_source_n_est_lue(cx: &mut gpui_kit::TestAppContext) {
        // Hors application (pas de runtime de Core), aucune lecture ne part.
        cx.update(|cx| {
            assert!(access(cx).is_none());
            install_ticket_reader(cx);
            assert!(!has_ticket_reader(cx));
        });
    }
}
