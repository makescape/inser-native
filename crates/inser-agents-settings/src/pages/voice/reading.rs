//! La lecture à voix haute des réponses : avec quoi, quelle voix, à quelle vitesse.
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{AnyElement, App, Entity, ParentElement as _, SharedString, Styled as _, Window, div, px};
use inser_agents_ui::thread::dictation::settings::{Reader, ReadAloud, SPEEDS};
use inser_agents_ui::thread::dictation::{Asked, download_text};
use inser_agents_ui::thread::reading::voices::local_model;
use inser_agents_ui::thread::reading::{self, PREVIEW, Reading, SystemVoice, speed_name};
use inser_agents_ui::widgets::settings_ui::{Button, FieldSelect, SelectOption, Tone};
use inser_core::i18n::{is_fr, tr};
use inser_core::tr_format;
use inser_ui::TokensExt as _;
use inser_ui::primitives::Lucide;
use inser_voice::service::Service;
use inser_voice::voices::{self, Wanted};

use super::key::Purpose;
use super::{Line, language_name};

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

/// Des octets en Mo, sans décimale.
pub(super) fn megabytes(bytes: u64) -> u64 { (bytes / 1_000_000).max(1) }

/// Avec quoi lire. `pending` : le service choisi, tant que sa carte n'est pas confirmée.
pub(super) fn reader_line(line: &Line, entity: &Entity<Reading>, pending: Option<Service>, choose: impl Fn(Reader, &mut Window, &mut App) + 'static, cx: &App) -> AnyElement {
    let v = line.voice.read(cx);
    let now = v.settings().read_aloud.with;
    let shown = pending.map_or(now, Reader::of);
    let mut all = vec![(Reader::System, tr("System voices", "Voix du système").to_owned())];
    let more = entity.read(cx).offers_more();
    if (more && voices::runtime().is_some()) || now == Reader::Local { all.push((Reader::Local, tr("Local voice, on this Mac", "Voix locale, sur ce Mac").into())) }
    if more && v.vault().is_some() { all.extend(Service::SPEAKS.map(|s| (Reader::of(s), tr_format!("{}, online", "{}, en ligne", s.speaks())))) }
    all.push((Reader::Off, tr("Off", "Désactivé").into()));
    let options = all.iter().enumerate().map(|(i, (_, name))| SelectOption::new(i.to_string(), name.clone())).collect();
    let at = all.iter().position(|(r, _)| *r == shown).map(|i| SharedString::from(i.to_string()));
    let control = FieldSelect::new("voice-reader-choice", options, at, move |i, w, cx| {
        if let Some((chosen, _)) = i.parse::<usize>().ok().and_then(|i| all.get(i)) { choose(*chosen, w, cx) }
    }).name(tr("Read with", "Lire avec")).width(px(260.0));
    let help: SharedString = match now {
        _ if pending.is_some() => tr("Nothing changes until you confirm below.", "Rien ne change tant que tu ne confirmes pas ci-dessous.").into(),
        Reader::Off => tr("Listen to replies, with a voice of this computer or an online service.", "Écoute les réponses, avec une voix de cet ordinateur ou un service en ligne.").into(),
        Reader::System | Reader::Local => tr("A button beside Copy reads a reply. Nothing leaves this computer.", "Un bouton à côté de Copier lit une réponse. Rien ne sort de cet ordinateur.").into(),
        other => Purpose::Speak.disclosure(other.service().unwrap_or(Service::Xai)).into(),
    };
    line.draw("voice-reader", tr("Read with", "Lire avec"), help, now != Reader::default(), |s| s.read_aloud.with = Reader::default(), control, true, cx)
}

/// Une liste de voix ou de modèles, dont le choix s'enregistre.
fn pick(id: &'static str, name: &'static str, line: &Line, options: Vec<SelectOption>, now: String, set: fn(&mut ReadAloud, Option<String>)) -> FieldSelect {
    let voice = line.voice.clone();
    FieldSelect::new(id, options, Some(now.into()), move |id, _, cx| voice.update(cx, |v, cx| v.edit(|s| set(&mut s.read_aloud, (!id.is_empty()).then(|| id.to_string())), cx))).name(name).width(px(260.0))
}

