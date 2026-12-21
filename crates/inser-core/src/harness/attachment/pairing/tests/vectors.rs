//! Rejoue `mobile/contract/pairing/vectors.json` sur des autorités en mémoire. Les mêmes vecteurs
//! servent aux clients (MOB-05) sans réseau : chaque étape donne l'attendu de l'hôte.

use serde_json::Value;

use super::super::*;
use crate::harness::attachment::{Call, Command, DeviceState, Reply, Target, CONTRACT};
use crate::harness::mobile::{Event, HostSource, JournalSource, ProjectSource, SessionSource};

const VECTORS: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../mobile/contract/pairing/vectors.json"));

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_else(|| panic!("champ {key} : {v}"))
}

fn build(raw: &Value, now_ms: i64) -> Authority {
    let id = text(raw, "id");
    let source = HostSource {
        id: id.into(),
        label: text(raw, "label").into(),
        offered: Vec::new(),
        projects: raw["projects"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| ProjectSource {
                id: text(p, "id").into(),
                label: text(p, "label").into(),
            })
            .collect(),
        sessions: raw["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| SessionSource {
                id: text(s, "id").into(),
                project: text(s, "project").into(),
                title: format!("Fil {}", text(s, "id")),
                state: "running".into(),
                turn: 1,
                journal: JournalSource {
                    epoch: format!("ep-{id}-{}", text(s, "id")),
                    retained_from: 1,
                    events: vec![Event {
                        seq: 1,
                        kind: "message".into(),
                        turn: Some(1),
                        request_id: None,
                        revision: None,
                        text: Some(text(s, "witness").into()),
                    }],
                },
            })
            .collect(),
        requests: Vec::new(),
    };
    Authority::new(
        source,
        text(raw, "profile"),
        raw["ownerGeneration"].as_u64().unwrap(),
        Operation::ALL,
        now_ms,
    )
}

/// Les champs attendus doivent figurer à l'identique ; les autres sont libres.
fn subset(expected: &Value, actual: &Value, at: &str) {
    match expected {
        Value::Object(fields) => {
            for (key, want) in fields {
                subset(want, &actual[key], &format!("{at}.{key}"));
            }
        }
        _ => assert_eq!(expected, actual, "{at}"),
    }
}

struct Replay {
    hosts: Vec<Authority>,
    tickets: Vec<(String, String, Ticket)>,
}

impl Replay {
    fn host(&mut self, id: &str) -> &mut Authority {
        self.hosts.iter_mut().find(|h| h.id() == id).expect("hôte des vecteurs")
    }

    fn pair_call(&self, step: &Value, gesture: Gesture) -> (String, PairCall) {
        let target = text(step, "host").to_owned();
        // L'invitation vient toujours de l'hôte qui l'a émise ; `host` est celui qui la reçoit.
        let ticket = self
            .tickets
            .iter()
            .find(|(_, i, _)| i == text(step, "invitation"))
            .map(|(_, _, t)| t.clone())
            .expect("invitation émise plus tôt");
        let account = step["account"].as_str().unwrap_or(&ticket.destination.account).to_owned();
        let client = step
            .get("client")
            .map(|c| serde_json::from_value(c.clone()).unwrap())
            .unwrap_or(ticket.destination.client);
        let mut call = PairCall::new(&ticket, text(step, "device"), &account, client, gesture);
        if let Some(profile) = step["destination"]["profile"].as_str() {
            call.destination.profile = profile.into();
        }
        if let Some(projects) = step["scope"].get("projects") {
            call.scope.projects = serde_json::from_value(projects.clone()).unwrap();
        }
        if let Some(duration) = step["scope"]["durationMs"].as_i64() {
            call.scope.duration_ms = duration;
        }
        if let Some(secret) = step["secret"].as_str() {
            call.secret = Secret::new(secret).unwrap();
        }
        (target, call)
    }

    fn call(&mut self, step: &Value) -> Result<Value, String> {
        let host = self.host(text(step, "host"));
        let device = text(step, "device");
        let grant = host.devices().into_iter().find(|d| d.device == device);
        let call = Call {
            contract: CONTRACT.into(),
            device: device.into(),
            account: grant.as_ref().map(|g| g.account.clone()).unwrap_or_default(),
            client: grant.as_ref().map_or(ClientKind::Mobile, |g| g.client),
            target: Target {
                host_id: host.id().into(),
                owner_generation: host.owner_generation(),
                grant_version: grant.map_or(0, |g| g.grant_version),
            },
            command: serde_json::from_value::<Command>(step["command"].clone()).expect("commande"),
        };
        match host.answer(&call) {
            Ok(Reply::Sessions(s)) => Ok(serde_json::json!({
                "kind": "sessions",
                "sessions": s.sessions.iter().map(|v| v.session_id.clone()).collect::<Vec<_>>(),
            })),
            Ok(Reply::Snapshot(s)) => Ok(serde_json::json!({
                "kind": "snapshot",
                "session": s.session_id,
                "texts": s.events.iter().filter_map(|e| e.text.clone()).collect::<Vec<_>>(),
            })),
            Ok(Reply::Welcome(w)) => Ok(serde_json::json!({"kind": "welcome", "projects": w.projects})),
            Ok(other) => Ok(serde_json::to_value(other).unwrap()),
            Err(refusal) => Err(code_name(&refusal.code)),
        }
    }
}

fn code_name<T: serde::Serialize>(code: &T) -> String {
    serde_json::to_value(code).unwrap().as_str().unwrap().to_owned()
}

