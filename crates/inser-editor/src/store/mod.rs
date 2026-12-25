//! Le store du mode Editor (stores/workspace.ts, session.ts, workspaces.ts) : un seul
//! `Entity<EditorStore>`, global, que les vues (groupes, explorateur, accueil) lisent et
//! modifient. Il tient le contrat `inser_ui::workspace::Workspace` à jour.

mod buffers;
mod folders;
mod persist;
mod tabs;
#[cfg(test)]
mod tests_conflicts;
#[cfg(test)]
mod tests_save;
mod watch;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

use gpui_kit::{
    AnyWindowHandle, App, AppContext, Context, Entity, EventEmitter, Global, PromptLevel, Task, Window,
};
use inser_core::i18n::tr;
use inser_core::Core;
use inser_core::backend::{DirEntry, DiskState};
use inser_core::git::GitStatus;
use inser_ui::core::CoreHandle;
use inser_ui::workspace::{FileKey, FolderEvent, UnmountReason, WorkspaceHandle};

use crate::explorer_logic::Tones;
use crate::layout::tree::Rect;
use crate::model::{Cursor, Folder, GroupId, Groups, PendingTab};
use crate::session::SessionState;

pub use buffers::Buffer;
pub use folders::PickMode;

/// Workspace ouvert : `id` absent s'il n'est pas enregistré, `name` absent : sans titre.
#[derive(Clone, Debug, PartialEq)]
pub struct WorkspaceInfo {
    pub id: Option<i64>,
    pub name: Option<String>,
}

/// Fichier ouvert modifié (ou supprimé) sur le disque alors que son onglet a des
/// modifications, ou dont l'enregistrement a été refusé pour cette raison. Tant qu'il
/// n'est pas résolu (« Recharger » ou « Garder ma version »), l'enregistrement est refusé.
/// « Comparer » ne fait que montrer les deux versions, sans rien résoudre.
#[derive(Clone, Debug, PartialEq)]
pub struct DiskNotice {
    pub file: FileKey,
    pub name: String,
    pub kind: NoticeKind,
    /// État du disque constaté : « Garder ma version » enregistrera par-dessus celui-ci
    /// seulement (un nouveau changement redonne un conflit).
    pub disk: DiskState,
    /// Si le dossier a été remonté, « Garder » vaut uniquement pour cette reconnexion.
    pub reconnected: Option<inser_core::commands::MachineLease>,
    pub save_failed: bool,
    /// Fermé par l'utilisateur sans être résolu : n'est plus montré, l'enregistrement
    /// reste refusé et le remontre.
    pub hidden: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoticeKind {
    Changed,
    Deleted,
}

/// Ce que le store annonce aux vues qui ne le lisent pas à chaque rendu.
#[derive(Clone, Debug)]
pub enum StoreEvent {
    /// Le texte d'un document ouvert a changé (frappe, rechargement, ouverture, fermeture).
    DocChanged(FileKey),
    /// Fichiers comparés au disque (`None` : tous) : un aperçu sans onglet source relit.
    DiskChecked(Option<Vec<FileKey>>),
    /// L'état Git a changé (diffs à relire).
    GitChanged,
    /// Montrer ce fichier ou dossier dans l'explorateur.
    Reveal(FileKey),
}

/// Restauration en cours : état enregistré et dossiers dont la part attend leur montage.
pub(crate) struct Plan {
    pub state: SessionState,
    pub pending: HashSet<i64>,
}

pub struct EditorStore {
    /// Workspace ouvert ; `None` : aucun (accueil). Un workspace peut être vide.
    pub info: Option<WorkspaceInfo>,
    /// Racines, dans l'ordre de l'explorateur.
    pub folders: Vec<Folder>,
    /// Onglets à rouvrir quand leur dossier sera monté, par id de dossier.
    pub pending: BTreeMap<i64, Vec<PendingTab>>,
    /// Racine mise en évidence (doublon refusé) ; s'efface seule.
    pub highlight: Option<i64>,
    /// Contenu des dossiers chargés.
    pub children: HashMap<FileKey, Vec<DirEntry>>,
    pub expanded: HashMap<FileKey, bool>,
    /// Racines repliées dans l'explorateur.
    pub collapsed_roots: HashSet<i64>,
    /// Groupes d'éditeurs, disposition, onglets.
    pub g: Groups,
    /// Tampons des onglets de fichier.
    pub buffers: HashMap<FileKey, Buffer>,
    /// Curseur de la vue active du groupe actif (barre d'état).
    pub cursor: Cursor,
    pub error: Option<String>,
    /// Message bref (4 s), ex. « Adresse copiée : … ».
    pub flash: Option<String>,
    flash_task: Option<Task<()>>,
    pub notices: Vec<DiskNotice>,
    /// Teintes Git de l'explorateur.
    pub tones: Tones,
    /// Récents de l'accueil, du plus récent au plus ancien.
    pub recents: Vec<inser_core::store::WorkspaceSummary>,
    /// Base illisible ou mise de côté : message montré sur l'accueil.
    pub warning: Option<String>,
    /// Démarrage (restauration du dernier workspace) : l'accueil attend.
    pub starting: bool,
    /// Accueil affiché par-dessus le workspace ouvert.
    pub welcome_open: bool,
    /// Place des groupes d'éditeurs (mesurée au rendu).
    pub groups_box: Option<Rect>,
    /// Demande de focus vers l'éditeur du groupe actif, consommée au rendu.
    pub focus_request: bool,
    /// Le clavier est dans la zone des éditeurs (relevé au rendu).
    pub editor_focused: bool,
    /// Position à montrer dans une vue (groupe, fichier), appliquée au rendu.
    pub reveals: HashMap<(GroupId, FileKey), Cursor>,
    /// Fin de la plage à sélectionner avec la prochaine position montrée de ce fichier
    /// (`OpenFile` avec `end_line`).
    pub reveal_end: Option<(FileKey, Cursor)>,

