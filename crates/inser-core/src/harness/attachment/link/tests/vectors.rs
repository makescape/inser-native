//! Les exemples de `mobile/contract/attach/` sont ce que cet hôte envoie vraiment. Une autre application
//! se prouve sur eux : un écart ici est un changement de contrat.
//!
//! `INSER_WRITE_VECTORS=1` les réécrit après un changement voulu.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde_json::{json, Value};

use super::super::super::pairing::{Destination, Gesture, Scope, Secret, Ticket};
use super::super::code::{phone_code, read_phone, Endpoint, NamedProject, PHONE_PREFIX};
use super::super::line::{self, Cancel, Follow, Signal, Told};
use super::receipts::{version, Raw};
use super::*;

fn file(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../mobile/contract/attach").join(name)
}

/// Les identifiants tirés au sort deviennent toujours les mêmes noms d'emprunt, partout où ils paraissent.
pub(super) fn steady(value: &Value, names: &BTreeMap<String, String>) -> Value {
    match value {
        Value::String(s) => Value::String(names.get(s).cloned().unwrap_or_else(|| s.clone())),
        Value::Array(list) => list.iter().map(|v| steady(v, names)).collect(),
        Value::Object(map) => map.iter().map(|(k, v)| (k.clone(), steady(v, names))).collect(),
        other => other.clone(),
    }
}

pub(super) fn check(name: &str, now: &Value) {
    let path = file(name);
    if std::env::var_os("INSER_WRITE_VECTORS").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, format!("{}\n", serde_json::to_string_pretty(now).unwrap())).unwrap();
    }
    let kept: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_default()).unwrap_or_default();
    assert!(kept == *now, "{name} ne dit plus ce que l'hôte envoie :\n{}", serde_json::to_string_pretty(now).unwrap());
}

#[test]
fn the_shared_examples_are_what_this_host_sends() {
    let bed = Bed::new();
    let (harness, host, device, view) = asked(&bed);
    let raw = Raw::new(&bed, &host, &view);
    let grant = version(&host);
    let fate = |fate| harness.bench.lock().unwrap().fate = fate;
    let read = |request: &str| Command::Request { request: request.to_owned() };
    let decide = |request: &str, revision, decision, key: &str| Command::Decide {
        session: "ses-1".into(),
        request: request.to_owned(),
        revision,
        decision,
        key: key.into(),
    };
    let receipt = |key: &str| Command::Receipt { key: key.into() };
    let mut frames: Vec<Value> = Vec::new();
    let mut keep = |id: &str, about: &str, told: Tell| frames.push(json!({ "id": id, "about": about, "tell": told }));

    let first = view.request_id.clone();
    keep("request-open", "Les deux réponses sont possibles : denyOnly est absent.", raw.tell(grant, read(&first)));
    fate(Fate::Stopped);
    let stopped = raw.tell(grant, decide(&first, 1, Decision::Allow, "k-stopped"));
    keep("decide-stopped", "Arrêtée avant le daemon, par exemple parce que le fichier a changé. Rien ne reste en doute.", stopped);
    fate(Fate::LostBefore);
    let lost = raw.tell(grant, decide(&first, 1, Decision::Allow, "k-lost"));
    keep("decide-uncertain", "Le daemon n'a pas répondu clairement. L'issue est à relire, jamais à présenter comme non prise.", lost);
    keep("receipt-uncertain", "L'issue n'est toujours pas connue.", raw.tell(grant, receipt("k-lost")));
    let never = raw.tell(grant, receipt("k-never"));
    keep("receipt-unknown", "Rien n'a été pris, et cette clé n'agira plus jamais.", never);
    let late = raw.tell(grant, decide(&first, 1, Decision::Allow, "k-never"));
    keep("decide-after-unknown", "La même clé, arrivée après cette réponse : refusée.", late);
    fate(Fate::Applied);

    // Une demande que seul le poste approuve.
    harness.bench.lock().unwrap().board.asked[0].deny_only = true;
    keep("request-deny-only", "L'accord se donne sur le poste. Ne proposer que « Refuser ».", raw.tell(grant, read(&first)));
    let reserved = raw.tell(grant, decide(&first, 2, Decision::Allow, "k-reserved"));
    keep("decide-reserved", "Un accord envoyé quand même. Rien n'est parti, un refus reste possible.", reserved);
    let denied = raw.tell(grant, decide(&first, 2, Decision::Deny, "k-denied"));
    keep("decide-applied", "Le reçu d'une décision prise.", denied);

    // Les droits changent, le reçu reste celui de l'action.
    host.restrict(device.id(), ["proj-1".to_owned()].into(), reading()).unwrap();
    let older = version(&host);
    assert!(older > grant);
    let kept = raw.tell(older, receipt("k-denied"));
    keep("receipt-older-grant", "Droits réduits depuis : grantVersion est celle de l'action, plus ancienne que celle de l'appareil.", kept);

    let applied = frames.iter().find(|f| f["id"] == "decide-applied").unwrap();
    let command = applied["tell"]["value"]["value"]["commandSha256"].as_str().unwrap().to_owned();
    let names = BTreeMap::from([
        (command, "e".repeat(64)),
        (host.id().to_owned(), format!("h-{}", "a".repeat(40))),
        (device.id().to_owned(), format!("d-{}", "b".repeat(40))),
        (own_account(), "uid-501".to_owned()),
        (first, format!("req-{}", "c".repeat(24))),
    ]);
    let frames = steady(&Value::Array(frames), &names);
    check("replies.json", &json!({ "contract": CONTRACT, "grantVersion": older, "frames": frames }));
}

