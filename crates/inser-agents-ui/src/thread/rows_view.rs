//! Les lignes du fil.
//!
//! Adapté du code source de T3 Code (MIT, © 2026 T3 Tools Inc.), projet non affilié. Rendu de
//! chat/TimelineUserMessageRow.tsx, chat/TimelineAssistantRows.tsx, chat/TimelineWorkGroupRows.tsx,
//! chat/TimelineWorkEntryRow.tsx, chat/V2ItemInspector.tsx, chat/TimelineSystemDivider.tsx et
//! MessagesTimeline.tsx (TurnFoldTimelineRow), ports de `UserMessage.tsx`, `AssistantMessage.tsx`,
//! `Thinking.tsx`, `WorkGroup.tsx`, `SubAgents.tsx`, `MissionRow.tsx`, `GoalCard.tsx` et des lignes
//! de `Timeline.tsx`. Les sous-agents et missions suivent Codescape (`thread/steps.rs`,
//! `thread/mission.rs`).

use std::cell::Cell;
use std::collections::HashSet;
use std::ops::Range;
use std::rc::Rc;

use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, ElementId, FontWeight, HighlightStyle, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div, px, relative,
};
use gpui_kit::base::{Button, ElementExt as _, SelectableText, TestSupportExt as _};
use inser_agents::compose::attachments::split_attachments;
use inser_agents::compose::notes::sent::{SentNote, split_notes};
use inser_agents::harness::{GoalAction, GoalState, TaskState};
use inser_agents::review::missions::Missions;
use inser_agents::review::open::{open_agents_at, open_mission};
use inser_agents::store::{AgentsStore, lost_turn};
use inser_agents::thread::find::match_ranges;
use inser_agents::thread::agents::{AgentStatus, SubAgent, activity_line, agent_name, runner};
use inser_agents::thread::goals::{
    GoalTone, goal_actions, goal_detail, goal_message_seq, goal_objective, goal_outcome, goal_status, goal_usage, goal_without_message,
    limit_gaps, limit_label, limit_row_text,
};
use inser_agents::thread::mission::{MissionTone, WorkerSession, mission_status, node_label};
use inser_agents::thread::rows::{
    WEB_SEARCH, AgentsRow, AssistantRow, DisplayRow, FoldRow, MissionRow, NoticeRow, JOB, ToolItem, UserRow, WorkItem, WorkMode, WorkRow,
    fold_label, format_working_timer, group_summary, item_accessible_label, item_label, live_thought_line, tool_failed, work_mode,
};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt;
use inser_ui::appearance::{FONT_MONO, FONT_SANS};
use inser_ui::primitives::{Lucide, focus_ring, tooltip};
use inser_ui::typography::{self, size};

use super::goal_confirm::GoalConfirm;
use super::parts::{
    BlockLayout, BtnKind, ROW_GROUP, WorkIcon, copy_button, live_activity_row, live_activity_row_with_selection, row_frame, row_timestamp, th_button,
    work_block, work_icon, work_line,
};
use crate::syntax::{highlight, highlight_shell};
use crate::theme::{ThreadTheme, ThreadTypography as _, alpha};
use crate::widgets::chat_markdown::{ChatMarkdown, FindMark, MarkdownSelection, ReadAloudIn, Variant};
use crate::widgets::provider_icon::provider_icon;

/// Annuler et rétablir le dernier tour (US05).
pub mod turn_edit;
// Lot 05 : le groupe des sous-agents d'un appel (cohorte), dans la section sous-agents.
mod cohort;

/// US90 · « Envoyé par <client> » sous un message d'un client MCP.
pub mod origin;
/// Modifier depuis un message choisi (US06).
pub mod variant;
/// Revenir à un message, quand le harness l'annonce (`turnHistoryProtocol: 1`).
pub mod rewind;
/// Une session ouverte depuis un message d'une autre : ce que le fil en dit.
pub mod lineage;
pub mod memory_note;
/// Les remarques de revue d'un message envoyé, en puces.
mod sent_notes;
mod sent_quotes;
mod bash_plan;

#[cfg(test)]
mod work_tests;

/// Ouvre ou ferme un repli (tour, groupe, étape) : l'état vit dans le fil.
pub type Toggle = Rc<dyn Fn(&str, &mut App)>;

/// Ce que les lignes savent du fil.
#[derive(Clone)]
pub struct RowEnv {
    pub th: ThreadTheme,
    pub task_id: SharedString,
    pub open: Rc<HashSet<String>>,
    pub toggle: Toggle,
    pub now: i64,
    /// L'occurrence de la recherche montrée (Ctrl+F).
    pub find: Option<Rc<FindEnv>>,
}

/// L'occurrence de la recherche du fil : le bloc qui l'affiche (`find_blocks`), sa marque, et
/// « à montrer » tant que la liste ne l'a pas amenée à sa place.
#[derive(Debug)]
pub struct FindEnv {
    pub key: String,
    pub mark: FindMark,
    pub pending: Rc<Cell<bool>>,
}

impl RowEnv {
    fn is_open(&self, id: &str) -> bool {
        self.open.contains(id)
    }

    /// La marque de la recherche si elle tombe dans le bloc `key`.
    pub fn mark_for(&self, key: &str) -> Option<FindMark> {
        self.find.as_ref().filter(|f| f.key == key).map(|f| f.mark.clone())
    }

    fn find_for(&self, key: &str) -> Option<Rc<FindEnv>> {
        self.find.as_ref().filter(|f| f.key == key).cloned()
    }
}

/// US08 : la ligne d'un message cité rouvert, mise en évidence un instant
/// (`thread-revealed-{id}`). Un fond seul : la hauteur mesurée de la ligne ne change pas.
pub fn revealed_row(row_id: &str, content: AnyElement, th: &ThreadTheme) -> AnyElement {
    div()
        .id(SharedString::from(format!("thread-revealed-{row_id}")))
        .rounded(px(8.0))
        .bg(alpha(th.ring, 0.16))
        .child(content)
        .test_support()
        .into_any_element()
}

/// US08 : l'annonce (lecteur d'écran) du message cité montré, sans rien afficher. Masquée à la
/// façon « sr-only » : un pixel posé en haut à gauche, sans fond ni texte peint. Une taille nulle
/// la sortirait de l'arbre d'accessibilité (élément jugé invisible), d'où ce pixel.
pub fn reveal_status() -> AnyElement {
    reveal_announcement(tr("Quoted message shown", "Message cité affiché"))
}

pub(super) fn reveal_announcement(text: impl Into<SharedString>) -> AnyElement {
    div()
        .id("thread-reveal-status")
        .role(gpui_kit::Role::Status)
        .aria_label(text.into())
        .absolute()
        .top_0()
        .left_0()
        .w(px(1.0))
        .h(px(1.0))
        .overflow_hidden()
        .test_support()
        .into_any_element()
}

/// Ajoute `style` sur `range` à des surbrillances triées et disjointes (coloration syntaxique) :
/// les plages qui le chevauchent sont coupées, la partie commune prend les deux styles.
pub fn overlay_highlight(base: &[(Range<usize>, HighlightStyle)], range: Range<usize>, style: HighlightStyle) -> Vec<(Range<usize>, HighlightStyle)> {
    let mut out = Vec::with_capacity(base.len() + 2);
    let mut cursor = range.start;
    let mut placed = false;
    for (r, s) in base {
        if r.end <= range.start || r.start >= range.end {
            if !placed && r.start >= range.end {
                if cursor < range.end {
                    out.push((cursor..range.end, style));
                }
                placed = true;
            }
            out.push((r.clone(), *s));
            continue;
        }
        if r.start < range.start {
            out.push((r.start..range.start, *s));
        }
        let (from, to) = (r.start.max(range.start), r.end.min(range.end));
        if cursor < from {
            out.push((cursor..from, style));
        }
        out.push((from..to, s.highlight(style)));
        cursor = to;
        if r.end > range.end {
            if cursor < range.end {
                out.push((cursor..range.end, style));
            }
            placed = true;
            out.push((range.end..r.end, *s));
        }
    }
    if !placed && cursor < range.end {
        out.push((cursor..range.end, style));
    }
    out
}

/// Le style de l'occurrence surlignée (`::highlight(th-find)`).
fn find_style(th: &ThreadTheme) -> HighlightStyle {
    HighlightStyle { background_color: Some(alpha(th.warning, 0.45).into()), color: Some(th.foreground.into()), ..Default::default() }
}

/// Un texte brut du fil (entrée et sortie d'outil, erreur, objectif…) : sélectionnable et
/// copiable (Ctrl+C), avec l'occurrence de la recherche surlignée et amenée à l'écran.
pub fn find_text(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    styles: &[(Range<usize>, HighlightStyle)],
    find: Option<Rc<FindEnv>>,
    th: &ThreadTheme,
) -> AnyElement {
    let text: SharedString = text.into();
    let id: ElementId = id.into();
    let hit = find.as_ref().and_then(|f| {
        let ranges = match_ranges(&text, &f.mark.query);
        ranges.get(f.mark.ordinal.min(ranges.len().saturating_sub(1))).map(|&(a, b)| (a..b, f.mark.serial))
    });
    let selection = alpha(th.primary, 0.4).into();
    match hit {
        None => SelectableText::new(id, text).highlights(styles.iter().cloned()).selection_color(selection).into_any_element(),
        Some((hit, serial)) => {
            let highlights = overlay_highlight(styles, hit.clone(), find_style(th));
            // Une nouvelle demande (même occurrence) la remontre : l'élément change d'identité.
            SelectableText::new(ElementId::NamedChild(std::sync::Arc::new(id), format!("find-{serial}").into()), text)
                .highlights(highlights)
                .selection_color(selection)
                .reveal_range(hit)
                .into_any_element()
        }
    }
}

