//! Dossiers et workspaces : ouvrir, ajouter, retirer, réordonner, localiser, monter
//! (local et distant), workspaces enregistrés (stores/workspace.ts, workspaces.ts).

use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::time::Duration;

use gpui_kit::{AppContext, Context, PathPromptOptions, Task};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_core::store::{StoreError, WorkspaceData};
use inser_core::workspaces as db;
use inser_ui::core::CoreHandle;
use inser_ui::hooks::{ConnectOutcome, Hooks};
use inser_ui::workspace::{FileKey, FolderEvent, FolderStatus, LOCAL_MACHINE};

use super::{EditorStore, StoreEvent, WorkspaceInfo, on_core};
use crate::model::{
    Folder, FolderKind, FolderSpec, OpenView, PendingTab, TabKey, TabKind, folder_from_row, folder_id_changes,
    make_folder, place_restored, relocated_tabs, same_folder, spec_to_stored, stored_folder,
};
use crate::paths::{base_name, is_inside, parent_key, rebase_path, root_of};
use crate::recents::{import_error_message, store_warning_text, with_extension};

/// Ce que fait le dossier choisi : il remplace le workspace, ou s'y ajoute.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickMode {
    Alone,
    Add,
}

const HIGHLIGHT_MS: u64 = 1600;

impl EditorStore {
    /// Appel à la base : `None` si elle est indisponible (persistance coupée, sans message)
    /// ou en échec (message).
    pub(crate) fn persist<T>(&mut self, result: Result<T, StoreError>, cx: &mut Context<Self>) -> Option<T> {
        match result {
            Ok(v) => Some(v),
            Err(StoreError::Unavailable(_)) => {
                self.persistence = false;
                None
            }
            Err(e) => {
                self.show_error(tr_format!("Workspace not saved: {e}", "Workspace non enregistré : {e}"), cx);
                None
            }
        }
    }

    // --- Démarrage et récents --------------------------------------------------------

    /// Démarrage : état de la base, puis le dernier workspace ouvert, sinon l'accueil.
    pub fn startup(&mut self, cx: &mut Context<Self>) {
        let core = CoreHandle::get(cx);
        let status = db::store_status(&core.app);
        self.persistence = status.ok;
        if let Some(w) = status.warning {
            self.warning = Some(store_warning_text(&w));
        }
        let last = if status.ok { db::workspace_last(&core.app).ok().flatten() } else { None };
        match last {
            Some(id) => {
                let task = self.open_workspace(id, true, cx);
                cx.spawn(async move |this, cx| {
                    task.await;
                    this.update(cx, |this, cx| {
                        this.starting = false;
                        this.refresh_recents(cx);
                    })
                    .ok();
                })
                .detach();
            }
            None => {
                self.starting = false;
                self.refresh_recents(cx);
            }
        }
    }

    pub fn refresh_recents(&mut self, cx: &mut Context<Self>) {
        if !self.persistence {
            self.recents.clear();
        } else {
            let core = CoreHandle::get(cx);
            self.recents = db::workspace_list(&core.app).unwrap_or_default();
            // Sans titre et sans dossier : rien à rouvrir. VS Code n'en garde pas non plus.
            self.recents.retain(|w| w.workspace.name.is_some() || !w.folders.is_empty());
        }
        cx.notify();
    }

    /// Oublie un workspace (base seulement, aucun fichier de projet touché).
    pub fn remove_recent(&mut self, id: i64, cx: &mut Context<Self>) {
        if self.info.as_ref().and_then(|i| i.id) == Some(id) {
            return;
        }
        let core = CoreHandle::get(cx);
        if let Err(e) = db::workspace_delete(&core.app, id) {
            self.show_error(tr_format!("Unable to delete: {e}", "Suppression impossible : {e}"), cx);
        }
        self.refresh_recents(cx);
    }

    pub fn show_welcome(&mut self, cx: &mut Context<Self>) {
        self.welcome_open = true;
        self.refresh_recents(cx);
    }

    pub fn hide_welcome(&mut self, cx: &mut Context<Self>) {
        self.welcome_open = false;
        cx.notify();
    }

    /// Ouvre un workspace récent ; l'accueil se referme s'il a été ouvert.
    pub fn open_recent(&mut self, id: i64, prepared: bool, cx: &mut Context<Self>) {
        if self.info.as_ref().and_then(|i| i.id) == Some(id) {
            self.hide_welcome(cx);
            return;
        }
        let task = self.open_workspace(id, prepared, cx);
        cx.spawn(async move |this, cx| {
            let ok = task.await;
            this.update(cx, |this, cx| {
                if ok {
                    this.welcome_open = false;
                }
                this.refresh_recents(cx);
            })
            .ok();
        })
        .detach();
    }

    // --- Ouvrir, fermer --------------------------------------------------------------

