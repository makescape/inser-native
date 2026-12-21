//! Les quatre adaptateurs de source : ce qui est signé et comment, puis la normalisation bornée.
//!
//! | Connecteur | Signature (HMAC-SHA256, hexadécimal) | Message signé | Livraison | Instant |
//! |---|---|---|---|---|
//! | GitHub | `X-Hub-Signature-256: sha256=…` | corps | `X-GitHub-Delivery` | `updated_at` de l'objet |
//! | Linear | `Linear-Signature: …` | corps | `Linear-Delivery` | `webhookTimestamp` (ms) |
//! | Slack | `X-Slack-Signature: v0=…` | `v0:{X-Slack-Request-Timestamp}:{corps}` | `event_id` | `event_time` (s) |
//! | Webhook | `X-Inser-Signature: sha256=…` | `{X-Inser-Timestamp}.{corps}` | `id` (facultatif) | `time_ms` |
//!
//! La vérification elle-même appartient au fournisseur ([`super::Provider::verify`]) : l'adaptateur
//! ne voit jamais le secret. Rien n'est lu du corps avant que la signature soit acceptée.
use super::{Connector, EVENT_FIELDS_MAX, Normalized, RawDelivery, RejectReason, VALUE_MAX, valid_field, valid_kind, valid_token};
use serde_json::Value;
use std::collections::BTreeMap;

/// La signature HMAC-SHA256 de `message`, en hexadécimal minuscule.
pub fn sign(key: &[u8], message: &[u8]) -> String {
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, key);
    data_encoding::HEXLOWER.encode(ring::hmac::sign(&key, message).as_ref())
}

/// Vérifie en temps constant une signature hexadécimale de `message`.
pub fn verify_signature(key: &[u8], message: &[u8], signature: &str) -> bool {
    let Ok(tag) = data_encoding::HEXLOWER_PERMISSIVE.decode(signature.as_bytes()) else { return false };
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, key);
    ring::hmac::verify(&key, message, &tag).is_ok()
}

/// L'empreinte SHA-256 de parties séparées, en hexadécimal.
pub fn digest(parts: &[&[u8]]) -> String {
    let mut ctx = ring::digest::Context::new(&ring::digest::SHA256);
    for part in parts {
        ctx.update(&(part.len() as u64).to_be_bytes());
        ctx.update(part);
    }
    data_encoding::HEXLOWER.encode(ctx.finish().as_ref())
}

/// Ce qu'une livraison prétend avoir signé.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signed {
    pub message: Vec<u8>,
    pub signature: String,
}

fn prefixed<'a>(value: Option<&'a str>, prefix: &str) -> Result<&'a str, RejectReason> {
    value.and_then(|v| v.strip_prefix(prefix)).filter(|s| !s.is_empty()).ok_or(RejectReason::Unverifiable)
}

fn joined(head: &str, sep: &[u8], body: &[u8]) -> Vec<u8> {
    let mut message = head.as_bytes().to_vec();
    message.extend_from_slice(sep);
    message.extend_from_slice(body);
    message
}

/// Le message signé et sa signature, selon le connecteur ; absent : non vérifiable.
pub fn signed(raw: &RawDelivery) -> Result<Signed, RejectReason> {
    let (message, signature) = match raw.connector {
        Connector::Github => (raw.body.clone(), prefixed(raw.header("x-hub-signature-256"), "sha256=")?),
        Connector::Linear => (raw.body.clone(), prefixed(raw.header("linear-signature"), "")?),
        Connector::Slack => {
            let ts = raw.header("x-slack-request-timestamp").filter(|t| t.bytes().all(|b| b.is_ascii_digit()) && !t.is_empty());
            let ts = ts.ok_or(RejectReason::Unverifiable)?;
            (joined(&format!("v0:{ts}"), b":", &raw.body), prefixed(raw.header("x-slack-signature"), "v0=")?)
        }
        Connector::Webhook => {
            let ts = raw.header("x-inser-timestamp").filter(|t| t.bytes().all(|b| b.is_ascii_digit()) && !t.is_empty());
            let ts = ts.ok_or(RejectReason::Unverifiable)?;
            (joined(ts, b".", &raw.body), prefixed(raw.header("x-inser-signature"), "sha256=")?)
        }
    };
    Ok(Signed { message, signature: signature.to_string() })
}

/// Une valeur bornée : sans caractère de contrôle, [`VALUE_MAX`] caractères au plus.
pub fn bounded(value: &str) -> String {
    let clean: String = value.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let clean = clean.trim();
    if clean.chars().count() > VALUE_MAX {
        let cut: String = clean.chars().take(VALUE_MAX - 1).collect();
        format!("{}…", cut.trim_end())
    } else {
        clean.to_string()
    }
}

fn at<'a>(v: &'a Value, path: &[&str]) -> Option<&'a Value> {
    path.iter().try_fold(v, |v, k| v.get(k))
}

