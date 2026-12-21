//! Langue des textes d'inser. Les données de l'utilisateur et les réponses des
//! services ne passent jamais dans un dictionnaire de remplacement.
//!
//! Les menus natifs, les commandes et les tâches de fond partagent le choix fait
//! au lancement. Les deux versions d'un texte vivent au même endroit et les
//! arguments des deux formats sont contrôlés par le compilateur.

use serde::{Deserialize, Serialize};
use std::cell::Cell;
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Language {
    #[default]
    #[serde(rename = "en")]
    English,
    #[serde(rename = "fr")]
    French,
}

impl Language {
    pub const ALL: [Self; 2] = [Self::English, Self::French];

    pub fn code(self) -> &'static str {
        match self {
            Self::English => "en",
            Self::French => "fr",
        }
    }

    /// Noms dans leur propre langue, même quand l'autre langue est active.
    pub fn name(self) -> &'static str {
        match self {
            Self::English => "English",
            Self::French => "Français",
        }
    }
}

static LANGUAGE: OnceLock<Language> = OnceLock::new();

/// Une fois au démarrage, avant de créer menus et commandes.
pub fn init(language: Language) {
    if LANGUAGE.set(language).is_err() && LANGUAGE.get() != Some(&language) {
        eprintln!("inser: language already selected, restart to apply the change");
    }
}

thread_local! {
    static OVERRIDE: Cell<Option<Language>> = const { Cell::new(None) };
}

/// Force une langue le temps d'un rendu synchrone, sans modifier les autres
/// fils d'exécution. Permet de vérifier les deux traductions dans le même test.
pub fn with_language<T>(language: Language, render: impl FnOnce() -> T) -> T {
    struct Restore(Option<Language>);
    impl Drop for Restore {
        fn drop(&mut self) {
            OVERRIDE.set(self.0);
        }
    }
    let _guard = Restore(OVERRIDE.replace(Some(language)));
    render()
}

pub fn current() -> Language {
    OVERRIDE.get().unwrap_or_else(|| LANGUAGE.get().copied().unwrap_or_default())
}

pub fn is_fr() -> bool {
    current() == Language::French
}

#[inline]
pub fn tr(english: &'static str, french: &'static str) -> &'static str {
    if is_fr() { french } else { english }
}

/// Comme `format!`, avec le format anglais puis le format français.
#[macro_export]
macro_rules! tr_format {
    ($english:literal, $french:literal $(, $($args:tt)*)?) => {
        if $crate::i18n::is_fr() {
            ::std::format!($french $(, $($args)*)?)
        } else {
            ::std::format!($english $(, $($args)*)?)
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn english_by_default_and_scoped_french() {
        let project = "À faire";
        assert_eq!(current(), Language::English);
        assert_eq!(tr("Save", "Enregistrer"), "Save");
        with_language(Language::French, || {
            assert_eq!(tr("Save", "Enregistrer"), "Enregistrer");
            assert_eq!(tr_format!("Open {project}", "Ouvrir {project}"), "Ouvrir À faire");
            with_language(Language::English, || assert!(!is_fr()));
            assert!(is_fr());
            assert_eq!(std::thread::spawn(current).join().unwrap(), Language::English);
        });
        assert_eq!(tr_format!("Open {project}", "Ouvrir {project}"), "Open À faire");
        assert_eq!(tr_format!("{} of {total}", "{} sur {total}", 2, total = 4), "2 of 4");
    }

    #[test]
    fn language_is_restored_on_interrupted_render() {
        let _ = std::panic::catch_unwind(|| with_language(Language::French, || panic!("test")));
        assert_eq!(current(), Language::English);
    }
}
