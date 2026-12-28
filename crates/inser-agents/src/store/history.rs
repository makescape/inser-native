//! Annuler et rétablir le dernier tour (US05, FR-005) : le sommet de la conversation, jamais les
//! fichiers ni le brouillon.
//!
//! Sur `turnEditProtocol` 1, `harness_undo_turn` et `harness_redo_turn` prennent seulement
//! `taskId` : le contrat ne porte ni tour attendu ni preuve de non-duplication. Le store lie donc
//! chaque commande au sommet qu'il a observé (tour, ordre des messages, empreinte des fichiers),
//! la refuse sans appel si ce sommet a bougé, puis relit transcript et changements après la
//! mutation et compare. Une édition à la fois par session (deux fenêtres partagent ce store) ;
//! la file de la session attend la fin de la relecture ([`AgentsStore::turn_edit_busy`]).
//!
//! Sans exclusivité démontrée par le harness ([`HarnessClient::turn_edit_exclusive`] : seul le
//! double simulé exclusif la déclare), l'édition en place est bloquée avec un motif lisible ; la
//! récupération indépendante ([`AgentsStore::recover_last_prompt`]) rend le texte du dernier
//! message sans toucher au fil. Un écart ou une réponse manquante suspendent toute autre édition
//! jusqu'à relecture et confirmation ; aucune commande n'est relancée seule. Une coupure marque
//! l'édition à relire ([`AgentsStore::turn_edits_lost`]) : le fil est reconstruit à la reconnexion
//! ([`AgentsStore::reconcile_turn_edits`]) avant toute autre action sur cette session.
//!
//! Le texte récupéré vit à côté du brouillon, en mémoire : il n'est versé au brouillon que sur
//! demande ([`AgentsStore::add_recovered_to_draft`]), en tête, sans rien en effacer.

use std::collections::HashMap;

use gpui_kit::{App, Context, Task};
use inser_core::i18n::tr;
use inser_core::tr_format;

use super::{AgentsStore, HarnessLink};
use crate::harness::*;
use crate::toasts::Tone;

/// Modifier depuis un message choisi (US06) : aperçu, variante isolée, reprise.
mod variant;
pub use variant::VariantState;
mod reuse;
pub use reuse::TextReuse;
pub use super::lineage::BashSourceLink;
/// Revenir à un message : annuler un tour nommé, le rétablir, ou repartir de là.
mod rewind;
pub use rewind::words as rewind_words;
pub use rewind::{Outcome as RewindOutcome, RewindAction, RewindPhase, RewindState, Route as RewindRoute, Stop as RewindStop, Target as RewindTarget};

/// Le geste demandé.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EditOp {
    Undo,
    Redo,
}

/// L'ordre des messages de l'utilisateur (tour, texte) et l'empreinte des fichiers : ce qu'une
/// édition du fil doit préserver ou rétablir.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ThreadPrint {
    pub order: Vec<(i64, String)>,
    /// `None` : changements pas encore relus.
    pub files: Option<String>,
}

impl ThreadPrint {
    /// L'empreinte de l'ordre (preuves avant et après).
    pub fn order_digest(&self) -> String {
        crate::harness::mock::util::sha256_hex(serde_json::to_string(&self.order).unwrap_or_default().as_bytes())
    }
}

/// L'empreinte du diff : chemins, statuts, comptes et lignes, sans l'identifiant du point.
pub fn files_digest(changes: &Changes) -> String {
    crate::harness::mock::util::sha256_hex(serde_json::to_string(&changes.files).unwrap_or_default().as_bytes())
}

/// Les messages de l'utilisateur d'un transcript, dans l'ordre (le premier texte de chaque entrée).
pub fn message_order(entries: &[Entry]) -> Vec<(i64, String)> {
    entries
        .iter()
        .filter(|e| e.role == Role::User)
        .filter_map(|e| {
            let text = e
                .content
                .iter()
                .filter_map(Block::message_text)
                .find(|t| !t.trim().is_empty())?;
            Some((e.turn?, text.to_string()))
        })
        .collect()
}

/// Où en est l'édition de la session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EditPhase {
    #[default]
    Ready,
    /// Lecture préalable ou appel en vol.
    Pending(EditOp),
    /// Relecture du fil et des fichiers après l'appel (ou après une coupure).
    Replaying(EditOp),
}

/// Une consigne récupérée, gardée à côté du brouillon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recovered {
    pub turn: Option<i64>,
    pub text: String,
}

/// Le rétablissement encore valide : le tour retiré, sa consigne, l'ordre observé juste après
/// l'annulation (le sommet à retrouver) et l'ordre à restituer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RedoOffer {
    pub turn: i64,
    pub prompt: String,
    after: Vec<(i64, String)>,
    restore: Vec<(i64, String)>,
}

/// Un écart ou une réponse manquante : les éditions de la session sont suspendues.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Doubt {
    pub op: EditOp,
    pub reason: String,
    /// L'effet attendu est-il visible à la relecture ? `None` : on ne sait pas.
    pub applied: Option<bool>,
}

