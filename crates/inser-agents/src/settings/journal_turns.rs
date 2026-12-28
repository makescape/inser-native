//! Le journal lu, regroupé par tour (JRN-A01, page « Journal ») : une ligne par tour (heure,
//! consigne, état, durée, refus, motif d'un échec), ses étapes utiles puis ses événements
//! techniques, comptés ; les événements hors tour à leur place dans le temps ; un en-tête par
//! suite de lignes d'une même session (et d'un même jour). Rien n'est affirmé sur ce qui n'est
//! pas lu : un tour dont le début manque le dit, sans état ni compte inventé ; une charge coupée
//! par le harness se dit coupée (JRN-A02).
//!
//! Un tour n'est « en cours » que si sa session travaille vraiment (`AgentsStore.tasks`, donné
//! par [`Grouping::working`]) : sans preuve de fin (Bash n'en écrit pas), son état est neutre.
//! Un arrêt reste neutre, sauf quand le noyau atteste la durée limite d'une règle.
//!
//! Le texte du journal vient de la machine et de modèles : il est repris en texte, échappé
//! comme dans le fil (US90), jamais interprété. Pur : la page ne fait qu'afficher. Le résultat
//! ne tient que des indices dans les événements lus : la page le garde en cache tant que ces
//! événements, l'état des sessions, la vue et la langue ne changent pas.

use std::collections::{HashMap, HashSet};

use chrono::{Datelike, NaiveDate};
use inser_core::harness::schedule::SCHEDULED_TIME_LIMIT_ERROR;
use inser_core::i18n::{is_fr, tr};
use inser_core::tr_format;
use serde_json::Value;

use crate::harness::{JournalEvent, escape_invisible_text};
use crate::thread::notices::user_stop_error;
use crate::usage_summary::attempt::duration_label;
use crate::zone::{LocalZone, to_local};

use super::follow::{denied_decision, journal_summary, notable_decision};

/// Ce que montre la page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum JournalView {
    /// Une ligne par tour, les événements hors tour à leur place.
    #[default]
    Turns,
    /// Échecs, interruptions et refus seulement.
    Problems,
    /// Chaque événement lu, sur une ligne.
    All,
}

impl JournalView {
    pub const EVERY: [JournalView; 3] = [JournalView::Turns, JournalView::Problems, JournalView::All];

    pub fn label(self) -> &'static str {
        match self {
            JournalView::Turns => tr("Turns", "Tours"),
            JournalView::Problems => tr("Problems", "Problèmes"),
            JournalView::All => tr("All events", "Tous les événements"),
        }
    }
}

/// Comment s'est fini un tour, d'après ce qui est lu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnState {
    Finished,
    Failed,
    /// Le noyau a arrêté le tour. Un ancien journal ne permet pas d'attribuer cet arrêt.
    Stopped,
    /// Le noyau atteste que la règle a atteint sa durée maximale.
    TimeLimit,
    /// Coupé par l'arrêt de l'app (`turn.interrupted`).
    Interrupted,
    /// Sans fin lue, le dernier de sa session, et la session travaille (`AgentsStore.tasks`).
    Running,
    /// Commencé, sans fin écrite, et sa session ne travaille pas sur lui : rien ne dit comment
    /// il s'est fini (Bash n'écrit pas de fin). État neutre, pas un problème.
    NoEnd,
    /// Ni le début ni la fin ne sont lus.
    Unknown,
}

/// Le début d'un tour (`turn.started`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Head {
    Read,
    /// Pas encore lu : d'autres pages, plus anciennes, peuvent le contenir.
    Unread,
    /// Tout le journal est lu (une page vide l'a prouvé), et il n'y est pas.
    Absent,
}

/// Une étape utile d'un tour, montrée avant ses événements techniques.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Un outil demandé par le moteur (`tool.requested`).
    Tool,
    /// Une demande d'approbation (`permission.card`).
    Asked,
    /// Ta réponse ou une autorisation durable (`permission.decided`).
    Allowed,
    /// Un refus (`permission.decided` refusé, `tool.denied`).
    Denied,
    /// La réponse du moteur (`engine.message`).
    Reply,
    Checkpoint,
    Failed,
    /// Arrêt du tour (`turn.failed`, `reason: interrupted`).
    Stopped,
    Interrupted,
}

