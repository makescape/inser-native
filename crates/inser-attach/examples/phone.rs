//! Un téléphone en ligne de commande, sur la même bibliothèque que l'application : de quoi vérifier un Inser
//! réel sans simulateur. Rien n'est gardé : l'identité disparaît avec le programme.
//!
//! ```sh
//! cargo run -p inser-attach --example phone      # puis coller le code sur l'entrée
//! ```
//!
//! Ensuite, une commande par ligne : `sessions`, `open <n°>`, `allow`, `deny`, `send <texte>`, `receipt`,
//! `watch <nom>` (suivre sous ce nom), `leave`, `quit`.

use std::io::BufRead as _;
use std::sync::Arc;
use std::time::{Duration, Instant};

use inser_attach::device::{prepare, read_code, view, Device, Outcome, Proof, ReadAsk, WriteAsk};
use inser_attach::harness::attachment::link::code::PhoneTicket;
use inser_attach::harness::attachment::link::line::Cancel;
use inser_attach::harness::attachment::link::random;
use inser_attach::harness::attachment::pairing::Gesture;
use serde_json::{json, Value};

fn soon() -> Instant {
    Instant::now() + Duration::from_secs(28)
}

struct Phone {
    device: Arc<Device>,
    code: PhoneTicket,
    target: Value,
    session: Value,
    request: Value,
    proof: Option<Proof>,
    keys: u32,
    watch: Cancel,
}

fn told(outcome: &Outcome) -> Value {
    serde_json::to_value(outcome).unwrap()
}

impl Phone {
    fn read(&self, command: Value) -> Value {
        let ask = json!({ "endpoint": self.code.endpoint, "target": self.target, "command": command });
        let ask: ReadAsk = serde_json::from_value(ask).unwrap();
        told(&self.device.read(ask, soon(), &Cancel::default()))
    }

    fn write(&mut self, method: &str, mut params: Value, turn: Option<Value>) -> Value {
        self.keys += 1;
        params["key"] = format!("phone-{}-{}", std::process::id(), self.keys).into();
        let destination = &self.code.ticket.destination;
        let mut ask = json!({
            "target": self.target, "account": destination.account, "profile": destination.profile,
            "projectId": self.session["projectId"], "command": { "method": method, "params": params },
        });
        if let Some(turn) = turn {
            ask["turn"] = turn;
        }
        let Some(ready) = serde_json::from_value::<WriteAsk>(ask).ok().and_then(prepare) else { return json!("impossible") };
        let outcome = self.device.write(&self.code.endpoint, &ready.proof, &ready.ask, soon(), &Cancel::default());
        self.proof = Some(ready.proof);
        told(&outcome)
    }

    fn open(&mut self) -> Value {
        let snapshot = self.read(json!({ "method": "snapshot", "params": { "session": self.session["sessionId"] } }));
        let thread = &snapshot["value"]["value"];
        self.request = match thread["activeRequests"][0]["requestId"].as_str() {
            Some(id) => self.read(json!({ "method": "request", "params": { "request": id } }))["value"]["value"].clone(),
            None => Value::Null,
        };
        let turn = thread["events"].as_array().and_then(|e| e.iter().filter_map(|e| e["turn"].as_u64()).max());
        self.session["turn"] = json!(turn.or(self.session["turn"].as_u64()));
        let last = thread["events"].as_array().and_then(|e| e.iter().rev().find_map(|e| e["text"].as_str()));
        json!({ "outcome": snapshot["outcome"], "events": thread["events"].as_array().map(Vec::len), "last": last, "request": self.request })
    }

    fn decide(&mut self, decision: &str) -> Value {
        let r = self.request.clone();
        let params = json!({ "session": r["sessionId"], "request": r["requestId"], "revision": r["revision"], "decision": decision });
        self.write("decide", params, Some(r["turn"].clone()))
    }
}

fn main() {
    let mut lines = std::io::stdin().lock().lines().map_while(Result::ok);
    let Some(code) = lines.next().and_then(|text| read_code(&text).ok()) else {
        eprintln!("ce n'est pas un code d'iPhone");
        std::process::exit(2);
    };
    let mut seed = [0u8; 32];
    assert!(random(&mut seed));
    let device = Arc::new(Device::open(&seed).unwrap());
    println!("{}", json!({ "phone": device.id(), "code": view(&code) }));
    println!("{}", told(&device.pair(&code, Gesture::Claim, soon(), &Cancel::default())));
    let target = json!({ "hostId": code.ticket.destination.host_id, "ownerGeneration": 0, "grantVersion": 0 });
    let mut phone = Phone { device, code, target, session: Value::Null, request: Value::Null, proof: None, keys: 0, watch: Cancel::default() };
    let hello = phone.read(json!({ "method": "hello" }));
    let w = &hello["value"]["value"];
    phone.target = json!({ "hostId": w["host"]["id"], "ownerGeneration": w["ownerGeneration"], "grantVersion": w["grantVersion"] });
    println!("{hello}");
    for line in lines {
        let (command, rest) = line.trim().split_once(' ').unwrap_or((line.trim(), ""));
        let answer = match command {
            "sessions" => phone.read(json!({ "method": "sessions" })),
            "open" => {
                let sessions = phone.read(json!({ "method": "sessions" }));
                phone.session = sessions["value"]["value"]["sessions"][rest.parse().unwrap_or(0)].clone();
                phone.open()
            }
            "allow" | "deny" => phone.decide(command),
            "send" => {
                let params = json!({ "session": phone.session["sessionId"], "turn": phone.session["turn"], "text": rest });
                phone.write("send", params, None)
            }
            "receipt" => match &phone.proof {
                Some(proof) => {
                    let target = serde_json::from_value(phone.target.clone()).unwrap();
                    told(&phone.device.receipt(&phone.code.endpoint, target, proof, soon(), &Cancel::default()))
                }
                None => json!("rien n'a été envoyé"),
            },
            "watch" | "leave" => {
                std::mem::take(&mut phone.watch).cancel();
                if command == "watch" {
                    let (device, to, cancel, name) = (phone.device.clone(), phone.code.endpoint.clone(), phone.watch.clone(), rest.to_owned());
                    let host = phone.target["hostId"].as_str().unwrap_or_default().to_owned();
                    std::thread::spawn(move || {
                        device.watch(&to, &host, Some(&name).filter(|n| !n.is_empty()).map(String::as_str), &cancel, |signal| println!("{}", json!(signal)));
                    });
                }
                json!(command)
            }
            "quit" => break,
            _ => json!("sessions, open <n°>, allow, deny, send <texte>, receipt, watch <nom>, leave, quit"),
        };
        println!("{answer}");
    }
}
