//! Page « Nouvel onglet » de la colonne de droite (`review/NewTab.tsx`, lot 4, V4, AC-4.1 ;
//! Codescape `home_view`) : en haut une recherche dans les fichiers de la session (lue par
//! termorcharness à chaque nouvelle recherche), dessous les tuiles des outils. Une tuile ouvre son
//! outil à la place de la page. Logique : `inser_agents::review::home`.
//!
//! Sans session (`task_id` vide, `NO_SESSION`) : la recherche est désactivée et les tuiles des
//! outils qui ont besoin d'une session (`Tool::needs_session`) sont grisées et inertes ; les autres
//! ouvrent l'état vide de leur outil.
//!
//! US26 : la tuile « Appareils » ([`DEVICES_TILE_ID`]) n'apparaît qu'avec un service
//! d'appareils installé, grisée sans session.

use gpui_kit::base::Button;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AppContext as _, Bounds, Context, Entity, Focusable as _, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render,
    Pixels, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Subscription, Task, Window, canvas, div, px,
};
use inser_agents::harness::harness_client;
use inser_agents::review::home::{TOOLS, Tool, Walked, search_files, walk_task_files};
use inser_agents::review::links::FileTarget;
use inser_agents::review::open::open_file_link;
use inser_agents::review::tabs::{NO_SESSION, ReviewTab, ReviewTabs};
use inser_agents::review::terminals::LocalTerminal;
use inser_agents::store::AgentsStore;
use inser_core::i18n::tr;
use inser_ui::primitives::{Lucide, focus_ring};
use inser_ui::TokensExt;
use inser_ui::typography::{self, Typography as _, size};

use super::ui::spinning;

/// La lecture des fichiers pour la recherche.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WalkState {
    Idle,
    Loading,
    Ready(Walked),
    Error(String),
}

/// Tuiles : largeur minimale et interstice (`grid-cols-[repeat(auto-fill,minmax(140px,1fr))] gap-2.5`).
pub const TILE_MIN: f32 = 140.0;
pub const TILE_GAP: f32 = 10.0;

/// Colonnes d'une grille `auto-fill` de tuiles d'au moins `TILE_MIN` dans `width` px (au moins une).
pub fn tile_columns(width: f32) -> u16 {
    (((width + TILE_GAP) / (TILE_MIN + TILE_GAP)).floor() as u16).max(1)
}

/// Identifiants historiques des tuiles, stables quelle que soit la langue.
fn tool_id(tool: Tool) -> &'static str {
    match tool {
        Tool::Terminal => "home-tool-Terminal",
        Tool::Files => "home-tool-Fichiers",
        Tool::Changes => "home-tool-Changements",
        Tool::Side => "home-tool-Chat latéral",
        Tool::Agents => "home-tool-Agents",
        Tool::Mission => "home-tool-Mission",
    }
}

/// US26 : la tuile « Appareils » (identifiant stable quelle que soit la langue).
pub const DEVICES_TILE_ID: &str = "home-tool-Devices";

/// Le nom de la tuile et de l'onglet Appareils.
pub fn devices_label() -> &'static str {
    tr("Devices", "Appareils")
}

/// L'icône d'une tuile.
pub fn tool_icon(tool: Tool) -> Lucide {
    match tool {
        Tool::Terminal => Lucide::SquareTerminal,
        Tool::Files => Lucide::Files,
        Tool::Changes => Lucide::GitCompare,
        Tool::Side => Lucide::MessagesSquare,
        Tool::Agents => Lucide::Bot,
        Tool::Mission => Lucide::ListChecks,
    }
}

/// L'onglet qu'ouvre une tuile (le terminal, lui, en crée un).
pub fn tool_tab(tool: Tool) -> Option<ReviewTab> {
    match tool {
        Tool::Terminal => None,
        Tool::Files => Some(ReviewTab::Files),
        Tool::Changes => Some(ReviewTab::Changes),
        Tool::Side => Some(ReviewTab::Side),
        Tool::Agents => Some(ReviewTab::Agents { agent: None, turn: None }),
        Tool::Mission => Some(ReviewTab::Mission { call: None, turn: None }),
    }
}

