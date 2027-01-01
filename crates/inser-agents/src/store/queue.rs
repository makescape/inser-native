//! File d'attente des messages (lot 3, AC-3.2 et AC-3.3 ; logique pure dans `compose::queue`) :
//! ce qu'écrit le compositeur d'une session, gardé dans le stockage local (port de `store.ts`).

use inser_core::i18n::tr;
use inser_core::tr_format;

use std::collections::BTreeSet;

use gpui_kit::{Context, Task};
use serde_json::Value;

use super::*;
use crate::compose::drafts::{Draft, DraftsStore};
use crate::compose::queue::{
    Destination, Hold, KEPT_PAUSE, NewMessage, QueueState, QueuedMessage, RunView, Step, delivered, empty_queue, enqueue, flying, goes_to_queue,
    key_conflict, key_digest, move_up, new_message_id, next_step, occupied_refusal, proof_of, refused, removed, resend,
    restored, send_now, settled, uncertain, waiting_count, with_hold,
};
use crate::compose::storage::{LocalStore, StoreName, local_store, storage_error};
use super::relay::Admission;
use crate::review::actions::correction::{Confirmed, queue_review};
use crate::thread::goals::{bash_goal_unavailable, is_goal_command};

mod correction;
mod edit;
mod sent_quotes;
mod steer;
pub(super) use sent_quotes::Quotes;
pub(super) use steer::SteerRuntime;
#[cfg(test)]
pub(super) use steer::RECEIPT_EVERY;

pub(super) fn saved_message(name: StoreName, key: &str, raw: Value) -> Option<QueuedMessage> {
    let m: QueuedMessage = serde_json::from_value(raw).ok()?;
    (m.id == key && correction::table(&m) == name).then_some(m)
}

pub(super) fn foreign_message(m: &QueuedMessage, profile: &str) -> bool {
    m.bash || m.correction.as_ref().is_some_and(|c| c.profile != profile) || m.draft.as_ref().is_some_and(|d| d.profile != profile)
}

/// Messages lus au journal par tâche pour une vérification.
const PROOF_LIMIT: u32 = 200;

/// L'écho d'un message qui part : son texte (sinon les noms de ses fichiers), après le dernier
/// `seq` connu du transcript.
fn echo_of(m: &QueuedMessage, log: Option<&TaskLog>, switching: bool) -> Echo {
    let text = if m.text.trim().is_empty() { m.files.iter().map(|f| f.name.as_str()).collect::<Vec<_>>().join(", ") } else { m.text.clone() };
    let after_seq = log.and_then(|l| l.entries.iter().map(|e| e.seq).max()).unwrap_or(i64::MIN);
    Echo { id: m.id.clone(), text, ts: crate::now_ms(), after_seq, running_seen: false, switching }
}

/// Issue d'un retrait de la file : fait, message effacé mais suspension temporaire restée
/// (sur disque peut-être), ou message encore écrit.
enum Removal {
    Done,
    HoldLeft(String),
    Kept(String),
}

/// Intentions exclusives à l'admission. Aucune ne se déduit du texte.
enum QueueAction {
    /// Les pièces typées du compositeur viennent d’être vérifiées.
    Draft(Option<u32>),
    /// La destination confirmée, l'origine (US90), et `true` pour un message écrit dans la fenêtre.
    Message(Option<Destination>, Option<MessageOrigin>, bool),
    Interrupt(u32),
    Correction(Rc<Confirmed>),
}

fn hold_value(hold: Hold) -> Value {
    serde_json::to_value(hold).unwrap_or(Value::Null)
}

/// L'entrée `Holds` d'une file ; avec la pause d'un relais (US51), `{"relayPause": true, "hold": …}`,
/// qu'un Inser antérieur tient pour illisible : il suspend la file. `None` : rien à écrire.
fn hold_entry(hold: Option<Hold>, paused: bool) -> Option<Value> {
    if !paused {
        return hold.map(hold_value);
    }
    let mut entry = serde_json::Map::from_iter([("relayPause".to_string(), Value::Bool(true))]);
    if let Some(hold) = hold {
        entry.insert("hold".into(), hold_value(hold));
    }
    Some(Value::Object(entry))
}

/// Relit une entrée `Holds` ([`hold_entry`]) ; `None` : valeur inconnue.
fn read_hold(raw: &Value) -> Option<(Option<Hold>, bool)> {
    if let Ok(hold) = serde_json::from_value::<Hold>(raw.clone()) {
        return Some((Some(hold), false));
    }
    let entry = raw.as_object().filter(|o| o.get("relayPause") == Some(&Value::Bool(true)) && o.keys().all(|k| k == "relayPause" || k == "hold"))?;
    match entry.get("hold") {
        None => Some((None, true)),
        Some(hold) => serde_json::from_value::<Hold>(hold.clone()).ok().map(|h| (Some(h), true)),
    }
}

/// L'envoi (`engine` et `account` nommés, sinon le moteur et le compte de la session) va-t-il
/// à la destination confirmée `to` ? Un compte confirmé doit être celui nommé, à l'identique, ou
/// celui auquel le choix se résout (`resolved` : un moteur à compte unique choisi sans compte,
/// `None`, ou `default`, tels que le compositeur les montre).
fn keeps_destination(
    to: &Destination,
    engine: Option<&str>,
    account: Option<&str>,
    resolved: Option<&str>,
    task_engine: &str,
    task_account: Option<&str>,
) -> bool {
    match engine {
        Some(engine) => engine == to.engine && (account == to.account.as_deref() || resolved.is_some_and(|r| Some(r) == to.account.as_deref())),
        None => task_engine == to.engine && to.account.as_deref().is_none_or(|a| a == super::engine::account_id(task_account)),
    }
}

/// Écrit, au mieux, la suspension `hold` de `task_id` pendant que la file gardée ne peut être
/// relue en entier (une entrée d'une autre session peut suffire). Rend la suspension à retenir
/// jusqu'à la relecture, et l'issue de l'écriture.
///
/// Rien n'est écrit si le disque, lu en entier, n'a aucun message de cette session (pas de
/// suspension orpheline) ni s'il porte déjà « échec ». « Arrêtée » n'est écrite telle quelle
/// que si tous les messages de la session se lisent sans exemption `after_stop` : sinon un
/// message inconnu ou exempté partirait seul au prochain lancement, et « échec » est écrit à
/// titre provisoire ([`AgentsStore::load_queue`] lui rend « arrêtée » à la relecture). Une
/// suspension existante illisible n'est jamais adoucie : « échec », retenu aussi.
///
/// `retained` : `hold` est déjà retenue (demande réitérée). Un « échec » lisible sur disque est
/// alors l'écriture provisoire d'une demande précédente, pas une suspension plus forte à retenir.
fn persist_unread_hold(owner: &AgentsStore, store: &LocalStore, task_id: &str, hold: Hold, retained: bool) -> (Hold, Result<(), String>) {
    // `Err` : la suspension écrite est inconnue (illisible, ou lecture refusée).
    let current = store.read_partial(StoreName::Holds).map_err(|_| ()).and_then(|p| {
        let unknown = p.retry.iter().any(|(k, _)| k.as_deref().is_none_or(|k| k == task_id))
            || p.table.broken.iter().any(|k| k == task_id || k.ends_with(".json"));
        match p.table.entries.iter().find(|(k, _)| k == task_id) {
            _ if unknown => Err(()),
            None => Ok(None),
            Some((_, v)) => serde_json::from_value::<Hold>(v.clone()).map(Some).map_err(|_| ()),
        }
    });
    // Les messages de la session : en a-t-elle, et sont-ils tous connus et sans exemption ?
    let (ours, unsure) = match store.read_partial(StoreName::Queue).and_then(|mut p| {
        let other = store.read_partial(StoreName::Corrections)?;
        p.retry.extend(other.retry);
        p.table.broken.extend(other.table.broken);
        p.table.entries.extend(other.table.entries);
        Ok(p)
    }) {
        Err(_) => (false, true),
        Ok(p) => {
            let mut unsure = !p.retry.is_empty() || !p.table.broken.is_empty();
            let mut ours = false;
            for (key, raw) in &p.table.entries {
                match raw.get("taskId").and_then(Value::as_str) {
                    Some(t) if t == task_id => {
                        ours = true;
                        unsure |= serde_json::from_value::<QueuedMessage>(raw.clone()).map_or(true, |m| m.id != *key || m.after_stop);
                    }
                    Some(_) => {}
                    None => unsure = true,
                }
            }
            (ours, unsure)
        }
    };
    if let Err(reason) = owner.queue_access() {
        return (hold, Err(reason.into()));
    }
    match current {
        Err(()) => (Hold::Failed, store.put(StoreName::Holds, task_id, &hold_value(Hold::Failed))),
        Ok(Some(Hold::Failed)) => (if retained { hold } else { Hold::Failed }, Ok(())),
        Ok(_) if !ours && !unsure => (hold, Ok(())),
        Ok(existing) => {
            let target = if unsure { Hold::Failed } else { hold };
            if existing == Some(target) {
                return (hold, Ok(()));
            }
            (hold, store.put(StoreName::Holds, task_id, &hold_value(target)))
        }
    }
}

/// Une session archivée : rien de sa file ne part seul. Sa file relue prend « arrêtée » (ou
/// garde « échec ») si un message pourrait encore partir sans « Reprendre » : aucune suspension,
/// un envoi prioritaire (`next_step` le fait passer avant même un « échec »), un Échap en attente
/// d'admission ou une exemption `after_stop`. `None` : déjà retenue. Les messages incertains
/// n'attendent pas : jamais renvoyés seuls, ils ne demandent rien ici.
fn archived_hold(q: &SessionQueue) -> Option<SessionQueue> {
    if waiting_count(Some(q)) == 0 {
        return None;
    }
    let free = q.hold.is_none()
        || q.urgent.is_some()
        || q.stop_on_admission.is_some()
        || q.items.iter().any(|m| m.state == QueueState::Waiting && m.after_stop);
    let hold = if q.hold == Some(Hold::Failed) { Hold::Failed } else { Hold::Stopped };
    free.then(|| SessionQueue { urgent: None, ..with_hold(q, hold) })
}

impl AgentsStore {
    /// Le Stop précédent est encore en transit. La saisie envoyée depuis ne peut
    /// pas le dépasser, même si le daemon vient d'annoncer Idle.
    pub(super) fn following_stop(&self, task_id: &str) -> Option<&str> {
        use crate::compose::queue::QueueState;
        if !self.rt.user_stops.contains(task_id) && !self.rt.stop_calls.contains_key(task_id) {
            return None;
        }
        let queue = self.queues.get(task_id)?;
        if queue.hold == Some(Hold::Failed) || queue.stop_on_admission.is_some() {
            return None;
        }
        queue.items.iter().find(|m| {
            m.state == QueueState::Waiting && queue.urgent.as_ref().map_or(m.after_stop, |id| id == &m.id)
        }).map(|m| m.id.as_str())
    }

    pub(super) fn wait_for_admission(&mut self, task_id: &str, id: String, cx: &mut Context<Self>) {
        self.change_or_fail(task_id, cx, |q| SessionQueue {
            // Le deuxième Échap remplace la priorité de l'envoi direct. Seul
            // l'arrêt attendu permet encore de passer, jamais un échec concurrent.
            urgent: None,
            stop_on_admission: Some(id),
            ..with_hold(q, Hold::Stopped)
        });
    }

