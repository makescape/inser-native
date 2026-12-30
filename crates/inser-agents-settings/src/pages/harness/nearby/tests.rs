//! Les deux côtés joués dans l'interface : deux copies d'Inser sur deux profils temporaires, chacune
//! avec sa vue, reliées par un vrai socket. Un seul processus ici ; deux le sont dans `inser-core`.

use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::FutureExt as _;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, Bounds, TestAppContext, WindowBounds, WindowOptions, size};
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::harness::mock::{MockHarness, MockOptions};
use inser_agents::harness::{Card, HarnessClient, set_harness_client};
use inser_agents::persist::{Storage, set_storage};
use inser_agents::store::{AgentsStore, HarnessLink};
use inser_core::i18n::{Language, with_language};
use serde_json::{Value, json};

use super::*;

const TASK: &str = "desk-1795940000000-aaaaaa";

struct Copy {
    window: AnyWindowHandle,
    nearby: Entity<Nearby>,
    view: Entity<NearbyView>,
}

struct Bed {
    _base: tempfile::TempDir,
    store: Entity<AgentsStore>,
    mock: MockHarness,
    host: Copy,
    device: Copy,
}

impl Bed {
    fn new(cx: &mut TestAppContext) -> Self {
        cx.executor().allow_parking();
        let base = tempfile::tempdir().unwrap();
        let mock = MockHarness::new(MockOptions::instant());
        mock.set_override("harness_transcript", Some(Arc::new(|_, _| {
            let said = |seq: i64, role: &str, text: &str| {
                json!({ "seq": seq, "tsMs": seq, "turn": 1, "role": role, "content": [{ "type": "text", "text": text }] })
            };
            async move { Ok(json!([said(1, "user", "Lis le guide"), said(2, "assistant", "Lu")])) }.boxed()
        })));
        mock.set_override("harness_card_payload", Some(Arc::new(|_, _| {
            async { Ok(json!({ "payload": "{\"code\":\"cargo test\"}", "truncated": false })) }.boxed()
        })));
        // Comme les daemons : chaque carte ne prend qu'une réponse.
        let taken = std::sync::Mutex::new(std::collections::HashSet::new());
        mock.set_override("harness_answer", Some(Arc::new(move |params, _| {
            let first = taken.lock().unwrap().insert(params["cardId"].to_string());
            async move { if first { Ok(Value::Null) } else { Err("card already handled or unknown".to_owned()) } }.boxed()
        })));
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
                s.connected = true;
                s.card_payload_protocol = Some(1);
                let task = json!({ "taskId": TASK, "repo": "/projets/paie", "engine": "claude", "state": "idle" });
                s.tasks.insert(TASK.into(), serde_json::from_value(task).unwrap());
                s
            });
            AgentsStore::set_global(cx, store.clone());
            store
        });
        let mut copy = |name: &str| Self::copy(base.path().join(name), 900.0, cx);
        let (host, device) = (copy("hote"), copy("appareil"));
        Self { _base: base, store, mock, host, device }
    }

    /// Une copie d'Inser sur `profile`, dans une fenêtre de cette largeur.
    fn copy(profile: std::path::PathBuf, width: f32, cx: &mut TestAppContext) -> Copy {
        cx.update(|cx| {
            let nearby = cx.new(|cx| Nearby::new(Some(profile), cx));
            let view = cx.new(|cx| NearbyView::of(nearby.clone(), cx));
            let shown = view.clone();
            let bounds = WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(width), px(1600.0)) });
            let options = WindowOptions { window_bounds: Some(bounds), ..Default::default() };
            let window = gpui_kit::open_window(options, cx, |_, _| shown).unwrap().0;
            Copy { window, nearby, view }
        })
    }

    #[track_caller]
    fn until<T>(&self, cx: &mut TestAppContext, mut done: impl FnMut(&mut TestAppContext) -> Option<T>) -> T {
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

    /// Attend qu'un élément dise ce que `wanted` accepte.
    #[track_caller]
    fn says(&self, copy: &Copy, element: &str, wanted: impl Fn(&str) -> bool, cx: &mut TestAppContext) -> String {
        self.until(cx, |cx| label(copy, element, cx).filter(|l| wanted(l)))
    }

    #[track_caller]
    fn click(&self, copy: &Copy, element: &str, cx: &mut TestAppContext) {
        self.until(cx, |cx| label_of(copy, element, cx).is_some().then_some(()));
        let element = ElementId::Name(element.to_owned().into());
        cx.update_window(copy.window, |_, w, cx| {
            w.render_frame(cx);
            w.click(element, cx);
        })
        .unwrap();
        cx.run_until_parked();
    }

    fn press(&self, copy: &Copy, keys: &[&str], cx: &mut TestAppContext) {
        for key in keys {
            cx.update_window(copy.window, |_, w, cx| {
                w.render_frame(cx);
                w.press(key, cx);
            })
            .unwrap();
            cx.run_until_parked();
        }
    }

    #[track_caller]
    fn paste(&self, copy: &Copy, element: &str, text: &str, cx: &mut TestAppContext) {
        self.click(copy, element, cx);
        cx.update_window(copy.window, |_, w, cx| {
            w.input(text, cx);
            w.press("enter", cx);
        })
        .unwrap();
        cx.run_until_parked();
    }
}

