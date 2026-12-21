//! Modèle pur du mode Editor (stores/workspace.ts) : onglets, groupes d'éditeurs et leur
//! disposition, dossiers. Aucune dépendance à GPUI : les opérations de groupe rendent
//! les effets à appliquer aux vues d'éditeur (`ViewOp`), le store les exécute.

use std::collections::{BTreeMap, HashMap, HashSet};

use inser_ui::workspace::{FileKey, FolderStatus, LOCAL_MACHINE, RemoteTag};

use crate::layout::tree::{
    Edge, LayoutNode, Rect, can_split, group_ids, neighbor, remove_group, single, split_group,
};
use crate::paths::{base_name, is_inside, rebase_path, root_of, same_file, MachinePath};

pub use crate::layout::tree::GroupId;

/// Côté d'un onglet de diff : `Index` (HEAD ↔ index) ou `Worktree` (index ↔ disque).
/// `Disk` : « Comparer » d'un avis de conflit (version du disque ↔ texte non enregistré,
/// capturés en mémoire) ; distinct des diffs Git, jamais enregistré dans la session.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum DiffSide {
    Index,
    Worktree,
    Disk,
}

impl DiffSide {
    pub fn as_str(self) -> &'static str {
        match self {
            DiffSide::Index => "index",
            DiffSide::Worktree => "worktree",
            DiffSide::Disk => "disk",
        }
    }
    /// `Disk` n'est jamais relu : une comparaison capturée ne se restaure pas.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "index" => Some(DiffSide::Index),
            "worktree" => Some(DiffSide::Worktree),
            _ => None,
        }
    }
}

/// Identité d'un onglet : le fichier, son diff (d'un côté), ou son aperçu.
/// Seul un onglet de fichier a un tampon.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum TabKey {
    File(FileKey),
    Diff(DiffSide, FileKey),
    Preview(FileKey),
}

/// Sorte d'onglet, pour `find_tab`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabKind {
    File,
    Diff(DiffSide),
    Preview,
}

impl TabKey {
    /// Fichier de l'onglet : comparé pour un diff, montré pour un aperçu.
    pub fn file(&self) -> &FileKey {
        match self {
            TabKey::File(f) | TabKey::Diff(_, f) | TabKey::Preview(f) => f,
        }
    }
    pub fn kind(&self) -> TabKind {
        match self {
            TabKey::File(_) => TabKind::File,
            TabKey::Diff(s, _) => TabKind::Diff(*s),
            TabKey::Preview(_) => TabKind::Preview,
        }
    }
    pub fn is_file(&self) -> bool {
        matches!(self, TabKey::File(_))
    }
    pub fn with_kind(kind: TabKind, file: FileKey) -> Self {
        match kind {
            TabKind::File => TabKey::File(file),
            TabKind::Diff(s) => TabKey::Diff(s, file),
            TabKind::Preview => TabKey::Preview(file),
        }
    }
    /// Identifiant stable pour les `ElementId` (unique par onglet).
    pub fn id_string(&self) -> String {
        let f = self.file();
        match self {
            TabKey::File(_) => format!("{}\u{0}{}", f.machine, f.path),
            TabKey::Diff(s, _) => format!("diff:{}:{}\u{0}{}", s.as_str(), f.machine, f.path),
            TabKey::Preview(_) => format!("preview:{}\u{0}{}", f.machine, f.path),
        }
    }
}

/// Version d'un fichier montrée d'un côté d'un diff.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiffSource {
    Head(String),
    Index(String),
    /// Fichier sur le disque.
    File,
    Empty,
    /// Capture de « Comparer », gardée par le store (numéro de capture, sans contenu) :
    /// à gauche la version du disque signalée, à droite le texte non enregistré.
    Capture(u64),
}

/// Diff ouvert dans un onglet : `original` à gauche, `modified` à droite.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffSpec {
    pub file: FileKey,
    /// Racine du dépôt, sur la machine de `file`.
    pub repo: String,
    pub original: DiffSource,
    pub modified: DiffSource,
    /// Libellé court des deux côtés, ex. « HEAD ↔ index ».
    pub label: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Eol {
    #[default]
    Lf,
    Crlf,
}

impl Eol {
    pub fn of(text: &str) -> Self {
        if text.contains("\r\n") { Eol::Crlf } else { Eol::Lf }
    }
}

/// État d'un onglet ouvert, partagé par tous les groupes qui l'affichent.
#[derive(Clone, Debug, PartialEq)]
pub struct Tab {
    pub key: TabKey,
    /// Chemin affiché (celui du fichier comparé ou prévisualisé).
    pub path: String,
    pub name: String,
    pub dirty: bool,
    pub eol: Eol,
    pub diff: Option<DiffSpec>,
}

impl Tab {
    pub fn new(key: TabKey) -> Self {
        let path = key.file().path.clone();
        let name = base_name(&path).to_string();
        Self { key, path, name, dirty: false, eol: Eol::Lf, diff: None }
    }
    pub fn file(&self) -> &FileKey {
        self.key.file()
    }
    pub fn is_file_tab(&self) -> bool {
        self.key.is_file()
    }
    pub fn is_preview(&self) -> bool {
        matches!(self.key, TabKey::Preview(_))
    }
}

/// Onglets d'un groupe, dans l'ordre, et son onglet actif.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Group {
    pub tabs: Vec<TabKey>,
    pub active: Option<TabKey>,
}

/// Cible d'un déplacement d'onglet : position dans la barre d'un groupe (avant retrait
/// de l'onglet s'il y est déjà), bord d'un groupe, ou centre (fin des onglets).
#[derive(Clone, Debug, PartialEq)]
pub enum TabDestination {
    Index(GroupId, usize),
    Edge(GroupId, Edge),
    Center(GroupId),
}

impl TabDestination {
    pub fn group(&self) -> GroupId {
        match self {
            TabDestination::Index(g, _) | TabDestination::Edge(g, _) | TabDestination::Center(g) => *g,
        }
    }
}

/// Effet d'une opération de groupe sur les vues d'éditeur (un `EditorState` par fichier
/// et par groupe qui l'affiche).
#[derive(Clone, Debug, PartialEq)]
pub enum ViewOp {
    /// La vue du groupe est retirée ; le fichier reste ouvert ailleurs.
    Drop(GroupId, TabKey),
    /// Dernière vue fermée : le tampon du fichier est libéré.
    Release(TabKey),
    /// La vue passe d'un groupe à l'autre avec son état (ou rejoint celle qui y est).
    Move { from: GroupId, to: GroupId, key: TabKey },
}

