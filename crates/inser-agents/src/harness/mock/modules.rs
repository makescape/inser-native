//! Règles des modules expérimentaux du vrai harness (tag v0.2.2), recopiées pour le mock (port de
//! `harness/mockModules.ts`) : relais de quota, planifications, identités du courtier de secrets.
//! Messages tels quels, en anglais là où le Rust l'est. Aucune valeur de secret n'entre dans un message.

use std::collections::BTreeMap;

use serde_json::Value;

use super::util::{has_control, is_integer, js_number, quoted};
use crate::harness::contract::{ScheduleEntry, ScheduleRule, SecretIdentityEntry};

/// Le refus d'un module dont le drapeau était coupé à l'ouverture (modules.rs, `require`).
pub fn module_off(what: &str, flag: &str) -> String {
    format!(
        "{what} : fonction expérimentale coupée sur cette machine. Active le flag {flag} dans Réglages → Développement, puis relance le harness"
    )
}

/// `serde(deny_unknown_fields)` d'une structure, vu par `modules::args`.
pub fn check_fields(value: &Value, fields: &[&str], required: &[&str]) -> Result<(), String> {
    let Some(obj) = value.as_object() else {
        return Err("paramètres invalides : invalid type: expected struct".into());
    };
    if let Some(unknown) = obj.keys().find(|k| !fields.contains(&k.as_str())) {
        let expected = if fields.len() == 1 {
            format!("`{}`", fields[0])
        } else {
            format!("one of {}", fields.iter().map(|f| format!("`{f}`")).collect::<Vec<_>>().join(", "))
        };
        return Err(format!("paramètres invalides : unknown field `{unknown}`, expected {expected}"));
    }
    if let Some(missing) = required.iter().find(|k| !obj.contains_key(**k)) {
        return Err(format!("paramètres invalides : missing field `{missing}`"));
    }
    Ok(())
}

// ---------- relais de quota (`engine-fallbacks.json`) ----------

pub const MAX_FALLBACKS: u32 = 8;

fn instance_id_ok(value: &str) -> bool {
    let mut chars = value.chars();
    value.chars().count() <= 64
        && chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// `InstanceId::parse` (providers/model.rs).
pub fn instance_id(value: &str) -> Result<String, String> {
    if !instance_id_ok(value) {
        return Err(format!("identifiant d’instance invalide : {}", quoted(value)));
    }
    Ok(value.into())
}

/// `policy::parse` : en entier ou pas du tout ; rend la politique, clés triées.
pub fn parse_fallbacks(fallbacks: &Value) -> Result<BTreeMap<String, Vec<String>>, String> {
    let Some(obj) = fallbacks.as_object() else {
        return Err("paramètres invalides : invalid type: expected a map".into());
    };
    let mut keys: Vec<&String> = obj.keys().collect();
    keys.sort();
    let mut out = BTreeMap::new();
    for from in keys {
        let Some(to) = obj[from].as_array() else {
            return Err("paramètres invalides : invalid type: expected a sequence".into());
        };
        instance_id(from)?;
        if to.len() > MAX_FALLBACKS as usize {
            return Err(format!("{from} : au plus {MAX_FALLBACKS} instances de secours, pas {}", to.len()));
        }
        let mut targets: Vec<String> = Vec::new();
        for target in to {
            let target = target.as_str().unwrap_or_default();
            instance_id(target)?;
            if target == from {
                return Err(format!("{from} ne peut pas se secourir lui-même"));
            }
            if targets.iter().any(|t| t == target) {
                return Err(format!("{from} liste {target} deux fois"));
            }
            targets.push(target.into());
        }
        out.insert(from.clone(), targets);
    }
    Ok(out)
}

// ---------- planifications (`schedules.json`) ----------

pub const MAX_SCHEDULES: u32 = 32;
pub const MIN_EVERY_MINUTES: u32 = 15;
pub const MAX_EVERY_MINUTES: u32 = 720;
pub const MAX_FAILURES: u32 = 3;
const MAX_TIMES: usize = 24;
const MAX_PROMPT: usize = 16 * 1024;
pub const DAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];

pub const ENTRY_FIELDS: [&str; 11] =
    ["id", "enabled", "rule", "project", "prompt", "engine", "instance", "mode", "model", "effort", "approval"];
