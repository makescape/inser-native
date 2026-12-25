//! Couleurs du mode Editor : « Dark 2026 » et « Light 2026 », les thèmes par défaut de VS Code
//! 1.152 (`extensions/theme-defaults/themes/2026-*.json`, MIT). [`tokens`] les range dans les
//! tokens d'inser, que lisent toutes les vues ; [`Workbench`] garde celles qui n'y ont pas de
//! place (bandes d'onglets, centre de commandes, boutons pleins).

use gpui_kit::Rgba;

use crate::tokens::{Ansi, ResolvedTheme, Tokens, c, mix};

/// Couleur `#rrggbbaa`.
const fn ca(hex: u32) -> Rgba {
    let mut color = c(hex >> 8);
    color.a = (hex & 0xff) as f32 / 255.0;
    color
}

/// Les couleurs du plan de travail de VS Code, nommées d'après leur identifiant de thème.
#[derive(Clone, Copy, Debug)]
pub struct Workbench {
    /// `button.background`, `button.hoverBackground`, `button.foreground`.
    pub button: Rgba,
    pub button_hover: Rgba,
    pub button_fg: Rgba,
    /// `textLink.foreground`.
    pub link: Rgba,
    /// `activityBarBadge.background` et `.foreground` ; aussi l'indicateur distant connecté.
    pub badge: Rgba,
    pub badge_fg: Rgba,
    /// `input.background`, `input.border`.
    pub input: Rgba,
    pub input_border: Rgba,
    /// `inputOption.activeBackground` et `.activeForeground`.
    pub option_on: Rgba,
    pub option_on_fg: Rgba,
    /// `surface.border` : le filet des cartes et des onglets reliés.
    pub surface_border: Rgba,
    /// `editorGroupHeader.connectedTabsBackground`.
    pub tab_strip: Rgba,
    /// `list.inactiveSelectionBackground` et `.Foreground` : aussi la vue choisie de la barre
    /// d'activités et l'onglet actif.
    pub selected: Rgba,
    pub selected_fg: Rgba,
    /// `list.activeSelectionBackground` : la ligne choisie d'une liste qui a le clavier.
    pub focused: Rgba,
    /// `toolbar.hoverBackground`, `toolbar.activeBackground`.
    pub toolbar_hover: Rgba,
    pub toolbar_active: Rgba,
    /// `statusBarItem.hoverBackground`.
    pub status_hover: Rgba,
    /// `commandCenter.*`.
    pub command: Rgba,
    pub command_border: Rgba,
    pub command_hover: Rgba,
    pub command_hover_border: Rgba,
    /// `keybindingLabel.*`.
    pub key: Rgba,
    pub key_border: Rgba,
    /// `modernSash.gripForeground`.
    pub grip: Rgba,
}

impl Workbench {
    pub fn of(theme: ResolvedTheme) -> Self {
        if theme.is_dark() {
            Self {
                button: c(0x297aa0),
                button_hover: c(0x2b7da3),
                button_fg: c(0xffffff),
                link: c(0x48a0c7),
                badge: c(0x307e9f),
                badge_fg: c(0xffffff),
                input: c(0x191a1b),
                input_border: c(0x333536),
                option_on: c(0x4a6b78),
                option_on_fg: c(0xffffff),
                surface_border: c(0x242526),
                tab_strip: c(0x202122),
                selected: c(0x2c2d2e),
                selected_fg: c(0xededed),
                focused: ca(0xffffff22),
                toolbar_hover: ca(0x5a5d5e50),
                toolbar_active: ca(0xffffff33),
                status_hover: c(0x323233),
                command: c(0x191a1b),
                command_border: c(0x2e3031),
                command_hover: ca(0xffffff0f),
                command_hover_border: c(0x333536),
                key: ca(0x8080802b),
                key_border: ca(0x44444499),
                grip: ca(0xbfbfbf66),
            }
        } else {
            Self {
                button: c(0x0069cc),
                button_hover: c(0x0063c1),
                button_fg: c(0xffffff),
                link: c(0x0069cc),
                badge: c(0x0069cc),
                badge_fg: c(0xffffff),
                input: c(0xffffff),
                input_border: ca(0xd8d8d866),
                option_on: c(0xd6d6d6),
                option_on_fg: c(0x202020),
                surface_border: c(0xe4e5e6),
                tab_strip: c(0xf0f0f3),
                selected: ca(0xdadada99),
                selected_fg: c(0x202020),
                focused: ca(0x00000025),
                toolbar_hover: ca(0x0000001f),
                toolbar_active: c(0xd6d6d8),
                status_hover: c(0xe3e3e5),
                command: c(0xffffff),
                command_border: ca(0xd8d8d8aa),
                command_hover: ca(0xdadada4f),
                command_hover_border: c(0xd8d8d8),
                key: ca(0xdddddd66),
                key_border: ca(0xbbbbbb66),
                grip: ca(0x20202066),
            }
        }
    }
}