    /// Choisit un dossier local (dialogue du système) : l'ouvre seul, ou l'ajoute.
    pub fn pick_folder(&mut self, mode: PickMode, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(tr("Open folder", "Ouvrir un dossier").into()),
        });
        cx.spawn(async move |this, cx| {
            let picked = match rx.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                Ok(Err(e)) => {
                    this.update(cx, |this, cx| this.show_error(e.to_string(), cx)).ok();
                    None
                }
                _ => None,
            };
            let Some(path) = picked else { return };
            let spec = FolderSpec::Local { path: path.to_string_lossy().into_owned() };
            this.update(cx, |this, cx| match mode {
                PickMode::Add => this.add_folder(spec, cx).detach(),
                PickMode::Alone => this.open_folder_alone(spec, cx).detach(),
            })
            .ok();
        })
        .detach();
    }

    /// Remplace le workspace par un workspace sans titre de ce seul dossier. Faux si
    /// l'utilisateur a refusé d'abandonner ses modifications.
    pub fn open_folder_alone(&mut self, spec: FolderSpec, cx: &mut Context<Self>) -> Task<bool> {
        let confirm = self.confirm_discard(tr("Open folder", "Ouvrir un dossier"), cx);
        cx.spawn(async move |this, cx| {
            if !confirm.await {
                return false;
            }
            let Ok(task) = this.update(cx, |this, cx| {
                this.flush_session(cx);
                let core = CoreHandle::get(cx);
                // Un sans-titre de mêmes dossiers est rouvert avec son état.
                let created = if this.persistence {
                    let r = db::workspace_create(&core.app, None, vec![spec_to_stored(&spec)]);
                    this.persist(r, cx)
                } else {
                    None
                };
                match created {
                    Some(data) => {
                        let machine = match &spec {
                            FolderSpec::Ssh { machine, .. } => machine.clone(),
                            FolderSpec::Local { .. } => None,
                        };
                        this.enter(data, vec![machine], cx)
                    }
                    None => {
                        let id = this.next_local_id;
                        this.next_local_id -= 1;
                        let folder = make_folder(&spec, id);
                        this.replace_workspace(Some(WorkspaceInfo { id: None, name: None }), vec![folder], None, cx);
                        this.mount_folder(id, cx)
                    }
                }
            }) else {
                return false;
            };
            task.await;
            true
        })
    }

    /// Ouvre un workspace enregistré : l'état courant est enregistré, puis ses dossiers
    /// montés en parallèle et son état restauré au fil des montages. Faux si refusé ou
    /// illisible. `prepared` : confirmation et enregistrement déjà faits.
    pub fn open_workspace(&mut self, id: i64, prepared: bool, cx: &mut Context<Self>) -> Task<bool> {
        let confirm = if prepared { Task::ready(true) } else { self.confirm_discard(tr("Open workspace", "Ouvrir un workspace"), cx) };
        cx.spawn(async move |this, cx| {
            if !confirm.await {
                return false;
            }
            let Ok(task) = this.update(cx, |this, cx| {
                if !prepared {
                    this.flush_session(cx);
                }
                let core = CoreHandle::get(cx);
                match db::workspace_load(&core.app, id) {
                    Ok(data) => Some(this.enter(data, Vec::new(), cx)),
                    Err(e) => {
                        if matches!(e, StoreError::Unavailable(_)) {
                            this.persistence = false;
                        }
                        // Le workspace courant reste ouvert, inchangé.
                        this.show_error(tr_format!("Unable to open workspace: {e}", "Ouverture du workspace impossible : {e}"), cx);
                        None
                    }
                }
            }) else {
                return false;
            };
            match task {
                Some(task) => {
                    task.await;
                    true
                }
                None => false,
            }
        })
    }

    /// Nomme le workspace ouvert ; vide : « sans titre ».
    pub fn save_as(&mut self, name: &str, cx: &mut Context<Self>) -> bool {
        let Some(id) = self.info.as_ref().and_then(|i| i.id) else { return false };
        let clean = Some(name.trim().to_string()).filter(|n| !n.is_empty());
        let core = CoreHandle::get(cx);
        let r = db::workspace_rename(&core.app, id, clean.clone());
        if self.persist(r, cx).is_none() {
            return false;
        }
        self.info = Some(WorkspaceInfo { id: Some(id), name: clean });
        self.refresh_recents(cx);
        true
    }

    /// Ferme le workspace ; faux si l'utilisateur a refusé.
    pub fn close_workspace(&mut self, cx: &mut Context<Self>) -> Task<bool> {
        let confirm = self.confirm_discard(tr("Close workspace", "Fermer le workspace"), cx);
        cx.spawn(async move |this, cx| {
            if !confirm.await {
                return false;
            }
            this.update(cx, |this, cx| {
                this.flush_session(cx);
                this.replace_workspace(None, Vec::new(), None, cx);
                let core = CoreHandle::get(cx);
                let r = db::workspace_set_last(&core.app, None);
                this.persist(r, cx);
                this.welcome_open = false;
                this.refresh_recents(cx);
            })
            .is_ok()
        })
    }

    /// Exporte le workspace (`.inser-workspace`), à côté du premier dossier local.
    pub fn export_workspace(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.info.as_ref().and_then(|i| i.id) else { return };
        let labels: Vec<String> = self.folders.iter().map(|f| f.label.clone()).collect();
        let name = crate::recents::export_file_name(self.info.as_ref().and_then(|i| i.name.as_deref()), &labels);
        let dir = self
            .folders
            .iter()
            .find(|f| f.kind == FolderKind::Local)
            .map(|f| PathBuf::from(crate::paths::parent_path(&f.path)))
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_default();
        let rx = cx.prompt_for_new_path(&dir, Some(&name));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = rx.await else { return };
            let file = PathBuf::from(with_extension(&path.to_string_lossy()));
            this.update(cx, |this, cx| {
                let core = CoreHandle::get(cx);
                if let Err(e) = db::workspace_export(&core.app, id, file) {
                    this.show_error(tr_format!("Unable to export: {e}", "Export impossible : {e}"), cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Ouvre un fichier `.inser-workspace` : un échec laisse le workspace courant ouvert.
    pub fn import_workspace(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr("Open workspace file", "Ouvrir un fichier de workspace").into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let Some(file) = paths.into_iter().next() else { return };
            let Ok(confirm) = this.update(cx, |this, cx| this.confirm_discard(tr("Open workspace file", "Ouvrir un fichier de workspace"), cx)) else {
                return;
            };
            if !confirm.await {
                return;
            }
            this.update(cx, |this, cx| {
                // Enregistré maintenant, pas après l'import (il écraserait l'état importé).
                this.flush_session(cx);
                let core = CoreHandle::get(cx);
                match db::workspace_import(&core.app, file) {
                    Ok(id) => this.open_recent(id, true, cx),
                    Err(e) => this.show_error(import_error_message(&e), cx),
                }
            })
            .ok();
        })
        .detach();
    }

    /// Remplace le workspace (ouverture, fermeture) ; `session` : état enregistré à
    /// restaurer au fil des montages.
    pub(crate) fn replace_workspace(
        &mut self,
        info: Option<WorkspaceInfo>,
        folders: Vec<Folder>,
        session: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let previous = std::mem::take(&mut self.folders);
        self.epoch += 1;
        self.mount_seq.clear();
        self.clear_buffers(cx);
        self.disk_text.clear();
        self.saves = Default::default();
        self.compares = Default::default();
        self.info = info;
        self.folders = folders.clone();
        self.children.clear();
        self.expanded.clear();
        self.g = crate::model::Groups::default();
        self.notices.clear();
        self.pending.clear();
        self.highlight = None;
        self.tones = Default::default();
        self.git.clear();
        self.git_tasks.clear();
        // Avant tout montage et toute sauvegarde : l'état enregistré est repris.
        self.begin_session(session, &folders, cx);
        // Le workspace s'affiche tout de suite, ses dossiers en montage (connexions SSH
        // comprises) : l'accueil n'attend pas.
        self.starting = false;
        for folder in &previous {
            self.emit_unmounted_removed(folder, cx);
        }
        self.release_unused(previous.iter().map(|f| f.machine.clone()).collect(), cx);
        cx.notify();
    }

    /// Affiche un workspace lu dans la base, puis monte tous ses dossiers en parallèle.
    /// `machines` : machine déjà rattachée d'un dossier SSH, par position.
    pub(crate) fn enter(&mut self, data: WorkspaceData, machines: Vec<Option<String>>, cx: &mut Context<Self>) -> Task<()> {
        let folders: Vec<Folder> = data
            .folders
            .iter()
            .enumerate()
            .map(|(i, row)| {
                let mut f = folder_from_row(row);
                if f.kind == FolderKind::Ssh
                    && let Some(Some(m)) = machines.get(i)
                {
                    f.machine = m.clone();
                }
                f
            })
            .collect();
        let info = WorkspaceInfo { id: Some(data.workspace.id), name: data.workspace.name.clone() };
        self.replace_workspace(Some(info), folders.clone(), data.session.clone(), cx);
        let tasks: Vec<Task<()>> = folders.iter().map(|f| self.mount_folder(f.id, cx)).collect();
        cx.spawn(async move |_, _| {
            futures::future::join_all(tasks).await;
        })
    }

    /// Ferme les machines SSH qui ne servent plus à aucune racine.
    pub(crate) fn release_unused(&mut self, machines: Vec<String>, cx: &mut Context<Self>) {
        let mut seen = HashSet::new();
        for machine in machines {
            if machine == LOCAL_MACHINE || !seen.insert(machine.clone()) || self.folders.iter().any(|f| f.machine == machine) {
                continue;
            }
            let has_releaser = cx.try_global::<Hooks>().is_some_and(|h| h.releaser.is_some());
            if has_releaser {
                Hooks::release(&machine, cx);
            } else {
                let core = CoreHandle::get(cx);
                inser_core::remote::machine_release(&core.app, machine);
            }
        }
    }

    // --- Liste des dossiers ----------------------------------------------------------

    /// Enregistre la liste des dossiers puis donne aux dossiers l'id de leur ligne.
    /// Rend les ids remplacés (ancien → nouveau).
    pub(crate) fn save_folders(&mut self, cx: &mut Context<Self>) -> BTreeMap<i64, i64> {
        let Some(id) = self.info.as_ref().and_then(|i| i.id) else { return BTreeMap::new() };
        if !self.persistence {
            return BTreeMap::new();
        }
        let core = CoreHandle::get(cx);
        let specs = self.folders.iter().map(|f| stored_folder(f.kind, &f.path, f.remote.as_ref())).collect();
        let sent: Vec<i64> = self.folders.iter().map(|f| f.id).collect();
        let r = db::workspace_set_folders(&core.app, id, specs);
        let Some(rows) = self.persist(r, cx) else { return BTreeMap::new() };
        if rows.len() != sent.len() {
            return BTreeMap::new();
        }
        let row_ids: Vec<i64> = rows.iter().map(|r| r.id).collect();
        let ids = folder_id_changes(&sent, &row_ids, &sent);
        if !ids.is_empty() {
            self.reassign_folder_ids(&ids, cx);
        }
        ids
    }

    /// Remplace des ids de dossiers (`ancien → nouveau`).
    pub(crate) fn reassign_folder_ids(&mut self, ids: &BTreeMap<i64, i64>, cx: &mut Context<Self>) {
        let map = |id: i64| *ids.get(&id).unwrap_or(&id);
        for (from, to) in ids {
            if let Some(seq) = self.mount_seq.remove(from) {
                self.mount_seq.insert(*to, seq);
            }
            if let Some(w) = self.watches.remove(from) {
                self.watches.insert(*to, w);
            }
            if let Some(g) = self.git.remove(from) {
                self.git.insert(*to, g);
            }
        }
        for f in &mut self.folders {
            f.id = map(f.id);
        }
        self.pending = std::mem::take(&mut self.pending).into_iter().map(|(id, t)| (map(id), t)).collect();
        self.highlight = self.highlight.map(map);
        self.collapsed_roots = self.collapsed_roots.iter().map(|id| map(*id)).collect();
        self.remap_session(ids, cx);
        for (from, to) in ids {
            if from != to {
                self.emit_folder(FolderEvent::Renumbered { from: *from as u64, to: *to as u64 }, cx);
            }
        }
        cx.notify();
    }

    /// Ajoute une racine et rend son id ; un doublon n'est pas ajouté : la racine
    /// existante est mise en évidence.
    pub fn add_folder(&mut self, spec: FolderSpec, cx: &mut Context<Self>) -> Task<i64> {
        let folder = make_folder(&spec, self.next_local_id);
        if let Some(twin) = self.folders.iter().find(|f| same_folder(f, &folder)) {
            let id = twin.id;
            self.highlight_folder(id, cx);
            return Task::ready(id);
        }
        // Rien d'ouvert, ou un workspace sans titre encore vide : c'est une ouverture.
        let blank = self.info.as_ref().is_none_or(|i| i.name.is_none() && self.folders.is_empty() && self.g.files.is_empty());
        if blank {
            let task = self.open_folder_alone(spec, cx);
            return cx.spawn(async move |this, cx| {
                task.await;
                this.read_with(cx, |this, _| this.folders.first().map(|f| f.id).unwrap_or(0)).unwrap_or(0)
            });
        }
        self.next_local_id -= 1;
        let local = folder.id;
        self.folders.push(folder);
        // L'id de la base est connu avant le montage.
        let id = *self.save_folders(cx).get(&local).unwrap_or(&local);
        cx.notify();
        if self.folder_by_id(id).is_none() {
            return Task::ready(id);
        }
        let task = self.mount_folder(id, cx);
        cx.spawn(async move |_, _| {
            task.await;
            id
        })
    }

    /// Le dernier dossier d'un workspace sans titre se ferme : l'éditeur passe à un workspace vide, comme VS
    /// Code (`createAndEnterWorkspace([])`). Celui qu'il quitte garde son dossier, ses onglets et sa
    /// disposition, et revient tel quel quand on rouvre le dossier. Faux si la base ne peut pas le garder.
    fn leave_for_empty(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.persistence || self.info.as_ref().is_none_or(|i| i.id.is_none() || i.name.is_some()) {
            return false;
        }
        self.flush_session(cx);
        let core = CoreHandle::get(cx);
        let created = db::workspace_create(&core.app, None, Vec::new());
        let Some(empty) = self.persist(created, cx) else { return false };
        // Sans état à restaurer : les panneaux restent où ils sont.
        self.replace_workspace(Some(WorkspaceInfo { id: Some(empty.workspace.id), name: None }), Vec::new(), None, cx);
        self.refresh_recents(cx);
        true
    }

    /// Retire des racines, avec une seule confirmation ; faux si refusé.
    pub fn remove_folders(&mut self, ids: Vec<i64>, cx: &mut Context<Self>) -> Task<bool> {
        let wanted: HashSet<i64> = ids.into_iter().collect();
        let removed: Vec<Folder> = self.folders.iter().filter(|f| wanted.contains(&f.id)).cloned().collect();
        if removed.is_empty() {
            return Task::ready(true);
        }
        let remaining: Vec<Folder> = self.folders.iter().filter(|f| !wanted.contains(&f.id)).cloned().collect();
        let orphan = move |file: &FileKey| root_of(file, &removed).is_some() && root_of(file, &remaining).is_none();
        let closing: Vec<TabKey> = self.g.tabs_of().into_iter().filter(|t| orphan(t.file())).map(|t| t.key.clone()).collect();
        let dirty = closing.iter().any(|k| self.g.files.get(k).is_some_and(|t| t.dirty));
        let confirm = if dirty {
            let names: Vec<String> = self.folders.iter().filter(|f| wanted.contains(&f.id)).map(|f| tr_format!("“{}”", "« {} »", f.label)).collect();
            self.confirm(
                tr("Remove from workspace", "Retirer du workspace"),
                &tr_format!(
                    "Some files in {} have unsaved changes. Remove anyway?",
                    "Des fichiers de {} ont des modifications non enregistrées. Retirer quand même ?", names.join(", ")),
                cx,
            )
        } else {
            Task::ready(true)
        };
        cx.spawn(async move |this, cx| {
            if !confirm.await {
                return false;
            }
            this.update(cx, |this, cx| {
                let removed: Vec<Folder> = this.folders.iter().filter(|f| wanted.contains(&f.id)).cloned().collect();
                let remaining: Vec<Folder> = this.folders.iter().filter(|f| !wanted.contains(&f.id)).cloned().collect();
                if remaining.is_empty() && this.leave_for_empty(cx) {
                    return;
                }
                let orphan = |file: &FileKey| root_of(file, &removed).is_some() && root_of(file, &remaining).is_none();
                let closing: HashSet<TabKey> =
                    this.g.tabs_of().into_iter().filter(|t| orphan(t.file())).map(|t| t.key.clone()).collect();
                this.drop_tabs(&closing, true, cx);
                for f in &removed {
                    this.mount_seq.remove(&f.id);
                    this.pending.remove(&f.id);
                }
                this.children.retain(|k, _| !orphan(k));
                this.expanded.retain(|k, _| !orphan(k));
                this.folders.retain(|f| !wanted.contains(&f.id));
                if this.highlight.is_some_and(|h| wanted.contains(&h)) {
                    this.highlight = None;
                }
                this.prune_empty_groups(cx);
                for f in &removed {
                    this.emit_unmounted_removed(f, cx);
                }
                this.release_unused(removed.iter().map(|f| f.machine.clone()).collect(), cx);
                this.save_folders(cx);
                cx.notify();
            })
            .is_ok()
        })
    }

    /// Déplace une racine à `index`.
    pub fn move_folder(&mut self, id: i64, index: usize, cx: &mut Context<Self>) {
        let Some(from) = self.folders.iter().position(|f| f.id == id) else { return };
        let to = index.min(self.folders.len().saturating_sub(1));
        if from == to {
            return;
        }
        let f = self.folders.remove(from);
        self.folders.insert(to, f);
        self.save_folders(cx);
        cx.notify();
    }

    /// Nouveau chemin d'un dossier introuvable (« Localiser… ») ; enregistré puis remonté.
    pub fn relocate_folder(&mut self, id: i64, path: String, cx: &mut Context<Self>) {
        let Some(before) = self.folder_by_id(id).cloned() else { return };
        if before.path == path {
            self.mount_folder(id, cx).detach();
            return;
        }
        let mut moved = before.clone();
        moved.label = {
            let b = base_name(&path);
            if b.is_empty() { path.clone() } else { b.to_string() }
        };
        moved.path = path.clone();
        moved.status = FolderStatus::Mounting;
        moved.error = None;
        if let Some(twin) = self.folders.iter().find(|f| f.id != id && crate::paths::same_file(&f.key(), &moved.key())) {
            let twin = twin.id;
            self.highlight_folder(twin, cx);
            return;
        }
        *self.mount_seq.entry(id).or_default() += 1;
        self.emit_unmounted_removed(&before, cx);
        // Onglets ouverts dont c'est la racine : rouverts depuis le nouvel emplacement.
        let own: HashSet<TabKey> = self
            .g
            .tabs_of()
            .into_iter()
            .filter(|t| root_of(t.file(), &self.folders).map(|f| f.id) == Some(id))
            .map(|t| t.key.clone())
            .collect();
        let views: Vec<(crate::model::Tab, crate::model::GroupId, bool, usize)> = crate::layout::tree::group_ids(&self.g.layout)
            .into_iter()
            .flat_map(|group| {
                let g = self.g.groups.get(&group).cloned().unwrap_or_default();
                g.tabs
                    .iter()
                    .enumerate()
                    .filter(|(_, k)| own.contains(*k))
                    .filter_map(|(i, k)| self.g.files.get(k).map(|t| (t.clone(), group, g.active.as_ref() == Some(k), i)))
                    .collect::<Vec<_>>()
            })
            .collect();
        let open: Vec<OpenView> =
            views.iter().map(|(tab, group, active, index)| OpenView { tab, group: *group, active: *active, index: Some(*index) }).collect();
        let reopened = relocated_tabs(&open, &before.path, &path, |key, group| self.buffer_snapshot(key, group, cx));
        self.drop_tabs(&own, false, cx);
        let known: HashSet<String> = reopened.iter().map(PendingTab::identity).collect();
        let waiting: Vec<PendingTab> = self
            .pending
            .remove(&id)
            .unwrap_or_default()
            .into_iter()
            .map(|mut t| {
                t.path = rebase_path(&t.path, &before.path, &path);
                t
            })
            .filter(|t| !known.contains(&t.identity()))
            .collect();
        let all: Vec<PendingTab> = reopened.into_iter().chain(waiting).collect();
        if !all.is_empty() {
            self.pending.insert(id, all);
        }
        if let Some(f) = self.folders.iter_mut().find(|f| f.id == id) {
            *f = moved;
        }
        self.relocate_session(id, &before.path, &path, cx);
        let current = *self.save_folders(cx).get(&id).unwrap_or(&id);
        if self.folder_by_id(current).is_some() {
            self.mount_folder(current, cx).detach();
        }
        cx.notify();
    }

    /// « Localiser… » : choisit le nouveau dossier puis relocalise.
    pub fn locate_folder(&mut self, id: i64, cx: &mut Context<Self>) {
        let label = self.folder_by_id(id).map(|f| f.label.clone()).unwrap_or_default();
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(tr_format!("Locate “{label}”", "Localiser « {label} »").into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            this.update(cx, |this, cx| this.relocate_folder(id, path.to_string_lossy().into_owned(), cx)).ok();
        })
        .detach();
    }

    /// Met une racine en évidence quelques instants.
    pub fn highlight_folder(&mut self, id: i64, cx: &mut Context<Self>) {
        self.highlight = Some(id);
        self.collapsed_roots.remove(&id);
        cx.emit(StoreEvent::Reveal(self.folder_by_id(id).map(|f| f.key()).unwrap_or_else(|| FileKey::local(""))));
        cx.notify();
        self.highlight_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(HIGHLIGHT_MS)).await;
            this.update(cx, |this, cx| {
                if this.highlight == Some(id) {
                    this.highlight = None;
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    // --- Montage -----------------------------------------------------------------

    /// Monte (ou remonte) une racine : dossier local vérifié, machine SSH connectée.
    pub fn mount_folder(&mut self, id: i64, cx: &mut Context<Self>) -> Task<()> {
        let Some(folder) = self.folder_by_id(id).cloned() else { return Task::ready(()) };
        let seq = self.mount_seq.get(&id).copied().unwrap_or(0) + 1;
        self.mount_seq.insert(id, seq);
        let started = self.epoch;
        if folder.status == FolderStatus::Mounted {
            // Déjà monté : on relit seulement sa racine.
            return self.read_dir_into(folder.key(), true, cx);
        }
        self.transition(id, |f| {
            f.status = FolderStatus::Mounting;
            f.error = None;
        }, cx);
        let window = self.window.or_else(|| cx.active_window());
        let core = CoreHandle::get(cx);
        cx.spawn(async move |this, cx| {
            let current = |this: &EditorStore| {
                this.epoch == started && this.mount_seq.get(&id) == Some(&seq) && this.folder_by_id(id).is_some()
            };
            let mut machine = folder.machine.clone();
            if folder.kind == FolderKind::Ssh {
                // Après le clic en cours (« Reconnecter ») : il tient encore la fenêtre.
                let contract = folder.to_contract();
                let connect = window.and_then(|w| cx.update_window(w, |_, window, cx| Hooks::connect(&contract, window, cx)).ok());
                let outcome = match connect {
                    Some(fut) => fut.await,
                    None => ConnectOutcome::Error(tr("Remote SSH unavailable", "Remote SSH indisponible").into()),
                };
                let ok = this
                    .update(cx, |this, cx| {
                        if !current(this) {
                            // Workspace changé ou dossier retiré pendant la connexion.
                            if let ConnectOutcome::Connected { machine } = &outcome {
                                this.release_unused(vec![machine.clone()], cx);
                            }
                            return None;
                        }
                        match outcome {
                            ConnectOutcome::Connected { machine } => Some(machine),
                            ConnectOutcome::Cancelled => {
                                this.transition(id, |f| {
                                    f.status = FolderStatus::Offline;
                                    f.error = Some(tr("Connection canceled", "Connexion annulée").into());
                                }, cx);
                                None
                            }
                            ConnectOutcome::Error(e) => {
                                this.transition(id, |f| {
                                    f.status = FolderStatus::Offline;
                                    f.error = Some(e);
                                }, cx);
                                None
                            }
                        }
                    })
                    .ok()
                    .flatten();
                match ok {
                    Some(m) => machine = m,
                    None => return,
                }
            }
            let (m, p) = (machine.clone(), folder.path.clone());
            let probe = on_core(&core, move |c| async move {
                match inser_core::commands::fs_exists_dir(&c.app, m.clone(), PathBuf::from(&p)).await {
                    Ok(false) => Ok(None),
                    Ok(true) => inser_core::commands::fs_read_dir(&c.app, m, PathBuf::from(&p))
                        .await
                        .map(Some)
                        .map_err(|e| e.to_string()),
                    Err(e) => Err(e.to_string()),
                }
            })
            .await
            .unwrap_or_else(|| Err(tr("task interrupted", "tâche interrompue").into()));
            let ssh = folder.kind == FolderKind::Ssh;
            let mounted = this
                .update(cx, |this, cx| {
                    if !current(this) {
                        if ssh {
                            this.release_unused(vec![machine.clone()], cx);
                        }
                        return false;
                    }
                    let m = machine.clone();
                    match probe {
                        Ok(None) => {
                            this.transition(id, |f| {
                                f.machine = m;
                                f.status = FolderStatus::Missing;
                                f.error = Some(tr("Folder not found", "Dossier introuvable").into());
                            }, cx);
                            false
                        }
                        Err(e) => {
                            this.transition(id, |f| {
                                f.machine = m;
                                f.status = if ssh { FolderStatus::Offline } else { FolderStatus::Missing };
                                f.error = Some(e);
                            }, cx);
                            false
                        }
                        Ok(Some(entries)) => {
                            let root = FileKey { machine: m.clone(), path: folder.path.clone() };
                            this.children.insert(root, entries);
                            this.transition(id, |f| {
                                f.machine = m;
                                f.status = FolderStatus::Mounted;
                                f.error = None;
                            }, cx);
                            true
                        }
                    }
                })
                .unwrap_or(false);
            if !mounted {
                return;
            }
            // Reconnexion : les dossiers dépliés de cette racine sont relus.
            let reload = this
                .update(cx, |this, cx| {
                    let root = FileKey { machine: machine.clone(), path: folder.path.clone() };
                    let inside: Vec<FileKey> = this
                        .children
                        .keys()
                        .filter(|k| {
                            **k != root
                                && this.expanded.get(*k) == Some(&true)
                                && k.machine == machine
                                && is_inside(&folder.path, &k.path)
                        })
                        .cloned()
                        .collect();
                    inside.into_iter().map(|k| this.load_dir(k, cx)).collect::<Vec<_>>()
                })
                .unwrap_or_default();
            futures::future::join_all(reload).await;
            let restore = this.update(cx, |this, cx| {
                if current(this) { Some(this.restore_pending(id, cx)) } else { None }
            });
            if let Ok(Some(task)) = restore {
                task.await;
            }
            this.update(cx, |this, cx| {
                if current(this) && this.folder_by_id(id).is_some_and(|f| f.status == FolderStatus::Mounted) {
                    this.session_restored(id, cx);
                }
            })
            .ok();
        })
    }

    /// Connexion de `machine` perdue : ses racines passent hors ligne.
    pub fn set_machine_offline(&mut self, machine: &str, message: Option<String>, cx: &mut Context<Self>) {
        let ids: Vec<i64> = self
            .folders
            .iter()
            .filter(|f| f.machine == machine && matches!(f.status, FolderStatus::Mounted | FolderStatus::Mounting))
            .map(|f| f.id)
            .collect();
        for id in ids {
            *self.mount_seq.entry(id).or_default() += 1;
            let m = message.clone().unwrap_or_else(|| tr("Connection lost", "Connexion perdue").into());
            self.transition(id, |f| {
                f.status = FolderStatus::Offline;
                f.error = Some(m);
            }, cx);
        }
    }

    /// Machine reconnectée : ses racines hors ligne sont remontées.
    /// La reconnexion passe par `Hooks::connect` (montage d'un dossier SSH) ; les fichiers
    /// ouverts de la machine sont ensuite comparés au disque (modifiés pendant la coupure).
    pub fn remount_machine(&mut self, machine: &str, cx: &mut Context<Self>) {
        let ids: Vec<i64> =
            self.folders.iter().filter(|f| f.machine == machine && f.status == FolderStatus::Offline).map(|f| f.id).collect();
        if ids.is_empty() {
            return;
        }
        let tasks: Vec<Task<()>> = ids.into_iter().map(|id| self.mount_folder(id, cx)).collect();
        let machine = machine.to_string();
        cx.spawn(async move |this, cx| {
            futures::future::join_all(tasks).await;
            this.update(cx, |this, cx| {
                let files: Vec<FileKey> = this
                    .g
                    .tabs_of()
                    .into_iter()
                    .filter(|t| t.is_file_tab() && t.file().machine == machine)
                    .map(|t| t.file().clone())
                    .collect();
                if !files.is_empty() {
                    this.check_disk(Some(files), cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Onglets à rouvrir au montage du dossier `id`.
    #[allow(dead_code)]
    pub(crate) fn set_pending_tabs(&mut self, id: i64, tabs: Vec<PendingTab>, cx: &mut Context<Self>) {
        self.pending.insert(id, tabs);
        if self.folder_by_id(id).is_some_and(|f| f.status == FolderStatus::Mounted) {
            self.restore_pending(id, cx).detach();
        }
    }

    /// Rouvre les onglets en attente d'un dossier monté, chacun dans son groupe ; un
    /// fichier disparu est ignoré sans message.
    pub(crate) fn restore_pending(&mut self, id: i64, cx: &mut Context<Self>) -> Task<()> {
        let Some(folder) = self.folder_by_id(id).cloned() else { return Task::ready(()) };
        let Some(pending) = self.pending.remove(&id).filter(|p| !p.is_empty()) else { return Task::ready(()) };
        cx.spawn(async move |this, cx| {
            let mut placed: BTreeMap<crate::model::GroupId, Vec<(TabKey, usize)>> = BTreeMap::new();
            for tab in pending {
                let before = this
                    .read_with(cx, |this, _| match (tab.group, tab.index) {
                        (Some(g), Some(_)) => this.g.groups.get(&g).map(|g| g.tabs.clone()),
                        _ => None,
                    })
                    .ok()
                    .flatten();
                let Ok(task) = this.update(cx, |this, cx| this.reopen_pending(&folder, tab.clone(), cx)) else { return };
                task.await;
                if let (Some(before), Some(group), Some(index)) = (before, tab.group, tab.index) {
                    let after = this.read_with(cx, |this, _| this.g.groups.get(&group).map(|g| g.tabs.clone())).ok().flatten();
                    for key in after.unwrap_or_default() {
                        if !before.contains(&key) {
                            placed.entry(group).or_default().push((key, index));
                        }
                    }
                }
            }
            this.update(cx, |this, cx| {
                for (group, list) in placed {
                    if let Some(g) = this.g.groups.get_mut(&group) {
                        g.tabs = place_restored(&g.tabs, &list);
                    }
                }
                // Groupe dont aucun onglet n'a pu être rouvert : retiré.
                this.prune_empty_groups(cx);
                cx.notify();
            })
            .ok();
        })
    }

    /// Rouvre un onglet en attente.
    fn reopen_pending(&mut self, folder: &Folder, tab: PendingTab, cx: &mut Context<Self>) -> Task<()> {
        let file = FileKey { machine: folder.machine.clone(), path: tab.path.clone() };
        let wanted = tab.group.filter(|g| self.g.groups.contains_key(g)).unwrap_or(self.g.active);
        if tab.preview {
            let key = self.g.find(&file, TabKind::Preview).unwrap_or(TabKey::Preview(file));
            self.g.files.entry(key.clone()).or_insert_with(|| crate::model::Tab::new(key.clone()));
            self.g.add_to_group(wanted, &key, tab.active, None);
            cx.notify();
            return Task::ready(());
        }
        if let Some(d) = tab.diff {
            let key = self.g.find(&file, TabKind::Diff(d.side)).unwrap_or(TabKey::Diff(d.side, file.clone()));
            if !self.g.is_open(&key) {
                let mut info = crate::model::Tab::new(key.clone());
                info.diff = Some(crate::model::DiffSpec {
                    file,
                    repo: d.repo,
                    original: d.original,
                    modified: d.modified,
                    label: d.label,
                });
                self.g.files.insert(key.clone(), info);
            }
            self.g.add_to_group(wanted, &key, tab.active, None);
            cx.notify();
            return Task::ready(());
        }
        if let Some(twin) = self.g.find(&file, TabKind::File) {
            // Même fichier dans un autre groupe : une vue de plus, à son curseur.
            let fresh = !self.g.groups.get(&wanted).is_some_and(|g| g.tabs.contains(&twin));
            let group = self.g.add_to_group(wanted, &twin, tab.active, None);
            if fresh && let Some(c) = tab.cursor {
                self.reveals.insert((group, twin.file().clone()), c);
            }
            cx.notify();
            return Task::ready(());
        }
        let text = tab.text.clone();
        let open = self.open_tab(wanted, file.clone(), tab.cursor, tab.active, false, cx);
        cx.spawn(async move |this, cx| {
            // Fichier supprimé ou renommé depuis : l'onglet n'est pas rouvert.
            if open.await.is_err() {
                return;
            }
            // Modifications non enregistrées d'un onglet relocalisé : reportées.
            if let Some(text) = text {
                this.update(cx, |this, cx| this.restore_text(&file, text, cx)).ok();
            }
        })
    }

    // --- Arborescence -------------------------------------------------------------

    /// Relit un dossier.
    pub(crate) fn load_dir(&mut self, dir: FileKey, cx: &mut Context<Self>) -> Task<()> {
        self.read_dir_into(dir, false, cx)
    }

    /// Relit un dossier ; `report` : un échec est signalé (dossier déplié par
    /// l'utilisateur, racine relue).
    fn read_dir_into(&mut self, dir: FileKey, report: bool, cx: &mut Context<Self>) -> Task<()> {
        let core = CoreHandle::get(cx);
        let (m, p) = (dir.machine.clone(), dir.path.clone());
        let started = self.epoch;
        cx.spawn(async move |this, cx| {
            let r = on_core(&core, move |c| async move {
                inser_core::commands::fs_read_dir(&c.app, m, PathBuf::from(p)).await.map_err(|e| e.to_string())
            })
            .await
            .unwrap_or_else(|| Err(tr("task interrupted", "tâche interrompue").into()));
            this.update(cx, |this, cx| {
                if this.epoch != started {
                    return;
                }
                match r {
                    Ok(entries) => {
                        this.children.insert(dir, entries);
                    }
                    Err(e) => {
                        if report {
                            this.show_error(e, cx);
                        }
                        // Supprimé ou renommé : oublié (une racine, elle, reste affichée).
                        let root = this.folders.iter().any(|f| f.key() == dir);
                        if !root {
                            this.children.remove(&dir);
                            this.expanded.insert(dir, false);
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        })
    }

    pub fn toggle_dir(&mut self, dir: FileKey, cx: &mut Context<Self>) {
        let open = self.expanded.get(&dir).copied().unwrap_or(false);
        self.expanded.insert(dir.clone(), !open);
        cx.notify();
        if !open {
            // Rechargé à chaque ouverture : un dossier replié n'est pas suivi en direct ;
            // un dossier illisible est signalé.
            self.read_dir_into(dir, true, cx).detach();
        }
    }

    /// Déplie des dossiers (restauration) ; un dossier illisible est oublié.
    pub(crate) fn expand_dirs(&mut self, dirs: Vec<FileKey>, cx: &mut Context<Self>) -> Task<()> {
        let tasks: Vec<Task<()>> = dirs
            .into_iter()
            .map(|d| {
                self.expanded.insert(d.clone(), true);
                self.load_dir(d, cx)
            })
            .collect();
        cx.notify();
        cx.spawn(async move |_, _| {
            futures::future::join_all(tasks).await;
        })
    }

    /// Recharge les dossiers affichés touchés par `files` (tous si `None`).
    pub fn refresh_dirs(&mut self, files: Option<&[FileKey]>, cx: &mut Context<Self>) {
        let roots: HashSet<FileKey> =
            self.folders.iter().filter(|f| f.status == FolderStatus::Mounted).map(|f| f.key()).collect();
        if roots.is_empty() {
            return;
        }
        let shown = |dir: &FileKey| {
            roots.contains(dir) || (self.expanded.get(dir) == Some(&true) && self.children.contains_key(dir))
        };
        let mut dirs: HashSet<FileKey> = HashSet::new();
        match files {
            None => dirs.extend(self.children.keys().filter(|d| shown(d)).cloned()),
            Some(files) => {
                for f in files {
                    let parent = parent_key(f);
                    if shown(&parent) {
                        dirs.insert(parent);
                    }
                    if shown(f) {
                        dirs.insert(f.clone());
                    }
                }
            }
        }
        for d in dirs {
            self.load_dir(d, cx).detach();
        }
    }

    /// Replie ou déplie une racine de l'explorateur.
    pub fn set_root_collapsed(&mut self, id: i64, collapsed: bool, cx: &mut Context<Self>) {
        if collapsed {
            self.collapsed_roots.insert(id);
        } else {
            self.collapsed_roots.remove(&id);
        }
        cx.notify();
    }

    /// Montre un fichier dans l'explorateur : sa racine et ses dossiers parents dépliés.
    pub fn reveal_in_explorer(&mut self, file: FileKey, cx: &mut Context<Self>) {
        let Some(folder) = self.folder_of(&file).cloned() else { return };
        self.collapsed_roots.remove(&folder.id);
        let mut dirs = Vec::new();
        let mut dir = parent_key(&file);
        while dir.path.len() > folder.path.len() && is_inside(&folder.path, &dir.path) {
            dirs.push(dir.clone());
            let next = parent_key(&dir);
            if next == dir {
                break;
            }
            dir = next;
        }
        let missing: Vec<FileKey> = dirs.into_iter().filter(|d| self.expanded.get(d) != Some(&true)).collect();
        let task = self.expand_dirs(missing, cx);
        cx.spawn(async move |this, cx| {
            task.await;
            this.update(cx, |_, cx| cx.emit(StoreEvent::Reveal(file))).ok();
        })
        .detach();
    }
}

/// Dossier d'un id, pour la session (racines connues).
pub(crate) fn folder_like(f: &Folder) -> crate::session::FolderLike {
    crate::session::FolderLike { id: f.id, machine: f.machine.clone(), path: f.path.clone() }
}
