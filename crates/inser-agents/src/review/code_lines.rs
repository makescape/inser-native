//! Lignes de code numérotées et colorées (logique de `review/CodeLines.tsx`) : aperçu d'un fichier,
//! diff. La virtualisation elle-même (seules les lignes visibles montées) revient à la vue
//! (`gpui_kit::uniform_list`) ; ce module garde la forme d'une ligne et les mesures.

/// Une ligne à montrer. `T` : les morceaux colorés que la vue sait peindre.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeRow<T> {
    /// Numéro affiché dans la gouttière (`None` : aucun).
    pub number: Option<u32>,
    pub text: String,
    /// Morceaux colorés ; `None` : texte simple.
    pub tokens: Option<Vec<T>>,
    /// Repère avant le texte (`+ `, `- `, `  ` d'un diff).
    pub prefix: Option<String>,
    /// Un filet au-dessus : début d'un nouveau hunk.
    pub separator: bool,
}

/// Hauteur d'une ligne, en px (mono 11,5 px sur 20 px).
pub const ROW_PX: f32 = 20.0;
/// Lignes montées en plus au-dessus et au-dessous de la zone visible.
pub const OVERSCAN: usize = 12;

/// Largeur de la gouttière, en caractères : celle du plus grand numéro (3 au moins), plus 2.
pub fn gutter_chars(rows: usize) -> usize {
    rows.to_string().len().max(3) + 2
}

/// La plus longue ligne, en caractères (repère compris) : le défilement horizontal reste possible.
pub fn widest<T>(rows: &[CodeRow<T>]) -> usize {
    rows.iter().map(|r| r.text.chars().count() + r.prefix.as_ref().map_or(0, |p| p.chars().count())).max().unwrap_or(0)
}

// ---------- lignes d'un diff, partagées par les deux présentations (US09) ----------

use std::collections::BTreeSet;

use crate::harness::{DiffKind, FileChange, FileStatus};
use inser_core::git::compare::{ChangeStatus, ComparedFile, Omitted, Part};

/// Nature d'une ligne : elle porte le numéro avant, après, ou les deux.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LineKind {
    Context,
    Add,
    Del,
}

/// Une ligne source d'un diff. Les vues unifiée et côte à côte consomment les mêmes lignes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffRow {
    pub old: Option<u32>,
    pub new: Option<u32>,
    pub kind: LineKind,
    pub text: String,
}

impl DiffRow {
    fn of(old: Option<u32>, new: Option<u32>, text: String) -> Self {
        let kind = match (old, new) {
            (Some(_), Some(_)) => LineKind::Context,
            (Some(_), None) => LineKind::Del,
            _ => LineKind::Add,
        };
        Self { old, new, kind, text }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChangeKind {
    Added,
    Modified,
    Deleted,
    Renamed,
    Copied,
    TypeChanged,
    Conflicted,
    Untracked,
}

/// Pourquoi des lignes manquent : jamais un diff vide sans motif.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Omission {
    /// La source (le harness) a limité le diff.
    Truncated,
    /// Limite locale de lignes atteinte.
    Limit,
    /// Le patch ne correspondait pas à la liste des fichiers.
    Unattributed,
}

/// Un fichier comparé, quelle que soit sa source (`harness_changes` ou Git).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffFile {
    pub path: String,
    /// Chemin avant un renommage ou une copie ; `None` : sans objet ou non transmis.
    pub old_path: Option<String>,
    pub change: ChangeKind,
    pub binary: bool,
    pub rows: Vec<DiffRow>,
    pub omitted: Option<Omission>,
    /// La partie locale (indexé, modifié, non suivi) ; `None` : entre deux révisions.
    pub part: Option<Part>,
}

/// Ce que le détail d'un fichier doit montrer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Detail {
    /// Toutes les lignes.
    Lines,
    /// Des lignes, mais pas toutes.
    Partial(Omission),
    /// Aucune ligne transmise alors que le fichier a changé.
    Omitted(Omission),
    Binary,
    /// Fichier non suivi : contenu non comparé.
    Untracked,
    Conflicted,
    /// Renommage, copie ou changement de mode sans ligne modifiée, ou fichier vide.
    NoContentChange,
}

