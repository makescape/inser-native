//! La liste continue du panneau Changements (FS-07), sans vue : les lignes montrées d'un fichier
//! (espaces ignorés ou non, blocs masqués chargés), les séparateurs « 13 lignes non modifiées », le
//! mot changé dans une paire de lignes, et l'ordre des éléments de tous les fichiers.
//!
//! Une ligne montrée garde sa place dans le diff transmis ([`ShownRows::origin`]) : une remarque ne
//! vise jamais une ligne que le diff de session ne porte pas.

use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::Arc;

use inser_core::git::compare::Part;
use inser_core::git::read_lines::LineBlock;

use super::code_lines::{ChangeKind, DiffFile, DiffRow, LineKey, LineKind, SplitRow, split_rows};
use super::files::compare::{Layout, ScopeView};
use crate::compose::notes::{self, NoteSide};
use crate::compose::notes::hidden::{BlockRequest, FolderBlock, HiddenRefusal};
use crate::harness::{Changes, DiffKind, DiffLine};

/// L'identité d'un fichier de la liste. En portée locale, un même chemin peut y être deux fois :
/// indexé et modifié.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FileKey {
    pub part: Option<Part>,
    pub path: String,
}

impl FileKey {
    pub fn of(file: &DiffFile) -> Self {
        Self { part: file.part, path: file.path.clone() }
    }
}

/// Des lignes masquées lues dans le dépôt : leurs premiers numéros, avant et après.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedBlock {
    pub old: u32,
    pub new: u32,
    pub lines: Vec<String>,
}

/// Ce qui a été lu des blocs masqués d'un fichier.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Expanded {
    pub blocks: Vec<LoadedBlock>,
    /// La dernière ligne du fichier (numéro d'après), une fois sa fin lue.
    pub end: Option<u32>,
}

impl Expanded {
    /// Ce qui en reste valable quand le diff `was` d'un fichier devient `now`, depuis la même base. Une ligne
    /// que `now` ne montre toujours pas n'est pas modifiée : elle a encore le texte de la base, et son
    /// numéro d'avant dit où elle est maintenant.
    pub fn carried(&self, was: &DiffFile, now: &DiffFile) -> Self {
        if was.old_path != now.old_path {
            return Self::default();
        }
        let hidden = |file: &DiffFile| ShownRows::new(file, false, &Self::default()).gaps;
        let gaps = hidden(now);
        let mut blocks: Vec<LoadedBlock> = Vec::new();
        for block in &self.blocks {
            for (old, text) in (block.old..).zip(&block.lines) {
                let Some(gap) = gaps.iter().find(|g| g.old <= old && g.count.is_none_or(|n| old - g.old < n)) else { continue };
                let new = gap.new + (old - gap.old);
                match blocks.last_mut() {
                    Some(b) if b.old + b.lines.len() as u32 == old && b.new + b.lines.len() as u32 == new => b.lines.push(text.clone()),
                    _ => blocks.push(LoadedBlock { old, new, lines: vec![text.clone()] }),
                }
            }
        }
        // La fin du fichier, comptée avant : elle ne vaut que si les deux diffs s'arrêtent avant elle.
        let tail = |gaps: &[Gap]| gaps.last().filter(|g| g.edge == GapEdge::Bottom).map(|g| (g.old, g.new));
        let end = self.end.and_then(|end| {
            let ((was_old, was_new), (old, new)) = (tail(&hidden(was))?, tail(&gaps)?);
            (end + 1 + was_old).checked_sub(was_new + old).map(|left| new + left - 1)
        });
        Self { blocks, end }
    }
}

/// Où tombe un bloc non modifié : avant la première ligne, entre deux, ou après la dernière.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GapEdge {
    Top,
    Middle,
    Bottom,
}

/// Un bloc de lignes non modifiées que le diff ne montre pas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gap {
    /// La ligne montrée avant laquelle il se place (leur nombre : après la dernière).
    pub before: usize,
    pub edge: GapEdge,
    /// Ses premiers numéros, avant et après.
    pub old: u32,
    pub new: u32,
    /// `None` : jusqu'à la fin du fichier, dont la longueur est inconnue.
    pub count: Option<u32>,
}

/// Lignes chargées d'un clic sur un séparateur.
pub const GAP_STEP: u32 = 100;

impl Gap {
    /// Les lignes à lire d'un clic : décalage depuis le début du bloc, et nombre. Au-dessus du
    /// premier changement, les plus proches de lui ; ailleurs, la suite de ce qui précède.
    pub fn step(&self) -> (u32, u32) {
        match self.count {
            None => (0, GAP_STEP),
            Some(n) if n <= GAP_STEP => (0, n),
            Some(n) if self.edge == GapEdge::Top => (n - GAP_STEP, GAP_STEP),
            Some(_) => (0, GAP_STEP),
        }
    }
}

/// Dans un relevé de tour Bash, les deux versions sont déjà complètes. Ne garder que
/// les numéros dépliés permet de reprendre le texte et son origine dans ce même relevé.
pub struct TurnContext {
    before: Vec<bool>,
    after: Vec<bool>,
}

impl TurnContext {
    pub fn new(file: &DiffFile) -> Self {
        let numbers = || vec![false; file.rows.len() + 1];
        Self { before: numbers(), after: numbers() }
    }

    /// Conserve aussi les lignes d'une remarque retrouvée dans le brouillon.
    pub fn reveal(&mut self, side: NoteSide, first: u32, last: u32) -> bool {
        let numbers = if side == NoteSide::Before { &mut self.before } else { &mut self.after };
        let Some(range) = numbers.get_mut(first as usize..=last as usize) else { return false };
        let changed = range.contains(&false);
        range.fill(true);
        changed
    }

    pub fn expand(&mut self, gap: Gap) {
        let (skip, count) = gap.step();
        let first = gap.new + skip;
        self.reveal(NoteSide::After, first, first + count - 1);
    }

    fn visible(&self, row: &DiffRow) -> bool {
        let kept = |n: u32, numbers: &[bool]| numbers.get(n as usize) == Some(&true);
        row.new.is_some_and(|n| kept(n, &self.after)) || row.old.is_some_and(|n| kept(n, &self.before))
    }

    /// Même contexte que le diff Git (-U3). La dernière ligne est connue ici,
    /// y compris si le dernier changement est plus près de la fin que du début.
    fn fold(&self, lines: &mut Vec<Line>) -> u32 {
        const CONTEXT: usize = 3;
        let last = lines.iter().rev().find_map(|line| line.row.new).unwrap_or(0);
        let mut keep = vec![false; lines.len()];
        for (i, line) in lines.iter().enumerate() {
            if line.row.kind != LineKind::Context {
                keep[i.saturating_sub(CONTEXT)..(i + CONTEXT + 1).min(lines.len())].fill(true);
            } else if self.visible(&line.row) {
                keep[i] = true;
            }
        }
        let mut keep = keep.into_iter();
        lines.retain(|_| keep.next() == Some(true));
        last
    }
}

/// Où lire les lignes masquées d'un fichier : un commit du dossier, immuable, sinon son fichier tel
/// qu'il est, quand le côté « après » du diff est l'état courant. D'un côté ou de l'autre, une ligne
/// non modifiée a le même texte.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GapSource {
    repo: String,
    checkout: Option<Arc<crate::review::folder::SessionCheckout>>,
    rev: Option<String>,
    path: String,
    side: NoteSide,
    /// Les lignes « après » du diff, que le fichier du dossier doit encore avoir ; `None` : seul le
    /// commit fait foi.
    visible: Option<Arc<[(u32, String)]>>,
}

fn after_lines(file: &DiffFile) -> Arc<[(u32, String)]> {
    file.rows.iter().filter_map(|r| r.new.map(|n| (n, r.text.clone()))).collect()
}