/// « Français · Siwis » : la langue d'une voix locale, quand son nom la dit.
fn local_choices(model: &voices::Model) -> Vec<SelectOption> {
    let several = model.voices.iter().any(|v| v.language().is_some());
    let mut all: Vec<(&voices::Voice, String)> = model.voices.iter().map(|v| {
        let name = v.name().split_once('_').filter(|(prefix, _)| prefix.len() == 2).map_or(v.name(), |(_, name)| name);
        let name = name[..1].to_uppercase() + &name[1..];
        (v, match v.language() { Some(language) => format!("{} · {name}", language_name(language)), None => name })
    }).collect();
    let mine = if is_fr() { "fr" } else { "en" };
    if several { all.sort_by_key(|(v, _)| (v.language() != Some(mine), v.language().is_none(), v.language().map(|l| language_name(l).to_lowercase()))) }
    let automatic = several.then(|| SelectOption::new("", tr("The language of the reply", "La langue de la réponse")));
    automatic.into_iter().chain(all.into_iter().map(|(v, name)| SelectOption::new(v.id.clone(), name))).collect()
}

/// Le modèle local utilisé, et la voix à y prendre.
fn local_rows(line: &Line, entity: &Entity<Reading>, now: &ReadAloud, cx: &App) -> Vec<AnyElement> {
    let model = local_model(now);
    let wanted = Wanted::Model(model);
    let mut rows = vec![line.draw("voice-reader-model", tr("Voice model", "Modèle de voix"), SharedString::from(format!("{} · {}", model.name, state_text(entity.read(cx), wanted, tr("Ready", "Prêt"), ""))), false, |_| {},
        div().children(fetch_button("voice-reader-model-fetch", entity, wanted, &model.name, cx)), false, cx)];
    if model.voices.len() > 1 {
        let options = local_choices(model);
        let usual = if options[0].value.is_empty() { String::new() } else { model.voices[0].id.clone() };
        let chosen = now.voice.clone().filter(|id| model.voices.iter().any(|v| v.id == *id)).unwrap_or(usual);
        rows.push(line.draw("voice-reader-voice-row", tr("Voice", "Voix"), tr("Each model has its own voices.", "Chaque modèle a ses propres voix."), now.voice.is_some(), |s| s.read_aloud.voice = None, pick("voice-reader-voice", tr("Voice", "Voix"), line, options, chosen, |r, id| r.voice = id), true, cx));
    }
    rows
}

/// Où en est un téléchargement, sinon ce qu'il y a à en dire.
fn state_text(r: &Reading, wanted: Wanted, ready: &str, absent: &str) -> String {
    match r.fetching() {
        Some((w, _, true)) if w == wanted => tr("Checking the files…", "Vérification des fichiers…").into(),
        Some((w, percent, _)) if w == wanted => tr_format!("{percent}% downloaded", "{percent} % téléchargés"),
        _ if r.has(wanted) => ready.to_owned(),
        _ => {
            let size = tr_format!("{} MB to download, once.", "{} Mo à télécharger, une seule fois.", megabytes(r.to_fetch(wanted)));
            [r.refused(wanted).map_or(absent, |why| download_text(why)), &size].into_iter().filter(|t| !t.is_empty()).map(|t| if t.ends_with('.') { t.to_owned() } else { format!("{t}.") }).collect::<Vec<_>>().join(" ")
        }
    }
}

fn fetch_button(id: &'static str, entity: &Entity<Reading>, wanted: Wanted, name: &str, cx: &App) -> Option<Button> {
    let r = entity.read(cx);
    let target = entity.clone();
    let mine = r.fetching().is_some_and(|(w, ..)| w == wanted);
    if !mine && r.has(wanted) { return None }
    Some(if mine { Button::new((id, 1usize)).label(tr("Stop", "Arrêter")).name(tr_format!("Stop downloading {name}", "Arrêter le téléchargement de {name}")).on_click(move |_, _, cx| target.update(cx, |r, _| r.cancel_fetch())) }
        else { Button::new((id, 0usize)).icon(Lucide::Download).label(tr("Download", "Télécharger")).name(tr_format!("Download {name}", "Télécharger {name}")).disabled(r.fetching().is_some() || r.adopting()).on_click(move |_, _, cx| target.update(cx, |r, cx| r.fetch(wanted, cx))) })
}

