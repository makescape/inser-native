//! Les décisions de la mémoire passent par le store : rejeu, version périmée, oubli, coupure.

use std::sync::{Arc, Mutex};

use futures::FutureExt as _;
use gpui_kit::{AppContext as _, Entity, TestAppContext};
use serde_json::{Value, json};

use super::*;
use crate::harness::{EventSink, HarnessTransport, MemoryRecipient, MemoryState, Subscription};
use crate::persist::Storage;

type Calls = Arc<Mutex<Vec<(String, Value)>>>;

/// Répond dans l'ordre à chaque méthode ; la dernière réponse sert ensuite toujours.
struct Fake {
    calls: Calls,
    answers: Mutex<std::collections::HashMap<String, Vec<Result<Value, String>>>>,
}

impl HarnessTransport for Fake {
    fn call(&self, method: &str, params: Value) -> HarnessFuture<Value> {
        self.calls.lock().unwrap().push((method.to_string(), params));
        let mut answers = self.answers.lock().unwrap();
        let answer = match answers.get_mut(method) {
            Some(list) if list.len() > 1 => list.remove(0),
            Some(list) => list[0].clone(),
            None => Err(format!("méthode inconnue : {method}")),
        };
        async move { answer }.boxed()
    }
    fn subscribe(&self, _: EventSink) -> HarnessFuture<Subscription> {
        async { Err("sans abonnement".to_string()) }.boxed()
    }
}

fn note(version: u64, text: &str, state: &str) -> Value {
    json!({"id": "m4f2a1c09", "version": version, "text": text, "state": state, "origin": {"agent": true, "sources": [], "sourcesKnown": false},
        "createdMs": 1, "untilMs": 2})
}

fn view(notes: Vec<Value>) -> Result<Value, String> {
    Ok(json!({"enabled": true, "unreadable": [], "scopes": [
        {"scope": "user", "present": true, "used": 0, "limit": 2048, "notes": []},
        {"scope": "project", "project": "/projets/app", "present": true, "used": 0, "limit": 6144, "notes": notes},
    ]}))
}

fn store(cx: &mut TestAppContext, answers: Vec<(&str, Vec<Result<Value, String>>)>) -> (Entity<AgentsStore>, Calls) {
    let calls: Calls = Arc::default();
    let answers = answers.into_iter().map(|(m, list)| (m.to_string(), list)).collect();
    let client = HarnessClient::new(Fake { calls: calls.clone(), answers: Mutex::new(answers) });
    let store = cx.update(|cx| {
        crate::persist::set_storage(cx, Storage::memory());
        crate::harness::set_harness_client(cx, Some(client));
        let mut s = AgentsStore::empty();
        s.connected = true;
        cx.new(|_| s)
    });
    (store, calls)
}

fn sent(calls: &Calls, method: &str) -> Vec<Value> {
    calls.lock().unwrap().iter().filter(|(m, _)| m == method).map(|(_, p)| p.clone()).collect()
}

#[gpui_kit::test]
fn la_meme_saisie_renvoyee_garde_sa_cle(cx: &mut TestAppContext) {
    let added = json!({"id": "m1", "version": 1, "text": "a", "state": "active", "origin": {"agent": false, "sources": [], "sourcesKnown": true}, "createdMs": 1, "untilMs": 2});
    let (store, calls) = store(cx, vec![
        ("harness_memory", vec![view(vec![])]),
        ("harness_memory_add", vec![Err("harness did not respond".into()), Ok(added)]),
    ]);
    let add = |cx: &mut TestAppContext, text: &str| {
        let task = store.update(cx, |s, cx| s.add_memory_note(MemoryScopeName::Project, Some("/projets/app".into()), text, cx));
        cx.run_until_parked();
        cx.foreground_executor().block_test(task)
    };
    assert!(!add(cx, " Les tests demandent Docker. "));
    assert!(add(cx, "Les tests demandent Docker."), "le même texte repart");
    assert!(add(cx, "Les tests demandent Docker."), "gardée puis saisie de nouveau : une autre note");
    assert!(add(cx, "Autre fait."));
    let sent = sent(&calls, "harness_memory_add");
    let keys: Vec<&str> = sent.iter().map(|p| p["key"].as_str().unwrap()).collect();
    assert_eq!(keys[0], keys[1], "réponse perdue : même clé");
    assert!(keys[1] != keys[2] && keys[2] != keys[3]);
    assert!(keys.iter().all(|k| (8..=200).contains(&k.len())));
    assert_eq!(sent[0]["text"], "Les tests demandent Docker.");
}

