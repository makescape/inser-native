//! Lecteur Codex `codex-rollout-jsonl-v1` : une ligne JSON par événement, `{type, payload}`.
//! `session_meta` (identifiant et dossier), `response_item` (messages, outils, raisonnements) et
//! `event_msg` (copie des messages pour l'interface, outils, compteurs). Les messages viennent
//! des `response_item` ; à défaut seulement, des `event_msg` (jamais les deux : doublons).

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

pub(super) fn parse(lines: Lines, b: &mut Builder<'_>) -> Result<Meta, HistoryReadError> {
    let mut meta: Option<Meta> = None;
    let mut claude_like = false;
    let mut items: Vec<(usize, HistoryRole, String, Option<String>)> = vec![];
    let mut events: Vec<(usize, HistoryRole, String, Option<String>)> = vec![];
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
        match (kind, payload) {
            ("session_meta", Some(p)) => {
                let id = p.get("id").and_then(Value::as_str);
                match (&meta, id) {
                    (None, Some(id)) => {
                        if !valid_id(id) {
                            return Err(HistoryReadError::InvalidId);
                        }
                        let started = p.get("timestamp").and_then(Value::as_str).map(str::to_string).or(at);
                        meta = Some(Meta { id: id.to_string(), cwd: cwd(p.get("cwd")), started_at: started, title: None });
                    }
                    (Some(m), Some(id)) if id != m.id => b.skip(n, SkipReason::OtherConversation),
                    (Some(_), Some(_)) => b.ignored.other += 1,
                    (_, None) => b.skip(n, SkipReason::UnexpectedShape),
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
                        .collect::<Vec<_>>()
                        .join("\n");
                    match role {
                        // `developer`, `system` : instructions injectées.
                        None => b.ignored.context += 1,
                        Some(_) if injected(&text) => b.ignored.context += 1,
                        Some(role) => items.push((n, role, text, at)),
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
                        Some(text) => events.push((n, role, text.to_string(), at)),
                        None => b.skip(n, SkipReason::UnexpectedShape),
                    }
                }
                Some(t) if t.starts_with("agent_reasoning") => b.ignored.reasoning += 1,
                Some(t) if TOOL_EVENTS.iter().any(|p| t.starts_with(p)) => b.ignored.tools += 1,
                Some(_) => b.ignored.other += 1,
                None => b.skip(n, SkipReason::UnexpectedShape),
            },
            ("session_meta" | "response_item" | "event_msg", None) => b.skip(n, SkipReason::UnexpectedShape),
            // `turn_context`, `compacted` et tout type inconnu : métadonnées non importées.
            _ => b.ignored.other += 1,
        }
    }
    let Some(meta) = meta else {
        return Err(if claude_like { HistoryReadError::WrongFormat(HistoryProvider::Codex) } else { HistoryReadError::NoConversation });
    };
    let chosen = if items.is_empty() { events } else { items };
    for (n, role, text, at) in chosen {
        b.message(n, role, &text, at.as_deref());
    }
    Ok(meta)
}
