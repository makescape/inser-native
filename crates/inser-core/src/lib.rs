//! Backend d'inser, sans Tauri. Chaque ancienne commande `#[tauri::command]` est une
//! fonction libre `pub` de son module (même nom), qui prend l'état (`&AppState`,
//! `&Arc<HarnessState>`…) en premier paramètre ; voir `API.md`.
//!
//! Les fonctions `async` attendent un runtime tokio : celui de `Core::runtime()`.

pub mod app_update;
pub mod backend;
pub(crate) mod catalog;
pub use catalog::sha256_of_bytes;
pub mod commands;
pub mod control_mcp;
pub(crate) mod file_lock;
pub mod git;
pub mod harness;
pub mod i18n;
pub mod local_activity;
pub mod lsp;
pub mod policy;
pub mod projects;
pub mod remote;
pub mod secrets;
pub mod session_panel;
pub mod store;
#[cfg(any(test, feature = "test-server"))]
pub(crate) mod test_wait;
pub mod usage;
pub mod workspaces;

#[cfg(feature = "test-server")]
pub use backend::ssh::test_server;

use std::path::PathBuf;
use std::sync::Arc;

use backend::local::LocalBackend;
pub use app_update::AppUpdateState;
pub use commands::AppState;
pub use harness::HarnessState;
pub use local_activity::LocalHistory;

/// Destinataire d'un flux d'événements (remplace `tauri::ipc::Channel<T>`). Appelé
/// depuis n'importe quel fil du runtime : à l'interface de repasser sur le sien.
pub type Sink<T> = Arc<dyn Fn(T) + Send + Sync>;

/// La préversion macOS a son propre profil. Les distributions et les lancements
/// de développement habituels gardent le dossier partagé avec Tauri.
pub const LOCAL_PREVIEW: bool = cfg!(all(target_os = "macos", feature = "local-preview"));
pub const APP_IDENTIFIER: &str = if LOCAL_PREVIEW { "dev.inser.app.preview" } else { "dev.inser.app" };

/// Dossiers de l'application (remplacent `AppHandle::path()`).
#[derive(Debug, Clone)]
pub struct Paths {
    /// `app_data_dir` de Tauri (`%APPDATA%\dev.inser.app` sous Windows) : la base des
    /// workspaces. `None` : introuvable, l'éditeur reste utilisable sans persistance.
    pub data_dir: Option<PathBuf>,
    /// `app_local_data_dir` de Tauri (`%LOCALAPPDATA%\dev.inser.app` sous Windows) : les
    /// paquets termorcharness y vivent, sous `codeharness` (voir `packages_dir`).
    pub local_data_dir: Option<PathBuf>,
}

impl Paths {
    /// Les dossiers que Tauri résolvait : `dirs::data_dir()` et `dirs::data_local_dir()`
    /// suivis de l'identifiant (Windows : Roaming / Local ; macOS : `~/Library/Application
    /// Support` ; Linux : `$XDG_DATA_HOME` ou `~/.local/share`).
    pub fn default_for_app() -> Self {
        Self {
            data_dir: dirs::data_dir().map(|d| d.join(APP_IDENTIFIER)),
            local_data_dir: dirs::data_local_dir().map(|d| d.join(APP_IDENTIFIER)),
        }
    }

    /// Dossier des paquets termorcharness. Il garde le nom d'avant le renommage du harness
    /// (`codeharness`) : les paquets déjà installés y sont, et l'app Tauri partage ce dossier.
    pub fn packages_dir(&self) -> Option<PathBuf> {
        self.local_data_dir.as_ref().map(|d| d.join("codeharness"))
    }

    /// Dossier de la mise à jour d'inser : le bundle prêt, le marqueur de démarrage sain, le
    /// journal du remplacement, le retour arrière (`app_update`).
    pub fn app_update_dir(&self) -> Option<PathBuf> {
        self.local_data_dir.as_ref().map(|d| d.join("app-update"))
    }
}

