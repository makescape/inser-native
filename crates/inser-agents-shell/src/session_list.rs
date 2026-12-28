//! Liste des sessions de la barre latérale (`SessionList.tsx`, AC-1.2, lot 2) : une carte à deux
//! lignes par session, la plus récemment active d'abord ; le projet et l'état ou l'âge, puis le
//! titre et le moteur. Clic : ouvre ; Alt+clic : à côté ; clic droit, Maj+F10 ou la touche Menu :
//! le menu de la session (`session_menu`). Clavier comme l'arbre : ↑↓, Origine / Fin, Entrée ou
//! Espace (Alt : à côté), F2 renomme dans la carte. Sélection multiple (AC-2.2) : Ctrl+clic ou
//! Ctrl+Espace ajoutent ou retirent, Maj+clic ou Maj+↑↓ / Origine / Fin prennent une plage, Maj+A
//! ou Ctrl+A les prennent toutes, Échap ou un clic ailleurs la vide ; Suppr demande la suppression
//! de la sélection (sans elle, de la carte focalisée). Un travailleur (lot C) se range sous son
//! coordinateur, en retrait. La logique (ordre, sélection, menus) vit dans
//! `inser_agents::session_list` ; ici, la vue et le clavier.
//!
//! La liste ne défile pas elle-même : la barre latérale la pose dans sa zone défilante.

use inser_ui::control::{Control, ControlStyle as _};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Bounds, ClickEvent, Context, DismissEvent, Entity, FocusHandle, Focusable,
    FontWeight, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, ParentElement, Pixels,
    Point, Render, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Subscription, Task, WeakEntity, Window, canvas,
    div, point, px,
};
use inser_agents::catalog::archived_ids;
use inser_agents::harness::ChangesState;
use inser_agents::derive::{DisplayState, ago, is_loose, last_activity, project_folder, repo_name, shown_project, shown_title};
use inser_agents::search::{path_key, project_key, words};
use inser_agents::session_list::{
    Grouping, MenuAction, Mods, Pick, SESSIONS_PAGE, SESSIONS_SHOWN, Section, Selection, empty_text, first_sessions, list_ids_by_text, project_tree, quiet_sessions, split_pinned,
};
use inser_agents::sidebar::{ProjectAction, ProjectEntry, ProjectMenuInput, project_menu};
use inser_agents::settings::pages::{NamedPage, SettingsPage};
use inser_agents::store::{AgentsStore, ChangesSlot, PrMark, PrMarkState, View};
use inser_agents_ui::widgets::overflow_text;
use inser_agents_ui::widgets::status::{NOW_EVERY, session_status, status_icon, tick_every};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt;
use inser_ui::primitives::Lucide;
use inser_ui::typography::{self, Typography as _};
use inser_workbench::{Menu, MenuItem, MenuPlacement, menu_popup};

use crate::dialogs::{Dialog, Dialogs, DialogsEvent, show_dialog};
use crate::session_menu::{MenuRelease, RunAction, action_offered, copy, menu_items, open_in_editor, selection_entries, session_entries};

pub use inser_agents::session_list::SESSION_LIST_ID;

/// La liste de Studio, comme dans T3 Code.
mod inbox;
pub(crate) use inbox::{InboxDrop, monogram_tile, row_hover};
// Lot 05 : la pile des moteurs du dernier tour et les enfants en cours, sur chaque carte.
mod crew;
// DEV-INS-8 (AC-5.9) : la pastille de mission du coordinateur.
mod mission_badge;

// ---------- logique de la vue (pure) ----------

/// Le fond d'une carte, du plus fort au plus faible.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardTone {
    /// Dans la sélection multiple : `selection`.
    Chosen,
    /// Session du volet actif (ou choisie) : `raised`.
    Selected,
    /// Montrée dans un autre volet : `panel-active`.
    Pane,
    /// Son menu est ouvert : `chrome-hover`.
    MenuOpen,
    /// Rien : `chrome-hover` au survol.
    Plain,
}

/// Le fond d'une carte (`pane` : le volet qui la montre).
pub fn card_tone(chosen: bool, selected: bool, pane: Option<usize>, menu_open: bool) -> CardTone {
    if chosen {
        CardTone::Chosen
    } else if selected {
        CardTone::Selected
    } else if pane.is_some() {
        CardTone::Pane
    } else if menu_open {
        CardTone::MenuOpen
    } else {
        CardTone::Plain
    }
}

/// La carte tabulable : celle qui a eu le focus, sinon celle du volet actif, sinon la première.
pub fn current_card(ids: &[String], focused: Option<&str>, active: Option<&str>) -> Option<String> {
    focused
        .filter(|f| ids.iter().any(|id| id == f))
        .or_else(|| active.filter(|a| ids.iter().any(|id| id == a)))
        .map(str::to_string)
        .or_else(|| ids.first().cloned())
}

/// Ce que demande une touche dans la liste.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListKey {
    /// Maj+F10 ou la touche Menu : le menu de la carte, sous elle.
    Menu,
    /// Échap : vider la sélection.
    ClearSelection,
    /// Ctrl+Espace : ajouter ou retirer la carte.
    Toggle,
    /// Suppr : la sélection, sinon la carte.
    Delete,
    /// Maj+A ou Ctrl+A.
    SelectAll,
    /// Maj+↑↓ / Origine / Fin : la plage jusqu'à cette carte.
    Extend(usize),
    /// F2.
    Rename,
    /// ↑↓ / Origine / Fin : le focus va à cette carte.
    Move(usize),
    /// Entrée ou Espace (Alt : à côté).
    Open { beside: bool },
}

/// Les noms de touches de GPUI en noms du DOM (ceux de `session_list::reach`).
fn dom_key(key: &str) -> &str {
    match key {
        "down" => "ArrowDown",
        "up" => "ArrowUp",
        "home" => "Home",
        "end" => "End",
        other => other,
    }
}

/// Ce que fait la touche `key` (nom GPUI) sur la carte `i` de `len` ; `selecting` : une sélection existe.
pub fn list_key(key: &str, mods: Mods, i: usize, len: usize, selecting: bool) -> Option<ListKey> {
    if (key == "f10" && mods.shift) || key == "menu" || key == "contextmenu" || key == "apps" {
        return Some(ListKey::Menu);
    }
    if key == "escape" && selecting {
        return Some(ListKey::ClearSelection);
    }
    if key == "space" && mods.ctrl {
        return Some(ListKey::Toggle);
    }
    if key == "delete" {
        return Some(ListKey::Delete);
    }
    // Un seul des deux : Ctrl+Maj+A change de mode.
    if key == "a" && mods.shift != mods.ctrl && !mods.alt {
        return Some(ListKey::SelectAll);
    }
    let reach = inser_agents::session_list::reach(dom_key(key), i, len);
    if mods.shift
        && let Some(to) = reach
    {
        return Some(ListKey::Extend(to));
    }
    if key == "f2" {
        return Some(ListKey::Rename);
    }
    if let Some(to) = reach {
        return Some(ListKey::Move(to));
    }
    match key {
        "enter" | "space" => Some(ListKey::Open { beside: mods.alt }),
        _ => None,
    }
}

/// La première ligne d'une carte : « Travailleur · projet » pour un travailleur.
pub fn project_line(project: &str, coordinator: Option<&str>) -> String {
    match coordinator {
        Some(_) => tr_format!("Worker · {project}", "Travailleur · {project}"),
        None => project.to_string(),
    }
}

// ---------- la vue ----------

/// Le menu ouvert : sa session, son point, et s'il agit sur la sélection.
struct OpenMenu {
    id: String,
    many: bool,
    at: Point<Pixels>,
    menu: Entity<Menu>,
    _dismiss: Subscription,
    _receipt_owner: Rc<()>,
    /// Lecture du dernier point de duplication et du reçu de libération éventuel.
    _read: Option<Task<()>>,
}

struct MenuReads {
    checkpoint: Option<Option<String>>,
    release: MenuRelease,
}

/// Le titre modifié dans une carte.
struct Renaming {
    id: String,
    input: Entity<InputState>,
    _events: Subscription,
}

/// Ce que lit le rendu d'une carte.
struct Card {
    id: String,
    title: String,
    coordinator: Option<String>,
    state: DisplayState,
    question: bool,
    pane: Option<usize>,
    selected: bool,
    chosen: bool,
    split: bool,
    detached: bool,
    current: bool,
    menu_open: bool,
    pinned: bool,
    unread: bool,
    engine: String,
    /// Les moteurs des enfants du dernier tour et ceux encore en cours (`None` : l'icône seule).
    crew: Option<crew::EngineStack>,
    /// Une alerte de mission attend sur ce coordinateur (DEV-INS-8, AC-5.9).
    mission: bool,
    project: String,
    loose: bool,
    since: Option<i64>,
    /// Lignes ajoutées et retirées, quand le relevé de la session est déjà chargé (Studio).
    lines: Option<(u64, u64)>,
    /// Sa dernière PR connue (Studio).
    pr: Option<PrMark>,
    /// La règle programmée qui l'a lancée.
    rule: Option<String>,
}

/// Le menu ouvert d'un projet.
struct OpenProjectMenu {
    key: String,
    at: Point<Pixels>,
    menu: Entity<Menu>,
    _dismiss: Subscription,
}

/// Un projet de l'arbre (Studio, rangement par projet). `shown` sont ses sessions à l'écran :
/// aucune s'il est replié.
struct Branch {
    key: String,
    name: String,
    open: bool,
    /// Replié sur la session du volet actif : sa ligne la signale.
    holds_active: bool,
    /// Ses sessions, celles qui attendent une décision ou ont échoué, celles qui travaillent.
    count: usize,
    needs: usize,
    working: usize,
    /// Ses sessions épinglées, montrées au-dessus de l'arbre et absentes de `count`.
    pinned_above: usize,
    shown: Vec<String>,
    /// Celles que « Afficher plus » ajouterait encore.
    hidden: usize,
}

/// La liste de Studio : comme dans T3 Code, ou les sessions épinglées puis l'arbre des projets.
enum Body {
    Inbox(inbox::Inbox),
    Tree { pinned: Vec<String>, branches: Vec<Branch> },
}

/// Les guides d'une session de l'arbre (BoardUI) : un coude vers elle, et le trait qui continue
/// vers la suivante.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Guide {
    /// La dernière session du projet (ou sa famille) : le trait s'arrête au coude.
    last: bool,
    /// Sous un coordinateur : est-ce son dernier travailleur ?
    nested: Option<bool>,
    /// Des travailleurs suivent : un trait part de sous son icône.
    parent: bool,
}

/// Les guides de sessions à la suite, d'après celles qui ont un coordinateur.
pub(crate) fn guides(nested: &[bool]) -> Vec<Guide> {
    // Un travailleur dont le coordinateur est hors de la liste se range comme les autres.
    let under = |i: usize| nested[i] && nested[..i].iter().any(|n| !n);
    (0..nested.len())
        .map(|i| {
            let follows = i + 1 < nested.len() && under(i + 1);
            Guide {
                last: !(i + 1..nested.len()).any(|j| !under(j)),
                nested: under(i).then_some(!follows),
                parent: !under(i) && follows,
            }
        })
        .collect()
}

/// La place d'une session dans la liste.
#[derive(Clone, Copy, PartialEq)]
enum Shape {
    /// Deux lignes : projet et état, puis titre.
    Card,
    /// Une ligne de l'arbre, sous son projet qui n'a plus à être dit.
    Leaf(Guide),
    /// Une ligne à la racine de l'arbre, son moteur dans la colonne des projets : une session
    /// épinglée, ou sans projet. `parent` : des travailleurs pendent dessous.
    Root { parent: bool },
}

/// La place de sessions rangées à la racine : leurs travailleurs y prennent le premier cran.
fn root_shapes(nested: &[bool]) -> Vec<Shape> {
    guides(nested)
        .into_iter()
        .map(|guide| match guide.nested {
            Some(last) => Shape::Leaf(Guide { last, nested: None, parent: false }),
            None => Shape::Root { parent: guide.parent },
        })
        .collect()
}

impl Shape {
    /// Sur une ligne, sans l'en-tête des cartes.
    fn line(self) -> bool {
        self != Self::Card
    }
}

