//! DEV-INS-309 : une réponse lue à voix haute, comme chez T3 Code. Un bouton à côté de Copier, puis
//! une barre au-dessus de la consigne : pause, vitesse, arrêt. Le mot dit se surligne dans la
//! réponse. Avec les voix du Mac ou une voix téléchargée, rien ne sort de l'ordinateur ; un service
//! en ligne, lui, reçoit le texte.
use std::ops::Range;
use std::rc::Rc;

use futures::StreamExt as _;
use futures::channel::mpsc::UnboundedReceiver;
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, AnyWindowHandle, App, Context, Entity, Global, MouseButton, Role, SharedString, Subscription, Task, div, px};
use inser_agents::toasts::{Tone, toast};
use inser_core::i18n::{is_fr, tr};
use inser_core::tr_format;
use inser_ui::primitives::Lucide;
use inser_ui::typography;
use inser_voice::mouth::Order;
use inser_voice::protocol::Failure;

use super::dictation::{self, settings::{ReadAloud, Reader, SPEEDS}};
use super::parts::{BtnKind, th_button};
use crate::theme::{ThreadTheme, ThreadTypography as _, alpha};
use crate::widgets::settings_ui::{FieldSelect, SelectOption};

mod spoken;
pub mod voices;
pub use voices::{Narrator, set_narrator};
pub use spoken::{Spoken, spoken};

/// L'aperçu de la voix, dans les réglages : la réponse de personne.
pub const PREVIEW: &str = "voice-preview";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SystemVoice {
    pub id: String,
    pub name: String,
    /// « fr-FR ».
    pub language: String,
    /// 1 : ordinaire, 2 : améliorée, 3 : premium.
    pub quality: u8,
}

/// Les voix du système, vues d'ici. Ce qu'elles disent arrive par le canal donné à [`init`].
pub trait Speaker {
    fn voices(&self) -> Vec<SystemVoice>;
    /// Dit `text` à la place de ce qui se disait. `speed` : en pour cent.
    fn speak(&self, run: u64, text: &str, voice: Option<&str>, speed: u16);
    fn pause(&self);
    fn resume(&self);
    fn stop(&self);
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Said {
    /// La voix s'entend : elle n'est plus en préparation.
    Started { run: u64 },
    /// Le mot qui commence, compté en unités UTF-16 du texte donné.
    Word { run: u64, at: usize },
    Done { run: u64 },
    Failed { run: u64, why: Failure, detail: String },
    /// Le programme de lecture s'est arrêté sans qu'on le lui demande.
    Gone,
}

struct Now {
    run: u64,
    /// Le fil, puis la réponse lue.
    task: String,
    row: String,
    window: AnyWindowHandle,
    spoken: Spoken,
    /// Avec quoi elle se lit, modèle et voix compris : changer les réglages en route ne la coupe
    /// pas en deux voix.
    set: ReadAloud,
    /// La voix se prépare : rien ne s'entend encore.
    waiting: bool,
    /// Le mot dit se montre à l'écran, tant que tu ne fais pas défiler le fil.
    follows: bool,
    _key: Option<Task<()>>,
    /// Ce que cette lecture a déjà laissé derrière elle, et le mot en cours, en octets du texte dit.
    from: usize,
    at: usize,
    paused: bool,
    /// Sa vitesse a changé pendant la pause : la reprise redira le mot en cours.
    again: bool,
}

pub struct Reading {
    speaker: Rc<dyn Speaker>,
    more: Option<voices::Voices>,
    now: Option<Now>,
    last: u64,
    voices: Option<Vec<SystemVoice>>,
    /// Pourquoi l'aperçu n'a rien fait entendre. Pour une réponse, une bulle le dit.
    trouble: Option<SharedString>,
    _said: Task<()>,
    _settings: Option<Subscription>,
}

/// Ce qui se dit en ce moment dans une réponse, en octets de sa source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpokenMark { pub word: Range<usize>, pub block: Range<usize>, /** L'amener à l'écran. */ pub follows: bool }

struct GlobalReading(Entity<Reading>);
impl Global for GlobalReading {}

/// Après [`dictation::init`], qui garde les réglages.
pub fn init(speaker: Rc<dyn Speaker>, mut said: UnboundedReceiver<Said>, cx: &mut App) {
    let reading = cx.new(|cx: &mut Context<Reading>| Reading {
        speaker, more: None, now: None, last: 0, voices: None, trouble: None,
        _said: cx.spawn(async move |this, cx| {
            while let Some(said) = said.next().await {
                if this.update(cx, |r, cx| r.hear(said, cx)).is_err() { break }
            }
        }),
        _settings: dictation::voice(cx).map(|v| cx.observe(&v, |r, v, cx| {
            let with = v.read(cx).settings().read_aloud.with;
            if with == Reader::Off { r.stop(cx) }
            // Le programme de lecture ne sert plus : sa mémoire est rendue.
            if matches!(with, Reader::Off | Reader::System) && r.now.as_ref().is_none_or(|n| n.set.with == Reader::System) && let Some(more) = &r.more { more.narrator.stop() }
        })),
    });
    cx.set_global(GlobalReading(reading));
}

pub fn reading(cx: &App) -> Option<Entity<Reading>> { cx.try_global::<GlobalReading>().map(|g| g.0.clone()) }

/// Le micro s'ouvre : il entendrait la lecture.
pub(super) fn hush(cx: &mut App) {
    if let Some(reading) = reading(cx) { reading.update(cx, |r, cx| r.pause(cx)) }
    super::playback::silence(cx);
}

/// Le fil d'une lecture, et la fenêtre d'où elle est partie. L'aperçu n'en a pas.
pub(super) fn owner(cx: &App) -> Option<(String, AnyWindowHandle)> {
    let reading = reading(cx)?;
    reading.read(cx).now.as_ref().filter(|n| n.row != PREVIEW).map(|n| (n.task.clone(), n.window))
}

impl Reading {
    /// Les voix installées, lues une fois : macOS met un instant à les donner.
    pub fn voices(&mut self) -> &[SystemVoice] { self.voices.get_or_insert_with(|| self.speaker.voices()) }

