//! Le repère face à un vrai appareil : il paraît à la connexion, disparaît à la coupure, et son clic amène
//! les réglages sur la liste.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, Bounds, ElementId, TestAppContext, WindowBounds, WindowOptions, size};
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::harness::mock::{MockHarness, MockOptions};
use inser_agents::harness::{HarnessClient, set_harness_client};
use inser_agents::persist::{Storage, set_storage};
use inser_agents::store::{HarnessLink, View};
use inser_core::harness::attachment::ClientKind;
use inser_core::harness::attachment::link::device::{Device, Stop};
use inser_core::harness::attachment::link::host::{Folder, reading};
use inser_core::harness::attachment::link::system_clock;
use inser_core::i18n::{Language, with_language};
use serde_json::json;

use super::*;
use crate::title_bar::TitleTrailing;

const TASK: &str = "desk-1795940000000-aaaaaa";

fn until<T>(cx: &mut TestAppContext, mut done: impl FnMut(&mut TestAppContext) -> Option<T>) -> T {
    let limit = Instant::now() + Duration::from_secs(30);
    loop {
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(20));
        if let Some(value) = done(cx) {
            return value;
        }
        assert!(Instant::now() < limit, "délai dépassé");
        std::thread::sleep(Duration::from_millis(3));
    }
}

fn label(window: AnyWindowHandle, cx: &mut TestAppContext) -> Option<String> {
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.try_find(ElementId::Name("agents-followers".into())).map(|b| b.label().unwrap_or_default().to_owned())
    })
    .unwrap()
}

#[gpui_kit::test]
fn the_sign_lives_as_long_as_the_connection_and_leads_to_the_list(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let base = tempfile::tempdir().unwrap();
    let (window, store, nearby) = cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        set_harness_client(cx, Some(HarnessClient::new(MockHarness::new(MockOptions::instant()))));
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
        let nearby = cx.new(|cx| Nearby::new(Some(base.path().join("hote")), cx));
        Nearby::set_global(cx, nearby.clone());
        let bounds = WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(900.0), px(60.0)) });
        let options = WindowOptions { window_bounds: Some(bounds), ..Default::default() };
        let window = gpui_kit::open_window(options, cx, |w, cx| cx.new(|cx| TitleTrailing::new(w, cx))).unwrap().0;
        (window, store, nearby)
    });
    nearby.update(cx, |n, cx| n.open(cx));
    let project = until(cx, |cx| nearby.read_with(cx, |n, _| n.overview.as_ref()?.projects.first().map(|p| p.id.clone())));
    nearby.update(cx, |n, cx| n.invite(ClientKind::Desktop, BTreeSet::from([project]), reading(), 3_600_000, cx));
    let code = until(cx, |cx| nearby.read_with(cx, |n, _| n.invited.as_ref().map(|i| i.code.clone())));
    let profile = base.path().join("appareil");
    std::fs::create_dir_all(&profile).unwrap();
    let joining = std::thread::spawn(move || {
        let mut device = Device::open(&Folder::open(&profile).unwrap(), ClientKind::Desktop, system_clock()).unwrap();
        let host = device.join(&code).unwrap().host_id;
        (device, host)
    });
    until(cx, |_| joining.is_finished().then_some(()));
    let (device, host) = joining.join().unwrap();
    // Associé ne veut pas dire connecté.
    until(cx, |cx| nearby.read_with(cx, |n, _| n.overview.as_ref().is_some_and(|o| o.devices.len() == 1)).then_some(()));
    assert_eq!(label(window, cx), None);

    let stop = Stop::default();
    let watcher = device.watcher(&host, stop.clone()).unwrap();
    let following = std::thread::spawn(move || watcher.run(drop));
    assert_eq!(until(cx, |cx| label(window, cx)), "1 copy of Inser connected");
    with_language(Language::French, || assert_eq!(label(window, cx).as_deref(), Some("1 copie d’Inser connectée")));
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click(ElementId::Name("agents-followers".into()), cx);
    })
    .unwrap();
    store.read_with(cx, |s, _| {
        assert_eq!((s.view, s.settings_page.clone()), (View::Settings, SettingsPage::Named(NamedPage::Harness)));
    });
    assert!(nearby.update(cx, |n, _| n.take_devices_asked() && !n.take_devices_asked()), "une seule fois");

    stop.stop();
    until(cx, |cx| label(window, cx).is_none().then_some(()));
    following.join().unwrap();
}

#[gpui_kit::test]
fn the_sign_says_how_many_and_names_them_only_when_all_are_named(_: &mut TestAppContext) {
    let said = |devices: &[(Option<&str>, bool)]| {
        let now = devices.iter().map(|(name, phone)| Follower { name: name.map(str::to_owned), phone: *phone }).collect();
        let followers = Followers { now, _nearby: None };
        [Language::English, Language::French].map(|language| with_language(language, || followers.label().to_string()))
    };
    assert_eq!(said(&[(None, true)]), ["1 iPhone connected", "1 iPhone connecté"]);
    assert_eq!(said(&[(Some("iPhone Duo"), true)]), ["1 iPhone connected: iPhone Duo", "1 iPhone connecté : iPhone Duo"]);
    assert_eq!(said(&[(Some("iPhone Duo"), true), (None, true)]), ["2 iPhones connected", "2 iPhone connectés"]);
    assert_eq!(said(&[(None, true), (None, false)]), ["2 devices connected", "2 appareils connectés"]);
    assert_eq!(said(&[(None, false), (None, false)]), ["2 copies of Inser connected", "2 copies d’Inser connectées"]);
}