pub struct SessionList {
    store: Entity<AgentsStore>,
    /// Sessions ajoutées par « Afficher plus », par projet ou groupe (`Branch::key`, `Section::key`).
    more: HashMap<String, usize>,
    focus: FocusHandle,
    focused: Option<String>,
    selection: Selection,
    menu: Option<OpenMenu>,
    project_menu: Option<OpenProjectMenu>,
    renaming: Option<Renaming>,
    /// La ligne sous le pointeur, et le menu « Reporter » qu'elle a ouvert.
    hover: inbox::Hover,
    snooze_menu: Option<inbox::SnoozeMenu>,
    /// Au retour du report personnalisé, ne pas rediriger le clavier vers le fil actif
    /// si la carte qui avait ouvert l’horloge a disparu.
    snooze_return: Option<(u64, String)>,
    searching: inbox::Searching,
    /// Le prochain redessin que demande l'heure.
    clock: Option<Task<()>>,
    /// Un dialogue ouvert depuis la liste lui rend le focus à sa fermeture.
    deleting: bool,
    /// Les rectangles des cartes au dernier rendu (menu au clavier, sous la carte).
    bounds: Rc<RefCell<HashMap<String, Bounds<Pixels>>>>,
    /// Le défilement de la barre latérale qui porte la liste (posé par elle sur son conteneur).
    scroll: ScrollHandle,
    /// Les enfants du dernier tour de chaque session, relus quand son journal change.
    crews: crew::CrewCache,
    _tick: Task<()>,
    _observe: [Subscription; 2],
    _missions: [Subscription; 2],
}

