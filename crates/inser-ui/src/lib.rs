#![recursion_limit = "256"]
//! Socle partagé de l'interface d'inser : tokens et apparence, primitives visuelles
//! (châssis, panneaux, boutons d'icône), et les contrats entre fonctionnalités
//! (workspace, actions, registre des commandes). Voir `CONTRACTS.md` à la racine.

pub mod actions;
pub mod appearance;
pub mod codicon;
pub mod commands;
pub mod control;
pub mod core;
pub mod field;
pub mod hooks;
pub mod keys;
pub mod mode;
pub mod fonts;
pub mod primitives;
pub mod settings;
pub mod text;
pub mod tokens;
pub mod typography;
pub mod vscode;
pub mod window_chrome;
pub mod workspace;

pub use appearance::InserTheme;
pub use tokens::Tokens;

use gpui_kit::App;

/// Les tokens courants : `cx.tokens().panel`, etc. Le mode Editor a les siens (ceux de VS Code),
/// voir [`appearance::Surface`].
pub trait TokensExt {
    fn tokens(&self) -> &Tokens;
    /// Les couleurs du plan de travail de VS Code sans équivalent dans les tokens.
    fn workbench(&self) -> &vscode::theme::Workbench;
}

impl TokensExt for App {
    fn tokens(&self) -> &Tokens {
        self.global::<InserTheme>().current()
    }

    fn workbench(&self) -> &vscode::theme::Workbench {
        &self.global::<InserTheme>().workbench
    }
}

/// Mesures fixes de DESIGN.md, en pixels.
pub mod metrics {
    /// Barre de titre.
    pub const TITLE_BAR: f32 = 40.0;
    /// Barre d'état.
    pub const STATUS_BAR: f32 = 26.0;
    /// Marge et interstice des panneaux dans le châssis (et poignée de redimensionnement).
    pub const GAP: f32 = 6.0;
    /// Rayon des panneaux.
    pub const PANEL_RADIUS: f32 = 10.0;
    /// En-tête de panneau.
    pub const PANEL_HEADER: f32 = 36.0;
    /// Rayon de la carte d'un dialogue modal (`primitives::dialog`).
    pub const DIALOG_RADIUS: f32 = 16.0;
    /// Marge entre la carte d'un dialogue et son panneau intérieur (côtés et bas) : le panneau
    /// prend le rayon concentrique `DIALOG_RADIUS - DIALOG_INSET`.
    pub const DIALOG_INSET: f32 = 6.0;
    /// Fil d'Ariane d'un groupe d'éditeurs.
    pub const BREADCRUMB: f32 = 28.0;
    /// Taille minimale d'un groupe d'éditeurs.
    pub const GROUP_MIN_W: f32 = 240.0;
    pub const GROUP_MIN_H: f32 = 120.0;
    /// Hauteur minimale de l'éditeur et du panneau du bas.
    pub const BOTTOM_MIN_H: f32 = 120.0;
}