/// Une édition relue : avant, après.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditReport {
    pub op: EditOp,
    pub turn: i64,
    pub before: ThreadPrint,
    pub after: ThreadPrint,
}

/// Le sommet observé au moment de la commande.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Top {
    turn: i64,
    text: String,
    order: Vec<(i64, String)>,
}

#[derive(Debug, Clone)]
struct Pending {
    op: EditOp,
    top: Top,
    /// Le tour et la consigne attendus en réponse, et l'ordre attendu après l'effet.
    turn: i64,
    prompt: Option<String>,
    expected: Vec<(i64, String)>,
    /// Posé juste avant l'appel : `None`, l'appel n'est pas parti.
    before: Option<ThreadPrint>,
    /// `None` tant que la réponse n'est pas là (ou perdue avec la connexion).
    answer: Option<Result<TurnEditReceipt, String>>,
}

/// L'édition d'une session.
#[derive(Debug, Clone, Default)]
pub struct TurnEditState {
    pub phase: EditPhase,
    pub recovered: Option<Recovered>,
    pub redo: Option<RedoOffer>,
    /// Pourquoi le rétablissement a expiré (le texte récupéré reste).
    pub expired: Option<String>,
    pub doubt: Option<Doubt>,
    /// Le dernier refus, lisible, sans effet.
    pub refusal: Option<String>,
    pub reports: Vec<EditReport>,
    pending: Option<Pending>,
    reread_failed: bool,
    needs_replay: bool,
    ticket: u64,
}

impl TurnEditState {
    fn idle(&self) -> bool {
        self.phase == EditPhase::Ready && !self.needs_replay
    }

    /// Le tour visé par l'édition en vol ou à relire.
    pub fn pending_turn(&self) -> Option<i64> {
        self.pending.as_ref().map(|p| p.turn)
    }

    /// Le fil doit être reconstruit (coupure) avant toute autre action sur la session.
    pub fn requires_reread(&self) -> bool {
        self.reread_failed
    }

    pub fn rebuilding(&self) -> bool {
        self.needs_replay
    }
}

/// Ce que le fil propose pour le dernier tour.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UndoOffer {
    /// Ni protocole ni méthode : rien à montrer.
    Hidden,
    Ready {
        turn: i64,
        text: String,
    },
    /// Indisponible pour l'instant, avec son motif ; `recover` : la récupération du texte seul est offerte.
    Blocked {
        reason: String,
        recover: bool,
    },
}

/// L'état d'édition de toutes les sessions (champ du `Runtime` du store).
#[derive(Default)]
pub(super) struct HistoryRuntime {
    edits: HashMap<String, TurnEditState>,
    /// La reprise locale d'un texte n'est pas une annulation et n'a pas de reçu.
    reuses: HashMap<String, reuse::Preview>,
    /// Les variantes par session source (US06).
    variants: HashMap<String, VariantState>,
    /// Les retours à un message sous `turnHistoryProtocol: 1`.
    rewinds: rewind::Rewinds,
    /// La preuve d’une source partagée ne vaut que pour la connexion qui l’a relue.
    pub(super) bash_sources: HashMap<String, (BashSourceLink, bool)>,
    profile: Option<String>,
    next_ticket: u64,
}

fn exclusivity_refusal() -> String {
    tr(
        "Undo is blocked here: this harness can’t guarantee that another window or client won’t change the thread at the same time. You can recover the text of your last message without changing the thread.",
        "Annulation bloquée ici : ce harness ne garantit pas qu’une autre fenêtre ou un autre client ne modifiera pas le fil au même moment. Tu peux récupérer le texte de ton dernier message sans changer le fil.",
    ).into()
}

fn paused() -> &'static str {
    tr(
        "Edits are paused for this session: read the thread, then confirm before undoing or redoing again.",
        "Éditions suspendues pour cette session : relis le fil, puis confirme avant d’annuler ou de rétablir à nouveau.",
    )
}

fn op_word(op: EditOp) -> &'static str {
    match op {
        EditOp::Undo => tr("undid", "a annulé"),
        EditOp::Redo => tr("redid", "a rétabli"),
    }
}

impl AgentsStore {
    // ---------- lecture ----------

    /// L'édition de la session, si elle en a une.
    pub fn turn_edit(&self, task_id: &str) -> Option<&TurnEditState> {
        if !matches!(self.link, HarnessLink::Lost { .. })
            && self
                .rt
                .history
                .profile
                .as_ref()
                .is_some_and(|p| *p != self.draft_profile())
        {
            return None;
        }
        self.rt.history.edits.get(task_id)
    }

    /// Une édition, une relecture ou une reconstruction attendue après coupure : la file et les
    /// autres mutations de la session attendent (US03 compactage compris, raccord du coordinateur).
    pub fn turn_edit_busy(&self, task_id: &str) -> bool {
        self.fresh_context_sending(task_id) || self.rewind_busy(task_id)
            || self.turn_edit(task_id).is_some_and(|e| !e.idle() || e.reread_failed)
    }

