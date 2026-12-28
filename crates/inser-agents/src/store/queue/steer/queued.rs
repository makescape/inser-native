//! La ligne fournit à la fois la consigne et son reçu local. Sa réservation
//! exclut un départ normal, y compris si le tour se termine pendant la lecture
//! du journal ou si la fenêtre ferme avant l'accusé du moteur.

use super::*;
use crate::compose::queue::{Hold, QueueState, QueuedMessage, SessionQueue, delivered, refused};

fn changed() -> String {
    tr("The turn, message or settings could not be verified. Check the thread and the queue.",
        "Le tour, le message ou les réglages n’ont pas pu être vérifiés. Relis le fil et la file.").into()
}

fn attempt_key(nonce: u64) -> String {
    format!("queued-steer-{nonce:016x}")
}

fn reserved(m: &QueuedMessage, intent: &SteerIntent) -> bool {
    intent.queued_id.as_ref() == Some(&m.id) && m.task_id == intent.task_id && m.text == intent.text
        && matches!(m.state, QueueState::Guiding { turn, attempt } if turn == intent.turn && attempt_key(attempt) == intent.attempt)
}

impl AgentsStore {
    /// La file ne guide que depuis un brouillon ordinaire déposé dans cette
    /// session. Les anciens messages n'ont pas la preuve de cette origine.
    pub fn queued_steer(&self, task: &str, m: &QueuedMessage) -> Option<QueuedSteer> {
        let q = self.queues.get(task)?;
        let draft = m.draft.as_deref()?;
        if m.task_id != task || m.state != QueueState::Waiting || m.sent_at.is_some() || !m.attended
            || m.reason.is_some() || m.after_stop || !m.files.is_empty() || m.origin.is_some() || m.confirmed_to.is_some()
            || m.correction.is_some() || !m.correction_intro.is_empty() || draft.pieces.is_some() || draft.text_len != m.text.len()
            || management_command(&m.text) || is_goal_command(&m.text) || steer_text_refusal(&m.text).is_some()
            || !q.items.iter().all(|i| i.state == QueueState::Waiting) || self.steering.intents.contains_key(task)
        {
            return None;
        }
        let turn = self.visible_turn(task)?;
        self.can_guide_line(task, q, m).then(|| QueuedSteer {
            turn, task: task.into(), id: m.id.clone(), epoch: self.epoch, seal: draft.seal.clone(),
        })
    }

    fn can_guide_line(&self, task: &str, q: &SessionQueue, m: &QueuedMessage) -> bool {
        let Some(t) = self.tasks.get(task) else { return false };
        let Some(meta) = self.meta.get(task) else { return false };
        let chosen = meta.choice_for(&t.engine);
        self.rt.queue_loaded && !self.rt.unsure_holds.contains(task) && self.queue_access().is_ok()
            && self.connected_profile().is_some() && self.session_connected(task) && m.bash == self.is_bash()
            && self.steering_offered(&t.engine) && !self.rt.steer.unsupported.contains(&t.engine)
            && !self.deleting.contains(task) && !self.stopping_turn(task) && !self.echoes.contains_key(task)
            && !self.turn_edit_busy(task) && !self.compaction_in_flight(task) && self.pending_requests(task) == 0
            && !self.goals.get(task).is_some_and(|s| s.acting.is_some() || s.goal.as_ref().is_some_and(|g| g.status == GoalStatus::Active))
            && q.hold.is_none() && q.urgent.is_none() && q.stop_on_admission.is_none() && q.relay_pause.is_none()
            && self.pending_engine(task).is_none()
            && m.engine.as_deref() == Some(t.engine.as_str()) && m.mode.is_some() && m.mode == meta.mode
            && self.mode_choice.get(task).is_none_or(|mode| Some(*mode) == m.mode)
            && chosen.model.as_deref().is_some_and(|id| self.same_queued_model(m, id))
            && chosen.effort == m.effort && chosen.fast.flatten() == m.fast
            && m.conversation_revision == self.conversation_revision(task)
    }