impl Step {
    pub fn label(self) -> &'static str {
        match self {
            Step::Tool => tr("Tool", "Outil"),
            Step::Asked => tr("Approval requested", "Demande"),
            Step::Allowed => tr("Allowed", "Accord"),
            Step::Denied => tr("Denied", "Refus"),
            Step::Reply => tr("Reply", "Réponse"),
            Step::Checkpoint => tr("Checkpoint", "Point de contrôle"),
            Step::Failed => tr("Failure", "Échec"),
            Step::Stopped => tr("Stopped", "Arrêt"),
            Step::Interrupted => tr("Interruption", "Interruption"),
        }
    }
}

/// Le noyau peut aussi signaler une interruption pendant l'attente d'un moteur.
fn stopped(e: &JournalEvent) -> bool {
    if e.kind != "turn.failed" {
        return false;
    }
    match cut_payload(e) {
        Some(cut) => cut_field(cut, "reason").is_some_and(|(r, done)| done && r == "interrupted"),
        None => e.payload.get("reason").and_then(Value::as_str) == Some("interrupted"),
    }
}

/// L'ancien code de Stop est commun à l'utilisateur et aux premières règles.
/// Il ne prouve pas l'auteur de l'arrêt.
pub fn stopped_by_user(e: &JournalEvent) -> bool {
    if !stopped(e) {
        return false;
    }
    let error = excerpt(e, "error", false);
    !error.truncated && (user_stop_error(&error.text) || error.text == "stopped by the user")
}

/// Une charge coupée ne permet pas de vérifier les deux champs au premier niveau.
fn rule_time_limit(e: &JournalEvent) -> bool {
    e.kind == "turn.failed" && cut_payload(e).is_none()
        && e.payload.get("reason").and_then(Value::as_str) == Some("interrupted")
        && e.payload.get("error").and_then(Value::as_str) == Some(SCHEDULED_TIME_LIMIT_ERROR)
}

/// Le détail technique reste accessible dans la charge d'origine dépliée.
pub(super) fn failure_excerpt(e: &JournalEvent, line: bool) -> Excerpt {
    let mut why = excerpt(e, "error", line);
    if !why.truncated && why.text == SCHEDULED_TIME_LIMIT_ERROR {
        why.text = if rule_time_limit(e) {
            tr("The rule's time limit was reached", "Durée maximale de la règle atteinte")
        } else {
            tr("Stop reason unconfirmed", "Motif de l’arrêt non confirmé")
        }.into();
    } else if stopped_by_user(e) {
        why.text = tr("Turn stopped", "Tour arrêté").into();
    }
    why
}

/// L'étape utile qu'est un événement, ou `None` pour un événement technique.
pub fn step_of(e: &JournalEvent) -> Option<Step> {
    Some(match e.kind.as_str() {
        "tool.requested" => Step::Tool,
        "permission.card" => Step::Asked,
        "permission.decided" if denied_decision(e) => Step::Denied,
        "permission.decided" if notable_decision(e) => Step::Allowed,
        "tool.denied" => Step::Denied,
        "engine.message" => Step::Reply,
        "checkpoint.created" => Step::Checkpoint,
        "turn.failed" if stopped(e) => Step::Stopped,
        "turn.failed" => Step::Failed,
        "turn.interrupted" => Step::Interrupted,
        _ => return None,
    })
}

// ---------- charges coupées ----------

/// Le début du JSON d'une charge coupée par le harness (`{ "truncated": "…" }`, 4 096
/// caractères), ou `None` si la charge est entière.
pub fn cut_payload(e: &JournalEvent) -> Option<&str> {
    e.payload.get("truncated").and_then(Value::as_str)
}

/// Le champ texte `name` lu dans le début d'un JSON coupé : sa valeur, et `true` si elle est
/// entière (`false` : la coupure tombe dedans). `None` si le champ n'est pas dans ce début.
pub fn cut_field(cut: &str, name: &str) -> Option<(String, bool)> {
    let needle = format!("\"{name}\":\"");
    let at = cut.find(&needle)? + needle.len();
    let mut out = String::new();
    let mut chars = cut[at..].chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some((out, true)),
            '\\' => {
                let Some(escape) = chars.next() else { break };
                match escape {
                    'n' => out.push('\n'),
                    't' => out.push('\t'),
                    'r' => out.push('\r'),
                    'b' => out.push('\u{8}'),
                    'f' => out.push('\u{c}'),
                    'u' => {
                        let hex: String = chars.by_ref().take(4).collect();
                        let Some(code) = (hex.len() == 4).then(|| u32::from_str_radix(&hex, 16).ok()).flatten() else { break };
                        let code = if (0xD800..0xDC00).contains(&code) {
                            let rest: String = chars.by_ref().take(6).collect();
                            let low = (rest.len() == 6 && rest.starts_with("\\u")).then(|| u32::from_str_radix(&rest[2..], 16).ok()).flatten();
                            match low.filter(|l| (0xDC00..0xE000).contains(l)) {
                                Some(low) => 0x10000 + ((code - 0xD800) << 10) + (low - 0xDC00),
                                None => break,
                            }
                        } else {
                            code
                        };
                        match char::from_u32(code) {
                            Some(c) => out.push(c),
                            None => break,
                        }
                    }
                    other => out.push(other),
                }
            }
            c => out.push(c),
        }
    }
    Some((out, false))
}

