//! Qui écoute : un modèle ou Apple, sur ce Mac, ou un service en ligne. Et la clé de ce service.
use super::*;

use inser_voice::secret::Secret;
use inser_voice::service::{Choice, Cloud, LISTENS_BY_DEFAULT, Service};

/// Ce qui se demande à un service pour les réglages.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Asked<T> { #[default] Never, Waiting, Got(T), Failed(Failure) }

/// Où les clés sont rangées : le trousseau du Mac, jamais un fichier. Ces appels peuvent durer,
/// donc hors du fil de l'interface.
pub trait Vault: Send + Sync {
    /// Sans lire la clé : macOS ne demande rien pour cela.
    fn holds(&self, service: Service) -> bool;
    fn read(&self, service: Service) -> Result<Option<Secret>, String>;
    fn keep(&self, service: Service, key: &Secret) -> Result<(), String>;
    fn forget(&self, service: Service) -> Result<(), String>;
}

/// Un trousseau qui s'oublie avec Inser : les essais, et une version de développement à qui
/// `INSER_VOICE_SERVICES` donne un serveur de ce Mac.
#[derive(Default)]
pub struct Passing(std::sync::Mutex<HashMap<Service, Secret>>);

impl Vault for Passing {
    fn holds(&self, service: Service) -> bool { self.0.lock().unwrap_or_else(|e| e.into_inner()).contains_key(&service) }
    fn read(&self, service: Service) -> Result<Option<Secret>, String> { Ok(self.0.lock().unwrap_or_else(|e| e.into_inner()).get(&service).cloned()) }
    fn keep(&self, service: Service, key: &Secret) -> Result<(), String> { self.0.lock().unwrap_or_else(|e| e.into_inner()).insert(service, key.clone()); Ok(()) }
    fn forget(&self, service: Service) -> Result<(), String> { self.0.lock().unwrap_or_else(|e| e.into_inner()).remove(&service); Ok(()) }
}

/// Après [`super::init`]. Sans trousseau, aucun service n'est proposé.
pub fn set_vault(vault: Arc<dyn Vault>, cx: &mut App) {
    if let Some(voice) = voice(cx) { voice.update(cx, |v, cx| { v.vault = Some(vault); v.look_for_keys(cx) }) }
}

/// Qui recevra la dictée, avant d'avoir lu la clé.
pub(super) enum Wanted { Ready(Ear), Service(Service) }

impl Voice {
    pub fn vault(&self) -> Option<Arc<dyn Vault>> { self.vault.clone() }
    /// `None` : pas encore regardé.
    pub fn has_key(&self, service: Service) -> Option<bool> { self.keys.get(&service).copied() }
    /// Les langues qu'Apple sait écouter ici. `None` : pas encore demandé.
    pub fn apple(&self) -> Option<&[String]> { self.apple.as_deref() }
    pub fn read_apple(&mut self, cx: &mut Context<Self>) {
        if self.apple.is_some() || !cfg!(target_os = "macos") { return }
        let _ = self.listener.send(&Command::AppleLanguages);
        self.rest(PREPARED, cx);
    }

    pub(super) fn look_for_keys(&mut self, cx: &mut Context<Self>) {
        let Some(vault) = self.vault.clone() else { return };
        let work = cx.background_executor().spawn(async move { Service::ALL.map(|s| (s, vault.holds(s))) });
        self._keys = cx.spawn(async move |this, cx| {
            let found = work.await;
            let _ = this.update(cx, |v, cx| {
                v.keys = found.into_iter().collect();
                cx.notify();
                cx.refresh_windows();
            });
        });
    }

    /// Range une clé, ou l'oublie. Rend ce qui l'a empêché.
    pub fn set_key(&mut self, service: Service, key: Option<Secret>, cx: &mut Context<Self>) -> Task<Result<(), String>> {
        let Some(vault) = self.vault.clone() else { return Task::ready(Err(String::new())) };
        let held = key.is_some();
        let work = cx.background_executor().spawn(async move { match &key { Some(key) => vault.keep(service, key), None => vault.forget(service) } });
        cx.spawn(async move |this, cx| {
            work.await?;
            let _ = this.update(cx, |v, cx| {
                v.keys.insert(service, held);
                cx.notify();
                cx.refresh_windows();
            });
            Ok(())
        })
    }

