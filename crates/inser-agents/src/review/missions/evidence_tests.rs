//! US31 · T155 : projection des essais par version, provenance du test, invalidation, reprise
//! et intégrité du lien entre tentative, version et diff. Données synthétiques uniquement.

use inser_core::i18n::{Language, with_language};
use serde_json::{Map, json};

use super::*;
use crate::harness::{ChangesState, FileChange, FileStatus, Isolation, PermissionMode, new_task_id};
use crate::new_session::comparison::{
    Admission, ComparisonRequest, CopyProof, EngineFacts, Guarantee, RepoState, VariantChoice, prepare,
};
use crate::thread::changes::versions::{CheckOutcome, ProofOrigin};
use crate::usage_summary::attempt::CostOrigin;

const REPO: &str = "/synth/us31/projet";
const REV: &str = "c0ffee1234567890";
const CMD: &str = "cargo test -p demo";
const TREE: &str = "7e57ab1e0000000000000000000000000000beef";

fn choices() -> Vec<VariantChoice> {
    [("claude", "claude-opus-5-5"), ("codex", "gpt-6.2-sol"), ("claude", "claude-sonnet-5-5")]
        .iter()
        .map(|(e, m)| VariantChoice { engine: (*e).into(), model: Some((*m).into()), ..Default::default() })
        .collect()
}

fn task(variant: usize, n: usize) -> String {
    new_task_id(1_800_000_000_000 + (variant * 10 + n) as i64, 0.0)
}

fn root(attempt: &str) -> String {
    format!("/synth/us31/copies/{attempt}")
}

fn start(g: &mut ComparisonGroup, variant: usize) {
    let n = g.variants[variant].attempts.len();
    let id = g.variants[variant].current().attempt_id.clone();
    assert!(g.claim(&id, 2));
    g.accept_copy(&id, CopyProof { root: root(&id), head: REV.into(), verified_before_admission: true }, 3).unwrap();
    assert!(g.admitting(&id, 4));
    assert!(g.bind_task(&id, &task(variant, n), 5));
    g.settle(&id, Admission::Started, 6);
}

/// Trois essais démarrés sur la même révision Git.
fn group() -> ComparisonGroup {
    let req = ComparisonRequest { repo: Some(REPO.into()), consigne: "Corrige le filtre.".into(), pieces: vec![], variants: choices(), mode: PermissionMode::Auto };
    let facts = |c: &VariantChoice| EngineFacts { name: c.engine.clone(), usable: true, isolation: Some(Isolation::Kernel), accepts_pieces: true };
    let repo = Some(Ok(RepoState { revision: Some(REV.into()), branch: Some("main".into()), dirty: vec![] }));
    let prep = prepare(&req, facts, repo, &Guarantee::BeforeAdmission, "d31");
    let mut g = ComparisonGroup::new(&prep, &req, "kernel", 1).unwrap();
    for i in 0..3 {
        start(&mut g, i);
    }
    g
}

fn aref(g: &ComparisonGroup, variant: usize) -> AttemptRef {
    let id = g.variants[variant].current().attempt_id.clone();
    g.attempt_refs().into_iter().find(|r| r.attempt_id == id).unwrap()
}

/// Un diff prêt : la base du dépôt ombre diffère volontairement du SHA Git.
fn changes(g: &ComparisonGroup, variant: usize, checkpoint: &str) -> Changes {
    let r = aref(g, variant);
    Changes {
        roots: None,
        state: ChangesState::Ready,
        repo: r.copy_root.clone().unwrap(),
        base: format!("shadow-{variant}"),
        checkpoint: Some(checkpoint.into()),
        applied: None,
        apply_recovery: None,
        assembly_recovery: None,
        files: (0..=variant)
            .map(|i| FileChange { old_path: None, path: format!("src/{i}.rs"), status: FileStatus::M, add: 2, del: 1, binary: false, lines: vec![] })
            .collect(),
        truncated: false,
    }
}

