//! Actions du mode Editor : gestionnaires globaux des actions du contrat
//! (`inser_ui::actions`), actions propres (groupes, aperçu, workspaces), commandes de la
//! palette et raccourcis (commands/builtin.ts).

use gpui_kit::{Action, App, SharedString, actions};
use inser_core::i18n::tr;
use inser_ui::actions::{
    AddFolder, AddRemoteFolder, CloseGroup, CloseTab, FocusEditor, GitSection, MachineOffline, NextTab, OpenDiff, OpenFile,
    OpenFolder, OpenPreview, PickRemoteFolder, PreviousTab, RemountMachine, RemoveMachineFolders, RevealInExplorer,
    Save, SaveAll, ShowExplorer, SplitDown, SplitRight,
};
use inser_ui::commands::{Command, Commands};
use inser_ui::hooks::Hooks;
use inser_ui::mode::AppMode;

use crate::layout::tree::{Edge, group_ids, reading_order};
use crate::model::{DiffSide, DiffSource, DiffSpec, FolderSpec, TabKey};
use crate::store::{EditorHandle, EditorStore, PickMode};

actions!(
    inser_editor,
    [
        /// Markdown : ouvrir l'aperçu (Ctrl+Maj+V).
        OpenPreviewHere,
        /// Markdown : ouvrir l'aperçu à droite (Ctrl+K V).
        OpenPreviewToSide,
        FocusGroup1,
        FocusGroup2,
        FocusGroup3,
        FocusGroup4,
        MoveTabLeft,
        MoveTabRight,
        MoveTabUp,
        MoveTabDown,
        OpenLocalFolder,
        OpenRecentWorkspace,
        SaveWorkspaceAs,
        CloseWorkspace,
        ExportWorkspace,
        ImportWorkspace,
    ]
);

fn with_store(cx: &mut App, f: impl FnOnce(&mut EditorStore, &mut gpui_kit::Context<EditorStore>)) {
    if let Some(store) = EditorHandle::try_get(cx) {
        store.update(cx, f);
    }
}

fn split(edge: Edge, cx: &mut App) {
    with_store(cx, |s, cx| {
        let g = s.g.active;
        s.split(g, edge, cx);
    });
}

fn focus_group(n: usize, cx: &mut App) {
    with_store(cx, |s, cx| {
        let order = match s.groups_box {
            Some(b) => reading_order(&s.g.layout, b),
            None => group_ids(&s.g.layout),
        };
        if let Some(id) = order.get(n - 1).copied() {
            s.focus_group(id, cx);
            s.request_focus(cx);
        }
    });
}

fn move_tab(edge: Edge, cx: &mut App) {
    with_store(cx, |s, cx| s.move_active_tab(edge, cx));
}

fn open_preview(side: bool, cx: &mut App) {
    with_store(cx, |s, cx| {
        let Some(tab) = s.g.active_tab_info() else { return };
        if !tab.is_file_tab() || !crate::languages::is_markdown(&tab.path) {
            return;
        }
        let file = tab.file().clone();
        s.open_preview(file, side, cx);
        s.request_focus(cx);
    });
}

/// Diff d'une section de la vue Git (git/store.ts `openDiff`) : dépôt connu, côtés selon
/// la section.
pub fn section_diff(a: &OpenDiff, repo: String) -> Option<(DiffSide, DiffSpec)> {
    let section = a.section?;
    let rel = crate::paths::relative_path(Some(&repo), &a.file.path);
    let file = a.file.clone();
    let spec = |original, modified, label: &str| DiffSpec { file: file.clone(), repo: repo.clone(), original, modified, label: label.into() };
    let file_or_empty = if a.deleted { DiffSource::Empty } else { DiffSource::File };
    Some(match section {
        GitSection::Staged => {
            let original =
                if a.added { DiffSource::Empty } else { DiffSource::Head(a.orig_path.clone().unwrap_or_else(|| rel.clone())) };
            let modified = if a.deleted { DiffSource::Empty } else { DiffSource::Index(rel.clone()) };
            (DiffSide::Index, spec(original, modified, "HEAD ↔ index"))
        }
        GitSection::Untracked => (DiffSide::Worktree, spec(DiffSource::Empty, DiffSource::File, tr("new file", "nouveau fichier"))),
        GitSection::Conflicted => {
            (DiffSide::Worktree, spec(DiffSource::Head(rel.clone()), file_or_empty, tr("HEAD ↔ working tree (conflict)", "HEAD ↔ copie de travail (conflit)")))
        }
        GitSection::Unstaged => (DiffSide::Worktree, spec(DiffSource::Index(rel.clone()), file_or_empty, tr("index ↔ working tree", "index ↔ copie de travail"))),
    })
}

