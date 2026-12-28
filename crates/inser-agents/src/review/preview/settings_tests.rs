//! Profil et dossiers locaux réels, uniquement des fichiers inertes.
use super::*;
use crate::persist::imports::adopted_folders;
use std::os::unix::fs::PermissionsExt;
use inser_ui::workspace::{FileKey, Folder, FolderStatus};

fn inert(dir: &Path) -> PathBuf {
    let path = dir.join("chrome-headless-shell");
    std::fs::write(&path, "inerte").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

#[gpui_kit::test]
async fn us79_moteur_profil_persistant_remplacable_et_effacable(cx: &mut gpui_kit::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let path = inert(dir.path());
    let replacement = inert(other.path());
    let profile = tempfile::tempdir().unwrap();
    let disk = Storage::dir(profile.path());
    disk.set("inser.agents.screen", "intact").unwrap();
    connected(cx, disk.clone()).await;
    cx.update(|cx| {
        let settings = install(cx, Source::Profile, vec![]);
        settings.update(cx, |s, cx| {
            assert_eq!(s.engine.check(), Err(UnavailableReason::NotProvided));
            assert!(s.save(Some(Path::new("relatif")), cx).is_err());
            assert!(s.save(Some(Path::new("")), cx).is_err());
            assert_eq!(disk.get(KEY), None);
            s.save(Some(&path), cx).unwrap();
            assert!(s.engine.check().is_ok());
            disk.set_failing(Some("détail privé"));
            assert!(!s.save(Some(&replacement), cx).unwrap_err().contains("privé"));
            assert!(s.save(None, cx).is_err());
            assert_eq!(s.path(), Some(path.as_path()));
            disk.set_failing(None);
        });
        crate::persist::set_storage(cx, Storage::dir(profile.path()));
        let settings = install(cx, Source::Profile, vec![]);
        settings.update(cx, |s, cx| {
            assert_eq!(s.path(), Some(path.as_path()));
            s.save(Some(&replacement), cx).unwrap();
            assert_eq!(s.path(), Some(replacement.as_path()));
            std::fs::remove_file(replacement).unwrap();
            assert!(s.engine.check().is_err());
            s.save(None, cx).unwrap();
            assert_eq!(s.engine.check(), Err(UnavailableReason::NotProvided));
        });
        assert_eq!(disk.get(KEY), None);
        assert_eq!(disk.get("inser.agents.screen").as_deref(), Some("intact"));
        crate::persist::set_storage(cx, Storage::memory());
        assert_eq!(install(cx, Source::Profile, vec![]).read(cx).path(), None);
    });
}

#[gpui_kit::test]
async fn us79_moteur_option_refusee_et_conflit_de_profil(cx: &mut gpui_kit::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = inert(dir.path());
    let disk = Storage::memory();
    connected(cx, disk.clone()).await;
    cx.update(|cx| {
        let settings = install(cx, Source::Command(Ok("relatif".into())), vec![]);
        settings.update(cx, |s, cx| {
            s.save(Some(&path), cx).unwrap();
            assert!(matches!(s.engine.check(), Err(UnavailableReason::NotTrusted(_))));
        });
        let from_profile = install(cx, Source::Profile, vec![]);
        assert!(from_profile.read(cx).engine.check().is_ok());
        disk.set(KEY, "{cassé").unwrap();
        assert!(from_profile.read(cx).engine.check().is_err());
        assert!(from_profile.update(cx, |s, cx| s.save(None, cx)).is_err());
        assert_eq!(disk.get(KEY).as_deref(), Some("{cassé"));
        let invalid = install(cx, Source::Profile, vec![]);
        assert!(matches!(invalid.read(cx).engine.check(), Err(UnavailableReason::NotTrusted(_))));
        invalid.update(cx, |s, cx| s.save(None, cx)).unwrap();
        assert_eq!(disk.get(KEY), None);
    });
}

#[gpui_kit::test]
async fn us79_moteur_projet_espace_et_copie_apres_demarrage(cx: &mut gpui_kit::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = inert(dir.path());
    let folder = dir.path().to_str().unwrap();
    connected(cx, Storage::memory()).await;
    let (store, workspace, settings) = cx.update(|cx| {
        WorkspaceHandle::init(cx);
        let settings = install(cx, Source::Command(Ok(path)), vec![]);
        (AgentsStore::global(cx), WorkspaceHandle::get(cx), settings)
    });
    let allowed = |cx: &mut gpui_kit::TestAppContext| settings.read_with(cx, |s, _| s.engine.check().is_ok());
    assert!(allowed(cx));
    store.update(cx, |s, cx| s.add_project(folder, cx));
    assert!(!allowed(cx));
    store.update(cx, |s, cx| s.forget_project(Some(folder), cx));
    assert!(allowed(cx));
    workspace.update(cx, |s, cx| s.set_folders(vec![Folder {
        id: 1, root: FileKey::local(folder), name: "test".into(), status: FolderStatus::Mounted, remote: None, error: None,
    }], cx));
    assert!(!allowed(cx));
    workspace.update(cx, |s, cx| s.set_folders(vec![], cx));
    assert!(allowed(cx));
    let event = serde_json::from_value(serde_json::json!({
        "kind":"task.created", "seq":1, "tsMs":1, "taskId":"a", "payload":{"worktree":folder}
    })).unwrap();
    store.update(cx, |s, cx| s.preview.remember(s.preview.task_key(), &[event], cx));
    assert!(!allowed(cx));
}

#[gpui_kit::test]
async fn us79_moteur_lien_de_profil_et_copie_adoptee(cx: &mut gpui_kit::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = inert(dir.path());
    let profile = tempfile::tempdir().unwrap();
    let disk = Storage::dir(profile.path());
    connected(cx, disk.clone()).await;
    cx.update(|cx| {
        let settings = install(cx, Source::Profile, vec![]);
        settings.update(cx, |s, cx| s.save(Some(&path), cx)).unwrap();
        let choice = disk.key_path(KEY).unwrap();
        let foreign = dir.path().join("choice");
        std::fs::rename(&choice, &foreign).unwrap();
        std::os::unix::fs::symlink(&foreign, &choice).unwrap();
        assert!(settings.read(cx).engine.check().is_err());
        assert!(install(cx, Source::Profile, vec![]).read(cx).engine.check().is_err());
        std::fs::remove_file(&choice).unwrap();
        std::fs::rename(foreign, choice).unwrap();
        assert!(settings.read(cx).engine.check().is_ok());
        let id = AgentsStore::global(cx).read(cx).draft_profile();
        let key = crate::persist::imports::index_key(&id);
        disk.set_json(&key, &serde_json::json!({
            "profile":id, "format":1, "adopted":[{"path":dir.path(),"adoptedAt":1}]
        })).unwrap();
        project_refused(cx, &settings.read(cx).engine);
        disk.set(&key, "illisible").unwrap();
        assert!(settings.read(cx).engine.check().unwrap_err().text().contains("import"));
    });
}

#[gpui_kit::test]
async fn us79_moteur_adoption_perte_et_reconnexion(cx: &mut gpui_kit::TestAppContext) {
    use crate::harness::{HarnessClient, mock::{MockHarness, MockOptions}, set_harness_client};
    let mock = MockHarness::new(MockOptions::instant());
    let disk = Storage::memory();
    let dir = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let (store, settings) = cx.update(|cx| {
        crate::persist::set_storage(cx, disk.clone());
        set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
        let settings = install(cx, Source::Command(Ok(inert(dir.path()))), vec![]);
        (AgentsStore::global(cx), settings)
    });
    let connect = |cx: &mut gpui_kit::TestAppContext| store.update(cx, |s, cx| s.connect(cx));
    connect(cx).await;
    let profile = store.read_with(cx, |s, _| {
        assert!(s.connected_profile().is_some());
        s.draft_profile()
    });
    let engine = settings.read_with(cx, |s, _| s.engine_source());
    assert!(engine.check().is_ok());
    let adopt = |profile: &str, path: &Path| {
        use crate::persist::imports::{AdoptOutcome, ImportPlan, run_import};
        let plan = ImportPlan {
            profile: profile.into(), sources: vec![], remaps: vec![], keep: vec![], adopt: vec![path.into()],
        };
        let report = run_import(&disk, &plan, &mut |_| true);
        assert_eq!(report.adopted, vec![(path.into(), AdoptOutcome::Adopted)]);
    };
    adopt(&profile, dir.path());
    assert!(engine.check().is_err());
    store.update(cx, |s, cx| s.lose("arrêt".into(), None, cx));
    assert_ne!(profile, store.read_with(cx, |s, _| s.draft_profile()));
    assert!(engine.check().is_err(), "copie encore interdite hors connexion");
    connect(cx).await;
    assert_eq!(profile, store.read_with(cx, |s, _| s.draft_profile()));
    assert!(engine.check().is_err());
    store.update(cx, |s, cx| s.disconnect(cx));
    assert!(engine.check().is_err());
    let profile_dir = tempfile::tempdir().unwrap();
    let status = serde_json::json!({"available":true, "dataDir":profile_dir.path(), "version":"0.0.0"});
    mock.set_override("harness_status", Some(std::sync::Arc::new(move |_, _| {
        Box::pin(std::future::ready(Ok(status.clone())))
    })));
    connect(cx).await;
    let second = store.read_with(cx, |s, _| {
        assert_eq!(s.connected_profile(), profile_dir.path().to_str());
        s.draft_profile()
    });
    assert_ne!(second, profile);
    assert!(engine.check().is_err(), "la reconnexion ne libère pas la copie précédente");
    let path = inert(other.path());
    settings.update(cx, |s, cx| s.save(Some(&path), cx)).unwrap();
    adopt(&second, other.path());
    assert_eq!(adopted_folders(&disk, &profile).unwrap().len(), 1);
    assert_eq!(adopted_folders(&disk, &second).unwrap().len(), 1);
    assert!(settings.update(cx, |s, cx| s.save(Some(&path), cx)).is_err());
    store.update(cx, |s, cx| s.disconnect(cx));
    let inside = inert(profile_dir.path());
    assert!(settings.update(cx, |s, cx| s.save(Some(&inside), cx)).is_err());
    assert!(settings.update(cx, |s, cx| s.save(Some(&path), cx)).is_err());
    connect(cx).await;
    let key = crate::persist::imports::index_key(&profile);
    let original = disk.get(&key).unwrap();
    disk.set(&key, &disk.get(&crate::persist::imports::index_key(&second)).unwrap()).unwrap();
    assert!(engine.check().unwrap_err().text().contains("import"));
    disk.set(&key, &original).unwrap();
    cx.update(|cx| project_refused(cx, &engine));
    let safe = tempfile::tempdir().unwrap();
    settings.update(cx, |s, cx| s.save(Some(&inert(safe.path())), cx)).unwrap();
    assert!(engine.check().is_err(), "le CLI refusé reste prioritaire");
}

#[gpui_kit::test]
async fn us79_moteur_espace_relatif_au_lancement(cx: &mut gpui_kit::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = inert(dir.path());
    connected(cx, Storage::memory()).await;
    let (workspace, settings) = cx.update(|cx| {
        WorkspaceHandle::init(cx);
        (WorkspaceHandle::get(cx), install(cx, Source::Command(Ok(path)), vec![]))
    });
    let mount = |root: &Path, cx: &mut gpui_kit::TestAppContext| workspace.update(cx, |s, cx| s.set_folders(vec![Folder {
        id: 1, root: FileKey::local(root.to_str().unwrap()), name: "test".into(), status: FolderStatus::Mounted, remote: None, error: None,
    }], cx));
    let engine = settings.read_with(cx, |s, _| s.engine_source());
    mount(Path::new("."), cx);
    engine.check().expect("inser .");
    let cwd = std::env::current_dir().unwrap();
    let mut relative = PathBuf::from_iter(cwd.components().skip(1).map(|_| ".."));
    relative.push(dir.path().strip_prefix("/").unwrap());
    mount(&relative, cx);
    cx.update(|cx| project_refused(cx, &engine));
    mount(&relative.join("introuvable"), cx);
    assert!(engine.check().is_err(), "échec de résolution");
    mount(Path::new("."), cx);
    engine.check().unwrap();
}

#[gpui_kit::test]
async fn us79_moteur_preference_privee_et_refus_existant(cx: &mut gpui_kit::TestAppContext) {
    let profile = tempfile::tempdir().unwrap();
    let disk = Storage::dir(profile.path());
    let dir = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let path = inert(dir.path());
    let second = inert(other.path());
    let choice = disk.key_path(KEY).unwrap();
    connected(cx, disk.clone()).await;
    cx.update(|cx| {
        disk.set_durable("autre", &42).unwrap();
        let ordinary = profile.path().join("ordinaire");
        std::fs::write(&ordinary, "42").unwrap();
        let mode_of = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode_of(&disk.key_path("autre").unwrap()), mode_of(&ordinary));
        let settings = install(cx, Source::Profile, vec![]);
        settings.update(cx, |s, cx| s.save(Some(&path), cx)).unwrap();
        assert_eq!(mode_of(&choice), 0o600);
        let reopened = install(cx, Source::Profile, vec![]);
        assert_eq!(reopened.read(cx).path(), Some(path.as_path()));
        reopened.update(cx, |s, cx| s.save(Some(&second), cx)).unwrap();
        assert_eq!(mode_of(&choice), 0o600);
        let bytes = std::fs::read(&choice).unwrap();
        std::fs::set_permissions(&choice, std::fs::Permissions::from_mode(0o664)).unwrap();
        assert!(reopened.read(cx).engine.check().is_err());
        assert!(reopened.update(cx, |s, cx| s.save(Some(&path), cx)).is_err());
        assert!(reopened.update(cx, |s, cx| s.save(None, cx)).is_err());
        assert_eq!(std::fs::read(&choice).unwrap(), bytes);
        std::fs::set_permissions(&choice, std::fs::Permissions::from_mode(0o600)).unwrap();
        reopened.update(cx, |s, cx| s.save(None, cx)).unwrap();
        assert!(!choice.exists());
        assert_eq!(disk.get("autre").as_deref(), Some("42"));
    });
}

