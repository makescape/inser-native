//! Le fil d'une session du harness simulé, seul dans une fenêtre (volet et colonne de revue).
//!
//! ```text
//! INSER_DATA_DIR=<dossier temporaire> INSER_HARNESS=mock cargo run -p inser-agents-ui --example thread
//! ```
//!
//! Options (aucune entrée simulée : l'état se choisit ici) :
//! - `--task <id>` : la session montrée (par défaut, la première qui attend une approbation, sinon
//!   la première de la liste) ;
//! - `--theme graphite|light|dark|bordeaux` ;
//! - `--tab files|changes|terminal|side|new|agents|mission|none` : l'onglet de revue à droite
//!   (`none` par défaut) ;
//! - `--list` : écrit les sessions connues sur la sortie standard ;
//! - `--say <markdown>` : ajoute une réponse de l'agent au fil (`\n` : saut de ligne), pour voir un
//!   rendu (image non affichée, lien…) ;
//! - `--find <recherche>` : ouvre la recherche (Ctrl+F) sur ce texte ; `--find-next <n>` avance de
//!   n occurrences ;
//! - `--card <fichier.json>` : pose une carte d'approbation (un objet ou un tableau, au format de
//!   l'événement `card` du harness) sur la session montrée, pour voir son rendu ; une carte
//!   `bash.*` met le store en Bash, comme le daemon qui l'enverrait.

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyView, AppContext, Bounds, Context, Entity, IntoElement, ParentElement, Render, SharedString, Styled, Window,
    WindowBounds, WindowOptions, div, px, size,
};
use inser_agents::derive::display_state;
use inser_agents::store::AgentsStore;
use inser_agents_ui::review::{AgentsTab, CodeLines, FilesTab, MissionTab, NewTab, SideChat, TaskTerminal};
use inser_agents_ui::thread::ThreadView;
use inser_agents_ui::widgets::{Toaster, status};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt;
use inser_ui::metrics::GAP;
use inser_ui::primitives::{chassis, panel};

/// Les cartes de `--card`, ou la sortie avec la raison : un fichier illisible ne montre rien.
fn cards_arg() -> Vec<inser_agents::harness::Card> {
    let Some(path) = arg("--card") else { return Vec::new() };
    let parsed = std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|text| {
        let value: serde_json::Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        let list = if value.is_array() { value } else { serde_json::Value::Array(vec![value]) };
        serde_json::from_value(list).map_err(|e| e.to_string())
    });
    parsed.unwrap_or_else(|e| {
        eprintln!("{}", tr_format!("thread: unreadable card file {path} ({e})", "thread : fichier de carte illisible {path} ({e})"));
        std::process::exit(2);
    })
}

fn arg(name: &str) -> Option<String> {
    let mut args = std::env::args();
    while let Some(a) = args.next() {
        if a == name {
            return args.next();
        }
    }
    None
}

struct Demo {
    store: Entity<AgentsStore>,
    wanted: Option<String>,
    tab: String,
    thread: Option<Entity<ThreadView>>,
    side: Option<AnyView>,
    toaster: Entity<Toaster>,
    listed: bool,
}

