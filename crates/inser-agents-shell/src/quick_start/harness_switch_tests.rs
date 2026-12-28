//! Après un changement de harness, l'écran de départ propose le projet de la session qu'on
//! regardait, et le nouveau harness décrit lui-même ce dossier : disparu, rien ne part.

use gpui_kit::AppContext as _;
use gpui_kit::test::TestWindowExt as _;
use inser_agents::compose::drafts::{Draft, DraftsStore, NEW_DRAFT};
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::harness::{HarnessClient, mock::{MockHarness, MockOptions}, set_harness_client};
use inser_agents::persist::{Storage, set_storage};
use inser_agents::store::AgentsStore;

const PROJECT: &str = "C:/Projets/inser";
const TASK: &str = "desk-1795940000000-aaaaaa";

fn settle(mock: &MockHarness, cx: &mut gpui_kit::TestAppContext) {
    for _ in 0..4 {
        cx.run_until_parked();
        mock.settle();
    }
    cx.run_until_parked();
}

struct App {
    window: gpui_kit::AnyWindowHandle,
    store: gpui_kit::Entity<AgentsStore>,
}

impl App {
    fn new(cx: &mut gpui_kit::TestAppContext) -> Self {
        let mock = MockHarness::new(MockOptions::instant());
        let app = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, Storage::memory());
            set_local_store(cx, LocalStore::memory());
            set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
            inser_ui::mode::AppMode::set_agents(cx, true);
            inser_agents_ui::init(cx);
            crate::init(cx);
            let (window, view) =
                gpui_kit::open_window(Default::default(), cx, |w, cx| cx.new(|cx| crate::AgentsView::new(w, cx))).unwrap();
            App { window, store: view.read(cx).store().clone() }
        });
        settle(&mock, cx);
        app
    }

    /// La session `TASK` dans `repo`, à l'écran.
    fn watch(&self, repo: &str, cx: &mut gpui_kit::TestAppContext) {
        self.store.update(cx, |s, cx| {
            s.tasks.insert(TASK.into(), serde_json::from_value(serde_json::json!({
                "taskId": TASK, "repo": repo, "engine": "codex", "state": "idle"
            })).unwrap());
            s.open_session(TASK, false, cx);
        });
    }

    /// Un autre harness, sans aucune session.
    fn switch(&self, cx: &mut gpui_kit::TestAppContext, prepare: impl FnOnce(&MockHarness)) -> MockHarness {
        let mock = MockHarness::new(MockOptions::instant());
        prepare(&mock);
        cx.update(|cx| set_harness_client(cx, Some(HarnessClient::new(mock.clone()))));
        self.store.update(cx, |s, cx| s.connect(cx)).detach();
        settle(&mock, cx);
        mock
    }

    fn announced(&self, cx: &mut gpui_kit::TestAppContext) -> String {
        cx.update_window(self.window, |_, w, cx| {
            w.render_frame(cx);
            w.find("quick-start-announce").label().unwrap_or_default().to_string()
        })
        .unwrap()
    }
}

#[gpui_kit::test]
fn le_nouveau_harness_decrit_le_projet_garde(cx: &mut gpui_kit::TestAppContext) {
    let app = App::new(cx);
    // L'écran de départ de ce projet, décrit par le premier harness, reste affiché pendant la bascule.
    app.store.update(cx, |s, cx| s.new_session(Some(PROJECT.into()), cx));
    cx.run_until_parked();
    assert_eq!(app.announced(cx), "The agent will work directly in inser, on main.");
    let mock = app.switch(cx, |mock| {
        mock.set_override("harness_folder_kind", Some(std::sync::Arc::new(|_, _| {
            Box::pin(async { Ok(serde_json::json!({ "kind": "folder", "branch": "autre-branche" })) })
        })));
    });
    app.announced(cx);
    settle(&mock, cx);
    assert_eq!(app.announced(cx), "The agent will work directly in inser, on autre-branche.");
}

#[gpui_kit::test]
fn un_dossier_disparu_est_dit_et_rien_ne_part(cx: &mut gpui_kit::TestAppContext) {
    let app = App::new(cx);
    app.watch("D:/absent/projet", cx);
    let mock = app.switch(cx, |_| {});
    app.announced(cx);
    settle(&mock, cx);
    let line = app.announced(cx);
    assert!(line.starts_with("projet is no longer on this computer"), "{line}");
    cx.update(|cx| DraftsStore::global(cx).update(cx, |d, cx| d.set_draft(NEW_DRAFT, Draft::text("Bonjour"), cx)));
    cx.update_window(app.window, |_, w, cx| {
        w.render_frame(cx);
        w.press("enter", cx);
    })
    .unwrap();
    settle(&mock, cx);
    assert!(mock.calls_to("harness_start").is_empty());
    assert_eq!(cx.update(|cx| DraftsStore::global(cx).read(cx).draft(NEW_DRAFT)), Draft::text("Bonjour"));
}
