//! Exemple autonome : un éditeur de code sur le fichier passé en argument, branché sur le
//! LSP par le hook `buffer_opened`, avec « Problèmes » / « Références » dessous et la barre
//! d'état (serveur, compteurs, message).
//!
//! ```text
//! INSER_DATA_DIR=<dossier temporaire> cargo run -p inser-lsp --example lsp -- <fichier> [racine]
//! ```
//!
//! Pour une capture sans toucher au clavier ni à la souris : `--at LIGNE:COL` place le
//! curseur et `--do references|definition|hover|format|rename=NOM` lance la commande dès que
//! le serveur est prêt.
//!
//! Sans racine, c'est le dossier le plus proche qui contient `Cargo.toml`, `package.json`,
//! `tsconfig.json`, `pyproject.toml`, `go.mod` ou `.git`, sinon le dossier du fichier.

use std::path::{Path, PathBuf};

use gpui_kit::component::TitleBar;
use gpui_kit::component::highlighter::Language;
use gpui_kit::component::input::{Editor, EditorState, InputEvent, Position};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyView, AppContext, Focusable, Bounds, Context, Entity, InteractiveElement, IntoElement, KeyBinding, ParentElement,
    Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, WindowBounds, WindowOptions, div,
    px, size,
};
use inser_lsp::{LspNotice, LspStatus, ProblemCounts, ProblemsView, ReferencesView};
use inser_ui::actions::{OpenFile, Save, ShowProblems, ShowReferences};
use inser_ui::hooks::Hooks;
use inser_ui::primitives::{chassis, count_badge, panel, panel_header};
use inser_ui::workspace::{Cursor, FileKey, Folder, FolderStatus, WorkspaceHandle};
use inser_ui::TokensExt;
use inser_ui::typography::{self, Typography as _};

const MARKERS: &[&str] = &["Cargo.toml", "package.json", "tsconfig.json", "pyproject.toml", "go.mod", ".git"];

fn find_root(file: &Path) -> PathBuf {
    let parent = file.parent().map(Path::to_path_buf).unwrap_or_default();
    parent
        .ancestors()
        .find(|dir| MARKERS.iter().any(|m| dir.join(m).exists()))
        .map(Path::to_path_buf)
        .unwrap_or(parent)
}

fn language_of(path: &str) -> String {
    let ext = Path::new(path).extension().and_then(|e| e.to_str()).unwrap_or("");
    Language::from_str(ext).name().to_string()
}

#[derive(Clone, Copy, PartialEq)]
enum Bottom {
    Problems,
    References,
}

struct Demo {
    editor: Entity<EditorState>,
    file: FileKey,
    bottom: Bottom,
    problems: AnyView,
    references: AnyView,
    status: AnyView,
    counts: AnyView,
    notice: AnyView,
    _subscriptions: Vec<Subscription>,
    _script: gpui_kit::Task<()>,
}

/// Commande lancée au démarrage (`--at`, `--do`).
#[derive(Clone, Default)]
struct Script {
    at: Option<(u32, u32)>,
    action: Option<String>,
}

