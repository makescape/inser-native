//! Le numéro affiché ne suffit jamais à choisir une conversation d’origine.
use super::*;
use crate::harness::mock::{MockHarness, MockOptions};
use serde_json::json;
use std::sync::Arc;

const CHILD: &str = "desk-child";
const SOURCE: &str = "desk-source";
const REPO: &str = "/verger";

fn marker() -> Value {
    json!({
        "role":"system", "turn":0, "tsMs":200,
        "content":[{"type":"notice","kind":"conversation.forked","text":"2"}],
        "forkSource":{
            "taskId":CHILD, "created":20, "createdMs":200, "source":SOURCE,
            "sourceCreated":10, "sourceCreatedMs":100, "anchorTurn":2
        }
    })
}

fn transcript(mock: &MockHarness, row: Value) {
    mock.set_override("harness_transcript", Some(Arc::new(move |args, _| {
        assert_eq!(args["taskId"], CHILD);
        let rows = json!([row]);
        Box::pin(async move { Ok(rows) })
    })));
}

#[gpui_kit::test]
async fn dev_ins_189_only_the_first_verified_system_notice_identifies_the_source(_cx: &mut gpui_kit::TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    let client = HarnessClient::new(mock.clone());
    transcript(&mock, marker());
    let (entries, _, raw) = client.bash_transcript_and_starts(CHILD).await.unwrap();
    let pair: BashSource = serde_json::from_value(raw.unwrap()).unwrap();
    let first = &entries[0];
    assert!(pair.matches(CHILD, first));
    assert!(!pair.matches(SOURCE, first));
    assert!(!serde_json::to_string(first).unwrap().contains(SOURCE));

    for (field, bad) in [
        ("source", json!(CHILD)), ("source", json!("desk-cli-other")), ("source", json!("/elsewhere")),
        ("taskId", json!("desk-other")), ("sourceCreated", json!(20)), ("sourceCreatedMs", json!(0)),
        ("createdMs", json!(201)), ("anchorTurn", json!(1)), ("anchorTurn", json!(0)),
    ] {
        let mut raw = marker()["forkSource"].take();
        raw[field] = bad;
        assert!(!serde_json::from_value::<BashSource>(raw).unwrap().matches(CHILD, first), "{field}");
    }
    for bad in [
        Entry { seq: 2, ..first.clone() }, Entry { role: Role::Assistant, ..first.clone() },
        Entry { turn: Some(1), ..first.clone() }, Entry { content: vec![Block::text("2")], ..first.clone() },
    ] {
        assert!(!pair.matches(CHILD, &bad));
    }
    let mut legacy = marker();
    legacy.as_object_mut().unwrap().remove("forkSource");
    transcript(&mock, legacy);
    let (again, _, raw) = client.bash_transcript_and_starts(CHILD).await.unwrap();
    assert!(raw.is_none());
    assert_eq!(again, entries);
}

fn folders(mock: &MockHarness, replaced: &'static str, field: &'static str, value: Value) {
    mock.set_override("harness_session_folder", Some(Arc::new(move |args, _| {
        assert_eq!(args["verified"], true);
        let id = args["taskId"].as_str().unwrap();
        let created = if id == SOURCE { 10 } else { 20 };
        let mut folder = json!({
            "taskId":id, "created":created, "createdMs":created * 10,
            "origin":REPO, "folder":REPO, "identity":"same-folder",
        });
        if replaced == id {
            folder[field] = value.clone();
        }
        Box::pin(async move { Ok(folder) })
    })));
}

#[gpui_kit::test]
async fn dev_ins_189_the_link_rechecks_both_creations_and_the_shared_folder(_cx: &mut gpui_kit::TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    mock.set_override("harness_journal", Some(Arc::new(|args, _| {
        assert_eq!(args["kind"], "task.created");
        let id = args["taskId"].as_str().unwrap();
        let seq = if id == SOURCE { 10 } else { 20 };
        let log = json!([{
            "taskId":id, "seq":seq, "tsMs":seq * 10, "kind":"task.created",
            "payload":{"repo":REPO, "inPlace":true, "base":null, "worktree":null}
        }]);
        Box::pin(async move { Ok(log) })
    })));
    let client = HarnessClient::new(mock.clone());
    let link = BashSourceLink {
        pair: serde_json::from_value(marker()["forkSource"].take()).unwrap(),
        repo: REPO.into(), generation: 1, epoch: 1, profile: "isolated".into(),
    };
    folders(&mock, "", "", Value::Null);
    assert!(link.verified(&client).await);
    for id in [SOURCE, CHILD] {
        for (field, bad) in [
            ("taskId", json!("desk-other")), ("identity", json!("replaced")),
            ("created", json!(123)), ("createdMs", json!(124)), ("origin", json!("/other")),
            ("folder", json!("/other")),
        ] {
            folders(&mock, id, field, bad);
            assert!(!link.verified(&client).await, "{id} {field}");
        }
    }
    folders(&mock, "", "", Value::Null);
    for change in ["created", "createdMs", "sourceCreated", "sourceCreatedMs"] {
        let mut raw = marker()["forkSource"].take();
        raw[change] = json!(17);
        let stale = BashSourceLink { pair: serde_json::from_value(raw).unwrap(), ..link.clone() };
        assert!(!stale.verified(&client).await, "{change}");
    }
    mock.set_override("harness_journal", Some(Arc::new(|_, _| Box::pin(async { Ok(json!([])) }))));
    assert!(!link.verified(&client).await);
}
