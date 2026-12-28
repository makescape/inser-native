//! US23 · T113 et T115 : cycle des onglets d'aperçu sur le contrat natif
//! (`inser_core::backend::preview::PreviewHost`) avec le double synthétique [`FakeEngine`]. Aucun
//! navigateur, processus, socket ni réseau : le double vit en mémoire, les profils dans un
//! dossier temporaire neuf.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::{Entity, TestAppContext};
use inser_core::backend::preview::{
    Decision, EngineCapabilities, EngineCommand, EngineEvent, FreezeReason, InputRefusal, NavigationCause, OpenRefusal,
    PreviewHost, PreviewInput, PreviewStatus, Reach, TabSnapshot, UnavailableReason, Viewport,
};
use inser_core::session_panel::servers::{LinkMode, ProcessIdentity, SURVEY_FRESH_MS, Survey, VerifiedLink};
use inser_core::{Core, Paths};

use super::double::{FakeControl, FakeEngine, frame_marker};
use super::*;
use crate::review::tabs::{ReviewTab, ReviewTabs, active_tab};

pub(super) struct Env {
    _dir: tempfile::TempDir,
    _core: Arc<Core>,
    profiles: PathBuf,
    pub(super) engine: FakeControl,
    opened: Rc<RefCell<Vec<String>>>,
}

fn host(caps: EngineCapabilities, profiles: &Path) -> (Arc<PreviewHost>, FakeControl) {
    let (engine, control) = FakeEngine::new(caps);
    (Arc::new(PreviewHost::new(Ok(Arc::new(engine)), profiles.to_path_buf())), control)
}

/// Un `Core` aux dossiers temporaires (son runtime fait tourner l'hôte), l'hôte d'aperçu sur le
/// double, et un ouvreur externe qui enregistre au lieu d'ouvrir.
pub(super) fn setup(cx: &mut TestAppContext, caps: EngineCapabilities) -> Env {
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let core = Arc::new(
        Core::new(Paths { data_dir: Some(dir.path().join("roaming")), local_data_dir: Some(dir.path().join("local")) }).unwrap(),
    );
    let profiles = dir.path().join("profiles");
    let (host, engine) = host(caps, &profiles);
    let opened: Rc<RefCell<Vec<String>>> = Rc::default();
    cx.update(|cx| {
        cx.set_global(inser_ui::core::CoreHandle(core.clone()));
        crate::review::tabs::ReviewTabs::init(cx);
        set_preview_host(cx, Some(host));
        let record = opened.clone();
        set_external_opener(cx, Rc::new(move |url: &str, _: &mut gpui_kit::App| record.borrow_mut().push(url.to_string())));
    });
    Env { _dir: dir, _core: core, profiles, engine, opened }
}

pub(super) fn link(task: &str, port: u16) -> VerifiedLink {
    VerifiedLink {
        url: format!("http://127.0.0.1:{port}/"),
        mode: LinkMode::Verified,
        task_id: task.into(),
        process: Some(ProcessIdentity { pid: u32::from(port), started: 1 }),
        checked_at_ms: crate::now_ms(),
    }
}

pub(super) fn store(cx: &mut TestAppContext) -> Entity<PreviewTabs> {
    cx.update(PreviewTabs::global)
}

fn open(cx: &mut TestAppContext, task: &str, l: VerifiedLink) -> u64 {
    let task = task.to_string();
    cx.update(|cx| open_verified(cx, &task, l))
}

pub(super) fn snap(cx: &mut TestAppContext, id: u64) -> Option<TabSnapshot> {
    store(cx).read_with(cx, |p, _| p.entry(id).and_then(|e| e.snapshot().cloned()))
}

fn phase(cx: &mut TestAppContext, id: u64) -> Option<PreviewPhase> {
    store(cx).read_with(cx, |p, _| p.entry(id).map(|e| e.phase().clone()))
}

fn marker(cx: &mut TestAppContext, id: u64) -> String {
    snap(cx, id).and_then(|s| s.frame).and_then(|f| frame_marker(&f.png)).unwrap_or_default()
}

/// Attend un état publié par le runtime de `Core` (autre fil), borné à [`crate::test_wait::PATIENCE`].
pub(super) fn settle(cx: &mut TestAppContext, what: &str, mut done: impl FnMut(&mut TestAppContext) -> bool) {
    let reached = crate::test_wait::until(Duration::from_millis(10), || {
        cx.run_until_parked();
        done(cx)
    });
    assert!(reached, "délai dépassé : {what}");
}

pub(super) fn live(cx: &mut TestAppContext, id: u64) -> bool {
    snap(cx, id).is_some_and(|s| s.status == PreviewStatus::Live)
}

fn send(cx: &mut TestAppContext, id: u64, input: PreviewInput) -> Result<(), InputRefusal> {
    store(cx).update(cx, |p, cx| p.send(id, input, cx))
}

pub(super) fn tab_of(cx: &mut TestAppContext, id: u64) -> inser_core::backend::preview::TabId {
    snap(cx, id).expect("onglet ouvert").tab
}

fn profile_count(profiles: &Path) -> usize {
    walk(profiles).into_iter().filter(|p| p.join(".inser-preview-profile").exists()).count()
}

#[gpui_kit::test]
fn us79_releve_fidele_ne_reveille_pas_les_apercus(cx: &mut TestAppContext) {
    use inser_core::session_panel::servers::{Observation, Protocol, Provenance};
    let _env = setup(cx, EngineCapabilities::full("fake"));
    // Sans moteur, les seules notifications possibles proviennent du relevé.
    cx.update(|cx| set_preview_host(cx, None));
    let original = link("desk-a", 3000);
    open(cx, "desk-a", original.clone());
    let tabs = store(cx);
    let wakes = cx.update(|cx| cx.new(|cx| {
        cx.observe(&tabs, |wakes: &mut usize, _, _| *wakes += 1).detach();
        0usize
    }));
    let mut survey = Survey {
        host: "local".into(), task_id: original.task_id, taken_at_ms: original.checked_at_ms,
        servers: vec![Observation {
            host: "local".into(), root: "/synth".into(),
            process: original.process.unwrap(), name: "bun".into(),
            address: "127.0.0.1".into(), port: 3000,
            protocol: Protocol::Unknown, provenance: Provenance::OwnFolder,
            ownership: Ownership::Observed, url: Some(original.url), observed_at_ms: original.checked_at_ms,
        }],
        doubtful: Vec::new(), unreadable: 0,
    };
    tabs.update(cx, |p, cx| p.survey_seen(&survey, cx));
    assert_eq!(wakes.read_with(cx, |count, _| *count), 0);
    survey.servers[0].process.started += 1;
    tabs.update(cx, |p, cx| p.survey_seen(&survey, cx));
    assert_eq!(wakes.read_with(cx, |count, _| *count), 1);
}

