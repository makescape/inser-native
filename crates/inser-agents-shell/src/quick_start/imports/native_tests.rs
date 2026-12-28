//! « Reprendre la conversation » dans la vraie vue du mode Agents, contre le harness simulé :
//! fil synthétique, aucun moteur.

use std::sync::Arc;

use inser_agents::harness::mock::Override;
use inser_agents::harness::native_import::CHECK_METHOD;
use inser_agents::persist::imports::run_import;
use serde_json::{Value, json};

use super::host_tests::{click, label, open, open_from_menu, present, settle};
use super::*;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext};
use inser_agents::compose::drafts::NEW_DRAFT;
use inser_agents::harness::mock::MockHarness;

const ID: &str = "0198c0de-0000-7000-8000-00000000000a";

fn answers(mock: &MockHarness, method: &str, answer: Value) {
    let f: Override = Arc::new(move |_, _| {
        let answer = answer.clone();
        Box::pin(async move { Ok(answer) })
    });
    mock.set_override(method, Some(f));
}

/// La vue ouverte sur un fil Claude importé, face à un hôte qui annonce la reprise.
fn imported(cx: &mut TestAppContext, announced: bool, check: Value) -> (AnyWindowHandle, MockHarness, Entity<AgentsStore>, tempfile::TempDir) {
    let (window, mock, store) = open(cx, 1600.0);
    let folder = tempfile::tempdir().unwrap();
    let project = folder.path().canonicalize().unwrap().to_string_lossy().into_owned();
    let source = folder.path().join("claude.jsonl");
    let row = |role: &str, text: &str| json!({"type": role, "sessionId": ID, "cwd": project, "message": {"role": role, "content": text}});
    std::fs::write(&source, format!("{}\n{}\n", row("user", "Corrige le filtre."), row("assistant", "Filtre corrigé."))).unwrap();
    let plan = ImportPlan {
        profile: store.read_with(cx, |s, _| s.draft_profile()),
        sources: vec![ImportSource { provider: HistoryProvider::Claude, path: source, account: None, destination: None }],
        keep: vec![project],
        ..Default::default()
    };
    let storage = cx.update(|cx| inser_agents::persist::storage(cx));
    assert!(run_import(&storage, &plan, &mut |_| true).entries.iter().all(|e| !e.outcome.failed()));
    answers(&mock, CHECK_METHOD, check);
    if announced {
        store.update(cx, |s, cx| {
            s.session_protocols.native_import_protocol = Some(1);
            s.session_protocols.native_import_providers = serde_json::from_value(json!([{"provider": "claude", "resumable": true}])).unwrap();
            s.harness_methods.get_or_insert_default().insert(CHECK_METHOD.into());
            cx.notify();
        });
    }
    settle(cx, &mock);
    mock.clear_calls();
    open_from_menu(cx, &mock, window, &store);
    click(cx, &mock, window, ("import-thread", 0usize));
    (window, mock, store, folder)
}

fn type_and_send(cx: &mut TestAppContext, mock: &MockHarness, window: AnyWindowHandle, text: &str) {
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.input(text, cx);
        w.press("enter", cx);
    })
    .unwrap();
    settle(cx, mock);
}

fn ready() -> Value {
    json!({"status": "ready", "origin": "/p", "accountBinding": "b".repeat(64), "sourceBytes": 10})
}

#[gpui_kit::test]
fn amont_3_reprendre_ouvre_un_brouillon_et_le_message_poursuit_la_conversation(cx: &mut TestAppContext) {
    let (window, mock, store, _folder) = imported(cx, true, ready());
    assert!(label(cx, window, "import-native").contains("The original stays unchanged"));
    click(cx, &mock, window, "import-continue");
    assert!(!present(cx, window, "quick-start-imports"), "le brouillon remplace le panneau");
    let notice = label(cx, window, "quick-start-continuation");
    assert!(notice.contains("continues the Claude conversation"), "{notice}");
    assert!(mock.calls_to("harness_start").is_empty(), "rien ne part avant l’envoi");

    type_and_send(cx, &mock, window, "Et ensuite ?");
    let starts = mock.calls_to("harness_start");
    assert_eq!(starts.len(), 1);
    assert_eq!((&starts[0]["consigne"], &starts[0]["engine"]), (&json!("Et ensuite ?"), &json!("claude")));
    assert_eq!(starts[0]["nativeImport"]["externalId"], json!(ID));
    assert_eq!(starts[0]["nativeImport"]["accountBinding"], json!("b".repeat(64)));
    assert!(starts[0]["idempotencyKey"].is_string());
    store.read_with(cx, |s, _| {
        assert!(s.tasks.contains_key(starts[0]["taskId"].as_str().unwrap()));
        assert!(s.reserved_draft_slots().is_empty());
    });
}

#[gpui_kit::test]
fn amont_3_un_refus_au_depart_rend_le_texte_et_garde_le_lien(cx: &mut TestAppContext) {
    let (window, mock, _store, _folder) = imported(cx, true, ready());
    click(cx, &mock, window, "import-continue");
    answers(&mock, "harness_start", json!({"nativeImportRefused": {"code": "source_changed", "reason": "r"}}));
    type_and_send(cx, &mock, window, "Et ensuite ?");
    assert_eq!(mock.calls_to("harness_start").len(), 1, "aucun départ ordinaire à la place");
    cx.update(|cx| assert_eq!(DraftsStore::global(cx).read(cx).draft(NEW_DRAFT).text, "Et ensuite ?"));
    assert!(present(cx, window, "quick-start-continuation"));

    // Annuler la reprise garde le texte, pour une nouvelle conversation cette fois.
    click(cx, &mock, window, "quick-start-continuation-cancel");
    assert!(!present(cx, window, "quick-start-continuation"));
    cx.update(|cx| assert_eq!(DraftsStore::global(cx).read(cx).draft(NEW_DRAFT).text, "Et ensuite ?"));
}

#[gpui_kit::test]
fn amont_3_un_motif_de_l_hote_garde_l_archive_sans_bouton(cx: &mut TestAppContext) {
    let (window, mock, _store, _folder) = imported(cx, true, json!({"status": "refused", "code": "other_account", "reason": "r"}));
    assert!(label(cx, window, "import-native").contains("another account"));
    assert!(!present(cx, window, "import-continue"));
    assert!(present(cx, window, "import-copy-draft"), "l’archive reste utilisable");
    answers(&mock, CHECK_METHOD, ready());
    click(cx, &mock, window, "import-check-again");
    assert!(present(cx, window, "import-continue"));
}

#[gpui_kit::test]
fn amont_3_sans_annonce_l_hote_n_est_pas_interroge(cx: &mut TestAppContext) {
    let (window, mock, _store, _folder) = imported(cx, false, ready());
    assert!(label(cx, window, "import-native").contains("has not declared a resume contract"));
    assert!(!present(cx, window, "import-continue") && !present(cx, window, "import-check-again"));
    assert!(mock.calls_to(CHECK_METHOD).is_empty());
}
