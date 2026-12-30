//! DEV-INS-309 : Envoyer pendant l'écoute, dans un fil. Part ce que cet appui a approuvé, avec ce qui
//! se disait, et rien d'autre.

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext};
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::harness::mock::{MockHarness, MockOptions};
use inser_agents::harness::{HarnessClient, PermissionMode, set_harness_client};
use inser_agents::persist::{Storage, set_storage};
use inser_agents::store::{AgentsStore, HarnessLink, TurnChoice};
use inser_voice::protocol::{Command, Event, Failure, News};
use serde_json::json;

use super::Composer;
use crate::thread::dictation::{self, tests::Lab};

struct Desk { lab: Lab, mock: MockHarness, store: Entity<AgentsStore>, window: AnyWindowHandle, composer: Entity<Composer> }

impl Desk {
    fn new(cx: &mut TestAppContext) -> Self {
        let mock = MockHarness::new(MockOptions::instant());
        let desk = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, Storage::memory());
            set_local_store(cx, LocalStore::memory());
            crate::init(cx);
            set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
            let engines = MockHarness::block_on(inser_agents::harness::harness_client(cx).engines()).unwrap();
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                s.tasks.insert("a".into(), serde_json::from_value(json!({ "taskId": "a", "repo": "/r", "engine": "claude", "state": "idle" })).unwrap());
                s.engines = engines;
                s.models.insert("claude".into(), serde_json::from_value(json!([
                    { "id": "opus", "name": "Opus 5.6", "modes": ["auto", "plan"] }, { "id": "haiku", "name": "Haiku 5.5", "modes": ["auto", "plan"] },
                ])).unwrap());
                s.meta.entry("a".into()).or_default().mode = Some(PermissionMode::Auto);
                (s.connected, s.link) = (true, HarnessLink::Ready);
                s.logs.entry("a".into()).or_default().loaded = true;
                s
            });
            AgentsStore::set_global(cx, store.clone());
            let lab = Lab::new(true, cx);
            let (window, composer) = gpui_kit::open_window(Default::default(), cx, |w, cx| cx.new(|cx| Composer::new("a", w, cx))).unwrap();
            Self { lab, mock: mock.clone(), store, window, composer }
        });
        cx.run_until_parked();
        desk
    }

    fn click(&self, id: &'static str, cx: &mut TestAppContext) {
        cx.update_window(self.window, |_, w, cx| { w.render_frame(cx); w.click(id, cx) }).unwrap();
        cx.run_until_parked();
    }

    /// Le micro écoute, puis Envoyer.
    fn sends_while_listening(&self, cx: &mut TestAppContext) {
        self.click("composer-dictate", cx);
        self.lab.listens(cx);
        self.click("composer-send", cx);
        assert_eq!(self.lab.last(), Command::Stop { id: self.lab.id() }, "Envoyer termine l'écoute");
    }

    fn sent(&self) -> Vec<serde_json::Value> { self.mock.calls_to("harness_send") }
    fn text(&self, cx: &TestAppContext) -> String { self.composer.read_with(cx, |c, cx| c.text(cx)) }
    fn refusal(&self, cx: &TestAppContext) -> Option<String> { self.composer.read_with(cx, |c, _| c.refusal.as_ref().map(|(why, _)| why.clone())) }
}

#[gpui_kit::test]
fn dev_ins_309_un_message_seulement_dicte_part_d_un_clic_sur_envoyer(cx: &mut TestAppContext) {
    let d = Desk::new(cx);
    d.click("composer-send", cx);
    d.sends_while_listening(cx);
    assert!(d.sent().is_empty(), "le texte n'est pas encore là");
    d.lab.writes("Corrige le bug.", cx);
    let sent = d.sent();
    assert!(sent.len() == 1 && sent[0].to_string().contains("Corrige le bug."), "{sent:?}");
    assert_eq!((d.text(cx).as_str(), d.refusal(cx)), ("", None));
    // Rien n'a été entendu : rien ne part, et l'avis le dit.
    d.sends_while_listening(cx);
    d.lab.hears(News::Said(Event::Failed { id: d.lab.id().into(), why: Failure::NoSpeech, detail: String::new(), kept: false }), cx);
    cx.update_window(d.window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("dictation-notice").is_some());
    }).unwrap();
    assert_eq!(d.sent().len(), 1);
}

#[gpui_kit::test]
fn dev_ins_309_ce_qui_change_avant_la_fin_de_la_dictee_reste_a_relire(cx: &mut TestAppContext) {
    type Change = fn(&Desk, &mut TestAppContext);
    let changes: [(&str, Change, &str); 3] = [
        ("texte", |d, cx| cx.update_window(d.window, |_, w, cx| d.composer.update(cx, |c, cx| c.set_text("Autre chose.", Some(12), w, cx))).unwrap(), "Autre chose. Corrige le bug."),
        ("modèle", |d, cx| d.store.update(cx, |s, cx| s.choose("a", TurnChoice { model: Some("haiku".into()), ..Default::default() }, cx)), "Avant. Corrige le bug."),
        ("mode", |d, cx| d.composer.update(cx, |c, cx| c.pick_mode(PermissionMode::Plan, cx)), "Avant. Corrige le bug."),
    ];
    let d = Desk::new(cx);
    for (count, (what, change, left)) in changes.into_iter().enumerate() {
        cx.update_window(d.window, |_, w, cx| d.composer.update(cx, |c, cx| c.set_text("Avant.", Some(6), w, cx))).unwrap();
        cx.run_until_parked();
        d.sends_while_listening(cx);
        change(&d, cx);
        cx.run_until_parked();
        d.lab.writes("Corrige le bug.", cx);
        assert_eq!((d.sent().len(), d.text(cx).as_str()), (count, left), "{what}");
        assert_eq!(d.refusal(cx).as_deref(), Some(dictation::held_back()), "{what}");
        // Relu, un nouvel appui l'envoie.
        d.click("composer-send", cx);
        assert_eq!((d.sent().len(), d.text(cx).as_str(), d.refusal(cx)), (count + 1, "", None), "{what}");
    }
}
