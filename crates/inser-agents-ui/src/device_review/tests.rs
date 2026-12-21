//! US26 (T130) : la vue sur le vrai service de réservation et une doublure PRIVÉE d'adaptateur
//! (appareils synthétiques, aucun outil exécuté), journal dans un dossier temporaire neuf,
//! stockages en mémoire. Ces tests exercent la vue en contexte de test GPUI ; ils ne valent
//! pas rendu réel (voir le reçu I50-A01 pour la recette visuelle du coordinateur).

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;

use gpui_kit::{AnyWindowHandle, Bounds,Entity, TestAppContext, WindowBounds, WindowOptions, size, test::TestWindowExt as _};
use inser_agents::compose::drafts::{Draft, DraftsStore};
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::persist::{Storage, set_storage};
use inser_agents::store::AgentsStore;
use inser_core::backend::devices::{
    AppId, AppInfo, DeviceAdapter, DeviceBench, DeviceError, DeviceFuture, DeviceId, DeviceKind, Ledger, Operation, Platform, Power, ToolState, ToolStatus,
    VirtualDevice, RESERVATION_TTL,
};
use inser_core::backend::window_capture::{CapturedFrame, WindowToken};
use inser_core::i18n::{Language, with_language};

use super::*;

struct Fake {
    id: &'static str,
    name: &'static str,
    os: &'static str,
    power: Power,
    marker: u64,
    screen: (u32, u32),
}

/// Doublure privée d'une plateforme.
struct Double {
    platform: Platform,
    tool: Mutex<ToolState>,
    devices: Mutex<Vec<Fake>>,
    counts: Mutex<HashMap<&'static str, usize>>,
    /// Faux par défaut, comme simctl : le premier plan est illisible.
    reads_front: AtomicBool,
    front: Mutex<Option<AppId>>,
    /// La réponse de la lecture des applications (par défaut : Shop seule).
    apps: Mutex<Result<Vec<AppInfo>, DeviceError>>,
    /// L'état laissé par la prochaine commande d'arrêt (par défaut : éteint).
    stop_leaves: Mutex<Option<Power>>,
    /// Joué au début de la prochaine commande d'arrêt, sur la tâche du service (elle peut y
    /// attendre : commande lente).
    on_stop: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl Double {
    fn new(platform: Platform, devices: Vec<Fake>) -> Arc<Self> {
        Arc::new(Self {
            platform,
            tool: Mutex::new(ToolState::Available),
            devices: Mutex::new(devices),
            counts: Mutex::default(),
            reads_front: AtomicBool::new(false),
            front: Mutex::default(),
            apps: Mutex::new(Ok(vec![shop()])),
            stop_leaves: Mutex::default(),
            on_stop: Mutex::default(),
        })
    }

    fn count(&self, what: &'static str) -> usize {
        self.counts.lock().unwrap().get(what).copied().unwrap_or(0)
    }

    /// Tous les appels qui, en production, exécuteraient l'outil.
    fn calls(&self) -> usize {
        self.counts.lock().unwrap().values().sum()
    }

    fn bump(&self, what: &'static str) {
        *self.counts.lock().unwrap().entry(what).or_default() += 1;
    }

    fn with<T>(&self, id: &DeviceId, f: impl FnOnce(&mut Fake) -> T) -> Result<T, DeviceError> {
        self.devices.lock().unwrap().iter_mut().find(|d| d.id == id.as_str()).map(f).ok_or(DeviceError::NotFound)
    }
}

fn ready<T: Send + 'static>(v: Result<T, DeviceError>) -> DeviceFuture<T> {
    Box::pin(std::future::ready(v))
}

fn shop() -> AppInfo {
    AppInfo { id: AppId::new("com.example.shop"), name: "Shop".into(), version: Some("2.3".into()) }
}

impl DeviceAdapter for Double {
    fn platform(&self) -> Platform {
        self.platform
    }
    fn tools(&self) -> Vec<ToolStatus> {
        let tool = if self.platform == Platform::Ios { "simctl" } else { "adb" };
        vec![ToolStatus { platform: self.platform, tool: tool.into(), state: *self.tool.lock().unwrap(), purpose: "" }]
    }
    fn missing_for(&self, _: Operation) -> Option<DeviceError> {
        let tool = if self.platform == Platform::Ios { "simctl" } else { "adb" };
        (*self.tool.lock().unwrap() != ToolState::Available).then(|| DeviceError::ToolMissing { platform: self.platform, tool: tool.into() })
    }
    fn list(&self) -> DeviceFuture<Vec<VirtualDevice>> {
        self.bump("list");
        let kind = if self.platform == Platform::Ios { DeviceKind::Simulator } else { DeviceKind::Emulator };
        ready(Ok(self
            .devices
            .lock()
            .unwrap()
            .iter()
            .map(|d| VirtualDevice {
                platform: self.platform,
                id: DeviceId::new(d.id),
                name: d.name.into(),
                kind,
                os_version: d.os.into(),
                power: d.power,
                boot_marker: (d.power == Power::Running).then(|| format!("m{}", d.marker)),
            })
            .collect()))
    }
    fn boot(&self, id: &DeviceId) -> DeviceFuture<()> {
        self.bump("boot");
        ready(self.with(id, |d| {
            d.power = Power::Running;
            d.marker += 1;
        }))
    }
    fn apps(&self, _: &DeviceId) -> DeviceFuture<Vec<AppInfo>> {
        self.bump("apps");
        ready(self.apps.lock().unwrap().clone())
    }
    fn app_info(&self, _: &DeviceId, app: &AppId) -> DeviceFuture<Option<AppInfo>> {
        self.bump("app_info");
        ready(Ok((app == &shop().id).then(shop)))
    }
    fn launch(&self, _: &DeviceId, app: &AppId) -> DeviceFuture<()> {
        self.bump("launch");
        *self.front.lock().unwrap() = Some(app.clone());
        ready(Ok(()))
    }
    fn foreground(&self, _: &DeviceId) -> DeviceFuture<Option<AppId>> {
        self.bump("foreground");
        ready(Ok(self.reads_front.load(Ordering::SeqCst).then(|| self.front.lock().unwrap().clone()).flatten()))
    }
    fn screenshot(&self, id: &DeviceId) -> DeviceFuture<CapturedFrame> {
        self.bump("capture");
        ready(self.with(id, |d| d.screen).and_then(|(w, h)| CapturedFrame::new(WindowToken::from_raw(0), w, h, 1.0, [40, 80, 160, 255].repeat((w * h) as usize)).map_err(DeviceError::Capture)))
    }
    fn shutdown(&self, id: &DeviceId) -> DeviceFuture<()> {
        self.bump("shutdown");
        let hook = self.on_stop.lock().unwrap().take();
        if let Some(hook) = hook {
            hook();
        }
        let leaves = self.stop_leaves.lock().unwrap().take().unwrap_or(Power::Off);
        ready(self.with(id, |d| d.power = leaves))
    }
}

