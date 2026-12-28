//! Sessions à droits par dossier : ce que l'hôte a retenu et l'annulation d'un dossier. L'hôte
//! reste seul juge des droits ; rien ici n'en déduit un d'un titre ou d'un chemin ressemblant.

use std::collections::BTreeMap;

use inser_core::i18n::tr;
use inser_core::tr_format;

use super::*;
use crate::derive::{repo_name, shown_project};
use crate::harness::{RootChanges, RootRestoreCall, RootRestoreRefusal, RootRestoreResult, SessionRoot};

pub fn unavailable() -> &'static str {
    tr(
        "This host doesn’t keep rights folder by folder. Nothing was sent.",
        "Cet hôte ne garde pas les droits dossier par dossier. Rien n’a été envoyé.",
    )
}

/// Ce qu'une annulation a donné, montré à côté du dossier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FolderNotice {
    Done(String),
    Refused(String),
}

/// Une demande d'annulation : sa clé reste la même tant que son issue n'est pas connue.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Asked {
    seq: i64,
    key: String,
}

#[derive(Default)]
pub struct Folders {
    /// Dossiers retenus au départ, avant la première lecture des changements.
    started: BTreeMap<String, Vec<SessionRoot>>,
    asked: BTreeMap<(String, String), Asked>,
    running: std::collections::BTreeSet<(String, String)>,
    notices: BTreeMap<(String, String), FolderNotice>,
}

impl AgentsStore {
    /// La session a des droits par dossier : l'hôte l'a dit au départ, ou ses changements le disent.
    pub fn is_rooted(&self, task_id: &str) -> bool {
        self.folders.started.contains_key(task_id) || self.root_changes(task_id).is_some()
    }

    /// Les dossiers supplémentaires et ce que la tâche y a fait, à la dernière lecture.
    pub fn root_changes(&self, task_id: &str) -> Option<&[RootChanges]> {
        self.changes.get(task_id)?.data()?.roots.as_deref()
    }

    pub(super) fn rooted_started(&mut self, task_id: &str, roots: Vec<SessionRoot>, kept: bool, cx: &mut Context<Self>) {
        self.folders.started.insert(task_id.to_owned(), roots);
        if !kept {
            Self::fail(cx, tr(
                "The host didn’t keep the folders you confirmed. Check the session before you answer its requests.",
                "L’hôte n’a pas retenu les dossiers confirmés. Vérifie la session avant de répondre à ses demandes.",
            ));
        }
        self.changed(cx);
    }

    pub fn folder_notice(&self, task_id: &str, root_id: &str) -> Option<&FolderNotice> {
        self.folders.notices.get(&(task_id.to_owned(), root_id.to_owned()))
    }

    pub fn restoring_folder(&self, task_id: &str, root_id: &str) -> bool {
        self.folders.running.contains(&(task_id.to_owned(), root_id.to_owned()))
    }

