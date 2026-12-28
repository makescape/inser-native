//! L'écran « nouvelle session » (port de `newSession.ts`, AC-3.6) : la ligne qui annonce ce que
//! fera l'envoi d'après ce que le harness dit du dossier (`harness_folder_kind`, sa raison
//! comprise) ; à l'envoi, la session ne démarre que là où l'écran l'a annoncé (`placement_holds`).
//! Pur.

use inser_core::i18n::tr;
use inser_core::tr_format;

use crate::derive::{place_name, repo_name};
use crate::harness::{FolderKind, FolderReason, Placement};

/// US30 : une même consigne lancée sur deux à quatre moteurs, depuis une base figée.
pub mod comparison;
/// US19 · une racine principale et des dossiers supplémentaires sur le même hôte.
pub mod roots;

/// Ce que le harness a dit du dossier choisi.
#[derive(Debug, Clone, PartialEq)]
pub enum FolderState {
    Loading,
    Error(String),
    Ready(FolderKind),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnnounceTone {
    Muted,
    Error,
}

/// La ligne au-dessus du champ ; `ready` : l'envoi peut partir.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Announce {
    pub text: String,
    pub tone: AnnounceTone,
    pub ready: bool,
}

/// Ce que fera une session placée en `placement` dans un dossier que le harness décrit par
/// `found` : sur place, un dépôt prêt pour une copie se travaille comme un simple dossier.
pub fn planned(found: FolderKind, placement: Placement) -> FolderKind {
    if placement == Placement::Folder && found.kind == Placement::Worktree {
        return FolderKind { kind: Placement::Folder, ..found };
    }
    found
}

/// En Auto ou Yolo avec travailleurs demandés, le Kernel doit confirmer que le
/// coordinateur aurait un vrai worktree. Un dossier simple reste utilisable sur place.
pub fn worker_worktree_issue(found: &FolderKind) -> Option<&'static str> {
    use FolderReason::{InPlace, Missing, NoCommit, NoRepository};
    match (found.kind, found.reason, found.worker_worktree) {
        (Placement::Worktree, None, Some(true)) => None,
        (Placement::Folder, Some(NoRepository | NoCommit), _) => None,
        (_, Some(Missing), _) => Some(tr(
            "This folder is no longer available. Choose another project.",
            "Ce dossier n’est plus disponible. Choisis un autre projet.",
        )),
        (Placement::Folder, Some(InPlace), _) if matches!(found.worktree_refused, Some(NoRepository | NoCommit)) => None,
        (Placement::Worktree, _, Some(false)) | (Placement::Folder, Some(InPlace), _) => Some(tr(
            "This repository was used in place. Workers need a separate coordinator worktree. Choose another repository or turn Workers off.",
            "Ce dépôt a déjà servi sur place. Les travailleurs exigent un worktree de coordinateur. Choisis un autre dépôt ou désactive Travailleurs.",
        )),
        _ => Some(tr(
            "The Kernel hasn’t confirmed a worktree for workers. Update the Kernel or turn Workers off.",
            "Le Kernel ne confirme pas de worktree pour les travailleurs. Mets le Kernel à jour ou désactive Travailleurs.",
        )),
    }
}

/// `folder` est trop gros pour que le Kernel y travaille sur place, alors qu'il peut en faire une
/// copie (`found`).
pub fn oversized(found: &FolderKind, folder: &str, cx: &gpui_kit::App) -> impl Future<Output = bool> + use<> {
    let folder = folder.to_string();
    let measure = (found.kind == Placement::Worktree && cx.has_global::<inser_ui::core::CoreHandle>())
        .then(|| inser_ui::core::run(cx, move |_| async move { inser_core::git::worktrees::too_big_in_place(&folder).await }));
    async move {
        match measure {
            Some(measure) => measure.await,
            None => false,
        }
    }
}

