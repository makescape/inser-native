//! Contrat du workspace : les dossiers ouverts et le fichier actif, lus par toutes les
//! fonctionnalités. Le mode Editor (crate `inser-editor`) en est le propriétaire : il le
//! remplit (ouverture, restauration, montage) et le tient à jour ; les autres l'observent.

use gpui_kit::{App, AppContext, Context, Entity, EventEmitter, Global};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// La machine locale ; une machine distante a pour clé celle de sa connexion SSH.
pub const LOCAL_MACHINE: &str = "local";

/// Un fichier ou dossier : machine + chemin (natif en local, POSIX en distant).
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
pub struct FileKey {
    pub machine: String,
    pub path: String,
}

impl FileKey {
    pub fn local(path: impl Into<String>) -> Self {
        Self { machine: LOCAL_MACHINE.into(), path: path.into() }
    }

    pub fn is_local(&self) -> bool {
        self.machine == LOCAL_MACHINE
    }

    /// Le dernier segment du chemin.
    pub fn name(&self) -> &str {
        self.path.rsplit(['/', '\\']).find(|s| !s.is_empty()).unwrap_or(&self.path)
    }
}

pub type FolderId = u64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FolderStatus {
    Mounting,
    Mounted,
    Offline,
    Missing,
}

/// Un hôte distant, sans secret.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RemoteTag {
    pub alias: String,
    pub user: String,
    pub host: String,
    pub port: u16,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Folder {
    pub id: FolderId,
    /// Racine : `root.machine` est la machine (connectée) du dossier.
    pub root: FileKey,
    pub name: String,
    pub status: FolderStatus,
    pub remote: Option<RemoteTag>,
    pub error: Option<String>,
}

/// Position du curseur, à partir de 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Cursor {
    pub line: u32,
    pub col: u32,
}

#[derive(Default)]
pub struct Workspace {
    /// Identifiant du workspace enregistré (base SQLite), s'il l'est.
    pub id: Option<i64>,
    pub name: Option<String>,
    pub folders: Vec<Folder>,
    pub active_file: Option<FileKey>,
    pub cursor: Option<Cursor>,
    /// Langage du fichier actif (barre d'état), ex. « Rust ».
    pub language: Option<String>,
    /// Fichiers modifiés non enregistrés.
    pub dirty: Vec<FileKey>,
    /// Nombre de lignes du fichier actif (« Aller à la ligne » de la palette), tenu par l'éditeur.
    pub line_count: Option<u32>,
    /// Erreurs et avertissements publiés par les serveurs de langage (barre d'état,
    /// onglet « Problèmes »). Propriétaire : `inser-lsp`.
    pub problems: (usize, usize),
    /// Disposition de la coquille gardée dans la session (sessionState.ts : `sidebar`,
    /// `bottom`). `inser-editor` la restaure à l'ouverture d'un workspace (`LayoutRestored`) ;
    /// la coquille (`inser-app`) l'applique, puis la met à jour à chaque changement
    /// (`set_layout`, événement `LayoutChanged`) pour que l'éditeur l'enregistre.
    pub layout: ShellLayout,
    /// Terminaux ouverts, par dossier (sessionState.ts : `terminals`). `inser-editor` les
    /// restaure (`TerminalsRestored`) ; `inser-terminal` les rouvre et tient la liste à jour.
    pub terminals: Vec<SessionTerminal>,
    /// Fichiers ouverts dans les onglets, tous groupes confondus (section « ouvert » de la
    /// palette). Propriétaire : `inser-editor` (`set_open_files`).
    pub open_files: Vec<FileKey>,
    /// Nature de l'onglet actif (barre d'état : « Diff · lecture seule »…). Propriétaire :
    /// `inser-editor` (`set_active_details`) ; `None` sans onglet.
    pub active_kind: Option<TabKind>,
    /// Fins de ligne du fichier actif, `LF` ou `CRLF` (barre d'état). Propriétaire : `inser-editor`.
    pub line_ending: Option<String>,
    /// Texte sélectionné dans l'éditeur du fichier actif, s'il tient sur une ligne
    /// (Ctrl+Maj+F le reprend dans la recherche). Propriétaire : `inser-editor`.
    pub selection_text: Option<String>,
}

/// Nature d'un onglet de l'éditeur.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabKind {
    File,
    Diff,
    Preview,
}

/// Panneau latéral et panneau du bas, comme dans la session de l'app d'origine.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ShellLayout {
    pub sidebar: Option<SidebarLayout>,
    pub bottom: Option<BottomLayout>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SidebarLayout {
    pub width: f32,
    /// `files`, `search`, `git` ou `remote`.
    pub view: String,
    pub visible: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BottomLayout {
    pub open: bool,
    pub height: f32,
    /// `terminal`, `problems` ou `references`.
    pub view: String,
}

/// Un terminal de la session : son dossier et son dossier courant.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SessionTerminal {
    pub folder: FolderId,
    pub cwd: String,
}

#[derive(Clone, Debug)]
pub enum WorkspaceEvent {
    FoldersChanged,
    ActiveFileChanged,
    CursorChanged,
    DirtyChanged,
    /// La session restaurée apporte une disposition : la coquille l'applique.
    LayoutRestored,
    /// La coquille a changé la disposition : l'éditeur enregistre la session.
    LayoutChanged,
    /// La session restaurée apporte des terminaux : `inser-terminal` les rouvre.
    TerminalsRestored,
    /// Les terminaux ont changé : l'éditeur enregistre la session.
    TerminalsChanged,
}