/// Temps monotone factice : chaque pause du constat d'arrêt l'avance sans attendre.
#[derive(Default)]
struct Instant0(Mutex<std::time::Duration>);

impl inser_core::backend::devices::Pace for Instant0 {
    fn now(&self) -> std::time::Duration {
        *self.0.lock().unwrap()
    }
    fn sleep(&self, duration: std::time::Duration) {
        *self.0.lock().unwrap() += duration;
    }
}

struct Rig {
    window: AnyWindowHandle,
    view: Entity<DeviceReview>,
    ios: Arc<Double>,
    android: Arc<Double>,
    clock: Arc<AtomicU64>,
    events: Rc<RefCell<Vec<String>>>,
    _dir: tempfile::TempDir,
}

fn dest(task: &str, cx: &mut TestAppContext) -> Destination {
    let version = cx.update(|cx| DraftsStore::global(cx).read(cx).draft_generation(task));
    Destination { host: "local".into(), profile: "kernel".into(), task: task.into(), draft_version: version }
}

/// Un iPhone éteint (« Fil 1 » : t1), un iPad lancé par l'utilisateur, un Pixel éteint.
fn mount(cx: &mut TestAppContext) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let ios = Double::new(
        Platform::Ios,
        vec![
            Fake { id: "SIM-1", name: "iPhone 15", os: "17.5", power: Power::Off, marker: 0, screen: (6, 12) },
            Fake { id: "SIM-2", name: "iPad Air", os: "18.1", power: Power::Running, marker: 9, screen: (12, 8) },
        ],
    );
    let android = Double::new(Platform::Android, vec![Fake { id: "Pixel_8", name: "Pixel 8", os: "14", power: Power::Off, marker: 0, screen: (16, 9) }]);
    let clock = Arc::new(AtomicU64::new(3_000_000));
    let c = clock.clone();
    let bench = DeviceBench::new("mac-a", vec![ios.clone() as Arc<dyn DeviceAdapter>, android.clone()], Ledger::open(dir.path()), Arc::new(move || c.load(Ordering::SeqCst))).with_pace(Arc::new(Instant0::default()));
    let events: Rc<RefCell<Vec<String>>> = Rc::default();
    let e = events.clone();
    let (window, view) = cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        crate::init(cx);
        set_device_bench(Some(Arc::new(bench)), cx);
        let store = cx.new(|_| {
            let mut s = AgentsStore::empty();
            for id in ["t1", "t2"] {
                s.tasks.insert(id.into(), serde_json::from_value(serde_json::json!({ "taskId": id, "repo": "/r", "engine": "codex", "state": "running" })).unwrap());
            }
            s.rpc_protocol = Some(3);
            s
        });
        AgentsStore::set_global(cx, store);
        DraftsStore::global(cx).update(cx, |d, cx| {
            d.set_draft("t1", Draft::text("Voir l’appareil"), cx);
            d.set_draft("t2", Draft::text("Autre fil"), cx);
        });
        let options = WindowOptions { window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(520.0), px(760.0)) })), ..Default::default() };
        let (window, view) = gpui_kit::open_window(options, cx, |_, cx| cx.new(DeviceReview::new)).unwrap();
        cx.subscribe(&view, move |_, event: &DeviceReviewEvent, _| {
            e.borrow_mut().push(match event {
                DeviceReviewEvent::Attached { file, .. } => format!("attached:{}", file.name),
                DeviceReviewEvent::Removed { file, .. } => format!("removed:{}", file.name),
                DeviceReviewEvent::CaptureWindow(d) => format!("capture-window:{}", d.task),
                DeviceReviewEvent::AddManually(d) => format!("manual:{}", d.task),
            })
        })
        .detach();
        (window, view)
    });
    let d = dest("t1", cx);
    view.update(cx, |v, cx| v.set_session(d, Holder::new("kernel", "t1"), "Fil 1", cx));
    Rig { window, view, ios, android, clock, events, _dir: dir }
}

