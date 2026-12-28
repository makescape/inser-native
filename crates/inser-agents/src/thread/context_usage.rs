//! Contexte de la dernière requête de l'agent principal (AC-3.6). Le journal de la
//! tâche conserve séparément les budgets cumulés et les relevés des moteurs.
//! Un relevé tronqué ne doit jamais laisser réapparaître un ancien pourcentage.

use serde_json::{Map, Value};

use super::mission::obj;
use crate::harness::JournalEvent;

const CLAUDE_CONTEXT: &str = "engine.claude.context";
const CLAUDE_REQUEST: &str = "engine.claude.request";
const CLAUDE_USAGE: &str = "engine.claude.usage";
const CODEX_USAGE: &str = "engine.codex.usage";

/// Jetons utilisés et capacité de la fenêtre (`None` : inconnue).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContextUsage {
    pub used: u64,
    pub total: Option<u64>,
}

/// Ce que le journal dit : un relevé, un relevé tronqué, ou rien (`None`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObservedContext {
    Usage(ContextUsage),
    Truncated,
    /// Le moteur a résumé son historique depuis le dernier relevé : plus aucune mesure ne vaut.
    Compacted,
}

/// La capacité effective peut différer de la taille annoncée au catalogue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CapacitySource {
    Measured,
    Estimated,
}

fn journal_engine(engine: &str) -> &str {
    match engine {
        "claude-bash" => "claude",
        other => other,
    }
}

fn direct(engine: &str) -> bool {
    matches!(engine, "grok" | "openrouter" | "openai-compatible")
}

/// Les types d'événement à lire pour le moteur `engine` (1 à 16, `journal_of_kinds`), dont la
/// réduction de l'historique : elle rend caducs les relevés qui la précèdent.
pub fn context_kinds(engine: &str) -> Vec<String> {
    let mut kinds = measure_kinds(engine);
    kinds.push(compacted_kind(engine));
    // Le moteur direct émet engine.*.context_compacted, le résumé de l'orchestrateur
    // émet runtime.compacted (sans tour pour une réduction explicite au repos).
    kinds.push("runtime.compacted".into());
    kinds
}

const HISTORY_BREAKS: [&str; 3] = ["task.engine_changed", "checkpoint.restored", "runtime.context_edited"];

pub(crate) fn interrupts_compaction(kind: &str) -> bool {
    kind == "turn.started" || HISTORY_BREAKS.contains(&kind)
}

/// Seulement pour borner une réduction en attente de mesure. Aucun contenu de tour
/// n'est conservé : seuls le type, le numéro du tour et la séquence font foi.
pub fn compaction_kinds(engine: &str) -> Vec<String> {
    let mut kinds = context_kinds(engine);
    kinds.push("turn.started".into());
    kinds.extend(HISTORY_BREAKS.map(str::to_owned));
    kinds
}

fn measure_kinds(engine: &str) -> Vec<String> {
    match journal_engine(engine) {
        "claude" => vec![CLAUDE_CONTEXT.into(), CLAUDE_REQUEST.into(), CLAUDE_USAGE.into()],
        "codex" => vec![CODEX_USAGE.into(), "engine.codex.context".into()],
        id if direct(id) => {
            let mut kinds = vec![format!("engine.{id}.usage"), format!("engine.{id}.context")];
            // Pour enrichir un ancien relevé Grok, le daemon vérifie l'entrée
            // voisine du budget. Ses compteurs ne servent jamais de mesure ici.
            if id == "grok" {
                kinds.push("budget.usage".into());
            }
            kinds
        }
        other => vec![format!("engine.{other}.context")],
    }
}

/// Un entier positif ou nul.
fn count(v: Option<&Value>) -> Option<u64> {
    let v = v?;
    v.as_u64().or_else(|| {
        v.as_f64()
            .filter(|f| *f >= 0.0 && *f < u64::MAX as f64 && f.fract() == 0.0)
            .map(|f| f as u64)
    })
}

/// Un entier strictement positif.
fn capacity(v: Option<&Value>) -> Option<u64> {
    count(v).filter(|n| *n > 0)
}

/// Une charge coupée par le harness (`{ truncated }`) : illisible.
fn truncated(payload: &Map<String, Value>) -> bool {
    payload.len() == 1 && payload.get("truncated").is_some_and(Value::is_string)
}

/// `used` et `total` d'un relevé ; `total` absent ou `null` permis, nul ou invalide : pas de relevé.
fn measurement(used: Option<&Value>, total: Option<&Value>) -> Option<ContextUsage> {
    let used = count(used)?;
    match total {
        None | Some(Value::Null) => Some(ContextUsage { used, total: None }),
        t => capacity(t).map(|t| ContextUsage { used, total: Some(t) }),
    }
}

/// Le dernier relevé du contexte de la session ; `events` : le plus récent d'abord.
pub fn observed_context(events: &[JournalEvent], engine: &str) -> Option<ObservedContext> {
    observed_context_with_source(events, engine, None, |_| None).map(|(reading, _)| reading)
}

fn primary(payload: &Map<String, Value>) -> bool {
    payload.get("parent").is_none_or(Value::is_null)
        && payload.get("model").and_then(Value::as_str) != Some("<synthetic>")
}

/// Le modèle de la requête prévaut sur celui de la session. Ne pas tenter une
/// seconde correspondance si le catalogue ne connaît pas cet identifiant exact.
fn model_id<'a>(reported: Option<&'a Value>, session: Option<&'a str>) -> Option<&'a str> {
    let id = match reported {
        None | Some(Value::Null) => session?,
        Some(value) => value.as_str()?,
    };
    (!id.trim().is_empty() && id != "<synthetic>").then_some(id)
}

