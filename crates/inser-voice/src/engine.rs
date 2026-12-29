//! Le moteur, sur son propre fil : le micro n'attend jamais le chargement du modèle ni un calcul.
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};

use inser_voice::protocol::{Card, Event, Failure, Speech};
use inser_voice::sound::{FRAME, Plan, RATE, Sound};
use transcribe_cpp::{
    Backend, CancelToken, Device, DeviceType, Error, Feature, Model, ModelOptions, RunOptions, Session, SessionOptions, Stream, StreamOptions, Task,
    TimestampKind, VadSession, VadSessionOptions,
};

use crate::worker::{Message, send};

pub enum Job {
    Load { model: PathBuf, silence: Option<PathBuf>, hardware: String },
    Begin { id: u64, speech: Speech },
    Sound { id: u64, pcm: Vec<f32> },
    End { id: u64 },
    /// Jette la dictée en cours, quelle qu'elle soit.
    Drop,
}

pub struct Engine { jobs: Sender<Job>, stop: CancelToken }

impl Engine {
    pub fn new(worker: Sender<Message>) -> Self {
        let (jobs, inbox) = channel();
        let stop = CancelToken::new();
        let token = stop.clone();
        std::thread::Builder::new().name("voice-engine".into()).spawn(move || work(inbox, token, worker)).expect("fil du moteur");
        Self { jobs, stop }
    }

    pub fn send(&self, job: Job) { let _ = self.jobs.send(job); }

    /// Interrompt aussi un calcul en cours, si le modèle le permet.
    pub fn drop_dictation(&self) {
        self.stop.cancel();
        self.send(Job::Drop);
    }
}

fn card_id(device: &Device) -> String { format!("{}/{}", device.kind, device.device_id.as_deref().unwrap_or(&device.name)) }

fn cards_found() -> impl Iterator<Item = Device> {
    transcribe_cpp::devices().into_iter().filter(|d| matches!(d.device_type, DeviceType::Gpu | DeviceType::Igpu))
}

pub fn cards() -> Vec<Card> {
    cards_found().map(|d| Card { id: card_id(&d), name: if d.description.is_empty() { d.name } else { d.description } }).collect()
}

struct Loaded {
    path: PathBuf,
    hardware: String,
    session: Session,
    silence: Option<VadSession>,
    languages: Vec<String>,
    streams: bool,
    translates: bool,
    vocabulary: bool,
    long: bool,
    max_ms: usize,
}

fn work(inbox: Receiver<Job>, stop: CancelToken, worker: Sender<Message>) {
    transcribe_cpp::disable_logging();
    let mut loaded: Option<Loaded> = None;
    // Un modèle qui n'a pas pu être chargé : la dictée qui l'attendait le dit à son tour.
    let mut refused = String::new();
    let failed = |id, why, detail| { let _ = worker.send(Message::Lost { id, why, detail }); };
    while let Ok(job) = inbox.recv() {
        match job {
            Job::Load { model, silence, hardware } => {
                if loaded.as_ref().is_some_and(|l| l.path == model && l.hardware == hardware) { continue }
                // Jamais deux modèles en mémoire.
                loaded = None;
                match load(&model, silence.as_deref(), &hardware, &stop) {
                    Ok((ready, backend)) => {
                        loaded = Some(ready);
                        send(&Event::Loaded { backend });
                    }
                    Err(detail) => {
                        refused.clone_from(&detail);
                        send(&Event::Failed { id: None, why: Failure::ModelFailed, detail });
                    }
                }
            }
            Job::Begin { id, speech } => {
                let Some(loaded) = loaded.as_mut() else {
                    failed(id, Failure::ModelFailed, refused.clone());
                    continue;
                };
                match listen(loaded, id, speech, &inbox) {
                    Ok(Some(text)) if text.trim().is_empty() => send(&Event::Failed { id: Some(id), why: Failure::NoSpeech, detail: String::new() }),
                    Ok(Some(text)) => send(&Event::Text { id, text: text.trim().to_owned() }),
                    Ok(None) => stop.reset(),
                    // Une dictée jetée pendant le calcul : l'ordre `Drop` suit.
                    Err(_) if stop.is_cancelled() => {}
                    Err(detail) => failed(id, Failure::TranscriptionFailed, detail),
                }
            }
            Job::Drop => stop.reset(),
            // La fin d'une dictée qui a déjà échoué.
            Job::Sound { .. } | Job::End { .. } => {}
        }
    }
}

