//! T096 · US19 sur le harness simulé : deux chemins identiques, une racine dupliquée, un dossier
//! direct, un hôte incompatible, et le mono-dépôt inchangé. Dossiers synthétiques dans des
//! répertoires temporaires neufs ; aucun dépôt réel, aucune action Git.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use super::*;
use crate::new_session::FolderState;
use crate::new_session::roots::*;

struct Lab {
    _tmp: tempfile::TempDir,
    root: PathBuf,
}

impl Lab {
    fn new() -> Self {
        let tmp = tempfile::tempdir().expect("dossier temporaire");
        let root = tmp.path().canonicalize().unwrap();
        for repo in ["api", "client"] {
            fs::create_dir_all(root.join(repo).join(".git")).unwrap();
            fs::create_dir_all(root.join(repo).join("src")).unwrap();
            fs::write(root.join(repo).join("src/index.rs"), "pub fn version() -> u32 { 1 }\n").unwrap();
        }
        Self { _tmp: tmp, root }
    }

    fn path(&self, rel: &str) -> String {
        self.root.join(rel).to_string_lossy().into_owned()
    }
}

/// Ce que l'hôte connecté dit réellement de chaque dossier (`harness_folder_kind`).
async fn host_candidate(store: &Entity<AgentsStore>, cx: &mut TestAppContext, path: &str) -> RootCandidate {
    let read = cx.update(|cx| harness_client(cx).folder_kind(path.to_string()));
    settle(store, cx);
    let view = match read.await {
        Ok(kind) => FolderState::Ready(kind),
        Err(e) => FolderState::Error(e),
    };
    RootCandidate { requested: path.into(), probe: local_probe(path), host_view: Some(view) }
}

async fn status(store: &Entity<AgentsStore>, cx: &mut TestAppContext) -> HarnessStatus {
    let read = cx.update(|cx| harness_client(cx).harness_status());
    settle(store, cx);
    read.await.expect("statut")
}

/// L'hôte d'essai annonce `extraDirectoriesProtocol` comme les Kernels RPC 4, sur le statut réel du mock.
fn announce_extra_directories(m: &MockHarness, version: u32) {
    let f: Override = Arc::new(move |params, mock| {
        let real = mock.real_call("harness_status", params);
        Box::pin(async move {
            let mut status = real.await?;
            status["rpcProtocol"] = json!(4);
            status["extraDirectoriesProtocol"] = json!(version);
            Ok(status)
        })
    });
    m.set_override("harness_status", Some(f));
}

#[gpui_kit::test]
async fn session_roots_mock_sans_annonce_refuse_le_depart_multi_depot(cx: &mut TestAppContext) {
    let lab = Lab::new();
    let s = fresh(cx);
    connected(&s, cx).await;
    let negotiation = status(&s, cx).await.extra_directories();
    assert_ne!(negotiation, ExtraDirectories::Negotiated, "le mock n'annonce pas les dossiers supplémentaires");
    let primary = host_candidate(&s, cx, &lab.path("api")).await;
    let client = host_candidate(&s, cx, &lab.path("client")).await;
    let plan = plan_roots(RootHost::Local, &primary, &[client]);
    let StartGate::Refused(why) = plan.gate(negotiation, RootAttribution::Proven, &plan.direct_keys()) else { panic!("refus attendu") };
    assert!(matches!(why[0], GateRefusal::NotNegotiated(_)), "{why:?}");
}

#[gpui_kit::test]
async fn session_roots_mono_depot_demarre_comme_avant(cx: &mut TestAppContext) {
    let s = fresh(cx);
    connected(&s, cx).await;
    mock(cx).clear_calls();
    let id = new_task(&s, cx).await;
    let calls = mock(cx).calls_to("harness_start");
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["taskId"], json!(id));
    assert!(calls[0].get("extraDirectories").is_none(), "un seul dépôt : aucun champ nouveau sur le fil");
}