/// Tout le backend : l'état des commandes, le harness, les historiques locaux, et le
/// runtime tokio qui fait tourner les fonctions `async` (Tauri le fournissait).
pub struct Core {
    pub app: Arc<AppState>,
    pub harness: Arc<HarnessState>,
    /// La mise à jour d'inser lui-même.
    pub app_update: Arc<AppUpdateState>,
    pub history: Arc<LocalHistory>,
    /// Serveur MCP de lecture d'Inser (US42) : éteint au départ, arrêté avec l'application.
    pub control_mcp: Arc<control_mcp::ControlMcp>,
    pub paths: Paths,
    runtime: Option<tokio::runtime::Runtime>,
    handle: tokio::runtime::Handle,
}

impl Core {
    /// Crée le runtime et l'état, puis ouvre la base des workspaces dans
    /// `paths.data_dir`, comme le `setup` de Tauri. Un échec de la base n'empêche
    /// jamais le lancement (AC-2.7) : `workspaces::store_status` le dit.
    pub fn new(paths: Paths) -> std::io::Result<Self> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .thread_name("inser-core")
            .build()?;
        let handle = runtime.handle().clone();
        let app = Arc::new(AppState::new(Arc::new(LocalBackend)));
        workspaces::open_store(&app, paths.data_dir.as_deref());
        Ok(Self {
            app,
            harness: Arc::new(HarnessState::new(paths.packages_dir())),
            app_update: Arc::new(AppUpdateState::new(paths.app_update_dir())),
            // Cache des historiques locaux : propre à la machine, gardé d'un lancement à l'autre.
            history: Arc::new(match &paths.local_data_dir {
                Some(dir) => LocalHistory::with_cache(dir.join("local-activity-cache.json")),
                None => LocalHistory::default(),
            }),
            control_mcp: Arc::new(control_mcp::ControlMcp::new()),
            paths,
            runtime: Some(runtime),
            handle,
        })
    }

    /// Le runtime où lancer les fonctions `async` du crate (`runtime().spawn(…)`,
    /// `runtime().block_on(…)` hors d'un fil du runtime).
    pub fn runtime(&self) -> &tokio::runtime::Handle {
        &self.handle
    }

    /// Fermeture de l'application (fenêtre détruite et sortie, sous Tauri) : aucun shell
    /// ne survit à l'éditeur, la base est refermée, le daemon termorcharness s'arrête avec
    /// ses agents (son journal les garde), un téléchargement de mise à jour d'inser s'arrête,
    /// le serveur MCP de lecture retire autorisations, voies et flux. Plusieurs appels sont
    /// sans danger.
    pub fn shutdown(&self) {
        self.control_mcp.shutdown();
        self.app.shutdown();
        self.harness.shutdown();
        self.app_update.shutdown();
    }
}

impl Drop for Core {
    fn drop(&mut self) {
        self.shutdown();
        // Les tâches encore en vol ne retiennent pas la fermeture.
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `Core` ouvre la base dans `data_dir`, fait tourner les commandes dans son runtime
    /// et se ferme proprement.
    #[test]
    fn core_opens_the_store_runs_commands_and_shuts_down() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::new(Paths {
            data_dir: Some(dir.path().join("data")),
            local_data_dir: Some(dir.path().join("local")),
        })
        .unwrap();
        assert!(workspaces::store_status(&core.app).ok);
        let app = Arc::clone(&core.app);
        let root = dir.path().to_path_buf();
        let entries = core
            .runtime()
            .block_on(async move { commands::fs_read_dir(&app, commands::LOCAL.into(), root).await })
            .unwrap();
        assert!(entries.iter().any(|e| e.name == "data" && e.is_dir));
        core.shutdown();
        assert!(!workspaces::store_status(&core.app).ok);
        drop(core);
    }

    /// US42 : le serveur de lecture est éteint au lancement et ne survit pas à la fermeture.
    #[test]
    fn control_mcp_eteint_au_lancement_et_ferme_avec_core() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::new(Paths { data_dir: Some(dir.path().join("data")), local_data_dir: Some(dir.path().join("local")) }).unwrap();
        assert!(!core.control_mcp.enabled());
        assert!(core.control_mcp.clients().is_empty());
        core.control_mcp.set_enabled(true);
        assert!(core.control_mcp.enabled());
        core.shutdown();
        assert!(!core.control_mcp.enabled());
        core.control_mcp.set_enabled(true);
        assert!(!core.control_mcp.enabled(), "rallumé après la fermeture");
    }
}
