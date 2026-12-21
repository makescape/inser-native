//! Board (`Board.tsx`) : quatre colonnes projetées de l'état termorcharness (`derive`), une carte par
//! tâche, et le compteur des tâches fermées. Clic sur une carte : ouvre ; Alt+clic : à côté.

use inser_ui::control::{Control, ControlStyle as _};
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Task, Window, div, px,
};
use inser_agents::derive::{COLUMNS, Column, DisplayState, ago, board_column, created_at, is_loose, last_activity, repo_name, shown_project, shown_title};
use inser_agents::harness::{Block, Card, ChangesState, DeltaKind, Role, TaskState, TaskView};
use inser_agents::store::{AgentsStore, ChangesSlot, TaskLog};
use inser_agents::thread::approval::card_presentation;
use inser_agents::thread::notices::describe_notice;
use inser_agents_ui::widgets::provider_icon::provider_icon;
use inser_agents_ui::widgets::status::{NOW_EVERY, column_label, status_color, tick_every};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt;
use inser_ui::metrics::GAP;
use inser_ui::primitives::Lucide;
use inser_ui::typography::{self, Typography as _};

use std::collections::HashMap;

use crate::harness_diagnostic::{HarnessDiagnostic, diagnostic_panel, show_diagnostic};
use inser_agents::harness::diagnostic::HarnessDiagnosticModel;

/// US35 : tâches et tickets qui attendent avant toute session.
pub mod backlog;
/// US36 : le filtre « À traiter », les reports et les réglages des avis.
pub mod attention;
/// US43 : les demandes d'action d'un client MCP, à décider une fois.
pub mod control_mcp;

/// Dernier texte de l'agent, en une ligne.
pub fn last_say(log: Option<&TaskLog>) -> Option<String> {
    let entries = log.map(|l| l.entries.as_slice()).unwrap_or_default();
    entries.iter().rev().filter(|e| e.role == Role::Assistant).find_map(|e| {
        e.content.iter().find_map(|b| match b {
            Block::Text { text } => Some(text.split('\n').next().unwrap_or_default().to_string()),
            _ => None,
        })
    })
}

/// Pied de carte : ce que fait la tâche, selon son état d'affichage.
pub fn activity(task: &TaskView, display: DisplayState, card: Option<&Card>, log: Option<&TaskLog>) -> String {
    match display {
        DisplayState::Needs => card.map(|c| card_presentation(c).label.into()).unwrap_or_else(|| tr("Waiting for your response", "Attend ta réponse").into()),
        DisplayState::Failed => task.error.clone().unwrap_or_else(|| tr("Failed", "Échec").into()),
        DisplayState::Working => {
            if task.state == TaskState::Starting {
                return tr("Starting…", "Démarrage…").into();
            }
            match log.and_then(|l| l.delta.as_ref()) {
                Some(d) if d.kind == DeltaKind::Reasoning => tr("Thinking…", "Réfléchit…").into(),
                Some(_) => tr("Writing…", "Écrit…").into(),
                None => tr("Working…", "Travaille…").into(),
            }
        }
        _ => {
            let last = log.and_then(|l| l.entries.last());
            if let Some(reason) = last.and_then(|e| e.content.iter().rev().find_map(|block| match block {
                Block::Notice { kind, text } if matches!(kind.as_str(), "turn.failed" | "turn.interrupted") =>
                    describe_notice(kind, text).map(|view| view.label),
                _ => None,
            })) {
                return reason;
            }
            last_say(log).unwrap_or_else(|| tr("Waiting for instructions", "En attente de consigne").into())
        }
    }
}

/// À la taille minimale, quatre colonnes de 100 px ne laissent qu'une lettre par titre.
/// On garde les quatre états et leur ordre, sur plusieurs rangées si nécessaire.
fn columns_per_row(room: f32, scale: f32) -> usize {
    if room >= 4.0 * 216.0 * scale {
        4
    } else if room >= 2.0 * 184.0 * scale {
        2
    } else {
        1
    }
}