fn first_line(s: &str) -> &str {
    s.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("")
}

/// Un texte lu dans une charge : brut, et coupé ou non par le harness.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Excerpt {
    pub text: String,
    /// La charge est coupée et ce texte s'arrête à la coupure (ou n'est pas dans ce qui reste).
    pub truncated: bool,
}

/// Le champ `field` d'un événement (sa première ligne si `line`), même dans une charge coupée.
pub fn excerpt(e: &JournalEvent, field: &str, line: bool) -> Excerpt {
    let Some(cut) = cut_payload(e) else {
        let text = e.payload.get(field).and_then(Value::as_str).unwrap_or("");
        return Excerpt { text: if line { first_line(text) } else { text }.to_string(), truncated: false };
    };
    let Some((text, whole)) = cut_field(cut, field) else { return Excerpt { text: String::new(), truncated: true } };
    if !line {
        return Excerpt { truncated: !whole, text };
    }
    let first = first_line(&text);
    // La première ligne est entière si un saut de ligne la suit avant la coupure.
    let ends = text.find(first).is_some_and(|at| text[at + first.len()..].contains('\n'));
    Excerpt { text: first.to_string(), truncated: !whole && !ends }
}

/// Le champ qui résume un type d'événement, lu dans une charge coupée.
fn summary_field(kind: &str) -> Option<(&'static str, bool)> {
    Some(match kind {
        "turn.started" => ("consigne", true),
        "turn.failed" => ("error", true),
        "engine.message" | "kernel.output" => ("text", true),
        "kernel.exec" => ("code", true),
        "tool.requested" => ("name", true),
        "permission.card" => ("summary", true),
        _ => return None,
    })
}

/// Le résumé d'une ligne d'événement, brut : celui du fil (`journal_summary`) ; pour une charge
/// coupée, ce qui en est lu suivi de « (tronqué) », ou « Charge tronquée par le harness ».
pub fn event_summary(e: &JournalEvent) -> String {
    if cut_payload(e).is_none() {
        return journal_summary(e);
    }
    let read = summary_field(&e.kind).map(|(field, line)| {
        if e.kind == "turn.failed" { failure_excerpt(e, line) } else { excerpt(e, field, line) }
    }).filter(|x| !x.text.trim().is_empty());
    match read {
        Some(x) if x.truncated => tr_format!("{} … (truncated)", "{} … (tronqué)", x.text),
        Some(x) => tr_format!("{} (payload truncated)", "{} (charge tronquée)", x.text),
        None => tr("Payload truncated by the harness", "Charge tronquée par le harness").into(),
    }
}

// ---------- regroupement ----------

/// Un tour lu. Les événements sont désignés par leur indice dans la liste lue.
#[derive(Debug, Clone)]
pub struct Turn {
    /// Stable d'une lecture à l'autre (focus, ouverture) : la session, le numéro du tour et le
    /// rang de son occurrence, compté depuis la plus récente (un numéro réutilisé).
    pub key: String,
    pub task_id: String,
    pub turn: i64,
    pub head: Head,
    pub state: TurnState,
    /// Première ligne de la consigne ; `None` si le début n'est pas lu.
    pub prompt: Option<Excerpt>,
    /// Le motif d'un échec (pas d'un arrêt voulu), lu dans `turn.failed`.
    pub error: Option<Excerpt>,
    /// L'heure du début, ou du plus ancien événement lu si le début manque.
    pub ts_ms: i64,
    /// Du début à la fin (terminé, échec ou arrêt), les deux lus.
    pub duration_ms: Option<i64>,
    /// Les refus du tour ; `None` si son début n'est pas lu (le compte serait partiel).
    pub refusals: Option<usize>,
    /// Au moins un refus lu.
    pub has_refusal: bool,
    /// Les étapes utiles, de la plus ancienne à la plus récente.
    pub steps: Vec<(Step, usize)>,
    /// Tous les autres événements du tour (types inconnus compris), du plus ancien au plus récent.
    pub technical: Vec<usize>,
    /// `seq` du plus ancien événement lu : sa place dans la liste.
    pub first_seq: i64,
}

