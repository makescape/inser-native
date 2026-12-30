//! L'hôte de cette fenêtre, sur un vrai socket, face à un appareil d'un autre profil. Le daemon est
//! simulé et répond comme le Kernel, puis comme Bash ; les deux vrais daemons se jouent dans l'app
//! (`docs/rattachement-agents.md`).

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use futures::FutureExt as _;
use gpui_kit::{Entity, TestAppContext};
use inser_core::harness::attachment::link::code::ThreadLink;
use inser_core::harness::attachment::link::device::Device;
use inser_core::harness::attachment::link::host::{Folder, answering, reading, sending};
use inser_core::harness::attachment::link::reader::Reader;
use inser_core::harness::attachment::link::system_clock;
use inser_core::harness::attachment::{ClientKind, Code};
use inser_core::harness::mobile::ResolvedBy;
use serde_json::{Value, json};

use super::*;
use crate::compose::storage::{LocalStore, set_local_store};
use crate::harness::mock::{MockHarness, MockOptions};
use crate::harness::roots::CardRoot;
use crate::harness::{Card, HarnessClient, PermissionMode, RequestKind, SessionProtocols, Scope, TaskState, TaskView, set_harness_client};
use crate::persist::{Storage, set_storage};
use crate::store::HarnessLink;
use crate::harness::AnswerDecision;

const A: &str = "desk-1795940000000-aaaaaa";
const HOUR: i64 = 3_600_000;

struct Bed {
    base: tempfile::TempDir,
    store: Entity<AgentsStore>,
    nearby: Entity<Nearby>,
    mock: MockHarness,
    /// Réponses que le daemon a vraiment prises.
    taken: Arc<AtomicUsize>,
}

fn row(role: &str, turn: u32, text: &str) -> Value {
    json!({ "role": role, "turn": turn, "content": [{ "type": "text", "text": text }] })
}

/// Le Kernel numérote et date ses entrées ; Bash rend un simple tableau.
fn transcript(bash: bool, mut rows: Vec<Value>) -> Value {
    for (i, row) in rows.iter_mut().enumerate().filter(|_| !bash) {
        row["seq"] = json!(i as i64 * 10 + 3);
        row["tsMs"] = json!(1_000 + i);
    }
    Value::Array(rows)
}

fn card(id: &str) -> Card {
    Card {
        root: None,
        id: id.into(),
        task_id: A.into(),
        turn: 1,
        kind: RequestKind::Tool,
        name: "run_code".into(),
        summary: "Lancer les tests".into(),
        input: json!({ "code": "cargo test" }),
        groupable: true,
        taint: None,
        secret_request: None,
    }
}

impl Bed {
    /// Une fenêtre reliée à un daemon qui répond comme `bash` ou comme le Kernel.
    fn new(bash: bool, cx: &mut TestAppContext) -> Self {
        cx.executor().allow_parking();
        let base = tempfile::tempdir().unwrap();
        let mock = MockHarness::new(MockOptions::instant());
        let taken = Arc::new(AtomicUsize::new(0));
        mock.set_override("harness_transcript", Some(Arc::new(move |_, _| {
            let rows = transcript(bash, vec![row("user", 1, "Lis le guide"), row("assistant", 1, "Lu")]);
            async move { Ok(rows) }.boxed()
        })));
        mock.set_override("harness_journal", Some(Arc::new(|_, _| async { Ok(json!([])) }.boxed())));
        mock.set_override("harness_card_payload", Some(Arc::new(|_, _| {
            async { Ok(json!({ "payload": "{\"code\":\"cargo test\"}", "truncated": false })) }.boxed()
        })));
        // Comme les deux daemons : une carte ne prend qu'une réponse.
        let count = taken.clone();
        let refusal = if bash { "Bash approval already handled or unknown" } else { "card already handled or unknown" };
        mock.set_override("harness_answer", Some(Arc::new(move |_, _| {
            let first = count.fetch_add(1, Ordering::SeqCst) == 0;
            if !first {
                count.fetch_sub(1, Ordering::SeqCst);
            }
            async move { if first { Ok(Value::Null) } else { Err(refusal.to_owned()) } }.boxed()
        })));
        let store = cx.update(|cx| {
            set_storage(cx, Storage::memory());
            set_local_store(cx, LocalStore::memory());
            set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                s.link = HarnessLink::Ready;
                s.connected = true;
                s.bash = bash;
                s.card_payload_protocol = Some(1);
                s.tasks.insert(A.into(), TaskView {
                    task_id: A.into(),
                    repo: "/Users/moi/Projets/paie".into(),
                    engine: "claude".into(),
                    account: None,
                    instance: "claude".into(),
                    isolation: None,
                    state: TaskState::Idle,
                    error: None,
                });
                s
            });
            AgentsStore::set_global(cx, store.clone());
            store
        });
        let profile = base.path().join("hote");
        let nearby = cx.update(|cx| cx.new(|cx| Nearby::new(Some(profile), cx)));
        Self { base, store, nearby, mock, taken }
    }

    /// Fait tourner l'interface pendant qu'un autre fil d'exécution travaille.
    fn pump<T>(&self, cx: &mut TestAppContext, mut done: impl FnMut(&mut TestAppContext) -> Option<T>) -> T {
        let until = Instant::now() + Duration::from_secs(30);
        loop {
            cx.run_until_parked();
            cx.executor().advance_clock(Duration::from_millis(20));
            if let Some(value) = done(cx) {
                return value;
            }
            assert!(Instant::now() < until, "délai dépassé");
            std::thread::sleep(Duration::from_millis(3));
        }
    }

    /// Exécute `work` ailleurs, comme le ferait un autre processus, sans arrêter l'interface.
    fn elsewhere<T: Send + 'static>(&self, cx: &mut TestAppContext, work: impl FnOnce() -> T + Send + 'static) -> T {
        let thread = std::thread::spawn(work);
        self.pump(cx, |_| thread.is_finished().then_some(()));
        thread.join().unwrap()
    }

    fn act(&self, cx: &mut TestAppContext, f: impl FnOnce(&mut Nearby, &mut Context<Nearby>)) {
        self.nearby.update(cx, f);
        self.pump(cx, |cx| self.nearby.read_with(cx, |n, _| n.busy.is_empty()).then_some(()));
    }

    fn device(&self) -> Device {
        device(&self.base.path().join("appareil"))
    }

    /// Le daemon annonce qu'il lie un message au tour lu, et répond `answer` à `harness_send`.
    /// `admitted` : ce qu'il dit ensuite d'une clé ; `None`, il ne sait pas.
    fn takes_messages(&self, cx: &mut TestAppContext, answer: Result<Value, &'static str>, admitted: Option<bool>) {
        for method in ["harness_send", "harness_resume"] {
            let answer = answer.clone();
            self.mock.set_override(method, Some(Arc::new(move |_, _| {
                let answer = answer.clone().map_err(str::to_owned);
                async move { answer }.boxed()
            })));
        }
        self.mock.set_override("harness_send_admission", Some(Arc::new(move |_, _| {
            async move { admitted.map(|a| json!({ "admitted": a })).ok_or_else(|| "unknown session".to_owned()) }.boxed()
        })));
        self.store.update(cx, |s, cx| {
            // Lue comme à la connexion : une annonce filtrée en chemin ne donnerait aucun droit.
            let version = if s.bash { "orcharness-bash 0.1.5" } else { "orcharness 0.1.5" };
            let status = json!({ "available": true, "version": version, "rpcProtocol": 4, "sendAdmissionProtocol": 1 });
            s.session_protocols = SessionProtocols::from_status(&serde_json::from_value(status).unwrap());
            s.rpc_protocol = Some(4);
            // Bash n'a pas d'inventaire de méthodes : son annonce suffit.
            s.harness_methods = (!s.bash).then(|| {
                ["harness_transcript", "harness_answer", "harness_card_payload", "harness_send_admission"].map(str::to_owned).into()
            });
            s.meta.entry(A.into()).or_default().mode = Some(PermissionMode::Auto);
            cx.notify();
        });
    }

    /// Ouvre l'accès, invite et associe ; rend l'appareil et l'hôte.
    fn paired(&self, cx: &mut TestAppContext) -> (Device, String) {
        self.paired_for(answering(), cx)
    }

    fn paired_for(&self, operations: BTreeSet<Operation>, cx: &mut TestAppContext) -> (Device, String) {
        self.act(cx, |n, cx| n.open(cx));
        let projects: BTreeSet<String> = self.nearby.read_with(cx, |n, _| {
            n.overview.as_ref().unwrap().projects.iter().map(|p| p.id.clone()).collect()
        });
        self.act(cx, |n, cx| n.invite(ClientKind::Desktop, projects, operations, HOUR, cx));
        let code = self.nearby.read_with(cx, |n, _| n.invited.as_ref().expect("code").code.clone());
        let mut device = self.device();
        self.elsewhere(cx, move || {
            let host = device.join(&code).unwrap().host_id;
            device.sync(&host, &[A]).unwrap();
            (device, host)
        })
    }
}

