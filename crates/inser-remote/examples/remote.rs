//! Le Remote SSH seul dans une fenêtre : la vue du panneau latéral, les bandeaux de connexion
//! perdue au-dessus d'une zone d'éditeur factice, et la barre d'état avec l'état des machines.
//! Les actions du workspace (`AddRemoteFolder`…), gérées par inser-editor dans l'application,
//! sont ici simulées sur le `Workspace`.
//!
//! Avec le serveur SSH de test d'inser-core :
//!
//! ```text
//! cargo run -p inser-core --example ssh_test_server --features test-server -- <servi> <home>
//! INSER_SSH_HOME=<home> INSER_DATA_DIR=<dossier temporaire> cargo run -p inser-remote --example remote
//! ```
//!
//! Démonstration sans clic (captures) : `INSER_REMOTE_CONNECT=<hôte>` lance la connexion au
//! démarrage ; `INSER_REMOTE_STEPS="trust,secret:<phrase>,open"` répond aux dialogues dans
//! l'ordre (`trust`, `secret:<texte>`, `skip`, `open` ouvre le dossier proposé).

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use gpui_kit::{
    AppContext, Bounds, Context, Entity, IntoElement, ParentElement, Render, SharedString, Styled, Window,
    WindowBounds, WindowOptions, div, px, size,
};
use inser_remote::store::Flow;
use inser_remote::{ConnectionBanner, MachineStatus, RemoteHandle, RemoteView};
use inser_ui::TokensExt;
use inser_ui::typography::{self, Typography as _};
use inser_ui::actions::{AddRemoteFolder, MachineOffline, RemountMachine, RemoveMachineFolders};
use inser_ui::hooks::Hooks;
use inser_ui::metrics::{GAP, PANEL_HEADER, STATUS_BAR};
use inser_ui::primitives::{chassis, panel, panel_header};
use inser_ui::workspace::{FileKey, Folder, FolderStatus, WorkspaceHandle};

struct Demo {
    remote: Entity<RemoteView>,
    banner: Entity<ConnectionBanner>,
    status: Entity<MachineStatus>,
}

impl Render for Demo {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let folders: Vec<String> = WorkspaceHandle::get(cx)
            .read(cx)
            .folders
            .iter()
            .map(|f| format!("{:?} · {} · {}", f.status, f.root.machine, f.root.path))
            .collect();
        chassis(cx)
            .size_full()
            .flex()
            .flex_col()
            .text_role(typography::BODY, cx)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .p(px(GAP))
                    .gap(px(GAP))
                    .child(
                        panel(cx)
                            .w(px(300.0))
                            .flex_none()
                            .child(
                                panel_header(cx)
                                    .h(px(PANEL_HEADER))
                                    .px(px(12.0))
                                    .text_role(typography::SECTION_HEADER, cx)
                                    .text_color(t.fg_muted)
                                    .child("Remote SSH"),
                            )
                            .child(div().flex_1().min_h_0().child(self.remote.clone())),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(self.banner.clone())
                            .child(
                                panel(cx).flex_1().p(px(16.0)).gap(px(6.0)).text_color(t.fg_muted).child(inser_core::i18n::tr("Workspace folders", "Dossiers du workspace :")).children(
                                    folders.into_iter().map(|f| div().text_color(t.fg).child(SharedString::from(f))),
                                ),
                            ),
                    ),
            )
            .child(div().flex().items_center().h(px(STATUS_BAR)).px(px(10.0)).child(self.status.clone()))
    }
}

/// Ce que fait inser-editor dans l'application, en bref.
fn simulate_workspace(cx: &mut gpui_kit::App) {
    cx.on_action(|a: &AddRemoteFolder, cx| {
        let ws = WorkspaceHandle::get(cx);
        ws.update(cx, |ws, cx| {
            let id = ws.folders.iter().map(|f| f.id).max().unwrap_or(0) + 1;
            let root = FileKey { machine: a.machine.clone(), path: a.path.clone() };
            let folder = Folder {
                id,
                name: root.name().to_string(),
                root,
                status: FolderStatus::Mounted,
                remote: Some(a.remote.clone()),
                error: None,
            };
            let mut folders = if a.replace { Vec::new() } else { ws.folders.clone() };
            folders.push(folder);
            ws.set_folders(folders, cx);
        });
    });
    cx.on_action(|a: &RemoveMachineFolders, cx| {
        let ws = WorkspaceHandle::get(cx);
        ws.update(cx, |ws, cx| {
            let rest = ws.folders.iter().filter(|f| f.root.machine != a.machine).cloned().collect();
            ws.set_folders(rest, cx);
        });
        Hooks::release(&a.machine, cx);
    });
    let set_status = |machine: &str, status: FolderStatus, cx: &mut gpui_kit::App| {
        let ws = WorkspaceHandle::get(cx);
        ws.update(cx, |ws, cx| {
            let folders = ws
                .folders
                .iter()
                .cloned()
                .map(|mut f| {
                    if f.root.machine == machine {
                        f.status = status;
                    }
                    f
                })
                .collect();
            ws.set_folders(folders, cx);
        });
    };
    cx.on_action(move |a: &MachineOffline, cx| set_status(&a.machine, FolderStatus::Offline, cx));
    cx.on_action(move |a: &RemountMachine, cx| set_status(&a.machine, FolderStatus::Mounted, cx));
}