    /// La réponse se lit : en pause ou non.
    pub fn state(&self, task: &str, row: &str) -> Option<bool> { self.now.as_ref().filter(|n| n.task == task && n.row == row).map(|n| n.paused) }

    /// Le bouton d'une réponse : lit, reprend, ou arrête. Faux si elle n'a rien à lire.
    pub fn toggle(&mut self, task: &str, row: &str, reply: &str, window: AnyWindowHandle, cx: &mut Context<Self>) -> bool {
        match self.state(task, row) {
            Some(true) => { self.resume(cx); return true }
            Some(false) => { self.stop(cx); return true }
            None => {}
        }
        let s = settings(cx).unwrap_or_default();
        let spoken = spoken(reply, s.skip_code);
        if spoken.text.is_empty() { return false }
        // Celle d'avant se tait, d'où qu'elle vienne.
        self.stop(cx);
        self.trouble = None;
        self.now = Some(Now { run: 0, task: task.to_owned(), row: row.to_owned(), window, spoken, set: s, waiting: false, follows: true, _key: None, from: 0, at: 0, paused: false, again: false });
        self.speak(cx);
        true
    }

    /// Le mot en cours d'une réponse. Rien avant le premier : la voix se prépare.
    pub fn mark(&self, task: &str, row: &str) -> Option<SpokenMark> {
        let now = self.now.as_ref().filter(|n| n.task == task && n.row == row && !n.waiting)?;
        let (word, block) = now.spoken.mark(now.at)?;
        Some(SpokenMark { word, block, follows: now.follows })
    }

    /// Reprend la lecture au mot de la réponse qui couvre `source`, sinon au suivant du même
    /// paragraphe. `false` : cette réponse ne se lit pas, ou rien ne se dit là (du code, un schéma).
    pub fn read_from(&mut self, task: &str, row: &str, source: usize, cx: &mut Context<Self>) -> bool {
        let Some(now) = self.now.as_mut().filter(|n| n.task == task && n.row == row) else { return false };
        let Some(word) = now.spoken.words.iter().find(|w| w.source.end > source && now.spoken.blocks[w.block].contains(&source)) else { return false };
        (now.at, now.follows) = (word.at.start, true);
        self.speak(cx);
        true
    }

    /// La réponse que ce fil suit des yeux pendant qu'elle se lit.
    pub fn followed(&self, task: &str) -> Option<&str> { self.now.as_ref().filter(|n| n.follows && n.task == task).map(|n| n.row.as_str()) }

    /// Tu fais défiler ce fil : la lecture continue, l'écran reste où tu le mets.
    pub fn let_go(&mut self, task: &str, cx: &mut Context<Self>) {
        if self.followed(task).is_none() { return }
        if let Some(now) = &mut self.now { now.follows = false }
        self.changed(cx);
    }

