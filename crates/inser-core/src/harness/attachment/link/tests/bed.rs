//! Un harness d'essai derrière un vrai hôte, un vrai socket et de vraies clés.

use std::collections::{BTreeMap, BTreeSet};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::super::super::live::{Act, Asked, Board, Closed, Effect, Line, Order, Post, Source, Thread, Unserved};
use super::super::super::pairing::Paired;
use super::super::super::{ClientKind, Code, Decision, Event, Operation, Refusal, Resolution};
use super::super::code::{read_ticket, ticket_code};
use super::super::device::Device;
use super::super::host::{answering, sending, Folder, Host, Invite};
use super::super::Clock;
use crate::harness::mobile::{ProjectSource, ResolvedBy};

pub const NOW: i64 = 1_800_000_000_000;
pub const HOUR: i64 = 3_600_000;
pub const MINUTE: i64 = 60_000;

/// Ce que le harness d'essai répond à une décision ou à un message.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Fate {
    Applied,
    /// Prise, mais la réponse n'arrive jamais.
    AppliedThenLost,
    LostBefore,
    /// Arrêtée avant le daemon : rien n'est parti.
    Stopped,
}

pub struct Bench {
    pub offer: Result<BTreeSet<Operation>, Unserved>,
    pub board: Board,
    pub lines: BTreeMap<String, Vec<Line>>,
    pub fate: Fate,
    pub evidence: Option<bool>,
    /// Les messages pris, dans l'ordre.
    pub posts: Vec<(Post, String)>,
}

/// Comme les daemons : une carte ne reçoit qu'une réponse, la première.
pub struct FakeHarness {
    pub bench: Mutex<Bench>,
    pub effects: AtomicUsize,
    pub reads: AtomicUsize,
    pub delay: Mutex<Duration>,
    /// Tenu par un essai, il fait attendre la lecture des demandes.
    pub gate: Mutex<()>,
}

impl FakeHarness {
    pub fn new(witness: &str) -> Arc<Self> {
        let project = |id: &str, label: &str| ProjectSource { id: id.into(), label: label.into() };
        let thread = |id: &str, project: &str| Thread {
            id: id.into(),
            project: project.into(),
            title: format!("Fil de {witness}"),
            state: "idle".into(),
            turn: 1,
        };
        let bench = Bench {
            offer: Ok(answering()),
            board: Board {
                projects: vec![project("proj-1", "demo"), project("proj-2", "réservé")],
                threads: vec![thread("ses-1", "proj-1"), thread("ses-9", "proj-2")],
                ..Board::default()
            },
            lines: BTreeMap::new(),
            fate: Fate::Applied,
            evidence: None,
            posts: Vec::new(),
        };
        let harness = Arc::new(Self {
            bench: Mutex::new(bench),
            effects: AtomicUsize::new(0),
            reads: AtomicUsize::new(0),
            delay: Mutex::new(Duration::ZERO),
            gate: Mutex::new(()),
        });
        harness.say("ses-1", witness);
        harness.say("ses-9", "réservé");
        harness
    }

    pub fn say(&self, session: &str, text: &str) {
        self.say_at(session, 1, text);
    }

    pub fn say_at(&self, session: &str, turn: u32, text: &str) {
        let mut bench = self.bench.lock().unwrap();
        let lines = bench.lines.entry(session.into()).or_default();
        let event = Event {
            seq: 0,
            kind: "message".into(),
            turn: Some(turn),
            request_id: None,
            revision: None,
            text: Some(text.into()),
        };
        lines.push(Line { mark: format!("{}:{text}", lines.len()), event });
    }

    pub fn state(&self, session: &str, state: &str) {
        let mut bench = self.bench.lock().unwrap();
        bench.board.threads.iter_mut().find(|t| t.id == session).unwrap().state = state.into();
    }

    pub fn ask(&self, card: &str, detail: &str) {
        self.bench.lock().unwrap().board.asked.push(Asked {
            card: card.into(),
            session: "ses-1".into(),
            turn: 1,
            effect: "fs.write".into(),
            summary: "Écrire src/lib.rs".into(),
            detail: detail.lines().map(Into::into).collect(),
            incomplete: false,
            deny_only: false,
        });
    }

