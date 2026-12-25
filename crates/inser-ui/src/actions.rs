//! Actions globales : ce qu'une fonctionnalité demande à une autre sans la connaître.
//! L'app (inser-app) ou la fonctionnalité propriétaire installe le gestionnaire.

use gpui_kit::{Action, actions};
use schemars::JsonSchema;
use serde::Deserialize;

use crate::workspace::{FileKey, RemoteTag};

// --- Ajouts du workbench (palette, mode) -------------------------------------------------
actions!(
    inser,
    [
        /// Palette en mode « aller à la ligne » (Ctrl+G). Gestionnaire : inser-workbench.
        GoToLine,
        /// Basculer Agents / Editor (Ctrl+Maj+A). Gestionnaire : la coquille (inser-app).
        ToggleMode,
        /// Partagée par l’éditeur et le terminal. La vue qui a le focus fournit la sélection.
        AddToMessage,
        /// Rendre le focus à l'éditeur du groupe actif (settings/open.ts : `focusGroupEditor`),
        /// ex. à la fermeture de la page des réglages. Gestionnaire : inser-editor.
        FocusEditor,
    ]
);

actions!(
    inser,
    [
        // Fenêtre et coquille
        ToggleSidebar,
        ToggleBottomPanel,
        SwitchToAgents,
        SwitchToEditor,
        /// L'IDE sur le dossier de la session affichée (projet ou worktree) ; sans session, l'IDE tel
        /// quel. Gestionnaire : l'app (inser-app).
        OpenInIde,
        /// Parcourir l'historique du mode courant dans la fenêtre principale.
        NavigateBack,
        NavigateForward,
        OpenSettings,
        OpenFolder,
        AddFolder,
        // Palette et recherche
        CommandPalette,
        QuickOpen,
        FindInFiles,
        // Vues du panneau latéral
        ShowExplorer,
        ShowSearch,
        ShowGit,
        ShowRemote,
        // Panneau du bas
        NewTerminal,
        ShowTerminal,
        /// Afficher, focaliser ou masquer le terminal (Ctrl+`, `terminal.toggle`) :
        /// masqué → affiché et focalisé ; affiché sans focus → focalisé ; focalisé → masqué.
        /// Gestionnaire : la coquille (inser-app).
        ToggleTerminal,
        ShowProblems,
        /// Montrer l'onglet « Références » (résultat de Maj+F12) ; émis par inser-lsp.
        ShowReferences,
        // Éditeur
        Save,
        SaveAll,
        CloseTab,
        CloseGroup,
        SplitRight,
        SplitDown,
        NextTab,
        PreviousTab,
    ]
);

/// Ouvrir un fichier dans le groupe actif, à une position (lignes et colonnes à partir de 1).
#[derive(Clone, Debug, PartialEq, Deserialize, JsonSchema, Action)]
#[action(namespace = inser, no_json)]
pub struct OpenFile {
    pub file: FileKey,
    pub line: Option<u32>,
    pub col: Option<u32>,
    /// Fin de la plage à sélectionner (exclusive, à partir de 1), ex. une occurrence de la
    /// recherche ; sans elle, le curseur est seulement placé en `line`/`col`.
    #[serde(default)]
    pub end_line: Option<u32>,
    #[serde(default)]
    pub end_col: Option<u32>,
}

impl OpenFile {
    /// Ouvrir `file` en `line`/`col` (sans sélection).
    pub fn at(file: FileKey, line: Option<u32>, col: Option<u32>) -> Self {
        Self { file, line, col, end_line: None, end_col: None }
    }
}

/// Montrer un fichier ou un dossier dans l'explorateur.
#[derive(Clone, Debug, PartialEq, Deserialize, JsonSchema, Action)]
#[action(namespace = inser, no_json)]
pub struct RevealInExplorer {
    pub file: FileKey,
}

/// Ouvrir le diff Git d'un fichier.
#[derive(Clone, Debug, PartialEq, Deserialize, JsonSchema, Action)]
#[action(namespace = inser, no_json)]
pub struct OpenDiff {
    pub file: FileKey,
    /// Version indexée (true) ou copie de travail (false).
    pub staged: bool,
    /// Section de la vue Git d'où vient le diff (git/store.ts : `openDiff(entry, section)`) ;
    /// absente, le diff est celui de `staged` (HEAD ↔ index ou index ↔ copie de travail).
    #[serde(default)]
    pub section: Option<GitSection>,
    /// Racine du dépôt (sinon découverte depuis le dossier du fichier).
    #[serde(default)]
    pub repo: Option<String>,
    /// Ancien chemin d'un renommage, relatif au dépôt (`origPath`) : côté HEAD du diff indexé.
    #[serde(default)]
    pub orig_path: Option<String>,
    /// Fichier ajouté à l'index (`index == 'A'`) : côté HEAD vide.
    #[serde(default)]
    pub added: bool,
    /// Fichier supprimé (`index == 'D'` indexé, `worktree == 'D'` sinon) : côté modifié vide.
    #[serde(default)]
    pub deleted: bool,
}

/// Sections de la vue Git (git/store.ts : `Section`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, JsonSchema)]
pub enum GitSection {
    /// « Modifications indexées » : HEAD ↔ index.
    Staged,
    /// « Modifications » : index ↔ copie de travail.
    Unstaged,
    /// « Non suivis » : vide ↔ fichier, libellé « nouveau fichier ».
    Untracked,
    /// « Conflits » : HEAD ↔ copie de travail, libellé « HEAD ↔ copie de travail (conflit) ».
    Conflicted,
}