/// Le texte `Description` (bloc `iTXt`) de la dernière pièce du brouillon `key`.
fn attached_description(cx: &mut TestAppContext, key: &str) -> Option<String> {
    let file = cx.update(|cx| DraftsStore::global(cx).read(cx).draft(key).files.last().cloned())?;
    let png = inser_agents::compose::attachments::web_proof::data_url_bytes(&file.content)?;
    let mut at = 8;
    while at + 12 <= png.len() {
        let len = u32::from_be_bytes(png[at..at + 4].try_into().ok()?) as usize;
        let data = png.get(at + 8..at + 8 + len)?;
        if &png[at + 4..at + 8] == b"iTXt"
            && let Some(text) = data.strip_prefix(b"Description\0\0\0\0\0")
        {
            return String::from_utf8(text.to_vec()).ok();
        }
        at += 12 + len;
    }
    None
}

fn files(cx: &mut TestAppContext, key: &str) -> Vec<String> {
    cx.update(|cx| DraftsStore::global(cx).read(cx).draft(key).files.into_iter().map(|f| f.name).collect())
}

/// Clique `id` puis laisse les réponses du service arriver.
fn click(r: &Rig, cx: &mut TestAppContext, id: &'static str) {
    cx.update_window(r.window, |_, w, cx| {
        w.render_frame(cx);
        w.click(id, cx);
    })
    .unwrap();
    cx.run_until_parked();
}

fn label(r: &Rig, cx: &mut TestAppContext, id: &'static str) -> Option<String> {
    cx.update_window(r.window, |_, w, cx| {
        w.render_frame(cx);
        w.try_find(id).and_then(|n| n.label().map(str::to_owned))
    })
    .unwrap()
}

fn present(r: &Rig, cx: &mut TestAppContext, id: &'static str) -> bool {
    cx.update_window(r.window, |_, w, cx| {
        w.render_frame(cx);
        w.try_find(id).is_some()
    })
    .unwrap()
}

#[gpui_kit::test]
fn us26_vue_ios_choix_reservation_capture_qualifiee_jointe_puis_retiree(cx: &mut TestAppContext) {
    let r = mount(cx);
    assert_eq!(label(&r, cx, "device-review-list").as_deref(), Some("Find virtual devices"));
    assert_eq!(r.ios.count("boot") + r.ios.count("capture"), 0, "rien n'est interrogé avant le geste");
    click(&r, cx, "device-review-list");
    assert_eq!(label(&r, cx, "device-review-device-0").as_deref(), Some("iPad Air · iOS 18.1 · Running · Free"));
    assert!(label(&r, cx, "device-review-tool-0").unwrap().contains("simctl"));
    // Une étape à la fois : la liste disparaît une fois la cible réservée.
    click(&r, cx, "device-review-device-1");
    assert!(!present(&r, cx, "device-review-device-0"));
    assert_eq!(label(&r, cx, "device-review-target").as_deref(), Some("iPhone 15 · iOS 17.5 · Off · Reserved by this session"));
    click(&r, cx, "device-review-boot");
    assert_eq!(label(&r, cx, "device-review-origin").as_deref(), Some("Start requested by this session."));
    click(&r, cx, "device-review-apps");
    click(&r, cx, "device-review-app-0");
    assert_eq!(label(&r, cx, "device-review-confirm-text").as_deref(), Some("Open Shop (com.example.shop) on iPhone 15? Only this app on this reserved device. Nothing is installed."));
    assert_eq!(r.ios.count("launch"), 0, "rien n'est ouvert avant l'accord");
    click(&r, cx, "device-review-open-confirm");
    assert_eq!(r.ios.count("launch"), 1);
    click(&r, cx, "device-review-capture");
    // Premier plan illisible (comme tout iOS réel) : l'application n'est pas affirmée.
    assert_eq!(label(&r, cx, "device-review-provenance").as_deref(), Some("iOS 17.5 · iPhone 15 · Shop 2.3 · portrait · foreground app not verified"));
    assert_eq!(label(&r, cx, "device-review-destination").as_deref(), Some("Will be added to Fil 1"));
    let shot = label(&r, cx, "device-review-shot").unwrap();
    assert!(shot.contains("6 × 12 pixels") && shot.contains("foreground app not verified"), "{shot}");
    cx.update_window(r.window, |_, w, cx| {
        with_language(Language::French, || {
            w.render_frame(cx);
            assert_eq!(w.find("device-review-attach").label(), Some("Ajouter au brouillon"));
            assert_eq!(w.find("device-review-provenance").label(), Some("iOS 17.5 · iPhone 15 · Shop 2.3 · portrait · application au premier plan non vérifiée"));
        });
    })
    .unwrap();
    click(&r, cx, "device-review-attach");
    assert_eq!(files(cx, "t1"), ["ios-17.5-com.example.shop-2.3-portrait.png"]);
    assert_eq!(attached_description(cx, "t1").as_deref(), Some("iOS 17.5 · iPhone 15 · Shop 2.3 · portrait · foreground app not verified"), "description de la pièce jointe");
    assert!(files(cx, "t2").is_empty(), "seul le brouillon visé");
    assert_eq!(label(&r, cx, "device-review-attached").as_deref(), Some("Added to Fil 1: ios-17.5-com.example.shop-2.3-portrait.png"));
    click(&r, cx, "device-review-remove");
    assert!(files(cx, "t1").is_empty());
    assert_eq!(*r.events.borrow(), ["attached:ios-17.5-com.example.shop-2.3-portrait.png", "removed:ios-17.5-com.example.shop-2.3-portrait.png"]);
    assert_eq!(r.ios.count("capture"), 1);
    // Premier plan relevé : l'application est affirmée, sans mention.
    r.ios.reads_front.store(true, Ordering::SeqCst);
    click(&r, cx, "device-review-capture");
    assert_eq!(r.ios.count("capture"), 2);
    assert_eq!(label(&r, cx, "device-review-provenance").as_deref(), Some("iOS 17.5 · iPhone 15 · Shop 2.3 · portrait"));
    click(&r, cx, "device-review-attach");
    assert_eq!(attached_description(cx, "t1").as_deref(), Some("iOS 17.5 · iPhone 15 · Shop 2.3 · portrait"));
}

