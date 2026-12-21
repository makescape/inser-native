//! Exemple autonome : le mode Agents complet (barre de titre du mode Agents + corps), sur le
//! harness simulé.
//!
//! `INSER_DATA_DIR=<dossier temporaire> INSER_HARNESS=mock cargo run -p inser-agents-shell --example agents -- [options]`
//!
//! Options (l'état se pilote ainsi, jamais par des touches simulées) :
//! - `--view=board|sessions|new|settings` : l'écran de départ (Board par défaut) ;
//! - `--panes=1|2` : en vue sessions, une ou deux sessions (côte à côte) ; `--rows` : empilées ;
//! - `--context` / `--no-context` : panneau de contexte ouvert ou fermé ; `--session-panel` : la carte ;
//! - `--palette[=TEXTE]` : la palette Ctrl+K ouverte ;
//! - `--dialog=add-project|delete|delete-sessions` : un dialogue ouvert ;
//! - `--no-nav` : barre latérale repliée ; `--down` : harness arrêté (diagnostic).

use gpui_kit::component::TitleBar;
use gpui_kit::{
    AppContext, Bounds, Context, Entity, IntoElement, ParentElement, Render, Styled, Window, WindowBounds,
    WindowOptions, div, px, size,
};
use inser_agents::store::{AgentsEvent, AgentsStore, HarnessLink, Layout};
use inser_agents_shell::dialogs::{Dialog, show_dialog};
use inser_agents_shell::{AgentsTitleBar, AgentsView};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt;
use inser_ui::metrics::TITLE_BAR;
use inser_ui::primitives::chassis;

fn arg(name: &str) -> Option<String> {
    let prefix = format!("--{name}");
    std::env::args().skip(1).find_map(|a| {
        if a == prefix {
            Some(String::new())
        } else {
            a.strip_prefix(&format!("{prefix}=")).map(str::to_string)
        }
    })
}

struct Demo {
    title: AgentsTitleBar,
    agents: Entity<AgentsView>,
}

impl Render for Demo {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        chassis(cx)
            .size_full()
            .flex()
            .flex_col()
            .text_color(t.fg)
            .child(
                TitleBar::new()
                    .h(px(TITLE_BAR))
                    .bg(gpui_kit::transparent_black())
                    .border_0()
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .h_full()
                            .items_center()
                            .pl(px(6.0))
                            .child(self.title.leading.clone())
                            .child(self.title.trailing.clone()),
                    ),
            )
            .child(div().flex_1().min_h_0().child(self.agents.clone()))
    }
}

use gpui_kit::App;

/// Une fois le harness prêt : l'écran demandé.
fn apply_flags(store: &Entity<AgentsStore>, cx: &mut App) {
    let view = arg("view").unwrap_or_else(|| "board".into());
    store.update(cx, |s, cx| {
        let ids: Vec<String> = s.listed_tasks().iter().map(|t| t.task_id.clone()).collect();
        match view.as_str() {
            "sessions" => {
                let panes = arg("panes").and_then(|n| n.parse::<usize>().ok()).unwrap_or(1);
                if let Some(first) = ids.first() {
                    s.open_session(first, false, cx);
                }
                if panes > 1 {
                    s.set_layout(if arg("rows").is_some() { Layout::Rows } else { Layout::Cols }, cx);
                    if let Some(second) = ids.get(1) {
                        s.open_session(second, true, cx);
                    }
                } else {
                    s.set_layout(Layout::One, cx);
                }
            }
            "new" => s.new_session(None, cx),
            "settings" => s.open_settings(None, cx),
            _ => s.show_board(cx),
        }
        if arg("context").is_some() && !s.context_open {
            s.toggle_context(cx);
        }
        if arg("no-context").is_some() && s.context_open {
            s.toggle_context(cx);
        }
        if arg("no-nav").is_some() && s.nav_open {
            s.toggle_nav(cx);
        }
        if arg("dialog").as_deref() == Some("add-project") {
            s.set_adding_project(true, cx);
        }
    });
    if arg("session-panel").is_some()
        && let Some(id) = store.read(cx).shown_panes().get(store.read(cx).active_pane()).cloned()
    {
        use inser_agents::review::panel::SessionPanel;
        SessionPanel::global(cx).update(cx, |p, cx| p.open_for(&id, cx));
    }
    let ids: Vec<String> = store.read(cx).listed_tasks().iter().map(|t| t.task_id.clone()).collect();
    match arg("dialog").as_deref() {
        Some("delete") => {
            if let Some(id) = ids.first() {
                show_dialog(Dialog::Delete(id.clone()), cx);
            }
        }
        Some("delete-sessions") => {
            show_dialog(Dialog::DeleteSessions { ids: ids.iter().take(3).cloned().collect(), project: None }, cx)
        }
        _ => {}
    }
    if let Some(query) = arg("palette") {
        if !query.is_empty() {
            inser_agents_shell::palette::set_demo_query(query, cx);
        }
        // Les lignes se lisent à l'ouverture : laisser les transcripts (titres) arriver.
        let store = store.clone();
        cx.spawn(async move |cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(1500)).await;
            store.update(cx, |s, cx| s.set_palette_open(true, cx));
        })
        .detach();
    }
}

