//! Mode Editor, partie « workbench » : recherche dans les fichiers, vue Git et sa branche
//! en barre d'état, palette (commandes, ouverture rapide, aller à la ligne), page des
//! réglages de l'éditeur, consommation d'inser, menus flottants.
//!
//! `init(cx)` après `gpui_kit::init`, `inser_ui::appearance::init`, `CoreHandle::init` et
//! `WorkspaceHandle::init`, avant d'ouvrir les fenêtres ; puis les vues : `Search::new`,
//! `GitPanel::new`, `EditorSettings::new`, `AppUsage::new`, et `git_status_item` pour la
//! barre d'état. La palette est une couche de chaque fenêtre (plugin du `Root`) : rien à
//! brancher, Ctrl+Maj+P, Ctrl+P et Ctrl+G l'ouvrent (actions `CommandPalette`, `QuickOpen`,
//! `GoToLine`).

pub mod commands;
pub mod file_icon;
pub mod git;
pub mod live;
pub mod menu;
pub mod palette;
pub mod paths;
pub mod search;
pub mod settings;
mod ui;
pub mod usage;

pub use git::{GitPanel, git_status_item};
pub use menu::{Menu, MenuItem, MenuPlacement, menu_popup};
pub use search::Search;
pub use settings::EditorSettings;
pub use usage::{AppUsage, UsageMonitor};

use gpui_kit::App;

/// Actions, raccourcis, commandes de la palette, modèles globaux et surveillance des racines.
pub fn init(cx: &mut App) {
    search::view_init(cx);
    settings::init(cx);
    palette::init(cx);
    commands::init(cx);
    live::init(cx);
}
