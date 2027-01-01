//! Mode Agents — les vues racines (`features/agents/*.tsx` à la racine du dossier, et la barre de
//! titre du mode Agents de `shell/TitleBar.tsx`) :
//!
//! - [`AgentsView`] : le corps du mode (barre latérale, Board / volets / réglages, panneau de
//!   contexte, panneau de session, palette, dialogues, notifications) ;
//! - [`AgentsTitleBar`] : le contenu de la barre de titre autour de l'historique de la coquille ;
//! - la page des réglages vient d'un emplacement ([`set_settings_factory`]) que remplit `inser-app`.
//!
//! Voir `API.md` pour le branchement dans la coquille.

pub mod add_project_dialog;
pub mod app_update;
pub mod board;
pub mod context_panel;
pub mod delete_dialog;
pub mod delete_sessions_dialog;
pub mod delivery_dialog;
pub mod dialogs;
pub mod followers;
pub mod harness_diagnostic;
pub mod harness_update;
pub mod palette;
mod project_scope;
pub mod quick_start;
pub mod session_list;
pub mod session_menu;
pub mod session_panel;
mod pane_layout;
pub mod session_panes;
pub(crate) mod session_windows;
pub mod sidebar;
#[cfg(test)]
pub(crate) mod test_wait;
pub mod title_bar;
pub mod ui;
pub mod usage_meters;
pub mod usage_windows;
pub mod view;
pub mod kept_copies_dialog;
/// US48 : un lien en lecture seule vers une copie figée d'un seul fil.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub mod share_thread_dialog;
pub mod agent_review_dialog;
pub mod worktrees_dialog;
pub mod update_dialog;

pub use title_bar::AgentsTitleBar;
pub use view::{bar_center, bar_floats, bar_height, bar_joined, bar_over_body, joined_bar_width, nav_shown, sidebar_has_ide};
pub use view::{AgentsView, SettingsFactory, set_settings_factory};

use gpui_kit::{Action, App, KeyBinding, actions};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::keys::binding;
use inser_ui::commands::{Command, Commands};
use schemars::JsonSchema;

/// Contexte de touches du corps du mode Agents : ses raccourcis n'existent qu'en mode Agents.
pub const KEY_CONTEXT: &str = "AgentsView";

const TOGGLE_SESSION_SHORTCUT: &str = "Ctrl+Shift+B";

actions!(
    agents,
    [
        /// Palette des agents (Ctrl+K ou Ctrl+Maj+K).
        OpenAgentsPalette,
        SwitchSession,
        NewSessionHere,
        /// Rejoindre la prochaine question ou approbation sans y répondre.
        OpenNextDecision,
        /// Rechercher dans le fil de la session active (Ctrl+F, mode Agents seulement).
        FindInThread,
        /// Détache le fil actif vers une nouvelle fenêtre, avec son brouillon.
        DetachSession,
        /// Tour précédent du fil de la session active (Alt+Page préc. ; pas Ctrl+Alt : AltGr).
        PreviousTurn,
        /// Tour suivant du fil de la session active (Alt+Page suiv.).
        NextTurn,
        /// Afficher / masquer la fiche de la session active (Ctrl+Maj+B, ⇧⌘B sous macOS).
        ToggleSessionPanel,
        /// Afficher / masquer le panneau de contexte (Ctrl+Alt+B, ⌥⌘B sous macOS ; vue des sessions).
        ToggleContextPanel,
        /// Sélectionne Changements, ou masque le panneau si cet onglet est déjà visible.
        ToggleChanges,
        /// Agrandit le panneau courant ou rétablit sa largeur.
        ToggleContextZoom,
        /// Nouvel onglet de la colonne de droite de la session active (Ctrl+T, comme le « + »).
        NewContextTab,
        /// Onglet suivant de la colonne de droite, en boucle (Ctrl+Maj+]).
        NextContextTab,
        /// Onglet précédent de la colonne de droite, en boucle (Ctrl+Maj+[).
        PreviousContextTab,
        /// Déplacer l'onglet affiché d'un cran à gauche (Ctrl+Maj+←, bande d'onglets focalisée).
        MoveContextTabLeft,
        /// Déplacer l'onglet affiché d'un cran à droite (Ctrl+Maj+→, bande d'onglets focalisée).
        MoveContextTabRight,
    ]
);

/// Contexte de touches de la bande d'onglets du panneau de contexte, quand elle a le focus.
pub const CONTEXT_TABS_KEY_CONTEXT: &str = "AgentsContextTabs";

