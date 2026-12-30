//! Qui transcrit : ce Mac, Apple, ou un service en ligne. Et, pour un service, où part la voix.
use super::*;

use inser_agents_ui::thread::dictation::Asked;
use inser_voice::language::names;
use inser_voice::service::{LANGUAGES, Service};

use super::key::Purpose;

/// « Français (FR) » pour une langue d'Apple, qui distingue les accents.
fn locale_name(code: &str) -> String {
    let mut parts = code.split(['-', '_']);
    let (en, fr) = names(parts.next().unwrap_or_default());
    let name = if is_fr() { fr } else { en };
    match parts.next_back() { Some(region) => format!("{name} ({region})"), None => name.to_owned() }
}

fn company(transcriber: Transcriber) -> &'static str { transcriber.service().map_or("", Service::company) }

/// Où va la voix, en une phrase : c'est la première chose que la page dit.
pub(super) fn whereabouts(s: &VoiceSettings) -> String {
    match s.transcriber {
        Transcriber::Off => tr("Dictate your messages and listen to the replies. Dictation is off.", "Dicte tes consignes et écoute les réponses. La dictée est désactivée.").into(),
        Transcriber::ThisComputer | Transcriber::Apple => tr("Dictate your messages and listen to the replies. Your voice is transcribed on this computer.", "Dicte tes consignes et écoute les réponses. Ta voix est transcrite sur cet ordinateur.").into(),
        other => tr_format!("Dictate your messages and listen to the replies. Your voice is sent to {}.", "Dicte tes consignes et écoute les réponses. Ta voix est envoyée à {}.", company(other)),
    }
}

/// `pending` : le service choisi, tant que sa carte n'est pas confirmée.
pub(super) fn transcriber_line(line: &Line, pending: Option<Service>, choose: impl Fn(Transcriber, &mut Window, &mut App) + 'static, cx: &App) -> AnyElement {
    let v = line.voice.read(cx);
    let now = v.settings().transcriber;
    let shown = pending.map_or(now, Transcriber::of);
    let mut all = vec![(Transcriber::ThisComputer, tr("This computer", "Cet ordinateur").to_owned())];
    // Un choix fait sur un autre Mac reste visible : c'est lui qui empêche de dicter.
    match v.apple() {
        Some([]) if now == Transcriber::Apple => all.push((Transcriber::Apple, tr("Apple Speech (unavailable)", "Écoute d'Apple (indisponible)").into())),
        Some([_, ..]) => all.push((Transcriber::Apple, tr("Apple Speech, on this Mac", "Écoute d'Apple, sur ce Mac").into())),
        _ if now == Transcriber::Apple => all.push((Transcriber::Apple, tr("Apple Speech, on this Mac", "Écoute d'Apple, sur ce Mac").into())),
        _ => {}
    }
    if v.vault().is_some() { all.extend(Service::ALL.map(|s| (Transcriber::of(s), tr_format!("{}, online", "{}, en ligne", s.listens())))) }
    all.push((Transcriber::Off, tr("Off", "Désactivé").into()));
    let options = all.iter().enumerate().map(|(i, (_, name))| SelectOption::new(i.to_string(), name.clone())).collect();
    let at = all.iter().position(|(t, _)| *t == shown).map(|i| SharedString::from(i.to_string()));
    let control = FieldSelect::new("voice-transcriber-choice", options, at, move |i, w, cx| {
        if let Some((chosen, _)) = i.parse::<usize>().ok().and_then(|i| all.get(i)) { choose(*chosen, w, cx) }
    }).name(tr("Transcribe with", "Transcrire avec")).width(px(260.0));
    let help: SharedString = match now {
        _ if pending.is_some() => tr("Nothing changes until you confirm below.", "Rien ne change tant que tu ne confirmes pas ci-dessous.").into(),
        Transcriber::Off if v.settings().raw_audio => tr("Dictation is off. The microphone stays for the models that listen.", "La dictée est désactivée. Le micro reste pour les modèles qui écoutent.").into(),
        Transcriber::Off => tr("Dictation is off: the microphone button is hidden.", "La dictée est désactivée : le bouton micro est masqué.").into(),
        Transcriber::ThisComputer => tr("Your voice stays on this computer.", "Ta voix reste sur cet ordinateur.").into(),
        Transcriber::Apple => tr("Your voice stays on this computer. Apple downloads a language the first time it is used.", "Ta voix reste sur cet ordinateur. Apple télécharge une langue à son premier usage.").into(),
        other => Purpose::Listen.disclosure(other.service().unwrap_or(Service::Openai)).into(),
    };
    line.draw("voice-transcriber", tr("Transcribe with", "Transcrire avec"), help, now != Transcriber::default(), |s| s.transcriber = Transcriber::default(), control, true, cx)
}

