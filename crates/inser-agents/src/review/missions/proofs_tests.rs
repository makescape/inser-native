//! US31 · T155 (lecture) : trois essais sur le harness simulé et le double de copie d'US30.
//! Relecture en lecture seule, jonction des preuves, ancienneté après modification de la copie,
//! refus, reprise après relance et absence de double effet. Données synthétiques uniquement.

use std::sync::Arc;

use gpui_kit::{Entity, TestAppContext};
use serde_json::{Value, json};

use super::*;
use crate::harness::PermissionMode;
use crate::harness::mock::{MockHarness, Override};
use crate::new_session::comparison::host::{DOUBLE_TRIGGER_VALUE, DoubleHost, install_double};
use crate::new_session::comparison::{ComparisonRequest, VariantChoice};
use crate::review::test_env::*;
use crate::thread::changes::versions::{CheckOutcome, ProofOrigin};
use crate::usage_summary::attempt::CostOrigin;

const REPO: &str = "/synth/us31/projet";
const REV: &str = "c0ffee1234567890";
const CMD: &str = "cargo test -p demo";

fn request() -> ComparisonRequest {
    let choice = |e: &str, m: Option<&str>| VariantChoice { engine: e.into(), model: m.map(Into::into), ..Default::default() };
    ComparisonRequest {
        repo: Some(REPO.into()),
        consigne: "Corrige le filtre des sessions fermées.".into(),
        pieces: vec![],
        variants: vec![choice("claude", Some("claude-opus-5-5")), choice("codex", None), choice("claude", Some("claude-sonnet-5"))],
        mode: PermissionMode::Auto,
    }
}

/// Trois essais démarrés par US30, chacun dans sa copie.
async fn three(cx: &mut TestAppContext) -> (Entity<AgentsStore>, ComparisonGroup) {
    let s = fresh_with(cx, options());
    connected(&s, cx).await;
    let d = DoubleHost::new("/synth/us31/copies");
    d.add_repo(REPO, REV, Some("main"), &[]);
    cx.update(|cx| install_double(cx, d, Some(DOUBLE_TRIGGER_VALUE))).expect("double installé");
    let t = act(&s, cx, |s, cx| s.prepare_comparison(request(), "d31", cx));
    let shown = wait(t, cx).await;
    assert!(shown.ready(), "{:?}", shown.blockers);
    let t = act(&s, cx, |s, cx| s.start_comparison(shown, request(), cx));
    let g = wait(t, cx).await.expect("groupe démarré");
    assert_eq!(g.started_tasks().len(), 3);
    (s, g)
}

fn proofs(cx: &mut TestAppContext) -> Entity<ComparisonProofs> {
    cx.update(ComparisonProofs::global)
}

fn board(cx: &mut TestAppContext, id: &str) -> Board {
    cx.update(|cx| ComparisonProofs::board(id, cx)).expect("tableau")
}

fn run(command: &str, ran_on: &str, outcome: CheckOutcome) -> CheckRun {
    CheckRun {
        command: command.into(),
        environment: "fixture".into(),
        ran_on: ran_on.into(),
        outcome,
        duration_ms: Some(40_000),
        recorded_at_ms: 1,
        origin: ProofOrigin::LocalSimulation,
        summary: None,
    }
}

/// Méthodes qui exécuteraient quelque chose ou modifieraient une copie.
const EFFECTS: [&str; 6] = ["harness_start", "harness_send", "harness_apply_changes", "harness_resume", "harness_goal_set", "harness_exec"];

fn effects(m: &MockHarness) -> usize {
    EFFECTS.iter().map(|e| m.calls_to(e).len()).sum()
}

/// `harness_changes` rend un autre checkpoint pour la tâche `task` (la copie a changé).
fn moved(m: &MockHarness, task: String, checkpoint: &'static str) {
    let f: Override = Arc::new(move |params: Value, m: &MockHarness| {
        let mine = params["taskId"].as_str() == Some(task.as_str());
        let real = m.real_call("harness_changes", params);
        Box::pin(async move {
            let mut out = real.await?;
            if mine {
                out["checkpoint"] = json!(checkpoint);
            }
            Ok(out)
        })
    });
    m.set_override("harness_changes", Some(f));
}

