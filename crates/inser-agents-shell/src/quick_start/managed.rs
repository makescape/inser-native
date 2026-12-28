//! L’emplacement ponctuel d’une session Bash est indépendant du nom de branche /wt.
use super::*;

#[derive(Clone, PartialEq, Eq)]
pub(super) struct CopyAction {
    profile: String,
    project: Option<String>,
    epoch: u64,
    selection: Option<ManagedChoice>,
}

#[cfg(test)]
#[gpui_kit::test]
fn dev_ins_267_aucun_choix_de_copie_avant_la_relecture_du_brouillon(cx: &mut gpui_kit::TestAppContext) {
    use inser_agents::compose::drafts::Draft;

    let project = tempfile::tempdir().unwrap();
    let quick = super::roots_tests::folder_picker(cx, project.path().to_str().unwrap());
    quick.update(cx, |q, cx| {
        assert!(q.copy_compatible(cx));
        q.drafts.update(cx, |d, cx| {
            d.set_draft(q.slot.key(), Draft::text("à vérifier"), cx);
            d.set_folder_review(q.slot.key(), true, cx);
            d.reset(cx);
            d.load(cx);
        });
        assert!(!q.copy_compatible(cx));
        q.keep_primary_only(cx);
        assert!(q.copy_compatible(cx));
    });
}

impl CopyAction {
    pub(super) fn labels(&self) -> (&'static str, &'static str) {
        match self.selection {
            None => (
                tr("Use a session copy", "Utiliser une copie de session"),
                tr("Start from the latest commit", "Partir du dernier commit"),
            ),
            Some(ManagedChoice::Uncertain) => (
                tr("I checked the sessions", "J’ai vérifié les sessions"),
                tr("Clear my choice without sending", "Retirer mon choix sans envoyer"),
            ),
            Some(_) => (
                tr("Cancel session copy", "Annuler la copie de session"),
                tr("Keep the draft", "Garder le brouillon"),
            ),
        }
    }
}

impl QuickStart {
    fn copy_compatible(&self, cx: &mut App) -> bool {
        !self.has_folder_selection(cx) && self.comparison.is_none() && !self.correcting(cx) && !self.goal_mode(cx)
            && self.send_when_read.is_none() && self.store.read(cx).staged_worktree(self.slot).is_none()
    }

    pub(super) fn copy_action(&self, cx: &mut App) -> Option<CopyAction> {
        if self.busy { return None; }
        let selection = self.store.read(cx).managed_choice(self.slot);
        if selection.is_none() && (!self.copy_compatible(cx) || !self.store.read(cx).can_choose_managed_copy(self.slot)) {
            return None;
        }
        let store = self.store.read(cx);
        Some(CopyAction {
            profile: store.draft_profile(), project: store.draft_project(self.slot).cloned(), epoch: store.epoch, selection,
        })
    }

    pub(super) fn apply_copy_action(&mut self, shown: &CopyAction, window: &mut Window, cx: &mut Context<Self>) {
        if self.copy_action(cx).as_ref() != Some(shown) { return; }
        self.intent = self.intent.wrapping_add(1);
        let slot = self.slot;
        let result = self.store.update(cx, |s, cx| {
            if shown.selection.is_some() {
                s.cancel_managed_copy(slot, cx)
            } else {
                s.choose_managed_copy(slot, cx)
            }
        });
        self.refusal = result.err().map(|message| (message, false));
        self.focus(window, cx);
        cx.notify();
    }

    pub(super) fn copy_line(&self, cx: &mut App) -> Option<Announce> {
        let selection = self.store.read(cx).managed_choice(self.slot)?;
        let blocked = |text| Announce { text, tone: AnnounceTone::Error, ready: false };
        if !self.copy_compatible(cx) {
            return Some(blocked(tr(
                "Cancel the session copy in the project menu before changing the destination.",
                "Annule la copie de session dans le menu du projet avant de changer de destination.",
            ).into()));
        }
        Some(match selection {
            ManagedChoice::Ready(head) => {
                let revision = head.chars().take(8).collect::<String>();
                Announce {
                    text: tr_format!(
                        "Sending creates a copy at {revision}. Uncommitted changes stay in the project.",
                        "L’envoi crée une copie au commit {revision}. Les changements non commités restent dans le projet."
                    ),
                    tone: AnnounceTone::Muted, ready: true,
                }
            }
            ManagedChoice::Checking => Announce {
                text: if self.busy {
                    tr("Starting in a session copy…", "Démarrage dans une copie de session…")
                } else {
                    tr("Checking the project for a session copy…", "Vérification du projet pour la copie de session…")
                }.into(),
                tone: AnnounceTone::Muted, ready: false,
            },
            ManagedChoice::Blocked(reason) => blocked(reason),
            ManagedChoice::Uncertain => blocked(tr(
                "A session may have started. Check the session list, then clear your choice in the project menu.",
                "Une session a pu démarrer. Vérifie la liste des sessions, puis retire ton choix dans le menu du projet.",
            ).into()),
        })
    }

    pub(super) fn launch_copy(&mut self, task: NewTask, files: Vec<DraftFile>, cx: &mut Context<Self>) {
        let slot = self.slot;
        let draft = inser_agents::compose::drafts::Draft { text: self.text(cx), files };
        match self.store.update(cx, |s, cx| s.start_in_managed_copy(task, slot, draft, cx)) {
            Err(error) => {
                self.busy = false;
                self.refusal = Some((error, false));
            }
            Ok(start) => {
                self.refusal = None;
                cx.spawn(async move |this, cx| {
                    start.await;
                    let _ = this.update(cx, |this, cx| {
                        this.busy = false;
                        cx.notify();
                    });
                }).detach();
            }
        }
        cx.notify();
    }
}