fn device(profile: &Path) -> Device {
    std::fs::create_dir_all(profile).unwrap();
    Device::open(&Folder::open(profile).unwrap(), ClientKind::Desktop, system_clock()).unwrap()
}

fn texts(device: &Device, host: &str) -> Vec<(String, String)> {
    let events = device.remote(host).unwrap().timeline(A).unwrap().events();
    events.iter().filter_map(|e| Some((e.kind.clone(), e.text.clone()?))).collect()
}

fn sync(bed: &Bed, cx: &mut TestAppContext, mut device: Device, host: &str) -> (Device, Vec<RequestView>) {
    let host = host.to_owned();
    bed.elsewhere(cx, move || {
        device.sync(&host, &[A]).unwrap();
        let active = device.remote(&host).unwrap().timeline(A).unwrap().active().to_vec();
        let views = active.iter().map(|a| device.request(&host, &a.request_id).unwrap()).collect();
        (device, views)
    })
}

#[gpui_kit::test]
fn both_daemons_serve_the_same_thread_and_nothing_exists_before_a_gesture(cx: &mut TestAppContext) {
    for bash in [false, true] {
        let bed = Bed::new(bash, cx);
        let folder = bed.base.path().join("hote");
        assert!(!folder.exists() && !bed.nearby.read_with(cx, |n, _| n.is_open()));
        let (device, host) = bed.paired(cx);
        let expected = [("message.user", "Lis le guide"), ("message", "Lu")].map(|(k, t)| (k.to_owned(), t.to_owned()));
        assert_eq!(texts(&device, &host), expected, "bash : {bash}");
        let remote = device.remote(&host).unwrap();
        assert_eq!((remote.sessions().len(), remote.sessions()[0].project_label.as_str()), (1, "paie"));
        // Le chemin du projet ne quitte pas l'hôte.
        assert!(!format!("{remote:?}").contains("/Users/moi"));
        let kept = std::fs::read_to_string(folder.join("nearby/host.json")).unwrap();
        assert!(!kept.contains("/Users/moi") && !kept.contains("guide"), "{kept}");
    }
}

#[gpui_kit::test]
fn a_device_answer_reaches_the_daemon_once_and_the_click_that_follows_changes_nothing(cx: &mut TestAppContext) {
    for bash in [false, true] {
        let bed = Bed::new(bash, cx);
        let (device, host) = bed.paired(cx);
        bed.store.update(cx, |s, cx| {
            s.cards.insert("card-1".into(), card("card-1"));
            cx.notify();
        });
        let (mut device, views) = sync(&bed, cx, device, &host);
        assert_eq!(views[0].diff.lines, ["code: cargo test"]);
        let (id, view) = (host.clone(), views[0].clone());
        let (receipt, mut device) = bed.elsewhere(cx, move || (device.decide(&id, &view, Decision::Allow), device));
        assert_eq!(receipt.unwrap().decision, Some(Decision::Allow));
        assert_eq!(bed.mock.calls_to("harness_answer"), [json!({ "cardId": "card-1", "decision": "allow", "scope": "once" })]);
        // Tant que le daemon n'a pas fermé la carte, un clic du poste ne repart pas.
        assert!(bed.store.read_with(cx, |s, _| s.answering_card("card-1")));
        bed.store.update(cx, |s, cx| s.answer("card-1", AnswerDecision::Deny, Scope::Once, cx)).detach();
        cx.run_until_parked();
        assert_eq!(bed.mock.calls_to("harness_answer").len(), 1);
        let (id, request) = (host.clone(), views[0].request_id.clone());
        let after = bed.elsewhere(cx, move || device.request(&id, &request).unwrap());
        assert_eq!(after.resolution.map(|r| (r.decision, r.by)), Some((Decision::Allow, ResolvedBy::Device)));
    }
}

/// Le propriétaire voit un appareil arriver et partir sans rien toucher, daemon muet ou non.
#[gpui_kit::test]
fn a_device_shows_up_and_goes_by_itself(cx: &mut TestAppContext) {
    for bash in [false, true] {
        let bed = Bed::new(bash, cx);
        let (device, host) = bed.paired(cx);
        let connected = |cx: &mut TestAppContext| bed.nearby.read_with(cx, |n, _| n.followers().count());
        bed.pump(cx, |cx| bed.nearby.read_with(cx, |n, _| n.overview.as_ref()?.devices.first()?.last_seen_ms));
        assert_eq!(connected(cx), 0, "bash : {bash}");
        let stop = Stop::default();
        let watcher = device.watcher(&host, stop.clone()).unwrap();
        let following = std::thread::spawn(move || watcher.run(drop));
        bed.pump(cx, |cx| (connected(cx) == 1).then_some(()));
        stop.stop();
        bed.pump(cx, |cx| (connected(cx) == 0).then_some(()));
        following.join().unwrap();
    }
}

