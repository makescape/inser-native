//! Le moteur, sur son propre fil : le micro n'attend jamais le chargement du modèle.
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};

use inser_voice::protocol::{Event, Failure};
use inser_voice::silence::{FRAME, RATE, without_silence};
use transcribe_cpp::{Backend, Model, ModelOptions, RunOptions, Session, SessionOptions, VadOptions, VadSession};

use crate::worker::send;

pub enum Job {
    Load { model: PathBuf, silence: Option<PathBuf> },
    Transcribe { id: u64, pcm: Vec<f32>, language: Option<String>, vocabulary: Vec<String> },
}

pub fn spawn() -> Sender<Job> {
    let (jobs, inbox) = channel();
    std::thread::Builder::new().name("voice-engine".into()).spawn(move || work(inbox)).expect("fil du moteur");
    jobs
}

struct Loaded { path: PathBuf, session: Session, silence: Option<VadSession> }

fn work(inbox: Receiver<Job>) {
    transcribe_cpp::disable_logging();
    let mut loaded: Option<Loaded> = None;
    // Un modèle qui n'a pas pu être chargé : la dictée qui l'attendait le dit à son tour.
    let mut refused = String::new();
    for job in inbox {
        match job {
            Job::Load { model, silence } => {
                if loaded.as_ref().is_some_and(|l| l.path == model) { continue }
                loaded = None;
                match load(&model, silence.as_deref()) {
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
            Job::Transcribe { id, pcm, language, vocabulary } => {
                let Some(loaded) = loaded.as_mut() else {
                    send(&Event::Failed { id: Some(id), why: Failure::ModelFailed, detail: refused.clone() });
                    continue;
                };
                send(&match transcribe(loaded, &pcm, language, vocabulary) {
                    Ok(text) if text.trim().is_empty() => Event::Failed { id: Some(id), why: Failure::NoSpeech, detail: String::new() },
                    Ok(text) => Event::Text { id, text: text.trim().to_owned() },
                    Err(detail) => Event::Failed { id: Some(id), why: Failure::TranscriptionFailed, detail },
                });
            }
        }
    }
}

fn load(path: &Path, silence: Option<&Path>) -> Result<(Loaded, String), String> {
    let model = Model::load(path).or_else(|_| {
        // La carte graphique a refusé : le processeur y arrive, plus lentement.
        Model::load_with(path, &ModelOptions { backend: Backend::Cpu, ..Default::default() })
    }).map_err(|e| e.to_string())?;
    let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
    // La moitié des cœurs : les agents tournent à côté.
    let threads = SessionOptions { n_threads: (cores / 2).clamp(2, 16) as i32, ..Default::default() };
    let session = model.session_with(&threads).map_err(|e| e.to_string())?;
    // Sans détecteur, tout est transcrit : moins propre, jamais bloquant.
    let silence = silence.and_then(|p| {
        let vad = Model::load_with(p, &ModelOptions { backend: Backend::Cpu, ..Default::default() }).ok()?;
        let info = vad.vad_info().ok()?;
        (info.sample_rate as usize == RATE && info.frame_samples as usize == FRAME).then(|| vad.vad_session().ok())?
    });
    let backend = model.backend();
    Ok((Loaded { path: path.to_owned(), session, silence }, backend))
}

fn transcribe(loaded: &mut Loaded, pcm: &[f32], language: Option<String>, vocabulary: Vec<String>) -> Result<String, String> {
    let scores = loaded.silence.as_mut().and_then(|vad| vad.run(pcm, &VadOptions::default()).ok()).map(|r| r.probs);
    let speech = match &scores {
        Some(scores) => without_silence(pcm, scores),
        None => pcm.to_vec(),
    };
    if speech.is_empty() { return Ok(String::new()) }
    let options = RunOptions { language, vocabulary, ..Default::default() };
    loaded.session.run(&speech, &options).map(|t| t.text).map_err(|e| e.to_string())
}
