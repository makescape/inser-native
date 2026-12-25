//! Colonne de droite de la session active (`ContextPanel.tsx`, lot 4, AC-4.1) : ses onglets
//! (`ReviewTabs`, un jeu par session), puis le contenu de l'onglet affiché. Fichiers, Terminal,
//! Chat latéral, Agents, Mission et « Nouvel onglet » : les vues d'`inser_agents_ui::review` ;
//! Changements : ici (`harness_changes` : arbre des fichiers et lignes du diff, actions de revue).
//!
//! Le panneau prend la largeur que lui donne `AgentsView` (celle choisie, moins ce qu'il faut au fil).
//!
//! Sans session, le jeu d'onglets `NO_SESSION` commence sur la page « Nouvel onglet » (recherche
//! désactivée) ; chaque outil y montre son état vide ([`no_session_screen`]) sans rien demander au
//! harness. Fermer le dernier onglet ferme le panneau.

use inser_ui::control::{Control, ControlStyle as _};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AnyView, App, AppContext as _, Bounds, Context, DismissEvent, DragMoveEvent, Entity, FocusHandle,
    InteractiveElement, IntoElement, KeyDownEvent, Modifiers, MouseButton, MouseDownEvent, ParentElement, Pixels, Point,
    Render, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Subscription, Transformation, Window, canvas,
    div, point, px, radians,
};
use inser_agents::derive::{FileNode, changes_summary, file_tree, totals};
use inser_agents::harness::{Changes, ChangesState, FileChange, FileStatus, TaskState};
use inser_agents::review::actions::ReviewActions;
use inser_agents::review::tree_nav::{NavRow, TreeKey, TreeMove, current_row, tree_key};
use inser_agents::review::tabs::{
    NO_SESSION, ReviewTab, ReviewTabs, TabSet, active_tab, all_closed, close_by_hand, close_others, close_right,
    move_tab, step_tab, tab_key, tabs_of,
};
use inser_agents::review::terminals::TaskTerminals;
use inser_agents::store::{AgentsStore, ChangesSlot};
use inser_agents::review::preview::PreviewTabs;
use inser_agents_ui::device_review::{DeviceReview, DeviceReviewEvent, add_manually, start_window_capture};
use inser_agents_ui::review::new_tab::devices_label;
use inser_agents_ui::review::preview::PreviewPane;
use inser_agents_ui::review::{
    AgentsTab, CodeLines, FilesTab, MissionTab, NewTab, ReviewActionsView, SideChat, TaskTerminal,
};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::primitives::{Lucide, panel};
use inser_ui::typography::{self, Typography as _};
use inser_ui::{Tokens, TokensExt};
use inser_workbench::{Menu, MenuItem, MenuPlacement, menu_popup};

use crate::{CONTEXT_TABS_KEY_CONTEXT, MoveContextTabLeft, MoveContextTabRight};

/// Id du panneau (cible du bouton de la barre de titre).
pub const CONTEXT_PANEL_ID: &str = "agents-context";

/// Barre d'onglets, onglet et bouton « + » (px). Onglets de 32 et « + » de 28 comme Claude
/// Desktop ; la barre reste à 38, la hauteur de l'en-tête du volet du fil voisin
/// (`session_panes.rs`), pour que leurs lignes restent alignées (44 comme Claude les décalerait de
/// 3 px).
pub const TAB_BAR_HEIGHT: f32 = 38.0;
pub const TAB_HEIGHT: f32 = 32.0;
pub const NEW_TAB_SIZE: f32 = 28.0;
/// Largeur d'un onglet (Codex Desktop) : la place de la bande répartie à parts égales entre ces
/// bornes ; sous le minimum, la bande défile.
pub const TAB_MIN_WIDTH: f32 = 90.0;
pub const TAB_MAX_WIDTH: f32 = 240.0;

/// La largeur d'un onglet de la bande : à parts égales (base nulle, croissance et rétrécissement
/// égaux), entre `TAB_MIN_WIDTH` et `TAB_MAX_WIDTH`.
pub fn tab_width<E: Styled>(e: E) -> E {
    e.flex_grow(1.0).flex_shrink(1.0).flex_basis(px(0.0)).min_w(px(TAB_MIN_WIDTH)).max_w(px(TAB_MAX_WIDTH))
}

/// L'interstice entre deux onglets de la bande, et entre la bande et « + » (px).
pub const TAB_GAP: f32 = 2.0;
pub const NEW_TAB_GAP: f32 = 4.0;

/// La largeur de la bande de `n` onglets dans la barre : toute la place laissée par « + », sans
/// dépasser `n` onglets à `TAB_MAX_WIDTH` ; « + » suit ainsi le dernier onglet (au plus large,
/// la bande s'arrête après lui) et reste en vue quand elle déborde (elle rétrécit et défile, ses
/// onglets restent à `TAB_MIN_WIDTH`).
pub fn strip_width<E: Styled>(e: E, n: usize) -> E {
    let widest = n as f32 * TAB_MAX_WIDTH + n.saturating_sub(1) as f32 * TAB_GAP;
    e.flex_grow(1.0).flex_shrink(1.0).flex_basis(px(0.0)).min_w_0().max_w(px(widest))
}

/// La fin de la barre, quand elle touche le haut de la fenêtre : la place libre après « + »
/// déplace la fenêtre, et un double-clic l'agrandit. Les onglets sont servis d'abord : la bande
/// ne cède que `DRAG_MIN_WIDTH`, qui reste attrapable quand elle déborde.
fn window_handle() -> gpui_kit::Stateful<gpui_kit::Div> {
    inser_ui::window_chrome::drag_region("agents-ctx-drag").min_w(px(DRAG_MIN_WIDTH))
}

const DRAG_MIN_WIDTH: f32 = 12.0;
/// Le poids de la bande face à cette zone, qui grandit de 1.
const STRIP_GROW: f32 = 1000.0;

// ---------- logique pure ----------

/// Le libellé d'un onglet (un terminal : son rang parmi les terminaux, s'il y en a plusieurs).
pub fn tab_label(tab: &ReviewTab, open: &[ReviewTab]) -> String {
    match tab {
        ReviewTab::Files => tr("Files", "Fichiers").into(),
        ReviewTab::Changes => tr("Changes", "Changements").into(),
        ReviewTab::Home => tr("New tab", "Nouvel onglet").into(),
        ReviewTab::Side => tr("Side chat", "Chat latéral").into(),
        ReviewTab::Agents { .. } => "Agents".into(),
        ReviewTab::Mission { .. } => "Mission".into(),
        ReviewTab::Terminal { .. } => ranked("Terminal", tab, open, |t| matches!(t, ReviewTab::Terminal { .. })),
        ReviewTab::Preview { .. } => ranked(tr("Preview", "Aperçu"), tab, open, |t| matches!(t, ReviewTab::Preview { .. })),
        ReviewTab::Devices => devices_label().into(),
    }
}

/// `name`, suivi du rang de `tab` parmi les onglets du même genre s'il y en a plusieurs.
fn ranked(name: &str, tab: &ReviewTab, open: &[ReviewTab], same: impl Fn(&ReviewTab) -> bool) -> String {
    match rank_of(tab, open, same) {
        Some(rank) => format!("{name} {rank}"),
        None => name.to_string(),
    }
}

/// Le rang affiché de `tab` parmi les onglets du même genre ; `None` s'il est seul.
fn rank_of(tab: &ReviewTab, open: &[ReviewTab], same: impl Fn(&ReviewTab) -> bool) -> Option<usize> {
    let kin: Vec<&ReviewTab> = open.iter().filter(|t| same(t)).collect();
    (kin.len() > 1).then(|| kin.iter().position(|t| *t == tab).map_or(1, |i| i + 1))
}

/// L'icône d'un onglet.
pub fn tab_icon(tab: &ReviewTab) -> Lucide {
    match tab {
        ReviewTab::Changes => Lucide::GitCompare,
        ReviewTab::Terminal { .. } => Lucide::SquareTerminal,
        ReviewTab::Home => Lucide::Plus,
        ReviewTab::Side => Lucide::MessagesSquare,
        ReviewTab::Agents { .. } => Lucide::Bot,
        ReviewTab::Mission { .. } => Lucide::ListChecks,
        ReviewTab::Files => Lucide::Files,
        ReviewTab::Preview { .. } => Lucide::Globe,
        ReviewTab::Devices => Lucide::Smartphone,
    }
}

/// L'info-bulle d'un onglet : son raccourci Ctrl+1 … Ctrl+9 (⌘1 … ⌘9 sous macOS).
pub fn tab_title(label: &str, index: usize) -> String {
    if index < 9 { format!("{label} ({})", inser_ui::keys::label(&format!("Ctrl+{}", index + 1))) } else { label.to_string() }
}

/// L'info-bulle de la croix : les raccourcis réellement liés (Ctrl+W dans le panneau, Suppr sur
/// la bande).
pub fn close_title() -> String {
    tr_format!("Close ({}, Delete)", "Fermer ({}, Suppr)", inser_ui::keys::label("Ctrl+W"))
}

/// L'info-bulle du « + » et son raccourci.
pub fn new_tab_title() -> String {
    tr_format!("New tab ({})", "Nouvel onglet ({})", inser_ui::keys::label("Ctrl+T"))
}

/// Ce qu'une touche fait sur la bande d'onglets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabKey {
    Select(usize),
    /// Fermer l'onglet affiché (Suppr, Retour arrière).
    Close,
    /// Le menu de l'onglet affiché (Maj+F10, touche Menu).
    Menu,
}

/// ←/→ (en boucle), Origine/Fin, Suppr ou Retour arrière, Maj+F10 ; `n` onglets, `i` l'affiché.
/// Avec un modificateur, la touche n'est pas pour la bande (Ctrl+Maj+←/→ déplace l'onglet).
pub fn tab_key_action(key: &str, mods: &Modifiers, i: usize, n: usize) -> Option<TabKey> {
    if n == 0 {
        return None;
    }
    if (key == "f10" && mods.shift && !mods.control && !mods.alt && !mods.platform) || matches!(key, "menu" | "contextmenu" | "apps")
    {
        return Some(TabKey::Menu);
    }
    if mods.control || mods.alt || mods.platform || mods.shift || mods.function {
        return None;
    }
    match key {
        "right" => Some(TabKey::Select((i + 1) % n)),
        "left" => Some(TabKey::Select((i + n - 1) % n)),
        "home" => Some(TabKey::Select(0)),
        "end" => Some(TabKey::Select(n - 1)),
        "delete" | "backspace" => Some(TabKey::Close),
        _ => None,
    }
}

/// Une entrée du menu d'un onglet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabOp {
    Close,
    CloseOthers,
    CloseRight,
    CloseAll,
    MoveLeft,
    MoveRight,
}

impl TabOp {
    pub fn label(self) -> &'static str {
        match self {
            TabOp::Close => tr("Close tab", "Fermer l'onglet"),
            TabOp::CloseOthers => tr("Close other tabs", "Fermer les autres onglets"),
            TabOp::CloseRight => tr("Close tabs to the right", "Fermer les onglets à droite"),
            TabOp::CloseAll => tr("Close all tabs", "Fermer tous les onglets"),
            TabOp::MoveLeft => tr("Move left", "Déplacer vers la gauche"),
            TabOp::MoveRight => tr("Move right", "Déplacer vers la droite"),
        }
    }

    /// Les onglets après l'opération sur l'onglet `key`. Fermer le dernier onglet, ou tous, rend
    /// le jeu vide ([`all_closed`]) : `ContextPanel::change` ferme alors le panneau.
    pub fn apply(self, set: &TabSet, key: &str) -> TabSet {
        match self {
            TabOp::Close => close_by_hand(set, key),
            TabOp::CloseOthers => close_others(set, key),
            TabOp::CloseRight => close_right(set, key),
            TabOp::CloseAll => all_closed(),
            TabOp::MoveLeft => step_tab(set, key, -1),
            TabOp::MoveRight => step_tab(set, key, 1),
        }
    }

    /// Une entrée sans effet (un seul onglet, rien à droite, au bord) est désactivée ; fermer
    /// (le dernier onglet, ou tous) a toujours un effet : le panneau se ferme.
    pub fn enabled(self, set: &TabSet, key: &str) -> bool {
        self.apply(set, key) != *set
    }
}

/// Le menu d'un onglet, dans l'ordre (`None` : un séparateur).
pub const TAB_MENU: [Option<TabOp>; 7] = [
    Some(TabOp::Close),
    Some(TabOp::CloseOthers),
    Some(TabOp::CloseRight),
    Some(TabOp::CloseAll),
    None,
    Some(TabOp::MoveLeft),
    Some(TabOp::MoveRight),
];

