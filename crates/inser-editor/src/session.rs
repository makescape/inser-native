//! État d'interface d'un workspace tel qu'il est enregistré dans la base
//! (`workspace_session.state_json`, stores/sessionState.ts) : forme, lecture tolérante,
//! instantané et découpage par dossier. Module pur.
//!
//! Le panneau latéral, le panneau du bas et les terminaux appartiennent à d'autres
//! crates : leurs parts sont relues et réécrites telles quelles (même format JSON que
//! l'app React, la base existante est reprise).

use std::collections::{BTreeMap, HashMap, HashSet};

use inser_ui::workspace::FileKey;
use serde_json::{Map, Value, json};

use crate::layout::tree::{GroupId, LayoutNode, group_ids, parse_layout, single};
use crate::model::{Cursor, DiffSide, DiffSource, PendingDiff, PendingTab, TabKey};
use crate::paths::{MachinePath, is_inside, join_path, rebase_path, relative_path, root_of};

/// v2 : groupes d'éditeurs et disposition ; v1 (un seul groupe) est encore lue.
pub const SESSION_VERSION: u64 = 2;
const FIRST_GROUP: GroupId = 1;

#[derive(Clone, Debug, PartialEq)]
pub struct SessionDiff {
    pub side: DiffSide,
    pub repo: String,
    pub original: DiffSource,
    pub modified: DiffSource,
    pub label: String,
}

