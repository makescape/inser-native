//! Exemple autonome : ouvre le dossier donné en argument (ou le dossier courant) dans le
//! workspace, et montre Recherche et Git côte à côte, la branche en barre d'état et la
//! consommation en barre de titre. Ctrl+Maj+P / Ctrl+P / Ctrl+G ouvrent la palette ;
//! Ctrl+, ouvre les réglages.
//!
//! `INSER_DATA_DIR=<dossier temporaire> cargo run -p inser-workbench --example workbench -- <dossier>`
//! (`--settings` : la page des réglages à la place de Git ; `--palette=TEXTE` : palette ouverte ;
//! `--search=TEXTE` : recherche lancée.)

use gpui_kit::component::TitleBar;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyView, AppContext, Bounds, Context, DismissEvent, Entity, FocusHandle, InteractiveElement, IntoElement,
    KeyBinding, ParentElement, Render, Styled, Window, WindowBounds, WindowOptions, div, px, size,
};
use inser_ui::TokensExt;
use inser_ui::typography::{self, Typography as _};
use inser_ui::actions::*;
use inser_ui::metrics::{GAP, STATUS_BAR, TITLE_BAR};
use inser_ui::primitives::{Lucide, chassis, panel, panel_header};
use inser_ui::workspace::{FileKey, Folder, FolderStatus, WorkspaceHandle};
use inser_workbench::git::GitHandle;
use inser_workbench::{AppUsage, EditorSettings, GitPanel, Search, git_status_item};

struct Demo {
    search: AnyView,
    git: AnyView,
    settings: Option<Entity<EditorSettings>>,
    usage: Entity<AppUsage>,
    last_action: String,
    focus: FocusHandle,
}

impl Demo {
    fn new(show_settings: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| Search::new(window, cx)).into();
        let git = cx.new(|cx| GitPanel::new(window, cx)).into();
        let usage = cx.new(AppUsage::new);
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let git_model = GitHandle::get(cx);
        cx.observe(&git_model, |_, _, cx| cx.notify()).detach();
        let mut this = Self { search, git, settings: None, usage, last_action: String::new(), focus };
        if show_settings {
            this.open_settings(window, cx);
        }
        this
    }

    fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let page = cx.new(|cx| EditorSettings::new(window, cx));
        if std::env::args().any(|a| a == "--section=editor") {
            page.update(cx, |p, cx| p.go_to(inser_workbench::settings::SectionId::Editor, window, cx));
        }
        cx.subscribe(&page, |this, _, _: &DismissEvent, cx| {
            this.settings = None;
            cx.notify();
        })
        .detach();
        self.settings = Some(page);
        cx.notify();
    }

    fn note(&mut self, text: String, cx: &mut Context<Self>) {
        self.last_action = text;
        cx.notify();
    }
}