pub struct Board {
    store: Entity<AgentsStore>,
    diagnostic: Entity<HarnessDiagnostic>,
    backlog: Entity<backlog::BacklogPanel>,
    attention: Entity<attention::AttentionPanel>,
    external: Entity<control_mcp::ExternalRequests>,
    closed_open: bool,
    _tick: Task<()>,
    _observe: [Subscription; 3],
}

impl Board {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        let retry = HarnessDiagnosticModel::global(cx);
        let attention_store = inser_agents::attention::AttentionStore::global(cx);
        let observe = [
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.observe(&retry, |_, _, cx| cx.notify()),
            cx.observe(&attention_store, |_, _, cx| cx.notify()),
        ];
        Self {
            store,
            diagnostic: cx.new(|cx| HarnessDiagnostic::new(window, cx)),
            backlog: cx.new(backlog::BacklogPanel::new),
            attention: cx.new(attention::AttentionPanel::new),
            external: cx.new(control_mcp::ExternalRequests::new),
            closed_open: false,
            _tick: tick_every(NOW_EVERY, cx),
            _observe: observe,
        }
    }
}

/// Une carte du Board. `origin` : « via Assistant A » pour une session créée à la demande d'un
/// client MCP (US43).
#[allow(clippy::too_many_arguments)]
fn task_card(task: &TaskView, title: String, display: Column, activity: String, engine: String, when: String, origin: Option<String>, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    let alert = display == DisplayState::Needs;
    let id = task.task_id.clone();
    let store = AgentsStore::try_global(cx);
    let mut place = if is_loose(&task.task_id, &task.repo) { tr("No project", "Sans projet").to_string() } else { shown_project(&repo_name(&task.repo)) };
    if let Some(origin) = origin {
        place = format!("{place} · {origin}");
    }
    let tip: SharedString = activity.clone().into();
    div()
        .id(SharedString::from(format!("board-card-{id}")))
        // Interrogeable par les tests d'interface ; sans effet hors tests.
        .test_support()
        .role(gpui_kit::Role::Button)
        .aria_label(title.clone())
        .aria_description(format!("{place} · {engine} · {} · {activity}", column_label(display)))
        .w_full()
        .flex_none()
        .overflow_hidden()
        .rounded(px(10.0))
        .border_1()
        .border_color(if alert { t.card_alert_line } else { t.card_line })
        .bg(if alert { t.card_alert } else { t.card })
        .cursor_pointer()
        .hover(move |s| s.border_color(if alert { t.diag_warning } else { t.card_hover }))
        .on_click(move |e, _, cx| {
            let beside = e.modifiers().alt;
            if let Some(store) = store.clone() {
                store.update(cx, |s, cx| s.open_session(&id, beside, cx));
            }
        })
        .child(
            div()
                .px(px(14.0))
                .py(px(10.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .child(div().flex_none().child(provider_icon(&task.engine, 16.0, t.fg_soft, cx)))
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .line_clamp(2)
                                .text_ellipsis()
                                .text_size(typography::scaled(typography::size::CONTROL, cx))
                                .line_height(gpui_kit::relative(typography::leading::SNUG))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(title),
                        ),
                )
                .child(
                    div()
                        .mt(px(6.0))
                        .flex()
                        .min_w_0()
                        .items_center()
                        .gap(px(6.0))
                        .text_role(typography::CAPTION_SM, cx)
                        .text_color(t.fg_muted)
                        .child(div().flex_none().child(Icon::new(Lucide::FolderGit2).with_size(px(12.0))))
                        .child(div().min_w_0().truncate().child(format!("{place} · {engine}"))),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(12.0))
                .border_t_1()
                .border_color(if alert { t.card_alert_foot } else { t.card_foot })
                .px(px(14.0))
                .py(px(8.0))
                .text_role(typography::CAPTION_SM, cx)
                .child(
                    div()
                        .id("board-card-activity")
                        .role(gpui_kit::Role::Label)
                        .aria_label(tip.clone())
                        .min_w_0()
                        .flex_1()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .font_weight(typography::rendered_weight(inser_ui::appearance::FONT_SANS, FontWeight::MEDIUM))
                        .text_color(status_color(display, &t))
                        .tooltip(move |w, cx| inser_ui::primitives::tooltip(tip.clone(), w, cx))
                        .when(display == DisplayState::Working, |d| {
                            d.child(div().flex_none().child(crate::ui::spinning("board-card-spin", Lucide::LoaderCircle, 12.0)))
                        })
                        .child(div().min_w_0().truncate().child(activity)),
                )
                .child(div().flex_none().tabular_nums().text_color(t.fg_muted).child(when)),
        )
        .into_any_element()
}

