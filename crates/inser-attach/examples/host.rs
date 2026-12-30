//! Un hôte d'essai pour l'application mobile : le vrai hôte et sa vraie porte, un harness simulé qui compte
//! ses effets, un projet factice. Rien de l'utilisateur n'est lu.
//!
//! ```sh
//! cargo run -p inser-attach --example host -- "$(mktemp -d)"
//! ```
//!
//! Une commande par ligne sur l'entrée, une ligne JSON en réponse. `help` les donne. En développement
//! seulement : une construction publiée n'a pas de porte.
#![cfg_attr(not(debug_assertions), allow(unused))]

#[path = "../tests/support/mod.rs"]
mod support;

use std::io::BufRead as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use inser_core::harness::attachment::link::host::{answering, reading};
use serde_json::{json, Value};
use support::*;

const HELP: &str = "code [lire|répondre|envoyer], ask <résumé>, reserve <résumé>, say <texte>, answer (le poste répond le premier), \
slow <ms>, down, up, restrict, revoke, close, open, status, quit";

#[cfg(not(debug_assertions))]
fn main() {
    eprintln!("en développement seulement : sans --release");
    std::process::exit(2);
}

#[cfg(debug_assertions)]
fn main() {
    let Some(dir) = std::env::args().nth(1).map(PathBuf::from).filter(|d| d.is_dir()) else {
        eprintln!("usage : host <dossier jetable existant>");
        std::process::exit(2);
    };
    let harness = Harness::new();
    let (host, port) = open(&dir.join("mac"), &harness);
    let cards = Arc::new(AtomicUsize::new(0));
    let tell = |value: Value| println!("{value}");
    tell(json!({ "ready": true, "port": port, "host": host.id(), "help": HELP }));
    for line in std::io::stdin().lock().lines().map_while(Result::ok) {
        let (command, rest) = line.trim().split_once(' ').unwrap_or((line.trim(), ""));
        let phones = || host.overview().devices.into_iter().map(|d| d.view.device).collect::<Vec<_>>();
        let ask = |reserved: bool| {
            let card = format!("card-{}", cards.fetch_add(1, Ordering::SeqCst) + 1);
            harness.ask(&card, if rest.is_empty() { "Écrire src/lib.rs" } else { rest }, reserved);
            host.poke();
            json!({ "card": card })
        };
        let answer = match command {
            "code" => {
                let operations = match rest {
                    "lire" => reading(),
                    "répondre" => answering(),
                    _ => everything(),
                };
                json!({ "code": *invite(&host, operations).code })
            }
            "ask" => ask(false),
            "reserve" => ask(true),
            "say" => {
                harness.say(1, "message", rest);
                host.poke();
                json!({ "said": rest })
            }
            "answer" => {
                let first = harness.bench().asked.pop();
                host.poke();
                json!({ "answered": first.map(|a| a.card) })
            }
            "slow" => {
                let ms = rest.parse().unwrap_or(0);
                harness.bench().slow = Duration::from_millis(ms);
                json!({ "slow": ms })
            }
            "down" | "up" => {
                harness.bench().down = command == "down";
                host.poke();
                json!({ "down": command == "down" })
            }
            "restrict" => {
                let done: Vec<bool> = phones().iter().map(|d| host.restrict(d, [PROJECT.to_owned()].into(), reading()).is_ok()).collect();
                json!({ "restricted": done })
            }
            "revoke" => json!({ "revoked": phones().iter().map(|d| host.revoke(d)).collect::<Vec<_>>().len() }),
            "close" => json!({ "closed": host.close_door().is_ok() }),
            "open" => json!({ "port": host.open_door().ok() }),
            "status" => {
                let seen = host.overview();
                let bench = harness.bench();
                json!({
                    "effects": harness.effects.load(Ordering::SeqCst),
                    "decided": bench.decided.iter().map(|(card, d)| json!({ "card": card, "decision": d })).collect::<Vec<_>>(),
                    "posted": bench.posted,
                    "asked": bench.asked.len(),
                    "port": seen.door,
                    "phones": seen.devices.iter().map(|d| json!({ "device": d.view.device, "state": d.view.state, "following": d.connected })).collect::<Vec<_>>(),
                })
            }
            "quit" => break,
            _ => json!({ "help": HELP }),
        };
        tell(answer);
    }
}