impl GapSource {
    /// Dans le diff de session : à son dernier point, ou dans le dossier, dont il est l'état. Bash n'a
    /// pas de point : son diff finit à la copie de travail.
    pub fn of_session(changes: &Changes, file: &DiffFile) -> Option<Self> {
        let rev = notes::bounds(changes).map(|(_, head)| head);
        (!changes.repo.is_empty()).then(|| Self {
            repo: changes.repo.clone(), checkout: None, rev, path: file.path.clone(), side: NoteSide::After, visible: Some(after_lines(file)),
        })
    }

    /// Dans une autre portée : à sa tête, dans le dossier pour la copie de travail, à la base pour
    /// l'index. `point` : le dernier point de la session, dont le dossier est l'état. `None` : les
    /// bornes sont d'anciens points, dans l'historique du harness ([`ScopeView::private`]).
    pub fn of_scope(view: &ScopeView, file: &DiffFile, point: Option<&str>) -> Option<Self> {
        if view.measured() {
            return None;
        }
        let path = file.path.clone();
        let after = |rev: Option<String>, visible| {
            // Les commits publics sont dans le dépôt commun. Le contenu
            // non indexé n'existe, lui, que dans le dossier vérifié.
            let repo = match (&view.checkout, &rev) {
                (Some(copy), None) => copy.folder().to_owned(),
                _ => view.repo.clone(),
            };
            Some(Self { repo, checkout: view.checkout.clone(), rev, path: path.clone(), side: NoteSide::After, visible })
        };
        match view.head.oid.clone() {
            Some(rev) if !view.private => after(Some(rev), None),
            Some(rev) => (point == Some(rev.as_str())).then(|| after(None, Some(after_lines(file))))?,
            None if file.part != Some(Part::Staged) => after(None, Some(after_lines(file))),
            None if view.private => None,
            None => {
                let path = file.old_path.clone().unwrap_or(path.clone());
                Some(Self {
                    repo: view.repo.clone(), checkout: view.checkout.clone(),
                    rev: Some(view.base.oid.clone()?), path, side: NoteSide::Before, visible: None,
                })
            }
        }
    }

    /// Une page du fichier lu, changements compris, à partir de sa ligne `first`.
    pub fn page(&self, first: u32) -> BlockRequest {
        BlockRequest {
            checkout: self.checkout.clone(),
            repo: self.repo.clone(),
            rev: self.rev.clone(),
            folder: self.visible.clone().map(|visible| FolderBlock { first, visible }),
            path: self.path.clone(),
            first,
            last: first + inser_core::git::read_lines::MAX_LINES - 1,
            to_end: true,
        }
    }

    /// Toutes les lignes de `side` de `file` : celles du diff, et les non modifiées, prises dans `all`, le
    /// fichier entier lu par [`Self::page`].
    pub fn side_lines(&self, file: &DiffFile, side: NoteSide, all: &[String]) -> Vec<(u32, String)> {
        let shown = ShownRows::new(file, false, &Expanded::default());
        let mut lines: BTreeMap<u32, String> = shown.rows.iter()
            .filter_map(|r| if side == NoteSide::Before { r.old } else { r.new }.map(|n| (n, r.text.clone())))
            .collect();
        for gap in unshown(&shown) {
            let start = if side == NoteSide::Before { gap.old } else { gap.new };
            let read = all.iter().skip(self.first(&gap) as usize - 1);
            for (k, text) in (0..gap.count.unwrap_or(u32::MAX)).zip(read) {
                lines.insert(start + k, text.clone());
            }
        }
        lines.into_iter().collect()
    }

    fn first(&self, gap: &Gap) -> u32 {
        match self.side {
            NoteSide::Before => gap.old,
            NoteSide::After => gap.new,
        }
    }

    /// Ce qu'un clic sur `gap` lit.
    pub fn request(&self, gap: &Gap) -> BlockRequest {
        let (skip, count) = gap.step();
        let first = self.first(gap) + skip;
        BlockRequest {
            checkout: self.checkout.clone(),
            repo: self.repo.clone(),
            rev: self.rev.clone(),
            folder: self.visible.clone().map(|visible| FolderBlock { first, visible }),
            path: self.path.clone(),
            first,
            last: first + count.max(1) - 1,
            to_end: gap.count.is_none(),
        }
    }

    /// Ce qu'il faut lire pour avoir les lignes `first..=last` de `side` que `shown` ne montre pas : par
    /// bloc non modifié, leur premier numéro de ce côté et la demande. Vide : aucune, ou une ligne
    /// n'est dans aucun bloc.
    pub fn missing(&self, shown: &ShownRows, side: NoteSide, first: u32, last: u32) -> Vec<(u32, BlockRequest)> {
        let start = |gap: &Gap, side| if side == NoteSide::Before { gap.old } else { gap.new };
        unshown(shown)
            .iter()
            .filter_map(|gap| {
                let from = start(gap, side);
                let to = gap.count.map_or(last, |n| last.min(from + n - 1));
                let from = first.max(from);
                let skipped = from.checked_sub(start(gap, side)).filter(|_| from <= to)?;
                let begin = self.first(gap) + skipped;
                let folder = self.visible.clone().map(|visible| FolderBlock { first: begin, visible });
                let request = BlockRequest {
                    checkout: self.checkout.clone(),
                    repo: self.repo.clone(), rev: self.rev.clone(), folder, path: self.path.clone(), first: begin, last: begin + (to - from), to_end: false,
                };
                Some((from, request))
            })
            .collect()
    }

    /// Range dans `expanded` les lignes lues pour `gap`, si elles répondent bien à sa demande.
    pub fn apply(&self, gap: &Gap, read: &LineBlock, expanded: &mut Expanded) -> Result<(), HiddenRefusal> {
        let asked = self.request(gap);
        let count = u32::try_from(read.lines.len()).unwrap_or(u32::MAX);
        let (skip, wanted) = gap.step();
        if !asked.answered_by(read) || count > wanted || (gap.count.is_some() && count != wanted)
        {
            return Err(HiddenRefusal::Changed);
        }
        if gap.count.is_none() {
            let left = (read.total + 1).saturating_sub(self.first(gap));
            expanded.end = Some(gap.new + left - 1);
        }
        if count > 0 {
            expanded.blocks.push(LoadedBlock { old: gap.old + skip, new: gap.new + skip, lines: read.lines.clone() });
        }
        Ok(())
    }
}

/// Les blocs non modifiés de `shown`. Un fichier sorti du diff : un seul, du début à la fin.
fn unshown(shown: &ShownRows) -> Vec<Gap> {
    if shown.rows.is_empty() {
        return vec![Gap { before: 0, edge: GapEdge::Bottom, old: 1, new: 1, count: None }];
    }
    shown.gaps.clone()
}

/// Les lignes montrées d'un fichier, et ce que chacune désigne dans le diff transmis.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ShownRows {
    pub rows: Vec<DiffRow>,
    /// Rang de chaque ligne dans le diff transmis ; `None` : lue dans le dépôt.
    pub origin: Vec<Option<usize>>,
    /// Le texte d'avant d'une ligne dont seuls les espaces ont changé.
    before: Vec<Option<String>>,
    pub split: Vec<SplitRow>,
    pub gaps: Vec<Gap>,
    /// Paires de lignes montrées comme inchangées : seuls leurs espaces diffèrent.
    pub whitespace: usize,
}

/// Au-delà, le milieu d'un bloc n'est pas rapproché : ses différences d'espaces restent montrées.
const PAIR_CELLS: usize = 200_000;

fn squeezed(text: &str) -> String {
    text.chars().filter(|c| !c.is_whitespace()).collect()
}