#[gpui_kit::test]
async fn us31_relecture_jonction_anciennete_reprise_sans_double_effet(cx: &mut TestAppContext) {
    let (s, g) = three(cx).await;
    let m = mock(cx);
    let p = proofs(cx);
    let started = effects(&m);
    // Avant toute relecture : colonnes présentes, rien d'inventé.
    let empty = board(cx, &g.group_id);
    assert_eq!(empty.columns.len(), 3);
    assert!(empty.columns.iter().all(|c| c.flags.contains(&Flag::DiffUnread)));
    // Relecture : diffs et journaux, en lecture seule.
    let t = p.update(cx, |p, cx| p.refresh(&g.group_id, cx));
    wait(t, cx).await.expect("relecture");
    assert_eq!(effects(&m), started, "aucun test ni tour relancé");
    let b = board(cx, &g.group_id);
    let versions: Vec<String> = b.columns.iter().map(|c| c.diff.as_ref().expect("diff lu").version.key().to_string()).collect();
    for (i, c) in b.columns.iter().enumerate() {
        assert_eq!(c.base_revision.as_deref(), Some(REV));
        assert_eq!(c.live.as_ref().map(|l| l.key().to_string()), Some(versions[i].clone()));
        assert_eq!(c.status, CheckStatus::NotRun);
    }
    let refs = g.attempt_refs();
    // Deux tests identiques sur A et B, rien sur C ; un coût connu sur A seulement.
    let (a, bb) = (&refs[0], &refs[1]);
    cx.update(|cx| {
        p.update(cx, |p, cx| {
            assert_eq!(p.record_check(&g.group_id, &a.attempt_id, run(CMD, &versions[0], CheckOutcome::Passed), cx), Ok(true));
            assert_eq!(p.record_check(&g.group_id, &bb.attempt_id, run(CMD, &versions[1], CheckOutcome::Failed), cx), Ok(true));
            // Double clic : aucun second enregistrement.
            assert_eq!(p.record_check(&g.group_id, &a.attempt_id, run(CMD, &versions[0], CheckOutcome::Passed), cx), Ok(false));
            // Refus : version inconnue, essai inconnu, coût invalide.
            assert!(p.record_check(&g.group_id, &a.attempt_id, run(CMD, "cp-jamais-lu", CheckOutcome::Passed), cx).is_err());
            assert!(p.record_check(&g.group_id, "cmp-d31-v9-a1", run(CMD, &versions[0], CheckOutcome::Passed), cx).is_err());
            let cost = AttemptCost { amount: 0.42, currency: "USD".into(), origin: CostOrigin::Measured, source: None };
            assert_eq!(p.record_cost(&g.group_id, &a.attempt_id, cost.clone(), cx), Ok(true));
            assert!(p.record_cost(&g.group_id, &a.attempt_id, AttemptCost { amount: -1.0, ..cost }, cx).is_err());
        })
    });
    let b = board(cx, &g.group_id);
    assert_eq!((b.columns[0].status.clone(), b.columns[1].status.clone(), b.columns[2].status.clone()), (CheckStatus::Current, CheckStatus::Current, CheckStatus::NotRun));
    assert!(b.columns[0].comparable && b.columns[1].comparable && !b.columns[2].comparable);
    assert_eq!(b.totals.without_cost, 2);
    // A change après son test : la relecture le marque ancien sans rien relancer.
    moved(&m, a.task_id.clone().unwrap(), "cp-apres-test");
    let t = p.update(cx, |p, cx| p.refresh(&g.group_id, cx));
    wait(t, cx).await.expect("relecture");
    let b = board(cx, &g.group_id);
    assert_eq!(b.columns[0].status, CheckStatus::Stale { ran_on: versions[0].clone(), now: "cp-apres-test".into() });
    assert!(b.columns[0].flags.contains(&Flag::Stale) && !b.columns[0].comparable);
    assert_eq!(effects(&m), started);
    // Relance d'Inser : nouveau store, versions actuelles non relues ; les preuves restent.
    let stored = cx.update(|cx| storage(cx));
    act(&s, cx, |s, _| s.changes.clear());
    let b = board(cx, &g.group_id);
    assert_eq!(b.columns[0].status, CheckStatus::Stale { ran_on: versions[0].clone(), now: "cp-apres-test".into() });
    assert_eq!(b.columns[1].status, CheckStatus::Unconfirmed { ran_on: versions[1].clone() });
    assert_eq!(b.columns[1].check.as_ref().unwrap().outcome, CheckOutcome::Failed);
    assert!(stored.try_get(&evidence_key(&g.profile, &g.group_id)).unwrap().is_some());
    assert_eq!(effects(&m), started, "aucun test payant relancé à la reprise");
}