// --- « Ajouter au message » (US07) : Editor ou terminal → brouillon d'un fil Agents ----------

/// D'où vient une sélection envoyée par [`AddSelectionToMessage`]. Une racine distante reste
/// identifiée par sa machine (`ssh:<user>@<alias>:<port>`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, JsonSchema)]
pub enum SelectionSource {
    /// Le tampon d'un fichier ouvert dans l'éditeur.
    File {
        file: FileKey,
        /// Racine montée du dossier ouvert qui contient le fichier ; `None` : hors dossier ou
        /// dossier non monté.
        root: Option<FileKey>,
        /// Hôte SSH de cette racine (sans secret) ; `None` en local.
        remote: Option<RemoteTag>,
        /// Le tampon avait des modifications non enregistrées au moment de la sélection.
        unsaved: bool,
    },
    /// La sortie d'un terminal intégré.
    Terminal {
        machine: String,
        /// Racine montée du dossier du terminal, s'il en a un.
        root: Option<FileKey>,
        remote: Option<RemoteTag>,
        /// Dossier de départ du shell, sur `machine`.
        cwd: Option<String>,
        /// Titre posé par le shell, s'il y en a un.
        title: Option<String>,
        /// Commande qui a produit la sortie, si elle est connue.
        command: Option<String>,
    },
}

/// « Ajouter au message » : joindre la sélection rendue au brouillon d'un fil Agents (US07).
/// Émise par inser-editor (`inser::AddToMessage`) et inser-terminal
/// (`inser::AddToMessage`) ; gestionnaire : le mode Agents
/// (`inser_agents_ui::thread::excerpt_inbox::receive_selection`), routé par la coquille. `text`
/// est la copie prise au moment du choix : rien n'est relu ensuite pour l'envoi.
#[derive(Clone, Debug, PartialEq, Deserialize, JsonSchema, Action)]
#[action(namespace = inser, no_json)]
pub struct AddSelectionToMessage {
    pub source: SelectionSource,
    /// Première et dernière lignes touchées par la sélection, incluses, à partir de 1.
    pub first_line: u32,
    pub last_line: u32,
    /// Colonnes en caractères, à partir de 0 : début dans la première ligne, fin (exclue) dans la
    /// dernière ; `None` : position inconnue (terminal).
    #[serde(default)]
    pub columns: Option<(u32, u32)>,
    /// Le texte rendu de la sélection, sans séquence de contrôle.
    pub text: String,
    /// Le fil visé (`task_id`) ; `None` : le destinataire propose le fil actif.
    #[serde(default)]
    pub target: Option<String>,
}

/// Ouvrir l'aperçu Markdown d'un fichier.
#[derive(Clone, Debug, PartialEq, Deserialize, JsonSchema, Action)]
#[action(namespace = inser, no_json)]
pub struct OpenPreview {
    pub file: FileKey,
    pub side: bool,
}

// --- Remote SSH (inser-remote → inser-editor, propriétaire du workspace) -----------------

/// Ouvrir un dossier distant choisi dans le sélecteur : seul dans le workspace (`replace`),
/// ou ajouté aux dossiers ouverts. `machine` est déjà connectée (`ssh:<user>@<alias>:<port>`).
#[derive(Clone, Debug, PartialEq, Deserialize, JsonSchema, Action)]
#[action(namespace = inser, no_json)]
pub struct AddRemoteFolder {
    pub machine: String,
    /// Chemin POSIX absolu sur la machine.
    pub path: String,
    pub remote: RemoteTag,
    pub replace: bool,
}

/// Retirer du workspace tous les dossiers d'une machine (« Se déconnecter »).
#[derive(Clone, Debug, PartialEq, Deserialize, JsonSchema, Action)]
#[action(namespace = inser, no_json)]
pub struct RemoveMachineFolders {
    pub machine: String,
}

/// La connexion d'une machine est perdue : ses dossiers passent hors ligne.
#[derive(Clone, Debug, PartialEq, Deserialize, JsonSchema, Action)]
#[action(namespace = inser, no_json)]
pub struct MachineOffline {
    pub machine: String,
    pub message: String,
}

/// Remonter les dossiers d'une machine (reconnectée, ou « Reconnecter » d'un dossier hors ligne).
#[derive(Clone, Debug, PartialEq, Deserialize, JsonSchema, Action)]
#[action(namespace = inser, no_json)]
pub struct RemountMachine {
    pub machine: String,
}

/// Ouvrir un dossier local seul dans le mode Editor (« Ouvrir dans le mode Editor » d'une session).
#[derive(Clone, Debug, PartialEq, Deserialize, JsonSchema, Action)]
#[action(namespace = inser, no_json)]
pub struct OpenFolderAlone {
    pub path: String,
}

/// Choisir un dossier sur une machine SSH déjà connectée (sélecteur d'inser-remote) : seul
/// dans le workspace (`add` faux, Ctrl+O connecté), ou ajouté (« Dossier sur <hôte>… » de
/// l'explorateur). Gestionnaire : inser-remote, qui répond par `AddRemoteFolder`.
#[derive(Clone, Debug, PartialEq, Deserialize, JsonSchema, Action)]
#[action(namespace = inser, no_json)]
pub struct PickRemoteFolder {
    pub machine: String,
    pub add: bool,
}
