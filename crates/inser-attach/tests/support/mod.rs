//! Un harness simulé derrière le vrai hôte. Il compte ses effets : c'est lui qui fait foi, jamais un écran.
//! Partagé par les essais et par `examples/host.rs`.
#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use inser_core::harness::attachment::link::host::{answering, sending, Folder, Host, Invite, Invited};
use inser_core::harness::attachment::link::system_clock;
use inser_core::harness::attachment::live::{Act, Asked, Board, Closed, Effect, Line, Order, Post, Source, Thread, Unserved};
use inser_core::harness::attachment::{ClientKind, Code, Decision, Event, Operation, Refusal};
use inser_core::harness::mobile::ProjectSource;

pub const PROJECT: &str = "p-demo";
pub const SESSION: &str = "s-demo";
pub const HOUR: i64 = 3_600_000;

#[derive(Default)]
pub struct Bench {
    pub asked: Vec<Asked>,
    closed: Vec<Closed>,
    lines: BTreeMap<String, Vec<Line>>,
    /// Le temps que met le harness à répondre à une écriture.
    pub slow: Duration,
    pub down: bool,
    pub decided: Vec<(String, Decision)>,
    pub posted: Vec<String>,
}

#[derive(Default)]
pub struct Harness {
    bench: Mutex<Bench>,
    pub effects: AtomicUsize,
}

impl Harness {
    pub fn new() -> Arc<Self> {
        let harness = Arc::new(Self::default());
        harness.say(1, "message.user", "Lis le guide du projet de démonstration");
        harness.say(1, "message", "Lu. Je peux commencer.");
        harness
    }

    pub fn bench(&self) -> MutexGuard<'_, Bench> {
        self.bench.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn say(&self, turn: u32, kind: &str, text: &str) {
        let mut bench = self.bench();
        let lines = bench.lines.entry(SESSION.into()).or_default();
        let event = Event { seq: 0, kind: kind.into(), turn: Some(turn), request_id: None, revision: None, text: Some(text.into()) };
        lines.push(Line { mark: format!("{}:{text}", lines.len()), event });
    }

    fn turn(&self) -> u32 {
        self.bench().lines[SESSION].iter().filter_map(|l| l.event.turn).max().unwrap_or(0)
    }

    pub fn ask(&self, card: &str, summary: &str, deny_only: bool) {
        let turn = self.turn();
        self.bench().asked.push(Asked {
            card: card.into(),
            session: SESSION.into(),
            turn,
            effect: "fs.write".into(),
            summary: summary.into(),
            detail: vec!["--- avant".into(), "+++ après".into(), "+une ligne".into()],
            incomplete: false,
            deny_only,
        });
    }

    fn pause(&self) {
        let slow = self.bench().slow;
        std::thread::sleep(slow);
    }
}

impl Source for Harness {
    fn offer(&self) -> Result<BTreeSet<Operation>, Unserved> {
        if self.bench().down { Err(Unserved::NotReady) } else { Ok(everything()) }
    }

    fn board(&self) -> Result<Board, Unserved> {
        let turn = self.turn();
        let bench = self.bench();
        let state = if bench.asked.is_empty() { "idle" } else { "waiting" };
        Ok(Board {
            projects: vec![ProjectSource { id: PROJECT.into(), label: "démonstration".into() }],
            threads: vec![Thread { id: SESSION.into(), project: PROJECT.into(), title: "Lire le guide".into(), state: state.into(), turn }],
            asked: bench.asked.clone(),
            closed: bench.closed.clone(),
        })
    }

    fn lines(&self, session: &str) -> Result<Vec<Line>, Unserved> {
        Ok(self.bench().lines.get(session).cloned().unwrap_or_default())
    }

    fn decide(&self, order: &Order) -> Effect {
        self.pause();
        let mut bench = self.bench();
        let before = bench.asked.len();
        bench.asked.retain(|a| a.card != order.card);
        if bench.asked.len() == before {
            return Effect::Refused(Refusal::new(Code::RequestResolved));
        }
        bench.decided.push((order.card.clone(), order.decision));
        self.effects.fetch_add(1, Ordering::SeqCst);
        Effect::Applied
    }

    fn send(&self, post: &Post, text: &str) -> Effect {
        self.pause();
        if self.turn() != post.turn {
            return Effect::Refused(Refusal::new(Code::TurnChanged));
        }
        self.bench().posted.push(text.into());
        self.effects.fetch_add(1, Ordering::SeqCst);
        self.say(post.turn + 1, "message.user", text);
        self.say(post.turn + 1, "message", &format!("Reçu : {text}"));
        Effect::Applied
    }

    fn evidence(&self, _: &Act) -> Option<bool> {
        None
    }
}

pub fn everything() -> BTreeSet<Operation> {
    &answering() | &sending()
}

/// Un hôte sur ce dossier, accès et porte ouverts. Une construction publiée n'a pas de porte.
#[cfg(debug_assertions)]
pub fn open(profile: &std::path::Path, harness: &Arc<Harness>) -> (Host, u16) {
    std::fs::create_dir_all(profile).unwrap();
    let folder = Folder::open(profile).unwrap();
    let host = Host::open(&folder, "Mac de démonstration", "inser", harness.clone(), system_clock(), Box::new(|| ())).unwrap();
    host.start().unwrap();
    let port = host.open_door().unwrap();
    (host, port)
}

pub fn invite(host: &Host, operations: BTreeSet<Operation>) -> Invited {
    host.invite(Invite {
        client: ClientKind::Mobile,
        projects: [PROJECT.to_owned()].into(),
        operations,
        duration_ms: HOUR,
        ttl_ms: 10 * 60_000,
    })
    .unwrap()
}