fn line(text: String, tone: AnnounceTone, ready: bool) -> Announce {
    Announce { text, tone, ready }
}

/// Ce que fera l'envoi, pour le projet `repo` (`None` : sans projet).
pub fn announce(repo: Option<&str>, state: Option<&FolderState>) -> Announce {
    use AnnounceTone::*;
    let Some(repo) = repo else {
        return line(
            tr(
                "No project. The agent will work in a folder created for this session.",
                "Sans projet : l'agent travaille dans un dossier propre à cette session.",
            )
            .into(),
            Muted,
            true,
        );
    };
    let name = repo_name(repo);
    let kind = match state {
        None | Some(FolderState::Loading) => return line(tr_format!("Reading {name}…", "Lecture de {name}…"), Muted, false),
        Some(FolderState::Error(e)) => return line(e.clone(), Error, false),
        Some(FolderState::Ready(kind)) => kind,
    };
    if kind.reason == Some(FolderReason::Missing) {
        return line(
            tr_format!(
                "{name} is no longer on this computer. It was deleted, moved, or renamed. Choose another project.",
                "{name} n'existe plus sur cet ordinateur : il a été supprimé, déplacé ou renommé. Choisis un autre projet."
            ),
            Error,
            false,
        );
    }
    if kind.kind == Placement::Worktree {
        let from = kind.branch.clone().unwrap_or_else(|| tr("detached HEAD", "la HEAD détachée").into());
        return line(
            tr_format!(
                "The agent will work in its own worktree of {name}, starting from {from}.",
                "L'agent travaillera dans son propre worktree de {name}, à partir de {from}."
            ),
            Muted,
            true,
        );
    }
    let text = match kind.reason {
        Some(FolderReason::NoRepository) => tr_format!(
            "No Git repository here. The agent will work directly in {name} without a branch or commits.",
            "Pas de dépôt git ici : l'agent travaille directement dans {name}, sans branche ni commit."
        ),
        _ => in_place(repo, kind.branch.as_deref()),
    };
    line(text, Muted, true)
}

/// Le travail dans le dossier choisi, nommé avec son worktree et sa branche s'ils sont connus.
fn in_place(repo: &str, branch: Option<&str>) -> String {
    let place = place_name(repo);
    match branch {
        Some(branch) => tr_format!("The agent will work directly in {place}, on {branch}.", "L'agent travaille directement dans {place}, sur {branch}."),
        None => tr_format!("The agent will work directly in {place}.", "L'agent travaille directement dans {place}."),
    }
}

/// Bash travaille toujours sur place. Le projet est obligatoire, même en mode Plan. `remote` : le
/// daemon est joint par un relais sur un hôte Linux (ses chemins ne sont pas ceux de cette
/// machine) ; lancé par inser depuis le paquet, il travaille sur les dossiers d'ici.
pub fn announce_bash(repo: Option<&str>, state: Option<&FolderState>, remote: bool) -> Announce {
    let Some(repo) = repo.filter(|p| !p.trim().is_empty()) else {
        let text = if remote {
            tr("Bash requires a project. Choose a folder on the Linux machine.", "Bash requiert un projet. Choisis un dossier sur la machine Linux.")
        } else {
            tr("Bash requires a project. Choose its folder.", "Bash requiert un projet. Choisis son dossier.")
        };
        return line(text.into(), AnnounceTone::Muted, false);
    };
    let Some(FolderState::Ready(kind)) = state else { return announce(Some(repo), state) };
    if kind.reason == Some(FolderReason::Missing) {
        let text = if remote {
            tr("Folder not found on the Linux machine. Choose another project.", "Ce dossier est introuvable sur la machine Linux. Choisis un autre projet.")
        } else {
            tr("Folder not found. Choose another project.", "Ce dossier est introuvable. Choisis un autre projet.")
        };
        return line(
            text
            .into(),
            AnnounceTone::Error,
            false,
        );
    }
    line(format!("Bash · {}", in_place(repo, kind.branch.as_deref())), AnnounceTone::Muted, true)
}

