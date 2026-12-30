//! Branche la lecture à voix haute (DEV-INS-309). Les voix du Mac parlent dans Inser : aucune
//! autorisation, aucun réseau. Les autres, téléchargées ou en ligne, parlent dans un programme à
//! part, rangé à côté d'Inser et lancé au premier usage.
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Mutex;

use futures::channel::mpsc::{UnboundedSender, unbounded};
use gpui_kit::App;
use inser_agents_ui::thread::reading::{self, Narrator, Said, Speaker, SystemVoice};
use inser_voice::client::Client;
use inser_voice::mouth::{Order, Told};
use inser_voice::protocol::News;
use inser_voice::voices::Shelf;
use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyClass, AnyObject, Bool, NSObject};
use objc2::{DefinedClass, define_class, msg_send};
use objc2_foundation::{NSRange, NSString};

#[link(name = "AVFAudio", kind = "framework")]
unsafe extern "C" {}

struct Heard {
    said: UnboundedSender<Said>,
    /// L'adresse de ce qui se dit, et la lecture à laquelle il appartient.
    now: Mutex<Option<(usize, u64)>>,
}

impl Heard {
    fn run(&self, utterance: *const AnyObject) -> Option<u64> {
        let now = *self.now.lock().unwrap_or_else(|e| e.into_inner());
        now.filter(|(at, _)| *at == utterance as usize).map(|(_, run)| run)
    }
}

define_class!(
    // SAFETY: NSObject n'exige rien de ses sous-classes, et celle-ci n'a pas de `Drop`.
    #[unsafe(super(NSObject))]
    #[name = "InserSpeechDelegate"]
    #[ivars = Heard]
    struct Delegate;

    // `AVSpeechSynthesizerDelegate` : ses méthodes sont facultatives et cherchées par leur nom.
    impl Delegate {
        #[unsafe(method(speechSynthesizer:willSpeakRangeOfSpeechString:utterance:))]
        fn word(&self, _: *const AnyObject, range: NSRange, utterance: *const AnyObject) {
            if let Some(run) = self.ivars().run(utterance) { let _ = self.ivars().said.unbounded_send(Said::Word { run, at: range.location }); }
        }

        #[unsafe(method(speechSynthesizer:didFinishSpeechUtterance:))]
        fn finished(&self, _: *const AnyObject, utterance: *const AnyObject) {
            if let Some(run) = self.ivars().run(utterance) { let _ = self.ivars().said.unbounded_send(Said::Done { run }); }
        }
    }
);

impl Delegate {
    fn new(said: UnboundedSender<Said>) -> Retained<Self> {
        // SAFETY: `alloc` puis `init`, l'initialisation ordinaire d'un NSObject.
        unsafe {
            let made: Allocated<Self> = msg_send![<Self as objc2::ClassType>::class(), alloc];
            msg_send![super(made.set_ivars(Heard { said, now: Mutex::new(None) })), init]
        }
    }
}

struct Mac {
    synthesizer: Retained<AnyObject>,
    delegate: Retained<Delegate>,
    /// Gardé tant qu'il se dit : son adresse le désigne.
    utterance: RefCell<Option<Retained<AnyObject>>>,
    mute: bool,
}

const IMMEDIATE: isize = 0;
/// Le débit ordinaire d'`AVSpeechUtterance`. Au-dessus, il monte trois fois plus vite que la voix.
const USUAL: f32 = 0.5;

fn rate(speed: u16) -> f32 {
    let speed = f32::from(speed) / 100.;
    if speed > 1. { USUAL + (speed - 1.) / 3. * USUAL } else { speed * USUAL }
}

impl Mac {
    fn new(said: UnboundedSender<Said>) -> Option<Self> {
        let class = AnyClass::get(c"AVSpeechSynthesizer")?;
        let delegate = Delegate::new(said);
        // SAFETY: `new` et `setDelegate:` d'AVSpeechSynthesizer ; le délégué, que la voix ne retient
        // pas, vit autant qu'elle dans `Mac`.
        let synthesizer = unsafe {
            let made: Retained<AnyObject> = msg_send![class, new];
            let _: () = msg_send![&*made, setDelegate: &*delegate];
            made
        };
        // Un essai avec un son enregistré ne fait pas de bruit.
        let mute = cfg!(debug_assertions) && std::env::var_os("INSER_VOICE_FILE").is_some();
        Some(Self { synthesizer, delegate, utterance: RefCell::new(None), mute })
    }

    fn forget(&self) { *self.delegate.ivars().now.lock().unwrap_or_else(|e| e.into_inner()) = None; }
}