/// Une tuile qu'on peut ouvrir : toutes avec une session ; sans session, celles dont l'outil
/// n'en a pas besoin.
pub fn tool_enabled(tool: Tool, has_session: bool) -> bool {
    has_session || !tool.needs_session()
}

/// Le texte du champ de recherche vide.
pub fn search_placeholder(has_session: bool) -> &'static str {
    if has_session { tr("Search session files", "Rechercher des fichiers de la session") } else { tr("Start a session to search its files", "Démarrez une session pour rechercher dans ses fichiers") }
}

/// Le résultat choisi après ↓/↑ (en boucle) ; `hits` : leur nombre.
pub fn step_hit(at: usize, hits: usize, down: bool) -> usize {
    if hits == 0 {
        return 0;
    }
    if down { (at + 1) % hits } else { (at + hits - 1) % hits }
}

pub struct NewTab {
    task_id: SharedString,
    input: Entity<InputState>,
    first_tool: gpui_kit::FocusHandle,
    walked: WalkState,
    chosen: usize,
    results: ScrollHandle,
    /// Une recherche en cours (champ non vide) : la lecture n'est relancée qu'à la suivante.
    searching: bool,
    walk: Option<Task<()>>,
    /// Colonnes de la grille des tuiles, d'après la largeur mesurée au rendu précédent.
    columns: u16,
    _subs: Vec<Subscription>,
}

