//! Port de `settings/follow.ts` — suivre les sessions (lot 5, AC-5.2 ; Codescape,
//! `screens/{activity,approvals,slots,journal}.rs`) : l'activité gardée en mémoire depuis
//! l'ouverture de la fenêtre, les cartes en attente, les décisions lues au journal
//! (`permission.decided`), les groupes du suivi des sessions et le résumé d'un événement du
//! journal. Le texte du journal vient de la machine et de modèles : il n'est jamais interprété,
//! seulement repris tel quel en texte. Pur.

use inser_core::harness::schedule::SCHEDULED_TIME_LIMIT_ERROR;
use inser_core::i18n::{is_fr, tr};
use inser_core::tr_format;

use std::cmp::Ordering;
use std::collections::HashMap;

use chrono::{Datelike, Local, TimeZone, Timelike};
use serde_json::{Map, Value};

use crate::harness::{Card, JournalEvent, PlacesView, QuestionRequest, TaskState, TaskView, Update};
use crate::thread::approval::card_presentation;
use crate::thread::notices::user_stop_error;

// ---------- activité ----------

/// Comme Codescape : les cinquante plus récents.
pub const ACTIVITY_MAX: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ActivityKind {
    Card,
    Failed,
    Idle,
    Closed,
}

impl ActivityKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Card => "card",
            Self::Failed => "failed",
            Self::Idle => "idle",
            Self::Closed => "closed",
        }
    }
}

/// Un fait reçu du harness depuis l'ouverture de la fenêtre.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivityItem {
    pub id: String,
    pub task_id: String,
    pub kind: ActivityKind,
    pub text: String,
    /// Heure de réception, en ms.
    pub at: i64,
}

/// Les statuts ne donnent que le diagnostic de fin. Le code historique est ambigu.
fn stop_status(error: &str) -> Option<(&'static str, bool)> {
    if error == SCHEDULED_TIME_LIMIT_ERROR {
        Some((tr("Turn stopped · the rule's time limit was reached", "Tour arrêté · durée maximale de la règle atteinte"), true))
    } else if user_stop_error(error) {
        Some((tr("Turn stopped", "Tour arrêté"), false))
    } else {
        None
    }
}

/// Le fait d'une update, s'il en est un : une carte posée, une fin de tour (en échec si elle
/// porte une erreur), un démarrage impossible, une fermeture. `before` : l'état connu de la
/// tâche avant l'update ; un état répété, ou une tâche que la fenêtre ne connaît pas, ne fait rien.
pub fn activity_of(u: &Update, before: Option<TaskState>, at: i64) -> Option<ActivityItem> {
    match u {
        Update::Card { card } => {
            let what = if card.summary.is_empty() { &card.name } else { &card.summary };
            Some(ActivityItem {
                id: format!("card-{}", card.id),
                task_id: card.task_id.clone(),
                kind: ActivityKind::Card,
                text: format!("{} · {what}", card_presentation(card).label),
                at,
            })
        }
        Update::Status { task_id, state, error } => {
            let before = before?;
            if before == *state {
                return None;
            }
            let item = |kind: ActivityKind, text: String| ActivityItem {
                id: format!("{}-{task_id}-{at}", kind.as_str()),
                task_id: task_id.clone(),
                kind,
                text,
                at,
            };
            if *state == TaskState::Idle && let Some((line, failed)) = error.as_deref().and_then(stop_status) {
                return Some(item(if failed { ActivityKind::Failed } else { ActivityKind::Idle }, line.into()));
            }
            let error = error.as_deref().map(str::trim).filter(|e| !e.is_empty());
            match state {
                TaskState::Idle => Some(match error {
                    Some(e) => item(ActivityKind::Failed, tr_format!("Turn failed · {e}", "Tour en échec · {e}")),
                    None => item(ActivityKind::Idle, tr("Turn completed", "Tour terminé").into()),
                }),
                TaskState::Failed => Some(item(
                    ActivityKind::Failed,
                    tr_format!("Could not start · {}", "Démarrage impossible · {}", error.unwrap_or(tr("unknown reason", "raison inconnue"))),
                )),
                TaskState::Closed => Some(item(ActivityKind::Closed, tr("Session closed", "Session fermée").into())),
                _ => None,
            }
        }
        _ => None,
    }
}

/// La liste avec le fait de `u` en tête (une carte réannoncée remplace la sienne) ; rien : `None`
/// (la liste ne change pas).
pub fn record_activity(list: &[ActivityItem], u: &Update, before: Option<TaskState>, at: i64) -> Option<Vec<ActivityItem>> {
    let item = activity_of(u, before, at)?;
    let mut out = Vec::with_capacity(ACTIVITY_MAX);
    out.push(item.clone());
    out.extend(list.iter().filter(|a| a.id != item.id).cloned());
    out.truncate(ACTIVITY_MAX);
    Some(out)
}