const ENTRY_REQUIRED: [&str; 7] = ["id", "enabled", "rule", "project", "prompt", "engine", "mode"];
const RULE_FIELDS: [&str; 3] = ["times", "everyMinutes", "days"];
const APPROVAL_FIELDS: [&str; 5] = ["coordinator", "commonDir", "directoryIdentity", "system", "systemDigest"];

/// `SchedulesSave` désérialisé (`deny_unknown_fields` à chaque niveau) : avant le drapeau.
pub fn check_schedule_fields(schedules: &Value) -> Result<(), String> {
    let Some(list) = schedules.as_array() else {
        return Err("paramètres invalides : invalid type: expected a sequence".into());
    };
    for entry in list {
        check_fields(entry, &ENTRY_FIELDS, &ENTRY_REQUIRED)?;
        check_fields(&entry["rule"], &RULE_FIELDS, &[])?;
        let approval = &entry["approval"];
        if !approval.is_null() {
            check_fields(approval, &APPROVAL_FIELDS, &["coordinator", "commonDir", "system", "systemDigest"])?;
        }
        // Les nombres de la règle se lisent comme le Rust (`u32`).
        let every = &entry["rule"]["everyMinutes"];
        if !every.is_null() && (!is_integer(every) || every.as_f64().is_some_and(|f| f < 0.0)) {
            return Err(format!("paramètres invalides : invalid value: {}, expected u32", js_number(every)));
        }
    }
    Ok(())
}

/// Une entrée telle que le fichier l'écrit (les facultatifs absents omis).
pub fn written_entry(entry: &ScheduleEntry) -> ScheduleEntry {
    entry.clone()
}

/// Empreinte d'une entrée telle qu'écrite : tout changement la relance (simulée, pas un sha256).
pub fn entry_digest(entry: &ScheduleEntry) -> String {
    serde_json::to_string(&written_entry(entry)).unwrap_or_default()
}

/// `HH:MM`, 24 heures, deux chiffres chacun (file.rs, `time`).
fn schedule_time(text: &str) -> Result<u32, String> {
    let bad = || format!("heure invalide {} : HH:MM attendu", quoted(text));
    let b = text.as_bytes();
    if b.len() != 5 || b[2] != b':' || !b[..2].iter().chain(&b[3..]).all(u8::is_ascii_digit) {
        return Err(bad());
    }
    let hour: u32 = text[..2].parse().map_err(|_| bad())?;
    let minute: u32 = text[3..].parse().map_err(|_| bad())?;
    if hour >= 24 || minute >= 60 {
        return Err(bad());
    }
    Ok(hour * 60 + minute)
}

/// `file::rule` : soit `times`, soit `everyMinutes`, et les jours.
fn schedule_rule(rule: &ScheduleRule) -> Result<(), String> {
    match (&rule.times, rule.every_minutes) {
        (Some(times), None) => {
            if times.is_empty() || times.len() > MAX_TIMES {
                return Err(format!("de 1 à {MAX_TIMES} heures dans rule.times"));
            }
            for t in times {
                schedule_time(t)?;
            }
        }
        (None, Some(every)) => {
            if !(MIN_EVERY_MINUTES..=MAX_EVERY_MINUTES).contains(&every) {
                return Err(format!("rule.everyMinutes va de {MIN_EVERY_MINUTES} à {MAX_EVERY_MINUTES} : pas {every}"));
            }
        }
        _ => return Err("rule demande soit times, soit everyMinutes".into()),
    }
    if let Some(days) = &rule.days {
        if days.is_empty() {
            return Err("rule.days est vide".into());
        }
        let mut seen: Vec<&str> = Vec::new();
        for name in days {
            if !DAYS.contains(&name.as_str()) {
                return Err(format!("jour inconnu {} : {}", quoted(name), DAYS.join(", ")));
            }
            if seen.contains(&name.as_str()) {
                return Err(format!("jour en double : {name}"));
            }
            seen.push(name);
        }
    }
    Ok(())
}

