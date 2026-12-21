//! Données du mock pour l'activité du journal (`harness_activity`), les historiques locaux simulés
//! (`local_activity`, propre à inser) et la configuration d'OpenCode (`harness_opencode_settings`
//! et `_save`), avec les refus du vrai harness mot pour mot. Port de `harness/mockActivity.ts`. Pur.

use std::collections::{BTreeMap, HashSet};

use serde_json::Value;
use inser_core::local_activity::{Bucket, Counts};

use super::util::{Mulberry32, js_round, parse_url};
use crate::harness::client::{LocalActivity, LocalProvider, LocalSlot};
use crate::harness::contract::{
    DayActivity, OpenCodeCustomModel, OpenCodeSettingsUpdate, OpenCodeSettingsView, ProviderActivity, UsageSummary,
};

const DAY: i64 = 86_400_000;
const HOUR: i64 = 3_600_000;
const SLOT: i64 = 15 * 60_000;

/// Les fournisseurs du registre simulé, dans son ordre.
pub const ACTIVITY_PROVIDERS: [&str; 3] = ["chatgpt", "claude", "opencode"];

/// `harness_activity` tiré de l'usage simulé : chaque rapport d'une tranche vaut un tour commencé,
/// ses tokens comptent pour son jour local, le coût connu s'additionne, un modèle sans prix rend
/// le total partiel. Rien avant `since_ms`.
pub fn activity_from_usage(summary: &UsageSummary, since_ms: i64, utc_offset_minutes: i32) -> Vec<ProviderActivity> {
    let offset = utc_offset_minutes as i64 * 60_000;
    ACTIVITY_PROVIDERS
        .iter()
        .map(|provider| {
            let mut days: BTreeMap<i64, DayActivity> = BTreeMap::new();
            let mut hours = vec![0u64; 24];
            let mut cost: Option<f64> = None;
            let mut complete = true;
            let mut estimated = false;
            for b in &summary.buckets {
                if b.slot_start_ms < since_ms || b.provider.as_deref() != Some(provider) {
                    continue;
                }
                let local = b.slot_start_ms + offset;
                let day = local.div_euclid(DAY);
                let entry = days.entry(day).or_insert(DayActivity { day, turns: 0, tokens: 0 });
                entry.turns += b.reports;
                entry.tokens += b.input + b.cache_read + b.cache_write + b.cache_write_long + b.output;
                hours[local.div_euclid(HOUR).rem_euclid(24) as usize] += b.reports;
                estimated |= b.cost_estimated;
                match b.cost_usd {
                    None => complete = false,
                    Some(c) => cost = Some(cost.unwrap_or(0.0) + c),
                }
            }
            let tasks = summary.providers.iter().find(|p| p.provider.as_deref() == Some(provider)).map_or(0, |p| p.tasks);
            ProviderActivity {
                provider: provider.to_string(),
                tasks: if days.is_empty() { 0 } else { tasks },
                days: days.into_values().collect(),
                hours,
                cost_usd: cost.map(|c| js_round(c * 1e6) / 1e6),
                cost_complete: complete,
                cost_estimated: estimated,
            }
        })
        .collect()
}

/// Historiques locaux simulés : des sessions Codex et Claude Code lancées hors du harness, un jour
/// sur trois, le soir surtout. Des nombres seulement.
pub fn local_activity_fixture(since_ms: i64, until_ms: i64) -> LocalActivity {
    let mut providers = Vec::new();
    for (provider, salt) in [("chatgpt", 11i64), ("claude", 29)] {
        let mut slots: BTreeMap<i64, LocalSlot> = BTreeMap::new();
        let mut tasks = 0;
        let mut d = since_ms.div_euclid(DAY);
        while d * DAY <= until_ms {
            let mut rng = Mulberry32::new((d * 7919 + salt) as u32);
            d += 1;
            if rng.next_f64() > 0.34 {
                continue;
            }
            tasks += 1;
            let turns = 1 + rng.below(5);
            for _ in 0..turns {
                let start_ms = (d - 1) * DAY + (17 + rng.below(6) as i64) * HOUR + rng.below(4) as i64 * SLOT;
                if start_ms < since_ms || start_ms > until_ms {
                    continue;
                }
                let tokens = js_round(8_000.0 + rng.next_f64() * 60_000.0) as u64;
                let slot = slots.entry(start_ms).or_insert(LocalSlot { start_ms, turns: 0, tokens: 0 });
                slot.turns += 1;
                slot.tokens += tokens;
            }
        }
        if !slots.is_empty() {
            let buckets = slots.values().map(|s| {
                let counts = Counts { input: s.tokens / 2, output: s.tokens - s.tokens / 2, ..Counts::default() };
                if provider == "chatgpt" {
                    Bucket::codex_reference(s.start_ms, "gpt-6.3-astra", counts)
                } else {
                    Bucket { start_ms: s.start_ms, counts, reports: 1, ..Bucket::default() }
                }
            }).collect();
            providers.push(LocalProvider { provider: provider.into(), tasks, slots: slots.into_values().collect(), buckets });
        }
    }
    LocalActivity { providers, warnings: vec![] }
}