    /// Ramène au mot en cours, et le suit de nouveau.
    pub fn follow(&mut self, cx: &mut Context<Self>) {
        if let Some(now) = &mut self.now { now.follows = true; self.changed(cx) }
    }

    pub fn trouble(&self) -> Option<SharedString> { self.trouble.clone() }

    fn fail(&mut self, why: Failure, detail: &str, cx: &mut Context<Self>) {
        let Some(now) = self.now.take() else { return };
        let said = voices::failure_said(why, detail, now.set.with);
        if now.row == PREVIEW { self.trouble = Some(said.into()) } else { cx.defer(move |cx| { toast(cx, said, Tone::Error, Default::default()); }) }
        self.changed(cx);
    }

    /// Dit la suite, depuis le mot en cours.
    fn speak(&mut self, cx: &mut Context<Self>) {
        let Some(now) = &mut self.now else { return };
        let Some(s) = settings(cx) else { return };
        cx.defer(super::playback::silence);
        self.last += 1;
        (now.run, now.from, now.paused, now.again) = (self.last, now.at, false, false);
        // La vitesse, elle, se change en route.
        now.set.speed = s.speed;
        let set = now.set.clone();
        if set.with == Reader::System { self.speaker.speak(now.run, &now.spoken.text[now.from..], set.voice.as_deref(), set.speed) } else { self.narrate(&set, cx); }
        self.changed(cx);
    }

    pub fn pause(&mut self, cx: &mut Context<Self>) {
        let Some(now) = self.now.as_mut().filter(|n| !n.paused) else { return };
        now.paused = true;
        if now.set.with == Reader::System { self.speaker.pause() } else { self.order(&Order::Pause, cx) }
        self.changed(cx);
    }

    pub fn resume(&mut self, cx: &mut Context<Self>) {
        let Some(now) = self.now.as_mut().filter(|n| n.paused) else { return };
        if now.again { return self.speak(cx) }
        now.paused = false;
        if now.set.with == Reader::System { self.speaker.resume() } else { self.order(&Order::Resume, cx) }
        self.changed(cx);
    }

    pub fn stop(&mut self, cx: &mut Context<Self>) {
        let Some(now) = self.now.take() else { return };
        if now.set.with == Reader::System { self.speaker.stop() } else { self.order(&Order::Stop, cx) }
        self.changed(cx);
    }

    /// Une voix du Mac ne change pas de vitesse en route : elle reprend au mot en cours.
    pub fn set_speed(&mut self, speed: u16, cx: &mut Context<Self>) {
        let Some(voice) = dictation::voice(cx) else { return };
        voice.update(cx, |v, cx| v.edit(|s| s.read_aloud.speed = speed, cx));
        match &mut self.now {
            Some(now) if now.set.with != Reader::System => self.order(&Order::Speed { speed }, cx),
            // macOS ignore une pause demandée juste après le départ : ne repartir qu'à la reprise.
            Some(now) if now.paused => {
                (now.run, now.again) = (0, true);
                self.speaker.stop();
            }
            Some(_) => self.speak(cx),
            None => {}
        }
    }

    fn hear(&mut self, said: Said, cx: &mut Context<Self>) {
        let Some(now) = &mut self.now else { return };
        match said {
            Said::Started { run } if run == now.run => {
                now.waiting = false;
                self.changed(cx);
            }
            Said::Word { run, at } if run == now.run => {
                now.at = now.from + bytes(&now.spoken.text[now.from..], at);
                // Seule la réponse lue se redessine, pas toute la fenêtre.
                cx.notify();
            }
            Said::Failed { run, why, detail } if run == now.run => self.fail(why, &detail, cx),
            Said::Gone if now.set.with != Reader::System => self.fail(Failure::ModelFailed, "", cx),
            Said::Done { run } if run == now.run => {
                self.now = None;
                self.changed(cx);
            }
            // D'une lecture déjà remplacée.
            _ => {}
        }
    }

