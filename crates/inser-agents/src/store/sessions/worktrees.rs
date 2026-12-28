//! `/wt` : le dossier dont la fenêtre des worktrees est ouverte, le worktree annoncé par un
//! brouillon, et les sessions qui travaillent dans un même dossier. Une session travaille dans le
//! dossier de son projet ; un worktree est un autre dossier du même dépôt, choisi exprès.

use gpui_kit::Context;
use inser_core::git::worktrees::same_folder;

use super::super::*;
use crate::catalog::{folder_key, under};
use crate::derive::{is_loose, norm};

/// Ce qu'ouvre `/wt`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreesTarget {
    /// Le dossier d'où part la demande, dans n'importe quelle copie du dépôt.
    pub folder: String,
    /// Le brouillon qui changera de dossier ; `None` : une session, qui ouvrira un brouillon.
    pub slot: Option<DraftSlot>,
}

impl AgentsStore {
    /// Git crée les worktrees sur cette machine : pas pour les dossiers d'un hôte distant.
    pub fn worktrees_offered(&self, folder: Option<&str>) -> bool {
        folder.is_some_and(|f| !f.trim().is_empty()) && !self.bash_paths_remote()
    }

    pub fn open_worktrees(&mut self, folder: String, slot: Option<DraftSlot>, cx: &mut Context<Self>) {
        if self.worktrees_offered(Some(&folder)) {
            self.worktrees = Some(WorktreesTarget { folder, slot });
            self.changed(cx);
        }
    }

    pub fn close_worktrees(&mut self, cx: &mut Context<Self>) {
        if self.worktrees.take().is_some() {
            self.changed(cx);
        }
    }

    /// Le nom du worktree que l'envoi de ce brouillon créera, dans le dépôt de son projet.
    /// Annoncé pour un dossier, il ne vaut que pour lui : tout autre projet du brouillon l'écarte.
    pub fn staged_worktree(&self, slot: DraftSlot) -> Option<&String> {
        let project = folder_key(self.draft_project(slot)?);
        self.staged_worktrees.get(&slot).filter(|(from, _)| *from == project).map(|(_, name)| name)
    }

    pub fn stage_worktree(&mut self, slot: DraftSlot, name: Option<String>, cx: &mut Context<Self>) {
        match name.zip(self.draft_project(slot).map(|p| folder_key(p))) {
            Some((name, from)) => self.staged_worktrees.insert(slot, (from, name)),
            None => self.staged_worktrees.remove(&slot),
        };
        self.changed(cx);
    }

    /// Le choix fait dans la fenêtre : ce brouillon change de dossier, une session en ouvre un.
    /// `new` : le worktree à créer à l'envoi, depuis `folder`.
    pub fn work_in(&mut self, folder: String, new: Option<String>, cx: &mut Context<Self>) {
        let Some(target) = self.worktrees.take() else { return };
        let slot = match target.slot {
            Some(slot) => {
                self.set_draft_project(slot, Some(folder), cx);
                slot
            }
            // Un brouillon déjà écrit garde son texte et son projet.
            None => {
                let Some(slot) = self.free_draft(cx) else { return self.changed(cx) };
                self.show_draft(slot, Some(folder), cx);
                slot
            }
        };
        self.stage_worktree(slot, new, cx);
    }

    /// Le brouillon est dans `project`, ou dans le même dossier d'un de ses worktrees.
    pub fn draft_in(&self, slot: DraftSlot, project: &str) -> bool {
        self.draft_project(slot).is_some_and(|p| same_folder(p, project))
    }

    /// Le worktree `gone` n'existe plus : ses brouillons reviennent dans le projet.
    pub fn leave_worktree(&mut self, gone: &str, root: &str, cx: &mut Context<Self>) {
        for slot in DraftSlot::ALL {
            if let Some(home) = self.draft_project(slot).and_then(|p| home_of(p, gone, root)) {
                self.set_draft_project(slot, Some(home), cx);
            }
        }
    }

