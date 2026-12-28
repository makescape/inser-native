//! Réduire le contexte à la demande (US03, `harness_compact`, `compactionProtocol` 1) : une
//! action distincte d'un tour et de la file. Seule une session ouverte au repos se réduit, sur
//! accord explicite (la vue confirme avant d'appeler [`AgentsStore::request_compaction`]).
//!
//! Déroulé, une tentative à la fois par session : la mesure de référence est lue au journal
//! (datée, avec son `seq`) ; rien ne part si elle ne peut pas l'être. Puis `{taskId}` seul part.
//! La réponse (`null`) ne porte aucun nombre : le transcript est relu sans être vidé, et le
//! journal dit si la réduction a eu lieu (`engine.<id>.context_compacted ou runtime.compacted`) et quelle est la
//! première mesure qui la suit. L'écart n'est chiffré qu'entre deux mesures comparables
//! ([`compare_samples`]). Pendant la tentative, aucun message ne part de la file et une seconde
//! réduction est refusée. Refus, réponse perdue ou coupure : le brouillon n'est jamais touché, rien
//! n'est renvoyé seul, et le journal est relu avant toute nouvelle décision.

use inser_core::i18n::tr;
use inser_core::tr_format;

use std::collections::{HashMap, HashSet};

use gpui_kit::{Context, Task};

use super::*;
use crate::harness::HarnessFuture;
use crate::compose::queue::QueueState;
use crate::thread::context_usage::{
    CompactionMark, ContextChange, ContextSample, compaction_kinds, compaction_mark, compare_samples,
    first_sample_after, interrupts_compaction, later_turn_at, latest_sample,
};

mod refusal;
use refusal::Restriction;

#[cfg(test)]
mod tests;

/// Événements relus : les plus récents suffisent à la référence et à la mesure qui suit.
const JOURNAL_LIMIT: u32 = 64;

/// Ce que l'hôte a répondu à `harness_compact`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompactAnswer {
    /// `null` : demande prise en compte.
    Accepted,
    /// Erreur explicite : rien n'a changé d'après l'hôte.
    Refused(String),
    /// Délai dépassé, harness injoignable : l'effet est inconnu.
    Lost(String),
}

/// Le résultat d'une réduction effectuée.
#[derive(Debug, Clone, PartialEq)]
pub struct CompactReport {
    /// La première mesure qui suit la réduction avant tout nouveau tour.
    pub after: Option<ContextSample>,
    /// À défaut, l’heure d’un relevé qui inclut déjà un autre tour.
    pub later_turn_at: Option<i64>,
    /// L'écart, seulement entre deux mesures comparables.
    pub change: ContextChange,
    /// La réduction telle que le journal la garde.
    pub mark: Option<CompactionMark>,
    /// Le journal a été relu après la réponse : sans lui, l'absence de mesure n'est pas prouvée.
    pub log_read: bool,
}

/// Où en est la tentative.
#[derive(Debug, Clone, PartialEq)]
pub enum CompactPhase {
    /// Lecture de la mesure de référence ; rien n'est parti.
    Preparing,
    /// `harness_compact` en vol.
    Sending,
    /// Réponse reçue : transcript et journal relus.
    Reading,
    /// Effet inconnu (réponse perdue, coupure). `checked` : le journal a été relu sur ce lien
    /// sans y trouver la réduction ; une nouvelle décision est alors possible.
    Unverified { reason: String, checked: bool },
    Done(Box<CompactReport>),
    /// Refusée ou non envoyée ; rien n'a changé.
    Failed(String),
}

/// Une demande de réduction et ses deux échantillons datés séparément.
#[derive(Debug, Clone, PartialEq)]
pub struct CompactAttempt {
    pub attempt: u64,
    pub engine: String,
    pub instance: String,
    /// Heure de l'accord (ms).
    pub requested_at: i64,
    /// Le dernier `seq` relu avant l'envoi : rien d'antérieur ne prouve cette réduction.
    pub reference_seq: i64,
    /// La mesure de référence avant la demande ; `None` : indisponible.
    pub before: Option<ContextSample>,
    pub answer: Option<CompactAnswer>,
    pub phase: CompactPhase,
}