/// Groupe unique et vide d'un workspace qui s'ouvre.
pub const FIRST_GROUP: GroupId = 1;

/// `group` sans l'onglet `key` ; l'onglet actif retiré cède la place à son voisin.
pub fn without_tab(group: &Group, key: &TabKey) -> Group {
    let Some(index) = group.tabs.iter().position(|k| k == key) else { return group.clone() };
    let tabs: Vec<TabKey> = group.tabs.iter().filter(|k| *k != key).cloned().collect();
    let active = if group.active.as_ref() == Some(key) {
        tabs.get(index.min(tabs.len().saturating_sub(1))).cloned()
    } else {
        group.active.clone()
    };
    Group { tabs, active }
}

/// `group` avec l'onglet `key` : inséré à `index` (fin si `None`), ou déplacé à
/// `index` s'il y est déjà. Activé si `activate`, ou si le groupe n'avait pas d'actif.
pub fn with_tab(group: &Group, key: &TabKey, index: Option<usize>, activate: bool) -> Group {
    let mut tabs = group.tabs.clone();
    if !tabs.contains(key) || index.is_some() {
        tabs.retain(|k| k != key);
        let at = index.map(|i| i.min(tabs.len())).unwrap_or(tabs.len());
        tabs.insert(at, key.clone());
    }
    let active = if activate || group.active.is_none() { Some(key.clone()) } else { group.active.clone() };
    Group { tabs, active }
}

/// Onglet déjà ouvert pour `file` de la sorte `kind` : même clé, sinon même sorte et
/// même fichier à la casse près (deux racines imbriquées de casse différente).
pub fn find_tab<'a>(tabs: impl IntoIterator<Item = &'a Tab> + Clone, file: &FileKey, kind: TabKind) -> Option<&'a Tab> {
    let key = TabKey::with_kind(kind, file.clone());
    tabs.clone()
        .into_iter()
        .find(|t| t.key == key)
        .or_else(|| tabs.into_iter().find(|t| t.key.kind() == kind && same_file(t.file(), file)))
}

/// Groupes, disposition et focus : ce que changent les opérations de groupe.
#[derive(Clone, Debug, PartialEq)]
pub struct Groups {
    /// Fichiers (et diffs, aperçus) ouverts dans au moins un groupe.
    pub files: HashMap<TabKey, Tab>,
    pub groups: BTreeMap<GroupId, Group>,
    /// Toujours au moins un groupe.
    pub layout: LayoutNode,
    /// Groupe qui a le focus : les ouvertures s'y font.
    pub active: GroupId,
}

impl Default for Groups {
    fn default() -> Self {
        Self {
            files: HashMap::new(),
            groups: BTreeMap::from([(FIRST_GROUP, Group::default())]),
            layout: single(FIRST_GROUP),
            active: FIRST_GROUP,
        }
    }
}

impl Groups {
    pub fn active_tab(&self) -> Option<&TabKey> {
        self.groups.get(&self.active)?.active.as_ref()
    }

    pub fn active_tab_info(&self) -> Option<&Tab> {
        self.files.get(self.active_tab()?)
    }

    /// Onglets du groupe `id`, dans l'ordre.
    pub fn group_tabs(&self, id: GroupId) -> Vec<&Tab> {
        self.groups.get(&id).map(|g| g.tabs.iter().filter_map(|k| self.files.get(k)).collect()).unwrap_or_default()
    }