/// Les tokens d'inser en mode Editor. `chrome` : la coque, les barres et les cartes latérales
/// (`sideBar.background`) ; `panel` : la surface de l'éditeur (`editor.background`).
pub fn tokens(theme: ResolvedTheme) -> Tokens {
    if theme.is_dark() { dark() } else { light() }
}

fn dark() -> Tokens {
    let editor = c(0x121314);
    let over = |color: u32, part: f32, bottom: Rgba| mix(c(color), part, bottom);
    let mut t = Tokens::dark();
    t.chrome = c(0x191a1b);
    t.chrome_hover = ca(0x5a5d5e50);
    t.raised = c(0x202122);
    t.panel = editor;
    t.thread = editor;
    t.panel_hover = ca(0xffffff14);
    t.panel_active = c(0x2c2d2e);
    t.hairline = c(0x2a2b2c);
    t.divider = c(0x2a2b2c);
    t.line = c(0x242526);
    t.selection = ca(0x276782dd);
    t.fg = c(0xbfbfbf);
    t.fg_soft = c(0xbfbfbf);
    t.fg_muted = c(0x8c8c8c);
    t.fg_faint = c(0x858889);
    t.accent = c(0x3994bc);
    t.on_accent = c(0xffffff);
    t.accent_line = mix(t.accent, 0.35, editor);
    t.danger = c(0xf48771);
    t.syn_keyword = c(0xff7b72);
    t.syn_string = c(0xa5d6ff);
    t.syn_number = c(0x79c0ff);
    t.syn_comment = c(0x8b949e);
    t.syn_function = c(0xd2a8ff);
    t.syn_type = c(0xffa657);
    t.syn_property = c(0x79c0ff);
    t.git_modified = c(0xe5ba7d);
    t.git_added = c(0x73c991);
    t.git_untracked = c(0x73c991);
    t.git_deleted = c(0xf48771);
    t.git_conflict = c(0xf48771);
    t.git_ignored = c(0x8c8c8c);
    t.diff_inserted = over(0x347d39, 0.15, editor);
    t.diff_inserted_strong = over(0x57ab5a, 0.30, t.diff_inserted);
    t.diff_deleted = over(0xc93c37, 0.15, editor);
    t.diff_deleted_strong = over(0xf47067, 0.30, t.diff_deleted);
    t.diff_inserted_fg = t.fg;
    t.diff_deleted_fg = t.fg;
    t.diag_error = c(0xf14c4c);
    t.diag_warning = c(0xcca700);
    t.diag_info = c(0x59a4f9);
    t.diag_hint = ca(0xeeeeeeb3);
    t.term = Ansi {
        black: c(0x000000),
        red: c(0xcd3131),
        green: c(0x0dbc79),
        yellow: c(0xe5e510),
        blue: c(0x2472c8),
        magenta: c(0xbc3fbc),
        cyan: c(0x11a8cd),
        white: c(0xe5e5e5),
        bright_black: c(0x666666),
        bright_red: c(0xf14c4c),
        bright_green: c(0x23d18b),
        bright_yellow: c(0xf5f543),
        bright_blue: c(0x3b8eea),
        bright_magenta: c(0xd670d6),
        bright_cyan: c(0x29b8db),
        bright_white: c(0xe5e5e5),
    };
    t.card = c(0x202122);
    t.card_line = c(0x2a2b2c);
    t.card_foot = c(0x242526);
    t.card_hover = c(0x313233);
    t.group = c(0x191a1b);
    t.group_hover = c(0x202122);
    t.group_line = c(0x2a2b2c);
    t.shadow_alpha = 0.36;
    t
}