/// Onglet enregistré : dossier (id de la base) et chemin absolu sur sa machine.
#[derive(Clone, Debug, PartialEq)]
pub struct SessionTab {
    pub folder: i64,
    pub path: String,
    pub cursor: Option<Cursor>,
    pub diff: Option<SessionDiff>,
    pub preview: bool,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct SessionGroup {
    pub tabs: Vec<SessionTab>,
    pub active: Option<usize>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Terminal {
    pub folder: i64,
    pub cwd: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SessionState {
    pub layout: LayoutNode,
    pub groups: BTreeMap<GroupId, SessionGroup>,
    pub active_group: GroupId,
    /// Dossiers dépliés, relatifs à la racine (séparés par `/`), par id de dossier.
    pub expanded: BTreeMap<i64, Vec<String>>,
    pub collapsed_roots: Vec<i64>,
    /// Parts des autres crates, gardées telles quelles (`None` : rien d'enregistré).
    pub sidebar: Option<Value>,
    pub bottom: Option<Value>,
    pub terminals: Vec<Terminal>,
}

impl Default for SessionState {
    fn default() -> Self {
        Self {
            layout: single(FIRST_GROUP),
            groups: BTreeMap::from([(FIRST_GROUP, SessionGroup::default())]),
            active_group: FIRST_GROUP,
            expanded: BTreeMap::new(),
            collapsed_roots: Vec::new(),
            sidebar: None,
            bottom: None,
            terminals: Vec::new(),
        }
    }
}

/// Identité d'un onglet enregistré (dossier, côté du diff ou aperçu, chemin).
pub fn tab_id(folder: i64, path: &str, diff: Option<DiffSide>, preview: bool) -> String {
    let sort = diff.map(|d| d.as_str()).unwrap_or(if preview { "preview" } else { "" });
    format!("{folder}|{sort}|{path}")
}

impl SessionTab {
    pub fn id(&self) -> String {
        tab_id(self.folder, &self.path, self.diff.as_ref().map(|d| d.side), self.preview)
    }
}

// --- Lecture tolérante ---------------------------------------------------------

fn as_id(v: &Value) -> Option<i64> {
    let f = v.as_f64()?;
    (f.is_finite() && f.fract() == 0.0).then_some(f as i64)
}

fn as_text(v: &Value) -> Option<&str> {
    v.as_str().filter(|s| !s.is_empty())
}

fn parse_cursor(v: &Value) -> Option<Cursor> {
    let o = v.as_object()?;
    let count = |k: &str| o.get(k).and_then(Value::as_f64).filter(|f| f.is_finite() && *f >= 1.0);
    Some(Cursor { line: count("line")?.floor() as u32, col: count("col")?.floor() as u32 })
}

pub fn parse_source(v: &Value) -> Option<DiffSource> {
    let o = v.as_object()?;
    let path = || o.get("path").and_then(Value::as_str).map(str::to_string);
    match o.get("from").and_then(Value::as_str)? {
        "head" => Some(DiffSource::Head(path()?)),
        "index" => Some(DiffSource::Index(path()?)),
        "file" => Some(DiffSource::File),
        "empty" => Some(DiffSource::Empty),
        _ => None,
    }
}

pub fn source_json(s: &DiffSource) -> Value {
    match s {
        DiffSource::Head(p) => json!({ "from": "head", "path": p }),
        DiffSource::Index(p) => json!({ "from": "index", "path": p }),
        DiffSource::File => json!({ "from": "file" }),
        DiffSource::Empty => json!({ "from": "empty" }),
        // Jamais écrit (onglet `Disk` écarté) ; même alors, ni contenu ni relecture.
        DiffSource::Capture(_) => json!({ "from": "capture" }),
    }
}

fn parse_diff(v: &Value) -> Option<SessionDiff> {
    let o = v.as_object()?;
    let side = DiffSide::parse(o.get("side")?.as_str()?)?;
    let repo = as_text(o.get("repo")?)?.to_string();
    Some(SessionDiff {
        side,
        repo,
        original: parse_source(o.get("original")?)?,
        modified: parse_source(o.get("modified")?)?,
        label: o.get("label").and_then(Value::as_str).unwrap_or("").to_string(),
    })
}

fn parse_tab(v: &Value) -> Option<SessionTab> {
    let o = v.as_object()?;
    let folder = as_id(o.get("folder")?)?;
    let path = as_text(o.get("path")?)?.to_string();
    // Un diff illisible : l'onglet est ignoré plutôt que rouvert comme fichier.
    let diff = match o.get("diff") {
        None | Some(Value::Null) => None,
        Some(d) => Some(parse_diff(d)?),
    };
    if o.get("preview") == Some(&Value::Bool(true)) && diff.is_none() {
        return Some(SessionTab { folder, path, cursor: None, diff: None, preview: true });
    }
    let cursor = o.get("cursor").and_then(parse_cursor);
    Some(SessionTab { folder, path, cursor, diff, preview: false })
}

/// Onglets valides d'une liste, sans doublon ; `active` ramené à la liste gardée.
fn parse_tabs(list: Option<&Value>, active: Option<i64>) -> SessionGroup {
    let mut out = SessionGroup::default();
    let Some(list) = list.and_then(Value::as_array) else { return out };
    let mut seen = HashSet::new();
    for (i, item) in list.iter().enumerate() {
        let Some(tab) = parse_tab(item) else { continue };
        if !seen.insert(tab.id()) {
            continue;
        }
        if active == Some(i as i64) {
            out.active = Some(out.tabs.len());
        }
        out.tabs.push(tab);
    }
    out
}

/// Session v1 (un seul groupe) : `tabs` et `activeTab`.
fn parse_v1_group(raw: &Map<String, Value>) -> SessionGroup {
    let mut group = parse_tabs(raw.get("tabs"), None);
    if let Some(a) = raw.get("activeTab").and_then(Value::as_object)
        && let (Some(folder), Some(path)) = (a.get("folder").and_then(as_id), a.get("path").and_then(as_text))
    {
        let side = a.get("diff").and_then(Value::as_str).and_then(DiffSide::parse);
        group.active = group.tabs.iter().position(|t| t.folder == folder && t.path == path && t.diff.as_ref().map(|d| d.side) == side);
    }
    group
}

/// Groupes et disposition d'une session v2 ; disposition illisible, ou qui laisse de côté
/// un groupe qui a des onglets : un seul groupe avec tous les onglets valides.
fn parse_groups(raw: &Map<String, Value>, out: &mut SessionState) {
    let mut groups: BTreeMap<GroupId, SessionGroup> = BTreeMap::new();
    if let Some(g) = raw.get("groups").and_then(Value::as_object) {
        for (key, value) in g {
            let Ok(id) = key.parse::<GroupId>() else { continue };
            let Some(v) = value.as_object() else { continue };
            groups.insert(id, parse_tabs(v.get("tabs"), v.get("active").and_then(as_id)));
        }
    }
    let ids: HashSet<GroupId> = groups.keys().copied().collect();
    let layout = raw.get("layout").and_then(|l| parse_layout(l, Some(&ids)));
    let raw_active = raw.get("activeGroup").and_then(as_id);
    if let Some(layout) = layout {
        let placed: Vec<GroupId> = group_ids(&layout);
        if ids.iter().all(|id| placed.contains(id) || groups[id].tabs.is_empty()) {
            out.groups = placed.iter().map(|id| (*id, groups[id].clone())).collect();
            out.active_group = raw_active
                .filter(|a| *a >= 0 && placed.contains(&(*a as GroupId)))
                .map(|a| a as GroupId)
                .unwrap_or(placed[0]);
            out.layout = layout;
            return;
        }
    }
    let mut merged = SessionGroup::default();
    let mut seen = HashSet::new();
    for (id, g) in &groups {
        for (i, tab) in g.tabs.iter().enumerate() {
            if !seen.insert(tab.id()) {
                continue;
            }
            if raw_active == Some(*id as i64) && g.active == Some(i) {
                merged.active = Some(merged.tabs.len());
            }
            merged.tabs.push(tab.clone());
        }
    }
    out.layout = single(FIRST_GROUP);
    out.groups = BTreeMap::from([(FIRST_GROUP, merged)]);
    out.active_group = FIRST_GROUP;
}

/// Lit un `state_json` (v2, ou v1 lue comme un seul groupe) : un champ invalide est
/// ignoré ; JSON illisible ou version inconnue : état vide.
pub fn parse_session(json: Option<&str>) -> SessionState {
    let mut out = SessionState::default();
    let Some(raw) = json.and_then(|j| serde_json::from_str::<Value>(j).ok()) else { return out };
    let Some(raw) = raw.as_object() else { return out };
    match raw.get("v").and_then(Value::as_u64) {
        Some(1) => {
            out.groups = BTreeMap::from([(FIRST_GROUP, parse_v1_group(raw))]);
        }
        Some(SESSION_VERSION) if raw.get("v").is_some_and(|v| v.is_number()) => parse_groups(raw, &mut out),
        _ => return out,
    }
    if let Some(e) = raw.get("expanded").and_then(Value::as_object) {
        for (id, list) in e {
            let (Ok(folder), Some(list)) = (id.parse::<i64>(), list.as_array()) else { continue };
            let dirs: Vec<String> = list.iter().filter_map(as_text).map(str::to_string).collect();
            if !dirs.is_empty() {
                out.expanded.insert(folder, dirs);
            }
        }
    }
    if let Some(c) = raw.get("collapsedRoots").and_then(Value::as_array) {
        out.collapsed_roots = c.iter().filter(|v| v.is_number()).filter_map(as_id).collect();
    }
    if let Some(s) = raw.get("sidebar").filter(|s| s.get("width").and_then(Value::as_f64).is_some_and(f64::is_finite)) {
        let view = s.get("view").and_then(Value::as_str).filter(|v| ["files", "search", "git", "remote"].contains(v));
        out.sidebar = Some(json!({
            "width": s["width"],
            "view": view.unwrap_or("files"),
            "visible": s.get("visible") != Some(&Value::Bool(false)),
        }));
    }
    if let Some(b) = raw.get("bottom").filter(|b| b.get("height").and_then(Value::as_f64).is_some_and(f64::is_finite)) {
        let view = b.get("view").and_then(Value::as_str).filter(|v| ["terminal", "problems", "references"].contains(v));
        out.bottom = Some(json!({
            "open": b.get("open") == Some(&Value::Bool(true)),
            "height": b["height"],
            "view": view.unwrap_or("terminal"),
        }));
    }
    if let Some(t) = raw.get("terminals").and_then(Value::as_array) {
        for t in t {
            if let (Some(folder), Some(cwd)) = (t.get("folder").filter(|v| v.is_number()).and_then(as_id), t.get("cwd").and_then(as_text)) {
                out.terminals.push(Terminal { folder, cwd: cwd.to_string() });
            }
        }
    }
    out
}

fn diff_json(d: &SessionDiff) -> Value {
    json!({
        "side": d.side.as_str(),
        "repo": d.repo,
        "original": source_json(&d.original),
        "modified": source_json(&d.modified),
        "label": d.label,
    })
}

impl SessionState {
    /// Forme JSON enregistrée (`v: 2`).
    pub fn to_json(&self) -> Value {
        let tab = |t: &SessionTab| {
            let mut o = json!({
                "folder": t.folder,
                "path": t.path,
                "cursor": t.cursor.map(|c| json!({ "line": c.line, "col": c.col })),
                "diff": t.diff.as_ref().map(diff_json),
            });
            if t.preview {
                o["preview"] = Value::Bool(true);
            }
            o
        };
        let groups: Map<String, Value> = self
            .groups
            .iter()
            .map(|(id, g)| (id.to_string(), json!({ "tabs": g.tabs.iter().map(tab).collect::<Vec<_>>(), "active": g.active })))
            .collect();
        let expanded: Map<String, Value> = self.expanded.iter().map(|(id, d)| (id.to_string(), json!(d))).collect();
        json!({
            "v": SESSION_VERSION,
            "layout": self.layout.to_json(),
            "groups": groups,
            "activeGroup": self.active_group,
            "expanded": expanded,
            "collapsedRoots": self.collapsed_roots,
            "sidebar": self.sidebar,
            "bottom": self.bottom,
            "terminals": self.terminals.iter().map(|t| json!({ "folder": t.folder, "cwd": t.cwd })).collect::<Vec<_>>(),
        })
    }
}

// --- Instantané ------------------------------------------------------------------

/// Ce que l'instantané lit d'un dossier.
#[derive(Clone, Debug)]
pub struct FolderLike {
    pub id: i64,
    pub machine: String,
    pub path: String,
}

impl MachinePath for FolderLike {
    fn machine(&self) -> &str {
        &self.machine
    }
    fn root_path(&self) -> &str {
        &self.path
    }
}

/// Ce que l'instantané lit d'un onglet.
#[derive(Clone, Debug)]
pub struct TabLike {
    pub key: TabKey,
    pub diff: Option<(String, DiffSource, DiffSource, String)>,
}

pub struct GroupLike {
    pub tabs: Vec<TabLike>,
    pub active: Option<TabKey>,
}

pub struct SnapshotInput<'a> {
    pub folders: &'a [FolderLike],
    pub layout: &'a LayoutNode,
    pub groups: BTreeMap<GroupId, GroupLike>,
    pub active_group: GroupId,
    pub cursor_of: &'a dyn Fn(&TabKey, GroupId) -> Option<Cursor>,
    pub expanded: &'a HashMap<FileKey, bool>,
    pub pending: &'a BTreeMap<i64, Vec<PendingTab>>,
    pub collapsed_roots: &'a [i64],
    /// Parts des autres crates, reprises telles quelles.
    pub sidebar: Option<Value>,
    pub bottom: Option<Value>,
    pub terminals: Vec<Terminal>,
    /// Restauration en cours : la part enregistrée des dossiers pas encore restaurés.
    pub restoring: Option<(&'a SessionState, &'a HashSet<i64>)>,
}

/// Onglet enregistré d'un onglet ouvert ; `None` hors de toute racine.
pub fn session_tab_of(tab: &TabLike, folders: &[FolderLike], cursor: impl Fn(&TabKey) -> Option<Cursor>) -> Option<SessionTab> {
    let file = tab.key.file();
    let folder = root_of(file, folders)?;
    let path = file.path.clone();
    Some(match &tab.key {
        // « Comparer » : texte non enregistré capturé en mémoire, jamais dans la session.
        TabKey::Diff(DiffSide::Disk, _) => return None,
        TabKey::Preview(_) => SessionTab { folder: folder.id, path, cursor: None, diff: None, preview: true },
        TabKey::Diff(side, _) => {
            let (repo, original, modified, label) = tab.diff.clone()?;
            SessionTab {
                folder: folder.id,
                path,
                cursor: None,
                diff: Some(SessionDiff { side: *side, repo, original, modified, label }),
                preview: false,
            }
        }
        TabKey::File(_) => SessionTab { folder: folder.id, path, cursor: cursor(&tab.key), diff: None, preview: false },
    })
}

/// Instantané de l'état d'interface (pur : toutes les entrées sont fournies).
pub fn build_session(input: SnapshotInput) -> SessionState {
    // Un id local (négatif) n'existe pas dans la base : jamais enregistré.
    let folders: Vec<FolderLike> = input.folders.iter().filter(|f| f.id >= 0).cloned().collect();
    let empty = HashSet::new();
    let pending = input.restoring.map(|r| r.1).unwrap_or(&empty);
    let mut state = SessionState::default();

    let ids = group_ids(input.layout);
    let active_group = if ids.contains(&input.active_group) { input.active_group } else { ids[0] };
    // Onglets en attente des dossiers non montés, par groupe (disparu : le groupe actif).
    let mut waiting: BTreeMap<GroupId, Vec<(SessionTab, usize, bool)>> = BTreeMap::new();
    for folder in &folders {
        for p in input.pending.get(&folder.id).map(Vec::as_slice).unwrap_or(&[]) {
            if p.diff.as_ref().is_some_and(|d| d.side == DiffSide::Disk) {
                continue;
            }
            let group = p.group.filter(|g| ids.contains(g)).unwrap_or(active_group);
            let tab = if p.preview {
                SessionTab { folder: folder.id, path: p.path.clone(), cursor: None, diff: None, preview: true }
            } else {
                SessionTab {
                    folder: folder.id,
                    path: p.path.clone(),
                    cursor: p.cursor,
                    diff: p.diff.as_ref().map(|d| SessionDiff {
                        side: d.side,
                        repo: d.repo.clone(),
                        original: d.original.clone(),
                        modified: d.modified.clone(),
                        label: d.label.clone(),
                    }),
                    preview: false,
                }
            };
            waiting.entry(group).or_default().push((tab, p.index.unwrap_or(usize::MAX), p.active));
        }
    }

    state.groups = BTreeMap::new();
    for id in &ids {
        let mut tabs: Vec<SessionTab> = Vec::new();
        let mut active: Option<String> = None;
        let mut known = HashSet::new();
        if let Some(group) = input.groups.get(id) {
            for tab in &group.tabs {
                let Some(saved) = session_tab_of(tab, &folders, |key| (input.cursor_of)(key, *id)) else { continue };
                if !known.insert(saved.id()) {
                    continue;
                }
                if group.active.as_ref() == Some(&tab.key) {
                    active = Some(saved.id());
                }
                tabs.push(saved);
            }
        }
        let mut here = waiting.remove(id).unwrap_or_default();
        here.sort_by_key(|p| p.1);
        for (tab, index, is_active) in here {
            if !known.insert(tab.id()) {
                continue;
            }
            if is_active {
                active = Some(tab.id());
            }
            let at = index.min(tabs.len());
            tabs.insert(at, tab);
        }
        let active = active.and_then(|a| tabs.iter().position(|t| t.id() == a));
        state.groups.insert(*id, SessionGroup { tabs, active });
    }
    state.layout = input.layout.clone();
    state.active_group = active_group;

    for (key, open) in input.expanded {
        if !open {
            continue;
        }
        let Some(folder) = root_of(key, &folders) else { continue };
        if pending.contains(&folder.id) {
            continue;
        }
        let rel = relative_path(Some(&folder.path), &key.path);
        if rel.is_empty() || rel == key.path {
            continue;
        }
        state.expanded.entry(folder.id).or_default().push(rel);
    }
    for list in state.expanded.values_mut() {
        list.sort();
    }

    let ids_set: HashSet<i64> = folders.iter().map(|f| f.id).collect();
    state.collapsed_roots = input.collapsed_roots.iter().copied().filter(|id| ids_set.contains(id)).collect();
    state.sidebar = input.sidebar;
    state.bottom = input.bottom;
    // La liste des terminaux du contrat est complète : la restauration y met ceux de la
    // session, inser-terminal y garde ceux qui attendent le montage de leur racine. La part
    // enregistrée n'y est donc pas rajoutée (sinon chaque redémarrage les doublerait).
    state.terminals = input.terminals.into_iter().filter(|t| ids_set.contains(&t.folder)).collect();
    if let Some((saved, pending)) = input.restoring {
        let mut ordered: Vec<&i64> = pending.iter().collect();
        ordered.sort();
        for id in ordered {
            if !ids_set.contains(id) {
                continue;
            }
            if let Some(dirs) = saved.expanded.get(id).filter(|d| !d.is_empty()) {
                state.expanded.insert(*id, dirs.clone());
            }
        }
    }
    state
}

// --- Restauration ------------------------------------------------------------------

/// Part d'un dossier : onglets (à rouvrir à son montage), dossiers dépliés (clés
/// absolues) et terminaux.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct FolderPart {
    pub tabs: Vec<PendingTab>,
    pub expanded: Vec<FileKey>,
    pub terminals: Vec<String>,
}

/// Onglets de tous les groupes, dans l'ordre de la disposition, avec leur groupe, leur
/// position et s'ils sont actifs dans leur groupe.
pub fn session_tabs(state: &SessionState) -> Vec<(&SessionTab, GroupId, usize, bool)> {
    group_ids(&state.layout)
        .into_iter()
        .flat_map(|group| {
            let g = state.groups.get(&group);
            g.map(|g| g.tabs.iter().enumerate().map(move |(i, t)| (t, group, i, g.active == Some(i))).collect::<Vec<_>>())
                .unwrap_or_default()
        })
        .collect()
}

/// Ce qui revient au dossier `folder` dans `state`.
pub fn folder_part(state: &SessionState, folder: &FolderLike) -> FolderPart {
    FolderPart {
        tabs: session_tabs(state)
            .into_iter()
            .filter(|(t, ..)| t.folder == folder.id)
            .map(|(t, group, index, active)| PendingTab {
                path: t.path.clone(),
                cursor: t.cursor,
                diff: t.diff.as_ref().map(|d| PendingDiff {
                    side: d.side,
                    repo: d.repo.clone(),
                    original: d.original.clone(),
                    modified: d.modified.clone(),
                    label: d.label.clone(),
                }),
                preview: t.preview,
                text: None,
                active,
                group: Some(group),
                index: Some(index),
            })
            .collect(),
        expanded: state
            .expanded
            .get(&folder.id)
            .map(|d| d.iter().map(|rel| FileKey { machine: folder.machine.clone(), path: join_path(&folder.path, rel) }).collect())
            .unwrap_or_default(),
        terminals: state
            .terminals
            .iter()
            .filter(|t| t.folder == folder.id)
            .map(|t| if is_inside(&folder.path, &t.cwd) { t.cwd.clone() } else { folder.path.clone() })
            .collect(),
    }
}

/// Clé d'onglet d'un onglet enregistré, sur la machine de son dossier.
pub fn tab_key_of(tab: &SessionTab, machine: &str) -> TabKey {
    let file = FileKey { machine: machine.to_string(), path: tab.path.clone() };
    match (&tab.diff, tab.preview) {
        (_, true) => TabKey::Preview(file),
        (Some(d), _) => TabKey::Diff(d.side, file),
        _ => TabKey::File(file),
    }
}

/// Ordre enregistré des onglets de chaque groupe, en clés, pour les dossiers connus.
pub fn saved_order(state: &SessionState, folders: &[FolderLike]) -> BTreeMap<GroupId, Vec<TabKey>> {
    let by_id: HashMap<i64, &FolderLike> = folders.iter().map(|f| (f.id, f)).collect();
    group_ids(&state.layout)
        .into_iter()
        .map(|id| {
            let keys = state
                .groups
                .get(&id)
                .map(|g| g.tabs.iter().filter_map(|t| by_id.get(&t.folder).map(|f| tab_key_of(t, &f.machine))).collect())
                .unwrap_or_default();
            (id, keys)
        })
        .collect()
}

/// Nouveaux ids de dossiers appliqués à un état.
pub fn remap_session(state: &SessionState, ids: &BTreeMap<i64, i64>) -> SessionState {
    let map = |id: i64| *ids.get(&id).unwrap_or(&id);
    let mut out = state.clone();
    for g in out.groups.values_mut() {
        for t in &mut g.tabs {
            t.folder = map(t.folder);
        }
    }
    out.expanded = state.expanded.iter().map(|(id, d)| (map(*id), d.clone())).collect();
    out.collapsed_roots = state.collapsed_roots.iter().map(|id| map(*id)).collect();
    for t in &mut out.terminals {
        t.folder = map(t.folder);
    }
    out
}

/// Dossier relocalisé : ses chemins enregistrés passent de `from` à `to`.
pub fn relocate_session(state: &SessionState, folder: i64, from: &str, to: &str) -> SessionState {
    let mut out = state.clone();
    for g in out.groups.values_mut() {
        for t in g.tabs.iter_mut().filter(|t| t.folder == folder) {
            t.path = rebase_path(&t.path, from, to);
            if let Some(d) = &mut t.diff {
                d.repo = rebase_path(&d.repo, from, to);
            }
        }
    }
    for t in out.terminals.iter_mut().filter(|t| t.folder == folder) {
        t.cwd = rebase_path(&t.cwd, from, to);
    }
    out
}

// --- Enregistrement différé ----------------------------------------------------

/// Délai maximal entre un changement et son enregistrement.
pub const SAVE_DELAY_MS: u64 = 1000;
/// Enregistré plus tôt si rien ne change pendant ce délai.
pub const SAVE_QUIET_MS: u64 = 300;

/// Attente avant l'enregistrement : `quiet` ms après le dernier changement, jamais plus
/// de `max` ms après le premier changement non enregistré.
pub fn save_wait(first: u64, now: u64, quiet: u64, max: u64) -> u64 {
    quiet.min((first + max).saturating_sub(now))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::tree::Dir;

    const VPS: &str = "ssh:deploy@vps:22";

    fn folders() -> Vec<FolderLike> {
        vec![
            FolderLike { id: 12, machine: "local".into(), path: "C:\\lab\\inser".into() },
            FolderLike { id: 13, machine: "local".into(), path: "C:\\lab\\inser\\api".into() },
            FolderLike { id: 14, machine: VPS.into(), path: "/srv/app".into() },
        ]
    }
    fn row_layout() -> LayoutNode {
        LayoutNode::Split { dir: Dir::Row, sizes: vec![0.4, 0.6], children: vec![single(1), single(2)] }
    }
    fn tab(folder: i64, path: &str, cursor: Option<Cursor>) -> SessionTab {
        SessionTab { folder, path: path.into(), cursor, diff: None, preview: false }
    }
    fn file(machine: &str, path: &str) -> TabKey {
        TabKey::File(FileKey { machine: machine.into(), path: path.into() })
    }
    fn tl(key: TabKey) -> TabLike {
        TabLike { key, diff: None }
    }

    #[test]
    fn entrees_illisibles_etat_vide() {
        for raw in ["", "pas du json", "42", "[]", "null", "\"texte\"", "{}", "{\"v\":\"1\"}", "{\"v\":3}", "{\"v\":0}"] {
            assert_eq!(parse_session(Some(raw)), SessionState::default(), "{raw}");
        }
        assert_eq!(parse_session(None), SessionState::default());
    }

    #[test]
    fn v1_champ_invalide_ignore() {
        let raw = json!({
            "v": 1,
            "activeTab": { "folder": "12", "path": "x" },
            "tabs": [
                { "folder": 12, "path": "C:\\a.ts", "cursor": { "line": 4, "col": 2 } },
                { "folder": 12, "path": "" },
                { "folder": 1.5, "path": "C:\\b.ts" },
                { "folder": 12, "path": "C:\\c.ts", "cursor": { "line": 0, "col": 1 } },
                { "folder": 12, "path": "C:\\d.ts", "diff": { "side": "nope" } },
                "texte",
                { "folder": 14, "path": "/srv/app/x.rs", "diff": { "side": "index", "repo": "/srv/app", "original": { "from": "head", "path": "x.rs" }, "modified": { "from": "index", "path": "x.rs" }, "label": "HEAD ↔ index" } }
            ],
            "expanded": { "12": ["src", 3, ""], "abc": ["x"], "14": "src" },
            "collapsedRoots": [13, "14", null],
            "sidebar": { "width": "large" },
            "bottom": { "open": true, "height": 300, "view": "inconnue" },
            "terminals": [{ "folder": 12, "cwd": "C:\\lab" }, { "folder": 12 }, { "cwd": "/" }]
        });
        let s = parse_session(Some(&raw.to_string()));
        assert_eq!(s.layout, single(1));
        assert_eq!(s.groups[&1].active, None);
        let paths: Vec<&str> = s.groups[&1].tabs.iter().map(|t| t.path.as_str()).collect();
        assert_eq!(paths, vec!["C:\\a.ts", "C:\\c.ts", "/srv/app/x.rs"]);
        assert_eq!(s.groups[&1].tabs[0].cursor, Some(Cursor { line: 4, col: 2 }));
        assert_eq!(s.groups[&1].tabs[1].cursor, None);
        assert_eq!(s.groups[&1].tabs[2].diff.as_ref().map(|d| d.side), Some(DiffSide::Index));
        assert_eq!(s.expanded, BTreeMap::from([(12, vec!["src".to_string()])]));
        assert_eq!(s.collapsed_roots, vec![13]);
        assert_eq!(s.sidebar, None);
        assert_eq!(s.bottom, Some(json!({ "open": true, "height": 300, "view": "terminal" })));
        assert_eq!(s.terminals, vec![Terminal { folder: 12, cwd: "C:\\lab".into() }]);
    }

    #[test]
    fn v1_onglet_actif() {
        let raw = json!({
            "v": 1,
            "activeTab": { "folder": 12, "path": "C:\\lab\\inser\\a.ts", "diff": "index" },
            "tabs": [
                { "folder": 12, "path": "C:\\lab\\inser\\a.ts" },
                { "folder": 12, "path": "C:\\lab\\inser\\a.ts", "diff": { "side": "index", "repo": "C:\\lab\\inser", "original": { "from": "head", "path": "a.ts" }, "modified": { "from": "index", "path": "a.ts" } } }
            ]
        });
        assert_eq!(parse_session(Some(&raw.to_string())).groups[&1].active, Some(1));
    }

    #[test]
    fn v2_groupes_et_disposition() {
        let raw = json!({
            "v": 2,
            "layout": row_layout().to_json(),
            "groups": {
                "1": { "tabs": [{ "folder": 12, "path": "C:\\a.ts" }, { "folder": "x" }, { "folder": 12, "path": "C:\\b.ts" }], "active": 2 },
                "2": { "tabs": [], "active": null }
            },
            "activeGroup": 2
        });
        let s = parse_session(Some(&raw.to_string()));
        assert_eq!(s.layout, row_layout());
        assert_eq!(s.active_group, 2);
        assert_eq!(s.groups[&1], SessionGroup { tabs: vec![tab(12, "C:\\a.ts", None), tab(12, "C:\\b.ts", None)], active: Some(1) });
        assert_eq!(s.groups[&2], SessionGroup::default());
        let mut raw2 = raw.clone();
        raw2["activeGroup"] = json!(9);
        assert_eq!(parse_session(Some(&raw2.to_string())).active_group, 1);
    }

    #[test]
    fn v2_disposition_invalide_un_seul_groupe() {
        let groups = json!({
            "1": { "tabs": [{ "folder": 12, "path": "C:\\a.ts" }], "active": 0 },
            "2": { "tabs": [{ "folder": 12, "path": "C:\\b.ts" }, { "folder": 12, "path": "C:\\a.ts" }], "active": 0 }
        });
        for layout in [json!(null), json!({ "kind": "split", "dir": "diagonale", "children": [] }), json!({ "kind": "group", "id": 1 })] {
            let s = parse_session(Some(&json!({ "v": 2, "layout": layout, "groups": groups, "activeGroup": 2 }).to_string()));
            assert_eq!(s.layout, single(1));
            assert_eq!(s.active_group, 1);
            assert_eq!(
                s.groups,
                BTreeMap::from([(1, SessionGroup { tabs: vec![tab(12, "C:\\a.ts", None), tab(12, "C:\\b.ts", None)], active: Some(1) })])
            );
        }
    }

    #[test]
    fn onglets_et_dossiers() {
        let f = folders();
        let cursor = |k: &TabKey| k.file().path.ends_with("main.ts").then_some(Cursor { line: 40, col: 3 });
        let t = session_tab_of(&tl(file("local", "C:\\lab\\inser\\api\\main.ts")), &f, cursor).unwrap();
        assert_eq!(t, tab(13, "C:\\lab\\inser\\api\\main.ts", Some(Cursor { line: 40, col: 3 })));
        assert_eq!(session_tab_of(&tl(file("local", "C:\\lab\\inser\\App.tsx")), &f, cursor).map(|t| t.folder), Some(12));
        assert!(session_tab_of(&tl(file(VPS, "C:\\lab\\inser\\App.tsx")), &f, cursor).is_none());
        assert!(session_tab_of(&tl(file("local", "D:\\ailleurs\\x.ts")), &f, cursor).is_none());
    }

    #[test]
    fn comparaison_capturee_jamais_enregistree() {
        let f = folders();
        let a = file("local", "C:\\lab\\inser\\a.ts");
        let fa = a.file().clone();
        let compare = TabKey::Diff(DiffSide::Disk, fa.clone());
        let capture = Some((String::new(), DiffSource::Capture(3), DiffSource::Capture(3), "disk ↔ unsaved".to_string()));
        assert!(session_tab_of(&TabLike { key: compare.clone(), diff: capture.clone() }, &f, |_| None).is_none());
        let layout = single(1);
        let groups = BTreeMap::from([(1, GroupLike { tabs: vec![tl(a.clone()), TabLike { key: compare.clone(), diff: capture }], active: Some(compare) })]);
        // Même un onglet en attente marqué `Disk` (jamais créé) n'est pas écrit.
        let pending = BTreeMap::from([(
            12,
            vec![PendingTab {
                path: "C:\\lab\\inser\\b.ts".into(),
                diff: Some(PendingDiff { side: DiffSide::Disk, repo: String::new(), original: DiffSource::Capture(4), modified: DiffSource::Capture(4), label: String::new() }),
                ..Default::default()
            }],
        )]);
        let expanded = HashMap::new();
        let cursor = |_: &TabKey, _: GroupId| None;
        let s = build_session(input(&f, &layout, groups, 1, &cursor, &expanded, &pending));
        assert_eq!(s.groups[&1].tabs, vec![tab(12, "C:\\lab\\inser\\a.ts", None)]);
        assert_eq!(s.groups[&1].active, None);
        let json = s.to_json().to_string();
        assert!(!json.contains("capture") && !json.contains("disk"), "{json}");
        // Une session écrite ailleurs ne peut pas rouvrir une comparaison.
        assert_eq!(DiffSide::parse("disk"), None);
        assert_eq!(parse_source(&json!({ "from": "capture" })), None);
    }

    fn input<'a>(
        f: &'a [FolderLike],
        layout: &'a LayoutNode,
        groups: BTreeMap<GroupId, GroupLike>,
        active: GroupId,
        cursor: &'a dyn Fn(&TabKey, GroupId) -> Option<Cursor>,
        expanded: &'a HashMap<FileKey, bool>,
        pending: &'a BTreeMap<i64, Vec<PendingTab>>,
    ) -> SnapshotInput<'a> {
        SnapshotInput {
            folders: f,
            layout,
            groups,
            active_group: active,
            cursor_of: cursor,
            expanded,
            pending,
            collapsed_roots: &[],
            sidebar: Some(json!({ "width": 280, "view": "files", "visible": true })),
            bottom: None,
            terminals: vec![],
            restoring: None,
        }
    }

    #[test]
    fn instantane_v2_curseur_par_vue_et_aller_retour() {
        let f = folders();
        let a = file("local", "C:\\lab\\inser\\a.ts");
        let b = file("local", "C:\\lab\\inser\\b.ts");
        let layout = row_layout();
        let groups = BTreeMap::from([
            (1, GroupLike { tabs: vec![tl(a.clone()), tl(b.clone())], active: Some(b.clone()) }),
            (2, GroupLike { tabs: vec![tl(a.clone())], active: Some(a.clone()) }),
        ]);
        let a2 = a.clone();
        let cursor = move |k: &TabKey, g: GroupId| (*k == a2).then_some(Cursor { line: g as u32 * 10, col: 1 });
        let expanded = HashMap::new();
        let pending = BTreeMap::new();
        let s = build_session(input(&f, &layout, groups, 2, &cursor, &expanded, &pending));
        assert_eq!(s.active_group, 2);
        assert_eq!(
            s.groups[&1],
            SessionGroup {
                tabs: vec![tab(12, "C:\\lab\\inser\\a.ts", Some(Cursor { line: 10, col: 1 })), tab(12, "C:\\lab\\inser\\b.ts", None)],
                active: Some(1)
            }
        );
        assert_eq!(s.groups[&2], SessionGroup { tabs: vec![tab(12, "C:\\lab\\inser\\a.ts", Some(Cursor { line: 20, col: 1 }))], active: Some(0) });
        assert_eq!(parse_session(Some(&s.to_json().to_string())), s);
    }

    #[test]
    fn instantane_onglets_en_attente_et_part_enregistree() {
        let f = folders();
        let layout = single(1);
        let b = file("local", "C:\\lab\\inser\\b.ts");
        let saved = SessionState {
            expanded: BTreeMap::from([(14, vec!["src".into()]), (12, vec!["ancien".into()])]),
            terminals: vec![Terminal { folder: 14, cwd: "/srv/app".into() }, Terminal { folder: 12, cwd: "C:\\lab\\inser".into() }],
            ..Default::default()
        };
        let pending_set = HashSet::from([14]);
        let pending = BTreeMap::from([(
            14,
            vec![PendingTab { path: "/srv/app/a.rs".into(), cursor: Some(Cursor { line: 2, col: 1 }), group: Some(1), index: Some(0), active: true, ..Default::default() }],
        )]);
        let groups = BTreeMap::from([(1, GroupLike { tabs: vec![tl(b.clone())], active: Some(b) })]);
        let expanded = HashMap::new();
        let cursor = |_: &TabKey, _: GroupId| None;
        let mut inp = input(&f, &layout, groups, 1, &cursor, &expanded, &pending);
        // Liste du contrat : le terminal ouvert et celui qui attend le montage de 14.
        inp.terminals = vec![Terminal { folder: 12, cwd: "C:\\lab\\inser\\src".into() }, Terminal { folder: 14, cwd: "/srv/app".into() }];
        inp.restoring = Some((&saved, &pending_set));
        let s = build_session(inp);
        let order: Vec<(i64, &str)> = s.groups[&1].tabs.iter().map(|t| (t.folder, t.path.as_str())).collect();
        assert_eq!(order, vec![(14, "/srv/app/a.rs"), (12, "C:\\lab\\inser\\b.ts")]);
        assert_eq!(s.groups[&1].active, Some(0));
        assert_eq!(s.expanded, BTreeMap::from([(14, vec!["src".to_string()])]));
        // La part enregistrée de 14 n'est pas rajoutée : chaque terminal une seule fois.
        assert_eq!(
            s.terminals,
            vec![Terminal { folder: 12, cwd: "C:\\lab\\inser\\src".into() }, Terminal { folder: 14, cwd: "/srv/app".into() }]
        );
    }

    /// Un démarrage de l'app : la session enregistrée est relue, ses terminaux remis au
    /// contrat (`begin_session`), puis `live` les transforme (montages, fermetures, nouveaux
    /// terminaux) avant l'instantané, pris pendant que `pending` attend encore son montage.
    fn restart(saved: &str, f: &[FolderLike], pending: &[i64], live: impl FnOnce(Vec<Terminal>) -> Vec<Terminal>) -> String {
        let state = parse_session(Some(saved));
        let contract = live(state.terminals.clone());
        let layout = single(1);
        let pending_set: HashSet<i64> = pending.iter().copied().collect();
        let expanded = HashMap::new();
        let tabs = BTreeMap::new();
        let cursor = |_: &TabKey, _: GroupId| None;
        let mut inp = input(f, &layout, BTreeMap::new(), 1, &cursor, &expanded, &tabs);
        inp.terminals = contract;
        inp.restoring = (!pending.is_empty()).then_some((&state, &pending_set));
        build_session(inp).to_json().to_string()
    }

    fn terminals_of(json: &str) -> Vec<Terminal> {
        parse_session(Some(json)).terminals
    }

    fn term(folder: i64, cwd: &str) -> Terminal {
        Terminal { folder, cwd: cwd.into() }
    }

    #[test]
    fn terminal_d_un_dossier_absent_garde_au_fil_des_redemarrages() {
        // Régression : 1 → 2 → 4 → 8 quand la racine (14) reste introuvable.
        let f = folders();
        let mut saved = json!({ "v": 2, "terminals": [{ "folder": 14, "cwd": "/srv/app" }] }).to_string();
        for _ in 0..4 {
            saved = restart(&saved, &f, &[14], |t| t);
            assert_eq!(terminals_of(&saved), vec![term(14, "/srv/app")]);
        }
    }

    #[test]
    fn terminaux_legitimes_de_meme_dossier_courant_restent_distincts() {
        let f = folders();
        let mut saved =
            json!({ "v": 2, "terminals": [{ "folder": 14, "cwd": "/srv/app" }, { "folder": 14, "cwd": "/srv/app" }] }).to_string();
        for _ in 0..3 {
            saved = restart(&saved, &f, &[14], |t| t);
            assert_eq!(terminals_of(&saved), vec![term(14, "/srv/app"), term(14, "/srv/app")]);
        }
        // Racine montée : les deux rouverts, toujours deux.
        for _ in 0..3 {
            saved = restart(&saved, &f, &[], |t| t);
            assert_eq!(terminals_of(&saved).len(), 2);
        }
    }

    #[test]
    fn dossiers_mixtes_ordre_et_montage_sans_perte() {
        let f = folders();
        let all = vec![term(12, "C:\\lab\\inser"), term(14, "/srv/app/src"), term(13, "C:\\lab\\inser\\api"), term(12, "C:\\lab\\inser\\src")];
        let mut saved = json!({ "v": 2, "terminals": all.iter().map(|t| json!({ "folder": t.folder, "cwd": t.cwd })).collect::<Vec<_>>() }).to_string();
        // 14 hors ligne pendant plusieurs démarrages : ordre et nombre inchangés.
        for _ in 0..3 {
            saved = restart(&saved, &f, &[14], |t| t);
            assert_eq!(terminals_of(&saved), all);
        }
        // 14 monte avant l'enregistrement : plus rien en attente, mêmes terminaux.
        saved = restart(&saved, &f, &[], |t| t);
        assert_eq!(terminals_of(&saved), all);
        // Instantané pris pendant le montage de tous les dossiers : rien de doublé.
        saved = restart(&saved, &f, &[12, 13, 14], |t| t);
        assert_eq!(terminals_of(&saved), all);
    }

    #[test]
    fn fermeture_creation_et_dossier_retire() {
        let f = folders();
        let mut saved = json!({ "v": 2, "terminals": [{ "folder": 12, "cwd": "C:\\lab\\inser" }, { "folder": 14, "cwd": "/srv/app" }] }).to_string();
        // Le terminal de 12 est fermé, un nouveau ouvert dans 13, 14 attend toujours.
        saved = restart(&saved, &f, &[14], |t| {
            let mut t: Vec<Terminal> = t.into_iter().filter(|t| t.folder != 12).collect();
            t.push(term(13, "C:\\lab\\inser\\api"));
            t
        });
        assert_eq!(terminals_of(&saved), vec![term(14, "/srv/app"), term(13, "C:\\lab\\inser\\api")]);
        // Dossier 14 retiré du workspace : son terminal est oublié, l'autre reste.
        let without: Vec<FolderLike> = f.iter().filter(|x| x.id != 14).cloned().collect();
        saved = restart(&saved, &without, &[], |t| t);
        assert_eq!(terminals_of(&saved), vec![term(13, "C:\\lab\\inser\\api")]);
    }

    #[test]
    fn instantane_groupe_dont_tout_attend_garde_sa_place() {
        let f = folders();
        let layout = row_layout();
        let b = file("local", "C:\\lab\\inser\\b.ts");
        let pending = BTreeMap::from([(
            14,
            vec![
                PendingTab { path: "/srv/app/x.rs".into(), group: Some(2), index: Some(0), ..Default::default() },
                PendingTab { path: "/srv/app/y.rs".into(), group: Some(2), index: Some(1), active: true, ..Default::default() },
                PendingTab { path: "/srv/app/z.rs".into(), group: Some(7), ..Default::default() },
            ],
        )]);
        let groups = BTreeMap::from([
            (1, GroupLike { tabs: vec![tl(b.clone())], active: Some(b) }),
            (2, GroupLike { tabs: vec![], active: None }),
        ]);
        let expanded = HashMap::new();
        let cursor = |_: &TabKey, _: GroupId| None;
        let s = build_session(input(&f, &layout, groups, 1, &cursor, &expanded, &pending));
        let paths: Vec<&str> = s.groups[&1].tabs.iter().map(|t| t.path.as_str()).collect();
        assert_eq!(paths, vec!["C:\\lab\\inser\\b.ts", "/srv/app/z.rs"]);
        assert_eq!(s.groups[&2], SessionGroup { tabs: vec![tab(14, "/srv/app/x.rs", None), tab(14, "/srv/app/y.rs", None)], active: Some(1) });
    }

    #[test]
    fn id_local_jamais_enregistre_et_depliés_relatifs() {
        let f = vec![FolderLike { id: -1, machine: "local".into(), path: "C:\\x".into() }, folders()[0].clone()];
        let layout = single(1);
        let a = file("local", "C:\\x\\a.ts");
        let groups = BTreeMap::from([(1, GroupLike { tabs: vec![tl(a.clone())], active: Some(a) })]);
        let expanded = HashMap::from([
            (FileKey::local("C:\\lab\\inser\\src"), true),
            (FileKey::local("C:\\lab\\inser\\docs"), false),
            (FileKey::local("C:\\x\\src"), true),
        ]);
        let pending = BTreeMap::new();
        let cursor = |_: &TabKey, _: GroupId| None;
        let s = build_session(input(&f, &layout, groups, 1, &cursor, &expanded, &pending));
        assert!(s.groups[&1].tabs.is_empty());
        assert_eq!(s.expanded, BTreeMap::from([(12, vec!["src".to_string()])]));
    }

    #[test]
    fn part_d_un_dossier() {
        let s = SessionState {
            layout: row_layout(),
            groups: BTreeMap::from([
                (1, SessionGroup { tabs: vec![tab(12, "C:\\lab\\inser\\a.ts", None), tab(14, "/srv/app/x.rs", None)], active: Some(1) }),
                (2, SessionGroup { tabs: vec![tab(14, "/srv/app/y.rs", None)], active: None }),
            ]),
            expanded: BTreeMap::from([(14, vec!["src/lib".into()])]),
            terminals: vec![Terminal { folder: 14, cwd: "/srv/app/src".into() }, Terminal { folder: 14, cwd: "/ailleurs".into() }],
            ..Default::default()
        };
        let f = folders();
        let part = folder_part(&s, &f[2]);
        assert_eq!(part.tabs.len(), 2);
        assert_eq!((part.tabs[0].group, part.tabs[0].index, part.tabs[0].active), (Some(1), Some(1), true));
        assert_eq!((part.tabs[1].group, part.tabs[1].index, part.tabs[1].active), (Some(2), Some(0), false));
        assert_eq!(part.expanded, vec![FileKey { machine: VPS.into(), path: "/srv/app/src/lib".into() }]);
        assert_eq!(part.terminals, vec!["/srv/app/src".to_string(), "/srv/app".to_string()]);
        let order = saved_order(&s, &f);
        assert_eq!(order[&1], vec![file("local", "C:\\lab\\inser\\a.ts"), file(VPS, "/srv/app/x.rs")]);
    }

    #[test]
    fn renumerotation_et_relocalisation() {
        let s = SessionState {
            groups: BTreeMap::from([(1, SessionGroup { tabs: vec![tab(-1, "C:\\old\\a.ts", None)], active: Some(0) })]),
            expanded: BTreeMap::from([(-1, vec!["src".into()])]),
            collapsed_roots: vec![-1],
            terminals: vec![Terminal { folder: -1, cwd: "C:\\old\\src".into() }],
            ..Default::default()
        };
        let r = remap_session(&s, &BTreeMap::from([(-1, 7)]));
        assert_eq!(r.groups[&1].tabs[0].folder, 7);
        assert_eq!(r.expanded.keys().copied().collect::<Vec<_>>(), vec![7]);
        assert_eq!(r.collapsed_roots, vec![7]);
        assert_eq!(r.terminals[0].folder, 7);
        let m = relocate_session(&r, 7, "C:\\old", "D:\\new");
        assert_eq!(m.groups[&1].tabs[0].path, "D:\\new\\a.ts");
        assert_eq!(m.terminals[0].cwd, "D:\\new\\src");
    }

    #[test]
    fn apercu_aller_retour_et_lecture_tolerante() {
        let raw = json!({
            "v": 2,
            "layout": { "kind": "group", "id": 1 },
            "groups": { "1": { "tabs": [
                { "folder": 12, "path": "C:\\r.md", "preview": true },
                { "folder": 12, "path": "C:\\r.md", "preview": "oui" },
                { "folder": 12, "path": "C:\\s.md", "preview": true, "diff": { "side": "index", "repo": "C:\\", "original": { "from": "empty" }, "modified": { "from": "file" } } }
            ], "active": 0 } },
            "activeGroup": 1
        });
        let s = parse_session(Some(&raw.to_string()));
        let tabs = &s.groups[&1].tabs;
        assert!(tabs[0].preview);
        assert!(!tabs[1].preview && tabs[1].diff.is_none());
        assert!(!tabs[2].preview && tabs[2].diff.is_some());
        assert_eq!(parse_session(Some(&s.to_json().to_string())), s);
    }

    #[test]
    fn enregistrement_differe() {
        assert_eq!(save_wait(0, 0, SAVE_QUIET_MS, SAVE_DELAY_MS), 300);
        assert_eq!(save_wait(0, 800, SAVE_QUIET_MS, SAVE_DELAY_MS), 200);
        assert_eq!(save_wait(0, 1200, SAVE_QUIET_MS, SAVE_DELAY_MS), 0);
    }
}
