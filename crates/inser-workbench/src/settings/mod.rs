//! Réglages de l'éditeur : page (features/settings/SettingsPage.tsx) et ses contrôles.
//! Le modèle (`inser_ui::settings`) est partagé : l'éditeur et le terminal le lisent.

mod controls;
pub mod languages;
mod page;
pub mod search;
#[cfg(test)]
mod store;

pub use inser_ui::settings::{IconTheme, NumberSetting, Settings, SettingsHandle, SettingsStore};
pub use page::{EditorSettings, SectionId};

pub(crate) use page::init;
