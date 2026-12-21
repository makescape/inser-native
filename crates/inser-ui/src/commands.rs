//! Registre des commandes de la palette (Ctrl+Maj+P) : chaque fonctionnalité y inscrit
//! les siennes à son `init`. Une commande déclenche une action GPUI.

use gpui_kit::{Action, App, Global, SharedString};

pub struct Command {
    /// Identifiant stable (ex. `editor.splitRight`), repris de `inser/src/commands/builtin.ts`.
    pub id: &'static str,
    /// Libellé en français, tel qu'affiché dans la palette.
    pub title: SharedString,
    /// Catégorie affichée devant le libellé (ex. « Affichage »), ou rien.
    pub category: Option<SharedString>,
    pub action: Box<dyn Action>,
}

#[derive(Default)]
pub struct Commands {
    pub list: Vec<Command>,
}

impl Global for Commands {}

impl Commands {
    pub fn register(cx: &mut App, command: Command) {
        if !cx.has_global::<Commands>() {
            cx.set_global(Commands::default());
        }
        let commands = cx.global_mut::<Commands>();
        commands.list.retain(|c| c.id != command.id);
        commands.list.push(command);
    }

    pub fn all(cx: &App) -> &[Command] {
        cx.try_global::<Commands>().map(|c| c.list.as_slice()).unwrap_or(&[])
    }

    /// Condition d'une commande (`enabled` de builtin.ts) : fausse, la palette la masque.
    /// Sans condition, une commande est disponible si son action a un gestionnaire.
    pub fn set_enabled(cx: &mut App, id: &'static str, enabled: impl Fn(&App) -> bool + 'static) {
        if !cx.has_global::<CommandConditions>() {
            cx.set_global(CommandConditions::default());
        }
        cx.global_mut::<CommandConditions>().0.insert(id, std::rc::Rc::new(enabled));
    }

    /// La commande `id` est-elle disponible selon sa condition (vrai sans condition) ?
    pub fn is_enabled(cx: &App, id: &str) -> bool {
        let condition = cx.try_global::<CommandConditions>().and_then(|c| c.0.get(id).cloned());
        condition.is_none_or(|f| f(cx))
    }
}

type Condition = std::rc::Rc<dyn Fn(&App) -> bool>;

/// Conditions des commandes, par id (voir `Commands::set_enabled`).
#[derive(Default)]
pub struct CommandConditions(std::collections::HashMap<&'static str, Condition>);

impl Global for CommandConditions {}
