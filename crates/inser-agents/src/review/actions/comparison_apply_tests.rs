//! US32 · T158 et T160 : trois essais d'US30 sur le harness simulé, le double de copie et le
//! double d'application. Choix gardé en concurrence, aperçu figé, écarts, double confirmation,
//! annulation, réponses perdues et réouverture. Données synthétiques uniquement.

use std::sync::Arc;

use gpui_kit::{Entity, TestAppContext};
use serde_json::{Value, json};

use super::*;
use crate::harness::PermissionMode;
use crate::harness::mock::{MockHarness, Override};
use crate::new_session::comparison::host::{DOUBLE_TRIGGER_VALUE, DoubleHost, install_double, uninstall_double};
use crate::new_session::comparison::{ComparisonRequest, VariantChoice};
use crate::review::actions::apply_host::{DoubleApply, Fault, install_apply_double, kernel_apply_refusal};
use crate::review::test_env::*;
use crate::thread::changes::versions::{CheckRun, ProofOrigin};

const REPO: &str = "/synth/us32/projet";
const REV: &str = "c0ffee1234567890";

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

struct Setup {
    store: Entity<AgentsStore>,
    group: ComparisonGroup,
    copies: DoubleHost,
    apply: DoubleApply,
    /// Tentatives A, B, C.
    ids: Vec<String>,
}

/// Trois essais démarrés par US30, chacun dans sa copie, et le projet cible propre.
async fn three(cx: &mut TestAppContext, install_apply: bool) -> Setup {
    let store = fresh_with(cx, options());
    connected(&store, cx).await;
    let copies = DoubleHost::new("/synth/us32/copies");
    copies.add_repo(REPO, REV, Some("main"), &[]);
    cx.update(|cx| install_double(cx, copies.clone(), Some(DOUBLE_TRIGGER_VALUE))).expect("double de copie");
    let apply = DoubleApply::new();
    apply.add_target(REPO, REV, &[]);
    if install_apply {
        cx.update(|cx| install_apply_double(cx, apply.clone(), Some(DOUBLE_TRIGGER_VALUE))).expect("double d'application");
    }
    let t = act(&store, cx, |s, cx| s.prepare_comparison(request(), "d32", cx));
    let shown = wait(t, cx).await;
    assert!(shown.ready(), "{:?}", shown.blockers);
    let t = act(&store, cx, |s, cx| s.start_comparison(shown, request(), cx));
    let group = wait(t, cx).await.expect("groupe démarré");
    assert_eq!(group.started_tasks().len(), 3);
    let ids = group.attempt_refs().into_iter().map(|r| r.attempt_id).collect();
    Setup { store, group, copies, apply, ids }
}

fn choice(cx: &mut TestAppContext) -> Entity<ComparisonApply> {
    cx.update(ComparisonApply::global)
}

fn file(cx: &mut TestAppContext, group: &str) -> ChoiceFile {
    cx.update(|cx| ComparisonApply::file(group, cx)).expect("choix lisible").1
}

fn view(cx: &mut TestAppContext, group: &str) -> ChoiceView {
    cx.update(|cx| ComparisonApply::view(group, cx)).expect("vue")
}

fn select(cx: &mut TestAppContext, group: &str, attempt: &str, seen: u64) -> Result<bool, String> {
    let c = choice(cx);
    c.update(cx, |c, cx| c.select(group, attempt, seen, cx))
}

async fn preview(cx: &mut TestAppContext, group: &str) -> Result<bool, String> {
    let c = choice(cx);
    let t = c.update(cx, |c, cx| c.preview(group, cx));
    wait(t, cx).await
}

async fn confirm(cx: &mut TestAppContext, group: &str, preview_id: &str) -> Confirmed {
    let c = choice(cx);
    let t = c.update(cx, |c, cx| c.confirm(group, preview_id, cx));
    wait(t, cx).await.expect("confirmation lisible")
}

