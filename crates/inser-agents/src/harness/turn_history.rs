//! Revenir à un message : annuler ou rétablir un tour nommé (`turnHistoryProtocol: 1`), partir
//! d'un message dans une nouvelle session (`variantForkProtocol: 1`), et ce qu'une suppression
//! laisse sur le disque (`keptCopy`, `keptCopiesProtocol: 1`). Voir `docs/annuler-un-tour.md`.
//!
//! Ces types suivent le contrat d'Orcharness (`rpc/src/turn_history.rs`, `variant_fork.rs`,
//! `kept_copies.rs`). Un refus est une réponse (`status: "refused"`) : rien n'a été fait. Une erreur
//! peut arriver après l'effet : le reçu se relit avec la même clé, jamais un second appel avec une
//! autre.

use futures::FutureExt;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{HarnessClient, HarnessFuture, encode, is_task_id};
use inser_core::i18n::tr;

#[path = "turn_history/conversation_fork.rs"]
mod conversation_fork;
pub(crate) use conversation_fork::*;

pub const UNDO_METHOD: &str = "harness_undo_turn";
pub const REDO_METHOD: &str = "harness_redo_turn";
pub const HISTORY_METHOD: &str = "harness_turn_history";
pub const CONVERSATION_HISTORY_METHOD: &str = "harness_conversation_history";
pub const UNDO_CONVERSATION_METHOD: &str = "harness_undo_conversation_turn";
pub const REDO_CONVERSATION_METHOD: &str = "harness_redo_conversation_turn";
pub const CONVERSATION_METHODS: [&str; 3] = [CONVERSATION_HISTORY_METHOD, UNDO_CONVERSATION_METHOD, REDO_CONVERSATION_METHOD];
pub const TURN_ATTACHMENTS_METHOD: &str = "harness_turn_attachments";
pub const FORK_METHOD: &str = "harness_fork_task";
pub const FORK_RECEIPT_METHOD: &str = "harness_fork_receipt";

/// Le service persistant a refusé la réponse complète, avant tout envoi des pièces.
pub fn turn_attachments_too_large(error: &str) -> bool {
    serde_json::from_str::<Value>(error).is_ok_and(|e| e["code"] == inser_core::harness::service::TURN_ATTACHMENTS_TOO_LARGE)
}

/// Le Kernel ne reçoit jamais de chemin à ouvrir.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnAttachmentsCall {
    pub task_id: String,
    pub turn: u32,
}

/// Les octets restent hors du journal et du reçu de l’annulation.
#[derive(Deserialize)]
pub struct TurnAttachment {
    pub name: String,
    pub size: u32,
    pub base64: String,
}

/// Le sens de l'édition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TurnHistoryAction {
    Undo,
    Redo,
}

/// Ce que deviennent les fichiers. Toujours envoyé : absent, l'hôte choisirait.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TurnFiles {
    Keep,
    Restore,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TurnFilesEffect {
    Kept,
    Restored,
}

/// `harness_undo_turn` et `harness_redo_turn` sur le tour que l'utilisateur a vu.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NamedTurnEdit {
    pub task_id: String,
    pub expected_turn: i64,
    pub files: TurnFiles,
    pub idempotency_key: String,
}

/// Ce qu'une édition a fait, relu tel quel sous la même clé.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnHistoryReceipt {
    /// La révision après l’édition de la conversation Bash. Le Kernel n’en a pas.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
    pub action: TurnHistoryAction,
    pub turn: i64,
    pub prompt: String,
    /// Les tours de la conversation juste après, dans l'ordre.
    pub turns: Vec<i64>,
    pub files: TurnFilesEffect,
    pub changed_files: Vec<String>,
    /// Chemins laissés tels quels : changés à la main pendant un arrêt de l'hôte.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_restored: Option<Vec<String>>,
}