#[gpui_kit::test]
async fn us79_moteur_r02_confiance_par_profil(cx: &mut gpui_kit::TestAppContext) {
    use crate::harness::{HarnessClient, mock::{MockHarness, MockOptions}, set_harness_client};
    use std::sync::Arc;
    let mock = MockHarness::new(MockOptions::instant());
    let dir = tempfile::tempdir().unwrap();
    let path = inert(dir.path());
    let (store, settings) = cx.update(|cx| {
        crate::persist::set_storage(cx, Storage::memory());
        set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
        (AgentsStore::global(cx), install(cx, Source::Profile, vec![]))
    });
    let connect = |cx: &mut gpui_kit::TestAppContext| store.update(cx, |s, cx| s.connect(cx));
    let read = |cx: &mut gpui_kit::TestAppContext| store.update(cx, |s, cx| s.load_trust(true, cx));
    connect(cx).await;
    settings.update(cx, |s, cx| s.save(Some(&path), cx)).unwrap();
    let engine = settings.read_with(cx, |s, _| s.engine_source());
    let list = serde_json::json!([{"project":dir.path(),"state":"trusted","present":true}]);
    mock.set_override("harness_trusted_projects", Some(Arc::new(move |_, _| Box::pin(std::future::ready(Ok(list.clone()))))));
    read(cx).await;
    cx.update(|cx| project_refused(cx, &engine));
    store.update(cx, |s, cx| s.lose("arrêt".into(), None, cx));
    connect(cx).await;
    assert!(store.read_with(cx, |s, _| s.trust.projects.is_none()));
    assert!(engine.check().is_err(), "le registre a été vidé, pas relu");
    mock.set_override("harness_trusted_projects", Some(Arc::new(|_, _| Box::pin(std::future::ready(Err("panne".into()))))));
    read(cx).await;
    assert!(engine.check().is_err());
    let other = tempfile::tempdir().unwrap();
    let status = serde_json::json!({"available":true, "dataDir":other.path(), "version":"0.0.0"});
    mock.set_override("harness_status", Some(Arc::new(move |_, _| Box::pin(std::future::ready(Ok(status.clone()))))));
    mock.set_override("harness_trusted_projects", Some(Arc::new(|_, _| Box::pin(std::future::ready(Ok(serde_json::json!([])))))));
    store.update(cx, |s, cx| s.disconnect(cx));
    connect(cx).await;
    read(cx).await;
    assert!(engine.check().is_err(), "une autre identité ne peut lever le refus");
    mock.set_override("harness_status", None);
    store.update(cx, |s, cx| s.disconnect(cx));
    connect(cx).await;
    engine.check().expect("relecture automatique sur le bon profil");
    read(cx).await;
    engine.check().expect("relecture vide sur le bon profil");
}

#[gpui_kit::test]
async fn us79_moteur_r02_demarrage_degrade(cx: &mut gpui_kit::TestAppContext) {
    use crate::harness::{HarnessClient, mock::{MockHarness, MockOptions}, set_harness_client};
    use std::sync::Arc;
    let mock = MockHarness::new(MockOptions::instant());
    mock.set_override("harness_methods", Some(Arc::new(|_, _| Box::pin(std::future::ready(Ok(serde_json::json!(["harness_engines"])))))));
    mock.set_override("harness_status", Some(Arc::new(|_, _| Box::pin(std::future::ready(Err("statut indisponible".into()))))));
    let dir = tempfile::tempdir().unwrap();
    let path = inert(dir.path());
    let (store, settings) = cx.update(|cx| {
        crate::persist::set_storage(cx, Storage::memory());
        set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
        (AgentsStore::global(cx), install(cx, Source::Command(Ok(path)), vec![]))
    });
    let engine = settings.read_with(cx, |s, _| s.engine_source());
    store.update(cx, |s, cx| s.connect(cx)).await;
    assert!(store.read_with(cx, |s, _| s.harness_announces("harness_engines") && s.connected_profile().is_none()));
    assert!(engine.check().unwrap_err().text().contains("profile"));
    for status in [
        serde_json::json!({"available":true, "version":"0", "dataDir":"  "}),
        serde_json::json!({"available":false, "version":"0", "dataDir":dir.path()}),
    ] {
        mock.set_override("harness_status", Some(Arc::new(move |_, _| Box::pin(std::future::ready(Ok(status.clone()))))));
        store.update(cx, |s, cx| s.disconnect(cx));
        store.update(cx, |s, cx| s.connect(cx)).await;
        assert!(engine.check().unwrap_err().text().contains("profile"));
    }
    mock.set_override("harness_status", None);
    mock.set_override("harness_methods", None);
    store.update(cx, |s, cx| s.disconnect(cx));
    store.update(cx, |s, cx| s.connect(cx)).await;
    engine.check().unwrap();
}

#[gpui_kit::test]
async fn us79_moteur_r02_adoption_autre_profil_au_redemarrage(cx: &mut gpui_kit::TestAppContext) {
    use crate::persist::imports::{ImportPlan, index_key, run_import};
    let dir = tempfile::tempdir().unwrap();
    let path = inert(dir.path());
    let profile = tempfile::tempdir().unwrap();
    let disk = Storage::dir(profile.path());
    connected(cx, disk.clone()).await;
    cx.update(|cx| {
        let settings = install(cx, Source::Profile, vec![]);
        settings.update(cx, |s, cx| s.save(Some(&path), cx)).unwrap();
        let plan = ImportPlan {
            profile: "kernel-autre".into(), sources: vec![], remaps: vec![], keep: vec![], adopt: vec![dir.path().into()],
        };
        assert_eq!(run_import(&disk, &plan, &mut |_| true).adopted.len(), 1);
        let reopened = install(cx, Source::Profile, vec![]);
        let engine = reopened.read(cx).engine_source();
        project_refused(cx, &engine);
        let key = index_key(&plan.profile);
        disk.set(&format!("{key}.codex.archive"), "pas un index").unwrap();
        disk.set(&key, "cassé").unwrap();
        assert!(engine.check().unwrap_err().text().contains("import"));
        let index = disk.key_path(&key).unwrap();
        std::fs::remove_file(&index).unwrap();
        std::os::unix::fs::symlink(dir.path().join("absent"), &index).unwrap();
        assert!(engine.check().unwrap_err().text().contains("import"));
        std::fs::remove_file(&index).unwrap();
        engine.check().unwrap();
        // Sur un volume insensible à la casse, la même clé peut garder une graphie différente.
        std::fs::write(index.with_extension("JSON"), "cassé").unwrap();
        assert!(engine.check().unwrap_err().text().contains("import"));
    });
}

use crate::harness::{HarnessClient, mock::{MockHarness, MockOptions}, set_harness_client};
use serde_json::{Value, json};
use std::sync::Arc;

fn project_refused(cx: &gpui_kit::App, engine: &EngineSource) {
    let store = AgentsStore::try_global(cx).unwrap();
    let s = store.read(cx);
    assert!(s.preview.ready(s), "inventaire incomplet");
    assert_eq!(engine.check(), Err(UnavailableReason::NotTrusted("the engine cannot come from a project or session folder".into())));
    let settings = PreviewSettings::get(cx).unwrap();
    let settings = settings.read(cx);
    let roots = settings.roots.all(&settings.storage, &settings.launch, true).unwrap();
    let safe = tempfile::tempdir().unwrap();
    TrustedExecutable::validate(&inert(safe.path()), &roots).expect("moteur témoin hors projet");
}

fn answer(mock: &MockHarness, method: &str, value: Value) {
    mock.set_override(method, Some(Arc::new(move |_, _| Box::pin(std::future::ready(Ok(value.clone()))))));
}

fn startup(cx: &mut gpui_kit::TestAppContext, mock: &MockHarness, disk: Storage, source: Source)
    -> (Entity<AgentsStore>, Entity<PreviewSettings>)
{
    cx.update(|cx| {
        let store = cx.new(|_| AgentsStore::from_storage(&disk));
        AgentsStore::set_global(cx, store.clone());
        crate::persist::set_storage(cx, disk);
        set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
        (store, install(cx, source, vec![]))
    })
}

#[gpui_kit::test]
async fn us79_moteur_p01_avant_connexion(cx: &mut gpui_kit::TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    let dir = tempfile::tempdir().unwrap();
    let (store, settings) = startup(cx, &mock, Storage::memory(), Source::Command(Ok(inert(dir.path()))));
    let engine = settings.read_with(cx, |s, _| s.engine_source());
    assert!(engine.check().is_err(), "aucune identité avant connexion");
    store.update(cx, |s, cx| s.connect(cx)).await;
    engine.check().expect("le refus provisoire ne fige pas la CLI");
    store.update(cx, |s, cx| s.disconnect(cx));
    assert!(engine.check().is_err());
}

#[gpui_kit::test]
async fn us79_moteur_p01_confiance_sans_page(cx: &mut gpui_kit::TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    let dir = tempfile::tempdir().unwrap();
    let path = inert(dir.path());
    let profile = tempfile::tempdir().unwrap();
    let disk = Storage::dir(profile.path());
    disk.set_private_durable(KEY, &TrustedExecutable::validate(&path, &[]).unwrap().selection()).unwrap();
    answer(&mock, "harness_trusted_projects", json!([{"project":dir.path(),"state":"trusted","present":true}]));
    let (store, settings) = startup(cx, &mock, disk.clone(), Source::Profile);
    store.update(cx, |s, cx| s.connect(cx)).await;
    let engine = settings.read_with(cx, |s, _| s.engine_source());
    cx.update(|cx| project_refused(cx, &engine));
    store.update(cx, |s, cx| s.disconnect(cx));
    let other = tempfile::tempdir().unwrap();
    answer(&mock, "harness_status", json!({"available":true,"dataDir":other.path(),"version":"0.0.0"}));
    answer(&mock, "harness_trusted_projects", json!([]));
    let (store, settings) = startup(cx, &mock, disk, Source::Profile);
    let engine = settings.read_with(cx, |s, _| s.engine_source());
    assert!(engine.check().is_err());
    store.update(cx, |s, cx| s.connect(cx)).await;
    cx.update(|cx| project_refused(cx, &engine));
    store.update(cx, |s, cx| s.disconnect(cx));
    mock.set_override("harness_status", None);
    store.update(cx, |s, cx| s.connect(cx)).await;
    engine.check().expect("seul le profil d’origine lève sa restriction");
}

#[gpui_kit::test]
async fn us79_moteur_p01_archive_ancienne(cx: &mut gpui_kit::TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    let repo = tempfile::tempdir().unwrap();
    let copy = tempfile::tempdir().unwrap();
    let safe = tempfile::tempdir().unwrap();
    let path = inert(repo.path());
    let worktree = inert(copy.path());
    answer(&mock, "harness_methods", json!(["harness_sessions","harness_journal","harness_trusted_projects"]));
    answer(&mock, "harness_sessions", json!([{"taskId":"desk-old","archived":true,"createdAtMs":1,"updatedAtMs":2}]));
    let old = json!([{"kind":"task.created","taskId":"desk-old","seq":1,"tsMs":1,
        "payload":{"repo":repo.path(),"worktree":copy.path()}}]);
    mock.set_override("harness_journal", Some(Arc::new(move |params, _| {
        let rows = if params["taskId"] == "desk-old" {old.clone()} else {json!([])};
        Box::pin(std::future::ready(Ok(rows)))
    })));
    let disk = Storage::memory();
    let (store, settings) = startup(cx, &mock, disk.clone(), Source::Command(Ok(path.clone())));
    store.update(cx, |s, cx| s.connect(cx)).await;
    let engine = settings.read_with(cx, |s, _| s.engine_source());
    cx.update(|cx| project_refused(cx, &engine));
    assert!(settings.update(cx, |s, cx| s.save(Some(&worktree), cx)).is_err());
    settings.update(cx, |s, cx| s.save(Some(&inert(safe.path())), cx)).unwrap();
    store.update(cx, |s, cx| s.disconnect(cx));
    let other = tempfile::tempdir().unwrap();
    answer(&mock, "harness_status", json!({"available":true,"dataDir":other.path(),"version":"0.0.0"}));
    answer(&mock, "harness_sessions", json!([]));
    store.update(cx, |s, cx| s.connect(cx)).await;
    cx.update(|cx| project_refused(cx, &engine));
    assert!(settings.update(cx, |s, cx| s.save(Some(&worktree), cx)).is_err());
    store.update(cx, |s, cx| s.disconnect(cx));
    let (store, settings) = startup(cx, &mock, disk, Source::Command(Ok(worktree)));
    store.update(cx, |s, cx| s.connect(cx)).await;
    let engine = settings.read_with(cx, |s, _| s.engine_source());
    cx.update(|cx| project_refused(cx, &engine));
    mock.set_override("harness_status", None);
    store.update(cx, |s, cx| s.disconnect(cx));
    store.update(cx, |s, cx| s.connect(cx)).await;
    engine.check().expect("liste complète du profil d’origine");
}


async fn connected(cx: &mut gpui_kit::TestAppContext, disk: Storage) {
    let (store, _) = startup(cx, &MockHarness::new(MockOptions::instant()), disk, Source::Profile);
    store.update(cx, |s, cx| s.connect(cx)).await;
}

#[gpui_kit::test]
async fn us79_moteur_p01_pages_et_reprise(cx: &mut gpui_kit::TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    let dir = tempfile::tempdir().unwrap();
    let safe = tempfile::tempdir().unwrap();
    let (store, settings) = startup(cx, &mock, Storage::memory(), Source::Command(Ok(inert(dir.path()))));
    let engine = settings.read_with(cx, |s, _| s.engine_source());
    let reconnect = |cx: &mut gpui_kit::TestAppContext| store.update(cx, |s, cx| {
        s.disconnect(cx);
        s.connect(cx)
    });
    let event = |seq: usize, repo: &Path| json!({"seq":seq,"tsMs":1,"taskId":format!("desk-cli-{seq}"),
        "kind":"task.created","payload":{"repo":repo,"worktree":repo}});
    let recent = Value::Array((2..=501).rev().map(|seq| event(seq, safe.path())).collect());
    let old = json!([event(1, dir.path())]);
    mock.set_override("harness_journal", Some(Arc::new(move |params, _| {
        let page = match params["beforeSeq"].as_i64() {
            None => recent.clone(),
            Some(2) => old.clone(),
            Some(1) => json!([]),
            _ => panic!("curseur inattendu"),
        };
        Box::pin(std::future::ready(Ok(page)))
    })));
    reconnect(cx).await;
    assert_eq!(mock.calls_to("harness_journal").len(), 3);
    cx.update(|cx| project_refused(cx, &engine));
    answer(&mock, "harness_journal", json!([event(1, safe.path())]));
    reconnect(cx).await;
    assert!(engine.check().unwrap_err().text().contains("profile"), "curseur bloqué");
    assert!(settings.update(cx, |s, cx| s.save(Some(&dir.path().join("chrome-headless-shell")), cx)).is_err());
    answer(&mock, "harness_methods", json!(["harness_sessions","harness_journal","harness_trusted_projects"]));
    answer(&mock, "harness_sessions", json!([{"taskId":"desk-old","archived":true,"repo":safe.path(),"createdAtMs":1,"updatedAtMs":2}]));
    for rows in [
        json!([]),
        json!([event(1, safe.path())]),
        json!([{"kind":"task.created","taskId":"desk-old","seq":1,"tsMs":1,"payload":{"truncated":"incomplet"}}]),
        json!([{"kind":"task.created","taskId":"desk-old","seq":1,"tsMs":1,"payload":{"repo":safe.path()}}]),
    ] {
        mock.set_override("harness_journal", Some(Arc::new(move |params, _| {
            let page = if params["taskId"].is_null() {json!([])} else {rows.clone()};
            Box::pin(std::future::ready(Ok(page)))
        })));
        reconnect(cx).await;
        assert!(store.read_with(cx, |s, _| s.connected));
        assert!(engine.check().unwrap_err().text().contains("profile"));
    }
    for method in ["harness_sessions", "harness_journal", "harness_trusted_projects"] {
        answer(&mock, "harness_sessions", json!([]));
        answer(&mock, "harness_journal", json!([]));
        mock.set_override(method, Some(Arc::new(|_, _| Box::pin(std::future::ready(Err("panne".into()))))));
        reconnect(cx).await;
        assert!(store.read_with(cx, |s, _| s.connected));
        assert!(engine.check().unwrap_err().text().contains("profile"));
    }
    answer(&mock, "harness_trusted_projects", json!([]));
    store.update(cx, |s, cx| s.load_trust(true, cx)).await;
    engine.check().expect("la confiance a pu être relue");
}

