//! US37 · Les serveurs MCP d'une tâche ouverte (Kernel 0.6.1) : `harness_mcp_statuses`
//! (`{taskId}`), `harness_mcp_connect` et `harness_mcp_disconnect` (`{taskId, name}`).
//!
//! Le statut d'une tâche ne dit rien du réglage global (`harness_mcp_enable`) ni des outils :
//! aucune liste d'outils ne se déduit d'ici. Un identifiant de tâche ou un nom hors forme ne part
//! pas. Une raison rendue par l'hôte est réduite à une ligne, ses secrets apparents masqués, avant
//! d'atteindre la vue, un journal ou un test.

use std::sync::OnceLock;

use futures::FutureExt;
use inser_core::i18n::tr;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{HarnessClient, HarnessFuture, encode, is_task_id};

/// `harness_mcp_connect`, `harness_mcp_disconnect` : un serveur d'une tâche ouverte.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct McpTaskServer {
    pub task_id: String,
    /// Le nom configuré, ou l'identifiant de gestion rendu pour cette tâche.
    pub name: String,
}

/// `harness_mcp_statuses` : les serveurs d'une tâche ouverte.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct McpTaskServers {
    pub task_id: String,
}

/// Où en est un serveur pour une tâche. Un état inconnu d'un hôte plus récent n'est jamais lu
/// comme connecté : il reste [`McpStatus::Unknown`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum McpStatus {
    Connected,
    Pending,
    Disabled,
    Failed {
        #[serde(default)]
        error: String,
    },
    NeedsAuth {
        #[serde(default)]
        error: String,
    },
    #[serde(other)]
    Unknown,
}

/// Les cinq sortes que la vue distingue, plus l'inconnu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum McpStatusKind {
    Connected,
    Pending,
    Disabled,
    Failed,
    NeedsAuth,
    Unknown,
}

impl McpStatus {
    pub fn kind(&self) -> McpStatusKind {
        match self {
            Self::Connected => McpStatusKind::Connected,
            Self::Pending => McpStatusKind::Pending,
            Self::Disabled => McpStatusKind::Disabled,
            Self::Failed { .. } => McpStatusKind::Failed,
            Self::NeedsAuth { .. } => McpStatusKind::NeedsAuth,
            Self::Unknown => McpStatusKind::Unknown,
        }
    }

    /// La raison de l'hôte, déjà expurgée.
    pub fn reason(&self) -> Option<&str> {
        match self {
            Self::Failed { error } | Self::NeedsAuth { error } if !error.is_empty() => Some(error),
            _ => None,
        }
    }

    fn redacted(self) -> Self {
        match self {
            Self::Failed { error } => Self::Failed { error: safe_reason(&error) },
            Self::NeedsAuth { error } => Self::NeedsAuth { error: safe_reason(&error) },
            other => other,
        }
    }
}

/// Un serveur d'une tâche (`harness_mcp_statuses`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerStatus {
    /// Identifiant de gestion stable, partagé avec la ligne des réglages et le journal.
    pub id: String,
    /// Nom affiché, masqué par l'hôte si nécessaire.
    pub name: String,
    pub status: McpStatus,
}

/// Réponse de `harness_mcp_connect` ou `_disconnect`. Sa forme n'est pas fixée par l'extrait du
/// contrat : un statut lisible est gardé, sinon seule la prise en compte est sûre, et l'état réel
/// se relit par `harness_mcp_statuses`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpTaskAck {
    pub status: Option<McpStatus>,
}

impl McpTaskAck {
    fn read(value: Value) -> Self {
        let status = match &value {
            Value::Object(map) => match map.get("status") {
                Some(Value::Object(_)) => serde_json::from_value::<McpServerStatus>(value.clone()).ok().map(|s| s.status),
                Some(Value::String(_)) => serde_json::from_value::<McpStatus>(value.clone()).ok(),
                _ => None,
            },
            _ => None,
        };
        Self { status: status.map(McpStatus::redacted) }
    }
}

/// Un nom de serveur acceptable pour un appel : non vide, sans caractère de contrôle, borné.
pub const MCP_NAME_MAX: usize = 128;

pub fn mcp_name_valid(name: &str) -> bool {
    let name = name.trim();
    !name.is_empty() && name.len() <= MCP_NAME_MAX && !name.chars().any(char::is_control)
}