/// L'appareil a répondu, le daemon n'a rien dit de clair et la carte est toujours ouverte : elle ne
/// prouve pas que rien n'a été pris.
#[gpui_kit::test]
fn an_open_card_proves_nothing_while_the_answer_may_still_arrive(cx: &mut TestAppContext) {
    for bash in [false, true] {
        let bed = Bed::new(bash, cx);
        let (release, released) = futures::channel::oneshot::channel::<()>();
        let released = released.shared();
        bed.mock.set_override("harness_answer", Some(Arc::new(move |_, _| {
            let released = released.clone();
            async move { released.await.map(|()| Value::Null).map_err(|_| "perdu".to_owned()) }.boxed()
        })));
        let (device, host) = bed.paired(cx);
        bed.store.update(cx, |s, cx| {
            s.cards.insert("card-1".into(), card("card-1"));
            cx.notify();
        });
        let (mut device, views) = sync(&bed, cx, device, &host);
        // Le délai ordinaire est de 25 secondes : le daemon répond après.
        bed.nearby.read_with(cx, |n, _| *n.source.as_ref().unwrap().patience.lock().unwrap() = Duration::from_millis(300));
        let (id, view) = (host.clone(), views[0].clone());
        let (answer, mut device) = bed.elsewhere(cx, move || (device.decide(&id, &view, Decision::Allow), device));
        assert_eq!(answer, Err(Blocked::Uncertain), "bash : {bash}");
        let id = host.clone();
        let (read, mut device) = bed.elsewhere(cx, move || (device.reconcile(&id).unwrap().map(drop), device));
        assert_eq!(read, Err(Blocked::Uncertain), "l'accord est encore en route, bash : {bash}");
        // Le daemon répond enfin : l'accord a bien eu lieu, même si la carte n'est pas encore fermée.
        release.send(()).unwrap();
        cx.run_until_parked();
        let read = bed.elsewhere(cx, move || device.reconcile(&host).unwrap().map(|r| r.decision));
        assert_eq!(read, Ok(Some(Decision::Allow)), "bash : {bash}");
    }
}

#[gpui_kit::test]
fn an_answer_lost_on_the_way_stays_uncertain_while_its_card_is_open(cx: &mut TestAppContext) {
    for bash in [false, true] {
        let bed = Bed::new(bash, cx);
        bed.mock.set_override("harness_answer", Some(Arc::new(|_, _| async { Err("The harness did not respond to harness_answer".to_owned()) }.boxed())));
        let (device, host) = bed.paired(cx);
        bed.store.update(cx, |s, cx| {
            s.cards.insert("card-1".into(), card("card-1"));
            cx.notify();
        });
        let (mut device, views) = sync(&bed, cx, device, &host);
        let (id, view) = (host.clone(), views[0].clone());
        let answers = bed.elsewhere(cx, move || (device.decide(&id, &view, Decision::Allow).map(drop), device.reconcile(&id).map(|r| r.map(drop))));
        assert_eq!(answers, (Err(Blocked::Uncertain), Some(Err(Blocked::Uncertain))), "bash : {bash}");
    }
}

/// Refusée avant d'être envoyée : rien ne reste en doute, et le poste dit pourquoi.
#[gpui_kit::test]
fn an_answer_stopped_before_the_daemon_leaves_nothing_uncertain(cx: &mut TestAppContext) {
    const CHANGED: &str =
        "The file changed while this request was open. Nothing was approved. Deny the request and ask for a new preview.";
    for bash in [false, true] {
        let bed = Bed::new(bash, cx);
        bed.mock.set_override("harness_answer", Some(Arc::new(|_, _| async { Err(CHANGED.to_owned()) }.boxed())));
        let (device, host) = bed.paired(cx);
        bed.store.update(cx, |s, cx| {
            s.cards.insert("card-1".into(), card("card-1"));
            cx.notify();
        });
        let (mut device, views) = sync(&bed, cx, device, &host);
        let (id, view) = (host.clone(), views[0].clone());
        let answers = bed.elsewhere(cx, move || (device.decide(&id, &view, Decision::Allow).map(drop), device.reconcile(&id).is_some()));
        assert_eq!(answers, (Err(Blocked::Refused(Code::HostRefused)), false), "bash : {bash}");
    }
}

/// Envoie `text` au fil suivi, depuis un autre fil d'exécution.
fn send(bed: &Bed, cx: &mut TestAppContext, mut device: Device, host: &str, text: &'static str) -> (Device, Result<(), Blocked>) {
    let host = host.to_owned();
    bed.elsewhere(cx, move || {
        let sent = device.send(&host, A, text).map(drop);
        (device, sent)
    })
}

#[gpui_kit::test]
fn a_device_message_reaches_the_session_once_bound_to_the_turn_it_read(cx: &mut TestAppContext) {
    for bash in [false, true] {
        let bed = Bed::new(bash, cx);
        bed.takes_messages(cx, Ok(if bash { json!({ "taskId": A }) } else { Value::Null }), Some(true));
        let (device, host) = bed.paired_for(sending(), cx);
        let (_device, sent) = send(&bed, cx, device, &host, "Continue");
        assert_eq!(sent, Ok(()), "bash : {bash}");
        let calls = bed.mock.calls_to("harness_send");
        assert_eq!(calls.len(), 1);
        let call = &calls[0];
        assert_eq!((&call["taskId"], &call["consigne"], &call["expectedTurn"]), (&json!(A), &json!("Continue"), &json!(1)));
        let key = call["idempotencyKey"].as_str().unwrap();
        // Ni l'appareil ni l'hôte n'y sont nommés, et personne n'est réputé répondre aux cartes ici.
        assert!(key.starts_with("nearby:") && !key.contains("d-"), "{key}");
        assert!(call.get("attended").is_none());
        // Le mode de la session, jamais un autre.
        assert_eq!(call.get("permissionMode"), bash.then_some(&json!("auto")));
        assert!(bed.mock.calls_to("harness_send_admission").is_empty(), "une réponse claire suffit");
        let kept = std::fs::read_to_string(bed.base.path().join("hote/nearby/host.json")).unwrap();
        assert!(!kept.contains("Continue"));
    }
}