#[gpui_kit::test]
fn us79_pid_remplace_n_herite_ni_de_la_page_ni_du_profil(cx: &mut TestAppContext) {
    let env = setup(cx, EngineCapabilities::full("fake"));
    let original = link("desk-a", 3000);
    let a = open(cx, "desk-a", original.clone());
    let b = open(cx, "desk-b", link("desk-b", 3001));
    settle(cx, "deux aperçus", |cx| live(cx, a) && live(cx, b));
    let (ta, tb) = (tab_of(cx, a), tab_of(cx, b));
    send(cx, a, PreviewInput::Navigate("http://127.0.0.1:3000/fiche?exemple=1".into())).unwrap();
    settle(cx, "fiche", |cx| live(cx, a) && snap(cx, a).unwrap().url.contains("fiche"));
    let mut replacement = original;
    replacement.process.as_mut().unwrap().started += 1;
    assert_eq!(open(cx, "desk-a", replacement), a);
    settle(cx, "nouvel aperçu A", |cx| live(cx, a));
    assert_ne!(tab_of(cx, a), ta);
    assert_ne!(env.engine.launches_of(ta)[0].profile, env.engine.launches_of(tab_of(cx, a))[0].profile);
    assert!(!snap(cx, a).unwrap().url.contains("fiche"));
    assert_eq!(tab_of(cx, b), tb);
    assert!(live(cx, b));
}

#[gpui_kit::test]
fn us79_reprise_ecarte_le_port_repris_et_les_releves_perimes(cx: &mut TestAppContext) {
    let _env = setup(cx, EngineCapabilities::full("fake"));
    let original = link("desk-a", 3000);
    let a = open(cx, "desk-a", original.clone());
    let b = open(cx, "desk-b", link("desk-b", 3001));
    settle(cx, "aperçus initiaux", |cx| live(cx, a) && live(cx, b));
    let before = tab_of(cx, a);
    let stale = Survey {
        host: "local".into(),
        task_id: original.task_id.clone(),
        taken_at_ms: original.checked_at_ms - 1,
        servers: Vec::new(), doubtful: Vec::new(), unreadable: 0,
    };
    store(cx).update(cx, |p, cx| p.survey_seen(&stale, cx));
    send(cx, a, PreviewInput::Text("avant".into())).unwrap();
    settle(cx, "ancien relevé écarté", |cx| marker(cx, a).contains("|avant|"));
    store(cx).update(cx, |p, cx| p.server_lost("desk-a", cx));
    settle(cx, "A figé", |cx| snap(cx, a).unwrap().frame_is_stale);
    let mut expired = original.clone();
    expired.checked_at_ms -= 1;
    for transient in [Err(Refusal::Gone), Ok(expired)] {
        store(cx).update(cx, |p, cx| {
            p.after_check(a, ServerAction::Resume, transient, cx);
            let entry = p.entry(a).unwrap();
            assert!(entry.server_notice().is_some());
            assert!(!entry.server_replaced(), "une vérification ultérieure reste possible");
        });
    }
    let mut other = original.clone();
    other.process.as_mut().unwrap().pid += 1;
    for refusal in [Err(Refusal::Replaced), Ok(other), Ok(link("desk-b", 3000))] {
        store(cx).update(cx, |p, cx| {
            p.after_check(a, ServerAction::Resume, refusal, cx);
            assert!(p.entry(a).unwrap().server_notice().unwrap().contains("server or its terminal changed"));
        });
        assert!(snap(cx, a).unwrap().frame_is_stale);
        assert!(live(cx, b));
    }
    store(cx).update(cx, |p, cx| p.after_check(a, ServerAction::Resume, Ok(original), cx));
    settle(cx, "retour du même processus", |cx| live(cx, a));
    assert_eq!(tab_of(cx, a), before);
    assert!(live(cx, b));
}

#[gpui_kit::test]
fn us79_aucune_reprise_si_le_terminal_a_disparu(cx: &mut TestAppContext) {
    use crate::harness::{TaskState, TaskView};
    use crate::store::HarnessLink;
    let _env = setup(cx, EngineCapabilities::full("fake"));
    let original = link("desk-a", 3000);
    let a = open(cx, "desk-a", original.clone());
    settle(cx, "A actif", |cx| live(cx, a));
    let agents = cx.update(|cx| {
        let agents = cx.new(|_| {
            let mut s = AgentsStore::empty();
            s.connected = true;
            s.link = HarnessLink::Ready;
            s.tasks.insert("desk-a".into(), TaskView {
                task_id: "desk-a".into(), repo: "/synth".into(), engine: "claude".into(),
                account: None, instance: "claude".into(), isolation: None, state: TaskState::Idle, error: None,
            });
            s
        });
        AgentsStore::set_global(cx, agents.clone());
        agents
    });
    store(cx).update(cx, |p, cx| {
        let terminal = inser_core::session_panel::servers::TerminalOwner { key: 7, pid: 44, not_after_ms: 10 };
        p.entries.get_mut(&a).unwrap().server = Some(ServerBinding {
            store: agents.entity_id(), epoch: agents.read(cx).epoch,
            request: SurveyRequest::for_session("desk-a", Some("/synth"), None, vec![terminal]),
            target: ServerTarget {
                process: original.process.unwrap(),
                address: "127.0.0.1".into(), port: 3000, ownership: Ownership::Terminal { owner: 7 },
            },
        });
        p.server_lost("desk-a", cx);
    });
    settle(cx, "A figé", |cx| snap(cx, a).unwrap().frame_is_stale);
    store(cx).update(cx, |p, cx| {
        p.resume(a, cx).unwrap();
        let entry = p.entry(a).unwrap();
        assert!(entry.recheck.is_none(), "pas de lecture système pour un ancien terminal");
        assert!(entry.server_notice().unwrap().contains("server or its terminal changed"));
        assert!(entry.server_replaced());
        assert!(entry.snapshot().unwrap().frame_is_stale);
        assert!(entry.external_url().is_none());
        p.survey_seen(&Survey {
            host: "local".into(), task_id: original.task_id.clone(), taken_at_ms: crate::now_ms(),
            servers: vec![], doubtful: vec![], unreadable: 0,
        }, cx);
        let entry = p.entry(a).unwrap();
        assert!(entry.server_replaced(), "un relevé vide ne rétablit pas un ancien terminal");
        assert!(entry.notice().is_none());
    });
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            out.push(path.clone());
            out.extend(walk(&path));
        }
    }
    out
}