fn load(path: &Path, silence: Option<&Path>, hardware: &str, stop: &CancelToken) -> Result<(Loaded, String), String> {
    let cpu = || ModelOptions { backend: Backend::Cpu, ..Default::default() };
    let model = match hardware.strip_prefix("gpu:") {
        Some(wanted) => {
            let device = cards_found().find(|d| card_id(d) == wanted).ok_or("GPU not found")?;
            Model::load_with(path, &ModelOptions { device: Some(device), ..Default::default() })
        }
        None if hardware == "cpu" => Model::load_with(path, &cpu()),
        // La carte graphique a refusé : le processeur y arrive, plus lentement.
        None => Model::load(path).or_else(|_| Model::load_with(path, &cpu())),
    }.map_err(|e| e.to_string())?;
    let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
    // La moitié des cœurs : les agents tournent à côté.
    let threads = SessionOptions { n_threads: (cores / 2).clamp(2, 16) as i32, ..Default::default() };
    let mut session = model.session_with(&threads).map_err(|e| e.to_string())?;
    session.set_cancel_token(stop);
    // Sans détecteur, tout est transcrit : moins propre, jamais bloquant.
    let silence = silence.and_then(|p| {
        let vad = Model::load_with(p, &cpu()).ok()?;
        let info = vad.vad_info().ok()?;
        (info.sample_rate as usize == RATE && info.frame_samples as usize == FRAME)
            .then(|| vad.vad_session_with(&VadSessionOptions { n_threads: 1 }).ok())?
    });
    let can = model.capabilities().map_err(|e| e.to_string())?;
    let backend = model.backend();
    Ok((Loaded {
        path: path.to_owned(), hardware: hardware.to_owned(), session, silence,
        languages: can.languages, streams: can.supports_streaming, translates: can.supports_translate,
        vocabulary: model.supports(Feature::Vocabulary), long: model.supports(Feature::LongForm),
        max_ms: usize::try_from(can.max_audio_ms).unwrap_or(0),
    }, backend))
}

/// Le modèle n'accepte une langue qu'écrite comme il l'écrit : `de-DE` là où le catalogue dit `de`.
fn native_language(known: &[String], wanted: &str) -> String {
    let tag = |s: &str| s.to_lowercase().replace('_', "-");
    let wanted_tag = tag(wanted);
    known.iter().find(|k| *k == wanted)
        .or_else(|| known.iter().find(|k| tag(k) == wanted_tag))
        .or_else(|| known.iter().find(|k| !wanted_tag.contains('-') && tag(k).split('-').next() == Some(&wanted_tag)))
        .cloned().unwrap_or_else(|| wanted.to_owned())
}

enum Ear<'a> {
    /// Le modèle écrit au fil de l'écoute.
    Native(Stream<'a>),
    /// Il transcrit un morceau après l'autre.
    Pieces { session: &'a mut Session, options: Box<RunOptions>, texts: Vec<String> },
}

impl Ear<'_> {
    /// Rend ce qui est entendu jusqu'ici, si cela a changé.
    fn hear(&mut self, pcm: &[f32]) -> Result<Option<(String, String)>, Error> {
        match self {
            Ear::Native(stream) => {
                let changed = stream.feed(pcm)?;
                Ok((changed.committed_changed || changed.tentative_changed).then(|| {
                    let text = stream.text();
                    (text.committed, text.tentative)
                }))
            }
            Ear::Pieces { session, options, texts } => {
                transcribe(session, pcm, options, texts)?;
                Ok(Some((texts.join(" "), String::new())))
            }
        }
    }
}

