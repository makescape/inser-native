//! Accès au backend depuis l'interface : `CoreHandle::get(cx)` → `Arc<Core>`.
//!
//! Les fonctions async d'`inser-core` tournent sur le runtime tokio de `Core` ; `run`
//! les y lance et rend un futur attendu sans bloquer depuis `cx.spawn` (thread UI GPUI).

use std::future::Future;
use std::sync::Arc;

use gpui_kit::{App, Global};
use inser_core::{Core, Paths};

pub struct CoreHandle(pub Arc<Core>);

impl Global for CoreHandle {}

impl CoreHandle {
    pub fn init(paths: Paths, cx: &mut App) -> std::io::Result<()> {
        let core = Arc::new(Core::new(paths)?);
        cx.set_global(CoreHandle(core));
        // Aucun shell, serveur de langage ni daemon ne survit à l'éditeur.
        cx.on_app_quit(|cx| {
            let core = cx.global::<CoreHandle>().0.clone();
            async move { core.shutdown() }
        })
        .detach();
        Ok(())
    }

    pub fn get(cx: &App) -> Arc<Core> {
        cx.global::<CoreHandle>().0.clone()
    }
}

/// Lance `f(core)` sur le runtime de `Core` et rend son résultat.
///
/// ```ignore
/// let entries = inser_ui::core::run(cx, |c| async move {
///     inser_core::commands::fs_read_dir(&c.app, "local".into(), path).await
/// });
/// cx.spawn(async move |this, cx| { let entries = entries.await; this.update(cx, |..| ..) }).detach();
/// ```
pub fn run<T, F, Fut>(cx: &App, f: F) -> impl Future<Output = T> + 'static + use<T, F, Fut>
where
    T: Send + 'static,
    F: FnOnce(Arc<Core>) -> Fut,
    Fut: Future<Output = T> + Send + 'static,
{
    let core = CoreHandle::get(cx);
    let handle = core.runtime().spawn(f(core.clone()));
    async move {
        match handle.await {
            Ok(v) => v,
            Err(e) => std::panic::resume_unwind(e.into_panic()),
        }
    }
}

/// Un `Sink<T>` d'inser-core dont les événements arrivent sur un canal lu côté UI :
/// `let (sink, mut rx) = sink_channel();` puis, dans `cx.spawn`, `while let Some(ev) = rx.next().await`.
pub fn sink_channel<T: Send + 'static>() -> (inser_core::Sink<T>, futures::channel::mpsc::UnboundedReceiver<T>) {
    let (tx, rx) = futures::channel::mpsc::unbounded();
    (Arc::new(move |ev: T| {
        let _ = tx.unbounded_send(ev);
    }), rx)
}

/// Dossiers de données de l'app. `INSER_DATA_DIR` les remplace (développement, exemples,
/// tests) : la base des workspaces réelle (`%APPDATA%\dev.inser.app`) n'est alors pas touchée.
pub fn paths() -> Paths {
    match std::env::var_os("INSER_DATA_DIR") {
        Some(dir) => {
            let dir = std::path::PathBuf::from(dir);
            Paths { data_dir: Some(dir.join("roaming")), local_data_dir: Some(dir.join("local")) }
        }
        None => Paths::default_for_app(),
    }
}

/// Archive des clés `localStorage` de l'app Tauri sans équivalent natif, écrite une fois par
/// `inser-migrate` dans le dossier de données (`tauri-local-storage.json`).
pub const TAURI_ARCHIVE: &str = "tauri-local-storage.json";

/// Valeur d'origine (texte JSON, tel que gardé par `localStorage`) de la clé `key` archivée
/// dans `dir` ; sert de valeur initiale à un magasin natif dont le fichier n'existe pas encore.
pub fn archived_local_storage(dir: &std::path::Path, key: &str) -> Option<String> {
    let text = std::fs::read_to_string(dir.join(TAURI_ARCHIVE)).ok()?;
    let archive: serde_json::Value = serde_json::from_str(&text).ok()?;
    match archive.get(key)? {
        serde_json::Value::String(s) => Some(s.clone()),
        other => Some(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn valeur_archivee_de_l_app_tauri() {
        let dir = std::env::temp_dir().join(format!("inser-archive-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(super::TAURI_ARCHIVE), r#"{"inser.settings":"{\"tabSize\":2}"}"#).unwrap();
        assert_eq!(super::archived_local_storage(&dir, "inser.settings").as_deref(), Some(r#"{"tabSize":2}"#));
        assert_eq!(super::archived_local_storage(&dir, "inser.ssh.recents"), None);
        std::fs::remove_dir_all(&dir).ok();
    }
}
