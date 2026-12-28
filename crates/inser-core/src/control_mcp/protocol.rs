//! Protocole MCP (JSON-RPC 2.0, un message par ligne) du serveur de lecture : `initialize`,
//! `ping`, `tools/list`, `tools/call` sur trois outils. Toute autre méthode est inconnue.

use std::sync::Arc;

use serde_json::{json, Map, Value};

use super::{Category, ClientId, ControlMcp, Cursor, Inner, RefusalReason, SessionRecord};

/// Versions du protocole acceptées, la préférée d'abord.
pub const PROTOCOL_VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];

pub const PARSE_ERROR: i64 = -32700;
pub const INVALID_REQUEST: i64 = -32600;
pub const METHOD_NOT_FOUND: i64 = -32601;
pub const INVALID_PARAMS: i64 = -32602;
/// Client éteint, inconnu, retiré ou expiré : un seul code, sans détail.
pub const UNAUTHORIZED: i64 = -32001;
pub const NOT_INITIALIZED: i64 = -32002;

/// Taille maximale d'un message (64 Kio) : au-delà, refusé sans être lu.
pub const MAX_LINE: usize = 64 * 1024;
const PAGE_DEFAULT: usize = 20;
pub const PAGE_MAX: usize = 50;
/// Durée de vie d'un curseur, bornée aussi par l'autorisation.
pub const CURSOR_TTL_MS: i64 = 10 * 60_000;
const CURSORS_PER_CLIENT: usize = 32;

struct ToolSpec {
    name: &'static str,
    title: &'static str,
    description: &'static str,
    args: &'static [&'static str],
    requires: &'static [Category],
}

/// Les outils de lecture. Les outils d'action (US43, `actions.rs`) relèvent de droits
/// distincts, jamais déduits de ceux-ci, et ne sont listés qu'à qui les détient.
const TOOLS: [ToolSpec; 3] = [
    ToolSpec {
        name: "list_projects",
        title: "List granted projects",
        description: "List the Inser projects this client may read. Read-only: no tool can act on a session.",
        args: &[],
        requires: &[],
    },
    ToolSpec {
        name: "list_sessions",
        title: "List sessions",
        description: "List sessions of the granted projects, most recent first: opaque id, project, state, last update. Paginated with nextCursor. Read-only.",
        args: &["project", "cursor", "limit"],
        requires: &[Category::Sessions],
    },
    ToolSpec {
        name: "get_session_status",
        title: "Session status",
        description: "State of one granted session and, if granted, a numeric activity summary. Never the transcript or any output. Read-only.",
        args: &["session"],
        requires: &[Category::Sessions],
    },
];

/// Arguments ou outils qui demandent l'historique : jamais offerts.
const HISTORY_WORDS: [&str; 9] = ["history", "transcript", "message", "messages", "output", "log", "logs", "content", "include"];
/// Premiers mots d'un outil d'action : refusé comme mutation.
const MUTATION_VERBS: [&str; 22] = [
    "create", "send", "start", "stop", "cancel", "delete", "remove", "update", "set", "guide", "run", "archive", "resume", "approve",
    "deny", "write", "edit", "kill", "close", "open", "steer", "post",
];

fn tool_schema(t: &ToolSpec) -> Value {
    let mut props = Map::new();
    for a in t.args {
        let schema = match *a {
            "limit" => json!({ "type": "integer", "minimum": 1, "maximum": PAGE_MAX, "description": "Page size (default 20)." }),
            "cursor" => json!({ "type": "string", "description": "nextCursor of the previous page. Alone: it carries its filter." }),
            "project" => json!({ "type": "string", "description": "Project id from list_projects." }),
            _ => json!({ "type": "string", "description": "Session id from list_sessions." }),
        };
        props.insert(a.to_string(), schema);
    }
    let required: Vec<&str> = if t.name == "get_session_status" { vec!["session"] } else { vec![] };
    json!({
        "name": t.name,
        "title": t.title,
        "description": t.description,
        "inputSchema": { "type": "object", "properties": props, "required": required, "additionalProperties": false },
        "annotations": { "title": t.title, "readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false },
    })
}

fn rpc_ok(id: &Value, result: Value) -> String {
    json!({ "jsonrpc": "2.0", "id": id, "result": result }).to_string()
}

fn rpc_error(id: &Value, code: i64, message: &str, reason: Option<&str>) -> String {
    let mut error = json!({ "code": code, "message": message });
    if let Some(r) = reason {
        error["data"] = json!({ "reason": r });
    }
    json!({ "jsonrpc": "2.0", "id": id, "error": error }).to_string()
}

pub(super) fn tool_result(structured: Value, is_error: bool) -> Value {
    json!({ "content": [{ "type": "text", "text": structured.to_string() }], "structuredContent": structured, "isError": is_error })
}

/// Refus d'un outil : un code et une phrase fixes. « not_found » couvre aussi bien l'inexistant
/// que l'exclu.
fn tool_refusal(code: &str) -> Value {
    let message = match code {
        "not_found" => "Not found or not permitted.",
        "not_granted" => "This information is not granted to this client.",
        _ => "Cursor expired or not valid for this client.",
    };
    tool_result(json!({ "error": code, "message": message }), true)
}

fn known_tool(name: &str) -> Option<&'static str> {
    TOOLS.iter().find(|t| t.name == name).map(|t| t.name)
}