    /// Le poste répond : la carte se ferme si elle était encore ouverte.
    pub fn answer_here(&self, card: &str, decision: Decision) -> bool {
        self.take(card, decision, true)
    }

    fn take(&self, card: &str, decision: Decision, here: bool) -> bool {
        let mut bench = self.bench.lock().unwrap();
        let before = bench.board.asked.len();
        bench.board.asked.retain(|a| a.card != card);
        let taken = bench.board.asked.len() < before;
        if taken {
            self.effects.fetch_add(1, Ordering::SeqCst);
            if here {
                bench.board.closed.push(Closed { card: card.into(), decision: Some(decision) });
            }
        }
        taken
    }
}

impl Source for FakeHarness {
    fn offer(&self) -> Result<BTreeSet<Operation>, Unserved> {
        self.bench.lock().unwrap().offer.clone()
    }

    fn board(&self) -> Result<Board, Unserved> {
        drop(self.gate.lock().unwrap());
        Ok(self.bench.lock().unwrap().board.clone())
    }

    fn lines(&self, session: &str) -> Result<Vec<Line>, Unserved> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        Ok(self.bench.lock().unwrap().lines.get(session).cloned().unwrap_or_default())
    }

    fn decide(&self, order: &Order) -> Effect {
        std::thread::sleep(*self.delay.lock().unwrap());
        let fate = self.bench.lock().unwrap().fate;
        if fate == Fate::LostBefore {
            return Effect::Uncertain;
        }
        if fate == Fate::Stopped {
            return Effect::Refused(Refusal::new(Code::HostRefused));
        }
        match (self.take(&order.card, order.decision, false), fate) {
            (true, Fate::Applied) => Effect::Applied,
            (true, _) => Effect::Uncertain,
            (false, _) => Effect::Refused(Refusal {
                resolution: Some(Resolution { decision: Decision::Deny, revision: 1, at_ms: NOW, by: ResolvedBy::Host }),
                ..Refusal::new(Code::RequestResolved)
            }),
        }
    }

    fn send(&self, post: &Post, text: &str) -> Effect {
        std::thread::sleep(*self.delay.lock().unwrap());
        let mut bench = self.bench.lock().unwrap();
        if bench.fate == Fate::LostBefore {
            return Effect::Uncertain;
        }
        // Comme les daemons : le dernier tour du fil doit être celui que l'appareil a vu.
        let last = bench.lines[&post.session].iter().filter_map(|l| l.event.turn).max().unwrap_or(0);
        if last != post.turn {
            return Effect::Refused(Refusal::new(Code::TurnChanged));
        }
        self.effects.fetch_add(1, Ordering::SeqCst);
        bench.posts.push((post.clone(), text.to_owned()));
        let fate = bench.fate;
        drop(bench);
        self.say_at(&post.session, post.turn + 1, text);
        if fate == Fate::Applied { Effect::Applied } else { Effect::Uncertain }
    }

    fn evidence(&self, _: &Act) -> Option<bool> {
        self.bench.lock().unwrap().evidence
    }
}

pub struct Bed {
    pub base: tempfile::TempDir,
    pub now: Arc<AtomicI64>,
}

impl Bed {
    pub fn new() -> Self {
        Self { base: tempfile::tempdir().unwrap(), now: Arc::new(AtomicI64::new(NOW)) }
    }

    pub fn clock(&self) -> Clock {
        let now = self.now.clone();
        Arc::new(move || now.load(Ordering::SeqCst))
    }

    pub fn advance(&self, ms: i64) {
        self.now.fetch_add(ms, Ordering::SeqCst);
    }