impl CompactAttempt {
    /// Une lecture normale de la jauge peut encore compléter ce résultat.
    pub fn awaits_sample(&self) -> bool {
        matches!(&self.phase, CompactPhase::Done(r) if r.mark.is_some() && r.after.is_none() && r.later_turn_at.is_none())
    }

    /// L'appel ou ses relectures sont en cours : file, édition et seconde réduction attendent.
    pub fn in_flight(&self) -> bool {
        matches!(self.phase, CompactPhase::Preparing | CompactPhase::Sending | CompactPhase::Reading)
    }

    /// Une nouvelle réduction attend la fin de celle-ci, ou la relecture de son journal.
    pub fn blocks_another(&self) -> bool {
        self.in_flight() || matches!(self.phase, CompactPhase::Unverified { checked: false, .. })
    }
}

/// Ce que « Réduire le contexte » peut faire maintenant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompactOffer {
    Ready,
    /// Une réduction de cette session est en cours ou reste à vérifier.
    Busy,
    /// Indisponible, avec la raison à montrer.
    Unavailable(String),
}

/// Les réductions des sessions, communes à toutes les fenêtres (store global).
#[derive(Debug, Clone, Default)]
pub struct Compactions {
    pub attempts: HashMap<String, CompactAttempt>,
    /// Réductions prouvées par session : invalide les mesures affichées avant elles.
    pub revisions: HashMap<String, u64>,
}

/// L'état propre au lien.
#[derive(Default)]
pub(in crate::store) struct CompactRuntime {
    next: u64,
    profile: Option<String>,
    /// Tentatives dont l'appel attend sa réponse sur ce lien.
    in_flight: HashSet<u64>,
    /// L'hôte ne connaît pas la méthode malgré son annonce.
    unsupported: bool,
    /// Lié à cette connexion. Un hôte de même version peut changer de moteur.
    restricted: HashMap<String, (CompactTarget, Restriction)>,
}

#[derive(PartialEq, Eq)]
struct CompactTarget {
    engine: String,
    instance: String,
    account: Option<String>,
    model: Option<String>,
}

fn start_fresh() -> &'static str {
    tr(
        "To continue with a fresh context, start a new session.",
        "Pour repartir d’un contexte neuf, commence une nouvelle session.",
    )
}

impl AgentsStore {
    pub(in crate::store) fn select_compaction_profile(&mut self) {
        let profile = self.draft_profile();
        if self.rt.compact.profile.as_ref().is_some_and(|p| p != &profile) {
            self.compaction = Compactions::default();
            self.rt.compact.in_flight.clear();
            self.rt.compact.unsupported = false;
            self.rt.compact.restricted.clear();
        }
        self.rt.compact.profile = Some(profile);
    }

    /// La tentative en cours ou la dernière de `task_id`.
    pub fn compaction(&self, task_id: &str) -> Option<&CompactAttempt> {
        self.compaction.attempts.get(task_id)
    }

    /// Une réduction de `task_id` est en vol : la file et l'édition de l'historique attendent.
    pub fn compaction_in_flight(&self, task_id: &str) -> bool {
        self.compaction(task_id).is_some_and(CompactAttempt::in_flight)
    }

    /// Le nombre de réductions prouvées de `task_id` : une mesure lue avant est caduque.
    pub fn compaction_revision(&self, task_id: &str) -> u64 {
        self.compaction.revisions.get(task_id).copied().unwrap_or_default()
    }

    fn compaction_target(&self, task_id: &str) -> Option<CompactTarget> {
        let task = self.tasks.get(task_id)?;
        Some(CompactTarget {
            engine: task.engine.clone(),
            instance: task.instance.clone(),
            account: task.account.clone(),
            model: self.session_model(task_id, &task.engine),
        })
    }

