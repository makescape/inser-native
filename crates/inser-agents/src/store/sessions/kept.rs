//! Ce que la suppression d'une session laisse sur le disque : une copie de travail dont le contenu
//! n'est nulle part ailleurs. Le harness la nomme dans sa réponse (`keptCopy`, `keptCopies`) ; une
//! seule fenêtre dit où elle est et pourquoi, sous le Kernel comme sous Bash. Bash sait en plus la
//! supprimer (`keptCopiesProtocol: 1`), les copies des sous-agents et le worktree de la session
//! chacun à part : ce dernier contient le travail de l'utilisateur.

use gpui_kit::{Context, Task};
use inser_core::i18n::tr;
use inser_core::tr_format;

use super::super::*;
use crate::toasts::Tone;

/// Une session supprimée, et ses copies encore là.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptSession {
    pub task_id: String,
    pub title: String,
    pub copies: Vec<KeptCopy>,
    /// Les copies dont la suppression est demandée, sans réponse encore.
    pub discarding: Option<KeptCopyKind>,
    pub error: Option<String>,
    /// Le harness qui a supprimé la session, dans son profil : un autre ne connaît pas ses copies.
    profile: String,
}

impl KeptSession {
    pub fn of(&self, kind: KeptCopyKind) -> Vec<&KeptCopy> {
        self.copies.iter().filter(|copy| copy.kind == kind).collect()
    }
}

/// Pourquoi la copie reste, en une phrase.
pub fn kept_reason(copy: &KeptCopy) -> String {
    /// Noms donnés dans la phrase ; le reste est compté.
    const NAMED: usize = 5;
    match copy.code {
        KeptCopyCode::Files if !copy.files.is_empty() => {
            let named = copy.files.iter().take(NAMED).cloned().collect::<Vec<_>>().join(", ");
            match copy.files.len().saturating_sub(NAMED) {
                0 => tr_format!("It holds files that are nowhere else: {named}.", "Elle contient des fichiers qui ne sont nulle part ailleurs : {named}."),
                more => tr_format!(
                    "It holds files that are nowhere else: {named} and {more} more.",
                    "Elle contient des fichiers qui ne sont nulle part ailleurs : {named} et {more} autres.",
                ),
            }
        }
        KeptCopyCode::Files => tr("It holds files that are nowhere else.", "Elle contient des fichiers qui ne sont nulle part ailleurs.").into(),
        KeptCopyCode::Commits => tr("It holds commits that are on no branch.", "Elle contient des commits qui ne sont sur aucune branche.").into(),
        KeptCopyCode::Locked => tr("Git has locked it.", "Git l’a verrouillée.").into(),
        KeptCopyCode::Operation => tr(
            "A Git operation, such as a merge or a rebase, is unfinished in it.",
            "Une opération Git, comme une fusion ou un rebase, n’y est pas terminée.",
        ).into(),
        KeptCopyCode::Shared => tr("Another session works in it.", "Une autre session y travaille.").into(),
        KeptCopyCode::Detached => tr("Git no longer knows it as a copy of this project.", "Git ne la reconnaît plus comme une copie de ce projet.").into(),
        KeptCopyCode::RepositoryGone => tr("The project it was copied from is gone.", "Le projet d’où elle vient n’est plus là.").into(),
        KeptCopyCode::Unknown => tr_format!("The harness says: {}", "Le harness dit : {}", copy.reason),
    }
}

impl AgentsStore {
    /// `profile` : celui du harness à qui la suppression a été demandée.
    pub(super) fn note_kept_copies(&mut self, task_id: &str, profile: String, copies: Vec<KeptCopy>) {
        self.kept_copies.retain(|session| session.task_id != task_id);
        if !copies.is_empty() {
            let title = self.title_of(task_id);
            self.kept_copies.push(KeptSession { task_id: task_id.into(), title, copies, discarding: None, error: None, profile });
        }
    }

