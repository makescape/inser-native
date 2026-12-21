//! US20 · T104 : le panneau des actions de projet d'une session. Il montre chaque définition
//! exacte (commande, dossier, rôle, déclencheur, délai), son accord, sa dernière exécution
//! (état, durée, code de fin, sortie bornée) et propose seulement les gestes permis : approuver
//! la définition affichée, lancer, relancer l'étape en échec, arrêter l'exécution détenue,
//! marquer comme vérifiée une exécution à l'issue inconnue.
//!
//! La logique et les effets restent dans `inser_agents::review::terminals::project_actions` ;
//! la vue ne fait que lire [`rows`] et transmettre les gestes.
//!
//! US53 · Une action « à la création » approuvée sans aucune exécution journalisée pour la copie,
//! à l'ouverture du panneau, le dit sur sa ligne, à la place du statut de dernière exécution
//! ([`StepView::no_attempt`]). Rien n'est relu ensuite. Au clic sur Lancer de cette seule ligne,
//! le journal est lu sur le disque sans rien adopter ([`ProjectActions::run_unrecorded`]) : si une
//! autre fenêtre d'Inser a déjà enregistré une tentative, rien ne part, la ligne le dit, et un nouveau clic la
//! relance par le chemin ordinaire.
//!
//! U53-E03 · Seule exception à « rien n'est relu » : un panneau resté muet parce que le journal de
//! la session ne disait toujours rien après l'attente de sa création ([`PanelState::Silent`])
//! montre ce motif, et relit le journal à sa création et quand l'onglet réapparaît ([`ProjectActionsPanel::shown`]).
//!
//! US53 · Clavier : quand le focus est dans le panneau, Tab et Maj+Tab parcourent ses gestes puis
//! en sortent vers les contrôles voisins, comme le reste de la fenêtre (le terminal n'est pas un
//! arrêt de Tab et garde Tab pour le shell) ; Échap rend le focus au terminal de l'onglet
//! ([`RETURN_KEY`]).

use std::collections::HashMap;
use std::rc::Rc;

use futures::future::LocalBoxFuture;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, Context, Entity, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render, SharedString,
    Task, StatefulInteractiveElement as _, Styled, Subscription, TestSupportExt as _, Window, div, px,
};
use inser_agents::review::terminals::project_actions::{
    ActionHost, ActionSpec, ApprovalState, Blocked, EndKind, Finish, HostEvent, LaunchRequest, Loaded, PanelState, ProbeState,
    ProjectActions, RunRecord, RunState, SessionRoots, Started, StepKind, StepTrigger, StepView, TriggerEvent, silent_journal,
};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt;
use inser_ui::typography::{self, Typography as _, size};

use crate::widgets::settings_ui::{Button, Tone};

/// Lignes de sortie montrées sous une étape.
pub const OUTPUT_LINES: usize = 12;

/// Touche qui rend le focus au terminal depuis le panneau (documentée dans
/// `docs/actions-projet.md`).
pub const RETURN_KEY: &str = "escape";

/// Un geste proposé pour une étape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowAction {
    Approve,
    Run,
    Retry,
    Stop,
    Verified,
}

impl RowAction {
    pub fn label(self, approval: ApprovalState) -> &'static str {
        match self {
            Self::Approve if approval == ApprovalState::Changed => tr("Approve new version", "Approuver la nouvelle version"),
            Self::Approve => tr("Approve", "Approuver"),
            Self::Run => tr("Run", "Lancer"),
            Self::Retry => tr("Retry", "Relancer"),
            Self::Stop => tr("Stop", "Arrêter"),
            Self::Verified => tr("Mark as verified", "Marquer comme vérifiée"),
        }
    }

    fn slug(self) -> &'static str {
        match self {
            Self::Approve => "approve",
            Self::Run => "run",
            Self::Retry => "retry",
            Self::Stop => "stop",
            Self::Verified => "verified",
        }
    }

    /// Sélecteur stable : `project-action-<geste>-<action>`.
    pub fn element_id(self, action_id: &str) -> String {
        format!("project-action-{}-{action_id}", self.slug())
    }
}