/// Journal d'une tâche, du plus récent au plus ancien. `session_model` désigne le
/// modèle de la tâche, jamais une sélection en attente au compositeur. Sans capacité
/// au journal, `catalog` reçoit une seule fois l'identifiant exact connu, même si
/// le catalogue n'est pas encore chargé. Une capacité inconnue garde le relevé.
pub fn observed_context_with_source(
    events: &[JournalEvent],
    engine: &str,
    session_model: Option<&str>,
    catalog: impl FnOnce(&str) -> Option<u64>,
) -> Option<(ObservedContext, Option<CapacitySource>)> {
    let mut report = context_report(events, engine, session_model)?;
    if let ObservedContext::Usage(usage) = &mut report.reading
        && usage.total.is_none()
    {
        usage.total = report.model.and_then(catalog).filter(|n| *n > 0);
        report.source = usage.total.map(|_| CapacitySource::Estimated);
    }
    Some((report.reading, report.source))
}

/// Le modèle et la mesure d’une même requête, avant résolution du catalogue, avec l'événement
/// qui la porte (`seq`, date, tour, nature).
pub struct ContextReport<'a> {
    pub reading: ObservedContext,
    pub source: Option<CapacitySource>,
    pub model: Option<&'a str>,
    pub seq: i64,
    pub ts_ms: i64,
    pub turn: Option<i64>,
    pub kind: &'a str,
}

pub fn context_report<'a>(events: &'a [JournalEvent], engine: &str, session_model: Option<&'a str>) -> Option<ContextReport<'a>> {
    let compacted = compacted_kind(engine);
    let engine = journal_engine(engine);
    let context_kind = format!("engine.{engine}.context");
    let direct_kind = direct(engine).then(|| format!("engine.{engine}.usage"));
    let claude = engine == "claude";
    for (i, event) in events.iter().enumerate() {
        let kind = event.kind.as_str();
        let payload = &event.payload;
        let found = |reading, source, model| ContextReport {
            reading, source, model, seq: event.seq, ts_ms: event.ts_ms, turn: event.turn, kind,
        };
        // Plus récente que tout relevé : l'ancien chiffre ne décrit plus la session.
        if (kind == compacted || kind == "runtime.compacted") && primary(payload) {
            return Some(found(ObservedContext::Compacted, None, None));
        }
        let direct_usage = direct_kind.as_deref() == Some(kind);
        let measures = kind == context_kind || direct_usage
            || (claude && kind == CLAUDE_REQUEST) || (engine == "codex" && kind == CODEX_USAGE);
        if !measures || !primary(payload) {
            continue;
        }
        if truncated(payload) {
            return Some(found(ObservedContext::Truncated, None, None));
        }
        let mut model = model_id(payload.get("model"), session_model);
        let usage = if direct_usage {
            let report = obj(payload.get("usage"));
            if !primary(report) {
                continue;
            }
            model = model_id(report.get("model"), model);
            // Plusieurs mises à jour d'une même requête : totalTokens ne
            // représente alors que l'incrément facturé depuis la précédente.
            let request = report.get("requestTokens")
                .filter(|v| !v.is_null())
                .or_else(|| report.get("totalTokens"));
            count(request).map(|used| ContextUsage { used, total: capacity(report.get("contextWindow")) })
        } else if claude && kind == CLAUDE_CONTEXT {
            let used = count(payload.get("usedTokens")).or_else(|| count(payload.get("totalTokens")));
            used.map(|used| ContextUsage { used, total: capacity(payload.get("maxTokens")) })
        } else if claude && kind == CLAUDE_REQUEST {
            capacity(payload.get("inputTokens")).map(|used| {
                let from_model = model.and_then(|m| {
                    events.iter()
                        .filter(|e| e.kind == CLAUDE_USAGE && e.task_id == event.task_id && primary(&e.payload))
                        .find_map(|e| capacity(obj(obj(e.payload.get("modelUsage")).get(m)).get("contextWindow")))
                });
                let total = from_model.or_else(|| events[i + 1..].iter()
                    .filter(|e| e.kind == CLAUDE_CONTEXT && e.task_id == event.task_id && primary(&e.payload))
                    .find(|e| model_id(e.payload.get("model"), model) == model)
                    .and_then(|e| capacity(e.payload.get("maxTokens"))));
                ContextUsage { used, total }
            })
        } else if engine == "codex" && kind == CODEX_USAGE {
            let token_usage = obj(payload.get("tokenUsage"));
            let last = obj(token_usage.get("last"));
            if !primary(token_usage) || !primary(last) {
                continue;
            }
            model = model_id(last.get("model").or_else(|| token_usage.get("model")), model);
            measurement(last.get("totalTokens"), token_usage.get("modelContextWindow"))
        } else if payload.get("measured") == Some(&Value::Bool(true)) {
            measurement(payload.get("used"), payload.get("size"))
        } else {
            None
        };
        if let Some(usage) = usage {
            let source = if usage.total.is_some() {
                // Les pilotes directs joignent une taille de catalogue, y compris
                // pour les anciennes sessions Grok enrichies par le daemon.
                Some(if direct_usage { CapacitySource::Estimated } else { CapacitySource::Measured })
            } else {
                None
            };
            return Some(found(ObservedContext::Usage(usage), source, model));
        }
    }
    None
}