/// Le profil Bash simulé est indépendant du choix des historiques CLI.
pub fn bash_activity_fixture(since_ms: i64, until_ms: i64) -> LocalActivity {
    let start_ms = until_ms.div_euclid(SLOT).saturating_mul(SLOT);
    if start_ms < since_ms {
        return LocalActivity::default();
    }
    let counts = Counts { input: 24_000, cache_read: 8_000, output: 4_000, ..Counts::default() };
    let bucket = Bucket::codex_reference(start_ms, "gpt-6.3-astra", counts);
    LocalActivity {
        providers: vec![LocalProvider {
            provider: "chatgpt".into(),
            tasks: 1,
            slots: vec![LocalSlot { start_ms, tokens: bucket.tokens(), turns: 1 }],
            buckets: vec![bucket],
        }],
        warnings: vec![],
    }
}

// ---------- OpenCode natif ----------

/// Ce que le harness simulé garde : la configuration, et pour les secrets leur seule présence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenCodeRecord {
    pub enabled: bool,
    pub label: String,
    pub binary_path: String,
    pub server_url: String,
    pub password: bool,
    pub environment: Vec<String>,
    pub custom_models: Vec<OpenCodeCustomModel>,
}

pub fn default_open_code() -> OpenCodeRecord {
    OpenCodeRecord {
        enabled: false,
        label: "OpenCode".into(),
        binary_path: "opencode".into(),
        server_url: String::new(),
        password: false,
        environment: vec![],
        custom_models: vec![],
    }
}

pub fn open_code_view(r: &OpenCodeRecord) -> OpenCodeSettingsView {
    OpenCodeSettingsView {
        enabled: r.enabled,
        label: r.label.clone(),
        binary_path: r.binary_path.clone(),
        server_url: r.server_url.clone(),
        password_set: r.password,
        environment: r.environment.clone(),
        custom_models: r.custom_models.clone(),
    }
}

const UPDATE_FIELDS: [&str; 7] =
    ["enabled", "label", "binaryPath", "serverUrl", "serverPassword", "environment", "customModels"];

/// settings.rs `check_server_url` : HTTP(S), un hôte, ni identifiants, ni paramètres, ni ancre.
fn check_server_url(value: &str) -> Result<(), String> {
    let url = parse_url(value).ok_or("URL de serveur invalide")?;
    if !matches!(url.scheme.as_str(), "https" | "http")
        || url.hostname.is_empty()
        || !url.username.is_empty()
        || !url.password.is_empty()
        || !url.search.is_empty()
        || !url.hash.is_empty()
    {
        return Err("URL de serveur HTTP(S) attendue, sans identifiants ni paramètres".into());
    }
    Ok(())
}

fn valid_variable(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_') && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// settings.rs `validate`, mêmes refus, même ordre.
fn validate(update: &OpenCodeSettingsUpdate) -> Result<(), String> {
    if update.label.trim().is_empty()
        || update.label.chars().count() > 128
        || update.binary_path.trim().is_empty()
        || update.binary_path.contains(['\0', '\n', '\r'])
    {
        return Err("nom ou chemin du binaire OpenCode invalide".into());
    }
    if !update.server_url.trim().is_empty() {
        check_server_url(update.server_url.trim())?;
    }
    if update.environment.len() > 64 || update.custom_models.len() > 256 {
        return Err("trop de variables ou de modèles".into());
    }
    let mut names = HashSet::new();
    for v in &update.environment {
        if v.name.is_empty() || v.name.len() > 128 || !valid_variable(&v.name) || !names.insert(v.name.clone()) {
            return Err("nom de variable invalide ou dupliqué".into());
        }
    }
    let mut ids = HashSet::new();
    for m in &update.custom_models {
        if !m.id.contains('/')
            || m.id.chars().any(char::is_whitespace)
            || m.name.trim().is_empty()
            || m.id.chars().count() > 256
            || m.name.chars().count() > 256
            || !ids.insert(m.id.clone())
            || m.context == Some(0)
        {
            return Err("modèle personnalisé invalide ou dupliqué".into());
        }
    }
    Ok(())
}

/// `harness_opencode_settings_save` sur le harness simulé : paramètres (`{ update }`,
/// `deny_unknown_fields`), vérification, puis la nouvelle configuration. Les valeurs secrètes ne
/// sont pas gardées : seulement le fait qu'il y en a une.
pub fn save_open_code(old: &OpenCodeRecord, params: &Value) -> Result<OpenCodeRecord, String> {
    let empty = serde_json::Map::new();
    let call = params.as_object().unwrap_or(&empty);
    if let Some(extra) = call.keys().find(|k| *k != "update") {
        return Err(format!("paramètres invalides : unknown field `{extra}`, expected `update`"));
    }
    let Some(raw) = call.get("update").filter(|u| u.is_object()) else {
        return Err("paramètres invalides : missing field `update`".into());
    };
    if let Some(unknown) = raw.as_object().and_then(|o| o.keys().find(|k| !UPDATE_FIELDS.contains(&k.as_str()))) {
        return Err(format!("paramètres invalides : unknown field `{unknown}`"));
    }
    let update: OpenCodeSettingsUpdate =
        serde_json::from_value(raw.clone()).map_err(|e| format!("paramètres invalides : {e}"))?;
    validate(&update)?;
    let password = match &update.server_password {
        None => old.password,
        Some(p) => !p.is_empty(),
    };
    let mut environment = Vec::new();
    for v in &update.environment {
        if v.value.is_none() && !old.environment.contains(&v.name) {
            return Err("valeur manquante pour une nouvelle variable".into());
        }
        environment.push(v.name.clone());
    }
    Ok(OpenCodeRecord {
        enabled: update.enabled,
        label: update.label.trim().into(),
        binary_path: update.binary_path.trim().into(),
        server_url: update.server_url.trim().trim_end_matches('/').into(),
        password,
        environment,
        custom_models: update.custom_models.clone(),
    })
}
