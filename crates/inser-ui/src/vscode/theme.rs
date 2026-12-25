//! Couleurs des pièces propres à l'IDE (bandes d'onglets, barre d'activités, centre de commandes,
//! boutons pleins). Toutes viennent des tokens du mode Agents : le thème, l'accent et le template
//! choisis valent pour les deux fenêtres. Une couleur se règle dans [`crate::tokens`], jamais ici.

use gpui_kit::Rgba;

use crate::tokens::{Tokens, mix};

#[derive(Clone, Copy, Debug)]
pub struct Workbench {
    /// Bouton plein, au repos et survolé : le bouton mis en avant d'Agents, sans aplat d'accent.
    pub button: Rgba,
    pub button_hover: Rgba,
    pub button_fg: Rgba,
    pub link: Rgba,
    /// Compteurs et indicateur distant connecté.
    pub badge: Rgba,
    pub badge_hover: Rgba,
    pub badge_fg: Rgba,
    pub input: Rgba,
    pub input_border: Rgba,
    /// Bascule enfoncée d'un champ.
    pub option_on: Rgba,
    pub option_on_fg: Rgba,
    /// Le filet des cartes et des onglets reliés.
    pub surface_border: Rgba,
    pub tab_strip: Rgba,
    /// La vue choisie de la barre d'activités ; le texte de l'onglet actif.
    pub selected: Rgba,
    pub selected_fg: Rgba,
    pub toolbar_hover: Rgba,
    pub status_hover: Rgba,
    /// Le centre de commandes de la barre de titre.
    pub command: Rgba,
    pub command_border: Rgba,
    pub command_hover: Rgba,
    /// Les cases des raccourcis.
    pub key: Rgba,
    pub key_border: Rgba,
    /// Les trois points d'une poignée.
    pub grip: Rgba,
}

impl Workbench {
    pub fn of(t: &Tokens) -> Self {
        let fills = t.fills();
        Self {
            button: fills.strong,
            button_hover: fills.strong_hover,
            button_fg: t.fg,
            link: t.accent,
            badge: t.accent,
            // Vers le texte : le libellé, à l'opposé de l'accent, y gagne en contraste.
            badge_hover: mix(t.accent, 0.85, t.fg),
            badge_fg: t.on_accent,
            input: fills.field,
            input_border: t.hairline,
            option_on: fills.selected,
            option_on_fg: t.fg,
            surface_border: t.hairline,
            tab_strip: t.chrome,
            selected: t.raised,
            selected_fg: t.fg,
            toolbar_hover: t.chrome_hover,
            status_hover: t.chrome_hover,
            command: fills.field,
            command_border: t.hairline,
            command_hover: t.chrome_hover,
            key: t.panel_active,
            key_border: t.hairline,
            grip: t.fg_faint,
        }
    }
}
