//! Fusion des listes de fichiers de plusieurs racines pour l'ouverture rapide
//! (features/palette/merge.ts). Module pur.

use std::collections::HashSet;

use inser_ui::workspace::FolderId;

/// Fichier d'une racine : chemin relatif à elle, séparé par `/`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FolderFile {
    pub folder_id: FolderId,
    pub rel: String,
}

/// Un résultat de la recherche floue (score : plus grand, meilleur).
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub target: String,
    pub score: u32,
    /// Positions (en caractères) retenues dans `target`.
    pub indexes: Vec<u32>,
}

/// Résultats d'une racine.
pub struct FolderHits {
    pub folder_id: FolderId,
    pub hits: Vec<Hit>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MergedHit {
    pub file: FolderFile,
    pub score: u32,
    pub indexes: Vec<u32>,
}

/// Résultats de toutes les racines, par score décroissant ; à score égal, l'ordre des
/// racines puis celui de la recherche. Au plus `limit`.
pub fn merge_hits(groups: Vec<FolderHits>, limit: usize) -> Vec<MergedHit> {
    let mut all: Vec<(usize, MergedHit)> = Vec::new();
    for group in groups {
        for hit in group.hits {
            let order = all.len();
            all.push((
                order,
                MergedHit { file: FolderFile { folder_id: group.folder_id, rel: hit.target }, score: hit.score, indexes: hit.indexes },
            ));
        }
    }
    all.sort_by(|(oa, a), (ob, b)| b.score.cmp(&a.score).then(oa.cmp(ob)));
    all.into_iter().take(limit).map(|(_, h)| h).collect()
}

/// Liste sans saisie : les fichiers ouverts (récents) d'abord, dans leur ordre, puis ceux
/// de chaque racine, dans l'ordre des racines. Au plus `limit`, sans doublon.
pub fn head_files(open: &[FolderFile], lists: &[(FolderId, &[String])], limit: usize) -> Vec<FolderFile> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut push = |file: FolderFile, out: &mut Vec<FolderFile>| {
        if out.len() >= limit || !seen.insert(file.clone()) {
            return;
        }
        out.push(file);
    };
    for f in open {
        push(f.clone(), &mut out);
    }
    for (folder_id, files) in lists {
        for rel in files.iter() {
            if out.len() >= limit {
                return out;
            }
            push(FolderFile { folder_id: *folder_id, rel: rel.clone() }, &mut out);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(target: &str, score: u32) -> Hit {
        Hit { target: target.into(), score, indexes: vec![0] }
    }

    fn ff(folder_id: FolderId, rel: &str) -> FolderFile {
        FolderFile { folder_id, rel: rel.into() }
    }

    #[test]
    fn merge_tri_par_score_puis_ordre_des_racines() {
        let merged = merge_hits(
            vec![
                FolderHits { folder_id: 1, hits: vec![hit("src/main.rs", 50), hit("lib.rs", 90)] },
                FolderHits { folder_id: 2, hits: vec![hit("main.rs", 90), hit("x/main.rs", 20)] },
            ],
            10,
        );
        let ids: Vec<String> = merged.iter().map(|m| format!("{}:{}", m.file.folder_id, m.file.rel)).collect();
        assert_eq!(ids, ["1:lib.rs", "2:main.rs", "1:src/main.rs", "2:x/main.rs"]);
    }

    #[test]
    fn merge_limite_apres_fusion() {
        let merged = merge_hits(
            vec![
                FolderHits { folder_id: 1, hits: vec![hit("a", 10), hit("b", 20)] },
                FolderHits { folder_id: 2, hits: vec![hit("c", 30)] },
            ],
            2,
        );
        let rels: Vec<&str> = merged.iter().map(|m| m.file.rel.as_str()).collect();
        assert_eq!(rels, ["c", "b"]);
    }

    #[test]
    fn head_files_ouverts_d_abord_sans_doublon() {
        let a = vec!["a.ts".to_string(), "b.ts".to_string()];
        let head = head_files(&[ff(2, "b.ts")], &[(1, &a), (2, &a)], 10);
        let ids: Vec<String> = head.iter().map(|f| format!("{}:{}", f.folder_id, f.rel)).collect();
        assert_eq!(ids, ["2:b.ts", "1:a.ts", "1:b.ts", "2:a.ts"]);
    }

    #[test]
    fn head_files_limite() {
        let l = vec!["a".to_string(), "b".to_string(), "c".to_string()];
        let head = head_files(&[], &[(1, &l)], 2);
        assert_eq!(head.iter().map(|f| f.rel.as_str()).collect::<Vec<_>>(), ["a", "b"]);
    }
}
