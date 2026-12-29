//! La première dictée, en deux temps comme chez T3 Code : prendre un modèle d'écoute, puis choisir
//! le micro et parler. La fenêtre se ferme sans rien arrêter ; le micro d'une consigne la rouvre.
use super::*;

use gpui_kit::KeyDownEvent;
use gpui_kit::base::FocusTrapElement as _;
use inser_core::i18n::is_fr;
use inser_ui::TokensExt as _;
use inser_ui::typography::Typography as _;
use inser_ui::primitives::{dialog, dialog_description, dialog_title};
use inser_voice::protocol::{SYSTEM_MICROPHONE, first_connected};

use crate::widgets::modal_focus::ModalFocus;
use crate::widgets::settings_ui::{Button, FieldSelect, SelectOption, Tone, row_icon_button};

/// La consigne qui attend un modèle.
pub(super) struct Setup {
    pub draft: String,
    pub window: AnyWindowHandle,
    pub insert: Insert,
    /// Le modèle est là : il reste à choisir le micro.
    pub ready: bool,
}

impl Voice {
    pub(super) fn set_up(&mut self, draft: String, window: AnyWindowHandle, insert: Insert, cx: &mut Context<Self>) {
        self.setup = Some(Setup { draft, window, insert, ready: false });
        cx.notify();
        cx.refresh_windows();
    }

    pub(super) fn close_setup(&mut self, cx: &mut Context<Self>) -> Option<Setup> {
        let setup = self.setup.take()?;
        cx.notify();
        cx.refresh_windows();
        Some(setup)
    }

    fn setup_download(&mut self, cx: &mut Context<Self>) {
        let Some(asked) = self.setup.as_ref().map(|s| (s.draft.clone(), s.window)) else { return };
        self.download(self.model(), Some(asked), cx);
    }

    fn setup_dictate(&mut self, cx: &mut Context<Self>) {
        if let Some(s) = self.close_setup(cx) && self.dictation.is_none() { self.start(s.window, s.draft, s.insert, cx) }
    }
}

pub(super) struct SetupDialog { voice: Entity<Voice>, keys: Option<ModalFocus> }

impl SetupDialog {
    pub fn new(voice: Entity<Voice>, window: &mut Window, cx: &mut App) -> Self { Self { voice, keys: Some(ModalFocus::new(window, cx)) } }

    /// Rend le clavier à la consigne.
    pub fn closed(&mut self, window: &mut Window, cx: &mut App) {
        if let Some(keys) = self.keys.take() { keys.closed(window, cx) }
    }

