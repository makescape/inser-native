//! La liste des sessions de la barre latérale (logique de `SessionList.tsx`, `SessionMenu.tsx`
//! et `DeleteDialog.tsx`, lot 2, AC-2.1 à AC-2.4) : ordre de la liste, sélection multiple (Ctrl,
//! Maj, clavier), menus d'une session et d'une sélection, et le texte de la suppression. Sans vue :
//! la vue garde un [`Selection`], construit ses menus avec [`session_menu`] / [`selection_menu`] et
//! lance l'[`MenuAction`] choisie sur le store.

use inser_core::i18n::tr;
use inser_core::tr_format;

use crate::catalog::{Catalog, pinned_first};
use crate::derive::{DisplayState, by_activity};
use crate::harness::{Entry, Placement, TaskState, TaskView};
use crate::search::{ProjectGroup, project_key, session_texts, shown_sessions};
use crate::thread::mission::nest_workers;

/// Id de la liste : le champ de recherche y envoie le focus (↓).
pub const SESSION_LIST_ID: &str = "agents-session-list";

/// Les sessions de la liste : les épinglées en tête, chaque groupe le plus récemment actif
/// d'abord, sans les cachées (`listed` : `listed_tasks` du store) ; puis le filtre par projet et
/// la recherche ; enfin chaque travailleur sous son coordinateur.
pub fn list_ids<'a>(
    listed: &[TaskView],
    entries_of: impl Fn(&str) -> Option<&'a [Entry]> + Copy,
    catalog: &Catalog,
    query: &str,
    filter: &[String],
    title_of: impl Fn(&str) -> String,
    coordinator_of: impl Fn(&str) -> Option<String>,
) -> Vec<String> {
    let ordered: Vec<String> = by_activity(listed, entries_of).into_iter().map(|t| t.task_id).collect();
    let task = |id: &str| listed.iter().find(|t| t.task_id == id);
    let shown = shown_sessions(
        &pinned_first(&ordered, catalog),
        query,
        filter,
        |id| task(id).map(|t| project_key(&t.task_id, &t.repo)).unwrap_or_default(),
        |id| task(id).map(|t| session_texts(t, &title_of(id), entries_of(id))).unwrap_or_default(),
    );
    nest_workers(&shown, coordinator_of)
}

// ---------- sections (template Studio) ----------

/// Les groupes de la liste dans le template Studio, dans leur ordre d'affichage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Section {
    /// Une décision est attendue, ou le dernier tour a échoué.
    Needs,
    Working,
    /// Tout le reste : rien n'y attend.
    Recent,
}

pub const SECTIONS_KEY: &str = "inser.agents.foldedSections";

impl Section {
    pub const ALL: [Section; 3] = [Self::Needs, Self::Working, Self::Recent];

    pub fn of(state: DisplayState) -> Self {
        match state {
            DisplayState::Needs | DisplayState::Failed => Self::Needs,
            DisplayState::Working => Self::Working,
            // Un moteur arrêté ne dit rien du travail : le harness rend toutes ses sessions dans cet
            // état au démarrage, et un message la rouvre.
            DisplayState::Idle | DisplayState::Closed => Self::Recent,
        }
    }

    /// De la plus urgente à la moins urgente : le groupe d'une famille suit son membre le plus urgent.
    fn urgency(self) -> u8 {
        match self {
            Self::Needs => 0,
            Self::Working => 1,
            Self::Recent => 2,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Needs => tr("Needs you", "À traiter"),
            Self::Recent => tr("Recent", "Récentes"),
            Self::Working => tr("In progress", "En cours"),
        }
    }

    /// Id stable de l'en-tête.
    pub fn key(self) -> &'static str {
        match self {
            Self::Needs => "needs",
            Self::Recent => "recent",
            Self::Working => "working",
        }
    }
}

/// Le rangement de la liste dans Studio.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Grouping {
    /// Un arbre : les projets, leurs sessions dessous.
    #[default]
    Project,
    /// Les [`Section`] : à traiter, en cours, récentes.
    State,
}

pub const GROUPING_KEY: &str = "inser.agents.sessionGrouping";
/// Projets repliés dans l'arbre, par clé (`search::project_key`).
pub const FOLDED_PROJECTS_KEY: &str = "inser.agents.foldedProjects";

/// Projets épinglés en tête de l'arbre, par clé, dans l'ordre où ils l'ont été.
pub const PINNED_PROJECTS_KEY: &str = "inser.agents.pinnedProjects";

/// Un projet ou un groupe montre ses premières sessions, puis en ajoute par page.
pub const SESSIONS_SHOWN: usize = 6;
pub const SESSIONS_PAGE: usize = 20;

/// Une valeur gardée ; illisible ou absente, le défaut.
pub fn parse_kept<T: serde::de::DeserializeOwned + Default>(input: &serde_json::Value) -> T {
    serde_json::from_value(input.clone()).unwrap_or_default()
}

/// Ajoute `key` à la liste, ou l'en retire.
pub fn toggle_key(list: &mut Vec<String>, key: &str) {
    match list.iter().position(|k| k == key) {
        Some(at) => {
            list.remove(at);
        }
        None => list.push(key.to_owned()),
    }
}

/// Un projet de l'arbre et ses sessions, dans l'ordre de la liste.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectNode {
    pub key: String,
    pub name: String,
    /// Son dossier ; `None` pour « Sans projet ».
    pub path: Option<String>,
    pub ids: Vec<String>,
}

/// Range `ids` (l'ordre de [`list_ids`]) sous leur projet. Une session y reste quel que soit son
/// état : seule l'archive l'en retire. Les projets épinglés (`pinned`, leurs clés) viennent en
/// tête dans leur ordre, les autres suivent leur session la plus récemment active, puis ceux
/// ajoutés à la main (`added`) sans session ; « Sans projet » ferme la liste. Un travailleur
/// reste sous son coordinateur, même si son dossier est un autre.
pub fn project_tree(
    ids: &[String],
    projects: &[ProjectGroup],
    added: &[String],
    pinned: &[String],
    key_of: impl Fn(&str) -> String,
    parent_of: impl Fn(&str) -> Option<String>,
) -> Vec<ProjectNode> {
    let node = |key: String| {
        let known = projects.iter().find(|p| p.key == key);
        let (name, path) = (known.map_or_else(|| key.clone(), |p| p.name.clone()), known.and_then(|p| p.path.clone()));
        ProjectNode { key, name, path, ids: vec![] }
    };
    let mut nodes: Vec<ProjectNode> = vec![];
    for family in families(ids, parent_of) {
        let key = key_of(&family[0]);
        let at = nodes.iter().position(|n| n.key == key).unwrap_or_else(|| {
            nodes.push(node(key));
            nodes.len() - 1
        });
        nodes[at].ids.extend(family);
    }
    let empty: Vec<_> = projects
        .iter()
        .filter(|p| added.contains(&p.key) && !nodes.iter().any(|n| n.key == p.key))
        .map(|p| node(p.key.clone()))
        .collect();
    nodes.extend(empty);
    // Tri stable : l'ordre ci-dessus tient dans chaque rang.
    nodes.sort_by_key(|n| match pinned.iter().position(|key| *key == n.key) {
        Some(at) => (0, at),
        None => (1 + usize::from(n.key.is_empty()), 0),
    });
    nodes
}