/// Un texte brut sélectionnable, sans recherche.
pub fn selectable(id: impl Into<ElementId>, text: impl Into<SharedString>, th: &ThreadTheme) -> AnyElement {
    find_text(id, text, &[], None, th)
}

/// Une ligne et son espace après elle (T3 : TimelineRowContent).
pub fn row_content(row: &DisplayRow, env: &RowEnv, window: &mut Window, cx: &mut App) -> AnyElement {
    match row {
        DisplayRow::User { row: r, time_break } => {
            // Un message `/goal <objectif>` devient la carte de l'objectif (lot A, AC-1.3).
            // Un client Bash externe peut avoir envoyé littéralement « /goal … ».
            let inner = match goal_objective(&r.text).filter(|_| !AgentsStore::global(cx).read(cx).is_bash()) {
                Some(objective) => goal_card_view(&objective, r.ts, GoalSource::Row(&r.id), env, Some(window), cx),
                None => user_message(r, env, window, cx),
            };
            // US90 · l'origine que l'hôte rend sur cette ligne, carte `/goal` comprise.
            let origin = origin::origin_caption(r.origin.as_ref(), format!("user-origin-{}", r.id).into(), &env.th, cx);
            div()
                .pb(px(env.th.message_gap()))
                .when(*time_break && r.ts > 0, |d| d.child(time_divider(r, env)))
                .child(inner)
                .children(origin)
                .into_any_element()
        }
        DisplayRow::Assistant { row, meta } => {
            // US47 : les versions de document nées de ce message, à ouvrir à sa place.
            let documents = super::timeline::document::message_documents(&env.task_id, inser_agents::thread::lineage::home_id(&row.id), &env.th, cx);
            div()
                .pb(px(if *meta { env.th.message_gap() } else { 8.0 }))
                .child(assistant_message(row, *meta, false, env, window, cx))
                .children(documents)
                .into_any_element()
        }
        DisplayRow::Work { row, live } => work_group(row, *live, env, window, cx),
        DisplayRow::Agents(r) => sub_agent_group(r, env, cx),
        DisplayRow::Mission(r) => mission_row(r, env, cx),
        DisplayRow::Working { since } => div().pb(px(6.0)).child(working_row(*since, env)).into_any_element(),
        DisplayRow::Fold(r) => div().pb(px(6.0)).child(fold_row(r, env)).into_any_element(),
        DisplayRow::Notice(r) if r.stopped() => stopped_row(r, env),
        DisplayRow::Notice(r) if lineage::is_fork(r) => lineage::fork_divider(r, env, cx).unwrap_or_else(|| system_divider(r, env)),
        DisplayRow::Notice(r) if r.notice == memory_note::PROPOSED => memory_note::note_row(r, env, cx),
        DisplayRow::Notice(r) => div().pb(px(8.0)).child(system_divider(r, env)).into_any_element(),
    }
}

// ---------- messages ----------

/// Un long message se replie à 11 rem, et seulement s'il fait au moins le double.
const FOLDED_HEIGHT_REM: f32 = 11.0;
/// Estimation (lignes) d'un message assez long pour se replier : 22 rem de 15 px × 1,6.
const TALL_LINES: usize = 15;

/// Le message est-il assez long pour se replier ? (Estimation par lignes et caractères :
/// la mesure de l'original n'existe qu'après rendu.)
pub fn tall_message(text: &str) -> bool {
    let lines: usize = text.lines().map(|l| 1 + l.chars().count() / 70).sum();
    lines >= TALL_LINES
}

/// Message de l'utilisateur : bulle alignée à droite (80 % au plus) ; au survol, l'heure et
/// « Copier le message ».
pub fn user_message(row: &UserRow, env: &RowEnv, window: &mut Window, cx: &mut App) -> AnyElement {
    let th = env.th;
    // Le dernier message : « Annuler le tour N », hors du survol (visible et atteignable au clavier).
    let undo = turn_edit::undo_action(row, env, cx);
    // Chaque message : « Modifier depuis ici » (US06), dans la rangée de l'heure et de la copie
    // (même hauteur, atteignable au clavier comme « Copier le message »).
    let edit_here = variant::edit_here_action(row, env, cx);
    // Les chemins que le harness ajoute pour les fichiers joints : des puces, hors du texte.
    let (whole, files) = split_attachments(&row.text);
    // Ses remarques de revue aussi, sous le texte. « Copier le message » rend tout.
    let (text, notes) = split_notes(row.quoted.as_ref().map_or(whole.as_str(), |q| &q.body));
    let quotes = sent_quotes::cards(row, env, window, cx);
    let chips = sent_notes::sent_notes(&row.id, &notes, !text.trim().is_empty() || !quotes.is_empty(), env, window, cx);
    let said = if text.trim().is_empty() {
        row.quoted.iter().flat_map(|m| m.quotes.iter().map(|q| q.label()))
            .chain(notes.iter().map(SentNote::label)).collect::<Vec<_>>().join(", ")
    } else {
        text.clone()
    };
    let group: &'static str = "th-user";
    let expanded_state = window.use_keyed_state(ElementId::Name(format!("user-expanded-{}", row.id).into()), cx, |_, _| false);
    let expanded = *expanded_state.read(cx);
    let tall = tall_message(&text);
    // L'occurrence de la recherche s'y trouve : le message s'affiche en entier.
    let collapsed = tall && !expanded && env.mark_for(&format!("user:{}", row.id)).is_none();
    let mut selection = None;
    let body = (!text.trim().is_empty()).then(|| {
        let mut markdown = ChatMarkdown::new(ElementId::Name(format!("user-md-{}", row.id).into()), text.clone())
            .variant(Variant::User).task(Some(env.task_id.clone())).find(env.mark_for(&format!("user:{}", row.id)));
        if text == row.text {
            selection = markdown.quote_selection(window, cx).map(|markdown| QuoteSelection { markdown, plan: None });
        }
        div()
            .child(
                div()
                    .relative()
                    .when(collapsed, |d| d.max_h(th.rem(FOLDED_HEIGHT_REM)).overflow_hidden())
                    .child(markdown)
                    .when(collapsed, |d| {
                        // Fondu du bas (le masque de T3) : un dégradé vers la bulle.
                        d.child(
                            div().absolute().bottom_0().left_0().right_0().h(th.rem(1.75)).bg(gpui_kit::linear_gradient(
                                180.0,
                                gpui_kit::linear_color_stop(alpha(th.message, 0.0), 0.0),
                                gpui_kit::linear_color_stop(th.message, 1.0),
                            )),
                        )
                    }),
            )
            .when(tall, |d| {
                let more = if expanded { tr("Show less", "Afficher moins") } else { tr("Show full message", "Afficher tout le message") };
                d.child(
                    div().mt(px(6.0)).flex().justify_end().child(
                        th_button(&th, ElementId::Name(format!("user-more-{}", row.id).into()), BtnKind::GhostMuted)
                            .aria_label(more)
                            .aria_expanded(expanded)
                            .child(more)
                            .on_click(move |_, _, cx| expanded_state.update(cx, |e, cx| {
                                *e = !*e;
                                cx.notify();
                            })),
                    ),
                )
            })
    });
    div()
        .group(group)
        .flex()
        .flex_col()
        .items_end()
        .gap(px(4.0))
        .child(
            div()
                // Le message est un groupe nommé de l'arbre d'accessibilité (pilotage, lecteurs
                // d'écran) : « Message de l'utilisateur : » puis son texte ; ses pièces jointes dedans.
                .id(ElementId::Name(format!("user-msg-{}", row.id).into()))
                .role(gpui_kit::Role::Group)
                .aria_label(message_label(tr("User message", "Message de l'utilisateur"), &said, &files))
                .relative()
                .max_w(relative(0.8))
                .min_w_0()
                .rounded(px(if th.studio { 20.0 } else { 16.0 }))
                .bg(th.message)
                .px(px(12.0))
                .py(px(if th.studio { 8.0 } else { 12.0 }))
                .text_color(th.message_fg)
                .when(!files.is_empty(), |d| d.child(sent_files(&env.task_id, &th, &files, cx)))
                .children(body)
                .children(quotes)
                .children(chips)
                .test_support(),
        )
        .child(
            div()
                .flex()
                .w_full()
                .max_w(relative(0.8))
                .items_center()
                .justify_end()
                .pr(px(4.0))
                .gap(px(8.0))
                .opacity(0.0)
                .group_hover(group, |s| s.opacity(1.0))
                .children(edit_here)
                .child(row_timestamp(&th, row.ts, true, group))
                .child(copy_button(&th, ElementId::Name(format!("user-copy-{}", row.id).into()), whole.into(), tr("Copy message", "Copier le message"), window, cx))
                .child(quote_button(&th, format!("user-quote-{}", row.id), &env.task_id, &row.id, selection, cx)),
        )
        .when_some(undo, |d, undo| d.child(div().flex().w_full().max_w(relative(0.8)).justify_end().pr(px(4.0)).child(undo)))
        .into_any_element()
}

/// Le nom accessible d'un message : `who`, puis son texte ; sans texte, ses pièces jointes.
pub fn message_label(who: &str, text: &str, files: &[inser_agents::compose::attachments::ListedFile]) -> String {
    let text = text.trim();
    if !text.is_empty() {
        return tr_format!("{who}: {text}", "{who} : {text}");
    }
    let names: Vec<&str> = files.iter().map(|f| f.name.as_str()).collect();
    if names.is_empty() { who.to_string() } else { tr_format!("{who}: {}", "{who} : {}", names.join(", ")) }
}

