//! Exemple autonome : les réglages du mode Agents (navigation et page), sur le harness simulé
//! si `INSER_HARNESS=mock` (ou sans backend).
//!
//! `INSER_DATA_DIR=<dossier temporaire> INSER_HARNESS=mock cargo run -p inser-agents-settings --example settings -- --page usage`
//!
//! Options : `--page <nom>` (`defaults`, `usage`, `engines`, `engine:claude`, … : la clé de
//! `settings_page_key`), `--query <texte>` (recherche de la navigation), `--engines-open`
//! (moteurs dépliés sous « Agents »), `--light` (thème clair). Rien n'est simulé au clavier ni à
//! la souris : l'état se pilote par ces options.

use gpui_kit::component::TitleBar;
use gpui_kit::{AppContext as _, Bounds, WindowBounds, WindowOptions, px, size};
use inser_agents::store::AgentsStore;
use inser_agents_settings::{AgentsSettings, SettingsPage};

fn arg(name: &str) -> Option<String> {
    let args: Vec<String> = std::env::args().collect();
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1).cloned()).or_else(|| {
        let prefix = format!("{name}=");
        args.iter().find_map(|a| a.strip_prefix(&prefix).map(str::to_string))
    })
}

fn flag(name: &str) -> bool {
    std::env::args().any(|a| a == name)
}

fn main() {
    gpui_kit::application().with_assets(gpui_kit::assets::AllAssets).run(move |cx| {
        gpui_kit::init(cx);
        inser_ui::fonts::load(cx);
        let paths = inser_ui::core::paths();
        inser_ui::appearance::init(paths.data_dir.as_ref().map(|d| d.join("appearance.json")), None, cx);
        if flag("--light") {
            inser_ui::appearance::set(cx, |a| a.theme = inser_ui::tokens::ThemeChoice::Light);
        }
        // Sans `INSER_HARNESS=mock`, le vrai daemon si le backend démarre.
        if std::env::var("INSER_HARNESS").as_deref() != Ok("mock")
            && let Err(e) = inser_ui::core::CoreHandle::init(paths, cx)
        {
            eprintln!("{}", inser_core::tr_format!(
                "Settings backend unavailable ({e}). Using the mock harness.",
                "settings : backend indisponible ({e}), harness simulé"
            ));
        }
        inser_ui::workspace::WorkspaceHandle::init(cx);
        inser_agents::init(cx);
        inser_agents_ui::init(cx);
        inser_agents_settings::init(cx);

        let store = AgentsStore::global(cx);
        store.update(cx, |s, cx| s.connect(cx)).detach();
        let page = arg("--page").and_then(|p| SettingsPage::from_key(&p));
        store.update(cx, |s, cx| {
            s.open_settings(None, cx);
            if let Some(page) = page {
                s.show_settings_page(page, cx);
            }
            if flag("--engines-open") {
                s.toggle_settings_engines(Some(true), cx);
            }
        });

        let bounds = Bounds::centered(None, size(px(1280.0), px(820.0)), cx);
        let options = WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..TitleBar::window_options() };
        let query = arg("--query");
        gpui_kit::open_window(options, cx, move |window, cx| {
            window.set_window_title(inser_core::i18n::tr("Inser — Agent settings", "Inser — réglages des agents"));
            let view = cx.new(|cx| AgentsSettings::new(window, cx));
            if let Some(q) = query {
                let nav = view.read(cx).nav().clone();
                nav.update(cx, |n, cx| n.set_query(&q, window, cx));
            }
            view
        })
        .unwrap_or_else(|e| panic!("{}: {e:?}", inser_core::i18n::tr("Could not open the window", "Ouverture de la fenêtre impossible")));
        cx.activate(true);
    });
}
