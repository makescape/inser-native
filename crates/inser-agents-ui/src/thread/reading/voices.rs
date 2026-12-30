//! Avec quoi une réponse se lit, au-delà des voix du Mac : un modèle téléchargé, ou un service en
//! ligne. Un programme à part les fait parler ([`inser_voice::mouth`]).
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use futures::channel::mpsc::unbounded;
use inser_voice::mouth::{Mouth, Order};
use inser_voice::protocol::Failure;
use inser_voice::service::{Cloud, Service, Speaks};
use inser_voice::store::Failed;
use inser_voice::voices::{self, Model, Shelf, Wanted};

use super::*;
use crate::thread::dictation::settings::ReadAloud;
use crate::thread::dictation::{Asked, Voice};

/// Le programme de lecture, vu d'ici. Ce qu'il dit arrive par le canal donné à [`super::init`].
pub trait Narrator {
    fn send(&self, order: &Order) -> Result<(), String>;
    /// Rend sa mémoire.
    fn stop(&self);
}

pub(super) struct Transfer { wanted: Wanted, percent: u64, checking: bool, cancel: Arc<AtomicBool>, _task: Task<()> }

/// Ce que le programme de lecture sait faire dire, et où en sont les téléchargements.
pub struct Voices {
    pub(super) narrator: Rc<dyn Narrator>,
    shelf: Shelf,
    transfer: Option<Transfer>,
    refused: Option<(Wanted, Failed)>,
    adopting: bool,
    adopted: Option<Result<usize, Failed>>,
    /// Les modèles et les voix de chaque service, et le modèle pris au départ.
    catalogs: HashMap<Service, Asked<(Vec<Speaks>, String)>>,
}

/// Après [`super::init`]. Sans lui, seules les voix du Mac sont proposées.
pub fn set_narrator(narrator: Rc<dyn Narrator>, shelf: Shelf, cx: &mut App) {
    if let Some(reading) = reading(cx) {
        reading.update(cx, |r, _| r.more = Some(Voices { narrator, shelf, transfer: None, refused: None, adopting: false, adopted: None, catalogs: HashMap::new() }));
    }
}

/// Le modèle local choisi, ou celui de départ.
pub fn local_model(s: &ReadAloud) -> &'static Model { s.model.as_deref().and_then(voices::model).unwrap_or(&voices::models()[0]) }

/// Ce qui empêche de lire, dit simplement.
pub fn failure_said(why: Failure, detail: &str, with: Reader) -> String {
    let who = with.service().map_or("", Service::company);
    let said = match why {
        Failure::KeyMissing if detail.is_empty() => return tr_format!("Add your {who} key in the voice settings.", "Ajoute ta clé {who} dans les réglages de la voix."),
        Failure::KeyMissing => tr_format!("The {who} key couldn't be read from the keychain. No text was sent.", "La clé {who} n'a pas pu être lue dans le trousseau. Aucun texte n'est parti."),
        Failure::KeyRefused => tr_format!("{who} refused this key. Check its permissions and billing.", "{who} a refusé cette clé. Vérifie ses droits et la facturation."),
        Failure::Quota => tr_format!("{who} says its usage limit is reached. Try again later.", "{who} dit que la limite d'usage est atteinte. Réessaie plus tard."),
        Failure::ModelUnavailable if with.service().is_some() => tr_format!("This voice can't be used at {who} any more. Choose another one.", "Cette voix n'est plus utilisable chez {who}. Choisis-en une autre."),
        Failure::ModelUnavailable => return tr("Download a voice first, in the voice settings.", "Télécharge d'abord une voix, dans les réglages de la voix.").into(),
        Failure::Network => tr_format!("{who} can't be reached. Check your connection.", "{who} est injoignable. Vérifie ta connexion."),
        Failure::PlaybackFailed => tr("The sound couldn't be played.", "Le son n'a pas pu être joué.").into(),
        Failure::ModelFailed => tr("The voice stopped. Try again, or choose another one.", "La voix s'est arrêtée. Réessaie, ou choisis-en une autre.").into(),
        _ => tr_format!("{who} couldn't read this reply.", "{who} n'a pas pu lire cette réponse."),
    };
    // Le détail d'une coupure est celui de curl, en anglais : il n'aide pas.
    if detail.is_empty() || why == Failure::Network { said } else { format!("{said} ({detail})") }
}

