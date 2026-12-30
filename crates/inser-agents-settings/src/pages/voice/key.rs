//! Confier la voix ou le texte à un service en ligne : ce qui lui est envoyé, puis sa clé. Rien ne
//! change avant d'avoir confirmé, comme chez T3 Code.
use std::sync::atomic::AtomicBool;

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render, Role, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div, px};
use inser_agents_ui::thread::dictation::settings::{Reader, Transcriber};
use inser_agents_ui::thread::dictation::{Voice, failure_text};
use inser_agents_ui::widgets::settings_ui::{Button, Tone, field, on_escape};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt as _;
use inser_ui::typography::{self, Typography as _};
use inser_voice::secret::Secret;
use inser_voice::service::{Cloud, Service, SignIn};

/// À quoi servira le service.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose { Listen, Speak }

impl Purpose {
    pub fn active(self, service: Service, voice: &Voice) -> bool {
        match self { Self::Listen => voice.settings().transcriber.service() == Some(service), Self::Speak => voice.settings().read_aloud.with.service() == Some(service) }
    }
    fn name(self, service: Service) -> &'static str { match self { Self::Listen => service.listens(), Self::Speak => service.speaks() } }
    /// Ce qui quitte l'ordinateur, et vers qui.
    pub fn disclosure(self, service: Service) -> String {
        let who = service.company();
        match (self, service) {
            (Self::Listen, Service::Openrouter) => tr_format!(
                "Your voice leaves this Mac: when you finish, the recording goes to {who}, which chooses who runs the model. Inser asks that nothing be kept; your {who} account may allow a safety copy.",
                "Ta voix quitte ce Mac : quand tu termines, l'enregistrement part chez {who}, qui choisit qui fait tourner le modèle. Inser demande que rien ne soit gardé ; ton compte {who} peut autoriser une copie de sécurité."),
            (Self::Listen, _) => tr_format!(
                "Your voice leaves this Mac: when you finish, the recording goes to {who}, with your dictionary and the name of the project.",
                "Ta voix quitte ce Mac : quand tu termines, l'enregistrement part chez {who}, avec ton dictionnaire et le nom du projet."),
            (Self::Speak, _) => tr_format!(
                "The text of each reply you listen to leaves this Mac and goes to {who}, which bills it to your account.",
                "Le texte de chaque réponse que tu écoutes quitte ce Mac et part chez {who}, qui le facture à ton compte."),
        }
    }
}

pub struct KeyCard {
    voice: Entity<Voice>,
    pub service: Service,
    pub purpose: Purpose,
    key: Entity<InputState>,
    code: Entity<InputState>,
    signing_in: Option<SignIn>,
    refused: Option<SharedString>,
    /// Le texte refusé : Entrée émet aussi un `Change`, sans que rien n'ait changé.
    sent: SharedString,
    busy: bool,
    _work: Task<()>,
    _subscriptions: [Subscription; 3],
}

/// La carte se ferme d'elle-même : la page l'oublie.
pub struct Closed;
impl gpui_kit::EventEmitter<Closed> for KeyCard {}

impl KeyCard {
    pub fn new(voice: Entity<Voice>, service: Service, purpose: Purpose, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let held = voice.read(cx).has_key(service) == Some(true);
        let hint = if held { tr("Leave blank to keep the saved key", "Laisse vide pour garder la clé enregistrée") } else { tr("Paste your API key", "Colle ta clé d'API") };
        let key = cx.new(|cx| InputState::new(window, cx).masked(true).placeholder(hint));
        let code = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Paste the code shown by OpenRouter", "Colle le code affiché par OpenRouter")));
        let typed = |this: &mut Self, event: &InputEvent, window: &mut Window, cx: &mut Context<Self>, code: bool| match event {
            InputEvent::PressEnter { .. } => if code { this.finish_sign_in(cx) } else { this.submit(window, cx) },
            InputEvent::Change if this.key.read(cx).value() != this.sent => { this.refused = None; cx.notify() }
            _ => {}
        };
        let subscriptions = [
            cx.subscribe_in(&key, window, move |this, _, event, window, cx| typed(this, event, window, cx, false)),
            cx.subscribe_in(&code, window, move |this, _, event, window, cx| typed(this, event, window, cx, true)),
            cx.observe(&voice, |_, _, cx| cx.notify()),
        ];
        if !held { key.update(cx, |k, cx| k.focus(window, cx)) }
        Self { voice, service, purpose, key, code, signing_in: None, refused: None, sent: SharedString::default(), busy: false, _work: Task::ready(()), _subscriptions: subscriptions }
    }