    // --- Interne ---
    persistence: bool,
    epoch: u64,
    next_local_id: i64,
    mount_seq: HashMap<i64, u64>,
    /// Dernier contenu lu ou écrit, par fichier (fins de ligne normalisées).
    disk_text: HashMap<FileKey, String>,
    /// Version du disque de chaque document et enregistrements en cours.
    saves: tabs::SaveBook,
    /// Captures de « Comparer » (avis de conflit), en mémoire seulement.
    pub(crate) compares: tabs::CompareBook,
    highlight_task: Option<Task<()>>,
    plan: Option<Plan>,
    save_first: Option<Instant>,
    save_task: Option<Task<()>>,
    window: Option<AnyWindowHandle>,
    watches: HashMap<i64, u32>,
    next_watch_id: u32,
    git: HashMap<i64, Vec<(String, GitStatus)>>,
    git_tasks: HashMap<i64, Task<()>>,
    pub(crate) core: Arc<Core>,
}

impl EventEmitter<StoreEvent> for EditorStore {}

/// Le store de l'application : `EditorHandle::get(cx)`.
pub struct EditorHandle(pub Entity<EditorStore>);

impl Global for EditorHandle {}

impl EditorHandle {
    pub fn get(cx: &App) -> Entity<EditorStore> {
        cx.global::<EditorHandle>().0.clone()
    }

