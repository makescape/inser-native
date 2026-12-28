//! US19 · racines d'une session : négociation, plan, garde de départ, revue par racine.
//! Dossiers synthétiques dans des répertoires temporaires neufs, aucun dépôt réel.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::double::SyntheticHost;
use super::review::*;
use super::*;
use crate::harness::{
    AnswerDecision, Changes, ChangesState, ExtraDirectories, FolderKind, FolderReason, HarnessStatus, Placement, PermissionMode,
    PublishCall, Scope, StartCall, StartWithRoots,
};

/// Deux dépôts synthétiques qui contiennent chacun `src/index.rs`, plus un dossier libre.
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
        fs::create_dir_all(root.join("notes")).unwrap();
        Self { _tmp: tmp, root }
    }

    fn path(&self, rel: &str) -> String {
        self.root.join(rel).to_string_lossy().into_owned()
    }

    fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.root.join(rel)).unwrap()
    }
}

fn worktree() -> FolderState {
    FolderState::Ready(FolderKind { kind: Placement::Worktree, branch: Some("main".into()), reason: None, worker_worktree: None, worktree_refused: None })
}

fn plain() -> FolderState {
    FolderState::Ready(FolderKind { kind: Placement::Folder, branch: None, reason: Some(FolderReason::NoRepository), worker_worktree: None, worktree_refused: None })
}

fn candidate(path: &str, host_view: FolderState) -> RootCandidate {
    RootCandidate { requested: path.into(), probe: local_probe(path), host_view: Some(host_view) }
}

fn negotiated() -> HarnessStatus {
    serde_json::from_value(json!({ "available": true, "rpcProtocol": 4, "version": "orcharness 0.68.0", "extraDirectoriesProtocol": 1 }))
        .unwrap()
}

fn start_call(repo: &str) -> StartCall {
    StartCall {
        consigne: "Aligne le client sur l'API.".into(),
        attachments: vec![],
        model: None,
        effort: None,
        fast: None,
        task_id: "desk-1-abcdef".into(),
        repo: repo.into(),
        engine: "claude".into(),
        account: None,
        instance: None,
        placement: Placement::Worktree,
        permission_mode: PermissionMode::Auto,
        workers: None,
        system: None,
        system_digest: None,
        origin: None,
        attended: None,
    }
}

// ---------- négociation (contrat RPC 4) ----------

#[test]
fn session_roots_negociation_exige_extra_directories_protocol_1() {
    assert_eq!(negotiated().extra_directories(), ExtraDirectories::Negotiated);
    let status = |v: Value| serde_json::from_value::<HarnessStatus>(v).unwrap().extra_directories();
    // Annonce absente : un tableau de chemins serait ignoré sans rien dire.
    assert_eq!(status(json!({ "available": true, "rpcProtocol": 4 })), ExtraDirectories::NotAnnounced);
    assert_eq!(status(json!({ "available": true, "rpcProtocol": 4, "extraDirectoriesProtocol": 2 })), ExtraDirectories::OtherVersion(2));
    assert_eq!(status(json!({ "available": true, "rpcProtocol": 2, "extraDirectoriesProtocol": 1 })), ExtraDirectories::OtherRpc(Some(2)));
    assert_eq!(status(json!({ "available": false, "rpcProtocol": 4, "extraDirectoriesProtocol": 1 })), ExtraDirectories::Unavailable);
    // Le statut se relit tel quel : la négociation n'invente aucun champ.
    let round: Value = serde_json::to_value(negotiated()).unwrap();
    assert_eq!(round["extraDirectoriesProtocol"], json!(1));
    // Le contrat actuel ne nomme la racine d'aucun résultat : rien ne la prouve.
    assert_eq!(RootAttribution::of(&negotiated()), RootAttribution::Unproven);
}

