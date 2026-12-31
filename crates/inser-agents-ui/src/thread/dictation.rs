//! DEV-INS-309 : la dictée d'une consigne, comme celle de T3 Code. Le micro devient Stop pendant
//! l'écoute, puis un sablier le temps de transcrire ; le texte arrive dans le brouillon, à relire.
//!
//! Un programme à part (`inser-voice`) écoute et transcrit sur la machine, ou confie
//! l'enregistrement au service choisi. Ici : son état, le modèle à télécharger, les réglages, et
//! la place du texte.
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use futures::StreamExt as _;
use futures::channel::mpsc::{UnboundedReceiver, unbounded};
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::input::TextareaState;
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, AnyWindowHandle, App, Context, Div, ElementId, Entity, Global, MouseButton, Pixels, Role, SharedString, Stateful, Task, Window, WindowId, div, px, relative};
use inser_agents::compose::drafts::DraftsStore;
use inser_agents::settings::pages::{NamedPage, SettingsPage};
use inser_agents::store::{AgentsStore, DraftSlot};
use inser_agents::toasts::{Tone, toast};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::primitives::Lucide;
use inser_ui::typography;
use inser_voice::catalog::{self, Model, SILENCE};
use inser_voice::choice::{self, Place, Role as Advice, Tier};
use inser_voice::protocol::{Access, Card, Command, Ear, Event, Failure, Microphone, News, Speech};
use inser_voice::store::{Failed, Progress, Store};
use inser_voice::text::{self, Term};
use crate::theme::{ThreadTheme, ThreadTypography as _, alpha};

pub mod settings;
mod setup;
pub mod cleaning;
pub mod ears;
pub mod recording;
pub use ears::{Asked, Passing, Vault, set_vault};
pub use recording::{reads, takes_sound};
pub use settings::{Chosen, ShortcutMode, Transcriber, Unload, VoiceSettings};

/// Un modèle préparé sans servir, au passage du pointeur, attend au moins cela avant d'être rendu.
const PREPARED: Duration = Duration::from_secs(5 * 60);
/// En mode automatique, un appui plus long que cela écoute le temps de l'appui.
const HOLD: Duration = Duration::from_millis(300);
/// L'essai d'un modèle, dans les réglages : son texte n'est le brouillon de personne.
pub const TRIAL: &str = "voice-trial";
/// « Rien entendu » n'est pas une panne : l'avis s'efface seul.
const QUIET: Duration = Duration::from_millis(2500);
const READY: Duration = Duration::from_secs(8);
const BARS: usize = 24;

/// Le programme d'écoute, vu d'ici. Ses nouvelles arrivent par le canal donné à [`init`].
pub trait Listener {
    fn send(&self, command: &Command) -> Result<(), String>;
    fn stop(&self);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase { Idle, Starting, Listening, Transcribing, Cleaning }

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Notice {
    Ready,
    /// Une autre consigne est en cours de dictée.
    Busy,
    Failed(Failure, String),
    /// Le son n'a pas pu être joint au message, et pourquoi.
    NotJoined(String),
    /// Le programme d'écoute ne démarre pas, ou s'est arrêté.
    Broken(String),
    Download(Failed),
}

struct Dictation {
    id: u64,
    window: AnyWindowHandle,
    /// La clé du brouillon. C'est elle qui possède la dictée, pas le champ : Inser le recrée à
    /// chaque changement de conversation, et le texte arrive même s'il n'est plus à l'écran.
    draft: String,
    insert: Insert,
    phase: Phase,
    after: Option<After>,
    /// Le dictionnaire de son projet et le tien, au moment où elle commence.
    terms: Vec<Term>,
    /// Le son lui-même est joint au message : le fichier où il est écrit d'abord.
    sound: Option<PathBuf>,
    /// Apple télécharge la langue avant de transcrire.
    fetching: bool,
    /// La clé se lit dans le trousseau avant que le micro ne s'ouvre.
    _key: Option<Task<()>>,
}
type Insert = Rc<dyn Fn(&str, &mut Window, &mut App) -> bool>;
/// Envoyer, demandé pendant l'écoute.
struct After {
    /// Ce qui partirait est encore ce qui a été demandé. À lire avant d'écrire : le texte dicté
    /// change lui-même le brouillon.
    same: Box<dyn FnOnce(&mut App) -> bool>,
    then: Then,
}
type Then = Box<dyn FnOnce(bool, &mut Window, &mut App)>;
type OnClose = Box<dyn Fn(&mut Voice, &mut Context<Voice>)>;

struct Download { model: &'static Model, received: u64, checking: bool, cancel: Arc<AtomicBool>, asked: Option<(String, AnyWindowHandle)>, _task: Task<()> }

/// Où en est la mémoire du modèle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Memory { Empty, Loading, Loaded }

/// L'essai du micro, dans les réglages : dix secondes, puis on les réécoute.
#[derive(Clone, Debug, PartialEq)]
pub enum Trial {
    Opening,
    Recording { since: Instant },
    Ready { seconds: f32, at: f32, playing: bool },
    Failed(Failure, String),
}

/// La touche du raccourci, tant qu'elle est enfoncée.
struct Held { dictation: u64, since: Instant, _watch: Task<()> }

struct Shown {
    draft: String,
    window: AnyWindowHandle,
    notice: Notice,
    /// Ce qui a été dit est gardé par le programme d'écoute : réessayer ne demande pas de redire.
    again: Option<Insert>,
}

pub struct Voice {
    listener: Rc<dyn Listener>,
    store: Store,
    file: Option<PathBuf>,
    settings: VoiceSettings,
    save_failed: bool,
    dictation: Option<Dictation>,
    last: u64,
    levels: Entity<Levels>,
    notice: Option<Shown>,
    /// La fenêtre de première dictée, si elle est ouverte.
    setup: Option<setup::Setup>,
    clear: Option<Task<()>>,
    download: Option<Download>,
    /// Pourquoi le dernier téléchargement n'a pas abouti, et de quel modèle, pour les réglages.
    refused: Option<(&'static str, Failed)>,
    /// Les modèles présents, relus quand ils changent.
    present: HashSet<&'static str>,
    adopting: Option<Task<()>>,
    adopted: Option<Result<usize, Failed>>,
    pub microphones: Vec<Microphone>,
    pub access: Option<Access>,
    pub cards: Vec<Card>,
    memory: Memory,
    /// Ce qui est déjà entendu de la dictée en cours.
    heard: Option<(String, String)>,
    trial: Option<(u64, Trial)>,
    held: Option<Held>,
    /// Le texte entendu, pendant qu'un modèle le nettoie.
    cleaning: Option<cleaning::Cleaning>,
    idle: Option<Task<()>>,
    vault: Option<Arc<dyn Vault>>,
    /// Les services dont la clé est rangée. Absent : pas encore regardé.
    keys: HashMap<inser_voice::service::Service, bool>,
    /// Les langues qu'Apple écoute sur ce Mac. Vide : il ne sait pas le faire.
    apple: Option<Vec<String>>,
    listeners: recording::Listeners,
    listening_models: ears::Asked<Vec<inser_voice::service::Choice>>,
    _keys: Task<()>,
    _news: Task<()>,
}

struct GlobalVoice {
    voice: Entity<Voice>,
    /// Le moteur et le modèle qui liront chaque brouillon dessiné.
    readers: RefCell<HashMap<String, (String, String)>>,
    /// Les brouillons dont le champ est dessiné, par fenêtre, dans l'image en cours.
    drawn: RefCell<HashMap<WindowId, HashSet<String>>>,
}
impl Global for GlobalVoice {}

/// L'application fournit le programme d'écoute. Sans lui, aucun bouton ni réglage.
pub fn init(listener: Rc<dyn Listener>, mut news: UnboundedReceiver<News>, store: Store, file: Option<PathBuf>, cx: &mut App) {
    let settings = file.as_deref().map(VoiceSettings::read).unwrap_or_default();
    let present = present(&store);
    let voice = cx.new(|cx: &mut Context<Voice>| Voice {
        listener, store, file, settings, save_failed: false, dictation: None, last: 0,
        levels: cx.new(|_| Levels::default()), notice: None, setup: None, clear: None, download: None, refused: None,
        present, adopting: None, adopted: None, microphones: Vec::new(), access: None, cards: Vec::new(), memory: Memory::Empty,
        heard: None, trial: None, held: None, cleaning: None, idle: None,
        vault: None, keys: HashMap::new(), apple: None, listeners: Default::default(), listening_models: Default::default(), _keys: Task::ready(()),
        _news: cx.spawn(async move |this, cx| {
            while let Some(news) = news.next().await {
                if this.update(cx, |v, cx| v.hear(news, cx)).is_err() { break }
            }
        }),
    });
    cx.set_global(GlobalVoice { voice, readers: Default::default(), drawn: Default::default() });
}

pub fn voice(cx: &App) -> Option<Entity<Voice>> { cx.try_global::<GlobalVoice>().map(|g| g.voice.clone()) }

/// La fenêtre de première dictée est ouverte.
pub fn setting_up(cx: &App) -> bool { voice(cx).is_some_and(|v| v.read(cx).setup.is_some()) }

fn present(store: &Store) -> HashSet<&'static str> {
    catalog::models().iter().filter(|m| store.installed(*m).is_some()).map(|m| m.id.as_str()).collect()
}

/// Le projet d'un brouillon, pour son dictionnaire.
fn project_of(draft: &str, cx: &App) -> Option<String> {
    let store = AgentsStore::try_global(cx)?.read(cx);
    match DraftSlot::ALL.into_iter().find(|slot| slot.key() == draft) {
        Some(slot) => store.draft_project(slot).cloned(),
        None => store.session_project(draft),
    }
}

/// Le micro sert à ce brouillon : pour écrire, ou pour y joindre le son.
fn offered(draft: &str, cx: &App) -> bool {
    voice(cx).is_some_and(|v| v.read(cx).settings.transcriber != Transcriber::Off) || takes_sound(draft, cx)
}

/// `None` : pas de dictée sur ce système, ou éteinte dans les réglages.
pub fn phase(draft: &str, cx: &App) -> Option<Phase> {
    let voice = voice(cx)?;
    if !offered(draft, cx) { return None }
    let voice = voice.read(cx);
    Some(voice.dictation.as_ref().filter(|d| d.draft == draft).map_or(Phase::Idle, |d| d.phase))
}

/// Le micro ou son raccourci : commence, ou termine et garde le texte. Faux sans dictée.
pub fn toggle(draft: &str, insert: impl Fn(&str, &mut Window, &mut App) -> bool + 'static, window: &Window, cx: &mut App) -> bool {
    let Some(voice) = voice(cx).filter(|_| offered(draft, cx)) else { return false };
    let window = window.window_handle();
    let waits = voice.read(cx).waits();
    voice.update(cx, |v, cx| match v.dictation.as_mut().map(|d| (d.draft == draft, d)) {
        // Ce qui a été dit attend encore : le reprendre, comme chez T3 Code, plutôt que l'effacer.
        None if v.notice.as_ref().is_some_and(|s| s.draft == draft && s.again.is_some()) => v.retry(window, Rc::new(insert), cx),
        // Une autre consigne en tient un : dicter ici le perdrait. Son avis reste en haut de la fenêtre.
        None if waits => cx.defer(|cx| { toast(cx, kept_elsewhere().to_owned(), Tone::Info, Default::default()); }),
        None => v.start(window, draft.to_owned(), Rc::new(insert), cx),
        Some((false, _)) => v.tell(draft, window, Notice::Busy, Some(READY), cx),
        Some((true, d)) if d.phase == Phase::Listening => {
            // Le champ a pu être recréé depuis le début.
            (d.window, d.insert) = (window, Rc::new(insert));
            v.finish(cx);
        }
        Some((true, d)) if d.phase == Phase::Starting => v.discard(cx),
        Some((true, d)) if d.phase == Phase::Cleaning => {
            (d.window, d.insert) = (window, Rc::new(insert));
            v.skip_cleaning(cx);
        }
        Some((true, _)) => {}
    });
    true
}

fn kept_elsewhere() -> &'static str {
    tr("A recording is still waiting. Try it again or dismiss its notice first.", "Un enregistrement attend encore. Réessaie-le ou ferme son avis d'abord.")
}

/// macOS répète une touche maintenue : seul son premier appui compte.
fn repeated() -> bool {
    #[cfg(target_os = "macos")]
    {
        use objc2::msg_send;
        use objc2::runtime::{AnyClass, AnyObject, Bool};
        let Some(class) = AnyClass::get(c"NSApplication") else { return false };
        // SAFETY: sur le fil principal, pendant l'action d'une touche ; `isARepeat` n'est lu que
        // d'un évènement clavier (10 : touche enfoncée).
        unsafe {
            let app: *mut AnyObject = msg_send![class, sharedApplication];
            if app.is_null() { return false }
            let event: *mut AnyObject = msg_send![app, currentEvent];
            if event.is_null() { return false }
            let kind: usize = msg_send![event, type];
            if kind != 10 { return false }
            let again: Bool = msg_send![event, isARepeat];
            again.as_bool()
        }
    }
    #[cfg(not(target_os = "macos"))]
    false
}

/// Le raccourci : comme le bouton, ou le temps de l'appui selon son mode. Faux sans dictée.
pub fn press(draft: &str, insert: impl Fn(&str, &mut Window, &mut App) -> bool + 'static, window: &Window, cx: &mut App) -> bool {
    if repeated() { return voice(cx).is_some() }
    let idle = phase(draft, cx) == Some(Phase::Idle);
    if !toggle(draft, insert, window, cx) { return false }
    let keys = window.modifiers();
    if let Some(voice) = voice(cx) {
        let window = window.window_handle();
        voice.update(cx, |v, cx| {
            v.held = None;
            let Some(dictation) = v.dictation.as_ref().filter(|d| idle && d.phase == Phase::Starting).map(|d| d.id) else { return };
            // Sans touche à relâcher, le raccourci commence et termine.
            if v.settings.shortcut == ShortcutMode::Toggle || !keys.modified() { return }
            // macOS ne dit pas toujours qu'une lettre est relâchée sous ⌘ : ⇧ ou ⌘ relâchée suffit.
            let watch = cx.spawn(async move |this, cx| loop {
                cx.background_executor().timer(Duration::from_millis(30)).await;
                let down = window.update(cx, |_, w, _| w.is_window_active() && keys.is_subset_of(&w.modifiers())).unwrap_or(false);
                if !down {
                    let _ = this.update(cx, |v, cx| v.release(cx));
                    return;
                }
            });
            v.held = Some(Held { dictation, since: cx.background_executor().now(), _watch: watch });
        });
    }
    true
}

/// Échap : jette l'enregistrement, ou ferme la fenêtre de première dictée ou l'avis. Faux s'il n'y avait rien à fermer.
pub fn escape(draft: &str, cx: &mut App) -> bool {
    let Some(voice) = voice(cx) else { return false };
    voice.update(cx, |v, cx| {
        if v.dictation.as_ref().is_some_and(|d| d.draft == draft) {
            v.discard(cx);
            return true;
        }
        if v.setup.as_ref().is_some_and(|s| s.draft == draft) { return v.close_setup(cx).is_some() }
        v.dismiss(draft, cx)
    })
}

/// Ce brouillon attend encore ce qui se dit : Envoyer le terminera d'abord. Un objectif part avec
/// un texte ; le son joint n'en est pas un.
pub fn awaited(draft: &str, goal: bool, cx: &App) -> bool {
    voice(cx).is_some_and(|v| v.read(cx).dictation.as_ref().is_some_and(|d| {
        d.draft == draft && matches!(d.phase, Phase::Listening | Phase::Transcribing | Phase::Cleaning) && !(goal && d.sound.is_some())
    }))
}

/// Pourquoi rien n'est parti, après un Envoyer demandé pendant l'écoute.
pub fn held_back() -> &'static str {
    tr("The draft, or where it goes, changed before your dictation was written. Review it, then send.", "Le brouillon ou sa destination a changé avant l'arrivée du texte dicté. Relis-le, puis envoie.")
}