    pub fn profile(&self, name: &str) -> PathBuf {
        let dir = self.base.path().join(name);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Un hôte « Atelier », comme tous les autres : seule sa clé le distingue.
    pub fn host(&self, name: &str, harness: &Arc<FakeHarness>) -> Host {
        let folder = Folder::open(&self.profile(name)).unwrap();
        Host::open(&folder, "Atelier", "profil", harness.clone(), self.clock(), Box::new(|| ())).unwrap()
    }

    pub fn open_host(&self, name: &str, harness: &Arc<FakeHarness>) -> Host {
        let host = self.host(name, harness);
        host.start().unwrap();
        host
    }

    pub fn device(&self, name: &str) -> Device {
        let folder = Folder::open(&self.profile(name)).unwrap();
        Device::open(&folder, ClientKind::Desktop, self.clock()).unwrap()
    }
}

pub fn invite(operations: BTreeSet<Operation>) -> Invite {
    Invite {
        client: ClientKind::Desktop,
        projects: ["proj-1".to_owned()].into(),
        operations,
        duration_ms: HOUR,
        ttl_ms: 10 * MINUTE,
    }
}

/// Tout ce qu'un ordinateur peut demander : lire, répondre une fois, envoyer.
pub fn everything() -> BTreeSet<Operation> {
    &answering() | &sending()
}

pub fn code(host: &Host) -> String {
    host.invite(invite(answering())).unwrap().code.to_string()
}

pub fn pair(host: &Host, device: &mut Device) -> Paired {
    device.join(&code(host)).unwrap()
}

/// Le même code, présenté à travers un autre socket.
pub fn through(code: &str, socket: &Path) -> String {
    ticket_code(&read_ticket(code).unwrap().0, socket).unwrap()
}

pub fn texts(device: &Device, host: &str, session: &str) -> Vec<String> {
    let timeline = device.remote(host).and_then(|r| r.timeline(session));
    timeline.map(|t| t.events().iter().filter_map(|e| e.text.clone()).collect()).unwrap_or_default()
}

pub fn seqs(device: &Device, host: &str, session: &str) -> Vec<u64> {
    let timeline = device.remote(host).and_then(|r| r.timeline(session));
    timeline.map(|t| t.events().iter().map(|e| e.seq).collect()).unwrap_or_default()
}

/// La seule demande ouverte du fil suivi.
pub fn open_request(device: &Device, host: &str) -> String {
    let timeline = device.remote(host).and_then(|r| r.timeline("ses-1")).unwrap();
    assert_eq!(timeline.active().len(), 1);
    timeline.active()[0].request_id.clone()
}

/// Un fil entre l'appareil et l'hôte qui coupe la réponse après un nombre d'octets choisi.
pub struct Wirecut {
    pub socket: PathBuf,
    /// Octets de l'hôte laissés passer sur les prochaines connexions ; `usize::MAX` : tous.
    pub limits: Arc<Mutex<Vec<usize>>>,
}

impl Wirecut {
    pub fn new(folder: &Path, host: PathBuf) -> Self {
        let dir = crate::harness::private_files::private_dir(&folder.join("fil")).unwrap();
        let socket = dir.join("s");
        let listener = UnixListener::bind(&socket).unwrap();
        let limits: Arc<Mutex<Vec<usize>>> = Arc::default();
        let next = limits.clone();
        std::thread::spawn(move || {
            for near in listener.incoming().flatten() {
                let mut plan = next.lock().unwrap();
                let limit = if plan.is_empty() { usize::MAX } else { plan.remove(0) };
                drop(plan);
                let far = UnixStream::connect(&host).unwrap();
                relay(near, far, limit);
            }
        });
        Self { socket, limits }
    }

    pub fn cut_after(&self, bytes: usize) {
        self.limits.lock().unwrap().push(bytes);
    }

    pub fn pass(&self, connections: usize) {
        self.limits.lock().unwrap().extend(std::iter::repeat_n(usize::MAX, connections));
    }
}

pub fn relay(near: UnixStream, far: UnixStream, limit: usize) {
    use std::io::{Read as _, Write as _};
    let (mut from_near, mut to_far) = (near.try_clone().unwrap(), far.try_clone().unwrap());
    std::thread::spawn(move || {
        let _ = std::io::copy(&mut from_near, &mut to_far);
        let _ = to_far.shutdown(std::net::Shutdown::Write);
    });
    std::thread::spawn(move || {
        let (mut from, mut to, mut left) = (far, near, limit);
        let mut buffer = [0u8; 4096];
        while left > 0 {
            let want = left.min(buffer.len());
            match from.read(&mut buffer[..want]) {
                Ok(n) if n > 0 && to.write_all(&buffer[..n]).is_ok() => left -= n,
                _ => break,
            }
        }
        let _ = to.shutdown(std::net::Shutdown::Both);
        let _ = from.shutdown(std::net::Shutdown::Both);
    });
}
