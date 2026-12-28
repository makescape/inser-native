//! Page « Voix » (DEV-INS-309) : le modèle d'écoute, le micro, la langue et le dictionnaire de la
//! dictée. Tout est local ; la page n'ouvre jamais le micro.
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString, Styled as _,
    Subscription, Window, div, px,
};
use inser_agents_ui::thread::dictation::{self, Chosen, MICROPHONE_PRIVACY, Voice, VoiceSettings};
use inser_agents_ui::widgets::settings_ui::{Button, FieldSelect, SelectOption, Tone, field, group, page_head, row, row_icon_button, section, toggle_named};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt as _;
use inser_ui::primitives::Lucide;
use inser_ui::typography::{self, Typography as _};
use inser_voice::protocol::Access;
use inser_voice::text::parse_term;

use crate::controls::{setting_row_with_layout, stacked_controls};

pub struct VoicePage {
    voice: Option<Entity<Voice>>,
    term: Entity<InputState>,
    refused: bool,
    _subscriptions: Vec<Subscription>,
}

/// Le nom d'une langue, dans cette langue.
pub fn language_name(code: &str) -> &str {
    match code {
        "bg" => "Български", "cs" => "Čeština", "da" => "Dansk", "de" => "Deutsch", "el" => "Ελληνικά",
        "en" => "English", "es" => "Español", "et" => "Eesti", "fi" => "Suomi", "fr" => "Français",
        "hr" => "Hrvatski", "hu" => "Magyar", "it" => "Italiano", "lt" => "Lietuvių", "lv" => "Latviešu",
        "mt" => "Malti", "nl" => "Nederlands", "pl" => "Polski", "pt" => "Português", "ro" => "Română",
        "ru" => "Русский", "sk" => "Slovenčina", "sl" => "Slovenščina", "sv" => "Svenska", "uk" => "Українська",
        other => other,
    }
}

impl VoicePage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let voice = dictation::voice(cx);
        let term = cx.new(|cx| InputState::new(window, cx).placeholder(tr("API REST = a p i rest, app rest", "API REST = appli rest, après-reste")));
        let mut subscriptions = vec![cx.subscribe_in(&term, window, |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::PressEnter { .. } => this.add(window, cx),
            InputEvent::Change => {
                this.refused = false;
                cx.notify();
            }
            _ => {}
        })];
        if let Some(voice) = &voice {
            subscriptions.push(cx.observe(voice, |_, _, cx| cx.notify()));
            // Sans modèle, rien ne sert de lancer le programme d'écoute.
            voice.update(cx, |v, cx| if v.installed() { v.read_microphones(cx) });
        }
        Self { voice, term, refused: false, _subscriptions: subscriptions }
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(voice) = self.voice.clone() else { return };
        let typed = self.term.read(cx).value();
        if typed.trim().is_empty() { return }
        let Some(term) = parse_term(&typed) else {
            self.refused = true;
            return cx.notify();
        };
        voice.update(cx, |v, cx| v.edit(|s| {
            // Le même terme : ses variantes sont remplacées, sa place gardée.
            match s.terms.iter_mut().find(|t| t.term.to_lowercase() == term.term.to_lowercase()) {
                Some(known) => *known = term,
                None => s.terms.push(term),
            }
        }, cx));
        if !voice.read(cx).save_failed() { self.term.update(cx, |s, cx| s.set_value("", window, cx)); }
        cx.notify();
    }

    fn model_row(&self, voice: &Entity<Voice>, cx: &mut Context<Self>) -> AnyElement {
        let v = voice.read(cx);
        let (model, installed, downloading) = (v.model(), v.installed(), v.downloading());
        let size = model.megabytes();
        let state: SharedString = match downloading {
            Some((_, true)) => tr("Checking the file…", "Vérification du fichier…").into(),
            Some((percent, _)) => tr_format!("{percent}% of {size} MB", "{percent} % de {size} Mo").into(),
            None if installed => tr_format!("Installed · {size} MB · 25 languages", "Installé · {size} Mo · 25 langues").into(),
            None if v.refused().is_some() => dictation::download_text(v.refused().unwrap()).into(),
            None if v.kept() > 0 => tr_format!("{size} MB · {}% already received", "{size} Mo · {} % déjà reçus", v.kept()).into(),
            None => tr_format!("{size} MB · 25 languages · not downloaded", "{size} Mo · 25 langues · pas encore téléchargé").into(),
        };
        let voice = voice.clone();
        let button = if downloading.is_some() {
            Button::new("voice-model-cancel").label(tr("Stop", "Arrêter")).on_click(move |_, _, cx| voice.update(cx, |v, _| v.cancel_download()))
        } else if installed {
            Button::new("voice-model-remove").tone(Tone::Danger).icon(Lucide::Trash).label(tr("Delete", "Supprimer")).on_click(move |_, _, cx| voice.update(cx, |v, cx| v.remove_model(cx)))
        } else {
            Button::new("voice-model-download").tone(Tone::Raised).icon(Lucide::Download)
                .label(if v.kept() > 0 { tr("Resume", "Reprendre") } else { tr("Download", "Télécharger") })
                .on_click(move |_, _, cx| voice.update(cx, |v, cx| v.download(None, cx)))
        };
        self.line("voice-model", model.name, state, false, |_| {}, button, false, false, cx)
    }

    #[allow(clippy::too_many_arguments)]
    fn line(&self, id: &str, label: &'static str, help: impl IntoElement, modified: bool, reset: impl Fn(&mut VoiceSettings) + 'static, control: impl IntoElement, last: bool, stacked: bool, cx: &App) -> AnyElement {
        let voice = self.voice.clone();
        div().px(px(14.0)).child(setting_row_with_layout(id, label, help, modified, Box::new(move |_, _, cx| {
            if let Some(voice) = &voice { voice.update(cx, |v, cx| v.edit(&reset, cx)) }
        }), control, last, stacked, cx)).into_any_element()
    }
}