#[gpui_kit::test]
async fn us79_moteur_p01_identite_finale_et_reponse_tardive(cx: &mut gpui_kit::TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    let dir = tempfile::tempdir().unwrap();
    let (store, settings) = startup(cx, &mock, Storage::memory(), Source::Command(Ok(inert(dir.path()))));
    let engine = settings.read_with(cx, |s, _| s.engine_source());
    let list = json!([{"project":dir.path(),"state":"trusted","present":true}]);
    answer(&mock, "harness_trusted_projects", list.clone());
    store.update(cx, |s, cx| s.connect(cx)).await;
    let other = tempfile::tempdir().unwrap();
    let status = json!({"available":true,"dataDir":other.path(),"version":"0.0.0"});
    mock.set_override("harness_trusted_projects", Some(Arc::new(move |_, mock| {
        answer(mock, "harness_status", status.clone());
        Box::pin(std::future::ready(Ok(json!([]))))
    })));
    store.update(cx, |s, cx| s.load_trust(true, cx)).await;
    assert!(engine.check().unwrap_err().text().contains("profile"));
    answer(&mock, "harness_trusted_projects", json!([]));
    store.update(cx, |s, cx| s.disconnect(cx));
    store.update(cx, |s, cx| s.connect(cx)).await;
    cx.update(|cx| project_refused(cx, &engine));
    store.update(cx, |s, cx| s.disconnect(cx));
    mock.set_override("harness_status", None);
    let (send, receive) = futures::channel::oneshot::channel();
    let waiting = parking_lot::Mutex::new(Some(receive));
    mock.set_override("harness_trusted_projects", Some(Arc::new(move |_, _| {
        let pending = waiting.lock().take().unwrap();
        Box::pin(async move { pending.await.unwrap() })
    })));
    let connection = store.update(cx, |s, cx| s.connect(cx));
    cx.run_until_parked();
    assert!(store.read_with(cx, |s, _| s.connected));
    assert!(engine.check().is_err());
    answer(&mock, "harness_trusted_projects", list);
    store.update(cx, |s, cx| s.load_trust(true, cx)).await;
    send.send(Ok(json!([]))).unwrap();
    connection.await;
    cx.update(|cx| project_refused(cx, &engine));
    answer(&mock, "harness_trusted_projects", json!([]));
    store.update(cx, |s, cx| s.load_trust(true, cx)).await;
    engine.check().unwrap();
}

#[gpui_kit::test]
async fn us79_moteur_p01_bash_et_kernel_distincts(cx: &mut gpui_kit::TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    let dir = tempfile::tempdir().unwrap();
    let bash = tempfile::tempdir().unwrap();
    let kernel = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let (store, settings) = startup(cx, &mock, Storage::memory(), Source::Command(Ok(inert(dir.path()))));
    let engine = settings.read_with(cx, |s, _| s.engine_source());
    let host = |name, path: &Path| json!({"rpcProtocol":4,"version":name,"available":true,"dataDir":path});
    let source = host("orcharness-kernel 0.6.1", kernel.path());
    answer(&mock, "harness_status", source.clone());
    answer(&mock, "harness_trusted_projects", json!([{"project":dir.path(),"state":"trusted","present":true}]));
    store.update(cx, |s, cx| s.connect(cx)).await;
    cx.update(|cx| project_refused(cx, &engine));
    store.update(cx, |s, cx| s.disconnect(cx));
    answer(&mock, "harness_status", host("orcharness-bash 0.2.0", bash.path()));
    answer(&mock, "harness_trusted_projects", json!([]));
    let method = crate::harness::inser_methods::TRUST_STATUS;
    answer(&mock, method, host("orcharness-kernel 0.6.8", other.path()));
    store.update(cx, |s, cx| s.connect(cx)).await;
    // Le transport simulé est un relais Bash seul. Ajouter uniquement la capacité
    // du Kernel voisin, dont inser-core teste séparément le routage.
    store.update(cx, |s, cx| {
        assert!(s.is_bash());
        s.harness_methods.as_mut().unwrap().insert("harness_trusted_projects".into());
        s.load_trust(true, cx)
    }).await;
    cx.update(|cx| project_refused(cx, &engine));
    answer(&mock, method, Value::Null);
    store.update(cx, |s, cx| s.load_trust(true, cx)).await;
    assert!(engine.check().unwrap_err().text().contains("profile"));
    answer(&mock, method, source);
    store.update(cx, |s, cx| s.load_trust(true, cx)).await;
    engine.check().expect("même Kernel sous Bash");
}

#[gpui_kit::test]
async fn us79_moteur_p01_index_prive_et_reparation(cx: &mut gpui_kit::TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    let dir = tempfile::tempdir().unwrap();
    let profile = tempfile::tempdir().unwrap();
    let disk = Storage::dir(profile.path());
    let key = "inser.agents.previewRoots";
    let index = disk.key_path(key).unwrap();
    let (store, settings) = startup(cx, &mock, disk.clone(), Source::Command(Ok(inert(dir.path()))));
    let engine = settings.read_with(cx, |s, _| s.engine_source());
    let reconnect = |cx: &mut gpui_kit::TestAppContext| store.update(cx, |s, cx| {
        s.disconnect(cx);
        s.connect(cx)
    });
    reconnect(cx).await;
    engine.check().unwrap();
    assert_eq!(std::fs::metadata(&index).unwrap().permissions().mode() & 0o777, 0o600);
    let original = std::fs::read(&index).unwrap();
    for invalid in ["{", r#"{"format":0,"sources":{}}"#, r#"{"format":1,"sources":{}}"#] {
        std::fs::write(&index, invalid).unwrap();
        assert!(engine.check().is_err());
        reconnect(cx).await;
        assert!(engine.check().is_err());
        assert_eq!(std::fs::read_to_string(&index).unwrap(), invalid);
    }
    std::fs::write(&index, original).unwrap();
    let guard = disk.guard(key).unwrap();
    reconnect(cx).await;
    assert!(engine.check().is_err());
    drop(guard);
    reconnect(cx).await;
    engine.check().unwrap();
    std::fs::remove_file(index).unwrap();
    assert!(engine.check().is_err());
}

#[gpui_kit::test]
async fn us79_moteur_p01_nouvelle_tache_et_copie(cx: &mut gpui_kit::TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    let dir = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let (store, settings) = startup(cx, &mock, Storage::memory(), Source::Command(Ok(inert(dir.path()))));
    let engine = settings.read_with(cx, |s, _| s.engine_source());
    store.update(cx, |s, cx| s.connect(cx)).await;
    engine.check().unwrap();
    let payload = json!({"repo":repo.path(),"worktree":dir.path()});
    mock.set_override("harness_journal", Some(Arc::new(move |params, mock| {
        if params["kind"] == "task.created" {
            let page = json!([{"kind":"task.created","taskId":params["taskId"],"seq":1,"tsMs":1,"payload":payload}]);
            return Box::pin(std::future::ready(Ok(page)));
        }
        mock.real_call("harness_journal", params)
    })));
    let started = store.update(cx, |s, cx| s.start_task(crate::store::NewTask {
        repo: Some(repo.path().display().to_string()), placement: Some(crate::harness::Placement::Worktree),
        engine: "codex".into(), consigne: "Essai".into(), ..Default::default()
    }, cx));
    assert!(engine.check().is_err(), "création non confirmée");
    assert!(started.await.is_some());
    cx.run_until_parked();
    cx.update(|cx| project_refused(cx, &engine));
    store.update(cx, |s, cx| s.disconnect(cx));
    mock.set_override("harness_journal", None);
    let next = tempfile::tempdir().unwrap();
    answer(&mock, "harness_status", json!({"available":true,"version":"0","dataDir":next.path()}));
    // Le mock conserve les mêmes tâches en mémoire, y compris au changement de statut.
    store.update(cx, |s, cx| s.connect(cx)).await;
    cx.update(|cx| project_refused(cx, &engine));
}

#[gpui_kit::test]
async fn us79_moteur_p01_identite_entre_journal_et_sessions(cx: &mut gpui_kit::TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    let dir = tempfile::tempdir().unwrap();
    let (store, settings) = startup(cx, &mock, Storage::memory(), Source::Command(Ok(inert(dir.path()))));
    let engine = settings.read_with(cx, |s, _| s.engine_source());
    answer(&mock, "harness_methods", json!(["harness_journal","harness_sessions","harness_trusted_projects"]));
    mock.set_override("harness_journal", Some(Arc::new(|_, mock| {
        answer(mock, "harness_status", json!({"available":true,"version":"0","dataDir":"/autre"}));
        Box::pin(std::future::ready(Ok(json!([]))))
    })));
    mock.set_override("harness_sessions", Some(Arc::new(|_, mock| {
        mock.set_override("harness_status", None);
        Box::pin(std::future::ready(Ok(json!([]))))
    })));
    store.update(cx, |s, cx| s.connect(cx)).await;
    assert!(engine.check().is_err(), "le retour au profil initial ne valide pas le journal intermédiaire");
    mock.set_override("harness_journal", None);
    store.update(cx, |s, cx| s.disconnect(cx));
    store.update(cx, |s, cx| s.connect(cx)).await;
    engine.check().unwrap();
}

/// Même chemin de découverte des méthodes que le paquet local, sans paquet ni daemon.
struct Local(MockHarness);
impl crate::harness::HarnessTransport for Local {
    fn call(&self, method: &str, params: Value) -> crate::harness::HarnessFuture<Value> {
        self.0.call(method, params)
    }
    fn subscribe(&self, sink: crate::harness::EventSink) -> crate::harness::HarnessFuture<crate::harness::Subscription> {
        self.0.subscribe(sink)
    }
    fn is_real(&self) -> bool { true }
}

fn local_client(cx: &mut gpui_kit::TestAppContext, mock: &MockHarness) {
    cx.executor().allow_parking();
    // Le raccord du paquet consulte Core après le snapshot. Interdire tout démarrage.
    let core = inser_core::Core::new(inser_core::Paths { data_dir: None, local_data_dir: None }).unwrap();
    core.harness.shutdown();
    cx.update(|cx| {
        cx.set_global(inser_ui::core::CoreHandle(Arc::new(core)));
        set_harness_client(cx, Some(HarnessClient::new(Local(mock.clone()))));
    });
}

#[gpui_kit::test]
async fn us79_moteur_p02_creation_differee(cx: &mut gpui_kit::TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    let dir = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let (store, settings) = startup(cx, &mock, Storage::memory(), Source::Command(Ok(inert(dir.path()))));
    store.update(cx, |s, cx| s.connect(cx)).await;
    let engine = settings.read_with(cx, |s, _| s.engine_source());
    engine.check().unwrap();
    mock.clear_calls();
    let payload = json!({"repo":repo.path(),"worktree":dir.path()});
    mock.set_override("harness_journal", Some(Arc::new(move |params, mock| {
        if params["kind"] != "task.created" {
            return mock.real_call("harness_journal", params);
        }
        let count = mock.calls_to("harness_journal").iter().filter(|p| p["kind"] == "task.created").count();
        let page = if count < 3 { json!([]) } else {
            json!([{"kind":"task.created","taskId":params["taskId"],"seq":1,"tsMs":1,"payload":payload}])
        };
        Box::pin(std::future::ready(Ok(page)))
    })));
    assert!(store.update(cx, |s, cx| s.start_task(crate::store::NewTask {
        repo: Some(repo.path().display().to_string()), placement: Some(crate::harness::Placement::Worktree),
        engine: "codex".into(), consigne: "Essai".into(), ..Default::default()
    }, cx)).await.is_some());
    cx.run_until_parked();
    assert!(engine.check().unwrap_err().text().contains("profile"));
    for ms in [250, 500, 5000] {
        cx.executor().advance_clock(std::time::Duration::from_millis(ms));
        cx.run_until_parked();
    }
    assert_eq!(mock.calls_to("harness_journal").iter().filter(|p| p["kind"] == "task.created").count(), 3);
    cx.update(|cx| project_refused(cx, &engine));
}

#[gpui_kit::test]
async fn us79_moteur_p02_ancien_profil_sans_methodes(cx: &mut gpui_kit::TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    let dir = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let profile = tempfile::tempdir().unwrap();
    let disk = Storage::dir(profile.path());
    let (store, settings) = startup(cx, &mock, disk.clone(), Source::Command(Ok(inert(dir.path()))));
    local_client(cx, &mock);
    answer(&mock, "harness_status", json!({"available":true,"version":"1","dataDir":profile.path()}));
    mock.set_override("harness_methods", Some(Arc::new(|_, _| Box::pin(std::future::ready(Err("panne".into()))))));
    answer(&mock, "harness_journal", json!([{"kind":"task.created","taskId":"desk-old","seq":1,"tsMs":1,
        "payload":{"repo":repo.path(),"worktree":dir.path()}}]));
    store.update(cx, |s, cx| s.connect(cx)).await;
    assert!(store.read_with(cx, |s, _| s.connected));
    assert!(settings.read_with(cx, |s, _| s.engine_source()).check().is_err());
    store.update(cx, |s, cx| s.disconnect(cx));
    let other = MockHarness::new(MockOptions::instant());
    let (store, settings) = startup(cx, &other, disk, Source::Command(Ok(dir.path().join("chrome-headless-shell"))));
    store.update(cx, |s, cx| s.connect(cx)).await;
    cx.update(|cx| project_refused(cx, &settings.read(cx).engine));
    assert!(settings.update(cx, |s, cx| s.save(Some(&inert(repo.path())), cx)).is_err());
}

#[gpui_kit::test]
async fn us79_moteur_p02_confiance_puis_panne(cx: &mut gpui_kit::TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    let dir = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let (store, settings) = startup(cx, &mock, Storage::memory(), Source::Command(Ok(inert(dir.path()))));
    let engine = settings.read_with(cx, |s, _| s.engine_source());
    store.update(cx, |s, cx| s.connect(cx)).await;
    engine.check().unwrap();
    let list = json!([{"project":dir.path(),"state":"trusted","present":true}]);
    mock.set_override("harness_trusted_projects", Some(Arc::new(move |_, mock| {
        mock.set_override("harness_status", Some(Arc::new(|_, _| Box::pin(std::future::ready(Err("panne".into()))))));
        Box::pin(std::future::ready(Ok(list.clone())))
    })));
    store.update(cx, |s, cx| s.load_trust(true, cx)).await;
    assert!(engine.check().unwrap_err().text().contains("profile"));
    store.update(cx, |s, cx| s.disconnect(cx));
    answer(&mock, "harness_trusted_projects", json!([]));
    answer(&mock, "harness_status", json!({"available":true,"version":"1","dataDir":other.path()}));
    store.update(cx, |s, cx| s.connect(cx)).await;
    cx.update(|cx| project_refused(cx, &engine));
    store.update(cx, |s, cx| s.disconnect(cx));
    mock.set_override("harness_status", None);
    store.update(cx, |s, cx| s.connect(cx)).await;
    engine.check().unwrap();
}

