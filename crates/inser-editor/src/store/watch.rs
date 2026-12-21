//! Rafraîchissement en direct (features/live/watch.ts) : une surveillance par racine montée
//! alimente l'explorateur et les fichiers ouverts ; l'état Git des racines donne les
//! teintes de l'explorateur (features/git/store.ts, `decorate`).

use std::path::PathBuf;
use std::time::Duration;

use futures::StreamExt as _;
use gpui_kit::Context;
use inser_core::git::Discovery;
use inser_ui::core::{CoreHandle, sink_channel};
use inser_ui::workspace::FolderStatus;

use super::{EditorStore, StoreEvent, on_core};
use crate::explorer_logic::{Tones, route_watch_event};
use crate::model::Folder;

/// Délai de regroupement des relectures Git.
const GIT_DEBOUNCE_MS: u64 = 300;

impl EditorStore {
    /// Surveille une racine montée (remplace sa surveillance précédente).
    pub(crate) fn start_watch(&mut self, folder: &Folder, cx: &mut Context<Self>) {
        self.stop_watch(folder.id);
        self.next_watch_id = self.next_watch_id.wrapping_add(1);
        let watch = self.next_watch_id;
        self.watches.insert(folder.id, watch);
        let (sink, mut rx) = sink_channel();
        let core = CoreHandle::get(cx);
        let (machine, root) = (folder.machine.clone(), folder.path.clone());
        let m = machine.clone();
        core.runtime().spawn({
            let core = core.clone();
            async move {
                if let Err(e) = inser_core::commands::watch_start(&core.app, watch, m, PathBuf::from(root), sink).await {
                    eprintln!("{}", inser_core::tr_format!("inser: unable to watch folder ({e})", "inser : surveillance impossible ({e})"));
                }
            }
        });
        cx.spawn(async move |this, cx| {
            while let Some(event) = rx.next().await {
                let alive = this
                    .update(cx, |this, cx| {
                        let Some(folder_id) = this.watches.iter().find(|(_, w)| **w == watch).map(|(id, _)| *id) else {
                            return false;
                        };
                        let routed = route_watch_event(&machine, &event.paths, event.rescan);
                        if routed.rescan || !routed.files.is_empty() {
                            let files = (!routed.rescan).then(|| routed.files.clone());
                            this.refresh_dirs(files.as_deref(), cx);
                            this.check_disk(files, cx);
                        }
                        this.refresh_git(folder_id, cx);
                        true
                    })
                    .unwrap_or(false);
                if !alive {
                    break;
                }
            }
        })
        .detach();
    }

    pub(crate) fn stop_watch(&mut self, folder: i64) {
        if let Some(watch) = self.watches.remove(&folder) {
            inser_core::commands::watch_stop(&self.core.app, watch);
        }
    }

    /// Relit l'état Git d'une racine (regroupé), puis recalcule les teintes.
    pub fn refresh_git(&mut self, folder: i64, cx: &mut Context<Self>) {
        let Some(f) = self.folder_by_id(folder).filter(|f| f.status == FolderStatus::Mounted).cloned() else {
            return;
        };
        let core = CoreHandle::get(cx);
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(GIT_DEBOUNCE_MS)).await;
            let (m, root) = (f.machine.clone(), f.path.clone());
            let statuses = on_core(&core, move |c| async move {
                let mut out = Vec::new();
                if let Ok(Discovery::Repos { repos }) =
                    inser_core::commands::git_discover(&c.app, m.clone(), PathBuf::from(&root)).await
                {
                    for repo in repos {
                        if let Ok(s) = inser_core::commands::git_status(&c.app, m.clone(), PathBuf::from(&repo.root)).await {
                            out.push((m.clone(), s));
                        }
                    }
                }
                out
            })
            .await
            .unwrap_or_default();
            this.update(cx, |this, cx| {
                if this.folder_by_id(folder).is_none() {
                    return;
                }
                this.git.insert(folder, statuses);
                this.tones = Tones::decorate(this.git.values().flatten().map(|(m, s)| (m.as_str(), s)));
                cx.emit(StoreEvent::GitChanged);
                cx.notify();
            })
            .ok();
        });
        self.git_tasks.insert(folder, task);
    }

    /// Retour dans la fenêtre : Git et les fichiers ouverts ont pu changer ailleurs.
    pub fn window_activated(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<i64> = self.folders.iter().filter(|f| f.status == FolderStatus::Mounted).map(|f| f.id).collect();
        if ids.is_empty() {
            return;
        }
        for id in ids {
            self.refresh_git(id, cx);
        }
        self.check_disk(None, cx);
    }
}