impl Turn {
    /// Tous les événements lus du tour.
    pub fn len(&self) -> usize {
        self.steps.len() + self.technical.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Un échec, une interruption par l'arrêt de l'app, ou un refus. Un arrêt voulu ou un tour
    /// sans fin écrite n'en est pas un.
    pub fn is_problem(&self) -> bool {
        matches!(self.state, TurnState::Failed | TurnState::Interrupted | TurnState::TimeLimit) || self.has_refusal
    }
}

/// Une ligne de la liste.
#[derive(Debug, Clone)]
pub enum JournalItem {
    /// Une suite de lignes d'une même session ; `day` quand le jour change.
    Header { task_id: String, day: Option<NaiveDate> },
    Turn(Turn),
    /// Un événement hors tour, ou un événement de « Tous les événements » (son indice).
    Event(usize),
}

/// Comment regrouper.
pub struct Grouping<'f> {
    /// Les en-têtes de session (aucun quand une session est choisie).
    pub headers: bool,
    /// Tout le journal est lu (une page vide l'a prouvé) : un début absent l'est vraiment.
    pub complete: bool,
    /// Le jour local d'un instant (`None` si inconnu).
    pub day_of: &'f dyn Fn(i64) -> Option<NaiveDate>,
    /// La session travaille vraiment (`AgentsStore.tasks` : démarrage ou tour en cours).
    pub working: &'f dyn Fn(&str) -> bool,
}

/// La clé d'une ligne d'événement (focus, ouverture) : Bash donne parfois le même `seq` à deux
/// événements d'une session.
pub fn event_key(e: &JournalEvent) -> String {
    format!("{}:{}:{}", e.seq, e.task_id, e.kind)
}

/// Un événement hors tour qui dit un problème : moteur arrêté, échec, refus, abandon.
pub fn problem_event(e: &JournalEvent) -> bool {
    let k = e.kind.as_str();
    (!stopped(e) || rule_time_limit(e))
        && (k == "task.engine_exited"
            || k == "tool.denied"
            || k == "turn.interrupted"
            || denied_decision(e)
            || k.ends_with("failed")
            || k.ends_with("refused")
            || k.ends_with("aborted"))
}

fn is_end(kind: &str) -> bool {
    matches!(kind, "turn.finished" | "turn.failed" | "turn.interrupted")
}

fn tool_id(e: &JournalEvent) -> &str {
    e.payload.get("toolId").and_then(Value::as_str).unwrap_or("")
}

fn str_field<'a>(e: &'a JournalEvent, name: &str) -> &'a str {
    e.payload.get(name).and_then(Value::as_str).unwrap_or("")
}

/// Les refus d'une suite d'événements d'un tour, dans l'ordre : comme la transcription du
/// noyau, une décision refusée répond à l'outil demandé qui attend (pas encore lancé), et le
/// `tool.denied` du même appel ne compte pas une seconde fois ; un refus de l'hôte pendant
/// une cellule (aucun outil en attente) compte à part, comme un `tool.denied` sans décision.
///
/// Une demande coupée par le harness perd son `toolId` (JRN-A03) : la carte le redonne
/// (`toolId`, `requestSeq`, relus par le `cardId` de la décision) ; sans elle, le premier
/// `tool.denied` qui suit, d'un outil qu'aucune autre demande lue ne nomme et du même nom que
/// la carte (s'ils sont lus), est ce même refus.
pub fn refusal_count<'a>(events: impl IntoIterator<Item = &'a JournalEvent>) -> usize {
    // Les outils demandés sans réponse : (`seq` de la demande, toolId, lancé) ; toolId vide
    // pour une demande coupée.
    let mut pending: Vec<(i64, &str, bool)> = Vec::new();
    // Les cartes lues : id → (toolId, `seq` de la demande, nom de l'outil).
    let mut cards: HashMap<&str, (&str, Option<i64>, &str)> = HashMap::new();
    // Les appels déjà refusés par une décision.
    let mut answered: HashSet<&str> = HashSet::new();
    // Les décisions refusées d'une demande coupée, sans lien : le nom de l'outil, s'il est lu.
    let mut unlinked: Vec<&str> = Vec::new();
    let mut count = 0;
    for e in events {
        match e.kind.as_str() {
            "tool.requested" => pending.push((e.seq, tool_id(e), false)),
            "kernel.exec" => {
                if let Some(p) = pending.iter_mut().rev().find(|p| p.1 == tool_id(e)) {
                    p.2 = true;
                }
            }
            "kernel.result" => pending.retain(|p| p.1 != tool_id(e)),
            "permission.card" => {
                let (id, request) = (tool_id(e), e.payload.get("requestSeq").and_then(Value::as_i64));
                if !id.is_empty()
                    && let Some(p) = pending.iter_mut().find(|p| Some(p.0) == request && p.1.is_empty())
                {
                    p.1 = id;
                }
                cards.insert(str_field(e, "id"), (id, request, str_field(e, "name")));
            }
            "permission.decided" if denied_decision(e) => {
                count += 1;
                let card = cards.get(str_field(e, "cardId")).copied().filter(|_| !str_field(e, "cardId").is_empty());
                match card {
                    Some((id, request, _)) if !id.is_empty() => {
                        answered.insert(id);
                        pending.retain(|p| p.1 != id && Some(p.0) != request);
                    }
                    _ => {
                        if let Some(at) = pending.iter().rposition(|p| !p.2) {
                            match pending.remove(at).1 {
                                "" => unlinked.push(card.map_or("", |c| c.2)),
                                id => {
                                    answered.insert(id);
                                }
                            }
                        }
                    }
                }
            }
            "tool.denied" => {
                let (id, name) = (tool_id(e), str_field(e, "name"));
                if answered.remove(id) {
                    continue;
                }
                let known = !id.is_empty() && pending.iter().any(|p| p.1 == id);
                let same = (!known).then(|| unlinked.iter().position(|n| n.is_empty() || name.is_empty() || *n == name)).flatten();
                match same {
                    Some(at) => {
                        unlinked.remove(at);
                    }
                    None => {
                        count += 1;
                        pending.retain(|p| p.1 != id);
                    }
                }
            }
            _ => {}
        }
    }
    count
}

