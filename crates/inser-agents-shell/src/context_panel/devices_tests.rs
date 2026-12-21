//! US26 (I50-A02) · l'onglet Appareils de la colonne de droite. Il n'est proposé qu'avec un
//! service installé. Il y a un panneau par session, et la réservation puis le démarrage d'un
//! appareil de recette se font depuis l'onglet. La perte du harness impose la relecture, et
//! fermer l'onglet ne libère rien. Libellés FR et EN.
//!
//! Service réel (`DeviceBench`, journal dans un dossier temporaire neuf) sur une doublure
//! PRIVÉE qui reproduit `inser_core::backend::devices::synthetic::recipe()`. Ce module n'est
//! compilé qu'avec `cfg(test)` d'inser-core ou la feature `automation`, absente de ces tests.
//! Aucun outil exécuté, aucun appareil. Ces tests ne valent pas rendu réel.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, TestAppContext, WindowBounds, WindowOptions, size};
use inser_agents::review::open::open_devices;
use inser_agents::store::HarnessLink;
use inser_agents_ui::device_review::{device_bench, set_device_bench};
use inser_core::backend::devices::{
    AppId, AppInfo, DeviceAdapter, DeviceBench, DeviceError, DeviceFuture, DeviceId, DeviceKind, Holder, Ledger, Operation, Platform, Power,
    ToolState, ToolStatus, VirtualDevice, system_clock,
};
use inser_core::backend::window_capture::{CapturedFrame, WindowToken};
use inser_core::i18n::{Language, with_language};

use super::*;

struct Slot {
    id: &'static str,
    name: &'static str,
    os: &'static str,
    power: Power,
    marker: u64,
    screen: (u32, u32, [u8; 4]),
}

/// Le jeu de la recette : iPhone 15 éteint, iPad Air déjà lancé « par l'utilisateur », Pixel 8
/// éteint, chacun avec « Shop ».
struct Recipe {
    platform: Platform,
    slots: Mutex<Vec<Slot>>,
    counts: Mutex<HashMap<&'static str, usize>>,
}

impl Recipe {
    fn pair() -> (Arc<Self>, Arc<Self>) {
        let ios = Self {
            platform: Platform::Ios,
            slots: Mutex::new(vec![
                Slot { id: "0F1E2D3C-0000-4000-8000-000000000001", name: "iPhone 15", os: "17.5", power: Power::Off, marker: 0, screen: (195, 422, [36, 99, 235, 255]) },
                Slot { id: "0F1E2D3C-0000-4000-8000-000000000002", name: "iPad Air", os: "18.1", power: Power::Running, marker: 1, screen: (410, 295, [124, 58, 237, 255]) },
            ]),
            counts: Mutex::default(),
        };
        let android = Self {
            platform: Platform::Android,
            slots: Mutex::new(vec![Slot { id: "Pixel_8_API_34", name: "Pixel 8", os: "14", power: Power::Off, marker: 0, screen: (422, 195, [22, 163, 74, 255]) }]),
            counts: Mutex::default(),
        };
        (Arc::new(ios), Arc::new(android))
    }

    fn count(&self, what: &'static str) -> usize {
        self.counts.lock().unwrap().get(what).copied().unwrap_or(0)
    }

    fn bump(&self, what: &'static str) {
        *self.counts.lock().unwrap().entry(what).or_default() += 1;
    }

    fn power(&self, id: &str) -> Power {
        self.slots.lock().unwrap().iter().find(|s| s.id == id).map_or(Power::Unknown, |s| s.power)
    }

    fn with<T>(&self, id: &DeviceId, f: impl FnOnce(&mut Slot) -> Result<T, DeviceError>) -> Result<T, DeviceError> {
        self.slots.lock().unwrap().iter_mut().find(|s| s.id == id.as_str()).ok_or(DeviceError::NotFound).and_then(f)
    }
}

fn ready<T: Send + 'static>(v: Result<T, DeviceError>) -> DeviceFuture<T> {
    Box::pin(std::future::ready(v))
}

fn shop() -> AppInfo {
    AppInfo { id: AppId::new("com.example.shop"), name: "Shop".into(), version: Some("2.3".into()) }
}