/// Les quatre colonnes du Board, toujours toutes (une colonne vide garde son en-tête et son
/// compteur), chacune de la plus récente à la plus ancienne, et le nombre de tâches fermées.
pub fn board_columns<'a>(tasks: impl IntoIterator<Item = &'a TaskView>, states: &HashMap<String, DisplayState>) -> (Vec<(Column, Vec<TaskView>)>, usize) {
    let groups = group_tasks(tasks, states, created_at);
    let columns = groups.columns.into_iter().map(|(c, items)| (c, items.into_iter().cloned().collect())).collect();
    (columns, groups.closed.len())
}

struct BoardGroups<'a> {
    columns: Vec<(Column, Vec<&'a TaskView>)>,
    closed: Vec<&'a TaskView>,
}

fn group_tasks<'a>(
    tasks: impl IntoIterator<Item = &'a TaskView>,
    states: &HashMap<String, DisplayState>,
    activity_of: impl Fn(&str) -> Option<i64>,
) -> BoardGroups<'a> {
    let mut by_column: Vec<(Column, Vec<&TaskView>)> = COLUMNS.iter().map(|c| (*c, Vec::new())).collect();
    let mut closed = Vec::new();
    for task in tasks {
        let Some(&display) = states.get(&task.task_id) else { continue };
        if display == DisplayState::Closed {
            closed.push(task);
        } else if let Some(col) = board_column(display)
            && let Some((_, list)) = by_column.iter_mut().find(|(c, _)| *c == col)
        {
            list.push(task);
        }
    }
    for list in by_column.iter_mut().map(|(_, tasks)| tasks).chain(std::iter::once(&mut closed)) {
        list.sort_by_cached_key(|t| std::cmp::Reverse(activity_of(&t.task_id)));
    }
    BoardGroups { columns: by_column, closed }
}

fn board_activity(s: &AgentsStore, task: &TaskView, column: Column) -> String {
    let id = task.task_id.as_str();
    if column == DisplayState::Needs
        && let Some(question) = s.question_for(id).and_then(|q| q.questions.first())
    {
        return question.question.clone();
    }
    if column == DisplayState::Idle
        && let Some(ChangesSlot::Ready { data }) = s.changes.get(id)
        && data.state == ChangesState::Ready
    {
        if data.truncated {
            return tr("Partial preview", "Aperçu partiel").into();
        }
        let count = data.files.len();
        if count > 0 && data.checkpoint.is_some() && data.checkpoint != data.applied {
            return if count == 1 { tr("1 file to review", "1 fichier à relire").into() } else { tr_format!("{count} files to review", "{count} fichiers à relire") };
        }
    }
    activity(task, column, s.cards.values().find(|c| c.task_id == id), s.logs.get(id))
}

