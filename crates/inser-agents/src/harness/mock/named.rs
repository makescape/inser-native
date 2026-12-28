//! Double de `turnHistoryProtocol: 1` et `variantForkProtocol: 1` (tests) : le harness simulé
//! annonce les deux, sert un tour nommé, son reçu, son aperçu et la nouvelle session, par
//! remplacement des méthodes ([`NamedTurns::install`]). Les tours vivent dans le transcript simulé.
//!
//! Chaque effet est compté ([`NamedTurns::effects`]) : une clé n'en produit jamais deux.
//! [`NamedReply`] joue la réponse perdue avant ou après l'effet, et l'édition coupée que seul le
//! même appel, sous la même clé, termine.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::Arc;

use futures::FutureExt;
use parking_lot::Mutex;
use serde_json::{Value, json};

use super::MockHarness;
use super::history::Undone;
use super::state::*;
use crate::harness::contract::*;

pub const NAMED_LOST: &str = "le harness simulé n'a pas répondu au retour";

#[derive(Debug, Clone, PartialEq)]
pub enum NamedReply {
    Natural,
    /// L'effet a lieu, la réponse se perd.
    LostAfter,
    /// Rien n'a lieu, la réponse se perd.
    LostBefore,
    /// L'effet commence, l'hôte s'arrête : le reçu dit `pending` jusqu'au même appel.
    Cut,
    /// Refus avec ce corps (`code`, `reason`, `top`, `paths`).
    Refused(Value),
}

#[derive(Default)]
struct Book {
    replies: VecDeque<NamedReply>,
    receipts: HashMap<String, Value>,
    pending: HashMap<String, ()>,
    /// `undo 3`, `redo 3`, `fork desk-…`.
    effects: Vec<String>,
    /// Les fichiers que chaque tour a changés.
    files: BTreeMap<i64, Vec<String>>,
    /// Le tour dont les fichiers ne peuvent pas être remis, et pourquoi.
    unrestorable: Option<(i64, Value)>,
    untracked: Vec<String>,
    no_variant: Option<Value>,
    left_out: Vec<String>,
    /// Les relectures échouent (lien coupé).
    unreadable: bool,
    busy: bool,
    after_effect: Option<Arc<dyn Fn() + Send + Sync>>,
}

#[derive(Clone, Default)]
pub struct NamedTurns(Arc<Mutex<Book>>);

/// Chaque tour et le message qui l'a ouvert : une consigne donnée pendant un tour n'en ouvre pas.
fn turns_of(rec: &TaskRecord) -> Vec<(i64, String)> {
    let mut turns = crate::store::history::message_order(&rec.transcript);
    let mut opened = std::collections::HashSet::new();
    turns.retain(|(turn, _)| opened.insert(*turn));
    turns
}

fn turn_ref(turn: Option<(i64, String)>) -> Value {
    turn.map_or(Value::Null, |(turn, prompt)| json!({"turn": turn, "prompt": prompt}))
}

impl NamedTurns {
    /// Annonce et sert les deux protocoles sur `mock`.
    pub fn install(mock: &MockHarness) -> Self {
        let named = Self::default();
        mock.set_override("harness_status", Some(Arc::new(|params, mock| {
            let status = mock.real_call("harness_status", params);
            async move {
                let mut status = status.await?;
                status["turnHistoryProtocol"] = json!(1);
                status["variantForkProtocol"] = json!(1);
                Ok(status)
            }
            .boxed()
        })));
        mock.set_override("harness_methods", Some(Arc::new(|_, _| {
            let served = super::steering::SERVED.iter().copied();
            let methods: Vec<_> = served.chain(["harness_undo_turn", "harness_redo_turn", "harness_turn_history", "harness_fork_receipt"]).collect();
            async move { Ok(json!(methods)) }.boxed()
        })));
        for (method, undo) in [("harness_undo_turn", true), ("harness_redo_turn", false)] {
            let named = named.clone();
            mock.set_override(method, Some(Arc::new(move |params, mock| {
                let answer = named.edit(mock, &params, undo);
                async move { answer }.boxed()
            })));
        }
        type Serve = fn(&NamedTurns, &MockHarness, &Value) -> R<Value>;
        let served: [(&str, Serve); 3] = [("harness_turn_history", Self::history), ("harness_fork_task", Self::fork), ("harness_fork_receipt", Self::fork_receipt)];
        for (method, serve) in served {
            let named = named.clone();
            mock.set_override(method, Some(Arc::new(move |params, mock| {
                let answer = serve(&named, mock, &params);
                async move { answer }.boxed()
            })));
        }
        named
    }