impl SessionList {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        crate::session_windows::observe(cx);
        let store = AgentsStore::global(cx);
        let dialogs = Dialogs::global(cx);
        let observe = [
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.subscribe_in(&dialogs, window, |this, dialogs, _: &DialogsEvent, window, cx| {
                if this.deleting && dialogs.read(cx).open.is_none() {
                    this.deleting = false;
                    if this.snooze_return.take().is_none_or(|(epoch, id)| this.snooze_card(epoch, &id, cx)) {
                        window.focus(&this.focus, cx);
                    }
                    cx.notify();
                }
            }),
        ];
        let missions = mission_badge::follow(&store, cx);
        // Le nom de la machine, sur chaque carte de Studio.
        if inser_agents::machine::name().is_none() {
            cx.spawn(async move |this, cx| {
                cx.background_spawn(async { inser_agents::machine::read() }).await;
                let _ = this.update(cx, |_, cx| cx.notify());
            })
            .detach();
        }
        Self {
            more: HashMap::new(),
            store,
            focus: cx.focus_handle().tab_stop(true),
            focused: None,
            selection: Selection::default(),
            menu: None,
            project_menu: None,
            renaming: None,
            hover: Default::default(),
            snooze_menu: None,
            snooze_return: None,
            searching: Default::default(),
            clock: None,
            deleting: false,
            bounds: Rc::default(),
            scroll: ScrollHandle::new(),
            crews: crew::CrewCache::default(),
            _tick: tick_every(NOW_EVERY, cx),
            _observe: observe,
            _missions: missions,
        }
    }

    /// La liste est celle de T3 Code, sans arbre.
    pub(crate) fn boxed(&self, cx: &App) -> bool {
        inser_ui::appearance::studio(cx) && self.store.read(cx).session_grouping == Grouping::Inbox
    }

    /// Le défilement du conteneur de la liste : la barre latérale le suit (`track_scroll`).
    pub fn scroll_handle(&self) -> ScrollHandle {
        self.scroll.clone()
    }

    /// Fait défiler le conteneur pour que la carte `id` soit entière à l'écran (`focus()` du DOM).
    fn reveal(&self, id: &str) {
        let Some(card) = self.bounds.borrow().get(id).copied() else { return };
        let view = self.scroll.bounds();
        let mut offset = self.scroll.offset();
        if card.top() < view.top() {
            offset.y += view.top() - card.top();
        } else if card.bottom() > view.bottom() {
            offset.y -= card.bottom() - view.bottom();
        } else {
            return;
        }
        offset.y = offset.y.min(px(0.0));
        self.scroll.set_offset(offset);
    }

    /// Le focus à la liste (↓ depuis le champ de recherche de la barre latérale).
    pub fn focus_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Les sessions montrées, dans l'ordre de la liste. Les groupes repliés de Studio n'en sont
    /// pas : le clavier et la sélection suivent ce qui est à l'écran.
    pub fn ids(&self, cx: &App) -> Vec<String> {
        if inser_ui::appearance::studio(cx) {
            return shown_ids(&self.studio_list(&[], cx));
        }
        self.listed_ids(cx)
    }

    /// La liste de Studio. Une recherche ou un filtre ouvre tout : un résultat ne reste pas caché
    /// dans un pli ou sous « Afficher plus », et un projet sans résultat disparaît.
    /// `closing` : les projets qui se replient encore à l'écran, montrés le temps du mouvement.
    fn studio_list(&self, closing: &[String], cx: &App) -> Body {
        let ids = self.listed_ids(cx);
        let s = self.store.read(cx);
        let states = s.display_states();
        let state = |id: &str| states.get(id).copied().unwrap_or(DisplayState::Closed);
        let parent = |id: &str| s.coordinator_in(id);
        let (panes, active) = self.panes(cx);
        let searching = !words(&s.session_query).is_empty() || !s.project_filter.is_empty();
        let in_pane = |id: &str| panes.iter().any(|pane| pane == id);
        // Le repos seul passe sous « Afficher plus ».
        let keep = |id: &str| {
            in_pane(id) || Section::of(state(id)) != Section::Recent || s.catalog.get(id).is_some_and(|e| e.pinned || e.unread)
        };
        let holds_active = |ids: &[String], open: bool| !open && active.as_ref().is_some_and(|id| ids.contains(id));
        let visible = |key: &str, ids: &[String], open: bool| -> (Vec<String>, usize) {
            // Un pli cache tout, la session ouverte aussi : sinon le clic ne ferait rien de visible
            // sur un projet qui n'a qu'elle.
            if !open {
                return (vec![], 0);
            }
            if searching {
                return (ids.to_vec(), 0);
            }
            let limit = SESSIONS_SHOWN + self.more.get(key).copied().unwrap_or_default();
            let shown = first_sessions(ids, limit, keep, parent);
            let hidden = ids.len() - shown.len();
            (shown, hidden)
        };
        match s.session_grouping {
            Grouping::Project => {
                let key = |id: &str| s.tasks.get(id).map(|t| project_key(&t.task_id, &t.repo)).unwrap_or_default();
                let added: Vec<String> = s.projects.iter().map(|path| path_key(&project_folder(path))).collect();
                let (pinned, ids) = split_pinned(&ids, |id| s.catalog.get(id).is_some_and(|e| e.pinned), parent);
                let above: Vec<String> = pinned.iter().map(|id| key(id)).collect();
                // Un projet dont toutes les sessions sont épinglées garde sa ligne, donc ses actions.
                let kept: Vec<String> = added.into_iter().chain(above.iter().filter(|key| !key.is_empty()).cloned()).collect();
                let groups = crate::sidebar::groups_of(s);
                let nodes = project_tree(&ids, &groups, &kept, &s.pinned_projects, key, parent);
                let branches = nodes
                        .into_iter()
                        .filter(|n| !searching || !n.ids.is_empty())
                        .map(|n| {
                            // Les sessions sans projet n'ont pas de ligne à replier.
                            let open = searching || n.key.is_empty() || !s.folded_projects.contains(&n.key);
                            let count_of = |section: Section| n.ids.iter().filter(|id| Section::of(state(id)) == section).count();
                            let (shown, hidden) = visible(&n.key, &n.ids, open || closing.contains(&n.key));
                            Branch {
                                open,
                                pinned_above: above.iter().filter(|key| **key == n.key).count(),
                                holds_active: holds_active(&n.ids, open),
                                count: n.ids.len(),
                                needs: count_of(Section::Needs),
                                working: count_of(Section::Working),
                                shown,
                                hidden,
                                key: n.key,
                                name: shown_project(&n.name),
                            }
                        })
                        .collect();
                Body::Tree { pinned, branches }
            }
            Grouping::Inbox => Body::Inbox(self.inbox(cx)),
        }
    }

    fn listed_ids(&self, cx: &App) -> Vec<String> {
        let s = self.store.read(cx);
        let listed: Vec<_> = s.listed_tasks().into_iter().cloned().collect();
        list_ids_by_text(
            &listed,
            |id| s.logs.get(id).map(|l| l.entries.as_slice()),
            &s.catalog,
            &s.session_query,
            &s.project_filter,
            |t| self.search_fields(s, t),
            |id| s.coordinator_in(id),
        )
    }

    /// Le volet qui montre `id` (vue sessions seulement), et l'id du volet actif.
    fn panes(&self, cx: &App) -> (Vec<String>, Option<String>) {
        let s = self.store.read(cx);
        if s.view != View::Sessions {
            return (vec![], None);
        }
        let shown = s.shown_panes();
        let active = shown.get(s.active_pane()).cloned();
        (shown, active)
    }

    fn current(&self, ids: &[String], cx: &App) -> Option<String> {
        let (_, active) = self.panes(cx);
        current_card(ids, self.focused.as_deref(), active.as_deref())
    }

    fn open(&mut self, id: &str, beside: bool, cx: &mut Context<Self>) {
        let passage = self.excerpt(id, cx).map(|found| found.passage);
        self.store.update(cx, |s, cx| s.open_session(id, beside, cx));
        if let Some(passage) = passage {
            crate::session_windows::find_passage(id, passage, cx);
        }
    }

    /// Un clic sur une carte : sélection (Ctrl, Maj) ou ouverture (Alt : à côté).
    fn pick(&mut self, id: &str, mods: Mods, window: &mut Window, cx: &mut Context<Self>) {
        let ids = self.ids(cx);
        let (_, opened) = self.panes(cx);
        window.focus(&self.focus, cx);
        self.focused = Some(id.to_string());
        match self.selection.pick(&ids, id, mods, opened.as_deref()) {
            Pick::Selected => {}
            Pick::Open { id, beside } => self.open(&id, beside, cx),
        }
        cx.notify();
    }

    fn delete(&mut self, ids: Vec<String>, cx: &mut Context<Self>) {
        if !action_offered(self.store.read(cx), &MenuAction::Delete) {
            return;
        }
        self.deleting = true;
        if ids.len() > 1 {
            show_dialog(Dialog::DeleteSessions { ids, project: None }, cx);
        } else if let Some(id) = ids.into_iter().next() {
            show_dialog(Dialog::Delete(id), cx);
        }
    }

    fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.renaming.is_some() || self.menu.is_some() || self.project_menu.is_some() || self.snooze_menu.is_some() {
            return;
        }
        let ids = self.ids(cx);
        let Some(current) = self.current(&ids, cx) else { return };
        let i = ids.iter().position(|id| *id == current).unwrap_or(0);
        let m = &e.keystroke.modifiers;
        let mods = Mods { ctrl: m.control || m.platform, shift: m.shift, alt: m.alt };
        let selection = self.selection.of(&ids);
        let Some(key) = list_key(&e.keystroke.key, mods, i, ids.len(), !selection.is_empty()) else { return };
        cx.stop_propagation();
        match key {
            ListKey::Menu => self.open_menu_below(&current, window, cx),
            ListKey::ClearSelection => self.selection.clear(),
            ListKey::Toggle => {
                let ctrl = Mods { ctrl: true, ..Default::default() };
                self.pick(&current, ctrl, window, cx);
            }
            ListKey::Delete => {
                let targets = if selection.len() > 1 { selection } else { vec![selection.first().cloned().unwrap_or(current)] };
                self.delete(targets, cx);
            }
            ListKey::SelectAll => self.selection.select_all(&ids),
            ListKey::Extend(to) => {
                self.selection.extend(&ids, &current, &ids[to]);
                self.focused = Some(ids[to].clone());
                self.reveal(&ids[to]);
            }
            ListKey::Rename => self.start_rename(&current, window, cx),
            ListKey::Move(to) => {
                self.focused = Some(ids[to].clone());
                self.reveal(&ids[to]);
            }
            ListKey::Open { beside } => self.open(&current, beside, cx),
        }
        cx.notify();
    }

    // ---------- menus ----------

    /// Le menu sous la carte (clavier).
    fn open_menu_below(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let at = self.bounds.borrow().get(id).map(|b| point(b.origin.x + px(8.0), b.bottom() + px(2.0)));
        let Some(at) = at else { return };
        self.open_menu(id, at, window, cx);
    }

    /// Le menu d'une carte au point `at` : celui de la sélection si la carte en fait partie,
    /// sinon celui de la carte (la sélection part).
    fn open_menu(&mut self, id: &str, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let ids = self.ids(cx);
        let selection = self.selection.of(&ids);
        let in_selection = selection.iter().any(|x| x == id);
        if !in_selection {
            self.selection.clear();
        }
        self.focused = Some(id.to_string());
        let many = in_selection && selection.len() > 1;
        let targets = if many { selection } else { vec![id.to_string()] };
        let checkpoint = (!many && self.store.read(cx).harness_offers("harness_fork_task"))
            .then(|| self.store.update(cx, |s, cx| s.last_checkpoint(id, cx)));
        let owner = Rc::new(());
        let receipt = if many { None } else { MenuRelease::read(id, &owner, cx) };
        let status = MenuReads { checkpoint: None, release: MenuRelease::pending(receipt.is_some()) };
        let menu = self.build_menu(id, &targets, many, status, window, cx);
        let read = (checkpoint.is_some() || receipt.is_some()).then(|| {
            use futures::future::OptionFuture;
            let source = menu.0.entity_id();
            let epoch = self.store.read(cx).epoch;
            cx.spawn_in(window, async move |this, cx| {
                let (checkpoint, release) = futures::join!(OptionFuture::from(checkpoint), OptionFuture::from(receipt));
                this.update_in(cx, |this, window, cx| {
                    let Some(open) = &this.menu else { return };
                    if open.menu.entity_id() != source {
                        return;
                    }
                    if matches!(release, Some(MenuRelease::Changed)) || this.store.read(cx).epoch != epoch {
                        this.menu = None;
                        window.focus(&this.focus, cx);
                        cx.notify();
                        return;
                    }
                    this.menu_read(MenuReads { checkpoint, release: release.unwrap_or_default() }, window, cx);
                }).ok();
            })
        });
        self.menu = Some(OpenMenu { id: id.to_string(), many, at, menu: menu.0, _dismiss: menu.1, _receipt_owner: owner, _read: read });
        cx.notify();
    }

    /// Une seule reconstruction pour le point de duplication et le reçu éventuel.
    fn menu_read(&mut self, status: MenuReads, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &self.menu else { return };
        let id = open.id.clone();
        let (menu, dismiss) = self.build_menu(&id, std::slice::from_ref(&id), false, status, window, cx);
        if let Some(open) = &mut self.menu {
            open.menu = menu;
            open._dismiss = dismiss;
        }
        cx.notify();
    }

    fn build_menu(
        &mut self,
        id: &str,
        targets: &[String],
        many: bool,
        status: MenuReads,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Entity<Menu>, Subscription) {
        let (entries, label) = {
            let s = self.store.read(cx);
            if many {
                (selection_entries(s, targets), format!("{} sessions", targets.len()))
            } else {
                (session_entries(s, id, status.checkpoint.clone()), inser_agents::session_list::session_menu_label(&shown_title(&s.title_of(id))))
            }
        };
        let weak: WeakEntity<Self> = cx.entity().downgrade();
        let targets = targets.to_vec();
        let run: RunAction = Rc::new(move |action, window, cx| {
            let targets = targets.clone();
            weak.update(cx, |this, cx| this.run(action, targets, window, cx)).ok();
        });
        let items = if many {
            menu_items(&entries, &run)
        } else {
            // US21 : « Libérer le worktree… » ouvre son dialogue, séparé d'Archiver et de Supprimer.
            let release_id = id.to_string();
            let list = cx.entity().downgrade();
            crate::session_menu::session_items_reading(self.store.read(cx), id, status.checkpoint, status.release, &run, move |_, cx| {
                // Comme pour la suppression : le dialogue garde le focus à la fermeture du menu.
                list.update(cx, |this, _| this.deleting = true).ok();
                show_dialog(Dialog::ReleaseWorktree(release_id.clone()), cx);
            })
        };
        let menu = cx.new(|cx| Menu::new(label, items, window, cx));
        let dismiss = cx.subscribe_in(&menu, window, |this, _, _: &DismissEvent, window, cx| {
            this.menu = None;
            // Le focus revient à la carte, sauf si le choix l'a posé ailleurs (renommage, dialogue).
            if this.renaming.is_none() && !this.deleting {
                window.focus(&this.focus, cx);
            }
            cx.notify();
        });
        (menu, dismiss)
    }

    /// L'action choisie dans un menu, sur la session ou la sélection.
    fn run(&mut self, action: MenuAction, ids: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
        if !action_offered(self.store.read(cx), &action) {
            return;
        }
        let Some(first) = ids.first().cloned() else { return };
        let store = self.store.clone();
        match &action {
            MenuAction::Open { beside } => self.open(&first, *beside, cx),
            MenuAction::Rename => self.start_rename(&first, window, cx),
            MenuAction::Delete => self.delete(ids, cx),
            // La session à l'écran laisse la place à la suivante.
            MenuAction::Settle(true) if self.boxed(cx) => self.park(&ids, None, cx),
            MenuAction::Snooze(until) if self.boxed(cx) => self.park(&ids, Some(*until), cx),
            MenuAction::CustomSnooze => {
                self.deleting = true;
                let list = self.boxed(cx).then(|| cx.weak_entity());
                show_dialog(Dialog::Snooze { ids, list, epoch: self.store.read(cx).epoch }, cx);
            }
            shared => {
                crate::session_menu::run_shared(shared, &ids, &store, window, cx);
            }
        }
        cx.notify();
    }

    // ---------- projets ----------

    /// Le menu d'un projet, au point `at`.
    pub(crate) fn open_project_menu(&mut self, key: &str, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let s = self.store.read(cx);
        let Some(project) = crate::sidebar::groups_of(s).into_iter().find(|g| g.key == key) else { return };
        let states = s.display_states();
        let state = |id: &str| states.get(id).copied().unwrap_or(DisplayState::Closed);
        let listed = inser_agents::thread::mission::nest_workers(&project.listed, |id| s.coordinator_in(id));
        let label = tr_format!("Project {}", "Projet {}", shown_project(&project.name));
        let entries = project_menu(&ProjectMenuInput {
            pinned: s.pinned_projects.iter().any(|k| k == key),
            quiet: quiet_sessions(&listed, state, |id| s.coordinator_in(id)),
            can_delete: s.harness_offers("harness_delete"),
            project,
        });
        let weak = cx.entity().downgrade();
        let items = entries
            .into_iter()
            .map(|entry| match entry {
                ProjectEntry::Separator => MenuItem::Separator,
                ProjectEntry::Item { label, title, disabled, danger, action } => {
                    let (weak, key) = (weak.clone(), key.to_owned());
                    let mut item = MenuItem::action(label, move |window, cx| {
                        weak.update(cx, |this, cx| this.run_project(&key, action.clone(), window, cx)).ok();
                    })
                    .disabled(disabled);
                    if let Some(title) = title {
                        item = item.title(shown_project(&title));
                    }
                    if danger { item.danger() } else { item }
                }
            })
            .collect();
        let menu = cx.new(|cx| Menu::new(label, items, window, cx));
        let dismiss = cx.subscribe_in(&menu, window, |this, _, _: &DismissEvent, window, cx| {
            this.project_menu = None;
            if !this.deleting {
                window.focus(&this.focus, cx);
            }
            cx.notify();
        });
        self.menu = None;
        self.project_menu = Some(OpenProjectMenu { key: key.to_owned(), at, menu, _dismiss: dismiss });
        cx.notify();
    }

    fn run_project(&mut self, key: &str, action: ProjectAction, window: &mut Window, cx: &mut Context<Self>) {
        let store = self.store.clone();
        match action {
            ProjectAction::NewSession => self.new_in_project(key, cx),
            ProjectAction::Pin(on) => store.update(cx, |s, cx| s.pin_project(key, on, cx)),
            ProjectAction::OpenInEditor(path) => open_in_editor(&path, window, cx),
            ProjectAction::CopyPath(path) => copy(&path, tr_format!("Copied folder path · {}", "Dossier copié : {}", shown_project(&path)), cx),
            ProjectAction::Archive(ids) => {
                store.update(cx, |s, cx| s.archive_sessions(&ids, cx));
            }
            ProjectAction::Remove { path, ids } => store.update(cx, |s, cx| s.remove_project(&path, &ids, cx)),
            ProjectAction::Delete { ids, project } => {
                if store.read(cx).harness_offers("harness_delete") {
                    self.deleting = true;
                    show_dialog(Dialog::DeleteSessions { ids, project: Some(project) }, cx);
                }
            }
        }
    }

    /// Un fil vierge, déjà rattaché au projet.
    fn new_in_project(&mut self, key: &str, cx: &mut Context<Self>) {
        let path = crate::sidebar::groups_of(self.store.read(cx)).into_iter().find(|g| g.key == key).and_then(|g| g.path);
        self.store.update(cx, |s, cx| s.new_session(path, cx));
    }

    // ---------- renommage ----------

    fn start_rename(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let title = self.store.read(cx).title_of(id);
        let input = cx.new(|cx| InputState::new(window, cx).default_value(title));
        input.update(cx, |i, cx| {
            i.focus(window, cx);
            i.select_all(window, cx);
        });
        let events = cx.subscribe_in(&input, window, |this, input, e: &InputEvent, window, cx| match e {
            InputEvent::PressEnter { .. } | InputEvent::Blur => {
                let value = input.read(cx).value().to_string();
                this.end_rename(Some(value), window, cx);
            }
            _ => {}
        });
        self.renaming = Some(Renaming { id: id.to_string(), input, _events: events });
        cx.notify();
    }

    /// Fin du renommage : le titre tapé (vide : celui du transcript), `None` si Échap. Une seule fin.
    fn end_rename(&mut self, value: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(renaming) = self.renaming.take() else { return };
        if let Some(title) = value
            && title != self.store.read(cx).title_of(&renaming.id)
        {
            self.store.update(cx, |s, cx| s.rename_session(&renaming.id, Some(&title), cx));
        }
        self.focused = Some(renaming.id);
        window.focus(&self.focus, cx);
        cx.notify();
    }

    // ---------- rendu ----------

    fn cards(&self, ids: &[String], window: &Window, cx: &App) -> Vec<Card> {
        let s = self.store.read(cx);
        let (shown, active) = self.panes(cx);
        let order = s.pane_order();
        let selection = self.selection.of(ids);
        let current = self.current(ids, cx);
        let states = s.display_states();
        // Le filet de la carte courante, comme `:focus-visible` : au clavier seulement, pas après
        // un clic (le focus que le clic pose sur la liste ne se signale pas).
        let list_focused = self.focus.is_focused(window) && window.last_input_was_keyboard();
        let menu = self.menu.as_ref();
        let studio = inser_ui::appearance::studio(cx);
        self.crews.retain(ids);
        ids.iter()
            .filter_map(|id| {
                let task = s.tasks.get(id)?;
                let pane = order.iter().position(|&i| shown.get(i) == Some(id));
                let chosen = selection.contains(id);
                let entry = s.catalog.get(id);
                let loose = is_loose(&task.task_id, &task.repo);
                Some(Card {
                    id: id.clone(),
                    title: shown_title(&s.title_of(id)),
                    coordinator: s.coordinator_in(id).map(|c| shown_title(&s.title_of(&c))),
                    state: states.get(id).copied().unwrap_or(DisplayState::Closed),
                    question: s.question_for(id).is_some(),
                    pane,
                    selected: if selection.is_empty() { pane.is_some() && active.as_deref() == Some(id) } else { chosen },
                    chosen,
                    split: s.is_split(),
                    detached: s.is_detached(id),
                    current: list_focused && current.as_deref() == Some(id),
                    menu_open: menu.is_some_and(|m| m.id == *id || (m.many && chosen)),
                    pinned: entry.is_some_and(|e| e.pinned),
                    unread: entry.is_some_and(|e| e.unread),
                    engine: task.engine.clone(),
                    crew: crew::stack_of(&self.crews, s, id, &task.engine),
                    mission: mission_badge::badged(id, cx),
                    project: if loose { tr("No project", "Sans projet").into() } else { shown_project(&repo_name(&project_folder(&task.repo))) },
                    loose,
                    since: last_activity(id, s.logs.get(id).map(|l| l.entries.as_slice())),
                    lines: if studio { changed_lines(s, id) } else { None },
                    pr: studio.then(|| s.pr_mark(id, cx)).flatten(),
                    rule: s.rule_of(id).map(str::to_owned),
                })
            })
            .collect()
    }

    fn status(&self, card: &Card, now: i64, cx: &App) -> AnyElement {
        let t = cx.tokens();
        let medium = typography::rendered_weight(inser_ui::appearance::FONT_SANS, FontWeight::MEDIUM);
        match card.state {
            DisplayState::Working => div()
                .flex()
                .items_center()
                .gap(px(4.0))
                .text_color(t.fg_muted)
                .child(status_icon(DisplayState::Working, cx))
                .child(tr("In progress", "En cours"))
                .into_any_element(),
            DisplayState::Needs => div()
                .flex()
                .items_center()
                .gap(px(4.0))
                .font_weight(medium)
                .text_color(t.diag_warning)
                .child(Icon::new(if card.question { Lucide::MessageCircle } else { Lucide::Shield }).with_size(px(12.0)))
                .child(if card.question { "Question" } else { tr("Needs approval", "À valider") })
                .into_any_element(),
            DisplayState::Failed => div().font_weight(medium).text_color(t.diag_error).child(tr("Failed", "Échec")).into_any_element(),
            _ => div().text_role(typography::ROW_TIMESTAMP, cx).text_color(t.fg_faint).child(ago(card.since, now)).into_any_element(),
        }
    }

    /// L'état d'une session sur une ligne : une icône, ou l'âge au repos. Le texte reste dans la
    /// description accessible de la ligne.
    fn mark(&self, card: &Card, now: i64, cx: &App) -> AnyElement {
        let t = cx.tokens();
        let icon = |icon: Lucide, color: gpui_kit::Rgba| div().text_color(color).child(Icon::new(icon).with_size(px(13.0))).into_any_element();
        match card.state {
            DisplayState::Working => status_icon(DisplayState::Working, cx).into_any_element(),
            DisplayState::Needs => icon(if card.question { Lucide::MessageCircle } else { Lucide::Shield }, t.diag_warning),
            DisplayState::Failed => icon(Lucide::CircleAlert, t.diag_error),
            // « maintenant » prendrait la place du titre.
            _ if card.since.is_some_and(|since| now - since < 60_000) => {
                div().text_role(typography::ROW_TIMESTAMP, cx).text_color(t.fg_faint).child("<1m").into_any_element()
            }
            _ => self.status(card, now, cx),
        }
    }

    fn card(&self, card: Card, shape: Shape, now: i64, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let studio = inser_ui::appearance::studio(cx);
        let tone = card_tone(card.chosen, card.selected, card.pane, card.menu_open);
        let icon = if card.coordinator.is_some() {
            Lucide::CornerDownRight
        } else if card.loose {
            Lucide::SquareDashed
        } else {
            Lucide::Folder
        };
        let title_color = if card.pane.is_some() || card.unread {
            t.fg
        } else {
            t.fg_soft
        };
        let bounds = self.bounds.clone();
        let id = card.id.clone();
        let (click_id, menu_id) = (id.clone(), id.clone());
        let renaming = self.renaming.as_ref().filter(|r| r.id == card.id).map(|r| r.input.clone());
        let project = project_line(&card.project, card.coordinator.as_deref());
        // Au repos, les lignes modifiées disent plus que l'âge, et la place manque pour les deux.
        let told = card.lines.is_some() && Section::of(card.state) == Section::Recent;
        // Finir avec une session tient en un clic, sauf si elle travaille ou attend une réponse.
        let archivable = shape.line() && renaming.is_none() && !matches!(card.state, DisplayState::Working | DisplayState::Needs);
        let row = SharedString::from(format!("agents-session-row-{id}"));
        let archive_id = id.clone();
        let status = match shape {
            Shape::Card => self.status(&card, now, cx),
            _ => self.mark(&card, now, cx),
        };
        let title: SharedString = card.title.into();
        let state = match card.state {
            DisplayState::Needs if card.question => tr("Pending question", "Question en attente"),
            DisplayState::Needs => tr("Pending approval", "Approbation en attente"),
            _ => session_status(card.state, self.store.read(cx).logs.get(&card.id), &t).label,
        };
        let detached = tr("Session open in another window", "Session ouverte dans une autre fenêtre");
        let mut description = match &card.crew {
            Some(stack) => format!("{project} · {state} · {}", stack.spoken()),
            None => format!("{project} · {} · {state}", card.engine),
        };
        if card.detached {
            description.push_str(" · ");
            description.push_str(detached);
        }
        if card.mission {
            description.push_str(" · ");
            description.push_str(mission_badge::spoken());
        }
        if let Some(pr) = card.pr {
            description.push_str(" · ");
            description.push_str(&pr.spoken());
        }
        if let Some(rule) = &card.rule {
            description.push_str(" · ");
            description.push_str(&rule_origin(rule));
        }
        let pin = || div().flex_none().text_color(t.fg_faint).child(Icon::new(Lucide::Pin).with_size(px(11.0)));
        let mut status = Some(div().flex_none().flex().items_center().child(status));
        // Sous son projet, une session n'a plus à le dire : sa première ligne disparaît.
        let head = (shape == Shape::Card).then(|| {
                div()
                    .h(px(18.0))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .text_role(typography::CAPTION, cx)
                    .child(div().flex_none().text_color(t.fg_faint).child(Icon::new(icon).with_size(px(13.0))))
                    .child(div().min_w_0().flex_1().truncate().text_color(t.fg_muted).child(overflow_text("project", project)))
                    .when(card.pinned, |d| d.child(pin()))
                    .children(status.take())
        });
        div()
            .id(SharedString::from(format!("agents-session-card-{id}")))
            .when(self.renaming.is_none() && self.selection.picked.is_empty(), |el| {
                crate::session_windows::drag::source(el, id.clone(), title.to_string(), window)
            })
            .test_support()
            // Pendant le renommage, le clic ne fait rien : la carte n'est plus un bouton, seul son champ est exposé.
            .when(renaming.is_none(), |d| d.role(gpui_kit::Role::Button).cursor_pointer())
            .aria_label(title.clone())
            .aria_description(description)
            .aria_selected(card.selected)
            .group(row.clone())
            .relative()
            .flex()
            .flex_none()
            .map(|d| match shape {
                Shape::Card => d.flex_col().gap(px(2.0)).px(px(if studio { 10.0 } else { 8.0 })).py(px(6.0)),
                // Le filet de 1 px de la ligne est compris dans ces marges.
                Shape::Leaf(guide) => d
                    .h(px(LINE))
                    .items_center()
                    .gap(px(6.0))
                    .pl(px(if guide.nested.is_some() { LEAF_X + NEST } else { LEAF_X } - 1.0))
                    .pr(px(9.0))
                    .child(guide_lines(guide, t.veil(GUIDE))),
                Shape::Root { parent } => d
                    .h(px(LINE))
                    .items_center()
                    .gap(px(6.0))
                    .pl(px(ROOT_X - 1.0))
                    .pr(px(9.0))
                    .when(parent, |d| d.child(trunk(GUIDE_X, LINE / 2.0 + 7.0, t.veil(GUIDE)))),
            })
            .rounded(px(if studio { Control::XL.radius } else { 7.0 }))
            .border_1()
            .border_color(if card.current { gpui_kit::Hsla::from(t.accent_line) } else { gpui_kit::transparent_black() })
            .when(card.coordinator.is_some() && !shape.line(), |d| d.ml(px(12.0)))
            .map(|d| match tone {
                CardTone::Chosen => d.bg(t.selection),
                CardTone::Selected => d.bg(t.raised),
                // Studio : le volet voisin reste un cran sous la session active.
                CardTone::Pane => d.bg(if studio { t.veil(0.04) } else { t.panel_active }),
                CardTone::MenuOpen => d.bg(t.chrome_hover),
                CardTone::Plain => d.hover(move |s| s.bg(t.chrome_hover)),
            })
            .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                if this.renaming.as_ref().is_some_and(|r| r.id == click_id) {
                    return;
                }
                let m = e.modifiers();
                let mods = Mods { ctrl: m.control || m.platform, shift: m.shift, alt: m.alt };
                this.pick(&click_id, mods, window, cx);
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.open_menu(&menu_id, e.position, window, cx);
                }),
            )
            // Le rectangle de la carte, pour poser le menu dessous au clavier.
            .child(
                canvas(move |b, _, _| bounds.borrow_mut().insert(id, b), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            .children(head)
            .when(shape.line(), |d| {
                let engines = crew::engines(&card.id, &card.engine, card.crew.as_ref(), cx);
                // À la racine, le moteur se centre dans la case de l'icône des projets.
                d.child(if matches!(shape, Shape::Root { .. }) {
                    div().flex().flex_none().min_w(px(MONOGRAM)).justify_center().child(engines).into_any_element()
                } else {
                    engines
                })
            })
            .child(
                div()
                    .when(shape.line(), |d| d.min_w_0().flex_1())
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .when(card.unread, |d| d.child(div().flex_none().size(px(6.0)).rounded_full().bg(t.accent)))
                    .map(|d| match renaming {
                        Some(input) => d.child(rename_field(&input, window, cx)),
                        None => d.child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .truncate()
                                .text_role(typography::sidebar_row(cx), cx)
                                .text_color(title_color)
                                .child(overflow_text("title", title)),
                        ),
                    })
                    .when(card.detached, |d| {
                        d.child(
                            div()
                                .id(SharedString::from(format!("agents-session-detached-{}", card.id)))
                                .test_support()
                                .role(gpui_kit::Role::Label)
                                .aria_label(detached)
                                .flex_none()
                                .text_color(t.fg_muted)
                                .tooltip(|w, cx| inser_ui::primitives::tooltip(
                                    tr("Click to bring this session’s window to the front", "Cliquer pour afficher la fenêtre de cette session au premier plan"),
                                    w, cx,
                                ))
                                .child(Icon::new(Lucide::ExternalLink).with_size(px(12.0))),
                        )
                    })
                    .when_some(card.rule, |d, rule| d.child(rule_glyph(&card.id, &rule, cx)))
                    .when(card.mission, |d| d.child(mission_badge::badge(&card.id, cx)))
                    .when_some(card.pane.filter(|_| card.split), |d, pane| {
                        d.child(
                            div()
                                .flex_none()
                                .rounded(px(4.0))
                                .border_1()
                                .border_color(t.hairline)
                                .px(px(4.0))
                                .text_role(typography::MICRO.mono(), cx)
                                .text_color(t.fg_muted)
                                .child((pane + 1).to_string()),
                        )
                    })
                    .map(|d| {
                        let lines = card.lines.map(|(add, del)| {
                            div()
                                .id(SharedString::from(format!("agents-session-lines-{}", card.id)))
                                .test_support()
                                .flex()
                                .flex_none()
                                .gap(px(4.0))
                                .text_role(typography::CAPTION.tabular(), cx)
                                .when(add > 0, |d| d.child(div().text_color(t.git_added).child(format!("+{add}"))))
                                .when(del > 0, |d| d.child(div().text_color(t.git_deleted).child(format!("−{del}"))))
                        });
                        match shape {
                            Shape::Card => d
                                .children(lines)
                                .children(card.pr.map(|pr| pr_glyph(&card.id, pr, cx)))
                                .child(crew::engines(&card.id, &card.engine, card.crew.as_ref(), cx)),
                            // Au survol, « Archiver » prend la place de ces repères.
                            Shape::Leaf(_) | Shape::Root { .. } => d.child(
                                div()
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .gap(px(6.0))
                                    .when(archivable, |d| d.group_hover(row.clone(), |d| d.opacity(0.0)))
                                    .children(lines)
                                    .children(card.pr.map(|pr| pr_glyph(&card.id, pr, cx)))
                                    // Dans leur groupe, les épinglées n'ont plus à le dire.
                                    .when(card.pinned && !matches!(shape, Shape::Root { .. }), |d| d.child(pin()))
                                    .children(status.filter(|_| !told)),
                            ),
                        }
                    }),
            )
            .when(archivable, |d| {
                let label = tr("Archive session", "Archiver la session").into();
                d.child(
                    row_button(format!("agents-session-archive-{}", card.id), Lucide::Archive, label, &row, cx)
                        .right(px(3.0))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.store.update(cx, |s, cx| s.archive_session(&archive_id, cx));
                        })),
                )
            })
            .into_any_element()
    }

    /// L'avancement du repli des projets de l'arbre, relu à chaque image. Absent : fermé, au repos.
    fn reveals(&self, window: &mut Window, cx: &mut Context<Self>) -> HashMap<String, Reveal> {
        let s = self.store.read(cx);
        if !inser_ui::appearance::studio(cx) || s.session_grouping != Grouping::Project {
            return HashMap::new();
        }
        let searching = !words(&s.session_query).is_empty() || !s.project_filter.is_empty();
        let projects: Vec<(String, bool)> =
            crate::sidebar::groups_of(s).into_iter().map(|g| (s.folded_projects.contains(&g.key), g.key)).map(|(folded, key)| (key, !folded)).collect();
        projects
            .into_iter()
            .filter_map(|(key, open)| {
                let shown = crate::view::fold_reveal(format!("agents-project-reveal-{key}"), open, window, cx);
                // Une recherche ouvre tout, sans mouvement à chaque lettre.
                if searching { Some((key, Reveal { open: true, shown: 1.0 })) } else { shown.map(|shown| (key, Reveal { open, shown })) }
            })
            .collect()
    }

    /// Un projet de l'arbre, d'après le Tree View de BoardUI : son icône, son nom et, au bout, le
    /// chevron ; ses sessions pendent à des branches coudées qui partent de sous l'icône. Il porte
    /// ses actions (« ⋯ », clic droit, « + ») ; vide, il propose sa première session. `shown` :
    /// l'avancement de son repli, de 0 à 1.
    fn branch(&self, branch: &Branch, cards: Vec<AnyElement>, shown: f32, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let Branch { open, holds_active, count, needs, working, hidden, pinned_above, .. } = *branch;
        let name: SharedString = branch.name.clone().into();
        let group = SharedString::from(format!("agents-project-{}", branch.key));
        let (fold_key, menu_key, more_key, new_key) = (branch.key.clone(), branch.key.clone(), branch.key.clone(), branch.key.clone());
        let pinned = self.store.read(cx).pinned_projects.contains(&branch.key);
        let menu_open = self.project_menu.as_ref().is_some_and(|m| m.key == branch.key);
        let new_label = tr_format!("New session in {name}", "Nouvelle session dans {name}");
        let mut spoken = vec![match count {
            0 => tr("No sessions", "Aucune session").to_owned(),
            1 => "1 session".to_owned(),
            n => format!("{n} sessions"),
        }];
        if needs > 0 {
            spoken.push(tr_format!("{needs} to review", "{needs} à traiter"));
        }
        if working > 0 {
            spoken.push(tr_format!("{working} in progress", "{working} en cours"));
        }
        if pinned_above > 0 {
            spoken.push(if pinned_above == 1 { tr("1 pinned", "1 épinglée").into() } else { tr_format!("{pinned_above} pinned", "{pinned_above} épinglées") });
        }
        if holds_active {
            spoken.push(tr("contains the open session", "contient la session ouverte").into());
        }
        let count_mark = |icon: AnyElement, n: usize| div().flex().flex_none().items_center().gap(px(3.0)).child(icon).child(n.to_string());
        let empty = open && count == 0 && pinned_above == 0;
        let rows = cards.len() + usize::from(empty) + usize::from(hidden > 0);
        let row = div()
            .id(group.clone())
            .test_support()
            .role(gpui_kit::Role::Button)
            .aria_label(tr_format!("Project {name}", "Projet {name}"))
            .aria_description(spoken.join(" · "))
            .aria_expanded(open)
            .group(group.clone())
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.0))
            .h(px(LINE))
            .pl(px(ROOT_X))
            .pr(px(CHEVRON_ROOM))
            .rounded(px(Control::LG.radius))
            .text_role(typography::LABEL, cx)
            .text_color(t.fg_soft)
            .cursor_pointer()
            .when(holds_active, |d| d.bg(t.raised).text_color(t.fg))
            .when(menu_open, |d| d.bg(t.chrome_hover).text_color(t.fg))
            .hover(move |d| d.bg(t.chrome_hover).text_color(t.fg))
            .on_click(cx.listener(move |this, _, _, cx| this.store.update(cx, |s, cx| s.toggle_project(&fold_key, cx))))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener({
                    let key = menu_key.clone();
                    move |this, e: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        this.open_project_menu(&key, e.position, window, cx);
                    }
                }),
            )
            // Le départ des branches, de sous l'icône au bas de la ligne.
            .when(!cards.is_empty(), |d| {
                d.child(div().absolute().left(px(GUIDE_X)).top(px(LINE / 2.0 + 10.0)).bottom_0().w(px(1.0)).bg(t.veil(GUIDE)).opacity(shown))
            })
            .child(monogram_tile(&branch.name, MONOGRAM, cx))
            // Au survol, le nom laisse leur place aux deux boutons.
            .child(div().min_w_0().flex_1().truncate().group_hover(group.clone(), |d| d.mr(px(42.0))).child(overflow_text("project", name)))
            // Replié, le projet dit ce que ses sessions ne montrent plus.
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.0))
                    .text_role(typography::CAPTION.tabular(), cx)
                    .text_color(t.fg_faint)
                    .when(menu_open, |d| d.opacity(0.0))
                    .group_hover(group.clone(), |d| d.opacity(0.0))
                    .when(!open && needs > 0, |d| {
                        d.child(count_mark(Icon::new(Lucide::Shield).with_size(px(12.0)).into_any_element(), needs).text_color(t.diag_warning))
                    })
                    .when(!open && working > 0, |d| d.child(status_icon(DisplayState::Working, cx)))
                    .when(pinned, |d| d.child(Icon::new(Lucide::Pin).with_size(px(11.0))))
                    .when(!open && count > 0, |d| d.child(count.to_string())),
            )
            .child(
                row_button(format!("agents-project-menu-{}", branch.key), Lucide::Ellipsis, tr("Project actions", "Actions du projet").into(), &group, cx)
                    .right(px(CHEVRON_ROOM + 22.0))
                    .when(menu_open, |d| d.opacity(1.0))
                    .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                        cx.stop_propagation();
                        this.open_project_menu(&menu_key, e.position(), window, cx);
                    })),
            )
            .child(
                row_button(format!("agents-project-new-{}", branch.key), Lucide::Plus, new_label.clone().into(), &group, cx)
                    .right(px(CHEVRON_ROOM))
                    .when(menu_open, |d| d.opacity(1.0))
                    .on_click(cx.listener({
                        let key = new_key.clone();
                        move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.new_in_project(&key, cx);
                        }
                    })),
            )
            // Toujours là, au bord : ce que fait un clic sur la ligne. Il tourne avec le repli.
            .child(
                div().absolute().right(px(8.0)).top_0().h_full().flex().items_center().text_color(t.fg_faint).child(
                    Icon::new(Lucide::ChevronRight)
                        .with_size(px(13.0))
                        .transform(gpui_kit::Transformation::rotate(gpui_kit::percentage(0.25 * shown))),
                ),
            );
        // L'écart avant la première ligne est dans le cadre : le trait des branches le franchit sans
        // être rogné. La hauteur est comptée, toutes les lignes ont la même.
        let height = rows as f32 * (LINE + ROW_GAP);
        div()
            .flex()
            .flex_none()
            .flex_col()
            .child(row)
            .when(rows > 0 && shown > 0.0, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_none()
                        .flex_col()
                        .gap(px(ROW_GAP))
                        .pt(px(ROW_GAP))
                        .when(shown < 1.0, |d| d.h(px(height * shown)).overflow_hidden().opacity(shown))
                        .children(cards)
                        .when(empty, |d| {
                            d.child(
                                list_link(format!("agents-project-first-{new_key}"), Lucide::Plus, tr("New session", "Nouvelle session").into(), LEAF_X, cx)
                                    .aria_label(new_label)
                                    .on_click(cx.listener(move |this, _, _, cx| this.new_in_project(&new_key, cx))),
                            )
                        })
                        .children(self.more_link(&more_key, hidden, LEAF_X, cx)),
                )
            })
            .into_any_element()
    }

    /// « Afficher n de plus », sous un projet ou un groupe ; rien quand tout est montré.
    fn more_link(&self, key: &str, hidden: usize, left: f32, cx: &mut Context<Self>) -> Option<AnyElement> {
        let page = hidden.min(SESSIONS_PAGE);
        let key = key.to_owned();
        (hidden > 0).then(|| {
            list_link(format!("agents-more-{key}"), Lucide::ChevronDown, tr_format!("Show {page} more", "Afficher {page} de plus").into(), left, cx)
                .on_click(cx.listener(move |this, _, _, cx| {
                    *this.more.entry(key.clone()).or_default() += SESSIONS_PAGE;
                    cx.notify();
                }))
                .into_any_element()
        })
    }

    /// Sous la liste, le lien vers la page Archivées des réglages (AC-2.3), avec leur nombre.
    fn archived_link(&self, count: usize, cx: &mut Context<Self>) -> Option<AnyElement> {
        if count == 0 {
            return None;
        }
        let t = *cx.tokens();
        let studio = inser_ui::appearance::studio(cx);
        Some(
            div()
                .id("agents-archived-link")
                .role(gpui_kit::Role::Link)
                .aria_label(tr("Archived", "Archivées"))
                .mt(px(if studio { 16.0 } else { 8.0 }))
                .control(Control::LG, (28.0, 7.0), cx)
                .w_full()
                .flex()
                .items_center()
                .gap(px(6.0))
                .px(px(if studio { 11.0 } else { 8.0 }))
                .text_role(typography::sidebar_row(cx), cx)
                .text_color(t.fg_muted)
                .cursor_pointer()
                .hover(move |s| s.bg(t.chrome_hover).text_color(t.fg))
                .tooltip(|w, cx| inser_ui::primitives::tooltip(tr("Settings → Archived · search, reopen, or restore", "Réglages → Archivées : chercher, rouvrir, restaurer"), w, cx))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.store.update(cx, |s, cx| s.open_settings(Some(SettingsPage::Named(NamedPage::Archived)), cx));
                }))
                .child(div().flex_none().child(Icon::new(Lucide::Archive).with_size(px(13.0))))
                .child(div().flex_1().child(tr("Archived", "Archivées")))
                .child(div().text_role(typography::CAPTION.tabular(), cx).text_color(t.fg_faint).child(count.to_string()))
                .child(div().flex_none().child(Icon::new(Lucide::ChevronRight).with_size(px(13.0))))
                .into_any_element(),
        )
    }
}

