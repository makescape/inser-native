//! US18 · T086, T088 · Pupitre de pile sur le double strict d'`inser-core` : relations, une
//! opération à la fois, interruption à la première divergence, reçus gardés, reprise.

use inser_core::session_panel::pr_ci::Verdict;
use inser_core::session_panel::pr_link::PrRef;
use inser_core::session_panel::pr_stack::double::{Change, StackDouble};
use inser_core::session_panel::pr_stack::{OpKind, Provenance, ReceiptKind, StackOutcome};

use super::*;

const NOW: i64 = 5_000;
const ACCOUNT: &str = "synth-user";

fn block_on<F: std::future::Future>(f: F) -> F::Output {
    futures::executor::block_on(f)
}

fn pr(n: u64) -> PrRef {
    PrRef::github("acme", "app", n).unwrap()
}

fn scope(n: u64) -> StackScope {
    StackScope::new(&pr(n), ACCOUNT, "profil-test").unwrap()
}

fn three() -> StackDouble {
    StackDouble::three("acme", "app", ACCOUNT, [1, 2, 3])
}

fn observe(desk: &Mutex<StackDesk>, forge: &StackDouble, n: u64) -> Observed {
    let reading = match block_on(forge.read(&scope(n), NOW)) {
        StackOutcome::Read(r) => r,
        other => panic!("{other:?}"),
    };
    desk.lock().observe(&scope(n), &reading)
}

fn numbers(layers: &[protocol::Layer]) -> Vec<u64> {
    layers.iter().map(|l| l.obs.pr.number).collect()
}

fn link(p: &StackProjection, n: u64) -> Link {
    p.layer(&pr(n)).unwrap().link.clone()
}

/// A fusionnée par US17 (simulée) et notée, puis B réécrite par la personne hors d'Inser.
fn a_merged(desk: &Mutex<StackDesk>, forge: &StackDouble, rebase: bool) {
    forge.with(|w| w.set_verdict(1, Verdict::Passing));
    let receipt = forge.with(|w| w.squash_merge(1, NOW)).unwrap();
    desk.lock().note_squash(&receipt);
    desk.lock().note_squash(&receipt);
    if rebase {
        forge.with(|w| w.rebase_outside("stack/b", &receipt.head_sha, "main"));
    }
}

#[test]
fn us18_t086_trois_couches_fork_boucle_base_renommee_parent_fusionne() {
    // Trois couches.
    let desk = Mutex::new(StackDesk::default());
    let forge = three();
    let p = observe(&desk, &forge, 3).projection;
    assert_eq!(numbers(&p.chain), vec![1, 2, 3]);
    // Fork homonyme.
    forge.with(|w| {
        w.branch("mallory:stack/b", "main", &[&["x.rs"]]);
        w.open_pr(9, "mallory:stack/b", "main", false);
    });
    let p = observe(&desk, &forge, 3).projection;
    assert_eq!(link(&p, 3), Link::Parent { pr: pr(2), provenance: Provenance::Declared });
    // Base renommée sans suivi de la forge : relation déduite, isolée.
    let renamed = three();
    renamed.with(|w| w.rename_branch("stack/b", "stack/b2", false));
    let p = observe(&Mutex::new(StackDesk::default()), &renamed, 3).projection;
    assert_eq!(link(&p, 3), Link::Parent { pr: pr(2), provenance: Provenance::Deduced });
    assert_eq!(numbers(&p.isolated), vec![2]);
    // Boucle : A cible la branche de C.
    let looped = three();
    looped.with(|w| w.prs[0].base_ref = "stack/c".into());
    let p = observe(&Mutex::new(StackDesk::default()), &looped, 3).projection;
    assert!(matches!(link(&p, 3), Link::Cycle(ref m) if m.len() == 3));
    assert_eq!(next_step(&p), Some(&Step::FixLink { pr: pr(3) }));
    // Parent déjà fusionné.
    let merged = three();
    let merged_desk = Mutex::new(StackDesk::default());
    a_merged(&merged_desk, &merged, false);
    let p = observe(&merged_desk, &merged, 3).projection;
    assert_eq!(next_step(&p), Some(&Step::Retarget { pr: pr(2), to_base_ref: "main".into() }));
    assert!(merged_desk.lock().squash_gate(&scope(3), &p, &pr(2)).is_err());
}