/// Le point d'insertion d'un onglet glissé : le nombre d'onglets dont le milieu est à gauche du
/// pointeur (`mids` : les milieux, de gauche à droite).
pub fn drop_slot(mids: &[f32], x: f32) -> usize {
    mids.iter().take_while(|m| **m < x).count()
}

/// Le rang final d'un onglet parti de `from` et posé au point d'insertion `slot` ; `None` s'il ne
/// bouge pas (posé sur sa propre place, de part ou d'autre).
pub fn drop_target(from: usize, slot: usize) -> Option<usize> {
    if slot == from || slot == from + 1 {
        return None;
    }
    Some(if slot > from { slot - 1 } else { slot })
}

/// Un onglet qu'on glisse sur la bande : sa session et sa clé, relues au dépôt (l'onglet a pu
/// être fermé, ou la session changer, pendant le glisser).
#[derive(Debug, Clone)]
pub struct TabDrag {
    owner: String,
    key: String,
    label: SharedString,
}

/// Ce qui suit le pointeur pendant le glisser : le nom de l'onglet.
struct TabGhost {
    label: SharedString,
}

impl Render for TabGhost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        div()
            .flex()
            .control(Control::MD, (26.0, 6.0), cx)
            .items_center()
            .px(px(8.0))
            // Le fantôme flotte au-dessus du contenu : un voile y laisserait lire ce qu'il couvre.
            .bg(if inser_ui::appearance::studio(cx) { t.raised } else { t.chrome_hover })
            .border_1()
            .border_color(t.divider)
            .text_role(typography::TAB, cx)
            .text_color(t.fg)
            .opacity(0.9)
            .child(self.label.clone())
    }
}

/// Le menu ouvert d'un onglet : sa session, où il est posé.
struct TabMenu {
    owner: String,
    menu: Entity<Menu>,
    at: Point<Pixels>,
    _dismiss: Subscription,
}

/// Ce que montre l'onglet Changements.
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
    pub file: Option<FileChange>,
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