fn run(command: &str, ran_on: &str, outcome: CheckOutcome) -> CheckRun {
    CheckRun {
        command: command.into(),
        environment: "fixture".into(),
        ran_on: ran_on.into(),
        outcome,
        duration_ms: Some(4_000),
        recorded_at_ms: 20,
        origin: ProofOrigin::LocalSimulation,
        summary: Some("12 tests".into()),
    }
}

fn usd(amount: f64) -> AttemptCost {
    AttemptCost { amount, currency: "USD".into(), origin: CostOrigin::Measured, source: None }
}

fn ev(task: &str, seq: i64, ts: i64, turn: Option<i64>, kind: &str, payload: serde_json::Value) -> JournalEvent {
    JournalEvent { seq, ts_ms: ts, task_id: task.into(), turn, kind: kind.into(), payload: payload.as_object().cloned().unwrap_or_else(Map::new) }
}

/// Trois diffs, deux tests identiques (A, B), C non exécuté. Versions relues identiques.
fn three(g: &ComparisonGroup) -> EvidenceFile {
    let mut file = EvidenceFile::new(g, 10);
    for (i, cp) in ["cp-a1", "cp-b1", "cp-c1"].iter().enumerate() {
        assert!(file.note_diff(&aref(g, i), &changes(g, i, cp), 11).unwrap());
    }
    file.attach_check(&aref(g, 0), run(CMD, "cp-a1", CheckOutcome::Passed), 12).unwrap();
    file.attach_check(&aref(g, 1), run(CMD, "cp-b1", CheckOutcome::Failed), 12).unwrap();
    file
}

fn live_of<'a>(g: &'a ComparisonGroup, cps: &'a [&'a str]) -> impl Fn(&str) -> Option<DiffVersion> + 'a {
    move |t: &str| {
        (0..3).find(|i| aref(g, *i).task_id.as_deref() == Some(t)).and_then(|i| diff_version(&changes(g, i, cps[i])))
    }
}

#[test]
fn us31_ac1_colonnes_alignees_sur_la_meme_base_chaque_diff_s_ouvre_et_le_troisieme_test_non_execute() {
    let g = group();
    let mut file = three(&g);
    // L'hôte a ignoré le contrôle de C : non exécuté est prouvé, pas supposé.
    let c = aref(&g, 2);
    let skip = ev(c.task_id.as_deref().unwrap(), 40, 4_000, None, "goal.checked", json!({"id":"g","ok":false,"skipped":true,"tree":TREE}));
    assert!(file.note_checks(&c, &[skip], 16).unwrap());
    let cps = ["cp-a1", "cp-b1", "cp-c1"];
    let board = project(&g, Some(&file), live_of(&g, &cps));
    assert_eq!(board.columns.len(), 3);
    assert_eq!(board.base_revision, REV);
    for (i, c) in board.columns.iter().enumerate() {
        // Même base Git prouvée sur chaque copie ; la base du dépôt ombre n'y est jamais associée.
        assert_eq!(c.base_revision.as_deref(), Some(REV), "colonne {i}");
        assert!(!c.flags.iter().any(|f| matches!(f, Flag::BaseUnproven | Flag::BaseDiffers)));
        assert_ne!(c.diff.as_ref().unwrap().version.shadow_base, REV);
        // SC-031 : chaque colonne renvoie à sa propre révision et à sa propre tâche.
        assert_eq!(c.diff.as_ref().unwrap().version.key(), cps[i]);
        assert_eq!(c.task_id.as_deref(), Some(task(i, 1).as_str()));
        assert_eq!(c.diff.as_ref().unwrap().files, i + 1);
    }
    assert_eq!(board.columns[0].status, CheckStatus::Current);
    assert_eq!(board.columns[1].status, CheckStatus::Current);
    assert_eq!(board.columns[2].status, CheckStatus::NotRun);
    assert!(board.columns[2].flags.contains(&Flag::NotRun));
    assert_eq!(board.columns[0].check.as_ref().unwrap().origin, ProofOrigin::LocalSimulation);
    assert_eq!(board.agreement, CommandAgreement::Same { command: CMD.into(), environment: "fixture".into() });
    // A et B se comparent directement, C non : aucun gagnant n'est désigné.
    assert!(board.columns[0].comparable && board.columns[1].comparable && !board.columns[2].comparable);
    let checks = rank(&board, SortKey::Check);
    assert_eq!(checks.order, [0, 1, 2]);
    assert_eq!(checks.ranked, 2);
    assert_eq!(checks.unranked, [(2, Flag::NotRun)]);
}

