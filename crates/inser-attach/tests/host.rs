//! La bibliothèque, par sa vraie interface C, face au vrai hôte et à son vrai port de cette machine.
//! Une construction publiée n'a pas ce port : voir `published.rs`.
#![cfg(any(target_os = "macos", target_os = "linux", target_os = "ios"))]
#![cfg(debug_assertions)]

mod support;

use std::io::{Read as _, Write as _};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use inser_attach as _;
use inser_core::harness::attachment::link::host::{reading, Host};
use inser_core::harness::attachment::Decision;
use serde_json::{json, Value};
use support::*;

#[repr(C)]
struct Bytes {
    data: *mut u8,
    len: usize,
}

#[repr(C)]
struct Prepared {
    proof: Bytes,
    ask: Bytes,
}

type Signal = extern "C" fn(u64, *const u8, usize);

extern "C" {
    fn inser_attach_version() -> u32;
    fn inser_attach_free(bytes: Bytes);
    fn inser_attach_new_identity() -> Bytes;
    fn inser_attach_open(seed: *const u8, len: usize) -> u64;
    fn inser_attach_close(device: u64) -> bool;
    fn inser_attach_device_id(device: u64) -> Bytes;
    fn inser_attach_read_code(code: *const u8, len: usize) -> Bytes;
    fn inser_attach_seal_code(code: *const u8, len: usize) -> Bytes;
    fn inser_attach_call_new() -> u64;
    fn inser_attach_call_cancel(call: u64) -> bool;
    fn inser_attach_call_drop(call: u64) -> bool;
    fn inser_attach_pair(device: u64, call: u64, code: *const u8, len: usize, receipt: bool, deadline: u32) -> Bytes;
    fn inser_attach_read(device: u64, call: u64, ask: *const u8, len: usize, deadline: u32) -> Bytes;
    fn inser_attach_prepare(ask: *const u8, len: usize) -> Prepared;
    #[allow(clippy::too_many_arguments)]
    fn inser_attach_write(d: u64, c: u64, to: *const u8, tl: usize, p: *const u8, pl: usize, a: *const u8, al: usize, deadline: u32) -> Bytes;
    fn inser_attach_receipt(d: u64, c: u64, to: *const u8, tl: usize, p: *const u8, pl: usize, deadline: u32) -> Bytes;
    fn inser_attach_watch(device: u64, to: *const u8, len: usize, signal: Signal, context: u64) -> u64;
    fn inser_attach_watch_stop(watch: u64) -> bool;
}

const LIMIT: u32 = 5_000;

fn take(bytes: Bytes) -> Vec<u8> {
    if bytes.data.is_null() {
        return Vec::new();
    }
    let copy = unsafe { std::slice::from_raw_parts(bytes.data, bytes.len) }.to_vec();
    unsafe { inser_attach_free(bytes) };
    copy
}

fn json(bytes: Bytes) -> Value {
    serde_json::from_slice(&take(bytes)).unwrap()
}

fn read_code(text: &str) -> Value {
    json(unsafe { inser_attach_read_code(text.as_ptr(), text.len()) })
}

/// Un téléphone, tel que l'application le tiendra : une graine, un hôte, une autorisation lue.
struct Phone {
    device: u64,
    port: u16,
    host: Value,
    target: Value,
}

impl Phone {
    fn new() -> Self {
        let seed = take(unsafe { inser_attach_new_identity() });
        assert_eq!(seed.len(), 32);
        let device = unsafe { inser_attach_open(seed.as_ptr(), seed.len()) };
        assert_ne!(device, 0);
        Self { device, port: 0, host: Value::Null, target: Value::Null }
    }

    fn id(&self) -> String {
        String::from_utf8(take(unsafe { inser_attach_device_id(self.device) })).unwrap()
    }

    fn pair_with(&self, code: &str, receipt: bool) -> Value {
        json(unsafe { inser_attach_pair(self.device, inser_attach_call_new(), code.as_ptr(), code.len(), receipt, LIMIT) })
    }

    /// Associe puis lit ses droits, comme l'application au premier lancement.
    fn join(host: &Host, port: u16) -> Self {
        let invited = invite(host, everything());
        let mut phone = Self::new();
        phone.port = port;
        phone.host = read_code(&invited.code)["code"].clone();
        let paired = phone.pair_with(&invited.code, false);
        assert_eq!(paired["outcome"], "done", "{paired}");
        phone.hello();
        phone
    }