/// Pourquoi un outil inconnu est refusé (le nom lui-même n'est jamais consigné).
fn classify_unknown(name: &str) -> RefusalReason {
    let lower = name.to_lowercase();
    let first = lower.split(['_', '/', '.', '-']).next().unwrap_or("");
    if MUTATION_VERBS.contains(&first) {
        RefusalReason::MutationRefused
    } else if HISTORY_WORDS.iter().any(|w| lower.contains(w)) {
        RefusalReason::HistoryNotOffered
    } else {
        RefusalReason::UnknownTool
    }
}

fn client_reason(reason: RefusalReason) -> &'static str {
    match reason {
        RefusalReason::MutationRefused => "read_only",
        RefusalReason::HistoryNotOffered => "not_offered",
        RefusalReason::UnknownTool => "unknown_tool",
        _ => "invalid_arguments",
    }
}

pub(super) fn updated_at(ms: Option<i64>) -> Value {
    ms.and_then(chrono::DateTime::from_timestamp_millis)
        .map(|d| Value::String(d.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)))
        .unwrap_or(Value::Null)
}

/// Une voie ouverte pour un client : l'identité est fixée ici, jamais lue dans un message.
pub struct Channel {
    server: Arc<ControlMcp>,
    client: ClientId,
    initialized: bool,
}

impl ControlMcp {
    /// Le canal d'un client, en mémoire. Aucune donnée tant que l'autorisation n'est pas valide.
    pub fn channel(self: &Arc<Self>, client: &ClientId) -> Channel {
        Channel { server: self.clone(), client: client.clone(), initialized: false }
    }
}

/// Une erreur de protocole : code, message, raison pour le client.
pub(super) struct RpcFail(pub(super) i64, pub(super) &'static str, pub(super) Option<&'static str>);

impl Channel {
    pub fn client(&self) -> &ClientId {
        &self.client
    }

    fn refuse(&self, tool: Option<&'static str>, reason: RefusalReason) {
        let now = self.server.clock.now_ms();
        let mut inner = self.server.lock();
        ControlMcp::refuse(&mut inner, now, &self.client, tool, reason);
    }

    /// Un message brut reçu du flux.
    pub fn handle_bytes(&mut self, bytes: &[u8]) -> Option<String> {
        if bytes.len() > MAX_LINE {
            return Some(self.too_large());
        }
        match std::str::from_utf8(bytes) {
            Ok(text) => self.handle_line(text),
            Err(_) => {
                self.refuse(None, RefusalReason::Malformed);
                Some(rpc_error(&Value::Null, PARSE_ERROR, "Parse error.", None))
            }
        }
    }

    pub(crate) fn too_large(&self) -> String {
        self.refuse(None, RefusalReason::TooLarge);
        rpc_error(&Value::Null, INVALID_REQUEST, "Request too large.", None)
    }

    /// Un message JSON-RPC ; la réponse à écrire, ou rien pour une notification.
    pub fn handle_line(&mut self, line: &str) -> Option<String> {
        if line.len() > MAX_LINE {
            return Some(self.too_large());
        }
        let line = line.trim();
        if line.is_empty() {
            return None;
        }
        let Ok(message) = serde_json::from_str::<Value>(line) else {
            self.refuse(None, RefusalReason::Malformed);
            return Some(rpc_error(&Value::Null, PARSE_ERROR, "Parse error.", None));
        };
        let Value::Object(obj) = message else {
            self.refuse(None, RefusalReason::Malformed);
            return Some(rpc_error(&Value::Null, INVALID_REQUEST, "Invalid request.", None));
        };
        let id = obj.get("id").cloned().filter(|v| !v.is_null());
        let method = obj.get("method").and_then(Value::as_str);
        let Some(method) = method.filter(|_| obj.get("jsonrpc") == Some(&json!("2.0"))) else {
            // Une réponse du client (aucune requête n'est émise par ce serveur) : ignorée.
            if method.is_none() && (obj.contains_key("result") || obj.contains_key("error")) {
                return None;
            }
            self.refuse(None, RefusalReason::Malformed);
            return Some(rpc_error(id.as_ref().unwrap_or(&Value::Null), INVALID_REQUEST, "Invalid request.", None));
        };
        // Une notification n'a pas de réponse et ne produit aucun effet.
        let id = id?;
        let params = obj.get("params").cloned().unwrap_or(Value::Null);
        Some(self.request(&id, method, &params))
    }

