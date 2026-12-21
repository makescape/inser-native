//! Fiche de session et couloir de lecture. Géométrie adaptée de T3 Code
//! (MIT, © 2026 T3 Tools Inc.), threadDetailsCardLayout et chatCanvasLayout.
//! Toutes les dimensions partent de l'intérieur du fil, sous son en-tête.

use inser_agents_ui::theme::CONTENT_MAX_REM;

pub(super) const MARGIN: f32 = 12.;
const CLEARANCE: f32 = 32.;
const MIN_HEIGHT: f32 = 160.;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Canvas {
    pub width: f32,
    pub height: f32,
    /// Une colonne doit tenir aux deux extrémités d'une transition.
    pub narrowest: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Placement {
    /// La colonne tient. Sinon la fiche se superpose au fil sur demande.
    pub inline: bool,
    pub width: f32,
    pub top: f32,
    pub inset_end: f32,
}

impl Canvas {
    pub(super) fn placement(self, rem: f32, find_bottom: f32) -> Placement {
        let padding = 3. * rem;
        let width = 17.5 * rem;
        let reserved = MARGIN + width + CLEARANCE;
        let available = self.width.min(self.narrowest) - reserved - padding;
        if available < 40. * rem || self.height - find_bottom - 2. * MARGIN < MIN_HEIGHT {
            // La fiche ne prend aucune place dans le fil et reste dans le volet actif.
            let width = width.min((self.width - 2. * MARGIN).max(0.));
            return Placement { inline: false, width, top: find_bottom + MARGIN, inset_end: 0. };
        }

        // Une fiche dans la marge ne déplace rien. Déplacer ensuite le contenu
        // à gauche jusqu'à la gouttière, puis seulement réduire sa largeur.
        let right = self.width - reserved;
        let lane = (CONTENT_MAX_REM * rem).min(right - padding);
        let left = ((self.width - lane) / 2.).min(right - lane).max(padding);
        Placement {
            inline: true,
            width,
            top: find_bottom + MARGIN,
            inset_end: (self.width - 2. * left - lane).max(0.),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn canvas(width: f32) -> Canvas {
        Canvas { width, height: 900., narrowest: width }
    }

    #[test]
    fn le_fil_ne_cede_que_la_place_necessaire() {
        // Les mêmes tailles utiles que dans chatCanvasLayout.test.ts de T3 Code.
        for (width, x, lane) in [
            (1500., 382., 736.),
            (1384., 324., 736.),
            (1200., 140., 736.),
            (1108., 48., 736.),
            (1028., 48., 656.),
            (1012., 48., 640.),
        ] {
            let card = canvas(width).placement(16., 0.);
            assert!(card.inline);
            assert_eq!(card.width, 280.);
            assert_eq!(card.top, 12.);
            let usable = width - card.inset_end;
            assert_eq!((usable - 96.).min(736.), lane);
            assert_eq!((usable - lane) / 2., x);
            assert!(x + lane + 32. <= width - 12. - card.width);
        }
    }

    #[test]
    fn petite_fenetre_recherche_transition_et_echelle_du_texte() {
        let narrow = canvas(1011.).placement(16., 0.);
        assert!(!narrow.inline);
        assert_eq!(narrow.inset_end, 0.);
        assert!(!canvas(238.).placement(16., 0.).inline);
        let moving = Canvas { narrowest: 900., ..canvas(1400.) };
        assert!(!moving.placement(16., 0.).inline);
        assert!(!Canvas { width: 900., ..canvas(1400.) }.placement(16., 0.).inline);
        let short = Canvas { height: 224., ..canvas(1200.) };
        let found = short.placement(16., 40.);
        assert!(found.inline);
        assert_eq!(found.top, 52.);
        assert!(!short.placement(16., 41.).inline);
        for rem in [12., 14., 16., 18., 20.] {
            let threshold = 60.5 * rem + 44.;
            assert!(!canvas(threshold - 1.).placement(rem, 0.).inline);
            let card = canvas(threshold).placement(rem, 0.);
            assert!(card.inline);
            assert_eq!(card.width, 17.5 * rem);
            assert_eq!(threshold - card.inset_end - 6. * rem, 40. * rem);
        }
    }
}