    fn changed(&self, cx: &mut Context<Self>) {
        cx.notify();
        cx.refresh_windows();
    }
}

fn settings(cx: &App) -> Option<dictation::settings::ReadAloud> { dictation::voice(cx).map(|v| v.read(cx).settings().read_aloud.clone()) }

/// La place en octets d'une unité UTF-16, au début du caractère qui la contient.
fn bytes(text: &str, units: usize) -> usize {
    let mut seen = 0;
    for (at, c) in text.char_indices() {
        seen += c.len_utf16();
        if seen > units { return at }
    }
    text.len()
}

/// Cette réponse se lit : ses boutons restent visibles.
pub fn is_read(task: &str, row: &str, cx: &App) -> bool { reading(cx).is_some_and(|r| r.read(cx).state(task, row).is_some()) }

/// Le bouton d'une réponse, à côté de Copier. Rien si la lecture est désactivée.
pub fn read_button(task: &str, row: &str, reply: &str, th: &ThreadTheme, cx: &App) -> Option<AnyElement> {
    let reading = reading(cx)?;
    settings(cx).filter(|s| s.with != Reader::Off)?;
    let label = match reading.read(cx).state(task, row) {
        None => tr("Read aloud", "Lire à voix haute"),
        Some(true) => tr("Resume reading", "Reprendre la lecture"),
        Some(false) => tr("Stop reading", "Arrêter la lecture"),
    };
    let on = reading.read(cx).state(task, row).is_some();
    let color = th.primary;
    let (task, id, reply) = (task.to_owned(), row.to_owned(), reply.to_owned());
    Some(th_button(th, SharedString::from(format!("assistant-read-{row}")), BtnKind::GhostMuted)
        .aria_label(label).w(th.rem(1.5)).px_0()
        .child(Icon::new(Lucide::Volume2).with_size(th.rem(0.75)).when(on, |i| i.text_color(color)))
        .tooltip(move |w, cx| inser_ui::primitives::tooltip(label, w, cx))
        .on_hover({
            let reading = reading.clone();
            move |over, _, cx| if *over { reading.update(cx, |r, cx| r.warm(cx)) }
        })
        .on_click(move |_, window, cx| {
            let window = window.window_handle();
            if !reading.update(cx, |r, cx| r.toggle(&task, &id, &reply, window, cx)) {
                toast(cx, tr("This reply has nothing to read aloud.", "Cette réponse n'a rien à lire à voix haute.").to_owned(), Tone::Info, Default::default());
            }
        })
        .test_support().into_any_element())
}

pub fn speed_name(speed: u16) -> String {
    let number = format!("{}", f32::from(speed) / 100.);
    format!("{}×", if is_fr() { number.replace('.', ",") } else { number })
}

/// Ce qui se lit, au-dessus de la consigne : pause, vitesse, arrêt. `framed` : hors de la pastille,
/// qui a déjà son cadre.
pub(super) fn reading_bar(task: &str, framed: bool, th: &ThreadTheme, cx: &App) -> Option<AnyElement> {
    let entity = reading(cx)?;
    let now = entity.read(cx).now.as_ref().filter(|n| n.task == task && n.row != PREVIEW)?;
    let (paused, waiting, away) = (now.paused, now.waiting, !now.follows);
    let speed = settings(cx)?.speed;
    let (hover, ring) = (alpha(th.foreground, 0.08), th.ring);
    let button = |id: &'static str, icon: Icon, label: &'static str, act: fn(&mut Reading, &mut Context<Reading>)| {
        let entity = entity.clone();
        div().id(id).role(Role::Button).aria_label(label).tab_index(0).flex_none()
            .size(px(24.0)).flex().items_center().justify_center().rounded(px(6.0)).cursor_pointer()
            .hover(move |s| s.bg(hover))
            .focus_visible(move |s| s.shadow(vec![inser_ui::primitives::focus_ring(ring)]))
            .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
            .tooltip(move |w, cx| inser_ui::primitives::tooltip(label, w, cx))
            .on_click(move |_, _, cx| entity.update(cx, act))
            .child(icon.with_size(px(13.0))).test_support()
    };
    let text = if paused { tr("Paused", "En pause") } else if waiting { tr("Preparing the voice…", "Préparation de la voix…") } else { tr("Reading aloud", "Lecture à voix haute") };
    let back = tr("Go back to the word being read", "Revenir au mot en cours");
    let target = entity.clone();
    let options = SPEEDS.iter().map(|s| SelectOption::new(s.to_string(), speed_name(*s))).collect();
    Some(div().id("reading-bar").role(Role::Toolbar).aria_label(tr("Read aloud", "Lecture à voix haute"))
        .flex().items_center().gap(px(4.0)).h(px(34.0)).px(px(5.0))
        .when(framed, |d| d.rounded(px(10.0)).border_1().border_color(th.border).bg(th.card)).text_color(th.foreground)
        .th_role(typography::BUTTON_SM, th)
        .child(if paused {
            button("reading-resume", Icon::new(Lucide::Play), tr("Resume reading", "Reprendre la lecture"), |r, cx| r.resume(cx))
        } else {
            button("reading-pause", Icon::new(Lucide::Pause), tr("Pause reading", "Mettre la lecture en pause"), |r, cx| r.pause(cx))
        })
        .child(div().id("reading-state").role(Role::Status).aria_label(text).flex_1().min_w_0().truncate().child(text).test_support())
        .when(away, |d| d.child(button("reading-follow", Icon::new(Lucide::LocateFixed), back, |r, cx| r.follow(cx))))
        .child(FieldSelect::new("reading-speed", options, Some(speed.to_string().into()), move |value, _, cx| {
            if let Ok(speed) = value.parse() { target.update(cx, |r, cx| r.set_speed(speed, cx)) }
        }).name(tr("Reading speed", "Vitesse de lecture")).compact())
        .child(button("reading-stop", Icon::default().data(super::composer::STOP_SQUARE.as_bytes()), tr("Stop reading", "Arrêter la lecture"), |r, cx| r.stop(cx)))
        .test_support().into_any_element())
}

#[cfg(test)]
pub(crate) mod tests {
    use std::cell::RefCell;