/// Sections de la page Activité, dans l'ordre.
pub fn activity_sections() -> [(ActivityKind, &'static str); 4] {
    [
        (ActivityKind::Card, tr("Approval requests", "Demandes d'approbation")),
        (ActivityKind::Failed, tr("Failures", "Échecs")),
        (ActivityKind::Idle, tr("Completed turns", "Tours terminés")),
        (ActivityKind::Closed, tr("Closed sessions", "Sessions fermées")),
    ]
}

// ---------- sessions et cartes ----------

/// La session où vit une tâche : la sienne, ou la session mère d'un chat latéral.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionRef {
    pub id: String,
    pub side: bool,
}

/// `side_of(task)` : la session mère d'un chat latéral (`catalog[task].side`), sinon `None`.
pub fn session_of(side_of: impl Fn(&str) -> Option<String>, task_id: &str) -> SessionRef {
    match side_of(task_id) {
        Some(parent) if !parent.is_empty() => SessionRef { id: parent, side: true },
        _ => SessionRef { id: task_id.to_string(), side: false },
    }
}

/// Comparaison « naturelle » (`localeCompare` avec `numeric: true`) : les nombres par valeur.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let mut n = String::new();
                while let Some(c) = x.peek().copied().filter(char::is_ascii_digit) {
                    n.push(c);
                    x.next();
                }
                let mut m = String::new();
                while let Some(d) = y.peek().copied().filter(char::is_ascii_digit) {
                    m.push(d);
                    y.next();
                }
                let (n, m) = (n.trim_start_matches('0'), m.trim_start_matches('0'));
                let o = n.len().cmp(&m.len()).then_with(|| n.cmp(m));
                if o != Ordering::Equal {
                    return o;
                }
            }
            (Some(c), Some(d)) => {
                let o = c.to_lowercase().cmp(d.to_lowercase()).then(c.cmp(&d));
                if o != Ordering::Equal {
                    return o;
                }
                x.next();
                y.next();
            }
        }
    }
}

/// Toutes les cartes en attente (chats latéraux compris), dans l'ordre de leur numéro.
pub fn pending_cards<'a>(cards: impl IntoIterator<Item = &'a Card>) -> Vec<&'a Card> {
    let mut out: Vec<&Card> = cards.into_iter().collect();
    out.sort_by(|a, b| natural_cmp(&a.id, &b.id));
    out
}

// ---------- décisions du journal ----------

fn scope_label(scope: &str) -> Option<&'static str> {
    match scope {
        "once" => Some(tr("this time", "cette fois")),
        "turn" => Some(tr("for this turn", "pour le tour")),
        "task" => Some(tr("for this session", "pour la session")),
        _ => None,
    }
}

fn s(v: Option<&Value>) -> Option<&str> {
    v.and_then(Value::as_str).filter(|s| !s.is_empty())
}

fn obj(v: Option<&Value>) -> Option<&Map<String, Value>> {
    v.and_then(Value::as_object)
}

fn verdict(p: &Map<String, Value>) -> Option<&str> {
    s(obj(p.get("decision")).and_then(|d| d.get("decision")))
}

/// Tes réponses, ce qu'elles ont couvert, et les refus de la politique ; ses autorisations de
/// routine sont omises.
pub fn decisions_of(events: &[JournalEvent]) -> Vec<&JournalEvent> {
    events.iter().filter(|e| notable_decision(e)).collect()
}

/// Une décision que [`decisions_of`] garde : ta réponse, une autorisation durable, ou un refus.
pub fn notable_decision(e: &JournalEvent) -> bool {
    e.kind == "permission.decided" && (matches!(s(e.payload.get("by")), Some("human" | "grant")) || verdict(&e.payload) == Some("deny"))
}

/// Une décision de refus (`permission.decided` dont le verdict est `deny`).
pub fn denied_decision(e: &JournalEvent) -> bool {
    e.kind == "permission.decided" && verdict(&e.payload) == Some("deny")
}

/// Une décision lue : autorisée ou non, par qui, sa portée et ce qu'elle visait, la raison d'un refus.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    pub allowed: bool,
    pub who: String,
    pub details: Vec<String>,
    pub reason: Option<String>,
}