/// Les sessions à la suite qui vont ensemble : un coordinateur, puis ses travailleurs.
fn families(ids: &[String], parent_of: impl Fn(&str) -> Option<String>) -> Vec<Vec<String>> {
    let mut families: Vec<Vec<String>> = vec![];
    for id in ids {
        let parent = parent_of(id).filter(|p| p != id);
        match families.last_mut().filter(|family| parent.as_ref().is_some_and(|p| family[0] == *p)) {
            Some(family) => family.push(id.clone()),
            None => families.push(vec![id.clone()]),
        }
    }
    families
}

/// Sépare les sessions épinglées (une famille suit son coordinateur) du reste, chacune dans
/// l'ordre de la liste : les premières ont leur groupe au-dessus des projets.
pub fn split_pinned(
    ids: &[String],
    pinned: impl Fn(&str) -> bool,
    parent_of: impl Fn(&str) -> Option<String>,
) -> (Vec<String>, Vec<String>) {
    let (pinned, rest): (Vec<_>, Vec<_>) = families(ids, parent_of).into_iter().partition(|family| pinned(&family[0]));
    (pinned.concat(), rest.concat())
}

/// Les sessions à l'écran d'un projet ou d'un groupe ouvert : les `limit` premières, et toutes
/// celles que `keep` retient (elle attend, travaille, est affichée…) : la pagination ne cache
/// que du repos. Une famille n'est jamais coupée.
pub fn first_sessions(
    ids: &[String],
    limit: usize,
    keep: impl Fn(&str) -> bool,
    parent_of: impl Fn(&str) -> Option<String>,
) -> Vec<String> {
    let mut shown = vec![];
    for family in families(ids, parent_of) {
        if shown.len() < limit || family.iter().any(|id| keep(id)) {
            shown.extend(family);
        }
    }
    // « Afficher 1 de plus » prendrait la place de la session qu'il cache.
    if ids.len() == shown.len() + 1 { ids.to_vec() } else { shown }
}

/// Les sessions au repos de `ids` : ni la session, ni sa famille (coordinateur, travailleurs) n'a
/// quelque chose en cours ou en attente.
pub fn quiet_sessions(
    ids: &[String],
    state_of: impl Fn(&str) -> DisplayState,
    parent_of: impl Fn(&str) -> Option<String>,
) -> Vec<String> {
    families(ids, parent_of)
        .into_iter()
        .filter(|family| family.iter().all(|id| Section::of(state_of(id)) == Section::Recent))
        .flatten()
        .collect()
}

/// Les groupes repliés tels que gardés ; sans choix enregistré, aucun.
pub fn parse_folded(input: &serde_json::Value) -> Vec<Section> {
    match input.as_array() {
        Some(list) => Section::ALL
            .into_iter()
            .filter(|s| list.iter().any(|v| v.as_str() == Some(s.key())))
            .collect(),
        None => vec![],
    }
}

/// Répartit `ids` (l'ordre de [`list_ids`]) entre les groupes, sans les vides. Un travailleur
/// reste sous son coordinateur : les deux vont dans le groupe du plus urgent d'entre eux.
pub fn sections(
    ids: &[String],
    state_of: impl Fn(&str) -> DisplayState,
    parent_of: impl Fn(&str) -> Option<String>,
) -> Vec<(Section, Vec<String>)> {
    let mut families: Vec<(Section, Vec<String>)> = vec![];
    for id in ids {
        let section = Section::of(state_of(id));
        let parent = parent_of(id).filter(|p| p != id);
        match families.last_mut().filter(|(_, family)| parent.as_ref().is_some_and(|p| family[0] == *p)) {
            Some((of_family, family)) => {
                if section.urgency() < of_family.urgency() {
                    *of_family = section;
                }
                family.push(id.clone());
            }
            None => families.push((section, vec![id.clone()])),
        }
    }
    Section::ALL
        .into_iter()
        .filter_map(|section| {
            let ids: Vec<String> =
                families.iter().filter(|(s, _)| *s == section).flat_map(|(_, family)| family.iter().cloned()).collect();
            (!ids.is_empty()).then_some((section, ids))
        })
        .collect()
}

/// Maj+clic : les cartes de `listed` entre `anchor` et `id` (bornes comprises), ajoutées à
/// `base` ; dans l'ordre de la liste. Un point de départ disparu de la liste : `id` seul.
pub fn range_selection(listed: &[String], anchor: Option<&str>, id: &str, base: &[String]) -> Vec<String> {
    let Some(end) = listed.iter().position(|x| x == id) else { return base.to_vec() };
    let start = anchor.and_then(|a| listed.iter().position(|x| x == a)).unwrap_or(end);
    let (lo, hi) = (start.min(end), start.max(end));
    listed.iter().enumerate().filter(|(i, x)| (lo..=hi).contains(i) || base.contains(x)).map(|(_, x)| x.clone()).collect()
}

/// Les touches de modification d'un clic.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Mods {
    /// Ctrl (ou Cmd).
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

/// Ce qu'un clic demande en plus de la sélection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pick {
    /// La sélection a changé ; la carte prend le focus.
    Selected,
    /// Ouvrir la session (`beside` : Alt, dans l'autre volet).
    Open { id: String, beside: bool },
}

/// La sélection multiple de la liste (AC-2.2) : les cartes choisies et le point de départ des plages.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Selection {
    pub picked: Vec<String>,
    pub anchor: Option<String>,
}

impl Selection {
    /// Les cartes choisies encore montrées, dans l'ordre de la liste.
    pub fn of(&self, ids: &[String]) -> Vec<String> {
        ids.iter().filter(|id| self.picked.contains(id)).cloned().collect()
    }

    /// Plusieurs cartes choisies : le menu et Suppr agissent sur « N sessions ».
    pub fn many(&self, ids: &[String]) -> bool {
        self.of(ids).len() > 1
    }

    pub fn clear(&mut self) {
        self.picked.clear();
        self.anchor = None;
    }

