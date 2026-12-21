//! Recherche floue (fuzzysort côté React) : nucleo-matcher, insensible à la casse et aux
//! accents, termes séparés par des espaces. Positions retenues en caractères.

use nucleo_matcher::pattern::{AtomKind, CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};

use super::merge::Hit;

pub struct Fuzzy {
    matcher: Matcher,
    pattern: Pattern,
    buf: Vec<char>,
}

impl Fuzzy {
    /// `paths` : bonus aux séparateurs de chemin (ouverture rapide).
    pub fn new(query: &str, paths: bool) -> Self {
        let config = if paths { Config::DEFAULT.match_paths() } else { Config::DEFAULT };
        Self {
            matcher: Matcher::new(config),
            pattern: Pattern::new(query, CaseMatching::Ignore, Normalization::Smart, AtomKind::Fuzzy),
            buf: Vec::new(),
        }
    }

    /// Score et positions de `target`, ou `None` s'il ne correspond pas.
    pub fn score(&mut self, target: &str) -> Option<(u32, Vec<u32>)> {
        let mut indices = Vec::new();
        let score = self.pattern.indices(Utf32Str::new(target, &mut self.buf), &mut self.matcher, &mut indices)?;
        indices.sort_unstable();
        indices.dedup();
        Some((score, indices))
    }

    /// Les `limit` meilleurs de `targets`, par score décroissant (ordre d'origine à égalité).
    pub fn top<'a>(&mut self, targets: impl IntoIterator<Item = &'a String>, limit: usize) -> Vec<Hit> {
        let mut hits: Vec<Hit> = targets
            .into_iter()
            .filter_map(|t| self.score(t).map(|(score, indexes)| Hit { target: t.clone(), score, indexes }))
            .collect();
        hits.sort_by_key(|h| std::cmp::Reverse(h.score));
        hits.truncate(limit);
        hits
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn correspondances_floues() {
        let mut f = Fuzzy::new("mnrs", true);
        let (_, idx) = f.score("src/main.rs").expect("correspond");
        assert_eq!(idx, [4, 7, 9, 10]);
        assert!(f.score("lib.ts").is_none());
        let files = ["src/main.rs".to_string(), "main.rs".to_string(), "docs/x.md".to_string()];
        let top = Fuzzy::new("main", true).top(files.iter(), 10);
        assert_eq!(top.len(), 2);
        let mut f = Fuzzy::new("editeur", false);
        assert!(f.score("Éditeur").is_some());
    }
}
