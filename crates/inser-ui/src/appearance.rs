//! Apparence (Réglages › Apparence) : thème, accent, taille du texte, densité.
//! Sans fichier de préférences, anglais, Graphite, Ambre, 13 px et Standard.

use std::cell::Cell;
use std::path::{Path, PathBuf};

use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::{App, Global, Hsla, Pixels, SharedString, Window, px};
use inser_core::i18n::{Language, current, tr};
use serde::{Deserialize, Serialize};

use crate::tokens::{Accent, Density, ResolvedTheme, Template, ThemeChoice, Tokens};
use crate::vscode::theme::Workbench;

/// À 13 px, le corps et tous les autres rôles utilisent leur taille de référence.
pub const FONT_SIZE_MIN: u8 = 12;
pub const FONT_SIZE_MAX: u8 = 17;
pub const FONT_SIZE_DEFAULT: u8 = crate::typography::size::BODY as u8;

/// La version 2 avait décalé les cinq crans d'un pixel vers le haut. On revient
/// à une base de 13 et on garde leur position relative lors de la lecture.
pub const APPEARANCE_VERSION: u64 = 3;

/// Famille de l'interface (`FONT_SANS`) ou du code, du terminal (`FONT_MONO`). Le nom réel
/// dépend de la plateforme et de la sonde du démarrage (`fonts::load`) : police système et mono
/// système sous macOS, polices locales avec Geist en secours ailleurs. S'emploie partout où GPUI attend un nom de
/// famille : `.font_family(FONT_MONO)`, `font(FONT_MONO)`, `SharedString::from(FONT_MONO)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FontFamily {
    Sans,
    Mono,
}

impl FontFamily {
    pub fn name(self) -> &'static str {
        let f = crate::fonts::families();
        match self {
            FontFamily::Sans => f.sans,
            FontFamily::Mono => f.mono,
        }
    }
}

impl From<FontFamily> for SharedString {
    fn from(f: FontFamily) -> Self {
        SharedString::new_static(f.name())
    }
}

pub const FONT_SANS: FontFamily = FontFamily::Sans;
pub const FONT_MONO: FontFamily = FontFamily::Mono;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Appearance {
    pub language: Language,
    /// Disposition du mode Agents.
    pub template: Template,
    pub theme: ThemeChoice,
    pub accent: Accent,
    /// Taille du texte de l'interface, en pixels (12 à 17).
    pub font_size: u8,
    /// Marges des pages de réglages.
    pub density: Density,
}

impl Default for Appearance {
    fn default() -> Self {
        Self { language: Language::default(), template: Template::Classic, theme: ThemeChoice::Graphite, accent: Accent::Amber, font_size: FONT_SIZE_DEFAULT, density: Density::Standard }
    }
}

/// Le fichier tel qu'il est écrit : l'apparence et la version du format.
#[derive(Serialize)]
struct Stored<'a> {
    version: u64,
    #[serde(flatten)]
    appearance: &'a Appearance,
}

impl Appearance {
    /// Chaque champ invalide reprend son défaut, sans toucher aux autres.
    pub fn parse(json: &str) -> Self {
        let raw: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
        let d = Self::default();
        let field = |k: &str| raw.get(k).cloned().unwrap_or_default();
        let version = raw.get("version").and_then(|v| v.as_u64()).unwrap_or(1);
        let size = field("fontSize").as_u64().and_then(|v| u8::try_from(v).ok());
        let size = match version {
            0 | 1 => size.filter(|s| (12..=16).contains(s)),
            2 => size.filter(|s| (13..=17).contains(s)).map(|s| s - 1),
            _ => size,
        };
        Self {
            language: serde_json::from_value(field("language")).unwrap_or(d.language),
            template: serde_json::from_value(field("template")).unwrap_or(d.template),
            theme: serde_json::from_value(field("theme")).unwrap_or(d.theme),
            accent: serde_json::from_value(field("accent")).unwrap_or(d.accent),
            font_size: size.filter(|s| (FONT_SIZE_MIN..=FONT_SIZE_MAX).contains(s)).unwrap_or(d.font_size),
            density: serde_json::from_value(field("density")).unwrap_or(d.density),
        }
    }