    /// Un clic : Ctrl ajoute ou retire la carte, Maj prend la plage depuis le point de départ (le
    /// dernier clic, sinon la session ouverte `opened`), sinon la session s'ouvre (Alt : à côté).
    pub fn pick(&mut self, ids: &[String], id: &str, mods: Mods, opened: Option<&str>) -> Pick {
        let selection = self.of(ids);
        if mods.shift {
            let from = self
                .anchor
                .clone()
                .filter(|a| ids.contains(a))
                .or_else(|| opened.map(str::to_string))
                .unwrap_or_else(|| id.to_string());
            self.picked = range_selection(ids, Some(&from), id, if mods.ctrl { &selection } else { &[] });
            self.anchor = Some(from);
            Pick::Selected
        } else if mods.ctrl {
            self.picked = if selection.iter().any(|x| x == id) {
                selection.into_iter().filter(|x| x != id).collect()
            } else {
                selection.into_iter().chain(std::iter::once(id.to_string())).collect()
            };
            self.anchor = Some(id.to_string());
            Pick::Selected
        } else {
            self.picked.clear();
            self.anchor = Some(id.to_string());
            Pick::Open { id: id.to_string(), beside: mods.alt }
        }
    }

    /// Maj+A ou Ctrl+A (un seul des deux : Ctrl+Maj+A change de mode) : toutes les cartes montrées.
    pub fn select_all(&mut self, ids: &[String]) {
        self.picked = ids.to_vec();
        self.anchor = ids.first().cloned();
    }

    /// Maj+↑ ↓ Origine Fin : la plage de `current` (ou du point de départ) jusqu'à `to`.
    pub fn extend(&mut self, ids: &[String], current: &str, to: &str) {
        let from = self.anchor.clone().unwrap_or_else(|| current.to_string());
        self.picked = range_selection(ids, Some(&from), to, &[]);
        if self.anchor.is_none() {
            self.anchor = Some(current.to_string());
        }
    }
}

/// La carte visée par Maj+↑ ↓ Origine Fin depuis l'index `i` (`None` : pas une de ces touches).
pub fn reach(key: &str, i: usize, len: usize) -> Option<usize> {
    if len == 0 {
        return None;
    }
    match key {
        "ArrowDown" => Some((i + 1).min(len - 1)),
        "ArrowUp" => Some(i.saturating_sub(1)),
        "Home" => Some(0),
        "End" => Some(len - 1),
        _ => None,
    }
}

/// Ce que dit la liste vide ; rien quand il n'y a encore aucune session (« Nouvelle session »
/// est juste au-dessus).
pub fn empty_text(any_listed: bool, any_archived: bool, searching: bool) -> Option<&'static str> {
    if !any_listed {
        any_archived.then_some(tr(
            "All sessions are archived. Find them in Settings → Archived.",
            "Toutes les sessions sont archivées : retrouve-les dans Réglages → Archivées.",
        ))
    } else if searching {
        Some(tr("No sessions found.", "Aucune session trouvée."))
    } else {
        Some(tr("No sessions in this project.", "Aucune session dans ce projet."))
    }
}

// ---------- menus ----------

/// Ce que fait une entrée de menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuAction {
    /// Ouvrir dans le volet actif, ou l'autre (`beside`).
    Open { beside: bool },
    /// Le dossier seul dans le mode Editor.
    OpenInEditor(String),
    MoveToNewWindow,
    MoveToMainWindow,
    Pin(bool),
    MarkUnread,
    Rename,
    /// Dupliquer depuis ce checkpoint.
    Fork(String),
    CopyId,
    CopyPath,
    Archive,
    Delete,
}

/// Une entrée de menu (`separator` : un trait, sans action).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuEntry {
    Separator,
    Heading(String),
    Item {
        label: String,
        /// La lettre qui la lance, menu ouvert.
        shortcut: Option<char>,
        disabled: bool,
        /// L'infobulle (ou la raison d'une entrée grisée).
        title: Option<String>,
        danger: bool,
        action: Option<MenuAction>,
        /// Un sous-menu (« Ouvrir dans »).
        items: Vec<MenuEntry>,
    },
}

fn item(label: impl Into<String>, shortcut: Option<char>, action: MenuAction) -> MenuEntry {
    MenuEntry::Item { label: label.into(), shortcut, disabled: false, title: None, danger: false, action: Some(action), items: vec![] }
}

fn with_title(entry: MenuEntry, t: Option<String>) -> MenuEntry {
    match entry {
        MenuEntry::Item { label, shortcut, disabled, danger, action, items, .. } => {
            MenuEntry::Item { label, shortcut, disabled, title: t, danger, action, items }
        }
        other => other,
    }
}

fn disabled_if(entry: MenuEntry, off: bool) -> MenuEntry {
    match entry {
        MenuEntry::Item { label, shortcut, title, danger, action, items, .. } => {
            MenuEntry::Item { label, shortcut, disabled: off, title, danger, action, items }
        }
        other => other,
    }
}

fn danger(entry: MenuEntry) -> MenuEntry {
    match entry {
        MenuEntry::Item { label, shortcut, disabled, title, action, items, .. } => {
            MenuEntry::Item { label, shortcut, disabled, title, danger: true, action, items }
        }
        other => other,
    }
}

/// Ce que le menu d'une session lit d'elle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionMenuInput {
    pub id: String,
    pub repo: String,
    pub state: TaskState,
    pub detached: bool,
    pub pinned: bool,
    pub unread: bool,
    /// Une carte ouverte (`waiting`).
    pub waiting: bool,
    /// Le dernier checkpoint (`last_checkpoint` du store) : `None` en lecture, `Some(None)` aucun.
    pub checkpoint: Option<Option<String>>,
}

/// Le libellé du menu d'une session.
pub fn session_menu_label(title: &str) -> String {
    format!("Session {title}")
}

