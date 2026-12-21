//! Résultats de recherche groupés par racine (features/search/groups.ts). Module pur.

use std::collections::HashSet;

use inser_core::backend::FileMatches;
use inser_ui::workspace::FolderId;

/// État de la recherche dans une racine. `Skipped` : racine non montée, donc non cherchée.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupStatus {
    Running,
    Done,
    Error,
    Skipped,
}

#[derive(Clone, Debug)]
pub struct SearchGroup {
    pub folder_id: FolderId,
    pub label: String,
    pub machine: String,
    pub root: String,
    pub status: GroupStatus,
    pub files: Vec<FileMatches>,
    pub line_count: usize,
    pub match_count: usize,
    pub truncated: bool,
    /// Erreur, ou raison pour laquelle la racine n'est pas cherchée.
    pub message: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchStatus {
    Idle,
    Running,
    Done,
    Invalid,
    Error,
}

/// État global d'une recherche à partir de ses groupes.
pub fn overall_status(groups: &[SearchGroup]) -> SearchStatus {
    let searched: Vec<_> = groups.iter().filter(|g| g.status != GroupStatus::Skipped).collect();
    if searched.is_empty() {
        return if groups.is_empty() { SearchStatus::Idle } else { SearchStatus::Done };
    }
    if searched.iter().any(|g| g.status == GroupStatus::Running) {
        return SearchStatus::Running;
    }
    if searched.iter().all(|g| g.status == GroupStatus::Error) {
        return SearchStatus::Error;
    }
    SearchStatus::Done
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Totals {
    pub files: usize,
    pub matches: usize,
    pub truncated: bool,
}

/// Totaux de tous les groupes.
pub fn totals(groups: &[SearchGroup]) -> Totals {
    let mut t = Totals::default();
    for g in groups {
        t.files += g.files.len();
        t.matches += g.match_count;
        t.truncated |= g.truncated;
    }
    t
}

/// Clé de repli d'un fichier de résultats (chemin relatif à sa racine).
pub fn file_row_key(folder_id: FolderId, path: &str) -> String {
    format!("f:{folder_id}:{path}")
}

/// Clé de repli d'un groupe.
pub fn group_row_key(folder_id: FolderId) -> String {
    format!("g:{folder_id}")
}

/// Une ligne affichée, par indices dans les groupes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    Group { group: usize, collapsed: bool },
    File { group: usize, file: usize, collapsed: bool },
    Match { group: usize, file: usize, line: usize },
}

/// Lignes affichées. Avec `headers`, chaque racine a son en-tête (avec ses résultats,
/// ou signalée non cherchée / en échec) ; sans, seuls les fichiers sont listés.
pub fn build_rows(groups: &[SearchGroup], collapsed: &HashSet<String>, headers: bool) -> Vec<Row> {
    let mut out = Vec::new();
    for (gi, group) in groups.iter().enumerate() {
        if headers {
            // Une racine cherchée sans résultat ne prend pas de place.
            if group.status != GroupStatus::Skipped && group.status != GroupStatus::Error && group.files.is_empty() {
                continue;
            }
            let is_collapsed = collapsed.contains(&group_row_key(group.folder_id));
            out.push(Row::Group { group: gi, collapsed: is_collapsed });
            if is_collapsed {
                continue;
            }
        }
        for (fi, file) in group.files.iter().enumerate() {
            let is_collapsed = collapsed.contains(&file_row_key(group.folder_id, &file.path));
            out.push(Row::File { group: gi, file: fi, collapsed: is_collapsed });
            if !is_collapsed {
                for li in 0..file.matches.len() {
                    out.push(Row::Match { group: gi, file: fi, line: li });
                }
            }
        }
    }
    out
}

/// Clé de repli d'une ligne repliable.
pub fn collapse_key(groups: &[SearchGroup], row: Row) -> Option<String> {
    match row {
        Row::Group { group, .. } => Some(group_row_key(groups[group].folder_id)),
        Row::File { group, file, .. } => Some(file_row_key(groups[group].folder_id, &groups[group].files[file].path)),
        Row::Match { .. } => None,
    }
}

/// Colonnes (à partir de 1, fin exclue) de la première occurrence d'une ligne, en
/// caractères comme les positions de l'éditeur, à partir de celles du moteur en unités
/// UTF-16 (`col`, `end_col`) et de l'extrait : le préfixe retiré avant l'extrait (indentation,
/// ou début coupé) compte un caractère par unité. Sans occurrence dans l'extrait, telles quelles.
pub fn char_columns(col: u32, end_col: u32, preview: &str, ranges: &[[u32; 2]]) -> (u32, u32) {
    let Some(&[a, b]) = ranges.first() else { return (col, end_col) };
    let units: Vec<u16> = preview.encode_utf16().collect();
    let Some(prefix) = col.checked_sub(1).and_then(|c| c.checked_sub(a)) else { return (col, end_col) };
    if a > b || b as usize > units.len() {
        return (col, end_col);
    }
    let chars = |n: u32| String::from_utf16_lossy(&units[..n as usize]).chars().count() as u32;
    let start = prefix + chars(a) + 1;
    let end = if end_col == prefix + b + 1 { prefix + chars(b) + 1 } else { start + end_col.saturating_sub(col) };
    (start, end)
}

/// Ligne voisine pour la navigation au clavier dans les résultats (SearchView.tsx :
/// flèches, Début, Fin) : `None` au-dessus de la première ligne (retour au champ).
pub fn step_row(current: usize, len: usize, key: NavKey) -> Option<usize> {
    let last = len.saturating_sub(1);
    match key {
        NavKey::Down => Some((current + 1).min(last)),
        NavKey::Up => current.checked_sub(1),
        NavKey::Home => Some(0),
        NavKey::End => Some(last),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NavKey {
    Up,
    Down,
    Home,
    End,
}

/// Découpe un extrait selon ses occurrences (`[début, fin)` en unités UTF-16) :
/// `(texte, surligné)` dans l'ordre, chevauchements ignorés.
pub fn preview_parts(preview: &str, ranges: &[[u32; 2]]) -> Vec<(String, bool)> {
    let units: Vec<u16> = preview.encode_utf16().collect();
    let slice = |a: usize, b: usize| String::from_utf16_lossy(&units[a.min(units.len())..b.min(units.len())]);
    let mut parts = Vec::new();
    let mut at = 0usize;
    for &[start, end] in ranges {
        let (start, end) = (start as usize, end as usize);
        if start < at {
            continue;
        }
        if start > at {
            parts.push((slice(at, start), false));
        }
        parts.push((slice(start, end), true));
        at = end;
    }
    parts.push((slice(at, units.len()), false));
    parts.retain(|(s, _)| !s.is_empty());
    parts
}

/// Regroupement des milliers selon la langue de l'interface.
pub fn number(n: usize) -> String {
    let separator = if inser_core::i18n::is_fr() { '\u{202f}' } else { ',' };
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(separator);
        }
        out.push(c);
    }
    out
}

pub fn plural(n: usize, one: &str, many: &str) -> String {
    let singular = n == 1 || (n == 0 && inser_core::i18n::is_fr());
    format!("{} {}", number(n), if singular { one } else { many })
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_core::backend::LineMatch;

    fn m(line: u64) -> LineMatch {
        LineMatch { line, col: 1, end_col: 2, preview: "x".into(), ranges: vec![[0, 1]] }
    }

    fn group(folder_id: FolderId, status: GroupStatus, files: &[&str]) -> SearchGroup {
        SearchGroup {
            folder_id,
            label: format!("d{folder_id}"),
            machine: "local".into(),
            root: format!("/r{folder_id}"),
            status,
            files: files.iter().map(|p| FileMatches { path: (*p).into(), matches: vec![m(1), m(2)] }).collect(),
            line_count: files.len() * 2,
            match_count: files.len() * 2,
            truncated: false,
            message: (status == GroupStatus::Skipped).then(|| "Hors ligne : non cherché".into()),
        }
    }

    fn shape(groups: &[SearchGroup], rows: &[Row]) -> Vec<String> {
        rows.iter()
            .map(|r| match *r {
                Row::Group { group, .. } => format!("G{}", groups[group].folder_id),
                Row::File { group, file, .. } => format!("F{}:{}", groups[group].folder_id, groups[group].files[file].path),
                Row::Match { group, file, line } => format!("  {}", groups[group].files[file].matches[line].line),
            })
            .collect()
    }

    #[test]
    fn une_seule_racine_pas_d_en_tete() {
        let g = [group(1, GroupStatus::Done, &["a.ts"])];
        assert_eq!(shape(&g, &build_rows(&g, &HashSet::new(), false)), ["F1:a.ts", "  1", "  2"]);
    }

    #[test]
    fn plusieurs_racines_groupees() {
        let g = [group(1, GroupStatus::Done, &["a.ts"]), group(2, GroupStatus::Done, &[]), group(3, GroupStatus::Skipped, &[])];
        let rows = build_rows(&g, &HashSet::new(), true);
        assert_eq!(shape(&g, &rows), ["G1", "F1:a.ts", "  1", "  2", "G3"]);
        let Some(Row::Group { group, .. }) = rows.last().copied() else { panic!() };
        assert_eq!(g[group].message.as_deref(), Some("Hors ligne : non cherché"));
    }

    #[test]
    fn repli_par_racine() {
        let g = [group(1, GroupStatus::Done, &["a.ts"]), group(2, GroupStatus::Done, &["a.ts"])];
        let collapsed: HashSet<String> = [group_row_key(1), file_row_key(2, "a.ts")].into_iter().collect();
        assert_eq!(shape(&g, &build_rows(&g, &collapsed, true)), ["G1", "G2", "F2:a.ts"]);
    }

    #[test]
    fn statut_global_et_totaux() {
        use GroupStatus::*;
        assert_eq!(overall_status(&[]), SearchStatus::Idle);
        assert_eq!(overall_status(&[group(1, Skipped, &[])]), SearchStatus::Done);
        assert_eq!(overall_status(&[group(1, Done, &[]), group(2, Running, &[])]), SearchStatus::Running);
        assert_eq!(overall_status(&[group(1, Error, &[]), group(2, Skipped, &[])]), SearchStatus::Error);
        assert_eq!(overall_status(&[group(1, Error, &[]), group(2, Done, &[])]), SearchStatus::Done);
        assert_eq!(
            totals(&[group(1, Done, &["a", "b"]), group(2, Done, &["c"])]),
            Totals { files: 3, matches: 6, truncated: false }
        );
    }

    #[test]
    fn extrait_decoupe_en_utf16() {
        let parts = preview_parts("é foo foo", &[[2, 5], [3, 4], [6, 9]]);
        assert_eq!(parts, [("é ".into(), false), ("foo".into(), true), (" ".into(), false), ("foo".into(), true)]);
    }

    #[test]
    fn counts_in_both_languages() {
        assert_eq!(number(12345), "12,345");
        assert_eq!(plural(0, "file", "files"), "0 files");
        assert_eq!(plural(1, "file", "files"), "1 file");
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            assert_eq!(number(12345), "12\u{202f}345");
            assert_eq!(plural(0, "fichier", "fichiers"), "0 fichier");
            assert_eq!(plural(1, "fichier", "fichiers"), "1 fichier");
        });
    }

    #[test]
    fn colonnes_en_caracteres() {
        // « 😀 x = 1 » : l'emoji compte deux unités UTF-16, un caractère.
        let preview = "😀 x = 1";
        // `x` : unités [3, 4) dans l'extrait, indentation de 4 retirée.
        assert_eq!(char_columns(8, 9, preview, &[[3, 4]]), (7, 8));
        // Sans caractère hors BMP, rien ne change.
        assert_eq!(char_columns(5, 9, "abc def", &[[0, 3]]), (5, 9));
        // Début coupé (« … ») : le préfixe compte un pour un.
        assert_eq!(char_columns(101, 103, "…😀ab", &[[3, 5]]), (100, 102));
        // Pas d'occurrence dans l'extrait : telles quelles.
        assert_eq!(char_columns(3, 4, "abc", &[]), (3, 4));
    }

    #[test]
    fn navigation_des_lignes() {
        assert_eq!(step_row(0, 3, NavKey::Down), Some(1));
        assert_eq!(step_row(2, 3, NavKey::Down), Some(2));
        assert_eq!(step_row(0, 3, NavKey::Up), None);
        assert_eq!(step_row(1, 3, NavKey::Home), Some(0));
        assert_eq!(step_row(0, 3, NavKey::End), Some(2));
    }
}
