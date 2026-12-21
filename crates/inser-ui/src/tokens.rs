//! Tokens de couleur d'inser, repris à l'identique de `inser/src/styles/theme.css`.
//! Un thème redéfinit les mêmes tokens ; aucun composant ne code une couleur en dur.

use gpui_kit::{Hsla, Rgba, rgb};
use inser_core::i18n::tr;
use serde::{Deserialize, Serialize};

/// Couleur `#rrggbb`.
const fn c(hex: u32) -> Rgba {
    Rgba {
        r: ((hex >> 16) & 0xff) as f32 / 255.0,
        g: ((hex >> 8) & 0xff) as f32 / 255.0,
        b: (hex & 0xff) as f32 / 255.0,
        a: 1.0,
    }
}

/// Couleur `#rrggbbaa`.
const fn ca(hex: u32) -> Rgba {
    Rgba {
        r: ((hex >> 24) & 0xff) as f32 / 255.0,
        g: ((hex >> 16) & 0xff) as f32 / 255.0,
        b: ((hex >> 8) & 0xff) as f32 / 255.0,
        a: (hex & 0xff) as f32 / 255.0,
    }
}

/// La disposition du mode Agents. Le thème et l'accent restent des réglages séparés.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Template {
    /// Barre de titre sur toute la largeur, barre latérale plus claire que le fil, liste plate.
    #[default]
    Classic,
    /// Une seule ligne d'en-tête, barre latérale plus sombre que le contenu, sessions par état.
    Studio,
}

impl Template {
    pub const ALL: [Template; 2] = [Self::Classic, Self::Studio];

    pub fn label(self) -> &'static str {
        match self {
            Self::Classic => tr("Classic", "Classique"),
            Self::Studio => "Studio",
        }
    }

    pub fn help(self) -> &'static str {
        match self {
            Self::Classic => tr("Full-width title bar and one list of sessions, most recent first", "Barre de titre sur toute la largeur et une seule liste de sessions, la plus récente d'abord"),
            Self::Studio => tr("One header row, a darker sidebar and sessions grouped by status", "Une seule ligne d'en-tête, une barre latérale plus sombre et les sessions groupées par état"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ThemeChoice {
    #[default]
    Graphite,
    Light,
    Dark,
    Bordeaux,
    /// Clair ou Bordeaux, comme Windows.
    System,
}

/// Le thème appliqué : Système devient Clair ou Bordeaux selon l'OS.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ResolvedTheme {
    Graphite,
    Light,
    Dark,
    Bordeaux,
}

impl ThemeChoice {
    pub const ALL: [ThemeChoice; 5] = [Self::Graphite, Self::Light, Self::Dark, Self::Bordeaux, Self::System];

    pub fn label(self) -> &'static str {
        match self {
            Self::Graphite => "Graphite",
            Self::Light => tr("Light", "Clair"),
            Self::Dark => tr("Dark", "Sombre"),
            Self::Bordeaux => "Bordeaux",
            Self::System => tr("System", "Système"),
        }
    }

    pub fn help(self) -> &'static str {
        match self {
            Self::Graphite => tr("Graphite frame and dark panels, the default Inser theme", "Le thème d'Inser : châssis graphite, panneaux sombres"),
            Self::Light => tr("Light neutral grays", "Gris clairs et neutres"),
            Self::Dark => tr("Deep neutral grays", "Gris très sombres et neutres"),
            Self::Bordeaux => tr("Burgundy gradient on the title bar and sidebar", "Barre de titre et barre latérale en dégradé lie-de-vin"),
            Self::System => tr("Light or Bordeaux based on your system appearance", "Clair ou Bordeaux, selon le thème du système"),
        }
    }

    pub fn resolve(self, system_light: bool) -> ResolvedTheme {
        match self {
            Self::Graphite => ResolvedTheme::Graphite,
            Self::Light => ResolvedTheme::Light,
            Self::Dark => ResolvedTheme::Dark,
            Self::Bordeaux => ResolvedTheme::Bordeaux,
            Self::System if system_light => ResolvedTheme::Light,
            Self::System => ResolvedTheme::Bordeaux,
        }
    }
}

