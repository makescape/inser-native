use std::sync::Arc;
use std::time::Duration;

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, Bounds, TestAppContext, WindowBounds, WindowOptions, size};
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::harness::mock::{MockHarness, MockOptions};
use inser_agents::harness::{HarnessClient, set_harness_client};
use inser_agents::persist::{Storage, set_storage};
use serde_json::{Value, json};

use super::*;

const TASK: &str = "desk-1795940000000-aaaaaa";

fn settle(mock: &MockHarness, cx: &mut TestAppContext) {
    for _ in 0..20 {
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(5));
        cx.run_until_parked();
        mock.settle();
        cx.run_until_parked();
    }
}

fn answers(mock: &MockHarness, answer: Value) {
    mock.set_override("harness_delete", Some(Arc::new(move |_, _| {
        let answer = answer.clone();
        Box::pin(async move { Ok(answer) })
    })));
}

/// Une session supprimée dont `answer` nomme les copies, et sa fenêtre. `protocol` : le harness
/// sait les supprimer.
async fn shown(cx: &mut TestAppContext, protocol: bool, answer: Value) -> (AnyWindowHandle, Entity<AgentsStore>, MockHarness) {
    let mock = MockHarness::new(MockOptions::instant());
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
    answers(&mock, answer);
    let store = cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
        inser_agents_ui::init(cx);
        let store = cx.new(|_| {
            let mut s = AgentsStore::empty();
            s.link_retry_ms = 0;
            s.liveness_ms = None;
            s
        });
        AgentsStore::set_global(cx, store.clone());
        store
    });
    let connect = store.update(cx, |s, cx| s.connect(cx));
    settle(&mock, cx);
    connect.await;
    settle(&mock, cx);
    let deleted = store.update(cx, |s, cx| {
        let task = serde_json::from_value(json!({"taskId": TASK, "repo": "/projet", "engine": "claude", "state": "closed"})).unwrap();
        s.tasks.insert(TASK.into(), task);
        s.delete_session(TASK, cx)
    });
    settle(&mock, cx);
    assert_eq!(deleted.await, None);
    mock.clear_calls();
    let window = cx.update(|cx| {
        let bounds = WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(900.0), px(700.0)) });
        gpui_kit::open_window(WindowOptions { window_bounds: Some(bounds), ..Default::default() }, cx, |window, cx| {
            cx.new(|cx| KeptCopiesDialog::new(window, cx))
        })
        .unwrap()
        .0
    });
    settle(&mock, cx);
    (window, store, mock)
}

fn label(window: AnyWindowHandle, id: &'static str, cx: &mut TestAppContext) -> Option<String> {
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.try_find(id).and_then(|found| found.label().map(str::to_owned))
    })
    .unwrap()
}

fn row(window: AnyWindowHandle, index: usize, cx: &mut TestAppContext) -> Option<String> {
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.try_find(("kept-copy", index)).and_then(|found| found.label().map(str::to_owned))
    })
    .unwrap()
}

fn click(window: AnyWindowHandle, id: &'static str, mock: &MockHarness, cx: &mut TestAppContext) {
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click(id, cx);
    })
    .unwrap();
    settle(mock, cx);
}

/// Kernel : où, pourquoi, un bouton pour ouvrir ; aucun abandon proposé.
#[gpui_kit::test]
async fn la_copie_du_kernel_dit_ou_et_pourquoi(cx: &mut TestAppContext) {
    let answer = json!({"keptCopy": {"path": "/projet.worktrees/kernel-x", "code": "files", "reason": "host", "files": ["notes.txt"]}});
    let (window, store, mock) = shown(cx, false, answer).await;
    assert_eq!(label(window, "kept-copies-title", cx).as_deref(), Some("Copies left on the disk"));
    let said = row(window, 0, cx).unwrap();
    assert_eq!(said, "Folder of the session: /projet.worktrees/kernel-x. It holds files that are nowhere else: notes.txt.");
    let open = cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.find(("kept-copy-open", 0usize)).label().map(str::to_owned)
    }).unwrap();
    assert!(open.is_some_and(|open| open.ends_with("/projet.worktrees/kernel-x")));
    assert!(label(window, "kept-discard-session-0", cx).is_none() && label(window, "kept-discard-agents-0", cx).is_none());
    click(window, "kept-copies-close", &mock, cx);
    assert!(store.read_with(cx, |s, _| s.kept_copies.is_empty()));
    assert!(mock.calls_to("harness_delete").is_empty());
}

/// Bash : une question par sorte de copies ; « Garder » ne supprime rien, et l'une ne vaut jamais
/// pour l'autre.
#[gpui_kit::test]
async fn les_deux_sortes_de_bash_se_confirment_a_part(cx: &mut TestAppContext) {
    let agent = json!({"kind": "agent", "path": "/projet.worktrees/bash-1-2", "code": "files", "reason": "r", "files": ["a.rs"]});
    let session = json!({"kind": "session", "path": "/projet.worktrees/bash-1", "code": "commits", "reason": "r"});
    let (window, store, mock) = shown(cx, true, json!({"keptCopy": agent, "keptCopies": [agent, session]})).await;
    assert!(row(window, 0, cx).unwrap().starts_with("Copy of a sub-agent: /projet.worktrees/bash-1-2."));
    assert!(row(window, 1, cx).unwrap().starts_with("Folder of the session: /projet.worktrees/bash-1."));

    click(window, "kept-discard-session-0", &mock, cx);
    assert_eq!(label(window, "kept-copies-title", cx).as_deref(), Some("Delete the folder of this session?"));
    assert!(label(window, "kept-confirm-lost", cx).unwrap().contains("yours included"));
    click(window, "kept-confirm-keep", &mock, cx);
    assert!(mock.calls_to("harness_delete").is_empty());

    click(window, "kept-discard-agents-0", &mock, cx);
    assert_eq!(label(window, "kept-copies-title", cx).as_deref(), Some("Delete the copy of the sub-agent?"));
    answers(&mock, json!({"keptCopy": session, "keptCopies": [session]}));
    click(window, "kept-confirm-delete", &mock, cx);
    assert_eq!(mock.calls_to("harness_delete"), [json!({"taskId": TASK, "discardCopies": true})]);
    assert!(row(window, 0, cx).unwrap().starts_with("Folder of the session"));
    assert_eq!(row(window, 1, cx), None);
    assert_eq!(store.read_with(cx, |s, _| s.kept_copies[0].copies.len()), 1);
}
