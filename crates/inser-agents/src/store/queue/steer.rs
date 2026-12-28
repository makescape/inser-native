//! Guider le tour en cours (US01, `harness_steer`) : un chemin distinct de la file et de
//! l'interruption. Une consigne vise le tour visible, texte seul ; rien n'est mis en file, rien
//! n'est arrêté, rien ne part par `harness_send`.
//!
//! L'intention (profil, session, tour attendu, tentative locale, texte envoyé) est écrite dans le
//! stockage local avant l'appel : refusée, rien ne part. Seul `steered` atteste la réception et ne
//! retire du brouillon que la version envoyée. `busy`, `unsupported`, `unavailable` et `rejected`
//! gardent le texte et le disent. `uncertain`, une réponse perdue ou une fenêtre fermée pendant
//! l'envoi laissent la consigne « à vérifier » : aucune autre ne part sur cette session, rien n'est
//! renvoyé seul. Le journal se consulte avant de décider ; un texte identique au fil ne prouve
//! rien, la tentative ne portant aucune clé.
//!
//! Un avis (reçue, occupé, refusée…) part avec le tour pendant lequel il a été dit ; celui de
//! réception, dès que le journal du harness dit la consigne lue (`turn.steer_confirmed`).

use inser_core::i18n::tr;
use inser_core::tr_format;

use std::collections::{HashMap, HashSet};

use gpui_kit::{Context, Task};
use serde_json::{Value, json};

use super::super::*;
use crate::compose::drafts::{Draft, DraftsStore};
use crate::compose::storage::{StoreName, local_store, storage_error};
use crate::thread::goals::is_goal_command;

mod queued;

/// Suffixe de la clé d'une intention dans la table des brouillons. Une version qui ne le connaît
/// pas y lit un brouillon vide, d'une session qui n'existe pas : rien ne s'affiche.
pub const STEER_KEY_SUFFIX: &str = "#guidage";

/// Lignes du journal relues pour une vérification.
const JOURNAL_LIMIT: u32 = 200;
/// Lignes montrées.
const JOURNAL_SHOWN: usize = 20;
/// Le rythme de relecture du journal tant que l'avis de réception est montré : aucun harness ne
/// pousse `turn.steer_confirmed` à ses clients.
pub(in crate::store) const RECEIPT_EVERY: std::time::Duration = std::time::Duration::from_secs(3);

/// Le journal des harness : la consigne prise par le moteur, puis sa lecture confirmée
/// (`messageSeq` : le rang de la première).
const STEERED: &str = "turn.steered";
const STEER_CONFIRMED: &str = "turn.steer_confirmed";

/// L'état du guidage propre à la fenêtre.
#[derive(Default)]
pub(in crate::store) struct SteerRuntime {
    /// Le dossier de données du harness de ce lien (`dataDir`).
    profile: Option<String>,
    /// Les moteurs qui ont répondu `unsupported` sur ce lien : l'action leur est retirée.
    unsupported: HashSet<String>,
    /// Les tentatives dont l'appel attend sa réponse dans cette fenêtre.
    in_flight: HashSet<String>,
    /// Une entrée illisible ne doit jamais être remplacée par une nouvelle tentative.
    corrupt: HashSet<String>,
    /// Les intentions gardées ont été relues.
    loaded: bool,
    /// Quand le dernier résultat de chaque session a été dit.
    said: HashMap<String, Said>,
}

/// Le moment d'un résultat ([`SteerNotice`]), qui décide de sa durée à l'écran.
struct Said {
    /// Distingue deux résultats de la même session.
    stamp: u64,
    /// Le tour en cours à ce moment.
    turn: Option<u32>,
    /// Ce tour est fini.
    over: bool,
    /// Le harness a dit que le moteur a lu la consigne.
    read: bool,
}

/// Le journal dit-il lue la dernière consigne reçue par le tour `turn` de `task_id` ?
fn steer_read(events: &[JournalEvent], task_id: &str, turn: u32) -> bool {
    let of_turn = |kind: &'static str| events.iter().filter(move |e| e.task_id == task_id && e.turn == Some(i64::from(turn)) && e.kind == kind);
    of_turn(STEERED).map(|e| e.seq).max().is_some_and(|message| {
        of_turn(STEER_CONFIRMED).any(|e| e.payload.get("messageSeq").and_then(Value::as_i64) == Some(message))
    })
}

fn key_of(task_id: &str) -> String {
    format!("{task_id}{STEER_KEY_SUFFIX}")
}