    /// Tous les onglets ouverts, sans doublon, dans l'ordre de la disposition.
    pub fn tabs_of(&self) -> Vec<&Tab> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for id in group_ids(&self.layout) {
            for key in self.groups.get(&id).map(|g| g.tabs.as_slice()).unwrap_or(&[]) {
                if let Some(t) = self.files.get(key)
                    && seen.insert(key.clone())
                {
                    out.push(t);
                }
            }
        }
        out
    }

    pub fn is_open(&self, key: &TabKey) -> bool {
        self.files.contains_key(key)
    }

    /// Groupes qui affichent l'onglet `key`, dans l'ordre de la disposition.
    pub fn views_of(&self, key: &TabKey) -> Vec<GroupId> {
        group_ids(&self.layout).into_iter().filter(|id| self.groups.get(id).is_some_and(|g| g.tabs.contains(key))).collect()
    }

    /// Onglet déjà ouvert pour `file`.
    pub fn find(&self, file: &FileKey, kind: TabKind) -> Option<TabKey> {
        find_tab(self.tabs_of(), file, kind).map(|t| t.key.clone())
    }

    fn next_group_id(&self) -> GroupId {
        self.groups.keys().max().copied().unwrap_or(0) + 1
    }

    /// Retire les groupes `ids` vides, jamais le dernier ; un groupe actif retiré passe le
    /// focus à son voisin dans l'ordre de la disposition.
    pub fn prune_groups(&mut self, ids: &[GroupId]) {
        for &id in ids {
            if self.groups.get(&id).is_none_or(|g| !g.tabs.is_empty()) || self.groups.len() <= 1 {
                continue;
            }
            let Some(next) = remove_group(&self.layout, id) else { continue };
            let order = group_ids(&self.layout);
            self.groups.remove(&id);
            if self.active == id {
                let i = order.iter().position(|g| *g == id).unwrap_or(0);
                self.active = i
                    .checked_sub(1)
                    .and_then(|j| order.get(j))
                    .or_else(|| order.get(i + 1))
                    .copied()
                    .or_else(|| group_ids(&next).first().copied())
                    .unwrap_or(FIRST_GROUP);
            }
            self.layout = next;
        }
    }

    /// Ajoute l'onglet `key` (déjà dans `files`) au groupe `group` (le groupe actif s'il
    /// n'existe plus). Rend le groupe choisi.
    pub fn add_to_group(&mut self, group: GroupId, key: &TabKey, activate: bool, index: Option<usize>) -> GroupId {
        let id = if self.groups.contains_key(&group) { group } else { self.active };
        let g = self.groups.get(&id).cloned().unwrap_or_default();
        self.groups.insert(id, with_tab(&g, key, index, activate));
        id
    }

    /// Ferme des vues sans confirmation : la vue d'un fichier affiché ailleurs est
    /// seulement retirée, la dernière libère le fichier. Rend les effets et les onglets
    /// fermés. Les groupes vidés disparaissent (sauf le dernier) si `prune`.
    pub fn close_views(&mut self, views: &[(GroupId, TabKey)], prune: bool) -> (Vec<ViewOp>, Vec<TabKey>) {
        let mut ops = Vec::new();
        let mut gone = Vec::new();
        let mut emptied = Vec::new();
        for (group, key) in views {
            let Some(g) = self.groups.get(group) else { continue };
            if !g.tabs.contains(key) {
                continue;
            }
            let next = without_tab(g, key);
            if next.tabs.is_empty() {
                emptied.push(*group);
            }
            self.groups.insert(*group, next);
            if self.groups.values().any(|o| o.tabs.contains(key)) {
                if key.is_file() {
                    ops.push(ViewOp::Drop(*group, key.clone()));
                }
                continue;
            }
            if key.is_file() {
                ops.push(ViewOp::Release(key.clone()));
            }
            self.files.remove(key);
            gone.push(key.clone());
        }
        if prune {
            self.prune_groups(&emptied);
        }
        (ops, gone)
    }

    /// Vues des onglets `keys`, dans tous les groupes.
    pub fn views_of_keys(&self, keys: &HashSet<TabKey>) -> Vec<(GroupId, TabKey)> {
        let mut out = Vec::new();
        for (id, g) in &self.groups {
            for key in &g.tabs {
                if keys.contains(key) {
                    out.push((*id, key.clone()));
                }
            }
        }
        out
    }

    /// Active l'onglet `key` du groupe `group`, qui reçoit le focus.
    pub fn activate(&mut self, group: GroupId, key: &TabKey) -> bool {
        let Some(g) = self.groups.get_mut(&group) else { return false };
        if !g.tabs.contains(key) {
            return false;
        }
        g.active = Some(key.clone());
        self.focus_group(group);
        true
    }

    pub fn focus_group(&mut self, id: GroupId) {
        if self.groups.contains_key(&id) {
            self.active = id;
        }
    }

    /// Onglet suivant (1) ou précédent (-1) du groupe actif, en boucle.
    pub fn cycle_tab(&mut self, step: isize) {
        let Some(g) = self.groups.get(&self.active) else { return };
        let n = g.tabs.len();
        if n < 2 {
            return;
        }
        let index = g.active.as_ref().and_then(|a| g.tabs.iter().position(|k| k == a)).map(|i| i as isize).unwrap_or(-1);
        let next = g.tabs[((index + step).rem_euclid(n as isize)) as usize].clone();
        let active = self.active;
        self.activate(active, &next);
    }

    /// Nouveau groupe du côté `edge` de `id`, ouvert sur son onglet actif, qui reçoit le
    /// focus. `b` : place de l'éditeur, pour refuser une division sous la taille minimale.
    pub fn split(&mut self, id: GroupId, edge: Edge, b: Option<Rect>) -> Option<GroupId> {
        let g = self.groups.get(&id)?;
        if b.is_some_and(|b| !can_split(&self.layout, id, edge, b)) {
            return None;
        }
        let fresh = self.next_group_id();
        let tabs = g.active.iter().cloned().collect();
        let active = g.active.clone();
        self.groups.insert(fresh, Group { tabs, active });
        self.layout = split_group(&self.layout, id, edge, fresh);
        self.active = fresh;
        Some(fresh)
    }

    /// Déplace (ou copie) l'onglet `key` du groupe `from`. Le groupe source vidé disparaît.
    pub fn move_tab(&mut self, from: GroupId, key: &TabKey, to: &TabDestination, copy: bool) -> Vec<ViewOp> {
        let mut ops = Vec::new();
        let Some(source) = self.groups.get(&from).cloned() else { return ops };
        let Some(dest) = self.groups.get(&to.group()).cloned() else { return ops };
        if !source.tabs.contains(key) {
            return ops;
        }
        let mut target = to.group();
        match to {
            TabDestination::Edge(group, edge) => {
                // Un onglet seul ne se sépare pas de son propre groupe.
                if *group == from && !copy && source.tabs.len() == 1 {
                    return ops;
                }
                target = self.next_group_id();
                self.layout = split_group(&self.layout, *group, *edge, target);
                self.groups.insert(target, Group { tabs: vec![key.clone()], active: Some(key.clone()) });
            }
            _ if to.group() == from => {
                // Réordonnement : l'index visé compte l'onglet à sa place d'origine.
                if let TabDestination::Index(_, index) = to {
                    let old = source.tabs.iter().position(|k| k == key).unwrap_or(0);
                    let at = if *index > old { index - 1 } else { *index };
                    self.groups.insert(from, with_tab(&source, key, Some(at), true));
                }
                self.activate(from, key);
                return ops;
            }
            TabDestination::Index(_, index) => {
                let at = match dest.tabs.iter().position(|k| k == key) {
                    Some(old) if *index > old => index - 1,
                    _ => *index,
                };
                self.groups.insert(target, with_tab(&dest, key, Some(at), true));
            }
            TabDestination::Center(_) => {
                self.groups.insert(target, with_tab(&dest, key, None, true));
            }
        }
        let mut emptied = Vec::new();
        if !copy {
            let g = without_tab(&self.groups[&from], key);
            if g.tabs.is_empty() {
                emptied.push(from);
            }
            self.groups.insert(from, g);
            if key.is_file() {
                ops.push(ViewOp::Move { from, to: target, key: key.clone() });
            }
        }
        self.active = target;
        self.prune_groups(&emptied);
        ops
    }

    /// Déplace le groupe `id` du côté `edge` de `target`.
    pub fn move_group(&mut self, id: GroupId, target: GroupId, edge: Edge) {
        if !self.groups.contains_key(&id) || !self.groups.contains_key(&target) {
            return;
        }
        self.layout = crate::layout::tree::move_group(&self.layout, id, target, edge);
        self.focus_group(id);
    }

    /// Les onglets de `id` rejoignent `into`, sans doublon ; `id` disparaît.
    pub fn merge_group(&mut self, id: GroupId, into: GroupId) -> Vec<ViewOp> {
        let mut ops = Vec::new();
        if id == into {
            return ops;
        }
        let (Some(source), Some(dest)) = (self.groups.get(&id).cloned(), self.groups.get(&into).cloned()) else {
            return ops;
        };
        let mut merged = dest;
        for key in &source.tabs {
            merged = with_tab(&merged, key, None, false);
        }
        if let Some(a) = &source.active {
            merged = with_tab(&merged, a, None, true);
        }
        for key in source.tabs.iter().filter(|k| k.is_file()) {
            ops.push(ViewOp::Move { from: id, to: into, key: key.clone() });
        }
        self.groups.insert(into, merged);
        self.groups.insert(id, Group::default());
        self.active = into;
        self.prune_groups(&[id]);
        ops
    }

    /// Retire les groupes sans onglet ni onglet en attente (`waiting`), jamais le dernier.
    pub fn prune_empty_groups(&mut self, waiting: &HashSet<GroupId>) {
        let empty: Vec<GroupId> = group_ids(&self.layout)
            .into_iter()
            .filter(|id| self.groups.get(id).is_none_or(|g| g.tabs.is_empty()) && !waiting.contains(id))
            .collect();
        self.prune_groups(&empty);
    }

    /// Onglet actif vers le groupe voisin dans `direction`, créé s'il n'y en a pas.
    pub fn move_active_tab(&mut self, direction: Edge, b: Rect) -> Vec<ViewOp> {
        let Some(key) = self.active_tab().cloned() else { return Vec::new() };
        if let Some(next) = neighbor(&self.layout, self.active, direction, b) {
            return self.move_tab(self.active, &key, &TabDestination::Center(next), false);
        }
        // Pas de voisin : un groupe est créé de ce côté, s'il reste un onglet ici.
        let count = self.groups.get(&self.active).map(|g| g.tabs.len()).unwrap_or(0);
        if count < 2 || !can_split(&self.layout, self.active, direction, b) {
            return Vec::new();
        }
        self.move_tab(self.active, &key, &TabDestination::Edge(self.active, direction), false)
    }

    /// Ouvre (ou réactive) l'aperçu de `file` : ici (groupe actif), ou à côté (groupe qui
    /// l'affiche, voisin de droite, sinon nouveau groupe à droite) en gardant le focus.
    /// Rend le groupe qui l'a reçu.
    pub fn open_preview(&mut self, file: &FileKey, side: bool, b: Option<Rect>) -> GroupId {
        let key = self.find(file, TabKind::Preview).unwrap_or_else(|| TabKey::Preview(file.clone()));
        self.files.entry(key.clone()).or_insert_with(|| Tab::new(key.clone()));
        let source = self.active;
        if !side {
            self.add_to_group(source, &key, true, None);
            return source;
        }
        let mut target = self.views_of(&key).into_iter().find(|id| *id != source);
        if target.is_none() {
            target = neighbor(&self.layout, source, Edge::Right, b.unwrap_or(FALLBACK_BOX));
        }
        let target = match target {
            Some(t) => t,
            None => {
                if b.is_some_and(|b| !can_split(&self.layout, source, Edge::Right, b)) {
                    self.add_to_group(source, &key, true, None);
                    return source;
                }
                let t = self.next_group_id();
                self.layout = split_group(&self.layout, source, Edge::Right, t);
                self.groups.insert(t, Group::default());
                t
            }
        };
        let g = self.groups.get(&target).cloned().unwrap_or_default();
        self.groups.insert(target, with_tab(&g, &key, None, true));
        // Aperçu ouvert jusque-là dans la source : il passe à droite.
        let mut emptied = Vec::new();
        if let Some(s) = self.groups.get(&source)
            && s.tabs.contains(&key)
        {
            let next = without_tab(s, &key);
            if next.tabs.is_empty() {
                emptied.push(source);
            }
            self.groups.insert(source, next);
        }
        self.active = source;
        self.prune_groups(&emptied);
        target
    }

    /// Disposition restaurée : groupes vides créés pour chaque id de `layout`, `active`
    /// reçoit le focus ; les onglets d'un groupe absent passent au groupe actif.
    pub fn restore_groups(&mut self, layout: LayoutNode, active: GroupId) -> Vec<ViewOp> {
        let ids = group_ids(&layout);
        let mut groups: BTreeMap<GroupId, Group> =
            ids.iter().map(|id| (*id, self.groups.get(id).cloned().unwrap_or_default())).collect();
        let active = if ids.contains(&active) { active } else { ids.first().copied().unwrap_or(FIRST_GROUP) };
        let mut ops = Vec::new();
        for (id, g) in &self.groups {
            if groups.contains_key(id) {
                continue;
            }
            for key in &g.tabs {
                let a = groups.get(&active).cloned().unwrap_or_default();
                groups.insert(active, with_tab(&a, key, None, false));
                if key.is_file() {
                    ops.push(ViewOp::Move { from: *id, to: active, key: key.clone() });
                }
            }
        }
        self.groups = groups;
        self.layout = layout;
        self.active = active;
        ops
    }

    /// Range les onglets d'un groupe : `keys` d'abord, dans cet ordre, puis les autres.
    pub fn reorder_tabs(&mut self, keys: &[TabKey], group: GroupId) {
        let Some(g) = self.groups.get_mut(&group) else { return };
        g.tabs = order_keys(&g.tabs, keys);
    }
}