    /// Un refus propre à ce fil reste expliqué après « Effacer le résultat ».
    /// La langue est celle de la fenêtre au moment de la lecture.
    pub fn compaction_restriction(&self, task_id: &str) -> Option<&'static str> {
        let (target, restriction) = self.rt.compact.restricted.get(task_id)?;
        (self.connected && self.link == HarnessLink::Ready && !self.is_bash() && !self.compaction_in_flight(task_id)
            && self.compaction_target(task_id).as_ref() == Some(target)).then(|| restriction.text())
    }

    /// Pourquoi la session ne peut pas être réduite maintenant (hors tentative en cours).
    fn compaction_blocker(&self, task_id: &str) -> Option<String> {
        if self.edit_unsettled(task_id) {
            return Some(tr("Check the edited thread before compacting.","Vérifie le fil modifié avant de réduire le contexte.").into());
        }
        let Some(task) = self.tasks.get(task_id) else {
            return Some(tr("Unknown session.", "Session inconnue.").into());
        };
        if !self.connected || !matches!(self.link, HarnessLink::Ready) {
            return Some(tr(
                "The harness isn’t connected. Nothing can be reduced right now.",
                "Le harness n’est pas connecté. Rien ne peut être réduit pour l’instant.",
            ).into());
        }
        if self.is_bash() {
            return Some(tr_format!(
                "Bash sessions can’t reduce their context. {}",
                "Les sessions Bash ne peuvent pas réduire leur contexte. {}",
                start_fresh()
            ));
        }
        if !self.compaction_offered() || self.rt.compact.unsupported {
            return Some(tr_format!(
                "This harness doesn’t offer context reduction. {}",
                "Ce harness ne propose pas de réduire le contexte. {}",
                start_fresh()
            ));
        }
        if self.deleting.contains(task_id) {
            return Some(tr("This session is being deleted.", "Cette session est en cours de suppression.").into());
        }
        if matches!(task.state, TaskState::Starting | TaskState::Running) || self.rt.starting.contains(task_id) {
            return Some(tr(
                "A turn is running. Reduce the context once it ends: nothing is interrupted.",
                "Un tour est en cours. Réduis le contexte une fois qu’il est fini : rien n’est interrompu.",
            ).into());
        }
        if task.state != TaskState::Idle {
            return Some(tr_format!(
                "Only an open session at rest can be reduced. {}",
                "Seule une session ouverte au repos peut être réduite. {}",
                start_fresh()
            ));
        }
        if self.pending_requests(task_id) > 0 {
            return Some(tr(
                "A decision is waiting in this thread. Answer it first: nothing is interrupted.",
                "Une décision attend dans ce fil. Réponds-y d’abord : rien n’est interrompu.",
            ).into());
        }
        let queue = self.queues.get(task_id);
        if self.echoes.contains_key(task_id) || self.rt.stop_calls.contains_key(task_id)
            || queue.is_some_and(|q| q.items.iter().any(|m| m.state == QueueState::Flying))
        {
            return Some(tr(
                "A message is being sent. Reduce the context once its turn has ended.",
                "Un message part. Réduis le contexte une fois son tour fini.",
            ).into());
        }
        if queue.is_some_and(|q| q.guiding() || q.items.iter().any(|m| m.state == QueueState::Uncertain)) {
            return Some(tr(
                "A queued message is still unverified. Check it before reducing the context.",
                "Un message de la file reste à vérifier. Vérifie-le avant de réduire le contexte.",
            ).into());
        }
        self.compaction_restriction(task_id).map(str::to_owned)
    }

    /// Ce que « Réduire le contexte » peut faire maintenant, et sinon pourquoi.
    pub fn compaction_offer(&self, task_id: &str) -> CompactOffer {
        if self.compaction(task_id).is_some_and(CompactAttempt::blocks_another) {
            return CompactOffer::Busy;
        }
        match self.compaction_blocker(task_id) {
            Some(reason) => CompactOffer::Unavailable(reason),
            None => CompactOffer::Ready,
        }
    }

    /// La sélection retenue pour la session, jamais celle du prochain message.
    fn session_model(&self, task_id: &str, engine: &str) -> Option<String> {
        self.meta.get(task_id).and_then(|m| m.choice_for(engine).model)
    }

    fn read_context(task_id: &str, engine: &str, cx: &mut Context<Self>) -> HarnessFuture<Vec<JournalEvent>> {
        Self::client(cx).journal(JournalCall {
            limit: JOURNAL_LIMIT,
            kinds: Some(compaction_kinds(engine)),
            task_id: Some(task_id.to_string()),
            ..Default::default()
        })
    }

    /// La tentative `attempt` de `task_id`, encore la même sur ce lien.
    fn current_compaction(&mut self, task_id: &str, attempt: u64, generation: u64) -> Option<&mut CompactAttempt> {
        if generation != self.rt.generation {
            return None;
        }
        self.compaction.attempts.get_mut(task_id).filter(|a| a.attempt == attempt)
    }

    /// Fin d'une tentative : la file reprend si elle attendait.
    fn compaction_settled(&mut self, task_id: &str, cx: &mut Context<Self>) {
        self.changed_volatile(cx);
        if self.queues.contains_key(task_id) {
            self.pump(task_id, false, cx).detach();
        }
    }

    /// « Réduire » confirmé par l'utilisateur. Revalide tout ; `Err` : rien n'est parti et rien
    /// n'a changé. Le brouillon n'est jamais lu ni modifié.
    pub fn request_compaction(&mut self, task_id: &str, cx: &mut Context<Self>) -> Result<(), String> {
        match self.compaction_offer(task_id) {
            CompactOffer::Ready => {}
            CompactOffer::Busy => {
                return Err(tr(
                    "A reduction of this session is already in progress. Nothing else was sent.",
                    "Une réduction de cette session est déjà en cours. Rien d’autre n’est parti.",
                ).into());
            }
            CompactOffer::Unavailable(reason) => return Err(reason),
        }
        let target = self.compaction_target(task_id).ok_or_else(|| tr("Unknown session.", "Session inconnue.").to_owned())?;
        let engine = target.engine.clone();
        self.rt.compact.next += 1;
        let attempt = self.rt.compact.next;
        self.compaction.attempts.insert(task_id.to_string(), CompactAttempt {
            attempt,
            engine: engine.clone(),
            instance: target.instance.clone(),
            requested_at: crate::now_ms(),
            reference_seq: 0,
            before: None,
            answer: None,
            phase: CompactPhase::Preparing,
        });
        self.changed_volatile(cx);
        let generation = self.rt.generation;
        let read = Self::read_context(task_id, &engine, cx);
        let task_id = task_id.to_string();
        cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |s, cx| s.compaction_reference(&task_id, attempt, generation, target, result, cx));
        })
        .detach();
        Ok(())
    }

    /// La référence est lue : la demande part, si rien n'a changé entre-temps.
    fn compaction_reference(&mut self, task_id: &str, attempt: u64, generation: u64, target: CompactTarget, result: Result<Vec<JournalEvent>, String>, cx: &mut Context<Self>) {
        let blocker = self.compaction_blocker(task_id).or_else(|| {
            (self.compaction_target(task_id).as_ref() != Some(&target)).then(|| tr(
                "The engine or model changed. Check the session before trying again.",
                "Le moteur ou le modèle a changé. Vérifie la session avant de réessayer.",
            ).to_owned())
        });
        let Some(engine) = self.current_compaction(task_id, attempt, generation)
            .filter(|a| a.phase == CompactPhase::Preparing)
            .map(|a| a.engine.clone())
        else {
            return;
        };
        let model = self.session_model(task_id, &engine);
        let Some(a) = self.current_compaction(task_id, attempt, generation) else { return };
        let events = match result {
            Ok(events) => events,
            Err(e) => {
                a.phase = CompactPhase::Failed(tr_format!(
                    "Nothing was sent: the current measurement couldn’t be read ({e}).",
                    "Rien n’est parti : la mesure actuelle est illisible ({e})."
                ));
                return self.compaction_settled(task_id, cx);
            }
        };
        if let Some(reason) = blocker {
            a.phase = CompactPhase::Failed(tr_format!("Nothing was sent. {reason}", "Rien n’est parti. {reason}"));
            return self.compaction_settled(task_id, cx);
        }
        a.reference_seq = events.iter().filter(|e| e.task_id == task_id).map(|e| e.seq).max().unwrap_or_default();
        a.before = latest_sample(&events, task_id, &engine, model.as_deref());
        a.phase = CompactPhase::Sending;
        self.rt.compact.in_flight.insert(attempt);
        self.changed_volatile(cx);
        let call = Self::client(cx).compact(TaskCall::new(task_id));
        let task_id = task_id.to_string();
        cx.spawn(async move |this, cx| {
            let result = call.await;
            let _ = this.update(cx, |s, cx| s.compaction_answered(&task_id, attempt, generation, target, result, cx));
        })
        .detach();
    }

    /// La réponse : le transcript et le journal sont relus avant de conclure.
    fn compaction_answered(&mut self, task_id: &str, attempt: u64, generation: u64, target: CompactTarget, result: Result<(), String>, cx: &mut Context<Self>) {
        // Le lien a changé depuis : la tentative est déjà « à vérifier ».
        if !self.rt.compact.in_flight.remove(&attempt) {
            return;
        }
        let answer = match result {
            Ok(()) => CompactAnswer::Accepted,
            Err(e) if crate::harness::unknown_method(&e, "harness_compact") => {
                self.rt.compact.unsupported = true;
                CompactAnswer::Refused(tr_format!(
                    "This harness doesn’t offer context reduction. {}",
                    "Ce harness ne propose pas de réduire le contexte. {}",
                    start_fresh()
                ))
            }
            Err(e) if matches!(e.as_str(), "harness_compact: invalid acknowledgement" | "the task closed during compaction")
                || crate::review::copy::is_lost(&e, false) => CompactAnswer::Lost(e),
            Err(e) => CompactAnswer::Refused(e),
        };
        let Some(a) = self.current_compaction(task_id, attempt, generation).filter(|a| a.phase == CompactPhase::Sending) else { return };
        let restriction = match &answer {
            CompactAnswer::Refused(reason) => Restriction::from_error(reason),
            _ => None,
        };
        a.answer = Some(answer);
        a.phase = CompactPhase::Reading;
        let engine = a.engine.clone();
        if let Some(reason) = restriction
            && !target.engine.is_empty()
            && self.compaction_target(task_id).as_ref() == Some(&target) {
            self.rt.compact.restricted.insert(task_id.to_owned(), (target, reason));
        }
        self.changed_volatile(cx);
        // Réafficher l'état réel : le transcript relu s'ajoute à celui affiché, sans le vider.
        self.load_transcript(task_id, true, cx).detach();
        let read = Self::read_context(task_id, &engine, cx);
        let task_id = task_id.to_string();
        cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |s, cx| s.compaction_read(&task_id, attempt, generation, result, cx));
        })
        .detach();
    }

    /// Conclut d'après la réponse et le journal relu ; la mesure suivante est datée à part.
    fn compaction_read(&mut self, task_id: &str, attempt: u64, generation: u64, journal: Result<Vec<JournalEvent>, String>, cx: &mut Context<Self>) {
        let Some(a) = self.current_compaction(task_id, attempt, generation) else { return };
        let mark = journal.as_ref().ok().and_then(|events| compaction_mark(events, task_id, &a.engine, a.reference_seq));
        let proven = mark.is_some() || a.answer == Some(CompactAnswer::Accepted);
        a.phase = if let (Some(_), Some(CompactAnswer::Refused(reason))) = (&mark, &a.answer) {
            // Le Kernel journalise le résumé AVANT de réinitialiser le moteur. Une erreur
            // tardive rend l'ancien chiffre caduc sans prouver le basculement.
            let reason = refusal::known(task_id, reason).unwrap_or(reason);
            CompactPhase::Failed(tr_format!(
                "A summary was recorded but the engine reported an error ({reason}). Check the thread before trying again.",
                "Un résumé a été enregistré mais le moteur a signalé une erreur ({reason}). Vérifie le fil avant de réessayer."
            ))
        } else if proven {
            CompactPhase::Done(Box::new(CompactReport {
                after: None, later_turn_at: None, change: ContextChange::Unknown, mark, log_read: journal.is_ok(),
            }))
        } else {
            match (&a.answer, &journal) {
                (Some(CompactAnswer::Refused(reason)), _) => CompactPhase::Failed(refusal::known(task_id, reason).map(str::to_owned).unwrap_or_else(|| tr_format!(
                    "The reduction was refused: {reason}. Nothing was retried.",
                    "La réduction a été refusée : {reason}. Aucun nouvel essai automatique."
                ))),
                (_, Ok(_)) => CompactPhase::Unverified {
                    reason: tr(
                        "The answer was lost and the log shows no reduction. Nothing was retried: read the thread, then decide again.",
                        "La réponse s’est perdue et le journal ne montre aucune réduction. Rien n’a été renvoyé : relis le fil, puis décide de nouveau.",
                    ).into(),
                    checked: true,
                },
                (_, Err(e)) => CompactPhase::Unverified {
                    reason: tr_format!(
                        "The answer was lost and the log couldn’t be read ({e}). Nothing was retried.",
                        "La réponse s’est perdue et le journal est illisible ({e}). Rien n’a été renvoyé."
                    ),
                    checked: false,
                },
            }
        };
        if proven {
            if let Ok(events) = &journal {
                self.complete_compaction_report(task_id, attempt, events);
            }
            self.rt.compact.restricted.remove(task_id);
            *self.compaction.revisions.entry(task_id.to_string()).or_default() += 1;
        }
        self.compaction_settled(task_id, cx);
    }

    /// Réutilise la lecture de la jauge. Ni nouvel appel, ni relance de la file,
    /// ni changement de révision qui provoquerait une autre lecture.
    pub fn observe_compaction_measurements(&mut self, task_id: &str, attempt: u64, events: &[JournalEvent], cx: &mut Context<Self>) {
        if self.connected && self.session_connected(task_id) && self.complete_compaction_report(task_id, attempt, events) {
            self.changed_volatile(cx);
        }
    }

    fn complete_compaction_report(&mut self, task_id: &str, attempt: u64, events: &[JournalEvent]) -> bool {
        if self.is_bash() {
            return false;
        }
        let Some(target) = self.compaction_target(task_id) else { return false };
        let Some(a) = self.compaction.attempts.get_mut(task_id).filter(|a| a.attempt == attempt && a.awaits_sample()) else {
            return false;
        };
        let CompactPhase::Done(report) = &mut a.phase else { return false };
        let Some(mark) = report.mark else { return false };
        // Le même marqueur doit encore figurer dans la tranche lue. Un journal
        // tronqué avant lui ne permet pas de retrouver la première mesure.
        if target.engine != a.engine || target.instance != a.instance || mark.at_ms <= 0
            || compaction_mark(events, task_id, &a.engine, a.reference_seq) != Some(mark) {
            return false;
        }
        let before = a.before.as_ref();
        if before.is_some_and(|b| {
            b.seq > a.reference_seq || b.at_ms <= 0 || b.at_ms > mark.at_ms
                || (b.turn.is_none() && !b.kind.ends_with(".context"))
                || b.turn.zip(mark.turn).is_some_and(|(x, y)| x != y)
                || events.iter().any(|e| e.task_id == task_id && e.seq > b.seq && e.seq < mark.seq
                    && interrupts_compaction(&e.kind))
        }) {
            return false;
        }
        let turn = mark.turn.or_else(|| before.and_then(|b| b.turn));
        let model = target.model.as_deref();
        if let Some(after) = first_sample_after(events, task_id, &a.engine, model, mark.seq, turn)
            && after.at_ms >= mark.at_ms
            && (after.turn.is_some() || mark.turn.is_none())
        {
            report.change = compare_samples(before, Some(&after));
            report.after = Some(after);
            return true;
        }
        report.later_turn_at = later_turn_at(events, task_id, &a.engine, model, mark, turn);
        report.later_turn_at.is_some()
    }

    /// « Vérifier » une réduction à l'effet inconnu : le journal seul est relu, rien n'est renvoyé.
    pub fn recheck_compaction(&mut self, task_id: &str, cx: &mut Context<Self>) -> Task<()> {
        let Some(a) = self.compaction.attempts.get_mut(task_id) else { return Task::ready(()) };
        if !matches!(a.phase, CompactPhase::Unverified { .. }) || !matches!(self.link, HarnessLink::Ready) || !self.connected {
            return Task::ready(());
        }
        let (attempt, engine) = (a.attempt, a.engine.clone());
        // La relecture rejoue la conclusion, comme après une réponse.
        a.phase = CompactPhase::Reading;
        self.changed_volatile(cx);
        self.load_transcript(task_id, true, cx).detach();
        let generation = self.rt.generation;
        let read = Self::read_context(task_id, &engine, cx);
        let task_id = task_id.to_string();
        cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |s, cx| s.compaction_read(&task_id, attempt, generation, result, cx));
        })
    }

    /// Ferme le résultat affiché (réduite, refusée, ou vérifiée sans preuve).
    pub fn dismiss_compaction(&mut self, task_id: &str, cx: &mut Context<Self>) {
        if self.compaction(task_id).is_some_and(|a| !a.blocks_another()) {
            self.compaction.attempts.remove(task_id);
            self.changed_volatile(cx);
        }
    }

    /// Le lien change : une référence en lecture n'a rien envoyé ; un appel en vol ou sa relecture
    /// laissent un effet inconnu, à vérifier sur le prochain lien.
    pub(in crate::store) fn forget_compaction_link(&mut self) {
        self.rt.compact.in_flight.clear();
        self.rt.compact.unsupported = false;
        self.rt.compact.restricted.clear();
        for a in self.compaction.attempts.values_mut() {
            a.phase = match &a.phase {
                CompactPhase::Preparing => CompactPhase::Failed(tr(
                    "The link dropped before sending. Nothing was sent.",
                    "Le lien s’est coupé avant l’envoi. Rien n’est parti.",
                ).into()),
                CompactPhase::Sending | CompactPhase::Reading => CompactPhase::Unverified {
                    reason: tr(
                        "The link dropped during the reduction. The log will be checked once the harness is back; nothing is resent.",
                        "Le lien s’est coupé pendant la réduction. Le journal sera relu au retour du harness ; rien n’est renvoyé.",
                    ).into(),
                    checked: false,
                },
                CompactPhase::Unverified { reason, .. } => CompactPhase::Unverified { reason: reason.clone(), checked: false },
                other => other.clone(),
            };
        }
    }

    /// À chaque connexion : les réductions à l'effet inconnu relisent le journal, jamais renvoyées.
    pub(in crate::store) fn reconcile_compactions(&mut self, cx: &mut Context<Self>) {
        let unverified: Vec<String> = self.compaction.attempts.iter()
            .filter(|(_, a)| matches!(a.phase, CompactPhase::Unverified { checked: false, .. }))
            .map(|(id, _)| id.clone())
            .collect();
        for id in unverified {
            self.recheck_compaction(&id, cx).detach();
        }
    }
}