impl DiffFile {
    /// Depuis `harness_changes`. Le harness ne transmet pas l'ancien chemin d'un renommage.
    /// Moins de lignes que les totaux annoncés : le diff est incomplet.
    pub fn from_harness(file: &FileChange) -> Self {
        let num = |n: Option<i64>| n.and_then(|n| u32::try_from(n).ok());
        let rows: Vec<DiffRow> = file
            .lines
            .iter()
            .map(|l| {
                let kind = match l.kind {
                    DiffKind::Context => LineKind::Context,
                    DiffKind::Add => LineKind::Add,
                    DiffKind::Del => LineKind::Del,
                };
                DiffRow { old: num(l.a), new: num(l.b), kind, text: l.text.clone() }
            })
            .collect();
        let count = |k| rows.iter().filter(|r| r.kind == k).count();
        let complete = count(LineKind::Add) >= file.add as usize && count(LineKind::Del) >= file.del as usize;
        let change = match file.status {
            FileStatus::A => ChangeKind::Added,
            FileStatus::M => ChangeKind::Modified,
            FileStatus::D => ChangeKind::Deleted,
            FileStatus::R => ChangeKind::Renamed,
        };
        Self {
            path: file.path.clone(),
            old_path: None,
            change,
            binary: file.binary,
            rows,
            omitted: (!file.binary && !complete).then_some(Omission::Truncated),
            part: None,
        }
    }

    /// Depuis une comparaison Git ([`inser_core::git::compare`]).
    pub fn from_git(file: &ComparedFile) -> Self {
        let change = match file.status {
            ChangeStatus::Added => ChangeKind::Added,
            ChangeStatus::Modified => ChangeKind::Modified,
            ChangeStatus::Deleted => ChangeKind::Deleted,
            ChangeStatus::Renamed(_) => ChangeKind::Renamed,
            ChangeStatus::Copied(_) => ChangeKind::Copied,
            ChangeStatus::TypeChanged => ChangeKind::TypeChanged,
            ChangeStatus::Unmerged => ChangeKind::Conflicted,
            ChangeStatus::Untracked => ChangeKind::Untracked,
        };
        Self {
            path: file.path.clone(),
            old_path: file.old_path.clone(),
            change,
            binary: file.binary,
            rows: file.lines.iter().map(|l| DiffRow::of(l.old, l.new, l.text.clone())).collect(),
            omitted: file.omitted.map(|o| match o {
                Omitted::FileLimit | Omitted::TotalLimit => Omission::Limit,
                Omitted::Unattributed => Omission::Unattributed,
            }),
            part: (file.part != Part::Commits).then_some(file.part),
        }
    }

    pub fn detail(&self) -> Detail {
        if self.binary {
            return Detail::Binary;
        }
        match (self.change, self.omitted, self.rows.is_empty()) {
            (ChangeKind::Untracked, _, true) => Detail::Untracked,
            (ChangeKind::Conflicted, None, true) => Detail::Conflicted,
            (_, Some(o), true) => Detail::Omitted(o),
            (_, Some(o), false) => Detail::Partial(o),
            (_, None, true) => Detail::NoContentChange,
            (_, None, false) => Detail::Lines,
        }
    }
}

/// Un nouveau hunk commence en `i` : la numérotation saute d'un côté.
pub fn starts_hunk(rows: &[DiffRow], i: usize) -> bool {
    if i == 0 || i >= rows.len() {
        return false;
    }
    let last = |pick: fn(&DiffRow) -> Option<u32>| rows[..i].iter().rev().find_map(pick);
    let jump = |now: Option<u32>, before: Option<u32>| matches!((now, before), (Some(n), Some(b)) if n != b + 1);
    jump(rows[i].old, last(|r| r.old)) || jump(rows[i].new, last(|r| r.new))
}

/// Une ligne de la vue côte à côte : indices dans les lignes sources, à gauche (avant) et à
/// droite (après). Un contexte occupe les deux côtés avec la même ligne.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SplitRow {
    pub left: Option<usize>,
    pub right: Option<usize>,
}

