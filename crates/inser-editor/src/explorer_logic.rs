//! Logique pure de l'explorateur : réordonnement des racines (features/explorer/reorder.ts),
//! teintes Git des fichiers (features/git/store.ts : `decorate`, `toneForPath`) et routage
//! des événements de surveillance (features/live/route.ts).

use std::collections::{HashMap, HashSet};

use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_core::git::GitStatus;
use inser_core::git::porcelain::EntryKind;
use inser_ui::workspace::FileKey;

use crate::paths::parent_path;

/// Point d'insertion d'une racine glissée, de 0 à `heads.len()`. `heads` : haut de chaque
/// en-tête de racine ; sur un en-tête, sa moitié haute insère avant, sa moitié basse
/// après ; dans le contenu d'une racine, après elle.
pub fn drop_index(heads: &[f64], head_height: f64, y: f64) -> usize {
    if heads.is_empty() || y < heads[0] {
        return 0;
    }
    let mut i = heads.len() - 1;
    while i > 0 && y < heads[i] {
        i -= 1;
    }
    if y < heads[i] + head_height {
        return if y < heads[i] + head_height / 2.0 { i } else { i + 1 };
    }
    i + 1
}

/// Index final d'une racine partie de `from` et insérée en `insert` ; `None` si elle ne
/// bouge pas.
pub fn move_target(from: usize, insert: usize) -> Option<usize> {
    if insert == from || insert == from + 1 {
        return None;
    }
    Some(if insert > from { insert - 1 } else { insert })
}

/// Ligne focalisable voisine de `from` (`step` : +1 ou -1) ; les lignes non focalisables
/// (état d'un dossier indisponible) sont sautées. `None` au bord.
pub fn next_focusable(focusable: &[bool], from: usize, step: isize) -> Option<usize> {
    let mut next = from as isize + step;
    while next >= 0 && (next as usize) < focusable.len() && !focusable[next as usize] {
        next += step;
    }
    (next >= 0 && (next as usize) < focusable.len()).then_some(next as usize)
}

/// Nouvelle place d'une racine déplacée d'un cran (Alt+↑/↓) ; `None` au bord.
pub fn step_target(from: usize, step: isize, count: usize) -> Option<usize> {
    let to = from as isize + step;
    (to >= 0 && (to as usize) < count && step != 0).then_some(to as usize)
}

/// Annonce d'un déplacement de racine (lecteur d'écran).
pub fn move_announcement(label: &str, to: usize, count: usize) -> String {
    tr_format!("Moved “{label}” to position {} of {count}.", "« {label} » déplacé en position {} sur {count}.", to + 1)
}

/// Défilement pendant un glisser : vers le haut près du bord haut, vers le bas près du
/// bord bas (24 px, 10 px par mouvement, comme l'original).
pub fn edge_scroll(y: f64, top: f64, bottom: f64) -> f64 {
    if y < top + 24.0 {
        -10.0
    } else if y > bottom - 24.0 {
        10.0
    } else {
        0.0
    }
}

/// Teinte Git d'un fichier ou dossier de l'explorateur.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Tone {
    Ignored,
    Untracked,
    Added,
    Deleted,
    Modified,
    Conflict,
}

/// Ce que l'arbre ne montre pas : le `files.exclude` par défaut de VS Code.
pub fn excluded(name: &str) -> bool {
    matches!(name, ".git" | ".svn" | ".hg" | ".DS_Store" | "Thumbs.db")
}

impl Tone {
    pub fn label(self) -> &'static str {
        match self {
            Tone::Modified => tr("modified", "modifié"),
            Tone::Added => tr("added", "ajouté"),
            Tone::Untracked => tr("untracked", "non suivi"),
            Tone::Deleted => tr("deleted", "supprimé"),
            Tone::Conflict => tr("conflicted", "en conflit"),
            Tone::Ignored => tr("ignored", "ignoré"),
        }
    }

    /// La lettre à droite d'un fichier, ou le point d'un dossier qui contient des changements.
    pub fn badge(self, dir: bool) -> Option<&'static str> {
        Some(match self {
            Tone::Ignored => return None,
            _ if dir => "•",
            Tone::Modified => "M",
            Tone::Added => "A",
            Tone::Untracked => "U",
            Tone::Deleted => "D",
            Tone::Conflict => "!",
        })
    }
}

pub fn tone_of(kind: EntryKind, index: char, worktree: char) -> Tone {
    match kind {
        EntryKind::Unmerged => Tone::Conflict,
        EntryKind::Untracked => Tone::Untracked,
        EntryKind::Ignored => Tone::Ignored,
        EntryKind::Renamed | EntryKind::Copied => Tone::Added,
        EntryKind::Changed if index == 'A' => Tone::Added,
        EntryKind::Changed if index == 'D' || worktree == 'D' => Tone::Deleted,
        EntryKind::Changed => Tone::Modified,
    }
}

