//! Points d'extension : une fonctionnalité s'y inscrit à son `init`, le propriétaire les appelle.
//! Ils évitent qu'une crate de fonctionnalité dépende d'une autre.

use inser_core::i18n::tr;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;

use gpui_kit::component::input::EditorState;
use gpui_kit::{AnyElement, App, Entity, EntityId, FocusHandle, Global, Window};

use crate::workspace::{Folder, FileKey};

type BufferHook = Rc<dyn Fn(&Entity<EditorState>, &FileKey, &mut Window, &mut App)>;
type ClosedHook = Rc<dyn Fn(&FileKey, &mut App)>;

/// Résultat d'une connexion de machine (stores/workspace.ts : `ConnectOutcome`).
#[derive(Clone, Debug)]
pub enum ConnectOutcome {
    /// Clé de la machine connectée (`ssh:<user>@<alias>:<port>`).
    Connected { machine: String },
    Cancelled,
    Error(String),
}

pub type ConnectFuture = Pin<Box<dyn Future<Output = ConnectOutcome>>>;

/// Connecte la machine d'un dossier distant (dialogues d'hôte, mot de passe, empreinte compris).
type Connector = Rc<dyn Fn(&Folder, &mut Window, &mut App) -> ConnectFuture>;
type Releaser = Rc<dyn Fn(&str, &mut App)>;
type HostsProvider = Rc<dyn Fn(&App) -> Vec<RemoteHost>>;
/// L'icône d'un fichier, par son nom et à une taille donnée.
type FileIcon = Rc<dyn Fn(&str, f32, &App) -> AnyElement>;
/// Cible du clavier quand son ancien propriétaire a disparu (voir [`Hooks::focus_return`]).
type FocusReturn = Rc<dyn Fn(&FocusHandle, &Window, &App) -> Option<FocusHandle>>;

/// Une machine SSH connectée, telle que la liste inser-remote.
#[derive(Clone, Debug, PartialEq)]
pub struct RemoteHost {
    /// Clé de la machine (`ssh:<user>@<alias>:<port>`).
    pub machine: String,
    /// Libellé de la session (`sessionLabel`), ex. « vps ».
    pub label: String,
}

#[derive(Default)]
pub struct Hooks {
    /// Un éditeur de code vient de s'ouvrir sur un fichier (le LSP s'y attache).
    pub buffer_opened: Vec<BufferHook>,
    /// Le dernier éditeur d'un fichier s'est fermé.
    pub buffer_closed: Vec<ClosedHook>,
    /// Fourni par inser-remote ; appelé par inser-editor au montage d'un dossier distant.
    pub connector: Option<Connector>,
    /// Libère une machine distante dont plus aucun dossier ne dépend.
    pub releaser: Option<Releaser>,
    /// Fourni par inser-remote : machines connectées (menu « Ajouter un dossier », Ctrl+O).
    pub hosts: Option<HostsProvider>,
    /// Fourni par inser-editor : les icônes du thème choisi, pour la recherche, Git et la palette.
    pub file_icon: Option<FileIcon>,
    /// Par vue propriétaire : la cible visible du clavier rendu à l'un de ses éléments masqués.
    pub focus_returns: Vec<(EntityId, FocusReturn)>,
}

impl Global for Hooks {}

impl Hooks {
    fn ensure(cx: &mut App) -> &mut Hooks {
        if !cx.has_global::<Hooks>() {
            cx.set_global(Hooks::default());
        }
        cx.global_mut::<Hooks>()
    }

    pub fn on_buffer_opened(cx: &mut App, f: impl Fn(&Entity<EditorState>, &FileKey, &mut Window, &mut App) + 'static) {
        Self::ensure(cx).buffer_opened.push(Rc::new(f));
    }

    pub fn on_buffer_closed(cx: &mut App, f: impl Fn(&FileKey, &mut App) + 'static) {
        Self::ensure(cx).buffer_closed.push(Rc::new(f));
    }

