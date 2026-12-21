//! Même décision de quota à la proposition, à la sortie de file et sur la
//! réponse du daemon qui va servir le tour. Un refus précède tout RPC de session.

use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Daemon, HarnessKind};
use crate::i18n::tr;

const QUOTA_EN: &str = "Nothing was sent. The selected account has reached its limit. Check its quota before resuming the queue.";
const QUOTA_FR: &str = "Rien n’a été envoyé. Le compte choisi a atteint sa limite. Vérifie son quota avant de reprendre la file.";
const ACCOUNT_EN: &str = "Nothing was sent. The selected account could not be verified. Check its connection and try again.";
const ACCOUNT_FR: &str = "Rien n’a été envoyé. Impossible de vérifier le compte choisi. Vérifie sa connexion puis réessaie.";

/// Le RPC de session n'est jamais lancé dans ce cas, même si la lecture du compte a expiré.
pub fn account_refusal() -> &'static str {
    tr(ACCOUNT_EN, ACCOUNT_FR)
}

pub fn is_account_refusal(error: &str) -> bool {
    matches!(error, ACCOUNT_EN | ACCOUNT_FR | QUOTA_EN | QUOTA_FR)
}

/// Destination qui a reçu l'accord de l'utilisateur. Ne transite pas dans le protocole.
#[derive(Clone)]
pub struct RelayAccount {
    pub kind: HarnessKind,
    pub engine: String,
    pub provider: String,
    pub account: Option<String>,
}

impl RelayAccount {
    pub fn matches(&self, method: &str, params: &Value) -> bool {
        matches!(method, "harness_send" | "harness_resume")
            && params.get("engine").and_then(Value::as_str) == Some(&self.engine)
            && params.get("account").and_then(Value::as_str) == self.account.as_deref()
            && params.get("instance").is_none_or(Value::is_null)
    }

    pub(super) fn check(&self, machine: &Daemon, params: &Value) -> Result<(), String> {
        let refused = || account_refusal().to_owned();
        // Bash sans sélecteur emprunte le login du CLI. Le compteur « default » se lit sans compte.
        let id = self.account.as_deref().unwrap_or(if self.kind == HarnessKind::Bash { "cli" } else { "default" });
        let mut query = serde_json::json!({ "provider": self.provider });
        if id != "default" {
            query["account"] = Value::from(id);
        }
        let reply = machine.call("harness_account", query).map_err(|_| refused())?;
        let view: Account = serde_json::from_value(reply).map_err(|_| refused())?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_| refused())?;
        let now = i64::try_from(now.as_millis()).map_err(|_| refused())?;
        let model = params.get("model").and_then(Value::as_str).filter(|_| self.provider == "claude");
        view.validate(&self.provider, id, model, now)
    }
}

/// Seuls les champs qui influencent la décision d'envoyer sont conservés.
#[derive(Deserialize)]
struct Account {
    provider: String,
    account: Option<String>,
    connected: bool,
    #[serde(default)]
    borrowed: bool,
    #[serde(default)]
    windows: Vec<UsageWindow>,
}

impl Account {
    fn validate(&self, provider: &str, id: &str, model: Option<&str>, now: i64) -> Result<(), String> {
        if self.provider != provider
            || !self.connected
            || self.account.as_deref().unwrap_or("default") != id
            || (id != "cli" && self.borrowed)
        {
            return Err(account_refusal().to_owned());
        }
        if self.windows.iter().any(|w| w.exhausted_for(model, now)) {
            return Err(tr(QUOTA_EN, QUOTA_FR).to_owned());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageWindow {
    pub id: String,
    /// Nom de la limite chez le fournisseur (`codex`, `five_hour`…).
    pub limit: String,
    #[serde(default)]
    pub minutes: Option<i64>,
    /// Pourcentage utilisé ; `None` une fois la fenêtre remise à zéro.
    #[serde(default)]
    pub used: Option<f64>,
    #[serde(default)]
    pub resets_at_ms: Option<i64>,
}

/// Fenêtres de Claude : `five_hour`, `seven_day`, et leurs variantes (`seven_day_opus`) →
/// (base, variante).
pub fn claude_limit(limit: &str) -> Option<(&str, Option<&str>)> {
    for base in ["five_hour", "seven_day"] {
        if let Some(rest) = limit.strip_prefix(base) {
            if rest.is_empty() {
                return Some((base, None));
            }
            if let Some(scope) = rest.strip_prefix('_').filter(|s| !s.is_empty()) {
                return Some((base, Some(scope)));
            }
        }
    }
    None
}

impl UsageWindow {
    /// Une limite de modèle ne bloque pas les autres modèles. Sans modèle connu,
    /// le relais attend une vérification par l'utilisateur.
    pub fn stops(limit: Option<&str>, model: Option<&str>) -> bool {
        match (limit.and_then(claude_limit).and_then(|(_, scope)| scope), model) {
            (Some(scope), Some(model)) => model.to_lowercase().contains(scope),
            _ => true,
        }
    }

    pub fn exhausted_for(&self, model: Option<&str>, now: i64) -> bool {
        self.used.is_some_and(|percent| percent >= 100.)
            && self.resets_at_ms.is_none_or(|at| at > now)
            && (matches!(self.limit.as_str(), "" | "codex") || claude_limit(&self.limit).is_some())
            && Self::stops(Some(&self.limit), model)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn fresh_quota_is_checked_for_the_chosen_model_and_time() {
        let read = |limit: &str| {
            serde_json::from_value::<Account>(json!({
                "provider": "claude", "connected": true, "account": "work",
                "windows": [{"id":"week", "limit":limit, "used":100.0,"resetsAtMs":1230}]
            }))
            .unwrap()
        };
        let quota = read("seven_day_opus");
        let err = quota.validate("claude", "work", Some("claude-opus-5"), 1229).unwrap_err();
        assert!(is_account_refusal(&err));
        assert!(err.contains("quota"));
        assert!(quota.validate("claude", "work", None, 1229).is_err());
        assert!(quota.validate("claude", "work", Some("sonnet"), 1229).is_ok());
        assert!(quota.validate("claude", "work", None, 1230).is_ok());
        assert!(read("five_hour").validate("claude", "work", Some("sonnet"), 1229).is_err());
        assert!(read("codex").validate("claude", "work", None, 1229).is_err());
        assert!(read("other_tool").validate("claude", "work", None, 1229).is_ok());
    }
}