pub fn decision_of(e: &JournalEvent) -> Decision {
    let p = &e.payload;
    let allowed = verdict(p) == Some("allow");
    let by = s(p.get("by"));
    let grant = obj(p.get("grant"));
    let who = match by {
        Some("human") => tr("You", "Toi").to_string(),
        Some("grant") => tr_format!("Covered by {}", "Couvert par {}", s(grant.and_then(|g| g.get("cardId"))).unwrap_or(tr("a permission", "une autorisation"))),
        _ => tr("Policy", "Politique").to_string(),
    };
    let mut details = Vec::new();
    let scope = s(p.get("scope")).or_else(|| s(grant.and_then(|g| g.get("scope"))));
    if allowed && let Some(label) = scope.and_then(scope_label) {
        details.push(label.to_string());
    }
    for key in ["cardId", "key"] {
        if let Some(v) = s(p.get(key)) {
            details.push(v.to_string());
        }
    }
    if let Some(turn) = e.turn {
        details.push(tr_format!("turn {turn}", "tour {turn}"));
    }
    let reason = if allowed { None } else { s(obj(p.get("decision")).and_then(|d| d.get("reason"))).map(str::to_string) };
    Decision { allowed, who, details, reason }
}

// ---------- suivi des sessions ----------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlotRow {
    pub task_id: String,
    pub detail: String,
    pub failed: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SlotGroups {
    pub waiting: Vec<SlotRow>,
    pub queued: Vec<SlotRow>,
    pub running: Vec<SlotRow>,
    pub finished: Vec<SlotRow>,
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n > 1 || (n == 0 && !is_fr()) { many } else { one })
}

/// Les sessions montrées en quatre groupes (Codescape, `slots.rs`) : celles qui attendent une
/// décision (la leur ou celle d'un de leurs chats latéraux), celles dont le tour attend une place
/// de son moteur, celles qui travaillent, et les autres. L'ordre reçu est gardé.
pub fn slot_groups<'a>(
    tasks: &[TaskView],
    cards: impl IntoIterator<Item = &'a Card>,
    side_of: impl Fn(&str) -> Option<String>,
    places: Option<&PlacesView>,
    engine_name: impl Fn(&str) -> String,
    time: impl Fn(i64) -> String,
) -> SlotGroups {
    slot_groups_with_questions(tasks, cards, [], side_of, places, engine_name, time)
}

/// Une question bloque le tour autant qu'une autorisation, mais ne permet jamais d'exécuter
/// une commande. Les deux peuvent coexister, y compris dans le chat latéral de la session.
pub fn slot_groups_with_questions<'a>(
    tasks: &[TaskView],
    cards: impl IntoIterator<Item = &'a Card>,
    questions: impl IntoIterator<Item = &'a QuestionRequest>,
    side_of: impl Fn(&str) -> Option<String>,
    places: Option<&PlacesView>,
    engine_name: impl Fn(&str) -> String,
    time: impl Fn(i64) -> String,
) -> SlotGroups {
    let mut queued: HashMap<&str, String> = HashMap::new();
    for e in places.map(|p| p.engines.as_slice()).unwrap_or_default() {
        let taken = e.running.len();
        let full = tr_format!("{} is full ({taken}/{})", "{} est plein ({taken}/{})", engine_name(&e.engine), e.limit.map_or(taken, |l| l as usize));
        for q in &e.queued {
            queued.insert(&q.task, tr_format!("{full} · queued since {}", "{full} · en file depuis {}", time(q.since_ms)));
        }
    }
    let mut asked: HashMap<String, Vec<&Card>> = HashMap::new();
    for c in pending_cards(cards) {
        let id = session_of(&side_of, &c.task_id).id;
        asked.entry(id).or_default().push(c);
    }
    let mut replies = HashMap::new();
    for request in questions {
        let id = session_of(&side_of, &request.task_id).id;
        let (count, _) = replies.entry(id).or_insert((0, request));
        *count += request.questions.len().max(1);
    }
    let mut out = SlotGroups::default();
    for t in tasks {
        let cards: &[&Card] = if t.state != TaskState::Closed { asked.get(&t.task_id).map(Vec::as_slice).unwrap_or_default() } else { &[] };
        let error = t.error.as_deref().map(str::trim).filter(|e| !e.is_empty());
        let row = |detail: String, failed: bool| SlotRow { task_id: t.task_id.clone(), detail, failed };
        if t.state != TaskState::Closed && let Some((count, request)) = replies.get(&t.task_id) {
            let mut detail = plural(*count, "question", "questions");
            if !cards.is_empty() {
                detail.push_str(&format!(" · {}", plural(cards.len(), tr("approval", "autorisation"), tr("approvals", "autorisations"))));
            }
            if let Some(q) = request.questions.first() {
                let text = first_line(&q.question);
                if !text.is_empty() {
                    detail.push_str(" · ");
                    detail.push_str(&chars_prefix(text, 160));
                    if text.chars().nth(160).is_some() {
                        detail.push('…');
                    }
                }
            }
            out.waiting.push(row(detail, false));
        } else if let Some(first) = cards.first() {
            let what = if first.summary.is_empty() { &first.name } else { &first.summary };
            out.waiting.push(row(
                tr_format!(
                    "{}: {what}",
                    "{} : {what}",
                    plural(cards.len(), tr("execution request", "demande d'exécution"), tr("execution requests", "demandes d'exécution"))
                ),
                false,
            ));
        } else if matches!(t.state, TaskState::Running | TaskState::Starting) {
            match queued.get(t.task_id.as_str()) {
                Some(line) => out.queued.push(row(line.clone(), false)),
                None => out.running.push(row(
                    if t.state == TaskState::Starting {
                        tr("Preparing the folder, kernel, and engine.", "Préparation du dossier, du noyau et du moteur.")
                    } else {
                        tr("Turn in progress.", "Tour en cours.")
                    }
                    .into(),
                    false,
                )),
            }
        } else if let Some((line, failed)) = t.error.as_deref().and_then(stop_status) {
            out.finished.push(row(line.into(), failed));
        } else {
            let failed = t.state == TaskState::Failed || error.is_some();
            let detail = match error {
                Some(e) => e.to_string(),
                None => match t.state {
                    TaskState::Failed => tr("Session failed to start.", "La session n'a pas pu démarrer."),
                    TaskState::Idle => tr("Turn complete · ready for your next message.", "Tour terminé · prête pour la consigne suivante."),
                    _ => tr("Session closed · folder retained.", "Session fermée · son dossier est conservé."),
                }
                .to_string(),
            };
            out.finished.push(row(detail, failed));
        }
    }
    out
}