impl Render for VoicePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let help = tr("Dictate your messages. Your voice is turned into text on this Mac and never leaves it.", "Dicte tes consignes. Ta voix devient du texte sur ce Mac et n'en sort jamais.");
        let head = page_head(tr("Voice", "Voix"), help, None, cx);
        let Some(voice) = self.voice.clone() else {
            return div().id("voice-page").child(head).child(tr("Dictation isn't available on this system yet.", "La dictée n'est pas encore disponible sur ce système."));
        };
        let stacked = stacked_controls(window.viewport_size().width, window.rem_size());
        let model = self.model_row(&voice, cx);
        let v = voice.read(cx);
        let s = v.settings().clone();

        let system = v.microphones.iter().find(|m| m.default).map(|m| m.name.clone());
        let mut devices = vec![SelectOption::new("", match system {
            Some(name) => tr_format!("System microphone ({name})", "Micro du système ({name})"),
            None => tr("System microphone", "Micro du système").into(),
        })];
        devices.extend(v.microphones.iter().map(|m| SelectOption::new(m.id.clone(), m.name.clone())));
        // Le micro choisi reste montré quand il est débranché : il reviendra.
        if let Some(m) = s.microphone.as_ref().filter(|m| !v.microphones.iter().any(|d| d.id == m.id)) {
            devices.push(SelectOption::new(m.id.clone(), tr_format!("{} (not connected)", "{} (débranché)", m.name)));
        }
        let blocked = v.access == Some(Access::Blocked);
        let microphone_help = if blocked {
            div().flex().flex_wrap().items_center().gap(px(8.0))
                .child(div().text_color(t.diag_warning).child(tr("macOS blocks the microphone for Inser Voice.", "macOS bloque le micro pour Inser Voice.")))
                .child(Button::new("voice-privacy").label(tr("Open macOS settings", "Ouvrir les réglages du Mac")).on_click(|_, _, cx| cx.open_url(MICROPHONE_PRIVACY)))
        } else {
            div().child(tr("Used only while you dictate. If it is unplugged, the system microphone takes over.", "Utilisé seulement pendant la dictée. S'il est débranché, le micro du système prend le relais."))
        };
        let pick_device = voice.clone();
        let device = FieldSelect::new("voice-microphone", devices, Some(s.microphone.as_ref().map_or_else(SharedString::default, |m| m.id.clone().into())), move |id, _, cx| {
            pick_device.update(cx, |v, cx| {
                let name = v.microphones.iter().find(|m| m.id == id.as_ref()).map(|m| m.name.clone());
                v.edit(|s| {
                    if id.is_empty() { s.microphone = None } else if let Some(name) = name { s.microphone = Some(Chosen { id: id.to_string(), name }) }
                }, cx)
            })
        }).name(tr("Microphone", "Micro")).width(px(260.0));

        let mut languages = vec![SelectOption::new("", tr("Detect automatically", "Reconnaître automatiquement"))];
        let mut codes = v.model().languages.to_vec();
        codes.sort_by_key(|c| language_name(c).to_lowercase());
        languages.extend(codes.into_iter().map(|c| SelectOption::new(c, language_name(c).to_owned())));
        let pick_language = voice.clone();
        let language = FieldSelect::new("voice-language", languages, Some(s.language.clone().unwrap_or_default().into()), move |code, _, cx| {
            pick_language.update(cx, |v, cx| v.edit(|s| s.language = (!code.is_empty()).then(|| code.to_string()), cx))
        }).name(tr("Language", "Langue")).width(px(260.0));

        let switch = |id: &'static str, name: &'static str, on: bool, set: fn(&mut VoiceSettings, bool)| {
            let voice = voice.clone();
            toggle_named(id, name, on, false, None, move |on, _, cx| voice.update(cx, |v, cx| v.edit(|s| set(s, on), cx)), cx)
        };
        let (silence, hesitations) = (tr("Skip silences", "Ignorer les silences"), tr("Remove hesitations", "Retirer les hésitations"));
        let listening = group([
            model,
            self.line("voice-device", tr("Microphone", "Micro"), microphone_help, s.microphone.is_some(), |s| s.microphone = None, device, false, stacked, cx),
            self.line("voice-spoken", tr("Language", "Langue"), tr("Choose it if short sentences come out in another language.", "Choisis-la si des phrases courtes sortent dans une autre langue."), s.language.is_some(), |s| s.language = None, language, false, stacked, cx),
            self.line("voice-silence", silence, tr("Silence and background noise are not transcribed.", "Les blancs et le bruit de fond ne sont pas transcrits."), !s.skip_silence, |s| s.skip_silence = true, switch("voice-silence-toggle", silence, s.skip_silence, |s, on| s.skip_silence = on), false, false, cx),
            self.line("voice-hesitations", hesitations, tr("“Um” and “uh” stay out of your draft.", "« Euh » et « hum » restent hors du brouillon."), !s.skip_hesitations, |s| s.skip_hesitations = true, switch("voice-hesitations-toggle", hesitations, s.skip_hesitations, |s, on| s.skip_hesitations = on), true, false, cx),
        ], cx);

        let mut words: Vec<AnyElement> = s.terms.iter().enumerate().map(|(i, term)| {
            let (voice, gone) = (voice.clone(), term.term.clone());
            row().px(px(14.0)).py(px(8.0)).flex().items_center().gap(px(12.0))
                .child(div().flex_1().min_w_0()
                    .child(div().text_role(typography::ROW_TITLE, cx).text_color(t.fg).child(term.term.clone()))
                    .when(!term.heard.is_empty(), |d| d.child(div().text_role(typography::DESCRIPTION, cx).text_color(t.fg_muted)
                        .child(tr_format!("instead of: {}", "à la place de : {}", term.heard.join(", "))))))
                .child(row_icon_button(("voice-term-remove", i), Lucide::Trash, tr_format!("Remove {gone}", "Retirer {gone}"), false, move |_, _, cx| {
                    voice.update(cx, |v, cx| v.edit(|s| s.terms.retain(|t| t.term != gone), cx))
                }, cx))
                .into_any_element()
        }).collect();
        words.push(div().px(px(14.0)).py(px(10.0)).flex().items_center().gap(px(8.0))
            .child(field(&self.term, window, cx).flex_1())
            .child(Button::new("voice-term-add").icon(Lucide::Plus).label(tr("Add", "Ajouter")).on_click(cx.listener(|this, _, w, cx| this.add(w, cx))))
            .into_any_element());
        let dictionary = div().child(group(words, cx)).child(div().mt(px(8.0)).mx(px(2.0)).text_role(typography::DESCRIPTION, cx)
            .text_color(if self.refused { t.diag_warning } else { t.fg_muted })
            .child(if self.refused {
                tr("Write a term of at most 50 characters.", "Écris un terme de 50 caractères au plus.")
            } else {
                tr("The model expects these terms. After “=”, write what it hears instead: it is replaced every time.", "Le modèle s'attend à ces termes. Après « = », écris ce qu'il entend à la place : ce sera remplacé à chaque fois.")
            }));

        div()
            .id("voice-page")
            .child(head)
            .when(v.save_failed(), |d| d.child(div().mb(px(12.0)).text_color(t.diag_warning).child(tr("This choice couldn't be saved. Check the free space on your disk.", "Ce choix n'a pas pu être enregistré. Vérifie la place libre sur ton disque."))))
            .child(section("voice-listening", tr("Dictation", "Dictée"), None, true, listening, cx))
            .child(section("voice-dictionary", tr("Your dictionary", "Ton dictionnaire"), None, false, dictionary, cx))
    }
}
