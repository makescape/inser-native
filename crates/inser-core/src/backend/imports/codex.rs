//! Lecteur Codex `codex-rollout-jsonl-v1` : une ligne JSON par événement, `{type, payload}`.
//! `session_meta` (identifiant et dossier), `response_item` (messages, outils, raisonnements) et
//! `event_msg` (messages de l'interface, outils, compteurs). Les deux flux peuvent se compléter.

use std::collections::HashMap;

use serde_json::Value;

use super::{Builder, HistoryProvider, HistoryReadError, HistoryRole, Lines, Meta, SkipReason, cwd, injected, valid_id};

const TOOL_ITEMS: [&str; 8] = [
    "function_call",
    "function_call_output",
    "custom_tool_call",
    "custom_tool_call_output",
    "local_shell_call",
    "local_shell_call_output",
    "web_search_call",
    "tool_search_call",
];

const TOOL_EVENTS: [&str; 6] = ["exec_command", "mcp_tool_call", "patch_apply", "web_search", "turn_diff", "view_image"];

struct Message {
    line: usize,
    turn: usize,
    role: HistoryRole,
    text: String,
    at: Option<String>,
    event: bool,
}

/// Une copie dans l'autre flux ne vaut qu'une fois, jusqu'à la réponse ou au
/// prochain tour. Deux messages identiques du même flux sont deux prises de parole.
fn merge(messages: &[Message], b: &mut Builder<'_>) {
    for group in messages.chunk_by(|a, b| a.turn == b.turn && a.role == b.role) {
        let mut pending = HashMap::<(&str, bool), usize>::new();
        for m in group {
            let text = m.text.trim();
            if let Some(count) = pending.get_mut(&(text, !m.event)).filter(|n| **n > 0) {
                *count -= 1;
                continue;
            }
            *pending.entry((text, m.event)).or_default() += 1;
            b.message(m.line, m.role, &m.text, m.at.as_deref());
        }
    }
}

pub(super) fn parse(lines: Lines, b: &mut Builder<'_>) -> Result<Meta, HistoryReadError> {
    let mut meta: Option<Meta> = None;
    // Un message ne porte pas lui-même l'identifiant du fil. Seul un en-tête
    // valide du fil retenu autorise la lecture des événements suivants.
    let mut isolated = Some(SkipReason::UnexpectedShape);
    let mut claude_like = false;
    let mut messages = vec![];
    let mut turn = 0;
    for (n, v) in lines {
        let v = match v {
            Ok(v) => v,
            Err(reason) => {
                b.skip(n, reason);
                continue;
            }
        };
        if v.get("sessionId").is_some() {
            claude_like = true;
        }
        let at = v.get("timestamp").and_then(Value::as_str).map(str::to_string);
        let kind = v.get("type").and_then(Value::as_str);
        let payload = v.get("payload").filter(|p| p.is_object());
        let Some(kind) = kind else {
            b.skip(n, SkipReason::UnexpectedShape);
            continue;
        };
        if let Some(reason) = isolated.filter(|_| kind != "session_meta") {
            b.skip(n, reason);
            continue;
        }
        match (kind, payload) {
            ("session_meta", payload) => {
                let id = payload.and_then(|p| p.get("id").and_then(Value::as_str).filter(|id| !id.is_empty())
                    .or_else(|| p.get("session_id").and_then(Value::as_str)));
                isolated = match (&meta, payload, id) {
                    (None, Some(p), Some(id)) => {
                        if !valid_id(id) {
                            return Err(HistoryReadError::InvalidId);
                        }
                        let started = p.get("timestamp").and_then(Value::as_str).map(str::to_string).or(at);
                        meta = Some(Meta { id: id.to_string(), cwd: cwd(p.get("cwd")), started_at: started, title: None });
                        None
                    }
                    (Some(m), _, Some(id)) if id == m.id => {
                        b.ignored.other += 1;
                        None
                    }
                    (_, _, Some(id)) if valid_id(id) => Some(SkipReason::OtherConversation),
                    _ => Some(SkipReason::UnexpectedShape),
                };
                if let Some(reason) = isolated {
                    b.skip(n, reason);
                    // Ne pas dédoublonner de part et d'autre d'une coupure.
                    turn = n;
                }
            }
            ("response_item", Some(p)) => match p.get("type").and_then(Value::as_str) {
                Some("message") => {
                    let role = match p.get("role").and_then(Value::as_str) {
                        Some("user") => Some(HistoryRole::User),
                        Some("assistant") => Some(HistoryRole::Assistant),
                        Some(_) => None,
                        None => {
                            b.skip(n, SkipReason::UnexpectedShape);
                            continue;
                        }
                    };
                    let Some(content) = p.get("content").and_then(Value::as_array) else {
                        b.skip(n, SkipReason::UnexpectedShape);
                        continue;
                    };
                    let text = content
                        .iter()
                        .filter(|c| matches!(c.get("type").and_then(Value::as_str), Some("input_text" | "output_text" | "text")))
                        .filter_map(|c| c.get("text").and_then(Value::as_str))
                        .filter(|text| {
                            let hidden = injected(text);
                            if hidden {
                                b.ignored.context += 1;
                            }
                            !hidden
                        })
                        .collect::<Vec<_>>()
                        .join("\n");
                    match role {
                        // `developer`, `system` : instructions injectées.
                        None => b.ignored.context += 1,
                        Some(role) if !text.trim().is_empty() => messages.push(Message { line: n, turn, role, text, at, event: false }),
                        Some(_) => {}
                    }
                }
                Some("reasoning") => b.ignored.reasoning += 1,
                Some(t) if TOOL_ITEMS.contains(&t) => b.ignored.tools += 1,
                Some(_) => b.ignored.other += 1,
                None => b.skip(n, SkipReason::UnexpectedShape),
            },
            ("event_msg", Some(p)) => match p.get("type").and_then(Value::as_str) {
                Some(t @ ("user_message" | "agent_message")) => {
                    let role = if t == "user_message" { HistoryRole::User } else { HistoryRole::Assistant };
                    match p.get("message").and_then(Value::as_str) {
                        Some(text) if injected(text) => b.ignored.context += 1,
                        Some(text) if !text.trim().is_empty() => messages.push(Message { line: n, turn, role, text: text.to_owned(), at, event: true }),
                        Some(_) => {}
                        None => b.skip(n, SkipReason::UnexpectedShape),
                    }
                }
                Some("task_started" | "task_complete" | "turn_aborted") => {
                    turn = n;
                    b.ignored.other += 1;
                }
                Some(t) if t.starts_with("agent_reasoning") => b.ignored.reasoning += 1,
                Some(t) if TOOL_EVENTS.iter().any(|p| t.starts_with(p)) => b.ignored.tools += 1,
                Some(_) => b.ignored.other += 1,
                None => b.skip(n, SkipReason::UnexpectedShape),
            },
            ("response_item" | "event_msg", None) => b.skip(n, SkipReason::UnexpectedShape),
            ("turn_context", _) => {
                turn = n;
                b.ignored.other += 1;
            }
            // `compacted` et tout type inconnu : métadonnées non importées.
            _ => b.ignored.other += 1,
        }
    }
    let Some(meta) = meta else {
        return Err(if claude_like { HistoryReadError::WrongFormat(HistoryProvider::Codex) } else { HistoryReadError::NoConversation });
    };
    merge(&messages, b);
    Ok(meta)
}