/// Envoyer pendant la dictée : terminer d'abord, puis `then`. Faux si rien n'est à attendre.
/// `same` dit, juste avant que le texte s'écrive, si le brouillon et sa destination sont encore
/// ceux de l'appui ; `then` reçoit sa réponse. Faux : le texte reste à relire, rien ne doit partir.
pub fn finish_then(
    draft: &str, cx: &mut App, same: impl FnOnce(&mut App) -> bool + 'static, then: impl FnOnce(bool, &mut Window, &mut App) + 'static,
) -> bool {
    let Some(voice) = voice(cx) else { return false };
    voice.update(cx, |v, cx| {
        let Some(d) = v.dictation.as_mut().filter(|d| d.draft == draft) else { return false };
        match d.phase {
            Phase::Listening | Phase::Transcribing | Phase::Cleaning => {
                d.after = Some(After { same: Box::new(same), then: Box::new(then) });
                if d.phase == Phase::Listening { v.finish(cx) }
                true
            }
            // Le micro n'écoutait pas encore : rien n'a été dit.
            _ => { v.discard(cx); false }
        }
    })
}

/// Écrit au curseur, à la place de la sélection. Tout le brouillon sélectionné reste : c'est
/// d'ordinaire ce qu'on vient de copier.
pub fn write(input: &mut TextareaState, spoken: &str, window: &mut Window, cx: &mut Context<TextareaState>) {
    let value = input.value();
    let mut range = input.selected_range();
    if range == (0..value.len()) { range = value.len()..value.len() }
    let spoken = text::spaced(&value, range.clone(), spoken);
    input.set_selected_range(range, cx);
    input.replace(spoken, window, cx);
}

impl Voice {
    pub fn settings(&self) -> &VoiceSettings { &self.settings }
    pub fn save_failed(&self) -> bool { self.save_failed }