/// Les lignes visibles de l'arbre (les dossiers repliés cachent leurs enfants).
pub fn change_rows(nodes: &[FileNode], collapsed: &HashSet<String>) -> Vec<ChangeRow> {
    fn walk(nodes: &[FileNode], depth: usize, collapsed: &HashSet<String>, out: &mut Vec<ChangeRow>) {
        for n in nodes {
            let open = !collapsed.contains(&n.id);
            out.push(ChangeRow {
                id: n.id.clone(),
                name: n.name.clone(),
                depth,
                folder: n.children.as_ref().map(|_| open),
                file: n.file.clone(),
            });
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

/// Le fichier montré : celui choisi s'il existe encore, sinon le premier.
pub fn shown_file<'a>(files: &'a [FileChange], selected: Option<&str>) -> Option<&'a FileChange> {
    files.iter().find(|f| Some(f.path.as_str()) == selected).or_else(|| files.first())
}

/// La lettre d'état d'un fichier et sa teinte.
pub fn status_letter(status: FileStatus, t: &Tokens) -> (&'static str, gpui_kit::Rgba) {
    match status {
        FileStatus::A => ("A", t.git_added),
        FileStatus::M => ("M", t.git_modified),
        FileStatus::D => ("D", t.git_deleted),
        FileStatus::R => ("R", t.git_untracked),
    }
}

/// « Depuis abc1234 », et son info-bulle.
pub fn since_label(c: &Changes) -> (String, String) {
    if c.base.is_empty() {
        return (tr("Changes", "Changements").into(), tr("Changes in the session folder", "Changements du dossier de la session").into());
    }
    let short: String = c.base.chars().take(7).collect();
    let tip = match &c.checkpoint {
        Some(cp) => format!("base {} → checkpoint {cp}", c.base),
        None => format!("base {}", c.base),
    };
    (short, tip)
}

/// Ce que montre un outil sans session : un titre et une phrase (l'état vide de Claude Desktop).
pub fn no_session_screen(tab: &ReviewTab) -> (&'static str, &'static str) {
    match tab {
        ReviewTab::Changes => (tr("Changes will appear here", "Les modifications s'affichent ici"), tr(
            "Start a session to see changes to its files.",
            "Démarrez une session pour voir les modifications apportées à ses fichiers.",
        )),
        ReviewTab::Files => (tr(
            "Session files will appear here",
            "Les fichiers de la session apparaissent ici",
        ), tr(
            "Start a session to browse the files in its folder.",
            "Démarrez une session pour parcourir les fichiers de son dossier.",
        )),
        ReviewTab::Agents { .. } => (tr("Subagents will appear here", "Les sous-agents apparaissent ici"), tr(
            "Start a session to follow the subagents working on delegated tasks.",
            "Démarrez une session pour suivre les sous-agents à qui l'agent délègue une partie du travail.",
        )),
        ReviewTab::Mission { .. } => (tr("Missions will appear here", "Les missions apparaissent ici"), tr(
            "Start a session to track the agent’s plans and workers.",
            "Démarrez une session pour suivre les plans et les travailleurs lancés par l'agent.",
        )),
        ReviewTab::Terminal { .. } => (tr("Terminal requires a session", "Le terminal s'ouvre dans une session"), tr(
            "Start a session to open a terminal in its folder.",
            "Démarrez une session pour ouvrir un terminal dans son dossier.",
        )),
        ReviewTab::Side => (tr("Side chat requires a session", "Le chat latéral s'ouvre dans une session"), tr(
            "Start a session to ask a question alongside its thread.",
            "Démarrez une session pour poser une question à côté de son fil.",
        )),
        ReviewTab::Preview { .. } => (tr("Preview requires a session", "L’aperçu s’ouvre dans une session"), tr(
            "Start a session, then open one of its local servers from the session card, shown beside the thread when the window is wide enough.",
            "Démarrez une session, puis ouvrez l’un de ses serveurs locaux depuis sa fiche, affichée à côté du fil quand la fenêtre est assez large.",
        )),
        ReviewTab::Devices => (tr("Devices require a session", "Les appareils s’ouvrent dans une session"), tr(
            "Start a session to reserve a virtual device and add its capture to the draft.",
            "Démarrez une session pour réserver un appareil virtuel et joindre sa capture au brouillon.",
        )),
        // Rendue par `NewTab` (recherche désactivée) : jamais ici.
        ReviewTab::Home => (tr("New tab", "Nouvel onglet"), tr("Start a session to search its files.", "Démarrez une session pour rechercher dans ses fichiers.")),
    }
}

/// L'état vide d'un outil sans session : un titre, une phrase, au milieu du corps.
fn empty_state(title: &'static str, text: &'static str, t: &Tokens, cx: &App) -> AnyElement {
    div()
        .id("agents-ctx-empty")
        .role(gpui_kit::Role::Label)
        .aria_label(title)
        .aria_description(text)
        .flex()
        .flex_col()
        .flex_1()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .px(px(24.0))
        .text_center()
        .child(div().text_role(typography::EMPTY_TITLE, cx).text_color(t.fg).child(title))
        .child(div().max_w(px(320.0)).text_role(typography::BODY, cx).text_color(t.fg_muted).child(text))
        .into_any_element()
}

fn active_task(s: &AgentsStore) -> Option<String> {
    s.shown_panes().get(s.active_pane()).cloned()
}

fn message(text: impl Into<SharedString>, color: gpui_kit::Rgba, cx: &App) -> AnyElement {
    let text: SharedString = text.into();
    // Un seul message à la fois par parent (états exclusifs) : l'id fixe ne se répète pas.
    div()
        .id("agents-ctx-message")
        .role(gpui_kit::Role::Label)
        .aria_label(text.clone())
        .flex()
        .flex_1()
        .items_center()
        .justify_center()
        .px(px(16.0))
        .text_center()
        .text_role(typography::BODY, cx)
        .text_color(color)
        .child(text)
        .into_any_element()
}

// ---------- le panneau ----------

pub struct ContextPanel {
    /// Dans une fenêtre secondaire, la session est donnée par son propre onglet.
    owner: Option<String>,
    store: Entity<AgentsStore>,
    tabs: Entity<ReviewTabs>,
    /// Les vues des onglets, par session puis clé d'onglet (`tab_key`).
    views: HashMap<(String, String), AnyView>,
    /// L'onglet Changements de chaque session.
    changes: HashMap<String, Entity<ChangesTab>>,
    /// Le dernier (session, onglet) affiché : un Changements nouvellement montré relit les changements.
    shown: Option<(String, String)>,
    /// U53-E04 · La colonne revient à l'écran ([`Self::column_shown`]) : l'onglet Terminal affiché
    /// est de nouveau montré, même s'il n'a pas changé.
    column_back: bool,
    focus: FocusHandle,
    /// La bande des onglets : trop étroite, elle défile, l'actif en vue.
    strip: ScrollHandle,
    /// (session, actif, nombre) au dernier défilement de la bande.
    revealed: Option<(String, usize, usize)>,
    /// Le corps de l'onglet : le focus qui y entre est retenu pour l'onglet montré, et rendu quand
    /// on y revient (Ctrl+1…, retour à la session).
    body_focus: FocusHandle,
    last_focus: Rc<RefCell<HashMap<(String, String), FocusHandle>>>,
    _focus_in: Option<Subscription>,
    _observe: [Subscription; 2],
    /// Le menu d'un onglet (clic droit, Maj+F10).
    menu: Option<TabMenu>,
    /// Glisser en cours au-dessus de la bande : la clé de l'onglet glissé et son point d'insertion
    /// (`None` : hors de la bande, ou posé sur place).
    drag: Option<(String, Option<usize>)>,
    /// Le rectangle de chaque onglet au dernier rendu (point d'insertion d'un glisser, menu au clavier).
    tab_bounds: Rc<RefCell<Vec<Bounds<Pixels>>>>,
    /// US23 : ce panneau parmi ceux qui montrent des aperçus ; fermé, il ne montre plus rien.
    viewer: u64,
    _release: Subscription,
    /// US26 : le panneau Appareils de chaque session, gardé tant qu'elle existe (fermer
    /// l'onglet ne perd ni la réservation ni sa provenance).
    devices: HashMap<String, (Entity<DeviceReview>, Subscription)>,
}

impl ContextPanel {
    /// Le focus est-il dans le panneau (bande d'onglets ou corps) ? Lu sur la dernière image
    /// rendue : vrai encore juste après sa fermeture.
    pub fn contains_focus(&self, window: &Window, cx: &App) -> bool {
        self.focus.contains_focused(window, cx) || self.body_focus.contains_focused(window, cx)
    }

    pub(crate) fn focus_tabs(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus, cx);
    }

    /// L'arrêt de [`Self::focus_tabs`].
    pub(crate) fn tabs_focus(&self) -> FocusHandle {
        self.focus.clone()
    }

    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        let tabs = ReviewTabs::global(cx);
        let observe = [cx.observe(&store, |_, _, cx| cx.notify()), cx.observe(&tabs, |_, _, cx| cx.notify())];
        let viewer = cx.entity_id().as_u64();
        let release = cx.on_release(move |_, cx| {
            if let Some(previews) = PreviewTabs::try_global(cx) {
                previews.update(cx, |p, cx| p.show_in(viewer, None, cx));
            }
        });
        Self {
            viewer,
            _release: release,
            store,
            tabs,
            owner: None,
            views: HashMap::new(),
            changes: HashMap::new(),
            shown: None,
            column_back: false,
            focus: cx.focus_handle(),
            strip: ScrollHandle::new(),
            revealed: None,
            body_focus: cx.focus_handle(),
            last_focus: Rc::default(),
            _focus_in: None,
            _observe: observe,
            menu: None,
            drag: None,
            tab_bounds: Rc::default(),
            devices: HashMap::new(),
        }
    }

    /// U53-E04 · La colonne qui porte ce panneau revient à l'écran (la vue Agents l'appelle).
    pub(crate) fn column_shown(&mut self) {
        self.column_back = true;
    }

    pub(crate) fn for_session(task: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self { owner: Some(task), ..Self::new(window, cx) }
    }

    fn task(&self, cx: &App) -> Option<String> {
        self.owner.clone().or_else(|| active_task(self.store.read(cx)))
    }

    /// Le seul chemin qui change les onglets de `owner` depuis le panneau (croix, Suppr, Ctrl+W,
    /// clic du milieu, menu, glisser) : `op` s'applique au jeu tel qu'il est maintenant, puis
    /// chaque terminal fermé tue son shell (rien d'orphelin) ; le chat latéral reste au harness.
    /// Idempotent : un onglet déjà parti ne change rien. Une opération qui a tout fermé
    /// ([`all_closed`] : le dernier onglet, ou « Fermer tous les onglets ») ferme le panneau, comme
    /// Claude et Codex ; le jeu garde la page « Nouvel onglet », qu'on retrouve en le rouvrant.
    /// `owner` : une session, ou [`NO_SESSION`].
    pub(crate) fn change(owner: &str, op: impl FnOnce(&TabSet) -> TabSet, cx: &mut App) {
        let done = ReviewTabs::global(cx).update(cx, |t, cx| t.apply(owner, op, cx));
        for tab in done.closed {
            match tab {
                ReviewTab::Terminal { id } => TaskTerminals::global(cx).update(cx, |t, cx| t.close_terminal(id, cx)).detach(),
                // US23 : le moteur et le profil de l'aperçu, jamais le serveur.
                ReviewTab::Preview { id } => PreviewTabs::global(cx).update(cx, |p, cx| p.close(id, cx)),
                _ => {}
            }
        }
        if done.emptied {
            AgentsStore::global(cx).update(cx, |s, cx| s.set_session_context(owner, false, cx));
        }
    }

    /// Ferme l'onglet `key` de `owner` (le dernier : le panneau aussi).
    fn close(owner: &str, key: &str, cx: &mut App) {
        Self::change(owner, |s| close_by_hand(s, key), cx);
    }

    /// Ouvre le menu de l'onglet `key` au point `at` (coordonnées de la fenêtre). Ses entrées
    /// relisent les onglets au moment du choix : la session et l'onglet sont ceux du clic.
    fn open_menu(&mut self, owner: String, key: String, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let set = self.tabs.read(cx).tabs(&owner);
        let Some(tab) = set.open.iter().find(|t| tab_key(t) == key) else { return };
        let label = tr_format!("Tab {}", "Onglet {}", tab_label(tab, &set.open));
        let items = TAB_MENU
            .iter()
            .map(|entry| match entry {
                None => MenuItem::Separator,
                Some(op) => {
                    let (op, owner, key) = (*op, owner.clone(), key.clone());
                    let enabled = op.enabled(&set, &key);
                    MenuItem::action(op.label(), move |_, cx| ContextPanel::change(&owner, |s| op.apply(s, &key), cx))
                        .disabled(!enabled)
                }
            })
            .collect();
        let menu = cx.new(|cx| Menu::new(label, items, window, cx));
        let dismiss = cx.subscribe_in(&menu, window, |this, _, _: &DismissEvent, _, cx| {
            this.menu = None;
            cx.notify();
        });
        self.menu = Some(TabMenu { owner, menu, at, _dismiss: dismiss });
        cx.notify();
    }

    /// Un onglet glissé au-dessus de la bande : le point d'insertion suit le pointeur ; près d'un
    /// bord, la bande défile.
    fn on_tab_drag_move(&mut self, e: &DragMoveEvent<TabDrag>, cx: &mut Context<Self>) {
        let drag = e.drag(cx).clone();
        let pos = e.event.position;
        let set = self.tabs.read(cx).tabs(&drag.owner);
        let owner_shown = self.task(cx).as_deref().unwrap_or(NO_SESSION) == drag.owner;
        let from = set.open.iter().position(|t| tab_key(t) == drag.key);
        let slot = match from {
            Some(from) if owner_shown && e.bounds.contains(&pos) => {
                let edge = px(24.0);
                let step = if pos.x < e.bounds.origin.x + edge {
                    px(8.0)
                } else if pos.x > e.bounds.origin.x + e.bounds.size.width - edge {
                    px(-8.0)
                } else {
                    px(0.0)
                };
                if step != px(0.0) {
                    let mut offset = self.strip.offset();
                    let max = self.strip.max_offset().x;
                    offset.x = (offset.x + step).clamp(-max, px(0.0));
                    self.strip.set_offset(offset);
                }
                let mids: Vec<f32> =
                    self.tab_bounds.borrow().iter().take(set.open.len()).map(|b| f32::from(b.origin.x + b.size.width / 2.0)).collect();
                // Posé sur sa propre place : pas de repère.
                let slot = drop_slot(&mids, f32::from(pos.x));
                drop_target(from, slot).map(|_| slot)
            }
            _ => None,
        };
        let next = Some((drag.key, slot));
        if self.drag != next {
            self.drag = next;
            cx.notify();
        }
    }

    /// Un onglet posé sur la bande : il prend le rang du point d'insertion, relu sur les onglets
    /// d'aujourd'hui (fermé pendant le glisser, ou d'une autre session : rien).
    fn on_tab_drop(&mut self, drag: &TabDrag, cx: &mut Context<Self>) {
        let slot = self.drag.take().and_then(|(_, slot)| slot);
        cx.notify();
        let Some(slot) = slot else { return };
        if self.task(cx).as_deref().unwrap_or(NO_SESSION) != drag.owner {
            return;
        }
        let key = drag.key.clone();
        Self::change(
            &drag.owner,
            |s| {
                let Some(from) = s.open.iter().position(|t| tab_key(t) == key) else { return s.clone() };
                match drop_target(from, slot) {
                    Some(to) => move_tab(s, &key, to),
                    None => s.clone(),
                }
            },
            cx,
        );
    }

    /// La vue d'un onglet, créée à la première demande.
    fn tab_view(&mut self, task: &str, tab: &ReviewTab, open: &[ReviewTab], window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if *tab == ReviewTab::Changes {
            let view = self
                .changes
                .entry(task.to_string())
                .or_insert_with(|| cx.new(|cx| ChangesTab::new(task.to_string(), window, cx)))
                .clone();
            return view.into_any_element();
        }
        if *tab == ReviewTab::Devices {
            return self.devices_view(task, cx).into_any_element();
        }
        let key = (task.to_string(), tab_key(tab));
        match tab {
            ReviewTab::Agents { agent, turn } => {
                if let Some(view) = self.views.get(&key).and_then(|v| v.clone().downcast::<AgentsTab>().ok()) {
                    if view.read(cx).agent() != agent.as_deref() || view.read(cx).agent_turn() != *turn {
                        let agent = agent.clone();
                        view.update(cx, |v, cx| v.set_agent_at(agent, *turn, cx));
                    }
                    return view.into_any_element();
                }
            }
            ReviewTab::Terminal { id: term } => {
                // Le nom accessible du terminal suit le rang de son onglet (« Terminal 2 »).
                let rank = rank_of(tab, open, |t| matches!(t, ReviewTab::Terminal { .. }));
                let view = match self.views.get(&key).and_then(|v| v.clone().downcast::<TaskTerminal>().ok()) {
                    Some(view) => view,
                    None => {
                        let view = cx.new(|cx| TaskTerminal::new(task.to_string(), *term, window, cx));
                        self.views.insert(key, view.clone().into());
                        view
                    }
                };
                view.update(cx, |v, cx| v.set_rank(rank, cx));
                return view.into_any_element();
            }
            ReviewTab::Mission { call, .. } => {
                if let Some(view) = self.views.get(&key).and_then(|v| v.clone().downcast::<MissionTab>().ok()) {
                    if view.read(cx).call() != call.as_deref() {
                        let call = call.clone();
                        view.update(cx, |v, cx| v.set_call(call, cx));
                    }
                    return view.into_any_element();
                }
            }
            _ => {
                if let Some(view) = self.views.get(&key) {
                    return view.clone().into_any_element();
                }
            }
        }
        let id = task.to_string();
        let view: AnyView = match tab {
            ReviewTab::Files => cx.new(|cx| FilesTab::new(id, window, cx)).into(),
            ReviewTab::Side => cx.new(|cx| SideChat::new(id, window, cx)).into(),
            ReviewTab::Home => cx.new(|cx| NewTab::new(id, window, cx)).into(),
            ReviewTab::Agents { agent, turn } => cx.new(|cx| AgentsTab::new(id, agent.clone(), window, cx).with_turn(*turn)).into(),
            ReviewTab::Mission { call, .. } => cx.new(|cx| MissionTab::new(id, call.clone(), window, cx)).into(),
            ReviewTab::Preview { id: preview } => cx.new(|cx| PreviewPane::new(*preview, id, window, cx)).into(),
            ReviewTab::Changes | ReviewTab::Devices | ReviewTab::Terminal { .. } => unreachable!("traité plus haut"),
        };
        self.views.insert(key, view.clone());
        view.into_any_element()
    }

    /// US26 : le panneau Appareils de `task`, créé à la première demande. Il suit lui-même son
    /// brouillon, son profil et la connexion du harness (`DeviceReview::for_session`). Ses
    /// demandes partent au fil visé : capture de fenêtre (US25) au compositeur ouvert de ce fil,
    /// ajout manuel au sélecteur de fichiers de ce brouillon ; un refus s'affiche dans le panneau.
    fn devices_view(&mut self, task: &str, cx: &mut Context<Self>) -> Entity<DeviceReview> {
        if let Some((view, _)) = self.devices.get(task) {
            return view.clone();
        }
        let view = cx.new(|cx| DeviceReview::for_session(task.to_string(), cx));
        let sub = cx.subscribe(&view, |_, view, event: &DeviceReviewEvent, cx| {
            let refused = match event {
                DeviceReviewEvent::CaptureWindow(d) => {
                    let label = AgentsStore::global(cx).read(cx).title_of(&d.task);
                    start_window_capture(d.clone(), label, cx).err()
                }
                DeviceReviewEvent::AddManually(d) => add_manually(d.clone(), cx).err(),
                // La vue a déjà modifié le seul brouillon visé, à la même génération.
                DeviceReviewEvent::Attached { .. } | DeviceReviewEvent::Removed { .. } => None,
            };
            if let Some(notice) = refused {
                view.update(cx, |v, cx| v.show_notice(notice, cx));
            }
        });
        self.devices.insert(task.to_string(), (view.clone(), sub));
        view
    }

    /// Oublie les vues des onglets fermés et des sessions disparues (la page « Nouvel onglet »
    /// sans session reste tant que son onglet est ouvert). US23 : un aperçu dont l'onglet ou la
    /// session a disparu par un autre chemin libère son moteur.
    fn prune(&mut self, cx: &mut App) {
        let s = self.store.read(cx);
        let sets = &self.tabs.read(cx).sets;
        let kept = |task: &str, key: &str| {
            (task == NO_SESSION || s.tasks.contains_key(task)) && tabs_of(sets, task).open.iter().any(|t| tab_key(t) == key)
        };
        self.views.retain(|(task, key), _| kept(task, key));
        self.changes.retain(|task, _| s.tasks.contains_key(task));
        self.devices.retain(|task, _| s.tasks.contains_key(task));
        self.last_focus.borrow_mut().retain(|(task, key), _| kept(task, key));
        let gone: Vec<u64> = PreviewTabs::try_global(cx)
            .map(|p| {
                let p = p.read(cx);
                p.ids().filter(|&(task, id)| !kept(task, &tab_key(&ReviewTab::Preview { id }))).map(|(_, id)| id).collect()
            })
            .unwrap_or_default();
        if !gone.is_empty() {
            PreviewTabs::global(cx).update(cx, |p, cx| p.reconcile(|_, id| !gone.contains(&id), cx));
        }
    }

    /// US23 : ce que ce panneau montre, pour le premier plan des aperçus.
    fn show_preview(&self, shown: Option<(String, ReviewTab)>, cx: &mut App) {
        let viewer = self.viewer;
        let shown = shown.map(|(task, tab)| (task, if let ReviewTab::Preview { id } = tab { Some(id) } else { None }));
        PreviewTabs::global(cx).update(cx, |p, cx| p.show_in(viewer, shown, cx));
    }

    fn tab_bar(&self, owner: Option<String>, set: &TabSet, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let owner_s = owner.clone().unwrap_or_default();
        let n = set.open.len();
        let active = set.active.min(n.saturating_sub(1));
        let keys_set = set.clone();
        let keys_owner = owner_s.clone();
        let (move_owner, move_set) = (owner_s.clone(), set.clone());
        let (move_owner_r, move_set_r) = (owner_s.clone(), set.clone());
        // Glisser : l'onglet soulevé, et le point d'insertion à marquer.
        let menu_open = self.menu.is_some();
        // Barre de titre rangée au-dessus de la barre latérale : celle-ci est en haut de la fenêtre.
        let at_top = crate::view::bar_joined(self.store.read(cx), window.viewport_size().width.into(), cx);
        let (lifted, slot) = match &self.drag {
            Some((key, slot)) => (Some(key.clone()), *slot),
            None => (None, None),
        };
        {
            let mut bounds = self.tab_bounds.borrow_mut();
            bounds.resize(n, Bounds::default());
        }
        div()
            .flex()
            .flex_none()
            .h(px(crate::session_panes::header(cx)))
            .items_center()
            .gap(px(NEW_TAB_GAP))
            .px(px(6.0))
            .child(
                // « + » suit le dernier onglet ; la bande rétrécit et défile quand elle déborde,
                // « + » reste en vue (`strip_width`).
                strip_width(div(), n)
                    .when(at_top, |d| d.flex_grow(STRIP_GROW))
                    .id("agents-ctx-tabs")
                    .role(gpui_kit::Role::TabList)
                    .aria_label(tr("Context panel", "Panneau de contexte"))
                    .track_focus(&self.focus)
                    .flex()
                    .items_center()
                    .gap(px(TAB_GAP))
                    .overflow_x_scroll()
                    .track_scroll(&self.strip)
                    .key_context(CONTEXT_TABS_KEY_CONTEXT)
                    // Ctrl+Maj+←/→ : l'onglet affiché d'un cran (pas de boucle).
                    .on_action(move |_: &MoveContextTabLeft, _, cx| {
                        let key = tab_key(active_tab(&move_set));
                        ContextPanel::change(&move_owner, |s| step_tab(s, &key, -1), cx);
                    })
                    .on_action(move |_: &MoveContextTabRight, _, cx| {
                        let key = tab_key(active_tab(&move_set_r));
                        ContextPanel::change(&move_owner_r, |s| step_tab(s, &key, 1), cx);
                    })
                    .on_key_down(cx.listener(move |this, e: &KeyDownEvent, window, cx| {
                        let Some(action) = tab_key_action(&e.keystroke.key, &e.keystroke.modifiers, active, n) else { return };
                        cx.stop_propagation();
                        match action {
                            TabKey::Select(i) => {
                                let owner = keys_owner.clone();
                                ReviewTabs::global(cx).update(cx, |t, cx| {
                                    t.select(&owner, i as i64, cx);
                                });
                            }
                            TabKey::Close => {
                                let key = tab_key(active_tab(&keys_set));
                                ContextPanel::close(&keys_owner, &key, cx);
                            }
                            TabKey::Menu => {
                                // Sous l'onglet affiché, comme au clic droit.
                                let Some(b) = this.tab_bounds.borrow().get(active).copied() else { return };
                                let key = tab_key(active_tab(&keys_set));
                                this.open_menu(keys_owner.clone(), key, point(b.origin.x, b.origin.y + b.size.height), window, cx);
                            }
                        }
                    }))
                    .on_drag_move::<TabDrag>(cx.listener(|this, e: &DragMoveEvent<TabDrag>, _, cx| this.on_tab_drag_move(e, cx)))
                    .on_drop::<TabDrag>(cx.listener(|this, drag: &TabDrag, _, cx| this.on_tab_drop(drag, cx)))
                    .children(set.open.iter().enumerate().map(|(i, tab)| {
                        let selected = i == active;
                        let label = tab_label(tab, &set.open);
                        let title: SharedString = tab_title(&label, i).into();
                        let key = tab_key(tab);
                        let (select_owner, close_owner, mid_owner, menu_owner) =
                            (owner_s.clone(), owner_s.clone(), owner_s.clone(), owner_s.clone());
                        let (select_key, mid_key, menu_key) = (key.clone(), key.clone(), key.clone());
                        let focus = self.focus.clone();
                        let group: SharedString = format!("agents-ctx-tab-{key}").into();
                        let bounds = self.tab_bounds.clone();
                        let drag = TabDrag { owner: owner_s.clone(), key: key.clone(), label: label.clone().into() };
                        // Le repère d'insertion : avant cet onglet, ou après le dernier.
                        let marker = |left: bool| {
                            div()
                                .absolute()
                                .top(px(4.0))
                                .bottom(px(4.0))
                                .w(px(2.0))
                                .rounded_full()
                                .bg(t.accent)
                                .when(left, |d| d.left(if i == 0 { px(0.0) } else { px(-2.0) }))
                                .when(!left, |d| d.right(px(0.0)))
                        };
                        tab_width(div())
                            .id(SharedString::from(format!("agents-ctx-tab-{key}")))
                            .group(group.clone())
                            .relative()
                            .when(lifted.as_deref() == Some(key.as_str()), |d| d.opacity(0.5))
                            .when(slot == Some(i), |d| d.child(marker(true)))
                            .when(slot == Some(n) && i + 1 == n, |d| d.child(marker(false)))
                            .child(
                                canvas(move |b, _, _| {
                                    if let Some(slot) = bounds.borrow_mut().get_mut(i) {
                                        *slot = b;
                                    }
                                }, |_, _, _, _| {})
                                .absolute()
                                .size_full(),
                            )
                            // Clic du milieu : ferme, sans prendre le focus.
                            .on_mouse_down(MouseButton::Middle, |_, window, _| window.prevent_default())
                            .on_mouse_up(MouseButton::Middle, move |_, _, cx| {
                                cx.stop_propagation();
                                ContextPanel::close(&mid_owner, &mid_key, cx);
                            })
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                                    cx.stop_propagation();
                                    this.open_menu(menu_owner.clone(), menu_key.clone(), e.position, window, cx);
                                }),
                            )
                            .when(n > 1, |d| {
                                d.on_drag(drag, |drag, _, _, cx| cx.new(|_| TabGhost { label: drag.label.clone() }))
                            })
                            .flex()
                            .control(Control::LG, (TAB_HEIGHT, 6.0), cx)
                            .items_center()
                            .text_role(typography::TAB, cx)
                            .when(selected, |d| d.bg(t.chrome_hover).text_color(t.fg))
                            .when(!selected, |d| d.text_color(t.fg_muted).hover(move |s| s.bg(t.chrome_hover).text_color(t.fg)))
                            .child(
                                div()
                                    .id(SharedString::from(format!("agents-ctx-tab-btn-{key}")))
                                    .role(gpui_kit::Role::Tab)
                                    .aria_label(label.clone())
                                    .aria_selected(selected)
                                    .flex()
                                    .min_w_0()
                                    .flex_1()
                                    .h_full()
                                    .items_center()
                                    .gap(px(4.0))
                                    .pl(px(8.0))
                                    .pr(px(2.0))
                                    .cursor_pointer()
                                    // Menu ouvert : pas d'info-bulle par-dessus sa première entrée.
                                    .when(!menu_open, |d| d.tooltip(move |w, cx| inser_ui::primitives::tooltip(title.clone(), w, cx)))
                                    .on_click(move |_, window, cx| {
                                        window.focus(&focus, cx);
                                        // Par sa clé : après un glisser, l'onglet n'est plus à ce rang.
                                        let tabs = ReviewTabs::global(cx);
                                        let Some(at) =
                                            tabs.read(cx).tabs(&select_owner).open.iter().position(|t| tab_key(t) == select_key)
                                        else {
                                            return;
                                        };
                                        tabs.update(cx, |t, cx| {
                                            t.select(&select_owner, at as i64, cx);
                                        });
                                    })
                                    .child(div().flex_none().child(Icon::new(tab_icon(tab)).with_size(px(13.0))))
                                    .child(div().min_w_0().truncate().child(label.clone())),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("agents-ctx-tab-close-{key}")))
                                    .role(gpui_kit::Role::Button)
                                    // L'info-bulle (« Fermer ») est la même pour tous : le nom dit quel onglet.
                                    .aria_label(tr_format!("Close tab {label}", "Fermer l'onglet {label}"))
                                    .mr(px(2.0))
                                    .flex()
                                    .flex_none()
                                    .size(px(18.0))
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(4.0))
                                    .text_color(t.fg_faint)
                                    .cursor_pointer()
                                    .when(!selected, |d| d.invisible().group_hover(group.clone(), |s| s.visible()))
                                    .hover(move |s| s.bg(t.fills().field).text_color(t.fg))
                                    .when(!menu_open, |d| d.tooltip(|w, cx| inser_ui::primitives::tooltip(close_title(), w, cx)))
                                    .on_click(move |_, _, cx| {
                                        cx.stop_propagation();
                                        ContextPanel::close(&close_owner, &key, cx);
                                    })
                                    .child(Icon::new(Lucide::X).with_size(px(11.0))),
                            )
                    })),
            )
            // Sans session aussi : la page « Nouvel onglet » du jeu `NO_SESSION`.
            .child(
                div()
                    .id("agents-ctx-new-tab")
                    .role(gpui_kit::Role::Button)
                    .aria_label(tr("New tab", "Nouvel onglet"))
                    .flex()
                    .flex_none()
                    .size(px(NEW_TAB_SIZE))
                    .items_center()
                    .justify_center()
                    .rounded(px(6.0))
                    .text_color(t.fg_muted)
                    .tooltip(|w, cx| inser_ui::primitives::tooltip(new_tab_title(), w, cx))
                    .cursor_pointer()
                    .hover(move |s| s.bg(t.chrome_hover).text_color(t.fg))
                    .on_click(move |_, _, cx| {
                        let owner = owner_s.clone();
                        ReviewTabs::global(cx).update(cx, |t, cx| t.new_tab(&owner, cx));
                    })
                    .child(Icon::new(Lucide::Plus).with_size(px(14.0))),
            )
            .when(at_top, |d| d.child(window_handle()))
    }
}