impl Render for Board {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Sans tâche, le Board garde ses colonnes vides ; seul un harness qui ne répond pas le remplace.
        // Sans paquet installé, il n'y a pas de panne à diagnostiquer : le Board reste affiché.
        let s = self.store.read(cx);
        if s.tasks.is_empty() && !s.link.missing_package() && show_diagnostic(cx) {
            return diagnostic_panel(&self.diagnostic, cx);
        }
        let t = *cx.tokens();
        let now = inser_agents::now_ms();
        let s = self.store.read(cx);
        let states = s.display_states();
        let since = |id: &str| last_activity(id, s.logs.get(id).map(|l| l.entries.as_slice()));
        let BoardGroups { columns: by_column, closed } = group_tasks(s.tasks.values(), &states, since);
        let nav = if s.nav_open { s.nav_width as f32 + GAP } else { 0.0 };
        let room = f32::from(window.viewport_size().width) - 2.0 * GAP - nav;
        let per_row = columns_per_row(room, inser_ui::InserTheme::get(cx).text_scale());
        let compact = per_row < COLUMNS.len();
        let stacked = per_row == 1;
        if closed.is_empty() {
            self.closed_open = false;
        }
        // « À traiter » remplace les colonnes, le backlog et le pied le temps du filtre.
        let filtering = self.attention.read(cx).filtering(cx);
        let columns: Vec<AnyElement> = by_column
            .into_iter()
            .enumerate()
            .map(|(i, (column, list))| {
                let cards: Vec<AnyElement> = list
                    .iter()
                    .map(|task| {
                        let id = &task.task_id;
                        let engine = s.engines.iter().find(|e| e.id == task.engine).map(|e| e.name.clone()).unwrap_or_else(|| task.engine.clone());
                        task_card(
                            task,
                            shown_title(&s.title_of(id)),
                            column,
                            board_activity(s, task, column),
                            engine,
                            ago(since(id), now),
                            self.external.read(cx).origin(id),
                            cx,
                        )
                    })
                    .collect();
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .min_w_0()
                    .min_h_0()
                    .w(gpui_kit::relative(1.0 / per_row as f32))
                    .when(!stacked, |d| d.h(gpui_kit::relative(per_row as f32 / COLUMNS.len() as f32)))
                    .when((i + 1) % per_row != 0, |d| d.border_r_1().border_color(t.divider))
                    .when(i >= per_row, |d| d.border_t_1().border_color(t.divider))
                    .child(
                        div()
                            .h(px(if compact { 36.0 } else { 44.0 }))
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(if compact { 6.0 } else { 10.0 }))
                            .border_b_1()
                            .border_color(t.divider)
                            .px(px(if compact { 10.0 } else { 16.0 }))
                            .child(div().flex_none().size(px(8.0)).rounded_full().bg(status_color(column, &t)))
                            .child(
                                div()
                                    .id(("board-column-title", i))
                                    .role(gpui_kit::Role::Heading)
                                    .aria_label(column_label(column))
                                    .min_w_0()
                                    .flex_1()
                                    .truncate()
                                    .text_role(typography::BOARD_SECTION_TITLE, cx)
                                    .when(compact, |d| d.text_size(typography::scaled(typography::size::CONTROL, cx)))
                                    .child(if compact && column == DisplayState::Needs { tr("Needs attention", "À traiter") } else { column_label(column) }),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(typography::scaled(typography::size::XS, cx))
                                    .tabular_nums()
                                    .text_color(t.fg_faint)
                                    .child(list.len().to_string()),
                            ),
                    )
                    .child(
                        div()
                            .id(("board-column", i))
                            .flex()
                            .flex_col()
                            .min_h_0()
                            .when(!stacked, |d| d.flex_1().overflow_y_scroll())
                            .when(stacked, |d| d.flex_none())
                            .gap(px(10.0))
                            .p(px(if compact { 8.0 } else { 12.0 }))
                            .children(cards),
                    )
                    .into_any_element()
            })
            .collect();
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .rounded(px(12.0))
            .border_1()
            .border_color(t.hairline)
            .bg(t.panel)
            .child(self.attention.clone())
            .child(self.external.clone())
            .when(!filtering, |d| d.child(self.backlog.clone()).child(
                div()
                    .id("board-columns")
                    .flex()
                    .min_h_0()
                    .flex_1()
                    .when(stacked, |d| d.flex_col().overflow_y_scroll())
                    .when(!stacked, |d| d.flex_wrap())
                    .children(columns),
            ))
            .when(!filtering && !closed.is_empty(), |d| d.child(
                div()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .border_t_1()
                    .border_color(t.divider)
                    .p(px(4.0))
                    .child(
                        div()
                            .id("board-closed")
                            .role(gpui_kit::Role::Button)
                            .aria_label(tr("Inactive tasks", "Tâches en veille"))
                            .aria_description(tr_format!("{} · Open a session to review its thread", "{} · Ouvrir une session pour relire son fil", closed.len()))
                            .aria_expanded(self.closed_open)
                            .control(Control::LG, (30.0, 6.0), cx)
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(4.0))
                            .px(px(8.0))
                            .text_size(typography::scaled(typography::size::XS, cx))
                            .text_color(t.fg_muted)
                            .cursor_pointer()
                            .hover(move |d| d.bg(t.chrome_hover).text_color(t.fg))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.closed_open = !this.closed_open;
                                cx.notify();
                            }))
                            .child(Icon::new(Lucide::Moon).with_size(px(13.0)))
                            .child(tr("Inactive tasks", "Tâches en veille"))
                            .child(div().tabular_nums().text_color(t.fg_muted).child(closed.len().to_string()))
                            .child(Icon::new(if self.closed_open { Lucide::ChevronUp } else { Lucide::ChevronDown }).with_size(px(13.0))),
                    )
                    .when(self.closed_open, |footer| {
                        footer.child(
                            div()
                                .id("board-closed-list")
                                .overflow_y_scroll()
                                .max_h(window.viewport_size().height * 0.28)
                                .children(closed.iter().map(|task| {
                                    let store = self.store.clone();
                                    let id = task.task_id.clone();
                                    let title = shown_title(&s.title_of(&id));
                                    let age = ago(since(&id), now);
                                    div()
                                        .id(SharedString::from(format!("board-closed-{id}")))
                                        .role(gpui_kit::Role::Button)
                                        .aria_label(tr_format!("Review {title}", "Relire {title}"))
                                        .flex()
                                        .items_center()
                                        .gap(px(8.0))
                                        .control(Control::XL, (32.0, 6.0), cx)
                                        .px(px(8.0))
                                        .cursor_pointer()
                                        .hover(move |d| d.bg(t.chrome_hover))
                                        .text_role(typography::SIDEBAR_ROW, cx)
                                        .on_click(move |e, _, cx| store.update(cx, |s, cx| s.open_session(&id, e.modifiers().alt, cx)))
                                        .child(provider_icon(&task.engine, 14.0, t.fg_soft, cx))
                                        .child(div().flex_1().min_w_0().truncate().child(title))
                                        .child(div().flex_none().text_role(typography::ROW_TIMESTAMP, cx).text_color(t.fg_muted).child(age))
                                })),
                        )
                    }),
            ))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_agents::harness::Entry;
    use inser_agents::store::Delta;

    fn task(state: TaskState, error: Option<&str>) -> TaskView {
        serde_json::from_value(serde_json::json!({
            "taskId": "desk-abc", "repo": "/r", "engine": "codex", "state": state, "error": error
        }))
        .expect("tâche")
    }

    fn said(text: &str) -> Entry {
        serde_json::from_value(serde_json::json!({
            "seq": 1, "tsMs": 0, "role": "assistant", "content": [{ "type": "text", "text": text }]
        }))
        .expect("entrée")
    }

    #[test]
    fn le_pied_dit_ce_que_fait_la_tache() {
        let idle = task(TaskState::Idle, None);
        assert_eq!(activity(&idle, DisplayState::Idle, None, None), "Waiting for instructions");
        let log = TaskLog { entries: vec![said("Fini.\nDétail")], delta: None, loaded: true };
        assert_eq!(activity(&idle, DisplayState::Idle, None, Some(&log)), "Fini.");
        assert_eq!(activity(&task(TaskState::Failed, Some("boum")), DisplayState::Failed, None, None), "boum");
        assert_eq!(activity(&task(TaskState::Failed, None), DisplayState::Failed, None, None), "Failed");
        assert_eq!(activity(&task(TaskState::Starting, None), DisplayState::Working, None, None), "Starting…");
        let running = task(TaskState::Running, None);
        assert_eq!(activity(&running, DisplayState::Working, None, None), "Working…");
        let thinking = TaskLog { entries: vec![], delta: Some(Delta { kind: DeltaKind::Reasoning, text: String::new() }), loaded: true };
        assert_eq!(activity(&running, DisplayState::Working, None, Some(&thinking)), "Thinking…");
        let writing = TaskLog { entries: vec![], delta: Some(Delta { kind: DeltaKind::Text, text: String::new() }), loaded: true };
        assert_eq!(activity(&running, DisplayState::Working, None, Some(&writing)), "Writing…");
        assert_eq!(activity(&running, DisplayState::Needs, None, None), "Waiting for your response");
    }

    #[test]
    fn les_colonnes_repassent_sur_plusieurs_rangees_selon_la_place_reelle() {
        assert_eq!(columns_per_row(986.0, 1.0), 4);
        assert_eq!(columns_per_row(718.0, 1.0), 2);
        assert_eq!(columns_per_row(422.0, 1.0), 2);
        assert_eq!(columns_per_row(422.0, 1.25), 1);
        assert_eq!(columns_per_row(315.0, 1.0), 1);
    }

    #[test]
    fn activite_recente_prioritaire_et_archive_absente_meme_du_compteur() {
        let mut tasks: Vec<_> = (0..4).map(|_| task(TaskState::Idle, None)).collect();
        for (i, task) in tasks.iter_mut().enumerate() {
            task.task_id = format!("desk-179593200000{i}-test");
        }
        let states = HashMap::from([
            (tasks[0].task_id.clone(), DisplayState::Idle),
            (tasks[1].task_id.clone(), DisplayState::Idle),
            (tasks[2].task_id.clone(), DisplayState::Closed),
        ]);
        let groups = group_tasks(tasks.iter(), &states, |id| {
            if id == tasks[0].task_id { Some(1795933000000) } else { created_at(id) }
        });
        assert_eq!(groups.closed, [&tasks[2]]);
        assert_eq!(groups.columns[2].1, [&tasks[0], &tasks[1]]);
    }

    #[test]
    fn un_board_sans_tache_garde_ses_quatre_colonnes() {
        let (columns, closed) = board_columns(std::iter::empty(), &HashMap::new());
        assert_eq!(columns.iter().map(|(c, _)| *c).collect::<Vec<_>>(), COLUMNS);
        assert!(columns.iter().all(|(_, list)| list.is_empty()));
        assert_eq!(closed, 0);
    }

    #[test]
    fn chaque_tache_va_dans_sa_colonne_et_les_fermees_au_compteur() {
        let view = |id: &str| -> TaskView {
            serde_json::from_value(serde_json::json!({ "taskId": id, "repo": "/r", "engine": "codex", "state": "idle" })).expect("tâche")
        };
        let tasks = [view("desk-1795932000000-a"), view("desk-1795933000000-b"), view("desk-1795934000000-c")];
        let states = HashMap::from([
            ("desk-1795932000000-a".to_string(), DisplayState::Needs),
            ("desk-1795933000000-b".to_string(), DisplayState::Needs),
            ("desk-1795934000000-c".to_string(), DisplayState::Closed),
        ]);
        let (columns, closed) = board_columns(tasks.iter(), &states);
        let needs: Vec<&str> = columns.iter().find(|(c, _)| *c == DisplayState::Needs).map(|(_, l)| l.iter().map(|t| t.task_id.as_str()).collect()).unwrap_or_default();
        assert_eq!(needs, ["desk-1795933000000-b", "desk-1795932000000-a"]);
        assert_eq!(columns.iter().map(|(_, l)| l.len()).sum::<usize>(), 2);
        assert_eq!(closed, 1);
    }
}