    pub fn draw(&self, window: &mut Window, cx: &mut App) -> AnyElement {
        let Some(keys) = &self.keys else { return div().into_any_element() };
        let v = self.voice.read(cx);
        let ready = v.setup.as_ref().is_some_and(|s| s.ready);
        let fetching = v.downloading();
        keys.show((ready, fetching.is_some()), window, cx);
        let v = self.voice.read(cx);
        let t = *cx.tokens();
        let act = |f: fn(&mut Voice, &mut Context<Voice>)| {
            let voice = self.voice.clone();
            move |_: &gpui_kit::ClickEvent, _: &mut Window, cx: &mut App| voice.update(cx, f)
        };
        let settings = || act(|v, cx| {
            v.close_setup(cx);
            cx.defer(|cx| crate::main_command(None, cx, |s, cx| s.open_settings(Some(SettingsPage::Named(NamedPage::Voice)), cx)));
        });
        let line = |id: &'static str, role: Role, text: SharedString, color| div().id(id).role(role).aria_label(text.clone()).text_color(color).child(text).test_support();
        let mut body: Vec<AnyElement> = Vec::new();
        let mut foot: Vec<AnyElement> = Vec::new();
        let (title, help, other);
        if ready {
            (title, help) = (tr("Dictation is ready", "La dictée est prête"), tr("Pick a microphone, then start talking.", "Choisis un micro, puis parle."));
            other = tr("Voice settings", "Réglages de la voix");
            let order: Vec<String> = v.settings.order().into_iter().map(|m| m.id).collect();
            let now = first_connected(&order, &v.microphones).unwrap_or(SYSTEM_MICROPHONE).to_owned();
            // Les listes de réglages ne gardent pas un choix vide : le micro du système a son nom ici.
            const SYSTEM: &str = "system";
            let system = match v.microphones.iter().find(|m| m.default) {
                Some(m) => tr_format!("System microphone ({})", "Micro du système ({})", m.name),
                None => tr("System microphone", "Micro du système").to_owned(),
            };
            let options = std::iter::once(SelectOption::new(SYSTEM, system)).chain(v.microphones.iter().map(|m| SelectOption::new(m.id.clone(), m.name.clone()))).collect();
            let voice = self.voice.clone();
            let shown: SharedString = if now == SYSTEM_MICROPHONE { SYSTEM.into() } else { now.into() };
            body.push(div().flex().items_center().gap(px(8.0))
                .child(div().flex_1().min_w_0().child(FieldSelect::new("dictation-setup-microphone", options, Some(shown), move |id, _, cx| {
                    let id = if id.as_ref() == SYSTEM { SYSTEM_MICROPHONE.to_owned() } else { id.to_string() };
                    voice.update(cx, |v, cx| v.edit(|s| s.prefer_microphone(&id), cx));
                }).name(tr("Microphone", "Micro")).width(px(336.0))))
                .child(row_icon_button("dictation-setup-microphones", Lucide::RefreshCw, tr("Look for microphones again", "Chercher à nouveau les micros"), false, act(|v, cx| v.read_microphones(cx)), cx))
                .into_any_element());
            if v.access == Some(Access::Unknown) {
                body.push(line("dictation-setup-access", Role::Label, tr("macOS will ask whether “Inser Voice” may use the microphone.", "macOS demandera si « Inser Voice » peut utiliser le micro.").into(), t.fg_muted).into_any_element());
            }
            foot.push(Button::new("dictation-setup-start").icon(Lucide::Mic).tone(Tone::Raised).label(tr("Start dictating", "Commencer à dicter"))
                .track_focus(keys.main()).on_click(act(|v, cx| v.setup_dictate(cx))).into_any_element());
        } else {
            (title, help) = (tr("Set up dictation", "Préparer la dictée"), tr("Download a speech model once. Your voice is turned into text on this Mac and never leaves it.", "Télécharge une fois un modèle d'écoute. Ta voix devient du texte sur ce Mac et n'en sort pas."));
            other = tr("Other models", "Autres modèles");
            let model = v.download.as_ref().map_or_else(|| v.model(), |d| d.model);
            let language = v.settings.language.clone().unwrap_or_else(|| if is_fr() { "fr" } else { "en" }.into());
            let advised = choice::recommend(catalog::models(), &[&language], v.tier()).iter().any(|(id, advice)| *id == model.id && *advice == Advice::Recommended);
            let (en, fr) = inser_voice::language::names(&language);
            let silence = tr("Comes with a silence detector.", "Livré avec un détecteur de silence.");
            let why = match (advised, is_fr()) {
                (true, true) => format!("Conseillé pour ta langue : {}. {silence}", fr.to_lowercase()),
                (true, false) => format!("Recommended for {en}. {silence}"),
                _ => silence.to_owned(),
            };
            let size = model.megabytes();
            body.push(div().flex().flex_col().gap(px(6.0)).rounded(px(8.0)).bg(t.panel).border_1().border_color(t.hairline).px(px(12.0)).py(px(10.0))
                .child(div().flex().items_baseline().justify_between().gap(px(12.0))
                    .child(div().min_w_0().truncate().text_color(t.fg).child(model.name.clone()))
                    .child(div().flex_none().text_color(t.fg_muted).child(tr_format!("{size} MB", "{size} Mo"))))
                .child(line("dictation-setup-model", Role::Label, why.into(), t.fg_muted))
                .children(fetching.map(|(percent, checking)| {
                    let text: SharedString = if checking { tr("Checking the file…", "Vérification du fichier…").into() } else { tr_format!("{percent}% downloaded", "{percent} % téléchargés").into() };
                    div().mt(px(4.0))
                        .child(div().h(px(3.0)).w_full().rounded_full().bg(t.hairline).child(div().h_full().rounded_full().bg(t.fg_muted).w(relative(percent as f32 / 100.))))
                        .child(line("dictation-setup-progress", Role::Status, text, t.fg_muted).mt(px(4.0)))
                }))
                .into_any_element());
            let refused = v.refused(model).filter(|_| fetching.is_none());
            if let Some(why) = refused {
                body.push(line("dictation-setup-error", Role::Alert, download_text(why).into(), t.diag_error).into_any_element());
            }
            foot.push(if fetching.is_some() {
                Button::new("dictation-setup-cancel").label(tr("Cancel download", "Annuler le téléchargement")).track_focus(keys.main()).on_click(act(|v, _| v.cancel_download()))
            } else {
                let label = if refused.is_some() { tr("Try again", "Réessayer") } else if v.kept(model) > 0 { tr("Resume download", "Reprendre le téléchargement") } else { tr("Download the model", "Télécharger le modèle") };
                Button::new("dictation-setup-download").icon(Lucide::Download).tone(Tone::Raised).label(label).track_focus(keys.main()).on_click(act(|v, cx| v.setup_download(cx)))
            }.into_any_element());
        }
        let close = act(|v, cx| { v.close_setup(cx); });
        let out = self.voice.clone();
        div().id("dictation-setup").key_context("AgentsOverlay")
            .absolute().inset_0().flex().items_center().justify_center().occlude()
            .on_mouse_down(MouseButton::Left, move |_, _, cx| { out.update(cx, |v, cx| { v.close_setup(cx); }) })
            .child(dialog(
                div().flex().items_start().gap(px(10.0))
                    .child(div().flex_1().min_w_0()
                        .child(dialog_title(title, cx).id("dictation-setup-title").role(Role::Heading).aria_label(title).test_support())
                        .child(dialog_description(help, cx).mt(px(4.0))))
                    .child(row_icon_button("dictation-setup-close", Lucide::X, tr("Close", "Fermer"), false, close, cx)),
                div().flex().flex_col()
                    .child(div().flex().flex_col().gap(px(8.0)).px(px(16.0)).py(px(14.0)).text_role(typography::DESCRIPTION, cx).children(body))
                    .child(div().flex().items_center().justify_between().gap(px(8.0)).border_t_1().border_color(t.hairline).px(px(16.0)).py(px(10.0))
                        .child(Button::new("dictation-setup-settings").tone(Tone::Ghost).label(other).track_focus(keys.close()).on_click(settings()))
                        .children(foot)),
                cx,
            )
                .id("dictation-setup-card").role(Role::Dialog).aria_label(title).test_support()
                .track_focus(keys.card())
                .w(px(440.0)).max_w_full().mx(px(16.0))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_key_down({
                    let voice = self.voice.clone();
                    move |event: &KeyDownEvent, _, cx| if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                        voice.update(cx, |v, cx| { v.close_setup(cx); });
                    }
                })
                .focus_trap("dictation-setup-trap", keys.card()))
            .into_any_element()
    }
}