    use futures::channel::mpsc::{UnboundedSender, unbounded};
    use gpui_kit::TestAppContext;

    use super::*;
    use crate::thread::dictation::tests::Lab;

    /// Des voix qui notent ce qu'on leur demande.
    #[derive(Default)]
    pub(crate) struct Fake(pub RefCell<Vec<String>>);
    impl Speaker for Fake {
        fn voices(&self) -> Vec<SystemVoice> { vec![SystemVoice { id: "thomas".into(), name: "Thomas".into(), language: "fr-FR".into(), quality: 2 }] }
        fn speak(&self, run: u64, text: &str, voice: Option<&str>, speed: u16) { self.0.borrow_mut().push(format!("{run} {} {speed} {text}", voice.unwrap_or("-"))) }
        fn pause(&self) { self.0.borrow_mut().push("pause".into()) }
        fn resume(&self) { self.0.borrow_mut().push("suite".into()) }
        fn stop(&self) { self.0.borrow_mut().push("stop".into()) }
    }

    pub(crate) struct Room { pub lab: Lab, pub fake: Rc<Fake>, said: UnboundedSender<Said> }

    impl Room {
        pub(crate) fn new(cx: &mut App) -> Self {
            let (lab, fake, (said, rx)) = (Lab::new(true, cx), Rc::new(Fake::default()), unbounded());
            init(fake.clone(), rx, cx);
            Self { lab, fake, said }
        }
        pub(crate) fn hears(&self, said: Said, cx: &mut TestAppContext) {
            self.said.unbounded_send(said).unwrap();
            cx.run_until_parked();
        }
        pub(crate) fn last(&self) -> String { self.fake.0.borrow().last().cloned().unwrap_or_default() }
    }

