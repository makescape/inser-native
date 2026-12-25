//! Arbre de disposition des groupes d'éditeurs (editor/layout/tree.ts). Module pur :
//! toutes les opérations rendent un nouvel arbre (égal à l'ancien quand rien ne change).

use std::collections::{BTreeMap, HashSet};

use serde_json::{Value, json};

pub type GroupId = u64;

/// `Row` : enfants côte à côte ; `Column` : empilés.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    Row,
    Column,
}

#[derive(Clone, Debug, PartialEq)]
pub enum LayoutNode {
    Group(GroupId),
    /// `sizes` : fractions de l'espace disponible (interstices déduits), somme 1.
    Split { dir: Dir, children: Vec<LayoutNode>, sizes: Vec<f64> },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Edge {
    Left,
    Right,
    Top,
    Bottom,
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Rect {
    pub fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self { x, y, width, height }
    }
}

/// Indices d'enfants depuis la racine ; vide : la racine.
pub type Path = Vec<usize>;

#[derive(Clone, Debug, PartialEq)]
pub struct SplitBox {
    pub path: Path,
    pub dir: Dir,
    pub rect: Rect,
    pub child_rects: Vec<Rect>,
}

pub const MIN_GROUP_WIDTH: f64 = 240.0;
pub const MIN_GROUP_HEIGHT: f64 = 120.0;
/// Filet entre deux enfants d'un split (`editorGroup.border`), compté dans la géométrie.
pub const GAP: f64 = 1.0;
/// Tolérance (px) pour comparer des positions issues de calculs flottants.
const EPS: f64 = 0.5;

// --- Bases ---------------------------------------------------------------------

pub fn single(id: GroupId) -> LayoutNode {
    LayoutNode::Group(id)
}

impl LayoutNode {
    pub fn is_split(&self) -> bool {
        matches!(self, LayoutNode::Split { .. })
    }
}

/// Ids des groupes dans l'ordre de l'arbre (profondeur d'abord).
pub fn group_ids(tree: &LayoutNode) -> Vec<GroupId> {
    fn walk(n: &LayoutNode, out: &mut Vec<GroupId>) {
        match n {
            LayoutNode::Group(id) => out.push(*id),
            LayoutNode::Split { children, .. } => children.iter().for_each(|c| walk(c, out)),
        }
    }
    let mut out = Vec::new();
    walk(tree, &mut out);
    out
}

pub fn contains(tree: &LayoutNode, id: GroupId) -> bool {
    find_path(tree, id).is_some()
}

/// Chemin vers le groupe `id`.
pub fn find_path(tree: &LayoutNode, id: GroupId) -> Option<Path> {
    match tree {
        LayoutNode::Group(g) => (*g == id).then(Vec::new),
        LayoutNode::Split { children, .. } => children.iter().enumerate().find_map(|(i, c)| {
            find_path(c, id).map(|mut p| {
                p.insert(0, i);
                p
            })
        }),
    }
}

/// Nœud au chemin donné.
pub fn node_at<'a>(tree: &'a LayoutNode, path: &[usize]) -> Option<&'a LayoutNode> {
    let mut n = tree;
    for &i in path {
        match n {
            LayoutNode::Split { children, .. } if i < children.len() => n = &children[i],
            _ => return None,
        }
    }
    Some(n)
}

fn replace_at(tree: &LayoutNode, path: &[usize], node: LayoutNode) -> LayoutNode {
    if path.is_empty() {
        return node;
    }
    match tree {
        LayoutNode::Split { dir, children, sizes } => {
            let mut children = children.clone();
            children[path[0]] = replace_at(&children[path[0]], &path[1..], node);
            LayoutNode::Split { dir: *dir, children, sizes: sizes.clone() }
        }
        _ => tree.clone(),
    }
}

/// Renormalise des tailles : valeurs invalides remplacées par la moyenne des valides.
fn fix_sizes(sizes: &[Option<f64>], n: usize) -> Vec<f64> {
    let raw: Vec<Option<f64>> =
        (0..n).map(|i| sizes.get(i).copied().flatten().filter(|s| s.is_finite() && *s > 0.0)).collect();
    let valid: Vec<f64> = raw.iter().flatten().copied().collect();
    let fill = if valid.is_empty() { 1.0 } else { valid.iter().sum::<f64>() / valid.len() as f64 };
    let filled: Vec<f64> = raw.iter().map(|s| s.unwrap_or(fill)).collect();
    let sum: f64 = filled.iter().sum();
    filled.iter().map(|s| s / sum).collect()
}

fn fix(sizes: &[f64], n: usize) -> Vec<f64> {
    fix_sizes(&sizes.iter().map(|s| Some(*s)).collect::<Vec<_>>(), n)
}

/// Normalise : enfants vides retirés, split à un enfant remplacé par l'enfant, split
/// enfant de même direction aplati, tailles renormalisées. `None` si l'arbre est vide.
pub fn normalize(tree: &LayoutNode) -> Option<LayoutNode> {
    let LayoutNode::Split { dir, children, sizes } = tree else { return Some(tree.clone()) };
    let sizes = fix(sizes, children.len());
    let mut kids = Vec::new();
    let mut out = Vec::new();
    for (i, c) in children.iter().enumerate() {
        let Some(n) = normalize(c) else { continue };
        match n {
            LayoutNode::Split { dir: d, children: cc, sizes: cs } if d == *dir => {
                for (j, c) in cc.into_iter().enumerate() {
                    kids.push(c);
                    out.push(cs[j] * sizes[i]);
                }
            }
            n => {
                kids.push(n);
                out.push(sizes[i]);
            }
        }
    }
    match kids.len() {
        0 => None,
        1 => kids.pop(),
        n => Some(LayoutNode::Split { dir: *dir, children: kids, sizes: fix(&out, n) }),
    }
}

