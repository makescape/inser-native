//! Raccourcis selon la plateforme. Le code les écrit comme sous Windows (`ctrl-b`,
//! « Ctrl+Maj+P ») ; sous macOS le modificateur principal est Cmd (`cmd-b`, « ⇧⌘P »), sauf
//! pour les touches de [`KEEPS_CTRL`]. Les liaisons et les libellés passent par la même
//! règle : ce qui est affiché est ce qui est lié.

use gpui_kit::{Action, App, KeyBinding, KeyBindingContextPredicate};
use inser_core::i18n::tr;

/// Touches dont le raccourci garde Ctrl sous macOS, comme dans VS Code : changer d'onglet
/// (Cmd+Tab change d'application), le terminal (Cmd+` change de fenêtre) et sa touche
/// AZERTY, Aller à la ligne et Git (Cmd+G poursuit une recherche), les suggestions
/// (Cmd+Espace ouvre Spotlight).
const KEEPS_CTRL: &[&str] = &["tab", "`", "²", "@", "g", "space", "espace"];

const MACOS: bool = cfg!(target_os = "macos");

/// Les modificateurs d'une frappe (`ctrl-shift-p`) et sa touche. La touche peut être `-`.
fn split_stroke(stroke: &str) -> (Vec<&str>, &str) {
    let mut modifiers = Vec::new();
    let mut rest = stroke;
    while let Some((head, tail)) = rest.split_once('-') {
        if tail.is_empty() || !matches!(head, "ctrl" | "alt" | "shift" | "cmd" | "fn") {
            break;
        }
        modifiers.push(head);
        rest = tail;
    }
    (modifiers, rest)
}