/// Diff Git d'un fichier (action du contrat) : dépôt donné par la vue Git, sinon trouvé
/// par la découverte de sa racine.
fn open_diff(action: &OpenDiff, cx: &mut App) {
    let Some(store) = EditorHandle::try_get(cx) else { return };
    if let Some(repo) = action.repo.clone()
        && let Some((side, spec)) = section_diff(action, repo)
    {
        let file = action.file.clone();
        store.update(cx, |s, cx| s.open_diff(TabKey::Diff(side, file), spec, cx));
        return;
    }
    let file = action.file.clone();
    let staged = action.staged;
    let core = inser_ui::core::CoreHandle::get(cx);
    let root = store.read(cx).folder_of(&file).map(|f| f.path.clone()).unwrap_or_else(|| crate::paths::parent_path(&file.path).to_string());
    store.update(cx, |_, cx| {
        cx.spawn(async move |this, cx| {
            let (m, r, path) = (file.machine.clone(), root.clone(), file.path.clone());
            let repo = crate::store::on_core(&core, move |c| async move {
                match inser_core::commands::git_discover(&c.app, m, std::path::PathBuf::from(r)).await {
                    Ok(inser_core::git::Discovery::Repos { repos }) => repos
                        .into_iter()
                        .filter(|repo| crate::paths::is_inside(&repo.root, &path))
                        .max_by_key(|repo| repo.root.len())
                        .map(|repo| repo.root),
                    _ => None,
                }
            })
            .await
            .flatten();
            let Some(repo) = repo else {
                this.update(cx, |s, cx| s.show_error(tr("Diff unavailable. This file isn’t in a Git repository.", "Diff indisponible : aucun dépôt Git pour ce fichier."), cx)).ok();
                return;
            };
            let rel = crate::paths::relative_path(Some(&repo), &file.path);
            let (side, spec) = if staged {
                (DiffSide::Index, DiffSpec {
                    file: file.clone(),
                    repo,
                    original: DiffSource::Head(rel.clone()),
                    modified: DiffSource::Index(rel),
                    label: "HEAD ↔ index".into(),
                })
            } else {
                (DiffSide::Worktree, DiffSpec {
                    file: file.clone(),
                    repo,
                    original: DiffSource::Index(rel),
                    modified: DiffSource::File,
                    label: tr("index ↔ working tree", "index ↔ copie de travail").into(),
                })
            };
            this.update(cx, |s, cx| s.open_diff(TabKey::Diff(side, file), spec, cx)).ok();
        })
        .detach();
    });
}

// --- Conditions des commandes (`enabled` / `when` de builtin.ts) ----------------------

fn store(cx: &App) -> Option<&EditorStore> {
    cx.try_global::<EditorHandle>().map(|h| h.0.read(cx))
}

/// Mode Editor (sans coquille, exemple autonome : toujours vrai).
fn editor_mode(cx: &App) -> bool {
    cx.try_global::<AppMode>().is_none_or(|m| m.editor)
}

fn has_active(cx: &App) -> bool {
    store(cx).is_some_and(|s| s.g.active_tab().is_some())
}

/// L'onglet actif est un fichier (ni diff, ni aperçu).
fn has_active_file(cx: &App) -> bool {
    store(cx).is_some_and(|s| s.g.active_tab_info().is_some_and(|t| t.is_file_tab()))
}

fn active_markdown(cx: &App) -> bool {
    store(cx).is_some_and(|s| {
        s.g.active_tab_info().is_some_and(|t| t.is_file_tab() && crate::languages::is_markdown(&t.path))
    })
}

fn several_tabs(cx: &App) -> bool {
    store(cx).is_some_and(|s| s.g.groups.get(&s.g.active).is_some_and(|g| g.tabs.len() > 1))
}

fn several_groups(cx: &App) -> bool {
    store(cx).is_some_and(|s| s.g.layout.is_split())
}

fn group_count(cx: &App) -> usize {
    store(cx).map(|s| group_ids(&s.g.layout).len()).unwrap_or(0)
}

fn saved_workspace(cx: &App) -> bool {
    store(cx).is_some_and(|s| s.info.as_ref().is_some_and(|i| i.id.is_some()))
}

