//! Rôles d’inser adaptés de l’échelle typographique observée dans Grok Build 3.34.14.
//! Mesures et limites de la transposition dans DESIGN.md.
//!
//! Un texte prend son rôle d'un seul appel, qui pose famille, taille, interligne et graisse, mis
//! à l'échelle du réglage « Taille du texte » (13 px par défaut = facteur 1) :
//!
//! ```ignore
//! use inser_ui::typography::{self, Typography as _};
//! div().text_role(typography::DIALOG_TITLE, cx).child("Ajouter un projet");
//! div().text_role(typography::CAPTION.tabular(), cx).child("12:04");
//! div().text_role(typography::BUTTON.weight(gpui_kit::FontWeight::MEDIUM), cx);
//! ```
//!
//! Hors rôle, les tailles nues de [`size`] passent par [`scaled`] (jamais de `px()` fixe pour un
//! texte : il ignorerait le réglage). Le corps des vues est relatif pour éviter de
//! transmettre un interligne fixe aux descendants qui changent de taille.
//!
//! GPUI ne propose pas d’espacement des lettres par rôle. On garde l’approche
//! native de chaque fonte et les chiffres tabulaires pour les valeurs alignées.

use gpui_kit::{App, DefiniteLength, Font, FontFeatures, FontWeight, Pixels, Styled, relative};

use crate::InserTheme;
use crate::appearance::FontFamily;

/// Tailles en pixels au zoom normal. Le fil est plus lisible que les contrôles
/// à côté desquels il apparaît, même quand les deux changent d’échelle.
pub mod size {
    pub const MICRO: f32 = 10.0;
    pub const XXS: f32 = MICRO;
    pub const CAPTION: f32 = 11.0;
    pub const XS: f32 = 12.0;
    pub const CONTROL: f32 = 13.0;
    pub const BODY: f32 = CONTROL;
    pub const SUBTITLE: f32 = 15.0;
    pub const TRANSCRIPT: f32 = 15.0;
    pub const BRAND: f32 = SUBTITLE;
    pub const HEADING_SM: f32 = 17.0;
    pub const HEADING: f32 = 19.0;
    pub const LG: f32 = HEADING;
    pub const HEADING_LG: f32 = 22.0;
    pub const SETTINGS_TITLE: f32 = HEADING_LG;
}

pub mod leading {
    pub const NORMAL: f32 = ROW_PX / super::size::BODY;
    pub const SNUG: f32 = 1.42;
    pub const BODY_MD: f32 = 1.55;
    pub const CHAT: f32 = 24.0 / super::size::TRANSCRIPT;
    pub const RELAXED: f32 = 1.6;
    pub const LOOSE: f32 = 1.7;
    pub const TERMINAL: f32 = 1.35;
    pub const ROW_PX: f32 = 18.0;
    pub const COMPACT_PX: f32 = 16.0;
    pub const CAPTION_PX: f32 = 14.0;
    pub const CODE_PX: f32 = 20.0;
}

/// 1 rem du CSS d'origine (Tailwind) : les mesures reprises en `rem` (fil des agents,
/// `ThreadTheme::rem`) valent `n × 16 px` à l'échelle 1.
pub const CSS_REM: f32 = 16.0;

/// Terminal : 12 px par défaut (réglable de 10 à 24), interligne 1,35.
pub const TERMINAL_FONT_SIZE: f32 = 12.0;
pub const TERMINAL_LINE_HEIGHT: f32 = leading::TERMINAL;

/// Interligne d'un rôle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Leading {
    /// Multiple de la taille du texte (`line-height: 1.5`).
    Relative(f32),
    /// Pixels à l'échelle 1, mis à l'échelle du réglage comme la taille.
    Px(f32),
    /// Rien n'est posé : l'élément hérite de son parent.
    Inherit,
}

/// Un rôle typographique : famille, taille, interligne, graisse, chiffres tabulaires. Se pose
/// avec [`Typography::text_role`] ; les variantes s'obtiennent par [`TextRole::weight`],
/// [`TextRole::leading`], [`TextRole::tabular`], [`TextRole::size`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextRole {
    pub family: FontFamily,
    /// Taille en px à l'échelle 1.
    pub size: f32,
    pub leading: Leading,
    pub weight: FontWeight,
    pub tabular: bool,
}