/// Dans le fil : les fichiers qu'un message a joints (leur nom seul, comme le harness l'a écrit).
pub fn sent_files(task: &str, th: &ThreadTheme, files: &[inser_agents::compose::attachments::ListedFile], cx: &mut App) -> AnyElement {
    div()
        .mb(px(6.0))
        .flex()
        .flex_wrap()
        .justify_end()
        .gap(px(6.0))
        .children(files.iter().map(|f| {
            let path: SharedString = f.path.clone().into();
            div()
                .id(ElementId::Name(format!("sent-{}", f.path).into()))
                .role(gpui_kit::Role::Label)
                .aria_label(tr_format!("Attachment: {}", "Pièce jointe : {}", f.name))
                .flex()
                .h(px(24.0))
                .max_w(th.rem(14.0))
                .items_center()
                .gap(px(4.0))
                .rounded(px(6.0))
                .bg(th.accent)
                .px(px(6.0))
                .text_size(th.text(size::XS))
                .tooltip(move |w, cx| tooltip(path.clone(), w, cx))
                .child(div().text_color(th.muted_fg).child(Icon::new(super::attachments::piece_icon(&f.name)).with_size(px(12.0))))
                .child(div().min_w_0().truncate().child(f.name.clone()))
                .children(super::playback::play_button(task, &f.name, &f.path, th, cx))
        }))
        .into_any_element()
}

/// Le Markdown d'une réponse, coupé par les images qu'elle montre.
fn answer_body<'a>(row: &'a AssistantRow, streaming: bool, env: &RowEnv, window: &mut Window, cx: &mut App) -> (Vec<AnyElement>, Option<QuoteSelection>, &'a str) {
    use super::images::{Part, answer_parts};
    let parts = if streaming { vec![Part::Text(row.text.clone())] } else { answer_parts(&env.task_id, row, &env.th, cx) };
    // La recherche compte les occurrences dans toute la réponse : chaque morceau prend les siennes.
    let mut mark = env.mark_for(&format!("text:{}", row.id));
    let plan = match parts.as_slice() {
        [Part::Text(text)] if !streaming => bash_plan::body(row, text, &env.task_id, &mut mark, cx),
        _ => None,
    };
    let shown = plan.as_ref().map_or(row.text.as_str(), |span| &row.text[span.clone()]);
    let mut selection = None;
    // La lecture à voix haute compte dans toute la réponse : chaque morceau sait où il y commence.
    let mut reached = 0;
    let body = parts
        .into_iter()
        .enumerate()
        .map(|(i, part)| {
            let text = match part {
                Part::Images(images) => return images,
                Part::Text(text) => text,
            };
            let intact = text == row.text;
            let text = if plan.is_some() { shown.to_owned() } else { text };
            let from = match &plan { Some(span) => Some(span.start), None => row.text[reached..].find(&text).map(|n| reached + n) };
            reached = from.map_or(reached, |from| from + text.len());
            let read = from.filter(|_| !streaming).map(|from| ReadAloudIn { task: env.task_id.clone(), row: row.id.clone().into(), from });
            let here = mark.take_if(|m| {
                let count = inser_agents::thread::find::count_matches(&text, &m.query);
                let found = m.ordinal < count;
                if !found {
                    m.ordinal -= count;
                }
                found
            });
            let id = if i == 0 { format!("assistant-md-{}", row.id) } else { format!("assistant-md-{}-{i}", row.id) };
            // Une image peut scinder la réponse. Sans correspondance exacte, garder le choix manuel.
            let mut markdown = ChatMarkdown::new(ElementId::Name(id.into()), text).streaming(streaming).task(Some(env.task_id.clone())).find(here).read_aloud(read);
            if intact {
                selection = markdown.quote_selection(window, cx).map(|markdown| QuoteSelection {
                    markdown, plan: plan.clone().map(|span| (row.text.clone(), span)),
                });
            }
            markdown.into_any_element()
        })
        .collect();
    (body, selection, shown)
}

