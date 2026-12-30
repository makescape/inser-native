//! Pilotage par mcp-app-desktop (feature `automation`) : le pont, et les commandes que son
//! outil `invoke` peut appeler. Elles remplacent ce qu'un agent ne peut pas faire par la
//! fenêtre : répondre à un sélecteur de fichiers du système, par exemple.

use inser_core::i18n::tr;
use inser_core::tr_format;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::{App, Pixels, Size, px, size};
use serde_json::{Value, json};

/// Les scénarios qui imposent une géométrie passent avant la taille d'écran.
pub fn initial_size(cx: &App, fallback: Size<Pixels>) -> Size<Pixels> {
    if let Ok(value) = std::env::var("INSER_AUTOMATION_WINDOW_SIZE") {
        match window_size(&value) {
            Ok((width, height)) => return size(px(f32::from(width)), px(f32::from(height))),
            Err(reason) => eprintln!("{}", tr_format!(
                "{reason}. Using the default window size.",
                "{reason}. Taille par défaut conservée."
            )),
        }
    }
    cx.primary_display()
        .map(|display| default_window_size(display.bounds().size))
        .unwrap_or(fallback)
}

/// L'écran et la fenêtre s'expriment tous deux en points logiques. Le centrage
/// de GPUI limite ensuite la fenêtre à l'espace disponible hors menu et Dock.
fn default_window_size(display: Size<Pixels>) -> Size<Pixels> {
    size(
        (display.width * 0.75).round().clamp(px(720.), px(7680.)),
        (display.height * 0.75).round().clamp(px(480.), px(4320.)),
    )
}

/// Dimensions logiques reproductibles, indépendantes du Retina et du profil utilisateur.
fn window_size(value: &str) -> Result<(u16, u16), &'static str> {
    let invalid = tr(
        "INSER_AUTOMATION_WINDOW_SIZE expects a size between 720x480 and 7680x4320",
        "INSER_AUTOMATION_WINDOW_SIZE attend une taille de 720x480 à 7680x4320",
    );
    let (width, height) = value.split_once('x').ok_or(invalid)?;
    let width: u16 = width.parse().map_err(|_| invalid)?;
    let height: u16 = height.parse().map_err(|_| invalid)?;
    if !(720..=7680).contains(&width) || !(480..=4320).contains(&height) {
        return Err(invalid);
    }
    Ok((width, height))
}

/// Où en est la dernière commande de paquet lancée par le pilotage.
#[derive(Clone)]
enum PackageJob {
    Idle,
    Running,
    Done(Value),
    Failed(String),
}

fn test_profile(cx: &App) -> Value {
    use inser_agents::store::{AgentsStore, HarnessLink};
    let Some(store) = AgentsStore::try_global(cx) else { return json!({"state": "pending"}) };
    let store = store.read(cx);
    if matches!(store.link, HarnessLink::Lost { .. }) {
        return json!({"state": "failed", "reason": tr("Harness disconnected", "Harness déconnecté")});
    }
    if !matches!(store.link, HarnessLink::Ready) || !store.connected || store.switching_harness() {
        return json!({"state": "pending"});
    }
    inser_ui::core::CoreHandle::get(cx).harness.automation_profile(store.epoch)
}

/// Aucun chemin du pont. Vérifier la connexion active et les deux dossiers du profil de recette.
fn test_root(profile: &Value) -> Option<PathBuf> {
    let root = PathBuf::from(std::env::var_os("INSER_E2E_ROOT")?).canonicalize().ok()?;
    let tmp = std::env::temp_dir().canonicalize().ok()?;
    if root.parent() != Some(tmp.as_path()) || profile["state"] != "ready" || profile["fallback"] != false || profile["rpcProtocol"] != 4 {
        return None;
    }
    let host = match profile["family"].as_str()? {
        "kernel" => "orcharness",
        "bash" => "orcharness-bash",
        _ => return None,
    };
    if PathBuf::from(std::env::var_os("INSER_DATA_DIR")?).canonicalize().ok()? != root.join("inser")
        || PathBuf::from(profile["dataDir"].as_str()?).canonicalize().ok()? != root.join(host)
    {
        return None;
    }
    Some(root)
}

fn test_projects(profile: &Value) -> Option<PathBuf> {
    let projects = test_root(profile)?.join("projet");
    for folder in ["api", "client"] {
        let file = projects.join(folder).join("src/index.rs");
        if file.canonicalize().ok()? != file || !file.is_file() {
            return None;
        }
    }
    Some(projects)
}

/// D44, D60 et D62 acceptent uniquement les deux journaux du profil jetable du lanceur.
fn test_histories(profile: &Value) -> Option<PathBuf> {
    if std::env::var("INSER_E2E_FS09").ok().as_deref() != Some("1") {
        return None;
    }
    let root = test_root(profile)?;
    let configured = PathBuf::from(std::env::var_os("INSER_E2E_ROOT")?);
    history_corpus(&configured, &root)
}

