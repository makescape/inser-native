//! US33 : comparaison réelle des contenus en mémoire. Chaque contribution est confrontée à la
//! base ligne à ligne (plus longue sous-suite commune) ; les modifications qui touchent la même
//! zone de la base avec des contenus différents forment un conflit, les modifications identiques
//! ne comptent qu'une fois, les autres s'appliquent ensemble. Rien n'est écrit : le résultat est
//! un arbre en mémoire et son empreinte.

use crate::harness::assembly::{Digest, Files};

/// Lignes comparées au plus par fichier et par côté : au-delà, la comparaison est refusée.
pub const MAX_LINES: usize = 2_000;

/// Deux contributions modifient la même zone d'un fichier.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct FileConflict {
    pub path: String,
    /// Les étapes en cause, dans l'ordre des contributions.
    pub nodes: Vec<String>,
    /// Première ligne de la base concernée (à partir de 1).
    pub line: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub enum MergeIssue {
    Conflict(FileConflict),
    TooLarge { path: String },
}

/// L'arbre assemblé (base et contributions) et ce qui empêche de l'utiliser.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Merged {
    pub files: Files,
    pub issues: Vec<MergeIssue>,
}

/// SHA-256 hexadécimal.
pub fn sha_hex(bytes: &[u8]) -> String {
    crate::compose::queue::sha256(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// Empreinte d'un arbre : chemins et contenus, dans l'ordre des chemins.
pub fn digest_files(files: &Files) -> Digest {
    let mut buf = Vec::new();
    for (path, text) in files {
        buf.extend_from_slice(&(path.len() as u64).to_le_bytes());
        buf.extend_from_slice(path.as_bytes());
        buf.extend_from_slice(&(text.len() as u64).to_le_bytes());
        buf.extend_from_slice(text.as_bytes());
    }
    sha_hex(&buf)
}

/// `base[start..end]` remplacé par `lines`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Hunk {
    start: usize,
    end: usize,
    lines: Vec<String>,
}

fn split(text: &str) -> Vec<&str> {
    text.split_inclusive('\n').collect()
}

/// Les remplacements qui transforment `base` en `ours`.
fn hunks(base: &[&str], ours: &[&str]) -> Vec<Hunk> {
    let prefix = base.iter().zip(ours).take_while(|(a, b)| a == b).count();
    let suffix = base[prefix..].iter().rev().zip(ours[prefix..].iter().rev()).take_while(|(a, b)| a == b).count();
    let (b, o) = (&base[prefix..base.len() - suffix], &ours[prefix..ours.len() - suffix]);
    let (n, m) = (b.len(), o.len());
    // lcs[i][j] : longueur de la plus longue sous-suite commune de b[i..] et o[j..].
    let mut lcs = vec![0u32; (n + 1) * (m + 1)];
    let at = |i: usize, j: usize| i * (m + 1) + j;
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            lcs[at(i, j)] = if b[i] == o[j] { lcs[at(i + 1, j + 1)] + 1 } else { lcs[at(i + 1, j)].max(lcs[at(i, j + 1)]) };
        }
    }
    let mut out = Vec::new();
    let (mut i, mut j) = (0, 0);
    let mut open: Option<Hunk> = None;
    while i < n || j < m {
        if i < n && j < m && b[i] == o[j] {
            out.extend(open.take());
            i += 1;
            j += 1;
            continue;
        }
        let hunk = open.get_or_insert(Hunk { start: prefix + i, end: prefix + i, lines: vec![] });
        if j < m && (i == n || lcs[at(i, j + 1)] >= lcs[at(i + 1, j)]) {
            hunk.lines.push(o[j].to_string());
            j += 1;
        } else {
            i += 1;
            hunk.end = prefix + i;
        }
    }
    out.extend(open);
    out
}

/// Deux remplacements touchent la même zone (insertions au même point comprises).
fn overlaps(a: &Hunk, b: &Hunk) -> bool {
    a.start == b.start || (a.start < b.end && b.start < a.end)
}