    fn hello(&mut self) -> Value {
        self.target = json!({ "hostId": self.host["host"]["id"], "ownerGeneration": 0, "grantVersion": 0 });
        let hello = self.read(json!({ "method": "hello" }));
        assert_eq!(hello["outcome"], "done", "{hello}");
        let w = hello["value"]["value"].clone();
        self.target = json!({ "hostId": w["host"]["id"], "ownerGeneration": w["ownerGeneration"], "grantVersion": w["grantVersion"] });
        w
    }

    fn endpoint(&self) -> Value {
        json!({ "host": "127.0.0.1", "port": self.port })
    }

    fn read_in(&self, command: Value, deadline: u32) -> Value {
        let ask = json!({ "endpoint": self.endpoint(), "target": self.target, "command": command }).to_string();
        json(unsafe { inser_attach_read(self.device, inser_attach_call_new(), ask.as_ptr(), ask.len(), deadline) })
    }

    fn read(&self, command: Value) -> Value {
        self.read_in(command, LIMIT)
    }

    /// La seule demande ouverte, relue en entier.
    fn request(&self) -> Value {
        let snapshot = self.read(json!({ "method": "snapshot", "params": { "session": SESSION } }));
        let open = &snapshot["value"]["value"]["activeRequests"];
        assert_eq!(open.as_array().map(Vec::len), Some(1), "{snapshot}");
        let request = self.read(json!({ "method": "request", "params": { "request": open[0]["requestId"] } }));
        request["value"]["value"].clone()
    }

    fn prepare(&self, command: Value, turn: Option<u64>) -> (Vec<u8>, Vec<u8>) {
        let mut ask = json!({
            "target": self.target, "account": self.host["account"], "profile": self.host["profile"],
            "projectId": PROJECT, "command": command,
        });
        if let Some(turn) = turn {
            ask["turn"] = turn.into();
        }
        let ask = ask.to_string();
        let Prepared { proof, ask } = unsafe { inser_attach_prepare(ask.as_ptr(), ask.len()) };
        (take(proof), take(ask))
    }

    fn deciding(&self, request: &Value, decision: &str, key: &str) -> (Vec<u8>, Vec<u8>) {
        let command = json!({ "method": "decide", "params": {
            "session": request["sessionId"], "request": request["requestId"], "revision": request["revision"],
            "decision": decision, "key": key,
        } });
        self.prepare(command, request["turn"].as_u64())
    }

    fn sending(&self, turn: u32, text: &str, key: &str) -> (Vec<u8>, Vec<u8>) {
        self.prepare(json!({ "method": "send", "params": { "session": SESSION, "turn": turn, "text": text, "key": key } }), None)
    }

    fn write_as(&self, call: u64, (proof, ask): &(Vec<u8>, Vec<u8>), deadline: u32) -> Value {
        let to = json!({ "endpoint": self.endpoint() }).to_string();
        json(unsafe {
            inser_attach_write(self.device, call, to.as_ptr(), to.len(), proof.as_ptr(), proof.len(), ask.as_ptr(), ask.len(), deadline)
        })
    }

    fn write(&self, prepared: &(Vec<u8>, Vec<u8>)) -> Value {
        self.write_as(unsafe { inser_attach_call_new() }, prepared, LIMIT)
    }

    fn receipt(&self, proof: &[u8]) -> Value {
        let to = json!({ "endpoint": self.endpoint(), "target": self.target }).to_string();
        json(unsafe { inser_attach_receipt(self.device, inser_attach_call_new(), to.as_ptr(), to.len(), proof.as_ptr(), proof.len(), LIMIT) })
    }
}

impl Drop for Phone {
    fn drop(&mut self) {
        assert!(unsafe { inser_attach_close(self.device) });
        assert!(!unsafe { inser_attach_close(self.device) }, "déjà fermé");
    }
}

struct Bed {
    dir: tempfile::TempDir,
    harness: Arc<Harness>,
    host: Host,
    port: u16,
}

fn bed() -> Bed {
    let dir = tempfile::tempdir().unwrap();
    let harness = Harness::new();
    let (host, port) = open(&dir.path().join("mac"), &harness);
    Bed { dir, harness, host, port }
}