#[gpui_kit::test]
fn us26_vue_outil_absent_motif_et_choix_sans_installation(cx: &mut TestAppContext) {
    let r = mount(cx);
    *r.ios.tool.lock().unwrap() = ToolState::Missing;
    click(&r, cx, "device-review-list");
    assert!(label(&r, cx, "device-review-refusal-0").unwrap().contains("Nothing was installed"));
    assert!(label(&r, cx, "device-review-tool-0").unwrap().contains("missing"));
    // Une autre session détient le Pixel : motif et choix, aucune prise de contrôle.
    let bench = cx.update(|cx| device_bench(cx).unwrap());
    futures::executor::block_on(bench.reserve(&Holder::new("kernel", "t2"), Platform::Android, &DeviceId::new("Pixel_8"))).unwrap();
    click(&r, cx, "device-review-refresh");
    assert_eq!(label(&r, cx, "device-review-device-0").as_deref(), Some("Pixel 8 · Android 14 · Off · Used by another session"));
    cx.update_window(r.window, |_, w, cx| {
        w.render_frame(cx);
        w.click("device-review-device-0", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert!(!present(&r, cx, "device-review-error"), "une cible occupée ne se choisit pas");
    // Réservation demandée malgré tout (course) : refus expliqué, choix proposés.
    r.view.update(cx, |v, cx| v.reserve(Platform::Android, DeviceId::new("Pixel_8"), cx));
    cx.run_until_parked();
    assert_eq!(label(&r, cx, "device-review-error").as_deref(), Some("Another session is using this device. It wasn’t taken over."));
    for id in ["device-review-choice-another", "device-review-choice-check", "device-review-choice-window", "device-review-choice-manual"] {
        assert!(present(&r, cx, id), "{id}");
    }
    assert!(!present(&r, cx, "device-review-choice-take-over"));
    cx.update_window(r.window, |_, w, cx| {
        with_language(Language::French, || {
            w.render_frame(cx);
            assert_eq!(w.find("device-review-choice-window").label(), Some("Capturer une fenêtre à la place"));
        });
    })
    .unwrap();
    click(&r, cx, "device-review-choice-window");
    assert_eq!(*r.events.borrow(), ["capture-window:t1"]);
}

#[gpui_kit::test]
fn us26_vue_retour_de_session_relecture_puis_liberation_sans_arret(cx: &mut TestAppContext) {
    let r = mount(cx);
    click(&r, cx, "device-review-list");
    click(&r, cx, "device-review-device-1");
    click(&r, cx, "device-review-boot");
    // Changement de session puis connexion perdue au-delà de l'échéance.
    let d2 = dest("t2", cx);
    r.view.update(cx, |v, cx| v.set_session(d2, Holder::new("kernel", "t2"), "Fil 2", cx));
    assert_eq!(label(&r, cx, "device-review-list").as_deref(), Some("Find virtual devices"), "l'autre session a son propre parcours");
    r.clock.fetch_add(RESERVATION_TTL + 60, Ordering::SeqCst);
    let d1 = dest("t1", cx);
    r.view.update(cx, |v, cx| v.set_session(d1, Holder::new("kernel", "t1"), "Fil 1", cx));
    assert!(label(&r, cx, "device-review-stale").unwrap().contains("read again"));
    click(&r, cx, "device-review-resume");
    assert!(!present(&r, cx, "device-review-stale"));
    assert_eq!(label(&r, cx, "device-review-origin").as_deref(), Some("Start requested by this session."));
    click(&r, cx, "device-review-release");
    assert!(label(&r, cx, "device-review-release-text").unwrap().starts_with("Release iPhone 15?"));
    assert!(!present(&r, cx, "device-review-stop"), "aucun arrêt, même démarré par cette session");
    click(&r, cx, "device-review-release-confirm");
    assert_eq!(label(&r, cx, "device-review-released").as_deref(), Some("Reservation released. Inser did not shut the device down."));
    assert_eq!(r.ios.count("shutdown"), 0);
}

#[gpui_kit::test]
fn us26_vue_simulateur_de_l_utilisateur_jamais_arrete(cx: &mut TestAppContext) {
    let r = mount(cx);
    click(&r, cx, "device-review-list");
    click(&r, cx, "device-review-device-0");
    assert_eq!(label(&r, cx, "device-review-origin").as_deref(), Some("Already running when reserved."));
    // Connexion perdue dans la même session : relecture exigée avant toute action.
    r.view.update(cx, |v, cx| v.connection_lost(cx));
    assert!(present(&r, cx, "device-review-stale") && !present(&r, cx, "device-review-release"));
    click(&r, cx, "device-review-resume");
    click(&r, cx, "device-review-release");
    assert!(!present(&r, cx, "device-review-stop"), "aucun arrêt proposé");
    click(&r, cx, "device-review-release-confirm");
    assert_eq!(label(&r, cx, "device-review-released").as_deref(), Some("Reservation released. Inser did not shut the device down."));
    assert_eq!(r.ios.count("shutdown"), 0);
    // Sans service installé : seule la capture de fenêtre et l'ajout manuel restent proposés.
    cx.update(|cx| set_device_bench(None, cx));
    click(&r, cx, "device-review-done");
    click(&r, cx, "device-review-list");
    assert!(label(&r, cx, "device-review-error").unwrap().starts_with("Virtual devices aren’t available here."));
    assert!(present(&r, cx, "device-review-choice-window") && present(&r, cx, "device-review-choice-manual"));
    click(&r, cx, "device-review-choice-manual");
    assert_eq!(*r.events.borrow(), ["manual:t1"]);
}

/// I50-A02 : l'hébergement par la colonne de revue.
mod host;

/// U57-F01 : « Libérer » rend seulement la réservation ; « Relire l'état ».
mod liberation;

/// U57-G01 : « Éteindre cet appareil », geste confirmé et exclusif.
mod extinction;

/// UIF-A03 : focus de la question (« Annuler », Échap, retour) ; homonymes dans la liste.
mod question;

/// Recette I28-A04 : le nom accessible de « Voir les applications de cet appareil » est complet
/// côté GPUI (FR et EN) ; le « Voir » manquant de l'instantané vient de l'extracteur de
/// mcp-app-desktop (`stripNavNoise`), pas de ce panneau.
#[gpui_kit::test]
fn nom_accessible_complet_du_bouton_des_applications(cx: &mut TestAppContext) {
    let r = mount(cx);
    click(&r, cx, "device-review-list");
    click(&r, cx, "device-review-device-1");
    click(&r, cx, "device-review-boot");
    cx.update_window(r.window, |_, w, cx| {
        for (language, text) in [(Language::English, "Show the apps on this device"), (Language::French, "Voir les applications de cet appareil")] {
            with_language(language, || {
                w.render_frame(cx);
                let button = w.find("device-review-apps");
                assert_eq!(button.role(), Some(gpui_kit::Role::Button));
                assert_eq!(button.label(), Some(text));
                assert!(button.visible());
            });
        }
    })
    .unwrap();
}

/// Le texte rendu de `id` en anglais puis en français, `None` s'il est absent.
fn both(r: &Rig, cx: &mut TestAppContext, id: &'static str) -> [Option<String>; 2] {
    cx.update_window(r.window, |_, w, cx| {
        [Language::English, Language::French].map(|language| {
            with_language(language, || {
                w.render_frame(cx);
                w.try_find(id).and_then(|n| n.label().map(str::to_owned))
            })
        })
    })
    .unwrap()
}

/// Les gestes offerts (identifiants des boutons connus de l'étape réservée).
fn gestures(r: &Rig, cx: &mut TestAppContext) -> Vec<&'static str> {
    ["device-review-apps", "device-review-apps-reload", "device-review-boot", "device-review-release", "device-review-back", "device-review-resume", "device-review-capture"]
        .into_iter()
        .filter(|id| present(r, cx, id))
        .collect()
}

/// L'iPad Air déjà allumé, réservé : la lecture des applications est possible tout de suite.
fn reserve_running(r: &Rig, cx: &mut TestAppContext) {
    click(r, cx, "device-review-list");
    click(r, cx, "device-review-device-0");
    assert_eq!(label(r, cx, "device-review-target").as_deref(), Some("iPad Air · iOS 18.1 · Running · Reserved by this session"));
}

/// D3 (US57), (a) : une lecture réussie et vide se montre dans le conteneur de la liste, avec
/// la ligne « aucune application », et offre les mêmes gestes qu'une liste non vide.
#[gpui_kit::test]
fn d3_lecture_vide_montre_la_liste_avec_aucune_application(cx: &mut TestAppContext) {
    let r = mount(cx);
    reserve_running(&r, cx);
    *r.ios.apps.lock().unwrap() = Ok(Vec::new());
    click(&r, cx, "device-review-apps");
    assert_eq!(r.ios.count("apps"), 1);
    assert_eq!(
        both(&r, cx, "device-review-apps-empty"),
        [Some("No user-installed app on this device.".into()), Some("Aucune application installée par l’utilisateur sur cet appareil.".into())]
    );
    assert_eq!(both(&r, cx, "device-review-app-list"), [Some("Apps already on the device".into()), Some("Applications déjà présentes".into())]);
    cx.update_window(r.window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("device-review-app-list").role(), Some(gpui_kit::Role::List));
        assert!(w.find("device-review-apps-empty").visible());
    })
    .unwrap();
    assert!(!present(&r, cx, "device-review-app-0"), "aucune ligne d'application");
    assert_eq!(gestures(&r, cx), ["device-review-apps-reload", "device-review-release"], "mêmes gestes qu'une liste non vide");
}

