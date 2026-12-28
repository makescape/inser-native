//! Mode Agents — les vues partagées, sur le modèle `inser-agents` :
//!
//! - [`widgets`] : briques communes (logos des moteurs, états, notifications, menu du fil, copie,
//!   poignée de largeur, briques des réglages, Markdown du fil) ;
//! - [`thread`] : le fil d'une session et son compositeur (`features/agents/thread/*.tsx`) ;
//! - [`review`] : la colonne de revue (`features/agents/review/*.tsx`).
//!
//! Voir `API.md` pour la liste des éléments publics. Le fil reprend l'apparence de T3 Code
//! (MIT, © 2026 T3 Tools Inc.), comme l'original : voir THIRD_PARTY_NOTICES.md de l'app d'origine.

pub mod device_review;
pub mod review;
pub mod ssh;
pub mod syntax;
#[cfg(test)]
pub(crate) mod test_wait;
pub mod theme;
pub mod thread;
pub mod widgets;

use gpui_kit::{App, Context};
use inser_agents::settings::pages::{NamedPage, SettingsPage};
use inser_agents::store::{AgentsEvent, AgentsStore};

/// QuickStart et les réglages vivent dans la fenêtre principale. Une commande explicite
/// d'un fil détaché les y affiche en laissant la session dans sa fenêtre.
fn main_command(from: Option<&str>, cx: &mut App, run: impl FnOnce(&mut AgentsStore, &mut Context<AgentsStore>)) {
    AgentsStore::global(cx).update(cx, |s, cx| {
        run(s, cx);
        if from.is_some_and(|id| s.is_detached(id)) {
            cx.emit(AgentsEvent::FocusMain);
        }
    });
}

pub fn open_development(from: Option<&str>, cx: &mut App) {
    main_command(from, cx, |s, cx| s.open_settings(Some(SettingsPage::Named(NamedPage::Flags)), cx));
}

/// La page Développement, amenée sur un drapeau : sa ligne visible et repérée.
pub fn open_development_flag(from: Option<&str>, flag: &str, cx: &mut App) {
    main_command(from, cx, |s, cx| s.open_settings_flag(flag, cx));
}

#[cfg(test)]
fn main_activations(
    store: &gpui_kit::Entity<AgentsStore>,
    cx: &mut gpui_kit::TestAppContext,
) -> (std::rc::Rc<std::cell::Cell<usize>>, gpui_kit::Subscription) {
    let count = std::rc::Rc::new(std::cell::Cell::new(0));
    let events = cx.update(|cx| {
        let count = count.clone();
        cx.subscribe(store, move |_, ev: &AgentsEvent, _| {
            if matches!(ev, AgentsEvent::FocusMain) {
                count.set(count.get() + 1);
            }
        })
    });
    (count, events)
}

/// Installe les raccourcis propres au fil et au compositeur. Appeler après `inser_agents::init`.
pub fn init(cx: &mut App) {
    thread::init(cx);
    review::init(cx);
}