/// Les motifs d'un refus. Un motif plus récent qu'Inser se lit [`Self::Other`] : la phrase de
/// l'hôte est alors montrée.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnHistoryRefusal {
    TurnRunning,
    TopChanged,
    RedoExpired,
    FilesChanged,
    FilesProtected,
    CheckpointMissing,
    EngineNotStopped,
    Busy,
    #[serde(other)]
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnHistoryRefused {
    pub code: TurnHistoryRefusal,
    pub reason: String,
    pub top: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paths: Option<Vec<String>>,
}

/// La réponse à une édition.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "status", rename_all = "lowercase")]
pub enum TurnHistoryResult {
    Done(TurnHistoryReceipt),
    Refused(TurnHistoryRefused),
}

/// `harness_turn_history` : où en est l'historique, et le reçu d'une clé.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnHistoryRead {
    pub task_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<String>,
    /// Lit aussi le dossier : ce que `restore` ferait à chaque fichier.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub preview: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnRef {
    pub turn: i64,
    pub prompt: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnHistoryView {
    /// La révision que les envois et éditions de cette conversation devront présenter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
    pub busy: bool,
    pub turns: Vec<i64>,
    pub undo: Option<TurnRef>,
    pub redo: Option<TurnRef>,
    pub files: Vec<TurnFiles>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt: Option<TurnHistoryLookup>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<TurnHistoryPreview>,
}

/// Ce que l'édition ferait aux fichiers tels qu'ils sont. L'hôte revérifie au moment de l'effet.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnHistoryPreview {
    pub undo: Option<RestorePreview>,
    pub redo: Option<RestorePreview>,
    pub untracked: Vec<String>,
    pub more_untracked: usize,
    pub no_variant: Option<VariantRefused>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RestorePreview {
    pub files: Vec<RestoredFile>,
    pub more_files: usize,
    pub refused: Option<TurnHistoryRefused>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoredFile {
    pub path: String,
    pub effect: RestoredEffect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RestoredEffect {
    Created,
    Rewritten,
    Removed,
}

/// Ce qu'est devenue l'édition d'une clé.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "status", rename_all = "lowercase")]
pub enum TurnHistoryLookup {
    Done(TurnHistoryReceipt),
    /// Commencée, sa fin n'est pas au journal : le même appel, avec la même clé, la règle.
    Pending,
    /// Aucune édition n'a cette clé.
    None,
}

/// Les fichiers d'une session partie d'un message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum VariantFiles {
    Keep,
    FromPoint,
}

/// `harness_fork_task` pour une variante : la source n'est que lue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NamedFork {
    pub task_id: String,
    pub fork_id: String,
    pub variant_id: String,
    /// Le dernier tour gardé : celui d'avant le message choisi, 0 avant le premier.
    pub anchor_turn: i64,
    pub files: VariantFiles,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub untracked: Option<Vec<String>>,
}

/// La variante : une session fermée jusqu'à son premier message.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VariantReceipt {
    pub task_id: String,
    pub source: String,
    pub anchor_turn: i64,
    pub left_out: Vec<String>,
    pub repo: String,
    pub worktree: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VariantRefusal {
    TurnRunning,
    AnchorUnknown,
    NoRepository,
    NoCommit,
    CheckpointMissing,
    SourceMissing,
    UntrackedChanged,
    TaskExists,
    VariantDeleted,
    Busy,
    #[serde(other)]
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VariantRefused {
    pub code: VariantRefusal,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "status", rename_all = "lowercase")]
pub enum VariantForkResult {
    Done(VariantReceipt),
    Refused(VariantRefused),
}

/// `harness_fork_receipt`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VariantReceiptCall {
    pub task_id: String,
    pub variant_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "status", rename_all = "lowercase")]
pub enum VariantLookup {
    Done(VariantReceipt),
    Pending,
    Deleted,
    None,
}

/// Pourquoi une copie reste. Un motif inconnu se lit [`Self::Unknown`], comme un motif absent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeptCopyCode {
    Files,
    Commits,
    Locked,
    Operation,
    Shared,
    Detached,
    RepositoryGone,
    #[default]
    #[serde(other)]
    Unknown,
}