#[gpui_kit::test]
fn a_device_message_is_refused_or_uncertain_exactly_as_the_daemon_says(cx: &mut TestAppContext) {
    const MOVED: &str = "the session changed since the expected turn: read it again before sending";
    let refused = |code| Err(Blocked::Refused(code));
    let cases = [
        (Err(MOVED), None, refused(Code::TurnChanged), 0),
        (Err("the task is already working"), None, refused(Code::AgentBusy), 0),
        // Une autre erreur ne dit pas si le message est parti : la clé, si.
        (Err("engine signed out"), Some(false), refused(Code::HostRefused), 1),
        (Err("connection closed"), Some(true), Ok(()), 1),
        (Err("connection closed"), None, Err(Blocked::Uncertain), 1),
    ];
    for bash in [false, true] {
        for (answer, admitted, expected, reads) in cases.clone() {
            let bed = Bed::new(bash, cx);
            bed.takes_messages(cx, answer.clone(), admitted);
            let (device, host) = bed.paired_for(sending(), cx);
            let (mut device, sent) = send(&bed, cx, device, &host, "Continue");
            assert_eq!(sent, expected, "bash : {bash}, {answer:?}");
            let asked = bed.mock.calls_to("harness_send_admission").len();
            assert_eq!(bed.mock.calls_to("harness_send").len(), 1);
            if sent != Err(Blocked::Uncertain) {
                assert_eq!(asked, reads);
                continue;
            }
            // Resté incertain, l'hôte peut déjà avoir reposé la question : une lecture, jamais un envoi.
            assert!(asked >= reads, "{asked}");
            // Le daemon répond enfin : la même question, jamais un second envoi.
            bed.takes_messages(cx, Ok(Value::Null), Some(true));
            let id = host.clone();
            let settled = bed.elsewhere(cx, move || device.reconcile(&id).unwrap().map(drop));
            assert_eq!(settled, Ok(()));
            assert_eq!(bed.mock.calls_to("harness_send").len(), 1);
            let asked = bed.mock.calls_to("harness_send_admission");
            assert!(asked.len() > reads && asked.iter().all(|a| *a == asked[0]), "la clé ne change pas");
        }
    }
}

#[gpui_kit::test]
fn a_closed_session_reopens_with_the_message_and_a_working_one_takes_none(cx: &mut TestAppContext) {
    let bed = Bed::new(false, cx);
    let view = json!({ "taskId": A, "repo": "/Users/moi/Projets/paie", "engine": "claude", "state": "running" });
    bed.takes_messages(cx, Ok(view), Some(true));
    let (device, host) = bed.paired_for(sending(), cx);
    // Le poste sait qu'un tour tourne avant que l'appareil l'apprenne.
    bed.store.update(cx, |s, _| s.tasks[A].state = TaskState::Running);
    let (device, sent) = send(&bed, cx, device, &host, "Trop tôt");
    assert_eq!(sent, Err(Blocked::Refused(Code::AgentBusy)));
    assert!(bed.mock.calls_to("harness_send").is_empty() && bed.mock.calls_to("harness_resume").is_empty());
    // Le mode que le propriétaire vient de choisir pour la suite vaut aussi pour ce message.
    bed.store.update(cx, |s, _| {
        s.tasks[A].state = TaskState::Closed;
        s.mode_choice.insert(A.into(), PermissionMode::Plan);
    });
    let (_device, sent) = send(&bed, cx, device, &host, "Reprends");
    assert_eq!(sent, Ok(()));
    let calls = bed.mock.calls_to("harness_resume");
    assert_eq!((calls.len(), &calls[0]["expectedTurn"], &calls[0]["permissionMode"]), (1, &json!(1), &json!("plan")));
    assert!(bed.store.read_with(cx, |s, _| !s.mode_choice.contains_key(A)), "le choix est parti avec lui");
}

#[gpui_kit::test]
fn messages_are_offered_only_by_a_daemon_that_ties_them_to_a_turn(cx: &mut TestAppContext) {
    for bash in [false, true] {
        let bed = Bed::new(bash, cx);
        let offered = |cx: &mut TestAppContext| {
            bed.act(cx, |n, cx| n.open(cx));
            bed.act(cx, |n, cx| n.refresh(cx));
            bed.nearby.read_with(cx, |n, _| n.overview.as_ref().unwrap().offered.contains(&Operation::TurnSend))
        };
        assert!(!offered(cx), "un daemon qui ne l'annonce pas enverrait sans vérifier");
        bed.takes_messages(cx, Ok(Value::Null), Some(true));
        assert!(offered(cx));
        bed.store.update(cx, |s, _| s.session_protocols.send_admission_protocol = None);
        assert!(!offered(cx));
    }
}

#[gpui_kit::test]
fn a_click_first_wins_and_the_device_learns_what_was_answered(cx: &mut TestAppContext) {
    for bash in [false, true] {
        let bed = Bed::new(bash, cx);
        let (device, host) = bed.paired(cx);
        bed.store.update(cx, |s, cx| {
            s.cards.insert("card-1".into(), card("card-1"));
            cx.notify();
        });
        let (mut device, views) = sync(&bed, cx, device, &host);
        // Le clic part ; la fermeture de la carte n'est pas encore arrivée quand l'appareil répond.
        bed.store.update(cx, |s, cx| s.answer("card-1", AnswerDecision::Deny, Scope::Once, cx)).detach();
        let (id, view) = (host.clone(), views[0].clone());
        let (answer, mut device) = bed.elsewhere(cx, move || (device.decide(&id, &view, Decision::Allow), device));
        assert_eq!(answer, Err(Blocked::Refused(Code::RequestResolved)));
        assert_eq!(bed.taken.load(Ordering::SeqCst), 1);
        bed.store.update(cx, |s, cx| {
            s.cards.shift_remove("card-1");
            cx.notify();
        });
        let (id, request) = (host.clone(), views[0].request_id.clone());
        let after = bed.elsewhere(cx, move || device.request(&id, &request).unwrap());
        assert_eq!(after.resolution.map(|r| (r.decision, r.by)), Some((Decision::Deny, ResolvedBy::Host)), "bash : {bash}");
    }
}

#[gpui_kit::test]
fn a_card_that_names_a_folder_is_approved_on_the_host_and_its_denial_names_it(cx: &mut TestAppContext) {
    let bed = Bed::new(false, cx);
    let (device, host) = bed.paired(cx);
    let root = CardRoot { id: "x-1".into(), path: "/Users/moi/Projets/outils".into(), primary: false };
    bed.store.update(cx, |s, cx| {
        s.cards.insert("card-1".into(), Card { root: Some(Box::new(root)), ..card("card-1") });
        cx.notify();
    });
    let (mut device, views) = sync(&bed, cx, device, &host);
    let (id, view) = (host.clone(), views[0].clone());
    let (allowed, denied) = bed.elsewhere(cx, move || {
        (device.decide(&id, &view, Decision::Allow), device.decide(&id, &view, Decision::Deny))
    });
    assert_eq!(allowed, Err(Blocked::Refused(Code::DecideOnHost)));
    inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
        assert!(Code::DecideOnHost.explain().starts_with("Décide cette demande sur le poste"));
    });
    assert!(denied.is_ok());
    let sent = json!({ "cardId": "card-1", "decision": "deny", "scope": "once", "rootId": "x-1" });
    assert_eq!(bed.mock.calls_to("harness_answer"), [sent]);
    // Même sans passer par le transport, le store n'approuve jamais une telle carte pour un appareil.
    let generation = bed.store.read_with(cx, |s, _| s.link_generation());
    let answer = bed.store.update(cx, |s, cx| s.answer_from_device(generation, "card-1", AnswerDecision::Allow, cx));
    assert_eq!(answer.now_or_never().unwrap(), crate::store::approvals::device::DeviceAnswer::HereOnly);
}