/// AC-23.1, SC-023 : deux sessions, deux serveurs témoins. Saisie, navigation, retour et taille
/// propres à chaque onglet ; profils distincts ; fermer A laisse B (et son serveur) intact.
#[gpui_kit::test]
fn us23_deux_sessions_navigation_saisie_et_taille_independantes(cx: &mut TestAppContext) {
    let env = setup(cx, EngineCapabilities::full("fake"));
    let a = open(cx, "desk-a", link("desk-a", 3000));
    let b = open(cx, "desk-b", link("desk-b", 3001));
    assert_ne!(a, b);
    // L'ouverture affiche l'onglet dans la colonne de sa session.
    cx.update(|cx| {
        let tabs = ReviewTabs::global(cx);
        assert_eq!(active_tab(&tabs.read(cx).tabs("desk-a")), &ReviewTab::Preview { id: a });
        assert_eq!(active_tab(&tabs.read(cx).tabs("desk-b")), &ReviewTab::Preview { id: b });
    });
    settle(cx, "deux aperçus en direct", |cx| live(cx, a) && live(cx, b));

    // Profils : un dossier vierge par onglet, sous un dossier propre à chaque session.
    let (ta, tb) = (tab_of(cx, a), tab_of(cx, b));
    let (pa, pb) = (env.engine.launches_of(ta)[0].profile.clone(), env.engine.launches_of(tb)[0].profile.clone());
    assert_ne!(pa.parent(), pb.parent());
    assert!(pa.starts_with(&env.profiles) && pb.starts_with(&env.profiles));
    assert_eq!(profile_count(&env.profiles), 2);

    // A : saisie, navigation dans l'origine, retour, taille.
    send(cx, a, PreviewInput::Text("alice".into())).unwrap();
    settle(cx, "saisie de A", |cx| marker(cx, a).contains("|alice|"));
    store(cx).update(cx, |p, cx| p.navigate(a, "/form?step=2", cx)).unwrap();
    settle(cx, "navigation de A", |cx| snap(cx, a).is_some_and(|s| s.url == "http://127.0.0.1:3000/form?step=2" && s.can_go_back));
    settle(cx, "A en direct", |cx| live(cx, a));
    send(cx, a, PreviewInput::Back).unwrap();
    settle(cx, "retour de A", |cx| snap(cx, a).is_some_and(|s| s.url == "http://127.0.0.1:3000/" && s.can_go_forward && s.status == PreviewStatus::Live));
    assert!(marker(cx, a).contains("|alice|"), "la saisie de la première page de A reste à A : {}", marker(cx, a));
    store(cx).update(cx, |p, cx| p.resize(a, Viewport::clamped(640, 480, 200), cx)).unwrap();
    settle(cx, "taille de A", |cx| marker(cx, a).ends_with("|640x480"));

    // B n'a rien vu de tout cela.
    let sb = snap(cx, b).unwrap();
    assert_eq!(sb.url, "http://127.0.0.1:3001/");
    assert!(!sb.can_go_back && !sb.can_go_forward);
    assert_eq!(sb.viewport, DEFAULT_VIEWPORT);
    assert_eq!(marker(cx, b), "|http://127.0.0.1:3001/||1024x768");
    assert!(env.engine.commands(tb).iter().all(|c| !matches!(c, EngineCommand::Text(_) | EngineCommand::Back)));

    // Fermer A libère son moteur et son profil, jamais B ni son serveur.
    store(cx).update(cx, |p, cx| p.close(a, cx));
    settle(cx, "fermeture de A", |cx| env.engine.shutdowns() == vec![ta] && store(cx).read_with(cx, |p, _| p.closing() == 0));
    assert!(phase(cx, a).is_none());
    assert!(!pa.exists() && pb.exists());
    send(cx, b, PreviewInput::Text("bob".into())).unwrap();
    settle(cx, "B toujours interactif", |cx| marker(cx, b).contains("|bob|"));
    assert_eq!(env.engine.live(), vec![tb]);
    assert!(env.opened.borrow().is_empty(), "aucune ouverture externe implicite");
}

/// AC-23.2 : sans moteur (ou moteur incompatible), le panneau refuse et propose l'ouverture
/// externe, identifiée, sur un geste explicite seulement ; un lien non vérifié ne propose rien.
#[gpui_kit::test]
fn us23_moteur_absent_ou_incompatible_propose_l_externe_sans_l_ouvrir(cx: &mut TestAppContext) {
    let env = setup(cx, EngineCapabilities::full("fake"));
    cx.update(|cx| set_preview_host(cx, None));
    let id = open(cx, "desk-a", link("desk-a", 3000));
    let external = inser_core::backend::preview::ExternalOpen { url: "http://127.0.0.1:3000/".into() };
    assert_eq!(phase(cx, id), Some(PreviewPhase::Refused(OpenRefusal::Unavailable { reason: UnavailableReason::NotProvided, external: external.clone() })));
    assert_eq!(store(cx).read_with(cx, |p, _| p.entry(id).unwrap().external().cloned()), Some(external.clone()));
    assert!(env.opened.borrow().is_empty(), "jamais automatique");
    assert_eq!(cx.update(|cx| preview_availability(cx)), Err(UnavailableReason::NotProvided));
    // Geste explicite : une ouverture, identifiée comme externe.
    assert_eq!(store(cx).update(cx, |p, cx| p.open_external(id, cx)), Some(external.url.clone()));
    assert_eq!(*env.opened.borrow(), vec![external.url.clone()]);

    // Moteur sans clavier : même repli, aucun profil créé.
    let mut caps = EngineCapabilities::full("fake");
    caps.keyboard = false;
    let (weak, weak_engine) = host(caps, &env.profiles);
    cx.update(|cx| set_preview_host(cx, Some(weak)));
    assert!(store(cx).update(cx, |p, cx| p.reopen(id, cx)));
    settle(cx, "refus du moteur incompatible", |cx| matches!(phase(cx, id), Some(PreviewPhase::Refused(_))));
    assert!(matches!(
        phase(cx, id),
        Some(PreviewPhase::Refused(OpenRefusal::Unavailable { reason: UnavailableReason::Incompatible(_), .. }))
    ));
    assert!(weak_engine.launches().is_empty());
    assert_eq!(profile_count(&env.profiles), 0);

    // Un lien d'une autre session, périmé ou distant : refusé, sans ouverture externe proposée.
    let other = open(cx, "desk-a", link("desk-b", 3000));
    assert_eq!(phase(cx, other), Some(PreviewPhase::Refused(OpenRefusal::OtherSession)));
    let mut stale = link("desk-a", 3002);
    stale.checked_at_ms -= SURVEY_FRESH_MS + 1;
    let stale = open(cx, "desk-a", stale);
    assert_eq!(phase(cx, stale), Some(PreviewPhase::Refused(OpenRefusal::StaleLink)));
    let mut far = link("desk-a", 3003);
    far.url = "http://192.168.1.2:3003/".into();
    let far = open(cx, "desk-a", far);
    assert_eq!(phase(cx, far), Some(PreviewPhase::Refused(OpenRefusal::NotLocal)));
    for id in [other, stale, far] {
        assert_eq!(store(cx).update(cx, |p, cx| p.open_external(id, cx)), None);
    }
    assert_eq!(env.opened.borrow().len(), 1);
    assert!(env.engine.launches().is_empty());
}

