//! La navigation vers le fil SSH n'a besoin d'aucune connexion, locale ou distante.
use super::*;
use gpui_kit::{Bounds, TestAppContext, WindowBounds, WindowOptions, size, test::TestWindowExt as _};
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::harness::{HarnessClient, core::CoreTransport, set_harness_client};
use inser_agents::persist::{Storage, set_storage};
use inser_agents_ui::ssh;
use inser_core::i18n::{Language, with_language};
use inser_ui::tokens::Template;
use std::sync::Arc;

fn setup(cx: &mut TestAppContext) -> (tempfile::TempDir, Entity<AgentsStore>) {
    // Le cœur est réel : le diagnostic d'un harness absent et `glab` répondent depuis ses fils.
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let core = Arc::new(inser_core::Core::new(inser_core::Paths {
        data_dir: Some(dir.path().join("data")), local_data_dir: Some(dir.path().join("local")),
    }).unwrap());
    let store = cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        // Pas de veille des mises à jour dans la fenêtre de test.
        inser_agents::app_update::AppUpdateModel::global(cx);
        set_harness_client(cx, Some(HarnessClient::new(CoreTransport::new(core.clone()))));
        cx.set_global(inser_ui::core::CoreHandle(core));
        inser_agents_ui::init(cx);
        crate::init(cx);
        let store = cx.new(|_| AgentsStore::empty());
        AgentsStore::set_global(cx, store.clone());
        store.update(cx, |s, cx| s.new_session(None, cx));
        store
    });
    (dir, store)
}

// Conserver les vues comme AgentsView, avec le repli de focus d'AgentsWindow.
// La page Application est réelle. Le paquet absent dispense de consulter son catalogue.
struct RoundTrip {
    quick: Entity<QuickStart>,
    sidebar: Entity<crate::sidebar::AgentsSidebar>,
    settings: Option<Entity<inser_agents_settings::AgentsSettings>>,
    focus: gpui_kit::FocusHandle,
}

impl Render for RoundTrip {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let frame = div().track_focus(&self.focus).flex().size_full();
        if self.quick.read(cx).store.read(cx).view == View::Settings {
            let settings = self.settings.get_or_insert_with(|| cx.new(|cx| inser_agents_settings::AgentsSettings::new(w, cx)));
            return frame.child(settings.clone());
        }
        frame.child(div().flex().flex_none().w(px(224.)).child(self.sidebar.clone()))
            .child(div().flex().flex_1().min_w_0().child(self.quick.clone()))
    }
}

fn round_trip(cx: &mut TestAppContext, sidebar: bool) {
    let (_dir, store) = setup(cx);
    store.update(cx, |s, _| {
        s.link = inser_agents::store::HarnessLink::Lost {
            reason: inser_agents::harness::core::NO_PACKAGE.into(),
            attempts: None,
        };
    });
    let (window, shell) = cx.update(|cx| {
        inser_agents_settings::init(cx);
        gpui_kit::open_window(narrow(720.), cx, |w, cx| cx.new(|cx| {
            cx.on_focus_lost(w, |this: &mut RoundTrip, w, cx| {
                if w.focused(cx).is_none_or(|f| !f.is_rendered(w)) {
                    w.focus(&this.focus, cx);
                }
            }).detach();
            RoundTrip {
                quick: cx.new(|cx| QuickStart::new(DraftSlot::Primary, w, cx)),
                sidebar: cx.new(|cx| crate::sidebar::AgentsSidebar::new(w, cx)),
                settings: None,
                focus: cx.focus_handle(),
            }
        })).unwrap()
    });
    let quick = shell.read_with(cx, |r, _| r.quick.clone());
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        quick.update(cx, |q, cx| {
            q.set_text("Test Kernel PAMPLEMOUSSE", None, w, cx);
            q.focus(w, cx);
        });
        w.render_frame(cx);
        if sidebar {
            w.click("agents-nav-ssh", cx);
        } else {
            w.click("project-chip", cx);
            for _ in 0..3 {
                w.press("down", cx);
            }
            w.press("enter", cx);
        }
    }).unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(store.read(cx).view, View::Settings);
        assert!(w.try_find("ssh-connect").is_some());
        w.press("escape", cx);
    }).unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(store.read(cx).view, View::Sessions);
        assert_eq!(quick.read(cx).text(cx), "Test Kernel PAMPLEMOUSSE");
        w.press(if cfg!(target_os = "macos") { "cmd-right" } else { "end" }, cx);
        w.press("backspace", cx);
        assert_eq!(quick.read(cx).text(cx), "Test Kernel PAMPLEMOUSS");
        assert!(store.read(cx).tasks.is_empty());
    }).unwrap();
}

