//! US02 · Décider sur la version exacte d'un plan. Une opération distincte des cartes
//! d'autorisation et de la Mission : la tâche et le `planId` désignent une version, que le
//! journal (`plan.proposed`, puis `turn.finished` sur sa révision) dit encore courante. Toutes
//! les vues partagent la proposition, la note et le verrou. Une réponse perdue se vérifie au
//! journal, jamais par un nouvel envoi.

use futures::FutureExt;
use inser_core::i18n::tr;
use inser_core::tr_format;

use super::super::*;
use crate::persist::storage;

mod messages;

#[cfg(test)]
mod reprise;

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedPlan {
    version: u8,
    note: String,
    pending: Option<PendingPlan>,
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct PendingPlan {
    id: String,
    approval: bool,
    acknowledged: bool,
}

// Deux clés internes disjointes par tâche. Une saisie, même vide ou identique
// à une ancienne note, prime sur la copie relue jusqu’à sa sauvegarde.
fn draft_note_key(id: &str) -> String {
    format!("draft:{id}")
}

fn saved_note_key(id: &str) -> String {
    format!("saved:{id}")
}

fn plan_unreadable() -> String {
    tr(
        "Plan recovery data can’t be read. The original has been kept.",
        "Les données de reprise du plan sont illisibles. L’original est conservé.",
    )
    .into()
}
use crate::thread::goal_words::session_refusal;
use crate::harness::contract::{EMPTY_FEEDBACK, PLAN_APPROVAL, PLAN_FEEDBACK, PREVIOUS_PLAN};

/// Ce que la lecture d'une proposition demande au journal (16 types au plus).
const PLAN_KINDS: [&str; 12] = [
    "turn.queued_by_user",
    "turn.admission_failed",
    "plan.proposed",
    "question.asked",
    "turn.started",
    "turn.finished",
    "checkpoint.restore_started",
    "checkpoint.restored",
    "task.rebased",
    "task.engine_changed",
    "task.mode_changed",
    "task.created",
];

/// Assez pour la dernière proposition et ce qui la suit ; au-delà, elle est périmée.
const PLAN_READ_LIMIT: u32 = 500;

/// Un événement qui rend périmée toute proposition antérieure.
fn invalidates(kind: &str) -> Option<PlanStale> {
    Some(match kind {
        "turn.started" => PlanStale::TurnStarted,
        "checkpoint.restore_started" | "checkpoint.restored" => PlanStale::Restored,
        "task.rebased" => PlanStale::Rebased,
        "task.engine_changed" => PlanStale::EngineChanged,
        "task.mode_changed" => PlanStale::ModeChanged,
        _ => return None,
    })
}

/// Ce que devient une décision sur `plan_id` : ses admissions, dans l'ordre, chacune avec l'échec
/// qui l'a retirée avant son tour. Un harness plus ancien ne les marque pas : aucune.
fn decisions<'a>(events: &'a [JournalEvent], plan_id: &str) -> Vec<(&'a JournalEvent, Option<&'a JournalEvent>)> {
    let admission = |e: &'a JournalEvent| e.payload.get("admissionId").and_then(serde_json::Value::as_str);
    events
        .iter()
        .filter(|e| {
            e.kind == "turn.queued_by_user" && e.payload.get("decision").and_then(|d| d.get("plan")?.as_str()) == Some(plan_id)
        })
        .map(|decided| {
            let failed = events
                .iter()
                .find(|e| e.kind == "turn.admission_failed" && e.seq > decided.seq && admission(e) == admission(decided));
            (decided, failed)
        })
        .collect()
}

/// Ce qu'une admission de décision a décidé : l'approbation seule donne un autre mode que Plan.
fn decided_kind(admission: &JournalEvent) -> PlanDecisionKind {
    match admission.payload.get("permissionMode").and_then(serde_json::Value::as_str) {
        Some("auto") => PlanDecisionKind::Approve,
        _ => PlanDecisionKind::KeepPlanning,
    }
}

impl From<PlanDecisionKind> for PlanRecorded {
    fn from(kind: PlanDecisionKind) -> Self {
        match kind {
            PlanDecisionKind::Approve => Self::Approved,
            PlanDecisionKind::KeepPlanning => Self::KeptPlanning,
        }
    }
}

/// La raison d'un échec, en une phrase : traduite si elle est connue.
fn reason_of(failed: &JournalEvent) -> String {
    let text = failed.payload.get("reason").and_then(serde_json::Value::as_str).unwrap_or_default().trim();
    let said = session_refusal(text).map_or_else(|| text.to_string(), String::from);
    if said.is_empty() {
        return tr("unknown reason.", "raison inconnue.").into();
    }
    if said.ends_with(['.', '!', '?']) { said } else { format!("{said}.") }
}