#[gpui_kit::test]
async fn us79_moteur_p02_bash_auxiliaire(cx: &mut gpui_kit::TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    let dir = tempfile::tempdir().unwrap();
    let bash = tempfile::tempdir().unwrap();
    let kernel = tempfile::tempdir().unwrap();
    let (store, settings) = startup(cx, &mock, Storage::memory(), Source::Command(Ok(inert(dir.path()))));
    let engine = settings.read_with(cx, |s, _| s.engine_source());
    answer(&mock, "harness_status", json!({"rpcProtocol":4,"version":"orcharness-bash 0.2.0","available":true,"dataDir":bash.path()}));
    store.update(cx, |s, cx| s.connect(cx)).await;
    engine.check().expect("relais Bash autonome");
    store.update(cx, |s, cx| s.disconnect(cx));
    local_client(cx, &mock);
    answer(&mock, "harness_methods", json!([]));
    store.update(cx, |s, cx| s.connect(cx)).await;
    assert!(store.read_with(cx, |s, _| s.connected && s.is_bash()));
    assert!(engine.check().is_err(), "le Kernel des réglages manque");
    assert!(mock.calls_to("harness_trusted_projects").is_empty());
    store.update(cx, |s, cx| s.disconnect(cx));
    answer(&mock, "harness_methods", json!(["harness_trusted_projects"]));
    answer(&mock, crate::harness::inser_methods::TRUST_STATUS,
        json!({"rpcProtocol":4,"version":"orcharness-kernel 0.6.1","available":true,"dataDir":kernel.path()}));
    answer(&mock, "harness_trusted_projects", json!([{"project":dir.path(),"state":"trusted","present":true}]));
    store.update(cx, |s, cx| s.connect(cx)).await;
    cx.update(|cx| project_refused(cx, &engine));
    answer(&mock, "harness_trusted_projects", json!([]));
    store.update(cx, |s, cx| s.load_trust(true, cx)).await;
    engine.check().unwrap();
}

#[gpui_kit::test]
async fn us79_moteur_p02_liste_identique(cx: &mut gpui_kit::TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    let dir = tempfile::tempdir().unwrap();
    let disk = Storage::dir(dir.path());
    let (a, _) = startup(cx, &mock, disk.clone(), Source::Profile);
    a.update(cx, |s, cx| s.connect(cx)).await;
    let before = crate::persist::preview::Index::read(&disk).unwrap();
    let b = cx.update(|cx| cx.new(|_| AgentsStore::from_storage(&disk)));
    b.update(cx, |s, cx| s.connect(cx)).await;
    assert_eq!(before, crate::persist::preview::Index::read(&disk).unwrap());
    a.update(cx, |s, cx| s.load_trust(true, cx)).await;
    assert!(a.read_with(cx, |s, _| s.preview.ready(s)));
}

#[gpui_kit::test]
async fn us79_moteur_p02_page_avant_echec(cx: &mut gpui_kit::TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    let dir = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let (store, settings) = startup(cx, &mock, Storage::memory(), Source::Command(Ok(inert(dir.path()))));
    let engine = settings.read_with(cx, |s, _| s.engine_source());
    let event = |seq, path: &Path| json!([{"seq":seq,"tsMs":1,"taskId":format!("desk-cli-{seq}"),
        "kind":"task.created","payload":{"repo":path,"worktree":path}}]);
    let first = event(2, other.path());
    let older = event(1, dir.path());
    mock.set_override("harness_journal", Some(Arc::new(move |params, _| {
        Box::pin(std::future::ready(match params["beforeSeq"].as_i64() {
            None => Ok(first.clone()),
            Some(2) => Ok(older.clone()),
            _ => Err("coupure".into()),
        }))
    })));
    store.update(cx, |s, cx| s.connect(cx)).await;
    assert!(engine.check().is_err());
    store.update(cx, |s, cx| s.disconnect(cx));
    answer(&mock, "harness_journal", json!([]));
    answer(&mock, "harness_status", json!({"available":true,"version":"1","dataDir":other.path()}));
    store.update(cx, |s, cx| s.connect(cx)).await;
    cx.update(|cx| project_refused(cx, &engine));
}

#[gpui_kit::test]
async fn us79_moteur_p02_coupure_pendant_identite(cx: &mut gpui_kit::TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    let dir = tempfile::tempdir().unwrap();
    let disk = Storage::memory();
    let path = inert(dir.path());
    let (store, _) = startup(cx, &mock, disk.clone(), Source::Command(Ok(path.clone())));
    answer(&mock, "harness_status", json!({"available":true,"version":"1","dataDir":"/profil-a"}));
    answer(&mock, "harness_methods", json!(["harness_journal","harness_sessions","harness_trusted_projects"]));
    answer(&mock, "harness_sessions", json!([{"taskId":"desk-old","archived":true,"createdAtMs":1,"updatedAtMs":2}]));
    let created = json!([{"kind":"task.created","taskId":"desk-old","seq":1,"tsMs":1,
        "payload":{"repo":"/projet","worktree":dir.path()}}]);
    mock.set_override("harness_journal", Some(Arc::new(move |params, mock| {
        if params["taskId"] == "desk-old" && params["kind"] == "task.created" {
            mock.set_override("harness_status", Some(Arc::new(|_, _| Box::pin(std::future::pending()))));
            return Box::pin(std::future::ready(Ok(created.clone())));
        }
        Box::pin(std::future::ready(Ok(json!([]))))
    })));
    let connection = store.update(cx, |s, cx| s.connect(cx));
    cx.run_until_parked();
    assert!(mock.calls_to("harness_journal").iter().any(|p| p["taskId"] == "desk-old" && p["kind"] == "task.created"));
    store.update(cx, |s, cx| s.disconnect(cx));
    drop(connection);
    let other = MockHarness::new(MockOptions::instant());
    let (store, settings) = startup(cx, &other, disk, Source::Command(Ok(path)));
    store.update(cx, |s, cx| s.connect(cx)).await;
    cx.update(|cx| project_refused(cx, &settings.read(cx).engine));
}

#[gpui_kit::test]
async fn us79_moteur_p02_creation_pendant_connexion(cx: &mut gpui_kit::TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    let dir = tempfile::tempdir().unwrap();
    let (store, settings) = startup(cx, &mock, Storage::memory(), Source::Command(Ok(inert(dir.path()))));
    answer(&mock, "harness_methods", json!(["harness_journal","harness_sessions","harness_trusted_projects"]));
    answer(&mock, "harness_sessions", json!([{"taskId":"desk-new","archived":false,"createdAtMs":1,"updatedAtMs":2}]));
    answer(&mock, "harness_journal", json!([]));
    let connection = store.update(cx, |s, cx| s.connect(cx));
    cx.run_until_parked();
    let engine = settings.read_with(cx, |s, _| s.engine_source());
    assert!(engine.check().is_err());
    answer(&mock, "harness_journal", json!([{"kind":"task.created","taskId":"desk-new","seq":1,"tsMs":1,
        "payload":{"repo":"/projet","worktree":"/copie"}}]));
    cx.executor().advance_clock(std::time::Duration::from_millis(250));
    connection.await;
    let reads = mock.calls_to("harness_journal").into_iter().filter(|p| p["taskId"] == "desk-new" && p["kind"] == "task.created").count();
    assert_eq!(reads, 2);
    engine.check().expect("création arrivée pendant l'ouverture du bureau");
}

#[gpui_kit::test]
async fn us79_moteur_p02_attente_bornee(cx: &mut gpui_kit::TestAppContext) {
    use crate::review::terminals::project_actions::{CREATED_RETRY_MS, CREATED_WAIT_MS};
    let mock = MockHarness::new(MockOptions::instant());
    let dir = tempfile::tempdir().unwrap();
    let (store, settings) = startup(cx, &mock, Storage::memory(), Source::Command(Ok(inert(dir.path()))));
    let engine = settings.read_with(cx, |s, _| s.engine_source());
    answer(&mock, "harness_methods", json!(["harness_journal","harness_sessions","harness_trusted_projects"]));
    answer(&mock, "harness_sessions", json!([{"taskId":"desk-old","archived":true,"createdAtMs":1,"updatedAtMs":2}]));
    for silent in [false, true] {
        mock.clear_calls();
        mock.set_override("harness_journal", Some(Arc::new(move |params, _| {
            if silent && params["taskId"] == "desk-old" && params["kind"] == "task.created" {
                return Box::pin(std::future::pending());
            }
            Box::pin(std::future::ready(Ok(json!([]))))
        })));
        let connection = store.update(cx, |s, cx| s.connect(cx));
        cx.run_until_parked();
        for ms in CREATED_RETRY_MS.into_iter().chain([CREATED_WAIT_MS, CREATED_WAIT_MS]) {
            cx.executor().advance_clock(std::time::Duration::from_millis(ms));
            cx.run_until_parked();
        }
        connection.await;
        assert!(store.read_with(cx, |s, _| s.connected));
        assert!(engine.check().unwrap_err().text().contains("profile"));
        let reads = mock.calls_to("harness_journal").into_iter().filter(|p| p["taskId"] == "desk-old" && p["kind"] == "task.created").count();
        assert_eq!(reads, if silent { 1 } else { 1 + CREATED_RETRY_MS.len() });
        store.update(cx, |s, cx| s.disconnect(cx));
    }
    answer(&mock, "harness_journal", json!([{"kind":"task.created","taskId":"desk-old","seq":1,"tsMs":1,
        "payload":{"repo":"/projet","worktree":"/copie"}}]));
    store.update(cx, |s, cx| s.connect(cx)).await;
    engine.check().expect("reprise sur lecture concluante");
}

#[gpui_kit::test]
async fn us79_moteur_p04_archive_apres_bascule(cx: &mut gpui_kit::TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    let repo = tempfile::tempdir().unwrap();
    let copy = tempfile::tempdir().unwrap();
    let path = inert(repo.path());
    let disk = Storage::memory();
    let (store, _) = startup(cx, &mock, disk.clone(), Source::Command(Ok(path.clone())));
    answer(&mock, "harness_methods", json!(["harness_journal","harness_sessions","harness_trusted_projects"]));
    let mut rows: Vec<_> = (2..=18).map(|seq| json!({"taskId":format!("desk-recent-{seq}"),
        "repo":"/recent","archived":false,"createdAtMs":1,"updatedAtMs":2})).collect();
    rows.push(json!({"taskId":"desk-old","archived":true,"createdAtMs":1,"updatedAtMs":2}));
    answer(&mock, "harness_sessions", Value::Array(rows));
    let (release, batch) = futures::channel::oneshot::channel::<()>();
    let batch = futures::FutureExt::shared(batch);
    mock.set_override("harness_transcript", Some(Arc::new(move |_, _| {
        let batch = batch.clone();
        Box::pin(async move { batch.await.unwrap(); Ok(json!([])) })
    })));
    let recent = Value::Array((2..=501).rev().map(|seq| json!({"seq":seq,"tsMs":1,"taskId":format!("desk-recent-{seq}"),
        "kind":"task.created","payload":{"repo":"/recent","worktree":"/recent"}})).collect());
    let (send, receive) = futures::channel::oneshot::channel();
    let waiting = parking_lot::Mutex::new(Some(receive));
    mock.set_override("harness_journal", Some(Arc::new(move |params, _| {
        if params["taskId"] == "desk-old" && params["kind"] == "task.created" {
            let pending = waiting.lock().take().unwrap();
            return Box::pin(async move { pending.await.unwrap() });
        }
        Box::pin(std::future::ready(Ok(if params["taskId"].is_null() {recent.clone()} else {json!([])})))
    })));
    let connection = store.update(cx, |s, cx| s.connect(cx));
    cx.run_until_parked();
    assert!(mock.calls_to("harness_journal").iter().any(|p| p["taskId"] == "desk-old" && p["kind"] == "task.created"));
    assert_eq!(store.read_with(cx, |s, _| s.tasks.len()), 17);
    assert_eq!(mock.calls_to("harness_transcript").len(), 16);
    let bash = MockHarness::new(MockOptions::instant());
    answer(&bash, "harness_status", json!({"rpcProtocol":4,"version":"orcharness-bash 0.2.0","available":true,"dataDir":"/bash"}));
    cx.update(|cx| set_harness_client(cx, Some(HarnessClient::new(bash.clone()))));
    store.update(cx, |s, cx| s.connect(cx)).await;
    release.send(()).unwrap();
    cx.run_until_parked();
    assert_eq!(mock.calls_to("harness_transcript").len(), 16);
    send.send(Ok(json!([{"kind":"task.created","taskId":"desk-old","seq":1,"tsMs":1,
        "payload":{"repo":repo.path(),"worktree":copy.path()}}]))).unwrap();
    connection.await;
    let (store, settings) = startup(cx, &bash, disk.clone(), Source::Command(Ok(inert(copy.path()))));
    store.update(cx, |s, cx| s.connect(cx)).await;
    cx.update(|cx| project_refused(cx, &settings.read(cx).engine));
    let (store, settings) = startup(cx, &bash, disk, Source::Command(Ok(path)));
    store.update(cx, |s, cx| s.connect(cx)).await;
    cx.update(|cx| project_refused(cx, &settings.read(cx).engine));
    assert!(settings.update(cx, |s, cx| s.save(Some(&inert(copy.path())), cx)).is_err());
    let original = MockHarness::new(MockOptions::instant());
    cx.update(|cx| set_harness_client(cx, Some(HarnessClient::new(original))));
    store.update(cx, |s, cx| s.connect(cx)).await;
    settings.read_with(cx, |s, _| s.engine.check()).expect("seul le profil d’origine lève la restriction");
}

