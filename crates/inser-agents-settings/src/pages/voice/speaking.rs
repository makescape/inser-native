//! Le catalogue des voix locales : chercher, télécharger, choisir. Les modèles de T3 Code.
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, PathPromptOptions, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px, relative,
};
use inser_agents_ui::thread::dictation::settings::{ReadAloud, Reader};
use inser_agents_ui::thread::dictation::{Voice, download_text};
use inser_agents_ui::thread::reading::Reading;
use inser_agents_ui::thread::reading::voices::local_model;
use inser_agents_ui::widgets::settings_ui::{Button, FieldSelect, SelectOption, field, row_icon_button, tag, toggle_named};
use inser_core::i18n::{is_fr, tr};
use inser_core::tr_format;
use inser_ui::TokensExt as _;
use inser_ui::primitives::Lucide;
use inser_ui::typography::{self, Typography as _};
use inser_voice::voices::{Model, Wanted, models};

use super::language_name;
use super::reading::megabytes;

pub struct VoiceBrowser {
    voice: Entity<Voice>,
    reading: Entity<Reading>,
    search: Entity<InputState>,
    languages: Vec<&'static str>,
    smallest_first: bool,
    downloaded_only: bool,
    _subscriptions: [Subscription; 3],
}

fn all_languages() -> Vec<&'static str> {
    let mut codes: Vec<&'static str> = models().iter().flat_map(|m| m.languages.iter().map(String::as_str)).collect();
    codes.sort_unstable();
    codes.dedup();
    codes.sort_by_key(|c| language_name(c).to_lowercase());
    codes
}

/// Les modèles qui répondent à la recherche, au filtre et au tri. Chaque mot cherché doit s'y trouver.
fn filter(search: &str, languages: &[&str], smallest_first: bool, keep: impl Fn(&'static Model) -> bool) -> Vec<&'static Model> {
    let words: Vec<String> = search.to_lowercase().split_whitespace().map(str::to_owned).collect();
    let mut found: Vec<&'static Model> = models().iter().filter(|m| {
        let spoken: String = m.languages.iter().map(|l| { let (en, fr) = inser_voice::language::names(l); format!(" {en} {fr}") }).collect();
        let about = format!("{} {} {}{spoken}", m.name, m.description, m.description_fr).to_lowercase();
        words.iter().all(|w| about.contains(w)) && languages.iter().all(|l| m.languages.iter().any(|known| known == l)) && keep(m)
    }).collect();
    if smallest_first { found.sort_by_key(|m| m.file.size) } else { found.sort_by_key(|m| !m.recommended) }
    found
}

impl VoiceBrowser {
    pub fn new(voice: Entity<Voice>, reading: Entity<Reading>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Search voices", "Chercher une voix")));
        let subscriptions = [
            cx.subscribe(&search, |_, _, event, cx| if matches!(event, InputEvent::Change) { cx.notify() }),
            cx.observe(&voice, |_, _, cx| cx.notify()),
            cx.observe(&reading, |_, _, cx| cx.notify()),
        ];
        Self { voice, reading, search, languages: vec![if is_fr() { "fr" } else { "en" }], smallest_first: false, downloaded_only: false, _subscriptions: subscriptions }
    }

