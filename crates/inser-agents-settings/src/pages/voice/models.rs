//! Le catalogue des modèles d'écoute : chercher, comparer, télécharger, essayer. Mêmes modèles,
//! mêmes mesures et mêmes conseils que T3 Code.
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, PathPromptOptions, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px, relative,
};
use inser_agents_ui::thread::dictation::{self, Phase, TRIAL, Voice, download_text};
use inser_agents_ui::widgets::settings_ui::{Button, FieldSelect, SelectOption, field, row_icon_button, tag, toggle_named};
use inser_core::i18n::{is_fr, tr};
use inser_core::tr_format;
use inser_ui::TokensExt as _;
use inser_ui::primitives::Lucide;
use inser_ui::settings::format_number;
use inser_ui::typography::{self, Typography as _};
use inser_voice::catalog::{Model, models};
use inser_voice::choice::{self, Filter, Place, Role as Advice, Sort, Tier};

use super::language_name;

type Act = Box<dyn Fn(&mut Voice, &mut Context<Voice>)>;

pub struct ModelBrowser {
    voice: Entity<Voice>,
    search: Entity<InputState>,
    languages: Vec<&'static str>,
    sort: Sort,
    downloaded_only: bool,
    /// Ce qu'a entendu le modèle essayé ; `None` : pas d'essai ouvert.
    transcript: Option<String>,
    _subscriptions: [Subscription; 2],
}

/// Toutes les langues du catalogue, par nom.
fn all_languages() -> Vec<&'static str> {
    let mut codes: Vec<&'static str> = models().iter().flat_map(|m| m.languages.iter().map(String::as_str)).collect();
    codes.sort_unstable();
    codes.dedup();
    codes.sort_by_key(|c| language_name(c).to_lowercase());
    codes
}

fn description(model: &Model) -> &str { if is_fr() { &model.description_fr } else { &model.description } }

/// La langue de tes dictées, sinon celle d'Inser : les conseils partent d'elle.
fn usual_language(voice: &Voice) -> &'static str {
    let wanted = voice.settings().language.clone();
    all_languages().into_iter().find(|c| Some(*c) == wanted.as_deref()).unwrap_or(if is_fr() { "fr" } else { "en" })
}

impl ModelBrowser {
    pub fn new(voice: Entity<Voice>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Search models", "Chercher un modèle")));
        let events = cx.subscribe(&search, |_, _, event, cx| if matches!(event, InputEvent::Change) { cx.notify() });
        let changed = cx.observe(&voice, |_, _, cx| cx.notify());
        let languages = vec![usual_language(voice.read(cx))];
        Self { voice, search, languages, sort: Sort::default(), downloaded_only: false, transcript: None, _subscriptions: [events, changed] }
    }

    fn try_model(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.transcript.is_none() || dictation::phase(TRIAL, cx) == Some(Phase::Idle) { self.transcript = Some(String::new()) }
        let this = cx.weak_entity();
        dictation::toggle(TRIAL, move |heard, _, cx| this.update(cx, |this, cx| {
            this.transcript = Some(heard.to_owned());
            cx.notify();
        }).is_ok(), window, cx);
        cx.notify();
    }

