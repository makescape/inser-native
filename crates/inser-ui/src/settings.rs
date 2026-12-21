//! Réglages de l'éditeur (stores/settings.ts), gardés dans `<data_dir>/settings.json`.
//! Toute valeur lue est revalidée : un réglage inconnu ou invalide reprend sa valeur par défaut.
//! La page vit dans inser-workbench ; l'éditeur et le terminal lisent `SettingsHandle::current(cx)`
//! et observent `SettingsHandle::get(cx)`.

use std::path::{Path, PathBuf};

use gpui_kit::{App, AppContext, Context, Entity, Global};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum IconTheme {
    #[default]
    Material,
    Minimal,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    /// Icônes de l'explorateur, des onglets et de la palette.
    pub icon_theme: IconTheme,
    /// Taille de la police de l'éditeur, en pixels.
    pub editor_font_size: f64,
    /// Hauteur de ligne de l'éditeur, en multiple de la taille de police.
    pub editor_line_height: f64,
    /// Largeur d'une tabulation et d'un niveau d'indentation (2, 4 ou 8).
    pub tab_size: u8,
    /// Vrai : l'indentation insère des espaces ; faux : des tabulations.
    pub insert_spaces: bool,
    pub word_wrap: bool,
    pub line_numbers: bool,
    pub highlight_active_line: bool,
    pub bracket_matching: bool,
    /// Taille de la police du terminal, en pixels.
    pub terminal_font_size: f64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            icon_theme: IconTheme::Material,
            editor_font_size: if cfg!(target_os = "macos") { 12.0 } else { 14.0 },
            // Le réglage n'accepte qu'une décimale. 14 × 1,4 donne 20 px.
            editor_line_height: if cfg!(target_os = "macos") { 1.5 } else { 1.35 },
            tab_size: 2,
            insert_spaces: true,
            word_wrap: false,
            line_numbers: true,
            highlight_active_line: true,
            bracket_matching: true,
            // Terminal d'Orchestrator : 12 px (une valeur déjà enregistrée reste telle quelle).
            terminal_font_size: crate::typography::TERMINAL_FONT_SIZE as f64,
        }
    }
}

/// Réglage numérique : bornes incluses et pas.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NumberSetting {
    EditorFontSize,
    EditorLineHeight,
    TerminalFontSize,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bounds {
    pub min: f64,
    pub max: f64,
    pub step: f64,
}

impl NumberSetting {
    pub fn bounds(self) -> Bounds {
        match self {
            Self::EditorFontSize | Self::TerminalFontSize => Bounds { min: 10.0, max: 24.0, step: 1.0 },
            // Le défaut de Monaco hors macOS (1,35) doit survivre à la relecture.
            Self::EditorLineHeight => Bounds { min: 1.0, max: 2.5, step: 0.05 },
        }
    }

    pub fn get(self, s: &Settings) -> f64 {
        match self {
            Self::EditorFontSize => s.editor_font_size,
            Self::EditorLineHeight => s.editor_line_height,
            Self::TerminalFontSize => s.terminal_font_size,
        }
    }

    fn set(self, s: &mut Settings, v: f64) {
        match self {
            Self::EditorFontSize => s.editor_font_size = v,
            Self::EditorLineHeight => s.editor_line_height = v,
            Self::TerminalFontSize => s.terminal_font_size = v,
        }
    }
}

pub const TAB_SIZES: [u8; 3] = [2, 4, 8];

/// Hauteur de ligne de l'éditeur en pixels entiers.
pub fn line_height_px(s: &Settings) -> f64 {
    (s.editor_font_size * s.editor_line_height).round()
}

/// Ramené au pas : 1.53 → 1.55, 13.4 → 13 (sans erreurs d'arrondi flottant).
fn snap(value: f64, b: Bounds) -> f64 {
    let steps = ((value - b.min) / b.step).round();
    let v = b.min + steps * b.step;
    ((v * 100.0).round() / 100.0).min(b.max)
}

fn number(value: Option<&Value>, key: NumberSetting) -> f64 {
    let b = key.bounds();
    match value.and_then(Value::as_f64) {
        Some(v) if v.is_finite() && v >= b.min && v <= b.max => snap(v, b),
        _ => key.get(&Settings::default()),
    }
}

/// Valide un objet lu (fichier, saisie) : chaque champ absent ou invalide reprend sa
/// valeur par défaut, les champs inconnus sont ignorés.
pub fn parse_settings(input: &Value) -> Settings {
    let d = Settings::default();
    let Some(raw) = input.as_object() else { return d };
    let boolean = |k: &str, fallback: bool| raw.get(k).and_then(Value::as_bool).unwrap_or(fallback);
    let icon_theme = match raw.get("iconTheme").and_then(Value::as_str) {
        Some("minimal") => IconTheme::Minimal,
        Some("material") => IconTheme::Material,
        _ => d.icon_theme,
    };
    let tab_size = raw
        .get("tabSize")
        .and_then(Value::as_u64)
        .and_then(|n| u8::try_from(n).ok())
        .filter(|n| TAB_SIZES.contains(n))
        .unwrap_or(d.tab_size);
    Settings {
        icon_theme,
        editor_font_size: number(raw.get("editorFontSize"), NumberSetting::EditorFontSize),
        editor_line_height: number(raw.get("editorLineHeight"), NumberSetting::EditorLineHeight),
        tab_size,
        insert_spaces: boolean("insertSpaces", d.insert_spaces),
        word_wrap: boolean("wordWrap", d.word_wrap),
        line_numbers: boolean("lineNumbers", d.line_numbers),
        highlight_active_line: boolean("highlightActiveLine", d.highlight_active_line),
        bracket_matching: boolean("bracketMatching", d.bracket_matching),
        terminal_font_size: number(raw.get("terminalFontSize"), NumberSetting::TerminalFontSize),
    }
}

