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

/// DEV-INS-307 : un projet déplacé ou supprimé coupait l'aperçu de tous les autres sous Bash. Son
/// chemin d'origine reste interdit au moteur, et seul ce refus précis est admis.
#[gpui_kit::test]
async fn dev_ins_307_un_projet_deplace_ne_coupe_pas_les_autres(cx: &mut gpui_kit::TestAppContext) {
    use crate::harness::core::{HarnessKind, Launched};
    use crate::review::preview::settings::{Source, install};
    use crate::review::test_env::{fresh_with, mock, options};
    let store = fresh_with(cx, options());
    let mock = mock(cx);
    let _settings = cx.update(|cx| install(cx, Source::Profile, vec![]));
    for (name, value) in [
        ("harness_status", json!({"rpcProtocol":4,"version":"orcharness-bash 0.2.0","available":true,"dataDir":"/bash"})),
        ("harness_methods", json!(["harness_sessions","harness_journal","harness_session_folder"])),
        ("harness_sessions", json!([])),
        ("harness_journal", json!([])),
    ] {
        mock.set_override(name, Some(Arc::new(move |_, _| Box::pin(std::future::ready(Ok(value.clone()))))));
    }
    store.update(cx, |s, cx| s.connect(cx)).await;
    let (client, profile, generation) = store.update(cx, |s, cx| {
        s.harness_launch = Some(Launched { kind: HarnessKind::Bash, version: None, bash: true, notice: None });
        s.session_protocols.verified_session_folder_protocol = Some(1);
        (AgentsStore::client(cx), s.preview.profile.clone().expect("profil Bash"), s.rt.generation)
    });
    let weak = store.downgrade();
    let reader = TaskReader { store: &weak, generation, client: &client, profile: &profile };
    let unverified = "The original Bash session folder could not be verified. Start a new session to browse files.";
    for (refusal, kept, admitted) in [
        (FOLDER_CHANGED, "/projet", true),
        (FOLDER_CHANGED, "/ailleurs", false),
        (unverified, "/projet", false),
        ("coupure", "/projet", false),
    ] {
        mock.set_override("harness_session_folder", Some(Arc::new(move |params, _| {
            Box::pin(std::future::ready(if params["verified"] == true { Err(refusal.to_string()) } else { Ok(json!(kept)) }))
        })));
        let mut paths = Paths::new();
        let mut cx = cx.to_async();
        assert_eq!(reader.creation(&created(), &mut paths, &mut cx).await, admitted, "{refusal} · {kept}");
        assert_eq!(paths, Paths::from([PathBuf::from("/projet")]), "le chemin d'origine reste interdit dans tous les cas");
    }
    let kept = store.read_with(cx, |s, _| s.preview.index.as_ref().is_some_and(|i| i.paths().any(|p| p == Path::new("/projet"))));
    assert!(kept, "et enregistré pour les autres fenêtres");
}