    pub fn try_get(cx: &App) -> Option<Entity<EditorStore>> {
        cx.try_global::<EditorHandle>().map(|h| h.0.clone())
    }
}

/// Fins de ligne unifiées.
pub(crate) fn normalize(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// Lance `f(core)` sur le runtime de `Core` ; `None` si la tâche a paniqué.
pub(crate) async fn on_core<T, F, Fut>(core: &Arc<Core>, f: F) -> Option<T>
where
    T: Send + 'static,
    F: FnOnce(Arc<Core>) -> Fut,
    Fut: std::future::Future<Output = T> + Send + 'static,
{
    core.runtime().spawn(f(core.clone())).await.ok()
}

impl EditorStore {
    pub fn new(cx: &mut Context<Self>) -> Self {
        // Les machines d'une session précédente ne survivent pas (machines_reset).
        let core = CoreHandle::get(cx);
        inser_core::remote::machines_reset(&core.app);
        Self {
            info: None,
            folders: Vec::new(),
            pending: BTreeMap::new(),
            highlight: None,
            children: HashMap::new(),
            expanded: HashMap::new(),
            collapsed_roots: HashSet::new(),
            g: Groups::default(),
            buffers: HashMap::new(),
            cursor: Cursor { line: 1, col: 1 },
            error: None,
            flash: None,
            flash_task: None,
            notices: Vec::new(),
            tones: Tones::default(),
            recents: Vec::new(),
            warning: None,
            starting: true,
            welcome_open: false,
            groups_box: None,
            focus_request: false,
            editor_focused: false,
            reveals: HashMap::new(),
            reveal_end: None,
            persistence: true,
            epoch: 0,
            next_local_id: -1,
            mount_seq: HashMap::new(),
            disk_text: HashMap::new(),
            saves: tabs::SaveBook::default(),
            compares: tabs::CompareBook::default(),
            highlight_task: None,
            plan: None,
            save_first: None,
            save_task: None,
            window: None,
            watches: HashMap::new(),
            next_watch_id: 0x4e00_0000,
            git: HashMap::new(),
            git_tasks: HashMap::new(),
            core,
        }
    }

    pub fn persistence_available(&self) -> bool {
        self.persistence
    }

    /// Fenêtre où ouvrir les dialogues (confirmation, connexion SSH).
    pub fn set_window(&mut self, window: Option<&Window>) {
        self.window = window.map(|w| w.window_handle());
    }

    pub fn folder_by_id(&self, id: i64) -> Option<&Folder> {
        self.folders.iter().find(|f| f.id == id)
    }

    pub fn folder_of(&self, file: &FileKey) -> Option<&Folder> {
        crate::model::folder_of(file, &self.folders)
    }

    /// Message d'erreur non bloquant.
    pub fn show_error(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        self.error = Some(message.into());
        cx.notify();
    }

    /// Message bref, effacé après 4 s.
    pub fn flash(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        self.flash = Some(message.into());
        cx.notify();
        self.flash_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_secs(4)).await;
            this.update(cx, |this, cx| {
                this.flash = None;
                cx.notify();
            })
            .ok();
        }));
    }

    /// Démarrage sans restauration : état de la base et récents seulement.
    pub fn startup_without_restore(&mut self, cx: &mut Context<Self>) {
        let status = inser_core::workspaces::store_status(&self.core.app);
        self.persistence = status.ok;
        if let Some(w) = status.warning {
            self.warning = Some(crate::recents::store_warning_text(&w));
        }
        self.starting = false;
        self.refresh_recents(cx);
    }

    pub fn dismiss_error(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        cx.notify();
    }

    pub fn request_focus(&mut self, cx: &mut Context<Self>) {
        self.focus_request = true;
        cx.notify();
    }

    /// Demande une confirmation (dialogue du système) ; vrai si acceptée. Sans fenêtre :
    /// acceptée.
    pub(crate) fn confirm(&self, title: &str, message: &str, cx: &mut Context<Self>) -> Task<bool> {
        let Some(window) = self.window.or_else(|| cx.active_window()) else { return Task::ready(true) };
        let title = title.to_string();
        let message = message.to_string();
        cx.spawn(async move |_, cx| {
            // Après le clic ou le raccourci en cours : il tient encore la fenêtre, qui refuserait la question.
            let answer = cx.update_window(window, |_, window, cx| {
                window.prompt(PromptLevel::Warning, &title, Some(&message), &["OK", tr("Cancel", "Annuler")], cx)
            });
            // Question impossible à poser (fenêtre fermée entre-temps) : rien n'est abandonné.
            match answer {
                Ok(rx) => rx.await.is_ok_and(|i| i == 0),
                Err(_) => false,
            }
        })
    }

    /// Un onglet a des modifications non enregistrées : remplacer le workspace demande confirmation.
    pub fn has_unsaved(&self) -> bool {
        self.g.files.values().any(|t| t.dirty)
    }

    /// Demande confirmation s'il y a des modifications non enregistrées.
    pub(crate) fn confirm_discard(&self, title: &str, cx: &mut Context<Self>) -> Task<bool> {
        if !self.has_unsaved() {
            return Task::ready(true);
        }
        self.confirm(title, tr("Some files have unsaved changes. Discard them?", "Des fichiers ont des modifications non enregistrées. Les abandonner ?"), cx)
    }

    /// Change un dossier et émet les transitions monté ↔ démonté.
    pub(crate) fn transition(
        &mut self,
        id: i64,
        patch: impl FnOnce(&mut Folder),
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.folders.iter().position(|f| f.id == id) else { return };
        let before = self.folders[index].clone();
        patch(&mut self.folders[index]);
        let after = self.folders[index].clone();
        use inser_ui::workspace::FolderStatus::*;
        if before.status != Mounted && after.status == Mounted {
            self.emit_folder(FolderEvent::Mounted(after.to_contract()), cx);
            self.start_watch(&after, cx);
            self.refresh_git(after.id, cx);
        } else if before.status == Mounted && matches!(after.status, Offline | Missing | Mounting) {
            let reason = if after.status == Missing { UnmountReason::Missing } else { UnmountReason::Offline };
            self.emit_folder(FolderEvent::Unmounted { folder: after.to_contract(), reason }, cx);
            self.stop_watch(id);
        }
        cx.notify();
    }

    pub(crate) fn emit_folder(&self, event: FolderEvent, cx: &mut Context<Self>) {
        if let Some(h) = cx.try_global::<WorkspaceHandle>() {
            let ws = h.0.clone();
            // Après la mise à jour du store : les abonnés lisent un état cohérent.
            cx.defer(move |cx| ws.update(cx, |_, cx| cx.emit(event)));
        }
    }

    pub(crate) fn emit_unmounted_removed(&mut self, folder: &Folder, cx: &mut Context<Self>) {
        self.stop_watch(folder.id);
        self.git.remove(&folder.id);
        self.git_tasks.remove(&folder.id);
        self.emit_folder(FolderEvent::Unmounted { folder: folder.to_contract(), reason: UnmountReason::Removed }, cx);
    }

    /// Recopie l'état utile au contrat `inser_ui::workspace::Workspace`.
    pub fn sync_contract(&self, cx: &mut App) {
        let Some(h) = cx.try_global::<WorkspaceHandle>() else { return };
        let ws = h.0.clone();
        let folders: Vec<_> = self.folders.iter().map(Folder::to_contract).collect();
        let active = self.g.active_tab_info();
        let active_file = active.map(|t| t.file().clone());
        let language = active.map(|t| crate::languages::language_name(&t.path).to_string());
        let cursor = active.filter(|t| t.is_file_tab()).map(|_| self.cursor);
        let line_count = match active.map(|t| &t.key) {
            Some(crate::model::TabKey::File(f)) => self.buffers.get(f).map(|b| match b.views.values().next() {
                Some(v) => gpui_kit::component::input::RopeExt::lines_len(v.read(cx).text()) as u32,
                None => b.text.lines().count().max(1) as u32,
            }),
            _ => None,
        };
        let mut dirty: Vec<FileKey> =
            self.g.files.values().filter(|t| t.dirty && t.is_file_tab()).map(|t| t.file().clone()).collect();
        dirty.sort();
        // Fichiers ouverts (section « ouvert » de la palette), dans l'ordre des groupes.
        let mut open_files: Vec<FileKey> = Vec::new();
        for gid in crate::layout::tree::group_ids(&self.g.layout) {
            for key in self.g.groups.get(&gid).map(|g| g.tabs.as_slice()).unwrap_or(&[]) {
                if let crate::model::TabKey::File(f) = key
                    && !open_files.contains(f)
                {
                    open_files.push(f.clone());
                }
            }
        }
        // Nature de l'onglet actif, fins de ligne et sélection d'une ligne (barre d'état,
        // Ctrl+Maj+F).
        let kind = active.map(|t| match t.key.kind() {
            crate::model::TabKind::File => inser_ui::workspace::TabKind::File,
            crate::model::TabKind::Diff(_) => inser_ui::workspace::TabKind::Diff,
            crate::model::TabKind::Preview => inser_ui::workspace::TabKind::Preview,
        });
        let line_ending = active
            .filter(|t| t.is_file_tab())
            .map(|t| if t.eol == crate::model::Eol::Crlf { "CRLF" } else { "LF" }.to_string());
        let selection_text = match active.map(|t| &t.key) {
            Some(crate::model::TabKey::File(f)) => self.buffers.get(f).and_then(|b| b.views.get(&self.g.active)).and_then(|v| {
                let state = v.read(cx);
                let range = state.selected_range();
                if range.is_empty() {
                    return None;
                }
                let text = state.text().slice(range).to_string();
                (!text.contains('\n')).then_some(text)
            }),
            _ => None,
        };
        let id = self.info.as_ref().and_then(|i| i.id);
        let name = self.info.as_ref().and_then(|i| i.name.clone());
        ws.update(cx, |w, cx| {
            if w.id != id || w.name != name {
                w.id = id;
                w.name = name;
                cx.notify();
            }
            if w.folders != folders {
                w.set_folders(folders, cx);
            }
            if w.active_file != active_file || w.language != language {
                w.set_active_file(active_file, language, cx);
            }
            if w.line_count != line_count {
                w.line_count = line_count;
                cx.notify();
            }
            if w.cursor != cursor {
                w.set_cursor(cursor, cx);
            }
            if w.dirty != dirty {
                w.set_dirty(dirty, cx);
            }
            w.set_open_files(open_files, cx);
            w.set_active_details(kind, line_ending, selection_text, cx);
        });
    }
}