#[gpui_kit::test]
async fn us79_moteur_p04_snapshot_sans_statut(cx: &mut gpui_kit::TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    let repo = tempfile::tempdir().unwrap();
    HarnessClient::new(mock.clone()).call("harness_start", json!({"taskId":"desk-snapshot","consigne":"Essai",
        "repo":repo.path(),"engine":"codex","placement":"worktree","permissionMode":"auto"})).await.unwrap();
    let profile = tempfile::tempdir().unwrap();
    let disk = Storage::dir(profile.path());
    let path = inert(repo.path());
    let (store, settings) = startup(cx, &mock, disk.clone(), Source::Command(Ok(path.clone())));
    local_client(cx, &mock);
    mock.set_override("harness_status", Some(Arc::new(|_, _| Box::pin(std::future::pending()))));
    let connection = store.update(cx, |s, cx| s.connect(cx));
    cx.run_until_parked();
    assert_eq!(mock.calls_to("harness_status").len(), 1);
    assert!(mock.calls_to("harness_journal").is_empty());
    assert!(crate::persist::preview::Index::read(&disk).unwrap().unwrap().paths().any(|p| p == repo.path()));
    store.update(cx, |s, cx| s.disconnect(cx));
    drop(connection);
    let other = MockHarness::new(MockOptions::instant());
    answer(&other, "harness_status", json!({"available":true,"version":"1","dataDir":"/autre"}));
    cx.update(|cx| set_harness_client(cx, Some(HarnessClient::new(other.clone()))));
    store.update(cx, |s, cx| s.connect(cx)).await;
    cx.update(|cx| project_refused(cx, &settings.read(cx).engine));
    store.update(cx, |s, cx| s.disconnect(cx));
    let (store, settings) = startup(cx, &other, Storage::dir(profile.path()), Source::Command(Ok(path)));
    store.update(cx, |s, cx| s.connect(cx)).await;
    cx.update(|cx| project_refused(cx, &settings.read(cx).engine));
}

#[gpui_kit::test]
async fn us79_moteur_p03_creation_sous_verrou(cx: &mut gpui_kit::TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    let dir = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let profile = tempfile::tempdir().unwrap();
    let disk = Storage::dir(profile.path());
    let (store, settings) = startup(cx, &mock, disk.clone(), Source::Command(Ok(inert(dir.path()))));
    store.update(cx, |s, cx| s.connect(cx)).await;
    let payload = json!({"repo":repo.path(),"worktree":dir.path()});
    let (send, receive) = futures::channel::oneshot::channel();
    let waiting = Arc::new(parking_lot::Mutex::new(Some(receive)));
    mock.set_override("harness_journal", Some(Arc::new(move |params, mock| {
        if params["kind"] != "task.created" {
            return mock.real_call("harness_journal", params);
        }
        let waiting = waiting.clone();
        mock.set_override("harness_status", Some(Arc::new(move |params, mock| {
            let pending = waiting.lock().take().unwrap();
            mock.set_override("harness_status", None);
            let status = mock.real_call("harness_status", params);
            Box::pin(async move { pending.await.unwrap(); status.await })
        })));
        Box::pin(std::future::ready(Ok(json!([{"kind":"task.created","taskId":params["taskId"],"seq":1,"tsMs":1,"payload":payload}]))))
    })));
    let guard = disk.guard("inser.agents.previewRoots").unwrap().unwrap();
    assert!(store.update(cx, |s, cx| s.start_task(crate::store::NewTask {
        repo: Some(repo.path().display().to_string()), placement: Some(crate::harness::Placement::Worktree),
        engine: "codex".into(), consigne: "Essai".into(), ..Default::default()
    }, cx)).await.is_some());
    cx.run_until_parked();
    assert!(!store.read_with(cx, |s, _| s.preview.ready(s)));
    drop(guard);
    send.send(()).unwrap();
    cx.run_until_parked();
    assert!(crate::persist::preview::Index::read(&disk).unwrap().unwrap().paths().any(|p| p == dir.path()));
    cx.update(|cx| project_refused(cx, &settings.read(cx).engine));
}

#[gpui_kit::test]
async fn us79_moteur_p03_bash_sans_projet(cx: &mut gpui_kit::TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    let dir = tempfile::tempdir().unwrap();
    let (store, settings) = startup(cx, &mock, Storage::memory(), Source::Command(Ok(inert(dir.path()))));
    answer(&mock, "harness_status", json!({"rpcProtocol":4,"version":"orcharness-bash 0.2.0","available":true,"dataDir":"/bash"}));
    let page = json!([{"kind":"task.created","taskId":"desk-alone","seq":1,"tsMs":1,
        "payload":{"repo":"","worktree":null,"inPlace":false,"base":null}}]);
    mock.set_override("harness_journal", Some(Arc::new(move |params, _| {
        Box::pin(std::future::ready(Ok(if params["beforeSeq"].is_null() { page.clone() } else { json!([]) })))
    })));
    let reconnect = |cx: &mut gpui_kit::TestAppContext| store.update(cx, |s, cx| {
        s.disconnect(cx);
        s.connect(cx)
    });
    let engine = settings.read_with(cx, |s, _| s.engine_source());
    for invalid in [json!(""), json!("relatif"), Value::Null] {
        answer(&mock, "harness_session_folder", invalid);
        reconnect(cx).await;
        assert!(!store.read_with(cx, |s, _| s.preview.ready(s)));
        assert!(engine.check().is_err());
    }
    mock.clear_calls();
    mock.set_override("harness_session_folder", Some(Arc::new(|_, _| Box::pin(std::future::pending()))));
    let connection = reconnect(cx);
    cx.run_until_parked();
    cx.executor().advance_clock(std::time::Duration::from_millis(crate::review::terminals::project_actions::CREATED_WAIT_MS));
    connection.await;
    assert!(engine.check().is_err());
    assert_eq!(mock.calls_to("harness_session_folder").len(), 1);
    mock.clear_calls();
    answer(&mock, "harness_session_folder", json!(dir.path()));
    reconnect(cx).await;
    assert_eq!(mock.calls_to("harness_session_folder"), [json!({"taskId":"desk-alone"})]);
    cx.update(|cx| project_refused(cx, &engine));
    answer(&mock, "harness_session_folder", json!("/autre-dossier"));
    reconnect(cx).await;
    engine.check().expect("le nouveau dossier fait foi");
    mock.clear_calls();
    mock.set_override("harness_status", None);
    reconnect(cx).await;
    assert!(mock.calls_to("harness_journal").iter().any(|p| p["beforeSeq"] == 1));
    assert!(!store.read_with(cx, |s, _| s.preview.ready(s)));
    assert!(engine.check().is_err(), "cette forme n’est pas une preuve pour le Kernel");
    assert!(mock.calls_to("harness_session_folder").is_empty());
}

#[gpui_kit::test]
async fn us79_moteur_p04_catalogue_illisible(cx: &mut gpui_kit::TestAppContext) {
    use crate::catalog::PROJECTS_KEY;
    let mock = MockHarness::new(MockOptions::instant());
    let profile = tempfile::tempdir().unwrap();
    let disk = Storage::dir(profile.path());
    let dir = tempfile::tempdir().unwrap();
    let path = inert(dir.path());
    let (store, settings) = startup(cx, &mock, disk.clone(), Source::Profile);
    store.update(cx, |s, cx| s.connect(cx)).await;
    settings.update(cx, |s, cx| s.save(Some(&path), cx)).unwrap();
    store.update(cx, |s, cx| s.add_project(dir.path().to_str().unwrap(), cx));
    cx.update(|cx| project_refused(cx, &settings.read(cx).engine));
    store.update(cx, |s, cx| s.disconnect(cx));
    let original = disk.get(PROJECTS_KEY).unwrap();
    disk.set(PROJECTS_KEY, "{").unwrap();
    let (store, settings) = startup(cx, &mock, disk.clone(), Source::Profile);
    store.update(cx, |s, cx| s.connect(cx)).await;
    assert!(store.read_with(cx, |s, _| s.preview.ready(s)));
    let engine = settings.read_with(cx, |s, _| s.engine_source());
    for bad in ["{", "null", r#"["/valide",42]"#, r#"["relatif"]"#] {
        disk.set(PROJECTS_KEY, bad).unwrap();
        assert_eq!(engine.check(), Err(UnavailableReason::NotTrusted(
            "cannot read the project list. Repair the list in the local profile and try again".into())));
        store.update(cx, |s, cx| s.add_project("/nouveau", cx));
        assert_eq!(disk.get(PROJECTS_KEY).as_deref(), Some(bad));
    }
    let file = disk.key_path(PROJECTS_KEY).unwrap();
    let target = profile.path().join("autre.json");
    std::fs::write(&target, "[]").unwrap();
    std::fs::remove_file(&file).unwrap();
    std::os::unix::fs::symlink(&target, &file).unwrap();
    assert!(engine.check().is_err());
    assert!(store.update(cx, |s, cx| s.try_add_project("/nouveau", cx)).is_err());
    assert!(file.is_symlink());
    std::fs::remove_file(file).unwrap();
    disk.set(PROJECTS_KEY, &original).unwrap();
    cx.update(|cx| project_refused(cx, &engine));
    disk.set(PROJECTS_KEY, "[]").unwrap();
    engine.check().expect("liste réparée et vide");
}

#[gpui_kit::test]
async fn us79_moteur_p04_catalogue_concurrent(cx: &mut gpui_kit::TestAppContext) {
    use crate::catalog::PROJECTS_KEY;
    let mock = MockHarness::new(MockOptions::instant());
    let profile = tempfile::tempdir().unwrap();
    let disk = Storage::dir(profile.path());
    let dir = tempfile::tempdir().unwrap();
    let (store, settings) = startup(cx, &mock, disk.clone(), Source::Command(Ok(inert(dir.path()))));
    store.update(cx, |s, cx| s.connect(cx)).await;
    let other = cx.update(|cx| cx.new(|_| AgentsStore::from_storage(&disk)));
    other.update(cx, |s, cx| s.add_project(dir.path().to_str().unwrap(), cx));
    store.update(cx, |s, cx| s.add_project("/second", cx));
    assert_eq!(disk.get_json(PROJECTS_KEY), json!([dir.path()]));
    cx.update(|cx| project_refused(cx, &settings.read(cx).engine));
    let guard = disk.guard(PROJECTS_KEY).unwrap().unwrap();
    other.update(cx, |s, cx| s.forget_project(dir.path().to_str(), cx));
    assert_eq!(disk.get_json(PROJECTS_KEY), json!([dir.path()]));
    drop(guard);
    disk.set_failing(Some("refus"));
    other.update(cx, |s, cx| s.forget_project(dir.path().to_str(), cx));
    disk.set_failing(None);
    cx.update(|cx| project_refused(cx, &settings.read(cx).engine));
    other.update(cx, |s, cx| s.forget_project(dir.path().to_str(), cx));
    settings.read_with(cx, |s, _| s.engine.check()).expect("retrait confirmé");
}

#[gpui_kit::test]
async fn us79_moteur_p04_sources_anonymes(cx: &mut gpui_kit::TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    let profile = tempfile::tempdir().unwrap();
    let disk = Storage::dir(profile.path());
    let copy = tempfile::tempdir().unwrap();
    let trust = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let (store, _) = startup(cx, &mock, disk.clone(), Source::Profile);
    answer(&mock, "harness_status", Value::Null);
    answer(&mock, "harness_methods", json!(["harness_journal","harness_sessions","harness_trusted_projects"]));
    answer(&mock, "harness_sessions", json!([{"taskId":"desk-old","repo":repo.path(),"archived":true,"createdAtMs":1,"updatedAtMs":2}]));
    answer(&mock, "harness_journal", json!([{"seq":1,"tsMs":1,"taskId":"desk-cli-abc","kind":"task.created",
        "payload":{"repo":"/exemple","worktree":copy.path()}}]));
    answer(&mock, "harness_trusted_projects", json!([{"project":trust.path(),"state":"trusted","present":true}]));
    store.update(cx, |s, cx| s.connect(cx)).await;
    store.update(cx, |s, cx| s.load_trust(true, cx)).await;
    assert!(!store.read_with(cx, |s, _| s.preview.ready(s)));
    store.update(cx, |s, cx| s.disconnect(cx));
    let other = MockHarness::new(MockOptions::instant());
    for dir in [&trust, &repo, &copy] {
        let path = inert(dir.path());
        // Un autre profil peut connaître le même dossier puis le retirer.
        answer(&other, "harness_trusted_projects", json!([{"project":dir.path(),"state":"trusted","present":true}]));
        let (store, settings) = startup(cx, &other, Storage::dir(profile.path()), Source::Command(Ok(path)));
        store.update(cx, |s, cx| s.connect(cx)).await;
        answer(&other, "harness_trusted_projects", json!([]));
        store.update(cx, |s, cx| s.load_trust(true, cx)).await;
        cx.update(|cx| project_refused(cx, &settings.read(cx).engine));
        store.update(cx, |s, cx| s.disconnect(cx));
    }
}

#[gpui_kit::test]
async fn us79_moteur_p04_archive_sans_liste_durable(cx: &mut gpui_kit::TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    let dir = tempfile::tempdir().unwrap();
    let (store, settings) = startup(cx, &mock, Storage::memory(), Source::Command(Ok(inert(dir.path()))));
    let methods = json!(["harness_journal","harness_sessions","harness_trusted_projects"]);
    answer(&mock, "harness_methods", methods.clone());
    answer(&mock, "harness_sessions", json!([{"taskId":"desk-old","repo":dir.path(),"archived":true,"createdAtMs":1,"updatedAtMs":2}]));
    answer(&mock, "harness_journal", json!([{"seq":1,"tsMs":1,"taskId":"desk-old","kind":"task.created",
        "payload":{"repo":"/ancien","worktree":"/copie"}}]));
    store.update(cx, |s, cx| s.connect(cx)).await;
    cx.update(|cx| project_refused(cx, &settings.read(cx).engine));
    store.update(cx, |s, cx| s.disconnect(cx));
    answer(&mock, "harness_methods", json!(["harness_journal","harness_trusted_projects"]));
    answer(&mock, "harness_journal", json!([]));
    store.update(cx, |s, cx| s.connect(cx)).await;
    cx.update(|cx| project_refused(cx, &settings.read(cx).engine));
    store.update(cx, |s, cx| s.disconnect(cx));
    answer(&mock, "harness_methods", methods);
    answer(&mock, "harness_sessions", json!([]));
    store.update(cx, |s, cx| s.connect(cx)).await;
    settings.read_with(cx, |s, _| s.engine.check()).expect("liste complète du même profil");
}

#[gpui_kit::test]
async fn us79_moteur_p04_approbation_tardive(cx: &mut gpui_kit::TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    let disk = Storage::memory();
    let dir = tempfile::tempdir().unwrap();
    let path = inert(dir.path());
    let (store, _) = startup(cx, &mock, disk.clone(), Source::Profile);
    store.update(cx, |s, cx| s.connect(cx)).await;
    let (send, receive) = futures::channel::oneshot::channel();
    let waiting = parking_lot::Mutex::new(Some(receive));
    mock.set_override("harness_trust_project", Some(Arc::new(move |_, _| {
        let pending = waiting.lock().take().unwrap();
        Box::pin(async move { pending.await.unwrap() })
    })));
    let late = store.update(cx, |s, cx| s.trust_project(dir.path().to_str().unwrap(), vec![], cx));
    cx.run_until_parked();
    store.update(cx, |s, cx| s.disconnect(cx));
    send.send(Ok(json!({"project":dir.path(),"state":"trusted","present":true}))).unwrap();
    assert!(!late.await);
    let other = MockHarness::new(MockOptions::instant());
    answer(&other, "harness_status", json!({"available":true,"version":"1","dataDir":"/autre"}));
    let (store, settings) = startup(cx, &other, disk, Source::Command(Ok(path)));
    store.update(cx, |s, cx| s.connect(cx)).await;
    cx.update(|cx| project_refused(cx, &settings.read(cx).engine));
    cx.update(|cx| set_harness_client(cx, Some(HarnessClient::new(mock))));
    store.update(cx, |s, cx| s.connect(cx)).await;
    settings.read_with(cx, |s, _| s.engine.check()).expect("le profil initial fait autorité");
}

