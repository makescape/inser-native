//! Du transcript aux lignes du fil (port de `thread/rows.ts`) — adapté du code source de T3 Code
//! (MIT, © 2026 T3 Tools Inc.), projet non affilié : `MessagesTimeline.logic.ts`,
//! `work-log/presentation.ts`, `TimelineWorkGroupRows.logic.ts`, `orchestrationTimingCopy.ts`.
//!
//! Messages, groupes d'appels d'outils (work log), notices ; un tour terminé replie son travail
//! derrière « A travaillé pendant… », le tour en cours s'ouvre sur « Travaille depuis… ». Pur.

use inser_core::i18n::tr;
use inser_core::tr_format;

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use chrono::{Datelike, Local, TimeZone, Timelike};
use regex::Regex;
use serde_json::Value;

use super::agents::{SubAgent, turn_delegate_groups};
use super::mission::{CallState, bare_tool, call_title, is_mission_tool, planned_total};
use super::notices::{Restores, describe_notice, failed_job};
use crate::harness::{Block, Entry, Executor, ImageRef, MessageKind, MessageOrigin, Role};

/// Résultat d'un appel d'outil (`tool_result`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolResult {
    pub status: String,
    pub output: Option<String>,
    pub error: Option<String>,
    pub images: usize,
}

/// Un appel d'outil : une cellule `run_code`, un outil natif.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolItem {
    pub id: String,
    pub ts: i64,
    pub name: String,
    /// Intention de la commande Bash, distincte de la commande copiable.
    pub title: Option<String>,
    /// Lancé par le moteur (et non par le noyau).
    pub engine: bool,
    /// Code d'un `run_code`, commande Bash, sinon l'entrée en JSON.
    pub code: String,
    /// `None` : l'outil n'a pas encore répondu.
    pub result: Option<ToolResult>,
}

/// Une étape de travail : réflexion ou appel d'outil.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkItem {
    Reasoning { id: String, ts: i64, text: String },
    Tool(ToolItem),
}

impl WorkItem {
    pub fn id(&self) -> &str {
        match self {
            WorkItem::Reasoning { id, .. } => id,
            WorkItem::Tool(t) => &t.id,
        }
    }
    pub fn ts(&self) -> i64 {
        match self {
            WorkItem::Reasoning { ts, .. } => *ts,
            WorkItem::Tool(t) => t.ts,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserRow {
    /// La présentation provient d’un reçu local vérifié. Le texte du journal reste intégral.
    pub quoted: Option<std::sync::Arc<crate::compose::references::sent::QuotedMessage>>,
    pub id: String,
    pub ts: i64,
    pub text: String,
    /// US90 · le client MCP qui a envoyé ce message, tel que l'hôte le rend sur sa ligne
    /// (`Entry.origin`) ; jamais déduit du texte, du rang ou d'un autre message.
    pub origin: Option<MessageOrigin>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssistantRow {
    pub id: String,
    pub ts: i64,
    pub text: String,
    /// Message de progression (`termorcharness.say` en cours de tour).
    pub progress: bool,
    /// Sur la dernière réponse du tour : les images que l'agent s'est montrées (`orcharness.show`,
    /// figures matplotlib), la dernière fois que chacune l'a été. Vues si la réponse n'en nomme pas.
    pub shown: Vec<ImageRef>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkRow {
    pub id: String,
    pub ts: i64,
    pub items: Vec<WorkItem>,
}

/// Les sous-agents d'un appel `delegate`, à la place de l'appel ; ceux des appels qui le suivent
/// sans rien entre eux le rejoignent (`call_id` reste celui du premier).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentsRow {
    pub turn: Option<u32>,
    pub id: String,
    pub ts: i64,
    pub call_id: String,
    pub agents: Vec<SubAgent>,
}

/// Un appel `spawn_task` ou `plan_tasks`, à la place de l'appel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MissionRow {
    pub id: String,
    pub ts: i64,
    pub call_id: String,
    pub turn: Option<i64>,
    pub plan: bool,
    pub title: String,
    pub total: usize,
    pub state: CallState,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoticeRow {
    pub id: String,
    pub ts: i64,
    /// `kind` du harness.
    pub notice: String,
    /// Texte brut (survol, diagnostic).
    pub text: String,
    pub failed: bool,
    pub label: String,
    pub detail: String,
    /// La notice de départ d'un tour d'objectif et sa dernière réponse, si elle existe.
    pub(crate) goal_turn: Option<GoalTurn>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct GoalTurn {
    turn: i64,
    reply_at: Option<i64>,
}

/// Une ligne du fil, issue d'un ou plusieurs blocs du transcript.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    User(UserRow),
    /// Une consigne reçue pendant le tour (« Guider ce tour ») : un message de l'utilisateur qui
    /// n'ouvre pas de tour. Posée par [`mark_guides`].
    Guide(UserRow),
    Assistant(AssistantRow),
    Work(WorkRow),
    Agents(AgentsRow),
    Mission(MissionRow),
    Notice(NoticeRow),
}

impl Row {
    pub fn id(&self) -> &str {
        match self {
            Row::User(r) | Row::Guide(r) => &r.id,
            Row::Assistant(r) => &r.id,
            Row::Work(r) => &r.id,
            Row::Agents(r) => &r.id,
            Row::Mission(r) => &r.id,
            Row::Notice(r) => &r.id,
        }
    }
    pub fn ts(&self) -> i64 {
        match self {
            Row::User(r) | Row::Guide(r) => r.ts,
            Row::Assistant(r) => r.ts,
            Row::Work(r) => r.ts,
            Row::Agents(r) => r.ts,
            Row::Mission(r) => r.ts,
            Row::Notice(r) => r.ts,
        }
    }
    /// `user`, `assistant`, `work`, `agents`, `mission`, `notice`.
    pub fn kind(&self) -> &'static str {
        match self {
            Row::User(_) | Row::Guide(_) => "user",
            Row::Assistant(_) => "assistant",
            Row::Work(_) => "work",
            Row::Agents(_) => "agents",
            Row::Mission(_) => "mission",
            Row::Notice(_) => "notice",
        }
    }
}

/// Code d'un `run_code` (`input.code`), sinon l'entrée en JSON (rien pour une entrée absente).
pub fn input_text(input: &Value) -> String {
    if input.is_null() {
        return String::new();
    }
    if let Some(code) = input.get("code").and_then(Value::as_str) {
        return code.to_string();
    }
    serde_json::to_string_pretty(input).unwrap_or_default()
}

/// Lignes du fil : un message par texte, une ligne `work` par suite d'étapes consécutives (un
/// texte, un message ou une notice ferme le groupe), le résultat d'un outil rattaché à son appel.
/// Un appel `delegate` qui a lancé des sous-agents devient leur ligne (`agents`). `busy` : la
/// tâche travaille encore (l'original : `true` par défaut) ; sinon ses sous-agents en cours passent
/// en incident et ses appels de mission sans réponse sont coupés.
pub fn build_rows(entries: &[Entry], busy: bool) -> Vec<Row> {
    let mut rows: Vec<Row> = vec![];
    let groups = turn_delegate_groups(entries, busy);
    // Un moteur peut réutiliser ses identifiants d'appel dès le tour suivant.
    let mut delegated = HashSet::new();
    let mut tools = HashMap::new();
    let mut missions = HashMap::new();
    let mut pending: Vec<usize> = vec![];
    // Les appels du tour sans réponse. Ceux que le moteur sert lui-même n'en rapportent pas toujours.
    let mut unanswered = HashSet::new();
    let mut work: Option<usize> = None;
    let mut once: HashSet<String> = HashSet::new();
    let mut restores = Restores::default();
    let mut shown: Vec<ImageRef> = vec![];
    let mut answer: Option<usize> = None;
    let mut user_turn: Option<i64> = None;
    let mut goal_start: Option<usize> = None;

    fn push_work(rows: &mut Vec<Row>, work: &mut Option<usize>, item: WorkItem) -> (usize, usize) {
        let at = match *work {
            Some(i) => i,
            None => {
                rows.push(Row::Work(WorkRow { id: format!("work:{}", item.id()), ts: item.ts(), items: vec![] }));
                *work = Some(rows.len() - 1);
                rows.len() - 1
            }
        };
        let Row::Work(w) = &mut rows[at] else { unreachable!("ligne de travail") };
        w.items.push(item);
        (at, w.items.len() - 1)
    }

    for entry in entries {
        for (k, b) in entry.content.iter().enumerate() {
            let id = format!("{}:{k}", entry.seq);
            let ts = entry.ts_ms;
            match b {
                Block::Text { text } | Block::Plan { text } => {
                    if text.trim().is_empty() {
                        continue;
                    }
                    work = None;
                    if entry.role == Role::User {
                        // Un nouveau tour : un appel resté sans réponse a été coupé, et les images
                        // déjà montrées sont à la réponse d'avant. Une consigne n'en ouvre pas.
                        let guides = entry.turn.is_some() && entry.turn == user_turn;
                        user_turn = entry.turn;
                        if !guides {
                            goal_start = None;
                            unanswered.clear();
                            for i in pending.drain(..) {
                                if let Row::Mission(m) = &mut rows[i] {
                                    m.state = CallState::Cut;
                                }
                            }
                            (shown, answer) = (vec![], None);
                        }
                        rows.push(Row::User(UserRow { id, ts, text: text.clone(), quoted: None, origin: entry.origin.clone() }));
                    } else {
                        let progress = entry.message == Some(MessageKind::Progress);
                        if !progress {
                            // Une réponse finale : les appels d'avant ont abouti, dits ou non.
                            unanswered.clear();
                        }
                        let mut row = AssistantRow { id, ts, text: text.clone(), progress, shown: vec![] };
                        if !progress {
                            if let Some(i) = goal_start
                                && let Row::Notice(start) = &mut rows[i]
                            {
                                // Le transcript ne publie pas la clôture du tour. Mesurer
                                // jusqu'à la réponse, comme pour un message ordinaire.
                                start.goal_turn = start.goal_turn
                                    .filter(|t| entry.role == Role::Assistant && entry.turn == Some(t.turn))
                                    .map(|t| GoalTurn { reply_at: Some(ts), ..t });
                            }
                            if let Some(i) = answer.replace(rows.len())
                                && let Row::Assistant(previous) = &mut rows[i]
                            {
                                previous.shown.clear();
                            }
                            row.shown.clone_from(&shown);
                        }
                        rows.push(Row::Assistant(row));
                    }
                }
                Block::Reasoning { text } => {
                    if !text.trim().is_empty() {
                        push_work(&mut rows, &mut work, WorkItem::Reasoning { id, ts, text: text.clone() });
                    }
                }
                Block::ToolUse { id: call, name, input, executor } => {
                    if *executor != Executor::Engine {
                        unanswered.insert((entry.turn, call.as_str()));
                    }
                    // Un plan ou un travailleur lancé : sa ligne, hors des groupes d'outils (AC-3.2).
                    if is_mission_tool(name) {
                        work = None;
                        let plan = bare_tool(name) == "plan_tasks";
                        rows.push(Row::Mission(MissionRow {
                            id,
                            ts,
                            call_id: call.clone(),
                            turn: entry.turn,
                            plan,
                            title: call_title(plan, input),
                            total: if plan { planned_total(input) } else { 0 },
                            state: CallState::Running,
                        }));
                        missions.insert((entry.turn, call.as_str()), rows.len() - 1);
                        pending.push(rows.len() - 1);
                        continue;
                    }
                    if name == "delegate"
                        && let Some(agents) = groups.get(&(entry.turn, call.clone())).filter(|a| !a.is_empty())
                    {
                        work = None;
                        delegated.insert((entry.turn, call.as_str()));
                        // Des départs qui se suivent font une seule liste, comme dans T3 Code.
                        let turn = entry.turn.and_then(|n| u32::try_from(n).ok()).filter(|n| *n > 0);
                        if let Some(Row::Agents(last)) = rows.last_mut()
                            && last.turn == turn
                        {
                            last.agents.extend(agents.iter().cloned());
                            continue;
                        }
                        rows.push(Row::Agents(AgentsRow { id, ts, turn, call_id: call.clone(), agents: agents.clone() }));
                        continue;
                    }
                    // Le titre que l'agent donne à sa commande ou à sa cellule, dans la langue de l'utilisateur.
                    let title = input.get("title").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
                    let title = title.filter(|_| matches!(name.as_str(), "bash" | "run_code")).map(str::to_owned);
                    let code = match input.get("command").and_then(Value::as_str) {
                        Some(command) if name == "bash" => command.to_owned(),
                        _ if name == WEB_SEARCH => input.get("query").and_then(Value::as_str).unwrap_or_default().to_owned(),
                        _ => input_text(input),
                    };
                    let item = ToolItem { id, ts, name: name.clone(), title, engine: *executor == Executor::Engine, code, result: None };
                    let at = push_work(&mut rows, &mut work, WorkItem::Tool(item));
                    tools.insert((entry.turn, call.as_str()), at);
                }
                Block::ToolResult { tool_use_id, status, output, error, images } => {
                    unanswered.remove(&(entry.turn, tool_use_id.as_str()));
                    for image in images.iter().flatten().filter(|i| i.path.is_some()) {
                        shown.retain(|i| i.sha256 != image.sha256);
                        shown.push(image.clone());
                    }
                    // Le rapport d'un `delegate` : déjà sur la ligne de ses sous-agents.
                    let call = (entry.turn, tool_use_id.as_str());
                    if delegated.contains(&call) {
                        continue;
                    }
                    // Les anciens journaux Kernel peuvent répéter le résultat pour le
                    // contexte du modèle, sans aucun champ affichable dans ce doublon.
                    let empty = status.is_empty() && output.as_deref().is_none_or(str::is_empty)
                        && error.is_none() && images.as_ref().is_none_or(Vec::is_empty);
                    if let Some(&i) = missions.get(&call) {
                        if let Row::Mission(m) = &mut rows[i] {
                            if empty && m.state != CallState::Running {
                                continue;
                            }
                            m.state = match status.as_str() {
                                "ok" => CallState::Done,
                                "interrupted" | "no_result" => CallState::Cut,
                                _ => CallState::Failed,
                            };
                        }
                        pending.retain(|p| *p != i);
                        continue;
                    }
                    let result = ToolResult {
                        status: status.clone(),
                        output: output.clone(),
                        error: error.clone(),
                        images: images.as_ref().map_or(0, Vec::len),
                    };
                    if let Some(&(r, i)) = tools.get(&call)
                        && let Row::Work(w) = &mut rows[r]
                        && let WorkItem::Tool(t) = &mut w.items[i]
                    {
                        if empty && t.result.is_some() {
                            continue;
                        }
                        t.result = Some(result);
                    } else {
                        let item = ToolItem { id, ts, name: tr("tool", "outil").into(), title: None, engine: false, code: String::new(), result: Some(result) };
                        push_work(&mut rows, &mut work, WorkItem::Tool(item));
                    }
                }
                // Une commande d'arrière-plan qui échoue (des tests, un contrôle de types) est une étape
                // comme une autre : dans le groupe, sur une ligne, comme T3 (`isCommandCompletion`).
                Block::Notice { kind, text } if let Some((command, status)) = failed_job(kind, text) => {
                    let result = Some(ToolResult { status: status.into(), output: None, error: None, images: 0 });
                    let item = ToolItem { id, ts, name: JOB.into(), title: Some(command.clone()), engine: false, code: command, result };
                    push_work(&mut rows, &mut work, WorkItem::Tool(item));
                }
                Block::Notice { kind, text } => {
                    if matches!(kind.as_str(), "turn.interrupted" | "turn.failed" | "turn.finished" | "task.failed" | "task.closed") {
                        unanswered.clear();
                    }
                    // Un Bash plus ancien collait la réponse coupée à la notice : elle reste un message.
                    let partial = text.strip_prefix(CUT_WITH_PARTIAL).filter(|_| kind == "turn.interrupted");
                    if let Some(partial) = partial.map(str::trim).filter(|p| !p.is_empty()) {
                        rows.push(Row::Assistant(AssistantRow { id: format!("{id}:partial"), ts, text: partial.into(), progress: false, shown: vec![] }));
                    }
                    let text = if partial.is_some() { "Bash turn interrupted." } else { text };
                    // Une notice masquée (bruit) ne ferme pas le groupe ; une notice `once` ne se répète pas.
                    let Some(said) = restores.undone(kind, text).or_else(|| describe_notice(kind, text)) else { continue };
                    if let Some(key) = &said.once {
                        if once.contains(key) {
                            continue;
                        }
                        once.insert(key.clone());
                    }
                    work = None;
                    let mut goal_turn = None;
                    if kind == "turn.started" {
                        goal_start = Some(rows.len());
                        goal_turn = entry.turn.filter(|&t| t > 0 && entry.role == Role::System)
                            .map(|turn| GoalTurn { turn, reply_at: None });
                    }
                    rows.push(Row::Notice(NoticeRow {
                        id,
                        ts,
                        notice: kind.clone(),
                        text: text.to_owned(),
                        failed: said.danger,
                        label: said.label,
                        detail: said.detail,
                        goal_turn,
                    }));
                }
                // Les étapes d'un sous-agent vivent sur la ligne de son appel et dans l'onglet Agents.
                Block::Agent { .. } => {}
            }
        }
    }
    // Sans réponse quand la tâche ne travaille plus : coupé.
    if !busy {
        for i in pending {
            if let Row::Mission(m) = &mut rows[i] {
                m.state = CallState::Cut;
            }
        }
        // Le Kernel n'écrit la coupure qu'à la réouverture du fil. Il répond à chaque appel en finissant
        // un tour : un dernier appel sans réponse dit que celui-ci n'a pas de fin. Rien ne dit s'il a
        // été coupé ou s'il court ailleurs (téléphone, autre fenêtre), et la ligne ne tranche pas.
        if !unanswered.is_empty()
            && let Some(last) = rows.last()
        {
            let id = format!("{}:unfinished", last.id());
            rows.push(Row::Notice(NoticeRow {
                id,
                ts: entries.last().map_or(0, |e| e.ts_ms),
                notice: "turn.interrupted".into(),
                text: String::new(),
                failed: false,
                label: tr("Unfinished turn", "Tour inachevé").into(),
                detail: tr("it was cut, or it is still running elsewhere", "il a été coupé, ou il continue ailleurs").into(),
                goal_turn: None,
            }));
        }
    }
    rows
}

/// Les messages de l'utilisateur reçus pendant un tour ([`Row::Guide`]) : ceux dont l'entrée porte
/// le tour du message d'avant. Un message sans tour connu en ouvre un.
pub fn mark_guides(rows: &mut [Row], entries: &[Entry]) {
    let turns: HashMap<i64, i64> = entries.iter().filter(|e| e.role == Role::User).filter_map(|e| Some((e.seq, e.turn?))).collect();
    // Le message d'avant : son entrée, son tour, et s'il était déjà une consigne.
    let mut previous: Option<(i64, i64, bool)> = None;
    for row in rows {
        let Row::User(user) = row else { continue };
        let seq = user.id.split(':').next().and_then(|seq| seq.parse::<i64>().ok());
        previous = seq.and_then(|seq| Some((seq, *turns.get(&seq)?))).map(|(seq, turn)| {
            // Deux textes d'une même entrée sont un seul message.
            let guide = previous.is_some_and(|(before, open, guide)| if before == seq { guide } else { open == turn });
            (seq, turn, guide)
        });
        if previous.is_some_and(|(.., guide)| guide) {
            *row = Row::Guide(user.clone());
        }
    }
}

/// Les changements de moteur que le harness a repris (`reverted` au journal, par `seq` de leur
/// notice) deviennent une ligne d'avertissement avec l'erreur du moteur qui n'a pas démarré : la
/// notice du transcript (`from>to`) ne dit pas que c'est un retour.
pub fn mark_reverted_switches(rows: &mut [Row], reverts: &std::collections::BTreeMap<i64, String>) {
    if reverts.is_empty() {
        return;
    }
    for row in rows.iter_mut() {
        let Row::Notice(n) = row else { continue };
        if n.notice != "task.engine_changed" {
            continue;
        }
        let Some(error) = n.id.split(':').next().and_then(|seq| seq.parse::<i64>().ok()).and_then(|seq| reverts.get(&seq)) else {
            continue;
        };
        let said = super::notices::reverted_engine_change(&n.text, error);
        n.label = said.label;
        n.detail = said.detail;
        n.failed = true;
    }
}

// ---------- plan du fil (replis de tours, ligne « Travaille depuis ») ----------

/// Repli d'un tour terminé (TurnFoldTimelineRow de T3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoldRow {
    pub id: String,
    pub ts: i64,
    pub duration_ms: Option<i64>,
    pub expanded: bool,
}

/// Une ligne affichée.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DisplayRow {
    /// `time_break` : le message arrive après une pause (le premier, ou [`TIME_BREAK_MS`] après la
    /// ligne d'avant) ; un séparateur daté le précède.
    User { row: UserRow, time_break: bool },
    /// `meta` : la réponse finale d'un tour, qui porte ses actions (copier, heure).
    Assistant { row: AssistantRow, meta: bool },
    /// `live` : le groupe attend un outil, dans le tour en cours.
    Work { row: WorkRow, live: bool },
    Agents(AgentsRow),
    Mission(MissionRow),
    Notice(NoticeRow),
    Fold(FoldRow),
    /// En-tête du tour en cours (WorkingTimelineRow de T3), id `working`.
    Working { since: Option<i64> },
}

impl DisplayRow {
    pub fn id(&self) -> &str {
        match self {
            DisplayRow::User { row, .. } => &row.id,
            DisplayRow::Assistant { row, .. } => &row.id,
            DisplayRow::Work { row, .. } => &row.id,
            DisplayRow::Agents(r) => &r.id,
            DisplayRow::Mission(r) => &r.id,
            DisplayRow::Notice(r) => &r.id,
            DisplayRow::Fold(r) => &r.id,
            DisplayRow::Working { .. } => "working",
        }
    }
    /// `user`, `assistant`, `work`, `agents`, `mission`, `notice`, `fold`, `working`.
    pub fn kind(&self) -> &'static str {
        match self {
            DisplayRow::User { .. } => "user",
            DisplayRow::Assistant { .. } => "assistant",
            DisplayRow::Work { .. } => "work",
            DisplayRow::Agents(_) => "agents",
            DisplayRow::Mission(_) => "mission",
            DisplayRow::Notice(_) => "notice",
            DisplayRow::Fold(_) => "fold",
            DisplayRow::Working { .. } => "working",
        }
    }
}

