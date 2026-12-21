//! Ce que la fenêtre peut montrer d'une commande ou d'une URL (crates/termorcharness-mcp/src/redact.rs)
//! et la lecture d'une déclaration MCP au format commun (format.rs), pour le harness simulé.

use std::collections::BTreeSet;

use serde_json::Value;

use crate::harness::contract::McpServerView;

const MASK: &str = "***";
const SECRET_WORDS: [&str; 10] =
    ["token", "secret", "password", "passwd", "apikey", "api-key", "api_key", "auth", "credential", "private"];
const TOKEN_PREFIXES: [&str; 20] = [
    "sk-", "sk_", "rk_", "ghp_", "gho_", "ghu_", "ghs_", "ghr_", "github_pat_", "glpat-", "xoxb-", "xoxp-", "xoxa-", "AKIA",
    "ASIA", "AIza", "ya29.", "eyJ", "npm_", "hf_",
];

fn secret_word(text: &str) -> bool {
    let lower = text.to_lowercase();
    SECRET_WORDS.iter().any(|w| lower.contains(w))
}

/// Une valeur qui se lit comme un jeton : préfixe connu, ou longue suite de lettres et de chiffres.
pub fn looks_secret(raw: &str) -> bool {
    let value = raw.trim();
    let value = value.strip_prefix("Bearer ").or_else(|| value.strip_prefix("Basic ")).unwrap_or(value);
    let len = value.encode_utf16().count();
    if len >= 12 && TOKEN_PREFIXES.iter().any(|p| value.starts_with(p)) {
        return true;
    }
    len >= 32
        && value.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_+=".contains(&b))
        && value.bytes().any(|b| b.is_ascii_digit())
        && value.bytes().any(|b| b.is_ascii_alphabetic())
}

/// Une commande telle qu'elle peut s'afficher (`redact::command`).
pub fn redact_command(argv: &[String]) -> Vec<String> {
    let mut shown = Vec::new();
    let mut hide_next = false;
    for arg in argv {
        let hide = hide_next;
        hide_next = false;
        if hide && !arg.starts_with('-') {
            shown.push(MASK.into());
            continue;
        }
        if let Some((key, value)) = arg.split_once('=') {
            if !key.contains('/') && secret_word(key) && !value.is_empty() && value != MASK {
                shown.push(format!("{key}={MASK}"));
                continue;
            }
        }
        if arg.starts_with('-') && !arg.contains('=') && secret_word(arg) {
            hide_next = true;
            shown.push(arg.clone());
        } else {
            shown.push(if looks_secret(arg) { MASK.into() } else { arg.clone() });
        }
    }
    shown
}

/// Une URL telle qu'elle peut s'afficher (`redact::url`).
pub fn redact_url(url: &str) -> String {
    let (base, fragment) = match url.find('#') {
        Some(i) => (&url[..i], Some(&url[i + 1..])),
        None => (url, None),
    };
    let (address, query) = match base.find('?') {
        Some(i) => (&base[..i], Some(&base[i + 1..])),
        None => (base, None),
    };
    let mut shown = address.to_string();
    if let Some(scheme) = address.find("://") {
        let rest = &address[scheme + 3..];
        let end = rest.find('/').unwrap_or(rest.len());
        if let Some(at) = rest[..end].rfind('@') {
            shown = format!("{}://{MASK}@{}{}", &address[..scheme], &rest[at + 1..end], &rest[end..]);
        }
    }
    if let Some(query) = query {
        let pairs: Vec<String> = query
            .split('&')
            .map(|pair| match pair.split_once('=') {
                None => pair.to_string(),
                Some((key, value)) => {
                    if secret_word(key) || key.to_lowercase() == "key" || looks_secret(value) {
                        format!("{key}={MASK}")
                    } else {
                        pair.to_string()
                    }
                }
            })
            .collect();
        shown = format!("{shown}?{}", pairs.join("&"));
    }
    match fragment {
        Some(f) => format!("{shown}#{f}"),
        None => shown,
    }
}

/// Une référence `${NOM}` ou `${NOM:-défaut}`.
pub struct Reference {
    pub name: String,
    pub fallback: Option<String>,
}

fn variable_name_ok(name: &str) -> bool {
    let mut chars = name.chars();
    name.len() <= 128
        && chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Chaque `${NOM}` et `${NOM:-défaut}` d'un texte (`format.rs`, `references`).
pub fn references(text: &str) -> Vec<Reference> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("${") {
        let after = &rest[start + 2..];
        let Some(end) = after.find('}') else { break };
        let inner = &after[..end];
        let (name, fallback) = match inner.find(":-") {
            Some(sep) => (&inner[..sep], Some(inner[sep + 2..].to_string())),
            None => (inner, None),
        };
        if variable_name_ok(name) {
            out.push(Reference { name: name.into(), fallback });
        }
        rest = &after[end + 1..];
    }
    out
}

/// Une déclaration lue (`Entry::parse`).
pub struct McpEntry {
    pub transport: &'static str,
    pub command: String,
    pub args: Vec<String>,
    pub url: String,
    pub env: Vec<(String, String)>,
    pub headers: Vec<(String, String)>,
    pub network: bool,
    pub disabled: bool,
    /// Toutes les chaînes qui peuvent porter une variable.
    pub texts: Vec<String>,
}