fn preview_id(cx: &mut TestAppContext, group: &str) -> String {
    file(cx, group).preview.expect("aperçu figé").preview_id
}

/// Méthodes du harness qui écriraient dans une copie, publieraient ou relanceraient.
const EFFECTS: [&str; 7] =
    ["harness_apply_changes", "harness_publish_changes", "harness_rebase", "harness_restore_checkpoint", "harness_start", "harness_send", "harness_fork"];

fn effects(m: &MockHarness) -> usize {
    EFFECTS.iter().map(|e| m.calls_to(e).len()).sum()
}

/// Les diffs relus de chaque essai (version et fichiers), pour prouver qu'ils restent intacts.
fn diffs(s: &Entity<AgentsStore>, cx: &mut TestAppContext, tasks: &[String]) -> Vec<(Option<String>, Vec<String>)> {
    read(s, cx, |s| {
        tasks
            .iter()
            .map(|t| {
                let c = s.changes.get(t).and_then(|c| c.data()).expect("diff lu");
                (c.checkpoint.clone(), c.files.iter().map(|f| f.path.clone()).collect())
            })
            .collect()
    })
}

async fn load_all(s: &Entity<AgentsStore>, cx: &mut TestAppContext, tasks: &[String]) {
    for t in tasks {
        let task = act(s, cx, |s, cx| s.load_changes(t, cx));
        wait(task, cx).await;
    }
}

/// `harness_changes` rend un autre checkpoint pour la tâche `task` (la copie a avancé).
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