    /// Le JSON d'`appearance.json`, version du format comprise.
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(&Stored { version: APPEARANCE_VERSION, appearance: self }).unwrap_or_default()
    }

    /// Chaque champ ramené dans ses bornes (une valeur hors plage reprend son défaut).
    pub fn validated(&self) -> Self {
        Self::parse(&self.to_json())
    }

    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path).map(|s| Self::parse(&s)).unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        use std::{fs, io::Write as _};
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        // Une écriture interrompue peut avoir laissé un fichier du même PID.
        // Ne jamais tronquer ni effacer le fichier temporaire d'un autre enregistrement.
        let pid = std::process::id();
        let mut attempt = 0;
        let (tmp, mut file) = loop {
            let tmp = path.with_extension(format!("{pid}-{attempt}.tmp"));
            match fs::File::create_new(&tmp) {
                Ok(file) => break (tmp, file),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && attempt < 8 => attempt += 1,
                Err(e) => return Err(e),
            }
        };
        let result = file.write_all(self.to_json().as_bytes());
        drop(file);
        result.and_then(|_| fs::rename(&tmp, path)).inspect_err(|_| {
            let _ = fs::remove_file(&tmp);
        })
    }
}

/// La fenêtre en cours de rendu. Les deux ont les mêmes couleurs ; quelques vues communes (palette,
/// icônes de fichiers, terminal) n'y ont pas la même forme.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Surface {
    #[default]
    Agents,
    Editor,
}

/// L'apparence courante et ses tokens résolus. Global de l'application.
pub struct InserTheme {
    pub appearance: Appearance,
    pub system_light: bool,
    pub resolved: ResolvedTheme,
    /// Les couleurs des deux fenêtres.
    pub tokens: Tokens,
    pub(crate) workbench: Workbench,
    /// Voir [`paint_surface`].
    painted: Cell<Surface>,
    path: Option<PathBuf>,
    save_failed: bool,
}

impl Global for InserTheme {}

impl InserTheme {
    pub fn get(cx: &App) -> &InserTheme {
        cx.global::<InserTheme>()
    }

    /// Les tokens du template, du thème et de l'accent choisis.
    fn resolve_tokens(&mut self) {
        self.resolved = self.appearance.theme.resolve(self.system_light);
        self.tokens = Tokens::for_template(self.appearance.template, self.resolved, self.appearance.accent);
        self.workbench = Workbench::of(&self.tokens);
    }

    /// Les menus natifs et les commandes sont créés au lancement.
    pub fn language_help(&self) -> &'static str {
        if self.path.is_none() {
            tr("No data folder available. Language changes cannot be saved.",
               "Dossier de données indisponible. Impossible d’enregistrer un changement de langue.")
        } else if self.save_failed {
            tr("Could not save your settings. Check write access and try again.",
               "Enregistrement impossible. Vérifiez les droits d’écriture et réessayez.")
        } else if self.appearance.language != current() {
            tr("Restart Inser to use French.", "Relancez Inser pour passer en anglais.")
        } else {
            tr("Applies to both modes after you restart Inser.", "S’applique aux deux modes après redémarrage d’Inser.")
        }
    }

    fn edited_appearance(&self, edit: impl FnOnce(&mut Appearance)) -> Appearance {
        let mut next = self.appearance;
        edit(&mut next);
        // Sans stockage, les réglages visuels restent utilisables pour cette
        // session. La langue, elle, ne peut s'appliquer qu'au prochain lancement.
        if self.path.is_none() {
            next.language = self.appearance.language;
        }
        next.validated()
    }

    /// Le réglage change l’échelle de l’interface et du fil ensemble.
    pub fn text_scale(&self) -> f32 {
        self.appearance.font_size as f32 / FONT_SIZE_DEFAULT as f32
    }

    /// `px` mis à l'échelle de la taille du texte (les textes seulement, comme les `rem`).
    pub fn text(&self, size: f32) -> Pixels {
        px(size * f32::from(self.appearance.font_size) / f32::from(FONT_SIZE_DEFAULT))
    }
}

