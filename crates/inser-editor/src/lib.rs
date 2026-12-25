//! Mode Editor d'inser : workspace (dossiers locaux et distants, session, workspaces
//! enregistrés), groupes d'éditeurs, explorateur, aperçu Markdown et diff.
//!
//! `init(cx)` installe le store, les actions et les commandes, puis restaure le dernier
//! workspace ; `EditorArea::new` est le corps de l'éditeur, `Explorer::new` la vue
//! Fichiers du panneau latéral.

pub mod actions;
pub mod explorer_logic;
pub mod icons;
pub mod languages;
pub mod layout;
pub mod links;
pub mod model;
pub mod paths;
pub mod recents;
pub mod session;
pub mod store;
#[cfg(test)]
pub(crate) mod test_wait;
pub mod views;

use gpui_kit::{App, AppContext};
use inser_ui::settings::SettingsHandle;

pub use store::{EditorHandle, EditorStore};
pub use views::editor_area::EditorArea;
pub use views::explorer::Explorer;

/// Ce que fait le démarrage.
pub enum Startup {
    /// Rouvre le dernier workspace (comme l'app), sinon l'accueil.
    RestoreLast,
    /// Ouvre ce dossier seul (exemple, ligne de commande).
    OpenFolder(String),
    /// Rien : l'accueil.
    Nothing,
}

/// Installe le mode Editor et restaure le dernier workspace.
pub fn init(cx: &mut App) {
    init_with(Startup::RestoreLast, cx);
}

pub fn init_with(startup: Startup, cx: &mut App) {
    if cx.has_global::<EditorHandle>() {
        return;
    }
    if !cx.has_global::<inser_ui::workspace::WorkspaceHandle>() {
        inser_ui::workspace::WorkspaceHandle::init(cx);
    }
    inser_ui::hooks::Hooks::set_file_icon(cx, icons::file_icon);
    let store = cx.new(EditorStore::new);
    cx.set_global(EditorHandle(store.clone()));
    // Le contrat `Workspace` suit le store ; tout changement enregistre la session.
    cx.observe(&store, |store, cx| {
        store.update(cx, |s, cx| {
            s.sync_contract(cx);
            s.schedule_save(cx);
        });
    })
    .detach();
    // Disposition de la coquille et terminaux : gardés dans la session.
    let ws = inser_ui::workspace::WorkspaceHandle::get(cx);
    cx.subscribe(&ws, |_, ev: &inser_ui::workspace::WorkspaceEvent, cx| {
        use inser_ui::workspace::WorkspaceEvent::{LayoutChanged, TerminalsChanged};
        if matches!(ev, LayoutChanged | TerminalsChanged)
            && let Some(store) = EditorHandle::try_get(cx)
        {
            store.update(cx, |s, cx| s.schedule_save(cx));
        }
    })
    .detach();
    // Réglages de l'éditeur : appliqués aux vues ouvertes.
    let settings = SettingsHandle::get(cx);
    cx.observe(&settings, move |_, cx| {
        if let Some(store) = EditorHandle::try_get(cx) {
            store.update(cx, |s, cx| s.apply_settings(cx));
        }
    })
    .detach();
    // La fermeture n'oublie rien : l'état est enregistré.
    cx.on_app_quit(|cx| {
        if let Some(store) = EditorHandle::try_get(cx) {
            store.update(cx, |s, cx| s.flush_session(cx));
        }
        async {}
    })
    .detach();
    actions::init(cx);
    store.update(cx, |s, cx| match startup {
        Startup::RestoreLast => s.startup(cx),
        Startup::OpenFolder(path) => {
            s.startup_without_restore(cx);
            s.open_folder_alone(model::FolderSpec::Local { path }, cx).detach();
        }
        Startup::Nothing => s.startup_without_restore(cx),
    });
}
