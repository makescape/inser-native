//! /clear arme un seul message de la personne. Le brouillon reste en place
//! jusqu’au reçu, sans élément dans la file que reprendrait un ancien client.

use super::*;
use crate::compose::drafts::{Draft, DraftsStore};
use crate::compose::excerpts::digest;
use crate::compose::queue::new_message_id;
use crate::compose::storage::{StoreName, local_store, storage_error};
use inser_core::tr_format;
use serde::{Deserialize, Serialize};
use serde_json::json;

#[cfg(test)]
mod tests;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Intent {
    key: String,
    profile: String,
    scope: String,
    turn: u32,
    guard: Option<FreshContextGuard>,
    // Ne pas faire une deuxième copie du texte. Le brouillon est sauvegardé avant l’appel.
    sent: Option<String>,
}

#[derive(Default)]
pub(super) struct FreshContexts {
    intents: HashMap<String, Intent>,
    damaged: HashSet<String>,
    pub(super) sending: HashSet<String>,
    loaded: bool,
}

fn stale() -> String {
    tr(
        "The thread changed. Check it before choosing /clear again.",
        "Le fil a changé. Vérifie-le avant de choisir de nouveau /clear.",
    ).into()
}

fn storage_failure(e: &str) -> String {
    tr_format!(
        "Could not save your context choice ({}). Check the thread before retrying.",
        "Impossible d’enregistrer ton choix de contexte ({}). Vérifie le fil avant de réessayer.",
        storage_error(e)
    )
}

fn creation(id: &str, turn: u32, rows: &[JournalEvent]) -> Result<FreshContextGuard, String> {
    let [row] = rows else { return Err(stale()) };
    if row.kind != "task.created" || row.task_id != id || row.seq <= 0 || row.ts_ms <= 0 || turn == 0 {
        return Err(stale());
    }
    Ok(FreshContextGuard { expected_turn: turn, expected_created: row.seq, expected_created_ms: row.ts_ms })
}

fn fresh_engine(task: &TaskView, bash: bool, announced: Option<Isolation>) -> bool {
    // SessionListing ne fournit pas l’isolation. Seul le descripteur du moteur
    // de cet hôte peut compléter une tâche en veille. Une contradiction bloque.
    let expected = match (bash, task.engine.as_str()) {
        (false, "claude") => Isolation::Kernel,
        (true, "claude-bash") => Isolation::Bash,
        _ => return false,
    };
    match task.isolation {
        Some(isolation) => isolation == expected && announced.is_none_or(|a| a == isolation),
        None => task.state == TaskState::Closed && announced == Some(expected),
    }
}

fn check_draft(drafts: &DraftsStore, id: &str) -> Result<(), String> {
    if drafts.goal_mode(id) || drafts.correction_id(id).is_some() || drafts.reading_attachments(id)
        || !drafts.draft(id).files.is_empty() || drafts.excerpt_set(id).is_some_and(|s| !s.pieces.is_empty())
        || drafts.returned_message(id).is_some_and(|r| r.inserted || !r.files.is_empty() || r.cards.is_some())
    {
        return Err(tr(
            "Use /clear with plain text only. Check the draft, its attachments and any restored message.",
            "Utilise /clear avec du texte seul. Vérifie le brouillon, ses pièces et les messages remis dans le champ.",
        ).into());
    }
    Ok(())
}

impl AgentsStore {
    /// Le choix, comme le brouillon, est lié à l’identifiant. Le profil de
    /// l’intention est vérifié séparément, même si deux hôtes utilisent le même identifiant.
    pub(super) fn load_fresh_contexts(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        if self.rt.fresh.loaded {
            return Ok(());
        }
        let table = local_store(cx).read(StoreName::Fresh).map_err(|e| storage_failure(&e))?;
        let f = &mut self.rt.fresh;
        f.damaged.extend(table.broken);
        for (id, value) in table.entries {
            match serde_json::from_value::<Intent>(value) {
                Ok(i) if !i.key.is_empty() && i.turn > 0 && !i.profile.is_empty()
                    && i.guard.is_none_or(|g| g.expected_turn == i.turn && g.expected_created > 0 && g.expected_created_ms > 0)
                    && (i.guard.is_some() || i.sent.is_none()) => { f.intents.insert(id, i); }
                _ => { f.damaged.insert(id); }
            }
        }
        f.loaded = true;
        Ok(())
    }