/// Place de repli pour trouver un groupe voisin sans mesure de l'éditeur.
pub const FALLBACK_BOX: Rect = Rect { x: 0.0, y: 0.0, width: 1600.0, height: 900.0 };

/// Range `keys` : celles de `order` d'abord, dans cet ordre, puis les autres.
pub fn order_keys<K: Clone + PartialEq>(keys: &[K], order: &[K]) -> Vec<K> {
    let rank = |k: &K| order.iter().position(|o| o == k);
    let mut known: Vec<&K> = keys.iter().filter(|k| rank(k).is_some()).collect();
    known.sort_by_key(|k| rank(k));
    known.into_iter().cloned().chain(keys.iter().filter(|k| rank(k).is_none()).cloned()).collect()
}

// --- Dossiers ----------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FolderKind {
    Local,
    Ssh,
}

/// Racine du workspace. `id` : celui de la base, ou local (négatif) tant que le
/// workspace n'est pas enregistré.
#[derive(Clone, Debug, PartialEq)]
pub struct Folder {
    pub id: i64,
    pub kind: FolderKind,
    pub path: String,
    pub remote: Option<RemoteTag>,
    /// `"local"`, ou clé `ssh:<utilisateur>@<alias>:<port>`.
    pub machine: String,
    pub label: String,
    pub status: FolderStatus,
    /// Raison d'un état hors ligne ou introuvable.
    pub error: Option<String>,
}

impl MachinePath for Folder {
    fn machine(&self) -> &str {
        &self.machine
    }
    fn root_path(&self) -> &str {
        &self.path
    }
}

impl Folder {
    pub fn key(&self) -> FileKey {
        FileKey { machine: self.machine.clone(), path: self.path.clone() }
    }

    /// Forme du contrat `inser_ui::workspace::Folder`.
    pub fn to_contract(&self) -> inser_ui::workspace::Folder {
        inser_ui::workspace::Folder {
            id: self.id as u64,
            root: self.key(),
            name: self.label.clone(),
            status: self.status,
            remote: self.remote.clone(),
            error: self.error.clone(),
        }
    }
}

