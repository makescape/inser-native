//! Couleurs du terminal : les 16 ANSI des tokens (`tokens.term`), la palette 256 couleurs
//! standard d'xterm et les couleurs vraies. Le fond est `panel`, le texte `fg`, le curseur
//! `accent` (comme le thème xterm.js de sessions.ts).

use alacritty_terminal::term::color::Colors;
use alacritty_terminal::vte::ansi::{Color, NamedColor, Rgb};
use gpui_kit::Rgba;
use inser_ui::Tokens;

/// Couleurs de base d'un terminal, lues dans les tokens.
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub ansi: [Rgba; 16],
    pub foreground: Rgba,
    pub background: Rgba,
    pub cursor: Rgba,
    pub cursor_text: Rgba,
    pub selection: Rgba,
    pub selection_inactive: Rgba,
    pub scrollbar: Rgba,
}

impl Palette {
    /// Dans l'éditeur, le terminal a le fond du panneau du bas, pas celui des fichiers.
    pub fn on(mut self, background: Rgba) -> Self {
        self.background = background;
        self.cursor_text = background;
        self
    }

    pub fn from_tokens(t: &Tokens) -> Self {
        Self {
            ansi: t.term.as_array(),
            foreground: t.fg,
            background: t.panel,
            cursor: t.accent,
            cursor_text: t.panel,
            selection: t.selection,
            selection_inactive: t.panel_active,
            scrollbar: t.hairline,
        }
    }
}

fn rgb(c: Rgb) -> Rgba {
    Rgba { r: c.r as f32 / 255.0, g: c.g as f32 / 255.0, b: c.b as f32 / 255.0, a: 1.0 }
}

/// Couleur 16..256 de la palette xterm : cube 6×6×6 puis 24 gris.
pub fn indexed_256(index: u8) -> Option<Rgb> {
    match index {
        0..=15 => None,
        16..=231 => {
            let i = index - 16;
            let step = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
            Some(Rgb { r: step(i / 36), g: step((i / 6) % 6), b: step(i % 6) })
        }
        232..=255 => {
            let v = 8 + (index - 232) * 10;
            Some(Rgb { r: v, g: v, b: v })
        }
    }
}

/// Mélange à `t` de `a` dans `b`.
fn mix(a: Rgba, t: f32, b: Rgba) -> Rgba {
    inser_ui::tokens::mix(a, t, b)
}

/// Résout une couleur de cellule. `overrides` : couleurs redéfinies par le programme (OSC 4/10/11).
pub fn resolve(color: Color, palette: &Palette, overrides: &Colors) -> Rgba {
    match color {
        Color::Spec(c) => rgb(c),
        Color::Indexed(i) => {
            if let Some(c) = overrides[i as usize] {
                rgb(c)
            } else if i < 16 {
                palette.ansi[i as usize]
            } else {
                indexed_256(i).map(rgb).unwrap_or(palette.foreground)
            }
        }
        Color::Named(named) => {
            if let Some(c) = overrides[named as usize] {
                return rgb(c);
            }
            let index = named as usize;
            match named {
                NamedColor::Foreground | NamedColor::BrightForeground => palette.foreground,
                NamedColor::Background => palette.background,
                NamedColor::Cursor => palette.cursor,
                NamedColor::DimForeground => mix(palette.foreground, 0.5, palette.background),
                NamedColor::DimBlack
                | NamedColor::DimRed
                | NamedColor::DimGreen
                | NamedColor::DimYellow
                | NamedColor::DimBlue
                | NamedColor::DimMagenta
                | NamedColor::DimCyan
                | NamedColor::DimWhite => {
                    let base = index - NamedColor::DimBlack as usize;
                    mix(palette.ansi[base], 0.5, palette.background)
                }
                _ if index < 16 => palette.ansi[index],
                _ => palette.foreground,
            }
        }
    }
}

/// Texte gras en couleur claire (comportement par défaut d'xterm.js) : les 8 couleurs de base
/// passent à leur version vive.
pub fn brighten_bold(color: Color) -> Color {
    match color {
        Color::Named(n) if (n as usize) < 8 => Color::Indexed(n as u8 + 8),
        Color::Indexed(i) if i < 8 => Color::Indexed(i + 8),
        other => other,
    }
}

/// Texte atténué (SGR 2) : à mi-chemin du fond.
pub fn dim(color: Rgba, background: Rgba) -> Rgba {
    mix(color, 0.5, background)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn palette() -> Palette {
        Palette::from_tokens(&Tokens::graphite())
    }

    #[test]
    fn cube_et_gris_xterm() {
        assert_eq!(indexed_256(16), Some(Rgb { r: 0, g: 0, b: 0 }));
        assert_eq!(indexed_256(196), Some(Rgb { r: 255, g: 0, b: 0 }));
        assert_eq!(indexed_256(21), Some(Rgb { r: 0, g: 0, b: 255 }));
        assert_eq!(indexed_256(231), Some(Rgb { r: 255, g: 255, b: 255 }));
        assert_eq!(indexed_256(232), Some(Rgb { r: 8, g: 8, b: 8 }));
        assert_eq!(indexed_256(255), Some(Rgb { r: 238, g: 238, b: 238 }));
        assert_eq!(indexed_256(7), None);
    }

    #[test]
    fn seize_couleurs_des_tokens() {
        let p = palette();
        let none = Colors::default();
        let t = Tokens::graphite();
        assert_eq!(resolve(Color::Named(NamedColor::Red), &p, &none), t.term.red);
        assert_eq!(resolve(Color::Indexed(9), &p, &none), t.term.bright_red);
        assert_eq!(resolve(Color::Named(NamedColor::Foreground), &p, &none), t.fg);
        assert_eq!(resolve(Color::Named(NamedColor::Background), &p, &none), t.panel);
        let spec = resolve(Color::Spec(Rgb { r: 255, g: 0, b: 0 }), &p, &none);
        assert_eq!((spec.r, spec.g, spec.b), (1.0, 0.0, 0.0));
    }

    #[test]
    fn gras_en_couleur_vive() {
        assert_eq!(brighten_bold(Color::Named(NamedColor::Blue)), Color::Indexed(12));
        assert_eq!(brighten_bold(Color::Indexed(12)), Color::Indexed(12));
        assert_eq!(brighten_bold(Color::Named(NamedColor::Foreground)), Color::Named(NamedColor::Foreground));
    }
}
