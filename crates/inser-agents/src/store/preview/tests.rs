use super::*;
use serde_json::json;

fn created() -> JournalEvent {
    serde_json::from_value(json!({
        "kind": "task.created", "taskId": "desk-recueil", "seq": 22, "tsMs": 300,
        "payload": {"repo":"/projet", "inPlace":true, "worktree":null, "base":null}
    })).unwrap()
}

#[gpui_kit::test]
async fn dev_ins_187_reconnexion_et_inventaire_de_variante_sur_place(cx: &mut gpui_kit::TestAppContext) {
    use crate::review::test_env::{fresh_with, mock, options};
    use crate::review::preview::settings::{Source, install};
    let store = fresh_with(cx, options());
    let mock = mock(cx);
    let _settings = cx.update(|cx| install(cx, Source::Profile, vec![]));
    let id = "desk-variante";
    let path = "/p.worktrees/kernel-desk-variante/web";
    for (name, value) in [
        ("harness_methods", json!(["harness_sessions","harness_journal","harness_trusted_projects"])),
        ("harness_sessions", json!([{"taskId":id, "archived":true, "repo":path, "createdAtMs":1, "updatedAtMs":2}])),
    ] {
        mock.set_override(name, Some(Arc::new(move |_, _| Box::pin(std::future::ready(Ok(value.clone()))))));
    }
    for complete in [false, true, false] {
        let mut payload = json!({"truncated":"{\"forkedFrom\":{\"recap\":\"extrait"});
        if complete {
            payload["sessionPathsComplete"] = json!(true);
            payload["repo"] = json!(path);
            payload["worktree"] = json!(path);
            payload["inPlace"] = json!(true);
        }
        let event = json!([{"taskId":id, "kind":"task.created", "seq":854, "tsMs":1, "payload":payload}]);
        mock.set_override("harness_journal", Some(Arc::new(move |params, _| {
            let rows = if params["taskId"] == id { event.clone() } else { json!([]) };
            Box::pin(std::future::ready(Ok(rows)))
        })));
        store.update(cx, |s, cx| s.connect(cx)).await;
        store.read_with(cx, |s, _| {
            assert!(s.connected);
            assert_eq!(s.preview.ready(s), complete);
        });
        store.update(cx, |s, cx| s.disconnect(cx));
    }
}

#[test]
fn dev_ins_187_projection_des_dossiers_du_kernel_complete_ou_refusee() {
    use crate::harness::mock::{MockHarness, MockOptions};
    let client = HarnessClient::new(MockHarness::new(MockOptions::instant()));
    let mut event = created();
    let project = "/épices.worktrees/kernel-desk-recueil/interface";
    event.payload = serde_json::from_value(json!({
        "repo":project, "worktree":project, "inPlace":true, "sessionPathsComplete":true,
        "truncated":"{\"forkedFrom\":{\"recap\":\"extrait"
    })).unwrap();
    let mut paths = Paths::new();
    assert!(!creation(&client, &event, &mut paths, true), "Bash conserve son attestation propre");
    assert!(paths.is_empty());
    assert!(creation(&client, &event, &mut paths, false));
    assert_eq!(paths, Paths::from([PathBuf::from(project)]));
    for (field, value) in [
        ("repo", json!("/a/../b")), ("worktree", json!("relatif")), ("repo", json!(null)),
        ("inPlace", json!(false)), ("inPlace", json!("true")), ("worktree", json!("/autre")),
        ("sessionPathsComplete", json!(false)), ("truncated", json!(true)),
    ] {
        let mut bad = event.clone();
        bad.payload.insert(field.into(), value);
        assert!(!creation(&client, &bad, &mut Paths::new(), false), "{field}");
    }
    for field in ["repo", "worktree", "inPlace", "sessionPathsComplete"] {
        let mut missing = event.clone();
        missing.payload.remove(field);
        assert!(!creation(&client, &missing, &mut Paths::new(), false), "{field}");
    }
    event.payload.insert("inPlace".into(), json!(false));
    event.payload.insert("worktree".into(), json!("/copie"));
    let mut paths = Paths::new();
    assert!(creation(&client, &event, &mut paths, false));
    assert_eq!(paths, Paths::from([PathBuf::from(project), PathBuf::from("/copie")]));
}

#[test]
fn dev_ins_190_sur_place_demande_une_preuve_du_dossier_bash() {
    let mut event = created();
    assert_eq!(bash_folder(&event), Some(BashFolder::Project("/projet")));
    event.payload.insert("repo".into(), json!(""));
    assert_eq!(bash_folder(&event), None);
    event.payload.insert("inPlace".into(), json!(false));
    assert_eq!(bash_folder(&event), Some(BashFolder::Scratch));
}

#[test]
fn dev_ins_190_pas_de_repli_vers_le_projet_si_la_creation_est_ambigue() {
    for (field, value) in [
        ("repo", json!("relatif")), ("repo", json!("/a/../b")), ("repo", json!("/a\nb")),
        ("repo", json!(null)), ("inPlace", json!(false)), ("inPlace", json!("true")),
        ("worktree", json!("")), ("worktree", json!("/copie")), ("base", json!("abc")),
        ("truncated", json!(true)),
    ] {
        let mut event = created();
        event.payload.insert(field.into(), value);
        assert_eq!(bash_folder(&event), None, "{field}");
    }
    for field in ["repo", "inPlace", "worktree", "base"] {
        let mut event = created();
        event.payload.remove(field);
        assert_eq!(bash_folder(&event), None);
    }
    let mut event = created();
    event.kind = "task.reopened".into();
    assert_eq!(bash_folder(&event), None);
    let mut event = created();
    event.task_id = "hors-session".into();
    assert_eq!(bash_folder(&event), None);
}
