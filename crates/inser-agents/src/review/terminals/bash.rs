//! Un seul geste ouvre le terminal de l’utilisateur. Le dossier n’est jamais déduit
//! d’une préférence de placement, d’un texte de journal tronqué ou du projet seul.

use super::*;
use crate::harness::HarnessClient;
use crate::review::folder::{local_bash_host, local_folder_path, verified_bash_folder};

/// Destination affichée par la tuile. N’existe que dans la mémoire de cette connexion.
#[derive(Clone)]
pub struct LocalTerminal {
    pub(super) task_id: String,
    repo: String,
    client: HarnessClient,
    profile: String,
    generation: u64,
    epoch: u64,
}

impl LocalTerminal {
    pub fn bash(cx: &App) -> bool {
        AgentsStore::try_global(cx).is_some_and(|s| s.read(cx).is_bash())
    }

    pub fn label() -> &'static str {
        tr("Local terminal", "Terminal local")
    }

    pub(crate) fn offered(s: &AgentsStore, cx: &App) -> bool {
        local_bash_host(s, cx).is_some()
    }

    pub fn for_task(task: &str, cx: &App) -> Option<Self> {
        let store = AgentsStore::try_global(cx)?;
        let s = store.read(cx);
        let client = local_bash_host(s, cx)?;
        let task_view = s.tasks.get(task)?;
        if task_view.task_id != task || !local_folder_path(&task_view.repo)
            || !s.can_move_session(task) || s.released_copy(task).is_some()
        {
            return None;
        }
        Some(Self {
            task_id: task.to_owned(),
            repo: task_view.repo.clone(),
            client,
            profile: s.draft_profile(),
            generation: s.connection_generation(),
            epoch: s.epoch,
        })
    }

    pub(super) fn current(&self, cx: &App) -> bool {
        Self::for_task(&self.task_id, cx).is_some_and(|now| {
            self.epoch == now.epoch && self.generation == now.generation && self.profile == now.profile
                && self.repo == now.repo && self.client.same(&now.client)
        })
    }

    pub(super) fn visible(&self, cx: &App) -> bool {
        Self::task_visible(&self.task_id, cx)
    }

    pub(super) fn task_visible(task: &str, cx: &App) -> bool {
        AgentsStore::try_global(cx).is_some_and(|s| {
            let s = s.read(cx);
            s.is_detached(task) || (s.view == crate::store::View::Sessions && s.context_open
                && s.shown_panes().get(s.active_pane()).is_some_and(|active| active == task))
        })
    }

    pub(super) fn selected(&self, id: u64, cx: &mut App) -> bool {
        if !self.visible(cx) {
            return false;
        }
        let set = ReviewTabs::global(cx).read(cx).tabs(&self.task_id);
        crate::review::tabs::active_tab(&set) == &ReviewTab::Terminal { id }
    }

    /// Appelé seulement par la tuile, jamais par la restauration ou un script.
    pub fn open(&self, cx: &mut App) {
        if !self.current(cx) || !self.visible(cx) {
            return;
        }
        let terminals = TaskTerminals::global(cx);
        let id = ReviewTabs::global(cx).update(cx, |tabs, cx| tabs.open_terminal(&self.task_id, cx));
        terminals.update(cx, |t, _| t.local.insert(id, self.clone()));
    }

    pub(super) async fn folder(self) -> Result<(String, Option<String>), String> {
        let refused = || tr(
            "Cannot verify the original Bash session folder. Reopen this session or start a new one.",
            "Le dossier d’origine de la session Bash n’a pas pu être vérifié. Rouvre la session ou crée une nouvelle session.",
        ).to_string();
        let reply = verified_bash_folder(&self.client, &self.task_id, &self.repo).await.ok_or_else(refused)?;
        Ok((reply.folder, Some(reply.identity)))
    }
}

#[cfg(test)]
mod tests;