const fn sans(size: f32, leading: Leading, weight: FontWeight) -> TextRole {
    TextRole { family: FontFamily::Sans, size, leading, weight, tabular: false }
}

const fn mono(size: f32, leading: Leading) -> TextRole {
    TextRole { family: FontFamily::Mono, size, leading, weight: FontWeight::NORMAL, tabular: false }
}

const ROW: Leading = Leading::Px(leading::ROW_PX);
const COMPACT: Leading = Leading::Px(leading::COMPACT_PX);
const N: FontWeight = FontWeight::NORMAL;
const M: FontWeight = FontWeight::MEDIUM;
const SB: FontWeight = FontWeight::SEMIBOLD;

impl TextRole {
    /// Le même rôle à une autre graisse (bouton primaire en 500, valeur choisie en 600…).
    pub const fn weight(mut self, weight: FontWeight) -> Self {
        self.weight = weight;
        self
    }

    /// Le même rôle avec un autre interligne.
    pub const fn leading(mut self, leading: Leading) -> Self {
        self.leading = leading;
        self
    }

    /// Le même rôle à une autre taille (px à l'échelle 1, prise dans [`size`]).
    pub const fn size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }

    /// Le même rôle en chiffres tabulaires (métriques, horodatages, diffs).
    pub const fn tabular(mut self) -> Self {
        self.tabular = true;
        self
    }

    /// Le même rôle en police mono.
    pub const fn mono(mut self) -> Self {
        self.family = FontFamily::Mono;
        self
    }

    /// Taille rendue, à l'échelle du réglage.
    pub fn text_size(&self, cx: &App) -> Pixels {
        scaled(self.size, cx)
    }

    /// Interligne rendu (`None` : hérité).
    pub fn line_height(&self, cx: &App) -> Option<DefiniteLength> {
        match self.leading {
            Leading::Relative(r) => Some(relative(r)),
            Leading::Px(p) => Some(scaled(p, cx).into()),
            Leading::Inherit => None,
        }
    }

    /// Graisse à demander à GPUI (voir [`rendered_weight`]).
    pub fn rendered_weight(&self) -> FontWeight {
        rendered_weight(self.family, self.weight)
    }

    /// La police du rôle, pour un `TextRun` ou un `StyledText` (la taille se passe à part).
    pub fn font(&self) -> Font {
        let mut f = gpui_kit::font(self.family);
        f.weight = self.rendered_weight();
        if self.tabular {
            f.features = tabular();
        }
        f
    }
}

// Navigation et contrôles.
pub const BODY: TextRole = sans(size::BODY, Leading::Relative(leading::NORMAL), N);
pub const PAGE_TITLE: TextRole = sans(size::BRAND, Leading::Px(22.0), SB);
pub const SIDEBAR_ROW: TextRole = sans(size::XS, COMPACT, N);
pub const SIDEBAR_NAV: TextRole = sans(size::XS, COMPACT, M);
pub const SIDEBAR_SECTION: TextRole = sans(size::CAPTION, Leading::Px(leading::CAPTION_PX), M);
pub const SECTION_HEADER: TextRole = sans(size::XS, COMPACT, M);
pub const ROW_TIMESTAMP: TextRole = CAPTION.tabular();
/// Le titre d'une session dans la liste de Studio, et ce qui l'accompagne : les corps de T3 Code.
pub const THREAD_TITLE: TextRole = sans(14.0, Leading::Px(20.0), M);
pub const THREAD_META: TextRole = sans(size::XS, COMPACT, N);
pub const TAB: TextRole = sans(size::CONTROL, ROW, N);
pub const TAB_COMPACT: TextRole = sans(size::XS, COMPACT, M);
pub const BUTTON: TextRole = sans(size::CONTROL, ROW, N);
pub const BUTTON_PRIMARY: TextRole = BUTTON.weight(M);
pub const BUTTON_SM: TextRole = sans(size::XS, COMPACT, N);
pub const MENU_ITEM: TextRole = sans(size::CONTROL, ROW, N);
pub const MENU_GROUP_LABEL: TextRole = CAPTION.weight(M);
pub const TOOLTIP: TextRole = sans(size::XS, COMPACT, N);
pub const BADGE: TextRole = sans(size::XS, COMPACT, M);
pub const BADGE_SIDEBAR: TextRole = CAPTION.weight(M);
pub const KBD: TextRole = sans(size::CAPTION, Leading::Relative(1.0), N);
pub const INPUT: TextRole = sans(size::CONTROL, ROW, N);