/// (b) : une liste non vide est inchangée ; (c) : jamais lue, le bouton de lecture seul.
#[gpui_kit::test]
fn d3_liste_non_vide_inchangee_et_jamais_lu_bouton_seul(cx: &mut TestAppContext) {
    let r = mount(cx);
    reserve_running(&r, cx);
    assert_eq!(both(&r, cx, "device-review-apps"), [Some("Show the apps on this device".into()), Some("Voir les applications de cet appareil".into())]);
    assert_eq!(both(&r, cx, "device-review-apps-empty"), [None, None], "jamais lu : pas de ligne « aucune application »");
    assert!(!present(&r, cx, "device-review-app-list"));
    assert_eq!(gestures(&r, cx), ["device-review-apps", "device-review-release"]);
    assert_eq!(r.ios.count("apps"), 0, "rien n'est lu avant le geste");
    click(&r, cx, "device-review-apps");
    assert_eq!(both(&r, cx, "device-review-app-0"), [Some("Shop 2.3 · com.example.shop".into()), Some("Shop 2.3 · com.example.shop".into())]);
    assert_eq!(both(&r, cx, "device-review-apps-empty"), [None, None]);
    assert!(!present(&r, cx, "device-review-app-1"));
    assert_eq!(gestures(&r, cx), ["device-review-apps-reload", "device-review-release"]);
}