// AC-32.1 et SC-032 : B retenu après A dans une autre fenêtre, relu puis appliqué seul ; A et C
// restent consultables, aucune publication ; une confirmation dupliquée ne réapplique rien.
#[gpui_kit::test]
async fn us32_comparison_choix_apercu_application_seul_b_et_variantes_intactes(cx: &mut TestAppContext) {
    let su = three(cx, true).await;
    let (g, ids) = (su.group.group_id.clone(), su.ids.clone());
    let tasks = su.group.started_tasks();
    let m = mock(cx);
    let started = effects(&m);
    let copies = su.copies.copies();
    // B a réussi le test attendu sur sa version relue (preuve US31).
    let proofs = cx.update(ComparisonProofs::global);
    let t = proofs.update(cx, |p, cx| p.refresh(&g, cx));
    wait(t, cx).await.expect("preuves relues");
    let b_version = cx.update(|cx| ComparisonProofs::board(&g, cx)).unwrap().columns[1].live.clone().expect("version de B").key().to_string();
    let run = CheckRun {
        command: "cargo test -p demo".into(),
        environment: "fixture".into(),
        ran_on: b_version.clone(),
        outcome: CheckOutcome::Passed,
        duration_ms: Some(1),
        recorded_at_ms: 1,
        origin: ProofOrigin::LocalSimulation,
        summary: None,
    };
    proofs.update(cx, |p, cx| p.record_check(&g, &ids[1], run, cx)).expect("test joint");
    let before = diffs(&su.store, cx, &tasks);

    // Fenêtre 1 retient A ; fenêtre 2, qui a vu A, retient B ; fenêtre 1 restée sur l'état vide est refusée.
    assert_eq!(select(cx, &g, &ids[0], 0), Ok(true));
    assert_eq!(select(cx, &g, &ids[1], 1), Ok(true));
    let late = select(cx, &g, &ids[2], 0).unwrap_err();
    assert!(late.contains("another window"), "{late}");
    let v = view(cx, &g);
    assert_eq!(v.favorite.as_ref().map(|f| f.attempt_id.as_str()), Some(ids[1].as_str()));
    assert!(v.preview.is_none() && v.last.is_none(), "choisir n'applique rien");
    assert_eq!(v.guarantee, ApplyGuarantee::Conditional);

    // Aperçu figé : copie, point de sauvegarde, base, projet cible, test.
    assert_eq!(preview(cx, &g).await, Ok(true));
    let p = file(cx, &g).preview.unwrap();
    assert_eq!((p.attempt_id.as_str(), p.diff_version.as_str(), p.base_revision.as_str()), (ids[1].as_str(), b_version.as_str(), REV));
    assert_eq!(p.copy_root, su.group.find(&ids[1]).unwrap().1.copy.as_ref().unwrap().root);
    assert_eq!((p.target.repo.as_str(), p.target.revision.as_deref()), (REPO, Some(REV)));
    assert!(p.check_current && p.check_passed == Some(true));
    assert!(!p.files.is_empty());
    assert_eq!(su.apply.calls(), 0, "la revue n'écrit rien");

    // Double confirmation : un seul envoi.
    let c = choice(cx);
    let first = c.update(cx, |c, cx| c.confirm(&g, &p.preview_id, cx));
    let second = c.update(cx, |c, cx| c.confirm(&g, &p.preview_id, cx));
    assert_eq!(wait(second, cx).await, Ok(Confirmed::Ignored));
    assert_eq!(wait(first, cx).await, Ok(Confirmed::Applied));
    let notice = view(cx, &g).notice.unwrap();
    assert!(notice.text.contains("without commit or push") && notice.tone == NoticeTone::Success, "{notice:?}");
    assert_eq!(confirm(cx, &g, &p.preview_id).await, Confirmed::Blocked, "déjà appliqué");
    assert!(view(cx, &g).notice.unwrap().text.contains("Nothing was applied again"));
    assert_eq!(su.apply.calls(), 1);
    let done = su.apply.effects();
    assert_eq!(done.len(), 1);
    assert_eq!(done[0].1, ids[1], "seuls les changements de B");
    let written = su.apply.target_files(REPO);
    assert_eq!(written.keys().cloned().collect::<Vec<_>>(), p.files);
    assert!(written.values().all(|c| c.starts_with(&format!("{}@", ids[1]))), "{written:?}");

    // Reçus par essai : B appliqué, A et C intacts et consultables ; copies et diffs inchangés.
    let f = file(cx, &g);
    assert_eq!(f.state_of(&ids[1]).unwrap().state, ApplyState::Applied);
    assert_eq!(f.state_of(&ids[1]).unwrap().receipt.as_ref().unwrap().files, p.files);
    assert!(f.state_of(&ids[0]).is_none() && f.state_of(&ids[2]).is_none());
    assert_eq!(su.copies.copies(), copies, "les trois copies restent");
    load_all(&su.store, cx, &tasks).await;
    assert_eq!(diffs(&su.store, cx, &tasks), before, "aucune copie modifiée");
    assert_eq!(effects(&m), started, "ni harness_apply_changes, ni publication, ni nouveau tour");
    let after = cx.update(|cx| ComparisonProofs::board(&g, cx)).unwrap();
    assert!(after.columns.iter().all(|c| c.task_id.is_some() && c.diff.is_some()), "A, B et C restent consultables");
}