// --- Opérations ----------------------------------------------------------------

fn edge_dir(edge: Edge) -> Dir {
    match edge {
        Edge::Left | Edge::Right => Dir::Row,
        Edge::Top | Edge::Bottom => Dir::Column,
    }
}

fn edge_before(edge: Edge) -> bool {
    matches!(edge, Edge::Left | Edge::Top)
}

/// Insère `new_id` du côté `edge` de `target`. Parent de même direction : inséré à
/// côté, la cible lui cède la moitié de sa part ; sinon la cible devient un split.
pub fn split_group(tree: &LayoutNode, target: GroupId, edge: Edge, new_id: GroupId) -> LayoutNode {
    let Some(path) = find_path(tree, target) else { return tree.clone() };
    if contains(tree, new_id) {
        return tree.clone();
    }
    let dir = edge_dir(edge);
    let before = edge_before(edge);
    let fresh = single(new_id);
    if let Some((&i, parent_path)) = path.split_last()
        && let Some(LayoutNode::Split { dir: pd, children, sizes }) = node_at(tree, parent_path)
        && *pd == dir
    {
        let mut children = children.clone();
        let mut sizes = sizes.clone();
        let half = sizes[i] / 2.0;
        sizes[i] = half;
        let at = if before { i } else { i + 1 };
        children.insert(at, fresh);
        sizes.insert(at, half);
        return replace_at(tree, parent_path, LayoutNode::Split { dir, children, sizes });
    }
    let node = node_at(tree, &path).cloned().unwrap_or_else(|| single(target));
    let children = if before { vec![fresh, node] } else { vec![node, fresh] };
    replace_at(tree, &path, LayoutNode::Split { dir, children, sizes: vec![0.5, 0.5] })
}

/// Retire le groupe `id` ; sa part revient à son voisin immédiat (le précédent, sinon le
/// suivant). `None` si l'arbre devient vide ; l'arbre inchangé si `id` est absent.
pub fn remove_group(tree: &LayoutNode, id: GroupId) -> Option<LayoutNode> {
    let Some(path) = find_path(tree, id) else { return Some(tree.clone()) };
    let (&i, parent_path) = path.split_last()?;
    let Some(LayoutNode::Split { dir, children, sizes }) = node_at(tree, parent_path) else {
        return Some(tree.clone());
    };
    let heir = if i > 0 { i - 1 } else { i + 1 };
    let grown: Vec<f64> = sizes.iter().enumerate().map(|(j, s)| if j == heir { s + sizes[i] } else { *s }).collect();
    let children: Vec<LayoutNode> =
        children.iter().enumerate().filter(|(j, _)| *j != i).map(|(_, c)| c.clone()).collect();
    let sizes: Vec<f64> = grown.iter().enumerate().filter(|(j, _)| *j != i).map(|(_, s)| *s).collect();
    normalize(&replace_at(tree, parent_path, LayoutNode::Split { dir: *dir, children, sizes }))
}

/// Déplace `id` du côté `edge` de `target`.
pub fn move_group(tree: &LayoutNode, id: GroupId, target: GroupId, edge: Edge) -> LayoutNode {
    if id == target || !contains(tree, id) || !contains(tree, target) {
        return tree.clone();
    }
    match remove_group(tree, id) {
        Some(rest) => split_group(&rest, target, edge, id),
        None => tree.clone(),
    }
}

// --- Géométrie -----------------------------------------------------------------

/// Rectangles des enfants d'un split : interstices de GAP, le dernier finit pile au bord.
fn child_rects(dir: Dir, sizes: &[f64], n: usize, b: Rect) -> Vec<Rect> {
    let row = dir == Dir::Row;
    let total = if row { b.width } else { b.height };
    let avail = (total - GAP * (n as f64 - 1.0)).max(0.0);
    let start = if row { b.x } else { b.y };
    let end = start + total;
    let mut pos = start;
    let mut out = Vec::with_capacity(n);
    for (i, size) in sizes.iter().enumerate().take(n) {
        let len = if i == n - 1 { (end - pos).max(0.0) } else { avail * size };
        out.push(if row { Rect::new(pos, b.y, len, b.height) } else { Rect::new(b.x, pos, b.width, len) });
        pos += len + GAP;
    }
    out
}

/// Rectangle de chaque groupe dans `b` (même géométrie que le rendu).
pub fn layout_boxes(tree: &LayoutNode, b: Rect) -> BTreeMap<GroupId, Rect> {
    let mut out = BTreeMap::new();
    let mut order = Vec::new();
    layout_walk(tree, b, &mut out, &mut order);
    out
}

/// Les mêmes rectangles, dans l'ordre de l'arbre.
pub fn layout_list(tree: &LayoutNode, b: Rect) -> Vec<(GroupId, Rect)> {
    let mut out = BTreeMap::new();
    let mut order = Vec::new();
    layout_walk(tree, b, &mut out, &mut order);
    order
}