/// Un secret reconnu ne part ni dans un titre, ni dans un message, ni dans une demande, et une demande où il
/// en manque un s'approuve sur l'hôte. Les autres demandes gardent leurs deux réponses.
#[gpui_kit::test]
fn a_recognised_secret_never_reaches_a_device(cx: &mut TestAppContext) {
    const PASSWORD: &str = "faux-Secret-42";
    const TOKEN: &str = "ghp_0123456789abcdefghijABCDEFGHIJ";
    for bash in [false, true] {
        let bed = Bed::new(bash, cx);
        let said = Arc::new(std::sync::Mutex::new(vec![row("user", 1, "Connecte-toi avec faux-Secret-42"), row("assistant", 1, "D'accord")]));
        let rows = said.clone();
        bed.mock.set_override("harness_transcript", Some(Arc::new(move |_, _| {
            let rows = transcript(bash, rows.lock().unwrap().clone());
            async move { Ok(rows) }.boxed()
        })));
        bed.mock.set_override("harness_card_payload", Some(Arc::new(|call, _| {
            let code = match call["cardId"].as_str() {
                Some("card-1") => format!("git push https://moi:{TOKEN}@exemple.test"),
                Some("card-3") => format!("connexion {PASSWORD}"),
                _ => "cargo test".into(),
            };
            async move { Ok(json!({ "payload": json!({ "code": code }).to_string(), "truncated": false })) }.boxed()
        })));
        let (device, host) = bed.paired(cx);
        assert_eq!(texts(&device, &host)[0].1, format!("Connecte-toi avec {PASSWORD}"), "rien ne le signale encore");

        // Nommé plus tard, il quitte aussi le message déjà lu.
        said.lock().unwrap().push(row("user", 1, &format!("Le mot de passe de la base est : {PASSWORD}")));
        bed.store.update(cx, |s, cx| {
            let rows = transcript(false, said.lock().unwrap().clone());
            s.logs.entry(A.into()).or_default().entries = serde_json::from_value(rows).unwrap();
            s.catalog.entry(A.into()).or_default().title = Some(format!("Connexion {PASSWORD}"));
            let summary = format!("Pousser avec {TOKEN}");
            s.cards.insert("card-1".into(), Card { summary, ..card("card-1") });
            s.cards.insert("card-2".into(), card("card-2"));
            s.cards.insert("card-3".into(), card("card-3"));
            cx.notify();
        });
        let (mut device, views) = sync(&bed, cx, device, &host);
        let told = texts(&device, &host);
        assert_eq!(told[0].1, "Connecte-toi avec [secret]", "bash : {bash}");
        assert_eq!(told[2].1, "Le mot de passe de la base est : [secret]");
        let title = device.remote(&host).unwrap().sessions()[0].title.clone();
        assert_eq!(title, "Connexion [secret]", "le fil l'a nommé, pas le titre");

        let (hidden, plain): (Vec<_>, Vec<_>) = views.into_iter().partition(|v| v.deny_only);
        assert_eq!((hidden.len(), plain.len()), (2, 1));
        assert_eq!(hidden[1].diff.lines, ["code: connexion [secret]"], "ni la commande");
        assert_eq!(hidden[0].summary, "Pousser avec [secret]");
        assert_eq!(hidden[0].diff.lines, ["code: git push https://moi:[secret]@exemple.test"]);
        assert_eq!((plain[0].summary.as_str(), plain[0].diff.lines.as_slice()), ("Lancer les tests", ["code: cargo test".to_owned()].as_slice()));
        let id = host.clone();
        let (allowed, denied, other) = bed.elsewhere(cx, move || {
            let allowed = device.decide(&id, &hidden[0], Decision::Allow);
            (allowed, device.decide(&id, &hidden[0], Decision::Deny), device.decide(&id, &plain[0], Decision::Deny))
        });
        assert_eq!(allowed, Err(Blocked::Refused(Code::DecideOnHost)));
        assert!(denied.is_ok(), "{denied:?} {other:?}");
        let answers = bed.mock.calls_to("harness_answer");
        assert_eq!((&answers[0]["cardId"], &answers[0]["decision"]), (&json!("card-1"), &json!("deny")));
    }
}

/// La liste part avant que l'appareil ouvre un fil : un mot douteux du titre fait lire le fil d'abord, et ne
/// part pas si le fil ne se lit pas. Un titre ordinaire ne lit rien.
#[gpui_kit::test]
fn a_title_waits_for_the_thread_that_names_its_secret(cx: &mut TestAppContext) {
    for (word, doubt) in [("faux-Secret-42,", true), ("(Abc12345x)", true), ("DEV-INS-329", false), ("connectés", false), ("2026-12-29", false)] {
        assert_eq!(source::doubtful(word), doubt, "{word}");
    }
    let bed = Bed::new(false, cx);
    let (device, host) = bed.paired(cx);
    let titled = |id: &str, title: &str, cx: &mut TestAppContext| {
        bed.store.update(cx, |s, cx| {
            let task = TaskView { task_id: id.into(), ..s.tasks[A].clone() };
            s.tasks.insert(id.into(), task);
            s.catalog.entry(id.into()).or_default().title = Some(title.into());
            cx.notify();
        });
    };
    bed.mock.set_override("harness_transcript", Some(Arc::new(move |call, _| {
        let rows = transcript(false, vec![row("user", 1, "Mot de passe : faux-Secret-42")]);
        let read = call["taskId"] != "broken";
        async move { if read { Ok(rows) } else { Err("unreadable".to_owned()) } }.boxed()
    })));
    titled("named", "Connexion faux-Secret-42 au serveur", cx);
    titled("broken", "Connexion faux-Secret-42 au serveur", cx);
    titled("plain", "Suivre DEV-INS-329", cx);
    let titles = |device: &Device| {
        let sessions = device.remote(&host).unwrap().sessions();
        ["named", "broken", "plain"].map(|id| sessions.iter().find(|s| s.session_id == id).unwrap().title.clone())
    };
    let id = host.clone();
    let device = bed.elsewhere(cx, move || {
        let mut device = device;
        device.sync(&id, &[]).unwrap();
        device
    });
    let hidden = "Connexion [secret] au serveur";
    assert_eq!(titles(&device), [hidden, hidden, "Suivre DEV-INS-329"]);
    let read: Vec<Value> = bed.mock.calls_to("harness_transcript").iter().map(|c| c["taskId"].clone()).collect();
    assert!(read.contains(&json!("named")) && !read.contains(&json!("plain")), "{read:?}");
}