/// Un refus connu de `harness_plan_decide` : rien n'a été enregistré.
fn plan_refusal(error: &str) -> Option<String> {
    Some(match error.trim() {
        "the proposed plan is unknown or has been superseded" => tr(
            "A newer plan replaced this one. Read it before deciding: nothing was carried over.",
            "Un plan plus récent a remplacé celui-ci. Relis-le avant de décider : rien n’a été reporté.",
        ),
        "the proposed plan is no longer current" => tr(
            "The session moved on since this plan. Ask for a new one.",
            "La session a avancé depuis ce plan. Demandes-en un nouveau.",
        ),
        "the task revision changed after the plan was proposed" => tr(
            "The session’s files changed since this plan. Ask for a new one.",
            "Les fichiers de la session ont changé depuis ce plan. Demandes-en un nouveau.",
        ),
        "the approved mode exceeds this task's permission ceiling" => tr(
            "This session can’t switch to Auto. The plan stays as it is.",
            "Cette session ne peut pas passer en Auto. Le plan reste tel quel.",
        ),
        "the idempotency key was already used for another request" => tr(
            "Another decision on this plan was recorded first. Nothing more was sent.",
            "Une autre décision sur ce plan a été enregistrée d’abord. Rien d’autre n’a été envoyé.",
        ),
        other => session_refusal(other)?,
    }
    .into())
}

fn sorted(events: &[JournalEvent]) -> Vec<JournalEvent> {
    let mut events = events.to_vec();
    events.sort_by_key(|e| e.seq);
    events
}

/// La décision que retient le premier tour après la proposition `at` (index dans `events` triés).
fn feedback<'a>(message: &'a str, proposal: &str) -> Option<&'a str> {
    message
        .strip_prefix(PLAN_FEEDBACK)?
        .strip_suffix(proposal)?
        .strip_suffix(PREVIOUS_PLAN)
        .filter(|text| !text.trim().is_empty())
}

fn feedback_sent(events: &[JournalEvent], plan_id: &str, note: &str) -> bool {
    let events = sorted(events);
    let Some(at) = events
        .iter()
        .rposition(|e| ProposedPlan::from_event(e).is_some_and(|p| p.plan_id == plan_id))
    else {
        return false;
    };
    let Some(proposal) = events[at]
        .payload
        .get("text")
        .and_then(serde_json::Value::as_str)
    else {
        return false;
    };
    let Some(started) = events[at + 1..].iter().find(|e| e.kind == "turn.started") else { return false };
    let text = |key: &str| started.payload.get(key).and_then(serde_json::Value::as_str);
    let note = if note.trim().is_empty() { EMPTY_FEEDBACK } else { note.trim() };
    match text("consigne") {
        Some(consigne) => feedback(consigne, proposal) == Some(note),
        // Un plan long : le harness coupe la charge, la note en est le début.
        None => serde_json::to_string(&format!("{PLAN_FEEDBACK}{note}{PREVIOUS_PLAN}"))
            .is_ok_and(|sent| text("truncated").is_some_and(|cut| cut.contains(sent.trim_end_matches('"')))),
    }
}

fn recorded_after(events: &[JournalEvent], at: usize) -> Option<PlanRecorded> {
    let proposal = ProposedPlan::from_event(&events[at])?;
    if events.iter().any(|e| e.task_id != proposal.task_id) {
        return None;
    }
    for (i, e) in events.iter().enumerate().skip(at + 1) {
        match e.kind.as_str() {
            "turn.started" => {
                let message = e
                    .payload
                    .get("consigne")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default();
                if e.turn != proposal.turn.checked_add(1) {
                    return Some(PlanRecorded::Other);
                }
                // Le tour nomme l'admission de la décision : son texte, coupé si le plan est
                // long, ne sert qu'aux harness qui ne la marquent pas.
                let of = |e: &JournalEvent| e.payload.get("admissionId").and_then(serde_json::Value::as_str).map(str::to_owned);
                let started_by = of(e).filter(|id| !id.is_empty());
                if let Some((admission, _)) = decisions(&events[..i], &proposal.plan_id).into_iter().find(|(d, _)| started_by.is_some() && of(d) == started_by) {
                    return Some(decided_kind(admission).into());
                }
                return Some(match journaled_mode(&events[..i]) {
                    Some(PermissionMode::Auto)
                        if message.strip_prefix(PLAN_APPROVAL) == Some(proposal.text.as_str()) =>
                    {
                        PlanRecorded::Approved
                    }
                    Some(PermissionMode::Plan) if feedback(message, &proposal.text).is_some() => {
                        PlanRecorded::KeptPlanning
                    }
                    _ => PlanRecorded::Other,
                });
            }
            // Une autre proposition, ou un retour en arrière : le tour suivant ne la tranche pas.
            "plan.proposed"
            | "checkpoint.restore_started"
            | "checkpoint.restored"
            | "task.rebased"
            | "task.engine_changed" => return None,
            _ => {}
        }
    }
    None
}