fn history_corpus(configured: &std::path::Path, root: &std::path::Path) -> Option<PathBuf> {
    let name = root.file_name()?.to_str()?;
    let suffix = ["D44", "D60", "D62"].into_iter().find_map(|s| name.strip_prefix(&format!("inser-e2e-{s}-")))?;
    if suffix.len() != 6 || !suffix.bytes().all(|b| b.is_ascii_alphanumeric())
        || !configured.symlink_metadata().ok()?.is_dir() || configured.canonicalize().ok()? != root
        || configured.parent()?.canonicalize().ok()? != std::env::temp_dir().canonicalize().ok()?
    {
        return None;
    }
    let corpus = root.join("fs09");
    if !corpus.symlink_metadata().ok()?.is_dir() || !root.join("Abricot").symlink_metadata().ok()?.is_dir() {
        return None;
    }
    let files = corpus.read_dir().ok()?.take(3).collect::<std::io::Result<Vec<_>>>().ok()?;
    if files.len() != 2 {
        return None;
    }
    for name in ["codex.jsonl", "claude.jsonl"] {
        let file = corpus.join(name);
        let metadata = file.symlink_metadata().ok()?;
        if !metadata.is_file() || !(1..=8192).contains(&metadata.len()) || file.canonicalize().ok()? != file {
            return None;
        }
        #[cfg(unix)]
        if std::os::unix::fs::MetadataExt::nlink(&metadata) != 1 {
            return None;
        }
    }
    Some(corpus)
}