/// Ce que montre une étape. Pur, testable sans fenêtre.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepRow {
    pub id: String,
    pub label: String,
    pub kind: String,
    pub trigger: String,
    /// `dossier $ programme arg…`, arguments ambigus entre guillemets.
    pub command: String,
    pub timeout: String,
    pub approval: ApprovalState,
    pub approval_text: String,
    /// État, durée et code de la dernière exécution.
    pub status: Option<String>,
    pub status_tone: Tone,
    pub note: Option<String>,
    pub blocked: Option<String>,
    pub actions: Vec<RowAction>,
    /// Exécution visée par Arrêter ou Marquer comme vérifiée.
    pub run_id: Option<String>,
    /// US53 · La ligne dit « aucune tentative enregistrée pour cette copie ».
    pub no_attempt: bool,
    pub output: Vec<String>,
}

/// US53 · Statut d'une ligne qui montre le signal alors qu'une autre fenêtre d'Inser a déjà
/// enregistré une tentative, partie ou refusée (vu au clic).
pub fn started_elsewhere() -> String {
    tr("Attempt already recorded by another Inser window", "Tentative déjà enregistrée par une autre fenêtre d’Inser").into()
}

/// Un argument montré sans ambiguïté : entre guillemets s'il est vide ou contient espace,
/// guillemet, barre oblique inverse ou caractère de contrôle.
fn shown_arg(arg: &str) -> String {
    if !arg.is_empty() && !arg.chars().any(|c| c.is_whitespace() || c == '"' || c == '\'' || c == '\\' || c.is_control()) {
        return arg.to_string();
    }
    serde_json::to_string(arg).unwrap_or_else(|_| arg.to_string())
}

pub fn display_command(cwd: &str, command: &[String]) -> String {
    let line: Vec<String> = command.iter().map(|a| shown_arg(a)).collect();
    format!("{cwd} $ {}", line.join(" "))
}

pub fn format_duration(ms: u64) -> String {
    if ms < 1000 {
        return tr_format!("{ms} ms", "{ms} ms");
    }
    let secs = ms / 1000;
    if secs < 60 {
        let tenths = (ms % 1000) / 100;
        return tr_format!("{secs}.{tenths} s", "{secs},{tenths} s");
    }
    let (m, s) = (secs / 60, secs % 60);
    tr_format!("{m} min {s} s", "{m} min {s} s")
}

fn status_of(run: &RunRecord) -> (String, Tone) {
    let mut parts = vec![run.state.label().to_string()];
    if run.attempt > 1 {
        parts.push(tr_format!("attempt {}", "tentative {}", run.attempt));
    }
    if let Some(ms) = run.duration_ms {
        parts.push(format_duration(ms));
    }
    if let Some(code) = run.code {
        parts.push(tr_format!("exit code {code}", "code {code}"));
    }
    let tone = match run.state {
        RunState::Succeeded => Tone::Default,
        RunState::Failed | RunState::TimedOut | RunState::Refused => Tone::Danger,
        RunState::ToVerify | RunState::Stopped | RunState::Found => Tone::Warn,
        _ => Tone::Raised,
    };
    (parts.join(" · "), tone)
}

fn last_lines(text: &str, n: usize) -> Vec<String> {
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(n)..].iter().map(|l| l.to_string()).collect()
}