#[gpui_kit::test]
async fn us79_moteur_p04_reprise_ecriture_anonyme(cx: &mut gpui_kit::TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    let profile = tempfile::tempdir().unwrap();
    let disk = Storage::dir(profile.path());
    let dir = tempfile::tempdir().unwrap();
    let path = inert(dir.path());
    let (store, settings) = startup(cx, &mock, disk.clone(), Source::Command(Ok(path.clone())));
    answer(&mock, "harness_status", Value::Null);
    answer(&mock, "harness_journal", json!([{"seq":1,"tsMs":1,"taskId":"desk-cli-abc","kind":"task.created",
        "payload":{"repo":"/exemple","worktree":dir.path()}}]));
    disk.set_failing(Some("refus"));
    store.update(cx, |s, cx| s.connect(cx)).await;
    assert!(!store.read_with(cx, |s, _| s.preview.ready(s)));
    assert_eq!(settings.read_with(cx, |s, _| s.engine.check()), Err(UnavailableReason::NotTrusted(
        "cannot verify the profile’s projects and sessions. Reconnect the harness and try again".into())));
    store.update(cx, |s, cx| s.disconnect(cx));
    disk.set_failing(None);
    let other = MockHarness::new(MockOptions::instant());
    cx.update(|cx| set_harness_client(cx, Some(HarnessClient::new(other.clone()))));
    store.update(cx, |s, cx| s.connect(cx)).await;
    cx.update(|cx| project_refused(cx, &settings.read(cx).engine));
    let (store, settings) = startup(cx, &other, Storage::dir(profile.path()), Source::Command(Ok(path)));
    store.update(cx, |s, cx| s.connect(cx)).await;
    cx.update(|cx| project_refused(cx, &settings.read(cx).engine));
}

#[gpui_kit::test]
async fn us79_moteur_p04_snapshot_attribue(cx: &mut gpui_kit::TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    let disk = Storage::memory();
    let dir = tempfile::tempdir().unwrap();
    let path = inert(dir.path());
    HarnessClient::new(mock.clone()).call("harness_start", json!({"taskId":"desk-snapshot","consigne":"Essai",
        "repo":dir.path(),"engine":"codex","placement":"worktree","permissionMode":"auto"})).await.unwrap();
    let (store, _) = startup(cx, &mock, disk.clone(), Source::Profile);
    local_client(cx, &mock);
    let status = json!({"available":true,"version":"1","dataDir":"/initial"});
    let (send, receive) = futures::channel::oneshot::channel();
    let waiting = parking_lot::Mutex::new(Some(receive));
    mock.set_override("harness_status", Some(Arc::new(move |_, _| {
        let pending = waiting.lock().take().unwrap();
        Box::pin(async move { pending.await.unwrap() })
    })));
    let connection = store.update(cx, |s, cx| s.connect(cx));
    cx.run_until_parked();
    assert!(crate::persist::preview::Index::read(&disk).unwrap().unwrap().paths().any(|p| p == dir.path()));
    answer(&mock, "harness_status", status.clone());
    answer(&mock, "harness_methods", json!(["harness_journal","harness_trusted_projects"]));
    // Le journal ne doit pas fournir une deuxième preuve de la même racine.
    answer(&mock, "harness_journal", json!([]));
    send.send(Ok(status.clone())).unwrap();
    cx.run_until_parked();
    store.update(cx, |s, cx| s.disconnect(cx));
    drop(connection);
    let other = MockHarness::new(MockOptions::instant());
    let (store, settings) = startup(cx, &other, disk, Source::Command(Ok(path)));
    store.update(cx, |s, cx| s.connect(cx)).await;
    cx.update(|cx| project_refused(cx, &settings.read(cx).engine));
    store.update(cx, |s, cx| s.disconnect(cx));
    answer(&other, "harness_status", status);
    store.update(cx, |s, cx| s.connect(cx)).await;
    settings.read_with(cx, |s, _| s.engine.check()).expect("statut de l’abonnement initial puis lecture fiable");
}

const ROOTS: &str = "inser.agents.previewRoots";

fn profile_mock(dir: &str) -> MockHarness {
    let mock = MockHarness::new(MockOptions::instant());
    answer(&mock, "harness_status", json!({"available":true,"version":"1","dataDir":dir}));
    mock
}

fn creation_page(seq: i64, copy: &Path) -> Value {
    json!([{"seq":seq,"tsMs":1,"taskId":format!("desk-test-{seq}"),"kind":"task.created",
        "payload":{"repo":"/depot","worktree":copy}}])
}

fn incomplete(cx: &gpui_kit::App, settings: &Entity<PreviewSettings>) {
    let s = AgentsStore::try_global(cx).unwrap().read(cx);
    assert!(!s.preview.ready(s));
    assert_eq!(settings.read(cx).engine.check(), Err(UnavailableReason::NotTrusted(
        "cannot verify the profile’s projects and sessions. Reconnect the harness and try again".into())));
}

async fn failed_journal(cx: &mut gpui_kit::TestAppContext, disk: &Storage) -> (MockHarness, Entity<AgentsStore>) {
    let mock = profile_mock("/profil-a");
    mock.set_override("harness_journal", Some(Arc::new(|_, _| Box::pin(std::future::ready(Err("coupure".into()))))));
    let (store, _) = startup(cx, &mock, disk.clone(), Source::Profile);
    store.update(cx, |s, cx| s.connect(cx)).await;
    assert!(store.read_with(cx, |s, _| s.connected && !s.preview.ready(s)));
    (mock, store)
}

async fn after_restart(cx: &mut gpui_kit::TestAppContext, profile: &Path, path: PathBuf, anonymous: bool) {
    let other = profile_mock("/profil-b");
    let (store, settings) = startup(cx, &other, Storage::dir(profile), Source::Command(Ok(path)));
    store.update(cx, |s, cx| s.connect(cx)).await;
    cx.update(|cx| project_refused(cx, &settings.read(cx).engine));
    let initial = profile_mock("/profil-a");
    cx.update(|cx| set_harness_client(cx, Some(HarnessClient::new(initial))));
    store.update(cx, |s, cx| s.connect(cx)).await;
    if anonymous {
        cx.update(|cx| project_refused(cx, &settings.read(cx).engine));
    } else {
        settings.read_with(cx, |s, _| s.engine.check()).expect("relecture fiable de la source initiale");
    }
}

#[gpui_kit::test]
async fn us79_moteur_p05_index_perdu_ou_regresse(cx: &mut gpui_kit::TestAppContext) {
    for loss in ["disparition", "source", "chemin"] {
        let profile = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = inert(dir.path());
        let disk = Storage::dir(profile.path());
        let index = disk.key_path(ROOTS).unwrap();
        let mock = profile_mock("/profil-a");
        let page = creation_page(1, dir.path());
        mock.set_override("harness_journal", Some(Arc::new(move |params, _| {
            Box::pin(std::future::ready(Ok(if params["beforeSeq"].is_null() { page.clone() } else { json!([]) })))
        })));
        let (store, settings) = startup(cx, &mock, disk.clone(), Source::Command(Ok(path.clone())));
        store.update(cx, |s, cx| s.connect(cx)).await;
        cx.update(|cx| project_refused(cx, &settings.read(cx).engine));
        let original = disk.get_json(ROOTS);
        let mut partial = original.clone();
        let sources = partial["sources"].as_object_mut().unwrap();
        if loss == "chemin" {
            let (_, tasks) = sources.iter_mut().find(|(k, _)| k.starts_with("tasks-")).unwrap();
            tasks["paths"] = json!(["/depot"]);
        } else {
            sources.retain(|k, _| !k.starts_with("tasks-"));
        }
        if loss == "disparition" {
            std::fs::rename(&index, index.with_extension("original")).unwrap();
        } else {
            disk.set_private_durable(ROOTS, &partial).unwrap();
        }
        let other = profile_mock("/profil-b");
        cx.update(|cx| set_harness_client(cx, Some(HarnessClient::new(other))));
        for _ in 0..2 {
            store.update(cx, |s, cx| { s.disconnect(cx); s.connect(cx) }).await;
            cx.update(|cx| incomplete(cx, &settings));
        }
        if loss == "disparition" {
            assert!(!index.exists());
        } else {
            assert_eq!(disk.get_json(ROOTS), partial);
        }
        disk.set_private_durable(ROOTS, &original).unwrap();
        store.update(cx, |s, cx| { s.disconnect(cx); s.connect(cx) }).await;
        cx.update(|cx| project_refused(cx, &settings.read(cx).engine));
        after_restart(cx, profile.path(), path, false).await;
    }
}

fn delayed(mock: &MockHarness, method: &str) -> futures::channel::oneshot::Sender<Value> {
    let (send, receive) = futures::channel::oneshot::channel();
    let waiting = parking_lot::Mutex::new(Some(receive));
    mock.set_override(method, Some(Arc::new(move |_, _| {
        let pending = waiting.lock().take().unwrap();
        Box::pin(async move { Ok(pending.await.unwrap()) })
    })));
    send
}

#[gpui_kit::test]
async fn us79_moteur_p05_page_sous_verrou_puis_panne(cx: &mut gpui_kit::TestAppContext) {
    let profile = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let disk = Storage::dir(profile.path());
    let mock = profile_mock("/profil-a");
    let (store, _) = startup(cx, &mock, disk.clone(), Source::Profile);
    let first = creation_page(2, Path::new("/autre"));
    let (page, receive) = futures::channel::oneshot::channel();
    let (failure, wait) = futures::channel::oneshot::channel();
    let pending = parking_lot::Mutex::new((Some(receive), Some(wait)));
    mock.set_override("harness_journal", Some(Arc::new(move |params, _| {
        match params["beforeSeq"].as_i64() {
            None => Box::pin(std::future::ready(Ok(first.clone()))),
            Some(2) => {
                let receive = pending.lock().0.take().unwrap();
                Box::pin(async move { Ok(receive.await.unwrap()) })
            }
            Some(1) => {
                let wait = pending.lock().1.take().unwrap();
                Box::pin(async move { wait.await.unwrap(); Err("coupure".into()) })
            }
            _ => panic!("curseur inattendu"),
        }
    })));
    let connection = store.update(cx, |s, cx| s.connect(cx));
    cx.run_until_parked();
    let guard = disk.guard(ROOTS).unwrap().unwrap();
    page.send(creation_page(1, dir.path())).unwrap();
    cx.run_until_parked();
    assert!(store.read_with(cx, |s, _| s.preview.extra.values().any(|paths| paths.contains(dir.path()))));
    drop(guard);
    failure.send(()).unwrap();
    connection.await;
    assert!(!store.read_with(cx, |s, _| s.preview.ready(s)));
    // Arrêt sans disconnect : aucun flush de secours.
    drop(store);
    after_restart(cx, profile.path(), inert(dir.path()), false).await;
}

struct LostBeforeReply(MockHarness, parking_lot::Mutex<Option<futures::channel::oneshot::Receiver<()>>>);

impl crate::harness::HarnessTransport for LostBeforeReply {
    fn call(&self, method: &str, params: Value) -> crate::harness::HarnessFuture<Value> {
        self.0.call(method, params)
    }
    fn subscribe(&self, sink: crate::harness::EventSink) -> crate::harness::HarnessFuture<crate::harness::Subscription> {
        let result = self.0.subscribe(sink);
        let wait = self.1.lock().take().unwrap();
        Box::pin(async move { wait.await.unwrap(); result.await })
    }
}

#[gpui_kit::test]
async fn us79_moteur_p05_lost_avant_abonnement(cx: &mut gpui_kit::TestAppContext) {
    let mock = profile_mock("/profil-a");
    let profile = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    HarnessClient::new(mock.clone()).call("harness_start", json!({"taskId":"desk-snapshot","consigne":"Essai",
        "repo":dir.path(),"engine":"codex","placement":"worktree","permissionMode":"auto"})).await.unwrap();
    let (store, _) = startup(cx, &mock, Storage::dir(profile.path()), Source::Profile);
    let (send, receive) = futures::channel::oneshot::channel();
    let transport = LostBeforeReply(mock.clone(), parking_lot::Mutex::new(Some(receive)));
    cx.update(|cx| set_harness_client(cx, Some(HarnessClient::new(transport))));
    let connection = store.update(cx, |s, cx| s.connect(cx));
    cx.run_until_parked();
    mock.lose_harness();
    cx.run_until_parked();
    send.send(()).unwrap();
    connection.await;
    assert!(mock.calls_to("harness_status").is_empty());
    assert!(!store.read_with(cx, |s, _| s.connected));
    store.update(cx, |s, cx| s.disconnect(cx));
    after_restart(cx, profile.path(), inert(dir.path()), true).await;
}

#[gpui_kit::test]
async fn us79_moteur_p05_demarrage_confirme(cx: &mut gpui_kit::TestAppContext) {
    for late in [false, true] {
        let profile = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let disk = Storage::dir(profile.path());
        let (mock, store) = failed_journal(cx, &disk).await;
        let new_task = || crate::store::NewTask {
            repo: Some(dir.path().display().to_string()), placement: Some(crate::harness::Placement::Worktree),
            engine: "codex".into(), consigne: "Essai".into(), ..Default::default()
        };
        answer(&mock, "harness_start", json!({"taskId":"desk-autre","repo":dir.path(),"engine":"codex","state":"idle"}));
        assert!(store.update(cx, |s, cx| s.start_task(new_task(), cx)).await.is_none());
        assert!(!crate::persist::preview::Index::read(&disk).unwrap().unwrap().paths().any(|p| p == dir.path()));
        let send = delayed(&mock, "harness_start");
        let start = store.update(cx, |s, cx| s.start_task(new_task(), cx));
        cx.run_until_parked();
        let id = mock.calls_to("harness_start")[1]["taskId"].clone();
        if late {
            store.update(cx, |s, cx| s.disconnect(cx));
        }
        send.send(json!({"taskId":id,"repo":dir.path(),"engine":"codex","state":"idle"})).unwrap();
        assert_eq!(start.await.is_some(), !late);
        assert!(store.read_with(cx, |s, _| !s.preview.ready(s) && s.projects.is_empty()));
        store.update(cx, |s, cx| s.disconnect(cx));
        after_restart(cx, profile.path(), inert(dir.path()), false).await;
    }
}