    fn request(&mut self, id: &Value, method: &str, params: &Value) -> String {
        let server = self.server.clone();
        let now = server.clock.now_ms();
        let mut inner = server.lock();
        let tool = (method == "tools/call").then(|| params.get("name").and_then(Value::as_str).and_then(known_tool)).flatten();
        let grant = match server.authorize(&mut inner, &self.client, now) {
            Ok(g) => g,
            Err(reason) => {
                ControlMcp::refuse(&mut inner, now, &self.client, tool, reason);
                return rpc_error(id, UNAUTHORIZED, "Access denied.", None);
            }
        };
        match method {
            "initialize" => {
                self.initialized = true;
                let asked = params.get("protocolVersion").and_then(Value::as_str);
                let version = asked.filter(|v| PROTOCOL_VERSIONS.contains(v)).unwrap_or(PROTOCOL_VERSIONS[0]);
                // US43 · un client qui peut proposer des actions l'apprend ici ; les autres
                // gardent le serveur en lecture seule.
                let (title, instructions) = if ControlMcp::acting_client(&inner, grant) {
                    (
                        "Inser",
                        "Access to the Inser sessions this client was granted. Action tools only propose: each request waits for a one-time decision by the user in Inser and returns a receipt to follow with get_request_status. Reuse the same requestKey to retry safely; never change its content.",
                    )
                } else {
                    ("Inser (read-only)", "Read-only access to the Inser sessions this client was granted. No tool can create, guide or stop a session.")
                };
                rpc_ok(
                    id,
                    json!({
                        "protocolVersion": version,
                        "capabilities": { "tools": { "listChanged": false } },
                        "serverInfo": { "name": "inser-control", "title": title, "version": env!("CARGO_PKG_VERSION") },
                        "instructions": instructions,
                    }),
                )
            }
            "ping" => rpc_ok(id, json!({})),
            _ if !self.initialized => {
                ControlMcp::refuse(&mut inner, now, &self.client, tool, RefusalReason::NotInitialized);
                rpc_error(id, NOT_INITIALIZED, "Server not initialized.", None)
            }
            "tools/list" => {
                let cats = &inner.grants[grant].categories;
                let mut tools: Vec<Value> = TOOLS.iter().filter(|t| t.requires.iter().all(|c| cats.contains(c))).map(tool_schema).collect();
                tools.extend(ControlMcp::action_tools(&inner, grant));
                rpc_ok(id, json!({ "tools": tools }))
            }
            "tools/call" => match server.call(&mut inner, grant, now, &self.client, params) {
                Ok(result) => rpc_ok(id, result),
                Err(RpcFail(code, message, reason)) => rpc_error(id, code, message, reason),
            },
            _ => {
                ControlMcp::refuse(&mut inner, now, &self.client, None, RefusalReason::UnknownMethod);
                rpc_error(id, METHOD_NOT_FOUND, "Method not found.", None)
            }
        }
    }
}