    /// Une session qui écrit en ce moment dans `folder` même : deux agents y mêleraient leurs
    /// changements. Celles que le Kernel isole dans sa propre copie ne gênent pas.
    pub fn working_in(&self, folder: &str) -> Option<&TaskView> {
        let key = folder_key(folder);
        self.tasks.values().find(|t| {
            matches!(t.state, TaskState::Starting | TaskState::Running)
                && !is_loose(&t.task_id, &t.repo)
                && folder_key(&t.repo) == key
                && self.meta.get(&t.task_id).and_then(|m| m.placement) != Some(Placement::Worktree)
        })
    }

    /// La session travaille dans la copie que le Kernel a faite pour elle, à côté du projet
    /// (`<projet>.worktrees/kernel-<tâche>`) : `task.created` la dit sur place (`inPlace`), et ce que
    /// fait un worktree à travers le projet (appliquer, publier, travailleurs) ne lui est pas offert.
    /// Seuls sa libération et sa suppression la traitent en copie gérée.
    pub fn works_in_copy(&self, id: &str) -> bool {
        self.tasks.get(id).is_some_and(|t| crate::review::folder::own_kernel_copy(id, &t.repo))
    }

    /// Les copies qui ne sont pas gérées par la commande Git locale.
    pub fn session_copy(&self, name: &str) -> bool {
        inser_core::git::worktrees::kernel_copy_name(name) || self.bash_session_copy(name)
            || name.strip_prefix("kernel-").is_some_and(|id| self.works_in_copy(id))
    }

    /// Le profil courant ne peut pas établir qu'un autre profil a abandonné cette copie.
    pub fn bash_session_copy(&self, name: &str) -> bool {
        inser_core::git::worktrees::bash_copy_name(name)
    }

    /// Les sessions dont le dossier est `path` ou l'un de ses sous-dossiers, archivées comprises.
    pub fn sessions_under(&self, path: &str) -> Vec<&TaskView> {
        self.tasks.values().filter(|t| under(&t.repo, path)).collect()
    }
}

