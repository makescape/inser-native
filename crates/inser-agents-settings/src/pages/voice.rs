//! Page « Voix » (DEV-INS-309) : tout ce qui règle la dictée. Mêmes réglages que T3 Code. La page
//! n'ouvre le micro que si tu essaies le micro ou un modèle.
mod cleaning;
mod dictionary;
mod key;
mod listening;
mod microphone;
mod models;
mod reading;
mod speaking;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString, Styled as _, Subscription, Window, div, px,
};
use inser_agents::store::AgentsStore;
use inser_agents_ui::thread::dictation::settings::{AUTO, CPU, Reader, project_key};
use inser_agents_ui::thread::dictation::{self, MICROPHONE_PRIVACY, Memory, ShortcutMode, Transcriber, Unload, Voice, VoiceSettings};
use inser_agents_ui::widgets::settings_ui::{Button, FieldSelect, SelectOption, Tone, group, page_head, row_icon_button, section, tag, toggle_named};
use inser_core::i18n::{is_fr, tr};
use inser_core::tr_format;
use inser_ui::TokensExt as _;
use inser_ui::primitives::Lucide;
use inser_ui::typography::{self, Typography as _};
use inser_voice::choice::Place;
use inser_voice::protocol::{Access, SYSTEM_MICROPHONE, first_connected};
use inser_voice::service::Service;

use crate::controls::{setting_row_with_layout, stacked_controls};
use dictionary::DictionaryEditor;
use key::{Closed, KeyCard, Purpose};
use microphone::MicrophoneTrial;
use models::ModelBrowser;
use speaking::VoiceBrowser;

/// Le nom d'une langue, dans celle d'Inser.
pub fn language_name(code: &str) -> &str {
    let (en, fr) = inser_voice::language::names(code);
    if is_fr() { fr } else { en }
}

struct Page {
    voice: Entity<Voice>,
    own: Entity<DictionaryEditor>,
    of_project: Entity<DictionaryEditor>,
    trial: Entity<MicrophoneTrial>,
    models: Entity<ModelBrowser>,
    /// Les voix locales, là où elles peuvent parler.
    speakers: Option<Entity<VoiceBrowser>>,
    clean_up: cleaning::CleanUpFields,
    /// La clé du projet dont le dictionnaire est ouvert.
    project: Option<SharedString>,
    /// Le service à confirmer, ou dont la clé se change.
    card: Option<(Entity<KeyCard>, Subscription)>,
}

pub struct VoicePage { page: Option<Page>, focus: FocusHandle, _subscriptions: Vec<Subscription> }

fn unload_text(unload: Unload) -> &'static str {
    match unload {
        Unload::Never => tr("Never", "Jamais"),
        Unload::Immediately => tr("Immediately", "Aussitôt"),
        Unload::Min2 => tr("After 2 minutes", "Après 2 minutes"),
        Unload::Min5 => tr("After 5 minutes", "Après 5 minutes"),
        Unload::Min10 => tr("After 10 minutes", "Après 10 minutes"),
        Unload::Min15 => tr("After 15 minutes", "Après 15 minutes"),
        Unload::Hour1 => tr("After 1 hour", "Après 1 heure"),
    }
}

/// Une liste dont chaque choix porte sa valeur.
fn select<T: Copy + PartialEq + 'static>(id: &'static str, name: &'static str, options: Vec<(T, &'static str)>, now: T, voice: &Entity<Voice>, set: fn(&mut VoiceSettings, T)) -> FieldSelect {
    let voice = voice.clone();
    let values: Vec<T> = options.iter().map(|o| o.0).collect();
    let at = values.iter().position(|v| *v == now).map(|i| SharedString::from(i.to_string()));
    let shown = options.iter().enumerate().map(|(i, o)| SelectOption::new(i.to_string(), o.1)).collect();
    FieldSelect::new(id, shown, at, move |i, _, cx| {
        let Some(value) = i.parse::<usize>().ok().and_then(|i| values.get(i)).copied() else { return };
        voice.update(cx, |v, cx| v.edit(|s| set(s, value), cx))
    }).name(name).width(px(260.0))
}

struct Line<'a> { voice: &'a Entity<Voice>, stacked: bool }

impl Line<'_> {
    #[allow(clippy::too_many_arguments)]
    fn draw(&self, id: &str, label: &'static str, help: impl IntoElement, modified: bool, reset: impl Fn(&mut VoiceSettings) + 'static, control: impl IntoElement, wide: bool, cx: &App) -> AnyElement {
        let voice = self.voice.clone();
        div().px(px(14.0)).child(setting_row_with_layout(id, label, help, modified, Box::new(move |_, _, cx| voice.update(cx, |v, cx| v.edit(&reset, cx))), control, true, wide && self.stacked, cx)).into_any_element()
    }

    fn switch(&self, id: &'static str, label: &'static str, help: &'static str, now: (bool, bool), set: fn(&mut VoiceSettings, bool), cx: &App) -> AnyElement {
        self.switch_if(id, label, help, now, true, set, cx)
    }

    #[allow(clippy::too_many_arguments)]
    fn switch_if(&self, id: &'static str, label: &'static str, help: impl IntoElement, (on, usual): (bool, bool), offered: bool, set: fn(&mut VoiceSettings, bool), cx: &App) -> AnyElement {
        let voice = self.voice.clone();
        let control = toggle_named(format!("{id}-toggle"), label, on, !offered, None, move |on, _, cx| voice.update(cx, |v, cx| v.edit(|s| set(s, on), cx)), cx);
        self.draw(id, label, help, on != usual, move |s| set(s, usual), control, false, cx)
    }
}