impl NewTab {
    pub fn new(task_id: impl Into<SharedString>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let task_id: SharedString = task_id.into();
        let has_session = task_id.as_ref() != NO_SESSION;
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(search_placeholder(has_session)));
        let mut subs = vec![cx.subscribe(&input, |this: &mut Self, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                this.chosen = 0;
                this.results.scroll_to_item(0);
                this.on_query(cx);
            }
        })];
        if has_session && let Some(store) = AgentsStore::try_global(cx) {
            if store.read(cx).copy_file_notice(&task_id).is_some() && !store.read(cx).changes.contains_key(task_id.as_ref()) {
                store.update(cx, |s, cx| s.load_changes(&task_id, cx)).detach();
            }
            subs.push(cx.observe(&store, |this, store, cx| {
                if this.searching && store.read(cx).copy_file_notice(&this.task_id).is_some() {
                    this.on_query(cx);
                }
                cx.notify();
            }));
        }
        let first_tool = cx.focus_handle().tab_stop(true);
        if !ReviewTab::Files.offered(cx) || Self::copy_notice(&task_id, cx).is_some() {
            window.focus(&first_tool, cx);
        } else if has_session {
            input.update(cx, |i, cx| i.focus(window, cx));
        }
        Self { task_id, input, first_tool, walked: WalkState::Idle, chosen: 0, results: ScrollHandle::new(), searching: false, walk: None, columns: 4, _subs: subs }
    }

    fn has_session(&self) -> bool {
        self.task_id.as_ref() != NO_SESSION
    }

    fn copy_notice(task_id: &str, cx: &gpui_kit::App) -> Option<String> {
        AgentsStore::try_global(cx)?.read(cx).copy_file_notice(task_id)
    }

    fn query(&self, cx: &gpui_kit::App) -> String {
        self.input.read(cx).value().to_string()
    }

    /// Une nouvelle recherche (champ vide puis rempli) relit le dossier ; la frappe filtre ce qui est lu.
    fn on_query(&mut self, cx: &mut Context<Self>) {
        // Sans session, rien à lire (le champ est désactivé).
        let searching = self.has_session() && ReviewTab::Files.offered(cx)
            && Self::copy_notice(&self.task_id, cx).is_none() && !self.query(cx).trim().is_empty();
        if searching == self.searching {
            cx.notify();
            return;
        }
        self.searching = searching;
        if !searching {
            self.walk = None;
            self.walked = WalkState::Idle;
            cx.notify();
            return;
        }
        self.walked = WalkState::Loading;
        let client = harness_client(cx);
        let task_id = self.task_id.to_string();
        self.walk = Some(cx.spawn(async move |this, cx| {
            let result = walk_task_files(client, task_id).await;
            let _ = this.update(cx, |this, cx| {
                this.walked = match result {
                    Ok(data) => WalkState::Ready(data),
                    Err(e) => WalkState::Error(e),
                };
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn hits(&self, cx: &gpui_kit::App) -> Vec<String> {
        match &self.walked {
            WalkState::Ready(w) => search_files(&w.files, &self.query(cx)),
            _ => vec![],
        }
    }

    fn open(&self, path: &str, cx: &mut gpui_kit::App) {
        if Self::copy_notice(&self.task_id, cx).is_some() { return }
        open_file_link(&self.task_id, &FileTarget { path: path.into(), line: None }, cx);
    }

    fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !ReviewTab::Files.offered(cx) {
            return;
        }
        let hits = self.hits(cx);
        let at = self.chosen.min(hits.len().saturating_sub(1));
        match e.keystroke.key.as_str() {
            "down" | "up" => {
                cx.stop_propagation();
                self.chosen = step_hit(at, hits.len(), e.keystroke.key == "down");
                self.results.scroll_to_item(self.chosen);
                cx.notify();
            }
            "enter" => {
                if let Some(path) = hits.get(at) {
                    cx.stop_propagation();
                    self.open(path, cx);
                }
            }
            "escape" if !self.query(cx).is_empty() => {
                cx.stop_propagation();
                self.input.update(cx, |i, cx| i.set_value("", window, cx));
                self.chosen = 0;
                self.on_query(cx);
            }
            _ => {}
        }
    }
}

impl Render for NewTab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let notice = Self::copy_notice(&self.task_id, cx);
        let files = ReviewTab::Files.offered(cx) && notice.is_none();
        let available = notice.is_none();
        if !files && self.searching {
            self.on_query(cx);
        }
        if !files && self.input.focus_handle(cx).is_focused(window) {
            window.focus(&self.first_tool, cx);
        }
        let hits = if files { self.hits(cx) } else { vec![] };
        let at = self.chosen.min(hits.len().saturating_sub(1));
        let task = self.task_id.to_string();
        let has_session = self.has_session();
        let bash = LocalTerminal::bash(cx);
        let local = LocalTerminal::for_task(&task, cx);
        let height = f32::from(window.viewport_size().height);
        let compact = height < 640.0;
        div()
            .id("agents-home")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .size_full()
            .gap(px(if compact { 16.0 } else { 24.0 }))
            .overflow_y_scroll()
            // Deux tuiles restent accessibles de front dans une colonne de 320 px.
            .px(px(12.0))
            .pt(px(if compact { 20.0 } else { 96.0 }))
            .pb(px(if compact { 16.0 } else { 32.0 }))
            .when_some(notice, |d, message| d.child(super::ui::copy_status(message, cx)))
            .when(files, |d| d.child(
                div()
                    .mx_auto()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .w_full()
                    .max_w(px(800.0))
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .h(px(44.0))
                            .items_center()
                            .gap(px(8.0))
                            .rounded_full()
                            .bg(t.raised)
                            .px(px(16.0))
                            .when(!has_session, |d| d.opacity(0.6))
                            .on_key_down(cx.listener(Self::on_key))
                            .child(div().flex_none().text_color(t.fg_muted).child(Icon::new(Lucide::Search).with_size(px(16.0))))
                            .child(div().min_w_0().flex_1().text_role(typography::INPUT, cx).text_color(t.fg).child(inser_ui::field::bare_input(&self.input, typography::INPUT, cx).disabled(!has_session)))
                            .when(self.walked == WalkState::Loading, |d| {
                                d.child(div().flex_none().text_color(t.fg_muted).child(spinning("home-spin", Lucide::LoaderCircle, 14.0)))
                            }),
                    )
                    .when(self.searching, |d| {
                        d.child(
                            div()
                                .id("home-results")
                                .flex()
                                .flex_col()
                                .max_h(px((height - 240.0).clamp(100.0, 360.0)))
                                .track_scroll(&self.results)
                                .overflow_y_scroll()
                                .gap(px(2.0))
                                .children(hits.iter().enumerate().map(|(i, path)| {
                                    let cut = path.rfind('/');
                                    let name = cut.map_or(path.as_str(), |c| &path[c + 1..]).to_string();
                                    let dir = cut.filter(|c| *c > 0).map(|c| path[..c].to_string());
                                    let path = path.clone();
                                    let task = task.clone();
                                    div()
                                        .id(("home-hit", i))
                                        .role(gpui_kit::Role::Button)
                                        .aria_label(path.clone())
                                        .aria_selected(i == at)
                                        .flex()
                                        .flex_none()
                                        .h(px(34.0))
                                        .items_center()
                                        .gap(px(8.0))
                                        .rounded(px(8.0))
                                        .px(px(12.0))
                                        .cursor_pointer()
                                        .when(i == at, |d| d.bg(t.chrome_hover))
                                        .when(i != at, |d| d.hover(move |s| s.bg(t.panel_hover)))
                                        .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                                            if *hovered {
                                                this.chosen = i;
                                                cx.notify();
                                            }
                                        }))
                                        .on_click(move |_, _, cx| {
                                            open_file_link(&task, &FileTarget { path: path.clone(), line: None }, cx)
                                        })
                                        .child(div().flex_none().text_color(t.fg_muted).child(Icon::new(Lucide::File).with_size(px(14.0))))
                                        .child(div().flex_none().max_w(px(220.0)).truncate().text_role(typography::MENU_ITEM, cx).text_color(t.fg).child(name))
                                        .when_some(dir, |d, dir| {
                                            d.child(div().min_w_0().truncate().text_size(typography::scaled(size::XS, cx)).text_color(t.fg_muted).child(dir))
                                        })
                                }))
                                .map(|d| match &self.walked {
                                    WalkState::Ready(w) => d
                                        .when(hits.is_empty(), |d| {
                                            let none = tr("No matching files.", "Aucun fichier ne correspond.");
                                            d.child(div().id("home-no-hit").role(gpui_kit::Role::Label).aria_label(none).px(px(12.0)).py(px(6.0)).text_size(typography::scaled(size::XS, cx)).text_color(t.fg_muted).child(none))
                                        })
                                        .when(w.cut, |d| {
                                            let cut = tr(
                                                "Search limit reached. Some folders were skipped due to depth or count.",
                                                "Recherche bornée : les dossiers les plus profonds ou les plus nombreux n'ont pas été lus.",
                                            );
                                            d.child(div().id("home-cut").role(gpui_kit::Role::Label).aria_label(cut).px(px(12.0)).py(px(6.0)).text_size(typography::scaled(size::XS, cx)).text_color(t.fg_faint).child(cut))
                                        }),
                                    WalkState::Error(e) => d.child(
                                        div()
                                            .id("home-error")
                                            .role(gpui_kit::Role::Label)
                                            .aria_label(e.clone())
                                            .px(px(12.0))
                                            .py(px(6.0))
                                            .text_size(typography::scaled(size::XS, cx))
                                            .text_color(t.diag_error)
                                            .child(e.clone()),
                                    ),
                                    _ => d,
                                }),
                        )
                    }),
            ))
            .child(
                div()
                    .mx_auto()
                    .flex_none()
                    .w_full()
                    .max_w(px(800.0))
                    .child(div().id("home-open-title").role(gpui_kit::Role::Heading).aria_label(tr("Open", "Ouvrir")).mb(px(8.0)).text_role(typography::SECTION_HEADER, cx).text_color(t.fg_muted).child(tr("Open", "Ouvrir")))
                    .child(div().relative().grid().grid_cols(self.columns).gap(px(TILE_GAP)).child({
                        // La largeur réelle de la grille : les colonnes suivent au rendu suivant.
                        let view = cx.entity().downgrade();
                        let columns = self.columns;
                        canvas(
                            move |bounds: Bounds<Pixels>, _, cx| {
                                let next = tile_columns(f32::from(bounds.size.width));
                                if next != columns {
                                    let _ = view.update(cx, |v, cx| {
                                        v.columns = next;
                                        cx.notify();
                                    });
                                }
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                    }).children(TOOLS.iter().filter(|&&tool| match tool_tab(tool) {
                        None => available && (!bash || local.is_some()),
                        Some(tab) => tab.offered(cx),
                    }).map(|tool| {
                        let tool = *tool;
                        let task = task.clone();
                        let local = (tool == Tool::Terminal).then(|| local.clone()).flatten();
                        let label = if local.is_some() { LocalTerminal::label() } else { tool.label() };
                        let focus = (!files && tool == Tool::Changes).then_some(&self.first_tool);
                        tile(tool_id(tool), label, tool_icon(tool), tool_enabled(tool, has_session), compact, focus, cx, move |cx| {
                            let tabs = ReviewTabs::global(cx);
                            match tool_tab(tool) {
                                None => {
                                    if let Some(local) = &local {
                                        local.open(cx);
                                    } else if !LocalTerminal::bash(cx) {
                                        tabs.update(cx, |t, cx| t.open_terminal(&task, cx));
                                    }
                                }
                                Some(tab) => tabs.update(cx, |t, cx| t.show(&task, tab, cx)),
                            }
                        })
                    }))
                    // US26 : seulement avec un service d'appareils installé ; une réservation
                    // appartient à une session.
                    .when(ReviewTab::Devices.offered(cx), |d| {
                        let task = task.clone();
                        d.child(tile(DEVICES_TILE_ID, devices_label(), Lucide::Smartphone, has_session, compact, None, cx, move |cx| {
                            ReviewTabs::global(cx).update(cx, |t, cx| t.show(&task, ReviewTab::Devices, cx));
                        }))
                    })),
            )
    }
}