#[test]
fn us31_ac2_cout_absent_commande_differente_et_copie_modifiee_sans_classement_trompeur() {
    let g = group();
    let mut file = EvidenceFile::new(&g, 10);
    for (i, cp) in ["cp-a1", "cp-b1", "cp-c1"].iter().enumerate() {
        file.note_diff(&aref(&g, i), &changes(&g, i, cp), 11).unwrap();
    }
    file.attach_check(&aref(&g, 0), run(CMD, "cp-a1", CheckOutcome::Passed), 12).unwrap();
    file.attach_check(&aref(&g, 1), run("bun test", "cp-b1", CheckOutcome::Passed), 12).unwrap();
    file.attach_check(&aref(&g, 2), run(CMD, "cp-c1", CheckOutcome::Failed), 12).unwrap();
    file.attach_cost(&aref(&g, 0), usd(0.42), 13).unwrap();
    file.attach_cost(&aref(&g, 2), usd(0.30), 13).unwrap();
    // A a changé après son test.
    let cps = ["cp-a2", "cp-b1", "cp-c1"];
    let board = project(&g, Some(&file), live_of(&g, &cps));
    assert_eq!(board.columns[0].status, CheckStatus::Stale { ran_on: "cp-a1".into(), now: "cp-a2".into() });
    assert!(board.columns[0].flags.contains(&Flag::Stale));
    assert!(board.columns[1].flags.contains(&Flag::CommandDiffers));
    assert!(board.columns[1].flags.contains(&Flag::PriceUnknown));
    assert_eq!(board.agreement, CommandAgreement::Different);
    assert!(board.columns.iter().all(|c| !c.comparable), "A ancien, B autre commande, C échoué mais seul à jour");
    // Coût : B n'est pas compté à zéro ni classé premier.
    let costs = rank(&board, SortKey::Cost);
    assert_eq!(costs.order, [2, 0, 1]);
    assert_eq!(costs.ranked, 2);
    assert_eq!(costs.unranked, [(1, Flag::PriceUnknown)]);
    assert!(costs.note.as_deref().unwrap().contains("not ranked"), "{:?}", costs.note);
    assert_eq!(board.totals.without_cost, 1);
    assert!(!board.totals.certain());
    // Test : seul C est à jour avec la commande de référence ; A ancien, B incompatible.
    let checks = rank(&board, SortKey::Check);
    assert_eq!(checks.order, [2, 0, 1]);
    assert_eq!(checks.ranked, 1);
    assert_eq!(checks.unranked, [(0, Flag::Stale), (1, Flag::CommandDiffers)]);
    // Devises distinctes : aucun classement par coût.
    let mut eur = usd(1.0);
    eur.currency = "EUR".into();
    file.attach_cost(&aref(&g, 1), eur, 14).unwrap();
    let mixed = rank(&project(&g, Some(&file), live_of(&g, &cps)), SortKey::Cost);
    assert_eq!((mixed.order, mixed.ranked), (vec![0, 1, 2], 0));
    assert!(mixed.note.unwrap().contains("currencies"));
}

#[test]
fn us31_sc031_tarif_absent_test_non_execute_et_resultat_ancien_trois_indications() {
    let labels = [Flag::PriceUnknown.label(), Flag::NotRun.label(), Flag::Stale.label()];
    assert_eq!(labels.iter().collect::<std::collections::BTreeSet<_>>().len(), 3);
    assert_eq!(labels, ["Price unknown", "Test not run", "Outdated result"]);
    with_language(Language::French, || {
        assert_eq!([Flag::PriceUnknown.label(), Flag::NotRun.label(), Flag::Stale.label()], ["Tarif inconnu", "Test non exécuté", "Résultat ancien"]);
    });
}