impl Render for ContextPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let task = self.task(cx);
        let owner = task.as_deref().unwrap_or(NO_SESSION);
        let mut set = self.tabs.read(cx).tabs(owner);
        if self.store.read(cx).is_bash()
            && let Some(next) = set.available(cx)
        {
            Self::change(owner, |_| next, cx);
            set = self.tabs.read(cx).tabs(owner);
        }
        self.prune(cx);
        let tab = active_tab(&set).clone();
        // Un onglet Changements nouvellement montré relit les changements de sa session.
        let shown = task.clone().map(|id| (id, tab_key(&tab)));
        if self._focus_in.is_none() {
            let last = self.last_focus.clone();
            self._focus_in = Some(cx.on_focus_in(&self.body_focus, window, move |this, window, cx| {
                if let (Some(key), Some(focused)) = (this.shown.clone(), window.focused(cx)) {
                    last.borrow_mut().insert(key, focused);
                }
            }));
        }
        // U53-E03 : un terminal de nouveau montré relit le panneau d'actions resté muet faute de
        // journal (sa première vue le fait à sa création). U53-E04 : y compris au retour de la
        // colonne, même onglet.
        let column_back = std::mem::take(&mut self.column_back);
        if (shown != self.shown || column_back)
            && let Some(key) = shown.as_ref().filter(|_| matches!(tab, ReviewTab::Terminal { .. }))
            && let Some(view) = self.views.get(key).and_then(|v| v.clone().downcast::<TaskTerminal>().ok())
        {
            cx.defer(move |cx| view.update(cx, |v, cx| v.shown(cx)));
        }
        if shown != self.shown {
            // Retour à un onglet (hors flèches de la bande, qui gardent le focus) : le focus qu'il avait.
            let saved = shown.as_ref().and_then(|k| self.last_focus.borrow().get(k).cloned());
            // Le focus était dans l'onglet quitté (qui n'est plus rendu) ou dans le corps.
            let focused = window.focused(cx);
            let in_body = self.body_focus.contains_focused(window, cx)
                || focused.as_ref().is_some_and(|f| self.last_focus.borrow().values().any(|h| h == f));
            if let Some(handle) = saved
                && !self.focus.is_focused(window)
                && in_body
            {
                window.focus(&handle, cx);
            }
            if let Some((id, _)) = shown.as_ref().filter(|_| tab == ReviewTab::Changes) {
                let id = id.clone();
                let store = self.store.clone();
                cx.defer(move |cx| store.update(cx, |s, cx| s.load_changes(&id, cx)).detach());
            }
            // US23 : seul l'aperçu montré reçoit des images.
            self.show_preview(task.clone().map(|id| (id, tab.clone())), cx);
            self.shown = shown;
        }
        // Colonne trop étroite pour tous : la bande défile, l'actif en vue.
        let revealed = Some((task.clone().unwrap_or_default(), set.active, set.open.len()));
        if revealed != self.revealed {
            self.revealed = revealed;
            self.strip.scroll_to_item(set.active);
        }
        // Sans session, aucune vue d'outil (elles lisent la session au harness) : la page
        // « Nouvel onglet », sinon l'état vide de l'outil.
        let body = match &task {
            Some(id) => self.tab_view(id, &tab, &set.open, window, cx),
            None if tab == ReviewTab::Home => self.tab_view(NO_SESSION, &tab, &set.open, window, cx),
            None => {
                let (title, text) = no_session_screen(&tab);
                empty_state(title, text, &t, cx)
            }
        };
        // Le menu d'un onglet suit sa session : elle n'est plus montrée, il se ferme.
        let owner = task.clone().unwrap_or_else(|| NO_SESSION.to_string());
        if self.menu.as_ref().is_some_and(|m| m.owner != owner) {
            self.menu = None;
        }
        // Un glisser fini hors de la bande (pas de dépôt) : plus de repère.
        if self.drag.is_some() && !cx.has_active_drag() {
            self.drag = None;
        }
        let menu = self.menu.as_ref().map(|m| menu_popup(m.menu.clone(), m.at, MenuPlacement::At));
        panel(cx)
            .id(CONTEXT_PANEL_ID)
            .size_full()
            // Ctrl+W (et Fichier › Fermer l'onglet sous macOS), focus dans le panneau : l'onglet
            // affiché, par le même chemin que la croix, au lieu de l'onglet de l'éditeur ; sans
            // session aussi (le jeu `NO_SESSION`). Focus ailleurs, l'action ne passe pas ici.
            .on_action(move |_: &inser_ui::actions::CloseTab, _, cx| {
                let key = tab_key(active_tab(&ReviewTabs::global(cx).read(cx).tabs(&owner)));
                ContextPanel::close(&owner, &key, cx);
            })
            .child(self.tab_bar(task, &set, window, cx))
            .child(div().id("agents-ctx-body").track_focus(&self.body_focus).flex().flex_col().min_h_0().flex_1().child(body))
            .children(menu)
    }
}

