//! Mode Agents — les réglages : la navigation (`settings/SettingsNav.tsx`), le panneau
//! (`AgentsSettings.tsx`) et chaque page (`settings/*Page.tsx`), sur le modèle `inser-agents`
//! (`settings::*`, stores) et les briques d'`inser-agents-ui` (`widgets::settings_ui`).
//!
//! Démarrage : `inser_agents::init(cx)`, `inser_agents_ui::init(cx)`, puis [`init`]. Vues :
//! [`AgentsSettings`] (écran complet), [`SettingsNav`] et [`SettingsPanel`] (séparées, pour la
//! barre latérale et le corps du mode Agents), [`pages::build_page`] pour une page seule.

pub mod controls;
pub mod nav;
pub mod pages;
pub(crate) mod reveal;
pub mod roles;
pub mod screen;
pub mod widgets;

#[cfg(test)]
mod product_name_tests;
#[cfg(test)]
pub(crate) mod test_support;

pub use nav::{SettingsNav, page_icon};
pub use screen::{AgentsSettings, SettingsPanel};

pub use inser_agents::settings::pages::{NamedPage, SettingsPage};

use gpui_kit::App;

/// Raccourcis de la navigation, du panneau et des champs numériques.
pub fn init(cx: &mut App) {
    controls::init(cx);
    nav::init(cx);
    screen::init(cx);
}