fn main() {
    if arg("down").is_some() {
        // SAFETY : au démarrage, avant tout fil d'exécution.
        unsafe { std::env::set_var("INSER_MOCK_HARNESS_DOWN", "daemon") };
    }
    if std::env::var_os("INSER_HARNESS").is_none() {
        // SAFETY : au démarrage, avant tout fil d'exécution.
        unsafe { std::env::set_var("INSER_HARNESS", "mock") };
    }
    gpui_kit::application().with_assets(gpui_kit::assets::AllAssets).run(move |cx| {
        gpui_kit::init(cx);
        inser_ui::fonts::load(cx);
        let paths = inser_ui::core::paths();
        inser_ui::appearance::init(None, None, cx);
        inser_core::i18n::init(inser_ui::InserTheme::get(cx).appearance.language);
        if let Err(e) = inser_ui::core::CoreHandle::init(paths, cx) {
            eprintln!("{}", tr_format!("agents: backend unavailable ({e})", "agents : backend indisponible ({e})"));
        }
        inser_ui::workspace::WorkspaceHandle::init(cx);
        inser_agents::init(cx);
        inser_agents_ui::init(cx);
        inser_agents_settings::init(cx);
        inser_agents_shell::init(cx);
        // L'emplacement des réglages, rempli comme le fera inser-app.
        inser_agents_shell::set_settings_factory(cx, |window, cx| inser_agents_shell::view::SettingsViews {
            page: cx.new(|cx| inser_agents_settings::SettingsPanel::new(window, cx)).into(),
            nav: Some(cx.new(|cx| inser_agents_settings::SettingsNav::new(window, cx)).into()),
        });

        let store = AgentsStore::global(cx);
        let applied = std::cell::Cell::new(false);
        cx.subscribe(&store, move |store, event, cx| {
            if applied.get() {
                return;
            }
            // Prêt et les sessions arrivées (l'instantané suit le lien) ; harness arrêté : tout de suite.
            let s = store.read(cx);
            let ready = s.link == HarnessLink::Ready && !s.tasks.is_empty();
            let lost = matches!(event, AgentsEvent::LinkChanged(HarnessLink::Lost { .. }));
            if ready || lost {
                applied.set(true);
                // Laisser l'instantané et les premiers transcripts s'appliquer avant de naviguer.
                cx.spawn(async move |cx| {
                    cx.background_executor().timer(std::time::Duration::from_millis(800)).await;
                    cx.update(|cx| apply_flags(&store, cx));
                })
                .detach();
            }
        })
        .detach();

        let bounds = Bounds::centered(None, size(px(1440.0), px(900.0)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            ..TitleBar::window_options()
        };
        gpui_kit::open_window(options, cx, |window, cx| {
            window.set_window_title("Inser — agents");
            let title = AgentsTitleBar::new(window, cx);
            let agents = cx.new(|cx| AgentsView::new(window, cx));
            cx.new(|_| Demo { title, agents })
        })
        .unwrap_or_else(|e| panic!("{}: {e:?}", tr("Could not open the window", "Ouverture de la fenêtre impossible")));
        cx.activate(true);
    });
}