/// Dossier à ouvrir ou ajouter. `machine` d'un dossier SSH : celle d'une connexion
/// déjà rattachée ; sinon déduite de `remote`.
#[derive(Clone, Debug, PartialEq)]
pub enum FolderSpec {
    Local { path: String },
    Ssh { path: String, remote: RemoteTag, machine: Option<String> },
}

impl FolderSpec {
    pub fn path(&self) -> &str {
        match self {
            FolderSpec::Local { path } | FolderSpec::Ssh { path, .. } => path,
        }
    }
}

/// Libellé d'un hôte : l'alias, sinon `utilisateur@hôte`.
pub fn remote_label(remote: &RemoteTag) -> String {
    if remote.alias.contains('@') || remote.alias == remote.host {
        format!("{}@{}", remote.user, remote.host)
    } else {
        remote.alias.clone()
    }
}

/// Clé de la machine d'un hôte, même formule que `machine_key` côté Rust.
pub fn ssh_machine_key(remote: &RemoteTag) -> String {
    format!("ssh:{}@{}:{}", remote.user, remote.alias, remote.port)
}

fn label_of(path: &str) -> String {
    let b = base_name(path);
    if b.is_empty() { path.to_string() } else { b.to_string() }
}

/// Dossier d'une spécification, avec un id local.
pub fn make_folder(spec: &FolderSpec, id: i64) -> Folder {
    match spec {
        FolderSpec::Local { path } => Folder {
            id,
            kind: FolderKind::Local,
            path: path.clone(),
            remote: None,
            machine: LOCAL_MACHINE.into(),
            label: label_of(path),
            status: FolderStatus::Mounting,
            error: None,
        },
        FolderSpec::Ssh { path, remote, machine } => Folder {
            id,
            kind: FolderKind::Ssh,
            path: path.clone(),
            machine: machine.clone().unwrap_or_else(|| ssh_machine_key(remote)),
            remote: Some(remote.clone()),
            label: label_of(path),
            status: FolderStatus::Mounting,
            error: None,
        },
    }
}

/// Dossier d'une ligne de la base.
pub fn folder_from_row(row: &inser_core::store::FolderRow) -> Folder {
    use inser_core::store::FolderSpec as S;
    match &row.spec {
        S::Local { path } => make_folder(&FolderSpec::Local { path: path.clone() }, row.id),
        S::Ssh { alias, user, host, port, path } => make_folder(
            &FolderSpec::Ssh {
                path: path.clone(),
                remote: RemoteTag { alias: alias.clone(), user: user.clone(), host: host.clone(), port: *port },
                machine: None,
            },
            row.id,
        ),
    }
}

/// Forme enregistrée d'un dossier (aucun secret).
pub fn stored_folder(kind: FolderKind, path: &str, remote: Option<&RemoteTag>) -> inser_core::store::FolderSpec {
    use inser_core::store::FolderSpec as S;
    match (kind, remote) {
        (FolderKind::Ssh, Some(r)) => S::Ssh {
            alias: r.alias.clone(),
            user: r.user.clone(),
            host: r.host.clone(),
            port: r.port,
            path: path.to_string(),
        },
        _ => S::Local { path: path.to_string() },
    }
}

pub fn spec_to_stored(spec: &FolderSpec) -> inser_core::store::FolderSpec {
    match spec {
        FolderSpec::Local { path } => stored_folder(FolderKind::Local, path, None),
        FolderSpec::Ssh { path, remote, .. } => stored_folder(FolderKind::Ssh, path, Some(remote)),
    }
}

/// Ids à remplacer après une écriture de la liste des dossiers : `sent` sont les ids
/// envoyés, `rows` ceux rendus (même ordre), `now` les ids actuels.
pub fn folder_id_changes(sent: &[i64], rows: &[i64], now: &[i64]) -> BTreeMap<i64, i64> {
    let alive: HashSet<i64> = now.iter().copied().collect();
    let mut out = BTreeMap::new();
    for (i, f) in sent.iter().enumerate() {
        if let Some(row) = rows.get(i)
            && row != f
            && alive.contains(f)
            && !alive.contains(row)
        {
            out.insert(*f, *row);
        }
    }
    out
}

// --- Onglets en attente --------------------------------------------------------------

/// Position du curseur, à partir de 1.
pub type Cursor = inser_ui::workspace::Cursor;

/// Diff d'un onglet en attente.
#[derive(Clone, Debug, PartialEq)]
pub struct PendingDiff {
    pub side: DiffSide,
    pub repo: String,
    pub original: DiffSource,
    pub modified: DiffSource,
    pub label: String,
}

/// Onglet en attente d'un dossier non monté ; chemin sur la machine du dossier.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct PendingTab {
    pub path: String,
    pub cursor: Option<Cursor>,
    pub diff: Option<PendingDiff>,
    pub preview: bool,
    /// Modifications non enregistrées à reporter (dossier relocalisé).
    pub text: Option<String>,
    /// Onglet à activer à sa réouverture.
    pub active: bool,
    /// Groupe où le rouvrir (absent ou disparu : le groupe actif).
    pub group: Option<GroupId>,
    /// Position enregistrée dans son groupe.
    pub index: Option<usize>,
}

impl PendingTab {
    /// Sorte et chemin : identité d'un onglet en attente.
    pub fn identity(&self) -> String {
        let sort = match (&self.diff, self.preview) {
            (Some(d), _) => d.side.as_str(),
            (None, true) => "preview",
            _ => "",
        };
        format!("{sort}|{}", self.path)
    }
}

/// Onglets en attente sans le drapeau « actif » de ceux qui reviennent au groupe
/// `group` : l'utilisateur y a activé un onglet, son choix prime.
pub fn without_pending_active(
    pending: &BTreeMap<i64, Vec<PendingTab>>,
    group: GroupId,
    active_group: GroupId,
) -> BTreeMap<i64, Vec<PendingTab>> {
    pending
        .iter()
        .map(|(id, tabs)| {
            let tabs = tabs
                .iter()
                .map(|t| {
                    let mut t = t.clone();
                    if t.active && t.group.unwrap_or(active_group) == group {
                        t.active = false;
                    }
                    t
                })
                .collect();
            (*id, tabs)
        })
        .collect()
}