/// Part utilisée, arrondie, plafonnée à 100 ; `None` sans capacité.
pub fn usage_percent(usage: ContextUsage) -> Option<u64> {
    let total = usage.total.filter(|t| *t > 0)?;
    Some(((usage.used as f64 * 100.0 / total as f64).round() as u64).min(100))
}

/// Milliers groupés selon la langue affichée.
pub fn format_tokens(n: u64) -> String {
    crate::zone::group_digits(&n.to_string())
}

/// « 21 835 / 1 000 000 jetons », ou « 21 835 jetons » sans capacité.
pub fn usage_detail(usage: ContextUsage) -> String {
    let total = usage.total.filter(|t| *t > 0);
    let n = total.unwrap_or(usage.used);
    let unit = match (inser_core::i18n::is_fr(), n) {
        (true, 0 | 1) => "jeton",
        (true, _) => "jetons",
        (false, 1) => "token",
        (false, _) => "tokens",
    };
    match total {
        Some(total) => format!("{} / {} {unit}", format_tokens(usage.used), format_tokens(total)),
        None => format!("{} {unit}", format_tokens(usage.used)),
    }
}

// ---------- réduction du contexte (US03) ----------

/// Le fait que le Kernel journalise quand le moteur accepte de résumer son historique.
pub fn compacted_kind(engine: &str) -> String {
    format!("engine.{}.context_compacted", journal_engine(engine))
}

/// Un relevé daté, rattaché à sa tâche, son moteur et sa nature (le type d'événement).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextSample {
    pub task_id: String,
    pub engine: String,
    pub kind: String,
    pub seq: i64,
    pub at_ms: i64,
    pub turn: Option<i64>,
    pub usage: ContextUsage,
    pub source: Option<CapacitySource>,
    pub model: Option<String>,
}

/// La réduction inscrite au journal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompactionMark {
    pub seq: i64,
    pub at_ms: i64,
    pub turn: Option<i64>,
}

/// Pourquoi deux relevés ne se comparent pas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mismatch {
    Task,
    Engine,
    Kind,
    Source,
    Window,
}

/// L'effet mesurable d'une réduction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextChange {
    Freed(u64),
    Grew(u64),
    Unchanged,
    NotComparable(Mismatch),
    /// Une des deux mesures manque.
    Unknown,
}

/// Les événements de `task_id` seuls, du plus récent au plus ancien.
fn of_task(events: &[JournalEvent], task_id: &str) -> Vec<JournalEvent> {
    let mut own: Vec<JournalEvent> = events.iter().filter(|e| e.task_id == task_id).cloned().collect();
    own.sort_by_key(|e| std::cmp::Reverse(e.seq));
    own
}

fn sample_of(report: &ContextReport<'_>, task_id: &str, engine: &str) -> Option<ContextSample> {
    let ObservedContext::Usage(usage) = report.reading else { return None };
    Some(ContextSample {
        task_id: task_id.to_string(),
        engine: engine.to_string(),
        kind: report.kind.to_string(),
        seq: report.seq,
        at_ms: report.ts_ms,
        turn: report.turn,
        usage,
        source: report.source,
        model: report.model.map(str::to_string),
    })
}

/// La dernière mesure lisible de la session, la référence avant une demande de réduction.
/// Tronquée, absente ou plus ancienne qu'une réduction : aucune (`None`), jamais l'avant-dernière.
pub fn latest_sample(events: &[JournalEvent], task_id: &str, engine: &str, session_model: Option<&str>) -> Option<ContextSample> {
    let own = of_task(events, task_id);
    sample_of(&context_report(&own, engine, session_model)?, task_id, engine)
}

/// La réduction de `task_id` journalisée après `after_seq` (la plus ancienne).
pub fn compaction_mark(events: &[JournalEvent], task_id: &str, engine: &str, after_seq: i64) -> Option<CompactionMark> {
    let kind = compacted_kind(engine);
    events
        .iter()
        .filter(|e| e.task_id == task_id && e.seq > after_seq && primary(&e.payload)
            && (e.kind == kind || (e.kind == "runtime.compacted" && e.turn.is_none())))
        .min_by_key(|e| e.seq)
        .map(|e| CompactionMark { seq: e.seq, at_ms: e.ts_ms, turn: e.turn })
}

/// Première mesure après `boundary` dans le même tour (`turn_limit`) ou au repos.
/// Un nouveau tour, une modification de l’historique ou une seconde réduction
/// empêchent d’isoler l’effet de cette première réduction.
pub fn first_sample_after(
    events: &[JournalEvent],
    task_id: &str,
    engine: &str,
    session_model: Option<&str>,
    boundary: i64,
    turn_limit: Option<i64>,
) -> Option<ContextSample> {
    let own = of_task(events, task_id);
    let compacted = compacted_kind(engine);
    let newer = own.iter().take_while(|e| e.seq > boundary).count();
    // Du plus ancien au plus récent : la tranche `own[k..]` garde les événements plus anciens
    // dont une capacité dépend (même tâche, même modèle).
    for k in (0..newer).rev() {
        let event = &own[k];
        if event.kind == compacted || event.kind == "runtime.compacted" || interrupts_compaction(&event.kind) {
            return None;
        }
        if event.turn.is_some() && event.turn != turn_limit {
            return None;
        }
        let Some(report) = context_report(&own[k..], engine, session_model) else { continue };
        if report.seq != event.seq {
            continue;
        }
        if let Some(sample) = sample_of(&report, task_id, engine) {
            // Hors tour, seul un relevé de contexte explicite décrit l’état au repos.
            // Un compteur de requête sans numéro de tour ne le prouve pas.
            return (sample.turn.is_some() || sample.kind.ends_with(".context")).then_some(sample);
        }
    }
    None
}

