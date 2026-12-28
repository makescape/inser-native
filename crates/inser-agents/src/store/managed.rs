//! L’intention appartient au brouillon, la preuve à une connexion. Tant que
//! l’intention existe, aucune autre voie ne peut envoyer le texte sur place.

use super::*;
use crate::compose::drafts::DraftsStore;
use crate::compose::excerpts::digest;
use crate::compose::storage::{StoreName, local_store};
use crate::harness::managed::{ManagedWorktreeGuard, METHODS};
use crate::review::folder::local_folder_path;
use serde::{Deserialize, Serialize};

#[cfg(test)]
mod tests;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManagedChoice {
    Checking,
    Ready(String),
    Blocked(String),
    Uncertain,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Intent {
    project: String,
    profile: String,
    pending: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Probe {
    identity: String,
    generation: u64,
    epoch: u64,
    result: Option<Result<ManagedWorktreeGuard, String>>,
}

#[derive(Default)]
pub(super) struct ManagedDrafts {
    intents: BTreeMap<DraftSlot, Intent>,
    probes: BTreeMap<DraftSlot, Probe>,
    broken: HashSet<DraftSlot>,
    loaded: bool,
    unavailable: bool,
}

#[derive(Clone, Debug)]
pub(super) struct Destination {
    pub(super) slot: DraftSlot,
    pub(super) guard: ManagedWorktreeGuard,
    generation: u64,
    epoch: u64,
    intent: Intent,
}

pub(super) fn changed() -> String {
    tr(
        "Check the session copy again or cancel it in the project menu.",
        "Vérifie à nouveau la copie de session ou annule-la dans le menu du projet.",
    ).into()
}

fn storage_failure() -> String {
    tr(
        "Could not read or save the destination of your message. Check local storage before trying again.",
        "Impossible de lire ou d’enregistrer la destination du message. Vérifie le stockage local avant de réessayer.",
    ).into()
}

impl AgentsStore {
    pub fn managed_copy_host(&self) -> bool {
        self.is_bash() && !self.bash_paths_remote() && self.service_link.is_none()
            && self.connected_profile().is_some_and(local_folder_path)
            && METHODS.iter().all(|m| self.session_method(m, self.session_protocols.managed_worktree_protocol))
    }

    pub fn managed_release_host(&self) -> bool {
        use crate::harness::{managed::RESUME, release::{PREVIEW_METHOD, RELEASE_METHOD}};
        self.managed_copy_host()
            && self.session_method(RESUME, self.session_protocols.managed_resume_protocol)
            && [PREVIEW_METHOD, RELEASE_METHOD].iter().all(|m| self.session_method(m, self.session_protocols.worktree_release_protocol))
    }

    pub fn managed_release_current(&self, cx: &App) -> bool {
        self.managed_release_host() && self.managed_copy_current(cx)
    }

    pub(super) fn released_by_bash(&self, id: &str) -> bool {
        self.is_bash() && matches!(self.changes.get(id), Some(ChangesSlot::Released { .. }))
    }

    /// La reprise exige le brouillon confirmé pour le reçu courant. La file, y
    /// compris celle restaurée au démarrage, ne porte pas cette autorisation.
    pub fn queued_copy_requires_edit(&self, id: &str) -> bool {
        self.released_by_bash(id) || self.is_bash() && self.closed_copy_unavailable(id)
    }

    pub(super) fn verified_resume(&self, id: &str, cx: &App) -> Option<&crate::harness::managed::ManagedRelease> {
        let ChangesSlot::Released { managed: Some(proof), .. } = self.changes.get(id)? else { return None };
        (self.released_copy(id) == Some(true) && self.managed_release_current(cx)
            && !self.switching_harness() && !self.deleting.contains(id)).then_some(proof.as_ref())
    }

    pub fn managed_copy_current(&self, cx: &App) -> bool {
        let Some(client) = crate::harness::current_harness_client(cx) else { return false };
        self.managed_copy_host() && client.is_real() && self.same_session_source(&client)
            && self.harness_launch.as_ref().is_some_and(|launch| {
                launch.kind == crate::harness::core::HarnessKind::Bash
                    && cx.try_global::<inser_ui::core::CoreHandle>().is_some_and(|core| {
                        crate::harness::core::launched_harness(&core.0).as_ref() == Some(launch)
                    })
            })
    }

    pub(super) fn load_managed_choices(&mut self, cx: &mut Context<Self>) {
        if self.managed_drafts.loaded { return; }
        let Ok(table) = local_store(cx).read(StoreName::Placements) else {
            self.managed_drafts.unavailable = true;
            return;
        };
        let mut state = ManagedDrafts { loaded: true, ..Default::default() };
        for slot in DraftSlot::ALL {
            if table.broken.iter().any(|key| key == slot.key()) {
                state.broken.insert(slot);
            } else if let Some((_, raw)) = table.entries.iter().find(|(k, _)| k == slot.key()) {
                match serde_json::from_value::<Intent>(raw.clone()) {
                    Ok(intent) if !intent.project.is_empty() && !intent.profile.is_empty()
                        && intent.pending.as_deref().is_none_or(crate::harness::desktop_task) => {
                        state.intents.insert(slot, intent);
                    }
                    _ => { state.broken.insert(slot); }
                }
            }
        }
        self.managed_drafts = state;
    }

    pub fn has_managed_choice(&self, slot: DraftSlot) -> bool {
        let state = &self.managed_drafts;
        state.unavailable || state.broken.contains(&slot) || state.intents.contains_key(&slot)
    }

    fn copy_project(&self, slot: DraftSlot) -> Option<&str> {
        self.draft_project(slot).map(String::as_str).filter(|project| {
            self.managed_copy_host() && self.staged_worktree(slot).is_none() && local_folder_path(project)
                && crate::derive::harness_copy(project).is_none()
        })
    }

    pub fn can_choose_managed_copy(&self, slot: DraftSlot) -> bool {
        self.managed_drafts.loaded && self.copy_project(slot).is_some() && self.keeps_draft(slot) && !self.has_continuation(slot)
            && !self.rt.starting_drafts.values().any(|other| *other == slot)
    }

    pub fn can_retry_copy(&self, slot: DraftSlot) -> bool {
        !self.has_managed_choice(slot) || self.managed_drafts.unavailable
            || self.managed_drafts.intents.get(&slot).is_some_and(|intent| {
                intent.pending.is_none() && self.same_project(slot, intent)
            })
    }

    fn same_project(&self, slot: DraftSlot, intent: &Intent) -> bool {
        self.copy_project(slot).is_some_and(|path| intent.project == digest(path)) && self.draft_profile() == intent.profile
    }

    pub fn managed_choice(&self, slot: DraftSlot) -> Option<ManagedChoice> {
        let state = &self.managed_drafts;
        if state.unavailable || state.broken.contains(&slot) {
            return Some(ManagedChoice::Blocked(storage_failure()));
        }
        let intent = state.intents.get(&slot)?;
        if let Some(task) = &intent.pending {
            return Some(if self.rt.starting_drafts.get(task) == Some(&slot) {
                ManagedChoice::Checking
            } else {
                ManagedChoice::Uncertain
            });
        }
        if !self.same_project(slot, intent) {
            return Some(ManagedChoice::Blocked(tr(
                "The project or host changed. Return to the original project and host or cancel the copy in the project menu.",
                "Le projet ou l’hôte a changé. Reviens au projet et à l’hôte d’origine ou annule la copie dans le menu du projet.",
            ).into()));
        }
        let Some(probe) = state.probes.get(&slot).filter(|probe| {
            probe.generation == self.rt.generation && probe.epoch == self.epoch
        }) else { return Some(ManagedChoice::Blocked(changed())) };
        Some(match &probe.result {
            None => ManagedChoice::Checking,
            Some(Ok(guard)) => ManagedChoice::Ready(guard.head.clone()),
            Some(Err(error)) => ManagedChoice::Blocked(error.clone()),
        })
    }

    fn remember_copy(&mut self, slot: DraftSlot, intent: Option<Intent>, cx: &mut Context<Self>) -> Result<(), String> {
        let storage = local_store(cx);
        if let Some(intent) = intent {
            storage.put(StoreName::Placements, slot.key(), &serde_json::json!(intent)).map_err(|_| storage_failure())?;
            self.managed_drafts.intents.insert(slot, intent);
        } else {
            storage.delete(StoreName::Placements, slot.key()).map_err(|_| storage_failure())?;
            self.managed_drafts.intents.remove(&slot);
            self.managed_drafts.broken.remove(&slot);
            self.managed_drafts.probes.remove(&slot);
        }
        self.changed_volatile(cx);
        Ok(())
    }

    pub fn cancel_managed_copy(&mut self, slot: DraftSlot, cx: &mut Context<Self>) -> Result<(), String> {
        if !self.managed_drafts.loaded || !self.has_managed_choice(slot) || self.rt.starting_drafts.values().any(|v| *v == slot) {
            return Err(changed());
        }
        self.remember_copy(slot, None, cx)
    }

    /// Une relecture ne peut jamais déplacer le choix vers un autre dépôt.
    pub fn choose_managed_copy(&mut self, slot: DraftSlot, cx: &mut Context<Self>) -> Result<(), String> {
        self.load_managed_choices(cx);
        if !self.can_choose_managed_copy(slot) || !self.managed_copy_current(cx) || self.managed_drafts.broken.contains(&slot)
            || DraftsStore::global(cx).read(cx).correction_id(slot.key()).is_some()
        {
            return Err(changed());
        }
        let path = self.copy_project(slot).ok_or_else(changed)?.to_string();
        let wanted = Intent { project: digest(&path), profile: self.draft_profile(), pending: None };
        if self.managed_drafts.intents.get(&slot).is_some_and(|previous| previous != &wanted) { return Err(changed()); }
        self.remember_copy(slot, Some(wanted.clone()), cx)?;
        let probe = Probe { identity: fresh_task_id(), generation: self.rt.generation, epoch: self.epoch, result: None };
        self.managed_drafts.probes.insert(slot, probe.clone());
        let read = Self::client(cx).managed_probe(path);
        cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |s, cx| {
                if s.managed_drafts.probes.get(&slot) != Some(&probe) { return; }
                let current = s.same_project(slot, &wanted) && s.managed_copy_current(cx)
                    && s.rt.generation == probe.generation && s.epoch == probe.epoch;
                let result = if current { result } else { Err(changed()) };
                s.managed_drafts.probes.insert(slot, Probe { result: Some(result), ..probe });
                s.changed_volatile(cx);
            });
        }).detach();
        Ok(())
    }
}