    /// Même contrôle pour les commandes, les retours asynchrones et la
    /// restauration (qui peut elle-même transformer un message sur disque).
    pub(super) fn queue_access(&self) -> Result<(), &'static str> {
        if let Some(reason) = self.read_only_service() {
            return Err(reason);
        }
        let Some(link) = self.service_link else { return Ok(()) };
        let blocked = link.interrupted || link.uncertain != 0;
        #[cfg(target_os = "macos")]
        let blocked = blocked || match self.rt.subscription.as_ref().and_then(|sub| sub.reading.as_ref()) {
            Some(reading) => !reading.can_resume_queue(),
            None => self.rt.connected_to.as_ref().is_some_and(HarnessClient::is_real),
        };
        if blocked {
            return Err(tr("Check the service and its pending commands before resuming the queue.",
                "Vérifie le service et ses commandes en attente avant de reprendre la file."));
        }
        Ok(())
    }

    pub(crate) fn queue_loaded_for_profile(&self) -> bool {
        self.rt.queue_loaded && self.rt.queue_profile.as_deref() == Some(self.draft_profile().as_str())
    }

    pub(super) fn forget_pending_stops(&mut self) {
        if self.queue_access().is_err() { return }
        for q in self.queues.values_mut() {
            if q.stop_on_admission.take().is_some() {
                q.urgent = None;
            }
        }
    }

    /// Relit la file gardée (une fois) : un message en vol à la fermeture devient incertain.
    /// Une entrée illisible (fichier corrompu, suspension inconnue) n'est jamais effacée ni
    /// tenue pour absente : la file concernée, ou toutes si sa session est illisible, est
    /// suspendue jusqu'à « Reprendre ». Relecture impossible : rien n'est tenu pour relu.
    pub(super) fn load_queue(&mut self, cx: &mut Context<Self>) {
        // Un client en lecture seule ne relit pas la file du propriétaire : la relecture
        // réécrit les messages en vol comme incertains.
        if self.rt.queue_loaded || self.queue_access().is_err() {
            return;
        }
        let store = local_store(cx);
        let read = store.read(StoreName::Queue).and_then(|m| {
            Ok((m, store.read(StoreName::Corrections)?, store.read(StoreName::Holds)?))
        });
        let (messages, corrections, holds) = match read {
            Ok(read) => read,
            Err(e) => {
                if !self.rt.queue_read_failed {
                    self.rt.queue_read_failed = true;
                    Self::toast(
                        cx,
                        tr_format!(
                            "Could not read the queue: {}. Nothing will be sent until it can be read.",
                            "File d'attente illisible : {}. Rien ne part tant qu'elle ne peut être relue.",
                            storage_error(&e)
                        ),
                        Tone::Error,
                    );
                }
                return;
            }
        };
        if self.queue_access().is_err() { return }
        self.rt.queue_loaded = true;
        // Relue en retard : la reprise de la connexion n'a vu aucune file. Toutes passent
        // maintenant par la vérification et la reprise normales, pas seulement celle qui relit.
        let late = std::mem::take(&mut self.rt.queue_read_failed);
        // Ce que dit le disque, tel quel, et les sessions dont une entrée est illisible.
        let mut disk: BTreeMap<String, SessionQueue> = BTreeMap::new();
        let mut unsure: BTreeSet<String> = BTreeSet::new();
        let mut unsure_all = false;
        let profile = self.draft_profile();
        self.rt.queue_profile = Some(profile.clone());
        let mut broken = messages.broken.len() + corrections.broken.len() + holds.broken.len();
        let mut foreign = BTreeSet::new();
        let ordinary = messages.entries.into_iter().map(|e| (StoreName::Queue, e));
        let marked = corrections.entries.into_iter().map(|e| (StoreName::Corrections, e));
        for (name, (key, raw)) in ordinary.chain(marked) {
            match saved_message(name, &key, raw.clone()) {
                Some(m) => {
                    if m.draft.as_ref().is_some_and(|d| d.profile != profile)
                        || self.service_link.is_some() && foreign_message(&m, &profile)
                    {
                        foreign.insert(m.task_id);
                    } else if m.correction.as_ref().is_none_or(|c| c.profile == profile) {
                        disk.entry(m.task_id.clone()).or_insert_with(empty_queue).items.push(m);
                    }
                }
                _ => {
                    broken += 1;
                    match raw.get("taskId").and_then(Value::as_str) {
                        Some(task_id) => {
                            unsure.insert(task_id.to_string());
                        }
                        None => unsure_all = true,
                    }
                }
            }
        }
        // La session d'un message illisible est inconnue : toutes les files attendent.
        unsure_all |= !messages.broken.is_empty();
        // Suspensions sans aucun message écrit : rien à retenir, elles retiendraient à tort
        // les messages écrits plus tard (une suspension écrite au mieux pendant une file illisible).
        let mut orphans: Vec<String> = Vec::new();
        for (task_id, raw) in holds.entries {
            if foreign.contains(&task_id) { continue }
            match read_hold(&raw) {
                Some((hold, paused)) => {
                    let relay_pause = paused.then_some(KEPT_PAUSE);
                    if let Some(q) = disk.get_mut(&task_id) {
                        (q.hold, q.relay_pause) = (hold, relay_pause);
                    } else if paused {
                        // Sur une file vide, elle reste jusqu'au repos de la session (`pump`).
                        disk.insert(task_id, SessionQueue { hold, relay_pause, ..empty_queue() });
                    } else {
                        orphans.push(task_id);
                    }
                }
                None => {
                    broken += 1;
                    unsure.insert(task_id);
                }
            }
        }
        for key in holds.broken {
            // La clé est le nom de la session ; un nom de fichier illisible ne dit pas laquelle.
            if key.ends_with(".json") {
                unsure_all = true;
            } else {
                unsure.insert(key);
            }
        }
        let reason = tr(
            "Local storage has an unreadable entry for this queue. Check the queue before resuming.",
            "Le stockage local a une entrée illisible pour cette file. Vérifie-la avant de reprendre.",
        );
        let mut changed = false;
        let mut failed: Option<String> = None;
        for (task_id, q) in disk {
            if self.queue_access().is_err() { return }
            let mut after = restored(&q);
            for m in &mut after.items {
                if m.correction.is_some() && m.state == QueueState::Waiting {
                    m.reason = Some(queue_review().into());
                }
            }
            // Écrit depuis (stockage relu en retard) : gardé, et la file attend un choix.
            let mut ambiguous = unsure_all || unsure.contains(&task_id) || self.rt.unsure_holds.contains(&task_id);
            if let Some(current) = self.queues.get(&task_id) {
                let extra: Vec<QueuedMessage> =
                    after.items.iter().filter(|m| !current.items.iter().any(|c| c.id == m.id)).cloned().collect();
                let mut merged = current.clone();
                ambiguous |= !extra.is_empty();
                merged.items.extend(extra);
                merged.items.sort_by(|a, b| a.at.total_cmp(&b.at));
                after = merged;
            }
            let unsure_pause = ambiguous && waiting_count(Some(&after)) > 0;
            if unsure_pause {
                after.hold = Some(Hold::Failed);
                after.urgent = None;
                after.stop_on_admission = None;
                if !self.rt.unsure_holds.contains(&task_id)
                    && let Some(m) = after.items.iter_mut().find(|m| m.state == crate::compose::queue::QueueState::Waiting && m.reason.is_none())
                {
                    m.reason = Some(reason.to_string());
                }
            }
            // Stop ou archivage demandé pendant que la file était illisible : il s'applique
            // maintenant, écrit avec elle, sans jamais adoucir une suspension plus forte. « Échec »
            // relu avec un Stop retenu (pas un échec) : c'est l'écriture provisoire de
            // `persist_unread_hold`, faite sur une suspension lisible et plus faible.
            if let Some(hold) = self.rt.pending_holds.remove(&task_id) {
                let provisional = hold == Hold::Stopped && q.hold == Some(Hold::Failed) && after.hold == q.hold;
                if !unsure_pause && (after.hold != Some(Hold::Failed) || provisional) {
                    // Une suspension demandée depuis prévaut aussi sur un envoi prioritaire.
                    after = SessionQueue { urgent: None, ..with_hold(&after, hold) };
                }
            }
            // Archivée (au lancement précédent, ou pendant que la file était illisible) : rien ne
            // part seul, même si sa suspension n'a pu être écrite.
            if !unsure_pause
                && crate::catalog::is_archived(&self.catalog, &task_id)
                && let Some(held) = archived_hold(&after)
            {
                after = held;
            }
            if let Err(e) = self.write_queue(&store, &task_id, Some(&q), Some(&after), false) {
                self.rt.unsure_holds.insert(task_id.clone());
                failed.get_or_insert(e);
            }
            self.touch_relay(&task_id);
            self.queues.insert(task_id, after);
            changed = true;
        }
        self.restore_queued_steers(cx);
        // Celles des sessions sans message gardé n'ont rien à retenir.
        self.rt.pending_holds.clear();
        for task_id in orphans {
            if unsure_all || unsure.contains(&task_id) || self.queues.contains_key(&task_id) {
                continue;
            }
            // Refusé : la prochaine écriture de cette file réécrit sa suspension (ici, aucune).
            if self.queue_access().is_err() { return }
            if store.delete(StoreName::Holds, &task_id).is_err() {
                self.rt.unsure_holds.insert(task_id);
            }
        }
        if broken > 0 {
            let place = store.location(StoreName::Queue).and_then(|p| p.parent().map(|p| p.display().to_string())).unwrap_or_default();
            Self::toast(
                cx,
                tr_format!(
                    "{} unreadable queue entries in local storage {}. They were kept and the queues concerned are paused.",
                    "{} entrées illisibles dans la file du stockage local {}. Elles sont gardées et les files concernées sont suspendues.",
                    broken,
                    place
                ),
                Tone::Error,
            );
        }
        if let Some(e) = failed {
            Self::toast(cx, Self::queue_write_error(&e), Tone::Error);
        }
        if changed {
            self.changed(cx);
        }
        // Hors de l'appel en cours (envoi, suspension) : la reprise ne s'y mêle pas. Lien
        // absent : la reconnexion s'en charge.
        if late && self.connected {
            cx.spawn(async move |this, cx| {
                if let Ok(recover) = this.update(cx, |s, cx| s.recover_queues(cx)) {
                    recover.await;
                }
            })
            .detach();
        }
    }

    fn queue_write_error(e: &str) -> String {
        tr_format!(
            "Could not save the queue ({}). It is paused: check it before resuming.",
            "Impossible d'écrire la file ({}). Elle est suspendue : vérifie-la avant de reprendre.",
            storage_error(e)
        )
    }

    /// Écrit dans le stockage ce qui a changé de `before` à `after`, en s'arrêtant au premier
    /// refus. Une suspension qui se pose ou se durcit est écrite avant les messages, une
    /// suspension levée après : une coupure entre deux écritures ne laisse jamais partir seul ce
    /// qu'elle retenait. `force_hold` : une écriture précédente a échoué, le disque peut différer
    /// de la mémoire (suspension, mais aussi messages : une exemption `after_stop` restée écrite).
    /// Tout est alors réécrit, sous une suspension bloquante tant que les messages ne le sont pas.
    fn write_queue(
        &self,
        store: &LocalStore,
        task_id: &str,
        before: Option<&SessionQueue>,
        after: Option<&SessionQueue>,
        force_hold: bool,
    ) -> Result<(), String> {
        // La pause d'un relais retient comme un échec (US51).
        self.queue_access()?;
        fn rank(q: Option<&SessionQueue>) -> u8 {
            match q.map(|q| (q.hold, q.relay_pause.is_some())) {
                None | Some((None, false)) => 0,
                Some((Some(Hold::Stopped), false)) => 1,
                Some(_) => 2,
            }
        }
        let old: Vec<&QueuedMessage> = before.map(|q| q.items.iter().collect()).unwrap_or_default();
        let entry = |q: Option<&SessionQueue>| q.and_then(|q| hold_entry(q.hold, q.relay_pause.is_some()));
        let h1 = after.and_then(|q| q.hold);
        let hold_changed = entry(before) != entry(after) || force_hold;
        let write_hold = || -> Result<(), String> {
            self.queue_access()?;
            match entry(after) {
                Some(v) => store.put(StoreName::Holds, task_id, &v),
                None => store.delete(StoreName::Holds, task_id),
            }
        };
        let tightens = hold_changed && rank(after) >= rank(before);
        // Un Stop qui retire l'exemption `after_stop` d'un message déjà écrit : entre la
        // suspension et la réécriture de ce message, le disque dirait « arrêté, mais lui peut
        // partir ». Une suspension bloquante est écrite d'abord, le Stop seulement à la fin.
        let revokes = h1 == Some(Hold::Stopped)
            && after.is_some_and(|q| {
                q.items.iter().any(|m| !m.after_stop && old.iter().any(|o| o.id == m.id && o.after_stop))
            });
        // Disque incertain : ce qu'il porte de chaque message est inconnu (une exemption, un état
        // d'avant). Rien ne doit pouvoir partir seul avant que tous soient réécrits.
        let reconcile = force_hold && h1 != Some(Hold::Failed) && after.is_some_and(|q| !q.items.is_empty());
        if revokes || reconcile {
            store.put(StoreName::Holds, task_id, &hold_value(Hold::Failed))?;
        } else if tightens {
            write_hold()?;
        }
        for m in after.map(|q| q.items.as_slice()).unwrap_or_default() {
            if force_hold || old.iter().find(|o| o.id == m.id) != Some(&m) {
                self.queue_access()?;
                store.put(correction::table(m), &m.id, &serde_json::to_value(m).map_err(|e| e.to_string())?)?;
            }
        }
        for o in &old {
            if !after.is_some_and(|q| q.items.iter().any(|m| m.id == o.id)) {
                self.queue_access()?;
                store.delete(correction::table(o), &o.id)?;
            }
        }
        if revokes || reconcile || (hold_changed && !tightens) {
            write_hold()?;
        }
        Ok(())
    }

    /// Change la file en mémoire puis l'écrit ; `Err` si le stockage refuse, sans autre effet.
    fn apply_queue(
        &mut self,
        task_id: &str,
        cx: &mut Context<Self>,
        change: impl FnOnce(&SessionQueue) -> SessionQueue,
    ) -> Result<(), String> {
        self.load_queue(cx);
        self.queue_access()?;
        let before = self.queues.get(task_id).cloned();
        let mut after = change(before.as_ref().unwrap_or(&empty_queue()));
        // L'origine d'un échec ne survit pas à sa levée (US51).
        if after.hold != Some(Hold::Failed) {
            after.failed_by = None;
        }
        let force = self.rt.unsure_holds.contains(task_id);
        if !force && (Some(&after) == before.as_ref() || (before.is_none() && after == empty_queue())) {
            return Ok(());
        }
        // Plus aucun message : plus de suspension non plus, sauf la pause d'un relais pendant un
        // tour (US51).
        if after.items.is_empty() {
            let turning = self.tasks.get(task_id).is_some_and(|t| matches!(t.state, TaskState::Starting | TaskState::Running));
            after = SessionQueue { relay_pause: after.relay_pause.filter(|_| turning), ..empty_queue() };
        }
        for m in before.iter().flat_map(|q| &q.items).filter(|m| m.correction.is_some()) {
            if !after.items.iter().any(|a| a.id == m.id) { self.rt.queue_checks.remove(&m.id); }
        }
        let kept = !after.items.is_empty() || after.relay_pause.is_some();
        if kept {
            self.queues.insert(task_id.to_string(), after.clone());
        } else {
            self.queues.remove(task_id);
        }
        // Un aperçu de relais lu avant ce changement ne se confirme plus (US04).
        self.touch_relay(task_id);
        self.changed(cx);
        let store = local_store(cx);
        self.write_queue(&store, task_id, before.as_ref(), kept.then_some(&after), force)?;
        self.rt.unsure_holds.remove(task_id);
        Ok(())
    }

    /// Change la file de `task_id` tout de suite, puis l'écrit ; `Err` si le stockage refuse.
    /// Le disque peut alors différer de la mémoire : la file est suspendue (rien ne part seul),
    /// et sa suspension sera réécrite à la prochaine écriture.
    pub(crate) fn change_queue(
        &mut self,
        task_id: &str,
        cx: &mut Context<Self>,
        change: impl FnOnce(&SessionQueue) -> SessionQueue,
    ) -> Result<(), String> {
        let result = self.apply_queue(task_id, cx, change);
        if result.is_err() {
            self.storage_unsure(task_id, cx);
        }
        result
    }

    /// Le disque a refusé la pause du relais. Ne restaurer que la marque
    /// locale, tant que cette fenêtre est encore autorisée à tenir la file.
    pub(super) fn restore_failed_pause(&mut self, task_id: &str, pause: Option<u64>) {
        if self.queue_access().is_ok() && let Some(q) = self.queues.get_mut(task_id) {
            q.relay_pause = pause;
        }
    }

    /// Une écriture de la file a échoué : elle ne part plus seule, et la suspension est réécrite
    /// dès que possible (essayée ici, sans garantie).
    fn storage_unsure(&mut self, task_id: &str, cx: &mut Context<Self>) {
        if self.queue_access().is_err() { return }
        self.rt.unsure_holds.insert(task_id.to_string());
        let Some(q) = self.queues.get_mut(task_id) else { return };
        if waiting_count(Some(q)) == 0 {
            return;
        }
        q.hold = Some(Hold::Failed);
        q.urgent = None;
        q.stop_on_admission = None;
        // Même écrite ici, elle reste à réécrire : un message peut encore différer du disque.
        let _ = local_store(cx).put(StoreName::Holds, task_id, &hold_value(Hold::Failed));
        self.changed(cx);
    }

    /// [`Self::change_queue`], l'échec notifié. `false` : le stockage a refusé, la file est
    /// suspendue en mémoire ([`Self::storage_unsure`]) ; l'appelant ne doit rien faire partir
    /// ni arrêter sur la foi de ce changement.
    pub(super) fn change_or_fail(&mut self, task_id: &str, cx: &mut Context<Self>, change: impl FnOnce(&SessionQueue) -> SessionQueue) -> bool {
        match self.change_queue(task_id, cx, change) {
            Ok(()) => true,
            Err(e) => {
                Self::fail(cx, Self::queue_write_error(&e));
                false
            }
        }
    }

    fn run_of(&self, task_id: &str) -> Option<RunView> {
        let task = self.tasks.get(task_id)?;
        Some(RunView { state: task.state, error: task.error.clone(), cards: self.pending_requests(task_id) > 0 })
    }

    /// Fait avancer la file de `task_id` : au plus un message part, sur une tâche libre, ou
    /// suspend la file après un échec. `user` : demandé par l'utilisateur.
    pub(crate) fn pump(&mut self, task_id: &str, user: bool, cx: &mut Context<Self>) -> Task<()> {
        self.pump_draft(task_id, user, None, cx)
    }

    /// Seul le message explicitement envoyé depuis le fil peut recréer une
    /// copie Bash. Ni une reconnexion ni une autre entrée prioritaire ne le font.
    fn pump_draft(&mut self, task_id: &str, user: bool, resume: Option<&str>, cx: &mut Context<Self>) -> Task<()> {
        // Lecture seule : la file appartient au client qui écrit, rien n'y est marqué en vol.
        if self.queue_access().is_err() {
            return Task::ready(());
        }
        self.load_queue(cx);
        // File gardée illisible : son ordre est inconnu, rien ne part avant sa relecture.
        if !self.rt.queue_loaded {
            return Task::ready(());
        }
        // File vide, session au repos : la pause d'un relais n'a plus rien à retenir (US51).
        if self.queues.get(task_id).is_some_and(|q| q.items.is_empty() && q.relay_pause.is_some())
            && self.tasks.get(task_id).is_some_and(|t| !matches!(t.state, TaskState::Starting | TaskState::Running))
        {
            self.change_or_fail(task_id, cx, |_| empty_queue());
            return Task::ready(());
        }
        // Lien perdu : rien ne part dans le vide (il serait « incertain ») ; la reconnexion reprend la file.
        if !self.connected || matches!(self.link, HarnessLink::Lost { .. }) {
            return Task::ready(());
        }
        // Une annulation ou un rétablissement du tour (US05) : rien ne part avant la relecture du
        // fil ; la fin de l'édition relance la file.
        if self.turn_edit_busy(task_id) {
            return Task::ready(());
        }
        // Le tour peut finir avant la réponse au Stop ou la relecture du
        // transcript Bash. L'envoi suivant ne doit pas écraser l'écho précédent.
        if self.rt.stop_calls.contains_key(task_id) || self.echoes.contains_key(task_id) {
            return Task::ready(());
        }
        // Une réduction du contexte en vol : rien ne part avant sa fin (`store::compact`).
        if self.compaction_in_flight(task_id) {
            return Task::ready(());
        }
        let Some(run) = self.run_of(task_id) else { return Task::ready(()) };
        match next_step(self.queues.get(task_id), &run, user) {
            Step::Wait => Task::ready(()),
            Step::Hold => {
                self.hold_failed_turn(task_id, cx);
                Task::ready(())
            }
            // Le compteur peut suggérer un autre abonnement, jamais changer le destinataire.
            Step::Send(m) if self.queued_copy_requires_edit(task_id)
                && (!user || resume != Some(&m.id) || !m.bash || !m.attended || m.task_id != task_id
                    || m.origin.is_some() || m.confirmed_to.is_some() || m.correction.is_some()
                    || self.verified_resume(task_id, cx).is_none()) => Task::ready(()),
            Step::Send(m) => self.deliver(task_id, m, cx),
        }
    }

    /// La file peut précéder la connexion actuelle : vérifier le protocole et le modèle cible
    /// avant de créer un écho, de marquer le message en vol ou d'arrêter le tour en cours.
    fn queued_target(&self, task_id: &str, m: &QueuedMessage) -> Result<(SendTarget, Option<inser_core::harness::RelayAccount>), String> {
        self.check_message(&m.text, !m.files.is_empty())?;
        if m.draft.as_ref().is_some_and(|d| d.profile != self.draft_profile()) {
            return Err(tr(
                "The original session profile is not active. Reconnect it to review the queue.",
                "Le profil d’origine de la session est inactif. Reconnecte-le pour revoir la file.",
            ).into());
        }
        let current = self.conversation_revision(task_id);
        // Une ancienne file sans révision reste valable tant que le fil est intact.
        if m.conversation_revision != current && (m.conversation_revision.is_some() || current != Some(0)) {
            return Err(changed_conversation_notice().into());
        }
        if m.mode == Some(PermissionMode::Ask) && self.rpc_protocol.is_none() && self.engine_switch_protocol.is_none() {
            return Ok((SendTarget::Wait, None));
        }
        let task = self.tasks.get(task_id);
        let task_engine = task.map(|t| t.engine.as_str()).unwrap_or_default();
        let written = TurnChoice { model: m.model.clone(), effort: m.effort.clone(), fast: Some(m.fast.clone()) };
        let target = send_target(
            task_engine,
            task.and_then(|t| t.account.as_deref()),
            self.engine_switch_protocol,
            self.engine_choice.get(task_id),
            m.engine.as_deref(),
            written,
        );
        let mut relay = None;
        if let SendTarget::Send { engine, account, choice } = &target {
            // Relais confirmé : la destination de l'accord, ou rien (le choix du compositeur a pu
            // changer depuis, ou se perdre au redémarrage).
            if let Some(to) = &m.confirmed_to {
                relay = self.confirmed_account(to, choice.as_ref().and_then(|c| c.model.as_deref()));
                // Le compte que montre le compositeur pour ce choix (US51) : rechoisir un moteur à
                // compte unique ne nomme aucun compte, ce n'est pas une autre destination.
                let resolved = engine.as_deref().and_then(|e| self.account_on(e, account.as_deref())).map(|a| a.account.id.as_str());
                if relay.is_none() || !self.engine_switch_offered()
                    || !keeps_destination(to, engine.as_deref(), account.as_deref(), resolved, task_engine, task.and_then(|t| t.account.as_deref()))
                {
                    return Err(tr_format!(
                        "This message was confirmed for {}, which is no longer selected or available. Nothing was sent. Check the account and its quota.",
                        "Ce message a été confirmé pour {}, qui n’est plus la destination choisie ou disponible. Rien n’est parti. Vérifie le compte et son quota.",
                        to.label
                    ));
                }
            }
            let destination = relay.as_ref().map(|to| to.engine.as_str()).or(engine.as_deref());
            self.check_turn_mode(task_id, m.mode, choice.as_ref(), destination)?;
        }
        Ok((target, relay))
    }

    fn check_message(&self, text: &str, has_files: bool) -> Result<(), String> {
        if self.is_bash() {
            if (has_files && self.text_only()) || (!has_files && text.trim().is_empty()) {
                return Err(tr("Bash accepts text only. Remove attachments to continue.", "Bash accepte uniquement un message texte sans pièce jointe.").into());
            }
            if is_goal_command(text) {
                return Err(bash_goal_unavailable().into());
            }
        }
        Ok(())
    }

    /// Envoie `m` : écrit « en vol » d'abord ; rien ne part si cette écriture échoue. Il part
    /// avec le moteur choisi au moment de cet envoi ([`send_target`]).
    fn deliver(&mut self, task_id: &str, m: QueuedMessage, cx: &mut Context<Self>) -> Task<()> {
        let (target, relay) = match self.queued_target(task_id, &m) {
            Ok(target) => target,
            Err(reason) => {
                let reason = if m.correction.is_some() {
                    self.rt.queue_checks.remove(&m.id);
                    reason
                } else {
                    tr_format!("{reason} Choose “Edit” to recover the message.", "{reason} Utilise « Modifier » pour reprendre le message.")
                };
                self.change_or_fail(task_id, cx, |q| SessionQueue { urgent: None, stop_on_admission: None, ..refused(q, &m.id, &reason, false) });
                Self::toast(cx, reason, Tone::Warning);
                return Task::ready(());
            }
        };
        if !self.correction_ready(task_id, &m, &target, cx) { return Task::ready(()); }
        // Un moteur choisi, le protocole pas encore lu : il attend (la lecture du statut relance la file).
        let SendTarget::Send { engine, account, choice } = target else { return Task::ready(()) };
        let generation = self.rt.generation;
        let service = self.service_link.is_some();
        let stop_on_admission = self.queues.get(task_id).and_then(|q| q.stop_on_admission.as_ref()) == Some(&m.id);
        // Le message s'affiche dans le fil dès cette frame, sans attendre le harness.
        // Une session fermée se rouvre directement sur son nouveau moteur, sans cet aller-retour.
        let open = self.tasks.get(task_id).is_some_and(|t| !matches!(t.state, TaskState::Closed | TaskState::Failed));
        self.restore_sent_quote(task_id, &m, cx);
        self.echoes.insert(task_id.to_string(), echo_of(&m, self.logs.get(task_id), engine.is_some() && open));
        // Le changement d'état est immédiat : une autre fin de tour ne fait rien partir pendant l'écriture.
        if let Err(e) = self.change_queue(task_id, cx, |q| flying(q, &m.id, crate::now_ms())) {
            self.drop_echo(task_id, &m.id);
            let reason = tr_format!("Local storage: {}", "stockage local : {}", storage_error(&e));
            let _ = self.change_queue(task_id, cx, |q| refused(q, &m.id, &reason, false));
            Self::toast(
                cx,
                tr_format!(
                    "Message not sent. Could not save to local storage ({}). The queue is paused.",
                    "Message non envoyé : le stockage local refuse l'écriture ({}). La file est suspendue.",
                    storage_error(&e)
                ),
                Tone::Error,
            );
            return Task::ready(());
        }
        if stop_on_admission {
            // Le bon message vient de prendre son tour. Attendre son inscription
            // au transcript comme pour un Échap reçu juste après l'envoi direct.
            self.rt.user_stops.insert(task_id.into());
            self.rt.stop_after_start.insert(task_id.into());
        }
        // Une proposition de quota attend l'admission de ce message : refusé, elle revient avec le
        // suivi du tour refusé ; admis, elle tombe (`admission_known`, US51).
        self.await_admission(task_id, &m.id);
        let sent = super::relay::SentMessage {
            initial_draft: None,
            correction: m.correction.as_ref().map(|c| c.id.clone()),
            id: m.id.clone(), text: m.text.clone(), files: m.files.clone(), mode: m.mode, origin: self.origin_to_send(m.origin.clone()),
            attended: m.attended && m.origin.is_none(),
        };
        self.rt.sent.insert(task_id.into(), std::rc::Rc::new(sent));
        // Un refus de quota relu pour un envoi précédent ne vaut plus pour celui-ci.
        self.rt.deferred_quota.remove(task_id);
        self.rt.admissions.insert(task_id.into(), (m.id.clone(), super::relay::Admission::Pending));
        let attachments = m.files.iter().map(|f| AttachmentInput { name: f.name.clone(), content: f.content.clone() }).collect();
        // Refusé ou incertain, le moteur choisi reste (`send_turn` ne le consomme qu'admis).
        let bash = self.is_bash();
        let managed = self.released_by_bash(task_id);
        let key = if managed { Some(m.id.clone()) } else { self.queued_admission_key(task_id, &m) };
        // Sans marqueur (client MCP, file d'avant ce champ), personne n'est réputé répondre.
        let attended = m.attended && m.origin.is_none();
        let turn = self.send_turn_from(task_id, m.text.clone(), attachments, m.mode, choice, engine, account, key, relay, m.origin.clone(), attended, None, cx);
        let task_id = task_id.to_string();
        cx.spawn(async move |this, cx| {
            let result = turn.await;
            let verify = this.update(cx, |s, cx| match result {
                _ if s.queue_access().is_err() || (generation != s.rt.generation && (service || s.service_link.is_some())) => None,
                Ok(()) => {
                    s.change_or_fail(&task_id, cx, |q| delivered(q, &m.id));
                    // Une nouvelle branche d'historique : l'ancienne suite ne se rétablit plus.
                    s.turn_edit_departed(&task_id);
                    s.admission_known(&task_id, &m.id, Admission::Admitted, cx);
                    // Idle et le transcript peuvent tous deux précéder la réponse
                    // RPC. L'état Flying était alors le dernier verrou de la file.
                    if generation == s.rt.generation && s.queues.contains_key(&task_id) {
                        s.pump(&task_id, false, cx).detach();
                    }
                    None
                }
                Err(reason) => {
                    // Refusé ou incertain : il revient au plateau de la file, plus dans le fil.
                    s.drop_echo(&task_id, &m.id);
                    if bash && (bash_conversation_refused(&reason) || managed && crate::harness::managed::managed_resume_refused(&reason)) {
                        let reason = tr_format!("{reason} Choose “Edit” to recover the message.", "{reason} Utilise « Modifier » pour reprendre le message.");
                        s.rt.queue_checks.remove(&m.id);
                        s.change_or_fail(&task_id, cx, |q| SessionQueue {
                            urgent: None, stop_on_admission: None, ..refused(q, &m.id, &reason, false)
                        });
                        s.admission_known(&task_id, &m.id, Admission::Refused, cx);
                        Self::toast(cx, reason, Tone::Warning);
                        return None;
                    }
                    if inser_core::harness::is_account_refusal(&reason) {
                        s.rt.queue_checks.remove(&m.id);
                        s.change_or_fail(&task_id, cx, |q| SessionQueue {
                            urgent: None, stop_on_admission: None, ..refused(q, &m.id, &reason, false)
                        });
                        s.admission_known(&task_id, &m.id, Admission::Refused, cx);
                        Self::toast(cx, reason, Tone::Warning);
                        return None;
                    }
                    // La clé a servi pour une autre demande : ce message a été admis (sur le moteur
                    // qu'il portait alors ; le moteur choisi depuis reste pour le suivant).
                    if !bash && key_conflict(&reason) {
                        s.change_or_fail(&task_id, cx, |q| delivered(q, &m.id));
                        s.turn_edit_departed(&task_id);
                        s.admission_known(&task_id, &m.id, Admission::Admitted, cx);
                        return None;
                    }
                    // Un tour a commencé entre-temps : refusé sans trace, il attend la fin de ce tour.
                    let occupied = if bash { crate::harness::bash_occupied(&reason) } else { occupied_refusal(&reason) };
                    if occupied {
                        s.change_or_fail(&task_id, cx, |q| refused(q, &m.id, &reason, true));
                        s.admission_known(&task_id, &m.id, Admission::Refused, cx);
                        return None;
                    }
                    s.rt.queue_checks.remove(&m.id);
                    s.change_or_fail(&task_id, cx, |q| uncertain(q, &m.id, &reason));
                    // Le harness a répondu sur ce lien : le journal dit s'il l'a admis. Sinon, à la reconnexion.
                    // Bash peut attester une correction ou la reprise d’une copie libérée.
                    ((!bash || managed || m.correction.is_some()) && generation == s.rt.generation).then(|| s.verify(&task_id, &m.id, true, cx))
                }
            });
            if let Ok(Some(verify)) = verify {
                verify.await;
            }
        })
    }

    /// Un tour de reprise Bash est admis en même temps que la recréation de la copie.
    /// Après une interruption, on peut prouver cet envoi, jamais son absence.
    fn verify_resumed_copy(&mut self, message: QueuedMessage, cx: &mut Context<Self>) -> Task<()> {
        use crate::review::actions::release;
        let task = message.task_id.clone();
        let id = message.id.clone();
        let Some(origin) = self.tasks.get(&task).map(|t| t.repo.clone()) else { return Task::ready(()) };
        let current = |s: &Self, cx: &Context<Self>, task: &str, origin: &str, message: &QueuedMessage| {
            s.managed_release_current(cx) && s.session_connected(task) && s.queue_loaded_for_profile()
                && !s.switching_harness() && !s.deleting.contains(task)
                && s.tasks.get(task).is_some_and(|t| t.repo == origin)
                && message.draft.as_ref().is_some_and(|d| d.profile == s.draft_profile())
        };
        if !message.bash || !message.attended || message.origin.is_some() || message.confirmed_to.is_some()
            || !current(self, cx, &task, &origin, &message) || !self.rt.verifying.insert(id.clone())
        {
            return Task::ready(());
        }
        let (epoch, generation) = (self.epoch, self.rt.generation);
        let read = Self::client(cx).bash_journal(release::resume_events(&task, PROOF_LIMIT));
        cx.spawn(async move |this, cx| {
            let admitted = read.await.is_ok_and(|rows| release::resumed_admission(&task, &origin, &id, &rows));
            let _ = this.update(cx, |s, cx| {
                if generation != s.rt.generation { return; }
                s.rt.verifying.remove(&id);
                if admitted && epoch == s.epoch && s.queue_access().is_ok() && current(s, cx, &task, &origin, &message)
                    && s.queues.get(&task).is_some_and(|q| q.items.contains(&message))
                    && s.change_or_fail(&task, cx, |q| delivered(q, &id))
                {
                    s.admission_known(&task, &id, Admission::Admitted, cx);
                    s.pump(&task, false, cx).detach();
                }
            });
        })
    }

    /// Cherche au journal la preuve d'un message incertain. `answered` : le harness a répondu
    /// par un refus ; le message attend alors de nouveau, la file suspendue.
    fn verify(&mut self, task_id: &str, id: &str, answered: bool, cx: &mut Context<Self>) -> Task<()> {
        if self.queue_access().is_err() {
            return Task::ready(());
        }
        let Some(m) = self
            .queues
            .get(task_id)
            .and_then(|q| q.items.iter().find(|x| x.id == id && x.state == crate::compose::queue::QueueState::Uncertain))
            .cloned()
        else {
            return Task::ready(());
        };
        if self.is_bash() {
            return if m.correction.is_some() {
                self.verify_in_thread(task_id, id, cx)
            } else if m.task_id == task_id {
                self.verify_resumed_copy(m, cx)
            } else {
                Task::ready(())
            };
        }
        if !self.rt.verifying.insert(id.to_string()) {
            return Task::ready(());
        }
        let generation = self.rt.generation;
        let read = Self::client(cx).journal(JournalCall {
            limit: PROOF_LIMIT,
            kind: Some("turn.queued_by_user".into()),
            task_id: Some(task_id.to_string()),
            ..Default::default()
        });
        let task_id = task_id.to_string();
        let id = id.to_string();
        cx.spawn(async move |this, cx| {
            let (mut found, mut reason) = match read.await {
                Ok(events) => {
                    let digest = key_digest(&id);
                    let found = if m.correction.is_some() {
                        // Une réponse tronquée ou une autre tâche ne valent pas reçu.
                        Some(events.iter().any(|e| e.task_id == task_id && e.kind == "turn.queued_by_user"
                            && e.payload.get("idempotencyKeyDigest").and_then(Value::as_str) == Some(&digest)))
                    } else {
                        proof_of(&events, &digest, PROOF_LIMIT as usize)
                    };
                    let reason = found.is_none().then(|| tr(
                        "The log is too long or truncated. The result is uncertain.",
                        "journal trop long ou tronqué : rien de sûr",
                    ).to_string());
                    (found, reason)
                }
                Err(e) => (None, Some(tr_format!("Could not verify: {e}", "vérification impossible : {e}"))),
            };
            let pump = this.update(cx, |s, cx| {
                if generation != s.rt.generation || s.queue_access().is_err() {
                    return None;
                }
                s.rt.verifying.remove(&id);
                let state = s.tasks.get(&task_id).map(|t| t.state);
                if found == Some(false) && m.correction.is_some() {
                    found = None;
                    reason = Some(tr("No matching receipt yet. Check again later.",
                        "Aucun reçu concordant pour le moment. Revérifie plus tard.").into());
                }
                if found == Some(false) && matches!(state, None | Some(TaskState::Starting | TaskState::Running)) {
                    found = None;
                    reason = Some(tr("Check again when the session is idle", "à vérifier quand la session sera libre").to_string());
                }
                // Toujours incertain (rien ne l'a tranché pendant la lecture) : le verdict s'applique.
                let still = |q: &SessionQueue| {
                    q.items.iter().any(|x| x.id == id && x.state == crate::compose::queue::QueueState::Uncertain)
                };
                let was_unsure = s.queues.get(&task_id).is_some_and(still);
                if found == Some(false) && answered {
                    let why = m.reason.clone().unwrap_or_else(|| tr("denied", "refusé").to_string());
                    s.change_or_fail(&task_id, cx, |q| if still(q) { refused(q, &id, &why, false) } else { q.clone() });
                } else {
                    s.change_or_fail(&task_id, cx, |q| {
                        if still(q) { settled(q, &id, found, reason.as_deref()) } else { q.clone() }
                    });
                }
                // Le verdict dit aussi à qui appartient un refus de quota relu entre-temps.
                if was_unsure {
                    match found {
                        Some(true) => s.admission_known(&task_id, &id, Admission::Admitted, cx),
                        Some(false) => s.admission_known(&task_id, &id, Admission::Refused, cx),
                        None => {}
                    }
                }
                // Admis : un moteur choisi que la session tient désormais n'est plus un choix.
                if found == Some(true)
                    && let Some((engine, account)) = s.tasks.get(&task_id).map(|t| (t.engine.clone(), t.account.clone()))
                {
                    s.settle_engine_choice(&task_id, &engine, account.as_deref());
                }
                (found == Some(true)).then(|| s.pump(&task_id, false, cx))
            });
            if let Ok(Some(pump)) = pump {
                pump.await;
            }
        })
    }

    /// Le lien de service de la connexion qui commence. En lecture seule, la file gardée en
    /// mémoire est oubliée : le propriétaire peut la changer, et la connexion qui reprendra
    /// la main la relira sur le disque au lieu de fusionner une copie périmée.
    pub(crate) fn adopt_service_link(&mut self, link: Option<inser_core::harness::service::Connection>) {
        if let Some(next) = link {
            self.mode_choice.clear();
            self.service_restarted |= self.service_link.is_some_and(|last| last.generation != next.generation);
        } else {
            self.service_restarted = false;
            if self.service_link.is_some() {
                // Relire aussi les files Bash laissées sur disque pendant le service.
                self.rt.queue_loaded = false;
            }
        }
        self.service_link = link;
        if link.is_some_and(|link| !link.writer) {
            self.forget_queued_steers();
            self.queues.clear();
            self.rt.queue_checks.clear();
            self.rt.queue_loaded = false;
            self.rt.queue_read_failed = false;
            self.rt.unsure_holds.clear();
            self.rt.pending_holds.clear();
        }
    }

    /// À la connexion : les messages incertains sont vérifiés, puis chaque file reprend.
    pub(crate) fn recover_queues(&mut self, cx: &mut Context<Self>) -> Task<()> {
        if self.queue_access().is_err() {
            return Task::ready(());
        }
        self.load_queue(cx);
        let ids: Vec<String> = self.queues.keys().cloned().collect();
        let tasks: Vec<Task<()>> = ids.iter().map(|id| self.advance_queue(id, cx)).collect();
        cx.spawn(async move |_, _| {
            futures::future::join_all(tasks).await;
        })
    }

    /// La file est suspendue « échec » après le tour de son dernier message parti : seul l'échec de
    /// ce tour pourra devenir la pause d'un relais de quota (US51, `SessionQueue::failed_by`).
    fn hold_failed_turn(&mut self, task_id: &str, cx: &mut Context<Self>) {
        let turn = self.rt.sent.get(task_id).map(|m| m.id.clone());
        self.change_or_fail(task_id, cx, |q| {
            let failed_by = if q.hold == Some(Hold::Failed) { q.failed_by.clone() } else { turn };
            SessionQueue { failed_by, ..with_hold(q, Hold::Failed) }
        });
    }

    /// Pendant la pause d'un relais, rien ne part seul, mais un tour fini en échec s'enregistre et
    /// se montre comme ailleurs (US51). Appelée à la fin effective d'un tour (changement d'état de
    /// la session, `on_update`) seulement : une erreur déjà vue (celle du tour auquel un relais
    /// répond), relue à une reprise des files, ne redevient pas un échec. Le constat ne dépend pas
    /// de ce qui pourrait partir : ni la pause, ni une priorité, ni le message en vol dont le tour
    /// vient d'échouer avant sa réponse d'admission ne le retiennent.
    pub(crate) fn hold_paused_failure(&mut self, task_id: &str, cx: &mut Context<Self>) {
        if self.queue_access().is_err() {
            return;
        }
        self.load_queue(cx);
        if !self.rt.queue_loaded {
            return;
        }
        let Some(q) = self.queues.get(task_id).filter(|q| q.relay_pause.is_some()) else { return };
        let Some(run) = self.run_of(task_id) else { return };
        // Un tour arrêté par l'utilisateur (« Envoyer maintenant », Stop) n'a pas échoué ; un vrai
        // échec arrivé en même temps porte sa propre erreur.
        if run.state == TaskState::Idle && run.error.as_deref().is_some_and(crate::thread::notices::user_stop_error) {
            return;
        }
        let items = q.items.iter().filter(|m| m.state != crate::compose::queue::QueueState::Flying).cloned().collect();
        if next_step(Some(&SessionQueue { relay_pause: None, urgent: None, items, ..q.clone() }), &run, false) == Step::Hold {
            self.hold_failed_turn(task_id, cx);
        }
    }

    /// Après un changement de la tâche : ses messages incertains vérifiés, puis la file avance.
    pub(crate) fn advance_queue(&mut self, task_id: &str, cx: &mut Context<Self>) -> Task<()> {
        if self.queue_access().is_err() { return Task::ready(()) }
        let generation = self.rt.generation;
        self.load_queue(cx);
        self.check_served(task_id, cx);
        let uncertain_ids: Vec<String> = self
            .queues
            .get(task_id)
            .map(|q| {
                q.items
                    .iter()
                    .filter(|m| m.state == crate::compose::queue::QueueState::Uncertain)
                    .map(|m| m.id.clone())
                    .collect()
            })
            .unwrap_or_default();
        let task_id = task_id.to_string();
        cx.spawn(async move |this, cx| {
            for id in uncertain_ids {
                let Ok(Some(verify)) = this.update(cx, |s, cx| {
                    (generation == s.rt.generation).then(|| s.verify(&task_id, &id, false, cx))
                }) else { return };
                verify.await;
            }
            let Ok(pump) = this.update(cx, |s, cx| (generation == s.rt.generation && s.queues.contains_key(&task_id)).then(|| s.pump(&task_id, false, cx))) else {
                return;
            };
            if let Some(pump) = pump {
                pump.await;
            }
        })
    }

    /// Suspend la file de `task_id` (Stop, archivage) s'il y a des messages qui attendent. Une
    /// suspension demandée après un envoi prioritaire (« Envoyer maintenant », relais confirmé
    /// encore derrière un écho) prévaut : il attend « Reprendre » comme les autres.
    pub(crate) fn hold_queue(&mut self, task_id: &str, cx: &mut Context<Self>) {
        if self.hold_unread_queue(task_id, Hold::Stopped, cx) {
            return;
        }
        self.change_or_fail(task_id, cx, |q| SessionQueue { urgent: None, ..with_hold(q, Hold::Stopped) });
    }

    /// La réponse au Stop n'est pas arrivée. Même « Envoyer maintenant » doit attendre
    /// une reprise explicite : l'ancien arrêt pourrait encore interrompre ce message.
    pub(super) fn hold_failed_stop(&mut self, task_id: &str, cx: &mut Context<Self>) {
        if self.hold_unread_queue(task_id, Hold::Failed, cx) {
            return;
        }
        self.change_or_fail(task_id, cx, |q| SessionQueue { urgent: None, ..with_hold(q, Hold::Failed) });
    }

    /// Sessions archivées ailleurs pendant la coupure, apprises à la reconnexion : leurs files,
    /// déjà relues, sont retenues avant toute reprise, comme à l'annonce en direct. Une suspension
    /// déjà posée (Stop, échec) n'est pas adoucie ; une priorité en attente est retirée, même sur
    /// « échec » ([`archived_hold`]). File illisible :
    /// retenue au mieux ([`Self::hold_unread_queue`]), puis à la relecture.
    pub(super) fn hold_archived_queues(&mut self, ids: &[String], cx: &mut Context<Self>) {
        for id in ids {
            if self.hold_unread_queue(id, Hold::Stopped, cx) {
                continue;
            }
            if self.queues.get(id).is_some_and(|q| archived_hold(q).is_some()) {
                self.change_or_fail(id, cx, |q| archived_hold(q).unwrap_or_else(|| q.clone()));
            }
        }
    }

    /// La file gardée n'a pu être relue : ses messages, inconnus ici, seraient suspendus sur une
    /// file vide, donc pas du tout. La suspension est retenue et posée à la relecture
    /// ([`Self::load_queue`]), avant que rien ne parte. Elle est aussi écrite tout de suite, au
    /// mieux ([`persist_unread_hold`]) : l'app fermée avant la relecture ne la perd pas.
    /// `false` : la file est relue.
    fn hold_unread_queue(&mut self, task_id: &str, hold: Hold, cx: &mut Context<Self>) -> bool {
        // Lecture seule : la suspension du propriétaire n'est pas écrite d'ici.
        if self.queue_access().is_err() {
            return true;
        }
        self.load_queue(cx);
        if self.rt.queue_loaded {
            return false;
        }
        let previous = self.rt.pending_holds.get(task_id).copied();
        let wanted = if previous == Some(Hold::Failed) { Hold::Failed } else { hold };
        // Retenue en mémoire ne veut pas dire écrite : une écriture refusée plus tôt est retentée
        // à chaque demande. Déjà écrite, `persist_unread_hold` relit le disque et n'écrit rien.
        let (kept, written) = persist_unread_hold(self, &local_store(cx), task_id, wanted, previous == Some(wanted));
        self.rt.pending_holds.insert(task_id.to_string(), kept);
        if let Err(e) = written {
            Self::toast(
                cx,
                tr_format!(
                    "Could not save the pause of this queue ({}). It applies until the app closes: check the queue before quitting.",
                    "Impossible d'écrire la suspension de cette file ({}). Elle vaut jusqu'à la fermeture de l'app : vérifie la file avant de quitter.",
                    storage_error(&e)
                ),
                Tone::Error,
            );
        }
        true
    }

    /// La session est supprimée : sa file part avec elle, du stockage aussi.
    pub(crate) fn drop_queue(&mut self, task_id: &str, cx: &mut Context<Self>) {
        if self.queue_access().is_err() { return }
        self.rt.stop_after_start.remove(task_id);
        self.rt.user_stops.remove(task_id);
        self.change_or_fail(task_id, cx, |_| empty_queue());
    }

    /// Écrit le message dans le stockage local, puis l'envoie (tâche libre, file vide ou
    /// suspendue : devant, sur-le-champ ; une tâche fermée ou en échec est rouverte), ou le met
    /// en file (tour en cours). `false` : le stockage a refusé, rien n'est parti et le
    /// compositeur garde le texte. Synchrone : le compositeur se vide dans la même frame.
    pub fn queue_message(&mut self, task_id: &str, message: ComposedMessage, cx: &mut Context<Self>) -> bool {
        self.enqueue_message(task_id, message, None, None, true, cx)
    }

    pub fn queue_checked_draft(
        &mut self, task_id: &str, message: ComposedMessage, interrupt: Option<u32>, cx: &mut Context<Self>,
    ) -> bool {
        self.enqueue_with_action(task_id, message, QueueAction::Draft(interrupt), cx)
    }

    /// [`Self::queue_message`] pour un message écrit par un client MCP (US90) : son origine est
    /// gardée dans la file et part avec lui, seulement si l'hôte l'annonce. Son tour ne dit
    /// jamais qu'une personne répond aux cartes.
    pub(crate) fn queue_message_from(&mut self, task_id: &str, message: ComposedMessage, origin: Option<MessageOrigin>, cx: &mut Context<Self>) -> bool {
        self.enqueue_message(task_id, message, None, origin, false, cx)
    }

    /// [`Self::queue_message`] ; `confirmed` : un envoi déjà confirmé pour cette destination
    /// (relais de quota) passe devant la file même si l'écho précédent attend encore son
    /// transcript. Il ne part qu'une fois cet écho retiré ([`Self::pump`]), jamais pendant un
    /// tour, et seulement vers cette destination ([`Self::queued_target`]). `origin` : celle du
    /// message renvoyé inchangé (US90). `attended` : écrit dans la fenêtre, jamais par un client MCP.
    pub(super) fn enqueue_message(
        &mut self,
        task_id: &str,
        message: ComposedMessage,
        confirmed: Option<Destination>,
        origin: Option<MessageOrigin>,
        attended: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        self.enqueue_with_action(task_id, message, QueueAction::Message(confirmed, origin, attended), cx)
    }

    /// Interrompre seulement le tour affiché au clic, une fois le nouveau message
    /// durablement enregistré. Un autre message en attente ne doit jamais être promu.
    pub fn queue_and_interrupt(
        &mut self,
        task_id: &str,
        message: ComposedMessage,
        turn: u32,
        cx: &mut Context<Self>,
    ) -> bool {
        self.enqueue_with_action(task_id, message, QueueAction::Interrupt(turn), cx)
    }

    fn enqueue_with_action(
        &mut self,
        task_id: &str,
        message: ComposedMessage,
        action: QueueAction,
        cx: &mut Context<Self>,
    ) -> bool {
        // Le compositeur interrompt, une correction se confirme : toujours dans la fenêtre.
        if let Err(e) = self.load_fresh_contexts(cx) {
            Self::fail(cx, e);
            return false;
        }
        if self.fresh_context_armed(task_id) {
            Self::fail(cx, tr(
                "Check /clear in the thread before queuing a message.",
                "Vérifie le choix /clear dans le fil avant de mettre un message en file.",
            ));
            return false;
        }
        let checked_draft = matches!(action, QueueAction::Draft(_));
        let (confirmed, interrupt, origin, attended, check) = match action {
            QueueAction::Draft(interrupt) => (None, interrupt, None, true, None),
            QueueAction::Message(to, origin, attended) => (to, None, origin, attended, None),
            QueueAction::Interrupt(turn) => (None, Some(turn), None, true, None),
            QueueAction::Correction(check) => (None, None, None, true, Some(check)),
        };
        if self.steering.intents.get(task_id).is_some_and(|i| i.text == message.text) {
            Self::fail(cx, tr(
                "Check the previous instruction before sending this text again.",
                "Vérifie la consigne précédente avant de renvoyer ce texte.",
            ));
            return false;
        }
        if let Some(turn) = interrupt
            && (!matches!(self.link, HarnessLink::Ready) || self.visible_turn(task_id) != Some(turn)
                || !self.can_stop_turn(task_id) || self.stopping_turn(task_id))
        {
            Self::fail(cx, tr(
                "The turn changed. Nothing was interrupted. Check the thread and try again.",
                "Le tour a changé. Rien n’a été interrompu. Relis le fil et réessaie.",
            ));
            return false;
        }
        if let Err(reason) = self.queue_access() {
            Self::fail(cx, reason);
            return false;
        }
        let ahead = confirmed.is_some();
        self.load_queue(cx);
        // La file gardée n'a pu être relue : ce message passerait peut-être devant un plus ancien.
        if !self.rt.queue_loaded {
            Self::fail(
                cx,
                tr(
                    "Message not sent: the saved queue cannot be read. Your message is still in the input field.",
                    "Message non envoyé : la file gardée est illisible. Il reste dans le champ.",
                ),
            );
            return false;
        }
        if self.queues.get(task_id).is_some_and(SessionQueue::guiding) {
            Self::fail(cx, tr("Check the queued instruction before sending another message.",
                "Vérifie la consigne de la file avant d’envoyer un autre message."));
            return false;
        }
        let Some(task) = self.tasks.get(task_id) else { return false };
        if let Err(reason) = self.check_message(&message.text, !message.files.is_empty()) {
            Self::fail(cx, reason);
            return false;
        }
        // Tâche libre et file qui ne part pas seule (vide, suspendue), ou tâche fermée : il part devant,
        // sauf pendant la pause d'un relais (US51).
        let paused = !ahead && self.queues.get(task_id).is_some_and(|q| q.relay_pause.is_some());
        let direct = !paused
            && (ahead || !self.echoes.contains_key(task_id))
            && self.queues.get(task_id).is_none_or(|q| q.stop_on_admission.is_none())
            && !goes_to_queue(self.queues.get(task_id), task.state);
        let managed = self.released_by_bash(task_id);
        if !managed && self.queued_copy_requires_edit(task_id) {
            if !self.refreshing_changes(task_id) {
                self.load_changes(task_id, cx).detach();
            }
            Self::fail(cx, tr(
                "Check the worktree in Changes, then send your message again. Your draft is still here.",
                "Vérifie la copie dans Changements, puis renvoie ton message. Le brouillon est conservé.",
            ));
            return false;
        }
        if managed {
            if !checked_draft || !direct || interrupt.is_some() || self.verified_resume(task_id, cx).is_none() {
                Self::fail(cx, crate::harness::managed::recheck());
                return false;
            }
            if self.pending_requests(task_id) > 0 || self.queues.get(task_id).is_some_and(|q| !q.items.is_empty())
                || self.rt.stop_calls.contains_key(task_id) || self.turn_edit_busy(task_id) || self.compaction_in_flight(task_id)
            {
                Self::fail(cx, tr(
                    "Check the queue and wait for pending actions before reopening the worktree.",
                    "Vérifie la file et termine les actions en cours avant de recréer la copie.",
                ));
                return false;
            }
        }
        // Placé derrière la file, l'envoi confirmé ferait partir d'abord des messages écrits pour
        // un autre choix : rien n'est écrit, la confirmation reste proposée.
        if ahead && !direct {
            Self::fail(
                cx,
                tr(
                    "Not sent: the session is busy or its queue is waiting. Try again when it is idle.",
                    "Non envoyé : la session travaille ou sa file attend. Réessaie quand elle sera libre.",
                ),
            );
            return false;
        }
        // Le moteur que montrait le compositeur : celui du modèle écrit avec le message.
        let engine = self.shown_engine(task_id);
        if let Err(reason) = self.check_turn_mode(task_id, message.mode, Some(&message.choice), engine.as_deref()) {
            Self::fail(cx, reason);
            return false;
        }
        let replacement = check.as_ref().and_then(|c| c.replacement()).map(|(key, _)| key.to_owned());
        let m = NewMessage {
            bash: self.is_bash(),
            id: replacement.clone().unwrap_or_else(|| new_message_id(crate::now_ms())),
            task_id: task_id.to_string(),
            text: message.text,
            files: message.files,
            mode: message.mode,
            model: message.choice.model,
            effort: message.choice.effort,
            fast: message.choice.fast.flatten(),
            engine,
            // Un arrêt en cours, même sur file vide, ou une file plus ancienne suspendue :
            // seuls les messages déjà présents au moment de ce Stop attendent « Reprendre ».
            after_stop: !direct && (self.rt.user_stops.contains(task_id)
                || self.queues.get(task_id).is_some_and(|q| q.hold == Some(Hold::Stopped))),
            confirmed_to: confirmed,
            attended: attended && origin.is_none(),
            // Sans annonce de l'hôte, rien n'est écrit : la file reste celle d'avant US90.
            origin: self.origin_to_send(origin),
        };
        // Une écriture précédente a échoué : le disque peut différer de la mémoire. Il est
        // réconcilié d'abord, sans le nouveau message ; sinon une écriture de rattrapage échouée
        // après celle du message le laisserait écrit, le compositeur le gardant aussi (doublon
        // au prochain essai, sous une autre clé).
        if self.rt.unsure_holds.contains(task_id)
            && let Err(e) = self.apply_queue(task_id, cx, SessionQueue::clone)
        {
            Self::toast(
                cx,
                tr_format!(
                    "Message not sent. Could not save to local storage ({}). Your message is still in the input field.",
                    "Message non envoyé : le stockage local refuse l'écriture ({}). Il reste dans le champ.",
                    storage_error(&e)
                ),
                Tone::Error,
            );
            return false;
        }
        let priority = interrupt.map(|_| m.id.clone());
        let before = self.queues.get(task_id).cloned();
        let id = m.id.clone();
        let mut next = if replacement.is_some() {
            // Relue et confirmée : une seule écriture sous la clé existante,
            // sans perdre son rang, ses fichiers ni les suspensions.
            let mut next = before.clone().unwrap_or_default();
            let Some(old) = next.items.iter_mut().find(|x| x.id == id && x.state == QueueState::Waiting
                && x.correction.as_ref().is_some_and(|c| c.revising)) else {
                Self::fail(cx, queue_review());
                return false;
            };
            old.text = m.text;
            old.engine = m.engine;
            // Reconfirmée dans la fenêtre : une entrée d'avant le marqueur le prend.
            old.attended = m.attended;
            old.reason = None;
            old.check = None;
            next
        } else {
            enqueue(before.as_ref().unwrap_or(&empty_queue()), m, direct)
        };
        let entry = next.items.iter_mut().find(|x| x.id == id).expect("entrée admise");
        entry.conversation_revision = self.conversation_revision(task_id);
        if checked_draft {
            match self.save_queued_draft(entry, cx) {
                Ok(draft) => entry.draft = Some(Box::new(draft)),
                Err(reason) => {
                    Self::fail(cx, reason);
                    return false;
                }
            }
        }
        if let Some(check) = &check {
            entry.correction = Some(check.queued());
            entry.correction_intro = check.queued_intro();
        }
        if let Err(e) = self.apply_queue(task_id, cx, |_| next) {
            // Disque réconcilié : seule l'écriture du nouveau message (une seule, la suspension
            // ne change pas) a échoué. Le disque n'a pas bougé, la file revient telle qu'elle
            // était, et le texte reste au compositeur.
            if let Err(reason) = self.queue_access() {
                Self::fail(cx, reason);
                return false;
            }
            match before {
                Some(q) => {
                    self.queues.insert(task_id.to_string(), q);
                }
                None => {
                    self.queues.remove(task_id);
                }
            }
            self.changed(cx);
            Self::toast(
                cx,
                tr_format!(
                    "Message not sent. Could not save to local storage ({}). Your message is still in the input field.",
                    "Message non envoyé : le stockage local refuse l'écriture ({}). Il reste dans le champ.",
                    storage_error(&e)
                ),
                Tone::Error,
            );
            return false;
        }
        if checked_draft {
            self.remember_quotes(task_id, &id, cx);
        }
        if let Some(check) = check {
            self.rt.queue_checks.insert(id.clone(), check);
        }
        if let Some(id) = priority {
            self.send_queued_now(task_id, &id, cx);
            return true;
        }
        // Le harness s'est arrêté : écrire la suite le relance (comme « Relancer ») ; le message
        // attend dans la file et part à la reconnexion.
        if matches!(self.link, HarnessLink::Lost { .. }) && !self.link.missing_package() {
            self.connect(cx).detach();
            return true;
        }
        let pump = self.pump_draft(task_id, direct && replacement.is_none(), managed.then_some(id.as_str()), cx);
        pump.detach();
        true
    }

    /// Retire l'écho du message `id` de `task_id`, s'il est encore là.
    pub(crate) fn drop_echo(&mut self, task_id: &str, id: &str) {
        if self.echoes.get(task_id).is_some_and(|e| e.id == id) {
            self.echoes.remove(task_id);
            // Refusé : il n'y a pas de tour à arrêter pour lui.
            self.rt.stop_after_start.remove(task_id);
            self.rt.user_stops.remove(task_id);
        }
    }

    /// « Reprendre » : lève la suspension et envoie le premier message en attente.
    pub fn resume_queue(&mut self, task_id: &str, cx: &mut Context<Self>) {
        if self.queued_copy_requires_edit(task_id) {
            Self::fail(cx, crate::harness::managed::recheck());
            return;
        }
        if self.queues.get(task_id).is_some_and(SessionQueue::guiding) { return }
        let stopping = self.rt.user_stops.contains(task_id) || self.rt.stop_calls.contains_key(task_id);
        let resumed = self.change_or_fail(task_id, cx, |q| {
            let mut resumed = SessionQueue { hold: None, relay_pause: None, ..q.clone() };
            // Si le Stop est encore en transit, son retour relancera la file. Conserver
            // le choix de reprendre sans lever la suspension d'un éventuel échec réel.
            if stopping && q.hold == Some(Hold::Stopped)
                && let Some(next) = resumed.items.iter_mut().find(|m| m.state == crate::compose::queue::QueueState::Waiting)
            {
                next.after_stop = true;
            }
            resumed
        });
        // Levée refusée : la file vient d'être suspendue sur échec. Un envoi demandé par
        // l'utilisateur passerait outre ; il faudra « Reprendre » de nouveau.
        if !resumed {
            return;
        }
        self.pump(task_id, true, cx).detach();
    }

    /// « Envoyer maintenant » : devant, en arrêtant le tour en cours ; « Renvoyer » un message
    /// incertain ou absent (même clé).
    pub fn send_queued_now(&mut self, task_id: &str, id: &str, cx: &mut Context<Self>) {
        if self.queued_copy_requires_edit(task_id) {
            Self::fail(cx, crate::harness::managed::recheck());
            return;
        }
        if self.queues.get(task_id).is_some_and(SessionQueue::guiding) { return }
        let Some(m) = self.queues.get(task_id).and_then(|q| q.items.iter().find(|x| x.id == id)).cloned() else { return };
        use crate::compose::queue::QueueState;
        if m.state == QueueState::Flying || m.correction.is_some() && m.state != QueueState::Waiting {
            return;
        }
        // Un relais confirmé dont la réponse s'est perdue a peut-être changé le moteur du fil :
        // rien ne le renvoie (ni n'arrête un tour pour lui) avant que le journal prouve son absence.
        if m.confirmed_to.is_some() && m.state == QueueState::Uncertain {
            Self::fail(
                cx,
                tr(
                    "This relay may already have been received. Check the harness log first: it can be resent only once its absence is shown.",
                    "Ce relais a peut-être déjà été reçu. Vérifie d’abord au journal du harness : il ne se renvoie qu’une fois son absence établie.",
                ),
            );
            return;
        }
        if self.is_bash() && m.state != QueueState::Waiting {
            Self::fail(
                cx,
                tr(
                    "Bash cannot guarantee exactly-once delivery. Check the thread before restoring this message to the draft.",
                    "Bash ne garantit pas un envoi unique. Vérifie le fil avant de reprendre ce message dans le brouillon.",
                ),
            );
            return;
        }
        match self.queued_target(task_id, &m) {
            Ok((target, _)) if self.correction_ready(task_id, &m, &target, cx) => {}
            Ok(_) => return,
            Err(reason) if m.correction.is_some() => {
                self.rt.queue_checks.remove(id);
                self.change_or_fail(task_id, cx, |q| refused(q, id, &reason, false));
                Self::fail(cx, reason);
                return;
            }
            Err(reason) => {
                Self::fail(cx, tr_format!("{reason} Choose “Edit” to recover the message.", "{reason} Utilise « Modifier » pour reprendre le message."));
                return;
            }
        }
        // Incertain ou absent : renvoyé sous la même clé (jamais admis deux fois) ; en attente : devant.
        let waiting = m.state == QueueState::Waiting;
        // Refusé : la priorité est retirée et la file suspendue (`storage_unsure`). Ni arrêt du
        // tour en cours, ni envoi : le message attend « Reprendre » ou un nouvel essai.
        if !self.change_or_fail(task_id, cx, |q| if waiting { send_now(q, id) } else { resend(q, id) }) {
            return;
        }
        let state = self.tasks.get(task_id).map(|t| t.state);
        // Pendant un tour, il ne part qu'à sa fin : le tour est arrêté.
        if matches!(state, Some(TaskState::Starting | TaskState::Running)) {
            self.stop_turn(task_id, false, cx).detach();
        } else {
            self.pump(task_id, true, cx).detach();
        }
    }

    pub fn move_queued(&mut self, task_id: &str, id: &str, cx: &mut Context<Self>) {
        if self.queues.get(task_id).is_some_and(SessionQueue::guiding) { return }
        self.change_or_fail(task_id, cx, |q| move_up(q, id));
    }

    /// Avant de retirer `id` à la demande de l'utilisateur : une file qui pourrait partir seule
    /// est d'abord suspendue sur disque. Si l'effacement échoue ensuite, ou si l'app s'arrête
    /// entre deux écritures, la file relue ne renvoie pas ce message. Rend la suspension d'avant ;
    /// `Err` : rien n'a changé (stockage en lecture seule, plein…).
    fn prepare_removal(&mut self, task_id: &str, id: &str, cx: &mut Context<Self>) -> Result<Option<Hold>, String> {
        self.queue_access()?;
        let Some(q) = self.queues.get(task_id).cloned() else { return Ok(None) };
        let original = q.hold;
        let movable = q.items.iter().any(|m| m.id == id && m.state == QueueState::Waiting);
        // Une suspension posée en mémoire après un refus n'est peut-être pas sur disque : elle
        // est réécrite avant que le message ne soit recopié ou retiré.
        let durable = !self.rt.unsure_holds.contains(task_id);
        if !movable || (original == Some(Hold::Failed) && durable) {
            return Ok(original);
        }
        if let Err(e) = self.apply_queue(task_id, cx, |q| SessionQueue { hold: Some(Hold::Failed), ..q.clone() }) {
            // Rien n'a changé sur disque. L'utilisateur ne veut plus de ce message : en mémoire,
            // la file ne part plus seule, et la suspension sera réécrite dès que possible.
            self.queue_access()?;
            let mut q = q;
            if let Some(m) = q.items.iter_mut().find(|m| m.id == id) {
                m.reason = Some(tr_format!("Could not remove it from the queue ({}).", "Impossible de le retirer de la file ({}).", storage_error(&e)));
            }
            self.queues.insert(task_id.to_string(), q);
            self.storage_unsure(task_id, cx);
            return Err(e);
        }
        Ok(original)
    }

    /// Retire `id` et rend à la file sa suspension d'avant. En cas de refus, la mémoire suit le
    /// disque : le message encore écrit reste affiché, sa file suspendue, avec la raison.
    fn finish_removal(&mut self, task_id: &str, id: &str, original: Option<Hold>, copied: bool, cx: &mut Context<Self>) -> Removal {
        let Some(previous) = self.queues.get(task_id).cloned() else { return Removal::Done };
        let Err(e) = self.apply_queue(task_id, cx, |q| SessionQueue { hold: original, ..removed(q, id) }) else {
            return Removal::Done;
        };
        if self.queue_access().is_err() { return Removal::Kept(e) }
        let store = local_store(cx);
        // Table ou fichier du message illisible : tenu pour encore écrit, l'utilisateur garde
        // sa copie lisible et peut le retirer de nouveau.
        let still = store
            .read(previous.items.iter().find(|m| m.id == id).map_or(StoreName::Queue, correction::table))
            .map_or(true, |t| t.entries.iter().any(|(k, _)| k == id) || t.broken.iter().any(|k| k == id));
        let mut q = if still { previous } else { SessionQueue { hold: Some(Hold::Failed), ..removed(&previous, id) } };
        if waiting_count(Some(&q)) > 0 {
            q.hold = Some(Hold::Failed);
            q.urgent = None;
            q.stop_on_admission = None;
        }
        if still && let Some(m) = q.items.iter_mut().find(|m| m.id == id) {
            m.reason = Some(if copied {
                tr_format!(
                    "Already copied to the draft, but still in the queue ({}). Remove it before resuming.",
                    "Déjà recopié dans le brouillon, mais encore dans la file ({}). Retire-le avant de reprendre.",
                    storage_error(&e)
                )
            } else {
                tr_format!("Could not remove it from the queue ({}).", "Impossible de le retirer de la file ({}).", storage_error(&e))
            });
        }
        if q.items.is_empty() {
            self.queues.remove(task_id);
        } else {
            self.queues.insert(task_id.to_string(), q);
        }
        self.rt.unsure_holds.insert(task_id.to_string());
        self.changed(cx);
        // Effacé : seule la suspension temporaire n'a pu être levée.
        if still { Removal::Kept(e) } else { Removal::HoldLeft(e) }
    }

    fn hold_left_error(e: &str) -> String {
        tr_format!(
            "The message was removed from the queue, but local storage could not lift its temporary pause ({}). The remaining messages wait for “Resume”.",
            "Le message est retiré de la file, mais le stockage local n'a pu lever sa suspension temporaire ({}). Les messages restants attendent « Reprendre ».",
            storage_error(e)
        )
    }

    /// « Modifier » : le message revient au brouillon ; `false` si le brouillon n'a pu être écrit
    /// (le message reste alors dans la file). `true` avec une erreur notifiée : recopié, mais
    /// encore dans la file, suspendue.
    pub fn edit_queued(&mut self, task_id: &str, id: &str, cx: &mut Context<Self>) -> bool {
        let Some(m) = self.queues.get(task_id).and_then(|q| q.items.iter().find(|x| x.id == id)).cloned() else {
            return false;
        };
        if m.correction.is_some() { return false; }
        if !(matches!(m.state, QueueState::Waiting | QueueState::Absent)
            || (self.is_bash() && m.state == QueueState::Uncertain))
        {
            return false;
        }
        let original = match self.prepare_removal(task_id, id, cx) {
            Ok(hold) => hold,
            Err(e) => {
                Self::fail(
                    cx,
                    tr_format!(
                        "Could not edit the message: local storage refused the write ({}). It stays in the queue, paused.",
                        "Modification impossible : le stockage local refuse l'écriture ({}). Le message reste dans la file, suspendue.",
                        storage_error(&e)
                    ),
                );
                return false;
            }
        };
        if let Some(saved) = &m.draft {
            if let Err(reason) = self.edit_checked_draft(task_id, &m, saved, cx) {
                self.change_or_fail(task_id, cx, |q| {
                    let mut q = SessionQueue { urgent: None, stop_on_admission: None, ..with_hold(q, Hold::Failed) };
                    if let Some(x) = q.items.iter_mut().find(|x| x.id == id) {
                        x.reason = Some(reason.clone());
                    }
                    q
                });
                Self::fail(cx, reason);
                return false;
            }
        } else if !self.edit_plain_message(task_id, &m, original, cx) {
            return false;
        }
        // Une ancienne demande Ask ne doit pas revenir dans un compositeur déjà en Auto ou
        // Yolo. Le compositeur la présentera en lecture seule ou demandera un nouveau choix.
        if m.draft.is_none() && m.mode == Some(PermissionMode::Ask) {
            self.mode_choice.insert(task_id.into(), PermissionMode::Ask);
        }
        match self.finish_removal(task_id, id, original, true, cx) {
            Removal::Done => {}
            Removal::HoldLeft(e) => Self::fail(cx, Self::hold_left_error(&e)),
            Removal::Kept(e) => Self::fail(
                cx,
                tr_format!(
                    "The message is in the draft, but local storage could not remove it from the queue ({}). The queue is paused: remove the queued copy before resuming.",
                    "Le message est dans le brouillon, mais le stockage local n'a pu le retirer de la file ({}). La file est suspendue : retire la copie en file avant de reprendre.",
                    storage_error(&e)
                ),
            ),
        }
        true
    }

    /// Anciennes entrées ou demandes sans provenance du compositeur.
    fn edit_plain_message(&mut self, task_id: &str, m: &QueuedMessage, original: Option<Hold>, cx: &mut Context<Self>) -> bool {
        let id = m.id.as_str();
        // Le brouillon d'abord, écrit : le message ne quitte la file qu'une fois gardé là.
        let drafts = DraftsStore::global(cx);
        // `None` : écrit ; `Some(true)` : refusé, le brouillon d'avant réécrit ; `Some(false)` :
        // refusé, et le disque porte peut-être déjà le texte du message (texte et fichiers sont
        // écrits à part), sans retour arrière confirmé.
        let refused = drafts.update(cx, |d, cx| {
            // Un brouillon gardé illisible jusqu'ici est relu d'abord : le retour arrière ne doit
            // pas réécrire un état qui l'ignore (et l'effacer du disque).
            d.recover(task_id, cx);
            let before = d.draft(task_id);
            let text = if before.text.trim().is_empty() { m.text.clone() } else { format!("{}\n\n{}", m.text, before.text) };
            let mut files = m.files.clone();
            files.extend(before.files.iter().cloned());
            let edited = Draft { text, files };
            d.set_draft(task_id, edited.clone(), cx);
            if d.flush(task_id, cx) {
                None
            } else if d.draft(task_id) != edited {
                // Un brouillon gardé relu pendant l'écriture vient d'y être joint : `before`
                // l'ignore, le réécrire le perdrait. Le champ garde tout, sans retour arrière.
                Some(false)
            } else {
                d.set_draft(task_id, before, cx);
                Some(d.flush(task_id, cx))
            }
        });
        match refused {
            None => {}
            Some(true) => {
                // La suspension posée pour ce retrait est levée ; refusée, la file reste suspendue.
                if self.queues.get(task_id).is_some_and(|q| q.hold != original) {
                    self.change_or_fail(task_id, cx, |q| SessionQueue { hold: original, ..q.clone() });
                }
                return false;
            }
            Some(false) => {
                // Une copie peut être restée au brouillon : la file reste suspendue, sinon le
                // message repartirait seul au prochain lancement et reviendrait aussi au brouillon.
                let why = tr(
                    "Could not edit it: the draft may already contain a copy. Check the draft before resuming.",
                    "Modification impossible : le brouillon en contient peut-être déjà une copie. Vérifie-le avant de reprendre.",
                );
                self.change_or_fail(task_id, cx, |q| {
                    let mut q = SessionQueue { urgent: None, stop_on_admission: None, ..with_hold(q, Hold::Failed) };
                    if let Some(x) = q.items.iter_mut().find(|x| x.id == id) {
                        x.reason = Some(why.to_string());
                    }
                    q
                });
                Self::fail(
                    cx,
                    tr(
                        "Could not edit the message: local storage refused to save the draft, which may already contain a copy. The queue is paused: check the draft before resuming.",
                        "Modification impossible : le stockage local refuse d'écrire le brouillon, qui en contient peut-être déjà une copie. La file est suspendue : vérifie le brouillon avant de reprendre.",
                    ),
                );
                return false;
            }
        }
        true
    }

    pub fn remove_queued(&mut self, task_id: &str, id: &str, cx: &mut Context<Self>) {
        if !self.queues.get(task_id).is_some_and(|q| q.items.iter().any(|x| x.id == id && !matches!(x.state, QueueState::Flying | QueueState::Guiding { .. })
            // Bash ne prouve jamais une absence : l'utilisateur vérifie le fil, puis retire la demande.
            && !(x.correction.is_some() && x.state == QueueState::Uncertain && !self.is_bash()))) {
            return;
        }
        let unsure = self.queues.get(task_id).is_some_and(|q| q.items.iter().any(|x| x.id == id && matches!(x.state, QueueState::Uncertain | QueueState::Absent)));
        let correction = self.queues.get(task_id).filter(|_| unsure)
            .and_then(|q| q.items.iter().find(|x| x.id == id)).and_then(|x| x.correction.as_ref()).map(|c| c.id.clone());
        let removal = match self.prepare_removal(task_id, id, cx) {
            Ok(original) => self.finish_removal(task_id, id, original, false, cx),
            Err(e) => Removal::Kept(e),
        };
        if let (Removal::Done, Some(correction)) = (&removal, &correction) {
            crate::review::actions::correction::PrCorrections::withdrawn(correction, cx);
        }
        match removal {
            // Le message incertain retenait la file : sans lui, elle reprend son cours ou dit pourquoi
            // elle attend (US51).
            Removal::Done if unsure => self.pump(task_id, false, cx).detach(),
            Removal::Done => {}
            Removal::HoldLeft(e) => Self::fail(cx, Self::hold_left_error(&e)),
            Removal::Kept(e) => Self::fail(
                cx,
                tr_format!(
                    "Could not remove the message: local storage refused the write ({}). It stays in the queue, paused.",
                    "Suppression impossible : le stockage local refuse l'écriture ({}). Le message reste dans la file, suspendue.",
                    storage_error(&e)
                ),
            ),
        }
    }

    /// « Vérifier » : cherche au journal la preuve d'un message incertain.
    pub fn check_queued(&mut self, task_id: &str, id: &str, cx: &mut Context<Self>) -> Task<()> {
        self.verify(task_id, id, false, cx)
    }
}