/// Le nom accessible d'un élément affiché ; `Some("")` s'il n'en a pas.
fn label_of(copy: &Copy, element: &str, cx: &mut TestAppContext) -> Option<String> {
    let element = ElementId::Name(element.to_owned().into());
    cx.update_window(copy.window, |_, w, cx| {
        w.render_frame(cx);
        w.try_find(element).map(|found| found.label().unwrap_or_default().to_owned())
    })
    .unwrap()
}

fn label(copy: &Copy, element: &str, cx: &mut TestAppContext) -> Option<String> {
    label_of(copy, element, cx).filter(|l| !l.is_empty())
}

fn card(id: &str, summary: &str) -> Card {
    serde_json::from_value(json!({
        "id": id, "taskId": TASK, "turn": 1, "kind": "tool", "name": "run_code",
        "summary": summary, "input": { "code": "cargo test" }, "groupable": true
    }))
    .unwrap()
}

#[gpui_kit::test]
fn two_copies_pair_answer_once_and_part_through_the_settings(cx: &mut TestAppContext) {
    let bed = Bed::new(cx);
    // Fermé au départ : rien à inviter, et la portée est dite.
    assert_eq!(label(&bed.host, "nearby-state", cx).as_deref(), Some("Closed. Nothing is listening."));
    assert!(label(&bed.host, "nearby-reach", cx).unwrap().contains("another one that already has SSH access"));
    assert!(label_of(&bed.host, "nearby-invite", cx).is_none());
    bed.click(&bed.host, "nearby-access", cx);
    bed.says(&bed.host, "nearby-state", |l| l.starts_with("Open, restarts included"), cx);

    // Tout au clavier depuis « Fermer l'accès » : le projet, puis « Lire et répondre une fois ».
    bed.until(cx, |cx| bed.host.nearby.read_with(cx, |n, _| n.overview.as_ref()?.projects.first().map(|_| ())));
    bed.press(&bed.host, &["tab", "space", "tab", "right"], cx);
    bed.click(&bed.host, "nearby-invite", cx);
    let code = bed.says(&bed.host, "nearby-code", |l| l.starts_with("inser-local://pair/"), cx);

    // Un mauvais texte est refusé avec sa raison, puis le vrai code associe.
    bed.paste(&bed.device, "nearby-paste-code", "bonjour", cx);
    bed.says(&bed.device, "nearby-device-note", |l| l.starts_with("This is not a pairing code"), cx);
    bed.paste(&bed.device, "nearby-paste-code", &code, cx);
    let host = bed.until(cx, |cx| {
        bed.device.nearby.read_with(cx, |n, _| n.hosts.first().filter(|h| !h.remote.sessions().is_empty()).map(|h| h.remote.host_id().to_owned()))
    });
    let line = bed.says(&bed.device, &format!("nearby-host-{host}"), |l| l.starts_with("Online"), cx);
    assert!(!line.contains("UTC") && !line.contains("never"), "{line}");
    // Le code consommé quitte l'écran et la mémoire ; l'avis de lecture finit avec la lecture.
    bed.until(cx, |cx| bed.host.nearby.read_with(cx, |n, _| n.invited.is_none()).then_some(()));
    assert!(label_of(&bed.host, "nearby-code", cx).is_none());
    bed.until(cx, |cx| label_of(&bed.device, "nearby-device-note", cx).is_none().then_some(()));

    bed.click(&bed.device, &format!("nearby-thread-{host}-{TASK}"), cx);
    bed.says(&bed.device, "nearby-thread-1", |l| l == "Agent: Lu", cx);
    bed.store.update(cx, |s, cx| {
        s.cards.insert("card-1".into(), card("card-1", "Lancer les tests"));
        cx.notify();
    });
    // La demande arrive seule : le suivi prévient, rien n'est à relire à la main.
    let request = bed.until(cx, |cx| bed.device.nearby.read_with(cx, |n, _| n.hosts[0].requests.first().map(|r| r.request_id.clone())));
    assert_eq!(label(&bed.device, &format!("nearby-detail-{request}"), cx).as_deref(), Some("code: cargo test"));
    bed.click(&bed.device, &format!("nearby-allow-{request}"), cx);
    bed.says(&bed.device, "nearby-device-note", |l| l == "Approved once: Lancer les tests", cx);
    assert_eq!(bed.mock.calls_to("harness_answer"), [json!({ "cardId": "card-1", "decision": "allow", "scope": "once" })]);

    // Une seconde demande, refusée sur le poste : l'avis de la première ne reste pas à côté d'elle.
    bed.store.update(cx, |s, cx| {
        s.cards.shift_remove("card-1");
        s.cards.insert("card-2".into(), card("card-2", "Effacer le cache"));
        cx.notify();
    });
    let second = bed.until(cx, |cx| {
        bed.device.nearby.read_with(cx, |n, _| n.hosts[0].requests.iter().find(|r| r.summary == "Effacer le cache").map(|r| r.request_id.clone()))
    });
    assert!(label_of(&bed.device, "nearby-device-note", cx).is_none(), "l'avis décrivait la demande précédente");
    let (deny, once) = (inser_agents::harness::AnswerDecision::Deny, inser_agents::harness::Scope::Once);
    bed.store.update(cx, |s, cx| s.answer("card-2", deny, once, cx)).detach();
    cx.run_until_parked();
    bed.store.update(cx, |s, cx| {
        s.cards.shift_remove("card-2");
        cx.notify();
    });
    bed.until(cx, |cx| label_of(&bed.device, &format!("nearby-request-{second}"), cx).is_none().then_some(()));
    bed.until(cx, |cx| bed.device.nearby.read_with(cx, |n, _| n.hosts[0].requests.is_empty()).then_some(()));
    assert!(label_of(&bed.device, "nearby-device-note", cx).is_none());

    // Une troisième, approuvée : son avis cite l'hôte, il partira avec l'accès.
    bed.store.update(cx, |s, cx| {
        s.cards.insert("card-3".into(), card("card-3", "Ranger le tiroir"));
        cx.notify();
    });
    let third = bed.until(cx, |cx| bed.device.nearby.read_with(cx, |n, _| n.hosts[0].requests.first().map(|r| r.request_id.clone())));
    bed.click(&bed.device, &format!("nearby-allow-{third}"), cx);
    bed.says(&bed.device, "nearby-device-note", |l| l == "Approved once: Ranger le tiroir", cx);

    let device = bed.host.nearby.read_with(cx, |n, _| n.overview.as_ref().unwrap().devices[0].view.device.clone());
    // Connecté : la page l'a appris seule.
    let shown = bed.says(&bed.host, &format!("nearby-device-{device}"), |l| l.starts_with("Connected · read and answer once") && l.contains("paie"), cx);
    assert!(!shown.contains("last read"), "{shown}");
    bed.says(&bed.host, &format!("nearby-receipt-{device}"), |l| l.contains("seen by the device: ") && !l.contains("not seen"), cx);
    bed.says(&bed.host, &format!("nearby-alerts-{device}"), |l| l.contains("never sent"), cx);
    bed.click(&bed.host, &format!("nearby-remove-{device}"), cx);
    assert!(bed.host.nearby.read_with(cx, |n, _| n.overview.as_ref().unwrap().devices[0].view.state == DeviceState::Active), "rien sans confirmation");
    // La confirmation s'ouvre sur « Annuler » ; Tab puis Entrée retirent.
    bed.press(&bed.host, &["tab", "enter"], cx);
    bed.says(&bed.device, &format!("nearby-host-{host}"), |l| l.starts_with("Access revoked"), cx);
    assert!(label_of(&bed.device, "nearby-thread-1", cx).is_none(), "le contenu de l'hôte a disparu");
    bed.until(cx, |cx| label_of(&bed.device, "nearby-device-note", cx).is_none().then_some(()));
    let gone = bed.says(&bed.host, &format!("nearby-device-{device}"), |l| l.starts_with("Revoked"), cx);
    assert!(!gone.contains("UTC"), "{gone}");
    bed.says(&bed.host, "nearby-note", |l| l.starts_with("Access removed: d-"), cx);
}

