//! La boucle du programme : une écoute à la fois.
use std::io::{BufRead, Write};
use std::sync::mpsc::{Sender, channel};
use std::time::{Duration, Instant};

use inser_voice::protocol::{Access, Command, Event, Failure, Speech};
use inser_voice::sound::{RATE, level};

use crate::engine::{self, Engine, Job};
use crate::microphone::{self, Capture, Player};

/// Au-delà, l'écoute s'arrête d'elle-même et transcrit ce qu'elle a.
const LONGEST: usize = 10 * 60 * RATE;
/// L'essai du micro.
const TEST: usize = 10 * RATE;
/// Le mot en cours quand on clique sur Stop.
const TAIL: Duration = Duration::from_millis(200);
/// Un micro ouvert donne du son vingt fois par seconde, même dans le silence.
const DEAF: Duration = Duration::from_secs(3);

pub enum Message {
    Command(Command),
    /// Inser est parti.
    Gone,
    Access { id: u64, granted: bool },
    Sound { id: u64, pcm: Vec<f32> },
    /// Le moteur abandonne cette dictée.
    Lost { id: u64, why: Failure, detail: String },
}

pub fn send(event: &Event) {
    let Ok(mut line) = serde_json::to_vec(event) else { return };
    line.push(b'\n');
    let mut out = std::io::stdout().lock();
    if out.write_all(&line).and_then(|()| out.flush()).is_err() { quit() }
}

/// Sans rien démonter : le moteur ne supporte pas d'être détruit pendant qu'il calcule.
fn quit() -> ! {
    unsafe extern "C" { fn _exit(code: i32) -> !; }
    // SAFETY: termine le processus, sans condition.
    unsafe { _exit(0) }
}

struct Listening {
    id: u64,
    microphones: Vec<String>,
    /// `Some` : l'essai du micro, gardé ici pour la réécoute. Sinon, tout va au moteur.
    tape: Option<Vec<f32>>,
    capture: Option<Capture>,
    samples: usize,
    heard: Instant,
    /// Stop demandé : terminer à cette heure-là.
    until: Option<Instant>,
}

struct Worker {
    messages: Sender<Message>,
    engine: Engine,
    current: Option<Listening>,
    /// Le dernier essai du micro. Il n'est jamais écrit et part avec le programme.
    tape: Vec<f32>,
    player: Option<Player>,
    /// La dernière position annoncée.
    told: f32,
}

pub fn run() {
    let (tx, rx) = channel();
    let orders = tx.clone();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            // Un ordre inconnu vient d'un Inser plus récent : l'ignorer vaut mieux que s'arrêter.
            if let Ok(command) = serde_json::from_str(&line) && orders.send(Message::Command(command)).is_err() { break }
        }
        let _ = orders.send(Message::Gone);
    });
    let mut w = Worker { engine: Engine::new(tx.clone()), messages: tx, current: None, tape: Vec::new(), player: None, told: 0. };
    loop {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(Message::Command(command)) => w.obey(command),
            Ok(Message::Gone) => quit(),
            Ok(Message::Access { id, granted }) => w.access(id, granted),
            Ok(Message::Sound { id, pcm }) => w.sound(id, pcm),
            Ok(Message::Lost { id, why, detail }) => {
                // Le micro se ferme si elle écoutait encore.
                if w.current.as_ref().is_some_and(|l| l.id == id) { w.current = None }
                send(&Event::Failed { id: Some(id), why, detail });
            }
            Err(_) => {}
        }
        w.watch();
    }
}

impl Worker {
    fn obey(&mut self, command: Command) {
        match command {
            Command::Load { model, silence, hardware } => self.engine.send(Job::Load { model, silence, hardware }),
            Command::Devices => send(&Event::Devices { devices: microphone::list(), access: microphone::access(), cards: engine::cards() }),
            Command::Start { id, microphones, speech } => self.start(id, microphones, Some(speech)),
            Command::Test { id, microphones } => self.start(id, microphones, None),
            Command::Stop { id } => {
                if let Some(l) = self.current.as_mut().filter(|l| l.id == id && l.until.is_none()) {
                    l.until = Some(Instant::now() + if l.capture.is_some() { TAIL } else { Duration::ZERO });
                }
            }
            Command::Cancel { id } => {
                if self.current.as_ref().is_some_and(|l| l.id == id) { self.current = None }
                self.engine.drop_dictation();
            }
            Command::Play { from } => {
                self.player = None;
                let start = ((from.max(0.) * RATE as f32) as usize).min(self.tape.len());
                if start == self.tape.len() { return send(&Event::Playing { at: 0., on: false }) }
                match Player::open(&self.tape[start..]) {
                    Ok(player) => {
                        self.player = Some(player);
                        self.told = from;
                        send(&Event::Playing { at: from, on: true });
                    }
                    Err(detail) => send(&Event::Failed { id: None, why: Failure::PlaybackFailed, detail }),
                }
            }
            Command::Pause => if self.player.take().is_some() { send(&Event::Playing { at: self.told, on: false }) },
            Command::Forget => (self.player, self.tape) = (None, Vec::new()),
        }
    }

