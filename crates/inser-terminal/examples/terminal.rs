//! Le panneau des terminaux seul dans une fenêtre, sur le dossier courant.
//!
//! ```text
//! INSER_DATA_DIR=<dossier temporaire> cargo run -p inser-terminal --example terminal
//! ```
//!
//! `INSER_TERMINAL_RUN="<commande>"` tape la commande dans le premier terminal (démonstration,
//! captures d'écran) ; `INSER_TERMINAL_TABS=<n>` ouvre `n` terminaux ;
//! `INSER_TERMINAL_RESTORE="<dossier>;<dossier>"` restaure une session de terminaux
//! (`Workspace::restore_layout`), comme l'éditeur à l'ouverture d'un workspace.

use gpui_kit::{
    AppContext, Bounds, Context, Entity, IntoElement, ParentElement, Render, Styled, Window, WindowBounds,
    WindowOptions, px, size,
};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_terminal::TerminalPanel;
use inser_ui::TokensExt;
use inser_ui::metrics::GAP;
use inser_ui::primitives::{chassis, panel};
use inser_ui::workspace::{FileKey, Folder, FolderStatus, WorkspaceHandle};

struct Demo {
    terminal: Entity<TerminalPanel>,
}

impl Render for Demo {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        chassis(cx)
            .size_full()
            .p(px(GAP))
            .text_color(t.fg)
            .child(panel(cx).size_full().child(self.terminal.clone()))
    }
}

fn main() {
    gpui_kit::application().with_assets(gpui_kit::assets::AllAssets).run(|cx| {
        gpui_kit::init(cx);
        inser_ui::fonts::load(cx);
        let paths = inser_ui::core::paths();
        inser_ui::appearance::init(paths.data_dir.as_ref().map(|d| d.join("appearance.json")), None, cx);
        inser_core::i18n::init(inser_ui::InserTheme::get(cx).appearance.language);
        if let Err(e) = inser_ui::core::CoreHandle::init(paths, cx) {
            eprintln!("{}", tr_format!("terminal: backend unavailable ({e})", "terminal : backend indisponible ({e})"));
            std::process::exit(1);
        }
        inser_ui::workspace::WorkspaceHandle::init(cx);
        inser_terminal::init(cx);

        // Un dossier local monté : le dossier courant.
        let cwd = std::env::current_dir().map(|p| p.display().to_string()).unwrap_or_default();
        let folder = Folder {
            id: 1,
            root: FileKey::local(cwd.clone()),
            name: FileKey::local(cwd).name().to_string(),
            status: FolderStatus::Mounted,
            remote: None,
            error: None,
        };
        WorkspaceHandle::get(cx).update(cx, |ws, cx| ws.set_folders(vec![folder], cx));

        let bounds = Bounds::centered(None, size(px(960.0), px(420.0)), cx);
        let options = WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() };
        gpui_kit::open_window(options, cx, |window, cx| {
            window.set_window_title("Inser — terminal");
            let terminal = cx.new(|cx| TerminalPanel::new(window, cx));
            if let Ok(list) = std::env::var("INSER_TERMINAL_RESTORE") {
                let terminals = list
                    .split(';')
                    .filter(|c| !c.is_empty())
                    .map(|cwd| inser_ui::workspace::SessionTerminal { folder: 1, cwd: cwd.to_string() })
                    .collect();
                WorkspaceHandle::get(cx).update(cx, |ws, cx| ws.restore_layout(Default::default(), terminals, cx));
            }
            let tabs: usize = std::env::var("INSER_TERMINAL_TABS").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
            terminal.update(cx, |p, cx| {
                for _ in 0..tabs {
                    p.new_terminal(None, window, cx);
                }
            });
            if let Ok(command) = std::env::var("INSER_TERMINAL_RUN") {
                let panel = terminal.clone();
                window
                    .spawn(cx, async move |cx| {
                        cx.background_executor().timer(std::time::Duration::from_millis(2500)).await;
                        let _ = cx.update(|_, cx| {
                            let view = panel.read(cx).active_view();
                            if let Some(view) = view {
                                view.update(cx, |v, cx| v.send(format!("{command}\r"), cx));
                            }
                        });
                    })
                    .detach();
            }
            cx.new(|_| Demo { terminal })
        })
        .unwrap_or_else(|e| panic!("{}: {e:?}", tr("Could not open the window", "Ouverture de la fenêtre impossible")));
        cx.activate(true);
    });
}
