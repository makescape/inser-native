//! D'où vient le son : un modèle chargé, gardé d'une lecture à l'autre, ou un service en ligne.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::Duration;

use inser_voice::loudness::Limiter;
use inser_voice::mouth::Mouth;
use inser_voice::protocol::Failure;
use inser_voice::service::Cloud;
use inser_voice::timing::{self, Letters, Timed};
use inser_voice::voices::{self, Paths};

use crate::audiocpp::{Ask, Library, Model, Sound};
use crate::worker::Message;

/// Au-delà, la suite attend : arrêter la lecture ne doit pas avoir coûté tout le texte.
const ENOUGH: u64 = 40_000;
/// Un service n'accepte pas un long texte ; des morceaux courts s'entendent aussi plus vite.
const PIECE: usize = 1_000;
/// La mémoire d'un modèle est rendue après un repos.
const IDLE: Duration = Duration::from_secs(10 * 60);

/// Une lecture demandée.
pub struct Job { pub run: u64, pub text: String, pub with: Mouth, pub timing: Option<Paths>, pub cancel: Arc<AtomicBool>, pub ahead: Arc<AtomicU64>, pub out: Sender<Message> }

impl Job {
    fn stopped(&self) -> bool { self.cancel.load(Ordering::Relaxed) }
    /// Attend que ce qui est prêt soit presque joué.
    fn wait(&self) { while self.ahead.load(Ordering::Relaxed) > ENOUGH && !self.stopped() { std::thread::sleep(Duration::from_millis(50)) } }
    fn send(&self, message: Message) { let _ = self.out.send(message); }
    fn sound(&self, pcm: Vec<i16>, rate: u32) { if !pcm.is_empty() { self.send(Message::Sound { run: self.run, pcm, rate }) } }
    fn words(&self, words: Vec<Timed>) { if !words.is_empty() { self.send(Message::Words { run: self.run, words }) } }
    fn end(&self, done: Result<(), (Failure, String)>) { if !self.stopped() { self.send(Message::End { run: self.run, done }) } }
}

fn whole(pcm: &[f32]) -> Vec<i16> { pcm.iter().map(|s| (s.clamp(-1., 1.) * 32_767.) as i16).collect() }

/// Le fil des modèles. La bibliothèque ne supporte pas d'être quittée en plein calcul : le
/// programme entier s'arrête alors.
pub fn start() -> Sender<Job> {
    let (jobs, inbox) = channel();
    std::thread::Builder::new().name("speech-voice".into()).spawn(move || Voices::default().work(inbox)).expect("fil des voix");
    jobs
}

#[derive(Default)]
struct Voices {
    library: Option<(PathBuf, Library)>,
    mouth: Option<(PathBuf, Model)>,
    aligner: Option<(PathBuf, Model)>,
    clips: HashMap<PathBuf, Sound>,
}

impl Voices {
    fn work(mut self, inbox: Receiver<Job>) {
        loop {
            let job = match inbox.recv_timeout(IDLE) {
                Ok(job) => job,
                Err(RecvTimeoutError::Timeout) => { self.forget(); continue }
                Err(RecvTimeoutError::Disconnected) => return,
            };
            if job.stopped() { continue }
            let done = match &job.with {
                Mouth::Local { .. } => self.local(&job).map_err(|why| (Failure::ModelFailed, why)),
                Mouth::Service { .. } => self.service(&job),
            };
            job.end(done);
        }
    }

    fn forget(&mut self) {
        let Some((_, library)) = &self.library else { return };
        for (_, model) in self.mouth.take().into_iter().chain(self.aligner.take()) { library.free(model) }
        self.clips.clear();
    }

    fn open(&mut self, paths: &Paths) -> Result<&Library, String> {
        if self.library.as_ref().is_none_or(|(path, _)| *path != paths.library) {
            // Une seule bibliothèque par vie de ce programme : la remplacer demande de repartir.
            if self.library.is_some() { return Err("audio.cpp : mise à jour".into()) }
            self.library = Some((paths.library.clone(), Library::open(&paths.library)?));
        }
        Ok(&self.library.as_ref().expect("bibliothèque ouverte").1)
    }

