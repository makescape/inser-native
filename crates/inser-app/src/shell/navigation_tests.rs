//! La vraie coquille, sur le TestPlatform en mémoire de GPUI. Aucun événement système.

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AnyWindowHandle, AppContext as _, Bounds, Entity, Role, TestAppContext, WindowBounds, WindowOptions, px, size,
};
use inser_agents::compose::drafts::{DraftsStore, NEW_DRAFT};
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::harness::{
    HarnessClient,
    mock::{MockHarness, MockOptions},
    set_harness_client,
};
use inser_agents::persist::{Storage, set_storage};
use inser_agents::store::{AgentsStore, View};
use inser_ui::tokens::Template;

use super::{Mode, Shell};

/// Les vues chargent ui.json et le catalogue SSH à leur création. Isoler ces chemins dans
/// un processus enfant sans changer l'environnement des autres tests du binaire.
fn isolated() -> bool {
    const CHILD: &str = "INSER_NAVIGATION_TEST";
    if std::env::var_os(CHILD).is_some() {
        return true;
    }
    let dir = std::env::temp_dir().join(format!("inser-nav-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([std::thread::current().name().unwrap(), "--exact", "--nocapture"])
        .env(CHILD, "1")
        .env("INSER_DATA_DIR", &dir)
        .env("INSER_SSH_HOME", &dir)
        .env("INSER_HARNESS", "mock")
        .env("INSER_MOCK_APP_UPDATE", "empty")
        .output();
    std::fs::remove_dir_all(&dir).unwrap();
    let out = output.unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success() && stdout.contains("1 passed"), "{stdout}\n{}", String::from_utf8_lossy(&out.stderr));
    false
}

fn start(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<Shell>) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        inser_ui::core::CoreHandle::init(inser_ui::core::paths(), cx).unwrap();
        inser_ui::workspace::WorkspaceHandle::init(cx);
        crate::keymap::init(cx);
        inser_remote::init(cx);
        inser_lsp::init(cx);
        inser_terminal::init(cx);
        inser_workbench::init(cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        set_harness_client(cx, Some(HarnessClient::new(MockHarness::new(MockOptions::instant()))));
        inser_agents::init(cx);
        inser_agents_ui::init(cx);
        inser_agents_settings::init(cx);
        inser_agents_shell::init(cx);
        inser_agents_shell::set_settings_factory(cx, |w, cx| inser_agents_shell::view::SettingsViews {
            page: cx.new(|cx| inser_agents_settings::SettingsPanel::new(w, cx)).into(),
            nav: Some(cx.new(|cx| inser_agents_settings::SettingsNav::new(w, cx)).into()),
        });
        inser_editor::init_with(inser_editor::Startup::Nothing, cx);
        crate::keymap::finish(cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds {
                origin: Default::default(),
                size: size(px(720.), px(480.)),
            })),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, |w, cx| cx.new(|cx| Shell::new(w, cx))).unwrap()
    })
}