/// Une mesure plus tardive reste utile pour expliquer l'absence de gain chiffré.
/// On garde son heure seule, sans la faire passer pour le premier relevé au repos.
pub(crate) fn later_turn_at(
    events: &[JournalEvent],
    task_id: &str,
    engine: &str,
    session_model: Option<&str>,
    mark: CompactionMark,
    turn: Option<i64>,
) -> Option<i64> {
    let latest = latest_sample(events, task_id, engine, session_model)?;
    let measured_turn = latest.turn?;
    if latest.seq <= mark.seq || latest.at_ms < mark.at_ms {
        return None;
    }
    let compacted = compacted_kind(engine);
    let mut started = false;
    for event in events.iter().filter(|e| e.task_id == task_id && e.seq > mark.seq && e.seq < latest.seq) {
        if event.kind == compacted || event.kind == "runtime.compacted" || HISTORY_BREAKS.contains(&event.kind.as_str()) {
            return None;
        }
        started |= event.kind == "turn.started" && event.turn == Some(measured_turn);
    }
    turn.map_or(started, |previous| measured_turn > previous).then_some(latest.at_ms)
}

/// La même fenêtre : même capacité (et même modèle s'ils sont connus), ou, sans capacité, le
/// même modèle exact. Rien ne prouve sinon que les deux nombres se comparent.
fn same_window(a: &ContextSample, b: &ContextSample) -> bool {
    let models = match (&a.model, &b.model) {
        (Some(x), Some(y)) => x == y,
        _ => true,
    };
    match (a.usage.total, b.usage.total) {
        (Some(x), Some(y)) => x == y && models,
        (None, None) => a.model.is_some() && a.model == b.model,
        _ => false,
    }
}