/// La dernière proposition du journal et ce qu'elle attend (pur). La dernière seule compte : une
/// plus récente, même illisible, remplace les précédentes.
pub fn plan_reading(events: &[JournalEvent]) -> PlanReading {
    let events = sorted(events);
    let Some(at) = events.iter().rposition(|e| e.kind == "plan.proposed") else {
        return PlanReading { messages: messages::verified(&events), ..Default::default() };
    };
    let Some(plan) = ProposedPlan::from_event(&events[at]) else {
        return PlanReading {
            unreadable: true,
            ..PlanReading::default()
        };
    };
    if events.iter().any(|e| e.task_id != plan.task_id) {
        return PlanReading {
            unreadable: true,
            ..PlanReading::default()
        };
    }
    let after = &events[at + 1..];
    let decided = decisions(&events, &plan.plan_id);
    let last = decided.last().filter(|_| !after.iter().any(|e| e.kind == "turn.started"));
    let waiting = last.filter(|(_, failed)| failed.is_none()).map(|(admission, _)| decided_kind(admission));
    let failed = last.and_then(|(_, failed)| *failed).map(reason_of);
    // Une décision change le mode avant son tour : ce changement est le sien, comme son retour
    // en arrière quand le tour n'a pas démarré. Il ne périme pas le plan.
    let its_own = |e: &JournalEvent| {
        e.kind == "task.mode_changed"
            && decided.iter().any(|(admission, failed)| e.seq > admission.seq && failed.is_none_or(|f| e.seq < f.seq))
    };
    let finished = after.iter().any(|e| {
        e.kind == "turn.finished"
            && e.turn == Some(plan.turn)
            && e.payload
                .get("checkpoint")
                .and_then(serde_json::Value::as_str)
                == Some(plan.revision.as_str())
    });
    let stale = after
        .iter()
        .filter(|e| !its_own(e))
        .find_map(|e| invalidates(&e.kind))
        .or((!finished).then_some(PlanStale::NotFinished))
        .or((waiting.is_none() && journaled_mode(&events) != Some(PermissionMode::Plan))
            .then_some(PlanStale::NotPlanMode));
    let recorded = recorded_after(&events, at);
    PlanReading {
        messages: messages::verified(&events),
        latest: Some(plan),
        stale,
        recorded,
        waiting,
        failed,
        unreadable: false,
    }
}

/// La décision retenue pour la version `plan_id`, même remplacée depuis (pur).
pub fn recorded_decision(events: &[JournalEvent], plan_id: &str) -> Option<PlanRecorded> {
    let events = sorted(events);
    let at = events
        .iter()
        .rposition(|e| ProposedPlan::from_event(e).is_some_and(|p| p.plan_id == plan_id))?;
    recorded_after(&events, at)
}

fn expected(kind: PlanDecisionKind) -> PlanRecorded {
    match kind {
        PlanDecisionKind::Approve => PlanRecorded::Approved,
        PlanDecisionKind::KeepPlanning => PlanRecorded::KeptPlanning,
    }
}

#[cfg(all(test, target_os = "macos"))]
#[derive(Default)]
struct PlanWrites {
    attempts: Cell<usize>,
    without_role: Cell<usize>,
}

#[cfg(all(test, target_os = "macos"))]
impl Global for PlanWrites {}

impl AgentsStore {
    #[cfg(all(test, target_os = "macos"))]
    pub(crate) fn count_plan_writes(cx: &mut App) {
        cx.set_global(PlanWrites::default());
    }

    #[cfg(all(test, target_os = "macos"))]
    pub(crate) fn plan_writes(cx: &App) -> (usize, usize) {
        let writes = cx.global::<PlanWrites>();
        (writes.attempts.get(), writes.without_role.get())
    }

    fn write_plan_file(&self, key: &str, value: Option<&str>, cx: &App) -> Result<(), String> {
        #[cfg(all(test, target_os = "macos"))]
        if let Some(writes) = cx.try_global::<PlanWrites>() {
            writes.attempts.set(writes.attempts.get() + 1);
            if self.read_only_service().is_some() {
                writes.without_role.set(writes.without_role.get() + 1);
            }
        }
        let store = storage(cx);
        match value {
            Some(text) => store.set(key, text),
            None => store.remove(key),
        }
    }