#[gpui_kit::test]
fn onglets_brouillon_historique_et_fenetre_etroite(cx: &mut TestAppContext) {
    if !isolated() {
        return;
    }
    let (window, shell) = start(cx);
    let frame = |cx: &mut TestAppContext| {
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
    };
    let click = |cx: &mut TestAppContext, id: &'static str| {
        cx.update_window(window, |_, w, cx| w.click(id, cx)).unwrap();
        frame(cx);
    };
    let press = |cx: &mut TestAppContext, keys: &str| {
        let keys = inser_ui::keys::keystrokes_for(keys, cfg!(target_os = "macos"));
        cx.update_window(window, |_, w, cx| w.press(&keys, cx)).unwrap();
        frame(cx);
    };
    let tabs = |cx: &mut TestAppContext, active: Mode, compact: bool| {
        cx.update_window(window, |_, w, cx| {
            assert_eq!(shell.read(cx).mode, active);
            assert_eq!(w.find_all("mode-tabs").len(), 1);
            let strip = w.find("mode-tabs");
            assert!(strip.visible());
            assert_eq!(strip.role(), Some(Role::TabList));
            for (id, mode) in [("mode-agents", Mode::Agents), ("mode-editor", Mode::Editor)] {
                let tab = w.find(id);
                assert_eq!(tab.role(), Some(Role::Tab));
                assert_eq!(tab.selected(), Some(mode == active));
                assert!(tab.visible() && tab.bounds().size.width > px(24.));
            }
            assert_eq!(strip.bounds().size.width < px(80.), compact);
            if active == Mode::Agents
                && !compact
                && let Some(search) = w.try_find("agents-search")
            {
                assert!(strip.bounds().bottom() <= search.bounds().top());
                assert!(search.bounds().top() - strip.bounds().bottom() <= px(8.));
            }
        })
        .unwrap();
    };
    frame(cx);
    tabs(cx, Mode::Editor, false);
    cx.update_window(window, |_, w, _| {
        assert_eq!(w.find("tb-back").disabled(), Some(true));
        assert_eq!(w.find("tb-forward").disabled(), Some(true));
    })
    .unwrap();
    click(cx, "tb-back");
    press(cx, "ctrl-,");
    assert!(shell.read_with(cx, |s, _| s.settings_open));
    click(cx, "tb-back");
    assert!(!shell.read_with(cx, |s, _| s.settings_open));
    click(cx, "tb-forward");
    assert!(shell.read_with(cx, |s, _| s.settings_open));
    click(cx, "tb-back");
    click(cx, "mode-agents");
    let store = cx.update(AgentsStore::global);
    tabs(cx, Mode::Agents, false);
    let draft = "brouillon";
    cx.update_window(window, |_, w, cx| w.input(draft, cx)).unwrap();
    frame(cx);
    let drafts = cx.update(DraftsStore::global);
    assert_eq!(drafts.read_with(cx, |d, _| d.draft(NEW_DRAFT).text), draft);
    let input = cx.update_window(window, |_, w, cx| w.focused(cx).unwrap()).unwrap();
    click(cx, "mode-editor");
    click(cx, "mode-agents");
    frame(cx);
    cx.update_window(window, |_, w, _| assert!(input.is_focused(w))).unwrap();
    cx.update_window(window, |_, w, cx| {
        w.focus(&shell.read(cx).mode_focus.clone(), cx);
    })
    .unwrap();
    press(cx, "right");
    tabs(cx, Mode::Editor, false);
    press(cx, "home");
    tabs(cx, Mode::Agents, false);
    store.update(cx, |s, cx| s.show_board(cx));
    frame(cx);
    click(cx, "tb-back");
    assert_eq!(store.read_with(cx, |s, _| s.view), View::Sessions);
    press(cx, "ctrl-alt-right");
    assert_eq!(store.read_with(cx, |s, _| s.view), View::Board);
    press(cx, "ctrl-,");
    assert_eq!(store.read_with(cx, |s, _| s.view), View::Settings);
    tabs(cx, Mode::Agents, false);
    click(cx, "mode-editor");
    tabs(cx, Mode::Editor, false);
    click(cx, "tb-back");
    tabs(cx, Mode::Editor, false);
    click(cx, "tb-sidebar");
    tabs(cx, Mode::Editor, true);
    click(cx, "mode-agents");
    assert_eq!(store.read_with(cx, |s, _| s.view), View::Settings);
    click(cx, "tb-back");
    click(cx, "tb-back");
    assert_eq!(store.read_with(cx, |s, _| s.view), View::Sessions);
    assert_eq!(drafts.read_with(cx, |d, _| d.draft(NEW_DRAFT).text), draft);
    cx.update(|cx| {
        inser_ui::appearance::set(cx, |a| {
            a.template = Template::Studio;
            a.font_size = 17;
        })
    });
    frame(cx);
    // Studio garde les onglets dans la barre de titre, à la même place dans les deux modes.
    tabs(cx, Mode::Agents, true);
    let place = |cx: &mut TestAppContext| cx.update_window(window, |_, w, _| w.find("mode-tabs").bounds()).unwrap();
    let agents = place(cx);
    click(cx, "mode-editor");
    tabs(cx, Mode::Editor, true);
    assert_eq!(place(cx).origin.x, agents.origin.x);
    click(cx, "mode-agents");
    store.update(cx, |s, cx| s.set_context_open(true, cx));
    frame(cx);
    tabs(cx, Mode::Agents, true);
    click(cx, "mode-editor");
    tabs(cx, Mode::Editor, true);
    press(cx, "ctrl-shift-a");
    tabs(cx, Mode::Agents, true);
    cx.update_window(window, |_, w, cx| {
        w.focus(&shell.read(cx).mode_focus.clone(), cx);
    })
    .unwrap();
    press(cx, "ctrl-b");
    frame(cx);
    cx.executor().advance_clock(std::time::Duration::from_millis(300));
    frame(cx);
    tabs(cx, Mode::Agents, true);
}