/// Réponse de l'agent : Markdown pleine largeur ; la réponse finale d'un tour montre, au
/// survol, « Copier » et l'heure.
pub fn assistant_message(row: &AssistantRow, meta: bool, streaming: bool, env: &RowEnv, window: &mut Window, cx: &mut App) -> AnyElement {
    let th = env.th;
    let group: &'static str = "th-assistant";
    let (body, selection, shown) = answer_body(row, streaming, env, window, cx);
    div()
        // Le message est un groupe nommé de l'arbre d'accessibilité : « Message de l'agent : »
        // puis son texte.
        .id(ElementId::Name(format!("assistant-msg-{}", row.id).into()))
        .role(gpui_kit::Role::Group)
        .aria_label(message_label(tr("Agent message", "Message de l'agent"), shown, &[]))
        .group(group)
        .relative()
        .min_w_0()
        .px(px(4.0))
        .py(px(2.0))
        .children(body)
        .when(meta && !streaming, |d| {
            d.child(
                div()
                    .mt(px(6.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .opacity(if super::reading::is_read(&env.task_id, &row.id, cx) { 1.0 } else { 0.0 })
                            .group_hover(group, |s| s.opacity(1.0))
                            .child(copy_button(&th, ElementId::Name(format!("assistant-copy-{}", row.id).into()), row.text.clone().into(), tr("Copy message", "Copier le message"), window, cx))
                            .children(super::reading::read_button(&env.task_id, &row.id, &row.text, &th, cx))
                            .child(quote_button(&th, format!("assistant-quote-{}", row.id), &env.task_id, &row.id, selection, cx))
                            .child(row_timestamp(&th, row.ts, true, group)),
                    )
                    .children(rewind::response_action(row, env, group, cx)),
            )
        })
        .test_support()
        .into_any_element()
}

// ---------- activité du tour ----------

/// En-tête du tour en cours (T3 : WorkingTimelineRow) : « Travaille depuis 12s ».
pub fn working_row(since: Option<i64>, env: &RowEnv) -> AnyElement {
    let th = env.th;
    let text = match since.filter(|ts| *ts > 0) {
        Some(since) => tr_format!("Working for {}", "Travaille depuis {}", format_working_timer(since, env.now)),
        None => tr("Working…", "Travail en cours…").into(),
    };
    div()
        .border_b_1()
        .border_color(alpha(th.border, 0.6))
        .pt(px(4.0))
        .pb(px(8.0))
        .child(
            div()
                // L'état du tour, annoncé à chaque changement (« Travaille depuis 3s »).
                .id("working-status")
                .role(gpui_kit::Role::Status)
                .aria_label(text.clone())
                .flex()
                .h(px(24.0))
                .items_center()
                .px(px(4.0))
                // Méta du tour : 12 px, chiffres tabulaires (minuteur).
                .th_role(typography::META.tabular(), &th)
                .text_color(th.muted_fg)
                .child(text)
                .test_support(),
        )
        .into_any_element()
}

/// Réflexion en cours : son dernier paragraphe sur une ligne sélectionnable, sinon « Réflexion ».
pub fn thinking_row(preview: Option<&str>, th: &ThreadTheme) -> AnyElement {
    let line = preview.map(live_thought_line).unwrap_or_default();
    let selectable = !line.is_empty();
    let label = if selectable { line } else { tr("Thinking", "Réflexion").to_string() };
    let content = live_activity_row_with_selection("thinking", th, label, WorkIcon::Brain, selectable);
    work_block(BlockLayout::Standalone, content).into_any_element()
}

/// L'agent n'attend plus que ses sous-agents (T3 Code : `waitingOnSubagentsLabel`).
pub fn waiting_row(agents: usize, th: &ThreadTheme) -> AnyElement {
    let label = if agents == 1 {
        tr("Waiting on a subagent", "Attend un sous-agent").to_string()
    } else {
        tr_format!("Waiting on {agents} subagents", "Attend {agents} sous-agents")
    };
    let line = live_activity_row("waiting", th, label.clone(), WorkIcon::Bot);
    work_block(BlockLayout::Standalone, div().id("waiting-status").role(gpui_kit::Role::Status).aria_label(label).child(line)).into_any_element()
}

/// Le bouton GPUI donne le focus au clic et active son unique gestionnaire par
/// Entrée et Espace. Le fond reste visible si la liste rogne le contour.
fn work_button(id: String, label: String, expanded: bool, th: &ThreadTheme) -> Button {
    let (ring, bg) = (th.ring, th.accent);
    Button::new(ElementId::Name(id.into()))
        .accessibility_label(label)
        .aria_expanded(expanded)
        .focus_visible(move |s| s.bg(bg).shadow(vec![focus_ring(ring)]))
        .line_height(relative(typography::leading::NORMAL))
        .justify_start()
        .rounded(px(6.0))
        .cursor_pointer()
}

/// Repli d'un tour terminé : la durée du tour, chevron, heure au survol.
pub fn fold_row(row: &FoldRow, env: &RowEnv) -> AnyElement {
    let th = env.th;
    let id = row.id.clone();
    let toggle = env.toggle.clone();
    div()
        .group(ROW_GROUP)
        .border_b_1()
        .border_color(alpha(th.border, 0.6))
        .pt(px(4.0))
        .pr(px(2.0))
        .pb(px(8.0))
        .child(
            div()
                .relative()
                .flex()
                .items_center()
                .gap(px(4.0))
                .child(
                    work_button(format!("fold-{}", row.id), fold_label(row.duration_ms), row.expanded, &th)
                        .gap(px(4.0))
                        .px(px(4.0))
                        .th_role(typography::META.tabular(), &th)
                        .text_color(th.muted_fg)
                        .hover(move |s| s.text_color(th.foreground))
                        .child(fold_label(row.duration_ms))
                        .child(Icon::new(if row.expanded { Lucide::ChevronDown } else { Lucide::ChevronRight }).with_size(th.rem(0.875)))
                        .on_click(move |_, _, cx| toggle(&id, cx)),
                )
                .child(div().flex_1())
                .child(row_timestamp(&th, row.ts, false, ROW_GROUP)),
        )
        .into_any_element()
}

fn icon_of(item: &WorkItem) -> WorkIcon {
    match item {
        WorkItem::Reasoning { .. } => WorkIcon::Brain,
        WorkItem::Tool(t) if matches!(t.name.as_str(), "run_code" | "bash" | JOB) => WorkIcon::Terminal,
        WorkItem::Tool(t) if t.name == WEB_SEARCH => WorkIcon::Globe,
        WorkItem::Tool(_) => WorkIcon::Wrench,
    }
}

/// L'icône d'un groupe : celle de ses appels s'ils sont tous du même genre, sinon le marteau.
pub fn group_icon(items: &[WorkItem]) -> WorkIcon {
    let mut kinds: Vec<WorkIcon> = items.iter().filter(|i| matches!(i, WorkItem::Tool(_))).map(icon_of).collect();
    if kinds.is_empty() {
        return WorkIcon::Brain;
    }
    kinds.dedup();
    if kinds.iter().all(|k| *k == kinds[0]) { kinds[0] } else { WorkIcon::Hammer }
}

/// Un groupe de travail du fil, selon sa présentation T3 (vivant, unique, repliable).
pub fn work_group(row: &WorkRow, live: bool, env: &RowEnv, window: &mut Window, cx: &mut App) -> AnyElement {
    let th = env.th;
    let mode = work_mode(&row.items, live);
    if mode == WorkMode::Single {
        let item = &row.items[0];
        return work_block(BlockLayout::Standalone, work_entry_row(item, false, env.is_open(item.id()), env, window, cx)).into_any_element();
    }
    let expanded = env.is_open(&row.id);
    let id = row.id.clone();
    let toggle = env.toggle.clone();
    let header = if mode == WorkMode::Live {
        // La ligne vivante : la dernière étape qui attend, libellé animé.
        let pending = row
            .items
            .iter()
            .rev()
            .find(|it| matches!(it, WorkItem::Tool(t) if t.result.is_none()))
            .or(row.items.last());
        let (label, icon) = pending.map(|p| (item_label(p, true), icon_of(p))).unwrap_or((tr("Thinking", "Réflexion").into(), WorkIcon::Brain));
        let accessible_label = pending.map_or_else(|| label.clone(), |item| item_accessible_label(item, true, &label));
        work_button(format!("live-{}", row.id), accessible_label, expanded, &th)
            .min_h(px(24.0))
            .w_full()
            .child(live_activity_row(ElementId::Name(format!("live-row-{}", row.id).into()), &th, label, icon))
            .on_click(move |_, _, cx| toggle(&id, cx))
            .into_any_element()
    } else {
        let summary = group_summary(&row.items);
        work_button(format!("group-{}", row.id), summary.clone(), expanded, &th)
            .group(ROW_GROUP)
            .relative()
            .w_full()
            .min_w_0()
            .p(px(2.0))
            .child(work_line(
                &th,
                Some(work_icon(group_icon(&row.items), th.muted_fg)),
                div().truncate().child(summary).into_any_element(),
                vec![row_timestamp(&th, row.ts, false, ROW_GROUP)],
                false,
            ).w_full())
            .on_click(move |_, _, cx| toggle(&id, cx))
            .into_any_element()
    };
    let mut out = div().child(work_block(if expanded { BlockLayout::GroupHeader } else { BlockLayout::Standalone }, header));
    if expanded {
        let content = if row.items.iter().all(|it| matches!(it, WorkItem::Reasoning { .. })) {
            reasoning_trace(&row.items, false, env)
        } else {
            let opened = row.items.iter().any(|it| env.is_open(it.id()));
            let searched = env.find.as_ref().is_some_and(|f| row.items.iter().any(|it| f.key.ends_with(&format!(":{}", it.id()))));
            let last = row.items.len().saturating_sub(1);
            // Les fondus du haut et du bas (le masque de l'original) : là où la liste défile encore.
            let scroll = window
                .use_keyed_state(ElementId::Name(format!("entries-scroll-{}", row.id).into()), cx, |_, _| gpui_kit::ScrollHandle::new())
                .read(cx)
                .clone();
            let (offset, max) = (-scroll.offset().y, scroll.max_offset().y);
            let (fade_top, fade_bottom) = (offset > px(1.0), max - offset > px(1.0));
            let fade = |top: bool| {
                let (from, to) = if top { (th.background, alpha(th.background, 0.0)) } else { (alpha(th.background, 0.0), th.background) };
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .when(top, |d| d.top_0())
                    .when(!top, |d| d.bottom_0())
                    .h(th.rem(1.5))
                    .bg(gpui_kit::linear_gradient(180.0, gpui_kit::linear_color_stop(from, 0.0), gpui_kit::linear_color_stop(to, 1.0)))
            };
            div()
                .relative()
                .min_w_0()
                .child(
                    div()
                        .id(ElementId::Name(format!("entries-{}", row.id).into()))
                        .track_scroll(&scroll)
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .overflow_y_scroll()
                        .rounded(px(6.0))
                        // T3 agrandit la liste de la hauteur des étapes ouvertes ; ici, plus de plafond.
                        .when(!opened && !searched, |d| d.max_h(th.rem(18.0)))
                        .children(row.items.iter().enumerate().map(|(i, item)| {
                            entry_row(item, live && i == last, env.is_open(item.id()), env, Some((&scroll, i)), window, cx)
                        }))
                        .test_support(),
                )
                .when(fade_top, |d| d.child(fade(true)))
                .when(fade_bottom, |d| d.child(fade(false)))
                .into_any_element()
        };
        out = out.child(work_block(BlockLayout::GroupContent, content));
    }
    out.into_any_element()
}

/// Une étape : icône, libellé, heure au survol, chevron ; ouverte, ses détails.
pub fn work_entry_row(item: &WorkItem, live: bool, expanded: bool, env: &RowEnv, window: &mut Window, cx: &mut App) -> AnyElement {
    entry_row(item, live, expanded, env, None, window, cx)
}

fn entry_row(
    item: &WorkItem, live: bool, expanded: bool, env: &RowEnv, position: Option<(&gpui_kit::ScrollHandle, usize)>,
    window: &mut Window, cx: &mut App,
) -> AnyElement {
    let th = env.th;
    let failed = tool_failed(item);
    let can_expand = match item {
        WorkItem::Reasoning { text, .. } => !text.trim().is_empty(),
        WorkItem::Tool(t) => !t.code.is_empty() || t.result.is_some(),
    };
    let label = if matches!(item, WorkItem::Reasoning { .. }) && expanded { tr("Thinking", "Réflexion").to_string() } else { item_label(item, live) };
    let icon_color = if failed { alpha(th.tool_error_icon, 0.4) } else { th.muted_fg };
    let id = item.id().to_string();
    let toggle = env.toggle.clone();
    let mut trailing = vec![row_timestamp(&th, item.ts(), false, ROW_GROUP)];
    if can_expand {
        trailing.push(
            div()
                .flex_none()
                .size(px(16.0))
                .flex()
                .items_center()
                .justify_center()
                .text_color(alpha(th.muted_fg, 0.7))
                .child(Icon::new(if expanded { Lucide::ChevronDown } else { Lucide::ChevronRight }).with_size(px(12.0)))
                .into_any_element(),
        );
    }
    let head = format!("entry-head-{id}");
    let spoken = item_accessible_label(item, live, &label);
    let title = head_label(label, env.find_for(&format!("head:{id}")), &th);
    let line = work_line(&th, Some(work_icon(icon_of(item), icon_color)), div().truncate().child(title).into_any_element(), trailing, false);
    let header = if can_expand {
        let mut button = work_button(head, spoken, expanded, &th).w_full();
        if let Some((scroll, index)) = position {
            // Le groupe défile indépendamment du fil. Révéler seulement à l'arrivée
            // du focus pour laisser la molette libre ensuite.
            let key = ElementId::Name(format!("entry-focus-{id}").into());
            let state = window.use_keyed_state(key, cx, |_, cx| (cx.focus_handle(), Cell::new(false)));
            let (focus, had_focus) = state.read(cx);
            let focused = focus.is_focused(window);
            if !had_focus.replace(focused) && focused {
                scroll.scroll_to_item(index);
            }
            button = button.track_focus(focus);
        }
        button.on_click(move |_, _, cx| toggle(&id, cx)).child(line.w_full()).into_any_element()
    } else {
        // Une étape sans détail reste un libellé hors du parcours clavier.
        div().id(ElementId::Name(head.into())).role(gpui_kit::Role::Label).aria_label(spoken).child(line).test_support().into_any_element()
    };
    row_frame(ElementId::Name(format!("entry-{}", item.id()).into()), true)
        .child(header)
        .when(expanded, |d| match item {
            WorkItem::Reasoning { .. } => d.child(reasoning_trace(std::slice::from_ref(item), false, env)),
            WorkItem::Tool(tool) => d.child(div().mt(px(2.0)).mb(px(6.0)).pb(px(8.0)).child(tool_call_body(tool, live, env, window, cx))),
        })
        .into_any_element()
}

/// Le libellé d'une étape, l'occurrence de la recherche surlignée (la ligne est amenée à l'écran
/// avec sa ligne de fil ; le libellé reste un bouton, pas un texte à sélectionner).
fn head_label(label: String, find: Option<Rc<FindEnv>>, th: &ThreadTheme) -> AnyElement {
    let hit = find.and_then(|f| {
        let ranges = match_ranges(&label, &f.mark.query);
        ranges.get(f.mark.ordinal.min(ranges.len().saturating_sub(1))).map(|&(a, b)| a..b)
    });
    match hit {
        Some(hit) => gpui_kit::StyledText::new(label).with_highlights([(hit, find_style(th))]).into_any_element(),
        None => label.into_any_element(),
    }
}

/// Statut brut d'un appel en français.
pub fn status_text(status: &str) -> &str {
    match status {
        "error" => tr("error", "erreur"),
        "timed_out" => tr("timed out", "délai dépassé"),
        "crashed" => tr("crashed", "planté"),
        "memory_limit" => tr("out of memory", "mémoire épuisée"),
        "cpu_limit" => tr("CPU limit reached", "CPU épuisé"),
        "denied" => tr("denied", "refusé"),
        "interrupted" => tr("interrupted", "interrompu"),
        other => other,
    }
}

const CODE_GROUP: &str = "th-tool-code";

/// Corps d'un appel ouvert : le code, la sortie (ou l'erreur), le statut s'il n'est pas « ok ».
/// Textes sélectionnables ; l'occurrence de la recherche y est surlignée (bloc entier déplié).
pub fn tool_call_body(item: &ToolItem, live: bool, env: &RowEnv, window: &mut Window, cx: &mut App) -> AnyElement {
    let th = env.th;
    // Code et sortie d'un appel : le bloc de code du chat (mono 12 / 1,6).
    let mono = |d: gpui_kit::Div| d.th_role(typography::CODE_BLOCK, &th);
    let r = item.result.as_ref();
    let body = r.and_then(|r| r.output.clone().or_else(|| r.error.clone()));
    let mut col = mono(div().flex().flex_col().gap(px(6.0)));
    if !item.code.is_empty() {
        let code: SharedString = item.code.clone().into();
        let styles = match item.name.as_str() {
            "run_code" => highlight("python", &code, cx).to_vec(),
            "bash" => highlight_shell(&code, cx).to_vec(),
            _ => vec![],
        };
        let find = env.find_for(&format!("input:{}", item.id));
        let searched = find.is_some();
        let copy = copy_button(
            &th,
            ElementId::Name(format!("code-copy-{}", item.id).into()),
            code.clone(),
            tr("Copy code", "Copier le code"),
            window,
            cx,
        );
        // Le cadre des blocs de code des réponses ; « Copier » au survol, sans ligne d'en-tête.
        col = col.child(
            div()
                .group(CODE_GROUP)
                .relative()
                .w_full()
                .overflow_hidden()
                .rounded(px(8.0))
                .bg(alpha(th.input, 0.32))
                .child(
                    div()
                        .id(ElementId::Name(format!("code-{}", item.id).into()))
                        .when(!searched, |d| d.max_h(th.rem(16.0)))
                        .overflow_y_scroll()
                        .px(th.rem(0.9))
                        .py(th.rem(0.8))
                        .text_color(alpha(th.foreground, 0.85))
                        .child(find_text(ElementId::Name(format!("code-text-{}", item.id).into()), code, &styles, find, &th)),
                )
                .child(
                    div()
                        .absolute()
                        .top(px(6.0))
                        .right(px(6.0))
                        .rounded(px(8.0))
                        .bg(th.popover)
                        .opacity(0.0)
                        .group_hover(CODE_GROUP, |s| s.opacity(1.0))
                        .child(copy),
                ),
        );
    }
    if let Some(images) = r.map(|r| r.images).filter(|n| *n > 0) {
        let s = if images > 1 { "s" } else { "" };
        col = col.child(div().italic().text_color(th.muted_fg).child(tr_format!("{images} image{s} shown to the model", "{images} image{s} montrée{s} au modèle")));
    }
    let only_error = r.is_some_and(|r| r.error.is_some() && r.output.is_none());
    // La sortie et l'erreur forment un bloc de la recherche (`output:`) : l'occurrence est dans
    // l'une ou l'autre, dans cet ordre.
    let out_find = env.find_for(&format!("output:{}", item.id));
    let body_hits = match (&out_find, &body) {
        (Some(f), Some(b)) => match_ranges(b, &f.mark.query).len(),
        _ => 0,
    };
    let (body_find, err_find) = match out_find {
        Some(f) if f.mark.ordinal < body_hits || body_hits == 0 && only_error => (Some(f), None),
        Some(f) => {
            let mut mark = f.mark.clone();
            mark.ordinal -= body_hits;
            (None, Some(Rc::new(FindEnv { key: f.key.clone(), mark, pending: f.pending.clone() })))
        }
        None => (None, None),
    };
    let searched = body_find.is_some();
    if item.name == "bash" && body.as_deref().is_some_and(|s| !s.is_empty()) {
        // Le daemon ne journalise qu'un aperçu, même si la commande a produit davantage.
        col = col.child(div().th_role(typography::CAPTION, &th).text_color(th.muted_fg).child(tr("Output preview", "Aperçu de la sortie")));
    }
    col = match (body, r) {
        (Some(body), _) => col.child(
            div()
                .id(ElementId::Name(format!("out-{}", item.id).into()))
                .when(!searched, |d| d.max_h(th.rem(20.0)))
                .overflow_y_scroll()
                .text_color(if only_error { th.destructive } else { th.muted_fg })
                .child(find_text(ElementId::Name(format!("out-text-{}", item.id).into()), body, &[], body_find, &th)),
        ),
        (None, Some(_)) => col.child(div().italic().text_color(th.muted_fg).child(tr("No output.", "Aucune sortie."))),
        (None, None) => col.child(div().italic().text_color(th.muted_fg).child(if live { tr("In progress…", "En cours…") } else { tr("No result.", "Sans résultat.") })),
    };
    if let Some(r) = r.filter(|r| r.status != "ok" && r.status != "no_result") {
        col = col.child(div().text_color(th.destructive).child(tr_format!("status {}", "statut {}", status_text(&r.status))));
    }
    if let Some(r) = r
        && r.output.is_some()
        && let Some(err) = &r.error
    {
        col = col.child(
            div().text_color(th.destructive).child(find_text(ElementId::Name(format!("err-text-{}", item.id).into()), err.clone(), &[], err_find, &th)),
        );
    }
    col.into_any_element()
}

/// Réflexions ouvertes : Markdown (T3 : ReasoningTraceContent).
pub fn reasoning_trace(items: &[WorkItem], streaming: bool, env: &RowEnv) -> AnyElement {
    let th = env.th;
    div()
        .id(ElementId::Name(format!("trace-{}", items.first().map(|i| i.id()).unwrap_or("")).into()))
        .ml(px(28.0))
        .flex()
        .flex_col()
        .gap(px(12.0))
        // L'occurrence de la recherche s'y trouve : tout est déplié, la liste du fil la montre.
        .when(!items.iter().any(|it| env.find_for(&format!("reasoning:{}", it.id())).is_some()), |d| d.max_h(th.rem(24.0)))
        .overflow_y_scroll()
        .px(px(2.0))
        .py(px(4.0))
        .children(items.iter().filter_map(|it| match it {
            WorkItem::Reasoning { id, text, .. } => Some(
                ChatMarkdown::new(ElementId::Name(format!("reasoning-{id}").into()), text.clone())
                    .variant(Variant::Reasoning)
                    .streaming(streaming)
                    .task(Some(env.task_id.clone()))
                    .find(env.mark_for(&format!("reasoning:{id}"))),
            ),
            WorkItem::Tool(_) => None,
        }))
        .into_any_element()
}

// ---------- sous-agents et missions ----------

/// Teinte d'un statut : l'accent pour un sous-agent qui travaille, le rouge pour un incident.
fn status_tone(status: AgentStatus, th: &ThreadTheme, cx: &App) -> gpui_kit::Rgba {
    match status {
        AgentStatus::Run => cx.tokens().accent,
        AgentStatus::Done => th.muted_fg,
        AgentStatus::Err => th.destructive,
        AgentStatus::Stopped => th.muted_fg,
    }
}

/// Sa durée : figée une fois fini, qui défile tant qu'il travaille.
pub fn agent_duration(agent: &SubAgent, now: i64) -> String {
    format_working_timer(agent.started_at, agent.ended_at.unwrap_or(now))
}

/// Un sous-agent : logo du moteur, nom et dernière activité, statut, durée, chevron. Le fil et
/// l'onglet Agents la partagent (Codescape : `agent_row`).
pub fn agent_row(
    agent: &SubAgent,
    now: i64,
    th: &ThreadTheme,
    on_open: impl Fn(&SubAgent, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    named_agent_row(agent, (agent_name(agent), None), None, now, th, on_open, cx)
}

/// `meta` (lot 05) : « moteur · modèle · destination » à côté du nom, et dans son nom accessible ;
/// le modèle et la destination n'y figurent que s'ils viennent d'une source fiable.
fn named_agent_row(
    agent: &SubAgent,
    label: (String, Option<&'static str>),
    meta: Option<String>,
    now: i64,
    th: &ThreadTheme,
    on_open: impl Fn(&SubAgent, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let th = *th;
    let (name, state) = label;
    let line = activity_line(agent);
    let code = agent.activity.as_ref().is_some_and(|a| a.code);
    let tip: Option<SharedString> = (!agent.title.trim().is_empty()).then(|| runner(agent).into());
    let owned = agent.clone();
    let accent = cx.tokens().accent;
    let spoken = std::iter::once(name.clone()).chain(meta.clone()).chain(state.map(str::to_string)).collect::<Vec<_>>().join(" · ");
    Button::new(ElementId::Name(format!("agent-{}", agent.id).into()))
        .accessibility_label(spoken)
        .focus_visible(move |d| d.shadow(vec![focus_ring(accent)]))
        .line_height(relative(typography::leading::NORMAL))
        .flex()
        .min_h(px(32.0))
        .w_full()
        .items_center()
        .gap(px(10.0))
        .rounded(px(6.0))
        .px(px(10.0))
        .py(px(6.0))
        .cursor_pointer()
        .hover(move |s| s.bg(th.accent))
        .child(provider_icon(&agent.engine, 15.0, th.foreground, cx))
        .child(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .flex_1()
                .child(
                    div()
                        .flex()
                        .min_w_0()
                        .items_baseline()
                        .gap(px(6.0))
                        .child(div().min_w_0().flex_shrink_0().max_w(relative(0.6)).truncate().text_size(th.text(size::XS)).text_color(th.foreground).child(name))
                        .when_some(meta, |d, meta| d.child(div().min_w_0().flex_1().truncate().th_role(typography::CAPTION, &th).text_color(th.muted_fg).child(meta))),
                )
                .when(!line.is_empty(), |d| {
                    d.child(
                        div()
                            .truncate()
                            .th_role(typography::CAPTION, &th)
                            .text_color(th.muted_fg)
                            .when(code, |d| d.font_family(FONT_MONO))
                            .child(line),
                    )
                }),
        )
        .child(div().flex_none().th_role(typography::CAPTION, &th).text_color(status_tone(agent.status, &th, cx)).child(state.unwrap_or(agent.status.label())))
        .child(div().flex_none().th_role(typography::CAPTION.tabular(), &th).text_color(th.muted_fg).child(agent_duration(agent, now)))
        .child(div().flex_none().text_color(th.muted_fg).child(Icon::new(Lucide::ChevronRight).with_size(th.rem(0.875))))
        .when_some(tip, |d, tip| d.tooltip(move |w, cx| tooltip(tip.clone(), w, cx)))
        .on_click(move |_, _, cx| on_open(&owned, cx))
        .into_any_element()
}

/// Les sous-agents d'un appel `delegate` : un seul, sa ligne ; plusieurs, une ligne repliable
/// avec décomptes et durée (lot 05, `rows_view/cohort.rs`).
pub fn sub_agent_group(row: &AgentsRow, env: &RowEnv, cx: &App) -> AnyElement {
    cohort::cohort_group(row, env, cx)
}

/// Un appel `plan_tasks` ou `spawn_task` : une ligne qui ouvre l'onglet Mission sur cet appel.
pub fn mission_row(row: &MissionRow, env: &RowEnv, cx: &mut App) -> AnyElement {
    let th = env.th;
    let missions = Missions::global(cx);
    let store = AgentsStore::global(cx);
    let view = missions.read(cx).slot_at(&env.task_id, &row.call_id, row.turn, store.read(cx).epoch).view.clone();
    // L'état d'un travailleur seul : sa session (état, demande en attente), quand la fenêtre la connaît.
    let solo = if row.plan { None } else { view.as_ref().and_then(|v| v.nodes.first()).and_then(|n| n.task.clone()) };
    let worker = solo.and_then(|id| {
        let s = store.read(cx);
        s.tasks.get(&id).map(|t| WorkerSession { state: t.state, asking: s.waiting(&id) })
    });
    let (text, tone) = mission_status(row.plan, row.total, row.state, view.as_ref(), |node| node_label(node, worker).to_string());
    let tone = match tone {
        MissionTone::Accent => cx.tokens().accent,
        MissionTone::Danger => th.destructive,
        MissionTone::Muted => th.muted_fg,
    };
    let (task, call, turn) = (env.task_id.clone(), row.call_id.clone(), row.turn);
    let accent = cx.tokens().accent;
    work_block(
        BlockLayout::Standalone,
        div().rounded(px(8.0)).border_1().border_color(alpha(th.border, 0.7)).p(px(2.0)).child(
            Button::new(ElementId::Name(format!("mission-{}", row.id).into()))
                .accessibility_label(row.title.clone())
                .focus_visible(move |d| d.shadow(vec![focus_ring(accent)]))
                .line_height(relative(typography::leading::NORMAL))
                .flex()
                .min_h(px(32.0))
                .w_full()
                .items_center()
                .gap(px(10.0))
                .rounded(px(6.0))
                .px(px(10.0))
                .py(px(6.0))
                .cursor_pointer()
                .hover(move |s| s.bg(th.accent))
                .child(div().flex_none().text_color(th.muted_fg).child(Icon::new(if row.plan { Lucide::ListChecks } else { Lucide::Bot }).with_size(th.rem(0.875))))
                .child(div().min_w_0().flex_1().truncate().text_size(th.text(size::XS)).text_color(th.foreground).child(row.title.clone()))
                .when(!text.is_empty(), |d| d.child(div().flex_none().th_role(typography::CAPTION.tabular(), &th).text_color(tone).child(text)))
                .child(div().flex_none().text_color(th.muted_fg).child(Icon::new(Lucide::ChevronRight).with_size(th.rem(0.875))))
                .on_click(move |_, _, cx| open_mission(&task, &call, turn, cx)),
        ),
    )
    .into_any_element()
}

// ---------- objectif ----------

/// Un aperçu sans ligne du transcript ne porte aucune commande.
pub fn goal_card(objective: &str, ts: i64, env: &RowEnv, cx: &mut App) -> AnyElement {
    goal_card_view(objective, ts, GoalSource::Preview, env, None, cx)
}

/// Même aperçu dans une fenêtre.
pub fn goal_card_in(objective: &str, ts: i64, env: &RowEnv, window: &mut Window, cx: &mut App) -> AnyElement {
    goal_card_view(objective, ts, GoalSource::Preview, env, Some(window), cx)
}

enum GoalSource<'a> {
    Row(&'a str),
    Dock,
    Preview,
}

/// L'objectif courant sans message unique dans le fil se pilote au-dessus du compositeur.
pub fn goal_dock(env: &RowEnv, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    let goal = {
        let s = AgentsStore::global(cx).read(cx);
        if s.is_bash() {
            return None;
        }
        let goal = s.goals.get(env.task_id.as_ref())?.goal.clone()?;
        let log = s.logs.get(env.task_id.as_ref()).filter(|l| l.loaded)?;
        goal_without_message(&goal, &log.entries).then_some(goal)?
    };
    Some(goal_card_view(&goal.objective, goal.created_ms, GoalSource::Dock, env, Some(window), cx))
}

fn goal_card_view(objective: &str, ts: i64, source: GoalSource<'_>, env: &RowEnv, window: Option<&mut Window>, cx: &mut App) -> AnyElement {
    let th = env.th;
    let t = *cx.tokens();
    let store = AgentsStore::global(cx);
    let task_id = env.task_id.to_string();
    let (slot, epoch, offered, confirm_resume, session_settings, verdict, stop, rows) = {
        let s = store.read(cx);
        let support = s.goal_support();
        let slot = s.goals.get(&task_id).filter(|slot| {
            let Some(g) = &slot.goal else { return false };
            if g.created_ms != ts || g.objective != objective || s.is_bash() {
                return false;
            }
            match source {
                // L'identifiant entier exclut les échos et les lignes héritées d'une autre
                // session, même lorsque celles-ci sont rendues avec le contexte de la source.
                GoalSource::Row(id) => s.logs.get(&task_id).filter(|log| log.loaded)
                    .and_then(|log| goal_message_seq(g, &log.entries)).is_some_and(|seq| id == format!("{seq}:0")),
                GoalSource::Dock => true,
                GoalSource::Preview => false,
            }
        });
        let by_message = s.goal_protocol.unwrap_or(0) < 2
            && s.tasks.get(&task_id).is_some_and(|t| matches!(t.state, TaskState::Closed | TaskState::Failed));
        (
            slot.cloned(),
            s.epoch,
            support.read.is_ok() && support.control.is_ok(),
            support.define.is_ok(),
            !by_message,
            s.goal_verdict_of(&task_id),
            s.goal_stop_of(&task_id),
            s.goal_limit_rows_of(&task_id),
        )
    };
    // L'état n'appartient qu'à l'objectif en cours de la tâche : une carte plus ancienne montre son objectif.
    let goal = slot.as_ref().and_then(|s| s.goal.clone());
    let actions = goal.as_ref().filter(|_| offered).map(|g| goal_actions(g.status)).unwrap_or_default();
    let acting = slot.as_ref().and_then(|s| s.acting);
    // La reprise sous contrat complet se confirme sur l'état montré ; l'ancien transport garde
    // son bouton direct.
    let resume_state = window.filter(|_| confirm_resume && offered).zip(goal.as_ref()).map(|(w, g)| {
        let key = format!("goal-resume-{epoch}-{task_id}-{}-{ts}", g.id);
        w.use_keyed_state(ElementId::Name(key.into()), cx, |_, _| None::<GoalState>)
    });
    let key = match source {
        GoalSource::Row(id) => format!("goal-card-{ts}-{id}"),
        _ => format!("goal-card-{ts}"),
    };
    let group: &'static str = "th-goal";
    let mut card = div()
        .id(ElementId::Name(key.into()))
        .flex()
        .flex_col()
        .w(relative(0.85))
        .min_w_0()
        .gap(px(6.0))
        .rounded(px(16.0))
        .bg(th.message)
        .px(px(14.0))
        .py(px(10.0))
        .text_color(th.message_fg)
        .child(
            div()
                .flex()
                .min_w_0()
                .items_center()
                .gap(px(8.0))
                .child(div().text_color(t.accent).child(Icon::new(Lucide::Goal).with_size(th.rem(0.875))))
                .child(div().th_role(typography::SECTION_HEADER, &th).text_color(th.muted_fg).child(tr("Goal", "Objectif")))
                .when_some(goal.as_ref(), |d, g| {
                    // « Atteint » seulement avec une preuve sur la révision courante ; sinon « À vérifier ».
                    let (label, tone) = match &verdict {
                        Some(v) => goal_outcome(g, v),
                        None => {
                            let (label, tone) = goal_status(g.status);
                            (label.to_string(), tone)
                        }
                    };
                    let color = match tone {
                        GoalTone::Run => t.accent,
                        GoalTone::Ok => t.git_added,
                        GoalTone::Bad => th.destructive,
                        GoalTone::Idle => th.muted_fg,
                    };
                    d.child(
                        div()
                            .id(ElementId::Name(format!("goal-outcome-{ts}").into()))
                            .role(gpui_kit::Role::Label)
                            .aria_label(label.clone())
                            .ml_auto()
                            .flex_none()
                            .rounded_full()
                            .px(px(8.0))
                            .py(px(2.0))
                            .th_role(typography::BADGE, &th)
                            .text_color(color)
                            .bg(alpha(color, 0.15))
                            .child(label)
                            .test_support(),
                    )
                }),
        )
        .child(
            div()
                .id(ElementId::Name(format!("goal-objective-{ts}").into()))
                .role(gpui_kit::Role::Label)
                .aria_label(objective.to_string())
                .th_role(typography::CHAT_MESSAGE, &th)
                .child(selectable(ElementId::Name(format!("goal-text-{ts}").into()), objective.to_string(), &th)),
        );
    if let Some(g) = &goal {
        // Deux lignes au plus, sous la pastille d'état : pourquoi il en est là, puis ce qu'il a consommé.
        let line = |id: String, text: String, tip: Option<String>| {
            let tip = tip.map(SharedString::from);
            div()
                .id(ElementId::Name(id.into()))
                .role(gpui_kit::Role::Label)
                .aria_label(text.clone())
                .when_some(tip, |d, tip| d.aria_description(tip.clone()).tooltip(move |w, cx| tooltip(tip.clone(), w, cx)))
                .min_w_0()
                .truncate()
                .child(text)
                .test_support()
        };
        if let Some(detail) = goal_detail(g, stop.as_ref()) {
            // La raison peut être un texte du modèle : une ligne ici, entière au survol et dans le fil.
            let flat = detail.split_whitespace().collect::<Vec<_>>().join(" ");
            let text = line(format!("goal-detail-{ts}"), flat, Some(detail));
            card = card.child(text.th_role(typography::META, &th).text_color(alpha(th.foreground, 0.8)));
        }
        // Une limite que le harness n'applique pas comme demandé se lit au survol.
        let gaps = limit_gaps(&rows);
        let gaps = (!gaps.is_empty()).then(|| {
            let told = rows.iter().filter(|r| gaps.contains(&r.kind)).map(|r| {
                let value = limit_row_text(r).1;
                tr_format!("{}: {value}", "{} : {value}", limit_label(r.kind))
            });
            let told = told.collect::<Vec<_>>().join(", ");
            tr_format!("Limits the harness applies differently. {told}", "Limites que le harness applique autrement. {told}")
        });
        let usage = line(format!("goal-usage-{ts}"), goal_usage(g, env.now), gaps);
        card = card.child(usage.th_role(typography::META.tabular(), &th).text_color(th.muted_fg));
    }
    if let (Some(state), Some(g)) = (resume_state.as_ref(), goal.as_ref())
        && let Some(shown) = state.read(cx).clone().filter(|shown| shown == g)
    {
        // L'accord porte sur l'état montré : un état relu différent à la reprise est refusé.
        let (confirm_state, cancel_state) = (state.clone(), state.clone());
        let (task, store) = (env.task_id.clone(), store.clone());
        card = card.child(
            GoalConfirm::new(
                ElementId::Name(format!("goal-resume-dialog-{ts}").into()),
                shown.objective.clone(),
                move |_, cx| {
                    let shown = shown.clone();
                    confirm_state.update(cx, |s, cx| {
                        *s = None;
                        cx.notify();
                    });
                    store.update(cx, |s, cx| {
                        s.goal_card_action(&task, epoch, &shown, GoalAction::Resume, true, cx).detach();
                    });
                },
                move |_, cx| {
                    cancel_state.update(cx, |s, cx| {
                        *s = None;
                        cx.notify();
                    })
                },
            )
            .resuming(true)
            .session_settings(session_settings)
            .checks(g.checks.clone())
            .stop(stop.clone())
            .limit_rows(rows.clone()),
        );
    }
    if !actions.is_empty() {
        card = card.child(div().flex().flex_wrap().items_center().justify_end().gap(px(6.0)).children(actions.into_iter().map(|(action, label)| {
            let task = env.task_id.clone();
            let store = store.clone();
            let resume_state = resume_state.clone();
            let shown = goal.clone();
            let busy = acting.is_some();
            let text = if acting == Some(action) { format!("{label}…") } else { label.to_string() };
            // Les identifiants historiques sont indépendants du libellé affiché.
            let id = match action {
                GoalAction::Pause => "goal-Mettre en pause",
                GoalAction::Resume => "goal-Reprendre",
                GoalAction::Clear => "goal-Effacer",
            };
            th_button(&th, id, BtnKind::GhostMuted)
                .aria_label(text.clone())
                .when(busy, |d| d.opacity(0.64))
                .child(text)
                .when(!busy, |d| {
                    d.on_click(move |_, _, cx| {
                        // Contrat complet : la reprise passe par la confirmation de l'état montré.
                        if action == GoalAction::Resume
                            && let Some(state) = &resume_state
                        {
                            let shown = shown.clone();
                            state.update(cx, |s, cx| {
                                *s = shown;
                                cx.notify();
                            });
                            return;
                        }
                        if let Some(shown) = &shown {
                            store.update(cx, |s, cx| s.goal_card_action(&task, epoch, shown, action, false, cx)).detach();
                        }
                    })
                })
                .test_support()
        })));
    }
    if goal.is_some()
        && let Some(error) = slot.as_ref().and_then(|s| s.error.clone())
    {
        let task = env.task_id.clone();
        let store = store.clone();
        card = card.child(
            div()
                .flex()
                .items_start()
                .gap(px(6.0))
                .text_size(th.text(size::XS))
                .text_color(th.destructive)
                .child(div().mt(px(1.0)).child(Icon::new(Lucide::CircleAlert).with_size(th.rem(0.875))))
                .child(
                    div()
                        .id(ElementId::Name(format!("goal-error-{ts}").into()))
                        .role(gpui_kit::Role::Label)
                        .aria_label(error.clone())
                        .min_w_0()
                        .flex_1()
                        .child(error),
                )
                .child(th_button(&th, "goal-dismiss", BtnKind::GhostMuted).aria_label("OK").child("OK").on_click(move |_, _, cx| {
                    store.update(cx, |s, cx| s.dismiss_goal_error(&task, cx));
                })),
        );
    }
    div()
        .group(group)
        .flex()
        .flex_col()
        .items_end()
        .gap(px(4.0))
        .child(card)
        .child(div().pr(px(4.0)).child(row_timestamp(&th, ts, false, group)))
        .into_any_element()
}

// ---------- notices et échec ----------

/// Un tour coupé, sur une ligne du journal comme T3 Code (`run_interrupt_result`) : ce que
/// l'agent avait dit reste au-dessus, en message.
fn stopped_row(row: &NoticeRow, env: &RowEnv) -> AnyElement {
    let th = env.th;
    let said = if row.detail.is_empty() { row.label.clone() } else { format!("{} · {}", row.label, row.detail) };
    let label = div()
        .flex()
        .flex_wrap()
        .gap_x(px(4.0))
        .child(row.label.clone())
        .when(!row.detail.is_empty(), |d| d.child(div().opacity(0.7).child(row.detail.clone())))
        .into_any_element();
    let line = work_line(&th, Some(work_icon(WorkIcon::CircleStop, th.muted_fg)), label, vec![row_timestamp(&th, row.ts, false, ROW_GROUP)], true);
    let frame = row_frame(ElementId::Name(format!("notice-{}", row.id).into()), false).role(gpui_kit::Role::Label).aria_label(said);
    work_block(BlockLayout::Standalone, frame.child(line)).into_any_element()
}

/// Notice entre deux filets (T3 : TimelineSystemDivider), libellée par `describe_notice`. Le texte
/// entier du harness reste au survol ; le nom de l'événement, lui, n'est que dans le Journal.
pub fn system_divider(row: &NoticeRow, env: &RowEnv) -> AnyElement {
    let th = env.th;
    let color = if row.failed { th.destructive } else { th.muted_fg };
    let said = if row.detail.is_empty() { row.label.clone() } else { format!("{} · {}", row.label, row.detail) };
    // Le texte du harness en entier, quand il en dit plus ; jamais le nom de l'événement.
    let tip: SharedString = if row.text.is_empty() || said.contains(row.text.trim()) { said.clone().into() } else { format!("{said}\n{}", row.text).into() };
    let rule = || div().h(px(1.0)).flex_1().bg(alpha(th.border, 0.7));
    div()
        .flex()
        .min_w_0()
        .items_center()
        .gap(px(8.0))
        .py(px(8.0))
        .th_role(typography::CAPTION, &th)
        .text_color(color)
        .child(rule())
        .child(
            div()
                .id(ElementId::Name(format!("notice-{}", row.id).into()))
                .role(gpui_kit::Role::Label)
                .aria_label(said)
                .flex()
                .min_w_0()
                .overflow_hidden()
                .items_center()
                .justify_center()
                .gap(px(6.0))
                .rounded_full()
                .px(px(8.0))
                .py(px(4.0))
                .tooltip(move |w, cx| tooltip(tip.clone(), w, cx))
                .child(div().min_w_0().truncate().font_weight(typography::rendered_weight(FONT_SANS, FontWeight::MEDIUM)).child(row.label.clone()))
                .when(!row.detail.is_empty(), |d| d.child(div().max_w(th.rem(20.0)).min_w_0().truncate().opacity(0.7).child(format!("· {}", row.detail)))),
        )
        .child(rule())
        .into_any_element()
}

/// Le séparateur daté au-dessus d'un message envoyé après une pause : « Aujourd'hui à 01:30 »
/// entre deux filets, comme une notice.
fn time_divider(row: &UserRow, env: &RowEnv) -> AnyElement {
    let th = env.th;
    let label = inser_agents::thread::rows::format_time_break(row.ts, env.now);
    let rule = || div().h(px(1.0)).flex_1().bg(alpha(th.border, 0.7));
    div()
        .flex()
        .min_w_0()
        .items_center()
        .gap(px(8.0))
        .pt(px(8.0))
        .pb(px(16.0))
        .th_role(typography::CAPTION, &th)
        .text_color(th.muted_fg)
        .child(rule())
        .child(
            div()
                .id(ElementId::Name(format!("time-break-{}", row.id).into()))
                .role(gpui_kit::Role::Label)
                .aria_label(SharedString::from(tr_format!("Message sent {}", "Message envoyé {}", label.to_lowercase())))
                .flex_none()
                .px(px(8.0))
                .font_weight(typography::rendered_weight(FONT_SANS, FontWeight::MEDIUM))
                .child(label),
        )
        .child(rule())
        .into_any_element()
}

/// Échec de la session (T3 : ligne d'erreur du journal, icône et message en rouge).
pub fn task_error(message: &str, th: &ThreadTheme) -> AnyElement {
    // Liaison perdue pendant le tour : son issue est inconnue, ce n'est pas un échec constaté.
    let title = if message == lost_turn() { tr("Turn outcome unknown", "Issue du tour inconnue") } else { tr("Session failed", "Échec de la session") };
    work_block(
        BlockLayout::Standalone,
        row_frame("task-error", false)
            .child(work_line(
                th,
                Some(work_icon(WorkIcon::CircleAlert, th.destructive)),
                div().font_weight(typography::rendered_weight(FONT_SANS, FontWeight::MEDIUM)).text_color(th.destructive).child(title).into_any_element(),
                vec![],
                true,
            ))
            .child(
                div()
                    .id("task-error-message")
                    .role(gpui_kit::Role::Label)
                    .aria_label(tr_format!("{title}: {message}", "{title} : {message}"))
                    .ml(px(28.0))
                    .py(px(4.0))
                    .th_role(typography::CHAT_MESSAGE, th)
                    .text_color(alpha(th.foreground, 0.8))
                    .child(selectable("task-error-text", message.to_string(), th))
                    .test_support(),
            ),
    )
    .into_any_element()
}

/// Une session qui travaille (l'état d'un tour).
pub fn turning(state: TaskState) -> bool {
    matches!(state, TaskState::Starting | TaskState::Running)
}

struct QuoteSelection {
    markdown: MarkdownSelection,
    /// La source complète et les bornes du Markdown visible dans cette source.
    plan: Option<(String, Range<usize>)>,
}

impl QuoteSelection {
    fn selected(&self, window: &mut Window, cx: &mut App) -> Option<(&str, Range<usize>)> {
        let (shown, range) = self.markdown.selected(window, cx)?;
        let Some((source, span)) = &self.plan else { return Some((shown, range)) };
        (source.get(span.clone())? == shown).then_some((source, span.start + range.start..span.start + range.end))
    }
}

/// US08 · T042 : citer ce message dans le brouillon du même fil (sans accord, même projet) ; le
/// passage suit le circuit des citations, rien ne part avant l'envoi.
fn quote_button(th: &ThreadTheme, id: String, task_id: &str, row_id: &str, selection: Option<QuoteSelection>, cx: &App) -> impl IntoElement {
    let (task, row) = (task_id.to_string(), row_id.to_string());
    let profile = selection.as_ref().map(|_| super::excerpt_inbox::current_profile(cx));
    div()
        .id(ElementId::Name(id.into()))
        .when(selection.is_some(), |d| d.relative().keep_text_selection("quote-selection"))
        .role(gpui_kit::Role::Button)
        .aria_label(tr("Quote in message", "Citer dans le message"))
        .cursor_pointer()
        .text_color(th.muted_fg)
        .child(Icon::new(Lucide::MessageSquare).with_size(th.rem(0.875)))
        .on_click(move |_, window, cx| {
            if profile.as_ref().is_some_and(|p| super::excerpt_inbox::current_profile(cx) != *p) {
                return;
            }
            // Un message repris d'une autre session se cite ici, depuis là-bas.
            let (target, source, id) = match inser_agents::thread::lineage::kept_row(&row) {
                Some(kept) => (kept.shown_in, kept.source, kept.row),
                None => (task.as_str(), task.as_str(), row.as_str()),
            };
            let selected = selection.as_ref().and_then(|s| s.selected(window, cx));
            super::references::quote_visible_row(target, source, id, selected, cx);
        })
        .test_support()
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_agents::thread::rows::ToolResult;

    fn tool(name: &str) -> WorkItem {
        WorkItem::Tool(ToolItem { id: name.into(), ts: 0, name: name.into(), title: None, engine: false, code: String::new(), result: None })
    }

    /// Le nom accessible d'une bulle : qui parle, puis le texte ; sans texte, les fichiers joints.
    #[test]
    fn nom_accessible_d_un_message() {
        use inser_agents::compose::attachments::ListedFile;
        assert_eq!(message_label("User message", "  salut\n ", &[]), "User message: salut");
        let files = [ListedFile { name: "notes.txt".into(), path: ".termorcharness-attachments/a/notes.txt".into() }];
        assert_eq!(message_label("User message", "", &files), "User message: notes.txt");
        assert_eq!(message_label("Agent message", "", &[]), "Agent message");
    }

    #[test]
    fn icone_d_un_groupe() {
        assert_eq!(group_icon(&[WorkItem::Reasoning { id: "r".into(), ts: 0, text: String::new() }]), WorkIcon::Brain);
        assert_eq!(group_icon(&[tool("run_code"), tool("run_code")]), WorkIcon::Terminal);
        assert_eq!(group_icon(&[tool("bash")]), WorkIcon::Terminal);
        assert_eq!(group_icon(&[tool("run_code"), tool("fs.read")]), WorkIcon::Hammer);
        assert_eq!(group_icon(&[tool("fs.read")]), WorkIcon::Wrench);
    }

    #[test]
    fn statuts_en_francais() {
        assert_eq!(status_text("timed_out"), "timed out");
        assert_eq!(status_text("bizarre"), "bizarre");
        let _ = ToolResult { status: "ok".into(), output: None, error: None, images: 0 };
    }

    #[test]
    fn long_message_replie() {
        assert!(!tall_message("court"));
        assert!(tall_message(&"ligne\n".repeat(20)));
        assert!(tall_message(&"x".repeat(70 * 16)));
    }

    #[test]
    fn duree_d_un_sous_agent() {
        let a = SubAgent {
            id: "a".into(),
            engine: "codex".into(),
            engine_reported: true,
            requested: None,
            agent: String::new(),
            title: String::new(),
            status: AgentStatus::Done,
            started_at: 0,
            ended_at: Some(5_000),
            activity: None,
        };
        assert_eq!(agent_duration(&a, 99_000), format_working_timer(0, 5_000));
    }

    struct RevealRoot;

    impl gpui_kit::Render for RevealRoot {
        fn render(&mut self, _: &mut gpui_kit::Window, _: &mut gpui_kit::Context<Self>) -> impl IntoElement {
            div().relative().size_full().child(div().child("Message 7")).child(reveal_status())
        }
    }

    /// Recette I28-A04 : l'annonce du message cité est exposée (taille non nulle, visible pour
    /// l'arbre d'accessibilité) sans rien peindre ni déplacer, en anglais et en français.
    #[gpui_kit::test]
    fn annonce_du_message_cite_exposee(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::AppContext as _;
        use gpui_kit::test::TestWindowExt as _;
        let (window, _) = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            gpui_kit::open_window(Default::default(), cx, |_, cx| cx.new(|_| RevealRoot)).unwrap()
        });
        cx.update_window(window, |_, w, cx| {
            for (language, text) in [(inser_core::i18n::Language::English, "Quoted message shown"), (inser_core::i18n::Language::French, "Message cité affiché")] {
                inser_core::i18n::with_language(language, || {
                    w.render_frame(cx);
                    let status = w.find("thread-reveal-status");
                    assert_eq!(status.role(), Some(gpui_kit::Role::Status));
                    assert_eq!(status.label(), Some(text));
                    assert!(status.visible(), "exposée à l'accessibilité : {:?}", status.bounds());
                    assert!(status.bounds().size.width <= px(1.0) && status.bounds().size.height <= px(1.0), "rien d'apparent");
                });
            }
        })
        .unwrap();
    }
}
