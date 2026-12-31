//! US23 · T114 et T116 · Contrat de l'aperçu sur données inventées : origine stricte, générations,
//! décisions de navigation, rendu figé et reprise, limites, séparation des sessions et fermeture.
//! Aucun navigateur n'est lancé : le moteur est un double.

use super::*;
use crate::i18n::{with_language, Language};
use crate::session_panel::servers::{LinkMode, VerifiedLink};

use std::sync::atomic::AtomicBool;
use std::sync::Mutex;
use std::time::Duration;

/// L'instant des tests (ms Unix).
const NOW: i64 = 1_800_000_000_000;

fn link(task: &str, url: &str) -> VerifiedLink {
    VerifiedLink { url: url.into(), mode: LinkMode::Verified, task_id: task.into(), process: None, checked_at_ms: NOW }
}

fn viewport() -> Viewport {
    Viewport::clamped(800, 600, 100)
}

/// Une image PNG minimale (signature et en-tête IHDR) aux dimensions données.
fn png(width: u32, height: u32) -> Vec<u8> {
    let mut b = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13];
    b.extend_from_slice(b"IHDR");
    b.extend_from_slice(&width.to_be_bytes());
    b.extend_from_slice(&height.to_be_bytes());
    b.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
    b
}

fn origin(url: &str) -> PreviewOrigin {
    PreviewOrigin::from_link(&link("a", url), "a", NOW).expect("lien local admis").0
}

/// Un onglet prêt sur `http://127.0.0.1:3000/` : démarrage, navigation initiale validée.
fn live_tab() -> TabState {
    let (origin, start) = PreviewOrigin::from_link(&link("a", "http://127.0.0.1:3000/"), "a", NOW).unwrap();
    let mut tab = TabState::new("a".into(), TabId(1), origin, LinkMode::Verified, start, viewport());
    tab.event(EngineEvent::Ready);
    tab.event(EngineEvent::NavigationRequest { request: "r0".into(), url: "http://127.0.0.1:3000/".into(), main_frame: true, redirect: false });
    tab.event(EngineEvent::Committed { url: "http://127.0.0.1:3000/".into() });
    tab.event(EngineEvent::Loaded);
    tab
}

// ---------- origine ----------

#[test]
fn origin_comes_from_the_verified_link_and_stays_strictly_local() {
    let o = origin("http://127.0.0.1:3000/app?x=1");
    assert_eq!(o.text(), "http://127.0.0.1:3000");
    assert!(o.admits("http://127.0.0.1:3000/autre#ancre"));
    assert!(o.admits("HTTP://127.0.0.1:3000"));
    for other in [
        "http://127.0.0.1:3001/",
        "https://127.0.0.1:3000/",
        "http://localhost:3000/",
        "http://127.0.0.1:3000@exemple.invalid/",
        "http://exemple.invalid/",
        "javascript:alert(1)",
        "data:text/html,x",
        "file:///etc/hosts",
        "http://127.0.0.1:3000\\@exemple.invalid/",
        "",
    ] {
        assert!(!o.admits(other), "{other} ne doit pas être admis");
    }
    // Port implicite : 80 et 443.
    let d = origin("http://localhost/");
    assert!(d.admits("http://localhost:80/x"));
    assert!(!d.admits("http://localhost:8080/"));
    let v6 = origin("https://[::1]:8443/");
    assert!(v6.admits("https://[::1]:8443/a"));
}

#[test]
fn opening_refuses_another_session_a_stale_link_or_a_remote_host() {
    assert!(matches!(PreviewOrigin::from_link(&link("b", "http://127.0.0.1:3000/"), "a", NOW), Err(OpenRefusal::OtherSession)));
    let mut old = link("a", "http://127.0.0.1:3000/");
    old.checked_at_ms = NOW - crate::session_panel::servers::SURVEY_FRESH_MS - 1;
    assert!(matches!(PreviewOrigin::from_link(&old, "a", NOW), Err(OpenRefusal::StaleLink)));
    for bad in ["http://exemple.invalid/", "ftp://127.0.0.1/", "http://0.0.0.0:3000/", "http://user@127.0.0.1:3000/"] {
        assert!(matches!(PreviewOrigin::from_link(&link("a", bad), "a", NOW), Err(OpenRefusal::NotLocal)), "{bad}");
    }
    // Un lien manuel reste admis et marqué comme tel.
    let manual = VerifiedLink { mode: LinkMode::Manual, ..link("a", "http://localhost:5173/") };
    assert!(PreviewOrigin::from_link(&manual, "a", NOW).is_ok());
}

// ---------- démarrage et générations ----------

#[test]
fn ready_engine_receives_size_foreground_and_the_admitted_url() {
    let (origin, start) = PreviewOrigin::from_link(&link("a", "http://127.0.0.1:3000/app"), "a", NOW).unwrap();
    let mut tab = TabState::new("a".into(), TabId(7), origin, LinkMode::Verified, start, viewport());
    assert_eq!(tab.snapshot().status, PreviewStatus::Starting);
    assert_eq!(tab.input(PreviewInput::Text("x".into())), Err(InputRefusal::Starting));
    let cmds = tab.event(EngineEvent::Ready);
    assert_eq!(cmds, vec![
        EngineCommand::Resize(viewport()),
        EngineCommand::Foreground(true),
        EngineCommand::Navigate("http://127.0.0.1:3000/app".into()),
    ]);
    let s = tab.snapshot();
    assert_eq!((s.tab, s.status, s.generation), (TabId(7), PreviewStatus::Loading, Generation(1)));
}

#[test]
fn frames_from_a_previous_navigation_are_dropped() {
    let mut tab = live_tab();
    let g = tab.snapshot().generation;
    assert_eq!(tab.event(EngineEvent::Frame { png: png(800, 600), ack: 1 }), vec![EngineCommand::AckFrame(1)]);
    let s = tab.snapshot();
    let frame = s.frame.clone().expect("image acceptée");
    assert_eq!((frame.generation, frame.width, frame.height, frame.tab), (g, 800, 600, TabId(1)));
    assert!(!s.frame_is_stale);

    // Nouvelle navigation : les images arrivées avant la validation sont écartées.
    assert_eq!(tab.input(PreviewInput::Navigate("http://127.0.0.1:3000/b".into())).unwrap(), vec![EngineCommand::Navigate("http://127.0.0.1:3000/b".into())]);
    let g2 = tab.snapshot().generation;
    assert!(g2 > g);
    assert_eq!(tab.event(EngineEvent::Frame { png: png(800, 600), ack: 2 }), vec![EngineCommand::AckFrame(2)]);
    let s = tab.snapshot();
    assert_eq!(s.frame.as_ref().unwrap().generation, g, "l'ancienne image reste, signalée");
    assert!(s.frame_is_stale);
    assert_eq!(s.dropped_frames, 1);

    tab.event(EngineEvent::NavigationRequest { request: "r1".into(), url: "http://127.0.0.1:3000/b".into(), main_frame: true, redirect: false });
    tab.event(EngineEvent::Committed { url: "http://127.0.0.1:3000/b".into() });
    tab.event(EngineEvent::Frame { png: png(800, 600), ack: 3 });
    assert!(tab.snapshot().frame_is_stale, "une image en transit précède le chargement");
    tab.event(EngineEvent::Loaded);
    tab.event(EngineEvent::Frame { png: png(800, 600), ack: 4 });
    let s = tab.snapshot();
    assert_eq!(s.url, "http://127.0.0.1:3000/b");
    assert_eq!(s.frame.as_ref().unwrap().generation, s.generation);
    assert!(!s.frame_is_stale);
}