impl AgentsStore {
    pub fn start_in_managed_copy(
        &mut self, task: NewTask, slot: DraftSlot, draft: crate::compose::drafts::Draft, cx: &mut Context<Self>,
    ) -> Result<Task<()>, String> {
        if !self.can_choose_managed_copy(slot) || !matches!(self.managed_choice(slot), Some(ManagedChoice::Ready(_)))
            || !self.managed_copy_current(cx) || task.repo.as_ref() != self.draft_project(slot)
            || task.placement != Some(Placement::Worktree) || task.side_of.is_some() || task.side_checkout.is_some()
            || task.external || task.origin.is_some() || task.goal.is_some() || task.consigne.trim().is_empty() && task.attachments.is_empty()
        {
            return Err(changed());
        }
        let guard = self.managed_drafts.probes.get(&slot)
            .and_then(|p| p.result.as_ref()?.as_ref().ok()).cloned().ok_or_else(changed)?;
        let mut intent = self.managed_drafts.intents.get(&slot).cloned().ok_or_else(changed)?;
        let key = slot.key();
        let drafts = DraftsStore::global(cx);
        let revision = drafts.update(cx, |d, cx| {
            if d.goal_mode(key) || d.correction_id(key).is_some() || d.picking_folder(key) || d.reading_attachments(key) {
                return Err(changed());
            }
            // La dernière frappe peut précéder Change. La sauver avant la réservation.
            if d.draft(key) != draft { d.set_draft(key, draft.clone(), cx); }
            if !d.flush_rewind(key, cx) { return Err(storage_failure()); }
            Ok(d.edit_revision(key))
        })?;
        let id = fresh_task_id();
        intent.pending = Some(id.clone());
        self.remember_copy(slot, Some(intent.clone()), cx)?;
        let destination = Destination { slot, intent: intent.clone(), guard, generation: self.rt.generation, epoch: self.epoch };
        let start = self.begin_managed_start(task, id, destination, cx);
        Ok(cx.spawn(async move |this, cx| {
            let outcome = start.await;
            let _ = this.update(cx, |s, cx| {
                if s.managed_drafts.intents.get(&slot) != Some(&intent) { return; }
                let next = match outcome {
                    StartOutcome::Uncertain { .. } => {
                        s.changed_volatile(cx);
                        return;
                    }
                    StartOutcome::Refused => {
                        s.managed_drafts.probes.remove(&slot);
                        Some(Intent { pending: None, ..intent })
                    }
                    StartOutcome::Admitted { task, current } => {
                        let same = drafts.read(cx).edit_revision(key) == revision && drafts.read(cx).draft(key) == draft;
                        if same {
                            let saved = drafts.update(cx, |d, cx| {
                                d.set_draft(key, Default::default(), cx);
                                d.flush(key, cx)
                            });
                            if !saved {
                                Self::fail(cx, storage_failure());
                                return;
                            }
                        }
                        if same && current && s.same_project(slot, &intent) && s.view == View::Sessions
                            && s.draft_index(slot) == Some(s.active_position()) && s.tasks.contains_key(&task)
                        {
                            s.set_draft_project(slot, None, cx);
                            s.open_session(&task, false, cx);
                        }
                        if same {
                            None
                        } else {
                            // Le texte ajouté pendant la réponse ne change pas de destination.
                            s.managed_drafts.probes.remove(&slot);
                            Some(Intent { pending: None, ..intent })
                        }
                    }
                };
                if let Err(e) = s.remember_copy(slot, next, cx) { Self::fail(cx, e); }
            });
        }))
    }

    pub(super) fn destination_current(&self, destination: &Destination, task: &str, repo: &str, cx: &mut App) -> bool {
        let slot = destination.slot;
        self.managed_copy_current(cx) && self.epoch == destination.epoch && self.rt.generation == destination.generation
            && self.managed_drafts.intents.get(&slot) == Some(&destination.intent)
            && destination.intent.pending.as_deref() == Some(task) && self.same_project(slot, &destination.intent)
            && self.draft_project(slot).is_some_and(|p| p == repo)
            && self.managed_drafts.probes.get(&slot).is_some_and(|probe| {
                probe.result.as_ref().and_then(|r| r.as_ref().ok()) == Some(&destination.guard)
            })
    }
}
