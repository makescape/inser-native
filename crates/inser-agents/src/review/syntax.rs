//! Coloration ligne par ligne d'un fichier de la tâche (port de `review/syntax.ts`, aperçu et
//! diff). L'original colore avec l'analyseur Lezer de l'éditeur ; ici, la coloration elle-même
//! revient à la vue (tree-sitter de `gpui_kit::component` / thème de l'éditeur). Ce module garde la
//! logique qui n'en dépend pas : le langage d'un chemin, le plafond, et le découpage d'un diff en
//! deux côtés colorés séparément puis réentrelacés ([`diff_sides`], [`interleave`]).

use crate::harness::DiffKind;

/// Au-delà, le texte reste simple : colorer coûterait plus que lire.
pub const MAX_HIGHLIGHT: usize = 200_000;

/// Le nom de langage d'un chemin : son extension (en minuscules), ou `makefile` ; vide : inconnu.
pub fn lang_of(path: &str) -> String {
    let base = &path[path.rfind(['/', '\\']).map_or(0, |i| i + 1)..];
    if matches!(base, "GNUmakefile" | "Makefile" | "makefile") {
        return "makefile".into();
    }
    match base.rfind('.') {
        Some(dot) if dot > 0 => base[dot + 1..].to_lowercase(),
        _ => String::new(),
    }
}

/// Les deux côtés d'un diff : l'ancien texte (lignes ` ` et `-`) et le nouveau (` ` et `+`),
/// chacun à colorer d'un bloc (le contexte d'analyse reste juste d'une ligne à l'autre).
pub fn diff_sides<'a>(lines: impl IntoIterator<Item = (DiffKind, &'a str)> + Clone) -> (String, String) {
    let before: Vec<&str> = lines.clone().into_iter().filter(|(k, _)| *k != DiffKind::Add).map(|(_, t)| t).collect();
    let after: Vec<&str> = lines.into_iter().filter(|(k, _)| *k != DiffKind::Del).map(|(_, t)| t).collect();
    (before.join("\n"), after.join("\n"))
}

/// Réentrelace les lignes colorées des deux côtés : chaque ligne prend ses morceaux du côté où
/// elle existe (l'ancien pour `-`, le nouveau sinon) ; une ligne manquante est vide.
pub fn interleave<T: Clone>(kinds: &[DiffKind], old: &[Vec<T>], now: &[Vec<T>]) -> Vec<Vec<T>> {
    let (mut a, mut b) = (0, 0);
    kinds
        .iter()
        .map(|k| match k {
            DiffKind::Del => {
                a += 1;
                old.get(a - 1).cloned().unwrap_or_default()
            }
            DiffKind::Add => {
                b += 1;
                now.get(b - 1).cloned().unwrap_or_default()
            }
            DiffKind::Context => {
                a += 1;
                b += 1;
                now.get(b - 1).cloned().unwrap_or_default()
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// « langage d'un chemin : extension, Makefile, rien »
    #[test]
    fn langage_d_un_chemin() {
        assert_eq!(lang_of("src/a.TSX"), "tsx");
        assert_eq!(lang_of("C:\\x\\Makefile"), "makefile");
        assert_eq!(lang_of("README"), "");
        assert_eq!(lang_of(".gitignore"), "");
    }

    /// « diff : chaque côté coloré à part, puis réentrelacé ligne pour ligne » (sans la coloration)
    #[test]
    fn diff_reentrelace() {
        use DiffKind::*;
        let lines = [(Context, "fn main() {"), (Del, "    let a = 1;"), (Add, "    let b = 2;"), (Add, "    let c = 3;"), (Context, "}")];
        let (before, after) = diff_sides(lines);
        assert_eq!(before, "fn main() {\n    let a = 1;\n}");
        assert_eq!(after, "fn main() {\n    let b = 2;\n    let c = 3;\n}");
        let old: Vec<Vec<String>> = before.split('\n').map(|l| vec![l.to_string()]).collect();
        let now: Vec<Vec<String>> = after.split('\n').map(|l| vec![l.to_string()]).collect();
        let kinds: Vec<DiffKind> = lines.iter().map(|(k, _)| *k).collect();
        let joined: Vec<String> = interleave(&kinds, &old, &now).into_iter().map(|t| t.concat()).collect();
        assert_eq!(joined, lines.iter().map(|(_, t)| t.to_string()).collect::<Vec<_>>());
    }
}