#[test]
fn in_origin_requests_continue_and_subframes_elsewhere_are_failed_silently() {
    let mut tab = live_tab();
    let g = tab.snapshot().generation;
    let cmds = tab.event(EngineEvent::NavigationRequest { request: "r2".into(), url: "http://127.0.0.1:3000/c".into(), main_frame: true, redirect: false });
    assert_eq!(cmds, vec![EngineCommand::Continue("r2".into())]);
    assert!(tab.snapshot().generation > g);
    let cmds = tab.event(EngineEvent::NavigationRequest { request: "r3".into(), url: "http://exemple.invalid/pub".into(), main_frame: false, redirect: false });
    assert_eq!(cmds, vec![EngineCommand::Fail("r3".into())]);
    assert!(tab.snapshot().pending.is_none());
}

// ---------- décisions ----------

#[test]
fn leaving_the_origin_is_suspended_until_an_explicit_decision() {
    let mut tab = live_tab();
    let cmds = tab.event(EngineEvent::NavigationRequest { request: "r4".into(), url: "http://exemple.invalid/doc".into(), main_frame: true, redirect: false });
    assert!(cmds.is_empty(), "la requête reste suspendue : {cmds:?}");
    let s = tab.snapshot();
    let pending = s.pending.clone().expect("décision demandée");
    assert_eq!((pending.url.as_str(), pending.origin.as_str(), pending.cause), ("http://exemple.invalid/doc", "http://exemple.invalid", NavigationCause::Link));
    assert_eq!(s.status, PreviewStatus::Blocked);
    assert_eq!(tab.input(PreviewInput::Text("x".into())), Err(InputRefusal::DecisionPending));
    // Une seconde demande pendant l'attente est refusée sans nouvelle décision.
    assert_eq!(
        tab.event(EngineEvent::NavigationRequest { request: "r5".into(), url: "http://autre.invalid/".into(), main_frame: true, redirect: false }),
        vec![EngineCommand::Fail("r5".into())]
    );
    // Une décision périmée ne fait rien.
    assert_eq!(tab.decide(pending.id + 1, Decision::OpenExternally), Err(InputRefusal::StaleDecision));
    let (cmds, external) = tab.decide(pending.id, Decision::OpenExternally).unwrap();
    assert_eq!(cmds, vec![EngineCommand::Fail("r4".into())]);
    assert_eq!(external, Some(ExternalOpen { url: "http://exemple.invalid/doc".into() }));
    assert_eq!(tab.snapshot().status, PreviewStatus::Live);
    // Pas de double effet.
    assert_eq!(tab.decide(pending.id, Decision::OpenExternally), Err(InputRefusal::StaleDecision));
}

#[test]
fn redirects_typed_addresses_and_new_windows_each_ask_for_a_decision() {
    let mut tab = live_tab();
    tab.event(EngineEvent::NavigationRequest { request: "r6".into(), url: "https://exemple.invalid/".into(), main_frame: true, redirect: true });
    let p = tab.snapshot().pending.unwrap();
    assert_eq!(p.cause, NavigationCause::Redirect);
    let (cmds, external) = tab.decide(p.id, Decision::Stay).unwrap();
    assert_eq!((cmds, external), (vec![EngineCommand::Fail("r6".into())], None));

    // Adresse saisie : rien n'est envoyé au moteur.
    assert_eq!(tab.input(PreviewInput::Navigate("http://localhost:3000/".into())), Ok(vec![]));
    let p = tab.snapshot().pending.unwrap();
    assert_eq!(p.cause, NavigationCause::Typed);
    assert_eq!(tab.decide(p.id, Decision::Stay).unwrap(), (vec![], None));

    // Nouvelle fenêtre (déjà fermée par le moteur).
    assert!(tab.event(EngineEvent::Popup { url: "http://exemple.invalid/pop".into() }).is_empty());
    let p = tab.snapshot().pending.unwrap();
    assert_eq!(p.cause, NavigationCause::NewWindow);
    assert_eq!(tab.decide(p.id, Decision::OpenExternally).unwrap().1, Some(ExternalOpen { url: "http://exemple.invalid/pop".into() }));
}

#[test]
fn an_unexpected_commit_elsewhere_is_quarantined_and_brought_back() {
    let mut tab = live_tab();
    tab.event(EngineEvent::Frame { png: png(800, 600), ack: 1 });
    tab.event(EngineEvent::Committed { url: "http://exemple.invalid/".into() });
    tab.event(EngineEvent::Frame { png: png(800, 600), ack: 2 });
    let s = tab.snapshot();
    assert!(s.frame_is_stale, "aucune image de l'origine étrangère");
    assert_eq!(s.url, "http://127.0.0.1:3000/");
    let p = s.pending.unwrap();
    assert_eq!(p.cause, NavigationCause::Unexpected);
    let (cmds, _) = tab.decide(p.id, Decision::Stay).unwrap();
    assert_eq!(cmds, vec![EngineCommand::Navigate("http://127.0.0.1:3000/".into())]);
}

// ---------- interactions ----------

#[test]
fn interactions_are_bounded_and_mapped_to_the_engine() {
    let mut tab = live_tab();
    let click = PreviewInput::Click { x: 10.0, y: 20.0, button: PointerButton::Left, count: 1, modifiers: Modifiers::default() };
    assert_eq!(tab.input(click.clone()).unwrap(), vec![EngineCommand::Click { x: 10.0, y: 20.0, button: PointerButton::Left, count: 1, modifiers: Modifiers::default() }, EngineCommand::QueryFocus]);
    assert_eq!(tab.input(PreviewInput::Click { x: 900.0, y: 20.0, button: PointerButton::Left, count: 1, modifiers: Modifiers::default() }), Err(InputRefusal::OutOfBounds));
    assert_eq!(tab.input(PreviewInput::Scroll { x: f32::NAN, y: 0.0, dx: 0.0, dy: 10.0 }), Err(InputRefusal::OutOfBounds));
    assert_eq!(tab.input(PreviewInput::Scroll { x: 1.0, y: 1.0, dx: 0.0, dy: 120.0 }).unwrap(), vec![EngineCommand::Scroll { x: 1.0, y: 1.0, dx: 0.0, dy: 120.0 }]);
    assert_eq!(tab.input(PreviewInput::Text("é".repeat(MAX_TEXT_CHARS + 1))), Err(InputRefusal::TooLong));
    assert_eq!(tab.input(PreviewInput::Text("a\u{7}b".into())), Err(InputRefusal::InvalidText));
    assert_eq!(tab.input(PreviewInput::Text("bonjour".into())).unwrap(), vec![EngineCommand::Text("bonjour".into())]);
    assert_eq!(tab.input(PreviewInput::Key { key: Key::Tab, modifiers: Modifiers::default() }).unwrap(), vec![EngineCommand::Key { key: Key::Tab, modifiers: Modifiers::default() }, EngineCommand::QueryFocus]);
    assert_eq!(tab.input(PreviewInput::Navigate("h".repeat(MAX_URL_LEN + 1))), Err(InputRefusal::TooLong));
    assert_eq!(tab.input(PreviewInput::Back), Err(InputRefusal::NoHistory));
    tab.event(EngineEvent::History { can_go_back: true, can_go_forward: false });
    assert_eq!(tab.input(PreviewInput::Back).unwrap(), vec![EngineCommand::Back]);
    assert_eq!(tab.input(PreviewInput::Reload).unwrap(), vec![EngineCommand::Reload]);

    // Taille bornée et premier plan.
    let tiny = Viewport::clamped(1, 99_999, 1000);
    assert_eq!((tiny.width, tiny.height, tiny.scale_percent), (MIN_SIDE, MAX_SIDE, MAX_SCALE_PERCENT));
    assert_eq!(tab.input(PreviewInput::Resize(Viewport::clamped(400, 300, 200))).unwrap(), vec![EngineCommand::Resize(Viewport::clamped(400, 300, 200))]);
    assert_eq!(tab.snapshot().viewport.width, 400);
    assert_eq!(tab.input(PreviewInput::Foreground(false)).unwrap(), vec![EngineCommand::Foreground(false)]);
    assert!(!tab.snapshot().focus.foreground);
    tab.event(EngineEvent::Focus { editable: true, element: Some("input-très-long-".repeat(10)) });
    let f = tab.snapshot().focus;
    assert!(f.editable);
    assert!(f.element.unwrap().chars().count() <= 32);
}