#[test]
fn session_roots_mono_depot_garde_la_forme_actuelle_de_harness_start() {
    let lab = Lab::new();
    let call = start_call(&lab.path("api"));
    let plan = plan_roots(RootHost::Local, &candidate(&lab.path("api"), worktree()), &[]);
    // Sans dossier supplémentaire : ni négociation, ni attribution, ni accord requis.
    let gate = plan.gate(ExtraDirectories::NotAnnounced, RootAttribution::Unproven, &[]);
    assert_eq!(gate, StartGate::Mono);
    let wire = serde_json::to_value(gate.start(call.clone()).unwrap()).unwrap();
    assert_eq!(wire, serde_json::to_value(&call).unwrap(), "un seul dépôt : paramètres identiques");
    assert!(wire.get("extraDirectories").is_none());
    // L'ancienne forme se relit dans la nouvelle, sans champ obligatoire.
    let back: StartWithRoots = serde_json::from_value(serde_json::to_value(&call).unwrap()).unwrap();
    assert!(back.extra_directories.is_empty() && back.start == call);
}

// ---------- plan : chemins identiques, doublon, accès direct, hôte ----------

#[cfg(unix)]
#[test]
fn dev_ins_267_le_chemin_canonique_ne_designe_jamais_un_homonyme_utf8() {
    use std::os::unix::ffi::OsStrExt as _;

    // Un sélecteur peut rapporter un alias UTF-8 dont la cible ne l'est pas.
    // Tester le résultat de la résolution sans créer un nom interdit par APFS.
    let target = Path::new(std::ffi::OsStr::from_bytes(b"/projets/api\xff"));
    let other = Path::new("/projets/api�");
    assert_eq!(wire_path(target), Err(ProbeError::Unreadable));
    assert_eq!(wire_path(other).as_deref(), Ok("/projets/api�"));
}

#[test]
fn session_roots_deux_depots_meme_chemin_relatif_restent_distincts() {
    let lab = Lab::new();
    let plan = plan_roots(RootHost::Local, &candidate(&lab.path("api"), worktree()), &[candidate(&lab.path("client"), worktree())]);
    assert_eq!(plan.lines.len(), 2);
    assert!(plan.lines.iter().all(|l| l.state == RootState::Retained), "{:?}", plan.lines);
    let (api, client) = (plan.lines[0].identity.clone().unwrap(), plan.lines[1].identity.clone().unwrap());
    assert_ne!(api.key(), client.key());
    assert_eq!(plan.lines[0].role, RootRole::Primary);
    assert_eq!(plan.lines[0].access, Some(RootAccess::Isolated { from: Some("main".into()) }));
    // La sélection ne crée aucune isolation : le dossier supplémentaire reste en accès direct,
    // même si l'hôte y verrait un worktree possible.
    assert_eq!(plan.lines[1].role, RootRole::Extra);
    assert_eq!(plan.lines[1].access, Some(RootAccess::Direct));
    assert_eq!(plan.lines[1].git, Some(GitDestination::FolderCheckout));
    assert_eq!(plan.extra_directories(), vec![client.canonical.clone()]);
    assert!(Path::new(&plan.extra_directories()[0]).is_absolute());
    // Libellés FR / EN de l'accès réel.
    assert!(plan.lines[1].access_text().contains("Direct access"), "{}", plan.lines[1].access_text());
}

#[cfg(unix)]
#[test]
fn session_roots_alias_et_doublon_elimines() {
    let lab = Lab::new();
    std::os::unix::fs::symlink(lab.root.join("api"), lab.root.join("api-alias")).unwrap();
    let plan = plan_roots(
        RootHost::Local,
        &candidate(&lab.path("api"), worktree()),
        &[candidate(&lab.path("api-alias"), worktree()), candidate(&lab.path("client"), plain()), candidate(&lab.path("client/"), plain())],
    );
    assert_eq!(plan.lines[1].state, RootState::Duplicate { of: 0 }, "l'alias de l'API est le principal");
    assert_eq!(plan.lines[3].state, RootState::Duplicate { of: 2 });
    assert_eq!(plan.extra_directories(), vec![lab.path("client")], "doublons retirés de la liste envoyée");
    assert!(plan.lines[1].state_text(&plan).contains("api"));
    // Tous les supplémentaires en doublon : la session redevient mono-dépôt.
    let only_alias = plan_roots(RootHost::Local, &candidate(&lab.path("api"), worktree()), &[candidate(&lab.path("api-alias"), worktree())]);
    assert_eq!(only_alias.gate(ExtraDirectories::NotAnnounced, RootAttribution::Unproven, &[]), StartGate::Mono);
}