impl DeviceAdapter for Recipe {
    fn platform(&self) -> Platform {
        self.platform
    }
    fn tools(&self) -> Vec<ToolStatus> {
        let tool = if self.platform == Platform::Ios { "simctl" } else { "adb" };
        vec![ToolStatus { platform: self.platform, tool: tool.into(), state: ToolState::Available, purpose: "" }]
    }
    fn missing_for(&self, _: Operation) -> Option<DeviceError> {
        None
    }
    fn list(&self) -> DeviceFuture<Vec<VirtualDevice>> {
        let kind = if self.platform == Platform::Ios { DeviceKind::Simulator } else { DeviceKind::Emulator };
        let slots = self.slots.lock().unwrap();
        ready(Ok(slots
            .iter()
            .map(|s| VirtualDevice {
                platform: self.platform,
                id: DeviceId::new(s.id),
                name: s.name.into(),
                kind,
                os_version: s.os.into(),
                power: s.power,
                boot_marker: (s.power == Power::Running).then(|| format!("boot-{}", s.marker)),
            })
            .collect()))
    }
    fn boot(&self, id: &DeviceId) -> DeviceFuture<()> {
        self.bump("boot");
        ready(self.with(id, |s| {
            s.power = Power::Running;
            s.marker += 10;
            Ok(())
        }))
    }
    fn apps(&self, _: &DeviceId) -> DeviceFuture<Vec<AppInfo>> {
        ready(Ok(vec![shop()]))
    }
    fn app_info(&self, _: &DeviceId, app: &AppId) -> DeviceFuture<Option<AppInfo>> {
        ready(Ok((app == &shop().id).then(shop)))
    }
    fn launch(&self, _: &DeviceId, _: &AppId) -> DeviceFuture<()> {
        self.bump("launch");
        ready(Ok(()))
    }
    fn screenshot(&self, id: &DeviceId) -> DeviceFuture<CapturedFrame> {
        self.bump("capture");
        ready(self.with(id, |s| {
            let (w, h, color) = s.screen;
            CapturedFrame::new(WindowToken::from_raw(0), w, h, 1.0, color.repeat((w * h) as usize)).map_err(DeviceError::Capture)
        }))
    }
    fn shutdown(&self, id: &DeviceId) -> DeviceFuture<()> {
        self.bump("shutdown");
        ready(self.with(id, |s| {
            s.power = Power::Off;
            Ok(())
        }))
    }
}

struct Env {
    _dir: tempfile::TempDir,
    store: Entity<AgentsStore>,
    ios: Arc<Recipe>,
    android: Arc<Recipe>,
    bench: Arc<DeviceBench>,
}

fn setup(cx: &mut TestAppContext) -> Env {
    use inser_agents::compose::storage::{LocalStore, set_local_store};
    use inser_agents::harness::{
        HarnessClient,
        mock::{MockHarness, MockOptions},
        set_harness_client,
    };
    use inser_agents::persist::{Storage, set_storage};
    use inser_agents::store::View;
    use serde_json::json;

    let dir = tempfile::tempdir().unwrap();
    let (ios, android) = Recipe::pair();
    let bench = Arc::new(DeviceBench::new(
        "local",
        vec![ios.clone() as Arc<dyn DeviceAdapter>, android.clone() as Arc<dyn DeviceAdapter>],
        Ledger::open(dir.path().join("device-reservations")),
        system_clock(),
    ));
    let mock = MockHarness::new(MockOptions::instant());
    let store = cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
        inser_agents_ui::init(cx);
        let store = cx.new(|_| {
            let mut s = AgentsStore::empty();
            s.link = HarnessLink::Ready;
            s.rpc_protocol = Some(3);
            s.view = View::Sessions;
            s.panes = vec!["desk-a".into()];
            for id in ["desk-a", "desk-b"] {
                s.tasks.insert(id.into(), serde_json::from_value(json!({"taskId": id, "repo": "/Users/dev/proj", "engine": "codex", "state": "idle"})).unwrap());
            }
            s
        });
        AgentsStore::set_global(cx, store.clone());
        store
    });
    Env { _dir: dir, store, ios, android, bench }
}

fn panel(cx: &mut TestAppContext, task: &str) -> AnyWindowHandle {
    let task = task.to_string();
    cx.update(|cx| {
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(520.0), px(760.0)) })),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, |w, cx| cx.new(|cx| ContextPanel::for_session(task, w, cx)))
    })
    .unwrap()
    .0
}