#[test]
fn us31_ac3_echec_puis_relance_d_inser_les_preuves_restent_sans_relancer_de_test() {
    let mut g = group();
    let mut file = three(&g);
    let failed = aref(&g, 1);
    let events = [
        ev(failed.task_id.as_deref().unwrap(), 1, 1_000, Some(1), "turn.started", json!({})),
        ev(failed.task_id.as_deref().unwrap(), 2, 31_000, Some(1), "turn.failed", json!({"error":"quota"})),
    ];
    file.note_journal(&failed, &events, "codex", 15).unwrap();
    // B échoue puis une nouvelle tentative est réservée (US30), pas encore démarrée.
    let b1 = failed.attempt_id.clone();
    {
        let v = &mut g.variants[1];
        let last = v.attempts.last_mut().unwrap();
        last.state = crate::new_session::comparison::AttemptState::Failed;
    }
    g.retry(1, 20).unwrap();
    // Relance d'Inser : le fichier relu depuis le disque, aucune version actuelle relue.
    let saved = serde_json::to_string(&file).unwrap();
    let file: EvidenceFile = serde_json::from_str(&saved).unwrap();
    assert!(file.consistent(&g));
    let board = project(&g, Some(&file), |_| None);
    let b = &board.columns[1];
    assert_ne!(b.attempt_id, b1);
    assert!(b.flags.contains(&Flag::Incomplete));
    assert_eq!(b.earlier.len(), 1);
    let earlier = b.earlier[0].evidence.as_ref().expect("preuves de la tentative échouée");
    assert_eq!(earlier.durations.agent_ms, Some(30_000));
    assert_eq!(earlier.check.as_ref().unwrap().outcome, CheckOutcome::Failed);
    // A : la preuve reste lisible, sans être dite à jour avant relecture.
    assert_eq!(board.columns[0].status, CheckStatus::Unconfirmed { ran_on: "cp-a1".into() });
    assert!(board.columns[0].flags.contains(&Flag::Unconfirmed));
    // Les totaux comptent les essais sans mesure ; la tentative échouée n'est comptée qu'une fois.
    assert_eq!(board.totals.attempts, 4);
    assert_eq!(board.totals.without_agent, 3);
    assert_eq!(board.totals.agent_ms, 30_000);
}

#[test]
fn us31_integrite_du_lien_entre_tentative_version_et_diff() {
    let g = group();
    let mut file = EvidenceFile::new(&g, 10);
    let a = aref(&g, 0);
    // Le diff d'une autre copie n'est jamais joint à A.
    let other = changes(&g, 1, "cp-b1");
    assert!(matches!(file.note_diff(&a, &other, 11), Err(EvidenceRefusal::OtherCopy { .. })));
    // Un aperçu non prêt ne crée aucune version.
    let mut starting = changes(&g, 0, "cp-a1");
    starting.state = ChangesState::Starting;
    assert_eq!(file.note_diff(&a, &starting, 11), Err(EvidenceRefusal::NotReady));
    // Un test sur une version jamais vue de A est refusé.
    assert_eq!(
        file.attach_check(&a, run(CMD, "cp-a1", CheckOutcome::Passed), 12),
        Err(EvidenceRefusal::VersionUnseen { ran_on: "cp-a1".into() })
    );
    assert!(file.note_diff(&a, &changes(&g, 0, "cp-a1"), 11).unwrap());
    // Idempotent : la même lecture ne change rien (aucun double effet).
    assert!(!file.note_diff(&a, &changes(&g, 0, "cp-a1"), 30).unwrap());
    assert!(file.attach_check(&a, run(CMD, "cp-a1", CheckOutcome::Passed), 12).unwrap());
    assert!(!file.attach_check(&a, run(CMD, "cp-a1", CheckOutcome::Passed), 40).unwrap());
    assert_eq!(file.attach_check(&a, run(" ", "cp-a1", CheckOutcome::Passed), 12), Err(EvidenceRefusal::Incomplete));
    // La copie avance : le diff suit, le test garde sa version et devient ancien.
    assert!(file.note_diff(&a, &changes(&g, 0, "cp-a2"), 50).unwrap());
    let board = project(&g, Some(&file), |_| None);
    assert_eq!(board.columns[0].status, CheckStatus::Stale { ran_on: "cp-a1".into(), now: "cp-a2".into() });
    // Une tentative sans tâche ne reçoit rien ; un coût invalide est refusé.
    let mut unstarted = a.clone();
    unstarted.task_id = None;
    assert_eq!(file.attach_cost(&unstarted, usd(1.0), 1), Err(EvidenceRefusal::NoTask));
    assert_eq!(file.attach_cost(&a, usd(-1.0), 1), Err(EvidenceRefusal::InvalidCost));
    let mut ghost = a.clone();
    ghost.attempt_id = "cmp-d31-v9-a1".into();
    assert_eq!(file.attach_cost(&ghost, usd(1.0), 1), Err(EvidenceRefusal::UnknownAttempt));
    // Un fichier dont une preuve vise une autre tâche est incohérent.
    let mut forged = file.clone();
    forged.attempts.get_mut(&a.attempt_id).unwrap().task_id = task(2, 1);
    assert!(!forged.consistent(&g));
    let mut other_group = file.clone();
    other_group.group_id = "cmp-autre".into();
    assert!(!other_group.consistent(&g));
    assert!(file.consistent(&g));
    for refusal in [EvidenceRefusal::NoTask, EvidenceRefusal::NotReady, EvidenceRefusal::InvalidCost] {
        assert!(!refusal.text().is_empty());
    }
}

