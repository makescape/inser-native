//! Accords en séquence (« Ctrl+K W ») comme dans le registre d'origine (registry.ts) :
//! - Ctrl resté enfoncé après la première étape est toléré si aucune liaison ne l'exige
//!   (« Ctrl+K puis Ctrl+← » marche) : chaque accord reçoit son double « Ctrl tenu » ;
//! - dans un champ de saisie (hors éditeur de code), aucun accord ne démarre : Ctrl+K y
//!   garde son sens. Les accords y sont neutralisés (`NoAction`).
//!
//! Les accords sont déclarés par d'autres crates (éditeur, coquille) : ces liaisons dérivées
//! sont ajoutées une fois toutes les `init` passées. Le délai d'attente de la deuxième
//! étape reste celui de GPUI (1 s, constante non réglable ; 1,5 s dans l'original).

use std::collections::HashSet;
use std::rc::Rc;

use gpui_kit::{App, KeyBinding, KeyBindingContextPredicate, Keystroke, NoAction};

/// Champ de saisie qui n'est pas l'éditeur de code (`Input mode=editor`).
const TEXT_FIELD: &str = "Input && mode != editor";

/// `ctrl-shift-k` : une étape au format des liaisons GPUI.
pub fn keystroke_source(ks: &Keystroke) -> String {
    let m = &ks.modifiers;
    let mut s = String::new();
    if m.control {
        s.push_str("ctrl-");
    }
    if m.shift {
        s.push_str("shift-");
    }
    if m.alt {
        s.push_str("alt-");
    }
    if m.platform {
        s.push_str("cmd-");
    }
    if m.function {
        s.push_str("fn-");
    }
    s.push_str(&ks.key);
    s
}

/// Le double « Ctrl tenu » d'une séquence : Ctrl ajouté aux étapes suivantes qui ne l'ont
/// pas, si la première l'a. `None` si rien ne change.
pub fn held_ctrl_variant(steps: &[String]) -> Option<Vec<String>> {
    if steps.len() < 2 || !steps[0].starts_with("ctrl-") {
        return None;
    }
    let mut changed = false;
    let out = steps
        .iter()
        .enumerate()
        .map(|(i, s)| {
            if i > 0 && !s.split('-').rev().skip(1).any(|m| m == "ctrl") {
                changed = true;
                format!("ctrl-{s}")
            } else {
                s.clone()
            }
        })
        .collect();
    changed.then_some(out)
}

pub(crate) fn init(cx: &mut App) {
    // Après les `init` de toutes les crates (même effet que la fin du démarrage).
    cx.defer(install);
}

/// Une liaison en séquence : ses étapes, son action, son contexte.
type Sequence = (Vec<String>, Box<dyn gpui_kit::Action>, Option<Rc<KeyBindingContextPredicate>>);

fn install(cx: &mut App) {
    let keymap = cx.key_bindings();
    let mut sequences: Vec<Sequence> = Vec::new();
    let mut existing: HashSet<String> = HashSet::new();
    for binding in keymap.borrow().bindings() {
        let steps: Vec<String> = binding.keystrokes().iter().map(|k| keystroke_source(k.inner())).collect();
        existing.insert(steps.join(" "));
        if steps.len() > 1 && !gpui_kit::is_no_action(binding.action()) {
            sequences.push((steps, binding.action().boxed_clone(), binding.predicate()));
        }
    }
    let field = KeyBindingContextPredicate::parse(TEXT_FIELD).ok().map(Rc::new);
    let mut added: Vec<KeyBinding> = Vec::new();
    let mut neutralized: HashSet<String> = HashSet::new();
    for (steps, action, predicate) in sequences {
        let mut all = vec![steps.clone()];
        if let Some(variant) = held_ctrl_variant(&steps) {
            let text = variant.join(" ");
            if existing.insert(text.clone())
                && let Ok(b) = KeyBinding::load(&text, action.boxed_clone(), predicate.clone(), false, None, cx)
            {
                added.push(b);
            }
            all.push(variant);
        }
        for s in all {
            let text = s.join(" ");
            if neutralized.insert(text.clone())
                && let Ok(b) = KeyBinding::load(&text, Box::new(NoAction), field.clone(), false, None, cx)
            {
                added.push(b);
            }
        }
    }
    cx.bind_keys(added);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Vec<String> {
        s.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn ctrl_tenu_apres_la_premiere_etape() {
        assert_eq!(held_ctrl_variant(&v("ctrl-k left")), Some(v("ctrl-k ctrl-left")));
        assert_eq!(held_ctrl_variant(&v("ctrl-k shift-w")), Some(v("ctrl-k ctrl-shift-w")));
        assert_eq!(held_ctrl_variant(&v("ctrl-k ctrl-w")), None);
        assert_eq!(held_ctrl_variant(&v("alt-k w")), None);
        assert_eq!(held_ctrl_variant(&v("ctrl-k")), None);
    }
}