enum Entry {
    Turn(Box<Turn>),
    Loose(usize),
}

impl Entry {
    fn seq(&self, events: &[JournalEvent]) -> i64 {
        match self {
            Entry::Turn(t) => t.first_seq,
            Entry::Loose(i) => events[*i].seq,
        }
    }
}

/// Les événements d'une occurrence de tour, dans l'ordre.
struct Group<'a> {
    task_id: &'a str,
    turn: i64,
    events: Vec<usize>,
    started: bool,
    ended: bool,
}

/// Les tours lus et les événements hors tour, du plus récent au plus ancien (un tour à la place
/// de son plus ancien événement lu).
fn entries(events: &[JournalEvent], complete: bool, working: &dyn Fn(&str) -> bool) -> Vec<Entry> {
    let mut chrono: Vec<usize> = (0..events.len()).collect();
    chrono.sort_by_key(|&i| events[i].seq);
    // Une fin ferme le tour : un `turn.started` du même numéro après une fin (ou après un autre
    // début) ouvre une autre occurrence.
    let mut groups: Vec<Group> = Vec::new();
    let mut open: HashMap<(&str, i64), usize> = HashMap::new();
    let mut loose: Vec<usize> = Vec::new();
    for i in chrono {
        let e = &events[i];
        let Some(n) = e.turn else {
            loose.push(i);
            continue;
        };
        let key = (e.task_id.as_str(), n);
        let start = e.kind == "turn.started";
        let g = match open.get(&key).copied() {
            Some(g) if !(start && (groups[g].started || groups[g].ended)) => g,
            _ => {
                groups.push(Group { task_id: &e.task_id, turn: n, events: Vec::new(), started: false, ended: false });
                open.insert(key, groups.len() - 1);
                groups.len() - 1
            }
        };
        let group = &mut groups[g];
        group.events.push(i);
        group.started |= start;
        group.ended |= is_end(&e.kind);
    }
    // La dernière occurrence commencée de chaque session ; le rang de chaque occurrence d'un
    // même numéro, depuis la plus récente (une page plus ancienne n'en change aucun).
    let mut latest: HashMap<&str, i64> = HashMap::new();
    let mut firsts: HashMap<(&str, i64), Vec<i64>> = HashMap::new();
    for g in &groups {
        let first = events[g.events[0]].seq;
        latest.entry(g.task_id).and_modify(|s| *s = (*s).max(first)).or_insert(first);
        firsts.entry((g.task_id, g.turn)).or_default().push(first);
    }
    let mut out: Vec<Entry> = Vec::with_capacity(groups.len() + loose.len());
    for g in &groups {
        let evs: Vec<&JournalEvent> = g.events.iter().map(|&i| &events[i]).collect();
        let start = evs.iter().find(|e| e.kind == "turn.started").copied();
        let end = evs.iter().rev().find(|e| is_end(&e.kind)).copied();
        let head = match start {
            Some(_) => Head::Read,
            None if complete => Head::Absent,
            None => Head::Unread,
        };
        let first_seq = evs[0].seq;
        let last_of_session = latest.get(g.task_id).is_none_or(|&l| l <= first_seq);
        let state = match end {
            Some(e) if e.kind == "turn.finished" => TurnState::Finished,
            Some(e) if rule_time_limit(e) => TurnState::TimeLimit,
            Some(e) if stopped(e) => TurnState::Stopped,
            Some(e) if e.kind == "turn.failed" => TurnState::Failed,
            Some(_) => TurnState::Interrupted,
            None if last_of_session && working(g.task_id) => TurnState::Running,
            None if start.is_none() => TurnState::Unknown,
            None => TurnState::NoEnd,
        };
        let mut steps = Vec::new();
        let mut technical = Vec::new();
        for (&i, e) in g.events.iter().zip(&evs) {
            match step_of(e) {
                Some(step) => steps.push((step, i)),
                None => technical.push(i),
            }
        }
        let denied = refusal_count(evs.iter().copied());
        let duration_ms = match (start, end) {
            (Some(s), Some(e)) if e.kind != "turn.interrupted" && s.ts_ms > 0 && e.ts_ms > 0 => Some((e.ts_ms - s.ts_ms).max(0)),
            _ => None,
        };
        let error = end.filter(|_| state == TurnState::Failed).map(|e| failure_excerpt(e, false));
        let rank = firsts.get(&(g.task_id, g.turn)).map_or(0, |all| all.iter().filter(|&&s| s > first_seq).count());
        let key = if rank == 0 { format!("{}#{}", g.task_id, g.turn) } else { format!("{}#{}~{rank}", g.task_id, g.turn) };
        out.push(Entry::Turn(Box::new(Turn {
            key,
            task_id: g.task_id.to_string(),
            turn: g.turn,
            head,
            state,
            prompt: start.map(|s| excerpt(s, "consigne", true)),
            error,
            ts_ms: start.unwrap_or(evs[0]).ts_ms,
            duration_ms,
            refusals: start.map(|_| denied),
            has_refusal: denied > 0,
            steps,
            technical,
            first_seq,
        })));
    }
    out.extend(loose.into_iter().map(Entry::Loose));
    out.sort_by_key(|e| std::cmp::Reverse(e.seq(events)));
    out
}