#[test]
fn us31_modele_demande_n_est_pas_une_preuve_du_modele_effectif_et_durees_du_journal() {
    let g = group();
    let mut file = EvidenceFile::new(&g, 10);
    let b = aref(&g, 1);
    let t = b.task_id.clone().unwrap();
    // Sans relevé : le modèle effectif reste inconnu, le modèle demandé est montré à part.
    let silent = [ev(&t, 1, 1_000, Some(1), "turn.started", json!({})), ev(&t, 2, 61_000, Some(1), "turn.finished", json!({"checkpoint":"cp"}))];
    file.note_journal(&b, &silent, "codex", 11).unwrap();
    let board = project(&g, Some(&file), |_| None);
    assert_eq!(board.columns[1].requested_model.as_deref(), Some("gpt-6.2-sol"));
    assert!(board.columns[1].observed_model.is_none());
    assert!(board.columns[1].flags.contains(&Flag::ModelUnobserved));
    // Relevé de l'hôte : le modèle effectif est celui du journal, même s'il diffère de la demande.
    let events = [
        ev(&t, 1, 1_000, Some(1), "turn.started", json!({})),
        ev(&t, 2, 61_000, Some(1), "turn.finished", json!({"checkpoint":"cp"})),
        ev(&t, 3, 100_000, Some(2), "turn.started", json!({})),
        ev(&t, 4, 110_000, Some(2), "engine.codex.usage", json!({"tokenUsage":{"last":{"totalTokens":10,"model":"gpt-6.1-mini"}}})),
        ev(&t, 5, 130_000, Some(2), "turn.failed", json!({"error":"x"})),
        ev(&t, 6, 200_000, Some(3), "turn.started", json!({})),
        // Un autre fil ne compte pas.
        ev("desk-1-000000", 7, 210_000, Some(3), "turn.finished", json!({})),
    ];
    assert!(file.note_journal(&b, &events, "codex", 12).unwrap());
    assert!(!file.note_journal(&b, &events, "codex", 13).unwrap(), "relecture identique : aucun changement");
    let board = project(&g, Some(&file), |_| None);
    let col = &board.columns[1];
    assert_eq!(col.observed_model.as_ref().map(|m| m.id.as_str()), Some("gpt-6.1-mini"));
    assert!(!col.flags.contains(&Flag::ModelUnobserved));
    // Durée cumulée : 60 s + 30 s ; temps écoulé : du premier départ à la dernière fin (129 s).
    assert_eq!(col.durations, AttemptDurations { agent_ms: Some(90_000), elapsed_ms: Some(129_000) });
    assert!(journal_kinds("codex").iter().any(|k| k == "turn.finished"));
}