/// L'écart entre la mesure avant la demande et la première après : à tâche, moteur, nature,
/// origine de capacité et fenêtre identiques seulement.
pub fn compare_samples(before: Option<&ContextSample>, after: Option<&ContextSample>) -> ContextChange {
    let (Some(b), Some(a)) = (before, after) else { return ContextChange::Unknown };
    let mismatch = if b.task_id != a.task_id {
        Some(Mismatch::Task)
    } else if b.engine != a.engine {
        Some(Mismatch::Engine)
    } else if b.kind != a.kind {
        Some(Mismatch::Kind)
    } else if b.source != a.source {
        Some(Mismatch::Source)
    } else if !same_window(b, a) {
        Some(Mismatch::Window)
    } else {
        None
    };
    if let Some(m) = mismatch {
        return ContextChange::NotComparable(m);
    }
    match b.usage.used.cmp(&a.usage.used) {
        std::cmp::Ordering::Greater => ContextChange::Freed(b.usage.used - a.usage.used),
        std::cmp::Ordering::Less => ContextChange::Grew(a.usage.used - b.usage.used),
        std::cmp::Ordering::Equal => ContextChange::Unchanged,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ev(kind: &str, payload: Value) -> JournalEvent {
        JournalEvent { seq: 0, ts_ms: 0, task_id: "desk-1-a".into(), turn: Some(1), kind: kind.into(), payload: payload.as_object().cloned().unwrap_or_default() }
    }

    /// Un événement daté : `seq`, horodatage, tour.
    fn at(seq: i64, ts_ms: i64, turn: Option<i64>, kind: &str, payload: Value) -> JournalEvent {
        JournalEvent { seq, ts_ms, turn, ..ev(kind, payload) }
    }

    /// Le plus récent d'abord, comme `harness_journal`.
    fn newest_first(mut events: Vec<JournalEvent>) -> Vec<JournalEvent> {
        events.sort_by_key(|e| std::cmp::Reverse(e.seq));
        events
    }

    const T: &str = "desk-1-a";

    fn claude(seq: i64, ts: i64, used: u64, max: u64) -> JournalEvent {
        at(seq, ts, Some(3), CLAUDE_CONTEXT, json!({"usedTokens": used, "maxTokens": max}))
    }

    fn mark(seq: i64, ts: i64) -> JournalEvent {
        at(seq, ts, Some(3), "engine.claude.context_compacted", json!({}))
    }

    #[test]
    fn compactage_runtime_au_repos_invalide_les_anciennes_mesures() {
        let checkpoint = at(6, 2000, None, "runtime.compacted", json!({"through": 5}));
        let events = [checkpoint, claude(5, 1000, 900, 1000)];
        assert!(latest_sample(&events, T, "claude", None).is_none());
        assert_eq!(compaction_mark(&events, T, "claude", 5).unwrap().seq, 6);
        assert!(context_kinds("claude").iter().any(|i| i == "runtime.compacted"));
        assert!(first_sample_after(&events, T, "claude", None, 4, Some(3)).is_some());
        let next = [claude(7, 3000, 450, 1000), events[0].clone()];
        assert!(first_sample_after(&next, T, "claude", None, 5, Some(3)).is_none());
        let started = at(8, 4000, None, "runtime.compaction_started", json!({}));
        assert!(compaction_mark(&[started], T, "claude", 5).is_none());
    }

    // T012 · Quickstart : 900 sur 1 000 avant, 400 sur 1 000 après : 500 libérés, chaque mesure
    // datée de son propre relevé.
    #[test]
    fn reduction_meme_nature_meme_fenetre_ecart_chiffre_et_dates() {
        let events = newest_first(vec![claude(5, 1_000, 900, 1_000), mark(6, 2_000), claude(7, 3_000, 400, 1_000)]);
        let before = latest_sample(&events[2..], T, "claude", None).expect("avant");
        assert_eq!((before.usage, before.at_ms, before.seq), (ContextUsage { used: 900, total: Some(1_000) }, 1_000, 5));
        assert_eq!(before.source, Some(CapacitySource::Measured));
        let marked = compaction_mark(&events, T, "claude", before.seq).expect("réduction journalisée");
        assert_eq!((marked.seq, marked.at_ms), (6, 2_000));
        let after = first_sample_after(&events, T, "claude", None, marked.seq, marked.turn).expect("après");
        assert_eq!((after.usage.used, after.at_ms), (400, 3_000));
        assert_eq!(compare_samples(Some(&before), Some(&after)), ContextChange::Freed(500));
        assert_eq!(compare_samples(Some(&after), Some(&before)), ContextChange::Grew(500));
        assert_eq!(compare_samples(Some(&before), Some(&before)), ContextChange::Unchanged);
        assert_eq!(compacted_kind("claude-bash"), "engine.claude.context_compacted");
    }

    // T012 · Aucun écart entre deux natures, deux moteurs, deux tâches, deux fenêtres, ni entre
    // une capacité mesurée et une capacité estimée.
    #[test]
    fn natures_moteurs_et_fenetres_differents_ne_se_comparent_pas() {
        let before = latest_sample(&[claude(5, 1_000, 900, 1_000)], T, "claude", None).unwrap();
        let after = |e: JournalEvent, engine: &str| first_sample_after(&[e], T, engine, None, 6, Some(3)).unwrap();
        let request = after(at(7, 3_000, Some(3), CLAUDE_REQUEST, json!({"inputTokens": 400})), "claude");
        assert_eq!(compare_samples(Some(&before), Some(&request)), ContextChange::NotComparable(Mismatch::Kind));
        let wider = after(claude(7, 3_000, 400, 2_000), "claude");
        assert_eq!(compare_samples(Some(&before), Some(&wider)), ContextChange::NotComparable(Mismatch::Window));
        let other_engine = ContextSample { engine: "codex".into(), ..after(claude(7, 3_000, 400, 1_000), "claude") };
        assert_eq!(compare_samples(Some(&before), Some(&other_engine)), ContextChange::NotComparable(Mismatch::Engine));
        let other_task = ContextSample { task_id: "desk-2-b".into(), ..after(claude(7, 3_000, 400, 1_000), "claude") };
        assert_eq!(compare_samples(Some(&before), Some(&other_task)), ContextChange::NotComparable(Mismatch::Task));
        let estimated = ContextSample { source: Some(CapacitySource::Estimated), ..after(claude(7, 3_000, 400, 1_000), "claude") };
        assert_eq!(compare_samples(Some(&before), Some(&estimated)), ContextChange::NotComparable(Mismatch::Source));
        // Fenêtre inconnue des deux côtés, sans modèle : rien ne prouve que c'est la même.
        let a = latest_sample(&[at(5, 1, Some(3), CLAUDE_CONTEXT, json!({"usedTokens": 900}))], T, "claude", None).unwrap();
        let b = first_sample_after(&[at(7, 3, Some(3), CLAUDE_CONTEXT, json!({"usedTokens": 400}))], T, "claude", None, 6, Some(3)).unwrap();
        assert_eq!(compare_samples(Some(&a), Some(&b)), ContextChange::NotComparable(Mismatch::Window));
        // Même modèle exact : la fenêtre est la même, l'écart se calcule.
        let a = latest_sample(&[at(5, 1, Some(3), CLAUDE_CONTEXT, json!({"usedTokens": 900, "model": "m"}))], T, "claude", None).unwrap();
        let b = first_sample_after(&[at(7, 3, Some(3), CLAUDE_CONTEXT, json!({"usedTokens": 400, "model": "m"}))], T, "claude", None, 6, Some(3)).unwrap();
        assert_eq!(compare_samples(Some(&a), Some(&b)), ContextChange::Freed(500));
    }

    // T012 · Valeur inconnue : mesure absente, tronquée, antérieure à la réduction, d'un tour
    // suivant ou d'une autre tâche. Jamais de gain sans les deux mesures.
    #[test]
    fn valeur_inconnue_jamais_de_gain_fictif() {
        let before = latest_sample(&[claude(5, 1_000, 900, 1_000)], T, "claude", None).unwrap();
        // Réduction sans nouvelle mesure : l'ancienne ne sert pas d'« après ».
        let events = newest_first(vec![claude(5, 1_000, 900, 1_000), mark(6, 2_000)]);
        assert_eq!(first_sample_after(&events, T, "claude", None, 6, Some(3)), None);
        assert_eq!(compare_samples(Some(&before), None), ContextChange::Unknown);
        assert_eq!(compare_samples(None, Some(&before)), ContextChange::Unknown);
        // Et la dernière mesure lisible devient inconnue : la réduction l'a rendue caduque.
        assert_eq!(latest_sample(&events, T, "claude", None), None);
        assert_eq!(observed_context(&events, "claude"), Some(ObservedContext::Compacted));
        // Un relevé tronqué n'est pas une mesure ; le premier lisible qui suit l'est.
        let cut = at(7, 3_000, Some(3), CLAUDE_CONTEXT, json!({"truncated": "{…"}));
        assert_eq!(first_sample_after(&newest_first(vec![mark(6, 2_000), cut.clone()]), T, "claude", None, 6, Some(3)), None);
        let then = newest_first(vec![mark(6, 2_000), cut, claude(8, 4_000, 300, 1_000), claude(9, 5_000, 350, 1_000)]);
        assert_eq!(first_sample_after(&then, T, "claude", None, 6, Some(3)).map(|s| s.seq), Some(8));
        // La mesure d'un tour suivant mêle la réduction et ce tour : inconnue.
        let next = at(7, 3_000, Some(4), CLAUDE_CONTEXT, json!({"usedTokens": 400, "maxTokens": 1_000}));
        assert_eq!(first_sample_after(&[next], T, "claude", None, 6, Some(3)), None);
        // Une autre tâche, ou un sous-agent, ne mesure pas cette session.
        let other = JournalEvent { task_id: "desk-2-b".into(), ..claude(7, 3_000, 400, 1_000) };
        assert_eq!(first_sample_after(std::slice::from_ref(&other), T, "claude", None, 6, Some(3)), None);
        assert_eq!(latest_sample(&[other], T, "claude", None), None);
        let sub = at(7, 3_000, Some(3), CLAUDE_CONTEXT, json!({"usedTokens": 1, "maxTokens": 1_000, "parent": "tool"}));
        assert_eq!(first_sample_after(&[sub], T, "claude", None, 6, Some(3)), None);
        // Une réduction d'avant la demande ne vaut pas preuve de celle-ci.
        assert_eq!(compaction_mark(&[mark(4, 500)], T, "claude", 5), None);
        assert_eq!(compaction_mark(&[JournalEvent { task_id: "desk-2-b".into(), ..mark(6, 2_000) }], T, "claude", 5), None);
    }

    #[test]
    fn dev_ins_177_un_autre_tour_ou_une_requete_sans_tour_ne_mesure_pas_la_reduction() {
        assert!(compaction_kinds("claude").iter().any(|k| k == "turn.started"));
        assert!(!context_kinds("claude").iter().any(|k| k == "turn.started"));
        let boundary = at(659, 2_000, None, "runtime.compacted", json!({}));
        let direct = at(686, 3_000, None, CLAUDE_CONTEXT, json!({"usedTokens": 13_431, "maxTokens": 1_000_000}));
        let after = |events: &[JournalEvent], turn| first_sample_after(events, T, "claude", None, 659, turn);
        assert!(after(&[direct.clone(), boundary.clone()], Some(6)).is_some());
        let started = at(671, 2_500, Some(7), "turn.started", json!({}));
        assert!(after(&[direct.clone(), started, boundary.clone()], None).is_none());
        let request = at(686, 3_000, None, CLAUDE_REQUEST, json!({"inputTokens": 13_431}));
        assert!(after(&[request, boundary.clone()], Some(6)).is_none());
        for turn in [5, 7] {
            let other = JournalEvent { turn: Some(turn), ..direct.clone() };
            assert!(after(&[other, boundary.clone()], Some(6)).is_none());
        }
    }

    // T012 · Les compteurs cumulés restent distincts : jamais un total de session ni un budget.
    #[test]
    fn jamais_un_total_cumule() {
        let usage = |seq, last: u64, total: u64| at(seq, seq, Some(3), CODEX_USAGE, json!({"tokenUsage": {
            "last": {"totalTokens": last}, "total": {"totalTokens": total}, "modelContextWindow": 1_000
        }}));
        let events = newest_first(vec![usage(5, 900, 9_000), at(6, 6, Some(3), "engine.codex.context_compacted", json!({})), usage(7, 400, 9_400)]);
        let before = latest_sample(&events[2..], T, "codex", None).unwrap();
        let after = first_sample_after(&events, T, "codex", None, 6, Some(3)).unwrap();
        assert_eq!((before.usage.used, after.usage.used), (900, 400));
        assert_eq!(compare_samples(Some(&before), Some(&after)), ContextChange::Freed(500));
        let budget = at(7, 7, Some(3), "budget.usage", json!({"tokens": 7_000_000}));
        assert_eq!(first_sample_after(&[budget], T, "grok", None, 6, Some(3)), None);
        assert!(context_kinds("codex").iter().any(|i| i == "engine.codex.context_compacted"));
    }

    fn usage(used: u64, total: Option<u64>) -> Option<ObservedContext> {
        Some(ObservedContext::Usage(ContextUsage { used, total }))
    }

    fn reading(used: u64, total: Option<u64>, source: Option<CapacitySource>) -> Option<(ObservedContext, Option<CapacitySource>)> {
        Some((ObservedContext::Usage(ContextUsage { used, total }), source))
    }

    fn percent(o: Option<ObservedContext>) -> Option<u64> {
        match o {
            Some(ObservedContext::Usage(u)) => usage_percent(u),
            _ => None,
        }
    }

    /// trust.test.ts « contextKinds : les types du journal que lit chaque moteur »
    #[test]
    fn types_lus_par_moteur() {
        assert_eq!(context_kinds("claude"), ["engine.claude.context", "engine.claude.request", "engine.claude.usage", "engine.claude.context_compacted", "runtime.compacted"]);
        assert_eq!(context_kinds("claude-bash"), context_kinds("claude"));
        assert_eq!(context_kinds("codex"), ["engine.codex.usage", "engine.codex.context", "engine.codex.context_compacted", "runtime.compacted"]);
        assert_eq!(context_kinds("opencode"), ["engine.opencode.context", "engine.opencode.context_compacted", "runtime.compacted"]);
        assert_eq!(context_kinds("grok"), ["engine.grok.usage", "engine.grok.context", "budget.usage", "engine.grok.context_compacted", "runtime.compacted"]);
        assert_eq!(context_kinds("openrouter"), ["engine.openrouter.usage", "engine.openrouter.context", "engine.openrouter.context_compacted", "runtime.compacted"]);
        assert_eq!(
            context_kinds("openai-compatible"),
            ["engine.openai-compatible.usage", "engine.openai-compatible.context", "engine.openai-compatible.context_compacted", "runtime.compacted"]
        );
    }

    #[test]
    fn pilotes_directs_derniere_requete_et_fenetre_estimee() {
        let budget = ev("budget.usage", json!({
            "added": {"tokens": 15}, "tokens": 7_000_000, "models": [{"model": "other"}]
        }));
        for engine in ["grok", "openrouter", "openai-compatible"] {
            let kind = format!("engine.{engine}.usage");
            let report = ev(&kind, json!({"usage": {
                "model": "provider/model", "totalTokens": 15, "requestTokens": 7025, "contextWindow": 131072
            }}));
            let events = [report, budget.clone()];
            assert_eq!(observed_context(&events[1..], engine), None);
            assert_eq!(
                observed_context_with_source(&events, engine, Some("other"), |_| panic!()),
                reading(7025, Some(131072), Some(CapacitySource::Estimated))
            );
            let acp = ev(&format!("engine.{engine}.context"), json!({"measured": true, "used": 77, "size": 500}));
            assert_eq!(
                observed_context_with_source(&[acp], engine, None, |_| panic!()),
                reading(77, Some(500), Some(CapacitySource::Measured))
            );
        }
    }

    #[test]
    fn grok_restaure_conserve_le_modele_exact_meme_avant_le_catalogue() {
        let model = "grok-4.7-build-fast";
        let events = [ev("engine.grok.usage", json!({"usage": {"model": model, "totalTokens": 7038}}))];
        let mut captured = None;
        let report = observed_context_with_source(&events, "grok", Some("grok-4.7"), |id| {
            captured = Some(id.to_owned());
            None
        });
        assert_eq!(captured.as_deref(), Some(model));
        assert_eq!(report, reading(7038, None, None));
        assert_eq!(
            observed_context_with_source(&events, "grok", Some("grok-4.7"), |id| (id == model).then_some(256000)),
            reading(7038, Some(256000), Some(CapacitySource::Estimated))
        );
        let unknown = ev("engine.grok.usage", json!({"usage": {"totalTokens": 7038}}));
        assert_eq!(
            observed_context_with_source(&[unknown], "grok", None, |_| panic!()),
            reading(7038, None, None)
        );
    }

    #[test]
    fn grok_ignore_les_sous_agents_et_ne_masque_pas_un_releve_tronque() {
        let kind = "engine.grok.usage";
        let events = [
            ev(kind, json!({"parent": "child", "usage": {"totalTokens": 1}})),
            ev(kind, json!({"usage": {"parent": "child", "totalTokens": 2}})),
            ev(kind, json!({"usage": {"model": "<synthetic>", "totalTokens": 3}})),
            ev(kind, json!({"usage": {"requestTokens": -1, "totalTokens": 4}})),
            ev(kind, json!({"truncated": "{…"})),
            ev("budget.usage", json!({"truncated": "{…"})),
            ev(kind, json!({"usage": {"totalTokens": 7038, "contextWindow": 256000}})),
        ];
        assert_eq!(
            observed_context_with_source(&events, "grok", Some("grok-4.7"), |_| panic!()),
            Some((ObservedContext::Truncated, None))
        );
        assert_eq!(observed_context(&events[5..], "grok"), usage(7038, Some(256000)));
    }

    #[test]
    fn claude_bash_mesure_sans_limite_ne_reprend_pas_une_ancienne_valeur() {
        let previous = ev(CLAUDE_CONTEXT, json!({"usedTokens": 5, "maxTokens": 100}));
        for payload in [
            json!({"usedTokens": 2500}), json!({"usedTokens": 2500, "maxTokens": null}),
            json!({"usedTokens": 2500, "maxTokens": 0}),
        ] {
            let events = [ev(CLAUDE_CONTEXT, payload), previous.clone()];
            assert_eq!(observed_context(&events, "claude-bash"), usage(2500, None));
            assert_eq!(
                observed_context_with_source(&events, "claude-bash", Some("sonnet"), |id| {
                    (id == "sonnet").then_some(200000)
                }),
                reading(2500, Some(200000), Some(CapacitySource::Estimated))
            );
        }
        assert_eq!(
            observed_context_with_source(&[previous], "claude-bash", Some("sonnet"), |_| panic!()),
            reading(5, Some(100), Some(CapacitySource::Measured))
        );
    }

    #[test]
    fn claude_capacite_de_la_meme_tache_du_meme_modele_seulement() {
        let other = ev(CLAUDE_USAGE, json!({"modelUsage": {"sonnet": {"contextWindow": 500}}}));
        let events = [
            ev(CLAUDE_REQUEST, json!({"model": "sonnet", "inputTokens": 77, "parent": null})),
            JournalEvent { task_id: "other".into(), ..other },
            ev(CLAUDE_USAGE, json!({"parent": "child", "modelUsage": {"sonnet": {"contextWindow": 1000}}})),
            ev(CLAUDE_CONTEXT, json!({"model": "sonnet-2", "usedTokens": 12, "maxTokens": 2000})),
        ];
        assert_eq!(observed_context(&events, "claude"), usage(77, None));
        assert_eq!(
            observed_context_with_source(&events, "claude", None, |id| (id == "sonnet").then_some(200000)),
            reading(77, Some(200000), Some(CapacitySource::Estimated))
        );
    }

    /// trust.test.ts « Claude : le relevé de la session, puis la dernière requête sans parent, sans les sous-agents »
    #[test]
    fn claude_releve_de_session_puis_derniere_requete() {
        let subagent = ev("engine.claude.request", json!({"inputTokens": 12, "parent": "tool-1"}));
        let report = ev("engine.claude.context", json!({"usedTokens": 114000, "totalTokens": 155000, "maxTokens": 200000}));
        assert_eq!(observed_context(&[subagent, report.clone()], "claude"), usage(114000, Some(200000)));
        let request = ev("engine.claude.request", json!({"inputTokens": 160000, "parent": null}));
        assert_eq!(percent(observed_context(&[request, report], "claude")), Some(80));
        let sonnet = ev("engine.claude.request", json!({"inputTokens": 114000, "model": "sonnet"}));
        let u = ev("engine.claude.usage", json!({"modelUsage": {"sonnet": {"contextWindow": 200000}, "haiku": {"contextWindow": 1000000}}}));
        assert_eq!(percent(observed_context(&[u, sonnet], "claude")), Some(57));
        assert_eq!(observed_context(&[ev("engine.claude.request", json!({"inputTokens": 5, "model": "<synthetic>"}))], "claude"), None);
    }

    /// trust.test.ts « Codex : la dernière requête seulement ; pourcentage plafonné à 100 »
    #[test]
    fn codex() {
        let u = ev("engine.codex.usage", json!({"tokenUsage": {"last": {"totalTokens": 114000}, "total": {"totalTokens": 7000000}, "modelContextWindow": 200000}}));
        assert_eq!(
            observed_context_with_source(std::slice::from_ref(&u), "codex", Some("m"), |_| panic!()),
            reading(114000, Some(200000), Some(CapacitySource::Measured))
        );
        assert_eq!(percent(observed_context(&[u], "codex")), Some(57));
        let missing = ev(CODEX_USAGE, json!({"tokenUsage": {"last": {"totalTokens": 90}, "modelContextWindow": null}}));
        assert_eq!(
            observed_context_with_source(&[missing], "codex", Some("m"), |_| Some(0)),
            reading(90, None, None)
        );
        assert_eq!(usage_percent(ContextUsage { used: 5000, total: Some(1000) }), Some(100));
    }

    /// trust.test.ts « ACP : un relevé non mesuré ou invalide est ignoré, une capacité absente est permise »
    #[test]
    fn acp() {
        let kind = "engine.opencode.context";
        let unmeasured = ev(kind, json!({"measured": false, "used": 1, "size": 2}));
        let invalid = ev(kind, json!({"measured": true, "used": 1, "size": 0}));
        let valid = ev(kind, json!({"measured": true, "used": 82}));
        assert_eq!(observed_context(&[unmeasured.clone(), invalid, valid], "opencode"), usage(82, None));
        assert_eq!(observed_context(&[unmeasured], "opencode"), None);
        assert_eq!(usage_percent(ContextUsage { used: 82, total: None }), None);
    }

    /// trust.test.ts « un relevé tronqué (charge de plus de 4096 caractères) ne donne aucun chiffre : « — » »
    #[test]
    fn releve_tronque() {
        let t = ev("engine.claude.context", json!({"truncated": "{\"usedTokens\":1"}));
        let older = ev("engine.claude.context", json!({"usedTokens": 1, "maxTokens": 10}));
        assert_eq!(observed_context(&[t, older], "claude"), Some(ObservedContext::Truncated));
        let request = ev("engine.claude.request", json!({"inputTokens": 100}));
        assert_eq!(observed_context(&[ev("engine.claude.usage", json!({"truncated": "…"})), request], "claude"), usage(100, None));
        assert_eq!(observed_context(&[], "codex"), None);
    }

    /// trust.test.ts « détail : milliers groupés, avec ou sans capacité »
    #[test]
    fn detail() {
        let detail = |used, total| usage_detail(ContextUsage { used, total });
        assert_eq!(format_tokens(21835), "21,835");
        assert_eq!(detail(21835, Some(1000000)), "21,835 / 1,000,000 tokens");
        assert_eq!(detail(21835, None), "21,835 tokens");
        assert_eq!(detail(0, None), "0 tokens");
        assert_eq!(detail(1, None), "1 token");
        assert_eq!(detail(0, Some(1)), "0 / 1 token");
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            assert_eq!(format_tokens(21835), "21\u{202f}835");
            assert_eq!(detail(21835, Some(1000000)), "21\u{202f}835 / 1\u{202f}000\u{202f}000 jetons");
            assert_eq!(detail(21835, None), "21\u{202f}835 jetons");
            assert_eq!(detail(0, None), "0 jeton");
            assert_eq!(detail(1, None), "1 jeton");
            assert_eq!(detail(0, Some(1)), "0 / 1 jeton");
        });
    }
}