/// Le n-ième onglet (1 à 9) de la colonne de droite de la session active (Ctrl+1 … Ctrl+9).
#[derive(Clone, Debug, PartialEq, serde::Deserialize, JsonSchema, Action)]
#[action(namespace = agents)]
pub struct SelectContextTab {
    pub n: usize,
}

/// La session du volet actif, la fenêtre Agents devant et sur les volets (`activeThread` de builtin.ts).
pub fn active_thread(cx: &App) -> Option<String> {
    if !inser_ui::mode::AppMode::is_agents(cx) {
        return None;
    }
    let store = inser_agents::store::AgentsStore::try_global(cx)?;
    let s = store.read(cx);
    if s.view != inser_agents::store::View::Sessions {
        return None;
    }
    s.shown_panes().get(s.active_pane()).cloned()
}

/// Identifiants des commandes Ctrl+1 … Ctrl+9 (`agents.tab${n}`).
const TAB_IDS: [&str; 9] =
    ["agents.tab1", "agents.tab2", "agents.tab3", "agents.tab4", "agents.tab5", "agents.tab6", "agents.tab7", "agents.tab8", "agents.tab9"];

/// Raccourcis et commandes du mode Agents. Appeler après `inser_agents::init` et
/// `inser_agents_ui::init`.
pub fn init(cx: &mut App) {
    // US36 : l'attention suit le store et le backlog dès le démarrage, même sans Board ouvert.
    inser_agents::attention::init(cx);
    // Une liaison est résolue avant on_key_down. Le menu ou le dialogue au premier plan
    // conserve le clavier, y compris face aux raccourcis du fil situé derrière lui.
    let agents = "AgentsView && !AgentsOverlay && !AgentsPalette && !InserMenu";
    let ctx = Some(agents);
    // Garder les gestes natifs du terminal, des aperçus et des autres champs de saisie.
    // Le compositeur du fil est lui aussi un Input. Hors Mac, AltGr+E peut saisir « € ».
    let panel = format!(
        "{agents} && !AgentsMenu && !EditorMode && !Terminal && !AgentsTaskTerminal && !AgentsTerminalFind && !PreviewSurface \
         && !AgentsFindBar && !AgentsFileFind && !AgentsDiffFind && !AgentsSettingsConfirm && !QuickStart"
    );
    let from_thread = format!("({panel} && !Input) || (({panel}) > AgentsComposer > Input)");
    let zoom = if cfg!(target_os = "macos") { from_thread.clone() } else { format!("{panel} && !Input") };
    let mut keys = vec![
        // Écrits comme sous Windows : Cmd remplace Ctrl sous macOS (`inser_ui::keys`).
        binding("ctrl-k", OpenAgentsPalette, ctx, cx),
        binding("ctrl-shift-k", OpenAgentsPalette, ctx, cx),
        binding("ctrl-.", SwitchSession, ctx, cx),
        binding(palette::SWITCH_ALIAS, SwitchSession, ctx, cx),
        binding("ctrl-n", NewSessionHere, Some(&format!("{agents} && !Terminal")), cx),
        binding("ctrl-shift-j", OpenNextDecision, ctx, cx),
        binding("ctrl-f", FindInThread, ctx, cx),
        binding("ctrl-shift-n", DetachSession, ctx, cx),
        KeyBinding::new("alt-pageup", PreviousTurn, ctx),
        KeyBinding::new("alt-pagedown", NextTurn, ctx),
        binding("ctrl-shift-b", ToggleSessionPanel, Some(&format!("{agents} && !Terminal")), cx),
        // `inser_agents::palette::TOGGLE_CONTEXT_SHORTCUT`, le libellé montré.
        binding("ctrl-alt-b", ToggleContextPanel, ctx, cx),
        binding("ctrl-d", ToggleChanges, Some(&from_thread), cx),
        binding("ctrl-alt-e", ToggleContextZoom, Some(&zoom), cx),
    ];
    const DIGITS: [&str; 9] = ["ctrl-1", "ctrl-2", "ctrl-3", "ctrl-4", "ctrl-5", "ctrl-6", "ctrl-7", "ctrl-8", "ctrl-9"];
    for (i, key) in DIGITS.into_iter().enumerate() {
        keys.push(binding(key, SelectContextTab { n: i + 1 }, ctx, cx));
    }
    // AZERTY (français, belge) : GPUI rapporte le caractère de la touche du rang des chiffres,
    // pas le chiffre ; Ctrl+1…9 y arrive comme Ctrl+& é " ' ( - è _ ç.
    // Le rang dépend du clavier (PC ou Apple) : `inser_ui::keys::azerty_digit_row`.
    if let Some(row) = inser_ui::keys::azerty_digit_row(cx.keyboard_layout().id()) {
        for (i, key) in row.into_iter().enumerate() {
            keys.push(binding(&format!("ctrl-{key}"), SelectContextTab { n: i + 1 }, ctx, cx));
        }
    }
    // Onglets de la colonne de droite (comme Codex : ⌘T, ⇧⌘] / ⇧⌘[). Sous macOS, GPUI rapporte
    // Cmd+Maj+] comme Cmd+} (le caractère de la touche avec Maj, sans Maj) : la variante est posée
    // avant la principale, qui donne le libellé (« ⇧⌘] ») ; sous Windows, elle ne se produit pas.
    // AZERTY : [ et ] passent par AltGr, ces deux raccourcis n'y ont pas d'équivalent.
    // Ctrl+W n'est pas lié ici : c'est `CloseTab` (liaison globale de `inser-app`, menu Fichier de
    // macOS), que le panneau prend quand le focus est chez lui (`ContextPanel`). Une liaison sous
    // un contexte perdrait contre la globale : GPUI classe une liaison sans contexte au plus profond.
    let strip = Some(CONTEXT_TABS_KEY_CONTEXT);
    keys.extend([
        binding("ctrl-t", NewContextTab, ctx, cx),
        binding("ctrl-}", NextContextTab, ctx, cx),
        binding("ctrl-shift-]", NextContextTab, ctx, cx),
        binding("ctrl-{", PreviousContextTab, ctx, cx),
        binding("ctrl-shift-[", PreviousContextTab, ctx, cx),
        binding("ctrl-shift-left", MoveContextTabLeft, strip, cx),
        binding("ctrl-shift-right", MoveContextTabRight, strip, cx),
    ]);
    cx.bind_keys(keys);
    let commands: Vec<(&'static str, String, Box<dyn Action>, bool)> = vec![
        ("agents.palette", tr("Agents: Search sessions, commands, files", "Agents : rechercher une session, une commande, un fichier").into(), Box::new(OpenAgentsPalette), false),
        ("agents.detach", tr("Agents: Move session to new window", "Agents : déplacer la session vers une nouvelle fenêtre").into(), Box::new(DetachSession), true),
        ("agents.find", tr("Agents: Find in thread", "Agents : rechercher dans le fil").into(), Box::new(FindInThread), true),
        ("agents.previousTurn", tr("Agents: Previous turn", "Agents : tour précédent").into(), Box::new(PreviousTurn), true),
        ("agents.nextTurn", tr("Agents: Next turn", "Agents : tour suivant").into(), Box::new(NextTurn), true),
    ];
    let tabs = TAB_IDS.iter().enumerate().map(|(i, id)| {
        (*id, tr_format!("Agents: Right panel tab {}", "Agents : onglet {} de la colonne de droite", i + 1), Box::new(SelectContextTab { n: i + 1 }) as Box<dyn Action>, true)
    });
    for (id, title, action, needs_thread) in commands.into_iter().chain(tabs) {
        Commands::register(cx, Command { id, title: title.into(), category: None, action });
        if needs_thread {
            Commands::set_enabled(cx, id, |cx| active_thread(cx).is_some());
        } else {
            Commands::set_enabled(cx, id, inser_ui::mode::AppMode::is_agents);
        }
    }
    Commands::register(cx, Command {
        id: "agents.nextDecision", title: tr("Agents: Open next decision", "Agents : ouvrir la prochaine décision").into(),
        category: None, action: Box::new(OpenNextDecision),
    });
    Commands::set_enabled(cx, "agents.nextDecision", |cx| {
        inser_ui::mode::AppMode::is_agents(cx) && inser_agents::store::AgentsStore::try_global(cx).is_some_and(|store| {
            let s = store.read(cx);
            s.view != inser_agents::store::View::Settings && sidebar::needs_count(s) > 0
        })
    });
    Commands::register(cx, Command {
        id: "agents.toggleSessionPanel", title: tr("Agents: Toggle session panel", "Agents : afficher / masquer le panneau de la session").into(),
        category: None, action: Box::new(ToggleSessionPanel),
    });
    // Comme le bouton, seulement quand le fil est affiché : chaque fenêtre (principale
    // ou détachée) n'a le gestionnaire de cette action que dans ce cas, et la palette de la
    // fenêtre ne propose que les actions qui y ont un gestionnaire (SP-A02). SP-A03 : aucune
    // condition globale de plus ; l'éditeur devant ne masque pas la commande d'une fenêtre
    // détachée. La fenêtre de l'éditeur n'a pas de gestionnaire.
    Commands::set_enabled(cx, "agents.toggleSessionPanel", |_| true);
    // Le panneau de contexte et ses onglets : avec ou sans session, dans la vue des sessions.
    let panel: [(&'static str, &str, Box<dyn Action>); 4] = [
        ("agents.toggleContext", tr("Agents: Toggle context panel", "Agents : afficher / masquer le panneau de contexte"), Box::new(ToggleContextPanel)),
        ("agents.newContextTab", tr("Agents: New right panel tab", "Agents : nouvel onglet de la colonne de droite"), Box::new(NewContextTab)),
        ("agents.nextContextTab", tr("Agents: Next right panel tab", "Agents : onglet suivant de la colonne de droite"), Box::new(NextContextTab)),
        ("agents.previousContextTab", tr("Agents: Previous right panel tab", "Agents : onglet précédent de la colonne de droite"), Box::new(PreviousContextTab)),
    ];
    for (id, title, action) in panel {
        Commands::register(cx, Command { id, title: title.into(), category: None, action });
        Commands::set_enabled(cx, id, in_sessions);
    }
}

/// En mode Agents, sur la vue des sessions (le panneau de contexte n'existe que là).
fn in_sessions(cx: &App) -> bool {
    inser_ui::mode::AppMode::is_agents(cx)
        && inser_agents::store::AgentsStore::try_global(cx)
            .is_some_and(|s| s.read(cx).view == inser_agents::store::View::Sessions)
}

#[cfg(test)]
mod shortcut_tests {
    use inser_agents::palette::TOGGLE_CONTEXT_SHORTCUT;
    use inser_ui::keys::{keystrokes_for, label_for};

    /// Le raccourci lié (`ctrl-alt-b`) est celui affiché : ⌥⌘B sous macOS, Ctrl+Alt+B ailleurs.
    #[test]
    fn bascule_du_panneau_de_contexte() {
        assert_eq!(keystrokes_for("ctrl-alt-b", true), "cmd-alt-b");
        assert_eq!(label_for(TOGGLE_CONTEXT_SHORTCUT, true), "⌥⌘B");
        assert_eq!(label_for(TOGGLE_CONTEXT_SHORTCUT, false), "Ctrl+Alt+B");
        assert!(gpui_kit::Keystroke::parse("cmd-alt-b").is_ok());
    }

    #[gpui_kit::test]
    fn bascule_de_la_session_hors_terminal_et_menus(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::{KeyContext, Keystroke};
        use inser_core::i18n::{Language, with_language};
        use super::TOGGLE_SESSION_SHORTCUT;

        assert_eq!(label_for(TOGGLE_SESSION_SHORTCUT, true), "⇧⌘B");
        assert_eq!(label_for(TOGGLE_SESSION_SHORTCUT, false), "Ctrl+Shift+B");
        assert_eq!(with_language(Language::French, || label_for(TOGGLE_SESSION_SHORTCUT, false)), "Ctrl+Maj+B");
        cx.update(|cx| {
            super::init(cx);
            let keymap = cx.key_bindings();
            let keymap = keymap.borrow();
            let binding = keymap.bindings_for_action(&super::ToggleSessionPanel).next().unwrap();
            let key = if cfg!(target_os = "macos") { "cmd-shift-b" } else { "ctrl-shift-b" };
            assert_eq!(binding.keystrokes()[0].inner(), &Keystroke::parse(key).unwrap());
            let predicate = binding.predicate().unwrap();
            let agents = KeyContext::parse(super::KEY_CONTEXT).unwrap();
            assert!(predicate.depth_of(&[agents.clone(), KeyContext::parse("AgentsComposer").unwrap()]).is_some());
            for child in ["Terminal", "AgentsOverlay", "AgentsPalette"] {
                assert!(predicate.depth_of(&[agents.clone(), KeyContext::parse(child).unwrap()]).is_none(), "{child}");
            }
            assert!(predicate.depth_of(&[KeyContext::parse("EditorMode").unwrap()]).is_none());
        });
    }

    #[gpui_kit::test]
    fn dev_ins_224_laisser_le_clavier_aux_outils_et_aux_autres_editeurs(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::{Action, KeyContext, Keystroke};

        cx.update(|cx| {
            super::init(cx);
            let keymap = cx.key_bindings();
            let keymap = keymap.borrow();
            let mac = cfg!(target_os = "macos");
            let keys: [(&dyn Action, &str, bool); 2] = [
                (&super::ToggleChanges, if mac { "cmd-d" } else { "ctrl-d" }, true),
                (&super::ToggleContextZoom, if mac { "cmd-alt-e" } else { "ctrl-alt-e" }, mac),
            ];
            for (action, key, in_composer) in keys {
                let binding = keymap.bindings_for_action(action).next().unwrap();
                assert_eq!(binding.keystrokes()[0].inner(), &Keystroke::parse(key).unwrap());
                let accepts = |contexts: &[&str]| {
                    let stack: Vec<_> = contexts.iter().map(|name| KeyContext::parse(name).unwrap()).collect();
                    binding.predicate().unwrap().depth_of(&stack).is_some()
                };
                assert!(accepts(&["AgentsView"]));
                assert!(accepts(&["AgentsView", "AgentsContextTabs"]));
                assert_eq!(accepts(&["AgentsView", "AgentsComposer", "Input"]), in_composer);
                assert!(!accepts(&["EditorMode", "Input"]));
                assert!(!accepts(&["AgentsView", "Input"]));
                for child in [
                    "Terminal", "AgentsTaskTerminal", "AgentsTerminalFind", "PreviewSurface", "AgentsOverlay", "AgentsPalette",
                    "InserMenu", "AgentsMenu", "AgentsFindBar", "AgentsFileFind", "AgentsSettingsConfirm", "QuickStart", "EditorMode",
                ] {
                    assert!(!accepts(&["AgentsView", child]), "{key} dans {child}");
                    assert!(!accepts(&["AgentsView", child, "AgentsComposer", "Input"]), "{key} sous {child}");
                    assert!(!accepts(&["AgentsView", "AgentsComposer", child, "Input"]), "{key} dans {child}");
                }
            }
        });
    }

    /// Aucune touche du mode Agents n'est liée deux fois dans un même contexte (la bascule du
    /// panneau et les raccourcis de ses onglets compris), et chacun de ces raccourcis est lié.
    #[gpui_kit::test]
    fn raccourcis_sans_doublon(cx: &mut gpui_kit::TestAppContext) {
        cx.update(|cx| {
            super::init(cx);
            let keymap = cx.key_bindings();
            let keymap = keymap.borrow();
            let mut seen = std::collections::HashMap::new();
            for b in keymap.bindings() {
                let at = (format!("{:?}", b.keystrokes()), format!("{:?}", b.predicate()));
                if let Some(other) = seen.insert(at.clone(), b.action().name()) {
                    panic!("{at:?} lié deux fois : {other} et {}", b.action().name());
                }
            }
            let actions: [&dyn gpui_kit::Action; 8] = [
                &super::ToggleContextPanel,
                &super::ToggleChanges,
                &super::ToggleContextZoom,
                &super::NewContextTab,
                &super::NextContextTab,
                &super::PreviousContextTab,
                &super::MoveContextTabLeft,
                &super::MoveContextTabRight,
            ];
            for action in actions {
                assert!(keymap.bindings_for_action(action).next().is_some(), "{} sans raccourci", action.name());
            }
        });
    }
}

#[cfg(test)]
mod azerty_tests {
    /// Les touches AZERTY de Ctrl+1…9 se décodent : `KeyBinding::new` paniquerait sinon au démarrage.
    #[test]
    fn touches_azerty_valides() {
        for key in ["ctrl-&", "ctrl-é", "ctrl-\"", "ctrl-'", "ctrl-(", "ctrl--", "ctrl-è", "ctrl-_", "ctrl-ç"] {
            assert!(gpui_kit::Keystroke::parse(key).is_ok(), "{key}");
        }
    }

    /// Les raccourcis des onglets de la colonne de droite se décodent, sous Windows et sous macOS.
    #[test]
    fn touches_des_onglets_valides() {
        for key in ["ctrl-t", "ctrl-}", "ctrl-shift-]", "ctrl-{", "ctrl-shift-[", "ctrl-shift-left", "ctrl-shift-right"] {
            for macos in [false, true] {
                let keys = inser_ui::keys::keystrokes_for(key, macos);
                assert!(gpui_kit::Keystroke::parse_with_os(&keys, gpui_kit::OperatingSystem::Mac).is_ok(), "{keys}");
            }
        }
    }
}