#[gpui_kit::test]
fn dev_ins_263_project_escape_resumes_typing(cx: &mut TestAppContext) {
    round_trip(cx, false);
}

#[gpui_kit::test]
fn dev_ins_263_sidebar_escape_resumes_typing(cx: &mut TestAppContext) {
    round_trip(cx, true);
}

#[gpui_kit::test]
fn dev_ins_263_stale_return_or_new_control_never_takes_focus(cx: &mut TestAppContext) {
    let (_dir, store) = setup(cx);
    let [(first, quick), (second, other)] = [0, 1].map(|_| cx.update(|cx| {
        gpui_kit::open_window(narrow(720.), cx, |w, cx| {
            cx.new(|cx| QuickStart::new(DraftSlot::Primary, w, cx))
        }).unwrap()
    }));
    #[derive(Debug)]
    enum Change { Profile, Epoch, Draft, Project, Page, Control, Window }
    use Change::*;
    for change in [Profile, Epoch, Draft, Project, Page, Control, Window] {
        cx.update_window(first, |_, w, cx| {
            w.render_frame(cx);
            w.blur(cx);
            ssh::open(w, cx);
            assert!(ssh::take_request(w, cx));
        }).unwrap();
        store.update(cx, |s, cx| {
            match change {
                Profile => s.bash = !s.bash,
                Epoch => s.epoch += 1,
                Draft => {
                    DraftsStore::global(cx).update(cx, |d, cx| d.drop_draft(DraftSlot::Primary.key(), cx));
                }
                Project => s.set_draft_project(DraftSlot::Primary, Some("/autre".into()), cx),
                Page => s.show_settings_page(SettingsPage::Named(NamedPage::Appearance), cx),
                Control | Window => {}
            }
            cx.notify();
        });
        store.update(cx, |s, cx| s.settings_back(cx));
        let (window, target) = if matches!(change, Window) { (second, &other) } else { (first, &quick) };
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            if matches!(change, Control) {
                w.click("project-chip", cx);
                w.render_frame(cx);
            }
        }).unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(!target.read(cx).input.focus_handle(cx).is_focused(w), "{change:?}");
            if matches!(change, Control) {
                assert!(target.read(cx).project_menu.read(cx).focus.is_focused(w));
                w.press("escape", cx);
            }
        }).unwrap();
    }
}

fn narrow(width: f32) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(width), px(480.0)) })),
        ..Default::default()
    }
}

#[gpui_kit::test]
fn dev_ins_263_project_menu_keeps_local_text(cx: &mut TestAppContext) {
    let (dir, store) = setup(cx);
    let (window, quick) = cx.update(|cx| gpui_kit::open_window(narrow(720.), cx, |w, cx| {
        cx.new(|cx| QuickStart::new(DraftSlot::Primary, w, cx))
    }).unwrap());
    for (project, language, label) in [
        (None, Language::English, "SSH thread…"),
        (Some(dir.path().to_str().unwrap().to_string()), Language::French, "Fil SSH…"),
    ] {
        store.update(cx, |s, cx| s.set_draft_project(DraftSlot::Primary, project.clone(), cx));
        cx.update_window(window, |_, w, cx| with_language(language, || {
            quick.update(cx, |q, cx| q.set_text("Brouillon local", None, w, cx));
            w.render_frame(cx);
            w.click("project-chip", cx);
            w.render_frame(cx);
            assert_eq!(w.find("project-ssh").label(), Some(label));
            if project.is_none() {
                w.press("up", cx);
                w.render_frame(cx);
                w.press("enter", cx);
            } else {
                w.click("project-ssh", cx);
            }
            assert_eq!(store.read(cx).settings_page, SettingsPage::Named(NamedPage::Harness));
            assert_eq!(store.read(cx).view, View::Settings);
            assert!(ssh::take_request(w, cx));
            assert!(!ssh::take_request(w, cx));
            assert!(!quick.read(cx).mode_menu.read(cx).open);
            assert_eq!(w.focused(cx), Some(quick.read(cx).input.focus_handle(cx)));
            store.update(cx, |s, cx| s.settings_back(cx));
            assert_eq!(quick.read(cx).text(cx), "Brouillon local");
            assert_eq!(store.read(cx).draft_project(DraftSlot::Primary), project.as_ref());
            assert!(store.read(cx).tasks.is_empty());
        })).unwrap();
    }
}

