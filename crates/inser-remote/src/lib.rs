//! Remote SSH (features/remote) : hôtes de `~/.ssh/config` et récents, connexion d'une machine
//! (une par hôte, partagée par ses dossiers), dialogues d'empreinte et de secret un à la fois,
//! choix d'un dossier distant, état des machines dans la barre d'état, perte et reconnexion.
//!
//! - `init(cx)` : store global, crochets `Hooks::set_connector` / `set_releaser`, actions et
//!   commandes de la palette.
//! - Vues : `RemoteView::new(window, cx)` (panneau latéral), `MachineStatus::new(window, cx)`
//!   (barre d'état), `ConnectionBanner::new(window, cx)` (bandeaux au-dessus de l'éditeur).
//! - Ouvrir un dossier distant dispatche `inser_ui::actions::AddRemoteFolder` (géré par
//!   inser-editor) ; se déconnecter `RemoveMachineFolders` ; une perte `MachineOffline` ; une
//!   reconnexion `RemountMachine`.

pub mod connect_queue;
pub mod dialogs;
pub mod model;
pub mod path_complete;
pub mod status;
pub mod store;
pub mod ui;
pub mod view;

use gpui_kit::{App, actions};
use inser_core::i18n::tr;
use inser_ui::actions::{PickRemoteFolder, ShowRemote};
use inser_ui::commands::{Command, Commands};
use inser_ui::hooks::{ConnectOutcome, Hooks, RemoteHost};
use inser_ui::workspace::WorkspaceHandle;

pub use status::{ConnectionBanner, MachineStatus};
pub use store::{Remote, RemoteHandle};
pub use view::RemoteView;

use crate::model::{ConnStatus, OpenMode, Target};
use crate::store::ConnectOptions;

actions!(remote, [OpenRemoteFolder, AddRemoteFolderToWorkspace, Reconnect, Disconnect]);