    fn pick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions { files: true, directories: true, multiple: false, prompt: Some(tr("Use this file or folder", "Prendre ce fichier ou ce dossier").into()) });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let _ = this.update(cx, |this, cx| this.reading.update(cx, |r, cx| r.adopt(path, cx)));
        }).detach();
    }

    fn card(&self, model: &'static Model, now: &ReadAloud, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let reading = self.reading.clone();
        let r = reading.read(cx);
        let (wanted, name) = (Wanted::Model(model), model.name.as_str());
        let installed = r.has(wanted);
        let active = installed && now.with == Reader::Local && local_model(now).id == model.id;
        let fetching = r.fetching().filter(|(w, ..)| *w == wanted);
        let id = |what: &str| format!("voice-speaker-{what}-{}", model.id);
        let act = |f: fn(&mut Reading, &'static Model, &mut Context<Reading>)| {
            let reading = reading.clone();
            move |_: &gpui_kit::ClickEvent, _: &mut Window, cx: &mut App| reading.update(cx, |r, cx| f(r, model, cx))
        };
        let mut buttons: Vec<AnyElement> = vec![];
        if fetching.is_some() {
            buttons.push(Button::new(id("cancel")).label(tr("Stop", "Arrêter")).name(tr_format!("Stop downloading {name}", "Arrêter le téléchargement de {name}")).on_click(act(|r, _, _| r.cancel_fetch())).into_any_element());
        } else if !installed {
            buttons.push(Button::new(id("download")).icon(Lucide::Download).disabled(r.fetching().is_some() || r.adopting()).label(tr("Download", "Télécharger")).name(tr_format!("Download {name}", "Télécharger {name}"))
                .on_click(act(|r, m, cx| r.fetch(Wanted::Model(m), cx))).into_any_element());
        } else if active {
            buttons.push(tag(tr("In use", "Utilisé"), cx).into_any_element());
        } else {
            buttons.push(Button::new(id("use")).label(tr("Use", "Utiliser")).name(tr_format!("Use {name}", "Utiliser {name}")).on_click(act(|r, m, cx| r.use_local(m, cx))).into_any_element());
        }
        if installed && fetching.is_none() {
            buttons.push(row_icon_button(id("remove"), Lucide::Trash, tr_format!("Delete {name}", "Supprimer {name}"), false, act(|r, m, cx| r.remove(Wanted::Model(m), cx)), cx));
        }
        let facts = [
            match model.languages.as_slice() { [one] => language_name(one).to_owned(), many => tr_format!("{} languages", "{} langues", many.len()) },
            match model.voices.len() { 1 => tr("1 voice", "1 voix").to_owned(), n => tr_format!("{n} voices", "{n} voix") },
            tr_format!("{} MB", "{} Mo", megabytes(r.size(wanted))),
        ];
        let progress = fetching.map(|(_, percent, checking)| {
            div().mt(px(8.0))
                .child(div().h(px(3.0)).w_full().rounded_full().bg(t.hairline).child(div().h_full().rounded_full().bg(t.fg_muted).w(relative(percent as f32 / 100.))))
                .child(div().mt(px(4.0)).text_color(t.fg_faint).child(if checking { SharedString::from(tr("Checking the files…", "Vérification des fichiers…")) } else { tr_format!("{percent}% downloaded", "{percent} % téléchargés").into() }))
        });
        let refused = r.refused(wanted).map(download_text);
        div().id(id("card")).role(Role::Group).aria_label(name).px(px(14.0)).py(px(12.0)).text_role(typography::DESCRIPTION, cx)
            .child(div().flex().items_start().gap(px(16.0))
                .child(div().flex_1().min_w_0()
                    .child(div().flex().flex_wrap().items_center().gap(px(6.0))
                        .child(div().text_role(typography::ROW_TITLE, cx).text_color(t.fg).child(name))
                        .when(model.recommended, |d| d.child(tag(tr("Recommended", "Conseillé"), cx))))
                    .child(div().mt(px(2.0)).text_color(t.fg_muted).child(if is_fr() { model.description_fr.as_str() } else { &model.description }))
                    .child(div().mt(px(4.0)).flex().flex_wrap().gap_x(px(12.0)).text_color(t.fg_faint).children(facts.into_iter().map(|f| div().child(f))))
                    .children(progress)
                    .children(refused.map(|why| div().mt(px(4.0)).text_color(t.diag_warning).child(why))))
                .child(div().flex_none().flex().items_center().gap(px(6.0)).children(buttons)))
            .into_any_element()
    }
}

impl Render for VoiceBrowser {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let now = self.voice.read(cx).settings().read_aloud.clone();
        let search = self.search.read(cx).value().to_string();
        let mut found = {
            let r = self.reading.read(cx);
            filter(&search, &self.languages, self.smallest_first, |m| !self.downloaded_only || r.has(Wanted::Model(m)))
        };
        // Le modèle utilisé se voit toujours, même hors du filtre.
        let active = local_model(&now);
        if search.is_empty() && self.reading.read(cx).has(Wanted::Model(active)) && !found.iter().any(|m| m.id == active.id) { found.insert(0, active) }
        let cards: Vec<AnyElement> = found.into_iter().map(|m| self.card(m, &now, cx)).collect();