fn layout_walk(n: &LayoutNode, r: Rect, out: &mut BTreeMap<GroupId, Rect>, order: &mut Vec<(GroupId, Rect)>) {
    match n {
        LayoutNode::Group(id) => {
            out.insert(*id, r);
            order.push((*id, r));
        }
        LayoutNode::Split { dir, children, sizes } => {
            for (c, cr) in children.iter().zip(child_rects(*dir, sizes, children.len(), r)) {
                layout_walk(c, cr, out, order);
            }
        }
    }
}

/// Chaque split avec son chemin, son rectangle et ceux de ses enfants.
pub fn split_boxes(tree: &LayoutNode, b: Rect) -> Vec<SplitBox> {
    fn walk(n: &LayoutNode, r: Rect, path: Path, out: &mut Vec<SplitBox>) {
        let LayoutNode::Split { dir, children, sizes } = n else { return };
        let rects = child_rects(*dir, sizes, children.len(), r);
        out.push(SplitBox { path: path.clone(), dir: *dir, rect: r, child_rects: rects.clone() });
        for (i, (c, cr)) in children.iter().zip(rects).enumerate() {
            let mut p = path.clone();
            p.push(i);
            walk(c, cr, p, out);
        }
    }
    let mut out = Vec::new();
    walk(tree, b, Vec::new(), &mut out);
    out
}

/// Taille minimale d'un sous-arbre, interstices compris.
pub fn min_size(node: &LayoutNode) -> (f64, f64) {
    match node {
        LayoutNode::Group(_) => (MIN_GROUP_WIDTH, MIN_GROUP_HEIGHT),
        LayoutNode::Split { dir, children, .. } => {
            let mins: Vec<(f64, f64)> = children.iter().map(min_size).collect();
            let gaps = GAP * (children.len() as f64 - 1.0);
            let sum_w: f64 = mins.iter().map(|m| m.0).sum();
            let sum_h: f64 = mins.iter().map(|m| m.1).sum();
            let max_w = mins.iter().map(|m| m.0).fold(0.0, f64::max);
            let max_h = mins.iter().map(|m| m.1).fold(0.0, f64::max);
            match dir {
                Dir::Row => (sum_w + gaps, max_h),
                Dir::Column => (max_w, sum_h + gaps),
            }
        }
    }
}

/// Déplace de `delta` px la frontière entre les enfants `index` et `index + 1` du split
/// `path`, bornée par la taille minimale de chaque côté.
pub fn resize(tree: &LayoutNode, path: &[usize], index: usize, delta: f64, b: Rect) -> LayoutNode {
    let Some(LayoutNode::Split { dir, children, sizes }) = node_at(tree, path) else { return tree.clone() };
    if index + 1 >= children.len() || !delta.is_finite() {
        return tree.clone();
    }
    let Some(sb) = split_boxes(tree, b).into_iter().find(|s| s.path == path) else { return tree.clone() };
    let row = *dir == Dir::Row;
    let axis = |w: f64, h: f64| if row { w } else { h };
    let avail = axis(sb.rect.width, sb.rect.height) - GAP * (children.len() as f64 - 1.0);
    if avail <= 0.0 {
        return tree.clone();
    }
    let a = sizes[index] * avail;
    let bb = sizes[index + 1] * avail;
    let (mw, mh) = min_size(&children[index]);
    let min_a = axis(mw, mh);
    let (mw, mh) = min_size(&children[index + 1]);
    let min_b = axis(mw, mh);
    if a + bb < min_a + min_b {
        return tree.clone();
    }
    let next = (a + delta).max(min_a).min(a + bb - min_b);
    if (next - a).abs() < 1e-9 {
        return tree.clone();
    }
    let mut sizes = sizes.clone();
    sizes[index] = next / avail;
    sizes[index + 1] = (a + bb - next) / avail;
    replace_at(tree, path, LayoutNode::Split { dir: *dir, children: children.clone(), sizes })
}

/// Tailles recalées pour que chaque enfant atteigne sa taille minimale quand la boîte
/// le permet ; un split trop petit pour tous ses minimums est laissé tel quel.
pub fn fit_layout(tree: &LayoutNode, b: Rect) -> LayoutNode {
    let LayoutNode::Split { dir, children, sizes } = tree else { return tree.clone() };
    let row = *dir == Dir::Row;
    let n = children.len();
    let avail = (if row { b.width } else { b.height }) - GAP * (n as f64 - 1.0);
    let mins: Vec<f64> = children.iter().map(|c| if row { min_size(c).0 } else { min_size(c).1 }).collect();
    let total: f64 = mins.iter().sum();
    let mut sizes = sizes.clone();
    if avail > 0.0 && total <= avail + 1e-6 {
        let px: Vec<f64> = sizes.iter().map(|s| s * avail).collect();
        if px.iter().zip(&mins).any(|(p, m)| *p < m - EPS) {
            let short: Vec<bool> = px.iter().zip(&mins).map(|(p, m)| p < m).collect();
            let deficit: f64 = (0..n).filter(|&i| short[i]).map(|i| mins[i] - px[i]).sum();
            let slack: f64 = (0..n).filter(|&i| !short[i]).map(|i| px[i] - mins[i]).sum();
            sizes = (0..n)
                .map(|i| if short[i] { mins[i] } else { px[i] - ((px[i] - mins[i]) / slack) * deficit } / avail)
                .collect();
        }
    }
    let rects = child_rects(*dir, &sizes, n, b);
    let children = children.iter().zip(rects).map(|(c, r)| fit_layout(c, r)).collect();
    LayoutNode::Split { dir: *dir, children, sizes }
}