// AC-32.2 : projet ou essai changés depuis la revue, favori changé pendant la relecture, lecture
// tardive, ancien aperçu d'une autre fenêtre : la confirmation est invalidée, les écarts montrés.
#[gpui_kit::test]
async fn us32_comparison_ancien_apercu_invalide_ecarts_montres_nouvelle_revue(cx: &mut TestAppContext) {
    let su = three(cx, true).await;
    let (g, ids) = (su.group.group_id.clone(), su.ids.clone());
    let tasks = su.group.started_tasks();
    let m = mock(cx);
    select(cx, &g, &ids[1], 0).unwrap();

    // Le projet change après la revue.
    preview(cx, &g).await.unwrap();
    let old = preview_id(cx, &g);
    su.apply.touch(REPO, "README.md", "notes de l'utilisatrice");
    assert_eq!(confirm(cx, &g, &old).await, Confirmed::Drifted);
    let v = view(cx, &g);
    assert!(v.preview.is_none(), "nouvelle revue exigée");
    assert!(v.drifts.iter().any(|d| d.contains("now modified: README.md")), "{:?}", v.drifts);
    assert_eq!(confirm(cx, &g, &old).await, Confirmed::Drifted, "l'ancien aperçu reste refusé");

    // L'essai B avance après la revue.
    preview(cx, &g).await.unwrap();
    let old = preview_id(cx, &g);
    moved(&m, tasks[1].clone(), "cp-apres-revue");
    assert_eq!(confirm(cx, &g, &old).await, Confirmed::Drifted);
    assert!(view(cx, &g).drifts.iter().any(|d| d.contains("The trial moved from checkpoint")), "{:?}", view(cx, &g).drifts);
    m.set_override("harness_changes", None);

    // Le favori change dans une autre fenêtre pendant la relecture d'avant l'envoi.
    preview(cx, &g).await.unwrap();
    let old = preview_id(cx, &g);
    let rev = file(cx, &g).revision;
    let c = choice(cx);
    let t = c.update(cx, |c, cx| c.confirm(&g, &old, cx));
    assert_eq!(select(cx, &g, &ids[0], rev), Ok(true));
    assert_eq!(wait(t, cx).await, Ok(Confirmed::Drifted));
    assert!(view(cx, &g).drifts.iter().any(|d| d.contains("The favorite is now")), "{:?}", view(cx, &g).drifts);

    // Lecture tardive : la revue de A revient après le choix de B, elle n'est pas figée.
    let rev = file(cx, &g).revision;
    let t = c.update(cx, |c, cx| c.preview(&g, cx));
    assert_eq!(select(cx, &g, &ids[1], rev), Ok(true));
    assert_eq!(wait(t, cx).await, Ok(false));
    assert!(file(cx, &g).preview.is_none());
    assert!(view(cx, &g).notice.unwrap().text.contains("changed during the reading"));

    // Le projet change pendant la lecture de la revue : la réponse figée est déjà ancienne.
    su.apply.touch_during_next_read(REPO, "Cargo.toml", "édité pendant la lecture");
    preview(cx, &g).await.unwrap();
    let old = preview_id(cx, &g);
    assert_eq!(confirm(cx, &g, &old).await, Confirmed::Drifted);

    // Base du projet déplacée : incompatible, bloqué même après une nouvelle revue.
    su.apply.move_target(REPO, "beef0021");
    preview(cx, &g).await.unwrap();
    assert!(view(cx, &g).incompatible.iter().any(|i| i.contains("instead of the comparison base")), "{:?}", view(cx, &g).incompatible);
    let old = preview_id(cx, &g);
    assert_eq!(confirm(cx, &g, &old).await, Confirmed::Drifted);
    su.apply.move_target(REPO, REV);

    // Après une nouvelle revue sur l'état actuel, l'application passe ; rien n'a été écrit avant.
    assert_eq!(su.apply.calls(), 0, "aucune écriture sur un aperçu invalidé");
    preview(cx, &g).await.unwrap();
    let fresh = preview_id(cx, &g);
    assert_eq!(confirm(cx, &g, &fresh).await, Confirmed::Applied);
    assert_eq!(su.apply.effects().len(), 1);
    assert_eq!(m.calls_to("harness_apply_changes").len(), 0);
}