/// `keys` (syntaxe GPUI, accords séparés par une espace) pour la plateforme : sous macOS,
/// `ctrl-` devient `cmd-` hors des touches de [`KEEPS_CTRL`].
pub fn keystrokes_for(keys: &str, macos: bool) -> String {
    if !macos {
        return keys.to_owned();
    }
    keys.split_whitespace()
        .map(|stroke| {
            let (modifiers, key) = split_stroke(stroke);
            if KEEPS_CTRL.contains(&key) {
                return stroke.to_owned();
            }
            let mut out = String::new();
            for modifier in modifiers {
                out.push_str(if modifier == "ctrl" { "cmd" } else { modifier });
                out.push('-');
            }
            out.push_str(key);
            out
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Liaison d'un raccourci écrit comme sous Windows, avec le modificateur de la plateforme.
/// Panique sur une frappe mal écrite, comme `KeyBinding::new` (les raccourcis sont en dur).
pub fn binding<A: Action>(keys: &str, action: A, context: Option<&str>, cx: &App) -> KeyBinding {
    let keys = keystrokes_for(keys, MACOS);
    let predicate = context.map(|context| {
        KeyBindingContextPredicate::parse(context).unwrap_or_else(|e| panic!("contexte {context} : {e}")).into()
    });
    KeyBinding::load(&keys, Box::new(action), predicate, false, None, cx)
        .unwrap_or_else(|e| panic!("raccourci {keys} : {e}"))
}

/// Rang des chiffres d'un clavier AZERTY PC (Windows, « Français – PC » de macOS) : les
/// caractères des touches 1 à 9.
const AZERTY_PC: [&str; 9] = ["&", "é", "\"", "'", "(", "-", "è", "_", "ç"];
/// Le même rang sur un clavier AZERTY Apple (français, belge).
const AZERTY_APPLE: [&str; 9] = ["&", "é", "\"", "'", "(", "§", "è", "!", "ç"];

/// Les caractères des touches 1 à 9 d'une disposition AZERTY, `None` pour une autre
/// disposition. GPUI y rapporte le caractère de la touche et non le chiffre : Ctrl+1 arrive
/// comme Ctrl+&. `layout_id` : `cx.keyboard_layout().id()`, un KLID sous Windows (français,
/// belge, belge (virgule)), `com.apple.keylayout.…` sous macOS.
pub fn azerty_digit_row(layout_id: &str) -> Option<[&'static str; 9]> {
    let id = layout_id.to_ascii_uppercase();
    if matches!(id.as_str(), "0000040C" | "0000080C" | "0001080C") {
        return Some(AZERTY_PC);
    }
    let name = id.strip_prefix("COM.APPLE.KEYLAYOUT.")?;
    if name == "FRENCH-PC" {
        Some(AZERTY_PC)
    } else if name.starts_with("FRENCH") || name.starts_with("BELGIAN") || name == "ABC-AZERTY" {
        Some(AZERTY_APPLE)
    } else {
        None
    }
}

/// Disposition AZERTY (voir [`azerty_digit_row`]).
pub fn is_azerty(layout_id: &str) -> bool {
    azerty_digit_row(layout_id).is_some()
}

/// Libellé d'un raccourci écrit comme sous Windows (« Ctrl+Maj+P », « Ctrl+K W ») pour la
/// plateforme : sous macOS, les symboles des modificateurs dans l'ordre du système (⌃⌥⇧⌘),
/// collés à la touche (« ⇧⌘P », « ⌘K W »).
pub fn label_for(text: &str, macos: bool) -> String {
    if !macos {
        return text.split_inclusive(['+', ' '])
            .map(|part| match part {
                "Maj+" | "Shift+" => tr("Shift+", "Maj+"),
                other => other,
            })
            .collect();
    }
    text.split(' ')
        .map(|stroke| {
            // La touche peut être « + » (« Ctrl++ ») : elle reste après le dernier séparateur.
            let (modifiers, key) = match stroke.strip_suffix("++") {
                Some(head) => (head, "+"),
                None => stroke.rsplit_once('+').unwrap_or(("", stroke)),
            };
            let keeps_ctrl = KEEPS_CTRL.contains(&key.to_lowercase().as_str());
            let has = |names: &[&str]| modifiers.split('+').any(|m| names.contains(&m));
            let ctrl = has(&["Ctrl"]);
            let mut out = String::new();
            if ctrl && keeps_ctrl {
                out.push('⌃');
            }
            if has(&["Alt"]) {
                out.push('⌥');
            }
            if has(&["Maj", "Shift"]) {
                out.push('⇧');
            }
            if ctrl && !keeps_ctrl {
                out.push('⌘');
            }
            out.push_str(key);
            out
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// [`label_for`] pour la plateforme courante.
pub fn label(text: &str) -> String {
    label_for(text, MACOS)
}

/// Remplace dans une phrase un raccourci entre parenthèses, « Fermer (Ctrl+W) », par son
/// libellé de la plateforme. Le texte sans raccourci est rendu tel quel.
pub fn in_text(text: &str) -> String {
    in_text_for(text, MACOS)
}

fn in_text_for(text: &str, macos: bool) -> String {
    let Some(open) = text.rfind('(') else { return text.to_owned() };
    let Some(len) = text[open + 1..].find(')') else { return text.to_owned() };
    let inner = &text[open + 1..open + 1 + len];
    // Le raccourci ouvre la parenthèse ; « (Ctrl+Entrée pour valider) » garde sa suite.
    let mut end = 0;
    for (i, word) in inner.split(' ').enumerate() {
        // Après la première frappe, une touche seule poursuit l'accord (« Ctrl+K W »).
        if !(is_modified(word) || i > 0 && word.chars().count() == 1) {
            break;
        }
        end += word.len() + usize::from(i > 0);
    }
    if end == 0 {
        return text.to_owned();
    }
    format!("{}{}{}", &text[..open + 1], label_for(&inner[..end], macos), &text[open + 1 + end..])
}

/// Une frappe avec modificateur, écrite comme sous Windows : « Ctrl+W », « Alt+PageUp ».
fn is_modified(word: &str) -> bool {
    word.split_once('+').is_some_and(|(first, key)| matches!(first, "Ctrl" | "Alt" | "Maj" | "Shift") && !key.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frappes_inchangees_hors_macos() {
        assert_eq!(keystrokes_for("ctrl-shift-p", false), "ctrl-shift-p");
        assert_eq!(in_text_for("Fermer (Ctrl+W)", false), "Fermer (Ctrl+W)");
    }

    #[test]
    fn modificateurs_dans_la_langue_de_l_interface_hors_macos() {
        use inser_core::i18n::{Language, with_language};
        assert_eq!(label_for("Ctrl+Maj+P", false), "Ctrl+Shift+P");
        assert_eq!(label_for("Maj+Alt+F", false), "Shift+Alt+F");
        assert_eq!(label_for("Ctrl+K Ctrl+Maj++", false), "Ctrl+K Ctrl+Shift++");
        assert_eq!(in_text_for("Find (Ctrl+Maj+F in Maj+F)", false), "Find (Ctrl+Shift+F in Maj+F)");
        with_language(Language::French, || {
            assert_eq!(label_for("Ctrl+Maj+P", false), "Ctrl+Maj+P");
            assert_eq!(label_for("Shift+F12", false), "Maj+F12");
            assert_eq!(in_text_for("Changer de mode (Ctrl+Shift+A)", false), "Changer de mode (Ctrl+Maj+A)");
            assert_eq!(label_for("Ctrl+Shift+P", true), "⇧⌘P");
        });
    }

    #[test]
    fn frappes_sous_macos() {
        assert_eq!(keystrokes_for("ctrl-b", true), "cmd-b");
        assert_eq!(keystrokes_for("ctrl-shift-p", true), "cmd-shift-p");
        assert_eq!(keystrokes_for("ctrl-alt-s", true), "cmd-alt-s");
        assert_eq!(keystrokes_for("ctrl-k w", true), "cmd-k w");
        assert_eq!(keystrokes_for("ctrl-k ctrl-left", true), "cmd-k cmd-left");
        assert_eq!(keystrokes_for("ctrl--", true), "cmd--");
        assert_eq!(keystrokes_for("f1", true), "f1");
        assert_eq!(keystrokes_for("alt-pageup", true), "alt-pageup");
    }

    #[test]
    fn touches_qui_gardent_ctrl_sous_macos() {
        assert_eq!(keystrokes_for("ctrl-tab", true), "ctrl-tab");
        assert_eq!(keystrokes_for("ctrl-shift-tab", true), "ctrl-shift-tab");
        assert_eq!(keystrokes_for("ctrl-`", true), "ctrl-`");
        assert_eq!(keystrokes_for("ctrl-shift-g", true), "ctrl-shift-g");
        assert_eq!(keystrokes_for("ctrl-space", true), "ctrl-space");
        assert_eq!(label_for("Ctrl+Espace", true), "⌃Espace");
        assert_eq!(label_for("Ctrl+Tab", true), "⌃Tab");
        assert_eq!(label_for("Ctrl+Maj+`", true), "⌃⇧`");
        assert_eq!(label_for("Ctrl+G", true), "⌃G");
    }

    #[test]
    fn dispositions_azerty() {
        for id in ["0000040C", "0000080c", "0001080C", "com.apple.keylayout.French-PC"] {
            assert_eq!(azerty_digit_row(id), Some(AZERTY_PC), "{id}");
        }
        for id in [
            "com.apple.keylayout.French",
            "com.apple.keylayout.French-numerical",
            "com.apple.keylayout.Belgian",
            "com.apple.keylayout.ABC-AZERTY",
        ] {
            assert_eq!(azerty_digit_row(id), Some(AZERTY_APPLE), "{id}");
        }
        for id in ["00000409", "com.apple.keylayout.US", "com.apple.keylayout.ABC", "com.apple.keylayout.German"] {
            assert!(!is_azerty(id), "{id}");
        }
    }

    #[test]
    fn libelles_sous_macos() {
        assert_eq!(label_for("Ctrl+B", true), "⌘B");
        assert_eq!(label_for("Ctrl+Maj+P", true), "⇧⌘P");
        assert_eq!(label_for("Ctrl+Alt+S", true), "⌥⌘S");
        assert_eq!(label_for("Ctrl+K W", true), "⌘K W");
        assert_eq!(label_for("Ctrl+K ←", true), "⌘K ←");
        assert_eq!(label_for("Ctrl+,", true), "⌘,");
        assert_eq!(label_for("Ctrl+-", true), "⌘-");
        assert_eq!(label_for("Ctrl++", true), "⌘+");
        assert_eq!(label_for("Ctrl+Entrée", true), "⌘Entrée");
        assert_eq!(label_for("Alt+PageUp", true), "⌥PageUp");
        assert_eq!(label_for("F1", true), "F1");
    }

    #[test]
    fn raccourci_dans_une_phrase() {
        assert_eq!(in_text_for("Fermer main.rs (Ctrl+W)", true), "Fermer main.rs (⌘W)");
        assert_eq!(in_text_for("Fermer le groupe (Ctrl+K W)", true), "Fermer le groupe (⌘K W)");
        assert_eq!(in_text_for("Message (Ctrl+Entrée pour valider)", true), "Message (⌘Entrée pour valider)");
        assert_eq!(in_text_for("Problèmes (Ctrl+Maj+M)", true), "Problèmes (⇧⌘M)");
        assert_eq!(in_text_for("Terminal (Ctrl+`)", true), "Terminal (⌃`)");
        // Une parenthèse qui n'est pas un raccourci reste telle quelle.
        assert_eq!(in_text_for("Paquet local (INSER_HARNESS_PACKAGE)", true), "Paquet local (INSER_HARNESS_PACKAGE)");
        assert_eq!(in_text_for("Sans parenthèse", true), "Sans parenthèse");
    }
}
