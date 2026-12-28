//! DEV-INS-309 : la dictée d'une consigne, comme celle de T3 Code. Le micro devient Stop pendant
//! l'écoute, puis un sablier le temps de transcrire ; le texte arrive dans le brouillon, à relire.
//!
//! Un programme à part (`inser-voice`) écoute et transcrit sur la machine. Ici : son état, le
//! modèle à télécharger, les réglages, et la place du texte.
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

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
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::primitives::Lucide;
use inser_ui::typography;
use inser_voice::catalog::{Model, PARAKEET_ULTRA, SILENCE};
use inser_voice::protocol::{Access, Command, Event, Failure, Microphone, News};
use inser_voice::store::{Failed, Progress, Store};
use inser_voice::text::{self, Term};
use serde::{Deserialize, Serialize};

use crate::theme::{ThreadTheme, ThreadTypography as _, alpha};

/// Le modèle occupe environ 700 Mo de mémoire : rendus après ce temps sans dictée.
const IDLE: Duration = Duration::from_secs(15 * 60);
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
pub enum Phase { Idle, Starting, Listening, Transcribing }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct VoiceSettings {
    /// `None` : le modèle reconnaît la langue.
    pub language: Option<String>,
    /// `None` : le micro du système.
    pub microphone: Option<Chosen>,
    pub terms: Vec<Term>,
    pub skip_silence: bool,
    pub skip_hesitations: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chosen { pub id: String, pub name: String }

impl Default for VoiceSettings {
    fn default() -> Self {
        Self { language: None, microphone: None, terms: Vec::new(), skip_silence: true, skip_hesitations: true }
    }
}

impl VoiceSettings {
    fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() { std::fs::create_dir_all(dir)? }
        let next = path.with_extension(format!("{}.tmp", std::process::id()));
        std::fs::write(&next, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(&next, path).inspect_err(|_| { let _ = std::fs::remove_file(&next); })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Notice {
    /// Première dictée : le modèle d'écoute manque.
    Setup,
    Ready,
    /// Une autre consigne est en cours de dictée.
    Busy,
    Failed(Failure, String),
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
}
type Insert = Rc<dyn Fn(&str, &mut Window, &mut App) -> bool>;
type After = Box<dyn FnOnce(&mut Window, &mut App)>;
type OnClose = Box<dyn Fn(&mut Voice, &mut Context<Voice>)>;

struct Download { received: u64, checking: bool, cancel: Arc<AtomicBool>, asked: Option<(String, AnyWindowHandle)>, _task: Task<()> }

struct Shown { draft: String, window: AnyWindowHandle, notice: Notice }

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
    clear: Option<Task<()>>,
    download: Option<Download>,
    /// Pourquoi le dernier téléchargement n'a pas abouti, pour la page des réglages.
    refused: Option<Failed>,
    pub microphones: Vec<Microphone>,
    pub access: Option<Access>,
    idle: Option<Task<()>>,
    _news: Task<()>,
}

struct GlobalVoice {
    voice: Entity<Voice>,
    /// Les brouillons dont le champ est dessiné, par fenêtre, dans l'image en cours.
    drawn: RefCell<HashMap<WindowId, HashSet<String>>>,
}
impl Global for GlobalVoice {}

/// L'application fournit le programme d'écoute. Sans lui, aucun bouton ni réglage.
pub fn init(listener: Rc<dyn Listener>, mut news: UnboundedReceiver<News>, store: Store, file: Option<PathBuf>, cx: &mut App) {
    let settings = file.as_ref().and_then(|f| std::fs::read(f).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let voice = cx.new(|cx: &mut Context<Voice>| Voice {
        listener, store, file, settings, save_failed: false, dictation: None, last: 0,
        levels: cx.new(|_| Levels::default()), notice: None, clear: None, download: None, refused: None,
        microphones: Vec::new(), access: None, idle: None,
        _news: cx.spawn(async move |this, cx| {
            while let Some(news) = news.next().await {
                if this.update(cx, |v, cx| v.hear(news, cx)).is_err() { break }
            }
        }),
    });
    cx.set_global(GlobalVoice { voice, drawn: Default::default() });
}

pub fn voice(cx: &App) -> Option<Entity<Voice>> { cx.try_global::<GlobalVoice>().map(|g| g.voice.clone()) }

/// `None` : pas de dictée sur ce système.
pub fn phase(draft: &str, cx: &App) -> Option<Phase> {
    let voice = voice(cx)?;
    let voice = voice.read(cx);
    Some(voice.dictation.as_ref().filter(|d| d.draft == draft).map_or(Phase::Idle, |d| d.phase))
}

/// Le micro ou son raccourci : commence, ou termine et garde le texte. Faux sans dictée.
pub fn toggle(draft: &str, insert: impl Fn(&str, &mut Window, &mut App) -> bool + 'static, window: &Window, cx: &mut App) -> bool {
    let Some(voice) = voice(cx) else { return false };
    let window = window.window_handle();
    voice.update(cx, |v, cx| match v.dictation.as_mut().map(|d| (d.draft == draft, d)) {
        None => v.start(window, draft.to_owned(), Rc::new(insert), cx),
        Some((false, _)) => v.tell(draft, window, Notice::Busy, Some(READY), cx),
        Some((true, d)) if d.phase == Phase::Listening => {
            // Le champ a pu être recréé depuis le début.
            (d.window, d.insert) = (window, Rc::new(insert));
            v.finish(cx);
        }
        Some((true, d)) if d.phase == Phase::Starting => v.discard(cx),
        Some((true, _)) => {}
    });
    true
}

/// Échap : jette l'enregistrement, ou ferme l'avis. Faux s'il n'y avait rien à fermer.
pub fn escape(draft: &str, cx: &mut App) -> bool {
    let Some(voice) = voice(cx) else { return false };
    voice.update(cx, |v, cx| {
        if v.dictation.as_ref().is_some_and(|d| d.draft == draft) {
            v.discard(cx);
            return true;
        }
        v.dismiss(draft, cx)
    })
}

/// Envoyer pendant la dictée : terminer d'abord, puis `then`. Faux si rien n'est à attendre.
pub fn finish_then(draft: &str, cx: &mut App, then: impl FnOnce(&mut Window, &mut App) + 'static) -> bool {
    let Some(voice) = voice(cx) else { return false };
    voice.update(cx, |v, cx| {
        let Some(d) = v.dictation.as_mut().filter(|d| d.draft == draft) else { return false };
        match d.phase {
            Phase::Listening | Phase::Transcribing => {
                d.after = Some(Box::new(then));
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
    pub fn model(&self) -> Model { PARAKEET_ULTRA }
    pub fn refused(&self) -> Option<&Failed> { self.refused.as_ref() }
    pub fn installed(&self) -> bool { self.store.installed(&self.model()).is_some() }
    /// La part reçue d'un téléchargement interrompu, en pour cent.
    pub fn kept(&self) -> u64 { self.store.received(&self.model()) * 100 / self.model().size }
    /// Le téléchargement en cours : sa part en pour cent, et s'il vérifie le fichier.
    pub fn downloading(&self) -> Option<(u64, bool)> {
        self.download.as_ref().map(|d| ((d.received * 100 / self.model().size).min(100), d.checking))
    }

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
        self.rest(cx);
    }

    /// Le pointeur arrive sur le micro : le modèle sera prêt au clic.
    fn warm(&mut self, cx: &mut Context<Self>) {
        if self.dictation.is_none() && self.load().is_ok() { self.rest(cx) }
    }

    fn load(&self) -> Result<(), Notice> {
        let model = self.store.installed(&self.model()).ok_or(Notice::Setup)?;
        let silence = self.settings.skip_silence.then(|| self.store.installed(&SILENCE)).flatten();
        self.listener.send(&Command::Load { model, silence }).map_err(Notice::Broken)
    }

    fn start(&mut self, window: AnyWindowHandle, draft: String, insert: Insert, cx: &mut Context<Self>) {
        self.notice = None;
        if self.download.is_some() { return cx.refresh_windows() }
        self.last += 1;
        let id = self.last;
        let start = Command::Start {
            id,
            device: self.settings.microphone.as_ref().map(|m| m.id.clone()),
            language: self.settings.language.clone(),
            vocabulary: text::vocabulary(&self.settings.terms),
        };
        if let Err(notice) = self.load().and_then(|()| self.listener.send(&start).map_err(Notice::Broken)) {
            return self.tell(&draft, window, notice, None, cx);
        }
        self.idle = None;
        self.levels.update(cx, |l, _| l.0.clear());
        self.dictation = Some(Dictation { id, window, draft, insert, phase: Phase::Starting, after: None });
        cx.refresh_windows();
    }

    fn finish(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.dictation.as_mut() else { return };
        d.phase = Phase::Transcribing;
        let stop = Command::Stop { id: d.id };
        if let Err(why) = self.listener.send(&stop) { return self.fail(Notice::Broken(why), cx) }
        cx.refresh_windows();
    }

    fn discard(&mut self, cx: &mut Context<Self>) {
        if let Some(d) = self.dictation.take() { let _ = self.listener.send(&Command::Cancel { id: d.id }); }
        self.rest(cx);
        cx.refresh_windows();
    }

    fn fail(&mut self, notice: Notice, cx: &mut Context<Self>) {
        let Some(d) = self.dictation.take() else { return };
        self.rest(cx);
        self.tell(&d.draft, d.window, notice, None, cx);
    }

    fn tell(&mut self, draft: &str, window: AnyWindowHandle, notice: Notice, during: Option<Duration>, cx: &mut Context<Self>) {
        self.notice = Some(Shown { draft: draft.to_owned(), window, notice: notice.clone() });
        let draft = draft.to_owned();
        self.clear = during.map(|time| cx.spawn(async move |this, cx| {
            cx.background_executor().timer(time).await;
            let _ = this.update(cx, |v, cx| if v.notice.as_ref().is_some_and(|s| s.draft == draft && s.notice == notice) { v.dismiss(&draft, cx); });
        }));
        cx.refresh_windows();
    }

    fn dismiss(&mut self, draft: &str, cx: &mut Context<Self>) -> bool {
        let shown = self.notice.take_if(|s| s.draft == draft).is_some();
        if shown { cx.refresh_windows() }
        shown
    }

    /// Le programme s'arrête après un long repos.
    fn rest(&mut self, cx: &mut Context<Self>) {
        self.idle = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(IDLE).await;
            let _ = this.update(cx, |v, _| if v.dictation.is_none() { v.listener.stop() });
        }));
    }

    fn hear(&mut self, news: News, cx: &mut Context<Self>) {
        let current = self.dictation.as_ref().map(|d| d.id);
        let event = match news {
            News::Said(event) => event,
            News::Gone => {
                self.listener.stop();
                return self.fail(Notice::Broken(String::new()), cx);
            }
        };
        match event {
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
            Event::Failed { id: Some(id), why, detail } if current == Some(id) => {
                if why == Failure::ModelFailed { self.listener.stop() }
                self.fail(Notice::Failed(why, detail), cx);
            }
            Event::Devices { devices, access } => {
                (self.microphones, self.access) = (devices, Some(access));
                cx.notify();
            }
            // Le reste appartient à une dictée jetée ou à un chargement que la prochaine dira.
            _ => {}
        }
    }

    fn write(&mut self, heard: &str, cx: &mut Context<Self>) {
        let Some(d) = self.dictation.take() else { return };
        self.rest(cx);
        let mut spoken = heard.to_owned();
        if self.settings.skip_hesitations { spoken = text::without_hesitations(&spoken) }
        let spoken = text::spell(&spoken, &self.settings.terms);
        if spoken.trim().is_empty() && d.after.is_none() {
            self.tell(&d.draft, d.window, Notice::Failed(Failure::NoSpeech, String::new()), Some(QUIET), cx);
        }
        cx.refresh_windows();
        // Hors de cette mise à jour : le champ relit l'état de la dictée en se redessinant.
        cx.defer(move |cx| {
            let written = spoken.is_empty() || d.window.update(cx, |_, window, cx| (d.insert)(&spoken, window, cx)).unwrap_or(false);
            if !written {
                DraftsStore::global(cx).update(cx, |store, cx| {
                    let mut draft = store.draft(&d.draft);
                    let end = draft.text.len();
                    draft.text.push_str(&text::spaced(&draft.text, end..end, &spoken));
                    store.set_draft(&d.draft, draft, cx);
                });
            }
            // Après la relecture du brouillon par le champ, s'il a été recréé.
            if let Some(then) = d.after { cx.defer(move |cx| { let _ = d.window.update(cx, |_, window, cx| then(window, cx)); }) }
        });
    }

    /// `asked` : le brouillon d'où il est demandé, à prévenir ; rien depuis les réglages.
    pub fn download(&mut self, asked: Option<(String, AnyWindowHandle)>, cx: &mut Context<Self>) {
        if self.download.is_some() || self.installed() { return }
        let (store, model, cancel) = (self.store.clone(), self.model(), Arc::new(AtomicBool::new(false)));
        let (tx, mut progress) = unbounded();
        let stop = cancel.clone();
        let work = cx.background_executor().spawn(async move {
            store.download(&SILENCE, &stop, |_| {})?;
            store.download(&model, &stop, |p| { let _ = tx.unbounded_send(p); })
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
        self.download = Some(Download { received: self.store.received(&model), checking: false, cancel, asked, _task: task });
        cx.notify();
        cx.refresh_windows();
    }

    fn downloaded(&mut self, done: Result<(), Failed>, cx: &mut Context<Self>) {
        let asked = self.download.take().and_then(|d| d.asked);
        self.refused = done.as_ref().err().filter(|why| **why != Failed::Cancelled).cloned();
        if let Some((draft, window)) = asked {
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

    pub fn remove_model(&mut self, cx: &mut Context<Self>) {
        self.discard(cx);
        self.listener.stop();
        for model in [self.model(), SILENCE] { let _ = self.store.remove(&model); }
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

/// Le nom du bouton et son aide, selon ce qu'il fait en ce moment.
fn button_text(phase: Phase, downloading: bool) -> (&'static str, SharedString) {
    let keys = inser_ui::keys::label("Ctrl+Shift+D");
    match phase {
        Phase::Idle if downloading => {
            let text = tr("Downloading the speech model…", "Téléchargement du modèle d'écoute…");
            (text, text.into())
        }
        Phase::Idle => (tr("Dictate", "Dicter"), tr_format!("Dictate ({keys})", "Dicter ({keys})").into()),
        Phase::Listening => (tr("Stop dictation", "Terminer la dictée"), tr_format!(
            "Stop dictation ({keys})\nEsc discards the recording.",
            "Terminer la dictée ({keys})\nÉchap jette l'enregistrement."
        ).into()),
        Phase::Starting => {
            let text = tr("Starting dictation…", "Démarrage de la dictée…");
            (text, text.into())
        }
        Phase::Transcribing => (tr("Transcribing…", "Transcription…"), tr("Transcribing…\nEsc discards it.", "Transcription…\nÉchap l'abandonne.").into()),
    }
}

/// Le micro, à gauche d'Envoyer, comme celui de T3 Code : il devient Stop pendant l'écoute, un
/// sablier pendant qu'elle démarre ou transcrit, sans jamais bouger ni changer de taille.
pub fn dictation_button(id: impl Into<ElementId>, draft: &str, th: &ThreadTheme, window: &Window, cx: &App) -> Option<Stateful<Div>> {
    let voice = voice(cx)?;
    let phase = phase(draft, cx)?;
    cx.global::<GlobalVoice>().drawn.borrow_mut().entry(window.window_handle().window_id()).or_default().insert(draft.to_owned());
    let elsewhere = phase == Phase::Idle && voice.read(cx).dictation.is_some();
    let draft = draft.to_owned();
    let downloading = voice.read(cx).download.is_some();
    let (label, help) = button_text(phase, downloading);
    let listening = phase == Phase::Listening;
    let waiting = downloading || matches!(phase, Phase::Starting | Phase::Transcribing);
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
            inser_ui::primitives::tooltip(button_text(now, downloading).1, w, cx)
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
        Failure::MicrophoneBlocked => tr("Microphone blocked", "Micro bloqué"),
        Failure::MicrophoneMissing => tr("No microphone found", "Aucun micro trouvé"),
        Failure::MicrophoneDisconnected => tr("Microphone disconnected", "Micro déconnecté"),
        Failure::MicrophoneFailed => tr("Microphone failed", "Le micro n'a pas démarré"),
        Failure::ModelFailed => tr("Speech model failed to load", "Modèle d'écoute illisible"),
        Failure::TranscriptionFailed => tr("Transcription failed", "La transcription a échoué"),
        Failure::NoSpeech => tr("No speech heard", "Rien entendu"),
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
    if !matches!(phase, Phase::Listening | Phase::Transcribing) { return None }
    Some(div()
        .absolute().left_0().right_0().bottom(relative(1.0))
        .mb(gap).flex().justify_center()
        .child(div()
            .id("dictation-level")
            .flex().items_center().h(px(32.0)).px(px(12.0))
            .rounded_full().border_1().border_color(th.border).bg(th.popover).shadow_md()
            // Après Stop, les barres gardent leur forme, atténuées, jusqu'au texte.
            .when(phase == Phase::Transcribing, |d| d.opacity(0.6))
            .child(v.levels.clone())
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
    if v.download.is_none() && notice.is_none() { return None }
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
            .on_click(move |_, _, cx| entity.update(cx, |v, cx| v.download(Some(asked.clone()), cx))).test_support()
    };
    let settings = || action("dictation-settings", tr("Settings", "Réglages")).text_color(th.foreground).on_click(|_, _, cx| {
        crate::main_command(None, cx, |s, cx| s.open_settings(Some(SettingsPage::Named(NamedPage::Voice)), cx));
    });
    match notice {
        Notice::Setup => {
            let size = v.model().megabytes();
            pill(false).pr(px(4.0)).child(dismiss())
                .child(words(
                    tr_format!("Speech model needed ({size} MB)", "Modèle d'écoute requis ({size} Mo)").into(),
                    tr_format!("Dictation needs a speech model ({size} MB), downloaded once. Your voice stays on this Mac.", "La dictée a besoin d'un modèle d'écoute ({size} Mo), téléchargé une seule fois. Ta voix reste sur ce Mac.").into(),
                ))
                .child(fetch(if v.kept() > 0 { tr("Resume", "Reprendre") } else { tr("Download", "Télécharger") }))
        }
        Notice::Ready => pill(false).child(dismiss()).child(words(tr("Dictation is ready", "La dictée est prête").into(), tr("Press the microphone, then talk.", "Clique sur le micro, puis parle.").into())),
        Notice::Busy => pill(false).child(dismiss()).child(words(tr("Another draft is being dictated", "Une autre consigne est en cours de dictée").into(), "".into())),
        Notice::Failed(Failure::NoSpeech, _) => pill(false).pl(px(12.0)).child(words(failure_text(Failure::NoSpeech).into(), "".into())),
        Notice::Failed(why, detail) => pill(true).pr(px(4.0)).child(dismiss())
            .child(words(failure_text(*why).into(), said(failure_text(*why), detail)))
            .when(*why == Failure::MicrophoneBlocked, |d| d.child(action("dictation-privacy", tr("Allow", "Autoriser")).text_color(th.foreground).on_click(|_, _, cx| cx.open_url(MICROPHONE_PRIVACY))))
            .when(*why != Failure::MicrophoneBlocked, |d| d.child(settings())),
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

/// En haut de la fenêtre, quand la conversation dictée n'est plus à l'écran : le niveau sonore, qui
/// y ramène, et Stop. Comme chez T3 Code, le micro n'est jamais ouvert sans se voir.
pub struct DictationIndicator {
    /// La fenêtre principale reprend les dictées d'une fenêtre fermée.
    main: bool,
    /// Le brouillon absent de la dernière image.
    away: Option<String>,
}

impl DictationIndicator {
    pub fn new(main: bool) -> Self { Self { main, away: None } }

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
        let v = entity.read(cx);
        let live = v.dictation.as_ref().map(|d| (d.draft.clone(), d.window, d.phase));
        let failed = v.notice.as_ref().filter(|s| matches!(s.notice, Notice::Failed(..) | Notice::Broken(_)));
        let Some((draft, from)) = live.as_ref().map(|(d, w, _)| (d.clone(), *w)).or_else(|| failed.map(|s| (s.draft.clone(), s.window))) else {
            self.away = None;
            return nothing();
        };
        // Les champs de cette image ne sont pas encore dessinés : vérifier juste après elle.
        let (this, checked) = (cx.weak_entity(), draft.clone());
        window.on_next_frame(move |w, cx| { let _ = this.update(cx, |i, cx| i.check(checked, w, cx)); });
        let mine = from == window.window_handle() || (self.main && !cx.windows().contains(&from));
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
            button("dictation-back", tr_format!("Dictating in “{title}”. Click to go back.", "Dictée dans « {title} ». Clique pour y revenir.").into())
                .px(px(10.0)).on_click(move |_, _, cx| show_draft(&draft, cx))
        };
        let face = div().id("dictation-away").role(Role::Status).occlude()
            .flex().items_center().gap(px(2.0)).p(px(2.0)).max_w(relative(0.9))
            .rounded_full().border_1().border_color(th.border).bg(th.popover).text_color(th.muted_fg).shadow_md()
            .th_role(typography::BUTTON_SM, &th);
        let face = match live {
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
            for model in [PARAKEET_ULTRA, SILENCE].iter().filter(|_| ready) {
                std::fs::File::create(dir.path().join(model.file)).unwrap().set_len(model.size).unwrap();
            }
            init(fake.clone(), rx, Store::new(dir.path()), Some(dir.path().join("voice.json")), cx);
            Self { fake, news, dir }
        }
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
            Command::Start { device: None, language: Some(l), vocabulary, .. },
        ] if l == "fr" && vocabulary[..] == ["API REST"]));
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

    #[gpui_kit::test]
    fn dev_ins_309_sans_modele_le_bouton_propose_de_le_telecharger(cx: &mut TestAppContext) {
        let d = desk(false, cx);
        d.press(cx);
        assert_eq!((d.phase(cx), d.notice(cx)), (Phase::Idle, Some(Notice::Setup)));
        assert!(d.lab.fake.orders.borrow().is_empty(), "aucun programme lancé pour rien");
        assert!(cx.update(|cx| escape("essai", cx)));
        assert_eq!(d.notice(cx), None);
    }

    #[gpui_kit::test]
    fn dev_ins_309_chaque_panne_se_dit_et_laisse_recommencer(cx: &mut TestAppContext) {
        let d = desk(true, cx);
        for why in [Failure::MicrophoneBlocked, Failure::MicrophoneDisconnected, Failure::ModelFailed] {
            d.press(cx);
            d.lab.hears(News::Said(Event::Failed { id: Some(d.lab.id()), why, detail: String::new() }), cx);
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
        d.lab.hears(News::Said(Event::Failed { id: Some(d.lab.id()), why: Failure::NoSpeech, detail: String::new() }), cx);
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
            cx.update(|cx| finish_then("essai", cx, move |_, _| sent.borrow_mut().push(written.borrow().clone())))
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
            d.lab.hears(News::Said(Event::Failed { id: Some(d.lab.id()), why, detail: String::new() }), cx);
            assert_eq!(sent.borrow().len(), count, "{why:?}");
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
        cx.update(|cx| voice(cx).unwrap().update(cx, |v, cx| v.edit(|s| s.microphone = Some(chosen.clone()), cx)));
        let saved: VoiceSettings = serde_json::from_slice(&std::fs::read(d.lab.dir.path().join("voice.json")).unwrap()).unwrap();
        assert_eq!(saved, VoiceSettings { microphone: Some(chosen), ..Default::default() });
        assert_eq!(serde_json::from_str::<VoiceSettings>("{}").unwrap(), VoiceSettings::default());
        d.press(cx);
        assert!(matches!(d.lab.last(), Command::Start { device: Some(id), .. } if id == "uid"));
        d.lab.listens(cx);
        d.press(cx);
        d.lab.writes("Bonjour.", cx);
        cx.executor().advance_clock(IDLE - Duration::from_secs(1));
        cx.run_until_parked();
        assert_eq!(d.lab.fake.stops.get(), 0);
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        assert_eq!(d.lab.fake.stops.get(), 1);
    }
}