// AC-32.3 : l'accusé est coupé ; à la réouverture, reçu et fichiers sont confrontés avant tout
// nouvel essai ; rien n'est renvoyé et aucune variante n'est nettoyée.
#[gpui_kit::test]
async fn us32_comparison_accuse_coupe_reouverture_confronte_recu_et_fichiers(cx: &mut TestAppContext) {
    let su = three(cx, true).await;
    let (g, ids) = (su.group.group_id.clone(), su.ids.clone());
    let copies = su.copies.copies();
    select(cx, &g, &ids[1], 0).unwrap();
    preview(cx, &g).await.unwrap();
    let pb = preview_id(cx, &g);
    su.apply.fail_next(Fault::LoseAfterEffect);
    assert_eq!(confirm(cx, &g, &pb).await, Confirmed::Uncertain);
    assert_eq!(file(cx, &g).open_record().unwrap().state, ApplyState::Uncertain);
    assert_eq!(su.apply.effects().len(), 1, "l'effet a eu lieu côté hôte");

    // Avant toute réconciliation : ni nouvel envoi de B, ni application de A.
    assert_eq!(confirm(cx, &g, &pb).await, Confirmed::Blocked);
    let rev = file(cx, &g).revision;
    assert_eq!(select(cx, &g, &ids[0], rev), Ok(true), "choisir reste possible : ce n'est pas appliquer");
    preview(cx, &g).await.unwrap();
    let pa = preview_id(cx, &g);
    assert_eq!(confirm(cx, &g, &pa).await, Confirmed::Blocked);
    assert!(view(cx, &g).notice.unwrap().text.contains("no confirmed result"));
    assert_eq!(su.apply.calls(), 1);

    // Réouverture : la vérification part seule, une fois, et retrouve le reçu.
    let c = choice(cx);
    c.update(cx, |c, cx| c.ensure_checked(&g, cx));
    settle(cx);
    c.update(cx, |c, cx| c.ensure_checked(&g, cx));
    settle(cx);
    assert_eq!(su.apply.receipt_calls(), 1);
    let f = file(cx, &g);
    assert_eq!(f.state_of(&ids[1]).unwrap().state, ApplyState::Applied);
    assert!(f.open_record().is_none());
    assert!(view(cx, &g).notice.unwrap().text.contains("receipt found"));
    // Rien n'a été renvoyé ni appliqué de A ; les copies restent.
    assert_eq!((su.apply.calls(), su.apply.effects().len()), (1, 1));
    assert!(su.apply.target_files(REPO).values().all(|c| c.starts_with(&format!("{}@", ids[1]))));
    assert_eq!(su.copies.copies(), copies);
    assert!(f.state_of(&ids[0]).is_none());
}

// AC-32.3 : réponse perdue avant l'effet, arrêt pendant l'envoi, reçu illisible.
#[gpui_kit::test]
async fn us32_comparison_perte_avant_effet_arret_et_recu_illisible(cx: &mut TestAppContext) {
    let su = three(cx, true).await;
    let (g, ids) = (su.group.group_id.clone(), su.ids.clone());
    select(cx, &g, &ids[1], 0).unwrap();
    preview(cx, &g).await.unwrap();
    let pb = preview_id(cx, &g);

    // Reçu illisible : reste incertain, rien ne part.
    su.apply.fail_next(Fault::LoseBeforeEffect);
    assert_eq!(confirm(cx, &g, &pb).await, Confirmed::Uncertain);
    su.apply.set_receipts_unreadable(Some("hôte injoignable"));
    let c = choice(cx);
    let t = c.update(cx, |c, cx| c.reconcile(&g, cx));
    assert_eq!(wait(t, cx).await, Ok(Some(ApplyState::Uncertain)));
    assert!(view(cx, &g).notice.unwrap().text.starts_with("Still uncertain: hôte injoignable"));
    assert_eq!(confirm(cx, &g, &pb).await, Confirmed::Blocked);

    // Reçu absent et projet inchangé : non appliquée, une nouvelle revue est exigée.
    su.apply.set_receipts_unreadable(None);
    let t = c.update(cx, |c, cx| c.reconcile(&g, cx));
    assert_eq!(wait(t, cx).await, Ok(Some(ApplyState::NotApplied)));
    assert!(file(cx, &g).preview.is_none());
    assert_eq!(su.apply.effects().len(), 0);

    // Arrêt d'Inser après l'écriture de l'intention : relu comme incertain, jamais renvoyé.
    preview(cx, &g).await.unwrap();
    let pb = preview_id(cx, &g);
    let group = su.group.clone();
    cx.update(|cx| update_file(&storage(cx), &group, |f| f.begin(&pb, 1).map_err(|e| e.text()))).expect("intention écrite");
    assert_eq!(view(cx, &g).open.as_ref().map(|r| r.state), Some(ApplyState::Sending));
    assert!(!view(cx, &g).in_flight);
    assert_eq!(confirm(cx, &g, &pb).await, Confirmed::Blocked);
    let t = c.update(cx, |c, cx| c.reconcile(&g, cx));
    assert_eq!(wait(t, cx).await, Ok(Some(ApplyState::NotApplied)));
    assert_eq!(file(cx, &g).applications.last().unwrap().state, ApplyState::NotApplied);
    assert_eq!(su.apply.calls(), 1, "seul le premier envoi a eu lieu");

    // Après une revue neuve, l'application passe une seule fois.
    preview(cx, &g).await.unwrap();
    let pb = preview_id(cx, &g);
    assert_eq!(confirm(cx, &g, &pb).await, Confirmed::Applied);
    assert_eq!(su.apply.effects().len(), 1);
}