    fn pick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions { files: true, directories: true, multiple: false, prompt: Some(tr("Use this file or folder", "Prendre ce fichier ou ce dossier").into()) });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let _ = this.update(cx, |this, cx| this.voice.update(cx, |v, cx| v.adopt(path, cx)));
        }).detach();
    }

    fn card(&self, model: &'static Model, advice: Option<Advice>, tier: Tier, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let voice = self.voice.clone();
        let v = voice.read(cx);
        let place = v.place(model);
        let (busy, name) = (v.downloading().is_some() || v.adopting(), model.name.as_str());
        let phase = dictation::phase(TRIAL, cx).unwrap_or(Phase::Idle);
        let act = |f: Act| {
            let voice = voice.clone();
            move |_: &gpui_kit::ClickEvent, _: &mut Window, cx: &mut App| voice.update(cx, |v, cx| f(v, cx))
        };
        let id = |what: &str| format!("voice-model-{what}-{}", model.filename);
        let advice = advice.map(|advice| match advice {
            Advice::Recommended => (tr("Recommended", "Conseillé"), tr("The best balance of accuracy and speed for these languages, on Handy's reference measurements.", "Le meilleur équilibre entre précision et vitesse pour ces langues, selon les mesures de Handy.")),
            Advice::Faster => (tr("Faster", "Plus rapide"), tr("Quicker than the recommended one, with useful accuracy.", "Plus rapide que le modèle conseillé, avec une précision utile.")),
            Advice::Accurate => (tr("More accurate", "Plus précis"), tr("Fewer errors than the recommended one, but slower.", "Moins d'erreurs que le modèle conseillé, mais plus lent.")),
        });
        let badge = |what: &'static str, text: &'static str, help: &'static str| tag(text, cx).id(id(what)).tooltip(move |w, cx| inser_ui::primitives::tooltip(help, w, cx));
        let mut facts: Vec<String> = self.languages.iter().map(|l| match model.accuracy.get(*l) {
            Some((grade, error)) => tr_format!("{}: {grade} ({}% error)", "{} : {grade} ({} % d'erreurs)", language_name(l), format_number(*error)),
            None => tr_format!("{}: not measured", "{} : non mesuré", language_name(l)),
        }).collect();
        facts.push(choice::seconds(model, tier).map_or_else(|| tr("Speed not measured", "Vitesse non mesurée").into(), |s| tr_format!("{} s for 30 s", "{} s pour 30 s", format_number(s))));
        facts.push(match model.languages.as_slice() { [one] => language_name(one).to_owned(), many => tr_format!("{} languages", "{} langues", many.len()) });
        facts.push(tr_format!("{} MB", "{} Mo", model.megabytes()));

        let mut buttons: Vec<AnyElement> = vec![];
        match place {
            Place::Downloading => buttons.push(Button::new(id("cancel")).label(tr("Stop", "Arrêter")).name(tr_format!("Stop downloading {name}", "Arrêter le téléchargement de {name}")).on_click(act(Box::new(|v, _| v.cancel_download()))).into_any_element()),
            Place::Absent => buttons.push(Button::new(id("download")).icon(Lucide::Download).disabled(busy)
                .label(if v.kept(model) > 0 { tr("Resume", "Reprendre") } else { tr("Download", "Télécharger") })
                .name(tr_format!("Download {name}", "Télécharger {name}"))
                .on_click(act(Box::new(move |v, cx| v.download(model, None, cx)))).into_any_element()),
            Place::Active => {
                buttons.push(tag(tr("In use", "Utilisé"), cx).into_any_element());
                let label = match phase { Phase::Idle => tr("Try it", "Essayer"), Phase::Listening => tr("Stop", "Terminer"), Phase::Starting => tr("Starting…", "Démarrage…"), Phase::Transcribing | Phase::Cleaning => tr("Transcribing…", "Transcription…") };
                buttons.push(Button::new(id("try")).icon(if phase == Phase::Listening { Lucide::Square } else { Lucide::Mic }).label(label)
                    .disabled(matches!(phase, Phase::Starting | Phase::Transcribing | Phase::Cleaning) || (phase == Phase::Idle && v.busy()))
                    .on_click(cx.listener(|this, _, w, cx| this.try_model(w, cx))).into_any_element());
            }
            Place::Installed => buttons.push(Button::new(id("use")).label(tr("Use", "Utiliser")).name(tr_format!("Use {name}", "Utiliser {name}"))
                .on_click(act(Box::new(move |v, cx| v.use_model(model, cx)))).into_any_element()),
        }
        if matches!(place, Place::Active | Place::Installed) {
            buttons.push(row_icon_button(id("remove"), Lucide::Trash, tr_format!("Delete {name}", "Supprimer {name}"), false, act(Box::new(move |v, cx| v.remove_model(model, cx))), cx));
        }

        let progress = v.downloading().filter(|_| place == Place::Downloading).map(|(percent, checking)| {
            div().mt(px(8.0))
                .child(div().h(px(3.0)).w_full().rounded_full().bg(t.hairline).child(div().h_full().rounded_full().bg(t.fg_muted).w(relative(percent as f32 / 100.))))
                .child(div().mt(px(4.0)).text_color(t.fg_faint).child(if checking { SharedString::from(tr("Checking the file…", "Vérification du fichier…")) } else { tr_format!("{percent}% downloaded", "{percent} % téléchargés").into() }))
        });
        let refused = v.refused(model).map(download_text);
        let trial = self.transcript.as_ref().filter(|_| place == Place::Active).map(|heard| {
            dictation::drawn(TRIAL, window, cx);
            let live = v.heard(TRIAL).map(|(sure, maybe)| (sure.clone(), maybe.clone()));
            let (text, color): (SharedString, _) = match (phase, live) {
                (Phase::Listening | Phase::Transcribing, Some((sure, maybe))) => (format!("{sure} {maybe}").trim().to_owned().into(), t.fg),
                (Phase::Idle, _) if v.trouble(TRIAL).is_some() => (v.trouble(TRIAL).unwrap_or_default(), t.diag_warning),
                (Phase::Idle, _) if !heard.is_empty() => (heard.clone().into(), t.fg),
                _ => (tr("Say a sentence. You will see what the model hears.", "Dis une phrase. Tu verras ce que le modèle entend.").into(), t.fg_muted),
            };
            div().id("voice-model-transcript").role(Role::Status).aria_label(text.clone()).mt(px(10.0)).flex().items_start().gap(px(10.0)).pl(px(12.0)).pr(px(6.0)).py(px(6.0)).rounded(px(8.0)).bg(t.fills().field)
                .child(div().flex_1().min_w_0().py(px(3.0)).text_color(color).child(text))
                .when(phase == Phase::Listening, |d| d.child(v.levels()))
                .child(row_icon_button("voice-model-try-close", Lucide::X, tr("Close the test", "Fermer l'essai"), false, cx.listener(|this, _, _, cx| {
                    this.transcript = None;
                    this.voice.update(cx, |v, cx| v.leave(cx));
                    cx.notify();
                }), cx))
        });
        div().id(id("card")).role(Role::Group).aria_label(name).px(px(14.0)).py(px(12.0)).text_role(typography::DESCRIPTION, cx)
            .child(div().flex().items_start().gap(px(16.0))
                .child(div().flex_1().min_w_0()
                    .child(div().flex().flex_wrap().items_center().gap(px(6.0))
                        .child(div().text_role(typography::ROW_TITLE, cx).text_color(t.fg).child(name))
                        .children(advice.map(|(text, help)| badge("advice", text, help)))
                        .when(model.supports_streaming, |d| d.child(badge("live", tr("Live", "Direct"), tr("Writes while you speak.", "Écrit pendant que tu parles."))))
                        .when(model.supports_translation, |d| d.child(badge("translates", tr("Translates", "Traduit"), tr("Can write in English what you say in another language.", "Sait écrire en anglais ce que tu dis dans une autre langue.")))))
                    .when(!description(model).is_empty(), |d| d.child(div().mt(px(2.0)).text_color(t.fg_muted).child(description(model))))
                    .child(div().mt(px(4.0)).flex().flex_wrap().gap_x(px(12.0)).text_color(t.fg_faint).children(facts.into_iter().map(|f| div().child(f))))
                    .children(progress)
                    .children(refused.map(|why| div().mt(px(4.0)).text_color(t.diag_warning).child(why))))
                .child(div().flex_none().flex().items_center().gap(px(6.0)).children(buttons)))
            .children(trial)
            .into_any_element()
    }
}