#[gpui_kit::test]
fn a_daemon_without_what_is_needed_serves_less_or_nothing(cx: &mut TestAppContext) {
    let bed = Bed::new(false, cx);
    bed.store.update(cx, |s, _| s.card_payload_protocol = None);
    bed.act(cx, |n, cx| n.open(cx));
    let offered = |cx: &mut TestAppContext| bed.nearby.read_with(cx, |n, _| {
        let o = n.overview.as_ref().unwrap();
        (o.unserved, o.offered.iter().copied().collect::<BTreeSet<_>>())
    });
    // Sans lecture entière d'une carte, les fils se lisent mais aucune demande ne se tranche ailleurs.
    assert_eq!(offered(cx), (None, reading()));
    let projects: BTreeSet<String> =
        bed.nearby.read_with(cx, |n, _| n.overview.as_ref().unwrap().projects.iter().map(|p| p.id.clone()).collect());
    bed.act(cx, |n, cx| n.invite(ClientKind::Desktop, projects, answering(), HOUR, cx));
    assert!(bed.nearby.read_with(cx, |n, _| n.invited.is_none() && n.note.as_ref().is_some_and(|n| n.error)));
    bed.store.update(cx, |s, _| s.link = HarnessLink::Lost { reason: "arrêté".into(), attempts: Some(1) });
    bed.act(cx, |n, cx| n.refresh(cx));
    assert_eq!(offered(cx), (Some(Unserved::NotReady), BTreeSet::new()));
}

#[gpui_kit::test]
fn a_shared_thread_stops_at_its_last_finished_turn_and_ends_on_revocation(cx: &mut TestAppContext) {
    let bed = Bed::new(true, cx);
    let rows = json!([
        row("user", 1, "Lis /Users/moi/Projets/paie/guide.md\nMot de passe : faux-Secret-42\n\nFiles attached by the user, in the task folder:\n- .orcharness-attachments/b/a.png"),
        row("assistant", 1, "Lu"),
        row("user", 2, "Continue"),
        row("assistant", 2, "En cours")
    ]);
    bed.mock.set_override("harness_transcript", Some(Arc::new(move |_, _| {
        let rows = rows.clone();
        async move { Ok(rows) }.boxed()
    })));
    bed.store.update(cx, |s, _| s.tasks[A].state = TaskState::Running);
    let preview = bed.nearby.update(cx, |n, cx| n.preview(A, cx));
    let mut preview = Some(preview.boxed_local());
    let preview = bed.pump(cx, |_| {
        let ready = preview.as_mut().unwrap().now_or_never();
        ready.inspect(|_| preview = None)
    });
    let preview = preview.unwrap();
    // Le chemin est retiré du message et du titre, qui reprend la première consigne.
    assert_eq!((preview.last_turn, preview.messages.len(), preview.redacted), (1, 2, 2));
    assert_eq!((preview.secrets, preview.attached), (1, 1));
    let shown = format!("{} {:?}", preview.title, preview.messages);
    assert!(!shown.contains("/Users") && !shown.contains("faux-Secret-42"), "{shown}");
    // Accès fermé : aucun lien, et la raison est dite.
    bed.nearby.update(cx, |n, cx| n.prepare(cx)).unwrap();
    let closed = preview.clone();
    bed.act(cx, |n, cx| n.share(closed, HOUR, cx));
    assert!(bed.nearby.read_with(cx, |n, _| n.shared.is_none() && n.note.as_ref().unwrap().text.contains("Open access")));
    bed.act(cx, |n, cx| n.open(cx));
    bed.act(cx, |n, cx| n.share(preview, HOUR, cx));
    let url = bed.nearby.read_with(cx, |n, _| n.shared.as_ref().unwrap().1.url().unwrap());
    let link = ThreadLink::parse(&url).unwrap();
    let copy = link.clone();
    let page = bed.elsewhere(cx, move || Reader::new().unwrap().page(&copy, 0).unwrap());
    assert_eq!(page.messages.last().unwrap().text, "Lu");
    // Un second lecteur, par l'interface : son contenu s'efface quand le lien se ferme.
    let other = cx.update(|cx| cx.new(|cx| Nearby::new(Some(bed.base.path().join("lecteur")), cx)));
    other.update(cx, |n, cx| n.read(&url, cx));
    bed.pump(cx, |cx| other.read_with(cx, |n, _| n.reading.as_ref()?.cover.as_ref().map(|_| ())));
    // Les relectures de contrôle ne sont pas des ouvertures : deux lecteurs, quel que soit le temps passé.
    for _ in 0..4 {
        cx.executor().advance_clock(READER_CHECK);
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(30));
    }
    bed.act(cx, |n, cx| n.refresh(cx));
    let opened = bed.nearby.read_with(cx, |n, _| n.overview.as_ref().unwrap().shares[0].opened);
    assert_eq!((opened, opened_text(opened).as_str()), (2, "opened by 2 copies"));
    assert!(!bed.base.path().join("lecteur").exists(), "lire un lien ne crée ni dossier ni clé");
    bed.act(cx, |n, cx| n.revoke_share(link.share(), cx));
    bed.pump(cx, |cx| other.read_with(cx, |n, _| n.reading.as_ref()?.ended.clone()));
    assert!(other.read_with(cx, |n, _| n.reading.as_ref().unwrap().pages.is_empty()));
}

#[gpui_kit::test]
fn an_open_access_resumes_after_a_restart_and_a_closed_one_does_not(cx: &mut TestAppContext) {
    let bed = Bed::new(false, cx);
    let (mut device, host) = bed.paired(cx);
    let restart = |cx: &mut TestAppContext, bed: &mut Bed| {
        bed.nearby.update(cx, |n, _| n.sides = None);
        let profile = bed.base.path().join("hote");
        bed.pump(cx, |_| Folder::open(&profile).ok().map(drop));
        bed.nearby = cx.update(|cx| cx.new(|cx| Nearby::new(Some(profile), cx)));
        bed.act(cx, |n, cx| n.resume(cx));
    };
    let mut bed = bed;
    restart(cx, &mut bed);
    assert!(bed.nearby.read_with(cx, |n, _| n.is_open()));
    let id = host.clone();
    let device = bed.elsewhere(cx, move || {
        device.sync(&id, &[A]).unwrap();
        device
    });
    assert_eq!(texts(&device, &host).len(), 2);
    bed.act(cx, |n, cx| n.close(cx));
    restart(cx, &mut bed);
    assert!(!bed.nearby.read_with(cx, |n, _| n.is_open()));
    assert_eq!(bed.nearby.read_with(cx, |n, _| n.overview.as_ref().unwrap().devices.len()), 1, "l'association reste, inactive");
}

