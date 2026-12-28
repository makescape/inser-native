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

use crate::derive::{Repository, changed_path, repository};
use crate::harness::{DiffKind, FileChange, FileStatus};
use inser_core::git::compare::{ChangeStatus, ComparedFile, Omitted, Part, Whole};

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
    /// Fichier non suivi trop gros.
    TooLarge,
    /// Lien, dossier ou fichier spécial : jamais ouvert.
    NotFile,
    /// Le système n'a pas laissé lire ce fichier.
    Unreadable,
    /// Le dossier est sur une autre machine.
    Remote,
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
    /// Le compte du fichier entier, quand Git l'a lu et que `rows` est coupé.
    pub whole: Option<Whole>,
    /// Un dépôt Git, sans lignes : ni compté, ni commenté, ni déplié.
    pub repository: Option<Repository>,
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
    /// Fichier non suivi et vide.
    Empty,
    /// Un dépôt Git imbriqué ou un sous-module.
    Repository,
    Conflicted,
    /// Renommage, copie ou changement de mode sans ligne modifiée, ou fichier vide.
    NoContentChange,
}

/// Chemins recevables dans une remarque. Une origine mal formée ne doit
/// jamais devenir une adresse de lecture ni être transmise au moteur.
pub(crate) fn review_path(path: &str) -> bool {
    crate::compose::excerpts::valid_relative_path(path)
        && !inser_core::git::deliver::private_name(path)
        && !path.split('/').any(|p| p.eq_ignore_ascii_case(".git") || p.eq_ignore_ascii_case(".orcharness-attachments")
            || p.eq_ignore_ascii_case(".termorcharness-attachments"))
}

impl FileChange {
    pub(crate) fn previous_path(&self) -> Option<&str> {
        self.old_path.as_deref().filter(|old| self.status == FileStatus::R && *old != self.path && review_path(old))
    }

    pub(crate) fn unknown_origin(&self) -> bool {
        self.status == FileStatus::R && self.previous_path().is_none()
    }

    pub(crate) fn change_label(&self) -> String {
        path_label(&display_path(changed_path(&self.path), self.previous_path(), self.unknown_origin()))
    }
}

pub(crate) fn path_before<'a>(path: &'a str, old: Option<&'a str>, unknown: bool) -> &'a str {
    if unknown { inser_core::i18n::tr("previous path unknown", "ancien chemin inconnu") } else { old.unwrap_or(path) }
}

/// Un nom fourni par Git peut contenir un saut de ligne. Seul le libellé
/// est échappé, la sélection et la copie gardent le chemin d’origine.
pub fn path_label(path: &str) -> String {
    if path.starts_with('"') || path.chars().any(super::links::deceptive) {
        format!("{path:?}")
    } else {
        path.to_owned()
    }
}

pub fn display_path(path: &str, old: Option<&str>, unknown: bool) -> String {
    match old {
        Some(old) if old != path => format!("{old} → {path}"),
        _ if unknown => format!("{} → {path}", path_before(path, old, true)),
        _ => path.to_string(),
    }
}

impl DiffFile {
    pub fn path_before(&self) -> &str {
        path_before(&self.path, self.old_path.as_deref(), self.unknown_origin())
    }

    pub fn unknown_origin(&self) -> bool {
        self.change == ChangeKind::Renamed && self.old_path.is_none()
    }

    /// La saisie et la citation ont les mêmes contraintes de chemin que la capture.
    pub fn can_annotate(&self) -> bool {
        review_path(&self.path) && self.old_path.as_deref().is_none_or(|old| old != self.path && review_path(old))
    }

    /// Depuis `harness_changes`. L'ancien chemin d'un renommage est facultatif.
    /// Moins de lignes que les totaux annoncés : le diff est incomplet.
    pub fn from_harness(file: &FileChange) -> Self {
        Self::of_file(file, repository(file))
    }

    /// Le relevé Bash ne contient que des fichiers. Une ligne littérale de la
    /// forme « Subproject commit … » y reste une ligne du fichier.
    pub(super) fn from_measurement(file: &FileChange) -> Self {
        Self::of_file(file, None)
    }

