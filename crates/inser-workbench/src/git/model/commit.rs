//! Le message appartient au dépôt, identifié par la machine et la racine. Le texte en
//! cours reste modifiable pendant les hooks. Seule la version soumise peut être effacée.

use super::{Arc, CommitSnapshot, Context, FileKey, GitModel, GitOutput, GitPhase, Output, RepoTarget, git_call, tr};
use inser_core::tr_format;

const COMMIT: &str = "Commit";

#[derive(Clone, PartialEq, Eq)]
pub(in crate::git) struct Submission {
    target: RepoTarget,
    snapshot: Arc<CommitSnapshot>,
    message: String,
}

impl Output {
    pub(super) fn from_git(name: &str, result: Result<GitOutput, String>) -> Self {
        let (ok, text) = match result {
            Ok(out) if !out.text.is_empty() => (out.ok, out.text),
            Ok(out) if out.ok => (true, tr("Done.", "Terminé.").into()),
            Ok(_) => (false, tr("Failed.", "Échec.").into()),
            Err(error) => (false, error),
        };
        Self { title: name.into(), ok, text }
    }
}

impl GitModel {
    pub(super) fn switch_repo(&mut self, next: Option<FileKey>) {
        if self.repo == next {
            return;
        }
        let text = std::mem::take(&mut self.commit_message);
        let feedback = self.output.take().filter(|o| o.title == COMMIT);
        if let Some(key) = self.repo.take() {
            if !text.is_empty() {
                self.drafts.insert(key.clone(), text);
            }
            if let Some(output) = feedback {
                self.commit_results.insert(key, output);
            }
        }
        if let Some(key) = &next {
            self.commit_message = self.drafts.remove(key).unwrap_or_default();
            self.output = self.commit_results.remove(key);
        }
        self.repo = next;
        self.publish = None;
    }

    pub(super) fn edit_draft(&mut self, text: String) -> bool {
        if self.commit_message == text || self.repo.is_none() {
            return false;
        }
        if let Some((key, edited)) = &mut self.submitted
            && Some(&*key) == self.repo.as_ref()
        {
            *edited = true;
        }
        if self.output.as_ref().is_some_and(|o| o.ok && o.title == COMMIT) {
            self.output = None;
        }
        self.commit_message = text;
        true
    }

    pub(crate) fn can_edit_index(&self) -> bool {
        !self.committing_here() && self.repo.as_ref().is_some_and(|key| !self.index_writes.contains(key))
    }

    pub(super) fn start_index_write(&mut self, key: &FileKey) -> bool {
        if !self.can_edit_index() || self.repo.as_ref() != Some(key) {
            return false;
        }
        self.snapshots.remove(key);
        self.index_writes.insert(key.clone())
    }

    pub(in crate::git) fn committing_here(&self) -> bool {
        self.submitted.as_ref().is_some_and(|(key, _)| Some(key) == self.repo.as_ref())
    }

