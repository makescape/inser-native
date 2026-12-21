//! Les corrections utilisent les mêmes rangs, suspensions, écritures et accusés
//! que les autres messages. Seuls leur emplacement et le droit de départ diffèrent.

use super::*;
use crate::review::actions::correction::{Confirmed, queue_review};

pub(super) fn table(m: &QueuedMessage) -> StoreName {
    if m.correction.is_some() { StoreName::Corrections } else { StoreName::Queue }
}

impl AgentsStore {
    /// Le profil est parfois connu seulement après la lecture du statut.
    pub(in crate::store) fn select_queue_profile(&mut self) {
        let profile = self.draft_profile();
        if self.rt.queue_profile.as_ref().is_some_and(|p| *p != profile) {
            self.rt.queue_checks.clear();
            self.queues.retain(|_, q| {
                q.items.retain(|m| m.correction.is_none());
                q.urgent = q.urgent.take().filter(|id| q.items.iter().any(|m| m.id == *id));
                q.stop_on_admission = q.stop_on_admission.take().filter(|id| q.items.iter().any(|m| m.id == *id));
                !q.items.is_empty() || q.relay_pause.is_some()
            });
            self.rt.queue_loaded = false;
        }
        self.rt.queue_profile = Some(profile);
    }

    /// Une lecture mémorisée ne suffit pas pour recréer une demande. Ne jamais
    /// déduire une absence d'une entrée illisible ou d'un écart disque/mémoire.
    pub(crate) fn read_corrections(&mut self, task: &str, check: &Confirmed, cx: &mut Context<Self>) -> Result<(), String> {
        self.select_queue_profile();
        self.load_queue(cx);
        let unreadable = || tr("Can’t verify the saved queue. Nothing was sent.",
            "Impossible de vérifier la file enregistrée. Rien n’est parti.").to_owned();
        if !self.rt.queue_loaded || self.rt.unsure_holds.contains(task) { return Err(unreadable()); }
        let store = local_store(cx);
        let mark = check.queued();
        let items = self.queues.get(task).map(|q| q.items.as_slice()).unwrap_or_default();
        let mut found = false;
        for name in [StoreName::Queue, StoreName::Corrections, StoreName::Holds] {
            let saved = store.read(name).map_err(|e| format!("{} {}", unreadable(), storage_error(&e)))?;
            if !saved.broken.is_empty() { return Err(unreadable()); }
            for (id, raw) in saved.entries {
                if name == StoreName::Holds {
                    if id == task && read_hold(&raw).is_none() { return Err(unreadable()); }
                    continue;
                }
                if raw.get("taskId").and_then(Value::as_str).ok_or_else(unreadable)? != task { continue; }
                let mut m: QueuedMessage = serde_json::from_value(raw).map_err(|_| unreadable())?;
                if m.id != id || table(&m) != name { return Err(unreadable()); }
                let Some(old) = &mut m.correction else { continue };
                if old.profile != mark.profile || (old.source != mark.source && old.id != mark.id) { continue; }
                if let Some((key, previous)) = check.replacement() {
                    if key != id || previous != old.id || old.source != mark.source || m.state != QueueState::Waiting {
                        return Err(queue_review().into());
                    }
                    // Le choix de reprendre n'est pas sérialisé. Exiger qu'il soit
                    // toujours présent en mémoire sur cette entrée précise.
                    old.revising = true;
                } else if old.id != mark.id {
                    return Err(queue_review().into());
                }
                if found || !items.contains(&m) { return Err(unreadable()); }
                found = true;
            }
        }
        if !found && (check.replacement().is_some() || items.iter().any(|m| m.correction.as_ref()
            .is_some_and(|c| c.source == mark.source || c.id == mark.id)))
        {
            return Err(unreadable());
        }
        Ok(())
    }

    pub(crate) fn queue_correction(&mut self, task: &str, message: ComposedMessage, check: Rc<Confirmed>, cx: &mut Context<Self>) -> bool {
        self.enqueue_with_action(task, message, QueueAction::Correction(check), cx)
    }

    /// Ne copie rien dans le compositeur ordinaire. Une nouvelle préparation
    /// depuis la même PR retrouvera la consigne à relire.
    pub fn revise_correction(&mut self, task: &str, id: &str, cx: &mut Context<Self>) {
        let profile = self.draft_profile();
        let Some(m) = self.queues.get_mut(task).and_then(|q| q.items.iter_mut().find(|m| m.id == id)) else { return };
        let Some(c) = &mut m.correction else { return };
        if c.profile != profile || m.state != QueueState::Waiting { return; }
        c.revising = true;
        self.rt.queue_checks.remove(id);
        self.changed(cx);
    }

    /// Avant une priorité (qui pourrait arrêter le tour), puis au départ effectif.
    pub(super) fn correction_ready(&mut self, task: &str, m: &QueuedMessage, target: &SendTarget, cx: &mut Context<Self>) -> bool {
        if m.correction.is_none() { return true; }
        let result = self.rt.queue_checks.get(&m.id).map(|watch| watch.before_send(self, task, m, target, cx));
        let reason = match result {
            Some(Ok(())) => return true,
            Some(Err(why)) => why.text(),
            None => queue_review().into(),
        };
        self.rt.queue_checks.remove(&m.id);
        self.change_or_fail(task, cx, |q| {
            let mut next = q.clone();
            if next.urgent.as_ref() == Some(&m.id) { next.urgent = None; }
            if next.stop_on_admission.as_ref() == Some(&m.id) { next.stop_on_admission = None; }
            if let Some(x) = next.items.iter_mut().find(|x| x.id == m.id && x.reason.is_none()) {
                x.reason = Some(reason);
            }
            next
        });
        false
    }
}
