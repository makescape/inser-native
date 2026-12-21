//! Logique pure de la coquille (stores/ui.ts, stores/layout.ts, TitleBar.tsx, builtin.ts) :
//! bornes du panneau latéral, titre de la fenêtre, mode gardé, bascule du terminal.

use std::path::Path;

use serde_json::{Value, json};

/// Largeur du panneau latéral (stores/layout.ts).
pub const SIDEBAR_MIN: f32 = 160.0;
pub const SIDEBAR_MAX: f32 = 520.0;
pub const SIDEBAR_DEFAULT: f32 = 240.0;
/// Hauteur du panneau du bas par défaut et minimale (features/terminal/store.ts : `PANEL_MIN`).
pub const BOTTOM_DEFAULT: f32 = 240.0;

/// `clampSidebar` : arrondie, bornée, la valeur par défaut si elle n'est pas finie.
pub fn clamp_sidebar(width: f32) -> f32 {
    let w = if width.is_finite() { width } else { SIDEBAR_DEFAULT };
    w.clamp(SIDEBAR_MIN, SIDEBAR_MAX).round()
}

/// Le workspace de l'éditeur reste chargé en mode Agents. Son nom ne concerne que l'éditeur.
pub fn window_title(mode: Mode, name: Option<&str>) -> String {
    match (mode, name.map(str::trim).filter(|n| !n.is_empty())) {
        (Mode::Editor, Some(n)) => format!("{n} — Inser"),
        _ => "Inser".into(),
    }
}

/// Le mode affiché, gardé d'un lancement à l'autre (`inser.mode` de stores/ui.ts).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Agents,
    Editor,
}

impl Mode {
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Agents => "agents",
            Mode::Editor => "editor",
        }
    }
}

/// Mode lu dans `ui.json` ; illisible ou absent : l'éditeur.
pub fn parse_mode(json: &str) -> Mode {
    let raw: Value = serde_json::from_str(json).unwrap_or_default();
    match raw.get("mode").and_then(Value::as_str) {
        Some("agents") => Mode::Agents,
        _ => Mode::Editor,
    }
}

/// Mode lu dans l'archive de la reprise Tauri (`tauri-local-storage.json`, clé `inser.mode`).
pub fn parse_archived_mode(json: &str) -> Option<Mode> {
    let raw: Value = serde_json::from_str(json).ok()?;
    match raw.get("inser.mode").and_then(Value::as_str)? {
        "agents" => Some(Mode::Agents),
        "editor" => Some(Mode::Editor),
        _ => None,
    }
}

/// `ui.json` ; s'il n'existe pas encore, le mode repris de l'app Tauri (archive voisine).
pub fn load_mode(path: Option<&Path>) -> Mode {
    let Some(path) = path else { return Mode::Editor };
    if let Ok(s) = std::fs::read_to_string(path) {
        return parse_mode(&s);
    }
    path.parent()
        .and_then(|dir| std::fs::read_to_string(dir.join("tauri-local-storage.json")).ok())
        .and_then(|s| parse_archived_mode(&s))
        .unwrap_or(Mode::Editor)
}

/// Enregistre le mode ; un échec n'empêche rien (le mode repart de l'éditeur).
pub fn save_mode(path: Option<&Path>, mode: Mode) {
    let Some(path) = path else { return };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(path, json!({ "mode": mode.as_str() }).to_string());
}

/// Ce que fait Ctrl+` (`terminal.toggle`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TerminalStep {
    /// Afficher le terminal (en créer un au besoin) et le focaliser.
    Show,
    /// Visible mais sans le focus : y aller.
    Focus,
    /// Focalisé : masquer le panneau, le clavier revient à l'éditeur.
    Hide,
}

pub fn terminal_step(open: bool, on_terminal: bool, focused: bool) -> TerminalStep {
    if !open || !on_terminal {
        TerminalStep::Show
    } else if focused {
        TerminalStep::Hide
    } else {
        TerminalStep::Focus
    }
}

/// Ce que fait Ctrl+J (`view.togglePanel`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PanelStep {
    Hide,
    ShowTerminal,
    Open,
}

pub fn panel_step(open: bool, on_terminal: bool) -> PanelStep {
    if open {
        PanelStep::Hide
    } else if on_terminal {
        PanelStep::ShowTerminal
    } else {
        PanelStep::Open
    }
}

/// Durée du pliage des panneaux (`--fold-duration`).
pub const FOLD_MS: f32 = 300.0;

/// `cubic-bezier(x1, y1, x2, y2)` en `x` (de 0 à 1), comme les transitions CSS.
pub fn cubic_bezier(x1: f32, y1: f32, x2: f32, y2: f32, x: f32) -> f32 {
    if x <= 0.0 {
        return 0.0;
    }
    if x >= 1.0 {
        return 1.0;
    }
    let curve = |a: f32, b: f32, t: f32| {
        let u = 1.0 - t;
        3.0 * u * u * t * a + 3.0 * u * t * t * b + t * t * t
    };
    // `x(t)` est croissante : dichotomie sur t.
    let (mut lo, mut hi) = (0.0f32, 1.0f32);
    for _ in 0..30 {
        let mid = (lo + hi) / 2.0;
        if curve(x1, x2, mid) < x { lo = mid } else { hi = mid }
    }
    curve(y1, y2, (lo + hi) / 2.0)
}

