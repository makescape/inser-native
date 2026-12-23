//! Barre latérale du mode Agents (`AgentsSidebar.tsx`) : posée sur le châssis (pas de panneau),
//! Recherche et filtre par projet (AC-2.1), Nouvelle session, Board, puis la liste plate
//! des sessions (`SessionList`), alimentée par le harness. Réglages ouverts : la navigation des
//! réglages (fournie par l'emplacement des réglages) à la place ; le pied reste.

use inser_ui::control::{Control, ControlStyle as _};
use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AnyView, AppContext as _, Bounds, ClipboardItem, Context, DismissEvent, Entity, FocusHandle, Focusable as _,
    InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Pixels, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, canvas, div, point, px,
};
use inser_agents::derive::{by_activity, last_activity, shown_project};
use inser_agents::harness::TaskState;
use inser_agents::search::{ProjectGroup, project_groups};
use inser_agents::session_list::Grouping;
use inser_agents::sidebar::{FilterAction, FilterEntry, filter_label, filter_menu};
use inser_agents::store::{AgentsEvent, AgentsStore, View};
use inser_agents::toasts::{Tone, ToastOptions, toast};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt;
use inser_ui::primitives::Lucide;
use inser_ui::typography::{self, Typography as _};
use inser_workbench::{Menu, MenuItem, MenuPlacement, menu_popup};

use crate::dialogs::{Dialog, show_dialog};
use crate::app_update::AppUpdatePill;
use crate::harness_update::UpdatePill;
use crate::session_list::SessionList;
use crate::usage_meters::UsageMeters;

/// Les projets connus : ceux des sessions (la plus récemment active d'abord), puis ceux ajoutés.
pub fn groups_of(s: &AgentsStore) -> Vec<ProjectGroup> {
    let tasks: Vec<_> = s.tasks.values().cloned().collect();
    let ordered = by_activity(&tasks, |id| s.logs.get(id).map(|l| l.entries.as_slice()));
    project_groups(&ordered, &s.catalog, &s.projects)
}

/// Une entrée par session visible, même si plusieurs de ses chats attendent.
/// Priorité à son fil, puis au plus récent des chats qui ont encore une demande.
pub(crate) fn decisions(s: &AgentsStore) -> std::collections::HashMap<&str, &str> {
    use inser_agents::catalog::{is_archived, is_hidden};

    let mut pending = std::collections::HashMap::<&str, &str>::new();
    let open = |id: &str| !s.deleting.contains(id) && s.tasks.get(id).is_some_and(|task| task.state != TaskState::Closed);
    for id in s.cards.values().map(|card| card.task_id.as_str()).chain(s.questions.values().map(|q| q.task_id.as_str())) {
        let session = s.catalog.get(id).and_then(|entry| entry.side.as_deref()).unwrap_or(id);
        if !open(id) || is_archived(&s.catalog, id) || !open(session) || is_hidden(&s.catalog, session) {
            continue;
        }
        let priority = |task: &str| (task == session, last_activity(task, s.logs.get(task).map(|log| log.entries.as_slice())));
        let target = pending.entry(session).or_insert(id);
        if (priority(id), id) > (priority(target), *target) {
            *target = id;
        }
    }
    pending
}

pub fn needs_count(s: &AgentsStore) -> usize {
    decisions(s).len()
}

fn next_decision(s: &AgentsStore) -> Option<&str> {
    if s.view == View::Settings {
        return None;
    }
    let panes = s.shown_panes();
    let active = panes.get(s.active_pane()).filter(|_| s.view == View::Sessions);
    decision_after(s, active.map(String::as_str))
}

fn decision_after<'a>(s: &'a AgentsStore, active: Option<&str>) -> Option<&'a str> {
    if s.adding_project || s.palette_open || s.worktrees.is_some() {
        return None;
    }
    let mut ids: Vec<_> = decisions(s).into_iter().collect();
    ids.sort_unstable_by_key(|&(id, _)| {
        (std::cmp::Reverse(last_activity(id, s.logs.get(id).map(|log| log.entries.as_slice()))), id)
    });
    let next = active.and_then(|id| ids.iter().position(|&(task, _)| id == task)).map_or(0, |i| i + 1);
    ids.get(next).or_else(|| ids.first()).map(|&(_, target)| target)
}

pub(crate) fn open_next_decision(store: &Entity<AgentsStore>, _: &mut Window, cx: &mut gpui_kit::App) {
    let Some(id) = next_decision(store.read(cx)).map(str::to_owned) else { return };
    open_decision(store, &id, false, cx);
}

/// Depuis une fenêtre détachée, repartir de son onglet actif, même si la principale
/// affiche le Board ou les réglages.
pub(crate) fn open_next_decision_from(store: &Entity<AgentsStore>, active: &str, cx: &mut gpui_kit::App) {
    let s = store.read(cx);
    if !s.is_detached(active) {
        return;
    }
    let Some(id) = decision_after(s, Some(active)).map(str::to_owned) else { return };
    open_decision(store, &id, true, cx);
}

pub(crate) fn open_decision(store: &Entity<AgentsStore>, id: &str, from_detached: bool, cx: &mut gpui_kit::App) {
    if crate::dialogs::Dialogs::global(cx).read(cx).open.is_some() {
        return;
    }
    let s = store.read(cx);
    if let Some(parent) = s.catalog.get(id).and_then(|entry| entry.side.as_deref()) {
        let bring_main = from_detached && !s.is_detached(parent);
        inser_agents::settings::session_link::open_task(id, cx);
        if bring_main {
            store.update(cx, |_, cx| cx.emit(AgentsEvent::FocusMain));
        }
        return;
    }
    store.update(cx, |s, cx| s.open_decision(id, cx));
}

/// « Nouvelle session » est active aussi quand on rédige dans le deuxième volet.
pub fn drafting(s: &AgentsStore) -> bool {
    s.view == View::Sessions && s.draft_slot(s.active_pane()).is_some()
}

