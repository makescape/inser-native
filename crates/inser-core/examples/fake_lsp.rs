//! Faux serveur de langage pour les tests (`cargo test` construit les exemples).
//!
//! ```text
//! fake_lsp                     serveur LSP minimal sur stdin/stdout
//! fake_lsp --crash-after-init  sort avec le code 3 juste après `initialized`
//! fake_lsp --fail-init         écrit « boom » sur stderr et sort avec le code 4
//! fake_lsp --echo [--code N] [--tag T]
//!                              recopie stdin sur stdout ligne à ligne, puis
//!                              sort avec le code N à la fin de l'entrée
//! ```
//!
//! Le serveur publie un diagnostic par ligne qui contient `error`, complète
//! par `alpha` / `beta`, et sort (code 3) si un document contient `crash`.

use std::io::{BufRead, BufReader, Write};

use serde_json::{json, Value};

fn echo(args: &[String]) -> ! {
    let mut code = 0;
    let mut tag = None;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--code" => code = it.next().and_then(|c| c.parse().ok()).unwrap_or(0),
            "--tag" => tag = it.next().cloned(),
            _ => {}
        }
    }
    let stdin = std::io::stdin();
    let mut out = std::io::stdout();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let _ = writeln!(out, "{line}");
        let _ = out.flush();
    }
    eprintln!("echo: fin");
    if let Some(tag) = tag {
        eprintln!("tag={tag}");
    }
    std::process::exit(code);
}

fn read_message(reader: &mut impl BufRead) -> Option<Value> {
    let mut length = None;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some(value) = line.strip_prefix("Content-Length:") {
            length = value.trim().parse::<usize>().ok();
        }
    }
    let mut body = vec![0u8; length?];
    reader.read_exact(&mut body).ok()?;
    serde_json::from_slice(&body).ok()
}

fn send(value: Value) {
    let body = value.to_string();
    let mut out = std::io::stdout().lock();
    // Écrit en deux morceaux : le client doit recoller les trames.
    let _ = write!(out, "Content-Length: {}\r\n\r\n", body.len());
    let _ = out.flush();
    let _ = out.write_all(body.as_bytes());
    let _ = out.flush();
}

fn diagnostics(uri: &str, text: &str, version: Option<i64>) {
    let items: Vec<Value> = text
        .lines()
        .enumerate()
        .filter_map(|(line, content)| {
            content.find("error").map(|col| {
                let col16 = content[..col].encode_utf16().count();
                json!({
                    "range": {
                        "start": {"line": line, "character": col16},
                        "end": {"line": line, "character": col16 + 5}
                    },
                    "severity": 1,
                    "source": "fake",
                    "message": format!("erreur ligne {}", line + 1)
                })
            })
        })
        .collect();
    send(json!({
        "jsonrpc": "2.0",
        "method": "textDocument/publishDiagnostics",
        "params": {"uri": uri, "version": version, "diagnostics": items}
    }));
}

/// Décalage en octets d'une position LSP (UTF-16) dans `text`.
fn offset(text: &str, pos: &Value) -> usize {
    let line = pos["line"].as_u64().unwrap_or(0) as usize;
    let character = pos["character"].as_u64().unwrap_or(0) as usize;
    let mut start = 0;
    for _ in 0..line {
        match text[start..].find('\n') {
            Some(i) => start += i + 1,
            None => return text.len(),
        }
    }
    let end = text[start..].find('\n').map_or(text.len(), |i| start + i);
    let mut units = 0;
    for (i, c) in text[start..end].char_indices() {
        if units >= character {
            return start + i;
        }
        units += c.len_utf16();
    }
    end
}

/// Mot sous la position : (ligne, début, fin en UTF-16, mot).
fn word_at(text: &str, pos: &Value) -> Option<(usize, usize, usize, String)> {
    let line = pos["line"].as_u64()? as usize;
    let character = pos["character"].as_u64()? as usize;
    let content: Vec<u16> = text.split('\n').nth(line)?.encode_utf16().collect();
    let is_word = |u: u16| char::from_u32(u as u32).is_some_and(|c| c.is_alphanumeric() || c == '_');
    let mut start = character.min(content.len());
    while start > 0 && is_word(content[start - 1]) {
        start -= 1;
    }
    let mut end = character.min(content.len());
    while end < content.len() && is_word(content[end]) {
        end += 1;
    }
    (start < end).then(|| (line, start, end, String::from_utf16_lossy(&content[start..end])))
}

