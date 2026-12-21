//! Port de `settings/secretField.ts` — ce que le formulaire sait d'un champ de valeur secrète
//! (valeur d'identité, clé d'API) : `filled`, jamais la valeur. La valeur ne vit que dans le champ
//! masqué de la vue (un `Input` en mode mot de passe) et se lit à l'envoi par [`SecretField::take`],
//! qui vide aussitôt le champ. Démonté sans envoi, la vue vide le champ aussi.
//!
//! Attributs du champ dans l'original (`SECRET_INPUT`) : masqué, sans saisie automatique,
//! correcteur ni gestionnaire de mots de passe — à reproduire par la vue.

/// État d'un champ secret, sans la valeur.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SecretField {
    /// Une valeur faite d'espaces compte pour vide.
    pub trim: bool,
    /// Le champ n'est pas vide.
    pub filled: bool,
}

impl SecretField {
    pub fn new(trim: bool) -> Self {
        Self { trim, filled: false }
    }

    fn has(&self, value: &str) -> bool {
        if self.trim { !value.trim().is_empty() } else { !value.is_empty() }
    }

    /// Le champ a changé : seule sa présence est retenue.
    pub fn on_change(&mut self, value: &str) {
        self.filled = self.has(value);
    }

    /// La valeur saisie (`None` si vide), prise dans `input` qui est vidé aussitôt.
    pub fn take(&mut self, input: &mut String) -> Option<String> {
        if !self.has(input) {
            return None;
        }
        self.filled = false;
        Some(std::mem::take(input))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn take_vide_le_champ() {
        let mut f = SecretField::new(true);
        let mut input = String::from("  ");
        f.on_change(&input);
        assert!(!f.filled);
        assert_eq!(f.take(&mut input), None);
        input = "sk-FAKE-123456".into();
        f.on_change(&input);
        assert!(f.filled);
        assert_eq!(f.take(&mut input).as_deref(), Some("sk-FAKE-123456"));
        assert!(input.is_empty() && !f.filled);
        assert!(!format!("{f:?}").contains("FAKE"));
    }
}