#[test]
fn invalid_or_oversized_images_are_refused() {
    let mut tab = live_tab();
    tab.event(EngineEvent::Frame { png: b"pas une image".to_vec(), ack: 1 });
    tab.event(EngineEvent::Frame { png: png(MAX_SIDE * 4, 10), ack: 2 });
    let mut big = png(10, 10);
    big.resize(MAX_FRAME_BYTES + 1, 0);
    assert_eq!(tab.event(EngineEvent::Frame { png: big, ack: 3 }), vec![EngineCommand::AckFrame(3)]);
    let s = tab.snapshot();
    assert!(s.frame.is_none());
    assert_eq!(s.dropped_frames, 3);
    assert_eq!(png_dimensions(&png(3, 4)), Some((3, 4)));
}

// ---------- rendu figé et reprise ----------

#[test]
fn engine_loss_freezes_the_frame_and_resume_relaunches_once() {
    let mut tab = live_tab();
    tab.event(EngineEvent::Frame { png: png(800, 600), ack: 1 });
    tab.input(PreviewInput::Navigate("http://127.0.0.1:3000/form".into())).unwrap();
    tab.event(EngineEvent::NavigationRequest { request: "r".into(), url: "http://127.0.0.1:3000/form".into(), main_frame: true, redirect: false });
    tab.event(EngineEvent::Committed { url: "http://127.0.0.1:3000/form".into() });
    tab.event(EngineEvent::Loaded);
    tab.event(EngineEvent::Frame { png: png(800, 600), ack: 2 });
    tab.engine_lost();
    let s = tab.snapshot();
    assert_eq!(s.status, PreviewStatus::Frozen(FreezeReason::EngineStopped));
    assert!(s.frame.is_some() && s.frame_is_stale);
    assert_eq!(tab.input(PreviewInput::Text("x".into())), Err(InputRefusal::Frozen));
    // La taille reste réglable sans moteur, elle s'appliquera à la reprise.
    assert_eq!(tab.input(PreviewInput::Resize(Viewport::clamped(500, 400, 100))), Ok(vec![]));

    assert_eq!(tab.resume(), Ok(Resume::Relaunch));
    assert_eq!(tab.resume(), Err(InputRefusal::NotFrozen), "aucun double effet");
    assert_eq!(tab.snapshot().status, PreviewStatus::Starting);
    assert!(tab.snapshot().frame_is_stale, "l'image reste figée pendant la relance");
    let before = tab.snapshot().generation;
    let cmds = tab.event(EngineEvent::Ready);
    assert_eq!(cmds, vec![
        EngineCommand::Resize(Viewport::clamped(500, 400, 100)),
        EngineCommand::Foreground(true),
        EngineCommand::Navigate("http://127.0.0.1:3000/form".into()),
    ]);
    assert!(tab.snapshot().generation > before);
    assert!(tab.snapshot().frame_is_stale, "l'image figée reste signalée jusqu'à la nouvelle");
}

#[test]
fn server_loss_freezes_without_relaunch_and_resume_reloads() {
    let mut tab = live_tab();
    tab.event(EngineEvent::LoadFailed { url: "http://127.0.0.1:3000/".into(), error: "net::ERR_CONNECTION_REFUSED".into() });
    assert!(matches!(tab.snapshot().status, PreviewStatus::Frozen(FreezeReason::ServerUnreachable(_))));
    // Les images de la page d'erreur du moteur ne remplacent pas la dernière image.
    tab.event(EngineEvent::Frame { png: png(800, 600), ack: 9 });
    assert!(tab.snapshot().frame.is_none());
    assert_eq!(tab.resume(), Ok(Resume::Commands(vec![EngineCommand::Navigate("http://127.0.0.1:3000/".into())])));

    let mut tab = live_tab();
    tab.server_lost();
    assert!(matches!(tab.snapshot().status, PreviewStatus::Frozen(FreezeReason::ServerUnreachable(_))));
    // Une requête interrompue par une décision n'est pas une perte du serveur.
    let mut tab = live_tab();
    tab.event(EngineEvent::LoadFailed { url: "http://127.0.0.1:3000/x".into(), error: "net::ERR_ABORTED".into() });
    assert_eq!(tab.snapshot().status, PreviewStatus::Live);
    // Rendu planté : reprise par rechargement dans le même processus.
    tab.event(EngineEvent::RendererCrashed);
    assert_eq!(tab.snapshot().status, PreviewStatus::Frozen(FreezeReason::RendererCrashed));
    assert!(matches!(tab.resume(), Ok(Resume::Commands(_))));
}

#[test]
fn labels_exist_in_english_and_french() {
    let reason = FreezeReason::EngineStopped;
    let en = with_language(Language::English, || (reason.text(), InputRefusal::Frozen.text(), ExternalOpen::label(), UnavailableReason::NotProvided.text()));
    let fr = with_language(Language::French, || (reason.text(), InputRefusal::Frozen.text(), ExternalOpen::label(), UnavailableReason::NotProvided.text()));
    assert_eq!(en.2, "Open in external browser");
    assert_eq!(fr.2, "Ouvrir dans le navigateur externe");
    assert_ne!(en.0, fr.0);
    assert_ne!(en.1, fr.1);
    assert_ne!(en.3, fr.3);
    for cause in [NavigationCause::Typed, NavigationCause::Link, NavigationCause::Redirect, NavigationCause::NewWindow, NavigationCause::Unexpected] {
        assert_ne!(with_language(Language::English, || cause.text()), with_language(Language::French, || cause.text()));
    }
}

// ---------- hôte et double du moteur ----------

/// Un processus de rendu simulé : ce que le test lui envoie, ce qu'il a reçu, son arrêt.
struct FakeLaunch {
    spec: LaunchSpec,
    events: Mutex<Option<tokio::sync::mpsc::UnboundedSender<EngineEvent>>>,
    commands: Arc<Mutex<Vec<EngineCommand>>>,
    shut: Arc<AtomicBool>,
}