impl VoicePage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let Some(voice) = dictation::voice(cx) else { return Self { page: None, focus: cx.focus_handle(), _subscriptions: vec![] } };
        let subscriptions = vec![
            cx.observe(&voice, |_, _, cx| cx.notify()),
            // Une clé enregistrée ou un modèle supprimé emporte le contrôle qui tenait le clavier :
            // la page le reprend, sinon Échap et les raccourcis n'atteindraient plus rien.
            cx.on_focus_lost(window, |this, window, cx| if window.focus_lost_restore_target(cx).as_ref() == Some(&this.focus) { window.focus(&this.focus, cx) }),
            // Quitter la page ferme le micro d'un essai.
            cx.on_release({
                let voice = voice.clone();
                move |_, cx| {
                    voice.update(cx, |v, cx| v.leave(cx));
                    reading::leave(cx);
                }
            }),
        ];
        voice.update(cx, |v, cx| {
            // Sans modèle ni service, les micros ne servent pas encore.
            if v.installed() || v.settings().transcriber != Transcriber::ThisComputer { v.read_microphones(cx) }
            v.read_apple(cx);
        });
        let page = Page {
            own: cx.new(|cx| DictionaryEditor::new(voice.clone(), window, cx)),
            of_project: cx.new(|cx| DictionaryEditor::new(voice.clone(), window, cx)),
            trial: cx.new(|cx| MicrophoneTrial::new(voice.clone(), cx)),
            models: cx.new(|cx| ModelBrowser::new(voice.clone(), window, cx)),
            speakers: inser_agents_ui::thread::reading::reading(cx).filter(|r| r.read(cx).offers_more()).map(|r| cx.new(|cx| VoiceBrowser::new(voice.clone(), r, window, cx))),
            clean_up: cleaning::CleanUpFields::new(&voice, window, cx),
            voice,
            project: None,
            card: None,
        };
        Self { page: Some(page), focus: cx.focus_handle(), _subscriptions: subscriptions }
    }

    /// Ouvre la carte d'un service : ce qui lui est envoyé, et sa clé.
    fn open_card(&mut self, service: Service, purpose: Purpose, window: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = &mut self.page else { return };
        let voice = page.voice.clone();
        let card = cx.new(|cx| KeyCard::new(voice, service, purpose, window, cx));
        let closed = cx.subscribe(&card, |this, card, _: &Closed, cx| {
            let service = card.read(cx).service;
            let Some(page) = &mut this.page else { return };
            page.card = None;
            // Une nouvelle clé donne d'autres voix.
            if page.voice.read(cx).settings().read_aloud.with.service() == Some(service) && let Some(reading) = inser_agents_ui::thread::reading::reading(cx) {
                reading.update(cx, |r, cx| r.read_catalog(service, true, cx));
            }
            cx.notify();
        });
        page.card = Some((card, closed));
        cx.notify();
    }

    /// Un service se confirme d'abord ; le reste change aussitôt.
    fn choose_transcriber(&mut self, chosen: Transcriber, window: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = &mut self.page else { return };
        match chosen.service().filter(|_| page.voice.read(cx).settings().transcriber != chosen) {
            Some(service) => self.open_card(service, Purpose::Listen, window, cx),
            None => {
                page.card = None;
                page.voice.update(cx, |v, cx| v.edit(|s| s.transcriber = chosen, cx));
                cx.notify();
            }
        }
    }

    fn choose_reader(&mut self, chosen: Reader, window: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = &mut self.page else { return };
        let now = page.voice.read(cx).settings().read_aloud.with;
        match chosen.service().filter(|_| now != chosen) {
            Some(service) => self.open_card(service, Purpose::Speak, window, cx),
            None => {
                page.card = None;
                page.voice.update(cx, |v, cx| v.edit(|s| {
                    // Un modèle et une voix n'existent que chez qui les donne ; désactiver les garde.
                    if chosen != Reader::Off && chosen != now && now != Reader::Off { (s.read_aloud.model, s.read_aloud.voice) = (None, None) }
                    s.read_aloud.with = chosen;
                }, cx));
                cx.notify();
            }
        }
    }

    fn show_project(&mut self, project: &SharedString, cx: &mut Context<Self>) {
        let Some(page) = &mut self.page else { return };
        page.project = Some(project.clone());
        page.of_project.update(cx, |d, cx| d.show_project(project.to_string(), cx));
        cx.notify();
    }
}