#[gpui_kit::test]
fn dev_ins_263_ssh_from_both_sidebars(cx: &mut TestAppContext) {
    let (_dir, store) = setup(cx);
    for template in [Template::Studio, Template::Classic] {
        let (window, _) = cx.update(|cx| {
            inser_ui::appearance::set(cx, |a| a.template = template);
            gpui_kit::open_window(narrow(224.), cx, |w, cx| cx.new(|cx| crate::sidebar::AgentsSidebar::new(w, cx))).unwrap()
        });
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            let id = "agents-nav-ssh";
            let b = w.find(id).bounds();
            assert!(b.left() >= px(0.) && b.right() <= px(224.) && b.bottom() <= px(480.));
            assert_eq!(w.find(id).label(), Some("SSH thread…"));
            if template == Template::Classic {
                w.blur(cx);
                for _ in 0..12 {
                    w.focus_next(cx);
                    w.render_frame(cx);
                    if w.find(id).focused() == Some(true) { break; }
                }
                assert_eq!(w.find(id).focused(), Some(true));
                w.press("space", cx);
            } else {
                w.click(id, cx);
            }
            assert_eq!(store.read(cx).view, View::Settings);
            assert_eq!(store.read(cx).settings_page, SettingsPage::Named(NamedPage::Harness));
            assert!(ssh::take_request(w, cx));
            store.update(cx, |s, cx| s.settings_back(cx));
            assert_eq!(store.read(cx).view, View::Sessions);
        }).unwrap();
    }
}

#[gpui_kit::test]
fn dev_ins_263_ssh_request_belongs_to_one_window_and_generation(cx: &mut TestAppContext) {
    let (_dir, store) = setup(cx);
    let [first, second] = [0, 1].map(|_| cx.update(|cx| {
        gpui_kit::open_window(narrow(720.), cx, |w, cx| cx.new(|cx| crate::sidebar::AgentsSidebar::new(w, cx))).unwrap().0
    }));
    let ask = |cx: &mut TestAppContext| cx.update_window(first, |_, w, cx| ssh::open(w, cx)).unwrap();
    let take = |cx: &mut TestAppContext, window| cx.update_window(window, |_, w, cx| ssh::take_request(w, cx)).unwrap();
    ask(cx);
    assert!(!take(cx, second));
    assert!(take(cx, first));
    assert!(!take(cx, first));
    store.update(cx, |s, cx| s.close_settings(cx));
    ask(cx);
    store.update(cx, |s, cx| { s.epoch += 1; cx.notify(); });
    assert!(!take(cx, first));
    store.update(cx, |s, cx| s.close_settings(cx));
    ask(cx);
    store.update(cx, |s, cx| s.show_settings_page(SettingsPage::Named(NamedPage::Appearance), cx));
    store.update(cx, |s, cx| s.show_settings_page(SettingsPage::Named(NamedPage::Harness), cx));
    assert!(!take(cx, first));
    store.update(cx, |s, cx| s.close_settings(cx));
    cx.update(|cx| set_harness_client(cx, None));
    ask(cx);
    assert!(!take(cx, first));
    assert_eq!(store.read_with(cx, |s, _| s.view), View::Sessions);
}