/// Les paires (rang dans `a`, rang dans `b`) d'une plus longue suite commune, dans l'ordre. Début et
/// fin communs d'abord : réindenter mille lignes ne coûte rien.
fn common<T: PartialEq>(a: &[T], b: &[T], max_cells: usize) -> Vec<(usize, usize)> {
    let head = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let tail = a[head..].iter().rev().zip(b[head..].iter().rev()).take_while(|(x, y)| x == y).count();
    let (mid_a, mid_b) = (&a[head..a.len() - tail], &b[head..b.len() - tail]);
    let mut pairs: Vec<(usize, usize)> = (0..head).map(|i| (i, i)).collect();
    let (n, m) = (mid_a.len(), mid_b.len());
    if n > 0 && m > 0 && n.saturating_mul(m) <= max_cells {
        let width = m + 1;
        let mut best = vec![0u32; (n + 1) * width];
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                best[i * width + j] = if mid_a[i] == mid_b[j] {
                    best[(i + 1) * width + j + 1] + 1
                } else {
                    best[(i + 1) * width + j].max(best[i * width + j + 1])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < n && j < m {
            if mid_a[i] == mid_b[j] {
                pairs.push((head + i, head + j));
                i += 1;
                j += 1;
            } else if best[(i + 1) * width + j] >= best[i * width + j + 1] {
                i += 1;
            } else {
                j += 1;
            }
        }
    }
    pairs.extend((0..tail).map(|k| (a.len() - tail + k, b.len() - tail + k)));
    pairs
}

struct Line {
    row: DiffRow,
    origin: Option<usize>,
    before: Option<String>,
}

/// Les hunks d'un diff : une suite s'arrête où la numérotation saute.
fn hunks(rows: &[DiffRow]) -> Vec<Range<usize>> {
    let mut out: Vec<Range<usize>> = Vec::new();
    let (mut old, mut new) = (None::<u32>, None::<u32>);
    let mut start = 0;
    for (i, r) in rows.iter().enumerate() {
        let jump = |now: Option<u32>, last: Option<u32>| matches!((now, last), (Some(n), Some(l)) if n != l.saturating_add(1));
        if i > start && (jump(r.old, old) || jump(r.new, new)) {
            out.push(start..i);
            start = i;
            // L'autre côté reprend plus loin aussi : son dernier numéro ne dit plus rien.
            (old, new) = (None, None);
        }
        old = r.old.or(old);
        new = r.new.or(new);
    }
    if start < rows.len() {
        out.push(start..rows.len());
    }
    out
}

/// Un hunk dont les lignes qui ne diffèrent que par leurs espaces deviennent du contexte.
fn without_spaces(rows: &[DiffRow], hunk: Range<usize>, out: &mut Vec<Line>) -> usize {
    let mut merged = 0;
    let keep = |i: usize| Line { row: rows[i].clone(), origin: Some(i), before: None };
    let mut i = hunk.start;
    while i < hunk.end {
        if rows[i].kind == LineKind::Context {
            out.push(keep(i));
            i += 1;
            continue;
        }
        let start = i;
        while i < hunk.end && rows[i].kind != LineKind::Context {
            i += 1;
        }
        let side = |kind| (start..i).filter(|&j| rows[j].kind == kind).collect::<Vec<usize>>();
        let (dels, adds) = (side(LineKind::Del), side(LineKind::Add));
        let texts = |side: &[usize]| side.iter().map(|&j| squeezed(&rows[j].text)).collect::<Vec<_>>();
        let (mut d, mut a) = (0, 0);
        for (x, y) in common(&texts(&dels), &texts(&adds), PAIR_CELLS) {
            out.extend(dels[d..x].iter().map(|&j| keep(j)));
            out.extend(adds[a..y].iter().map(|&j| keep(j)));
            let (del, add) = (&rows[dels[x]], &rows[adds[y]]);
            out.push(Line {
                row: DiffRow { old: del.old, new: add.new, kind: LineKind::Context, text: add.text.clone() },
                origin: Some(adds[y]),
                before: Some(del.text.clone()),
            });
            merged += 1;
            (d, a) = (x + 1, y + 1);
        }
        out.extend(dels[d..].iter().map(|&j| keep(j)));
        out.extend(adds[a..].iter().map(|&j| keep(j)));
    }
    merged
}

impl ShownRows {
    /// Les lignes de `file` : `ignore_spaces` retire les changements qui ne portent que sur des
    /// espaces, `expanded` insère les blocs masqués déjà lus.
    pub fn new(file: &DiffFile, ignore_spaces: bool, expanded: &Expanded) -> Self {
        Self::build(file, ignore_spaces, expanded, None)
    }

    /// Projection du relevé intégral validé par `files::compare::measurements`.
    pub fn measured(file: &DiffFile, ignore_spaces: bool, context: &TurnContext) -> Self {
        Self::build(file, ignore_spaces, &Expanded::default(), Some(context))
    }

    fn build(file: &DiffFile, ignore_spaces: bool, expanded: &Expanded, context: Option<&TurnContext>) -> Self {
        let mut lines: Vec<Line> = Vec::with_capacity(file.rows.len());
        let mut whitespace = 0;
        for hunk in hunks(&file.rows) {
            let from = lines.len();
            if !ignore_spaces {
                lines.extend(hunk.map(|i| Line { row: file.rows[i].clone(), origin: Some(i), before: None }));
                continue;
            }
            whitespace += without_spaces(&file.rows, hunk, &mut lines);
            // Plus aucun changement dans ce hunk : il rejoint les lignes non modifiées.
            if context.is_none() && lines[from..].iter().all(|l| l.row.kind == LineKind::Context) {
                lines.truncate(from);
            }
        }
        let end = if let Some(context) = context {
            Some(context.fold(&mut lines))
        } else {
            insert(&mut lines, &expanded.blocks);
            expanded.end.or_else(|| known_end(file))
        };
        let mut out = Self { whitespace, ..Self::default() };
        for l in lines {
            out.rows.push(l.row);
            out.origin.push(l.origin);
            out.before.push(l.before);
        }
        out.split = split_rows(&out.rows);
        out.gaps = gaps(&out.rows, may_continue(file), end);
        out
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Le bloc non modifié placé avant la ligne `row`.
    pub fn gap_before(&self, row: usize) -> Option<usize> {
        self.gaps.iter().position(|g| g.before == row)
    }

    /// La ligne d'en face d'une ligne retirée ou ajoutée, s'il y en a une.
    pub fn mates(&self) -> Vec<Option<usize>> {
        let mut out = vec![None; self.rows.len()];
        for pair in &self.split {
            if let (Some(l), Some(r)) = (pair.left, pair.right)
                && l != r
            {
                out[l] = Some(r);
                out[r] = Some(l);
            }
        }
        out
    }

    /// Si le filtre d'espaces a réuni deux lignes, le texte original reste celui de gauche.
    pub fn before_text(&self, row: usize) -> Option<&str> {
        self.before.get(row)?.as_deref()
    }

    /// Les lignes telles qu'une remarque les prend, et la plage `rows` parmi elles. `side` : ne
    /// garder que les lignes qui existent de ce côté, avec leur texte de ce côté.
    pub fn note_lines(&self, rows: (usize, usize), side: Option<NoteSide>) -> (Vec<DiffLine>, (usize, usize)) {
        let mut lines = Vec::with_capacity(self.rows.len());
        let (mut lo, mut hi) = (None, 0);
        for (i, r) in self.rows.iter().enumerate() {
            let absent = match side {
                Some(NoteSide::Before) => r.old.is_none(),
                Some(NoteSide::After) => r.new.is_none(),
                None => false,
            };
            if absent {
                continue;
            }
            if i >= rows.0 && i <= rows.1 {
                lo.get_or_insert(lines.len());
                hi = lines.len();
            }
            let kind = match r.kind {
                LineKind::Context => DiffKind::Context,
                LineKind::Add => DiffKind::Add,
                LineKind::Del => DiffKind::Del,
            };
            let before = self.before_text(i).filter(|_| side == Some(NoteSide::Before));
            // Une sélection dans la colonne gauche garde le numéro d'avant, y compris si elle
            // ne contient que du contexte et qu'un ajout a décalé tout le reste du fichier.
            let b = r.new.filter(|_| side != Some(NoteSide::Before)).map(i64::from);
            lines.push(DiffLine { kind, a: r.old.map(i64::from), b, text: before.unwrap_or(&r.text).into() });
        }
        (lines, (lo.unwrap_or(0), hi))
    }

    /// La ligne montrée qui porte le numéro `number` de `side`.
    pub fn row_at(&self, side: NoteSide, number: u32) -> Option<usize> {
        self.rows.iter().position(|r| match side {
            NoteSide::Before => r.old == Some(number),
            NoteSide::After => r.new == Some(number),
        })
    }

    /// La ligne montrée de même identité que `key` (`code_lines::locate`).
    pub fn locate(&self, key: LineKey) -> Option<usize> {
        super::code_lines::locate(&self.rows, key)
    }
}

/// Insère les blocs lus à leur place : avant la première ligne de numéro plus grand.
fn insert(lines: &mut Vec<Line>, loaded: &[LoadedBlock]) {
    for block in loaded {
        let at = lines
            .iter()
            .position(|l| match (l.row.new, l.row.old) {
                (Some(new), _) => new >= block.new,
                (None, Some(old)) => old >= block.old,
                (None, None) => false,
            })
            .unwrap_or(lines.len());
        let rows = block.lines.iter().zip(0u32..).map(|(text, k)| Line {
            row: DiffRow { old: Some(block.old + k), new: Some(block.new + k), kind: LineKind::Context, text: text.clone() },
            origin: None,
            before: None,
        });
        lines.splice(at..at, rows);
    }
}

/// Le fichier peut-il continuer après la dernière ligne montrée ? Pas un fichier ajouté ou supprimé
/// (montré en entier), ni un diff coupé : rien ne dit que ce qui manque est non modifié.
fn may_continue(file: &DiffFile) -> bool {
    file.omitted.is_none() && !matches!(file.change, ChangeKind::Added | ChangeKind::Deleted | ChangeKind::Untracked | ChangeKind::Conflicted)
}

/// La dernière ligne du fichier, si le diff la porte. Git entoure chaque changement d'autant de
/// lignes : moins à la fin qu'ailleurs, c'est la fin du fichier.
fn known_end(file: &DiffFile) -> Option<u32> {
    let context = |r: &&DiffRow| r.kind == LineKind::Context;
    let around = hunks(&file.rows).into_iter().map(|h| {
        let rows = &file.rows[h];
        (rows.iter().take_while(context).count(), rows.iter().rev().take_while(context).count())
    });
    let around: Vec<(usize, usize)> = around.collect();
    let most = around.iter().map(|(above, below)| *above.max(below)).max().unwrap_or(0);
    let ends = around.last().is_some_and(|(_, below)| *below < most);
    ends.then(|| file.rows.iter().filter_map(|r| r.new).max().unwrap_or(0))
}

/// Les blocs non modifiés entre les lignes montrées, d'après leurs numéros.
fn gaps(rows: &[DiffRow], open_end: bool, end: Option<u32>) -> Vec<Gap> {
    let mut out = Vec::new();
    // Les prochains numéros attendus de chaque côté.
    let (mut old, mut new) = (1u32, 1u32);
    for (i, r) in rows.iter().enumerate() {
        let hidden = match (r.new, r.old) {
            (Some(n), _) if n > new => n - new,
            (None, Some(n)) if n > old => n - old,
            _ => 0,
        };
        if hidden > 0 {
            let edge = if i == 0 { GapEdge::Top } else { GapEdge::Middle };
            out.push(Gap { before: i, edge, old, new, count: Some(hidden) });
        }
        // Un bloc non modifié avance les deux côtés d'autant.
        old = r.old.map_or(old.saturating_add(hidden), |n| n.saturating_add(1));
        new = r.new.map_or(new.saturating_add(hidden), |n| n.saturating_add(1));
    }
    let left = end.map(|end| end.saturating_add(1).saturating_sub(new));
    if open_end && !rows.is_empty() && left != Some(0) {
        out.push(Gap { before: rows.len(), edge: GapEdge::Bottom, old, new, count: left });
    }
    out
}

// ---------- le mot changé ----------

/// Jetons d'une ligne au plus pour chercher le mot changé.
const WORD_TOKENS: usize = 400;

fn tokens(text: &str) -> Vec<Range<usize>> {
    #[derive(PartialEq, Clone, Copy)]
    enum Class {
        Word,
        Space,
        Sign,
    }
    let class = |c: char| match c {
        c if c.is_alphanumeric() || c == '_' => Class::Word,
        c if c.is_whitespace() => Class::Space,
        _ => Class::Sign,
    };
    let mut out: Vec<Range<usize>> = Vec::new();
    let mut last = None;
    for (i, c) in text.char_indices() {
        let now = class(c);
        match out.last_mut() {
            Some(token) if last == Some(now) && now != Class::Sign => token.end = i + c.len_utf8(),
            _ => out.push(i..i + c.len_utf8()),
        }
        last = Some(now);
    }
    out
}

/// Les plages (en octets) qui changent d'une ligne retirée à la ligne ajoutée qui la remplace. Vides
/// quand les deux lignes n'ont rien en commun : surligner toute la ligne ne dirait rien.
pub fn changed_words(old: &str, new: &str) -> (Vec<Range<usize>>, Vec<Range<usize>>) {
    let (a, b) = (tokens(old), tokens(new));
    if a.len() > WORD_TOKENS || b.len() > WORD_TOKENS {
        return Default::default();
    }
    let words = |text: &str, of: &[Range<usize>]| of.iter().map(|r| text[r.clone()].to_string()).collect::<Vec<_>>();
    let (words_a, words_b) = (words(old, &a), words(new, &b));
    let same = common(&words_a, &words_b, WORD_TOKENS * WORD_TOKENS);
    if !same.iter().any(|(i, _)| words_a[*i].chars().any(|c| c.is_alphanumeric())) {
        return Default::default();
    }
    let rest = |text: &str, of: &[Range<usize>], kept: Vec<usize>| {
        let mut kept = kept.into_iter().peekable();
        let mut out: Vec<Range<usize>> = Vec::new();
        for (i, token) in of.iter().enumerate() {
            if kept.next_if_eq(&i).is_some() {
                continue;
            }
            match out.last_mut() {
                // Deux mots changés séparés par une espace ne font qu'une plage.
                Some(last) if text[last.end..token.start].chars().all(char::is_whitespace) => last.end = token.end,
                _ => out.push(token.clone()),
            }
        }
        out.retain(|r| !text[r.clone()].trim().is_empty());
        out
    };
    (rest(old, &a, same.iter().map(|p| p.0).collect()), rest(new, &b, same.iter().map(|p| p.1).collect()))
}

// ---------- la liste ----------

/// Un élément de la liste ; `file` : le rang du fichier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Item {
    Header { file: usize },
    /// Ce qui remplace ou complète les lignes : binaire, diff trop gros, renommage seul…
    Detail { file: usize },
    Gap { file: usize, gap: usize },
    /// Vue unifiée : la ligne montrée `row`.
    Line { file: usize, row: usize },
    /// Vue côte à côte : la paire `pair`.
    Pair { file: usize, pair: usize },
    /// La saisie d'une remarque, sous sa dernière ligne.
    Editor { file: usize },
    /// Une remarque déjà dans le brouillon : son rang parmi celles du fichier.
    Comment { file: usize, note: usize },
    /// L'espace sous un fichier déplié.
    End { file: usize },
}

impl Item {
    pub fn file(&self) -> usize {
        match *self {
            Self::Header { file } | Self::Detail { file } | Self::Gap { file, .. } | Self::Line { file, .. }
            | Self::Pair { file, .. } | Self::Editor { file } | Self::Comment { file, .. } | Self::End { file } => file,
        }
    }
}

/// Ce qu'un fichier déplié montre.
pub struct OpenFile<'a> {
    pub shown: &'a ShownRows,
    pub detail: bool,
    /// Dernière ligne visée par la saisie en cours.
    pub editor: Option<usize>,
    /// Dernière ligne de chaque remarque du brouillon.
    pub comments: Vec<usize>,
}

