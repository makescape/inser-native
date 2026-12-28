use super::*;
use crate::compose::references::sent::quote_key_digest;
use crate::harness::release::ReleaseReceipt;

/// Lier la reprise au cycle précis de libération. Son numéro seul permet
/// de rapprocher un envoi de son reçu, jamais de recréer une copie.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManagedRelease {
    creation: ManagedWorktreeCheck,
    started: i64,
    checkpoint: String,
}

impl ManagedRelease {
    pub(crate) fn new(id: &str, creation: ManagedWorktreeCheck, receipt: &ReleaseReceipt) -> Option<Self> {
        let checkpoint = receipt.checkpoint.as_deref()?;
        let seq: i64 = receipt.receipt.strip_prefix("release-")?.parse().ok()?;
        (creation.valid() && creation.task_id == id && seq > 0 && seq as u64 > creation.expected_created
            && receipt.receipt == format!("release-{seq}") && matches!(checkpoint.len(), 40 | 64)
            && checkpoint.bytes().all(|b| b.is_ascii_hexdigit()))
            .then(|| Self { creation, started: seq, checkpoint: checkpoint.into() })
    }

    pub(crate) fn started(&self) -> i64 {
        self.started
    }

    fn receipt(&self) -> String {
        format!("release-{}", self.started())
    }

    fn resume_args(&self, call: &ResumeCall, registry: bool, revision: Option<u64>, measure: bool) -> Option<Value> {
        let key = call.idempotency_key.as_deref()?;
        if self.creation.task_id != call.task_id || call.turn.attended != Some(true) || call.turn.origin.is_some()
            || key.trim().is_empty() || key.len() > 256
        {
            return None;
        }
        let mut args = measure_turn(follow_turn(json!(call), registry, revision), measure);
        args["expectedRelease"] = json!({
            "receipt":self.receipt(), "checkpoint":self.checkpoint,
            "expectedCreated":self.creation.expected_created, "expectedCreatedMs":self.creation.expected_created_ms
        });
        Some(args)
    }

    // Même domaine que ConversationRevision et daemon/history.rs::number.
    fn revision(value: &Value) -> Option<u32> {
        u32::try_from(value.as_u64()?).ok()
    }

    fn ack(&self, value: &Value) -> bool {
        confirmed(value, &self.creation.task_id) && value["releaseReceipt"] == self.receipt()
            && value.get("conversationHistoryRevision").is_none_or(|v| Self::revision(v).is_some())
    }

    /// Reconstruit l’accusé depuis le seul tour admis pour la clé et ce cycle.
    /// Une autre ligne qui réutilise la clé ou le reçu rend la preuve ambiguë.
    pub(crate) fn admission(task: &str, started: i64, key: &str, rows: &[JournalEvent]) -> Option<serde_json::Value> {
        if !crate::harness::desktop_task(task) || started <= 0 || key.trim().is_empty() || key.len() > 256 {
            return None;
        }
        let digest = quote_key_digest(true, key);
        let receipt = format!("release-{started}");
        let matches_key = |row: &JournalEvent| row.payload.get("idempotencyKeyDigest").and_then(Value::as_str) == Some(&digest);
        let matches_receipt = |row: &JournalEvent| row.payload.get("releaseReceipt").and_then(Value::as_str) == Some(&receipt);
        let mut hits = rows.iter().filter(|row| matches_key(row) || matches_receipt(row));
        let row = hits.next()?;
        if hits.next().is_some() || !matches_key(row) || !matches_receipt(row) || row.kind != "turn.started" || row.task_id != task
            || row.seq <= started || row.ts_ms <= 0 || row.turn.is_none_or(|t| t <= 0) || row.payload.contains_key("truncated")
        {
            return None;
        }
        let mut ack = json!({"taskId":task, "managedWorktree":true, "releaseReceipt":receipt});
        // Une absence est possible après un changement de moteur. Une valeur
        // illisible ne permet pas de conclure à une perte de l’historique.
        if let Some(revision) = row.payload.get("conversationHistoryRevision") {
            ack["conversationHistoryRevision"] = json!(Self::revision(revision)?);
        }
        Some(ack)
    }