    /// Les réponses des prochains effets, dans l'ordre ; ensuite, naturelles.
    pub fn next(&self, replies: impl IntoIterator<Item = NamedReply>) {
        self.0.lock().replies.extend(replies);
    }

    /// Une consigne donnée pendant le tour `turn`, comme `harness_steer` la laisse dans le fil.
    pub fn guide(&self, mock: &MockHarness, id: &str, turn: i64, text: &str) {
        mock.inner.with_state(|s| {
            let Some(rec) = s.tasks.get_mut(id) else { return };
            let Some(at) = rec.transcript.iter().rposition(|e| e.turn == Some(turn)) else { return };
            let mut entry = rec.transcript[at].clone();
            entry.role = Role::User;
            entry.content = vec![Block::text(text)];
            entry.message = None;
            // Entre le message et la suite : l'ordre du fil est celui des `seq`.
            entry.seq = s.seq + 1;
            s.seq = entry.seq;
            rec.transcript.push(entry);
        });
    }

    pub fn effects(&self) -> Vec<String> {
        self.0.lock().effects.clone()
    }

    pub fn set_files(&self, turn: i64, files: &[&str]) {
        self.0.lock().files.insert(turn, files.iter().map(|f| f.to_string()).collect());
    }

    /// Les fichiers de `turn` ne se remettent pas : `refused` est le refus de l'hôte.
    pub fn set_unrestorable(&self, turn: i64, refused: Value) {
        self.0.lock().unrestorable = Some((turn, refused));
    }

    pub fn set_untracked(&self, files: &[&str], left_out: &[&str]) {
        let mut book = self.0.lock();
        book.untracked = files.iter().map(|f| f.to_string()).collect();
        book.left_out = left_out.iter().map(|f| f.to_string()).collect();
    }

    pub fn set_no_variant(&self, refused: Option<Value>) {
        self.0.lock().no_variant = refused;
    }

    pub fn set_unreadable(&self, on: bool) {
        self.0.lock().unreadable = on;
    }

    /// Appelé après chaque effet, avant sa réponse.
    pub fn after_effect(&self, f: impl Fn() + Send + Sync + 'static) {
        self.0.lock().after_effect = Some(Arc::new(f));
    }

    pub fn set_busy(&self, on: bool) {
        self.0.lock().busy = on;
    }

    fn reply(&self) -> NamedReply {
        self.0.lock().replies.pop_front().unwrap_or(NamedReply::Natural)
    }

    fn edit(&self, mock: &MockHarness, params: &Value, undo: bool) -> R<Value> {
        let id = params["taskId"].as_str().unwrap_or_default().to_string();
        let key = params["idempotencyKey"].as_str().ok_or("clé absente")?.to_string();
        let restore = match params["files"].as_str() {
            Some("restore") => true,
            Some("keep") => false,
            _ => return Err("`files` absent : l'app doit toujours le dire".into()),
        };
        if let Some(receipt) = self.0.lock().receipts.get(&key) {
            return Ok(done(receipt));
        }
        let finishing = self.0.lock().pending.remove(&key).is_some();
        let reply = if finishing { NamedReply::Natural } else { self.reply() };
        match reply {
            NamedReply::LostBefore => return Err(NAMED_LOST.into()),
            NamedReply::Refused(body) => return Ok(refused(body)),
            NamedReply::Cut => {
                self.0.lock().pending.insert(key, ());
                return Err(NAMED_LOST.into());
            }
            _ => {}
        }
        let expected = params["expectedTurn"].as_i64();
        let book = self.0.clone();
        let outcome = mock.inner.with_state(|s| {
            let top = if undo {
                turns_of(s.task(&id)?).last().map(|(turn, _)| *turn)
            } else {
                s.undone.get(&id).and_then(|undone| undone.last()).map(|undone| undone.turn)
            };
            let Some(turn) = top.filter(|turn| Some(*turn) == expected) else {
                let code = if undo { "top_changed" } else { "redo_expired" };
                return Ok(refused(json!({"code": code, "reason": "host", "top": top})));
            };
            if restore && let Some((_, body)) = book.lock().unrestorable.as_ref().filter(|(at, _)| *at == turn) {
                return Ok(refused(body.clone()));
            }
            let prompt = s.move_turn(&id, turn, undo)?;
            let turns: Vec<i64> = turns_of(s.task(&id)?).iter().map(|(turn, _)| *turn).collect();
            let mut book = book.lock();
            let changed = if restore { book.files.get(&turn).cloned().unwrap_or_default() } else { Vec::new() };
            let action = if undo { "undo" } else { "redo" };
            book.effects.push(format!("{action} {turn}"));
            let receipt = json!({
                "action": action, "turn": turn, "prompt": prompt, "turns": turns,
                "files": if restore { "restored" } else { "kept" }, "changedFiles": changed,
                "treeBefore": "a", "treeAfter": "b", "backup": "c", "conversation": "recap", "seq": 1,
            });
            book.receipts.insert(key.clone(), receipt.clone());
            Ok(done(&receipt))
        });
        let after = self.0.lock().after_effect.clone();
        if let Some(after) = after {
            after();
        }
        if reply == NamedReply::LostAfter { Err(NAMED_LOST.into()) } else { outcome }
    }