fn check(case: &str, n: usize, step: &Value, outcome: Result<Value, String>) {
    let at = format!("{case}#{n}");
    match (step.get("expect"), outcome) {
        (None, _) => {}
        (Some(expect), Ok(value)) => {
            let want = expect.get("ok").unwrap_or_else(|| panic!("{at} : succès inattendu {value}"));
            subset(want, &value, &at);
        }
        (Some(expect), Err(code)) => {
            assert_eq!(expect["error"].as_str(), Some(code.as_str()), "{at}");
        }
    }
}

#[test]
fn pairing_vectors_replay_offline_on_the_host_double() {
    let vectors: Value = serde_json::from_str(VECTORS).expect("vectors.json");
    assert_eq!(vectors["contract"], CONTRACT);
    assert_eq!(vectors["transport"], Value::Null, "aucun transport annoncé");
    assert_eq!(vectors["protectedDelivery"], false);
    let now = vectors["nowMs"].as_i64().unwrap();
    let mut covered = std::collections::BTreeSet::new();
    let mut steps = 0;
    for case in vectors["cases"].as_array().unwrap() {
        let name = text(case, "id");
        for c in case["covers"].as_array().unwrap() {
            covered.insert(c.as_str().unwrap().to_owned());
        }
        let mut replay = Replay {
            hosts: vectors["hosts"].as_array().unwrap().iter().map(|h| build(h, now)).collect(),
            tickets: Vec::new(),
        };
        for (n, step) in case["steps"].as_array().unwrap().iter().enumerate() {
            steps += 1;
            let host_id = text(step, "host").to_owned();
            let outcome: Result<Value, String> = match text(step, "op") {
                "invite" => {
                    let o = &step["offer"];
                    let offer = Offer {
                        account: text(o, "account").into(),
                        client: serde_json::from_value(o["client"].clone()).unwrap(),
                        scope: Scope {
                            projects: serde_json::from_value(o["projects"].clone()).unwrap(),
                            operations: serde_json::from_value(o["operations"].clone()).unwrap(),
                            duration_ms: o["durationMs"].as_i64().unwrap(),
                        },
                        ttl_ms: o["ttlMs"].as_i64().unwrap(),
                    };
                    let secret = Secret::new(text(step, "secret")).unwrap();
                    match replay.host(&host_id).invite(offer, secret) {
                        Ok(issued) => {
                            let value = serde_json::to_value(&issued.view).unwrap();
                            replay.tickets.push((host_id.clone(), issued.view.id.clone(), issued.ticket));
                            Ok(value)
                        }
                        Err(code) => Err(code_name(&code)),
                    }
                }
                op @ ("claim" | "receipt") => {
                    let gesture = if op == "claim" { Gesture::Claim } else { Gesture::Receipt };
                    let (target, call) = replay.pair_call(step, gesture);
                    let result = replay.host(&target).pair(&call);
                    if step["lose"] == true {
                        // Réponse perdue : l'hôte a tranché, l'appareil n'en sait rien.
                        Ok(Value::Null)
                    } else {
                        result.map(|p| serde_json::to_value(p).unwrap()).map_err(|c| code_name(&c))
                    }
                }
                "cancel" => Ok(Value::Bool(replay.host(&host_id).cancel_invitation(text(step, "invitation")))),
                "revoke" => Ok(Value::Bool(replay.host(&host_id).revoke(text(step, "device")))),
                "restrict" => replay
                    .host(&host_id)
                    .restrict(
                        text(step, "device"),
                        serde_json::from_value(step["projects"].clone()).unwrap(),
                        serde_json::from_value(step["operations"].clone()).unwrap(),
                    )
                    .map(|g| serde_json::to_value(g).unwrap())
                    .map_err(|r| code_name(&r.code)),
                "clock" => {
                    replay.host(&host_id).now_ms = step["nowMs"].as_i64().unwrap();
                    Ok(Value::Null)
                }
                "change_owner" => {
                    replay.host(&host_id).change_owner();
                    Ok(Value::Null)
                }
                "call" => replay.call(step),
                other => panic!("{name}#{n} : geste inconnu {other}"),
            };
            check(name, n, step, outcome);
            let host = replay.host(&host_id);
            if let Some(devices) = step.get("devices") {
                let mut active: Vec<String> = host
                    .devices()
                    .into_iter()
                    .filter(|d| d.state == DeviceState::Active)
                    .map(|d| d.device)
                    .collect();
                active.sort();
                let want: Vec<String> = serde_json::from_value(devices["active"].clone()).unwrap();
                assert_eq!(active, want, "{name}#{n} actifs");
                assert_eq!(
                    host.devices().len() as u64,
                    devices["total"].as_u64().unwrap(),
                    "{name}#{n} total"
                );
            }
            if let Some(invitation) = step.get("invitationState") {
                let view = host
                    .invitations()
                    .into_iter()
                    .find(|i| i.id == text(invitation, "id"))
                    .expect("invitation");
                assert_eq!(code_name(&view.state), text(invitation, "state"), "{name}#{n}");
            }
            if let Some(rights) = step.get("rights") {
                let change = host.rights_receipt(text(rights, "device")).expect("reçu de droits");
                assert_eq!(code_name(&change.kind), text(rights, "kind"), "{name}#{n}");
                assert_eq!(change.applied_at_ms.is_some(), rights["applied"] == true, "{name}#{n}");
            }
            if let Some(admitted) = step["admitted"].as_u64() {
                assert_eq!(u64::from(host.admitted()), admitted, "{name}#{n}");
            }
        }
    }
    assert_eq!(
        covered.into_iter().collect::<Vec<_>>(),
        ["MOB-02.1", "MOB-02.2", "MOB-02.3"],
        "chaque critère MOB-02 a ses vecteurs"
    );
    assert!(steps >= 40, "{steps} étapes");
}