/// Le modèle utilisé, en une ligne.
fn model_line(line: &Line, cx: &App) -> AnyElement {
    let voice = line.voice.clone();
    let v = voice.read(cx);
    let model = v.model();
    let size = model.megabytes();
    let state = match (v.place(model), v.downloading()) {
        (Place::Downloading, Some((_, true))) => tr("Checking the file…", "Vérification du fichier…").to_owned(),
        (Place::Downloading, Some((percent, _))) => tr_format!("{percent}% downloaded", "{percent} % téléchargés"),
        (Place::Active, _) => tr("Ready", "Prêt").into(),
        _ => match (v.refused(model), v.kept(model)) {
            (Some(why), _) => dictation::download_text(why).into(),
            (None, kept) if kept > 0 => tr_format!("{kept}% already received", "{kept} % déjà reçus"),
            _ => tr("Not downloaded yet", "Pas encore téléchargé").into(),
        },
    };
    let act = move |f: fn(&mut Voice, &mut Context<Voice>)| move |_: &gpui_kit::ClickEvent, _: &mut Window, cx: &mut App| voice.update(cx, f);
    let button = match v.place(model) {
        Place::Downloading => Some(Button::new("voice-model-cancel").label(tr("Stop", "Arrêter")).on_click(act(|v, _| v.cancel_download()))),
        Place::Active => None,
        _ => Some(Button::new("voice-model-download").tone(Tone::Raised).icon(Lucide::Download).disabled(v.downloading().is_some() || v.adopting())
            .label(if v.kept(model) > 0 { tr("Resume", "Reprendre") } else { tr("Download", "Télécharger") })
            .on_click(act(|v, cx| v.download(v.model(), None, cx)))),
    };
    line.draw("voice-model", tr("Model", "Modèle"), SharedString::from(tr_format!("{} · {size} MB · {state}", "{} · {size} Mo · {state}", model.name)), false, |_| {}, div().children(button), false, cx)
}

fn language_line(line: &Line, cx: &App) -> AnyElement {
    let v = line.voice.read(cx);
    let (model, now) = (v.model(), v.settings().language.clone());
    let help = if model.languages.len() == 1 { tr_format!("{} understands one language.", "{} ne comprend qu'une langue.", model.name) }
        else if model.supports_language_detection { tr_format!("{} detects the language. Choose it if short sentences come out in another one.", "{} reconnaît la langue. Choisis-la si des phrases courtes sortent dans une autre.", model.name) }
        else { tr_format!("{} doesn't detect the language: choose yours.", "{} ne reconnaît pas la langue : choisis la tienne.", model.name) };
    let mut codes: Vec<&str> = model.languages.iter().map(String::as_str).collect();
    codes.sort_by_key(|c| language_name(c).to_lowercase());
    let mut options = vec![];
    if model.supports_language_detection && codes.len() > 1 { options.push(SelectOption::new("", tr("Detect automatically", "Reconnaître automatiquement"))) }
    options.extend(codes.iter().map(|c| SelectOption::new(c.to_string(), language_name(c).to_owned())));
    let shown = inser_voice::choice::effective_language(model, now.as_deref()).unwrap_or_default().to_owned();
    let voice = line.voice.clone();
    let control = FieldSelect::new("voice-language", options, Some(shown.into()), move |code, _, cx| {
        voice.update(cx, |v, cx| v.edit(|s| s.language = (!code.is_empty()).then(|| code.to_string()), cx))
    }).name(tr("Language", "Langue")).disabled(codes.len() == 1).width(px(260.0));
    line.draw("voice-spoken", tr("Language", "Langue"), SharedString::from(help), now.is_some(), |s| s.language = None, control, true, cx)
}

fn microphones(line: &Line, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    let voice = line.voice;
    let v = voice.read(cx);
    let order = v.settings().order();
    let ids: Vec<String> = order.iter().map(|m| m.id.clone()).collect();
    let used = first_connected(&ids, &v.microphones).unwrap_or(SYSTEM_MICROPHONE).to_owned();
    // Avant sa première réponse, le programme n'a rien dit de ce qui est branché.
    let known = v.access.is_some();
    let count = order.len();
    let rows: Vec<AnyElement> = order.into_iter().enumerate().map(|(i, m)| {
        let system = m.id == SYSTEM_MICROPHONE;
        let name = if system {
            v.microphones.iter().find(|m| m.default).map_or_else(|| tr("System microphone", "Micro du système").into(), |m| tr_format!("System microphone ({})", "Micro du système ({})", m.name))
        } else { m.name.clone() };
        let gone = known && !system && !v.microphones.iter().any(|c| c.id == m.id);
        let act = |f: fn(&mut VoiceSettings, &str)| {
            let (voice, id) = (voice.clone(), m.id.clone());
            move |_: &gpui_kit::ClickEvent, _: &mut Window, cx: &mut App| voice.update(cx, |v, cx| v.edit(|s| f(s, &id), cx))
        };
        div().flex().items_center().gap(px(8.0)).min_h(px(36.0)).pl(px(12.0)).pr(px(6.0))
            .when(i > 0, |d| d.border_t_1().border_color(t.group_line))
            .child(div().w(px(14.0)).flex_none().text_color(t.fg_faint).child((i + 1).to_string()))
            .child(div().flex_1().min_w_0().truncate().text_color(if gone { t.fg_muted } else { t.fg }).child(name.clone()))
            .when(m.id == used, |d| d.child(tag(tr("In use", "Utilisé"), cx)))
            .when(gone, |d| d.child(div().flex_none().text_color(t.fg_faint).child(tr("Not connected", "Débranché"))))
            .child(row_icon_button(("voice-microphone-up", i), Lucide::ArrowUp, tr_format!("Move {name} up", "Monter {name}"), i == 0, act(|s, id| s.move_microphone(id, true)), cx))
            .child(row_icon_button(("voice-microphone-down", i), Lucide::ArrowDown, tr_format!("Move {name} down", "Descendre {name}"), i + 1 == count, act(|s, id| s.move_microphone(id, false)), cx))
            .child(if system { div().size(px(24.0)).flex_none().into_any_element() } else {
                row_icon_button(("voice-microphone-forget", i), Lucide::X, tr_format!("Forget {name}", "Oublier {name}"), false, act(|s, id| s.microphones.retain(|m| m.id != id)), cx)
            })
            .into_any_element()
    }).collect();
    let refresh = {
        let voice = voice.clone();
        row_icon_button("voice-microphones-refresh", Lucide::RefreshCw, tr("Look for microphones again", "Chercher à nouveau les micros"), false, move |_, _, cx| voice.update(cx, |v, cx| v.read_microphones(cx)), cx)
    };
    div().px(px(14.0)).py(px(12.0))
        .child(div().flex().items_center().gap(px(24.0))
            .child(div().flex_1().min_w_0()
                .child(div().text_role(typography::ROW_TITLE, cx).text_color(t.fg).child(tr("Microphone", "Micro")))
                .child(div().mt(px(2.0)).text_role(typography::DESCRIPTION, cx).text_color(t.fg_muted).child(tr("Dictation uses the first connected microphone in this list.", "La dictée prend le premier micro branché de cette liste."))))
            .child(refresh))
        .when(v.access == Some(Access::Blocked), |d| d.child(div().mt(px(8.0)).flex().flex_wrap().items_center().gap(px(8.0)).text_role(typography::DESCRIPTION, cx)
            .child(div().text_color(t.diag_warning).child(tr("macOS blocks the microphone for Inser Voice.", "macOS bloque le micro pour Inser Voice.")))
            .child(Button::new("voice-privacy").label(tr("Open macOS settings", "Ouvrir les réglages du Mac")).on_click(|_, _, cx| cx.open_url(MICROPHONE_PRIVACY)))))
        .child(div().mt(px(10.0)).rounded(px(8.0)).border_1().border_color(t.group_line).text_role(typography::DESCRIPTION, cx).children(rows))
        .into_any_element()
}