/// AC-23.2 : une navigation hors de l'origine attend une décision ; « rester » ne quitte pas la
/// page, l'ouverture externe n'a lieu qu'une fois, sur décision explicite.
#[gpui_kit::test]
fn us23_origine_externe_demande_une_decision_sans_double_effet(cx: &mut TestAppContext) {
    let env = setup(cx, EngineCapabilities::full("fake"));
    let a = open(cx, "desk-a", link("desk-a", 3000));
    settle(cx, "A en direct", |cx| live(cx, a));
    let ta = tab_of(cx, a);

    store(cx).update(cx, |p, cx| p.navigate(a, "http://example.com/login", cx)).unwrap();
    settle(cx, "décision demandée", |cx| snap(cx, a).is_some_and(|s| s.status == PreviewStatus::Blocked));
    let pending = snap(cx, a).unwrap().pending.unwrap();
    assert_eq!((pending.cause, pending.origin.as_str()), (NavigationCause::Typed, "http://example.com"));
    assert_eq!(send(cx, a, PreviewInput::Text("x".into())), Err(InputRefusal::DecisionPending));
    assert_eq!(store(cx).read_with(cx, |p, _| p.entry(a).unwrap().notice()), Some(InputRefusal::DecisionPending));
    assert_eq!(store(cx).update(cx, |p, cx| p.decide(a, pending.id, Decision::Stay, cx)), Ok(None));
    settle(cx, "rester", |cx| live(cx, a));
    assert_eq!(snap(cx, a).unwrap().url, "http://127.0.0.1:3000/");

    // Une redirection du serveur vers une autre origine.
    env.engine.emit(ta, EngineEvent::NavigationRequest { request: "r-x".into(), url: "http://evil.test/".into(), main_frame: true, redirect: true });
    settle(cx, "redirection suspendue", |cx| snap(cx, a).and_then(|s| s.pending).is_some_and(|p| p.cause == NavigationCause::Redirect));
    let pending = snap(cx, a).unwrap().pending.unwrap();
    let first = store(cx).update(cx, |p, cx| p.decide(a, pending.id, Decision::OpenExternally, cx));
    assert_eq!(first.map(|e| e.map(|e| e.url)), Ok(Some("http://evil.test/".into())));
    assert_eq!(store(cx).update(cx, |p, cx| p.decide(a, pending.id, Decision::OpenExternally, cx)), Err(InputRefusal::StaleDecision));
    settle(cx, "décision appliquée", |cx| live(cx, a));
    assert_eq!(*env.opened.borrow(), vec!["http://evil.test/".to_string()]);
    assert_eq!(env.engine.commands(ta).iter().filter(|c| **c == EngineCommand::Fail("r-x".into())).count(), 1);
    assert_eq!(snap(cx, a).unwrap().url, "http://127.0.0.1:3000/", "l'origine étrangère n'entre jamais dans l'onglet");
}

/// AC-23.3 et T115 : le moteur de A s'arrête, l'image reste et est signalée figée ; B continue ;
/// la reprise explicite relance A avec le même profil, une seule fois. Puis le relevé US22 dit
/// que le serveur de A ne tourne plus : A se fige, B non ; reprise après retour du serveur.
#[gpui_kit::test]
fn us23_perte_du_moteur_et_du_serveur_puis_reprise_du_bon_onglet(cx: &mut TestAppContext) {
    let env = setup(cx, EngineCapabilities::full("fake"));
    let a = open(cx, "desk-a", link("desk-a", 3000));
    let b = open(cx, "desk-b", link("desk-b", 3001));
    settle(cx, "deux aperçus en direct", |cx| live(cx, a) && live(cx, b));
    let (ta, tb) = (tab_of(cx, a), tab_of(cx, b));
    send(cx, a, PreviewInput::Text("alice".into())).unwrap();
    settle(cx, "saisie de A", |cx| marker(cx, a).contains("|alice|"));

    env.engine.kill(ta);
    settle(cx, "A figé", |cx| snap(cx, a).is_some_and(|s| s.status == PreviewStatus::Frozen(FreezeReason::EngineStopped)));
    let frozen = snap(cx, a).unwrap();
    assert!(frozen.frame_is_stale && frame_marker(&frozen.frame.unwrap().png).unwrap().contains("|alice|"));
    assert_eq!(send(cx, a, PreviewInput::Reload), Err(InputRefusal::Frozen));
    assert!(live(cx, b));
    send(cx, b, PreviewInput::Text("bob".into())).unwrap();
    settle(cx, "B interactif", |cx| marker(cx, b).contains("|bob|"));

    store(cx).update(cx, |p, cx| p.resume(a, cx)).unwrap();
    settle(cx, "A repris", |cx| live(cx, a) && snap(cx, a).is_some_and(|s| !s.frame_is_stale));
    let relaunched = env.engine.launches_of(ta);
    assert_eq!(relaunched.len(), 2);
    assert_eq!(relaunched[0].profile, relaunched[1].profile, "même profil : la session garde ses données");
    assert_eq!(store(cx).update(cx, |p, cx| p.resume(a, cx)), Err(InputRefusal::NotFrozen));
    assert_eq!(env.engine.launches_of(tb).len(), 1);

    // Le relevé US22 ne contient plus le serveur de A (processus 3000) : A se fige, pas B.
    env.engine.set_down("http://127.0.0.1:3000", true);
    let survey = |task: &str| Survey { host: "local".into(), task_id: task.into(), taken_at_ms: crate::now_ms(), servers: vec![], doubtful: vec![], unreadable: 0 };
    store(cx).update(cx, |p, cx| p.survey_seen(&survey("desk-a"), cx));
    settle(cx, "A figé par le serveur", |cx| {
        snap(cx, a).is_some_and(|s| matches!(s.status, PreviewStatus::Frozen(FreezeReason::ServerUnreachable(_))) && s.frame_is_stale)
    });
    assert!(live(cx, b));
    // Reprise tant que le serveur est arrêté : la page échoue et reste figée, sans relancer le moteur.
    let before = snap(cx, a).unwrap().generation;
    store(cx).update(cx, |p, cx| p.resume(a, cx)).unwrap();
    settle(cx, "toujours figé", |cx| {
        snap(cx, a).is_some_and(|s| s.generation > before && matches!(s.status, PreviewStatus::Frozen(FreezeReason::ServerUnreachable(_))))
    });
    env.engine.set_down("http://127.0.0.1:3000", false);
    let generation = snap(cx, a).unwrap().generation;
    store(cx).update(cx, |p, cx| p.resume(a, cx)).unwrap();
    settle(cx, "A repris après le serveur", |cx| live(cx, a) && snap(cx, a).is_some_and(|s| s.generation > generation));
    assert_eq!(env.engine.launches_of(ta).len(), 2, "le serveur revenu, le moteur n'est pas relancé");
    assert!(env.engine.shutdowns().iter().all(|t| *t == ta));
}