impl Bed {
    fn effects(&self) -> usize {
        self.harness.effects.load(Ordering::SeqCst)
    }
}

/// Un relais entre le téléphone et la porte, qui coupe la réponse après `limit` octets.
fn relay(port: u16, limits: Vec<usize>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let near = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let mut limits = limits.into_iter();
        for near in listener.incoming().flatten() {
            let limit = limits.next().unwrap_or(usize::MAX);
            let far = TcpStream::connect(("127.0.0.1", port)).unwrap();
            let (mut from_near, mut to_far) = (near.try_clone().unwrap(), far.try_clone().unwrap());
            std::thread::spawn(move || {
                let _ = std::io::copy(&mut from_near, &mut to_far);
                let _ = to_far.shutdown(Shutdown::Write);
            });
            std::thread::spawn(move || {
                let (mut far, mut near, mut left) = (far, near, limit);
                let mut buffer = [0u8; 2048];
                while left > 0 {
                    let want = left.min(buffer.len());
                    match far.read(&mut buffer[..want]) {
                        Ok(n) if n > 0 && near.write_all(&buffer[..n]).is_ok() => left -= n,
                        _ => break,
                    }
                }
                let _ = near.shutdown(Shutdown::Both);
            });
        }
    });
    near
}

fn until(what: &str, done: impl Fn() -> bool) {
    let limit = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < limit, "{what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn identities_and_codes_need_no_network_and_never_show_a_secret() {
    assert_eq!(unsafe { inser_attach_version() }, 1);
    let seed = [7u8; 32];
    let open = |len: usize| unsafe { inser_attach_open(seed.as_ptr(), len) };
    let (one, two) = (open(32), open(32));
    let id = |d| String::from_utf8(take(unsafe { inser_attach_device_id(d) })).unwrap();
    assert!(one != two && id(one) == id(two) && id(one).starts_with("d-") && id(one).len() == 42);
    assert_eq!((open(31), open(0), unsafe { inser_attach_open(std::ptr::null(), 32) }), (0, 0, 0));
    assert!(unsafe { inser_attach_close(one) && inser_attach_close(two) } && id(one).is_empty());

    let bed = bed();
    let invited = invite(&bed.host, everything());
    let read = read_code(&format!("  {}\n", *invited.code));
    let code = &read["code"];
    assert_eq!(code["endpoint"], json!({ "host": "127.0.0.1", "port": bed.port }));
    assert_eq!((code["host"]["label"].as_str(), code["host"]["id"].as_str()), (Some("Mac de démonstration"), Some(bed.host.id())));
    assert_eq!(code["projects"], json!([{ "id": PROJECT, "label": "démonstration" }]));
    assert_eq!(code["operations"], json!(["sessions.read", "thread.read", "diff.read", "decision.once", "turn.send"]));
    assert!(read.to_string().find("secret").is_none());
    let spaced: String = invited.code.chars().flat_map(|c| [c, '\n']).collect();
    let sealed = take(unsafe { inser_attach_seal_code(spaced.as_ptr(), spaced.len()) });
    assert_eq!(sealed, invited.code.as_bytes(), "coupé en lignes, le même code");
    for (text, error) in [("bonjour", "not_a_code"), ("inser://pair/AAAA", "not_a_code"), ("inser-local://pair/eyJ2IjoxfQ", "for_a_computer"), ("inser://pair/eyJ2Ijo5fQ", "other_version")] {
        assert_eq!(read_code(text), json!({ "error": error }), "{text}");
        assert!(take(unsafe { inser_attach_seal_code(text.as_ptr(), text.len()) }).is_empty());
    }
}