fn hardware_line(line: &Line, cx: &App) -> AnyElement {
    let v = line.voice.read(cx);
    let now = v.settings().hardware.clone();
    let mut options = vec![SelectOption::new(AUTO, tr("Automatic", "Automatique")), SelectOption::new(CPU, tr("Processor", "Processeur"))];
    options.extend(v.cards.iter().map(|c| SelectOption::new(format!("gpu:{}", c.id), tr_format!("Graphics: {}", "Carte graphique : {}", c.name))));
    // Une carte absente reste montrée : c'est elle qui empêche de dicter.
    if !options.iter().any(|o| o.value == now) { options.push(SelectOption::new(now.clone(), tr("Missing graphics card", "Carte graphique absente"))) }
    let voice = line.voice.clone();
    let control = FieldSelect::new("voice-hardware-choice", options, Some(now.clone().into()), move |id, _, cx| voice.update(cx, |v, cx| v.use_hardware(id.to_string(), cx)))
        .name(tr("Hardware", "Matériel")).disabled(v.busy()).width(px(260.0));
    line.draw("voice-hardware", tr("Hardware", "Matériel"), tr("Automatic uses the graphics card when there is one.", "Automatique utilise la carte graphique quand il y en a une."), now != AUTO, |s| s.hardware = AUTO.into(), control, true, cx)
}

fn memory_line(line: &Line, cx: &App) -> AnyElement {
    let voice = line.voice.clone();
    let v = voice.read(cx);
    let (memory, busy) = (v.memory(), v.busy());
    let help = match memory {
        Memory::Loaded if busy => tr("The model is working.", "Le modèle travaille."),
        Memory::Loaded => tr("The model is loaded. It comes back by itself at your next dictation.", "Le modèle est chargé. Il reviendra seul à ta prochaine dictée."),
        Memory::Loading => tr("The model is loading.", "Le modèle se charge."),
        Memory::Empty => tr("No model is loaded.", "Aucun modèle n'est chargé."),
    };
    let button = Button::new("voice-unload-now").label(tr("Free it now", "Libérer maintenant")).disabled(busy || memory != Memory::Loaded).on_click(move |_, _, cx| voice.update(cx, |v, cx| v.unload(cx)));
    line.draw("voice-memory", tr("Model memory", "Mémoire du modèle"), help, false, |_| {}, button, false, cx)
}