/// Vrai si `target` peut être divisé du côté `edge` en gardant les deux groupes
/// au-dessus du minimum sur l'axe de la division.
pub fn can_split(tree: &LayoutNode, target: GroupId, edge: Edge, b: Rect) -> bool {
    if !contains(tree, target) {
        return false;
    }
    let tmp = group_ids(tree).into_iter().max().unwrap_or(0) + 1;
    let boxes = layout_boxes(&split_group(tree, target, edge, tmp), b);
    let (Some(a), Some(c)) = (boxes.get(&target), boxes.get(&tmp)) else { return false };
    match edge_dir(edge) {
        Dir::Row => a.width >= MIN_GROUP_WIDTH - 1e-6 && c.width >= MIN_GROUP_WIDTH - 1e-6,
        Dir::Column => a.height >= MIN_GROUP_HEIGHT - 1e-6 && c.height >= MIN_GROUP_HEIGHT - 1e-6,
    }
}

// --- Navigation ----------------------------------------------------------------

/// Ids de gauche à droite puis de haut en bas : lignes par y (avec tolérance), puis x.
pub fn reading_order(tree: &LayoutNode, b: Rect) -> Vec<GroupId> {
    let mut items = layout_list(tree, b);
    items.sort_by(|p, q| p.1.y.total_cmp(&q.1.y).then(p.1.x.total_cmp(&q.1.x)));
    let mut rows: Vec<(f64, Vec<(GroupId, Rect)>)> = Vec::new();
    for it in items {
        match rows.last_mut() {
            Some(last) if (it.1.y - last.0).abs() <= EPS * 4.0 => last.1.push(it),
            _ => rows.push((it.1.y, vec![it])),
        }
    }
    rows.into_iter()
        .flat_map(|(_, mut r)| {
            r.sort_by(|p, q| p.1.x.total_cmp(&q.1.x));
            r.into_iter().map(|it| it.0)
        })
        .collect()
}

/// Groupe adjacent à `id` dans `direction` (séparé au plus par un interstice), qui
/// recouvre le plus `id` sur l'autre axe.
pub fn neighbor(tree: &LayoutNode, id: GroupId, direction: Edge, b: Rect) -> Option<GroupId> {
    let boxes = layout_list(tree, b);
    let r = boxes.iter().find(|(g, _)| *g == id)?.1;
    let mut best = None;
    let mut best_overlap = 0.0;
    for (cid, c) in &boxes {
        if *cid == id {
            continue;
        }
        let v = (r.y + r.height).min(c.y + c.height) - r.y.max(c.y);
        let h = (r.x + r.width).min(c.x + c.width) - r.x.max(c.x);
        let (dist, overlap) = match direction {
            Edge::Right => (c.x - (r.x + r.width), v),
            Edge::Left => (r.x - (c.x + c.width), v),
            Edge::Bottom => (c.y - (r.y + r.height), h),
            Edge::Top => (r.y - (c.y + c.height), h),
        };
        if dist < -EPS || dist > GAP + EPS || overlap <= EPS {
            continue;
        }
        if overlap > best_overlap + 1e-9 {
            best = Some(*cid);
            best_overlap = overlap;
        }
    }
    best
}

// --- Session -------------------------------------------------------------------

const MAX_DEPTH: usize = 32;

impl LayoutNode {
    /// Forme JSON de la session (`{kind:"group",id}` / `{kind:"split",dir,children,sizes}`).
    pub fn to_json(&self) -> Value {
        match self {
            LayoutNode::Group(id) => json!({ "kind": "group", "id": id }),
            LayoutNode::Split { dir, children, sizes } => json!({
                "kind": "split",
                "dir": if *dir == Dir::Row { "row" } else { "column" },
                "children": children.iter().map(|c| c.to_json()).collect::<Vec<_>>(),
                "sizes": sizes,
            }),
        }
    }
}

