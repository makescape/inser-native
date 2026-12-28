//! US31 · T156 : versions des diffs, ancienneté et compatibilité des contrôles. Synthétique.

use inser_core::i18n::{Language, with_language};

use super::*;
use crate::harness::{ChangesState, FileChange, FileStatus};

const GIT: &str = "4f1c2a9d00000000000000000000000000000000";
const SHADOW: &str = "shadow-base-0001";

fn changes(state: ChangesState, checkpoint: Option<&str>, repo: &str) -> Changes {
    Changes {
        roots: None,
        state,
        repo: repo.into(),
        base: SHADOW.into(),
        checkpoint: checkpoint.map(Into::into),
        applied: None,
        apply_recovery: None,
        assembly_recovery: None,
        files: vec![FileChange { old_path: None, path: "src/a.rs".into(), status: FileStatus::M, add: 3, del: 1, binary: false, lines: vec![] }],
        truncated: false,
    }
}

fn run(command: &str, ran_on: &str) -> CheckRun {
    CheckRun {
        command: command.into(),
        environment: "fixture".into(),
        ran_on: ran_on.into(),
        outcome: CheckOutcome::Passed,
        duration_ms: Some(4_000),
        recorded_at_ms: 10,
        origin: ProofOrigin::LocalSimulation,
        summary: None,
    }
}

#[test]
fn us31_la_version_du_diff_est_le_checkpoint_du_depot_ombre_jamais_le_sha_git() {
    let v = diff_version(&changes(ChangesState::Ready, Some("cp-2"), "/copies/a")).unwrap();
    assert_eq!(v.key(), "cp-2");
    assert_eq!(v.shadow_base, SHADOW);
    assert_eq!(v.root, "/copies/a");
    // Avant le premier checkpoint, la version est la base du dépôt ombre, pas le SHA Git.
    let first = diff_version(&changes(ChangesState::Ready, None, "/copies/a")).unwrap();
    assert_eq!(first.key(), SHADOW);
    assert_ne!(first.key(), GIT);
    // Un aperçu qui n'est pas prêt ne donne aucune version.
    assert!(diff_version(&changes(ChangesState::Starting, Some("cp-2"), "/copies/a")).is_none());
}

#[test]
fn us31_trois_indications_distinctes_non_execute_ancien_non_confirme() {
    let now = diff_version(&changes(ChangesState::Ready, Some("cp-2"), "/copies/a")).unwrap();
    assert_eq!(check_status(None, Some(&now)), CheckStatus::NotRun);
    assert_eq!(check_status(Some(&run("cargo test", "cp-2")), Some(&now)), CheckStatus::Current);
    // La copie a changé après le contrôle.
    assert_eq!(
        check_status(Some(&run("cargo test", "cp-1")), Some(&now)),
        CheckStatus::Stale { ran_on: "cp-1".into(), now: "cp-2".into() }
    );
    // Version actuelle non relue (après relance) : la preuve reste lisible, sans être dite à jour.
    assert_eq!(check_status(Some(&run("cargo test", "cp-2")), None), CheckStatus::Unconfirmed { ran_on: "cp-2".into() });
    let labels: Vec<String> = [
        CheckStatus::NotRun,
        CheckStatus::Current,
        CheckStatus::Stale { ran_on: "cp-1".into(), now: "cp-2".into() },
        CheckStatus::Unconfirmed { ran_on: "cp-2".into() },
    ]
    .iter()
    .map(CheckStatus::label)
    .collect();
    assert_eq!(labels.iter().collect::<std::collections::BTreeSet<_>>().len(), 4, "{labels:?}");
    assert_eq!(labels[0], "Not run");
    assert!(labels[2].starts_with("Outdated"), "{}", labels[2]);
    with_language(Language::French, || {
        assert_eq!(CheckStatus::NotRun.label(), "Non exécuté");
        assert!(CheckStatus::Stale { ran_on: "cp-1".into(), now: "cp-2".into() }.label().starts_with("Ancien"));
    });
}

#[test]
fn us31_commandes_identiques_differentes_ou_absentes() {
    let a = run("cargo test -p demo", "cp");
    let b = run("cargo  test -p demo ", "cp");
    let c = run("bun test", "cp");
    assert_eq!(agreement([&a, &b]), CommandAgreement::Same { command: "cargo test -p demo".into(), environment: "fixture".into() });
    assert_eq!(agreement([&a, &c]), CommandAgreement::Different);
    let mut other_env = b.clone();
    other_env.environment = "ci".into();
    assert_eq!(agreement([&a, &other_env]), CommandAgreement::Different, "même commande, autre environnement");
    assert_eq!(agreement(std::iter::empty::<&CheckRun>()), CommandAgreement::None);
    assert!(same_command(&a, &b) && !same_command(&a, &c));
}

const TREE: &str = "9a8b7c6d5e4f30211203f4e5d6c7b8a9f0e1d2c3";