    fn keep_fresh(&mut self, id: &str, intent: Intent, cx: &mut Context<Self>) -> Result<(), String> {
        local_store(cx).put(StoreName::Fresh, id, &json!(intent)).map_err(|e| storage_failure(&e))?;
        self.rt.fresh.intents.insert(id.into(), intent);
        self.changed_volatile(cx);
        Ok(())
    }

    pub fn fresh_context_armed(&self, id: &str) -> bool {
        self.rt.fresh.intents.contains_key(id) || self.rt.fresh.damaged.contains(id)
    }

    pub fn fresh_context_sending(&self, id: &str) -> bool {
        self.rt.fresh.sending.contains(id)
    }

    pub fn fresh_context_uncertain(&self, id: &str) -> bool {
        self.rt.fresh.damaged.contains(id) || (!self.fresh_context_sending(id)
            && self.rt.fresh.intents.get(id).is_some_and(|i| i.sent.is_some()))
    }

    pub fn cancel_fresh_context(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.fresh_context_sending(id) || !self.fresh_context_armed(id) { return }
        if self.read_only_service().is_some() || self.rt.fresh.intents.get(id).is_some_and(|i| i.profile != self.draft_profile()) {
            Self::fail(cx, tr("Return to the original profile to change this choice.", "Reviens au profil d’origine pour modifier ce choix."));
            return;
        }
        if let Err(e) = local_store(cx).delete(StoreName::Fresh, id) {
            Self::fail(cx, storage_failure(&e));
            return;
        }
        self.rt.fresh.intents.remove(id);
        self.rt.fresh.damaged.remove(id);
        self.changed_volatile(cx);
    }

    fn fresh_scope(&mut self, id: &str, cx: &mut Context<Self>) -> Result<(u32, String), String> {
        if self.released_by_bash(id) {
            return Err(tr(
                "Send a message to reopen the worktree before using /clear.",
                "Envoie un message pour recréer la copie avant d’utiliser /clear.",
            ).into());
        }
        if !self.session_method("harness_send_fresh", self.session_protocols.fresh_context_protocol)
            || self.connected_profile().is_none() || self.switching_harness()
        {
            return Err(tr(
                "This host does not offer /clear. Your draft is unchanged.",
                "Cet hôte ne propose pas /clear. Ton brouillon est intact.",
            ).into());
        }
        self.queue_access()?;
        self.load_queue(cx);
        self.load_fresh_contexts(cx)?;
        let task = self.tasks.get(id).ok_or_else(stale)?;
        let bash = self.is_bash();
        let revision = self.conversation_revision(id);
        let announced = self.engines.iter().find(|e| e.id == task.engine).map(|e| e.isolation);
        if !fresh_engine(task, bash, announced)
            || bash && revision.is_none() || self.worker_session(id)
            || self.engine_choice.get(id).is_some_and(|e| e.changes(&task.engine, task.account.as_deref()))
        {
            return Err(tr(
                "Use /clear in a Claude Code session with its current account and an available history.",
                "Utilise /clear dans une session Claude Code avec son compte actuel et un historique disponible.",
            ).into());
        }
        if !bash && self.meta.get(id).is_some_and(|m| m.mode == Some(PermissionMode::Plan)) {
            return Err(tr(
                "Send a message outside Plan mode before using /clear.",
                "Envoie un message hors du mode Plan avant d’utiliser /clear.",
            ).into());
        }
        if !self.rt.queue_loaded || !matches!(task.state, TaskState::Idle | TaskState::Closed)
            || self.compaction_in_flight(id) || self.deleting.contains(id)
            || self.turn_edit_busy(id) || self.pending_requests(id) > 0 || self.rt.transcript_resets.contains_key(id)
            || self.plans.get(id).is_some_and(|p| p.attempt.is_some() || p.current().is_some())
            || self.goals.get(id).is_some_and(|g| g.acting.is_some()
                || g.goal.as_ref().is_some_and(|g| !matches!(g.status, GoalStatus::Completed | GoalStatus::Cleared)))
            || self.queues.get(id).is_some_and(|q| !q.items.is_empty() || q.relay_pause.is_some())
            || self.echoes.contains_key(id) || self.steering.intents.contains_key(id)
        {
            return Err(tr(
                "Wait for the turn, queue and pending decisions before using /clear.",
                "Termine le tour, la file et les décisions en attente avant d’utiliser /clear.",
            ).into());
        }
        let drafts = DraftsStore::global(cx);
        check_draft(drafts.read(cx), id)?;
        let last = self.logs.get(id).filter(|l| l.loaded).and_then(|l| l.entries.iter()
            .filter(|e| e.turn.is_some()).max_by_key(|e| (e.turn, e.seq)));
        let Some((turn, seq)) = last.and_then(|e| Some((u32::try_from(e.turn?).ok()?, e.seq))).filter(|(t, _)| *t > 0) else {
            return Err(tr("Wait for a complete turn before using /clear.", "Attends la fin d’un premier tour avant d’utiliser /clear.").into());
        };
        let scope = digest(&json!([self.draft_profile(), id, task.repo, task.engine, task.account, task.instance, revision, turn, seq]).to_string());
        Ok((turn, scope))
    }