    fn history(&self, mock: &MockHarness, params: &Value) -> R<Value> {
        let id = params["taskId"].as_str().unwrap_or_default().to_string();
        let book = self.0.lock();
        if book.unreadable {
            return Err("lien coupé".into());
        }
        let (turns, redo) = mock.inner.with_state(|s| -> R<_> {
            let redo = s.undone.get(&id).and_then(|undone| undone.last()).map(|undone| (undone.turn, undone.prompt.clone()));
            Ok((turns_of(s.task(&id)?), redo))
        })?;
        let undo = turns.last().cloned();
        let mut view = json!({
            "busy": book.busy, "turns": turns.iter().map(|(turn, _)| *turn).collect::<Vec<_>>(),
            "undo": turn_ref(undo.clone()), "redo": turn_ref(redo.clone()), "files": ["keep", "restore"],
        });
        if let Some(key) = params["idempotencyKey"].as_str() {
            view["receipt"] = match book.receipts.get(key) {
                Some(receipt) => done(receipt),
                None if book.pending.contains_key(key) => json!({"status": "pending"}),
                None => json!({"status": "none"}),
            };
        }
        if params["preview"] == true && !book.busy {
            let restore = |turn: Option<i64>, effect: &str| turn.map_or(Value::Null, |turn| {
                let refused = book.unrestorable.as_ref().filter(|(at, _)| *at == turn).map(|(_, body)| body.clone());
                let files: Vec<_> = book.files.get(&turn).into_iter().flatten().map(|path| json!({"path": path, "effect": effect})).collect();
                json!({"files": files, "moreFiles": 0, "refused": refused})
            });
            view["preview"] = json!({
                "undo": restore(undo.map(|(turn, _)| turn), "rewritten"), "redo": restore(redo.map(|(turn, _)| turn), "rewritten"),
                "untracked": book.untracked, "moreUntracked": 0, "noVariant": book.no_variant,
            });
        }
        Ok(view)
    }