/// Hôte remplacé ou désactivé par `inser-app` : les onglets de l'ancien hôte sont fermés (leurs
/// moteurs libérés), réouvrables explicitement ; une ouverture devenue sans objet est libérée.
#[gpui_kit::test]
fn us23_hote_remplace_ou_desactive_et_ouverture_perimee(cx: &mut TestAppContext) {
    let env = setup(cx, EngineCapabilities::full("fake"));
    let a = open(cx, "desk-a", link("desk-a", 3000));
    settle(cx, "A en direct", |cx| live(cx, a));
    let ta = tab_of(cx, a);

    cx.update(|cx| set_preview_host(cx, None));
    assert_eq!(phase(cx, a), Some(PreviewPhase::Closed(CloseReason::HostChanged)));
    settle(cx, "moteur de A libéré", |cx| env.engine.shutdowns() == vec![ta] && store(cx).read_with(cx, |p, _| p.closing() == 0));
    assert_eq!(profile_count(&env.profiles), 0);
    assert_eq!(send(cx, a, PreviewInput::Reload), Err(InputRefusal::Closed));
    // Réouverture explicite, sans hôte : le repli externe.
    assert!(store(cx).update(cx, |p, cx| p.reopen(a, cx)));
    assert!(matches!(phase(cx, a), Some(PreviewPhase::Refused(OpenRefusal::Unavailable { reason: UnavailableReason::NotProvided, .. }))));

    // Nouvel hôte : la réouverture reprend le même onglet de la colonne.
    let (next, next_engine) = host(EngineCapabilities::full("fake-2"), &env.profiles);
    cx.update(|cx| set_preview_host(cx, Some(next)));
    assert!(store(cx).update(cx, |p, cx| p.reopen(a, cx)));
    settle(cx, "A rouvert", |cx| live(cx, a));
    assert_eq!(next_engine.launches().len(), 1);
    cx.update(|cx| assert_eq!(active_tab(&ReviewTabs::global(cx).read(cx).tabs("desk-a")), &ReviewTab::Preview { id: a }));

    // Une ouverture fermée avant sa réponse : la poignée tardive est libérée aussitôt.
    let b = open(cx, "desk-b", link("desk-b", 3001));
    store(cx).update(cx, |p, cx| p.close(b, cx));
    settle(cx, "ouverture périmée libérée", |cx| {
        next_engine.launches().len() == 2 && next_engine.live().len() == 1 && store(cx).read_with(cx, |p, _| p.closing() == 0)
    });
    assert!(phase(cx, b).is_none());
    assert_eq!(next_engine.live(), vec![tab_of(cx, a)]);
}

/// Changements d'onglet et réconciliation : premier plan pour l'onglet montré seulement ; un
/// onglet disparu du jeu (fermé ailleurs, session supprimée) libère son moteur.
#[gpui_kit::test]
fn us23_premier_plan_et_reconciliation_des_onglets(cx: &mut TestAppContext) {
    let env = setup(cx, EngineCapabilities::full("fake"));
    let a = open(cx, "desk-a", link("desk-a", 3000));
    let a2 = open(cx, "desk-a", link("desk-a", 3002));
    let b = open(cx, "desk-b", link("desk-b", 3001));
    settle(cx, "trois aperçus", |cx| live(cx, a) && live(cx, a2) && live(cx, b));
    let (ta, ta2, tb) = (tab_of(cx, a), tab_of(cx, a2), tab_of(cx, b));
    // Rouvrir la même origine vivante montre l'onglet existant, sans second moteur.
    assert_eq!(open(cx, "desk-a", link("desk-a", 3000)), a);
    assert_eq!(env.engine.launches_of(ta).len(), 1);

    // Le panneau 1 montre A2 : A passe en arrière-plan ; B, que personne ne regarde, ne change pas.
    store(cx).update(cx, |p, cx| p.show_in(1, Some(("desk-a".into(), Some(a2))), cx));
    settle(cx, "A en arrière-plan", |cx| snap(cx, a).is_some_and(|s| !s.focus.foreground));
    assert!(env.engine.commands(ta).contains(&EngineCommand::Foreground(false)));
    assert!(!env.engine.commands(ta2).contains(&EngineCommand::Foreground(false)));
    assert!(!env.engine.commands(tb).contains(&EngineCommand::Foreground(false)));
    // Un second panneau (fenêtre détachée) montre aussi A2, puis le premier passe aux
    // Changements : A2 reste au premier plan tant qu'un panneau le montre.
    store(cx).update(cx, |p, cx| {
        p.show_in(2, Some(("desk-a".into(), Some(a2))), cx);
        p.show_in(1, Some(("desk-a".into(), None)), cx);
    });
    cx.run_until_parked();
    assert!(store(cx).read_with(cx, |p, _| p.entry(a2).unwrap().foreground()));
    // Fenêtre fermée : plus personne ne montre A2.
    store(cx).update(cx, |p, cx| p.show_in(2, None, cx));
    settle(cx, "A2 en arrière-plan", |cx| snap(cx, a2).is_some_and(|s| !s.focus.foreground));
    // Le panneau 1 revient sur A : A repart, avec ses images.
    store(cx).update(cx, |p, cx| p.show_in(1, Some(("desk-a".into(), Some(a))), cx));
    settle(cx, "A au premier plan", |cx| snap(cx, a).is_some_and(|s| s.focus.foreground && !s.frame_is_stale));
    assert_eq!(env.engine.commands(ta).last(), Some(&EngineCommand::AckFrame(1)));

    store(cx).update(cx, |p, cx| p.reconcile(|_, id| id != a2, cx));
    settle(cx, "A2 libéré", |cx| env.engine.shutdowns() == vec![ta2] && store(cx).read_with(cx, |p, _| p.closing() == 0));
    store(cx).update(cx, |p, cx| p.reconcile(|task, _| task != "desk-b", cx));
    settle(cx, "B libéré", |cx| env.engine.shutdowns() == vec![ta2, tb] && store(cx).read_with(cx, |p, _| p.closing() == 0));
    assert_eq!(env.engine.live(), vec![ta]);
    assert!(phase(cx, b).is_none() && phase(cx, a2).is_none());
    assert_eq!(store(cx).read_with(cx, |p, _| p.tabs_of("desk-a")), vec![a]);
}

#[test]
fn us23_adresse_saisie_relative_ou_complete() {
    assert_eq!(address_target("/form?x=1", "http://127.0.0.1:3000"), Some("http://127.0.0.1:3000/form?x=1".into()));
    assert_eq!(address_target("  http://127.0.0.1:3000/a ", "http://127.0.0.1:3000"), Some("http://127.0.0.1:3000/a".into()));
    assert_eq!(address_target("localhost:5173/app", "http://127.0.0.1:3000"), Some("http://localhost:5173/app".into()));
    assert_eq!(address_target("   ", "http://127.0.0.1:3000"), None);
}