#[test]
fn session_roots_imbrique_meme_depot_absent_et_autre_hote_refuses() {
    let lab = Lab::new();
    fs::create_dir_all(lab.root.join("api/docs")).unwrap();
    let primary = candidate(&lab.path("api"), worktree());
    let nested = plan_roots(RootHost::Local, &primary, &[candidate(&lab.path("api/src"), plain())]);
    assert_eq!(nested.lines[1].state, RootState::Nested { with: 0 });
    let parent = plan_roots(RootHost::Local, &candidate(&lab.path("api/src"), plain()), &[candidate(&lab.path("api"), worktree())]);
    assert_eq!(parent.lines[1].state, RootState::Nested { with: 0 });
    let absent = lab.path("absent-client");
    let missing = plan_roots(RootHost::Local, &primary, &[RootCandidate { requested: absent.clone(), probe: local_probe(&absent), host_view: None }]);
    assert_eq!(missing.lines[1].state, RootState::Missing);
    let relative = plan_roots(RootHost::Local, &primary, &[RootCandidate { requested: "client".into(), probe: local_probe("client"), host_view: None }]);
    assert_eq!(relative.lines[1].state, RootState::NotAbsolute);
    // L'hôte dit le dossier introuvable : il prime sur la sonde locale.
    let gone = FolderState::Ready(FolderKind { kind: Placement::Folder, branch: None, reason: Some(FolderReason::Missing), worker_worktree: None, worktree_refused: None });
    let host_missing = plan_roots(RootHost::Local, &primary, &[candidate(&lab.path("client"), gone)]);
    assert_eq!(host_missing.lines[1].state, RootState::Missing);
    let host_error = plan_roots(RootHost::Local, &primary, &[candidate(&lab.path("client"), FolderState::Error("refus".into()))]);
    assert_eq!(host_error.lines[1].state, RootState::HostError("refus".into()));
    // Session sur un hôte distant : un dossier de cette machine n'en fait pas partie.
    let remote = plan_roots(RootHost::Remote, &primary, &[candidate(&lab.path("client"), plain())]);
    assert_eq!(remote.lines[0].state, RootState::OtherHost);
    assert_eq!(remote.lines[1].state, RootState::OtherHost);
    for plan in [&nested, &missing, &remote, &host_missing] {
        let StartGate::Refused(why) = plan.gate(ExtraDirectories::Negotiated, RootAttribution::Proven, &plan.direct_keys()) else {
            panic!("refus attendu : {:?}", plan.lines)
        };
        assert!(why.iter().any(|r| matches!(r, GateRefusal::Root { .. })), "{why:?}");
        assert!(why.iter().all(|r| !r.text(plan).is_empty()));
    }
    let loading = plan_roots(RootHost::Local, &primary, &[RootCandidate { requested: lab.path("client"), probe: local_probe(&lab.path("client")), host_view: None }]);
    assert_eq!(loading.lines[1].state, RootState::Checking);
}

#[test]
fn session_roots_garde_de_depart_sans_garanties_minimales() {
    let lab = Lab::new();
    let plan = plan_roots(RootHost::Local, &candidate(&lab.path("api"), worktree()), &[candidate(&lab.path("client"), plain())]);
    let refusals = |gate: StartGate| match gate {
        StartGate::Refused(why) => why,
        other => panic!("refus attendu : {other:?}"),
    };
    let not_announced = refusals(plan.gate(ExtraDirectories::NotAnnounced, RootAttribution::Proven, &plan.direct_keys()));
    assert!(matches!(not_announced[0], GateRefusal::NotNegotiated(ExtraDirectories::NotAnnounced)));
    // Contrat actuel : annonce présente mais aucun résultat qualifié par racine.
    let current = refusals(plan.gate(ExtraDirectories::Negotiated, RootAttribution::Unproven, &plan.direct_keys()));
    assert_eq!(current, vec![GateRefusal::AttributionUnproven]);
    assert!(current[0].text(&plan).contains("each folder"), "{}", current[0].text(&plan));
    // Accès direct non confirmé : aucun départ, l'accord se rattache à la liste exacte.
    let unconfirmed = refusals(plan.gate(ExtraDirectories::Negotiated, RootAttribution::Proven, &[]));
    assert_eq!(unconfirmed, vec![GateRefusal::DirectAccessUnconfirmed]);
    let gate = plan.gate(ExtraDirectories::Negotiated, RootAttribution::Proven, &plan.direct_keys());
    assert_eq!(gate, StartGate::Multi { extra_directories: vec![lab.path("client")] });
    let wire = serde_json::to_value(gate.start(start_call(&lab.path("api"))).unwrap()).unwrap();
    assert_eq!(wire["extraDirectories"], json!([lab.path("client")]));
    assert_eq!(wire["repo"], json!(lab.path("api")));
    assert!(plan.gate(ExtraDirectories::Negotiated, RootAttribution::Unproven, &[]).start(start_call("/x")).is_none());
}