/// Ajoute les en-têtes : une suite de lignes d'une même session, le même jour, en partage un ;
/// le jour est dit quand il change.
fn with_headers<T>(rows: Vec<T>, grouping: &Grouping, key: impl Fn(&T) -> (String, i64), item: impl Fn(T) -> JournalItem) -> Vec<JournalItem> {
    if !grouping.headers {
        return rows.into_iter().map(item).collect();
    }
    let mut out = Vec::with_capacity(rows.len() + rows.len() / 4 + 1);
    let mut last: Option<(String, Option<NaiveDate>)> = None;
    let mut last_day: Option<Option<NaiveDate>> = None;
    for row in rows {
        let (task, ts) = key(&row);
        let day = if ts > 0 { (grouping.day_of)(ts) } else { None };
        if last.as_ref().is_none_or(|(t, d)| *t != task || (day.is_some() && *d != day)) {
            let shown = if last_day == Some(day) { None } else { day };
            out.push(JournalItem::Header { task_id: task.clone(), day: shown });
            if day.is_some() {
                last_day = Some(day);
            }
            last = Some((task, day.or(last.and_then(|(_, d)| d))));
        }
        out.push(item(row));
    }
    out
}

/// La liste à montrer, du plus récent au plus ancien. `events` : les pages lues, dans l'ordre du
/// harness (du plus récent au plus ancien) ; les lignes désignent leurs événements par indice.
pub fn journal_items(events: &[JournalEvent], view: JournalView, grouping: &Grouping) -> Vec<JournalItem> {
    match view {
        JournalView::All => {
            let mut list: Vec<usize> = (0..events.len()).collect();
            list.sort_by_key(|&i| std::cmp::Reverse(events[i].seq));
            with_headers(list, grouping, |&i| (events[i].task_id.clone(), events[i].ts_ms), JournalItem::Event)
        }
        JournalView::Turns | JournalView::Problems => {
            let mut rows = entries(events, grouping.complete, grouping.working);
            if view == JournalView::Problems {
                rows.retain(|r| match r {
                    Entry::Turn(t) => t.is_problem(),
                    Entry::Loose(i) => problem_event(&events[*i]),
                });
            }
            let key = |r: &Entry| match r {
                Entry::Turn(t) => (t.task_id.clone(), t.ts_ms),
                Entry::Loose(i) => (events[*i].task_id.clone(), events[*i].ts_ms),
            };
            with_headers(rows, grouping, key, |r| match r {
                Entry::Turn(t) => JournalItem::Turn(*t),
                Entry::Loose(i) => JournalItem::Event(i),
            })
        }
    }
}