/// US24 · reprise et retrait : la preuve suit son onglet. Après arrêt du moteur et reprise, la
/// nouvelle navigation est signalée ; pendant un enregistrement la saisie est refusée et un hôte
/// remplacé rend la prise incomplète ; fermer l'onglet libère la preuve. Sans capacité de
/// sélection, le mode sélection est refusé.
#[gpui_kit::test]
fn us24_preuve_liee_a_l_onglet_reprise_et_fermeture(cx: &mut TestAppContext) {
    use crate::thread::images::capture::Destination;
    use inser_core::backend::preview::proof::{ClipEnd, DriftCause};

    let env = setup(cx, EngineCapabilities::full("fake").with_proof(true, true));
    let id = open(cx, "desk-a", link("desk-a", 3000));
    settle(cx, "en direct avec image", |cx| live(cx, id) && snap(cx, id).is_some_and(|s| s.frame.is_some() && !s.frame_is_stale));
    let dest = Destination { host: "local".into(), profile: String::new(), task: "desk-a".into(), draft_version: 0 };
    let proof = |cx: &mut TestAppContext| store(cx).read_with(cx, |p, _| p.entry(id).and_then(|e| e.proof().cloned()));

    store(cx).update(cx, |p, cx| p.start_capture(id, dest.clone(), cx)).unwrap();
    assert!(proof(cx).unwrap().shot().is_some());
    env.engine.kill(tab_of(cx, id));
    settle(cx, "figé", |cx| matches!(snap(cx, id).map(|s| s.status), Some(PreviewStatus::Frozen(_))));
    assert_eq!(proof(cx).unwrap().drift(), None, "la capture d'avant l'arrêt reste valable");
    store(cx).update(cx, |p, cx| p.resume(id, cx)).unwrap();
    settle(cx, "repris", |cx| live(cx, id));
    assert_eq!(proof(cx).unwrap().drift(), Some(DriftCause::Navigated));

    store(cx).update(cx, |p, cx| p.start_record(id, dest.clone(), cx)).unwrap();
    assert!(store(cx).read_with(cx, |p, _| p.entry(id).unwrap().recording()));
    assert_eq!(send(cx, id, PreviewInput::Text("x".into())), Err(InputRefusal::Recording));
    assert_eq!(send(cx, id, PreviewInput::Key { key: inser_core::backend::preview::Key::Enter, modifiers: Default::default() }), Err(InputRefusal::Recording));
    cx.run_until_parked();
    assert!(!env.engine.commands(tab_of(cx, id)).iter().any(|c| matches!(c, EngineCommand::Text(_))));
    let (other, _) = host(EngineCapabilities::full("fake").with_proof(true, true), &env.profiles);
    cx.update(|cx| set_preview_host(cx, Some(other)));
    let p = proof(cx).unwrap();
    assert_eq!(p.clip().unwrap().end(), Some(ClipEnd::Closed));
    assert_eq!(*p.stage(), proof::ProofStage::Review);
    assert!(!store(cx).read_with(cx, |p, _| p.entry(id).unwrap().recording()));

    store(cx).update(cx, |p, cx| p.close(id, cx));
    assert!(store(cx).read_with(cx, |p, _| p.entry(id).is_none()));

    // Moteur sans sélection : refus explicite, aucune commande de sélection.
    let (plain, plain_engine) = host(EngineCapabilities::full("réel"), &env.profiles);
    cx.update(|cx| set_preview_host(cx, Some(plain)));
    let id = open(cx, "desk-a", link("desk-a", 3001));
    settle(cx, "en direct", |cx| live(cx, id));
    assert_eq!(store(cx).update(cx, |p, cx| p.start_pick(id, dest.clone(), cx)), Err(proof::StartRefusal::Unsupported));
    assert_eq!(store(cx).update(cx, |p, cx| p.pick_at(id, 5.0, 5.0, cx)), Err(InputRefusal::Busy));
    assert!(!plain_engine.commands(tab_of(cx, id)).iter().any(|c| matches!(c, EngineCommand::Pick { .. })));
}

#[cfg(target_os = "macos")]
#[gpui_kit::test]
fn us79_moteur_effacement_garde_la_preuve_et_le_processus(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt;
    let env = setup(cx, EngineCapabilities::full("fake").with_proof(true, true));
    let path = env._dir.path().join("chrome-headless-shell");
    std::fs::write(&path, "inerte").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    let settings = cx.update(|cx| {
        crate::persist::set_storage(cx, crate::persist::Storage::memory());
        settings::install(cx, settings::Source::Profile, vec![])
    });
    settings.update(cx, |s, cx| s.save(Some(&path), cx)).unwrap();
    let id = open(cx, "desk-a", link("desk-a", 3000));
    settle(cx, "en direct", |cx| live(cx, id) && snap(cx, id).is_some_and(|s| s.frame.is_some()));
    let dest = Destination { host: "local".into(), profile: String::new(), task: "desk-a".into(), draft_version: 0 };
    store(cx).update(cx, |p, cx| p.start_capture(id, dest, cx)).unwrap();
    settings.update(cx, |s, cx| s.save(None, cx)).unwrap();
    assert_eq!(cx.update(|cx| preview_availability(cx)), Err(UnavailableReason::NotProvided));
    assert!(cx.update(|cx| proof_offer(cx)).is_some());
    assert!(store(cx).read_with(cx, |p, _| p.entry(id).unwrap().proof().unwrap().shot().is_some()));
    assert!(live(cx, id));
    assert_eq!(env.engine.launches().len(), 1);
    assert!(env.engine.shutdowns().is_empty());
    store(cx).update(cx, |p, cx| p.close(id, cx));
}

