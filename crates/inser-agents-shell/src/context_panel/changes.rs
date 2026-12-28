//! L'onglet Changements d'une session (FS-07), à l'image du panneau « Diff » de T3 Code : une seule
//! barre de 28 px (portée, compteur, commandes), la liste continue des fichiers ([`DiffList`]) et,
//! à la demande, leur arbre à droite. Les actions de revue sont dans le menu « … » ; ce qu'elles
//! ont fait, une erreur ou un état incomplet tiennent sur une ligne sous la barre.
//!
//! La portée affichée suit le dossier : elle est relue quand le diff de session vient de l'être (fin d'un
//! tour, point enregistré, annulation) et au retour de la fenêtre au premier plan. Un onglet caché attend
//! d'être montré. L'ancien diff reste en place jusqu'à la réponse ([`DiffCompare::follow`]).
//!
//! Sous [`NARROW`] px de large, la présentation, le retour à la ligne et les espaces passent aussi
//! dans le menu « … ».

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui_kit::base::{Button, TestSupportExt as _};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Bounds, ClickEvent, Context, DismissEvent, Entity, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, ParentElement, Pixels, Render, Rgba, Role, ScrollHandle, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Toggled, Window, anchored, canvas, container_query, deferred, div, point, px, relative,
};
use inser_agents::derive::{FileNode, file_tree};
use inser_agents::harness::{Changes, ChangesState, FileChange, FileStatus, TaskState, TurnRetentionCall};
use inser_agents::review::actions::ReviewActions;
use inser_agents::review::code_lines::{path_label, ChangeKind};
use inser_agents::review::diff_view::{DiffPrefs, DiffView, LIST_MIN, TREE_MAX, TREE_MIN};
use inser_agents::review::files::compare::{DiffCompare, DiffScope, Layout, ScopeState, branch_label, local_text};
use inser_agents::review::tree_nav::{NavRow, TreeKey, TreeMove, current_row, tree_key};
use inser_agents::store::{AgentsStore, ChangesSlot};
use inser_agents::thread::changes::partial_text;
use inser_agents_ui::review::ReviewActionsView;
use inser_agents_ui::review::diff_list::texts::{bounds_text, change_icon, change_letter, repository_text};
use inser_agents_ui::review::diff_list::{DiffList, FileSummary, HEADER_HEIGHT};
use inser_agents_ui::review::review_actions::{Offer, Offers};
use inser_agents_ui::widgets::ResizeHandle;
use inser_agents_ui::widgets::resize_handle::Side;
use inser_core::git::compare::Ahead;
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt as _;
use inser_ui::control::{Control, ControlStyle as _};
use inser_ui::primitives::{IconButton, Lucide, floating, focus_ring, focus_ring_bordered, skeleton, tooltip};
use inser_ui::typography::{self, Leading, TextRole, Typography as _};
use inser_workbench::{Menu, MenuItem};

use super::message;

mod folders;
mod ref_search;

/// La barre, le vide au-dessus et au-dessous d'elle (px).
pub const BAR_HEIGHT: f32 = 28.0;
const BAR_TOP: f32 = 6.0;
const BAR_BOTTOM: f32 = 12.0;
/// Sous cette largeur (px), la barre ne garde que l'essentiel.
pub const NARROW: f32 = 420.0;
/// Une ligne de l'arbre (px).
const TREE_ROW: f32 = 24.0;
/// Le menu de portée (px).
const SCOPE_WIDTH: f32 = 160.0;
/// Commits et branches proposés dans un sous-menu.
const LISTED: usize = 12;

/// Le texte de la portée et des menus de la barre.
const MENU_TEXT: TextRole = typography::MENU_ITEM.size(14.0).leading(Leading::Px(20.0));

/// Ce que montre l'onglet Changements, pour le diff de session.
#[derive(Debug, Clone, PartialEq)]
pub enum ChangesScreen {
    NoTask,
    Loading,
    Error(String),
    Preparing,
    FolderMissing(String),
    Ready,
}

/// L'écran de l'onglet Changements selon la case du store et l'état de la tâche.
pub fn changes_screen(task: Option<&str>, slot: Option<&ChangesSlot>, starting: bool) -> ChangesScreen {
    if task.is_none() {
        return ChangesScreen::NoTask;
    }
    // Une ancienne réponse vide ou provisoire ne doit pas masquer le dernier refus.
    if let Some(ChangesSlot::Error { error, data }) = slot
        && data.as_ref().is_none_or(|d| d.state != ChangesState::Ready || d.files.is_empty())
    {
        return ChangesScreen::Error(error.clone());
    }
    let Some(data) = slot.and_then(|s| s.data()) else {
        return ChangesScreen::Loading;
    };
    if matches!(slot, Some(ChangesSlot::Loading { .. })) && (data.state != ChangesState::Ready || data.files.is_empty()) {
        return ChangesScreen::Loading;
    }
    if data.state == ChangesState::FolderMissing {
        return ChangesScreen::FolderMissing(data.repo.clone());
    }
    if data.state == ChangesState::Starting || (starting && data.files.is_empty() && !data.truncated) {
        return ChangesScreen::Preparing;
    }
    ChangesScreen::Ready
}

/// Une ligne de l'arbre des fichiers modifiés.
#[derive(Debug, Clone, PartialEq)]
pub struct ChangeRow {
    pub id: String,
    pub name: String,
    pub depth: usize,
    /// Un dossier : ouvert ou non.
    pub folder: Option<bool>,
}

/// Les lignes de l'arbre vues du clavier (`inser_agents::review::tree_nav`) : le parent d'une
/// ligne est la dernière ligne au-dessus d'elle, un cran moins profonde.
pub fn change_nav(rows: &[ChangeRow]) -> Vec<NavRow> {
    rows.iter()
        .enumerate()
        .map(|(i, r)| NavRow {
            id: r.id.clone(),
            has_children: r.folder.is_some(),
            expanded: r.folder == Some(true),
            parent: (r.depth > 0)
                .then(|| rows[..i].iter().rev().find(|p| p.depth + 1 == r.depth).map(|p| p.id.clone()))
                .flatten(),
        })
        .collect()
}