/// (d) : une lecture en échec garde son message et ne crée pas de liste vide.
#[gpui_kit::test]
fn d3_lecture_en_echec_message_actuel_sans_liste(cx: &mut TestAppContext) {
    let r = mount(cx);
    reserve_running(&r, cx);
    *r.ios.apps.lock().unwrap() = Err(DeviceError::Failed("listapps: exit 1".into()));
    click(&r, cx, "device-review-apps");
    assert_eq!(
        both(&r, cx, "device-review-error"),
        [Some("The tool reported an error: listapps: exit 1".into()), Some("L’outil a signalé une erreur : listapps: exit 1".into())]
    );
    assert_eq!(both(&r, cx, "device-review-apps-empty"), [None, None]);
    assert!(!present(&r, cx, "device-review-app-list"));
    click(&r, cx, "device-review-back");
    assert!(present(&r, cx, "device-review-apps"), "retour : le bouton de lecture, pas une liste vide");
    assert!(!present(&r, cx, "device-review-app-list") && !present(&r, cx, "device-review-apps-empty"));
}

/// (e) : un seul parcours, joué avec une liste d'une application puis avec une liste vide.
/// À chaque étape, « une liste est affichée » vaut la même chose dans les deux cas.
fn shown_lifetime(cx: &mut TestAppContext, read: Vec<AppInfo>) -> Vec<(&'static str, bool)> {
    let r = mount(cx);
    let empty = read.is_empty();
    *r.ios.apps.lock().unwrap() = Ok(read);
    let mut trace = Vec::new();
    let mut note = |step: &'static str, cx: &mut TestAppContext| {
        let shown = present(&r, cx, "device-review-app-list");
        // La liste montrée porte ce qui a été lu, ni plus ni moins.
        assert_eq!(present(&r, cx, "device-review-apps-empty"), shown && empty, "{step}");
        assert_eq!(present(&r, cx, "device-review-app-0"), shown && !empty, "{step}");
        trace.push((step, shown));
    };
    reserve_running(&r, cx);
    note("réservé, jamais lu", cx);
    click(&r, cx, "device-review-apps");
    note("lu", cx);
    // Interruption (connexion perdue) puis reprise.
    r.view.update(cx, |v, cx| v.connection_lost(cx));
    note("interrompu", cx);
    click(&r, cx, "device-review-resume");
    note("repris", cx);
    // Changement de session, puis retour et relecture.
    let d2 = dest("t2", cx);
    r.view.update(cx, |v, cx| v.set_session(d2, Holder::new("kernel", "t2"), "Fil 2", cx));
    note("autre session", cx);
    let d1 = dest("t1", cx);
    r.view.update(cx, |v, cx| v.set_session(d1, Holder::new("kernel", "t1"), "Fil 1", cx));
    note("retour, à relire", cx);
    click(&r, cx, "device-review-resume");
    note("retour relu", cx);
    // Perte de la réservation : libérée ailleurs, constatée à la relecture.
    let bench = cx.update(|cx| device_bench(cx).unwrap());
    let lease = r.view.read_with(cx, |v, _| v.flow().and_then(DeviceFlow::lease)).unwrap();
    bench.release(&lease).unwrap();
    r.view.update(cx, |v, cx| v.connection_lost(cx));
    click(&r, cx, "device-review-resume");
    assert!(present(&r, cx, "device-review-error"));
    note("réservation perdue", cx);
    click(&r, cx, "device-review-back");
    note("refus fermé", cx);
    // Changement d'appareil : l'iPhone éteint ; rien n'est relu sans geste.
    click(&r, cx, "device-review-refresh");
    click(&r, cx, "device-review-device-1");
    assert_eq!(label(&r, cx, "device-review-target").as_deref(), Some("iPhone 15 · iOS 17.5 · Off · Reserved by this session"));
    note("autre appareil réservé", cx);
    click(&r, cx, "device-review-boot");
    note("autre appareil démarré", cx);
    click(&r, cx, "device-review-apps");
    note("autre appareil lu", cx);
    trace
}

const SHOWN: [(&str, bool); 12] = [
    ("réservé, jamais lu", false),
    ("lu", true),
    ("interrompu", false),
    ("repris", true),
    ("autre session", false),
    ("retour, à relire", false),
    ("retour relu", true),
    ("réservation perdue", false),
    ("refus fermé", false),
    ("autre appareil réservé", false),
    ("autre appareil démarré", false),
    ("autre appareil lu", true),
];

#[gpui_kit::test]
fn d3_duree_de_vie_liste_d_une_application(cx: &mut TestAppContext) {
    assert_eq!(shown_lifetime(cx, vec![shop()]), SHOWN);
}

#[gpui_kit::test]
fn d3_duree_de_vie_liste_vide(cx: &mut TestAppContext) {
    assert_eq!(shown_lifetime(cx, Vec::new()), SHOWN);
}