/// Ordre des onglets après une réouverture : chaque onglet rouvert reprend sa position
/// enregistrée, par ordre croissant ; les autres gardent leur ordre.
pub fn place_restored<K: Clone + PartialEq>(tabs: &[K], placed: &[(K, usize)]) -> Vec<K> {
    let moving: Vec<&K> = placed.iter().map(|p| &p.0).collect();
    let mut out: Vec<K> = tabs.iter().filter(|k| !moving.contains(k)).cloned().collect();
    let mut list: Vec<&(K, usize)> = placed.iter().filter(|p| tabs.contains(&p.0)).collect();
    list.sort_by_key(|p| p.1);
    for (k, index) in list {
        let at = (*index).min(out.len());
        out.insert(at, k.clone());
    }
    out
}

/// Vue d'un onglet ouvert à reporter : l'onglet, son groupe, sa position, s'il est actif.
pub struct OpenView<'a> {
    pub tab: &'a Tab,
    pub group: GroupId,
    pub active: bool,
    pub index: Option<usize>,
}

/// Vues ouvertes d'un dossier relocalisé, en onglets à rouvrir sous le nouvel
/// emplacement : curseur et modifications non enregistrées compris.
pub fn relocated_tabs(
    views: &[OpenView],
    from: &str,
    to: &str,
    buffer_of: impl Fn(&TabKey, GroupId) -> Option<(String, Cursor)>,
) -> Vec<PendingTab> {
    views
        .iter()
        // Une comparaison capturée ne suit pas le dossier : elle se refait depuis l'avis.
        .filter(|v| !matches!(v.tab.key, TabKey::Diff(DiffSide::Disk, _)))
        .map(|v| {
            let t = v.tab;
            let mut out = PendingTab {
                path: rebase_path(&t.file().path, from, to),
                group: Some(v.group),
                index: v.index,
                active: v.active,
                ..Default::default()
            };
            match &t.key {
                TabKey::Preview(_) => out.preview = true,
                TabKey::Diff(side, _) => {
                    if let Some(d) = &t.diff {
                        out.diff = Some(PendingDiff {
                            side: *side,
                            repo: rebase_path(&d.repo, from, to),
                            original: d.original.clone(),
                            modified: d.modified.clone(),
                            label: d.label.clone(),
                        });
                    }
                }
                TabKey::File(_) => {
                    if let Some((text, cursor)) = buffer_of(&t.key, v.group) {
                        out.cursor = Some(cursor);
                        if t.dirty {
                            out.text = Some(text);
                        }
                    }
                }
            }
            out
        })
        .collect()
}

/// Racine (la plus profonde) d'un fichier parmi les dossiers.
pub fn folder_of<'a>(file: &FileKey, folders: &'a [Folder]) -> Option<&'a Folder> {
    root_of(file, folders)
}

