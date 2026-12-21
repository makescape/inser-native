//! US26 (T128) : le parcours sur le vrai service de réservation et une doublure PRIVÉE
//! d'adaptateur (appareils synthétiques, aucun outil exécuté), journal dans un dossier
//! temporaire neuf. Changement de session, reconnexion, réponses tardives, preuve qualifiée.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use futures::executor::block_on;
use inser_core::backend::devices::{
    AppId, AppInfo, DeviceAdapter, DeviceBench, DeviceError, DeviceFuture, DeviceId, DeviceKind, Ledger, Operation, Orientation, Pace, Platform, Power, StopOutcome,
    ToolState, ToolStatus, VirtualDevice, RESERVATION_TTL, STOP_BUDGET,
};
use inser_core::backend::window_capture::{CapturedFrame, UserGesture, WindowToken};
use inser_core::i18n::{with_language, Language};

use super::*;

struct Fake {
    id: &'static str,
    os: &'static str,
    power: Power,
    marker: u64,
    screen: (u32, u32),
}

/// Doublure privée d'une plateforme : appareils synthétiques, compteurs d'effets.
struct Double {
    platform: Platform,
    tool: Mutex<ToolState>,
    devices: Mutex<Vec<Fake>>,
    counts: Mutex<HashMap<&'static str, usize>>,
    /// L'état laissé par la prochaine commande d'arrêt (par défaut : éteint).
    stop_leaves: Mutex<Option<Power>>,
}