    #[cfg(test)]
    pub fn refused(&self) -> Option<SharedString> { self.refused.clone() }

    fn enable(&self, cx: &mut Context<Self>) {
        let (service, purpose) = (self.service, self.purpose);
        self.voice.update(cx, |v, cx| v.edit(|s| match purpose {
            Purpose::Listen => s.transcriber = Transcriber::of(service),
            // Un modèle et une voix n'existent que chez leur service.
            Purpose::Speak => if s.read_aloud.with.service() != Some(service) { (s.read_aloud.with, s.read_aloud.model, s.read_aloud.voice) = (Reader::of(service), None, None) },
        }, cx));
    }

    /// Range la clé puis active le service ; en cas d'échec, rien ne change.
    fn save(&mut self, key: Secret, cx: &mut Context<Self>) {
        self.busy = true;
        let kept = self.voice.update(cx, |v, cx| v.set_key(self.service, Some(key), cx));
        self._work = cx.spawn(async move |this, cx| {
            let done = kept.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match done {
                    Ok(()) => { this.enable(cx); cx.emit(Closed) }
                    Err(why) => this.refused = Some(tr_format!("The key couldn't be saved in the keychain. {why}", "La clé n'a pas pu être rangée dans le trousseau. {why}").into()),
                }
                cx.notify();
            });
        });
        cx.notify();
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy { return }
        let typed = self.key.read(cx).value();
        self.sent = typed.clone();
        if typed.trim().is_empty() {
            if self.voice.read(cx).has_key(self.service) == Some(true) { self.enable(cx); cx.emit(Closed) }
            return;
        }
        match Secret::parse(&typed) {
            Some(key) => {
                // La clé ne reste ni dans le champ, ni ici.
                self.sent = SharedString::default();
                self.key.update(cx, |k, cx| k.set_value("", window, cx));
                self.save(key, cx);
            }
            None => self.refused = Some(tr("This doesn't look like an API key: no space, no address.", "Cela ne ressemble pas à une clé d'API : ni espace, ni adresse.").into()),
        }
        cx.notify();
    }

    fn sign_in(&mut self, cx: &mut Context<Self>) {
        self.signing_in = Cloud::here().sign_in();
        if let Some(started) = &self.signing_in { cx.open_url(&started.url) }
        cx.notify();
    }

    fn finish_sign_in(&mut self, cx: &mut Context<Self>) {
        let (Some(started), code) = (self.signing_in.clone(), self.code.read(cx).value().trim().to_owned()) else { return };
        if code.is_empty() || self.busy { return }
        self.busy = true;
        let work = cx.background_executor().spawn(async move { Cloud::here().finish_sign_in(&started, &code, &AtomicBool::new(false)) });
        self._work = cx.spawn(async move |this, cx| {
            let made = work.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                // Le code ne sert qu'une fois : recommencer demande d'en rouvrir la page.
                this.signing_in = None;
                match made {
                    Ok(key) => this.save(key, cx),
                    Err((inser_voice::protocol::Failure::KeyRefused, _)) => this.refused = Some(tr("OpenRouter didn't accept this code. Sign in again.", "OpenRouter n'a pas accepté ce code. Reconnecte-toi.").into()),
                    Err((why, _)) => this.refused = Some(failure_text(why).into()),
                }
                cx.notify();
            });
        });
        cx.notify();
    }
}

