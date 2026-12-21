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
    gpui_mcp_app_desktop::register(cx, "harness_test_profile", |_, _, cx| {
        use inser_agents::store::{AgentsStore, HarnessLink};
        let Some(store) = AgentsStore::try_global(cx) else { return Ok(json!({"state": "pending"})) };
        let store = store.read(cx);
        if matches!(store.link, HarnessLink::Lost { .. }) {
            return Ok(json!({"state": "failed", "reason": tr("Harness disconnected", "Harness déconnecté")}));
        }
        if !matches!(store.link, HarnessLink::Ready) || !store.connected || store.switching_harness() {
            return Ok(json!({"state": "pending"}));
        }
        Ok(inser_ui::core::CoreHandle::get(cx).harness.automation_profile(store.epoch))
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