#[test]
fn a_phone_joins_reads_decides_and_writes_once() {
    let bed = bed();
    let mut phone = Phone::join(&bed.host, bed.port);
    let welcome = phone.hello();
    assert!(welcome["nowMs"].as_i64().unwrap() > 0 && welcome["client"] == "mobile" && welcome["device"] == phone.id().as_str());

    let sessions = phone.read(json!({ "method": "sessions" }));
    assert_eq!(sessions["value"]["value"]["sessions"][0]["title"], "Lire le guide");
    let snapshot = phone.read(json!({ "method": "snapshot", "params": { "session": SESSION } }));
    let thread = &snapshot["value"]["value"];
    assert_eq!(thread["events"][1]["text"], "Lu. Je peux commencer.");

    bed.harness.ask("card-1", "Écrire src/lib.rs", false);
    let request = phone.request();
    assert_eq!((request["summary"].as_str(), request.get("denyOnly")), (Some("Écrire src/lib.rs"), None));
    let prepared = phone.deciding(&request, "allow", "k-1");
    let answer = phone.write(&prepared);
    assert_eq!((&answer["outcome"], &answer["value"]["value"]["decision"]), (&json!("done"), &json!("allow")), "{answer}");
    // Le même envoi rejoué et son reçu rendent la même chose, sans second effet.
    assert_eq!(phone.write(&prepared), answer);
    assert_eq!(phone.receipt(&prepared.0), answer);
    assert_eq!(bed.effects(), 1);

    // La suite du fil, par curseur.
    let after = thread["cursor"].clone();
    let sent = phone.sending(1, "Continue avec les essais", "k-2");
    assert!(!String::from_utf8_lossy(&sent.0).contains("essais"), "la preuve ne garde pas le texte");
    assert_eq!(phone.write(&sent)["outcome"], "done");
    let page = phone.read(json!({ "method": "events", "params": { "session": SESSION, "after": after, "limit": 50 } }));
    let texts: Vec<&str> = page["value"]["value"]["events"].as_array().unwrap().iter().filter_map(|e| e["text"].as_str()).collect();
    assert_eq!(texts, ["Continue avec les essais", "Reçu : Continue avec les essais"], "{page}");
    assert_eq!((bed.effects(), bed.harness.bench().posted.len()), (2, 1));
    // Écrit au même tour qu'avant : le fil a bougé, rien ne part à l'aveugle.
    let stale = phone.write(&phone.sending(1, "Trop tard", "k-3"));
    assert_eq!((&stale["outcome"], &stale["reason"]["code"]), (&json!("refused"), &json!("turn_changed")));
}

/// Un instantané s'arrête aux 50 derniers évènements ; le début se lit par les mêmes pages, un curseur posé
/// plus tôt, sans trou ni doublon.
#[test]
fn a_phone_reads_a_thread_back_to_its_first_event() {
    let bed = bed();
    let phone = Phone::join(&bed.host, bed.port);
    for n in 3..=120 {
        bed.harness.say(1, "message", &format!("ligne {n}"));
    }
    let snapshot = phone.read(json!({ "method": "snapshot", "params": { "session": SESSION } }));
    let thread = &snapshot["value"]["value"];
    assert_eq!(thread["complete"], false);
    let seqs = |events: &Value| events.as_array().unwrap().iter().map(|e| e["seq"].as_u64().unwrap()).collect::<Vec<_>>();
    let mut read = seqs(&thread["events"]);
    assert_eq!((read[0], read.len()), (71, 50));
    let page = |epoch: &Value, seq: u64, limit: u64| {
        let after = json!({ "epoch": epoch, "seq": seq });
        phone.read(json!({ "method": "events", "params": { "session": SESSION, "after": after, "limit": limit } }))
    };
    let mut pages = 0;
    while read[0] > 1 {
        let first = read[0];
        let answer = page(&thread["cursor"]["epoch"], first.saturating_sub(51), (first - 1).min(50));
        let mut before = seqs(&answer["value"]["value"]["events"]);
        before.append(&mut read);
        read = before;
        pages += 1;
    }
    assert_eq!((pages, read), (2, (1..=120).collect::<Vec<_>>()));
    let elsewhere = page(&json!("ep-autre"), 0, 50);
    assert_eq!((&elsewhere["outcome"], &elsewhere["reason"]["code"]), (&json!("refused"), &json!("cursor_gap")), "{elsewhere}");
}

#[test]
fn a_reserved_request_is_announced_and_only_its_denial_passes() {
    let bed = bed();
    let phone = Phone::join(&bed.host, bed.port);
    bed.harness.ask("card-1", "Faire confiance au projet", true);
    let request = phone.request();
    assert_eq!(request["denyOnly"], true);
    let allowed = phone.write(&phone.deciding(&request, "allow", "k-1"));
    assert_eq!((&allowed["outcome"], &allowed["reason"]["code"]), (&json!("refused"), &json!("decide_on_host")));
    assert_eq!(phone.write(&phone.deciding(&request, "deny", "k-2"))["outcome"], "done");
    assert_eq!(bed.harness.bench().decided, [("card-1".to_owned(), Decision::Deny)]);
}