/// Même dossier (même machine, même chemin à la casse et au séparateur final près).
pub fn same_folder(a: &Folder, b: &Folder) -> bool {
    same_file(&a.key(), &b.key()) || (a.machine == b.machine && is_inside(&a.path, &b.path) && is_inside(&b.path, &a.path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::tree::{Dir, layout_boxes};

    const BOX: Rect = Rect { x: 0.0, y: 0.0, width: 1600.0, height: 900.0 };

    fn fk(p: &str) -> FileKey {
        FileKey::local(p)
    }
    fn k(p: &str) -> TabKey {
        TabKey::File(fk(p))
    }
    fn main() -> TabKey {
        k("C:\\a\\main.ts")
    }
    fn util() -> TabKey {
        k("C:\\a\\util.ts")
    }
    fn other() -> TabKey {
        k("C:\\a\\other.ts")
    }

    /// Un groupe avec main.ts, util.ts et other.ts (other actif).
    fn three_tabs() -> Groups {
        let mut s = Groups::default();
        for key in [main(), util(), other()] {
            s.files.insert(key.clone(), Tab::new(key.clone()));
            s.add_to_group(1, &key, true, None);
        }
        s
    }
    fn keys(s: &Groups, id: GroupId) -> Vec<TabKey> {
        s.groups.get(&id).map(|g| g.tabs.clone()).unwrap_or_default()
    }
    /// openFile : déjà ouvert, une vue dans le groupe actif.
    fn open(s: &mut Groups, key: &TabKey) {
        s.files.entry(key.clone()).or_insert_with(|| Tab::new(key.clone()));
        let g = s.active;
        s.add_to_group(g, key, true, None);
    }

    #[test]
    fn un_seul_groupe_au_depart_les_ouvertures_vont_au_groupe_actif() {
        let mut s = three_tabs();
        assert_eq!(s.layout, single(1));
        assert_eq!(keys(&s, 1), vec![main(), util(), other()]);
        assert_eq!(s.active_tab(), Some(&other()));
        let right = s.split(1, Edge::Right, None).unwrap();
        open(&mut s, &main());
        assert_eq!(keys(&s, right), vec![other(), main()]);
        assert_eq!(keys(&s, 1), vec![main(), util(), other()]);
        assert_eq!(s.views_of(&main()), vec![1, right]);
        assert_eq!(s.tabs_of().iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), vec!["main.ts", "util.ts", "other.ts"]);
    }

    #[test]
    fn diviser_nouveau_groupe_sur_le_meme_fichier_avec_le_focus() {
        let mut s = three_tabs();
        assert_eq!(s.split(1, Edge::Bottom, Some(BOX)), Some(2));
        assert_eq!(s.layout, LayoutNode::Split { dir: Dir::Column, children: vec![single(1), single(2)], sizes: vec![0.5, 0.5] });
        assert_eq!(s.groups[&2], Group { tabs: vec![other()], active: Some(other()) });
        assert_eq!(s.active, 2);
        assert_eq!(s.split(2, Edge::Right, Some(Rect::new(0.0, 0.0, 400.0, 800.0))), None);
        assert_eq!(s.groups.len(), 2);
    }

    #[test]
    fn fermer_une_vue_puis_la_derniere() {
        let mut s = three_tabs();
        let right = s.split(1, Edge::Right, None).unwrap();
        let (ops, gone) = s.close_views(&[(1, other())], true);
        assert_eq!(ops, vec![ViewOp::Drop(1, other())]);
        assert!(gone.is_empty());
        assert_eq!(keys(&s, 1), vec![main(), util()]);
        let (ops, gone) = s.close_views(&[(right, other())], true);
        assert_eq!(ops, vec![ViewOp::Release(other())]);
        assert_eq!(gone, vec![other()]);
        assert!(!s.is_open(&other()));
    }

    #[test]
    fn groupe_vide_retire_sauf_le_dernier() {
        let mut s = three_tabs();
        let right = s.split(1, Edge::Right, None).unwrap();
        s.close_views(&[(right, other())], true);
        assert!(!s.groups.contains_key(&right));
        assert_eq!(s.layout, single(1));
        assert_eq!(s.active, 1);
        assert_eq!(keys(&s, 1), vec![main(), util(), other()]);
        s.close_views(&[(1, main()), (1, util()), (1, other())], true);
        assert_eq!(s.groups, BTreeMap::from([(1, Group::default())]));
        assert_eq!(s.layout, single(1));
    }

    #[test]
    fn deplacer_vers_la_barre_d_un_autre_groupe() {
        let mut s = three_tabs();
        let right = s.split(1, Edge::Right, None).unwrap();
        open(&mut s, &main());
        s.focus_group(1);
        s.move_tab(1, &util(), &TabDestination::Index(right, 1), false);
        assert_eq!(keys(&s, 1), vec![main(), other()]);
        assert_eq!(keys(&s, right), vec![other(), util(), main()]);
        assert_eq!(s.groups[&right].active, Some(util()));
        assert_eq!(s.active, right);
        s.move_tab(1, &main(), &TabDestination::Index(right, 0), false);
        assert_eq!(keys(&s, right), vec![main(), other(), util()]);
        assert_eq!(keys(&s, 1), vec![other()]);
    }

    #[test]
    fn deplacer_vers_un_bord_puis_le_centre() {
        let mut s = three_tabs();
        let right = s.split(1, Edge::Right, None).unwrap();
        s.move_tab(1, &main(), &TabDestination::Edge(right, Edge::Bottom), false);
        let fresh = s.active;
        assert_eq!(s.groups[&fresh], Group { tabs: vec![main()], active: Some(main()) });
        assert_eq!(
            s.layout,
            LayoutNode::Split {
                dir: Dir::Row,
                sizes: vec![0.5, 0.5],
                children: vec![
                    single(1),
                    LayoutNode::Split { dir: Dir::Column, sizes: vec![0.5, 0.5], children: vec![single(right), single(fresh)] }
                ]
            }
        );
        s.move_tab(1, &util(), &TabDestination::Center(right), false);
        assert_eq!(keys(&s, right), vec![other(), util()]);
        assert_eq!(s.active, right);
    }

    #[test]
    fn copier_avec_ctrl() {
        let mut s = three_tabs();
        let right = s.split(1, Edge::Right, None).unwrap();
        let ops = s.move_tab(1, &main(), &TabDestination::Center(right), true);
        assert!(ops.is_empty());
        assert_eq!(keys(&s, 1), vec![main(), util(), other()]);
        assert_eq!(keys(&s, right), vec![other(), main()]);
        s.move_tab(1, &util(), &TabDestination::Edge(right, Edge::Left), true);
        assert!(keys(&s, 1).contains(&util()));
        assert_eq!(keys(&s, s.active), vec![util()]);
        assert_eq!(s.groups.len(), 3);
    }

    #[test]
    fn reordonner_dans_son_groupe() {
        let mut s = three_tabs();
        s.move_tab(1, &main(), &TabDestination::Index(1, 2), false);
        assert_eq!(keys(&s, 1), vec![util(), main(), other()]);
        s.move_tab(1, &other(), &TabDestination::Index(1, 0), false);
        assert_eq!(keys(&s, 1), vec![other(), util(), main()]);
        assert_eq!(s.active_tab(), Some(&other()));
        s.move_tab(1, &other(), &TabDestination::Edge(1, Edge::Right), false);
        let fresh = s.active;
        assert_ne!(fresh, 1);
        assert_eq!(keys(&s, 1), vec![util(), main()]);
        assert_eq!(keys(&s, fresh), vec![other()]);
        s.move_tab(fresh, &other(), &TabDestination::Edge(fresh, Edge::Left), false);
        assert_eq!(keys(&s, fresh), vec![other()]);
        assert_eq!(s.groups.len(), 2);
    }

    #[test]
    fn source_videe_disparait_la_vue_suit() {
        let mut s = three_tabs();
        s.move_tab(1, &other(), &TabDestination::Edge(1, Edge::Right), false);
        let right = s.active;
        let ops = s.move_tab(right, &other(), &TabDestination::Center(1), false);
        assert_eq!(ops, vec![ViewOp::Move { from: right, to: 1, key: other() }]);
        assert!(!s.groups.contains_key(&right));
        assert_eq!(s.layout, single(1));
        assert_eq!(keys(&s, 1), vec![main(), util(), other()]);
        assert_eq!(s.active, 1);
    }

    #[test]
    fn fusionner_sans_doublon() {
        let mut s = three_tabs();
        let right = s.split(1, Edge::Right, None).unwrap();
        open(&mut s, &main());
        s.close_views(&[(1, main())], true);
        assert_eq!(keys(&s, 1), vec![util(), other()]);
        s.merge_group(right, 1);
        assert_eq!(keys(&s, 1), vec![util(), other(), main()]);
        assert_eq!(s.groups[&1].active, Some(main()));
        assert!(!s.groups.contains_key(&right));
        assert_eq!(s.layout, single(1));
        assert_eq!(s.active, 1);
    }

    #[test]
    fn deplacer_un_groupe() {
        let mut s = three_tabs();
        let b = s.split(1, Edge::Right, None).unwrap();
        let c = s.split(b, Edge::Right, None).unwrap();
        s.move_group(1, c, Edge::Right);
        assert_eq!(group_ids(&s.layout), vec![b, c, 1]);
        assert_eq!(keys(&s, 1), vec![main(), util(), other()]);
        assert_eq!(s.active, 1);
    }

    #[test]
    fn deplacer_l_onglet_actif_vers_le_voisin_ou_un_nouveau_groupe() {
        let mut s = three_tabs();
        s.move_active_tab(Edge::Right, BOX);
        let right = s.active;
        assert_ne!(right, 1);
        assert_eq!(keys(&s, right), vec![other()]);
        assert_eq!(keys(&s, 1), vec![main(), util()]);
        s.move_active_tab(Edge::Right, BOX);
        assert_eq!(keys(&s, right), vec![other()]);
        s.move_active_tab(Edge::Left, BOX);
        assert!(!s.groups.contains_key(&right));
        assert_eq!(keys(&s, 1), vec![main(), util(), other()]);
        assert_eq!(s.active, 1);
    }

    #[test]
    fn cycle_et_rangement_sur_le_groupe_actif() {
        let mut s = three_tabs();
        let right = s.split(1, Edge::Right, None).unwrap();
        open(&mut s, &main());
        s.cycle_tab(1);
        assert_eq!(s.groups[&right].active, Some(other()));
        assert_eq!(s.groups[&1].active, Some(other()));
        s.reorder_tabs(&[main()], right);
        assert_eq!(keys(&s, right), vec![main(), other()]);
    }

    #[test]
    fn restauration_des_groupes() {
        let mut s = three_tabs();
        let layout = LayoutNode::Split { dir: Dir::Row, sizes: vec![0.5, 0.5], children: vec![single(4), single(9)] };
        let ops = s.restore_groups(layout, 4);
        assert_eq!(keys(&s, 4), vec![main(), util(), other()]);
        assert_eq!(keys(&s, 9), Vec::<TabKey>::new());
        assert_eq!(s.active, 4);
        assert_eq!(ops.len(), 3);
        s.prune_empty_groups(&HashSet::new());
        assert_eq!(s.layout, single(4));
    }

    #[test]
    fn apercu_ici_puis_a_droite() {
        let mut s = three_tabs();
        let md = fk("C:\\a\\README.md");
        let g = s.open_preview(&md, false, Some(BOX));
        assert_eq!(g, 1);
        assert_eq!(s.active_tab(), Some(&TabKey::Preview(md.clone())));
        // À droite : nouveau groupe ; l'aperçu quitte la source, qui garde le focus.
        let right = s.open_preview(&md, true, Some(BOX));
        assert_ne!(right, 1);
        assert_eq!(keys(&s, right), vec![TabKey::Preview(md.clone())]);
        assert!(!keys(&s, 1).contains(&TabKey::Preview(md.clone())));
        assert_eq!(s.active, 1);
        // Réutilisé, sans doublon.
        assert_eq!(s.open_preview(&md, true, Some(BOX)), right);
        assert_eq!(s.groups.len(), 2);
        // Sans place : dans le groupe courant.
        let mut t = three_tabs();
        assert_eq!(t.open_preview(&md, true, Some(Rect::new(0.0, 0.0, 300.0, 300.0))), 1);
        let bx = layout_boxes(&s.layout, BOX);
        assert_eq!(bx.len(), 2);
    }

    #[test]
    fn find_tab_a_la_casse_pres() {
        let s = three_tabs();
        assert_eq!(s.find(&fk("c:\\A\\MAIN.ts"), TabKind::File), Some(main()));
        assert_eq!(s.find(&fk("C:\\a\\main.ts"), TabKind::Preview), None);
    }

    #[test]
    fn sans_drapeau_actif_seul_le_groupe_vise() {
        let pending = BTreeMap::from([(
            1,
            vec![
                PendingTab { path: "a".into(), active: true, group: Some(2), ..Default::default() },
                PendingTab { path: "b".into(), active: true, group: Some(3), ..Default::default() },
                PendingTab { path: "c".into(), active: true, ..Default::default() },
            ],
        )]);
        let out = without_pending_active(&pending, 2, 5);
        assert!(!out[&1][0].active && out[&1][1].active && out[&1][2].active);
        let out = without_pending_active(&pending, 5, 5);
        assert!(out[&1][0].active && out[&1][1].active && !out[&1][2].active);
    }

    #[test]
    fn place_restored_reprend_les_positions() {
        let tabs = vec!["a", "b", "x", "y"];
        assert_eq!(place_restored(&tabs, &[("x", 0), ("y", 2)]), vec!["x", "a", "y", "b"]);
        assert_eq!(place_restored(&tabs, &[("y", 9)]), vec!["a", "b", "x", "y"]);
        assert_eq!(place_restored(&tabs, &[("z", 0)]), tabs);
    }

    #[test]
    fn ids_de_dossiers_remplaces() {
        assert_eq!(folder_id_changes(&[-1, -2, 5], &[10, 11, 5], &[-1, 5]), BTreeMap::from([(-1, 10)]));
        assert_eq!(folder_id_changes(&[-1], &[5], &[-1, 5]), BTreeMap::new());
    }

    #[test]
    fn libelles_et_cles_de_machine() {
        let r = RemoteTag { alias: "vps".into(), user: "deploy".into(), host: "1.2.3.4".into(), port: 22 };
        assert_eq!(remote_label(&r), "vps");
        assert_eq!(ssh_machine_key(&r), "ssh:deploy@vps:22");
        let r = RemoteTag { alias: "1.2.3.4".into(), user: "deploy".into(), host: "1.2.3.4".into(), port: 22 };
        assert_eq!(remote_label(&r), "deploy@1.2.3.4");
    }

    #[test]
    fn onglets_relocalises() {
        let mut dirty = Tab::new(k("C:\\old\\a.rs"));
        dirty.dirty = true;
        let preview = Tab::new(TabKey::Preview(fk("C:\\old\\R.md")));
        let mut diff = Tab::new(TabKey::Diff(DiffSide::Index, fk("C:\\old\\b.rs")));
        diff.diff = Some(DiffSpec {
            file: fk("C:\\old\\b.rs"),
            repo: "C:\\old".into(),
            original: DiffSource::Head("b.rs".into()),
            modified: DiffSource::Index("b.rs".into()),
            label: "HEAD ↔ index".into(),
        });
        // Comparaison « Comparer » : capturée en mémoire, elle ne suit pas le dossier.
        let mut compare = Tab::new(TabKey::Diff(DiffSide::Disk, fk("C:\\old\\a.rs")));
        compare.diff = Some(DiffSpec {
            file: fk("C:\\old\\a.rs"),
            repo: String::new(),
            original: DiffSource::Capture(7),
            modified: DiffSource::Capture(7),
            label: "disk ↔ unsaved".into(),
        });
        let views = [
            OpenView { tab: &dirty, group: 1, active: true, index: Some(0) },
            OpenView { tab: &compare, group: 1, active: false, index: Some(1) },
            OpenView { tab: &preview, group: 2, active: false, index: Some(1) },
            OpenView { tab: &diff, group: 1, active: false, index: Some(2) },
        ];
        let out = relocated_tabs(&views, "C:\\old", "D:\\new", |_, _| Some(("texte".into(), Cursor { line: 3, col: 4 })));
        assert_eq!(out.len(), 3);
        assert!(out.iter().all(|t| t.diff.as_ref().is_none_or(|d| d.side != DiffSide::Disk)));
        assert_eq!(out[0].path, "D:\\new\\a.rs");
        assert_eq!(out[0].text.as_deref(), Some("texte"));
        assert_eq!(out[0].cursor, Some(Cursor { line: 3, col: 4 }));
        assert!(out[0].active);
        assert!(out[1].preview && out[1].group == Some(2));
        assert_eq!(out[2].diff.as_ref().map(|d| d.repo.as_str()), Some("D:\\new"));
    }
}
