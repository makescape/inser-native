//! Double hors ligne du pont public Agent SDK (`orcharness-kernel-claude-sdk`, protocole 5,
//! SDK 0.3.318 des contrats 0.6.1 et 0.6.8). Une trame JSON par ligne sur stdio. Il ne lance
//! jamais le binaire Claude Code nommé par `--orcharness-sdk-cli`, n'ouvre aucune
//! configuration, aucun compte ni réseau, et ne répond qu'avec du texte synthétique.

use serde_json::{Map, Value, json};
use std::io::{BufRead, Write};

/// `VERSION` de `kernel/claude-sdk/src/protocol.ts` et `sdk::PROTOCOL_VERSION`.
pub const BRIDGE_PROTOCOL: u64 = 5;
/// `@anthropic-ai/claude-agent-sdk` épinglé dans `package.json` des deux contrats.
pub const SDK_VERSION: &str = "0.3.318";
/// Au-delà, une trame est refusée comme le ferait `frameReader`.
pub const FRAME_LIMIT: usize = 8 * 1024 * 1024;
/// Session annoncée quand l'adaptateur n'en nomme aucune.
const DEFAULT_SESSION: &str = "00000000-0000-4000-8000-000000000001";
/// Modèle annoncé sans `--model` ni `set_model` : jamais celui d'un vrai service.
const DEFAULT_MODEL: &str = "claude-fixture-default";

/// `argumentsFor` de `protocol.ts` : options de l'adaptateur Rust, rien d'autre.
const SWITCHES: &[&str] = &[
    "-p", "--verbose", "--no-session-persistence", "--disable-slash-commands", "--include-partial-messages",
    "--strict-mcp-config", "--exclude-dynamic-system-prompt-sections", "--setting-sources=", "--safe-mode",
    "--orcharness-sdk-harness-compaction",
];
const PAIRS: &[&str] = &[
    "--orcharness-sdk-cli", "--output-format", "--input-format", "--model", "--effort", "--fast-mode",
    "--append-system-prompt", "--tools", "--mcp-config", "--permission-mode", "--permission-prompt-tool",
    "--allowedTools", "--orcharness-sdk-resume", "--orcharness-sdk-session",
];
const IMAGE_TYPES: &[&str] = &["image/png", "image/jpeg", "image/gif", "image/webp"];

#[derive(Debug)]
pub struct Args {
    pub model: Option<String>,
    pub session: String,
}

pub fn parse_args(args: &[String]) -> Result<Args, String> {
    let mut values = Map::new();
    let mut i = 0;
    while i < args.len() {
        let key = args[i].as_str();
        i += 1;
        if SWITCHES.contains(&key) {
            continue;
        }
        if !PAIRS.contains(&key) || i == args.len() {
            return Err(format!("Unsupported SDK bridge argument: {key}"));
        }
        values.insert(key.to_owned(), json!(args[i]));
        i += 1;
    }
    let get = |key: &str| values.get(key).and_then(Value::as_str);
    if !get("--orcharness-sdk-cli").is_some_and(|cli| cli.starts_with('/')) {
        return Err("An absolute Claude Code executable is required".into());
    }
    if get("--tools") != Some("") {
        return Err("Built-in tools must be disabled".into());
    }
    let session = get("--orcharness-sdk-session").or(get("--orcharness-sdk-resume")).unwrap_or(DEFAULT_SESSION);
    Ok(Args { model: get("--model").map(str::to_owned), session: session.to_owned() })
}

pub struct Bridge {
    model: String,
    session: String,
    started: bool,
    turns: u32,
}

impl Bridge {
    pub fn new(args: Args) -> Self {
        Self { model: args.model.unwrap_or_else(|| DEFAULT_MODEL.into()), session: args.session, started: false, turns: 0 }
    }

    /// Les trames répondues à une ligne de l'hôte. `Err` : erreur de protocole fatale.
    pub fn handle(&mut self, line: &str) -> Result<Vec<Value>, String> {
        if line.len() > FRAME_LIMIT {
            return Err("SDK bridge frame too large".into());
        }
        if line.trim().is_empty() {
            return Ok(Vec::new());
        }
        let frame: Value = serde_json::from_str(line).map_err(|_| "SDK bridge frame is not JSON".to_owned())?;
        match frame["type"].as_str() {
            Some("control_request") => {
                let id = frame["request_id"].as_str().ok_or("control_request without request_id")?;
                Ok(vec![self.control(id, &frame["request"])])
            }
            // Ce double n'envoie aucune requête à l'hôte, et n'a jamais de demande à annuler.
            Some("control_response" | "control_cancel_request" | "keep_alive") => Ok(Vec::new()),
            Some("user") => self.turn(&frame["message"]),
            other => Err(format!("Unsupported SDK bridge frame: {}", other.unwrap_or("without type"))),
        }
    }