pub fn mcp_name_ok(name: &str) -> bool {
    !name.is_empty() && name.len() <= 64 && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// `Entry::parse` (format.rs) : stdio par `command`, distant par `url` ; messages du vrai harness.
pub fn parse_mcp_entry(name: &str, server: &Value) -> Result<McpEntry, String> {
    if !mcp_name_ok(name) {
        return Err(format!("nom de serveur invalide « {name} » (lettres, chiffres, - et _, 64 au plus)"));
    }
    let Some(o) = server.as_object() else { return Err(format!("{name} : un objet est attendu")) };
    let text = |key: &str| o.get(key).and_then(Value::as_str).map(str::to_string);
    let strings = |key: &str| -> Result<Vec<String>, String> {
        match o.get(key) {
            None | Some(Value::Null) => Ok(vec![]),
            Some(Value::Array(items)) => items
                .iter()
                .map(|i| i.as_str().map(str::to_string).ok_or_else(|| format!("{name} : {key} attend des chaînes")))
                .collect(),
            Some(_) => Err(format!("{name} : {key} attend un tableau de chaînes")),
        }
    };
    let pairs = |key: &str| -> Result<Vec<(String, String)>, String> {
        match o.get(key) {
            None | Some(Value::Null) => Ok(vec![]),
            Some(Value::Object(map)) => map
                .iter()
                .map(|(k, v)| {
                    v.as_str().map(|s| (k.clone(), s.to_string())).ok_or_else(|| format!("{name} : {key}.{k} attend une chaîne"))
                })
                .collect(),
            Some(_) => Err(format!("{name} : {key} attend un objet de chaînes")),
        }
    };
    let disabled = o.get("disabled") == Some(&Value::Bool(true));
    let declared = text("type");
    if let Some(command) = text("command") {
        if declared.as_deref().is_some_and(|d| d != "stdio") {
            return Err(format!("{name} : une commande va avec le type stdio"));
        }
        if command.trim().is_empty() {
            return Err(format!("{name} : commande vide"));
        }
        let args = strings("args")?;
        let env = pairs("env")?;
        let network = o.get("termorcharness").and_then(|c| c.get("network")) == Some(&Value::Bool(true));
        let mut texts = vec![command.clone()];
        texts.extend(args.iter().cloned());
        texts.extend(env.iter().map(|(_, v)| v.clone()));
        return Ok(McpEntry { transport: "stdio", command, args, url: String::new(), env, headers: vec![], network, disabled, texts });
    }
    if let Some(url) = text("url") {
        let kind = declared.unwrap_or_else(|| "http".into());
        if !["http", "streamable-http", "streamableHttp", "sse"].contains(&kind.as_str()) {
            return Err(format!("{name} : type inconnu « {kind} »"));
        }
        let headers = pairs("headers")?;
        let mut texts = vec![url.clone()];
        texts.extend(headers.iter().map(|(_, v)| v.clone()));
        return Ok(McpEntry {
            transport: if kind == "sse" { "sse" } else { "http" },
            command: String::new(),
            args: vec![],
            url,
            env: vec![],
            headers,
            network: false,
            disabled,
            texts,
        });
    }
    Err(format!("{name} : command (stdio) ou url (http, sse) attendu"))
}

/// Variables que la machine simulée a (environnement de termorcharness, puis shell de connexion).
pub const MACHINE_VARIABLES: [&str; 2] = ["GITHUB_TOKEN", "DATABASE_URL"];

/// Une déclaration au format commun, vérifiée comme `Entry::parse` : sa vue (jamais une valeur
/// d'en-tête ou de variable), ou l'erreur qui la rend illisible.
pub fn mcp_view(name: &str, source: &str, config: &Value) -> McpServerView {
    let mut view = McpServerView {
        name: name.into(),
        source: source.into(),
        transport: String::new(),
        target: String::new(),
        network: false,
        disabled: false,
        headers: vec![],
        env: vec![],
        variables: vec![],
        missing: vec![],
        error: None,
    };
    match parse_mcp_entry(name, config) {
        Ok(entry) => {
            view.disabled = entry.disabled;
            view.transport = entry.transport.into();
            view.target = if entry.transport == "stdio" {
                let mut argv = vec![entry.command.clone()];
                argv.extend(entry.args.iter().cloned());
                redact_command(&argv).join(" ")
            } else {
                redact_url(&entry.url)
            };
            view.network = entry.network;
            view.headers = entry.headers.iter().map(|(k, _)| k.clone()).collect();
            view.env = entry.env.iter().map(|(k, _)| k.clone()).collect();
            let refs: Vec<Reference> = entry.texts.iter().flat_map(|t| references(t)).collect();
            view.variables = refs.iter().map(|r| r.name.clone()).collect::<BTreeSet<_>>().into_iter().collect();
            view.missing = refs
                .iter()
                .filter(|r| r.fallback.is_none() && !MACHINE_VARIABLES.contains(&r.name.as_str()))
                .map(|r| r.name.clone())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
        }
        Err(e) => {
            view.error = Some(e);
            view.disabled = config.get("disabled") == Some(&Value::Bool(true));
        }
    }
    view
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    // « MCP : la fenêtre masque ce qui ressemble à un secret dans une commande ou une URL »
    #[test]
    fn mcp_la_fenetre_masque_ce_qui_ressemble_a_un_secret() {
        assert_eq!(
            redact_command(&v(&["srv", "--api-key=sk-live-0123456789", "GITHUB_TOKEN=x", "--auth", "--port", "8080"])),
            v(&["srv", "--api-key=***", "GITHUB_TOKEN=***", "--auth", "--port", "8080"])
        );
        assert_eq!(
            redact_command(&v(&["npx", "--token", "abc123", "ghp_0123456789abcdefghij"])),
            v(&["npx", "--token", "***", "***"])
        );
        assert_eq!(
            redact_url("https://user:pw@mcp.example.com/sse?key=abc&page=2#x"),
            "https://***@mcp.example.com/sse?key=***&page=2#x"
        );
        assert_eq!(redact_url("http://127.0.0.1:8080/mcp"), "http://127.0.0.1:8080/mcp");
    }
}