#[gpui_kit::test]
async fn us79_moteur_p05_journal_tardif(cx: &mut gpui_kit::TestAppContext) {
    use crate::settings::journal::JournalPages;
    let profile = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (mock, store) = failed_journal(cx, &Storage::dir(profile.path())).await;
    let send = delayed(&mock, "harness_journal");
    let journal = cx.update(|cx| cx.new(|cx| JournalPages::new(Default::default(), cx)));
    cx.run_until_parked();
    store.update(cx, |s, cx| s.disconnect(cx));
    cx.run_until_parked();
    let mut page = creation_page(1, dir.path());
    page.as_array_mut().unwrap().push(json!({"seq":0,"tsMs":1,"taskId":"desk-test-1","kind":"turn.started",
        "payload":{"repo":"/hors-creation"}}));
    send.send(page).unwrap();
    cx.run_until_parked();
    let index = crate::persist::preview::Index::read(&Storage::dir(profile.path())).unwrap().unwrap();
    assert!(!index.paths().any(|p| p == Path::new("/hors-creation")));
    assert!(journal.read_with(cx, |j, _| j.events.is_none()));
    after_restart(cx, profile.path(), inert(dir.path()), false).await;
}

#[gpui_kit::test]
async fn us79_moteur_p05_confiance_tardive(cx: &mut gpui_kit::TestAppContext) {
    let profile = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let disk = Storage::dir(profile.path());
    let (mock, store) = failed_journal(cx, &disk).await;
    let folder = dir.path().to_str().unwrap();
    answer(&mock, "harness_project_trust", json!({"project":folder,"state":"undecided","present":true}));
    assert!(store.update(cx, |s, cx| s.read_project_trust(folder, cx)).await.is_some());
    assert!(!crate::persist::preview::Index::read(&disk).unwrap().unwrap().paths().any(|p| p == dir.path()));
    let send = delayed(&mock, "harness_project_trust");
    let read = store.update(cx, |s, cx| s.read_project_trust(folder, cx));
    cx.run_until_parked();
    store.update(cx, |s, cx| s.disconnect(cx));
    send.send(json!({"project":folder,"state":"trusted","present":true})).unwrap();
    assert!(read.await.is_none());
    after_restart(cx, profile.path(), inert(dir.path()), false).await;
}

#[gpui_kit::test]
async fn us79_moteur_p05_actions_copie_distincte(cx: &mut gpui_kit::TestAppContext) {
    let profile = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (mock, store) = failed_journal(cx, &Storage::dir(profile.path())).await;
    let id = store.update(cx, |s, cx| s.start_task(crate::store::NewTask {
        repo: Some("/depot".into()), placement: Some(crate::harness::Placement::Worktree),
        engine: "codex".into(), consigne: "Essai".into(), ..Default::default()
    }, cx)).await.unwrap();
    cx.run_until_parked();
    let mut page = creation_page(1, dir.path());
    page[0]["taskId"] = json!(id);
    answer(&mock, "harness_journal", page);
    let actions = cx.update(ProjectActions::global);
    assert!(actions.update(cx, |a, cx| a.open_session(&id, cx)).await.is_err(), "hôte indisponible");
    store.update(cx, |s, cx| s.disconnect(cx));
    after_restart(cx, profile.path(), inert(dir.path()), false).await;
}

#[gpui_kit::test]
async fn us79_moteur_p05_perte_pendant_identite(cx: &mut gpui_kit::TestAppContext) {
    let mock = profile_mock("/profil-a");
    let profile = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let disk = Storage::dir(profile.path());
    let index = disk.key_path(ROOTS).unwrap();
    HarnessClient::new(mock.clone()).call("harness_start", json!({"taskId":"desk-snapshot","consigne":"Essai",
        "repo":dir.path(),"engine":"codex","placement":"worktree","permissionMode":"auto"})).await.unwrap();
    let (store, _) = startup(cx, &mock, disk.clone(), Source::Profile);
    local_client(cx, &mock);
    mock.set_override("harness_status", Some(Arc::new(|_, _| Box::pin(std::future::pending()))));
    let connection = store.update(cx, |s, cx| s.connect(cx));
    cx.run_until_parked();
    let initial = disk.get_json(ROOTS);
    let sources = initial["sources"].as_object().unwrap();
    assert_eq!(sources.len(), 1);
    assert!(sources.keys().next().unwrap().starts_with("pending-"));
    std::fs::rename(&index, index.with_extension("original")).unwrap();
    store.update(cx, |s, cx| s.disconnect(cx));
    drop(connection);
    let other = profile_mock("/profil-b");
    cx.update(|cx| set_harness_client(cx, Some(HarnessClient::new(other))));
    store.update(cx, |s, cx| s.connect(cx)).await;
    assert!(!index.exists(), "l'index anonyme a disparu avant le statut");
    disk.set_private_durable(ROOTS, &initial).unwrap();
    store.update(cx, |s, cx| { s.disconnect(cx); s.connect(cx) }).await;
    assert!(store.read_with(cx, |s, _| s.preview.ready(s)));
    after_restart(cx, profile.path(), inert(dir.path()), true).await;
}

#[gpui_kit::test]
async fn us79_moteur_p06_demarrage_pendant_inventaire(cx: &mut gpui_kit::TestAppContext) {
    start_during_inventory(cx, None).await;
}

#[gpui_kit::test]
async fn us79_moteur_p06_demarrage_concurrent(cx: &mut gpui_kit::TestAppContext) {
    start_during_inventory(cx, Some("live")).await;
}

#[gpui_kit::test]
async fn us79_moteur_p06_demarrage_concurrent_creation(cx: &mut gpui_kit::TestAppContext) {
    start_during_inventory(cx, Some("tasks")).await;
}

async fn start_during_inventory(cx: &mut gpui_kit::TestAppContext, conflict: Option<&str>) {
    let mock = profile_mock("/profil-a");
    let profile = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = inert(dir.path());
    let other = tempfile::tempdir().unwrap();
    let disk = Storage::dir(profile.path());
    let (store, settings) = startup(cx, &mock, Storage::dir(profile.path()), Source::Command(Ok(path.clone())));
    answer(&mock, "harness_methods", json!(["harness_journal","harness_sessions","harness_trusted_projects"]));
    answer(&mock, "harness_sessions", json!([{"taskId":"desk-old","archived":false,"createdAtMs":1,"updatedAtMs":2}]));
    answer(&mock, "harness_journal", json!([]));
    let connection = store.update(cx, |s, cx| s.connect(cx));
    cx.run_until_parked();
    if let Some(source) = conflict {
        let saved = disk.get_json(ROOTS);
        let live = saved["sources"].as_object().unwrap().keys().find(|k| k.starts_with("live-")).unwrap();
        let writer = crate::persist::preview::Index::writer(disk.clone()).unwrap();
        writer.publish(None, None, live.replacen("live", source, 1), [other.path().to_path_buf()].into(), false, None).unwrap();
    }
    answer(&mock, "harness_folder_kind", json!({"kind":"worktree","branch":"main"}));
    let loads = crate::review::terminals::project_actions::created_tests::install_available_host(cx);
    let copy = tempfile::tempdir().unwrap();
    let repo = dir.path().to_path_buf();
    let worktree = copy.path().to_path_buf();
    mock.set_override("harness_journal", Some(Arc::new(move |params, _| {
        let task = &params["taskId"];
        let page = if task.is_string() && task != "desk-old" {
            json!([{"taskId":task,"kind":"task.created","seq":1,"tsMs":1,"payload":{"repo":repo,"worktree":worktree}}])
        } else { json!([]) };
        Box::pin(std::future::ready(Ok(page)))
    })));
    let id = store.update(cx, |s, cx| s.start_task(crate::store::NewTask {
        repo: Some(dir.path().display().to_string()), placement: Some(crate::harness::Placement::Worktree),
        engine: "codex".into(), consigne: "Essai".into(), ..Default::default()
    }, cx)).await.unwrap();
    cx.run_until_parked();
    assert_eq!(loads(), 1);
    let saved = crate::persist::preview::Index::read(&disk).unwrap().unwrap();
    assert!(saved.paths().any(|p| p == copy.path()));
    assert!(!store.read_with(cx, |s, _| s.preview.ready(s)));
    let mut page = creation_page(1, copy.path());
    page[0]["taskId"] = json!(id);
    page[0]["payload"]["repo"] = json!(dir.path());
    mock.set_override("harness_journal", Some(Arc::new(move |params, _| {
        let page = if params["taskId"] == "desk-old" {
            json!([{"taskId":"desk-old","kind":"task.created","seq":1,"tsMs":1,"payload":{"repo":"/depot","worktree":"/ancienne"}}])
        } else { page.clone() };
        Box::pin(std::future::ready(Ok(page)))
    })));
    cx.executor().advance_clock(std::time::Duration::from_millis(250));
    connection.await;
    cx.run_until_parked();
    if conflict.is_some() {
        cx.update(|cx| incomplete(cx, &settings));
        after_restart(cx, profile.path(), inert(other.path()), false).await;
    } else {
        cx.update(|cx| project_refused(cx, &settings.read(cx).engine));
        let index = crate::persist::preview::Index::read(&disk).unwrap().unwrap();
        assert!(index.paths().any(|p| p == copy.path()));
        assert!(index.paths().any(|p| p == Path::new("/ancienne")));
        // Une nouvelle fenêtre ne connaît pas les copies du panneau précédent.
        let _host = crate::review::terminals::project_actions::created_tests::install_available_host(cx);
        after_restart(cx, profile.path(), inert(copy.path()), false).await;
    }
}

#[gpui_kit::test]
async fn us79_moteur_p06_actions(cx: &mut gpui_kit::TestAppContext) {
    let profile = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (mock, store) = failed_journal(cx, &Storage::dir(profile.path())).await;
    let page = creation_page(1, dir.path());
    mock.set_override("harness_journal", Some(Arc::new(move |params, _| {
        Box::pin(std::future::ready(Ok(if params["kind"] == "task.created" { page.clone() } else { json!([]) })))
    })));
    let actions = cx.update(crate::review::actions::ReviewActions::global);
    actions.update(cx, |a, cx| a.load("desk-test-1", cx)).await;
    assert!(!store.read_with(cx, |s, _| s.preview.ready(s)));
    after_restart(cx, profile.path(), inert(dir.path()), false).await;
}

#[gpui_kit::test]
async fn us79_moteur_p06_delegation(cx: &mut gpui_kit::TestAppContext) {
    use crate::backlog::{DelegationChoice, DelegateOutcome};
    let profile = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (mock, store) = failed_journal(cx, &Storage::dir(profile.path())).await;
    let local = store.update(cx, |s, cx| s.add_backlog_task("/depot", "Essai", "", cx)).unwrap();
    let preview = store.update(cx, |s, cx| s.prepare_delegation(&local, Some("claude".into()), cx)).await.unwrap();
    mock.set_override("harness_start", Some(Arc::new(|_, _| Box::pin(async { Err("termorcharness n'a pas répondu à harness_start".into()) }))));
    assert!(matches!(store.update(cx, |s, cx| s.confirm_delegation(preview, DelegationChoice::default(), cx)).await, DelegateOutcome::Uncertain(_)));
    let mut page = creation_page(1, dir.path());
    page[0]["taskId"] = mock.calls_to("harness_start")[0]["taskId"].clone();
    page[0]["payload"]["engine"] = json!("claude");
    answer(&mock, "harness_journal", page);
    answer(&mock, "harness_sessions", json!([]));
    assert_eq!(store.update(cx, |s, cx| s.verify_delegation(&local, cx)).await, Ok(true));
    after_restart(cx, profile.path(), inert(dir.path()), false).await;
}

#[gpui_kit::test]
async fn us79_moteur_p06_journal_secondaire(cx: &mut gpui_kit::TestAppContext) {
    use crate::settings::{journal::JournalPages, journal_turns::JOURNAL_FILL};
    let profile = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let disk = Storage::dir(profile.path());
    let (mock, store) = failed_journal(cx, &disk).await;
    let guard = disk.guard(ROOTS).unwrap().unwrap();
    let page = creation_page(1, dir.path());
    let (failure, wait) = futures::channel::oneshot::channel();
    let pending = parking_lot::Mutex::new(Some(wait));
    mock.set_override("harness_journal", Some(Arc::new(move |params, _| {
        if params["beforeSeq"].is_number() {
            let wait = pending.lock().take().unwrap();
            Box::pin(async move { wait.await.unwrap(); Err("coupure".into()) })
        } else {
            Box::pin(std::future::ready(Ok(page.clone())))
        }
    })));
    let journal = cx.update(|cx| cx.new(|cx| JournalPages::with_fill(Default::default(), Some(JOURNAL_FILL), cx)));
    cx.run_until_parked();
    assert!(store.read_with(cx, |s, _| s.preview.extra.values().any(|paths| paths.contains(dir.path()))));
    drop(guard);
    failure.send(()).unwrap();
    cx.run_until_parked();
    assert!(journal.read_with(cx, |j, _| j.older_error.is_some()));
    after_restart(cx, profile.path(), inert(dir.path()), false).await;
}

#[gpui_kit::test]
async fn us79_moteur_p06_bash_liste_en_panne(cx: &mut gpui_kit::TestAppContext) {
    let profile = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let mock = profile_mock("/bash");
    let (store, _) = startup(cx, &mock, Storage::dir(profile.path()), Source::Profile);
    local_client(cx, &mock);
    answer(&mock, "harness_status", json!({"rpcProtocol":4,"version":"orcharness-bash 0.2.0","available":true,"dataDir":"/bash"}));
    answer(&mock, "harness_methods", json!(["harness_trusted_projects","harness_project_trust"]));
    answer(&mock, crate::harness::inser_methods::TRUST_STATUS,
        json!({"rpcProtocol":4,"version":"orcharness-kernel 0.6.1","available":true,"dataDir":"/profil-a"}));
    mock.set_override("harness_trusted_projects", Some(Arc::new(|_, _| Box::pin(async { Err("panne".into()) }))));
    store.update(cx, |s, cx| s.connect(cx)).await;
    assert!(store.read_with(cx, |s, _| s.is_bash() && !s.preview.ready(s)));
    let folder = dir.path().to_str().unwrap();
    answer(&mock, "harness_project_trust", json!({"project":folder,"state":"trusted","present":true}));
    assert!(store.update(cx, |s, cx| s.read_project_trust(folder, cx)).await.is_some());
    after_restart(cx, profile.path(), inert(dir.path()), false).await;
}

