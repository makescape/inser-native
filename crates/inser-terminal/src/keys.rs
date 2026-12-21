//! Touches du clavier → séquences envoyées au shell (comme xterm.js). Logique pure.
//!
//! Le texte ordinaire arrive par la saisie de texte de la fenêtre (IME compris) ; ici
//! seulement les touches spéciales et les combinaisons Ctrl / Alt.

/// Modificateurs d'une touche.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

impl Mods {
    /// Paramètre xterm des touches modifiées : 1 + Maj + 2·Alt + 4·Ctrl.
    fn param(self) -> u8 {
        1 + self.shift as u8 + 2 * self.alt as u8 + 4 * self.ctrl as u8
    }

    fn any(self) -> bool {
        self.ctrl || self.alt || self.shift
    }
}

/// Séquence d'une touche, ou `None` si elle n'en produit pas (texte ordinaire, modificateur seul).
///
/// `key` est le nom GPUI de la touche (`enter`, `up`, `a`…), `key_char` le caractère qu'elle
/// taperait, `app_cursor` le mode « curseur application » (DECCKM) demandé par le programme.
pub fn to_esc(key: &str, key_char: Option<&str>, mods: Mods, app_cursor: bool) -> Option<String> {
    let csi_mod = |final_: char| {
        if mods.any() {
            format!("\x1b[1;{}{final_}", mods.param())
        } else if app_cursor {
            format!("\x1bO{final_}")
        } else {
            format!("\x1b[{final_}")
        }
    };
    let tilde = |code: u8| {
        if mods.any() { format!("\x1b[{code};{}~", mods.param()) } else { format!("\x1b[{code}~") }
    };
    let alt = |s: &str| if mods.alt { format!("\x1b{s}") } else { s.to_string() };
    let seq = match key {
        "enter" => alt("\r"),
        "backspace" if mods.ctrl => alt("\x08"),
        "backspace" => alt("\x7f"),
        "tab" if mods.shift => "\x1b[Z".into(),
        "tab" => alt("\t"),
        "escape" => alt("\x1b"),
        "up" => csi_mod('A'),
        "down" => csi_mod('B'),
        "right" => csi_mod('C'),
        "left" => csi_mod('D'),
        "home" => csi_mod('H'),
        "end" => csi_mod('F'),
        "insert" => tilde(2),
        "delete" => tilde(3),
        "pageup" => tilde(5),
        "pagedown" => tilde(6),
        "f1" | "f2" | "f3" | "f4" => {
            let c = (b'P' + key[1..].parse::<u8>().ok()? - 1) as char;
            if mods.any() { format!("\x1b[1;{}{c}", mods.param()) } else { format!("\x1bO{c}") }
        }
        "f5" => tilde(15),
        "f6" => tilde(17),
        "f7" => tilde(18),
        "f8" => tilde(19),
        "f9" => tilde(20),
        "f10" => tilde(21),
        "f11" => tilde(23),
        "f12" => tilde(24),
        _ => return char_combo(key, key_char, mods),
    };
    Some(seq)
}

/// Ctrl+lettre (caractère de contrôle), Alt+caractère (préfixe Échap).
fn char_combo(key: &str, key_char: Option<&str>, mods: Mods) -> Option<String> {
    // AltGr (Ctrl+Alt sous Windows) qui produit un caractère : c'est du texte.
    if mods.ctrl && mods.alt
        && let Some(c) = key_char.filter(|c| !c.is_empty() && !c.chars().all(|c| c.is_ascii_alphabetic())) {
            return Some(c.to_string());
        }
    if mods.ctrl {
        let control = match key {
            "space" | "@" | "2" => Some(0u8),
            "[" | "3" => Some(0x1b),
            "\\" | "4" => Some(0x1c),
            "]" | "5" => Some(0x1d),
            "^" | "6" => Some(0x1e),
            "_" | "-" | "/" | "7" => Some(0x1f),
            "8" => Some(0x7f),
            k if k.len() == 1 && k.as_bytes()[0].is_ascii_alphabetic() => Some(k.as_bytes()[0].to_ascii_lowercase() & 0x1f),
            _ => None,
        }?;
        let c = (control as char).to_string();
        return Some(if mods.alt { format!("\x1b{c}") } else { c });
    }
    if mods.alt {
        let text = match key {
            "space" => " ".to_string(),
            _ => key_char.map(str::to_string).filter(|s| !s.is_empty()).or_else(|| {
                (key.chars().count() == 1).then(|| if mods.shift { key.to_uppercase() } else { key.to_string() })
            })?,
        };
        return Some(format!("\x1b{text}"));
    }
    None
}

