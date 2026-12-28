use super::*;
use crate::harness::{HarnessStatus, SessionProtocols};

#[test]
fn managed_release_is_never_inferred_from_an_incomplete_bash_status() {
    let read = |value| SessionProtocols::from_status(&serde_json::from_value(value).unwrap());
    let mut valid = json!({
        "version":"orcharness-bash dev", "available":true, "rpcProtocol":4,
        "managedWorktreeProtocol":1,"worktreeReleaseProtocol":1,"managedResumeProtocol":1
    });
    for key in ["managedWorktreeProtocol", "worktreeReleaseProtocol", "managedResumeProtocol"] {
        for malformed in [json!("1"), json!(1.0), json!(false), json!(2), Value::Null] {
            let mut bad = valid.clone();
            bad[key] = malformed;
            assert_eq!(read(bad).worktree_release_protocol, None, "{key}");
        }
    }
    assert_eq!(read(valid.clone()).worktree_release_protocol, Some(1));
    valid["version"] = json!("orcharness-kernel dev");
    valid["managedWorktreeProtocol"] = Value::Null;
    assert_eq!(read(valid).worktree_release_protocol, Some(1));
}

#[test]
fn managed_protocol_only_comes_from_a_supported_bash() {
    let offered = |version: &str, rpc: u32, protocol: Value| {
        let status: HarnessStatus = serde_json::from_value(json!({
            "version": version, "available":true, "rpcProtocol":rpc, "managedWorktreeProtocol":protocol
        })).unwrap();
        SessionProtocols::from_status(&status).managed_worktree_protocol
    };
    assert_eq!(offered("orcharness-bash dev", 4, json!(1)), Some(1));
    for malformed in [json!("1"), json!([]), json!(true), json!(2), Value::Null] {
        assert_ne!(offered("orcharness-bash dev", 4, malformed), Some(1));
    }
    assert_eq!(offered("orcharness-kernel dev", 4, json!(1)), None);
    assert_eq!(offered("orcharness-bash dev", 3, json!(1)), None);
}

#[test]
fn managed_proposal_never_infers_permission_from_a_plain_folder() {
    for size in [40, 64] {
        let guard = json!({"head":"a".repeat(size), "proof":"c".repeat(64)});
        let proposal = json!({"kind":"folder", "managedWorktree":guard});
        assert_eq!(probe(proposal.clone()).unwrap().head.len(), size);
        for (field, invalid) in [("head", "abc"), ("proof",""), ("head", &"/".repeat(size)), ("proof","a b")] {
            let mut bad = proposal.clone();
            bad["managedWorktree"][field] = json!(invalid);
            assert!(probe(bad).is_err());
        }
        let mut both = proposal;
        both["managedWorktreeBlocked"] = json!("changed");
        assert!(probe(both).is_err());
    }
    assert!(probe(json!({"kind":"folder"})).is_err());
    let private = "privateDiagnostic";
    assert!(!probe(json!({"kind":"folder","managedWorktreeBlocked":private})).unwrap_err().contains(private));
}

#[test]
fn managed_receipt_confirms_the_copy_and_the_same_session() {
    let id = "desk-example";
    let mut ack = json!({"taskId":id, "managedWorktree":true, "conversationHistoryRevision":0});
    assert!(confirmed(&ack, id));
    assert!(!confirmed(&ack, "desk-other"));
    ack["managedWorktree"] = json!("true");
    assert!(!confirmed(&ack, id));
    assert!(!confirmed(&json!({"taskId":id}), id));
}

#[test]
fn managed_diagnostic_checks_the_generation_without_displaying_arbitrary_paths() {
    let expected = ManagedWorktreeCheck { task_id:"desk-example".into(), expected_created:5, expected_created_ms:109 };
    let report = json!({
        "taskId":"desk-example","created":5,"createdMs":109,"files":1,"bytes":42,"status":"verified","paths":[]
    });
    assert_eq!(read_report(report.clone(), &expected).unwrap(), ManagedReport::Verified { files:1, bytes:42 });
    for (field, invalid) in [
        ("taskId", json!("another")), ("created", json!(1)), ("createdMs", json!(0)), ("status", json!("blocked")),
        ("status", json!("other")), ("reason", json!("changed")), ("paths", json!(["../outside"])),
        ("files", json!(2001)), ("bytes", json!(67_108_865u64)), ("files", json!(-1))
    ] {
        let mut bad = report.clone();
        bad[field] = invalid;
        assert!(read_report(bad, &expected).is_err(), "{field}");
    }
    let blocked = json!({
        "taskId":"desk-example","created":5,"createdMs":109,"files":0,"bytes":0,"status":"blocked","reason":"untracked","paths":[]
    });
    assert!(matches!(read_report(blocked, &expected), Ok(ManagedReport::Blocked(_))));
}
