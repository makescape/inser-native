//! Lecteur Claude `claude-project-jsonl-v1` : une ligne JSON par enregistrement. Les lignes
//! `user` et `assistant` portent `sessionId`, `cwd`, `timestamp` et `message` (`role`, `content`
//! texte ou blocs). `summary` donne un titre. Les blocs `thinking`, `tool_use`, `tool_result`,
//! les lignes `isMeta` (contexte) et `isSidechain` (sous-agents) ne sont pas importés.

use serde_json::Value;

use super::{Builder, HistoryProvider, HistoryReadError, HistoryRole, Lines, Meta, SkipReason, cwd, injected, valid_id};

const TOOL_BLOCKS: [&str; 6] = ["tool_use", "tool_result", "server_tool_use", "web_search_tool_result", "mcp_tool_use", "mcp_tool_result"];

pub(super) fn parse(lines: Lines, b: &mut Builder<'_>) -> Result<Meta, HistoryReadError> {
    let mut meta: Option<Meta> = None;
    let mut codex_like = false;
    let mut title: Option<String> = None;
    for (n, v) in lines {
        let v = match v {
            Ok(v) => v,
            Err(reason) => {
                b.skip(n, reason);
                continue;
            }
        };
        let kind = v.get("type").and_then(Value::as_str);
        if kind == Some("session_meta") && v.get("payload").is_some() {
            codex_like = true;
        }
        // Ni le contexte interne ni un sous-agent ne déterminent l'identifiant,
        // le projet, la date ou le titre de la conversation principale.
        if v["isSidechain"] == true {
            b.ignored.other += 1;
            continue;
        }
        if v["isMeta"] == true || v["isCompactSummary"] == true || v["attachment"]["isMeta"] == true {
            b.ignored.context += 1;
            continue;
        }
        match kind {
            Some(kind @ ("user" | "assistant")) => {
                let Some(session) = v.get("sessionId").and_then(Value::as_str) else {
                    b.skip(n, SkipReason::UnexpectedShape);
                    continue;
                };
                match &mut meta {
                    None => {
                        if !valid_id(session) {
                            return Err(HistoryReadError::InvalidId);
                        }
                        meta = Some(Meta {
                            id: session.to_string(),
                            cwd: cwd(v.get("cwd")),
                            started_at: v.get("timestamp").and_then(Value::as_str).map(str::to_string),
                            title: None,
                        });
                    }
                    Some(m) if m.id != session => {
                        b.skip(n, SkipReason::OtherConversation);
                        continue;
                    }
                    Some(m) => {
                        if m.cwd.is_none() {
                            m.cwd = cwd(v.get("cwd"));
                        }
                    }
                }
                let Some(message) = v.get("message").filter(|m| m.is_object()) else {
                    b.skip(n, SkipReason::UnexpectedShape);
                    continue;
                };
                let role = match message.get("role").and_then(Value::as_str).unwrap_or(kind) {
                    "user" => HistoryRole::User,
                    "assistant" => HistoryRole::Assistant,
                    _ => {
                        b.ignored.context += 1;
                        continue;
                    }
                };
                let at = v.get("timestamp").and_then(Value::as_str);
                match message.get("content") {
                    Some(Value::String(text)) if injected(text) => b.ignored.context += 1,
                    Some(Value::String(text)) => b.message(n, role, text, at),
                    Some(Value::Array(blocks)) => {
                        let mut texts = vec![];
                        for block in blocks {
                            match block.get("type").and_then(Value::as_str) {
                                Some("text") => match block.get("text").and_then(Value::as_str) {
                                    Some(t) if injected(t) => b.ignored.context += 1,
                                    Some(t) => texts.push(t),
                                    None => b.ignored.other += 1,
                                },
                                Some("thinking" | "redacted_thinking") => b.ignored.reasoning += 1,
                                Some(t) if TOOL_BLOCKS.contains(&t) => b.ignored.tools += 1,
                                _ => b.ignored.other += 1,
                            }
                        }
                        if !texts.is_empty() {
                            b.message(n, role, &texts.join("\n"), at);
                        }
                    }
                    _ => b.skip(n, SkipReason::UnexpectedShape),
                }
            }
            Some("summary") => match v.get("summary").and_then(Value::as_str) {
                Some(s) if title.is_none() => title = Some(b.short_text(s, 120)),
                Some(_) => b.ignored.other += 1,
                None => b.skip(n, SkipReason::UnexpectedShape),
            },
            Some(_) => b.ignored.other += 1,
            None => b.skip(n, SkipReason::UnexpectedShape),
        }
    }
    let Some(mut meta) = meta else {
        return Err(if codex_like { HistoryReadError::WrongFormat(HistoryProvider::Claude) } else { HistoryReadError::NoConversation });
    };
    meta.title = title;
    Ok(meta)
}