#[test]
fn session_roots_controle_au_depart_detecte_un_changement() {
    let lab = Lab::new();
    let shown = plan_roots(RootHost::Local, &candidate(&lab.path("api"), worktree()), &[candidate(&lab.path("client"), plain())]);
    assert_eq!(shown.holds(&shown), None);
    // Le dossier est remplacé entre l'affichage et l'envoi : autre identité au même chemin.
    fs::rename(lab.root.join("client"), lab.root.join("client-old")).unwrap();
    fs::create_dir_all(lab.root.join("client")).unwrap();
    let now = plan_roots(RootHost::Local, &candidate(&lab.path("api"), worktree()), &[candidate(&lab.path("client"), plain())]);
    #[cfg(unix)]
    assert!(shown.holds(&now).unwrap().contains("client"));
    fs::remove_dir_all(lab.root.join("client")).unwrap();
    let gone = plan_roots(RootHost::Local, &candidate(&lab.path("api"), worktree()), &[candidate(&lab.path("client"), plain())]);
    assert!(shown.holds(&gone).is_some());
}

// ---------- revue par racine avec un hôte d'essai qualifié ----------

fn two_roots(lab: &Lab) -> (SessionRoots, RootKey, RootKey) {
    let plan = plan_roots(RootHost::Local, &candidate(&lab.path("api"), worktree()), &[candidate(&lab.path("client"), plain())]);
    let roots = plan.session_roots(RootAttribution::Proven).expect("racines retenues");
    let (api, client) = (roots.primary().key(), roots.extras()[0].key());
    (roots, api, client)
}

#[test]
fn session_roots_ac_19_1_approuver_seulement_le_premier() {
    let lab = Lab::new();
    let (roots, api, client) = two_roots(&lab);
    let mut host = SyntheticHost::new(&[(api.clone(), lab.root.join("api")), (client.clone(), lab.root.join("client"))]);
    let card_api = host.propose_write(&api, "src/index.rs", "pub fn version() -> u32 { 2 }\n");
    let card_client = host.propose_write(&client, "src/index.rs", "pub fn version() -> u32 { 3 }\n");
    // Deux diffs distincts pour le même chemin relatif.
    let index = index_review(&roots, None, &host.changes());
    assert!(index.neutralized.is_empty());
    let lane = |k: &RootKey| index.lanes.iter().find(|l| &l.key == k).unwrap().clone();
    assert_eq!(lane(&api).files[0].path, "src/index.rs");
    assert_eq!(lane(&client).files[0].path, "src/index.rs");
    assert_ne!(lane(&api).files[0].lines, lane(&client).files[0].lines);
    // La portée se réduit à cette carte : deux décisions indépendantes.
    assert_eq!(answer_scopes(&roots), &[Scope::Once]);
    let allow = card_answer(&roots, &card_api.card, Some(&card_api.root), AnswerDecision::Allow, Scope::Task).unwrap();
    assert_eq!(allow.scope, Scope::Once);
    let deny = card_answer(&roots, &card_client.card, Some(&card_client.root), AnswerDecision::Deny, Scope::Task).unwrap();
    assert_eq!(deny.scope, Scope::Once);
    host.answer(&allow);
    host.answer(&deny);
    assert_eq!(lab.read("api/src/index.rs"), "pub fn version() -> u32 { 2 }\n");
    assert_eq!(lab.read("client/src/index.rs"), "pub fn version() -> u32 { 1 }\n", "aucune écriture croisée");
    // Une carte sans racine identifiée ne s'autorise pas ; la refuser reste possible.
    let anonymous = host.propose_write(&client, "src/index.rs", "x");
    assert!(card_answer(&roots, &anonymous.card, None, AnswerDecision::Allow, Scope::Once).is_err());
    assert!(card_answer(&roots, &anonymous.card, None, AnswerDecision::Deny, Scope::Once).is_ok());
    let stranger = RootKey::local("/ailleurs");
    assert!(card_answer(&roots, &anonymous.card, Some(&stranger), AnswerDecision::Allow, Scope::Once).is_err());
}