/// Installe l'apparence lue depuis `path` (ou les valeurs par défaut).
pub fn init(path: Option<PathBuf>, window: Option<&mut Window>, cx: &mut App) {
    let appearance = path.as_deref().map(Appearance::load).unwrap_or_default();
    let system_light = window.as_ref().map(|w| is_light(w.appearance())).unwrap_or(false);
    let resolved = appearance.theme.resolve(system_light);
    let surface = if crate::mode::AppMode::is_agents(cx) { Surface::Agents } else { Surface::Editor };
    let tokens = Tokens::for_template(appearance.template, resolved, appearance.accent);
    cx.set_global(InserTheme {
        appearance,
        system_light,
        resolved,
        tokens,
        workbench: Workbench::of(&tokens),
        painted: Cell::new(surface),
        path,
        save_failed: false,
    });
    apply(cx);
}

/// À appeler en tête du rendu de la racine d'une fenêtre, et quand elle passe devant : [`surface`] est
/// ensuite la sienne.
pub fn paint_surface(surface: Surface, cx: &mut App) {
    if let Some(theme) = cx.try_global::<InserTheme>() {
        theme.painted.set(surface);
    }
}

/// La surface de la fenêtre en cours de rendu.
pub fn surface(cx: &App) -> Surface {
    cx.try_global::<InserTheme>().map(|t| t.painted.get()).unwrap_or_default()
}

/// Le template du mode Agents.
pub fn template(cx: &App) -> Template {
    InserTheme::get(cx).appearance.template
}

/// Le mode Agents suit-il le template Studio ?
pub fn studio(cx: &App) -> bool {
    template(cx) == Template::Studio
}

fn is_light(a: gpui_kit::WindowAppearance) -> bool {
    matches!(a, gpui_kit::WindowAppearance::Light | gpui_kit::WindowAppearance::VibrantLight)
}

/// Change un réglage, l'enregistre et repeint toutes les fenêtres.
pub fn set(cx: &mut App, edit: impl FnOnce(&mut Appearance)) {
    let t = cx.global_mut::<InserTheme>();
    let next = t.edited_appearance(edit);
    if next == t.appearance {
        return;
    }
    if let Some(path) = &t.path && let Err(e) = next.save(path) {
        eprintln!("inser: could not save appearance to {} ({e})", path.display());
        t.save_failed = true;
        cx.refresh_windows();
        return;
    }
    t.save_failed = false;
    t.appearance = next;
    t.resolve_tokens();
    apply(cx);
    cx.refresh_windows();
}

/// Le thème Système suit Windows : lit l'apparence de la fenêtre, puis la suit.
pub fn follow_window(window: &mut Window, cx: &mut App) {
    system_changed(is_light(window.appearance()), cx);
    window
        .observe_window_appearance(|window, cx| system_changed(is_light(window.appearance()), cx))
        .detach();
}

/// À appeler quand l'apparence de l'OS change (thème Système).
pub fn system_changed(light: bool, cx: &mut App) {
    let t = cx.global_mut::<InserTheme>();
    if t.system_light == light {
        return;
    }
    t.system_light = light;
    t.resolve_tokens();
    apply(cx);
    cx.refresh_windows();
}

fn h(c: gpui_kit::Rgba) -> Hsla {
    c.into()
}