#[cfg(target_os = "macos")]
#[gpui_kit::test]
async fn us79_moteur_reprise_du_profil_sans_perdre_la_capture(cx: &mut TestAppContext) {
    use crate::harness::{HarnessClient, mock::{MockHarness, MockOptions}, set_harness_client};
    use crate::persist::imports::{AdoptOutcome, ImportPlan, run_import};
    use std::os::unix::fs::PermissionsExt;
    use inser_core::backend::preview::launch::TrustedExecutable;
    let caps = EngineCapabilities::full("fake").with_proof(true, true);
    let env = setup(cx, caps.clone());
    let inert = |name| {
        let dir = env._dir.path().join(name);
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("chrome-headless-shell");
        std::fs::write(&path, "inerte").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    };
    let a = inert("a");
    let b = inert("b");
    let mock = MockHarness::new(MockOptions::instant());
    let settings = cx.update(|cx| {
        set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
        crate::persist::set_storage(cx, crate::persist::Storage::memory());
        settings::install(cx, settings::Source::Profile, vec![])
    });
    let agents = cx.update(AgentsStore::global);
    agents.update(cx, |s, cx| s.connect(cx)).await;
    settings.update(cx, |s, cx| s.save(Some(&a), cx)).unwrap();
    let source = settings.read_with(cx, |s, _| s.engine_source());
    let (mut fake, control) = FakeEngine::new(caps);
    fake.launch_identity = Some((source.clone(), TrustedExecutable::validate(&a, &[]).unwrap()));
    let host = PreviewHost::new(Ok(Arc::new(fake)), env.profiles.clone());
    cx.update(|cx| set_preview_host(cx, Some(Arc::new(host))));
    let id = open(cx, "desk-a", link("desk-a", 3000));
    settle(cx, "en direct", |cx| live(cx, id) && snap(cx, id).is_some_and(|s| s.frame.is_some()));
    let tab = tab_of(cx, id);
    let dest = Destination { host: "local".into(), profile: String::new(), task: "desk-a".into(), draft_version: 0 };
    store(cx).update(cx, |p, cx| p.start_capture(id, dest.clone(), cx)).unwrap();
    settings.update(cx, |s, cx| s.save(Some(&b), cx)).unwrap();
    let project = a.parent().unwrap().to_str().unwrap();
    agents.update(cx, |s, cx| s.add_project(project, cx));
    source.check().unwrap();
    // Montrer la même origine puis actualiser ne doit pas contourner le contrôle de A.
    let initial = control.commands(tab);
    assert_eq!(open(cx, "desk-a", link("desk-a", 3000)), id);
    settle(cx, "réutilisation refusée", |cx| {
        matches!(snap(cx, id).unwrap().status, PreviewStatus::Frozen(FreezeReason::ResumeRefused(ref reason))
            if reason.contains("the engine cannot come from a project or session folder"))
    });
    assert_eq!(send(cx, id, PreviewInput::Reload), Err(InputRefusal::Frozen));
    assert_eq!(control.commands(tab), initial, "aucune actualisation de A");
    assert!(store(cx).read_with(cx, |p, _| p.entry(id).unwrap().proof().unwrap().shot().is_some()));
    agents.update(cx, |s, cx| s.forget_project(Some(project), cx));
    store(cx).update(cx, |p, cx| p.resume(id, cx)).unwrap();
    settle(cx, "A autorisé à nouveau", |cx| live(cx, id));
    send(cx, id, PreviewInput::Reload).unwrap();
    settle(cx, "actualisation admise", |cx| control.commands(tab).contains(&EngineCommand::Reload) && live(cx, id));
    agents.update(cx, |s, cx| s.add_project(project, cx));
    store(cx).update(cx, |p, cx| p.server_lost("desk-a", cx));
    settle(cx, "serveur perdu", |cx| snap(cx, id).is_some_and(|s| s.frame_is_stale));
    let before = control.commands(tab);
    store(cx).update(cx, |p, cx| p.resume(id, cx)).unwrap();
    settle(cx, "reprise refusée", |cx| matches!(snap(cx, id).unwrap().status, PreviewStatus::Frozen(FreezeReason::ResumeRefused(_))));
    assert_eq!(control.commands(tab), before);
    assert!(store(cx).read_with(cx, |p, _| p.entry(id).unwrap().proof().unwrap().shot().is_some()));
    agents.update(cx, |s, cx| s.forget_project(Some(project), cx));
    settings.update(cx, |s, cx| s.save(None, cx)).unwrap();
    assert_eq!(source.check(), Err(UnavailableReason::NotProvided));
    store(cx).update(cx, |p, cx| p.resume(id, cx)).unwrap();
    settle(cx, "A repris malgré le choix effacé", |cx| live(cx, id));
    assert_eq!(control.launches().len(), 1);
    assert!(control.shutdowns().is_empty() && env.opened.borrow().is_empty());
    assert!(store(cx).read_with(cx, |p, _| p.entry(id).unwrap().proof().unwrap().shot().is_some()));

    // Une navigation spontanée du document principal est refusée après sélection.
    settle(cx, "nouvelle image de A", |cx| !snap(cx, id).unwrap().frame_is_stale);
    control.set_element(Some(inser_core::backend::preview::RawElement {
        tag: "BUTTON".into(), role: Some("button".into()), name: Some("Save".into()), x: 40.0, y: 40.0, width: 30.0, height: 20.0,
    }));
    store(cx).update(cx, |p, cx| p.start_pick(id, dest.clone(), cx)).unwrap();
    store(cx).update(cx, |p, cx| p.pick_at(id, 50.0, 50.0, cx)).unwrap();
    settle(cx, "élément capturé", |cx| store(cx).read_with(cx, |p, _| {
        p.entry(id).unwrap().proof().unwrap().element_rect().is_some()
    }));
    let still = store(cx).update(cx, |p, cx| p.update_proof(id, |proof| proof.request_still(), cx)).unwrap();
    send(cx, id, PreviewInput::Capture { id: still }).unwrap();
    settle(cx, "image vérifiée", |cx| store(cx).read_with(cx, |p, _| {
        p.entry(id).unwrap().proof().unwrap().shot().is_some_and(|shot| shot.verified)
    }));
    agents.update(cx, |s, cx| s.add_project(project, cx));
    control.emit(tab, EngineEvent::NavigationRequest {
        request: "lien".into(), url: "http://127.0.0.1:3000/page".into(), main_frame: true, redirect: false,
    });
    settle(cx, "lien refusé", |cx| matches!(snap(cx, id).unwrap().status, PreviewStatus::Frozen(FreezeReason::ResumeRefused(_))));
    assert!(control.commands(tab).contains(&EngineCommand::Fail("lien".into())));
    store(cx).update(cx, |p, cx| p.update_proof(id, |proof| {
        assert_eq!(proof.drift(), None);
        proof.confirm_destination(dest.clone());
        assert!(proof.prepare_for_draft(&dest, crate::compose::attachments::web_proof::MediaSupport { clip: false }).is_ok());
    }, cx)).unwrap();
    agents.update(cx, |s, cx| s.forget_project(Some(project), cx));
    store(cx).update(cx, |p, cx| p.resume(id, cx)).unwrap();
    settle(cx, "A repris après le lien", |cx| live(cx, id));

    // A reste soumis aux décisions de son profil, même si B est sélectionné au retour du lien.
    agents.update(cx, |s, cx| s.connect(cx)).await;
    settings.update(cx, |s, cx| s.save(Some(&b), cx)).unwrap();
    // Deux clients du même profil. Pendant la lecture vide de A, l'autre
    // découvre une interdiction. Seule une nouvelle lecture peut la lever.
    let other = cx.update(|cx| {
        let disk = crate::persist::storage(cx);
        cx.new(|_| AgentsStore::from_storage(&disk))
    });
    other.update(cx, |s, cx| s.connect(cx)).await;
    let (send, receive) = futures::channel::oneshot::channel();
    let waiting = parking_lot::Mutex::new(Some(receive));
    mock.set_override("harness_trusted_projects", Some(Arc::new(move |_, _| {
        let pending = waiting.lock().take().unwrap();
        Box::pin(async move { pending.await.unwrap() })
    })));
    let late = agents.update(cx, |s, cx| s.load_trust(true, cx));
    cx.run_until_parked();
    let list = serde_json::json!([{"project":project,"state":"trusted","present":true}]);
    mock.set_override("harness_trusted_projects", Some(Arc::new(move |_, _| Box::pin(std::future::ready(Ok(list.clone()))))));
    other.update(cx, |s, cx| s.load_trust(true, cx)).await;
    send.send(Ok(serde_json::json!([]))).unwrap();
    late.await;
    assert!(source.check().is_err());
    agents.update(cx, |s, cx| s.load_trust(false, cx)).await;
    source.check().expect("B est utilisable après relecture");
    assert!(settings.update(cx, |s, cx| s.save(Some(&a), cx)).is_err());
    assert!(store(cx).read_with(cx, |p, _| p.entry(id).unwrap().proof().unwrap().shot().is_some()));
    other.update(cx, |s, cx| s.disconnect(cx));
    agents.update(cx, |s, cx| s.lose("arrêt".into(), None, cx));
    agents.update(cx, |s, cx| s.connect(cx)).await;
    source.check().expect("B est utilisable");
    store(cx).update(cx, |p, cx| p.server_lost("desk-a", cx));
    settle(cx, "A figé", |cx| snap(cx, id).is_some_and(|s| s.frame_is_stale));
    let before = control.commands(tab);
    store(cx).update(cx, |p, cx| p.resume(id, cx)).unwrap();
    settle(cx, "A interdit après reconnexion", |cx| matches!(snap(cx, id).unwrap().status, PreviewStatus::Frozen(FreezeReason::ResumeRefused(_))));
    assert_eq!(control.commands(tab), before);
    assert!(store(cx).read_with(cx, |p, _| p.entry(id).unwrap().proof().unwrap().shot().is_some()));
    mock.set_override("harness_trusted_projects", Some(Arc::new(|_, _| Box::pin(std::future::ready(Ok(serde_json::json!([])))))));
    agents.update(cx, |s, cx| s.load_trust(true, cx)).await;
    store(cx).update(cx, |p, cx| p.resume(id, cx)).unwrap();
    settle(cx, "A repris après relecture", |cx| live(cx, id));
    assert_eq!(control.launches().len(), 1);

    // Une fois A arrêté, sa relance est soumise aux copies adoptées même hors ligne.
    settings.update(cx, |s, cx| s.save(Some(&a), cx)).unwrap();
    let plan = ImportPlan {
        profile: agents.read_with(cx, |s, _| s.draft_profile()),
        sources: vec![], remaps: vec![], keep: vec![], adopt: vec![project.into()],
    };
    let report = run_import(&cx.update(|cx| crate::persist::storage(cx)), &plan, &mut |_| true);
    assert_eq!(report.adopted, vec![(project.into(), AdoptOutcome::Adopted)]);
    agents.update(cx, |s, cx| s.lose("arrêt".into(), None, cx));
    control.kill(tab);
    settle(cx, "processus arrêté", |cx| matches!(snap(cx, id).unwrap().status, PreviewStatus::Frozen(FreezeReason::EngineStopped)));
    store(cx).update(cx, |p, cx| p.resume(id, cx)).unwrap();
    settle(cx, "relance refusée", |cx| matches!(snap(cx, id).unwrap().status, PreviewStatus::Frozen(FreezeReason::StartFailed(_))));
    assert_eq!(control.launches().len(), 1);
    assert!(store(cx).read_with(cx, |p, _| p.entry(id).unwrap().proof().unwrap().shot().is_some()));
    agents.update(cx, |s, cx| s.connect(cx)).await;
    assert!(agents.read_with(cx, |s, _| s.preview.ready(s)));
    assert_eq!(source.check(), Err(UnavailableReason::NotTrusted("the engine cannot come from a project or session folder".into())));
    settings.update(cx, |s, cx| s.save(Some(&b), cx)).unwrap();
    source.check().expect("moteur B extérieur");
    assert!(env.opened.borrow().is_empty());
    store(cx).update(cx, |p, cx| p.close(id, cx));
}

