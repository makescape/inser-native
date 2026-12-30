//! Tokens du fil (`.agent-thread` de `thread/thread.css`).
//!
//! Adapté du code source de T3 Code (MIT, © 2026 T3 Tools Inc.), projet non affilié — voir
//! THIRD_PARTY_NOTICES.md de l'app d'origine. Tokens du thème sombre de T3 (index.css,
//! « :root @variant dark ») et de ComposerSurface.tsx.
//!
//! Le fil et le compositeur ont leurs propres tokens, scopés : le reste d'inser garde les siens.
//! Comme dans `thread.css`, ils se calculent depuis les tokens d'inser (`thread`, `accent`,
//! `on-accent`) et les valeurs que la feuille définit elle-même (sombre ; « Clair » les remplace).
//! Aucun composant du fil n'écrit une couleur : il lit `ThreadTheme`.

use gpui_kit::{App, Pixels, Rgba, Styled, relative};
use inser_ui::tokens::{Accent, ResolvedTheme, mix};
use inser_ui::typography::{Leading, TextRole};
use inser_ui::{InserTheme, TokensExt};

/// `oklch(L C H)` (L de 0 à 1, H en degrés) en sRGB.
pub fn oklch(l: f32, c: f32, h: f32) -> Rgba {
    let hr = h.to_radians();
    let (a, b) = (c * hr.cos(), c * hr.sin());
    let l_ = l + 0.396_337_78 * a + 0.215_803_76 * b;
    let m_ = l - 0.105_561_346 * a - 0.063_854_17 * b;
    let s_ = l - 0.089_484_18 * a - 1.291_485_5 * b;
    let (l3, m3, s3) = (l_ * l_ * l_, m_ * m_ * m_, s_ * s_ * s_);
    let r = 4.076_741_7 * l3 - 3.307_711_6 * m3 + 0.230_969_94 * s3;
    let g = -1.268_438 * l3 + 2.609_757_4 * m3 - 0.341_319_38 * s3;
    let bl = -0.004_196_086_3 * l3 - 0.703_418_6 * m3 + 1.707_614_7 * s3;
    let gamma = |x: f32| {
        let x = x.clamp(0.0, 1.0);
        if x <= 0.003_130_8 { 12.92 * x } else { 1.055 * x.powf(1.0 / 2.4) - 0.055 }
    };
    Rgba { r: gamma(r), g: gamma(g), b: gamma(bl), a: 1.0 }
}

/// `#rrggbb`.
pub const fn hex(v: u32) -> Rgba {
    Rgba { r: ((v >> 16) & 0xff) as f32 / 255.0, g: ((v >> 8) & 0xff) as f32 / 255.0, b: (v & 0xff) as f32 / 255.0, a: 1.0 }
}

/// La couleur à `alpha` (0..1) : `color-mix(in srgb, c a%, transparent)`.
pub fn alpha(c: Rgba, alpha: f32) -> Rgba {
    Rgba { a: c.a * alpha, ..c }
}

/// Le bleu de T3 Code pour ce qui est en cours ou relié, quel que soit l'accent choisi.
pub fn live_blue(cx: &App) -> Rgba {
    Accent::Blue.on(InserTheme::get(cx).resolved)
}

const WHITE: Rgba = hex(0xffffff);
const BLACK: Rgba = hex(0x000000);

/// Les tokens `--th-*` du fil.
#[derive(Clone, Copy, Debug)]
pub struct ThreadTheme {
    pub light: bool,
    /// Voile (survols, filets) : blanc sur le fil sombre, noir sur Clair.
    pub veil: Rgba,
    pub shadow: Rgba,
    pub shadow_soft: Rgba,
    pub background: Rgba,
    pub foreground: Rgba,
    pub card: Rgba,
    pub popover: Rgba,
    pub primary: Rgba,
    pub primary_fg: Rgba,
    pub secondary: Rgba,
    pub muted: Rgba,
    pub muted_fg: Rgba,
    /// Survol (`--th-accent`) : un voile de 4 %, pas la couleur d'accent d'inser.
    pub accent: Rgba,
    pub message: Rgba,
    pub message_fg: Rgba,
    pub message_action: Rgba,
    pub message_action_fg: Rgba,
    pub error: Rgba,
    pub error_fg: Rgba,
    pub tool_error_icon: Rgba,
    pub destructive: Rgba,
    pub border: Rgba,
    pub input: Rgba,
    pub ring: Rgba,
    pub info_fg: Rgba,
    pub warning: Rgba,
    pub warning_fg: Rgba,
    pub warning_surface: Rgba,
    pub code_background: Rgba,
    pub scrollbar_thumb: Rgba,
    pub composer_glass: Rgba,
    pub composer_highlight: Rgba,
    pub composer_outline: Rgba,
    /// Le compositeur du fil en panneau (« Composer Panel » de BoardUI) : la carte, l'onglet
    /// d'état accroché à son bord haut, le fond des boutons pleins (`+`), le filet des menus, le
    /// gris des commandes, la ligne choisie d'un menu, le rail des moteurs, et la piste de l'effort
    /// avec ses crans.
    pub panel_card: Rgba,
    pub panel_tab: Rgba,
    pub panel_control: Rgba,
    pub panel_line: Rgba,
    pub panel_muted: Rgba,
    pub panel_row: Rgba,
    pub panel_rail: Rgba,
    pub panel_track: Rgba,
    pub panel_tick: Rgba,
    /// Facteur de taille du texte (1 rem = 16 px × facteur, comme la racine d'inser).
    pub scale: f32,
    /// Template Studio : contrôles et bulles à ses mesures.
    pub studio: bool,
}