/// Un morceau trop long pour le modèle est coupé en deux, jusqu'à ce qu'il passe.
fn transcribe(session: &mut Session, pcm: &[f32], options: &RunOptions, texts: &mut Vec<String>) -> Result<(), Error> {
    match session.run(pcm, options) {
        Ok(heard) => {
            let text = heard.text.trim();
            if !text.is_empty() { texts.push(text.to_owned()) }
            Ok(())
        }
        Err(Error::OutputTruncated { .. } | Error::InputTooLong(_)) if pcm.len() > 4000 => {
            let (left, right) = pcm.split_at(pcm.len() / 2);
            transcribe(session, left, options, texts)?;
            transcribe(session, right, options, texts)
        }
        Err(error) => Err(error),
    }
}

/// Suit une dictée jusqu'à sa fin. `None` : elle a été jetée.
fn listen(loaded: &mut Loaded, id: u64, speech: Speech, inbox: &Receiver<Job>) -> Result<Option<String>, String> {
    let said = |e: Error| e.to_string();
    let translate = speech.translate && loaded.translates && speech.language.as_deref() != Some("en");
    let vocabulary = if loaded.vocabulary && !translate { speech.vocabulary } else { Vec::new() };
    // Au fil de l'écoute, un modèle ignore le vocabulaire : le dictionnaire passe avant la vitesse.
    let native = speech.live && loaded.streams && !translate && vocabulary.is_empty();
    let options = RunOptions {
        task: if translate { Task::Translate } else { Task::Transcribe },
        target_language: translate.then(|| "en".to_owned()),
        timestamps: TimestampKind::None,
        language: speech.language.as_deref().map(|l| native_language(&loaded.languages, l)),
        vocabulary,
        ..Default::default()
    };
    let mut sound = Sound::new(Plan { skip_silence: speech.skip_silence, native, long: loaded.long, max_ms: loaded.max_ms });
    let mut detector = loaded.silence.as_mut().filter(|_| speech.skip_silence || (!native && !loaded.long));
    if let Some(vad) = detector.as_mut() { vad.stream_reset() }
    let mut ear = if native {
        Ear::Native(loaded.session.stream(&options, &StreamOptions::default()).map_err(said)?)
    } else {
        Ear::Pieces { session: &mut loaded.session, options: Box::new(options), texts: Vec::new() }
    };
    let mut heard_something = false;
    loop {
        let mut pcm = Vec::new();
        // Tout ce qui attend, d'un coup : un modèle plus lent que la voix rattrape son retard.
        let mut job = inbox.recv().map_err(|e| e.to_string())?;
        let last = loop {
            match job {
                Job::Sound { id: from, pcm: more } if from == id => pcm.extend(more),
                Job::End { id: from } if from == id => break true,
                Job::Drop => return Ok(None),
                // Un ordre de charger n'arrive qu'entre deux dictées ; la suivante le répète.
                _ => {}
            }
            match inbox.try_recv() { Ok(next) => job = next, Err(_) => break false }
        };
        sound.push(&pcm);
        let scored = detector.as_mut().is_some_and(|vad| {
            let scores = vad.stream_feed(&pcm).and_then(|mut found| {
                if last { found.probs.extend(vad.stream_flush()?.probs) }
                Ok(found.probs)
            });
            scores.map(|s| sound.score(&s)).is_ok()
        });
        if !scored {
            detector = None;
            sound.score_all(last);
        }
        if speech.live || last {
            for piece in sound.take(last) {
                heard_something = true;
                if let Some((sure, maybe)) = ear.hear(&piece).map_err(said)? { send(&Event::Heard { id, sure, maybe }) }
            }
        }
        if last { break }
    }
    Ok(Some(match ear {
        Ear::Native(mut stream) if heard_something => {
            stream.finalize().map_err(said)?;
            stream.text().full
        }
        Ear::Native(_) => String::new(),
        Ear::Pieces { texts, .. } => texts.join(" "),
    }))
}