/// E01 (US57) : relire une liste lue. Le geste relance la lecture existante (même transition,
/// même état « Lecture des applications de l'appareil… », même succès, même échec).
fn reload(r: &Rig, cx: &mut TestAppContext) {
    click(r, cx, "device-review-apps-reload");
}

/// (a) liste vide → « Relire » ; la doublure rend ensuite une application : la liste la montre.
#[gpui_kit::test]
fn e01_relire_une_liste_vide_montre_l_application_installee(cx: &mut TestAppContext) {
    let r = mount(cx);
    reserve_running(&r, cx);
    *r.ios.apps.lock().unwrap() = Ok(Vec::new());
    click(&r, cx, "device-review-apps");
    assert!(present(&r, cx, "device-review-apps-empty"));
    assert_eq!(both(&r, cx, "device-review-apps-reload"), [Some("Reload apps".into()), Some("Relire les applications".into())]);
    assert!(!present(&r, cx, "device-review-apps"), "le bouton de lecture initial n'est pas rendu à côté");
    assert_eq!(r.ios.count("apps"), 1);
    // L'utilisateur installe une application, puis relit.
    *r.ios.apps.lock().unwrap() = Ok(vec![shop()]);
    reload(&r, cx);
    assert_eq!(r.ios.count("apps"), 2, "une seule lecture de plus");
    assert_eq!(both(&r, cx, "device-review-app-0"), [Some("Shop 2.3 · com.example.shop".into()), Some("Shop 2.3 · com.example.shop".into())]);
    assert_eq!(both(&r, cx, "device-review-apps-empty"), [None, None], "la ligne « aucune application » disparaît");
    assert_eq!(gestures(&r, cx), ["device-review-apps-reload", "device-review-release"]);
    // La nouvelle liste se choisit comme l'ancienne.
    click(&r, cx, "device-review-app-0");
    assert!(present(&r, cx, "device-review-open-confirm"));
}

/// (b) liste non vide → « Relire » ; une liste devenue vide montre la ligne.
#[gpui_kit::test]
fn e01_relire_une_liste_devenue_vide_montre_la_ligne(cx: &mut TestAppContext) {
    let r = mount(cx);
    reserve_running(&r, cx);
    click(&r, cx, "device-review-apps");
    assert!(present(&r, cx, "device-review-app-0"));
    assert_eq!(gestures(&r, cx), ["device-review-apps-reload", "device-review-release"]);
    *r.ios.apps.lock().unwrap() = Ok(Vec::new());
    reload(&r, cx);
    assert_eq!(r.ios.count("apps"), 2);
    assert!(!present(&r, cx, "device-review-app-0"), "l'ancienne liste est remplacée");
    assert_eq!(
        both(&r, cx, "device-review-apps-empty"),
        [Some("No user-installed app on this device.".into()), Some("Aucune application installée par l’utilisateur sur cet appareil.".into())]
    );
    assert!(present(&r, cx, "device-review-apps-reload"), "on peut relire encore");
}

/// (c) relecture en échec : le message actuel ; la règle du modèle (`apps_loaded`, `Err` n'écrit
/// pas la liste) garde la liste précédente, qui revient au « Retour ».
#[gpui_kit::test]
fn e01_relecture_en_echec_message_actuel_liste_precedente_gardee(cx: &mut TestAppContext) {
    let r = mount(cx);
    reserve_running(&r, cx);
    click(&r, cx, "device-review-apps");
    *r.ios.apps.lock().unwrap() = Err(DeviceError::Failed("listapps: exit 1".into()));
    reload(&r, cx);
    assert_eq!(r.ios.count("apps"), 2);
    assert_eq!(
        both(&r, cx, "device-review-error"),
        [Some("The tool reported an error: listapps: exit 1".into()), Some("L’outil a signalé une erreur : listapps: exit 1".into())]
    );
    assert!(!present(&r, cx, "device-review-app-list"), "l'étape de refus ne montre pas de liste");
    assert!(!present(&r, cx, "device-review-apps-reload"));
    click(&r, cx, "device-review-back");
    assert_eq!(both(&r, cx, "device-review-app-0"), [Some("Shop 2.3 · com.example.shop".into()), Some("Shop 2.3 · com.example.shop".into())], "la liste précédente est gardée");
    assert_eq!(gestures(&r, cx), ["device-review-apps-reload", "device-review-release"]);
    // Même règle pour une liste précédente vide : elle revient vide, pas le bouton de lecture.
    *r.ios.apps.lock().unwrap() = Ok(Vec::new());
    reload(&r, cx);
    *r.ios.apps.lock().unwrap() = Err(DeviceError::Failed("listapps: exit 1".into()));
    reload(&r, cx);
    assert!(present(&r, cx, "device-review-error"));
    click(&r, cx, "device-review-back");
    assert!(present(&r, cx, "device-review-apps-empty"));
    assert!(!present(&r, cx, "device-review-apps"));
    assert_eq!(r.ios.count("apps"), 4);
}

/// (d) jamais lu : pas de « Relire », seulement le bouton de lecture de `main`.
#[gpui_kit::test]
fn e01_jamais_lu_pas_de_relire(cx: &mut TestAppContext) {
    let r = mount(cx);
    reserve_running(&r, cx);
    assert_eq!(both(&r, cx, "device-review-apps-reload"), [None, None]);
    assert_eq!(gestures(&r, cx), ["device-review-apps", "device-review-release"]);
    // Ni après un échec de la première lecture.
    *r.ios.apps.lock().unwrap() = Err(DeviceError::Failed("listapps: exit 1".into()));
    click(&r, cx, "device-review-apps");
    click(&r, cx, "device-review-back");
    assert_eq!(gestures(&r, cx), ["device-review-apps", "device-review-release"]);
}