// Fil. L'édition d'un message, le texte courant et les titres suivent des
// interlignes différents. Le code en ligne garde la hauteur de son paragraphe.
pub const CHAT_MESSAGE: TextRole = sans(size::TRANSCRIPT, Leading::Relative(leading::CHAT), N);
pub const COMPOSER: TextRole = sans(size::TRANSCRIPT, Leading::Relative(leading::SNUG), N);

/// Le texte du compositeur. Studio lui donne l'interligne des messages, 15 / 24.
pub fn composer(cx: &App) -> TextRole {
    if crate::appearance::studio(cx) { COMPOSER.leading(Leading::Relative(leading::CHAT)) } else { COMPOSER }
}

/// Une ligne de la barre latérale. Studio : 13 / 18, la taille des contrôles.
pub fn sidebar_row(cx: &App) -> TextRole {
    if crate::appearance::studio(cx) { ROW_TITLE } else { SIDEBAR_ROW }
}

/// Une entrée de navigation de la barre latérale.
pub fn sidebar_nav(cx: &App) -> TextRole {
    if crate::appearance::studio(cx) { ROW_TITLE } else { SIDEBAR_NAV }
}
pub const QUEUE_ITEM: TextRole = sans(size::CONTROL, ROW, N);
pub const CHAT_H1: TextRole = sans(size::HEADING_LG, Leading::Px(28.0), SB);
pub const CHAT_H2: TextRole = sans(size::HEADING, Leading::Px(26.0), SB);
pub const CHAT_H3: TextRole = sans(size::HEADING_SM, Leading::Px(24.0), SB);
pub const CHAT_H4: TextRole = CHAT_MESSAGE.weight(SB);
pub const CHAT_H5: TextRole = sans(size::CONTROL, ROW, SB);
pub const CODE_INLINE: TextRole = mono(size::CONTROL, Leading::Inherit);
pub const CODE_BLOCK: TextRole = mono(size::XS, Leading::Px(leading::CODE_PX));
pub const CODE_BLOCK_HEADER: TextRole = sans(size::CONTROL, ROW, M);
pub const CHAT_TABLE: TextRole = sans(size::CONTROL, ROW, N);
pub const CHAT_TABLE_HEADER: TextRole = CHAT_TABLE.weight(M);

pub const fn markdown_heading(level: u8) -> TextRole {
    match level {
        1 => CHAT_H1,
        2 => CHAT_H2,
        3 => CHAT_H3,
        4 => CHAT_H4,
        _ => CHAT_H5,
    }
}

// Titres et métadonnées.
pub const DIALOG_TITLE: TextRole = sans(size::SUBTITLE, Leading::Px(22.0), SB);
pub const DIALOG_DESCRIPTION: TextRole = sans(size::BODY, ROW, N);
pub const EMPTY_TITLE: TextRole = sans(size::HEADING_SM, Leading::Px(21.0), SB);
pub const BOARD_SECTION_TITLE: TextRole = DIALOG_TITLE;
pub const SETTINGS_TITLE: TextRole = sans(size::SETTINGS_TITLE, Leading::Px(26.0), SB);
pub const CAPTION: TextRole = sans(size::CAPTION, Leading::Px(leading::CAPTION_PX), N);
pub const CAPTION_SM: TextRole = CAPTION;
pub const MICRO: TextRole = sans(size::MICRO, Leading::Px(12.0), N);
pub const META: TextRole = sans(size::XS, COMPACT, N);
pub const ROW_TITLE: TextRole = sans(size::BODY, ROW, N);
pub const LABEL: TextRole = sans(size::CONTROL, ROW, N);
pub const DESCRIPTION: TextRole = sans(size::XS, COMPACT, N);

// --- Aides ------------------------------------------------------------------------------------

/// La graisse à passer à `.font_weight(...)` pour un texte de `family` : sous macOS, `MEDIUM`
/// (500) devient 530, sans quoi GPUI rend la police système en Regular (voir
/// `fonts::rendered_weight`). Tout `FontWeight::MEDIUM` posé à la main hors rôle doit passer par
/// ici : `.font_weight(typography::rendered_weight(FONT_SANS, FontWeight::MEDIUM))`.
pub fn rendered_weight(family: FontFamily, weight: FontWeight) -> FontWeight {
    crate::fonts::rendered_weight(family.name(), weight)
}