fn workspace_open(cx: &App) -> bool {
    store(cx).is_some_and(|s| s.info.is_some())
}

fn persistence(cx: &App) -> bool {
    store(cx).is_some_and(|s| s.persistence_available())
}

/// Machine SSH courante (builtin.ts `currentMachine`) : celle du fichier actif si elle
/// est connectée, sinon la première connectée.
fn current_machine(cx: &App) -> Option<String> {
    let hosts = Hooks::connected_hosts(cx);
    let active = store(cx).and_then(|s| {
        let tab = s.g.active_tab_info()?;
        s.folder_of(tab.file()).map(|f| f.machine.clone())
    });
    hosts
        .iter()
        .find(|h| Some(&h.machine) == active.as_ref())
        .or_else(|| hosts.first())
        .map(|h| h.machine.clone())
}

/// Exécute `f` si la commande `id` est disponible.
fn guarded(id: &'static str, cx: &mut App, f: impl FnOnce(&mut App)) {
    if Commands::is_enabled(cx, id) {
        f(cx);
    }
}

fn dispatch(action: Box<dyn Action>, cx: &mut App) {
    if let Some(w) = cx.active_window() {
        w.update(cx, |_, window, cx| window.dispatch_action(action, cx)).ok();
    } else {
        cx.dispatch_action(action.as_ref());
    }
}

// --- Remote SSH (inser-remote → inser-editor) -----------------------------------------

/// Dossier distant choisi dans le sélecteur : ouvert seul, ou ajouté (remote/store.ts
/// `openFolder`).
fn add_remote_folder(a: &AddRemoteFolder, cx: &mut App) {
    let spec = FolderSpec::Ssh { path: a.path.clone(), remote: a.remote.clone(), machine: Some(a.machine.clone()) };
    let replace = a.replace;
    with_store(cx, |s, cx| {
        if replace {
            s.open_folder_alone(spec, cx).detach();
        } else {
            s.add_folder(spec, cx).detach();
        }
    });
}

/// « Se déconnecter » : les dossiers de la machine sont retirés ; le dernier retiré la
/// libère (`release_unused` → `Hooks::release`).
fn remove_machine_folders(a: &RemoveMachineFolders, cx: &mut App) {
    let machine = a.machine.clone();
    with_store(cx, |s, cx| {
        let ids: Vec<i64> = s.folders.iter().filter(|f| f.machine == machine).map(|f| f.id).collect();
        if ids.is_empty() {
            s.release_unused(vec![machine], cx);
        } else {
            s.remove_folders(ids, cx).detach();
        }
    });
}

fn command(cx: &mut App, id: &'static str, title: &'static str, action: Box<dyn Action>) {
    Commands::register(cx, Command { id, title: SharedString::from(title), category: None, action });
}