/// À qui était la copie. Seul Bash le dit ; celle que nomme le Kernel est celle de la session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeptCopyKind {
    /// Une copie d'un sous-agent, supprimée avec `discardCopies`.
    Agent,
    /// Le worktree de la session, avec le travail de l'utilisateur : `discardWorktree`.
    #[default]
    #[serde(other)]
    Session,
}

/// Une copie qu'une session supprimée laisse sur le disque.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeptCopy {
    #[serde(default)]
    pub kind: KeptCopyKind,
    pub path: String,
    #[serde(default)]
    pub code: KeptCopyCode,
    /// La phrase de l'hôte, en anglais : montrée quand le motif est inconnu.
    pub reason: String,
    #[serde(default)]
    pub files: Vec<String>,
}

/// `harness_delete`. Les deux abandons ne partent qu'à un hôte qui annonce `keptCopiesProtocol` :
/// un autre les ignorerait sans rien dire.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteSession {
    pub task_id: String,
    /// L'utilisateur abandonne les copies des sous-agents.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub discard_copies: bool,
    /// L'utilisateur abandonne le worktree de la session.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub discard_worktree: bool,
}

impl From<super::TaskCall> for DeleteSession {
    fn from(call: super::TaskCall) -> Self {
        Self { task_id: call.task_id, ..Self::default() }
    }
}

/// Les copies que nomme la réponse de `harness_delete` : `keptCopies` en entier, sinon
/// `keptCopy` seule, sinon aucune (`null`, la réponse de toujours). Une réponse illisible ne
/// change rien à la suppression, qui a eu lieu : elle ne nomme aucune copie.
pub fn kept_copies(answer: &Value) -> Vec<KeptCopy> {
    let read = |value: &Value| serde_json::from_value::<KeptCopy>(value.clone()).ok().filter(|copy| !copy.path.is_empty());
    match answer.get("keptCopies").and_then(Value::as_array) {
        Some(all) => all.iter().filter_map(read).collect(),
        None => answer.get("keptCopy").and_then(read).into_iter().collect(),
    }
}

pub(crate) const KEPT_COPIES_METHOD: &str = "harness_kept_copies";

/// Le relevé de Bash ne donne pas une nouvelle autorisation de suppression.
/// On n'en retient que les lignes du projet actif, sans ouvrir les chemins reçus.
fn copies_in_project(answer: Value, project: &str) -> Result<Vec<KeptCopy>, String> {
    let invalid = || tr("Unreadable kept-copy list.", "Liste des copies conservées illisible.").to_owned();
    let mut copies = Vec::new();
    let Value::Array(rows) = answer else { return Err(invalid()) };
    for row in rows {
        let root = row["project"].as_str().filter(|s| !s.is_empty()).ok_or_else(invalid)?;
        if root != project {
            continue;
        }
        let session = row["taskId"].as_str().filter(|s| !s.is_empty()).ok_or_else(invalid)?;
        if !super::desktop_task(session) {
            continue;
        }
        if !matches!(row["kind"].as_str(), Some("agent" | "session")) || row["deletedAtMs"].as_u64().is_none() {
            return Err(invalid());
        }
        let copy: KeptCopy = serde_json::from_value(row).map_err(|_| invalid())?;
        if !std::path::Path::new(&copy.path).is_absolute() || copy.path.chars().any(char::is_control) {
            return Err(invalid());
        }
        copies.push(copy);
    }
    Ok(copies)
}

impl HarnessClient {
    pub(crate) fn kept_in_project(&self, project: String) -> HarnessFuture<Vec<KeptCopy>> {
        self.call(KEPT_COPIES_METHOD, serde_json::json!({}))
            .map(move |answer| answer.map_err(super::super::bash::explain).and_then(|v| copies_in_project(v, &project)))
            .boxed()
    }
}

/// Une clé neuve, jamais réutilisée pour une autre demande.
pub fn fresh_key(kind: &str) -> String {
    format!("{kind}-{:032x}", rand::random::<u128>())
}

fn unknown_session<T: Send + 'static>() -> HarnessFuture<T> {
    futures::future::ready(Err(tr("Unknown session.", "Session inconnue.").to_string())).boxed()
}