/// Largeur maximale du couloir du fil (`--th-content-max`, 46 rem).
pub const CONTENT_MAX_REM: f32 = 46.0;

impl ThreadTheme {
    pub fn get(cx: &App) -> Self {
        let theme = InserTheme::get(cx);
        let t = cx.tokens();
        let mut th = Self::resolve(theme.resolved, theme.appearance.accent, t, theme.text_scale());
        th.studio = inser_ui::appearance::studio(cx);
        // Studio : sans accent choisi, Envoyer est neutre, comme le reste de la barre.
        if th.studio && theme.appearance.accent == Accent::Amber {
            (th.message_action, th.message_action_fg) = (th.foreground, th.background);
        }
        th
    }

    pub fn resolve(resolved: ResolvedTheme, accent: Accent, t: &inser_ui::Tokens, scale: f32) -> Self {
        let light = resolved == ResolvedTheme::Light;
        let veil = if light { BLACK } else { WHITE };
        let neutral_950 = t.thread_base.unwrap_or_else(|| oklch(0.145, 0.0, 0.0));
        let background = t.thread;
        let foreground = if light { hex(0x18181c) } else { oklch(0.97, 0.0, 0.0) };
        let card = if light { hex(0xf7f8fa) } else { mix(neutral_950, 0.97, WHITE) };
        let mut primary = if light { hex(0x2563eb) } else { oklch(0.571, 0.21, 264.0) };
        let mut primary_fg = WHITE;
        let mut message_action_fg = WHITE;
        // Un accent choisi (autre qu'Ambre) colore aussi le bouton principal du fil.
        if accent != Accent::Amber {
            primary = t.accent;
            primary_fg = t.on_accent;
            message_action_fg = t.on_accent;
        }
        let muted_fg = if light { hex(0x5f5f69) } else { oklch(0.708, 0.0, 0.0) };
        let error = if light { hex(0xcf222e) } else { mix(oklch(0.637, 0.237, 25.331), 0.9, WHITE) };
        let warning = if light { hex(0xb45309) } else { oklch(0.769, 0.188, 70.08) };
        Self {
            light,
            veil,
            shadow: alpha(BLACK, if light { 0.18 } else { 0.8 }),
            shadow_soft: alpha(BLACK, if light { 0.08 } else { 0.4 }),
            background,
            foreground,
            card,
            popover: card,
            primary,
            primary_fg,
            secondary: alpha(veil, 0.03),
            muted: alpha(veil, 0.03),
            muted_fg,
            accent: alpha(veil, 0.04),
            message: if light { hex(0xeef0f3) } else { mix(neutral_950, 0.92, WHITE) },
            message_fg: foreground,
            message_action: primary,
            message_action_fg,
            error,
            error_fg: if light { hex(0xc4262e) } else { oklch(0.704, 0.191, 22.216) },
            tool_error_icon: if light { hex(0xcf222e) } else { hex(0xfca5a5) },
            destructive: error,
            border: alpha(veil, 0.08),
            input: alpha(veil, 0.11),
            ring: primary,
            info_fg: if light { hex(0x1f63c4) } else { oklch(0.707, 0.165, 254.624) },
            warning,
            warning_fg: if light { hex(0x8a5a00) } else { oklch(0.828, 0.189, 84.429) },
            warning_surface: alpha(warning, 0.16),
            code_background: mix(card, 0.9, background),
            scrollbar_thumb: alpha(veil, 0.36),
            composer_glass: card,
            composer_highlight: if light { alpha(WHITE, 0.7) } else { alpha(veil, 0.03) },
            composer_outline: alpha(veil, 0.05),
            // Les neutres de BoardUI : `neutral-800` / blanc pour la carte, `neutral-700` /
            // `neutral-200` pour les pleins et les filets, `neutral-500` pour les commandes.
            panel_card: if light { WHITE } else { hex(0x262626) },
            panel_tab: if light { hex(0xebebeb) } else { hex(0x292929) },
            panel_control: if light { hex(0xebebeb) } else { hex(0x404040) },
            panel_line: if light { hex(0xebebeb) } else { hex(0x404040) },
            // Sur le fond éclairci de Studio, ce gris tomberait sous 4,5:1.
            panel_muted: if t.thread_base.is_some() { muted_fg } else { hex(0x737373) },
            panel_row: if light { alpha(hex(0xebebeb), 0.6) } else { alpha(hex(0x404040), 0.6) },
            panel_rail: if light { hex(0xf5f5f5) } else { alpha(hex(0x171717), 0.5) },
            panel_track: if light { hex(0xf5f5f5) } else { hex(0x171717) },
            panel_tick: if light { hex(0xd4d4d4) } else { hex(0x525252) },
            scale,
            studio: false,
        }
    }

