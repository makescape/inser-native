//! Le nettoyage du texte dicté : avec quel modèle, selon quelles consignes.
use gpui_kit::component::input::{InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::{AnyElement, App, AppContext as _, Context, Entity, IntoElement as _, ParentElement as _, SharedString, Styled as _, Subscription, Window, div, px};
use inser_agents::store::{AgentsStore, RewriteWith};
use inser_agents_ui::thread::dictation::Voice;
use inser_agents_ui::thread::dictation::cleaning::INSTRUCTIONS;
use inser_agents_ui::thread::dictation::settings::{CleanUp, MAX_CUE, MAX_INSTRUCTIONS};
use inser_agents_ui::thread::model_picker::{CatalogInstance, model_choice};
use inser_agents_ui::widgets::settings_ui::{FieldSelect, SelectOption, field};
use inser_agents::model_choice::ModelChoice;
use inser_core::i18n::tr;
use inser_ui::TokensExt as _;
use inser_ui::typography::{self, Typography as _};

use super::Line;

/// Les deux champs à saisir, qui gardent leur curseur d'un dessin à l'autre.
pub(super) struct CleanUpFields { instructions: Entity<TextareaState>, cue: Entity<InputState>, _subscriptions: [Subscription; 2] }

impl CleanUpFields {
    pub fn new<T: 'static>(voice: &Entity<Voice>, window: &mut Window, cx: &mut Context<T>) -> Self {
        let now = voice.read(cx).settings().clean_up.clone();
        let instructions = cx.new(|cx| {
            let mut s = TextareaState::new(window, cx).auto_grow(4, 14);
            s.set_value(now.instructions, window, cx);
            s
        });
        let cue = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder(tr("sorry", "non pardon"));
            s.set_value(now.cue, window, cx);
            s
        });
        let short = |value: SharedString, most: usize| value.chars().take(most).collect::<String>();
        let (first, second) = (voice.clone(), voice.clone());
        let subscriptions = [
            cx.subscribe(&instructions, move |_, field, event: &InputEvent, cx| {
                if !matches!(event, InputEvent::Change) { return }
                let value = short(field.read(cx).value(), MAX_INSTRUCTIONS);
                first.update(cx, |v, cx| v.edit(|s| s.clean_up.instructions = value, cx));
            }),
            cx.subscribe(&cue, move |_, field, event: &InputEvent, cx| {
                if !matches!(event, InputEvent::Change) { return }
                let value = short(field.read(cx).value(), MAX_CUE).trim().to_owned();
                second.update(cx, |v, cx| v.edit(|s| s.clean_up.cue = value, cx));
            }),
        ];
        Self { instructions, cue, _subscriptions: subscriptions }
    }
}

/// « claude|perso » : un moteur et l'un de ses comptes.
fn key(engine: &str, account: Option<&str>) -> String { format!("{engine}|{}", account.unwrap_or_default()) }

fn accounts(store: &AgentsStore) -> Vec<SelectOption> {
    store.rewrite_engines().into_iter().flat_map(|e| {
        let accounts = store.session_accounts(&e.id);
        let one = accounts.is_empty().then(|| SelectOption::new(key(&e.id, None), e.name.clone()));
        one.into_iter().chain(accounts.into_iter().map(|a| SelectOption::new(key(&e.id, Some(&a.account.id)), format!("{} · {}", e.name, inser_agents::settings::setup::account_name(&a.account))))).collect::<Vec<_>>()
    }).collect()
}