    pub(crate) fn resume(
        &self, client: &HarnessClient, call: ResumeCall, repo: String, registry: bool, revision: Option<u64>, measure: bool,
    ) -> HarnessFuture<(TaskView, Option<u64>)> {
        let Some(args) = self.resume_args(&call, registry, revision, measure) else {
            return futures::future::ready(Err(recheck().into())).boxed();
        };
        let request = client.call(RESUME, args);
        let client = client.clone();
        let proof = self.clone();
        async move {
            let response = request.await;
            match response {
                Ok(raw) if proof.ack(&raw) => acknowledged(raw, call.task_id, repo, call.engine, call.account),
                Err(message) if super::super::bash_conversation_refused(&message)
                    || inser_core::harness::is_account_refusal(&message) => Err(explain(message)),
                Err(message) if let Some(reason) = refusal(&message) => Err(reason.into()),
                _ => {
                    // Accusé absent ou incomplet. Seul un tour admis pour ce reçu et
                    // cette clé peut retirer le message de la file. Ne jamais le rejouer.
                    let events = client.bash_journal(JournalCall {
                        task_id:Some(call.task_id.clone()), kind:Some("turn.started".into()), limit:2, ..Default::default()
                    }).await;
                    if let Ok(rows) = events && let Some(key) = call.idempotency_key
                        && let Some(ack) = Self::admission(&call.task_id, proof.started(), &key, &rows)
                    {
                        return acknowledged(ack, call.task_id, repo, call.engine, call.account);
                    }
                    Err(tr(
                        "Bash did not confirm the new turn. Check the thread and the worktree before trying again.",
                        "Bash n’a pas confirmé le nouveau tour. Vérifie le fil et la copie avant de réessayer.",
                    ).into())
                }
            }
        }.boxed()
    }
}

pub(crate) fn recheck() -> &'static str {
    tr(
        "Check the released worktree again, then send your message from the thread.",
        "Vérifie à nouveau la copie libérée, puis envoie ton message depuis le fil.",
    )
}

const OCCUPIED_EN: &str = "The worktree path is now in use. Nothing was sent. Check the folder before trying again.";
const OCCUPIED_FR: &str = "Le chemin de la copie est à nouveau occupé. Rien n’a été envoyé. Vérifie ce dossier avant de réessayer.";
const STALE_EN: &str = "The release receipt has changed. Nothing was sent. Reopen the session before trying again.";
const STALE_FR: &str = "Le reçu de libération a changé. Rien n’a été envoyé. Rouvre la session avant de réessayer.";

fn refusal(error: &str) -> Option<&'static str> {
    match error.strip_prefix("Managed resume refused: ")? {
        "occupied" => Some(tr(OCCUPIED_EN, OCCUPIED_FR)),
        "staleReceipt" => Some(tr(STALE_EN, STALE_FR)),
        _ => None,
    }
}