    fn fork(&self, mock: &MockHarness, params: &Value) -> R<Value> {
        let Some(key) = params["variantId"].as_str().map(str::to_owned) else {
            return mock.inner.with_state(|s| s.fork_task(params));
        };
        if let Some(receipt) = self.0.lock().receipts.get(&key) {
            return Ok(done(receipt));
        }
        let finishing = self.0.lock().pending.remove(&key).is_some();
        let reply = if finishing { NamedReply::Natural } else { self.reply() };
        match reply {
            NamedReply::LostBefore => return Err(NAMED_LOST.into()),
            NamedReply::Refused(body) => return Ok(refused(body)),
            NamedReply::Cut => {
                self.0.lock().pending.insert(key, ());
                return Err(NAMED_LOST.into());
            }
            _ => {}
        }
        let (source, fork) = (params["taskId"].as_str().unwrap_or_default().to_string(), params["forkId"].as_str().unwrap_or_default().to_string());
        let anchor = params["anchorTurn"].as_i64().ok_or("anchorTurn absent")?;
        let folder = format!("/projet.worktrees/kernel-{fork}");
        mock.inner.with_state(|s| -> R<()> {
            let commit = s.task(&source)?.checkpoints.last().map_or_else(|| "base".into(), |c| c.commit.clone());
            let chosen = turns_of(s.task(&source)?).into_iter().map(|(turn, _)| turn).find(|turn| *turn > anchor);
            s.fork_task(&json!({"taskId": source, "checkpoint": commit, "forkId": fork}))?;
            // Comme l'hôte : aucun message n'est recopié, chaque fil nomme l'autre session.
            let at = if anchor == 0 { "the start of the task".to_string() } else { format!("turn {anchor}") };
            let at = at + &chosen.map(|turn| format!(", before turn {turn}")).unwrap_or_default();
            if let Some(rec) = s.tasks.get_mut(&fork) {
                rec.transcript.clear();
                rec.view.repo = folder.clone();
            }
            s.say(&fork, "task.forked_from", format!("forked from {source} at {at}"));
            s.say(&source, "task.forked", format!("forked to {fork} at {at}"));
            Ok(())
        })?;
        let mut book = self.0.lock();
        book.effects.push(format!("fork {anchor}"));
        let receipt = json!({
            "taskId": fork, "source": source, "anchorTurn": anchor, "prefix": [], "prefixDigest": "", "files": params["files"],
            "treeDigest": "", "checkpoint": "c", "copied": params["untracked"], "leftOut": book.left_out, "repo": "/projet",
            "worktree": true, "folder": folder, "conversation": "recap",
        });
        book.receipts.insert(key, receipt.clone());
        if reply == NamedReply::LostAfter { Err(NAMED_LOST.into()) } else { Ok(done(&receipt)) }
    }

    fn fork_receipt(&self, _: &MockHarness, params: &Value) -> R<Value> {
        let book = self.0.lock();
        if book.unreadable {
            return Err("lien coupé".into());
        }
        let key = params["variantId"].as_str().unwrap_or_default();
        Ok(match book.receipts.get(key) {
            Some(receipt) => done(receipt),
            None if book.pending.contains_key(key) => json!({"status": "pending"}),
            None => json!({"status": "none"}),
        })
    }
}

fn done(receipt: &Value) -> Value {
    let mut answer = receipt.clone();
    answer["status"] = json!("done");
    answer
}

fn refused(mut body: Value) -> Value {
    body["status"] = json!("refused");
    if body.get("top").is_none() {
        body["top"] = Value::Null;
    }
    body
}

impl State {
    /// Une notice de l'hôte dans le fil de `id`.
    fn say(&mut self, id: &str, kind: &str, text: String) -> i64 {
        self.seq += 1;
        let (seq, ts_ms) = (self.seq, self.clock);
        if let Some(rec) = self.tasks.get_mut(id) {
            let content = vec![Block::Notice { kind: kind.into(), text }];
            rec.transcript.push(Entry { v: 1, seq, ts_ms, turn: None, role: Role::System, message: None, content, origin: None });
            rec.transcript.sort_by_key(|e| e.seq);
        }
        seq
    }

    /// Retire ou remet un tour du transcript, et le dit dans le fil comme l'hôte.
    fn move_turn(&mut self, id: &str, turn: i64, undo: bool) -> R<String> {
        let prompt = if undo {
            let prompt = turns_of(self.task(id)?).into_iter().find(|(t, _)| *t == turn).map(|(_, text)| text).unwrap_or_default();
            let rec = self.tasks.get_mut(id).ok_or("tâche inconnue")?;
            let (entries, kept) = std::mem::take(&mut rec.transcript).into_iter().partition(|e| e.turn == Some(turn));
            rec.transcript = kept;
            self.undone.entry(id.into()).or_default().push(Undone { turn, prompt: prompt.clone(), entries });
            prompt
        } else {
            let back = self.undone.get_mut(id).and_then(Vec::pop).ok_or("rien à rétablir")?;
            let rec = self.tasks.get_mut(id).ok_or("tâche inconnue")?;
            rec.transcript.extend(back.entries);
            back.prompt
        };
        let (kind, said) = if undo { ("turn.undone", "taken back") } else { ("turn.redone", "put back") };
        let seq = self.say(id, kind, format!("turn {turn} {said} · files kept"));
        self.emit(Update::TranscriptChanged { task_id: id.into(), seq, turn: turn.max(0) as u32, reverted: undo });
        Ok(prompt)
    }
}