impl Demo {
    fn new(file: FileKey, script: Script, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let text = std::fs::read_to_string(&file.path).unwrap_or_default();
        let language = language_of(&file.path);
        let editor = cx.new(|cx| {
            EditorState::new(window, cx).language(language.clone()).line_number(true).indent_guides(true).default_value(text)
        });
        let subscriptions = vec![
            cx.subscribe_in(&editor, window, |this, editor, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    let file = this.file.clone();
                    WorkspaceHandle::get(cx).update(cx, |ws, cx| ws.set_dirty(vec![file], cx));
                }
                let pos = editor.read(cx).cursor_position();
                let cursor = Cursor { line: pos.line + 1, col: pos.character + 1 };
                WorkspaceHandle::get(cx).update(cx, |ws, cx| ws.set_cursor(Some(cursor), cx));
            }),
        ];
        WorkspaceHandle::get(cx).update(cx, |ws, cx| ws.set_active_file(Some(file.clone()), Some(language), cx));
        Hooks::buffer_opened(&editor, &file, window, cx);
        let focus = editor.focus_handle(cx);
        window.defer(cx, move |window, cx| focus.focus(window, cx));
        Self {
            editor,
            file,
            bottom: Bottom::Problems,
            problems: ProblemsView::new(window, cx).into(),
            references: ReferencesView::new(window, cx).into(),
            status: LspStatus::new(window, cx).into(),
            counts: ProblemCounts::new(window, cx).into(),
            notice: LspNotice::new(window, cx).into(),
            _subscriptions: subscriptions,
            _script: Self::run_script(script, window, cx),
        }
    }

    /// Attend un serveur prêt, place le curseur et lance la commande demandée.
    fn run_script(script: Script, window: &mut Window, cx: &mut Context<Self>) -> gpui_kit::Task<()> {
        if script.at.is_none() && script.action.is_none() {
            return gpui_kit::Task::ready(());
        }
        cx.spawn_in(window, async move |this, cx| {
            for _ in 0..240 {
                cx.background_executor().timer(std::time::Duration::from_millis(500)).await;
                let ready = cx
                    .update(|_, cx| {
                        inser_lsp::LspStore::global(cx).is_some_and(|s| {
                            let s = &s.read(cx).state;
                            s.servers.values().any(|v| matches!(v, inser_lsp::state::ServerStatus::Ready { .. }))
                                && !s.problems.is_empty()
                        })
                    })
                    .unwrap_or(false);
                if ready {
                    break;
                }
            }
            let _ = this.update_in(cx, |this, window, cx| {
                if let Some((line, col)) = script.at {
                    let position = Position::new(line.saturating_sub(1), col.saturating_sub(1));
                    this.editor.update(cx, |state, cx| state.set_cursor_position(position, window, cx));
                }
                match script.action.as_deref() {
                    Some("references") => inser_lsp::session::find_references(cx),
                    Some("definition") => inser_lsp::session::go_to_definition(cx),
                    Some("format") => inser_lsp::session::format_document(cx),
                    Some("hover") => this.editor.update(cx, |state, cx| state.show_hover(window, cx)),
                    Some(other) if other.starts_with("rename=") => {
                        let offset = this.editor.read(cx).cursor();
                        inser_lsp::session::rename_to(other["rename=".len()..].to_string(), offset, cx)
                    }
                    _ => {}
                }
            });
        })
    }

    /// `OpenFile` : le même fichier, ou un autre chargé dans l'éditeur, puis le curseur.
    fn open_file(&mut self, action: &OpenFile, window: &mut Window, cx: &mut Context<Self>) {
        if action.file != self.file {
            let Ok(text) = std::fs::read_to_string(&action.file.path) else { return };
            Hooks::buffer_closed(&self.file, cx);
            self.file = action.file.clone();
            let language = language_of(&self.file.path);
            self.editor.update(cx, |state, cx| {
                state.set_highlighter(language.clone(), cx);
                state.set_value(text, window, cx);
            });
            WorkspaceHandle::get(cx).update(cx, |ws, cx| {
                ws.set_active_file(Some(action.file.clone()), Some(language), cx);
                ws.set_dirty(vec![], cx);
            });
            Hooks::buffer_opened(&self.editor, &self.file, window, cx);
        }
        let position = Position::new(action.line.unwrap_or(1).saturating_sub(1), action.col.unwrap_or(1).saturating_sub(1));
        self.editor.update(cx, |state, cx| {
            state.set_cursor_position(position, window, cx);
            state.focus(window, cx);
        });
    }

    fn save(&mut self, _: &Save, _: &mut Window, cx: &mut Context<Self>) {
        let text = self.editor.read(cx).value().to_string();
        if std::fs::write(&self.file.path, text).is_ok() {
            WorkspaceHandle::get(cx).update(cx, |ws, cx| ws.set_dirty(vec![], cx));
        }
    }

    fn tab(&self, id: &'static str, label: &'static str, which: Bottom, count: Option<usize>, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let active = self.bottom == which;
        div()
            .id(id)
            .role(gpui_kit::Role::Tab)
            .aria_label(label)
            .aria_selected(active)
            .flex()
            .items_center()
            .gap(px(6.0))
            .h(px(24.0))
            .px(px(8.0))
            .rounded(px(6.0))
            .text_role(typography::TAB, cx)
            .cursor_pointer()
            .text_color(if active { t.fg } else { t.fg_muted })
            .when(active, |d| d.bg(t.panel_active))
            .hover(move |s| s.bg(t.panel_hover))
            .child(label)
            .when_some(count, |d, n| d.child(count_badge(n, cx)))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.bottom = which;
                cx.notify();
            }))
    }
}

