//! Ce que des sessions supprimées laissent sur le disque (`store/sessions/kept.rs`).

use super::common::*;
use crate::harness::*;
use crate::harness::mock::MockHarness;
use crate::store::*;
use gpui_kit::{Entity, TestAppContext};
use inser_core::i18n::{Language, with_language};
use serde_json::{Value, json};
use std::sync::Arc;

const AGENT_COPY: &str = "/projet.worktrees/bash-1-2";
const SESSION_COPY: &str = "/projet.worktrees/bash-1";

fn mock(cx: &mut TestAppContext) -> MockHarness {
    cx.update(harness_client).mock().cloned().expect("mock")
}

fn answers(mock: &MockHarness, answer: Value) {
    mock.set_override("harness_delete", Some(Arc::new(move |_, _| {
        let answer = answer.clone();
        Box::pin(async move { Ok(answer) })
    })));
}

/// Le store connecté à un harness qui sait (`protocol`) ou non supprimer ce qu'il laisse.
async fn connected(cx: &mut TestAppContext, protocol: bool) -> (Entity<AgentsStore>, MockHarness) {
    let store = fresh(cx);
    let mock = mock(cx);
    mock.set_override("harness_status", Some(Arc::new(move |params, mock| {
        let status = mock.real_call("harness_status", params);
        Box::pin(async move {
            let mut status = status.await?;
            if protocol {
                status["keptCopiesProtocol"] = json!(1);
            }
            Ok(status)
        })
    })));
    let task = act(&store, cx, |s, cx| s.connect(cx));
    settle(&store, cx);
    task.await;
    settle(&store, cx);
    act(&store, cx, |s, _| {
        for id in [A, B] {
            s.tasks.insert(id.into(), view(id));
        }
    });
    (store, mock)
}

async fn delete(store: &Entity<AgentsStore>, cx: &mut TestAppContext, id: &str) {
    let task = act(store, cx, |s, cx| s.delete_session(id, cx));
    settle(store, cx);
    assert_eq!(task.await, None);
    settle(store, cx);
}

/// Critère 5 : le Kernel nomme une copie ; elle est dite, et ne se supprime pas d'ici.
#[gpui_kit::test]
async fn la_copie_gardee_par_le_kernel_est_dite(cx: &mut TestAppContext) {
    let (store, mock) = connected(cx, false).await;
    delete(&store, cx, B).await;
    assert!(read(&store, cx, |s| s.kept_copies.is_empty()), "`null` : rien ne reste, comme avant");
    answers(&mock, json!({"keptCopy": {"path": "/projet.worktrees/kernel-x", "code": "files", "reason": "host", "files": ["notes.txt"]}}));
    delete(&store, cx, A).await;
    let session = read(&store, cx, |s| s.kept_copies[0].clone());
    assert_eq!((session.task_id.as_str(), session.copies.len(), session.copies[0].path.as_str()), (A, 1, "/projet.worktrees/kernel-x"));
    assert!(kept_reason(&session.copies[0]).contains("notes.txt"));
    assert!(read(&store, cx, |s| !s.tasks.contains_key(A)), "la session est bien supprimée");
    // Sans l'annonce, aucun abandon ne part : un hôte plus ancien l'ignorerait.
    mock.clear_calls();
    act(&store, cx, |s, cx| s.discard_kept(A, KeptCopyKind::Session, cx)).detach();
    settle(&store, cx);
    assert!(read(&store, cx, |s| !s.kept_discard_offered(&s.kept_copies[0])));
    assert!(mock.calls_to("harness_delete").is_empty());
    act(&store, cx, |s, cx| s.dismiss_kept_copies(cx));
    assert!(read(&store, cx, |s| s.kept_copies.is_empty()));
}

