//! Les règles de l'organisation telles qu'un moteur les applique (`policyProtocol`), et son journal
//! d'audit (`auditProtocol`). Le moteur décide au départ de chaque tour ; inser montre et explique.
//! Le lecteur du fichier est [`inser_core::policy`].

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::client::{HarnessClient, HarnessFuture};
pub use inser_core::policy::{
    AuditState, AuditStatus, PolicyAudit, PolicyMode, PolicyNetwork, PolicyOff, PolicyProblem, PolicyRules, PolicyServer, PolicyState, PolicyView,
};

pub const POLICY_METHOD: &str = "harness_policy";
pub const AUDIT_METHOD: &str = "harness_audit";
/// Note une action d'Inser dans le journal, avant qu'elle ait lieu.
pub const AUDIT_NOTE_METHOD: &str = "harness_audit_note";

/// Les demandes dont le journal d'audit note l'auteur.
pub(super) const ACTED: &[&str] = &["harness_start", "harness_resume", "harness_send", "harness_send_fresh", "harness_answer"];

/// Qui a demandé une action, quand ce n'est pas la personne devant l'écran. Les planifications
/// partent du moteur, qui les note lui-même.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AuditActor {
    Device,
    Mcp,
}

/// Ce qu'Inser fait de lui-même, et que le moteur ne verrait pas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AuditNoteEvent {
    UpdateChecked,
    UpdateInstalled,
    AccessOpened,
    AccessClosed,
    AccessInvited,
    AccessRevoked,
    LinkShared,
    LogExported,
}

/// Une version et un nombre, jamais un nom ni un texte.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditNoteDetail {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lines: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditNote {
    pub event: AuditNoteEvent,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<AuditNoteDetail>,
}

/// Le plus de lignes d'une réponse.
pub const AUDIT_PAGE: usize = 500;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditQuery {
    /// Les lignes d'avant celle-ci ; absente, les dernières.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_seq: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

/// Une page, de la plus ancienne à la plus récente. Chaque ligne est le texte exact du fichier :
/// l'export doit la garder à l'octet près.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditPage {
    pub lines: Vec<String>,
    pub has_more: bool,
}

/// Une ligne, pour l'afficher.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditLine {
    pub seq: u64,
    pub ts_ms: u64,
    pub machine: String,
    pub user: String,
    pub actor: String,
    pub event: String,
    pub session: Option<String>,
    pub turn: Option<u64>,
    pub project: Option<String>,
    pub detail: Map<String, Value>,
    pub policy: String,
    pub prev: String,
    pub hash: String,
}

/// La dernière ligne d'un export : une fin retirée se voit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditExportEnd {
    pub export: u32,
    pub lines: u64,
    pub first_seq: u64,
    pub last_seq: u64,
    pub head: String,
}

impl HarnessClient {
    /// Servi par le harness des sessions, Bash compris : chacun applique les siennes.
    pub fn policy(&self) -> HarnessFuture<PolicyView> {
        self.typed("harness_policy", Value::Null)
    }
    pub fn note_audit(&self, note: AuditNote) -> HarnessFuture<()> {
        self.unit("harness_audit_note", serde_json::to_value(note).unwrap_or_default())
    }
    pub fn audit(&self, query: AuditQuery) -> HarnessFuture<AuditPage> {
        self.typed("harness_audit", serde_json::to_value(query).unwrap_or_default())
    }
}