/// Un `goal.checked` tel que l'hôte l'enregistre : sans tour, sur la tâche.
fn goal_checked(seq: i64, payload: serde_json::Value) -> crate::harness::JournalEvent {
    crate::harness::JournalEvent {
        seq,
        ts_ms: 5_000 + seq,
        task_id: "desk-1-000001".into(),
        turn: None,
        kind: GOAL_CHECKED.into(),
        payload: payload.as_object().cloned().unwrap_or_default(),
    }
}

#[test]
fn us31_goal_checked_fidele_resultat_sur_son_arbre_sans_sortie_ni_secret() {
    use serde_json::json;
    let ok = host_check(&goal_checked(7, json!({"id":"goal-1","ok":true,"tree":TREE,
        "results":[{"command":"bun test","status":"succeeded","exitCode":0,"durationMs":123,"output":""}]})))
    .expect("contrôle relevé");
    assert_eq!((ok.seq, ok.verdict, ok.tree.as_deref(), ok.goal_id.as_deref()), (7, HostVerdict::Passed, Some(TREE), Some("goal-1")));
    assert_eq!(ok.origin, ProofOrigin::Host);
    assert!(!ok.cut && ok.followed_by.is_none());
    assert_eq!(
        ok.results,
        [HostCommand { command: Some("bun test".into()), masked: false, status: CommandStatus::Succeeded, exit_code: Some(0), duration_ms: Some(123) }]
    );
    assert_eq!(ok.duration_ms(), Some(123));
    // Échec : la sortie n'est jamais gardée et la commande est protégée.
    let failed = host_check(&goal_checked(8, json!({"id":"goal-1","ok":false,"tree":TREE,"results":[
        {"command":"OPENAI_API_KEY=sk-synthetique-0123456789abcdef bun test","status":"failed","exitCode":1,"durationMs":40,
         "output":"token=ghp_synthetique0123456789 /Users/quelquun/secret.txt"},
        {"command":"cargo test","status":"timeout","durationMs":9}]})))
    .unwrap();
    assert_eq!(failed.verdict, HostVerdict::Failed);
    assert_eq!(failed.results[0].status, CommandStatus::Failed);
    assert!(failed.results[0].masked);
    assert_eq!(failed.results[1].status, CommandStatus::Other);
    assert_eq!(failed.results[1].exit_code, None);
    let kept = serde_json::to_string(&failed).unwrap();
    for leak in ["sk-synthetique", "ghp_synthetique", "/Users/quelquun", "output"] {
        assert!(!kept.contains(leak), "{leak} persisté : {kept}");
    }
    assert!(kept.contains("bun test"), "{kept}");
    // Ignoré : prouvé non exécuté, sans résultats.
    let skipped = host_check(&goal_checked(9, json!({"id":"goal-1","ok":false,"skipped":true,"tree":TREE}))).unwrap();
    assert_eq!((skipped.verdict, skipped.results.len()), (HostVerdict::Skipped, 0));
    // Charge coupée par le journal : la preuve reste, partielle.
    let cut = format!(r#"{{"id":"goal-1","ok":false,"tree":"{TREE}","results":[{{"command":"bun te"#);
    let partial = host_check(&goal_checked(10, json!({ "truncated": cut }))).unwrap();
    assert_eq!((partial.verdict, partial.tree.as_deref(), partial.cut, partial.results.len()), (HostVerdict::Failed, Some(TREE), true, 0));
    let unreadable = host_check(&goal_checked(11, json!({ "truncated": r#"{"id":"goal-1","#  }))).unwrap();
    assert_eq!((unreadable.verdict, unreadable.tree, unreadable.cut), (HostVerdict::Unreadable, None, true));
    // Un arbre qui n'est pas un hash n'est pas une révision ; un autre événement n'est pas un contrôle.
    assert_eq!(host_check(&goal_checked(12, json!({"ok":true,"tree":"../../etc"}))).unwrap().tree, None);
    let mut other = goal_checked(13, json!({"ok":true}));
    other.kind = "goal.status".into();
    assert!(host_check(&other).is_none());
    // Les libellés distinguent un résultat, un contrôle ignoré et une charge illisible.
    let labels: Vec<&str> = [HostVerdict::Passed, HostVerdict::Failed, HostVerdict::Skipped, HostVerdict::Unreadable].map(HostVerdict::label).to_vec();
    assert_eq!(labels.iter().collect::<std::collections::BTreeSet<_>>().len(), 4);
    with_language(Language::French, || assert_eq!(HostVerdict::Skipped.label(), "Non exécuté (ignoré par l’hôte)"));
}

#[test]
fn us31_preuve_incomplete_refusee() {
    assert!(run("cargo test", "cp").complete());
    assert!(!run(" ", "cp").complete());
    assert!(!run("cargo test", "").complete());
    let mut e = run("cargo test", "cp");
    e.environment = String::new();
    assert!(!e.complete());
}