/// Le modèle et la voix d'un service en ligne, tels qu'il les donne.
fn service_rows(line: &Line, entity: &Entity<Reading>, service: Service, now: &ReadAloud, cx: &App) -> Vec<AnyElement> {
    let who = service.company();
    let (models, first) = match entity.read(cx).catalog(service) {
        Asked::Got(found) => found,
        Asked::Failed(why) => {
            let target = entity.clone();
            let again = Button::new("voice-reader-again").label(tr("Try again", "Réessayer")).on_click(move |_, _, cx| target.update(cx, |r, cx| r.read_catalog(service, true, cx)));
            let why = reading::voices::failure_said(why, "", now.with);
            return vec![line.draw("voice-reader-voice-row", tr("Voice", "Voix"), SharedString::from(why), false, |_| {}, again, false, cx)];
        }
        _ => return vec![line.draw("voice-reader-voice-row", tr("Voice", "Voix"), tr("The voice that reads your replies.", "La voix qui lit tes réponses."), false, |_| {}, div().child(tr("Loading voices…", "Lecture des voix…")), false, cx)],
    };
    let chosen = now.model.clone().unwrap_or(first);
    let mut rows = Vec::new();
    if models.len() > 1 {
        let gone = !models.iter().any(|m| m.id == chosen);
        let mut options: Vec<SelectOption> = models.iter().map(|m| SelectOption::new(m.id.clone(), m.name.clone())).collect();
        if gone { options.push(SelectOption::new(chosen.clone(), chosen.clone())) }
        let help = if gone { tr_format!("{who} no longer lists this model. Choose another one.", "{who} ne propose plus ce modèle. Choisis-en un autre.") } else { tr_format!("The {who} model that reads your replies.", "Le modèle de {who} qui lit tes réponses.") };
        // Une voix n'existe que dans son modèle.
        rows.push(line.draw("voice-reader-model", tr("Model", "Modèle"), SharedString::from(help), now.model.is_some(), |s| (s.read_aloud.model, s.read_aloud.voice) = (None, None), pick("voice-reader-model-choice", tr("Model", "Modèle"), line, options, chosen.clone(), |r, id| (r.model, r.voice) = (id, None)), true, cx));
    }
    let known = models.iter().find(|m| m.id == chosen).or(models.first()).map(|m| m.voices.as_slice()).unwrap_or_default();
    let mut options: Vec<SelectOption> = vec![SelectOption::new("", tr("Default voice", "Voix par défaut"))];
    options.extend(known.iter().map(|v| SelectOption::new(v.id.clone(), v.name.clone())));
    let gone = now.voice.as_ref().filter(|id| !known.iter().any(|v| v.id == **id));
    if let Some(id) = gone { options.push(SelectOption::new(id.clone(), tr("Missing voice", "Voix absente"))) }
    let help = if gone.is_some() { tr_format!("{who} no longer offers this voice. Choose another one.", "{who} ne propose plus cette voix. Choisis-en une autre.") } else { tr("The voice that reads your replies.", "La voix qui lit tes réponses.").to_owned() };
    rows.push(line.draw("voice-reader-voice-row", tr("Voice", "Voix"), SharedString::from(help), now.voice.is_some(), |s| s.read_aloud.voice = None, pick("voice-reader-voice", tr("Voice", "Voix"), line, options, now.voice.clone().unwrap_or_default(), |r, id| r.voice = id), true, cx));
    rows
}

/// Ce qui situe exactement chaque mot, quand la voix ne le dit pas elle-même.
fn timing_line(line: &Line, entity: &Entity<Reading>, cx: &App) -> AnyElement {
    let r = entity.read(cx);
    let about = tr("The highlight follows each spoken word exactly. Without this model, it is estimated. The model comes from Meta, for non-commercial use only.", "Le surlignage suit exactement chaque mot dit. Sans ce modèle, il est estimé. Le modèle vient de Meta, pour un usage non commercial seulement.");
    let help = if r.has(Wanted::Timing) { about.to_owned() } else { state_text(r, Wanted::Timing, about, about) };
    let name = tr("the word timing model", "le modèle de repérage des mots");
    let target = entity.clone();
    let control = div().children(fetch_button("voice-reader-timing-fetch", entity, Wanted::Timing, name, cx))
        .when(r.has(Wanted::Timing), |d| d.child(Button::new("voice-reader-timing-remove").tone(Tone::Ghost).label(tr("Delete", "Supprimer")).name(tr_format!("Delete {name}", "Supprimer {name}")).on_click(move |_, _, cx| target.update(cx, |r, cx| r.remove(Wanted::Timing, cx)))));
    line.draw("voice-reader-timing", tr("Word timing", "Repérage des mots"), SharedString::from(help), false, |_| {}, control, false, cx)
}