#[test]
fn us31_goal_checked_observation_sur_son_arbre_jamais_classee_ni_reliee_au_checkpoint() {
    let g = group();
    let mut file = EvidenceFile::new(&g, 10);
    for (i, cp) in ["cp-a1", "cp-b1", "cp-c1"].iter().enumerate() {
        file.note_diff(&aref(&g, i), &changes(&g, i, cp), 11).unwrap();
    }
    let (a, b) = (aref(&g, 0), aref(&g, 1));
    let (ta, tb) = (a.task_id.clone().unwrap(), b.task_id.clone().unwrap());
    let result = |status: &str, code: i64| json!([{"command":"bun test","status":status,"exitCode":code,"durationMs":123,"output":""}]);
    let journal = [
        ev(&ta, 50, 5_000, None, "goal.checked", json!({"id":"g-a","ok":true,"tree":TREE,"results":result("succeeded", 0)})),
        ev(&tb, 51, 5_100, None, "goal.checked", json!({"id":"g-b","ok":false,"tree":TREE,"results":result("failed", 1)})),
        // Un contrôle d'un autre fil ne compte pas.
        ev("desk-1-000000", 52, 5_200, None, "goal.checked", json!({"id":"x","ok":true,"tree":TREE})),
    ];
    assert!(file.note_checks(&a, &journal, 12).unwrap());
    assert!(file.note_checks(&b, &journal, 12).unwrap());
    // Relecture identique : aucun changement, aucune écriture.
    assert!(!file.note_checks(&a, &journal, 13).unwrap());
    let cps = ["cp-a1", "cp-b1", "cp-c1"];
    let board = project(&g, Some(&file), live_of(&g, &cps));
    let (ca, cb, cc) = (&board.columns[0], &board.columns[1], &board.columns[2]);
    // L'observation est visible avec son arbre et son résultat ...
    let host = ca.host_check.as_ref().expect("contrôle de l'hôte visible");
    assert_eq!((host.tree.as_deref(), host.verdict), (Some(TREE), HostVerdict::Passed));
    assert_eq!(cb.host_check.as_ref().unwrap().verdict, HostVerdict::Failed);
    // ... mais n'est ni un contrôle sur la version du diff, ni comparable, ni classé.
    for c in [ca, cb] {
        assert!(c.check.is_none());
        assert_eq!(c.status, CheckStatus::NotRun, "le contrôle n'est pas relié au checkpoint");
        assert!(c.flags.contains(&Flag::CheckOwnTree));
        assert!(!c.flags.contains(&Flag::NotRun) && !c.flags.contains(&Flag::CheckUnreported));
        assert!(!c.comparable);
        assert_eq!(board.reviewed(&c.attempt_id).unwrap().status, CheckStatus::NotRun, "US32 ne le prend pas pour un test à jour");
    }
    assert_eq!(board.agreement, CommandAgreement::None, "aucune commande de référence tirée d'une observation");
    // Non relevé n'est pas non exécuté.
    assert!(cc.host_check.is_none() && cc.flags.contains(&Flag::CheckUnreported) && !cc.flags.contains(&Flag::NotRun));
    let checks = rank(&board, SortKey::Check);
    assert_eq!(checks.ranked, 0);
    assert_eq!(checks.unranked, [(0, Flag::CheckOwnTree), (1, Flag::CheckOwnTree), (2, Flag::CheckUnreported)]);
    // Aucune source de coût par tâche : le tarif reste inconnu.
    assert!(board.columns.iter().all(|c| c.cost.is_none() && c.flags.contains(&Flag::PriceUnknown)));
    // Ancienneté : un checkpoint enregistré après le contrôle de A est signalé, sans lien d'arbre.
    let moved = [ev(&ta, 60, 6_000, Some(2), "checkpoint.created", json!({"commit":"c0mm17"}))];
    assert!(file.note_checks(&a, &moved, 14).unwrap());
    // Un checkpoint antérieur au contrôle de B ne le rend pas ancien.
    let before = [ev(&tb, 40, 4_000, Some(1), "checkpoint.created", json!({"commit":"c0mm16"}))];
    assert!(!file.note_checks(&b, &before, 14).unwrap());
    // Charge coupée : la preuve existante n'est pas remplacée par une lecture partielle.
    let cut = [ev(&tb, 51, 5_100, None, "goal.checked", json!({"truncated":"{\"id\":\"g-b\",\"ok\":false"}))];
    assert!(!file.note_checks(&b, &cut, 15).unwrap());
    // Relance : relu depuis le disque, le journal ne contient plus rien ; les preuves restent.
    let file: EvidenceFile = serde_json::from_str(&serde_json::to_string(&file).unwrap()).unwrap();
    assert!(file.consistent(&g));
    let mut reread = file.clone();
    assert!(!reread.note_checks(&a, &[], 20).unwrap());
    let board = project(&g, Some(&reread), |_| None);
    let ca = &board.columns[0];
    assert_eq!(ca.host_check.as_ref().unwrap().followed_by, Some(60));
    assert!(ca.flags.contains(&Flag::CheckSuperseded) && ca.flags.contains(&Flag::CheckOwnTree));
    assert!(!ca.flags.contains(&Flag::Stale), "un checkpoint ne prouve pas que les fichiers ont changé");
    assert_eq!(board.columns[1].host_check.as_ref().unwrap().results.len(), 1);
    assert!(!board.columns[1].flags.contains(&Flag::CheckSuperseded));
    // Un ancien fichier A01 (sans contrôles de l'hôte) reste lisible.
    let mut old = serde_json::to_value(&reread).unwrap();
    for e in old["attempts"].as_object_mut().unwrap().values_mut() {
        e.as_object_mut().unwrap().remove("hostChecks");
    }
    let old: EvidenceFile = serde_json::from_value(old).unwrap();
    assert!(old.attempts.values().all(|e| e.host_checks.is_empty()));
    // Quatre indications distinctes, en anglais et en français.
    let labels = [Flag::NotRun, Flag::CheckUnreported, Flag::CheckOwnTree, Flag::CheckSuperseded, Flag::CheckCut].map(Flag::label);
    assert_eq!(labels.iter().collect::<std::collections::BTreeSet<_>>().len(), 5);
    with_language(Language::French, || {
        assert_eq!(Flag::CheckUnreported.label(), "Test non relevé");
        assert_eq!(Flag::CheckOwnTree.label(), "Contrôle sur son propre arbre, non relié au diff");
    });
}