/// Reporte les tokens d'inser sur le thème de gpui-component : ses composants
/// (boutons, champs, listes, menus, onglets, éditeur) prennent les couleurs d'inser.
fn apply(cx: &mut App) {
    let it = cx.global::<InserTheme>();
    let t = it.tokens;
    let dark = it.resolved.is_dark();
    // Le rem de gpui-component (sa racine le pose sur chaque fenêtre) : le corps, 13 px à l'échelle.
    let font_size = it.text(crate::typography::size::BODY);
    let mono_size = it.text(crate::typography::size::XS);
    Theme::change(if dark { ThemeMode::Dark } else { ThemeMode::Light }, None, cx);
    // Les animations suivent le réglage du système (« Réduire les animations » de macOS) : le
    // fondu du texte en flux et les ressorts de gpui-kit jouent, sauf si l'utilisateur les a
    // coupés. Les durées du thème restent nulles plus bas (pas de fondu des menus et dialogues).
    gpui_kit::base::set_reduce_motion_preference(gpui_kit::base::ReduceMotionPreference::System, cx);
    Theme::update(cx, |theme| {
        theme.font_family = FONT_SANS.into();
        theme.mono_font_family = FONT_MONO.into();
        theme.font_size = font_size;
        theme.mono_font_size = mono_size;
        theme.radius = px(6.0);
        theme.radius_lg = px(10.0);
        theme.shadow = true;
        // Pas de fondu ni de glissement : l'app d'origine n'anime que des couleurs (100 ms)
        // et le pliage des panneaux. Les infobulles, menus et dialogues apparaissent net.
        theme.motion.duration_fast = std::time::Duration::ZERO;
        theme.motion.duration_normal = std::time::Duration::ZERO;
        theme.motion.duration_slow = std::time::Duration::ZERO;
        let k = &mut theme.colors;
        k.background = h(t.panel);
        k.foreground = h(t.fg);
        k.border = h(t.hairline);
        k.muted = h(t.panel_hover);
        k.muted_foreground = h(t.fg_muted);
        k.accent = h(t.panel_hover);
        k.accent_foreground = h(t.fg);
        k.primary = h(t.accent);
        k.primary_hover = h(t.accent);
        k.primary_active = h(t.accent);
        k.primary_foreground = h(t.on_accent);
        k.secondary = h(t.raised);
        k.secondary_hover = h(t.chrome_hover);
        k.secondary_active = h(t.panel_active);
        k.secondary_foreground = h(t.fg);
        k.danger = h(t.danger);
        k.danger_hover = h(t.danger_strong);
        k.danger_active = h(t.danger_strong);
        k.danger_foreground = h(t.on_danger);
        k.warning = h(t.diag_warning);
        k.info = h(t.diag_info);
        k.success = h(t.git_added);
        k.input = h(t.hairline);
        k.ring = h(t.accent);
        k.caret = h(t.accent);
        k.selection = h(t.selection);
        k.popover = h(t.raised);
        k.popover_foreground = h(t.fg);
        k.list = h(t.panel);
        k.list_hover = h(t.panel_hover);
        k.list_active = h(t.panel_active);
        k.list_active_border = h(t.panel_active);
        k.list_even = h(t.panel);
        k.list_head = h(t.panel);
        k.tab = h(t.panel);
        k.tab_active = h(t.raised);
        k.tab_active_foreground = h(t.fg);
        k.tab_bar = h(t.panel);
        k.tab_foreground = h(t.fg_muted);
        k.title_bar = h(t.chrome);
        k.title_bar_border = h(t.chrome);
        k.status_bar = h(t.chrome);
        k.status_bar_border = h(t.chrome);
        k.sidebar = h(t.panel);
        k.sidebar_border = h(t.hairline);
        k.sidebar_foreground = h(t.fg);
        k.sidebar_accent = h(t.panel_active);
        k.sidebar_accent_foreground = h(t.fg);
        k.scrollbar = gpui_kit::transparent_black();
        k.scrollbar_thumb = h(t.hairline);
        k.scrollbar_thumb_hover = h(t.fg_faint);
        k.switch = h(t.hairline);
        k.window_border = h(t.hairline);
        k.drag_border = h(t.accent);
        k.drop_target = h(t.selection);
        k.link = h(t.accent);
        k.link_hover = h(t.accent);
        k.link_active = h(t.accent);
        k.red = h(t.term.red);
        k.green = h(t.term.green);
        k.blue = h(t.term.blue);
        k.yellow = h(t.term.yellow);
        k.magenta = h(t.term.magenta);
        k.cyan = h(t.term.cyan);
        theme.highlight_theme = highlight_theme(&t, dark);
    });
}