    /// Le modèle qui transcrit : le tien, sinon le conseillé, s'il connaît ta langue.
    pub fn model(&self) -> &'static Model {
        if let Some(chosen) = self.settings.model.as_deref().and_then(catalog::model) { return chosen }
        let usual = catalog::model(catalog::DEFAULT).expect("le modèle conseillé est au catalogue");
        match self.settings.language.as_deref() {
            Some(language) if !choice::hears(usual, language) => choice::recommend(catalog::models(), &[language], self.tier()).iter()
                .find(|(_, advice)| *advice == Advice::Recommended).and_then(|(id, _)| catalog::model(id)).unwrap_or(usual),
            _ => usual,
        }
    }

    /// Les mesures du catalogue qui valent pour ce matériel.
    pub fn tier(&self) -> Tier {
        let no_card = self.settings.hardware == settings::AUTO && self.access.is_some() && self.cards.is_empty();
        if self.settings.hardware == settings::CPU || no_card { Tier::Cpu } else { Tier::Accelerated }
    }

    pub fn place(&self, model: &Model) -> Place {
        if self.download.as_ref().is_some_and(|d| d.model.id == model.id) { return Place::Downloading }
        if !self.present.contains(model.id.as_str()) { return Place::Absent }
        if self.model().id == model.id { Place::Active } else { Place::Installed }
    }

    pub fn refused(&self, model: &Model) -> Option<&Failed> { self.refused.as_ref().filter(|(id, _)| *id == model.id).map(|(_, why)| why) }
    pub fn installed(&self) -> bool { self.store.installed(self.model()).is_some() }
    /// La part reçue d'un téléchargement interrompu, en pour cent.
    pub fn kept(&self, model: &Model) -> u64 { self.store.received(model) * 100 / model.size }
    /// Le téléchargement en cours : sa part en pour cent, et s'il vérifie le fichier.
    pub fn downloading(&self) -> Option<(u64, bool)> {
        self.download.as_ref().map(|d| ((d.received * 100 / d.model.size).min(100), d.checking))
    }
    pub fn memory(&self) -> Memory { self.memory }
    pub fn trial(&self) -> Option<&Trial> { self.trial.as_ref().map(|(_, t)| t) }
    pub fn levels(&self) -> Entity<Levels> { self.levels.clone() }
    /// Une dictée est en cours, ici ou ailleurs.
    pub fn busy(&self) -> bool { self.dictation.is_some() }
    /// Ce qui est entendu de la dictée de ce brouillon : une part sûre, une que la suite changera.
    pub fn heard(&self, draft: &str) -> Option<&(String, String)> {
        self.heard.as_ref().filter(|_| self.dictation.as_ref().is_some_and(|d| d.draft == draft))
    }
    /// Apple télécharge la langue de la dictée de ce brouillon.
    fn fetching(&self, draft: &str) -> bool { self.dictation.as_ref().is_some_and(|d| d.draft == draft && d.fetching && d.phase == Phase::Transcribing) }
    /// Un enregistrement attend dans le programme d'écoute, que l'arrêter perdrait.
    fn waits(&self) -> bool { self.notice.as_ref().is_some_and(|s| s.again.is_some()) }
    /// Ce qui a empêché la dernière dictée de ce brouillon.
    pub fn trouble(&self, draft: &str) -> Option<SharedString> {
        match &self.notice.as_ref().filter(|s| s.draft == draft)?.notice {
            Notice::Failed(why, detail) => Some(said(failure_text(*why), detail)),
            Notice::NotJoined(why) => Some(why.clone().into()),
            Notice::Broken(detail) => Some(said(tr("Dictation stopped", "La dictée s'est arrêtée"), detail)),
            _ => None,
        }
    }
    /// Un choix de fichier en cours, ou ce qu'il a donné.
    pub fn adopting(&self) -> bool { self.adopting.is_some() }
    pub fn adopted(&self) -> Option<&Result<usize, Failed>> { self.adopted.as_ref() }

    pub fn edit(&mut self, edit: impl FnOnce(&mut VoiceSettings), cx: &mut Context<Self>) {
        let mut next = self.settings.clone();
        edit(&mut next);
        if next == self.settings { return }
        self.save_failed = self.file.as_ref().is_some_and(|f| next.save(f).is_err());
        if !self.save_failed { self.settings = next }
        cx.notify();
        cx.refresh_windows();
    }

    /// Les micros branchés, pour les réglages. N'en ouvre aucun.
    pub fn read_microphones(&mut self, cx: &mut Context<Self>) {
        let _ = self.listener.send(&Command::Devices);
        self.rest(PREPARED, cx);
    }

    /// Rend la mémoire du modèle, en arrêtant son programme.
    pub fn unload(&mut self, cx: &mut Context<Self>) {
        if self.dictation.is_some() || self.waits() { return }
        self.halt();
        cx.notify();
    }

    fn halt(&mut self) {
        self.listener.stop();
        (self.memory, self.idle) = (Memory::Empty, None);
        // L'essai du micro vivait dans le programme.
        if !matches!(self.trial, Some((_, Trial::Failed(..)))) { self.trial = None }
    }

    pub fn use_model(&mut self, model: &'static Model, cx: &mut Context<Self>) {
        self.abandon(cx);
        self.change_model();
        self.edit(|s| s.model = Some(model.id.clone()), cx);
    }

    /// Change le matériel : le modèle sera rechargé dessus.
    pub fn use_hardware(&mut self, hardware: String, cx: &mut Context<Self>) {
        self.abandon(cx);
        self.change_model();
        self.edit(|s| s.hardware = hardware, cx);
    }

    /// Rend la mémoire de l'ancien modèle. Un enregistrement qui attend garde le programme ouvert :
    /// le prochain chargement remplacera le modèle.
    fn change_model(&mut self) { if self.waits() { self.memory = Memory::Empty } else { self.halt() } }

    /// Prend les modèles d'un fichier ou d'un dossier déjà sur ce disque.
    pub fn adopt(&mut self, source: PathBuf, cx: &mut Context<Self>) {
        if self.adopting.is_some() || self.download.is_some() { return }
        self.adopted = None;
        let store = self.store.clone();
        let work = cx.background_executor().spawn(async move { store.adopt(&source, catalog::models(), &AtomicBool::new(false)) });
        self.adopting = Some(cx.spawn(async move |this, cx| {
            let taken = work.await;
            let _ = this.update(cx, |v, cx| {
                v.adopting = None;
                v.present = present(&v.store);
                // Le modèle qui servait n'est pas là : le premier trouvé prend sa place.
                if let Some(first) = taken.as_ref().ok().and_then(|t| t.first()).and_then(|id| catalog::model(id)) && !v.installed() { v.use_model(first, cx) }
                v.adopted = Some(taken.map(|t| t.len()));
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn microphones_wanted(&self) -> Vec<String> { self.settings.order().into_iter().map(|m| m.id).collect() }

    pub fn start_trial(&mut self, cx: &mut Context<Self>) {
        // Un essai prendrait la place de l'enregistrement qui attend.
        if self.dictation.is_some() { return }
        if self.waits() { return cx.defer(|cx| { toast(cx, kept_elsewhere().to_owned(), Tone::Info, Default::default()); }) }
        self.last += 1;
        super::reading::hush(cx);
        let test = Command::Test { id: self.last, microphones: self.microphones_wanted() };
        self.levels.update(cx, |l, _| l.0.clear());
        self.trial = Some((self.last, match self.listener.send(&test) {
            Ok(()) => Trial::Opening,
            Err(why) => Trial::Failed(Failure::MicrophoneFailed, why),
        }));
        // Le programme garde l'enregistrement : il ne s'arrête pas tant qu'il est à réécouter.
        self.idle = None;
        cx.notify();
    }

    pub fn stop_trial(&mut self) {
        if let Some((id, Trial::Recording { .. })) = &self.trial { let _ = self.listener.send(&Command::Stop { id: *id }); }
    }

    /// Ferme l'essai et l'oublie, micro compris.
    pub fn close_trial(&mut self, cx: &mut Context<Self>) {
        let Some((id, trial)) = self.trial.take() else { return };
        match trial {
            Trial::Opening | Trial::Recording { .. } => { let _ = self.listener.send(&Command::Cancel { id }); }
            Trial::Ready { .. } => { let _ = self.listener.send(&Command::Forget); }
            Trial::Failed(..) => {}
        }
        self.rest(PREPARED, cx);
        cx.notify();
    }

    /// Fait entendre l'essai depuis `from`, ou le met en pause.
    pub fn play_trial(&mut self, from: Option<f32>, cx: &mut Context<Self>) {
        let Some((_, Trial::Ready { at, .. })) = &mut self.trial else { return };
        let _ = match from {
            Some(from) => { *at = from; self.listener.send(&Command::Play { from }) }
            None => self.listener.send(&Command::Pause),
        };
        cx.notify();
    }

    /// Abandonne l'essai d'un modèle, quand on quitte les réglages.
    pub fn leave(&mut self, cx: &mut Context<Self>) {
        self.close_trial(cx);
        if self.dictation.as_ref().is_some_and(|d| d.draft == TRIAL) { self.discard(cx) }
        self.dismiss(TRIAL, cx);
    }

    /// La touche est relâchée : un appui long termine la dictée.
    fn release(&mut self, cx: &mut Context<Self>) {
        let Some(held) = self.held.take() else { return };
        let long = self.settings.shortcut == ShortcutMode::Hold || cx.background_executor().now().duration_since(held.since) >= HOLD;
        let Some(d) = self.dictation.as_ref().filter(|d| long && d.id == held.dictation) else { return };
        match d.phase {
            Phase::Listening => self.finish(cx),
            // Relâchée avant que le micro n'écoute : rien n'a été dit.
            Phase::Starting => self.discard(cx),
            _ => {}
        }
    }

    /// Le pointeur arrive sur le micro : le modèle sera prêt au clic.
    fn warm(&mut self, cx: &mut Context<Self>) {
        if self.settings.transcriber == Transcriber::ThisComputer && self.dictation.is_none() && self.load().is_ok() { self.rest(PREPARED, cx) }
    }

    fn load(&mut self) -> Result<(), Notice> {
        let model = self.store.installed(self.model()).ok_or_else(|| Notice::Broken(String::new()))?;
        // Toujours donné : il trouve aussi les pauses où couper un long enregistrement.
        let load = Command::Load { model, silence: self.store.installed(&SILENCE), hardware: self.settings.hardware.clone() };
        self.listener.send(&load).map_err(Notice::Broken)?;
        if self.memory == Memory::Empty { self.memory = Memory::Loading }
        Ok(())
    }

    fn start(&mut self, window: AnyWindowHandle, draft: String, insert: Insert, cx: &mut Context<Self>) {
        self.notice = None;
        let sound = takes_sound_now(self, &draft, cx);
        if !sound && self.settings.transcriber == Transcriber::ThisComputer && !self.installed() { return self.set_up(draft, window, insert, cx) }
        self.begin(window, draft, insert, sound, false, cx);
    }

    /// Reprend l'enregistrement gardé par un échec, avec les réglages d'aujourd'hui.
    fn retry(&mut self, window: AnyWindowHandle, insert: Insert, cx: &mut Context<Self>) {
        let Some(shown) = self.notice.take() else { return };
        let sound = takes_sound_now(self, &shown.draft, cx);
        if !sound && self.settings.transcriber == Transcriber::Off {
            // Plus rien ne transcrit : l'avis reste, et dit quoi faire.
            self.notice = Some(shown);
            return self.open_settings(cx);
        }
        self.begin(window, shown.draft, insert, sound, true, cx);
    }

    fn open_settings(&self, cx: &mut Context<Self>) {
        cx.defer(|cx| crate::main_command(None, cx, |s, cx| s.open_settings(Some(SettingsPage::Named(NamedPage::Voice)), cx)));
    }

    /// `again` : sans rouvrir le micro, ce qui a été dit est déjà enregistré.
    fn begin(&mut self, window: AnyWindowHandle, draft: String, insert: Insert, sound: bool, again: bool, cx: &mut Context<Self>) {
        self.last += 1;
        let id = self.last;
        let project = project_of(&draft, cx);
        let terms = self.settings.terms_for(project.as_deref());
        let sound = sound.then(|| self.sound_file());
        (self.idle, self.heard, self.trial) = (None, None, None);
        super::reading::hush(cx);
        self.levels.update(cx, |l, _| l.0.clear());
        let wanted = match &sound { Some(path) => ears::Wanted::Ready(Ear::File { path: path.clone() }), None => self.wanted() };
        let phase = if again { Phase::Transcribing } else { Phase::Starting };
        self.dictation = Some(Dictation { id, window, draft, insert, phase, after: None, terms, sound, fetching: false, _key: None });
        match wanted {
            ears::Wanted::Ready(ear) => self.open(ear, again, cx),
            // Une clé dont on sait qu'elle manque n'ouvre pas le micro pour rien.
            ears::Wanted::Service(service) if self.has_key(service) == Some(false) => self.fail(Notice::Failed(Failure::KeyMissing, String::new()), again, cx),
            ears::Wanted::Service(service) => {
                let key = self.ear_of(service, cx);
                let task = cx.spawn(async move |this, cx| {
                    let ear = key.await;
                    let _ = this.update(cx, |v, cx| {
                        if v.dictation.as_ref().is_none_or(|d| d.id != id) { return }
                        match ear { Ok(ear) => v.open(ear, again, cx), Err((why, detail)) => v.fail(Notice::Failed(why, detail), again, cx) }
                    });
                });
                if let Some(d) = &mut self.dictation { d._key = Some(task) }
            }
        }
        cx.refresh_windows();
    }

    /// Donne l'ordre au programme d'écoute.
    fn open(&mut self, ear: Ear, again: bool, cx: &mut Context<Self>) {
        let Some(d) = &self.dictation else { return };
        let (id, project) = (d.id, project_of(&d.draft, cx));
        let model = self.model();
        let ours = matches!(ear, Ear::Model);
        let speech = Speech {
            language: if ours { choice::effective_language(model, self.settings.language.as_deref()).map(str::to_owned) } else { self.settings.language.clone() },
            // Le nom du projet se dit souvent ; il aide à l'entendre, sans rien corriger.
            vocabulary: text::vocabulary(&d.terms.iter().cloned().chain(project.as_deref().and_then(|p| p.rsplit(['/', '\\']).next()).and_then(text::parse_term)).collect::<Vec<_>>()),
            translate: ours && self.settings.translate && model.supports_translation,
            live: self.settings.live,
            skip_silence: self.settings.skip_silence,
        };
        let order = if again { Command::Again { id, speech, with: ear } } else { Command::Start { id, microphones: self.microphones_wanted(), speech, with: ear } };
        let ready = if ours { self.load() } else { Ok(()) };
        if let Err(notice) = ready.and_then(|()| self.listener.send(&order).map_err(Notice::Broken)) { self.fail(notice, false, cx) }
    }

    fn finish(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.dictation.as_mut() else { return };
        d.phase = Phase::Transcribing;
        let stop = Command::Stop { id: d.id };
        if let Err(why) = self.listener.send(&stop) { return self.fail(Notice::Broken(why), false, cx) }
        cx.refresh_windows();
    }

    fn discard(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.dictation.take() else { return };
        self.cleaning = None;
        let _ = self.listener.send(&Command::Cancel { id: d.id });
        self.rest(Duration::ZERO, cx);
        cx.refresh_windows();
    }

    /// Le modèle change : la dictée en cours s'arrête, mais ce qui est déjà entendu arrive.
    fn abandon(&mut self, cx: &mut Context<Self>) {
        self.skip_cleaning(cx);
        self.discard(cx);
    }

    /// `kept` : le programme d'écoute garde ce qui a été dit, jusqu'à la reprise ou la fermeture de l'avis.
    fn fail(&mut self, notice: Notice, kept: bool, cx: &mut Context<Self>) {
        let Some(d) = self.dictation.take() else { return };
        self.rest(Duration::ZERO, cx);
        self.tell(&d.draft, d.window, notice, None, cx);
        // L'essai d'un modèle, dans les réglages, se refait d'un clic.
        if kept && d.draft != TRIAL && let Some(shown) = &mut self.notice { shown.again = Some(d.insert) }
    }

    fn tell(&mut self, draft: &str, window: AnyWindowHandle, notice: Notice, during: Option<Duration>, cx: &mut Context<Self>) {
        self.notice = Some(Shown { draft: draft.to_owned(), window, notice: notice.clone(), again: None });
        let draft = draft.to_owned();
        self.clear = during.map(|time| cx.spawn(async move |this, cx| {
            cx.background_executor().timer(time).await;
            let _ = this.update(cx, |v, cx| if v.notice.as_ref().is_some_and(|s| s.draft == draft && s.notice == notice) { v.dismiss(&draft, cx); });
        }));
        cx.refresh_windows();
    }

    fn dismiss(&mut self, draft: &str, cx: &mut Context<Self>) -> bool {
        let Some(shown) = self.notice.take_if(|s| s.draft == draft) else { return false };
        // Fermer l'avis jette ce qui attendait, comme il le dit.
        if shown.again.is_some() {
            let _ = self.listener.send(&Command::Forget);
            self.rest(Duration::ZERO, cx);
        }
        cx.refresh_windows();
        true
    }

    /// Le programme s'arrête après un repos, d'au moins `least` : la mémoire du modèle est rendue.
    fn rest(&mut self, least: Duration, cx: &mut Context<Self>) {
        self.idle = self.settings.unload.after().map(|idle| idle.max(least)).map(|idle| cx.spawn(async move |this, cx| {
            cx.background_executor().timer(idle).await;
            let _ = this.update(cx, |v, cx| if v.dictation.is_none() && v.trial.is_none() { v.unload(cx) });
        }));
    }

    fn hear(&mut self, news: News, cx: &mut Context<Self>) {
        let current = self.dictation.as_ref().map(|d| d.id);
        let event = match news {
            News::Said(event) => event,
            News::Gone => {
                self.halt();
                cx.notify();
                // Il tenait l'enregistrement qui attendait : l'avis ne peut plus promettre de le reprendre.
                if let Some(shown) = self.notice.as_mut().filter(|s| s.again.is_some()) {
                    (shown.again, shown.notice) = (None, Notice::Broken(tr("the recording is lost", "l'enregistrement est perdu").into()));
                    cx.refresh_windows();
                }
                // Le texte est déjà entendu : son programme ne sert plus.
                if self.cleaning.is_some() { return }
                let spoken = self.dictation.as_ref().is_some_and(|d| d.phase != Phase::Starting);
                let detail = if spoken { tr("the recording is lost", "l'enregistrement est perdu") } else { "" };
                return self.fail(Notice::Broken(detail.into()), false, cx);
            }
        };
        match event {
            Event::Loaded { .. } => {
                self.memory = Memory::Loaded;
                cx.notify();
            }
            Event::Failed { id: None, why: Failure::ModelFailed, .. } => {
                self.memory = Memory::Empty;
                cx.notify();
            }
            Event::Failed { id: None, why: Failure::PlaybackFailed, detail, .. } => {
                if let Some((_, trial)) = &mut self.trial { *trial = Trial::Failed(Failure::PlaybackFailed, detail) }
                cx.notify();
            }
            Event::Playing { at, on } => {
                if let Some((_, Trial::Ready { at: now, playing, .. })) = &mut self.trial { (*now, *playing) = (at, on) }
                cx.notify();
            }
            Event::Listening { id } | Event::Level { id, .. } | Event::Recorded { id, .. } | Event::Failed { id: Some(id), .. }
                if self.trial.as_ref().is_some_and(|(trial, _)| *trial == id) => self.try_out(event, cx),
            Event::Heard { id, sure, maybe } if current == Some(id) => {
                self.heard = Some((sure, maybe));
                cx.notify();
            }
            Event::Listening { id } if current == Some(id) => {
                if let Some(d) = self.dictation.as_mut().filter(|d| d.phase == Phase::Starting) { d.phase = Phase::Listening }
                cx.refresh_windows();
            }
            Event::Level { id, value } if current == Some(id) => {
                self.levels.update(cx, |l, cx| l.push(value, cx));
            }
            Event::Full { id } if current == Some(id) => {
                if let Some(d) = self.dictation.as_mut() { d.phase = Phase::Transcribing }
                cx.refresh_windows();
            }
            Event::Text { id, text } if current == Some(id) => self.write(&text, cx),
            Event::Failed { id: Some(id), why: Failure::NoSpeech, .. } if current == Some(id) => self.write("", cx),
            Event::Failed { id: Some(id), why, detail, kept } if current == Some(id) => {
                // Un modèle illisible se recharge depuis le début, sauf si le programme garde le son.
                if why == Failure::ModelFailed { if kept { self.memory = Memory::Empty } else { self.halt() } }
                self.fail(Notice::Failed(why, detail), kept, cx);
            }
            Event::Saved { id, .. } if current == Some(id) => self.attach(cx),
            Event::Fetching { id } if current == Some(id) => {
                if let Some(d) = &mut self.dictation { d.fetching = true }
                cx.refresh_windows();
            }
            Event::AppleLanguages { languages } => {
                self.apple = Some(languages);
                cx.notify();
            }
            Event::Devices { devices, access, cards } => {
                self.edit(|s| s.remember(&devices), cx);
                (self.microphones, self.access, self.cards) = (devices, Some(access), cards);
                cx.notify();
            }
            // Le reste appartient à une dictée jetée ou à un chargement que la prochaine dira.
            _ => {}
        }
    }

    /// Une nouvelle de l'essai du micro.
    fn try_out(&mut self, event: Event, cx: &mut Context<Self>) {
        let Some((_, trial)) = &mut self.trial else { return };
        match event {
            Event::Listening { .. } => *trial = Trial::Recording { since: cx.background_executor().now() },
            Event::Level { value, .. } => return self.levels.update(cx, |l, cx| l.push(value, cx)),
            Event::Recorded { seconds, .. } => *trial = Trial::Ready { seconds, at: 0., playing: false },
            Event::Failed { why, detail, .. } => *trial = Trial::Failed(why, detail),
            _ => {}
        }
        cx.notify();
    }

    fn write(&mut self, heard: &str, cx: &mut Context<Self>) {
        let Some(d) = self.dictation.as_ref().filter(|d| d.phase != Phase::Cleaning) else { return };
        let mut spoken = heard.to_owned();
        if self.settings.skip_hesitations { spoken = text::without_hesitations(&spoken) }
        let spoken = text::spell(&spoken, &d.terms);
        self.clean(spoken, cx);
    }

    /// Le texte rejoint le brouillon, et ce qui l'attendait repart.
    fn deliver(&mut self, spoken: String, cx: &mut Context<Self>) {
        let Some(d) = self.dictation.take() else { return };
        self.rest(Duration::ZERO, cx);
        // Envoyer sans rien d'écrit ni d'entendu : rien ne partira, et il faut dire pourquoi.
        let blank = |draft: &inser_agents::compose::drafts::Draft| draft.text.trim().is_empty() && draft.files.is_empty();
        if spoken.trim().is_empty() && (d.after.is_none() || blank(&DraftsStore::global(cx).read(cx).draft(&d.draft))) {
            self.tell(&d.draft, d.window, Notice::Failed(Failure::NoSpeech, String::new()), Some(QUIET), cx);
        }
        cx.refresh_windows();
        // Hors de cette mise à jour : le champ relit l'état de la dictée en se redessinant.
        cx.defer(move |cx| {
            let after = d.after.map(|after| ((after.same)(cx), after.then));
            let written = spoken.is_empty() || d.window.update(cx, |_, window, cx| (d.insert)(&spoken, window, cx)).unwrap_or(false);
            if !written && d.draft != TRIAL {
                DraftsStore::global(cx).update(cx, |store, cx| {
                    let mut draft = store.draft(&d.draft);
                    let end = draft.text.len();
                    draft.text.push_str(&text::spaced(&draft.text, end..end, &spoken));
                    store.set_draft(&d.draft, draft, cx);
                });
            }
            // Après la relecture du brouillon par le champ, s'il a été recréé.
            if let Some((same, then)) = after { cx.defer(move |cx| { let _ = d.window.update(cx, |_, window, cx| then(same, window, cx)); }) }
        });
    }

    /// `asked` : le brouillon d'où il est demandé, à prévenir ; rien depuis les réglages.
    pub fn download(&mut self, model: &'static Model, asked: Option<(String, AnyWindowHandle)>, cx: &mut Context<Self>) {
        if self.download.is_some() || self.store.installed(model).is_some() { return }
        let (store, cancel) = (self.store.clone(), Arc::new(AtomicBool::new(false)));
        let (tx, mut progress) = unbounded();
        let stop = cancel.clone();
        let work = cx.background_executor().spawn(async move {
            store.download(&SILENCE, &stop, |_| {})?;
            store.download(model, &stop, |p| { let _ = tx.unbounded_send(p); })
        });
        let task = cx.spawn(async move |this, cx| {
            let mut shown = None;
            while let Some(step) = progress.next().await {
                // Une mesure tous les 150 ms ; n'afficher que ce qui change.
                let step = match step { Progress::Received(n) => (n * 100 / model.size, n, false), Progress::Checking => (100, model.size, true) };
                if shown.replace((step.0, step.2)) == Some((step.0, step.2)) { continue }
                let _ = this.update(cx, |v, cx| {
                    if let Some(d) = v.download.as_mut() { (d.received, d.checking) = (step.1, step.2) }
                    cx.notify();
                    cx.refresh_windows();
                });
            }
            let done = work.await;
            let _ = this.update(cx, |v, cx| v.downloaded(done.map(|_| ()), cx));
        });
        (self.notice, self.refused) = (None, None);
        self.download = Some(Download { model, received: self.store.received(model), checking: false, cancel, asked, _task: task });
        cx.notify();
        cx.refresh_windows();
    }

    fn downloaded(&mut self, done: Result<(), Failed>, cx: &mut Context<Self>) {
        let Some(Download { model, asked, .. }) = self.download.take() else { return };
        self.refused = done.as_ref().err().filter(|why| **why != Failed::Cancelled).map(|why| (model.id.as_str(), why.clone()));
        // Le premier modèle pris sert aussitôt ; les suivants attendent d'être choisis.
        if done.is_ok() && !self.installed() { self.edit(|s| s.model = Some(model.id.clone()), cx) }
        self.present = present(&self.store);
        if let Some(setup) = &mut self.setup {
            // La fenêtre dit elle-même la suite ; lire les micros n'en ouvre aucun.
            setup.ready = done.is_ok() && self.store.installed(model).is_some();
            if setup.ready { self.read_microphones(cx) }
        } else if let Some((draft, window)) = asked {
            match done {
                Ok(()) => self.tell(&draft, window, Notice::Ready, Some(READY), cx),
                Err(Failed::Cancelled) => {}
                Err(why) => self.tell(&draft, window, Notice::Download(why), None, cx),
            }
        }
        cx.notify();
        cx.refresh_windows();
    }

    pub fn cancel_download(&mut self) {
        if let Some(d) = &self.download { d.cancel.store(true, Ordering::Relaxed) }
    }

    /// Un fichier qui ne s'efface pas reste montré comme installé.
    pub fn remove_model(&mut self, model: &'static Model, cx: &mut Context<Self>) {
        if self.model().id == model.id {
            self.abandon(cx);
            self.halt();
        }
        let _ = self.store.remove(model);
        self.present = present(&self.store);
        if self.present.is_empty() { let _ = self.store.remove(&SILENCE); }
        cx.notify();
    }
}

/// Le volume des dernières secondes. Une vue à part : elle change vingt fois par seconde, le
/// compositeur non.
#[derive(Default)]
pub struct Levels(VecDeque<f32>);

impl Levels {
    fn push(&mut self, value: f32, cx: &mut Context<Self>) {
        if self.0.len() == BARS { self.0.pop_front(); }
        self.0.push_back(value);
        cx.notify();
    }
}

impl Render for Levels {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let th = ThreadTheme::get(cx);
        let missing = BARS - self.0.len().min(BARS);
        div().flex().items_center().gap(px(2.0)).h(px(18.0))
            .children(std::iter::repeat_n(0., missing).chain(self.0.iter().copied()).map(move |level| {
                div().w(px(2.0)).h(px(2.0 + 16.0 * level)).rounded_full().bg(alpha(th.foreground, 0.35 + 0.55 * level))
            }))
    }
}

/// La dictée en cours de ce brouillon joint le son ; sinon, la prochaine le fera.
fn sounds(draft: &str, cx: &App) -> bool {
    let running = voice(cx).and_then(|v| v.read(cx).dictation.as_ref().filter(|d| d.draft == draft).map(|d| d.sound.is_some()));
    running.unwrap_or_else(|| takes_sound(draft, cx))
}

/// La même question, depuis la voix elle-même en cours de mise à jour.
fn takes_sound_now(voice: &Voice, draft: &str, cx: &App) -> bool {
    cx.try_global::<GlobalVoice>().is_some_and(|g| g.readers.borrow().get(draft).is_some_and(|(engine, model)| voice.hears(engine, model)))
}

/// Le nom du bouton et son aide, selon ce qu'il fait en ce moment.
fn button_text(phase: Phase, downloading: bool, sound: bool) -> (&'static str, SharedString) {
    let keys = inser_ui::keys::label("Ctrl+Shift+D");
    match phase {
        Phase::Idle if downloading && !sound => {
            let text = tr("Downloading the speech model…", "Téléchargement du modèle d'écoute…");
            (text, text.into())
        }
        // Le modèle écoute lui-même : le son est joint au message, rien n'est transcrit.
        Phase::Idle if sound => (tr("Record a message", "Enregistrer un message"), tr_format!("Record a message ({keys})\nThe model gets the sound itself.", "Enregistrer un message ({keys})\nLe modèle reçoit le son lui-même.").into()),
        Phase::Listening if sound => (tr("Stop recording", "Terminer l'enregistrement"), tr_format!("Stop recording ({keys})\nEsc discards it.", "Terminer l'enregistrement ({keys})\nÉchap le jette.").into()),
        Phase::Transcribing if sound => (tr("Attaching…", "Ajout du son…"), tr("Attaching the recording…", "Ajout de l'enregistrement…").into()),
        Phase::Idle => (tr("Dictate", "Dicter"), tr_format!("Dictate ({keys})", "Dicter ({keys})").into()),
        Phase::Listening => (tr("Stop dictation", "Terminer la dictée"), tr_format!(
            "Stop dictation ({keys})\nEsc discards the recording.",
            "Terminer la dictée ({keys})\nÉchap jette l'enregistrement."
        ).into()),
        Phase::Starting => {
            let text = tr("Starting dictation…", "Démarrage de la dictée…");
            (text, text.into())
        }
        Phase::Cleaning => (tr("Keep the text as heard", "Garder le texte tel quel"), tr("Cleaning up the text…\nClick to keep it as heard. Esc discards it.", "Nettoyage du texte…\nClique pour le garder tel quel. Échap l'abandonne.").into()),
        Phase::Transcribing => (tr("Transcribing…", "Transcription…"), tr("Transcribing…\nEsc discards it.", "Transcription…\nÉchap l'abandonne.").into()),
    }
}

/// Ce brouillon a son bouton à l'écran : inutile de rappeler sa dictée en haut de la fenêtre.
pub fn drawn(draft: &str, window: &Window, cx: &App) {
    if let Some(g) = cx.try_global::<GlobalVoice>() { g.drawn.borrow_mut().entry(window.window_handle().window_id()).or_default().insert(draft.to_owned()); }
}

/// Le micro, à gauche d'Envoyer, comme celui de T3 Code : il devient Stop pendant l'écoute, un
/// sablier pendant qu'elle démarre ou transcrit, sans jamais bouger ni changer de taille.
pub fn dictation_button(id: impl Into<ElementId>, draft: &str, th: &ThreadTheme, window: &Window, cx: &App) -> Option<Stateful<Div>> {
    let voice = voice(cx)?;
    let phase = phase(draft, cx)?;
    drawn(draft, window, cx);
    let elsewhere = phase == Phase::Idle && voice.read(cx).dictation.is_some();
    let draft = draft.to_owned();
    let sound = sounds(&draft, cx);
    let downloading = voice.read(cx).download.is_some() && !sound;
    let (label, help) = button_text(phase, downloading, sound);
    let listening = phase == Phase::Listening;
    let waiting = downloading || matches!(phase, Phase::Starting | Phase::Transcribing | Phase::Cleaning);
    let (hover, ring) = (alpha(th.foreground, 0.08), th.ring);
    let fg = if listening { th.destructive } else { th.foreground };
    Some(div()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .aria_description(help)
        .tab_index(0)
        .flex()
        .flex_none()
        .size(th.composer_action())
        .items_center()
        .justify_center()
        .rounded_full()
        .text_color(th.muted_fg)
        .cursor_pointer()
        .when(listening, |d| d.bg(hover).text_color(th.destructive))
        // Une autre consigne tient le micro.
        .when(elsewhere, |d| d.opacity(0.5))
        .hover(move |s| s.bg(hover).text_color(fg))
        .focus_visible(move |s| s.shadow(vec![inser_ui::primitives::focus_ring(ring)]))
        // Le champ garde le curseur : le texte arrive là où il est.
        .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
        .on_hover(move |over, _, cx| if *over { voice.update(cx, |v, cx| v.warm(cx)) })
        // Relue quand elle s'ouvre : l'état a pu changer depuis que le pointeur est là.
        .tooltip(move |w, cx| {
            let now = self::phase(&draft, cx).unwrap_or(Phase::Idle);
            let downloading = self::voice(cx).is_some_and(|v| v.read(cx).download.is_some());
            inser_ui::primitives::tooltip(button_text(now, downloading, sounds(&draft, cx)).1, w, cx)
        })
        .child(if waiting {
            inser_ui::primitives::spin(Icon::new(Lucide::LoaderCircle).with_size(th.rem(0.875)), Duration::from_secs(1)).into_any_element()
        } else if listening {
            Icon::default().data(super::composer::STOP_SQUARE.as_bytes()).with_size(px(12.0)).into_any_element()
        } else {
            Icon::new(Lucide::Mic).with_size(th.rem(1.0)).into_any_element()
        }))
}

pub fn failure_text(why: Failure) -> &'static str {
    match why {
        Failure::NotInser => tr("Microphone kept for Inser", "Micro réservé à Inser"),
        Failure::MicrophoneBlocked => tr("Microphone blocked", "Micro bloqué"),
        Failure::MicrophoneMissing => tr("No microphone found", "Aucun micro trouvé"),
        Failure::MicrophoneDisconnected => tr("Microphone disconnected", "Micro déconnecté"),
        Failure::MicrophoneFailed => tr("Microphone failed", "Le micro n'a pas démarré"),
        Failure::PlaybackFailed => tr("Couldn't play the recording", "L'enregistrement n'a pas pu être lu"),
        Failure::ModelFailed => tr("Speech model failed to load", "Modèle d'écoute illisible"),
        Failure::TranscriptionFailed => tr("Transcription failed", "La transcription a échoué"),
        Failure::NoSpeech => tr("No speech heard", "Rien entendu"),
        Failure::AppleUnavailable => tr("Apple Speech isn't available", "L'écoute d'Apple est indisponible"),
        Failure::LanguageUnsupported => tr("Language not supported", "Langue non prise en charge"),
        Failure::KeyMissing => tr("API key missing", "Clé d'API absente"),
        Failure::KeyRefused => tr("API key refused", "Clé d'API refusée"),
        Failure::Quota => tr("Usage limit reached", "Limite d'usage atteinte"),
        Failure::ModelUnavailable => tr("Model unavailable", "Modèle indisponible"),
        Failure::TooLong => tr("Recording too long", "Enregistrement trop long"),
        Failure::Network => tr("No answer from the service", "Le service ne répond pas"),
        Failure::ServiceFailed => tr("The service failed", "Le service a échoué"),
        Failure::DiskFailed => tr("Couldn't save the recording", "Enregistrement non écrit"),
        Failure::Cancelled => tr("Cancelled", "Annulé"),
    }
}

pub fn download_text(why: &Failed) -> &'static str {
    match why {
        Failed::Cancelled => tr("Download stopped", "Téléchargement arrêté"),
        Failed::Network(_) => tr("Download interrupted", "Téléchargement interrompu"),
        Failed::Altered => tr("Damaged file, removed", "Fichier abîmé, supprimé"),
        Failed::Disk(_) => tr("Couldn't save the model", "Modèle non enregistré"),
    }
}

/// Où macOS range l'autorisation du micro.
pub const MICROPHONE_PRIVACY: &str = "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone";

/// Le niveau sonore, centré au-dessus du champ, comme chez T3 Code. À poser dans un parent
/// `relative` de la largeur du champ, en haut de celui-ci.
pub fn dictation_level(draft: &str, gap: Pixels, th: &ThreadTheme, cx: &App) -> Option<AnyElement> {
    let voice = voice(cx)?;
    let v = voice.read(cx);
    let phase = v.dictation.as_ref().filter(|d| d.draft == draft)?.phase;
    if !matches!(phase, Phase::Listening | Phase::Transcribing | Phase::Cleaning) { return None }
    let cleaning = tr("Cleaning up the text…", "Nettoyage du texte…");
    let fetching = tr("Apple is downloading this language…", "Apple télécharge cette langue…");
    Some(div()
        .absolute().left_0().right_0().bottom(relative(1.0))
        .mb(gap).flex().justify_center()
        .child(div()
            .id("dictation-level")
            .flex().items_center().h(px(32.0)).px(px(12.0))
            .rounded_full().border_1().border_color(th.border).bg(th.popover).shadow_md()
            .map(|d| match phase {
                Phase::Cleaning => d.role(Role::Status).aria_label(cleaning).text_color(th.muted_fg).th_role(typography::BUTTON_SM, th).child(cleaning),
                Phase::Transcribing if v.fetching(draft) => d.role(Role::Status).aria_label(fetching).text_color(th.muted_fg).th_role(typography::BUTTON_SM, th).child(fetching),
                // Après Stop, les barres gardent leur forme, atténuées, jusqu'au texte.
                _ => d.child(div().when(phase == Phase::Transcribing, |d| d.opacity(0.6)).child(v.levels.clone())),
            })
            .test_support())
        .into_any_element())
}

/// Ce que la dictée a à dire, dans le champ, juste au-dessus du micro : un téléchargement, ou ce
/// qui ne va pas et comment le régler. Le bouton, lui, ne bouge pas. À poser dans la rangée du
/// micro, `relative` : plus haut, la zone du bas d'une session le rognerait.
pub fn dictation_notice(draft: &str, th: &ThreadTheme, window: &Window, cx: &App) -> Option<AnyElement> {
    let entity = voice(cx)?;
    let v = entity.read(cx);
    // Le téléchargement sert toutes les conversations : il se voit dans chacune.
    let notice = v.notice.as_ref().filter(|s| s.draft == draft).map(|s| &s.notice);
    if v.setup.is_some() || (v.download.is_none() && notice.is_none()) { return None }
    Some(div()
        .absolute().right_0().bottom(relative(1.0)).mb(px(6.0)).max_w(th.rem(22.0).min(px(352.0)))
        .child(notice_pill(notice, draft, window.window_handle(), th, &entity, cx))
        .into_any_element())
}

/// `None` : le téléchargement en cours.
fn notice_pill(notice: Option<&Notice>, draft: &str, window: AnyWindowHandle, th: &ThreadTheme, entity: &Entity<Voice>, cx: &App) -> AnyElement {
    let v = entity.read(cx);
    let draft = draft.to_owned();
    let action = |id: &'static str, label: &'static str| {
        let hover = alpha(th.foreground, 0.08);
        let ring = th.ring;
        div().id(id).role(Role::Button).aria_label(label).tab_index(0).flex_none()
            .px(px(8.0)).py(px(2.0)).rounded_full().border_1().border_color(th.border).cursor_pointer()
            .hover(move |s| s.bg(hover))
            .focus_visible(move |s| s.shadow(vec![inser_ui::primitives::focus_ring(ring)]))
            .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
            .child(label)
    };
    let close = |label: &'static str, on: OnClose| {
        let (hover, ring, entity) = (alpha(th.foreground, 0.08), th.ring, entity.clone());
        div().id("dictation-close").role(Role::Button).aria_label(label).tab_index(0).flex_none()
            .size(px(24.0)).flex().items_center().justify_center().rounded_full().text_color(th.muted_fg).cursor_pointer()
            .hover(move |s| s.bg(hover))
            .focus_visible(move |s| s.shadow(vec![inser_ui::primitives::focus_ring(ring)]))
            .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
            .tooltip(move |w, cx| inser_ui::primitives::tooltip(label, w, cx))
            .on_click(move |_, _, cx| entity.update(cx, |v, cx| on(v, cx)))
            .child(Icon::new(Lucide::X).with_size(px(13.0)))
    };
    let dismiss = || {
        let draft = draft.clone();
        close(tr("Dismiss", "Fermer"), Box::new(move |v, cx| { v.dismiss(&draft, cx); }))
    };
    // Une ligne courte ; tout ce qu'il y a à savoir est dans son aide.
    let words = |text: SharedString, help: SharedString| {
        let name = if help.is_empty() { text.clone() } else { help.clone() };
        div().id("dictation-words").role(Role::Label).aria_label(name.clone()).min_w_0().truncate()
            .when(!help.is_empty(), |d| d.tooltip(move |w, cx| inser_ui::primitives::tooltip(name.clone(), w, cx)))
            .child(text)
    };
    let pill = |error: bool| div()
        .id("dictation-notice").role(Role::Status)
        .occlude().max_w_full()
        .flex().items_center().gap(px(6.0)).h(px(32.0)).pl(px(4.0)).pr(px(12.0))
        .rounded_full().border_1().border_color(if error { alpha(th.destructive, 0.4) } else { th.border })
        .bg(th.popover).text_color(if error { th.destructive } else { th.muted_fg }).shadow_md()
        .th_role(typography::BUTTON_SM, th);

    let Some(notice) = notice.filter(|_| v.download.is_none()) else {
        let (percent, checking) = v.downloading().unwrap_or_default();
        let text: SharedString = if checking { tr("Checking the model…", "Vérification du modèle…").into() }
            else { tr_format!("Downloading model {percent}%", "Téléchargement du modèle {percent} %").into() };
        return pill(false)
            .child(close(tr("Cancel download", "Annuler le téléchargement"), Box::new(|v, _| v.cancel_download())))
            .child(inser_ui::primitives::spin(Icon::new(Lucide::LoaderCircle).with_size(px(13.0)), Duration::from_secs(1)))
            .child(words(text, "".into()))
            .test_support().into_any_element();
    };
    let fetch = |label: &'static str| {
        let (entity, asked) = (entity.clone(), (draft.clone(), window));
        action("dictation-download", label).text_color(th.foreground)
            .on_click(move |_, _, cx| entity.update(cx, |v, cx| v.download(v.model(), Some(asked.clone()), cx))).test_support()
    };
    let kept = v.waits();
    let again = || {
        let (entity, draft) = (entity.clone(), draft.clone());
        action("dictation-again", tr("Try again", "Réessayer")).text_color(th.foreground).on_click(move |_, _, cx| entity.update(cx, |v, cx| {
            // Le champ a pu être recréé : le texte rejoint le brouillon, qu'il soit à l'écran ou non.
            if let Some(insert) = v.notice.as_ref().filter(|s| s.draft == draft).and_then(|s| s.again.clone()) { v.retry(window, insert, cx) }
        })).test_support()
    };
    let settings = || action("dictation-settings", tr("Settings", "Réglages")).text_color(th.foreground).on_click(|_, _, cx| {
        crate::main_command(None, cx, |s, cx| s.open_settings(Some(SettingsPage::Named(NamedPage::Voice)), cx));
    });
    match notice {
        Notice::Ready => pill(false).child(dismiss()).child(words(tr("Dictation is ready", "La dictée est prête").into(), tr("Press the microphone, then talk.", "Clique sur le micro, puis parle.").into())),
        Notice::Busy => pill(false).child(dismiss()).child(words(tr("Another draft is being dictated", "Une autre consigne est en cours de dictée").into(), "".into())),
        Notice::Failed(Failure::NoSpeech, _) => pill(false).pl(px(12.0)).child(words(failure_text(Failure::NoSpeech).into(), "".into())),
        Notice::NotJoined(why) => pill(true).pr(px(4.0)).child(dismiss()).child(words(tr("Recording not attached", "Son non joint").into(), tr_format!(
            "{why}\nYour recording is kept: make room, then try again.", "{why}\nTon enregistrement est gardé : fais de la place, puis réessaie.").into())).child(again()),
        Notice::Failed(why, detail) => pill(true).pr(px(4.0)).child(dismiss())
            .child(words(failure_text(*why).into(), ears::failure_help(*why, detail, v.settings.transcriber, kept)))
            .when(kept, |d| d.when(ears::needs_settings(*why), |d| d.child(settings())).child(again()))
            .when(*why == Failure::MicrophoneBlocked, |d| d.child(action("dictation-privacy", tr("Allow", "Autoriser")).text_color(th.foreground).on_click(|_, _, cx| cx.open_url(MICROPHONE_PRIVACY)).test_support()))
            .when(*why != Failure::MicrophoneBlocked && !kept, |d| d.child(settings())),
        Notice::Broken(detail) => pill(true).child(dismiss()).child(words(
            tr("Dictation stopped", "La dictée s'est arrêtée").into(),
            said(tr("Press the microphone to try again.", "Clique sur le micro pour réessayer."), detail),
        )),
        Notice::Download(why) => {
            let detail = match why { Failed::Network(d) | Failed::Disk(d) => d.as_str(), _ => "" };
            pill(true).pr(px(4.0)).child(dismiss()).child(words(download_text(why).into(), said(download_text(why), detail))).child(fetch(tr("Try again", "Réessayer")))
        }
    }.test_support().into_any_element()
}

