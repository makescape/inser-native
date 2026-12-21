//! Rôles typographiques propres aux pages de réglages, composés à partir des jetons
//! partagés (`inser_ui::typography`). Un texte de page prend l'un de ces rôles ou un rôle
//! commun (`ROW_TITLE`, `LABEL`, `DESCRIPTION`, `SECTION_HEADER`, `TAB_COMPACT`, `BUTTON_SM`,
//! `BADGE`, `CAPTION`…), jamais une taille fixe.

use inser_ui::typography::{self, TextRole};

/// Identifiant, chemin, commande ou valeur brute en ligne (mono 13, interligne hérité).
pub const MONO: TextRole = typography::CODE_INLINE;

/// Identifiant en métadonnée (mono 11, interligne hérité) : id de modèle, de session.
pub const MONO_CAPTION: TextRole = typography::CAPTION.mono();

/// Grand chiffre d'un tableau de bord (22 / 26 / 600, tabulaire) : totaux d'usage.
pub const FIGURE: TextRole = typography::SETTINGS_TITLE.tabular();

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::FontWeight;
    use inser_ui::appearance::FontFamily;

    #[test]
    fn roles_des_reglages() {
        assert_eq!(MONO_CAPTION.family, FontFamily::Mono);
        assert_eq!(MONO_CAPTION.size, 11.0);
        const { assert!(FIGURE.tabular) };
        assert_eq!(FIGURE.weight, FontWeight::SEMIBOLD);
    }
}