/// DEV-INS-323 : l'avis nomme les sites bloqués, se masque sans rien autoriser, revient pour un
/// nouveau site ; l'accord relance une fois le moteur de ce seul onglet et finit avec lui.
#[gpui_kit::test]
fn dev_ins_323_sites_bloques_puis_autorises_pour_un_onglet(cx: &mut TestAppContext) {
    let env = setup(cx, EngineCapabilities::full("fake"));
    let a = open(cx, "desk-a", link("desk-a", 3000));
    let b = open(cx, "desk-b", link("desk-b", 3001));
    settle(cx, "deux aperçus en direct", |cx| live(cx, a) && live(cx, b));
    let (ta, tb) = (tab_of(cx, a), tab_of(cx, b));
    let notice = |cx: &mut TestAppContext, id| store(cx).read_with(cx, |p, _| p.entry(id).unwrap().outside_notice());
    let ask = |host: &str| env.engine.emit(ta, EngineEvent::HostRequested(host.into(), 443));
    let blocked = |cx: &mut TestAppContext, n: usize| settle(cx, "site signalé", |cx| snap(cx, a).unwrap().outside.blocked.len() == n);

    for host in ["localhost", "127.0.0.1", "[::1]", "api.localhost", "un.invalid", "un.invalid"] {
        ask(host);
    }
    blocked(cx, 1);
    assert_eq!(notice(cx, a).as_deref(), Some("Blocked: this page tried to reach un.invalid."));
    assert_eq!(notice(cx, b), None);
    store(cx).update(cx, |p, cx| p.dismiss_outside(a, cx));
    assert_eq!(notice(cx, a), None);
    assert!(!snap(cx, a).unwrap().outside.allowed, "masquer n'autorise rien");
    ask("deux.invalid");
    blocked(cx, 2);
    assert_eq!(notice(cx, a).as_deref(), Some("Blocked: this page tried to reach deux.invalid and 1 other site."));

    assert_eq!(store(cx).update(cx, |p, cx| p.allow_outside(a, cx)), Ok(()));
    let _ = store(cx).update(cx, |p, cx| p.allow_outside(a, cx));
    settle(cx, "relancé avec l'accord", |cx| live(cx, a) && snap(cx, a).unwrap().outside.allowed);
    let reach: Vec<Reach> = env.engine.launches_of(ta).into_iter().map(|l| l.reach).collect();
    assert_eq!(reach, vec![Reach::Local("127.0.0.1".into()), Reach::Anywhere]);
    assert_eq!(env.engine.launches_of(tb).len(), 1);
    assert_eq!((notice(cx, a), snap(cx, a).unwrap().url.as_str()), (None, "http://127.0.0.1:3000/"));

    // Fermé puis rouvert : un nouvel onglet n'hérite pas de l'accord.
    store(cx).update(cx, |p, cx| p.close(a, cx));
    let again = open(cx, "desk-a", link("desk-a", 3000));
    settle(cx, "rouvert", |cx| live(cx, again));
    let tab = tab_of(cx, again);
    assert_eq!(env.engine.launches_of(tab)[0].reach, Reach::Local("127.0.0.1".into()));
}