    /// Aucune commande ne part au fournisseur. Le journal fixe la création de la
    /// session dès l’armement, avant la rédaction du nouveau message.
    pub fn arm_fresh_context(&mut self, task_id: &str, cx: &mut Context<Self>) -> Result<(), String> {
        let (turn, scope) = self.fresh_scope(task_id, cx)?;
        if self.fresh_context_armed(task_id) {
            return Err(tr("Check the existing /clear choice first.", "Vérifie d’abord le choix /clear déjà en cours.").into());
        }
        let intent = Intent {
            key: new_message_id(crate::now_ms()), profile: self.draft_profile(), scope, turn, guard: None, sent: None,
        };
        self.keep_fresh(task_id, intent.clone(), cx)?;
        let id = task_id.to_string();
        let client = Self::client(cx);
        let call = JournalCall { task_id: Some(id.clone()), kind: Some("task.created".into()), limit: 1, ..Default::default() };
        let read = if self.is_bash() { client.bash_journal(call) } else { client.journal(call) };
        let generation = self.rt.generation;
        cx.spawn(async move |this, cx| {
            let identity = read.await.and_then(|rows| creation(&id, turn, &rows));
            let _ = this.update(cx, |s, cx| {
                if generation != s.rt.generation || s.rt.fresh.intents.get(&id) != Some(&intent) { return }
                if let Err(reason) = identity.and_then(|guard| s.keep_fresh(&id, Intent { guard: Some(guard), ..intent }, cx)) {
                    Self::fail(cx, reason);
                }
            });
        }).detach();
        Ok(())
    }

    pub fn send_fresh_checked_draft(
        &mut self, task_id: &str, message: ComposedMessage, cx: &mut Context<Self>,
    ) -> Task<Result<(), String>> {
        match self.begin_fresh(task_id, message, cx) {
            Ok(task) => task,
            Err(e) => Task::ready(Err(e)),
        }
    }