    fn with(cx: &mut TestAppContext, f: impl FnOnce(&mut dictation::settings::ReadAloud)) {
        cx.update(|cx| dictation::voice(cx).unwrap().update(cx, |v, cx| v.edit(|s| f(&mut s.read_aloud), cx)));
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    fn dev_ins_309_une_reponse_se_lit_se_reprend_et_change_de_vitesse(cx: &mut TestAppContext) {
        let (room, window) = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            let room = Room::new(cx);
            (room, gpui_kit::open_window(Default::default(), cx, |_, cx| cx.new(|_| gpui_kit::Empty)).unwrap().0)
        });
        with(cx, |r| (r.with, r.voice) = (Reader::System, Some("thomas".into())));
        let r = cx.read(|cx| reading(cx).unwrap());
        let toggle = |reply: &str, cx: &mut TestAppContext| r.update(cx, |r, cx| r.toggle("fil", "1", reply, window, cx));
        assert!(!toggle("```\ncode\n```", cx), "rien à lire ne se tait pas : le bouton le dit");
        assert!(toggle("**Été** 🐈 fini", cx));
        assert_eq!(room.last(), "1 thomas 100 Été 🐈 fini.");
        assert_eq!(cx.read(|cx| owner(cx).map(|o| o.0)), Some("fil".into()));
        // Un autre débit reprend au mot en cours ; ses unités sont celles de macOS.
        room.hears(Said::Word { run: 1, at: 7 }, cx);
        let marked = |cx: &mut TestAppContext| r.read_with(cx, |r, _| r.mark("fil", "1").map(|m| m.word));
        assert_eq!(marked(cx), Some(15..19), "« fini », dans la source");
        r.update(cx, |r, cx| r.set_speed(150, cx));
        assert_eq!(room.last(), "2 thomas 150 fini.");
        room.hears(Said::Done { run: 1 }, cx);
        assert_eq!(cx.read(|cx| r.read(cx).state("fil", "1")), Some(false), "la fin de l'ancienne ne finit pas la nouvelle");
        r.update(cx, |r, cx| r.pause(cx));
        r.update(cx, |r, cx| r.set_speed(75, cx));
        assert_eq!((room.last().as_str(), cx.read(|cx| r.read(cx).state("fil", "1"))), ("stop", Some(true)), "elle attend la reprise");
        toggle("", cx);
        assert_eq!(room.last(), "3 thomas 75 fini.");
        r.update(cx, |r, cx| r.pause(cx));
        toggle("", cx);
        assert_eq!(room.last(), "suite");
        // Dicter la met en pause : le micro l'entendrait.
        cx.update_window(window, |_, w, cx| dictation::toggle("fil", |_, _, _| true, w, cx)).unwrap();
        assert_eq!((room.last().as_str(), cx.read(|cx| r.read(cx).state("fil", "1"))), ("pause", Some(true)));
        r.update(cx, |r, cx| r.resume(cx));
        room.hears(Said::Done { run: 3 }, cx);
        assert_eq!(cx.read(|cx| (r.read(cx).state("fil", "1"), owner(cx).is_some())), (None, false));
        // Éteinte dans les réglages, elle se tait.
        toggle("Bonjour", cx);
        with(cx, |r| r.with = Reader::Off);
        assert_eq!((room.last().as_str(), cx.read(|cx| r.read(cx).state("fil", "1"))), ("stop", None));
        assert!(matches!(room.lab.last(), inser_voice::protocol::Command::Start { .. }));
    }

    #[test]
    fn dev_ins_309_un_mot_se_retrouve_dans_le_texte() {
        assert_eq!(["Été 🐈 fini"; 5].iter().zip([0, 1, 4, 5, 7]).map(|(t, u)| bytes(t, u)).collect::<Vec<_>>(), [0, 2, 6, 6, 11]);
        assert_eq!((bytes("ab", 9), bytes("", 0)), (2, 0));
    }

    /// Un programme de lecture qui note ce qu'on lui demande, sans rien dire.
    #[derive(Default)]
    pub(crate) struct Told { orders: RefCell<Vec<Order>>, stops: std::cell::Cell<usize> }
    impl Narrator for Told {
        fn send(&self, order: &Order) -> Result<(), String> { self.orders.borrow_mut().push(order.clone()); Ok(()) }
        fn stop(&self) { self.stops.set(self.stops.get() + 1) }
    }

