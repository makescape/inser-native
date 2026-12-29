//! Les exemples de `mobile/contract/attach/` sont ce que cet hôte envoie vraiment. Une autre application
//! se prouve sur eux : un écart ici est un changement de contrat.
//!
//! `INSER_WRITE_VECTORS=1` les réécrit après un changement voulu.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde_json::{json, Value};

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