/// Texte collé : fins de ligne en `\r` (comme xterm.js), encadré si le programme le demande.
pub fn paste_text(text: &str, bracketed: bool) -> String {
    let normalized = text.replace("\r\n", "\r").replace('\n', "\r");
    if bracketed {
        // Un collage ne doit pas pouvoir refermer lui-même l'encadrement.
        let clean = normalized.replace("\x1b[201~", "");
        format!("\x1b[200~{clean}\x1b[201~")
    } else {
        normalized
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: Mods = Mods { ctrl: false, alt: false, shift: false };
    const CTRL: Mods = Mods { ctrl: true, alt: false, shift: false };
    const ALT: Mods = Mods { ctrl: false, alt: true, shift: false };
    const SHIFT: Mods = Mods { ctrl: false, alt: false, shift: true };

    fn esc(key: &str, mods: Mods) -> Option<String> {
        to_esc(key, None, mods, false)
    }

    #[test]
    fn touches_de_base() {
        assert_eq!(esc("enter", NONE).as_deref(), Some("\r"));
        assert_eq!(esc("backspace", NONE).as_deref(), Some("\x7f"));
        assert_eq!(esc("backspace", CTRL).as_deref(), Some("\x08"));
        assert_eq!(esc("tab", NONE).as_deref(), Some("\t"));
        assert_eq!(esc("tab", SHIFT).as_deref(), Some("\x1b[Z"));
        assert_eq!(esc("escape", NONE).as_deref(), Some("\x1b"));
        assert_eq!(esc("delete", NONE).as_deref(), Some("\x1b[3~"));
        assert_eq!(esc("pageup", NONE).as_deref(), Some("\x1b[5~"));
        assert_eq!(esc("f1", NONE).as_deref(), Some("\x1bOP"));
        assert_eq!(esc("f4", NONE).as_deref(), Some("\x1bOS"));
        assert_eq!(esc("f5", NONE).as_deref(), Some("\x1b[15~"));
        assert_eq!(esc("f12", NONE).as_deref(), Some("\x1b[24~"));
    }

    #[test]
    fn fleches_normales_application_et_modifiees() {
        assert_eq!(esc("up", NONE).as_deref(), Some("\x1b[A"));
        assert_eq!(to_esc("up", None, NONE, true).as_deref(), Some("\x1bOA"));
        assert_eq!(esc("left", CTRL).as_deref(), Some("\x1b[1;5D"));
        assert_eq!(to_esc("right", None, SHIFT, true).as_deref(), Some("\x1b[1;2C"));
        assert_eq!(esc("home", NONE).as_deref(), Some("\x1b[H"));
        assert_eq!(esc("delete", CTRL).as_deref(), Some("\x1b[3;5~"));
    }

    #[test]
    fn ctrl_et_alt() {
        assert_eq!(esc("c", CTRL).as_deref(), Some("\x03"));
        assert_eq!(esc("a", CTRL).as_deref(), Some("\x01"));
        assert_eq!(esc("z", CTRL).as_deref(), Some("\x1a"));
        assert_eq!(esc("space", CTRL).as_deref(), Some("\0"));
        assert_eq!(esc("[", CTRL).as_deref(), Some("\x1b"));
        assert_eq!(esc("\\", CTRL).as_deref(), Some("\x1c"));
        assert_eq!(to_esc("b", Some("b"), ALT, false).as_deref(), Some("\x1bb"));
        assert_eq!(esc("enter", ALT).as_deref(), Some("\x1b\r"));
    }

    #[test]
    fn texte_ordinaire_et_altgr() {
        assert_eq!(to_esc("a", Some("a"), NONE, false), None);
        assert_eq!(to_esc("shift", None, SHIFT, false), None);
        // AltGr+2 sur un clavier français : « ~ ».
        let altgr = Mods { ctrl: true, alt: true, shift: false };
        assert_eq!(to_esc("2", Some("~"), altgr, false).as_deref(), Some("~"));
    }

    #[test]
    fn collage() {
        assert_eq!(paste_text("a\nb\r\nc", false), "a\rb\rc");
        assert_eq!(paste_text("ls", true), "\x1b[200~ls\x1b[201~");
        assert_eq!(paste_text("x\x1b[201~y", true), "\x1b[200~xy\x1b[201~");
    }
}