// ---------- l'onglet Changements ----------

/// Les changements d'une session : « Depuis » base, +/−, Recharger ; actions de revue ; arbre des
/// fichiers modifiés (40 % au plus) ; diff du fichier choisi.
pub struct ChangesTab {
    task_id: String,
    store: Entity<AgentsStore>,
    collapsed: HashSet<String>,
    selected: Option<String>,
    /// La dernière demande de la carte des changements du fil déjà suivie.
    focus_tick: u64,
    /// L'arbre au clavier : son focus et la ligne focalisée (tabulable).
    tree_focus: FocusHandle,
    tree_row: Option<String>,
    tree_scroll: ScrollHandle,
    actions: Entity<ReviewActionsView>,
    actions_expanded: bool,
    diff: Entity<CodeLines>,
    _observe: [Subscription; 2],
}

impl ChangesTab {
    pub fn new(task_id: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        let review = ReviewActions::global(cx);
        let observe = [cx.observe(&store, |_, _, cx| cx.notify()), cx.observe(&review, |_, _, cx| cx.notify())];
        let actions = cx.new(|cx| ReviewActionsView::new(task_id.clone(), window, cx));
        let diff = cx.new(|cx| CodeLines::new(Vec::new(), "Diff", window, cx));
        Self { task_id, store, collapsed: HashSet::new(), selected: None,
            focus_tick: 0,
            tree_focus: cx.focus_handle().tab_stop(true),
            tree_row: None,
            tree_scroll: ScrollHandle::new(),
            actions, actions_expanded: false, diff, _observe: observe }
    }

    fn toggle(&mut self, id: &str, cx: &mut Context<Self>) {
        if !self.collapsed.remove(id) {
            self.collapsed.insert(id.to_string());
        }
        cx.notify();
    }

    fn failure(&self, error: String, has_previous: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let store = self.store.clone();
        let id = self.task_id.clone();
        let title = if has_previous { tr("Showing the last successful refresh", "Dernière lecture réussie affichée") } else { tr("Changes unavailable", "Changements indisponibles") };
        div()
            .id("agents-changes-error")
            .role(gpui_kit::Role::Alert)
            .aria_label(format!("{title} · {error}"))
            .flex()
            .flex_col()
            .min_w_0()
            .gap(px(6.0))
            .px(px(12.0))
            .py(px(10.0))
            .when(has_previous, |d| d.border_b_1().border_color(t.divider))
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
                    gpui_kit::base::Button::new("agents-changes-retry")
                        .accessibility_label(tr("Retry", "Réessayer"))
                        .control(Control::LG, (28.0, 7.0), cx)
                        .px(px(10.0))
                        .border_1()
                        .border_color(t.hairline)
                        .cursor_pointer()
                        .hover(move |d| d.bg(t.chrome_hover).text_color(t.fg))
                        .focus_visible(move |d| d.shadow(vec![inser_ui::primitives::focus_ring_bordered(t.accent)]))
                        .on_click(move |_, _, cx| store.update(cx, |s, cx| s.load_changes(&id, cx)).detach())
                        .child(tr("Retry", "Réessayer")),
                ),
            )
            .into_any_element()
    }

    fn header(&self, data: &Changes, loading: bool, compact: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let connected = self.store.read(cx).session_connected(&self.task_id);
        let expanded = self.actions_expanded;
        let (add, del) = totals(&data.files);
        let (short, tip) = since_label(data);
        let tip: SharedString = tip.into();
        let refresh = {
            let (store, id) = (self.store.clone(), self.task_id.clone());
            move |_: &gpui_kit::ClickEvent, _: &mut Window, cx: &mut App| store.update(cx, |s, cx| s.load_changes(&id, cx)).detach()
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.0))
            .px(px(12.0))
            .py(px(9.0))
            .border_b_1()
            .border_color(t.divider)
            .text_size(typography::scaled(typography::size::XS, cx))
            .text_color(t.fg_muted)
            .child(
                div()
                    .id("agents-changes-since")
                    .flex()
                    .gap(px(4.0))
                    .tooltip(move |w, cx| inser_ui::primitives::tooltip(tip.clone(), w, cx))
                    .when(!data.base.is_empty(), |d| d.child(tr("Since", "Depuis")))
                    .child(div().font_family(inser_ui::appearance::FONT_MONO).child(short)),
            )
            .when(connected && !data.truncated, |d| d.child(
                div()
                    .flex()
                    .gap(px(4.0))
                    .tabular_nums()
                    .child(div().text_color(t.git_added).child(format!("+{add}")))
                    .child(div().text_color(t.git_deleted).child(format!("−{del}"))),
            ))
            .child(div().flex_1())
            .when(self.store.read(cx).is_bash(), |d| d.child(
                div().id("agents-changes-read-only").role(gpui_kit::Role::Label)
                    .aria_label(tr("Read-only diff", "Diff en lecture seule")).text_color(t.fg_soft).child(tr("Read only", "Lecture seule")).test_support(),
            ))
            .when(compact, |d| d.child(
                gpui_kit::base::Button::new("agents-changes-actions")
                    .accessibility_label(if expanded { tr("Hide Git actions", "Masquer les actions Git") } else { tr("Show Git actions", "Afficher les actions Git") })
                    .focus_visible(move |d| d.shadow(vec![inser_ui::primitives::focus_ring(t.accent)]))
                    .flex().flex_none().items_center().h(px(24.0)).gap(px(4.0)).px(px(6.0))
                    .rounded(px(6.0)).bg(t.chrome_hover).text_color(t.fg_soft).cursor_pointer()
                    .hover(move |d| d.text_color(t.fg))
                    .child("Actions")
                    .child(Icon::new(if expanded { Lucide::ChevronUp } else { Lucide::ChevronDown }).with_size(px(12.0)))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.actions_expanded = !this.actions_expanded;
                        cx.notify();
                    })),
            ))
            .when(connected && !loading, |d| d.child(
                div()
                    .id("agents-changes-refresh")
                    .role(gpui_kit::Role::Button)
                    .aria_label(tr("Reload", "Recharger"))
                    .flex()
                    .size(px(24.0))
                    .items_center()
                    .justify_center()
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .hover(move |s| s.bg(t.chrome_hover).text_color(t.fg))
                    .tooltip(|w, cx| inser_ui::primitives::tooltip(tr("Reload", "Recharger"), w, cx))
                    .on_click(refresh)
                    .child(Icon::new(Lucide::RefreshCw).with_size(px(12.0))),
            ))
            .when(connected && loading, |d| d.child(
                div()
                    .id("agents-changes-reloading")
                    .role(gpui_kit::Role::Status)
                    .aria_label(tr("Refreshing", "Actualisation en cours"))
                    .size(px(24.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(crate::ui::spinning("agents-changes-spin", Lucide::RefreshCw, 12.0)),
            ))
    }

    /// Une touche dans l'arbre des fichiers modifiés (comme `FilesTab::on_tree_key`).
    fn tree_key_down(&mut self, e: &KeyDownEvent, rows: &[ChangeRow], shown: Option<&str>, cx: &mut Context<Self>) {
        let m = &e.keystroke.modifiers;
        if m.control || m.alt || m.platform {
            return;
        }
        let Some(key) = TreeKey::parse(&e.keystroke.key) else { return };
        let nav = change_nav(rows);
        let Some(i) = current_row(&nav, self.tree_row.as_deref(), shown) else { return };
        cx.stop_propagation();
        match tree_key(&nav, i, key) {
            TreeMove::Focus(next) => {
                self.tree_row = Some(nav[next].id.clone());
                self.tree_scroll.scroll_to_item(next);
            }
            TreeMove::Toggle(at) => {
                self.tree_row = Some(nav[at].id.clone());
                self.toggle(&nav[at].id, cx);
            }
            TreeMove::Activate(at) => {
                self.tree_row = Some(nav[at].id.clone());
                if nav[at].has_children {
                    self.toggle(&nav[at].id, cx);
                } else {
                    self.selected = Some(nav[at].id.clone());
                }
            }
            TreeMove::Nothing => {}
        }
        cx.notify();
    }

    fn tree(&self, rows: Vec<ChangeRow>, shown: Option<&str>, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let keyed = rows.clone();
        let keyed_shown = shown.map(str::to_string);
        let tree_focused = self.tree_focus.is_focused(window);
        let current = current_row(&change_nav(&rows), self.tree_row.as_deref(), shown).map(|i| rows[i].id.clone());
        div()
            .id("agents-changes-tree")
            .role(gpui_kit::Role::Tree)
            .aria_label(tr("Changed files", "Fichiers modifiés"))
            .track_focus(&self.tree_focus)
            .track_scroll(&self.tree_scroll)
            .on_key_down(cx.listener(move |this, e: &KeyDownEvent, _, cx| {
                this.tree_key_down(e, &keyed, keyed_shown.as_deref(), cx);
            }))
            .flex_none()
            .max_h(gpui_kit::relative(0.4))
            .overflow_y_scroll()
            .p(px(6.0))
            .children(rows.into_iter().map(|row| {
                let selected = row.file.is_some() && Some(row.id.as_str()) == shown;
                let ring = tree_focused && current.as_deref() == Some(row.id.as_str());
                let id = row.id.clone();
                let is_dir = row.folder.is_some();
                let indent = 8.0 + 16.0 * row.depth as f32;
                let chevron = row.folder.map(|open| {
                    let icon = Icon::new(Lucide::ChevronRight).with_size(px(12.0));
                    let icon = if open { icon.transform(Transformation::rotate(radians(std::f32::consts::FRAC_PI_2))) } else { icon };
                    div().text_color(t.fg_faint).child(icon)
                });
                div()
                    .id(SharedString::from(format!("agents-change-{}", row.id)))
                    // Une ligne d'arbre : le chemin entier la nomme (deux fichiers peuvent porter le même nom).
                    .role(gpui_kit::Role::TreeItem)
                    .aria_label(row.id.clone())
                    .aria_level(row.depth + 1)
                    .aria_selected(selected)
                    .when_some(row.folder, |d, open| d.aria_expanded(open))
                    .flex()
                    .control(Control::LG, (28.0, 7.0), cx)
                    .items_center()
                    .gap(px(6.0))
                    .pl(px(indent))
                    .pr(px(8.0))
                    .border_1()
                    .border_color(if ring { t.accent_line } else { gpui_kit::Rgba { a: 0.0, ..t.accent_line } })
                    .text_size(typography::scaled(typography::size::CONTROL, cx))
                    .cursor_pointer()
                    .text_color(if row.folder.is_some() { t.fg_muted } else { t.fg_soft })
                    .when(selected, |d| d.bg(t.panel_active))
                    .when(!selected, |d| d.hover(move |s| s.bg(t.chrome_hover)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        window.focus(&this.tree_focus, cx);
                        this.tree_row = Some(id.clone());
                        if is_dir {
                            this.toggle(&id, cx);
                        } else {
                            this.selected = Some(id.clone());
                            cx.notify();
                        }
                    }))
                    .child(div().w(px(12.0)).flex_none().children(chevron))
                    .child(
                        div()
                            .flex_none()
                            .text_color(if row.folder.is_some() { t.fg_muted } else { t.diag_info })
                            .child(Icon::new(if row.folder.is_some() { Lucide::FolderOpen } else { Lucide::File }).with_size(px(14.0))),
                    )
                    .child(div().min_w_0().flex_1().truncate().child(row.name.clone()))
                    .when_some(row.file, |d, f| {
                        let (letter, tone) = status_letter(f.status, &t);
                        d.child(
                            div()
                                .flex()
                                .flex_none()
                                .gap(px(6.0))
                                .text_role(typography::CAPTION.tabular(), cx)
                                .child(div().text_color(t.git_added).child(format!("+{}", f.add)))
                                .child(div().text_color(t.git_deleted).child(format!("−{}", f.del)))
                                .child(div().text_color(tone).child(letter)),
                        )
                    })
            }))
    }
}