/// La notice d'un Bash d'avant `deleteProtocol` 2, avec la réponse coupée.
const CUT_WITH_PARTIAL: &str = "Bash turn interrupted. Partial response:\n";

impl NoticeRow {
    /// Le tour a été coupé, par l'utilisateur ou par un arrêt : ce n'est pas un échec.
    pub fn stopped(&self) -> bool {
        !self.failed && matches!(self.notice.as_str(), "turn.interrupted" | "turn.failed")
    }
}

/// La recherche web du fournisseur du moteur (Bash).
pub const WEB_SEARCH: &str = "web_search";

/// Un tour interrompu ou en échec ne se replie pas.
fn unfoldable(row: &Row) -> bool {
    matches!(row, Row::Notice(n) if n.failed || n.notice.contains("interrupt"))
}

/// Un appel d'outil en échec (hors `ok`, `no_result`, `interrupted`).
pub fn tool_failed(item: &WorkItem) -> bool {
    matches!(item, WorkItem::Tool(ToolItem { result: Some(r), .. }) if !matches!(r.status.as_str(), "ok" | "no_result" | "interrupted"))
}

/// Options de [`plan_timeline`].
#[derive(Debug, Clone, Default)]
pub struct PlanOptions {
    pub turning: bool,
    pub started_at: Option<i64>,
    /// Identifiants des replis ouverts.
    pub expanded: HashSet<String>,
}

/// Un message envoyé au moins 30 min après la ligne d'avant porte un séparateur daté.
pub const TIME_BREAK_MS: i64 = 30 * 60_000;