fn said(kind: &FolderKind) -> &'static str {
    if kind.kind == Placement::Worktree { tr("a worktree", "un worktree") } else { tr("the folder itself, without a worktree", "le dossier lui-même, sans worktree") }
}

/// `None` si la session peut démarrer là où l'écran l'a annoncé ; sinon pourquoi elle ne le peut pas.
pub fn placement_holds(shown: Option<&FolderKind>, now: &FolderKind) -> Option<String> {
    if now.reason == Some(FolderReason::Missing) {
        return Some(
            tr(
                "This folder is no longer available. It was deleted, moved, or renamed. Choose another one.",
                "ce dossier n'existe plus (supprimé, déplacé ou renommé) : choisis-en un autre.",
            )
            .into(),
        );
    }
    let Some(shown) = shown else {
        return Some(
            tr(
                "The harness is still checking this folder. Wait for the details above your message.",
                "le harness n'a pas encore dit ce qu'il ferait de ce dossier : attends la ligne au-dessus du message.",
            )
            .into(),
        );
    };
    if shown.kind != now.kind {
        return Some(tr_format!(
            "The harness now proposes {} for this folder. The previous choice was {}. Review the details above your message and send it again.",
            "pour ce dossier, le harness propose maintenant {}, alors que l'écran annonçait {} : relis la ligne au-dessus du message, puis envoie à nouveau.",
            said(now),
            said(shown)
        ));
    }
    if now.kind == Placement::Worktree && shown.branch != now.branch {
        return Some(tr_format!(
            "The source branch changed. The repository is now on {}. Check the branch and send your message again.",
            "la branche source a changé : le dépôt est maintenant sur {}. Vérifie-la, puis envoie à nouveau.",
            now.branch.clone().unwrap_or_else(|| tr("a detached HEAD", "une HEAD détachée").into())
        ));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn worktree(branch: Option<&str>) -> FolderKind {
        FolderKind { kind: Placement::Worktree, branch: branch.map(Into::into), reason: None, worker_worktree: None, worktree_refused: None }
    }

    fn folder(reason: Option<FolderReason>) -> FolderKind {
        FolderKind { kind: Placement::Folder, branch: None, reason, worker_worktree: None, worktree_refused: None }
    }

    #[test]
    fn dev_ins_178_ancien_hote_et_dossiers_sans_depot_ou_sans_commit() {
        let legacy = worktree(Some("main"));
        assert!(worker_worktree_issue(&legacy).is_some());
        assert!(worker_worktree_issue(&FolderKind { worker_worktree: Some(true), ..legacy.clone() }).is_none());
        assert!(worker_worktree_issue(&FolderKind { worker_worktree: Some(false), ..legacy }).is_some());
        let here = folder(Some(FolderReason::InPlace));
        assert!(worker_worktree_issue(&here).is_some());
        for reason in [FolderReason::NoCommit, FolderReason::NoRepository] {
            assert!(worker_worktree_issue(&folder(Some(reason))).is_none());
            assert!(worker_worktree_issue(&FolderKind { worktree_refused: Some(reason), ..here.clone() }).is_none());
        }
        assert!(worker_worktree_issue(&folder(Some(FolderReason::Missing))).is_some());
    }

    #[test]
    fn bash_requires_a_project_and_works_in_place() {
        let project = Some("/home/exemple/projet");
        let probe = FolderState::Ready(folder(None));
        for remote in [true, false] {
            let missing = announce_bash(None, Some(&probe), remote);
            assert!(!missing.ready);
            // Un relais vers Linux le dit ; le Bash lancé ici ne parle pas d'une autre machine.
            assert_eq!(missing.text.contains("Linux"), remote, "{}", missing.text);
            assert!(!announce_bash(project, Some(&FolderState::Loading), remote).ready);
            assert!(!announce_bash(project, Some(&FolderState::Error("indisponible".into())), remote).ready);
            let absent = announce_bash(project, Some(&FolderState::Ready(folder(Some(FolderReason::Missing)))), remote);
            assert!(!absent.ready && absent.text.contains("Linux") == remote);
            let line = announce_bash(project, Some(&probe), remote);
            assert!(line.ready);
            assert_eq!(line.text, "Bash · The agent will work directly in projet.");
            // Un worktree se dit avec son projet.
            let copy = announce_bash(Some("/home/exemple/projet.worktrees/essai"), Some(&probe), remote);
            assert_eq!(copy.text, "Bash · The agent will work directly in projet · essai.");
        }
    }

    fn ready(kind: FolderKind) -> Option<FolderState> {
        Some(FolderState::Ready(kind))
    }

    // « l'annonce dit ce que fera l'envoi, selon la raison du harness »
    #[test]
    fn announce_per_reason() {
        let a = announce(None, None);
        assert!(a.ready && a.tone == AnnounceTone::Muted && a.text.contains("folder created for this session"));
        assert_eq!(
            announce(Some("C:\\src\\app"), Some(&FolderState::Loading)),
            Announce { ready: false, tone: AnnounceTone::Muted, text: "Reading app…".into() }
        );
        assert_eq!(
            announce(Some("C:\\src\\app"), Some(&FolderState::Error("refus".into()))),
            Announce { ready: false, tone: AnnounceTone::Error, text: "refus".into() }
        );
        let text = |k: FolderKind| announce(Some("/src/app"), ready(k).as_ref()).text;
        assert_eq!(text(worktree(Some("main"))), "The agent will work in its own worktree of app, starting from main.");
        assert!(text(worktree(None)).contains("detached HEAD"));
        for reason in [None, Some(FolderReason::NoCommit), Some(FolderReason::InPlace)] {
            assert_eq!(text(folder(reason)), "The agent will work directly in app.");
        }
        // Sur place, le dépôt garde sa branche à l'écran.
        assert_eq!(text(planned(worktree(Some("main")), Placement::Folder)), "The agent will work directly in app, on main.");
        assert!(text(folder(Some(FolderReason::NoRepository))).starts_with("No Git repository here"));
        let gone = announce(Some("/src/app"), ready(folder(Some(FolderReason::Missing))).as_ref());
        assert!(!gone.ready && gone.tone == AnnounceTone::Error && gone.text.contains("is no longer"));
    }

    // « placementHolds : on ne démarre que là où l'écran l'a annoncé »
    #[test]
    fn placement_holds_rules() {
        let w = worktree(Some("main"));
        let none = folder(Some(FolderReason::NoRepository));
        assert_eq!(placement_holds(Some(&w), &w), None);
        assert_eq!(placement_holds(Some(&none), &none), None);
        // Sur place, ni la branche ni ce que le dossier permettrait d'autre n'arrête l'envoi ; et
        // une copie demandée que le harness ne propose plus n'écrit jamais dans le projet.
        let here = |kind| planned(kind, Placement::Folder);
        assert_eq!(placement_holds(Some(&here(w.clone())), &here(worktree(Some("dev")))), None);
        assert_eq!(placement_holds(Some(&here(w.clone())), &here(folder(Some(FolderReason::InPlace)))), None);
        assert_eq!(planned(w.clone(), Placement::Worktree), w);
        assert!(placement_holds(Some(&w), &folder(Some(FolderReason::NoCommit))).unwrap().contains("The previous choice was a worktree"));
        assert!(placement_holds(Some(&w), &worktree(Some("dev"))).unwrap().contains("now on dev"));
        assert!(placement_holds(None, &w).unwrap().contains("Wait for the details above your message"));
        assert!(placement_holds(Some(&none), &folder(Some(FolderReason::Missing))).unwrap().contains("is no longer"));
    }
}
