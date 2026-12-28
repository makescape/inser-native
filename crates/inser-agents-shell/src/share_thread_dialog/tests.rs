//! La fenêtre de partage d'un fil : ce qui part est montré, l'accès s'ouvre à part, le lien ne se
//! montre qu'une fois et se révoque ici.

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, Bounds, ElementId, TestAppContext, WindowBounds, WindowOptions, size};
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::harness::mock::{MockHarness, MockOptions};
use inser_agents::harness::{HarnessClient, set_harness_client};
use inser_agents::persist::{Storage, set_storage};
use inser_agents::store::HarnessLink;
use inser_core::harness::attachment::link::code::ThreadLink;
use inser_core::harness::attachment::link::reader::{ReadError, Reader};
use inser_core::harness::guest::Refusal;
use inser_core::i18n::{Language, with_language};
use serde_json::json;

use super::*;
use crate::dialogs::{Dialog, Dialogs, show_dialog};

const TASK: &str = "desk-1795940000000-aaaaaa";

fn label(window: AnyWindowHandle, id: &str, cx: &mut TestAppContext) -> Option<String> {
    let id = ElementId::Name(id.to_owned().into());
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.try_find(id).and_then(|found| found.label().map(str::to_owned))
    })
    .unwrap()
}

#[track_caller]
fn until<T>(cx: &mut TestAppContext, mut done: impl FnMut(&mut TestAppContext) -> Option<T>) -> T {
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(20));
        if let Some(value) = done(cx) {
            return value;
        }
        assert!(Instant::now() < end, "délai dépassé");
        std::thread::sleep(Duration::from_millis(3));
    }
}

#[track_caller]
fn click(window: AnyWindowHandle, id: &str, cx: &mut TestAppContext) {
    until(cx, |cx| label(window, id, cx).map(drop));
    let id = ElementId::Name(id.to_owned().into());
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click(id, cx);
    })
    .unwrap();
}

fn shown(base: &std::path::Path, cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<AgentsStore>) {
    cx.executor().allow_parking();
    let mock = MockHarness::new(MockOptions::instant());
    mock.set_override("harness_transcript", Some(Arc::new(|_, _| {
        let said = |seq: i64, role: &str, text: &str| {
            json!({ "seq": seq, "tsMs": seq, "turn": 1, "role": role, "content": [{ "type": "text", "text": text }] })
        };
        Box::pin(async move { Ok(json!([said(1, "user", "Relis /Users/moi/paie.rs avec TOKEN=faux-Secret-42"), said(2, "assistant", "Relu, faux-Secret-42 compris")])) })
    })));
    let profile = base.join("hote");
    cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        set_harness_client(cx, Some(HarnessClient::new(mock)));
        inser_agents_ui::init(cx);
        let store = cx.new(|_| {
            let mut s = AgentsStore::empty();
            s.link = HarnessLink::Ready;
            s.connected = true;
            let task = json!({ "taskId": TASK, "repo": "/projets/paie", "engine": "claude", "state": "idle" });
            s.tasks.insert(TASK.into(), serde_json::from_value(task).unwrap());
            s
        });
        AgentsStore::set_global(cx, store.clone());
        let nearby = cx.new(|cx| Nearby::new(Some(profile), cx));
        Nearby::set_global(cx, nearby);
        show_dialog(Dialog::ShareThread(TASK.into()), cx);
        let bounds = WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(900.0), px(900.0)) });
        let options = WindowOptions { window_bounds: Some(bounds), ..Default::default() };
        let window = gpui_kit::open_window(options, cx, |window, cx| {
            cx.new(|cx| {
                // Comme `AgentsView` : le bouton « Révoquer » disparaît en tenant le clavier.
                cx.on_focus_lost(window, |_, window, cx| {
                    inser_agents_ui::widgets::modal_focus::recover(window, cx);
                })
                .detach();
                ShareThreadDialog::new(TASK.into(), window, cx)
            })
        })
        .unwrap()
        .0;
        (window, store)
    })
}