impl EventEmitter<WorkspaceEvent> for Workspace {}

/// Pourquoi une racine n'est plus montée (stores/folderEvents.ts). `Removed` est émis à
/// chaque retrait (même d'un dossier jamais monté) ; `Offline` et `Missing` seulement
/// depuis l'état monté.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnmountReason {
    Removed,
    Offline,
    Missing,
}

/// Cycle de vie des racines, émis par le propriétaire (inser-editor) sur le `Workspace` :
/// les fonctions par racine (Git, recherche, surveillance, terminal, LSP) s'y abonnent
/// avec `cx.subscribe(&WorkspaceHandle::get(cx), |_, _, ev: &FolderEvent, cx| ..)`.
#[derive(Clone, Debug)]
pub enum FolderEvent {
    /// Racine passée `Mounted` (ouverture, ajout, reconnexion).
    Mounted(Folder),
    /// Racine retirée, ou passée hors ligne / introuvable.
    Unmounted { folder: Folder, reason: UnmountReason },
    /// Une racine change d'id sans changer d'état (id local remplacé par celui de la
    /// base, « Localiser… ») : l'état gardé par dossier passe de `from` à `to`.
    Renumbered { from: FolderId, to: FolderId },
}

impl EventEmitter<FolderEvent> for Workspace {}

impl Workspace {
    pub fn folder_of(&self, file: &FileKey) -> Option<&Folder> {
        self.folders
            .iter()
            .filter(|f| f.root.machine == file.machine && file.path.starts_with(&f.root.path))
            .max_by_key(|f| f.root.path.len())
    }

    pub fn set_folders(&mut self, folders: Vec<Folder>, cx: &mut Context<Self>) {
        self.folders = folders;
        cx.emit(WorkspaceEvent::FoldersChanged);
        cx.notify();
    }

    pub fn set_active_file(&mut self, file: Option<FileKey>, language: Option<String>, cx: &mut Context<Self>) {
        self.active_file = file;
        self.language = language;
        cx.emit(WorkspaceEvent::ActiveFileChanged);
        cx.notify();
    }

    pub fn set_cursor(&mut self, cursor: Option<Cursor>, cx: &mut Context<Self>) {
        self.cursor = cursor;
        cx.emit(WorkspaceEvent::CursorChanged);
        cx.notify();
    }

    /// Compteurs (erreurs, avertissements) du LSP ; observer le workspace pour les suivre.
    pub fn set_problems(&mut self, problems: (usize, usize), cx: &mut Context<Self>) {
        if self.problems != problems {
            self.problems = problems;
            cx.notify();
        }
    }

    /// Par la coquille, à chaque changement de disposition.
    pub fn set_layout(&mut self, layout: ShellLayout, cx: &mut Context<Self>) {
        if self.layout != layout {
            self.layout = layout;
            cx.emit(WorkspaceEvent::LayoutChanged);
        }
    }

    /// Par l'éditeur, à la restauration d'une session.
    pub fn restore_layout(&mut self, layout: ShellLayout, terminals: Vec<SessionTerminal>, cx: &mut Context<Self>) {
        self.layout = layout;
        self.terminals = terminals;
        cx.emit(WorkspaceEvent::LayoutRestored);
        cx.emit(WorkspaceEvent::TerminalsRestored);
        cx.notify();
    }

    /// Par `inser-terminal`, à chaque ouverture, fermeture ou changement de dossier courant.
    pub fn set_terminals(&mut self, terminals: Vec<SessionTerminal>, cx: &mut Context<Self>) {
        if self.terminals != terminals {
            self.terminals = terminals;
            cx.emit(WorkspaceEvent::TerminalsChanged);
        }
    }

    /// Par l'éditeur, à chaque ouverture ou fermeture d'onglet.
    pub fn set_open_files(&mut self, files: Vec<FileKey>, cx: &mut Context<Self>) {
        if self.open_files != files {
            self.open_files = files;
            cx.notify();
        }
    }

    /// Par l'éditeur : nature de l'onglet actif, fins de ligne et sélection d'une ligne.
    /// Ne notifie que si quelque chose change.
    pub fn set_active_details(
        &mut self,
        kind: Option<TabKind>,
        line_ending: Option<String>,
        selection_text: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.active_kind != kind || self.line_ending != line_ending || self.selection_text != selection_text {
            self.active_kind = kind;
            self.line_ending = line_ending;
            self.selection_text = selection_text;
            cx.notify();
        }
    }

    pub fn set_dirty(&mut self, dirty: Vec<FileKey>, cx: &mut Context<Self>) {
        self.dirty = dirty;
        cx.emit(WorkspaceEvent::DirtyChanged);
        cx.notify();
    }
}

/// Le workspace de l'application : `WorkspaceHandle::get(cx)`.
pub struct WorkspaceHandle(pub Entity<Workspace>);

impl Global for WorkspaceHandle {}

impl WorkspaceHandle {
    pub fn init(cx: &mut App) {
        let entity = cx.new(|_| Workspace::default());
        cx.set_global(WorkspaceHandle(entity));
    }

    pub fn get(cx: &App) -> Entity<Workspace> {
        cx.global::<WorkspaceHandle>().0.clone()
    }
}
