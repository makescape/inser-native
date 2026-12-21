//! L'écran « nouvelle session » (port de `newSession.ts`, AC-3.6) : la ligne qui annonce ce que
//! fera l'envoi d'après ce que le harness dit du dossier (`harness_folder_kind`, sa raison
//! comprise) ; à l'envoi, la session ne démarre que là où l'écran l'a annoncé (`placement_holds`).
//! Pur.

use inser_core::i18n::tr;
use inser_core::tr_format;

use crate::derive::repo_name;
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
        Some(FolderReason::NoCommit) => tr_format!(
            "This Git repository has no commits. The agent will work directly in {name}. Make an initial commit to use a separate worktree.",
            "Dépôt git sans commit : l'agent travaille directement dans {name}. Fais un premier commit pour qu'il ait son propre worktree."
        ),
        Some(FolderReason::InPlace) => {
            tr_format!(
                "An earlier session worked directly in {name}. Future sessions will use the same folder without a worktree.",
                "Une session a déjà travaillé directement dans {name} : les suivantes y travaillent aussi, sans worktree."
            )
        }
        _ => tr_format!(
            "No Git repository here. The agent will work directly in {name} without a branch or commits.",
            "Pas de dépôt git ici : l'agent travaille directement dans {name}, sans branche ni commit."
        ),
    };
    line(text, Muted, true)
}

/// Bash 0.1.5 renvoie toujours « folder » au sondage. Seul le démarrage vérifie si le
/// worktree demandé est possible. Le projet est obligatoire, même en mode Plan. `remote` : le
/// daemon est joint par un relais sur un hôte Linux (ses chemins ne sont pas ceux de cette
/// machine) ; lancé par inser depuis le paquet, il travaille sur les dossiers d'ici.
pub fn announce_bash(repo: Option<&str>, state: Option<&FolderState>, placement: Placement, remote: bool) -> Announce {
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
    let name = repo_name(repo);
    let message = match placement {
        Placement::Worktree => tr_format!(
            "Bash · Isolated worktree for {name}. The Git repository needs at least one commit.",
            "Bash · Worktree isolé de {name}. Le dépôt Git doit contenir un commit."
        ),
        Placement::Folder => tr_format!("Bash · The agent will work directly in {name}.", "Bash · L’agent travaillera directement dans le dossier {name}."),
    };
    line(message, AnnounceTone::Muted, true)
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
        FolderKind { kind: Placement::Worktree, branch: branch.map(Into::into), reason: None }
    }

    fn folder(reason: Option<FolderReason>) -> FolderKind {
        FolderKind { kind: Placement::Folder, branch: None, reason }
    }

    #[test]
    fn bash_requires_a_project_and_announces_the_explicit_placement() {
        let project = Some("/home/exemple/projet");
        let probe = FolderState::Ready(folder(None));
        for (placement, remote) in [(Placement::Worktree, true), (Placement::Folder, true), (Placement::Worktree, false), (Placement::Folder, false)] {
            let missing = announce_bash(None, Some(&probe), placement, remote);
            assert!(!missing.ready);
            // Un relais vers Linux le dit ; le Bash lancé ici ne parle pas d'une autre machine.
            assert_eq!(missing.text.contains("Linux"), remote, "{}", missing.text);
            assert!(!announce_bash(project, Some(&FolderState::Loading), placement, remote).ready);
            assert!(!announce_bash(project, Some(&FolderState::Error("indisponible".into())), placement, remote).ready);
            let absent = announce_bash(project, Some(&FolderState::Ready(folder(Some(FolderReason::Missing)))), placement, remote);
            assert!(!absent.ready && absent.text.contains("Linux") == remote);
            let line = announce_bash(project, Some(&probe), placement, remote);
            assert!(line.ready && line.text.contains("projet"));
            assert_eq!(line.text.contains("worktree"), placement == Placement::Worktree);
            assert_eq!(line.text.contains("directly"), placement == Placement::Folder);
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
        assert!(text(folder(Some(FolderReason::NoCommit))).starts_with("This Git repository has no commits. The agent will work directly in app."));
        assert!(text(folder(Some(FolderReason::InPlace))).contains("earlier session worked directly in app"));
        assert!(text(folder(Some(FolderReason::NoRepository))).starts_with("No Git repository here"));
        assert!(text(folder(None)).starts_with("No Git repository here"));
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
        assert!(placement_holds(Some(&w), &folder(Some(FolderReason::NoCommit))).unwrap().contains("The previous choice was a worktree"));
        assert!(placement_holds(Some(&w), &worktree(Some("dev"))).unwrap().contains("now on dev"));
        assert!(placement_holds(None, &w).unwrap().contains("Wait for the details above your message"));
        assert!(placement_holds(Some(&none), &folder(Some(FolderReason::Missing))).unwrap().contains("is no longer"));
    }
}