fn press(window: AnyWindowHandle, cx: &mut TestAppContext, id: &'static str) {
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click(id, cx);
    })
    .unwrap();
    cx.run_until_parked();
}

fn label(window: AnyWindowHandle, cx: &mut TestAppContext, id: &'static str) -> Option<String> {
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.try_find(id).and_then(|n| n.label().map(str::to_owned))
    })
    .unwrap()
}

fn shown(window: AnyWindowHandle, cx: &mut TestAppContext, id: &'static str) -> bool {
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.try_find(id).is_some()
    })
    .unwrap()
}

fn active(cx: &mut TestAppContext, task: &str) -> ReviewTab {
    cx.update(|cx| active_tab(&ReviewTabs::global(cx).read(cx).tabs(task)).clone())
}

const IPHONE: &str = "0F1E2D3C-0000-4000-8000-000000000001";
const IPAD: &str = "0F1E2D3C-0000-4000-8000-000000000002";

#[test]
fn us26_libelle_icone_et_etat_vide_de_l_onglet_appareils() {
    let open = vec![ReviewTab::Changes, ReviewTab::Devices];
    assert_eq!(tab_label(&ReviewTab::Devices, &open), "Devices");
    assert_eq!(tab_icon(&ReviewTab::Devices), Lucide::Smartphone);
    let (title, text) = no_session_screen(&ReviewTab::Devices);
    assert_eq!(title, "Devices require a session");
    assert!(text.starts_with("Start a session"));
    with_language(Language::French, || {
        assert_eq!(tab_label(&ReviewTab::Devices, &open), "Appareils");
        assert_eq!(no_session_screen(&ReviewTab::Devices).0, "Les appareils s’ouvrent dans une session");
    });
}

/// Sans service : ni tuile ni onglet. Service installé : la tuile « Appareils » de « Nouvel
/// onglet » ouvre l'onglet de la session, qui monte le panneau de vérification. FR et EN.
#[gpui_kit::test]
fn us26_onglet_appareils_absent_sans_service_present_avec_service(cx: &mut TestAppContext) {
    let env = setup(cx);
    let window = panel(cx, "desk-a");
    cx.update(|cx| ReviewTabs::global(cx).update(cx, |t, cx| t.new_tab("desk-a", cx)));
    assert!(shown(window, cx, "home-tool-Changements"));
    assert!(!shown(window, cx, "home-tool-Devices"), "sans service, aucune entrée");
    assert!(!cx.update(|cx| open_devices("desk-a", cx)));
    assert!(!cx.update(|cx| ReviewTabs::global(cx).read(cx).tabs("desk-a").open.contains(&ReviewTab::Devices)));

    cx.update(|cx| set_device_bench(Some(env.bench.clone()), cx));
    assert_eq!(label(window, cx, "home-tool-Devices").as_deref(), Some("Devices"));
    cx.update_window(window, |_, w, cx| {
        with_language(Language::French, || {
            w.render_frame(cx);
            assert_eq!(w.find("home-tool-Devices").label(), Some("Appareils"));
        });
    })
    .unwrap();
    press(window, cx, "home-tool-Devices");
    assert_eq!(active(cx, "desk-a"), ReviewTab::Devices);
    assert_eq!(label(window, cx, "device-review").as_deref(), Some("Virtual device"));
    assert_eq!(label(window, cx, "device-review-list").as_deref(), Some("Find virtual devices"));
    cx.update_window(window, |_, w, cx| {
        with_language(Language::French, || {
            w.render_frame(cx);
            assert_eq!(w.find("device-review").label(), Some("Appareil virtuel"));
            assert_eq!(w.find("device-review-list").label(), Some("Chercher les appareils virtuels"));
        });
    })
    .unwrap();
    assert_eq!(env.ios.count("boot") + env.android.count("boot"), 0, "rien n'est interrogé ni démarré à l'ouverture");
    assert!(cx.update(|cx| device_bench(cx).is_some()));
    assert!(env.store.read_with(cx, |s, _| s.tasks.contains_key("desk-a")));
}