/// La clé du service utilisé : rangée ou non, à changer ou à retirer.
pub(super) fn key_line(id: &'static str, line: &Line, service: Service, change: impl Fn(&mut Window, &mut App) + 'static, cx: &App) -> AnyElement {
    let voice = line.voice.clone();
    let who = service.company();
    let held = voice.read(cx).has_key(service);
    let help = match held {
        Some(true) => tr_format!("Kept in the keychain of this Mac. Dictation and reading with {who} both use it.", "Gardée dans le trousseau de ce Mac. La dictée et la lecture avec {who} s'en servent toutes les deux."),
        Some(false) => tr_format!("No {who} key yet: nothing can be sent.", "Pas encore de clé {who} : rien ne peut partir."),
        None => tr("Checking the keychain…", "Lecture du trousseau…").into(),
    };
    let buttons = div().flex().items_center().gap(px(6.0))
        .when(held == Some(true), |d| d.child(Button::new((id, 1usize)).tone(Tone::Ghost).label(tr("Remove", "Retirer")).name(tr_format!("Remove the {who} key", "Retirer la clé {who}")).on_click(move |_, _, cx| {
            let removed = voice.update(cx, |v, cx| v.set_key(service, None, cx));
            cx.spawn(async move |cx| if let Err(why) = removed.await {
                cx.update(|cx| { inser_agents::toasts::toast(cx, tr_format!("The key couldn't be removed. {why}", "La clé n'a pas pu être retirée. {why}"), inser_agents::toasts::Tone::Error, Default::default()); });
            }).detach();
        })))
        .child(Button::new((id, 0usize)).label(if held == Some(false) { tr("Add a key", "Ajouter une clé") } else { tr("Change", "Changer") }).name(tr_format!("Change the {who} key", "Changer la clé {who}")).disabled(held.is_none()).on_click(move |_, w, cx| change(w, cx)));
    line.draw(id, tr("API key", "Clé d'API"), SharedString::from(help), false, |_| {}, buttons, false, cx)
}

/// Le modèle d'OpenRouter ; les trois autres services n'en proposent qu'un.
pub(super) fn openrouter_model_line(line: &Line, cx: &App) -> AnyElement {
    let voice = line.voice.clone();
    let v = voice.read(cx);
    let now = v.openrouter_model().to_owned();
    let usual = tr("The model that transcribes your dictation.", "Le modèle qui transcrit ta dictée.");
    let (help, control): (SharedString, AnyElement) = match v.listening_models() {
        Asked::Got(models) => {
            let mut options: Vec<SelectOption> = models.iter().map(|m| SelectOption::new(m.id.clone(), m.name.clone())).collect();
            let gone = !models.iter().any(|m| m.id == now);
            if gone { options.push(SelectOption::new(now.clone(), now.clone())) }
            let help = if gone { tr("OpenRouter no longer lists this model. Choose another one.", "OpenRouter ne propose plus ce modèle. Choisis-en un autre.") } else { usual };
            let target = voice.clone();
            (help.into(), FieldSelect::new("voice-openrouter-choice", options, Some(now.into()), move |id, _, cx| {
                target.update(cx, |v, cx| v.edit(|s| s.openrouter_model = (id.as_ref() != inser_voice::service::LISTENS_BY_DEFAULT).then(|| id.to_string()), cx))
            }).name(tr("Model", "Modèle")).width(px(260.0)).into_any_element())
        }
        Asked::Failed(_) => {
            let target = voice.clone();
            (tr_format!("The list of models couldn't be read. {now} stays in use.", "La liste des modèles n'a pas pu être lue. {now} reste utilisé.").into(), Button::new("voice-openrouter-retry").label(tr("Try again", "Réessayer")).on_click(move |_, _, cx| target.update(cx, |v, cx| v.read_listening_models(cx))).into_any_element())
        }
        _ => (usual.into(), div().child(tr("Loading models…", "Lecture des modèles…")).into_any_element()),
    };
    line.draw("voice-openrouter-model", tr("Model", "Modèle"), help, v.settings().openrouter_model.is_some(), |s| s.openrouter_model = None, control, true, cx)
}

