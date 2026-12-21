//! Saisie de la palette (Palette.tsx) : le préfixe choisit le mode, comme dans VS Code ;
//! `chemin:ligne:colonne` pour les fichiers, `:ligne[:colonne]` pour aller à la ligne.
//! Plus l'affichage des raccourcis (registry.ts : `formatKeybinding`). Module pur.

use inser_core::i18n::tr;


#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Files,
    Commands,
    Line,
}

pub fn mode_of(text: &str) -> Mode {
    if text.starts_with('>') {
        Mode::Commands
    } else if text.starts_with(':') {
        Mode::Line
    } else {
        Mode::Files
    }
}

/// `chemin:ligne:colonne` → partie recherchée et position éventuelle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileQuery {
    pub search: String,
    pub line: Option<u32>,
    pub col: Option<u32>,
}

fn digits(s: &str) -> Option<u32> {
    (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse().ok()).flatten()
}

pub fn parse_file_query(text: &str) -> FileQuery {
    let trimmed = text.trim().replace('\\', "/");
    let plain = || FileQuery { search: trimmed.clone(), line: None, col: None };
    // `(.*?):(\d+)(?::(\d+))?$`
    let Some((head, last)) = trimmed.rsplit_once(':') else { return plain() };
    let Some(last_n) = digits(last) else { return plain() };
    if let Some((head2, mid)) = head.rsplit_once(':')
        && let Some(line) = digits(mid)
    {
        return FileQuery { search: head2.trim().to_string(), line: (line > 0).then_some(line), col: Some(last_n) };
    }
    FileQuery { search: head.trim().to_string(), line: (last_n > 0).then_some(last_n), col: None }
}

/// `:12`, `: 12, 3`, `:12:3` → (ligne, colonne). `None` : pas de numéro de ligne.
pub fn parse_line_query(text: &str) -> Option<(u32, Option<u32>)> {
    let rest = text.strip_prefix(':')?.trim();
    let (line, col) = match rest.split_once([':', ',']) {
        Some((l, c)) => (l.trim(), Some(c.trim())),
        None => (rest, None),
    };
    let line = digits(line).filter(|l| *l > 0)?;
    let col = match col {
        Some("") => None,
        Some(c) => Some(digits(c)?),
        None => None,
    };
    Some((line, col))
}

/// Une étape d'un raccourci GPUI (`ctrl-shift-p`) affichée : « Ctrl+Maj+P ».
fn format_step(step: &str) -> String {
    let parts: Vec<&str> = step.split('-').collect();
    // `ctrl--` : la touche est le dernier tiret.
    let (mods, key) = if step.ends_with("--") {
        (&parts[..parts.len().saturating_sub(2)], "-")
    } else {
        (&parts[..parts.len() - 1], parts[parts.len() - 1])
    };
    let mut out: Vec<String> = Vec::new();
    for m in mods {
        out.push(
            match *m {
                "ctrl" => "Ctrl",
                "shift" => tr("Shift", "Maj"),
                "alt" => "Alt",
                "cmd" | "super" | "win" => "Win",
                "fn" => "Fn",
                other => other,
            }
            .to_string(),
        );
    }
    let key = match key {
        "left" => "←".to_string(),
        "right" => "→".to_string(),
        "up" => "↑".to_string(),
        "down" => "↓".to_string(),
        "escape" => tr("Esc", "Échap").to_string(),
        "space" => tr("Space", "Espace").to_string(),
        "enter" => tr("Enter", "Entrée").to_string(),
        "tab" => "Tab".to_string(),
        "backspace" => tr("Backspace", "Retour").to_string(),
        "delete" => tr("Delete", "Suppr").to_string(),
        "pageup" => tr("Page Up", "Page préc.").to_string(),
        "pagedown" => tr("Page Down", "Page suiv.").to_string(),
        k if k.len() == 1 => k.to_uppercase(),
        k if k.starts_with('f') && k[1..].bytes().all(|b| b.is_ascii_digit()) => k.to_uppercase(),
        k => {
            let mut c = k.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        }
    };
    out.push(key);
    out.join("+")
}

/// Raccourci GPUI (`ctrl-k w`) tel qu'affiché : « Ctrl+K W ».
pub fn format_keystrokes(binding: &str) -> String {
    binding.split_whitespace().map(format_step).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes() {
        assert_eq!(mode_of(">x"), Mode::Commands);
        assert_eq!(mode_of(":1"), Mode::Line);
        assert_eq!(mode_of("main"), Mode::Files);
    }

    #[test]
    fn requete_de_fichier_avec_position() {
        assert_eq!(parse_file_query(" src\\main.rs:12:3 "), FileQuery { search: "src/main.rs".into(), line: Some(12), col: Some(3) });
        assert_eq!(parse_file_query("main.rs:7"), FileQuery { search: "main.rs".into(), line: Some(7), col: None });
        assert_eq!(parse_file_query("main.rs:"), FileQuery { search: "main.rs:".into(), line: None, col: None });
        assert_eq!(parse_file_query("a:b"), FileQuery { search: "a:b".into(), line: None, col: None });
    }

    #[test]
    fn aller_a_la_ligne() {
        assert_eq!(parse_line_query(":12"), Some((12, None)));
        assert_eq!(parse_line_query(": 12, 3"), Some((12, Some(3))));
        assert_eq!(parse_line_query(":12:3"), Some((12, Some(3))));
        assert_eq!(parse_line_query(":"), None);
        assert_eq!(parse_line_query(":x"), None);
        assert_eq!(parse_line_query(":0"), None);
    }

    #[test]
    fn affichage_des_raccourcis() {
        assert_eq!(format_keystrokes("ctrl-shift-p"), "Ctrl+Shift+P");
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            assert_eq!(format_keystrokes("ctrl-shift-p"), "Ctrl+Maj+P");
            assert_eq!(format_keystrokes("shift-alt-f"), "Maj+Alt+F");
        });
        assert_eq!(format_keystrokes("ctrl-`"), "Ctrl+`");
        assert_eq!(format_keystrokes("ctrl-1"), "Ctrl+1");
        assert_eq!(format_keystrokes("ctrl-\\"), "Ctrl+\\");
        assert_eq!(format_keystrokes("ctrl-k left"), "Ctrl+K ←");
        assert_eq!(format_keystrokes("ctrl-k w"), "Ctrl+K W");
        assert_eq!(format_keystrokes("shift-alt-f"), "Shift+Alt+F");
        assert_eq!(format_keystrokes("f12"), "F12");
        assert_eq!(format_keystrokes("ctrl--"), "Ctrl+-");
    }
}
