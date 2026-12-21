//! Exemple autonome : explorateur et éditeur côte à côte sur un dossier.
//!
//! `cargo run -p inser-editor --example editor -- <dossier> [--open <fichier relatif>]...
//! [--split] [--preview] [--diff]`. Lancer avec `INSER_DATA_DIR=<dossier temporaire>` pour ne pas
//! toucher à la base des workspaces réelle.

use std::time::Duration;

use gpui_kit::component::TitleBar;
use gpui_kit::{
    AppContext, Bounds, Context, Entity, IntoElement, KeyBinding, ParentElement, Render, Styled, Window, WindowBounds,
    WindowOptions, div, px, size,
};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_editor::{EditorArea, EditorHandle, Explorer, Startup};
use inser_ui::actions::*;
use inser_ui::metrics::GAP;
use inser_ui::typography::{self, Typography as _};
use inser_ui::primitives::{IconButton, Lucide, chassis, panel, panel_header};

struct Demo {
    explorer: Entity<Explorer>,
    editor: Entity<EditorArea>,
}

impl Render for Demo {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        chassis(cx)
            .size_full()
            .flex()
            .gap(px(GAP))
            .p(px(GAP))
            .text_role(typography::BODY, cx)
            .child(
                panel(cx)
                    .w(px(260.0))
                    .h_full()
                    .flex_none()
                    .child(
                        panel_header(cx)
                            .child(IconButton::new("files", Lucide::Files, tr("Files", "Fichiers")).pressed(true))
                            .child(IconButton::new("search", Lucide::Search, tr("Search", "Recherche")))
                            .child(IconButton::new("git", Lucide::GitBranch, "Git"))
                            .child(IconButton::new("remote", Lucide::Server, "Remote SSH")),
                    )
                    .child(div().flex_1().min_h_0().child(self.explorer.clone())),
            )
            .child(div().flex_1().min_w_0().h_full().child(self.editor.clone()))
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let folder = args.iter().find(|a| !a.starts_with("--")).cloned();
    let mut opens = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--open"
            && let Some(f) = it.next()
        {
            opens.push(f.clone());
        }
    }
    let split = args.iter().any(|a| a == "--split");
    let preview = args.iter().any(|a| a == "--preview");
    let diff = args.iter().any(|a| a == "--diff");

    gpui_kit::application().with_assets(gpui_kit::assets::AllAssets).run(move |cx| {
        gpui_kit::init(cx);
        inser_ui::fonts::load(cx);
        let paths = inser_ui::core::paths();
        inser_ui::appearance::init(paths.data_dir.as_ref().map(|d| d.join("appearance.json")), None, cx);
        inser_core::i18n::init(inser_ui::InserTheme::get(cx).appearance.language);
        if let Err(e) = inser_ui::core::CoreHandle::init(paths, cx) {
            eprintln!("{}", tr_format!("inser: backend unavailable ({e})", "inser : backend indisponible ({e})"));
            std::process::exit(1);
        }
        inser_ui::workspace::WorkspaceHandle::init(cx);
        cx.bind_keys([
            KeyBinding::new("ctrl-o", OpenFolder, None),
            KeyBinding::new("ctrl-s", Save, None),
            KeyBinding::new("ctrl-alt-s", SaveAll, None),
            KeyBinding::new("ctrl-w", CloseTab, None),
            KeyBinding::new("ctrl-k w", CloseGroup, None),
            KeyBinding::new("ctrl-\\", SplitRight, None),
            KeyBinding::new("ctrl-tab", NextTab, None),
            KeyBinding::new("ctrl-shift-tab", PreviousTab, None),
        ]);
        let startup = match &folder {
            Some(f) => Startup::OpenFolder(std::path::absolute(f).map(|p| p.to_string_lossy().into_owned()).unwrap_or(f.clone())),
            None => Startup::RestoreLast,
        };
        inser_editor::init_with(startup, cx);

        let bounds = Bounds::centered(None, size(px(1280.0), px(800.0)), cx);
        let options = WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..TitleBar::window_options() };
        gpui_kit::open_window(options, cx, |window, cx| {
            window.set_window_title(tr("Inser — editor", "Inser — éditeur"));
            let explorer = cx.new(|cx| Explorer::new(window, cx));
            let editor = cx.new(|cx| EditorArea::new(window, cx));
            cx.new(|_| Demo { explorer, editor })
        })
        .unwrap_or_else(|e| panic!("{}: {e:?}", tr("Could not open the window", "Ouverture de la fenêtre impossible")));
        cx.activate(true);

        // État piloté par la ligne de commande (captures d'écran) : une fois le dossier monté.
        if folder.is_some() && (!opens.is_empty() || split || preview || diff) {
            cx.spawn(async move |cx| {
                cx.background_executor().timer(Duration::from_millis(1500)).await;
                cx.update(|cx| {
                    let store = EditorHandle::get(cx);
                    let root = store.read(cx).folders.first().map(|f| f.path.clone());
                    let Some(root) = root else { return };
                    for rel in &opens {
                        let file = inser_ui::workspace::FileKey::local(inser_editor::paths::join_path(&root, rel));
                        store.update(cx, |s, cx| s.open_file(file, None, cx).detach());
                    }
                });
                cx.background_executor().timer(Duration::from_millis(800)).await;
                cx.update(|cx| {
                    let store = EditorHandle::get(cx);
                    store.update(cx, |s, cx| {
                        if preview && let Some(inser_editor::model::TabKey::File(f)) = s.g.active_tab().cloned() {
                            s.open_preview(f, true, cx);
                        } else if diff && let Some(inser_editor::model::TabKey::File(f)) = s.g.active_tab().cloned() {
                            // Diff de la copie de travail (action du contrat).
                            cx.defer(move |cx| {
                                if let Some(w) = cx.active_window() {
                                    w.update(cx, |_, window, cx| {
                                        window.dispatch_action(Box::new(inser_ui::actions::OpenDiff { file: f, staged: false, section: None, repo: None, orig_path: None, added: false, deleted: false }), cx)
                                    })
                                    .ok();
                                }
                            });
                        } else if split {
                            let g = s.g.active;
                            s.split(g, inser_editor::layout::tree::Edge::Right, cx);
                        }
                    });
                });
            })
            .detach();
        }
    });
}