#[test]
fn us18_ligne_de_base_puis_relation_changee_isolee_jusqu_a_sa_correction() {
    let desk = Mutex::new(StackDesk::default());
    let forge = three();
    let _ = observe(&desk, &forge, 3);
    assert_eq!(desk.lock().baseline(&scope(3)).unwrap().get(&pr(2).key()), Some(&Some(pr(1))));
    // Un reçu antérieur reste disponible quoi qu'il arrive à la pile.
    let child = Step::CreateChild { base: pr(3), head_ref: "stack/d".into() };
    let preview = block_on(prepare(&desk, &forge, &scope(3), &child, NOW)).unwrap();
    assert!(matches!(block_on(confirm(&desk, &forge, &scope(3), &preview.fingerprint, NOW)), OpResult::Done(_)));
    assert_eq!(desk.lock().receipts().len(), 1);
    // Pendant l'absence, B est reciblée sur main sans fusion de A.
    forge.with(|w| w.apply(Change::Retarget { number: 2, base_ref: "main".into() }));
    let p = observe(&desk, &forge, 3).projection;
    assert_eq!(link(&p, 2), Link::Changed { was: Some(pr(1)), now: None });
    assert_eq!(next_step(&p), Some(&Step::FixLink { pr: pr(2) }));
    assert!(desk.lock().squash_gate(&scope(3), &p, &pr(2)).is_err());
    assert!(desk.lock().squash_gate(&scope(3), &p, &pr(3)).is_err());
    assert_eq!(desk.lock().receipts().len(), 1, "les reçus précédents restent disponibles");
    // La correction explicite du lien lève l'isolement.
    desk.lock().acknowledge(&scope(3), &p, &pr(2)).unwrap();
    let p = observe(&desk, &forge, 3).projection;
    assert_eq!(link(&p, 2), Link::Trunk);
    assert!(p.isolated.is_empty());
    assert_eq!(desk.lock().receipts().len(), 1);
}

#[test]
fn us18_une_relation_deduite_ne_s_accepte_pas_ici() {
    let desk = Mutex::new(StackDesk::default());
    let forge = three();
    forge.with(|w| w.rename_branch("stack/a", "stack/a2", false));
    let p = observe(&desk, &forge, 3).projection;
    assert_eq!(desk.lock().acknowledge(&scope(3), &p, &pr(2)), Err(StackBlock::Uncertain));
    assert!(desk.lock().baseline(&scope(3)).unwrap().get(&pr(2).key()).is_none(), "aucune autorisation déduite");
}

#[test]
fn us18_une_operation_a_la_fois_et_arret_a_la_premiere_divergence() {
    let desk = Mutex::new(StackDesk::default());
    let forge = three();
    let _ = observe(&desk, &forge, 3);
    a_merged(&desk, &forge, true);
    let p = observe(&desk, &forge, 3).projection;
    let step = next_step(&p).cloned().unwrap();
    let preview = block_on(prepare(&desk, &forge, &scope(3), &step, NOW)).unwrap();
    assert!(preview.confirmable());
    // Pendant l'envoi, aucune autre opération, aucun aperçu, aucune fusion de la pile.
    desk.lock().begin(&scope(3), &preview.fingerprint, NOW).unwrap();
    assert_eq!(block_on(prepare(&desk, &forge, &scope(3), &step, NOW)), Err(vec![StackBlock::Busy]));
    assert_eq!(desk.lock().squash_gate(&scope(3), &p, &pr(2)), Err(vec![StackBlock::Busy]));
    assert!(matches!(block_on(confirm(&desk, &forge, &scope(3), &preview.fingerprint, NOW)), OpResult::Refused(b) if b == vec![StackBlock::Busy]));
    desk.lock().settle(&preview, OpResult::NotApplied, NOW);
    // Nouvel aperçu, puis la tête de B avance avant le clic : arrêt, rien n'est envoyé.
    let preview = block_on(prepare(&desk, &forge, &scope(3), &step, NOW)).unwrap();
    forge.with(|w| w.push_commit("stack/b", "late.rs"));
    let result = block_on(confirm(&desk, &forge, &scope(3), &preview.fingerprint, NOW));
    assert!(matches!(&result, OpResult::Refused(b) if b.contains(&StackBlock::HeadChanged)), "{result:?}");
    assert_eq!(forge.effects().retargets, 0);
    // La pile relue propose de nouveau la même étape, rien n'a été enchaîné.
    let observed = observe(&desk, &forge, 3);
    assert_eq!(next_step(&observed.projection), Some(&step));
    assert!(desk.lock().receipts().is_empty());
    // Un aperçu contredit par une lecture est retiré.
    let preview = block_on(prepare(&desk, &forge, &scope(3), &step, NOW)).unwrap();
    forge.with(|w| w.push_commit("stack/b", "later.rs"));
    let observed = observe(&desk, &forge, 3);
    assert_eq!(observed.dropped, vec![StackBlock::HeadChanged]);
    assert!(desk.lock().intent(&scope(3)).is_none());
    assert_eq!(block_on(confirm(&desk, &forge, &scope(3), &preview.fingerprint, NOW)), OpResult::Refused(vec![StackBlock::FingerprintMismatch]));
}