/// Un chemin absolu Windows (lecteur ou UNC) ou Unix.
pub fn is_absolute_path(p: &str) -> bool {
    let b = p.as_bytes();
    (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/'))
        || p.starts_with("\\\\")
        || p.starts_with('/')
}

fn schedule_id_ok(id: &str) -> bool {
    let mut chars = id.chars();
    id.len() <= 40
        && chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// `file::check` d'une entrée, dans l'ordre du Rust.
fn check_entry(entry: &ScheduleEntry, engines: &[&str]) -> Result<(), String> {
    if !schedule_id_ok(&entry.id) {
        return Err("identifiant invalide (a-z, 0-9, -, 40 caractères au plus, une lettre d'abord)".into());
    }
    if entry.mode == "full" {
        return Err("le mode full n'est pas permis à une planification : plan, ask ou auto".into());
    }
    if !["plan", "ask", "auto"].contains(&entry.mode.as_str()) {
        return Err(format!("mode inconnu {} : plan, ask ou auto", quoted(&entry.mode)));
    }
    if entry.project.chars().count() > 4096 || entry.project.contains('\0') || !is_absolute_path(&entry.project) {
        return Err(format!("chemin de projet invalide : {}", quoted(&entry.project)));
    }
    if entry.prompt.trim().is_empty() {
        return Err("la consigne est vide".into());
    }
    if entry.prompt.len() > MAX_PROMPT {
        return Err(format!("la consigne dépasse {} Kio", MAX_PROMPT / 1024));
    }
    if !engines.contains(&entry.engine.as_str()) {
        return Err(format!("moteur {} non branché au harness ({})", entry.engine, engines.join(" ou ")));
    }
    if let Some(instance) = &entry.instance {
        instance_id(instance)?;
    }
    schedule_rule(&entry.rule)
}

/// `file::parse` : tout le fichier, refusé en entier à la première entrée qui ne tient pas.
pub fn parse_schedules(entries: &[ScheduleEntry], engines: &[&str]) -> Result<(), String> {
    if entries.len() > MAX_SCHEDULES as usize {
        return Err(format!("au plus {MAX_SCHEDULES} planifications"));
    }
    let mut ids: Vec<&str> = Vec::new();
    for entry in entries {
        if ids.contains(&entry.id.as_str()) {
            return Err(format!("{} : identifiant en double", entry.id));
        }
        ids.push(&entry.id);
        check_entry(entry, engines).map_err(|e| format!("{} : {e}", entry.id))?;
    }
    Ok(())
}

/// Le refus de `save_schedules` quand une planification approuvée change ailleurs que `enabled`.
pub const APPROVED_LOCKED: &str = "Une planification approuvée peut être activée, suspendue ou supprimée. Pour en modifier les paramètres, propose une autre planification.";

// ---------- identités du courtier de secrets (`secret-identities.json`) ----------

pub const IDENTITIES_FILE: &str = "secret-identities.json";
pub const PLACEHOLDER: &str = "{secret}";
const MAX_IDENTITIES: usize = 64;
const MAX_HOSTS: usize = 16;
const MAX_TEMPLATE: usize = 1024;
/// En dessous, le masquage ne verrait pas la valeur.
pub const MIN_VALUE_CHARS: usize = 8;
const MAX_VALUE_BYTES: usize = 8 * 1024;
const CLIENT_HEADERS: [&str; 12] = [
    "host",
    "content-length",
    "transfer-encoding",
    "connection",
    "user-agent",
    "te",
    "upgrade",
    "expect",
    "trailer",
    "keep-alive",
    "proxy-authorization",
    "proxy-connection",
];

/// `identities::parse_host` : nom DNS (ou IPv4) et port, 443 par défaut.
pub fn parse_host(text: &str) -> Result<String, String> {
    let lower = text.to_ascii_lowercase();
    let mut name = lower.as_str();
    let mut port: u32 = 443;
    if let Some(at) = lower.rfind(':') {
        let raw = &lower[at + 1..];
        let digits = raw.strip_prefix('+').unwrap_or(raw);
        let n = if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) { digits.parse::<u64>().ok() } else { None };
        match n {
            Some(n) if n > 0 && n <= 65535 => port = n as u32,
            _ => return Err(format!("host {}: invalid port", quoted(text))),
        }
        name = &lower[..at];
    }
    let valid = !name.is_empty()
        && name.len() <= 253
        && !name.starts_with(['.', '-'])
        && !name.ends_with(['.', '-'])
        && !name.contains("..")
        && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-');
    if !valid {
        return Err(format!(
            "host {}: a host name such as api.example.com, optionally with :port (no scheme, path or wildcard)",
            quoted(text)
        ));
    }
    Ok(if port == 443 { name.to_string() } else { format!("{name}:{port}") })
}

fn is_token(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}

/// `HeaderTemplate::parse`, rendu comme son `Debug` : `Nom: préfixe{secret}suffixe`.
pub fn parse_header(text: &str) -> Result<String, String> {
    let bad = |why: &str| format!("header template {}: {why}", quoted(text));
    if text.len() > MAX_TEMPLATE {
        return Err(bad("too long"));
    }
    let Some(colon) = text.find(':') else { return Err(bad("expected `Name: value with {secret}`")) };
    let name = text[..colon].trim();
    if !is_token(name) {
        return Err(bad("invalid header name"));
    }
    if CLIENT_HEADERS.contains(&name.to_ascii_lowercase().as_str()) {
        return Err(bad("this header is written by the HTTP client itself"));
    }
    let value = text[colon + 1..].trim_start();
    if value.matches(PLACEHOLDER).count() != 1 {
        return Err(bad("the value must hold `{secret}` exactly once"));
    }
    if !value.chars().all(|c| c == '\t' || (' '..='~').contains(&c)) {
        return Err(bad("the value holds a control or non-ASCII character"));
    }
    Ok(format!("{name}: {value}"))
}

fn identity_name_ok(name: &str) -> bool {
    let mut chars = name.chars();
    name.len() <= 64
        && chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

/// `Identities::parse` : refusé en entier ; rend les identités telles que la vue les écrit.
pub fn parse_identities(identities: &[SecretIdentityEntry]) -> Result<Vec<SecretIdentityEntry>, String> {
    if identities.len() > MAX_IDENTITIES {
        return Err(format!("{IDENTITIES_FILE}: more than {MAX_IDENTITIES} identities"));
    }
    let mut out: Vec<SecretIdentityEntry> = Vec::new();
    for entry in identities {
        let invalid = |why: String| format!("{IDENTITIES_FILE}: identity {}: {why}", quoted(&entry.name));
        if !identity_name_ok(&entry.name) {
            return Err(invalid(format!(
                "identity name {}: lowercase letters, digits, `-` and `_`, starting with a letter, 64 characters at most",
                quoted(&entry.name)
            )));
        }
        if out.iter().any(|i| i.name == entry.name) {
            return Err(invalid("declared twice".into()));
        }
        if entry.hosts.is_empty() || entry.hosts.len() > MAX_HOSTS {
            return Err(invalid(format!("between 1 and {MAX_HOSTS} hosts")));
        }
        let hosts = entry.hosts.iter().map(|h| parse_host(h)).collect::<Result<Vec<_>, _>>().map_err(invalid)?;
        let header = parse_header(&entry.header).map_err(invalid)?;
        out.push(SecretIdentityEntry { name: entry.name.clone(), hosts, header });
    }
    Ok(out)
}

/// `vault::check_reference` d'une identité : `secret-identity-<nom>`.
pub fn check_reference(name: &str) -> Result<String, String> {
    let reference = format!("secret-identity-{name}");
    let mut chars = reference.chars();
    let ok = reference.len() <= 128
        && chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-');
    if !ok {
        return Err(format!("référence de secret invalide : {}", quoted(&reference)));
    }
    Ok(reference)
}

/// `secret_identities::store` puis `Vault::put`. Le message ne cite jamais la valeur.
pub fn check_secret_value(name: &str, value: &str, declared: Option<&[String]>, file: &str) -> Result<(), String> {
    let Some(declared) = declared else {
        return Err(format!("no identity is declared on this machine: the user declares them in {file}"));
    };
    if !declared.iter().any(|d| d == name) {
        return Err(if declared.is_empty() {
            format!("identité {name} non déclarée : le fichier n’en déclare aucune")
        } else {
            format!("identité {name} non déclarée dans {IDENTITIES_FILE} (déclarées : {})", declared.join(", "))
        });
    }
    if value.chars().count() < MIN_VALUE_CHARS {
        return Err(format!(
            "valeur de {name} trop courte ({MIN_VALUE_CHARS} caractères au moins) : elle ne pourrait pas être masquée"
        ));
    }
    if value.trim() != value {
        return Err(format!("valeur de {name} : espaces au début ou à la fin, refusée plutôt que retouchée"));
    }
    let reference = check_reference(name)?;
    if value.len() > MAX_VALUE_BYTES {
        return Err(format!("secret {reference} : valeur de plus de 8 Kio"));
    }
    if has_control(value) {
        return Err(format!("secret {reference} : la valeur contient un caractère de contrôle (retour à la ligne ?)"));
    }
    Ok(())
}
