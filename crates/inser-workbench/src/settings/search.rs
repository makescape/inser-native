//! Filtre de la page des réglages (features/settings/search.ts) : insensible à la casse
//! et aux accents, chaque mot de la requête doit figurer quelque part dans le texte.

use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

pub fn normalize(text: &str) -> String {
    text.nfd().filter(|c| !is_combining_mark(*c)).collect::<String>().to_lowercase()
}

/// Vrai si tous les mots de `query` apparaissent dans l'un des `texts`.
pub fn matches(query: &str, texts: &[&str]) -> bool {
    let q = normalize(query);
    let words: Vec<&str> = q.split_whitespace().collect();
    if words.is_empty() {
        return true;
    }
    let haystack = normalize(&texts.join(" "));
    words.iter().all(|w| haystack.contains(w))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filtre_casse_et_accents_ignores_tous_les_mots_requis() {
        assert!(matches("", &["Éditeur"]));
        assert!(matches("editeur", &["Éditeur"]));
        assert!(matches("POLICE taille", &["Taille de police"]));
        assert!(matches("police terminal", &["Terminal", "Taille de police"]));
        assert!(!matches("police icones", &["Taille de police"]));
    }
}