#[test]
fn us18_sc018_par_le_pupitre_b_revalidee_c_independante() {
    let desk = Mutex::new(StackDesk::default());
    let forge = three();
    let p = observe(&desk, &forge, 3).projection;
    for n in [2, 3] {
        assert!(desk.lock().squash_gate(&scope(3), &p, &pr(n)).is_err(), "zéro fusion aval");
    }
    let c_before = forge.with(|w| (w.pr(3).cloned(), w.tip("stack/c")));
    a_merged(&desk, &forge, true);
    let p = observe(&desk, &forge, 3).projection;
    let step = next_step(&p).cloned().unwrap();
    assert_eq!(step, Step::Retarget { pr: pr(2), to_base_ref: "main".into() });
    let preview = block_on(prepare(&desk, &forge, &scope(3), &step, NOW)).unwrap();
    let OpResult::Done(receipt) = block_on(confirm(&desk, &forge, &scope(3), &preview.fingerprint, NOW + 1)) else { panic!() };
    assert!(matches!(receipt.kind, ReceiptKind::Retargeted { .. }));
    let p = observe(&desk, &forge, 3).projection;
    assert!(p.layer(&pr(2)).unwrap().mergeable, "B revalidée sur sa nouvelle base");
    assert_eq!(desk.lock().squash_gate(&scope(3), &p, &pr(2)), Ok(()));
    assert!(desk.lock().squash_gate(&scope(3), &p, &pr(3)).is_err());
    assert_eq!(forge.with(|w| (w.pr(3).cloned(), w.tip("stack/c"))), c_before, "C n'est pas touchée par l'accord de B");
    assert_eq!(desk.lock().receipts_for(&scope(3)).count(), 1);
    let effects = forge.effects();
    assert_eq!((effects.squashes, effects.retargets, effects.children, effects.force_pushes, effects.rewrites), (1, 1, 0, 0, 0));
}

#[test]
fn us18_revalidation_apres_reciblage_automatique_sans_effet_distant() {
    let desk = Mutex::new(StackDesk::default());
    let forge = three();
    let _ = observe(&desk, &forge, 3);
    a_merged(&desk, &forge, false);
    // La forge recible B sur main d'elle-même : expliqué par la fusion de A, à revalider.
    forge.with(|w| w.apply(Change::Retarget { number: 2, base_ref: "main".into() }));
    let p = observe(&desk, &forge, 3).projection;
    assert_eq!(link(&p, 2), Link::Trunk);
    assert_eq!(next_step(&p), Some(&Step::Revalidate { pr: pr(2) }));
    let preview = block_on(prepare(&desk, &forge, &scope(3), &Step::Revalidate { pr: pr(2) }, NOW)).unwrap();
    assert!(preview.blocks.contains(&StackBlock::RewriteRequired { reintroduced: 2 }), "{:?}", preview.blocks);
    assert!(matches!(block_on(confirm(&desk, &forge, &scope(3), &preview.fingerprint, NOW)), OpResult::Refused(_)));
    // Après réécriture hors d'Inser, le nouvel aperçu est propre et la revalidation est locale.
    let a_head = desk.lock().inputs(&scope(3)).squashed[0].head_sha.clone();
    forge.with(|w| w.rebase_outside("stack/b", &a_head, "main"));
    let preview = block_on(prepare(&desk, &forge, &scope(3), &Step::Revalidate { pr: pr(2) }, NOW)).unwrap();
    assert!(preview.confirmable(), "{:?}", preview.blocks);
    assert_eq!(preview.kind, OpKind::Revalidate);
    assert!(matches!(block_on(confirm(&desk, &forge, &scope(3), &preview.fingerprint, NOW)), OpResult::Done(_)));
    let p = observe(&desk, &forge, 3).projection;
    assert!(p.layer(&pr(2)).unwrap().mergeable);
    assert_eq!(forge.effects().retargets, 0, "aucun effet distant");
}