impl Reading {
    /// Les voix locales sont possibles sur ce système.
    pub fn offers_more(&self) -> bool { self.more.is_some() }
    pub fn has(&self, wanted: Wanted) -> bool { self.more.as_ref().is_some_and(|m| m.shelf.ready(wanted)) }
    /// Les octets à prendre pour l'avoir.
    pub fn to_fetch(&self, wanted: Wanted) -> u64 { self.more.as_ref().map_or(0, |m| m.shelf.to_fetch(wanted)) }
    pub fn size(&self, wanted: Wanted) -> u64 { self.more.as_ref().map_or(0, |m| m.shelf.size(wanted)) }
    pub fn fetching(&self) -> Option<(Wanted, u64, bool)> { self.more.as_ref()?.transfer.as_ref().map(|t| (t.wanted, t.percent, t.checking)) }
    pub fn refused(&self, wanted: Wanted) -> Option<&Failed> { self.more.as_ref()?.refused.as_ref().filter(|(w, _)| *w == wanted).map(|(_, why)| why) }
    pub fn adopting(&self) -> bool { self.more.as_ref().is_some_and(|m| m.adopting) }
    pub fn adopted(&self) -> Option<&Result<usize, Failed>> { self.more.as_ref()?.adopted.as_ref() }

    /// Un téléchargement à la fois. La première voix téléchargée depuis « Voix locale » sert aussitôt.
    pub fn fetch(&mut self, wanted: Wanted, cx: &mut Context<Self>) {
        let Some(more) = self.more.as_mut().filter(|m| m.transfer.is_none() && !m.adopting) else { return };
        let (shelf, cancel) = (more.shelf.clone(), Arc::new(AtomicBool::new(false)));
        let (tx, mut progress) = unbounded();
        let stop = cancel.clone();
        let work = cx.background_executor().spawn(async move { shelf.install(wanted, &stop, |got, total, checking| { let _ = tx.unbounded_send(((got * 100).checked_div(total).unwrap_or(0).min(100), checking)); }) });
        let task = cx.spawn(async move |this, cx| {
            let mut shown = None;
            while let Some(step) = progress.next().await {
                if shown.replace(step) == Some(step) { continue }
                let _ = this.update(cx, |r, cx| {
                    if let Some(t) = r.more.as_mut().and_then(|m| m.transfer.as_mut()) { (t.percent, t.checking) = step }
                    cx.notify();
                });
            }
            let done = work.await;
            let _ = this.update(cx, |r, cx| r.fetched(wanted, done, cx));
        });
        more.refused = None;
        more.transfer = Some(Transfer { wanted, percent: 0, checking: false, cancel, _task: task });
        cx.notify();
    }

    fn fetched(&mut self, wanted: Wanted, done: Result<(), Failed>, cx: &mut Context<Self>) {
        let Some(more) = &mut self.more else { return };
        more.transfer = None;
        more.refused = done.as_ref().err().filter(|why| **why != Failed::Cancelled).map(|why| (wanted, why.clone()));
        // Les réglages ont pu changer pendant le téléchargement.
        if let (Ok(()), Wanted::Model(model), Some(now)) = (&done, wanted, settings(cx)) && now.with == Reader::Local && !self.has(Wanted::Model(local_model(&now))) { self.use_local(model, cx) }
        cx.notify();
    }

    pub fn cancel_fetch(&mut self) { if let Some(t) = self.more.as_ref().and_then(|m| m.transfer.as_ref()) { t.cancel.store(true, Ordering::Relaxed) } }