/// Les réglages de ce qui lit. Rien quand la lecture est désactivée.
pub(super) fn rows(line: &Line, entity: &Entity<Reading>, voices: &[SystemVoice], now: &ReadAloud, cx: &App) -> Vec<AnyElement> {
    let mut rows = match now.with {
        Reader::Off => return Vec::new(),
        Reader::System => {
            let options = choices(voices, if is_fr() { "fr" } else { "en" });
            // Une voix retirée du Mac laisse parler celle du système.
            let chosen = now.voice.clone().filter(|id| voices.iter().any(|v| v.id == *id)).unwrap_or_default();
            vec![line.draw("voice-reader-voice-row", tr("Voice", "Voix"), tr("Better voices can be added in macOS settings, under Accessibility.", "De meilleures voix s'ajoutent dans les réglages du Mac, sous Accessibilité."), now.voice.is_some(), |s| s.read_aloud.voice = None, pick("voice-reader-voice", tr("Voice", "Voix"), line, options, chosen, |r, id| r.voice = id), true, cx)]
        }
        Reader::Local => local_rows(line, entity, now, cx),
        other => other.service().map(|service| service_rows(line, entity, service, now, cx)).unwrap_or_default(),
    };

    let target = entity.clone();
    let speeds = SPEEDS.iter().map(|s| SelectOption::new(s.to_string(), speed_name(*s))).collect();
    let speed = FieldSelect::new("voice-reader-speed", speeds, Some(now.speed.to_string().into()), move |value, _, cx| {
        if let Ok(speed) = value.parse() { target.update(cx, |r, cx| r.set_speed(speed, cx)) }
    }).name(tr("Reading speed", "Vitesse de lecture")).width(px(260.0));
    rows.push(line.draw("voice-reader-speed-row", tr("Speed", "Vitesse"), tr("You can also change it while listening.", "Tu peux aussi la changer pendant l'écoute."), now.speed != 100, |s| s.read_aloud.speed = 100, speed, true, cx));
    rows.push(line.switch("voice-reader-code", tr("Skip code blocks", "Sauter les blocs de code"), tr("Only the sentences are read. Names inside them still are.", "Seules les phrases se lisent, avec les noms qu'elles citent."), (now.skip_code, true), |s, on| s.read_aloud.skip_code = on, cx));

    if matches!(now.with, Reader::Local | Reader::Xai | Reader::Openrouter) { rows.push(timing_line(line, entity, cx)) }

    let playing = entity.read(cx).state("", PREVIEW).is_some();
    let target = entity.clone();
    let (label, icon) = if playing { (tr("Stop", "Arrêter"), Lucide::Square) } else { (tr("Listen", "Écouter"), Lucide::Play) };
    let preview = Button::new("voice-reader-preview").icon(icon).label(label).name(tr_format!("{label}: preview of the voice", "{label} : aperçu de la voix"))
        .on_click(move |_, w, cx| {
            let (window, text) = (w.window_handle(), tr("Your agent's reply is ready to be read aloud.", "La réponse de ton agent est prête à être lue à voix haute."));
            target.update(cx, |r, cx| { r.toggle("", PREVIEW, text, window, cx); });
        });
    let trouble = entity.read(cx).trouble();
    let help = div().map(|d| match trouble { Some(why) => d.text_color(cx.tokens().diag_warning).child(why), None => d.child(tr("Plays one sentence with these settings.", "Fait entendre une phrase avec ces réglages.")) });
    rows.push(line.draw("voice-reader-preview-row", tr("Preview", "Aperçu"), help, false, |_| {}, div().child(preview), false, cx));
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
