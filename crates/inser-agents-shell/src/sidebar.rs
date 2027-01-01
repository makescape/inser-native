//! Barre latérale du mode Agents (`AgentsSidebar.tsx`) : posée sur le châssis (pas de panneau),
//! Recherche et filtre par projet (AC-2.1), Nouvelle session, Board, puis la liste plate
//! des sessions (`SessionList`), alimentée par le harness. Réglages ouverts : la navigation des
//! réglages (fournie par l'emplacement des réglages) à la place ; le pied reste.

use inser_ui::control::{Control, ControlStyle as _};
use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::base::{ObservedElement, TestSupportExt as _};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AnyView, AppContext as _, Bounds, ClipboardItem, Context, DismissEvent, Div, Entity, Stateful, anchored, deferred, FocusHandle, Focusable as _,
    InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Pixels, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, canvas, div, point, px,
};
use inser_agents::derive::{by_activity, last_activity, shown_project};
use inser_agents::harness::TaskState;
use inser_agents::search::{ProjectGroup, project_groups};
use inser_agents::session_list::Grouping;
use inser_agents::settings::pages::{NamedPage, SettingsPage};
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
use crate::followers::Followers;
use crate::harness_update::UpdatePill;
use crate::project_scope::{ProjectScope, ScopeEvent};
use crate::session_list::{SessionList, monogram_tile, row_hover};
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
    if s.adding_project || s.palette_open || s.worktrees.is_some() || s.delivery.is_some() || !s.kept_copies.is_empty() {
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

/// Le menu « Organiser la liste » (Studio, rangement par projet) : le rangement, les plis de
/// l'arbre, puis les projets montrés. Les actions d'un projet sont sur sa ligne.
fn organize_items(store: &Entity<AgentsStore>, cx: &gpui_kit::App) -> Vec<MenuItem> {
    let s = store.read(cx);
    let grouping = s.session_grouping;
    let choice = |label: &'static str, icon: Lucide, to: Grouping| {
        let store = store.clone();
        MenuItem::action(label, move |_, cx| store.update(cx, |s, cx| s.set_session_grouping(to, cx)))
            .icon(if grouping == to { Lucide::Check } else { icon })
    };
    let adding = store.clone();
    let mut items = vec![
        MenuItem::action(tr("Add project", "Ajouter un projet"), move |_, cx| adding.update(cx, |s, cx| s.set_adding_project(true, cx))).icon(Lucide::FolderPlus),
        MenuItem::Separator,
        choice(tr("Group by project", "Grouper par projet"), Lucide::Folder, Grouping::Project),
        choice(tr("Show in one list", "Montrer en une seule liste"), Lucide::Layers, Grouping::Inbox),
    ];
    let groups = groups_of(s);
    if !groups.is_empty() {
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
}

pub(crate) fn frame(cx: &gpui_kit::App) -> SidebarFrame {
    if inser_ui::appearance::studio(cx) { STUDIO_FRAME } else { CLASSIC_FRAME }
}

const CLASSIC_FRAME: SidebarFrame = SidebarFrame { pad: SIDEBAR_PAD };
/// Avec le bord de la fenêtre (`outer`), les 8 px de T3 Code de chaque côté des cartes.
const STUDIO_FRAME: SidebarFrame = SidebarFrame { pad: 2.0 };

/// La place laissée aux compteurs d'usage par une barre latérale de `nav_width` px : la barre
/// moins ses marges, celles du pied, et la roue avec son interstice ; `update`, le bouton de mise à
/// jour aussi.
pub fn meters_room(nav_width: f32, update: bool) -> f32 {
    let gap = footer_gap(update);
    let button = if update { gap + crate::harness_update::BUTTON } else { 0.0 };
    (nav_width - 2.0 * SIDEBAR_PAD - 2.0 * FOOTER_PAD - (gap + FOOTER_BUTTON) - button).max(0.0)
}

/// L'écart du pied de Classique, resserré par le bouton de mise à jour.
fn footer_gap(update: bool) -> f32 {
    if update { 4.0 } else { FOOTER_GAP }
}

/// Un bouton de mise à jour est au pied, celui d'Inser ou celui du harness.
pub(crate) fn update_shown(cx: &mut gpui_kit::App) -> bool {
    crate::app_update::shown(cx).is_some() || crate::harness_update::shown(cx).is_some()
}

/// Le pied de Studio : ses boutons carrés, et l'interstice entre eux.
const UTILITY: f32 = 32.0;
const UTILITY_GAP: f32 = 4.0;

/// Les repères du harness (Dev, Kernel ou Bash) tiennent au bout du pied de Studio, après ses quatre
/// boutons. Sinon ils gardent leur ligne.
///
/// `taken` : la largeur déjà prise par le repère des appareils connectés.
fn chips_fit(store: &Entity<AgentsStore>, taken: f32, window: &Window, cx: &gpui_kit::App) -> bool {
    let s = store.read(cx);
    if s.view == View::Settings || !crate::view::bar_joined(s, window.viewport_size().width.into(), cx) {
        return false;
    }
    let room = s.nav_width as f32 - 2.0 * STUDIO_FRAME.pad - 4.0 * (UTILITY + UTILITY_GAP) - taken;
    crate::title_bar::TitleTrailing::chips_width(store, window, cx).is_some_and(|width| width <= room)
}

/// L'icône d'une ligne : 16 px dans Studio, comme T3 Code.
fn row_icon(icon: Lucide, cx: &gpui_kit::App) -> gpui_kit::Div {
    let size = if inser_ui::appearance::studio(cx) { 16.0 } else { 15.0 };
    div().flex_none().child(Icon::new(icon).with_size(px(size)))
}

/// L'accès au fil distant ne crée pas de ligne de tâche parmi les sessions du poste.
fn ssh_button(cx: &gpui_kit::App) -> Option<AnyElement> {
    if !inser_agents_ui::ssh::available(cx) { return None; }
    let t = *cx.tokens();
    let label = tr("SSH thread…", "Fil SSH…");
    Some(gpui_kit::base::Button::new("agents-nav-ssh")
        .accessibility_label(label)
        .flex().flex_none().items_center().justify_center()
        .size(px(28.0)).rounded(px(7.0))
        .text_color(t.fg_soft).cursor_pointer()
        .hover(move |d| d.bg(t.chrome_hover).text_color(t.fg))
        .focus_visible(move |d| d.shadow(vec![inser_ui::primitives::focus_ring(t.accent)]))
        .tooltip(move |w, cx| inser_ui::primitives::tooltip(label, w, cx))
        .child(row_icon(Lucide::Monitor, cx))
        .on_click(|_, window, cx| inser_agents_ui::ssh::open(window, cx))
        .into_any_element())
}

pub struct AgentsSidebar {
    store: Entity<AgentsStore>,
    list: Entity<SessionList>,
    search: Entity<InputState>,
    meters: Entity<UsageMeters>,
    /// Les boutons de mise à jour d'Inser et du harness ; au plus un des deux est montré.
    app_update: Entity<AppUpdatePill>,
    update: Entity<UpdatePill>,
    followers: Entity<Followers>,
    settings_nav: Option<AnyView>,
    filter: Option<Entity<Menu>>,
    /// Le sélecteur de projets (Studio, liste unique).
    scope: Option<Entity<ProjectScope>>,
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
        let followers = cx.new(Followers::new);
        let app_updates = inser_agents::app_update::AppUpdateModel::global(cx);
        let harness_updates = inser_agents::harness::update::HarnessUpdateModel::global(cx);
        let subscriptions = vec![
            cx.observe(&followers, |_, _, cx| cx.notify()),
            // Le repère du harness de développement, quand il se lit au pied de cette barre.
            cx.observe(&source, |_, _, cx| cx.notify()),
            // Le bouton de mise à jour paraît dès qu'une version arrive, sans autre geste.
            cx.observe(&app_updates, |_, _, cx| cx.notify()),
            cx.observe(&harness_updates, |_, _, cx| cx.notify()),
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
            cx.subscribe(&search, |this, input, ev: &InputEvent, cx| match ev {
                InputEvent::Change => {
                    let value = input.read(cx).value().to_string();
                    if this.store.read(cx).session_query != value {
                        this.store.update(cx, |s, cx| s.set_session_query(value, cx));
                        this.list.update(cx, |list, cx| list.search_changed(cx));
                    }
                }
                InputEvent::PressEnter { .. } if this.list.read(cx).boxed(cx) => this.list.update(cx, |list, cx| list.search_enter(cx)),
                _ => {}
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
            followers,
            search,
            settings_nav: None,
            filter: None,
            scope: None,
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
        if self.filter.take().is_some() || self.scope.take().is_some() {
            cx.notify();
            return;
        }
        if self.list.read(cx).boxed(cx) {
            let scope = cx.new(|cx| ProjectScope::new(self.filter_bounds.get(), window, cx));
            cx.subscribe_in(&scope, window, |this, _, _: &DismissEvent, window, cx| {
                this.scope = None;
                window.focus(&this.filter_focus, cx);
                cx.notify();
            })
            .detach();
            cx.subscribe_in(&scope, window, |this, _, ScopeEvent::Actions { key, at }: &ScopeEvent, window, cx| {
                this.scope = None;
                this.list.update(cx, |list, cx| list.open_project_menu(key, *at, window, cx));
                cx.notify();
            })
            .detach();
            self.scope = Some(scope);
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

    /// Une ligne de navigation (Classique).
    fn nav_button(
        id: &'static str,
        icon: Lucide,
        label: &'static str,
        current: bool,
        cx: &Context<Self>,
    ) -> ObservedElement<Stateful<Div>> {
        let t = *cx.tokens();
        div()
            .id(id)
            .test_support()
            .role(gpui_kit::Role::Button)
            .aria_label(label)
            .aria_selected(current)
            .control(Control::XL, (30.0, 7.0), cx)
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.0))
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

    /// Vide le champ ; la recherche reste dans l'historique.
    fn clear_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.store.update(cx, |s, cx| s.remember_search(false, cx));
        self.search.update(cx, |s, cx| s.set_value("", window, cx));
        self.store.update(cx, |s, cx| s.set_session_query("", cx));
        self.list.update(cx, |list, cx| list.search_changed(cx));
    }

    /// Le champ de recherche (sans accents ni casse). Studio : la ligne de T3 Code, sans cadre
    /// tant qu'elle n'a pas le focus.
    fn search_field(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let has_query = !self.store.read(cx).session_query.is_empty();
        let focused = self.search.focus_handle(cx).is_focused(window);
        let line = inser_ui::appearance::studio(cx);
        let role = if line { typography::THREAD_TITLE } else { typography::INPUT };
                div()
                    .id("agents-search")
                    .test_support()
                    .h_full()
                    .min_w_0()
                    .flex_1()
                    .flex()
                    .items_center()
                    .gap(px(if line { 8.0 } else { 10.0 }))
                    .rounded(px(if line { 6.0 } else { 7.0 }))
                    .px(px(8.0))
                    .text_color(if line { t.fg_muted } else { t.fg_soft })
                    .when(focused && !line, |d| d.bg(t.raised))
                    .when(focused && line, |d| d.bg(row_hover(cx)))
                    .when(!focused, |d| {
                        let fill = if line { row_hover(cx) } else { t.chrome_hover };
                        d.hover(move |s| s.bg(fill))
                    })
                    // Échap efface (sans quitter le champ) ; vide, il laisse passer.
                    .capture_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                        if e.keystroke.key == "escape" && !this.search.read(cx).is_composing()
                            && !this.store.read(cx).session_query.is_empty()
                        {
                            cx.stop_propagation();
                            this.clear_search(window, cx);
                            return;
                        }
                        // L'historique ouvert, Échap rend la liste, et le clavier avec elle.
                        if e.keystroke.key == "escape" && this.list.read(cx).recalls(cx) {
                            cx.stop_propagation();
                            this.list.update(cx, |list, cx| list.focus_list(window, cx));
                            return;
                        }
                        // Studio : ↓ et ↑ passent d'un résultat à l'autre, le champ garde le focus.
                        let down = e.keystroke.key == "down";
                        if (down || e.keystroke.key == "up") && !e.keystroke.modifiers.modified() && this.list.read(cx).boxed(cx)
                            && this.list.update(cx, |list, cx| list.search_step(down, cx))
                        {
                            cx.stop_propagation();
                            return;
                        }
                        // ↓ va à la liste.
                        if e.keystroke.key == "down" && !e.keystroke.modifiers.modified() {
                            cx.stop_propagation();
                            this.list.update(cx, |l, cx| l.focus_list(window, cx));
                        }
                    }))
                    .child(row_icon(Lucide::Search, cx))
                    .child(div().min_w_0().flex_1().text_color(t.fg).child(inser_ui::field::bare_input(&self.search, role, cx).small()))
                    .when(has_query, |d| {
                        d.child(
                            div()
                                .id("agents-search-clear")
                                .test_support()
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
                                    this.clear_search(window, cx);
                                    let focus = this.search.focus_handle(cx);
                                    window.focus(&focus, cx);
                                }))
                                .child(Icon::new(Lucide::X).with_size(px(13.0))),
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
            .child(self.search_field(window, cx))
            .children(self.project_buttons(cx))
            .children(ssh_button(cx))
    }

    /// « Filtrer par projet », absent tant qu'aucun projet n'est connu, et « Ajouter un projet »
    /// (Classique).
    fn project_buttons(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = *cx.tokens();
        let s = self.store.read(cx);
        let groups = groups_of(s);
        let filter = s.project_filter.clone();
        let label: SharedString = shown_project(&filter_label(&groups, &filter)).into();
        let filter_on = !filter.is_empty() || self.filter.is_some();
        let store = self.store.clone();
        let bounds = self.filter_bounds.clone();
        let filter_button = (!groups.is_empty()).then(|| {
            Self::square("agents-filter", cx)
                .test_support()
                .role(gpui_kit::Role::Button)
                .aria_label(label.clone())
                .aria_expanded(self.filter.is_some())
                .track_focus(&self.filter_focus)
                .when(filter_on, |d| d.bg(t.raised).text_color(t.fg))
                .when(!filter_on, |d| d.text_color(t.fg_muted).hover(move |s| s.bg(t.chrome_hover).text_color(t.fg)))
                // L'infobulle se tait menu ouvert : elle le recouvrirait.
                .when(self.filter.is_none(), |d| d.tooltip(move |w, cx| inser_ui::primitives::tooltip(label.clone(), w, cx)))
                .on_click(cx.listener(|this, _, window, cx| this.toggle_filter(window, cx)))
                .child(canvas(move |b, _, _| bounds.set(b), |_, _, _, _| {}).absolute().inset_0())
                .child(Icon::new(Lucide::ListFilter).with_size(px(15.0)))
                .into_any_element()
        });
        let add_button = Self::square("agents-add-project", cx)
            .test_support()
            .role(gpui_kit::Role::Button)
            .aria_label(tr("Add project", "Ajouter un projet"))
            .text_color(t.fg_muted)
            .hover(move |s| s.bg(t.chrome_hover).text_color(t.fg))
            .tooltip(|w, cx| inser_ui::primitives::tooltip(tr("Add project", "Ajouter un projet"), w, cx))
            .on_click(move |_, _, cx| store.update(cx, |s, cx| s.set_adding_project(true, cx)))
            .child(Icon::new(Lucide::FolderPlus).with_size(px(15.0)))
            .into_any_element();
        filter_button.into_iter().chain([add_button]).collect()
    }

    /// Un bouton d'icône de Studio, aux mesures de T3 Code : `size` px de côté, l'icône de 16.
    fn icon_button(id: &'static str, size: f32, label: SharedString, on: bool, icon: AnyElement, cx: &gpui_kit::App) -> ObservedElement<Stateful<Div>> {
        Self::quiet_icon_button(id, size, label.clone(), on, icon, cx).tooltip(move |w, cx| inser_ui::primitives::tooltip(label.clone(), w, cx))
    }

    /// Le même sans infobulle : un bouton la tait quand ce qu'il ouvre est ouvert, elle le recouvrirait.
    fn quiet_icon_button(id: &'static str, size: f32, label: SharedString, on: bool, icon: AnyElement, cx: &gpui_kit::App) -> ObservedElement<Stateful<Div>> {
        let t = *cx.tokens();
        div()
            .id(id)
            .test_support()
            .role(gpui_kit::Role::Button)
            .aria_label(label)
            .relative()
            .size(px(size))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .rounded(px(8.0))
            .cursor_pointer()
            .text_color(if on { t.fg } else { t.fg_muted })
            .when(on, |d| d.bg(t.veil(0.11)))
            .when(!on, |d| d.hover(move |d| d.bg(t.veil(0.08)).text_color(t.fg)))
            .child(icon)
    }

    /// Le clic ouvre l'IDE sans déplacer le clavier : au retour, le brouillon garde son curseur.
    fn opens_ide<E: StatefulInteractiveElement>(button: E) -> E {
        button
            .on_mouse_down(gpui_kit::MouseButton::Left, |_, w, _| w.prevent_default())
            .on_click(|_, w, cx| w.dispatch_action(Box::new(inser_ui::actions::OpenInIde), cx))
    }

    /// Ce que montre le bouton des projets : l'icône du projet choisi, celles de deux projets, ou
    /// le filtre.
    fn scope_icon(names: &[String], cx: &gpui_kit::App) -> AnyElement {
        match names {
            [] => Icon::new(Lucide::ListFilter).with_size(px(16.0)).into_any_element(),
            [name] => monogram_tile(name, 16.0, cx),
            [first, second, ..] => div()
                .flex()
                .flex_none()
                .child(monogram_tile(first, 14.0, cx))
                .child(div().ml(px(-4.0)).rounded(px(5.0)).border_2().border_color(cx.tokens().chrome).bg(cx.tokens().chrome).my(px(-2.0)).child(monogram_tile(second, 14.0, cx)))
                .into_any_element(),
        }
    }

    /// Studio : la recherche, les projets montrés et « Nouvelle session » sur une ligne, puis la
    /// liste. L'ordre et les mesures de T3 Code.
    fn studio_nav(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let s = self.store.read(cx);
        let groups = groups_of(s);
        let picked: Vec<String> = groups.iter().filter(|g| s.project_filter.contains(&g.key)).map(|g| shown_project(&g.name)).collect();
        let label: SharedString = match picked.is_empty() {
            true => tr("Projects", "Projets").into(),
            false => tr_format!("Projects: {}", "Projets : {}", picked.join(", ")).into(),
        };
        let new_label = inser_ui::keys::in_text(tr("New session (Ctrl+N)", "Nouvelle session (Ctrl+N)"));
        let (bounds, store) = (self.filter_bounds.clone(), self.store.clone());
        let open = self.scope.is_some() || self.filter.is_some();
        let search = self.search_field(window, cx);
        let focused = self.search.focus_handle(cx).is_focused(window);
        self.list.update(cx, |list, cx| list.search_focus(focused, cx));
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .h(px(32.0))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(4.0))
                    .child(search)
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .child(
                                if open { Self::quiet_icon_button } else { Self::icon_button }("agents-filter", 28.0, label, open, Self::scope_icon(&picked, cx), cx)
                                    .aria_expanded(open)
                                    .track_focus(&self.filter_focus)
                                    .on_click(cx.listener(|this, _, window, cx| this.toggle_filter(window, cx)))
                                    .child(canvas(move |b, _, _| bounds.set(b), |_, _, _, _| {}).absolute().inset_0()),
                            )
                            .children(ssh_button(cx))
                            .child(
                                Self::icon_button("agents-nav-new", 28.0, new_label.into(), false, Icon::new(Lucide::SquarePen).with_size(px(16.0)).into_any_element(), cx)
                                    .on_click(move |_, _, cx| store.update(cx, |s, cx| s.new_session_here(cx))),
                            ),
                    ),
            )
            .child(
                div()
                    .id("agents-session-scroll")
                    .mt(px(8.0))
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .overflow_y_scroll()
                    .track_scroll(&self.list.read(cx).scroll_handle())
                    .child(self.list.clone()),
            )
            .into_any_element()
    }

    /// Pied de Studio : Réglages, Board et Usage, puis de quoi annuler le dernier rangement ; sinon
    /// les repères du harness (`link`).
    fn studio_footer(&self, followers: Option<Entity<Followers>>, link: Option<AnyElement>, update: Option<AnyElement>, cx: &Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let s = self.store.read(cx);
        let board = s.view == View::Board;
        let undo = s.undo.as_ref().map(|undo| SharedString::from(undo.label.clone()));
        let (settings, kanban, usage, undoing) = (self.store.clone(), self.store.clone(), self.store.clone(), self.store.clone());
        let icon = |icon: Lucide| Icon::new(icon).with_size(px(16.0)).into_any_element();
        let settings_label = inser_ui::keys::in_text(tr("Settings (Ctrl+,)", "Réglages (Ctrl+,)"));
        div()
            .relative()
            .h(px(UTILITY))
            .mt(px(12.0))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(UTILITY_GAP))
            .child(
                Self::icon_button("agents-settings", UTILITY, settings_label.into(), false, icon(Lucide::Settings), cx)
                    .on_click(move |_, _, cx| settings.update(cx, |s, cx| s.toggle_settings(cx))),
            )
            .children(update)
            .child(
                Self::icon_button("agents-nav-board", UTILITY, "Board".into(), board, icon(Lucide::Kanban), cx)
                    .on_click(move |_, _, cx| kanban.update(cx, |s, cx| s.show_board(cx))),
            )
            .child(
                Self::icon_button("agents-nav-usage", UTILITY, tr("Usage", "Consommation").into(), false, icon(Lucide::ChartNoAxesColumn), cx)
                    .on_click(move |_, _, cx| usage.update(cx, |s, cx| s.open_settings(Some(SettingsPage::Named(NamedPage::Usage)), cx))),
            )
            .child(
                Self::icon_button("mode-editor", UTILITY, inser_ui::mode::open_in_ide_label().into(), false, icon(inser_ui::mode::IDE_ICON), cx)
                    .map(Self::opens_ide),
            )
            .children(followers)
            .child(div().flex_1().min_w_0())
            .map(|d| match undo {
                Some(label) => d.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(4.0))
                        .text_role(typography::THREAD_META.size(11.0), cx)
                        .text_color(t.fg_muted)
                        .child(label.clone())
                        .child(
                            div()
                                .id("agents-undo")
                                .test_support()
                                .role(gpui_kit::Role::Button)
                                .aria_label(tr_format!("{label}: undo", "{label} : annuler"))
                                .h(px(24.0))
                                .flex()
                                .items_center()
                                .px(px(4.0))
                                .text_color(t.fg)
                                .cursor_pointer()
                                .hover(|d| d.underline())
                                .on_click(move |_, _, cx| {
                                    undoing.update(cx, |s, cx| s.undo_arrange(cx));
                                })
                                .child(tr("Undo", "Annuler")),
                        ),
                ),
                None => d.children(link),
            })
            .into_any_element()
    }

    /// La recherche, Nouvelle session, Board, l'IDE, puis la liste des sessions.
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
                    )
                    .child(Self::nav_button("mode-editor", inser_ui::mode::IDE_ICON, inser_ui::mode::open_in_ide_label(), false, cx).map(Self::opens_ide)),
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

    /// Pied de Classique : les compteurs d'usage puis les réglages, à droite.
    fn footer(&self, update: Option<AnyElement>, cx: &Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let store = self.store.clone();
        div()
            .relative()
            .min_h(px(36.0))
            .flex()
            .flex_none()
            .items_center()
            .justify_end()
            .gap(px(footer_gap(update.is_some())))
            .px(px(FOOTER_PAD))
            // Compteurs et réglages calés 4 px plus bas que le centre du pied, plus près du bord.
            .pt(px(8.0))
            .child(div().min_w_0().flex_1().flex().justify_end().child(self.meters.clone()))
            .child(
                div()
                    .id("agents-settings")
                    .role(gpui_kit::Role::Button)
                    .aria_label(tr("Settings", "Réglages"))
                    .control_square(Control::LG, (FOOTER_BUTTON, 6.0), cx)
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_color(t.fg_muted)
                    .hover(move |s| s.bg(t.chrome_hover).text_color(t.fg))
                    .tooltip(|w, cx| inser_ui::primitives::tooltip(inser_ui::keys::in_text(tr("Settings (Ctrl+,)", "Réglages (Ctrl+,)")), w, cx))
                    .on_click(move |_, _, cx| store.update(cx, |s, cx| s.toggle_settings(cx)))
                    .child(Icon::new(Lucide::Settings).with_size(px(14.0))),
            )
            .children(update)
            .into_any_element()
    }
}