    /// Le choix du compositeur peut déjà être celui du tour suivant. Le
    /// journal doit confirmer celui du tour en cours, même au premier envoi.
    fn journal_confirms_line(&self, m: &QueuedMessage, turn: u32, events: &[JournalEvent]) -> bool {
        let Some(engine) = m.engine.as_deref() else { return false };
        if events.iter().any(|e| e.task_id != m.task_id) { return false }
        let last = |kinds: &[&str]| events.iter().filter(|e| kinds.contains(&e.kind.as_str())).max_by_key(|e| e.seq);
        let Some(start) = last(&["turn.started", "turn.finished", "turn.failed", "turn.interrupted"]) else { return false };
        if start.kind != "turn.started" || start.turn != Some(i64::from(turn))
            || start.payload.contains_key("goal") || start.payload.contains_key("truncated")
            || events.iter().filter(|e| e.kind == "turn.started" && e.turn == start.turn).count() != 1
        {
            return false;
        }
        // Bash rapporte le moteur dans task.model_selected. Le Kernel le
        // nomme aussi au départ du tour, avec le préfixe du mode confiné.
        if !m.bash && !start.payload.get("engine").and_then(Value::as_str)
            .is_some_and(|id| id == engine || id.strip_prefix("orcharness-") == Some(engine))
        {
            return false;
        }
        let Some(mode) = last(&["task.mode_changed", "task.created"]) else { return false };
        let Some(selected) = last(&["task.model_selected", "task.engine_changed", &format!("engine.{engine}.model_not_restored")]) else { return false };
        // permissionMode reste un champ structuré sur un task.created coupé.
        // Ne pas reconstruire une autorisation à partir du préfixe de texte.
        let key = if mode.kind == "task.created" { "permissionMode" } else { "to" };
        if selected.kind != "task.model_selected" || selected.payload.get("engine").and_then(Value::as_str) != Some(engine)
            || selected.payload.contains_key("truncated")
            || mode.payload.get(key).and_then(Value::as_str).and_then(PermissionMode::parse) != m.mode
            || ["effort", "fast"].iter().any(|key| selected.payload.get(*key)
                .is_some_and(|v| !v.is_null() && v.as_str().is_none_or(str::is_empty)))
        {
            return false;
        }
        let Some(actual) = journaled_model(std::slice::from_ref(selected), engine) else { return false };
        if !self.same_queued_model(m, &actual.model) || actual.fast != m.fast {
            return false;
        }
        let Some(request) = selected.payload.get("requested") else { return actual.effort == m.effort };
        // Claude peut annoncer le modèle concret sans répéter l'effort par défaut.
        // Le choix demandé au moteur vaut pour ce tour seulement, jamais le suivant.
        if m.bash || engine != "claude" || selected.seq <= start.seq || selected.turn.is_some_and(|t| Some(t) != start.turn)
            || !selected.payload.get("effort").is_some_and(Value::is_null)
            || events.iter().filter(|e| e.kind == "task.model_selected" && e.seq > start.seq).count() != 1
        {
            return false;
        }
        let Some(info) = self.queued_model(m) else { return false };
        let Some(level) = m.effort.as_deref() else { return false };
        if info.default_effort.as_deref() != Some(level) || !actual.model.starts_with("claude-")
            || info.resolved_id.as_ref().unwrap_or(&info.id) != &actual.model
        {
            return false;
        }
        let agrees = |choice: &Value| {
            choice.get("engine").is_none_or(|id| id == engine)
                && choice.get("model").and_then(Value::as_str).is_some_and(|id| self.same_queued_model(m, id))
                && choice.get("effort").and_then(Value::as_str) == Some(level)
                && choice.get("fast").is_some_and(|fast| m.fast.as_ref().map_or_else(|| fast.is_null(), |tier| fast == tier))
        };
        if !agrees(request) { return false }
        // Un premier départ n'a pas d'admission distincte. Quand elle existe,
        // sa clé et son choix doivent également désigner cette même demande.
        let Some(id) = start.payload.get("admissionId") else { return turn == 1 };
        if id.as_str().is_none_or(str::is_empty) { return false }
        let mut matches = events.iter().filter(|e| e.kind == "turn.queued_by_user" && e.payload.get("admissionId") == Some(id));
        let Some(admission) = matches.next() else { return false };
        matches.next().is_none() && admission.seq < start.seq && !admission.payload.contains_key("truncated")
            && admission.payload.get("model").is_some_and(agrees)
    }