/// Le repli d'un projet à cet instant : voulu ouvert ou non, et montré de 0 à 1.
struct Reveal {
    open: bool,
    shown: f32,
}

/// Hauteur d'une ligne de l'arbre, et l'écart entre deux lignes.
const LINE: f32 = Control::LG.size;
const ROW_GAP: f32 = 2.0;
/// La colonne de la racine : l'icône d'un projet, ou le moteur d'une session sans projet.
const ROOT_X: f32 = 10.0;
const MONOGRAM: f32 = 16.0;
/// La place du chevron au bout de la ligne d'un projet.
const CHEVRON_ROOM: f32 = 27.0;
/// Le trait des branches, au milieu de l'icône du projet, et l'icône d'une session, au bout du
/// coude.
const GUIDE_X: f32 = ROOT_X + MONOGRAM / 2.0;
const LEAF_X: f32 = 32.0;
/// Force des traits : présents sans disputer l'œil aux titres.
const GUIDE: f32 = 0.2;
/// Retrait d'un travailleur sous son coordinateur : son trait part du milieu de l'icône de celui-ci.
const NEST: f32 = 20.0;

/// Les branches d'une ligne : un coude arrondi par niveau, et le trait qui continue quand une autre
/// session suit. Les traits débordent en haut pour franchir l'écart entre deux lignes.
fn guide_lines(guide: Guide, color: gpui_kit::Rgba) -> gpui_kit::Div {
    const RADIUS: f32 = 7.0;
    // Positions depuis l'intérieur du filet de la ligne.
    let (middle, top) = (LINE / 2.0 - 1.0, -1.0 - ROW_GAP);
    let elbow = |x: f32| {
        div().absolute().left(px(x - 1.0)).top(px(top)).h(px(middle - top)).w(px(LEAF_X - GUIDE_X - 3.0))
            .border_l_1().border_b_1().border_color(color).rounded_bl(px(RADIUS))
    };
    let line = |x: f32, from: f32| trunk(x, from, color);
    let layer = div().absolute().inset_0();
    let child_x = GUIDE_X + NEST;
    match guide.nested {
        None => layer
            .child(elbow(GUIDE_X))
            .when(!guide.last, |d| d.child(line(GUIDE_X, middle - RADIUS)))
            .when(guide.parent, |d| d.child(line(child_x, middle + 8.0))),
        Some(last) => layer
            .when(!guide.last, |d| d.child(line(GUIDE_X, top)))
            .child(elbow(child_x))
            .when(!last, |d| d.child(line(child_x, middle - RADIUS))),
    }
}