/// À appeler au début du dessin d'une fenêtre qui porte des champs de consigne.
pub fn begin_image(window: &Window, cx: &App) {
    if let Some(g) = cx.try_global::<GlobalVoice>() { g.drawn.borrow_mut().remove(&window.window_handle().window_id()); }
}

/// La fenêtre de première dictée ; et en haut de la fenêtre, quand la conversation dictée n'est plus à l'écran : le niveau sonore, qui
/// y ramène, et Stop. Comme chez T3 Code, le micro n'est jamais ouvert sans se voir.
pub struct DictationIndicator {
    /// La fenêtre principale reprend les dictées d'une fenêtre fermée.
    main: bool,
    /// Le brouillon absent de la dernière image.
    away: Option<String>,
    setup: Option<setup::SetupDialog>,
}

impl DictationIndicator {
    pub fn new(main: bool) -> Self { Self { main, away: None, setup: None } }

    fn check(&mut self, draft: String, window: &Window, cx: &mut Context<Self>) {
        let here = window.window_handle().window_id();
        let open: HashSet<WindowId> = cx.windows().iter().map(|w| w.window_id()).chain([here]).collect();
        let drawn = cx.try_global::<GlobalVoice>().is_some_and(|g| g.drawn.borrow().iter().any(|(w, d)| open.contains(w) && d.contains(&draft)));
        let away = (!drawn).then_some(draft);
        if self.away != away {
            self.away = away;
            cx.notify();
        }
    }
}