#[test]
fn us18_reponse_perdue_relance_puis_relecture_sans_second_envoi() {
    let store = Storage::memory();
    let journal = StackJournal::new(store.clone(), "profil-test");
    let desk = Mutex::new(StackDesk::default());
    let forge = three();
    let _ = observe(&desk, &forge, 3);
    a_merged(&desk, &forge, true);
    let p = observe(&desk, &forge, 3).projection;
    let step = next_step(&p).cloned().unwrap();
    let preview = block_on(prepare(&desk, &forge, &scope(3), &step, NOW)).unwrap();
    forge.with(|w| w.faults.lose_reply = true);
    let result = block_on(confirm(&desk, &forge, &scope(3), &preview.fingerprint, NOW));
    assert!(result.unsettled());
    journal.save(&desk.lock()).unwrap();
    // Relance : l'issue reste à vérifier et bloque tout le reste.
    let (reloaded, warning) = journal.load(NOW + 10);
    assert!(warning.is_none());
    let desk = Mutex::new(reloaded);
    assert!(desk.lock().pending(&scope(3)).is_some());
    assert_eq!(block_on(prepare(&desk, &forge, &scope(3), &step, NOW)), Err(vec![StackBlock::MustReconcile]));
    assert_eq!(desk.lock().squash_gate(&scope(3), &p, &pr(2)), Err(vec![StackBlock::MustReconcile]));
    assert!(!desk.lock().dismiss(&scope(3)));
    forge.with(|w| w.faults.lose_reply = false);
    let settled = block_on(reconcile(&desk, &forge, &scope(3), NOW + 11)).unwrap();
    assert!(matches!(settled, OpResult::Done(_)), "{settled:?}");
    assert_eq!(forge.effects().retargets, 1, "un seul effet");
    assert_eq!(desk.lock().receipts().len(), 1);
    assert!(block_on(reconcile(&desk, &forge, &scope(3), NOW + 12)).is_none());
}

#[test]
fn us18_envoi_interrompu_par_fermeture_et_journal_illisible() {
    let store = Storage::memory();
    let journal = StackJournal::new(store.clone(), "profil-test");
    let desk = Mutex::new(StackDesk::default());
    let forge = three();
    let _ = observe(&desk, &forge, 3);
    a_merged(&desk, &forge, true);
    let p = observe(&desk, &forge, 3).projection;
    let preview = block_on(prepare(&desk, &forge, &scope(3), next_step(&p).unwrap(), NOW)).unwrap();
    desk.lock().begin(&scope(3), &preview.fingerprint, NOW).unwrap();
    journal.save(&desk.lock()).unwrap();
    let (reloaded, _) = journal.load(NOW + 1);
    assert!(matches!(reloaded.intent(&scope(3)).unwrap().stage, OpStage::Settled(OpResult::ToVerify { .. })));
    // Un autre profil a son propre journal.
    assert_eq!(StackJournal::new(store.clone(), "autre").load(NOW).0, StackDesk::default());
    let broken = StackJournal::new(Storage::memory(), "p");
    broken.store.set(&broken.key, "{pas du json").unwrap();
    let (empty, warning) = broken.load(NOW);
    assert_eq!(empty, StackDesk::default());
    assert!(warning.is_some());
    assert_eq!(broken.store.get(&broken.key).as_deref(), Some("{pas du json"), "rien n'est écrasé à la lecture");
}

