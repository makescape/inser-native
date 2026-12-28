//! La boucle du programme : une dictée à la fois.
use std::io::{BufRead, Write};
use std::sync::mpsc::{Sender, channel};
use std::time::{Duration, Instant};

use inser_voice::protocol::{Access, Command, Event, Failure};
use inser_voice::silence::{RATE, level};

use crate::engine::{self, Job};
use crate::microphone::{self, Capture};

/// Au-delà, l'écoute s'arrête d'elle-même et transcrit ce qu'elle a.
const LONGEST: usize = 10 * 60 * RATE;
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

struct Dictation {
    id: u64,
    device: Option<String>,
    language: Option<String>,
    vocabulary: Vec<String>,
    capture: Option<Capture>,
    pcm: Vec<f32>,
    heard: Instant,
    /// Stop demandé : transcrire à cette heure-là.
    until: Option<Instant>,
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
    let engine = engine::spawn();
    let mut current: Option<Dictation> = None;
    loop {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(Message::Command(command)) => obey(command, &mut current, &engine, &tx),
            Ok(Message::Gone) => quit(),
            Ok(Message::Access { id, granted }) => {
                if let Some(d) = current.as_mut().filter(|d| d.id == id) {
                    let opened = if granted { open(d, &tx) } else { Err((Failure::MicrophoneBlocked, String::new())) };
                    if let Err((why, detail)) = opened { fail(&mut current, why, detail) }
                }
            }
            Ok(Message::Sound { id, pcm }) => {
                if let Some(d) = current.as_mut().filter(|d| d.id == id) {
                    d.heard = Instant::now();
                    d.pcm.extend_from_slice(&pcm);
                    if d.until.is_none() { send(&Event::Level { id, value: level(&pcm) }) }
                    if d.pcm.len() >= LONGEST && d.until.is_none() {
                        send(&Event::Full { id });
                        d.until = Some(Instant::now());
                    }
                }
            }
            Err(_) => {}
        }
        let Some(d) = current.as_ref() else { continue };
        if d.until.is_some_and(|t| Instant::now() >= t) {
            finish(&mut current, &engine);
        } else if d.capture.is_some() && d.heard.elapsed() > DEAF {
            // Ce qui a été dit avant la coupure n'est pas perdu.
            if d.pcm.len() > RATE { finish(&mut current, &engine) } else { fail(&mut current, Failure::MicrophoneDisconnected, String::new()) }
        }
    }
}

fn obey(command: Command, current: &mut Option<Dictation>, engine: &Sender<Job>, tx: &Sender<Message>) {
    match command {
        Command::Load { model, silence } => { let _ = engine.send(Job::Load { model, silence }); }
        Command::Devices => send(&Event::Devices { devices: microphone::list(), access: microphone::access() }),
        Command::Start { id, device, language, vocabulary } => {
            // Fermer l'ancien micro avant d'en ouvrir un.
            *current = None;
            *current = Some(Dictation { id, device, language, vocabulary, capture: None, pcm: Vec::new(), heard: Instant::now(), until: None });
            let access = tx.clone();
            match microphone::access() {
                Access::Granted => { let _ = access.send(Message::Access { id, granted: true }); }
                Access::Blocked => { let _ = access.send(Message::Access { id, granted: false }); }
                Access::Unknown => microphone::request(move |granted| { let _ = access.send(Message::Access { id, granted }); }),
            }
        }
        Command::Stop { id } => {
            if let Some(d) = current.as_mut().filter(|d| d.id == id && d.until.is_none()) {
                d.until = Some(Instant::now() + if d.capture.is_some() { TAIL } else { Duration::ZERO });
            }
        }
        Command::Cancel { id } => {
            if current.as_ref().is_some_and(|d| d.id == id) { *current = None }
        }
    }
}

fn open(d: &mut Dictation, tx: &Sender<Message>) -> Result<(), (Failure, String)> {
    let (sound, id) = (tx.clone(), d.id);
    d.capture = Some(Capture::open(d.device.as_deref(), move |pcm| { let _ = sound.send(Message::Sound { id, pcm }); })?);
    d.heard = Instant::now();
    send(&Event::Listening { id });
    Ok(())
}

fn finish(current: &mut Option<Dictation>, engine: &Sender<Job>) {
    let Some(mut d) = current.take() else { return };
    // Le micro se ferme avant le calcul : son voyant s'éteint au clic.
    d.capture = None;
    let _ = engine.send(Job::Transcribe { id: d.id, pcm: d.pcm, language: d.language, vocabulary: d.vocabulary });
}

fn fail(current: &mut Option<Dictation>, why: Failure, detail: String) {
    if let Some(d) = current.take() { send(&Event::Failed { id: Some(d.id), why, detail }) }
}