impl ControlMcp {
    fn call(&self, inner: &mut Inner, grant: usize, now: i64, client: &ClientId, params: &Value) -> Result<Value, RpcFail> {
        let invalid = |inner: &mut Inner, tool, reason| {
            ControlMcp::refuse(inner, now, client, tool, reason);
            RpcFail(INVALID_PARAMS, if reason == RefusalReason::UnknownTool { "Unknown tool." } else { "Invalid arguments." }, Some(client_reason(reason)))
        };
        let Some(name) = params.get("name").and_then(Value::as_str) else {
            return Err(invalid(inner, None, RefusalReason::InvalidArguments));
        };
        // US43 · outils d'action et de reçu, sous des droits distincts de la lecture.
        if let Some(out) = self.call_action(inner, grant, now, client, name, params) {
            return out;
        }
        let Some(spec) = TOOLS.iter().find(|t| t.name == name) else {
            let reason = classify_unknown(name);
            let mut fail = invalid(inner, None, reason);
            fail.1 = if reason == RefusalReason::MutationRefused { "This tool is not available for this client." } else { "Unknown tool." };
            return Err(fail);
        };
        let tool = Some(spec.name);
        let args = match params.get("arguments") {
            None | Some(Value::Null) => Map::new(),
            Some(Value::Object(m)) => m.clone(),
            Some(_) => return Err(invalid(inner, tool, RefusalReason::InvalidArguments)),
        };
        if let Some(k) = args.keys().find(|k| !spec.args.contains(&k.as_str())) {
            let reason = if HISTORY_WORDS.contains(&k.to_lowercase().as_str()) { RefusalReason::HistoryNotOffered } else { RefusalReason::InvalidArguments };
            return Err(invalid(inner, tool, reason));
        }
        if !spec.requires.iter().all(|c| inner.grants[grant].categories.contains(c)) {
            ControlMcp::refuse(inner, now, client, tool, RefusalReason::CategoryNotGranted);
            return Ok(tool_refusal("not_granted"));
        }
        let string_arg = |k: &str| -> Result<Option<String>, ()> {
            match args.get(k) {
                None | Some(Value::Null) => Ok(None),
                Some(Value::String(s)) => Ok(Some(s.clone())),
                Some(_) => Err(()),
            }
        };
        let result = match spec.name {
            "list_projects" => self.list_projects(inner, grant, client),
            "list_sessions" => {
                let (Ok(project), Ok(cursor)) = (string_arg("project"), string_arg("cursor")) else {
                    return Err(invalid(inner, tool, RefusalReason::InvalidArguments));
                };
                let limit = match args.get("limit") {
                    None | Some(Value::Null) => None,
                    Some(v) => match v.as_u64() {
                        Some(n) if (1..=PAGE_MAX as u64).contains(&n) => Some(n as usize),
                        _ => return Err(invalid(inner, tool, RefusalReason::InvalidArguments)),
                    },
                };
                match cursor {
                    Some(token) if args.len() == 1 => self.next_page(inner, grant, now, client, &token),
                    Some(_) => Err(RefusalReason::InvalidCursor),
                    None => self.first_page(inner, grant, now, client, project.as_deref(), limit.unwrap_or(PAGE_DEFAULT)),
                }
            }
            _ => {
                let Ok(Some(session)) = string_arg("session") else {
                    return Err(invalid(inner, tool, RefusalReason::InvalidArguments));
                };
                self.session_status(inner, grant, client, &session)
            }
        };
        match result {
            Ok(structured) => {
                ControlMcp::note_read(inner, grant, now);
                Ok(tool_result(structured, false))
            }
            Err(reason) => {
                ControlMcp::refuse(inner, now, client, tool, reason);
                Ok(tool_refusal(match reason {
                    RefusalReason::InvalidCursor => "invalid_cursor",
                    _ => "not_found",
                }))
            }
        }
    }

    fn list_projects(&self, inner: &Inner, grant: usize, client: &ClientId) -> Result<Value, RefusalReason> {
        let g = &inner.grants[grant];
        let with_sessions = g.categories.contains(&Category::Sessions);
        let projects: Vec<Value> = inner
            .snapshot
            .projects
            .iter()
            .filter(|p| g.projects.contains(&p.key))
            .map(|p| {
                let mut o = json!({ "id": self.opaque(client, 'p', &p.key), "name": p.label });
                if with_sessions {
                    o["sessions"] = json!(inner.snapshot.sessions.iter().filter(|s| s.project == p.key).count());
                }
                o
            })
            .collect();
        Ok(json!({ "projects": projects, "incomplete": !inner.snapshot.complete, "readOnly": true }))
    }

    fn session_json(&self, client: &ClientId, s: &SessionRecord) -> Value {
        json!({
            "id": self.opaque(client, 's', &s.key),
            "project": self.opaque(client, 'p', &s.project),
            "state": s.state.as_str(),
            "updatedAt": updated_at(s.updated_at_ms),
        })
    }