#[test]
fn session_roots_diff_de_tache_non_qualifie_est_neutralise() {
    let lab = Lab::new();
    let (roots, api, _) = two_roots(&lab);
    let changes: Changes = serde_json::from_value(json!({
        "state": "ready", "repo": lab.path("api"), "base": "abc", "checkpoint": "def",
        "files": [{ "path": "src/index.rs", "status": "M", "add": 1, "del": 1, "binary": false }],
    }))
    .unwrap();
    assert_eq!(changes.state, ChangesState::Ready);
    let index = index_review(&roots, Some(&changes), &[]);
    assert_eq!(index.neutralized.len(), 1, "un diff lié à la seule tâche ne distingue pas les racines");
    assert!(index.lanes.iter().all(|l| l.files.is_empty()));
    // Un seul dépôt : le diff de la tâche reste celui du dépôt, comme aujourd'hui.
    let mono = SessionRoots::mono(roots.primary().clone());
    let index = index_review(&mono, Some(&changes), &[]);
    assert!(index.neutralized.is_empty());
    assert_eq!(index.lanes.len(), 1);
    assert_eq!(index.lanes[0].key, api);
    assert_eq!(index.lanes[0].files.len(), 1);
    assert_eq!(answer_scopes(&mono), &[Scope::Once, Scope::Turn, Scope::Task]);
    let card = SyntheticHost::new(&[]).card("card-9");
    assert_eq!(card_answer(&mono, &card, None, AnswerDecision::Allow, Scope::Task).unwrap().scope, Scope::Task);
    let call = PublishCall { task_id: "desk-1-abcdef".into(), ..Default::default() };
    assert_eq!(publish_call(&mono, &api, None, call.clone()), Ok(call));
}

