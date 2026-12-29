//! La lecture à voix haute des réponses : avec quoi, quelle voix, à quelle vitesse.
use gpui_kit::{AnyElement, App, Entity, ParentElement as _, div, px};
use inser_agents_ui::thread::dictation::settings::{Reader, ReadAloud, SPEEDS};
use inser_agents_ui::thread::reading::{self, PREVIEW, Reading, SystemVoice, speed_name};
use inser_agents_ui::widgets::settings_ui::{Button, FieldSelect, SelectOption};
use inser_core::i18n::{is_fr, tr};
use inser_core::tr_format;
use inser_ui::primitives::Lucide;

use super::{Line, language_name, select};

/// « Français (Canada) » : le nom de la langue, et sa région quand elle en distingue plusieurs.
fn language(voice: &SystemVoice, several: bool) -> String {
    let mut parts = voice.language.split(['-', '_']);
    let name = language_name(parts.next().unwrap_or_default()).to_owned();
    match parts.next_back().filter(|_| several) {
        Some(region) => format!("{name} ({region})"),
        None => name,
    }
}

fn code(voice: &SystemVoice) -> &str { voice.language.split(['-', '_']).next().unwrap_or_default() }

/// Ces voix synthétiques d'autrefois parlent toutes les langues, et mal : après les autres.
fn robotic(voice: &SystemVoice) -> bool { voice.id.contains(".eloquence.") }

/// « fr-FR » et « de-DE », mais aussi « en-US » : l'accent le plus courant avant les autres.
fn usual(voice: &SystemVoice) -> bool { voice.language == "en-US" || voice.language.split_once('-').is_some_and(|(l, r)| l.eq_ignore_ascii_case(r)) }

/// Les voix, celles de la langue d'Inser d'abord, puis par langue, les meilleures en tête.
fn choices(voices: &[SystemVoice], mine: &str) -> Vec<SelectOption> {
    let mut sorted: Vec<(&SystemVoice, String)> = voices.iter()
        .map(|v| (v, language(v, voices.iter().any(|o| code(o) == code(v) && o.language != v.language)))).collect();
    sorted.sort_by_cached_key(|(v, language)| (code(v) != mine, language_name(code(v)).to_lowercase(), robotic(v), !usual(v), language.to_lowercase(), u8::MAX - v.quality, v.name.to_lowercase()));
    let quality = |v: &SystemVoice| match v.quality { 2 => tr(", enhanced", ", améliorée"), 3 => tr(", premium", ", premium"), _ => "" };
    std::iter::once(SelectOption::new("", tr("System voice", "Voix du système")))
        .chain(sorted.into_iter().map(|(v, language)| SelectOption::new(v.id.clone(), format!("{language} · {}{}", v.name, quality(v))))).collect()
}