    /// `n` rem du CSS d'origine (`typography::CSS_REM`, 16 px), à l'échelle du texte. Pour un
    /// nouveau texte, préférer un rôle de `inser_ui::typography`.
    pub fn rem(&self, n: f32) -> Pixels {
        self.text(inser_ui::typography::CSS_REM * n)
    }

    /// Rayon du compositeur : 16 px, 20 dans Studio, à l'échelle du texte.
    pub fn composer_radius(&self) -> Pixels {
        self.rem(if self.studio { 1.25 } else { 1.0 })
    }

    /// Côté d'Envoyer et de Stop : 32 px, 24 dans Studio.
    pub fn composer_action(&self) -> Pixels {
        self.rem(if self.studio { 1.5 } else { 2.0 })
    }

    /// Lignes visibles d'un compositeur vide. Studio part d'une seule, le champ grandit avec le texte.
    pub fn composer_rows(&self) -> usize {
        if self.studio { 1 } else { 2 }
    }

    /// Marges du champ du compositeur : côtés, haut, bas. Le champ porte déjà 8 px en haut et en
    /// bas : Studio n'ajoute que de quoi dégager les arrondis.
    pub fn composer_inset(&self) -> (f32, f32, f32) {
        if self.studio { (12.0, 2.0, 0.0) } else { (16.0, 16.0, 8.0) }
    }

    /// La teinte d'une remarque de revue envoyée (T3 : `context-chip`, « review-comment »).
    pub fn review_note(&self) -> Rgba {
        oklch(0.62, 0.16, 292.0)
    }

    /// Espace après un message. Ses actions, visibles au survol, occupent déjà une ligne dessous :
    /// Studio ne la double pas d'une marge entière.
    pub fn message_gap(&self) -> f32 {
        if self.studio { 4.0 } else { 16.0 }
    }

    /// Écart entre les commandes de la barre du compositeur.
    pub fn composer_gap(&self) -> Pixels {
        gpui_kit::px(if self.studio { 4.0 } else { 8.0 })
    }

    /// Taille en px de l'original (`text-[13px]`), à l'échelle du texte (le même facteur que
    /// `InserTheme::text` et `typography::scaled`).
    pub fn text(&self, size: f32) -> Pixels {
        gpui_kit::px(size * self.scale)
    }

    /// Taille d'un rôle typographique, à l'échelle du texte.
    pub fn role_size(&self, role: TextRole) -> Pixels {
        self.text(role.size)
    }

    /// Texte du Markdown du fil : avant-plan à 90 %.
    pub fn markdown_fg(&self) -> Rgba {
        alpha(self.foreground, 0.9)
    }
}

/// `typography::Typography::text_role` pour les fonctions du fil qui n'ont que le
/// `ThreadTheme` (pas de `cx`) : famille, taille et interligne du rôle au facteur du fil
/// (`scale`, celui de `typography::scaled`), graisse rendue, chiffres tabulaires.
pub trait ThreadTypography: Styled + Sized {
    fn th_role(self, role: TextRole, th: &ThreadTheme) -> Self {
        let mut el = self.font_family(role.family).text_size(th.role_size(role)).font_weight(role.rendered_weight());
        match role.leading {
            Leading::Relative(r) => el = el.line_height(relative(r)),
            Leading::Px(p) => el = el.line_height(th.text(p)),
            Leading::Inherit => {}
        }
        if role.tabular {
            el = el.font_features(inser_ui::typography::tabular());
        }
        el
    }
}

impl<E: Styled> ThreadTypography for E {}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: Rgba, b: Rgba) -> bool {
        (a.r - b.r).abs() < 0.01 && (a.g - b.g).abs() < 0.01 && (a.b - b.b).abs() < 0.01
    }

    #[test]
    fn oklch_gris_et_bornes() {
        assert!(close(oklch(1.0, 0.0, 0.0), WHITE));
        assert!(close(oklch(0.0, 0.0, 0.0), BLACK));
        // oklch(70.8 % 0 0) = #a1a1a1 (neutral-400 de Tailwind).
        assert!(close(oklch(0.708, 0.0, 0.0), hex(0xa1a1a1)));
    }

    #[test]
    fn oklch_couleur() {
        // oklch(0.623 0.214 259.815) = #2b7fff (blue-500 de Tailwind 4, ramené dans sRGB).
        assert!(close(oklch(0.623, 0.214, 259.815), hex(0x2b7fff)));
    }

    #[test]
    fn accent_choisi_colore_le_bouton_principal() {
        let tokens = inser_ui::Tokens::graphite();
        let amber = ThreadTheme::resolve(ResolvedTheme::Graphite, Accent::Amber, &tokens, 1.0);
        assert!(!close(amber.primary, tokens.accent));
        let blue = ThreadTheme::resolve(ResolvedTheme::Graphite, Accent::Blue, &tokens, 1.0);
        assert!(close(blue.primary, tokens.accent));
        assert!(close(blue.primary_fg, tokens.on_accent));
    }
}