/// Les éléments de la liste, dans l'ordre ; `None` : un fichier replié.
pub fn items(files: &[Option<OpenFile>], layout: Layout) -> Vec<Item> {
    let mut out = Vec::new();
    for (file, open) in files.iter().enumerate() {
        out.push(Item::Header { file });
        let Some(open) = open else { continue };
        if open.detail {
            out.push(Item::Detail { file });
        }
        let below = |row: usize, out: &mut Vec<Item>| {
            out.extend(open.comments.iter().enumerate().filter(|(_, at)| **at == row).map(|(note, _)| Item::Comment { file, note }));
            if open.editor == Some(row) {
                out.push(Item::Editor { file });
            }
        };
        let mut gaps = open.shown.gaps.iter().enumerate().peekable();
        let mut gap_until = |row: usize, out: &mut Vec<Item>| {
            while let Some((gap, _)) = gaps.next_if(|(_, g)| g.before <= row) {
                out.push(Item::Gap { file, gap });
            }
        };
        match layout {
            Layout::Unified => {
                for row in 0..open.shown.rows.len() {
                    gap_until(row, &mut out);
                    out.push(Item::Line { file, row });
                    below(row, &mut out);
                }
            }
            Layout::Split => {
                for (pair, sides) in open.shown.split.iter().enumerate() {
                    if let Some(first) = sides.left.into_iter().chain(sides.right).min() {
                        gap_until(first, &mut out);
                    }
                    out.push(Item::Pair { file, pair });
                    if let Some(left) = sides.left {
                        below(left, &mut out);
                    }
                    if let Some(right) = sides.right.filter(|r| sides.left != Some(*r)) {
                        below(right, &mut out);
                    }
                }
            }
        }
        gap_until(open.shown.rows.len(), &mut out);
        out.push(Item::End { file });
    }
    out
}

