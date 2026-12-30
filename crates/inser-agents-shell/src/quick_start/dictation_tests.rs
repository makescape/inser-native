//! DEV-INS-309 : Envoyer pendant l'écoute, dans une nouvelle session. Elle démarre une fois le texte
//! écrit, là où l'appui l'envoyait, ou pas du tout.

use super::*;
use std::cell::RefCell;
use std::rc::Rc;

use futures::channel::mpsc::{UnboundedSender, unbounded};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, TestAppContext};
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::defaults::TASK_DEFAULTS_KEY;
use inser_agents::harness::mock::{MockHarness, MockOptions};
use inser_agents::harness::{HarnessClient, set_harness_client};
use inser_agents::persist::{Storage, set_storage};
use inser_voice::catalog::{DEFAULT, model};
use inser_voice::protocol::{Command, Event, News};
use serde_json::json;

const SLOT: DraftSlot = DraftSlot::Second;

#[derive(Default)]
struct Orders(RefCell<Vec<Command>>);
impl dictation::Listener for Orders {
    fn send(&self, command: &Command) -> Result<(), String> {
        self.0.borrow_mut().push(command.clone());
        Ok(())
    }
    fn stop(&self) {}
}

struct Desk { orders: Rc<Orders>, news: UnboundedSender<News>, mock: MockHarness, window: AnyWindowHandle, quick: Entity<QuickStart>, _models: tempfile::TempDir }

impl Desk {
    fn new(cx: &mut TestAppContext) -> Self {
        let (mock, storage) = (MockHarness::new(MockOptions::instant()), Storage::memory());
        storage.set_json(TASK_DEFAULTS_KEY, &json!({ "engine": "claude" })).unwrap();
        cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, storage);
            set_local_store(cx, LocalStore::memory());
            set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
            inser_ui::mode::AppMode::set_agents(cx, true);
            inser_agents_ui::init(cx);
            crate::init(cx);
            gpui_kit::open_window(Default::default(), cx, |w, cx| cx.new(|cx| crate::AgentsView::new(w, cx))).unwrap();
        });
        settle(cx, &mock);
        let (models, orders, (news, heard)) = (tempfile::tempdir().unwrap(), Rc::new(Orders::default()), unbounded());
        let usual = model(DEFAULT).unwrap();
        std::fs::File::create(models.path().join(&usual.filename)).unwrap().set_len(usual.size).unwrap();
        let (window, quick) = cx.update(|cx| {
            dictation::init(orders.clone(), heard, inser_voice::store::Store::new(models.path()), None, cx);
            gpui_kit::open_window(Default::default(), cx, |w, cx| cx.new(|cx| QuickStart::new(SLOT, w, cx))).unwrap()
        });
        settle(cx, &mock);
        Self { orders, news, mock, window, quick, _models: models }
    }

    fn click(&self, id: &'static str, cx: &mut TestAppContext) {
        cx.update_window(self.window, |_, w, cx| { w.render_frame(cx); w.click(id, cx) }).unwrap();
        settle(cx, &self.mock);
    }

    fn id(&self) -> u64 { self.orders.0.borrow().iter().rev().find_map(|o| match o { Command::Start { id, .. } => Some(*id), _ => None }).unwrap() }

    fn says(&self, event: Event, cx: &mut TestAppContext) {
        self.news.unbounded_send(News::Said(event)).unwrap();
        settle(cx, &self.mock);
    }

    /// Le micro écoute, puis Envoyer.
    fn sends_while_listening(&self, cx: &mut TestAppContext) {
        self.click("quick-start-dictate", cx);
        self.says(Event::Listening { id: self.id() }, cx);
        self.click("quick-start-send", cx);
        assert_eq!(self.orders.0.borrow().last(), Some(&Command::Stop { id: self.id() }), "Envoyer termine l'écoute");
        assert!(self.starts().is_empty(), "le texte n'est pas encore là");
    }

    fn starts(&self) -> Vec<serde_json::Value> { self.mock.calls_to("harness_start") }
}

fn settle(cx: &mut TestAppContext, mock: &MockHarness) {
    for _ in 0..4 {
        cx.run_until_parked();
        mock.settle();
    }
    cx.run_until_parked();
}

#[gpui_kit::test]
fn dev_ins_309_une_session_seulement_dictee_demarre_d_un_clic_sur_envoyer(cx: &mut TestAppContext) {
    let d = Desk::new(cx);
    d.sends_while_listening(cx);
    d.says(Event::Text { id: d.id(), text: "Corrige le bug.".into() }, cx);
    let starts = d.starts();
    assert!(starts.len() == 1 && starts[0].to_string().contains("Corrige le bug."), "{starts:?}");
}

#[gpui_kit::test]
fn dev_ins_309_changer_de_destination_avant_la_fin_de_la_dictee_ne_demarre_rien(cx: &mut TestAppContext) {
    type Change = fn(&mut QuickStart, &mut Window, &mut Context<QuickStart>);
    let changes: [(&str, Change, &str); 3] = [
        ("texte", |q, w, cx| q.set_text("Autre chose.", Some(12), w, cx), "Autre chose. Corrige le bug."),
        // Par le magasin, comme le choix d'un worktree fait dans une autre fenêtre.
        ("projet", |q, _, cx| q.store.update(cx, |s, cx| s.set_draft_project(SLOT, Some("C:/Projets/inser".into()), cx)), "Corrige le bug."),
        ("moteur", |q, _, cx| q.pick_engine("codex", cx), "Corrige le bug."),
    ];
    let d = Desk::new(cx);
    for (what, change, left) in changes {
        cx.update_window(d.window, |_, w, cx| d.quick.update(cx, |q, cx| q.set_text("", Some(0), w, cx))).unwrap();
        settle(cx, &d.mock);
        d.sends_while_listening(cx);
        cx.update_window(d.window, |_, w, cx| d.quick.update(cx, |q, cx| change(q, w, cx))).unwrap();
        settle(cx, &d.mock);
        d.says(Event::Text { id: d.id(), text: "Corrige le bug.".into() }, cx);
        d.quick.read_with(cx, |q, cx| {
            assert_eq!((q.text(cx).as_str(), q.refusal.as_ref().map(|r| r.0.as_str())), (left, Some(dictation::held_back())), "{what}");
        });
        assert!(d.starts().is_empty(), "{what}");
    }
    // Relu, un nouvel appui l'envoie.
    d.click("quick-start-send", cx);
    assert_eq!(d.starts().len(), 1);
}