    pub fn set_connector(cx: &mut App, f: impl Fn(&Folder, &mut Window, &mut App) -> ConnectFuture + 'static) {
        Self::ensure(cx).connector = Some(Rc::new(f));
    }

    pub fn set_releaser(cx: &mut App, f: impl Fn(&str, &mut App) + 'static) {
        Self::ensure(cx).releaser = Some(Rc::new(f));
    }

    pub fn set_hosts(cx: &mut App, f: impl Fn(&App) -> Vec<RemoteHost> + 'static) {
        Self::ensure(cx).hosts = Some(Rc::new(f));
    }

    pub fn set_file_icon(cx: &mut App, f: impl Fn(&str, f32, &App) -> AnyElement + 'static) {
        Self::ensure(cx).file_icon = Some(Rc::new(f));
    }

    /// L'icône du thème choisi ; `None` sans inser-editor.
    pub fn file_icon(name: &str, size: f32, cx: &App) -> Option<AnyElement> {
        let icon = cx.try_global::<Hooks>()?.file_icon.clone()?;
        Some(icon(name, size, cx))
    }

    /// UIX-A01 · Une vue dont des éléments focalisables peuvent cesser d'être rendus (fiche de
    /// session sans colonne) dit où va le clavier qu'on leur rendrait : `f` répond pour les
    /// siens, `None` sinon. Retirée par [`Self::remove_focus_return`] à la fin de la vue.
    pub fn on_focus_return(owner: EntityId, cx: &mut App, f: impl Fn(&FocusHandle, &Window, &App) -> Option<FocusHandle> + 'static) {
        let hooks = Self::ensure(cx);
        hooks.focus_returns.retain(|(id, _)| *id != owner);
        hooks.focus_returns.push((owner, Rc::new(f)));
    }

    pub fn remove_focus_return(owner: EntityId, cx: &mut App) {
        if cx.has_global::<Hooks>() {
            cx.global_mut::<Hooks>().focus_returns.retain(|(id, _)| *id != owner);
        }
    }

    /// Où ira le clavier rendu à `handle` : lui-même s'il est rendu, sinon la cible visible
    /// que sa vue propriétaire désigne ; `None` si personne ne répond (rendu tel quel).
    /// Une palette en juge la disponibilité des commandes, et y rend le clavier.
    pub fn focus_return(handle: &FocusHandle, window: &Window, cx: &App) -> Option<FocusHandle> {
        if handle.is_rendered(window) {
            return Some(handle.clone());
        }
        let hooks = cx.try_global::<Hooks>()?;
        hooks.focus_returns.iter().find_map(|(_, f)| f(handle, window, cx))
    }

    /// Machines SSH connectées (vide sans inser-remote).
    pub fn connected_hosts(cx: &App) -> Vec<RemoteHost> {
        match cx.try_global::<Hooks>().and_then(|h| h.hosts.clone()) {
            Some(f) => f(cx),
            None => Vec::new(),
        }
    }

    /// Appelé par l'éditeur à l'ouverture d'un tampon.
    pub fn buffer_opened(input: &Entity<EditorState>, file: &FileKey, window: &mut Window, cx: &mut App) {
        let hooks = Self::ensure(cx).buffer_opened.clone();
        for h in hooks {
            h(input, file, window, cx);
        }
    }

    pub fn buffer_closed(file: &FileKey, cx: &mut App) {
        let hooks = Self::ensure(cx).buffer_closed.clone();
        for h in hooks {
            h(file, cx);
        }
    }

    pub fn connect(folder: &Folder, window: &mut Window, cx: &mut App) -> ConnectFuture {
        match Self::ensure(cx).connector.clone() {
            Some(c) => c(folder, window, cx),
            None => Box::pin(async { ConnectOutcome::Error(tr("Remote SSH unavailable", "Remote SSH indisponible").into()) }),
        }
    }

    pub fn release(machine: &str, cx: &mut App) {
        if let Some(r) = Self::ensure(cx).releaser.clone() {
            r(machine, cx);
        }
    }
}