/// Réservation puis démarrage de l'iPhone de recette depuis l'onglet de la session A. L'onglet
/// de B a son propre panneau : la cible y apparaît occupée et ne se choisit pas. La perte du
/// harness impose la relecture. Fermer puis rouvrir l'onglet garde la réservation, sans arrêt.
#[gpui_kit::test]
fn us26_onglet_appareils_reservation_puis_demarrage_d_un_appareil_de_recette(cx: &mut TestAppContext) {
    let env = setup(cx);
    cx.update(|cx| set_device_bench(Some(env.bench.clone()), cx));
    let a = panel(cx, "desk-a");
    let b = panel(cx, "desk-b");
    assert!(cx.update(|cx| open_devices("desk-a", cx)));
    assert!(cx.update(|cx| open_devices("desk-b", cx)));

    press(a, cx, "device-review-list");
    assert_eq!(label(a, cx, "device-review-device-0").as_deref(), Some("iPad Air · iOS 18.1 · Running · Free"));
    assert_eq!(label(a, cx, "device-review-device-2").as_deref(), Some("Pixel 8 · Android 14 · Off · Free"));
    press(a, cx, "device-review-device-1");
    assert_eq!(label(a, cx, "device-review-target").as_deref(), Some("iPhone 15 · iOS 17.5 · Off · Reserved by this session"));
    assert_eq!(env.ios.count("boot"), 0, "la réservation ne démarre rien");
    press(a, cx, "device-review-boot");
    assert_eq!(env.ios.count("boot"), 1);
    assert_eq!(env.ios.power(IPHONE), Power::Running);
    assert_eq!(label(a, cx, "device-review-origin").as_deref(), Some("Start requested by this session."));
    assert!(shown(a, cx, "device-review-apps"));
    // Le service attribue la réservation à cette session, au profil connecté.
    let held = futures::executor::block_on(env.bench.resume(&Holder::new("kernel", "desk-a")));
    assert_eq!(held.len(), 1);
    assert!(held[0].as_ref().is_ok_and(|r| r.hold.device_name == "iPhone 15"));

    // B : son propre panneau, la cible de A occupée et inerte ; l'iPad de l'utilisateur reste libre.
    press(b, cx, "device-review-list");
    assert_eq!(label(b, cx, "device-review-device-1").as_deref(), Some("iPhone 15 · iOS 17.5 · Running · Used by another session"));
    cx.update_window(b, |_, w, cx| {
        with_language(Language::French, || {
            w.render_frame(cx);
            assert!(w.find("device-review-device-1").label().is_some_and(|l| l.ends_with("Utilisé par une autre session")));
        });
    })
    .unwrap();
    press(b, cx, "device-review-device-1");
    assert!(!shown(b, cx, "device-review-target") && !shown(b, cx, "device-review-error"), "une cible occupée ne se choisit pas");
    assert!(shown(b, cx, "device-review-device-1"), "B reste sur la liste");
    let b_held = futures::executor::block_on(env.bench.resume(&Holder::new("kernel", "desk-b")));
    assert!(b_held.is_empty(), "B ne détient rien");

    // Perte du harness pendant l'essai : relecture exigée, même après reconnexion.
    env.store.update(cx, |s, cx| {
        s.link = HarnessLink::Lost { reason: "arrêt".into(), attempts: None };
        cx.notify();
    });
    cx.run_until_parked();
    assert!(shown(a, cx, "device-review-stale"));
    env.store.update(cx, |s, cx| {
        s.link = HarnessLink::Ready;
        cx.notify();
    });
    cx.run_until_parked();
    assert!(shown(a, cx, "device-review-stale") && !shown(a, cx, "device-review-release"));
    press(a, cx, "device-review-resume");
    assert_eq!(label(a, cx, "device-review-origin").as_deref(), Some("Start requested by this session."));

    // Fermer l'onglet ne libère rien ; rouvert, il montre la même réservation.
    cx.update(|cx| ContextPanel::close("desk-a", "devices", cx));
    assert!(!shown(a, cx, "device-review"));
    assert!(cx.update(|cx| open_devices("desk-a", cx)));
    assert_eq!(label(a, cx, "device-review-target").as_deref(), Some("iPhone 15 · iOS 17.5 · Running · Reserved by this session"));
    assert_eq!(env.ios.count("shutdown") + env.android.count("shutdown"), 0, "aucun arrêt implicite");
    assert_eq!(env.ios.power(IPAD), Power::Running, "le simulateur de l'utilisateur reste actif");
}