    // En cas de coupure, la portée du dernier lien démontré reste celle de la note.
    pub(in crate::store) fn select_plan_profile(&mut self) {
        let profile = self.draft_profile();
        if self.rt.plan_profile.as_ref().is_some_and(|p| p != &profile) {
            self.plans.clear();
            self.plan_notes.clear();
            self.rt.plan_files.clear();
            self.rt.plan_reads.clear();
        }
        self.rt.plan_profile = Some(profile);
    }

    /// Le journal sera relu ensuite, avant attestation. Un échec garde
    /// l'ancien rôle de référence pour refaire la lecture au prochain essai.
    pub(in crate::store) fn recheck_plan_role(&mut self, cx: &App) -> Result<(), String> {
        let writer = self.service_link.map(|link| link.writer);
        if let (Some(before), Some(now)) = (self.rt.plan_writer, writer) && before != now {
            for id in self.rt.plan_files.keys().cloned().collect::<Vec<_>>() {
                let previous = self.read_plan_file(&id, cx)?;
                self.rt.plan_files.insert(id, Ok(previous));
            }
        }
        self.rt.plan_writer = writer;
        Ok(())
    }

    pub(in crate::store) fn plan_key(&self, id: &str) -> String {
        let scope = self
            .rt
            .plan_profile
            .clone()
            .unwrap_or_else(|| self.draft_profile());
        format!(
            "inser.agents.plan.{scope}.{}",
            crate::compose::excerpts::digest(id)
        )
    }

    pub(in crate::store) fn restore_plan(&mut self, id: &str, cx: &App) {
        if self.rt.plan_files.contains_key(id) {
            return;
        }
        let previous = self.read_plan_file(id, cx);
        if let Err(message) = &previous {
            self.plans.entry(id.into()).or_default().notice = Some(message.clone());
        }
        self.rt.plan_files.insert(id.into(), previous);
    }

    fn read_plan_file(&mut self, id: &str, cx: &App) -> Result<Option<String>, String> {
        let raw = storage(cx).try_get(&self.plan_key(id)).map_err(|_| plan_unreadable())?;
        let saved = raw.as_deref().map(serde_json::from_str::<SavedPlan>).transpose().map_err(|_| plan_unreadable())?;
        if saved.as_ref().is_some_and(|s| s.version != 1 || s.pending.as_ref().is_some_and(|p| !valid_plan_id(&p.id))) {
            return Err(plan_unreadable());
        }
        let reloading = self.rt.plan_files.contains_key(id);
        let (note, pending) = saved.map(|s| (s.note, s.pending)).unwrap_or_default();
        self.set_saved_plan_note(id, note);
        if let Some(p) = pending {
            self.plans.entry(id.into()).or_default().attempt = Some(PlanAttempt {
                plan_id: p.id,
                kind: if p.approval { PlanDecisionKind::Approve } else { PlanDecisionKind::KeepPlanning },
                phase: if p.acknowledged { PlanPhase::Accepted } else { PlanPhase::Unconfirmed { checked: false } },
                error: None,
            });
        } else if reloading && let Some(slot) = self.plans.get_mut(id) {
            slot.attempt = None;
        }
        Ok(raw)
    }

    fn set_saved_plan_note(&mut self, id: &str, note: String) {
        if note.is_empty() {
            self.plan_notes.remove(&saved_note_key(id));
        } else {
            self.plan_notes.insert(saved_note_key(id), note);
        }
    }

    fn save_plan(&mut self, id: &str, cx: &App) -> Result<(), String> {
        // Sans droit d’écriture, garder la saisie et la copie brute du disque.
        if self.read_only_service().is_some() {
            return Ok(());
        }
        let previous = self
            .rt
            .plan_files
            .get(id)
            .ok_or_else(plan_unreadable)?
            .as_ref()
            .map_err(Clone::clone)?;
        let key = self.plan_key(id);
        let store = storage(cx);
        let entry = SavedPlan {
            version: 1,
            note: self.plan_note(id).to_owned(),
            pending: self
                .plans
                .get(id)
                .and_then(|slot| slot.attempt.as_ref())
                .map(|a| PendingPlan {
                    id: a.plan_id.clone(),
                    approval: a.kind == PlanDecisionKind::Approve,
                    acknowledged: a.phase == PlanPhase::Accepted,
                }),
        };
        let next = if entry.note.is_empty() && entry.pending.is_none() {
            None
        } else {
            Some(serde_json::to_string(&entry).map_err(|_| plan_unreadable())?)
        };
        let changed = tr(
            "Another window changed the saved plan. Reopen this session.",
            "Une autre fenêtre a modifié le plan enregistré. Rouvre cette session.",
        );
        if store.try_get(&key).map_err(|_| plan_unreadable())? != *previous {
            return Err(changed.into());
        }
        if *previous != next {
            self.write_plan_file(&key, next.as_deref(), cx).map_err(|e| {
                tr_format!(
                    "Plan note or decision could not be saved ({e}).",
                    "Échec de l’enregistrement de la note ou de la décision ({e})."
                )
            })?;
            self.rt.plan_files.insert(id.into(), Ok(next));
        }
        if let Some(note) = self.plan_notes.remove(&draft_note_key(id)) {
            self.set_saved_plan_note(id, note);
        }
        Ok(())
    }