/// Les lignes du panneau, avec la sortie vivante des exécutions en cours (`live`).
pub fn rows(steps: &[StepView], live: &HashMap<String, String>, owner: &str) -> Vec<StepRow> {
    steps
        .iter()
        .map(|step| {
            let spec = &step.spec;
            let approval_text = match step.approval {
                ApprovalState::Approved => tr("Approved for this project", "Approuvée pour ce projet"),
                ApprovalState::Missing => tr("Not approved. Read-only until you approve it.", "Non approuvée. Lecture seule jusqu’à votre accord."),
                ApprovalState::Changed => tr("Changed since your approval. Review it again.", "Modifiée depuis votre accord. Relisez-la."),
            }
            .to_string();
            let last = step.last.as_ref();
            let (status, status_tone) = match last.map(status_of) {
                Some((s, t)) => (Some(s), t),
                None if step.no_attempt => (Some(tr("No attempt recorded for this copy", "Aucune tentative enregistrée pour cette copie").to_string()), Tone::Warn),
                None => (None, Tone::Default),
            };
            let mut actions = Vec::new();
            let mut run_id = None;
            if step.approval != ApprovalState::Approved {
                actions.push(RowAction::Approve);
            }
            match last.map(|r| r.state) {
                Some(RunState::Starting | RunState::Running) if last.is_some_and(|r| r.owner == owner) => {
                    actions.push(RowAction::Stop);
                    run_id = last.map(|r| r.run_id.clone());
                }
                Some(RunState::Found) => {
                    actions.push(RowAction::Stop);
                    run_id = last.map(|r| r.run_id.clone());
                }
                Some(RunState::ToVerify) => {
                    actions.push(RowAction::Verified);
                    run_id = last.map(|r| r.run_id.clone());
                }
                state if step.gate.is_ok() => actions.push(match state {
                    Some(RunState::Failed | RunState::TimedOut | RunState::Stopped | RunState::Refused) => RowAction::Retry,
                    _ => RowAction::Run,
                }),
                _ => {}
            }
            let blocked = match &step.gate {
                Err(Blocked::NeedsApproval | Blocked::DefinitionChanged) | Ok(()) => None,
                Err(Blocked::AlreadyRunning { .. } | Blocked::NeedsVerification { .. }) => None,
                Err(b) => Some(b.message()),
            };
            let output = match last {
                Some(r) if r.state.is_active() => live.get(&r.run_id).map(|t| last_lines(t, OUTPUT_LINES)).unwrap_or_default(),
                Some(r) => last_lines(&r.output, OUTPUT_LINES),
                None => vec![],
            };
            StepRow {
                id: spec.id.clone(),
                label: spec.label.clone(),
                kind: spec.kind.label().into(),
                trigger: spec.trigger.label().into(),
                command: display_command(&spec.cwd, &spec.command),
                timeout: tr_format!("max {}", "max {}", format_duration(spec.timeout_secs * 1000)),
                approval: step.approval,
                approval_text,
                status,
                status_tone,
                note: last.and_then(|r| r.note.clone()),
                blocked,
                actions,
                run_id,
                no_attempt: step.no_attempt,
                output,
            }
        })
        .collect()
}

/// Le panneau d'une session.
pub struct ProjectActionsPanel {
    task_id: SharedString,
    actions: Entity<ProjectActions>,
    /// Le conteneur : dit si le focus est sur un geste du panneau.
    focus: FocusHandle,
    /// Le terminal de l'onglet, rendu par [`RETURN_KEY`].
    back: Option<FocusHandle>,
    /// US53 · Par action : l'exécution d'une autre fenêtre vue au clic sur une ligne qui montre le
    /// signal. Au clic suivant, si c'est toujours la dernière, le départ est ordinaire. Le booléen
    /// dit si la ligne invite encore à recliquer : plus après un refus ordinaire, que la notice
    /// explique déjà.
    elsewhere: HashMap<String, (String, bool)>,
    _sub: Subscription,
}

impl ProjectActionsPanel {
    /// Le panneau de `task_id` sur le store global ; ouvre la session si besoin. U53-E03 : un
    /// panneau resté muet faute de journal ([`PanelState::Silent`]) relit le journal.
    pub fn new(task_id: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        let actions = ProjectActions::global(cx);
        let task_id = task_id.into();
        let id = task_id.to_string();
        if !actions.read(cx).panels.contains_key(task_id.as_ref()) {
            actions.update(cx, |a, cx| a.open_session(&id, cx)).detach();
        } else {
            actions.update(cx, |a, cx| a.reread_silent(&id, cx));
        }
        Self::with_actions(task_id, actions, cx)
    }