#[gpui_kit::test]
fn the_copy_is_shown_before_the_link_and_the_link_ends_here(cx: &mut TestAppContext) {
    let base = tempfile::tempdir().unwrap();
    let (window, _) = shown(base.path(), cx);
    let changes = until(cx, |cx| label(window, "share-thread-changes", cx));
    assert!(changes.starts_with("2 messages, up to turn 1."), "{changes}");
    // Le titre reprend la première consigne : trois mentions du secret, deux du chemin.
    assert!(changes.contains("3 secrets were replaced with […]. 2 private passages were replaced with […]."), "{changes}");
    assert!(label(window, "share-thread-limits", cx).unwrap().contains("password written in a sentence"));
    with_language(Language::French, || {
        let changes = label(window, "share-thread-changes", cx).unwrap();
        assert!(changes.contains("3 secrets sont remplacés par […]."), "{changes}");
        assert!(label(window, "share-thread-limits", cx).unwrap().contains("relis la copie avant de partager"));
    });
    assert!(label(window, "share-thread-reach", cx).unwrap().starts_with("This computer only"));
    // Accès fermé : aucun lien possible, et ouvrir est un geste à part.
    assert!(label(window, "share-thread-closed", cx).is_some() && label(window, "share-thread-create", cx).is_none());
    assert!(!base.path().join("hote").exists(), "rien n'est créé avant ce geste");
    click(window, "share-thread-open", cx);
    click(window, "share-thread-create", cx);
    let url = until(cx, |cx| label(window, "share-thread-link", cx));
    let link = ThreadLink::parse(&url).unwrap();
    let reader = Reader::new().unwrap();
    let page = reader.page(&link, 0).unwrap();
    assert_eq!(page.messages.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(), ["Relis […] avec TOKEN=[…]", "Relu, […] compris"]);
    until(cx, |cx| label(window, &format!("share-thread-active-{}", link.share()), cx));
    with_language(Language::French, || {
        assert!(label(window, "share-thread-created", cx).unwrap().contains("il ne sera plus affiché"));
        assert_eq!(label(window, "share-thread-title", cx).as_deref(), Some("Partager ce fil en lecture seule"));
    });
    click(window, &format!("share-thread-revoke-{}", link.share()), cx);
    until(cx, |_| (reader.page(&link, 0) == Err(ReadError::Refused(Refusal::Revoked))).then_some(()));
    until(cx, |cx| label(window, "share-thread-link", cx).is_none().then_some(()));
    until(cx, |cx| label(window, &format!("share-thread-active-{}", link.share()), cx).is_none().then_some(()));
    // Échap ferme la fenêtre ; le lien ne se remontre pas.
    cx.update_window(window, |_, w, cx| w.press("escape", cx)).unwrap();
    assert!(cx.update(|cx| Dialogs::global(cx).read(cx).open.is_none()));
}

#[gpui_kit::test]
fn the_session_menu_offers_it_before_archive(cx: &mut TestAppContext) {
    let base = tempfile::tempdir().unwrap();
    let (_, store) = shown(base.path(), cx);
    let labels: Vec<String> = store.read_with(cx, |s, _| {
        let run: crate::session_menu::RunAction = std::rc::Rc::new(|_, _, _| {});
        crate::session_menu::session_items(s, TASK, None, &run, |_, _| {})
            .iter()
            .map(|item| match item {
                MenuItem::Action { label, .. } | MenuItem::Submenu { label, .. } => label.to_string(),
                _ => "—".into(),
            })
            .collect()
    });
    let at = labels.iter().position(|l| l == menu_label()).unwrap();
    assert_eq!(labels[at + 1..at + 3], ["—", "Archive"], "{labels:?}");
    assert!(store.read_with(cx, |s, _| menu_item(s, "desk-1795949999999-zzzzzz").is_none()));
}