    fn first_page(&self, inner: &mut Inner, grant: usize, now: i64, client: &ClientId, project: Option<&str>, limit: usize) -> Result<Value, RefusalReason> {
        let g = &inner.grants[grant];
        // Le projet demandé, résolu dans le périmètre seulement : un projet exclu et un
        // projet inexistant sont indiscernables.
        let project_key = match project {
            None => None,
            Some(id) => Some(
                g.projects
                    .iter()
                    .find(|k| self.opaque(client, 'p', k) == id && inner.snapshot.projects.iter().any(|p| &p.key == *k))
                    .cloned()
                    .ok_or(RefusalReason::OutOfScope)?,
            ),
        };
        // Filtrer avant de paginer.
        let mut sessions: Vec<&SessionRecord> = inner
            .snapshot
            .sessions
            .iter()
            .filter(|s| g.projects.contains(&s.project) && project_key.as_ref().is_none_or(|k| &s.project == k))
            .collect();
        sessions.sort_by(|a, b| b.updated_at_ms.unwrap_or(i64::MIN).cmp(&a.updated_at_ms.unwrap_or(i64::MIN)).then_with(|| a.key.cmp(&b.key)));
        let keys: Vec<String> = sessions.iter().map(|s| s.key.clone()).collect();
        Ok(self.page(inner, grant, now, client, keys, limit))
    }

    fn next_page(&self, inner: &mut Inner, grant: usize, now: i64, client: &ClientId, token: &str) -> Result<Value, RefusalReason> {
        let version = inner.grants[grant].version;
        let valid = inner
            .cursors
            .get(token)
            .is_some_and(|c| &c.client == client && c.version == version && now - c.created_at_ms <= CURSOR_TTL_MS);
        if !valid {
            return Err(RefusalReason::InvalidCursor);
        }
        let cursor = &inner.cursors[token];
        let (keys, limit) = (cursor.keys.clone(), cursor.limit);
        Ok(self.page(inner, grant, now, client, keys, limit))
    }

    /// Une page de `keys`, chaque session revérifiée dans le périmètre courant. Une session
    /// disparue laisse un trou signalé par `incomplete`.
    fn page(&self, inner: &mut Inner, grant: usize, now: i64, client: &ClientId, keys: Vec<String>, limit: usize) -> Value {
        let g = &inner.grants[grant];
        let (version, scope) = (g.version, &g.projects);
        let mut incomplete = !inner.snapshot.complete;
        let take = limit.min(keys.len());
        let mut out = Vec::with_capacity(take);
        for key in &keys[..take] {
            match inner.snapshot.sessions.iter().find(|s| &s.key == key && scope.contains(&s.project)) {
                Some(s) => out.push(self.session_json(client, s)),
                None => incomplete = true,
            }
        }
        let rest: Vec<String> = keys[take..].to_vec();
        let mut page = json!({ "sessions": out, "incomplete": incomplete, "readOnly": true });
        if !rest.is_empty() {
            let token = format!("c_{}", self.random_hex(16));
            // Au plus quelques curseurs par client : les plus anciens partent.
            let mut mine: Vec<(String, i64)> =
                inner.cursors.iter().filter(|(_, c)| &c.client == client).map(|(t, c)| (t.clone(), c.created_at_ms)).collect();
            if mine.len() >= CURSORS_PER_CLIENT {
                mine.sort_by_key(|(_, at)| *at);
                for (t, _) in mine.iter().take(mine.len() + 1 - CURSORS_PER_CLIENT) {
                    inner.cursors.remove(t);
                }
            }
            inner.cursors.retain(|_, c| now - c.created_at_ms <= CURSOR_TTL_MS);
            inner.cursors.insert(token.clone(), Cursor { client: client.clone(), version, keys: rest, limit, created_at_ms: now });
            page["nextCursor"] = json!(token);
        }
        page
    }

    fn session_status(&self, inner: &Inner, grant: usize, client: &ClientId, id: &str) -> Result<Value, RefusalReason> {
        let g = &inner.grants[grant];
        let s = inner
            .snapshot
            .sessions
            .iter()
            .find(|s| g.projects.contains(&s.project) && self.opaque(client, 's', &s.key) == id)
            .ok_or(RefusalReason::OutOfScope)?;
        let mut status = self.session_json(client, s);
        status["incomplete"] = json!(!inner.snapshot.complete);
        status["readOnly"] = json!(true);
        if ControlMcp::may_target_turns(inner, grant, &s.project) {
            status["turn"] = json!(s.turn);
            if let Some((_, target)) = self.stop_observation(inner, grant, s) {
                status["stopTarget"] = json!(target);
            }
        }
        if g.categories.contains(&Category::Activity) {
            status["activity"] = json!({
                "pendingApprovals": s.activity.pending_approvals,
                "pendingQuestions": s.activity.pending_questions,
                "changedFiles": s.activity.changed_files,
            });
        }
        Ok(status)
    }
}