/// Le code d'un téléphone, entier : son secret est synthétique et ne vaut sur aucun hôte.
#[test]
fn the_shared_code_is_the_one_this_host_writes() {
    let projects = [("p-1", "démonstration"), ("p-2", "site")].map(|(id, label)| NamedProject { id: id.into(), label: label.into() });
    let destination = Destination {
        host_id: format!("h-{}", "a".repeat(40)),
        profile: "inser".into(),
        owner_generation: 1,
        account: "uid-501".into(),
        client: ClientKind::Mobile,
    };
    let scope = Scope { projects: projects.iter().map(|p| p.id.clone()).collect(), operations: everything(), duration_ms: HOUR };
    let secret = Secret::new(&"0123456789abcdef".repeat(4)).unwrap();
    let ticket = Ticket::received("inv-1".into(), "Mac de démonstration".into(), destination, scope, (NOW, NOW + 15 * MINUTE), secret).unwrap();
    let text = phone_code(&ticket, &Endpoint::local(49152), projects.to_vec()).unwrap();
    let body = data_encoding::BASE64URL_NOPAD.decode(&text.as_bytes()[PHONE_PREFIX.len()..]).unwrap();
    let body: Value = serde_json::from_slice(&body).unwrap();
    let read = read_phone(&text).unwrap();
    assert_eq!((read.endpoint, read.projects, read.ticket.scope), (Endpoint::local(49152), projects.to_vec(), ticket.scope.clone()));
    check("code.json", &json!({ "contract": CONTRACT, "text": text, "body": body }));
}