impl Render for Demo {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let ws = WorkspaceHandle::get(cx).read(cx);
        let (errors, warnings) = ws.problems;
        let cursor = ws.cursor.unwrap_or_default();
        let language = ws.language.clone().unwrap_or_default();
        let title = SharedString::from(self.file.name().to_string());
        let body = match self.bottom {
            Bottom::Problems => self.problems.clone(),
            Bottom::References => self.references.clone(),
        };
        let references_title = ReferencesView::title(cx);
        chassis(cx)
            .size_full()
            .flex()
            .flex_col()
            .on_action(cx.listener(|this, a: &OpenFile, window, cx| this.open_file(a, window, cx)))
            .on_action(cx.listener(Self::save))
            .on_action(cx.listener(|this, _: &ShowProblems, _, cx| {
                this.bottom = Bottom::Problems;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ShowReferences, _, cx| {
                this.bottom = Bottom::References;
                cx.notify();
            }))
            .child(TitleBar::new().child(div().text_size(typography::scaled(typography::size::XS, cx)).text_color(t.fg_muted).child(title)))
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .px(px(6.0))
                    .min_h_0()
                    .child(panel(cx).flex_1().min_h_0().child(Editor::new(&self.editor).bordered(false).h_full()))
                    .child(
                        panel(cx)
                            .h(px(240.0))
                            .flex_none()
                            .child(
                                panel_header(cx)
                                    .child(self.tab("tab-problems", ProblemsView::tab_label(), Bottom::Problems, Some(errors + warnings), cx))
                                    .child(self.tab("tab-references", ReferencesView::tab_label(), Bottom::References, None, cx))
                                    .when_some(references_title.filter(|_| self.bottom == Bottom::References), |d, title| {
                                        d.child(div().ml(px(8.0)).text_size(typography::scaled(typography::size::XS, cx)).text_color(t.fg_muted).child(title))
                                    }),
                            )
                            .child(div().flex_1().min_h_0().child(body)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(px(inser_ui::metrics::STATUS_BAR))
                    .px(px(10.0))
                    .gap(px(12.0))
                    .text_size(typography::scaled(typography::size::XS, cx))
                    .text_color(t.fg_muted)
                    .child(self.counts.clone())
                    .child(self.notice.clone())
                    .child(div().flex_1())
                    .child(self.status.clone())
                    .child(SharedString::from(format!("Ln {}, Col {}", cursor.line, cursor.col)))
                    .child("UTF-8")
                    .child(SharedString::from(language)),
            )
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let Some(file) = args.next() else {
        eprintln!("{}", inser_core::i18n::tr("Usage: lsp <file> [root]", "usage : lsp <fichier> [racine]"));
        std::process::exit(2);
    };
    let file = std::fs::canonicalize(&file).unwrap_or_else(|_| PathBuf::from(&file));
    // Pas de préfixe `\\?\` : le chemin tel que l'utilisateur le voit.
    let clean = |p: PathBuf| PathBuf::from(p.to_string_lossy().trim_start_matches(r"\\?\").to_string());
    let file = clean(file);
    let mut script = Script::default();
    let mut rest = Vec::new();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--at" => {
                script.at = args.next().and_then(|v| {
                    let (l, c) = v.split_once(':')?;
                    Some((l.parse().ok()?, c.parse().ok()?))
                })
            }
            "--do" => script.action = args.next(),
            _ => rest.push(arg),
        }
    }
    let mut args = rest.into_iter();
    let root = args.next().map(PathBuf::from).map(|r| clean(std::fs::canonicalize(&r).unwrap_or(r))).unwrap_or_else(|| find_root(&file));

    gpui_kit::application().with_assets(gpui_kit::assets::AllAssets).run(move |cx| {
        gpui_kit::init(cx);
        inser_ui::fonts::load(cx);
        let paths = inser_ui::core::paths();
        inser_ui::appearance::init(None, None, cx);
        if let Err(e) = inser_ui::core::CoreHandle::init(paths, cx) {
            eprintln!("{}", inser_core::tr_format!("inser backend unavailable ({e})", "inser : backend indisponible ({e})"));
            std::process::exit(1);
        }
        inser_ui::workspace::WorkspaceHandle::init(cx);
        let root_path = root.to_string_lossy().to_string();
        let folder = Folder {
            id: 1,
            name: inser_lsp::paths::base_name(&root_path).to_string(),
            root: FileKey::local(root_path),
            status: FolderStatus::Mounted,
            remote: None,
            error: None,
        };
        WorkspaceHandle::get(cx).update(cx, |ws, cx| ws.set_folders(vec![folder], cx));
        inser_lsp::init(cx);
        cx.bind_keys([KeyBinding::new("ctrl-s", Save, None), KeyBinding::new("ctrl-shift-m", ShowProblems, None)]);

        let file = FileKey::local(file.to_string_lossy().to_string());
        let bounds = Bounds::centered(None, size(px(1100.0), px(780.0)), cx);
        let options = WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..TitleBar::window_options() };
        gpui_kit::open_window(options, cx, |window, cx| {
            window.set_window_title("Inser — LSP");
            cx.new(|cx| Demo::new(file, script, window, cx))
        })
        .unwrap_or_else(|e| panic!("{}: {e:?}", inser_core::i18n::tr("Could not open the window", "Ouverture de la fenêtre impossible")));
        cx.activate(true);
    });
}