pub(super) fn rows(line: &Line, entity: &Entity<Reading>, voices: &[SystemVoice], now: &ReadAloud, cx: &App) -> Vec<AnyElement> {
    let on = now.with != Reader::Off;
    let with = select("voice-reader-choice", tr("Read with", "Lire avec"), vec![(Reader::Off, tr("Off", "Désactivé")), (Reader::System, tr("System voices", "Voix du système"))], now.with, line.voice, |s, v| s.read_aloud.with = v);
    let help = if on { tr("A button beside Copy reads a reply. Nothing leaves this computer.", "Un bouton à côté de Copier lit une réponse. Rien ne sort de cet ordinateur.") }
        else { tr("Listen to replies, with the voices of this computer.", "Écoute les réponses, avec les voix de cet ordinateur.") };
    let mut rows = vec![line.draw("voice-reader", tr("Read with", "Lire avec"), help, on, |s| s.read_aloud.with = Reader::default(), with, true, cx)];
    if !on { return rows }

    let options = choices(voices, if is_fr() { "fr" } else { "en" });
    // Une voix retirée du Mac laisse parler celle du système.
    let chosen = now.voice.clone().filter(|id| voices.iter().any(|v| v.id == *id)).unwrap_or_default();
    let voice = line.voice.clone();
    let pick = FieldSelect::new("voice-reader-voice", options, Some(chosen.into()), move |id, _, cx| {
        voice.update(cx, |v, cx| v.edit(|s| s.read_aloud.voice = (!id.is_empty()).then(|| id.to_string()), cx))
    }).name(tr("Voice", "Voix")).width(px(260.0));
    rows.push(line.draw("voice-reader-voice-row", tr("Voice", "Voix"), tr("Better voices can be added in macOS settings, under Accessibility.", "De meilleures voix s'ajoutent dans les réglages du Mac, sous Accessibilité."), now.voice.is_some(), |s| s.read_aloud.voice = None, pick, true, cx));

    let target = entity.clone();
    let speeds = SPEEDS.iter().map(|s| SelectOption::new(s.to_string(), speed_name(*s))).collect();
    let speed = FieldSelect::new("voice-reader-speed", speeds, Some(now.speed.to_string().into()), move |value, _, cx| {
        if let Ok(speed) = value.parse() { target.update(cx, |r, cx| r.set_speed(speed, cx)) }
    }).name(tr("Reading speed", "Vitesse de lecture")).width(px(260.0));
    rows.push(line.draw("voice-reader-speed-row", tr("Speed", "Vitesse"), tr("You can also change it while listening.", "Tu peux aussi la changer pendant l'écoute."), now.speed != 100, |s| s.read_aloud.speed = 100, speed, true, cx));
    rows.push(line.switch("voice-reader-code", tr("Skip code blocks", "Sauter les blocs de code"), tr("Only the sentences are read. Names inside them still are.", "Seules les phrases se lisent, avec les noms qu'elles citent."), (now.skip_code, true), |s, on| s.read_aloud.skip_code = on, cx));

    let playing = entity.read(cx).state("", PREVIEW).is_some();
    let target = entity.clone();
    let (label, icon) = if playing { (tr("Stop", "Arrêter"), Lucide::Square) } else { (tr("Listen", "Écouter"), Lucide::Play) };
    let preview = Button::new("voice-reader-preview").icon(icon).label(label).name(tr_format!("{label}: preview of the voice", "{label} : aperçu de la voix"))
        .on_click(move |_, w, cx| {
            let (window, text) = (w.window_handle(), tr("This is Inser. Your agent's reply is ready to be read aloud.", "Ici Inser. La réponse de ton agent est prête à être lue à voix haute."));
            target.update(cx, |r, cx| { r.toggle("", PREVIEW, text, window, cx); });
        });
    rows.push(line.draw("voice-reader-preview-row", tr("Preview", "Aperçu"), tr("Plays one sentence with these settings.", "Fait entendre une phrase avec ces réglages."), false, |_| {}, div().child(preview), false, cx));
    rows
}

/// Quitter la page fait taire l'aperçu, pas la lecture d'une réponse.
pub(super) fn leave(cx: &mut App) {
    if let Some(reading) = reading::reading(cx) {
        reading.update(cx, |r, cx| if r.state("", PREVIEW).is_some() { r.stop(cx) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dev_ins_309_les_voix_de_ta_langue_passent_d_abord() {
        let voice = |id: &str, language: &str, quality| SystemVoice { id: id.into(), name: id.into(), language: language.into(), quality };
        let all = [voice("Alice", "it-IT", 1), voice("Zoé", "fr-FR", 1), voice("Thomas", "fr-FR", 2), voice("Amélie", "fr-CA", 1), voice("Samantha", "en-US", 1), voice("x.eloquence.Flo", "fr-FR", 1)];
        let names: Vec<_> = choices(&all, "fr").into_iter().map(|o| o.label).collect();
        assert_eq!(names, ["System voice", "French (FR) · Thomas, enhanced", "French (FR) · Zoé", "French (CA) · Amélie", "French (FR) · x.eloquence.Flo", "English · Samantha", "Italian · Alice"].map(gpui_kit::SharedString::from));
    }
}