/// L'entrée gardée : un brouillon vide pour les versions qui l'ignorent, l'intention à côté.
fn stored(intent: &SteerIntent) -> Value {
    json!({ "text": "", "files": [], "guidage": intent })
}

/// Une commande de gestion (`/goal`, `/compact`…) : elle ne se glisse pas dans un tour.
pub fn management_command(text: &str) -> bool {
    let first = text.split_whitespace().next().unwrap_or_default();
    first.strip_prefix('/').is_some_and(|name| {
        name.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    })
}

fn new_attempt(now: i64) -> String {
    format!("steer-{now}-{:016x}", rand::random::<u64>())
}

impl AgentsStore {
    /// Le tour en cours que montre le fil : le plus grand numéro de tour de son transcript, tant
    /// que la session travaille.
    pub fn visible_turn(&self, task_id: &str) -> Option<u32> {
        let task = self.tasks.get(task_id)?;
        if task.state != TaskState::Running {
            return None;
        }
        let turn = self.logs.get(task_id)?.entries.iter().filter_map(|e| e.turn).max()?;
        u32::try_from(turn).ok().filter(|t| *t > 0)
    }

    /// Ce que « Guider ce tour » peut faire maintenant, et sinon pourquoi.
    pub fn steer_offer(&self, task_id: &str) -> SteerOffer {
        if self.fresh_context_armed(task_id) {
            return SteerOffer::Unavailable(tr("Check /clear in the thread first.", "Vérifie d’abord le choix /clear dans le fil.").into());
        }
        let Some(task) = self.tasks.get(task_id) else {
            return SteerOffer::Unavailable(tr("Unknown session.", "Session inconnue.").into());
        };
        if self.steering.intents.contains_key(task_id) {
            return SteerOffer::Pending;
        }
        if !self.session_method("harness_steer", self.session_protocols.steer_protocol) {
            return SteerOffer::Absent;
        }
        if !self.steering_offered(&task.engine) || self.rt.steer.unsupported.contains(&task.engine) {
            // Bash nomme les siens « Grok (Bash) » : le harness n'aide pas à comprendre ce refus.
            let name = self.engines.iter().find(|e| e.id == task.engine).map_or(task.engine.as_str(), |e| e.name.strip_suffix(" (Bash)").unwrap_or(&e.name));
            return SteerOffer::Unavailable(tr_format!(
                "{name} can’t take guidance during a turn here. Your text stays: queue it, or send it now and interrupt.",
                "{name} ne peut pas être guidé pendant un tour ici. Ton texte reste : mets-le en file, ou envoie-le maintenant en interrompant."
            ));
        }
        match self.visible_turn(task_id) {
            Some(turn) => SteerOffer::Ready { turn },
            None => SteerOffer::Unavailable(tr(
                "No turn is running. Your text stays: send it as a new message.",
                "Aucun tour en cours. Ton texte reste : envoie-le comme nouveau message.",
            ).into()),
        }
    }

    /// Le dernier résultat de guidage de `task_id` à montrer. Il ne parle que du tour pendant lequel il
    /// a été dit : il disparaît avec lui, et « reçue » dès que le moteur a lu la consigne. Seul « ce tour
    /// n'accepte plus de consigne » se lit encore après la fin du tour, jusqu'au départ du suivant.
    pub fn steer_notice(&self, task_id: &str) -> Option<&SteerNotice> {
        let notice = self.steering.notices.get(task_id)?;
        let said = self.rt.steer.said.get(task_id)?;
        let turn = self.visible_turn(task_id);
        let shown = match notice.outcome {
            SteerOutcome::Unavailable => turn.is_none() || turn == said.turn,
            SteerOutcome::Received => !said.over && !said.read && turn.is_some() && turn == said.turn,
            _ => !said.over && turn == said.turn,
        };
        shown.then_some(notice)
    }

    /// Le tour de `task_id` est fini : son avis ne revient pas au suivant, même le temps que le fil le
    /// montre.
    pub(in crate::store) fn steer_turn_over(&mut self, task_id: &str) {
        if let Some(said) = self.rt.steer.said.get_mut(task_id) {
            said.over = true;
        }
    }