    /// Le relevé appartient au seul profil Bash local dont la connexion est prête.
    /// Il ne réactive jamais la confirmation de suppression d'une ancienne session.
    pub fn kept_inventory_connection(&self) -> Option<(u64, String)> {
        (self.is_bash() && !self.bash_paths_remote() && self.connected_profile().is_some()
            && self.session_method(crate::harness::KEPT_COPIES_METHOD, self.session_protocols.kept_copies_protocol))
            .then(|| (self.connection_generation(), self.draft_profile()))
    }

    pub fn list_kept_copies(&self, project: String, cx: &mut App) -> Option<crate::harness::HarnessFuture<Vec<KeptCopy>>> {
        self.kept_inventory_connection()?;
        Some(Self::client(cx).kept_in_project(project))
    }

    /// Le harness qui a supprimé cette session sait aussi supprimer ce qu'elle laisse.
    pub fn kept_discard_offered(&self, session: &KeptSession) -> bool {
        self.connected
            && matches!(self.link, HarnessLink::Ready)
            && self.rpc_protocol == Some(4)
            && self.session_protocols.kept_copies_protocol == Some(1)
            && self.draft_profile() == session.profile
    }

    /// Supprime pour de bon les copies d'une sorte, quoi qu'elles contiennent. L'autre sorte reste.
    pub fn discard_kept(&mut self, task_id: &str, kind: KeptCopyKind, cx: &mut Context<Self>) -> Task<()> {
        let offered = self.kept_copies.iter().any(|session| {
            session.task_id == task_id && session.discarding.is_none() && !session.of(kind).is_empty() && self.kept_discard_offered(session)
        });
        let Some(session) = self.kept_copies.iter_mut().find(|session| offered && session.task_id == task_id) else {
            return Task::ready(());
        };
        session.discarding = Some(kind);
        session.error = None;
        self.changed(cx);
        let call = Self::client(cx).delete(DeleteSession {
            task_id: task_id.into(),
            discard_copies: kind == KeptCopyKind::Agent,
            discard_worktree: kind == KeptCopyKind::Session,
        });
        let id = task_id.to_string();
        cx.spawn(async move |this, cx| {
            let answer = call.await;
            let _ = this.update(cx, |s, cx| {
                let Some(session) = s.kept_copies.iter_mut().find(|session| session.task_id == id) else { return };
                session.discarding = None;
                match answer {
                    Ok(left) => {
                        let gone = !left.iter().any(|copy| copy.kind == kind);
                        session.copies = left;
                        session.error = (!gone).then(|| tr(
                            "Some of these copies could not be deleted. They are still listed here.",
                            "Certaines de ces copies n’ont pas pu être supprimées. Elles sont encore listées ici.",
                        ).into());
                        if gone {
                            Self::toast(cx, match kind {
                                KeptCopyKind::Agent => tr("Sub-agent copies deleted", "Copies des sous-agents supprimées"),
                                KeptCopyKind::Session => tr("Session folder deleted", "Dossier de la session supprimé"),
                            }, Tone::Success);
                        }
                    }
                    // La réponse a pu se perdre après l'effet : la même demande, sans abandon,
                    // redirait ce qui reste. Rien n'est supposé supprimé.
                    Err(e) => session.error = Some(tr_format!(
                        "No confirmation from the harness ({e}). Open the folder to check it.",
                        "Pas de confirmation du harness ({e}). Ouvre le dossier pour vérifier.",
                    )),
                }
                s.kept_copies.retain(|session| !session.copies.is_empty());
                s.changed(cx);
            });
        })
    }

    /// Ferme la fenêtre. Les copies restent où elles sont.
    pub fn dismiss_kept_copies(&mut self, cx: &mut Context<Self>) {
        if self.kept_copies.iter().all(|session| session.discarding.is_none()) {
            self.kept_copies.clear();
            self.changed(cx);
        }
    }
}