impl Render for Demo {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let side = |title: &'static str, icon: Lucide, view: AnyView, cx: &mut Context<Self>| {
            panel(cx)
                .w(px(340.0))
                .h_full()
                .child(
                    panel_header(cx)
                        .child(gpui_kit::component::Icon::new(icon).text_color(t.fg_muted))
                        .child(div().text_color(t.fg).child(title)),
                )
                .child(div().flex_1().min_h_0().child(view))
        };
        let right: AnyView = match &self.settings {
            Some(s) => s.clone().into(),
            None => self.git.clone(),
        };
        chassis(cx)
            .id("demo")
            .key_context("Shell")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .text_role(typography::BODY, cx)
            .on_action(cx.listener(|this, a: &OpenFile, _, cx| {
                this.note(format!("OpenFile {} : {:?}:{:?} → {:?}:{:?}", a.file.path, a.line, a.col, a.end_line, a.end_col), cx)
            }))
            .on_action(cx.listener(|this, a: &OpenDiff, _, cx| {
                this.note(format!("OpenDiff {} (indexé : {}, section : {:?})", a.file.path, a.staged, a.section), cx)
            }))
            .on_action(cx.listener(|this, _: &OpenSettings, window, cx| this.open_settings(window, cx)))
            .on_action(cx.listener(|this, _: &ShowGit, _, cx| {
                this.settings = None;
                this.note("ShowGit".into(), cx)
            }))
            .on_action(cx.listener(|this, _: &ToggleSidebar, _, cx| this.note("ToggleSidebar".into(), cx)))
            .on_action(cx.listener(|this, _: &FindInFiles, _, cx| this.note("FindInFiles".into(), cx)))
            .child(
                TitleBar::new().h(px(TITLE_BAR)).bg(gpui_kit::transparent_black()).border_0().child(
                    div()
                        .flex()
                        .flex_1()
                        .items_center()
                        .px(px(12.0))
                        .gap(px(12.0))
                        .child(div().text_color(t.fg).child("Inser — workbench"))
                        .child(div().flex_1())
                        .child(self.usage.clone()),
                ),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .px(px(GAP))
                    .gap(px(GAP))
                    .child(side("Recherche", Lucide::Search, self.search.clone(), cx))
                    .child(panel(cx).flex_1().h_full().when(self.settings.is_none(), |d| d.w(px(340.0)).flex_none()).child(right))
                    .when(self.settings.is_none(), |d| {
                        d.child(
                            panel(cx).flex_1().h_full().p(px(16.0)).text_color(t.fg_muted).child(
                                "Ctrl+Maj+P : commandes · Ctrl+P : fichiers · Ctrl+G : ligne · Ctrl+, : réglages",
                            ),
                        )
                    }),
            )
            .child(
                div()
                    .h(px(STATUS_BAR))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(12.0))
                    .px(px(10.0))
                    .text_size(typography::scaled(typography::size::XS, cx))
                    .text_color(t.fg_muted)
                    .children(git_status_item(cx))
                    .child(div().flex_1().min_w_0().truncate().child(self.last_action.clone())),
            )
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let show_settings = args.iter().any(|a| a == "--settings");
    // `--palette=TEXTE` : palette ouverte sur ce texte (« > » commandes, « : » ligne).
    let open_palette: Option<String> = args.iter().find_map(|a| a.strip_prefix("--palette=").map(str::to_string));
    // `--search=TEXTE` : recherche lancée.
    let search: Option<String> = args.iter().find_map(|a| a.strip_prefix("--search=").map(str::to_string));
    let folder = args
        .iter()
        .find(|a| !a.starts_with("--"))
        .cloned()
        .or_else(|| std::env::current_dir().ok().map(|p| p.display().to_string()))
        .unwrap_or_else(|| ".".into());
    let folder = std::fs::canonicalize(&folder)
        .map(|p| p.display().to_string().trim_start_matches(r"\\?\").to_string())
        .unwrap_or(folder);

    gpui_kit::application().with_assets(gpui_kit::assets::AllAssets).run(move |cx| {
        gpui_kit::init(cx);
        inser_ui::fonts::load(cx);
        let paths = inser_ui::core::paths();
        inser_ui::appearance::init(paths.data_dir.as_ref().map(|d| d.join("appearance.json")), None, cx);
        if let Err(e) = inser_ui::core::CoreHandle::init(paths, cx) {
            eprintln!("backend indisponible ({e})");
            std::process::exit(1);
        }
        inser_ui::workspace::WorkspaceHandle::init(cx);
        cx.bind_keys([
            KeyBinding::new("ctrl-shift-p", CommandPalette, None),
            KeyBinding::new("ctrl-p", QuickOpen, None),
            KeyBinding::new("ctrl-,", OpenSettings, None),
            KeyBinding::new("ctrl-b", ToggleSidebar, None),
            KeyBinding::new("ctrl-shift-g", ShowGit, None),
            KeyBinding::new("ctrl-shift-f", FindInFiles, None),
        ]);
        inser_workbench::init(cx);

        // Le dossier, monté d'office (le propriétaire réel du workspace est inser-editor).
        let name = inser_workbench::paths::base_name(&folder).to_string();
        let ws = WorkspaceHandle::get(cx);
        ws.update(cx, |w, cx| {
            w.set_folders(
                vec![Folder {
                    id: 1,
                    root: FileKey::local(folder.clone()),
                    name,
                    status: FolderStatus::Mounted,
                    remote: None,
                    error: None,
                }],
                cx,
            )
        });

        let bounds = Bounds::centered(None, size(px(1280.0), px(820.0)), cx);
        let options = WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..TitleBar::window_options() };
        let handle = gpui_kit::open_window(options, cx, |window, cx| {
            window.set_window_title("Inser — workbench");
            cx.new(|cx| Demo::new(show_settings, window, cx))
        })
        .expect("ouverture de la fenêtre");
        cx.activate(true);
        if let Some(q) = search {
            let model = inser_workbench::search::SearchHandle::get(cx);
            model.update(cx, |m, cx| m.set_query(q, true, cx));
        }
        if let Some(text) = open_palette {
            let window = Some(handle.0);
            cx.spawn(async move |cx| {
                // Après le premier rendu : la palette lit les commandes disponibles.
                cx.background_executor().timer(std::time::Duration::from_millis(800)).await;
                if let Some(w) = window {
                    let _ = w.update(cx, |_, window, cx| inser_workbench::palette::open(&text, window, cx));
                }
            })
            .detach();
        }
    });
}
