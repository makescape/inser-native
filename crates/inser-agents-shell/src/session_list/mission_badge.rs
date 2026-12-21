//! DEV-INS-8, AC-5.9 : la pastille de mission sur la ligne de la session du coordinateur. Posée
//! par une alerte au premier plan (`Missions::badged`, un épisode durable, une alerte), elle
//! s'efface à l'ouverture de cette session, d'où qu'elle vienne (liste, palette, notification :
//! `AgentsEvent::SessionOpened`). Une alerte arrivée alors que cette session est déjà affichée
//! dans un volet de la vue Sessions n'en laisse pas : la liste l'efface aussitôt. Aucun appel au harness ici ; la logique vit dans
//! `inser_agents::review::missions`.

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::{AnyElement, App, Context, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, Subscription, div, px};
use inser_agents::review::missions::Missions;
use inser_agents::store::{AgentsEvent, AgentsStore, View};
use inser_core::i18n::tr;
use inser_ui::TokensExt;
use inser_ui::primitives::Lucide;

use super::SessionList;

/// Le nom accessible et l'aide de la pastille.
pub fn spoken() -> &'static str {
    tr("Mission needs your attention", "La mission demande ton attention")
}

/// La session `id` porte une pastille de mission.
pub(super) fn badged(id: &str, cx: &App) -> bool {
    cx.try_global::<MissionsSeen>().is_some_and(|m| m.0.read(cx).badged(id))
}

/// La session `id` est sous les yeux : vue Sessions, dans un volet affiché.
fn visible(store: &AgentsStore, id: &str) -> bool {
    store.view == View::Sessions && store.shown_panes().iter().any(|p| p == id)
}

/// Les abonnements de la liste : redessiner quand une pastille change, l'effacer quand la
/// session du coordinateur s'ouvre ou quand l'alerte arrive sur une session déjà visible.
pub(super) fn follow(store: &gpui_kit::Entity<AgentsStore>, cx: &mut Context<SessionList>) -> [Subscription; 2] {
    let missions = Missions::global(cx);
    cx.set_global(MissionsSeen(missions.clone()));
    [
        cx.observe(&missions, |_, missions, cx| {
            let store = AgentsStore::global(cx);
            let seen: Vec<String> =
                store.read(cx).shown_panes().into_iter().filter(|id| missions.read(cx).badged(id) && visible(store.read(cx), id)).collect();
            if !seen.is_empty() {
                missions.update(cx, |m, cx| seen.iter().for_each(|id| m.clear_badge(id, cx)));
            }
            cx.notify();
        }),
        cx.subscribe(store, move |_, _, event: &AgentsEvent, cx| {
            if let AgentsEvent::SessionOpened(id) = event {
                let id = id.clone();
                Missions::global(cx).update(cx, |m, cx| m.clear_badge(&id, cx));
            }
        }),
    ]
}

/// Les missions, lisibles au rendu de la liste (posé par [`follow`]).
struct MissionsSeen(gpui_kit::Entity<Missions>);
impl gpui_kit::Global for MissionsSeen {}

/// La pastille de la ligne `id`, annoncée et décrite.
pub(super) fn badge(id: &str, cx: &App) -> AnyElement {
    let t = cx.tokens();
    let text: SharedString = spoken().into();
    let tooltip = text.clone();
    div()
        .id(SharedString::from(format!("agents-session-mission-badge-{id}")))
        .test_support()
        .role(gpui_kit::Role::Label)
        .aria_label(text)
        .flex_none()
        .text_color(t.diag_warning)
        .tooltip(move |w, cx| inser_ui::primitives::tooltip(tooltip.clone(), w, cx))
        .child(Icon::new(Lucide::ListChecks).with_size(px(12.0)))
        .into_any_element()
}

#[cfg(test)]
mod tests;