/// Ramène à la conversation d'un brouillon.
fn show_draft(draft: &str, cx: &mut App) {
    AgentsStore::global(cx).update(cx, |s, cx| match DraftSlot::ALL.into_iter().find(|slot| slot.key() == draft) {
        Some(slot) => {
            let project = s.draft_project(slot).cloned();
            s.open_draft(slot, project, cx);
        }
        None => s.open_session(draft, false, cx),
    });
}

impl Render for DictationIndicator {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let nothing = || div().into_any_element();
        let Some(entity) = voice(cx) else { return nothing() };
        // La fenêtre principale reprend aussi les demandes d'une fenêtre fermée.
        let mine = |from: AnyWindowHandle, window: &Window, cx: &App| from == window.window_handle() || (self.main && !cx.windows().contains(&from));
        if entity.read(cx).setup.as_ref().map(|s| s.window).is_some_and(|from| mine(from, window, cx)) {
            return self.setup.get_or_insert_with(|| setup::SetupDialog::new(entity, window, cx)).draw(window, cx);
        }
        if let Some(mut setup) = self.setup.take() { setup.closed(window, cx) }
        let v = entity.read(cx);
        let live = v.dictation.as_ref().map(|d| (d.draft.clone(), d.window, d.phase));
        let failed = v.notice.as_ref().filter(|s| matches!(s.notice, Notice::Failed(..) | Notice::NotJoined(_) | Notice::Broken(_)));
        let spoken = super::reading::owner(cx).filter(|_| live.is_none() && failed.is_none());
        let Some((draft, from)) = live.as_ref().map(|(d, w, _)| (d.clone(), *w)).or_else(|| failed.map(|s| (s.draft.clone(), s.window))).or_else(|| spoken.clone()) else {
            self.away = None;
            return nothing();
        };
        // Les champs de cette image ne sont pas encore dessinés : vérifier juste après elle, sans en
        // attendre une autre, qui ne vient pas quand rien ne bouge.
        let (this, checked) = (cx.weak_entity(), draft.clone());
        window.defer(cx, move |w, cx| { let _ = this.update(cx, |i, cx| i.check(checked, w, cx)); });
        let mine = mine(from, window, cx);
        if !mine || self.away.as_ref() != Some(&draft) { return nothing() }

        let th = ThreadTheme::get(cx);
        let title: SharedString = match DraftSlot::ALL.into_iter().find(|slot| slot.key() == draft) {
            Some(_) => tr("New session", "Nouvelle session").into(),
            None => AgentsStore::try_global(cx).map_or_else(|| draft.clone(), |s| s.read(cx).title_of(&draft)).into(),
        };
        let (hover, ring) = (alpha(th.foreground, 0.08), th.ring);
        let button = |id: &'static str, label: SharedString| div().id(id).role(Role::Button).aria_label(label.clone()).tab_index(0)
            .flex().items_center().justify_center().h(px(26.0)).rounded_full().cursor_pointer()
            .hover(move |s| s.bg(hover))
            .focus_visible(move |s| s.shadow(vec![inser_ui::primitives::focus_ring(ring)]))
            .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
            .tooltip(move |w, cx| inser_ui::primitives::tooltip(label.clone(), w, cx));
        let back = {
            let draft = draft.clone();
            let label = if spoken.is_some() { tr_format!("Reading “{title}”. Click to go back.", "Lecture de « {title} ». Clique pour y revenir.") }
                else { tr_format!("Dictating in “{title}”. Click to go back.", "Dictée dans « {title} ». Clique pour y revenir.") };
            button("dictation-back", label.into())
                .px(px(10.0)).on_click(move |_, _, cx| show_draft(&draft, cx))
        };
        let face = div().id("dictation-away").role(Role::Status).occlude()
            .flex().items_center().gap(px(2.0)).p(px(2.0)).max_w(relative(0.9))
            .rounded_full().border_1().border_color(th.border).bg(th.popover).text_color(th.muted_fg).shadow_md()
            .th_role(typography::BUTTON_SM, &th);
        let face = match live {
            // Ce qui se lit d'une autre conversation : son nom, et la même barre qu'au-dessus de sa consigne.
            None if spoken.is_some() => face.rounded(px(12.0)).p(px(3.0))
                .child(back.max_w(px(220.0)).child(div().min_w_0().truncate().child(title.clone())).test_support())
                .children(super::reading::reading_bar(&draft, false, &th, cx)),
            Some((_, _, phase)) => face
                .child(back.child(entity.read(cx).levels.clone()).test_support())
                .child(if phase == Phase::Listening {
                    let entity = entity.clone();
                    button("dictation-away-stop", tr("Stop dictation", "Terminer la dictée").into()).w(px(26.0)).text_color(th.destructive)
                        .on_click(move |_, _, cx| entity.update(cx, |v, cx| v.finish(cx)))
                        .child(Icon::default().data(super::composer::STOP_SQUARE.as_bytes()).with_size(px(12.0)))
                        .test_support().into_any_element()
                } else {
                    div().size(px(26.0)).flex().items_center().justify_center()
                        .child(inser_ui::primitives::spin(Icon::new(Lucide::LoaderCircle).with_size(px(13.0)), Duration::from_secs(1)))
                        .into_any_element()
                }),
            None => {
                let notice = entity.read(cx).notice.as_ref().map(|s| &s.notice);
                face.child(back.max_w(px(220.0)).child(div().min_w_0().truncate().child(title.clone())).test_support())
                    .child(notice_pill(notice, &draft, from, &th, &entity, cx))
            }
        };
        // Sous l'en-tête des volets, dont elle cacherait le titre.
        div().absolute().top(px(52.0)).left_0().right_0().flex().justify_center().child(face.test_support()).into_any_element()
    }
}