#[test]
fn us31_contrat_us32_la_tentative_relue_porte_sa_version_et_son_controle() {
    let g = group();
    let file = three(&g);
    let cps = ["cp-a1", "cp-b1", "cp-c1"];
    let board = project(&g, Some(&file), live_of(&g, &cps));
    let a = board.reviewed(&aref(&g, 0).attempt_id).unwrap();
    assert_eq!(a.group_id, g.group_id);
    assert_eq!(a.task_id.as_deref(), Some(task(0, 1).as_str()));
    assert_eq!(a.base_revision.as_deref(), Some(REV));
    assert_eq!(a.diff_version.as_deref(), Some("cp-a1"));
    assert_eq!(a.status, CheckStatus::Current);
    assert!(board.reviewed("cmp-inconnu-v1-a1").is_none());
    // Sans fichier de preuves : toutes les colonnes sont là, rien n'est inventé.
    let empty = project(&g, None, |_| None);
    assert_eq!(empty.columns.len(), 3);
    assert!(empty.columns.iter().all(|c| c.diff.is_none() && c.check.is_none() && c.cost.is_none()));
    assert!(empty.columns.iter().all(|c| c.flags.contains(&Flag::DiffUnread) && c.flags.contains(&Flag::PriceUnknown)));
    assert_eq!(empty.totals.without_cost, 3);
}