#[test]
fn a_cut_answer_is_never_called_unsent_and_its_receipt_settles_it() {
    let bed = bed();
    let mut phone = Phone::join(&bed.host, bed.port);
    bed.harness.ask("card-1", "Écrire", false);
    let request = phone.request();
    let prepared = phone.deciding(&request, "allow", "k-1");
    // La poignée de main de l'hôte tient en moins de 700 octets ; la suite est sa réponse.
    let direct = std::mem::replace(&mut phone.port, relay(bed.port, vec![700]));
    let answer = phone.write(&prepared);
    assert_eq!((&answer["outcome"], &answer["why"]), (&json!("maybe_sent"), &json!("lost")), "{answer}");
    until("l'accord a eu lieu", || bed.effects() == 1);
    phone.port = direct;
    assert_eq!(phone.receipt(&prepared.0)["value"]["value"]["decision"], "allow");
    assert_eq!(bed.effects(), 1);
}

#[test]
fn a_line_that_never_reaches_the_ask_certifies_that_nothing_left() {
    let bed = bed();
    let mut phone = Phone::join(&bed.host, bed.port);
    bed.harness.ask("card-1", "Écrire", false);
    let request = phone.request();
    let refused = |phone: &Phone, key: &str, deadline: u32| {
        let answer = phone.write_as(unsafe { inser_attach_call_new() }, &phone.deciding(&request, "allow", key), deadline);
        assert_eq!(answer["outcome"], "not_sent", "{answer}");
        answer["why"].as_str().unwrap().to_owned()
    };
    // Coupée pendant la preuve de clé.
    phone.port = relay(bed.port, vec![60]);
    assert_eq!(refused(&phone, "k-1", LIMIT), "unreachable");
    // Personne n'écoute.
    phone.port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    assert_eq!(refused(&phone, "k-2", LIMIT), "unreachable");
    // Un programme muet a pris le port : un seul délai, tenu.
    let mute = TcpListener::bind("127.0.0.1:0").unwrap();
    phone.port = mute.local_addr().unwrap().port();
    let before = Instant::now();
    assert_eq!(refused(&phone, "k-3", 400), "deadline");
    assert!((Duration::from_millis(350)..Duration::from_millis(1500)).contains(&before.elapsed()), "{:?}", before.elapsed());
    // Un autre Inser, avec une autre clé, répond à ce port.
    let other = Harness::new();
    let (stranger, port) = open(&bed.dir.path().join("autre"), &other);
    phone.port = port;
    assert_eq!(refused(&phone, "k-4", LIMIT), "other_key");
    drop(stranger);
    // Une autre machine : cette version n'en joint pas.
    let ask = json!({ "endpoint": { "host": "192.0.2.1", "port": 9 }, "target": phone.target, "command": { "method": "sessions" } }).to_string();
    let far = json(unsafe { inser_attach_read(phone.device, inser_attach_call_new(), ask.as_ptr(), ask.len(), LIMIT) });
    assert_eq!(far, json!({ "outcome": "not_sent", "why": "not_local" }));
    assert_eq!(bed.effects(), 0);
}

