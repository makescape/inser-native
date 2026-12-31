//! La boucle du programme : une écoute à la fois.
use std::io::{BufRead, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::time::{Duration, Instant};

use inser_voice::protocol::{Access, Command, Ear, Event, Failure, Speech};
use inser_voice::service::{Cloud, Listen, wav};
use inser_voice::sound::{RATE, level};
use inser_voice::soundfile::SoundFile;

use crate::apple;
use crate::caller;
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
    /// Ce qu'une dictée est devenue, ou pourquoi elle a échoué.
    Heard { id: u64, text: Result<String, (Failure, String)> },
}

#[cfg(test)]
thread_local! {
    /// Ce qui vient d'être dit à Inser par ce fil.
    static SAID: std::cell::RefCell<Vec<Event>> = const { std::cell::RefCell::new(Vec::new()) };
}

pub fn send(event: &Event) {
    #[cfg(test)]
    SAID.with_borrow_mut(|said| said.push(event.clone()));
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

/// Où va ce qui est dit.
enum Purpose {
    /// L'essai du micro, à réécouter.
    Trial,
    Dictation(Speech, Ear),
}

struct Listening {
    id: u64,
    microphones: Vec<String>,
    purpose: Purpose,
    /// Tout ce qui est dit. Un modèle le reçoit aussi au fil de l'écoute ; un service, à la fin.
    /// Il reste ici tant que son texte n'est pas arrivé : un échec se reprend sans tout redire.
    tape: Vec<f32>,
    capture: Option<Capture>,
    heard: Instant,
    /// Stop demandé : terminer à cette heure-là.
    until: Option<Instant>,
}

/// Une dictée terminée dont le texte est attendu, ou qui a échoué.
struct Kept {
    id: u64,
    pcm: Vec<f32>,
    cancel: Arc<AtomicBool>,
    /// Le son à joindre, le temps qu'Inser le prenne. Il s'efface avec ce qui le garde.
    _file: Option<SoundFile>,
}

struct Worker {
    messages: Sender<Message>,
    /// Celui qui a lancé ce programme peut-il écouter ?
    allowed: fn() -> bool,
    /// Demande le micro à macOS, ou lit ce qu'il a déjà décidé.
    ask: fn(Sender<Message>, u64),
    engine: Engine,
    current: Option<Listening>,
    kept: Option<Kept>,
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
    let mut w = Worker { engine: Engine::new(tx.clone()), messages: tx, allowed: caller::may_listen, ask: ask_macos, current: None, kept: None, tape: Vec::new(), player: None, told: 0. };
    loop {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(Message::Command(command)) => w.obey(command),
            Ok(Message::Gone) => {
                w.drop_kept();
                quit()
            }
            Ok(Message::Access { id, granted }) => w.access(id, granted),
            Ok(Message::Sound { id, pcm }) => w.sound(id, pcm),
            Ok(Message::Heard { id, text }) => w.heard(id, text),
            Err(_) => {}
        }
        w.watch();
    }
}

fn ask_macos(answer: Sender<Message>, id: u64) {
    match microphone::access() {
        Access::Granted => { let _ = answer.send(Message::Access { id, granted: true }); }
        Access::Blocked => { let _ = answer.send(Message::Access { id, granted: false }); }
        Access::Unknown => microphone::request(move |granted| { let _ = answer.send(Message::Access { id, granted }); }),
    }
}