/// Un fichier de test, d'après son nom ou un dossier de son chemin.
pub fn is_test_path(path: &str) -> bool {
    let lower = path.to_lowercase();
    let mut parts = lower.split(['/', '\\']).rev();
    let name = parts.next().unwrap_or_default();
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    parts.any(|dir| matches!(dir, "test" | "tests" | "__tests__" | "spec" | "specs" | "__snapshots__" | "e2e"))
        || matches!(stem, "test" | "tests")
        || [".test", ".spec", "_test", "_tests", "_spec", "-test", "-spec"].iter().any(|end| stem.ends_with(end))
        || stem.starts_with("test_")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compose::notes::plan;

    fn row(old: Option<u32>, new: Option<u32>, text: &str) -> DiffRow {
        let kind = match (old, new) {
            (Some(_), Some(_)) => LineKind::Context,
            (Some(_), None) => LineKind::Del,
            _ => LineKind::Add,
        };
        DiffRow { old, new, kind, text: text.into() }
    }

    fn view(file: &DiffFile, ignore_spaces: bool) -> ShownRows {
        ShownRows::new(file, ignore_spaces, &Expanded::default())
    }

    fn with(blocks: Vec<LoadedBlock>, end: Option<u32>) -> ShownRows {
        ShownRows::new(&invoice(), true, &Expanded { blocks, end })
    }

    fn file(change: ChangeKind, rows: Vec<DiffRow>) -> DiffFile {
        DiffFile { path: "src/a.rs".into(), old_path: None, change, binary: false, rows, omitted: None, whole: None, repository: None, part: None }
    }

    /// Le diff des captures de T3 Code : 6 lignes masquées, 7 à 13, 13 lignes masquées, 27 et 28.
    fn invoice() -> DiffFile {
        let mut rows: Vec<DiffRow> = (7..=9).map(|n| row(Some(n), Some(n), "contexte")).collect();
        rows.push(row(Some(10), None, "let total = value * 10;"));
        rows.push(row(None, Some(10), "let total = Math.round(value * 10);"));
        rows.extend((11..=13).map(|n| row(Some(n), Some(n), "contexte")));
        rows.extend([row(Some(27), Some(27), "contexte"), row(Some(28), None, "fin"), row(Some(29), None, "fin")]);
        rows.extend((30..=32).map(|n| row(Some(n), Some(n - 2), "contexte")));
        file(ChangeKind::Modified, rows)
    }

    #[test]
    fn les_separateurs_comptent_les_lignes_masquees() {
        let shown = view(&invoice(), true);
        assert_eq!(shown.gaps, [
            Gap { before: 0, edge: GapEdge::Top, old: 1, new: 1, count: Some(6) },
            Gap { before: 8, edge: GapEdge::Middle, old: 14, new: 14, count: Some(13) },
            Gap { before: 14, edge: GapEdge::Bottom, old: 33, new: 31, count: None },
        ]);
        // Un fichier ajouté ou supprimé est montré en entier ; un diff coupé ne promet rien.
        let added = file(ChangeKind::Added, vec![row(None, Some(1), "a"), row(None, Some(2), "b")]);
        assert_eq!(view(&added, true).gaps, []);
        let deleted = file(ChangeKind::Deleted, vec![row(Some(1), None, "a")]);
        assert_eq!(view(&deleted, true).gaps, []);
        let mut cut = invoice();
        cut.omitted = Some(super::super::code_lines::Omission::Truncated);
        assert_eq!(view(&cut, true).gaps.len(), 2);
        // Des numéros décalés entre les deux côtés, et un hunk qui commence par un retrait.
        let moved = file(ChangeKind::Modified, vec![row(None, Some(1), "x"), row(Some(1), Some(2), "a"), row(Some(10), None, "j"), row(Some(11), Some(11), "k")]);
        assert_eq!(view(&moved, false).gaps[0], Gap { before: 2, edge: GapEdge::Middle, old: 2, new: 3, count: Some(8) });
        assert_eq!(view(&moved, false).gaps[1], Gap { before: 4, edge: GapEdge::Bottom, old: 12, new: 12, count: None });
        // Moins de contexte à la fin qu'ailleurs : la fin du fichier, rien ne reste à montrer.
        let mut end = invoice();
        end.rows.pop();
        assert_eq!(view(&end, true).gaps.len(), 2);
    }

    #[test]
    fn dev_ins_194_un_releve_distingue_les_deux_numerotations_et_la_fin() {
        let mut rows = vec![row(None, Some(1), "ajout")];
        rows.extend((1..=15).map(|i| row(Some(i), Some(i + 1), &format!("ligne {i}"))));
        rows.push(row(Some(16), None, "retrait"));
        rows.extend((17..=26).map(|i| row(Some(i), Some(i), &format!("ligne {i}"))));
        let f = file(ChangeKind::Modified, rows);
        let mut context = TurnContext::new(&f);
        let folded = ShownRows::measured(&f, false, &context);
        assert_eq!(folded.gaps, [
            Gap { before: 4, edge: GapEdge::Middle, old: 4, new: 5, count: Some(9) },
            Gap { before: 11, edge: GapEdge::Bottom, old: 20, new: 20, count: Some(7) },
        ]);
        let split = super::super::code_lines::changed_split(&folded.rows, &folded.split);
        assert_eq!(split, super::super::code_lines::changed_unified(&f.rows));
        // Une remarque vise les lignes 8 à 9 avant l'ajout, devenues 9 à 10.
        assert!(context.reveal(NoteSide::Before, 8, 9));
        assert!(!context.reveal(NoteSide::Before, 8, 9));
        assert!(!context.reveal(NoteSide::After, 1, u32::MAX));
        let noted = ShownRows::measured(&f, false, &context);
        assert_eq!(noted.row_at(NoteSide::Before, 8), Some(4));
        assert_eq!(noted.row_at(NoteSide::After, 10), Some(5));
        assert_eq!(noted.gaps.iter().map(|g| g.count).collect::<Vec<_>>(), [Some(4), Some(3), Some(7)]);
        for gap in noted.gaps {
            context.expand(gap);
        }
        let open = ShownRows::measured(&f, false, &context);
        assert_eq!(open.rows, f.rows);
        assert_eq!(open.origin, (0..f.rows.len()).map(Some).collect::<Vec<_>>());
        assert!(open.gaps.is_empty(), "aucune lecture de la fin à proposer");
        let (lines, bounds) = open.note_lines((3, 13), Some(NoteSide::Before));
        let target = plan(&lines, bounds.0, bounds.1).unwrap();
        assert_eq!((target.first, target.last), (3, 13));
    }

    #[test]
    fn dev_ins_194_contexte_et_espaces_du_releve() {
        let mut rows = vec![row(Some(1), None, "x = 1"), row(None, Some(1), "x  =  1")];
        rows.extend((2..10).map(|i| row(Some(i), Some(i), "contexte")));
        rows.push(row(Some(10), None, "avant"));
        rows.push(row(None, Some(10), "après"));
        let f = file(ChangeKind::Modified, rows);
        let mut context = TurnContext::new(&f);
        let hidden = ShownRows::measured(&f, true, &context);
        assert_eq!(hidden.whitespace, 1);
        assert_eq!(hidden.gaps, [Gap { before: 0, edge: GapEdge::Top, old: 1, new: 1, count: Some(6) }]);
        context.expand(hidden.gaps[0]);
        let visible = ShownRows::measured(&f, true, &context);
        assert_eq!(visible.before_text(0), Some("x = 1"));
        assert_eq!(visible.rows[0].text, "x  =  1");
        assert_eq!(visible.whitespace, 1);
        assert!(visible.gaps.is_empty());
        assert_eq!(ShownRows::measured(&f, false, &context).rows, f.rows);
        for (kind, old, new) in [(ChangeKind::Added, false, true), (ChangeKind::Deleted, true, false)] {
            let f = file(kind, (1..=120).map(|i| row(old.then_some(i), new.then_some(i), "texte")).collect());
            let shown = ShownRows::measured(&f, false, &TurnContext::new(&f));
            assert!(shown.gaps.is_empty());
            assert_eq!(shown.rows, f.rows);
        }
    }

    #[test]
    fn un_bloc_charge_ferme_son_separateur_et_prolonge_une_plage() {
        let block = LoadedBlock { old: 14, new: 14, lines: (14..=26).map(|n| format!("ligne {n}")).collect() };
        let shown = with(vec![block], None);
        assert_eq!(shown.gaps.iter().map(|g| g.edge).collect::<Vec<_>>(), [GapEdge::Top, GapEdge::Bottom]);
        assert_eq!((shown.rows[8].old, shown.rows[8].new, shown.rows[8].text.as_str()), (Some(14), Some(14), "ligne 14"));
        assert_eq!(shown.origin[8..21], [None; 13]);
        assert_eq!(shown.origin[21], Some(8));
        // La plage qui franchit le bloc chargé est d'un seul tenant.
        let (lines, rows) = shown.note_lines((7, 21), None);
        let target = plan(&lines, rows.0, rows.1).unwrap();
        assert_eq!((target.first, target.last), (13, 27));
        // La fin du fichier lue : le dernier séparateur compte, puis disparaît.
        assert_eq!(with(vec![], Some(40)).gaps[2].count, Some(10));
        assert_eq!(with(vec![], Some(30)).gaps.len(), 2);
        // Une partie seulement : le reste garde son séparateur.
        let part = LoadedBlock { old: 14, new: 14, lines: vec!["ligne 14".into()] };
        assert_eq!(with(vec![part], None).gaps[1], Gap { before: 9, edge: GapEdge::Middle, old: 15, new: 15, count: Some(12) });
    }

    /// Un fichier relu garde ses lignes dépliées, à leur nouveau numéro ; celles que le diff montre
    /// maintenant n'en sont plus.
    #[test]
    fn les_lignes_depliees_suivent_leur_fichier_relu() {
        let base: Vec<String> = (1..=60).map(|n| format!("l{n}")).collect();
        let text = |n: u32| base[n as usize - 1].clone();
        // Un changement à la ligne 30, une ligne de contexte de chaque côté.
        let hunk = |old: u32, new: u32, with: &str| {
            vec![
                row(Some(old - 1), Some(new - 1), &text(old - 1)), row(Some(old), None, &text(old)), row(None, Some(new), with), row(Some(old + 1), Some(new + 1), &text(old + 1)),
            ]
        };
        let was = file(ChangeKind::Modified, hunk(30, 30, "neuf"));
        let block = |old: u32, new: u32, count: u32| LoadedBlock { old, new, lines: (old..old + count).map(text).collect() };
        let open = Expanded { blocks: vec![block(1, 1, 28), block(32, 32, 29)], end: Some(60) };
        assert!(ShownRows::new(&was, false, &open).gaps.is_empty());

        // La même ligne récrite autrement : tout reste déplié.
        let again = file(ChangeKind::Modified, hunk(30, 30, "encore"));
        assert_eq!(open.carried(&was, &again), open);
        // Deux lignes ajoutées en tête, un changement de plus en 45 : décalées, moins ce que le diff montre.
        let mut rows = vec![row(None, Some(1), "x"), row(None, Some(2), "y"), row(Some(1), Some(3), "l1")];
        rows.extend(hunk(30, 32, "neuf"));
        rows.extend(hunk(45, 47, "autre"));
        let now = file(ChangeKind::Modified, rows);
        let kept = open.carried(&was, &now);
        assert_eq!(kept, Expanded { blocks: vec![block(2, 4, 27), block(32, 34, 12), block(47, 49, 14)], end: Some(62) });
        let shown = ShownRows::new(&now, false, &kept);
        assert!(shown.gaps.is_empty(), "{:?}", shown.gaps);
        let after: Vec<u32> = shown.rows.iter().filter_map(|r| r.new).collect();
        assert_eq!(after, (1..=62).collect::<Vec<_>>());
        // Un autre fichier d'origine n'a pas ces lignes.
        let renamed = DiffFile { old_path: Some("ailleurs.ts".into()), ..again };
        assert_eq!(open.carried(&was, &renamed), Expanded::default());
    }

    #[test]
    fn un_clic_charge_au_plus_cent_lignes_du_bon_cote() {
        let gap = |edge, count| Gap { before: 0, edge, old: 1, new: 1, count };
        assert_eq!(gap(GapEdge::Top, Some(6)).step(), (0, 6));
        assert_eq!(gap(GapEdge::Top, Some(450)).step(), (350, 100));
        assert_eq!(gap(GapEdge::Middle, Some(450)).step(), (0, 100));
        assert_eq!(gap(GapEdge::Bottom, None).step(), (0, 100));
    }

    #[test]
    fn dev_ins_199_lignes_du_dossier_de_la_copie_et_commits_du_depot_commun() {
        use crate::harness::{JournalEvent, WorktreeProof};
        use crate::review::files::compare::DiffScope;
        use crate::review::folder::SessionCheckout;
        use inser_core::git::compare::{Bound, LocalSummary};
        let created = JournalEvent {
            task_id: "desk-epice".into(), seq: 2, ts_ms: 9, turn: None, kind: "task.created".into(),
            payload: serde_json::json!({"repo":"/projet","worktree":"/copie","inPlace":false,"gitDir":null})
                .as_object().unwrap().clone(),
        };
        let copy = |generation, connection| {
            let proof = WorktreeProof {
                task_id: "desk-epice".into(), created: 2, created_ms: 9, generation, identity: "1:2:3".into(),
                origin: "/projet".into(), folder: "/copie".into(), admin_dir: "/projet/.git/worktrees/epice".into(),
            };
            Arc::new(SessionCheckout::new("desk-epice", "/projet", &created, proof, 1, connection).unwrap())
        };
        let view = ScopeView {
            checkout: Some(copy(2, 1)), scope: DiffScope::Local, repo: "/projet".into(),
            base: Bound { label: "HEAD".into(), oid: Some("abc1234".into()), ancestor_of: None },
            head: Bound { label: "index".into(), oid: None, ancestor_of: None },
            files: vec![], files_omitted: 0, local: LocalSummary::default(), worktree_stamp: None, turn: None, private: false,
        };
        let read = |part| GapSource::of_scope(&view, &DiffFile { part: Some(part), ..invoice() }, None).unwrap().page(1);
        let file = read(Part::Unstaged);
        let commit = read(Part::Staged);
        assert_eq!((file.repo.as_str(), file.rev, file.folder.is_some()), ("/copie", None, true));
        assert_eq!((commit.repo.as_str(), commit.rev.as_deref(), commit.folder.is_some()), ("/projet", Some("abc1234"), false));
        assert_eq!(file.checkout, view.checkout);
        assert_eq!(commit.checkout, view.checkout);
        let reconnected = ScopeView { checkout: Some(copy(2, 2)), ..view.clone() };
        let remade = ScopeView { checkout: Some(copy(7, 2)), ..view.clone() };
        assert_ne!(view.checkout, reconnected.checkout);
        assert_eq!(view.checkout_id(), reconnected.checkout_id());
        assert_ne!(view.checkout_id(), remade.checkout_id());
    }

    #[test]
    fn les_lignes_masquees_se_lisent_a_un_commit_ou_dans_le_dossier() {
        use super::super::files::compare::DiffScope;
        use inser_core::git::compare::{Bound, LocalSummary};
        let bound = |oid: Option<&str>| Bound { label: "x".into(), oid: oid.map(Into::into), ancestor_of: None };
        let scope = |scope, head: Option<&str>, files| ScopeView {
            checkout: None, scope, repo: "/w/depot".into(), base: bound(Some("aaaa111")), head: bound(head), files, files_omitted: 0,
            local: LocalSummary::default(), worktree_stamp: None, turn: None, private: false,
        };
        let part = |part| DiffFile { part: Some(part), ..invoice() };
        // Entre deux commits du dépôt : la tête. Index : la base. Copie de travail : le dossier.
        let branch = GapSource::of_scope(&scope(DiffScope::Branch("main".into()), Some("bbbb222"), vec![]), &invoice(), Some("cccc333")).unwrap();
        assert_eq!((branch.rev.as_deref(), branch.side, branch.visible.is_some()), (Some("bbbb222"), NoteSide::After, false));
        let local = scope(DiffScope::Local, None, vec![part(Part::Staged), part(Part::Unstaged)]);
        let source = GapSource::of_scope(&local, &part(Part::Staged), None).unwrap();
        assert_eq!((source.rev.as_deref(), source.side, source.visible.is_some()), (Some("aaaa111"), NoteSide::Before, false));
        let copy = GapSource::of_scope(&local, &part(Part::Unstaged), None).unwrap();
        assert_eq!((copy.rev.as_deref(), copy.side), (None, NoteSide::After));
        assert_eq!(copy.visible.as_deref().and_then(|v| v.first().cloned()), Some((7, "contexte".to_string())));
        // Des points gardés par le harness : le dernier est l'état du dossier, un ancien ne se lit nulle part.
        let turn = ScopeView { private: true, ..scope(DiffScope::Turn(2), Some("cccc333"), vec![]) };
        let measured = ScopeView { private: true, turn: Some(2), base: bound(None), ..scope(DiffScope::Turn(2), None, vec![]) };
        assert!(GapSource::of_scope(&measured, &invoice(), None).is_none());
        assert_eq!(GapSource::of_scope(&turn, &invoice(), Some("cccc333")).map(|s| (s.rev, s.visible.is_some())), Some((None, true)));
        assert_eq!(GapSource::of_scope(&turn, &invoice(), Some("dddd444")), None);
        // La session : son dernier point, sinon le dossier ; sans point (Bash), le dossier.
        let session = |checkpoint: Option<&str>| -> Changes {
            serde_json::from_value(serde_json::json!({"state": "ready", "repo": "/w/depot", "base": "0123456789", "checkpoint": checkpoint, "files": []})).unwrap()
        };
        let kernel = GapSource::of_session(&session(Some("abcdef0123")), &invoice()).unwrap();
        assert_eq!((kernel.rev.as_deref(), kernel.visible.is_some()), (Some("abcdef0123"), true));
        // Des lignes précises hors du diff, d'un côté ou de l'autre : celles du bloc qui les masque.
        let hidden = view(&invoice(), false);
        let asked = |side, first, last| {
            let requests = kernel.missing(&hidden, side, first, last);
            requests.into_iter().map(|(from, r)| (from, r.first, r.last, r.folder.map(|f| f.first))).collect::<Vec<_>>()
        };
        assert_eq!(asked(NoteSide::After, 15, 16), [(15, 15, 16, Some(15))]);
        assert_eq!(asked(NoteSide::After, 13, 14), [(14, 14, 14, Some(14))], "13 est dans le diff");
        assert_eq!(asked(NoteSide::Before, 33, 34), [(33, 31, 32, Some(31))], "deux retraits au-dessus");
        assert_eq!(asked(NoteSide::After, 7, 9), []);
        let bash = GapSource::of_session(&session(None), &invoice()).unwrap();
        assert_eq!((bash.rev.as_deref(), bash.visible.is_some()), (None, true));

        let shown = view(&invoice(), true);
        let mut expanded = Expanded::default();
        // Le bloc du milieu, en entier.
        let request = branch.request(&shown.gaps[1]);
        assert_eq!((request.first, request.last, request.to_end), (14, 26, false));
        let block = |first: u32, n: u32, total| LineBlock {
            commit: Some("bbbb222cccc".into()), path: "src/a.rs".into(), first, lines: (first..first + n).map(|n| format!("ligne {n}")).collect(), total,
        };
        assert_eq!(branch.apply(&shown.gaps[1], &block(14, 12, 40), &mut expanded), Err(HiddenRefusal::Changed), "réponse incomplète");
        assert_eq!(branch.apply(&shown.gaps[1], &LineBlock { commit: Some("dddd".into()), ..block(14, 13, 40) }, &mut expanded), Err(HiddenRefusal::Changed));
        assert_eq!(expanded, Expanded::default());
        branch.apply(&shown.gaps[1], &block(14, 13, 40), &mut expanded).unwrap();
        // La fin du fichier : 31 à 40.
        let request = branch.request(&shown.gaps[2]);
        assert_eq!((request.first, request.last, request.to_end), (31, 130, true));
        branch.apply(&shown.gaps[2], &block(31, 10, 40), &mut expanded).unwrap();
        let open = ShownRows::new(&invoice(), true, &expanded);
        assert_eq!(open.gaps.iter().map(|g| g.count).collect::<Vec<_>>(), [Some(6)]);
        assert_eq!(open.rows.last().map(|r| (r.old, r.new)), Some((Some(42), Some(40))));
        // Rien après la dernière ligne : le séparateur disparaît.
        let mut nothing = Expanded::default();
        branch.apply(&shown.gaps[2], &block(31, 0, 30), &mut nothing).unwrap();
        assert_eq!((nothing.blocks.len(), nothing.end), (0, Some(30)));
        // Lu du côté d'avant : mêmes lignes, l'autre numérotation.
        let mut before = Expanded::default();
        let old = LineBlock { commit: Some("aaaa111".into()), ..block(33, 3, 35) };
        source.apply(&shown.gaps[2], &old, &mut before).unwrap();
        assert_eq!((before.blocks[0].old, before.blocks[0].new, before.end), (33, 31, Some(33)));
        // Lu dans le dossier : la demande le permettait ; sinon une réponse sans commit est refusée.
        let folder = |n| LineBlock { commit: None, ..block(14, n, 40) };
        assert_eq!(copy.request(&shown.gaps[1]).folder.map(|f| f.first), Some(14));
        copy.apply(&shown.gaps[1], &folder(13), &mut Expanded::default()).unwrap();
        assert_eq!(branch.apply(&shown.gaps[1], &folder(13), &mut Expanded::default()), Err(HiddenRefusal::Changed));
    }

    /// Réindentation et vrai changement mêlés : seul le vrai changement reste.
    fn reindented() -> DiffFile {
        file(ChangeKind::Modified, vec![
            row(Some(1), Some(1), "fn a() {"),
            row(Some(2), None, "  un();"),
            row(Some(3), None, "  deux();"),
            row(Some(4), None, "  trois();"),
            row(None, Some(2), "    un();"),
            row(None, Some(3), "    DEUX();"),
            row(None, Some(4), "    trois();"),
            row(Some(5), Some(5), "}"),
            // Un hunk d'espaces seulement.
            row(Some(40), None, "x = 1"),
            row(None, Some(40), "x  =  1"),
        ])
    }

    #[test]
    fn les_espaces_ignores_ne_cachent_que_les_espaces() {
        let raw = view(&reindented(), false);
        assert_eq!((raw.rows.len(), raw.whitespace), (10, 0));
        let shown = view(&reindented(), true);
        let seen: Vec<(Option<u32>, Option<u32>, &str)> = shown.rows.iter().map(|r| (r.old, r.new, r.text.as_str())).collect();
        assert_eq!(seen, [
            (Some(1), Some(1), "fn a() {"),
            (Some(2), Some(2), "    un();"),
            (Some(3), None, "  deux();"),
            (None, Some(3), "    DEUX();"),
            (Some(4), Some(4), "    trois();"),
            (Some(5), Some(5), "}"),
        ]);
        assert_eq!(shown.whitespace, 3);
        // Le hunk retiré finissait le fichier, à la ligne 40.
        assert_eq!(shown.gaps, [Gap { before: 6, edge: GapEdge::Bottom, old: 6, new: 6, count: Some(35) }]);
        // La remarque prend le texte du côté visé : celui que porte le diff transmis.
        let (after, rows) = shown.note_lines((3, 4), Some(NoteSide::After));
        assert_eq!(after[rows.1].text, "    trois();");
        let (before, rows) = shown.note_lines((2, 4), Some(NoteSide::Before));
        assert_eq!(before[rows.0..=rows.1].iter().map(|l| l.text.as_str()).collect::<Vec<_>>(), ["  deux();", "  trois();"]);
        assert_eq!(plan(&before, rows.0, rows.1).unwrap().label(), "lines 3–4 (before)");
        // Rien que des espaces : plus aucune ligne.
        let only = file(ChangeKind::Modified, vec![row(Some(1), None, "a b"), row(None, Some(1), "a  b")]);
        let shown = view(&only, true);
        assert!(shown.is_empty() && shown.gaps.is_empty());
        assert_eq!(shown.whitespace, 1);
    }

    #[test]
    fn un_gros_bloc_reindente_est_rapproche_sans_cout_quadratique() {
        let n = 5_000;
        let mut rows: Vec<DiffRow> = (1..=n).map(|i| row(Some(i), None, &format!("ligne {i}"))).collect();
        rows.extend((1..=n).map(|i| row(None, Some(i), &format!("    ligne {i}"))));
        let start = std::time::Instant::now();
        let shown = view(&file(ChangeKind::Modified, rows), true);
        assert_eq!((shown.rows.len(), shown.whitespace), (0, n as usize));
        assert!(start.elapsed() < std::time::Duration::from_secs(2), "{:?}", start.elapsed());
    }

    #[test]
    fn le_mot_change_est_seul_surligne() {
        let (old, new) = ("let total = value * 10; // x", "let total = Math.round(value * 10); // x");
        let (a, b) = changed_words(old, new);
        assert!(a.is_empty());
        assert_eq!(b.iter().map(|r| &new[r.clone()]).collect::<Vec<_>>(), ["Math.round(", ")"]);
        let (a, b) = changed_words("le vieux mot ici", "le tout neuf ici");
        assert_eq!(a.len(), 1);
        assert_eq!(a[0], 3..12);
        assert_eq!(b, a);
        // Rien de commun, ou trop long : pas de surlignage.
        assert_eq!(changed_words("alpha", "beta"), (vec![], vec![]));
        assert_eq!(changed_words(&"a ".repeat(500), "a b"), (vec![], vec![]));
        // Accents et emoji : des plages sur des frontières de caractères.
        let (_, b) = changed_words("été 🙂 fin", "été 🙃 fin");
        assert_eq!(&"été 🙃 fin"[b[0].clone()], "🙃");
    }

    #[test]
    fn la_liste_enchaine_tous_les_fichiers() {
        let shown = view(&invoice(), true);
        let open = |editor, comments| Some(OpenFile { shown: &shown, detail: false, editor, comments });
        assert_eq!(items(&[None, None], Layout::Unified), [Item::Header { file: 0 }, Item::Header { file: 1 }]);
        let list = items(&[None, open(Some(4), vec![4]), None], Layout::Unified);
        assert_eq!(list[..4], [Item::Header { file: 0 }, Item::Header { file: 1 }, Item::Gap { file: 1, gap: 0 }, Item::Line { file: 1, row: 0 }]);
        // La remarque puis la saisie, sous la ligne visée.
        assert_eq!(list[7..11], [
            Item::Line { file: 1, row: 4 }, Item::Comment { file: 1, note: 0 }, Item::Editor { file: 1 }, Item::Line { file: 1, row: 5 },
        ]);
        assert_eq!(list[list.len() - 3..], [Item::Gap { file: 1, gap: 2 }, Item::End { file: 1 }, Item::Header { file: 2 }]);
        // Côte à côte : la paire 10 / 10 ne prend qu'une ligne, la remarque reste dessous.
        let split = items(&[open(Some(4), vec![])], Layout::Split);
        let at = split.iter().position(|i| *i == Item::Editor { file: 0 }).unwrap();
        assert_eq!(split[at - 1], Item::Pair { file: 0, pair: 3 });
        assert_eq!(split.iter().filter(|i| matches!(i, Item::Gap { .. })).count(), 3);
        // Chaque ligne une fois, dans les deux présentations.
        assert_eq!(list.iter().filter(|i| matches!(i, Item::Line { .. })).count(), 14);
        assert_eq!(split.iter().filter(|i| matches!(i, Item::Pair { .. })).count(), 13);
        assert!(list.iter().skip(1).take(list.len() - 2).all(|i| i.file() == 1));
    }

    #[test]
    fn fichiers_de_test() {
        for path in ["src/lib/invoice.test.ts", "tests/a.rs", "src/__tests__/x.js", "pkg/a_test.go", "test_a.py", "src/view/tests.rs", "e2e/run.ts", "a-spec.rb"] {
            assert!(is_test_path(path), "{path}");
        }
        for path in ["src/lib/invoice.ts", "src/latest.rs", "contest/a.rs", "attestation.md", "README.md"] {
            assert!(!is_test_path(path), "{path}");
        }
    }
}