impl ResolvedTheme {
    pub fn is_dark(self) -> bool {
        self != Self::Light
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Accent {
    #[default]
    Amber,
    Blue,
    Indigo,
    Violet,
    Pink,
    Teal,
    Emerald,
    Neutral,
}

impl Accent {
    pub const ALL: [Accent; 8] = [
        Self::Amber,
        Self::Blue,
        Self::Indigo,
        Self::Violet,
        Self::Pink,
        Self::Teal,
        Self::Emerald,
        Self::Neutral,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Amber => tr("Amber", "Ambre"),
            Self::Blue => tr("Blue", "Bleu"),
            Self::Indigo => "Indigo",
            Self::Violet => "Violet",
            Self::Pink => tr("Pink", "Rose"),
            Self::Teal => tr("Teal", "Sarcelle"),
            Self::Emerald => tr("Emerald", "Émeraude"),
            Self::Neutral => tr("Neutral", "Neutre"),
        }
    }

    /// (pastille, teinte sur thème sombre, teinte sur Clair)
    fn hues(self) -> (u32, u32, u32) {
        match self {
            Self::Amber => (0xf2a14a, 0xf2a14a, 0x8f5a00),
            Self::Blue => (0x2b7fff, 0x51a2ff, 0x155dfc),
            Self::Indigo => (0x615fff, 0x7c86ff, 0x4f39f6),
            Self::Violet => (0x8e51ff, 0xa684ff, 0x7f22fe),
            Self::Pink => (0xf6339a, 0xfb64b6, 0xc6005c),
            Self::Teal => (0x00bba7, 0x00d5be, 0x00786f),
            Self::Emerald => (0x00bc7d, 0x00d492, 0x007a55),
            Self::Neutral => (0x737373, 0xa1a1a1, 0x525252),
        }
    }

    pub fn swatch(self) -> Rgba {
        c(self.hues().0)
    }

    pub fn on(self, theme: ResolvedTheme) -> Rgba {
        let (_, dark, light) = self.hues();
        c(if theme.is_dark() { dark } else { light })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Density {
    Compact,
    #[default]
    Standard,
    Comfortable,
}

impl Density {
    pub const ALL: [Density; 3] = [Self::Compact, Self::Standard, Self::Comfortable];

    pub fn label(self) -> &'static str {
        match self {
            Self::Compact => tr("Compact", "Compacte"),
            Self::Standard => "Standard",
            Self::Comfortable => tr("Comfortable", "Aérée"),
        }
    }

    pub fn scale(self) -> f32 {
        match self {
            Self::Compact => 0.8,
            Self::Standard => 1.0,
            Self::Comfortable => 1.25,
        }
    }
}

/// Les seize couleurs ANSI du terminal.
#[derive(Clone, Copy, Debug)]
pub struct Ansi {
    pub black: Rgba,
    pub red: Rgba,
    pub green: Rgba,
    pub yellow: Rgba,
    pub blue: Rgba,
    pub magenta: Rgba,
    pub cyan: Rgba,
    pub white: Rgba,
    pub bright_black: Rgba,
    pub bright_red: Rgba,
    pub bright_green: Rgba,
    pub bright_yellow: Rgba,
    pub bright_blue: Rgba,
    pub bright_magenta: Rgba,
    pub bright_cyan: Rgba,
    pub bright_white: Rgba,
}

impl Ansi {
    pub fn as_array(&self) -> [Rgba; 16] {
        [
            self.black,
            self.red,
            self.green,
            self.yellow,
            self.blue,
            self.magenta,
            self.cyan,
            self.white,
            self.bright_black,
            self.bright_red,
            self.bright_green,
            self.bright_yellow,
            self.bright_blue,
            self.bright_magenta,
            self.bright_cyan,
            self.bright_white,
        ]
    }
}

/// Les fonds des contrôles, voir [`Tokens::fills`].
#[derive(Clone, Copy, Debug)]
pub struct Fills {
    /// Champ de saisie, piste d'un sélecteur ou d'un interrupteur éteint.
    pub field: Rgba,
    /// L'option choisie d'un sélecteur.
    pub selected: Rgba,
    pub button: Rgba,
    pub button_hover: Rgba,
    /// Le bouton mis en avant.
    pub strong: Rgba,
    pub strong_hover: Rgba,
}

/// Tous les tokens `--color-*` de theme.css, plus le dégradé du châssis de Bordeaux.
#[derive(Clone, Copy, Debug)]
pub struct Tokens {
    // Châssis
    pub chrome: Rgba,
    /// Bordeaux : dégradé du châssis (de gauche à droite, 100°). Sinon `None` : aplat `chrome`.
    pub chrome_fill: Option<(Rgba, Rgba)>,
    pub chrome_hover: Rgba,
    pub raised: Rgba,
    // Panneaux
    pub panel: Rgba,
    pub thread: Rgba,
    /// Base des cartes du fil quand elles s'éclaircissent depuis son fond (Studio). Sinon
    /// `None` : le gris presque noir de la feuille d'origine.
    pub thread_base: Option<Rgba>,
    pub panel_hover: Rgba,
    pub panel_active: Rgba,
    pub hairline: Rgba,
    pub divider: Rgba,
    pub line: Rgba,
    pub selection: Rgba,
    // Texte
    pub fg: Rgba,
    pub fg_soft: Rgba,
    pub fg_muted: Rgba,
    pub fg_faint: Rgba,
    // Accent et danger
    pub accent: Rgba,
    pub on_accent: Rgba,
    /// Filet teinté de l'accent : accent à 35 % sur `panel`.
    pub accent_line: Rgba,
    pub danger: Rgba,
    pub danger_strong: Rgba,
    pub on_danger: Rgba,
    // Syntaxe
    pub syn_keyword: Rgba,
    pub syn_string: Rgba,
    pub syn_number: Rgba,
    pub syn_comment: Rgba,
    pub syn_function: Rgba,
    pub syn_type: Rgba,
    pub syn_property: Rgba,
    // Icônes de types de fichiers
    pub ft_folder: Rgba,
    pub ft_rust: Rgba,
    pub ft_ts: Rgba,
    pub ft_js: Rgba,
    pub ft_json: Rgba,
    pub ft_config: Rgba,
    pub ft_md: Rgba,
    pub ft_css: Rgba,
    pub ft_html: Rgba,
    pub ft_py: Rgba,
    pub ft_image: Rgba,
    // Git
    pub git_modified: Rgba,
    pub git_added: Rgba,
    pub git_untracked: Rgba,
    pub git_deleted: Rgba,
    pub git_conflict: Rgba,
    pub git_ignored: Rgba,
    // Diff
    pub diff_inserted: Rgba,
    pub diff_inserted_strong: Rgba,
    pub diff_deleted: Rgba,
    pub diff_deleted_strong: Rgba,
    pub diff_inserted_fg: Rgba,
    pub diff_deleted_fg: Rgba,
    // Diagnostics
    pub diag_error: Rgba,
    pub diag_warning: Rgba,
    pub diag_info: Rgba,
    pub diag_hint: Rgba,
    // Terminal
    pub term: Ansi,
    // Mode Agents
    pub card: Rgba,
    pub card_line: Rgba,
    pub card_foot: Rgba,
    pub card_hover: Rgba,
    pub card_alert: Rgba,
    pub card_alert_line: Rgba,
    pub card_alert_foot: Rgba,
    pub group: Rgba,
    pub group_hover: Rgba,
    pub group_line: Rgba,
    pub switch_on: Rgba,
    pub on_switch: Rgba,
    pub agent_claude: Rgba,
    pub agent_codex: Rgba,
    pub agent_opencode: Rgba,
    /// Opacité de l'ombre des éléments flottants (`shadow-float`).
    pub shadow_alpha: f32,
}

/// Mélange `a` à `t` (0..1) dans `b` : `color-mix(in srgb, a t, b)`.
pub fn mix(a: Rgba, t: f32, b: Rgba) -> Rgba {
    Rgba {
        r: a.r * t + b.r * (1.0 - t),
        g: a.g * t + b.g * (1.0 - t),
        b: a.b * t + b.b * (1.0 - t),
        a: a.a * t + b.a * (1.0 - t),
    }
}

impl Tokens {
    pub fn graphite() -> Self {
        Self {
            chrome: c(0x2a2c31),
            chrome_fill: None,
            chrome_hover: c(0x34363c),
            raised: c(0x3b3e45),
            panel: c(0x1c1d21),
            thread: c(0x000000),
            thread_base: None,
            panel_hover: c(0x25272c),
            panel_active: c(0x2d2f35),
            hairline: c(0x36383f),
            divider: c(0x28292e),
            line: c(0x222327),
            selection: c(0x39404b),
            fg: c(0xe4e5e9),
            fg_soft: c(0xc9cad0),
            fg_muted: c(0x9c9ea7),
            fg_faint: c(0x7a7d87),
            accent: c(0xf2a14a),
            on_accent: c(0x141414),
            accent_line: c(0x5a4126),
            danger: c(0xe5484d),
            danger_strong: c(0xc42b1c),
            on_danger: c(0xffffff),
            syn_keyword: c(0xc8a2f2),
            syn_string: c(0xa9cf8e),
            syn_number: c(0xe6c07b),
            syn_comment: c(0x858993),
            syn_function: c(0x7fb4f2),
            syn_type: c(0x72d0c4),
            syn_property: c(0xeb9fb4),
            ft_folder: c(0x8b9ab3),
            ft_rust: c(0xe8885c),
            ft_ts: c(0x5ea6f2),
            ft_js: c(0xe5c55a),
            ft_json: c(0x92c66f),
            ft_config: c(0xa3a9b8),
            ft_md: c(0x6dbcd9),
            ft_css: c(0xc487ea),
            ft_html: c(0xef7f6a),
            ft_py: c(0x4fc2b1),
            ft_image: c(0xdf86b6),
            git_modified: c(0x82aaf0),
            git_added: c(0x8cc77f),
            git_untracked: c(0x6cc4a8),
            git_deleted: c(0xef8a87),
            git_conflict: c(0xe88ad6),
            git_ignored: c(0x686b74),
            diff_inserted: c(0x1f2c24),
            diff_inserted_strong: c(0x2d4a35),
            diff_deleted: c(0x2e1f22),
            diff_deleted_strong: c(0x553034),
            diff_inserted_fg: c(0xcfe8c6),
            diff_deleted_fg: c(0xf0c4c2),
            diag_error: c(0xf0787b),
            diag_warning: c(0xdcc56b),
            diag_info: c(0x7fb4f2),
            diag_hint: c(0x7a7d87),
            term: Ansi {
                black: c(0x2d2f35),
                red: c(0xe5787b),
                green: c(0xa9cf8e),
                yellow: c(0xe6c07b),
                blue: c(0x7fb4f2),
                magenta: c(0xc8a2f2),
                cyan: c(0x72d0c4),
                white: c(0xc9cbd1),
                bright_black: c(0x7a7d87),
                bright_red: c(0xf0999c),
                bright_green: c(0xbfe0a6),
                bright_yellow: c(0xf0d39a),
                bright_blue: c(0xa2c9f7),
                bright_magenta: c(0xdabff8),
                bright_cyan: c(0x96e2d8),
                bright_white: c(0xf2f3f5),
            },
            card: c(0x24262b),
            card_line: c(0x33353b),
            card_foot: c(0x2e3035),
            card_hover: c(0x4a4d55),
            card_alert: c(0x2b2924),
            card_alert_line: c(0x655737),
            card_alert_foot: c(0x443d2e),
            group: c(0x212227),
            group_hover: c(0x26272d),
            group_line: c(0x2b2c32),
            switch_on: c(0x7ccf00),
            on_switch: c(0x141414),
            agent_claude: c(0xd97757),
            agent_codex: c(0x7fb4f2),
            agent_opencode: c(0xc8a2f2),
            shadow_alpha: 0.5,
        }
    }

    pub fn light() -> Self {
        Self {
            chrome: c(0xe3e5ea),
            chrome_fill: None,
            chrome_hover: c(0xd7dae1),
            raised: c(0xffffff),
            panel: c(0xf6f7f9),
            thread: c(0xffffff),
            thread_base: None,
            panel_hover: c(0xeceef2),
            panel_active: c(0xe4e7ec),
            hairline: c(0xd5d8de),
            divider: c(0xe3e4e7),
            line: c(0xeef0f3),
            selection: c(0xcfdcf3),
            fg: c(0x18181c),
            fg_soft: c(0x3d3d45),
            fg_muted: c(0x5f5f69),
            fg_faint: c(0x75757f),
            accent: c(0x8f5a00),
            on_accent: c(0xffffff),
            accent_line: c(0x000000), // recalculé par `with_accent`
            danger: c(0xcf222e),
            danger_strong: c(0xc42b1c),
            on_danger: c(0xffffff),
            syn_keyword: c(0x8250df),
            syn_string: c(0x116329),
            syn_number: c(0x953800),
            syn_comment: c(0x616a73),
            syn_function: c(0x0550ae),
            syn_type: c(0x0a6b72),
            syn_property: c(0xa3325f),
            ft_folder: c(0x5d6b85),
            ft_rust: c(0xb54a19),
            ft_ts: c(0x1d6bc9),
            ft_js: c(0x8a6a00),
            ft_json: c(0x3b7a1c),
            ft_config: c(0x5f6675),
            ft_md: c(0x127a96),
            ft_css: c(0x8a3cc0),
            ft_html: c(0xc03f1f),
            ft_py: c(0x0d7a6b),
            ft_image: c(0xb3337a),
            git_modified: c(0x1f5fbf),
            git_added: c(0x1a7f37),
            git_untracked: c(0x0b7468),
            git_deleted: c(0xc4262e),
            git_conflict: c(0xa3309a),
            git_ignored: c(0x8a8f98),
            diff_inserted: c(0xe3f3e7),
            diff_inserted_strong: c(0xbfe5c9),
            diff_deleted: c(0xfbe9ea),
            diff_deleted_strong: c(0xf3c4c7),
            diff_inserted_fg: c(0x1a6b34),
            diff_deleted_fg: c(0xb4232c),
            diag_error: c(0xc4262e),
            diag_warning: c(0x7a5500),
            diag_info: c(0x1f63c4),
            diag_hint: c(0x6e7781),
            term: Ansi {
                black: c(0x1f2328),
                red: c(0xcf222e),
                green: c(0x116329),
                yellow: c(0x7d4e00),
                blue: c(0x0550ae),
                magenta: c(0x8250df),
                cyan: c(0x1b7c83),
                white: c(0x59636e),
                bright_black: c(0x57606a),
                bright_red: c(0xa40e26),
                bright_green: c(0x1a7f37),
                bright_yellow: c(0x633c01),
                bright_blue: c(0x0969da),
                bright_magenta: c(0x7c45d0),
                bright_cyan: c(0x17707f),
                bright_white: c(0x636c76),
            },
            card: c(0xffffff),
            card_line: c(0xe1e3e8),
            card_foot: c(0xf4f5f7),
            card_hover: c(0xe9ebef),
            card_alert: c(0xfffaf0),
            card_alert_line: c(0xe4c98e),
            card_alert_foot: c(0xf2e5c7),
            group: c(0xffffff),
            group_hover: c(0xf8f9fb),
            group_line: c(0xeceef2),
            switch_on: c(0x3c6300),
            on_switch: c(0xffffff),
            agent_claude: c(0xb8613a),
            agent_codex: c(0x1f63c4),
            agent_opencode: c(0x7845bb),
            shadow_alpha: 0.16,
        }
    }

    /// Sombre : Graphite réglé sur un fond plus sombre.
    pub fn dark() -> Self {
        let mut t = Self::graphite();
        t.chrome = c(0x181818);
        t.chrome_hover = c(0x242424);
        t.raised = c(0x2b2b2b);
        t.panel = c(0x141414);
        t.thread = c(0x0e0e0e);
        t.panel_hover = c(0x1c1c1c);
        t.panel_active = c(0x242424);
        t.hairline = c(0x2e2e2e);
        t.divider = c(0x232323);
        t.line = c(0x1b1b1b);
        t.selection = c(0x2f3846);
        t.fg = c(0xebebeb);
        t.fg_soft = c(0xd6d6d6);
        t.fg_muted = c(0xa0a0a0);
        t.fg_faint = c(0x8e8e8e);
        t.term.black = c(0x2a2a2a);
        t.card = c(0x1c1c1c);
        t.card_line = c(0x2a2a2a);
        t.card_foot = c(0x242424);
        t.card_hover = c(0x333333);
        t.group = c(0x1c1c1c);
        t.group_hover = c(0x212121);
        t.group_line = c(0x262626);
        t
    }

    /// Bordeaux : châssis en dégradé lie-de-vin, contenu brun très sombre.
    pub fn bordeaux() -> Self {
        let mut t = Self::graphite();
        t.chrome_fill = Some((c(0x5a332c), c(0x37262c)));
        t.chrome = c(0x2a2927);
        t.chrome_hover = ca(0xffffff14);
        t.raised = c(0x2f2d2b);
        t.panel = c(0x191816);
        t.thread = c(0x141311);
        t.panel_hover = c(0x211f1d);
        t.panel_active = c(0x2a2927);
        t.hairline = c(0x383735);
        t.divider = c(0x2b2a28);
        t.line = c(0x1f1e1c);
        t.selection = c(0x3d3436);
        t.fg = c(0xf3eeea);
        t.fg_soft = c(0xe2ddd8);
        t.fg_muted = c(0xb3aca7);
        t.fg_faint = c(0x8f8b87);
        t.term.black = c(0x2f2d2b);
        t.card = c(0x22211f);
        t.card_line = c(0x2f2e2c);
        t.card_foot = c(0x2a2927);
        t.card_hover = c(0x3a3936);
        t.group = c(0x22211f);
        t.group_hover = c(0x282725);
        t.group_line = c(0x2e2d2b);
        t
    }

    pub fn for_theme(theme: ResolvedTheme) -> Self {
        match theme {
            ResolvedTheme::Graphite => Self::graphite(),
            ResolvedTheme::Light => Self::light(),
            ResolvedTheme::Dark => Self::dark(),
            ResolvedTheme::Bordeaux => Self::bordeaux(),
        }
    }

    /// Tokens d'un thème et d'un accent, comme theme.css les pose sur la racine.
    pub fn resolve(theme: ResolvedTheme, accent: Accent) -> Self {
        let mut t = Self::for_theme(theme);
        t.accent = accent.on(theme);
        // Graphite + Ambre garde la valeur réglée à la main ; sinon le mélange de theme.css.
        if !(theme == ResolvedTheme::Graphite && accent == Accent::Amber) {
            t.accent_line = mix(t.accent, 0.35, t.panel);
        }
        // Rose sur Clair se confondrait avec le rouge : le danger passe à l'orange brûlé.
        if theme == ResolvedTheme::Light && accent == Accent::Pink {
            t.danger = c(0xb84500);
        }
        t
    }

    /// Les tokens d'un thème dans un template. Classique rend exactement [`Self::resolve`].
    pub fn for_template(template: Template, theme: ResolvedTheme, accent: Accent) -> Self {
        let t = Self::resolve(theme, accent);
        match template {
            Template::Classic => t,
            Template::Studio => t.studio(theme),
        }
    }

    /// Le texte à `part` (0 à 1) d'opacité : un voile qui éclaircit un fond sombre, l'assombrit en
    /// clair, et garde le même écart sur n'importe quelle surface.
    pub fn veil(&self, part: f32) -> Rgba {
        Rgba { a: part, ..self.fg }
    }

    /// Les fonds des champs et des boutons posés sur un panneau. Le châssis est plus clair que les
    /// panneaux dans les thèmes d'origine, qui s'en servent ; Studio sombre le met dessous, et un
    /// bouton de sa couleur y paraîtrait creusé : il prend des voiles.
    pub fn fills(&self) -> Fills {
        // Seul Studio sombre éclaircit ses surfaces depuis le fond du fil.
        if self.thread_base.is_some() {
            let v = |part| self.veil(part);
            Fills { field: v(0.04), selected: v(0.14), button: v(0.08), button_hover: v(0.14), strong: v(0.14), strong_hover: v(0.20) }
        } else {
            Fills { field: self.chrome, selected: self.raised, button: self.chrome, button_hover: self.panel_active, strong: self.raised, strong_hover: self.card_hover }
        }
    }

    /// Studio : des gris neutres très proches, le châssis sous le contenu et le contenu sous les
    /// cartes. Survols, sélections et filets sont des voiles ; `raised` et les cartes restent
    /// opaques, ils portent aussi les menus flottants. Clair a déjà cet ordre, et le dégradé de
    /// Bordeaux fait son identité : ces deux thèmes gardent leurs couleurs.
    fn studio(mut self, theme: ResolvedTheme) -> Self {
        let dark = match theme {
            ResolvedTheme::Graphite => false,
            ResolvedTheme::Dark => true,
            ResolvedTheme::Light | ResolvedTheme::Bordeaux => return self,
        };
        let pick = |graphite: u32, deep: u32| c(if dark { deep } else { graphite });
        self.fg = c(0xf5f5f5);
        self.fg_soft = c(0xbbbbbb);
        self.fg_muted = c(0xa0a0a0);
        self.fg_faint = c(0x8e8e8e);
        self.chrome = pick(0x101010, 0x0a0a0a);
        self.panel = pick(0x141414, 0x0e0e0e);
        self.thread = self.panel;
        self.thread_base = Some(self.thread);
        self.raised = pick(0x222222, 0x1d1d1d);
        self.chrome_hover = self.veil(0.06);
        self.panel_hover = self.veil(0.06);
        self.panel_active = self.veil(0.08);
        self.hairline = self.veil(0.12);
        self.divider = self.veil(0.08);
        self.line = pick(0x1a1a1a, 0x141414);
        self.card = pick(0x191919, 0x141414);
        self.card_line = self.veil(0.08);
        self.card_foot = pick(0x1f1f1f, 0x1a1a1a);
        self.card_hover = self.veil(0.20);
        self.group = self.card;
        self.group_hover = self.veil(0.06);
        self.group_line = self.veil(0.08);
        self.accent_line = mix(self.accent, 0.35, self.panel);
        self
    }

    pub fn h(color: Rgba) -> Hsla {
        color.into()
    }
}

/// Raccourci `rgb(0x…)` pour les rares valeurs hors tokens (tests, aperçus).
pub fn hex(v: u32) -> Rgba {
    rgb(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Contrastes des thèmes, portés de `inser/src/styles/theme.test.ts` (Apparence, lot 5, AC-5.4).
    // Mêmes seuils : texte à 4,5:1, composants d'interface (interrupteur, accent sur le châssis)
    // à 3:1, accent à au moins 0,12 (oklab) du rouge « attend ta réponse ».

    const THEMES: [ResolvedTheme; 4] = [ResolvedTheme::Graphite, ResolvedTheme::Light, ResolvedTheme::Dark, ResolvedTheme::Bordeaux];

    type C = [f64; 4];

    fn v(c: Rgba) -> C {
        [c.r as f64 * 255.0, c.g as f64 * 255.0, c.b as f64 * 255.0, c.a as f64]
    }

    /// `#rrggbb` d'un token (arrondi à l'octet).
    fn to_hex(c: Rgba) -> u32 {
        let o = |x: f32| (x * 255.0).round() as u32;
        (o(c.r) << 16) | (o(c.g) << 8) | o(c.b)
    }

    fn hx(h: u32) -> C {
        [((h >> 16) & 0xff) as f64, ((h >> 8) & 0xff) as f64, (h & 0xff) as f64, 1.0]
    }

    /// `color-mix(in srgb, a p, b)`, prémultiplié comme dans le test d'origine.
    fn mixc(a: C, p: f64, b: C) -> C {
        let alpha = a[3] * p + b[3] * (1.0 - p);
        if alpha == 0.0 {
            return [0.0; 4];
        }
        let ch = |i: usize| (a[i] * a[3] * p + b[i] * b[3] * (1.0 - p)) / alpha;
        [ch(0), ch(1), ch(2), alpha]
    }

    fn oklch(l: f64, c: f64, hue: f64) -> C {
        let (a, b) = (c * hue.to_radians().cos(), c * hue.to_radians().sin());
        let l_ = (l + 0.3963377774 * a + 0.2158037573 * b).powi(3);
        let m_ = (l - 0.1055613458 * a - 0.0638541728 * b).powi(3);
        let s_ = (l - 0.0894841775 * a - 1.291485548 * b).powi(3);
        let lin = [
            4.0767416621 * l_ - 3.3077115913 * m_ + 0.2309699292 * s_,
            -1.2684380046 * l_ + 2.6097574011 * m_ - 0.3413193965 * s_,
            -0.0041960863 * l_ - 0.7034186147 * m_ + 1.707614701 * s_,
        ];
        let g = |v: f64| {
            let x = v.clamp(0.0, 1.0);
            255.0 * if x <= 0.0031308 { 12.92 * x } else { 1.055 * x.powf(1.0 / 2.4) - 0.055 }
        };
        [g(lin[0]), g(lin[1]), g(lin[2]), 1.0]
    }

    /// `top` posé sur `bottom` (opaque).
    fn over(top: C, bottom: C) -> C {
        let ch = |i: usize| top[i] * top[3] + bottom[i] * (1.0 - top[3]);
        [ch(0), ch(1), ch(2), 1.0]
    }

    fn lin(c: f64) -> f64 {
        let c = c / 255.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    }

    fn luminance(c: C) -> f64 {
        0.2126 * lin(c[0]) + 0.7152 * lin(c[1]) + 0.0722 * lin(c[2])
    }

    fn ratio(fg: C, bg: C) -> f64 {
        let (a, b) = (luminance(over(fg, bg)), luminance(bg));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    /// Écart perçu (oklab) entre deux couleurs opaques.
    fn distance(x: C, y: C) -> f64 {
        let lab = |c: C| {
            let (r, g, b) = (lin(c[0]), lin(c[1]), lin(c[2]));
            let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
            let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
            let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
            [
                0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s,
                1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s,
                0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s,
            ]
        };
        let (a, b) = (lab(x), lab(y));
        ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
    }

    /// Les tokens `--th-*` du fil que le test mesure, comme `thread.css` (`.agent-thread`) les
    /// calcule depuis les tokens d'inser. `ThreadTheme` vit dans `inser-agents-ui`, hors de portée
    /// d'`inser-ui` : on reprend ici les valeurs de la feuille.
    struct Fil {
        background: C,
        foreground: C,
        card: C,
        muted_fg: C,
        message: C,
        primary: C,
        primary_fg: C,
        message_action_fg: C,
        warning_fg: C,
        error_fg: C,
        info_fg: C,
    }

    fn fil(theme: ResolvedTheme, accent: Accent, t: &Tokens) -> Fil {
        let light = theme == ResolvedTheme::Light;
        let white = hx(0xffffff);
        let n950 = t.thread_base.map_or_else(|| oklch(0.145, 0.0, 0.0), v);
        let (mut primary, mut primary_fg, mut message_action_fg) =
            (if light { hx(0x2563eb) } else { oklch(0.571, 0.21, 264.0) }, white, white);
        if accent != Accent::Amber {
            primary = v(t.accent);
            primary_fg = v(t.on_accent);
            message_action_fg = v(t.on_accent);
        }
        Fil {
            background: v(t.thread),
            foreground: if light { hx(0x18181c) } else { oklch(0.97, 0.0, 0.0) },
            card: if light { hx(0xf7f8fa) } else { mixc(n950, 0.97, white) },
            muted_fg: if light { hx(0x5f5f69) } else { oklch(0.708, 0.0, 0.0) },
            message: if light { hx(0xeef0f3) } else { mixc(n950, 0.92, white) },
            primary,
            primary_fg,
            message_action_fg,
            warning_fg: if light { hx(0x8a5a00) } else { oklch(0.828, 0.189, 84.429) },
            error_fg: if light { hx(0xc4262e) } else { oklch(0.704, 0.191, 22.216) },
            info_fg: if light { hx(0x1f63c4) } else { oklch(0.707, 0.165, 254.624) },
        }
    }

    /// Ce qui ne tient pas son seuil pour un thème et un accent (vide si tout passe).
    fn failures(template: Template, theme: ResolvedTheme, accent: Accent) -> Vec<String> {
        let t = Tokens::for_template(template, theme, accent);
        let mut bad = Vec::new();
        let mut seuil = |what: &str, fg: C, bg: C, min: f64| {
            let r = ratio(fg, bg);
            if r < min {
                bad.push(format!("{what} {r:.2}:1 (< {min})"));
            }
        };

        let mut surfaces = vec![("chrome".to_string(), v(t.chrome)), ("panel".into(), v(t.panel)), ("thread".into(), v(t.thread)), ("group".into(), v(t.group))];
        // Le châssis en dégradé de Bordeaux : chaque arrêt connu (seules les extrémités sont portées).
        if let Some((a, b)) = t.chrome_fill {
            surfaces.push(("châssis (départ)".into(), v(a)));
            surfaces.push(("châssis (arrivée)".into(), v(b)));
        }
        for (name, fg) in [("fg", t.fg), ("fg_soft", t.fg_soft), ("fg_muted", t.fg_muted)] {
            for (s, bg) in &surfaces {
                seuil(&format!("{name} sur {s}"), v(fg), *bg, 4.5);
            }
        }
        for (name, bg) in [("raised", t.raised), ("panel_active", t.panel_active), ("card", t.card), ("selection", t.selection)] {
            seuil(&format!("fg sur {name}"), v(t.fg), over(v(bg), v(t.panel)), 4.5);
        }
        // Graphite : fg_muted sur raised mesure 4,0:1 (menus) ; inchangé, il n'est exigé qu'ailleurs.
        if theme != ResolvedTheme::Graphite || template == Template::Studio {
            seuil("fg_muted sur raised", v(t.fg_muted), v(t.raised), 4.5);
        }
        for (name, bg) in [("panel", t.panel), ("thread", t.thread), ("group", t.group)] {
            seuil(&format!("accent sur {name}"), v(t.accent), v(bg), 4.5);
        }
        // Sur le châssis, l'accent ne colore que des icônes (Server du distant connecté) : 3:1.
        seuil("accent sur chrome", v(t.accent), v(t.chrome), 3.0);
        if accent != Accent::Amber {
            seuil("on_accent sur accent", v(t.on_accent), v(t.accent), 4.5);
        }
        let syntaxe_et_etats = [
            ("syn_keyword", t.syn_keyword),
            ("syn_string", t.syn_string),
            ("syn_number", t.syn_number),
            ("syn_comment", t.syn_comment),
            ("syn_function", t.syn_function),
            ("syn_type", t.syn_type),
            ("syn_property", t.syn_property),
            ("fg_muted", t.fg_muted),
            ("git_modified", t.git_modified),
            ("git_added", t.git_added),
            ("git_untracked", t.git_untracked),
            ("git_deleted", t.git_deleted),
            ("git_conflict", t.git_conflict),
            ("diag_error", t.diag_error),
            ("diag_warning", t.diag_warning),
            ("diag_info", t.diag_info),
        ];
        for (name, fg) in syntaxe_et_etats {
            seuil(&format!("{name} sur panel"), v(fg), v(t.panel), 4.5);
        }
        // Bouton d'avertissement (« Éteindre ») : son libellé sur sa propre teinte, au repos (12 %)
        // et survolé (18 %).
        for (name, bg) in [("panel", t.panel), ("group", t.group)] {
            for share in [0.12, 0.18] {
                let mut fill = v(t.diag_warning);
                fill[3] = share;
                seuil(&format!("diag_warning sur sa teinte à {share}, {name}"), v(t.diag_warning), over(fill, v(bg)), 4.5);
            }
        }
        // Interrupteur actif (composant d'interface, 3:1) : la pastille sur le vert, le vert sur son fond.
        seuil("on_switch sur switch_on", v(t.on_switch), v(t.switch_on), 3.0);
        for (name, bg) in [("panel", t.panel), ("group", t.group)] {
            seuil(&format!("switch_on sur {name}"), v(t.switch_on), v(bg), 3.0);
        }
        seuil("diff_inserted_fg", v(t.diff_inserted_fg), v(t.diff_inserted), 4.5);
        seuil("diff_deleted_fg", v(t.diff_deleted_fg), v(t.diff_deleted), 4.5);
        // ANSI : les 16 sur fond clair ; sur fond sombre, noir et noir vif sont des fonds.
        let a = &t.term;
        let mut ansi = vec![
            ("red", a.red),
            ("green", a.green),
            ("yellow", a.yellow),
            ("blue", a.blue),
            ("magenta", a.magenta),
            ("cyan", a.cyan),
            ("white", a.white),
            ("bright_red", a.bright_red),
            ("bright_green", a.bright_green),
            ("bright_yellow", a.bright_yellow),
            ("bright_blue", a.bright_blue),
            ("bright_magenta", a.bright_magenta),
            ("bright_cyan", a.bright_cyan),
            ("bright_white", a.bright_white),
        ];
        if theme == ResolvedTheme::Light {
            ansi.push(("black", a.black));
            ansi.push(("bright_black", a.bright_black));
        }
        for (name, fg) in ansi {
            seuil(&format!("term.{name} sur panel"), v(fg), v(t.panel), 4.5);
        }

        // Le fil (thread.css), posé sur les mêmes variables d'inser.
        let f = fil(theme, accent, &t);
        let card = over(f.card, f.background);
        for (name, surface) in [("fond", f.background), ("carte", card)] {
            seuil(&format!("fil : texte sur {name}"), f.foreground, surface, 4.5);
            seuil(&format!("fil : texte discret sur {name}"), f.muted_fg, surface, 4.5);
        }
        seuil("fil : bulle", f.foreground, over(f.message, f.background), 4.5);
        seuil("fil : bouton principal", f.primary_fg, f.primary, 4.5);
        seuil("fil : Envoyer", f.message_action_fg, f.primary, 4.5);
        for (name, fg) in [("warning-foreground", f.warning_fg), ("error-foreground", f.error_fg), ("info-foreground", f.info_fg)] {
            seuil(&format!("fil : {name}"), fg, f.background, 4.5);
        }

        // L'accent ne se confond pas avec la couleur « attend ta réponse » (`danger`).
        let gap = distance(v(t.accent), v(t.danger));
        if gap < 0.12 {
            bad.push(format!("accent proche de danger ({gap:.3})"));
        }
        bad
    }

    fn all_failures(theme: ResolvedTheme) -> Vec<String> {
        Template::ALL
            .iter()
            .flat_map(|&template| Accent::ALL.iter().map(move |&a| (template, a)))
            .flat_map(|(template, a)| failures(template, theme, a).into_iter().map(move |f| format!("{template:?} / {a:?} : {f}")))
            .collect()
    }

    /// Studio pose le châssis sous le contenu, sans toucher à Classique, à Clair ni à Bordeaux.
    #[test]
    fn studio_assombrit_le_chassis_et_laisse_les_autres_themes() {
        let lum = |c: Rgba| luminance(v(c));
        for theme in [ResolvedTheme::Graphite, ResolvedTheme::Dark] {
            let t = Tokens::for_template(Template::Studio, theme, Accent::Amber);
            assert!(lum(t.chrome) < lum(t.thread) && lum(t.thread) < lum(t.raised), "{theme:?}");
            assert_eq!(to_hex(t.thread), to_hex(t.panel));
            assert!(t.chrome_fill.is_none());
            // Neutres, et un écart discret : la ligne active se lit sans trancher.
            for gray in [t.chrome, t.panel, t.card, t.raised, t.fg, t.fg_muted] {
                assert!(gray.r == gray.g && gray.g == gray.b && gray.a == 1.0, "{theme:?}");
            }
            let active = ratio(v(t.raised), v(t.chrome));
            assert!((1.1..1.3).contains(&active), "{theme:?} {active}");
            assert!(t.chrome_hover.a < 0.1 && t.hairline.a < 0.2);
            // Un bouton se détache toujours vers le clair, survolé plus encore.
            let f = t.fills();
            for surface in [t.panel, t.card, t.raised] {
                let seen = |fill: Rgba| luminance(over(v(fill), v(surface)));
                assert!(lum(surface) < seen(f.field) && seen(f.field) < seen(f.button) && seen(f.button) < seen(f.button_hover));
                assert!(seen(f.strong) < seen(f.strong_hover) && seen(f.field) < seen(f.selected));
                assert!(ratio(v(t.fg_soft), over(v(f.button), v(surface))) >= 4.5, "{theme:?}");
            }
        }
        for theme in THEMES {
            let classic = Tokens::for_template(Template::Classic, theme, Accent::Blue);
            let before = Tokens::resolve(theme, Accent::Blue);
            assert_eq!(format!("{classic:?}"), format!("{before:?}"));
        }
        for theme in [ResolvedTheme::Light, ResolvedTheme::Bordeaux] {
            let studio = Tokens::for_template(Template::Studio, theme, Accent::Amber);
            assert_eq!(format!("{studio:?}"), format!("{:?}", Tokens::resolve(theme, Accent::Amber)));
        }
    }

    /// La mesure elle-même : 21:1 aux bornes, et l'exception connue de Graphite (fg_muted sur
    /// raised, 4,0:1) reste sous le seuil, d'où son exclusion.
    #[test]
    fn mesure_de_contraste() {
        assert!((ratio(hx(0xffffff), hx(0x000000)) - 21.0).abs() < 1e-9);
        let t = Tokens::graphite();
        let r = ratio(v(t.fg_muted), v(t.raised));
        assert!((3.9..4.5).contains(&r), "{r}");
    }

    #[test]
    fn contrastes_graphite() {
        assert_eq!(all_failures(ResolvedTheme::Graphite), Vec::<String>::new());
    }

    #[test]
    fn contrastes_light() {
        assert_eq!(all_failures(ResolvedTheme::Light), Vec::<String>::new());
    }

    #[test]
    fn contrastes_dark() {
        assert_eq!(all_failures(ResolvedTheme::Dark), Vec::<String>::new());
    }

    #[test]
    fn contrastes_bordeaux() {
        assert_eq!(all_failures(ResolvedTheme::Bordeaux), Vec::<String>::new());
    }

    /// Les teintes d'accent sont celles des blocs `data-accent` de theme.css.
    #[test]
    fn teintes_d_accent_egales_aux_feuilles() {
        let feuilles = [
            (Accent::Amber, 0xf2a14a, 0x8f5a00),
            (Accent::Blue, 0x51a2ff, 0x155dfc),
            (Accent::Indigo, 0x7c86ff, 0x4f39f6),
            (Accent::Violet, 0xa684ff, 0x7f22fe),
            (Accent::Pink, 0xfb64b6, 0xc6005c),
            (Accent::Teal, 0x00d5be, 0x00786f),
            (Accent::Emerald, 0x00d492, 0x007a55),
            (Accent::Neutral, 0xa1a1a1, 0x525252),
        ];
        for (accent, dark, light) in feuilles {
            for theme in THEMES {
                let attendu = if theme.is_dark() { dark } else { light };
                assert_eq!(to_hex(Tokens::resolve(theme, accent).accent), attendu, "{theme:?}/{accent:?}");
            }
        }
    }

    /// Aperçus de la page Apparence (`stores/appearance.ts`) : châssis, panel, hairline, raised, fg, fg_muted.
    #[test]
    fn apercus_egaux_aux_tokens() {
        let apercus = [
            (ResolvedTheme::Graphite, [0x2a2c31, 0x1c1d21, 0x36383f, 0x3b3e45, 0xe4e5e9, 0x9c9ea7]),
            (ResolvedTheme::Light, [0xe3e5ea, 0xf6f7f9, 0xd5d8de, 0xffffff, 0x18181c, 0x5f5f69]),
            (ResolvedTheme::Dark, [0x181818, 0x141414, 0x2e2e2e, 0x2b2b2b, 0xebebeb, 0xa0a0a0]),
            (ResolvedTheme::Bordeaux, [0x2a2927, 0x191816, 0x383735, 0x2f2d2b, 0xf3eeea, 0xb3aca7]),
        ];
        for (theme, attendu) in apercus {
            let t = Tokens::resolve(theme, Accent::Amber);
            let vus = [t.chrome, t.panel, t.hairline, t.raised, t.fg, t.fg_muted].map(to_hex);
            assert_eq!(vus, attendu, "{theme:?}");
        }
        // Bordeaux : le dégradé du châssis part de #5a332c et finit sur #37262c.
        let fill = Tokens::resolve(ResolvedTheme::Bordeaux, Accent::Amber).chrome_fill.map(|(a, b)| (to_hex(a), to_hex(b)));
        assert_eq!(fill, Some((0x5a332c, 0x37262c)));
    }

    #[test]
    fn systeme_suit_l_os() {
        assert_eq!(ThemeChoice::System.resolve(true), ResolvedTheme::Light);
        assert_eq!(ThemeChoice::System.resolve(false), ResolvedTheme::Bordeaux);
    }
}