fn light() -> Tokens {
    let editor = c(0xffffff);
    let mut t = Tokens::light();
    t.chrome = c(0xfafafd);
    t.chrome_hover = ca(0x0000001f);
    t.raised = c(0xfafafd);
    t.panel = editor;
    t.thread = editor;
    t.panel_hover = ca(0x00000014);
    t.panel_active = ca(0xdadada99);
    t.hairline = c(0xe4e5e6);
    t.divider = c(0xe4e5e6);
    t.line = ca(0xeaeaea40);
    t.selection = ca(0x0069cc40);
    t.fg = c(0x202020);
    t.fg_soft = c(0x202020);
    t.fg_muted = c(0x606060);
    t.fg_faint = c(0x6e7781);
    t.accent = c(0x0069cc);
    t.on_accent = c(0xffffff);
    t.accent_line = mix(t.accent, 0.35, editor);
    t.danger = c(0xad0707);
    t.syn_keyword = c(0xcf222e);
    t.syn_string = c(0x0a3069);
    t.syn_number = c(0x0550ae);
    t.syn_comment = c(0x6e7781);
    t.syn_function = c(0x8250df);
    t.syn_type = c(0x953800);
    t.syn_property = c(0x0550ae);
    t.git_modified = c(0x667309);
    t.git_added = c(0x587c0c);
    t.git_untracked = c(0x587c0c);
    t.git_deleted = c(0xad0707);
    t.git_conflict = c(0xad0707);
    t.git_ignored = c(0x8e8e90);
    t.diag_error = c(0xe51400);
    t.diag_warning = c(0xbf8803);
    t.diag_info = c(0x0063d3);
    t.diag_hint = c(0x6c6c6c);
    t.term = Ansi {
        black: c(0x000000),
        red: c(0xcd3131),
        green: c(0x107c10),
        yellow: c(0x949800),
        blue: c(0x0451a5),
        magenta: c(0xbc05bc),
        cyan: c(0x0598bc),
        white: c(0x555555),
        bright_black: c(0x666666),
        bright_red: c(0xf14c4c),
        bright_green: c(0x14ce14),
        bright_yellow: c(0xb5ba00),
        bright_blue: c(0x3b8eea),
        bright_magenta: c(0xd670d6),
        bright_cyan: c(0x29b8db),
        bright_white: c(0xa5a5a5),
    };
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(c: Rgba) -> u32 {
        let o = |x: f32| (x * 255.0).round() as u32;
        (o(c.r) << 16) | (o(c.g) << 8) | o(c.b)
    }

    /// Les couleurs relevées dans `2026-dark.json` et `2026-light.json`.
    #[test]
    fn couleurs_des_themes_2026() {
        let t = tokens(ResolvedTheme::Dark);
        assert_eq!([t.chrome, t.panel, t.fg, t.fg_muted, t.accent].map(hex), [0x191a1b, 0x121314, 0xbfbfbf, 0x8c8c8c, 0x3994bc]);
        let t = tokens(ResolvedTheme::Light);
        assert_eq!([t.chrome, t.panel, t.fg, t.fg_muted, t.accent].map(hex), [0xfafafd, 0xffffff, 0x202020, 0x606060, 0x0069cc]);
        let w = Workbench::of(ResolvedTheme::Dark);
        assert_eq!([w.tab_strip, w.surface_border, w.button].map(hex), [0x202122, 0x242526, 0x297aa0]);
        assert!((w.focused.a - 0x22 as f32 / 255.0).abs() < 1e-6 && hex(w.focused) == 0xffffff);
    }

    /// Graphite est un thème sombre : l'éditeur y prend Dark 2026, comme Sombre.
    #[test]
    fn graphite_et_sombre_donnent_dark_2026() {
        let of = |theme| format!("{:?}{:?}", tokens(theme), Workbench::of(theme));
        assert_eq!(of(ResolvedTheme::Graphite), of(ResolvedTheme::Dark));
        assert_ne!(of(ResolvedTheme::Light), of(ResolvedTheme::Dark));
    }
}
