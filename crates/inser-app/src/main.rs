//! inser natif : point d'entrée. Polices, apparence, workspace, raccourcis, puis la fenêtre.

// En release, pas de console derrière la fenêtre (en debug, elle garde les journaux).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(feature = "automation")]
mod automation;
mod keymap;
mod preview;
#[cfg(any(inser_mac_picker, feature = "automation"))]
mod window_capture;
mod notifications;
mod menus;
mod state;
mod shell;
mod slots;

use inser_core::i18n::tr;
use inser_core::tr_format;
use gpui_kit::component::TitleBar;
use gpui_kit::{AppContext, Bounds, TitlebarOptions, WindowBounds, WindowOptions, point, px, size};


fn main() {
    let mut args = std::env::args_os().skip(1);
    match args.next() {
        Some(arg) if arg == "--harness-owner" => {
            let Some(dir) = args.next().filter(|_| args.next().is_none()) else { std::process::exit(1) };
            let code = inser_core::harness::service::run_owner_command(std::path::Path::new(&dir), inser_ui::core::paths().packages_dir());
            std::process::exit(code);
        }
        // US89 : le pont stdio d'un client MCP vers sa voie, avant toute interface, migration ou
        // lecture du profil ; sa sortie standard ne porte que les messages MCP.
        Some(arg) if arg == inser_core::control_mcp::BRIDGE_ARG => std::process::exit(inser_core::control_mcp::run_bridge_command(args)),
        _ => {}
    }

    gpui_kit::application().with_assets(gpui_kit::assets::AllAssets).run(move |cx| {
        gpui_kit::init(cx);
        inser_ui::fonts::load(cx);
        // Les mêmes dossiers que l'app Tauri (`%APPDATA%\dev.inser.app`) : base des workspaces reprise.
        let paths = inser_ui::core::paths();
        let data_dir = paths.data_dir.clone();
        // Première fois : reprise des préférences de l'app Tauri (localStorage de sa webview).
        let report = inser_migrate::import_tauri_data(&paths);
        inser_ui::appearance::init(paths.data_dir.as_ref().map(|d| d.join("appearance.json")), None, cx);
        inser_core::i18n::init(inser_ui::InserTheme::get(cx).appearance.language);
        eprintln!("inser: {report}");
        if let Err(e) = inser_ui::core::CoreHandle::init(paths, cx) {
            eprintln!("{}", tr_format!("inser: backend unavailable ({e})", "inser : backend indisponible ({e})"));
            std::process::exit(1);
        }
        #[cfg(target_os = "macos")]
        if !std::env::var("INSER_HARNESS").is_ok_and(|v| v == "mock")
            && let Ok(program) = std::env::current_exe()
        {
            inser_ui::core::CoreHandle::get(cx).harness.declare_service_entry(inser_core::harness::service::Entry {
                program,
                args: vec!["--harness-owner".into()],
            });
        }
        inser_ui::workspace::WorkspaceHandle::init(cx);
        keymap::init(cx);
        // Fonctionnalités : l'éditeur (propriétaire du workspace) d'abord ; le LSP s'attache
        // à ses tampons, le Remote fournit la connexion des dossiers distants.
        inser_remote::init(cx);
        inser_lsp::init(cx);
        inser_terminal::init(cx);
        inser_workbench::init(cx);
        // Mode Agents : modèle, kit d'interface, réglages, vue racine (cet ordre).
        inser_agents::init(cx);
        {
            use inser_agents::review::files::compare::{CoreSource, DiffCompare};
            let local = CoreSource { machine: inser_core::commands::LOCAL.into() };
            DiffCompare::global(cx).update(cx, |d, cx| d.set_source(Some(std::rc::Rc::new(local)), cx));
        }
        inser_agents_ui::init(cx);
        // US08 : lecteur des PR citées (gh, lecture seule bornée) ; refusé de lui-même sous harness
        // simulé ou sans Core, la PR reste alors un lien seul.
        if let Err(e) = inser_agents_ui::thread::references::install_pull_source(cx)
            && std::env::var("INSER_HARNESS").as_deref() != Ok("mock")
        {
            eprintln!("inser: pull request reader: {e}");
        }
        #[cfg(any(inser_mac_picker, feature = "automation"))]
        window_capture::init(cx);
        preview::init(cx);
        inser_agents_settings::init(cx);
        inser_agents_shell::init(cx);
        notifications::init(cx);
        // US26 : le service des appareils virtuels de la machine (simulateurs iOS, émulateurs Android).
        // Le construire ne lance aucun outil : simctl et adb ne tournent qu'à la demande, depuis l'onglet
        // Appareils. Sous harness simulé, seul le banc synthétique de recette peut être posé.
        if std::env::var("INSER_HARNESS").as_deref() != Ok("mock")
            && let Some(dir) = data_dir.as_ref()
        {
            use inser_core::backend::devices::android::AdbAdapter;
            use inser_core::backend::devices::ios::SimctlAdapter;
            use inser_core::backend::devices::tools::{ProcessRunner, android_sdk_candidates, simctl_candidates};
            use inser_core::backend::devices::{DeviceAdapter, DeviceBench, Ledger, system_clock};
            let runner = std::sync::Arc::new(ProcessRunner::new(inser_ui::core::CoreHandle::get(cx).runtime().clone()));
            let env = |k: &str| std::env::var(k).ok();
            let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(std::path::PathBuf::from);
            let ios = SimctlAdapter::new(runner.clone(), simctl_candidates(&env), dir.join("device-captures"));
            let android = AdbAdapter::new(runner, android_sdk_candidates(&env, home));
            let adapters: Vec<std::sync::Arc<dyn DeviceAdapter>> = vec![std::sync::Arc::new(ios), std::sync::Arc::new(android)];
            let bench = DeviceBench::new("local", adapters, Ledger::open(dir.join("device-reservations")), system_clock());
            inser_agents_ui::device_review::set_device_bench(Some(std::sync::Arc::new(bench)), cx);
        }
        // US20 : l'hôte réel des actions de projet (il refuse de lui-même sans Core ou sous harness
        // simulé ; ce refus attendu n'est pas signalé).
        if let Err(e) = inser_agents::review::terminals::project_actions::install_core_host(cx)
            && std::env::var("INSER_HARNESS").as_deref() != Ok("mock")
        {
            eprintln!("inser: project actions: {e}");
        }
        // Pilotage par mcp-app-desktop : inerte sans MCP_APP_DESKTOP_BRIDGE_PORT.
        #[cfg(feature = "automation")]
        {
            automation::init(cx);
            if std::env::var("INSER_MOCK_MCP").as_deref() == Ok("presence")
                && std::env::var("INSER_HARNESS").as_deref() == Ok("mock")
                && let Some(mock) = inser_agents::harness::harness_client(cx).mock()
            {
                use inser_agents::harness::McpStatus;
                use inser_agents::settings::mcp::auth_fixture::AuthFixture;
                use inser_agents::settings::mcp::fixture::{PresenceFixture, five_states, server};
                let presence = PresenceFixture::install(mock, &[
                    ("desk-1795932000000-a41c09", five_states()),
                    ("desk-1795933800000-7be2d1", vec![server("docs", McpStatus::Pending)]),
                ]);
                // US38 : autorisation simulée, terminée à la deuxième relecture ; lien `.invalid` inerte.
                AuthFixture::install(mock, &presence, &["desk-1795932000000-a41c09", "desk-1795933800000-7be2d1"]).complete_after(2);
            }
            if std::env::var("INSER_COMPARISON_DOUBLE").as_deref() == Ok("fixture")
                && let Err(reason) = inser_agents_shell::quick_start::comparison::install_fixture(cx)
            {
                eprintln!("{reason}");
            }
            // US47 : la bibliothèque de recette et ses trois fenêtres de lecteurs, seulement si elle est
            // demandée et sous harness simulé ; le dossier est neuf et hors des données réelles.
            if std::env::var_os(inser_agents_ui::thread::timeline::document::FIXTURE_ENV).is_some()
                && std::env::var("INSER_HARNESS").as_deref() == Ok("mock")
                && let Err(reason) = inser_agents_ui::thread::timeline::document::install_fixture(cx)
            {
                eprintln!("{reason}");
            }
            // US26 : le banc d'appareils synthétique de recette (iPhone, iPad, Pixel simulés), seulement
            // s'il est demandé, sous harness simulé ; ses réservations vivent dans le dossier de recette.
            // Aucun outil réel (simctl, adb) n'est construit ni lancé ici.
            if std::env::var("INSER_MOCK_DEVICES").as_deref() == Ok("preuve") && std::env::var("INSER_HARNESS").as_deref() == Ok("mock") {
                match std::env::var_os("INSER_E2E_ROOT").map(std::path::PathBuf::from).filter(|p| p.is_absolute() && p.is_dir()) {
                    Some(root) => {
                        use inser_core::backend::devices::{DeviceAdapter, DeviceBench, Ledger, synthetic, system_clock};
                        let (ios, android) = synthetic::recipe();
                        let adapters: Vec<std::sync::Arc<dyn DeviceAdapter>> = vec![ios, android];
                        let bench = DeviceBench::new("local", adapters, Ledger::open(root.join("device-reservations")), system_clock());
                        inser_agents_ui::device_review::set_device_bench(Some(std::sync::Arc::new(bench)), cx);
                    }
                    None => eprintln!("INSER_MOCK_DEVICES=preuve: INSER_E2E_ROOT is missing or not an absolute folder; no device bench installed."),
                }
            }
            // US20 : la recette des actions de projet (store en mémoire, aucun processus), seulement si
            // elle est demandée ; refus expliqué hors harness simulé.
            if let Err(reason) = inser_agents_ui::review::task_terminal::project_actions_panel::install_recipe_from_env(cx) {
                eprintln!("{reason}");
            }
            // US34 : la recette d'import (fichiers JSONL synthétiques) seulement si elle est demandée ;
            // elle refuse d'elle-même hors harness simulé ou hors du profil temporaire de recette.
            if std::env::var_os(inser_agents_shell::quick_start::imports::recipe::RECIPE_TRIGGER).is_some()
                && let Err(reason) = inser_agents_shell::quick_start::imports::recipe::install_recipe(cx)
            {
                eprintln!("{reason}");
            }
        }
        inser_agents_shell::set_settings_factory(cx, |window, cx| inser_agents_shell::view::SettingsViews {
            page: cx.new(|cx| inser_agents_settings::SettingsPanel::new(window, cx)).into(),
            nav: Some(cx.new(|cx| inser_agents_settings::SettingsNav::new(window, cx)).into()),
        });
        // `inser <dossier>` ouvre ce dossier ; sans argument, le dernier workspace.
        match std::env::args().skip(1).find(|a| !a.starts_with("--") && std::path::Path::new(a).is_dir()) {
            Some(dir) => inser_editor::init_with(inser_editor::Startup::OpenFolder(dir), cx),
            None => inser_editor::init(cx),
        }
        // Les raccourcis de l'éditeur réservés au mode Editor passent sous son contexte.
        keymap::finish(cx);
        // macOS : la barre de menus, après les raccourcis qu'elle affiche.
        menus::init(cx);

        // Pilotée par un agent (mcp-app-desktop), la fenêtre s'ouvre sans prendre le focus :
        // une relance de la boucle de dev ne passe pas devant le travail en cours.
        let piloted = cfg!(feature = "automation") && std::env::var_os("MCP_APP_DESKTOP_BRIDGE_PORT").is_some();
        let dimensions = size(px(1280.0), px(800.0));
        #[cfg(feature = "automation")]
        let dimensions = if piloted { automation::initial_size(cx, dimensions) } else { dimensions };
        let bounds = Bounds::centered(None, dimensions, cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(720.0), px(480.0))),
            // Cachée jusqu'à sa première image : sans cela, Windows montre un cadre noir
            // avant le premier rendu (l'app Tauri avait `backgroundColor` = châssis).
            show: piloted,
            focus: !piloted,
            // Les feux de macOS, centrés dans la barre de titre de 40 px (sans effet ailleurs).
            titlebar: Some(TitlebarOptions {
                traffic_light_position: Some(point(px(13.0), px(13.0))),
                ..TitleBar::title_bar_options()
            }),
            ..TitleBar::window_options()
        };
        // Le marqueur de démarrage sain d'une mise à jour d'inser : écrit une fois la première
        // image de la fenêtre dessinée, jamais avant l'interface (le script qui a lancé cette
        // version l'attend avant de retirer l'ancienne).
        let core = inser_ui::core::CoreHandle::get(cx);
        gpui_kit::open_window(options, cx, move |window, cx| {
            window.set_window_title("Inser");
            window.on_next_frame(move |_, _| core.app_update.mark_started());
            if !piloted {
                window.on_next_frame(|window, _| window.activate_window());
                // Sécurité : si aucune image n'arrive (fenêtre cachée non peinte), on l'affiche quand même.
                window
                    .spawn(cx, async move |cx| {
                        cx.background_executor().timer(std::time::Duration::from_millis(500)).await;
                        let _ = cx.update(|window, _| {
                            if !window.is_window_active() {
                                window.activate_window();
                            }
                        });
                    })
                    .detach();
            }
            cx.new(|cx| shell::Shell::new(window, cx))
        })
        .unwrap_or_else(|e| panic!("{}: {e:?}", tr("Could not open the window", "Ouverture de la fenêtre impossible")));
        if !piloted {
            cx.activate(true);
        }
    });
}