/// Teintes de l'explorateur, indexées par fichier.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tones {
    pub tones: HashMap<FileKey, Tone>,
    pub ignored_dirs: HashSet<FileKey>,
}

impl Tones {
    /// Teintes des dépôts : `statuses` sont les états Git, chacun sur sa machine.
    pub fn decorate<'a>(statuses: impl IntoIterator<Item = (&'a str, &'a GitStatus)>) -> Self {
        let mut out = Tones::default();
        for (machine, status) in statuses {
            let at = |path: &str| FileKey { machine: machine.to_string(), path: path.to_string() };
            for e in &status.entries {
                let tone = tone_of(e.entry.kind, e.entry.index, e.entry.worktree);
                if tone == Tone::Ignored {
                    if e.entry.path.ends_with('/') {
                        out.ignored_dirs.insert(at(&e.abs_path));
                    }
                    out.tones.entry(at(&e.abs_path)).or_insert(Tone::Ignored);
                    continue;
                }
                out.raise(at(&e.abs_path), tone);
                // Les dossiers prennent la teinte la plus forte de leur contenu.
                let folder_tone = if tone == Tone::Deleted { Tone::Modified } else { tone };
                let mut dir = parent_path(&e.abs_path).to_string();
                while dir.len() >= status.repo.len() {
                    out.raise(at(&dir), folder_tone);
                    let next = parent_path(&dir).to_string();
                    if next == dir {
                        break;
                    }
                    dir = next;
                }
            }
        }
        out
    }

    fn raise(&mut self, key: FileKey, tone: Tone) {
        let current = self.tones.get(&key).copied();
        if current.is_none_or(|c| tone > c) {
            self.tones.insert(key, tone);
        }
    }

    /// Teinte d'un fichier, héritée d'un dossier ignoré au besoin.
    pub fn for_path(&self, key: &FileKey) -> Option<Tone> {
        if let Some(t) = self.tones.get(key) {
            return Some(*t);
        }
        if self.ignored_dirs.is_empty() {
            return None;
        }
        let mut dir = parent_path(&key.path).to_string();
        loop {
            if self.ignored_dirs.contains(&FileKey { machine: key.machine.clone(), path: dir.clone() }) {
                return Some(Tone::Ignored);
            }
            let next = parent_path(&dir).to_string();
            if next == dir {
                return None;
            }
            dir = next;
        }
    }
}

/// Événement de surveillance routé vers les fichiers du workspace.
#[derive(Clone, Debug, PartialEq)]
pub struct RoutedEvent {
    /// Fichiers changés, hors `.git`, sur la machine du dossier surveillé.
    pub files: Vec<FileKey>,
    pub rescan: bool,
    /// Un dossier `.git` est apparu ou a disparu.
    pub git_dir_changed: bool,
}

fn is_git_internal(path: &str) -> bool {
    path.match_indices(".git").any(|(i, _)| {
        let before = path[..i].ends_with(['/', '\\']);
        let after = path[i + 4..].is_empty() || path[i + 4..].starts_with(['/', '\\']);
        before && after
    })
}

fn is_git_dir(path: &str) -> bool {
    path.strip_suffix(".git").is_some_and(|p| p.ends_with(['/', '\\']))
}