/// Sous Bash : deux sortes, deux abandons distincts. L'un ne demande jamais l'autre.
#[gpui_kit::test]
async fn les_copies_de_bash_se_suppriment_chacune_a_part(cx: &mut TestAppContext) {
    let (store, mock) = connected(cx, true).await;
    let agent = json!({"kind": "agent", "path": AGENT_COPY, "code": "files", "reason": "r", "files": ["a.rs"]});
    let session = json!({"kind": "session", "path": SESSION_COPY, "code": "commits", "reason": "r"});
    answers(&mock, json!({"keptCopy": agent, "keptCopies": [agent, session]}));
    delete(&store, cx, A).await;
    assert_eq!(mock.calls_to("harness_delete"), [json!({"taskId": A})], "la suppression elle-même n'abandonne rien");

    mock.clear_calls();
    answers(&mock, json!({"keptCopy": session, "keptCopies": [session]}));
    act(&store, cx, |s, cx| s.discard_kept(A, KeptCopyKind::Agent, cx)).detach();
    assert!(read(&store, cx, |s| s.kept_copies[0].discarding == Some(KeptCopyKind::Agent)));
    act(&store, cx, |s, cx| s.dismiss_kept_copies(cx));
    settle(&store, cx);
    assert_eq!(mock.calls_to("harness_delete"), [json!({"taskId": A, "discardCopies": true})]);
    assert_eq!(read(&store, cx, |s| s.kept_copies[0].copies.iter().map(|c| c.path.clone()).collect::<Vec<_>>()), [SESSION_COPY]);

    mock.clear_calls();
    answers(&mock, Value::Null);
    act(&store, cx, |s, cx| s.discard_kept(A, KeptCopyKind::Session, cx)).detach();
    settle(&store, cx);
    assert_eq!(mock.calls_to("harness_delete"), [json!({"taskId": A, "discardWorktree": true})]);
    assert!(read(&store, cx, |s| s.kept_copies.is_empty()));
    assert_eq!(last_toast(cx).unwrap().0, "Session folder deleted");
}

/// Un abandon sans effet, ou sans réponse, laisse la copie listée ; une autre connexion ne
/// supprime rien.
#[gpui_kit::test]
async fn un_abandon_manque_garde_la_copie_listee(cx: &mut TestAppContext) {
    let (store, mock) = connected(cx, true).await;
    let copy = json!({"kind": "agent", "path": AGENT_COPY, "reason": "r"});
    let answer = json!({"keptCopies": [copy]});
    answers(&mock, answer.clone());
    delete(&store, cx, A).await;
    act(&store, cx, |s, cx| s.discard_kept(A, KeptCopyKind::Agent, cx)).detach();
    settle(&store, cx);
    assert!(read(&store, cx, |s| s.kept_copies[0].error.is_some() && s.kept_copies[0].copies.len() == 1));
    mock.set_override("harness_delete", Some(Arc::new(|_, _| Box::pin(async { Err("lien coupé".to_string()) }))));
    act(&store, cx, |s, cx| s.discard_kept(A, KeptCopyKind::Agent, cx)).detach();
    settle(&store, cx);
    let error = read(&store, cx, |s| s.kept_copies[0].error.clone().unwrap());
    assert!(error.contains("lien coupé"), "{error}");
    assert_eq!(read(&store, cx, |s| s.kept_copies[0].discarding), None);

    // Un autre harness ne connaît pas cette session ; le même, reconnecté, si.
    let offered = |s: &AgentsStore| s.kept_discard_offered(&s.kept_copies[0]);
    act(&store, cx, |s, _| s.connected = false);
    assert!(!read(&store, cx, offered));
    act(&store, cx, |s, _| s.connected = true);
    assert!(read(&store, cx, offered));
    let status: HarnessStatus = serde_json::from_value(json!({"available": true, "dataDir": "/autre/profil"})).unwrap();
    act(&store, cx, |s, _| s.learn_steering_profile(Some(&status)));
    assert!(!read(&store, cx, offered));
}

#[test]
fn chaque_raison_a_sa_phrase() {
    let mut seen = std::collections::HashSet::new();
    for code in ["files", "commits", "locked", "operation", "shared", "detached", "repository_gone"] {
        let copy: KeptCopy = serde_json::from_value(json!({"path": "/x", "code": code, "reason": "HOST"})).unwrap();
        let [en, fr] = [Language::English, Language::French].map(|language| with_language(language, || kept_reason(&copy)));
        assert!(en != fr && !en.contains("HOST") && !fr.contains("HOST"), "{code}");
        assert!(seen.insert(en), "{code}");
    }
    let copy: KeptCopy = serde_json::from_value(json!({"path": "/x", "code": "later", "reason": "HOST"})).unwrap();
    assert!(kept_reason(&copy).contains("HOST"));
    let copy: KeptCopy = serde_json::from_value(json!({"path": "/x", "code": "files", "reason": "", "files": ["1", "2", "3", "4", "5", "6", "7"]})).unwrap();
    assert!(kept_reason(&copy).ends_with("5 and 2 more."), "{}", kept_reason(&copy));
}