    fn start(&mut self, id: u64, microphones: Vec<String>, speech: Option<Speech>) {
        // Fermer l'ancien micro avant d'en ouvrir un.
        if self.current.take().is_some_and(|l| l.tape.is_none()) { self.engine.drop_dictation() }
        self.player = None;
        let tape = speech.is_none().then(Vec::new);
        if let Some(speech) = speech { self.engine.send(Job::Begin { id, speech }) } else { self.tape = Vec::new() }
        self.current = Some(Listening { id, microphones, tape, capture: None, samples: 0, heard: Instant::now(), until: None });
        let answer = self.messages.clone();
        match microphone::access() {
            Access::Granted => { let _ = answer.send(Message::Access { id, granted: true }); }
            Access::Blocked => { let _ = answer.send(Message::Access { id, granted: false }); }
            Access::Unknown => microphone::request(move |granted| { let _ = answer.send(Message::Access { id, granted }); }),
        }
    }

    fn access(&mut self, id: u64, granted: bool) {
        let Some(l) = self.current.as_mut().filter(|l| l.id == id) else { return };
        let sound = self.messages.clone();
        let opened = if granted { Capture::open(&l.microphones, move |pcm| { let _ = sound.send(Message::Sound { id, pcm }); }) } else { Err((Failure::MicrophoneBlocked, String::new())) };
        match opened {
            Ok(capture) => {
                (l.capture, l.heard) = (Some(capture), Instant::now());
                send(&Event::Listening { id });
            }
            Err((why, detail)) => self.fail(why, detail),
        }
    }

    fn sound(&mut self, id: u64, pcm: Vec<f32>) {
        let Some(l) = self.current.as_mut().filter(|l| l.id == id) else { return };
        l.heard = Instant::now();
        l.samples += pcm.len();
        if l.until.is_none() { send(&Event::Level { id, value: level(&pcm) }) }
        let longest = if l.tape.is_some() { TEST } else { LONGEST };
        match &mut l.tape {
            Some(tape) => tape.extend_from_slice(&pcm),
            None => self.engine.send(Job::Sound { id, pcm }),
        }
        if l.samples >= longest && l.until.is_none() {
            if l.tape.is_none() { send(&Event::Full { id }) }
            l.until = Some(Instant::now());
        }
    }

    /// Ce que l'heure décide : la fin d'une écoute, un micro muet, la réécoute qui avance.
    fn watch(&mut self) {
        if let Some(l) = &self.current {
            if l.until.is_some_and(|t| Instant::now() >= t) {
                self.finish();
            } else if l.capture.is_some() && l.heard.elapsed() > DEAF {
                // Ce qui a été dit avant la coupure n'est pas perdu.
                if l.samples > RATE { self.finish() } else { self.fail(Failure::MicrophoneDisconnected, String::new()) }
            }
        }
        if let Some(player) = &self.player {
            let at = player.left().map_or(0., |left| self.tape.len() as f32 / RATE as f32 - left);
            let on = at > 0.;
            if !on || at - self.told >= 0.1 {
                self.told = at;
                send(&Event::Playing { at, on });
            }
            if !on { self.player = None }
        }
    }

    fn finish(&mut self) {
        // Le micro se ferme avant le calcul : son voyant s'éteint au clic.
        let Some(Listening { id, tape, .. }) = self.current.take() else { return };
        match tape {
            None => self.engine.send(Job::End { id }),
            Some(tape) if tape.is_empty() => send(&Event::Failed { id: Some(id), why: Failure::NoSpeech, detail: String::new() }),
            Some(tape) => {
                send(&Event::Recorded { id, seconds: tape.len() as f32 / RATE as f32 });
                self.tape = tape;
            }
        }
    }

    fn fail(&mut self, why: Failure, detail: String) {
        let Some(l) = self.current.take() else { return };
        if l.tape.is_none() { self.engine.drop_dictation() }
        send(&Event::Failed { id: Some(l.id), why, detail });
    }
}