/// La raison d'un refus ou d'un échec : une ligne, 240 caractères au plus, sans identifiant
/// d'URL, paramètre de requête, jeton porteur ni valeur `clé=…` d'apparence secrète.
pub fn safe_reason(text: &str) -> String {
    static USERINFO: OnceLock<Regex> = OnceLock::new();
    static QUERY: OnceLock<Regex> = OnceLock::new();
    static BEARER: OnceLock<Regex> = OnceLock::new();
    static PAIR: OnceLock<Regex> = OnceLock::new();
    static LONG: OnceLock<Regex> = OnceLock::new();
    let line = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or_default();
    let line = USERINFO.get_or_init(|| Regex::new(r"(?i)\b([a-z][a-z0-9+.-]*://)[^/\s@]+@").expect("motif")).replace_all(line, "${1}***@");
    let line = QUERY.get_or_init(|| Regex::new(r"(https?://[^\s?#]+)\?[^\s#]*").expect("motif")).replace_all(&line, "${1}?***");
    let line = BEARER.get_or_init(|| Regex::new(r"(?i)\b(bearer|basic|token)\s+[^\s,;]+").expect("motif")).replace_all(&line, "${1} ***");
    let line = PAIR
        .get_or_init(|| Regex::new(r"(?i)\b([a-z0-9_-]*(?:token|secret|password|passwd|api[_-]?key|auth|cookie|session)[a-z0-9_-]*)\s*[=:]\s*[^\s,;]+").expect("motif"))
        .replace_all(&line, "${1}=***");
    // Une suite de 32 caractères ou plus sans espace ressemble à une clé.
    let line = LONG.get_or_init(|| Regex::new(r"[A-Za-z0-9_\-]{32,}").expect("motif")).replace_all(&line, "***");
    let mut out: String = line.chars().take(240).collect();
    if line.chars().count() > 240 {
        out.push('…');
    }
    out
}

fn refused<T: Send + 'static>(reason: &'static str) -> HarnessFuture<T> {
    futures::future::ready(Err(reason.to_string())).boxed()
}

impl HarnessClient {
    /// `harness_mcp_statuses` : les serveurs de la tâche ouverte `task_id`, tels que l'hôte les
    /// rend. Un identifiant hors forme ne part pas.
    pub fn mcp_statuses(&self, task_id: &str) -> HarnessFuture<Vec<McpServerStatus>> {
        if !is_task_id(task_id) {
            return refused(tr("Unknown session.", "Session inconnue."));
        }
        self.typed::<Vec<McpServerStatus>>("harness_mcp_statuses", encode(&McpTaskServers { task_id: task_id.into() }))
            .map(|r| {
                r.map(|servers| servers.into_iter().map(|s| McpServerStatus { status: s.status.redacted(), ..s }).collect())
                    .map_err(|e| safe_reason(&e))
            })
            .boxed()
    }

    /// `harness_mcp_connect` : ce serveur pour cette tâche seulement. Jamais le réglage global.
    pub fn mcp_connect(&self, task_id: &str, name: &str) -> HarnessFuture<McpTaskAck> {
        self.mcp_task_action("harness_mcp_connect", task_id, name)
    }

    /// `harness_mcp_disconnect` : ce serveur pour cette tâche seulement. Jamais le réglage global.
    pub fn mcp_disconnect(&self, task_id: &str, name: &str) -> HarnessFuture<McpTaskAck> {
        self.mcp_task_action("harness_mcp_disconnect", task_id, name)
    }