#[test]
fn session_roots_ac_19_3_disparition_publication_et_reidentification() {
    let lab = Lab::new();
    let (mut roots, api, client) = two_roots(&lab);
    let call = PublishCall { task_id: "desk-1-abcdef".into(), ..Default::default() };
    // Le second dépôt disparaît pendant la revue.
    fs::rename(lab.root.join("client"), lab.root.join("client-moved")).unwrap();
    roots.observe(&client, &local_probe(&lab.path("client")));
    assert_eq!(roots.check(&client), Some(RootCheck::Missing));
    assert_eq!(roots.check(&api), Some(RootCheck::Verified), "l'absence du second ne touche pas le principal");
    // Publication : seulement le principal, seulement après confirmation de cette racine.
    assert!(publish_call(&roots, &api, None, call.clone()).is_err());
    assert!(publish_call(&roots, &api, Some(&client), call.clone()).is_err());
    let sent = publish_call(&roots, &api, Some(&api), call.clone()).unwrap();
    assert_eq!(sent, call);
    assert!(publish_call(&roots, &client, Some(&client), call.clone()).is_err(), "aucune écriture ne vise l'autre dépôt");
    let published = serde_json::from_value(json!({
        "branch": "inser/api", "commit": "c1", "base": "b0", "checkpoint": "k1", "remote": "origin", "files": ["src/index.rs"],
        "tainted": false, "allowedTainted": false,
        "secretScan": { "secretFiles": 0, "walkCut": false, "scannedFiles": 1, "scannedBytes": 10, "unscannedCount": 0 }
    }))
    .unwrap();
    let outcomes = publish_outcomes(&roots, &api, Ok(&published));
    assert_eq!(outcomes.len(), 2);
    assert!(matches!(&outcomes[0], (k, RootOutcome::Published { branch, .. }) if k == &api && branch == "inser/api"));
    assert!(matches!(&outcomes[1], (k, RootOutcome::Unavailable(RootCheck::Missing)) if k == &client));
    assert!(outcomes.iter().all(|(_, o)| !o.text().is_empty()));
    let failed = publish_outcomes(&roots, &api, Err("refus"));
    assert!(matches!(&failed[0].1, RootOutcome::Refused(e) if e == "refus"));
    // Reconnexion : le dossier revient, mais rien ne se décide avant sa réidentification.
    fs::rename(lab.root.join("client-moved"), lab.root.join("client")).unwrap();
    let probes = vec![(api.clone(), local_probe(&lab.path("api"))), (client.clone(), local_probe(&lab.path("client")))];
    roots.reconnected(RootHost::Local, &probes);
    assert_eq!(roots.check(&client), Some(RootCheck::Unconfirmed));
    assert_eq!(roots.check(&api), Some(RootCheck::Unconfirmed));
    let card = SyntheticHost::new(&[]).card("card-2");
    assert!(card_answer(&roots, &card, Some(&client), AnswerDecision::Allow, Scope::Once).is_err());
    roots.reidentify(&client, &local_probe(&lab.path("client")), RootHost::Local).unwrap();
    assert_eq!(roots.check(&client), Some(RootCheck::Verified));
    assert!(card_answer(&roots, &card, Some(&client), AnswerDecision::Allow, Scope::Once).is_ok());
    // Une racine qui change de machine ne se réidentifie jamais en silence.
    roots.reconnected(RootHost::Remote, &probes);
    assert_eq!(roots.check(&api), Some(RootCheck::OtherHost));
    assert!(roots.reidentify(&api, &local_probe(&lab.path("api")), RootHost::Remote).is_err());
    // Remplacé par un autre dossier au même chemin : refus.
    #[cfg(unix)]
    {
        fs::rename(lab.root.join("client"), lab.root.join("client-old")).unwrap();
        fs::create_dir_all(lab.root.join("client")).unwrap();
        roots.reconnected(RootHost::Local, &[(client.clone(), local_probe(&lab.path("client")))]);
        assert_eq!(roots.check(&client), Some(RootCheck::Changed));
        assert!(roots.reidentify(&client, &local_probe(&lab.path("client")), RootHost::Local).is_err());
    }
    // Une racine absente des sondes après reconnexion reste absente.
    roots.reconnected(RootHost::Local, &[]);
    assert_eq!(roots.check(&api), Some(RootCheck::Missing));
}

#[test]
fn session_roots_attribution_non_prouvee_neutralise_toute_ecriture() {
    let lab = Lab::new();
    let plan = plan_roots(RootHost::Local, &candidate(&lab.path("api"), worktree()), &[candidate(&lab.path("client"), plain())]);
    let roots = plan.session_roots(RootAttribution::Unproven).unwrap();
    let (api, client) = (roots.primary().key(), roots.extras()[0].key());
    let card = SyntheticHost::new(&[]).card("card-3");
    assert!(card_answer(&roots, &card, Some(&api), AnswerDecision::Allow, Scope::Once).is_err());
    assert!(card_answer(&roots, &card, Some(&client), AnswerDecision::Deny, Scope::Once).is_ok());
    let call = PublishCall { task_id: "desk-1-abcdef".into(), ..Default::default() };
    assert!(publish_call(&roots, &api, Some(&api), call).is_err());
}

#[test]
fn session_roots_libelles_francais() {
    let lab = Lab::new();
    let plan = plan_roots(RootHost::Local, &candidate(&lab.path("api"), worktree()), &[candidate(&lab.path("client"), plain())]);
    let english = plan.lines[1].access_text();
    let french = inser_core::i18n::with_language(inser_core::i18n::Language::French, || plan.lines[1].access_text());
    assert_ne!(english, french);
    assert!(french.contains("Accès direct"), "{french}");
    let refusal = inser_core::i18n::with_language(inser_core::i18n::Language::French, || GateRefusal::AttributionUnproven.text(&plan));
    assert!(refusal.contains("dossier"), "{refusal}");
}