    fn begin_fresh(
        &mut self, id: &str, message: ComposedMessage, cx: &mut Context<Self>,
    ) -> Result<Task<Result<(), String>>, String> {
        let (turn, scope) = self.fresh_scope(id, cx)?;
        let mut intent = self.rt.fresh.intents.get(id).cloned().ok_or_else(stale)?;
        if intent.scope != scope || intent.turn != turn || self.fresh_context_sending(id)
            || intent.profile != self.draft_profile() || self.rt.fresh.damaged.contains(id)
        {
            return Err(stale());
        }
        let guard = intent.guard.ok_or_else(|| tr(
            "The original session is not verified yet. Wait, or cancel and choose /clear again.",
            "La session d’origine reste à vérifier. Attends ou annule puis choisis de nouveau /clear.",
        ).to_string())?;
        let text = &message.text;
        if !message.files.is_empty() || text.trim().is_empty() || text.trim_start().starts_with(['/', '!']) || text.contains('\0')
            || text.len() > 65_536
        {
            return Err(tr(
                "After /clear, send plain text without a command or attachments (64 KiB maximum).",
                "Après /clear, envoie du texte seul, sans commande ni pièce jointe (64 Kio au maximum).",
            ).into());
        }
        self.check_turn_mode(id, message.mode, Some(&message.choice), None)?;
        let task = &self.tasks[id];
        let meta = self.meta.get(id).cloned().unwrap_or_default();
        let mode = message.mode.or(meta.mode);
        if !self.is_bash() && mode == Some(PermissionMode::Plan) {
            return Err(tr("Leave Plan mode before using /clear.", "Quitte le mode Plan avant d’utiliser /clear.").into());
        }
        let turn = TurnFields {
            consigne: message.text, attachments: Vec::new(), model: message.choice.model, effort: message.choice.effort,
            fast: message.choice.fast.unwrap_or_else(|| meta.choice_for(&task.engine).fast.flatten()).filter(|f| !f.is_empty()),
            permission_mode: mode, origin: None, attended: Some(true),
        };
        let send = SendCall {
            turn, task_id: id.into(), engine: Some(task.engine.clone()), account: task.account.clone(),
            idempotency_key: Some(intent.key.clone()), expected_turn: None, instance: None,
        };
        let client = Self::client(cx);
        let revision = self.conversation_revision(id);
        let measure = self.is_bash() && !task.repo.is_empty() && self.can_measure_turns(&client, cx);
        let registry = self.is_bash() && self.bash_npm_registry && mode == Some(PermissionMode::Full);
        let fingerprint = digest(&json!([send, guard, revision, registry, measure]).to_string());
        if intent.sent.as_ref().is_some_and(|sent| *sent != fingerprint) {
            return Err(tr(
                "This request may already have started. Check the thread. Only the exact same message and settings can be retried.",
                "Le tour a peut-être déjà commencé. Vérifie le fil. Seuls le même message et les mêmes réglages peuvent être réessayés.",
            ).into());
        }
        let drafts = DraftsStore::global(cx);
        let edited = drafts.update(cx, |d, cx| {
            if d.draft(id).text != send.turn.consigne || !d.flush_rewind(id, cx) {
                return Err(tr(
                    "The draft changed or could not be saved. Check it before retrying.",
                    "Le brouillon a changé ou n’a pas pu être enregistré. Vérifie-le avant de réessayer.",
                ).to_string());
            }
            Ok(d.edit_revision(id))
        })?;
        // La même clé et les mêmes octets sont exigés après une coupure. Même
        // sans le reçu, une ancienne file ne peut pas reprendre cet envoi.
        intent.sent = Some(fingerprint);
        self.keep_fresh(id, intent.clone(), cx)?;
        self.rt.fresh.sending.insert(id.into());
        let generation = self.rt.generation;
        let id = id.to_owned();
        let call = client.send_fresh(send.clone(), guard, revision, registry, measure);
        Ok(cx.spawn(async move |this, cx| {
            let result = call.await;
            this.update(cx, |s, cx| {
                if s.rt.generation != generation || s.rt.fresh.intents.get(&id) != Some(&intent) {
                    return Err(stale());
                }
                s.rt.fresh.sending.remove(&id);
                s.changed_volatile(cx);
                if s.draft_profile() != intent.profile { return Err(stale()) }
                let revision = match result {
                    Ok(received) => received,
                    Err(error) => {
                        s.load_transcript(&id, true, cx).detach();
                        return Err(error);
                    }
                };
                if let Some(revision) = revision {
                    s.accept_conversation_revision(&id, revision, cx);
                }
                s.turn_edit_departed(&id);
                s.load_transcript(&id, true, cx).detach();
                let meta = s.meta.entry(id.clone()).or_default();
                meta.engine = send.engine;
                meta.model = send.turn.model;
                meta.effort = send.turn.effort;
                meta.fast = send.turn.fast;
                if let Some(mode) = mode {
                    meta.mode = Some(mode);
                    if s.mode_choice.get(&id) == Some(&mode) { s.mode_choice.remove(&id); }
                }
                let saved = drafts.update(cx, |d, cx| {
                    if d.edit_revision(&id) == edited && d.draft(&id).text == send.turn.consigne && check_draft(d, &id).is_ok() {
                        d.set_draft(&id, Draft::default(), cx);
                        return d.flush(&id, cx);
                    }
                    true
                });
                if !saved {
                    return Err(tr(
                        "Message accepted. The old draft could not be removed from disk. Check the thread before sending anything else.",
                        "Message accepté. L’ancien brouillon reste sur le disque. Vérifie le fil avant tout nouvel envoi.",
                    ).into());
                }
                s.cancel_fresh_context(&id, cx);
                s.changed(cx);
                Ok(())
            }).map_err(|e| e.to_string())?
        }))
    }
}