/// Un trait vertical à `x`, de `from` au bas de la ligne ; mesuré depuis l'intérieur de son filet.
fn trunk(x: f32, from: f32, color: gpui_kit::Rgba) -> gpui_kit::Div {
    div().absolute().left(px(x - 1.0)).top(px(from)).bottom(px(-1.0)).w(px(1.0)).bg(color)
}

/// Le titre du groupe des sessions épinglées, au-dessus des projets.
fn pinned_heading(cx: &App) -> AnyElement {
    let label = tr("Pinned", "Épinglées");
    div()
        .id("agents-pinned-heading")
        .test_support()
        .role(gpui_kit::Role::Heading)
        .aria_label(label)
        .flex()
        .flex_none()
        .items_center()
        .h(px(Control::LG.size))
        .px(px(11.0))
        .text_role(typography::CAPTION, cx)
        .text_color(cx.tokens().fg_muted)
        .child(label)
        .into_any_element()
}

/// La dernière PR connue d'une session : son icône, teintée par son état ; le numéro et l'état en
/// infobulle. Rien n'est relu ici, la fiche de la session s'en charge.
fn pr_glyph(id: &str, pr: PrMark, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    let (icon, color) = match pr.state {
        PrMarkState::Merged => (Lucide::GitMerge, t.term.magenta),
        PrMarkState::Closed => (Lucide::GitPullRequestClosed, t.fg_faint),
        PrMarkState::Draft => (Lucide::GitPullRequestDraft, t.fg_faint),
        PrMarkState::Unread => (Lucide::GitPullRequest, t.fg_faint),
        PrMarkState::Open => (Lucide::GitPullRequest, t.git_added),
    };
    let spoken: SharedString = pr.spoken().into();
    div()
        .id(SharedString::from(format!("agents-session-pr-{id}")))
        .test_support()
        .role(gpui_kit::Role::Label)
        .aria_label(spoken.clone())
        .flex_none()
        .text_color(color)
        .tooltip(move |w, cx| inser_ui::primitives::tooltip(spoken.clone(), w, cx))
        .child(Icon::new(icon).with_size(px(12.0)))
        .into_any_element()
}