impl Render for ModelBrowser {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let voice = self.voice.clone();
        let search = self.search.read(cx).value().to_string();
        let (tier, found, roles) = {
            let v = voice.read(cx);
            let tier = v.tier();
            let by = Filter { search: &search, languages: &self.languages, downloaded_only: self.downloaded_only, sort: self.sort, tier };
            let mut found = choice::filter(models(), &by, |m| v.place(m), |l| { let (en, fr) = inser_voice::language::names(l); format!("{en} {fr}") });
            // Le modèle utilisé se voit toujours, même hors du filtre.
            if search.is_empty() && let Some(active) = models().iter().find(|m| v.place(m) == Place::Active) && !found.iter().any(|m| m.id == active.id) { found.insert(0, active) }
            (tier, found, choice::recommend(models(), &self.languages, tier))
        };
        let cards: Vec<AnyElement> = found.iter().map(|m| self.card(m, roles.iter().find(|(id, _)| *id == m.id).map(|(_, r)| *r), tier, window, cx)).collect();

        let this = cx.weak_entity();
        let left: Vec<SelectOption> = all_languages().into_iter().filter(|c| !self.languages.contains(c)).map(|c| SelectOption::new(c, language_name(c))).collect();
        let languages = FieldSelect::new("voice-models-language", left, None, move |code, _, cx| {
            let _ = this.update(cx, |this, cx| {
                this.languages.extend(all_languages().into_iter().find(|c| *c == code.as_ref()));
                cx.notify();
            });
        }).name(tr("Filter by language", "Filtrer par langue")).placeholder(tr("Filter by language", "Filtrer par langue")).width(px(190.0));
        let this = cx.weak_entity();
        let sorts = [("recommended", Sort::Recommended, tr("Recommended first", "Conseillés d'abord")), ("size", Sort::Size, tr("Smallest", "Les plus légers")), ("accuracy", Sort::Accuracy, tr("Most accurate", "Les plus précis")), ("speed", Sort::Speed, tr("Fastest", "Les plus rapides"))];
        let chosen = sorts.iter().find(|s| s.1 == self.sort).map(|s| s.0.into());
        let sort = FieldSelect::new("voice-models-sort", sorts.iter().map(|s| SelectOption::new(s.0, s.2)).collect(), chosen, move |id, _, cx| {
            let _ = this.update(cx, |this, cx| {
                if let Some(s) = sorts.iter().find(|s| s.0 == id.as_ref()) { this.sort = s.1 }
                cx.notify();
            });
        }).name(tr("Sort models", "Trier les modèles")).width(px(190.0));
        let only = tr("Downloaded only", "Téléchargés seulement");
        let this = cx.weak_entity();
        let downloaded = toggle_named("voice-models-downloaded", only, self.downloaded_only, false, None, move |on, _, cx| {
            let _ = this.update(cx, |this, cx| { this.downloaded_only = on; cx.notify(); });
        }, cx);
        let chips = self.languages.iter().enumerate().map(|(i, code)| {
            let name = language_name(code);
            div().flex().items_center().h(px(26.0)).pl(px(10.0)).pr(px(2.0)).rounded(px(7.0)).bg(t.fills().field).child(name)
                .child(row_icon_button(("voice-models-language-remove", i), Lucide::X, tr_format!("Stop filtering by {name}", "Ne plus filtrer par {name}"), false, cx.listener(move |this, _, _, cx| {
                    this.languages.remove(i);
                    cx.notify();
                }), cx))
        }).collect::<Vec<_>>();