/// Une demande qui engage le poste : d'ici, elle se refuse seulement, et l'écran le dit d'avance.
#[gpui_kit::test]
fn a_request_reserved_to_the_host_offers_only_its_denial(cx: &mut TestAppContext) {
    let bed = Bed::new(cx);
    bed.click(&bed.host, "nearby-access", cx);
    bed.until(cx, |cx| bed.host.nearby.read_with(cx, |n, _| n.overview.as_ref()?.projects.first().map(|_| ())));
    bed.press(&bed.host, &["tab", "space", "tab", "right"], cx);
    bed.click(&bed.host, "nearby-invite", cx);
    let code = bed.says(&bed.host, "nearby-code", |l| l.starts_with("inser-local://pair/"), cx);
    bed.paste(&bed.device, "nearby-paste-code", &code, cx);
    let host = bed.until(cx, |cx| {
        bed.device.nearby.read_with(cx, |n, _| n.hosts.first().filter(|h| !h.remote.sessions().is_empty()).map(|h| h.remote.host_id().to_owned()))
    });
    bed.click(&bed.device, &format!("nearby-thread-{host}-{TASK}"), cx);
    bed.says(&bed.device, "nearby-thread-1", |l| l == "Agent: Lu", cx);
    bed.store.update(cx, |s, cx| {
        let root = json!({ "id": "x-1", "path": "/projets/outils", "primary": false });
        let mut reserved = card("card-1", "Écrire ailleurs");
        reserved.root = serde_json::from_value(root).unwrap();
        s.cards.insert("card-1".into(), reserved);
        cx.notify();
    });
    let request = bed.until(cx, |cx| bed.device.nearby.read_with(cx, |n, _| n.hosts[0].requests.first().map(|r| r.request_id.clone())));
    bed.says(&bed.device, &format!("nearby-deny-only-{request}"), |l| l.starts_with("Approve this one on the host"), cx);
    assert!(label_of(&bed.device, &format!("nearby-allow-{request}"), cx).is_none(), "l'accord n'est pas proposé");
    bed.click(&bed.device, &format!("nearby-deny-{request}"), cx);
    bed.says(&bed.device, "nearby-device-note", |l| l == "Denied: Écrire ailleurs", cx);
    let sent = json!({ "cardId": "card-1", "decision": "deny", "scope": "once", "rootId": "x-1" });
    assert_eq!(bed.mock.calls_to("harness_answer"), [sent]);
}