/// Copie dans le presse-papiers, puis le dit.
fn copy(text: String, done: String, cx: &mut gpui_kit::App) {
    cx.write_to_clipboard(ClipboardItem::new_string(text));
    toast(cx, done, Tone::Success, ToastOptions::default());
}

fn project_entries(s: &AgentsStore) -> Vec<FilterEntry> {
    let mut entries = filter_menu(&groups_of(s), &s.project_filter);
    if !s.harness_offers("harness_delete") {
        entries.retain(|entry| !matches!(entry, FilterEntry::Item { action: FilterAction::Delete { .. }, .. }));
    }
    entries
}

/// Les entrées du menu du filtre, prêtes pour le menu partagé (`shell/Menu.tsx`).
fn menu_items(entries: Vec<FilterEntry>, store: &Entity<AgentsStore>) -> Vec<MenuItem> {
    entries
        .into_iter()
        .map(|entry| match entry {
            FilterEntry::Separator => MenuItem::Separator,
            FilterEntry::Item { label, title, checked, folder, danger, action } => {
                // Les choix de projet portent une coche ou l'icône du dossier ; les actions, rien.
                let choice = matches!(action, FilterAction::All | FilterAction::Toggle(_));
                let store = store.clone();
                let mut item = MenuItem::action(shown_project(&label), move |_, cx| match &action {
                    FilterAction::All => store.update(cx, |s, cx| s.toggle_project_filter(None, cx)),
                    FilterAction::Toggle(key) => store.update(cx, |s, cx| s.toggle_project_filter(Some(key), cx)),
                    FilterAction::NewSession(path) => store.update(cx, |s, cx| s.new_session(path.clone(), cx)),
                    FilterAction::CopyPath(path) => copy(path.clone(), tr_format!("Copied folder path · {}", "Dossier copié : {}", shown_project(path)), cx),
                    FilterAction::Delete { ids, project } => {
                        if store.read(cx).harness_offers("harness_delete") {
                            show_dialog(Dialog::DeleteSessions { ids: ids.clone(), project: Some(project.clone()) }, cx);
                        }
                    }
                });
                if checked {
                    item = item.icon(Lucide::Check);
                } else if choice {
                    item = item.icon(if folder { Lucide::Folder } else { Lucide::SquareDashed });
                }
                if let Some(title) = title {
                    item = item.title(shown_project(&title));
                }
                if danger {
                    item = item.danger();
                }
                item
            }
        })
        .collect()
}

/// Le menu « Organiser la liste » (Studio) : le rangement, les plis de l'arbre, puis les projets
/// montrés. Les actions d'un projet sont sur sa ligne.
fn organize_items(store: &Entity<AgentsStore>, cx: &gpui_kit::App) -> Vec<MenuItem> {
    let s = store.read(cx);
    let grouping = s.session_grouping;
    let choice = |label: &'static str, icon: Lucide, to: Grouping| {
        let store = store.clone();
        MenuItem::action(label, move |_, cx| store.update(cx, |s, cx| s.set_session_grouping(to, cx)))
            .icon(if grouping == to { Lucide::Check } else { icon })
    };
    let mut items = vec![
        choice(tr("Group by project", "Grouper par projet"), Lucide::Folder, Grouping::Project),
        choice(tr("Group by status", "Grouper par état"), Lucide::Layers, Grouping::State),
    ];
    let groups = groups_of(s);
    if grouping == Grouping::Project && !groups.is_empty() {
        let keys: Vec<String> = groups.iter().map(|g| g.key.clone()).collect();
        let all_folded = keys.iter().all(|key| s.folded_projects.contains(key));
        let (label, icon) = if all_folded {
            (tr("Expand all projects", "Déplier tous les projets"), Lucide::FolderOpen)
        } else {
            (tr("Collapse all projects", "Replier tous les projets"), Lucide::FolderClosed)
        };
        let (store, folds) = (store.clone(), if all_folded { vec![] } else { keys });
        items.push(MenuItem::Separator);
        items.push(MenuItem::action(label, move |_, cx| store.update(cx, |s, cx| s.fold_projects(folds.clone(), cx))).icon(icon));
    }
    if groups.len() > 1 {
        items.push(MenuItem::Separator);
        let shown = filter_menu(&groups, &s.project_filter).into_iter().take_while(|e| *e != FilterEntry::Separator).collect();
        items.extend(menu_items(shown, store));
    }
    items
}

/// Marge horizontale de la barre latérale (px, de chaque côté).
const SIDEBAR_PAD: f32 = 4.0;
/// Pied : marge horizontale (de chaque côté), interstice entre ses éléments, et côté du bouton
/// à droite des compteurs (la roue des réglages, 26 px). La page Performance s'ouvre depuis les
/// réglages ou la palette, sans bouton dans le pied.
const FOOTER_PAD: f32 = 8.0;
const FOOTER_GAP: f32 = 9.0;
const FOOTER_BUTTON: f32 = 26.0;

/// Les mesures de la barre latérale selon le template.
#[derive(Clone, Copy)]
pub(crate) struct SidebarFrame {
    /// Marge de chaque côté.
    pub pad: f32,
    footer_pad: f32,
    footer_gap: f32,
}

pub(crate) fn frame(cx: &gpui_kit::App) -> SidebarFrame {
    if inser_ui::appearance::studio(cx) { STUDIO_FRAME } else { CLASSIC_FRAME }
}

const CLASSIC_FRAME: SidebarFrame = SidebarFrame { pad: SIDEBAR_PAD, footer_pad: FOOTER_PAD, footer_gap: FOOTER_GAP };
/// La roue (28 px) s'aligne sur les icônes des lignes. Le total vaut celui de Classique : les
/// compteurs d'usage gardent la même place, voir [`meters_room`].
const STUDIO_FRAME: SidebarFrame = SidebarFrame { pad: 8.0, footer_pad: 4.0, footer_gap: 7.0 };

/// La place laissée aux compteurs d'usage par une barre latérale de `nav_width` px : la barre
/// moins ses marges, celles du pied, et la roue avec son interstice.
pub fn meters_room(nav_width: f32) -> f32 {
    (nav_width - 2.0 * SIDEBAR_PAD - 2.0 * FOOTER_PAD - (FOOTER_GAP + FOOTER_BUTTON)).max(0.0)
}