    fn local(&mut self, job: &Job) -> Result<(), String> {
        let Mouth::Local { model, voice, paths } = &job.with else { return Ok(()) };
        let model = voices::model(model).ok_or("modèle inconnu")?;
        let voice = model.voice(voice.as_deref());
        if let Some((data, cache)) = &paths.espeak {
            // SAFETY: lu par la bibliothèque sur ce même fil, au chargement du modèle.
            unsafe { std::env::set_var("AUDIOCPP_ESPEAK_DATA", data); std::env::set_var("AUDIOCPP_ESPEAK_CACHE", cache) }
        }
        self.open(paths)?;
        let library = &self.library.as_ref().expect("bibliothèque ouverte").1;
        if self.mouth.as_ref().is_none_or(|(path, _)| *path != paths.model) {
            // Jamais deux voix en mémoire.
            if let Some((_, old)) = self.mouth.take() { library.free(old) }
            self.mouth = Some((paths.model.clone(), library.load(&paths.model, "tts", paths.metal)?));
        }
        let mouth = &self.mouth.as_ref().expect("voix chargée").1;
        let clip = match (&voice.clip, &paths.voice) {
            (Some(_), Some(path)) => {
                if !self.clips.contains_key(path) { self.clips.insert(path.clone(), clip(path)?); }
                self.clips.get(path)
            }
            _ => None,
        };
        let mut options: Vec<(String, String)> = model.options.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        match (&voice.clip, &paths.voice) {
            (Some(clip), _) => if let Some(name) = &model.clip_text { options.push((name.clone(), clip.text.clone())) },
            (None, Some(path)) => options.push(("voice_embedding_file".into(), path.to_string_lossy().into_owned())),
            (None, None) => if model.names_voice { options.push(("voice_id".into(), voice.id.clone())) },
        }
        let language = timing::language(&job.text).filter(|_| model.takes_language).and_then(|l| timing::native_language(l, &mouth.languages));
        let (mut limiter, mut passed): (Option<(Limiter, u32)>, f64) = (None, 0.);
        for span in timing::sentences(&job.text) {
            let mut left = vec![(job.text[span.clone()].to_owned(), false)];
            if model.plain { left[0].0 = timing::plain(&left[0].0) }
            let mut said: Vec<f32> = Vec::new();
            while let Some((line, retried)) = left.pop() {
                job.wait();
                if job.stopped() { return Ok(()) }
                if !line.chars().any(char::is_alphanumeric) { continue }
                let mut spoke = false;
                let done = library.say(mouth, &Ask { text: &line, language, options: &options, voice: clip }, |sound| {
                    if job.stopped() { return false }
                    spoke = true;
                    let (limiter, _) = limiter.get_or_insert_with(|| (Limiter::new(sound.rate), sound.rate));
                    let soft = limiter.push(&sound.pcm);
                    job.sound(whole(&soft), sound.rate);
                    said.extend(sound.pcm);
                    true
                });
                let Err(why) = done else { continue };
                // Une phrase en partie entendue ne se redit pas.
                if spoke { return Err(why) }
                if let Some(unknown) = why.split("no entry for codepoint ").nth(1).and_then(|n| n.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()).and_then(char::from_u32).filter(|c| line.contains(*c)) {
                    left.push((line.replace(unknown, " "), retried));
                } else if why.contains("symbols") && why.contains("exceeds") && let Some((first, second)) = timing::halves(&line) {
                    left.extend([(second.to_owned(), retried), (first.to_owned(), retried)]);
                } else if !retried && why.contains("no finite logits") {
                    left.push((line, true));
                } else {
                    return Err(why);
                }
            }
            let Some((_, rate)) = &limiter else { continue };
            let to = passed + said.len() as f64 / f64::from(*rate);
            job.words(place(library, &mut self.aligner, job.timing.as_ref(), &job.text, span, &Sound { pcm: said, rate: *rate }, passed));
            passed = to;
        }
        if let Some((limiter, rate)) = &mut limiter { job.sound(whole(&limiter.flush()), *rate) }
        Ok(())
    }