        let this = cx.weak_entity();
        let left: Vec<SelectOption> = all_languages().into_iter().filter(|c| !self.languages.contains(c)).map(|c| SelectOption::new(c, language_name(c))).collect();
        let languages = FieldSelect::new("voice-speakers-language", left, None, move |code, _, cx| {
            let _ = this.update(cx, |this, cx| {
                this.languages.extend(all_languages().into_iter().find(|c| *c == code.as_ref()));
                cx.notify();
            });
        }).name(tr("Filter voices by language", "Filtrer les voix par langue")).placeholder(tr("Filter by language", "Filtrer par langue")).width(px(190.0));
        let this = cx.weak_entity();
        let sorts = vec![SelectOption::new("recommended", tr("Recommended first", "Conseillés d'abord")), SelectOption::new("size", tr("Smallest", "Les plus légers"))];
        let sort = FieldSelect::new("voice-speakers-sort", sorts, Some(if self.smallest_first { "size" } else { "recommended" }.into()), move |id, _, cx| {
            let _ = this.update(cx, |this, cx| { this.smallest_first = id == "size"; cx.notify(); });
        }).name(tr("Sort voices", "Trier les voix")).width(px(190.0));
        let only = tr("Downloaded only", "Téléchargés seulement");
        let this = cx.weak_entity();
        let downloaded = toggle_named("voice-speakers-downloaded", only, self.downloaded_only, false, None, move |on, _, cx| {
            let _ = this.update(cx, |this, cx| { this.downloaded_only = on; cx.notify(); });
        }, cx);
        let chips = self.languages.iter().enumerate().map(|(i, code)| {
            let name = language_name(code);
            div().flex().items_center().h(px(26.0)).pl(px(10.0)).pr(px(2.0)).rounded(px(7.0)).bg(t.fills().field).child(name)
                .child(row_icon_button(("voice-speakers-language-remove", i), Lucide::X, tr_format!("Stop filtering by {name}", "Ne plus filtrer par {name}"), false, cx.listener(move |this, _, _, cx| {
                    this.languages.remove(i);
                    cx.notify();
                }), cx))
        }).collect::<Vec<_>>();
        let r = self.reading.read(cx);
        let adopted = r.adopted().map(|done| match done {
            Ok(0) => (tr("No voice from this list was found there.", "Aucune voix de cette liste ne s'y trouve.").to_owned(), true),
            Ok(1) => (tr("1 model added.", "1 modèle ajouté.").to_owned(), false),
            Ok(n) => (tr_format!("{n} models added.", "{n} modèles ajoutés."), false),
            Err(why) => (download_text(why).to_owned(), true),
        });
        let empty = cards.is_empty();
        div().text_role(typography::DESCRIPTION, cx)
            .child(div().px(px(14.0)).pt(px(12.0)).flex().flex_wrap().items_center().gap(px(8.0))
                .child(field(&self.search, window, cx).flex_1().min_w(px(180.0))).child(languages).child(sort))
            .child(div().px(px(14.0)).pt(px(8.0)).pb(px(12.0)).flex().flex_wrap().items_center().gap(px(8.0)).text_color(t.fg_muted)
                .children(chips).child(div().flex_1()).child(only).child(downloaded))
            .child(div().id("voice-speakers").role(Role::List).aria_label(tr("Local voices", "Voix locales")).max_h(px(420.0)).overflow_y_scroll().border_t_1().border_color(t.group_line)
                .when(empty, |d| d.child(div().px(px(14.0)).py(px(14.0)).text_color(t.fg_muted).child(tr("No voice matches.", "Aucune voix ne correspond."))))
                .children(cards.into_iter().enumerate().map(|(i, card)| div().when(i > 0, |d| d.border_t_1().border_color(t.group_line)).child(card))))
            .child(div().px(px(14.0)).py(px(10.0)).border_t_1().border_color(t.group_line).flex().items_center().gap(px(12.0))
                .child(div().flex_1().min_w_0().map(|d| match adopted {
                    Some((text, warn)) => d.text_color(if warn { t.diag_warning } else { t.fg_muted }).child(text),
                    None => d.text_color(t.fg_muted).child(tr("Already downloaded one of these with another app? Your file stays where it is.", "Déjà téléchargé un de ces modèles avec une autre app ? Ton fichier reste où il est.")),
                }))
                .child(Button::new("voice-speakers-adopt").icon(Lucide::FolderOpen).disabled(r.adopting() || r.fetching().is_some())
                    .label(if r.adopting() { tr("Checking…", "Vérification…") } else { tr("Use an existing file", "Prendre un fichier existant") })
                    .on_click(cx.listener(|this, _, w, cx| this.pick(w, cx)))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dev_ins_309_une_voix_se_cherche_par_sa_langue() {
        let names = |search: &str, languages: &[&str], smallest| filter(search, languages, smallest, |_| true).iter().map(|m| m.id.as_str()).collect::<Vec<_>>();
        assert_eq!(names("", &["fr"], false)[..3], ["kokoro-82m", "qwen3-tts-1.7b", "qwen3-tts-0.6b"], "les conseillés d'abord");
        assert_eq!(names("", &["fr"], true)[0], "gradium-phonon-french");
        assert_eq!(names("pocket allemand", &[], false), ["pocket-tts-german"]);
        assert!(names("plapre", &["fr"], false).is_empty() && filter("", &[], false, |_| false).is_empty());
    }
}