/// Le menu d'une session de la liste (clic droit ou Maj+F10), dans l'ordre de l'original.
pub fn session_menu(s: &SessionMenuInput) -> Vec<MenuEntry> {
    let turning = matches!(s.state, TaskState::Starting | TaskState::Running);
    let fork_title = if turning {
        tr("A turn is in progress", "Un tour est en cours").to_string()
    } else {
        match &s.checkpoint {
            None => tr("Reading checkpoints…", "Lecture des checkpoints…").into(),
            Some(None) => tr("No readable checkpoint to fork from", "Aucun checkpoint lisible : rien d'où partir").into(),
            Some(Some(c)) if c.chars().all(|ch| ch.is_ascii_digit()) => tr_format!("New session from the checkpoint for turn {c}", "Nouvelle session depuis le checkpoint du tour {c}"),
            Some(Some(c)) => tr_format!("New session from checkpoint {}", "Nouvelle session depuis le checkpoint {}", c.chars().take(12).collect::<String>()),
        }
    };
    let checkpoint = s.checkpoint.clone().flatten();
    // Ouvrir une session détachée active sa fenêtre, sans la déplacer vers un volet.
    let mut destinations = Vec::new();
    if !s.detached {
        destinations.push(item(tr("Current pane", "Volet actif"), None, MenuAction::Open { beside: false }));
        destinations.push(with_title(item(tr("Other pane", "Autre volet"), None, MenuAction::Open { beside: true }), Some(tr("Alt+click", "Alt+clic").into())));
    }
    destinations.push(with_title(item(tr("Editor mode", "Mode Editor"), None, MenuAction::OpenInEditor(s.repo.clone())), Some(s.repo.clone())));
    vec![
        MenuEntry::Item {
            label: tr("Open in", "Ouvrir dans").into(),
            shortcut: None,
            disabled: false,
            title: None,
            danger: false,
            action: None,
            items: destinations,
        },
        if s.detached {
            item(tr("Move to main window", "Ramener à la fenêtre principale"), None, MenuAction::MoveToMainWindow)
        } else {
            item(tr("Move to new window", "Déplacer vers une nouvelle fenêtre"), None, MenuAction::MoveToNewWindow)
        },
        MenuEntry::Separator,
        if s.pinned { item(tr("Unpin", "Désépingler"), Some('P'), MenuAction::Pin(false)) } else { item(tr("Pin", "Épingler"), Some('P'), MenuAction::Pin(true)) },
        with_title(
            disabled_if(item(tr("Mark as unread", "Marquer comme non lu"), Some('U'), MenuAction::MarkUnread), s.unread),
            s.unread.then(|| tr("Already unread", "Déjà non lue").into()),
        ),
        with_title(item(tr("Rename", "Renommer"), Some('R'), MenuAction::Rename), Some("F2".into())),
        with_title(
            disabled_if(item(tr("Fork", "Dupliquer"), Some('F'), MenuAction::Fork(checkpoint.clone().unwrap_or_default())), turning || checkpoint.is_none()),
            Some(fork_title),
        ),
        MenuEntry::Separator,
        with_title(item(tr("Copy ID", "Copier l'identifiant"), None, MenuAction::CopyId), Some(s.id.clone())),
        with_title(item(tr("Copy path", "Copier le chemin"), None, MenuAction::CopyPath), Some(s.repo.clone())),
        MenuEntry::Separator,
        with_title(
            disabled_if(item(tr("Archive", "Archiver"), Some('A'), MenuAction::Archive), s.waiting),
            s.waiting.then(|| tr("Respond to the pending request first", "Attend une décision : réponds d'abord").into()),
        ),
        danger(item(tr("Delete…", "Supprimer…"), Some('D'), MenuAction::Delete)),
    ]
}

/// Le menu d'une sélection de plusieurs sessions : `waiting` : combien attendent une décision.
pub fn selection_menu(n: usize, all_pinned: bool, all_unread: bool, waiting: usize) -> Vec<MenuEntry> {
    let archive_title = if waiting == n {
        Some(tr("Respond to the pending requests first", "Attendent une décision : réponds d'abord").to_string())
    } else if waiting > 0 {
        Some(if waiting == 1 {
            tr("1 session needs a decision and will stay visible", "1 attend une décision : elle reste en vue").into()
        } else {
            tr_format!("{waiting} sessions need a decision and will stay visible", "{waiting} attendent une décision : elles restent en vue")
        })
    } else {
        None
    };
    vec![
        MenuEntry::Heading(format!("{n} sessions")),
        if all_pinned {
            item(tr("Unpin", "Désépingler"), Some('P'), MenuAction::Pin(false))
        } else {
            item(tr("Pin", "Épingler"), Some('P'), MenuAction::Pin(true))
        },
        with_title(
            disabled_if(item(tr("Mark as unread", "Marquer comme non lu"), Some('U'), MenuAction::MarkUnread), all_unread),
            all_unread.then(|| tr("Already unread", "Déjà non lues").into()),
        ),
        MenuEntry::Separator,
        with_title(disabled_if(item(tr("Archive", "Archiver"), Some('A'), MenuAction::Archive), waiting == n), archive_title),
        with_title(
            danger(item(tr_format!("Delete {n} sessions…", "Supprimer {n} sessions…"), Some('D'), MenuAction::Delete)),
            Some(tr("Delete key in the session list", "Suppr, depuis la liste").into()),
        ),
    ]
}

/// Les libellés d'un menu, séparateurs en « — » (tests, lecteurs d'écran).
pub fn menu_labels(items: &[MenuEntry]) -> Vec<String> {
    items
        .iter()
        .map(|e| match e {
            MenuEntry::Separator => "—".to_string(),
            MenuEntry::Heading(h) => h.clone(),
            MenuEntry::Item { label, .. } => label.clone(),
        })
        .collect()
}

/// L'entrée que lance une lettre, menu ouvert (une entrée grisée ne fait rien).
pub fn by_shortcut(items: &[MenuEntry], key: char) -> Option<&MenuAction> {
    items.iter().find_map(|e| match e {
        MenuEntry::Item { shortcut: Some(s), disabled: false, action, .. } if s.eq_ignore_ascii_case(&key) => action.as_ref(),
        _ => None,
    })
}

// ---------- suppression ----------

/// Ce que la fenêtre garde pour une session et qui part aussi.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Pending {
    pub draft: bool,
    pub queued: usize,
    pub sides: usize,
}

/// Où travaille une session à supprimer.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Where {
    pub loose: bool,
    /// `None` : inconnu.
    pub placement: Option<Placement>,
    /// Le harness a déjà répondu à `harness_usage_summary` (un `usage.retained` remplace le journal).
    pub usage_kept: bool,
    pub pending: Pending,
    /// Ses travailleurs que la fenêtre connaît : arrêtés, pas supprimés.
    pub workers: usize,
    /// Session Bash : ni checkpoints ni travailleurs, et ses chiffres partent avec elle.
    pub bash: bool,
    /// Son worktree reste s'il contient du travail inachevé.
    pub keeps_work: bool,
}