const TREE: &str = "5eed00000000000000000000000000000000cafe";

/// Le journal de l'hôte, enrichi d'événements tels que le Kernel les enregistre (`goal.checked`
/// sans tour, `checkpoint.created` avec un commit). Rend la liste partagée pour la faire évoluer.
fn kernel_journal(m: &MockHarness) -> Arc<parking_lot::Mutex<Vec<Value>>> {
    let events: Arc<parking_lot::Mutex<Vec<Value>>> = Arc::default();
    let shared = events.clone();
    let f: Override = Arc::new(move |params: Value, m: &MockHarness| {
        let kinds: Vec<String> = serde_json::from_value(params["kinds"].clone()).unwrap_or_default();
        let task = params["taskId"].as_str().map(str::to_string);
        let mut extra: Vec<Value> = shared
            .lock()
            .iter()
            .filter(|e| task.as_deref() == e["taskId"].as_str() && kinds.iter().any(|k| e["kind"].as_str() == Some(k.as_str())))
            .cloned()
            .collect();
        extra.sort_by_key(|e| std::cmp::Reverse(e["seq"].as_i64()));
        let real = m.real_call("harness_journal", params);
        Box::pin(async move {
            let mut out = real.await?;
            out.as_array_mut().expect("liste d'événements").extend(extra);
            Ok(out)
        })
    });
    m.set_override("harness_journal", Some(f));
    events
}

fn checked(task: &str, seq: i64, payload: Value) -> Value {
    json!({"seq": seq, "tsMs": 1_900_000_000_000_i64 + seq, "taskId": task, "kind": "goal.checked", "payload": payload})
}