// ---------- journal ----------

fn text<'a>(p: &'a Map<String, Value>, key: &str) -> &'a str {
    p.get(key).and_then(Value::as_str).unwrap_or("")
}

fn first_line(s: &str) -> &str {
    s.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("")
}

fn count(p: &Map<String, Value>, key: &str) -> usize {
    p.get(key).and_then(Value::as_array).map_or(0, Vec::len)
}

fn num(p: &Map<String, Value>, key: &str) -> String {
    match p.get(key) {
        Some(Value::Number(n)) => n.to_string(),
        _ => "0".into(),
    }
}

fn or(s: &str) -> &str {
    if s.is_empty() { "?" } else { s }
}

fn chars_prefix(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// Une ligne lisible pour chaque type que le harness écrit (Codescape, `journal.rs` `summary`).
pub fn journal_summary(e: &JournalEvent) -> String {
    let p = &e.payload;
    match e.kind.as_str() {
        "task.created" => {
            if p.get("inPlace") == Some(&Value::Bool(true)) {
                tr_format!("Folder {}, no worktree", "Dossier {}, sans worktree", or(text(p, "repo")))
            } else {
                tr_format!("Worktree of {} from {}", "Worktree de {} depuis {}", or(text(p, "repo")), or(&chars_prefix(text(p, "base"), 8)))
            }
        }
        "turn.started" => first_line(text(p, "consigne")).into(),
        "turn.finished" => tr_format!("Runs: {} · Denied: {} · Checkpoint {}", "{} exécution(s), {} refus · checkpoint {}",
            num(p, "executed"),
            num(p, "denied"),
            chars_prefix(text(p, "checkpoint"), 8)
        ),
        "turn.failed" => super::journal_turns::failure_excerpt(e, false).text,
        "engine.message" => first_line(text(p, "text")).into(),
        "tool.requested" => match obj(p.get("input")).and_then(|i| i.get("code")).and_then(Value::as_str) {
            Some(code) => format!("{} · {}", text(p, "name"), first_line(code)),
            None => text(p, "name").into(),
        },
        "permission.card" => text(p, "summary").into(),
        "permission.decided" => {
            let v = match verdict(p) {
                Some("allow") => tr("Allowed", "Autorisé"),
                Some("deny") => tr("Denied", "Refusé"),
                _ => "?",
            };
            let key = text(p, "key");
            let key = if key.is_empty() { String::new() } else { format!(" · {key}") };
            format!("{v} · {}{key}", text(p, "by"))
        }
        "kernel.exec" => first_line(text(p, "code")).into(),
        "kernel.output" => first_line(text(p, "text")).into(),
        "kernel.result" => {
            let status = text(p, "status");
            if status.is_empty() { text(p, "error").into() } else { status.into() }
        }
        "checkpoint.created" => tr_format!("{} · Files: {}", "{} · {} fichier(s)", chars_prefix(text(p, "commit"), 8), count(p, "changes")),
        "task.closed" => tr("Session closed", "Session fermée").into(),
        "task.reopened" => tr("Session resumed", "Session reprise").into(),
        "turn.interrupted" => tr("Turn interrupted by app shutdown", "Tour interrompu par l'arrêt de l'app").into(),
        "task.engine_exited" => tr_format!("Engine {} stopped", "Moteur {} arrêté", text(p, "engine")),
        "project.trust_asked" => tr_format!("Trust requested · {}", "Confiance demandée · {}", text(p, "summary")),
        "project.trusted" => tr_format!("Trusted project · {}", "Projet de confiance · {}", text(p, "project")),
        "project.trust_declined" => tr_format!("Not now · {}", "Pas maintenant · {}", text(p, "project")),
        "project.distrusted" => tr_format!("Trust revoked · {}", "Confiance révoquée · {}", text(p, "project")),
        _ => p
            .values()
            .filter_map(Value::as_str)
            .find(|v| !v.trim().is_empty())
            .map(|v| chars_prefix(first_line(v), 160))
            .unwrap_or_default(),
    }
}

/// « 14:02:31 » en heure locale ; un autre jour que `now_ms` : « 28/11 14:02:31 ».
pub fn clock(ms: i64, now_ms: i64) -> String {
    let (Some(d), Some(today)) = (Local.timestamp_millis_opt(ms).single(), Local.timestamp_millis_opt(now_ms).single()) else {
        return String::new();
    };
    let time = format!("{:02}:{:02}:{:02}", d.hour(), d.minute(), d.second());
    if d.date_naive() == today.date_naive() { time } else { tr_format!("{1:02}/{0:02} {time}", "{:02}/{:02} {time}", d.day(), d.month()) }
}

// ---------- développement ----------

/// Le nom lisible d'une isolation (`harness_status.sandbox`) ; une inconnue garde son nom technique.
pub fn sandbox_name(sandbox: &str) -> String {
    match sandbox {
        "appcontainer" => "AppContainer (Windows)",
        "seatbelt" => "Seatbelt (macOS)",
        "landlock" => "Landlock (Linux)",
        "container" => tr("Container", "Conteneur"),
        "host" => tr("Outside sandbox", "Hors sandbox"),
        other => other,
    }
    .to_string()
}

/// « Actif · par défaut » : le drapeau `engine.sandbox` et d'où vient sa valeur. Sans RPC
/// connu, la variable nommée est celle de termorcharness : préférer
/// [`engine_sandbox_state_for_rpc`] avec `rpc_protocol` du store.
pub fn engine_sandbox_state(on: bool, source: Option<&str>) -> String {
    engine_sandbox_state_for_rpc(on, source, None)
}

/// Comme [`engine_sandbox_state`], la variable nommée selon le harness connecté.
pub fn engine_sandbox_state_for_rpc(on: bool, source: Option<&str>, rpc: Option<u32>) -> String {
    let state = if on { tr("Active", "Actif") } else { tr("Disabled · engines run outside the sandbox", "Désactivé : les moteurs tournent hors sandbox") };
    match source.filter(|s| !s.is_empty()) {
        None => state.to_string(),
        Some(src) => {
            let label = match src {
                "default" => tr("by default", "par défaut"),
                "file" => "flags.json",
                "env" if crate::settings::flags::harness_name(rpc) == "orcharness" => {
                    tr("ORCHARNESS_KERNEL_FLAGS variable", "variable ORCHARNESS_KERNEL_FLAGS")
                }
                "env" => tr("TERMORCHARNESS_FLAGS variable", "variable TERMORCHARNESS_FLAGS"),
                "cli" => tr("--flag option", "option --flag"),
                "session" => "session",
                other => other,
            };
            format!("{state} · {label}")
        }
    }
}

/// Le harness ne connaît pas la méthode : « non disponible avec cette version », sans bouton.
pub fn unavailable(error: &str, method: &str) -> bool {
    crate::harness::unknown_method(error, method)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::{DeltaKind, EnginePlaces, QueuedTurn, RequestKind};
    use serde_json::json;

    fn card(id: &str, task: &str, summary: &str) -> Card {
        Card {
            root: None,
            id: id.into(),
            task_id: task.into(),
            turn: 2,
            kind: RequestKind::Tool,
            name: "run_code".into(),
            summary: summary.into(),
            input: json!({"code": "ls"}),
            groupable: true,
            taint: None,
            secret_request: None,
        }
    }
    fn view(id: &str, state: TaskState, error: Option<&str>) -> TaskView {
        TaskView {
            task_id: id.into(),
            repo: "C:/src/app".into(),
            engine: "codex".into(),
            account: None,
            instance: "codex".into(),
            isolation: None,
            state,
            error: error.map(Into::into),
        }
    }
    fn event(kind: &str, payload: Value, seq: i64, turn: Option<i64>) -> JournalEvent {
        JournalEvent {
            seq,
            ts_ms: 0,
            task_id: "desk-1000000000-a".into(),
            turn,
            kind: kind.into(),
            payload: payload.as_object().cloned().unwrap_or_default(),
        }
    }
    fn status(state: TaskState, error: Option<&str>) -> Update {
        Update::Status { task_id: "t".into(), state, error: error.map(Into::into) }
    }

    /// « activité : une demande, une fin de tour, un échec, une fermeture ; rien pour un tour qui commence »
    #[test]
    fn activite_faits() {
        let ask = activity_of(&Update::Card { card: card("card-1", "desk-1000000000-a", "ls") }, Some(TaskState::Running), 5).unwrap();
        assert_eq!((ask.kind, ask.task_id.as_str(), ask.text.as_str(), ask.at), (ActivityKind::Card, "desk-1000000000-a", "Code approval · ls", 5));
        let k = |u: Update, b| activity_of(&u, b, 1).map(|a| (a.kind, a.text));
        assert_eq!(k(status(TaskState::Idle, None), Some(TaskState::Running)), Some((ActivityKind::Idle, "Turn completed".into())));
        assert_eq!(k(status(TaskState::Idle, Some("boom")), Some(TaskState::Running)), Some((ActivityKind::Failed, "Turn failed · boom".into())));
        assert_eq!(
            k(status(TaskState::Failed, None), Some(TaskState::Starting)),
            Some((ActivityKind::Failed, "Could not start · unknown reason".into()))
        );
        assert_eq!(k(status(TaskState::Closed, None), Some(TaskState::Idle)), Some((ActivityKind::Closed, "Session closed".into())));
        assert_eq!(k(status(TaskState::Running, None), Some(TaskState::Idle)), None);
        assert_eq!(k(status(TaskState::Idle, None), Some(TaskState::Idle)), None);
        assert_eq!(k(status(TaskState::Idle, None), None), None);
        assert_eq!(k(Update::Delta { task_id: "t".into(), kind: DeltaKind::Text, text: "x".into() }, Some(TaskState::Running)), None);
    }

    #[test]
    fn duree_regle_dans_activite_suivi_et_evenement() {
        use inser_core::harness::schedule::SCHEDULED_TIME_LIMIT_ERROR as LIMIT;
        use inser_core::i18n::{Language, with_language};
        let old = "turn stopped before its end: stopped by the user";
        with_language(Language::French, || {
            let item = |error| activity_of(&status(TaskState::Idle, Some(error)), Some(TaskState::Running), 1).unwrap();
            let limit = item(LIMIT);
            assert_eq!(limit.text, "Tour arrêté · durée maximale de la règle atteinte");
            assert_eq!(limit.kind, ActivityKind::Failed);
            assert_eq!(item(old).text, "Tour arrêté");
            let tasks = [view("a", TaskState::Idle, Some(LIMIT)), view("b", TaskState::Idle, Some(old))];
            let g = slot_groups_with_questions(&tasks, [], [], |_| None, None, str::to_string, |_| String::new());
            assert_eq!(g.finished[0].detail, limit.text);
            assert!(g.finished[0].failed);
            assert_eq!(g.finished[1].detail, "Tour arrêté");
            assert!(!g.finished[1].failed);
            let summary = |error| journal_summary(&event("turn.failed", json!({"reason":"interrupted","error":error}), 1, Some(1)));
            assert_eq!(summary(LIMIT), "Durée maximale de la règle atteinte");
            assert_eq!(summary(old), "Tour arrêté");
        });
    }

    /// « activité : la plus récente d'abord, une carte réannoncée remplacée, cinquante au plus »
    #[test]
    fn activite_ordre_et_limite() {
        let c = |s| Update::Card { card: card("card-1", "desk-1000000000-a", s) };
        let mut list = record_activity(&[], &c("ls"), Some(TaskState::Running), 1).unwrap();
        list = record_activity(&list, &status(TaskState::Closed, None), Some(TaskState::Idle), 2).unwrap();
        list = record_activity(&list, &c("pwd"), Some(TaskState::Running), 3).unwrap();
        assert_eq!(list.iter().map(|a| a.text.as_str()).collect::<Vec<_>>(), ["Code approval · pwd", "Session closed"]);
        let delta = Update::Delta { task_id: "t".into(), kind: DeltaKind::Text, text: "x".into() };
        assert!(record_activity(&list, &delta, Some(TaskState::Running), 4).is_none());
        for i in 0..80 {
            list = record_activity(&list, &status(TaskState::Idle, None), Some(TaskState::Running), 10 + i).unwrap();
        }
        assert_eq!(list.len(), ACTIVITY_MAX);
        assert_eq!(list[0].at, 89);
    }

    /// « session d'une tâche : un chat latéral renvoie à sa session mère »
    #[test]
    fn session_d_une_tache() {
        let side = |id: &str| (id == "desk-side-1").then(|| "desk-main-1".to_string());
        assert_eq!(session_of(side, "desk-side-1"), SessionRef { id: "desk-main-1".into(), side: true });
        assert_eq!(session_of(side, "desk-main-1"), SessionRef { id: "desk-main-1".into(), side: false });
    }

    /// « en attente : toutes les cartes, chats latéraux compris, dans l'ordre de leur numéro »
    #[test]
    fn cartes_en_attente() {
        let cards = [card("card-10", "a", "ls"), card("card-2", "desk-side-1", "ls")];
        assert_eq!(pending_cards(&cards).iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["card-2", "card-10"]);
    }

    /// « décisions du journal : les tiennes, celles couvertes et les refus ; la politique qui autorise est omise »
    #[test]
    fn decisions_du_journal() {
        let human = event("permission.decided", json!({"cardId":"card-3","by":"human","decision":{"decision":"allow"},"scope":"task"}), 9, Some(4));
        let grant = event(
            "permission.decided",
            json!({"key":"run_code","by":"grant","decision":{"decision":"allow"},"grant":{"cardId":"card-3","scope":"turn","turn":4}}),
            8,
            Some(1),
        );
        let refused = event(
            "permission.decided",
            json!({"key":"fs.write","by":"policy","decision":{"decision":"deny","reason":"refused by policy (fs.write)"}}),
            7,
            Some(1),
        );
        let routine = event("permission.decided", json!({"key":"run_code","by":"policy","decision":{"decision":"allow"}}), 6, Some(1));
        let all = [human.clone(), grant.clone(), refused.clone(), routine];
        assert_eq!(decisions_of(&all).iter().map(|e| e.seq).collect::<Vec<_>>(), [9, 8, 7]);
        let d = |who: &str, details: &[&str], allowed, reason: Option<&str>| Decision {
            allowed,
            who: who.into(),
            details: details.iter().map(|s| s.to_string()).collect(),
            reason: reason.map(Into::into),
        };
        assert_eq!(decision_of(&human), d("You", &["for this session", "card-3", "turn 4"], true, None));
        assert_eq!(decision_of(&grant), d("Covered by card-3", &["for this turn", "run_code", "turn 1"], true, None));
        assert_eq!(decision_of(&refused), d("Policy", &["fs.write", "turn 1"], false, Some("refused by policy (fs.write)")));
        let cut = event("permission.decided", json!({"truncated":"{…"}), 1, Some(1));
        assert_eq!(decision_of(&cut), d("Policy", &["turn 1"], false, None));
    }

    /// « suivi des sessions : attend ta réponse, en file, en cours, terminées »
    #[test]
    fn suivi_des_questions_du_fil_et_du_chat_sans_doubler_la_session() {
        let tasks = [
            view("fil", TaskState::Running, None),
            view("mère", TaskState::Idle, None),
            view("clos", TaskState::Closed, None),
        ];
        let q = |task: &str, question: &str| QuestionRequest {
            id: task.into(),
            task_id: task.into(),
            turn: 1,
            questions: vec![crate::harness::Question {
                id: "zone".into(),
                header: "Zone".into(),
                question: question.into(),
                multi_select: false,
                options: vec![],
            }],
        };
        let requests = [q("fil", "\n Quel test ?\nDétail"), q("chat", "Où ?"), q("clos", "Périmée")];
        let cards = [card("c-1", "mère", "ls")];
        let side = |id: &str| (id == "chat").then(|| "mère".to_string());
        let g = slot_groups_with_questions(&tasks, &cards, &requests, side, None, str::to_string, |_| String::new());
        assert_eq!(g.waiting.len(), 2);
        assert_eq!(g.waiting[0].detail, "1 question · Quel test ?");
        assert_eq!(g.waiting[1].task_id, "mère");
        assert_eq!(g.waiting[1].detail, "1 question · 1 approval · Où ?");
        assert!(g.running.is_empty());
        assert_eq!(g.finished[0].task_id, "clos");
    }

    #[test]
    fn suivi_des_sessions() {
        let ids = ["desk-1000000001-a", "desk-1000000002-b", "desk-1000000003-c", "desk-1000000004-d", "desk-1000000005-e"];
        let tasks = [
            view(ids[0], TaskState::Running, None),
            view(ids[1], TaskState::Running, None),
            view(ids[2], TaskState::Running, None),
            view(ids[3], TaskState::Idle, None),
            view(ids[4], TaskState::Failed, Some("moteur absent")),
        ];
        let places = PlacesView {
            engines: vec![EnginePlaces {
                engine: "codex".into(),
                limit: Some(2),
                running: vec![ids[0].into(), ids[2].into()],
                queued: vec![QueuedTurn { task: ids[1].into(), since_ms: 0 }],
            }],
            error: None,
            file: String::new(),
            min_limit: 1,
            max_limit: 8,
        };
        let cards = [card("card-5", "desk-side-9", "ls")];
        let side = |id: &str| (id == "desk-side-9").then(|| ids[0].to_string());
        let name = |id: &str| if id == "codex" { "Codex".to_string() } else { id.to_string() };
        let g = slot_groups(&tasks, &cards, side, Some(&places), name, |_| "14:02".into());
        let rows = |r: &[SlotRow]| r.iter().map(|r| (r.task_id.clone(), r.detail.clone())).collect::<Vec<_>>();
        assert_eq!(rows(&g.waiting), [(ids[0].to_string(), "1 execution request: ls".to_string())]);
        assert_eq!(rows(&g.queued), [(ids[1].to_string(), "Codex is full (2/2) · queued since 14:02".to_string())]);
        assert_eq!(rows(&g.running), [(ids[2].to_string(), "Turn in progress.".to_string())]);
        assert_eq!(
            rows(&g.finished),
            [
                (ids[3].to_string(), "Turn complete · ready for your next message.".to_string()),
                (ids[4].to_string(), "moteur absent".to_string())
            ]
        );
        let none: [Card; 0] = [];
        assert!(slot_groups(&tasks, &none, |_| None, None, |s| s.to_string(), |_| String::new()).queued.is_empty());
    }

    /// « journal : une ligne par événement connu, sinon le premier texte ; heure locale »
    #[test]
    fn journal_resume_et_heure() {
        let e = |k, p| event(k, p, 1, Some(1));
        assert_eq!(journal_summary(&e("turn.started", json!({"consigne":"\n  Corrige le test\nensuite"}))), "Corrige le test");
        assert_eq!(
            journal_summary(&e("permission.decided", json!({"by":"human","decision":{"decision":"deny"},"key":"run_code"}))),
            "Denied · human · run_code"
        );
        assert_eq!(
            journal_summary(&e("task.created", json!({"repo":"C:/src/app","base":"0123456789abcdef","inPlace":false}))),
            "Worktree of C:/src/app from 01234567"
        );
        assert_eq!(journal_summary(&e("task.created", json!({"repo":"C:/src/app","inPlace":true}))), "Folder C:/src/app, no worktree");
        assert_eq!(journal_summary(&e("checkpoint.created", json!({"commit":"abcdef0123","changes":[1,2]}))), "abcdef01 · Files: 2");
        assert_eq!(journal_summary(&e("engine.inconnu", json!({"n":3,"note":"  ","texte":"<b>pas du HTML</b>"}))), "<b>pas du HTML</b>");
        assert_eq!(journal_summary(&e("engine.inconnu", json!({"n":3}))), "");
        let at = |d, h, m, s| Local.with_ymd_and_hms(2026, 11, d, h, m, s).unwrap().timestamp_millis();
        let now = at(30, 15, 0, 0);
        assert_eq!(clock(at(30, 14, 2, 31), now), "14:02:31");
        assert_eq!(clock(at(28, 9, 5, 0), now), "11/28 09:05:00");
    }

    /// « développement : isolation et sandbox des moteurs en clair »
    #[test]
    fn developpement() {
        assert_eq!(sandbox_name("appcontainer"), "AppContainer (Windows)");
        assert_eq!(sandbox_name("autre"), "autre");
        assert_eq!(engine_sandbox_state(true, Some("default")), "Active · by default");
        assert_eq!(
            engine_sandbox_state(false, Some("env")),
            "Disabled · engines run outside the sandbox · TERMORCHARNESS_FLAGS variable"
        );
        assert_eq!(engine_sandbox_state(true, None), "Active");
        assert_eq!(
            engine_sandbox_state_for_rpc(false, Some("env"), Some(4)),
            "Disabled · engines run outside the sandbox · ORCHARNESS_KERNEL_FLAGS variable"
        );
        assert_eq!(engine_sandbox_state_for_rpc(false, Some("env"), Some(2)), engine_sandbox_state(false, Some("env")));
        assert_eq!(engine_sandbox_state_for_rpc(true, Some("file"), Some(4)), "Active · flags.json");
    }

    /// « méthode absente du harness : « non disponible avec cette version » »
    #[test]
    fn methode_absente() {
        assert!(unavailable("méthode inconnue : harness_kernels", "harness_kernels"));
        assert!(!unavailable("harness indisponible", "harness_kernels"));
    }
}