pub fn init(cx: &mut App) {
    cx.on_action(|a: &OpenFile, cx| {
        let target = a.line.map(|line| crate::model::Cursor { line, col: a.col.unwrap_or(1) });
        let end = a.end_line.map(|line| crate::model::Cursor { line, col: a.end_col.unwrap_or(1) });
        let file = a.file.clone();
        with_store(cx, |s, cx| match (target, end) {
            (Some(start), Some(end)) => s.open_file_range(file, start, end, cx).detach(),
            _ => s.open_file(file, target, cx).detach(),
        });
    });
    // Rendre le focus à l'éditeur du groupe actif (fermeture des réglages…).
    cx.on_action(|_: &FocusEditor, cx| with_store(cx, |s, cx| s.request_focus(cx)));
    cx.on_action(|a: &RevealInExplorer, cx| {
        let file = a.file.clone();
        with_store(cx, |s, cx| s.reveal_in_explorer(file, cx));
        if let Some(w) = cx.active_window() {
            w.update(cx, |_, window, cx| window.dispatch_action(Box::new(ShowExplorer), cx)).ok();
        }
    });
    cx.on_action(open_diff);
    cx.on_action(add_remote_folder);
    cx.on_action(remove_machine_folders);
    cx.on_action(|a: &MachineOffline, cx| {
        let (machine, message) = (a.machine.clone(), a.message.clone());
        with_store(cx, |s, cx| s.set_machine_offline(&machine, Some(message).filter(|m| !m.is_empty()), cx));
    });
    cx.on_action(|a: &RemountMachine, cx| {
        let machine = a.machine.clone();
        with_store(cx, |s, cx| s.remount_machine(&machine, cx));
    });
    cx.on_action(|a: &OpenPreview, cx| {
        let (file, side) = (a.file.clone(), a.side);
        with_store(cx, |s, cx| s.open_preview(file, side, cx));
    });
    // Ctrl+O : connecté en SSH, le dossier se choisit sur la machine distante.
    cx.on_action(|_: &OpenFolder, cx| match current_machine(cx) {
        Some(machine) => dispatch(Box::new(PickRemoteFolder { machine, add: false }), cx),
        None => with_store(cx, |s, cx| s.pick_folder(PickMode::Alone, cx)),
    });
    cx.on_action(|_: &OpenLocalFolder, cx| with_store(cx, |s, cx| s.pick_folder(PickMode::Alone, cx)));
    cx.on_action(|_: &AddFolder, cx| with_store(cx, |s, cx| s.pick_folder(PickMode::Add, cx)));
    cx.on_action(|_: &Save, cx| guarded("file.save", cx, |cx| with_store(cx, |s, cx| s.save(None, cx).detach())));
    cx.on_action(|_: &SaveAll, cx| with_store(cx, |s, cx| s.save_all(cx)));
    cx.on_action(|_: &CloseTab, cx| {
        with_store(cx, |s, cx| {
            let g = s.g.active;
            if let Some(key) = s.g.active_tab().cloned() {
                s.close_tab(g, key, cx).detach();
            }
        })
    });
    cx.on_action(|_: &CloseGroup, cx| {
        if !editor_mode(cx) {
            return;
        }
        with_store(cx, |s, cx| {
            if s.g.layout.is_split() {
                let g = s.g.active;
                s.close_group(g, cx).detach();
            }
        })
    });
    // Un groupe vide ne se divise pas (Ctrl+\\ sans onglet ne crée pas de groupe vide).
    cx.on_action(|_: &SplitRight, cx| guarded("view.splitRight", cx, |cx| split(Edge::Right, cx)));
    cx.on_action(|_: &SplitDown, cx| guarded("view.splitDown", cx, |cx| split(Edge::Bottom, cx)));
    cx.on_action(|_: &NextTab, cx| guarded("editor.nextTab", cx, |cx| with_store(cx, |s, cx| s.cycle_tab(1, cx))));
    cx.on_action(|_: &PreviousTab, cx| guarded("editor.previousTab", cx, |cx| with_store(cx, |s, cx| s.cycle_tab(-1, cx))));
    cx.on_action(|_: &OpenPreviewHere, cx| open_preview(false, cx));
    cx.on_action(|_: &OpenPreviewToSide, cx| {
        if editor_mode(cx) {
            open_preview(true, cx)
        }
    });
    cx.on_action(|_: &FocusGroup1, cx| guarded("view.focusGroup1", cx, |cx| focus_group(1, cx)));
    cx.on_action(|_: &FocusGroup2, cx| guarded("view.focusGroup2", cx, |cx| focus_group(2, cx)));
    cx.on_action(|_: &FocusGroup3, cx| guarded("view.focusGroup3", cx, |cx| focus_group(3, cx)));
    cx.on_action(|_: &FocusGroup4, cx| guarded("view.focusGroup4", cx, |cx| focus_group(4, cx)));
    cx.on_action(|_: &MoveTabLeft, cx| guarded("view.moveTabLeft", cx, |cx| move_tab(Edge::Left, cx)));
    cx.on_action(|_: &MoveTabRight, cx| guarded("view.moveTabRight", cx, |cx| move_tab(Edge::Right, cx)));
    cx.on_action(|_: &MoveTabUp, cx| guarded("view.moveTabUp", cx, |cx| move_tab(Edge::Top, cx)));
    cx.on_action(|_: &MoveTabDown, cx| guarded("view.moveTabDown", cx, |cx| move_tab(Edge::Bottom, cx)));
    cx.on_action(|_: &OpenRecentWorkspace, cx| {
        guarded("workspace.openRecent", cx, |cx| with_store(cx, |s, cx| s.show_welcome(cx)))
    });
    cx.on_action(|_: &SaveWorkspaceAs, cx| guarded("workspace.saveAs", cx, crate::views::save_as::open));
    cx.on_action(|_: &CloseWorkspace, cx| {
        guarded("workspace.close", cx, |cx| {
            // L'accueil se referme avec le workspace (close_workspace).
            with_store(cx, |s, cx| s.close_workspace(cx).detach())
        })
    });
    cx.on_action(|_: &ExportWorkspace, cx| guarded("workspace.export", cx, |cx| with_store(cx, |s, cx| s.export_workspace(cx))));
    cx.on_action(|_: &ImportWorkspace, cx| guarded("workspace.import", cx, |cx| with_store(cx, |s, cx| s.import_workspace(cx))));

    // Raccourcis propres (ceux du contrat sont posés par la coquille).
    // Écrits comme sous Windows : Cmd remplace Ctrl sous macOS (`inser_ui::keys`).
    use inser_ui::keys::binding;
    let keys = [
        binding("ctrl-shift-v", OpenPreviewHere, None, cx),
        binding("ctrl-k v", OpenPreviewToSide, None, cx),
        binding("ctrl-1", FocusGroup1, None, cx),
        binding("ctrl-2", FocusGroup2, None, cx),
        binding("ctrl-3", FocusGroup3, None, cx),
        binding("ctrl-4", FocusGroup4, None, cx),
        binding("ctrl-k left", MoveTabLeft, None, cx),
        binding("ctrl-k right", MoveTabRight, None, cx),
        binding("ctrl-k up", MoveTabUp, None, cx),
        binding("ctrl-k down", MoveTabDown, None, cx),
    ];
    cx.bind_keys(keys);

    // Palette : ids et titres de commands/builtin.ts.
    command(cx, "file.openFolder", tr("Open folder…", "Ouvrir un dossier…"), Box::new(OpenFolder));
    command(cx, "file.openLocalFolder", tr("Open local folder…", "Ouvrir un dossier local…"), Box::new(OpenLocalFolder));
    command(cx, "workspace.addFolder", tr("Add folder to workspace…", "Ajouter un dossier au workspace…"), Box::new(AddFolder));
    command(cx, "workspace.openRecent", tr("Open recent workspace…", "Ouvrir un workspace récent…"), Box::new(OpenRecentWorkspace));
    command(cx, "workspace.saveAs", tr("Save workspace as…", "Enregistrer le workspace sous…"), Box::new(SaveWorkspaceAs));
    command(cx, "workspace.close", tr("Close workspace", "Fermer le workspace"), Box::new(CloseWorkspace));
    command(cx, "workspace.export", tr("Export workspace…", "Exporter le workspace…"), Box::new(ExportWorkspace));
    command(cx, "workspace.import", tr("Open workspace file…", "Ouvrir un fichier de workspace…"), Box::new(ImportWorkspace));
    command(cx, "file.save", tr("Save", "Enregistrer"), Box::new(Save));
    command(cx, "editor.closeTab", tr("Close tab", "Fermer l'onglet"), Box::new(CloseTab));
    command(cx, "editor.nextTab", tr("Next tab", "Onglet suivant"), Box::new(NextTab));
    command(cx, "editor.previousTab", tr("Previous tab", "Onglet précédent"), Box::new(PreviousTab));
    command(cx, "view.splitRight", tr("Split editor right", "Diviser l'éditeur à droite"), Box::new(SplitRight));
    command(cx, "view.splitDown", tr("Split editor down", "Diviser l'éditeur en bas"), Box::new(SplitDown));
    command(cx, "view.focusGroup1", tr("Editor group 1", "Groupe d'éditeurs 1"), Box::new(FocusGroup1));
    command(cx, "view.focusGroup2", tr("Editor group 2", "Groupe d'éditeurs 2"), Box::new(FocusGroup2));
    command(cx, "view.focusGroup3", tr("Editor group 3", "Groupe d'éditeurs 3"), Box::new(FocusGroup3));
    command(cx, "view.focusGroup4", tr("Editor group 4", "Groupe d'éditeurs 4"), Box::new(FocusGroup4));
    command(cx, "view.moveTabLeft", tr("Move tab left", "Déplacer l'onglet vers la gauche"), Box::new(MoveTabLeft));
    command(cx, "view.moveTabRight", tr("Move tab right", "Déplacer l'onglet vers la droite"), Box::new(MoveTabRight));
    command(cx, "view.moveTabUp", tr("Move tab up", "Déplacer l'onglet vers le haut"), Box::new(MoveTabUp));
    command(cx, "view.moveTabDown", tr("Move tab down", "Déplacer l'onglet vers le bas"), Box::new(MoveTabDown));
    command(cx, "view.closeGroup", tr("Close editor group", "Fermer le groupe d'éditeurs"), Box::new(CloseGroup));
    command(cx, "markdown.openPreview", tr("Markdown: Open preview", "Markdown : ouvrir l'aperçu"), Box::new(OpenPreviewHere));
    command(cx, "markdown.openPreviewToSide", tr("Markdown: Open preview to the right", "Markdown : ouvrir l'aperçu à droite"), Box::new(OpenPreviewToSide));

    // Conditions (`enabled` et `when` de builtin.ts) : la palette masque, les
    // gestionnaires ignorent une commande indisponible.
    Commands::set_enabled(cx, "file.openLocalFolder", |cx| !Hooks::connected_hosts(cx).is_empty());
    Commands::set_enabled(cx, "workspace.openRecent", persistence);
    Commands::set_enabled(cx, "workspace.saveAs", saved_workspace);
    Commands::set_enabled(cx, "workspace.close", workspace_open);
    Commands::set_enabled(cx, "workspace.export", saved_workspace);
    Commands::set_enabled(cx, "workspace.import", persistence);
    Commands::set_enabled(cx, "file.save", has_active_file);
    Commands::set_enabled(cx, "editor.closeTab", has_active);
    Commands::set_enabled(cx, "editor.nextTab", several_tabs);
    Commands::set_enabled(cx, "editor.previousTab", several_tabs);
    Commands::set_enabled(cx, "view.splitRight", has_active);
    Commands::set_enabled(cx, "view.splitDown", has_active);
    Commands::set_enabled(cx, "view.focusGroup1", |cx| editor_mode(cx) && group_count(cx) >= 1);
    Commands::set_enabled(cx, "view.focusGroup2", |cx| editor_mode(cx) && group_count(cx) >= 2);
    Commands::set_enabled(cx, "view.focusGroup3", |cx| editor_mode(cx) && group_count(cx) >= 3);
    Commands::set_enabled(cx, "view.focusGroup4", |cx| editor_mode(cx) && group_count(cx) >= 4);
    for id in ["view.moveTabLeft", "view.moveTabRight", "view.moveTabUp", "view.moveTabDown"] {
        Commands::set_enabled(cx, id, |cx| editor_mode(cx) && has_active(cx));
    }
    Commands::set_enabled(cx, "view.closeGroup", |cx| editor_mode(cx) && several_groups(cx));
    Commands::set_enabled(cx, "markdown.openPreview", active_markdown);
    Commands::set_enabled(cx, "markdown.openPreviewToSide", |cx| editor_mode(cx) && active_markdown(cx));
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_ui::workspace::FileKey;

    fn diff(section: GitSection, added: bool, deleted: bool, orig: Option<&str>) -> OpenDiff {
        OpenDiff {
            file: FileKey::local("C:/repo/src/a.rs"),
            staged: section == GitSection::Staged,
            section: Some(section),
            repo: Some("C:/repo".into()),
            orig_path: orig.map(str::to_string),
            added,
            deleted,
        }
    }

    #[test]
    fn diffs_des_sections_git() {
        let (side, s) = section_diff(&diff(GitSection::Staged, false, false, Some("src/old.rs")), "C:/repo".into()).unwrap();
        assert_eq!(side, DiffSide::Index);
        assert_eq!((s.original, s.modified, s.label.as_str()), (DiffSource::Head("src/old.rs".into()), DiffSource::Index("src/a.rs".into()), "HEAD ↔ index"));
        let (_, s) = section_diff(&diff(GitSection::Staged, true, false, None), "C:/repo".into()).unwrap();
        assert_eq!(s.original, DiffSource::Empty);
        let (side, s) = section_diff(&diff(GitSection::Untracked, false, false, None), "C:/repo".into()).unwrap();
        assert_eq!((side, s.original, s.modified, s.label.as_str()), (DiffSide::Worktree, DiffSource::Empty, DiffSource::File, "new file"));
        let (_, s) = section_diff(&diff(GitSection::Conflicted, false, true, None), "C:/repo".into()).unwrap();
        assert_eq!((s.original, s.modified), (DiffSource::Head("src/a.rs".into()), DiffSource::Empty));
        let (_, s) = section_diff(&diff(GitSection::Unstaged, false, false, None), "C:/repo".into()).unwrap();
        assert_eq!((s.modified, s.label.as_str()), (DiffSource::File, "index ↔ working tree"));
    }
}