/// Ce que la lecture d'appoint regarde après chaque page : les lignes de la vue « Tours »
/// (tours et événements hors tour, sans en-têtes), et si un tour lu attend encore son début.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FillNeed {
    pub rows: usize,
    pub cut: bool,
}

/// Voir [`FillNeed`].
pub fn fill_need(events: &[JournalEvent]) -> FillNeed {
    let rows = entries(events, false, &|_| false);
    let cut = rows.iter().any(|r| matches!(r, Entry::Turn(t) if t.head == Head::Unread));
    FillNeed { rows: rows.len(), cut }
}

// ---------- textes ----------

pub fn state_label(state: TurnState) -> &'static str {
    match state {
        TurnState::Finished => tr("Done", "Terminé"),
        TurnState::Failed => tr("Failed", "Échec"),
        TurnState::Stopped => tr("Stopped", "Arrêté"),
        TurnState::TimeLimit => tr("Time limit reached", "Durée limite atteinte"),
        TurnState::Interrupted => tr("Interrupted", "Interrompu"),
        TurnState::Running => tr("Running", "En cours"),
        TurnState::NoEnd => tr("No end recorded", "Fin non écrite"),
        TurnState::Unknown => tr("State not read", "État non lu"),
    }
}

/// Un texte lu, échappé, et « (tronqué) » s'il s'arrête à la coupure de la charge.
fn excerpt_text(x: &Excerpt) -> String {
    let text = escape_invisible_text(&x.text);
    if x.truncated { tr_format!("{text} … (truncated)", "{text} … (tronqué)") } else { text }
}

/// La ligne de texte d'un tour : sa consigne (échappée), ou ce qui manque. `reading` : une
/// lecture est en cours (le début peut encore arriver).
pub fn prompt_text(turn: &Turn, reading: bool) -> String {
    match (&turn.prompt, turn.head) {
        (Some(p), _) if !p.text.trim().is_empty() => excerpt_text(p),
        (Some(p), _) if p.truncated => tr("Prompt truncated by the harness", "Consigne tronquée par le harness").into(),
        (Some(_), _) => tr("(no text)", "(sans texte)").into(),
        (None, Head::Absent) => tr("Start of turn missing from the log", "Début du tour absent du journal").into(),
        (None, _) if reading => tr("Reading the start of the turn…", "Lecture du début du tour…").into(),
        (None, _) => tr("Start of turn not read yet", "Début du tour pas encore lu").into(),
    }
}

/// Le motif d'un échec, échappé ; « Motif non fourni » seulement si la charge entière n'en
/// donne pas, « Motif tronqué par le harness » si la coupure l'a emporté.
pub fn error_text(turn: &Turn) -> Option<String> {
    if turn.state != TurnState::Failed {
        return None;
    }
    Some(match &turn.error {
        Some(x) if !x.text.trim().is_empty() => excerpt_text(x),
        Some(x) if x.truncated => tr("Reason truncated by the harness", "Motif tronqué par le harness").into(),
        _ => tr("No reason given", "Motif non fourni").into(),
    })
}

/// « 2 refus ».
pub fn refusals_label(n: usize) -> String {
    if is_fr() { format!("{n} refus") } else { format!("{n} refusal{}", if n == 1 { "" } else { "s" }) }
}

/// « 4 min 12 s » ou `None`.
pub fn turn_duration(turn: &Turn) -> Option<String> {
    turn.duration_ms.map(|ms| duration_label(Some(ms.max(0) as u64)))
}

/// Ce qui suit la consigne sur la ligne : durée et refus, s'ils sont connus.
pub fn turn_meta(turn: &Turn) -> Vec<String> {
    let mut out: Vec<String> = turn_duration(turn).into_iter().collect();
    if let Some(n) = turn.refusals.filter(|n| *n > 0) {
        out.push(refusals_label(n));
    } else if turn.refusals.is_none() && turn.has_refusal {
        out.push(tr("refusals read, start of turn missing", "refus lus, début du tour manquant").into());
    }
    out
}