fn text(v: &Value, path: &[&str]) -> Option<String> {
    match at(v, path)? {
        Value::String(s) => Some(bounded(s)),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// Le texte entier (déjà borné par la taille du corps), lu seulement pour la marque d'origine.
fn full(v: &Value, path: &[&str]) -> String {
    at(v, path).and_then(Value::as_str).unwrap_or_default().to_string()
}

fn required(v: &Value, path: &[&str]) -> Result<String, RejectReason> {
    text(v, path).filter(|s| !s.is_empty()).ok_or(RejectReason::Invalid)
}

fn rfc3339_ms(v: &Value, path: &[&str]) -> Result<i64, RejectReason> {
    let s = at(v, path).and_then(Value::as_str).ok_or(RejectReason::Invalid)?;
    chrono::DateTime::parse_from_rfc3339(s).map(|d| d.timestamp_millis()).map_err(|_| RejectReason::Invalid)
}

fn integer(v: &Value, path: &[&str]) -> Result<i64, RejectReason> {
    at(v, path).and_then(Value::as_i64).ok_or(RejectReason::Invalid)
}

fn header_token(raw: &RawDelivery, name: &str) -> Result<String, RejectReason> {
    raw.header(name).filter(|v| valid_token(v)).map(str::to_owned).ok_or(RejectReason::Invalid)
}

fn put(fields: &mut BTreeMap<String, String>, name: &str, value: Option<String>) {
    if let Some(value) = value.filter(|v| !v.is_empty()) {
        fields.insert(name.to_string(), value);
    }
}

/// Normalise une livraison dont la signature a été acceptée.
pub fn normalize(raw: &RawDelivery) -> Result<Normalized, RejectReason> {
    let body: Value = serde_json::from_slice(&raw.body).map_err(|_| RejectReason::Invalid)?;
    if !body.is_object() {
        return Err(RejectReason::Invalid);
    }
    match raw.connector {
        Connector::Github => github(raw, &body),
        Connector::Linear => linear(raw, &body),
        Connector::Slack => slack(raw, &body),
        Connector::Webhook => webhook(raw, &body),
    }
}

fn github(raw: &RawDelivery, body: &Value) -> Result<Normalized, RejectReason> {
    let event = raw.header("x-github-event").ok_or(RejectReason::Invalid)?;
    let object = match event {
        "workflow_run" => "workflow_run",
        "pull_request" => "pull_request",
        "issues" => "issue",
        _ => return Err(RejectReason::UnexpectedType),
    };
    let delivery = header_token(raw, "x-github-delivery")?;
    let action = required(body, &["action"])?;
    let kind = format!("{event}.{action}");
    if !valid_kind(&kind) {
        return Err(RejectReason::Invalid);
    }
    let o = body.get(object).filter(|o| o.is_object()).ok_or(RejectReason::Invalid)?;
    let repository = required(body, &["repository", "full_name"])?;
    let at_ms = rfc3339_ms(o, &["updated_at"])?;
    let mut fields = BTreeMap::new();
    put(&mut fields, "repository", Some(repository.clone()));
    put(&mut fields, "actor", text(body, &["sender", "login"]));
    put(&mut fields, "url", text(o, &["html_url"]));
    let (subject, free) = if object == "workflow_run" {
        let number = text(o, &["run_number"]).unwrap_or_default();
        let workflow = text(o, &["name"]).unwrap_or_default();
        put(&mut fields, "workflow", Some(workflow.clone()));
        put(&mut fields, "branch", text(o, &["head_branch"]));
        put(&mut fields, "conclusion", text(o, &["conclusion"]));
        put(&mut fields, "commit", text(o, &["head_sha"]).map(|s| s.chars().take(12).collect()));
        put(&mut fields, "number", Some(number.clone()));
        (format!("{repository} · {workflow} #{number}"), full(o, &["display_title"]))
    } else {
        let number = required(o, &["number"])?;
        put(&mut fields, "number", Some(number.clone()));
        put(&mut fields, "title", text(o, &["title"]));
        put(&mut fields, "branch", text(o, &["head", "ref"]));
        (format!("{repository}#{number}"), format!("{} {}", full(o, &["title"]), full(o, &["body"])))
    };
    Ok(Normalized {
        kind,
        delivery: Some(delivery),
        subject: bounded(&subject),
        at_ms,
        signed_ms: None,
        actor: text(body, &["sender", "login"]).unwrap_or_default(),
        fields,
        text: free,
    })
}

fn linear(raw: &RawDelivery, body: &Value) -> Result<Normalized, RejectReason> {
    let event = raw.header("linear-event").ok_or(RejectReason::Invalid)?;
    if !matches!(event, "Issue" | "Comment") {
        return Err(RejectReason::UnexpectedType);
    }
    if text(body, &["type"]).as_deref() != Some(event) {
        return Err(RejectReason::Invalid);
    }
    let delivery = header_token(raw, "linear-delivery")?;
    let action = required(body, &["action"])?;
    let kind = format!("{event}.{action}");
    if !valid_kind(&kind) {
        return Err(RejectReason::Invalid);
    }
    let data = body.get("data").filter(|d| d.is_object()).ok_or(RejectReason::Invalid)?;
    let at_ms = integer(body, &["webhookTimestamp"])?;
    let mut fields = BTreeMap::new();
    let identifier = if event == "Issue" { required(data, &["identifier"])? } else { required(data, &["issue", "identifier"])? };
    put(&mut fields, "identifier", Some(identifier.clone()));
    put(&mut fields, "team", text(data, &["team", "key"]));
    put(&mut fields, "title", text(data, &["title"]).or_else(|| text(data, &["issue", "title"])));
    put(&mut fields, "state", text(data, &["state", "name"]));
    put(&mut fields, "priority", text(data, &["priority"]));
    let labels: Vec<String> = data
        .get("labels")
        .and_then(Value::as_array)
        .map(|l| l.iter().take(EVENT_FIELDS_MAX).filter_map(|x| text(x, &["name"])).collect())
        .unwrap_or_default();
    put(&mut fields, "labels", Some(bounded(&labels.join(", "))));
    put(&mut fields, "url", text(body, &["url"]));
    let actor = text(body, &["actor", "name"]).unwrap_or_default();
    put(&mut fields, "actor", Some(actor.clone()));
    Ok(Normalized {
        kind,
        delivery: Some(delivery),
        subject: identifier,
        at_ms,
        signed_ms: None,
        actor,
        fields,
        text: format!("{} {}", full(data, &["description"]), full(data, &["body"])),
    })
}

fn slack(raw: &RawDelivery, body: &Value) -> Result<Normalized, RejectReason> {
    match text(body, &["type"]).as_deref() {
        Some("event_callback") => {}
        Some("url_verification" | "app_rate_limited") => return Err(RejectReason::UnexpectedType),
        Some(_) => return Err(RejectReason::UnsupportedVersion),
        None => return Err(RejectReason::Invalid),
    }
    let delivery = text(body, &["event_id"]).filter(|id| valid_token(id)).ok_or(RejectReason::Invalid)?;
    let event = body.get("event").filter(|e| e.is_object()).ok_or(RejectReason::Invalid)?;
    let kind = required(event, &["type"])?;
    if !matches!(kind.as_str(), "app_mention" | "message") {
        return Err(RejectReason::UnexpectedType);
    }
    let at_ms = integer(body, &["event_time"])?.saturating_mul(1000);
    let signed_ms = raw.header("x-slack-request-timestamp").and_then(|t| t.parse::<i64>().ok()).map(|s| s.saturating_mul(1000));
    let channel = required(event, &["channel"])?;
    let actor = text(event, &["user"]).or_else(|| text(event, &["bot_id"])).unwrap_or_default();
    let message = full(event, &["text"]);
    let mut fields = BTreeMap::new();
    put(&mut fields, "team", text(body, &["team_id"]));
    put(&mut fields, "channel", Some(channel.clone()));
    put(&mut fields, "user", Some(actor.clone()));
    put(&mut fields, "text", Some(bounded(&message)));
    put(&mut fields, "thread", text(event, &["thread_ts"]));
    Ok(Normalized { kind, delivery: Some(delivery), subject: channel, at_ms, signed_ms, actor, fields, text: message })
}

fn webhook(raw: &RawDelivery, body: &Value) -> Result<Normalized, RejectReason> {
    match body.get("specversion") {
        Some(Value::String(v)) if v == "1" => {}
        Some(_) => return Err(RejectReason::UnsupportedVersion),
        None => return Err(RejectReason::Invalid),
    }
    let kind = required(body, &["type"])?;
    if !valid_kind(&kind) {
        return Err(RejectReason::Invalid);
    }
    let delivery = match body.get("id") {
        None | Some(Value::Null) => None,
        Some(Value::String(id)) if valid_token(id) => Some(id.clone()),
        Some(_) => return Err(RejectReason::Invalid),
    };
    let at_ms = integer(body, &["time_ms"])?;
    let signed_ms = raw.header("x-inser-timestamp").and_then(|t| t.parse::<i64>().ok());
    let data = body.get("data").and_then(Value::as_object).ok_or(RejectReason::Invalid)?;
    if data.len() > EVENT_FIELDS_MAX {
        return Err(RejectReason::TooLarge);
    }
    let mut fields = BTreeMap::new();
    let mut free = String::new();
    for (k, v) in data {
        let Value::String(s) = v else { return Err(RejectReason::Invalid) };
        if !valid_field(k) {
            return Err(RejectReason::Invalid);
        }
        free.push_str(s.as_str());
        free.push(' ');
        put(&mut fields, k, Some(bounded(s)));
    }
    let subject = text(body, &["subject"]).unwrap_or_default();
    put(&mut fields, "subject", Some(subject.clone()));
    Ok(Normalized {
        kind,
        delivery,
        subject,
        at_ms,
        signed_ms,
        actor: fields.get("actor").cloned().unwrap_or_default(),
        fields,
        text: free,
    })
}