#[test]
fn us18_verrou_aval_relu_pour_la_fusion_reelle() {
    let desk = SharedDesk::default();
    let forge = three();
    // A rouge : la fusion de C (PR de la portée) est refusée après relecture.
    let blocks = block_on(squash_gate_fresh(desk.mutex(), &forge, &scope(3), NOW)).unwrap_err();
    assert!(blocks.iter().any(|b| matches!(b, StackBlock::AncestorBlocked { .. })), "{blocks:?}");
    assert!(blocks.contains(&StackBlock::ParentOpen { parent: pr(2) }));
    // A seule, sur main : la pile ne la bloque pas (US17 garde ses propres contrôles).
    assert_eq!(block_on(squash_gate_fresh(desk.mutex(), &forge, &scope(1), NOW)), Ok(()));
    // Forge indisponible : refus, jamais d'accord par défaut.
    forge.with(|w| w.faults.unavailable = true);
    assert!(block_on(squash_gate_fresh(desk.mutex(), &forge, &scope(1), NOW)).is_err());
    assert_eq!(forge.effects().squashes, 0);
}

#[test]
fn us18_compte_ou_profil_differents_refusent_l_envoi() {
    let desk = Mutex::new(StackDesk::default());
    let forge = three();
    let _ = observe(&desk, &forge, 3);
    a_merged(&desk, &forge, true);
    let p = observe(&desk, &forge, 3).projection;
    let preview = block_on(prepare(&desk, &forge, &scope(3), next_step(&p).unwrap(), NOW)).unwrap();
    let other_profile = StackScope::new(&pr(3), ACCOUNT, "autre-profil").unwrap();
    assert!(matches!(block_on(confirm(&desk, &forge, &other_profile, &preview.fingerprint, NOW)), OpResult::Refused(b) if matches!(b[0], StackBlock::Scope(_))));
    let other_account = StackScope::new(&pr(3), "other-user", "profil-test").unwrap();
    assert_eq!(block_on(confirm(&desk, &forge, &other_account, &preview.fingerprint, NOW)), OpResult::Refused(vec![StackBlock::FingerprintMismatch]));
    assert!(desk.lock().squash_gate(&other_account, &p, &pr(2)).is_err(), "une projection d'un autre compte ne vaut pas");
    assert_eq!(forge.effects().retargets, 0);
}

#[test]
fn us18_le_journal_preserve_les_autres_processus_et_les_fichiers_illisibles() {
    let store = Storage::memory();
    let current = StackJournal::new(store.clone(), "profil-test");
    let other = StackJournal::new(store.clone(), "profil-test");
    let (initial, _) = other.load(NOW);
    let desk = Mutex::new(StackDesk::default());
    let forge = three();
    observe(&desk, &forge, 3);
    let expected = desk.lock().clone();
    assert_ne!(expected, initial);
    current.save(&expected).unwrap();
    assert!(other.save(&initial).is_err(), "ne doit pas écraser un changement non relu");
    assert_eq!(current.load(NOW).0, expected);
    store.set(&current.key, "illisible").unwrap();
    let (_, warning) = current.load(NOW);
    assert!(warning.is_some());
    assert!(current.save(&expected).is_err());
    assert_eq!(store.get(&current.key).as_deref(), Some("illisible"));
}

#[test]
fn us18_le_journal_est_durable_avant_toute_operation() {
    let store = Storage::memory();
    let journal = StackJournal::new(store.clone(), "profil-test");
    let desk = Mutex::new(StackDesk::default());
    let forge = three();
    let p = observe(&desk, &forge, 3).projection;
    let step = next_step(&p).unwrap();
    let preview = block_on(prepare(&desk, &forge, &scope(3), step, NOW)).unwrap();
    store.set_failing(Some("disque plein"));
    let send = || block_on(confirm_recorded(&desk, &forge, &scope(3), &preview.fingerprint, NOW, &journal));
    assert!(matches!(send(), OpResult::Refused(_)));
    assert_eq!(forge.effects().children, 0);
    store.set_failing(None);
    let shown = block_on(prepare(&desk, &forge, &scope(3), step, NOW)).unwrap();
    assert_eq!(shown.fingerprint, preview.fingerprint);
    assert!(matches!(send(), OpResult::Done(_)));
    // Coupure juste avant l’enregistrement de la réponse.
    let (fresh, warning) = StackJournal::new(store, "profil-test").load(NOW + 1);
    assert!(warning.is_none());
    assert!(fresh.pending(&scope(3)).is_some());
    assert_eq!(forge.effects().children, 1);
}