#[gpui_kit::test]
async fn session_roots_annonce_negociee_sans_attribution_refuse_puis_double_qualifie(cx: &mut TestAppContext) {
    let lab = Lab::new();
    let s = fresh(cx);
    connected(&s, cx).await;
    let m = mock(cx);
    announce_extra_directories(&m, 2);
    assert_eq!(status(&s, cx).await.extra_directories(), ExtraDirectories::OtherVersion(2));
    announce_extra_directories(&m, 1);
    let st = status(&s, cx).await;
    assert_eq!(st.extra_directories(), ExtraDirectories::Negotiated);
    let primary = host_candidate(&s, cx, &lab.path("api")).await;
    let client = host_candidate(&s, cx, &lab.path("client")).await;
    let plan = plan_roots(RootHost::Local, &primary, &[client]);
    // Deux chemins relatifs identiques, deux racines distinctes, toutes deux retenues.
    assert!(plan.lines.iter().all(|l| l.state == RootState::Retained), "{:?}", plan.lines);
    assert_ne!(plan.lines[0].identity.as_ref().unwrap().key(), plan.lines[1].identity.as_ref().unwrap().key());
    // Contrat actuel : aucune identité de racine dans les résultats, départ refusé (écart H).
    let attribution = RootAttribution::of(&st);
    assert_eq!(plan.gate(st.extra_directories(), attribution, &plan.direct_keys()), StartGate::Refused(vec![GateRefusal::AttributionUnproven]));
    // Hôte d'essai qualifié : la liste envoyée est celle retenue, en chemins absolus vérifiés.
    let gate = plan.gate(st.extra_directories(), RootAttribution::Proven, &plan.direct_keys());
    let call = StartCall {
        consigne: "Aligne le client sur l'API.".into(),
        attachments: vec![],
        model: None,
        effort: None,
        fast: None,
        task_id: crate::harness::fresh_task_id(),
        repo: lab.path("api"),
        engine: "claude".into(),
        account: None,
        instance: None,
        placement: Placement::Folder,
        permission_mode: PermissionMode::Auto,
        workers: None,
        system: None,
        system_digest: None,
        origin: None,
        attended: None,
    };
    let params = serde_json::to_value(gate.start(call).expect("départ qualifié")).unwrap();
    m.clear_calls();
    let started = cx.update(|cx| harness_client(cx).call("harness_start", params.clone()));
    settle(&s, cx);
    let view: TaskView = serde_json::from_value(started.await.expect("démarrée")).unwrap();
    assert_eq!(m.calls_to("harness_start")[0]["extraDirectories"], json!([lab.path("client")]));
    // La réponse ne nomme que le principal : un tableau de chemins accepté ne qualifie aucune racine.
    assert_eq!(view.repo.replace('\\', "/").trim_end_matches('/'), lab.path("api"));
    assert!(serde_json::to_value(&view).unwrap().get("extraDirectories").is_none());
}

#[gpui_kit::test]
async fn session_roots_doublon_direct_absent_et_hote_incompatible(cx: &mut TestAppContext) {
    let lab = Lab::new();
    let s = fresh(cx);
    connected(&s, cx).await;
    announce_extra_directories(&mock(cx), 1);
    let negotiation = status(&s, cx).await.extra_directories();
    let primary = host_candidate(&s, cx, &lab.path("api")).await;
    // Doublon : le même dossier deux fois, écrit autrement.
    let twice = host_candidate(&s, cx, &format!("{}/", lab.path("client"))).await;
    let client = host_candidate(&s, cx, &lab.path("client")).await;
    let plan = plan_roots(RootHost::Local, &primary, &[client.clone(), twice]);
    assert_eq!(plan.lines[2].state, RootState::Duplicate { of: 1 });
    assert_eq!(plan.extra_directories(), vec![lab.path("client")]);
    // Dossier direct : l'accès réel est montré, aucun départ sans accord sur cette liste exacte.
    assert_eq!(plan.lines[1].access, Some(RootAccess::Direct));
    assert_eq!(plan.gate(negotiation, RootAttribution::Proven, &[]), StartGate::Refused(vec![GateRefusal::DirectAccessUnconfirmed]));
    let stale = vec![RootKey::local(&lab.path("autre"))];
    assert_eq!(plan.gate(negotiation, RootAttribution::Proven, &stale), StartGate::Refused(vec![GateRefusal::DirectAccessUnconfirmed]));
    // L'hôte simulé dit « absent » : refus, même si une sonde locale ne voit rien.
    let absent = host_candidate(&s, cx, &lab.path("absent")).await;
    let missing = plan_roots(RootHost::Local, &primary, &[absent]);
    assert_eq!(missing.lines[1].state, RootState::Missing);
    // Hôte incompatible : la session part sur un hôte distant, les dossiers sont d'ici.
    let remote = plan_roots(RootHost::Remote, &primary, &[client]);
    let StartGate::Refused(why) = remote.gate(negotiation, RootAttribution::Proven, &remote.direct_keys()) else { panic!() };
    assert!(why.iter().any(|r| matches!(r, GateRefusal::Root { state: RootState::OtherHost, .. })), "{why:?}");
}