/// La porte d'un iPhone simulé : fermée tant qu'on ne l'ouvre pas, elle seule propose un code d'iPhone, et
/// ce code part avec elle.
#[gpui_kit::test]
fn a_simulated_iphone_gets_a_door_and_a_code_only_when_asked(cx: &mut TestAppContext) {
    let bed = Bed::new(cx);
    assert!(label_of(&bed.host, "nearby-door", cx).is_none(), "pas de porte sans accès");
    bed.click(&bed.host, "nearby-access", cx);
    bed.says(&bed.host, "nearby-door-state", |l| l.starts_with("Closed. No port."), cx);
    assert!(label_of(&bed.host, "nearby-client", cx).is_none());
    assert!(label(&bed.host, "nearby-reach", cx).unwrap().contains("opens no port"));
    bed.click(&bed.host, "nearby-door", cx);
    let state = bed.says(&bed.host, "nearby-door-state", |l| l.starts_with("Open on 127.0.0.1:"), cx);
    let port: u16 = state["Open on 127.0.0.1:".len()..].split(',').next().unwrap().parse().unwrap();
    assert!(std::net::TcpStream::connect(("127.0.0.1", port)).is_ok());
    assert!(label(&bed.host, "nearby-reach", cx).unwrap().contains("nothing on the network"));

    let project = bed.until(cx, |cx| bed.host.nearby.read_with(cx, |n, _| n.overview.as_ref()?.projects.first().map(|p| p.id.clone())));
    let view = bed.host.view.clone();
    view.update(cx, |v, cx| {
        v.projects.insert(project);
        v.client = ClientKind::Mobile;
        cx.notify();
    });
    bed.click(&bed.host, "nearby-invite", cx);
    bed.says(&bed.host, "nearby-code", |l| l.starts_with("inser://pair/"), cx);
    assert!(label(&bed.host, "nearby-code-help", cx).unwrap().contains("simulator"));
    let (pending, duration) = bed.host.nearby.read_with(cx, |n, _| {
        let view = &n.invited.as_ref().unwrap().view;
        (view.id.clone(), view.scope.duration_ms)
    });
    assert_eq!(duration, 7 * 24 * 3_600_000, "sa copie des fils part avec l'accès");
    view.read_with(cx, |v, _| {
        assert_eq!(v.duration(ClientKind::Desktop), 3_600_000);
    });
    bed.says(&bed.host, &format!("nearby-invitation-{pending}"), |l| l.starts_with("Waiting for the iPhone"), cx);
    bed.click(&bed.host, "nearby-door", cx);
    bed.says(&bed.host, "nearby-door-state", |l| l.starts_with("Closed. No port."), cx);
    assert!(label_of(&bed.host, "nearby-code", cx).is_none(), "son adresse ne répond plus");
    assert!(std::net::TcpStream::connect(("127.0.0.1", port)).is_err());
}