    /// Une seule règle pour le bouton, la palette et Ctrl+Entrée.
    fn blocked(&self) -> Option<&'static str> {
        if let Some(op) = self.busy.as_deref() {
            return Some(match op {
                COMMIT if self.committing_here() => {
                    tr("You can start the next message.", "Vous pouvez préparer le message suivant.")
                }
                COMMIT => tr("A commit is running in another repository.", "Validation en cours dans un autre dépôt."),
                "Pull" => tr("Pull in progress…", "Récupération en cours…"),
                _ => tr("Push in progress…", "Envoi en cours…"),
            });
        }
        if self.publish.is_some() {
            return Some(tr("Finish or cancel publishing first.", "Terminez ou annulez la publication."));
        }
        if self.discards.pending() {
            return Some(tr("Finish or cancel the discard first.", "Terminez ou annulez l’abandon des modifications."));
        }
        let Some(key) = &self.repo else { return Some(tr("Choose a repository.", "Choisissez un dépôt.")) };
        if self.index_writes.contains(key) {
            return Some(tr("Updating the index…", "Mise à jour de l’index…"));
        }
        if self.inflight.contains(key) || self.phase == GitPhase::Loading {
            return Some(tr("Checking staged changes…", "Vérification de l’index…"));
        }
        if self.phase != GitPhase::Ready || self.errors.contains_key(key) || self.status.is_none() {
            return Some(tr("Refresh Git before committing.", "Actualisez Git avant de valider."));
        }
        if !self.groups.conflicted.is_empty() {
            return Some(tr(
                "Resolve and stage the conflicts first.",
                "Résolvez les conflits puis indexez les fichiers.",
            ));
        }
        if self.status.as_ref().is_some_and(|s| s.branch.head.is_none()) {
            return Some(tr("Switch to a branch before committing.", "Passez sur une branche avant de valider."));
        }
        if self.groups.staged.is_empty() {
            if self.changed_count == 0 {
                return Some(tr("Nothing to commit.", "Rien à valider."));
            }
            return Some(tr("Use + to stage files.", "Indexez des fichiers avec +."));
        }
        if !self.snapshots.contains_key(key) || self.selected_target().is_none_or(|t| t.lease.is_none()) {
            return Some(tr("Cannot verify the index. Refresh Git.", "Index impossible à vérifier. Actualisez Git."));
        }
        if self.commit_message.contains('\0') {
            return Some(tr("Remove the null character from the message.", "Supprimez le caractère nul du message."));
        }
        None
    }

    pub(crate) fn can_write_or_commit(&self) -> bool {
        self.blocked().is_none()
    }

    pub fn can_commit(&self) -> bool {
        self.can_write_or_commit() && !self.commit_message.trim().is_empty()
    }

    pub(in crate::git) fn commit_hint(&self) -> &'static str {
        self.blocked().unwrap_or_else(|| message_hint(&self.commit_message))
    }

    pub(in crate::git) fn submission(&self) -> Option<Submission> {
        if !self.can_commit() {
            return None;
        }
        Some(Submission {
            target: self.selected_target()?,
            snapshot: self.snapshots.get(self.repo.as_ref()?)?.clone(),
            message: self.commit_message.trim().into(),
        })
    }

    pub fn commit(&mut self, cx: &mut Context<Self>) {
        if let Some(request) = self.submission() {
            self.submit(request, cx);
        }
    }

    /// Un clic peut encore viser le bouton de la trame précédente. Ne jamais le rediriger
    /// vers un nouveau dépôt, brouillon ou index, même si le nombre de fichiers est le même.
    pub(in crate::git) fn submit(&mut self, shown: Submission, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        if self.submission().as_ref() != Some(&shown) {
            self.show(
                COMMIT,
                false,
                tr(
                    "The selection changed. Review the repository, staged files and message.",
                    "La sélection a changé. Vérifiez le dépôt, les fichiers indexés et le message.",
                )
                .into(),
            );
            cx.notify();
            return;
        }
        let Some(lease) = shown.target.lease.clone() else { return };
        let key = shown.target.key();
        let root = shown.target.root.clone();
        self.begin_commit(&key);
        cx.notify();
        let fut = git_call(cx, move |c| async move {
            inser_core::commands::git_commit_leased(&c.app, &lease, root.into(), &shown.snapshot, shown.message).await
        });
        cx.spawn(async move |this, cx| {
            let result = fut.await;
            let _ = this.update(cx, |model, cx| {
                model.finish_commit(&key, result);
                model.refresh(Some(key), cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn begin_commit(&mut self, key: &FileKey) {
        self.busy = Some(COMMIT.into());
        self.submitted = Some((key.clone(), false));
        self.snapshots.remove(key);
        self.output = None;
    }

    fn finish_commit(&mut self, key: &FileKey, result: Result<GitOutput, String>) {
        let unchanged = self.submitted.take().is_some_and(|(k, edited)| &k == key && !edited);
        self.busy = None;
        self.snapshots.remove(key);
        let mut outcome = Output::from_git(COMMIT, result);
        let selected = self.repo.as_ref() == Some(key);
        if outcome.ok {
            // Le résumé Git peut contenir des centaines de chemins. Un accusé bref suffit.
            outcome.text.clear();
            if unchanged {
                if selected {
                    self.commit_message.clear();
                } else {
                    self.drafts.remove(key);
                }
            }
        } else if unchanged {
            let details = outcome.text;
            outcome.text = tr_format!("Draft kept.\n{details}", "Brouillon conservé.\n{details}");
        }
        if selected {
            self.output = Some(outcome);
        } else {
            if self.repo.is_none() {
                self.output = Some(outcome.clone());
            }
            self.commit_results.insert(key.clone(), outcome);
        }
    }
}

pub(in crate::git) fn subject_length(message: &str) -> usize {
    message.trim().lines().next().unwrap_or_default().trim().chars().count()
}

fn message_hint(message: &str) -> &'static str {
    let text = message.trim();
    if text.is_empty() {
        tr("Write a subject. Details are optional.", "Ajoutez un titre. La description est facultative.")
    } else if text.lines().nth(1).is_some_and(|s| !s.trim().is_empty()) {
        tr("A blank line can separate the subject and body.", "Une ligne vide peut séparer le titre et la description.")
    } else if subject_length(text) > 72 {
        tr("A shorter subject is easier to scan.", "Un titre plus court facilite la lecture.")
    } else if !text.contains('\n') {
        tr("Add details after a blank line.", "Ajoutez des détails après une ligne vide.")
    } else {
        tr("Only staged changes will be committed.", "Seules les modifications indexées seront validées.")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_core::git::{
        FileStatus, GitStatus,
        porcelain::{BranchInfo, EntryKind, StatusEntry},
    };
    use inser_core::i18n::{Language, with_language};

    fn model(key: &FileKey) -> GitModel {
        let mut m = GitModel::default();
        m.switch_repo(Some(key.clone()));
        m.edit_draft("Sujet\n\n  Détails  \n".into());
        m
    }

    fn result(ok: bool) -> Result<GitOutput, String> {
        Ok(GitOutput { ok, text: if ok { "created" } else { "hook refused" }.into() })
    }

    #[test]
    fn deux_machines_meme_chemin_et_depot_momentanement_indisponible() {
        let local = FileKey::local("/r");
        let remote = FileKey { machine: "ssh:demo".into(), path: local.path.clone() };
        let mut m = model(&local);
        m.switch_repo(Some(remote.clone()));
        assert!(m.commit_message.is_empty());
        m.edit_draft("autre machine".into());
        m.switch_repo(None);
        assert!(m.commit_message.is_empty());
        m.switch_repo(Some(local));
        assert_eq!(m.commit_message, "Sujet\n\n  Détails  \n");
        m.switch_repo(Some(remote));
        assert_eq!(m.commit_message, "autre machine");
    }

    #[test]
    fn un_succes_tardif_ne_vide_que_le_brouillon_soumis() {
        let a = FileKey::local("/a");
        let b = FileKey::local("/b");
        let mut m = model(&a);
        m.begin_commit(&a);
        assert!(!m.can_commit() && !m.can_edit_index() && m.committing_here());
        assert!(!m.start_index_write(&a));
        m.switch_repo(Some(b.clone()));
        m.edit_draft("suite".into());
        assert!(!m.committing_here());
        m.finish_commit(&a, result(true));
        assert_eq!(m.commit_message, "suite");
        assert!(m.output.is_none());
        m.switch_repo(Some(a));
        assert!(m.commit_message.is_empty());
        assert!(m.output.as_ref().unwrap().ok);
        m.edit_draft("nouveau".into());
        assert!(m.output.is_none());
        m.switch_repo(Some(b));
        assert_eq!(m.commit_message, "suite");
    }

    #[test]
    fn le_texte_modifie_pendant_les_hooks_reste_meme_retape_a_identique() {
        let key = FileKey::local("/r");
        for replacement in ["nouveau".to_string(), model(&key).commit_message] {
            let mut m = model(&key);
            m.begin_commit(&key);
            m.edit_draft(String::new());
            m.edit_draft(replacement.clone());
            m.finish_commit(&key, result(true));
            assert_eq!(m.commit_message, replacement);
            assert!(m.busy.is_none());
        }
    }

    #[test]
    fn echec_de_hook_ou_perte_du_lien_est_attache_au_bon_depot() {
        let key = FileKey::local("/r");
        for (outcome, reason) in [(result(false), "hook refused"), (Err("timeout".into()), "timeout")] {
            let mut m = model(&key);
            let draft = m.commit_message.clone();
            m.begin_commit(&key);
            m.switch_repo(Some(FileKey::local("/autre")));
            m.finish_commit(&key, outcome);
            assert!(m.output.is_none() && m.busy.is_none());
            m.switch_repo(Some(key.clone()));
            assert_eq!(m.commit_message, draft);
            let error = m.output.as_ref().unwrap();
            assert!(!error.ok && error.text.contains(reason));
        }
    }

    #[test]
    fn bloquer_pendant_la_lecture_une_modification_de_l_index_ou_un_conflit() {
        let key = FileKey::local("/r");
        let mut m = model(&key);
        m.phase = GitPhase::Ready;
        m.status = Some(GitStatus {
            repo: key.path.clone(),
            branch: BranchInfo { head: Some("main".into()), ..Default::default() },
            entries: vec![],
        });
        m.changed_count = 1;
        assert!(m.commit_hint().contains('+'));
        assert!(m.start_index_write(&key));
        assert!(!m.start_index_write(&key));
        assert!(!m.can_commit() && m.commit_hint().contains("Updating"));
        m.index_writes.clear();
        m.inflight.insert(key.clone());
        assert!(!m.can_commit() && m.commit_hint().contains("Checking"));
        m.inflight.clear();
        m.groups.conflicted.push(FileStatus {
            abs_path: "/r/file".into(),
            entry: StatusEntry {
                kind: EntryKind::Unmerged,
                path: "file".into(),
                orig_path: None,
                index: 'U',
                worktree: 'U',
            },
        });
        assert!(!m.can_write_or_commit() && m.commit_hint().contains("conflicts"));
        m.groups.conflicted.clear();
        m.status.as_mut().unwrap().branch.head = None;
        assert!(!m.can_write_or_commit() && m.commit_hint().contains("branch"));
        m.errors.insert(key, "read failed".into());
        assert!(!m.can_commit() && m.commit_hint().contains("Refresh"));
    }

    #[test]
    fn les_conseils_sont_localises_et_seule_la_premiere_ligne_est_comptee() {
        assert_eq!(subject_length(" \n\tRésumé 🦀\r\n\r\n Description"), 8);
        assert_eq!(subject_length("  \n"), 0);
        assert!(message_hint("title\nmore").contains("blank line"));
        assert!(message_hint(&"é".repeat(80)).contains("shorter"));
        with_language(Language::French, || {
            assert!(message_hint("").contains("titre"));
            assert!(message_hint("titre\ncorps").contains("ligne vide"));
            assert!(message_hint("titre\n\ncorps").contains("indexées"));
        });
    }
}