    fn of_file(file: &FileChange, repository: Option<Repository>) -> Self {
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
        let complete = repository.is_some() || count(LineKind::Add) >= file.add as usize && count(LineKind::Del) >= file.del as usize;
        let change = match file.status {
            FileStatus::A => ChangeKind::Added,
            FileStatus::M => ChangeKind::Modified,
            FileStatus::D => ChangeKind::Deleted,
            FileStatus::R => ChangeKind::Renamed,
        };
        Self {
            path: changed_path(&file.path).into(),
            old_path: file.previous_path().map(str::to_string),
            change,
            binary: file.binary,
            rows: if repository.is_some() { Vec::new() } else { rows },
            omitted: (!file.binary && !complete).then_some(Omission::Truncated),
            whole: None,
            repository,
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
        // Une source qui conserve la barre finale de `ls-files` désigne elle aussi un dépôt.
        let repository = (file.repository || file.path.ends_with('/'))
            .then(|| Repository::read(file.lines.iter().map(|l| (l.old, l.new, l.text.as_str()))).unwrap_or_default());
        let lines = if repository.is_some() { &[][..] } else { &file.lines };
        Self {
            path: changed_path(&file.path).into(),
            old_path: file.old_path.as_deref().map(|p| changed_path(p).into()),
            change,
            binary: file.binary,
            rows: lines.iter().map(|l| DiffRow::of(l.old, l.new, l.text.clone())).collect(),
            omitted: file.omitted.filter(|_| repository.is_none()).map(|o| match o {
                Omitted::FileLimit | Omitted::TotalLimit => Omission::Limit,
                Omitted::Unattributed => Omission::Unattributed,
                Omitted::TooLarge => Omission::TooLarge,
                Omitted::NotFile => Omission::NotFile,
                Omitted::Unreadable => Omission::Unreadable,
                Omitted::Remote => Omission::Remote,
            }),
            whole: file.whole.filter(|_| repository.is_none()),
            repository,
            part: (file.part != Part::Commits).then_some(file.part),
        }
    }

    /// Lignes ajoutées et retirées dans tout le fichier, même quand l'affichage est coupé.
    pub fn changed(&self) -> (usize, usize) {
        let count = |kind| self.rows.iter().filter(|r| r.kind == kind).count();
        self.whole.map_or_else(|| (count(LineKind::Add), count(LineKind::Del)), |w| (w.added, w.removed))
    }

    /// Des lignes changées n'ont pas pu être comptées : un total qui le comprend est un minimum.
    pub fn uncounted(&self) -> bool {
        match self.omitted {
            Some(Omission::Limit) => self.whole.is_none(),
            Some(Omission::Unattributed | Omission::TooLarge | Omission::Unreadable | Omission::Remote) => true,
            // Le harness annonce ses propres totaux ; un lien ou un fichier spécial n'a pas de lignes à lui.
            Some(Omission::Truncated | Omission::NotFile) | None => false,
        }
    }

    pub fn detail(&self) -> Detail {
        if self.repository.is_some() {
            return Detail::Repository;
        }
        if self.binary {
            return Detail::Binary;
        }
        match (self.change, self.omitted, self.rows.is_empty()) {
            (ChangeKind::Untracked, None, true) => Detail::Empty,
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
    fn dev_ins_257_le_libelle_reste_sur_une_ligne_sans_servir_de_chemin() {
        let path = "été\nretour\rligne\t2.txt";
        assert_eq!(path_label(path), r#""été\nretour\rligne\t2.txt""#);
        assert_ne!(path_label(path), path_label(&path_label(path)));
        assert_eq!(path_label("prix \"été\".txt"), "prix \"été\".txt");
        assert_eq!(path_label("a\u{2028}b"), r#""a\u{2028}b""#);
        assert_eq!(display_path(path, None, false), path);
        assert!(!review_path(path));
        assert!(!crate::review::links::safe_repo_path(path));
    }

    #[test]
    fn dev_ins_258_un_nom_non_citable_reste_visible_sans_ouvrir_la_saisie() {
        let mut file = harness(&[(None, Some(1), DiffKind::Add, "test")], 1, 0);
        assert!(DiffFile::from_harness(&file).can_annotate());
        file.path = "deux\nlignes.txt".into();
        let diff = DiffFile::from_harness(&file);
        assert_eq!(diff.rows.len(), 1);
        assert_eq!(diff.path, file.path);
        assert!(!diff.can_annotate());
        for old in ["avant\nle déplacement", ".env", "après"] {
            let git = git_file(ChangeStatus::Renamed(80), "après", Some(old), vec![]);
            assert!(!DiffFile::from_git(&git).can_annotate());
        }
    }

    #[test]
    fn mesures() {
        assert_eq!(gutter_chars(12), 5);
        assert_eq!(gutter_chars(4000), 6);
        let row = |t: &str, p: Option<&str>| CodeRow::<()> { number: Some(1), text: t.into(), tokens: None, prefix: p.map(Into::into), separator: false };
        assert_eq!(widest(&[row("abc", Some("+ ")), row("abcd", None)]), 5);
    }

    use crate::harness::{DiffKind, DiffLine, FileChange, FileStatus};
    use inser_core::git::compare::{ChangeStatus, ComparedFile, ComparedLine, Omitted, Part, Whole};

    fn harness(lines: &[(Option<i64>, Option<i64>, DiffKind, &str)], add: u32, del: u32) -> FileChange {
        FileChange {
            old_path: None,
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
        ComparedFile { part: Part::Commits, status, path: path.into(), old_path: old_path.map(Into::into), binary: false, lines, omitted: None, whole: None, repository: false }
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
        // Un ancien hôte peut signaler le renommage sans en donner l'origine.
        let mut h = harness(&[], 0, 0);
        h.status = FileStatus::R;
        let from_harness = DiffFile::from_harness(&h);
        assert_eq!((from_harness.change, from_harness.old_path), (ChangeKind::Renamed, None));
        h.old_path = Some("dossier/prix été.rs".into());
        assert_eq!(DiffFile::from_harness(&h).old_path, h.old_path);
        h.old_path = Some("../hors-du-projet.rs".into());
        assert!(DiffFile::from_harness(&h).unknown_origin());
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
        assert_eq!((DiffFile::from_git(&g).changed(), DiffFile::from_git(&g).uncounted()), ((1, 0), true));
        g.whole = Some(Whole { lines: 9, added: 4, removed: 2 });
        assert_eq!((DiffFile::from_git(&g).changed(), DiffFile::from_git(&g).uncounted()), ((4, 2), false));
        g.lines.clear();
        assert_eq!(DiffFile::from_git(&g).detail(), Detail::Omitted(Omission::Limit));
        g.omitted = Some(Omitted::Unattributed);
        assert_eq!(DiffFile::from_git(&g).detail(), Detail::Omitted(Omission::Unattributed));
        // Un fichier non suivi sans ligne : vide, ou jamais ouvert, avec le motif.
        let mut u = git_file(ChangeStatus::Untracked, "neuf.txt", None, vec![]);
        u.part = Part::Untracked;
        assert_eq!(DiffFile::from_git(&u).detail(), Detail::Empty);
        u.omitted = Some(Omitted::NotFile);
        assert_eq!(DiffFile::from_git(&u).detail(), Detail::Omitted(Omission::NotFile));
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