/// Ce que la suppression efface et ce qu'elle laisse, selon où la session travaille.
pub fn deletion_notice(w: &Where) -> (Vec<String>, Vec<String>) {
    let mut goes: Vec<String> = vec![tr("its conversation and log", "sa conversation et son journal").into()];
    if w.bash {
        goes.push(tr("its token and cost totals in Usage", "ses tokens et son coût, retirés d’Usage").into());
    } else {
        goes.push(tr("its checkpoints", "ses checkpoints").into());
    }
    if w.loose {
        goes.push(tr("its session folder and all contents", "son dossier de session, avec ce qu'il contient").into());
    } else if w.keeps_work && w.placement != Some(Placement::Folder) {
        goes.push(tr("its worktree, once all its work is on a branch", "son worktree, si tout son travail est dans une branche").into());
    } else if w.placement == Some(Placement::Worktree) {
        goes.push(
            tr(
                "its worktree, including changes you haven’t applied to the project",
                "son worktree, avec les changements qui n'ont pas été appliqués au projet",
            )
            .into(),
        );
    } else if w.placement.is_none() {
        goes.push(
            tr(
                "its worktree, if any, including changes you haven’t applied to the project",
                "son worktree s'il en a un, avec les changements qui n'ont pas été appliqués au projet",
            )
            .into(),
        );
    }
    goes.push(tr("session details saved by Inser (custom title and pin)", "ce qu'Inser en retient (titre choisi, épingle)").into());
    let queued = w.pending.queued;
    if queued > 0 {
        goes.push(if queued > 1 {
            tr_format!("its {queued} queued messages", "ses {queued} messages pas encore envoyés (file d'attente)")
        } else {
            tr("its queued message", "son message pas encore envoyé (file d'attente)").into()
        });
    }
    if w.pending.draft {
        goes.push(tr("its draft", "son brouillon").into());
    }
    let sides = w.pending.sides;
    if sides > 0 {
        goes.push(if sides > 1 { tr_format!("its {sides} side chats", "ses {sides} chats latéraux") } else { tr("its side chat", "son chat latéral").into() });
    }
    let mut stays: Vec<String> = Vec::new();
    if w.keeps_work && !w.loose && w.placement != Some(Placement::Folder) {
        stays.push(tr("otherwise its worktree: /wt lists it", "son worktree sinon : /wt le retrouve").into());
    }
    // Sur place, le dossier est le projet lui-même : rien n'y est retiré.
    if !w.loose && w.placement == Some(Placement::Folder) {
        stays.push(tr("the project folder and all files modified there", "le dossier du projet, avec les fichiers qu'elle y a modifiés, tels quels").into());
    } else if !w.loose {
        stays.push(tr("the project, its branches, and changes already applied", "le projet, ses branches et les changements déjà appliqués").into());
    }
    if w.bash {
        return (goes, stays);
    }
    stays.push(match w.workers {
        0 => tr(
            "worker sessions it started. They will stop and remain available",
            "les sessions de travail qu'elle a lancées : arrêtées, pas supprimées",
        )
        .into(),
        1 => tr(
            "its worker. It will stop, and its session will stay in the list to resume, apply, or delete",
            "son travailleur : arrêté, pas supprimé ; sa session reste dans la liste, à reprendre, appliquer ou supprimer",
        )
        .into(),
        n => tr_format!(
            "its {n} workers. They will stop, and their sessions will stay in the list to resume, apply, or delete",
            "ses {n} travailleurs : arrêtés, pas supprimés ; leurs sessions restent dans la liste, à reprendre, appliquer ou supprimer"
        ),
    });
    if w.usage_kept {
        stays.push(
            tr(
                "token and cost totals in Usage, without session content",
                "les tokens et le coût qu'elle a consommés, toujours comptés dans Usage (des chiffres seuls, sans contenu)",
            )
            .into(),
        );
    }
    (goes, stays)
}

/// Le titre du dialogue de suppression d'une session.
pub fn delete_heading(title: &str) -> String {
    tr_format!("Delete “{title}”?", "Supprimer « {title} » ?")
}

/// Ce que dit le dialogue de suppression d'une session : titre, ce qui part, ce qui reste
/// (`DeleteDialog.tsx`, partagé par la coquille et la page « Archivées »).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeleteInfo {
    pub heading: String,
    pub goes: Vec<String>,
    pub stays: Vec<String>,
}

impl DeleteInfo {
    /// Lu du store (`draft` : la session a un brouillon) ; `None` si la session n'existe plus.
    pub fn read(s: &crate::store::AgentsStore, id: &str, draft: bool) -> Option<Self> {
        let task = s.tasks.get(id)?;
        let placement = s.meta.get(id).and_then(|m| m.placement);
        // Prise en charge confirmée seulement par une lecture réussie depuis la connexion.
        let usage_kept = s.usage_history.summary.is_some() && !s.usage_history.unsupported;
        let queued = s.queues.get(id).map_or(0, |q| q.items.len());
        let sides = crate::catalog::sides_of(&s.catalog, id).iter().filter(|side| s.tasks.contains_key(*side)).count();
        let workers = s.tasks.keys().filter(|t| s.coordinator_in(t).as_deref() == Some(id)).count();
        let (goes, stays) = deletion_notice(&Where {
            loose: crate::derive::is_loose(&task.task_id, &task.repo),
            placement,
            usage_kept,
            pending: Pending { draft, queued, sides },
            workers,
            bash: s.is_bash(),
            keeps_work: s.bash_keeps_work,
        });
        Some(Self { heading: delete_heading(&s.short_title_of(id)), goes, stays })
    }
}