fn said(what: &str, detail: &str) -> SharedString {
    if detail.is_empty() { what.to_owned().into() } else { format!("{what} ({detail})").into() }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::cell::{Cell, RefCell};

    use futures::channel::mpsc::UnboundedSender;
    use gpui_kit::TestAppContext;
    use gpui_kit::test::TestWindowExt as _;

    use super::*;

    #[derive(Default)]
    pub(crate) struct Fake {
        pub orders: RefCell<Vec<Command>>,
        pub stops: Cell<u32>,
        pub absent: Cell<bool>,
    }
    impl Listener for Fake {
        fn send(&self, command: &Command) -> Result<(), String> {
            if self.absent.get() { return Err("absent".into()) }
            self.orders.borrow_mut().push(command.clone());
            Ok(())
        }
        fn stop(&self) { self.stops.set(self.stops.get() + 1) }
    }

    pub(crate) struct Lab { pub fake: Rc<Fake>, news: UnboundedSender<News>, dir: tempfile::TempDir }

    impl Lab {
        /// `ready` : les modèles sont là, en fichiers creux de la bonne taille.
        pub(crate) fn new(ready: bool, cx: &mut App) -> Self {
            let (dir, fake, (news, rx)) = (tempfile::tempdir().unwrap(), Rc::new(Fake::default()), unbounded());
            for model in [catalog::model(catalog::DEFAULT).unwrap(), &SILENCE].iter().filter(|_| ready) {
                std::fs::File::create(dir.path().join(&model.filename)).unwrap().set_len(model.size).unwrap();
            }
            init(fake.clone(), rx, Store::new(dir.path()), Some(dir.path().join("voice.json")), cx);
            Self { fake, news, dir }
        }
        /// Le dossier où la dictée garde ses réglages et ses modèles.
        pub(crate) fn home(&self) -> &std::path::Path { self.dir.path() }
        pub(crate) fn hears(&self, news: News, cx: &mut TestAppContext) {
            self.news.unbounded_send(news).unwrap();
            cx.run_until_parked();
        }
        /// La dictée lancée en dernier.
        pub(crate) fn id(&self) -> u64 {
            self.fake.orders.borrow().iter().rev().find_map(|o| match o { Command::Start { id, .. } => Some(*id), _ => None }).unwrap()
        }
        pub(crate) fn last(&self) -> Command { self.fake.orders.borrow().last().cloned().unwrap() }
        pub(crate) fn listens(&self, cx: &mut TestAppContext) { self.hears(News::Said(Event::Listening { id: self.id() }), cx) }
        pub(crate) fn writes(&self, text: &str, cx: &mut TestAppContext) { self.hears(News::Said(Event::Text { id: self.id(), text: text.into() }), cx) }
    }

    struct Desk { lab: Lab, window: AnyWindowHandle, written: Rc<RefCell<String>>, open: Rc<Cell<bool>> }

    fn desk(ready: bool, cx: &mut TestAppContext) -> Desk {
        cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            let lab = Lab::new(ready, cx);
            let (window, _) = gpui_kit::open_window(Default::default(), cx, |_, cx| cx.new(|_| gpui_kit::Empty)).unwrap();
            Desk { lab, window, written: Default::default(), open: Rc::new(Cell::new(true)) }
        })
    }

    impl Desk {
        fn press(&self, cx: &mut TestAppContext) { self.press_from("essai", cx) }
        fn press_from(&self, draft: &str, cx: &mut TestAppContext) {
            let (written, open) = (self.written.clone(), self.open.clone());
            cx.update_window(self.window, |_, window, cx| toggle(draft, move |spoken, _, _| {
                if open.get() { written.borrow_mut().push_str(spoken) }
                open.get()
            }, window, cx)).unwrap();
            cx.run_until_parked();
        }
        fn phase(&self, cx: &TestAppContext) -> Phase { cx.read(|cx| phase("essai", cx)).unwrap() }
        fn notice(&self, cx: &TestAppContext) -> Option<Notice> {
            cx.read(|cx| voice(cx).unwrap().read(cx).notice.as_ref().map(|s| s.notice.clone()))
        }
    }

    #[gpui_kit::test]
    fn dev_ins_309_la_voix_devient_le_texte_attendu(cx: &mut TestAppContext) {
        let d = desk(true, cx);
        cx.update(|cx| voice(cx).unwrap().update(cx, |v, cx| v.edit(|s| {
            s.terms = vec![text::parse_term("API REST = appli rest").unwrap()];
            s.language = Some("fr".into());
        }, cx)));
        d.press(cx);
        assert_eq!(d.phase(cx), Phase::Starting);
        assert!(matches!(&d.lab.fake.orders.borrow()[..], [
            Command::Load { silence: Some(_), .. },
            Command::Start { microphones, speech, .. },
        ] if microphones[..] == [""] && *speech == Speech { language: Some("fr".into()), vocabulary: vec!["API REST".into()], translate: false, live: true, skip_silence: true }));
        d.lab.listens(cx);
        d.lab.hears(News::Said(Event::Level { id: d.lab.id(), value: 0.5 }), cx);
        assert_eq!(cx.read(|cx| voice(cx).unwrap().read(cx).levels.read(cx).0.len()), 1);
        assert_eq!(d.phase(cx), Phase::Listening);
        d.press(cx);
        assert_eq!((d.phase(cx), d.lab.last()), (Phase::Transcribing, Command::Stop { id: d.lab.id() }));
        d.press(cx);
        assert_eq!(d.lab.last(), Command::Stop { id: d.lab.id() }, "un clic de plus ne relance rien");
        d.lab.writes("Euh, rédige une appli Rest.", cx);
        assert_eq!((d.written.borrow().as_str(), d.phase(cx)), ("Rédige une API REST.", Phase::Idle));
    }

    #[gpui_kit::test]
    fn dev_ins_309_echap_jette_et_le_texte_tardif_est_ignore(cx: &mut TestAppContext) {
        let d = desk(true, cx);
        d.press(cx);
        d.lab.listens(cx);
        assert!(cx.update(|cx| escape("essai", cx)));
        assert_eq!((d.phase(cx), d.lab.last()), (Phase::Idle, Command::Cancel { id: d.lab.id() }));
        d.lab.writes("trop tard", cx);
        assert!(d.written.borrow().is_empty());
        assert!(!cx.update(|cx| escape("essai", cx)), "Échap reprend son sens habituel");
    }

    /// Une fenêtre qui porte ce que chaque fenêtre d'Inser porte : la pastille et la première dictée.
    struct Stage { indicator: Entity<DictationIndicator>, field: gpui_kit::FocusHandle }
    impl Render for Stage {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().relative().child(div().id("champ").size(px(20.)).track_focus(&self.field)).child(self.indicator.clone())
        }
    }

    #[gpui_kit::test]
    fn dev_ins_309_la_premiere_dictee_prend_un_modele_puis_un_micro(cx: &mut TestAppContext) {
        let mut d = desk(false, cx);
        let (window, stage) = cx.update(|cx| gpui_kit::open_window(Default::default(), cx, |w, cx| cx.new(|cx| {
            let field = cx.focus_handle();
            w.focus(&field, cx);
            Stage { indicator: cx.new(|_| DictationIndicator::new(false)), field }
        })).unwrap());
        d.window = window;
        let v = cx.read(|cx| voice(cx).unwrap());
        let draw = |cx: &mut TestAppContext| for _ in 0..2 {
            cx.run_until_parked();
            cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
        };
        let shows = |id: &'static str, cx: &mut TestAppContext| { draw(cx); cx.update_window(window, |_, w, _| w.try_find(id).is_some()).unwrap() };
        let click = |id: &'static str, cx: &mut TestAppContext| { draw(cx); cx.update_window(window, |_, w, cx| w.click(id, cx)).unwrap(); draw(cx) };
        d.press(cx);
        assert_eq!((d.phase(cx), d.notice(cx)), (Phase::Idle, None));
        assert!(shows("dictation-setup-download", cx) && d.lab.fake.orders.borrow().is_empty(), "aucun programme lancé pour rien");
        // Échap ferme, et le champ retrouve le clavier.
        cx.update_window(window, |_, w, cx| w.press("escape", cx)).unwrap();
        assert!(!shows("dictation-setup-card", cx));
        assert!(cx.update_window(window, |_, w, cx| stage.read(cx).field.is_focused(w)).unwrap());
        // Un échec se dit et se reprend ; fermée, la fenêtre laisse le téléchargement finir.
        let usual = catalog::model(catalog::DEFAULT).unwrap();
        let fetch = |cx: &mut TestAppContext| v.update(cx, |v, cx| {
            let asked = v.setup.as_ref().map(|s| (s.draft.clone(), s.window));
            v.download = Some(Download { model: usual, received: usual.size / 2, checking: false, cancel: Default::default(), asked, _task: Task::ready(()) });
            cx.notify();
        });
        d.press(cx);
        fetch(cx);
        assert!(shows("dictation-setup-progress", cx) && shows("dictation-setup-cancel", cx));
        v.update(cx, |v, cx| v.downloaded(Err(Failed::Network("coupé".into())), cx));
        assert!(shows("dictation-setup-error", cx));
        fetch(cx);
        draw(cx);
        cx.update_window(window, |_, w, cx| w.press("escape", cx)).unwrap();
        assert!(!shows("dictation-setup-card", cx));
        assert!(cx.read(|cx| v.read(cx).downloading().is_some()));
        // Le micro de la consigne la rouvre là où elle en est.
        d.press(cx);
        assert!(shows("dictation-setup-progress", cx));
        for model in [usual, &SILENCE] { std::fs::File::create(d.lab.dir.path().join(&model.filename)).unwrap().set_len(model.size).unwrap() }
        v.update(cx, |v, cx| v.downloaded(Ok(()), cx));
        assert_eq!((d.lab.last(), d.notice(cx)), (Command::Devices, None));
        let usb = Microphone { id: "usb".into(), name: "USB".into(), default: false };
        d.lab.hears(News::Said(Event::Devices { devices: vec![usb], access: Access::Unknown, cards: vec![] }), cx);
        assert!(shows("dictation-setup-access", cx) && shows("dictation-setup-start", cx));
        assert!(!matches!(d.lab.last(), Command::Start { .. }), "le micro attend un clic");
        edit(cx, |s| s.prefer_microphone("usb"));
        click("dictation-setup-start", cx);
        assert!(!shows("dictation-setup-card", cx));
        assert!(matches!(d.lab.last(), Command::Start { microphones, .. } if microphones[0] == "usb"));
        d.lab.listens(cx);
        d.press(cx);
        d.lab.writes("Corrige le bug.", cx);
        assert_eq!(d.written.borrow().as_str(), "Corrige le bug.");
    }

    #[gpui_kit::test]
    fn dev_ins_309_chaque_panne_se_dit_et_laisse_recommencer(cx: &mut TestAppContext) {
        let d = desk(true, cx);
        for why in [Failure::NotInser, Failure::MicrophoneBlocked, Failure::MicrophoneDisconnected, Failure::ModelFailed] {
            d.press(cx);
            d.lab.hears(News::Said(Event::Failed { id: Some(d.lab.id()), why, detail: String::new(), kept: false }), cx);
            assert_eq!((d.phase(cx), d.notice(cx)), (Phase::Idle, Some(Notice::Failed(why, String::new()))));
        }
        d.press(cx);
        assert_eq!(d.notice(cx), None, "un nouvel essai efface l'avis");
        d.lab.hears(News::Gone, cx);
        assert_eq!((d.phase(cx), d.notice(cx)), (Phase::Idle, Some(Notice::Broken(String::new()))));
        d.lab.fake.absent.set(true);
        d.press(cx);
        assert_eq!(d.notice(cx), Some(Notice::Broken("absent".into())));
        d.lab.fake.absent.set(false);
        // Un silence n'est pas une panne : l'avis part seul.
        d.press(cx);
        d.lab.hears(News::Said(Event::Failed { id: Some(d.lab.id()), why: Failure::NoSpeech, detail: String::new(), kept: false }), cx);
        assert_eq!(d.notice(cx), Some(Notice::Failed(Failure::NoSpeech, String::new())));
        cx.executor().advance_clock(QUIET);
        cx.run_until_parked();
        assert_eq!(d.notice(cx), None);
    }

    #[gpui_kit::test]
    fn dev_ins_309_envoyer_attend_la_derniere_phrase(cx: &mut TestAppContext) {
        let d = desk(true, cx);
        let sent = Rc::new(RefCell::new(Vec::new()));
        let send = |cx: &mut TestAppContext| {
            let (sent, written) = (sent.clone(), d.written.clone());
            cx.update(|cx| finish_then("essai", cx, |_| true, move |_, _, _| sent.borrow_mut().push(written.borrow().clone())))
        };
        assert!(!send(cx), "rien à attendre");
        d.press(cx);
        d.lab.listens(cx);
        assert!(send(cx));
        assert!(sent.borrow().is_empty());
        d.lab.writes("Corrige le bug.", cx);
        assert_eq!(*sent.borrow(), ["Corrige le bug."]);
        // Rien entendu : la consigne déjà écrite part quand même. Une panne, elle, la retient.
        for (why, count) in [(Failure::NoSpeech, 2), (Failure::TranscriptionFailed, 2)] {
            d.press(cx);
            d.lab.listens(cx);
            assert!(send(cx));
            d.lab.hears(News::Said(Event::Failed { id: Some(d.lab.id()), why, detail: String::new(), kept: false }), cx);
            assert_eq!(sent.borrow().len(), count, "{why:?}");
        }
    }

    #[gpui_kit::test]
    fn dev_ins_309_ce_qui_part_est_verifie_avant_d_ecrire(cx: &mut TestAppContext) {
        let d = desk(true, cx);
        let awaited = |cx: &TestAppContext| cx.read(|cx| (awaited("essai", false, cx), super::awaited("autre", false, cx)));
        for still in [true, false] {
            d.written.borrow_mut().clear();
            d.press(cx);
            assert_eq!(awaited(cx), (false, false), "le micro n'écoute pas encore");
            d.lab.listens(cx);
            let (before, after) = (d.written.clone(), d.written.clone());
            let told = Rc::new(RefCell::new(None));
            let tells = told.clone();
            assert_eq!(awaited(cx), (true, false));
            assert!(cx.update(|cx| finish_then("essai", cx, move |_| { assert!(before.borrow().is_empty(), "relu avant le texte dicté"); still }, move |same, _, _| *tells.borrow_mut() = Some((same, after.borrow().clone())))));
            assert_eq!((awaited(cx), told.borrow().is_none()), ((true, false), true));
            d.lab.writes("Corrige le bug.", cx);
            assert_eq!((told.borrow().clone(), awaited(cx)), (Some((still, "Corrige le bug.".to_owned())), (false, false)), "le texte s'écrit dans les deux cas");
        }
    }

    #[gpui_kit::test]
    fn dev_ins_309_un_champ_ferme_garde_son_texte_et_une_seule_dictee_tourne(cx: &mut TestAppContext) {
        let d = desk(true, cx);
        d.press(cx);
        d.lab.listens(cx);
        d.press_from("autre", cx);
        assert_eq!((d.notice(cx), d.phase(cx)), (Some(Notice::Busy), Phase::Listening));
        d.open.set(false);
        d.press(cx);
        d.lab.writes("Corrige le bug.", cx);
        assert_eq!(cx.update(|cx| DraftsStore::global(cx).read(cx).draft("essai").text), "Corrige le bug.");
    }

    #[gpui_kit::test]
    fn dev_ins_309_les_reglages_restent_et_la_memoire_est_rendue(cx: &mut TestAppContext) {
        let d = desk(true, cx);
        let chosen = Chosen { id: "uid".into(), name: "Casque".into() };
        cx.update(|cx| voice(cx).unwrap().update(cx, |v, cx| v.edit(|s| s.microphones = vec![chosen.clone()], cx)));
        let saved: VoiceSettings = serde_json::from_slice(&std::fs::read(d.lab.dir.path().join("voice.json")).unwrap()).unwrap();
        assert_eq!(saved, VoiceSettings { microphones: vec![chosen], ..Default::default() });
        assert_eq!(serde_json::from_str::<VoiceSettings>("{}").unwrap(), VoiceSettings::default());
        d.press(cx);
        assert!(matches!(d.lab.last(), Command::Start { microphones, .. } if microphones[..] == ["uid", ""]));
        d.lab.listens(cx);
        d.press(cx);
        d.lab.writes("Bonjour.", cx);
        cx.executor().advance_clock(Unload::default().after().unwrap() - Duration::from_secs(1));
        cx.run_until_parked();
        assert_eq!(d.lab.fake.stops.get(), 0);
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        assert_eq!(d.lab.fake.stops.get(), 1);
    }

    /// Un modèle nettoie le texte ; en échec ou d'un clic, le texte entendu arrive tel quel.
    #[gpui_kit::test]
    fn dev_ins_309_le_texte_se_nettoie_ou_arrive_tel_quel(cx: &mut TestAppContext) {
        use inser_agents::harness::mock::{MockHarness, MockOptions};
        use inser_agents::harness::set_harness_client;
        use inser_agents::store::HarnessLink;

        let d = desk(true, cx);
        let mock = MockHarness::new(MockOptions { instant: true, fixtures: false, ..MockOptions::default() });
        let store = cx.update(|cx| {
            set_harness_client(cx, Some(inser_agents::harness::HarnessClient::new(mock.clone())));
            let engine = |id: &str| serde_json::from_value(serde_json::json!({ "id": id, "name": id, "provider": id, "providerName": id, "enabled": true, "accounts": true, "logo": id, "isolation": "native" })).unwrap();
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                (s.connected, s.link, s.rpc_protocol) = (true, HarnessLink::Ready, Some(4));
                s.harness_methods = Some(["harness_rewrite_text".to_owned()].into());
                s.session_protocols.rewrite_text_protocol = Some(1);
                s.engines = vec![engine("codex"), engine("claude")];
                s
            });
            AgentsStore::set_global(cx, store.clone());
            store
        });
        edit(cx, |s| {
            s.clean_up.on = true;
            s.terms = vec![text::parse_term("Zed = zède").unwrap()];
        });
        let says = |cx: &mut TestAppContext, heard: &str| {
            d.written.borrow_mut().clear();
            d.press(cx);
            d.lab.listens(cx);
            d.press(cx);
            d.lab.writes(heard, cx);
        };
        let answers = |reply: Result<&'static str, &'static str>| {
            mock.set_override("harness_rewrite_text", Some(std::sync::Arc::new(move |_, _| Box::pin(futures::future::ready(reply.map(|t| serde_json::json!({ "text": t })).map_err(str::to_owned))))));
        };
        answers(Ok("Ouvre zède.\n"));
        says(cx, "euh ouvre euh zède");
        assert_eq!((d.written.borrow().as_str(), d.phase(cx)), ("Ouvre Zed.", Phase::Idle));
        let sent = mock.calls_to("harness_rewrite_text");
        assert_eq!((sent[0]["engine"].as_str(), sent[0]["model"].as_str()), (Some("claude"), None));
        assert!(sent[0]["text"].as_str().unwrap().contains("Zed") && sent[0]["instructions"].as_str().unwrap().starts_with("Clean this"));
        answers(Err("plus de quota"));
        says(cx, "ouvre zède");
        assert_eq!((d.written.borrow().as_str(), d.phase(cx)), ("ouvre Zed", Phase::Idle), "un refus ne perd rien");
        // Un clic n'attend plus ; envoyer attend le texte, dans l'ordre.
        store.update(cx, |s, _| s.session_protocols.rewrite_text_protocol = None);
        says(cx, "sans réponse");
        assert_eq!(d.written.borrow().as_str(), "sans réponse", "un moteur qui ne sait pas le faire rend le texte");
        cx.update(|cx| voice(cx).unwrap().update(cx, |v, cx| {
            v.start(d.window, "essai".into(), { let w = d.written.clone(); Rc::new(move |t: &str, _: &mut Window, _: &mut App| { w.borrow_mut().push_str(t); true }) }, cx);
            v.dictation.as_mut().unwrap().phase = Phase::Cleaning;
            v.cleaning = Some(cleaning::Cleaning { raw: " tel quel".into(), _task: Task::ready(()) });
        }));
        d.lab.hears(News::Gone, cx);
        assert_eq!(d.phase(cx), Phase::Cleaning, "le programme d'écoute ne sert plus");
        d.press(cx);
        assert_eq!((d.written.borrow().as_str(), d.phase(cx)), ("sans réponse tel quel", Phase::Idle));
    }

    fn edit(cx: &mut TestAppContext, f: impl FnOnce(&mut VoiceSettings)) { cx.update(|cx| voice(cx).unwrap().update(cx, |v, cx| v.edit(f, cx))) }

    impl Desk {
        fn keys(&self, down: bool, cx: &mut TestAppContext) {
            let modifiers = if down { gpui_kit::Modifiers { shift: true, platform: true, ..Default::default() } } else { Default::default() };
            let mut cx = gpui_kit::VisualTestContext::from_window(self.window, cx);
            cx.update(|w, _| w.activate_window());
            cx.simulate_modifiers_change(modifiers);
        }
        fn shortcut(&self, cx: &mut TestAppContext) {
            let written = self.written.clone();
            cx.update_window(self.window, |_, window, cx| press("essai", move |spoken, _, _| { written.borrow_mut().push_str(spoken); true }, window, cx)).unwrap();
        }
        fn wait(&self, ms: u64, cx: &mut TestAppContext) {
            cx.executor().advance_clock(Duration::from_millis(ms));
            cx.run_until_parked();
        }
    }

    #[gpui_kit::test]
    fn dev_ins_309_le_raccourci_se_maintient_ou_s_appuie(cx: &mut TestAppContext) {
        let d = desk(true, cx);
        // (mode, durée de l'appui en ms, la dictée s'arrête en relâchant)
        for (mode, held, ends) in [
            (ShortcutMode::Auto, 100, false), (ShortcutMode::Auto, 900, true),
            (ShortcutMode::Hold, 100, true), (ShortcutMode::Hold, 900, true),
            (ShortcutMode::Toggle, 900, false),
        ] {
            edit(cx, |s| s.shortcut = mode);
            d.keys(true, cx);
            d.shortcut(cx);
            d.lab.listens(cx);
            d.wait(held, cx);
            assert_eq!(d.phase(cx), Phase::Listening, "{mode:?} : écoute tant que la touche est tenue");
            d.keys(false, cx);
            d.wait(60, cx);
            assert_eq!(d.phase(cx), if ends { Phase::Transcribing } else { Phase::Listening }, "{mode:?} {held} ms");
            if !ends {
                d.keys(true, cx);
                d.shortcut(cx);
                assert_eq!(d.phase(cx), Phase::Transcribing, "un second appui termine");
                d.keys(false, cx);
            }
            d.lab.writes("Oui.", cx);
            d.wait(60, cx);
            assert_eq!(d.phase(cx), Phase::Idle);
        }
        // Relâchée avant que le micro n'écoute : rien n'a été dit.
        edit(cx, |s| s.shortcut = ShortcutMode::Hold);
        d.keys(true, cx);
        d.shortcut(cx);
        d.keys(false, cx);
        d.wait(60, cx);
        assert_eq!((d.phase(cx), d.lab.last()), (Phase::Idle, Command::Cancel { id: d.lab.id() }));
    }

    /// Un service en ligne : sans clé le micro reste fermé, et un refus ne perd pas ce qui a été dit.
    #[gpui_kit::test]
    fn dev_ins_309_un_service_recoit_la_voix_et_un_refus_la_garde(cx: &mut TestAppContext) {
        use inser_voice::secret::Secret;
        use inser_voice::service::Service;
        // Aucun modèle sur ce Mac : un service n'en a pas besoin.
        let d = desk(false, cx);
        let vault = Arc::new(Passing::default());
        cx.update(|cx| set_vault(vault.clone(), cx));
        cx.run_until_parked();
        edit(cx, |s| (s.transcriber, s.language, s.translate) = (Transcriber::Openrouter, Some("fr".into()), true));
        d.press(cx);
        assert_eq!((d.phase(cx), d.notice(cx)), (Phase::Idle, Some(Notice::Failed(Failure::KeyMissing, String::new()))));
        assert!(d.lab.fake.orders.borrow().is_empty(), "le micro ne s'ouvre pas pour rien");
        let v = cx.read(|cx| voice(cx).unwrap());
        let key = Secret::parse("cle-d-essai").unwrap();
        v.update(cx, |v, cx| v.set_key(Service::Openrouter, Some(key.clone()), cx)).detach();
        cx.run_until_parked();
        assert_eq!(cx.read(|cx| v.read(cx).has_key(Service::Openrouter)), Some(true));

        d.press(cx);
        cx.run_until_parked();
        let with = Ear::Service { service: Service::Openrouter, model: Some("openai/whisper-large-v3-turbo".into()), key: key.clone(), keep_hesitations: false };
        assert!(matches!(&d.lab.fake.orders.borrow()[..], [Command::Start { with: got, speech, .. }] if *got == with && speech.language.as_deref() == Some("fr") && !speech.translate), "aucun modèle chargé : {:?}", d.lab.fake.orders.borrow());
        d.lab.listens(cx);
        d.press(cx);
        let refuse = |kept: bool, cx: &mut TestAppContext| {
            let id = d.lab.fake.orders.borrow().iter().rev().find_map(|o| match o { Command::Start { id, .. } | Command::Again { id, .. } => Some(*id), _ => None }).unwrap();
            d.lab.hears(News::Said(Event::Failed { id: Some(id), why: Failure::KeyRefused, detail: "HTTP 401".into(), kept }), cx);
        };
        refuse(true, cx);
        assert_eq!(d.notice(cx), Some(Notice::Failed(Failure::KeyRefused, "HTTP 401".into())));
        // Tant que l'enregistrement attend, le programme qui le tient ne s'arrête pas.
        cx.executor().advance_clock(Duration::from_secs(86_400));
        cx.run_until_parked();
        assert_eq!(d.lab.fake.stops.get(), 0);
        d.press_from("autre", cx);
        assert!(!matches!(d.lab.last(), Command::Start { id, .. } if id > 2) && d.notice(cx).is_some(), "dicter ailleurs ne l'efface pas");
        // Le micro le reprend, avec la clé d'aujourd'hui.
        let fresh = Secret::parse("cle-neuve").unwrap();
        v.update(cx, |v, cx| v.set_key(Service::Openrouter, Some(fresh.clone()), cx)).detach();
        cx.run_until_parked();
        d.press(cx);
        cx.run_until_parked();
        let Command::Again { id, with: Ear::Service { key: used, .. }, .. } = d.lab.last() else { panic!("{:?}", d.lab.last()) };
        assert_eq!((used, d.phase(cx)), (fresh, Phase::Transcribing));
        d.lab.hears(News::Said(Event::Text { id, text: "Corrige le bug.".into() }), cx);
        assert_eq!((d.written.borrow().as_str(), d.phase(cx), d.notice(cx)), ("Corrige le bug.", Phase::Idle, None));
        // Fermer l'avis jette l'enregistrement ; un programme tombé l'a perdu, et l'avis le dit.
        d.press(cx);
        cx.run_until_parked();
        refuse(true, cx);
        assert!(cx.update(|cx| escape("essai", cx)));
        assert_eq!(d.lab.last(), Command::Forget);
        d.press(cx);
        cx.run_until_parked();
        refuse(true, cx);
        d.lab.hears(News::Gone, cx);
        assert_eq!(d.notice(cx), Some(Notice::Broken("the recording is lost".into())));
        // La clé oubliée, plus rien ne part.
        v.update(cx, |v, cx| v.set_key(Service::Openrouter, None, cx)).detach();
        cx.run_until_parked();
        d.press(cx);
        assert_eq!(d.notice(cx), Some(Notice::Failed(Failure::KeyMissing, String::new())));
    }

    #[gpui_kit::test]
    fn dev_ins_309_abandonner_pendant_la_lecture_de_la_cle_n_ouvre_rien(cx: &mut TestAppContext) {
        use inser_voice::service::Service;
        let d = desk(false, cx);
        let vault = Arc::new(Passing::default());
        vault.keep(Service::Openai, &inser_voice::secret::Secret::parse("cle").unwrap()).unwrap();
        cx.update(|cx| set_vault(vault, cx));
        cx.run_until_parked();
        edit(cx, |s| s.transcriber = Transcriber::Openai);
        let written = d.written.clone();
        cx.update_window(d.window, |_, window, cx| toggle("essai", move |t, _, _| { written.borrow_mut().push_str(t); true }, window, cx)).unwrap();
        assert_eq!(d.phase(cx), Phase::Starting);
        assert!(cx.update(|cx| escape("essai", cx)));
        cx.run_until_parked();
        assert!(!d.lab.fake.orders.borrow().iter().any(|o| matches!(o, Command::Start { .. })), "{:?}", d.lab.fake.orders.borrow());
    }

    #[gpui_kit::test]
    fn dev_ins_309_apple_ecoute_dans_ta_langue(cx: &mut TestAppContext) {
        let d = desk(false, cx);
        edit(cx, |s| (s.transcriber, s.language) = (Transcriber::Apple, Some("de".into())));
        d.lab.hears(News::Said(Event::AppleLanguages { languages: ["de-DE", "en-US", "fr-CA", "fr-FR"].map(str::to_owned).to_vec() }), cx);
        let asked = |cx: &mut TestAppContext| {
            d.press(cx);
            let Command::Start { with: Ear::Apple { language }, .. } = d.lab.last() else { panic!("{:?}", d.lab.last()) };
            language
        };
        assert_eq!(asked(cx), "de-DE");
        d.lab.listens(cx);
        d.press(cx);
        d.lab.hears(News::Said(Event::Fetching { id: d.lab.id() }), cx);
        assert!(cx.read(|cx| voice(cx).unwrap().read(cx).fetching("essai")), "une longue attente se dit");
        d.lab.writes("Guten Tag.", cx);
        edit(cx, |s| s.language = Some("fr-FR".into()));
        assert_eq!(asked(cx), "fr-FR", "l'accent choisi, pas le premier");
    }

    /// Le son joint au message : seulement pour un modèle qui écoute, et jamais perdu.
    #[gpui_kit::test]
    fn dev_ins_309_le_son_rejoint_le_message_si_le_modele_ecoute(cx: &mut TestAppContext) {
        use inser_agents::compose::attachments::{ATTACHMENT_LIMITS, draft_file};
        use inser_agents::harness::mock::{MockHarness, MockOptions};
        use inser_agents::harness::{HarnessClient, set_harness_client};
        let d = desk(true, cx);
        let mock = MockHarness::new(MockOptions { instant: true, fixtures: false, ..MockOptions::default() });
        mock.set_override("harness_models", Some(Arc::new(|_, _| Box::pin(futures::future::ready(Ok(serde_json::json!([
            { "id": "entend", "name": "Entend", "inputModalities": ["text", "audio"] }, { "id": "lit", "name": "Lit" },
        ])))))));
        cx.update(|cx| set_harness_client(cx, Some(HarnessClient::new(mock.clone()))));
        let reads = |model: &'static str, cx: &mut TestAppContext| {
            cx.update(|cx| super::reads("essai", "codex", Some(model), cx));
            cx.run_until_parked();
        };
        reads("entend", cx);
        assert!(!cx.read(|cx| takes_sound("essai", cx)) && mock.calls_to("harness_models").is_empty(), "éteint au départ");
        edit(cx, |s| (s.raw_audio, s.transcriber) = (true, Transcriber::Off));
        reads("lit", cx);
        assert!(cx.read(|cx| phase("essai", cx)).is_none(), "ce modèle ne lit que du texte, et la dictée est éteinte");
        reads("entend", cx);
        assert_eq!(mock.calls_to("harness_models").len(), 1, "demandé une fois par moteur");
        // Un harness mis à jour ou changé est réinterrogé, une fois.
        cx.update(|cx| {
            let store = cx.new(|_| inser_agents::store::AgentsStore::empty());
            store.update(cx, |s, _| s.epoch = 7);
            inser_agents::store::AgentsStore::set_global(cx, store);
        });
        reads("entend", cx);
        reads("entend", cx);
        assert_eq!(mock.calls_to("harness_models").len(), 2, "une fois par connexion");
        assert_eq!(d.phase(cx), Phase::Idle);

        let sent = Rc::new(Cell::new(0));
        let record = |cx: &mut TestAppContext| {
            d.press(cx);
            let Command::Start { id, with: Ear::File { path }, .. } = d.lab.last() else { panic!("{:?}", d.lab.last()) };
            d.lab.listens(cx);
            let sent = sent.clone();
            assert!(cx.update(|cx| finish_then("essai", cx, |_| true, move |_, _, _| sent.set(sent.get() + 1))));
            std::fs::write(&path, b"RIFF son").unwrap();
            d.lab.hears(News::Said(Event::Saved { id, seconds: 2. }), cx);
            path
        };
        let files = |cx: &mut TestAppContext| cx.update(|cx| DraftsStore::global(cx).read(cx).draft("essai").files);
        let path = record(cx);
        let got = files(cx);
        assert!(got.len() == 1 && got[0].name.contains("message") && got[0].name.ends_with(".wav") && got[0].content.starts_with("data:audio/wav;base64,UklGRiBzb24="), "{got:?}");
        assert_eq!((sent.get(), path.exists(), d.lab.last(), d.phase(cx)), (1, false, Command::Forget, Phase::Idle), "joint puis envoyé, d'un seul geste");
        // La consigne a changé en attendant : le son est joint, et c'est tout ce qui est dit à Envoyer.
        d.press(cx);
        let Command::Start { id, with: Ear::File { path }, .. } = d.lab.last() else { panic!("{:?}", d.lab.last()) };
        d.lab.listens(cx);
        assert!(cx.read(|cx| awaited("essai", false, cx) && !awaited("essai", true, cx)), "un son ne fait pas un objectif");
        let told = Rc::new(Cell::new(None));
        let tells = told.clone();
        assert!(cx.update(|cx| finish_then("essai", cx, |cx| DraftsStore::global(cx).read(cx).draft("essai").files.len() > 1, move |same, _, _| tells.set(Some(same)))));
        std::fs::write(&path, b"RIFF son").unwrap();
        d.lab.hears(News::Said(Event::Saved { id, seconds: 2. }), cx);
        assert_eq!((files(cx).len(), told.get()), (2, Some(false)));
        // Message plein : rien ne part, et le son attend.
        let full = (0..ATTACHMENT_LIMITS.files).map(|i| draft_file(&format!("{i}.txt"), b"x")).collect::<Vec<_>>();
        cx.update(|cx| DraftsStore::global(cx).update(cx, |s, cx| { let mut draft = s.draft("essai"); draft.files = full; s.set_draft("essai", draft, cx) }));
        record(cx);
        assert!(matches!(d.notice(cx), Some(Notice::NotJoined(_))) && sent.get() == 1 && files(cx).len() == ATTACHMENT_LIMITS.files);
        cx.update(|cx| DraftsStore::global(cx).update(cx, |s, cx| { let mut draft = s.draft("essai"); draft.files.truncate(1); s.set_draft("essai", draft, cx) }));
        d.press(cx);
        let Command::Again { id, with: Ear::File { path }, .. } = d.lab.last() else { panic!("{:?}", d.lab.last()) };
        std::fs::write(&path, b"RIFF son").unwrap();
        d.lab.hears(News::Said(Event::Saved { id, seconds: 2. }), cx);
        assert_eq!((files(cx).len(), d.notice(cx)), (2, None));
        // Un fichier disparu se dit.
        d.press(cx);
        let Command::Start { id, .. } = d.lab.last() else { panic!() };
        d.lab.listens(cx);
        d.press(cx);
        d.lab.hears(News::Said(Event::Saved { id, seconds: 2. }), cx);
        assert!(matches!(d.notice(cx), Some(Notice::Failed(Failure::DiskFailed, _))));
    }

    /// Chaque image dessinée demande si le modèle écoute : un moteur qui refuse ne doit ni être
    /// rappelé à chaque fois, ni faire redessiner.
    #[gpui_kit::test]
    fn dev_ins_309_un_moteur_qui_refuse_n_est_pas_redemande_a_chaque_image(cx: &mut TestAppContext) {
        use inser_agents::harness::mock::{MockHarness, MockOptions};
        use inser_agents::harness::{HarnessClient, set_harness_client};
        let _d = desk(true, cx);
        let mock = MockHarness::new(MockOptions { instant: true, fixtures: false, ..MockOptions::default() });
        let answers = |answer: Result<serde_json::Value, String>| mock.set_override("harness_models", Some(Arc::new(move |_, _| Box::pin(futures::future::ready(answer.clone())))));
        answers(Err("pas connecté".into()));
        let store = cx.update(|cx| {
            set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
            let store = cx.new(|_| AgentsStore::empty());
            AgentsStore::set_global(cx, store.clone());
            store
        });
        edit(cx, |s| s.raw_audio = true);
        let redrawn = Rc::new(Cell::new(0));
        let _watch = cx.update(|cx| {
            let redrawn = redrawn.clone();
            cx.observe(&voice(cx).unwrap(), move |_, _| redrawn.set(redrawn.get() + 1))
        });
        let asked = |cx: &mut TestAppContext| {
            for _ in 0..3 {
                cx.update(|cx| super::reads("essai", "codex", Some("entend"), cx));
                cx.run_until_parked();
            }
            mock.calls_to("harness_models").len()
        };
        assert_eq!((asked(cx), redrawn.get()), (1, 0));
        // Connecté depuis : la question revient d'elle-même, sans attendre une autre connexion.
        answers(Ok(serde_json::json!([{ "id": "entend", "inputModalities": ["audio"] }])));
        cx.executor().advance_clock(Duration::from_secs(29));
        assert_eq!(asked(cx), 1);
        cx.executor().advance_clock(Duration::from_secs(1));
        assert_eq!((asked(cx), redrawn.get(), cx.read(|cx| takes_sound("essai", cx))), (2, 1, true));
        // Une autre connexion n'attend pas la fin du délai.
        answers(Err("pas connecté".into()));
        for (epoch, calls) in [(7, 3), (8, 4)] {
            store.update(cx, |s, _| s.epoch = epoch);
            assert_eq!(asked(cx), calls);
        }
    }

    #[gpui_kit::test]
    fn dev_ins_309_eteinte_la_dictee_disparait(cx: &mut TestAppContext) {
        let d = desk(true, cx);
        edit(cx, |s| s.transcriber = Transcriber::Off);
        d.press(cx);
        assert!(cx.read(|cx| phase("essai", cx)).is_none() && d.lab.fake.orders.borrow().is_empty());
    }

    #[gpui_kit::test]
    fn dev_ins_309_le_micro_s_essaie_et_s_oublie(cx: &mut TestAppContext) {
        let d = desk(true, cx);
        let v = cx.read(|cx| voice(cx).unwrap());
        let trial = |cx: &TestAppContext| cx.read(|cx| v.read(cx).trial().cloned());
        v.update(cx, |v, cx| v.start_trial(cx));
        let Command::Test { id, .. } = d.lab.last() else { panic!("{:?}", d.lab.last()) };
        assert_eq!(trial(cx), Some(Trial::Opening));
        d.lab.hears(News::Said(Event::Listening { id }), cx);
        assert!(matches!(trial(cx), Some(Trial::Recording { .. })));
        d.lab.hears(News::Said(Event::Recorded { id, seconds: 4. }), cx);
        assert_eq!(trial(cx), Some(Trial::Ready { seconds: 4., at: 0., playing: false }));
        v.update(cx, |v, cx| v.play_trial(Some(1.), cx));
        assert_eq!(d.lab.last(), Command::Play { from: 1. });
        d.lab.hears(News::Said(Event::Playing { at: 1.5, on: true }), cx);
        assert_eq!(trial(cx), Some(Trial::Ready { seconds: 4., at: 1.5, playing: true }));
        // Tant qu'il est ouvert, le programme qui le garde ne s'arrête pas.
        cx.executor().advance_clock(Duration::from_secs(3600));
        cx.run_until_parked();
        assert_eq!(d.lab.fake.stops.get(), 0);
        v.update(cx, |v, cx| v.leave(cx));
        assert_eq!((trial(cx), d.lab.last()), (None, Command::Forget));
        // Quitter pendant l'enregistrement ferme le micro ; une panne se lit.
        v.update(cx, |v, cx| v.start_trial(cx));
        v.update(cx, |v, cx| v.leave(cx));
        assert!(matches!(d.lab.last(), Command::Cancel { .. }));
        v.update(cx, |v, cx| v.start_trial(cx));
        let Command::Test { id, .. } = d.lab.last() else { panic!() };
        d.lab.hears(News::Said(Event::Failed { id: Some(id), why: Failure::MicrophoneBlocked, detail: String::new(), kept: false }), cx);
        assert_eq!(trial(cx), Some(Trial::Failed(Failure::MicrophoneBlocked, String::new())));
        assert_eq!(d.notice(cx), None, "l'avis des consignes n'est pas concerné");
    }

    #[gpui_kit::test]
    fn dev_ins_309_un_seul_modele_sert_a_la_fois(cx: &mut TestAppContext) {
        let d = desk(true, cx);
        let v = cx.read(|cx| voice(cx).unwrap());
        let (usual, tiny) = (catalog::model(catalog::DEFAULT).unwrap(), catalog::models().iter().find(|m| m.name == "Whisper Tiny").unwrap());
        let places = |cx: &TestAppContext| cx.read(|cx| (v.read(cx).place(usual), v.read(cx).place(tiny)));
        assert_eq!(places(cx), (Place::Active, Place::Absent));
        // Un fichier creux n'est pas le modèle : rien n'est pris.
        let elsewhere = tempfile::tempdir().unwrap();
        std::fs::File::create(elsewhere.path().join("modèle")).unwrap().set_len(tiny.size).unwrap();
        cx.executor().allow_parking();
        v.update(cx, |v, cx| v.adopt(elsewhere.path().to_owned(), cx));
        assert!(cx.read(|cx| v.read(cx).adopting()));
        for _ in 0..200 {
            if !cx.read(|cx| v.read(cx).adopting()) { break }
            std::thread::sleep(Duration::from_millis(10));
            cx.run_until_parked();
        }
        assert_eq!((cx.read(|cx| v.read(cx).adopted().cloned()), places(cx)), (Some(Ok(0)), (Place::Active, Place::Absent)));
        std::fs::File::create(d.lab.dir.path().join(&tiny.filename)).unwrap().set_len(tiny.size).unwrap();
        v.update(cx, |v, _| v.present = present(&v.store));
        assert_eq!(places(cx), (Place::Active, Place::Installed));
        edit(cx, |s| (s.translate, s.language) = (true, Some("fr".into())));
        d.press(cx);
        assert!(matches!(d.lab.last(), Command::Start { speech: Speech { translate: false, .. }, .. }), "ce modèle ne traduit pas");
        // Changer de modèle rend la mémoire de l'ancien et jette la dictée en cours.
        v.update(cx, |v, cx| v.use_model(tiny, cx));
        assert_eq!((places(cx), d.phase(cx), d.lab.fake.stops.get()), ((Place::Installed, Place::Active), Phase::Idle, 1));
        d.press(cx);
        assert!(matches!(&d.lab.fake.orders.borrow()[..], [.., Command::Load { model, .. }, Command::Start { speech: Speech { translate: true, .. }, .. }] if model.ends_with(&tiny.filename)));
        v.update(cx, |v, cx| v.remove_model(tiny, cx));
        assert_eq!((places(cx), d.phase(cx)), ((Place::Installed, Place::Absent), Phase::Idle));
        d.press(cx);
        assert!(v.read_with(cx, |v, _| v.setup.is_some()), "sans modèle, on en propose un");
    }

    #[gpui_kit::test]
    fn dev_ins_309_la_memoire_suit_le_reglage(cx: &mut TestAppContext) {
        let d = desk(true, cx);
        let v = cx.read(|cx| voice(cx).unwrap());
        let dictate = |cx: &mut TestAppContext| {
            d.press(cx);
            d.lab.hears(News::Said(Event::Loaded { backend: "x".into() }), cx);
            d.lab.listens(cx);
            d.press(cx);
            d.lab.writes("Oui.", cx);
        };
        edit(cx, |s| s.unload = Unload::Never);
        dictate(cx);
        cx.executor().advance_clock(Duration::from_secs(86_400));
        cx.run_until_parked();
        assert_eq!((cx.read(|cx| v.read(cx).memory()), d.lab.fake.stops.get()), (Memory::Loaded, 0));
        v.update(cx, |v, cx| v.unload(cx));
        assert_eq!((cx.read(|cx| v.read(cx).memory()), d.lab.fake.stops.get()), (Memory::Empty, 1));
        edit(cx, |s| s.unload = Unload::Immediately);
        dictate(cx);
        d.wait(1, cx);
        assert_eq!((cx.read(|cx| v.read(cx).memory()), d.lab.fake.stops.get()), (Memory::Empty, 2));
    }
}