impl Render for ChangesTab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let review = ReviewActions::global(cx);
        let (slot, starting, focus, connected) = {
            let s = self.store.read(cx);
            (
                s.changes.get(&self.task_id),
                s.tasks.get(&self.task_id).is_some_and(|task| task.state == TaskState::Starting),
                s.changes_focus.clone(),
                s.session_connected(&self.task_id),
            )
        };
        if !connected && slot.and_then(ChangesSlot::data).is_none_or(|d| d.state != ChangesState::Ready || d.files.is_empty()) {
            return message(tr("Changes are unavailable offline.", "Changements indisponibles hors connexion."), t.fg_muted, cx);
        }
        // Un fichier choisi dans la carte des changements du fil.
        if let Some(f) = focus.filter(|f| f.task_id == self.task_id && f.tick != self.focus_tick) {
            self.focus_tick = f.tick;
            if let Some(path) = f.path {
                self.selected = Some(path);
            }
        }
        match changes_screen(Some(&self.task_id), slot, starting) {
            ChangesScreen::NoTask => return message(tr("No active session.", "Aucune session active."), t.fg_faint, cx),
            ChangesScreen::Loading => return message(tr("Loading changes…", "Chargement des changements…"), t.fg_faint, cx),
            ChangesScreen::Error(e) => return self.failure(e, false, cx),
            ChangesScreen::Preparing => return message(tr("Preparing changes…", "Changements en préparation…"), t.fg_faint, cx),
            ChangesScreen::FolderMissing(repo) => return self.failure(tr_format!("Folder not found · {repo}", "Dossier introuvable · {repo}"), false, cx),
            ChangesScreen::Ready => {}
        }
        let Some(slot) = slot else { return message(tr("Loading changes…", "Chargement des changements…"), t.fg_faint, cx) };
        let Some(data) = slot.data() else { return message(tr("Loading changes…", "Chargement des changements…"), t.fg_faint, cx) };
        let loading = matches!(slot, ChangesSlot::Loading { .. });
        let error = match slot {
            ChangesSlot::Error { error, .. } => Some(error.clone()),
            _ => None,
        };
        let current = connected && !loading && error.is_none() && !self.store.read(cx).is_bash();
        // Les actions occupent plusieurs lignes dans une colonne étroite. Garder la place
        // pour lire et annoter le diff, sans masquer une confirmation ni son résultat.
        let attention = review.read(cx).slots.get(&self.task_id)
            .is_some_and(|slot| slot.ask.is_some() || slot.notice.is_some() || slot.acting || slot.rereading);
        let compact = current && window.viewport_size().height < px(640.0) && !attention;
        let selected = shown_file(&data.files, self.selected.as_deref());
        let update = !self.diff.read(cx).displays_diff(&self.task_id, selected, cx);
        let data = changes_summary(data);
        if update {
            let file = selected.cloned();
            self.diff.update(cx, |d, cx| d.set_diff(&self.task_id, file.as_ref(), cx));
        }
        let file = shown_file(&data.files, self.selected.as_deref());
        let rows = change_rows(&file_tree(&data.files), &self.collapsed);
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(self.header(&data, loading, compact, cx))
            .when(!connected, |d| d.child(
                div().id("agents-changes-offline").role(gpui_kit::Role::Status)
                    .aria_label(tr("Offline · showing the last successful refresh", "Hors connexion · dernière lecture réussie"))
                    .flex_none().px(px(12.0)).py(px(6.0))
                    .text_role(typography::CAPTION, cx).text_color(t.diag_warning)
                    .child(tr("Offline · showing the last successful refresh", "Hors connexion · dernière lecture réussie")),
            ))
            .when_some(error.filter(|_| connected), |d, e| d.child(self.failure(e, true, cx)))
            .when(data.truncated, |d| {
                let warning = tr("Partial preview. The harness limited the size of the diff.", "Aperçu incomplet. Le harness a limité la taille du diff.");
                d.child(
                    div()
                        .id("agents-changes-truncated")
                        .role(gpui_kit::Role::Label)
                        .aria_label(warning)
                        .flex_none()
                        .px(px(12.0))
                        .py(px(6.0))
                        .border_b_1()
                        .border_color(t.divider)
                        .text_size(typography::scaled(typography::size::XS, cx))
                        .text_color(t.diag_warning)
                        .child(warning),
                )
            })
            .when(current && (!compact || self.actions_expanded), |d| d.child(self.actions.clone()))
            .map(|d| {
                if data.files.is_empty() {
                    let label = if data.truncated {
                        tr("No files in this preview.", "Aucun fichier dans cet aperçu.")
                    } else if data.base.is_empty() {
                        tr("No Git history to compare with.", "Pas d'historique Git à comparer.")
                    } else {
                        tr("No changes since the base revision.", "Aucun changement depuis la base.")
                    };
                    d.child(message(label, t.fg_muted, cx))
                } else {
                    d.child(self.tree(rows, file.map(|f| f.path.as_str()), window, cx))
                }
            })
            // La portée locale ou une autre branche peut contenir des changements même si
            // la session ne renvoie aucun fichier texte.
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .border_t_1()
                    .border_color(t.divider)
                    .child(self.diff.clone()),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod preview_tests;