/// Les lignes côte à côte : chaque bloc de retraits et d'ajouts consécutifs (dans un même
/// hunk) est aligné dans l'ordre, le surplus d'un côté face à une case vide.
pub fn split_rows(rows: &[DiffRow]) -> Vec<SplitRow> {
    let mut out = Vec::with_capacity(rows.len());
    let mut i = 0;
    while i < rows.len() {
        if rows[i].kind == LineKind::Context {
            out.push(SplitRow { left: Some(i), right: Some(i) });
            i += 1;
            continue;
        }
        let start = i;
        while i < rows.len() && rows[i].kind != LineKind::Context && (i == start || !starts_hunk(rows, i)) {
            i += 1;
        }
        let dels: Vec<usize> = (start..i).filter(|&j| rows[j].kind == LineKind::Del).collect();
        let adds: Vec<usize> = (start..i).filter(|&j| rows[j].kind == LineKind::Add).collect();
        for k in 0..dels.len().max(adds.len()) {
            out.push(SplitRow { left: dels.get(k).copied(), right: adds.get(k).copied() });
        }
    }
    out
}

/// Le filet de hunk de la vue côte à côte, au même endroit que dans la vue unifiée.
pub fn split_starts_hunk(rows: &[DiffRow], split: &[SplitRow], i: usize) -> bool {
    i > 0 && split.get(i).is_some_and(|s| s.left.into_iter().chain(s.right).min().is_some_and(|j| starts_hunk(rows, j)))
}

/// La ligne côte à côte qui montre la ligne source `index`.
pub fn split_index_of(split: &[SplitRow], index: usize) -> Option<usize> {
    split.iter().position(|s| s.left == Some(index) || s.right == Some(index))
}

/// Les lignes modifiées, par numéro de leur côté.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Changed {
    pub removed: BTreeSet<u32>,
    pub added: BTreeSet<u32>,
}

/// Les lignes modifiées lues dans la vue unifiée.
pub fn changed_unified(rows: &[DiffRow]) -> Changed {
    let mut c = Changed::default();
    for r in rows {
        match r.kind {
            LineKind::Del => c.removed.extend(r.old),
            LineKind::Add => c.added.extend(r.new),
            LineKind::Context => {}
        }
    }
    c
}

/// Les lignes modifiées lues dans la vue côte à côte (retraits à gauche, ajouts à droite).
pub fn changed_split(rows: &[DiffRow], split: &[SplitRow]) -> Changed {
    let mut c = Changed::default();
    for s in split {
        if let Some(r) = s.left.map(|i| &rows[i]).filter(|r| r.kind == LineKind::Del) {
            c.removed.extend(r.old);
        }
        if let Some(r) = s.right.map(|i| &rows[i]).filter(|r| r.kind == LineKind::Add) {
            c.added.extend(r.new);
        }
    }
    c
}

/// L'identité logique d'une ligne : ses numéros avant et après, pas sa place à l'écran.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LineKey {
    pub old: Option<u32>,
    pub new: Option<u32>,
}

impl LineKey {
    pub fn of(row: &DiffRow) -> Self {
        Self { old: row.old, new: row.new }
    }
}