/// Lignes affichées. Chaque message de l'utilisateur porte un séparateur daté s'il est le premier
/// du fil, ou s'il suit la ligne d'avant de [`TIME_BREAK_MS`] au moins. Chaque tour (ce qui suit
/// un message de l'utilisateur) :
/// - en cours (dernier tour, `turning`) : la ligne « Travaille depuis » juste après le message,
///   puis le travail tel quel, le groupe qui attend un outil marqué `live`. Une consigne reçue
///   entre-temps ([`Row::Guide`]) prend sa place dans ce travail, sans replier ce qui la précède ;
/// - terminé : tout ce qui précède la dernière réponse (et le travail réussi qui la suit) est
///   replié derrière une ligne `fold`, sauf si le tour a été interrompu ou a échoué. Un tour guidé
///   n'a comme T3 qu'un repli, avec sa durée entière ; ses consignes restent en vue.
pub fn plan_timeline(rows: &[Row], opts: &PlanOptions) -> Vec<DisplayRow> {
    let mut out = vec![];
    let runs = split_runs(rows, opts.turning);
    let last = runs.len().saturating_sub(1);
    let (mut previous, mut seen_user): (Option<i64>, bool) = (None, false);
    for (r, run) in runs.iter().enumerate() {
        if let Some(user) = run.user {
            // Le premier message est toujours daté, même après les notices d'ouverture.
            let time_break = !seen_user || previous.is_none_or(|p| user.ts - p >= TIME_BREAK_MS);
            seen_user = true;
            out.push(DisplayRow::User { row: user.clone(), time_break });
        }
        // La fin du tour : sa dernière ligne, repliée ou non.
        previous = run.rows.iter().map(|row| row.ts()).chain(run.user.map(|u| u.ts)).max().or(previous);
        if opts.turning && r == last {
            out.push(DisplayRow::Working { since: run.working_since(opts.started_at) });
            for row in &run.rows {
                out.push(decorate(row, true, false));
            }
            continue;
        }
        let fold = fold_of(run);
        let open = fold.fold_id.as_ref().is_some_and(|f| opts.expanded.contains(f));
        for (i, row) in run.rows.iter().enumerate() {
            if fold.first_hidden == Some(i)
                && let Some(fold_id) = &fold.fold_id
            {
                let start = run.user.map_or_else(|| run.rows[0].ts(), |u| u.ts);
                let end = fold.terminal.map_or_else(|| run.rows[run.rows.len() - 1].ts(), |t| run.rows[t].ts());
                out.push(DisplayRow::Fold(FoldRow {
                    id: fold_id.clone(),
                    ts: start,
                    duration_ms: run.work_duration(start, end),
                    expanded: open,
                }));
            }
            if fold.hidden.contains(row.id()) && !open {
                continue;
            }
            out.push(decorate(row, false, Some(i) == fold.terminal));
        }
    }
    out
}

struct Run<'a> {
    user: Option<&'a UserRow>,
    rows: Vec<&'a Row>,
}

impl Run<'_> {
    fn working_since(&self, fallback: Option<i64>) -> Option<i64> {
        for row in self.rows.iter().rev() {
            if let Row::Notice(n) = row {
                match n.notice.as_str() {
                    "turn.started" => return n.goal_turn.filter(|t| n.ts >= 0 && t.reply_at.is_none()).map(|_| n.ts),
                    // Entre la reprise et son premier départ, le tour précédent est terminé.
                    "goal.status" => return None,
                    _ => {}
                }
            }
        }
        self.user.map(|u| u.ts).or(fallback)
    }

    /// Un seul message peut ouvrir plusieurs tours d'objectif. Ni une pause ni une
    /// fermeture d'Inser entre deux tours ne constituent du travail de l'agent.
    fn work_duration(&self, start: i64, end: i64) -> Option<i64> {
        let mut previous = None;
        let mut total = 0i64;
        let mut status = false;
        let mut missing_start = false;
        for row in &self.rows {
            if previous.is_none() && matches!(row, Row::Assistant(_)) {
                missing_start = true;
            }
            let Row::Notice(n) = row else { continue };
            if n.notice == "goal.status" {
                status = true;
            }
            if n.notice != "turn.started" {
                continue;
            }
            let turn = n.goal_turn?;
            let reply = turn.reply_at?;
            if missing_start || n.ts < 0 || previous.is_some_and(|(number, at)| turn.turn <= number || n.ts < at) {
                return None;
            }
            total = total.checked_add(reply.checked_sub(n.ts).filter(|d| *d > 0)?)?;
            previous = Some((turn.turn, reply));
        }
        if status || previous.is_some() {
            return (previous?.1 == end).then_some(total);
        }
        // Bash peut ne dater que le début du tour. Un seul instant ne mesure rien.
        end.checked_sub(start).filter(|duration| *duration > 0)
    }
}

/// Découpe en tours : un message de l'utilisateur ouvre le suivant. Une consigne reste une ligne du
/// tour qu'elle guide.
fn split_runs(rows: &[Row], turning: bool) -> Vec<Run<'_>> {
    let mut runs: Vec<Run> = vec![];
    for row in rows {
        match row {
            Row::User(u) => runs.push(Run { user: Some(u), rows: vec![] }),
            _ => match runs.last_mut() {
                Some(run) => run.rows.push(row),
                None => runs.push(Run { user: None, rows: vec![row] }),
            },
        }
    }
    // Un tour en cours sans aucune ligne (démarrage) s'affiche quand même.
    if turning && runs.is_empty() {
        runs.push(Run { user: None, rows: vec![] });
    }
    runs
}

struct Fold {
    hidden: HashSet<String>,
    terminal: Option<usize>,
    first_hidden: Option<usize>,
    fold_id: Option<String>,
}

/// Ce qu'un tour terminé replie : les lignes cachées, la réponse finale, le repli et son id.
fn fold_of(run: &Run) -> Fold {
    let terminal = run.rows.iter().rposition(|r| matches!(r, Row::Assistant(_)));
    let mut hidden = HashSet::new();
    if !run.rows.iter().any(|r| unfoldable(r)) {
        for (i, row) in run.rows.iter().enumerate() {
            // Une mission reste en vue : ses travailleurs continuent après le tour (AC-3.2). Une
            // consigne aussi : c'est un message de l'utilisateur.
            if matches!(row, Row::Notice(_) | Row::Mission(_) | Row::Guide(_)) || Some(i) == terminal {
                continue;
            }
            if let Some(t) = terminal
                && i > t
                && !matches!(row, Row::Work(w) if !w.items.iter().any(tool_failed))
            {
                continue;
            }
            hidden.insert(row.id().to_string());
        }
    }
    let first_hidden = run.rows.iter().position(|r| hidden.contains(r.id()));
    let fold_id = first_hidden.map(|i| format!("fold:{}", run.rows[i].id()));
    Fold { hidden, terminal, first_hidden, fold_id }
}

/// Le repli qui cache chaque ligne (id de ligne → id du repli), tel que [`plan_timeline`] les plie.
pub fn fold_owners(rows: &[Row], turning: bool) -> HashMap<String, String> {
    let mut owners = HashMap::new();
    let runs = split_runs(rows, turning);
    let last = runs.len().saturating_sub(1);
    for (r, run) in runs.iter().enumerate() {
        if turning && r == last {
            continue;
        }
        let fold = fold_of(run);
        if let Some(fold_id) = fold.fold_id {
            for id in fold.hidden {
                owners.insert(id, fold_id.clone());
            }
        }
    }
    owners
}

// ---------- tours (virtualisation, saut de tour) ----------

/// Au-delà de ce nombre de tours, le fil ne monte que les tours visibles.
pub const VIRTUALIZE_AFTER: usize = 16;

/// Un tour affiché : le message de l'utilisateur qui l'ouvre (`user`) et ce qui le suit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Turn {
    pub id: String,
    pub user: bool,
    pub rows: Vec<DisplayRow>,
}

/// Les lignes affichées regroupées par tour ; ce qui précède le premier message forme un tour sans message.
pub fn group_turns(plan: &[DisplayRow]) -> Vec<Turn> {
    let mut turns: Vec<Turn> = vec![];
    for row in plan {
        let is_user = matches!(row, DisplayRow::User { .. });
        if is_user || turns.is_empty() {
            turns.push(Turn { id: format!("turn:{}", row.id()), user: is_user, rows: vec![] });
        }
        if let Some(t) = turns.last_mut() {
            t.rows.push(row.clone());
        }
    }
    turns
}

fn decorate(row: &Row, live: bool, meta: bool) -> DisplayRow {
    match row {
        Row::Work(w) => DisplayRow::Work {
            row: w.clone(),
            live: live && w.items.iter().any(|it| matches!(it, WorkItem::Tool(ToolItem { result: None, .. }))),
        },
        Row::Assistant(a) => DisplayRow::Assistant { row: a.clone(), meta },
        Row::User(u) | Row::Guide(u) => DisplayRow::User { row: u.clone(), time_break: false },
        Row::Agents(a) => DisplayRow::Agents(a.clone()),
        Row::Mission(m) => DisplayRow::Mission(m.clone()),
        Row::Notice(n) => DisplayRow::Notice(n.clone()),
    }
}

// ---------- libellés ----------

/// Une étape compte comme un appel d'outil (et non une réflexion).
/// `ToolItem::name` d'une commande d'arrière-plan : lancée par une étape déjà comptée.
pub const JOB: &str = "job";

pub fn tool_like(item: &WorkItem) -> bool {
    matches!(item, WorkItem::Tool(_))
}

/// Présentation d'un groupe : ligne vivante, ligne unique, ou en-tête repliable (T3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkMode {
    Live,
    Single,
    Toggle,
}

pub fn work_mode(items: &[WorkItem], live: bool) -> WorkMode {
    if live {
        WorkMode::Live
    } else if items.len() == 1 && tool_like(&items[0]) {
        WorkMode::Single
    } else {
        WorkMode::Toggle
    }
}

/// État d'un appel d'outil.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolStatus {
    Running,
    Done,
    Failed,
    Declined,
    Stopped,
}

pub fn tool_status(item: &ToolItem, live: bool) -> ToolStatus {
    match item.result.as_ref().map(|r| r.status.as_str()) {
        None => {
            if live {
                ToolStatus::Running
            } else {
                ToolStatus::Done
            }
        }
        Some("ok" | "no_result") => ToolStatus::Done,
        Some("denied") => ToolStatus::Declined,
        Some("interrupted") => ToolStatus::Stopped,
        Some(_) => ToolStatus::Failed,
    }
}

fn run_code_label(s: ToolStatus) -> &'static str {
    match s {
        ToolStatus::Running => tr("Running code", "Exécution du code"),
        ToolStatus::Done => tr("Ran code", "Code exécuté"),
        ToolStatus::Failed => tr("Code failed", "Échec du code"),
        ToolStatus::Declined => tr("Code denied", "Code refusé"),
        ToolStatus::Stopped => tr("Code interrupted", "Code interrompu"),
    }
}

fn other_tool_label(s: ToolStatus) -> &'static str {
    match s {
        ToolStatus::Running => tr("Running", "Exécution de"),
        ToolStatus::Done => tr("Ran", "A exécuté"),
        ToolStatus::Failed => tr("Failed to run", "Échec de"),
        ToolStatus::Declined => tr("Denied:", "Refusé :"),
        ToolStatus::Stopped => tr("Interrupted:", "Interrompu :"),
    }
}

/// Une étape que l'agent a nommée (T3 : `workEntryCommandDescription`) : son titre seul tant
/// qu'elle tourne et quand elle a réussi, précédé de ce qui lui est arrivé sinon.
fn titled(title: &str, status: ToolStatus, answered: bool) -> String {
    let fate = match status {
        ToolStatus::Done if !answered => tr("No result", "Sans résultat"),
        ToolStatus::Running | ToolStatus::Done => return title.into(),
        ToolStatus::Failed => tr("Failed", "Échec"),
        ToolStatus::Declined => tr("Denied", "Refusé"),
        ToolStatus::Stopped => tr("Interrupted", "Interrompu"),
    };
    format!("{fate} · {title}")
}

/// Première ligne parlante d'une cellule de code.
pub fn code_summary(code: &str) -> String {
    code.split('\n').map(str::trim).find(|l| !l.is_empty() && !l.starts_with('#')).unwrap_or("").to_string()
}

/// Libellé d'une étape (T3 : « Ran git », « Running command »…).
pub fn item_label(item: &WorkItem, live: bool) -> String {
    match item {
        WorkItem::Reasoning { text, .. } => {
            let preview = thought_preview(text, 2048);
            if !preview.is_empty() {
                preview
            } else if live {
                tr("Thinking", "Réflexion").into()
            } else {
                tr("Finished thinking", "Réflexion terminée").into()
            }
        }
        WorkItem::Tool(t) => {
            let status = tool_status(t, live);
            if let Some(title) = &t.title {
                return titled(title, status, t.result.as_ref().is_some_and(|r| r.status != "no_result"));
            }
            if t.name == "bash" {
                let label = match status {
                    ToolStatus::Running => tr("Running Bash", "Bash en cours"),
                    ToolStatus::Done if t.result.is_none() => tr("Bash returned no result", "Bash sans résultat"),
                    ToolStatus::Done => tr("Bash completed", "Bash terminé"),
                    ToolStatus::Failed => tr("Bash failed", "Échec de Bash"),
                    ToolStatus::Declined => tr("Bash denied", "Bash refusé"),
                    ToolStatus::Stopped => tr("Bash interrupted", "Bash interrompu"),
                };
                let title = code_summary(&t.code);
                if title.is_empty() { label.into() } else { format!("{label} · {title}") }
            } else if t.name == "run_code" {
                let first = code_summary(&t.code);
                if first.is_empty() { run_code_label(status).into() } else { format!("{} · {first}", run_code_label(status)) }
            } else if t.name == WEB_SEARCH {
                let query = code_summary(&t.code);
                let label = tr("Web search", "Recherche web");
                if query.is_empty() { label.into() } else { format!("{label} · {query}") }
            } else {
                format!("{} {}", other_tool_label(status), t.name)
            }
        }
    }
}