    pub(in crate::store) fn forget_plan(&mut self, id: &str, cx: &mut Context<Self>) {
        self.rt.plan_reads.remove(id);
        self.plans.remove(id);
        self.plan_notes.remove(&draft_note_key(id));
        self.plan_notes.remove(&saved_note_key(id));
        if self.read_only_service().is_none()
            && let Err(e) = self.write_plan_file(&self.plan_key(id), None, cx)
        {
            Self::toast(
                cx,
                tr_format!(
                    "The local note could not be removed ({e}).",
                    "La note locale n’a pas pu être retirée ({e})."
                ),
                Tone::Warning,
            );
        }
        self.rt.plan_files.remove(id);
    }

    pub fn plan(&self, task_id: &str) -> Option<&PlanSlot> {
        self.plans.get(task_id)
    }

    /// La note de révision, partagée par les vues ; elle reste après un remplacement ou une coupure.
    pub fn plan_note(&self, task_id: &str) -> &str {
        self.plan_notes.get(&draft_note_key(task_id))
            .or_else(|| self.plan_notes.get(&saved_note_key(task_id)))
            .map_or("", String::as_str)
    }

    pub fn set_plan_note(&mut self, task_id: &str, text: String, cx: &mut Context<Self>) {
        self.restore_plan(task_id, cx);
        if self.plan_note(task_id) == text {
            return;
        }
        self.plan_notes.insert(draft_note_key(task_id), text);
        if let Err(reason) = self.save_plan(task_id, cx) {
            self.plan_notice(task_id, reason, cx);
        }
        self.changed_volatile(cx);
    }

    /// La version `plan_id` attend une décision, ici et maintenant, et aucune autre n'est en vol.
    pub fn plan_decidable(&self, task_id: &str, plan_id: &str) -> bool {
        self.plan_decision_offered()
            && !self.edit_unsettled(task_id)
            && !self.rt.plan_files.get(task_id).is_some_and(Result::is_err)
            && self
                .tasks
                .get(task_id)
                .is_some_and(|t| t.state == TaskState::Idle || (self.session_closed(task_id) && self.dormant_decisions_offered()))
            && !self.echoes.contains_key(task_id)
            && self.plans.get(task_id).is_some_and(|slot| {
                slot.current().is_some_and(|p| p.plan_id == plan_id)
                    && slot
                        .attempt
                        .as_ref()
                        .is_none_or(|a| a.phase == PlanPhase::Unconfirmed { checked: true })
            })
    }

    /// « Approuver et passer en Auto » sur la version lue : jamais de note.
    pub fn approve_plan(
        &mut self,
        task_id: &str,
        plan_id: &str,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        self.decide_plan(task_id, plan_id, PlanDecisionKind::Approve, cx)
    }

    /// « Continuer à planifier » sur la version lue, avec la note s'il y en a une ; jamais de mode.
    pub fn keep_planning(
        &mut self,
        task_id: &str,
        plan_id: &str,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        self.decide_plan(task_id, plan_id, PlanDecisionKind::KeepPlanning, cx)
    }

    fn plan_notice(&mut self, task_id: &str, notice: String, cx: &mut Context<Self>) {
        self.plans.entry(task_id.to_string()).or_default().notice = Some(notice);
        self.changed_volatile(cx);
    }