    fn mcp_task_action(&self, method: &'static str, task_id: &str, name: &str) -> HarnessFuture<McpTaskAck> {
        if !is_task_id(task_id) {
            return refused(tr("Unknown session.", "Session inconnue."));
        }
        if !mcp_name_valid(name) {
            return refused(tr("Unknown MCP server.", "Serveur MCP inconnu."));
        }
        let call = McpTaskServer { task_id: task_id.into(), name: name.trim().into() };
        self.call(method, encode(&call))
            .map(|r| r.map_err(super::super::bash::explain).map(McpTaskAck::read).map_err(|e| safe_reason(&e)))
            .boxed()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;

    use super::*;
    use crate::harness::mock::{MockHarness, MockOptions};

    const TASK: &str = "desk-1795940000000-aaaaaa";

    /// SC-037 : les cinq états se lisent et restent distincts ; un état d'un hôte plus récent
    /// n'est jamais « connecté ».
    #[test]
    fn cinq_etats_distincts_et_inconnu_prudent() {
        let read = |v: Value| serde_json::from_value::<McpStatus>(v).unwrap();
        let all = [
            read(json!({"status":"connected"})),
            read(json!({"status":"pending"})),
            read(json!({"status":"disabled"})),
            read(json!({"status":"failed","error":"Le serveur a quitté."})),
            read(json!({"status":"needs_auth","error":"Autorisation requise."})),
        ];
        let kinds: std::collections::BTreeSet<_> = all.iter().map(McpStatus::kind).collect();
        assert_eq!(kinds.len(), 5);
        assert!(!kinds.contains(&McpStatusKind::Unknown));
        assert_eq!(all[3].reason(), Some("Le serveur a quitté."));
        assert_eq!(read(json!({"status":"sleeping"})).kind(), McpStatusKind::Unknown);
        assert_eq!(read(json!({"status":"failed"})), McpStatus::Failed { error: String::new() });
        assert_eq!(read(json!({"status":"failed"})).reason(), None);
        assert!(serde_json::from_value::<McpStatus>(json!({})).is_err());
    }

    /// Les appels portent exactement `{taskId}` et `{taskId, name}`.
    #[test]
    fn formes_des_appels() {
        let mock = MockHarness::new(MockOptions::instant());
        let client = HarnessClient::new(mock.clone());
        for method in ["harness_mcp_statuses", "harness_mcp_connect", "harness_mcp_disconnect"] {
            mock.set_override(method, Some(Arc::new(|_, _| Box::pin(async { Ok(Value::Null) }))));
        }
        mock.set_override("harness_mcp_statuses", Some(Arc::new(|_, _| Box::pin(async { Ok(json!([])) }))));
        assert_eq!(MockHarness::block_on(client.mcp_statuses(TASK)).unwrap(), vec![]);
        assert_eq!(MockHarness::block_on(client.mcp_connect(TASK, " docs ")).unwrap(), McpTaskAck { status: None });
        assert_eq!(MockHarness::block_on(client.mcp_disconnect(TASK, "docs")).unwrap(), McpTaskAck { status: None });
        assert_eq!(mock.calls_to("harness_mcp_statuses"), [json!({"taskId": TASK})]);
        assert_eq!(mock.calls_to("harness_mcp_connect"), [json!({"taskId": TASK, "name": "docs"})]);
        assert_eq!(mock.calls_to("harness_mcp_disconnect"), [json!({"taskId": TASK, "name": "docs"})]);
    }

    /// Refus sans appel : tâche hors forme, nom vide, nom trop long ou avec contrôle.
    #[test]
    fn refus_sans_appel() {
        let mock = MockHarness::new(MockOptions::instant());
        let client = HarnessClient::new(mock.clone());
        assert!(MockHarness::block_on(client.mcp_statuses("pas-une-tache")).is_err());
        for (task, name) in [("desk-ab", "docs"), (TASK, " "), (TASK, "a\nb"), (TASK, &"x".repeat(MCP_NAME_MAX + 1))] {
            assert!(MockHarness::block_on(client.mcp_connect(task, name)).is_err(), "{task} {name}");
            assert!(MockHarness::block_on(client.mcp_disconnect(task, name)).is_err(), "{task} {name}");
        }
        assert!(mock.calls_to("harness_mcp_statuses").is_empty());
        assert!(mock.calls_to("harness_mcp_connect").is_empty());
        assert!(mock.calls_to("harness_mcp_disconnect").is_empty());
    }

    /// Une réponse d'action lisible garde son statut ; sinon seule la prise en compte compte.
    #[test]
    fn accuse_de_reception() {
        assert_eq!(McpTaskAck::read(json!({"status":"pending"})).status, Some(McpStatus::Pending));
        let full = json!({"id":"m1","name":"docs","status":{"status":"needs_auth","error":"token=abc123 refusé"}});
        assert_eq!(McpTaskAck::read(full).status, Some(McpStatus::NeedsAuth { error: "token=*** refusé".into() }));
        assert_eq!(McpTaskAck::read(json!(true)).status, None);
        assert_eq!(McpTaskAck::read(json!({"status":42})).status, None);
    }

    /// Aucun détail sensible : identifiants d'URL, requête, jetons, clés longues, lignes suivantes.
    #[test]
    fn raisons_expurgees() {
        let raw = "connexion https://kev:pw@h.example/mcp?key=s3cr3t refusée, Bearer ghp_abcdef, api_key=zzz\nstack trace";
        let out = safe_reason(raw);
        assert_eq!(out, "connexion https://***@h.example/mcp?*** refusée, Bearer ***, api_key=***");
        assert_eq!(safe_reason(&"a".repeat(40)), "***");
        assert!(safe_reason(&"mot ".repeat(100)).ends_with('…'));
        // Le statut lu de l'hôte passe par le même filtre.
        let mock = MockHarness::new(MockOptions::instant());
        let client = HarnessClient::new(mock.clone());
        mock.set_override(
            "harness_mcp_statuses",
            Some(Arc::new(|_, _| Box::pin(async { Ok(json!([{"id":"m1","name":"docs","status":{"status":"failed","error":"Authorization: Bearer abc"}}])) }))),
        );
        let read = MockHarness::block_on(client.mcp_statuses(TASK)).unwrap();
        let reason = read[0].status.reason().unwrap();
        assert!(reason.starts_with("Authorization") && reason.contains("***") && !reason.contains("abc"), "{reason}");
    }
}
