//! Commandes de la palette (commands/builtin.ts) dont le comportement relève de la coquille
//! ou du workbench : palette, vues, panneaux, mode, réglages, recherche et Git. Les
//! commandes de l'éditeur, du LSP, du terminal et de Remote SSH sont inscrites par leurs crates.

use gpui_kit::{Action, App, actions};
use inser_core::i18n::tr;
use inser_ui::actions::*;
use inser_ui::commands::{Command, Commands};
use inser_ui::workspace::WorkspaceHandle;

use crate::git::{GitHandle, Section};
use crate::git::repos::GitPhase;
use crate::search::SearchHandle;

actions!(
    workbench,
    [
        /// Effacer les résultats de recherche.
        ClearSearch,
        GitRefresh,
        GitCommit,
        GitStageAll,
        GitUnstageAll,
        GitPull,
        GitPush,
        GitOpenChanges,
        GitInit,
    ]
);

/// Ids inscrits par le workbench (rapport, tests).
pub const REGISTERED: [&str; 22] = [
    "workbench.commandPalette",
    "workbench.quickOpen",
    "editor.goToLine",
    "view.toggleSidebar",
    "view.togglePanel",
    "terminal.toggle",
    "view.toggleMode",
    "view.explorer",
    "view.search",
    "view.git",
    "view.remote",
    "workbench.openSettings",
    "search.clear",
    "git.refresh",
    "git.commit",
    "git.stageAll",
    "git.unstageAll",
    "git.pull",
    "git.push",
    "git.openChanges",
    "git.init",
    "view.problems",
];

fn register(cx: &mut App, id: &'static str, title: &'static str, action: impl Action) {
    Commands::register(cx, Command { id, title: title.into(), category: None, action: Box::new(action) });
}

fn has_repo(cx: &App) -> bool {
    GitHandle::try_get(cx).is_some_and(|g| {
        let g = g.read(cx);
        g.repo.is_some() && g.phase != GitPhase::Missing
    })
}

/// Lance `f` dans la fenêtre active, après l'action en cours.
fn in_active_window(cx: &mut App, f: impl FnOnce(&mut gpui_kit::Window, &mut App) + 'static) {
    cx.defer(move |cx| {
        if let Some(window) = cx.active_window() {
            let _ = window.update(cx, |_, window, cx| f(window, cx));
        }
    });
}

