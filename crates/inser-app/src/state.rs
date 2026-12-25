//! Logique pure de la coquille (stores/ui.ts, stores/layout.ts, TitleBar.tsx, builtin.ts) :
//! bornes du panneau latéral, titre de la fenêtre, mode gardé, bascule du terminal.

use std::path::Path;

use serde_json::{Value, json};

/// Largeur du panneau latéral, sans la barre d'activités (VS Code : 170 px au moins, 300 par défaut).
pub const SIDEBAR_MIN: f32 = 170.0;
pub const SIDEBAR_MAX: f32 = 520.0;
pub const SIDEBAR_DEFAULT: f32 = 300.0;
/// Hauteur du panneau du bas par défaut et minimale (features/terminal/store.ts : `PANEL_MIN`).
pub const BOTTOM_DEFAULT: f32 = 240.0;

/// `clampSidebar` : arrondie, bornée, la valeur par défaut si elle n'est pas finie.
pub fn clamp_sidebar(width: f32) -> f32 {
    let w = if width.is_finite() { width } else { SIDEBAR_DEFAULT };
    w.clamp(SIDEBAR_MIN, SIDEBAR_MAX).round()
}

/// Le titre distingue les deux fenêtres dans le menu Fenêtre et le Dock. Le nom du workspace ne
/// concerne que l'éditeur.
pub fn window_title(mode: Mode, name: Option<&str>) -> String {
    match (mode, name.map(str::trim).filter(|n| !n.is_empty())) {
        (Mode::Editor, Some(n)) => format!("{n} — Inser"),
        (Mode::Editor, None) => "IDE — Inser".into(),
        (Mode::Agents, _) => "Agents — Inser".into(),
    }
}

/// Le mode d'une fenêtre principale (`inser.mode` de stores/ui.ts).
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

    pub fn other(self) -> Self {
        match self {
            Mode::Agents => Mode::Editor,
            Mode::Editor => Mode::Agents,
        }
    }
}

/// Les fenêtres à rouvrir au prochain lancement : celle de devant, et l'autre si elle l'était aussi.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct OpenWindows {
    pub front: Mode,
    pub both: bool,
}

/// Les fenêtres du lancement. `--agents` : Agents seule, pour un scénario reproductible. Un dossier en
/// argument se voit dans l'éditeur, qui s'ouvre alors toujours.
pub fn startup_windows(kept: OpenWindows, agents_only: bool, folder: bool) -> OpenWindows {
    match (agents_only, folder) {
        (true, both) => OpenWindows { front: Mode::Agents, both },
        (false, true) => OpenWindows { front: Mode::Editor, both: kept.both || kept.front == Mode::Agents },
        (false, false) => kept,
    }
}

/// Fenêtres lues dans `ui.json` ; illisible ou absent : l'éditeur seul. Une version d'avant les deux
/// fenêtres n'écrivait que `mode`.
pub fn parse_windows(json: &str) -> OpenWindows {
    let raw: Value = serde_json::from_str(json).unwrap_or_default();
    let front = match raw.get("mode").and_then(Value::as_str) {
        Some("agents") => Mode::Agents,
        _ => Mode::Editor,
    };
    let both = raw.get("windows").and_then(Value::as_array).is_some_and(|w| w.iter().any(|m| m == front.other().as_str()));
    OpenWindows { front, both }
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
pub fn load_windows(path: Option<&Path>) -> OpenWindows {
    let alone = |front| OpenWindows { front, both: false };
    let Some(path) = path else { return alone(Mode::Editor) };
    if let Ok(s) = std::fs::read_to_string(path) {
        return parse_windows(&s);
    }
    alone(
        path.parent()
            .and_then(|dir| std::fs::read_to_string(dir.join("tauri-local-storage.json")).ok())
            .and_then(|s| parse_archived_mode(&s))
            .unwrap_or(Mode::Editor),
    )
}

/// Enregistre les fenêtres ; un échec n'empêche rien (Inser repart de l'éditeur).
pub fn save_windows(path: Option<&Path>, open: OpenWindows) {
    let Some(path) = path else { return };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let mut windows = vec![open.front.as_str()];
    windows.extend(open.both.then(|| open.front.other().as_str()));
    let _ = std::fs::write(path, json!({ "mode": open.front.as_str(), "windows": windows }).to_string());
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
        for name in [None, Some(""), Some("  ")] {
            assert_eq!(window_title(Mode::Editor, name), "IDE — Inser");
            assert_eq!(window_title(Mode::Agents, name), "Agents — Inser");
        }
        let project = Some("  Réglages  ");
        assert_eq!(window_title(Mode::Editor, project), "Réglages — Inser");
        assert_eq!(window_title(Mode::Agents, project), "Agents — Inser");
    }

    #[test]
    fn fenetres_gardees() {
        let open = |front, both| OpenWindows { front, both };
        // Écrit par une version d'une seule fenêtre.
        assert_eq!(parse_windows(r#"{"mode":"agents"}"#), open(Mode::Agents, false));
        assert_eq!(parse_windows(r#"{"mode":"editor"}"#), open(Mode::Editor, false));
        assert_eq!(parse_windows(r#"{"mode":"autre","windows":3}"#), open(Mode::Editor, false));
        assert_eq!(parse_windows("{"), open(Mode::Editor, false));
        let dir = std::env::temp_dir().join(format!("inser-ui-state-{}", std::process::id()));
        let path = dir.join("ui.json");
        for front in [Mode::Agents, Mode::Editor] {
            for both in [false, true] {
                save_windows(Some(&path), open(front, both));
                assert_eq!(load_windows(Some(&path)), open(front, both));
            }
        }
        let _ = std::fs::remove_dir_all(dir);
        assert_eq!(load_windows(None), open(Mode::Editor, false));
    }

    #[test]
    fn fenetres_du_lancement() {
        let open = |front, both| OpenWindows { front, both };
        let agents = open(Mode::Agents, false);
        assert_eq!(startup_windows(agents, false, false), agents);
        assert_eq!(startup_windows(open(Mode::Editor, true), true, false), agents);
        // Un dossier ne s'ouvre jamais dans une fenêtre absente.
        assert_eq!(startup_windows(agents, false, true), open(Mode::Editor, true));
        assert_eq!(startup_windows(open(Mode::Editor, false), false, true), open(Mode::Editor, false));
        assert_eq!(startup_windows(agents, true, true), open(Mode::Agents, true));
    }

    #[test]
    fn mode_repris_de_l_app_tauri() {
        assert_eq!(parse_archived_mode(r#"{"inser.mode":"agents"}"#), Some(Mode::Agents));
        assert_eq!(parse_archived_mode(r#"{"inser.settings":"{}"}"#), None);
        let dir = std::env::temp_dir().join(format!("inser-ui-archive-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("tauri-local-storage.json"), r#"{"inser.mode":"agents"}"#).unwrap();
        let path = dir.join("ui.json");
        assert_eq!(load_windows(Some(&path)).front, Mode::Agents);
        save_windows(Some(&path), OpenWindows { front: Mode::Editor, both: false });
        assert_eq!(load_windows(Some(&path)).front, Mode::Editor);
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
