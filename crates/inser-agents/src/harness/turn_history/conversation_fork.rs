//! Deux RPC du seul daemon Bash. Une conversation séparée partage toujours
//! le projet d’origine. Les vérifications du dossier ne donnent aucun droit d’écriture.
use super::*;

pub const FORK_CONVERSATION_METHOD: &str = "harness_fork_conversation";
pub const CONVERSATION_FORK_RECEIPT_METHOD: &str = "harness_conversation_fork_receipt";
pub const CONVERSATION_FORK_METHODS: [&str; 2] = [FORK_CONVERSATION_METHOD, CONVERSATION_FORK_RECEIPT_METHOD];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum SharedFiles {
    Shared,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ConversationFork {
    pub task_id: String,
    pub fork_id: String,
    pub anchor_turn: i64,
    pub expected_turn: i64,
    pub expected_revision: u64,
    pub expected_created: i64,
    pub expected_created_ms: i64,
    pub expected_folder_identity: String,
    pub response_digest: String,
    pub files: SharedFiles,
    pub idempotency_key: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ConversationForkReceipt {
    pub task_id: String,
    pub source: String,
    pub anchor_turn: i64,
    pub source_revision: u64,
    pub source_top: i64,
    pub source_created: i64,
    pub source_created_ms: i64,
    pub created: i64,
    pub created_ms: i64,
    pub repo: String,
    pub engine: String,
    pub account: String,
    pub conversation_history_revision: u64,
    pub files: SharedFiles,
    pub conversation: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub(crate) enum ConversationForkResult {
    Done(ConversationForkReceipt),
    Refused(TurnHistoryRefused),
    Retired,
    None,
}

impl HarnessClient {
    pub(crate) fn fork_conversation(&self, call: ConversationFork) -> HarnessFuture<ConversationForkResult> {
        if !is_task_id(&call.task_id) || !is_task_id(&call.fork_id) || call.task_id == call.fork_id
            || call.anchor_turn <= 0 || call.anchor_turn > call.expected_turn || call.expected_created <= 0
            || call.expected_created_ms <= 0 || call.expected_folder_identity.is_empty()
            || call.idempotency_key.is_empty() || call.idempotency_key.len() > 256
            || call.response_digest.len() != 64 || !call.response_digest.bytes().all(|b| b.is_ascii_hexdigit())
            || u32::try_from(call.expected_revision).is_err() || u32::try_from(call.expected_turn).is_err()
        {
            return unknown_session();
        }
        self.typed(FORK_CONVERSATION_METHOD, encode(&call))
    }

    pub(crate) fn conversation_fork_receipt(&self, source: &str, fork: &str, key: &str) -> HarnessFuture<ConversationForkResult> {
        if !is_task_id(source) || !is_task_id(fork) || source == fork || key.is_empty() || key.len() > 256 {
            return unknown_session();
        }
        self.typed(CONVERSATION_FORK_RECEIPT_METHOD, serde_json::json!({
            "taskId":source, "forkId":fork, "idempotencyKey":key,
        }))
    }
}