    /// Sur un store donné (fixture, tests).
    pub fn with_actions(task_id: impl Into<SharedString>, actions: Entity<ProjectActions>, cx: &mut Context<Self>) -> Self {
        let sub = cx.observe(&actions, |_, _, cx| cx.notify());
        Self { task_id: task_id.into(), actions, focus: cx.focus_handle().tab_stop(false), back: None, elsewhere: HashMap::new(), _sub: sub }
    }

    /// Le terminal auquel [`RETURN_KEY`] rend le focus.
    pub fn return_focus_to(&mut self, focus: FocusHandle) {
        self.back = Some(focus);
    }

    /// Le focus est-il sur un geste du panneau ?
    pub fn contains_focus(&self, window: &Window, cx: &App) -> bool {
        self.focus.contains_focused(window, cx)
    }

    fn on_key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let m = e.keystroke.modifiers;
        if e.keystroke.key == RETURN_KEY && !(m.control || m.platform || m.alt || m.shift)
            && let Some(back) = &self.back
        {
            window.focus(back, cx);
            cx.stop_propagation();
        }
    }

    /// U53-E03 · L'onglet réapparaît : un panneau resté muet faute de journal relit le journal
    /// ([`ProjectActions::reread_silent`]) ; tout autre état reste tel quel.
    pub fn shown(&mut self, cx: &mut Context<Self>) {
        let task = self.task_id.to_string();
        self.actions.update(cx, |a, cx| a.reread_silent(&task, cx));
    }

    /// Le store suivi (le montage l'observe pour montrer ou retirer le panneau).
    pub fn actions(&self) -> &Entity<ProjectActions> {
        &self.actions
    }

    /// Y a-t-il quelque chose à montrer au-dessus du terminal ? Oui quand la copie est lue et a
    /// une définition (même refusée, qui se lit), et quand Inser refuse la copie que la session
    /// annonce (U53-E01 : sur place contradictoire, worktree qui est le projet) : le motif se lit.
    /// U53-E03 : de même quand le journal ne dit toujours pas où est la copie après l'attente de
    /// sa création ([`PanelState::Silent`]).
    /// Lecture en cours, hôte indisponible, racines incertaines ou copie sans
    /// `.inser/actions.json` : rien n'est monté.
    pub fn has_content(&self, cx: &App) -> bool {
        let store = self.actions.read(cx);
        let task = self.task_id.as_ref();
        match store.panels.get(task) {
            Some(PanelState::Ready) => store.copies.get(task).is_some_and(|c| !c.absent),
            Some(PanelState::Refused(_) | PanelState::Silent) => true,
            _ => false,
        }
    }

    fn gesture(&mut self, action: RowAction, action_id: String, run_id: Option<String>, no_attempt: bool, cx: &mut Context<Self>) {
        let task = self.task_id.to_string();
        if no_attempt && matches!(action, RowAction::Run | RowAction::Retry) {
            let seen = self.elsewhere.get(&action_id).map(|(run, _)| run.clone());
            let result = self.actions.update(cx, |a, cx| a.run_unrecorded(&task, &action_id, seen.as_deref(), cx));
            match result {
                Err(Blocked::StartedElsewhere { run_id }) => {
                    self.elsewhere.insert(action_id, (run_id, true));
                }
                Ok(_) => {
                    self.elsewhere.remove(&action_id);
                }
                // Refus ordinaire, montré par la notice du store.
                Err(_) => {
                    if let Some((_, again)) = self.elsewhere.get_mut(&action_id) {
                        *again = false;
                    }
                }
            }
            cx.notify();
            return;
        }
        self.actions.update(cx, |a, cx| {
            // Les refus sont montrés par la notice du store.
            let _ = match (action, run_id) {
                (RowAction::Approve, _) => a.approve(&task, &action_id, cx),
                (RowAction::Run | RowAction::Retry, _) => a.run(&task, &action_id, cx).map(|_| ()).map_err(|b| b.message()),
                (RowAction::Stop, Some(run)) => a.stop(&task, &run, cx),
                (RowAction::Verified, Some(run)) => a.acknowledge(&task, &run, cx),
                _ => Ok(()),
            };
        });
    }
}