#[gpui_kit::test]
async fn us79_moteur_p06_regression_anonyme(cx: &mut gpui_kit::TestAppContext) {
    let mock = profile_mock("/profil-a");
    let profile = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let disk = Storage::dir(profile.path());
    HarnessClient::new(mock.clone()).call("harness_start", json!({"taskId":"desk-snapshot","consigne":"Essai",
        "repo":dir.path(),"engine":"codex","placement":"worktree","permissionMode":"auto"})).await.unwrap();
    let (store, _) = startup(cx, &mock, disk.clone(), Source::Profile);
    local_client(cx, &mock);
    mock.set_override("harness_status", Some(Arc::new(|_, _| Box::pin(std::future::pending()))));
    let connection = store.update(cx, |s, cx| s.connect(cx));
    cx.run_until_parked();
    let initial = disk.get_json(ROOTS);
    let sources = initial["sources"].as_object().unwrap();
    assert_eq!(sources.len(), 1);
    assert!(sources.keys().next().unwrap().starts_with("pending-"));
    drop(connection);
    drop(store);
    let path = inert(dir.path());
    let other = profile_mock("/profil-b");
    let (store, settings) = startup(cx, &other, disk.clone(), Source::Command(Ok(path.clone())));
    store.update(cx, |s, cx| s.connect(cx)).await;
    cx.update(|cx| project_refused(cx, &settings.read(cx).engine));
    let saved = disk.get_json(ROOTS);
    let token = sources.keys().next().unwrap();
    let mut restored = saved.clone();
    restored["sources"][token]["paths"] = json!([]);
    disk.set_private_durable(ROOTS, &restored).unwrap();
    store.update(cx, |s, cx| { s.disconnect(cx); s.connect(cx) }).await;
    cx.update(|cx| incomplete(cx, &settings));
    assert_eq!(disk.get_json(ROOTS), restored);
    disk.set_private_durable(ROOTS, &saved).unwrap();
    store.update(cx, |s, cx| { s.disconnect(cx); s.connect(cx) }).await;
    cx.update(|cx| project_refused(cx, &settings.read(cx).engine));
    after_restart(cx, profile.path(), path, true).await;
}

#[gpui_kit::test]
async fn us79_moteur_p06_catalogue_identique_et_retrait(cx: &mut gpui_kit::TestAppContext) {
    use crate::catalog::{PROJECTS_KEY, is_archived};
    let mock = profile_mock("/profil-a");
    let profile = tempfile::tempdir().unwrap();
    let disk = Storage::dir(profile.path());
    let (store, _) = startup(cx, &mock, disk.clone(), Source::Profile);
    store.update(cx, |s, cx| s.connect(cx)).await;
    store.update(cx, |s, cx| s.try_add_project("/atelier", cx)).unwrap();
    let original = disk.get(PROJECTS_KEY).unwrap();
    let id = store.update(cx, |s, cx| s.start_task(crate::store::NewTask {
        repo: Some("/hors-liste".into()), engine: "codex".into(), consigne: "Essai".into(), ..Default::default()
    }, cx)).await.unwrap();
    for bad in ["{", r#"["/autre"]"#] {
        disk.set(PROJECTS_KEY, bad).unwrap();
        store.update(cx, |s, cx| s.remove_project("/hors-liste", std::slice::from_ref(&id), cx));
        assert!(!store.read_with(cx, |s, _| is_archived(&s.catalog, &id)));
        assert!(store.update(cx, |s, cx| s.try_add_project("/atelier", cx)).is_err());
        assert_eq!(disk.get(PROJECTS_KEY).as_deref(), Some(bad));
    }
    disk.set(PROJECTS_KEY, &original).unwrap();
    let guard = disk.guard(PROJECTS_KEY).unwrap().unwrap();
    assert!(store.update(cx, |s, cx| s.try_add_project("/atelier", cx)).is_err());
    drop(guard);
    store.update(cx, |s, cx| s.try_add_project("/atelier", cx)).unwrap();
    store.update(cx, |s, cx| s.remove_project("/hors-liste", std::slice::from_ref(&id), cx));
    assert!(store.read_with(cx, |s, _| is_archived(&s.catalog, &id)));
}

#[gpui_kit::test]
async fn us79_moteur_p06_ancien_profil_sans_index(cx: &mut gpui_kit::TestAppContext) {
    use crate::catalog::PROJECTS_KEY;
    let profile = tempfile::tempdir().unwrap();
    let disk = Storage::dir(profile.path());
    let dir = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let a = inert(dir.path());
    let b = inert(other.path());
    let excluded = inert(project.path());
    disk.set_json(PROJECTS_KEY, &json!([project.path()])).unwrap();
    disk.set("inser.agents.screen", "intact").unwrap();
    let mock = profile_mock("/profil-a");
    let (_, settings) = startup(cx, &mock, disk.clone(), Source::Profile);
    settings.update(cx, |s, cx| {
        s.save(Some(&a), cx).unwrap();
        let saved = disk.get(KEY);
        assert!(saved.is_some() && s.awaiting_profile());
        assert!(s.save(Some(Path::new("relatif")), cx).is_err());
        assert!(s.save(Some(&excluded), cx).is_err());
        assert_eq!(disk.get(KEY), saved);
        s.save(Some(&b), cx).unwrap();
        assert_eq!(s.path(), Some(b.as_path()));
    });
    assert!(disk.get(ROOTS).is_none());
    let (store, settings) = startup(cx, &mock, Storage::dir(profile.path()), Source::Profile);
    cx.update(|cx| incomplete(cx, &settings));
    answer(&mock, "harness_trusted_projects", json!([{"project":other.path(),"state":"trusted","present":true}]));
    store.update(cx, |s, cx| s.connect(cx)).await;
    cx.update(|cx| project_refused(cx, &settings.read(cx).engine));
    answer(&mock, "harness_trusted_projects", json!([]));
    store.update(cx, |s, cx| s.load_trust(true, cx)).await;
    settings.read_with(cx, |s, _| {
        assert_eq!(s.path(), Some(b.as_path()));
        s.engine.check().unwrap();
    });
    assert_eq!(disk.get_json(PROJECTS_KEY), json!([project.path()]));
    assert_eq!(disk.get("inser.agents.screen").as_deref(), Some("intact"));
}

#[gpui_kit::test]
async fn us79_moteur_restauration_revision_anterieure(cx: &mut gpui_kit::TestAppContext) {
    let profile = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let disk = Storage::dir(profile.path());
    let mock = profile_mock("/profil-a");
    let path = inert(dir.path());
    let (store, settings) = startup(cx, &mock, disk.clone(), Source::Command(Ok(path.clone())));
    store.update(cx, |s, cx| s.connect(cx)).await;
    let initial = disk.get_json(ROOTS);
    let page = creation_page(1, dir.path());
    mock.set_override("harness_journal", Some(Arc::new(move |params, _| {
        Box::pin(std::future::ready(Ok(if params["beforeSeq"].is_null() { page.clone() } else { json!([]) })))
    })));
    store.update(cx, |s, cx| { s.disconnect(cx); s.connect(cx) }).await;
    cx.update(|cx| project_refused(cx, &settings.read(cx).engine));
    let saved = disk.get_json(ROOTS);
    disk.set_private_durable(ROOTS, &initial).unwrap();
    cx.update(|cx| set_harness_client(cx, Some(HarnessClient::new(profile_mock("/profil-b")))));
    store.update(cx, |s, cx| { s.disconnect(cx); s.connect(cx) }).await;
    cx.update(|cx| incomplete(cx, &settings));
    assert_eq!(disk.get_json(ROOTS), initial);
    disk.set_private_durable(ROOTS, &saved).unwrap();
    store.update(cx, |s, cx| { s.disconnect(cx); s.connect(cx) }).await;
    cx.update(|cx| project_refused(cx, &settings.read(cx).engine));
    after_restart(cx, profile.path(), path, false).await;
}

#[gpui_kit::test]
async fn us79_moteur_bash_approbation_pendant_relecture(cx: &mut gpui_kit::TestAppContext) {
    let profile = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().to_str().unwrap();
    let disk = Storage::dir(profile.path());
    let mock = profile_mock("/bash");
    let path = inert(dir.path());
    let (store, settings) = startup(cx, &mock, disk.clone(), Source::Command(Ok(path.clone())));
    local_client(cx, &mock);
    answer(&mock, "harness_status", json!({"rpcProtocol":4,"version":"orcharness-bash 0.2.0","available":true,"dataDir":"/bash"}));
    answer(&mock, "harness_methods", json!(["harness_trusted_projects","harness_trust_project","harness_distrust_project","harness_journal"]));
    answer(&mock, crate::harness::inser_methods::TRUST_STATUS,
        json!({"rpcProtocol":4,"version":"orcharness-kernel 0.6.1","available":true,"dataDir":"/profil-a"}));
    let changed = json!([{"project":folder,"state":"changed","present":true}]);
    answer(&mock, "harness_trusted_projects", changed.clone());
    store.update(cx, |s, cx| s.connect(cx)).await;
    store.update(cx, |s, cx| s.load_trust(true, cx)).await;
    assert!(store.read_with(cx, |s, _| s.trust.projects.is_some()));
    let status = crate::harness::inser_methods::TRUST_STATUS;
    answer(&mock, status, Value::Null);
    answer(&mock, "harness_trusted_projects", json!([]));
    store.update(cx, |s, cx| s.load_trust(true, cx)).await;
    assert!(!store.update(cx, |s, cx| s.trust_project(folder, vec![], cx)).await);
    assert!(mock.calls_to("harness_trust_project").is_empty());
    assert!(store.read_with(cx, |s, _| s.trust.action_error.is_some() && s.trust.op.is_none()));
    answer(&mock, status, json!({"rpcProtocol":4,"version":"orcharness-kernel 0.6.1","available":true,"dataDir":"/profil-a"}));
    answer(&mock, "harness_trusted_projects", changed.clone());
    store.update(cx, |s, cx| s.load_trust(true, cx)).await;
    let send = delayed(&mock, "harness_trusted_projects");
    let reload = store.update(cx, |s, cx| s.load_trust(true, cx));
    cx.run_until_parked();
    let trusted = json!({"project":folder,"state":"trusted","present":true});
    answer(&mock, "harness_trust_project", trusted.clone());
    answer(&mock, "harness_trusted_projects", json!([trusted]));
    let approve = store.update(cx, |s, cx| s.trust_project(folder, vec![], cx));
    cx.run_until_parked();
    let early = mock.calls_to("harness_trust_project").len();
    send.send(changed).unwrap();
    reload.await;
    assert!(approve.await);
    cx.update(|cx| project_refused(cx, &settings.read(cx).engine));
    answer(&mock, "harness_distrust_project", json!(true));
    answer(&mock, "harness_trusted_projects", json!([]));
    assert!(store.update(cx, |s, cx| s.distrust_project(folder, cx)).await);
    settings.read_with(cx, |s, _| s.engine.check()).expect("révocation confirmée");
    assert_eq!(early, 0);
    assert_eq!(mock.calls_to("harness_trust_project").len(), 1);
    let other = profile_mock("/profil-b");
    let (store, settings) = startup(cx, &other, disk, Source::Command(Ok(path)));
    store.update(cx, |s, cx| s.connect(cx)).await;
    settings.read_with(cx, |s, _| s.engine.check()).unwrap();
}

#[gpui_kit::test]
async fn us79_moteur_chat_plan_pendant_inventaire(cx: &mut gpui_kit::TestAppContext) {
    use crate::review::side::{SideChats, last_side_chat_in};
    let profile = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let copy = tempfile::tempdir().unwrap();
    let mock = MockHarness::new(MockOptions { plan_decision: true, ..MockOptions::instant() });
    HarnessClient::new(mock.clone()).call("harness_start", json!({"taskId":"desk-old","consigne":"Essai",
        "repo":dir.path(),"engine":"codex","placement":"worktree","permissionMode":"auto"})).await.unwrap();
    HarnessClient::new(mock.clone()).call("harness_start", json!({"taskId":"desk-local","consigne":"Sur place",
        "repo":copy.path(),"engine":"codex","placement":"folder","permissionMode":"auto"})).await.unwrap();
    answer(&mock, "harness_status", json!({"available":true,"version":"1","dataDir":"/profil-a","rpcProtocol":4,"planDecisionProtocol":1}));
    answer(&mock, "harness_methods", json!(["harness_journal","harness_sessions","harness_trusted_projects","harness_plan_decide"]));
    answer(&mock, "harness_sessions", json!([{"taskId":"desk-old","archived":false,"createdAtMs":1,"updatedAtMs":2}]));
    answer(&mock, "harness_folder_kind", json!({"kind":"worktree","branch":"main"}));
    // Seule l'ancienne copie retarde l'inventaire, quel que soit l'ordre des sessions.
    let available = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let old = available.clone();
    let repo = dir.path().to_path_buf();
    let worktree = copy.path().to_path_buf();
    mock.set_override("harness_journal", Some(Arc::new(move |params, _| {
        let task = &params["taskId"];
        let page = if task == "desk-old" && params["kind"] == "task.created" && old.load(std::sync::atomic::Ordering::Relaxed) {
            json!([{"taskId":task,"kind":"task.created","seq":1,"tsMs":1,"payload":{"repo":repo,"worktree":"/ancienne"}}])
        } else if task.is_string() && task != "desk-old" {
            json!([{"taskId":task,"kind":"task.created","seq":2,"tsMs":2,"payload":{"repo":worktree,"worktree":worktree,"inPlace":true}}])
        } else { json!([]) };
        Box::pin(std::future::ready(Ok(page)))
    })));
    let (store, settings) = startup(cx, &mock, Storage::dir(profile.path()), Source::Command(Ok(inert(dir.path()))));
    let connection = store.update(cx, |s, cx| s.connect(cx));
    cx.run_until_parked();
    assert!(store.read_with(cx, |s, _| s.plan_decision_offered()));
    assert!(mock.calls_to("harness_journal").iter().any(|p| p["taskId"] == "desk-old" && p["kind"] == "task.created"));

    // Le plan retrouve le dossier du chat avant le prochain essai sur l'ancienne création.
    available.store(true, std::sync::atomic::Ordering::Relaxed);
    let chats = cx.update(SideChats::global);
    let starts = mock.calls_to("harness_start").len();
    assert!(!chats.update(cx, |c, cx| c.ask("desk-old", "Pourquoi ce choix ?", cx)).await);
    assert_eq!(mock.calls_to("harness_start").len(), starts, "pas de chat dans une copie sans preuve");
    assert!(chats.read_with(cx, |c, _| c.draft("desk-old") == "Pourquoi ce choix ?"));
    assert!(chats.update(cx, |c, cx| c.ask("desk-local", "Peux-tu relire ?", cx)).await);
    cx.run_until_parked();
    let id = store.read_with(cx, |s, _| last_side_chat_in(s, "desk-local")).unwrap();
    let calls = mock.calls_to("harness_start");
    assert_eq!(calls.len(), starts + 1);
    assert_eq!(calls[starts]["placement"], "folder");
    assert_eq!(calls[starts]["permissionMode"], "plan");
    assert_eq!(calls[starts]["repo"], json!(copy.path()));
    assert!(mock.calls_to("harness_journal").iter().any(|p| p["taskId"] == id
        && p["kinds"].as_array().is_some_and(|k| k.iter().any(|k| k == "plan.proposed"))));
    assert!(!store.read_with(cx, |s, _| s.preview.ready(s)));

    cx.executor().advance_clock(std::time::Duration::from_millis(250));
    connection.await;
    cx.run_until_parked();
    cx.update(|cx| project_refused(cx, &settings.read(cx).engine));
    let index = crate::persist::preview::Index::read(&Storage::dir(profile.path())).unwrap().unwrap();
    assert!(index.paths().any(|p| p == copy.path()));
    assert!(index.paths().any(|p| p == Path::new("/ancienne")));
}