#[gpui_kit::test]
async fn us31_relecture_des_controles_goal_checked_du_journal_reel_anciennete_et_reprise(cx: &mut TestAppContext) {
    let (s, g) = three(cx).await;
    let m = mock(cx);
    let p = proofs(cx);
    let started = effects(&m);
    let journal = kernel_journal(&m);
    let tasks: Vec<String> = g.attempt_refs().iter().filter_map(|r| r.task_id.clone()).collect();
    let result = |command: &str, status: &str, code: i64, output: &str| json!({"command":command,"status":status,"exitCode":code,"durationMs":123,"output":output});
    journal.lock().extend([
        checked(&tasks[0], 9_001, json!({"id":"goal-a","ok":true,"tree":TREE,"results":[result("bun test","succeeded",0,"")]})),
        checked(&tasks[1], 9_002, json!({"id":"goal-b","ok":false,"tree":TREE,"results":[
            result("API_TOKEN=synthetique-0123456789abcdef bun test","failed",1,"AssertionError at /Users/quelquun/projet/secret.ts password=hunter2")]})),
        checked(&tasks[2], 9_003, json!({"id":"goal-c","ok":false,"skipped":true,"tree":TREE})),
    ]);
    let t = p.update(cx, |p, cx| p.refresh(&g.group_id, cx));
    wait(t, cx).await.expect("relecture");
    assert_eq!(effects(&m), started, "aucun test ni tour relancé");
    let checks_read = m.calls_to("harness_journal").iter().filter(|c| c["kinds"].as_array().is_some_and(|k| k.iter().any(|k| k == "goal.checked"))).count();
    assert_eq!(checks_read, 3, "un relevé des contrôles par tâche, en lecture seule");
    let b = board(cx, &g.group_id);
    let (ca, cb, cc) = (&b.columns[0], &b.columns[1], &b.columns[2]);
    assert_eq!(ca.host_check.as_ref().map(|h| (h.verdict, h.tree.as_deref(), h.origin)), Some((HostVerdict::Passed, Some(TREE), ProofOrigin::Host)));
    assert_eq!(cb.host_check.as_ref().unwrap().verdict, HostVerdict::Failed);
    assert!(ca.flags.contains(&Flag::CheckOwnTree) && cb.flags.contains(&Flag::CheckOwnTree));
    assert!(cc.flags.contains(&Flag::NotRun), "le skip prouve le non-lancement");
    assert!(b.columns.iter().all(|c| c.status == CheckStatus::NotRun && !c.comparable), "jamais assimilé au checkpoint");
    assert!(b.columns.iter().all(|c| c.cost.is_none()), "aucune source de coût par tâche : tarif inconnu");
    // Ni sortie brute ni secret persistés.
    let stored = cx.update(|cx| storage(cx));
    let key = evidence_key(&g.profile, &g.group_id);
    let text = stored.try_get(&key).unwrap().expect("preuves enregistrées");
    for leak in ["synthetique-0123", "hunter2", "/Users/quelquun", "AssertionError"] {
        assert!(!text.contains(leak), "{leak} persisté");
    }
    // Relecture identique : le fichier ne change pas.
    let t = p.update(cx, |p, cx| p.refresh(&g.group_id, cx));
    wait(t, cx).await.expect("relecture");
    assert_eq!(stored.try_get(&key).unwrap().as_deref(), Some(text.as_str()), "aucune écriture sans changement");
    // A enregistre un nouveau checkpoint après son contrôle : signalé, jamais relié par l'arbre.
    journal.lock().push(json!({"seq": 9_010, "tsMs": 1_900_000_009_010_i64, "taskId": tasks[0], "turn": 2, "kind": "checkpoint.created", "payload": {"commit": "abc0000"}}));
    let t = p.update(cx, |p, cx| p.refresh(&g.group_id, cx));
    wait(t, cx).await.expect("relecture");
    let b = board(cx, &g.group_id);
    assert_eq!(b.columns[0].host_check.as_ref().unwrap().followed_by, Some(9_010));
    assert!(b.columns[0].flags.contains(&Flag::CheckSuperseded));
    // Relance d'Inser, journal devenu muet (limite, purge) : les preuves restent consultables.
    act(&s, cx, |s, _| s.changes.clear());
    journal.lock().clear();
    let b = board(cx, &g.group_id);
    assert_eq!(b.columns[1].host_check.as_ref().unwrap().verdict, HostVerdict::Failed);
    let t = p.update(cx, |p, cx| p.refresh(&g.group_id, cx));
    wait(t, cx).await.expect("relecture");
    let b = board(cx, &g.group_id);
    assert!(b.columns.iter().all(|c| c.host_check.is_some()), "jamais effacées par un journal plus court");
    assert!(b.columns[0].flags.contains(&Flag::CheckSuperseded));
    assert_eq!(effects(&m), started, "aucun test payant relancé à la reprise");
    // La fixture ne simule jamais un test par-dessus un contrôle relevé.
    cx.update(|cx| p.update(cx, |p, cx| p.simulate_fixture(&g.group_id, cx))).expect("simulation");
    let b = board(cx, &g.group_id);
    assert!(b.columns.iter().all(|c| c.check.is_none() && c.host_check.as_ref().is_some_and(|h| h.origin == ProofOrigin::Host)));
}