/// Occurrences du mot entier `word` : (ligne, début, fin en UTF-16).
fn occurrences(text: &str, word: &str) -> Vec<(usize, usize, usize)> {
    let mut out = Vec::new();
    for (line, content) in text.split('\n').enumerate() {
        let mut from = 0;
        while let Some(i) = content[from..].find(word) {
            let at = from + i;
            let before = content[..at].chars().next_back();
            let after = content[at + word.len()..].chars().next();
            let boundary = |c: Option<char>| c.is_none_or(|c| !(c.is_alphanumeric() || c == '_'));
            if boundary(before) && boundary(after) {
                let s = content[..at].encode_utf16().count();
                out.push((line, s, s + word.encode_utf16().count()));
            }
            from = at + word.len();
        }
    }
    out
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--echo") {
        echo(&args[1..]);
    }
    if args.iter().any(|a| a == "--fail-init") {
        eprintln!("boom");
        std::process::exit(4);
    }
    let crash_after_init = args.iter().any(|a| a == "--crash-after-init");
    eprintln!("fake-lsp: started");

    let stdin = std::io::stdin();
    let mut reader = BufReader::new(stdin.lock());
    let mut shutdown = false;
    let mut docs: std::collections::HashMap<String, String> = Default::default();
    while let Some(message) = read_message(&mut reader) {
        let method = message.get("method").and_then(Value::as_str).unwrap_or("");
        let id = message.get("id").cloned();
        let params = message.get("params").cloned().unwrap_or(Value::Null);
        match (method, id) {
            ("initialize", Some(id)) => {
                let root = params.get("rootUri").cloned().unwrap_or(Value::Null);
                let encodings = params
                    .pointer("/capabilities/general/positionEncodings")
                    .cloned()
                    .unwrap_or(Value::Null);
                send(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "capabilities": {
                            "textDocumentSync": {"openClose": true, "change": 2, "save": true},
                            "completionProvider": {"triggerCharacters": ["."], "resolveProvider": false},
                            "hoverProvider": true,
                            "definitionProvider": true,
                            "referencesProvider": true,
                            "renameProvider": true,
                            "documentFormattingProvider": true,
                            "signatureHelpProvider": {"triggerCharacters": ["(", ","]},
                            "positionEncoding": "utf-16",
                            // Ce que le client a annoncé, pour les tests.
                            "experimental": {"rootUri": root, "positionEncodings": encodings}
                        },
                        "serverInfo": {"name": "fake-lsp", "version": "1"}
                    }
                }));
            }
            ("initialized", None) => {
                if crash_after_init {
                    eprintln!("fake-lsp: crash après initialisation");
                    std::process::exit(3);
                }
                // Requête du serveur : le client doit répondre lui-même.
                send(json!({
                    "jsonrpc": "2.0",
                    "id": "srv-1",
                    "method": "client/registerCapability",
                    "params": {"registrations": []}
                }));
            }
            ("", Some(Value::String(id))) if id == "srv-1" => {
                send(json!({
                    "jsonrpc": "2.0",
                    "method": "window/logMessage",
                    "params": {"type": 3, "message": "registered ok"}
                }));
            }
            ("textDocument/didOpen", None) => {
                let doc = &params["textDocument"];
                let uri = doc["uri"].as_str().unwrap_or("").to_string();
                let text = doc["text"].as_str().unwrap_or("").to_string();
                if text.contains("crash") {
                    eprintln!("fake-lsp: crash demandé");
                    std::process::exit(3);
                }
                diagnostics(&uri, &text, doc["version"].as_i64());
                docs.insert(uri, text);
            }
            ("textDocument/didChange", None) => {
                let uri = params["textDocument"]["uri"].as_str().unwrap_or("").to_string();
                let version = params["textDocument"]["version"].as_i64();
                let mut text = docs.get(&uri).cloned().unwrap_or_default();
                for change in params["contentChanges"].as_array().into_iter().flatten() {
                    let new_text = change["text"].as_str().unwrap_or("");
                    match change.get("range") {
                        Some(range) => {
                            let start = offset(&text, &range["start"]);
                            let end = offset(&text, &range["end"]).max(start);
                            text.replace_range(start..end, new_text);
                        }
                        None => text = new_text.to_string(),
                    }
                }
                if text.contains("crash") {
                    eprintln!("fake-lsp: crash demandé");
                    std::process::exit(3);
                }
                diagnostics(&uri, &text, version);
                docs.insert(uri, text);
            }
            ("textDocument/completion", Some(id)) => {
                send(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {"isIncomplete": false, "items": [
                        {"label": "alpha", "kind": 6, "detail": "i32", "documentation": {"kind": "markdown", "value": "Variable **alpha**.\n\n```rust\nlet alpha = 1;\n```"}},
                        {"label": "beta", "kind": 3, "insertTextFormat": 2, "insertText": "beta(${1:x}, ${2:y})$0"},
                        {"label": "gamma_import", "kind": 9, "additionalTextEdits": [
                            {"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 0}}, "newText": "use gamma;\n"}
                        ]}
                    ]}
                }));
            }
            ("textDocument/hover", Some(id)) => {
                let uri = params["textDocument"]["uri"].as_str().unwrap_or("");
                let word = docs.get(uri).and_then(|t| word_at(t, &params["position"]));
                let result = word.map(|(line, start, end, word)| json!({
                    "contents": {"kind": "markdown", "value": format!("```rust\nfn {word}()\n```\n---\nSymbole **{word}** <b>pas du HTML</b>")},
                    "range": {"start": {"line": line, "character": start}, "end": {"line": line, "character": end}}
                }));
                send(json!({"jsonrpc": "2.0", "id": id, "result": result}));
            }
            ("textDocument/definition", Some(id)) => {
                let uri = params["textDocument"]["uri"].as_str().unwrap_or("");
                // La définition : première occurrence du mot dans le document.
                let result = docs.get(uri).and_then(|t| {
                    let (_, _, _, word) = word_at(t, &params["position"])?;
                    occurrences(t, &word).into_iter().next().map(|(line, s, e)| json!({
                        "uri": uri,
                        "range": {"start": {"line": line, "character": s}, "end": {"line": line, "character": e}}
                    }))
                });
                send(json!({"jsonrpc": "2.0", "id": id, "result": result}));
            }
            ("textDocument/references", Some(id)) => {
                let uri = params["textDocument"]["uri"].as_str().unwrap_or("");
                let result: Vec<Value> = docs
                    .get(uri)
                    .and_then(|t| word_at(t, &params["position"]).map(|(_, _, _, w)| occurrences(t, &w)))
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(line, s, e)| json!({"uri": uri, "range": {"start": {"line": line, "character": s}, "end": {"line": line, "character": e}}}))
                    .collect();
                send(json!({"jsonrpc": "2.0", "id": id, "result": result}));
            }
            ("textDocument/rename", Some(id)) => {
                let uri = params["textDocument"]["uri"].as_str().unwrap_or("");
                let new_name = params["newName"].as_str().unwrap_or("");
                let edits: Vec<Value> = docs
                    .get(uri)
                    .and_then(|t| word_at(t, &params["position"]).map(|(_, _, _, w)| occurrences(t, &w)))
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(line, s, e)| json!({"range": {"start": {"line": line, "character": s}, "end": {"line": line, "character": e}}, "newText": new_name}))
                    .collect();
                send(json!({"jsonrpc": "2.0", "id": id, "result": {"changes": {uri: edits}}}));
            }
            ("textDocument/formatting", Some(id)) => {
                // Mise en forme : espaces en fin de ligne retirés.
                let uri = params["textDocument"]["uri"].as_str().unwrap_or("");
                let edits: Vec<Value> = docs
                    .get(uri)
                    .map(|t| {
                        t.split('\n')
                            .enumerate()
                            .filter_map(|(line, content)| {
                                let trimmed = content.trim_end_matches([' ', '\t']).encode_utf16().count();
                                let full = content.encode_utf16().count();
                                (trimmed < full).then(|| json!({
                                    "range": {"start": {"line": line, "character": trimmed}, "end": {"line": line, "character": full}},
                                    "newText": ""
                                }))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                send(json!({"jsonrpc": "2.0", "id": id, "result": edits}));
            }
            ("textDocument/signatureHelp", Some(id)) => {
                let uri = params["textDocument"]["uri"].as_str().unwrap_or("");
                let line = params["position"]["line"].as_u64().unwrap_or(0) as usize;
                let character = params["position"]["character"].as_u64().unwrap_or(0) as usize;
                let before: String = docs
                    .get(uri)
                    .and_then(|t| t.split('\n').nth(line))
                    .map(|l| l.encode_utf16().take(character).collect::<Vec<u16>>())
                    .map(|u| String::from_utf16_lossy(&u))
                    .unwrap_or_default();
                let open = before.rfind('(');
                let result = open.filter(|&o| !before[o..].contains(')')).map(|o| json!({
                    "signatures": [{
                        "label": "demo(a: i32, b: &str)",
                        "documentation": "Fonction de **démonstration**.",
                        "parameters": [{"label": [5, 11]}, {"label": "b: &str"}]
                    }],
                    "activeSignature": 0,
                    "activeParameter": before[o..].matches(',').count()
                }));
                send(json!({"jsonrpc": "2.0", "id": id, "result": result}));
            }
            ("shutdown", Some(id)) => {
                shutdown = true;
                send(json!({"jsonrpc": "2.0", "id": id, "result": null}));
            }
            ("exit", None) => std::process::exit(if shutdown { 0 } else { 1 }),
            (_, Some(id)) if !method.is_empty() => {
                send(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": {"code": -32601, "message": format!("méthode inconnue : {method}")}
                }));
            }
            _ => {}
        }
    }
    // Entrée fermée sans `exit` : comme un vrai serveur, on s'arrête.
    std::process::exit(if shutdown { 0 } else { 1 });
}