    /// Relit le journal tant que l'avis de réception `stamp` est montré, jusqu'à la confirmation.
    fn await_steer_read(&mut self, task_id: &str, stamp: u64, turn: u32, cx: &mut Context<Self>) {
        let (generation, task_id) = (self.rt.generation, task_id.to_owned());
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(RECEIPT_EVERY).await;
                let Ok(Some(read)) = this.update(cx, |s, cx| {
                    let current = s.rt.generation == generation && s.rt.steer.said.get(&task_id).is_some_and(|said| said.stamp == stamp);
                    (current && s.steer_notice(&task_id).is_some()).then(|| {
                        let kinds = [STEERED, STEER_CONFIRMED].map(String::from).to_vec();
                        Self::client(cx).journal(JournalCall { limit: JOURNAL_LIMIT, task_id: Some(task_id.clone()), kinds: Some(kinds), ..Default::default() })
                    })
                }) else { return };
                // Un journal illisible ne dit rien : l'avis part au plus tard avec le tour.
                if !read.await.is_ok_and(|events| steer_read(&events, &task_id, turn)) {
                    continue;
                }
                let _ = this.update(cx, |s, cx| {
                    if let Some(said) = s.rt.steer.said.get_mut(&task_id).filter(|said| said.stamp == stamp) {
                        said.read = true;
                        s.changed_volatile(cx);
                    }
                });
                return;
            }
        })
        .detach();
    }

    pub fn dismiss_steer_notice(&mut self, task_id: &str, cx: &mut Context<Self>) {
        if self.steering.notices.remove(task_id).is_some() {
            self.changed_volatile(cx);
        }
    }

    fn steer_said(&mut self, task_id: &str, outcome: SteerOutcome, text: String, cx: &mut Context<Self>) {
        let stamp = self.rt.steer.said.get(task_id).map_or(1, |said| said.stamp + 1);
        self.rt.steer.said.insert(task_id.to_owned(), Said { stamp, turn: self.visible_turn(task_id), over: false, read: false });
        self.steering.notices.insert(task_id.to_string(), SteerNotice { outcome, text });
        self.changed_volatile(cx);
    }

    fn steer_refused(&mut self, task_id: &str, text: String, cx: &mut Context<Self>) -> Result<(), String> {
        self.steer_said(task_id, SteerOutcome::Refused, text.clone(), cx);
        Err(text)
    }

    /// « Guider ce tour » : `text` pour le tour `expected_turn` que montrait le fil. Revalide tout
    /// au clic ; `Err` : rien n'est parti, le texte reste au brouillon. `files` : les pièces
    /// jointes du brouillon, jamais envoyées par ce chemin.
    pub fn steer_turn(&mut self, task_id: &str, expected_turn: u32, text: &str, files: usize, cx: &mut Context<Self>) -> Result<(), String> {
        self.steer_turn_from(task_id, expected_turn, text, files, None, cx)
    }

    /// [`Self::steer_turn`] ; `origin` : le client MCP qui a écrit la consigne (US90), envoyé
    /// seulement si l'hôte l'annonce. La tentative locale ne le garde pas : une consigne n'est
    /// jamais renvoyée seule.
    pub(crate) fn steer_turn_from(
        &mut self, task_id: &str, expected_turn: u32, text: &str, files: usize, origin: Option<MessageOrigin>, cx: &mut Context<Self>,
    ) -> Result<(), String> {
        self.load_steers(cx);
        if !self.rt.steer.loaded || self.rt.steer.corrupt.contains(task_id) {
            return self.steer_refused(task_id, tr(
                "Nothing was sent: earlier guidance can’t be read from local storage. Your text stays.",
                "Rien n’est parti : les consignes précédentes sont illisibles dans le stockage local. Ton texte reste.",
            ).into(), cx);
        }
        if let Some(pending) = self.steering.intents.get(task_id) {
            let why = match pending.phase {
                SteerPhase::Sending => tr(
                    "An instruction for this turn is still being sent. Nothing else was sent.",
                    "Une consigne pour ce tour est encore en cours d’envoi. Rien d’autre n’est parti.",
                ),
                SteerPhase::Unverified => tr(
                    "The previous instruction is still unverified. Check the log before deciding: nothing else was sent.",
                    "La consigne précédente reste à vérifier. Consulte le journal avant de décider : rien d’autre n’est parti.",
                ),
            };
            // Le doublon est bloqué sans effacer ce que montre la consigne en attente.
            return Err(why.into());
        }
        if files > 0 {
            return self.steer_refused(task_id, tr(
                "Guidance takes text only. Nothing was sent: remove the attachments, or queue the message.",
                "Le guidage n’accepte que du texte. Rien n’est parti : retire les pièces jointes, ou mets le message en file.",
            ).into(), cx);
        }
        if management_command(text) || is_goal_command(text) {
            return self.steer_refused(task_id, tr(
                "A command can’t guide a turn. Nothing was sent: queue it to run after this turn.",
                "Une commande ne peut pas guider un tour. Rien n’est parti : mets-la en file pour après ce tour.",
            ).into(), cx);
        }
        if let Some(reason) = steer_text_refusal(text) {
            return self.steer_refused(task_id, reason, cx);
        }
        match self.steer_offer(task_id) {
            SteerOffer::Ready { turn } if turn == expected_turn => {}
            SteerOffer::Ready { turn } => {
                return self.steer_refused(task_id, tr_format!(
                    "Turn {expected_turn} was replaced by turn {turn}. Nothing was sent and nothing was stopped: your text stays. Read the thread, then guide turn {turn} or queue it.",
                    "Le tour {turn} a remplacé le tour {expected_turn}. Rien n’est parti, rien n’est arrêté : ton texte reste. Relis le fil, puis guide le tour {turn} ou mets-le en file."
                ), cx);
            }
            SteerOffer::Pending => return Err(tr("An instruction is already pending.", "Une consigne attend déjà.").into()),
            SteerOffer::Unavailable(reason) => return self.steer_refused(task_id, reason, cx),
            SteerOffer::Absent => {
                return self.steer_refused(task_id, tr(
                    "This harness doesn’t offer guidance during a turn. Nothing was sent: queue your text, or send it now and interrupt.",
                    "Ce harness ne propose pas de guider un tour. Rien n’est parti : mets ton texte en file, ou envoie-le maintenant en interrompant.",
                ).into(), cx);
            }
        }
        let engine = self.tasks.get(task_id).map(|t| t.engine.clone()).unwrap_or_default();
        let now = crate::now_ms();
        let intent = SteerIntent {
            attempt: new_attempt(now),
            queued_id: None,
            task_id: task_id.to_string(),
            profile: self.rt.steer.profile.clone().unwrap_or_default(),
            engine,
            turn: expected_turn,
            text: text.to_string(),
            at: now,
            phase: SteerPhase::Sending,
            reason: None,
        };
        // Écrite avant l'appel : une fenêtre fermée pendant l'envoi la retrouve à vérifier.
        if let Err(e) = local_store(cx).put(StoreName::Drafts, &key_of(task_id), &stored(&intent)) {
            return self.steer_refused(task_id, tr_format!(
                "Nothing was sent: local storage refused to save the instruction ({}). Your text stays.",
                "Rien n’est parti : le stockage local refuse d’écrire la consigne ({}). Ton texte reste.",
                storage_error(&e)
            ), cx);
        }
        self.steering.intents.insert(task_id.to_string(), intent.clone());
        self.steering.notices.remove(task_id);
        self.rt.steer.in_flight.insert(intent.attempt.clone());
        self.changed_volatile(cx);
        self.send_steer(&intent, origin, cx);
        Ok(())
    }

    fn send_steer(&mut self, intent: &SteerIntent, origin: Option<MessageOrigin>, cx: &mut Context<Self>) {
        let task_id = intent.task_id.clone();
        let attempt = intent.attempt.clone();
        let generation = self.rt.generation;
        let call = SteerTurn { task_id: task_id.clone(), expected_turn: intent.turn, text: intent.text.clone(), origin: self.origin_to_send(origin) };
        let read = Self::client(cx).steer(call);
        cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |s, cx| {
                if s.rt.generation == generation { s.steer_answered(&task_id, &attempt, result, cx); }
            });
        })
        .detach();
    }

    /// Une réponse de la connexion précédente ne doit pas vider le nouveau brouillon.
    fn steer_answered(&mut self, task_id: &str, attempt: &str, result: Result<SteerResult, String>, cx: &mut Context<Self>) {
        if !self.rt.steer.in_flight.remove(attempt) { return; }
        let Some(intent) = self.steering.intents.get(task_id).filter(|i| i.attempt == attempt).cloned() else { return };
        let status = match result {
            Ok(r) => r.status,
            // Un hôte qui ne connaît pas la méthode n'a rien pu recevoir.
            Err(e) if crate::harness::unknown_method(&e, "harness_steer") => SteerStatus::Unsupported,
            Err(e) => {
                let why = tr_format!(
                    "The response was lost ({e}). The engine may have received it.",
                    "La réponse s’est perdue ({e}). Le moteur l’a peut-être reçue."
                );
                return self.steer_unverified(task_id, why, cx);
            }
        };
        let turn = intent.turn;
        let (outcome, text) = match status {
            SteerStatus::Uncertain => {
                let why = tr(
                    "The harness couldn’t confirm that the engine received it.",
                    "Le harness n’a pas pu confirmer que le moteur l’a reçue.",
                );
                return self.steer_unverified(task_id, why.into(), cx);
            }
            SteerStatus::Steered => (SteerOutcome::Received, tr_format!(
                "Turn {turn} received the instruction. Its effect isn’t guaranteed: follow the thread.",
                "Le tour {turn} a reçu la consigne. Son effet n’est pas garanti : suis le fil."
            )),
            SteerStatus::Busy => (SteerOutcome::Busy, tr(
                "The engine was busy and didn’t take the instruction. Your text stays: try again, or queue it.",
                "Le moteur était occupé et n’a pas pris la consigne. Ton texte reste : réessaie, ou mets-le en file.",
            ).into()),
            SteerStatus::Unsupported => {
                self.rt.steer.unsupported.insert(intent.engine.clone());
                (SteerOutcome::Unsupported, tr(
                    "This engine doesn’t accept guidance during a turn. Your text stays: queue it, or send it now and interrupt.",
                    "Ce moteur n’accepte pas de consigne pendant un tour. Ton texte reste : mets-le en file, ou envoie-le maintenant en interrompant.",
                ).into())
            }
            SteerStatus::Unavailable => {
                // Le tour a fini ou changé : le fil est relu avant toute nouvelle décision.
                self.load_transcript(task_id, true, cx).detach();
                (SteerOutcome::Unavailable, tr_format!(
                    "Turn {turn} no longer accepts instructions: it ended or was replaced. Nothing was stopped and your text stays. Read the thread, then choose again.",
                    "Le tour {turn} n’accepte plus de consigne : il est fini ou remplacé. Rien n’est arrêté et ton texte reste. Relis le fil, puis choisis de nouveau."
                ))
            }
            SteerStatus::Rejected => (SteerOutcome::Rejected, tr(
                "The engine refused the instruction. Your text stays: reword it, or queue it.",
                "Le moteur a refusé la consigne. Ton texte reste : reformule-la, ou mets-la en file.",
            ).into()),
        };
        let text = if intent.queued_id.is_some() {
            let text = match outcome {
                SteerOutcome::Busy => tr("The engine is busy. The message stays in the paused queue.",
                    "Le moteur est occupé. Le message reste dans la file suspendue.").into(),
                SteerOutcome::Unsupported => tr("This engine does not accept guidance. The message stays in the paused queue.",
                    "Ce moteur n’accepte pas le guidage. Le message reste dans la file suspendue.").into(),
                SteerOutcome::Rejected => tr("The engine refused guidance. The message stays in the paused queue.",
                    "Le moteur a refusé la consigne. Le message reste dans la file suspendue.").into(),
                SteerOutcome::Unavailable => tr_format!("Turn {turn} no longer accepts guidance. The message stays in the paused queue.",
                    "Le tour {turn} n’accepte plus de consigne. Le message reste dans la file suspendue."),
                _ => text,
            };
            if let Err(e) = self.finish_queued_steer(&intent, outcome == SteerOutcome::Received, &text, cx) {
                return self.steer_unverified(task_id, e, cx);
            }
            if self.visible_turn(task_id) != Some(turn) { return }
            text
        } else {
            self.forget_steer(task_id, cx);
            if outcome == SteerOutcome::Received {
                Self::drop_sent_version(task_id, &intent.text, cx);
            }
            text
        };
        self.steer_said(task_id, outcome, text, cx);
        if outcome == SteerOutcome::Received
            && let Some(stamp) = self.rt.steer.said.get(task_id).map(|said| said.stamp)
        {
            self.await_steer_read(task_id, stamp, turn, cx);
        }
    }

    /// Rien ne prouve la réception : la consigne reste « à vérifier », gardée, et bloque un doublon.
    fn steer_unverified(&mut self, task_id: &str, reason: String, cx: &mut Context<Self>) {
        let Some(intent) = self.steering.intents.get_mut(task_id) else { return };
        intent.phase = SteerPhase::Unverified;
        intent.reason = Some(reason);
        if intent.queued_id.is_some() {
            self.changed_volatile(cx);
            return;
        }
        let value = stored(intent);
        // Refusée, l'entrée dit encore « en cours d'envoi » : relue, elle sera aussi à vérifier.
        let _ = local_store(cx).put(StoreName::Drafts, &key_of(task_id), &value);
        self.changed_volatile(cx);
    }

    /// Une intention résolue quitte le stockage. Refusé : elle reviendra « à vérifier » au prochain
    /// lancement, ce qui est dit.
    fn forget_steer(&mut self, task_id: &str, cx: &mut Context<Self>) {
        if let Some(intent) = self.steering.intents.remove(task_id) {
            self.steering.journals.remove(&intent.attempt);
        }
        if let Err(e) = local_store(cx).delete(StoreName::Drafts, &key_of(task_id)) {
            Self::toast(
                cx,
                tr_format!(
                    "Local storage kept a record of this instruction ({}). It may show as unverified after a restart.",
                    "Le stockage local garde une trace de cette consigne ({}). Elle pourra revenir « à vérifier » au prochain lancement.",
                    storage_error(&e)
                ),
                Tone::Warning,
            );
        }
    }

    /// Un accusé retire du brouillon la version envoyée, jamais un texte retouché depuis.
    fn drop_sent_version(task_id: &str, sent: &str, cx: &mut Context<Self>) {
        let drafts = DraftsStore::global(cx);
        drafts.update(cx, |d, cx| {
            d.recover(task_id, cx);
            let draft = d.draft(task_id);
            if draft.text == sent && draft.files.is_empty() {
                d.set_draft(task_id, Draft::default(), cx);
                d.flush(task_id, cx);
            }
        });
    }

    /// Relit, une fois, les intentions gardées. Une intention « en cours d'envoi » sans appel dans
    /// cette fenêtre devient « à vérifier ». Table illisible : rien n'est tenu pour relu, aucun
    /// guidage ne part.
    pub(in crate::store) fn load_steers(&mut self, cx: &mut Context<Self>) {
        if self.rt.steer.loaded {
            return;
        }
        let Ok(table) = local_store(cx).read(StoreName::Drafts) else { return };
        // Une entrée illisible peut être une intention : le guidage attend sa relecture.
        if table.broken.iter().any(|k| k.ends_with(STEER_KEY_SUFFIX) || !k.contains('#') && k.ends_with(".json")) {
            return;
        }
        self.rt.steer.loaded = true;
        for (key, raw) in table.entries {
            let Some(task_id) = key.strip_suffix(STEER_KEY_SUFFIX) else { continue };
            let Some(intent) = raw.get("guidage")
                .and_then(|v| serde_json::from_value::<SteerIntent>(v.clone()).ok())
                .filter(|i| i.task_id == task_id && i.turn > 0 && !i.attempt.is_empty() && steer_text_refusal(&i.text).is_none())
            else {
                self.rt.steer.corrupt.insert(task_id.to_string());
                continue;
            };
            self.steering.intents.entry(task_id.to_owned()).or_insert(intent);
        }
        self.changed_volatile(cx);
    }

    /// À chaque connexion : intentions relues, celles restées « en cours d'envoi » sans appel
    /// passent « à vérifier », et les journaux consultés sur l'ancien lien sont oubliés.
    pub(in crate::store) fn reconcile_steers(&mut self, cx: &mut Context<Self>) {
        self.load_steers(cx);
        self.restore_queued_steers(cx);
        self.steering.journals.clear();
        let stale: Vec<String> = self
            .steering
            .intents
            .values()
            .filter(|i| i.phase == SteerPhase::Sending && !self.rt.steer.in_flight.contains(&i.attempt))
            .map(|i| i.task_id.clone())
            .collect();
        for task_id in stale {
            let why = tr(
                "The window closed or the link dropped while sending. The engine may have received it.",
                "La fenêtre s’est fermée ou le lien s’est coupé pendant l’envoi. Le moteur l’a peut-être reçue.",
            );
            self.steer_unverified(&task_id, why.into(), cx);
        }
        self.changed_volatile(cx);
    }

    pub(crate) fn connected_profile(&self) -> Option<&str> {
        self.rt.steer.profile.as_deref().filter(|s| !s.trim().is_empty())
    }

    /// Identité du répertoire annoncé, sans recopier son chemin dans les pièces privées.
    pub fn draft_profile(&self) -> String {
        let kind = if self.is_bash() { "bash" } else if matches!(self.rpc_protocol, Some(1 | 2)) { "legacy" } else { "kernel" };
        match self.connected_profile() {
            Some(data_dir) => format!("{kind}-{}", crate::compose::excerpts::digest(data_dir)),
            None => kind.to_string(),
        }
    }

    /// Le statut lu : le profil de ce lien.
    pub(in crate::store) fn learn_steering_profile(&mut self, status: Option<&HarnessStatus>) {
        if let Some(status) = status {
            self.rt.steer.profile = status.data_dir.clone();
        }
    }

    /// Le lien change : capacités et profil seront relus.
    pub(in crate::store) fn forget_steering_link(&mut self) {
        self.forget_queued_steers();
        self.rt.steer.profile = None;
        self.rt.steer.unsupported.clear();
        self.rt.steer.in_flight.clear();
        self.rt.steer.said.clear();
        self.steering.journals.clear();
        self.steering.notices.clear();
    }

    /// Le journal relu pour la consigne à vérifier de `task_id`, s'il l'a été sur ce lien.
    pub fn steer_journal(&self, task_id: &str) -> Option<&SteerJournal> {
        let attempt = &self.steering.intents.get(task_id)?.attempt;
        self.steering.journals.get(attempt)
    }

    /// « Consulter le journal » : les derniers événements de la session, ceux du tour visé d'abord
    /// signalés par leur numéro. Un autre profil ne se lit pas : rien n'y prouverait cette tentative.
    pub fn read_steer_journal(&mut self, task_id: &str, cx: &mut Context<Self>) -> Task<()> {
        let Some(intent) = self.steering.intents.get(task_id).filter(|i| i.phase == SteerPhase::Unverified).cloned() else {
            return Task::ready(());
        };
        if !self.connected || !matches!(self.link, HarnessLink::Ready) {
            self.steering.journals.insert(intent.attempt, SteerJournal::Failed(tr(
                "The harness isn’t connected. Reconnect, then check the log.",
                "Le harness n’est pas connecté. Reconnecte-le, puis consulte le journal.",
            ).into()));
            self.changed_volatile(cx);
            return Task::ready(());
        }
        if self.rt.steer.profile.as_deref().unwrap_or_default() != intent.profile {
            self.steering.journals.insert(intent.attempt, SteerJournal::Failed(tr(
                "This instruction was sent from another harness profile. Its log can’t be read here: reconnect that profile to check it.",
                "Cette consigne est partie depuis un autre profil du harness. Son journal ne se lit pas ici : reconnecte ce profil pour la vérifier.",
            ).into()));
            self.changed_volatile(cx);
            return Task::ready(());
        }
        self.steering.journals.insert(intent.attempt.clone(), SteerJournal::Reading);
        self.changed_volatile(cx);
        let generation = self.rt.generation;
        let read = Self::client(cx).journal(JournalCall { limit: JOURNAL_LIMIT, task_id: Some(task_id.to_string()), ..Default::default() });
        let task_id = task_id.to_string();
        cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |s, cx| {
                if s.rt.generation != generation || s.steering.intents.get(&task_id).is_none_or(|i| i.attempt != intent.attempt) {
                    return;
                }
                let journal = match result {
                    Ok(events) => {
                        let mut lines: Vec<SteerJournalLine> = events
                            .into_iter()
                            .filter(|e| e.task_id == task_id)
                            .map(|e| SteerJournalLine { seq: e.seq, ts_ms: e.ts_ms, turn: e.turn, kind: e.kind })
                            .collect();
                        lines.sort_by_key(|l| std::cmp::Reverse(l.seq));
                        lines.truncate(JOURNAL_SHOWN);
                        SteerJournal::Read(lines)
                    }
                    Err(e) => SteerJournal::Failed(tr_format!("Could not read the log: {e}", "Journal illisible : {e}")),
                };
                s.steering.journals.insert(intent.attempt.clone(), journal);
                s.changed_volatile(cx);
            });
        })
    }

    /// La décision après lecture du journal : `received`, la consigne est tenue pour reçue (sa
    /// version envoyée quitte le brouillon) ; sinon elle est abandonnée et le texte reste. Rien ne
    /// part, rien n'est arrêté. `Err` : le journal n'a pas été lu sur ce lien, ou le stockage refuse.
    pub fn resolve_steer(&mut self, task_id: &str, received: bool, cx: &mut Context<Self>) -> Result<(), String> {
        let Some(intent) = self.steering.intents.get(task_id).cloned() else { return Ok(()) };
        if intent.phase != SteerPhase::Unverified || !matches!(self.link, HarnessLink::Ready)
            || self.rt.steer.profile.as_deref().unwrap_or_default() != intent.profile
            || !matches!(self.steering.journals.get(&intent.attempt), Some(SteerJournal::Read(_)))
        {
            return Err(tr(
                "Check the log on this connection before deciding.",
                "Consulte le journal sur cette connexion avant de décider.",
            ).into());
        }
        if intent.queued_id.is_some() {
            let reason = tr("Instruction kept in the queue. Review it before resuming.",
                "Consigne gardée dans la file. Relis-la avant de reprendre.");
            return self.finish_queued_steer(&intent, received, reason, cx);
        }
        if !received {
            // Le brouillon a pu changer dans une autre fenêtre, ou ne pas avoir été
            // enregistré avant la coupure. Garder les deux textes sans jamais les envoyer.
            let kept = DraftsStore::global(cx).update(cx, |drafts, cx| {
                drafts.recover(task_id, cx);
                let mut draft = drafts.draft(task_id);
                if draft.text != intent.text && !draft.text.ends_with(&format!("\n\n{}", intent.text)) {
                    if !draft.text.is_empty() {
                        draft.text.push_str("\n\n");
                    }
                    draft.text.push_str(&intent.text);
                    drafts.set_draft(task_id, draft, cx);
                }
                drafts.flush(task_id, cx)
            });
            if !kept {
                return Err(tr(
                    "The draft could not be saved. The instruction is still available for review.",
                    "Impossible de conserver le brouillon. La consigne reste à vérifier.",
                ).into());
            }
        }
        if let Err(e) = local_store(cx).delete(StoreName::Drafts, &key_of(task_id)) {
            return Err(tr_format!(
                "Local storage refused the change ({}). The instruction stays unverified.",
                "Le stockage local refuse la modification ({}). La consigne reste à vérifier.",
                storage_error(&e)
            ));
        }
        self.steering.intents.remove(task_id);
        self.steering.journals.remove(&intent.attempt);
        if received {
            Self::drop_sent_version(task_id, &intent.text, cx);
        }
        self.steering.notices.remove(task_id);
        self.changed_volatile(cx);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Seule la confirmation de la dernière consigne du tour compte : ni celle d'une consigne
    /// d'avant, ni celle d'un autre tour ou d'une autre session.
    #[test]
    fn lecture_confirmee_de_la_derniere_consigne() {
        let event = |seq, task: &str, turn, kind: &str, message: Option<i64>| JournalEvent {
            seq,
            ts_ms: 0,
            task_id: task.into(),
            turn: Some(turn),
            kind: kind.into(),
            payload: message.map(|m| ("messageSeq".to_string(), json!(m))).into_iter().collect(),
        };
        let mut log = vec![event(3, "a", 2, STEERED, None), event(4, "a", 2, STEER_CONFIRMED, Some(3))];
        assert!(steer_read(&log, "a", 2));
        assert!(!steer_read(&log, "a", 3) && !steer_read(&log, "b", 2) && !steer_read(&[], "a", 2));
        log.push(event(7, "a", 2, STEERED, None));
        assert!(!steer_read(&log, "a", 2), "la seconde consigne attend encore");
        log.push(event(9, "a", 2, STEER_CONFIRMED, Some(7)));
        assert!(steer_read(&log, "a", 2));
    }

    #[test]
    fn commandes_de_gestion() {
        for text in ["/goal finir", "  /compact", "/model-x"] {
            assert!(management_command(text), "{text}");
        }
        for text in ["garde l’API publique", "/usr/bin/env est cassé", "/ seul", "a /goal", "/1x"] {
            assert!(!management_command(text), "{text}");
        }
    }

    #[test]
    fn l_intention_gardee_se_lit_comme_un_brouillon_vide_par_une_version_ancienne() {
        let intent = SteerIntent {
            attempt: "steer-1-0".into(),
            queued_id: None,
            task_id: "desk-abc".into(),
            profile: "/profil".into(),
            engine: "codex".into(),
            turn: 7,
            text: "garde l’API publique".into(),
            at: 1,
            phase: SteerPhase::Sending,
            reason: None,
        };
        let value = stored(&intent);
        assert_eq!(crate::compose::drafts::parse_draft(&value), Some(Draft::default()));
        assert_eq!(serde_json::from_value::<SteerIntent>(value["guidage"].clone()).unwrap(), intent);
        assert_eq!(value["guidage"]["phase"], "sending");
        assert!(value["guidage"].get("reason").is_none());
    }
}
