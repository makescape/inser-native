//! US47 · T247 : une demande transmise par un lecteur de document arrive dans le compositeur de
//! sa session comme brouillon non envoyé ; elle n'écrase jamais un brouillon en cours et ne part
//! qu'au circuit habituel (aucun appel au harness ici).

use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext};
use inser_agents::compose::drafts::{Draft, DraftsStore};
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::harness::mock::{MockHarness, MockOptions};
use inser_agents::harness::{HarnessClient, set_harness_client};
use inser_agents::persist::{Storage, set_storage};
use inser_agents::review::tabs::document::{ActionRequest, Handoff, RequestKind};
use inser_agents::store::{AgentsStore, HarnessLink};
use serde_json::json;

use super::Composer;
use crate::thread::timeline::document::{ThreadDocuments, ThreadDocumentsEvent};

fn setup(cx: &mut TestAppContext, mock: &MockHarness) -> (AnyWindowHandle, Entity<Composer>) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        crate::init(cx);
        set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
        let store = cx.new(|_| {
            let mut s = AgentsStore::empty();
            for id in ["a", "b"] {
                s.tasks.insert(id.into(), serde_json::from_value(json!({ "taskId": id, "repo": "/r", "engine": "codex", "state": "idle" })).unwrap());
                s.logs.entry(id.into()).or_default().loaded = true;
            }
            s.connected = true;
            s.link = HarnessLink::Ready;
            s
        });
        AgentsStore::set_global(cx, store);
        gpui_kit::open_window(Default::default(), cx, |w, cx| cx.new(|cx| Composer::new("a", w, cx))).unwrap()
    })
}

fn hand_off(cx: &mut TestAppContext, task_id: &str, prompt: &str) {
    cx.update(|cx| {
        let docs = ThreadDocuments::global(cx);
        let handoff = Handoff {
            request: ActionRequest { id: "r1".into(), version: "v1".into(), block: "mesures".into(), kind: RequestKind::Tool { name: "lint".into() }, values: vec![] },
            prompt: prompt.into(),
        };
        docs.update(cx, |_, cx| cx.emit(ThreadDocumentsEvent::Handoff { task_id: task_id.into(), handoff }));
    });
    cx.run_until_parked();
}

#[gpui_kit::test]
fn une_demande_transmise_devient_un_brouillon_non_envoye_sans_ecraser(cx: &mut TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    let (_window, composer) = setup(cx, &mock);
    let drafts = cx.update(DraftsStore::global);

    // Une autre session : rien ne change ici.
    hand_off(cx, "b", "Pour une autre session");
    assert_eq!(cx.read(|cx| composer.read(cx).text(cx)), "");

    hand_off(cx, "a", "Lance l’outil lint sur le bloc Mesures (v1).");
    assert_eq!(cx.read(|cx| composer.read(cx).text(cx)), "Lance l’outil lint sur le bloc Mesures (v1).");
    assert!(mock.calls_to("harness_send").is_empty() && mock.calls_to("harness_start").is_empty(), "rien ne part");

    // Un brouillon en cours n'est jamais écrasé : la demande est signalée, le texte reste.
    cx.update(|cx| drafts.update(cx, |d, cx| d.set_draft("a", Draft::text("Mon brouillon"), cx)));
    cx.update_window(_window, |_, w, cx| composer.update(cx, |c, cx| c.set_text("Mon brouillon", None, w, cx))).unwrap();
    hand_off(cx, "a", "Deuxième demande");
    assert_eq!(cx.read(|cx| composer.read(cx).text(cx)), "Mon brouillon");
    assert!(cx.read(|cx| composer.read(cx).refusal.as_ref().is_some_and(|(m, _)| m.contains("Deuxième demande") || m.contains("draft") || m.contains("brouillon"))));
    assert!(mock.calls_to("harness_send").is_empty());
}