/// Les lignes visibles de l'arbre : un dossier replié cache ses enfants, une suite de dossiers qui
/// n'en contiennent qu'un autre tient sur une ligne (« src/lib »).
pub fn change_rows(nodes: &[FileNode], collapsed: &HashSet<String>) -> Vec<ChangeRow> {
    fn walk(nodes: &[FileNode], depth: usize, collapsed: &HashSet<String>, out: &mut Vec<ChangeRow>) {
        for n in nodes {
            let (mut n, mut name) = (n, n.name.clone());
            while let Some([only]) = n.children.as_deref()
                && only.is_dir()
            {
                name = format!("{name}/{}", only.name);
                n = only;
            }
            let open = !collapsed.contains(&n.id);
            out.push(ChangeRow { id: n.id.clone(), name, depth, folder: n.children.as_ref().map(|_| open) });
            if let Some(children) = &n.children
                && open
            {
                walk(children, depth + 1, collapsed, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(nodes, 0, collapsed, &mut out);
    out
}

/// L'arbre des fichiers listés ; un même chemin, indexé et modifié, n'y est qu'une fois.
fn tree_of(files: &[FileSummary]) -> Vec<FileNode> {
    let files: Vec<FileChange> = files
        .iter()
        .map(|f| FileChange { old_path: None, path: f.key.path.clone(), status: FileStatus::M, add: 0, del: 0, binary: false, lines: Vec::new() })
        .collect();
    file_tree(&files)
}

/// Un menu de la barre.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum BarMenu {
    Scope,
    Branch,
    More,
}

struct OpenMenu {
    kind: BarMenu,
    menu: Entity<Menu>,
    _dismiss: Subscription,
}

/// Une borne à chercher parmi les références locales ou à saisir exactement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RefKind {
    BranchFolder,
    Branch,
    SingleCommit,
    Commit,
}

struct Prompt {
    kind: RefKind,
    input: Entity<InputState>,
    selected: Option<String>,
    scroll: ScrollHandle,
    _sub: Subscription,
}

/// Ce que la barre et l'arbre montrent de la liste.
#[derive(Clone, Debug, Default, PartialEq)]
struct Listed {
    files: Vec<FileSummary>,
    totals: (usize, usize),
    /// Voir [`DiffList::uncounted`].
    uncounted: bool,
    any_open: bool,
    has_tests: bool,
    hidden_tests: usize,
    current: Option<String>,
}

pub struct ChangesTab {
    task_id: String,
    store: Entity<AgentsStore>,
    compare: Entity<DiffCompare>,
    view: Entity<DiffView>,
    list: Entity<DiffList>,
    listed: Listed,
    actions: Entity<ReviewActionsView>,
    /// Session à droits par dossier : ce que la tâche a fait hors du projet.
    folders: Entity<folders::FolderLanes>,
    /// La dernière demande de la carte des changements du fil déjà suivie.
    focus_tick: u64,
    /// La lecture du diff de session dont les branches et commits proposés tiennent compte.
    refs_at: u64,
    ref_epoch: u64,
    ref_folder: Option<String>,
    /// Le diff de session est en cours de relecture.
    reading: bool,
    /// Un tour tourne.
    turning: bool,
    /// Ce que le prochain rendu relit : un onglet caché n'en a pas.
    behind: Behind,
    menu: Option<OpenMenu>,
    /// Le menu dont le bouton vient d'être pressé pour le fermer : le clic qui suit ne le rouvre pas.
    closing: Option<BarMenu>,
    prompt: Option<Prompt>,
    retention: Option<(u64, u64, TurnRetentionCall)>,
    /// Où sont les boutons à menu au dernier rendu.
    triggers: Rc<RefCell<HashMap<BarMenu, Bounds<Pixels>>>>,
    /// Le bouton « … » : le focus y revient après un menu ou une confirmation.
    more_focus: FocusHandle,
    /// Dossiers repliés de l'arbre, son focus et sa ligne focalisée.
    collapsed: HashSet<String>,
    tree_focus: FocusHandle,
    tree_row: Option<String>,
    tree_scroll: ScrollHandle,
    _observe: [Subscription; 6],
}

/// Ce qui a pu changer depuis que l'onglet a lu ce qu'il montre.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Behind {
    /// Le diff de session a été relu : un tour a pu finir.
    session: bool,
    /// Le dossier seul a pu changer : dans une autre application pendant que la fenêtre était derrière, ou
    /// par un tour qui a échoué.
    folder: bool,
}

impl ChangesTab {
    pub(super) fn show_cached_file(&mut self, key: &inser_agents::review::diff_list::FileKey, cx: &mut Context<Self>) -> bool {
        self.list.update(cx, |list, cx| list.show_cached_file(key, cx))
    }

    pub fn new(task_id: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        let review = ReviewActions::global(cx);
        let (compare, view) = (DiffCompare::global(cx), DiffView::global(cx));
        let list = cx.new(|cx| DiffList::new(task_id.clone(), window, cx));
        let observe = [
            cx.observe(&store, |this, _, cx| this.follow_store(cx)),
            cx.observe(&review, |_, _, cx| cx.notify()),
            cx.observe(&compare, |_, _, cx| cx.notify()),
            cx.observe(&view, |_, _, cx| cx.notify()),
            // La liste se redessine à chaque cran de molette : la barre, seulement si ce qu'elle dit change.
            cx.observe(&list, |this, _, cx| this.follow_list(cx)),
            // Le dossier a pu changer dans une autre application.
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    this.behind.folder = true;
                    cx.notify();
                }
            }),
        ];
        let actions = cx.new(|cx| ReviewActionsView::new(task_id.clone(), window, cx));
        let folders = cx.new(|cx| folders::FolderLanes::new(task_id.clone(), store.clone(), cx));
        let mut this = Self {
            ref_epoch: 0, ref_folder: None, retention: None,
            task_id, store, compare, view, list, listed: Listed::default(), actions, folders, focus_tick: 0, refs_at: 0, reading: false, turning: false, behind: Behind::default(), menu: None, closing: None, prompt: None,
            triggers: Rc::default(), more_focus: cx.focus_handle().tab_stop(true), collapsed: HashSet::new(), tree_focus: cx.focus_handle().tab_stop(true), tree_row: None,
            tree_scroll: ScrollHandle::new(), _observe: observe,
        };
        this.follow_store(cx);
        this.follow_list(cx);
        this
    }

    /// Un fichier choisi dans la carte des changements du fil ; les branches du dossier, dès qu'il est connu.
    fn follow_store(&mut self, cx: &mut Context<Self>) {
        let focus = self.store.read(cx).changes_focus.clone();
        if let Some(f) = focus.filter(|f| f.task_id == self.task_id && f.tick != self.focus_tick) {
            self.focus_tick = f.tick;
            // Une autre portée choisie depuis le clic prime au remontage du panneau.
            // Un panneau caché ne consomme pas la demande de la fenêtre détachée.
            if let Some(path) = f.path && self.compare.read(cx).diff_of(&self.task_id).scope == DiffScope::Session {
                self.list.update(cx, |l, cx| l.reveal_file(&path, cx));
            }
        }
        // Un diff de session devenu vide, ou qui part d'ailleurs, suit souvent un commit : l'avance de la
        // branche et les commits proposés se relisent avec lui.
        let store = self.store.read(cx);
        let folder = self.ref_repo(store);
        if self.ref_epoch != store.epoch || self.ref_folder.as_deref() != folder {
            self.ref_epoch = store.epoch;
            self.ref_folder = folder.map(str::to_owned);
            self.prompt = None;
            self.retention = None;
            if self.menu.as_ref().is_some_and(|open| open.kind != BarMenu::More) {
                self.menu = None;
            }
        }
        let slot = store.changes.get(&self.task_id);
        let reading = matches!(slot, Some(ChangesSlot::Loading { .. }));
        if std::mem::replace(&mut self.reading, reading) && matches!(slot, Some(ChangesSlot::Ready { .. })) {
            self.behind.session = true;
        }
        // Un tour qui échoue ne fait pas relire le diff de session, mais il a pu écrire.
        let state = store.tasks.get(&self.task_id).map(|task| task.state);
        if std::mem::replace(&mut self.turning, state == Some(TaskState::Running)) && matches!(state, Some(TaskState::Failed | TaskState::Closed)) {
            self.behind.folder = true;
        }
        let revision = store.changes_revision(&self.task_id);
        let emptied = store.changes.get(&self.task_id).and_then(ChangesSlot::data).is_some_and(|d| d.files.is_empty() || d.checkpoint.is_none());
        let changed = std::mem::replace(&mut self.refs_at, revision) != revision;
        if changed && store.is_bash() {
            self.behind.session = true;
        }
        let again = changed && emptied && self.compare.read(cx).current_refs(&self.task_id, cx).is_some();
        self.compare.update(cx, |d, cx| d.load_refs(&self.task_id, again, cx)).detach();
        cx.notify();
    }

    /// Relit ce qui a pu changer, une fois l'onglet à l'écran. Hors connexion, cela attend le retour.
    fn catch_up(&mut self, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        // Une lecture en cours finit d'abord : elle a pu partir avant le changement.
        if self.behind == Behind::default() || self.reading || !store.session_connected(&self.task_id) {
            return;
        }
        let Behind { session, folder } = std::mem::take(&mut self.behind);
        let id = self.task_id.clone();
        let again = match self.compare.read(cx).diff_of(&id).scope {
            // Sous le Kernel, il finit au dernier point ; sous Bash, à la copie de travail.
            DiffScope::Session => {
                if folder && store.is_bash() {
                    let store = self.store.clone();
                    cx.defer(move |cx| store.update(cx, |s, cx| s.load_changes(&id, cx)).detach());
                }
                return;
            }
            // Bash peut masquer, rétablir ou évincer un relevé de tour passé.
            DiffScope::Turn(_) => session && store.is_bash(),
            DiffScope::LastTurn => session,
            DiffScope::Local | DiffScope::BranchFolder(_) | DiffScope::Branch(_)
            | DiffScope::SingleCommit(_) | DiffScope::Commit(_) => true,
        };
        if again {
            let compare = self.compare.clone();
            cx.defer(move |cx| compare.update(cx, |d, cx| d.follow(&id, cx)).detach());
        }
    }

    fn follow_list(&mut self, cx: &mut Context<Self>) {
        let list = self.list.read(cx);
        let next = Listed {
            files: list.summaries(),
            totals: list.totals(),
            uncounted: list.uncounted(cx),
            any_open: list.any_open(),
            has_tests: list.has_tests(),
            hidden_tests: list.hidden_tests(),
            current: self.view.read(cx).prefs().tree.then(|| list.current_path()).flatten(),
        };
        if next != self.listed {
            self.listed = next;
            cx.notify();
        }
    }

    fn change(&mut self, change: impl FnOnce(&mut DiffPrefs), cx: &mut Context<Self>) {
        self.view.update(cx, |v, cx| v.change(change, cx));
        self.follow_list(cx);
    }

    /// Un bouton bascule de la barre.
    fn set(cx: &Context<Self>, change: fn(&mut DiffPrefs)) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
        let this = cx.weak_entity();
        move |_, _, cx| {
            let _ = this.update(cx, |this, cx| this.change(change, cx));
        }
    }

    fn choose(&mut self, scope: DiffScope, cx: &mut Context<Self>) {
        self.prompt = None;
        self.retention = None;
        self.compare.update(cx, |d, cx| d.choose(&self.task_id, scope, cx)).detach();
        cx.notify();
    }

    /// Relit le diff de session, puis la portée choisie sur le dossier et le point relus.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let read = self.store.update(cx, |s, cx| s.load_changes(&self.task_id, cx));
        let compare = self.compare.clone();
        let id = self.task_id.clone();
        cx.spawn(async move |this, cx| {
            read.await;
            // La portée est relue ici, avec son avancement : rien d'autre à rattraper.
            let _ = this.update(cx, |this, _| this.behind = Behind::default());
            let again = compare.update(cx, |d, cx| {
                d.load_refs(&id, true, cx).detach();
                let scope = d.diff_of(&id).scope.clone();
                (scope != DiffScope::Session).then(|| d.choose(&id, scope, cx))
            });
            if let Some(again) = again {
                again.await;
            }
        })
        .detach();
    }

    // ---------- menus ----------

    fn toggle_menu(&mut self, kind: BarMenu, narrow: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.prompt = None;
        self.retention = None;
        if self.closing.take() == Some(kind) {
            return;
        }
        let (label, items, start) = match kind {
            BarMenu::Scope => {
                let (items, start) = self.scope_items(cx);
                (tr("Diff scope", "Portée du diff"), items, start)
            }
            BarMenu::Branch => {
                let kind = match self.compare.read(cx).diff_of(&self.task_id).scope {
                    DiffScope::BranchFolder(_) => RefKind::BranchFolder,
                    DiffScope::Branch(_) => RefKind::Branch,
                    _ => return,
                };
                (tr("Reference branch", "Branche de référence"), self.ref_items(kind, cx), None)
            }
            BarMenu::More => (tr("More actions", "Autres actions"), self.more_items(narrow, cx), None),
        };
        let menu = cx.new(|cx| Menu::new(label, items, window, cx).starting_at(start).text(MENU_TEXT));
        let dismiss = cx.subscribe(&menu, |this, menu, _: &DismissEvent, cx| {
            if this.menu.as_ref().is_some_and(|m| m.menu == menu) {
                this.menu = None;
                cx.notify();
            }
        });
        self.menu = Some(OpenMenu { kind, menu, _dismiss: dismiss });
        cx.notify();
    }

    /// Une entrée qui agit sur cet onglet.
    fn entry(&self, label: impl Into<SharedString>, act: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static, cx: &Context<Self>) -> MenuItem {
        let this = cx.weak_entity();
        MenuItem::action(label, move |window, cx| {
            let _ = this.update(cx, |this, cx| act(this, window, cx));
        })
    }

    fn scope_entry(&self, scope: DiffScope, cx: &Context<Self>) -> MenuItem {
        self.entry(scope.label(), move |this, _, cx| this.choose(scope.clone(), cx), cx)
    }

    /// Les portées, et le rang de celle qui est choisie.
    fn scope_items(&self, cx: &Context<Self>) -> (Vec<MenuItem>, Option<usize>) {
        let chosen = self.compare.read(cx).diff_of(&self.task_id).scope.clone();
        let store = self.store.read(cx);
        let measured = store.measured_turns(&self.task_id);
        let turns = if store.is_bash() {
            measured.into_iter().flat_map(|m| m.available.iter().copied().map(i64::from)).collect::<Vec<_>>()
        } else {
            ReviewActionsView::turns(&self.task_id, cx)
        };
        let missing = if store.is_bash() {
            if measured.is_none() {
                tr("No turn measurements available for this Bash session.", "Aucun relevé disponible pour cette session Bash.")
            } else {
                tr(
                    "No measurement for this turn. Unsaved measurements disappear when Bash closes.",
                    "Aucun relevé pour ce tour. Les relevés non conservés disparaissent à la fermeture de Bash.",
                )
            }
        } else {
            tr("No finished turn has a recorded point yet.", "Aucun tour terminé n'a encore de point enregistré.")
        };
        let latest = !turns.is_empty() && measured.is_none_or(|m| m.latest.is_some_and(|n| m.contains(n)));
        let turn_items = turns.iter().rev().map(|&n| {
            let scope = DiffScope::Turn(n);
            if measured.and_then(|m| m.retention.as_ref()).is_some_and(|r| r.retained.iter().any(|&t| i64::from(t) == n)) {
                self.entry(tr_format!("Turn {n} · saved", "Tour {n} · conservé"), move |this, _, cx| this.choose(scope.clone(), cx), cx)
            } else {
                self.scope_entry(scope, cx)
            }
        }).collect();
        let enabled = |item: MenuItem, available: bool| {
            if available { item } else { item.disabled(true).title(missing) }
        };
        let reference = match &chosen {
            DiffScope::Branch(b) | DiffScope::BranchFolder(b) => b.clone(),
            _ => self.default_branch(cx).unwrap_or_else(|| tr("branch…", "une branche…").into()),
        };
        let items = vec![
            self.scope_entry(DiffScope::Session, cx),
            MenuItem::submenu(DiffScope::BranchFolder(reference.clone()).label(), self.ref_items(RefKind::BranchFolder, cx)),
            self.scope_entry(DiffScope::Local, cx),
            enabled(self.scope_entry(DiffScope::LastTurn, cx), latest),
            enabled(MenuItem::submenu(tr("Turn", "Tour"), turn_items), !turns.is_empty()),
            MenuItem::submenu(tr("Single commit", "Commit seul"), self.ref_items(RefKind::SingleCommit, cx)),
            MenuItem::submenu(DiffScope::Branch(reference).label(), self.ref_items(RefKind::Branch, cx)),
            MenuItem::submenu(tr("Since commit", "Depuis un commit"), self.ref_items(RefKind::Commit, cx)),
        ];
        let start = match chosen {
            DiffScope::Session => 0,
            DiffScope::BranchFolder(_) => 1,
            DiffScope::Local => 2,
            DiffScope::LastTurn => 3,
            DiffScope::Turn(_) => 4,
            DiffScope::SingleCommit(_) => 5,
            DiffScope::Branch(_) => 6,
            DiffScope::Commit(_) => 7,
        };
        (items, Some(start))
    }

    fn default_branch(&self, cx: &App) -> Option<String> {
        self.compare.read(cx).current_refs(&self.task_id, cx)?.as_ref().ok()?.default.clone()
    }

    /// Ce que dit un sous-menu dont les propositions manquent.
    fn no_refs(&self, cx: &App) -> Option<MenuItem> {
        let reason = match self.compare.read(cx).current_refs(&self.task_id, cx) {
            Some(Ok(_)) | None => return None,
            Some(Err(reason)) => reason.clone(),
        };
        Some(MenuItem::action(tr("Git history unavailable", "Historique Git indisponible"), |_, _| {}).disabled(true).title(reason))
    }

    /// Les mêmes références servent aux quatre portées. Dire où s'arrête le diff
    /// avant que la personne choisisse sa branche ou son commit.
    fn ref_items(&self, kind: RefKind, cx: &Context<Self>) -> Vec<MenuItem> {
        let bounds = match kind {
            RefKind::BranchFolder => tr("Ancestor → working tree", "Ancêtre → dossier actuel"),
            RefKind::Branch => tr("Ancestor → checkpoint or HEAD", "Ancêtre → point ou HEAD"),
            RefKind::SingleCommit => tr("First parent → commit", "Premier parent → commit"),
            RefKind::Commit => tr("Commit → checkpoint or HEAD", "Commit → point ou HEAD"),
        };
        let other = match kind {
            RefKind::BranchFolder | RefKind::Branch => tr("Other branch…", "Autre branche…"),
            RefKind::SingleCommit | RefKind::Commit => tr("Other commit…", "Autre commit…"),
        };
        let mut items = vec![MenuItem::Heading(bounds.into())];
        items.extend(self.cached_items(kind, cx));
        items.extend(self.no_refs(cx));
        items.push(MenuItem::Separator);
        let search = self.entry(other, move |this, window, cx| this.ask_ref(kind, window, cx), cx);
        items.push(match self.commit_limit(kind, cx) {
            Some(limit) => search.hint(limit.clone()).title(limit),
            None => search,
        });
        items
    }

    /// Pourquoi aucune action n'est possible maintenant, quelle qu'elle soit.
    fn stale(&self, cx: &App) -> Option<&'static str> {
        let store = self.store.read(cx);
        if !store.session_connected(&self.task_id) {
            return Some(tr("Offline. Reconnect to the harness first.", "Hors connexion. Reconnecte d'abord le harness."));
        }
        match store.changes.get(&self.task_id) {
            Some(ChangesSlot::Ready { .. }) => None,
            Some(ChangesSlot::Loading { .. }) => Some(tr("Changes are being refreshed.", "Les changements sont en cours de relecture.")),
            _ => Some(tr("Reload the changes first.", "Recharge d'abord les changements.")),
        }
    }

    fn retention_item(&self, cx: &Context<Self>) -> MenuItem {
        let save = tr("Save this measurement…", "Conserver ce relevé…");
        let Some(offer) = self.compare.read(cx).retention_offer(&self.task_id, cx) else {
            let why = if self.store.read(cx).harness_offers("harness_set_turn_retention") {
                tr("Choose a measured turn when this session is idle.",
                   "Choisis un tour avec relevé lorsque la session est au repos.")
            } else {
                tr("Requires a connected local Bash host that supports private storage.",
                   "Un hôte Bash local connecté avec stockage privé est nécessaire.")
            };
            return MenuItem::action(save, |_, _| {}).disabled(true).title(why);
        };
        let label = if offer.2.retain { save } else { tr("Forget this measurement…", "Oublier ce relevé…") };
        self.entry(label, move |this, _, cx| {
            this.retention = Some(offer.clone());
            cx.notify();
        }, cx)
    }

    fn more_items(&self, narrow: bool, cx: &Context<Self>) -> Vec<MenuItem> {
        let prefs = self.view.read(cx).prefs().clone();
        let toggle = |label: &'static str, on: bool, flip: fn(&mut DiffPrefs)| self.entry(label, move |this, _, cx| this.change(flip, cx), cx).checked(on);
        let mut items = Vec::new();
        if narrow {
            items.extend([
                toggle(tr("Side by side", "Côte à côte"), prefs.split, |p| p.split = !p.split),
                toggle(tr("Wrap lines", "Retour à la ligne"), prefs.wrap, |p| p.wrap = !p.wrap),
                toggle(tr("Ignore whitespace", "Ignorer les espaces"), prefs.ignore_spaces, |p| p.ignore_spaces = !p.ignore_spaces),
                MenuItem::Separator,
            ]);
        }
        // « Publier » a sa propre fenêtre, sous Kernel comme sous Bash (DEV-INS-92) : Git et `gh` y
        // travaillent sur le dossier de la session, que ce diff soit à jour ou non.
        let publish = self.store.read(cx).delivery_offered(&self.task_id).then(|| {
            self.entry(tr("Publish…", "Publier…"), |this, _, cx| {
                let id = this.task_id.clone();
                this.store.update(cx, |s, cx| s.open_delivery(&id, cx));
            }, cx)
            .title(tr("Commit, push and open a pull request, after you confirm", "Commiter, pousser et ouvrir une pull request, après confirmation"))
        });
        let offers = self.actions.read(cx).offers(cx);
        let acts = publish.is_some() || offers.is_some() || self.store.read(cx).is_bash();
        if let Some(Offers { apply, rebase, restore, fork, flags }) = offers {
            let stale = self.stale(cx);
            let reason = |offer: &Offer| stale.map(str::to_string).or_else(|| offer.refused.clone());
            let item = |offer: Offer| {
                let refused = reason(&offer);
                let ask = offer.ask.clone();
                self.entry(offer.label, move |this, _, cx| this.actions.update(cx, |a, cx| a.ask(ask.clone(), cx)), cx)
                    .disabled(refused.is_some())
                    .title(refused.unwrap_or_else(|| offer.help.to_string()))
            };
            // Un refus commun à tous les tours : le sous-menu le dit et ne s'ouvre pas.
            let group = |label: &'static str, offers: Vec<Offer>| {
                let refused = offers.first().and_then(reason);
                let menu = MenuItem::submenu(label, offers.into_iter().map(&item).collect());
                match refused {
                    Some(reason) => menu.disabled(true).title(reason),
                    None => menu,
                }
            };
            items.push(item(apply));
            items.extend(publish);
            items.push(item(rebase));
            items.push(group(tr("Restore to", "Restaurer"), restore));
            items.push(group(tr("Fork from", "Bifurquer depuis"), fork));
            if let Some(note) = flags {
                let task = self.task_id.clone();
                items.push(
                    MenuItem::action(tr("Flags…", "Drapeaux…"), move |_, cx| inser_agents_ui::open_development(Some(&task), cx)).title(note),
                );
            }
        } else if self.store.read(cx).is_bash() {
            if matches!(self.compare.read(cx).diff_of(&self.task_id).scope, DiffScope::LastTurn | DiffScope::Turn(_)) {
                items.push(self.retention_item(cx));
            }
            // Montrées pour dire ce qui n'est pas possible, plutôt que de les laisser chercher.
            let absent = |item: MenuItem| item.disabled(true).title(tr("Not available with Orcharness Bash.", "Indisponible avec Orcharness Bash."));
            items.push(absent(MenuItem::action(tr("Apply to project…", "Appliquer au projet…"), |_, _| {})));
            items.extend(publish);
            items.push(absent(MenuItem::action(tr("Rebase…", "Rebaser…"), |_, _| {})));
            items.push(absent(MenuItem::submenu(tr("Restore to", "Restaurer"), vec![])));
            items.push(absent(MenuItem::submenu(tr("Fork from", "Bifurquer depuis"), vec![])));
        } else {
            items.extend(publish);
        }
        if acts {
            items.push(MenuItem::Separator);
        }
        items.push(toggle(tr("Hide test files", "Masquer les fichiers de test"), prefs.hide_tests, |p| p.hide_tests = !p.hide_tests));
        if !self.listed.files.is_empty() {
            items.push(self.entry(tr("Find in changes", "Rechercher dans les changements"), |this, window, cx| {
                this.list.update(cx, |list, cx| list.open_find(window, cx));
            }, cx));
        }
        items
    }

    /// Le menu ouvert ou la saisie d'une borne, posés sous leur bouton.
    fn popup(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (kind, content) = if let Some(open) = &self.menu {
            let width = if open.kind == BarMenu::Scope { SCOPE_WIDTH } else { 200.0 };
            (open.kind, div().min_w(px(width)).max_w(px(280.0)).child(open.menu.clone()).into_any_element())
        } else {
            (BarMenu::Scope, self.ref_popup(window, cx)?)
        };
        let at = self.triggers.borrow().get(&kind).copied()?;
        let (corner, at) = match kind {
            BarMenu::More => (gpui_kit::Anchor::TopRight, at.bottom_right()),
            _ => (gpui_kit::Anchor::TopLeft, at.bottom_left()),
        };
        Some(
            deferred(anchored().anchor(corner).position(at).offset(point(px(0.0), px(4.0))).snap_to_window_with_margin(px(8.0)).child(content))
                .with_priority(1)
                .into_any_element(),
        )
    }

    // ---------- barre ----------

    /// Enveloppe un bouton à menu : sa place, et l'appui qui referme son menu.
    fn trigger(&self, kind: BarMenu, button: impl IntoElement, cx: &mut Context<Self>) -> gpui_kit::Div {
        let triggers = self.triggers.clone();
        div()
            .relative()
            .flex()
            .min_w_0()
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, _| {
                this.closing = this.menu.as_ref().map(|m| m.kind).filter(|k| *k == kind);
            }))
            .child(canvas(move |bounds, _, _| { triggers.borrow_mut().insert(kind, bounds); }, |_, _, _, _| {}).absolute().inset_0())
            .child(button)
    }

    fn menu_button(&self, kind: BarMenu, id: &'static str, label: String, text: String, narrow: bool, cx: &mut Context<Self>) -> Button {
        let t = *cx.tokens();
        let open = self.menu.as_ref().is_some_and(|m| m.kind == kind);
        Button::new(id)
            .accessibility_label(label)
            .aria_expanded(open)
            .flex()
            .min_w_0()
            .items_center()
            .gap(px(4.0))
            .control(Control::LG, (28.0, 8.0), cx)
            .px(px(8.0))
            .cursor_pointer()
            .text_role(MENU_TEXT, cx)
            .hover(move |s| s.bg(t.fills().button_hover).text_color(t.fg))
            .focus_visible(move |s| s.shadow(vec![focus_ring(t.accent)]))
            .on_click(cx.listener(move |this, _, window, cx| this.toggle_menu(kind, narrow, window, cx)))
            .child(div().min_w_0().truncate().child(text))
            .child(Icon::new(Lucide::ChevronDown).with_size(px(14.0)).flex_none())
    }

    fn bar(&mut self, width: f32, loading: bool, connected: bool, missing: Option<&'static str>, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let tests = missing.is_none() && self.listed.has_tests;
        let narrow = width < NARROW + if tests { 32.0 } else { 0.0 };
        let prefs = self.view.read(cx).prefs().clone();
        let session = self.store.read(cx).changes.get(&self.task_id).and_then(ChangesSlot::data);
        let diff = self.compare.read(cx).diff_of(&self.task_id);
        let chosen = diff.scope.clone();
        // Les bornes retenues et ce qu'elles laissent de côté : l'infobulle de la portée.
        let bounds = missing.map(str::to_owned).unwrap_or_else(|| bounds_text(diff, session, self.folder_head(cx).as_deref()));
        let left_out = diff.state.view().filter(|v| missing.is_none() && v.scope == diff.scope
            && !matches!(v.scope, DiffScope::Local | DiffScope::BranchFolder(_))).and_then(|v| local_text(&v.local));
        let tip: SharedString = left_out.map_or_else(|| bounds.clone(), |local| format!("{bounds}\n{local}")).into();
        let listed = missing.is_none() && !self.listed.files.is_empty();
        let (add, del) = self.listed.totals;
        let more = self.listed.uncounted;
        let scope = self
            .menu_button(BarMenu::Scope, "diff-scope", tr_format!("Diff scope: {}", "Portée du diff : {}", chosen.label()), chosen.short_label(), narrow, cx)
            .flex_none()
            .aria_description(tip.clone())
            .bg(t.fills().button)
            .text_color(t.fg)
            .tooltip(move |w, cx| tooltip(tip.clone(), w, cx));
        let branch = match &chosen {
            DiffScope::Branch(b) | DiffScope::BranchFolder(b) => {
                let name = branch_label(b);
                let key: SharedString = b.clone().into();
                let button = self.menu_button(BarMenu::Branch, "diff-branch", tr_format!("Reference branch: {}", "Branche de référence : {}", name), name, narrow, cx)
                    .text_color(t.fg_muted)
                    .tooltip(move |w, cx| tooltip(key.clone(), w, cx));
                Some(self.trigger(BarMenu::Branch, button, cx))
            }
            _ => None,
        };
        let icon = |id: &'static str, icon: Lucide, label: &'static str| IconButton::new(id, icon, label).icon_size(14.0).focusable();
        let any_open = self.listed.any_open;
        div()
            .id("agents-changes-bar")
            .role(Role::Toolbar)
            .aria_label(tr("Changes", "Changements"))
            .flex()
            .flex_none()
            .items_center()
            .h(px(BAR_HEIGHT))
            .mt(px(BAR_TOP))
            .mb(px(BAR_BOTTOM))
            .px(px(8.0))
            .gap(px(4.0))
            .child(self.trigger(BarMenu::Scope, scope, cx).flex_none())
            .when(branch.is_some(), |d| d.child(div().flex_none().px(px(4.0)).text_role(MENU_TEXT, cx).text_color(t.fg_muted).child("vs")))
            .children(branch)
            .child(div().flex_1())
            .when(listed, |d| {
                d.child(
                    div()
                        .id("agents-changes-totals")
                        .role(Role::Label)
                        .aria_label(if more {
                            tr_format!("At least +{add} −{del} lines", "Au moins +{add} −{del} lignes")
                        } else {
                            tr_format!("+{add} −{del} lines", "+{add} −{del} lignes")
                        })
                        .flex()
                        .flex_none()
                        .gap(px(4.0))
                        .px(px(4.0))
                        .text_role(typography::META.mono(), cx)
                        .child(div().text_color(t.git_added).child(format!("+{add}")))
                        .child(div().text_color(t.git_deleted).child(format!("−{del}")))
                        .when(more, |d| d.child(div().text_role(typography::META, cx).text_color(t.fg_muted).child(tr("and more", "et plus"))))
                        .test_support(),
                )
            })
            .when(connected && !loading, |d| {
                d.child(icon("agents-changes-refresh", Lucide::RefreshCw, tr("Reload", "Recharger")).on_click(cx.listener(|this, _, _, cx| this.refresh(cx))))
            })
            .when(connected && loading, |d| {
                d.child(
                    div()
                        .id("agents-changes-reloading")
                        .role(Role::Status)
                        .aria_label(tr("Refreshing", "Actualisation en cours"))
                        .size(px(BAR_HEIGHT))
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .text_color(t.fg_muted)
                        .child(crate::ui::spinning("agents-changes-spin", Lucide::RefreshCw, 14.0))
                        .test_support(),
                )
            })
            .when(listed, |d| {
                let (glyph, label) = if any_open {
                    (Lucide::ChevronsDownUp, tr("Collapse all files", "Replier tous les fichiers"))
                } else {
                    (Lucide::ChevronsUpDown, tr("Expand all files", "Déplier tous les fichiers"))
                };
                d.child(icon("diff-toggle-all", glyph, label).on_click(cx.listener(|this, _, _, cx| {
                    this.list.update(cx, |l, cx| l.toggle_all(cx));
                    this.follow_list(cx);
                })))
            })
            .when(!narrow, |d| {
                d.child(self.layouts(prefs.layout(), cx))
                    .child(icon("diff-wrap", Lucide::TextWrap, tr("Wrap lines", "Retour à la ligne")).toggled(prefs.wrap).on_click(Self::set(cx, |p| p.wrap = !p.wrap)))
                    .child(
                        icon("diff-spaces", Lucide::Pilcrow, tr("Ignore whitespace changes", "Ignorer les changements d'espaces"))
                            .toggled(prefs.ignore_spaces)
                            .on_click(Self::set(cx, |p| p.ignore_spaces = !p.ignore_spaces)),
                    )
            })
            .when(tests, |d| {
                let label = match self.listed.hidden_tests {
                    0 if !prefs.hide_tests => tr("Hide test files", "Masquer les fichiers de test").to_owned(),
                    0 => tr("Show all test files", "Afficher tous les fichiers de test").to_owned(),
                    1 => tr("Show 1 hidden test file", "Réafficher le fichier de test masqué").to_owned(),
                    n => tr_format!("Show {n} hidden test files", "Réafficher les {n} fichiers de test masqués"),
                };
                d.child(IconButton::new("diff-tests", Lucide::FlaskConical, label)
                    .icon_size(14.0).focusable().toggled(prefs.hide_tests)
                    .on_click(Self::set(cx, |p| p.hide_tests = !p.hide_tests)))
            })
            .when(listed, |d| {
                d.child(icon("diff-tree-toggle", Lucide::FolderTree, tr("File tree", "Arbre des fichiers")).toggled(prefs.tree).on_click(Self::set(cx, |p| p.tree = !p.tree)))
            })
            .child({
                let more = icon("diff-more", Lucide::Ellipsis, tr("More actions", "Autres actions"))
                    .track_focus(&self.more_focus)
                    .on_click(cx.listener(move |this, _, window, cx| this.toggle_menu(BarMenu::More, narrow, window, cx)));
                self.trigger(BarMenu::More, more, cx).flex_none()
            })
            .test_support()
            .into_any_element()
    }

    /// Unifié ou côte à côte : deux boutons dans un même cadre.
    fn layouts(&self, layout: Layout, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let choices = [
            (Layout::Unified, Lucide::Rows2, tr("Unified", "Unifié")),
            (Layout::Split, Lucide::Columns2, tr("Side by side", "Côte à côte")),
        ];
        div()
            .id("diff-layouts")
            .role(Role::Group)
            .aria_label(tr("Diff layout", "Présentation du diff"))
            .flex()
            .flex_none()
            .p(px(2.0))
            .rounded(px(8.0))
            .bg(t.fills().button)
            .children(choices.into_iter().enumerate().map(|(k, (choice, icon, label))| {
                let on = choice == layout;
                Button::new(("diff-layout", k))
                    .accessibility_label(label)
                    .aria_toggled(if on { Toggled::True } else { Toggled::False })
                    .flex()
                    .w(px(32.0))
                    .h(px(BAR_HEIGHT - 4.0))
                    .items_center()
                    .justify_center()
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .text_color(if on { t.fg } else { t.fg_muted })
                    .when(on, |b| b.bg(t.panel_active))
                    .when(!on, |b| b.hover(move |s| s.text_color(t.fg)))
                    .focus_visible(move |s| s.shadow(vec![focus_ring(t.accent)]))
                    .tooltip(move |w, cx| tooltip(label, w, cx))
                    .on_click(cx.listener(move |this, _, _, cx| this.change(|p| p.split = choice == Layout::Split, cx)))
                    .child(Icon::new(icon).with_size(px(14.0)))
            }))
    }

    // ---------- états ----------

    /// Une ligne d'état sous la barre.
    fn banner(id: &'static str, role: Role, text: impl Into<SharedString>, color: Rgba, cx: &App) -> AnyElement {
        let text: SharedString = text.into();
        div()
            .id(id)
            .role(role)
            .aria_label(text.clone())
            .flex_none()
            .px(px(12.0))
            .pb(px(8.0))
            .text_role(typography::META, cx)
            .text_color(color)
            .child(text)
            .test_support()
            .into_any_element()
    }

    fn retention_prompt(&mut self, cx: &Context<Self>) -> Option<AnyElement> {
        let expected = self.retention.clone()?;
        if self.compare.read(cx).retention_offer(&self.task_id, cx).as_ref() != Some(&expected) {
            self.retention = None;
            return Some(Self::banner(
                "diff-retention-changed", Role::Alert,
                tr("The turn changed. Choose the action again.", "Le tour a changé. Choisis à nouveau l’action."),
                cx.tokens().diag_warning, cx,
            ));
        }
        let this = cx.weak_entity();
        Some(Self::retention_card(expected.2.turn, expected.2.retain, move |yes, window, cx| {
            let _ = this.update(cx, |this, cx| {
                if this.retention.as_ref() != Some(&expected) {
                    return;
                }
                this.retention = None;
                window.focus(&this.more_focus, cx);
                if yes {
                    this.compare.update(cx, |d, cx| d.set_retention(expected.clone(), cx)).detach();
                }
                cx.notify();
            });
        }, cx))
    }

    fn retention_card(n: u32, retain: bool, decide: impl Fn(bool, &mut Window, &mut App) + Clone + 'static, cx: &App) -> AnyElement {
        let (question, confirm) = if retain {
            (tr_format!(
                "Save turn {n} on this Mac for 24 hours? The measurement can include full text files and concurrent edits. Two measurements per session.",
                "Conserver le relevé du tour {n} sur ce Mac pendant 24 h ? Il peut inclure des fichiers texte entiers et des modifications simultanées. Deux relevés par session."
            ), tr("Save for 24 h", "Conserver 24 h"))
        } else {
            (tr_format!(
                "Forget the measurement for turn {n}? This removes the saved copy. Project files and messages stay intact.",
                "Oublier le relevé du tour {n} ? Sa copie enregistrée sera supprimée. Les fichiers du projet et le fil restent intacts."
            ), tr("Forget", "Oublier"))
        };
        let t = *cx.tokens();
        let button = |id: &'static str, text: &'static str, yes: bool| {
            let act = decide.clone();
            Button::new(id)
                .accessibility_label(text)
                .control(Control::LG, (28.0, 7.0), cx)
                .px(px(8.0))
                .border_1()
                .border_color(if yes { t.accent } else { t.hairline })
                .cursor_pointer()
                .hover(move |d| d.bg(t.chrome_hover).text_color(t.fg))
                .focus_visible(move |d| d.shadow(vec![focus_ring_bordered(t.accent)]))
                .on_click(move |_, window, cx| act(yes, window, cx))
                .child(text)
        };
        div().id("diff-retention").role(Role::Group).aria_label(question.clone())
            .flex().flex_col().flex_none().min_w_0().px(px(12.)).pb(px(10.)).gap(px(8.))
            .text_role(typography::CAPTION, cx).text_color(t.fg_soft)
            .child(div().id("diff-retention-description").max_h(px(120.)).overflow_y_scroll().child(question))
            .child(div().flex().flex_wrap().gap(px(6.))
                .child(button("diff-retention-cancel", tr("Cancel", "Annuler"), false))
                .child(button("diff-retention-confirm", confirm, true)))
            .on_key_down(move |event, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    decide(false, window, cx);
                }
            })
            .test_support().into_any_element()
    }

    fn failure(&self, error: String, has_previous: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let title = if has_previous { tr("Showing the last successful refresh", "Dernière lecture réussie affichée") } else { tr("Changes unavailable", "Changements indisponibles") };
        div()
            .id("agents-changes-error")
            .role(Role::Alert)
            .aria_label(format!("{title} · {error}"))
            .flex()
            .flex_col()
            .flex_none()
            .min_w_0()
            .gap(px(6.0))
            .px(px(12.0))
            .pb(px(10.0))
            .when(!has_previous, |d| d.flex_1().min_h_0().justify_center())
            .text_role(typography::CAPTION, cx)
            .text_color(t.fg_soft)
            .child(div().text_color(t.diag_warning).child(title))
            .child(
                div()
                    .id("agents-changes-refusal")
                    .max_h(px(100.0))
                    .overflow_y_scroll()
                    .text_color(t.diag_error)
                    .child(error),
            )
            .child(
                div().flex().child(
                    Button::new("agents-changes-retry")
                        .accessibility_label(tr("Retry", "Réessayer"))
                        .control(Control::LG, (28.0, 7.0), cx)
                        .px(px(10.0))
                        .border_1()
                        .border_color(t.hairline)
                        .cursor_pointer()
                        .hover(move |d| d.bg(t.chrome_hover).text_color(t.fg))
                        .focus_visible(move |d| d.shadow(vec![focus_ring_bordered(t.accent)]))
                        .on_click(cx.listener(|this, _, _, cx| this.refresh(cx)))
                        .child(tr("Retry", "Réessayer")),
                ),
            )
            .into_any_element()
    }

    /// La liste à venir : des en-têtes de fichier, à leurs mesures.
    fn skeleton(cx: &App) -> AnyElement {
        let label = tr("Loading changes…", "Chargement des changements…");
        div()
            .id("agents-changes-loading")
            .role(Role::Status)
            .aria_label(label)
            .flex()
            .flex_1()
            .flex_col()
            .min_h_0()
            .overflow_hidden()
            .children([150.0, 90.0, 210.0, 130.0, 180.0, 110.0].into_iter().enumerate().map(|(i, width)| {
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(8.0))
                    .h(px(HEADER_HEIGHT))
                    .px(px(8.0))
                    .child(div().size(px(16.0)))
                    .child(skeleton(("agents-changes-skeleton-icon", i), div().size(px(16.0)), cx))
                    .child(skeleton(("agents-changes-skeleton", i), div().h(px(10.0)).w(px(width)), cx))
            }))
            .test_support()
            .into_any_element()
    }

    /// Le corps : la liste et son arbre, ou ce qui l'explique quand elle est vide.
    fn body(&mut self, width: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let store = self.store.read(cx);
        let slot = store.changes.get(&self.task_id);
        let connected = store.session_connected(&self.task_id);
        let starting = store.tasks.get(&self.task_id).is_some_and(|task| task.state == TaskState::Starting);
        let usable = slot.and_then(ChangesSlot::data).filter(|d| d.state == ChangesState::Ready);
        if !connected && usable.is_none_or(|d| d.files.is_empty()) {
            return message(tr("Changes are unavailable offline.", "Changements indisponibles hors connexion."), t.fg_muted, cx);
        }
        let screen = changes_screen(Some(&self.task_id), slot, starting);
        // Hors du diff de session, seul un dossier inconnu empêche la portée choisie.
        let diff = self.compare.read(cx).diff_of(&self.task_id);
        let in_session = diff.scope == DiffScope::Session;
        let screen = if !in_session && usable.is_some() { ChangesScreen::Ready } else { screen };
        let (truncated, no_history) = usable.map_or((false, false), |d: &Changes| (d.truncated, d.base.is_empty()));
        match screen {
            ChangesScreen::NoTask => return message(tr("No active session.", "Aucune session active."), t.fg_faint, cx),
            ChangesScreen::Loading => return Self::skeleton(cx),
            ChangesScreen::Error(e) => return self.failure(e, false, cx),
            ChangesScreen::Preparing => return message(tr("Preparing changes…", "Changements en préparation…"), t.fg_faint, cx),
            ChangesScreen::FolderMissing(repo) => return self.failure(tr_format!("Folder not found · {repo}", "Dossier introuvable · {repo}"), false, cx),
            ChangesScreen::Ready => {}
        }
        if self.listed.files.is_empty() {
            let hidden = self.listed.hidden_tests;
            return match &diff.state {
                // Le bandeau donne le motif. Une lecture refusée ne prouve
                // ni l’absence de changements ni le seul masquage des tests.
                ScopeState::Unavailable(_) | ScopeState::Error { .. } => {
                    message(tr("Reload changes or choose another scope.", "Recharge les changements ou choisis une autre portée."), t.fg_muted, cx)
                }
                ScopeState::Ready(v) if v.files_omitted > 0 => {
                    if hidden > 0 {
                        message(tr_format!("Changed test files are hidden ({hidden}).", "Fichiers de test modifiés et masqués ({hidden})."), t.fg_muted, cx)
                    } else {
                        message(tr("No changes to show in this partial comparison.", "Aucun changement à afficher dans ce relevé partiel."), t.fg_muted, cx)
                    }
                }
                _ if hidden > 0 => message(
                    tr_format!("Only test files changed. They are hidden ({hidden}).", "Seuls des fichiers de test ont changé. Ils sont masqués ({hidden})."),
                    t.fg_muted,
                    cx,
                ),
                ScopeState::Loading { .. } => Self::skeleton(cx),
                ScopeState::Session if truncated => self.nothing(tr("No files in this preview.", "Aucun fichier dans cet aperçu."), in_session, cx),
                ScopeState::Session if no_history => message(tr("No Git history to compare with.", "Pas d'historique Git à comparer."), t.fg_muted, cx),
                _ => self.nothing(tr("No net changes in this selection.", "Aucun changement net dans cette sélection."), in_session, cx),
            };
        }
        let prefs = self.view.read(cx).prefs().clone();
        let tree = prefs.tree.then(|| self.tree_pane(width, &prefs, window, cx));
        div()
            .flex()
            .flex_1()
            .min_h_0()
            .child(div().flex_1().min_w_0().h_full().child(self.list.clone()))
            .children(tree)
            .into_any_element()
    }

    /// Le dernier commit du dossier, s'il est connu.
    fn folder_head(&self, cx: &App) -> Option<String> {
        self.compare.read(cx).current_refs(&self.task_id, cx)?.as_ref().ok()?.commits.first().map(|c| c.oid.clone())
    }

    /// Une sélection sans changement. Si le diff de session est vide alors que la branche a des
    /// commits, c'est là que le travail se trouve : la portée qui les montre est à un clic.
    fn nothing(&self, empty: &'static str, in_session: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let Some(ahead) = self.ahead(cx).filter(|_| in_session) else { return message(empty, t.fg_muted, cx) };
        let (count, reference) = (ahead.count, branch_label(&ahead.reference));
        let commits = if count == 1 {
            tr_format!("This branch has 1 commit since {reference}.", "Cette branche a 1 commit depuis {reference}.")
        } else {
            tr_format!("This branch has {count} commits since {reference}.", "Cette branche a {count} commits depuis {reference}.")
        };
        // Un diff de session qui part du dernier commit n'en contient aucun, quel que soit le harness.
        let base = self.store.read(cx).changes.get(&self.task_id).and_then(ChangesSlot::data).map(|d| d.base.clone());
        let why = if base.is_some() && base == self.folder_head(cx) {
            let from = tr("This scope starts at the last commit: it only shows what is not committed yet.", "Cette portée part du dernier commit : elle ne montre que ce qui n'est pas encore commité.");
            format!("{from} {commits}")
        } else {
            commits
        };
        div()
            .flex()
            .flex_1()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(8.0))
            .px(px(24.0))
            .text_center()
            .text_role(typography::BODY, cx)
            .text_color(t.fg_muted)
            .child(div().id("agents-ctx-message").role(Role::Label).aria_label(empty).child(empty).test_support())
            .child(div().id("agents-changes-ahead").role(Role::Label).aria_label(why.clone()).text_role(typography::META, cx).child(why).test_support())
            .child(self.versus(DiffScope::Branch(ahead.reference), cx).mt(px(4.0)))
            .into_any_element()
    }

    /// Les commits que la branche du dossier a en plus.
    fn ahead(&self, cx: &App) -> Option<Ahead> {
        self.compare.read(cx).current_refs(&self.task_id, cx)?.as_ref().ok()?.ahead.clone()
    }

    /// Le bouton qui montre les commits de la branche, quand le diff de session ne dit pas tout.
    fn versus(&self, scope: DiffScope, cx: &mut Context<Self>) -> Button {
        let t = *cx.tokens();
        let label = scope.label();
        Button::new("agents-changes-versus")
            .accessibility_label(label.clone())
            .flex()
            .flex_none()
            .items_center()
            .control(Control::LG, (28.0, 8.0), cx)
            .px(px(10.0))
            .text_role(typography::BUTTON_SM, cx)
            .text_color(t.fg)
            .bg(t.fills().button)
            .cursor_pointer()
            .hover(move |s| s.bg(t.fills().button_hover))
            .focus_visible(move |s| s.shadow(vec![focus_ring(t.accent)]))
            .on_click(cx.listener(move |this, _, _, cx| this.choose(scope.clone(), cx)))
            .child(label)
    }

    // ---------- arbre ----------

    /// Une touche dans l'arbre des fichiers modifiés (comme `FilesTab::on_tree_key`).
    fn tree_key_down(&mut self, e: &KeyDownEvent, rows: &[ChangeRow], cx: &mut Context<Self>) {
        let m = &e.keystroke.modifiers;
        if m.control || m.alt || m.platform {
            return;
        }
        let Some(key) = TreeKey::parse(&e.keystroke.key) else { return };
        let nav = change_nav(rows);
        let Some(i) = current_row(&nav, self.tree_row.as_deref(), self.listed.current.as_deref()) else { return };
        cx.stop_propagation();
        match tree_key(&nav, i, key) {
            TreeMove::Focus(next) => {
                self.tree_row = Some(nav[next].id.clone());
                self.tree_scroll.scroll_to_item(next);
            }
            TreeMove::Toggle(at) => self.tree_pick(&nav[at].id, true, cx),
            TreeMove::Activate(at) => self.tree_pick(&nav[at].id, nav[at].has_children, cx),
            TreeMove::Nothing => {}
        }
        cx.notify();
    }

    /// Un dossier se replie ou se déplie ; un fichier se déplie dans la liste et vient en haut.
    fn tree_pick(&mut self, id: &str, folder: bool, cx: &mut Context<Self>) {
        self.tree_row = Some(id.to_string());
        if !folder {
            self.list.update(cx, |l, cx| l.show_file(id, cx));
        } else if !self.collapsed.remove(id) {
            self.collapsed.insert(id.to_string());
        }
        cx.notify();
    }

    fn tree_pane(&mut self, width: f32, prefs: &DiffPrefs, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let nodes = tree_of(&self.listed.files);
        let rows = change_rows(&nodes, &self.collapsed);
        let count = self.listed.files.iter().map(|f| f.key.path.as_str()).collect::<HashSet<_>>().len();
        let folders: HashSet<String> = inser_agents::derive::folder_ids(&nodes).into_iter().collect();
        let folded = !folders.is_empty() && change_rows(&nodes, &folders).len() == rows.len();
        let side = prefs.tree_width_in(width);
        let most = (width - LIST_MIN).clamp(TREE_MIN, TREE_MAX);
        let start = DiffPrefs { tree_width: None, ..prefs.clone() }.tree_width_in(width);
        let view = self.view.clone();
        let reset = view.clone();
        let (glyph, label) = if folded {
            (Lucide::ChevronsUpDown, tr("Expand all folders", "Déplier tous les dossiers"))
        } else {
            (Lucide::ChevronsDownUp, tr("Collapse all folders", "Replier tous les dossiers"))
        };
        div()
            .flex()
            .flex_none()
            .h_full()
            .child(
                ResizeHandle::new("diff-tree-resize", tr("File tree width", "Largeur de l'arbre"), Side::Right, side, TREE_MIN, most, start, move |w, _, cx| {
                    view.update(cx, |v, cx| v.change(|p| p.tree_width = Some(w), cx))
                })
                .on_reset(move |_, cx| reset.update(cx, |v, cx| v.change(|p| p.tree_width = None, cx))),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w(px(side))
                    .h_full()
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .h(px(HEADER_HEIGHT))
                            .pl(px(8.0))
                            .pr(px(8.0))
                            .gap(px(4.0))
                            .text_role(typography::META, cx)
                            .text_color(t.fg)
                            .child(div().flex_1().child(tr("Files", "Fichiers")))
                            .child(div().text_color(t.fg_muted).child(count.to_string()))
                            .when(!folders.is_empty(), |d| {
                                d.child(IconButton::new("diff-tree-fold", glyph, label).size(24.0).icon_size(14.0).focusable().on_click(cx.listener(move |this, _, _, cx| {
                                    this.collapsed = if folded { HashSet::new() } else { folders.clone() };
                                    cx.notify();
                                })))
                            }),
                    )
                    .child(self.tree(rows, window, cx)),
            )
            .into_any_element()
    }

    fn tree(&self, rows: Vec<ChangeRow>, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let keyed = rows.clone();
        let shown = self.listed.current.as_deref();
        let focused = self.tree_focus.is_focused(window);
        let current = current_row(&change_nav(&rows), self.tree_row.as_deref(), shown).map(|i| rows[i].id.clone());
        let repositories: HashSet<&str> = self.listed.files.iter().filter(|f| f.repository).map(|f| f.key.path.as_str()).collect();
        let kinds: HashMap<&str, ChangeKind> = self.listed.files.iter().map(|f| (f.key.path.as_str(), f.change)).collect();
        div()
            .id("agents-changes-tree")
            .role(Role::Tree)
            .aria_label(tr("Changed files", "Fichiers modifiés"))
            .track_focus(&self.tree_focus)
            .track_scroll(&self.tree_scroll)
            .on_key_down(cx.listener(move |this, e: &KeyDownEvent, _, cx| this.tree_key_down(e, &keyed, cx)))
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(4.0))
            .children(rows.into_iter().map(|row| {
                let selected = row.folder.is_none() && Some(row.id.as_str()) == shown;
                let ring = focused && current.as_deref() == Some(row.id.as_str());
                let kind = kinds.get(row.id.as_str()).copied();
                let tone = kind.map(|k| change_icon(k, &t).1);
                let id = row.id.clone();
                let folder = row.folder.is_some();
                let repository = repositories.contains(row.id.as_str());
                let label = path_label(&row.id);
                div()
                    .id(SharedString::from(format!("agents-change-{}", row.id)))
                    // Une ligne d'arbre : le chemin entier la nomme (deux fichiers peuvent porter le même nom).
                    .role(Role::TreeItem)
                    .aria_label(if repository { format!("{label}, {}", repository_text()) } else { label })
                    .aria_level(row.depth + 1)
                    .aria_selected(selected)
                    .when_some(row.folder, |d, open| d.aria_expanded(open))
                    .flex()
                    .flex_none()
                    .h(px(TREE_ROW))
                    .items_center()
                    .gap(px(6.0))
                    .pl(px(8.0 + 16.0 * row.depth as f32))
                    .pr(px(8.0))
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .text_role(typography::META, cx)
                    .text_color(tone.unwrap_or(t.fg))
                    .when(ring, |d| d.shadow(vec![focus_ring(t.accent)]))
                    .when(selected, |d| d.bg(t.panel_active))
                    .when(!selected, |d| d.hover(move |s| s.bg(t.panel_hover)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        window.focus(&this.tree_focus, cx);
                        this.tree_pick(&id, folder, cx);
                    }))
                    .child(div().flex_none().text_color(t.fg_muted).child(match row.folder {
                        Some(open) => Icon::new(if open { Lucide::ChevronDown } else { Lucide::ChevronRight }).with_size(px(14.0)).into_any_element(),
                        None if repository => Icon::new(Lucide::FolderGit2).with_size(px(14.0)).into_any_element(),
                        None => inser_workbench::file_icon::file_icon(&row.name, 14.0, cx),
                    }))
                    .child(div().min_w_0().flex_1().truncate().child(path_label(&row.name)))
                    .children(kind.map(|k| div().flex_none().child(change_letter(k))))
                    .test_support()
            }))
            .test_support()
    }

    /// Tout le contenu, à la largeur du panneau.
    fn content(&mut self, width: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        if let Some(remade) = self.store.read(cx).released_copy(&self.task_id) {
            let text = inser_agents::review::actions::release::released_text(remade);
            return Self::banner("agents-changes-released", Role::Status, text, t.fg_muted, cx);
        }
        let retention = self.retention_prompt(cx);
        let diff = self.compare.read(cx).diff_of(&self.task_id);
        let store = self.store.read(cx);
        let connected = store.session_connected(&self.task_id);
        let bash = store.is_bash();
        let slot = store.changes.get(&self.task_id);
        let in_session = diff.scope == DiffScope::Session;
        let loading = matches!(slot, Some(ChangesSlot::Loading { .. })) || matches!(diff.state, ScopeState::Loading { .. });
        let data = slot.and_then(ChangesSlot::data);
        let known = data.is_some_and(|d| d.state == ChangesState::Ready && !d.files.is_empty());
        let truncated = in_session && data.is_some_and(|d| d.truncated);
        // Le cache Session peut survivre à la coupure. Seul le démon actif peut
        // confirmer un relevé de tour Bash, même quand son ancien diff était vide.
        let turn = matches!(diff.scope, DiffScope::LastTurn | DiffScope::Turn(_));
        let other_folder = diff.state.view().is_some_and(|v| v.scope == diff.scope
            && (!v.current(cx) || data.is_some_and(|d| d.repo != v.repo)));
        let missing = if other_folder {
            Some(tr("The session folder changed. Reload changes.", "Le dossier de la session a changé. Recharge les changements."))
        } else if turn && !connected && (bash || diff.state.view().is_some_and(|v| v.measured())) {
            Some(tr("This turn’s comparison is unavailable offline.", "Relevé de ce tour indisponible hors connexion."))
        } else if bash && self.list.read(cx).missing_measurement(cx) {
            Some(if loading {
                tr("Refreshing this turn’s comparison…", "Actualisation du relevé de ce tour…")
            } else {
                tr("This turn’s comparison is unavailable. Reload changes.", "Relevé de ce tour indisponible. Recharge les changements.")
            })
        } else {
            None
        };
        let stale = match slot {
            Some(ChangesSlot::Error { error, .. }) if connected && known => Some(error.clone()),
            _ => None,
        };
        // Une portée indisponible ou en échec dit ses bornes ici, plutôt que dans l'infobulle.
        let problem = (missing.is_none() && matches!(diff.state, ScopeState::Unavailable(_) | ScopeState::Error { .. }))
            .then(|| bounds_text(diff, data, None));
        let versus = self.ahead(cx).filter(|_| truncated && !self.listed.files.is_empty()).map(|a| DiffScope::Branch(a.reference));
        let omitted = diff.state.view().filter(|v| missing.is_none() && v.scope == diff.scope && v.files_omitted > 0)
            .map(|v| (v.files_omitted, v.measured() || matches!(v.scope, DiffScope::BranchFolder(_))));
        let bar = self.bar(width, loading, connected, missing, cx);
        let body = match missing {
            Some(text) => message(text, t.fg_muted, cx),
            None => self.body(width, window, cx),
        };
        div()
            .id("agents-changes")
            .flex()
            .flex_col()
            .size_full()
            .child(bar)
            .when(!connected && known && missing.is_none(), |d| {
                d.child(Self::banner(
                    "agents-changes-offline",
                    Role::Status,
                    tr("Offline · showing the last successful refresh", "Hors connexion · dernière lecture réussie"),
                    t.diag_warning,
                    cx,
                ))
            })
            .when_some(stale, |d, e| d.child(self.failure(e, true, cx)))
            .when_some(problem, |d, text| d.child(Self::banner("diff-bounds", Role::Alert, text, t.diag_warning, cx)))
            .when(truncated, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_none()
                        .flex_wrap()
                        .items_center()
                        .pr(px(12.0))
                        .child(Self::banner("agents-changes-truncated", Role::Label, partial_text(), t.diag_warning, cx))
                        // Vide, la liste propose déjà d'en sortir, à sa place.
                        .children(versus.map(|scope| div().pl(px(12.0)).pb(px(8.0)).child(self.versus(scope, cx)))),
                )
            })
            .when_some(omitted, |d, (n, partial)| {
                let text = if !partial {
                    tr_format!("{} more file(s) not listed (limit reached).", "{} fichier(s) de plus non listé(s) (limite atteinte).", n)
                } else if n == 1 {
                    tr("1 file could not be compared.", "1 fichier non comparé.").into()
                } else {
                    tr_format!("{n} files could not be compared.", "{n} fichiers non comparés.")
                };
                d.child(Self::banner("agents-changes-omitted", Role::Label, text, t.diag_warning, cx))
            })
            // Ce que la dernière action a fait, et la confirmation en cours.
            .when(connected && !bash, |d| d.child(self.actions.clone()))
            .when(connected && bash, |d| d.children(retention))
            .when(in_session, |d| d.child(self.folders.clone()))
            .child(body)
            .children(self.popup(window, cx))
            .into_any_element()
    }
}

impl Render for ChangesTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.catch_up(cx);
        // La largeur est celle du panneau, pendant une transition comme en fenêtre séparée.
        let view = cx.entity();
        div().flex_1().min_h_0().size_full().child(container_query(move |size, window, cx| {
            view.update(cx, |this, cx| this.content(f32::from(size.width), window, cx))
        }))
    }
}

#[cfg(test)]
mod tests;