#[cfg(test)]
mod devices_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui_kit::test]
    fn bash_diff_sans_checkpoint_ni_actions_git_et_dossier_distant(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::{WindowBounds, WindowOptions, size, test::TestWindowExt as _};
        use inser_agents::compose::storage::{LocalStore, set_local_store};
        use inser_agents::harness::{HarnessClient, mock::{MockHarness, MockOptions}, set_harness_client};
        use inser_agents::persist::{Storage, set_storage};
        use inser_agents::review::panel::SessionPanel;
        use inser_agents::store::{HarnessLink, View};
        use crate::session_panel::SessionPanelView;
        use serde_json::json;

        let payload = json!({
            "state": "ready", "repo": "/distant/.worktrees/bash-tache", "base": "", "truncated": false,
            "files": [{"path":"test.rs","status":"A","binary":false,"add":1,"del":0,
                       "lines":[{"kind":"+","a":null,"b":1,"text":"fn ajout() {}"}]}]
        });
        let data: Changes = serde_json::from_value(payload.clone()).unwrap();
        assert_eq!(since_label(&data).0, "Changes");
        let mock = MockHarness::new(MockOptions::instant());
        mock.set_override("harness_changes", Some(std::sync::Arc::new(move |_, _| {
            Box::pin(futures::future::ready(Ok(payload.clone())))
        })));
        let (diff, card) = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, Storage::memory());
            set_local_store(cx, LocalStore::memory());
            set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
            inser_agents_ui::init(cx);
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                s.link = HarnessLink::Ready;
                s.view = View::Sessions;
                s.panes = vec!["tache".into()];
                s.rpc_protocol = Some(4);
                s.bash = true;
                s.tasks.insert("tache".into(), serde_json::from_value(json!({
                    "taskId":"tache","repo":"/distant/projet","engine":"claude-bash","instance":"claude-bash","state":"idle"
                })).unwrap());
                s.changes.insert("tache".into(), ChangesSlot::Ready { data });
                s
            });
            AgentsStore::set_global(cx, store);
            ReviewTabs::global(cx).update(cx, |tabs, _| {
                tabs.sets.insert("tache".into(), TabSet { open: vec![ReviewTab::Files, ReviewTab::Changes], active: 0 });
            });
            let options = || WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(340.0), px(490.0)) })),
                ..Default::default()
            };
            let (diff, _) = gpui_kit::open_window(options(), cx, |w, cx| cx.new(|cx| ContextPanel::new(w, cx))).unwrap();
            SessionPanel::global(cx).update(cx, |p, cx| p.set_inline("tache", true, cx));
            let (card, _) = gpui_kit::open_window(options(), cx, |w, cx| cx.new(|cx| SessionPanelView::new(w, cx))).unwrap();
            (diff, card)
        });
        cx.run_until_parked();
        cx.update_window(diff, |_, w, cx| {
            w.render_frame(cx);
            w.render_frame(cx);
            assert_eq!(ReviewTabs::global(cx).read(cx).tabs("tache").open, [ReviewTab::Changes]);
            assert_eq!(w.find("agents-changes-read-only").label(), Some("Read-only diff"));
            assert!(w.try_find("agents-changes-actions").is_none());
            assert!(w.try_find("review-apply").is_none());
            assert_eq!(w.find(("diff-comment", 0usize)).label(), Some("Comment on line 1 (after) of test.rs"));
        }).unwrap();
        cx.update_window(card, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("agents-sp-bash").is_none());
            assert!(w.try_find("agents-sp-folder").is_none());
            assert_eq!(w.find("agents-sp-changes").label(), Some("1 file"));
            crate::session_panel::show_section(inser_agents::review::panel::Section::Session, cx);
            w.render_frame(cx);
            assert_eq!(w.find("agents-sp-bash").label(), Some("Orcharness Bash"));
            assert_eq!(w.find("agents-sp-folder").label(), Some("/distant/.worktrees/bash-tache"));
            for id in ["agents-sp-editor", "agents-sp-branch", "agents-sp-publish"] {
                assert!(w.try_find(id).is_none());
            }
        }).unwrap();
        assert_eq!(mock.calls_to("harness_changes").len(), 1);
        for method in ["harness_journal", "harness_flags", "harness_list_dir", "harness_account", "harness_session_folder"] {
            assert!(mock.calls_to(method).is_empty(), "{method}");
        }
    }

    #[test]
    fn les_parents_de_l_arbre_des_changements() {
        let row = |id: &str, depth, folder| ChangeRow { id: id.into(), name: id.into(), depth, folder, file: None };
        let rows = vec![row("src", 0, Some(true)), row("src/a", 1, Some(true)), row("src/a/x.rs", 2, None), row("src/b.rs", 1, None), row("c.rs", 0, None)];
        let nav = change_nav(&rows);
        let parents: Vec<Option<&str>> = nav.iter().map(|n| n.parent.as_deref()).collect();
        assert_eq!(parents, vec![None, Some("src"), Some("src/a"), Some("src"), None]);
        assert!(nav[0].has_children && nav[0].expanded && !nav[4].has_children);
        // ← sur un fichier remonte à son dossier.
        assert_eq!(tree_key(&nav, 3, TreeKey::Left), TreeMove::Focus(0));
    }
    use inser_agents::harness::{ChangesState, FileStatus};

    fn file(path: &str) -> FileChange {
        FileChange { path: path.into(), status: FileStatus::M, add: 2, del: 1, binary: false, lines: vec![] }
    }

    fn changes(state: ChangesState, files: Vec<FileChange>) -> Changes {
        Changes {
            state,
            repo: "C:/p".into(),
            base: "0123456789abcdef".into(),
            checkpoint: None,
            applied: None,
            apply_recovery: None,
            assembly_recovery: None,
            files,
            truncated: false,
        }
    }

    /// La barre d'onglets du panneau, mise en page comme dans `tab_bar` : `n` onglets, puis « + »,
    /// dans une barre qui laisse `strip` px à la bande et à « + » (marges et interstice déduits).
    struct Bande {
        n: usize,
        strip: f32,
    }

        /// En haut de la fenêtre : la zone qui la déplace finit la barre.
        at_top: bool,
    const ONGLETS: [&str; 6] = ["onglet-0", "onglet-1", "onglet-2", "onglet-3", "onglet-4", "onglet-5"];
    /// Ce que la barre prend en plus de la bande : ses marges, l'interstice et « + ».
    const AUTOUR: f32 = 2.0 * 6.0 + NEW_TAB_GAP + NEW_TAB_SIZE;

    impl Render for Bande {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().flex().child(
                div()
                    .flex()
                    .flex_none()
                    .w(px(self.strip + AUTOUR))
                    .h(px(TAB_BAR_HEIGHT))
                    .items_center()
                    .gap(px(NEW_TAB_GAP))
                    .px(px(6.0))
                    .debug_selector(|| "barre".to_string())
                    .child(
                        strip_width(div(), self.n)
                            .id("bande")
                            .flex()
                            .when(self.at_top, |d| d.flex_grow(STRIP_GROW))
                            .items_center()
                            .gap(px(TAB_GAP))
                            .overflow_x_scroll()
                            .children(ONGLETS[..self.n].iter().map(|sel| {
                                tab_width(div()).h(px(TAB_HEIGHT)).debug_selector(|| sel.to_string()).child("Changes")
                            })),
                    )
                    .child(div().flex_none().size(px(NEW_TAB_SIZE)).debug_selector(|| "plus".to_string()))
                    .when(self.at_top, |d| d.child(window_handle().debug_selector(|| "prise".to_string()))),
            )
        }
    }

    /// La largeur de chaque onglet, et l'abscisse de « + » depuis le bord de la barre.
    fn widths(n: usize, strip: f32, cx: &mut gpui_kit::TestAppContext) -> (Vec<f32>, f32) {
        let (_, vcx) = cx.add_window_view(|_, _| Bande { n, strip, at_top: false });
        vcx.run_until_parked();
        let tabs = ONGLETS[..n].iter().map(|sel| f32::from(vcx.debug_bounds(sel).expect("onglet rendu").size.width)).collect();
        let bar = vcx.debug_bounds("barre").expect("barre rendue");
        let plus = vcx.debug_bounds("plus").expect("« + » rendu");
        // « + » reste dans la barre, quoi qu'il arrive.
        assert!(plus.origin.x + plus.size.width <= bar.origin.x + bar.size.width - px(6.0), "« + » hors de la barre");
        (tabs, f32::from(plus.origin.x - bar.origin.x))
    }

    // onglets entre 90 et 240 px, à parts égales, puis défilement ; « + » juste après le dernier
    // onglet, toujours en vue
    #[gpui_kit::test]
    fn largeur_des_onglets(cx: &mut gpui_kit::TestAppContext) {
        // Peu d'onglets : chacun au plus 240 px, même dans une large barre ; « + » les suit
        // (2 × 240 + 2), pas au bout de la barre.
        assert_eq!(widths(2, 800.0, cx), (vec![240.0, 240.0], 6.0 + 482.0 + NEW_TAB_GAP));
        // La place répartie à parts égales (interstices de 2 px déduits).
        assert_eq!(widths(4, 606.0, cx), (vec![150.0; 4], 6.0 + 606.0 + NEW_TAB_GAP));
        // Jamais sous 90 px : au-delà, la bande défile (6 × 90 + 5 × 2 > 400) et « + » reste au
        // bout de la place.
        assert_eq!(widths(6, 400.0, cx), (vec![90.0; 6], 6.0 + 400.0 + NEW_TAB_GAP));
    }

    // tout fermer à la main (dernier onglet, « Fermer tous les onglets ») ferme le panneau, avec ou
    // sans session ; fermer les autres, à droite, ou déplacer, non
    // DEV-INS-142 : en haut de la fenêtre, tout ce qui suit « + » la déplace et l'agrandit, sans
    // prendre la place des onglets
    #[gpui_kit::test]
    fn la_place_apres_plus_tient_la_fenetre(cx: &mut gpui_kit::TestAppContext) {
        let mut parts = |n, strip| {
            let (_, vcx) = cx.add_window_view(|_, _| Bande { n, strip, at_top: true });
            vcx.run_until_parked();
            let mut of = |sel| vcx.debug_bounds(sel).expect("rendu");
            let (bar, tab, plus, handle) = (of("barre"), of("onglet-0"), of("plus"), of("prise"));
            // Du « + » à la marge droite, sur toute la hauteur.
            assert_eq!(handle.origin.x, plus.origin.x + plus.size.width + px(NEW_TAB_GAP));
            assert!((handle.right() - (bar.right() - px(6.0))).abs() < px(0.5), "{handle:?} dans {bar:?}");
            assert_eq!(handle.size.height, bar.size.height);
            (f32::from(tab.size.width), f32::from(handle.size.width))
        };
        // Un onglet dans une colonne de 540 px : il garde ses 240 px, le reste tient la fenêtre.
        let (tab, handle) = parts(1, 540.0 - AUTOUR);
        assert_eq!(tab, 240.0);
        assert!(handle > 200.0, "{handle}");
        // Barre pleine : la bande ne cède que la prise.
        let (tab, handle) = parts(4, 606.0);
        assert!(tab > 145.0 && (DRAG_MIN_WIDTH..14.0).contains(&handle), "{tab} {handle}");
    }

    #[gpui_kit::test]
    fn tout_fermer_ferme_le_panneau(cx: &mut gpui_kit::TestAppContext) {
        cx.update(|cx| {
            inser_agents::persist::set_storage(cx, inser_agents::persist::Storage::memory());
            let store = cx.new(|_| AgentsStore::empty());
            AgentsStore::set_global(cx, store.clone());
            let open = |cx: &mut App| store.update(cx, |s, cx| s.set_context_open(true, cx));
            let keys = |owner: &str, cx: &mut App| -> Vec<String> {
                ReviewTabs::global(cx).read(cx).tabs(owner).open.iter().map(tab_key).collect()
            };
            // Sans session : la page seule, fermée (croix, Suppr, Ctrl+W, clic du milieu, menu).
            open(cx);
            ContextPanel::change(NO_SESSION, |s| TabOp::Close.apply(s, "home"), cx);
            assert!(!store.read(cx).context_open);
            assert_eq!(keys(NO_SESSION, cx), ["home"]);
            // Une session : fermer les autres, à droite, déplacer, puis un onglet parmi deux.
            open(cx);
            ReviewTabs::global(cx).update(cx, |t, cx| {
                t.show("desk-a", ReviewTab::Files, cx);
                t.show("desk-a", ReviewTab::Side, cx);
            });
            ContextPanel::change("desk-a", |s| TabOp::MoveLeft.apply(s, "side"), cx);
            ContextPanel::change("desk-a", |s| TabOp::CloseRight.apply(s, "side"), cx);
            assert_eq!(keys("desk-a", cx), ["changes", "side"]);
            ContextPanel::change("desk-a", |s| TabOp::CloseOthers.apply(s, "side"), cx);
            assert_eq!(keys("desk-a", cx), ["side"]);
            assert!(store.read(cx).context_open);
            // Le dernier : le panneau se ferme, la page « Nouvel onglet » reste pour la réouverture.
            ContextPanel::close("desk-a", "side", cx);
            assert!(!store.read(cx).context_open);
            assert_eq!(keys("desk-a", cx), ["home"]);
            // « Fermer tous les onglets » : de même.
            open(cx);
            ReviewTabs::global(cx).update(cx, |t, cx| t.show("desk-a", ReviewTab::Files, cx));
            ContextPanel::change("desk-a", |s| TabOp::CloseAll.apply(s, "files"), cx);
            assert!(!store.read(cx).context_open);
            assert_eq!(keys("desk-a", cx), ["home"]);
        });
    }

    /// DEV-INS-114 : le corps du terminal montré porte le nom de son onglet (rang dans la
    /// session, pas l'identifiant global) et le suit quand un autre terminal se ferme. Harness
    /// simulé, sans cœur : aucun shell n'est lancé.
    #[gpui_kit::test]
    fn le_terminal_montre_porte_le_rang_de_son_onglet(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
        use gpui_kit::{Role, WindowBounds, WindowOptions, size};
        use inser_agents::compose::storage::{LocalStore, set_local_store};
        use inser_agents::harness::{HarnessClient, mock::{MockHarness, MockOptions}, set_harness_client};
        use inser_agents::persist::{Storage, set_storage};
        use inser_agents::store::{HarnessLink, View};
        use inser_core::i18n::{Language, with_language};
        use serde_json::json;

        let (window, ids) = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, Storage::memory());
            set_local_store(cx, LocalStore::memory());
            set_harness_client(cx, Some(HarnessClient::new(MockHarness::new(MockOptions::instant()))));
            inser_agents_ui::init(cx);
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                s.link = HarnessLink::Ready;
                s.view = View::Sessions;
                s.panes = vec!["desk-a".into()];
                for id in ["desk-a", "desk-b"] {
                    s.tasks.insert(id.into(), serde_json::from_value(json!({"taskId": id, "repo": "/Users/dev/proj", "engine": "codex", "state": "idle"})).unwrap());
                }
                s
            });
            AgentsStore::set_global(cx, store);
            // Un terminal d'une autre session d'abord : les identifiants globaux ne sont pas les rangs.
            let ids = ReviewTabs::global(cx).update(cx, |t, cx| {
                t.open_terminal("desk-b", cx);
                [t.open_terminal("desk-a", cx), t.open_terminal("desk-a", cx)]
            });
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(480.0), px(600.0)) })),
                ..Default::default()
            };
            let window = gpui_kit::open_window(options, cx, |w, cx| cx.new(|cx| ContextPanel::for_session("desk-a".into(), w, cx))).unwrap().0;
            (window, ids)
        });
        assert!(ids.iter().all(|&id| id > 1), "identifiants globaux distincts des rangs : {ids:?}");
        cx.run_until_parked();
        let shown = |cx: &mut gpui_kit::TestAppContext, label: &str| {
            cx.update_window(window, |_, w, cx| {
                w.render_frame(cx);
                w.render_frame(cx);
                w.try_find_by_label(label).map(|e| e.role())
            })
            .unwrap()
        };
        // Le second terminal de la session est montré.
        assert_eq!(shown(cx, "Terminal 2 input"), Some(Some(Role::TextInput)));
        assert_eq!(shown(cx, &format!("Terminal {} input", ids[1])), None);
        with_language(Language::French, || assert_eq!(shown(cx, "Saisie du terminal 2"), Some(Some(Role::TextInput))));
        // Le premier, puis il se ferme : le second redevient « Terminal ».
        let index = cx.update(|cx| ReviewTabs::global(cx).read(cx).tabs("desk-a").open.iter().position(|t| *t == ReviewTab::Terminal { id: ids[0] }).unwrap());
        cx.update(|cx| ReviewTabs::global(cx).update(cx, |t, cx| assert!(t.select("desk-a", index as i64, cx))));
        assert_eq!(shown(cx, "Terminal 1 input"), Some(Some(Role::TextInput)));
        cx.update(|cx| ContextPanel::close("desk-a", &format!("terminal-{}", ids[0]), cx));
        cx.run_until_parked();
        assert_eq!(cx.update(|cx| tab_key(active_tab(&ReviewTabs::global(cx).read(cx).tabs("desk-a")))), format!("terminal-{}", ids[1]));
        assert_eq!(shown(cx, "Terminal input"), Some(Some(Role::TextInput)));
        with_language(Language::French, || assert_eq!(shown(cx, "Saisie du terminal"), Some(Some(Role::TextInput))));
    }

    /// U53-E03 · Le panneau des actions d'une session resté muet faute de journal (création signalée,
    /// journal toujours vide après l'attente) relit le journal quand son onglet Terminal est de
    /// nouveau montré ; un panneau dans un autre état ne relit rien. Harness simulé, sans cœur,
    /// hôte d'actions indisponible : aucun processus.
    #[gpui_kit::test]
    fn le_terminal_remontre_relit_un_panneau_d_actions_muet(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        use gpui_kit::{WindowBounds, WindowOptions, size};
        use inser_agents::compose::storage::{LocalStore, set_local_store};
        use inser_agents::harness::{HarnessClient, mock::{MockHarness, MockOptions}, set_harness_client};
        use inser_agents::persist::{Storage, set_storage};
        use inser_agents::review::terminals::project_actions::{PanelState, ProjectActions, UnavailableHost};
        use inser_agents::store::{HarnessLink, View};
        use serde_json::json;

        let mock = MockHarness::new(MockOptions::instant());
        let (window, actions) = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, Storage::memory());
            set_local_store(cx, LocalStore::memory());
            set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
            inser_agents_ui::init(cx);
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                s.link = HarnessLink::Ready;
                s.view = View::Sessions;
                s.panes = vec!["desk-a".into()];
                s.tasks.insert("desk-a".into(), serde_json::from_value(json!({"taskId": "desk-a", "repo": "/Users/dev/proj", "engine": "codex", "state": "idle"})).unwrap());
                s
            });
            AgentsStore::set_global(cx, store);
            let actions = cx.new(|_| ProjectActions::new(std::rc::Rc::new(UnavailableHost)));
            actions.update(cx, |a, _| a.panels.insert("desk-a".into(), PanelState::Silent));
            ProjectActions::set_global(cx, actions.clone());
            ReviewTabs::global(cx).update(cx, |t, cx| {
                t.show("desk-a", ReviewTab::Files, cx);
                t.open_terminal("desk-a", cx);
            });
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(480.0), px(600.0)) })),
                ..Default::default()
            };
            let window = gpui_kit::open_window(options, cx, |w, cx| cx.new(|cx| ContextPanel::for_session("desk-a".into(), w, cx))).unwrap().0;
            (window, actions)
        });
        let reads = || mock.calls_to("harness_journal").iter().filter(|p| p["kind"] == "task.created" && p["taskId"] == "desk-a").count();
        let show = |cx: &mut gpui_kit::TestAppContext, key: &str| {
            let index = cx.update(|cx| ReviewTabs::global(cx).read(cx).tabs("desk-a").open.iter().position(|t| tab_key(t) == key).unwrap());
            cx.update(|cx| ReviewTabs::global(cx).update(cx, |t, cx| assert!(t.select("desk-a", index as i64, cx))));
            cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
            cx.run_until_parked();
            cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
            cx.run_until_parked();
        };
        let terminal = cx.update(|cx| ReviewTabs::global(cx).read(cx).tabs("desk-a").open.iter().map(tab_key).find(|k| k.starts_with("terminal-")).unwrap());
        show(cx, &terminal);
        let first = reads();
        assert_eq!(actions.read_with(cx, |a, _| a.panels.get("desk-a").cloned()), Some(PanelState::Silent), "toujours muet");
        show(cx, "files");
        assert_eq!(reads(), first, "onglet caché : aucune lecture");
        show(cx, &terminal);
        assert_eq!(reads(), first + 1, "onglet remontré : le journal est relu");
        assert_eq!(actions.read_with(cx, |a, _| a.panels.get("desk-a").cloned()), Some(PanelState::Silent));
        // Un autre état ne relit rien.
        actions.update(cx, |a, _| a.panels.insert("desk-a".into(), PanelState::Error("hors sujet".into())));
        show(cx, "files");
        show(cx, &terminal);
        assert_eq!(reads(), first + 1, "seul un panneau muet relit");
    }

    #[test]
    fn libelles_des_onglets() {
        let open = vec![ReviewTab::Changes, ReviewTab::Terminal { id: 3 }, ReviewTab::Terminal { id: 7 }];
        assert_eq!(tab_label(&open[0], &open), "Changes");
        assert_eq!(tab_label(&open[2], &open), "Terminal 2");
        let one = vec![ReviewTab::Terminal { id: 3 }];
        assert_eq!(tab_label(&one[0], &one), "Terminal");
        assert_eq!(tab_label(&ReviewTab::Home, &[]), "New tab");
        assert_eq!(tab_title("Files", 0), format!("Files ({})", inser_ui::keys::label("Ctrl+1")));
        assert_eq!(tab_title("Files", 9), "Files");
        assert_eq!(tab_icon(&ReviewTab::Side), Lucide::MessagesSquare);
    }

    #[test]
    fn les_menus_et_les_onglets_gardent_les_memes_cles() {
        use inser_core::i18n::{Language, with_language};
        assert_eq!(tab_label(&ReviewTab::Side, &[]), "Side chat");
        assert_eq!(TabOp::CloseOthers.label(), "Close other tabs");
        with_language(Language::French, || {
            assert_eq!(tab_label(&ReviewTab::Side, &[]), "Chat latéral");
            assert_eq!(TabOp::CloseOthers.label(), "Fermer les autres onglets");
            assert_eq!(no_session_screen(&ReviewTab::Changes).0, "Les modifications s'affichent ici");
        });
    }

    #[test]
    fn etats_vides_sans_session() {
        let tools = [
            ReviewTab::Changes,
            ReviewTab::Files,
            ReviewTab::Side,
            ReviewTab::Terminal { id: 1 },
            ReviewTab::Agents { agent: None, turn: None },
            ReviewTab::Mission { call: None, turn: None },
        ];
        for tab in tools {
            let (title, text) = no_session_screen(&tab);
            assert!(!title.is_empty() && text.starts_with("Start a session"), "{tab:?}");
        }
        assert_eq!(no_session_screen(&ReviewTab::Changes).0, "Changes will appear here");
    }

    #[test]
    fn clavier_de_la_bande() {
        let none = Modifiers::default();
        assert_eq!(tab_key_action("right", &none, 2, 3), Some(TabKey::Select(0)));
        assert_eq!(tab_key_action("left", &none, 0, 3), Some(TabKey::Select(2)));
        assert_eq!(tab_key_action("home", &none, 2, 3), Some(TabKey::Select(0)));
        assert_eq!(tab_key_action("end", &none, 0, 3), Some(TabKey::Select(2)));
        assert_eq!(tab_key_action("delete", &none, 1, 3), Some(TabKey::Close));
        assert_eq!(tab_key_action("backspace", &none, 1, 3), Some(TabKey::Close));
        assert_eq!(tab_key_action("a", &none, 1, 3), None);
        assert_eq!(tab_key_action("right", &none, 0, 0), None);
        // Ctrl+Maj+→ (déplacer) n'est pas une sélection ; Cmd+Suppr ne ferme pas.
        let move_keys = Modifiers { control: true, shift: true, ..Default::default() };
        assert_eq!(tab_key_action("right", &move_keys, 0, 3), None);
        assert_eq!(tab_key_action("delete", &Modifiers { platform: true, ..Default::default() }, 0, 3), None);
        let shift = Modifiers { shift: true, ..Default::default() };
        assert_eq!(tab_key_action("f10", &shift, 1, 3), Some(TabKey::Menu));
        assert_eq!(tab_key_action("menu", &none, 1, 3), Some(TabKey::Menu));
        assert_eq!(tab_key_action("f10", &none, 1, 3), None);
    }

    #[test]
    fn infobulles_avec_raccourcis() {
        assert_eq!(close_title(), format!("Close ({}, Delete)", inser_ui::keys::label("Ctrl+W")));
        assert_eq!(new_tab_title(), format!("New tab ({})", inser_ui::keys::label("Ctrl+T")));
    }

    #[test]
    fn menu_d_un_onglet() {
        let set = TabSet {
            open: vec![ReviewTab::Changes, ReviewTab::Terminal { id: 1 }, ReviewTab::Terminal { id: 2 }],
            active: 1,
        };
        let labels: Vec<Option<&str>> = TAB_MENU.iter().map(|e| e.map(TabOp::label)).collect();
        assert_eq!(
            labels,
            [
                Some("Close tab"),
                Some("Close other tabs"),
                Some("Close tabs to the right"),
                Some("Close all tabs"),
                None,
                Some("Move left"),
                Some("Move right"),
            ]
        );
        let enabled = |key: &str| -> Vec<bool> { TAB_MENU.iter().flatten().map(|op| op.enabled(&set, key)).collect() };
        // Premier onglet : pas de gauche ; dernier : rien à droite, pas de droite.
        assert_eq!(enabled("changes"), [true, true, true, true, false, true]);
        assert_eq!(enabled("terminal-2"), [true, true, false, true, true, false]);
        // Un seul onglet, même la page seule : seules la fermeture et « tous » ont un effet (le
        // panneau se ferme).
        let only = [true, false, false, true, false, false];
        let one = TabSet { open: vec![ReviewTab::Files], active: 0 };
        assert_eq!(TAB_MENU.iter().flatten().map(|op| op.enabled(&one, "files")).collect::<Vec<_>>(), only);
        let home = TabSet { open: vec![ReviewTab::Home], active: 0 };
        assert_eq!(TAB_MENU.iter().flatten().map(|op| op.enabled(&home, "home")).collect::<Vec<_>>(), only);
        // Tout fermer : le jeu vide, que `ContextPanel::change` traduit en panneau fermé ; fermer
        // les autres ou à droite ne vide jamais le jeu.
        assert_eq!(TabOp::Close.apply(&one, "files"), all_closed());
        assert_eq!(TabOp::CloseAll.apply(&set, "changes"), all_closed());
        assert!(TAB_MENU.iter().flatten().filter(|op| matches!(op, TabOp::CloseOthers | TabOp::CloseRight)).all(|op| {
            set.open.iter().all(|t| !op.apply(&set, &tab_key(t)).open.is_empty())
        }));
        // Les fermetures en lot gardent un jeu cohérent.
        assert_eq!(TabOp::CloseOthers.apply(&set, "terminal-2").open, [ReviewTab::Terminal { id: 2 }]);
        assert_eq!(TabOp::CloseRight.apply(&set, "changes"), TabSet { open: vec![ReviewTab::Changes], active: 0 });
        assert_eq!(TabOp::MoveLeft.apply(&set, "terminal-1").active, 0);
        // Un onglet parti entre l'ouverture du menu et le choix : rien.
        assert_eq!(TabOp::Close.apply(&set, "terminal-9"), set);
    }

    #[test]
    fn point_d_insertion_d_un_glisser() {
        let mids = [40.0, 120.0, 200.0];
        assert_eq!(drop_slot(&mids, 10.0), 0);
        assert_eq!(drop_slot(&mids, 80.0), 1);
        assert_eq!(drop_slot(&mids, 500.0), 3);
        assert_eq!(drop_slot(&[], 10.0), 0);
        // Posé sur sa place, de part ou d'autre : rien ne bouge.
        assert_eq!(drop_target(1, 1), None);
        assert_eq!(drop_target(1, 2), None);
        assert_eq!(drop_target(1, 0), Some(0));
        assert_eq!(drop_target(0, 3), Some(2));
        assert_eq!(drop_target(2, 0), Some(0));
    }

    #[test]
    fn ecrans_des_changements() {
        assert_eq!(changes_screen(None, None, false), ChangesScreen::NoTask);
        assert_eq!(changes_screen(Some("t"), None, false), ChangesScreen::Loading);
        let err = ChangesSlot::Error { error: "refus".into(), data: None };
        assert_eq!(changes_screen(Some("t"), Some(&err), false), ChangesScreen::Error("refus".into()));
        let starting = ChangesSlot::Ready { data: changes(ChangesState::Ready, vec![]) };
        assert_eq!(changes_screen(Some("t"), Some(&starting), true), ChangesScreen::Preparing);
        let missing = ChangesSlot::Ready { data: changes(ChangesState::FolderMissing, vec![]) };
        assert_eq!(changes_screen(Some("t"), Some(&missing), false), ChangesScreen::FolderMissing("C:/p".into()));
        assert_eq!(changes_screen(Some("t"), Some(&missing), true), ChangesScreen::FolderMissing("C:/p".into()));
        let stale = ChangesSlot::Error { error: "refus".into(), data: Some(changes(ChangesState::Ready, vec![])) };
        assert_eq!(changes_screen(Some("t"), Some(&stale), true), ChangesScreen::Error("refus".into()));
        let retry = ChangesSlot::Loading { data: Some(changes(ChangesState::FolderMissing, vec![])) };
        assert_eq!(changes_screen(Some("t"), Some(&retry), false), ChangesScreen::Loading);
        let mut partial = changes(ChangesState::Ready, vec![]);
        partial.truncated = true;
        assert_eq!(changes_screen(Some("t"), Some(&ChangesSlot::Ready { data: partial }), true), ChangesScreen::Ready);
        let ready = ChangesSlot::Loading { data: Some(changes(ChangesState::Ready, vec![file("a.rs")])) };
        assert_eq!(changes_screen(Some("t"), Some(&ready), true), ChangesScreen::Ready);
    }

    #[test]
    fn arbre_et_fichier_montre() {
        let files = vec![file("src/a.rs"), file("src/b.rs"), file("README.md")];
        let tree = file_tree(&files);
        let all = change_rows(&tree, &HashSet::new());
        assert_eq!(all.iter().map(|r| (r.id.as_str(), r.depth)).collect::<Vec<_>>().len(), 4);
        assert_eq!(all.iter().find(|r| r.id == "src").and_then(|r| r.folder), Some(true));
        let folded = change_rows(&tree, &HashSet::from(["src".to_string()]));
        assert!(folded.iter().all(|r| !r.id.starts_with("src/")));
        assert_eq!(shown_file(&files, Some("src/b.rs")).map(|f| f.path.as_str()), Some("src/b.rs"));
        assert_eq!(shown_file(&files, Some("parti.rs")).map(|f| f.path.as_str()), Some("src/a.rs"));
        assert_eq!(shown_file(&[], None), None);
        let (short, tip) = since_label(&changes(ChangesState::Ready, vec![]));
        assert_eq!(short, "0123456");
        assert_eq!(tip, "base 0123456789abcdef");
    }
}