pub(super) fn rows(line: &Line, fields: &CleanUpFields, now: &CleanUp, window: &Window, cx: &mut App) -> Vec<AnyElement> {
    let t = *cx.tokens();
    let store = AgentsStore::try_global(cx);
    let offered = store.as_ref().is_some_and(|s| s.read(cx).rewrite_offered());
    // Interdits par l'organisation, les moteurs capables ne se mettent pas à jour : le motif est le sien.
    let ruled = store.as_ref().filter(|_| !offered).and_then(|s| s.read(cx).rewrite_lock());
    let help: SharedString = if let Some(ruled) = ruled { ruled.into() } else if !offered { tr("This engine can't clean up a text yet. Update it to use this.", "Ce moteur ne sait pas encore nettoyer un texte. Mets-le à jour pour t'en servir.").into() }
        else { tr("A model fixes punctuation, numbers, lists and corrections. It receives the text and your draft, never your voice.", "Un modèle corrige la ponctuation, les nombres, les listes et les reprises. Il reçoit le texte et ton brouillon, jamais ta voix.").into() };
    let mut rows = vec![line.switch_if("voice-clean", tr("Clean up the text", "Nettoyer le texte"), help, (now.on, false), offered || now.on, |s, on| s.clean_up.on = on, cx)];
    let (true, true, Some(store)) = (now.on, offered, store) else { return rows };

    let with = RewriteWith { engine: now.engine.clone(), account: now.account.clone(), ..Default::default() };
    let (options, target) = { let s = store.read(cx); (accounts(s), s.rewrite_target(&with)) };
    let Some((engine, account)) = target else { return rows };
    let voice = line.voice.clone();
    let who = FieldSelect::new("voice-clean-account", options, Some(key(&engine, account.as_deref()).into()), move |value, _, cx| {
        let Some((engine, account)) = value.split_once('|') else { return };
        let (engine, account) = (engine.to_owned(), Some(account.to_owned()).filter(|a| !a.is_empty()));
        voice.update(cx, |v, cx| v.edit(|s| {
            // Un modèle n'existe que chez son moteur.
            if s.clean_up.engine.as_deref() != Some(&engine) { s.clean_up.model = None }
            (s.clean_up.engine, s.clean_up.account) = (Some(engine), account);
        }, cx));
    }).name(tr("Account", "Compte")).width(px(260.0));
    rows.push(line.draw("voice-clean-account-row", tr("Account", "Compte"), tr("The account that does it, and pays for it.", "Le compte qui s'en charge, et dont le quota sert."), now.engine.is_some(), |s| (s.clean_up.engine, s.clean_up.account, s.clean_up.model) = (None, None, None), who, true, cx));

    let state = model_choice(&engine, &ModelChoice { model: now.model.clone(), effort: None }, &CatalogInstance::Default, cx);
    let mut models = vec![SelectOption::new("", tr("Automatic: fast", "Automatique : rapide"))];
    models.extend(state.models.unwrap_or_default().into_iter().map(|m| SelectOption::new(m.id.clone(), m.name.clone())));
    // Un modèle qui n'est plus au catalogue reste montré : c'est lui qui servira.
    if let Some(id) = &now.model && !models.iter().any(|m| m.value == id.as_str()) { models.push(SelectOption::new(id.clone(), id.clone())) }
    let voice = line.voice.clone();
    let which = FieldSelect::new("voice-clean-model", models, Some(now.model.clone().unwrap_or_default().into()), move |id, _, cx| {
        voice.update(cx, |v, cx| v.edit(|s| s.clean_up.model = (!id.is_empty()).then(|| id.to_string()), cx))
    }).name(tr("Cleanup model", "Modèle du nettoyage")).width(px(260.0));
    rows.push(line.draw("voice-clean-model-row", tr("Model", "Modèle"), tr("A small model is enough: it answers in a few seconds.", "Un petit modèle suffit : il répond en quelques secondes."), now.model.is_some(), |s| s.clean_up.model = None, which, true, cx));

    let (voice, instructions) = (line.voice.clone(), fields.instructions.clone());
    let options = vec![SelectOption::new("usual", tr("Built-in", "D'origine")), SelectOption::new("own", tr("Your own", "Les tiennes"))];
    let rules = FieldSelect::new("voice-clean-rules", options, Some(if now.custom { "own" } else { "usual" }.into()), move |value, window, cx| {
        let own = value.as_ref() == "own";
        voice.update(cx, |v, cx| v.edit(|s| s.clean_up.custom = own, cx));
        // Celles d'origine servent de point de départ aux tiennes.
        if own && instructions.read(cx).value().trim().is_empty() { instructions.update(cx, |s, cx| s.set_value(INSTRUCTIONS, window, cx)) }
    }).name(tr("Instructions", "Consignes")).width(px(260.0));
    let help = if now.custom { tr("What the model does with the text.", "Ce que le modèle fait du texte.") } else { tr("Punctuation, numbers, lists and spoken corrections. Your words stay yours.", "Ponctuation, nombres, listes et reprises. Tes mots restent les tiens.") };
    rows.push(line.draw("voice-clean-rules-row", tr("Instructions", "Consignes"), help, now.custom, |s| s.clean_up.custom = false, rules, true, cx));
    if now.custom {
        rows.push(div().px(px(14.0)).pb(px(12.0)).child(div().min_h(px(64.0)).w_full().rounded(px(6.0)).bg(t.fills().field).px(px(10.0)).py(px(4.0))
            .text_role(typography::INPUT, cx).text_color(t.fg)
            .child(inser_ui::field::flush_textarea(Textarea::new(&fields.instructions).appearance(false).aria_label(tr("Your instructions", "Tes consignes")), typography::INPUT, cx))).into_any_element());
    }
    rows.push(line.draw("voice-clean-cue-row", tr("Correction cue", "Mot de reprise"), tr("What you say to correct yourself, such as “scratch that”.", "Ce que tu dis pour te reprendre, comme « non pardon »."), !now.cue.is_empty(), |s| s.clean_up.cue.clear(), field(&fields.cue, window, cx).w(px(260.0)), true, cx));
    rows
}