/// Assemble `contributions` (étape, fichiers modifiés ou ajoutés) sur `base`.
pub fn merge(base: &Files, contributions: &[(String, &Files)]) -> Merged {
    let mut files = base.clone();
    let mut issues = Vec::new();
    let mut paths: Vec<&String> = contributions.iter().flat_map(|(_, f)| f.keys()).collect();
    paths.sort();
    paths.dedup();
    for path in paths {
        let original = base.get(path).map(String::as_str).unwrap_or("");
        let base_lines = split(original);
        let touching: Vec<(&String, &String)> = contributions.iter().filter_map(|(node, f)| f.get(path).map(|t| (node, t))).collect();
        if base_lines.len() > MAX_LINES || touching.iter().any(|(_, t)| split(t).len() > MAX_LINES) {
            issues.push(MergeIssue::TooLarge { path: path.clone() });
            continue;
        }
        let mut all: Vec<(&String, Hunk)> = Vec::new();
        let mut conflict: Option<FileConflict> = None;
        for (node, text) in &touching {
            for hunk in hunks(&base_lines, &split(text)) {
                if all.iter().any(|(_, h)| *h == hunk) {
                    continue;
                }
                if let Some((other, h)) = all.iter().find(|(_, h)| overlaps(h, &hunk)) {
                    let c = conflict.get_or_insert(FileConflict { path: path.clone(), nodes: vec![], line: h.start.min(hunk.start) + 1 });
                    for n in [*other, *node] {
                        if !c.nodes.contains(n) {
                            c.nodes.push(n.clone());
                        }
                    }
                    continue;
                }
                all.push((node, hunk));
            }
        }
        if let Some(c) = conflict {
            issues.push(MergeIssue::Conflict(c));
            continue;
        }
        all.sort_by_key(|(_, h)| (h.start, h.end));
        let mut out = String::new();
        let mut at = 0;
        for (_, h) in &all {
            out.extend(base_lines[at..h.start].iter().copied());
            out.extend(h.lines.iter().map(String::as_str));
            at = h.end;
        }
        out.extend(base_lines[at..].iter().copied());
        files.insert(path.clone(), out);
    }
    Merged { files, issues }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    fn tree(pairs: &[(&str, &str)]) -> Files {
        pairs.iter().map(|(p, t)| (p.to_string(), t.to_string())).collect::<BTreeMap<_, _>>()
    }

    const BASE: &str = "un\ndeux\ntrois\nquatre\n";

    #[test]
    fn assembly_fusion_de_lignes_distinctes() {
        let base = tree(&[("lib.rs", BASE)]);
        let a = tree(&[("lib.rs", "un\nDEUX\ntrois\nquatre\n"), ("a.rs", "a\n")]);
        let b = tree(&[("lib.rs", "un\ndeux\ntrois\nQUATRE\ncinq\n")]);
        let m = merge(&base, &[("a".into(), &a), ("b".into(), &b)]);
        assert!(m.issues.is_empty(), "{:?}", m.issues);
        assert_eq!(m.files["lib.rs"], "un\nDEUX\ntrois\nQUATRE\ncinq\n");
        assert_eq!(m.files["a.rs"], "a\n");
        // La base reste intacte.
        assert_eq!(base["lib.rs"], BASE);
    }

    #[test]
    fn assembly_meme_ligne_conflit_et_changement_identique_compte_une_fois() {
        let base = tree(&[("lib.rs", BASE)]);
        let a = tree(&[("lib.rs", "un\nDEUX-a\ntrois\nquatre\n")]);
        let b = tree(&[("lib.rs", "un\nDEUX-b\ntrois\nquatre\n")]);
        let m = merge(&base, &[("a".into(), &a), ("b".into(), &b)]);
        assert_eq!(m.issues, [MergeIssue::Conflict(FileConflict { path: "lib.rs".into(), nodes: vec!["a".into(), "b".into()], line: 2 })]);
        assert_eq!(m.files["lib.rs"], BASE, "un fichier en conflit n'est pas assemblé");
        let same = merge(&base, &[("a".into(), &a), ("b".into(), &a)]);
        assert!(same.issues.is_empty());
        assert_eq!(same.files["lib.rs"], "un\nDEUX-a\ntrois\nquatre\n");
    }

    #[test]
    fn assembly_nouveau_fichier_divergent_et_taille_bornee() {
        let base = Files::new();
        let a = tree(&[("n.rs", "a\n")]);
        let b = tree(&[("n.rs", "b\n")]);
        let m = merge(&base, &[("a".into(), &a), ("b".into(), &b)]);
        assert!(matches!(&m.issues[..], [MergeIssue::Conflict(c)] if c.path == "n.rs" && c.line == 1));
        let big = tree(&[("big.rs", &"x\n".repeat(MAX_LINES + 1))]);
        let m = merge(&base, &[("a".into(), &big)]);
        assert_eq!(m.issues, [MergeIssue::TooLarge { path: "big.rs".into() }]);
    }

    #[test]
    fn assembly_insertions_et_suppressions_de_lignes() {
        let base = tree(&[("l", BASE)]);
        let a = tree(&[("l", "zero\nun\ndeux\ntrois\nquatre\n")]);
        let b = tree(&[("l", "un\ndeux\nquatre\n")]);
        let m = merge(&base, &[("a".into(), &a), ("b".into(), &b)]);
        assert!(m.issues.is_empty(), "{:?}", m.issues);
        assert_eq!(m.files["l"], "zero\nun\ndeux\nquatre\n");
        assert_ne!(digest_files(&m.files), digest_files(&base));
        assert_eq!(digest_files(&m.files), digest_files(&m.files.clone()));
    }
}