/// (e) pendant la lecture : le geste disparaît, l'état de lecture est montré, et un second
/// déclenchement (double clic, ou nouvel appel) ne lance pas de seconde lecture.
#[gpui_kit::test]
fn e01_pendant_la_relecture_pas_de_double_declenchement(cx: &mut TestAppContext) {
    let r = mount(cx);
    reserve_running(&r, cx);
    click(&r, cx, "device-review-apps");
    assert_eq!(r.ios.count("apps"), 1);
    cx.update_window(r.window, |_, w, cx| w.double_click("device-review-apps-reload", cx)).unwrap();
    assert_eq!(both(&r, cx, "device-review-working"), [Some("Reading the apps on the device…".into()), Some("Lecture des applications de l’appareil…".into())]);
    assert!(!present(&r, cx, "device-review-apps-reload") && !present(&r, cx, "device-review-release"));
    r.view.update(cx, |v, cx| v.load_apps(cx));
    cx.run_until_parked();
    assert_eq!(r.ios.count("apps"), 2, "une seule relecture");
    assert!(present(&r, cx, "device-review-apps-reload"));
}

/// (f) nom accessible du geste, distinct du bouton de lecture initial ; aucun identifiant dupliqué.
#[gpui_kit::test]
fn e01_nom_accessible_distinct_et_identifiants_uniques(cx: &mut TestAppContext) {
    let r = mount(cx);
    reserve_running(&r, cx);
    *r.ios.apps.lock().unwrap() = Ok(vec![shop(), AppInfo { id: AppId::new("com.example.notes"), name: "Notes".into(), version: None }]);
    click(&r, cx, "device-review-apps");
    cx.update_window(r.window, |_, w, cx| {
        for (language, text, initial) in [
            (Language::English, "Reload apps", "Show the apps on this device"),
            (Language::French, "Relire les applications", "Voir les applications de cet appareil"),
        ] {
            with_language(language, || {
                w.render_frame(cx);
                let button = w.find("device-review-apps-reload");
                assert_eq!(button.role(), Some(gpui_kit::Role::Button));
                assert_eq!(button.label(), Some(text));
                assert_ne!(button.label(), Some(initial));
                assert!(button.visible());
                for id in ["device-review-apps-reload", "device-review-release", "device-review-app-list", "device-review-app-0", "device-review-app-1", "device-review-target"] {
                    assert_eq!(w.find_all(id).len(), 1, "{id} unique");
                }
                assert!(w.find_all("device-review-apps").is_empty());
            });
        }
    })
    .unwrap();
}

/// E02 (US57), parcours de la revue RU57E-R01 : la liste est lue sur l'iPad allumé ; l'appareil
/// redémarre hors d'Inser (`Booting`, puis `Unknown` au second passage) ; « Relire l'état »
/// (U57-F01, à la place du détour « Libérer » puis « Annuler », qui ne relit plus rien) relit la
/// réservation. La liste reste affichée, mais « Relire » n'est pas proposé tant que l'appareil
/// n'est pas en marche (le modèle ne lirait pas). Quand il l'est de nouveau et que la
/// réservation est relue, le geste revient et relit.
fn e02_relire_seulement_en_marche(power: Power, cx: &mut TestAppContext) {
    let r = mount(cx);
    reserve_running(&r, cx);
    click(&r, cx, "device-review-apps");
    assert!(present(&r, cx, "device-review-app-0"));
    assert_eq!(gestures(&r, cx), ["device-review-apps-reload", "device-review-release"]);
    // Redémarrage hors d'Inser.
    r.ios.with(&DeviceId::new("SIM-2"), |d| d.power = power).unwrap();
    click(&r, cx, "device-review-refresh-state");
    assert_eq!(label(&r, cx, "device-review-target").as_deref(), Some(format!("iPad Air · iOS 18.1 · {} · Reserved by this session", power.label()).as_str()));
    assert_eq!(both(&r, cx, "device-review-app-0"), [Some("Shop 2.3 · com.example.shop".into()), Some("Shop 2.3 · com.example.shop".into())], "la liste reste affichée");
    assert_eq!(both(&r, cx, "device-review-apps-reload"), [None, None], "pas de geste inopérant");
    assert_eq!(gestures(&r, cx), ["device-review-release"]);
    assert_eq!(r.ios.count("apps"), 1);
    // L'appareil a fini de démarrer ; la réservation est relue par le même chemin.
    r.ios.with(&DeviceId::new("SIM-2"), |d| {
        d.power = Power::Running;
        d.marker += 1;
    })
    .unwrap();
    click(&r, cx, "device-review-refresh-state");
    assert_eq!(gestures(&r, cx), ["device-review-apps-reload", "device-review-release"]);
    *r.ios.apps.lock().unwrap() = Ok(Vec::new());
    reload(&r, cx);
    assert_eq!(r.ios.count("apps"), 2, "le geste revenu relit");
    assert!(present(&r, cx, "device-review-apps-empty") && !present(&r, cx, "device-review-app-0"));
}

#[gpui_kit::test]
fn e02_relire_absent_pendant_le_demarrage(cx: &mut TestAppContext) {
    e02_relire_seulement_en_marche(Power::Booting, cx);
}

#[gpui_kit::test]
fn e02_relire_absent_en_etat_inconnu(cx: &mut TestAppContext) {
    e02_relire_seulement_en_marche(Power::Unknown, cx);
}
