//! La confirmation d'un changement de source du harness (build de développement), commune aux
//! réglages et au diagnostic : le paquet préparé est prêt, et ce que le changement arrêterait.

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{AnyElement, App, InteractiveElement as _, IntoElement, ParentElement as _, Role, SharedString, StatefulInteractiveElement as _, Styled as _, div, px};
use inser_agents::harness::source::{HarnessSource, HarnessSourceModel, engine_updating, ready_line, updating_reason};
use inser_agents::store::AgentsStore;
use inser_agents::harness::update::running_sentence;
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt as _;
use inser_ui::typography::{self, Typography as _};

use super::settings_ui::{Button, Tone};

/// Le bouton qui confirme un changement de source pendant des tours en cours.
fn switch_label(turns: usize, source: HarnessSource) -> String {
    match turns {
        0 => tr_format!("Switch to {}", "Passer à {}", source.name()),
        1 => tr_format!("Stop the agent and switch to {}", "Arrêter l'agent et passer à {}", source.name()),
        n => tr_format!("Stop {n} agents and switch to {}", "Arrêter les {n} agents et passer à {}", source.name()),
    }
}

/// La confirmation d'un paquet préparé : prêt, les agents qu'elle arrêterait, une mise à jour de
/// moteur qui la retient ; « Passer à… » et « Annuler ».
/// `locked` : « Continuer » choisi ; le bouton attend, la préparation reste.
pub fn confirmation(locked: bool, cx: &App) -> Option<AnyElement> {
    let ready = HarnessSourceModel::ready_of(cx)?;
    // Lue en direct : le bouton revient dès que la mise à jour finit.
    let updating = AgentsStore::try_global(cx).is_some_and(|store| engine_updating(store.read(cx)));
    let t = *cx.tokens();
    let line = |id: &'static str, text: String, color| {
        let text = SharedString::from(text);
        div().id(id).test_support().role(Role::Label).aria_label(text.clone()).text_role(typography::DESCRIPTION, cx).text_color(color).child(text)
    };
    Some(
        div().id("harness-source-ready").mt(px(8.0)).flex().flex_wrap().items_center().gap(px(8.0))
            .child(line("harness-source-ready-text", ready_line(&ready), t.fg_soft))
            .when_some(running_sentence(ready.turns), |d, text| d.child(line("harness-source-confirm-text", text, t.diag_warning)))
            .when(updating, |d| d.child(line("harness-source-ready-updating", updating_reason().into(), t.diag_warning)))
            .child(Button::new("harness-source-confirm").tone(Tone::Warn).disabled(updating || locked).label(switch_label(ready.turns, ready.prepared.source))
                .on_click(|_, _, cx| HarnessSourceModel::answer(true, cx)))
            .child(Button::new("harness-source-cancel").tone(Tone::Ghost).label(tr("Cancel", "Annuler")).on_click(|_, _, cx| HarnessSourceModel::answer(false, cx)))
            .into_any_element(),
    )
}
