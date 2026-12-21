//! Listes de fichiers de l'ouverture rapide (features/palette/fileIndex.ts) : un index par
//! racine montée, gardé tant que la surveillance de la racine le tient à jour.

use std::collections::HashMap;

use gpui_kit::{App, AppContext, Context, Entity, Global};
use inser_ui::workspace::FolderId;

use crate::git::model::mounted_folders;

pub struct FileList {
    pub folder_id: FolderId,
    pub machine: String,
    pub root: String,
    /// Chemins relatifs à la racine, séparés par `/`, triés.
    pub files: Vec<String>,
    pub truncated: bool,
}

/// État de l'index d'une racine.
#[derive(Default)]
pub struct IndexSlot {
    pub index: Option<std::rc::Rc<FileList>>,
    pub loading: bool,
    pub error: Option<String>,
    /// La liste ne reflète plus le disque (fichiers créés, supprimés…).
    pub stale: bool,
    /// Vrai tant que la surveillance de la racine fonctionne.
    pub watched: bool,
    request: u64,
}

#[derive(Default)]
pub struct FileIndex {
    pub slots: HashMap<FolderId, IndexSlot>,
    next_request: u64,
}

pub struct FileIndexHandle(pub Entity<FileIndex>);

impl Global for FileIndexHandle {}

impl FileIndexHandle {
    pub fn get(cx: &mut App) -> Entity<FileIndex> {
        if !cx.has_global::<FileIndexHandle>() {
            let index = cx.new(|_| FileIndex::default());
            cx.set_global(FileIndexHandle(index));
        }
        cx.global::<FileIndexHandle>().0.clone()
    }
}

impl FileIndex {
    /// Recharge la liste d'une racine ; l'ancienne reste utilisable pendant le chargement.
    pub fn refresh(&mut self, folder_id: FolderId, cx: &mut Context<Self>) {
        let Some(folder) = mounted_folders(cx).into_iter().find(|f| f.id == folder_id) else { return };
        self.next_request += 1;
        let request = self.next_request;
        let (machine, root) = (folder.root.machine.clone(), folder.root.path.clone());
        let slot = self.slots.entry(folder_id).or_default();
        // Même dossier sur une autre machine (reconnexion) : l'ancienne liste ne vaut plus.
        if slot.index.as_ref().is_some_and(|i| i.machine != machine || i.root != root) {
            slot.index = None;
        }
        slot.loading = true;
        slot.error = None;
        slot.stale = false;
        slot.request = request;
        cx.notify();
        let (m, r) = (machine.clone(), root.clone());
        let fut = inser_ui::core::run(cx, move |c| async move {
            inser_core::commands::fs_list_files(&c.app, m, r.into()).await.map_err(|e| e.to_string())
        });
        cx.spawn(async move |this, cx| {
            let result = fut.await;
            let _ = this.update(cx, |index, cx| {
                let Some(slot) = index.slots.get_mut(&folder_id) else { return };
                if slot.request != request {
                    return;
                }
                slot.loading = false;
                match result {
                    Ok(list) => {
                        let mut files = list.files;
                        files.sort();
                        slot.index = Some(std::rc::Rc::new(FileList { folder_id, machine, root, files, truncated: list.truncated }));
                    }
                    Err(e) => slot.error = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Recharge, pour chaque racine montée, la liste manquante, périmée ou non surveillée.
    pub fn ensure_all(&mut self, cx: &mut Context<Self>) {
        for folder in mounted_folders(cx) {
            let slot = self.slots.get(&folder.id);
            if slot.is_some_and(|s| s.loading) {
                continue;
            }
            let current = slot
                .and_then(|s| s.index.as_ref())
                .is_some_and(|i| i.machine == folder.root.machine && i.root == folder.root.path);
            let fresh = slot.is_some_and(|s| !s.stale && s.watched);
            if !current || !fresh {
                self.refresh(folder.id, cx);
            }
        }
    }

    /// Signale un changement sur le disque ; recharge tout de suite si `eager`.
    pub fn mark_stale(&mut self, folder_id: FolderId, eager: bool, cx: &mut Context<Self>) {
        let Some(slot) = self.slots.get_mut(&folder_id).filter(|s| s.index.is_some()) else { return };
        slot.stale = true;
        if eager {
            self.refresh(folder_id, cx);
        }
    }

    pub fn set_watched(&mut self, folder_id: FolderId, watched: bool) {
        self.slots.entry(folder_id).or_default().watched = watched;
    }

    /// Racine démontée ou retirée : son index est oublié.
    pub fn drop_folder(&mut self, folder_id: FolderId, cx: &mut Context<Self>) {
        if self.slots.remove(&folder_id).is_some() {
            cx.notify();
        }
    }
}
