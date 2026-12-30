//! La boucle du programme : une lecture à la fois.
use std::io::{BufRead, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::time::Duration;

use inser_voice::mouth::{Order, Told};
use inser_voice::protocol::Failure;
use inser_voice::timing::Timed;

use crate::player::Player;
use crate::voice::{self, Job};

pub enum Message {
    Order(Box<Order>),
    /// Inser est parti.
    Gone,
    Sound { run: u64, pcm: Vec<i16>, rate: u32 },
    Words { run: u64, words: Vec<Timed> },
    /// Plus rien ne viendra ; ce qui est déjà là se joue jusqu'au bout.
    End { run: u64, done: Result<(), (Failure, String)> },
}

/// De quoi ne pas bégayer au départ.
const PRIMED: f64 = 0.25;

fn tell(told: &Told) {
    let Ok(mut line) = serde_json::to_vec(told) else { return };
    line.push(b'\n');
    let mut out = std::io::stdout().lock();
    if out.write_all(&line).and_then(|()| out.flush()).is_err() { quit() }
}

/// Sans rien démonter : la bibliothèque ne supporte pas d'être détruite pendant un calcul.
fn quit() -> ! {
    unsafe extern "C" { fn _exit(code: i32) -> !; }
    // SAFETY: termine le processus, sans condition.
    unsafe { _exit(0) }
}

struct Reading {
    run: u64,
    text: String,
    player: Option<Player>,
    words: Vec<Timed>,
    /// Le dernier mot annoncé.
    told: Option<usize>,
    paused: bool,
    started: bool,
    end: Option<Result<(), (Failure, String)>>,
    cancel: Arc<AtomicBool>,
    ahead: Arc<AtomicU64>,
}

impl Drop for Reading { fn drop(&mut self) { self.cancel.store(true, Ordering::Relaxed) } }

struct Worker { messages: Sender<Message>, jobs: Sender<Job>, now: Option<Reading>, speed: f32, mute: bool }

pub fn run() {
    let (tx, rx) = channel();
    let orders = tx.clone();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            // Un ordre inconnu vient d'un Inser plus récent : l'ignorer vaut mieux que s'arrêter.
            if let Ok(order) = serde_json::from_str(&line) && orders.send(Message::Order(Box::new(order))).is_err() { break }
        }
        let _ = orders.send(Message::Gone);
    });
    // Un essai avec un son enregistré ne fait pas de bruit.
    let mute = cfg!(debug_assertions) && std::env::var_os("INSER_VOICE_FILE").is_some();
    let mut w = Worker { messages: tx, jobs: voice::start(), now: None, speed: 1., mute };
    loop {
        match rx.recv_timeout(Duration::from_millis(20)) {
            Ok(Message::Order(order)) => w.obey(*order),
            Ok(Message::Gone) => quit(),
            Ok(Message::Sound { run, pcm, rate }) => w.sound(run, &pcm, rate),
            Ok(Message::Words { run, words }) => if let Some(r) = w.now.as_mut().filter(|r| r.run == run) { r.words.extend(words) },
            Ok(Message::End { run, done }) => if let Some(r) = w.now.as_mut().filter(|r| r.run == run) {
                if let Some(player) = &mut r.player { player.complete = true }
                r.end = Some(done);
            },
            Err(_) => {}
        }
        w.watch();
    }
}

impl Worker {
    fn obey(&mut self, order: Order) {
        match order {
            Order::Say { run, text, with, speed, timing } => {
                self.now = None;
                self.speed = f32::from(speed) / 100.;
                let (cancel, ahead) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicU64::new(0)));
                self.now = Some(Reading { run, text: text.clone(), player: None, words: Vec::new(), told: None, paused: false, started: false, end: None, cancel: cancel.clone(), ahead: ahead.clone() });
                let _ = self.jobs.send(Job { run, text, with, timing, cancel, ahead, out: self.messages.clone() });
            }
            // Pendant une lecture, il est déjà chargé.
            Order::Warm { with } => if self.now.is_none() {
                let _ = self.jobs.send(Job { run: 0, text: String::new(), with, timing: None, cancel: Default::default(), ahead: Default::default(), out: self.messages.clone() });
            },
            Order::Pause => if let Some(r) = &mut self.now {
                r.paused = true;
                if let Some(player) = &mut r.player { player.pause() }
            },
            Order::Resume => if let Some(r) = &mut self.now { r.paused = false },
            Order::Speed { speed } => {
                self.speed = f32::from(speed) / 100.;
                if let Some(player) = self.now.as_mut().and_then(|r| r.player.as_mut()) { player.set_speed(self.speed) }
            }
            Order::Stop => self.now = None,
        }
    }

    fn sound(&mut self, run: u64, pcm: &[i16], rate: u32) {
        let Some(r) = self.now.as_mut().filter(|r| r.run == run) else { return };
        let pushed = match &mut r.player {
            Some(player) => player.push(pcm),
            None => Player::open(rate, self.speed, self.mute).and_then(|mut player| {
                player.push(pcm)?;
                r.player = Some(player);
                Ok(())
            }),
        };
        if let Err(why) = pushed { self.fail(Failure::PlaybackFailed, why) }
    }

    fn fail(&mut self, why: Failure, detail: String) {
        if let Some(r) = self.now.take() { tell(&Told::Failed { run: r.run, why, detail }) }
    }

    /// Ce que l'heure décide : le départ, le mot en cours, la fin.
    fn watch(&mut self) {
        let Some(r) = &mut self.now else { return };
        let Some(player) = &mut r.player else {
            // Rien à jouer : soit un échec, soit un texte sans un mot à dire.
            match r.end.take() {
                Some(Err((why, detail))) => self.fail(why, detail),
                Some(Ok(())) => { tell(&Told::Done { run: r.run }); self.now = None }
                None => {}
            }
            return;
        };
        r.ahead.store((player.ahead() * 1000.) as u64, Ordering::Relaxed);
        if !r.paused && (r.started || player.ahead() > PRIMED || player.complete) {
            if let Err(why) = player.play() { return self.fail(Failure::PlaybackFailed, why) }
            if !r.started { r.started = true; tell(&Told::Started { run: r.run }) }
        }
        let at = player.at();
        // Le dernier mot commencé. Ils arrivent dans l'ordre, parfois après leur son.
        let now = r.words.partition_point(|w| w.from <= at + 0.03).checked_sub(1).filter(|_| r.started);
        if now != r.told && let Some(word) = now.and_then(|i| r.words.get(i)) {
            r.told = now;
            tell(&Told::Word { run: r.run, at: r.text[..word.at.start].encode_utf16().count() });
        }
        if player.over() {
            match r.end.take() {
                Some(Err((why, detail))) => self.fail(why, detail),
                _ => { tell(&Told::Done { run: r.run }); self.now = None }
            }
        }
    }
}
