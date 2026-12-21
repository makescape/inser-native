//! Raccourcis globaux, repris de `inser/src/commands/builtin.ts`.
//!
//! Ordre : pour une même action, la dernière liaison est la plus forte et c'est elle que la
//! palette affiche ; les variantes (F1, touches AZERTY) sont donc posées avant la principale.
//!
//! Plateforme : les raccourcis sont écrits comme sous Windows ; `inser_ui::keys::binding`
//! pose Cmd à la place de Ctrl sous macOS (sauf Ctrl+Tab, Ctrl+`, Ctrl+G).
//!
//! Contexte : la racine de la coquille porte `EditorMode` en mode Editor. Les commandes
//! `when: editorMode` de l'original (Ctrl+1…4, accords « Ctrl+K … ») n'existent que là : en
//! mode Agents elles n'agissent pas et ne retardent pas Ctrl+K (palette des agents).

use gpui_kit::{App, KeyBinding};
use inser_ui::actions::*;
use inser_ui::keys::binding;

/// Contexte clavier de la racine en mode Editor.
pub const EDITOR_MODE: &str = "EditorMode";

/// Les caractères des touches 1 à 9 si la disposition est AZERTY (Windows ou macOS).
fn azerty_digits(cx: &App) -> Option<[&'static str; 9]> {
    inser_ui::keys::azerty_digit_row(cx.keyboard_layout().id())
}

pub fn init(cx: &mut App) {
    let editor = Some(EDITOR_MODE);
    // Les fenêtres détachées et les dialogues gardent leur propre clavier.
    let history = Some("Shell && !AgentsOverlay && !AgentsPalette && !InserMenu && !InserPalette && !Terminal");
    let mut keys = vec![
        binding("ctrl-b", ToggleSidebar, None, cx),
        binding("ctrl-shift-i", AddToMessage, Some("Input"), cx),
        binding("ctrl-shift-i", AddToMessage, Some("Terminal"), cx),
        binding("ctrl-j", ToggleBottomPanel, None, cx),
        // La touche sous Échap : « ` » en QWERTY, « ² » en AZERTY (code `Backquote`).
        binding("ctrl-²", ToggleTerminal, None, cx),
        // Clavier Apple AZERTY : la touche sous Échap donne « @ ».
        binding("ctrl-@", ToggleTerminal, None, cx),
        binding("ctrl-`", ToggleTerminal, None, cx),
        binding("ctrl-shift-`", NewTerminal, None, cx),
        binding("f1", CommandPalette, None, cx),
        binding("ctrl-shift-p", CommandPalette, None, cx),
        binding("ctrl-p", QuickOpen, None, cx),
        binding("ctrl-shift-f", FindInFiles, None, cx),
        binding("ctrl-shift-e", ShowExplorer, None, cx),
        binding("ctrl-shift-g", ShowGit, None, cx),
        binding("ctrl-shift-m", ShowProblems, None, cx),
        binding("ctrl-o", OpenFolder, None, cx),
        binding("ctrl-,", OpenSettings, None, cx),
        binding("ctrl-shift-a", ToggleMode, None, cx),
        binding("ctrl-alt-left", NavigateBack, history, cx),
        binding("ctrl-alt-right", NavigateForward, history, cx),
        binding("ctrl-g", GoToLine, None, cx),
        binding("ctrl-s", Save, None, cx),
        binding("ctrl-alt-s", SaveAll, None, cx),
        binding("ctrl-w", CloseTab, None, cx),
        // La touche « < » des claviers ISO (en AZERTY, « \ » passe par AltGr).
        binding("ctrl-<", SplitRight, None, cx),
        binding("ctrl-\\", SplitRight, None, cx),
        binding("ctrl-tab", NextTab, None, cx),
        binding("ctrl-shift-tab", PreviousTab, None, cx),
    ];
    // Ctrl+K W : la lettre W, ou la touche physique W (« Z » en AZERTY).
    if azerty_digits(cx).is_some() {
        keys.push(binding("ctrl-k z", CloseGroup, editor, cx));
    }
    keys.push(binding("ctrl-k w", CloseGroup, editor, cx));
    cx.bind_keys(keys);
}

/// Actions de l'éditeur réservées au mode Editor (`when: editorMode`).
const EDITOR_ONLY: &[&str] = &[
    "inser_editor::FocusGroup1",
    "inser_editor::FocusGroup2",
    "inser_editor::FocusGroup3",
    "inser_editor::FocusGroup4",
    "inser_editor::MoveTabLeft",
    "inser_editor::MoveTabRight",
    "inser_editor::MoveTabUp",
    "inser_editor::MoveTabDown",
    "inser_editor::OpenPreviewToSide",
];

/// Après l'`init` des fonctionnalités : les raccourcis de l'éditeur posés sans contexte
/// passent sous `EditorMode`, et Ctrl+1…4 gagnent leurs touches AZERTY (code `Digit1`…).
pub fn finish(cx: &mut App) {
    use inser_editor::actions::{FocusGroup1, FocusGroup2, FocusGroup3, FocusGroup4};
    let os = cx.platform_info().os;
    let keymap = cx.key_bindings();
    let editor_only: Vec<(String, Box<dyn gpui_kit::Action>)> = {
        let mut keymap = keymap.borrow_mut();
        let all: Vec<KeyBinding> = keymap.bindings().cloned().collect();
        let (editor_only, kept): (Vec<_>, Vec<_>) =
            all.into_iter().partition(|b| b.predicate().is_none() && EDITOR_ONLY.contains(&b.action().name()));
        if editor_only.is_empty() {
            return;
        }
        keymap.clear();
        keymap.add_bindings(kept);
        editor_only
            .iter()
            .map(|b| {
                let keys: Vec<String> = b.keystrokes().iter().map(|k| k.inner().unparse(os)).collect();
                (keys.join(" "), b.action().boxed_clone())
            })
            .collect()
    };
    let editor = Some(EDITOR_MODE);
    let mut moved: Vec<KeyBinding> = Vec::new();
    if let Some(row) = azerty_digits(cx) {
        moved.push(binding(&format!("ctrl-{}", row[0]), FocusGroup1, editor, cx));
        moved.push(binding(&format!("ctrl-{}", row[1]), FocusGroup2, editor, cx));
        moved.push(binding(&format!("ctrl-{}", row[2]), FocusGroup3, editor, cx));
        moved.push(binding(&format!("ctrl-{}", row[3]), FocusGroup4, editor, cx));
    }
    let predicate = gpui_kit::KeyBindingContextPredicate::parse(EDITOR_MODE).ok().map(std::rc::Rc::new);
    for (keys, action) in editor_only {
        if let Ok(binding) = KeyBinding::load(&keys, action, predicate.clone(), false, None, cx) {
            moved.push(binding);
        }
    }
    cx.bind_keys(moved);
}