impl HarnessClient {
    /// Édition Bash limitée au fil. Le numéro du tour seul ne distingue pas un tour
    /// rétabli entre l’ouverture du panneau et la confirmation.
    pub fn edit_conversation_turn(
        &self, action: TurnHistoryAction, call: NamedTurnEdit, revision: u64, return_attachments: bool,
    ) -> HarnessFuture<TurnHistoryResult> {
        if !is_task_id(&call.task_id) {
            return unknown_session();
        }
        if call.files != TurnFiles::Keep || call.expected_turn <= 0 || u32::try_from(call.expected_turn).is_err()
            || u32::try_from(revision).is_err() || call.idempotency_key.trim().is_empty() || call.idempotency_key.len() > 256
        {
            return futures::future::ready(Err(tr(
                "Bash can only change a named message and keep the files. Read the thread again.",
                "Bash peut seulement modifier un message précis en gardant les fichiers. Relis le fil.",
            ).to_owned())).boxed();
        }
        let method = match action {
            TurnHistoryAction::Undo => UNDO_CONVERSATION_METHOD,
            TurnHistoryAction::Redo => REDO_CONVERSATION_METHOD,
        };
        let mut args = encode(&call);
        args["expectedRevision"] = revision.into();
        // Les anciens daemons n'acceptent aucun champ supplémentaire.
        if return_attachments {
            args["returnAttachments"] = true.into();
        }
        self.typed::<TurnHistoryResult>(method, args).map(move |answer| {
            let result = answer?;
            if let TurnHistoryResult::Done(receipt) = &result
                && (receipt.action != action || receipt.turn != call.expected_turn
                    || receipt.revision != Some(revision + 1) || !conversation_receipt(receipt))
            {
                return Err(invalid_conversation());
            }
            Ok(result)
        }).boxed()
    }

    /// L’historique de Bash n’offre ni aperçu de fichiers ni création de copie.
    pub fn conversation_history(&self, call: TurnHistoryRead) -> HarnessFuture<TurnHistoryView> {
        if !is_task_id(&call.task_id) {
            return unknown_session();
        }
        let lookup = call.idempotency_key.is_some();
        self.typed::<TurnHistoryView>(CONVERSATION_HISTORY_METHOD, encode(&call)).map(move |answer| {
            let view = answer?;
            // Une édition reste au journal même si un autre tour ou un ancien
            // daemon a retiré le droit d’éditer et la projection de la révision.
            let receipt_only = view.files.is_empty();
            if receipt_only && !(lookup && view.undo.is_none() && view.redo.is_none()
                && matches!(view.receipt, Some(TurnHistoryLookup::Done(_) | TurnHistoryLookup::None)))
            {
                return Err(tr(
                    "This Bash session cannot undo or restore messages.",
                    "Cette session Bash ne permet pas d’annuler ou de rétablir les messages.",
                ).to_owned());
            }
            if (!receipt_only && view.files != [TurnFiles::Keep]) || view.preview.is_some()
                || view.revision.is_none_or(|revision| u32::try_from(revision).is_err())
                || matches!(&view.receipt, Some(TurnHistoryLookup::Done(receipt))
                    if !conversation_receipt(receipt) || (!receipt_only && receipt.revision > view.revision))
            {
                return Err(invalid_conversation());
            }
            Ok(view)
        }).boxed()
    }

    /// `harness_undo_turn` ou `harness_redo_turn` sur un tour nommé. À n'envoyer qu'à un hôte qui
    /// annonce `turnHistoryProtocol`.
    pub fn edit_named_turn(&self, action: TurnHistoryAction, call: NamedTurnEdit) -> HarnessFuture<TurnHistoryResult> {
        if !is_task_id(&call.task_id) {
            return unknown_session();
        }
        let method = match action {
            TurnHistoryAction::Undo => UNDO_METHOD,
            TurnHistoryAction::Redo => REDO_METHOD,
        };
        self.typed(method, encode(&call))
    }

    /// `harness_turn_history` : une lecture.
    pub fn turn_history(&self, call: TurnHistoryRead) -> HarnessFuture<TurnHistoryView> {
        if !is_task_id(&call.task_id) {
            return unknown_session();
        }
        self.typed(HISTORY_METHOD, encode(&call))
    }