/// Le titre reste court à l'écran ; l'accessibilité dit aussi qu'une étape nommée tourne.
pub fn item_accessible_label(item: &WorkItem, live: bool, label: &str) -> String {
    if let WorkItem::Tool(tool) = item
        && tool.title.is_some() && tool_status(tool, live) == ToolStatus::Running
    {
        let state = tr("Running", "En cours");
        return format!("{state} · {label}");
    }
    label.into()
}

/// Résumé d'un groupe replié (T3 : `summarizeToolGroup`).
pub fn group_summary(items: &[WorkItem]) -> String {
    let (mut cells, mut commands, mut searches, mut others) = (0, 0, 0, 0);
    let (mut denied, mut interrupted, mut unanswered, mut jobs) = (0, 0, 0, 0);
    for item in items {
        let WorkItem::Tool(tool) = item else { continue };
        if tool.name == JOB {
            jobs += 1;
            continue;
        }
        match tool.result.as_ref().map(|r| r.status.as_str()) {
            Some("denied") => denied += 1,
            Some("interrupted") => interrupted += 1,
            None | Some("no_result") => unanswered += 1,
            Some(_) => match tool.name.as_str() {
                "run_code" => cells += 1,
                "bash" => commands += 1,
                WEB_SEARCH => searches += 1,
                _ => others += 1,
            },
        }
    }
    if cells + commands + searches + others + denied + interrupted + unanswered + jobs == 0 {
        return if items.len() == 1 { tr("Thinking", "Réflexion").into() } else { tr_format!("Thinking (×{})", "Réflexion (×{})", items.len()) };
    }
    let mut parts = vec![];
    if cells > 0 {
        parts.push(if cells == 1 {
            tr("Ran 1 step", "1 étape exécutée").to_string()
        } else {
            tr_format!("Ran {cells} steps", "{cells} étapes exécutées")
        });
    }
    if commands > 0 {
        parts.push(if commands == 1 { tr("Ran 1 command", "1 commande exécutée").to_string() } else { tr_format!("Ran {commands} commands", "{commands} commandes exécutées") });
    }
    if searches > 0 {
        parts.push(if searches == 1 { tr("Searched the web 1 time", "1 recherche web").to_string() } else { tr_format!("Searched the web {searches} times", "{searches} recherches web") });
    }
    if others > 0 {
        parts.push(if others == 1 { tr("Used 1 tool", "1 outil utilisé").to_string() } else { tr_format!("Used {others} tools", "{others} outils utilisés") });
    }
    if denied > 0 {
        parts.push(if denied == 1 { tr("1 denied", "1 refusée").into() } else { tr_format!("{denied} denied", "{denied} refusées") });
    }
    if interrupted > 0 {
        parts.push(if interrupted == 1 { tr("1 interrupted", "1 interrompue").into() } else { tr_format!("{interrupted} interrupted", "{interrupted} interrompues") });
    }
    if unanswered > 0 {
        parts.push(tr_format!("{unanswered} without a result", "{unanswered} sans résultat"));
    }
    if parts.is_empty() {
        parts.push(if jobs == 1 { tr("1 command failed", "1 commande échouée").into() } else { tr_format!("{jobs} commands failed", "{jobs} commandes échouées") });
    }
    parts.join(", ")
}