/// La place que les repères du harness (Dev, Kernel ou Bash) prennent au pied de Studio, à côté de
/// `rings` compteurs réduits à leur anneau. 0 : ils n'y tiennent pas, ou n'ont rien à y faire.
pub(crate) fn footer_chips(store: &Entity<AgentsStore>, rings: usize, window: &Window, cx: &gpui_kit::App) -> f32 {
    let s = store.read(cx);
    if s.view == View::Settings || !crate::view::bar_joined(s, window.viewport_size().width.into(), cx) {
        return 0.0;
    }
    let Some(width) = crate::title_bar::TitleTrailing::chips_width(store, window, cx) else { return 0.0 };
    let taken = width + frame(cx).footer_gap;
    if crate::usage_meters::rings_width(rings) + taken <= meters_room(s.nav_width as f32) { taken } else { 0.0 }
}

/// Côté de l'icône d'une ligne de Studio.
const ROW_ICON: f32 = 14.0;

/// L'icône d'une ligne. Studio la centre dans une case de 20 px : les libellés s'alignent quelle
/// que soit l'icône.
fn row_icon(icon: Lucide, cx: &gpui_kit::App) -> gpui_kit::Div {
    if inser_ui::appearance::studio(cx) {
        div().flex().flex_none().size(px(20.0)).items_center().justify_center().child(Icon::new(icon).with_size(px(ROW_ICON)))
    } else {
        div().flex_none().child(Icon::new(icon).with_size(px(15.0)))
    }
}

pub struct AgentsSidebar {
    store: Entity<AgentsStore>,
    list: Entity<SessionList>,
    search: Entity<InputState>,
    meters: Entity<UsageMeters>,
    /// La mise à jour d'inser, puis celle du harness, au-dessus de la rangée du pied quand il y
    /// en a une (les deux empilées si les deux attendent, inser d'abord).
    app_update: Entity<AppUpdatePill>,
    update: Entity<UpdatePill>,
    settings_nav: Option<AnyView>,
    filter: Option<Entity<Menu>>,
    filter_bounds: Rc<Cell<Bounds<Pixels>>>,
    /// Le bouton « Filtrer par projet » : le focus y revient à la fermeture de « Supprimer le projet ».
    filter_focus: FocusHandle,
    /// « Supprimer le projet… » est ouvert (depuis le filtre).
    deleting_project: bool,
    _subscriptions: Vec<Subscription>,
}