fn rule_origin(rule: &str) -> String {
    tr_format!("Started by the rule “{rule}”", "Lancée par la règle « {rule} »")
}

/// La session vient d'une règle programmée, partie sans l'utilisateur : son icône, son nom en infobulle.
fn rule_glyph(id: &str, rule: &str, cx: &App) -> AnyElement {
    let spoken: SharedString = rule_origin(rule).into();
    div()
        .id(SharedString::from(format!("agents-session-rule-{id}")))
        .test_support()
        .role(gpui_kit::Role::Label)
        .aria_label(spoken.clone())
        .flex_none()
        .text_color(cx.tokens().fg_faint)
        .tooltip(move |w, cx| inser_ui::primitives::tooltip(spoken.clone(), w, cx))
        .child(Icon::new(Lucide::CalendarClock).with_size(px(12.0)))
        .into_any_element()
}

/// Les sessions à l'écran, dans l'ordre du clavier.
fn shown_ids(body: &Body) -> Vec<String> {
    match body {
        Body::Tree { pinned, branches } => pinned.iter().chain(branches.iter().flat_map(|b| &b.shown)).cloned().collect(),
        Body::Inbox(inbox) => inbox.ids().cloned().collect(),
    }
}

/// Un bouton de ligne, visible au survol de son groupe ; l'appelant le pose (`right`).
fn row_button(
    id: String,
    icon: Lucide,
    label: SharedString,
    group: &SharedString,
    cx: &App,
) -> impl StatefulInteractiveElement + Styled + IntoElement + gpui_kit::prelude::FluentBuilder + use<> {
    let t = *cx.tokens();
    div()
        .id(SharedString::from(id))
        .test_support()
        .role(gpui_kit::Role::Button)
        .aria_label(label.clone())
        .absolute()
        .size(px(Control::SM.size))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(Control::SM.radius))
        .text_color(t.fg_muted)
        .cursor_pointer()
        .opacity(0.0)
        .group_hover(group.clone(), |d| d.opacity(1.0))
        .hover(move |d| d.bg(t.chrome_hover).text_color(t.fg))
        .tooltip(move |w, cx| inser_ui::primitives::tooltip(label.clone(), w, cx))
        .child(Icon::new(icon).with_size(px(14.0)))
}

/// Une action posée dans la liste comme une ligne, en retrait de `left`.
fn list_link(id: String, icon: Lucide, label: SharedString, left: f32, cx: &App) -> impl StatefulInteractiveElement + Styled + IntoElement + gpui_kit::prelude::FluentBuilder + use<> {
    let t = *cx.tokens();
    div()
        .id(SharedString::from(id))
        .test_support()
        .role(gpui_kit::Role::Button)
        .aria_label(label.clone())
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.0))
        .h(px(LINE))
        .pl(px(left))
        .pr(px(10.0))
        .rounded(px(Control::LG.radius))
        .text_role(typography::sidebar_row(cx), cx)
        .text_color(t.fg_faint)
        .cursor_pointer()
        .hover(move |d| d.bg(t.chrome_hover).text_color(t.fg))
        .child(Icon::new(icon).with_size(px(13.0)))
        .child(div().min_w_0().flex_1().truncate().child(label))
}

/// Les lignes modifiées d'une session au repos, d'après le relevé déjà chargé : la liste ne lance
/// pas de lecture. Rien pour un relevé partiel, dont le total serait faux.
fn changed_lines(s: &AgentsStore, id: &str) -> Option<(u64, u64)> {
    // Pendant une relecture, le relevé d'avant reste affiché : la ligne ne clignote pas.
    let (ChangesSlot::Ready { data } | ChangesSlot::Loading { data: Some(data) }) = s.changes.get(id)? else { return None };
    if data.state != ChangesState::Ready || data.truncated {
        return None;
    }
    let total = data.files.iter().fold((0, 0), |(add, del), f| (add + u64::from(f.add), del + u64::from(f.del)));
    (total != (0, 0)).then_some(total)
}

/// Le champ du titre dans la carte : la hauteur de ligne du titre (à l'échelle du texte, la
/// carte ne saute pas au renommage), `panel`, filet `hairline` (`accent-line` au focus) ;
/// Entrée ou la perte du focus enregistrent, Échap annule.
fn rename_field(input: &Entity<InputState>, _window: &Window, cx: &mut Context<SessionList>) -> AnyElement {
    let t = *cx.tokens();
    div()
        .id("agents-session-rename")
        .test_support()
        .min_w_0()
        .flex_1()
        .h(typography::scaled(if inser_ui::appearance::studio(cx) { typography::leading::ROW_PX } else { typography::leading::COMPACT_PX }, cx))
        .flex()
        .items_center()
        .rounded(px(4.0))
        .border_1()
        .border_color(t.hairline)
        .bg(t.panel)
        .px(px(4.0))
        .text_role(typography::sidebar_row(cx).leading(typography::Leading::Inherit), cx)
        .text_color(t.fg)
        // Ni la liste ni la fenêtre ne voient Échap : il annule.
        .capture_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
            if e.keystroke.key == "escape" {
                cx.stop_propagation();
                this.end_rename(None, window, cx);
            }
        }))
        .on_click(|_, _, cx| cx.stop_propagation())
        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
        .child(inser_ui::field::bare_input(input, typography::sidebar_row(cx), cx).w_full())
        .into_any_element()
}