pub fn init(cx: &mut App) {
    // Démarrage de l'interface : aucune machine SSH d'une session précédente ne reste ouverte.
    let core = inser_ui::core::CoreHandle::get(cx);
    inser_core::remote::machines_reset(&core.app);
    store::init_store(cx);

    // Le workspace monte ses dossiers SSH au travers de ce store.
    Hooks::set_connector(cx, |folder, window, cx| {
        dialogs::ensure_host(window, cx);
        let remote = RemoteHandle::get(cx);
        let machine = folder.root.machine.clone();
        let (target, label) = match &folder.remote {
            Some(r) => (model::remote_target(r), model::remote_label(r)),
            None => (Target::host(machine.clone()), machine.clone()),
        };
        remote.update(cx, |r, cx| {
            if let Some(c) = r.connection(&machine).filter(|c| c.status == ConnStatus::Connected) {
                let machine = c.machine.clone();
                let ready: inser_ui::hooks::ConnectFuture = Box::pin(async move { ConnectOutcome::Connected { machine } });
                return ready;
            }
            r.connect_machine(target, ConnectOptions { label: Some(label), interactive: false }, cx)
        })
    });
    Hooks::set_releaser(cx, |machine, cx| {
        let remote = RemoteHandle::get(cx);
        let machine = machine.to_string();
        remote.update(cx, |r, cx| {
            if r.connection(&machine).is_some() && !r.in_use(&machine, cx) {
                r.release_machine(&machine, cx);
            }
        });
    });

    // Machines connectées, pour l'éditeur (Ctrl+O, menu « Dossier sur <hôte>… »).
    Hooks::set_hosts(cx, |cx| {
        RemoteHandle::get(cx)
            .read(cx)
            .connections
            .iter()
            .filter(|c| c.status == ConnStatus::Connected)
            .map(|c| RemoteHost { machine: c.machine.clone(), label: model::session_label(&c.info) })
            .collect()
    });
    // Choix d'un dossier distant demandé par l'éditeur.
    cx.on_action(|a: &PickRemoteFolder, cx: &mut App| {
        let mode = if a.add { OpenMode::Add } else { OpenMode::Replace };
        if let Some(window) = cx.active_window() {
            let _ = window.update(cx, |_, window, cx| dialogs::ensure_host(window, cx));
        }
        let machine = a.machine.clone();
        RemoteHandle::get(cx).update(cx, |r, cx| r.pick_folder(&machine, mode, cx));
    });

    // Conditions des commandes (builtin.ts : `enabled`).
    let connected = |cx: &App| RemoteHandle::get(cx).read(cx).connections.iter().any(|c| c.status == ConnStatus::Connected);
    Commands::set_enabled(cx, "remote.openFolder", connected);
    Commands::set_enabled(cx, "remote.addFolder", connected);
    Commands::set_enabled(cx, "remote.reconnect", |cx| {
        RemoteHandle::get(cx).read(cx).connections.iter().any(|c| c.status == ConnStatus::Lost)
    });
    Commands::set_enabled(cx, "remote.disconnect", |cx| !RemoteHandle::get(cx).read(cx).connections.is_empty());

    cx.on_action(|_: &OpenRemoteFolder, cx: &mut App| pick_current(OpenMode::Replace, cx));
    cx.on_action(|_: &AddRemoteFolderToWorkspace, cx: &mut App| pick_current(OpenMode::Add, cx));
    cx.on_action(|_: &Reconnect, cx: &mut App| {
        if Commands::is_enabled(cx, "remote.reconnect") {
            RemoteHandle::get(cx).update(cx, |r, cx| r.reconnect_all(cx));
        }
    });
    cx.on_action(|_: &Disconnect, cx: &mut App| {
        if !Commands::is_enabled(cx, "remote.disconnect") {
            return;
        }
        // Plusieurs machines : celle de l'onglet actif, sinon la première.
        let machine = current_machine(cx).or_else(|| RemoteHandle::get(cx).read(cx).connections.first().map(|c| c.machine.clone()));
        if let Some(machine) = machine {
            RemoteHandle::get(cx).update(cx, |r, cx| r.disconnect(&machine, cx));
        }
    });

    let commands: [(&'static str, &str, Box<dyn gpui_kit::Action>); 6] = [
        ("view.remote", tr("Show Remote SSH", "Afficher Remote SSH"), Box::new(ShowRemote)),
        ("remote.connect", tr("Remote SSH: Connect to host…", "Remote SSH : se connecter à un hôte…"), Box::new(ShowRemote)),
        ("remote.openFolder", tr("Remote SSH: Open remote folder…", "Remote SSH : ouvrir un dossier distant…"), Box::new(OpenRemoteFolder)),
        ("remote.addFolder", tr("Remote SSH: Add remote folder to workspace…", "Remote SSH : ajouter un dossier distant au workspace…"), Box::new(AddRemoteFolderToWorkspace)),
        ("remote.reconnect", tr("Remote SSH: Reconnect", "Remote SSH : reconnecter"), Box::new(Reconnect)),
        ("remote.disconnect", tr("Remote SSH: Disconnect", "Remote SSH : se déconnecter"), Box::new(Disconnect)),
    ];
    for (id, title, action) in commands {
        Commands::register(cx, Command { id, title: title.to_string().into(), category: None, action });
    }
}

/// Machine SSH de l'onglet actif, sinon la première connectée.
pub fn current_machine(cx: &App) -> Option<String> {
    let remote = RemoteHandle::get(cx).read(cx);
    let ws = WorkspaceHandle::get(cx).read(cx);
    let folder_machine = ws.active_file.as_ref().and_then(|f| ws.folder_of(f)).map(|f| f.root.machine.clone());
    let live: Vec<&model::Connection> = remote.connections.iter().filter(|c| c.status == ConnStatus::Connected).collect();
    live.iter()
        .find(|c| Some(&c.machine) == folder_machine.as_ref())
        .or(live.first())
        .map(|c| c.machine.clone())
}

fn pick_current(mode: OpenMode, cx: &mut App) {
    if let Some(machine) = current_machine(cx) {
        // Les dialogues s'affichent dans la fenêtre active.
        if let Some(window) = cx.active_window() {
            let _ = window.update(cx, |_, window, cx| dialogs::ensure_host(window, cx));
        }
        RemoteHandle::get(cx).update(cx, |r, cx| r.pick_folder(&machine, mode, cx));
    }
}
