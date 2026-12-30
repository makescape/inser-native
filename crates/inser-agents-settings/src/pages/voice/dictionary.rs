//! Le dictionnaire de la dictée : des termes à écrire à ta façon, et ce que le modèle entend
//! parfois à leur place. Le tien, ou celui d'un projet.
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _, Subscription, Window, div, px};
use inser_agents_ui::thread::dictation::Voice;
use inser_agents_ui::thread::dictation::settings::{Refused, add_term, add_variant};
use inser_agents_ui::widgets::settings_ui::{Button, Tone, field, on_escape, row_icon_button};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt as _;
use inser_ui::primitives::Lucide;
use inser_ui::typography::{self, Typography as _};
use inser_voice::text::{Term, parse_term, parse_terms};

struct Variant { term: String, input: Entity<InputState>, _events: Subscription }

pub struct DictionaryEditor {
    voice: Entity<Voice>,
    /// La clé d'un projet ; aucun : ton dictionnaire.
    project: Option<String>,
    typed: Entity<InputState>,
    /// Le texte refusé : Entrée émet aussi un `Change`, sans que rien n'ait changé.
    sent: String,
    variant: Option<Variant>,
    refused: Option<&'static str>,
    _subscriptions: [Subscription; 2],
}

fn reason(why: Refused) -> &'static str {
    match why {
        Refused::Known => tr("This spelling is already in the dictionary.", "Cette écriture est déjà dans le dictionnaire."),
        Refused::Full => tr("The dictionary is full: 100 terms, 8 variants each.", "Le dictionnaire est plein : 100 termes, 8 variantes chacun."),
    }
}

fn too_long() -> &'static str { tr("Write terms of at most 50 characters.", "Écris des termes de 50 caractères au plus.") }

impl DictionaryEditor {
    pub fn new(voice: Entity<Voice>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let typed = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Add words, separated by commas", "Ajoute des mots, séparés par des virgules")));
        let events = cx.subscribe_in(&typed, window, |this, _, event, window, cx| match event {
            InputEvent::PressEnter { .. } => this.add(window, cx),
            InputEvent::Change if this.typed.read(cx).value() != this.sent => {
                this.refused = None;
                cx.notify();
            }
            _ => {}
        });
        let changed = cx.observe(&voice, |_, _, cx| cx.notify());
        Self { voice, project: None, typed, sent: String::new(), variant: None, refused: None, _subscriptions: [events, changed] }
    }

    pub fn show_project(&mut self, project: String, cx: &mut Context<Self>) {
        (self.project, self.variant, self.refused) = (Some(project), None, None);
        cx.notify();
    }

    fn terms(&self, cx: &Context<Self>) -> Vec<Term> {
        let settings = self.voice.read(cx).settings();
        match &self.project {
            None => settings.terms.clone(),
            Some(project) => settings.project_terms.get(project).cloned().unwrap_or_default(),
        }
    }

    /// Faux si rien n'a pu être enregistré.
    fn keep(&self, terms: Vec<Term>, cx: &mut Context<Self>) -> bool {
        let project = self.project.clone();
        self.voice.update(cx, |v, cx| {
            v.edit(|s| match project {
                None => s.terms = terms,
                Some(project) if terms.is_empty() => { s.project_terms.remove(&project); }
                Some(project) => { s.project_terms.insert(project, terms); }
            }, cx);
            !v.save_failed()
        })
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.typed.read(cx).value();
        if typed.trim().is_empty() { return }
        self.sent = typed.to_string();
        cx.notify();
        let Some(new) = parse_terms(&typed) else { return self.refused = Some(too_long()) };
        let mut terms = self.terms(cx);
        let (mut added, mut refused) = (0, None);
        for term in new {
            match add_term(&mut terms, term, true) {
                Ok(()) => added += 1,
                Err(why) => refused = refused.or(Some(why)),
            }
        }
        // Un terme déjà connu, dans une liste collée, n'empêche pas les autres.
        self.refused = refused.filter(|why| added == 0 || *why == Refused::Full).map(reason);
        if added > 0 && self.keep(terms, cx) { self.typed.update(cx, |s, cx| s.set_value("", window, cx)) }
    }