impl Worker {
    fn obey(&mut self, command: Command) {
        match command {
            Command::Load { model, silence, hardware } => self.engine.send(Job::Load { model, silence, hardware }),
            Command::Devices => send(&Event::Devices { devices: microphone::list(), access: microphone::access(), cards: engine::cards() }),
            Command::AppleLanguages => { std::thread::spawn(|| send(&Event::AppleLanguages { languages: apple::languages() })); }
            Command::Start { id, microphones, speech, with } => self.start(id, microphones, Purpose::Dictation(speech, with)),
            Command::Test { id, microphones } => self.start(id, microphones, Purpose::Trial),
            Command::Again { id, speech, with } => match self.kept.take() {
                Some(kept) => {
                    if matches!(with, Ear::Model) {
                        self.engine.send(Job::Begin { id, speech: speech.clone() });
                        self.engine.send(Job::Sound { id, pcm: kept.pcm.clone() });
                    }
                    self.hand_over(id, kept.pcm, speech, with);
                }
                None => send(&Event::Failed { id: Some(id), why: Failure::NoSpeech, detail: String::new(), kept: false }),
            },
            Command::Stop { id } => {
                if let Some(l) = self.current.as_mut().filter(|l| l.id == id && l.until.is_none()) {
                    l.until = Some(Instant::now() + if l.capture.is_some() { TAIL } else { Duration::ZERO });
                }
            }
            Command::Cancel { id } => {
                if self.current.as_ref().is_some_and(|l| l.id == id) { self.current = None }
                self.drop_kept();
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
                    Err(detail) => send(&Event::Failed { id: None, why: Failure::PlaybackFailed, detail, kept: false }),
                }
            }
            Command::Pause => if self.player.take().is_some() { send(&Event::Playing { at: self.told, on: false }) },
            Command::Forget => {
                (self.player, self.tape) = (None, Vec::new());
                self.drop_kept();
            }
        }
    }

    /// Oublie l'enregistrement gardé, et arrête l'envoi qui l'emporte.
    fn drop_kept(&mut self) { if let Some(kept) = self.kept.take() { kept.cancel.store(true, Ordering::Relaxed) } }

    fn start(&mut self, id: u64, microphones: Vec<String>, purpose: Purpose) {
        // Fermer l'ancien micro avant d'en ouvrir un.
        if self.current.take().is_some_and(|l| matches!(l.purpose, Purpose::Dictation(_, Ear::Model))) { self.engine.drop_dictation() }
        self.drop_kept();
        self.player = None;
        // Avant même de demander le micro : sinon un autre programme ferait paraître la demande.
        if !(self.allowed)() { return send(&Event::Failed { id: Some(id), why: Failure::NotInser, detail: String::new(), kept: false }) }
        match &purpose {
            Purpose::Trial => self.tape = Vec::new(),
            Purpose::Dictation(speech, Ear::Model) => self.engine.send(Job::Begin { id, speech: speech.clone() }),
            Purpose::Dictation(..) => {}
        }
        self.current = Some(Listening { id, microphones, purpose, tape: Vec::new(), capture: None, heard: Instant::now(), until: None });
        (self.ask)(self.messages.clone(), id);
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
        if l.until.is_none() { send(&Event::Level { id, value: level(&pcm) }) }
        l.tape.extend_from_slice(&pcm);
        if matches!(l.purpose, Purpose::Dictation(_, Ear::Model)) { self.engine.send(Job::Sound { id, pcm }) }
        let trial = matches!(l.purpose, Purpose::Trial);
        if l.tape.len() >= if trial { TEST } else { LONGEST } && l.until.is_none() {
            if !trial { send(&Event::Full { id }) }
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
                if l.tape.len() > RATE { self.finish() } else { self.fail(Failure::MicrophoneDisconnected, String::new()) }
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
        let Some(Listening { id, tape, purpose, .. }) = self.current.take() else { return };
        match purpose {
            _ if tape.is_empty() => {
                self.engine.drop_dictation();
                send(&Event::Failed { id: Some(id), why: Failure::NoSpeech, detail: String::new(), kept: false });
            }
            Purpose::Trial => {
                send(&Event::Recorded { id, seconds: tape.len() as f32 / RATE as f32 });
                self.tape = tape;
            }
            Purpose::Dictation(speech, with) => self.hand_over(id, tape, speech, with),
        }
    }

    /// L'écoute est finie : le son va à qui doit en faire quelque chose.
    fn hand_over(&mut self, id: u64, pcm: Vec<f32>, speech: Speech, with: Ear) {
        let cancel = Arc::new(AtomicBool::new(false));
        let (file, pen) = match &with { Ear::File { path } => Some(SoundFile::new(path.clone())).unzip(), _ => (None, None) };
        self.kept = Some(Kept { id, pcm: pcm.clone(), cancel: cancel.clone(), _file: file });
        // Le modèle a déjà reçu le son, et répondra lui-même.
        if matches!(with, Ear::Model) { return self.engine.send(Job::End { id }) }
        let answer = self.messages.clone();
        std::thread::spawn(move || {
            let text = match with {
                Ear::Model => return,
                Ear::Apple { language } => apple::transcribe(&pcm, &language, &cancel, || send(&Event::Fetching { id })),
                Ear::Service { service, model, key, keep_hesitations } => Cloud::here().transcribe(service, &key, &pcm, &Listen {
                    language: speech.language.as_deref(), vocabulary: &speech.vocabulary, skip_silence: speech.skip_silence, keep_hesitations, model: model.as_deref(),
                }, &cancel),
                Ear::File { .. } => match pen.map_or(Ok(false), |pen| pen.write(|file| file.write_all(&wav(&pcm)))) {
                    Ok(true) => return send(&Event::Saved { id, seconds: pcm.len() as f32 / RATE as f32 }),
                    Ok(false) => return,
                    Err(e) => Err((Failure::DiskFailed, e.to_string())),
                },
            };
            let _ = answer.send(Message::Heard { id, text });
        });
    }

    /// Une dictée a son texte, ou a échoué : dans ce cas ce qui a été dit reste, pour la reprendre.
    fn heard(&mut self, id: u64, text: Result<String, (Failure, String)>) {
        // Le modèle a échoué pendant l'écoute : le micro se ferme, rien n'est perdu.
        if let Some(l) = self.current.take_if(|l| l.id == id) { self.kept = Some(Kept { id, pcm: l.tape, cancel: Default::default(), _file: None }) }
        match text {
            Err((Failure::Cancelled, _)) => {}
            Ok(text) => {
                self.kept.take_if(|k| k.id == id);
                let text = text.trim().to_owned();
                send(&if text.is_empty() { Event::Failed { id: Some(id), why: Failure::NoSpeech, detail: String::new(), kept: false } } else { Event::Text { id, text } });
            }
            Err((why, detail)) => {
                // Moins d'une demi-seconde : il n'y a rien à reprendre.
                let kept = self.kept.as_ref().is_some_and(|k| k.id == id && k.pcm.len() > RATE / 2);
                if !kept { self.kept.take_if(|k| k.id == id); }
                send(&Event::Failed { id: Some(id), why, detail, kept });
            }
        }
    }

    fn fail(&mut self, why: Failure, detail: String) {
        let Some(l) = self.current.take() else { return };
        if matches!(l.purpose, Purpose::Dictation(_, Ear::Model)) { self.engine.drop_dictation() }
        send(&Event::Failed { id: Some(l.id), why, detail, kept: false });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// AC-102.6 : lancé par un autre qu'Inser, il ne demande pas le micro, le dit, et oublie ce qu'il gardait.
    #[test]
    fn dev_ins_309_un_autre_programme_n_ecoute_pas() {
        use std::sync::atomic::AtomicUsize;
        static ASKED: AtomicUsize = AtomicUsize::new(0);
        let (tx, _rx) = channel();
        let mut w = Worker {
            engine: Engine::new(tx.clone()), messages: tx, allowed: || false, ask: |_, _| { ASKED.fetch_add(1, Ordering::SeqCst); },
            current: None, kept: None, tape: Vec::new(), player: None, told: 0.,
        };
        let orders = || [Command::Start { id: 1, microphones: vec![], speech: Speech::default(), with: Ear::File { path: "/absent".into() } }, Command::Test { id: 2, microphones: vec![] }];
        for (order, id) in orders().into_iter().zip([1, 2]) {
            w.kept = Some(Kept { id: 9, pcm: vec![0.1; RATE], cancel: Default::default(), _file: None });
            w.obey(order);
            assert!(w.current.is_none() && w.kept.is_none());
            assert_eq!(SAID.take(), [Event::Failed { id: Some(id), why: Failure::NotInser, detail: String::new(), kept: false }]);
        }
        assert_eq!(ASKED.load(Ordering::SeqCst), 0, "macOS n'a rien demandé à l'utilisateur");
        // Lancé par Inser, le même ordre demande bien le micro : le compteur compte.
        w.allowed = || true;
        for order in orders() { w.obey(order) }
        assert_eq!((ASKED.load(Ordering::SeqCst), w.current.is_some(), SAID.take()), (2, true, vec![]));
    }

    /// AC-102.7 : un micro débranché ne donne plus rien. L'écoute finit en trois secondes, et ce qui a été
    /// dit avant n'est pas perdu.
    #[cfg(debug_assertions)]
    #[test]
    fn dev_ins_309_un_micro_debranche_finit_en_trois_secondes() {
        let (tx, _rx) = channel();
        let mut w = Worker { engine: Engine::new(tx.clone()), messages: tx, allowed: caller::may_listen, ask: ask_macos, current: None, kept: None, tape: Vec::new(), player: None, told: 0. };
        let dir = tempfile::tempdir().unwrap();
        let silent_for = |id: u64, said: usize, since: Duration| Some(Listening {
            id, microphones: Vec::new(), purpose: Purpose::Dictation(Speech::default(), Ear::File { path: dir.path().join(format!("{id}.wav")) }),
            tape: vec![0.1; said], capture: Some(Capture::unplugged()), heard: Instant::now().checked_sub(since).unwrap(), until: None,
        });
        assert_eq!(DEAF, Duration::from_secs(3));
        w.current = silent_for(1, 2 * RATE, DEAF - Duration::from_millis(500));
        w.watch();
        assert!(w.current.is_some(), "un trou d'un instant n'arrête rien");
        w.current = silent_for(2, 2 * RATE, DEAF + Duration::from_millis(1));
        w.watch();
        assert!(w.current.is_none() && w.kept.as_ref().is_some_and(|k| k.id == 2 && k.pcm.len() == 2 * RATE));
        w.drop_kept();
        w.current = silent_for(3, RATE / 2, DEAF + Duration::from_millis(1));
        w.watch();
        assert!(w.current.is_none() && w.kept.is_none(), "presque rien n'a été dit : l'échec seul");
    }

    /// Sans ouvrir de micro : l'écoute vient de finir.
    #[test]
    fn dev_ins_309_echap_efface_le_son_que_personne_ne_prendra() {
        let (tx, _rx) = channel();
        let mut w = Worker { engine: Engine::new(tx.clone()), messages: tx, allowed: caller::may_listen, ask: ask_macos, current: None, kept: None, tape: Vec::new(), player: None, told: 0. };
        let dir = tempfile::tempdir().unwrap();
        for (id, order) in [(1, Command::Cancel { id: 1 }), (2, Command::Forget)] {
            let path = dir.path().join(format!("{id}.wav"));
            let speech = Speech { language: None, vocabulary: Vec::new(), translate: false, live: false, skip_silence: false };
            w.hand_over(id, vec![0.1; RATE], speech, Ear::File { path: path.clone() });
            let written = Instant::now();
            while path.metadata().is_ok_and(|m| m.len() < 44 + 2 * RATE as u64) || !path.exists() { assert!(written.elapsed() < Duration::from_secs(10)); std::thread::sleep(Duration::from_millis(5)); }
            w.obey(order);
            assert!(!path.exists(), "{id}");
        }
    }
}