    /// Les modèles d'écoute d'OpenRouter. Leur liste est publique : aucune clé ne part.
    pub fn listening_models(&self) -> &Asked<Vec<Choice>> { &self.listening_models }
    pub fn read_listening_models(&mut self, cx: &mut Context<Self>) {
        if matches!(self.listening_models, Asked::Waiting | Asked::Got(_)) { return }
        self.listening_models = Asked::Waiting;
        let work = cx.background_executor().spawn(async { Cloud::here().listening_models(&AtomicBool::new(false)) });
        cx.spawn(async move |this, cx| {
            let found = work.await;
            let _ = this.update(cx, |v, cx| {
                v.listening_models = found.map_or_else(|(why, _)| Asked::Failed(why), Asked::Got);
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    pub fn openrouter_model(&self) -> &str { self.settings.openrouter_model.as_deref().unwrap_or(LISTENS_BY_DEFAULT) }

    /// La langue à demander à Apple : la tienne, sinon celle du Mac, sinon la première qu'il connaît.
    pub fn apple_language(&self) -> Option<String> {
        let known = self.apple.as_deref().unwrap_or_default();
        let base = |l: &str| l.split(['-', '_']).next().unwrap_or_default().to_lowercase();
        let hears = |wanted: &str| known.iter().find(|k| *k == wanted).or_else(|| known.iter().find(|k| base(k) == base(wanted))).cloned();
        self.settings.language.as_deref().and_then(hears)
            .or_else(|| system_languages().iter().find_map(|l| hears(l)))
            .or_else(|| hears(if inser_core::i18n::is_fr() { "fr" } else { "en" }))
    }

    pub(super) fn wanted(&self) -> Wanted {
        match self.settings.transcriber {
            // La liste n'est pas encore arrivée : Apple dira lui-même s'il ne connaît pas la langue.
            Transcriber::Apple => Wanted::Ready(Ear::Apple { language: self.apple_language().or_else(|| self.settings.language.clone()).unwrap_or_else(|| system_languages().into_iter().next().unwrap_or_else(|| "en-US".into())) }),
            other => other.service().map_or(Wanted::Ready(Ear::Model), Wanted::Service),
        }
    }

    /// La clé, puis l'ordre complet. La clé ne reste pas dans Inser.
    pub(super) fn ear_of(&self, service: Service, cx: &mut Context<Self>) -> Task<Result<Ear, (Failure, String)>> {
        let Some(vault) = self.vault.clone() else { return Task::ready(Err((Failure::KeyMissing, String::new()))) };
        let model = (service == Service::Openrouter).then(|| self.openrouter_model().to_owned());
        // Une reprise (« non pardon ») n'a de sens que si ce qui l'entoure est entier.
        let keep_hesitations = !self.settings.skip_hesitations || (self.settings.clean_up.on && !self.settings.clean_up.cue.is_empty());
        cx.background_executor().spawn(async move {
            match vault.read(service) {
                Ok(Some(key)) => Ok(Ear::Service { service, model, key, keep_hesitations }),
                Ok(None) => Err((Failure::KeyMissing, String::new())),
                // Trousseau verrouillé, ou accès refusé : rien n'est parti.
                Err(why) => Err((Failure::KeyMissing, why)),
            }
        })
    }
}

/// Les langues préférées du Mac, la première d'abord.
fn system_languages() -> Vec<String> {
    #[cfg(target_os = "macos")]
    {
        use objc2::msg_send;
        use objc2::rc::{Retained, autoreleasepool};
        use objc2::runtime::{AnyClass, AnyObject};
        let Some(class) = AnyClass::get(c"NSLocale") else { return Vec::new() };
        // SAFETY: `preferredLanguages` rend un tableau de chaînes ; chacune est copiée avant la fin
        // de la réserve qui la garde.
        autoreleasepool(|_| unsafe {
            let all: Retained<AnyObject> = msg_send![class, preferredLanguages];
            let count: usize = msg_send![&*all, count];
            (0..count).filter_map(|i| {
                let one: *mut AnyObject = msg_send![&*all, objectAtIndex: i];
                let text: *const std::ffi::c_char = msg_send![one, UTF8String];
                (!text.is_null()).then(|| std::ffi::CStr::from_ptr(text).to_string_lossy().into_owned())
            }).collect()
        })
    }
    #[cfg(not(target_os = "macos"))]
    Vec::new()
}

/// Ce qu'un échec veut dire et comment le régler, dans l'aide de l'avis.
pub(super) fn failure_help(why: Failure, detail: &str, with: Transcriber, kept: bool) -> SharedString {
    let who = with.service().map_or("", Service::company);
    let help = match why {
        Failure::NotInser => tr(
            "The listening program answers only to Inser, and doesn't recognize the app that started it. Reinstall Inser.",
            "Le programme d'écoute ne répond qu'à Inser, et ne reconnaît pas l'app qui l'a lancé. Réinstalle Inser.",
        ).into(),
        Failure::KeyMissing if detail.is_empty() => tr_format!("Add your {who} key in the voice settings.", "Ajoute ta clé {who} dans les réglages de la voix."),
        Failure::KeyMissing => tr_format!("The {who} key couldn't be read from the keychain. Nothing was sent.", "La clé {who} n'a pas pu être lue dans le trousseau. Rien n'a été envoyé."),
        Failure::KeyRefused => tr_format!("{who} refused this key. Check its permissions and billing.", "{who} a refusé cette clé. Vérifie ses droits et la facturation."),
        Failure::Quota => tr_format!("{who} says its usage limit is reached. Try again later, or check the quota of your account.", "{who} dit que la limite d'usage est atteinte. Réessaie plus tard, ou vérifie le quota de ton compte."),
        Failure::ModelUnavailable => tr_format!("This model isn't available at {who} any more. Choose another one.", "Ce modèle n'est plus disponible chez {who}. Choisis-en un autre."),
        Failure::TooLong => tr_format!("{who} refuses a recording this long.", "{who} refuse un enregistrement aussi long."),
        Failure::Network => tr_format!("{who} can't be reached. Check your connection.", "{who} est injoignable. Vérifie ta connexion."),
        Failure::ServiceFailed => tr_format!("{who} couldn't transcribe this recording.", "{who} n'a pas pu transcrire cet enregistrement."),
        Failure::AppleUnavailable => tr("Apple Speech needs macOS 26 and a recent Mac.", "L'écoute d'Apple demande macOS 26 et un Mac récent.").into(),
        Failure::LanguageUnsupported => tr("Apple Speech doesn't know this language. Choose another one, or another way to transcribe.", "L'écoute d'Apple ne connaît pas cette langue. Choisis-en une autre, ou une autre façon de transcrire.").into(),
        _ => failure_text(why).to_owned(),
    };
    // Le détail d'une coupure est celui de curl, en anglais : il n'aide pas.
    let help = said(&help, if why == Failure::Network { "" } else { detail });
    if !kept { return help }
    tr_format!("{help}\nYour recording is kept: try again, or dismiss this to discard it.", "{help}\nTon enregistrement est gardé : réessaie, ou ferme cet avis pour le jeter.").into()
}

/// Ce qui se règle dans les réglages, plutôt qu'en réessayant.
pub(super) fn needs_settings(why: Failure) -> bool {
    matches!(why, Failure::KeyMissing | Failure::KeyRefused | Failure::ModelUnavailable | Failure::LanguageUnsupported | Failure::AppleUnavailable | Failure::ModelFailed)
}