/// La ligne de même identité : mêmes numéros, sinon même numéro après (la version comparée),
/// sinon une ligne retirée de même numéro avant. Absente : `None`, rien n'est inventé.
pub fn locate(rows: &[DiffRow], key: LineKey) -> Option<usize> {
    rows.iter()
        .position(|r| LineKey::of(r) == key)
        .or_else(|| key.new.and_then(|n| rows.iter().position(|r| r.new == Some(n))))
        .or_else(|| key.old.filter(|_| key.new.is_none()).and_then(|o| rows.iter().position(|r| r.old == Some(o) && r.new.is_none())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mesures() {
        assert_eq!(gutter_chars(12), 5);
        assert_eq!(gutter_chars(4000), 6);
        let row = |t: &str, p: Option<&str>| CodeRow::<()> { number: Some(1), text: t.into(), tokens: None, prefix: p.map(Into::into), separator: false };
        assert_eq!(widest(&[row("abc", Some("+ ")), row("abcd", None)]), 5);
    }

    use crate::harness::{DiffKind, DiffLine, FileChange, FileStatus};
    use inser_core::git::compare::{ChangeStatus, ComparedFile, ComparedLine, Omitted, Part};

    fn harness(lines: &[(Option<i64>, Option<i64>, DiffKind, &str)], add: u32, del: u32) -> FileChange {
        FileChange {
            path: "src/a b.rs".into(),
            status: FileStatus::M,
            add,
            del,
            binary: false,
            lines: lines.iter().map(|(a, b, kind, text)| DiffLine { a: *a, b: *b, kind: *kind, text: (*text).into() }).collect(),
        }
    }

    fn git_line(old: Option<u32>, new: Option<u32>, text: &str) -> ComparedLine {
        ComparedLine { old, new, text: text.into() }
    }

    fn git_file(status: ChangeStatus, path: &str, old_path: Option<&str>, lines: Vec<ComparedLine>) -> ComparedFile {
        ComparedFile { part: Part::Commits, status, path: path.into(), old_path: old_path.map(Into::into), binary: false, lines, omitted: None }
    }

    /// Modification au milieu d'un fichier : contexte, une ligne retirée, deux ajoutées.
    fn modified() -> Vec<DiffRow> {
        DiffFile::from_harness(&harness(
            &[
                (Some(1), Some(1), DiffKind::Context, "un"),
                (Some(2), None, DiffKind::Del, "deux"),
                (None, Some(2), DiffKind::Add, "DEUX"),
                (None, Some(3), DiffKind::Add, "deux bis"),
                (Some(3), Some(4), DiffKind::Context, "trois"),
                (Some(10), Some(11), DiffKind::Context, "dix"),
                (Some(11), None, DiffKind::Del, "onze"),
            ],
            2,
            2,
        ))
        .rows
    }

    /// « les deux numérotations : chaque côté garde la sienne, les deux vues les mêmes lignes »
    #[test]
    fn deux_numerotations() {
        let rows = modified();
        assert_eq!(rows.iter().map(|r| (r.old, r.new)).collect::<Vec<_>>(), [
            (Some(1), Some(1)),
            (Some(2), None),
            (None, Some(2)),
            (None, Some(3)),
            (Some(3), Some(4)),
            (Some(10), Some(11)),
            (Some(11), None),
        ]);
        let split = split_rows(&rows);
        let sides: Vec<(Option<u32>, Option<u32>)> =
            split.iter().map(|s| (s.left.and_then(|i| rows[i].old), s.right.and_then(|i| rows[i].new))).collect();
        assert_eq!(sides, [(Some(1), Some(1)), (Some(2), Some(2)), (None, Some(3)), (Some(3), Some(4)), (Some(10), Some(11)), (Some(11), None)]);
        // Une ligne retirée n'apparaît jamais à droite, une ajoutée jamais à gauche.
        assert!(split.iter().all(|s| s.left.is_none_or(|i| rows[i].kind != LineKind::Add)));
        assert!(split.iter().all(|s| s.right.is_none_or(|i| rows[i].kind != LineKind::Del)));
        assert_eq!(changed_unified(&rows), changed_split(&rows, &split));
        assert_eq!(changed_unified(&rows), Changed { removed: [2, 11].into(), added: [2, 3].into() });
        // Le filet de hunk tombe sur le saut de numérotation, dans les deux vues.
        assert_eq!((0..rows.len()).filter(|&i| starts_hunk(&rows, i)).collect::<Vec<_>>(), [5]);
        assert_eq!((0..split.len()).filter(|&i| split_starts_hunk(&rows, &split, i)).collect::<Vec<_>>(), [4]);
    }

    /// « une suppression : tout à gauche, numérotée de l'ancien côté »
    #[test]
    fn suppression() {
        let file = DiffFile::from_git(&git_file(ChangeStatus::Deleted, "vieux.txt", None, vec![git_line(Some(1), None, "a"), git_line(Some(2), None, "b")]));
        assert_eq!(file.change, ChangeKind::Deleted);
        assert_eq!(file.detail(), Detail::Lines);
        let split = split_rows(&file.rows);
        assert_eq!(split, [SplitRow { left: Some(0), right: None }, SplitRow { left: Some(1), right: None }]);
        assert_eq!(changed_split(&file.rows, &split), Changed { removed: [1, 2].into(), added: Default::default() });
    }

    /// « un renommage garde les deux chemins ; sans changement de contenu, il le dit »
    #[test]
    fn renommage() {
        let moved = DiffFile::from_git(&git_file(ChangeStatus::Renamed(100), "b/nouveau\nnom.rs", Some("a/ancien nom.rs"), vec![]));
        assert_eq!((moved.path.as_str(), moved.old_path.as_deref()), ("b/nouveau\nnom.rs", Some("a/ancien nom.rs")));
        assert_eq!(moved.detail(), Detail::NoContentChange);
        let edited = DiffFile::from_git(&git_file(
            ChangeStatus::Renamed(80),
            "nouveau.rs",
            Some("ancien.rs"),
            vec![git_line(Some(4), None, "x"), git_line(None, Some(4), "y")],
        ));
        assert_eq!(edited.detail(), Detail::Lines);
        assert_eq!(edited.old_path.as_deref(), Some("ancien.rs"));
        // Le harness ne transmet pas l'ancien chemin : il reste inconnu, jamais inventé.
        let mut h = harness(&[], 0, 0);
        h.status = FileStatus::R;
        let from_harness = DiffFile::from_harness(&h);
        assert_eq!((from_harness.change, from_harness.old_path), (ChangeKind::Renamed, None));
    }

    /// « un binaire n'a pas de lignes, et le dit »
    #[test]
    fn binaire() {
        let mut h = harness(&[], 0, 0);
        h.binary = true;
        assert_eq!(DiffFile::from_harness(&h).detail(), Detail::Binary);
        let mut g = git_file(ChangeStatus::Modified, "logo.png", None, vec![]);
        g.binary = true;
        assert_eq!(DiffFile::from_git(&g).detail(), Detail::Binary);
    }

    /// « une portion absente ne devient jamais un diff vide »
    #[test]
    fn diff_incomplet() {
        // Le harness annonce trois ajouts sans transmettre de ligne.
        assert_eq!(DiffFile::from_harness(&harness(&[], 3, 0)).detail(), Detail::Omitted(Omission::Truncated));
        // Une partie seulement.
        let partial = harness(&[(None, Some(1), DiffKind::Add, "a")], 3, 0);
        assert_eq!(DiffFile::from_harness(&partial).detail(), Detail::Partial(Omission::Truncated));
        // Complet.
        assert_eq!(DiffFile::from_harness(&harness(&[(None, Some(1), DiffKind::Add, "a")], 1, 0)).detail(), Detail::Lines);
        // Côté Git : limite locale, lignes gardées jusqu'à la coupe.
        let mut g = git_file(ChangeStatus::Modified, "gros.txt", None, vec![git_line(None, Some(1), "a")]);
        g.omitted = Some(Omitted::FileLimit);
        assert_eq!(DiffFile::from_git(&g).detail(), Detail::Partial(Omission::Limit));
        g.lines.clear();
        assert_eq!(DiffFile::from_git(&g).detail(), Detail::Omitted(Omission::Limit));
        g.omitted = Some(Omitted::Unattributed);
        assert_eq!(DiffFile::from_git(&g).detail(), Detail::Omitted(Omission::Unattributed));
        // Un fichier non suivi n'est pas lu : il est nommé comme tel.
        let mut u = git_file(ChangeStatus::Untracked, "neuf.txt", None, vec![]);
        u.part = Part::Untracked;
        assert_eq!(DiffFile::from_git(&u).detail(), Detail::Untracked);
    }

    /// « la sélection reste sur la même ligne logique, d'une vue à l'autre et d'une base à l'autre »
    #[test]
    fn meme_ligne_logique() {
        let rows = modified();
        let split = split_rows(&rows);
        // « DEUX » (après : 2) : troisième ligne unifiée, deuxième ligne divisée.
        let key = LineKey::of(&rows[2]);
        assert_eq!(locate(&rows, key), Some(2));
        assert_eq!(split_index_of(&split, 2), Some(1));
        assert_eq!(split_index_of(&split, 3), Some(2));
        // D'une autre base, la ligne 2 après existe encore (elle est devenue du contexte).
        let other = vec![
            DiffRow { old: Some(1), new: Some(1), kind: LineKind::Context, text: "un".into() },
            DiffRow { old: Some(2), new: Some(2), kind: LineKind::Context, text: "DEUX".into() },
        ];
        assert_eq!(locate(&other, key), Some(1));
        // Une ligne retirée se retrouve par son numéro avant ; absente, rien n'est inventé.
        assert_eq!(locate(&rows, LineKey::of(&rows[6])), Some(6));
        assert_eq!(locate(&other, LineKey::of(&rows[6])), None);
    }
}