pub fn init(cx: &mut App) {
    gpui_mcp_app_desktop::init(cx);

    // Le pilotage reste en arrière-plan par défaut. Un test de dépôt entre
    // fenêtres doit pouvoir placer la cible au premier plan, comme le ferait
    // un clic dans la barre de titre avant de commencer le glissement.
    gpui_mcp_app_desktop::register(cx, "activate_window", |_, window, cx| {
        cx.activate(true);
        window.activate_window();
        Ok(json!({ "requested": true }))
    });

    // Uniquement le profil de la connexion prête, sans relancer le daemon
    // ni attendre une réponse réseau sur le thread de la fenêtre.
    gpui_mcp_app_desktop::register(cx, "harness_test_profile", |_, _, cx| Ok(test_profile(cx)));
    gpui_mcp_app_desktop::register(cx, "harness_test_roots", |args, window, cx| {
        if !args.as_object().is_some_and(|args| args.is_empty()) {
            return Err("D34 · aucun argument attendu".into());
        }
        let projects = test_projects(&test_profile(cx)).ok_or("D34 · profil temporaire et dépôts de recette requis")?;
        inser_agents_shell::quick_start::QuickStart::pick_test_folder(projects, window, cx)?;
        Ok(json!({"requested": true}))
    });

    // Le code d'association affiché, sans presse-papiers ni lecture d'écran : profil jetable seulement.
    gpui_mcp_app_desktop::register(cx, "nearby_test_code", |_, _, cx| {
        test_root(&test_profile(cx)).ok_or("profil temporaire de recette requis")?;
        let nearby = inser_agents::nearby::Nearby::global(cx);
        let code = nearby.read(cx).invited.as_ref().map(|i| i.code.to_string());
        Ok(json!({ "code": code.ok_or("aucun code affiché")? }))
    });

    gpui_mcp_app_desktop::register(cx, "harness_test_import", |args, window, cx| {
        if !args.as_object().is_some_and(|args| args.is_empty()) {
            return Err("D44/D60/D62 · aucun argument attendu".into());
        }
        let corpus = test_histories(&test_profile(cx)).ok_or("D44/D60/D62 · profil temporaire et corpus de recette requis")?;
        inser_agents_shell::quick_start::QuickStart::pick_test_histories(corpus, window, cx)?;
        Ok(json!({"requested": true}))
    });

    let job = Rc::new(RefCell::new(PackageJob::Idle));
    // `harness_install_package { "path": … }` : comme « Installer un paquet… » de Réglages ›
    // Application, avec le chemin au lieu du sélecteur de fichiers. Répond aussitôt ; la suite
    // se lit par `harness_package_job`.
    gpui_mcp_app_desktop::register(cx, "harness_install_package", {
        let job = job.clone();
        move |args, _window, cx| {
            let path = args.get("path").and_then(Value::as_str).ok_or(tr(
                "Expected a “path” argument (.tar.gz archive or folder)",
                "argument « path » attendu (archive .tar.gz ou dossier)",
            ))?;
            if matches!(*job.borrow(), PackageJob::Running) {
                return Err(tr("A package operation is already in progress", "une commande de paquet est déjà en cours").into());
            }
            *job.borrow_mut() = PackageJob::Running;
            let install = inser_agents::store::AgentsStore::install_harness_package(PathBuf::from(path), cx);
            let job = job.clone();
            cx.spawn(async move |_| {
                *job.borrow_mut() = match install.await {
                    Ok(p) => PackageJob::Done(json!({ "id": p.id, "name": p.name, "build": p.build })),
                    Err(e) => PackageJob::Failed(e),
                };
            })
            .detach();
            Ok(json!({ "state": "running" }))
        }
    });
    // `harness_remove_package` : comme « Retirer ».
    gpui_mcp_app_desktop::register(cx, "harness_remove_package", {
        let job = job.clone();
        move |_args, _window, cx| {
            if matches!(*job.borrow(), PackageJob::Running) {
                return Err(tr("A package operation is already in progress", "une commande de paquet est déjà en cours").into());
            }
            *job.borrow_mut() = PackageJob::Running;
            let remove = inser_agents::store::AgentsStore::remove_harness_package(cx);
            let job = job.clone();
            cx.spawn(async move |_| {
                *job.borrow_mut() = match remove.await {
                    Ok(()) => PackageJob::Done(json!({ "removed": true })),
                    Err(e) => PackageJob::Failed(e),
                };
            })
            .detach();
            Ok(json!({ "state": "running" }))
        }
    });
    // `harness_package_job` : où en est la dernière de ces commandes.
    gpui_mcp_app_desktop::register(cx, "harness_package_job", move |_args, _window, _cx| {
        Ok(match job.borrow().clone() {
            PackageJob::Idle => json!({ "state": "idle" }),
            PackageJob::Running => json!({ "state": "running" }),
            PackageJob::Done(result) => json!({ "state": "done", "result": result }),
            PackageJob::Failed(error) => json!({ "state": "failed", "error": error }),
        })
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(unix)]
    fn d44_seuls_les_deux_journaux_du_profil_direct_sont_acceptes() {
        check_history_profile("D44");
    }

    #[test]
    #[cfg(unix)]
    fn d60_journaux_directs_seulement() {
        check_history_profile("D60");
    }

    #[test]
    #[cfg(unix)]
    fn d62_journaux_directs_seulement() {
        check_history_profile("D62");
    }

    #[cfg(unix)]
    fn check_history_profile(scenario: &str) {
        use std::{fs, os::unix::fs::symlink};

        struct Profile(PathBuf);
        impl Drop for Profile {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }

        let name = format!("inser-e2e-{scenario}-{:06}", std::process::id() % 1_000_000);
        let root = std::env::temp_dir().canonicalize().unwrap().join(&name);
        fs::create_dir(&root).unwrap();
        let _profile = Profile(root.clone());
        let corpus = root.join("fs09");
        fs::create_dir(&corpus).unwrap();
        fs::create_dir(root.join("Abricot")).unwrap();
        let codex = corpus.join("codex.jsonl");
        let claude = corpus.join("claude.jsonl");
        let selected = || history_corpus(&root, &root);
        fs::write(&codex, "{}\n").unwrap();
        assert!(selected().is_none());
        fs::write(&claude, "{}\n").unwrap();
        assert_eq!(selected(), Some(corpus.clone()));
        fs::write(corpus.join("autre"), "x").unwrap();
        assert!(selected().is_none());
        fs::remove_file(corpus.join("autre")).unwrap();
        fs::write(&claude, vec![b'x'; 8193]).unwrap();
        assert!(selected().is_none());
        fs::remove_file(&claude).unwrap();
        fs::hard_link(&codex, &claude).unwrap();
        assert!(selected().is_none());
        fs::remove_file(&claude).unwrap();
        symlink(&codex, &claude).unwrap();
        assert!(selected().is_none());
        fs::remove_file(&claude).unwrap();
        fs::write(&claude, "{}\n").unwrap();
        let nested = root.join(name);
        fs::create_dir(&nested).unwrap();
        fs::rename(&corpus, nested.join("fs09")).unwrap();
        fs::create_dir(nested.join("Abricot")).unwrap();
        assert!(history_corpus(&nested, &nested).is_none());
        symlink(nested.join("fs09"), &corpus).unwrap();
        assert!(selected().is_none());
    }

    #[test]
    fn trois_quarts_de_lecran_en_points_logiques() {
        assert_eq!(default_window_size(size(px(1728.), px(1117.))), size(px(1296.), px(838.)));
        assert_eq!(default_window_size(size(px(1440.), px(900.))), size(px(1080.), px(675.)));
        assert_eq!(default_window_size(size(px(800.), px(600.))), size(px(720.), px(480.)));
    }

    #[test]
    fn dimensions_de_la_fenetre_pilotee() {
        assert_eq!(window_size("720x480"), Ok((720, 480)));
        assert_eq!(window_size("1280x800"), Ok((1280, 800)));
        for value in ["", "800", "720x479", "719x500", "720x480x2", "1.5x720", "65536x600", "9000x700"] {
            assert!(window_size(value).is_err(), "{value}");
        }
    }
}