impl Render for AgentsSidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let settings = self.store.read(cx).view == View::Settings;
        // Le filtre se ferme avec les réglages (il n'a plus de bouton).
        if settings {
            self.filter = None;
            self.scope = None;
        }
        let (frame, studio) = (frame(cx), inser_ui::appearance::studio(cx));
        let nav = if settings {
            match &self.settings_nav {
                Some(nav) => div().flex().flex_col().flex_1().min_h_0().child(nav.clone()).into_any_element(),
                None => div().flex_1().into_any_element(),
            }
        } else if studio {
            self.studio_nav(window, cx)
        } else {
            self.work_nav(window, cx)
        };
        // Sans barre de titre à droite, l'état du harness se lit au pied de la barre latérale.
        let joined = crate::view::bar_joined(self.store.read(cx), window.viewport_size().width.into(), cx);
        let link = joined.then(|| crate::title_bar::TitleTrailing::harness_link(&self.store, cx)).flatten();
        // De même pour les appareils connectés. Les réglages n'ont pas de pied : ils ont leur ligne.
        let followers = joined.then(|| Followers::shown(&self.followers, cx)).flatten();
        let taken = if followers.is_some() { self.followers.read(cx).width(cx) + UTILITY_GAP } else { 0.0 };
        // La mise à jour d'Inser, ou celle du harness : un seul bouton, à droite de la roue crantée.
        let update = if crate::app_update::shown(cx).is_some() {
            Some(self.app_update.clone().into_any_element())
        } else {
            crate::harness_update::shown(cx).map(|_| self.update.clone().into_any_element())
        };
        let taken = taken + if update.is_some() { crate::harness_update::BUTTON + UTILITY_GAP } else { 0.0 };
        let (aside, followers) = if settings { (followers, None) } else { (None, followers) };
        // Prêt, ses repères finissent le pied ; sans la place, ou pour une connexion et un échec, il
        // garde sa ligne.
        let in_footer = chips_fit(&self.store, taken, window, cx);
        let (link, footer_link) = if in_footer { (None, link) } else { (link, None) };
        let bounds = self.filter_bounds.get();
        let popup = self
            .filter
            .clone()
            .map(|m| menu_popup(m, point(bounds.origin.x, bounds.origin.y + bounds.size.height + px(4.0)), MenuPlacement::At));
        let scope = self.scope.clone().map(|scope| {
            let at = point(bounds.left(), bounds.bottom() + px(4.0));
            deferred(anchored().position(at).snap_to_window_with_margin(px(8.0)).child(scope)).with_priority(1)
        });
        div()
            .id("agents-sidebar")
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .px(px(if studio && settings { 8.0 } else { frame.pad }))
            // Studio : l'écart de T3 Code entre l'en-tête et la recherche, et le même pied.
            .pt(px(if studio && !settings { 14.0 } else { 2.0 }))
            .pb(px(if studio { 2.0 } else { 4.0 }))
            .text_role(typography::BODY, cx)
            .text_color(t.fg_soft)
            .child(nav)
            .when(link.is_some() || aside.is_some(), |d| {
                d.child(div().flex().flex_none().items_center().gap(px(6.0)).min_h(px(30.0)).px(px(8.0)).children(aside).children(link))
            })
            // Dans les réglages, pas de pied : on en sort par « Retour à l'app » (ou Échap).
            .when(!settings, |d| {
                d.child(if studio { self.studio_footer(followers, footer_link, update, cx) } else { self.footer(update, cx) })
            })
            .children(popup)
            .children(scope)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