/// Valeur à retenir quand l'utilisateur saisit `value` : bornée et ramenée au pas.
/// `None` (saisie non numérique) : la valeur actuelle reste.
pub fn coerce_number(key: NumberSetting, value: Option<f64>, current: f64) -> f64 {
    match value {
        Some(v) if v.is_finite() => {
            let b = key.bounds();
            snap(v.clamp(b.min, b.max), b)
        }
        _ => current,
    }
}

/// Un nombre dans la langue active : « 1,5 », « 13 » (deux décimales au plus).
pub fn format_number(value: f64) -> String {
    let rounded = (value * 100.0).round() / 100.0;
    let s = if rounded.fract() == 0.0 { format!("{rounded:.0}") } else { format!("{rounded}") };
    if inser_core::i18n::is_fr() { s.replace('.', ",") } else { s }
}

/// Saisie libre (virgule ou point) → nombre.
pub fn parse_number(text: &str) -> Option<f64> {
    let t = text.trim().replace(',', ".");
    if t.is_empty() {
        return None;
    }
    t.parse::<f64>().ok().filter(|n| n.is_finite())
}

/// Les réglages courants et leur fichier. Global de l'application.
pub struct SettingsStore {
    pub settings: Settings,
    path: Option<PathBuf>,
}

pub struct SettingsHandle(pub Entity<SettingsStore>);

impl Global for SettingsHandle {}

impl SettingsHandle {
    /// Le magasin des réglages, chargé de `<data_dir>/settings.json` à la première demande.
    pub fn get(cx: &mut App) -> Entity<SettingsStore> {
        if !cx.has_global::<SettingsHandle>() {
            let path = crate::core::paths().data_dir.map(|d| d.join("settings.json"));
            let store = cx.new(|_| SettingsStore::load(path));
            cx.set_global(SettingsHandle(store));
        }
        cx.global::<SettingsHandle>().0.clone()
    }

    /// Les réglages courants (valeurs par défaut avant toute lecture).
    pub fn current(cx: &App) -> Settings {
        cx.try_global::<SettingsHandle>().map(|h| h.0.read(cx).settings).unwrap_or_default()
    }
}

impl SettingsStore {
    pub fn load(path: Option<PathBuf>) -> Self {
        let settings = path
            .as_deref()
            .and_then(|p| {
                // Pas encore de fichier natif : réglages repris de l'app Tauri (`inser.settings`).
                if p.exists() {
                    std::fs::read_to_string(p).ok()
                } else {
                    crate::core::archived_local_storage(p.parent()?, "inser.settings")
                }
            })
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
            .map(|v| parse_settings(&v))
            .unwrap_or_default();
        Self { settings, path }
    }

    fn persist(&self) {
        let Some(path) = &self.path else { return };
        save(path, &self.settings);
    }

    /// Change les réglages ; la valeur est revalidée, enregistrée si elle change.
    pub fn update(&mut self, edit: impl FnOnce(&mut Settings), cx: &mut Context<Self>) {
        let mut next = self.settings;
        edit(&mut next);
        let next = parse_settings(&serde_json::to_value(next).unwrap_or_default());
        if next == self.settings {
            return;
        }
        self.settings = next;
        self.persist();
        cx.notify();
    }

    pub fn set_number(&mut self, key: NumberSetting, value: f64, cx: &mut Context<Self>) {
        let current = key.get(&self.settings);
        let v = coerce_number(key, Some(value), current);
        self.update(|s| key.set(s, v), cx);
    }

    pub fn reset(&mut self, cx: &mut Context<Self>) {
        self.settings = Settings::default();
        self.persist();
        cx.notify();
    }

    /// Nombre de réglages différents de leur valeur par défaut.
    pub fn modified_count(&self) -> usize {
        let d = serde_json::to_value(Settings::default()).unwrap_or_default();
        let s = serde_json::to_value(self.settings).unwrap_or_default();
        match (d.as_object(), s.as_object()) {
            (Some(d), Some(s)) => d.iter().filter(|(k, v)| s.get(*k) != Some(v)).count(),
            _ => 0,
        }
    }
}

pub fn save(path: &Path, settings: &Settings) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(json) = serde_json::to_string_pretty(settings) {
        let _ = std::fs::write(path, json);
    }
}