impl Render for ProjectActionsPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let task = self.task_id.to_string();
        let store = self.actions.read(cx);
        let panel = store.panels.get(&task).cloned();
        let copy = store.copies.get(&task);
        let owner = store.owner().to_string();
        let title = tr("Project actions", "Actions du projet");
        let mut root = div()
            .id("project-actions")
            .role(gpui_kit::Role::Region)
            .aria_label(title)
            .flex()
            .flex_col()
            .gap(px(8.0))
            .px(px(12.0))
            .py(px(8.0))
            .text_size(typography::scaled(size::XS, cx))
            .text_color(t.fg_muted)
            .child(div().id("project-actions-title").role(gpui_kit::Role::Heading).aria_label(title).text_color(t.fg).child(title).test_support());
        let label = |id: &'static str, text: String, color| {
            div().id(id).role(gpui_kit::Role::Label).aria_label(text.clone()).text_color(color).child(text).test_support()
        };
        match (panel, copy) {
            (Some(PanelState::Error(e) | PanelState::Refused(e)), _) => root = root.child(label("project-actions-error", e, t.diag_error)),
            (Some(PanelState::Silent), _) => root = root.child(label("project-actions-error", silent_journal(), t.diag_error)),
            (Some(PanelState::Ready), Some(copy)) => {
                let copy_text = tr_format!("Copy: {}", "Copie : {}", copy.copy);
                root = root.child(
                    div()
                        .id("project-actions-copy")
                        .role(gpui_kit::Role::Label)
                        .aria_label(copy_text.clone())
                        .truncate()
                        .text_role(typography::CODE_INLINE, cx)
                        .text_color(t.fg_faint)
                        .child(copy_text)
                        .test_support(),
                );
                if copy.absent {
                    root = root.child(label(
                        "project-actions-absent",
                        tr("This copy has no .inser/actions.json file. Nothing can run.", "Cette copie n’a pas de fichier .inser/actions.json. Rien ne peut partir.").into(),
                        t.fg_faint,
                    ));
                }
                if let Some(e) = &copy.definition_error {
                    let text = tr_format!("{e} The definition can only be read.", "{e} La définition se lit seulement.");
                    root = root.child(label("project-actions-definition-error", text, t.diag_error));
                }
                if let Some(n) = &copy.notice {
                    root = root.child(label("project-actions-notice", n.clone(), t.diag_warning));
                }
                let steps = store.steps(&task);
                let list = rows(&steps, &copy.live, &owner);
                let mut items = div().id("project-actions-list").role(gpui_kit::Role::List).flex().flex_col().gap(px(6.0));
                for mut row in list {
                    if row.no_attempt && let Some((_, again)) = self.elsewhere.get(&row.id) {
                        row.status = Some(started_elsewhere());
                        if *again {
                            row.blocked = Some(Blocked::StartedElsewhere { run_id: String::new() }.message());
                        }
                    }
                    items = items.child(self.render_row(row, &t, cx));
                }
                root = root.child(items);
            }
            _ => root = root.child(label("project-actions-loading", tr("Reading project actions…", "Lecture des actions du projet…").into(), t.fg_faint)),
        }
        // Tab suit l'ordre de la fenêtre (aucune boucle) ; Échap rend le focus au terminal.
        root.track_focus(&self.focus).tab_stop(false).on_key_down(cx.listener(Self::on_key_down))
    }
}