    /// Pourquoi ce dossier ne peut pas être annulé maintenant ; `None` : il peut l'être.
    pub fn restore_folder_refusal(&self, task_id: &str, lane: &RootChanges) -> Option<&'static str> {
        use crate::harness::FolderPresence::*;
        // Bash ne donne aucun inventaire : il sert l'annulation avec les droits par dossier.
        let offered = if self.is_bash() { self.rooted_starts } else { self.settings_method_offered(crate::harness::RESTORE_METHOD) };
        if !self.session_connected(task_id) || self.read_only_service().is_some() || !offered {
            return Some(tr("Reconnect to the host first.", "Reconnecte-toi d’abord à l’hôte."));
        }
        if self.tasks.get(task_id).is_some_and(|t| matches!(t.state, TaskState::Running | TaskState::Starting)) {
            return Some(tr("Wait for the end of the turn.", "Attends la fin du tour."));
        }
        match lane.root.state {
            Present => {}
            Missing => return Some(tr("Folder not found.", "Dossier introuvable.")),
            Replaced => return Some(tr("Another folder is at this path.", "Un autre dossier occupe ce chemin.")),
        }
        if !lane.drifted.is_empty() {
            return Some(tr("Files changed since. Nothing would be undone.", "Des fichiers ont changé depuis. Rien ne serait annulé."));
        }
        (lane.files.is_empty() && !lane.restoring).then(|| tr("Nothing to undo in this folder.", "Rien à annuler dans ce dossier."))
    }

    /// Le nom d'un dossier supplémentaire de la session, à la dernière lecture.
    pub fn extra_folder_name(&self, task_id: &str, root_id: &str) -> Option<String> {
        let lane = self.root_changes(task_id)?.iter().find(|l| l.root.root_id == root_id)?;
        Some(shown_project(&repo_name(&lane.root.path)))
    }

    /// Le dossier supplémentaire que « Publier » peut lire, ou pourquoi il ne se publie pas. Un
    /// chemin ne suffit pas : l'hôte dit si c'est encore le dossier de la session.
    pub fn folder_to_publish(&self, task_id: &str, root_id: &str) -> Result<&RootChanges, String> {
        use crate::harness::FolderPresence::*;
        if !self.delivery_offered(task_id) || self.read_only_service().is_some() {
            return Err(tr("Reconnect to the host first.", "Reconnecte-toi d’abord à l’hôte.").into());
        }
        let lane = self.root_changes(task_id).and_then(|lanes| lanes.iter().find(|l| l.root.root_id == root_id && !l.root.primary));
        let Some(lane) = lane else {
            return Err(tr("This session has no such folder. Reload the changes.", "Cette session n’a pas ce dossier. Recharge les changements.").into());
        };
        match lane.root.state {
            Present if lane.restoring => Err(tr("Finish undoing the changes in this folder first.", "Termine d’abord l’annulation dans ce dossier.").into()),
            Present => Ok(lane),
            Missing => Err(tr("Folder not found.", "Dossier introuvable.").into()),
            Replaced => Err(tr("Another folder is at this path.", "Un autre dossier occupe ce chemin.").into()),
        }
    }

    /// Annule tout ce que la tâche a fait dans un dossier. Une réponse perdue garde la clé : la
    /// même demande relit son reçu au lieu d'annuler deux fois.
    pub fn restore_folder(&mut self, task_id: &str, lane: &RootChanges, cx: &mut Context<Self>) -> Task<()> {
        let at = (task_id.to_owned(), lane.root.root_id.clone());
        let shown = self.root_changes(task_id).and_then(|lanes| lanes.iter().find(|l| l.root.root_id == at.1));
        if shown != Some(lane) || self.restore_folder_refusal(task_id, lane).is_some() || !self.folders.running.insert(at.clone()) {
            return Task::ready(());
        }
        let asked = match self.folders.asked.get(&at) {
            Some(asked) if asked.seq == lane.seq || lane.restoring => asked.clone(),
            _ => Asked { seq: lane.seq, key: format!("folder:{task_id}:{}:{}", at.1, lane.seq) },
        };
        self.folders.asked.insert(at.clone(), asked.clone());
        self.folders.notices.remove(&at);
        self.changed(cx);
        let generation = self.rt.generation;
        let name = shown_project(&repo_name(&lane.root.path));
        let call = RootRestoreCall { task_id: at.0.clone(), root_id: at.1.clone(), expected_seq: asked.seq, idempotency_key: asked.key };
        let request = Self::client(cx).restore_root(call);
        cx.spawn(async move |this, cx| {
            let result = request.await;
            let _ = this.update(cx, |s, cx| {
                s.folders.running.remove(&at);
                if s.rt.generation != generation {
                    s.changed(cx);
                    return;
                }
                let notice = match result {
                    Ok(RootRestoreResult::Restored { files, .. }) => {
                        s.folders.asked.remove(&at);
                        let count = files.len();
                        FolderNotice::Done(if count == 1 {
                            tr_format!("1 file undone in {name}.", "1 fichier annulé dans {name}.")
                        } else {
                            tr_format!("{count} files undone in {name}.", "{count} fichiers annulés dans {name}.")
                        })
                    }
                    Ok(RootRestoreResult::Refused { code, paths, .. }) => {
                        s.folders.asked.remove(&at);
                        FolderNotice::Refused(refusal_text(code, &name, &paths))
                    }
                    // Peut-être faite : la clé reste, la relecture dira ce qu'il en est.
                    Err(error) => FolderNotice::Refused(tr_format!(
                        "Undo unconfirmed in {name}. Try again to read its result. {error}",
                        "Annulation non confirmée dans {name}. Réessaie pour lire son résultat. {error}"
                    )),
                };
                s.folders.notices.insert(at.clone(), notice);
                s.load_changes(&at.0, cx).detach();
                s.changed(cx);
            });
        })
    }
}

fn refusal_text(code: RootRestoreRefusal, name: &str, paths: &[String]) -> String {
    let files = paths.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
    match code {
        RootRestoreRefusal::Drifted => tr_format!(
            "Nothing undone in {name}: changed since the agent wrote them: {files}.",
            "Rien d’annulé dans {name} : modifiés depuis l’écriture de l’agent : {files}."
        ),
        RootRestoreRefusal::Changed => tr_format!(
            "Nothing undone in {name}: the agent wrote there since. Review the changes again.",
            "Rien d’annulé dans {name} : l’agent y a écrit depuis. Relis les changements."
        ),
        RootRestoreRefusal::Missing => tr_format!("Nothing undone: {name} was not found.", "Rien d’annulé : {name} est introuvable."),
        RootRestoreRefusal::Replaced => tr_format!(
            "Nothing undone: another folder is at the path of {name}.",
            "Rien d’annulé : un autre dossier occupe le chemin de {name}."
        ),
        RootRestoreRefusal::Nothing => tr_format!("Nothing to undo in {name}.", "Rien à annuler dans {name}."),
        RootRestoreRefusal::Unreadable => tr_format!(
            "Nothing undone in {name}: an earlier version can no longer be read ({files}).",
            "Rien d’annulé dans {name} : une version précédente n’est plus lisible ({files})."
        ),
        RootRestoreRefusal::UnknownRoot => tr_format!("{name} isn’t a folder of this session.", "{name} n’est pas un dossier de cette session."),
    }
}
