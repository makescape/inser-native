//! Preuves utilisées avant d'afficher ou de commander le fil. L'identité de la
//! tâche ne dépend jamais de la position de sa ligne dans l'instantané.
use super::{HarnessKind, Message, Phase, Target};
use crate::compose::references::sent::quote_key_digest;
use crate::harness::JournalEvent;
use inser_core::i18n::tr;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub(super) fn incomplete() -> String {
    tr(
        "The remote session could not be verified. Reconnect to its original host and project.",
        "Session distante non vérifiée. Reconnecte-toi à son hôte et à son projet d’origine.",
    ).into()
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Birth {
    pub seq: i64,
    pub ms: i64,
}

// Bash expose le nom de son instance native dans le journal et l’instantané.
fn engine_id(target: &Target) -> &str {
    if target.kind == HarnessKind::Bash && target.engine == "claude" { "claude-bash" } else { &target.engine }
}

pub(super) fn creation(raw: Value, target: &Target, task: &str) -> Result<Birth, String> {
    let events: Vec<JournalEvent> = serde_json::from_value(raw).map_err(|_| incomplete())?;
    let [row] = &events[..] else { return Err(incomplete()) };
    let p = &row.payload;
    let folder = match target.kind {
        HarnessKind::Kernel => p.get("worktree").and_then(Value::as_str) == Some(&target.project)
            && (!p.contains_key("truncated") || p.get("sessionPathsComplete") == Some(&Value::Bool(true))),
        HarnessKind::Bash => p.get("worktree").is_some_and(Value::is_null),
    };
    if row.kind != "task.created" || row.task_id != task || row.seq <= 0 || row.ts_ms <= 0
        || p.get("repo").and_then(Value::as_str) != Some(&target.project)
        || p.get("inPlace").and_then(Value::as_bool) != Some(true)
        || !folder
        || p.get("engine").is_some_and(|e| !e.is_null() && e != engine_id(target))
    {
        return Err(incomplete());
    }
    Ok(Birth { seq: row.seq, ms: row.ts_ms })
}

pub(super) enum Admission {
    Unknown,
    Preparing,
    Started,
    Ended,
}

/// Le Kernel journalise les transitions. Bash projette le mode courant sur
/// la création. Une suite en Auto ne doit pas relever un mode Plan choisi ailleurs.
pub(super) fn auto_mode(raw: Value, kind: HarnessKind, task: &str, birth: Birth) -> Result<(), String> {
    let rows: Vec<JournalEvent> = serde_json::from_value(raw).map_err(|_| incomplete())?;
    let [row] = &rows[..] else { return Err(incomplete()) };
    if row.task_id != task || row.ts_ms <= 0 {
        return Err(incomplete());
    }
    let field = match row.kind.as_str() {
        "task.created" if row.seq == birth.seq && row.ts_ms == birth.ms => "permissionMode",
        "task.mode_changed" if kind == HarnessKind::Kernel && row.seq > birth.seq => "to",
        _ => return Err(incomplete()),
    };
    if row.payload.get(field).and_then(Value::as_str) != Some("auto") {
        return Err(tr(
            "Auto mode could not be confirmed on the remote session. No message sent.",
            "Le mode Auto n’a pas pu être confirmé sur le fil distant. Aucun message envoyé.",
        ).into());
    }
    Ok(())
}

pub(super) fn admission(v: &Value, id: &str) -> Result<Admission, String> {
    if v["admitted"] == false && v["taskId"].is_null() && v["state"].is_null() && v["turnStarted"].is_null() {
        return Ok(Admission::Unknown);
    }
    if v["admitted"] != true || v["taskId"] != id {
        return Err(incomplete());
    }
    match (v["state"].as_str(), v["turnStarted"].as_bool()) {
        (Some("starting"), Some(false)) => Ok(Admission::Preparing),
        (Some("started"), Some(true)) => Ok(Admission::Started),
        (Some("failed" | "interrupted"), Some(false)) | (Some("deleted"), Some(_)) => Ok(Admission::Ended),
        _ => Err(incomplete()),
    }
}

pub(super) struct State {
    pub phase: Phase,
    pub revision: Option<u32>,
    pub resume_candidate: bool,
}

pub(super) fn state(snapshot: &Value, target: &Target, task: &str) -> Result<State, String> {
    let rows = snapshot["tasks"].as_array().ok_or_else(incomplete)?;
    let mut matched = rows.iter().filter(|v| v["taskId"] == task);
    let mut waiting = false;
    for key in ["questions", "cards"] {
        let pending = snapshot[key].as_array().ok_or_else(incomplete)?;
        waiting |= pending.iter().any(|entry| entry["taskId"] == task);
    }
    let Some(row) = matched.next() else {
        return Ok(State { phase: Phase::Closed, revision: None,
            resume_candidate: !waiting && target.kind == HarnessKind::Kernel });
    };
    let default_account = if target.kind == HarnessKind::Bash { "cli" } else { "default" };
    if matched.next().is_some() || row["repo"] != target.project || row["engine"] != engine_id(target)
        || row["instance"] != engine_id(target)
        || !row["account"].is_null() && row["account"] != default_account
        || target.kind == HarnessKind::Kernel && row["isolation"] != "kernel"
    {
        return Err(incomplete());
    }
    let revision = match row.get("conversationHistoryRevision") {
        Some(number) if target.kind == HarnessKind::Bash => {
            Some(number.as_u64().and_then(|n| n.try_into().ok()).ok_or_else(incomplete)?)
        }
        None => None,
        _ => return Err(incomplete()),
    };
    let phase = match row["state"].as_str() {
        Some("starting") => Phase::Starting,
        Some("running") => Phase::Running,
        Some("idle") if row["archived"] == true => Phase::Closed,
        Some("idle") => Phase::Idle,
        Some("closed") => Phase::Closed,
        Some("failed") => Phase::Failed,
        _ => return Err(incomplete()),
    };
    let resume_candidate = !waiting && target.kind == HarnessKind::Bash && row["state"] == "closed"
        && row.get("archived").is_none_or(|v| v == false);
    Ok(State { phase: if waiting { Phase::Waiting } else { phase }, revision, resume_candidate })
}

/// Un fil absent de l’instantané Kernel peut avoir été archivé ou supprimé.
/// La liste persistante ne remplace ni la création ni le contrôle sous verrou.
pub(super) fn kernel_listing(rows: &Value, target: &Target, task: &str, birth: Birth) -> Result<bool, String> {
    let rows = rows.as_array().ok_or_else(incomplete)?;
    let mut matched = rows.iter().filter(|v| v["taskId"] == task);
    let Some(row) = matched.next() else { return Ok(false) };
    Ok(target.kind == HarnessKind::Kernel && matched.next().is_none()
        && row["archived"] == false && row["createdAtMs"] == birth.ms
        && row["repo"] == target.project && row["engine"] == target.engine
        && row["instance"] == target.engine
        && row.get("account").is_some_and(|v| v.is_null() || v == "default"))
}

pub(super) fn head(rows: Value, task: &str, turn: Turn) -> Result<i64, String> {
    let events: Vec<JournalEvent> = serde_json::from_value(rows).map_err(|_| incomplete())?;
    let [last] = &events[..] else { return Err(incomplete()) };
    if last.task_id != task || turn.end.is_none() || last.seq <= turn.seq
        || last.turn.is_some_and(|t| t > turn.number)
    {
        return Err(incomplete());
    }
    Ok(last.seq)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Delivery {
    Unknown,
    Queued,
    Dispatched,
    Refused,
}

/// Kernel inscrit l'admission avant le démarrage du tour. Ne pas l'associer
/// au prochain tour par position, notamment après une reprise du serveur.
/// Bash garde l'empreinte sur le démarrage lui-même.
pub(super) fn acknowledged(
    rows: Value, kind: HarnessKind, task: &str, key: &str, after: i64,
) -> Result<Delivery, String> {
    let digest = quote_key_digest(kind == HarnessKind::Bash, key);
    let entries: Vec<JournalEvent> = serde_json::from_value(rows).map_err(|_| incomplete())?;
    let mut found = None;
    for entry in &entries {
        if entry.task_id != task || entry.seq <= 0 {
            return Err(incomplete());
        }
        let admission = match (kind, entry.kind.as_str()) {
            (HarnessKind::Bash, "turn.started") | (HarnessKind::Kernel, "turn.queued_by_user") => true,
            (HarnessKind::Kernel, "turn.admission_dispatched" | "turn.admission_failed") => false,
            _ => return Err(incomplete()),
        };
        if !admission { continue; }
        if entry.payload.get("idempotencyKeyDigest").and_then(Value::as_str) == Some(&digest) {
            if found.is_some() || entry.seq <= after {
                return Err(incomplete());
            }
            found = Some(entry);
        }
    }
    let Some(found) = found else { return Ok(Delivery::Unknown) };
    if kind == HarnessKind::Bash {
        return found.turn.filter(|n| *n > 0).map(|_| Delivery::Dispatched).ok_or_else(incomplete);
    }
    let id = found.payload.get("admissionId").and_then(Value::as_str)
        .filter(|s| !s.is_empty()).ok_or_else(incomplete)?;
    let mut result = Delivery::Queued;
    for row in &entries {
        if std::ptr::eq(row, found) || row.payload.get("admissionId").and_then(Value::as_str) != Some(id) {
            continue;
        }
        if row.seq <= found.seq || result != Delivery::Queued {
            return Err(incomplete());
        }
        result = match row.kind.as_str() {
            "turn.admission_dispatched" if row.turn.is_some_and(|n| n > 0) => Delivery::Dispatched,
            "turn.admission_failed" => Delivery::Refused,
            _ => return Err(incomplete()),
        };
    }
    Ok(result)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Turn {
    pub seq: i64,
    pub number: i64,
    pub end: Option<End>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum End {
    Finished,
    Failed,
    Interrupted,
}

impl End {
    pub(super) fn detail(self) -> Option<String> {
        match self {
            Self::Interrupted => Some(tr("Turn interrupted.", "Tour interrompu.").into()),
            Self::Failed => Some(tr("The last turn failed.", "Le dernier tour a échoué.").into()),
            Self::Finished => None,
        }
    }
}

/// Relevé du plus récent au plus ancien. Un tour actif peut être précédé
/// par la fin du précédent. Ne jamais associer cette fin au tour courant.
pub(super) fn last_start(raw: Value, task: &str, created: Birth, kind: HarnessKind) -> Result<Turn, String> {
    let events: Vec<JournalEvent> = serde_json::from_value(raw).map_err(|_| incomplete())?;
    if events.iter().any(|e| e.task_id != task || e.seq <= created.seq || e.turn.is_none_or(|n| n <= 0)) {
        return Err(incomplete());
    }
    let (row, end) = match &events[..] {
        [start] if start.kind == "turn.started" => (start, None),
        [latest, older] if latest.seq > older.seq => {
            if latest.kind == "turn.started" {
                if older.turn == latest.turn || !matches!(older.kind.as_str(),
                    "turn.started" | "turn.finished" | "turn.failed" | "turn.interrupted")
                {
                    return Err(incomplete());
                }
                (latest, None)
            } else {
                if older.kind != "turn.started" || older.turn != latest.turn
                    || kind == HarnessKind::Bash && latest.payload.get("startedSeq").and_then(Value::as_i64) != Some(older.seq)
                {
                    return Err(incomplete());
                }
                let end = match latest.kind.as_str() {
                    "turn.finished" => End::Finished,
                    "turn.interrupted" => End::Interrupted,
                    "turn.failed" if latest.payload.get("reason").and_then(Value::as_str) == Some("interrupted") => End::Interrupted,
                    "turn.failed" => End::Failed,
                    _ => return Err(incomplete()),
                };
                (older, Some(end))
            }
        }
        _ => return Err(incomplete()),
    };
    Ok(Turn { seq: row.seq, number: row.turn.ok_or_else(incomplete)?, end })
}

/// Vérification de l’offre de reprise uniquement. L’hôte contrôle aussi les
/// outils en cours et la séquence de tête sous le verrou d’admission.
pub(super) fn kernel_interruption(raw: Value, task: &str, birth: Birth, turn: Turn) -> bool {
    let Ok(events) = serde_json::from_value::<Vec<JournalEvent>>(raw) else { return false };
    if turn.end != Some(End::Interrupted)
        || events.iter().any(|e| e.task_id != task || e.seq <= birth.seq)
        || events.windows(2).any(|p| p[0].seq <= p[1].seq)
    {
        return false;
    }
    let [end, accepted, trail @ ..] = &events[..] else { return false };
    let current = |event: &JournalEvent, kind: &str| event.kind == kind && event.turn == Some(turn.number);
    if !current(end, "turn.failed")
        || end.payload.get("reason").and_then(Value::as_str) != Some("interrupted")
        || !current(accepted, "turn.prompt_accepted")
    {
        return false;
    }
    let started = |e: &JournalEvent| current(e, "turn.started") && e.seq == turn.seq;
    match trail {
        [start, admitted] if turn.number == 1 => {
            started(start) && !start.payload.contains_key("admissionId")
                && !start.payload.contains_key("admissionPending")
                && admitted.kind == "session.start_admitted" && admitted.turn.is_none()
        }
        [sent, start, queued, previous] if turn.number > 1 => {
            let Some(id) = start.payload.get("admissionId").and_then(Value::as_str) else { return false };
            started(start) && !id.trim().is_empty()
                && start.payload.get("admissionPending").and_then(Value::as_bool) == Some(true)
                && current(sent, "turn.admission_dispatched")
                && queued.kind == "turn.queued_by_user" && queued.turn.is_none()
                && [sent, queued].iter().all(|e| e.payload.get("admissionId").and_then(Value::as_str) == Some(id))
                && matches!(previous.kind.as_str(), "turn.finished" | "turn.failed" | "turn.interrupted")
                && previous.turn.is_some_and(|n| n > 0 && n < turn.number)
        }
        _ => false,
    }
}

/// Une réponse partielle de Bash peut précéder l'avis. Ne pas interpréter
/// le texte du modèle ou une notification d'un autre tour comme une preuve.
pub(super) fn bash_end(rows: &Value, number: i64) -> Result<Option<End>, String> {
    let mut end = None;
    for row in rows.as_array().ok_or_else(incomplete)? {
        if row["turn"].as_i64().is_some_and(|n| n > number) {
            return Err(incomplete());
        }
        if row["turn"] != number || row["role"] != "system" {
            continue;
        }
        let Some([block]) = row["content"].as_array().map(Vec::as_slice) else { continue };
        if block["type"] != "notice" { continue; }
        let outcome = match block["kind"].as_str() {
            Some("turn.interrupted") => End::Interrupted,
            Some("turn.failed") => End::Failed,
            _ => continue,
        };
        if end.replace(outcome).is_some() {
            return Err(incomplete());
        }
    }
    Ok(end)
}

/// N'exposer à la fenêtre que les messages échangés. Les résultats d'outils,
/// cartes, raisonnements et diagnostics techniques restent sur l'hôte.
pub(super) fn messages(rows: &Value) -> Result<Vec<Message>, String> {
    let mut messages = vec![];
    for row in rows.as_array().ok_or_else(incomplete)? {
        let user = match row["role"].as_str() {
            Some("user") => true,
            Some("assistant") => false,
            Some(_) => continue,
            None => return Err(incomplete()),
        };
        let blocks = row["content"].as_array().ok_or_else(incomplete)?;
        let text = blocks.iter()
            .filter(|b| matches!(b["type"].as_str(), Some("text" | "plan")))
            .filter_map(|b| b["text"].as_str())
            .collect::<Vec<_>>().join("\n");
        if !text.trim().is_empty() {
            messages.push(Message { user, text });
        }
    }
    Ok(messages)
}
