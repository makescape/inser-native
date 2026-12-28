//! Les lectures du fil et de ses reçus évoluent séparément. La recherche doit
//! se renouveler même si la confirmation d’une citation n’ajoute aucune entrée.
use std::collections::HashSet;
use inser_core::i18n::{self, Language};

use crate::compose::references::sent::SentQuotes;
use crate::harness::{Entry, Role};
use crate::store::{AgentsStore, DecisionMessages};
use crate::thread::find::{count_matches, user_blocks};
use super::{Excerpt, fold, snippet, words};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ThreadVersion {
    epoch: u64,
    revision: i64,
    length: usize,
    language: Language,
    decisions: Option<DecisionMessages>,
    quotes: Option<SentQuotes>,
}

pub fn decisions_in<'a>(s: &'a AgentsStore, id: &str) -> Option<&'a DecisionMessages> {
    let reading = s.plan(id)?.reading.as_ref()?;
    (!s.is_bash() && !reading.unreadable && !reading.messages.is_empty()).then_some(&reading.messages)
}

impl ThreadVersion {
    pub fn read(s: &AgentsStore, id: &str) -> Self {
        Self {
            epoch: s.epoch, revision: s.transcript_revision(id), length: s.entries_of(id).len(),
            language: i18n::current(), decisions: decisions_in(s, id).cloned(), quotes: s.sent_quotes(id).cloned(),
        }
    }

    /// Ne pas construire les lignes des outils ou des raisonnements pour la
    /// recherche des sessions. Les clés des blocs sont celles de find_blocks.
    fn visit(&self, id: &str, entries: &[Entry], mut visit: impl FnMut(bool, String, &str)) {
        let mut duplicate = HashSet::new();
        if self.decisions.is_some() || self.quotes.is_some() {
            let mut seen = HashSet::new();
            for entry in entries {
                if !seen.insert(entry.seq) {
                    duplicate.insert(entry.seq);
                }
            }
        }
        let mut last_turn = None;
        for entry in entries.iter().filter(|e| matches!(e.role, Role::User | Role::Assistant)) {
            let guide = entry.turn.is_some() && last_turn == entry.turn;
            for (k, block) in entry.content.iter().enumerate() {
                let Some(raw) = block.message_text().filter(|s| !s.trim().is_empty()) else { continue };
                let row = format!("{}:{k}", entry.seq);
                if entry.role == Role::Assistant {
                    visit(false, format!("text:{row}"), raw);
                    continue;
                }
                last_turn = entry.turn;
                let unique = k == 0 && !guide && !duplicate.contains(&entry.seq);
                let label = self.decisions.as_ref().filter(|_| unique).and_then(|d| d.display(id, entry));
                let quoted = self.quotes.as_ref().filter(|_| unique && label.is_none()).and_then(|q| q.entry(entry));
                user_blocks(&row, label.as_deref().unwrap_or(raw), quoted.as_deref(), |key, texts| {
                    for &text in texts.iter().flatten().filter(|t| !t.is_empty()) {
                        visit(true, key.clone(), text);
                    }
                });
            }
        }
    }

    pub fn text(&self, store: &AgentsStore, id: &str) -> String {
        let mut content = String::new();
        self.visit(id, store.entries_of(id), |_, _, text| {
            if !content.is_empty() {
                content.push('\n');
            }
            content.push_str(text);
        });
        content
    }

    pub fn excerpt(&self, query: &str, id: &str, entries: &[Entry]) -> Option<Excerpt> {
        let wanted = words(query);
        if wanted.is_empty() {
            return None;
        }
        let mut best = None;
        let mut whole = false;
        self.visit(id, entries, |user, key, text| {
            let folded = fold(text);
            let all = wanted.iter().all(|w| folded.contains(w));
            if !all && (whole || !wanted.iter().any(|w| folded.contains(w))) {
                return;
            }
            if let Some(found) = snippet(user, key, text, query, &wanted) {
                best = Some(found);
                whole = all;
            }
        });
        best
    }
}

/// Destination du passage. Une recherche manuelle n’a pas de clé imposée.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Passage {
    pub query: String,
    pub key: String,
}

impl Passage {
    pub(super) fn for_text(key: String, raw: &str, query: &str, first: &str) -> Option<Self> {
        // La liste accepte des mots dispersés, la recherche locale une suite
        // exacte. Conserver le premier mot en gras si la suite n’existe pas.
        let query = if count_matches(raw, query) > 0 { query.trim() } else { first };
        (count_matches(raw, query) > 0).then(|| Self { key, query: query.to_owned() })
    }
}