impl Focusable for SessionList {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for SessionList {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let reveals = self.reveals(window, cx);
        let studio = inser_ui::appearance::studio(cx).then(|| {
            let closing: Vec<String> = reveals.iter().filter(|(_, r)| !r.open).map(|(key, _)| key.clone()).collect();
            self.studio_list(&closing, cx)
        });
        let ids = match &studio {
            Some(body) => shown_ids(body),
            None => self.ids(cx),
        };
        // Une carte partie (archivée, supprimée, filtrée) quitte la sélection.
        let kept = self.selection.of(&ids);
        if kept.len() != self.selection.picked.len() {
            self.selection.picked = kept;
        }
        // Le renommage d'une carte partie s'arrête.
        if self.renaming.as_ref().is_some_and(|r| !ids.contains(&r.id)) {
            self.renaming = None;
        }
        let (any_listed, searching, filtered, archived) = {
            let s = self.store.read(cx);
            let archived = archived_ids(&s.catalog, |id| s.tasks.contains_key(id)).len();
            (!s.listed_tasks().is_empty(), !words(&s.session_query).is_empty(), !s.project_filter.is_empty(), archived)
        };
        let archived_link = self.archived_link(archived, cx);
        // Des groupes tous repliés gardent leurs en-têtes : la liste n'est pas vide pour autant.
        let nothing = match &studio {
            Some(Body::Tree { pinned, branches }) => pinned.is_empty() && branches.is_empty(),
            Some(Body::Inbox(inbox)) => inbox.is_empty(),
            None => ids.is_empty(),
        };
        let menu = self
            .menu
            .as_ref()
            .map(|m| (m.menu.clone(), m.at))
            .or_else(|| self.project_menu.as_ref().map(|m| (m.menu.clone(), m.at)))
            .or_else(|| self.snooze_menu.as_ref().map(|m| (m.menu.clone(), m.at)))
            .map(|(menu, at)| menu_popup(menu, at, MenuPlacement::At).into_any_element());
        let boxed = matches!(studio, Some(Body::Inbox(_)));
        if nothing && boxed {
            return self.inbox_empty(menu, cx);
        }
        // Les archivées sont dans les réglages, comme dans T3 Code.
        let archived_link = archived_link.filter(|_| !boxed);
        if nothing {
            let store = self.store.clone();
            let empty = empty_text(any_listed, archived > 0, searching);
            return div()
                .id(SESSION_LIST_ID)
                .flex()
                .flex_col()
                .when_some(empty, |d, empty| {
                    d.child(
                        div()
                            .id("agents-list-empty")
                            .role(gpui_kit::Role::Heading)
                            .aria_label(empty)
                            .px(px(if inser_ui::appearance::studio(cx) { 11.0 } else { 8.0 }))
                            .py(px(6.0))
                            .text_role(typography::sidebar_row(cx), cx)
                            .text_color(t.fg_faint)
                            .child(empty),
                    )
                })
                // Rien encore : le premier pas est d'ajouter un projet.
                .when(studio.is_some() && !any_listed, |d| {
                    let store = self.store.clone();
                    d.child(
                        list_link("agents-list-add-project".into(), Lucide::FolderPlus, tr("Add project", "Ajouter un projet").into(), 10.0, cx)
                            .on_click(move |_, _, cx| store.update(cx, |s, cx| s.set_adding_project(true, cx))),
                    )
                })
                .when(any_listed && filtered, |d| {
                    d.child(
                        div()
                            .id("agents-list-all-projects")
                            .role(gpui_kit::Role::Button)
                            .aria_label(tr("All projects", "Tous les projets"))
                            .mx(px(4.0))
                            .control(Control::LG, (28.0, 7.0), cx)
                            .flex()
                            .items_center()
                            .px(px(8.0))
                            .text_role(typography::sidebar_row(cx), cx)
                            .text_color(t.fg_soft)
                            .cursor_pointer()
                            .hover(move |s| s.bg(t.chrome_hover).text_color(t.fg))
                            .on_click(move |_, _, cx| store.update(cx, |s, cx| s.toggle_project_filter(None, cx)))
                            .child(tr("All projects", "Tous les projets")),
                    )
                })
                .children(archived_link)
                .into_any_element();
        }
        let now = inser_agents::now_ms();
        let mut cards = self.cards(&ids, window, cx).into_iter().peekable();
        let mut rendered: Vec<AnyElement> = vec![];
        if let Some(Body::Inbox(inbox)) = &studio {
            let cards: Vec<Card> = std::iter::from_fn(|| cards.next()).collect();
            rendered = self.inbox_rows(inbox, cards, window, cx);
        } else if let Some(body) = &studio {
            let mut take = |ids: &[String]| -> Vec<Card> { std::iter::from_fn(|| cards.next_if(|card| ids.contains(&card.id))).collect() };
            match body {
                Body::Inbox(_) => {}
                Body::Tree { pinned, branches } => {
                    let nested = |cards: &[Card]| cards.iter().map(|c| c.coordinator.is_some()).collect::<Vec<_>>();
                    if !pinned.is_empty() {
                        rendered.push(pinned_heading(cx));
                        let cards = take(pinned);
                        let shapes = root_shapes(&nested(&cards));
                        rendered.extend(cards.into_iter().zip(shapes).map(|(card, shape)| self.card(card, shape, now, window, cx)));
                        // Le même écart qu'entre deux groupes, avant le premier projet.
                        rendered.push(div().flex_none().h(px(8.0)).into_any_element());
                    }
                    for branch in branches {
                        let cards = take(&branch.shown);
                        // Sans projet, une session se pose à la racine : pas de dossier à inventer.
                        if branch.key.is_empty() {
                            let shapes = root_shapes(&nested(&cards));
                            rendered.extend(cards.into_iter().zip(shapes).map(|(card, shape)| self.card(card, shape, now, window, cx)));
                            rendered.extend(self.more_link(&branch.key, branch.hidden, ROOT_X, cx));
                            continue;
                        }
                        let guides = guides(&nested(&cards));
                        let leaves = cards.into_iter().zip(guides).map(|(card, guide)| self.card(card, Shape::Leaf(guide), now, window, cx)).collect();
                        let shown = reveals.get(&branch.key).map_or(if branch.open { 1.0 } else { 0.0 }, |r| r.shown);
                        rendered.push(self.branch(branch, leaves, shown, cx));
                    }
                }
            }
        }
        // Classique : toutes les cartes, sans en-tête.
        for card in cards {
            rendered.push(self.card(card, Shape::Card, now, window, cx));
        }
        div()
            .id(SESSION_LIST_ID)
            .flex()
            .flex_col()
            // Studio : la liste remplit la barre, ses sections du bas se posent au pied.
            .when(boxed, |d| d.flex_grow(1.0).flex_shrink_0())
            .child(
                div()
                    .id("agents-session-cards")
                    .key_context("AgentsSessionList")
                    .track_focus(&self.focus)
                    .flex()
                    .flex_col()
                    .when(boxed, |d| d.flex_grow(1.0))
                    .gap(px(if matches!(studio, Some(Body::Tree { .. })) { ROW_GAP } else { 1.0 }))
                    .on_key_down(cx.listener(Self::on_key))
                    // Un clic ailleurs que sur une carte, un menu ou un dialogue vide la sélection.
                    .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                        let dialog = Dialogs::global(cx).read(cx).open.is_some();
                        if !this.selection.picked.is_empty() && this.menu.is_none() && this.snooze_menu.is_none() && !dialog {
                            this.selection.clear();
                            cx.notify();
                        }
                    }))
                    .children(rendered),
            )
            .children(menu)
            .children(self.details(cx).filter(|_| boxed))
            .children(archived_link)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "a";
    const B: &str = "b";
    const C: &str = "c";

    fn v(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    fn mods(ctrl: bool, shift: bool, alt: bool) -> Mods {
        Mods { ctrl, shift, alt }
    }

    const ID: &str = "desk-1795940000000-aaaaaa";

    fn session_window(cx: &mut gpui_kit::TestAppContext) -> (
        gpui_kit::AnyWindowHandle, Entity<SessionList>, Entity<AgentsStore>, inser_agents::harness::mock::MockHarness,
    ) {
        use gpui_kit::WindowOptions;
        use inser_agents::compose::storage::{LocalStore, set_local_store};
        use inser_agents::harness::{HarnessClient, mock::{MockHarness, MockOptions}, set_harness_client};
        use inser_agents::persist::{Storage, set_storage};
        use inser_agents::store::HarnessLink;
        let mock = MockHarness::new(MockOptions::instant());
        let (window, list, store) = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, Storage::memory());
            set_local_store(cx, LocalStore::memory());
            set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                s.bash = true;
                s.rpc_protocol = Some(4);
                s.link = HarnessLink::Ready;
                s.view = View::Sessions;
                s.tasks.insert(ID.into(), serde_json::from_value(serde_json::json!({
                    "taskId": ID, "repo": "/distant/projet", "engine": "codex", "state": "idle"
                })).unwrap());
                s
            });
            AgentsStore::set_global(cx, store.clone());
            let (window, list) = gpui_kit::open_window(WindowOptions::default(), cx, |w, cx| cx.new(|cx| SessionList::new(w, cx))).unwrap();
            (window, list, store)
        });
        (window, list, store, mock)
    }

    fn closed_copy(s: &mut AgentsStore, id: &str) {
        use inser_agents::harness::{Placement, TaskState, release::{PREVIEW_METHOD, RELEASE_METHOD}};
        use inser_agents::review::actions::release::RELEASE_PROTOCOL;
        s.bash = false;
        s.harness_methods = Some([PREVIEW_METHOD, RELEASE_METHOD, "harness_journal"].into_iter().map(String::from).collect());
        s.session_protocols.worktree_release_protocol = Some(RELEASE_PROTOCOL);
        s.tasks.get_mut(id).unwrap().state = TaskState::Closed;
        s.meta.entry(id.into()).or_default().placement = Some(Placement::Worktree);
    }

    fn release_row(s: &AgentsStore, id: &str) -> String {
        let archive = session_entries(s, id, None).iter().position(|e| matches!(e, inser_agents::session_list::MenuEntry::Item {
            action: Some(MenuAction::Archive), ..
        })).unwrap();
        // « Partager ce fil… » s'insère avant Archiver, là où il est offert.
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let archive = archive + usize::from(crate::share_thread_dialog::menu_item(s, id).is_some());
        format!("menu-top-{}", archive + 1)
    }

    fn finished_release(path: &str) -> serde_json::Value {
        serde_json::json!([
            {"seq":837,"taskId":ID,"tsMs":180,"kind":"task.worktree_released","payload":{"path":path,"checkpoint":"c0ffee1"}},
            {"seq":836,"taskId":ID,"tsMs":170,"kind":"task.worktree_release_started","payload":{"path":path,"checkpoint":"c0ffee1"}}
        ])
    }

    fn released_preview(path: &str) -> serde_json::Value {
        serde_json::json!({
            "taskId":ID,"path":path,"managed":true,"taskClosed":true,
            "tracked":[],"untracked":[],"ignored":[],"ignoredGroups":[],"ignoredFiles":0,"ignoredBytes":0,
            "ignoredPrivate":[],"submodules":[],"links":[],"unrecoverable":[],"recovery":[],"activities":[],
            "sharedWith":[],"kept":[],"released":{"receipt":"release-836","path":path,"checkpoint":"c0ffee1"}
        })
    }

    #[gpui_kit::test]
    fn dev_ins_229_menu_d_une_copie_liberee_avant_ouverture_du_fil(cx: &mut gpui_kit::TestAppContext) {
        use std::sync::Arc;
        use gpui_kit::test::TestWindowExt as _;
        use inser_agents::harness::release::{PREVIEW_METHOD, RELEASE_METHOD};
        use serde_json::json;
        let (window, list, store, mock) = session_window(cx);
        let row = store.update(cx, |s, _| {
            closed_copy(s, ID);
            assert!(!s.changes.contains_key(ID));
            release_row(s, ID)
        });
        let path = "/exemple/copie";
        mock.set_override("harness_journal", Some(Arc::new(move |params, _| {
            assert_eq!(params["taskId"], ID);
            assert_eq!(params["limit"], 2);
            let rows = if params["kind"] == "task.created" {
                json!([{"seq":42,"taskId":ID,"tsMs":100,"kind":"task.created",
                    "payload":{"repo":"/distant/projet","worktree":path,"inPlace":false,"gitDir":null}}])
            } else {
                finished_release(path)
            };
            Box::pin(async move { Ok(rows) })
        })));
        mock.set_override(PREVIEW_METHOD, Some(Arc::new(move |params, _| {
            assert_eq!(params["taskId"], ID);
            Box::pin(async move { Ok(released_preview(path)) })
        })));
        cx.update_window(window, |_, w, cx| {
            list.update(cx, |v, cx| v.open_menu(ID, point(px(10.), px(10.)), w, cx));
            w.render_frame(cx);
        }).unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find(row).label(), Some("Worktree freed"));
            assert_eq!(store.read(cx).released_copy(ID), Some(true));
        }).unwrap();
        assert_eq!(mock.calls_to(PREVIEW_METHOD).len(), 1);
        for method in [RELEASE_METHOD, "harness_changes", "harness_resume", "harness_send", "harness_start", "harness_close"] {
            assert!(mock.calls_to(method).is_empty(), "{method}");
        }
    }

    #[gpui_kit::test]
    fn dev_ins_229_menu_ineligible_ne_demande_aucun_recu(cx: &mut gpui_kit::TestAppContext) {
        use inser_agents::harness::{Placement, TaskState, release::{PREVIEW_METHOD, RELEASE_METHOD}};
        use inser_agents::store::HarnessLink;
        let (window, list, store, mock) = session_window(cx);
        for case in ["bash", "direct", "running", "offline", "older"] {
            store.update(cx, |s, _| {
                closed_copy(s, ID);
                s.link = HarnessLink::Ready;
                match case {
                    "bash" => s.bash = true,
                    "direct" => s.meta.get_mut(ID).unwrap().placement = Some(Placement::Folder),
                    "running" => s.tasks.get_mut(ID).unwrap().state = TaskState::Running,
                    "offline" => s.link = HarnessLink::Connecting { attempt: 1 },
                    _ => s.session_protocols.worktree_release_protocol = None,
                }
            });
            cx.update_window(window, |_, w, cx| {
                list.update(cx, |v, cx| v.open_menu(ID, point(px(10.), px(10.)), w, cx));
            }).unwrap();
            cx.run_until_parked();
            for method in ["harness_journal", PREVIEW_METHOD, RELEASE_METHOD, "harness_start", "harness_send", "harness_resume"] {
                assert!(mock.calls_to(method).is_empty(), "{case} · {method}");
            }
        }
    }

    #[gpui_kit::test]
    fn dev_ins_229_verification_inactive_erreur_et_reconnexion(cx: &mut gpui_kit::TestAppContext) {
        use std::sync::{Arc, Mutex};
        use gpui_kit::test::TestWindowExt as _;
        use inser_agents::harness::release::{PREVIEW_METHOD, RELEASE_METHOD};
        let (window, list, store, mock) = session_window(cx);
        let path = format!("/exemple.worktrees/kernel-{ID}");
        let row = store.update(cx, |s, _| {
            closed_copy(s, ID);
            s.tasks.get_mut(ID).unwrap().repo.clone_from(&path);
            release_row(s, ID)
        });
        let events = finished_release(&path);
        mock.set_override("harness_journal", Some(Arc::new(move |params, _| {
            assert_eq!(params["taskId"], ID);
            assert!(params["kinds"].is_array());
            let rows = events.clone();
            Box::pin(async move { Ok(rows) })
        })));
        for case in ["unreadable", "reconnect", "other", "released"] {
            let (send, receive) = futures::channel::oneshot::channel();
            let receive = Mutex::new(Some(receive));
            mock.set_override(PREVIEW_METHOD, Some(Arc::new(move |_, _| {
                let read = receive.lock().unwrap().take().unwrap();
                Box::pin(async move { read.await.unwrap() })
            })));
            cx.update_window(window, |_, w, cx| {
                list.update(cx, |v, cx| v.open_menu(ID, point(px(10.), px(10.)), w, cx));
                w.render_frame(cx);
            }).unwrap();
            cx.run_until_parked();
            cx.update_window(window, |_, w, cx| {
                w.render_frame(cx);
                assert_eq!(w.find(row.clone()).label(), Some("Checking worktree…"));
                w.click(row.clone(), cx);
                assert!(Dialogs::global(cx).read(cx).open.is_none());
            }).unwrap();
            if case == "reconnect" {
                store.update(cx, |s, _| s.epoch += 1);
            }
            if case == "other" {
                let next = "desk-other";
                store.update(cx, |s, _| {
                    let mut other = s.tasks[ID].clone();
                    other.task_id = next.into();
                    other.repo = "/autre".into();
                    s.tasks.insert(next.into(), other);
                    s.meta.entry(next.into()).or_default().placement = Some(inser_agents::harness::Placement::Folder);
                });
                cx.update_window(window, |_, w, cx| {
                    list.update(cx, |v, cx| v.open_menu(next, point(px(10.), px(10.)), w, cx));
                }).unwrap();
            }
            let answer = if case == "unreadable" {
                Err("lecture impossible".into())
            } else {
                Ok(released_preview(&path))
            };
            let sent = send.send(answer).is_ok();
            assert!(sent || case == "other");
            cx.run_until_parked();
            cx.update_window(window, |_, w, cx| {
                w.render_frame(cx);
                assert_eq!(store.read(cx).released_copy(ID), (case == "released").then_some(true), "{case}");
                match case {
                    "reconnect" => assert!(list.read(cx).menu.is_none()),
                    "other" => assert_eq!(list.read(cx).menu.as_ref().unwrap().id, "desk-other"),
                    "released" => assert_eq!(w.find(row.clone()).label(), Some("Worktree freed")),
                    _ => assert_eq!(w.find(row.clone()).label(), Some("Free worktree…")),
                }
            }).unwrap();
        }
        assert!(mock.calls_to(RELEASE_METHOD).is_empty());
    }

    /// La session d'une règle programmée porte son origine, dans les deux langues.
    #[gpui_kit::test]
    fn la_session_d_une_regle_dit_son_origine(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        use inser_core::i18n::{Language, with_language};
        let (window, _list, store, _mock) = session_window(cx);
        let glyph = SharedString::from(format!("agents-session-rule-{ID}"));
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find(glyph.clone()).is_none());
        })
        .unwrap();
        store.update(cx, |s, cx| {
            s.catalog = inser_agents::catalog::set_rule(&s.catalog, ID, "Journal essai");
            cx.notify();
        });
        for (language, said) in [(Language::English, "Started by the rule “Journal essai”"), (Language::French, "Lancée par la règle « Journal essai »")] {
            with_language(language, || {
                cx.update_window(window, |_, w, cx| {
                    w.render_frame(cx);
                    assert_eq!(w.find(glyph.clone()).label(), Some(said));
                })
                .unwrap();
            });
        }
    }

    #[gpui_kit::test]
    fn uix_a03_survol_des_chemins_du_menu(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        use inser_core::i18n::{Language, with_language};
        let (window, list, store, _mock) = session_window(cx);
        let path = "/synth/A\u{2800}B\u{202e}C";
        store.update(cx, |s, cx| {
            s.bash = false;
            s.harness_methods = Some(Default::default());
            s.tasks.get_mut(ID).unwrap().repo = path.into();
            cx.notify();
        });
        let requested = Rc::new(std::cell::Cell::new(false));
        let created = requested.clone();
        let _observe = cx.update(|cx| {
            cx.observe_new::<gpui_kit::component::tooltip::Tooltip>(move |_, _, _| created.set(true))
        });
        for language in [Language::English, Language::French] {
            with_language(language, || {
                let copy = cx.update_window(window, |_, w, cx| {
                    w.render_frame(cx);
                    w.hover(format!("agents-session-card-{ID}"), cx);
                    list.update(cx, |v, cx| v.open_menu(ID, point(px(10.), px(10.)), w, cx));
                    w.render_frame(cx);
                    let entries = session_entries(store.read(cx), ID, None);
                    let copy = entries.iter().position(|e| matches!(e, inser_agents::session_list::MenuEntry::Item {
                        action: Some(MenuAction::CopyPath), ..
                    })).unwrap();
                    // « Ouvrir dans » : son sous-menu dit où mène chaque choix.
                    let open_in = tr("Open in", "Ouvrir dans");
                    let open = entries.iter().position(|e| matches!(e, inser_agents::session_list::MenuEntry::Item { label, .. } if label == open_in)).unwrap();
                    w.hover(format!("menu-top-{open}"), cx);
                    w.render_frame(cx);
                    format!("menu-top-{copy}")
                }).unwrap();
                for row in ["menu-sub-2", &copy] {
                    cx.run_until_parked();
                    requested.set(false);
                    cx.update_window(window, |_, w, cx| {
                        w.render_frame(cx);
                        w.hover(row.to_string(), cx);
                    }).unwrap();
                    cx.run_until_parked();
                    cx.executor().advance_clock(std::time::Duration::from_secs(1));
                    cx.run_until_parked();
                    assert!(requested.get(), "infobulle de {row} ({language:?})");
                }
                cx.update_window(window, |_, w, cx| {
                    let entries = session_entries(store.read(cx), ID, None);
                    let run: RunAction = Rc::new(|_, _, _| {});
                    let items = menu_items(&entries, &run);
                    let MenuItem::Submenu { items: destinations, .. } = items.iter().rfind(|item| matches!(item, MenuItem::Submenu { .. })).unwrap() else { panic!("Ouvrir dans") };
                    let tips: Vec<_> = destinations.iter().chain(&items).filter_map(|item| match item {
                        MenuItem::Action { title: Some(t), .. } if t.starts_with("/synth/") => Some(t.to_string()),
                        _ => None,
                    }).collect();
                    assert_eq!(tips, [shown_project(path), shown_project(path)]);
                    assert!(crate::session_menu::copied_text(&MenuAction::CopyPath, path).unwrap().ends_with(&shown_project(path)));
                    w.click(copy, cx);
                    assert_eq!(cx.read_from_clipboard().and_then(|item| item.text()).as_deref(), Some(path));
                }).unwrap();
            });
        }
    }

    #[gpui_kit::test]
    fn uix_a01_renommage_et_copie_restent_bruts(cx: &mut gpui_kit::TestAppContext) {
        use inser_core::i18n::{Language, with_language};
        let (window, list, store, _mock) = session_window(cx);
        let title = "A\u{2800}B\u{202e}C";
        let path = "/synth/A\u{2800}B\u{202e}C";
        store.update(cx, |s, cx| {
            s.tasks.get_mut(ID).unwrap().repo = path.into();
            s.rename_session(ID, Some(title), cx);
        });
        for language in [Language::English, Language::French] {
            cx.update_window(window, |_, w, cx| with_language(language, || {
                list.update(cx, |l, cx| {
                    l.start_rename(ID, w, cx);
                    let value = l.renaming.as_ref().unwrap().input.read(cx).value().to_string();
                    assert_eq!(value, title);
                    l.end_rename(Some(value), w, cx);
                    l.run_project("", ProjectAction::CopyPath(path.into()), w, cx);
                    assert_eq!(cx.read_from_clipboard().and_then(|item| item.text()).as_deref(), Some(path));
                });
            })).unwrap();
            assert_eq!(store.read_with(cx, |s, _| s.title_of(ID)), title);
        }
    }

    #[gpui_kit::test]
    fn curseur_de_session_et_renommage(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        let (window, list, _store, _mock) = session_window(cx);
        let card = format!("agents-session-card-{ID}");
        for (target, cursor) in [(card.as_str(), "PointingHand"), ("agents-session-rename", "IBeam")] {
            cx.update_window(window, |_, w, cx| {
                if target == "agents-session-rename" {
                    list.update(cx, |l, cx| l.start_rename(ID, w, cx));
                }
                w.render_frame(cx);
                w.hover(SharedString::from(target.to_owned()), cx);
                w.render_frame(cx);
            }).unwrap();
            let state = cx.update(|cx| cx.debug_state());
            let frame = state["windows"].as_array().unwrap().iter().find(|f| f["id"] == window.window_id().as_u64()).unwrap();
            assert_eq!(frame["cursor_style"], cursor, "{target}");
        }
    }

    /// Le champ de renommage, ouvert avec le focus, garde sa bordure : le curseur seul le montre.
    #[gpui_kit::test]
    fn le_renommage_garde_sa_bordure_au_focus(cx: &mut gpui_kit::TestAppContext) {
        let (window, list, _store, _mock) = session_window(cx);
        cx.update_window(window, |_, w, cx| {
            list.update(cx, |l, cx| l.start_rename(ID, w, cx));
            inser_ui::assert_focus_keeps_borders!("renommage", w, cx);
        }).unwrap();
    }

    #[gpui_kit::test]
    fn session_detachee_indique_sa_fenetre_et_le_clic_l_active(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        use inser_agents::store::AgentsEvent;
        use inser_workbench::MenuItem;
        let (window, _list, store, _mock) = session_window(cx);
        let card = SharedString::from(format!("agents-session-card-{ID}"));
        let indicator = SharedString::from(format!("agents-session-detached-{ID}"));
        let focused = Rc::new(RefCell::new(Vec::new()));
        let _events = cx.update(|cx| {
            let focused = focused.clone();
            cx.subscribe(&store, move |_, event: &AgentsEvent, _| {
                if let AgentsEvent::FocusDetached(id) = event {
                    focused.borrow_mut().push(id.clone());
                }
            })
        });
        store.update(cx, |s, cx| {
            s.logs.entry(ID.into()).or_default().loaded = true;
            assert!(s.detach_session(ID, cx));
        });
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            let label = "Session open in another window";
            assert_eq!(w.find(indicator.clone()).label(), Some(label));
            assert!(w.find(card.clone()).description().is_some_and(|d| d.contains(label)));
            // Bash ne propose pas l'éditeur local. Le menu sans destination ne doit pas subsister.
            let entries = session_entries(store.read(cx), ID, None);
            let run: RunAction = Rc::new(|_, _, _| {});
            let items = menu_items(&entries, &run);
            assert!(items.iter().any(|item| matches!(item, MenuItem::Action {
                label, icon: Some(Lucide::PanelLeftOpen), disabled: false, ..
            } if label.as_ref() == "Move to main window")));
            w.click(card.clone(), cx);
        }).unwrap();
        assert_eq!(focused.borrow().as_slice(), [ID]);
        store.update(cx, |s, cx| {
            assert!(s.is_detached(ID));
            assert!(s.dock_session(ID, None, cx));
        });
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find(indicator).is_none());
            assert!(!w.find(card).description().unwrap().contains("another window"));
        }).unwrap();
    }

    #[gpui_kit::test]
    async fn bash_suppr_et_maj_f10_ne_declenchent_aucune_operation_non_disponible(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        let (window, list, store, mock) = session_window(cx);
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            list.update(cx, |v, cx| v.focus_list(w, cx));
            w.render_frame(cx);
            w.press("delete", cx);
            assert!(!list.read(cx).deleting);
            assert!(Dialogs::global(cx).read(cx).open.is_none());
            w.press("shift-f10", cx);
            assert!(list.read(cx).menu.is_some());
            w.press("escape", cx);
        }).unwrap();
        cx.run_until_parked();
        let refused = store.update(cx, |s, cx| s.delete_session(ID, cx));
        assert!(refused.await.unwrap().contains("archive"));
        let fork = store.update(cx, |s, cx| s.fork_session(ID, "1", cx));
        assert_eq!(fork.await, None);
        assert!(store.update(cx, |s, cx| s.archive_session(ID, cx)));
        assert!(store.read_with(cx, |s, _| inser_agents::catalog::is_archived(&s.catalog, ID)));
        for method in ["harness_journal", "harness_delete", "harness_fork_task"] {
            assert!(mock.calls_to(method).is_empty(), "{method}");
        }
    }

    #[test]
    fn la_carte_tabulable() {
        let ids = v(&[A, B, C]);
        assert_eq!(current_card(&ids, Some(B), Some(C)).as_deref(), Some(B));
        // Une carte focalisée partie : celle du volet actif, sinon la première.
        assert_eq!(current_card(&ids, Some("partie"), Some(C)).as_deref(), Some(C));
        assert_eq!(current_card(&ids, None, None).as_deref(), Some(A));
        assert_eq!(current_card(&[], None, None), None);
    }

    #[test]
    fn le_fond_d_une_carte() {
        assert_eq!(card_tone(true, true, Some(0), true), CardTone::Chosen);
        assert_eq!(card_tone(false, true, Some(0), false), CardTone::Selected);
        assert_eq!(card_tone(false, false, Some(1), true), CardTone::Pane);
        assert_eq!(card_tone(false, false, None, true), CardTone::MenuOpen);
        assert_eq!(card_tone(false, false, None, false), CardTone::Plain);
    }

    // « Maj+F10 ouvre le menu de la carte focalisée »
    #[test]
    fn touches_du_menu() {
        assert_eq!(list_key("f10", mods(false, true, false), 0, 3, false), Some(ListKey::Menu));
        assert_eq!(list_key("menu", mods(false, false, false), 0, 3, false), Some(ListKey::Menu));
        assert_eq!(list_key("f10", mods(false, false, false), 0, 3, false), None);
    }

    // « Maj+A, Ctrl+A et Maj+Fin sélectionnent ; Suppr confirme ; Échap vide la sélection »
    #[test]
    fn touches_de_la_selection() {
        assert_eq!(list_key("a", mods(false, true, false), 0, 3, false), Some(ListKey::SelectAll));
        assert_eq!(list_key("a", mods(true, false, false), 0, 3, false), Some(ListKey::SelectAll));
        // Ctrl+Maj+A change de mode : la liste n'y touche pas.
        assert_eq!(list_key("a", mods(true, true, false), 0, 3, false), None);
        assert_eq!(list_key("end", mods(false, true, false), 0, 3, false), Some(ListKey::Extend(2)));
        assert_eq!(list_key("up", mods(false, true, false), 0, 3, false), Some(ListKey::Extend(0)));
        assert_eq!(list_key("delete", mods(false, false, false), 1, 3, false), Some(ListKey::Delete));
        assert_eq!(list_key("space", mods(true, false, false), 1, 3, false), Some(ListKey::Toggle));
        assert_eq!(list_key("escape", mods(false, false, false), 1, 3, true), Some(ListKey::ClearSelection));
        assert_eq!(list_key("escape", mods(false, false, false), 1, 3, false), None);
    }

    #[test]
    fn touches_de_navigation() {
        assert_eq!(list_key("down", mods(false, false, false), 2, 3, false), Some(ListKey::Move(2)));
        assert_eq!(list_key("down", mods(false, false, false), 0, 3, false), Some(ListKey::Move(1)));
        assert_eq!(list_key("home", mods(false, false, false), 2, 3, false), Some(ListKey::Move(0)));
        assert_eq!(list_key("enter", mods(false, false, false), 0, 3, false), Some(ListKey::Open { beside: false }));
        assert_eq!(list_key("space", mods(false, false, true), 0, 3, false), Some(ListKey::Open { beside: true }));
        assert_eq!(list_key("f2", mods(false, false, false), 0, 3, false), Some(ListKey::Rename));
        assert_eq!(list_key("x", mods(false, false, false), 0, 3, false), None);
    }

    /// À la racine, un coordinateur garde ses travailleurs au premier cran.
    #[test]
    fn places_a_la_racine() {
        let shapes = root_shapes(&[false, false, true, true, false]);
        let leaf = |last| Shape::Leaf(Guide { last, nested: None, parent: false });
        assert!(shapes == [Shape::Root { parent: false }, Shape::Root { parent: true }, leaf(false), leaf(true), Shape::Root { parent: false }]);
    }

    #[test]
    fn la_premiere_ligne_d_un_travailleur() {
        assert_eq!(project_line("inser", None), "inser");
        assert_eq!(project_line("inser", Some("Coordinateur")), "Worker · inser");
    }
}