impl Demo {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        cx.observe_in(&store, window, |this, _, window, cx| this.pick(window, cx)).detach();
        store.update(cx, |s, cx| s.connect(cx)).detach();
        Self {
            store,
            wanted: arg("--task"),
            tab: arg("--tab").unwrap_or_else(|| "none".into()),
            thread: None,
            side: None,
            toaster: cx.new(|cx| Toaster::new(window, cx)),
            listed: false,
        }
    }

    /// La session montrée, dès que le harness a répondu.
    fn pick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.thread.is_some() {
            return;
        }
        let s = self.store.read(cx);
        if s.tasks.is_empty() {
            return;
        }
        if std::env::args().any(|a| a == "--list") && !self.listed {
            self.listed = true;
            for (id, t) in &s.tasks {
                println!("{id}\t{:?}\t{}", t.state, s.title_of(id));
            }
        }
        let asking = |id: &str| s.cards.values().any(|c| c.task_id == id);
        let id = self
            .wanted
            .clone()
            .filter(|w| s.tasks.contains_key(w))
            .or_else(|| s.tasks.keys().find(|id| asking(id)).cloned())
            .or_else(|| s.tasks.keys().next().cloned());
        let Some(id) = id else { return };
        let task: SharedString = id.clone().into();
        let thread = cx.new(|cx| ThreadView::new(task.clone(), window, cx));
        self.thread = Some(thread.clone());
        let (say, find, cards) = (arg("--say"), arg("--find"), cards_arg());
        let next: usize = arg("--find-next").and_then(|n| n.parse().ok()).unwrap_or(0);
        if say.is_some() || find.is_some() || !cards.is_empty() {
            // Une fois le transcript chargé : la réponse ajoutée, puis la recherche.
            let store = self.store.clone();
            let id = id.clone();
            cx.spawn_in(window, async move |_, cx| {
                cx.background_executor().timer(std::time::Duration::from_millis(1500)).await;
                let _ = cx.update(|window, cx| {
                    if let Some(text) = say {
                        store.update(cx, |s, cx| {
                            let log = s.logs.entry(id.clone()).or_default();
                            let seq = log.entries.last().map_or(0, |e| e.seq) + 1;
                            log.entries.push(inser_agents::harness::Entry {
                                v: 1,
                                seq,
                                ts_ms: inser_agents::now_ms(),
                                turn: None,
                                role: inser_agents::harness::Role::Assistant,
                                message: None,
                                content: vec![inser_agents::harness::Block::text(text.replace("\\n", "\n"))],
                                origin: None,
                            });
                            cx.notify();
                        });
                    }
                    if !cards.is_empty() {
                        store.update(cx, |s, cx| {
                            s.bash |= cards.iter().any(|c| c.name.starts_with("bash."));
                            for mut card in cards {
                                card.task_id = id.clone();
                                s.cards.insert(card.id.clone(), card);
                            }
                            cx.notify();
                        });
                    }
                    if let Some(query) = find {
                        thread.update(cx, |t, cx| t.open_find(window, cx));
                        if let Some(bar) = thread.read(cx).find_bar().cloned() {
                            bar.update(cx, |b, cx| {
                                b.set_query(&query, window, cx);
                                for _ in 0..next {
                                    b.step(1, cx);
                                }
                            });
                        }
                    }
                });
            })
            .detach();
        }
        self.side = match self.tab.as_str() {
            "files" => Some(cx.new(|cx| FilesTab::new(task.clone(), window, cx)).into()),
            "side" => Some(cx.new(|cx| SideChat::new(task.clone(), window, cx)).into()),
            "new" => Some(cx.new(|cx| NewTab::new(task.clone(), window, cx)).into()),
            "agents" => Some(cx.new(|cx| AgentsTab::new(task.clone(), None, window, cx)).into()),
            "mission" => Some(cx.new(|cx| MissionTab::new(task.clone(), None, window, cx)).into()),
            "terminal" => Some(cx.new(|cx| TaskTerminal::new(task.clone(), 1, window, cx)).into()),
            "changes" => {
                // Le diff du premier fichier changé (le `Diff` du panneau de contexte).
                self.store.update(cx, |s, cx| s.load_changes(&id, cx)).detach();
                let lines = cx.new(|cx| CodeLines::new(Vec::new(), "Diff", window, cx));
                let store = self.store.clone();
                let (task_id, view) = (id.clone(), lines.clone());
                cx.observe(&store, move |_, store, cx| {
                    let file = store.read(cx).changes.get(&task_id).and_then(|c| c.data()).and_then(|d| d.files.first().cloned());
                    if let Some(file) = file {
                        let rows = inser_agents_ui::review::code_lines::diff_rows(&file, cx);
                        if view.read(cx).len() != rows.len() {
                            view.update(cx, |v, cx| v.set_rows(rows, tr_format!("Diff for {}", "Diff de {}", file.path), cx));
                        }
                    }
                })
                .detach();
                Some(lines.into())
            }
            _ => None,
        };
        cx.notify();
    }
}