/// Où revient `folder` quand le worktree `gone` part : le même sous-dossier de la copie principale
/// `root` s'il y est, sinon sa racine. `None` : `folder` est ailleurs.
pub fn home_of(folder: &str, gone: &str, root: &str) -> Option<String> {
    if !under(folder, gone) {
        return None;
    }
    let (folder, gone) = (norm(folder), norm(gone));
    let same = format!("{}{}", norm(root), folder.get(gone.len()..).unwrap_or_default());
    Some(if same != norm(root) && std::path::Path::new(&same).is_dir() { same } else { root.into() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{AppContext as _, TestAppContext};
    use serde_json::json;

    fn task(id: &str, repo: &str, state: &str) -> TaskView {
        serde_json::from_value(json!({"taskId": id, "repo": repo, "engine": "codex", "state": state})).unwrap()
    }

    /// La session qui suit celle d'une copie faite par le harness part du projet ; celle d'un worktree de
    /// `/wt` y reste.
    #[gpui_kit::test]
    fn la_session_suivante_repart_du_projet_d_une_copie(cx: &mut TestAppContext) {
        cx.update(|cx| crate::compose::storage::set_local_store(cx, crate::compose::storage::LocalStore::memory()));
        let store = cx.new(|_| AgentsStore::empty());
        store.update(cx, |s, cx| {
            let id = "desk-1798224300000-169797603a7c";
            s.tasks.insert(id.into(), task(id, &format!("/dev/app.worktrees/kernel-{id}"), "idle"));
            s.tasks.insert("b".into(), task("b", "/dev/app.worktrees/essai", "idle"));
            s.new_session_for_task(id, cx);
            assert_eq!(s.draft_repo.as_deref(), Some("/dev/app"));
            s.new_session_for_task("b", cx);
            assert_eq!(s.draft_repo.as_deref(), Some("/dev/app.worktrees/essai"));
            let slot = DraftSlot::ALL[1];
            s.set_draft_project(slot, Some(format!("/dev/app.worktrees/kernel-{id}/web")), cx);
            assert_eq!(s.draft_project(slot).map(String::as_str), Some("/dev/app/web"));
        });
    }

    #[gpui_kit::test]
    fn le_worktree_annonce_suit_le_projet_du_brouillon(cx: &mut TestAppContext) {
        let store = cx.new(|_| AgentsStore::empty());
        store.update(cx, |s, cx| {
            let slot = DraftSlot::Primary;
            s.new_session(Some("/dev/app".into()), cx);
            s.open_worktrees("/dev/app".into(), Some(slot), cx);
            s.work_in("/dev/app".into(), Some("essai".into()), cx);
            assert_eq!((s.staged_worktree(slot).map(String::as_str), s.worktrees.is_none()), (Some("essai"), true));
            // Le même projet garde l'annonce ; un autre l'oublie.
            s.set_draft_project(slot, Some("/dev/app".into()), cx);
            assert!(s.staged_worktree(slot).is_some());
            s.set_draft_project(slot, Some("/dev/autre".into()), cx);
            assert_eq!(s.staged_worktree(slot), None);
            // Quel que soit le chemin du changement, l'annonce ne passe pas à l'autre projet.
            s.set_draft_project(slot, Some("/dev/app".into()), cx);
            s.stage_worktree(slot, Some("essai".into()), cx);
            s.new_session(Some("/dev/autre".into()), cx);
            assert_eq!(s.staged_worktree(slot), None);
            // Sans fenêtre ouverte, un choix tardif ne change rien.
            s.work_in("/dev/app".into(), None, cx);
            assert_eq!(s.draft_project(slot).map(String::as_str), Some("/dev/autre"));
            // Sans projet, rien à proposer.
            assert!(!s.worktrees_offered(None) && !s.worktrees_offered(Some(" ")));
        });
    }

    #[gpui_kit::test]
    fn un_worktree_supprime_rend_ses_brouillons_au_projet(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("app/web")).unwrap();
        let at = |rest: &str| format!("{}/{rest}", dir.path().display());
        let store = cx.new(|_| AgentsStore::empty());
        store.update(cx, |s, cx| {
            // Chacun retrouve son propre sous-dossier, ou la racine s'il n'y est pas.
            let [web, api, other] = DraftSlot::ALL.into_iter().take(3).collect::<Vec<_>>()[..] else { panic!() };
            s.set_draft_project(web, Some(at("app.worktrees/essai/web")), cx);
            s.set_draft_project(api, Some(at("app.worktrees/essai/api")), cx);
            s.set_draft_project(other, Some(at("app.worktrees/essai-2")), cx);
            s.leave_worktree(&at("app.worktrees/essai"), &at("app"), cx);
            let project = |slot| s.draft_project(slot).cloned();
            assert_eq!((project(web), project(api), project(other)), (Some(at("app/web")), Some(at("app")), Some(at("app.worktrees/essai-2"))));
        });
    }

    #[gpui_kit::test]
    fn qui_travaille_dans_un_dossier(cx: &mut TestAppContext) {
        let store = cx.new(|_| AgentsStore::empty());
        store.update(cx, |s, _| {
            for t in [
                task("a", "/dev/app", "idle"),
                task("b", "/dev/app.worktrees/essai/web", "running"),
                task("c", "/dev/app.worktrees/essai-2", "idle"),
            ] {
                s.tasks.insert(t.task_id.clone(), t);
            }
            assert!(s.working_in("/dev/app").is_none());
            assert_eq!(s.working_in("/dev/app.worktrees/essai/web/").map(|t| t.task_id.as_str()), Some("b"));
            let under: Vec<_> = s.sessions_under("/dev/app.worktrees/essai").iter().map(|t| t.task_id.as_str()).collect();
            assert_eq!(under, ["b"], "essai-2 est un autre dossier");
            // Le Kernel isole celle-ci dans sa propre copie.
            s.tasks.get_mut("a").unwrap().state = TaskState::Running;
            s.meta.entry("a".into()).or_default().placement = Some(Placement::Worktree);
            assert!(s.working_in("/dev/app").is_none());
            s.meta.get_mut("a").unwrap().placement = Some(Placement::Folder);
            assert!(s.working_in("/dev/app").is_some());
        });
    }

    #[gpui_kit::test]
    fn dev_ins_243_les_copies_kernel_restent_reservees_sans_session_connue(cx: &mut TestAppContext) {
        let store = cx.new(|_| AgentsStore::empty());
        store.update(cx, |s, _| {
            for name in ["kernel-desk-1798224300000-169797603a7c", "KERNEL-Desk-CLI-abc", "kernel-desk-a_1", &format!("kernel-desk-{}", "x".repeat(75))] {
                assert!(s.session_copy(name), "{name}");
            }
            for name in ["kernel-doc", "kernel-desk-ab", "kernel-desk-abc.txt", "kernel-desk-é", &format!("kernel-desk-{}", "x".repeat(76))] {
                assert!(!s.session_copy(name), "{name}");
            }
        });
    }

    #[gpui_kit::test]
    fn dev_ins_214_copies_des_travailleurs_et_noms_utilisateur(cx: &mut TestAppContext) {
        let store = cx.new(|_| AgentsStore::empty());
        let dir = tempfile::tempdir().unwrap();
        let id = "0f3c1a52-7c1e-4d5b-9a8e-2b6f0c9d1e34";
        let first = format!("bash-{id}-1");
        let second = format!("bash-{id}-22");
        store.update(cx, |s, _| {
            assert!(s.session_copy(&first) && s.session_copy(&second), "sans lien, aucun retrait");
            for name in ["bash-outils-1", "bash--------------------------------------1", &format!("bash-{id}-0"),
                &format!("bash-{id}-01"), &format!("bash-{id}-22-suite"), &format!("bash-{id}-18446744073709551616")]
            {
                assert!(!s.session_copy(name), "{name}");
            }
            s.bash = true;
            s.connected = true;
            s.link = HarnessLink::Ready;
            s.harness_launch = Some(crate::harness::core::Launched {
                kind: crate::harness::core::HarnessKind::Bash, version: None, bash: true, notice: None,
            });
            let status = serde_json::from_value(json!({"available":true, "dataDir":dir.path()})).unwrap();
            s.learn_steering_profile(Some(&status));
            let main = format!("bash-{id}");
            std::fs::create_dir(dir.path().join(id)).unwrap();
            assert!(s.session_copy(&main) && s.session_copy(&first) && s.session_copy(&second));
            std::fs::remove_dir(dir.path().join(id)).unwrap();
            assert!(s.session_copy(&main), "l’absence dans ce profil ne prouve pas l’abandon d’une autre session");
            assert!(s.session_copy(&main.to_uppercase()), "même dossier sur un volume insensible à la casse");
            assert!(s.session_copy(&first) && s.session_copy(&second), "la gestion des reçus revient au harness");
            s.connected = false;
            assert!(s.session_copy(&second), "lien perdu");
        });
    }

    #[gpui_kit::test]
    fn une_copie_de_bash_reste_a_sa_session(cx: &mut TestAppContext) {
        let store = cx.new(|_| AgentsStore::empty());
        store.update(cx, |s, _| {
            assert!(!s.bash_session_copy("essai") && !s.bash_session_copy("bash-essai"));
            // Sans le daemon Bash pour le dire, on n'y touche pas.
            assert!(s.bash_session_copy("bash-0f3c1a52-7c1e-4d5b-9a8e-2b6f0c9d1e34"));
        });
    }
}