        let v = voice.read(cx);
        let adopted = v.adopted().map(|done| match done {
            Ok(0) => (tr("No model from this list was found there.", "Aucun modèle de cette liste ne s'y trouve.").to_owned(), true),
            Ok(1) => (tr("1 model added.", "1 modèle ajouté.").to_owned(), false),
            Ok(n) => (tr_format!("{n} models added.", "{n} modèles ajoutés."), false),
            Err(why) => (download_text(why).to_owned(), true),
        });
        let empty = cards.is_empty();
        div().text_role(typography::DESCRIPTION, cx)
            .child(div().px(px(14.0)).pt(px(12.0)).flex().flex_wrap().items_center().gap(px(8.0))
                .child(field(&self.search, window, cx).flex_1().min_w(px(180.0))).child(languages).child(sort))
            .child(div().px(px(14.0)).pt(px(8.0)).pb(px(12.0)).flex().flex_wrap().items_center().gap(px(8.0)).text_color(t.fg_muted)
                .children(chips)
                .child(div().flex_1())
                .child(only).child(downloaded))
            .child(div().id("voice-models").role(Role::List).aria_label(tr("Speech models", "Modèles d'écoute")).max_h(px(420.0)).overflow_y_scroll().border_t_1().border_color(t.group_line)
                .when(empty, |d| d.child(div().px(px(14.0)).py(px(14.0)).text_color(t.fg_muted).child(tr("No model matches.", "Aucun modèle ne correspond."))))
                .children(cards.into_iter().enumerate().map(|(i, card)| div().when(i > 0, |d| d.border_t_1().border_color(t.group_line)).child(card))))
            .child(div().px(px(14.0)).py(px(10.0)).border_t_1().border_color(t.group_line).flex().items_center().gap(px(12.0))
                .child(div().flex_1().min_w_0().map(|d| match adopted {
                    Some((text, warn)) => d.text_color(if warn { t.diag_warning } else { t.fg_muted }).child(text),
                    None => d.text_color(t.fg_muted).child(tr("Already downloaded one of these with another app? Your file stays where it is.", "Déjà téléchargé un de ces modèles avec une autre app ? Ton fichier reste où il est.")),
                }))
                .child(Button::new("voice-models-adopt").icon(Lucide::FolderOpen).disabled(v.adopting() || v.downloading().is_some())
                    .label(if v.adopting() { tr("Checking…", "Vérification…") } else { tr("Use an existing file", "Prendre un fichier existant") })
                    .on_click(cx.listener(|this, _, w, cx| this.pick(w, cx)))))
    }
}