    /// Pièces jointes du tour, en une seule réponse après contrôle des empreintes.
    pub fn turn_attachments(&self, call: TurnAttachmentsCall) -> HarnessFuture<Vec<TurnAttachment>> {
        if !is_task_id(&call.task_id) || call.turn == 0 {
            return unknown_session();
        }
        self.typed(TURN_ATTACHMENTS_METHOD, encode(&call))
    }

    /// `harness_fork_task` avec `variantId`. À n'envoyer qu'à un hôte qui annonce
    /// `variantForkProtocol`.
    pub fn fork_variant(&self, call: NamedFork) -> HarnessFuture<VariantForkResult> {
        if !is_task_id(&call.task_id) || !is_task_id(&call.fork_id) {
            return unknown_session();
        }
        self.typed(FORK_METHOD, encode(&call))
    }

    /// `harness_fork_receipt` : une lecture.
    pub fn fork_receipt(&self, call: VariantReceiptCall) -> HarnessFuture<VariantLookup> {
        if !is_task_id(&call.task_id) {
            return unknown_session();
        }
        self.typed(FORK_RECEIPT_METHOD, encode(&call))
    }
}

fn conversation_receipt(receipt: &TurnHistoryReceipt) -> bool {
    receipt.files == TurnFilesEffect::Kept && receipt.changed_files.is_empty()
        && receipt.not_restored.as_ref().is_none_or(Vec::is_empty)
        && receipt.revision.is_some_and(|n| n > 0 && u32::try_from(n).is_ok())
}

fn invalid_conversation() -> String {
    tr("Bash did not confirm the requested history. Read the thread again.",
       "Bash n’a pas confirmé l’historique demandé. Relis le fil.").to_owned()
}

#[cfg(test)]
mod tests {
    use crate::harness::mock::{MockHarness, MockOptions};
    use super::*;
    use serde_json::json;
    use std::sync::Arc;