/// Le nom complet d'une ligne de tour, pour le lecteur d'écran : heure, consigne, état,
/// durée, refus, motif d'un échec, et « Tour N ».
pub fn turn_name(turn: &Turn, time: &str, reading: bool) -> String {
    let mut parts = vec![time.to_string(), prompt_text(turn, reading), state_label(turn.state).to_string()];
    parts.extend(turn_meta(turn));
    parts.extend(error_text(turn));
    parts.push(tr_format!("turn {}", "tour {}", turn.turn));
    parts.retain(|p| !p.is_empty());
    parts.join(" · ")
}

/// « Afficher les 12 événements techniques » ; « Masquer… » quand ils sont montrés.
pub fn technical_toggle(n: usize, shown: bool) -> String {
    if shown {
        return tr("Hide technical events", "Masquer les événements techniques").into();
    }
    match n {
        1 => tr("Show 1 technical event", "Afficher l’événement technique").into(),
        _ => tr_format!("Show {n} technical events", "Afficher les {n} événements techniques"),
    }
}

/// Les lignes d'un tour déplié construites d'un coup (étapes, puis événements techniques) :
/// au-delà, « Afficher la suite ».
pub const TURN_SLICE: usize = 50;

/// « Afficher la suite (1 949 restants) ».
pub fn show_more(left: usize) -> String {
    tr_format!("Show more ({left} left)", "Afficher la suite ({left} restants)")
}

/// L'état vide de « Problèmes ». `more` : le journal n'est pas lu jusqu'au bout.
pub fn problems_empty(more: bool) -> &'static str {
    if more {
        tr(
            "No failures, interruptions or refusals in the events read. Load older entries to look further back.",
            "Aucun échec, aucune interruption ni aucun refus dans les événements lus. « Plus ancien » cherche plus loin.",
        )
    } else {
        tr("No failures, interruptions or refusals in the log.", "Aucun échec, aucune interruption ni aucun refus dans le journal.")
    }
}

/// Le jour d'un en-tête : « Aujourd'hui », « Hier », ou la date.
pub fn day_label(day: NaiveDate, today: NaiveDate) -> String {
    if day == today {
        return tr("Today", "Aujourd’hui").into();
    }
    if today.pred_opt() == Some(day) {
        return tr("Yesterday", "Hier").into();
    }
    if is_fr() {
        format!("{:02}/{:02}/{}", day.day(), day.month(), day.year())
    } else {
        day.format("%b %-d, %Y").to_string()
    }
}

/// Le jour local d'un instant, pour les en-têtes (`None` si l'heure manque).
pub fn local_day(ms: i64) -> Option<NaiveDate> {
    (ms != 0).then(|| to_local(&LocalZone, ms).date())
}

/// Le jour dit par un en-tête, par rapport à aujourd'hui (`now_ms`, heure locale).
pub fn header_day(day: Option<NaiveDate>, now_ms: i64) -> Option<String> {
    day.map(|d| day_label(d, to_local(&LocalZone, now_ms).date()))
}

// ---------- lecture d'appoint ----------

/// La page « Journal » lit plus large que les Approbations, et une lecture qui donne trop peu
/// de lignes, ou laisse un tour sans son début, en lit d'autres, en nombre borné.
#[derive(Debug, Clone, Copy)]
pub struct JournalFill {
    /// Événements demandés par page.
    pub page: u32,
    /// Ce que donnent les événements lus.
    pub need: fn(&[JournalEvent]) -> FillNeed,
    /// Les lignes voulues de plus à chaque lecture.
    pub wanted: usize,
    /// Les pages lues en plus, au plus, à chaque lecture.
    pub extra_pages: u32,
}

/// La page « Journal » : 500 événements par page (le plus que le noyau rend sans `kinds`), et
/// jusqu'à 3 pages de plus par lecture, soit 2 000 événements par geste.
pub const JOURNAL_FILL: JournalFill = JournalFill { page: 500, need: fill_need, wanted: 15, extra_pages: 3 };

impl JournalFill {
    /// Lire une page de plus ? D'autres événements peuvent suivre, il manque des lignes depuis
    /// le début de la lecture (`rows_before`) ou un tour attend son début, et la borne n'est pas
    /// atteinte.
    pub fn wants_more(&self, rows_before: usize, now: FillNeed, extra_read: u32, more: bool) -> bool {
        more && extra_read < self.extra_pages && (now.rows.saturating_sub(rows_before) < self.wanted || now.cut)
    }
}

#[cfg(test)]
#[path = "journal_turns_tests.rs"]
mod tests;