// Annulation avant l'envoi et refus net de l'hôte : rien d'écrit, accès aux autres essais gardé.
#[gpui_kit::test]
async fn us32_comparison_annulation_et_refus_sans_effet(cx: &mut TestAppContext) {
    let su = three(cx, true).await;
    let (g, ids) = (su.group.group_id.clone(), su.ids.clone());
    select(cx, &g, &ids[1], 0).unwrap();
    preview(cx, &g).await.unwrap();
    let pb = preview_id(cx, &g);
    let c = choice(cx);
    let t = c.update(cx, |c, cx| c.confirm(&g, &pb, cx));
    assert!(c.update(cx, |c, cx| c.cancel(&g, cx)));
    assert_eq!(wait(t, cx).await, Ok(Confirmed::Cancelled));
    assert_eq!(su.apply.calls(), 0);
    assert_eq!(preview_id(cx, &g), pb, "l'aperçu reste relisible");
    assert!(!c.update(cx, |c, cx| c.cancel(&g, cx)), "rien à annuler");

    su.apply.fail_next(Fault::Refuse("disque protégé en écriture".into()));
    assert_eq!(confirm(cx, &g, &pb).await, Confirmed::Refused);
    let f = file(cx, &g);
    assert_eq!(f.state_of(&ids[1]).unwrap().state, ApplyState::Refused);
    assert!(su.apply.effects().is_empty());
    assert!(view(cx, &g).notice.unwrap().text.contains("Nothing was written"));
    // Nouvel essai après le refus : nouvelle clé, une seule écriture.
    assert_eq!(confirm(cx, &g, &pb).await, Confirmed::Applied);
    let f = file(cx, &g);
    assert_eq!(f.applications.iter().map(|r| r.apply_id.as_str()).collect::<Vec<_>>(), [format!("{pb}-x1"), format!("{pb}-x2")]);
    assert_eq!(su.apply.effects().len(), 1);
}