    /// Les tâches de profils distincts peuvent partager leur identifiant.
    pub(super) fn select_history_profile(&mut self) {
        let profile = self.draft_profile();
        if self.rt.history.profile.as_ref().is_some_and(|old| *old != profile) {
            self.rt.history.edits.clear();
            self.rt.history.reuses.clear();
            self.rt.history.variants.clear();
            self.rt.history.rewinds.clear();
            self.rt.history.bash_sources.clear();
        }
        self.rt.history.profile = Some(profile);
    }

    pub(super) fn edit_unsettled(&self, task_id: &str) -> bool {
        self.turn_edit_busy(task_id) || self.turn_edit(task_id).is_some_and(|e| e.doubt.is_some())
    }

    /// Le tour à rétablir tant que la suite reste valide.
    pub fn redo_offer(&self, task_id: &str) -> Option<&RedoOffer> {
        self.turn_edit(task_id)
            .filter(|e| e.idle() && !e.reread_failed && e.doubt.is_none())
            .and_then(|e| e.redo.as_ref())
    }

    /// Le harness en service garantit un écrivain exclusif du fil.
    pub fn turn_edit_exclusive(cx: &App) -> bool {
        current_harness_client(cx).is_some_and(|c| c.turn_edit_exclusive())
    }

    /// L'ordre des messages connu du fil et l'empreinte des fichiers affichés.
    pub fn thread_print(&self, task_id: &str) -> ThreadPrint {
        ThreadPrint {
            order: self
                .logs
                .get(task_id)
                .map(|l| message_order(&l.entries))
                .unwrap_or_default(),
            files: self.changes.get(task_id).and_then(|c| c.data()).map(files_digest),
        }
    }

    /// Le dernier tour qui porte un message de l'utilisateur, dans le fil relu.
    fn observed_top(&self, task_id: &str) -> Option<Top> {
        let order = message_order(&self.logs.get(task_id)?.entries);
        let turn = order.iter().map(|(t, _)| *t).max()?;
        let text = order.iter().find(|(t, _)| *t == turn).map(|(_, text)| text.clone())?;
        Some(Top { turn, text, order })
    }

    fn reloading(&self, task_id: &str) -> bool {
        self.logs.get(task_id).is_none_or(|l| !l.loaded)
            || self.rt.loading_transcripts.contains_key(task_id)
            || self.rt.transcript_resets.contains_key(task_id)
    }