    pub fn use_local(&mut self, model: &'static Model, cx: &mut Context<Self>) {
        self.stop(cx);
        // Une voix n'existe que dans son modèle.
        if let Some(voice) = dictation::voice(cx) { voice.update(cx, |v, cx| v.edit(|s| (s.read_aloud.model, s.read_aloud.voice) = (Some(model.id.clone()), None), cx)) }
    }

    pub fn remove(&mut self, wanted: Wanted, cx: &mut Context<Self>) {
        self.stop(cx);
        let Some(more) = &mut self.more else { return };
        // Le programme tient le fichier ouvert.
        more.narrator.stop();
        let gone = more.shelf.remove(wanted);
        more.refused = gone.err().map(|e| (wanted, Failed::Disk(e.to_string())));
        cx.notify();
    }

    /// Prend les voix d'un fichier ou d'un dossier de ce disque, puis ce qui manque pour les faire parler.
    pub fn adopt(&mut self, source: PathBuf, cx: &mut Context<Self>) {
        let Some(more) = self.more.as_mut().filter(|m| m.transfer.is_none() && !m.adopting) else { return };
        (more.adopting, more.adopted) = (true, None);
        let shelf = more.shelf.clone();
        let work = cx.background_executor().spawn(async move { shelf.adopt(&source, &AtomicBool::new(false)) });
        cx.spawn(async move |this, cx| {
            let found = work.await;
            let _ = this.update(cx, |r, cx| {
                if let Some(more) = &mut r.more { (more.adopting, more.adopted) = (false, Some(found.as_ref().map(Vec::len).map_err(Clone::clone))) }
                if let Some(first) = found.ok().and_then(|f| f.first().copied()) && !r.has(Wanted::Model(first)) { r.fetch(Wanted::Model(first), cx) }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    pub fn catalog(&self, service: Service) -> Asked<(Vec<Speaks>, String)> { self.more.as_ref().and_then(|m| m.catalogs.get(&service)).cloned().unwrap_or_default() }

    /// Demande à un service ses modèles et ses voix. `again` : même si la liste est déjà là.
    pub fn read_catalog(&mut self, service: Service, again: bool, cx: &mut Context<Self>) {
        let Some(more) = &mut self.more else { return };
        match more.catalogs.get(&service) { Some(Asked::Waiting) => return, Some(Asked::Got(_) | Asked::Failed(_)) if !again => return, _ => {} }
        more.catalogs.insert(service, Asked::Waiting);
        let work = ask_catalog(service, dictation::voice(cx), cx);
        cx.spawn(async move |this, cx| {
            let found = work.await;
            let _ = this.update(cx, |r, cx| {
                if let Some(more) = &mut r.more { more.catalogs.insert(service, found.map_or_else(|(why, _)| Asked::Failed(why), Asked::Got)); }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    /// Fait dire la suite par le programme de lecture. Faux : ce n'est pas lui qui lit.
    pub(super) fn narrate(&mut self, s: &ReadAloud, cx: &mut Context<Self>) -> bool {
        let (Some(more), Some(now)) = (&self.more, &mut self.now) else { return false };
        let (run, text) = (now.run, now.spoken.text[now.from..].to_owned());
        now.waiting = true;
        let speed = s.speed;
        match s.with {
            Reader::Local => {
                let model = local_model(s);
                let Some(with) = local_mouth(&more.shelf, model, s, inser_voice::timing::language(&text)) else { self.fail(Failure::ModelUnavailable, "", cx); return true };
                let order = Order::Say { run, text, with, speed, timing: more.shelf.timing() };
                self.order(&order, cx);
            }
            Reader::Xai | Reader::Openrouter | Reader::Elevenlabs => {
                let Some(service) = s.with.service() else { return false };
                let voice = dictation::voice(cx);
                let vault = voice.as_ref().and_then(|v| v.read(cx).vault());
                // ElevenLabs situe lui-même chaque caractère.
                let timing = if service == Service::Elevenlabs { None } else { more.shelf.timing() };
                let known = match more.catalogs.get(&service) { Some(Asked::Got(found)) => Some(found.clone()), _ => None };
                // OpenRouter n'a ni modèle ni voix par défaut : la liste les donne.
                let list = (service == Service::Openrouter && known.is_none()).then(|| ask_catalog(service, voice, cx));
                let (model, spoken_by) = (s.model.clone(), s.voice.clone());
                let key = cx.background_executor().spawn(async move { vault.map_or(Ok(None), |v| v.read(service)) });
                let task = cx.spawn(async move |this, cx| {
                    let ready = async {
                        let key = key.await.map_err(|why| (Failure::KeyMissing, why))?.ok_or((Failure::KeyMissing, String::new()))?;
                        let known = match list { Some(list) => Some(list.await?), None => known };
                        let (mut model, mut spoken_by) = (model, spoken_by);
                        if let (Service::Openrouter, Some((models, first))) = (service, &known) {
                            let chosen = model.get_or_insert_with(|| first.clone());
                            if spoken_by.is_none() { spoken_by = models.iter().find(|m| m.id == *chosen).and_then(|m| m.voices.first()).map(|v| v.id.clone()) }
                        }
                        Ok((key, model, spoken_by))
                    }.await;
                    let _ = this.update(cx, |r, cx| {
                        if r.now.as_ref().is_none_or(|n| n.run != run) { return }
                        match ready {
                            Ok((key, model, voice)) => {
                                r.order(&Order::Say { run, text, with: Mouth::Service { service, model, voice, key }, speed, timing }, cx);
                                // Mise en pause pendant la lecture de la clé.
                                if r.now.as_ref().is_some_and(|n| n.paused) { r.order(&Order::Pause, cx) }
                            }
                            Err((why, detail)) => r.fail(why, &detail, cx),
                        }
                    });
                });
                if let Some(now) = &mut self.now { now._key = Some(task) }
            }
            Reader::Off | Reader::System => return false,
        }
        true
    }

    pub(super) fn order(&mut self, order: &Order, cx: &mut Context<Self>) {
        let Some(sent) = self.more.as_ref().map(|m| m.narrator.send(order)) else { return };
        if let Err(why) = sent { self.fail(Failure::ModelFailed, &why, cx) }
    }

    /// Le pointeur arrive sur un bouton de lecture : la voix locale se charge, elle met un instant.
    pub fn warm(&mut self, cx: &mut Context<Self>) {
        let (Some(more), Some(s)) = (&self.more, settings(cx)) else { return };
        if s.with != Reader::Local || self.now.is_some() { return }
        if let Some(with) = local_mouth(&more.shelf, local_model(&s), &s, None) { let _ = more.narrator.send(&Order::Warm { with }); }
    }
}

/// Sans voix choisie, celle de la langue du texte. `None` : il manque un fichier.
fn local_mouth(shelf: &Shelf, model: &Model, s: &ReadAloud, language: Option<&str>) -> Option<Mouth> {
    let voice = model.voice_for(s.voice.as_deref(), language.unwrap_or(if is_fr() { "fr" } else { "en" })).id.clone();
    Some(Mouth::Local { model: model.id.clone(), paths: shelf.paths(model, Some(&voice))?, voice: Some(voice) })
}

type Catalog = Result<(Vec<Speaks>, String), (Failure, String)>;

fn ask_catalog(service: Service, voice: Option<Entity<Voice>>, cx: &mut App) -> Task<Catalog> {
    let vault = voice.and_then(|v| v.read(cx).vault());
    cx.background_executor().spawn(async move {
        // La liste d'OpenRouter est publique : sa clé reste où elle est.
        let key = match vault.filter(|_| service != Service::Openrouter) { Some(vault) => vault.read(service).map_err(|why| (Failure::KeyMissing, why))?, None => None };
        Cloud::here().speaking_models(service, key.as_ref(), &AtomicBool::new(false))
    })
}