impl ProjectActionsPanel {
    fn render_row(&self, row: StepRow, t: &inser_ui::tokens::Tokens, cx: &mut Context<Self>) -> impl IntoElement {
        let id = row.id.clone();
        let entity = cx.entity();
        let mut buttons = div().flex().flex_none().gap(px(4.0));
        for action in row.actions.iter().copied() {
            let (action_id, run_id, no_attempt, entity) = (id.clone(), row.run_id.clone(), row.no_attempt, entity.clone());
            let text = action.label(row.approval);
            let title = match action {
                RowAction::Approve => tr_format!("Allow exactly: {}", "Autoriser exactement : {}", row.command),
                _ => text.to_string(),
            };
            let tone = match action {
                RowAction::Stop => Tone::Danger,
                RowAction::Approve if row.approval == ApprovalState::Changed => Tone::Warn,
                _ => Tone::Default,
            };
            buttons = buttons.child(
                Button::new(SharedString::from(action.element_id(&id)))
                    .tone(tone)
                    .label(text)
                    .name(format!("{text} · {}", row.label))
                    .title(title)
                    .on_click(move |_, _, cx| {
                        let (action_id, run_id) = (action_id.clone(), run_id.clone());
                        entity.update(cx, |panel, cx| panel.gesture(action, action_id, run_id, no_attempt, cx));
                    }),
            );
        }
        let status_color = match row.status_tone {
            Tone::Danger => t.diag_error,
            Tone::Warn => t.diag_warning,
            _ => t.fg_muted,
        };
        div()
            .id(SharedString::from(format!("project-action-{id}")))
            .role(gpui_kit::Role::ListItem)
            .aria_label(row.label.clone())
            .flex()
            .flex_col()
            .gap(px(2.0))
            .py(px(4.0))
            .border_b_1()
            .border_color(t.divider)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().min_w_0().flex_1().truncate().text_color(t.fg).child(row.label.clone()))
                    .child(div().flex_none().text_color(t.fg_faint).child(format!("{} · {} · {}", row.kind, row.trigger, row.timeout)))
                    .child(buttons),
            )
            .child(
                div()
                    .id(SharedString::from(format!("project-action-command-{id}")))
                    .role(gpui_kit::Role::Label)
                    .aria_label(row.command.clone())
                    .text_role(typography::CODE_INLINE, cx)
                    .text_color(t.fg_soft)
                    .child(row.command.clone())
                    .test_support(),
            )
            .child(
                div()
                    .id(SharedString::from(format!("project-action-approval-{id}")))
                    .role(gpui_kit::Role::Label)
                    .aria_label(row.approval_text.clone())
                    .text_color(if row.approval == ApprovalState::Approved { t.fg_faint } else { t.diag_warning })
                    .child(row.approval_text.clone())
                    .test_support(),
            )
            .when_some(row.status.clone(), |d, status| {
                d.child(
                    div()
                        .id(SharedString::from(format!("project-action-status-{id}")))
                        .role(gpui_kit::Role::Status)
                        .aria_label(status.clone())
                        .text_color(status_color)
                        .child(status)
                        .test_support(),
                )
            })
            .when_some(row.note.clone(), |d, note| d.child(div().text_color(t.fg_faint).child(note)))
            .when_some(row.blocked.clone(), |d, blocked| {
                d.child(
                    div()
                        .id(SharedString::from(format!("project-action-blocked-{id}")))
                        .role(gpui_kit::Role::Label)
                        .aria_label(blocked.clone())
                        .text_color(t.diag_warning)
                        .child(blocked)
                        .test_support(),
                )
            })
            .when(!row.output.is_empty(), |d| {
                d.child(
                    div()
                        .id(SharedString::from(format!("project-action-output-{id}")))
                        .role(gpui_kit::Role::Log)
                        .aria_label(tr("Output", "Sortie"))
                        .text_role(typography::CODE_INLINE, cx)
                        .text_color(t.fg_faint)
                        .children(row.output.iter().map(|l| div().child(l.clone())))
                        .test_support(),
                )
            })
    }
}

// --- Fixture de recette -----------------------------------------------------------------------

/// Session de la fixture.
pub const FIXTURE_TASK: &str = "fixture-project-actions";

/// Hôte de la fixture : définitions fixes, aucun processus ; un départ reste « en cours » avec
/// deux lignes de sortie, un arrêt le termine.
struct FixtureHost {
    specs: Vec<ActionSpec>,
    senders: std::cell::RefCell<HashMap<String, futures::channel::mpsc::UnboundedSender<HostEvent>>>,
}