impl Render for Demo {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let header = self.thread.as_ref().map(|thread| {
            let id = thread.read(cx).task_id().clone();
            let s = self.store.read(cx);
            let task = s.tasks.get(id.as_ref());
            let title = s.title_of(&id);
            let asking = s.cards.values().any(|c| c.task_id == id.as_ref());
            let state = task.map(|t| display_state(t.state, asking));
            let repo = task.map(|t| inser_agents::derive::repo_name(&t.repo)).unwrap_or_default();
            // En-tête d'un volet (SessionPanes) : pastille d'état, projet › titre.
            div()
                .flex()
                .flex_none()
                .h(px(38.0))
                .items_center()
                .gap(px(8.0))
                .pl(px(12.0))
                .pr(px(8.0))
                .text_color(t.fg_muted)
                .when_some(state, |d, st| d.child(div().size(px(7.0)).rounded_full().bg(status(st, cx).color)))
                .child(repo)
                .child(div().text_color(t.fg_faint).child("›"))
                .child(div().truncate().text_color(t.fg).child(title))
        });
        chassis(cx)
            .relative()
            .size_full()
            .p(px(GAP))
            .flex()
            .gap(px(GAP))
            .text_color(t.fg)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .rounded(px(10.0))
                    .border_1()
                    .border_color(t.hairline)
                    .bg(t.thread)
                    .children(header)
                    .child(match &self.thread {
                        Some(thread) => div().flex().flex_col().flex_1().min_h_0().min_w_0().w_full().child(thread.clone()),
                        None => div().flex_1().flex().items_center().justify_center().text_color(t.fg_faint).child(tr("Connecting to the harness…", "Connexion au harness…")),
                    }),
            )
            .when_some(self.side.clone(), |d, side| d.child(panel(cx).w(px(420.0)).flex_none().child(side)))
            .child(self.toaster.clone())
    }
}

fn main() {
    gpui_kit::application().with_assets(gpui_kit::assets::AllAssets).run(|cx| {
        gpui_kit::init(cx);
        inser_ui::fonts::load(cx);
        let paths = inser_ui::core::paths();
        inser_ui::appearance::init(paths.data_dir.as_ref().map(|d| d.join("appearance.json")), None, cx);
        inser_core::i18n::init(inser_ui::InserTheme::get(cx).appearance.language);
        if let Some(theme) = arg("--theme") {
            use inser_ui::tokens::ThemeChoice;
            let choice = match theme.as_str() {
                "light" => ThemeChoice::Light,
                "dark" => ThemeChoice::Dark,
                "bordeaux" => ThemeChoice::Bordeaux,
                _ => ThemeChoice::Graphite,
            };
            inser_ui::appearance::set(cx, |a| a.theme = choice);
        }
        if let Err(e) = inser_ui::core::CoreHandle::init(paths, cx) {
            eprintln!("{}", tr_format!("thread: backend unavailable ({e})", "thread : backend indisponible ({e})"));
            std::process::exit(1);
        }
        inser_ui::workspace::WorkspaceHandle::init(cx);
        inser_terminal::init(cx);
        inser_agents::init(cx);
        inser_agents_ui::init(cx);

        let bounds = Bounds::centered(None, size(px(1180.0), px(820.0)), cx);
        let options = WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() };
        gpui_kit::open_window(options, cx, |window, cx| {
            window.set_window_title(tr("Inser — thread (example)", "Inser — fil (exemple)"));
            cx.new(|cx| Demo::new(window, cx))
        })
        .unwrap_or_else(|e| panic!("{}: {e:?}", tr("Could not open the window", "Ouverture de la fenêtre impossible")));
        cx.activate(true);
    });
}
