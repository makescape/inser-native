//! Hôte d'essai qualifié (tests seulement) : il rattache chaque carte et chaque diff à une racine,
//! ce que le contrat RPC 4 actuel ne fait pas. Il démontre la logique par racine sans inventer
//! d'annonce RPC : rien de ce double ne part sur le fil. Les écritures se font dans des dossiers
//! temporaires neufs, seulement après une autorisation.

use std::path::PathBuf;

use serde_json::json;

use super::RootKey;
use super::review::Qualified;
use crate::harness::{AnswerCall, AnswerDecision, Card, DiffKind, DiffLine, FileChange, FileStatus, RequestKind};

/// Une demande d'écriture et la racine que l'hôte lui rattache.
#[derive(Debug, Clone)]
pub struct Proposed {
    pub card: Card,
    pub root: RootKey,
}

struct Write {
    card_id: String,
    root: RootKey,
    rel: String,
    content: String,
    before: String,
}

pub struct SyntheticHost {
    roots: Vec<(RootKey, PathBuf)>,
    writes: Vec<Write>,
}

impl SyntheticHost {
    pub fn new(roots: &[(RootKey, PathBuf)]) -> Self {
        Self { roots: roots.to_vec(), writes: vec![] }
    }

    pub fn card(&self, id: &str) -> Card {
        Card {
            root: None,
            id: id.into(),
            task_id: "desk-1-abcdef".into(),
            turn: 1,
            kind: RequestKind::Tool,
            name: "fs.write".into(),
            summary: "src/index.rs".into(),
            input: json!({}),
            groupable: true,
            taint: None,
            secret_request: None,
        }
    }

    fn dir(&self, root: &RootKey) -> &PathBuf {
        &self.roots.iter().find(|(k, _)| k == root).expect("racine de l'hôte d'essai").1
    }

    pub fn propose_write(&mut self, root: &RootKey, rel: &str, content: &str) -> Proposed {
        let card = self.card(&format!("card-{}", self.writes.len() + 1));
        let before = std::fs::read_to_string(self.dir(root).join(rel)).unwrap_or_default();
        self.writes.push(Write { card_id: card.id.clone(), root: root.clone(), rel: rel.into(), content: content.into(), before });
        Proposed { card, root: root.clone() }
    }

    /// Les diffs proposés, chacun rattaché à sa racine.
    pub fn changes(&self) -> Vec<Qualified<FileChange>> {
        self.writes
            .iter()
            .map(|w| {
                let mut lines: Vec<DiffLine> = w.before.lines().enumerate().map(|(i, t)| DiffLine { a: Some(i as i64 + 1), b: None, kind: DiffKind::Del, text: t.into() }).collect();
                lines.extend(w.content.lines().enumerate().map(|(i, t)| DiffLine { a: None, b: Some(i as i64 + 1), kind: DiffKind::Add, text: t.into() }));
                let (add, del) = (w.content.lines().count() as u32, w.before.lines().count() as u32);
                Qualified { root: w.root.clone(), value: FileChange { old_path: None, path: w.rel.clone(), status: FileStatus::M, add, del, binary: false, lines } }
            })
            .collect()
    }

    /// Applique la réponse : seule une autorisation écrit, dans la seule racine de sa carte.
    pub fn answer(&mut self, answer: &AnswerCall) {
        let Some(w) = self.writes.iter().find(|w| w.card_id == answer.card_id) else { return };
        if answer.decision == AnswerDecision::Allow {
            std::fs::write(self.dir(&w.root).join(&w.rel), &w.content).expect("écriture d'essai");
        }
    }
}