/// Réponses automatiques aux dialogues (démonstration).
fn autopilot(window: &mut Window, cx: &mut gpui_kit::App) {
    let steps: VecDeque<String> = std::env::var("INSER_REMOTE_STEPS")
        .map(|s| s.split(',').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect())
        .unwrap_or_default();
    let steps = Rc::new(RefCell::new(steps));
    let remote = RemoteHandle::get(cx);
    let last = Rc::new(RefCell::new(String::new()));
    window
        .observe(&remote, cx, move |remote, window, cx| {
            let state = {
                let r = remote.read(cx);
                match (&r.flow, &r.picker) {
                    (Some(Flow::HostKey { token, .. }), _) => format!("hostkey{token}"),
                    (Some(Flow::Secret { token, prompt, .. }), _) => format!("secret{token}{}", prompt.retry),
                    (Some(Flow::Error { .. }), _) => "error".into(),
                    (None, Some(p)) if !p.loading => format!("picker{}", p.path),
                    _ => String::new(),
                }
            };
            if state.is_empty() || *last.borrow() == state {
                return;
            }
            *last.borrow_mut() = state.clone();
            let Some(step) = steps.borrow_mut().pop_front() else { return };
            let remote = remote.clone();
            window.defer(cx, move |_, cx| {
                remote.update(cx, |r, cx| match step.as_str() {
                    "trust" => r.trust_host(),
                    "skip" => r.answer_secret(None),
                    "open" => {
                        let path = r.picker.as_ref().map(|p| p.path.clone()).unwrap_or_default();
                        r.open_folder(path, None, cx);
                    }
                    s if s.starts_with("secret:") => r.answer_secret(Some(s["secret:".len()..].to_string())),
                    _ => {}
                });
            });
        })
        .detach();
}

fn main() {
    gpui_kit::application().with_assets(gpui_kit::assets::AllAssets).run(|cx| {
        gpui_kit::init(cx);
        inser_ui::fonts::load(cx);
        let paths = inser_ui::core::paths();
        inser_ui::appearance::init(paths.data_dir.as_ref().map(|d| d.join("appearance.json")), None, cx);
        if let Err(e) = inser_ui::core::CoreHandle::init(paths, cx) {
            eprintln!("{}", inser_core::tr_format!("Remote backend unavailable ({e})", "remote : backend indisponible ({e})"));
            std::process::exit(1);
        }
        inser_ui::workspace::WorkspaceHandle::init(cx);
        inser_remote::init(cx);
        simulate_workspace(cx);

        let bounds = Bounds::centered(None, size(px(1040.0), px(680.0)), cx);
        let options = WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() };
        gpui_kit::open_window(options, cx, |window, cx| {
            window.set_window_title("Inser — Remote SSH");
            let remote = cx.new(|cx| RemoteView::new(window, cx));
            let banner = cx.new(|cx| ConnectionBanner::new(window, cx));
            let status = cx.new(|cx| MachineStatus::new(window, cx));
            autopilot(window, cx);
            if let Ok(host) = std::env::var("INSER_REMOTE_CONNECT") {
                RemoteHandle::get(cx).update(cx, |r, cx| {
                    r.connect(inser_remote::model::Target::host(host.clone()), host, None, inser_remote::model::OpenMode::Replace, cx)
                });
            }
            let ws = WorkspaceHandle::get(cx);
            
            cx.new(|cx| {
                cx.observe(&ws, |_, _, cx| cx.notify()).detach();
                Demo { remote, banner, status }
            })
        })
        .unwrap_or_else(|e| panic!("{}: {e:?}", inser_core::i18n::tr("Could not open the window", "Ouverture de la fenêtre impossible")));
        cx.activate(true);
    });
}
