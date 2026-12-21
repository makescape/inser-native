//! Rafraîchissement en direct (features/live/route.ts, watch.ts) : les racines montées,
//! démontées ou retirées alimentent Git, la recherche et l'ouverture rapide ; une
//! surveillance par racine montée tient à jour l'état Git et la liste des fichiers.
//! (L'explorateur et les fichiers ouverts ont la leur, chez inser-editor.)

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};

use futures::StreamExt;
use gpui_kit::{App, Global};
use inser_core::tr_format;
use inser_core::backend::WatchEvent;
use inser_ui::core::CoreHandle;
use inser_ui::workspace::{FileKey, Folder, FolderId, FolderStatus, WorkspaceEvent, WorkspaceHandle};

use crate::git::GitHandle;
use crate::palette::file_index::FileIndexHandle;
use crate::search::SearchHandle;

/// Identifiants des surveillances : une plage propre au workbench (le backend les partage).
static NEXT_WATCH_ID: AtomicU32 = AtomicU32::new(0x5742_0000);

/// Événement de surveillance routé vers les fichiers.
#[derive(Clone, Debug, PartialEq)]
pub struct RoutedEvent {
    /// Fichiers changés, hors `.git`, sur la machine du dossier surveillé.
    pub files: Vec<FileKey>,
    /// Tout est à relire (événements perdus, débordement…).
    pub rescan: bool,
    /// Un dossier `.git` est apparu ou a disparu : la découverte des dépôts change.
    pub git_dir_changed: bool,
}

fn segments(path: &str) -> impl Iterator<Item = &str> {
    path.split(['/', '\\'])
}

fn is_git_internal(path: &str) -> bool {
    segments(path).skip(1).any(|s| s == ".git")
}

fn is_git_dir(path: &str) -> bool {
    path.ends_with("/.git") || path.ends_with("\\.git")
}

/// `event.paths` sont des chemins de `machine`, celle du dossier surveillé.
pub fn route_watch_event(machine: &str, event: &WatchEvent) -> RoutedEvent {
    RoutedEvent {
        files: event
            .paths
            .iter()
            .filter(|p| !is_git_internal(p))
            .map(|p| FileKey { machine: machine.to_string(), path: p.clone() })
            .collect(),
        rescan: event.rescan,
        git_dir_changed: event.paths.iter().any(|p| is_git_dir(p)),
    }
}

/// Racine montée : son identité pour les surveillances.
#[derive(Clone, Debug, PartialEq)]
struct Mounted {
    machine: String,
    path: String,
}

/// Une surveillance par racine montée ; `ticket` distingue deux démarrages.
#[derive(Default)]
struct Live {
    mounted: HashMap<FolderId, Mounted>,
    watches: HashMap<FolderId, u32>,
}

impl Global for Live {}

pub fn init(cx: &mut App) {
    cx.set_global(Live::default());
    if !cx.has_global::<WorkspaceHandle>() {
        return;
    }
    let ws = WorkspaceHandle::get(cx);
    cx.subscribe(&ws, |ws, ev: &WorkspaceEvent, cx| match ev {
        WorkspaceEvent::FoldersChanged => {
            let folders = ws.read(cx).folders.clone();
            folders_changed(&folders, cx);
        }
        WorkspaceEvent::ActiveFileChanged => {
            let git = GitHandle::get(cx);
            git.update(cx, |g, cx| g.active_file_changed(cx));
        }
        _ => {}
    })
    .detach();
    let folders = ws.read(cx).folders.clone();
    folders_changed(&folders, cx);
}

/// Compare les racines montées à celles d'avant : montées, démontées, déplacées.
fn folders_changed(folders: &[Folder], cx: &mut App) {
    let now: HashMap<FolderId, Mounted> = folders
        .iter()
        .filter(|f| f.status == FolderStatus::Mounted)
        .map(|f| (f.id, Mounted { machine: f.root.machine.clone(), path: f.root.path.clone() }))
        .collect();
    let before = std::mem::take(&mut cx.global_mut::<Live>().mounted);
    let unmounted: Vec<FolderId> =
        before.iter().filter(|(id, m)| now.get(id) != Some(m)).map(|(id, _)| *id).collect();
    let mounted: Vec<FolderId> = now.iter().filter(|(id, m)| before.get(id) != Some(m)).map(|(id, _)| *id).collect();
    cx.global_mut::<Live>().mounted = now.clone();

    let git = GitHandle::get(cx);
    let index = FileIndexHandle::get(cx);
    for id in &unmounted {
        git.update(cx, |g, cx| g.forget_folder(*id, cx));
        index.update(cx, |i, cx| i.drop_folder(*id, cx));
        stop_watch(*id, cx);
    }
    for id in &mounted {
        git.update(cx, |g, cx| g.discover(Some(*id), cx));
        if let Some(m) = now.get(id) {
            start_watch(*id, m.clone(), cx);
        }
    }
    let search = SearchHandle::get(cx);
    search.update(cx, |s, cx| s.folders_changed(cx));
}