impl Render for VoicePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let help = self.page.as_ref().map_or_else(String::new, |p| listening::whereabouts(p.voice.read(cx).settings()));
        let head = page_head(tr("Voice", "Voix"), help, None, cx);
        let reader = inser_agents_ui::thread::reading::reading(cx);
        // Les voix d'un service se demandent une fois, à l'affichage de ses réglages.
        if let Some((r, service)) = reader.as_ref().zip(self.page.as_ref().and_then(|p| p.voice.read(cx).settings().read_aloud.with.service())) { r.update(cx, |r, cx| r.read_catalog(service, false, cx)) }
        let voices = reader.as_ref().map(|r| r.update(cx, |r, _| r.voices().to_vec())).unwrap_or_default();
        let Some(page) = &self.page else {
            return div().id("voice-page").child(head).child(tr("Dictation isn't available on this system yet.", "La dictée n'est pas encore disponible sur ce système."));
        };
        let line = Line { voice: &page.voice, stacked: stacked_controls(window.viewport_size().width, window.rem_size()) };
        let s = page.voice.read(cx).settings().clone();
        let on = s.transcriber != Transcriber::Off;
        // Ce qui ne règle que le modèle de ce Mac n'a pas de sens ailleurs.
        let ours = s.transcriber == Transcriber::ThisComputer;
        let this = cx.weak_entity();
        // Lire une liste ou demander une capacité ne redessine qu'à la réponse.
        page.voice.update(cx, |v, cx| {
            if s.transcriber == Transcriber::Openrouter && *v.listening_models() == dictation::Asked::Never { v.read_listening_models(cx) }
            if s.raw_audio {
                let engines: Vec<String> = AgentsStore::try_global(cx).map(|store| store.read(cx).engines.iter().map(|e| e.id.clone()).collect()).unwrap_or_default();
                v.ask_listeners(&engines, cx);
            }
        });
        let card = |purpose: Purpose, cx: &App| page.card.as_ref().filter(|(c, _)| c.read(cx).purpose == purpose).map(|(c, _)| c.clone());
        let cleaning = on.then(|| cleaning::rows(&line, &page.clean_up, &s.clean_up, window, cx));
        let v = page.voice.read(cx);
        let model = v.model();

        let asking = card(Purpose::Listen, cx);
        let pending = asking.as_ref().map(|c| c.read(cx).service).filter(|s| !Purpose::Listen.active(*s, v));
        let mut listening = vec![listening::transcriber_line(&line, pending, {
            let this = this.clone();
            move |chosen, w, cx| { let _ = this.update(cx, |this, cx| this.choose_transcriber(chosen, w, cx)); }
        }, cx)];
        if let Some(card) = asking { listening.push(card.into_any_element()) }
        else if let Some(service) = s.transcriber.service() {
            let this = this.clone();
            listening.push(listening::key_line("voice-key", &line, service, move |w, cx| { let _ = this.update(cx, |this, cx| this.open_card(service, Purpose::Listen, w, cx)); }, cx));
        }
        // Tant que rien n'est confirmé, les réglages de l'ancien choix n'éclaireraient que mal le nouveau.
        if pending.is_none() {
        if s.transcriber == Transcriber::Openrouter { listening.push(listening::openrouter_model_line(&line, cx)) }
        if ours { listening.extend([model_line(&line, cx), language_line(&line, cx)]) } else if on { listening.push(listening::heard_language_line(&line, cx)) }
        }
        listening.push(listening::sound_line(&line, cx));

        let modes = vec![(ShortcutMode::Auto, tr("Automatic", "Automatique")), (ShortcutMode::Hold, tr("Hold to talk", "Maintenir pour parler")), (ShortcutMode::Toggle, tr("Press to start and stop", "Appuyer pour commencer et finir"))];
        let mode = select("voice-shortcut-choice", tr("Dictation shortcut", "Raccourci de la dictée"), modes, s.shortcut, &page.voice, |s, v| s.shortcut = v);
        let mode_help = match s.shortcut {
            ShortcutMode::Auto => tr("A short press starts or stops. Held, it listens until you let go.", "Un appui bref commence ou termine. Maintenu, il écoute jusqu'à ce que tu relâches."),
            ShortcutMode::Hold => tr("It listens while you hold it.", "Il écoute tant que tu le maintiens."),
            ShortcutMode::Toggle => tr("One press starts, another stops.", "Un appui commence, un autre termine."),
        };
        let keys = inser_ui::keys::label("Ctrl+Shift+D");
        let input = vec![
            microphones(&line, cx),
            page.trial.clone().into_any_element(),
            line.draw("voice-shortcut", tr("Dictation shortcut", "Raccourci de la dictée"), SharedString::from(format!("{keys} · {mode_help}")), s.shortcut != ShortcutMode::default(), |s| s.shortcut = ShortcutMode::default(), mode, true, cx),
        ];

        let mut recognition = vec![];
        if ours && model.supports_translation {
            recognition.push(line.switch("voice-translate", tr("Translate to English", "Traduire en anglais"), tr("Speak another language, get English text.", "Parle une autre langue, obtiens un texte en anglais."), (s.translate, false), |s, on| s.translate = on, cx));
        }
        // OpenAI, OpenRouter, ElevenLabs et Apple s'occupent eux-mêmes des silences, sans qu'on en décide.
        let decides = ours || s.transcriber == Transcriber::Xai;
        let silence = if decides { tr("Silence and background noise are not transcribed.", "Les blancs et le bruit de fond ne sont pas transcrits.") } else { tr("What transcribes your voice handles silence itself.", "Ce qui transcrit ta voix s'occupe lui-même des silences.") };
        recognition.extend([
            line.switch_if("voice-silence", tr("Skip silences", "Ignorer les silences"), silence, (s.skip_silence, true), decides, |s, on| s.skip_silence = on, cx),
            line.switch("voice-hesitations", tr("Remove hesitations", "Retirer les hésitations"), tr("“Um” and “uh” stay out of your draft.", "« Euh » et « hum » restent hors du brouillon."), (s.skip_hesitations, true), |s, on| s.skip_hesitations = on, cx),
        ]);
        if ours {
        recognition.extend([
            line.switch("voice-live", tr("Transcribe while you speak", "Transcrire pendant que tu parles"), tr("Less waiting after a long dictation. The text still arrives when you stop.", "Moins d'attente après une longue dictée. Le texte arrive toujours quand tu termines."), (s.live, true), |s, on| s.live = on, cx),
            hardware_line(&line, cx),
        ]);
        let unload = select("voice-unload-choice", tr("Free the memory", "Libérer la mémoire"), Unload::ALL.map(|u| (u, unload_text(u))).to_vec(), s.unload, &page.voice, |s, v| s.unload = v);
        recognition.push(line.draw("voice-unload", tr("Free the memory", "Libérer la mémoire"), tr("How long the model stays loaded without dictation.", "Combien de temps le modèle reste chargé sans dictée."), s.unload != Unload::default(), |s| s.unload = Unload::default(), unload, true, cx));
        recognition.push(memory_line(&line, cx));
        }

        let reader = reader.map(|r| {
            let asking = card(Purpose::Speak, cx);
            let pending = asking.as_ref().map(|c| c.read(cx).service).filter(|s| !Purpose::Speak.active(*s, v));
            let mut rows = vec![reading::reader_line(&line, &r, pending, {
                let this = this.clone();
                move |chosen, w, cx| { let _ = this.update(cx, |this, cx| this.choose_reader(chosen, w, cx)); }
            }, cx)];
            if let Some(card) = asking { rows.push(card.into_any_element()) }
            else if let Some(service) = s.read_aloud.with.service() {
                let this = this.clone();
                rows.push(listening::key_line("voice-speak-key", &line, service, move |w, cx| { let _ = this.update(cx, |this, cx| this.open_card(service, Purpose::Speak, w, cx)); }, cx));
            }
            if pending.is_none() { rows.extend(reading::rows(&line, &r, &voices, &s.read_aloud, cx)) }
            rows
        });
        let reference = if v.tier() == inser_voice::choice::Tier::Cpu { tr("Measured by Handy on a reference processor, not on yours", "Mesures de Handy sur un processeur de référence, pas sur le tien") } else { tr("Measured by Handy on a reference graphics card, not on yours", "Mesures de Handy sur une carte graphique de référence, pas sur la tienne") };

        let mut projects: Vec<SelectOption> = AgentsStore::try_global(cx).map(|store| store.read(cx).known_repos(cx)).unwrap_or_default().into_iter()
            .map(|p| SelectOption::new(project_key(&p.path), p.name)).collect();
        // Le dictionnaire d'un projet retiré de la liste reste accessible.
        for key in s.project_terms.keys() {
            if !projects.iter().any(|p| p.value == key.as_str()) { projects.push(SelectOption::new(key.clone(), inser_agents::derive::repo_name(key))) }
        }
        let none = projects.is_empty();
        let project = FieldSelect::new("voice-project", projects, page.project.clone(), move |key, _, cx| { let _ = this.update(cx, |this, cx| this.show_project(key, cx)); })
            .name(tr("Project", "Projet")).placeholder(tr("Choose a project", "Choisir un projet")).disabled(none).width(px(260.0));
        let mut shared = vec![line.draw("voice-project-terms", tr("Project dictionary", "Dictionnaire d'un projet"), tr("Used only when you dictate in this project, before yours.", "Utilisé seulement quand tu dictes dans ce projet, avant le tien."), false, |_| {}, project, true, cx)];
        if page.project.is_some() { shared.push(page.of_project.clone().into_any_element()) }
        let own_help = tr("The model expects these terms. A variant is what it hears instead: it is replaced every time.", "Le modèle s'attend à ces termes. Une variante est ce qu'il entend à la place : elle est remplacée à chaque fois.");
        let mut own = vec![page.own.clone().into_any_element()];
        own.extend(shared);

        div()
            .id("voice-page")
            .track_focus(&self.focus)
            .child(head)
            .when(v.save_failed(), |d| d.child(div().mb(px(12.0)).text_color(t.diag_warning).child(tr("This choice couldn't be saved. Check the free space on your disk.", "Ce choix n'a pas pu être enregistré. Vérifie la place libre sur ton disque."))))
            .child(section("voice-listening", tr("Dictation", "Dictée"), None, true, group(listening, cx), cx))
            .child(section("voice-dictionary", tr("Your dictionary", "Ton dictionnaire"), None, false, div().child(group(own, cx)).child(div().mt(px(8.0)).mx(px(2.0)).text_role(typography::DESCRIPTION, cx).text_color(t.fg_muted).child(own_help)), cx))
            .child(section("voice-input", tr("Microphone and shortcut", "Micro et raccourci"), None, false, group(input, cx), cx))
            .when(on, |d| d.child(section("voice-recognition", tr("Recognition", "Reconnaissance"), None, false, group(recognition, cx), cx)))
            .children(cleaning.map(|rows| section("voice-cleaning", tr("Cleanup", "Nettoyage"), None, false, group(rows, cx), cx)))
            .children(reader.map(|rows| section("voice-reading", tr("Read aloud", "Lecture à voix haute"), None, false, group(rows, cx), cx)))
            .children(page.speakers.clone().filter(|_| s.read_aloud.with == Reader::Local).map(|speakers| section("voice-speakers-section", tr("Local voices", "Voix locales"), None, false, group([speakers.into_any_element()], cx), cx)))
            .when(ours, |d| d
                .child(section("voice-models-section", tr("Speech models", "Modèles d'écoute"), Some(div().child(reference).into_any_element()), false, group([page.models.clone().into_any_element()], cx), cx)))
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use futures::channel::mpsc::unbounded;
    use gpui_kit::{TestAppContext, VisualTestContext};
    use inser_agents::store::HarnessLink;
    use inser_agents_ui::thread::dictation::{Listener, TRIAL, Trial};
    use inser_agents_ui::thread::reading::{self as speaking, PREVIEW, Speaker, SystemVoice};
    use inser_voice::catalog::{DEFAULT, model};
    use inser_voice::protocol::{Card, Command, Event, Microphone, News};
    use inser_voice::store::Store;

    use super::*;

    #[derive(Default)]
    struct Orders(RefCell<Vec<Command>>);
    impl Listener for Orders {
        fn send(&self, command: &Command) -> Result<(), String> { self.0.borrow_mut().push(command.clone()); Ok(()) }
        fn stop(&self) {}
    }

    /// La page se dessine dans chaque état, et la quitter ferme le micro d'un essai.
    #[gpui_kit::test]
    fn dev_ins_309_la_page_suit_les_reglages_et_ferme_le_micro(cx: &mut TestAppContext) {
        crate::test_support::fresh(cx);
        let (dir, orders, (news, heard)) = (tempfile::tempdir().unwrap(), Rc::new(Orders::default()), unbounded());
        let usual = model(DEFAULT).unwrap();
        std::fs::File::create(dir.path().join(&usual.filename)).unwrap().set_len(usual.size).unwrap();
        cx.update(|cx| dictation::init(orders.clone(), heard, Store::new(dir.path()), None, cx));
        struct Quiet;
        impl Speaker for Quiet {
            fn voices(&self) -> Vec<SystemVoice> { vec![SystemVoice { id: "t".into(), name: "Thomas".into(), language: "fr-FR".into(), quality: 1 }] }
            fn speak(&self, _: u64, _: &str, _: Option<&str>, _: u16) {}
            fn pause(&self) {}
            fn resume(&self) {}
            fn stop(&self) {}
        }
        struct Silent;
        impl speaking::Narrator for Silent {
            fn send(&self, _: &inser_voice::mouth::Order) -> Result<(), String> { Ok(()) }
            fn stop(&self) {}
        }
        // Le harness connecté sait réécrire un texte, avec un seul moteur.
        cx.update(|cx| {
            speaking::init(Rc::new(Quiet), unbounded().1, cx);
            speaking::set_narrator(Rc::new(Silent), inser_voice::voices::Shelf::new(dir.path().join("speech")), cx);
            AgentsStore::global(cx).update(cx, |s, _| {
                (s.connected, s.link, s.rpc_protocol) = (true, HarnessLink::Ready, Some(4));
                s.harness_methods = Some(["harness_rewrite_text".to_owned()].into());
                s.session_protocols.rewrite_text_protocol = Some(1);
                s.engines = vec![serde_json::from_value(serde_json::json!({ "id": "claude", "name": "Claude Code", "provider": "claude", "providerName": "Anthropic", "enabled": true, "accounts": true, "logo": "claude", "isolation": "native" })).unwrap()];
                assert!(s.rewrite_offered());
            });
        });
        let voice = cx.read(|cx| dictation::voice(cx).unwrap());
        let mut page = None;
        let window = cx.update(|cx| gpui_kit::open_window(Default::default(), cx, |w, cx| {
            let made = cx.new(|cx| VoicePage::new(w, cx));
            page = Some(made.clone());
            made
        }).unwrap().0);
        assert_eq!(*orders.0.borrow(), [Command::Devices, Command::AppleLanguages], "la page ne fait que lire ce que ce Mac sait faire");
        let say = |event, cx: &mut TestAppContext| {
            news.unbounded_send(News::Said(event)).unwrap();
            cx.run_until_parked();
        };
        let draw = |cx: &mut TestAppContext| {
            let mut cx = VisualTestContext::from_window(window, cx);
            cx.update(|w, _| w.refresh());
            cx.run_until_parked();
        };
        let mic = |id: &str| Microphone { id: id.into(), name: id.into(), default: id == "mac" };
        for access in [Access::Unknown, Access::Blocked, Access::Granted] {
            say(Event::Devices { devices: vec![mic("mac"), mic("usb")], access, cards: vec![Card { id: "metal/0".into(), name: "M".into() }] }, cx);
            draw(cx);
        }
        say(Event::AppleLanguages { languages: vec!["fr-FR".into(), "fr-CA".into(), "en-US".into()] }, cx);
        for edit in [
            |s: &mut VoiceSettings| (s.transcriber, s.language) = (Transcriber::Apple, Some("fr".into())),
            |s: &mut VoiceSettings| (s.transcriber, s.raw_audio) = (Transcriber::Openai, true),
            |s: &mut VoiceSettings| (s.transcriber, s.raw_audio) = (Transcriber::Off, false),
            |s: &mut VoiceSettings| s.transcriber = Transcriber::ThisComputer,
            // Une carte et un modèle qui ne sont plus là, une langue qu'il ne connaît pas.
            |s: &mut VoiceSettings| (s.hardware, s.language) = ("gpu:partie".into(), Some("sw".into())),
            |s: &mut VoiceSettings| s.model = Some("retiré/du-catalogue".into()),
            |s: &mut VoiceSettings| s.model = inser_voice::catalog::models().iter().find(|m| m.name == "Whisper Tiny").map(|m| m.id.clone()),
            |s: &mut VoiceSettings| s.model = None,
            |s: &mut VoiceSettings| (s.clean_up.on, s.clean_up.custom) = (true, true),
            // Un moteur et un modèle qui ne sont plus là.
            |s: &mut VoiceSettings| (s.clean_up.engine, s.clean_up.model) = (Some("parti".into()), Some("ancien".into())),
            |s: &mut VoiceSettings| (s.read_aloud.with, s.read_aloud.voice) = (Reader::Local, Some("retirée".into())),
            |s: &mut VoiceSettings| (s.read_aloud.model, s.read_aloud.voice) = (Some("piper-lessac".into()), None),
            |s: &mut VoiceSettings| (s.read_aloud.with, s.read_aloud.voice) = (Reader::Elevenlabs, Some("retirée".into())),
            |s: &mut VoiceSettings| (s.read_aloud.with, s.read_aloud.voice) = (Reader::System, Some("retirée".into())),
        ] {
            voice.update(cx, |v, cx| v.edit(edit, cx));
            draw(cx);
        }
        voice.update(cx, |v, cx| v.start_trial(cx));
        let Some(Command::Test { id, .. }) = orders.0.borrow().last().cloned() else { panic!() };
        for event in [Event::Listening { id }, Event::Level { id, value: 0.4 }, Event::Recorded { id, seconds: 3. }, Event::Playing { at: 1., on: true }] {
            say(event, cx);
            draw(cx);
        }
        voice.update(cx, |v, cx| v.start_trial(cx));
        assert!(matches!(cx.read(|cx| voice.read(cx).trial().cloned()), Some(Trial::Opening)));
        let speech = cx.read(|cx| speaking::reading(cx).unwrap());
        speech.update(cx, |r, cx| assert!(r.toggle("", PREVIEW, "Bonjour", window, cx)));
        draw(cx);
        window.update(cx, |_, w, _| w.remove_window()).unwrap();
        let left = page.take().unwrap().downgrade();
        cx.run_until_parked();
        // Une vue lâchée est libérée à la mise à jour suivante.
        cx.update(|_| {});
        assert!(left.upgrade().is_none());
        assert!(cx.read(|cx| voice.read(cx).trial().is_none()) && matches!(orders.0.borrow().last(), Some(Command::Cancel { .. })));
        assert!(cx.read(|cx| voice.read(cx).heard(TRIAL).is_none()));
        assert!(cx.read(|cx| speech.read(cx).state("", PREVIEW).is_none()), "l'aperçu se tait avec la page");
    }

    /// Un service ne s'active qu'une fois sa clé rangée ; la page dit d'abord où part la voix.
    #[gpui_kit::test]
    fn dev_ins_309_un_service_se_confirme_avec_sa_cle(cx: &mut TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        use inser_agents_ui::thread::dictation::{Passing, Vault, set_vault};
        crate::test_support::fresh(cx);
        let dir = tempfile::tempdir().unwrap();
        let vault = std::sync::Arc::new(Passing::default());
        cx.update(|cx| {
            dictation::init(Rc::new(Orders::default()), unbounded().1, Store::new(dir.path()), Some(dir.path().join("voice.json")), cx);
            set_vault(vault.clone(), cx);
        });
        let voice = cx.read(|cx| dictation::voice(cx).unwrap());
        let (page, cx) = cx.add_window_view(|w, cx| VoicePage::new(w, cx));
        let now = |cx: &mut VisualTestContext| voice.read_with(cx, |v, _| v.settings().transcriber);
        let card = |cx: &mut VisualTestContext| page.read_with(cx, |p, _| p.page.as_ref().unwrap().card.as_ref().map(|c| c.0.clone()));
        let choose = |chosen, cx: &mut VisualTestContext| { page.update_in(cx, |p, w, cx| p.choose_transcriber(chosen, w, cx)); cx.run_until_parked(); };
        choose(Transcriber::Openai, cx);
        assert!(card(cx).is_some() && now(cx) == Transcriber::ThisComputer, "rien ne change avant d'avoir confirmé");
        assert!(cx.update(|w, cx| { w.render_frame(cx); w.render_frame(cx); w.try_find("voice-key-disclosure").is_some() }), "où part la voix se lit avant de confirmer");
        choose(Transcriber::Off, cx);
        assert!(card(cx).is_none() && now(cx) == Transcriber::Off, "choisir autre chose referme la carte");

        choose(Transcriber::Openai, cx);
        // Le curseur est déjà dans le champ de la clé.
        cx.simulate_input("https://exemple.fr");
        cx.simulate_keystrokes("enter");
        assert!(card(cx).unwrap().read_with(cx, |c, _| c.refused().is_some()) && !vault.holds(Service::Openai));
        cx.simulate_keystrokes("cmd-a");
        cx.simulate_input("cle-d-essai");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert_eq!((now(cx), card(cx).is_none()), (Transcriber::Openai, true));
        cx.update(|w, cx| { w.render_frame(cx); w.render_frame(cx); });
        assert!(page.update_in(cx, |p, w, _| p.focus.is_focused(w)), "la page reprend le clavier que la carte tenait");
        assert_eq!(vault.read(Service::Openai).unwrap().unwrap().expose(), "cle-d-essai");
        assert!(!std::fs::read_to_string(dir.path().join("voice.json")).unwrap().contains("cle-d-essai"), "jamais dans les réglages");
        // Lire avec ce que donne un autre service passe par la même carte ; revenir au Mac, non.
        page.update_in(cx, |p, w, cx| p.choose_reader(Reader::Xai, w, cx));
        assert!(card(cx).unwrap().read_with(cx, |c, _| c.purpose == Purpose::Speak && c.service == Service::Xai));
        let reader = |cx: &mut VisualTestContext| voice.read_with(cx, |v, _| v.settings().read_aloud.with);
        assert_eq!(reader(cx), Reader::Off);
        page.update_in(cx, |p, w, cx| p.choose_reader(Reader::System, w, cx));
        assert!(card(cx).is_none() && reader(cx) == Reader::System);
        assert!(listening::whereabouts(&voice.read_with(cx, |v, _| v.settings().clone())).contains("OpenAI"));
    }
}