static FENCE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)```.*?(```|\z)").expect("regex"));
static LINK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"!?\[([^\]]*)\]\([^)]*\)").expect("regex"));
static BULLET: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^\s{0,3}(#{1,6}|>|[-*+]|\d+[.)])\s+").expect("regex"));
static EMPHASIS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[*_`~]+").expect("regex"));
static SPACES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").expect("regex"));
static PARAGRAPH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\n\s*\n").expect("regex"));

/// Markdown aplati sur une ligne (aperçu d'une réflexion, T3 : `thoughtPreviewMarkdown`) ;
/// `max` : 2048 dans l'original.
pub fn thought_preview(text: &str, max: usize) -> String {
    let head: String = text.chars().take(8192).collect();
    let s = FENCE.replace_all(&head, " ");
    let s = LINK.replace_all(&s, "$1");
    let s = BULLET.replace_all(&s, "");
    let s = EMPHASIS.replace_all(&s, "");
    let s = SPACES.replace_all(&s, " ");
    s.trim().chars().take(max).collect()
}

/// Dernier paragraphe d'une réflexion en cours, aplati (T3 : `liveThoughtLine`).
pub fn live_thought_line(text: &str) -> String {
    PARAGRAPH.split(text).map(|p| thought_preview(p, 2048)).filter(|p| !p.is_empty()).last().unwrap_or_default()
}

// ---------- durées et heures ----------

/// Durée compacte (T3 : `formatDuration`) : « 850ms », « 4,2s », « 37s », « 2m 5s », « 1h 3m 0s ».
pub fn format_duration(ms: f64) -> String {
    if !ms.is_finite() || ms < 0.0 {
        return "0ms".into();
    }
    if ms < 1_000.0 {
        return format!("{}ms", ms.round().max(1.0) as i64);
    }
    if ms < 10_000.0 {
        let tenths = (ms / 100.0).round() as i64;
        return if tenths % 10 == 0 { format!("{}s", tenths / 10) } else { tr_format!("{}.{}s", "{},{}s", tenths / 10, tenths % 10) };
    }
    let total = (ms / 1_000.0).round() as i64;
    if total < 60 {
        return format!("{total}s");
    }
    let (h, m, s) = (total / 3_600, (total % 3_600) / 60, total % 60);
    if h == 0 {
        format!("{m}m {s}s")
    } else if m > 0 {
        format!("{h}h {m}m {s}s")
    } else if s > 0 {
        format!("{h}h {s}s")
    } else {
        format!("{h}h")
    }
}

/// Minuteur du tour en cours (T3 : `formatWorkingTimerNow`) : secondes entières, puis durée.
pub fn format_working_timer(since: i64, now: i64) -> String {
    let seconds = ((now - since) / 1000).max(0);
    if seconds < 60 { format!("{seconds}s") } else { format_duration((seconds * 1000) as f64) }
}

/// Libellé d'un repli de tour (T3 : « Worked for {duration} »).
pub fn fold_label(duration_ms: Option<i64>) -> String {
    match duration_ms {
        Some(d) => tr_format!("Worked for {}", "A travaillé pendant {}", format_duration(d as f64)),
        None => tr("Worked", "A travaillé").into(),
    }
}

/// Heure d'une ligne, heure locale (T3 : `formatDayAwareTimestamp`) : « 14:05 », « hier à 14:05 »,
/// « 03/11 14:05 », « 02/01/2025 08:00 ».
pub fn format_timestamp(ts: i64, now: i64) -> String {
    let (Some(date), Some(today)) = (Local.timestamp_millis_opt(ts).single(), Local.timestamp_millis_opt(now).single()) else {
        return String::new();
    };
    let time = format!("{:02}:{:02}", date.hour(), date.minute());
    let diff = today.date_naive().signed_duration_since(date.date_naive()).num_days();
    if diff <= 0 {
        return time;
    }
    if diff == 1 {
        return tr_format!("yesterday at {time}", "hier à {time}");
    }
    let day = tr_format!("{1:02}/{0:02}", "{:02}/{:02}", date.day(), date.month());
    if date.year() == today.year() { format!("{day} {time}") } else { format!("{day}/{} {time}", date.year()) }
}

/// Le séparateur daté d'un message après une pause : « Aujourd'hui à 01:30 », « Hier à 18:02 »,
/// « 07/12/2026 à 18:02 » (heure locale).
pub fn format_time_break(ts: i64, now: i64) -> String {
    let (Some(date), Some(today)) = (Local.timestamp_millis_opt(ts).single(), Local.timestamp_millis_opt(now).single()) else {
        return String::new();
    };
    let time = format!("{:02}:{:02}", date.hour(), date.minute());
    match today.date_naive().signed_duration_since(date.date_naive()).num_days() {
        ..=0 => tr_format!("Today at {time}", "Aujourd'hui à {time}"),
        1 => tr_format!("Yesterday at {time}", "Hier à {time}"),
        _ => tr_format!("{1:02}/{0:02}/{2} at {time}", "{:02}/{:02}/{} à {time}", date.day(), date.month(), date.year()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::{Block, MessageKind};
    use crate::thread::agents::AgentStatus;
    use crate::thread::approval::{ApprovalIcon, ApprovalPlacement, ApprovalTone, approval_options, approval_presentation};
    use crate::harness::{AnswerDecision, RequestKind, Scope};
    use serde_json::json;
    use std::cell::Cell;

    thread_local! { static SEQ: Cell<i64> = const { Cell::new(0) }; }

    fn entry_at(role: Role, content: Vec<Block>, ts: Option<i64>, message: Option<MessageKind>) -> Entry {
        let seq = SEQ.with(|s| {
            s.set(s.get() + 1);
            s.get()
        });
        Entry { v: 1, seq, ts_ms: ts.unwrap_or((seq - 1) * 1000), turn: None, role, message, content, origin: None }
    }
    fn entry(role: Role, content: Vec<Block>) -> Entry {
        entry_at(role, content, None, None)
    }
    fn user(text: &str) -> Entry {
        entry(Role::User, vec![Block::text(text)])
    }
    fn user_at(text: &str, ts: i64) -> Entry {
        entry_at(Role::User, vec![Block::text(text)], Some(ts), None)
    }
    fn say(text: &str) -> Entry {
        entry(Role::Assistant, vec![Block::text(text)])
    }
    fn say_at(text: &str, ts: i64) -> Entry {
        entry_at(Role::Assistant, vec![Block::text(text)], Some(ts), None)
    }
    fn tool_use(id: &str, name: &str, input: Value) -> Block {
        Block::ToolUse { id: id.into(), name: name.into(), input, executor: Executor::Harness }
    }
    fn cell(id: &str, code: &str) -> Entry {
        entry(Role::Assistant, vec![tool_use(id, "run_code", json!({"code": code}))])
    }
    fn cell_at(id: &str, code: &str, ts: i64) -> Entry {
        entry_at(Role::Assistant, vec![tool_use(id, "run_code", json!({"code": code}))], Some(ts), None)
    }
    fn result_block(id: &str, status: &str, output: &str) -> Block {
        Block::ToolResult { tool_use_id: id.into(), status: status.into(), output: Some(output.into()), error: None, images: None }
    }
    fn result(id: &str, status: &str) -> Entry {
        entry(Role::Tool, vec![result_block(id, status, "fait")])
    }
    fn result_out(id: &str, status: &str, output: &str) -> Entry {
        entry(Role::Tool, vec![result_block(id, status, output)])
    }
    fn think(text: &str) -> Entry {
        entry(Role::Assistant, vec![Block::Reasoning { text: text.into() }])
    }
    fn notice(kind: &str, text: &str) -> Entry {
        entry(Role::System, vec![Block::Notice { kind: kind.into(), text: text.into() }])
    }
    /// Revenir à la sauvegarde d'une restauration, c'est l'annuler. Toute autre sauvegarde (celle d'un
    /// rebase, que le fil ne montre pas, ou celle de l'annulation) ne le dit pas.
    #[test]
    fn une_restauration_annulee_se_dit() {
        let back = |to: &str, files: usize, backup: &str| notice("checkpoint.restored", &format!("restored to {to} · {files} file(s) · backup {backup}"));
        let (first, second) = ("f2090b1".repeat(5), "8bccff0".repeat(5));
        let rows = build_rows(&[
            back("turn 1", 1, &first),
            back(&format!("checkpoint {first}"), 1, &second),
            back(&format!("checkpoint {second}"), 2, "aaaaaaaa"),
            back("checkpoint bbbbbbbb", 0, "cccccccc"),
        ], false);
        let said: Vec<(&str, &str)> = rows.iter().map(|r| match r {
            Row::Notice(n) => (n.label.as_str(), n.detail.as_str()),
            other => panic!("{other:?}"),
        }).collect();
        assert_eq!(said, [
            ("Folder restored to its state at turn 1", "1 file"),
            ("Restore undone", "1 file"),
            ("Folder restored to an earlier state", "2 files"),
            ("Folder restored to an earlier state", "no files"),
        ]);
    }

    fn kinds(rows: &[Row]) -> Vec<&'static str> {
        rows.iter().map(Row::kind).collect()
    }
    fn dkinds(rows: &[DisplayRow]) -> Vec<&'static str> {
        rows.iter().map(DisplayRow::kind).collect()
    }
    fn work(row: &Row) -> &WorkRow {
        match row {
            Row::Work(w) => w,
            other => panic!("pas un groupe : {other:?}"),
        }
    }
    fn tool(item: &WorkItem) -> &ToolItem {
        match item {
            WorkItem::Tool(t) => t,
            other => panic!("pas un outil : {other:?}"),
        }
    }

    #[test]
    fn un_doublon_vide_du_contexte_ne_remplace_aucun_resultat() {
        for (status, output, state) in [
            ("ok", "", ToolStatus::Done),
            ("ok", "résultat", ToolStatus::Done),
            ("error", "sortie", ToolStatus::Failed),
            ("interrupted", "partie", ToolStatus::Stopped),
            ("denied", "", ToolStatus::Declined),
        ] {
            let rows = build_rows(&[
                cell("a", "attendre()"),
                result_out("a", status, output),
                result_out("a", "", ""),
            ], false);
            let items = &work(&rows[0]).items;
            assert_eq!(items.len(), 1);
            let item = tool(&items[0]);
            assert_eq!(tool_status(item, false), state);
            assert_eq!(item.result.as_ref().unwrap().output.as_deref(), Some(output));
        }
        let rows = build_rows(&[
            mission("w", "spawn_task", json!({"title":"Portion"})),
            result_out("w", "ok", "démarré"),
            result_out("w", "", ""),
        ], false);
        assert!(matches!(&rows[0], Row::Mission(m) if m.state == CallState::Done));
    }

    #[test]
    fn resultat_independant_si_la_cellule_reutilise_l_appel_de_mission_du_tour_precedent() {
        let rows = build_rows(&[
            in_turn(3, user("Calcul")),
            in_turn(3, mission("1", "spawn_task", json!({"title":"Calcul"}))),
            in_turn(3, result_out("1", "ok", "démarré")),
            in_turn(4, user("Portion")),
            in_turn(4, cell("1", "division()")),
            in_turn(4, result_out("1", "error", "division par zéro")),
        ], false);
        assert!(matches!(&rows[1], Row::Mission(m) if m.state == CallState::Done));
        assert!(tool_failed(&work(&rows[3]).items[0]));
    }

    #[test]
    fn un_statut_absent_ou_inconnu_ne_devient_pas_un_succes() {
        for (status, output) in [("", ""), ("", "diagnostic"), ("autre", "")] {
            let mut entries = vec![cell("x", "calcul()")];
            if !status.is_empty() || !output.is_empty() {
                entries.push(result_out("x", "ok", "première sortie"));
            }
            entries.push(result_out("x", status, output));
            let rows = build_rows(&entries, false);
            let item = tool(&work(&rows[0]).items[0]);
            assert_eq!(tool_status(item, false), ToolStatus::Failed);
            assert_eq!(item.result.as_ref().unwrap().output.as_deref(), Some(output));
        }
    }

    #[test]
    fn bash_affiche_le_titre_la_commande_et_son_apercu() {
        let call = |id, input| entry(Role::Assistant, vec![tool_use(id, "bash", input)]);
        let rows = build_rows(&[
            call("a", json!({"title":"  Liste des fichiers  ","command":"ls -a\npwd"})),
            entry(Role::User, vec![result_block("a", "ok", "README.md")]),
            call("b", json!({"title":null,"command":"pwd"})),
            entry(Role::User, vec![result_block("b", "error", "sortie")]),
        ], false);
        assert_eq!(kinds(&rows), ["work"]);
        let items = &work(&rows[0]).items;
        assert_eq!(group_summary(items), "Ran 2 commands");
        assert_eq!(item_label(&items[0], false), "Liste des fichiers");
        assert_eq!(tool(&items[0]).code, "ls -a\npwd");
        assert_eq!(tool(&items[0]).result.as_ref().unwrap().output.as_deref(), Some("README.md"));
        assert_eq!(item_label(&items[1], false), "Bash failed · pwd");
        assert!(tool_failed(&items[1]));
    }

    /// « les étapes consécutives forment un groupe, un texte le ferme »
    #[test]
    fn etapes_consecutives_en_groupe() {
        let rows = build_rows(
            &[user("corrige le test"), think("je regarde"), cell("a", "print(1)"), result("a", "ok"), cell("b", "print(2)"), result("b", "error"), say("c'est fait"), cell("c", "print(3)")],
            true,
        );
        assert_eq!(kinds(&rows), ["user", "work", "assistant", "work"]);
        let w = work(&rows[1]);
        assert!(matches!(w.items[0], WorkItem::Reasoning { .. }));
        assert_eq!(tool(&w.items[1]).result.as_ref().unwrap().status, "ok");
        assert_eq!(tool(&w.items[2]).result.as_ref().unwrap().status, "error");
        assert_eq!(tool(&work(&rows[3]).items[0]).result, None);
    }

    /// « une notice ferme le groupe ; un résultat orphelin devient une étape »
    #[test]
    fn les_images_montrees_vont_a_la_derniere_reponse_du_tour() {
        let image = |sha: &str, path: Option<&str>| ImageRef {
            sha256: sha.into(),
            mime_type: "image/png".into(),
            width: 1,
            height: 1,
            label: None,
            path: path.map(Into::into),
        };
        let seen = |id: &str, images: Vec<ImageRef>| {
            let Block::ToolResult { tool_use_id, status, output, error, .. } = result_block(id, "ok", "") else { unreachable!() };
            entry(Role::Tool, vec![Block::ToolResult { tool_use_id, status, output, error, images: Some(images) }])
        };
        let user = || entry(Role::User, vec![Block::text("trace")]);
        let rows = build_rows(
            &[
                user(),
                cell("a", "show"),
                // « x » vient d'un harness qui ne dit pas où est l'image.
                seen("a", vec![image("1", Some("/i/1.png")), image("2", Some("/i/2.png")), image("x", None)]),
                say("Je regarde."),
                cell("b", "show"),
                seen("b", vec![image("1", Some("/i/1.png"))]),
                say("Voilà."),
                user(),
                say("Autre tour."),
            ],
            false,
        );
        let shown: Vec<(String, Vec<String>)> = rows
            .iter()
            .filter_map(|r| match r {
                Row::Assistant(a) => Some((a.text.clone(), a.shown.iter().map(|i| i.sha256.clone()).collect())),
                _ => None,
            })
            .collect();
        let expected = [("Je regarde.", vec![]), ("Voilà.", vec!["2", "1"]), ("Autre tour.", vec![])];
        assert_eq!(shown, expected.map(|(text, shas)| (text.to_string(), shas.iter().map(|s: &&str| s.to_string()).collect::<Vec<_>>())));
    }

    #[test]
    fn notice_ferme_le_groupe() {
        let rows = build_rows(&[cell("a", "x"), notice("turn.failed", "boum"), result("zz", "crashed")], true);
        assert_eq!(kinds(&rows), ["work", "notice", "work"]);
        let Row::Notice(n) = &rows[1] else { panic!() };
        assert!(n.failed);
        assert_eq!(n.notice, "turn.failed");
        assert_eq!(tool(&work(&rows[2]).items[0]).result.as_ref().unwrap().status, "crashed");
    }

    /// « un texte vide est ignoré, un message de progression est marqué »
    #[test]
    fn texte_vide_et_progression() {
        let rows = build_rows(&[say("   "), entry_at(Role::Assistant, vec![Block::text("étape 1")], Some(0), Some(MessageKind::Progress))], true);
        assert_eq!(rows.len(), 1);
        assert!(matches!(&rows[0], Row::Assistant(a) if a.progress));
    }

    fn delegate(id: &str) -> Entry {
        entry(Role::Assistant, vec![tool_use(id, "delegate", json!({"agents": []}))])
    }
    fn sub(agent_id: &str, step: &str, engine: Option<&str>, title: Option<&str>, text: Option<&str>, ok: Option<bool>) -> Entry {
        entry(
            Role::System,
            vec![Block::Agent {
                agent_id: agent_id.into(),
                step: step.into(),
                engine: engine.map(Into::into),
                agent: None,
                title: title.map(Into::into),
                text: text.map(Into::into),
                ok,
            }],
        )
    }

    /// « un appel delegate devient la ligne de ses sous-agents, ses étapes et son rapport n'en font pas d'autre »
    #[test]
    fn delegate_devient_ligne_de_sous_agents() {
        let rows = build_rows(
            &[
                user("relis"),
                cell("a", "print(1)"),
                result("a", "ok"),
                delegate("d"),
                sub("d-1", "started", Some("codex"), Some("Revue"), None, None),
                sub("d-2", "started", Some("claude"), Some("Audit"), None, None),
                sub("d-1", "cell", None, None, Some("print(2)"), None),
                sub("d-1", "finished", None, None, Some("RAS"), Some(true)),
                sub("d-2", "finished", None, None, Some("boum"), Some(false)),
                result_out("d", "ok", "=== codex · Revue (report) ===\nRAS"),
                cell("b", "print(3)"),
                say("fini"),
            ],
            true,
        );
        assert_eq!(kinds(&rows), ["user", "work", "agents", "work", "assistant"]);
        let Row::Agents(a) = &rows[2] else { panic!() };
        assert_eq!(a.call_id, "d");
        assert_eq!(
            a.agents.iter().map(|a| (a.title.as_str(), a.status)).collect::<Vec<_>>(),
            [("Revue", AgentStatus::Done), ("Audit", AgentStatus::Err)]
        );
        let items: Vec<bool> = rows.iter().filter_map(|r| if let Row::Work(w) = r { Some(w) } else { None }).flat_map(|w| w.items.iter().map(tool_like)).collect();
        assert_eq!(items, [true, true]);
    }

    /// Dix sous-agents demandés en plusieurs appels d'affilée (le Kernel en prend quatre à la fois) :
    /// une seule liste. Un message entre deux départs les sépare.
    #[test]
    fn des_departs_qui_se_suivent_font_une_liste() {
        let started = |id: &str| entry(Role::System, vec![Block::Agent {
            agent_id: id.into(), step: "started".into(), engine: Some("codex".into()), agent: None, title: Some(id.into()), text: None, ok: None,
        }]);
        let call = |id: &str| entry(Role::Assistant, vec![tool_use(id, "delegate", json!({}))]);
        let log = [
            user("go"), call("d1"), started("d1-1"), started("d1-2"), result_out("d1", "ok", ""),
            call("d2"), started("d2-1"), entry(Role::Assistant, vec![Block::text("Je recoupe.")]), call("d3"), started("d3-1"),
        ];
        let lists: Vec<Vec<String>> = build_rows(&log, true)
            .iter()
            .filter_map(|r| if let Row::Agents(a) = r { Some(a.agents.iter().map(|a| a.id.clone()).collect()) } else { None })
            .collect();
        assert_eq!(lists, [vec!["d1-1", "d1-2", "d2-1"], vec!["d3-1"]]);
    }

    /// Une session d'un Bash plus ancien : la réponse coupée redevient un message, la notice ne dit
    /// que la coupure. Rien n'est montré deux fois.
    #[test]
    fn la_reponse_coupee_reste_un_message() {
        let cut = "Bash turn interrupted. Partial response:\nJe répartis la veille.\nPuis je recoupe.";
        let rows = build_rows(&[user("go"), notice("turn.interrupted", cut)], false);
        let [_, Row::Assistant(said), Row::Notice(stop)] = rows.as_slice() else { panic!("{rows:?}") };
        assert_eq!(said.text, "Je répartis la veille.\nPuis je recoupe.");
        assert_eq!((stop.label.as_str(), stop.detail.as_str(), stop.text.as_str()), ("Turn interrupted", "", "Bash turn interrupted."));
        assert!(stop.stopped() && said.id != stop.id);
        let rows = build_rows(&[user("go"), notice("turn.failed", "budget épuisé")], false);
        assert!(matches!(&rows[1], Row::Notice(n) if !n.stopped()), "un échec garde son séparateur");
    }

    #[test]
    fn une_recherche_web_dit_sa_requete() {
        let search = |id: &str, q: &str| [entry(Role::Assistant, vec![tool_use(id, WEB_SEARCH, json!({"query": q}))]), result_out(id, "ok", "")];
        let entries = [vec![user("go")], search("w1", "actualité IA").to_vec(), search("w2", "puces IA").to_vec()].concat();
        let rows = build_rows(&entries, false);
        let Row::Work(work) = &rows[1] else { panic!("{rows:?}") };
        assert_eq!(item_label(&work.items[0], false), "Web search · actualité IA");
        assert_eq!(group_summary(&work.items), "Searched the web 2 times");
        assert_eq!(group_summary(&work.items[..1]), "Searched the web 1 time");
    }

    /// « un appel delegate sans sous-agent (refusé avant tout départ) reste un appel d'outil »
    #[test]
    fn delegate_sans_sous_agent() {
        let rows = build_rows(&[delegate("d"), result_out("d", "error", "moteur inconnu")], true);
        assert_eq!(kinds(&rows), ["work"]);
        let t = tool(&work(&rows[0]).items[0]);
        assert_eq!((t.name.as_str(), t.result.as_ref().unwrap().status.as_str()), ("delegate", "error"));
    }

    /// Un sous-agent en cours quand la tâche ne travaille plus est interrompu (AC-2.3).
    #[test]
    fn sous_agent_interrompu() {
        let entries = [delegate("d"), sub("d-1", "started", Some("codex"), Some("Revue"), None, None)];
        let status = |busy| match &build_rows(&entries, busy)[0] {
            Row::Agents(a) => a.agents[0].status,
            _ => panic!(),
        };
        assert_eq!(status(true), AgentStatus::Run);
        assert_eq!(status(false), AgentStatus::Stopped);
    }

    fn plan(rows: &[Row], turning: bool) -> Vec<DisplayRow> {
        plan_timeline(rows, &PlanOptions { turning, ..Default::default() })
    }

    #[test]
    fn bash_un_seul_horodatage_ne_mesure_pas_une_duree() {
        for ts in [0, 1_800_000_000_000] {
            let rows = build_rows(&[user_at("go", ts), cell_at("a", "x", ts), say_at("fini", ts)], false);
            let display = plan(&rows, false);
            let DisplayRow::Fold(fold) = &display[1] else { panic!() };
            assert_eq!(fold.duration_ms, None);
            assert_eq!(fold_label(fold.duration_ms), "Worked");
        }
    }

    /// « un tour terminé replie son travail derrière une ligne de durée »
    #[test]
    fn tour_termine_replie() {
        let rows = build_rows(
            &[user_at("go", 0), cell_at("a", "x", 1000), entry_at(Role::Tool, vec![result_block("a", "ok", "")], Some(2000), None), say_at("fini", 65_000)],
            true,
        );
        let p = plan(&rows, false);
        assert_eq!(dkinds(&p), ["user", "fold", "assistant"]);
        let DisplayRow::Fold(fold) = &p[1] else { panic!() };
        assert_eq!(fold.duration_ms, Some(65_000));
        assert_eq!(fold_label(fold.duration_ms), "Worked for 1m 5s");
        assert!(matches!(p[2], DisplayRow::Assistant { meta: true, .. }));
        let open = plan_timeline(&rows, &PlanOptions { turning: false, started_at: None, expanded: HashSet::from([fold.id.clone()]) });
        assert_eq!(dkinds(&open), ["user", "fold", "work", "assistant"]);
    }

    /// « un tour interrompu ou en échec ne se replie pas »
    #[test]
    fn tour_interrompu_ne_se_replie_pas() {
        let rows = build_rows(&[user("go"), cell("a", "x"), notice("turn.interrupted", "Stop")], true);
        assert_eq!(dkinds(&plan(&rows, false)), ["user", "work", "notice"]);
    }

    /// DEV-INS-307 : Inser tué en plein geste. Le Kernel n'écrit la coupure qu'à la réouverture : le fil
    /// disait « A travaillé pendant 2,8s », comme si le tour avait fini.
    #[test]
    fn dev_ins_307_un_tour_inacheve_se_dit_des_la_lecture() {
        let cut = vec![user("go"), cell("a", "x"), result("a", "ok"), cell("b", "y")];
        let rows = build_rows(&cut, false);
        assert_eq!(kinds(&rows), ["user", "work", "notice"]);
        let Row::Notice(n) = &rows[2] else { panic!() };
        assert_eq!(n.label, "Unfinished turn");
        assert!(n.stopped() && n.detail.contains("still running elsewhere"), "la ligne ne tranche pas : {}", n.detail);
        assert_eq!(dkinds(&plan(&rows, false)), ["user", "work", "notice"], "son travail reste en vue");
        assert_eq!(kinds(&build_rows(&cut, true)), ["user", "work"], "il court ici");
        let agents = [user("go"), delegate("d"), sub("d-1", "started", Some("codex"), Some("Revue"), None, None)];
        assert_eq!(kinds(&build_rows(&agents, false)), ["user", "agents", "notice"]);

        // La fin enfin écrite prend sa place, sans doublon.
        let mut told = cut.clone();
        told.extend([result("b", "no_result"), notice("turn.interrupted", "turn interrupted: orcharness stopped before it ended")]);
        let rows = build_rows(&told, false);
        assert!(matches!(&rows[..], [Row::User(_), Row::Work(_), Row::Notice(n)] if n.label == "Turn interrupted"), "{rows:?}");
        // Le tour suivant est arrivé : l'ancien n'est plus le dernier.
        let mut next = cut.clone();
        next.extend([user("suite"), say("fini")]);
        assert_eq!(kinds(&build_rows(&next, false)), ["user", "work", "user", "assistant"]);
        // Un ancien fil sans marque de fin : ses appels ont une réponse, ou un message les suit.
        for old in [
            vec![user("go"), cell("a", "x"), result("a", "no_result")],
            vec![user("go"), cell("a", "x"), result("a", "ok")],
            vec![user("go"), cell("a", "x"), say("fini")],
            vec![user("go"), think("je cherche")],
            // Une commande d'arrière-plan échoue après la réponse finale : c'est une étape, pas une coupure.
            vec![user("go"), cell("a", "x"), say("fini"), notice("kernel.job_finished", "Command 1-2 finished (timed out): bun test")],
            vec![user("go"), cell("a", "x"), notice("turn.failed", "budget épuisé"), notice("kernel.job_finished", "Command 1-2 finished (timed out): bun test")],
            vec![user("go"), entry(Role::Assistant, vec![Block::ToolUse { id: "w".into(), name: WEB_SEARCH.into(), input: json!({}), executor: Executor::Engine }])],
        ] {
            let rows = build_rows(&old, false);
            assert!(!rows.iter().any(|r| matches!(r, Row::Notice(n) if n.label == "Unfinished turn")), "{old:?}");
        }
        // Une notice sans rapport, affichée après la coupure, ne la cache pas.
        let mut noted = cut.clone();
        noted.push(notice("task.engine_exited", "claude exited"));
        assert!(matches!(build_rows(&noted, false).last(), Some(Row::Notice(n)) if n.label == "Unfinished turn"));
    }

    /// « un tour sans travail ne se replie pas »
    #[test]
    fn tour_sans_travail() {
        let rows = build_rows(&[user("salut"), say("bonjour")], true);
        assert_eq!(dkinds(&plan(&rows, false)), ["user", "assistant"]);
    }

    /// « le tour en cours s'ouvre sur « Travaille depuis » et marque le groupe qui attend »
    #[test]
    fn tour_en_cours() {
        let rows = build_rows(&[user_at("a", 0), say("ok"), user_at("b", 5000), cell("a1", "x"), result("a1", "ok"), cell("a2", "y")], true);
        let p = plan(&rows, true);
        assert_eq!(dkinds(&p), ["user", "assistant", "user", "working", "work"]);
        assert_eq!(p[3], DisplayRow::Working { since: Some(5000) });
        assert!(matches!(p[4], DisplayRow::Work { live: true, .. }));
        assert_eq!(plan_timeline(&[], &PlanOptions { turning: true, started_at: Some(42), ..Default::default() }), [DisplayRow::Working { since: Some(42) }]);
    }

    fn in_turn(turn: i64, mut entry: Entry) -> Entry {
        entry.turn = Some(turn);
        entry
    }
    /// Les lignes du fil principal : consignes marquées.
    fn thread(entries: &[Entry], busy: bool) -> Vec<Row> {
        let mut rows = build_rows(entries, busy);
        mark_guides(&mut rows, entries);
        rows
    }

    fn goal_after_pause() -> Vec<Entry> {
        let at = |kind, text, ts| Entry { ts_ms: ts, ..notice(kind, text) };
        vec![
            user_at("/goal COING", 100),
            in_turn(5, at("turn.started", "Goal: first turn.", 200)),
            at("goal.status", "Goal paused.", 266),
            in_turn(5, say_at("COING", 1_639)),
            at("goal.status", "Goal active.", 4_122_634),
            in_turn(6, at("turn.started", "Goal: retry 1.", 4_123_000)),
            in_turn(6, say_at("COING", 4_128_722)),
            at("goal.status", "Goal active: limit reached.", 4_128_730),
            in_turn(7, at("turn.started", "Goal: retry 2, limit reached, wrap-up requested.", 4_129_000)),
            in_turn(7, say_at("Bilan", 4_133_683)),
        ]
    }

    fn only_fold(display: &[DisplayRow]) -> &FoldRow {
        let mut folds = display.iter().filter_map(|row| match row { DisplayRow::Fold(f) => Some(f), _ => None });
        let fold = folds.next().expect("repli du travail");
        assert!(folds.next().is_none());
        fold
    }

    #[test]
    fn objectif_le_repli_ne_compte_que_les_reponses_des_tours_hors_pause() {
        let log = goal_after_pause();
        let rows = thread(&log, false);
        let display = plan(&rows, false);
        let fold = only_fold(&display);
        assert_eq!(fold.duration_ms, Some(1_439 + 5_722 + 4_683));
        assert_eq!(fold_label(fold.duration_ms), "Worked for 12s");
        let owners = fold_owners(&rows, false);
        assert_eq!(owners.len(), 2);
        assert!(owners.values().all(|owner| owner == &fold.id));
        let open = plan_timeline(&rows, &PlanOptions { expanded: HashSet::from([fold.id.clone()]), ..Default::default() });
        assert_eq!(only_fold(&open).duration_ms, fold.duration_ms);
        assert_eq!(open.iter().filter(|row| matches!(row, DisplayRow::Assistant { .. })).count(), 3);
    }

    #[test]
    fn objectif_la_reprise_attend_le_depart_du_nouveau_tour_pour_le_minuteur() {
        let log = goal_after_pause();
        for (len, since) in [(5, None), (6, Some(4_123_000)), (8, None), (9, Some(4_129_000))] {
            let display = plan(&thread(&log[..len], true), true);
            assert_eq!(display[1], DisplayRow::Working { since });
        }
    }

    #[test]
    fn objectif_sans_mesure_certaine_aucune_duree() {
        for change in 0..10 {
            let mut log = goal_after_pause();
            match change {
                0 => log[6].message = Some(MessageKind::Progress),
                1 => log[6].turn = Some(8),
                2 => log[6].ts_ms = log[5].ts_ms,
                3 => log[6].ts_ms = log[5].ts_ms - 1,
                4 => log[5].turn = None,
                5 => log[5].ts_ms = log[3].ts_ms - 1,
                6 => { log.remove(5); }
                7 => { log.remove(6); }
                8 => { log.remove(1); }
                _ => { log.remove(8); }
            }
            let display = plan(&thread(&log, false), false);
            assert_eq!(only_fold(&display).duration_ms, None, "cas {change}");
        }
        let mut log = goal_after_pause();
        log.push(in_turn(7, notice("turn.interrupted", "Stop")));
        assert!(plan(&thread(&log, false), false).iter().all(|r| !matches!(r, DisplayRow::Fold(_))));
    }

    /// Une consigne reçue pendant qu'une commande tourne ne la replie pas : elle reste la ligne
    /// vivante du tour. Le message du tour suivant, lui, ferme bien celui d'avant.
    #[test]
    fn une_consigne_laisse_la_commande_active() {
        let mut log = vec![in_turn(1, user_at("go", 0)), in_turn(1, think("je lance")), in_turn(1, cell_at("a", "sleep", 1000)), in_turn(1, user_at("et les tests", 2900))];
        let rows = thread(&log, true);
        assert!(matches!(&rows[2], Row::Guide(u) if u.text == "et les tests"));
        let p = plan(&rows, true);
        assert_eq!(dkinds(&p), ["user", "working", "work", "user"], "ni repli ni seconde ligne « Travaille »");
        assert_eq!(p[1], DisplayRow::Working { since: Some(0) }, "le tour dure depuis son premier message");
        assert!(matches!(&p[2], DisplayRow::Work { live: true, row } if matches!(work_mode(&row.items, true), WorkMode::Live)));
        assert!(fold_owners(&rows, true).is_empty());
        // Son résultat arrive après la consigne : la même ligne, finie.
        log.push(in_turn(1, result("a", "ok")));
        let rows = thread(&log, true);
        assert!(matches!(&plan(&rows, true)[2], DisplayRow::Work { live: false, row } if tool(&row.items[1]).result.is_some()));
        // Tour fini : son travail se replie, avec la durée du tour entier.
        log.push(in_turn(1, say_at("fini", 9000)));
        let rows = thread(&log, false);
        let p = plan(&rows, false);
        assert_eq!(dkinds(&p), ["user", "fold", "user", "assistant"]);
        assert!(matches!(&p[1], DisplayRow::Fold(f) if f.duration_ms == Some(9000)));
        // Un vrai nouveau tour n'est pas une consigne.
        log.extend([in_turn(2, user_at("suite", 10_000)), in_turn(2, cell_at("b", "x", 11_000))]);
        let rows = thread(&log, true);
        assert!(matches!(&rows[4], Row::User(u) if u.text == "suite"));
        assert_eq!(dkinds(&plan(&rows, true)), ["user", "fold", "user", "assistant", "user", "working", "work"]);
        // Sans numéro de tour (ancien harness) : chaque message ouvre un tour, comme avant.
        assert!(thread(&[user("a"), user("b")], true).iter().all(|r| matches!(r, Row::User(_))));
    }

    /// Un tour guidé deux fois : comme T3, un repli et une durée, celle du tour entier. Les consignes et
    /// la dernière réponse restent en vue ; le reste s'ouvre avec le repli.
    #[test]
    fn un_tour_guide_deux_fois_n_a_qu_une_duree() {
        let log = [
            user_at("go", 0),
            cell_at("a", "x", 1_000),
            say_at("premier jet", 6_000),
            user_at("plus court", 13_000),
            cell_at("b", "y", 14_000),
            user_at("en français", 20_000),
            cell_at("c", "z", 26_000),
            say_at("fini", 33_000),
        ]
        .map(|e| in_turn(1, e));
        let rows = thread(&log, false);
        let p = plan(&rows, false);
        assert_eq!(dkinds(&p), ["user", "fold", "user", "user", "assistant"]);
        let folds: Vec<_> = p.iter().filter_map(|r| if let DisplayRow::Fold(f) = r { Some((f.id.clone(), fold_label(f.duration_ms))) } else { None }).collect();
        assert_eq!(folds.iter().map(|(_, label)| label.as_str()).collect::<Vec<_>>(), ["Worked for 33s"]);
        assert!(matches!(&p[4], DisplayRow::Assistant { row, meta: true } if row.text == "fini"));
        assert_eq!(fold_owners(&rows, false).len(), 4, "trois étapes et la première réponse");
        let open = plan_timeline(&rows, &PlanOptions { expanded: HashSet::from([folds[0].0.clone()]), ..Default::default() });
        assert_eq!(dkinds(&open), ["user", "fold", "work", "assistant", "user", "work", "user", "work", "assistant"]);
        // Coupé après une consigne, il reste ouvert en entier, comme tout tour interrompu.
        let mut cut = log[..5].to_vec();
        cut.push(in_turn(1, notice("turn.interrupted", "Stop")));
        assert_eq!(dkinds(&plan(&thread(&cut, false), false)), ["user", "work", "assistant", "user", "work", "notice"]);
    }

    #[test]
    fn deux_textes_d_une_consigne_restent_une_consigne() {
        let two = |turn, a: &str, b: &str| in_turn(turn, entry(Role::User, vec![Block::text(a), Block::text(b)]));
        let rows = thread(&[two(1, "go", "vite"), two(1, "et", "aussi"), two(2, "suite", "fin")], true);
        let guides: Vec<bool> = rows.iter().map(|r| matches!(r, Row::Guide(_))).collect();
        assert_eq!(guides, [false, false, true, true, false, false]);
    }

    /// Une consigne n'est pas la fin du tour : l'appel de mission qui attend n'est pas coupé et les
    /// images déjà montrées vont à la réponse.
    #[test]
    fn une_consigne_ne_coupe_ni_mission_ni_images() {
        let mission = || in_turn(1, entry(Role::Assistant, vec![tool_use("m", "spawn_task", json!({"title": "Revue"}))]));
        let state = |next: i64| {
            let rows = thread(&[in_turn(1, user("go")), mission(), in_turn(next, user("encore"))], true);
            rows.iter().find_map(|r| if let Row::Mission(m) = r { Some(m.state) } else { None })
        };
        assert_eq!(state(1), Some(CallState::Running));
        assert_eq!(state(2), Some(CallState::Cut));
        let image = ImageRef { sha256: "1".into(), mime_type: "image/png".into(), width: 1, height: 1, label: None, path: Some("/i/1.png".into()) };
        let seen = Block::ToolResult { tool_use_id: "a".into(), status: "ok".into(), output: None, error: None, images: Some(vec![image]) };
        let shown = |next: i64| {
            let log = [in_turn(1, user("trace")), in_turn(1, cell("a", "show")), in_turn(1, entry(Role::Tool, vec![seen.clone()])), in_turn(next, user("en bleu")), in_turn(next, say("Voilà."))];
            thread(&log, false).iter().find_map(|r| if let Row::Assistant(a) = r { Some(a.shown.len()) } else { None })
        };
        assert_eq!((shown(1), shown(2)), (Some(1), Some(0)));
        // Une réponse donnée avant la consigne passe dans le repli : ses images suivent la dernière.
        let log = [
            in_turn(1, user("trace")), in_turn(1, cell("a", "show")), in_turn(1, entry(Role::Tool, vec![seen.clone()])),
            in_turn(1, say("Voilà.")), in_turn(1, user("en bleu")), in_turn(1, say("En bleu.")),
        ];
        let each: Vec<usize> = thread(&log, false).iter().filter_map(|r| if let Row::Assistant(a) = r { Some(a.shown.len()) } else { None }).collect();
        assert_eq!(each, [0, 1]);
    }

    /// « groupTurns : un tour par message de l'utilisateur, ce qui précède forme un tour sans message »
    #[test]
    fn group_turns_par_message() {
        let rows = build_rows(&[say("reprise"), user("a"), cell("c", "x"), result("c", "ok"), say("ok"), user("b"), say("fini")], true);
        let turns = group_turns(&plan(&rows, false));
        assert_eq!(turns.iter().map(|t| t.user).collect::<Vec<_>>(), [false, true, true]);
        assert_eq!(
            turns.iter().map(|t| dkinds(&t.rows)).collect::<Vec<_>>(),
            [vec!["assistant"], vec!["user", "fold", "assistant"], vec!["user", "assistant"]]
        );
        assert_eq!(turns[1].id, format!("turn:{}", rows[1].id()));
        assert!(group_turns(&[]).is_empty());
    }

    /// « foldOwners : le repli qui cache chaque ligne, rien pour le tour en cours »
    #[test]
    fn fold_owners_par_ligne() {
        let rows = build_rows(&[user("a"), think("hmm"), cell("c", "x"), result("c", "ok"), say("ok"), user("b"), cell("d", "y")], true);
        let p = plan(&rows, true);
        let fold = p.iter().find(|r| r.kind() == "fold").unwrap();
        let owners = fold_owners(&rows, true);
        assert_eq!(owners.len(), 1);
        assert_eq!(owners.get(rows[1].id()).map(String::as_str), Some(fold.id()));
        assert_eq!(fold_owners(&rows, false).get(rows[4].id()), Some(&format!("fold:{}", rows[4].id())));
    }

    /// « la virtualisation commence au-delà de 16 tours »
    #[test]
    fn virtualisation() {
        assert_eq!(VIRTUALIZE_AFTER, 16);
    }

    fn tool_item(code: &str, result: Option<&str>) -> WorkItem {
        WorkItem::Tool(ToolItem {
            id: "1".into(),
            ts: 0,
            name: "run_code".into(),
            title: None,
            engine: false,
            code: code.into(),
            result: result.map(|s| ToolResult { status: s.into(), output: None, error: None, images: 0 }),
        })
    }

    /// « présentation d'un groupe : vivant, unique ou repliable »
    #[test]
    fn presentation_d_un_groupe() {
        let t = tool_item("x", None);
        let thought = WorkItem::Reasoning { id: "2".into(), ts: 0, text: "hmm".into() };
        assert_eq!(work_mode(std::slice::from_ref(&t), true), WorkMode::Live);
        assert_eq!(work_mode(std::slice::from_ref(&t), false), WorkMode::Single);
        assert_eq!(work_mode(std::slice::from_ref(&thought), false), WorkMode::Toggle);
        assert_eq!(work_mode(&[t.clone(), t], false), WorkMode::Toggle);
    }

    /// « libellés d'un appel et résumé d'un groupe »
    #[test]
    fn libelles_et_resume() {
        let ok = tool_item("# note\nimport os\n", Some("ok"));
        let failed = tool_item("# note\nimport os\n", Some("timed_out"));
        let running = tool_item("# note\nimport os\n", None);
        assert_eq!(item_label(&ok, false), "Ran code · import os");
        assert_eq!(item_label(&failed, false), "Code failed · import os");
        assert_eq!(item_label(&running, true), "Running code · import os");
        assert_eq!(code_summary("\n  \n# c\n x = 1"), "x = 1");
        // Nommée par l'agent : son titre, et ce qui lui est arrivé quand elle n'a pas réussi.
        let named = |item: &WorkItem| match item.clone() {
            WorkItem::Tool(tool) => WorkItem::Tool(ToolItem { title: Some("Lire les types".into()), ..tool }),
            other => other,
        };
        assert_eq!(item_label(&named(&ok), false), "Lire les types");
        assert_eq!(item_label(&named(&running), true), "Lire les types");
        assert_eq!(item_label(&named(&failed), false), "Failed · Lire les types");
        assert_eq!(item_label(&named(&running), false), "No result · Lire les types");
        assert_eq!(item_label(&named(&tool_item("x", Some("no_result"))), false), "No result · Lire les types");
        assert_eq!(item_label(&named(&tool_item("x", Some("denied"))), false), "Denied · Lire les types");
        assert_eq!(item_label(&named(&tool_item("x", Some("interrupted"))), false), "Interrupted · Lire les types");
        let thought = WorkItem::Reasoning { id: "r".into(), ts: 0, text: "a".into() };
        assert_eq!(group_summary(std::slice::from_ref(&ok)), "Ran 1 step");
        assert_eq!(group_summary(&[ok, failed, thought.clone()]), "Ran 2 steps");
        assert_eq!(group_summary(std::slice::from_ref(&thought)), "Thinking");
        assert_eq!(group_summary(&[thought.clone(), thought]), "Thinking (×2)");
    }

    #[test]
    fn etape_titree_en_cours_annonce_son_etat() {
        let bash = |status| {
            let WorkItem::Tool(tool) = tool_item("pwd", status) else { unreachable!() };
            WorkItem::Tool(ToolItem { name: "bash".into(), title: Some("Lire les types".into()), ..tool })
        };
        let running = bash(None);
        let completed = bash(Some("ok"));
        let label = item_label(&running, true);
        assert_eq!(label, item_label(&completed, false));
        assert_eq!(item_accessible_label(&running, true, &label), "Running · Lire les types");
        assert_eq!(item_accessible_label(&completed, false, &label), "Lire les types");
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            assert_eq!(item_accessible_label(&running, true, &label), "En cours · Lire les types");
        });
    }

    /// Des tests qui échouent en arrière-plan : une étape du groupe, jamais un séparateur du fil.
    #[test]
    fn commande_d_arriere_plan_echouee_reste_dans_son_groupe() {
        let command = "cd api && bunx biome check --write . ; bunx tsc --noEmit";
        let failed = format!("Command 1-9 finished (failed): {command}");
        let rows = build_rows(&[user("a"), cell("c", "x"), result("c", "ok"), notice("kernel.job_finished", &failed), cell("d", "y"), result("d", "ok")], false);
        assert_eq!(kinds(&rows), ["user", "work"]);
        let items = &work(&rows[1]).items;
        assert_eq!(group_summary(items), "Ran 2 steps");
        assert_eq!(item_label(&items[1], false), format!("Failed · {command}"));
        assert!(tool_failed(&items[1]));
        // Seule après un message : sa ligne, coupée à la largeur du fil.
        let rows = build_rows(&[say("ok"), notice("kernel.job_finished", "Command 1-2 finished (timed out): bun test")], false);
        assert_eq!(work_mode(&work(&rows[1]).items, false), WorkMode::Single);
        assert_eq!(group_summary(&[work(&rows[1]).items[0].clone(), work(&rows[1]).items[0].clone()]), "2 commands failed");
        // Un ancien journal ne nomme pas la commande : la phrase reste.
        let rows = build_rows(&[say("ok"), notice("kernel.job_finished", "Command 1-2 finished (failed)")], false);
        assert_eq!(kinds(&rows)[1], "notice");
    }

    #[test]
    fn resume_compte_seulement_les_commandes_executees() {
        let bash = |status| {
            let WorkItem::Tool(tool) = tool_item("pwd", status) else { unreachable!() };
            WorkItem::Tool(ToolItem { name: "bash".into(), ..tool })
        };
        let mixed = [bash(Some("ok")), bash(Some("denied"))];
        assert_eq!(group_summary(&mixed), "Ran 1 command, 1 denied");
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            assert_eq!(group_summary(&mixed), "1 commande exécutée, 1 refusée");
        });
        let thought = WorkItem::Reasoning { id: "r".into(), ts: 0, text: "a".into() };
        assert_eq!(group_summary(&[thought, bash(Some("denied"))]), "1 denied");
        assert_eq!(
            group_summary(&[bash(Some("error")), bash(Some("interrupted")), bash(None), bash(Some("no_result"))]),
            "Ran 1 command, 1 interrupted, 2 without a result",
        );
    }

    /// « aperçu d'une réflexion : Markdown aplati, dernier paragraphe en cours »
    #[test]
    fn apercu_reflexion() {
        assert_eq!(thought_preview("## Plan\n- **lire** `a.ts`\n- [doc](x)", 2048), "Plan lire a.ts doc");
        assert_eq!(live_thought_line("premier\n\nsecond *point*"), "second point");
    }

    /// « durée compacte façon T3 »
    #[test]
    fn duree_compacte() {
        assert_eq!(format_duration(850.0), "850ms");
        assert_eq!(format_duration(4_240.0), "4.2s");
        assert_eq!(format_duration(37_000.0), "37s");
        assert_eq!(format_duration(59_600.0), "1m 0s");
        assert_eq!(format_duration(125_000.0), "2m 5s");
        assert_eq!(format_duration(3_780_000.0), "1h 3m 0s");
        assert_eq!(format_duration(7_200_000.0), "2h");
        assert_eq!(format_duration(-1.0), "0ms");
    }

    /// « minuteur du tour en cours »
    #[test]
    fn minuteur() {
        assert_eq!(format_working_timer(0, 12_900), "12s");
        assert_eq!(format_working_timer(0, 61_000), "1m 1s");
        assert_eq!(format_working_timer(5_000, 0), "0s");
    }

    /// « heure d'une ligne selon le jour »
    #[test]
    fn heure_selon_le_jour() {
        let at = |y, mo, d, h, mi| Local.with_ymd_and_hms(y, mo, d, h, mi, 0).single().unwrap().timestamp_millis();
        let now = at(2026, 11, 29, 18, 0);
        assert_eq!(format_timestamp(at(2026, 11, 29, 9, 5), now), "09:05");
        assert_eq!(format_timestamp(at(2026, 11, 28, 23, 59), now), "yesterday at 23:59");
        assert_eq!(format_timestamp(at(2026, 11, 3, 14, 5), now), "11/03 14:05");
        assert_eq!(format_timestamp(at(2025, 1, 2, 8, 0), now), "01/02/2025 08:00");
    }

    /// « le séparateur daté : aujourd'hui, hier, sinon la date complète »
    #[test]
    fn separateur_date() {
        let at = |y, mo, d, h, mi| Local.with_ymd_and_hms(y, mo, d, h, mi, 0).single().unwrap().timestamp_millis();
        let now = at(2026, 12, 8, 1, 30);
        assert_eq!(format_time_break(at(2026, 12, 8, 0, 5), now), "Today at 00:05");
        assert_eq!(format_time_break(at(2026, 12, 7, 18, 2), now), "Yesterday at 18:02");
        assert_eq!(format_time_break(at(2026, 11, 3, 9, 0), now), "11/03/2026 at 09:00");
        assert_eq!(format_time_break(at(2025, 1, 2, 8, 0), now), "01/02/2025 at 08:00");
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            assert_eq!(format_time_break(at(2025, 1, 2, 8, 0), now), "02/01/2025 à 08:00");
            assert_eq!(format_timestamp(at(2026, 11, 3, 9, 0), now), "03/11 09:00");
            assert_eq!(format_time_break(at(2026, 12, 7, 18, 2), now), "Hier à 18:02");
            assert_eq!(format_duration(4_240.0), "4,2s");
        });
    }

    /// « un séparateur daté avant le premier message, et après une pause d'au moins 30 min
    /// depuis la fin du tour d'avant (pas depuis son message) »
    #[test]
    fn separateurs_apres_une_pause() {
        let user = |id: &str, ts: i64| Row::User(UserRow { id: id.into(), ts, text: id.into(), quoted: None, origin: None });
        let reply = |id: &str, ts: i64| Row::Assistant(AssistantRow { id: id.into(), ts, text: id.into(), progress: false, shown: vec![] });
        let min = 60_000;
        let rows = vec![
            user("u1", 0),
            reply("a1", 50 * min),
            // 10 min après la fin du tour d'avant, qui a duré 50 min : pas de séparateur.
            user("u2", 60 * min),
            reply("a2", 61 * min),
            // Pile 30 min après : séparateur.
            user("u3", 91 * min),
        ];
        let breaks: Vec<(String, bool)> = plan_timeline(&rows, &PlanOptions::default())
            .into_iter()
            .filter_map(|r| match r {
                DisplayRow::User { row, time_break } => Some((row.id, time_break)),
                _ => None,
            })
            .collect();
        assert_eq!(breaks, [("u1".to_string(), true), ("u2".to_string(), false), ("u3".to_string(), true)]);
    }

    /// « actions d'approbation : refuser et approuver, portées larges si groupable »
    #[test]
    fn actions_d_approbation() {
        let simple = approval_options(false);
        assert_eq!(
            simple.iter().map(|o| (o.label, o.decision, o.scope, o.placement)).collect::<Vec<_>>(),
            [("Deny", AnswerDecision::Deny, Scope::Once, ApprovalPlacement::Primary), ("Approve", AnswerDecision::Allow, Scope::Once, ApprovalPlacement::Primary)]
        );
        let grouped = approval_options(true);
        assert_eq!(
            grouped.iter().filter(|o| o.placement == ApprovalPlacement::More).map(|o| (o.decision, o.scope)).collect::<Vec<_>>(),
            [(AnswerDecision::Allow, Scope::Turn), (AnswerDecision::Allow, Scope::Task)]
        );
        assert_eq!(grouped.iter().find(|o| o.key == "allow").map(|o| o.tone), Some(ApprovalTone::Default));
    }

    /// « présentation d'une demande selon sa nature »
    #[test]
    fn presentation_d_une_demande() {
        assert_eq!(approval_presentation(RequestKind::Tool, "run_code").icon, ApprovalIcon::Terminal);
        assert_eq!(approval_presentation(RequestKind::Tool, "fs.write").icon, ApprovalIcon::SquarePen);
        assert_eq!(approval_presentation(RequestKind::HostCall, "mcp.call").icon, ApprovalIcon::Hammer);
        assert_eq!(approval_presentation(RequestKind::Trust, "run_code").icon, ApprovalIcon::Wrench);
    }

    fn mission(id: &str, name: &str, input: Value) -> Entry {
        entry(Role::Assistant, vec![tool_use(id, name, input)])
    }

    /// « AC-3.2 : spawn_task et plan_tasks deviennent des lignes de mission, avec l'état de leur appel »
    #[test]
    fn lignes_de_mission() {
        let rows = build_rows(
            &[
                user("Lance une mission"),
                mission("p", "plan_tasks", json!({"tasks": [{"id": "a"}, {"id": "b"}, {"id": "c"}]})),
                result_out("p", "ok", "plan p1"),
                mission("w", "mcp__kernel__spawn_task", json!({"title": "Audit"})),
                result_out("w", "error", "refusé"),
                mission("x", "spawn_task", json!({})),
            ],
            true,
        );
        let missions: Vec<_> = rows
            .iter()
            .filter_map(|r| if let Row::Mission(m) = r { Some((m.title.as_str(), m.plan, m.total, m.state)) } else { None })
            .collect();
        assert_eq!(
            missions,
            [("Mission plan", true, 3, CallState::Done), ("Audit", false, 0, CallState::Failed), ("Worker", false, 0, CallState::Running)]
        );
        assert!(!rows.iter().any(|r| matches!(r, Row::Work(_))));
    }

    /// « AC-3.2 : un appel de mission sans réponse est coupé par un nouveau message ou la fin du travail ; il ne se replie pas »
    #[test]
    fn mission_coupee() {
        let entries = [user("Mission"), mission("w", "spawn_task", json!({"title": "A"})), say("Lancé."), user("Et ensuite ?"), say("Rien.")];
        let state = |rows: Vec<Row>| rows.iter().find_map(|r| if let Row::Mission(m) = r { Some(m.state) } else { None });
        assert_eq!(state(build_rows(&entries, true)), Some(CallState::Cut));
        assert_eq!(state(build_rows(&entries[..3], false)), Some(CallState::Cut));
        let rows = build_rows(&[user("Mission"), think("je découpe"), mission("w", "spawn_task", json!({"title": "A"})), result("w", "ok"), say("Lancé.")], false);
        assert_eq!(dkinds(&plan(&rows, false)), ["user", "fold", "mission", "assistant"]);
    }

    /// notices.test.ts « le fil : l'avertissement de quota une fois par fenêtre, les notices masquées ne coupent rien »
    #[test]
    fn avertissement_de_quota_une_fois() {
        let rows = build_rows(
            &[
                notice("engine.claude.rate_limit", "rate limit seven_day: allowed_warning"),
                notice("engine.claude.rate_limit", "rate limit seven_day: allowed_warning"),
                notice("engine.claude.rate_limit", "rate limit five_hour: allowed_warning"),
                notice("engine.claude.rate_limit", "rate limit seven_day: rejected"),
                notice("task.closed", "task closed"),
                notice("engine.custom.thing", "brut"),
            ],
            true,
        );
        let seen: Vec<_> = rows.iter().map(|r| if let Row::Notice(n) = r { (n.label.clone(), n.failed) } else { panic!() }).collect();
        assert_eq!(
            seen,
            [
                ("Usage limit for 7 days nearly reached".to_string(), false),
                ("Usage limit for 5 hours nearly reached".to_string(), false),
                ("Usage limit for 7 days reached".to_string(), true),
                ("brut".to_string(), false),
            ]
        );
        let Some(Row::Notice(last)) = rows.last() else { panic!() };
        assert_eq!((last.notice.as_str(), last.text.as_str(), last.detail.as_str()), ("engine.custom.thing", "brut", ""));
    }

    /// « un changement de moteur repris devient un avertissement avec l'erreur, à sa place »
    #[test]
    fn un_changement_de_moteur_repris_dit_son_erreur() {
        let entries = vec![notice("task.engine_changed", "claude>codex"), notice("task.engine_changed", "codex>claude")];
        let mut rows = build_rows(&entries, false);
        let back = entries[1].seq;
        mark_reverted_switches(&mut rows, &std::collections::BTreeMap::from([(back, "modèle inconnu".to_string())]));
        let seen: Vec<_> = rows.iter().map(|r| if let Row::Notice(n) = r { (n.label.clone(), n.detail.clone(), n.failed) } else { panic!() }).collect();
        assert_eq!(
            seen,
            [
                ("Claude Code → Codex".to_string(), String::new(), false),
                ("Codex failed to start. This session will stay on Claude Code".to_string(), "modèle inconnu".to_string(), true),
            ]
        );
    }
}