#[test]
fn a_cancelled_call_ends_at_once_and_says_what_it_can() {
    let bed = bed();
    let phone = Phone::join(&bed.host, bed.port);
    bed.harness.ask("card-1", "Écrire", false);
    let request = phone.request();
    let prepared = phone.deciding(&request, "allow", "k-1");
    // Avant le début.
    let call = unsafe { inser_attach_call_new() };
    assert!(unsafe { inser_attach_call_cancel(call) });
    assert_eq!(phone.write_as(call, &prepared, LIMIT), json!({ "outcome": "not_sent", "why": "cancelled" }));
    assert_eq!(phone.write_as(call, &prepared, LIMIT), json!({ "outcome": "invalid", "what": "call" }), "il ne sert qu'une fois");
    assert!(!unsafe { inser_attach_call_cancel(call) });
    // Pendant que le harness réfléchit.
    bed.harness.bench().slow = Duration::from_millis(700);
    let call = unsafe { inser_attach_call_new() };
    let answer = std::thread::scope(|s| {
        s.spawn(|| {
            std::thread::sleep(Duration::from_millis(250));
            assert!(unsafe { inser_attach_call_cancel(call) });
        });
        let before = Instant::now();
        let answer = phone.write_as(call, &prepared, LIMIT);
        assert!(before.elapsed() < Duration::from_millis(600), "{:?}", before.elapsed());
        answer
    });
    assert_eq!(answer, json!({ "outcome": "maybe_sent", "why": "cancelled" }));
    // L'issue n'est pas encore connue : rien n'est affirmé. Puis elle l'est.
    assert_eq!(phone.receipt(&prepared.0), json!({ "outcome": "maybe_sent", "why": "unknown" }));
    until("l'accord a eu lieu", || bed.effects() == 1);
    until("le reçu le dit", || phone.receipt(&prepared.0)["outcome"] == "done");
    let unused = unsafe { inser_attach_call_new() };
    assert!(unsafe { inser_attach_call_drop(unused) } && !unsafe { inser_attach_call_drop(unused) });
}

#[test]
fn rights_that_change_neither_hide_nor_repeat_what_was_done() {
    let bed = bed();
    let mut phone = Phone::join(&bed.host, bed.port);
    bed.harness.ask("card-1", "Écrire", false);
    let request = phone.request();
    let prepared = phone.deciding(&request, "allow", "k-1");
    let done = phone.write(&prepared);
    bed.host.restrict(&phone.id(), [PROJECT.to_owned()].into(), reading()).unwrap();
    assert_eq!(phone.receipt(&prepared.0)["reason"]["code"], "grant_changed", "les droits se relisent d'abord");
    phone.hello();
    assert_eq!(phone.receipt(&prepared.0), done, "le reçu de l'action, sous son ancienne autorisation");
    // Une clé que l'hôte ne connaît pas, puis la demande retardée.
    let phone = Phone::join(&bed.host, bed.port);
    bed.harness.ask("card-2", "Écrire encore", false);
    let late = phone.deciding(&phone.request(), "allow", "k-late");
    assert_eq!(phone.receipt(&late.0)["reason"]["code"], "receipt_unknown");
    assert_eq!(phone.write(&late)["reason"]["code"], "receipt_unknown");
    assert_eq!(bed.effects(), 1);
}

#[test]
fn a_code_serves_one_phone_once_and_the_door_serves_only_phones() {
    let bed = bed();
    let invited = invite(&bed.host, everything());
    let (first, second) = (Phone::new(), Phone::new());
    let paired = first.pair_with(&invited.code, false);
    assert_eq!(paired["outcome"], "done");
    assert_eq!(first.pair_with(&invited.code, false), paired, "le même téléphone relit le même reçu");
    assert_eq!(first.pair_with(&invited.code, true), paired);
    assert_eq!(second.pair_with(&invited.code, false)["reason"]["code"], "invitation_used");
    // Cinq secrets faux ne retirent pas à son téléphone une association faite.
    let text = String::from_utf8(data_encoding::BASE64URL_NOPAD.decode(invited.code["inser://pair/".len()..].as_bytes()).unwrap()).unwrap();
    let mut forged: Value = serde_json::from_str(&text).unwrap();
    forged["secret"] = "0".repeat(64).into();
    let forged = format!("inser://pair/{}", data_encoding::BASE64URL_NOPAD.encode(forged.to_string().as_bytes()));
    for _ in 0..6 {
        let code = second.pair_with(&forged, false)["reason"]["code"].clone();
        assert!(code == "invitation_unknown" || code == "invitation_cancelled", "{code}");
    }
    assert_eq!(first.pair_with(&invited.code, true), paired);
    // Un inconnu n'obtient rien d'autre.
    let mut stranger = Phone::new();
    stranger.port = bed.port;
    stranger.target = json!({ "hostId": bed.host.id(), "ownerGeneration": 0, "grantVersion": 0 });
    assert_eq!(stranger.read(json!({ "method": "hello" }))["reason"]["code"], "not_paired");
}