pub fn init(cx: &mut App) {
    register(cx, "workbench.commandPalette", tr("Show All Commands", "Afficher toutes les commandes"), CommandPalette);
    register(cx, "workbench.quickOpen", tr("Open File in Folder…", "Ouvrir un fichier du dossier…"), QuickOpen);
    register(cx, "editor.goToLine", tr("Go to Line…", "Aller à la ligne…"), GoToLine);
    Commands::set_enabled(cx, "editor.goToLine", |cx| {
        cx.has_global::<WorkspaceHandle>() && WorkspaceHandle::get(cx).read(cx).active_file.is_some()
    });
    register(cx, "view.toggleSidebar", tr("Toggle Sidebar", "Afficher ou masquer le panneau latéral"), ToggleSidebar);
    register(cx, "terminal.toggle", tr("Toggle Terminal", "Afficher ou masquer le terminal"), ToggleTerminal);
    register(cx, "view.togglePanel", tr("Toggle Bottom Panel", "Afficher ou masquer le panneau du bas"), ToggleBottomPanel);
    register(cx, "view.toggleMode", tr("Switch Between Agents and Editor", "Basculer Agents / Editor"), ToggleMode);
    register(cx, "view.explorer", tr("Show Explorer", "Afficher l'explorateur"), ShowExplorer);
    register(cx, "view.search", tr("Find in Files", "Rechercher dans les fichiers"), FindInFiles);
    register(cx, "view.git", tr("Show Git", "Afficher Git"), ShowGit);
    register(cx, "view.remote", tr("Show Remote SSH", "Afficher Remote SSH"), ShowRemote);
    register(cx, "view.problems", tr("Show Problems", "Afficher les problèmes"), ShowProblems);
    register(cx, "workbench.openSettings", tr("Preferences: Open Settings", "Préférences : ouvrir les réglages"), OpenSettings);

    register(cx, "search.clear", tr("Clear Search Results", "Effacer les résultats de recherche"), ClearSearch);
    Commands::set_enabled(cx, "search.clear", |cx| {
        cx.try_global::<SearchHandle>().is_some_and(|h| !h.0.read(cx).query.is_empty())
    });
    cx.on_action(|_: &ClearSearch, cx| {
        if !Commands::is_enabled(cx, "search.clear") {
            return;
        }
        let search = SearchHandle::get(cx);
        search.update(cx, |s, cx| s.clear(cx));
    });

    register(cx, "git.refresh", tr("Git: Refresh", "Git : actualiser"), GitRefresh);
    Commands::set_enabled(cx, "git.refresh", has_repo);
    cx.on_action(|_: &GitRefresh, cx| {
        if !Commands::is_enabled(cx, "git.refresh") {
            return;
        }
        let git = GitHandle::get(cx);
        git.update(cx, |g, cx| g.refresh(None, cx));
    });

    register(cx, "git.commit", tr("Git: Commit Staged Changes", "Git : valider les modifications indexées (commit)"), GitCommit);
    Commands::set_enabled(cx, "git.commit", |cx| {
        GitHandle::try_get(cx).is_some_and(|g| g.read(cx).can_write_or_commit())
    });
    cx.on_action(|_: &GitCommit, cx| {
        if !Commands::is_enabled(cx, "git.commit") {
            return;
        }
        let git = GitHandle::get(cx);
        if git.read(cx).commit_message.trim().is_empty() {
            // Sans message : on amène l'utilisateur au champ.
            in_active_window(cx, |window, cx| window.dispatch_action(Box::new(ShowGit), cx));
        } else {
            git.update(cx, |g, cx| g.commit(cx));
        }
    });

    register(cx, "git.stageAll", tr("Git: Stage All Changes", "Git : tout indexer"), GitStageAll);
    Commands::set_enabled(cx, "git.stageAll", |cx| {
        has_repo(cx) && GitHandle::try_get(cx).is_some_and(|g| g.read(cx).can_edit_index() && g.read(cx).changed_count > 0)
    });
    cx.on_action(|_: &GitStageAll, cx| {
        if !Commands::is_enabled(cx, "git.stageAll") {
            return;
        }
        let git = GitHandle::get(cx);
        git.update(cx, |g, cx| g.stage_all(cx));
    });

    register(cx, "git.unstageAll", tr("Git: Unstage All Changes", "Git : tout désindexer"), GitUnstageAll);
    Commands::set_enabled(cx, "git.unstageAll", |cx| {
        has_repo(cx) && GitHandle::try_get(cx).is_some_and(|g| g.read(cx).can_edit_index() && !g.read(cx).groups.staged.is_empty())
    });
    cx.on_action(|_: &GitUnstageAll, cx| {
        if !Commands::is_enabled(cx, "git.unstageAll") {
            return;
        }
        let git = GitHandle::get(cx);
        git.update(cx, |g, cx| g.unstage_all(cx));
    });

    register(cx, "git.pull", tr("Git: Pull", "Git : tirer (pull)"), GitPull);
    Commands::set_enabled(cx, "git.pull", has_repo);
    cx.on_action(|_: &GitPull, cx| {
        if !Commands::is_enabled(cx, "git.pull") {
            return;
        }
        in_active_window(cx, |window, cx| window.dispatch_action(Box::new(ShowGit), cx));
        let git = GitHandle::get(cx);
        git.update(cx, |g, cx| g.pull(cx));
    });

    register(cx, "git.push", tr("Git: Push", "Git : pousser (push)"), GitPush);
    Commands::set_enabled(cx, "git.push", has_repo);
    cx.on_action(|_: &GitPush, cx| {
        if !Commands::is_enabled(cx, "git.push") {
            return;
        }
        in_active_window(cx, |window, cx| window.dispatch_action(Box::new(ShowGit), cx));
        let git = GitHandle::get(cx);
        git.update(cx, |g, cx| g.push(cx));
    });

    register(cx, "git.openChanges", tr("Git: Show File Changes", "Git : voir les modifications du fichier"), GitOpenChanges);
    Commands::set_enabled(cx, "git.openChanges", |cx| open_changes_target(cx).is_some());
    cx.on_action(|_: &GitOpenChanges, cx| {
        if !Commands::is_enabled(cx, "git.openChanges") {
            return;
        }
        let Some(action) = open_changes_target(cx) else { return };
        if let Some(git) = GitHandle::try_get(cx) {
            git.update(cx, |g, cx| {
                g.last_diff = Some((action.file.clone(), action.staged));
                cx.notify();
            });
        }
        in_active_window(cx, move |window, cx| window.dispatch_action(Box::new(action), cx));
    });

    register(cx, "git.init", tr("Git: Initialize Repository", "Git : initialiser un dépôt"), GitInit);
    Commands::set_enabled(cx, "git.init", |cx| {
        GitHandle::try_get(cx).is_some_and(|g| !g.read(cx).folders_without_repo(cx).is_empty())
    });
    cx.on_action(|_: &GitInit, cx| {
        if !Commands::is_enabled(cx, "git.init") {
            return;
        }
        let git = GitHandle::get(cx);
        // Sans racine évidente, le choix se fait dans la vue Git (« Dossiers sans dépôt »).
        if !git.update(cx, |g, cx| g.init_repo(None, cx)) {
            in_active_window(cx, |window, cx| window.dispatch_action(Box::new(ShowGit), cx));
        }
    });
}

/// Diff du fichier actif, s'il a des modifications dans le dépôt sélectionné.
fn open_changes_target(cx: &App) -> Option<OpenDiff> {
    let active = cx.try_global::<inser_ui::workspace::WorkspaceHandle>()?.0.read(cx).active_file.clone()?;
    let git = GitHandle::try_get(cx)?;
    let g = git.read(cx);
    for section in [Section::Conflicted, Section::Unstaged, Section::Untracked, Section::Staged] {
        if let Some(entry) = g.groups.get(section).iter().find(|e| g.entry_key(e).as_ref() == Some(&active)) {
            return g.diff_action(entry, section);
        }
    }
    None
}