/// Le banc de test tourne sans variable : le poste y est déjà protégé. Un enfant fixe chaque réglage.
#[gpui_kit::test]
fn a_protected_computer_is_never_named_to_another_copy(cx: &mut TestAppContext) {
    const KEY: &str = "ORCHARNESS_MASK_HOST";
    const ROLE: &str = "INSER_TEST_NEARBY_LABEL";
    let Ok(role) = std::env::var(ROLE) else {
        for value in ["1", "0"] {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "nearby::tests::a_protected_computer_is_never_named_to_another_copy"])
                .env(ROLE, value)
                .env(KEY, value)
                .stdout(std::process::Stdio::null())
                .status()
                .unwrap();
            assert!(status.success(), "{KEY}={value}");
        }
        return;
    };
    let bed = Bed::new(false, cx);
    let (device, host) = bed.paired(cx);
    let label = device.remote(&host).unwrap().label().to_owned();
    if role == "1" {
        assert_eq!(label, "This computer · hote");
        assert!(crate::machine::name() == Some("This computer"));
        return;
    }
    // Sans protection, le nom réel remplace le libellé générique dès qu'il est lu. Il n'est pas affiché ici.
    let named = bed.pump(cx, |cx| {
        let name = crate::machine::name()?;
        bed.nearby.read_with(cx, |n, _| n.label().starts_with(name).then_some(name))
    });
    let (label, _) = bed.elsewhere(cx, move || {
        let mut device = device;
        device.sync(&host, &[]).unwrap();
        (device.remote(&host).unwrap().label().to_owned(), device)
    });
    assert!(label == format!("{named} · hote"), "le libellé suit la règle commune");
}

#[gpui_kit::test]
fn a_code_leaves_the_screen_when_it_is_used_cancelled_or_out_of_date(cx: &mut TestAppContext) {
    let bed = Bed::new(false, cx);
    bed.act(cx, |n, cx| n.open(cx));
    let invite = |cx: &mut TestAppContext| {
        let projects: BTreeSet<String> =
            bed.nearby.read_with(cx, |n, _| n.overview.as_ref().unwrap().projects.iter().map(|p| p.id.clone()).collect());
        bed.act(cx, |n, cx| n.invite(ClientKind::Desktop, projects, reading(), HOUR, cx));
        bed.nearby.read_with(cx, |n, _| {
            let invited = n.invited.as_ref().expect("code");
            (invited.view.id.clone(), invited.code.to_string())
        })
    };
    let shown = |cx: &mut TestAppContext| bed.nearby.read_with(cx, |n, _| n.invited.is_some());
    // Un autre changement de l'hôte ne le retire pas.
    let (id, _) = invite(cx);
    bed.act(cx, |n, cx| n.refresh(cx));
    assert!(shown(cx));
    bed.act(cx, |n, cx| n.cancel_invitation(&id, cx));
    assert!(!shown(cx), "annulé");
    let (_, code) = invite(cx);
    let mut device = bed.device();
    bed.elsewhere(cx, move || device.join(&code).map(drop)).unwrap();
    bed.pump(cx, |cx| (!shown(cx)).then_some(()));
    // Échu : personne n'a rien fait, il disparaît quand même.
    invite(cx);
    cx.executor().advance_clock(Duration::from_secs(14 * 60));
    cx.run_until_parked();
    assert!(shown(cx));
    cx.executor().advance_clock(Duration::from_secs(61));
    bed.pump(cx, |cx| (!shown(cx)).then_some(()));
}

#[test]
fn only_the_notices_a_reader_needs_leave_the_host_and_never_their_text() {
    let notice = |kind: &str, text: &str| Entry {
        v: 1,
        seq: 1,
        ts_ms: 1,
        turn: Some(1),
        role: Role::System,
        message: None,
        content: vec![Block::Notice { kind: kind.into(), text: text.into() }],
        origin: None,
    };
    let entries = [
        notice("skills.loaded", "skills: revue, notes-perso (user)"),
        notice("agents.loaded", "agents: perso (user)"),
        notice("task.rules_changed", "rules ~/.claude/CLAUDE.md"),
        notice("task.native_memory", "mémoire de moi"),
        notice("engine.codex.warning", "config /Users/moi/.codex"),
        notice("engine.claude.rate_limit", "rate limit five_hour: allowed_warning"),
        notice("genre.inconnu", "futur /Users/moi"),
        notice("engine.claude.rate_limit", "rate limit five_hour: rejected"),
        notice("engine.claude.quota_fallback", "relay decision=wait from=compte-perso to=- limit=seven_day"),
        notice("turn.failed", "compte moi@exemple.fr refusé, voir /Users/moi/journal"),
        notice("turn.interrupted", "Bash turn interrupted."),
    ];
    let lines = source::lines_of(&entries, &mut Vec::new());
    let kinds: Vec<&str> = lines.iter().map(|l| l.event.kind.as_str()).collect();
    assert_eq!(kinds, ["turn.started", "limit.reached", "turn.failed", "turn.stopped"]);
    assert!(lines.iter().all(|l| l.event.text.is_none()), "aucun texte du harness ne part");
}

/// Sans appareil connecté, personne d'autre ne fait relire l'état : après un changement d'hôte des
/// sessions, la page restait sur « pas prêt ».
#[gpui_kit::test]
fn the_owner_sees_the_harness_come_back_with_no_device_around(cx: &mut TestAppContext) {
    let bed = Bed::new(true, cx);
    bed.act(cx, |n, cx| n.open(cx));
    let unserved = |bed: &Bed, cx: &mut TestAppContext| bed.nearby.read_with(cx, |n, _| n.overview.as_ref().unwrap().unserved);
    assert_eq!(unserved(&bed, cx), None);
    for (ready, wanted) in [(false, Some(Unserved::NotReady)), (true, None)] {
        bed.store.update(cx, |s, cx| {
            s.connected = ready;
            cx.notify();
        });
        bed.pump(cx, |cx| (unserved(&bed, cx) == wanted).then_some(()));
    }
}

#[test]
fn a_far_host_is_named_by_the_access_that_reaches_it() {
    // Protégé, l'hôte s'appelle « Cet ordinateur » chez lui : ce nom tromperait ici.
    assert_eq!(super::named("Cet ordinateur · demo", None), "Cet ordinateur · demo");
    assert_eq!(super::named("Cet ordinateur · demo", Some("atelier")), "atelier · demo");
    assert_eq!(super::named("This computer", Some("moi@atelier")), "moi@atelier");
}