/// Une tuile de la grille ; `open` au clic, seulement si elle est active.
#[allow(clippy::too_many_arguments)]
fn tile(
    id: &'static str,
    label: &'static str,
    icon: Lucide,
    enabled: bool,
    compact: bool,
    focus: Option<&gpui_kit::FocusHandle>,
    cx: &gpui_kit::App,
    open: impl Fn(&mut gpui_kit::App) + 'static,
) -> Button {
    let t = *cx.tokens();
    Button::new(id)
        .accessibility_label(label)
        .when_some(focus, |b, focus| b.track_focus(focus))
        .disabled(!enabled)
        .focus_visible(move |d| d.shadow(vec![focus_ring(t.accent)]))
        .flex()
        .flex_col()
        .justify_between()
        .h(px(if compact { 72.0 } else { 88.0 }))
        .min_w_0()
        .rounded(px(if compact { 12.0 } else { 16.0 }))
        .bg(t.raised)
        .p(px(if compact { 10.0 } else { 14.0 }))
        .text_color(t.fg_soft)
        .when(enabled, |d| d.cursor_pointer().hover(move |s| s.bg(t.chrome_hover).text_color(t.fg)).on_click(move |_, _, cx| open(cx)))
        // Grisée et inerte : l'outil crée quelque chose dans une session.
        .when(!enabled, |d| {
            let why = tr("Start a session to open this tab", "Démarrez une session pour l'ouvrir");
            d.opacity(0.5)
                .aria_description(why)
                .tooltip(move |w, cx| inser_ui::primitives::tooltip(why, w, cx))
        })
        .child(Icon::new(icon).with_size(px(16.0)))
        .child(div().truncate().text_size(typography::scaled(size::CONTROL, cx)).text_color(t.fg).child(label))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{WindowBounds, WindowOptions, size, test::TestWindowExt as _};

    #[gpui_kit::test]
    fn bash_propose_uniquement_les_changements_et_le_chat_en_plan(cx: &mut gpui_kit::TestAppContext) {
        use inser_agents::harness::{HarnessClient, mock::{MockHarness, MockOptions}, set_harness_client};
        use inser_agents::store::AgentsStore;
        let mock = MockHarness::new(MockOptions::instant());
        let (window, tab) = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                s.bash = true;
                s.rpc_protocol = Some(4);
                s
            });
            AgentsStore::set_global(cx, store);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(320.0), px(398.0)) })),
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| NewTab::new("desk-bash", window, cx))).unwrap()
        });
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            w.render_frame(cx);
            assert!(!tab.read(cx).input.focus_handle(cx).is_focused(w));
            for id in ["home-tool-Terminal", "home-tool-Fichiers", "home-tool-Agents", "home-tool-Mission"] {
                assert!(w.try_find(id).is_none());
            }
            assert_ne!(w.find("home-tool-Changements").disabled(), Some(true));
            assert_ne!(w.find("home-tool-Chat latéral").disabled(), Some(true));
            assert_eq!(w.find("home-tool-Changements").label(), Some("Changes"));
            assert_eq!(w.find("home-tool-Chat latéral").label(), Some("Side chat"));
            assert_eq!(w.find("home-tool-Changements").focused(), Some(true));
            w.press("tab", cx);
            assert_eq!(w.find("home-tool-Chat latéral").focused(), Some(true));
            w.press("enter", cx);
            let tabs = ReviewTabs::global(cx);
            let set = tabs.read(cx).tabs("desk-bash");
            assert_eq!(inser_agents::review::tabs::active_tab(&set), &ReviewTab::Side);
        }).unwrap();
        cx.run_until_parked();
        assert!(mock.calls_to("harness_list_dir").is_empty());
    }

    #[gpui_kit::test]
    fn grille_compacte_recherche_et_echap(cx: &mut gpui_kit::TestAppContext) {
        use inser_agents::harness::{HarnessClient, mock::{MockHarness, MockOptions}, set_harness_client};
        let (window, tab) = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_harness_client(cx, Some(HarnessClient::new(MockHarness::new(MockOptions::instant()))));
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(320.0), px(398.0)) })),
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| NewTab::new("desk-exemple", window, cx))).unwrap()
        });
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            w.render_frame(cx);
            let mission = w.find("home-tool-Mission");
            assert_eq!(tab.read(cx).columns, 2);
            assert!(mission.bounds().right() <= px(320.0) && mission.bounds().bottom() <= px(398.0));
            w.input("exemple", cx);
        }).unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            assert!(tab.read(cx).searching);
            tab.update(cx, |t, cx| {
                t.walked = WalkState::Ready(Walked {
                    files: (0..60).map(|i| format!("exemple-{i:02}.rs")).collect(), cut: false,
                });
                cx.notify();
            });
            w.render_frame(cx);
            w.press("up", cx);
            w.render_frame(cx);
            assert_eq!(tab.read(cx).chosen, 49);
            assert!(tab.read(cx).results.offset().y < px(0.0));
            w.press("escape", cx);
            w.render_frame(cx);
            let tab = tab.read(cx);
            assert_eq!(tab.query(cx), "");
            assert!(!tab.searching && tab.walk.is_none());
            assert_eq!(tab.chosen, 0);
            assert_eq!(tab.walked, WalkState::Idle);
            assert!(w.find("home-tool-Mission").bounds().bottom() <= px(398.0));
        }).unwrap();
    }

    /// US26 (T130) : la tuile « Appareils » n'existe qu'avec un service d'appareils installé ;
    /// sans session, elle est grisée et inerte ; sinon elle ouvre l'onglet Appareils de la
    /// session, à la place de la page. Libellés anglais puis français ; service retiré, elle part.
    #[gpui_kit::test]
    fn us26_tuile_appareils_selon_le_service_et_la_session(cx: &mut gpui_kit::TestAppContext) {
        use std::sync::Arc;
        use crate::device_review::set_device_bench;
        use inser_agents::harness::{HarnessClient, mock::{MockHarness, MockOptions}, set_harness_client};
        use inser_agents::review::tabs::active_tab;
        use inser_core::backend::devices::{DeviceBench, Ledger, system_clock};
        use inser_core::i18n::{Language, with_language};
        let dir = tempfile::tempdir().unwrap();
        let options = || WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(480.0), px(640.0)) })),
            ..Default::default()
        };
        let (window, blank) = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_harness_client(cx, Some(HarnessClient::new(MockHarness::new(MockOptions::instant()))));
            let window = gpui_kit::open_window(options(), cx, |window, cx| cx.new(|cx| NewTab::new("desk-a", window, cx))).unwrap().0;
            let blank = gpui_kit::open_window(options(), cx, |window, cx| cx.new(|cx| NewTab::new(NO_SESSION, window, cx))).unwrap().0;
            (window, blank)
        });
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("home-tool-Changements").is_some());
            assert!(w.try_find(DEVICES_TILE_ID).is_none(), "sans service, aucune tuile Appareils");
        })
        .unwrap();
        let bench = DeviceBench::new("local", vec![], Ledger::open(dir.path()), system_clock());
        cx.update(|cx| set_device_bench(Some(Arc::new(bench)), cx));
        cx.update_window(blank, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find(DEVICES_TILE_ID).disabled(), Some(true), "une réservation appartient à une session");
            w.click(DEVICES_TILE_ID, cx);
            assert!(!ReviewTabs::global(cx).read(cx).sets.contains_key(NO_SESSION));
        })
        .unwrap();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find(DEVICES_TILE_ID).label(), Some("Devices"));
            assert_ne!(w.find(DEVICES_TILE_ID).disabled(), Some(true));
            with_language(Language::French, || {
                w.render_frame(cx);
                assert_eq!(w.find(DEVICES_TILE_ID).label(), Some("Appareils"));
            });
            w.click(DEVICES_TILE_ID, cx);
            let set = ReviewTabs::global(cx).read(cx).tabs("desk-a");
            assert_eq!(active_tab(&set), &ReviewTab::Devices);
            assert!(!set.open.contains(&ReviewTab::Home), "la tuile prend la place de la page");
        })
        .unwrap();
        cx.update(|cx| set_device_bench(None, cx));
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find(DEVICES_TILE_ID).is_none(), "service retiré, plus de tuile");
        })
        .unwrap();
    }

    #[test]
    fn fleches_en_boucle() {
        assert_eq!(step_hit(0, 3, true), 1);
        assert_eq!(step_hit(2, 3, true), 0);
        assert_eq!(step_hit(0, 3, false), 2);
        assert_eq!(step_hit(0, 0, true), 0);
    }

    #[test]
    fn grille_auto_fill() {
        assert_eq!(tile_columns(100.0), 1);
        assert_eq!(tile_columns(140.0), 1);
        assert_eq!(tile_columns(290.0), 2);
        assert_eq!(tile_columns(800.0), 5);
    }

    #[test]
    fn tuiles() {
        assert_eq!(tool_tab(Tool::Terminal), None);
        assert_eq!(tool_tab(Tool::Agents), Some(ReviewTab::Agents { agent: None, turn: None }));
        assert_eq!(tool_icon(Tool::Mission), Lucide::ListChecks);
        // Sans session : le terminal et le chat latéral sont grisés, les autres montrent leur état vide.
        let off: Vec<Tool> = TOOLS.iter().copied().filter(|t| !tool_enabled(*t, false)).collect();
        assert_eq!(off, [Tool::Terminal, Tool::Side]);
        assert!(TOOLS.iter().all(|t| tool_enabled(*t, true)));
        assert_ne!(search_placeholder(false), search_placeholder(true));
    }
}