pub fn route_watch_event(machine: &str, paths: &[String], rescan: bool) -> RoutedEvent {
    RoutedEvent {
        files: paths
            .iter()
            .filter(|p| !is_git_internal(p))
            .map(|p| FileKey { machine: machine.to_string(), path: p.clone() })
            .collect(),
        rescan,
        git_dir_changed: paths.iter().any(|p| is_git_dir(p)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_core::git::FileStatus;
    use inser_core::git::porcelain::StatusEntry;

    #[test]
    fn exclusions_par_defaut_de_vs_code() {
        assert!([".git", ".svn", ".hg", ".DS_Store", "Thumbs.db"].into_iter().all(excluded));
        assert!(![".github", ".gitignore", "git", ".env", "src"].into_iter().any(excluded));
    }

    #[test]
    fn lettre_d_un_fichier_et_point_d_un_dossier() {
        assert_eq!((Tone::Modified.badge(false), Tone::Untracked.badge(false)), (Some("M"), Some("U")));
        assert_eq!((Tone::Modified.badge(true), Tone::Ignored.badge(true), Tone::Ignored.badge(false)), (Some("•"), None, None));
    }

    #[test]
    fn navigation_au_clavier() {
        let rows = [true, false, true, true];
        assert_eq!(next_focusable(&rows, 0, 1), Some(2));
        assert_eq!(next_focusable(&rows, 2, -1), Some(0));
        assert_eq!(next_focusable(&rows, 3, 1), None);
        assert_eq!(next_focusable(&rows, 0, -1), None);
        assert_eq!(step_target(0, -1, 3), None);
        assert_eq!(step_target(0, 1, 3), Some(1));
        assert_eq!(step_target(2, 1, 3), None);
        assert_eq!(move_announcement("api", 1, 3), "Moved “api” to position 2 of 3.");
        assert_eq!(edge_scroll(5.0, 0.0, 300.0), -10.0);
        assert_eq!(edge_scroll(290.0, 0.0, 300.0), 10.0);
        assert_eq!(edge_scroll(150.0, 0.0, 300.0), 0.0);
    }

    #[test]
    fn point_d_insertion() {
        let heads = [0.0, 100.0, 120.0];
        assert_eq!(drop_index(&heads, 28.0, 5.0), 0);
        assert_eq!(drop_index(&heads, 28.0, 20.0), 1);
        assert_eq!(drop_index(&heads, 28.0, 105.0), 1);
        assert_eq!(drop_index(&heads, 28.0, 120.0), 2);
        assert_eq!(drop_index(&heads, 28.0, 130.0), 2);
        assert_eq!(drop_index(&heads, 28.0, 150.0), 3);
        assert_eq!(drop_index(&heads, 28.0, 60.0), 1);
        assert_eq!(drop_index(&heads, 28.0, 900.0), 3);
        assert_eq!(drop_index(&heads, 28.0, -10.0), 0);
        assert_eq!(drop_index(&[], 28.0, 10.0), 0);
    }

    #[test]
    fn index_final() {
        assert_eq!(move_target(0, 0), None);
        assert_eq!(move_target(0, 1), None);
        assert_eq!(move_target(0, 2), Some(1));
        assert_eq!(move_target(0, 3), Some(2));
        assert_eq!(move_target(2, 0), Some(0));
        assert_eq!(move_target(2, 2), None);
        assert_eq!(move_target(2, 3), None);
        assert_eq!(move_target(1, 0), Some(0));
    }

    fn entry(kind: EntryKind, path: &str, abs: &str, index: char, worktree: char) -> FileStatus {
        FileStatus { entry: StatusEntry { kind, path: path.into(), orig_path: None, index, worktree }, abs_path: abs.into() }
    }

    #[test]
    fn teintes_des_fichiers_et_dossiers() {
        let status = GitStatus {
            repo: "/r".into(),
            branch: Default::default(),
            entries: vec![
                entry(EntryKind::Changed, "src/a.rs", "/r/src/a.rs", '.', 'M'),
                entry(EntryKind::Untracked, "src/new.rs", "/r/src/new.rs", '?', '?'),
                entry(EntryKind::Changed, "gone.rs", "/r/gone.rs", '.', 'D'),
                entry(EntryKind::Ignored, "target/", "/r/target", '!', '!'),
            ],
        };
        let t = Tones::decorate([("local", &status)]);
        let k = |p: &str| FileKey::local(p);
        assert_eq!(t.for_path(&k("/r/src/a.rs")), Some(Tone::Modified));
        assert_eq!(t.for_path(&k("/r/src/new.rs")), Some(Tone::Untracked));
        assert_eq!(t.for_path(&k("/r/src")), Some(Tone::Modified));
        assert_eq!(t.for_path(&k("/r/gone.rs")), Some(Tone::Deleted));
        assert_eq!(t.for_path(&k("/r")), Some(Tone::Modified));
        assert_eq!(t.for_path(&k("/r/target/debug/x")), Some(Tone::Ignored));
        assert_eq!(t.for_path(&k("/r/README.md")), None);
        assert_eq!(tone_of(EntryKind::Unmerged, 'U', 'U'), Tone::Conflict);
        assert_eq!(tone_of(EntryKind::Changed, 'A', '.'), Tone::Added);
    }

    #[test]
    fn routage_de_la_surveillance() {
        let paths = vec!["C:\\r\\src\\a.rs".to_string(), "C:\\r\\.git\\index".into(), "C:\\r\\.git".into(), "C:\\r\\.github\\x".into()];
        let r = route_watch_event("local", &paths, false);
        assert_eq!(r.files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), vec!["C:\\r\\src\\a.rs", "C:\\r\\.github\\x"]);
        assert!(r.git_dir_changed);
        assert!(!route_watch_event("local", &["/r/a".into()], true).git_dir_changed);
    }
}