/// Un message écrit sous le fil suivi : parti une fois, gardé tant que l'hôte ne l'a pas pris.
#[gpui_kit::test]
fn a_message_is_written_under_the_followed_thread_and_kept_until_the_host_takes_it(cx: &mut TestAppContext) {
    let bed = Bed::new(cx);
    bed.click(&bed.host, "nearby-access", cx);
    bed.until(cx, |cx| bed.host.nearby.read_with(cx, |n, _| n.overview.as_ref()?.projects.first().map(|_| ())));
    // Ce harness ne lie pas un message au tour lu : le droit n'est pas proposé, et c'est dit.
    bed.says(&bed.host, "nearby-no-send", |l| l.contains("too old to tie a message"), cx);

    let answer = Arc::new(std::sync::Mutex::new(Err::<Value, _>("the task is already working".to_owned())));
    let next = answer.clone();
    bed.mock.set_override("harness_send", Some(Arc::new(move |_, _| {
        let answer = next.lock().unwrap().clone();
        async move { answer }.boxed()
    })));
    bed.store.update(cx, |s, cx| {
        s.rpc_protocol = Some(4);
        s.harness_methods = Some(["harness_transcript", "harness_answer", "harness_card_payload", "harness_send_admission"].map(str::to_owned).into());
        s.session_protocols.send_admission_protocol = Some(1);
        cx.notify();
    });
    bed.until(cx, |cx| label_of(&bed.host, "nearby-no-send", cx).is_none().then_some(()));
    // Du clavier : le projet, puis « Lire, répondre et envoyer », dont la portée est dite.
    bed.press(&bed.host, &["tab", "space", "tab", "right", "right"], cx);
    bed.says(&bed.host, "nearby-send-help", |l| l.contains("with its permission mode"), cx);
    bed.click(&bed.host, "nearby-invite", cx);
    let code = bed.says(&bed.host, "nearby-code", |l| l.starts_with("inser-local://pair/"), cx);
    bed.paste(&bed.device, "nearby-paste-code", &code, cx);
    let host = bed.until(cx, |cx| {
        bed.device.nearby.read_with(cx, |n, _| n.hosts.first().filter(|h| !h.remote.sessions().is_empty()).map(|h| h.remote.host_id().to_owned()))
    });
    let key = format!("{host}-{TASK}");
    bed.click(&bed.device, &format!("nearby-thread-{key}"), cx);
    let (field, button) = (format!("nearby-compose-{key}"), format!("nearby-send-{key}"));
    bed.says(&bed.device, &field, |l| l.starts_with("Message for this thread, on"), cx);
    bed.until(cx, |cx| bed.device.nearby.read_with(cx, |n, _| (!n.is_busy(&format!("sync:{host}"))).then_some(())));

    // L'agent travaille : Entrée n'envoie rien, n'ajoute pas de ligne, et l'attente est dite.
    let state = |state: &str, cx: &mut TestAppContext| {
        let task = json!({ "taskId": TASK, "repo": "/projets/paie", "engine": "claude", "state": state });
        bed.store.update(cx, |s, cx| {
            s.tasks.insert(TASK.into(), serde_json::from_value(task).unwrap());
            cx.notify();
        });
        let wanted = if state == "idle" { "ready" } else { "working" };
        bed.says(&bed.device, &format!("nearby-session-{key}"), |l| l.ends_with(wanted), cx);
        bed.until(cx, |cx| bed.device.nearby.read_with(cx, |n, _| (!n.is_busy(&format!("sync:{host}"))).then_some(())));
    };
    state("running", cx);
    bed.click(&bed.device, &field, cx);
    // Une vraie touche Entrée porte aussi un caractère : le champ ne doit pas le prendre.
    let enter = gpui_kit::Keystroke { key: "enter".into(), key_char: Some("\n".into()), ..Default::default() };
    cx.update_window(bed.device.window, |_, w, cx| {
        w.input("Continue", cx);
        w.dispatch_keystroke(enter.clone(), cx);
    })
    .unwrap();
    cx.run_until_parked();
    let written = bed.device.view.read_with(cx, |v, cx| v.composers.values().next().unwrap().text(cx));
    assert_eq!(written, "Continue");
    bed.says(&bed.device, &format!("nearby-wait-{key}"), |l| l.starts_with("The agent is still working"), cx);
    assert!(bed.mock.calls_to("harness_send").is_empty());
    state("idle", cx);

    // Refusé : le texte reste, la raison est dite, rien d'autre ne part.
    let typed = |cx: &mut TestAppContext| bed.device.view.read_with(cx, |v, cx| v.composers.values().next().unwrap().text(cx));
    cx.update_window(bed.device.window, |_, w, cx| w.dispatch_keystroke(enter, cx)).unwrap();
    cx.run_until_parked();
    bed.says(&bed.device, "nearby-device-note", |l| l.starts_with("The agent is still working"), cx);
    assert_eq!((typed(cx).as_str(), bed.mock.calls_to("harness_send").len()), ("Continue", 1));

    // Pris : le champ se vide pour le suivant. Le bouton fait comme Entrée.
    *answer.lock().unwrap() = Ok(Value::Null);
    bed.until(cx, |cx| bed.device.nearby.read_with(cx, |n, _| (!n.is_busy("decide") && !n.is_busy(&format!("sync:{host}"))).then_some(())));
    bed.click(&bed.device, &button, cx);
    bed.says(&bed.device, "nearby-device-note", |l| l == "Message sent.", cx);
    bed.until(cx, |cx| {
        label_of(&bed.device, &field, cx);
        typed(cx).is_empty().then_some(())
    });
    let sent = bed.mock.calls_to("harness_send");
    assert_eq!((sent.len(), &sent[1]["consigne"], &sent[1]["expectedTurn"]), (2, &json!("Continue"), &json!(1)));
    assert_ne!(sent[0]["idempotencyKey"], sent[1]["idempotencyKey"], "un refus n'a rien pris, c'est un autre envoi");

    // L'accès retiré, le texte jamais parti se recopie encore.
    bed.click(&bed.device, &field, cx);
    cx.update_window(bed.device.window, |_, w, cx| w.input("Pour plus tard", cx)).unwrap();
    cx.run_until_parked();
    let device = bed.host.nearby.read_with(cx, |n, _| n.overview.as_ref().unwrap().devices[0].view.device.clone());
    bed.says(&bed.host, &format!("nearby-device-{device}"), |l| l.contains("read, answer once and send messages"), cx);
    bed.click(&bed.host, &format!("nearby-remove-{device}"), cx);
    bed.press(&bed.host, &["tab", "enter"], cx);
    bed.says(&bed.device, &format!("nearby-unsent-{TASK}"), |l| l == "Message never sent: Pour plus tard", cx);
    assert!(label_of(&bed.device, &button, cx).is_none());
}