/// Le libellé du bouton de confirmation de la suppression.
pub fn delete_confirm_label(busy: bool, error: bool) -> &'static str {
    if busy {
        tr("Deleting…", "Suppression…")
    } else if error {
        tr("Retry", "Réessayer")
    } else {
        tr("Delete", "Supprimer")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::set_pinned;

    const A: &str = "desk-1795940000000-aaaaaa";
    const B: &str = "desk-1795941000000-bbbbbb";
    const C: &str = "desk-1795942000000-cccccc";

    fn v(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    fn view(id: &str, repo: &str) -> TaskView {
        TaskView {
            task_id: id.into(),
            repo: repo.into(),
            engine: "claude".into(),
            account: None,
            instance: "claude".into(),
            isolation: None,
            state: TaskState::Idle,
            error: None,
        }
    }

    /// Studio : les groupes dans l'ordre voulu, sans les vides, l'ordre de la liste gardé dans chacun.
    #[test]
    fn sections_par_etat() {
        use DisplayState::*;
        let states = [("a", Idle), ("b", Working), ("c", Failed), ("d", Closed), ("e", Needs), ("f", Idle)];
        let state = |id: &str| states.iter().find(|(x, _)| *x == id).unwrap().1;
        assert_eq!(
            sections(&v(&["a", "b", "c", "d", "e", "f"]), state, |_| None),
            [
                (Section::Needs, v(&["c", "e"])),
                (Section::Working, v(&["b"])),
                // Moteur arrêté ou tour fini : la même chose pour qui lit la liste.
                (Section::Recent, v(&["a", "d", "f"])),
            ]
        );
        assert_eq!(sections(&v(&["a"]), state, |_| None), [(Section::Recent, v(&["a"]))]);
        assert!(sections(&[], state, |_| None).is_empty());
    }

    /// Un travailleur qui attend emmène son coordinateur dans « À traiter » : la paire ne se sépare pas.
    #[test]
    fn un_travailleur_reste_sous_son_coordinateur() {
        use DisplayState::*;
        let ids = v(&["seul", "coord", "coord-w1", "coord-w2", "autre"]);
        let parent = |id: &str| id.strip_suffix("-w1").or(id.strip_suffix("-w2")).map(str::to_string);
        let state = |id: &str| match id {
            "coord-w2" => Needs,
            "coord-w1" => Closed,
            "coord" => Working,
            _ => Idle,
        };
        assert_eq!(
            sections(&ids, state, parent),
            [(Section::Needs, v(&["coord", "coord-w1", "coord-w2"])), (Section::Recent, v(&["seul", "autre"]))]
        );
        // Coordinateur hors de la liste (filtré, archivé) : le travailleur garde son propre groupe.
        assert_eq!(sections(&v(&["seul", "coord-w2"]), state, parent)[0], (Section::Needs, v(&["coord-w2"])));
    }

    /// L'arbre : projets par activité, travailleurs sous leur coordinateur, projets ajoutés puis
    /// « Sans projet » à la fin, épinglés en tête.
    #[test]
    fn arbre_des_projets() {
        let project = |key: &str| ProjectGroup { key: key.into(), name: key.to_uppercase(), path: (!key.is_empty()).then(|| format!("/{key}")), listed: vec![], all: vec![] };
        let ids = v(&["/libre", "b/1", "a/1", "a/1-w1", "b/2", "a/2", "c/seul"]);
        let key = |id: &str| if id.ends_with("-w1") { "worktree".into() } else { id.split('/').next().unwrap().to_string() };
        let parent = |id: &str| id.strip_suffix("-w1").map(str::to_string);
        let known = [project("vide"), project(""), project("a"), project("b"), project("c")];
        let names = |pinned: &[&str]| project_tree(&ids, &known, &v(&["vide"]), &v(pinned), key, parent).into_iter().map(|n| n.name).collect::<Vec<_>>();
        let tree = project_tree(&ids, &known, &v(&["vide"]), &[], key, parent);
        let seen: Vec<_> = tree.iter().map(|n| (n.name.as_str(), n.ids.clone())).collect();
        assert_eq!(
            seen,
            [("B", v(&["b/1", "b/2"])), ("A", v(&["a/1", "a/1-w1", "a/2"])), ("C", v(&["c/seul"])), ("VIDE", v(&[])), ("", v(&["/libre"]))]
        );
        assert_eq!(tree[0].path.as_deref(), Some("/b"));
        assert_eq!(names(&["vide", "c", "parti"]), ["VIDE", "C", "B", "A", ""]);
        assert!(project_tree(&[], &[], &[], &[], key, parent).is_empty());
    }

    /// Les épinglées passent au-dessus des projets, un coordinateur avec ses travailleurs ; un
    /// travailleur épinglé seul ne quitte pas le sien.
    #[test]
    fn les_epinglees_quittent_l_arbre_en_famille() {
        let ids = v(&["a", "b", "b-w1", "c", "c-w1", "d"]);
        let parent = |id: &str| id.strip_suffix("-w1").map(str::to_string);
        let split = |pins: &[&str]| split_pinned(&ids, |id| pins.contains(&id), parent);
        assert_eq!(split(&["b", "d"]), (v(&["b", "b-w1", "d"]), v(&["a", "c", "c-w1"])));
        assert_eq!(split(&["c-w1"]), (v(&[]), ids.clone()));
        assert_eq!(split(&[]), (v(&[]), ids.clone()));
    }

    #[test]
    fn sessions_au_repos() {
        use DisplayState::*;
        let parent = |id: &str| id.strip_suffix("-w1").map(str::to_string);
        let state = |id: &str| match id {
            "b-w1" => Working,
            "c" => Needs,
            "d" => Failed,
            "e" => Closed,
            _ => Idle,
        };
        assert_eq!(quiet_sessions(&v(&["a", "b", "b-w1", "c", "d", "e"]), state, parent), v(&["a", "e"]));
    }

    /// La pagination ne cache ni ce qui réclame l'œil, ni un travailleur sans son coordinateur.
    #[test]
    fn premieres_sessions_d_un_projet() {
        let ids = v(&["a", "b", "b-w1", "c", "d", "e"]);
        let parent = |id: &str| id.strip_suffix("-w1").map(str::to_string);
        let first = |limit: usize, keep: &[&str]| first_sessions(&ids, limit, |id| keep.contains(&id), parent);
        assert_eq!(first(2, &[]), v(&["a", "b", "b-w1"]));
        assert_eq!(first(1, &["e"]), v(&["a", "e"]));
        assert_eq!(first(1, &["b-w1"]), v(&["a", "b", "b-w1"]));
        // Une seule de cachée : elle prend la place du bouton.
        assert_eq!(first(4, &["e"]), ids);
        assert_eq!(first(9, &[]), ids);
        assert!(first_sessions(&[], 3, |_| true, parent).is_empty());
    }

    #[test]
    fn rangement_et_plis_gardes() {
        use serde_json::{Value, json};
        assert_eq!(parse_kept::<Grouping>(&Value::Null), Grouping::Project);
        assert_eq!(parse_kept::<Grouping>(&json!("state")), Grouping::State);
        assert_eq!(parse_kept::<Grouping>(&json!("inconnu")), Grouping::Project);
        assert_eq!(parse_kept::<Vec<String>>(&json!([1, 2])), v(&[]));
        assert_eq!(parse_kept::<Vec<String>>(&json!(["a"])), v(&["a"]));
        let mut folds = v(&["a", "b"]);
        toggle_key(&mut folds, "a");
        toggle_key(&mut folds, "c");
        assert_eq!(folds, v(&["b", "c"]));
    }

    #[test]
    fn groupes_replies_gardes() {
        use serde_json::{Value, json};
        assert_eq!(parse_folded(&Value::Null), []);
        assert_eq!(parse_folded(&json!([])), []);
        // « closed » : le groupe des fermées d'avant, que des profils gardent encore.
        assert_eq!(parse_folded(&json!(["closed", "inconnu", 3, "needs", "recent"])), [Section::Needs, Section::Recent]);
        let all = Section::ALL.to_vec();
        assert_eq!(parse_folded(&serde_json::to_value(&all).unwrap()), all);
    }

    fn menu(pinned: bool, unread: bool, waiting: bool, state: TaskState, checkpoint: Option<Option<&str>>) -> Vec<MenuEntry> {
        session_menu(&SessionMenuInput {
            id: A.into(),
            repo: "C:/Projets/inser".into(),
            state,
            detached: false,
            pinned,
            unread,
            waiting,
            checkpoint: checkpoint.map(|c| c.map(str::to_string)),
        })
    }

    fn find<'a>(items: &'a [MenuEntry], prefix: &str) -> &'a MenuEntry {
        items.iter().find(|e| matches!(e, MenuEntry::Item { label, .. } if label.starts_with(prefix))).unwrap()
    }

    fn disabled_title(e: &MenuEntry) -> (bool, Option<String>) {
        match e {
            MenuEntry::Item { disabled, title, .. } => (*disabled, title.clone()),
            _ => (false, None),
        }
    }

    // « clic droit : le menu de la session, sans celui du navigateur, dans l'ordre voulu »
    #[test]
    fn session_menu_order() {
        let items = menu(false, false, false, TaskState::Idle, Some(Some("2")));
        assert_eq!(
            menu_labels(&items),
            [
                "Open in", "Move to new window", "—", "Pin", "Mark as unread", "Rename", "Fork", "—", "Copy ID",
                "Copy path", "—", "Archive", "Delete…"
            ]
        );
        let MenuEntry::Item { items: sub, .. } = &items[0] else { panic!() };
        assert_eq!(menu_labels(sub), ["Current pane", "Other pane", "Editor mode"]);
        assert_eq!(session_menu_label(A), format!("Session {A}"));
    }

    #[test]
    fn deplacement_de_fenetre_suit_la_session_et_la_langue() {
        use inser_core::i18n::{Language, with_language};
        for (detached, action, en, fr) in [
            (false, MenuAction::MoveToNewWindow, "Move to new window", "Déplacer vers une nouvelle fenêtre"),
            (true, MenuAction::MoveToMainWindow, "Move to main window", "Ramener à la fenêtre principale"),
        ] {
            let input = SessionMenuInput {
                id: A.into(),
                repo: "C:/Projets/inser".into(),
                state: TaskState::Running,
                detached,
                pinned: false,
                unread: false,
                waiting: true,
                checkpoint: None,
            };
            for (language, label) in [(Language::English, en), (Language::French, fr)] {
                let entries = with_language(language, || session_menu(&input));
                let MenuEntry::Item { items, .. } = &entries[0] else { panic!("sous-menu attendu") };
                assert_eq!(items.len(), if detached { 1 } else { 3 });
                assert!(matches!(items.last(), Some(MenuEntry::Item { action: Some(MenuAction::OpenInEditor(_)), .. })));
                assert!(matches!(&entries[1], MenuEntry::Item {
                    label: text, action: Some(a), disabled: false, shortcut: None, ..
                } if text == label && a == &action));
            }
        }
    }

    // « lettres : P épingle, U marque non lue puis s'éteint, R renomme »
    #[test]
    fn letters() {
        let items = menu(false, false, false, TaskState::Idle, Some(None));
        assert_eq!(by_shortcut(&items, 'p'), Some(&MenuAction::Pin(true)));
        assert_eq!(by_shortcut(&items, 'r'), Some(&MenuAction::Rename));
        let pinned = menu(true, true, false, TaskState::Idle, Some(None));
        assert!(menu_labels(&pinned).iter().any(|label| label == "Unpin"));
        assert_eq!(disabled_title(find(&pinned, "Mark")), (true, Some("Already unread".into())));
        // Une lettre d'une entrée grisée ne fait rien.
        assert_eq!(by_shortcut(&pinned, 'u'), None);
    }

    // « A archive … ; grisé pour une session qui attend »
    #[test]
    fn archive_disabled_when_waiting() {
        let items = menu(false, false, true, TaskState::Running, Some(None));
        assert_eq!(disabled_title(find(&items, "Archive")), (true, Some("Respond to the pending request first".into())));
        assert_eq!(by_shortcut(&items, 'a'), None);
    }

    // « F duplique depuis le dernier checkpoint lu au journal ; grisé sans checkpoint ou pendant un tour »
    #[test]
    fn fork_entry() {
        let none = menu(false, false, false, TaskState::Idle, Some(None));
        assert_eq!(disabled_title(find(&none, "Fork")), (true, Some("No readable checkpoint to fork from".into())));
        let ready = menu(false, false, false, TaskState::Idle, Some(Some("2")));
        assert!(!disabled_title(find(&ready, "Fork")).0);
        assert_eq!(by_shortcut(&ready, 'f'), Some(&MenuAction::Fork("2".into())));
        let turning = menu(false, false, false, TaskState::Running, Some(Some("2")));
        assert_eq!(disabled_title(find(&turning, "Fork")), (true, Some("A turn is in progress".into())));
        let reading = menu(false, false, false, TaskState::Idle, None);
        assert_eq!(disabled_title(find(&reading, "Fork")).1.as_deref(), Some("Reading checkpoints…"));
    }

    // « le texte de suppression suit le placement : sans projet, sur place, inconnu »
    #[test]
    fn deletion_text_follows_placement() {
        let w = |loose, placement| Where { loose, placement, usage_kept: true, ..Default::default() };
        let (goes, stays) = deletion_notice(&w(true, Some(Placement::Folder)));
        assert!(goes.iter().any(|label| label == "its session folder and all contents"));
        assert!(!stays.join(",").contains("project"));
        let (goes, stays) = deletion_notice(&w(false, Some(Placement::Folder)));
        assert!(!goes.join(",").contains("worktree"));
        assert!(stays.iter().any(|label| label == "the project folder and all files modified there"));
        assert!(deletion_notice(&w(false, None))
            .0
            .iter().any(|label| label == "its worktree, if any, including changes you haven’t applied to the project"));
        let sides = |n| deletion_notice(&Where { pending: Pending { sides: n, ..Default::default() }, ..w(false, None) }).0;
        assert!(sides(1).iter().any(|label| label == "its side chat"));
        assert!(sides(2).iter().any(|label| label == "its 2 side chats"));
        assert!(!sides(0).join(",").contains("side chat"));
        let (goes, stays) = deletion_notice(&Where { bash: true, ..w(false, Some(Placement::Folder)) });
        assert_eq!(goes[..2], ["its conversation and log", "its token and cost totals in Usage"]);
        assert_eq!(stays, ["the project folder and all files modified there"]);
        let workers = |n| deletion_notice(&Where { workers: n, usage_kept: false, ..w(false, Some(Placement::Worktree)) }).1.join(" ");
        assert!(workers(2).contains("its 2 workers. They will stop, and their sessions will stay"));
        assert!(workers(1).contains("its worker. It will stop, and its session will stay"));
        assert!(workers(0).contains("worker sessions it started. They will stop and remain available"));
        // Un Bash récent garde le travail inachevé ; sur place, il n'y a pas de worktree à dire.
        let keeps = |placement| deletion_notice(&Where { bash: true, keeps_work: true, ..w(false, placement) });
        let (goes, stays) = keeps(Some(Placement::Worktree));
        assert!(goes.iter().any(|label| label == "its worktree, once all its work is on a branch"));
        assert!(stays.iter().any(|label| label == "otherwise its worktree: /wt lists it"));
        let (goes, stays) = keeps(Some(Placement::Folder));
        assert!(!goes.iter().chain(&stays).any(|label| label.contains("worktree")));
        let (goes, stays) = deletion_notice(&w(false, Some(Placement::Worktree)));
        assert!(goes.iter().any(|label| label == "its worktree, including changes you haven’t applied to the project"));
        assert!(stays.iter().any(|label| label == "the project, its branches, and changes already applied"));
    }

    // « le texte de suppression ne promet l'usage conservé que si le harness lit `harness_usage_summary` »
    #[test]
    fn usage_promise() {
        let usage = |kept| {
            deletion_notice(&Where { placement: Some(Placement::Worktree), usage_kept: kept, ..Default::default() }).1.join(",").contains("Usage")
        };
        assert!(usage(true));
        assert!(!usage(false));
    }

    // « AC-2.1 : la recherche (sans accents ni casse) et le filtre par projet réduisent la liste »
    #[test]
    fn search_and_filter_reduce_list() {
        let tasks = [view(A, "C:/Projets/inser"), view(B, &format!("C:/data/sessions/{B}"))];
        let mut catalog = Catalog::new();
        catalog.insert(A.into(), crate::catalog::CatalogEntry { title: Some("Réglage du Filtre".into()), ..Default::default() });
        let title = |id: &str| if id == A { "Réglage du Filtre".to_string() } else { id.to_string() };
        let ids = |q: &str, f: &[&str]| list_ids(&tasks, |_| None, &catalog, q, &v(f), title, |_| None);
        assert_eq!(ids("REGLAGE filtre", &[]), v(&[A]));
        assert!(ids("introuvable", &[]).is_empty());
        assert_eq!(ids("", &[""]), v(&[B]));
        assert_eq!(ids("", &["", "c:/projets/inser"]), v(&[B, A]));
        assert!(ids("", &["c:/ailleurs"]).is_empty());
        assert_eq!(empty_text(true, false, true), Some("No sessions found."));
        assert_eq!(empty_text(true, false, false), Some("No sessions in this project."));
        assert_eq!(empty_text(false, false, false), None);
        assert!(empty_text(false, true, false).is_some_and(|t| t.contains("archived")));
        // Épinglée, A passe devant B, plus récente.
        let pinned = set_pinned(&catalog, A, true);
        assert_eq!(list_ids(&tasks, |_| None, &pinned, "", &[], title, |_| None), v(&[A, B]));
    }

    // « AC-2.2 : Ctrl+clic et Maj+clic sélectionnent sans ouvrir ; Échap vide la sélection ; un clic simple ouvre »
    #[test]
    fn ctrl_and_shift_click() {
        let ids = v(&[C, B, A]);
        let mut s = Selection::default();
        let ctrl = Mods { ctrl: true, ..Default::default() };
        let shift = Mods { shift: true, ..Default::default() };
        assert_eq!(s.pick(&ids, C, ctrl, None), Pick::Selected);
        s.pick(&ids, A, shift, None);
        assert_eq!(s.of(&ids), v(&[C, B, A]));
        s.pick(&ids, B, ctrl, None);
        assert_eq!(s.of(&ids), v(&[C, A]));
        s.clear();
        assert!(s.of(&ids).is_empty());
        // Au clavier : Ctrl+Espace, puis Maj+↑ étend.
        s.pick(&ids, A, ctrl, None);
        let to = &ids[reach("ArrowUp", 2, 3).unwrap()];
        s.extend(&ids, A, to);
        assert_eq!(s.of(&ids), v(&[B, A]));
        assert_eq!(s.pick(&ids, C, Mods::default(), None), Pick::Open { id: C.into(), beside: false });
        assert!(s.of(&ids).is_empty());
    }

    // « AC-2.2 : le menu d'une sélection agit sur « N sessions » »
    #[test]
    fn selection_menu_entries() {
        let items = selection_menu(3, false, false, 1);
        assert_eq!(menu_labels(&items), ["3 sessions", "Pin", "Mark as unread", "—", "Archive", "Delete 3 sessions…"]);
        assert_eq!(by_shortcut(&items, 'p'), Some(&MenuAction::Pin(true)));
        assert_eq!(disabled_title(find(&items, "Archive")), (false, Some("1 session needs a decision and will stay visible".into())));
        let all = selection_menu(2, true, true, 2);
        assert_eq!(disabled_title(find(&all, "Archive")), (true, Some("Respond to the pending requests first".into())));
        assert_eq!(disabled_title(find(&all, "Mark")), (true, Some("Already unread".into())));
    }

    // « Maj+A, Ctrl+A et Maj+Fin sélectionnent »
    #[test]
    fn select_all_and_end() {
        let ids = v(&[B, A]);
        let mut s = Selection::default();
        s.select_all(&ids);
        assert_eq!(s.of(&ids), ids);
        assert!(s.many(&ids));
        s.clear();
        s.extend(&ids, B, &ids[reach("End", 0, 2).unwrap()]);
        assert_eq!(s.of(&ids), ids);
        assert_eq!(delete_heading(B), format!("Delete “{B}”?"));
    }

    // « Maj+clic part de la session ouverte, même si la carte cliquée prend le focus d'abord »
    #[test]
    fn shift_click_from_opened() {
        let ids = v(&[C, B, A]);
        let shift = Mods { shift: true, ..Default::default() };
        let mut s = Selection::default();
        s.pick(&ids, C, shift, Some(A));
        assert_eq!(s.of(&ids), v(&[C, B, A]));
        s.pick(&ids, B, shift, Some(A));
        assert_eq!(s.of(&ids), v(&[B, A]));
        // Sélection vidée : l'ancien point de départ est oublié, la session ouverte le redevient.
        s.clear();
        s.pick(&ids, C, shift, Some(A));
        assert_eq!(s.of(&ids), v(&[C, B, A]));
    }

    #[test]
    fn range_selection_rules() {
        let ids = v(&[C, B, A]);
        assert_eq!(range_selection(&ids, Some(C), A, &[]), ids);
        assert_eq!(range_selection(&ids, Some("absent"), B, &[]), v(&[B]));
        assert_eq!(range_selection(&ids, Some(B), A, &v(&[C])), ids);
        assert_eq!(range_selection(&ids, None, "absent", &v(&[C])), v(&[C]));
    }
}