impl ActionHost for FixtureHost {
    fn load(&self, project: String, copy: String, _: &App) -> LocalBoxFuture<'static, Result<Loaded, String>> {
        let specs = self.specs.clone();
        Box::pin(futures::future::ready(Ok(Loaded { project, copy, specs, absent: false, error: None })))
    }

    fn start(&self, launch: LaunchRequest, events: futures::channel::mpsc::UnboundedSender<HostEvent>, _: &App) -> LocalBoxFuture<'static, Result<Started, String>> {
        let _ = events.unbounded_send(HostEvent::Output("Listening on http://127.0.0.1:5173\nready in 412 ms\n".into()));
        self.senders.borrow_mut().insert(launch.run_id, events);
        Box::pin(futures::future::ready(Ok(Started { pid: Some(4242), marker: None })))
    }

    fn stop(&self, run_id: &str) -> bool {
        let stopped = Finish::from_end(EndKind::Stopped, None, 2_300, String::new(), false);
        self.senders.borrow_mut().remove(run_id).is_some_and(|tx| tx.unbounded_send(HostEvent::Finished(stopped)).is_ok())
    }

    fn probe(&self, _: u32, _: i64) -> ProbeState {
        ProbeState::Unknown
    }

    fn stop_found(&self, _: u32, _: i64) -> Result<(), String> {
        Err(tr("Fixture: no process.", "Fixture : aucun processus.").into())
    }
}

fn fixture_spec(id: &str, label: &str, kind: StepKind, trigger: StepTrigger, deps: &[&str], command: &[&str]) -> ActionSpec {
    ActionSpec {
        id: id.into(),
        label: label.into(),
        kind,
        trigger,
        depends_on: deps.iter().map(|d| d.to_string()).collect(),
        fingerprint: format!("fixture-{id}-2"),
        command: command.iter().map(|c| c.to_string()).collect(),
        cwd: ".".into(),
        timeout_secs: 600,
    }
}

/// Fixture rendable pour la recette visuelle (coordinateur) : une copie et six étapes dans des
/// états distincts (réussie, en échec avec sortie, en cours, bloquée par dépendance, modifiée
/// depuis l'accord, non approuvée). Stockage en mémoire, aucun processus, rien d'écrit sur le
/// disque. Ouvrir ensuite `ProjectActionsPanel::with_actions(FIXTURE_TASK, store, cx)`.
pub fn fixture(cx: &mut App) -> (Entity<ProjectActions>, Task<Result<(), String>>) {
    let specs = vec![
        fixture_spec("setup", "Install dependencies", StepKind::Setup, StepTrigger::Create, &[], &["bun", "install", "--frozen-lockfile"]),
        fixture_spec("test", "Unit tests", StepKind::Test, StepTrigger::Manual, &["setup"], &["bun", "test", "./src"]),
        fixture_spec("serve", "Dev server", StepKind::Run, StepTrigger::Manual, &["setup"], &["bun", "run", "dev", "--port", "5173"]),
        fixture_spec("e2e", "End-to-end tests", StepKind::Test, StepTrigger::Manual, &["test"], &["bun", "e2e/run.ts"]),
        fixture_spec("lint", "Lint", StepKind::Test, StepTrigger::Manual, &[], &["bunx", "eslint", "."]),
        fixture_spec("cleanup", "Stop containers", StepKind::Cleanup, StepTrigger::Close, &[], &["docker", "compose", "down"]),
    ];
    let host = Rc::new(FixtureHost { specs: specs.clone(), senders: Default::default() });
    // Toute session ouverte sur ce store (recette) garde son journal en mémoire.
    let memory = inser_agents::persist::Storage::memory();
    let store = cx.new(|_| {
        let mut a = ProjectActions::new(host);
        a.use_storage(memory.clone());
        a
    });
    let roots = SessionRoots { project: "/Users/dev/projets/app".into(), copy: "/Users/dev/.inser/worktrees/app-essai-b".into(), worktree: true };
    let opened = store.update(cx, |a, cx| a.open_in(FIXTURE_TASK, roots, memory, cx));
    let seeded = store.downgrade();
    let task = cx.spawn(async move |cx| {
        opened.await?;
        seeded
            .update(cx, |a, cx| {
                for id in ["setup", "test", "serve", "e2e"] {
                    a.approve(FIXTURE_TASK, id, cx)?;
                }
                // « lint » a été approuvé dans une version précédente.
                let copy = a.copies.get_mut(FIXTURE_TASK).ok_or_else(|| "fixture".to_string())?;
                let old = ActionSpec { fingerprint: "fixture-lint-1".into(), ..specs[4].clone() };
                copy.ledger.approve(&old, 0)?;
                let path = copy.copy.clone();
                let begin = |copy: &mut inser_agents::review::terminals::project_actions::CopyActions, i: usize, key: &str| {
                    copy.ledger.begin(&path, &specs[i], &specs, &TriggerEvent::manual(key), 0).map_err(|b| b.message())
                };
                let setup = begin(copy, 0, "f1")?;
                copy.ledger.finish(&setup.run_id, Finish::from_end(EndKind::Exited, Some(0), 18_400, "Resolved 412 packages\nDone in 18.4s\n".into(), false), 1)?;
                let test = begin(copy, 1, "f2")?;
                let out = "src/api.test.ts:\n✓ lists items\n✗ creates an item\n  expected 201, received 500\n1 pass, 1 fail\n";
                copy.ledger.finish(&test.run_id, Finish::from_end(EndKind::Exited, Some(1), 3_200, out.into(), false), 2)?;
                a.run(FIXTURE_TASK, "serve", cx).map_err(|b| b.message())?;
                Ok(())
            })
            .map_err(|_| "fixture".to_string())?
    });
    (store, task)
}