/// Une copie qui peut seulement lire le sait, et sait qui peut changer cela.
#[gpui_kit::test]
fn a_reading_copy_is_told_why_it_cannot_write(cx: &mut TestAppContext) {
    let bed = Bed::new(cx);
    bed.click(&bed.host, "nearby-access", cx);
    bed.until(cx, |cx| bed.host.nearby.read_with(cx, |n, _| n.overview.as_ref()?.projects.first().map(|_| ())));
    bed.press(&bed.host, &["tab", "space"], cx);
    bed.click(&bed.host, "nearby-invite", cx);
    let code = bed.says(&bed.host, "nearby-code", |l| l.starts_with("inser-local://pair/"), cx);
    bed.paste(&bed.device, "nearby-paste-code", &code, cx);
    let host = bed.until(cx, |cx| {
        bed.device.nearby.read_with(cx, |n, _| n.hosts.first().filter(|h| !h.remote.sessions().is_empty()).map(|h| h.remote.host_id().to_owned()))
    });
    bed.click(&bed.device, &format!("nearby-thread-{host}-{TASK}"), cx);
    bed.says(&bed.device, "nearby-send-blocked", |l| l.contains("Update it on the host"), cx);
    assert!(label_of(&bed.device, &format!("nearby-send-{host}-{TASK}"), cx).is_none());
}