#[gpui_kit::test]
async fn us31_releve_des_controles_refuse_garde_le_reste_et_le_dit(cx: &mut TestAppContext) {
    let (_s, g) = three(cx).await;
    let m = mock(cx);
    let p = proofs(cx);
    let f: Override = Arc::new(move |params: Value, m: &MockHarness| {
        let refuse = params["kinds"].as_array().is_some_and(|k| k.iter().any(|k| k == "goal.checked"));
        let real = m.real_call("harness_journal", params);
        Box::pin(async move { if refuse { Err("journal indisponible".to_string()) } else { real.await } })
    });
    m.set_override("harness_journal", Some(f));
    let t = p.update(cx, |p, cx| p.refresh(&g.group_id, cx));
    wait(t, cx).await.expect("lecture partielle gardée");
    let notice = cx.update(|cx| p.read(cx).notice(&g.group_id).map(str::to_string)).expect("lecture partielle signalée");
    assert!(notice.contains("journal indisponible"), "{notice}");
    let b = board(cx, &g.group_id);
    assert!(b.columns.iter().all(|c| c.diff.is_some()), "les diffs lus sont gardés");
    assert!(b.columns.iter().all(|c| c.flags.contains(&Flag::CheckUnreported)), "non relevé, jamais non exécuté");
}

#[gpui_kit::test]
async fn us31_fichier_illisible_ou_plus_recent_garde_tel_quel(cx: &mut TestAppContext) {
    let (_s, g) = three(cx).await;
    let p = proofs(cx);
    let key = evidence_key(&g.profile, &g.group_id);
    let st = cx.update(|cx| storage(cx));
    st.set(&key, "{pas du json").unwrap();
    assert!(cx.update(|cx| ComparisonProofs::board(&g.group_id, cx)).is_err());
    let t = p.update(cx, |p, cx| p.refresh(&g.group_id, cx));
    assert!(wait(t, cx).await.is_err());
    assert_eq!(st.try_get(&key).unwrap().as_deref(), Some("{pas du json"), "jamais remplacé");
    let newer = json!({"version": 99, "groupId": g.group_id, "profile": g.profile, "attempts": {}}).to_string();
    st.set(&key, &newer).unwrap();
    let error = cx.update(|cx| ComparisonProofs::board(&g.group_id, cx)).unwrap_err();
    assert!(error.contains("newer"), "{error}");
    let refs = g.attempt_refs();
    let refused = cx.update(|cx| p.update(cx, |p, cx| p.record_check(&g.group_id, &refs[0].attempt_id, run(CMD, "cp", CheckOutcome::Passed), cx)));
    assert!(refused.is_err());
    assert_eq!(st.try_get(&key).unwrap().as_deref(), Some(newer.as_str()));
}

#[gpui_kit::test]
async fn us31_simulation_locale_reservee_au_double_et_jamais_sur_une_preuve_existante(cx: &mut TestAppContext) {
    let (_s, g) = three(cx).await;
    let p = proofs(cx);
    let t = p.update(cx, |p, cx| p.refresh(&g.group_id, cx));
    wait(t, cx).await.expect("relecture");
    let n = cx.update(|cx| p.update(cx, |p, cx| p.simulate_fixture(&g.group_id, cx))).expect("simulation");
    assert_eq!(n, 3);
    let b = board(cx, &g.group_id);
    assert!(b.columns.iter().filter_map(|c| c.check.as_ref()).all(|c| c.origin == ProofOrigin::LocalSimulation));
    assert_eq!(b.columns[2].status, CheckStatus::NotRun, "le troisième test reste non exécuté");
    let skip = b.columns[2].host_check.as_ref().expect("non-lancement simulé");
    assert_eq!((skip.verdict, skip.origin), (HostVerdict::Skipped, ProofOrigin::LocalSimulation));
    assert!(b.columns[2].flags.contains(&Flag::NotRun));
    assert!(b.columns[1].cost.is_none(), "un tarif reste absent");
    // Rejouée : rien ne change.
    assert_eq!(cx.update(|cx| p.update(cx, |p, cx| p.simulate_fixture(&g.group_id, cx))), Ok(0));
}