/// Déclencheur de la recette native : `INSER_PROJECT_ACTIONS_RECIPE=fixture`, harness simulé.
pub const RECIPE_ENV: &str = "INSER_PROJECT_ACTIONS_RECIPE";
pub const RECIPE_VALUE: &str = "fixture";

/// Pose le store de la [`fixture`] comme store global des actions de projet : la session
/// [`FIXTURE_TASK`] montre ses six états, et toute session simulée ouverte ensuite lit les mêmes
/// définitions (non approuvées). Stockage en mémoire, aucun processus. Refusé sans le
/// déclencheur exact (`trigger`, lu dans [`RECIPE_ENV`]) ou hors du harness simulé : rien
/// n'est posé.
pub fn install_recipe(cx: &mut App, trigger: Option<&str>) -> Result<Entity<ProjectActions>, String> {
    if trigger != Some(RECIPE_VALUE) {
        return Err(tr_format!(
            "Set {RECIPE_ENV}={RECIPE_VALUE} on the simulated harness to use the project actions fixture.",
            "Définis {RECIPE_ENV}={RECIPE_VALUE} avec le harness simulé pour utiliser la fixture des actions du projet."
        ));
    }
    if inser_agents::harness::harness_client(cx).mock().is_none() {
        return Err(tr(
            "The project actions fixture only runs on the simulated harness.",
            "La fixture des actions du projet ne fonctionne qu’avec le harness simulé.",
        )
        .into());
    }
    let (store, seeded) = fixture(cx);
    seeded.detach();
    ProjectActions::set_global(cx, store.clone());
    Ok(store)
}

/// À appeler par `inser-app` à l'initialisation, à la place de `install_core_host` quand le
/// harness est simulé. Sans [`RECIPE_ENV`] : rien, `Ok(false)`. Posé : `Ok(true)`. Variable
/// présente mais valeur inexacte ou harness réel : refus expliqué, rien n'est posé.
pub fn install_recipe_from_env(cx: &mut App) -> Result<bool, String> {
    let Ok(trigger) = std::env::var(RECIPE_ENV) else { return Ok(false) };
    install_recipe(cx, Some(trigger.as_str())).map(|_| true)
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod mount_tests;
#[cfg(test)]
mod no_attempt_tests;