    /// N'expose le nouvel état qu'après l'écriture. Si le retrait échoue,
    /// l'ancienne ligne reste réservée et peut encore être vérifiée.
    fn save_guide_queue(&mut self, task: &str, next: SessionQueue, cx: &mut Context<Self>) -> Result<(), String> {
        let before = self.queues.get(task).ok_or_else(changed)?;
        let kept = !next.items.is_empty() || next.relay_pause.is_some();
        self.write_queue(&local_store(cx), task, Some(before), kept.then_some(&next), self.rt.unsure_holds.contains(task))
            .map_err(|e| Self::queue_write_error(&e))?;
        if kept {
            self.queues.insert(task.into(), next);
        } else {
            self.queues.remove(task);
        }
        self.rt.unsure_holds.remove(task);
        self.touch_relay(task);
        self.changed(cx);
        Ok(())
    }

    pub fn steer_queued(&mut self, target: &QueuedSteer, cx: &mut Context<Self>) -> Result<(), String> {
        let task = &target.task;
        self.queue_access()?;
        self.load_steers(cx);
        if !self.rt.steer.loaded || self.rt.steer.corrupt.contains(task) { return Err(changed()) }
        let mut next = self.queues.get(task).cloned().ok_or_else(changed)?;
        let m = next.items.iter_mut().find(|m| m.id == target.id).ok_or_else(changed)?;
        if self.queued_steer(task, m).as_ref() != Some(target) || !self.verified_plain_message(m) {
            return Err(changed());
        }
        self.queued_target(task, m)?;
        let nonce = rand::random();
        let intent = SteerIntent {
            attempt: attempt_key(nonce), queued_id: Some(m.id.clone()), task_id: task.clone(),
            profile: self.connected_profile().ok_or_else(changed)?.into(), engine: self.tasks[task].engine.clone(),
            text: m.text.clone(), turn: target.turn, phase: SteerPhase::Sending, at: crate::now_ms(), reason: None,
        };
        m.state = QueueState::Guiding { turn: target.turn, attempt: nonce };
        if let Err(e) = self.save_guide_queue(task, next, cx) {
            self.storage_unsure(task, cx);
            return Err(e);
        }
        self.steering.intents.insert(task.clone(), intent.clone());
        self.steering.notices.remove(task);
        self.rt.steer.in_flight.insert(intent.attempt.clone());
        let generation = self.rt.generation;
        let mut kinds = ["task.created", "task.mode_changed", "task.model_selected", "task.engine_changed",
            "turn.started", "turn.finished", "turn.failed", "turn.interrupted"].map(String::from).to_vec();
        if !self.is_bash() && intent.engine == "claude" {
            kinds.push("turn.queued_by_user".into());
        }
        kinds.push(format!("engine.{}.model_not_restored", intent.engine));
        let read = Self::client(cx).journal(JournalCall {
            limit: JOURNAL_LIMIT, task_id: Some(task.clone()), kinds: Some(kinds), ..Default::default()
        });
        cx.spawn(async move |this, cx| {
            let events = read.await;
            let _ = this.update(cx, |s, cx| {
                if s.rt.generation != generation || !s.rt.steer.in_flight.contains(&intent.attempt) { return }
                let result = match events {
                    Ok(events) => s.submit_queued_steer(&intent, &events, cx),
                    Err(_) => Err(tr("Can’t read the turn log. The message stays in the queue.",
                        "Journal du tour illisible. Le message reste en file.").into()),
                };
                if let Err(reason) = result {
                    s.rt.steer.in_flight.remove(&intent.attempt);
                    if let Err(error) = s.finish_queued_steer(&intent, false, &reason, cx) {
                        s.steer_unverified(&intent.task_id, error, cx);
                    }
                    Self::fail(cx, reason);
                }
            });
        }).detach();
        Ok(())
    }