// Contrat US32 : une tentative active (tour en cours) est refusée, à la revue comme à la
// confirmation, sans intention écrite ni appel ; après la fin du tour, une revue neuve passe.
#[gpui_kit::test]
async fn us32_comparison_tentative_active_refusee_sans_envoi(cx: &mut TestAppContext) {
    let su = three(cx, true).await;
    let (g, ids) = (su.group.group_id.clone(), su.ids.clone());
    let tasks = su.group.started_tasks();
    let m = mock(cx);
    let started = effects(&m);
    let state = |s: &Entity<AgentsStore>, cx: &mut TestAppContext, st: crate::harness::TaskState| {
        let b = tasks[1].clone();
        act(s, cx, move |s, _| s.tasks.get_mut(&b).unwrap().state = st);
    };
    select(cx, &g, &ids[1], 0).unwrap();
    preview(cx, &g).await.unwrap();
    let old = preview_id(cx, &g);

    // B relance un tour après la revue : la confirmation est invalidée, rien n'est écrit.
    state(&su.store, cx, crate::harness::TaskState::Running);
    assert_eq!(confirm(cx, &g, &old).await, Confirmed::Drifted);
    let v = view(cx, &g);
    assert!(v.preview.is_none(), "nouvelle revue exigée");
    assert!(v.drifts.iter().any(|d| d.contains("The agent is working")), "{:?}", v.drifts);
    assert!(file(cx, &g).applications.is_empty(), "aucune intention écrite");

    // Pendant le tour, la revue elle-même est refusée.
    let e = preview(cx, &g).await.unwrap_err();
    assert!(e.contains("can’t be applied now"), "{e}");
    assert!(file(cx, &g).preview.is_none());
    assert_eq!(su.apply.calls(), 0);

    // Tour fini : une revue neuve, puis une seule application.
    state(&su.store, cx, crate::harness::TaskState::Idle);
    preview(cx, &g).await.unwrap();
    let fresh = preview_id(cx, &g);
    assert_eq!(confirm(cx, &g, &fresh).await, Confirmed::Applied);
    assert_eq!((su.apply.calls(), su.apply.effects().len()), (1, 1));
    assert_eq!(effects(&m), started, "ni harness_apply_changes ni publication");
}

// Sur le Kernel de référence (aucun double) : la garantie manque, rien ne part, la raison est
// montrée ; aucune méthode historique n'est appelée.
#[gpui_kit::test]
async fn us32_comparison_hote_reel_sans_garantie_bloque_sans_appel(cx: &mut TestAppContext) {
    let su = three(cx, false).await;
    let (g, ids) = (su.group.group_id.clone(), su.ids.clone());
    let m = mock(cx);
    let started = effects(&m);
    cx.update(uninstall_double);
    let v = view(cx, &g);
    assert_eq!(v.guarantee, ApplyGuarantee::Absent(kernel_apply_refusal()));
    select(cx, &g, &ids[1], 0).unwrap();
    // Sans hôte de comparaison local, le projet ne se lit pas : la revue le dit.
    let e = preview(cx, &g).await.unwrap_err();
    assert!(e.contains("The project couldn’t be read"), "{e}");
    // Même avec un aperçu présent, la confirmation est bloquée avant tout appel.
    let group = su.group.clone();
    let task = group.find(&ids[1]).unwrap().1.task_id.clone().unwrap();
    let frozen = FrozenPreview {
        preview_id: "pv-reel".into(),
        selection: 1,
        attempt_id: ids[1].clone(),
        task_id: task,
        variant: 1,
        label: group.variants[1].label.clone(),
        copy_root: "/synth/us32/copies/b".into(),
        base_revision: REV.into(),
        diff_version: "cp".into(),
        files: vec!["src/a.rs".into()],
        files_cut: false,
        add: 1,
        del: 0,
        check_current: false,
        check_passed: None,
        target: TargetState::new(REPO, Some(REV), &[], None),
        frozen_at_ms: 1,
    };
    cx.update(|cx| update_file(&storage(cx), &group, |f| f.freeze(frozen).map_err(|e| e.text()))).unwrap();
    assert_eq!(confirm(cx, &g, "pv-reel").await, Confirmed::Blocked);
    assert_eq!(confirm(cx, &g, "pv-reel").await, Confirmed::Blocked);
    assert_eq!(view(cx, &g).notice.unwrap().text, kernel_apply_refusal());
    assert!(file(cx, &g).applications.is_empty(), "aucune intention écrite");
    assert_eq!(effects(&m), started, "aucun harness_apply_changes ni autre écriture");
    assert!(cx.update(crate::review::actions::apply_host::apply_double).is_none(), "aucun double installé en douce");
}