/// Lit un arbre venu d'une session, de façon tolérante : formes invalides → `None` ;
/// groupes inconnus de `known` ou en double → retirés ; tailles corrigées ; normalisé.
pub fn parse_layout(json: &Value, known: Option<&HashSet<GroupId>>) -> Option<LayoutNode> {
    struct P<'a> {
        known: Option<&'a HashSet<GroupId>>,
        seen: HashSet<GroupId>,
        invalid: bool,
    }
    fn walk(p: &mut P, v: &Value, depth: usize) -> Option<LayoutNode> {
        if p.invalid {
            return None;
        }
        let Some(o) = v.as_object().filter(|_| depth <= MAX_DEPTH) else {
            p.invalid = true;
            return None;
        };
        match o.get("kind").and_then(Value::as_str) {
            Some("group") => {
                let id = o
                    .get("id")
                    .and_then(Value::as_f64)
                    .filter(|f| f.is_finite() && f.fract() == 0.0 && *f >= 0.0)
                    .map(|f| f as u64);
                let Some(id) = id else {
                    p.invalid = true;
                    return None;
                };
                if p.known.is_some_and(|k| !k.contains(&id)) || p.seen.contains(&id) {
                    return None;
                }
                p.seen.insert(id);
                Some(single(id))
            }
            Some("split") => {
                let dir = match o.get("dir").and_then(Value::as_str) {
                    Some("row") => Dir::Row,
                    Some("column") => Dir::Column,
                    _ => {
                        p.invalid = true;
                        return None;
                    }
                };
                let Some(list) = o.get("children").and_then(Value::as_array) else {
                    p.invalid = true;
                    return None;
                };
                let raw: Vec<Option<f64>> = match o.get("sizes").and_then(Value::as_array) {
                    Some(s) if s.len() == list.len() => s.iter().map(Value::as_f64).collect(),
                    _ => vec![None; list.len()],
                };
                let mut children = Vec::new();
                let mut sizes = Vec::new();
                for (i, c) in list.iter().enumerate() {
                    if let Some(n) = walk(p, c, depth + 1) {
                        children.push(n);
                        sizes.push(raw[i]);
                    }
                }
                if p.invalid || children.is_empty() {
                    return None;
                }
                let n = children.len();
                Some(LayoutNode::Split { dir, children, sizes: fix_sizes(&sizes, n) })
            }
            _ => {
                p.invalid = true;
                None
            }
        }
    }
    let mut p = P { known, seen: HashSet::new(), invalid: false };
    let tree = walk(&mut p, json, 0);
    if p.invalid {
        return None;
    }
    normalize(&tree?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn g(id: GroupId) -> LayoutNode {
        single(id)
    }
    fn row(children: Vec<LayoutNode>, sizes: Option<Vec<f64>>) -> LayoutNode {
        let n = children.len();
        LayoutNode::Split { dir: Dir::Row, children, sizes: sizes.unwrap_or(vec![1.0 / n as f64; n]) }
    }
    fn col(children: Vec<LayoutNode>, sizes: Option<Vec<f64>>) -> LayoutNode {
        let n = children.len();
        LayoutNode::Split { dir: Dir::Column, children, sizes: sizes.unwrap_or(vec![1.0 / n as f64; n]) }
    }
    const BOX: Rect = Rect { x: 0.0, y: 0.0, width: 1000.0, height: 600.0 };
    fn l() -> LayoutNode {
        row(vec![g(1), col(vec![g(2), g(3)], None)], None)
    }
    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-3
    }
    fn sizes(n: &LayoutNode) -> Vec<f64> {
        match n {
            LayoutNode::Split { sizes, .. } => sizes.clone(),
            _ => panic!("split attendu"),
        }
    }
    fn well_formed(n: &LayoutNode, parent: Option<Dir>) {
        if let LayoutNode::Split { dir, children, sizes } = n {
            assert!(children.len() >= 2);
            assert_eq!(sizes.len(), children.len());
            assert!((sizes.iter().sum::<f64>() - 1.0).abs() < 1e-9);
            assert!(sizes.iter().all(|s| *s > 0.0));
            assert_ne!(Some(*dir), parent);
            children.iter().for_each(|c| well_formed(c, Some(*dir)));
        }
    }

    #[test]
    fn bases() {
        assert_eq!(group_ids(&row(vec![g(1), col(vec![g(2), g(3)], None), g(4)], None)), vec![1, 2, 3, 4]);
        assert!(contains(&l(), 3));
        assert!(!contains(&l(), 9));
        assert_eq!(find_path(&l(), 3), Some(vec![1, 1]));
        assert_eq!(find_path(&g(1), 1), Some(vec![]));
        assert_eq!(node_at(&l(), &[1, 0]), Some(&g(2)));
        assert_eq!(node_at(&l(), &[5]), None);
        assert_eq!(node_at(&l(), &[0, 0]), None);
    }

    #[test]
    fn normalisation() {
        assert_eq!(normalize(&row(vec![g(1)], Some(vec![1.0]))), Some(g(1)));
        assert_eq!(normalize(&row(vec![], Some(vec![]))), None);
        let t = row(vec![g(1), col(vec![], Some(vec![])), g(2)], Some(vec![0.25, 0.5, 0.25]));
        assert_eq!(normalize(&t), Some(row(vec![g(1), g(2)], Some(vec![0.5, 0.5]))));
        let t = row(vec![g(1), row(vec![g(2), g(3)], Some(vec![0.25, 0.75]))], Some(vec![0.5, 0.5]));
        let n = normalize(&t).unwrap();
        assert_eq!(group_ids(&n), vec![1, 2, 3]);
        let s = sizes(&n);
        assert!(close(s[0], 0.5) && close(s[1], 0.125) && close(s[2], 0.375));
        let n = normalize(&row(vec![g(1), g(2), g(3)], Some(vec![f64::NAN, -1.0, 2.0]))).unwrap();
        assert!(sizes(&n).iter().all(|s| close(*s, 1.0 / 3.0)));
        assert_eq!(sizes(&normalize(&row(vec![g(1), g(2)], Some(vec![3.0, 1.0]))).unwrap()), vec![0.75, 0.25]);
    }

    #[test]
    fn normalisation_profonde() {
        let t = row(
            vec![
                col(vec![row(vec![col(vec![g(1)], Some(vec![1.0])), g(2)], Some(vec![0.5, 0.5]))], Some(vec![1.0])),
                row(
                    vec![row(vec![g(3)], Some(vec![1.0])), col(vec![g(4), col(vec![g(5), g(6)], None)], None)],
                    Some(vec![0.5, 0.5]),
                ),
            ],
            Some(vec![0.5, 0.5]),
        );
        let n = normalize(&t).unwrap();
        well_formed(&n, None);
        assert_eq!(group_ids(&n), vec![1, 2, 3, 4, 5, 6]);
        let LayoutNode::Split { children, sizes, .. } = &n else { panic!() };
        assert_eq!(children.len(), 4);
        assert!(sizes.iter().all(|s| close(*s, 0.25)));
        let s = super::tests::sizes(&children[3]);
        assert!(close(s[0], 0.5) && close(s[1], 0.25) && close(s[2], 0.25));
    }

    #[test]
    fn division() {
        assert_eq!(split_group(&g(1), 1, Edge::Right, 2), row(vec![g(1), g(2)], Some(vec![0.5, 0.5])));
        assert_eq!(split_group(&g(1), 1, Edge::Left, 2), row(vec![g(2), g(1)], Some(vec![0.5, 0.5])));
        assert_eq!(split_group(&g(1), 1, Edge::Top, 2), col(vec![g(2), g(1)], Some(vec![0.5, 0.5])));
        assert_eq!(split_group(&g(1), 1, Edge::Bottom, 2), col(vec![g(1), g(2)], Some(vec![0.5, 0.5])));
        let t = row(vec![g(1), g(2)], Some(vec![0.6, 0.4]));
        assert_eq!(split_group(&t, 1, Edge::Right, 3), row(vec![g(1), g(3), g(2)], Some(vec![0.3, 0.3, 0.4])));
        assert_eq!(split_group(&t, 2, Edge::Left, 3), row(vec![g(1), g(3), g(2)], Some(vec![0.6, 0.2, 0.2])));
        assert_eq!(
            split_group(&t, 2, Edge::Bottom, 3),
            row(vec![g(1), col(vec![g(2), g(3)], Some(vec![0.5, 0.5]))], Some(vec![0.6, 0.4]))
        );
        assert_eq!(split_group(&t, 9, Edge::Right, 3), t);
        assert_eq!(split_group(&t, 1, Edge::Right, 2), t);
    }

    #[test]
    fn retrait() {
        assert_eq!(remove_group(&g(1), 1), None);
        let t = row(vec![g(1), g(2)], None);
        assert_eq!(remove_group(&t, 9), Some(t.clone()));
        assert_eq!(remove_group(&t, 1), Some(g(2)));
        let n = remove_group(&row(vec![g(1), g(2), g(3)], Some(vec![0.2, 0.5, 0.3])), 2).unwrap();
        let s = sizes(&n);
        assert!(close(s[0], 0.7) && close(s[1], 0.3));
        let n = remove_group(&row(vec![g(1), g(2), g(3)], Some(vec![0.2, 0.5, 0.3])), 1).unwrap();
        assert_eq!(group_ids(&n), vec![2, 3]);
        let s = sizes(&n);
        assert!(close(s[0], 0.7) && close(s[1], 0.3));
        let t = row(vec![g(1), col(vec![g(2), row(vec![g(3), g(4)], None)], Some(vec![0.5, 0.5]))], Some(vec![0.5, 0.5]));
        let n = remove_group(&t, 2).unwrap();
        well_formed(&n, None);
        assert_eq!(n, row(vec![g(1), g(3), g(4)], Some(vec![0.5, 0.25, 0.25])));
    }

    #[test]
    fn deplacement_de_groupe() {
        let n = move_group(&row(vec![g(1), g(2), g(3)], None), 1, 3, Edge::Right);
        assert_eq!(group_ids(&n), vec![2, 3, 1]);
        well_formed(&n, None);
        assert_eq!(move_group(&row(vec![g(1), g(2)], None), 1, 2, Edge::Bottom), col(vec![g(2), g(1)], Some(vec![0.5, 0.5])));
        let t = row(vec![g(1), g(2)], None);
        assert_eq!(move_group(&t, 1, 1, Edge::Right), t);
        assert_eq!(move_group(&t, 9, 1, Edge::Right), t);
    }

    #[test]
    fn geometrie() {
        assert_eq!(layout_boxes(&g(1), BOX)[&1], BOX);
        let b = layout_boxes(&row(vec![g(1), g(2)], None), BOX);
        let half = (1000.0 - GAP) / 2.0;
        assert_eq!(b[&1], Rect::new(0.0, 0.0, half, 600.0));
        assert_eq!(b[&2], Rect::new(half + GAP, 0.0, half, 600.0));
        let b = layout_boxes(&l(), Rect::new(10.0, 20.0, 1000.0 + GAP, 600.0 + GAP));
        assert_eq!(b[&1], Rect::new(10.0, 20.0, 500.0, 600.0 + GAP));
        assert_eq!(b[&2], Rect::new(510.0 + GAP, 20.0, 500.0, 300.0));
        assert_eq!(b[&3], Rect::new(510.0 + GAP, 320.0 + GAP, 500.0, 300.0));
        let s = split_boxes(&l(), Rect::new(0.0, 0.0, 1000.0 + GAP, 600.0 + GAP));
        assert_eq!(s.len(), 2);
        assert_eq!(s[1].path, vec![1]);
        assert_eq!(s[1].dir, Dir::Column);
        assert_eq!(s[1].rect, Rect::new(500.0 + GAP, 0.0, 500.0, 600.0 + GAP));
        assert_eq!(s[1].child_rects[1], Rect::new(500.0 + GAP, 300.0 + GAP, 500.0, 300.0));
        assert!(split_boxes(&g(1), BOX).is_empty());
        assert_eq!(min_size(&row(vec![g(1), g(2)], None)), (2.0 * MIN_GROUP_WIDTH + GAP, MIN_GROUP_HEIGHT));
        assert_eq!(min_size(&l()), (2.0 * MIN_GROUP_WIDTH + GAP, 2.0 * MIN_GROUP_HEIGHT + GAP));
    }

    #[test]
    fn redimensionnement() {
        let b = Rect::new(0.0, 0.0, 1000.0 + GAP, 600.0 + GAP);
        let s = sizes(&resize(&row(vec![g(1), g(2)], None), &[], 0, 100.0, b));
        assert!(close(s[0], 0.6) && close(s[1], 0.4));
        let s = sizes(&resize(&row(vec![g(1), g(2)], None), &[], 0, 10_000.0, b));
        assert!(close(s[1] * 1000.0, MIN_GROUP_WIDTH));
        let s = sizes(&resize(&row(vec![g(1), g(2)], None), &[], 0, -10_000.0, b));
        assert!(close(s[0] * 1000.0, MIN_GROUP_WIDTH));
        let t2 = row(vec![g(1), col(vec![g(2), row(vec![g(3), g(4)], None)], None)], None);
        let s = sizes(&resize(&t2, &[], 0, 10_000.0, b));
        assert!(close(s[1] * 1000.0, 2.0 * MIN_GROUP_WIDTH + GAP));
        let n = resize(&l(), &[1], 0, 60.0, b);
        assert!(close(sizes(node_at(&n, &[1]).unwrap())[0] * 600.0, 360.0));
        let s = sizes(&resize(&row(vec![g(1), g(2), g(3)], Some(vec![0.4, 0.3, 0.3])), &[], 1, 50.0, Rect::new(0.0, 0.0, 1000.0 + 2.0 * GAP, 600.0)));
        assert!(close(s[0], 0.4) && close(s[1], 0.35) && close(s[2], 0.25));
        let t = row(vec![g(1), g(2)], None);
        assert_eq!(resize(&t, &[], 0, 50.0, Rect::new(0.0, 0.0, 400.0, 600.0)), t);
        assert_eq!(resize(&t, &[3], 0, 50.0, b), t);
        assert_eq!(resize(&t, &[], 1, 50.0, b), t);
        assert_eq!(resize(&t, &[], 0, 0.0, b), t);
        assert_eq!(resize(&t, &[], 0, f64::NAN, b), t);
        let t = row(vec![g(1), g(2)], Some(vec![0.76, 0.24]));
        assert_eq!(resize(&t, &[], 0, 30.0, b), t);
    }

    #[test]
    fn division_possible() {
        assert!(can_split(&g(1), 1, Edge::Right, BOX));
        let narrow = Rect::new(0.0, 0.0, 2.0 * MIN_GROUP_WIDTH + GAP - 1.0, 600.0);
        assert!(!can_split(&g(1), 1, Edge::Right, narrow));
        assert!(!can_split(&g(1), 1, Edge::Left, narrow));
        assert!(can_split(&g(1), 1, Edge::Bottom, narrow));
        let exact = Rect::new(0.0, 0.0, 2.0 * MIN_GROUP_WIDTH + GAP, 2.0 * MIN_GROUP_HEIGHT + GAP);
        assert!(can_split(&g(1), 1, Edge::Right, exact));
        assert!(can_split(&g(1), 1, Edge::Top, exact));
        let t = row(vec![g(1), g(2)], Some(vec![0.8, 0.2]));
        assert!(can_split(&t, 1, Edge::Right, BOX));
        assert!(!can_split(&t, 2, Edge::Right, BOX));
        assert!(!can_split(&g(1), 9, Edge::Right, BOX));
    }

    #[test]
    fn navigation() {
        assert_eq!(reading_order(&l(), BOX), vec![1, 2, 3]);
        assert_eq!(reading_order(&col(vec![row(vec![g(3), g(4)], None), row(vec![g(1), g(2)], None)], None), BOX), vec![3, 4, 1, 2]);
        assert_eq!(reading_order(&row(vec![col(vec![g(1), g(2)], None), g(3)], None), BOX), vec![1, 3, 2]);
        let t = row(vec![col(vec![g(1), g(2)], Some(vec![0.3, 0.7])), col(vec![g(3), g(4)], Some(vec![0.6, 0.4]))], None);
        assert_eq!(reading_order(&t, BOX), vec![1, 3, 2, 4]);
        let t = row(vec![col(vec![g(1), g(2)], Some(vec![0.5, 0.5])), col(vec![g(3), g(4)], Some(vec![0.4999999, 0.5000001]))], None);
        assert_eq!(reading_order(&t, BOX), vec![1, 3, 2, 4]);
        assert_eq!(neighbor(&l(), 1, Edge::Right, BOX), Some(2));
        assert_eq!(neighbor(&l(), 2, Edge::Left, BOX), Some(1));
        assert_eq!(neighbor(&l(), 3, Edge::Left, BOX), Some(1));
        assert_eq!(neighbor(&l(), 2, Edge::Bottom, BOX), Some(3));
        assert_eq!(neighbor(&l(), 3, Edge::Top, BOX), Some(2));
        assert_eq!(neighbor(&l(), 1, Edge::Left, BOX), None);
        assert_eq!(neighbor(&l(), 2, Edge::Right, BOX), None);
        let t = row(vec![g(1), col(vec![g(2), g(3)], Some(vec![0.3, 0.7]))], None);
        assert_eq!(neighbor(&t, 1, Edge::Right, BOX), Some(3));
        let t2 = row(vec![col(vec![g(1), g(2)], Some(vec![0.6, 0.4])), col(vec![g(3), g(4)], Some(vec![0.2, 0.8]))], None);
        assert_eq!(neighbor(&t2, 1, Edge::Right, BOX), Some(4));
        assert_eq!(neighbor(&t2, 4, Edge::Left, BOX), Some(2));
        assert_eq!(neighbor(&t2, 3, Edge::Left, BOX), Some(1));
        assert_eq!(neighbor(&row(vec![g(1), g(2), g(3)], None), 9, Edge::Left, BOX), None);
    }

    #[test]
    fn lecture_de_session() {
        let t = row(vec![g(1), col(vec![g(2), g(3)], Some(vec![0.4, 0.6]))], Some(vec![0.5, 0.5]));
        assert_eq!(parse_layout(&t.to_json(), None), Some(t));
        for bad in [
            json!(null),
            json!(42),
            json!("row"),
            json!([]),
            json!({}),
            json!({"kind": "leaf", "id": 1}),
            json!({"kind": "group"}),
            json!({"kind": "group", "id": "1"}),
            json!({"kind": "group", "id": 1.5}),
            json!({"kind": "split", "dir": "diagonal", "children": [g(1).to_json(), g(2).to_json()], "sizes": [0.5, 0.5]}),
            json!({"kind": "split", "dir": "row", "children": "nope", "sizes": []}),
            json!({"kind": "split", "dir": "row", "children": [], "sizes": []}),
            json!({"kind": "split", "dir": "row", "children": [g(1).to_json(), {"kind": "x"}], "sizes": [0.5, 0.5]}),
        ] {
            assert_eq!(parse_layout(&bad, None), None, "{bad}");
        }
        let mut n = g(1).to_json();
        for i in 0..100 {
            n = json!({"kind": "split", "dir": if i % 2 == 1 { "row" } else { "column" }, "children": [n, g(i + 2).to_json()], "sizes": [0.5, 0.5]});
        }
        assert_eq!(parse_layout(&n, None), None);
        let a = parse_layout(&json!({"kind": "split", "dir": "row", "children": [g(1).to_json(), g(2).to_json()]}), None).unwrap();
        assert_eq!(sizes(&a), vec![0.5, 0.5]);
        let c = parse_layout(&json!({"kind": "split", "dir": "column", "children": [g(1).to_json(), g(2).to_json()], "sizes": [3, "x"]}), None).unwrap();
        assert_eq!(sizes(&c), vec![0.5, 0.5]);
        let d = parse_layout(&json!({"kind": "split", "dir": "column", "children": [g(1).to_json(), g(2).to_json()], "sizes": [6, 2]}), None).unwrap();
        assert_eq!(sizes(&d), vec![0.75, 0.25]);
        let t = json!({"kind": "split", "dir": "row", "children": [g(1).to_json(), g(2).to_json(), g(1).to_json()], "sizes": [0.25, 0.25, 0.5]});
        assert_eq!(parse_layout(&t, None), Some(row(vec![g(1), g(2)], Some(vec![0.5, 0.5]))));
        assert_eq!(parse_layout(&t, Some(&HashSet::from([2, 5]))), Some(g(2)));
        assert_eq!(parse_layout(&t, Some(&HashSet::from([7]))), None);
    }

    #[test]
    fn recalage() {
        let b = Rect::new(0.0, 0.0, 1130.0 + 2.0 * GAP, 600.0);
        let t = row(vec![g(1), g(2), g(3)], Some(vec![0.2, 0.5, 0.3]));
        let n = fit_layout(&t, b);
        well_formed(&n, None);
        let bx = layout_boxes(&n, b);
        assert!(close(bx[&1].width, MIN_GROUP_WIDTH));
        assert!(close(bx[&2].width, 565.0 - (325.0 / 424.0) * 14.0));
        let t = row(vec![g(1), g(2)], Some(vec![0.5, 0.5]));
        assert_eq!(fit_layout(&t, BOX), t);
        let tight = row(vec![g(1), g(2), g(3)], Some(vec![0.1, 0.45, 0.45]));
        assert_eq!(fit_layout(&tight, Rect::new(0.0, 0.0, 600.0, 600.0)), tight);
        let b = Rect::new(0.0, 0.0, 1000.0, 400.0);
        let t = row(vec![g(1), col(vec![g(2), g(3)], Some(vec![0.1, 0.9]))], Some(vec![0.5, 0.5]));
        let bx = layout_boxes(&fit_layout(&t, b), b);
        assert!(close(bx[&2].height, MIN_GROUP_HEIGHT));
        assert!(bx[&3].height >= MIN_GROUP_HEIGHT);
    }
}