    fn control(&mut self, id: &str, request: &Value) -> Value {
        let success = |response: Value| {
            json!({"type": "control_response", "response": {"subtype": "success", "request_id": id, "response": response}})
        };
        let error = |message: String| {
            json!({"type": "control_response", "response": {"subtype": "error", "request_id": id, "error": message}})
        };
        match request["subtype"].as_str() {
            Some("initialize") => success(json!({
                "commands": [], "output_style": "default", "available_output_styles": ["default"],
                "models": [{"value": self.model, "displayName": self.model, "description": "Offline fixture"}],
                // Contrat d'un CLI déconnecté : aucun compte simulé.
                "account": {"tokenSource": "none"},
                "bridgeVersion": BRIDGE_PROTOCOL, "sdkVersion": SDK_VERSION,
            })),
            Some("apply_flag_settings") if request["settings"].is_object() => success(json!({})),
            Some("set_model") => match &request["model"] {
                Value::String(model) => {
                    self.model = model.clone();
                    success(json!({"model": model}))
                }
                Value::Null => {
                    self.model = DEFAULT_MODEL.into();
                    success(json!({"model": DEFAULT_MODEL}))
                }
                _ => error("set_model needs a model name".into()),
            },
            Some("set_permission_mode") if request["mode"].is_string() => success(json!({"mode": request["mode"]})),
            // Les tours sont synchrones : rien n'est en cours ni en file.
            Some("interrupt") => success(json!({"still_queued": []})),
            Some(subtype @ ("apply_flag_settings" | "set_permission_mode")) => error(format!("Invalid {subtype} request")),
            Some(subtype) => error(format!("Unsupported fixture control request: {subtype}")),
            None => error("Unsupported fixture control request without subtype".into()),
        }
    }

    fn turn(&mut self, message: &Value) -> Result<Vec<Value>, String> {
        let text = user_text(message)?;
        self.turns += 1;
        let turn = self.turns;
        let mut frames = Vec::new();
        if !self.started {
            self.started = true;
            frames.push(json!({
                "type": "system", "subtype": "init", "session_id": self.session, "model": self.model,
                // Le jeu de test reproduit la trame d’initialisation minimale du Kernel.
                // Aucun appel d’outil ne sort du fournisseur synthétique.
                "tools": ["mcp__kernel__run_code"], "mcp_servers": [{"name": "kernel", "status": "connected"}], "slash_commands": [], "permissionMode": "default",
                "apiKeySource": "none", "uuid": format!("fixture-{turn}-init"),
            }));
        }
        let usage = json!({"input_tokens": 1, "output_tokens": 1, "cache_creation_input_tokens": 0, "cache_read_input_tokens": 0});
        let Some(answer) = self.answer(&text) else {
            frames.push(json!({
                "type": "result", "subtype": "error_during_execution", "is_error": true,
                "errors": ["Unsupported fixture prompt"], "duration_ms": 0, "duration_api_ms": 0, "num_turns": 1,
                "session_id": self.session, "usage": usage, "permission_denials": [], "uuid": format!("fixture-{turn}-result"),
            }));
            return Ok(frames);
        };
        frames.push(json!({
            "type": "assistant", "parent_tool_use_id": null, "session_id": self.session, "uuid": format!("fixture-{turn}-assistant"),
            "message": {
                "id": format!("msg_fixture_{turn}"), "type": "message", "role": "assistant", "model": self.model,
                "content": [{"type": "text", "text": answer}], "stop_reason": "end_turn", "stop_sequence": null, "usage": usage,
            },
        }));
        // Prix volontairement absent : aucun `total_cost_usd`.
        frames.push(json!({
            "type": "result", "subtype": "success", "is_error": false, "result": answer, "duration_ms": 0,
            "duration_api_ms": 0, "num_turns": 1, "stop_reason": "end_turn", "terminal_reason": "completed",
            "session_id": self.session, "usage": usage, "permission_denials": [], "uuid": format!("fixture-{turn}-result"),
        }));
        Ok(frames)
    }

    /// Texte synthétique des seules consignes connues.
    fn answer(&self, prompt: &str) -> Option<String> {
        let model = &self.model;
        if let Some((_, rest)) = prompt.split_once("SYNTH_TEST") {
            let letter: String = rest.trim_start().chars().take_while(char::is_ascii_alphanumeric).take(8).collect();
            let name = if letter.is_empty() { "SYNTH_TEST".to_owned() } else { format!("SYNTH_TEST {letter}") };
            return Some(format!("{name} answered by {model}: synthetic summary ready."));
        }
        prompt.contains("PLAIN_TEST").then(|| format!("PLAIN_TEST answered by {model}."))
    }
}

/// `userMessage` de `protocol.ts` : du texte, ou des blocs texte et image, rien d'autre.
fn user_text(message: &Value) -> Result<String, String> {
    if message["role"] != "user" {
        return Err("A user frame needs role `user`".into());
    }
    match &message["content"] {
        Value::String(text) => Ok(text.clone()),
        Value::Array(blocks) if !blocks.is_empty() => {
            let mut text = Vec::new();
            for block in blocks {
                match block["type"].as_str() {
                    Some("text") => text.push(block["text"].as_str().ok_or("A text block needs its text")?),
                    Some("image") => {
                        let source = &block["source"];
                        let typed = source["media_type"].as_str().is_some_and(|t| IMAGE_TYPES.contains(&t));
                        if source["type"] != "base64" || !typed || !source["data"].is_string() {
                            return Err("Unsupported image block".into());
                        }
                    }
                    _ => return Err("Unsupported user content block".into()),
                }
            }
            Ok(text.join("\n"))
        }
        _ => Err("A user frame needs text or content blocks".into()),
    }
}

/// Lit l'hôte jusqu'à la fin de stdin. Une erreur de protocole termine le pont en échec.
pub fn run() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut bridge = Bridge::new(parse_args(&args).map_err(anyhow::Error::msg)?);
    let mut out = std::io::stdout().lock();
    // `lines` ne coupe que sur `\n` (et retire `\r`), jamais sur U+2028 ou U+2029.
    for line in std::io::stdin().lock().lines() {
        for frame in bridge.handle(&line?).map_err(anyhow::Error::msg)? {
            writeln!(out, "{frame}")?;
        }
        out.flush()?;
    }
    Ok(())
}