impl Double {
    fn new(platform: Platform, devices: Vec<Fake>) -> Arc<Self> {
        Arc::new(Self { platform, tool: Mutex::new(ToolState::Available), devices: Mutex::new(devices), counts: Mutex::default(), stop_leaves: Mutex::default() })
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
        let mut devices = self.devices.lock().unwrap();
        devices.iter_mut().find(|d| d.id == id.as_str()).map(f).ok_or(DeviceError::NotFound)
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
        vec![ToolStatus { platform: self.platform, tool: "outil".into(), state: *self.tool.lock().unwrap(), purpose: "" }]
    }
    fn missing_for(&self, _: Operation) -> Option<DeviceError> {
        (*self.tool.lock().unwrap() != ToolState::Available).then(|| DeviceError::ToolMissing { platform: self.platform, tool: "outil".into() })
    }
    fn list(&self) -> DeviceFuture<Vec<VirtualDevice>> {
        self.bump("list");
        let kind = if self.platform == Platform::Ios { DeviceKind::Simulator } else { DeviceKind::Emulator };
        let devices = self.devices.lock().unwrap();
        ready(Ok(devices
            .iter()
            .map(|d| VirtualDevice {
                platform: self.platform,
                id: DeviceId::new(d.id),
                name: format!("Appareil {}", d.id),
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
        ready(Ok(vec![shop()]))
    }
    fn app_info(&self, _: &DeviceId, app: &AppId) -> DeviceFuture<Option<AppInfo>> {
        self.bump("app_info");
        ready(Ok((app == &shop().id).then(shop)))
    }
    fn launch(&self, _: &DeviceId, _: &AppId) -> DeviceFuture<()> {
        self.bump("launch");
        ready(Ok(()))
    }
    fn screenshot(&self, id: &DeviceId) -> DeviceFuture<CapturedFrame> {
        self.bump("capture");
        ready(self.with(id, |d| d.screen).and_then(|(w, h)| CapturedFrame::new(WindowToken::from_raw(0), w, h, 1.0, [40, 80, 160, 255].repeat((w * h) as usize)).map_err(DeviceError::Capture)))
    }
    fn shutdown(&self, id: &DeviceId) -> DeviceFuture<()> {
        self.bump("shutdown");
        let leaves = self.stop_leaves.lock().unwrap().take().unwrap_or(Power::Off);
        ready(self.with(id, |d| d.power = leaves))
    }
}

/// Temps monotone factice : chaque pause l'avance sans attendre.
#[derive(Default)]
struct Instant0(Mutex<std::time::Duration>);

impl Pace for Instant0 {
    fn now(&self) -> std::time::Duration {
        *self.0.lock().unwrap()
    }
    fn sleep(&self, duration: std::time::Duration) {
        *self.0.lock().unwrap() += duration;
    }
}

struct Rig {
    bench: DeviceBench,
    ios: Arc<Double>,
    android: Arc<Double>,
    clock: Arc<AtomicU64>,
    _dir: tempfile::TempDir,
}

fn rig() -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let ios = Double::new(Platform::Ios, vec![Fake { id: "SIM-1", os: "17.5", power: Power::Off, marker: 0, screen: (6, 12) }, Fake { id: "SIM-2", os: "18.1", power: Power::Running, marker: 7, screen: (6, 12) }]);
    let android = Double::new(Platform::Android, vec![Fake { id: "Pixel_8", os: "14", power: Power::Off, marker: 0, screen: (16, 9) }]);
    let clock = Arc::new(AtomicU64::new(2_000_000));
    let c = clock.clone();
    let bench = DeviceBench::new("mac-a", vec![ios.clone() as Arc<dyn DeviceAdapter>, android.clone()], Ledger::open(dir.path()), Arc::new(move || c.load(Ordering::SeqCst)));
    Rig { bench, ios, android, clock, _dir: dir }
}

fn dest(task: &str) -> Destination {
    Destination { host: "local".into(), profile: "kernel".into(), task: task.into(), draft_version: 0 }
}

fn holder(task: &str) -> Holder {
    Holder::new("kernel", task)
}

/// Liste, réserve, démarre, ouvre Shop puis capture : le parcours d'un clic à l'autre.
fn to_preview(r: &Rig, flow: &mut DeviceFlow, platform: Platform, device: &str, task: &str) {
    let g = UserGesture::explicit();
    let t = flow.begin_list().unwrap();
    flow.listed(t, block_on(r.bench.list(&g)));
    assert_eq!(flow.step(), &Step::Choose);
    let t = flow.begin_reserve(platform, DeviceId::new(device)).unwrap();
    flow.reserved(t, block_on(r.bench.reserve(flow.holder(), platform, &DeviceId::new(device))));
    assert_eq!(flow.step(), &Step::Reserved);
    if let Some((t, lease)) = flow.begin_boot() {
        flow.booted(t, block_on(r.bench.boot(&lease, &g)));
    }
    let (t, lease) = flow.begin_apps().unwrap();
    flow.apps_loaded(t, block_on(r.bench.apps(&lease)));
    assert!(flow.choose_app(&shop().id));
    assert!(matches!(flow.step(), Step::ConfirmOpen(app) if app.id == shop().id));
    let (t, lease, consent) = flow.confirm_open().unwrap();
    flow.opened(t, block_on(r.bench.open(&lease, consent)));
    assert_eq!(flow.step(), &Step::Ready);
    let (t, lease) = flow.begin_capture(dest(task)).unwrap();
    flow.captured(t, block_on(r.bench.capture(&lease, &g)));
    assert_eq!(flow.step(), &Step::Preview);
}

fn b64(text: &str) -> Vec<u8> {
    let alphabet = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::new();
    let (mut acc, mut bits) = (0u32, 0);
    for c in text.bytes().filter(|c| *c != b'=') {
        acc = (acc << 6) | alphabet.iter().position(|a| *a == c).unwrap() as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    out
}

fn png_of(file: &DraftFile) -> Vec<u8> {
    b64(file.content.strip_prefix("data:image/png;base64,").expect("PNG"))
}

#[test]
fn us26_ios_et_android_preuves_qualifiees_distinctes_et_retirables() {
    let r = rig();
    let mut flow = DeviceFlow::new(holder("t1"));
    to_preview(&r, &mut flow, Platform::Ios, "SIM-1", "t1");
    let proof = flow.attach(&dest("t1"), &[]).unwrap();
    assert_eq!(proof.file.name, "ios-17.5-com.example.shop-2.3-portrait.png");
    assert!(flow.shot().is_none(), "l'original est lâché à l'ajout");
    let provenance = read_provenance(&png_of(&proof.file)).expect("provenance dans le PNG");
    assert_eq!((provenance.platform, provenance.os_version.as_str(), provenance.orientation), (Platform::Ios, "17.5", Orientation::Portrait));
    assert_eq!((provenance.device_id.as_str(), provenance.session.as_str(), provenance.app_version.as_deref()), ("SIM-1", "t1", Some("2.3")));
    assert_eq!(flow.step(), &Step::Attached);
    // Retirer : seule la pièce exacte, du seul brouillon visé.
    let (target, file) = flow.removal().unwrap();
    assert_eq!(target, dest("t1"));
    let other = draft_file("notes.txt", b"x");
    let mut files = vec![other.clone(), file.clone()];
    assert!(remove_exact(&mut files, &file));
    assert!(!remove_exact(&mut files, &file), "deux retraits, un seul effet");
    assert_eq!(files, vec![other]);
    flow.removed();
    assert_eq!(flow.step(), &Step::Ready);

    let mut android = DeviceFlow::new(holder("t1"));
    to_preview(&r, &mut android, Platform::Android, "Pixel_8", "t1");
    let proof = android.attach(&dest("t1"), &[]).unwrap();
    assert_eq!(proof.file.name, "android-14-com.example.shop-2.3-landscape.png");
    let p = read_provenance(&png_of(&proof.file)).unwrap();
    assert_eq!((p.platform, p.orientation, p.width, p.height), (Platform::Android, Orientation::Landscape, 16, 9));
    assert_eq!((r.ios.count("capture"), r.android.count("capture"), r.ios.count("launch")), (1, 1, 1));
}

#[test]
fn us26_changement_de_session_et_reconnexion_relisent_la_reservation() {
    let r = rig();
    let g = UserGesture::explicit();
    let mut a = DeviceFlow::new(holder("task-a"));
    to_preview(&r, &mut a, Platform::Ios, "SIM-1", "task-a");
    // Une capture est demandée, puis l'utilisateur change de session : la réponse tardive est ignorée.
    a.discard_shot();
    let (late, lease) = a.begin_capture(dest("task-a")).unwrap();
    a.mark_stale();
    a.captured(late, block_on(r.bench.capture(&lease, &g)));
    assert_eq!(a.step(), &Step::Ready, "réponse d'une demande remplacée ignorée");
    // L'autre session voit la cible occupée et ne peut pas la prendre.
    let mut b = DeviceFlow::new(holder("task-b"));
    let t = b.begin_reserve(Platform::Ios, DeviceId::new("SIM-1")).unwrap();
    b.reserved(t, block_on(r.bench.reserve(b.holder(), Platform::Ios, &DeviceId::new("SIM-1"))));
    assert!(matches!(b.step(), Step::Refused(DeviceError::HeldByOther { .. })));
    assert!(b.begin_take_over().is_none(), "aucune prise de contrôle sans expiration relue");
    // Connexion perdue au-delà de l'échéance, puis retour de la session A.
    r.clock.fetch_add(RESERVATION_TTL + 60, Ordering::SeqCst);
    let t = a.begin_resume().unwrap();
    a.resumed(t, block_on(r.bench.resume(a.holder())));
    assert_eq!(a.step(), &Step::Ready);
    assert_eq!(a.reservation().unwrap().hold.origin, inser_core::backend::devices::StartOrigin::ThisSession);
    // Libération : confirmée, elle rend seulement la réservation ; l'appareil démarré par A
    // n'est pas arrêté.
    assert!(a.begin_release());
    let (t, lease) = a.confirm_release().unwrap();
    a.released(t, r.bench.release(&lease));
    assert_eq!(a.step(), &Step::Released(Released));
    assert!(a.reservation().is_none());
    assert_eq!(r.ios.count("shutdown"), 0);
    // B réserve maintenant normalement.
    b.dismiss_refusal();
    let t = b.begin_reserve(Platform::Ios, DeviceId::new("SIM-1")).unwrap();
    b.reserved(t, block_on(r.bench.reserve(b.holder(), Platform::Ios, &DeviceId::new("SIM-1"))));
    assert_eq!(b.step(), &Step::Reserved);
}

#[test]
fn us26_reprise_expiree_puis_perte_pour_l_ancienne_session() {
    let r = rig();
    let g = UserGesture::explicit();
    let mut a = DeviceFlow::new(holder("task-a"));
    let t = a.begin_reserve(Platform::Android, DeviceId::new("Pixel_8")).unwrap();
    a.reserved(t, block_on(r.bench.reserve(a.holder(), Platform::Android, &DeviceId::new("Pixel_8"))));
    let (t, lease) = a.begin_boot().unwrap();
    a.booted(t, block_on(r.bench.boot(&lease, &g)));
    a.mark_stale();
    r.clock.fetch_add(RESERVATION_TTL + 1, Ordering::SeqCst);
    let mut b = DeviceFlow::new(holder("task-b"));
    let t = b.begin_reserve(Platform::Android, DeviceId::new("Pixel_8")).unwrap();
    b.reserved(t, block_on(r.bench.reserve(b.holder(), Platform::Android, &DeviceId::new("Pixel_8"))));
    let Step::Refused(error) = b.step().clone() else { panic!() };
    assert!(error.choices().iter().any(|c| matches!(c, inser_core::backend::devices::Choice::TakeOverExpired { .. })));
    let (t, platform, device, generation) = b.begin_take_over().unwrap();
    b.reserved(t, block_on(r.bench.take_over_expired(b.holder(), platform, &device, generation)));
    assert_eq!(b.step(), &Step::Reserved);
    // A revient : sa réservation a été reprise, il le voit et ne peut rien arrêter.
    let t = a.begin_resume().unwrap();
    a.resumed(t, block_on(r.bench.resume(a.holder())));
    assert_eq!(a.step(), &Step::Refused(DeviceError::Lost));
    assert!(a.lease().is_none());
    // B libère : l'appareil démarré par A reste allumé.
    assert!(b.begin_release());
    let (t, lease) = b.confirm_release().unwrap();
    b.released(t, r.bench.release(&lease));
    assert_eq!(b.step(), &Step::Released(Released));
    assert_eq!(r.android.count("shutdown"), 0);
}

#[test]
fn us26_destination_changee_et_simulateur_de_l_utilisateur_conserve() {
    let r = rig();
    let mut flow = DeviceFlow::new(holder("t1"));
    to_preview(&r, &mut flow, Platform::Ios, "SIM-2", "t1");
    assert_eq!(r.ios.count("boot"), 0, "déjà allumé : rien n'est démarré");
    flow.destination_changed(&dest("t2"));
    assert!(flow.needs_confirmation());
    assert!(matches!(flow.attach(&dest("t2"), &[]), Err(AttachRefusal::DestinationChanged)));
    assert!(matches!(flow.attach(&dest("t1"), &[]), Err(AttachRefusal::DestinationChanged)), "à reconfirmer même en revenant");
    // Limites du compositeur : refus expliqué, la capture reste.
    flow.confirm_destination(dest("t2"));
    assert!(matches!(flow.attach(&dest("t2"), &[u64::MAX / 2]), Err(AttachRefusal::Limit(_))));
    assert_eq!(flow.step(), &Step::Preview);
    let proof = flow.attach(&dest("t2"), &[]).unwrap();
    assert_eq!(proof.destination.task, "t2");
    assert!(flow.begin_release());
    assert_eq!(flow.step(), &Step::ConfirmRelease);
    let (t, lease) = flow.confirm_release().unwrap();
    flow.released(t, r.bench.release(&lease));
    assert_eq!((r.ios.count("shutdown"), r.ios.devices.lock().unwrap()[1].power), (0, Power::Running));
}

#[test]
fn us26_outils_absents_motif_choix_et_libelles() {
    let r = rig();
    *r.ios.tool.lock().unwrap() = ToolState::Missing;
    let mut flow = DeviceFlow::new(holder("t1"));
    let t = flow.begin_list().unwrap();
    assert!(flow.begin_list().is_none(), "une seule demande à la fois");
    flow.listed(t, block_on(r.bench.list(&UserGesture::explicit())));
    assert_eq!(flow.listing().refusals.len(), 1);
    assert!(flow.listing().devices.iter().all(|d| d.device.platform == Platform::Android));
    let t = flow.begin_reserve(Platform::Ios, DeviceId::new("SIM-1")).unwrap();
    flow.reserved(t, block_on(r.bench.reserve(flow.holder(), Platform::Ios, &DeviceId::new("SIM-1"))));
    let Step::Refused(error) = flow.step().clone() else { panic!() };
    assert!(error.message().contains("Nothing was installed"));
    assert!(!error.choices().is_empty());
    flow.dismiss_refusal();
    assert_eq!(flow.step(), &Step::Choose);
    assert_eq!(availability_label(Availability::HeldByOther), "Used by another session");
    with_language(Language::French, || {
        assert_eq!(availability_label(Availability::Free), "Libre");
        assert_eq!(Work::Capturing.label(), "Capture de l’appareil réservé…");
    });
    // U57-G01 : une réservation expirée d'une autre session se demande depuis la liste (reprise
    // explicite ensuite, liée à sa génération).
    assert!(can_reserve(Availability::Mine) && can_reserve(Availability::ExpiredOther) && !can_reserve(Availability::Uncertain) && !can_reserve(Availability::HeldByOther));
}

/// D3 (US57) : la liste lue, même vide, naît, survit et meurt aux mêmes endroits. Un seul
/// parcours, joué avec une liste d'une application puis avec une liste vide ; à chaque étape,
/// « une liste existe » vaut la même chose dans les deux cas.
fn apps_lifetime(read: Vec<AppInfo>) -> Vec<(&'static str, bool)> {
    let r = rig();
    let g = UserGesture::explicit();
    let mut flow = DeviceFlow::new(holder("t1"));
    let mut trace = Vec::new();
    let mut note = |step: &'static str, flow: &DeviceFlow| {
        assert_eq!(flow.apps().map(<[AppInfo]>::len), flow.apps().is_some().then_some(read.len()), "{step} : la liste lue n'est jamais altérée");
        trace.push((step, flow.apps().is_some()));
    };
    let reserve = |flow: &mut DeviceFlow| {
        let t = flow.begin_list().unwrap();
        flow.listed(t, block_on(r.bench.list(&g)));
        let t = flow.begin_reserve(Platform::Ios, DeviceId::new("SIM-2")).unwrap();
        flow.reserved(t, block_on(r.bench.reserve(flow.holder(), Platform::Ios, &DeviceId::new("SIM-2"))));
        assert_eq!(flow.step(), &Step::Reserved);
    };
    reserve(&mut flow);
    note("réservé, jamais lu", &flow);
    let (t, _) = flow.begin_apps().unwrap();
    flow.apps_loaded(t, Ok(read.clone()));
    assert_eq!(flow.step(), &Step::Reserved);
    note("lu", &flow);
    // Une relecture en échec garde la liste précédente, comme sur `main`.
    let (t, _) = flow.begin_apps().unwrap();
    flow.apps_loaded(t, Err(DeviceError::Failed("boom".into())));
    note("relecture en échec", &flow);
    flow.dismiss_refusal();
    note("refus fermé", &flow);
    // Interruption (connexion perdue ou changement de session) puis reprise.
    flow.mark_stale();
    note("interrompu", &flow);
    let t = flow.begin_resume().unwrap();
    flow.resumed(t, block_on(r.bench.resume(flow.holder())));
    assert_eq!(flow.step(), &Step::Reserved);
    note("repris", &flow);
    // Réservation perdue (libérée ailleurs) : relue au retour, elle emporte la liste.
    let lease = flow.lease().unwrap();
    r.bench.release(&lease).unwrap();
    flow.mark_stale();
    let t = flow.begin_resume().unwrap();
    flow.resumed(t, block_on(r.bench.resume(flow.holder())));
    assert_eq!(flow.step(), &Step::Refused(DeviceError::Lost));
    note("réservation perdue", &flow);
    flow.dismiss_refusal();
    // Changement d'appareil : libérer puis réserver ailleurs ; rien n'est relu sans geste.
    let t = flow.begin_reserve(Platform::Ios, DeviceId::new("SIM-1")).unwrap();
    flow.reserved(t, block_on(r.bench.reserve(flow.holder(), Platform::Ios, &DeviceId::new("SIM-1"))));
    note("autre appareil réservé", &flow);
    assert!(flow.begin_release());
    let (t, lease) = flow.confirm_release().unwrap();
    flow.released(t, r.bench.release(&lease));
    assert!(matches!(flow.step(), Step::Released(_)));
    note("libéré", &flow);
    trace
}

#[test]
fn d3_liste_vide_meme_duree_de_vie_qu_une_liste() {
    let expected = vec![
        ("réservé, jamais lu", false),
        ("lu", true),
        ("relecture en échec", true),
        ("refus fermé", true),
        ("interrompu", true),
        ("repris", true),
        ("réservation perdue", false),
        ("autre appareil réservé", false),
        ("libéré", false),
    ];
    assert_eq!(apps_lifetime(vec![shop()]), expected, "liste d'une application");
    assert_eq!(apps_lifetime(Vec::new()), expected, "liste vide");
}

#[test]
fn d3_lecture_vide_distincte_de_jamais_lu_et_echec_sans_liste() {
    let r = rig();
    let g = UserGesture::explicit();
    let mut flow = DeviceFlow::new(holder("t1"));
    assert_eq!(flow.apps(), None, "jamais lu");
    let t = flow.begin_list().unwrap();
    flow.listed(t, block_on(r.bench.list(&g)));
    let t = flow.begin_reserve(Platform::Ios, DeviceId::new("SIM-2")).unwrap();
    flow.reserved(t, block_on(r.bench.reserve(flow.holder(), Platform::Ios, &DeviceId::new("SIM-2"))));
    // Une lecture en échec ne crée pas de liste vide.
    let (t, _) = flow.begin_apps().unwrap();
    flow.apps_loaded(t, Err(DeviceError::Failed("boom".into())));
    assert_eq!(flow.step(), &Step::Refused(DeviceError::Failed("boom".into())));
    assert_eq!(flow.apps(), None);
    flow.dismiss_refusal();
    let (t, _) = flow.begin_apps().unwrap();
    flow.apps_loaded(t, Ok(Vec::new()));
    assert_eq!(flow.apps(), Some(&[][..]), "lu, vide");
    assert!(!flow.choose_app(&shop().id), "rien à choisir dans une liste vide");
    assert_eq!(flow.step(), &Step::Reserved);
}

/// U57-F01 : « Libérer » demande une confirmation sans rien demander au service, puis rend
/// seulement la réservation : zéro appel d'outil de l'ouverture du dialogue à la fin, même outil
/// absent ; « Annuler » revient à l'étape de la réservation, inchangée.
#[test]
fn u57f01_liberer_dialogue_local_puis_zero_appel_d_outil() {
    let r = rig();
    let g = UserGesture::explicit();
    let mut flow = DeviceFlow::new(holder("t1"));
    let t = flow.begin_reserve(Platform::Ios, DeviceId::new("SIM-1")).unwrap();
    flow.reserved(t, block_on(r.bench.reserve(flow.holder(), Platform::Ios, &DeviceId::new("SIM-1"))));
    let (t, lease) = flow.begin_boot().unwrap();
    flow.booted(t, block_on(r.bench.boot(&lease, &g)));
    let before = r.ios.calls();
    assert!(flow.begin_release());
    assert_eq!(flow.step(), &Step::ConfirmRelease);
    assert!(!flow.is_working(), "le dialogue n'attend aucune réponse");
    assert!(!flow.begin_release(), "déjà en confirmation");
    flow.cancel_release();
    assert_eq!(flow.step(), &Step::Reserved);
    assert_eq!(flow.reservation().unwrap().power, Power::Running);
    *r.ios.tool.lock().unwrap() = ToolState::Missing;
    assert!(flow.begin_release());
    let (t, lease) = flow.confirm_release().unwrap();
    assert!(flow.confirm_release().is_none(), "une seule libération à la fois");
    assert_eq!(flow.step(), &Step::Working(Work::Releasing));
    flow.released(t, r.bench.release(&lease));
    assert_eq!(flow.step(), &Step::Released(Released));
    assert_eq!(r.ios.calls(), before, "aucun appel d'outil, outil absent compris");
    assert_eq!((r.ios.count("shutdown"), r.ios.devices.lock().unwrap()[0].power), (0, Power::Running));
    // Sans réservation, rien à libérer.
    flow.dismiss_refusal();
    assert!(!flow.begin_release() && flow.begin_refresh().is_none());
}

/// U57-F01 : libération refusée (bail repris par une autre session) : le motif, la réservation
/// abandonnée localement ; réponse tardive d'une libération remplacée ignorée.
#[test]
fn u57f01_liberation_refusee_ou_tardive() {
    let r = rig();
    let mut a = DeviceFlow::new(holder("task-a"));
    let t = a.begin_reserve(Platform::Ios, DeviceId::new("SIM-1")).unwrap();
    a.reserved(t, block_on(r.bench.reserve(a.holder(), Platform::Ios, &DeviceId::new("SIM-1"))));
    r.clock.fetch_add(RESERVATION_TTL + 1, Ordering::SeqCst);
    let bob = holder("task-b");
    let Err(DeviceError::ExpiredHeldByOther { generation }) = block_on(r.bench.reserve(&bob, Platform::Ios, &DeviceId::new("SIM-1"))) else { panic!() };
    block_on(r.bench.take_over_expired(&bob, Platform::Ios, &DeviceId::new("SIM-1"), generation)).unwrap();
    assert!(a.begin_release());
    let (t, lease) = a.confirm_release().unwrap();
    a.released(t, r.bench.release(&lease));
    assert_eq!(a.step(), &Step::Refused(DeviceError::Lost));
    assert!(a.lease().is_none());
    // Une libération partie, puis la session quittée : la réponse arrive trop tard et ne
    // touche plus le parcours ; le journal, lui, est déjà cohérent.
    let mut c = DeviceFlow::new(holder("task-c"));
    let t = c.begin_reserve(Platform::Android, DeviceId::new("Pixel_8")).unwrap();
    c.reserved(t, block_on(r.bench.reserve(c.holder(), Platform::Android, &DeviceId::new("Pixel_8"))));
    assert!(c.begin_release());
    let (late, lease) = c.confirm_release().unwrap();
    c.mark_stale();
    c.released(late, r.bench.release(&lease));
    assert_eq!(c.step(), &Step::Reserved, "réponse d'une demande remplacée ignorée");
    let t = c.begin_resume().unwrap();
    c.resumed(t, block_on(r.bench.resume(c.holder())));
    assert_eq!(c.step(), &Step::Refused(DeviceError::Lost), "relue : la réservation n'est plus là");
    assert!(block_on(r.bench.reserve(&bob, Platform::Android, &DeviceId::new("Pixel_8"))).is_ok());
}

/// U57-F01 : « Relire l'état » remplace le détour « Libérer » puis « Annuler » : un démarrage
/// encore en cours devient « allumé », et les gestes suivent. Ni démarrage ni arrêt, une seule
/// demande à la fois, depuis la réservation (Reserved, Ready, Attached) seulement.
#[test]
fn u57f01_relire_l_etat_suit_le_demarrage() {
    let r = rig();
    let g = UserGesture::explicit();
    let mut flow = DeviceFlow::new(holder("t1"));
    let t = flow.begin_reserve(Platform::Ios, DeviceId::new("SIM-1")).unwrap();
    flow.reserved(t, block_on(r.bench.reserve(flow.holder(), Platform::Ios, &DeviceId::new("SIM-1"))));
    let (t, lease) = flow.begin_boot().unwrap();
    // Le démarrage rend la main alors que l'appareil démarre encore.
    flow.booted(t, block_on(r.bench.boot(&lease, &g)));
    r.ios.with(&DeviceId::new("SIM-1"), |d| d.power = Power::Booting).unwrap();
    let (t, lease) = flow.begin_refresh().unwrap();
    flow.refreshed(t, block_on(r.bench.refresh(&lease, &g)));
    assert_eq!((flow.step(), flow.reservation().unwrap().power), (&Step::Reserved, Power::Booting));
    assert!(flow.begin_apps().is_none(), "pas encore en marche");
    r.ios.with(&DeviceId::new("SIM-1"), |d| d.power = Power::Running).unwrap();
    let lists = r.ios.count("list");
    let (t, lease) = flow.begin_refresh().unwrap();
    assert!(flow.begin_refresh().is_none(), "ne part pas deux fois");
    assert_eq!(flow.step(), &Step::Working(Work::Refreshing));
    flow.refreshed(t, block_on(r.bench.refresh(&lease, &g)));
    assert_eq!(r.ios.count("list"), lists + 1, "un seul relevé");
    assert_eq!(flow.reservation().unwrap().power, Power::Running);
    assert!(flow.begin_apps().is_some(), "le geste suivant est ouvert");
    assert_eq!((r.ios.count("boot"), r.ios.count("shutdown")), (1, 0));
    // Depuis Ready et Attached aussi ; une pièce jointe garde son étape.
    let mut ready = DeviceFlow::new(holder("t2"));
    to_preview(&r, &mut ready, Platform::Android, "Pixel_8", "t2");
    assert!(ready.begin_refresh().is_none(), "pas depuis l'aperçu");
    ready.attach(&dest("t2"), &[]).unwrap();
    let (t, lease) = ready.begin_refresh().unwrap();
    ready.refreshed(t, block_on(r.bench.refresh(&lease, &g)));
    assert_eq!(ready.step(), &Step::Attached);
    ready.removed();
    let (t, lease) = ready.begin_refresh().unwrap();
    ready.refreshed(t, block_on(r.bench.refresh(&lease, &g)));
    assert_eq!(ready.step(), &Step::Ready);
    // Éteint hors d'Inser : relu, l'étape revient à la réservation (Démarrer).
    r.android.with(&DeviceId::new("Pixel_8"), |d| d.power = Power::Off).unwrap();
    let (t, lease) = ready.begin_refresh().unwrap();
    ready.refreshed(t, block_on(r.bench.refresh(&lease, &g)));
    assert_eq!((ready.step(), ready.reservation().unwrap().power), (&Step::Reserved, Power::Off), "l'étape qui offre « Démarrer »");
    // Réservation perdue : refus, réservation abandonnée.
    let lease = ready.lease().unwrap();
    r.bench.release(&lease).unwrap();
    let (t, lease) = ready.begin_refresh().unwrap();
    ready.refreshed(t, block_on(r.bench.refresh(&lease, &g)));
    assert_eq!(ready.step(), &Step::Refused(DeviceError::Lost));
    assert!(ready.lease().is_none());
    with_language(Language::French, || assert_eq!(Work::Refreshing.label(), "Relecture de l’état de l’appareil…"));
    assert_eq!(Work::Refreshing.label(), "Reading the device state again…");
}

/// Un service jumeau sur le même journal et les mêmes doublures, temps monotone factice.
fn twin(r: &Rig, pace: Arc<Instant0>) -> DeviceBench {
    let c = r.clock.clone();
    DeviceBench::new("mac-a", vec![r.ios.clone() as Arc<dyn DeviceAdapter>, r.android.clone()], Ledger::open(r._dir.path()), Arc::new(move || c.load(Ordering::SeqCst))).with_pace(pace)
}

/// Le clic de confirmation sur la question montrée maintenant : la réservation affichée est celle
/// du parcours.
fn confirm_shown(flow: &mut DeviceFlow) -> Result<(Ticket, inser_core::backend::devices::Lease, inser_core::backend::devices::StopConsent), DeviceError> {
    let shown = flow.reservation().cloned().expect("question sans réservation");
    flow.confirm_stop(&shown)
}

/// U57-G03 · constat 1 : l'accord est construit depuis la réservation montrée dans la question,
/// capturée à l'affichage. Parcours à relire (session quittée, connexion perdue) ou réservation
/// montrée différente de celle du parcours (session, appareil, UDID, nom, bail, génération) :
/// `StaleConsent`, rien n'est demandé, l'étape et la réservation ne changent pas.
#[test]
fn u57g03_accord_lie_a_la_reservation_montree() {
    let r = rig();
    let g = UserGesture::explicit();
    let mut flow = DeviceFlow::new(holder("t1"));
    reserved(&r, &mut flow, Platform::Ios, "SIM-2");
    assert!(flow.begin_stop());
    let shown = flow.reservation().unwrap().clone();
    // Une autre réservation montrée (autre session et appareil, ou même cible à un autre état).
    let mut other = DeviceFlow::new(holder("t2"));
    reserved(&r, &mut other, Platform::Ios, "SIM-1");
    let elsewhere = other.reservation().unwrap().clone();
    let variants: Vec<(&str, Reservation)> = vec![
        ("autre session et appareil", elsewhere),
        ("autre session", Reservation { hold: inser_core::backend::devices::Hold { holder: holder("t2"), ..shown.hold.clone() }, ..shown.clone() }),
        ("autre UDID", Reservation { device: DeviceId::new("SIM-9"), ..shown.clone() }),
        ("autre nom", Reservation { hold: inser_core::backend::devices::Hold { device_name: "iPad Air (2)".into(), ..shown.hold.clone() }, ..shown.clone() }),
        ("autre bail", Reservation { hold: inser_core::backend::devices::Hold { lease_id: shown.hold.lease_id + 7, ..shown.hold.clone() }, ..shown.clone() }),
        ("autre génération", Reservation { generation: shown.generation + 1, ..shown.clone() }),
    ];
    for (what, displayed) in &variants {
        assert_eq!(flow.confirm_stop(displayed).err(), Some(DeviceError::StaleConsent), "{what}");
        assert_eq!((flow.step(), flow.is_working(), flow.reservation()), (&Step::ConfirmStop, false, Some(&shown)), "{what} : rien n'a changé");
    }
    // Session quittée (ou connexion perdue) pendant la question : la même réservation ne suffit plus.
    flow.mark_stale();
    assert_eq!(flow.confirm_stop(&shown).err(), Some(DeviceError::StaleConsent), "à relire");
    assert_eq!((flow.step(), flow.is_working(), flow.is_stale()), (&Step::ConfirmStop, false, true));
    assert_eq!(r.ios.count("shutdown"), 0);
    // Relue : la question a disparu ; une nouvelle question, confirmée telle que montrée, éteint.
    let t = flow.begin_resume().unwrap();
    flow.resumed(t, block_on(r.bench.resume(flow.holder())));
    assert_eq!(flow.step(), &Step::Reserved);
    assert_eq!(flow.confirm_stop(&shown).err(), Some(DeviceError::StaleConsent), "plus de question");
    assert!(flow.begin_stop());
    let shown = flow.reservation().unwrap().clone();
    let (t, lease, consent) = flow.confirm_stop(&shown).unwrap();
    assert_eq!((lease, consent.generation(), consent.name()), (shown.lease(), shown.generation, shown.hold.device_name.as_str()));
    flow.stopped(t, block_on(r.bench.shutdown(&shown.lease(), consent, &g)));
    assert_eq!(flow.step(), &Step::Stopped(Box::new(StopOutcome::Released)));
    assert_eq!(r.ios.count("shutdown"), 1);
}

fn reserved(r: &Rig, flow: &mut DeviceFlow, platform: Platform, device: &str) {
    let t = flow.begin_reserve(platform, DeviceId::new(device)).unwrap();
    flow.reserved(t, block_on(r.bench.reserve(flow.holder(), platform, &DeviceId::new(device))));
    assert_eq!(flow.step(), &Step::Reserved);
}

/// U57-G01 : « Éteindre cet appareil » sur le simulateur lancé par l'utilisateur. Le dialogue ne
/// demande rien au service ; « Annuler » revient à la réservation ; confirmé, une seule commande,
/// `Off` constaté, réservation rendue. Pas offert sur un appareil éteint ou d'état inconnu.
#[test]
fn u57g01_eteindre_dialogue_local_puis_une_commande() {
    let r = rig();
    let g = UserGesture::explicit();
    let mut flow = DeviceFlow::new(holder("t1"));
    reserved(&r, &mut flow, Platform::Ios, "SIM-2");
    let before = r.ios.calls();
    assert!(flow.can_stop() && flow.begin_stop());
    assert_eq!((flow.step(), flow.is_working()), (&Step::ConfirmStop, false));
    assert!(!flow.begin_stop() && !flow.begin_release() && flow.begin_refresh().is_none(), "un seul dialogue");
    flow.cancel_stop();
    assert_eq!(flow.step(), &Step::Reserved);
    assert_eq!(r.ios.calls(), before, "le dialogue n'appelle aucun outil");
    assert!(flow.begin_stop());
    let shown = flow.reservation().unwrap().clone();
    let (t, lease, consent) = confirm_shown(&mut flow).unwrap();
    assert_eq!((lease.clone(), consent.generation()), (shown.lease(), shown.generation), "l'accord porte le bail et sa génération");
    assert!(confirm_shown(&mut flow).is_err(), "un seul arrêt à la fois");
    assert_eq!(flow.step(), &Step::Working(Work::Stopping));
    flow.stopped(t, block_on(r.bench.shutdown(&lease, consent, &g)));
    assert_eq!(flow.step(), &Step::Stopped(Box::new(StopOutcome::Released)));
    assert!(flow.reservation().is_none());
    assert_eq!((r.ios.count("shutdown"), r.ios.devices.lock().unwrap()[1].power), (1, Power::Off));
    flow.dismiss_refusal();
    assert_eq!(flow.step(), &Step::Idle);
    // Éteint, ou état inconnu : « Éteindre » n'est pas offert.
    let mut off = DeviceFlow::new(holder("t2"));
    reserved(&r, &mut off, Platform::Ios, "SIM-1");
    assert!(!off.can_stop() && !off.begin_stop());
    r.ios.with(&DeviceId::new("SIM-1"), |d| d.power = Power::Unknown).unwrap();
    let (t, lease) = off.begin_refresh().unwrap();
    off.refreshed(t, block_on(r.bench.refresh(&lease, &g)));
    assert!(!off.can_stop());
    r.ios.with(&DeviceId::new("SIM-1"), |d| d.power = Power::Booting).unwrap();
    let (t, lease) = off.begin_refresh().unwrap();
    off.refreshed(t, block_on(r.bench.refresh(&lease, &g)));
    assert!(off.can_stop(), "en démarrage : offert");
    assert_eq!(r.ios.count("shutdown"), 1);
    assert_eq!(Work::Stopping.label(), "Shutting the device down…");
    with_language(Language::French, || assert_eq!(Work::Stopping.label(), "Arrêt de l’appareil…"));
}

/// U57-G01 : code de fin nul sans extinction. « Arrêt non confirmé » : la réservation reste,
/// renouvelée ; « Relire l'état » et « Libérer » sont offerts depuis ce compte rendu ; aucune
/// seconde commande sans nouveau geste.
#[test]
fn u57g01_arret_non_confirme_relire_puis_liberer() {
    let r = rig();
    let g = UserGesture::explicit();
    let pace = Arc::new(Instant0::default());
    let bench = twin(&r, pace.clone());
    let mut flow = DeviceFlow::new(holder("t1"));
    reserved(&r, &mut flow, Platform::Ios, "SIM-2");
    let generation = flow.reservation().unwrap().generation;
    *r.ios.stop_leaves.lock().unwrap() = Some(Power::Running);
    assert!(flow.begin_stop());
    let (t, lease, consent) = confirm_shown(&mut flow).unwrap();
    flow.stopped(t, block_on(bench.shutdown(&lease, consent, &g)));
    let Step::Stopped(outcome) = flow.step().clone() else { panic!("{:?}", flow.step()) };
    assert!(matches!(*outcome, StopOutcome::Unconfirmed { .. }), "{outcome:?}");
    assert_eq!(pace.now(), STOP_BUDGET);
    assert_eq!(outcome.message(), "Shutdown not confirmed. The reservation is kept: refresh the state, or release it.");
    assert_eq!((flow.lease(), flow.reservation().unwrap().generation), (Some(lease.clone()), generation + 1), "gardée, renouvelée");
    assert!(!flow.can_stop(), "aucun nouvel arrêt depuis le compte rendu");
    let (t, lease) = flow.begin_refresh().unwrap();
    flow.refreshed(t, block_on(r.bench.refresh(&lease, &g)));
    assert_eq!((flow.step(), flow.reservation().unwrap().power), (&Step::Reserved, Power::Running));
    // Un nouveau geste confirmé serait possible ; ici, libérer.
    assert!(flow.can_stop());
    // U57-G02 : joué sur l'iPhone démarré par la session (l'émulateur Android n'est plus éteint).
    let mut again = DeviceFlow::new(holder("t3"));
    reserved(&r, &mut again, Platform::Ios, "SIM-1");
    let (t, lease) = again.begin_boot().unwrap();
    again.booted(t, block_on(r.bench.boot(&lease, &g)));
    *r.ios.stop_leaves.lock().unwrap() = Some(Power::Unknown);
    assert!(again.begin_stop());
    let (t, lease, consent) = confirm_shown(&mut again).unwrap();
    again.stopped(t, block_on(bench.shutdown(&lease, consent, &g)));
    assert!(matches!(again.step(), Step::Stopped(outcome) if matches!(**outcome, StopOutcome::Unconfirmed { .. })));
    assert!(again.begin_release(), "libérer depuis le compte rendu");
    let (t, lease) = again.confirm_release().unwrap();
    again.released(t, r.bench.release(&lease));
    assert_eq!(again.step(), &Step::Released(Released));
    assert_eq!((r.ios.count("shutdown"), r.android.count("shutdown")), (2, 0), "une commande par confirmation");
}

/// U57-G01 : la confirmation est périmée par un renouvellement fait ailleurs (même session,
/// autre instance) : refus sans commande, réservation gardée ; relue, une nouvelle décision
/// éteint. Une réponse d'arrêt arrivée après un changement de session est ignorée.
#[test]
fn u57g01_confirmation_perimee_puis_reponse_tardive() {
    let r = rig();
    let g = UserGesture::explicit();
    let mut flow = DeviceFlow::new(holder("t1"));
    reserved(&r, &mut flow, Platform::Ios, "SIM-2");
    assert!(flow.begin_stop());
    r.clock.fetch_add(8 * 60, Ordering::SeqCst);
    block_on(twin(&r, Arc::default()).refresh(&flow.lease().unwrap(), &g)).unwrap();
    let (t, lease, consent) = confirm_shown(&mut flow).unwrap();
    flow.stopped(t, block_on(r.bench.shutdown(&lease, consent, &g)));
    assert_eq!(flow.step(), &Step::Refused(DeviceError::StaleConsent));
    assert!(flow.reservation().is_some(), "gardée");
    assert_eq!(r.ios.count("shutdown"), 0);
    flow.dismiss_refusal();
    let (t, lease) = flow.begin_refresh().unwrap();
    flow.refreshed(t, block_on(r.bench.refresh(&lease, &g)));
    assert!(flow.begin_stop());
    let (late, lease, consent) = confirm_shown(&mut flow).unwrap();
    // La session est quittée pendant l'arrêt : la réponse ne touche plus le parcours.
    flow.mark_stale();
    flow.stopped(late, block_on(r.bench.shutdown(&lease, consent, &g)));
    assert_eq!(flow.step(), &Step::Reserved, "réponse d'une demande remplacée ignorée");
    let t = flow.begin_resume().unwrap();
    flow.resumed(t, block_on(r.bench.resume(flow.holder())));
    assert_eq!(flow.step(), &Step::Refused(DeviceError::Lost), "relue : la réservation a été rendue par l'arrêt");
    assert_eq!(r.ios.count("shutdown"), 1);
}

/// U57-G01 : une réservation expirée d'une autre session est cliquable dans la liste ; le
/// service la relit et la refuse avec sa génération, puis la reprise explicite la prend.
#[test]
fn u57g01_reservation_expiree_reprise_depuis_la_liste() {
    let r = rig();
    let g = UserGesture::explicit();
    let mut a = DeviceFlow::new(holder("task-a"));
    reserved(&r, &mut a, Platform::Ios, "SIM-1");
    r.clock.fetch_add(RESERVATION_TTL + 1, Ordering::SeqCst);
    let mut b = DeviceFlow::new(holder("task-b"));
    let t = b.begin_list().unwrap();
    b.listed(t, block_on(r.bench.list(&g)));
    let listed = b.listing().devices.iter().find(|l| l.device.id.as_str() == "SIM-1").unwrap();
    assert_eq!(listed.availability_for(b.holder()), Availability::ExpiredOther);
    assert!(can_reserve(listed.availability_for(b.holder())), "cliquable");
    let t = b.begin_reserve(Platform::Ios, DeviceId::new("SIM-1")).unwrap();
    b.reserved(t, block_on(r.bench.reserve(b.holder(), Platform::Ios, &DeviceId::new("SIM-1"))));
    let Step::Refused(error @ DeviceError::ExpiredHeldByOther { .. }) = b.step().clone() else { panic!("{:?}", b.step()) };
    assert!(error.choices().iter().any(|c| matches!(c, inser_core::backend::devices::Choice::TakeOverExpired { .. })), "geste explicite proposé");
    let (t, platform, device, generation) = b.begin_take_over().unwrap();
    b.reserved(t, block_on(r.bench.take_over_expired(b.holder(), platform, &device, generation)));
    assert_eq!((b.step(), b.reservation().unwrap().hold.holder.clone()), (&Step::Reserved, holder("task-b")));
}

/// U57-G02 · décision 1 : sur l'émulateur Android allumé, « Éteindre » n'est pas offert ; le
/// parcours signale qu'il s'éteint depuis sa propre fenêtre, « Relire l'état » et « Libérer »
/// restent offerts. Même forcée, la demande est refusée par le service sans aucun appel d'outil.
#[test]
fn u57g02_android_sans_eteindre_relire_ou_liberer() {
    let r = rig();
    let g = UserGesture::explicit();
    let mut flow = DeviceFlow::new(holder("t1"));
    reserved(&r, &mut flow, Platform::Android, "Pixel_8");
    assert!(!flow.can_stop() && !flow.shuts_down_elsewhere(), "éteint : rien à dire");
    let (t, lease) = flow.begin_boot().unwrap();
    flow.booted(t, block_on(r.bench.boot(&lease, &g)));
    assert_eq!(flow.reservation().unwrap().power, Power::Running);
    assert!(!flow.can_stop() && !flow.begin_stop() && confirm_shown(&mut flow).is_err(), "jamais offert");
    assert!(flow.shuts_down_elsewhere());
    // La demande forcée (accord construit à la main) : refus du service avant tout outil.
    let before = r.android.calls();
    let reservation = flow.reservation().unwrap().clone();
    let forced = block_on(r.bench.shutdown(&reservation.lease(), inser_core::backend::devices::StopConsent::confirmed(&reservation), &g));
    assert_eq!(forced, Err(DeviceError::ShutdownNotOffered(Platform::Android)));
    assert_eq!((r.android.calls(), r.android.count("shutdown")), (before, 0), "aucun appel");
    // Éteint depuis sa propre fenêtre : relire, puis libérer.
    r.android.with(&DeviceId::new("Pixel_8"), |d| d.power = Power::Off).unwrap();
    let (t, lease) = flow.begin_refresh().unwrap();
    flow.refreshed(t, block_on(r.bench.refresh(&lease, &g)));
    assert_eq!((flow.step(), flow.reservation().unwrap().power), (&Step::Reserved, Power::Off));
    assert!(!flow.shuts_down_elsewhere());
    assert!(flow.begin_release());
    let (t, lease) = flow.confirm_release().unwrap();
    flow.released(t, r.bench.release(&lease));
    assert_eq!(flow.step(), &Step::Released(Released));
    assert_eq!(r.android.count("shutdown"), 0);
    // Le simulateur iOS reste offert.
    let mut ios = DeviceFlow::new(holder("t2"));
    reserved(&r, &mut ios, Platform::Ios, "SIM-2");
    assert!(ios.can_stop() && !ios.shuts_down_elsewhere());
}

/// U57-G02 · décision 3 : la question nomme la cible par son nom, sa version et la fin de son
/// UDID ; deux simulateurs homonymes s'y distinguent. L'accord porte l'UDID et le nom montrés.
#[test]
fn u57g02_cible_nommee_et_accord_porte_le_nom() {
    let r = rig();
    let mut flow = DeviceFlow::new(holder("t1"));
    reserved(&r, &mut flow, Platform::Ios, "SIM-2");
    let shown = flow.reservation().unwrap().clone();
    assert!(flow.begin_stop());
    let (_, _, consent) = confirm_shown(&mut flow).unwrap();
    assert_eq!((consent.device(), consent.name()), (&shown.device, shown.hold.device_name.as_str()));
    let named = |id: &str, os: &str| {
        let mut r = shown.clone();
        r.device = DeviceId::new(id);
        r.hold.device_name = "iPhone 15".into();
        r.hold.os_version = os.into();
        stop_target(&r)
    };
    let first = named("0F1E2D3C-0000-4000-8000-0000000000A1", "17.5");
    let second = named("7B6A5948-1111-4222-8333-0000000000B2", "17.5");
    assert_eq!(first, "iPhone 15 (iOS 17.5, ID …0000A1)");
    assert_eq!(second, "iPhone 15 (iOS 17.5, ID …0000B2)");
    assert_eq!(named("SIM-2", ""), "iPhone 15 (ID SIM-2)", "identifiant court montré entier");
    with_language(Language::French, || assert_eq!(named("0F1E2D3C-0000-4000-8000-0000000000A1", "17.5"), "iPhone 15 (iOS 17.5, identifiant …0000A1)"));
}

/// UIF-A03 (recette RC57G, défaut 3) : dans la liste, deux appareils de même plateforme, même nom
/// et même version montrent la fin de leur identifiant ; un homonyme d'une autre version, ou
/// d'une autre plateforme, et un appareil seul ne changent pas.
#[test]
fn uifa03_homonymes_de_la_liste_distingues_par_la_fin_de_l_identifiant() {
    let device = |platform, id: &str, name: &str, os: &str| VirtualDevice {
        platform,
        id: DeviceId::new(id),
        name: name.into(),
        kind: if platform == Platform::Ios { DeviceKind::Simulator } else { DeviceKind::Emulator },
        os_version: os.into(),
        power: Power::Running,
        boot_marker: None,
    };
    let a = device(Platform::Ios, "0F1E2D3C-0000-4000-8000-0000000000A1", "Recette Jumeau", "27.2");
    let b = device(Platform::Ios, "7B6A5948-1111-4222-8333-0000000000B2", "Recette Jumeau", "27.2");
    let older = device(Platform::Ios, "SIM-3", "Recette Jumeau", "26.0");
    let android = device(Platform::Android, "Recette_Jumeau", "Recette Jumeau", "27.2");
    let alone = device(Platform::Ios, "SIM-4", "iPhone 15", "17.5");
    let all = [&a, &b, &older, &android, &alone];
    let label = |d: &VirtualDevice| list_label(d, Availability::Free, &all);
    assert_eq!(label(&a), "Recette Jumeau · iOS 27.2 · ID …0000A1 · Running · Free");
    assert_eq!(label(&b), "Recette Jumeau · iOS 27.2 · ID …0000B2 · Running · Free");
    assert_eq!(label(&older), "Recette Jumeau · iOS 26.0 · Running · Free");
    assert_eq!(label(&android), "Recette Jumeau · Android 27.2 · Running · Free");
    assert_eq!(label(&alone), "iPhone 15 · iOS 17.5 · Running · Free");
    // Seul dans la liste, l'homonyme d'hier ne montre plus rien de plus.
    assert_eq!(list_label(&a, Availability::Free, &[&a]), "Recette Jumeau · iOS 27.2 · Running · Free");
    with_language(Language::French, || assert_eq!(label(&a), "Recette Jumeau · iOS 27.2 · identifiant …0000A1 · Allumé · Libre"));
}

/// Revue RU57G-R05 : une ouverture qui revient sans application retenue (deux ouvertures
/// concurrentes), ou une capture qui n'en trouve pas, le dit ; « Retour » ramène à la liste des
/// applications, d'où en ouvrir une.
#[test]
fn u57g05_sans_application_retenue_retour_a_la_liste() {
    let r = rig();
    let mut flow = DeviceFlow::new(holder("t1"));
    let open = |flow: &mut DeviceFlow| {
        assert!(flow.choose_app(&shop().id), "{:?}", flow.step());
        flow.confirm_open().unwrap()
    };
    let g = UserGesture::explicit();
    reserved(&r, &mut flow, Platform::Ios, "SIM-2");
    let (t, lease) = flow.begin_apps().unwrap();
    flow.apps_loaded(t, block_on(r.bench.apps(&lease)));
    let (t, lease, consent) = open(&mut flow);
    let mut contested = block_on(r.bench.open(&lease, consent)).unwrap();
    let kept = contested.clone();
    contested.hold.app = None;
    flow.opened(t, Ok(contested));
    assert_eq!(flow.step(), &Step::Refused(DeviceError::NoApp));
    flow.dismiss_refusal();
    assert_eq!(flow.step(), &Step::Reserved);
    let (t, _, _) = open(&mut flow);
    flow.opened(t, Ok(kept));
    assert_eq!(flow.step(), &Step::Ready);
    let (t, _) = flow.begin_capture(dest("t1")).unwrap();
    flow.captured(t, Err(DeviceError::NoApp));
    flow.dismiss_refusal();
    assert_eq!(flow.step(), &Step::Reserved, "l'autre instance aussi");
    let (t, lease, consent) = open(&mut flow);
    flow.opened(t, block_on(r.bench.open(&lease, consent)));
    let (t, lease) = flow.begin_capture(dest("t1")).unwrap();
    flow.captured(t, block_on(r.bench.capture(&lease, &g)));
    assert_eq!(flow.step(), &Step::Preview);
}

/// Revue RUIF-R04 : application ouverte, appareil éteint hors d'Inser puis relu et redémarré. Plus
/// aucune application n'est dite ouverte : « Annuler » dans la question « Ouvrir » ramène à la
/// liste des applications, pas à un état « prêt » sans elle.
#[test]
fn uifa03_application_oubliee_quand_l_appareil_est_relu_eteint() {
    let r = rig();
    let g = UserGesture::explicit();
    let mut flow = DeviceFlow::new(holder("t1"));
    to_preview(&r, &mut flow, Platform::Ios, "SIM-2", "t1");
    flow.discard_shot();
    assert!(flow.app().is_some());
    r.ios.with(&DeviceId::new("SIM-2"), |d| d.power = Power::Off).unwrap();
    let (t, lease) = flow.begin_refresh().unwrap();
    flow.refreshed(t, block_on(r.bench.refresh(&lease, &g)));
    assert!(flow.app().is_none());
    assert_eq!(flow.step(), &Step::Reserved);
    let (t, lease) = flow.begin_boot().unwrap();
    flow.booted(t, block_on(r.bench.boot(&lease, &g)));
    let (t, lease) = flow.begin_apps().unwrap();
    flow.apps_loaded(t, block_on(r.bench.apps(&lease)));
    assert!(flow.choose_app(&shop().id));
    flow.cancel_open();
    assert_eq!(flow.step(), &Step::Reserved);
}