/// Un code d'un autre ordinateur : l'accès SSH est demandé, vérifié avant d'user le code, et gardé.
#[gpui_kit::test]
fn a_code_from_another_computer_asks_for_an_ssh_access(cx: &mut TestAppContext) {
    let bed = Bed::new(cx);
    let far = "inser-local://pair/";
    let code = {
        bed.click(&bed.host, "nearby-access", cx);
        bed.until(cx, |cx| bed.host.nearby.read_with(cx, |n, _| n.overview.as_ref()?.projects.first().map(|_| ())));
        bed.press(&bed.host, &["tab", "space"], cx);
        bed.click(&bed.host, "nearby-invite", cx);
        bed.says(&bed.host, "nearby-code", |l| l.starts_with(far), cx)
    };
    assert!(label_of(&bed.device, "nearby-paste-ssh", cx).is_none(), "rien de plus à saisir sur cet ordinateur");
    // Au clavier : « Ouvrir l'accès », puis le choix de l'ordinateur.
    bed.press(&bed.device, &["tab", "tab", "right"], cx);
    bed.says(&bed.device, "nearby-ssh-help", |l| l.contains("opens no port") && l.contains("without a password"), cx);
    // Sans accès SSH, Entrée ne part pas et le code reste.
    bed.paste(&bed.device, "nearby-paste-code", &code, cx);
    assert!(label_of(&bed.device, "nearby-device-note", cx).is_none());
    bed.paste(&bed.device, "nearby-paste-ssh", "-oProxyCommand=true", cx);
    bed.says(&bed.device, "nearby-device-note", |l| l == "Use an SSH alias or user@host.", cx);
    assert!(bed.device.nearby.read_with(cx, |n, _| n.joining.is_none() && n.host_id().is_none()), "rien n'est créé");
    // Revenu sur cet ordinateur, le code collé sert : il n'avait pas été pris.
    bed.press(&bed.device, &["shift-tab", "left"], cx);
    bed.click(&bed.device, "nearby-submit-code", cx);
    let host = bed.until(cx, |cx| bed.device.nearby.read_with(cx, |n, _| n.hosts.first().map(|h| h.remote.host_id().to_owned())));
    bed.says(&bed.device, &format!("nearby-host-{host}"), |l| l.starts_with("Online"), cx);
    assert!(bed.device.nearby.read_with(cx, |n, _| n.hosts[0].ssh.is_none()));
}