/// `size` px (à l'échelle 1) mis à l'échelle du réglage « Taille du texte ».
pub fn scaled(size: f32, cx: &App) -> Pixels {
    InserTheme::get(cx).text(size)
}

/// Chiffres tabulaires (`font-variant-numeric: tabular-nums`) : les valeurs s'alignent d'une
/// ligne à l'autre.
pub fn tabular() -> FontFeatures {
    FontFeatures(std::sync::Arc::new(vec![("tnum".into(), 1)]))
}

/// Pose un rôle typographique sur un élément GPUI.
pub trait Typography: Styled + Sized {
    /// Famille, taille et interligne à l'échelle, graisse et chiffres tabulaires du rôle.
    fn text_role(self, role: TextRole, cx: &App) -> Self {
        let mut el = self.font_family(role.family).text_size(role.text_size(cx)).font_weight(role.rendered_weight());
        if let Some(lh) = role.line_height(cx) {
            el = el.line_height(lh);
        }
        if role.tabular {
            el = el.font_features(tabular());
        }
        el
    }

    /// Chiffres tabulaires seuls, sans toucher au reste.
    fn tabular_nums(self) -> Self {
        self.font_features(tabular())
    }
}

impl<E: Styled> Typography for E {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hierarchie_des_textes() {
        assert_eq!(BODY.size, 13.0);
        assert_eq!(BODY.leading, Leading::Relative(18.0 / 13.0));
        assert_eq!(DIALOG_TITLE.size, 15.0);
        assert_eq!(DIALOG_TITLE.weight, FontWeight::SEMIBOLD);
        assert_eq!(KBD.family, FontFamily::Sans);
        assert_eq!(CODE_BLOCK.family, FontFamily::Mono);
        const { assert!(ROW_TIMESTAMP.tabular) };
        assert_eq!(TOOLTIP.leading, Leading::Px(16.0));
        assert_eq!((ROW_TITLE.size, ROW_TITLE.leading), (13.0, Leading::Px(18.0)));
        assert_eq!((LABEL.size, LABEL.leading), (13.0, Leading::Px(18.0)));
        assert_eq!((DESCRIPTION.size, DESCRIPTION.leading), (12.0, Leading::Px(16.0)));
        assert_eq!((META.size, META.leading), (12.0, Leading::Px(16.0)));
    }

    #[test]
    fn fil_et_navigation() {
        let metrics = |role: TextRole| {
            let line = match role.leading {
                Leading::Px(n) => n,
                Leading::Relative(n) => n * role.size,
                Leading::Inherit => panic!("missing line height"),
            };
            (role.size, line)
        };
        assert_eq!(metrics(SIDEBAR_ROW), (12., 16.));
        assert_eq!(metrics(ROW_TIMESTAMP), (11., 14.));
        assert_eq!(metrics(QUEUE_ITEM), (13., 18.));
        assert_eq!(metrics(CHAT_MESSAGE), (15., 24.));
        assert_eq!(metrics(CODE_BLOCK), (12., 20.));
        assert_eq!(metrics(COMPOSER), (15., 15. * 1.42));
        assert_eq!(
            [1, 2, 3, 4, 5, 6].map(|level| metrics(markdown_heading(level))),
            [(22., 28.), (19., 26.), (17., 24.), (15., 24.), (13., 18.), (13., 18.)],
        );
    }

    #[test]
    fn variantes() {
        let r = BUTTON.weight(FontWeight::MEDIUM);
        assert_eq!(r, BUTTON_PRIMARY);
        assert!(CAPTION.tabular().tabular);
        assert_eq!(CAPTION.mono().family, FontFamily::Mono);
        assert_eq!(CAPTION.size(size::XS).size, 12.0);
        assert_eq!(CAPTION.leading(Leading::Px(20.0)).leading, Leading::Px(20.0));
    }

    #[test]
    fn police_d_un_role() {
        let f = CHAT_TABLE_HEADER.tabular().font();
        assert_eq!(f.weight, rendered_weight(FontFamily::Sans, FontWeight::MEDIUM));
        assert_eq!(DIALOG_TITLE.font().weight, FontWeight::SEMIBOLD);
        assert_eq!(f.features, tabular());
        assert_eq!(f.family.as_ref(), crate::fonts::families().sans);
    }
}