/// Chaque appel d'un téléphone, par la porte, et la réponse qu'il reçoit.
#[test]
fn the_shared_calls_are_what_a_phone_and_this_host_exchange() {
    let bed = Bed::new();
    let harness = FakeHarness::new("cerise");
    harness.bench.lock().unwrap().offer = Ok(everything());
    let host = bed.open_host(HOST, &harness);
    let to = Endpoint::local(host.open_door().unwrap());
    let invited = host.invite(Invite { client: ClientKind::Mobile, ..invite(everything()) }).unwrap();
    let ticket = read_phone(&invited.code).unwrap().ticket;
    let keys = Keys::from_seed(Role::Device, &[7; 32]).unwrap();
    let mut frames: Vec<Value> = Vec::new();
    let mut exchange = |id: &str, ask: Ask| {
        let until = Instant::now() + Duration::from_secs(5);
        let Told::Answer(ready, told) = line::exchange(&keys, &to, host.id(), ClientKind::Mobile, &ask, until, &Cancel::default()) else {
            panic!("{id} : sans réponse")
        };
        frames.push(json!({ "id": id, "ready": ready, "ask": ask, "tell": told }));
        serde_json::to_value(told).unwrap()
    };
    let pair = |gesture| Ask::Pair {
        contract: CONTRACT.into(),
        invitation: ticket.invitation.clone(),
        secret: ticket.secret().expose().to_owned(),
        destination: ticket.destination.clone(),
        scope: ticket.scope.clone(),
        gesture,
    };
    let call = |version: u32, command| Ask::Call {
        contract: CONTRACT.into(),
        target: Target { host_id: host.id().into(), owner_generation: u64::from(version > 0), grant_version: version },
        command,
    };
    let session = || "ses-1".to_owned();
    exchange("pair", pair(Gesture::Claim));
    exchange("pair-receipt", pair(Gesture::Receipt));
    exchange("hello", call(0, Command::Hello));
    exchange("sessions", call(1, Command::Sessions));
    let snapshot = exchange("snapshot", call(1, Command::Snapshot { session: session() }));
    let after: super::super::super::Cursor = serde_json::from_value(snapshot["value"]["value"]["cursor"].clone()).unwrap();
    harness.ask("card-1", "+x");
    let page = exchange("events", call(1, Command::Events { session: session(), after: after.clone(), limit: 50 }));
    let request = page["value"]["value"]["events"][0]["requestId"].as_str().unwrap().to_owned();
    exchange("request", call(1, Command::Request { request: request.clone() }));
    let decide = Command::Decide { session: session(), request: request.clone(), revision: 1, decision: Decision::Allow, key: "k-decide".into() };
    exchange("decide", call(1, decide));
    let send = Command::Send { session: session(), turn: 1, text: "Continue".into(), key: "k-send".into() };
    exchange("send", call(1, send));
    exchange("receipt", call(1, Command::Receipt { key: "k-send".into() }));

    // Le suivi : un signe à l'ouverture, un par changement, puis la fin et sa raison.
    let signals = std::thread::scope(|s| {
        let followed = s.spawn(|| {
            let mut seen = Vec::new();
            let asked = Follow { to: &to, host_id: host.id(), client: ClientKind::Mobile, name: Some("iPhone Duo") };
            let end = line::watch(&keys, &asked, Duration::from_secs(5), &Cancel::default(), |signal| seen.push(signal));
            seen.push(end);
            seen
        });
        wait_for(|| host.overview().devices[0].connected);
        host.revoke(keys.id()).unwrap();
        followed.join().unwrap()
    });
    assert_eq!(signals.first(), Some(&Signal::Changed));
    assert_eq!(signals.last(), Some(&Signal::Closed(Code::Revoked)));
    exchange("revoked", call(1, Command::Sessions));

    let mut names = BTreeMap::from([
        (host.id().to_owned(), format!("h-{}", "a".repeat(40))),
        (keys.id().to_owned(), format!("d-{}", "b".repeat(40))),
        (own_account(), "uid-501".to_owned()),
        (ticket.secret().expose().to_owned(), "0123456789abcdef".repeat(4)),
        (request, format!("req-{}", "c".repeat(24))),
        (after.epoch, format!("ep-{}", "f".repeat(24))),
    ]);
    // L'empreinte de la commande dépend de l'identifiant tiré au sort de la demande.
    let decided = frames.iter().find(|f| f["id"] == "decide").unwrap();
    names.insert(decided["tell"]["value"]["value"]["commandSha256"].as_str().unwrap().to_owned(), "e".repeat(64));
    let frames = steady(&Value::Array(frames), &names);
    check("calls.json", &json!({ "contract": CONTRACT, "frames": frames, "signals": ["changed", "closed"] }));
}