impl AgentsSidebar {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        let query = store.read(cx).session_query.clone();
        let search = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder(tr("Search", "Rechercher"));
            s.set_value(query, window, cx);
            s
        });
        let dialogs = crate::dialogs::Dialogs::global(cx);
        let source = inser_agents::harness::source::HarnessSourceModel::global(cx);
        let subscriptions = vec![
            // Le repère du harness de développement, quand il se lit au pied de cette barre.
            cx.observe(&source, |_, _, cx| cx.notify()),
            // Le dialogue de suppression d'un projet fermé : le focus revient au filtre.
            cx.subscribe_in(&dialogs, window, |this: &mut Self, dialogs, _: &crate::dialogs::DialogsEvent, window, cx| {
                let open = dialogs.read(cx).open.clone();
                // Studio ouvre ce dialogue depuis le menu du projet : la liste reprend le focus.
                if this.deleting_project && open.is_none() && !inser_ui::appearance::studio(cx) {
                    window.focus(&this.filter_focus, cx);
                }
                this.deleting_project =
                    matches!(open, Some(crate::dialogs::Dialog::DeleteSessions { project: Some(_), .. }));
            }),
            cx.subscribe(&search, |this, input, ev: &InputEvent, cx| {
                if let InputEvent::Change = ev {
                    let value = input.read(cx).value().to_string();
                    if this.store.read(cx).session_query != value {
                        this.store.update(cx, |s, cx| s.set_session_query(value, cx));
                    }
                }
            }),
            // La recherche change ailleurs (palette, effacement) : le champ suit.
            cx.observe_in(&store, window, |this, store, window, cx| {
                let query = store.read(cx).session_query.clone();
                if this.search.read(cx).value().as_ref() != query {
                    this.search.update(cx, |s, cx| s.set_value(query, window, cx));
                }
                cx.notify();
            }),
        ];
        Self {
            list: cx.new(|cx| SessionList::new(window, cx)),
            meters: cx.new(|cx| UsageMeters::new(window, cx)),
            app_update: cx.new(|cx| AppUpdatePill::new(window, cx)),
            update: cx.new(|cx| UpdatePill::new(window, cx)),
            search,
            settings_nav: None,
            filter: None,
            filter_bounds: Rc::default(),
            filter_focus: cx.focus_handle(),
            deleting_project: false,
            store,
            _subscriptions: subscriptions,
        }
    }

    /// La navigation des réglages (vue réglages), fournie par l'emplacement des réglages.
    pub fn set_settings_nav(&mut self, nav: Option<AnyView>, cx: &mut Context<Self>) {
        self.settings_nav = nav;
        cx.notify();
    }

    fn toggle_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.filter.take().is_some() {
            cx.notify();
            return;
        }
        let (label, items) = if inser_ui::appearance::studio(cx) {
            (tr("Organize the list", "Organiser la liste"), organize_items(&self.store, cx))
        } else {
            (tr("Filter by project", "Filtrer par projet"), menu_items(project_entries(self.store.read(cx)), &self.store))
        };
        let menu = cx.new(|cx| Menu::new(label, items, window, cx));
        cx.subscribe_in(&menu, window, |this, _, _: &DismissEvent, _, cx| {
            this.filter = None;
            cx.notify();
        })
        .detach();
        self.filter = Some(menu);
        cx.notify();
    }

    /// Une ligne de navigation (Classique : 30 px, rayon 7 px, icône 15 px ; Studio : 32 px,
    /// rayon 8 px, icône de 14 px dans une case de 20).
    fn nav_button(
        id: &'static str,
        icon: Lucide,
        label: &'static str,
        current: bool,
        cx: &Context<Self>,
    ) -> gpui_kit::Stateful<gpui_kit::Div> {
        let t = *cx.tokens();
        div()
            .id(id)
            .role(gpui_kit::Role::Button)
            .aria_label(label)
            .aria_selected(current)
            .control(Control::XL, (30.0, 7.0), cx)
            .flex()
            .flex_none()
            .items_center()
            .gap(px(if inser_ui::appearance::studio(cx) { 8.0 } else { 10.0 }))
            .px(px(8.0))
            .cursor_pointer()
            .text_role(typography::sidebar_nav(cx), cx)
            .when(current, |d| d.bg(t.raised).text_color(t.fg))
            .when(!current, |d| d.text_color(t.fg_soft).hover(move |s| s.bg(t.chrome_hover).text_color(t.fg)))
            .child(row_icon(icon, cx))
            .child(div().flex_1().child(label))
    }

    /// Un bouton carré d'une rangée de la barre, à la hauteur de ses lignes.
    fn square(id: &'static str, cx: &gpui_kit::App) -> gpui_kit::Stateful<gpui_kit::Div> {
        div()
            .id(id)
            .relative()
            .control_square(Control::XL, (30.0, 7.0), cx)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .cursor_pointer()
    }

    /// Le champ de recherche (sans accents ni casse). `line` (Studio) : une ligne de la navigation
    /// comme ses voisines, avec l'accès à la palette tant qu'il est vide.
    fn search_field(&self, line: bool, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let has_query = !self.store.read(cx).session_query.is_empty();
        let focused = self.search.focus_handle(cx).is_focused(window);
        let store = self.store.clone();
                div()
                    .id("agents-search")
                    .test_support()
                    .h_full()
                    .min_w_0()
                    .flex_1()
                    .flex()
                    .items_center()
                    .gap(px(if line { 8.0 } else { 10.0 }))
                    .rounded(px(if line { Control::XL.radius } else { 7.0 }))
                    .px(px(8.0))
                    .text_color(t.fg_soft)
                    .when(focused, |d| d.bg(t.raised))
                    .when(!focused, |d| d.hover(move |s| s.bg(t.chrome_hover)))
                    // Échap efface (sans quitter le champ) ; vide, il laisse passer.
                    .capture_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                        if e.keystroke.key == "escape" && !this.search.read(cx).is_composing()
                            && !this.store.read(cx).session_query.is_empty()
                        {
                            cx.stop_propagation();
                            this.search.update(cx, |s, cx| s.set_value("", window, cx));
                            this.store.update(cx, |s, cx| s.set_session_query("", cx));
                        }
                        // ↓ va à la liste.
                        if e.keystroke.key == "down" && !e.keystroke.modifiers.modified() {
                            cx.stop_propagation();
                            this.list.update(cx, |l, cx| l.focus_list(window, cx));
                        }
                    }))
                    .child(row_icon(Lucide::Search, cx))
                    .child(div().min_w_0().flex_1().text_color(t.fg).child(inser_ui::field::bare_input(&self.search, typography::INPUT, cx).small()))
                    .when(has_query, |d| {
                        d.child(
                            div()
                                .id("agents-search-clear")
                                .role(gpui_kit::Role::Button)
                                .aria_label(tr("Clear search", "Effacer la recherche"))
                                .control_square(Control::SM, (20.0, 5.0), cx)
                                .mr(px(-4.0))
                                .flex()
                                .flex_none()
                                .items_center()
                                .justify_center()
                                .text_color(t.fg_muted)
                                .cursor_pointer()
                                .hover(move |s| s.bg(t.chrome_hover).text_color(t.fg))
                                .tooltip(|w, cx| inser_ui::primitives::tooltip(tr("Clear search", "Effacer la recherche"), w, cx))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.search.update(cx, |s, cx| s.set_value("", window, cx));
                                    this.store.update(cx, |s, cx| s.set_session_query("", cx));
                                    let focus = this.search.focus_handle(cx);
                                    window.focus(&focus, cx);
                                }))
                                .child(Icon::new(Lucide::X).with_size(px(13.0))),
                        )
                    })
                    .when(line && !has_query && !focused, |d| {
                        let keys = inser_ui::keys::label("Ctrl+K");
                        d.child(
                            div()
                                .id("agents-search-palette")
                                .test_support()
                                .role(gpui_kit::Role::Button)
                                .aria_label(tr("Open the command palette", "Ouvrir la palette de commandes"))
                                .flex_none()
                                .rounded(px(4.0))
                                .px(px(4.0))
                                .mr(px(-4.0))
                                .text_role(typography::CAPTION, cx)
                                .text_color(t.fg_faint)
                                .cursor_pointer()
                                .hover(move |s| s.bg(t.raised).text_color(t.fg))
                                .tooltip(|w, cx| inser_ui::primitives::tooltip(tr("Open the command palette", "Ouvrir la palette de commandes"), w, cx))
                                .on_click(move |_, _, cx| {
                                    cx.stop_propagation();
                                    store.update(cx, |s, cx| s.set_palette_open(true, cx));
                                })
                                .child(keys),
                        )
                    })
                    .into_any_element()
    }

    /// Le champ de recherche, puis le filtre et « Ajouter un projet » (Classique).
    fn search_row(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .h(px(30.0))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(2.0))
            .child(self.search_field(false, window, cx))
            .children(self.project_buttons(cx))
    }

    /// « Filtrer par projet » (Studio : « Organiser la liste »), absent tant qu'aucun projet n'est
    /// connu, et « Ajouter un projet ».
    fn project_buttons(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = *cx.tokens();
        let studio = inser_ui::appearance::studio(cx);
        let s = self.store.read(cx);
        let groups = groups_of(s);
        let filter = s.project_filter.clone();
        let label: SharedString =
            if studio && filter.is_empty() { tr("Organize the list", "Organiser la liste").into() } else { shown_project(&filter_label(&groups, &filter)).into() };
        let filter_on = !filter.is_empty() || self.filter.is_some();
        let store = self.store.clone();
        let bounds = self.filter_bounds.clone();
        let icon_size = if studio { ROW_ICON } else { 15.0 };
        // Sur la ligne du titre « Sessions », à sa hauteur.
        let square = |id: &'static str| {
            let button = Self::square(id, cx).test_support();
            if studio { button.size(px(Control::LG.size)) } else { button }
        };
        let filter_button = (!groups.is_empty()).then(|| {
            square("agents-filter")
                .role(gpui_kit::Role::Button)
                .aria_label(label.clone())
                .aria_expanded(self.filter.is_some())
                .track_focus(&self.filter_focus)
                .when(filter_on, |d| d.bg(t.raised).text_color(t.fg))
                .when(!filter_on, |d| d.text_color(t.fg_muted).hover(move |s| s.bg(t.chrome_hover).text_color(t.fg)))
                .tooltip(move |w, cx| inser_ui::primitives::tooltip(label.clone(), w, cx))
                .on_click(cx.listener(|this, _, window, cx| this.toggle_filter(window, cx)))
                .child(canvas(move |b, _, _| bounds.set(b), |_, _, _, _| {}).absolute().inset_0())
                .child(Icon::new(Lucide::ListFilter).with_size(px(icon_size)))
                .into_any_element()
        });
        let add_button = square("agents-add-project")
            .role(gpui_kit::Role::Button)
            .aria_label(tr("Add project", "Ajouter un projet"))
            .text_color(t.fg_muted)
            .hover(move |s| s.bg(t.chrome_hover).text_color(t.fg))
            .tooltip(|w, cx| inser_ui::primitives::tooltip(tr("Add project", "Ajouter un projet"), w, cx))
            .on_click(move |_, _, cx| store.update(cx, |s, cx| s.set_adding_project(true, cx)))
            .child(Icon::new(Lucide::FolderPlus).with_size(px(icon_size)))
            .into_any_element();
        filter_button.into_iter().chain([add_button]).collect()
    }

    /// Le titre de la liste (Studio), qui ne défile pas avec elle : « Sessions » quel que soit le
    /// rangement, les décisions en attente tous projets confondus, puis ce qui agit sur elle.
    fn list_heading(&self, cx: &mut Context<Self>) -> AnyElement {
        let s = self.store.read(cx);
        // Rangé par état, le groupe « À traiter » porte déjà cet accès.
        let needs = if s.session_grouping == Grouping::Project { needs_count(s) } else { 0 };
        let next = (needs > 0).then(|| self.list.read(cx).next_decision(Some(needs), cx));
        div()
            .mt(px(12.0))
            .flex()
            .flex_none()
            .items_center()
            .h(px(Control::LG.size))
            .pl(px(11.0))
            .text_role(typography::LABEL, cx)
            .text_color(cx.tokens().fg_muted)
            .child(
                div()
                    .id("agents-sessions-heading")
                    .test_support()
                    .role(gpui_kit::Role::Heading)
                    .aria_label("Sessions")
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .child("Sessions"),
            )
            .children(next)
            .children(self.project_buttons(cx))
            .into_any_element()
    }

    /// Studio : Nouvelle session, Rechercher et Board en trois lignes, puis la liste sous son titre,
    /// qui porte ses commandes.
    fn studio_nav(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let s = self.store.read(cx);
        let (drafting, board) = (drafting(s), s.view == View::Board);
        let (new_store, board_store) = (self.store.clone(), self.store.clone());
        let shortcut = div().flex_none().text_role(typography::CAPTION, cx).text_color(cx.tokens().fg_faint).child(inser_ui::keys::label("Ctrl+N"));
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .flex_col()
                    .child(
                        Self::nav_button("agents-nav-new", Lucide::SquarePen, tr("New session", "Nouvelle session"), drafting, cx)
                            .test_support()
                            .on_click(move |_, _, cx| new_store.update(cx, |s, cx| s.new_session_here(cx)))
                            .child(shortcut),
                    )
                    .child(div().h(px(Control::XL.size)).flex().flex_none().child(self.search_field(true, window, cx)))
                    .child(
                        Self::nav_button("agents-nav-board", Lucide::Kanban, "Board", board, cx)
                            .on_click(move |_, _, cx| board_store.update(cx, |s, cx| s.show_board(cx))),
                    ),
            )
            .child(self.list_heading(cx))
            .child(
                div()
                    .id("agents-session-scroll")
                    .mt(px(2.0))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.list.read(cx).scroll_handle())
                    .child(self.list.clone()),
            )
            .into_any_element()
    }

    /// La recherche sous les onglets, Nouvelle session, Board, puis la liste des sessions.
    fn work_nav(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let s = self.store.read(cx);
        let (drafting, board, needs) = (drafting(s), s.view == View::Board, needs_count(s));
        let (new_store, board_store) = (self.store.clone(), self.store.clone());
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(self.search_row(window, cx))
                    .child(
                        Self::nav_button("agents-nav-new", Lucide::SquarePen, tr("New session", "Nouvelle session"), drafting, cx)
                            .on_click(move |_, _, cx| new_store.update(cx, |s, cx| s.new_session_here(cx))),
                    )
                    .child(
                        Self::nav_button("agents-nav-board", Lucide::Kanban, "Board", board, cx)
                            .on_click(move |_, _, cx| board_store.update(cx, |s, cx| s.show_board(cx))),
                    ),
            )
            .child(
                div()
                    .mt(px(14.0))
                    .h(px(28.0))
                    .flex()
                    .flex_none()
                    .items_center()
                    .pl(px(8.0))
                    .text_role(typography::SIDEBAR_SECTION, cx)
                    .text_color(t.fg_muted)
                    .child(
                        div()
                            .id("agents-sessions-heading")
                            .role(gpui_kit::Role::Heading)
                            .aria_label("Sessions")
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child("Sessions"),
                    )
                    .when(needs > 0, |d| {
                        let store = self.store.clone();
                        let hint = inser_ui::keys::in_text(tr("Open next decision (Ctrl+Shift+J)", "Ouvrir la prochaine décision (Ctrl+Maj+J)"));
                        let label = tr_format!("{needs} to review", "{needs} à traiter");
                        d.child(
                            div()
                                .id("agents-next-decision")
                                .role(gpui_kit::Role::Button)
                                .aria_label(tr("Open next decision", "Ouvrir la prochaine décision"))
                                .aria_description(format!("{label} · {hint}"))
                                .flex()
                                .flex_none()
                                .items_center()
                                .gap(px(4.0))
                                .h(px(26.0))
                                .px(px(7.0))
                                .rounded(px(7.0))
                                .text_role(typography::BADGE_SIDEBAR.tabular(), cx)
                                .text_color(t.diag_warning)
                                .cursor_pointer()
                                .hover(move |d| d.bg(t.chrome_hover))
                                .tooltip(move |w, cx| inser_ui::primitives::tooltip(hint.clone(), w, cx))
                                .on_click(move |_, w, cx| open_next_decision(&store, w, cx))
                                .child(label)
                                .child(Icon::new(Lucide::ChevronRight).with_size(px(12.0))),
                        )
                    }),
            )
            .child(
                div()
                    .id("agents-session-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.list.read(cx).scroll_handle())
                    .child(self.list.clone()),
            )
            .into_any_element()
    }

    /// Pied : les compteurs d'usage puis les réglages, à droite. `link` (Studio) : les repères du
    /// harness, au bout de la rangée.
    fn footer(&self, link: Option<AnyElement>, cx: &Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let settings = self.store.read(cx).view == View::Settings;
        let store = self.store.clone();
        // Studio : les réglages à gauche, les compteurs à leur suite.
        let studio = inser_ui::appearance::studio(cx);
        let frame = frame(cx);
        let mut meters = Some(div().min_w_0().flex_1().flex().when(!studio, |d| d.justify_end()).child(self.meters.clone()));
        div()
            .relative()
            .min_h(px(36.0))
            .flex()
            .flex_none()
            .items_center()
            .justify_end()
            .gap(px(frame.footer_gap))
            .px(px(frame.footer_pad))
            // Compteurs et réglages calés 4 px plus bas que le centre du pied, plus près du bord.
            .pt(px(8.0))
            .children(meters.take_if(|_| !studio))
            .child(
                div()
                    .id("agents-settings")
                    .role(gpui_kit::Role::Button)
                    .aria_label(tr("Settings", "Réglages"))
                    .aria_selected(settings)
                    .control_square(Control::LG, (FOOTER_BUTTON, 6.0), cx)
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .when(settings, |d| d.bg(t.raised).text_color(t.fg))
                    .when(!settings, |d| d.text_color(t.fg_muted).hover(move |s| s.bg(t.chrome_hover).text_color(t.fg)))
                    .tooltip(|w, cx| inser_ui::primitives::tooltip(inser_ui::keys::in_text(tr("Settings (Ctrl+,)", "Réglages (Ctrl+,)")), w, cx))
                    .on_click(move |_, _, cx| store.update(cx, |s, cx| s.toggle_settings(cx)))
                    .child(Icon::new(Lucide::Settings).with_size(px(14.0))),
            )
            .children(meters)
            .children(link)
    }
}

