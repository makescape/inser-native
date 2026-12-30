//! Une clé d'API. Elle passe d'Inser à ses programmes par leur entrée, jamais par une ligne de
//! commande ni par leur environnement ; rien ne l'écrit, pas même un message d'erreur.
use std::fmt;

use serde::{Deserialize, Serialize};

const LONGEST: usize = 4096;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Secret(String);

impl Secret {
    /// Ce qui a été saisi, s'il a la forme d'une clé : ni une adresse, ni un texte avec des espaces.
    pub fn parse(typed: &str) -> Option<Self> {
        let key = typed.trim();
        let plain = !key.is_empty() && key.len() <= LONGEST && key.bytes().all(|b| (b'!'..=b'~').contains(&b));
        (plain && !key.contains("://")).then(|| Self(key.to_owned()))
    }

    /// À n'utiliser que pour l'envoyer au service, ou la ranger.
    pub fn expose(&self) -> &str { &self.0 }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str("Secret(***)") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_never_shows_and_is_checked() {
        let key = Secret::parse("  sk-abc\"\\123 \n").unwrap();
        assert_eq!((key.expose(), format!("{key:?}").as_str()), ("sk-abc\"\\123", "Secret(***)"));
        for wrong in ["", "  ", "deux mots", "https://exemple.fr", "clé", "a\nb", &"a".repeat(4097)] { assert!(Secret::parse(wrong).is_none(), "{wrong}") }
    }
}