    fn decide_plan(
        &mut self,
        task_id: &str,
        plan_id: &str,
        kind: PlanDecisionKind,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        self.restore_plan(task_id, cx);
        if !self.plan_decision_offered() {
            if self.plans.contains_key(task_id) {
                let notice = tr(
                    "Plan decisions are unavailable on this connection. Nothing was sent.",
                    "La décision sur un plan est indisponible sur cette connexion. Rien n’a été envoyé.",
                );
                self.plan_notice(task_id, notice.into(), cx);
            }
            return Task::ready(());
        }
        // Une décision en vol ou à vérifier verrouille toutes les vues, sans autre message.
        if self
            .plans
            .get(task_id)
            .and_then(|s| s.attempt.as_ref())
            .is_some_and(|a| a.phase != PlanPhase::Unconfirmed { checked: true })
        {
            return Task::ready(());
        }
        if !self.plan_decidable(task_id, plan_id) {
            let notice = tr(
                "This plan version is no longer awaiting a decision. Review the current version.",
                "Cette version du plan n’attend plus de décision. Relis la version actuelle.",
            );
            self.plan_notice(task_id, notice.into(), cx);
            self.refresh_plan(task_id, cx).detach();
            return Task::ready(());
        }
        let decision = match kind {
            PlanDecisionKind::Approve => PlanDecision::Approve,
            PlanDecisionKind::KeepPlanning => match PlanNote::parse(self.plan_note(task_id)) {
                Ok(note) => PlanDecision::KeepPlanning { note },
                Err(reason) => {
                    self.plan_notice(task_id, reason, cx);
                    return Task::ready(());
                }
            },
        };
        let slot = self.plans.entry(task_id.to_string()).or_default();
        slot.attempt = Some(PlanAttempt {
            plan_id: plan_id.to_string(),
            kind,
            phase: PlanPhase::Sending,
            error: None,
        });
        slot.notice = None;
        if let Err(reason) = self.save_plan(task_id, cx) {
            self.plans.entry(task_id.into()).or_default().attempt = None;
            self.plan_notice(task_id, reason, cx);
            return Task::ready(());
        }
        self.changed_volatile(cx);
        let generation = self.rt.generation;
        let mut call = ProposedPlanDecisionCall::new(task_id, plan_id, decision);
        call.attended = self.dormant_decisions_offered().then_some(true);
        let call = Self::client(cx).decide_plan(call);
        let (task_id, plan_id) = (task_id.to_string(), plan_id.to_string());
        cx.spawn(async move |this, cx| {
            let result = call.await;
            let _ = this.update(cx, |s, cx| {
                // Un lien perdu entre-temps a déjà rendu la décision « à vérifier ».
                if s.rt.generation != generation {
                    return;
                }
                let Some(slot) = s.plans.get_mut(&task_id) else {
                    return;
                };
                let Some(attempt) = slot
                    .attempt
                    .as_mut()
                    .filter(|a| a.plan_id == plan_id && a.phase == PlanPhase::Sending)
                else {
                    return;
                };
                match result {
                    Ok(()) => attempt.phase = PlanPhase::Accepted,
                    // Refusé avant d'être enregistré : la relecture montre le plan tel qu'il est.
                    Err(error) if plan_refusal(&error).is_some() => {
                        slot.attempt = None;
                        slot.notice = plan_refusal(&error);
                    }
                    Err(error) => {
                        let error = tr_format!("Decision unconfirmed ({error}).", "Décision non confirmée ({error}).");
                        attempt.phase = PlanPhase::Unconfirmed { checked: false };
                        slot.notice = Some(tr_format!(
                            "{error} Checking the log before any new decision.",
                            "{error} Vérification du journal avant toute nouvelle décision."
                        ));
                        attempt.error = Some(error);
                    }
                }
                if let Err(reason) = s.save_plan(&task_id, cx) {
                    s.plan_notice(&task_id, reason, cx);
                }
                s.changed_volatile(cx);
                s.refresh_plan(&task_id, cx).detach();
            });
        })
    }

    /// Une session dont une proposition peut exister : déjà suivie, en Plan, ou de mode inconnu.
    fn plan_watched(&self, task_id: &str) -> bool {
        self.plans.contains_key(task_id)
            || self
                .meta
                .get(task_id)
                .and_then(|m| m.mode)
                .is_none_or(|m| m == PermissionMode::Plan)
    }