    /// Une session au repos, sans demande ni message en vol.
    fn session_blocker(&self, task_id: &str) -> Option<&'static str> {
        let Some(task) = self.tasks.get(task_id) else {
            return Some(tr("Unknown session.", "Session inconnue."));
        };
        if let Some(reason) = self.read_only_service() {
            return Some(reason);
        }
        let busy = self.compaction_in_flight(task_id)
            || self.plan(task_id).is_some_and(|p| p.attempt.is_some())
            || task.state != TaskState::Idle
            || self.pending_requests(task_id) > 0
            || self.echoes.contains_key(task_id)
            || self.rt.stop_calls.contains_key(task_id)
            || self.rt.starting.contains(task_id)
            || self.steering.intents.contains_key(task_id);
        if busy {
            return Some(tr(
                "Wait until the session is idle: no turn, request or message in progress.",
                "Attends que la session soit au repos : aucun tour, demande ni message en cours.",
            ));
        }
        if self.reloading(task_id) {
            return Some(tr(
                "The thread is being read again. Try once it is shown.",
                "Le fil est en cours de relecture. Réessaie une fois affiché.",
            ));
        }
        None
    }

    /// Ce qui empêche d'éditer : `Err` motif, `recover` si seule la récupération reste offerte.
    fn edit_blocker(&self, task_id: &str, op: EditOp, exclusive: bool) -> Result<(), (String, bool)> {
        let offered = match op {
            EditOp::Undo => self.undo_turn_offered(),
            EditOp::Redo => self.redo_turn_offered(),
        };
        if !offered {
            return Err((
                tr(
                    "This harness can’t undo or redo turns.",
                    "Ce harness ne sait pas annuler ni rétablir un tour.",
                )
                .into(),
                false,
            ));
        }
        if let Some(edit) = self.turn_edit(task_id) {
            if edit.phase != EditPhase::Ready {
                return Err((
                    tr(
                        "An edit of this thread is already in progress.",
                        "Une édition de ce fil est déjà en cours.",
                    )
                    .into(),
                    false,
                ));
            }
            if edit.needs_replay {
                return Err((
                    tr(
                        "The thread is being rebuilt after the connection closed.",
                        "Le fil est en cours de reconstruction après la coupure.",
                    )
                    .into(),
                    false,
                ));
            }
            if edit.doubt.is_some() {
                return Err((paused().into(), false));
            }
        }
        if self.variant_busy(task_id) {
            return Err((
                tr(
                    "A variant of this session is being created. Wait until it is checked.",
                    "Une variante de cette session est en cours de création. Attends sa vérification.",
                )
                .into(),
                false,
            ));
        }
        if !exclusive {
            return Err((exclusivity_refusal(), true));
        }
        if let Some(reason) = self.session_blocker(task_id) {
            return Err((reason.into(), false));
        }
        Ok(())
    }

    /// L'annulation proposée par le fil pour `task_id`.
    pub fn undo_offer(&self, task_id: &str, cx: &App) -> UndoOffer {
        if !self.undo_turn_offered() || !self.tasks.contains_key(task_id) {
            return UndoOffer::Hidden;
        }
        if let Err((reason, recover)) = self.edit_blocker(task_id, EditOp::Undo, Self::turn_edit_exclusive(cx)) {
            return UndoOffer::Blocked { reason, recover };
        }
        match self.observed_top(task_id) {
            Some(top) => UndoOffer::Ready {
                turn: top.turn,
                text: top.text,
            },
            None => UndoOffer::Hidden,
        }
    }

    // ---------- commandes ----------

    fn edit_mut(&mut self, task_id: &str) -> &mut TurnEditState {
        if self.connected && matches!(self.link, HarnessLink::Ready) {
            self.select_history_profile();
        }
        self.rt.history.edits.entry(task_id.to_string()).or_default()
    }

    fn edit_refused(&mut self, task_id: &str, reason: String, cx: &mut Context<Self>) -> Task<()> {
        self.edit_mut(task_id).refusal = Some(reason.clone());
        Self::toast(cx, reason, Tone::Warning);
        self.changed(cx);
        Task::ready(())
    }

    /// Retire le dernier tour du fil. Les fichiers et le brouillon restent ; sa consigne devient
    /// récupérable à côté du brouillon et le tour peut être rétabli tant qu'aucun départ ne suit.
    pub fn undo_turn(&mut self, task_id: &str, cx: &mut Context<Self>) -> Task<()> {
        if let Err((reason, _)) = self.edit_blocker(task_id, EditOp::Undo, Self::turn_edit_exclusive(cx)) {
            return self.edit_refused(task_id, reason, cx);
        }
        let Some(top) = self.observed_top(task_id) else {
            return self.edit_refused(
                task_id,
                tr("There is no turn to undo.", "Aucun tour à annuler.").into(),
                cx,
            );
        };
        let expected = top.order.iter().filter(|(t, _)| *t != top.turn).cloned().collect();
        let pending = Pending {
            op: EditOp::Undo,
            turn: top.turn,
            prompt: Some(top.text.clone()),
            expected,
            top,
            before: None,
            answer: None,
        };
        self.run_edit(task_id, pending, cx)
    }

    /// Rétablit le tour retiré, si le fil n'a pas bougé depuis l'annulation. Sinon la suite a
    /// expiré : le motif est dit, le texte récupéré reste, rien n'est appelé.
    pub fn redo_turn(&mut self, task_id: &str, cx: &mut Context<Self>) -> Task<()> {
        if let Err((reason, _)) = self.edit_blocker(task_id, EditOp::Redo, Self::turn_edit_exclusive(cx)) {
            return self.edit_refused(task_id, reason, cx);
        }
        let Some(offer) = self.turn_edit(task_id).and_then(|e| e.redo.clone()) else {
            let reason = self
                .turn_edit(task_id)
                .and_then(|e| e.expired.clone())
                .unwrap_or_else(|| tr("There is nothing to redo.", "Rien à rétablir.").into());
            return self.edit_refused(task_id, reason, cx);
        };
        let top = self.observed_top(task_id);
        let order = top.as_ref().map(|t| t.order.clone()).unwrap_or_default();
        if order != offer.after {
            self.expire_redo(task_id, tr(
                "The thread changed after the undo (a new turn, or another window or client), so this continuation expired. Your recovered text stays here.",
                "Le fil a changé après l’annulation (un nouveau tour, une autre fenêtre ou un autre client) : cette suite a expiré. Le texte récupéré reste ici.",
            ));
            self.changed(cx);
            return Task::ready(());
        }
        let top = top.unwrap_or(Top {
            turn: 0,
            text: String::new(),
            order,
        });
        let pending = Pending {
            op: EditOp::Redo,
            turn: offer.turn,
            prompt: Some(offer.prompt.clone()),
            expected: offer.restore.clone(),
            top,
            before: None,
            answer: None,
        };
        self.run_edit(task_id, pending, cx)
    }

    fn expire_redo(&mut self, task_id: &str, reason: &str) {
        let edit = self.edit_mut(task_id);
        if edit.redo.take().is_some() {
            edit.expired = Some(reason.into());
        }
    }

    /// Un message vient d'être admis sur `task_id` : une nouvelle branche commence, l'ancienne
    /// suite ne peut plus être rétablie (appelé par la file à l'admission).
    pub(crate) fn turn_edit_departed(&mut self, task_id: &str) {
        self.rt.history.reuses.remove(task_id);
        self.rewind_departed(task_id);
        if self.turn_edit(task_id).is_some_and(|e| e.redo.is_some()) {
            self.expire_redo(task_id, tr(
                "A new message was accepted after the undo, so this continuation expired. Your recovered text stays here.",
                "Un nouveau message a été accepté après l’annulation : cette suite a expiré. Le texte récupéré reste ici.",
            ));
        }
    }

    fn next_ticket(&mut self) -> u64 {
        self.rt.history.next_ticket += 1;
        self.rt.history.next_ticket
    }

    /// Lecture préalable des fichiers, contrôle du sommet, appel, puis relecture.
    fn run_edit(&mut self, task_id: &str, pending: Pending, cx: &mut Context<Self>) -> Task<()> {
        let op = pending.op;
        let expected_turn = u32::try_from(pending.turn).unwrap_or(0);
        let ticket = self.next_ticket();
        let generation = self.rt.generation;
        let edit = self.edit_mut(task_id);
        edit.phase = EditPhase::Pending(op);
        edit.refusal = None;
        edit.pending = Some(pending);
        edit.ticket = ticket;
        self.changed(cx);
        let client = Self::client(cx);
        let id = task_id.to_string();
        let files = client.changes(TaskCall::new(&id));
        cx.spawn(async move |this, cx| {
            let files = files.await;
            let call = this
                .update(cx, |s, cx| s.edit_checked(&id, ticket, generation, files, cx))
                .ok()
                .flatten();
            let Some(()) = call else { return };
            let answer = match op {
                EditOp::Undo => client.undo_turn(&id, expected_turn).await,
                EditOp::Redo => client.redo_turn(&id, expected_turn).await,
            };
            let known = this
                .update(cx, |s, cx| s.edit_answered(&id, ticket, generation, answer, cx))
                .ok()
                .flatten();
            let Some(known) = known else { return };
            let (entries, changes) = futures::join!(
                client.transcript(TaskCall::new(&id)),
                client.changes(TaskCall::new(&id))
            );
            let _ = this.update(cx, |s, cx| s.edit_replayed(&id, ticket, known, entries, changes, cx));
        })
    }

    fn current(&self, task_id: &str, ticket: u64, generation: u64) -> bool {
        self.rt.generation == generation
            && self
                .turn_edit(task_id)
                .is_some_and(|e| e.ticket == ticket && e.pending.is_some())
    }

    /// Avant l'appel : fichiers relus et sommet inchangé, sinon rien ne part.
    fn edit_checked(
        &mut self,
        task_id: &str,
        ticket: u64,
        generation: u64,
        files: HarnessResult<Changes>,
        cx: &mut Context<Self>,
    ) -> Option<()> {
        if !self.current(task_id, ticket, generation) {
            return None;
        }
        let top = self
            .turn_edit(task_id)
            .and_then(|e| e.pending.as_ref())
            .map(|p| p.top.clone())?;
        let offered = match self.turn_edit(task_id)?.pending.as_ref()?.op {
            EditOp::Undo => self.undo_turn_offered(),
            EditOp::Redo => self.redo_turn_offered(),
        };
        let refusal = match &files {
            Err(e) => Some(tr_format!(
                "Nothing was undone or redone: the files couldn’t be read first ({e}).",
                "Rien n’a été annulé ni rétabli : les fichiers n’ont pas pu être relus avant ({e}).",
            )),
            Ok(_)
                if !Self::turn_edit_exclusive(cx)
                    || !offered
                    || self.observed_top(task_id).map(|t| t.order).unwrap_or_default() != top.order
                    || self.session_blocker(task_id).is_some() =>
            {
                Some(
                    tr(
                        "Nothing was undone or redone: the thread changed meanwhile. Read it again.",
                        "Rien n’a été annulé ni rétabli : le fil a changé entre-temps. Relis-le.",
                    )
                    .to_string(),
                )
            }
            Ok(_) => None,
        };
        if let Some(reason) = refusal {
            let edit = self.edit_mut(task_id);
            edit.pending = None;
            edit.phase = EditPhase::Ready;
            self.edit_refused(task_id, reason, cx).detach();
            self.release_queue(task_id, cx);
            return None;
        }
        let files = files.ok().map(|c| files_digest(&c));
        let edit = self.edit_mut(task_id);
        if let Some(p) = edit.pending.as_mut() {
            p.before = Some(ThreadPrint {
                order: top.order,
                files,
            });
        }
        Some(())
    }

    /// La réponse est là : la relecture part. Rend le dernier `seq` connu au départ de la relecture.
    fn edit_answered(
        &mut self,
        task_id: &str,
        ticket: u64,
        generation: u64,
        answer: HarnessResult<TurnEditReceipt>,
        cx: &mut Context<Self>,
    ) -> Option<i64> {
        // Coupure pendant l'appel : `turn_edits_lost` a déjà marqué la relecture à la reconnexion.
        if !self.current(task_id, ticket, generation) {
            return None;
        }
        let known = self.known_seq(task_id);
        let edit = self.edit_mut(task_id);
        let op = edit.pending.as_ref().map(|p| p.op)?;
        edit.phase = EditPhase::Replaying(op);
        if let Some(p) = edit.pending.as_mut() {
            p.answer = Some(answer);
        }
        self.changed(cx);
        Some(known)
    }

    fn known_seq(&self, task_id: &str) -> i64 {
        self.logs
            .get(task_id)
            .and_then(|l| l.entries.iter().map(|e| e.seq).max())
            .unwrap_or(0)
    }

    /// Le fil relu remplace tout ce que le journal affiché tenait au départ de la relecture
    /// (`known`), y compris les entrées retirées ; seules les entrées reçues depuis restent.
    fn rebuild_log(&mut self, task_id: &str, known: i64, entries: Vec<Entry>) {
        let read = entries.iter().map(|e| e.seq).max().unwrap_or(0);
        let log = self.logs.entry(task_id.to_string()).or_default();
        let later: Vec<Entry> = log.entries.drain(..).filter(|e| e.seq > known.max(read)).collect();
        log.entries = entries;
        log.entries.extend(later);
        log.loaded = true;
    }

    /// Après la relecture : l'effet attendu, aucun autre, ou le doute.
    fn edit_replayed(
        &mut self,
        task_id: &str,
        ticket: u64,
        known: i64,
        entries: HarnessResult<Vec<Entry>>,
        changes: HarnessResult<Changes>,
        cx: &mut Context<Self>,
    ) {
        if self.turn_edit(task_id).is_none_or(|e| e.ticket != ticket) {
            return;
        }
        let (entries, changes) = match (entries, changes) {
            (Ok(entries), Ok(changes)) => (entries, changes),
            (Err(e), _) | (_, Err(e)) => {
                let edit = self.edit_mut(task_id);
                let pending = edit.pending.take();
                edit.reread_failed = true;
                let op = pending
                    .as_ref()
                    .map(|p| p.op)
                    .or_else(|| edit.doubt.as_ref().map(|d| d.op))
                    .unwrap_or(if edit.redo.is_some() {
                        EditOp::Redo
                    } else {
                        EditOp::Undo
                    });
                edit.phase = EditPhase::Ready;
                edit.needs_replay = false;
                if let Some(p) = pending.filter(|p| p.before.is_some())
                    && p.op == EditOp::Undo
                    && edit.recovered.is_none()
                {
                    edit.recovered = Some(Recovered {
                        turn: Some(p.turn),
                        text: p.top.text.clone(),
                    });
                }
                // Une suite antérieure n’est plus vérifiable, même sans appel d’édition en vol.
                edit.redo = None;
                edit.doubt = Some(Doubt {
                    op,
                    applied: None,
                    reason: tr_format!(
                        "The thread couldn’t be read again ({e}). {}",
                        "Le fil n’a pas pu être relu ({e}). {}",
                        paused()
                    ),
                });
                self.changed(cx);
                self.release_queue(task_id, cx);
                return;
            }
        };
        self.rebuild_log(task_id, known, entries);
        let after = ThreadPrint {
            order: self
                .logs
                .get(task_id)
                .map(|l| message_order(&l.entries))
                .unwrap_or_default(),
            files: Some(files_digest(&changes)),
        };
        self.edit_mut(task_id).reread_failed = false;
        let edit = self.edit_mut(task_id);
        edit.phase = EditPhase::Ready;
        edit.needs_replay = false;
        match edit.pending.take() {
            // Relecture après coupure sans édition en vol : la suite reste valide si rien n'a bougé.
            None => {
                if edit.redo.as_ref().is_some_and(|r| r.after != after.order) {
                    edit.redo = None;
                    edit.expired = Some(tr(
                        "The thread changed while the connection was closed, so this continuation expired. Your recovered text stays here.",
                        "Le fil a changé pendant la coupure : cette suite a expiré. Le texte récupéré reste ici.",
                    ).into());
                }
            }
            // La coupure a précédé l'appel : rien n'est parti.
            Some(Pending { before: None, .. }) => {
                edit.refusal = Some(
                    tr(
                        "Nothing was undone or redone: the connection closed first.",
                        "Rien n’a été annulé ni rétabli : la connexion s’est fermée avant.",
                    )
                    .into(),
                );
            }
            Some(p) => {
                let before = p.before.clone().unwrap_or_default();
                let unchanged = after.order == before.order;
                let applied = after.order == p.expected;
                let files_same = after.files == before.files;
                let report = EditReport {
                    op: p.op,
                    turn: p.turn,
                    before: before.clone(),
                    after: after.clone(),
                };
                match p.answer.clone() {
                    Some(Ok(receipt))
                        if receipt.matches
                            && applied
                            && files_same
                            && p.prompt.as_ref().is_none_or(|w| *w == receipt.prompt) =>
                    {
                        match p.op {
                            EditOp::Undo => {
                                edit.recovered = Some(Recovered {
                                    turn: Some(p.turn),
                                    text: receipt.prompt.clone(),
                                });
                                edit.redo = Some(RedoOffer {
                                    turn: p.turn,
                                    prompt: receipt.prompt,
                                    after: after.order.clone(),
                                    restore: before.order.clone(),
                                });
                                edit.expired = None;
                            }
                            EditOp::Redo => {
                                edit.recovered = None;
                                edit.redo = None;
                                edit.expired = None;
                            }
                        }
                    }
                    Some(Ok(receipt)) => {
                        let reason = if !receipt.matches {
                            tr_format!(
                                "The harness {} turn {} instead of turn {}: another window or client changed the thread. {}",
                                "Le harness {} le tour {} au lieu du tour {} : une autre fenêtre ou un autre client a changé le fil. {}",
                                op_word(p.op),
                                receipt.turn,
                                p.turn,
                                paused()
                            )
                        } else if !files_same {
                            tr_format!(
                                "The files changed during the edit: check the diff. {}",
                                "Les fichiers ont changé pendant l’édition : vérifie le diff. {}",
                                paused()
                            )
                        } else {
                            tr_format!(
                                "The thread doesn’t match the expected result. {}",
                                "Le fil ne correspond pas au résultat attendu. {}",
                                paused()
                            )
                        };
                        if receipt.matches && p.prompt.as_ref().is_some_and(|t| *t != receipt.prompt) {
                            edit.recovered = Some(Recovered {
                                turn: Some(p.turn),
                                text: p.prompt.clone().unwrap_or_default(),
                            });
                        } else if !receipt.prompt.trim().is_empty() {
                            edit.recovered = Some(Recovered {
                                turn: Some(i64::from(receipt.turn)),
                                text: receipt.prompt,
                            });
                        }
                        edit.redo = None;
                        edit.doubt = Some(Doubt {
                            op: p.op,
                            reason,
                            applied: Some(applied),
                        });
                    }
                    Some(Err(e)) if unchanged && files_same => {
                        edit.refusal = Some(tr_format!(
                            "Refused by the harness: {e}. Nothing changed in the thread or the files.",
                            "Refusé par le harness : {e}. Rien n’a changé dans le fil ni dans les fichiers.",
                        ));
                    }
                    answer => {
                        let e = match answer {
                            Some(Err(e)) => e,
                            _ => tr("the connection closed", "la connexion s’est fermée").into(),
                        };
                        if p.op == EditOp::Undo {
                            edit.recovered = Some(Recovered {
                                turn: Some(p.turn),
                                text: p.top.text.clone(),
                            });
                        }
                        edit.redo = None;
                        let applied = if applied && files_same {
                            Some(true)
                        } else if unchanged && files_same {
                            Some(false)
                        } else {
                            None
                        };
                        edit.doubt = Some(Doubt {
                            op: p.op,
                            applied,
                            reason: tr_format!(
                                "No confirmation from the harness ({e}). {}",
                                "Pas de confirmation du harness ({e}). {}",
                                paused()
                            ),
                        });
                    }
                }
                // Chaque constat contient deux transcriptions. Garder un historique court.
                if edit.reports.len() == 8 {
                    edit.reports.remove(0);
                }
                edit.reports.push(report);
            }
        }
        self.changed(cx);
        self.release_queue(task_id, cx);
    }

    /// La file de la session reprend après l'édition.
    fn release_queue(&mut self, task_id: &str, cx: &mut Context<Self>) {
        if !self.turn_edit_busy(task_id) && self.queues.contains_key(task_id) {
            self.pump(task_id, false, cx).detach();
        }
    }

    // ---------- perte du lien ----------

    /// Le lien se ferme : les éditions en vol et les suites encore valides seront relues à la
    /// reconnexion, avant toute autre action sur leur session. Aucune n'est relancée.
    pub(crate) fn turn_edits_lost(&mut self) {
        self.rt.history.reuses.clear();
        self.rt.history.bash_sources.clear();
        self.rewinds_lost();
        for edit in self.rt.history.edits.values_mut() {
            let sent = edit.pending.as_ref().is_some_and(|p| p.before.is_some());
            if sent && edit.doubt.is_none() {
                let op = edit.pending.as_ref().map_or(EditOp::Undo, |p| p.op);
                edit.doubt = Some(Doubt {
                    op,
                    applied: None,
                    reason: tr_format!(
                        "The connection closed during the edit. {}",
                        "La connexion s’est fermée pendant l’édition. {}",
                        paused()
                    ),
                });
                edit.redo = None;
            }
            if edit.pending.is_some() || edit.redo.is_some() || edit.doubt.is_some() {
                edit.needs_replay = true;
            }
            edit.phase = EditPhase::Ready;
            // Les réponses de l'ancien lien sont ignorées.
            edit.ticket = edit.ticket.wrapping_add(1_000_000);
        }
    }

    /// Reconnecté : relit le fil et les fichiers des sessions marquées, reconstruit leur journal,
    /// tranche l'effet de l'édition coupée. La file de ces sessions attend cette relecture. Relit
    /// aussi les reçus de variante du profil ([`AgentsStore::restore_variants`]).
    pub(crate) fn reconcile_turn_edits(&mut self, cx: &mut Context<Self>) {
        if self
            .rt
            .history
            .profile
            .as_ref()
            .is_none_or(|profile| *profile != self.draft_profile())
        {
            return;
        }
        // US06 : une variante interrompue redevient identifiable dès la connexion (lecture du
        // stockage seulement, rien n'est relancé).
        self.restore_variants(cx);
        self.reconcile_rewinds(cx);
        let ids: Vec<String> = self
            .rt
            .history
            .edits
            .iter()
            .filter(|(_, e)| e.needs_replay && e.phase == EditPhase::Ready)
            .map(|(id, _)| id.clone())
            .collect();
        if ids.is_empty() {
            return;
        }
        let client = Self::client(cx);
        for id in ids {
            let ticket = self.next_ticket();
            let known = self.known_seq(&id);
            let edit = self.edit_mut(&id);
            let op = edit.pending.as_ref().map_or(EditOp::Undo, |p| p.op);
            edit.phase = EditPhase::Replaying(op);
            edit.ticket = ticket;
            let (entries, changes) = (
                client.transcript(TaskCall::new(&id)),
                client.changes(TaskCall::new(&id)),
            );
            cx.spawn(async move |this, cx| {
                let (entries, changes) = futures::join!(entries, changes);
                let _ = this.update(cx, |s, cx| s.edit_replayed(&id, ticket, known, entries, changes, cx));
            })
            .detach();
        }
        self.changed(cx);
    }

    // ---------- récupération ----------

    /// Récupération indépendante : le texte du dernier message, lu dans le fil affiché, sans
    /// appel au harness et sans toucher au brouillon.
    pub fn recover_last_prompt(&mut self, task_id: &str, cx: &mut Context<Self>) -> bool {
        if self.turn_edit_busy(task_id) || self.reloading(task_id) {
            return false;
        }
        let Some(top) = self.observed_top(task_id) else {
            return false;
        };
        let edit = self.edit_mut(task_id);
        edit.recovered = Some(Recovered {
            turn: Some(top.turn),
            text: top.text,
        });
        edit.refusal = None;
        self.changed(cx);
        true
    }

    /// Verse le texte récupéré en tête du brouillon, sans en effacer le contenu.
    pub fn add_recovered_to_draft(&mut self, task_id: &str, cx: &mut Context<Self>) -> bool {
        if !self.connected || !matches!(self.link, HarnessLink::Ready) || self.turn_edit_busy(task_id) {
            return false;
        }
        let Some(text) = self
            .turn_edit(task_id)
            .and_then(|e| e.recovered.as_ref())
            .map(|r| r.text.clone())
        else {
            return false;
        };
        let drafts = crate::compose::drafts::DraftsStore::global(cx);
        let added = drafts.update(cx, |d, cx| {
            let mut draft = d.draft(task_id);
            if draft.text == text || draft.text.starts_with(&format!("{text}\n\n")) {
                return false;
            }
            draft.text = if draft.text.is_empty() {
                text
            } else {
                format!("{text}\n\n{}", draft.text)
            };
            d.set_draft(task_id, draft, cx);
            d.flush(task_id, cx)
        });
        if added {
            self.changed(cx);
        }
        added
    }

    /// Masque le texte récupéré, le motif d'expiration et le dernier refus (le rétablissement
    /// aussi). Sans effet pendant une édition ou un doute.
    pub fn dismiss_turn_edit(&mut self, task_id: &str, cx: &mut Context<Self>) -> bool {
        let Some(edit) = self
            .rt
            .history
            .edits
            .get_mut(task_id)
            .filter(|e| e.idle() && !e.reread_failed && e.doubt.is_none())
        else {
            return false;
        };
        edit.recovered = None;
        edit.expired = None;
        edit.refusal = None;
        edit.redo = None;
        self.changed(cx);
        true
    }

    /// Le fil a été relu : les éditions reprennent. Le texte récupéré reste.
    pub fn acknowledge_turn_edit(&mut self, task_id: &str, cx: &mut Context<Self>) -> bool {
        if self.turn_edit(task_id).is_some_and(|e| e.reread_failed && e.idle()) {
            self.edit_mut(task_id).needs_replay = true;
            self.reconcile_turn_edits(cx);
            return false;
        }
        let Some(edit) = self
            .rt
            .history
            .edits
            .get_mut(task_id)
            .filter(|e| e.idle() && e.doubt.is_some())
        else {
            return false;
        };
        edit.doubt = None;
        edit.refusal = None;
        self.changed(cx);
        true
    }
}
