//! DEV-INS-309 : une réponse lue à voix haute, comme chez T3 Code. Un bouton à côté de Copier, puis
//! une barre au-dessus de la consigne : pause, vitesse, arrêt. Les voix sont celles du Mac ; rien
//! ne sort de l'ordinateur.
use std::rc::Rc;

use futures::StreamExt as _;
use futures::channel::mpsc::UnboundedReceiver;
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, AnyWindowHandle, App, Context, Entity, Global, MouseButton, Role, SharedString, Subscription, Task, div, px};
use inser_agents::toasts::{Tone, toast};
use inser_core::i18n::{is_fr, tr};
use inser_ui::primitives::Lucide;
use inser_ui::typography;

use super::dictation::{self, settings::{Reader, SPEEDS}};
use super::parts::{BtnKind, th_button};
use crate::theme::{ThreadTheme, ThreadTypography as _, alpha};
use crate::widgets::settings_ui::{FieldSelect, SelectOption};

mod spoken;
pub use spoken::spoken;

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Said {
    /// Le mot qui commence, compté en unités UTF-16 du texte donné.
    Word { run: u64, at: usize },
    Done { run: u64 },
}

struct Now {
    run: u64,
    /// Le fil, puis la réponse lue.
    task: String,
    row: String,
    window: AnyWindowHandle,
    text: String,
    /// Ce que cette lecture a déjà laissé derrière elle, et le mot en cours, en octets de `text`.
    from: usize,
    at: usize,
    paused: bool,
    /// Sa vitesse a changé pendant la pause : la reprise redira le mot en cours.
    again: bool,
}

pub struct Reading { speaker: Rc<dyn Speaker>, now: Option<Now>, last: u64, voices: Option<Vec<SystemVoice>>, _said: Task<()>, _settings: Option<Subscription> }

struct GlobalReading(Entity<Reading>);
impl Global for GlobalReading {}

/// Après [`dictation::init`], qui garde les réglages.
pub fn init(speaker: Rc<dyn Speaker>, mut said: UnboundedReceiver<Said>, cx: &mut App) {
    let reading = cx.new(|cx: &mut Context<Reading>| Reading {
        speaker, now: None, last: 0, voices: None,
        _said: cx.spawn(async move |this, cx| {
            while let Some(said) = said.next().await {
                if this.update(cx, |r, cx| r.hear(said, cx)).is_err() { break }
            }
        }),
        _settings: dictation::voice(cx).map(|v| cx.observe(&v, |r, v, cx| if v.read(cx).settings().read_aloud.with == Reader::Off { r.stop(cx) })),
    });
    cx.set_global(GlobalReading(reading));
}

pub fn reading(cx: &App) -> Option<Entity<Reading>> { cx.try_global::<GlobalReading>().map(|g| g.0.clone()) }

/// Le micro s'ouvre : il entendrait la lecture.
pub(super) fn hush(cx: &mut App) {
    if let Some(reading) = reading(cx) { reading.update(cx, |r, cx| r.pause(cx)) }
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
        let skip = settings(cx).is_none_or(|s| s.skip_code);
        let text = spoken(reply, skip);
        if text.is_empty() { return false }
        self.now = Some(Now { run: 0, task: task.to_owned(), row: row.to_owned(), window, text, from: 0, at: 0, paused: false, again: false });
        self.speak(cx);
        true
    }

    /// Dit la suite, depuis le mot en cours.
    fn speak(&mut self, cx: &mut Context<Self>) {
        let Some(now) = &mut self.now else { return };
        let Some(s) = settings(cx) else { return };
        self.last += 1;
        (now.run, now.from, now.paused, now.again) = (self.last, now.at, false, false);
        self.speaker.speak(now.run, &now.text[now.from..], s.voice.as_deref(), s.speed);
        self.changed(cx);
    }

    pub fn pause(&mut self, cx: &mut Context<Self>) {
        let Some(now) = self.now.as_mut().filter(|n| !n.paused) else { return };
        now.paused = true;
        self.speaker.pause();
        self.changed(cx);
    }

    pub fn resume(&mut self, cx: &mut Context<Self>) {
        let Some(now) = self.now.as_mut().filter(|n| n.paused) else { return };
        if now.again { return self.speak(cx) }
        now.paused = false;
        self.speaker.resume();
        self.changed(cx);
    }

    pub fn stop(&mut self, cx: &mut Context<Self>) {
        if self.now.take().is_none() { return }
        self.speaker.stop();
        self.changed(cx);
    }

    /// Une voix ne change pas de vitesse en route : elle reprend au mot en cours.
    pub fn set_speed(&mut self, speed: u16, cx: &mut Context<Self>) {
        let Some(voice) = dictation::voice(cx) else { return };
        voice.update(cx, |v, cx| v.edit(|s| s.read_aloud.speed = speed, cx));
        match &mut self.now {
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
            Said::Word { run, at } if run == now.run => now.at = now.from + bytes(&now.text[now.from..], at),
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
    let paused = now.paused;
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
    let text = if paused { tr("Paused", "En pause") } else { tr("Reading aloud", "Lecture à voix haute") };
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
}