impl FakeLaunch {
    fn push(&self, event: EngineEvent) {
        if let Some(tx) = self.events.lock().unwrap().as_ref() {
            let _ = tx.send(event);
        }
    }
    /// Le processus disparaît (plantage, arrêt externe).
    fn crash(&self) {
        self.events.lock().unwrap().take();
    }
    fn commands(&self) -> Vec<EngineCommand> {
        self.commands.lock().unwrap().clone()
    }
}

struct FakeProcess {
    executable: Option<launch::TrustedExecutable>,
    events: tokio::sync::mpsc::UnboundedReceiver<EngineEvent>,
    commands: Arc<Mutex<Vec<EngineCommand>>>,
    shut: Arc<AtomicBool>,
}

#[async_trait::async_trait]
impl RenderProcess for FakeProcess {
    fn executable(&self) -> Option<&launch::TrustedExecutable> {
        self.executable.as_ref()
    }
    fn send(&mut self, command: EngineCommand) -> std::result::Result<(), String> {
        self.commands.lock().unwrap().push(command);
        Ok(())
    }
    async fn next_event(&mut self) -> Option<EngineEvent> {
        self.events.recv().await
    }
    async fn shutdown(self: Box<Self>) {
        self.shut.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

struct FakeEngine {
    source: Option<launch::EngineSource>,
    refused: AtomicBool,
    caps: EngineCapabilities,
    launches: Mutex<Vec<Arc<FakeLaunch>>>,
}

impl FakeEngine {
    fn new() -> Arc<Self> {
        Arc::new(Self { source: None, caps: EngineCapabilities::full("double"), refused: AtomicBool::new(false), launches: Mutex::new(Vec::new()) })
    }
    fn launches(&self) -> Vec<Arc<FakeLaunch>> {
        self.launches.lock().unwrap().clone()
    }
}

#[async_trait::async_trait]
impl RenderEngine for FakeEngine {
    fn source(&self) -> Option<&launch::EngineSource> {
        self.source.as_ref()
    }
    fn check(&self) -> Result<(), UnavailableReason> {
        if let Some(source) = &self.source { return source.check() }
        if self.refused.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(UnavailableReason::NotTrusted("copie ajoutée".into()));
        }
        Ok(())
    }

    fn capabilities(&self) -> EngineCapabilities {
        self.caps.clone()
    }
    async fn launch(&self, spec: LaunchSpec) -> std::result::Result<Box<dyn RenderProcess>, String> {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let commands = Arc::new(Mutex::new(Vec::new()));
        let shut = Arc::new(AtomicBool::new(false));
        self.launches.lock().unwrap().push(Arc::new(FakeLaunch { spec, events: Mutex::new(Some(tx)), commands: commands.clone(), shut: shut.clone() }));
        let executable = self.source.as_ref().map(|s| s.checked(Clone::clone)).transpose().map_err(|e| e.text())?;
        Ok(Box::new(FakeProcess { executable, events: rx, commands, shut }))
    }
}

async fn eventually(check: impl FnMut() -> bool) {
    if !crate::test_wait::until_async(Duration::from_millis(5), check).await {
        panic!("condition jamais atteinte");
    }
}

async fn wait_snapshot(tab: &PreviewTab, pred: impl Fn(&TabSnapshot) -> bool) -> TabSnapshot {
    let mut rx = tab.subscribe();
    let r = tokio::time::timeout(crate::test_wait::PATIENCE, rx.wait_for(|s| pred(s))).await;
    #[allow(clippy::let_and_return)] // le garde de `wait_for` doit tomber avant `rx`.
    let snapshot = r.expect("instantané attendu").expect("onglet vivant").clone();
    snapshot
}

fn request<'a>(session: &'a str, link: &'a VerifiedLink) -> OpenRequest<'a> {
    OpenRequest { session, link, viewport: viewport(), now_ms: NOW, servers: None }
}

/// Démarre la navigation initiale d'un faux processus jusqu'à une image.
async fn bring_up(launch: &FakeLaunch, url: &str) {
    launch.push(EngineEvent::Ready);
    launch.push(EngineEvent::NavigationRequest { request: "r0".into(), url: url.into(), main_frame: true, redirect: false });
    launch.push(EngineEvent::Committed { url: url.into() });
    launch.push(EngineEvent::Loaded);
    launch.push(EngineEvent::Frame { png: png(800, 600), ack: 1 });
}

#[tokio::test]
async fn two_sessions_keep_separate_profiles_inputs_and_lifetimes() {
    let base = tempfile::tempdir().unwrap();
    let engine = FakeEngine::new();
    let host = PreviewHost::new(Ok(engine.clone() as Arc<dyn RenderEngine>), base.path().to_path_buf());
    let la = link("a", "http://127.0.0.1:3000/");
    let lb = link("b", "http://127.0.0.1:4000/");
    let a = host.open(request("a", &la)).await.unwrap();
    let b = host.open(request("b", &lb)).await.unwrap();
    assert_ne!(a.id(), b.id());
    eventually(|| engine.launches().len() == 2).await;
    let launches = engine.launches();
    let (fa, fb) = if launches[0].spec.session == "a" { (launches[0].clone(), launches[1].clone()) } else { (launches[1].clone(), launches[0].clone()) };
    assert_ne!(fa.spec.profile, fb.spec.profile, "profil propre à chaque session");
    assert!(fa.spec.profile.starts_with(base.path()) && fb.spec.profile.starts_with(base.path()));
    assert!(fa.spec.profile.is_dir() && fb.spec.profile.is_dir());

    bring_up(&fa, "http://127.0.0.1:3000/").await;
    bring_up(&fb, "http://127.0.0.1:4000/").await;
    wait_snapshot(&a, |s| s.frame.is_some()).await;
    wait_snapshot(&b, |s| s.frame.is_some()).await;

    // Saisie et taille dans A seulement.
    a.send(PreviewInput::Text("valeur A".into())).unwrap();
    a.send(PreviewInput::Resize(Viewport::clamped(500, 400, 100))).unwrap();
    b.send(PreviewInput::Text("valeur B".into())).unwrap();
    eventually(|| fa.commands().contains(&EngineCommand::Text("valeur A".into())) && fb.commands().contains(&EngineCommand::Text("valeur B".into()))).await;
    assert!(!fa.commands().contains(&EngineCommand::Text("valeur B".into())));
    assert!(!fb.commands().iter().any(|c| matches!(c, EngineCommand::Resize(v) if v.width == 500)));
    assert_eq!(wait_snapshot(&a, |s| s.viewport.width == 500).await.session, "a");
    assert_eq!(b.snapshot().viewport.width, 800);
    assert_eq!(host.open_tabs("a"), vec![a.id()]);

    // Fermer A libère son moteur et son profil, jamais B.
    let profile_a = fa.spec.profile.clone();
    a.close().await;
    assert!(fa.shut.load(std::sync::atomic::Ordering::SeqCst));
    assert!(!profile_a.exists());
    assert!(!fb.shut.load(std::sync::atomic::Ordering::SeqCst));
    assert!(fb.spec.profile.is_dir());
    assert!(host.open_tabs("a").is_empty());
    b.send(PreviewInput::Text("encore".into())).unwrap();
    eventually(|| fb.commands().contains(&EngineCommand::Text("encore".into()))).await;
    assert_eq!(b.snapshot().status, PreviewStatus::Live);
    b.close().await;
}

#[tokio::test]
async fn a_lost_engine_is_resumed_in_the_same_tab_and_profile() {
    let base = tempfile::tempdir().unwrap();
    let engine = FakeEngine::new();
    let host = PreviewHost::new(Ok(engine.clone() as Arc<dyn RenderEngine>), base.path().to_path_buf());
    let la = link("a", "http://127.0.0.1:3000/");
    let lb = link("b", "http://127.0.0.1:4000/");
    let a = host.open(request("a", &la)).await.unwrap();
    let b = host.open(request("b", &lb)).await.unwrap();
    eventually(|| engine.launches().len() == 2).await;
    let fa = engine.launches().into_iter().find(|l| l.spec.session == "a").unwrap();
    let fb = engine.launches().into_iter().find(|l| l.spec.session == "b").unwrap();
    bring_up(&fa, "http://127.0.0.1:3000/").await;
    bring_up(&fb, "http://127.0.0.1:4000/").await;
    wait_snapshot(&a, |s| s.frame.is_some()).await;
    wait_snapshot(&b, |s| s.status == PreviewStatus::Live && s.frame.is_some()).await;

    fa.crash();
    let s = wait_snapshot(&a, |s| s.status == PreviewStatus::Frozen(FreezeReason::EngineStopped)).await;
    assert!(s.frame_is_stale && s.frame.is_some());
    assert_eq!(a.send(PreviewInput::Text("x".into())), Err(InputRefusal::Frozen));
    assert_eq!(b.snapshot().status, PreviewStatus::Live, "B continue");

    a.resume().unwrap();
    eventually(|| engine.launches().len() == 3).await;
    let again = engine.launches()[2].clone();
    assert_eq!((again.spec.session.as_str(), again.spec.tab, &again.spec.profile), ("a", a.id(), &fa.spec.profile));
    bring_up(&again, "http://127.0.0.1:3000/").await;
    let s = wait_snapshot(&a, |s| s.status == PreviewStatus::Live && !s.frame_is_stale).await;
    assert!(s.frame.as_ref().is_some_and(|f| f.generation == s.generation));
    assert!(again.commands().contains(&EngineCommand::Navigate("http://127.0.0.1:3000/".into())));
    assert_eq!(engine.launches().len(), 3, "aucun lancement en double");
    a.close().await;
    b.close().await;
}

#[tokio::test]
async fn a_missing_or_incompatible_engine_offers_only_the_identified_external_path() {
    let base = tempfile::tempdir().unwrap();
    let host = PreviewHost::new(Err(UnavailableReason::NotProvided), base.path().to_path_buf());
    let la = link("a", "http://127.0.0.1:3000/app");
    match host.open(request("a", &la)).await {
        Err(OpenRefusal::Unavailable { reason, external }) => {
            assert_eq!(reason, UnavailableReason::NotProvided);
            assert_eq!(external, ExternalOpen { url: "http://127.0.0.1:3000/app".into() });
        }
        other => panic!("refus attendu : {:?}", other.err()),
    }
    assert_eq!(std::fs::read_dir(base.path()).unwrap().count(), 0, "aucun profil créé");

    let engine = Arc::new(FakeEngine { source: None, refused: AtomicBool::new(false), caps: EngineCapabilities { keyboard: false, ..EngineCapabilities::full("sans clavier") }, launches: Mutex::new(Vec::new()) });
    let host = PreviewHost::new(Ok(engine.clone() as Arc<dyn RenderEngine>), base.path().to_path_buf());
    assert!(matches!(host.open(request("a", &la)).await, Err(OpenRefusal::Unavailable { reason: UnavailableReason::Incompatible(_), .. })));
    assert!(engine.launches().is_empty());
}

#[tokio::test]
async fn tabs_per_session_are_bounded() {
    let base = tempfile::tempdir().unwrap();
    let engine = FakeEngine::new();
    let host = PreviewHost::new(Ok(engine.clone() as Arc<dyn RenderEngine>), base.path().to_path_buf());
    let la = link("a", "http://127.0.0.1:3000/");
    let mut tabs = Vec::new();
    for _ in 0..MAX_TABS_PER_SESSION {
        tabs.push(host.open(request("a", &la)).await.unwrap());
    }
    assert!(matches!(host.open(request("a", &la)).await, Err(OpenRefusal::TooManyTabs)));
    for t in tabs {
        t.close().await;
    }
    assert!(host.open(request("a", &la)).await.is_ok());
}

#[tokio::test]
async fn a_start_failure_is_reported_as_frozen_with_explicit_resume() {
    let base = tempfile::tempdir().unwrap();
    let engine = FakeEngine::new();
    let host = PreviewHost::new(Ok(engine.clone() as Arc<dyn RenderEngine>), base.path().to_path_buf());
    let la = link("a", "http://127.0.0.1:3000/");
    let a = host.open(request("a", &la)).await.unwrap();
    eventually(|| engine.launches().len() == 1).await;
    engine.launches()[0].push(EngineEvent::StartFailed("cible refusée".into()));
    // Le motif exact : le délai interne du pilote (`START_TIMEOUT`) gèle aussi en `StartFailed`,
    // avec « no answer from the engine » ; seul l'événement injecté doit satisfaire l'attente.
    let s = wait_snapshot(&a, |s| matches!(&s.status, PreviewStatus::Frozen(FreezeReason::StartFailed(r)) if r == "cible refusée")).await;
    assert!(s.frame.is_none());
    a.resume().unwrap();
    eventually(|| engine.launches().len() == 2).await;
    assert!(engine.launches()[0].shut.load(std::sync::atomic::Ordering::SeqCst), "l'ancien processus détenu est libéré");
    a.close().await;
}

#[test]
fn navigation_clears_the_old_focus_and_handles_anchor_changes_without_load() {
    let mut tab = live_tab();
    tab.event(EngineEvent::Frame {png:png(800,600),ack:5});
    tab.event(EngineEvent::Focus {editable:true, element:Some("input".into())});
    let target = "http://127.0.0.1:3000/#detail";
    tab.input(PreviewInput::Navigate(target.into())).unwrap();
    assert!(!tab.snapshot().focus.editable);
    assert_eq!(tab.snapshot().focus.element,None);
    tab.event(EngineEvent::SameDocument {url:target.into()});
    let s = tab.snapshot();
    assert_eq!(s.url, target);
    assert_eq!(s.status,PreviewStatus::Live);
    assert!(!s.frame_is_stale);
}

#[test]
fn staying_on_a_redirect_reuses_only_pixels_from_the_current_document() {
    for changed in [false,true] {
        let mut tab=live_tab();
        tab.event(EngineEvent::Frame {png:png(800,600), ack:12});
        if changed {
            let url="http://127.0.0.1:3000/page".to_string();
            tab.input(PreviewInput::Navigate(url.clone())).unwrap();
            tab.event(EngineEvent::Committed {url});
            tab.event(EngineEvent::Loaded);
            // Ce document n'a encore envoyé aucune image.
        }
        tab.input(PreviewInput::Navigate("http://127.0.0.1:3000/ailleurs".into())).unwrap();
        tab.event(EngineEvent::NavigationRequest {request:"redir".into(),url:"http://127.0.0.1:3001/".into(),main_frame:true,redirect:true});
        let p=tab.snapshot().pending.unwrap();
        tab.decide(p.id,Decision::Stay).unwrap();
        assert_eq!(tab.snapshot().frame_is_stale,changed);
        assert!(tab.snapshot().pending.is_none());
        assert_eq!(tab.snapshot().status,PreviewStatus::Live);
    }
}

#[tokio::test]
async fn us79_moteur_refuse_en_reprise_puis_retabli() {
    use std::sync::atomic::Ordering::SeqCst;
    let base = tempfile::tempdir().unwrap();
    let engine = FakeEngine::new();
    let host = PreviewHost::new(Ok(engine.clone()), base.path().to_path_buf());
    let la = link("a", "http://127.0.0.1:3000/");
    let tab = host.open(request("a", &la)).await.unwrap();
    eventually(|| engine.launches().len() == 1).await;
    let first = engine.launches()[0].clone();
    bring_up(&first, &la.url).await;
    wait_snapshot(&tab, |s| s.frame.is_some()).await;
    engine.refused.store(true, SeqCst);
    assert!(matches!(host.open(request("a", &la)).await, Err(OpenRefusal::Unavailable { .. })));
    assert_eq!(tab.snapshot().status, PreviewStatus::Live);
    first.crash();
    wait_snapshot(&tab, |s| s.status == PreviewStatus::Frozen(FreezeReason::EngineStopped)).await;
    tab.resume().unwrap();
    let frozen = wait_snapshot(&tab, |s| matches!(&s.status, PreviewStatus::Frozen(FreezeReason::StartFailed(e)) if e.contains("copie ajoutée"))).await;
    assert!(frozen.frame.is_some());
    assert_eq!(engine.launches().len(), 1);
    engine.refused.store(false, SeqCst);
    tab.resume().unwrap();
    eventually(|| engine.launches().len() == 2).await;
    assert_eq!(first.spec.profile, engine.launches()[1].spec.profile);
    tab.close().await;
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn us79_moteur_vivant_revalide_apres_changement_de_choix() {
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::Ordering::SeqCst;
    let base = tempfile::tempdir().unwrap();
    let inert = |name| {
        let dir = base.path().join(name);
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join(launch::ENGINE_FILE_NAME);
        std::fs::write(&path, "inerte").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        launch::TrustedExecutable::validate(&path, &[]).unwrap().selection()
    };
    let a = inert("a");
    let b = inert("b");
    let source = launch::EngineSource::new({
        let a = a.clone();
        move || a.validate(&[])
    });
    let mut engine = FakeEngine::new();
    Arc::get_mut(&mut engine).unwrap().source = Some(source.clone());
    let host = PreviewHost::new(Ok(engine.clone()), base.path().join("profiles"));
    let la = link("a", "http://127.0.0.1:3000/");
    let tab = host.open(request("a", &la)).await.unwrap();
    eventually(|| engine.launches().len() == 1).await;
    let first = engine.launches()[0].clone();
    bring_up(&first, &la.url).await;
    wait_snapshot(&tab, |s| s.frame.is_some()).await;
    let select_b = |roots: Vec<std::path::PathBuf>| {
        let b = b.clone();
        source.replace_for_process(move |running| running.unwrap_or(&b).validate(&roots));
    };
    select_b(vec![base.path().join("a")]);
    source.check().unwrap();
    first.push(EngineEvent::History { can_go_back: true, can_go_forward: true });
    wait_snapshot(&tab, |s| s.can_go_back && s.can_go_forward).await;
    for input in [PreviewInput::Navigate(la.url.clone()), PreviewInput::Reload, PreviewInput::Back, PreviewInput::Forward] {
        let before = first.commands();
        let current = wait_snapshot(&tab, |s| s.status == PreviewStatus::Live).await;
        tab.send(input).unwrap();
        let denied = wait_snapshot(&tab, |s| s.status != PreviewStatus::Live).await;
        assert_eq!(first.commands(), before);
        assert!(matches!(denied.status, PreviewStatus::Frozen(FreezeReason::ResumeRefused(_))));
        assert_eq!(denied.generation, current.generation);
        assert!(denied.frame.is_some());
        select_b(vec![]);
        tab.resume().unwrap();
        wait_snapshot(&tab, |s| s.status == PreviewStatus::Loading).await;
        first.push(EngineEvent::Committed { url: la.url.clone() });
        first.push(EngineEvent::Loaded);
        wait_snapshot(&tab, |s| s.status == PreviewStatus::Live).await;
        select_b(vec![base.path().join("a")]);
    }
    tab.send(PreviewInput::Foreground(false)).unwrap();
    wait_snapshot(&tab, |s| !s.focus.foreground).await;
    let before = first.commands();
    tab.send(PreviewInput::Foreground(true)).unwrap();
    wait_snapshot(&tab, |s| matches!(s.status, PreviewStatus::Frozen(FreezeReason::ResumeRefused(_)))).await;
    assert_eq!(first.commands(), before);
    select_b(vec![]);
    tab.resume().unwrap();
    wait_snapshot(&tab, |s| s.status == PreviewStatus::Loading).await;
    assert_eq!(&first.commands()[before.len()..], &[EngineCommand::Foreground(true), EngineCommand::Navigate(la.url.clone())]);
    select_b(vec![base.path().join("a")]);
    first.push(EngineEvent::NavigationRequest { request: "interceptée".into(), url: la.url.clone(), main_frame: true, redirect: true });
    wait_snapshot(&tab, |s| matches!(s.status, PreviewStatus::Frozen(FreezeReason::ResumeRefused(_)))).await;
    assert_eq!(first.commands().last(), Some(&EngineCommand::Fail("interceptée".into())));
    select_b(vec![]);
    tab.resume().unwrap();
    wait_snapshot(&tab, |s| s.status == PreviewStatus::Loading).await;
    first.push(EngineEvent::Committed { url: la.url.clone() });
    first.push(EngineEvent::Loaded);
    select_b(vec![base.path().join("a")]);
    let live = wait_snapshot(&tab, |s| s.status == PreviewStatus::Live).await;
    tab.server_lost().unwrap();
    let frozen = wait_snapshot(&tab, |s| matches!(s.status, PreviewStatus::Frozen(_))).await;
    let before = first.commands();
    tab.resume().unwrap();
    let denied = wait_snapshot(&tab, |s| s.status != frozen.status).await;
    assert_eq!(first.commands(), before, "B autorisé ne permet pas de naviguer dans A");
    assert!(matches!(&denied.status, PreviewStatus::Frozen(r) if r.text().contains("the engine cannot come from a project or session folder")));
    assert_eq!(denied.generation, live.generation);
    assert!(denied.frame.is_some() && !first.shut.load(SeqCst));
    // Un contrôle qui ne sait prouver que B ne vaut jamais pour A.
    let other = b.clone();
    source.replace(move || other.validate(&[]));
    tab.resume().unwrap();
    let unknown = wait_snapshot(&tab, |s| s.status != denied.status).await;
    assert!(matches!(unknown.status, PreviewStatus::Frozen(FreezeReason::ResumeRefused(_))));
    assert_eq!(first.commands(), before);
    select_b(vec![]);
    tab.resume().unwrap();
    wait_snapshot(&tab, |s| s.status == PreviewStatus::Loading).await;
    assert_eq!(first.commands().last(), Some(&EngineCommand::Navigate(la.url.clone())));
    assert_eq!(engine.launches().len(), 1);
    first.push(EngineEvent::RendererCrashed);
    let crash = wait_snapshot(&tab, |s| s.status == PreviewStatus::Frozen(FreezeReason::RendererCrashed)).await;
    std::fs::remove_file(a.path()).unwrap();
    let before = first.commands();
    tab.resume().unwrap();
    let denied = wait_snapshot(&tab, |s| s.status != crash.status).await;
    assert!(matches!(denied.status, PreviewStatus::Frozen(_)));
    assert_eq!(first.commands(), before);
    first.crash();
    wait_snapshot(&tab, |s| s.status == PreviewStatus::Frozen(FreezeReason::EngineStopped)).await;
    tab.resume().unwrap();
    eventually(|| engine.launches().len() == 2).await;
    assert_eq!(engine.launches()[1].spec.profile, first.spec.profile);
    tab.close().await;
}

#[tokio::test]
async fn us79_moteur_p02_purge_differee_unique() {
    use std::sync::atomic::Ordering::SeqCst;
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("profiles");
    let abandoned = |id| {
        let (path, file) = launch::leased_profile(&base, "old", TabId(id)).unwrap();
        file.set_modified(std::time::SystemTime::now() - Duration::from_secs(7200)).unwrap();
        file.unlock().unwrap();
        path
    };
    let old = abandoned(1);
    let engine = FakeEngine::new();
    engine.refused.store(true, SeqCst);
    let host = PreviewHost::new(Ok(engine.clone()), base.clone());
    let la = link("a", "http://127.0.0.1:3000/");
    assert!(matches!(host.open(request("a", &la)).await, Err(OpenRefusal::Unavailable { .. })));
    assert!(old.exists());
    engine.refused.store(false, SeqCst);
    let tab = host.open(request("a", &la)).await.unwrap();
    assert!(!old.exists());
    let next = abandoned(2);
    let second = host.open(request("a", &la)).await.unwrap();
    assert!(next.exists(), "une seule tentative par hôte");
    second.close().await;
    tab.close().await;
}

#[tokio::test]
async fn us79_moteur_p06_capture_navigation_interceptee() {
    use std::sync::atomic::Ordering::SeqCst;
    let base = tempfile::tempdir().unwrap();
    let mut engine = FakeEngine::new();
    Arc::get_mut(&mut engine).unwrap().caps.field_survey = true;
    let host = PreviewHost::new(Ok(engine.clone()), base.path().to_path_buf());
    let la = link("a", "http://127.0.0.1:3000/");
    let tab = host.open(request("a", &la)).await.unwrap();
    eventually(|| engine.launches().len() == 1).await;
    let first = engine.launches()[0].clone();
    bring_up(&first, &la.url).await;
    let live = wait_snapshot(&tab, |s| s.frame.is_some()).await;
    let navigate = |id: &str, main_frame| first.push(EngineEvent::NavigationRequest {
        request: id.into(), url: la.url.clone(), main_frame, redirect: false,
    });
    navigate("cadre", false);
    eventually(|| first.commands().contains(&EngineCommand::Continue("cadre".into()))).await;
    tab.send(PreviewInput::Capture { id: 7 }).unwrap();
    eventually(|| first.commands().contains(&EngineCommand::Capture { id: 7 })).await;
    engine.refused.store(true, SeqCst);
    navigate("lien", true);
    let refused = wait_snapshot(&tab, |s| matches!(s.status, PreviewStatus::Frozen(FreezeReason::ResumeRefused(_)))).await;
    assert_eq!(first.commands().last(), Some(&EngineCommand::Fail("lien".into())));
    assert_eq!(refused.generation, live.generation);
    // Le flux figé reste signalé. La capture déjà partie appartient toujours au même document.
    assert!(refused.frame_is_stale && refused.still.is_none());
    assert_eq!(refused.frame.unwrap().generation, live.generation);
    first.push(EngineEvent::Captured { id: 7, outcome: Ok(CapturedStill { png: png(800, 600), survey: RawFieldSurvey::default() }) });
    let capture = wait_snapshot(&tab, |s| s.still.is_some()).await.still.unwrap();
    assert_eq!(capture.outcome.unwrap().generation, live.generation);
    engine.refused.store(false, SeqCst);
    tab.resume().unwrap();
    let resumed = wait_snapshot(&tab, |s| s.status == PreviewStatus::Loading).await;
    assert!(resumed.generation > live.generation);
    navigate("autorisé", true);
    let sent = wait_snapshot(&tab, |s| s.generation > resumed.generation).await;
    assert!(sent.frame_is_stale && first.commands().contains(&EngineCommand::Continue("autorisé".into())));
    tab.close().await;
}

// ---------- DEV-INS-307 : l'onglet que l'agent pilote ----------

fn done() -> std::result::Result<agent::AgentReply, agent::AgentError> {
    Ok(agent::AgentReply::Done { area: None })
}

fn agent_commands(launch: &FakeLaunch) -> Vec<(u64, agent::AgentOp)> {
    launch.commands.lock().unwrap().iter().filter_map(|c| match c {
        EngineCommand::Agent { id, op, .. } => Some((*id, op.clone())),
        _ => None,
    }).collect()
}

#[tokio::test]
async fn dev_ins_307_un_geste_a_la_fois_et_jamais_rejoue() {
    use agent::{AgentError, AgentOp};
    let base = tempfile::tempdir().unwrap();
    let engine = FakeEngine::new();
    let host = PreviewHost::new(Ok(engine.clone() as Arc<dyn RenderEngine>), base.path().to_path_buf());
    let l = link("a", "http://127.0.0.1:3000/");
    let tab = host.open(OpenRequest { servers: Some(&[3000]), ..request("a", &l) }).await.unwrap();
    eventually(|| engine.launches().len() == 1).await;
    let launch = engine.launches()[0].clone();
    bring_up(&launch, "http://127.0.0.1:3000/").await;
    wait_snapshot(&tab, |s| s.status == PreviewStatus::Live).await;

    let hand = tab.agent_hand();
    let first = tokio::spawn({ let hand = hand.clone(); async move { hand.act(AgentOp::Click { target: 1 }).await } });
    eventually(|| agent_commands(&launch).len() == 1).await;
    assert_eq!(hand.act(AgentOp::Click { target: 2 }).await, Err(AgentError::Busy));
    let (id, _) = agent_commands(&launch)[0].clone();
    // La réponse d'un autre geste n'est pas la sienne.
    launch.push(EngineEvent::AgentDone { id: id + 9, result: Err(AgentError::Covered) });
    launch.push(EngineEvent::AgentDone { id, result: done() });
    assert_eq!(first.await.unwrap(), done());

    // Le moteur meurt pendant un clic : résultat inconnu, rien ne repart.
    let lost = tokio::spawn({ let hand = hand.clone(); async move { hand.act(AgentOp::Click { target: 3 }).await } });
    eventually(|| agent_commands(&launch).len() == 2).await;
    launch.events.lock().unwrap().take();
    assert_eq!(lost.await.unwrap(), Err(AgentError::Uncertain));
    assert_eq!(hand.act(AgentOp::Read { from: 0 }).await, Err(AgentError::Frozen));
    assert_eq!(agent_commands(&launch).len(), 2);
    tab.close().await;
    assert_eq!(hand.act(AgentOp::Read { from: 0 }).await, Err(AgentError::Closed));
}

#[tokio::test]
async fn dev_ins_307_l_onglet_de_l_utilisateur_reste_ferme_a_l_agent_et_le_sien_garde_sa_page() {
    use agent::{AgentError, AgentOp};
    let base = tempfile::tempdir().unwrap();
    let engine = FakeEngine::new();
    let host = PreviewHost::new(Ok(engine.clone() as Arc<dyn RenderEngine>), base.path().to_path_buf());
    let l = link("a", "http://127.0.0.1:3000/");
    let mine = host.open(request("a", &l)).await.unwrap();
    let agents = host.open(OpenRequest { servers: Some(&[3000, 4000]), ..request("a", &l) }).await.unwrap();
    eventually(|| engine.launches().len() == 2).await;
    let launches = engine.launches();
    let of = |tab: &PreviewTab| launches.iter().find(|l| l.spec.tab == tab.id()).unwrap().clone();
    assert!(matches!(&of(&agents).spec.reach, Reach::Servers(_, ports) if ports == &[3000, 4000]));
    assert!(!matches!(of(&mine).spec.reach, Reach::Servers(..)));
    for tab in [&mine, &agents] {
        bring_up(&of(tab), "http://127.0.0.1:3000/").await;
        wait_snapshot(tab, |s| s.status == PreviewStatus::Live).await;
    }
    assert_eq!(mine.agent_hand().act(AgentOp::Read { from: 0 }).await, Err(AgentError::Closed));
    assert!(agent_commands(&of(&mine)).is_empty());

    // Un site public, puis un port d'un autre fil : refusés sans question, la page reste.
    let launch = of(&agents);
    for (n, (url, named)) in [("https://exemple.test/vol?s=1", "https://exemple.test"), ("http://127.0.0.1:5000/", "http://127.0.0.1:5000")].into_iter().enumerate() {
        let request = format!("dehors-{n}");
        launch.push(EngineEvent::NavigationRequest { request: request.clone(), url: url.into(), main_frame: true, redirect: n == 0 });
        eventually(|| launch.commands.lock().unwrap().contains(&EngineCommand::Fail(request.clone()))).await;
        let now = wait_snapshot(&agents, |s| s.outside.blocked.iter().any(|b| b == named)).await;
        assert_eq!((now.url.as_str(), &now.status), ("http://127.0.0.1:3000/", &PreviewStatus::Live));
        assert!(now.pending.is_none(), "aucune décision n'est proposée");
    }
    // L'autre serveur du fil, lui, s'ouvre.
    launch.push(EngineEvent::NavigationRequest { request: "voisin".into(), url: "http://127.0.0.1:4000/".into(), main_frame: true, redirect: false });
    eventually(|| launch.commands.lock().unwrap().contains(&EngineCommand::Continue("voisin".into()))).await;
}

/// DEV-INS-307 : un fichier refusé ou une réponse sans contenu ne laisse pas l'onglet en
/// « Chargement ». Le nom du fichier vient de la page : une ligne, bornée, sans caractère trompeur.
#[test]
fn dev_ins_307_une_navigation_sans_page_rend_la_page_en_direct() {
    let mut tab = live_tab();
    tab.event(EngineEvent::Frame { png: png(800, 600), ack: 1 });
    let follow = |tab: &mut TabState, url: &str| {
        tab.event(EngineEvent::NavigationRequest { request: "r1".into(), url: url.into(), main_frame: true, redirect: false });
        assert_eq!(tab.snapshot().status, PreviewStatus::Loading);
    };
    follow(&mut tab, "http://127.0.0.1:3000/rapport.csv");
    tab.event(EngineEvent::NoPage { answered: true, kept: true });
    tab.event(EngineEvent::DownloadRefused { name: "rapport\n  \u{202e}vsc.\u{7} csv".into() });
    let s = tab.snapshot();
    assert_eq!((s.status, s.frame_is_stale, s.url.as_str()), (PreviewStatus::Live, false, "http://127.0.0.1:3000/"));
    assert_eq!(s.outcomes, Outcomes { pages: 1, unopened: 1, answered: true, downloads: 1, file: Some("rapport vsc. csv".into()) });
    let long = file_name(&"é".repeat(5_000));
    assert!(long.chars().count() == MAX_FILE_NAME_CHARS && long.ends_with('…'), "{long}");

    // La page suivante n'hérite pas de l'avis ; ce qui s'est passé reste compté.
    follow(&mut tab, "http://127.0.0.1:3000/suite");
    tab.event(EngineEvent::Committed { url: "http://127.0.0.1:3000/suite".into() });
    assert_eq!(tab.snapshot().outcomes, Outcomes { pages: 2, unopened: 1, answered: true, downloads: 1, file: None });

    // Une navigation abandonnée laisse aussi une image à jour.
    let mut tab = live_tab();
    tab.event(EngineEvent::Frame { png: png(800, 600), ack: 1 });
    follow(&mut tab, "http://127.0.0.1:3000/x");
    tab.event(EngineEvent::LoadFailed { url: String::new(), error: "net::ERR_ABORTED".into() });
    assert_eq!((tab.snapshot().status, tab.snapshot().frame_is_stale), (PreviewStatus::Live, false));
}

/// DEV-INS-307 : une première adresse sans page n'est pas « En direct » sur du vide. Une entrée
/// abandonnée avant de partir se dit, jusqu'à la suivante.
#[test]
fn dev_ins_307_une_premiere_adresse_sans_page_n_est_pas_en_direct() {
    let (origin, start) = PreviewOrigin::from_link(&link("a", "http://127.0.0.1:3000/"), "a", NOW).unwrap();
    let mut tab = TabState::new("a".into(), TabId(1), origin, LinkMode::Verified, start, viewport());
    tab.event(EngineEvent::Ready);
    tab.event(EngineEvent::NavigationRequest { request: "r0".into(), url: "http://127.0.0.1:3000/".into(), main_frame: true, redirect: false });
    tab.event(EngineEvent::NoPage { answered: true, kept: false });
    assert_eq!(tab.snapshot().status, PreviewStatus::Frozen(FreezeReason::NoPage));
    tab.event(EngineEvent::LoadFailed { url: String::new(), error: "net::ERR_ABORTED".into() });
    assert_eq!(tab.snapshot().status, PreviewStatus::Frozen(FreezeReason::NoPage), "l'abandon qui suit n'y change rien");
    // Rien à toucher, mais une autre adresse du même serveur reste possible ; c'est elle qui se reprend.
    assert_eq!(tab.input(PreviewInput::Text("x".into())), Err(InputRefusal::Frozen));
    assert_eq!(tab.input(PreviewInput::Navigate("https://exemple.fr/".into())), Err(InputRefusal::Frozen));
    let next = EngineCommand::Navigate("http://127.0.0.1:3000/next".into());
    assert_eq!(tab.input(PreviewInput::Navigate("http://127.0.0.1:3000/next".into())), Ok(vec![next.clone()]));
    assert_eq!(tab.snapshot().status, PreviewStatus::Loading);
    tab.event(EngineEvent::NoPage { answered: true, kept: false });
    assert_eq!(tab.snapshot().url, "http://127.0.0.1:3000/next");
    assert_eq!(tab.resume(), Ok(Resume::Commands(vec![next])));

    let mut tab = live_tab();
    tab.event(EngineEvent::InputDropped(InputRefusal::Moved));
    assert_eq!(tab.snapshot().refusal, Some(InputRefusal::Moved));
    tab.input(PreviewInput::Text("a".into())).unwrap();
    assert_eq!(tab.snapshot().refusal, None);
}