#[gpui_kit::test]
fn une_decision_perimee_n_enregistre_rien_et_relit_la_note(cx: &mut TestAppContext) {
    let (store, calls) = store(cx, vec![
        ("harness_memory", vec![view(vec![note(1, "Premier texte.", "proposed")]), view(vec![note(2, "Second texte.", "proposed")])]),
        ("harness_memory_decide", vec![Err("memory_version: this note changed since it was read. Read the notes again.".into())]),
    ]);
    store.update(cx, |s, cx| s.load_memory(false, cx)).detach();
    cx.run_until_parked();
    let task = store.update(cx, |s, cx| s.decide_memory_note("m4f2a1c09", 1, MemoryDecision::Approve, None, cx));
    cx.run_until_parked();
    assert!(!cx.foreground_executor().block_test(task));
    assert_eq!(sent(&calls, "harness_memory_decide")[0], json!({"id": "m4f2a1c09", "version": 1, "decision": "approve", "folder": "/projets/app"}));
    store.read_with(cx, |s, _| {
        let (_, note) = s.memory.note("m4f2a1c09").unwrap();
        assert_eq!((note.version, note.text.as_str(), note.state), (2, "Second texte.", MemoryState::Proposed));
        assert_eq!(s.memory.refused.as_deref(), Some("m4f2a1c09"));
        assert!(s.memory.op.is_none() && s.memory.waiting() == 1);
    });
}

#[gpui_kit::test]
fn l_oubli_garde_les_sessions_nommees_jusqu_a_l_action_suivante(cx: &mut TestAppContext) {
    let done = json!({"forgotten": 1, "sessions": [{"harness": "bash", "taskId": "desk-1"}], "unreadable": 0});
    let (store, _) = store(cx, vec![("harness_memory", vec![view(vec![])]), ("harness_memory_forget", vec![Ok(done)])]);
    let first = store.update(cx, |s, cx| s.forget_memory_note("m4f2a1c09", cx));
    let second = store.update(cx, |s, cx| s.forget_memory_note("m4f2a1c09", cx));
    cx.run_until_parked();
    assert!(cx.foreground_executor().block_test(first) && !cx.foreground_executor().block_test(second), "une action à la fois");
    store.read_with(cx, |s, _| {
        assert_eq!(s.memory.forgotten.as_ref().unwrap().sessions, [MemoryRecipient { harness: "bash".into(), task_id: "desk-1".into() }]);
    });
    store.update(cx, |s, cx| s.dismiss_memory(cx));
    store.read_with(cx, |s, _| assert!(s.memory.forgotten.is_none()));
}

#[gpui_kit::test]
fn un_fil_ne_fait_chercher_une_note_qu_une_fois(cx: &mut TestAppContext) {
    let (store, calls) = store(cx, vec![("harness_memory", vec![view(vec![])])]);
    for _ in 0..3 {
        store.update(cx, |s, cx| s.seek_memory_note("m4f2a1c09", cx));
        cx.run_until_parked();
    }
    assert_eq!(sent(&calls, "harness_memory").len(), 1);
    // Une autre note proposée pendant une lecture en relance une.
    store.update(cx, |s, cx| {
        s.seek_memory_note("m00000001", cx);
        s.seek_memory_note("m00000002", cx);
    });
    cx.run_until_parked();
    assert_eq!(sent(&calls, "harness_memory").len(), 3);
}