    /// Relit la dernière proposition et ce qui l'a suivie au journal.
    pub fn refresh_plan(&mut self, task_id: &str, cx: &mut Context<Self>) -> Task<()> {
        if !self.plan_readable() || !self.tasks.contains_key(task_id) {
            return Task::ready(());
        }
        self.rt.next_plan_read += 1;
        let ticket = self.rt.next_plan_read;
        let key = task_id.to_string();
        let generation = self.rt.generation;
        let read = Self::client(cx).journal(JournalCall {
            limit: PLAN_READ_LIMIT,
            kinds: Some(PLAN_KINDS.map(String::from).to_vec()),
            task_id: Some(task_id.to_string()),
            ..Default::default()
        });
        let task_id = task_id.to_string();
        let task = cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |s, cx| {
                if s.rt.generation != generation
                    || s.rt.plan_reads.get(&task_id).map(|r| r.0) != Some(ticket)
                    || !s.tasks.contains_key(&task_id)
                    || !s.plan_readable()
                {
                    return;
                }
                s.rt.plan_reads.remove(&task_id);
                if s.reading_service() {
                    let reason = match &result {
                        Err(reason) => Some(reason.clone()),
                        Ok(events) if events.iter().any(|e| e.task_id != task_id) || plan_reading(events).unreadable =>
                            Some(tr("Incomplete plan log. Reconnect.", "Journal du plan incomplet. Reconnecte-toi.").into()),
                        _ => None,
                    };
                    if let Some(reason) = reason {
                        s.lose(reason, None, cx);
                        return;
                    }
                }
                // Illisible : la décision reste « à vérifier », rien n'est déduit d'une absence.
                match result {
                    Ok(events) if events.iter().all(|e| e.task_id == task_id) => {
                        s.apply_plan_events(&task_id, &events, cx)
                    }
                    _ if s.plans.contains_key(&task_id) => {
                        let slot = s.plans.get_mut(&task_id).expect("plan chargé");
                        if let Some(reading) = &mut slot.reading {
                            reading.unreadable = true;
                        }
                        s.plan_notice(
                            &task_id,
                            tr(
                                "Can’t check this plan. Refresh the log before deciding.",
                                "Plan invérifiable. Relis le journal avant de décider.",
                            )
                            .into(),
                            cx,
                        );
                    }
                    _ => {}
                }
            });
        }).shared();
        self.rt.plan_reads.insert(key, (ticket, task.clone()));
        cx.spawn(async move |_, _| task.await)
    }

    fn apply_plan_events(
        &mut self,
        task_id: &str,
        events: &[JournalEvent],
        cx: &mut Context<Self>,
    ) {
        self.restore_plan(task_id, cx);
        let reading = plan_reading(events);
        if reading.latest.is_none() && !reading.unreadable && !self.plans.contains_key(task_id) {
            if !reading.messages.is_empty() {
                self.plans.entry(task_id.to_owned()).or_default().reading = Some(reading);
                self.changed_volatile(cx);
            }
            return;
        }
        let closed = self.session_closed(task_id);
        // L'explication d'un refus ou d'un remplacement reste, même sur la version suivante,
        // jusqu'à la prochaine décision.
        let slot = self.plans.entry(task_id.to_string()).or_default();
        let mut resolved = None;
        let mut confirmed_note = None;
        if let Some(attempt) = slot.attempt.as_mut() {
            if let Some(recorded) = recorded_decision(events, &attempt.plan_id) {
                // La décision enregistrée fait foi, qu'elle vienne de cette fenêtre ou d'une autre.
                if recorded != expected(attempt.kind) {
                    slot.notice = Some(
                        tr(
                            "Another decision on this plan was recorded first. Nothing more was sent.",
                            "Une autre décision sur ce plan a été enregistrée d’abord. Rien d’autre n’a été envoyé.",
                        )
                        .into(),
                    );
                }
                resolved = Some((attempt.kind, recorded));
                if recorded == PlanRecorded::KeptPlanning
                    && attempt.kind == PlanDecisionKind::KeepPlanning
                {
                    confirmed_note = Some(attempt.plan_id.clone());
                }
                slot.attempt = None;
            } else if reading
                .current()
                .is_none_or(|p| p.plan_id != attempt.plan_id)
            {
                // Remplacée ou périmée sans suite : rien n'est reporté sur une autre version.
                if attempt.phase != PlanPhase::Sending {
                    slot.attempt = None;
                    slot.notice = Some(
                        tr(
                            "This plan was replaced or is no longer awaiting a decision. Nothing was carried over to the new version.",
                            "Ce plan a été remplacé ou n’attend plus de décision. Rien n’a été reporté sur la nouvelle version.",
                        )
                        .into(),
                    );
                }
            } else if attempt.phase != PlanPhase::Sending
                && (reading.failed.is_some() || (reading.waiting.is_some() && closed))
            {
                // L'admission peut précéder la réouverture. Si le tour démarre plus tard,
                // il faut encore pouvoir reconnaître la note envoyée pour cette version.
                // Dans l'intervalle, la carte explique l'attente et permet de redécider.
                if reading.failed.is_none()
                    && reading.waiting == Some(PlanDecisionKind::KeepPlanning)
                    && attempt.kind == PlanDecisionKind::KeepPlanning
                {
                    attempt.phase = PlanPhase::Unconfirmed { checked: true };
                    attempt.error = None;
                } else {
                    slot.attempt = None;
                }
                slot.notice = None;
            } else if let PlanPhase::Unconfirmed { checked } = &mut attempt.phase
                && reading.waiting.is_none()
            {
                *checked = true;
                let nothing = tr(
                    "The log shows no follow-up to this decision. You can decide again.",
                    "Le journal ne montre aucune suite à cette décision. Tu peux décider de nouveau.",
                );
                slot.notice = Some(match attempt.error.as_deref() {
                    Some(error) => format!("{} {nothing}", error.trim_end()),
                    None => nothing.into(),
                });
            }
        }
        let decided = reading.recorded.is_some() || resolved.is_some();
        slot.reading = Some(reading);
        // Le journal confirme la note enregistrée, jamais une retouche locale.
        if let Some(id) = confirmed_note
            && let Some(note) = self.plan_notes.get(&saved_note_key(task_id))
            && feedback_sent(events, &id, note)
        {
            self.plan_notes.remove(&saved_note_key(task_id));
        }
        // La décision a changé le mode tenu par le harness : le compositeur le montre.
        if decided && let Some(mode) = journaled_mode(events) {
            self.meta.entry(task_id.to_string()).or_default().mode = Some(mode);
            if self.mode_choice.get(task_id) == Some(&mode) {
                self.mode_choice.remove(task_id);
            }
        }
        if let Err(reason) = self.save_plan(task_id, cx) {
            self.plan_notice(task_id, reason, cx);
        }
        self.changed_volatile(cx);
    }

    /// Une update qui peut proposer, remplacer ou périmer un plan : relu au journal. Un tour qui
    /// part verrouille aussitôt la proposition, avant même la relecture.
    pub(in crate::store) fn observe_plan(&mut self, u: &Update, cx: &mut Context<Self>) {
        if !self.plan_readable() {
            return;
        }
        let task_id = match u {
            Update::Status { task_id, state, .. } => {
                if matches!(state, TaskState::Starting | TaskState::Running)
                    && let Some(reading) =
                        self.plans.get_mut(task_id).and_then(|s| s.reading.as_mut())
                    && reading.latest.is_some()
                    && reading.stale.is_none()
                {
                    reading.stale = Some(PlanStale::TurnStarted);
                    self.changed_volatile(cx);
                }
                task_id
            }
            Update::TranscriptChanged { task_id, .. } => task_id,
            Update::Entries { task_id, entries, .. } if messages::to_check(entries) => {
                self.refresh_plan(task_id, cx).detach();
                return;
            }
            Update::Entries {
                task_id, entries, ..
            } if entries.iter().flat_map(|e| &e.content).any(|b| match b {
                Block::Plan { .. } => true,
                Block::Notice { kind, .. } => PLAN_KINDS.contains(&kind.as_str()),
                _ => false,
            }) =>
            {
                task_id
            }
            _ => return,
        };
        if self.plan_watched(task_id) {
            let task_id = task_id.clone();
            self.refresh_plan(&task_id, cx).detach();
        }
    }

    /// Le transcript d'une session vient d'être relu (connexion, retour) : sa proposition aussi.
    pub(in crate::store) fn reread_plan(&mut self, task_id: &str, cx: &mut Context<Self>) {
        // À la réouverture, une approbation peut déjà avoir basculé la session en Auto.
        if (self.plan_watched(task_id) || messages::to_check(self.entries_of(task_id))) && !self.rt.plan_reads.contains_key(task_id) {
            self.refresh_plan(task_id, cx).detach();
        }
    }

    /// Le lien est perdu ou remplacé : une décision en vol devient « à vérifier » ; la note et la
    /// décision restent pour être relues au retour. `forget` : les lectures du lien partent aussi.
    pub(in crate::store) fn suspend_plans(&mut self, forget: bool) {
        self.rt.plan_reads.clear();
        let lost = tr(
            "Connection lost before confirmation. The log will be checked when the harness is back.",
            "Connexion perdue avant la confirmation. Le journal sera vérifié au retour du harness.",
        );
        self.plans.retain(|_, slot| {
            // Le journal sera relu même si le volet a été remplacé. Une case
            // sans lecture n'offre aucune décision pendant cette attente.
            let pending = slot.current().is_some() || slot.reading.is_none();
            if forget {
                slot.reading = None;
            }
            if let Some(attempt) = slot
                .attempt
                .as_mut()
                .filter(|a| a.phase != PlanPhase::Accepted)
            {
                attempt.phase = PlanPhase::Unconfirmed { checked: false };
                slot.notice = Some(lost.into());
            }
            pending || slot.reading.is_some() || slot.attempt.is_some() || slot.notice.is_some()
        });
    }
}