#[cfg(test)]
mod shown_names_tests {
    //! Dans la vraie vue du mode Agents (`AgentsView`,
    //! harness simulé), une session au titre et au projet trompeurs (U+202E, U+200B, U+2800) : la liste des
    //! sessions (Classique et Studio), l'arbre des projets, la carte du Board et le choix du projet de la nouvelle session
    //! les montrent sous leur forme écrite (`escape_invisible_message` pour un titre,
    //! `escape_invisible_text` pour un projet). La valeur enregistrée, cherchée et éditée reste
    //! brute. En anglais puis en français. Doubles : harness simulé, plateforme GPUI de test.

    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AnyWindowHandle, AppContext as _, Bounds, ElementId, Entity, TestAppContext, WindowBounds, WindowOptions, px, size};
    use inser_agents::compose::storage::{LocalStore, set_local_store};
    use inser_agents::harness::mock::{MockHarness, MockOptions};
    use inser_agents::harness::{Block, Entry, HarnessClient, MessageOrigin, Role, escape_invisible_message, escape_invisible_text, set_harness_client};
    use inser_agents::persist::{Storage, set_storage};
    use inser_agents::store::{AgentsStore, View};
    use inser_core::i18n::{Language, with_language};

    const ID: &str = "desk-1797700000000-c0ffee";
    const TITLE: &str = "Supprime\u{202E}eriaf\u{200B} le\u{2800} fichier\u{A0}!";
    const REPO: &str = "/synth/al\u{202E}\u{2800}\u{A0}ahp";
    const PROJECT: &str = "al\u{202E}\u{2800}\u{A0}ahp";

    fn settle(cx: &mut TestAppContext, mock: &MockHarness) {
        for _ in 0..6 {
            cx.run_until_parked();
            mock.settle();
        }
        cx.run_until_parked();
    }

    fn open(cx: &mut TestAppContext, language: Language) -> (AnyWindowHandle, MockHarness, Entity<AgentsStore>) {
        let mock = MockHarness::new(MockOptions::instant());
        let (window, store) = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, Storage::memory());
            set_local_store(cx, LocalStore::memory());
            set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
            inser_ui::mode::AppMode::set_agents(cx, true);
            inser_agents_ui::init(cx);
            with_language(language, || crate::init(cx));
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(1400.0), px(900.0)) })),
                ..Default::default()
            };
            let (window, view) = gpui_kit::open_window(options, cx, |w, cx| cx.new(|cx| crate::AgentsView::new(w, cx))).unwrap();
            (window, view.read(cx).store().clone())
        });
        settle(cx, &mock);
        store.update(cx, |s, cx| {
            s.tasks.insert(
                ID.into(),
                serde_json::from_value(serde_json::json!({ "taskId": ID, "repo": REPO, "engine": "codex", "state": "idle" })).unwrap(),
            );
            // Après accord, le premier message du client donne son titre à la session.
            let log = s.logs.entry(ID.into()).or_default();
            log.loaded = true;
            log.entries.push(Entry {
                v: 1, seq: 1, ts_ms: 1, turn: Some(1), role: Role::User, message: None,
                content: vec![Block::text(TITLE)], origin: MessageOrigin::new("Assistant\u{2800}A", "req-1"),
            });
            s.nav_open = true;
            s.context_open = false;
            s.session_grouping = inser_agents::session_list::Grouping::Project;
            cx.notify();
        });
        settle(cx, &mock);
        (window, mock, store)
    }

    fn draw(cx: &mut TestAppContext, window: AnyWindowHandle, language: Language) {
        for _ in 0..2 {
            cx.update_window(window, |_, w, cx| with_language(language, || w.render_frame(cx))).unwrap();
            cx.run_until_parked();
        }
    }

    /// (nom, description) de l'élément `id`, lus sur l'image dessinée.
    fn spoken(cx: &mut TestAppContext, window: AnyWindowHandle, id: impl Into<ElementId>) -> (String, String) {
        let id = id.into();
        cx.update_window(window, |_, w, _| {
            let e = w.find(id);
            (e.label().unwrap_or_default().to_owned(), e.description().unwrap_or_default().to_owned())
        })
        .unwrap()
    }

    fn shown_names(cx: &mut TestAppContext, language: Language) {
        let (window, mock, store) = open(cx, language);
        let (title, project) = (escape_invisible_message(TITLE), escape_invisible_text(PROJECT));
        assert!(title.contains("\\u{202E}") && title.contains("\\u{200B}") && project.contains("\\u{202E}"));
        assert!(title.contains("\\u{2800}") && project.contains("\\u{2800}"));
        // Seul le titre conserve une espace insécable.
        assert!(title.contains('\u{A0}') && project.contains("\\u{A0}"));
        // Liste des sessions et arbre des projets.
        draw(cx, window, language);
        let (name, description) = spoken(cx, window, format!("agents-session-card-{ID}"));
        assert_eq!(name, title, "liste des sessions : titre écrit ({language:?})");
        assert!(description.starts_with(&project) && !description.contains('\u{202E}'), "liste des sessions : projet écrit ({language:?}) : {description}");
        // Studio : la liste devient un arbre de projets.
        cx.update(|cx| inser_ui::appearance::set(cx, |a| a.template = inser_ui::tokens::Template::Studio));
        settle(cx, &mock);
        draw(cx, window, language);
        assert_eq!(spoken(cx, window, format!("agents-session-card-{ID}")).0, title, "Studio : titre écrit ({language:?})");
        let branch = spoken(cx, window, format!("agents-project-{}", inser_agents::search::project_key(ID, REPO))).0;
        assert_eq!(branch, with_language(language, || inser_core::tr_format!("Project {}", "Projet {}", project.clone())), "arbre des projets : projet écrit ({language:?})");
        // La recherche porte sur la valeur brute : un morceau tapé tel quel retrouve la session.
        store.update(cx, |s, cx| {
            s.session_query = "eriaf\u{200B} le".into();
            cx.notify();
        });
        draw(cx, window, language);
        assert_eq!(spoken(cx, window, format!("agents-session-card-{ID}")).0, title, "retrouvée par sa valeur brute ({language:?})");
        store.update(cx, |s, cx| {
            s.session_query.clear();
            s.view = View::Board;
            cx.notify();
        });
        // Carte du Board.
        draw(cx, window, language);
        let (name, description) = spoken(cx, window, format!("board-card-{ID}"));
        assert_eq!(name, title, "Board : titre écrit ({language:?})");
        assert!(description.starts_with(&format!("{project} · ")) && !description.contains('\u{202E}'), "Board : projet écrit ({language:?}) : {description}");
        // La palette recherche le titre brut avant de dessiner la ligne.
        cx.update(|cx| crate::palette::set_demo_query("eriaf\u{200B}".into(), cx));
        store.update(cx, |s, cx| s.set_palette_open(true, cx));
        settle(cx, &mock);
        draw(cx, window, language);
        let row = spoken(cx, window, ("agents-palette-row", 0usize));
        assert_eq!(row.0, title);
        assert!(row.1.starts_with(&project));
        store.update(cx, |s, cx| s.set_palette_open(false, cx));
        settle(cx, &mock);
        // Choix du projet de la nouvelle session.
        store.update(cx, |s, cx| {
            s.view = View::Sessions;
            s.new_session(None, cx);
        });
        settle(cx, &mock);
        draw(cx, window, language);
        cx.update_window(window, |_, w, cx| w.click("project-chip", cx)).unwrap();
        settle(cx, &mock);
        draw(cx, window, language);
        let options = cx
            .update_window(window, |_, w, _| {
                (0..64usize).map_while(|i| w.try_find(("project", i))).map(|e| (e.label().unwrap_or_default().to_owned(), e.description().unwrap_or_default().to_owned())).collect::<Vec<_>>()
            })
            .unwrap();
        assert!(options.iter().any(|(name, _)| *name == project), "choix du projet : nom écrit ({language:?}) : {options:?}");
        assert!(options.iter().all(|(name, detail)| !name.contains('\u{202E}') && !detail.contains('\u{202E}')), "aucun nom brut ({language:?}) : {options:?}");
        let index = options.iter().position(|(name, _)| *name == project).unwrap();
        cx.update_window(window, |_, w, cx| w.click(("project", index), cx)).unwrap();
        settle(cx, &mock);
        draw(cx, window, language);
        let chip = spoken(cx, window, "project-chip");
        assert_eq!(chip.0, project);
        assert!(chip.1.contains(&escape_invisible_text(REPO)));
        // Rien n'a changé à ce qui est enregistré.
        store.read_with(cx, |s, _| {
            assert_eq!(s.draft_repo.as_deref(), Some(REPO));
            assert_eq!(s.title_of(ID), TITLE, "titre enregistré brut");
            assert_eq!(s.tasks[ID].repo, REPO, "projet enregistré brut");
        });
    }

    #[gpui_kit::test]
    fn uix_a01_shown_names_in_english(cx: &mut TestAppContext) {
        shown_names(cx, Language::English);
    }

    #[gpui_kit::test]
    fn uix_a01_shown_names_in_french(cx: &mut TestAppContext) {
        shown_names(cx, Language::French);
    }
}