fn stop_watch(folder_id: FolderId, cx: &mut App) {
    let Some(id) = cx.global_mut::<Live>().watches.remove(&folder_id) else { return };
    if cx.has_global::<CoreHandle>() {
        inser_core::commands::watch_stop(&CoreHandle::get(cx).app, id);
    }
}

fn start_watch(folder_id: FolderId, folder: Mounted, cx: &mut App) {
    stop_watch(folder_id, cx);
    if !cx.has_global::<CoreHandle>() {
        return;
    }
    let id = NEXT_WATCH_ID.fetch_add(1, Ordering::Relaxed);
    cx.global_mut::<Live>().watches.insert(folder_id, id);
    let index = FileIndexHandle::get(cx);
    index.update(cx, |i, _| i.set_watched(folder_id, false));
    let (sink, mut rx) = inser_ui::core::sink_channel::<WatchEvent>();
    let (machine, path) = (folder.machine.clone(), folder.path.clone());
    let started = inser_ui::core::run(cx, move |c| async move {
        inser_core::commands::watch_start(&c.app, id, machine, path.into(), sink).await.map_err(|e| e.to_string())
    });
    let current = move |cx: &App| cx.global::<Live>().watches.get(&folder_id) == Some(&id);
    cx.spawn(async move |cx| {
        match started.await {
            Err(e) => {
                // Sans surveillance, l'ouverture rapide recharge la liste de cette racine à chaque fois.
                eprintln!("{}", tr_format!("inser: could not watch {} ({e})", "inser : surveillance de {} impossible ({e})", folder.path));
                cx.update(|cx| {
                    if current(cx) {
                        cx.global_mut::<Live>().watches.remove(&folder_id);
                    }
                });
                return;
            }
            Ok(()) => {
                let still = cx.update(|cx| {
                    let still = current(cx);
                    if still {
                        let index = FileIndexHandle::get(cx);
                        index.update(cx, |i, _| i.set_watched(folder_id, true));
                    } else {
                        // Arrêtée ou remplacée pendant le démarrage.
                        inser_core::commands::watch_stop(&CoreHandle::get(cx).app, id);
                    }
                    still
                });
                if !still {
                    return;
                }
            }
        }
        while let Some(event) = rx.next().await {
            let alive = cx.update(|cx| {
                if !current(cx) {
                    return false;
                }
                on_event(folder_id, &folder.machine, &event, cx);
                true
            });
            if !alive {
                return;
            }
        }
    })
    .detach();
}

fn on_event(folder_id: FolderId, machine: &str, event: &WatchEvent, cx: &mut App) {
    let routed = route_watch_event(machine, event);
    let all = routed.rescan;
    if all || !routed.files.is_empty() {
        // Palette ouverte : la liste se met à jour sous les yeux de l'utilisateur.
        let eager = crate::palette::is_open(cx);
        let index = FileIndexHandle::get(cx);
        index.update(cx, |i, cx| i.mark_stale(folder_id, eager, cx));
    }
    let git = GitHandle::get(cx);
    // Un dépôt créé (ou supprimé) change la découverte, pas seulement l'état.
    if all || routed.git_dir_changed {
        git.update(cx, |g, cx| g.discover(Some(folder_id), cx));
    } else {
        git.update(cx, |g, cx| g.schedule_refresh(Some(folder_id), cx));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn route_hors_git_et_dossier_git() {
        let ev = WatchEvent {
            paths: vec!["/r/src/a.rs".into(), "/r/.git/index".into(), "/r/.git".into(), "C:\\r\\.git\\HEAD".into()],
            rescan: false,
        };
        let routed = route_watch_event("local", &ev);
        assert_eq!(routed.files, vec![FileKey { machine: "local".into(), path: "/r/src/a.rs".into() }]);
        assert!(routed.git_dir_changed);
        assert!(!routed.rescan);
        let ev = WatchEvent { paths: vec!["/r/.github/x.yml".into()], rescan: true };
        let routed = route_watch_event("ssh:u@h:22", &ev);
        assert_eq!(routed.files.len(), 1);
        assert!(!routed.git_dir_changed);
        assert!(routed.rescan);
    }
}