impl Render for AgentsSidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let settings = self.store.read(cx).view == View::Settings;
        // Le filtre se ferme avec les réglages (il n'a plus de bouton).
        if settings && self.filter.is_some() {
            self.filter = None;
        }
        let frame = frame(cx);
        let nav = if settings {
            match &self.settings_nav {
                Some(nav) => div().flex().flex_col().flex_1().min_h_0().child(nav.clone()).into_any_element(),
                None => div().flex_1().into_any_element(),
            }
        } else if inser_ui::appearance::studio(cx) {
            self.studio_nav(window, cx)
        } else {
            self.work_nav(window, cx)
        };
        // Sans barre de titre à droite, l'état du harness se lit au pied de la barre latérale.
        let link = crate::view::bar_joined(self.store.read(cx), window.viewport_size().width.into(), cx)
            .then(|| crate::title_bar::TitleTrailing::harness_link(&self.store, cx))
            .flatten();
        // Prêt, ses repères finissent la rangée des compteurs ; sans la place, ou pour une
        // connexion et un échec, il garde sa ligne.
        let in_footer = footer_chips(&self.store, self.meters.read(cx).count(cx), window, cx) > 0.0;
        let (link, footer_link) = if in_footer { (None, link) } else { (link, None) };
        let bounds = self.filter_bounds.get();
        let popup = self
            .filter
            .clone()
            .map(|m| menu_popup(m, point(bounds.origin.x, bounds.origin.y + bounds.size.height + px(4.0)), MenuPlacement::At));
        div()
            .id("agents-sidebar")
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .px(px(frame.pad))
            .pt(px(2.0))
            .pb(px(4.0))
            .text_role(typography::BODY, cx)
            .text_color(t.fg_soft)
            .child(nav)
            .children(link.map(|link| div().flex().flex_none().items_center().min_h(px(30.0)).px(px(8.0)).child(link)))
            // Dans les réglages, pas de pied : on en sort par « Retour à l'app » (ou Échap).
            .when(!settings, |d| {
                d.child(div().px(px(if inser_ui::appearance::studio(cx) { 0.0 } else { FOOTER_PAD })).child(self.app_update.clone()).child(self.update.clone())).child(self.footer(footer_link, cx))
            })
            .children(popup)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Les compteurs d'usage calculent leur place d'après Classique : Studio doit leur laisser
    /// exactement la même.
    #[test]
    fn le_cadre_de_studio_laisse_la_meme_place_aux_compteurs() {
        let used = |f: SidebarFrame, button: f32| 2.0 * (f.pad + f.footer_pad) + f.footer_gap + button;
        assert_eq!(used(STUDIO_FRAME, Control::LG.size), used(CLASSIC_FRAME, FOOTER_BUTTON));
    }

    use std::cell::RefCell;
    use inser_agents::catalog::CatalogEntry;
    use inser_agents::harness::TaskView;
    use inser_agents::sidebar::filter_labels;

    const A: &str = "desk-1795940000000-aaaaaa";
    const B: &str = "desk-1795941000000-bbbbbb";
    const C: &str = "desk-1795942000000-cccccc";
    const PROJECT: &str = "C:/Projets/inser";

    fn view(id: &str, repo: &str) -> TaskView {
        serde_json::from_value(serde_json::json!({
            "taskId": id, "repo": repo, "engine": "claude", "instance": "claude", "state": "idle", "error": null
        }))
        .unwrap_or_else(|e| panic!("tâche : {e}"))
    }

    /// L'état du test d'origine : A et B dans inser (B archivée), C sans projet, « D:/Neuf » ajouté.
    fn store() -> AgentsStore {
        let mut s = AgentsStore::empty();
        s.tasks.insert(A.into(), view(A, PROJECT));
        s.tasks.insert(B.into(), view(B, PROJECT));
        let sessions = format!("C:/data/sessions/{C}");
        s.tasks.insert(C.into(), view(C, &sessions));
        s.catalog.insert(B.into(), CatalogEntry { title: Some("Rangée".into()), archived: Some(5), ..Default::default() });
        s.projects = vec!["D:/Neuf".into()];
        s
    }

    #[test]
    fn ac_2_1_le_filtre_propose_les_projets_des_sessions_et_ceux_ajoutes() {
        let s = store();
        let groups = groups_of(&s);
        let labels = filter_labels(&filter_menu(&groups, &s.project_filter));
        assert_eq!(labels, ["All projects", "No project", "inser", "Neuf"]);
        let inser = groups.iter().find(|g| g.name == "inser").map(|g| g.key.clone()).unwrap_or_default();
        assert_eq!(filter_label(&groups, std::slice::from_ref(&inser)), "Filter by project: inser");
    }

    #[test]
    fn ac_2_4_un_seul_projet_choisi_offre_ses_actions() {
        let s = store();
        let groups = groups_of(&s);
        let inser = groups.iter().find(|g| g.name == "inser").map(|g| g.key.clone()).unwrap_or_default();
        let entries = filter_menu(&groups, &[inser]);
        let labels = filter_labels(&entries);
        assert_eq!(&labels[labels.len() - 3..], ["New session", "Copy folder path", "Delete project…"]);
        // Archivée comprise : les deux sessions partent.
        let Some(FilterEntry::Item { action: FilterAction::Delete { ids, project }, .. }) = entries.last() else {
            panic!("pas de suppression");
        };
        assert_eq!(ids.len(), 2);
        assert_eq!(project.path.as_deref(), Some(PROJECT));
    }

    #[test]
    fn bash_garde_les_actions_du_projet_sauf_la_suppression() {
        let mut s = store();
        s.bash = true;
        s.project_filter = vec![groups_of(&s).iter().find(|g| g.name == "inser").unwrap().key.clone()];
        let labels = filter_labels(&project_entries(&s));
        assert_eq!(&labels[labels.len() - 2..], ["New session", "Copy folder path"]);
    }

    #[test]
    fn les_decisions_tournent_sans_perdre_les_filtres_ni_compter_les_archives() {
        use inser_agents::harness::QuestionRequest;
        let mut s = store();
        s.view = View::Sessions;
        for id in [A, B, C, A, "inconnue"] {
            let key = s.questions.len().to_string();
            s.questions.insert(key.clone(), QuestionRequest { id: key, task_id: id.into(), turn: 1, questions: vec![] });
        }
        s.session_query = "aucun résultat".into();
        s.project_filter = vec!["autre".into()];
        assert_eq!(needs_count(&s), 2);
        assert_eq!(next_decision(&s), Some(C));
        s.panes = vec![C.into()];
        assert_eq!(next_decision(&s), Some(A));
        s.panes = vec![A.into()];
        assert_eq!(next_decision(&s), Some(C));
        s.tasks.get_mut(C).unwrap().state = TaskState::Closed;
        assert_eq!(next_decision(&s), Some(A));
        s.palette_open = true;
        assert_eq!(next_decision(&s), None);
        s.palette_open = false;
        s.catalog.insert(A.into(), CatalogEntry { side: Some(B.into()), ..Default::default() });
        assert_eq!(needs_count(&s), 0);
        assert_eq!(next_decision(&s), None);
    }

    #[test]
    fn les_decisions_visent_le_chat_encore_en_attente_de_la_session_visible() {
        use inser_agents::harness::QuestionRequest;
        let mut s = store();
        s.view = View::Sessions;
        for id in [A, C] {
            s.catalog.insert(id.into(), CatalogEntry { side: Some(B.into()), ..Default::default() });
        }
        for (key, id) in [("a1", A), ("a2", A), ("c", C), ("b", B)] {
            s.questions.insert(key.into(), QuestionRequest { id: key.into(), task_id: id.into(), turn: 1, questions: vec![] });
        }
        assert_eq!(next_decision(&s), None, "la mère est archivée");
        s.catalog.get_mut(B).unwrap().archived = None;
        assert_eq!(needs_count(&s), 1);
        assert_eq!(next_decision(&s), Some(B), "le fil principal a priorité");
        s.questions.shift_remove("b");
        assert_eq!(next_decision(&s), Some(C), "le chat le plus récent attend");
        s.deleting.insert(C.into());
        assert_eq!(next_decision(&s), Some(A), "ne pas rester bloqué sur une suppression en cours");
        s.deleting.insert(B.into());
        assert_eq!(next_decision(&s), None, "la mère est en cours de suppression");
        s.deleting.clear();
        s.questions.shift_remove("c");
        assert_eq!(next_decision(&s), Some(A), "le chat récent est déjà résolu");
        s.questions.shift_remove("a1");
        assert_eq!(next_decision(&s), Some(A));
        s.catalog.get_mut(A).unwrap().archived = Some(8);
        assert_eq!(next_decision(&s), None, "chat archivé");
        s.catalog.get_mut(A).unwrap().archived = None;
        s.tasks.get_mut(A).unwrap().state = TaskState::Closed;
        assert_eq!(next_decision(&s), None, "chat fermé");
        s.tasks.get_mut(A).unwrap().state = TaskState::Idle;
        s.tasks.get_mut(B).unwrap().state = TaskState::Closed;
        assert_eq!(next_decision(&s), None, "mère fermée");
        s.tasks.shift_remove(B);
        assert_eq!(next_decision(&s), None, "mère supprimée");
        s.catalog.get_mut(A).unwrap().side = Some(C.into());
        assert_eq!(next_decision(&s), None, "mère elle-même masquée");
    }

    fn pending_decisions(cx: &mut gpui_kit::App) -> (Entity<AgentsStore>, Rc<RefCell<Vec<AgentsEvent>>>) {
        use inser_agents::compose::storage::{LocalStore, set_local_store};
        use inser_agents::harness::QuestionRequest;
        use inser_agents::persist::{Storage, set_storage};

        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        let store = cx.new(|_| {
            let mut s = store();
            s.view = View::Sessions;
            s.panes = vec![A.into()];
            s.catalog.get_mut(B).unwrap().archived = None;
            for id in [A, B, C] {
                s.logs.entry(id.into()).or_default().loaded = true;
                s.questions.insert(id.into(), QuestionRequest { id: id.into(), task_id: id.into(), turn: 1, questions: vec![] });
            }
            s
        });
        AgentsStore::set_global(cx, store.clone());
        let events = Rc::new(RefCell::new(Vec::new()));
        let observed = events.clone();
        cx.subscribe(&store, move |_, event: &AgentsEvent, _| {
            use AgentsEvent::*;
            if matches!(event, FocusMain | FocusDetached(_) | RevealDecision(_) | DetachedContext { .. }) {
                observed.borrow_mut().push(event.clone());
            }
        }).detach();
        (store, events)
    }

    #[gpui_kit::test]
    fn les_decisions_tournent_depuis_chaque_onglet_sans_ouvrir_un_second_volet(cx: &mut gpui_kit::TestAppContext) {
        let (store, events) = cx.update(pending_decisions);
        store.update(cx, |s, cx| {
            assert!(s.detach_session(B, cx));
            assert!(s.detach_session(C, cx));
        });
        cx.update(|cx| {
            let id = next_decision(store.read(cx)).unwrap().to_owned();
            open_decision(&store, &id, false, cx);
            assert_eq!(store.read(cx).shown_panes(), [A]);
            store.update(cx, |s, _| s.view = View::Settings);
            open_next_decision_from(&store, C, cx);
            assert_eq!(store.read(cx).view, View::Settings);
            open_next_decision_from(&store, B, cx);
            assert_eq!(store.read(cx).view, View::Sessions);
            assert_eq!(store.read(cx).shown_panes(), [A]);
        });
        store.update(cx, |s, cx| {
            s.questions.shift_remove(C);
            s.open_decision(C, cx);
            assert!(s.forget_detached(B, cx));
        });
        cx.update(|cx| open_next_decision_from(&store, B, cx));
        assert_eq!(*events.borrow(), [C, B, A].map(|id| AgentsEvent::RevealDecision(id.into())));
    }

    #[gpui_kit::test]
    fn la_decision_du_chat_lateral_ouvre_le_contexte_dans_la_fenetre_mere(cx: &mut gpui_kit::TestAppContext) {
        use inser_agents::review::tabs::{ReviewTab, ReviewTabs, active_tab};

        let (store, events) = cx.update(pending_decisions);
        store.update(cx, |s, cx| {
            s.questions.shift_remove(A);
            s.catalog.get_mut(B).unwrap().side = Some(A.into());
            assert!(s.detach_session(C, cx));
        });
        cx.update(|cx| {
            open_next_decision_from(&store, C, cx);
            assert!(store.read(cx).context_open);
            assert_eq!(active_tab(&ReviewTabs::global(cx).read(cx).tabs(A)), &ReviewTab::Side);
        });
        store.update(cx, |s, cx| assert!(s.detach_session(A, cx)));
        cx.update(|cx| open_next_decision_from(&store, C, cx));
        assert_eq!(*events.borrow(), [
            AgentsEvent::FocusMain,
            AgentsEvent::FocusDetached(A.into()),
            AgentsEvent::DetachedContext { task_id: A.into(), open: true },
        ]);
    }

    #[test]
    fn le_board_compte_les_sessions_qui_attendent() {
        let mut s = store();
        assert_eq!(needs_count(&s), 0);
        s.view = View::Board;
        assert!(!drafting(&s));
        s.view = View::Sessions;
        s.panes.clear();
        assert!(drafting(&s));
    }

    /// La recherche de la barre latérale garde sa bordure au focus, en Classique (sans cadre)
    /// comme en Studio (cerclée) : le curseur seul montre le focus.
    #[gpui_kit::test]
    fn la_recherche_garde_sa_bordure_au_focus(cx: &mut gpui_kit::TestAppContext) {
        use inser_agents::compose::storage::{LocalStore, set_local_store};
        use inser_agents::persist::{Storage, set_storage};
        use inser_ui::tokens::Template;
        cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, Storage::memory());
            set_local_store(cx, LocalStore::memory());
        });
        for template in [Template::Classic, Template::Studio] {
            let (window, sidebar) = cx.update(|cx| {
                inser_ui::appearance::set(cx, |a| a.template = template);
                let store = cx.new(|_| store());
                AgentsStore::set_global(cx, store);
                gpui_kit::open_window(gpui_kit::WindowOptions::default(), cx, |w, cx| cx.new(|cx| AgentsSidebar::new(w, cx))).unwrap()
            });
            cx.update_window(window, |_, w, cx| {
                let focus = sidebar.read(cx).search.focus_handle(cx);
                w.focus(&focus, cx);
                inser_ui::assert_focus_keeps_borders!(&format!("recherche ({template:?})"), w, cx);
            }).unwrap();
        }
    }
}