impl Speaker for Mac {
    fn voices(&self) -> Vec<SystemVoice> {
        let Some(class) = AnyClass::get(c"AVSpeechSynthesisVoice") else { return Vec::new() };
        // SAFETY: lectures sans effet d'un tableau et des propriétés de ses voix ; `voiceTraits`
        // n'existe que depuis macOS 14, d'où la question.
        unsafe {
            let all: Retained<AnyObject> = msg_send![class, speechVoices];
            let count: usize = msg_send![&*all, count];
            (0..count).filter_map(|i| {
                let voice: Retained<AnyObject> = msg_send![&*all, objectAtIndex: i];
                let typed: Bool = msg_send![&*voice, respondsToSelector: objc2::sel!(voiceTraits)];
                // 1 : une voix pour rire (« Bulles », « Bouffon »…).
                if typed.as_bool() {
                    let traits: usize = msg_send![&*voice, voiceTraits];
                    if traits & 1 != 0 { return None }
                }
                let id: Retained<NSString> = msg_send![&*voice, identifier];
                let name: Retained<NSString> = msg_send![&*voice, name];
                let language: Retained<NSString> = msg_send![&*voice, language];
                let quality: isize = msg_send![&*voice, quality];
                Some(SystemVoice { id: id.to_string(), name: name.to_string(), language: language.to_string(), quality: quality.clamp(1, 3) as u8 })
            }).collect()
        }
    }

    fn speak(&self, run: u64, text: &str, voice: Option<&str>, speed: u16) {
        self.stop();
        let Some(class) = AnyClass::get(c"AVSpeechUtterance") else { return };
        // SAFETY: les sélecteurs publics d'AVSpeechUtterance et d'AVSpeechSynthesizer, avec leurs types.
        unsafe {
            let utterance: Retained<AnyObject> = msg_send![class, speechUtteranceWithString: &*NSString::from_str(text)];
            let _: () = msg_send![&*utterance, setRate: rate(speed)];
            if self.mute { let _: () = msg_send![&*utterance, setVolume: 0f32]; }
            // Une voix retirée du Mac laisse la place à celle du système.
            if let Some(voice) = voice && let Some(voices) = AnyClass::get(c"AVSpeechSynthesisVoice") {
                let voice: Option<Retained<AnyObject>> = msg_send![voices, voiceWithIdentifier: &*NSString::from_str(voice)];
                if let Some(voice) = voice { let _: () = msg_send![&*utterance, setVoice: &*voice]; }
            }
            *self.delegate.ivars().now.lock().unwrap_or_else(|e| e.into_inner()) = Some((Retained::as_ptr(&utterance) as usize, run));
            let _: () = msg_send![&*self.synthesizer, speakUtterance: &*utterance];
            *self.utterance.borrow_mut() = Some(utterance);
        }
    }

    fn pause(&self) {
        // SAFETY: `pauseSpeakingAtBoundary:` prend un AVSpeechBoundary (NSInteger).
        let _: Bool = unsafe { msg_send![&*self.synthesizer, pauseSpeakingAtBoundary: IMMEDIATE] };
    }

    fn resume(&self) {
        // SAFETY: `continueSpeaking` ne prend rien.
        let _: Bool = unsafe { msg_send![&*self.synthesizer, continueSpeaking] };
    }

    fn stop(&self) {
        // Avant de couper : la fin de l'ancienne ne doit pas passer pour celle de la suivante.
        self.forget();
        // SAFETY: `stopSpeakingAtBoundary:` prend un AVSpeechBoundary (NSInteger).
        let _: Bool = unsafe { msg_send![&*self.synthesizer, stopSpeakingAtBoundary: IMMEDIATE] };
        *self.utterance.borrow_mut() = None;
    }
}

struct Program(Client<Told>);

impl Narrator for Program {
    fn send(&self, order: &Order) -> Result<(), String> { self.0.send(order) }
    fn stop(&self) { self.0.stop() }
}

fn heard(news: News<Told>) -> Said {
    match news {
        News::Said(Told::Started { run }) => Said::Started { run },
        News::Said(Told::Word { run, at }) => Said::Word { run, at },
        News::Said(Told::Done { run }) => Said::Done { run },
        News::Said(Told::Failed { run, why, detail }) => Said::Failed { run, why, detail },
        News::Gone => Said::Gone,
    }
}

pub fn init(cx: &mut App) {
    let (tx, said) = unbounded();
    let Some(mac) = Mac::new(tx.clone()) else { return };
    reading::init(Rc::new(mac), said, cx);
    let Some(home) = inser_ui::core::paths().local_data_dir.map(|d| d.join("speech")) else { return };
    let Some(program) = std::env::current_exe().ok().and_then(|exe| Some(exe.canonicalize().unwrap_or(exe).parent()?.join("inser-speech"))) else { return };
    let client = Client::new(program, home.clone(), move |news| { let _ = tx.unbounded_send(heard(news)); });
    reading::set_narrator(Rc::new(Program(client)), Shelf::new(home), cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dev_ins_309_le_debit_suit_la_vitesse_demandee() {
        let near = |a: f32, b: f32| (a - b).abs() < 1e-4;
        assert!(near(rate(100), 0.5) && near(rate(75), 0.375) && near(rate(150), 0.58333));
    }
}