    #[test]
    fn seul_le_code_du_service_signale_un_lot_trop_lourd() {
        assert!(turn_attachments_too_large(r#"{"code":"turn_attachments_too_large","message":"too large"}"#));
        assert!(!turn_attachments_too_large(r#"{"message":"turn_attachments_too_large"}"#));
        assert!(!turn_attachments_too_large("turn_attachments_too_large"));
    }

    #[test]
    fn les_fichiers_partent_toujours_et_la_cle_aussi() {
        let mock = MockHarness::new(MockOptions::instant());
        let client = HarnessClient::new(mock.clone());
        mock.set_override(UNDO_METHOD, Some(Arc::new(|_, _| Box::pin(async {
            Ok(json!({"status": "refused", "code": "files_changed", "reason": "r", "top": 3, "paths": ["a.txt"]}))
        }))));
        let call = |files| NamedTurnEdit { task_id: "desk-abc".into(), expected_turn: 3, files, idempotency_key: "k".into() };
        let refused = MockHarness::block_on(client.edit_named_turn(TurnHistoryAction::Undo, call(TurnFiles::Restore))).unwrap();
        let TurnHistoryResult::Refused(refused) = refused else { panic!("{refused:?}") };
        assert_eq!((refused.code, refused.paths), (TurnHistoryRefusal::FilesChanged, Some(vec!["a.txt".into()])));
        MockHarness::block_on(client.edit_named_turn(TurnHistoryAction::Undo, call(TurnFiles::Keep))).unwrap();
        assert_eq!(mock.calls_to(UNDO_METHOD), [
            json!({"taskId": "desk-abc", "expectedTurn": 3, "files": "restore", "idempotencyKey": "k"}),
            json!({"taskId": "desk-abc", "expectedTurn": 3, "files": "keep", "idempotencyKey": "k"}),
        ]);
        let bad = NamedTurnEdit { task_id: "../x".into(), ..call(TurnFiles::Keep) };
        assert!(MockHarness::block_on(client.edit_named_turn(TurnHistoryAction::Undo, bad)).is_err());
        assert_eq!(mock.calls_to(UNDO_METHOD).len(), 2);
    }

    #[test]
    fn bash_conversation_exige_la_revision_et_garde_les_fichiers() {
        let mock = MockHarness::new(MockOptions::instant());
        let client = HarnessClient::new(mock.clone());
        let call = |files| NamedTurnEdit { task_id: "desk-abc".into(), expected_turn: 3, files, idempotency_key: "k".into() };
        let edit = |files, revision| MockHarness::block_on(client.edit_conversation_turn(TurnHistoryAction::Undo, call(files), revision, false));
        assert!(edit(TurnFiles::Restore, 2).is_err());
        assert!(edit(TurnFiles::Keep, 1 + u32::MAX as u64).is_err());
        assert!(mock.calls_to(UNDO_CONVERSATION_METHOD).is_empty());
        let receipt = json!({"status":"done","action":"undo","turn":3,"prompt":"Trois","turns":[1],
            "files":"kept","changedFiles":[],"conversation":"recap","seq":39,"revision":3});
        let immediate = receipt.clone();
        mock.set_override(UNDO_CONVERSATION_METHOD, Some(Arc::new(move |_, _| Box::pin(futures::future::ready(Ok(immediate.clone()))))));
        assert!(matches!(edit(TurnFiles::Keep, 2).unwrap(), TurnHistoryResult::Done(r) if r.revision == Some(3)));
        assert_eq!(mock.calls_to(UNDO_CONVERSATION_METHOD), [
            json!({"taskId":"desk-abc","expectedTurn":3,"expectedRevision":2,"files":"keep","idempotencyKey":"k"})
        ]);
        let with_files = client.edit_conversation_turn(TurnHistoryAction::Undo, call(TurnFiles::Keep), 2, true);
        assert!(matches!(MockHarness::block_on(with_files).unwrap(), TurnHistoryResult::Done(_)));
        assert_eq!(mock.calls_to(UNDO_CONVERSATION_METHOD)[1], json!({
            "taskId":"desk-abc", "expectedTurn":3, "expectedRevision":2,
            "files":"keep", "idempotencyKey":"k", "returnAttachments":true
        }));
        assert!(edit(TurnFiles::Keep, 3).is_err(), "un reçu plus ancien ne confirme pas une nouvelle demande");
        mock.set_override(CONVERSATION_HISTORY_METHOD, Some(Arc::new(move |_, _| Box::pin(futures::future::ready(Ok(json!({
            "busy":false,"turns":[1,3],"undo":{"turn":3,"prompt":"Trois"},"redo":null,"files":["keep"],
            "revision":4,"receipt":receipt
        })))))));
        let view = MockHarness::block_on(client.conversation_history(TurnHistoryRead {
            task_id: "desk-abc".into(), idempotency_key: Some("k".into()), preview: false,
        })).unwrap();
        assert_eq!(view.revision, Some(4));
        assert!(matches!(view.receipt, Some(TurnHistoryLookup::Done(r)) if r.revision == Some(3)));
        assert_eq!(mock.calls_to(CONVERSATION_HISTORY_METHOD), [json!({"taskId":"desk-abc","idempotencyKey":"k"})]);
        assert!(mock.calls_to(UNDO_METHOD).is_empty() && mock.calls_to(HISTORY_METHOD).is_empty());
    }

    #[test]
    fn bash_conversation_le_recu_survit_a_la_perte_de_l_eligibilite() {
        let mock = MockHarness::new(MockOptions::instant());
        let client = HarnessClient::new(mock.clone());
        mock.set_override(CONVERSATION_HISTORY_METHOD, Some(Arc::new(|_, _| Box::pin(async {
            Ok(json!({"busy":false,"turns":[1],"undo":null,"redo":null,"files":[],"revision":0,
                "receipt":{"status":"done","action":"undo","turn":2,"prompt":"Deux","turns":[1],
                    "files":"kept","changedFiles":[],"conversation":"recap","seq":5,"revision":1}}))
        }))));
        let read = |key| MockHarness::block_on(client.conversation_history(TurnHistoryRead {
            task_id: "desk-abc".into(), idempotency_key: key, preview: false,
        }));
        assert!(read(None).is_err());
        let view = read(Some("k".into())).unwrap();
        assert!(view.files.is_empty() && view.undo.is_none() && view.redo.is_none());
        assert!(matches!(view.receipt, Some(TurnHistoryLookup::Done(r)) if r.revision == Some(1)));
    }

    #[test]
    fn un_motif_plus_recent_reste_lisible() {
        let refused: TurnHistoryResult = serde_json::from_value(json!({"status": "refused", "code": "later_code", "reason": "said by the host", "top": null})).unwrap();
        let TurnHistoryResult::Refused(refused) = refused else { panic!() };
        assert_eq!((refused.code, refused.reason.as_str()), (TurnHistoryRefusal::Other, "said by the host"));
        let refused: VariantRefused = serde_json::from_value(json!({"code": "later_code", "reason": "r"})).unwrap();
        assert_eq!(refused.code, VariantRefusal::Other);
    }

    #[test]
    fn dev_215_les_copies_sont_filtrees_par_projet_sans_confondre_absence_et_erreur() {
        let path = std::env::temp_dir().join("copie");
        let a = json!({"taskId":"desk-exemple", "project":"/p", "kind":"agent", "deletedAtMs":1,
            "path":path, "reason":"r", "code":"files", "files":["exemple.txt"]});
        let mut b = a.clone();
        b["project"] = json!("/p2");
        let mut cli = a.clone();
        cli["taskId"] = json!("desk-cli-exemple");
        let list = copies_in_project(json!([b, a, cli]), "/p").unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].kind, KeptCopyKind::Agent);
        assert_eq!(list[0].files, ["exemple.txt"]);
        assert!(copies_in_project(json!([a]), "/autre").unwrap().is_empty());
        assert!(copies_in_project(json!([]), "/p").unwrap().is_empty());
        assert!(copies_in_project(Value::Null, "/p").is_err());
        for field in ["project", "kind", "deletedAtMs", "path", "reason", "taskId"] {
            let mut broken = a.clone();
            broken[field] = Value::Null;
            assert!(copies_in_project(json!([a, broken]), "/p").is_err(), "{field}");
        }
    }

    #[test]
    fn les_copies_gardees_se_lisent_sous_le_kernel_et_sous_bash() {
        assert!(kept_copies(&Value::Null).is_empty());
        let kernel = json!({"keptCopy": {"path": "/p.worktrees/kernel-a", "code": "files", "reason": "r", "files": ["b.txt"]}});
        let [copy] = &kept_copies(&kernel)[..] else { panic!() };
        assert_eq!((copy.kind, copy.code, copy.files.as_slice()), (KeptCopyKind::Session, KeptCopyCode::Files, &["b.txt".to_string()][..]));
        let bash = json!({
            "keptCopy": {"path": "/p.worktrees/bash-1-2", "reason": "r"},
            "keptCopies": [
                {"kind": "agent", "path": "/p.worktrees/bash-1-2", "reason": "r"},
                {"kind": "session", "path": "/p.worktrees/bash-1", "code": "commits", "reason": "s"},
            ],
        });
        let kinds: Vec<_> = kept_copies(&bash).into_iter().map(|c| (c.kind, c.code)).collect();
        assert_eq!(kinds, [(KeptCopyKind::Agent, KeptCopyCode::Unknown), (KeptCopyKind::Session, KeptCopyCode::Commits)]);
        assert!(kept_copies(&json!({"keptCopies": []})).is_empty());
        assert!(kept_copies(&json!({"keptCopy": "?"})).is_empty());
    }

    #[test]
    fn une_suppression_simple_n_abandonne_rien() {
        let plain = serde_json::to_value(DeleteSession { task_id: "desk-abc".into(), ..Default::default() }).unwrap();
        assert_eq!(plain, json!({"taskId": "desk-abc"}));
        assert_ne!(fresh_key("undo"), fresh_key("undo"));
    }
}