pub(crate) fn managed_resume_refused(error: &str) -> bool {
    matches!(error, OCCUPIED_EN | OCCUPIED_FR | STALE_EN | STALE_FR) || error == recheck()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::TurnFields;

    fn assertion() -> (ManagedWorktreeCheck, ReleaseReceipt) {
        (ManagedWorktreeCheck { task_id: "desk-local".into(), expected_created: 3, expected_created_ms: 100 },
            ReleaseReceipt { receipt: "release-9".into(), path: "/copie".into(), checkpoint: Some("a".repeat(40)) })
    }

    fn call() -> ResumeCall {
        ResumeCall {
            task_id: "desk-local".into(), idempotency_key: Some("msg-123".into()),
            turn: TurnFields { consigne: "Amandier".into(), attended: Some(true), ..Default::default() },
            ..Default::default()
        }
    }

    #[test]
    fn managed_release_requires_the_original_task_and_a_later_receipt() {
        let (created, receipt) = assertion();
        assert!(ManagedRelease::new("desk-another", created.clone(), &receipt).is_none());
        for bad in ["release-3","release-4.1","release-09","release--12","unknown",""] {
            let other = ReleaseReceipt { receipt: bad.into(), ..receipt.clone() };
            assert!(ManagedRelease::new("desk-local", created.clone(), &other).is_none());
        }
        for bad in [None, Some("wrong".to_owned()), Some("z".repeat(40))] {
            let other = ReleaseReceipt { checkpoint: bad, ..receipt.clone() };
            assert!(ManagedRelease::new("desk-local", created.clone(), &other).is_none());
        }
        assert!(ManagedRelease::new("desk-local", created, &receipt).is_some());
    }

    #[test]
    fn managed_release_refuses_an_automated_request_and_binds_the_original_guard() {
        let (created, receipt) = assertion();
        let proof = ManagedRelease::new("desk-local", created, &receipt).unwrap();
        let args = proof.resume_args(&call(), false, Some(4), true).unwrap();
        assert_eq!(args["expectedRelease"], json!({
            "expectedCreated":3, "expectedCreatedMs":100, "checkpoint":"a".repeat(40), "receipt":"release-9"
        }));
        assert_eq!(args["idempotencyKey"], "msg-123");
        assert_eq!(args["attended"], true);
        assert!(args.get("origin").is_none() && args.get("unattended").is_none());
        assert_eq!(args["expectedConversationRevision"], 4);
        assert_eq!(args["measureTurnChanges"], true);
        for bad in [None, Some(false)] {
            let mut r = call();
            r.turn.attended = bad;
            assert!(proof.resume_args(&r, true, None, false).is_none());
        }
        let mut external = call();
        external.turn.origin = crate::harness::MessageOrigin::new("client","request");
        assert!(proof.resume_args(&external, false, None, false).is_none());
        for bad in [None, Some("".into()), Some("a".repeat(257))] {
            assert!(proof.resume_args(&ResumeCall { idempotency_key:bad, ..call() }, true, None, false).is_none());
        }
        assert!(proof.resume_args(&ResumeCall { task_id:"desk-other".into(), ..call() }, true, None, false).is_none());
    }

    #[test]
    fn managed_release_needs_an_ack_or_a_unique_first_turn_proof() {
        let (created, receipt) = assertion();
        let proof = ManagedRelease::new("desk-local", created, &receipt).unwrap();
        let ack = json!({"taskId":"desk-local","managedWorktree":true,"releaseReceipt":"release-9"});
        assert!(proof.ack(&ack));
        for (field, bad) in [("managedWorktree", json!(1)), ("releaseReceipt", json!("release-8")),
            ("taskId",json!("desk-another")), ("conversationHistoryRevision",json!("1"))]
        {
            let mut altered = ack.clone();
            altered[field] = bad;
            assert!(!proof.ack(&altered));
        }
        let row = start();
        let admitted = |key, rows: &[JournalEvent]| ManagedRelease::admission("desk-local", proof.started(), key, rows);
        assert_eq!(admitted("msg-123", std::slice::from_ref(&row)), Some(ack));
        assert!(admitted("msg-124", std::slice::from_ref(&row)).is_none());
        assert!(admitted("msg-123", &[row.clone(), row.clone()]).is_none());
        let mut bad = row.clone();
        bad.payload.insert("releaseReceipt".into(), json!("release-7"));
        assert!(admitted("msg-123", &[bad]).is_none());
        assert!(admitted("msg-123", &[JournalEvent {seq:8, ..row}]).is_none());
    }

    fn start() -> JournalEvent {
        serde_json::from_value(json!({
            "seq":15,"tsMs":110,"taskId":"desk-local","kind":"turn.started","turn":2,
            "payload":{"releaseReceipt":"release-9","idempotencyKeyDigest":quote_key_digest(true,"msg-123")}
        })).unwrap()
    }

    #[test]
    fn managed_release_recovers_the_exact_bash_revision_after_a_lost_ack() {
        let (created, receipt) = assertion();
        let proof = ManagedRelease::new("desk-local", created, &receipt).unwrap();
        for revision in [0, 17, u32::MAX] {
            let mut row = start();
            row.payload.insert("conversationHistoryRevision".into(), json!(revision));
            row.payload.insert("consigne".into(), json!("not part of the receipt"));
            let ack = ManagedRelease::admission("desk-local", proof.started(), "msg-123", &[row]).unwrap();
            let (_, recovered) = acknowledged(ack.clone(), "desk-local".into(), String::new(), "claude-bash".into(), None).unwrap();
            assert_eq!(recovered, Some(u64::from(revision)));
            assert_eq!(ack, json!({"taskId":"desk-local","managedWorktree":true,
                "releaseReceipt":"release-9","conversationHistoryRevision":revision}));
            assert!(proof.ack(&ack));
        }
    }

    #[test]
    fn managed_release_rejects_malformed_or_oversized_revisions_on_both_paths() {
        let (created, receipt) = assertion();
        let proof = ManagedRelease::new("desk-local", created, &receipt).unwrap();
        for rev in [json!(u64::from(u32::MAX)+1), json!(u64::MAX), json!(null), json!(-1), json!(1.5), json!(false), json!("1")] {
            let mut row = start();
            row.payload.insert("conversationHistoryRevision".into(), rev.clone());
            assert!(!proof.ack(&json!({"taskId":"desk-local","managedWorktree":true,
                "releaseReceipt":"release-9","conversationHistoryRevision":rev})));
            assert!(ManagedRelease::admission("desk-local", 9, "msg-123", &[row]).is_none());
        }
    }

    #[test]
    fn managed_release_requires_one_unambiguous_admission_in_the_right_thread() {
        let read = |rows: &[JournalEvent]| ManagedRelease::admission("desk-local", 9, "msg-123", rows);
        let row = start();
        let mut other = JournalEvent { seq: 5, turn: Some(1), ..row.clone() };
        other.payload.insert("idempotencyKeyDigest".into(), json!(quote_key_digest(true, "msg-122")));
        other.payload.remove("releaseReceipt");
        assert!(read(&[row.clone(), other.clone()]).is_some());
        other.payload.insert("releaseReceipt".into(), json!("release-9"));
        assert!(read(&[row.clone(), other]).is_none());
        let mut conflict = row.clone();
        conflict.payload.insert("releaseReceipt".into(), json!("release-8"));
        assert!(read(&[conflict, row.clone()]).is_none());
        let mut truncated = row.clone();
        truncated.payload.insert("truncated".into(), json!(true));
        for bad in [
            truncated,
            JournalEvent { task_id: "desk-other".into(), ..row.clone() },
            JournalEvent { kind: "turn.finished".into(), ..row.clone() },
            JournalEvent { seq: 9, ..row.clone() },
            JournalEvent { ts_ms: 0, ..row.clone() },
            JournalEvent { turn: None, ..row.clone() },
            JournalEvent { turn: Some(0), ..row.clone() },
        ] {
            assert!(read(&[bad]).is_none());
        }
        assert!(read(&[]).is_none());
        for bad in ["", "  ", &"x".repeat(257)] {
            let mut invalid = row.clone();
            invalid.payload.insert("idempotencyKeyDigest".into(), json!(quote_key_digest(true, bad)));
            assert!(ManagedRelease::admission("desk-local", 9, bad, &[invalid]).is_none());
        }
        let mut invalid = row;
        invalid.payload.insert("releaseReceipt".into(), json!("release-0"));
        assert!(ManagedRelease::admission("desk-local", 0, "msg-123", &[invalid]).is_none());
    }
}