/// `--fold-ease` : `cubic-bezier(0.4, 0, 0.2, 1)`.
pub fn fold_ease(x: f32) -> f32 {
    cubic_bezier(0.4, 0.0, 0.2, 1.0, x)
}

/// Pliage d'un panneau (`.fold` de theme.css) : 0 replié, 1 ouvert, en 300 ms.
#[derive(Clone, Copy, Debug)]
pub struct Fold {
    open: bool,
    from: f32,
    start: Option<std::time::Instant>,
}

impl Fold {
    /// Sans animation, dans l'état donné.
    pub fn new(open: bool) -> Self {
        Self { open, from: if open { 1.0 } else { 0.0 }, start: None }
    }

    fn value_at(&self, now: std::time::Instant) -> (f32, bool) {
        let target = if self.open { 1.0 } else { 0.0 };
        let Some(start) = self.start else { return (target, false) };
        let x = now.duration_since(start).as_secs_f32() * 1000.0 / FOLD_MS;
        if x >= 1.0 {
            return (target, false);
        }
        (self.from + (target - self.from) * fold_ease(x), true)
    }

    /// Suit l'état voulu ; rend l'avancement (0 à 1) et s'il faut encore une image.
    pub fn sync(&mut self, open: bool) -> (f32, bool) {
        let now = std::time::Instant::now();
        if open != self.open {
            self.from = self.value_at(now).0;
            self.open = open;
            self.start = Some(now);
        }
        let (value, running) = self.value_at(now);
        if !running {
            self.start = None;
        }
        (value, running)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn courbe_du_pliage() {
        assert_eq!(fold_ease(0.0), 0.0);
        assert_eq!(fold_ease(1.0), 1.0);
        // Rapide au départ, lente à l'arrivée (ease-out marqué).
        let mid = fold_ease(0.5);
        assert!(mid > 0.7 && mid < 0.85, "{mid}");
        assert!((cubic_bezier(0.0, 0.0, 1.0, 1.0, 0.3) - 0.3).abs() < 1e-3);
    }

    #[test]
    fn pliage_part_de_sa_valeur_courante() {
        let mut f = Fold::new(true);
        assert_eq!(f.sync(true), (1.0, false));
        let (v, running) = f.sync(false);
        assert!(running && v > 0.9);
        assert_eq!(Fold::new(false).sync(false), (0.0, false));
    }

    #[test]
    fn largeur_bornee_et_arrondie() {
        assert_eq!(clamp_sidebar(100.0), SIDEBAR_MIN);
        assert_eq!(clamp_sidebar(900.0), SIDEBAR_MAX);
        assert_eq!(clamp_sidebar(300.4), 300.0);
        assert_eq!(clamp_sidebar(f32::NAN), SIDEBAR_DEFAULT);
    }

    #[test]
    fn titre_de_la_fenetre() {
        for mode in [Mode::Agents, Mode::Editor] {
            for name in [None, Some(""), Some("  ")] {
                assert_eq!(window_title(mode, name), "Inser");
            }
        }
        let project = Some("  Réglages  ");
        assert_eq!(window_title(Mode::Editor, project), "Réglages — Inser");
        assert_eq!(window_title(Mode::Agents, project), "Inser");
    }

    #[test]
    fn mode_garde() {
        assert_eq!(parse_mode(r#"{"mode":"agents"}"#), Mode::Agents);
        assert_eq!(parse_mode(r#"{"mode":"editor"}"#), Mode::Editor);
        assert_eq!(parse_mode(r#"{"mode":"autre"}"#), Mode::Editor);
        assert_eq!(parse_mode("{"), Mode::Editor);
        let dir = std::env::temp_dir().join(format!("inser-ui-state-{}", std::process::id()));
        let path = dir.join("ui.json");
        save_mode(Some(&path), Mode::Agents);
        assert_eq!(load_mode(Some(&path)), Mode::Agents);
        save_mode(Some(&path), Mode::Editor);
        assert_eq!(load_mode(Some(&path)), Mode::Editor);
        let _ = std::fs::remove_dir_all(dir);
        assert_eq!(load_mode(None), Mode::Editor);
    }

    #[test]
    fn mode_repris_de_l_app_tauri() {
        assert_eq!(parse_archived_mode(r#"{"inser.mode":"agents"}"#), Some(Mode::Agents));
        assert_eq!(parse_archived_mode(r#"{"inser.settings":"{}"}"#), None);
        let dir = std::env::temp_dir().join(format!("inser-ui-archive-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("tauri-local-storage.json"), r#"{"inser.mode":"agents"}"#).unwrap();
        assert_eq!(load_mode(Some(&dir.join("ui.json"))), Mode::Agents);
        save_mode(Some(&dir.join("ui.json")), Mode::Editor);
        assert_eq!(load_mode(Some(&dir.join("ui.json"))), Mode::Editor);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn bascule_du_terminal_a_trois_etats() {
        assert_eq!(terminal_step(false, true, false), TerminalStep::Show);
        assert_eq!(terminal_step(true, false, false), TerminalStep::Show);
        assert_eq!(terminal_step(true, true, false), TerminalStep::Focus);
        assert_eq!(terminal_step(true, true, true), TerminalStep::Hide);
    }

    #[test]
    fn bascule_du_panneau() {
        assert_eq!(panel_step(true, true), PanelStep::Hide);
        assert_eq!(panel_step(false, true), PanelStep::ShowTerminal);
        assert_eq!(panel_step(false, false), PanelStep::Open);
    }
}