    fn submit_queued_steer(&mut self, intent: &SteerIntent, events: &[JournalEvent], cx: &mut Context<Self>) -> Result<(), String> {
        let task = &intent.task_id;
        let mut next = self.queues.get(task).cloned().ok_or_else(changed)?;
        let m = next.items.iter().find(|m| reserved(m, intent)).ok_or_else(changed)?;
        if self.visible_turn(task) != Some(intent.turn) || !self.can_guide_line(task, &next, m) || !self.verified_plain_message(m)
            || !self.journal_confirms_line(m, intent.turn, events) || m.sent_at.is_some()
            || self.steering.intents.get(task) != Some(intent) || self.connected_profile() != Some(&intent.profile)
        {
            return Err(changed());
        }
        self.queued_target(task, m)?;
        next.items.iter_mut().find(|m| reserved(m, intent)).ok_or_else(changed)?.sent_at = Some(intent.at);
        self.save_guide_queue(task, next, cx)?;
        self.send_steer(intent, None, cx);
        Ok(())
    }

    pub(super) fn finish_queued_steer(
        &mut self, intent: &SteerIntent, received: bool, reason: &str, cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let task = &intent.task_id;
        let q = self.queues.get(task).ok_or_else(changed)?;
        let m = q.items.iter().find(|m| reserved(m, intent)).ok_or_else(changed)?;
        if self.connected_profile() != Some(&intent.profile) || m.bash != self.is_bash()
            || m.draft.as_ref().is_none_or(|d| d.profile != self.draft_profile())
            || self.steering.intents.get(task).is_none_or(|i| i.attempt != intent.attempt)
        {
            return Err(changed());
        }
        let mut next = if received { delivered(q, &m.id) } else { refused(q, &m.id, reason, false) };
        if intent.phase == SteerPhase::Unverified && !next.items.is_empty() {
            next.hold = Some(Hold::Failed);
        }
        if m.sent_at.is_none() {
            // Refus avant le RPC. Même si la levée de réservation échoue,
            // le disque prouve que rien n'est parti et impose une relecture.
            if received { return Err(changed()) }
            self.change_or_fail(task, cx, |_| next);
        } else {
            self.save_guide_queue(task, next, cx)?;
        }
        self.steering.intents.remove(task);
        self.steering.journals.remove(&intent.attempt);
        self.steering.notices.remove(task);
        if received && intent.phase == SteerPhase::Sending {
            self.pump(task, false, cx).detach();
        }
        Ok(())
    }

    pub(in crate::store::queue) fn forget_queued_steers(&mut self) {
        for intent in self.steering.intents.values().filter(|i| i.queued_id.is_some()) {
            self.rt.steer.in_flight.remove(&intent.attempt);
            self.steering.journals.remove(&intent.attempt);
        }
        self.steering.intents.retain(|_, i| i.queued_id.is_none());
    }

    pub(in crate::store::queue) fn restore_queued_steers(&mut self, cx: &mut Context<Self>) {
        if self.queue_access().is_err() { return }
        let Some(profile) = self.connected_profile().map(str::to_owned) else { return };
        let scope = self.draft_profile();
        let mut restored = false;
        let mut interrupted = Vec::new();
        for (task, q) in &self.queues {
            for m in &q.items {
                let QueueState::Guiding { turn, attempt } = m.state else { continue };
                if m.draft.as_ref().is_none_or(|d| d.profile != scope) || m.bash != self.is_bash()
                    || self.steering.intents.contains_key(task) { continue }
                let Some(at) = m.sent_at else {
                    // À chaud la file est déjà en mémoire. La lecture
                    // interrompue n'a pas franchi l'étape d'envoi.
                    interrupted.push(task.clone());
                    continue;
                };
                let reason = tr("The window closed or the link dropped. Check whether the turn received the queued instruction.",
                    "La fenêtre s’est fermée ou le lien s’est coupé. Vérifie si le tour a reçu la consigne de la file.");
                self.steering.intents.insert(task.clone(), SteerIntent {
                    queued_id: Some(m.id.clone()), attempt: attempt_key(attempt), engine: m.engine.clone().unwrap_or_default(),
                    task_id: task.clone(), turn, profile: profile.clone(), at,
                    text: m.text.clone(), phase: SteerPhase::Unverified, reason: Some(reason.into()),
                });
                restored = true;
            }
        }
        for task in interrupted {
            self.change_or_fail(&task, cx, crate::compose::queue::restored);
        }
        if restored { self.changed_volatile(cx); }
    }
}