    fn service(&mut self, job: &Job) -> Result<(), (Failure, String)> {
        let Mouth::Service { service, model, voice, key } = &job.with else { return Ok(()) };
        // Sans elle, les mots se répartissent sur la durée.
        if let Some(paths) = &job.timing { let _ = self.open(paths); }
        let mut passed = 0.;
        for span in timing::pieces(&job.text, PIECE) {
            job.wait();
            if job.stopped() { return Ok(()) }
            let (piece, mut said, mut rate, mut letters, mut known) = (&job.text[span.clone()], Vec::<i16>::new(), 0, Letters::default(), false);
            // Les deux suites du même appel : le son, et les mots quand le service les donne.
            let words = std::cell::RefCell::new(Vec::new());
            Cloud::here().speak(*service, key, model.as_deref(), voice.as_deref(), piece, &job.cancel, |pcm, at| {
                rate = at;
                said.extend_from_slice(pcm);
                let found: Vec<Timed> = words.take();
                job.words(found);
                job.sound(pcm.to_vec(), at);
                !job.stopped()
            }, |timed| {
                known = true;
                let found = letters.push(piece, timed, passed).into_iter().map(|t| Timed { at: span.start + t.at.start..span.start + t.at.end, from: t.from });
                words.borrow_mut().extend(found);
            })?;
            job.words(words.take());
            if job.stopped() { return Ok(()) }
            if said.is_empty() || rate == 0 { return Err((Failure::ServiceFailed, String::new())) }
            let to = passed + said.len() as f64 / f64::from(rate);
            if !known {
                let sound = Sound { pcm: said.iter().map(|s| f32::from(*s) / 32_768.).collect(), rate };
                job.words(match &self.library {
                    Some((_, library)) => place(library, &mut self.aligner, job.timing.as_ref(), &job.text, span, &sound, passed),
                    None => timing::spread(&job.text, &timing::words(&job.text, span), passed, to),
                });
            }
            passed = to;
        }
        Ok(())
    }
}

/// Les mots d'un morceau dont le son est entier : retrouvés s'il y a de quoi, sinon répartis.
fn place(library: &Library, aligner: &mut Option<(PathBuf, Model)>, timing: Option<&Paths>, text: &str, span: std::ops::Range<usize>, sound: &Sound, from: f64) -> Vec<Timed> {
    let (words, to) = (timing::words(text, span), from + sound.pcm.len() as f64 / f64::from(sound.rate));
    let spelled: Vec<String> = words.iter().filter_map(|w| timing::spelling(&text[w.clone()])).filter(|s| !s.is_empty()).collect();
    let found = timing.filter(|_| !spelled.is_empty()).and_then(|paths| {
        if aligner.as_ref().is_none_or(|(path, _)| *path != paths.model) { *aligner = Some((paths.model.clone(), library.load(&paths.model, "align", paths.metal).ok()?)) }
        library.align(&aligner.as_ref()?.1, sound, &spelled.join(" ")).ok()
    });
    timing::place(text, &words, &found.unwrap_or_default(), from, to)
}

/// L'enregistrement à imiter : un WAV de 16 bits.
fn clip(path: &Path) -> Result<Sound, String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let (short, long) = (|at: usize| Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?)), |at: usize| Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?)));
    let (mut at, mut format) = (12, None);
    while let (Some(name), Some(size)) = (bytes.get(at..at + 4), long(at + 4)) {
        let body = at + 8;
        match name {
            b"fmt " => format = Some((short(body + 2), long(body + 4), short(body + 14))),
            b"data" => {
                let Some((Some(channels @ 1..), Some(rate), Some(16))) = format else { return Err("WAV".into()) };
                let data = &bytes[body..(body + size as usize).min(bytes.len())];
                let all: Vec<f32> = data.as_chunks().0.iter().map(|b| f32::from(i16::from_le_bytes(*b)) / 32_768.).collect();
                return Ok(Sound { pcm: all.chunks_exact(channels.into()).map(|f| f.iter().sum::<f32>() / f32::from(channels)).collect(), rate });
            }
            _ => {}
        }
        at = body + size as usize + (size as usize & 1);
    }
    Err("WAV".into())
}