/// Aucune phrase ne sort de la page : la plus longue passe à la ligne, dans les deux langues.
#[gpui_kit::test]
fn every_help_wraps_inside_a_narrow_page(cx: &mut TestAppContext) {
    let bed = Bed::new(cx);
    let narrow = Bed::copy(bed._base.path().join("etroit"), 520.0, cx);
    narrow.nearby.update(cx, |n, cx| n.open(cx));
    bed.until(cx, |cx| label_of(&narrow, "nearby-invite", cx).map(drop));
    narrow.nearby.update(cx, |n, cx| n.read("pas un lien", cx));
    narrow.view.update(cx, |v, cx| {
        v.elsewhere = true;
        cx.notify();
    });
    for language in [Language::English, Language::French] {
        with_language(language, || {
            for name in ["nearby-reach", "nearby-state", "nearby-ssh-help", "nearby-reader-help", "nearby-reader-note"] {
                let (bounds, page) = cx
                    .update_window(narrow.window, |_, w, cx| {
                        w.render_frame(cx);
                        (w.find(ElementId::Name(name.into())).bounds(), w.viewport_size())
                    })
                    .unwrap();
                assert!(bounds.right() <= page.width, "{name} dépasse : {bounds:?}");
                if name == "nearby-reader-help" {
                    assert!(bounds.size.height > px(30.0), "l'aide tient sur plusieurs lignes : {bounds:?}");
                }
            }
        });
    }
}

#[gpui_kit::test]
fn every_state_is_said_in_french_too(cx: &mut TestAppContext) {
    let bed = Bed::new(cx);
    with_language(Language::French, || {
        assert_eq!(label(&bed.host, "nearby-state", cx).as_deref(), Some("Fermé. Rien n’est à l’écoute."));
        assert!(label(&bed.host, "nearby-reach", cx).unwrap().contains("un autre qui a déjà un accès SSH à ce compte"));
        assert_eq!(label(&bed.host, "nearby-access", cx).as_deref(), Some("Ouvrir l’accès à cet ordinateur"));
        assert_eq!(label(&bed.device, "nearby-paste-code", cx).as_deref(), Some("Code d’association de l’autre copie"));
        assert!(label(&bed.device, "nearby-reader-help", cx).unwrap().contains("« Partager ce fil… »"));
    });
}
