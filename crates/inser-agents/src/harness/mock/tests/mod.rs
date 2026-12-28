//! Tests du harness simulé : `mock.test.ts`, `mockActivity.test.ts`, `mockFiles.test.ts`,
//! `mockGoals.test.ts`, `mockMission.test.ts` et `mockReview.test.ts`, un module chacun.

mod activity;
mod core;
mod files;
mod goals;
mod mission;
mod plan_decision;
mod protocol;
mod review;

use std::sync::Arc;

use parking_lot::Mutex;
use serde_json::{Value, json};

use super::{MockHarness, MockOptions};
use crate::harness::client::{HarnessClient, HarnessEvent, HarnessFuture};
use crate::harness::contract::*;

/// Attend un futur du mock.
pub fn b<T>(f: HarnessFuture<T>) -> Result<T, String> {
    futures::executor::block_on(f)
}

/// L'erreur d'un appel, qui doit échouer.
pub fn err<T: std::fmt::Debug>(f: HarnessFuture<T>) -> String {
    match b(f) {
        Ok(v) => panic!("refus attendu, obtenu {v:?}"),
        Err(e) => e,
    }
}

/// Un mock abonné qui garde ses updates.
pub struct Fixture {
    pub mock: MockHarness,
    pub client: HarnessClient,
    pub updates: Arc<Mutex<Vec<Update>>>,
    pub lost: Arc<Mutex<u32>>,
}

impl Fixture {
    pub fn new(options: MockOptions) -> Self {
        let mock = MockHarness::new(options);
        let client = HarnessClient::new(mock.clone());
        Self { mock, client, updates: Arc::default(), lost: Arc::default() }
    }

    /// S'abonne et garde chaque update ; rend le snapshot.
    pub fn subscribe(&self) -> Snapshot {
        let updates = self.updates.clone();
        let lost = self.lost.clone();
        let sub = b(self.client.subscribe(Arc::new(move |e| match e {
            HarnessEvent::Update(u) => updates.lock().push(u),
            HarnessEvent::TranscriptDirty { .. } | HarnessEvent::ConversationChanged { .. } => panic!("Le simulateur fournit les séquences du noyau."),
            HarnessEvent::Ignored => panic!("Le simulateur fournit seulement des mises à jour connues."),
            HarnessEvent::Lost => *lost.lock() += 1,
        })))
        .expect("abonnement");
        sub.snapshot.clone()
    }

    pub fn settle(&self) {
        self.mock.settle();
    }

    pub fn updates(&self) -> Vec<Update> {
        self.updates.lock().clone()
    }

    pub fn blocks(&self) -> Vec<Block> {
        blocks(&self.updates())
    }

    pub fn states(&self) -> Vec<TaskState> {
        self.updates().iter().filter_map(|u| if let Update::Status { state, .. } = u { Some(*state) } else { None }).collect()
    }

    pub fn cards(&self) -> Vec<Card> {
        self.updates().iter().filter_map(|u| if let Update::Card { card } = u { Some(card.clone()) } else { None }).collect()
    }

    /// Un appel brut, paramètres JSON.
    pub fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        b(self.client.call(method, params))
    }

    /// Démarre une tâche sur `C:/Projets/inser` (consigne de test).
    pub fn start(&self, mode: &str, task_id: &str) -> Result<TaskView, String> {
        self.start_with(json!({ "taskId": task_id, "permissionMode": mode }))
    }

    /// Démarre une tâche : les champs donnés remplacent ceux par défaut.
    pub fn start_with(&self, over: Value) -> Result<TaskView, String> {
        let mut call = json!({
            "attachments": [], "consigne": "Corrige le filtre des sessions fermées.", "taskId": "desk-1795942800000-abc123",
            "repo": "C:/Projets/inser", "engine": "claude", "placement": "worktree", "permissionMode": "auto"
        });
        if let (Some(c), Some(o)) = (call.as_object_mut(), over.as_object()) {
            for (k, v) in o {
                c.insert(k.clone(), v.clone());
            }
        }
        self.call("harness_start", call).and_then(|v| serde_json::from_value(v).map_err(|e| e.to_string()))
    }

    pub fn send(&self, task_id: &str, consigne: &str) -> Result<Value, String> {
        self.call("harness_send", json!({ "taskId": task_id, "consigne": consigne, "attachments": [] }))
    }

    /// Fait avancer l'horloge jusqu'à ce que `until` soit vrai (une minuterie à la fois).
    pub fn step_until(&self, until: impl Fn(&Fixture) -> bool) {
        while !until(self) {
            assert!(self.mock.step(), "plus de minuterie avant la condition");
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.mock.dispose();
    }
}

pub fn fresh(seed: u64) -> Fixture {
    let f = Fixture::new(MockOptions { instant: true, fixtures: false, seed: Some(seed), ..MockOptions::default() });
    f.subscribe();
    f
}

pub fn blocks(updates: &[Update]) -> Vec<Block> {
    updates.iter().flat_map(|u| if let Update::Entries { entries, .. } = u { entries.iter().flat_map(|e| e.content.clone()).collect() } else { vec![] }).collect()
}

pub fn kind(b: &Block) -> &'static str {
    match b {
        Block::Text { .. } => "text",
        Block::Plan { .. } => "plan",
        Block::Reasoning { .. } => "reasoning",
        Block::ToolUse { .. } => "tool_use",
        Block::ToolResult { .. } => "tool_result",
        Block::Notice { .. } => "notice",
        Block::Agent { .. } => "agent",
    }
}

pub fn texts(bs: &[Block]) -> Vec<String> {
    bs.iter().filter_map(|b| if let Block::Text { text } = b { Some(text.clone()) } else { None }).collect()
}

pub fn notices(bs: &[Block]) -> Vec<String> {
    bs.iter().filter_map(|b| if let Block::Notice { kind, text } = b { Some(format!("{kind} {text}")) } else { None }).collect()
}

pub fn result_status(b: &Block) -> Option<(&str, Option<&str>)> {
    if let Block::ToolResult { status, error, .. } = b { Some((status.as_str(), error.as_deref())) } else { None }
}

pub fn flags(pairs: &[(&str, bool)]) -> Option<std::collections::BTreeMap<String, bool>> {
    Some(pairs.iter().map(|(k, v)| (k.to_string(), *v)).collect())
}