    fn ask_variant(&mut self, term: String, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("What it hears", "Ce qu'il entend")));
        let events = cx.subscribe_in(&input, window, |this, _, event, _, cx| match event {
            InputEvent::PressEnter { .. } => this.add_variant(cx),
            InputEvent::Blur => {
                this.variant = None;
                cx.notify();
            }
            _ => {}
        });
        input.update(cx, |s, cx| s.focus(window, cx));
        (self.variant, self.refused) = (Some(Variant { term, input, _events: events }), None);
        cx.notify();
    }

    fn add_variant(&mut self, cx: &mut Context<Self>) {
        let Some(variant) = &self.variant else { return };
        let heard = variant.input.read(cx).value();
        if heard.trim().is_empty() { return }
        cx.notify();
        let Some(heard) = parse_term(&heard.replace('=', " ")) else { return self.refused = Some(too_long()) };
        let mut terms = self.terms(cx);
        let Some(at) = terms.iter().position(|t| t.term == variant.term) else { return };
        match add_variant(&mut terms, at, heard.term) {
            Ok(()) => if self.keep(terms, cx) { self.variant = None },
            Err(why) => self.refused = Some(reason(why)),
        }
    }
}

impl Render for DictionaryEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let scope = if self.project.is_some() { "voice-project" } else { "voice" };
        let chips: Vec<_> = self.terms(cx).into_iter().enumerate().map(|(i, Term { term, heard })| {
            let (asked, gone) = (term.clone(), term.clone());
            let typing = self.variant.as_ref().filter(|v| v.term == term).map(|v| v.input.clone());
            div().flex().items_center().gap(px(4.0)).min_h(px(30.0)).pl(px(10.0)).pr(px(3.0)).rounded(px(8.0)).bg(t.fills().field).max_w_full()
                .text_role(typography::DESCRIPTION, cx)
                .child(div().min_w_0().text_color(t.fg).child(term.clone()))
                .when(!heard.is_empty(), |d| d.child(div().min_w_0().text_color(t.fg_muted).child(format!("← {}", heard.join(", ")))))
                .map(|d| match typing {
                    Some(input) => d.child(field(&input, window, cx).w(px(150.0)).on_key_down(on_escape({
                        let this = cx.weak_entity();
                        move |_, cx| { let _ = this.update(cx, |this, cx| { this.variant = None; cx.notify(); }); }
                    }))),
                    None => d.child(Button::new(format!("{scope}-term-variant-{i}")).tone(Tone::Ghost).label(tr("Variant", "Variante"))
                        .name(tr_format!("Add what the model hears instead of {asked}", "Ajouter ce que le modèle entend à la place de {asked}"))
                        .disabled(heard.len() >= inser_voice::text::MAX_HEARD)
                        .on_click(cx.listener(move |this, _, window, cx| this.ask_variant(asked.clone(), window, cx)))),
                })
                .child(row_icon_button(format!("{scope}-term-remove-{i}"), Lucide::X, tr_format!("Remove {gone}", "Retirer {gone}"), false, cx.listener(move |this, _, _, cx| {
                    let mut terms = this.terms(cx);
                    terms.retain(|t| t.term != gone);
                    this.keep(terms, cx);
                }), cx))
        }).collect();
        div().px(px(14.0)).py(px(12.0)).flex().flex_col().gap(px(10.0))
            .child(div().flex().items_center().gap(px(8.0))
                .child(field(&self.typed, window, cx).flex_1())
                .child(Button::new(format!("{scope}-term-add")).icon(Lucide::Plus).label(tr("Add", "Ajouter")).on_click(cx.listener(|this, _, w, cx| this.add(w, cx)))))
            .when(!chips.is_empty(), |d| d.child(div().flex().flex_wrap().gap(px(6.0)).children(chips)))
            .when_some(self.refused, |d, why| d.child(div().text_role(typography::DESCRIPTION, cx).text_color(t.diag_warning).child(why)))
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use gpui_kit::{Focusable as _, TestAppContext};
    use inser_agents_ui::thread::dictation::{self, Listener};

    use super::*;

    struct Silent;
    impl Listener for Silent {
        fn send(&self, _: &inser_voice::protocol::Command) -> Result<(), String> { Ok(()) }
        fn stop(&self) {}
    }

    /// Un refus reste lisible après Entrée, et part quand on écrit autre chose.
    #[gpui_kit::test]
    fn un_terme_trop_long_se_dit_apres_entree(cx: &mut TestAppContext) {
        crate::test_support::fresh(cx);
        let models = tempfile::tempdir().unwrap();
        let voice = cx.update(|cx| {
            dictation::init(Rc::new(Silent), futures::channel::mpsc::unbounded().1, inser_voice::store::Store::new(models.path()), None, cx);
            dictation::voice(cx).unwrap()
        });
        let (view, cx) = cx.add_window_view(|window, cx| DictionaryEditor::new(voice, window, cx));
        view.update_in(cx, |v, window, cx| v.typed.focus_handle(cx).focus(window, cx));
        cx.simulate_input(&"a".repeat(51));
        cx.simulate_keystrokes("enter");
        view.read_with(cx, |v, _| assert_eq!(v.refused, Some(too_long())));
        cx.simulate_input("b");
        view.read_with(cx, |v, _| assert_eq!(v.refused, None));
    }
}