#[test]
fn the_door_is_shut_by_default_limited_to_this_machine_and_leaves_with_the_access() {
    let dir = tempfile::tempdir().unwrap();
    let harness = Harness::new();
    let (host, port) = open(&dir.path().join("mac"), &harness);
    let reach = |port: u16| TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_millis(300)).is_ok();
    assert!(reach(port) && host.overview().door == Some(port));
    let phone = Phone::join(&host, port);
    host.close_door().unwrap();
    assert!(!reach(port) && host.is_listening() && host.overview().door.is_none());
    assert_eq!(phone.read(json!({ "method": "sessions" })), json!({ "outcome": "not_sent", "why": "unreachable" }));
    // Rouverte, elle garde son port : l'association resert sans nouveau code.
    assert_eq!(host.open_door(), Ok(port));
    assert_eq!(phone.read(json!({ "method": "sessions" }))["outcome"], "done");
    host.stop().unwrap();
    assert!(!reach(port) && host.open_door().is_err(), "pas de porte sans accès");
    // Une relance reprend ce que le propriétaire a laissé ouvert, au même port.
    host.start().unwrap();
    assert_eq!(host.door(), Some(port));
    drop(host);
    assert!(!reach(port));
    let (host, again) = open(&dir.path().join("mac"), &harness);
    assert_eq!(again, port);
    assert_eq!(phone.read(json!({ "method": "sessions" }))["outcome"], "done");
    // Des pairs muets n'empêchent pas longtemps les autres.
    let mute: Vec<TcpStream> = (0..20).map(|_| TcpStream::connect(("127.0.0.1", port)).unwrap()).collect();
    let before = Instant::now();
    until("les muets sont fermés", || phone.read_in(json!({ "method": "sessions" }), 500)["outcome"] == "done");
    assert!(before.elapsed() < Duration::from_secs(7), "une place se libère en 5 secondes : {:?}", before.elapsed());
    drop((mute, host));
}

static SEEN: Mutex<Vec<(u64, Value)>> = Mutex::new(Vec::new());
static STOP_INSIDE: AtomicU64 = AtomicU64::new(0);

extern "C" fn on_signal(context: u64, json: *const u8, len: usize) {
    let sign = serde_json::from_slice(unsafe { std::slice::from_raw_parts(json, len) }).unwrap();
    SEEN.lock().unwrap().push((context, sign));
    if context == 3 {
        // Depuis le signe lui-même : ne doit pas s'attendre.
        until("identifiant connu", || STOP_INSIDE.load(Ordering::SeqCst) != 0);
        assert!(unsafe { inser_attach_watch_stop(STOP_INSIDE.load(Ordering::SeqCst)) });
    }
}

#[test]
fn a_watch_signals_changes_ends_with_its_reason_and_falls_silent_once_stopped() {
    let bed = bed();
    let phone = Phone::join(&bed.host, bed.port);
    let to = json!({ "endpoint": phone.endpoint(), "hostId": bed.host.id(), "name": "iPhone Duo" }).to_string();
    let watch = |context| unsafe { inser_attach_watch(phone.device, to.as_ptr(), to.len(), on_signal, context) };
    let seen = |context| SEEN.lock().unwrap().iter().filter(|(c, _)| *c == context).map(|(_, s)| s.clone()).collect::<Vec<_>>();
    let changed = json!({ "signal": "changed" });

    let first = watch(1);
    until("premier signe", || seen(1) == [changed.clone()]);
    bed.host.poke();
    until("un changement", || seen(1).len() == 2);
    let row = bed.host.overview().devices.remove(0);
    assert_eq!((row.connected, row.name.as_deref()), (true, Some("iPhone Duo")));
    assert!(unsafe { inser_attach_watch_stop(first) });
    until("l'hôte le sait sans lui écrire", || bed.host.followers().is_empty());
    let before = seen(1).len();
    bed.host.poke();
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(seen(1).len(), before, "silence après l'arrêt");
    until("il se retire", || !unsafe { inser_attach_watch_stop(first) });

    STOP_INSIDE.store(watch(3), Ordering::SeqCst);
    until("arrêté depuis son signe", || seen(3).len() == 1);
    bed.host.poke();
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(seen(3).len(), 1);

    watch(2);
    until("suivi", || !seen(2).is_empty());
    bed.host.revoke(&phone.id()).unwrap();
    until("la fin et sa raison", || seen(2).last() == Some(&json!({ "signal": "closed", "code": "revoked" })));
    assert_eq!(phone.read(json!({ "method": "sessions" }))["reason"]["code"], "revoked");
    assert_eq!(unsafe { inser_attach_watch(phone.device, b"{}".as_ptr(), 2, on_signal, 9) }, 0);
}

