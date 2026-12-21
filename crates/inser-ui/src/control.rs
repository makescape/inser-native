//! L'échelle des contrôles du template Studio : quatre hauteurs, et le rayon qui va avec chacune.
//! Un contrôle du mode Agents nomme son cran et sa mesure Classique au même endroit, ce qui évite
//! les valeurs au cas par cas d'un côté et garde Classique au pixel près de l'autre.

use gpui_kit::{App, Styled, px};

/// Un cran : côté (ou hauteur) et rayon, en pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Control {
    pub size: f32,
    pub radius: f32,
}

impl Control {
    /// Dans un champ ou un onglet : effacer, fermer.
    pub const SM: Self = Self { size: 20.0, radius: 4.0 };
    /// Commandes des en-têtes.
    pub const MD: Self = Self { size: 24.0, radius: 6.0 };
    /// Boutons et lignes secondaires.
    pub const LG: Self = Self { size: 28.0, radius: 8.0 };
    /// Lignes de navigation et champs de la barre latérale.
    pub const XL: Self = Self { size: 32.0, radius: 8.0 };

    pub const ALL: [Self; 4] = [Self::SM, Self::MD, Self::LG, Self::XL];

    /// Le rayon du plus petit cran qui contient `size` px.
    pub fn radius_for(size: f32) -> f32 {
        Self::ALL.iter().find(|step| size <= step.size).unwrap_or(&Self::XL).radius
    }

    /// Ce cran dans Studio, `classic` (côté, rayon) dans Classique.
    pub fn or(self, classic: (f32, f32), cx: &App) -> (f32, f32) {
        if crate::appearance::studio(cx) { (self.size, self.radius) } else { classic }
    }
}

/// Pose d'un coup la hauteur et le rayon d'un contrôle, selon le template.
pub trait ControlStyle: Styled + Sized {
    /// Une ligne ou un bouton à libellé : hauteur et rayon.
    fn control(self, studio: Control, classic: (f32, f32), cx: &App) -> Self {
        let (size, radius) = studio.or(classic, cx);
        self.h(px(size)).rounded(px(radius))
    }

    /// Un bouton carré : côté et rayon.
    fn control_square(self, studio: Control, classic: (f32, f32), cx: &App) -> Self {
        let (size, radius) = studio.or(classic, cx);
        self.size(px(size)).rounded(px(radius))
    }
}

impl<E: Styled> ControlStyle for E {}

#[cfg(test)]
mod tests {
    use super::Control;

    #[test]
    fn chaque_hauteur_a_son_rayon() {
        assert_eq!(Control::ALL.map(|c| (c.size, c.radius)), [(20.0, 4.0), (24.0, 6.0), (28.0, 8.0), (32.0, 8.0)]);
        assert_eq!([18.0, 20.0, 22.0, 26.0, 32.0, 40.0].map(Control::radius_for), [4.0, 4.0, 6.0, 8.0, 8.0, 8.0]);
    }
}