/// Sur l'autre appareil, il n'y a que ces lignes : la demande se lit dans la langue de cette fenêtre, et le
/// diff nomme son fichier.
#[test]
fn a_request_read_afar_names_its_file_and_speaks_the_language_of_the_host() {
    use inser_core::i18n::{Language, with_language};
    let write = Card {
        kind: RequestKind::HostCall,
        name: "fs.write".into(),
        summary: "protected path: .github/essai.txt".into(),
        input: json!({ "path": ".github/essai.txt" }),
        ..card("c-1")
    };
    let told = |card: &Card, language| with_language(language, || crate::thread::approval::told_afar(card));
    assert_eq!(told(&write, Language::French), "Chemin protégé : .github/essai.txt");
    assert_eq!(told(&write, Language::English), "protected path: .github/essai.txt");
    assert_eq!(told(&card("c-2"), Language::French), "Lancer les tests", "les autres gardent leur résumé");
    let plain = Card { summary: "Écrire\ndeux lignes".into(), ..write.clone() };
    assert_eq!(told(&plain, Language::French), "Écrire · deux lignes · .github/essai.txt");

    let diff = "--- before\n+++ after\n@@ -1 +1 @@\n--- before\n+++ after";
    let lines = ["--- .github/essai.txt", "+++ .github/essai.txt", "@@ -1 +1 @@", "--- before", "+++ after"];
    assert_eq!(source::named(diff, &write), lines, "l'en-tête seulement, jamais le contenu");
    assert_eq!(source::named(diff, &card("c-3"))[0], "--- before");

    // Une clé privée tient sur plusieurs lignes du diff : elles se masquent ensemble.
    let key = ["+avant", "+-----BEGIN PRIVATE KEY-----", "+MIIfauxcorps", "+-----END PRIVATE KEY-----", "+après"];
    let detail = source::Detail::new("Écrire la clé".into(), key.map(str::to_owned).into(), false, Vec::new());
    assert!(detail.masked && !detail.lines.join("\n").contains("MIIfauxcorps"), "{:?}", detail.lines);
    assert_eq!((detail.lines[0].as_str(), detail.lines.last().unwrap().as_str()), ("+avant", "+après"));
    // Sans secret, l'appareil lit la commande au caractère près.
    let exact = source::Detail::new("Lancer".into(), vec!["code: printf '\u{1b}[31m'\r".into()], false, Vec::new());
    assert!(!exact.masked && exact.lines == ["code: printf '\u{1b}[31m'\r"]);

    let input = json!({ "host": "example.com", "port": 443, "allowForTurn": true, "nextTurn": true });
    assert_eq!(source::readable(&input), ["host: example.com", "port: 443"], "la portée d'un appareil est toujours « une fois »");
}

/// La liste d'un autre appareil a l'ordre de celle du Mac : la plus récemment active d'abord, relance
/// comprise.
#[gpui_kit::test]
fn sessions_are_served_with_the_latest_activity_first(cx: &mut TestAppContext) {
    let bed = Bed::new(false, cx);
    bed.store.update(cx, |s, _| {
        let model = s.tasks[A].clone();
        s.tasks.clear();
        for (id, at) in [("old", 1_000), ("latest", 9_000), ("middle", 5_000)] {
            s.tasks.insert(id.into(), TaskView { task_id: id.into(), ..model.clone() });
            let mut entry = row("assistant", 1, "Fait.");
            entry["seq"] = json!(1);
            entry["tsMs"] = json!(at);
            s.logs.entry(id.into()).or_default().entries = vec![serde_json::from_value(entry).unwrap()];
        }
    });
    let order = |cx: &mut TestAppContext| {
        let feed = bed.store.read_with(cx, |s, _| source::read_store("host", s));
        feed.threads.iter().map(|t| t.id.clone()).collect::<Vec<_>>()
    };
    assert_eq!(order(cx), ["latest", "middle", "old"]);
    // Le daemon les annonce dans un autre ordre après une relance : la liste ne bouge pas.
    bed.store.update(cx, |s, _| s.tasks.reverse());
    assert_eq!(order(cx), ["latest", "middle", "old"]);
}

/// Sous une règle `audit`, ouvrir un accès se note d'abord : si le journal ne s'écrit pas, rien ne
/// s'ouvre. Fermer a lieu dans tous les cas, et sans règle aucun moteur n'est interrogé.
#[gpui_kit::test]
fn un_acces_se_note_avant_de_s_ouvrir_et_se_ferme_toujours(cx: &mut TestAppContext) {
    let bed = Bed::new(false, cx);
    let noted = |bed: &Bed| -> Vec<Value> { bed.mock.calls_to("harness_audit_note") };
    let open = |bed: &Bed, cx: &TestAppContext| bed.nearby.read_with(cx, |n, _| n.overview.as_ref().is_some_and(|o| o.open));
    let said = |bed: &Bed, cx: &TestAppContext| bed.nearby.read_with(cx, |n, _| n.note.as_ref().map(|note| note.text.to_string()));
    bed.act(cx, |n, cx| n.open(cx));
    assert!(open(&bed, cx));
    bed.act(cx, |n, cx| n.close(cx));
    assert!(noted(&bed).is_empty(), "aucune règle : rien à noter");

    let rules = serde_json::from_value(json!({ "audit": { "retentionDays": 30 } })).unwrap();
    bed.store.update(cx, |s, _| {
        s.impose_policy(Some("Exemple"), rules);
        s.harness_methods = Some(["harness_audit_note".to_owned()].into());
    });
    let answer = |bed: &Bed, result: Result<(), &'static str>| {
        bed.mock.set_override("harness_audit_note", Some(Arc::new(move |_, _| {
            async move { result.map(|()| Value::Null).map_err(str::to_owned) }.boxed()
        })));
    };
    answer(&bed, Err("policy:audit: the audit log cannot be written (disk full). No turn can start."));
    bed.act(cx, |n, cx| n.open(cx));
    let told = bed.pump(cx, |cx| said(&bed, cx));
    assert!(!open(&bed, cx), "sans note, l'accès reste fermé");
    assert!(!told.contains("policy:"), "{told}");

    answer(&bed, Ok(()));
    bed.act(cx, |n, cx| n.open(cx));
    bed.pump(cx, |cx| open(&bed, cx).then_some(()));
    assert_eq!(noted(&bed).last(), Some(&json!({ "event": "accessOpened" })));

    answer(&bed, Err("policy:audit: the audit log cannot be written (disk full). No turn can start."));
    bed.act(cx, |n, cx| n.close(cx));
    assert!(!open(&bed, cx), "fermer n'attend pas le journal");
    assert_eq!(noted(&bed).last(), Some(&json!({ "event": "accessClosed" })));

    // Aucun moteur pour l'écrire : l'accès reste fermé, une mise à jour passe.
    bed.store.update(cx, |s, _| s.connected = false);
    bed.act(cx, |n, cx| n.open(cx));
    assert!(!open(&bed, cx) && said(&bed, cx).is_some());
    let update = bed.store.update(cx, |s, cx| s.note_update(crate::harness::AuditNoteEvent::UpdateInstalled, Some("0.1.6".into()), cx));
    assert_eq!(cx.foreground_executor().block_test(update), Ok(()));
}