#[test]
fn a_harness_that_starts_is_not_a_loss_of_rights() {
    let bed = bed();
    let phone = Phone::join(&bed.host, bed.port);
    bed.harness.bench().down = true;
    let answer = phone.read(json!({ "method": "sessions" }));
    assert_eq!((&answer["outcome"], &answer["unserved"]), (&json!("refused"), &json!("not_ready")), "{answer}");
    bed.harness.bench().down = false;
    assert_eq!(phone.read(json!({ "method": "sessions" }))["outcome"], "done");
}

#[test]
fn nonsense_is_refused_before_any_byte_leaves() {
    let bed = bed();
    let phone = Phone::join(&bed.host, bed.port);
    let malformed = json!({ "outcome": "invalid", "what": "request" });
    assert_eq!(phone.read(json!({ "method": "decide" })), malformed);
    let send = json!({ "method": "send", "params": { "session": SESSION, "turn": 1, "text": "x", "key": "k" } });
    assert_eq!(phone.read(send), malformed, "une écriture ne passe pas par une lecture");
    assert_eq!(phone.read(json!({ "method": "inconnue" })), malformed);
    assert!(phone.sending(1, "  ", "k").0.is_empty());
    // Une preuve et une demande qui ne vont pas ensemble.
    let (one, two) = (phone.sending(1, "un", "k-1"), phone.sending(1, "deux", "k-2"));
    assert_eq!(phone.write(&(one.0, two.1)), malformed);
    let call = unsafe { inser_attach_call_new() };
    assert_eq!(json(unsafe { inser_attach_read(999_999, call, b"{}".as_ptr(), 2, LIMIT) }), json!({ "outcome": "invalid", "what": "device" }));
    assert_eq!(bed.effects(), 0);
}

/// Le téléphone passe souvent en second plan : il quitte son suivi et le rouvre. L'hôte ne l'apprend pas
/// tout de suite, et ses places sont comptées pour tous les appareils.
#[test]
fn a_phone_that_follows_again_keeps_one_place_and_shuts_nobody_out() {
    let bed = bed();
    let (phone, other) = (Phone::join(&bed.host, bed.port), Phone::join(&bed.host, bed.port));
    let to = json!({ "endpoint": phone.endpoint(), "hostId": bed.host.id() }).to_string();
    let watch = |device, context| unsafe { inser_attach_watch(device, to.as_ptr(), to.len(), on_signal, context) };
    let seen = |context| SEEN.lock().unwrap().iter().filter(|(c, _)| *c == context).map(|(_, s)| s.clone()).collect::<Vec<_>>();
    let kept = watch(other.device, 100);
    until("l'autre suit", || seen(100).len() == 1);
    for context in 101..141 {
        let id = watch(phone.device, context);
        until("il suit", || !seen(context).is_empty());
        assert_eq!(seen(context), [json!({ "signal": "changed" })], "suivi {context}");
        assert!(unsafe { inser_attach_watch_stop(id) });
    }
    for phone in [&other, &phone] {
        assert_eq!(phone.read(json!({ "method": "sessions" }))["outcome"], "done");
    }
    // Sans le quitter : le nouveau suivi remplace l'ancien, et lui seul vit.
    watch(phone.device, 141);
    until("il suit", || seen(141).len() == 1);
    let last = watch(phone.device, 142);
    until("l'ancien est fini", || seen(141).last() == Some(&json!({ "signal": "gone", "code": "lost" })));
    assert_eq!(seen(100).len(), 1, "l'autre n'est ni coupé ni réveillé");
    bed.host.poke();
    until("les deux vivants l'apprennent", || seen(100).len() == 2 && seen(142).len() == 2);
    assert_eq!(seen(141).len(), 2);
    assert!(unsafe { inser_attach_watch_stop(last) && inser_attach_watch_stop(kept) });
}