impl Render for KeyCard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let (service, purpose) = (self.service, self.purpose);
        let v = self.voice.read(cx);
        let (held, active) = (v.has_key(service) == Some(true), purpose.active(service, v));
        let typed = !self.key.read(cx).value().trim().is_empty();
        let title: SharedString = if active { tr_format!("{} key", "Clé {}", service.company()) } else { match purpose {
            Purpose::Listen => tr_format!("Transcribe with {}?", "Transcrire avec {} ?", purpose.name(service)),
            Purpose::Speak => tr_format!("Read aloud with {}?", "Lire à voix haute avec {} ?", purpose.name(service)),
        } }.into();
        let disclosure: SharedString = purpose.disclosure(service).into();
        let confirm = match (active, held && !typed) {
            (true, _) => tr("Save the key", "Enregistrer la clé").to_owned(),
            (false, true) => tr_format!("Use {}", "Utiliser {}", purpose.name(service)),
            (false, false) => tr("Save and turn on", "Enregistrer et activer").to_owned(),
        };
        let page = service.keys_page();
        let code = self.signing_in.is_some();
        let card = cx.entity().downgrade();
        div().id("voice-key-card").role(Role::Group).aria_label(title.clone())
            // Échap ferme la carte, pas les réglages : une clé collée ne se perd pas avec la page.
            .key_context("AgentsSettingsEditor")
            .on_key_down(on_escape(move |_, cx| { let _ = card.update(cx, |this, cx| if !this.busy { cx.emit(Closed) }); }))
            .px(px(14.0)).py(px(12.0)).flex().flex_col().gap(px(10.0)).text_role(typography::DESCRIPTION, cx)
            .child(div().text_role(typography::ROW_TITLE, cx).text_color(t.fg).child(title))
            .child(div().id("voice-key-disclosure").role(Role::Note).aria_label(disclosure.clone()).text_color(t.fg).child(disclosure).test_support())
            .when(service == Service::Openrouter, |d| d.child(if code {
                div().flex().items_center().gap(px(8.0)).child(field(&self.code, window, cx).flex_1())
                    .child(Button::new("voice-key-code").tone(Tone::Raised).label(tr("Finish", "Terminer")).disabled(self.busy || self.code.read(cx).value().trim().is_empty()).on_click(cx.listener(|this, _, _, cx| this.finish_sign_in(cx))))
            } else {
                div().flex().items_center().gap(px(8.0)).text_color(t.fg_muted)
                    .child(Button::new("voice-key-sign-in").label(tr("Sign in with OpenRouter", "Se connecter avec OpenRouter")).disabled(self.busy).on_click(cx.listener(|this, _, _, cx| this.sign_in(cx))))
                    .child(tr("or paste a key", "ou colle une clé"))
            }))
            .child(field(&self.key, window, cx).w_full())
            .child(div().flex().flex_wrap().items_center().gap(px(8.0)).text_color(t.fg_muted)
                .child(tr("Kept in the keychain of this Mac.", "Gardée dans le trousseau de ce Mac."))
                .child(Button::new("voice-key-page").tone(Tone::Ghost).label(tr("Create a key", "Créer une clé")).on_click(move |_, _, cx: &mut App| cx.open_url(page)))
                .child(div().flex_1())
                .child(Button::new("voice-key-cancel").tone(Tone::Ghost).label(tr("Cancel", "Annuler")).disabled(self.busy).on_click(cx.listener(|_, _, _, cx| cx.emit(Closed))))
                .child(Button::new("voice-key-save").tone(Tone::Raised).label(confirm).disabled(self.busy || (!typed && (active || !held))).on_click(cx.listener(|this, _, w, cx| this.submit(w, cx)))))
            .children(self.refused.clone().map(|why| div().id("voice-key-refused").role(Role::Alert).aria_label(why.clone()).text_color(t.diag_error).child(why)))
    }
}