    fn opened(cx: &mut TestAppContext) -> (Room, AnyWindowHandle, Entity<Reading>) {
        let (room, window) = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            let room = Room::new(cx);
            (room, gpui_kit::open_window(Default::default(), cx, |_, cx| cx.new(|_| gpui_kit::Empty)).unwrap().0)
        });
        let r = cx.read(|cx| reading(cx).unwrap());
        (room, window, r)
    }

    /// Une bibliothèque et un modèle factices, aux bonnes tailles : personne ne les ouvre.
    fn shelve(home: &std::path::Path, model: &inser_voice::voices::Model) {
        use inser_voice::store::Pinned;
        let runtime = inser_voice::voices::runtime().unwrap();
        let dir = home.join("runtime").join(runtime.file.filename.trim_end_matches(".tar.gz"));
        std::fs::create_dir_all(dir.join(&runtime.library).parent().unwrap()).unwrap();
        for file in [dir.join(&runtime.library), dir.join(".complet")] { std::fs::write(file, "").unwrap() }
        std::fs::create_dir_all(home.join("models")).unwrap();
        for f in model.voices.iter().flat_map(|v| v.file.as_ref()).chain([&model.file]) {
            std::fs::File::create(home.join("models").join(f.filename())).unwrap().set_len(f.size()).unwrap();
        }
    }

    #[cfg(target_os = "macos")]
    #[gpui_kit::test]
    fn dev_ins_309_une_voix_locale_lit_et_dit_pourquoi_elle_se_tait(cx: &mut TestAppContext) {
        use inser_voice::mouth::Mouth;
        use inser_voice::voices::{Shelf, Wanted, model};
        let (room, window, r) = opened(cx);
        let (home, told, french) = (tempfile::tempdir().unwrap(), Rc::new(Told::default()), model("pocket-tts-french").unwrap());
        cx.update(|cx| set_narrator(told.clone(), Shelf::new(home.path()), cx));
        with(cx, |r| (r.with, r.model) = (Reader::Local, Some(french.id.clone())));
        // Sans modèle, l'aperçu dit quoi faire, et rien ne se lance.
        r.update(cx, |r, cx| r.toggle("", PREVIEW, "Bonjour", window, cx));
        assert!(told.orders.borrow().is_empty() && r.read_with(cx, |r, _| r.trouble().is_some() && r.state("", PREVIEW).is_none()));
        shelve(home.path(), french);
        assert!(r.read_with(cx, |r, _| r.has(Wanted::Model(french)) && !r.has(Wanted::Timing)));
        r.update(cx, |r, cx| r.warm(cx));
        assert!(matches!(told.orders.borrow().as_slice(), [Order::Warm { .. }]));

        r.update(cx, |r, cx| r.toggle("fil", "1", "Le **correctif** est prêt.", window, cx));
        let Some(Order::Say { run, text, with: Mouth::Local { model, .. }, speed: 100, timing: None }) = told.orders.borrow().last().cloned() else { panic!() };
        assert_eq!((text.as_str(), model.as_str()), ("Le correctif est prêt.", "pocket-tts-french"));
        let mark = |cx: &mut TestAppContext| r.read_with(cx, |r, _| r.mark("fil", "1"));
        assert!(mark(cx).is_none(), "la voix se prépare");
        room.hears(Said::Started { run }, cx);
        room.hears(Said::Word { run, at: 3 }, cx);
        assert_eq!(mark(cx), Some(SpokenMark { word: 5..14, block: 0..27, follows: true }));
        // La vitesse change en route, sans reprendre la phrase.
        r.update(cx, |r, cx| { r.set_speed(150, cx); r.pause(cx); r.resume(cx) });
        assert_eq!(told.orders.borrow()[2..], [Order::Speed { speed: 150 }, Order::Pause, Order::Resume]);
        // Un défilement laisse l'écran où il est ; la lecture continue.
        r.update(cx, |r, cx| r.let_go("ailleurs", cx));
        assert_eq!(r.read_with(cx, |r, _| r.followed("fil").map(str::to_owned)), Some("1".into()));
        r.update(cx, |r, cx| r.let_go("fil", cx));
        assert!(r.read_with(cx, |r, _| r.followed("fil").is_none()) && mark(cx).is_some_and(|m| !m.follows));
        r.update(cx, |r, cx| r.follow(cx));
        assert!(mark(cx).is_some_and(|m| m.follows));
        // Le programme tombe : la lecture s'arrête, et le dit.
        room.hears(Said::Gone, cx);
        assert_eq!(r.read_with(cx, |r, _| r.state("fil", "1")), None);
        // Repasser aux voix du Mac rend la mémoire du modèle.
        let stops = told.stops.get();
        with(cx, |r| r.with = Reader::System);
        assert!(told.stops.get() > stops);
        r.update(cx, |r, cx| r.remove(Wanted::Model(french), cx));
        assert!(!r.read_with(cx, |r, _| r.has(Wanted::Model(french))));
    }

    /// Un clic sur un mot reprend avec la voix qui lit, pas avec celle que les réglages disent depuis.
    #[gpui_kit::test]
    fn dev_ins_309_changer_de_lecteur_en_route_ne_bloque_pas_la_lecture(cx: &mut TestAppContext) {
        use crate::thread::dictation::{Passing, Vault, set_vault};
        use inser_voice::mouth::Mouth;
        use inser_voice::service::Service;
        let (room, window, r) = opened(cx);
        let (home, told, vault) = (tempfile::tempdir().unwrap(), Rc::new(Told::default()), std::sync::Arc::new(Passing::default()));
        vault.keep(Service::Xai, &inser_voice::secret::Secret::parse("cle-d-essai").unwrap()).unwrap();
        cx.update(|cx| {
            set_narrator(told.clone(), inser_voice::voices::Shelf::new(home.path()), cx);
            set_vault(vault, cx);
        });
        let read = |cx: &mut TestAppContext| { r.update(cx, |r, cx| r.toggle("fil", "1", "Le correctif est prêt.", window, cx)); cx.run_until_parked(); };
        let from = |cx: &mut TestAppContext| { assert!(r.update(cx, |r, cx| r.read_from("fil", "1", 4, cx))); cx.run_until_parked(); };
        // D'un service aux voix du Mac.
        with(cx, |r| (r.with, r.voice) = (Reader::Xai, Some("eve".into())));
        read(cx);
        with(cx, |r| (r.with, r.voice, r.speed) = (Reader::System, None, 150));
        from(cx);
        let Some(Order::Say { run, text, speed: 150, with: Mouth::Service { service: Service::Xai, voice, .. }, .. }) = told.orders.borrow().last().cloned() else { panic!("{:?}", told.orders.borrow()) };
        assert_eq!((run, text.as_str(), voice.as_deref()), (2, "correctif est prêt.", Some("eve")));
        room.hears(Said::Started { run }, cx);
        assert!(r.read_with(cx, |r, _| r.mark("fil", "1").is_some()), "elle ne se prépare plus");
        room.hears(Said::Done { run }, cx);
        assert_eq!(r.read_with(cx, |r, _| r.state("fil", "1")), None, "sa fin est entendue");
        assert!(room.fake.0.borrow().is_empty(), "une seule voix");
        // Des voix du Mac à un service.
        with(cx, |r| r.voice = Some("thomas".into()));
        read(cx);
        with(cx, |r| (r.with, r.voice) = (Reader::Xai, None));
        from(cx);
        assert_eq!(room.last(), "4 thomas 150 correctif est prêt.");
    }

    #[gpui_kit::test]
    fn dev_ins_309_un_service_ne_recoit_rien_sans_cle(cx: &mut TestAppContext) {
        use crate::thread::dictation::{Passing, Vault, set_vault};
        use inser_voice::mouth::Mouth;
        use inser_voice::secret::Secret;
        use inser_voice::service::Service;
        let (room, window, r) = opened(cx);
        let (home, told, vault) = (tempfile::tempdir().unwrap(), Rc::new(Told::default()), std::sync::Arc::new(Passing::default()));
        cx.update(|cx| {
            set_narrator(told.clone(), inser_voice::voices::Shelf::new(home.path()), cx);
            set_vault(vault.clone(), cx);
        });
        with(cx, |r| (r.with, r.voice) = (Reader::Xai, Some("eve".into())));
        let read = |row: &str, cx: &mut TestAppContext| { r.update(cx, |r, cx| r.toggle("fil", row, "Prêt.", window, cx)); cx.run_until_parked(); };
        read(PREVIEW, cx);
        assert!(told.orders.borrow().is_empty() && r.read_with(cx, |r, _| r.trouble().is_some_and(|t| t.contains("xAI"))));
        vault.keep(Service::Xai, &Secret::parse("cle-d-essai").unwrap()).unwrap();
        // Arrêtée pendant la lecture de la clé : rien ne part.
        r.update(cx, |r, cx| { r.toggle("fil", "1", "Prêt.", window, cx); r.stop(cx) });
        cx.run_until_parked();
        assert_eq!(*told.orders.borrow(), [Order::Stop]);
        read("1", cx);
        let Some(Order::Say { run, with: Mouth::Service { service: Service::Xai, voice, key, .. }, .. }) = told.orders.borrow().last().cloned() else { panic!() };
        assert_eq!((voice.as_deref(), key.expose()), (Some("eve"), "cle-d-essai"));
        // Un refus de l'ancienne lecture ne touche pas la nouvelle ; le sien l'arrête.
        room.hears(Said::Failed { run: run - 1, why: Failure::Quota, detail: String::new() }, cx);
        assert_eq!(r.read_with(cx, |r, _| r.state("fil", "1")), Some(false));
        room.hears(Said::Failed { run, why: Failure::KeyRefused, detail: "HTTP 401".into() }, cx);
        assert_eq!(r.read_with(cx, |r, _| r.state("fil", "1")), None);
        for why in [Failure::KeyMissing, Failure::KeyRefused, Failure::Quota, Failure::Network, Failure::ServiceFailed] {
            assert!(voices::failure_said(why, "HTTP 401", Reader::Xai).contains("xAI"), "{why:?}");
        }
    }
}