/// `#rrggbbaa` d'une couleur des tokens.
fn hex(c: gpui_kit::Rgba) -> String {
    let b = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}{:02x}", b(c.r), b(c.g), b(c.b), b(c.a))
}

/// Thème de coloration de l'éditeur (tree-sitter) d'après les tokens `syn_*` : DESIGN.md
/// « Syntaxe » (commentaires en italique, ponctuation `fg-muted`), gouttière et ligne
/// active de l'éditeur, teintes Git et diagnostics.
fn highlight_theme(t: &Tokens, dark: bool) -> std::sync::Arc<gpui_kit::component::highlighter::HighlightTheme> {
    use serde_json::json;
    let c = |v| json!({ "color": hex(v) });
    let json = json!({
        "name": "inser",
        "appearance": if dark { "dark" } else { "light" },
        "style": {
            "editor.background": hex(t.panel),
            "editor.foreground": hex(t.fg),
            "editor.active_line.background": hex(t.line),
            "editor.line_number": hex(t.fg_faint),
            "editor.active_line_number": hex(t.fg),
            "editor.invisible": hex(t.fg_faint),
            "editor.gutter.background": hex(t.panel),
            "error": hex(t.diag_error),
            "warning": hex(t.diag_warning),
            "info": hex(t.diag_info),
            "hint": hex(t.diag_hint),
            "success": hex(t.git_added),
            "created": hex(t.git_added),
            "modified": hex(t.git_modified),
            "deleted": hex(t.git_deleted),
            "created.background": hex(t.diff_inserted),
            "deleted.background": hex(t.diff_deleted),
            "syntax": {
                "keyword": c(t.syn_keyword),
                "string": c(t.syn_string),
                "string.escape": c(t.syn_string),
                "string.regex": c(t.syn_string),
                "string.special": c(t.syn_string),
                "string.special.symbol": c(t.syn_string),
                "text.literal": c(t.syn_string),
                "number": c(t.syn_number),
                "boolean": c(t.syn_number),
                "constant": c(t.syn_number),
                "comment": { "color": hex(t.syn_comment), "font_style": "italic" },
                "comment.doc": { "color": hex(t.syn_comment), "font_style": "italic" },
                "function": c(t.syn_function),
                "constructor": c(t.syn_type),
                "type": c(t.syn_type),
                "enum": c(t.syn_type),
                "tag": c(t.syn_keyword),
                "attribute": c(t.syn_property),
                "property": c(t.syn_property),
                "label": c(t.syn_property),
                "variable.special": c(t.syn_keyword),
                "operator": c(t.fg_muted),
                "punctuation": c(t.fg_muted),
                "punctuation.bracket": c(t.fg_muted),
                "punctuation.delimiter": c(t.fg_muted),
                "punctuation.special": c(t.fg_muted),
                "punctuation.list_marker": c(t.fg_muted),
                "title": { "color": hex(t.fg), "font_weight": 600 },
                "emphasis": { "font_style": "italic" },
                "emphasis.strong": { "font_weight": 700 },
                "link_text": c(t.accent),
                "link_uri": c(t.syn_string),
                "text.code.span": c(t.syn_string),
            }
        }
    });
    match serde_json::from_value(json) {
        Ok(theme) => std::sync::Arc::new(theme),
        Err(_) if dark => gpui_kit::component::highlighter::HighlightTheme::default_dark(),
        Err(_) => gpui_kit::component::highlighter::HighlightTheme::default_light(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn champ_invalide_reprend_son_defaut_seul() {
        let a = Appearance::parse(r#"{"theme":"light","accent":"nope","fontSize":40,"density":"compact"}"#);
        assert_eq!(a.theme, ThemeChoice::Light);
        assert_eq!(a.accent, Accent::Amber);
        assert_eq!(a.font_size, FONT_SIZE_DEFAULT);
        assert_eq!(a.density, Density::Compact);
    }

    /// Un thème retiré ou inconnu rend Graphite, sans toucher aux autres choix du profil.
    #[test]
    fn theme_inconnu_reprend_graphite_seul() {
        let a = Appearance::parse(r#"{"version":3,"language":"fr","template":"studio","theme":"retired","accent":"blue","fontSize":15,"density":"compact"}"#);
        assert_eq!(a, Appearance { language: Language::French, template: Template::Studio, theme: ThemeChoice::Graphite, accent: Accent::Blue, font_size: 15, density: Density::Compact });
    }

    #[test]
    fn theme_de_syntaxe_tire_des_tokens() {
        let t = Tokens::resolve(ResolvedTheme::Graphite, Accent::Amber);
        assert_eq!(highlight_theme(&t, true).name, "inser");
    }

    #[test]
    fn json_illisible_donne_les_defauts() {
        assert_eq!(Appearance::parse("{"), Appearance::default());
        assert_eq!(Appearance::parse("[]"), Appearance::default());
        assert_eq!(Appearance::parse(r#"{"version":"deux","fontSize":"14"}"#).font_size, FONT_SIZE_DEFAULT);
    }

    #[test]
    fn reprise_des_crans_de_zoom_sans_double_migration() {
        for original in 12..=16 {
            let from_v1 = Appearance::parse(&format!(r#"{{"theme":"light","fontSize":{original}}}"#));
            let from_v2 = Appearance::parse(&format!(r#"{{"theme":"light","version":2,"fontSize":{}}}"#, original + 1));
            assert_eq!(from_v1, from_v2);
            assert_eq!(from_v2.font_size, original);
            assert_eq!(from_v2.theme, ThemeChoice::Light);
            assert_eq!(from_v2.language, Language::English);
            let saved = from_v2.to_json();
            assert!(saved.contains(r#""version": 3"#));
            assert_eq!(Appearance::parse(&saved), from_v2);
        }
        for invalid in [r#"{"fontSize":17}"#, r#"{"version":2,"fontSize":12}"#, r#"{"version":2,"fontSize":18}"#, r#"{"fontSize":300}"#] {
            assert_eq!(Appearance::parse(invalid).font_size, FONT_SIZE_DEFAULT);
        }
        assert_eq!(Appearance::parse(r#"{"version":9,"fontSize":15}"#).font_size, 15);
    }

    #[test]
    fn choix_de_langue_et_taille_independants() {
        assert_eq!(Appearance::default().language, Language::English);
        assert_eq!(Appearance::parse(r#"{"language":"xx","theme":"light"}"#).language, Language::English);
        let french = Appearance::parse(r#"{"version":3,"language":"fr","fontSize":17}"#);
        assert_eq!(french.language, Language::French);
        assert_eq!(french.font_size, 17);
        assert_eq!(Appearance::parse(&french.to_json()), french);
        assert_eq!(Appearance::parse(r#"{"language":"fr","fontSize":0}"#).language, Language::French);
    }

    /// Un profil d'avant le réglage, ou une valeur inconnue, garde l'interface Classique.
    #[test]
    fn template_absent_inconnu_ou_choisi() {
        assert_eq!(Appearance::parse(r#"{"version":3,"theme":"dark"}"#).template, Template::Classic);
        let unknown = Appearance::parse(r#"{"version":3,"template":"neon","theme":"dark"}"#);
        assert_eq!((unknown.template, unknown.theme), (Template::Classic, ThemeChoice::Dark));
        let studio = Appearance { template: Template::Studio, ..Appearance::default() };
        assert!(studio.to_json().contains(r#""template": "studio""#));
        assert_eq!(Appearance::parse(&studio.to_json()), studio);
    }

    #[test]
    fn enregistrement_et_relecture() {
        let dir = std::env::temp_dir().join(format!("inser-ui-appearance-{}", std::process::id()));
        let path = dir.join("appearance.json");
        let a = Appearance { font_size: 16, ..Appearance::default() };
        a.save(&path).unwrap();
        let a = Appearance { language: Language::French, ..a };
        a.save(&path).unwrap();
        let tmp = path.with_extension(format!("{}-0.tmp", std::process::id()));
        std::fs::write(&tmp, "pending").unwrap();
        let changed = Appearance { font_size: 12, ..a };
        changed.save(&path).unwrap();
        assert_eq!(std::fs::read_to_string(&tmp).unwrap(), "pending");
        assert_eq!(Appearance::load(&path), changed);
        let blocked = dir.join("not-a-file.json");
        std::fs::create_dir(&blocked).unwrap();
        assert!(Appearance::default().save(&blocked).is_err());
        assert!(blocked.is_dir());
        assert!(!blocked.with_extension(format!("{}-0.tmp", std::process::id())).exists());
        std::fs::write(&path, "{\"fontSize\":").unwrap();
        assert_eq!(Appearance::load(&path), Appearance::default());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn theme(font_size: u8) -> InserTheme {
        let appearance = Appearance { font_size, ..Appearance::default() };
        let resolved = appearance.theme.resolve(false);
        let tokens = Tokens::resolve(resolved, appearance.accent);
        InserTheme {
            appearance,
            system_light: false,
            resolved,
            tokens,
            workbench: Workbench::of(&tokens),
            painted: Cell::new(Surface::Agents),
            path: None,
            save_failed: false,
        }
    }

    /// Les deux fenêtres ont les mêmes couleurs, composants de gpui-kit compris, pour chaque réglage.
    #[gpui_kit::test]
    fn l_ide_prend_les_couleurs_d_agents(cx: &mut gpui_kit::TestAppContext) {
        use crate::TokensExt as _;
        cx.update(|cx| {
            gpui_kit::init(cx);
            init(None, None, cx);
            for template in Template::ALL {
                for theme in [ThemeChoice::Graphite, ThemeChoice::Light, ThemeChoice::Dark] {
                    for accent in [Accent::Amber, Accent::Blue] {
                        set(cx, |a| (a.template, a.theme, a.accent) = (template, theme, accent));
                        let seen = [Surface::Agents, Surface::Editor].map(|surface| {
                            paint_surface(surface, cx);
                            assert_eq!(super::surface(cx), surface);
                            (format!("{:?}{:?}", cx.tokens(), cx.workbench()), Theme::global(cx).colors.background)
                        });
                        assert_eq!(seen[0], seen[1]);
                        let want = Tokens::for_template(template, InserTheme::get(cx).resolved, accent);
                        assert_eq!(format!("{:?}", cx.tokens()), format!("{want:?}"));
                        assert_eq!(Theme::global(cx).colors.primary, h(want.accent));
                    }
                }
            }
        });
    }

    #[test]
    fn sans_dossier_seuls_les_reglages_immediats_peuvent_changer() {
        let mut t = theme(FONT_SIZE_DEFAULT);
        let edit = |a: &mut Appearance| {
            a.language = Language::French;
            a.font_size = FONT_SIZE_MAX;
        };
        assert_eq!(t.edited_appearance(edit), Appearance { font_size: FONT_SIZE_MAX, ..t.appearance });
        assert!(t.language_help().contains("No data folder"));
        inser_core::i18n::with_language(Language::French, || {
            assert!(t.language_help().contains("Dossier de données indisponible"));
        });
        t.path = Some("appearance.json".into());
        t.appearance = t.edited_appearance(edit);
        assert_eq!(t.appearance.language, Language::French);
        assert!(t.language_help().contains("Restart Inser"));
    }

    #[test]
    fn echelle_relative_au_corps() {
        assert_eq!(theme(FONT_SIZE_DEFAULT).text_scale(), 1.0);
        for size in FONT_SIZE_MIN..=FONT_SIZE_MAX {
            assert_eq!(theme(size).text(crate::typography::size::BODY), px(f32::from(size)));
        }
    }

    #[test]
    fn familles_par_nom() {
        assert_eq!(SharedString::from(FONT_SANS).as_ref(), crate::fonts::families().sans);
        assert_eq!(SharedString::from(FONT_MONO).as_ref(), crate::fonts::families().mono);
    }
}