/// La langue, quand ce n'est pas un modèle de ce Mac qui écoute.
pub(super) fn heard_language_line(line: &Line, cx: &App) -> AnyElement {
    let v = line.voice.read(cx);
    let now = v.settings().language.clone();
    let apple = v.settings().transcriber == Transcriber::Apple;
    let mut codes: Vec<(String, String)> = if apple { v.apple().unwrap_or_default().iter().map(|c| (c.clone(), locale_name(c))).collect() }
        else { LANGUAGES.iter().map(|c| (c.to_string(), language_name(c).to_owned())).collect() };
    codes.sort_by_key(|(_, name)| name.to_lowercase());
    // « fr », choisi pour un modèle, vaut le premier « fr-… » d'Apple ; et l'inverse.
    let shown = if apple { now.as_ref().and_then(|_| v.apple_language()).filter(|l| now.as_deref().is_some_and(|n| n.split('-').next() == l.split('-').next())) }
        else { inser_voice::service::language(now.as_deref()).map(str::to_owned) };
    let auto = if apple { tr("The language of this Mac", "La langue de ce Mac") } else { tr("Detect automatically", "Reconnaître automatiquement") };
    let options = std::iter::once(SelectOption::new("", auto)).chain(codes.into_iter().map(|(code, name)| SelectOption::new(code, name))).collect();
    let help = if apple { tr("Apple Speech listens to one language at a time.", "L'écoute d'Apple n'entend qu'une langue à la fois.").to_owned() }
        else { tr_format!("{} detects the language. Choose it if short sentences come out in another one.", "{} reconnaît la langue. Choisis-la si des phrases courtes sortent dans une autre.", company(v.settings().transcriber)) };
    let voice = line.voice.clone();
    let control = FieldSelect::new("voice-heard-language", options, Some(shown.unwrap_or_default().into()), move |code, _, cx| {
        voice.update(cx, |v, cx| v.edit(|s| s.language = (!code.is_empty()).then(|| code.to_string()), cx))
    }).name(tr("Language", "Langue")).width(px(260.0));
    line.draw("voice-heard", tr("Language", "Langue"), SharedString::from(help), now.is_some(), |s| s.language = None, control, true, cx)
}

/// « Raw audio » de T3 Code.
pub(super) fn sound_line(line: &Line, cx: &App) -> AnyElement {
    let v = line.voice.read(cx);
    let on = v.settings().raw_audio;
    let help = match v.some_listen() {
        Some(false) if on => tr("A model that can listen gets your recording instead of its text. None of your engines says it has one yet: your dictation stays in text.", "Un modèle qui sait écouter reçoit ton enregistrement au lieu de son texte. Aucun de tes moteurs n'en annonce encore : ta dictée reste en texte."),
        _ => tr("A model that can listen gets your recording instead of its text. The sound then goes to its provider, with your message.", "Un modèle qui sait écouter reçoit ton enregistrement au lieu de son texte. Le son part alors chez son fournisseur, avec ton message."),
    };
    line.switch("voice-raw-audio", tr("Attach the sound", "Joindre le son"), help, (on, false), |s, on| s.raw_audio = on, cx)
}
