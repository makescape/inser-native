//! T082 · Tête concurrente, règles inconnues, squash interdit, mise en file et réponse perdue
//! après succès, sur la forge de recette en mémoire (aucune commande, aucun réseau, aucun compte).

use super::recette::{Commit, Loss, RecetteForge};
use super::*;
use crate::i18n::{Language, with_language};

/// Un cas : l'altération du monde de recette et le blocage attendu.
type Case = (fn(&mut super::recette::World), Block);

const NOW: i64 = 1_800_000_000_000;

fn block_on<F: std::future::Future>(f: F) -> F::Output {
    futures::executor::block_on(f)
}

fn scope() -> SquashScope {
    SquashScope::new(&PrRef::github("acme", "app", 12).unwrap(), "synth-user", "task-a", "profil-test").unwrap()
}

fn view(forge: &RecetteForge) -> ForgeView {
    let reads = forge.with(|w| w.reads.len());
    let v = block_on(forge.observe(&scope())).unwrap();
    forge.with(|w| w.reads.truncate(reads));
    v
}

fn agreed(forge: &RecetteForge) -> SquashConsent {
    preview(&scope(), &view(forge), &forge.capabilities(), None).expect("admissible")
}

fn run(forge: &RecetteForge, consent: &SquashConsent) -> SquashResult {
    block_on(execute(forge, &scope(), consent, NOW))
}

fn refused(result: &SquashResult) -> &[Block] {
    match result {
        SquashResult::Refused(blocks) => blocks,
        other => panic!("refus attendu, obtenu {other:?}"),
    }
}

/// Aucun effet, aucune autre stratégie, la source intacte.
fn untouched(forge: &RecetteForge) {
    forge.with(|w| {
        assert_eq!(w.effects, 0);
        assert_eq!(w.target.len(), 1, "la cible n'a rien gagné");
        assert!(w.source.len() >= 3);
        assert!(w.source_exists && w.merged.is_none());
        assert!(w.mutations.iter().all(|m| m.contains("method=squash")), "{:?}", w.mutations);
    });
}

#[test]
fn squash_admissible_trois_commits_un_seul_commit_sur_la_cible() {
    let forge = RecetteForge::three_commits();
    let (base, head_tree, head) = forge.with(|w| (w.tip().sha.clone(), w.head().tree.clone(), w.head().sha.clone()));
    let consent = agreed(&forge);
    assert_eq!((consent.commits, consent.path, consent.strategy.as_str()), (3, SquashPath::Direct, "squash"));
    assert!(consent.intact());
    let result = run(&forge, &consent);
    let SquashResult::Merged(receipt) = &result else { panic!("{result:?}") };
    forge.with(|w| {
        assert_eq!(w.target.len(), 2, "un seul commit ajouté à la cible");
        let added = w.tip();
        assert_eq!(added.parents, vec![base.clone()], "un seul parent : un squash, pas un commit de fusion");
        assert_eq!(added.tree, head_tree);
        assert_eq!(added.sha, receipt.merged_commit);
        assert_eq!(w.source.len(), 3, "la source garde ses trois commits");
        assert!(w.source_exists, "aucune branche supprimée");
        assert_eq!(w.effects, 1);
        assert_eq!(w.mutations.len(), 1);
        assert!(w.mutations[0].starts_with("merge method=squash") && w.mutations[0].contains(&head) && w.mutations[0].contains(&base));
    });
    assert_eq!((receipt.base_sha_before.as_str(), receipt.head_sha.as_str()), (base.as_str(), head.as_str()));
    assert_eq!((receipt.path, receipt.source_kept, receipt.source_ref.as_str()), (SquashPath::Direct, true, "inser/task-a"));
    // Relu avant et après la mutation.
    assert_eq!(forge.with(|w| w.reads.len()), 2);
    // Le reçu sert à US18 et se garde.
    let json = serde_json::to_string(&result).unwrap();
    assert_eq!(serde_json::from_str::<SquashResult>(&json).unwrap(), result);
}

#[test]
fn squash_tete_concurrente_apres_apercu_arrete_sans_autre_strategie() {
    let forge = RecetteForge::three_commits();
    let consent = agreed(&forge);
    let new_head = forge.with(|w| w.push_head());
    let result = run(&forge, &consent);
    let blocks = refused(&result);
    // Un commit de plus change aussi leur nombre : une seule raison est dite, la vraie.
    assert_eq!(blocks[0], Block::HeadChanged { consented: consent.head_sha.clone(), current: new_head });
    assert!(!blocks.contains(&Block::ScopeChanged), "{blocks:?}");
    assert!(!result.merged());
    forge.with(|w| assert!(w.mutations.is_empty(), "rien n'est envoyé"));
    untouched(&forge);
}

#[test]
fn squash_tete_changee_entre_relecture_et_mutation_refusee_par_la_forge() {
    let forge = RecetteForge::three_commits();
    let consent = agreed(&forge);
    forge.with(|w| w.faults.move_head_after_observe = true);
    let result = run(&forge, &consent);
    assert_eq!(refused(&result), &[Block::Forge(ForgeRefusal::HeadMismatch)]);
    untouched(&forge);
    forge.with(|w| assert_eq!(w.mutations.len(), 1, "une seule tentative, aucune relance"));
}

#[test]
fn squash_base_qui_avance_est_refusee_avant_ou_par_la_forge() {
    let forge = RecetteForge::three_commits();
    let consent = agreed(&forge);
    forge.with(|w| w.advance_base());
    let blocks = refused(&run(&forge, &consent)).to_vec();
    assert!(matches!(blocks.as_slice(), [Block::BaseChanged { .. }]), "{blocks:?}");
    forge.with(|w| assert!(w.mutations.is_empty()));

    // La condition sur la tête ne fige pas la base : la forge de recette la vérifie atomiquement.
    let forge = RecetteForge::three_commits();
    let consent = agreed(&forge);
    forge.with(|w| w.faults.move_base_after_observe = true);
    assert_eq!(refused(&run(&forge, &consent)), &[Block::Forge(ForgeRefusal::BaseMismatch)]);
    forge.with(|w| {
        assert_eq!(w.effects, 0);
        assert_eq!(w.target.len(), 2, "seul l'autre commit est arrivé");
        assert!(w.merged.is_none() && w.source_exists);
    });
}

#[test]
fn squash_regles_ou_exigences_inconnues_bloquent() {
    let cases: Vec<Case> = vec![
        (|w| w.rules.unknown = vec!["merge_window".into()], Block::RulesUnknown(vec!["merge_window".into()])),
        (|w| w.rules.squash = Allowance::Unknown, Block::SquashUnknown),
        (|w| w.rules.queue = Requirement::Unknown, Block::QueueUnknown),
        (|w| w.checks = Gate::Unknown, Block::ChecksUnknown),
        (|w| w.reviews = Gate::Unknown, Block::ReviewsUnknown),
        (|w| w.threads = Gate::Unknown, Block::ThreadsUnknown),
        (|w| w.mergeable = Mergeability::Unknown, Block::MergeabilityUnknown),
        (|w| w.permission = Permission::Unknown, Block::PermissionUnknown),
    ];
    for (change, expected) in cases {
        // Inconnue à l'aperçu : aucun consentement.
        let forge = RecetteForge::three_commits();
        forge.with(change);
        let blocks = preview(&scope(), &view(&forge), &forge.capabilities(), None).unwrap_err();
        assert!(blocks.contains(&expected), "{expected:?} absent de {blocks:?}");
        // Devenue inconnue après l'aperçu : l'ancien récapitulatif s'arrête.
        let forge = RecetteForge::three_commits();
        let consent = agreed(&forge);
        forge.with(change);
        let result = run(&forge, &consent);
        assert!(refused(&result).contains(&expected), "{expected:?} absent de {result:?}");
        forge.with(|w| assert!(w.mutations.is_empty()));
        untouched(&forge);
    }
}

#[test]
fn squash_interdit_aucune_autre_methode_n_est_choisie() {
    // Interdit dès l'aperçu.
    let forge = RecetteForge::three_commits();
    forge.with(|w| w.forbid_squash());
    let blocks = preview(&scope(), &view(&forge), &forge.capabilities(), None).unwrap_err();
    assert_eq!(blocks, vec![Block::SquashForbidden]);

    // Interdit après l'aperçu : nouvelle révision des règles.
    let forge = RecetteForge::three_commits();
    let consent = agreed(&forge);
    forge.with(|w| w.forbid_squash());
    let blocks = refused(&run(&forge, &consent)).to_vec();
    assert!(blocks.contains(&Block::SquashForbidden) && blocks.contains(&Block::RulesChanged), "{blocks:?}");
    untouched(&forge);

    // Interdit côté forge entre la relecture et la mutation.
    let forge = RecetteForge::three_commits();
    let consent = agreed(&forge);
    forge.with(|w| w.faults.forbid_squash_after_observe = true);
    assert_eq!(refused(&run(&forge, &consent)), &[Block::Forge(ForgeRefusal::SquashNotAllowed)]);
    untouched(&forge);
    forge.with(|w| assert_eq!(w.mutations.len(), 1));
}

#[test]
fn squash_file_obligatoire_resultat_differe_puis_recu_final() {
    let forge = RecetteForge::with_queue();
    let consent = agreed(&forge);
    assert_eq!(consent.path, SquashPath::Queue);
    let result = run(&forge, &consent);
    assert_eq!(result, SquashResult::Queued { head_sha: consent.head_sha.clone(), position: Some(2), at_ms: NOW });
    assert!(!result.merged() && result.unsettled());
    forge.with(|w| {
        assert_eq!(w.target.len(), 1, "en file : rien sur la cible");
        assert!(w.mutations.len() == 1 && w.mutations[0].starts_with("enqueue method=squash"));
    });
    // Relu avant l'issue : toujours en file, aucune nouvelle inscription.
    assert!(matches!(block_on(reconcile(&forge, &consent, NOW + 1)), SquashResult::Queued { position: Some(2), .. }));
    // Une nouvelle confirmation est refusée : déjà en file.
    assert!(refused(&run(&forge, &consent)).contains(&Block::AlreadyQueued));
    forge.with(|w| assert_eq!(w.mutations.len(), 1));
    // La file fusionne : le reçu final vient de la relecture.
    forge.land_queue().unwrap();
    let SquashResult::Merged(receipt) = block_on(reconcile(&forge, &consent, NOW + 2)) else { panic!() };
    assert_eq!((receipt.path, receipt.source_kept), (SquashPath::Queue, true));
    forge.with(|w| {
        assert_eq!(w.target.len(), 2);
        assert_eq!(w.tip().parents.len(), 1);
        assert_eq!(w.source.len(), 3);
    });
}

#[test]
fn squash_file_obligatoire_sans_garantie_ne_bascule_jamais_en_direct() {
    let forge = RecetteForge::with_queue();
    let consent = agreed(&forge);
    forge.with(|w| w.caps.queue_squash_head = false);
    let blocks = refused(&run(&forge, &consent)).to_vec();
    assert!(blocks.contains(&Block::QueueUnsupported), "{blocks:?}");
    forge.with(|w| assert!(w.mutations.is_empty()));
    // La file devient obligatoire après un aperçu direct : la voie a changé.
    let forge = RecetteForge::three_commits();
    let consent = agreed(&forge);
    forge.with(|w| {
        w.rules.queue = Requirement::Required;
        w.rules.revision = "rules-2".into();
    });
    let blocks = refused(&run(&forge, &consent)).to_vec();
    assert!(blocks.contains(&Block::PathChanged) && blocks.contains(&Block::RulesChanged), "{blocks:?}");
    untouched(&forge);
}

#[test]
fn squash_reponse_perdue_apres_succes_relue_sans_repetition() {
    let forge = RecetteForge::three_commits();
    let consent = agreed(&forge);
    forge.with(|w| w.faults.lose_reply = Some(Loss::AfterEffect));
    let result = run(&forge, &consent);
    assert!(matches!(result, SquashResult::ToVerify { .. }), "{result:?}");
    assert!(!result.merged() && result.unsettled());
    // La relecture tombe aussi : toujours à vérifier.
    forge.with(|w| w.faults.fail_observe = 1);
    assert!(matches!(block_on(reconcile(&forge, &consent, NOW + 1)), SquashResult::ToVerify { .. }));
    // Rouverte : l'état distant est relu, la fusion est constatée une seule fois.
    let SquashResult::Merged(receipt) = block_on(reconcile(&forge, &consent, NOW + 2)) else { panic!() };
    assert_eq!(receipt.merged_commit, forge.with(|w| w.tip().sha.clone()));
    // Confirmer à nouveau l'ancien récapitulatif ne fusionne rien de plus.
    let again = run(&forge, &consent);
    assert!(refused(&again).iter().any(|b| matches!(b, Block::AlreadyMerged { .. })), "{again:?}");
    forge.with(|w| {
        assert_eq!((w.effects, w.mutations.len(), w.target.len()), (1, 1, 2));
        assert!(w.source_exists && w.source.len() == 3);
    });
}

#[test]
fn squash_fusion_acceptee_relue_jusqu_a_la_voir_sans_nouvelle_mutation() {
    // GH2 : GitHub accepte le PUT, mais la relecture suivante montre encore la PR ouverte. La
    // confirmation relit aussitôt, dans une limite fixe, au lieu de rendre « à vérifier ».
    let forge = RecetteForge::three_commits();
    let consent = agreed(&forge);
    forge.with(|w| w.faults.stale_after_merge = CONFIRM_READS as u32 - 1);
    let result = run(&forge, &consent);
    let SquashResult::Merged(receipt) = &result else { panic!("{result:?}") };
    forge.with(|w| {
        assert_eq!(receipt.merged_commit, w.tip().sha);
        assert_eq!((w.effects, w.mutations.len()), (1, 1), "aucune nouvelle mutation");
        // Une lecture avant l'écriture, puis CONFIRM_READS relectures au plus.
        assert_eq!(w.reads.len(), 1 + CONFIRM_READS, "{:?}", w.reads);
    });
}

#[test]
fn squash_fusion_acceptee_toujours_invisible_bornee_puis_a_verifier() {
    let forge = RecetteForge::three_commits();
    let consent = agreed(&forge);
    forge.with(|w| w.faults.stale_after_merge = 10);
    let result = run(&forge, &consent);
    assert!(matches!(result, SquashResult::ToVerify { .. }) && result.unsettled(), "{result:?}");
    forge.with(|w| {
        assert_eq!(w.reads.len(), 1 + CONFIRM_READS, "relectures bornées : {:?}", w.reads);
        assert_eq!(w.mutations.len(), 1, "jamais de seconde mutation");
    });
    // Une relecture ultérieure (bouton « Relire ») conclut, sans rien renvoyer.
    forge.with(|w| w.faults.stale_after_merge = 0);
    assert!(block_on(reconcile(&forge, &consent, NOW + 1)).merged());
    forge.with(|w| assert_eq!(w.mutations.len(), 1));
}

#[test]
fn squash_transport_phase_signale_l_envoi_puis_l_acceptation_sans_rien_changer() {
    use std::sync::Mutex;
    let inner = Arc::new(RecetteForge::three_commits());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    let forge = PhasedForge::new(inner.clone(), move |p| log.lock().unwrap().push(p));
    let consent = agreed(&inner);
    assert!(seen.lock().unwrap().is_empty(), "une lecture ne change pas la phase");
    let result = block_on(execute(&forge, &scope(), &consent, NOW));
    let SquashResult::Merged(receipt) = &result else { panic!("{result:?}") };
    assert_eq!(*seen.lock().unwrap(), [SendPhase::Sending, SendPhase::Accepted { commit: Some(receipt.merged_commit.clone()) }]);
    inner.with(|w| assert_eq!((w.effects, w.mutations.len()), (1, 1)));
    // Un refus certain n'annonce aucune acceptation.
    let inner = Arc::new(RecetteForge::three_commits());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    let forge = PhasedForge::new(inner.clone(), move |p| log.lock().unwrap().push(p));
    let consent = agreed(&inner);
    inner.with(|w| w.faults.forbid_squash_after_observe = true);
    // L'aperçu a été lu ; la forge change ses règles après la relecture de la confirmation.
    let refused_result = block_on(execute(&forge, &scope(), &consent, NOW));
    assert!(!refused_result.merged(), "{refused_result:?}");
    assert!(!seen.lock().unwrap().iter().any(|p| matches!(p, SendPhase::Accepted { .. })), "{:?}", seen.lock().unwrap());
}

#[test]
fn squash_reponse_perdue_avant_effet_rien_n_est_applique() {
    let forge = RecetteForge::three_commits();
    let consent = agreed(&forge);
    forge.with(|w| w.faults.lose_reply = Some(Loss::BeforeEffect));
    assert!(matches!(run(&forge, &consent), SquashResult::ToVerify { .. }));
    assert_eq!(block_on(reconcile(&forge, &consent, NOW + 1)), SquashResult::NotApplied);
    untouched(&forge);
    forge.with(|w| assert_eq!(w.mutations.len(), 1, "aucune relance aveugle"));
}

/// Un tiers fusionne la PR par rebase après une réponse perdue : la pointe rebasée n'a qu'un
/// parent, comme un squash, mais elle ne prouve pas la stratégie.
fn rebase_merged_by_someone_else(forge: &RecetteForge) -> String {
    forge.with(|w| {
        let mut parent = w.tip().sha.clone();
        for (n, commit) in w.source.clone().into_iter().enumerate() {
            let sha = format!("{:08x}{}", 900 + n, "e".repeat(32));
            w.target.push(Commit { sha: sha.clone(), parents: vec![parent], tree: commit.tree, message: commit.message });
            parent = sha;
        }
        w.merged = Some(parent.clone());
        w.open = false;
        parent
    })
}

#[test]
fn squash_relecture_d_une_fusion_par_rebase_d_un_tiers_reste_a_verifier() {
    let forge = RecetteForge::three_commits();
    let consent = agreed(&forge);
    forge.with(|w| w.faults.lose_reply = Some(Loss::BeforeEffect));
    assert!(matches!(run(&forge, &consent), SquashResult::ToVerify { .. }));
    let tip = rebase_merged_by_someone_else(&forge);
    forge.with(|w| {
        assert_eq!(w.target.len(), 4, "trois commits rebasés sur la cible");
        assert_eq!(w.tip().parents.len(), 1, "la pointe rebasée n'a qu'un parent");
        assert_eq!(w.tip().sha, tip);
    });
    let result = block_on(reconcile(&forge, &consent, NOW + 1));
    assert!(matches!(result, SquashResult::ToVerify { .. }), "faux reçu de squash : {result:?}");
    assert!(!result.merged() && result.unsettled());
    with_language(Language::French, || {
        let SquashResult::ToVerify { reason } = block_on(reconcile(&forge, &consent, NOW + 2)) else { panic!() };
        assert!(reason.contains("squash"), "{reason}");
    });
    forge.with(|w| assert_eq!(w.mutations.len(), 1, "aucune relance aveugle"));
}

#[test]
fn squash_relecture_sans_commit_annonce_sur_une_base_qui_a_avance_reste_a_verifier() {
    // Un squash réel posé sur une base qui a avancé, accusé perdu : son unique parent n'est plus
    // la base consentie, rien ne distingue ce cas de la pointe d'un rebase.
    let forge = RecetteForge::three_commits();
    let consent = agreed(&forge);
    forge.with(|w| {
        w.caps.atomic_base = false;
        w.advance_base();
    });
    forge.with(|w| {
        let sha = format!("{:08x}{}", 950, "d".repeat(32));
        let (parent, tree) = (w.tip().sha.clone(), w.head().tree.clone());
        w.target.push(Commit { sha: sha.clone(), parents: vec![parent], tree, message: "squash".into() });
        w.merged = Some(sha);
        w.open = false;
    });
    let result = block_on(reconcile(&forge, &consent, NOW + 1));
    assert!(matches!(result, SquashResult::ToVerify { .. }), "{result:?}");
    // Une PR d'un seul commit : tout résultat à un parent équivaut à un squash, le parent est la
    // base réelle d'avant la fusion.
    let forge = RecetteForge::three_commits();
    forge.with(|w| w.source.truncate(1));
    let consent = agreed(&forge);
    assert_eq!(consent.commits, 1);
    let base = forge.with(|w| w.advance_base());
    let tip = rebase_merged_by_someone_else(&forge);
    let SquashResult::Merged(receipt) = block_on(reconcile(&forge, &consent, NOW + 1)) else { panic!() };
    assert_eq!((receipt.base_sha_before, receipt.merged_commit), (base, tip));
}

#[test]
fn squash_inscription_en_file_perdue_relue_sans_seconde_inscription() {
    let forge = RecetteForge::with_queue();
    let consent = agreed(&forge);
    forge.with(|w| w.faults.lose_reply = Some(Loss::AfterEffect));
    assert!(matches!(run(&forge, &consent), SquashResult::ToVerify { .. }));
    assert!(matches!(block_on(reconcile(&forge, &consent, NOW + 1)), SquashResult::Queued { position: Some(2), .. }));
    forge.with(|w| assert_eq!((w.effects, w.queue.len(), w.mutations.len()), (1, 2, 1)));
}

#[test]
fn squash_relecture_apres_tete_changee_ne_conclut_pas_a_notre_fusion() {
    let forge = RecetteForge::three_commits();
    let consent = agreed(&forge);
    forge.with(|w| w.faults.lose_reply = Some(Loss::BeforeEffect));
    run(&forge, &consent);
    forge.with(|w| w.push_head());
    let blocks = refused(&block_on(reconcile(&forge, &consent, NOW))).to_vec();
    assert!(matches!(blocks.as_slice(), [Block::HeadChanged { .. }]), "{blocks:?}");
}

#[test]
fn squash_sans_verrou_de_base_la_voie_directe_reste_possible_sauf_politique_de_base_immuable() {
    // Le contrat de fusion de GitHub ne fige pas la base : sans politique qui l'exige, la voie
    // directe conditionnée par la tête reste admissible.
    let forge = RecetteForge::three_commits();
    forge.with(|w| w.caps.atomic_base = false);
    let consent = preview(&scope(), &view(&forge), &forge.capabilities(), None).expect("tête conditionnée suffit");
    assert_eq!(consent.path, SquashPath::Direct);
    // Une politique imposant une base à jour, sans garantie serveur : bloquée, motivée.
    forge.with(|w| w.rules.unknown = vec![Unproven::BaseLock.marker()]);
    assert_eq!(preview(&scope(), &view(&forge), &forge.capabilities(), None).unwrap_err(), vec![Block::BaseLockUnavailable]);
    forge.with(|w| w.rules.unknown = vec![Unproven::BaseLockUnknown.marker()]);
    assert_eq!(preview(&scope(), &view(&forge), &forge.capabilities(), None).unwrap_err(), vec![Block::BaseLockUnknown]);
    // Avec une garantie atomique de la forge, la même politique est tenue côté serveur.
    forge.with(|w| w.caps.atomic_base = true);
    assert!(preview(&scope(), &view(&forge), &forge.capabilities(), None).is_ok());
    forge.with(|w| {
        w.rules.unknown.clear();
        w.caps.conditional_head = false;
    });
    assert_eq!(preview(&scope(), &view(&forge), &forge.capabilities(), None).unwrap_err(), vec![Block::ConditionalMergeUnavailable]);
}

#[test]
fn squash_transport_de_production_sans_lien_lit_mais_n_ecrit_jamais() {
    // Un lanceur qui refuse tout : il prouve qu'aucune commande ne part sans lien ni profil réel.
    let runner = super::super::ForgeDouble(Arc::new(|_: &crate::backend::ExecRequest| crate::backend::ExecOutput {
        stdout: Vec::new(),
        stderr: b"gh: Not Found (HTTP 404)\n".to_vec(),
        code: Some(1),
        timed_out: false,
        cancelled: false,
    }));
    let gh = GhSquashForge::new(Arc::new(runner), crate::session_panel::pr_link::ForgeTools::default(), ForgeProfile::Real, None);
    assert_eq!(gh.capabilities(), github::CAPABILITIES);
    assert!(gh.capabilities().conditional_head && !gh.capabilities().atomic_base && !gh.capabilities().queue_squash_head);
    let forge = RecetteForge::three_commits();
    let consent = agreed(&forge);
    assert_eq!(block_on(gh.merge_consented(&scope(), &consent)), Err(ForgeError::Unsupported(production_refusal())));
    // Une lecture impossible est un motif de lecture, pas un refus de principe.
    let result = block_on(execute(&gh, &scope(), &consent, NOW));
    assert!(matches!(refused(&result), [Block::Unavailable(_)]), "{result:?}");
    assert!(matches!(block_on(reconcile(&gh, &consent, NOW)), SquashResult::ToVerify { .. }));
    // Avec ses capacités et sans politique de base à jour, la voie directe est admissible.
    assert_eq!(preview(&scope(), &view(&forge), &gh.capabilities(), None).unwrap().path, SquashPath::Direct);
    with_language(Language::French, || assert!(production_refusal().contains("Rien n’a été envoyé")));
    with_language(Language::English, || assert!(production_refusal().contains("Nothing was sent")));
}

#[test]
fn squash_recette_selectionnable_seulement_sous_les_trois_conditions() {
    assert!(recette_requested_with(true, Some("mock"), Some("us17")));
    assert!(!recette_requested_with(false, Some("mock"), Some("us17")), "sans la feature automation");
    assert!(!recette_requested_with(true, None, Some("us17")), "sans INSER_HARNESS=mock");
    assert!(!recette_requested_with(true, Some("real"), Some("us17")));
    assert!(!recette_requested_with(true, Some("mock"), None), "D33 seul (INSER_MOCK_FORGE=review) : pas de double de fusion");
    assert!(!recette_requested_with(true, Some("mock"), Some("review")));
    // Les tests de la bibliothèque sont compilés sans `automation` : le transport est celui de
    // production, sans lien (aucune commande n'est lancée ici).
    assert!(!recette_requested());
    assert_eq!(squash_forge().capabilities(), github::CAPABILITIES);
}

#[test]
fn squash_portee_compte_session_profil_et_empreinte() {
    let forge = RecetteForge::three_commits();
    let consent = agreed(&forge);
    // Une autre session ou un autre profil ne réutilise pas ce consentement.
    let other = SquashScope { session: "task-b".into(), ..scope() };
    assert!(refused(&block_on(execute(&forge, &other, &consent, NOW))).contains(&Block::ScopeChanged));
    let other = SquashScope { profile: "autre".into(), ..scope() };
    assert!(refused(&block_on(execute(&forge, &other, &consent, NOW))).contains(&Block::ScopeChanged));
    // La forge répond avec un autre compte.
    forge.with(|w| w.account = "intrus".into());
    let blocks = refused(&run(&forge, &consent)).to_vec();
    assert!(blocks.contains(&Block::AccountChanged { expected: "synth-user".into(), actual: "intrus".into() }), "{blocks:?}");
    forge.with(|w| w.account = "synth-user".into());
    // Un consentement modifié après l'aperçu est refusé.
    let mut tampered = consent.clone();
    tampered.rules_revision = "rules-0".into();
    assert!(refused(&run(&forge, &tampered)).contains(&Block::FingerprintMismatch));
    let mut tampered = consent.clone();
    tampered.strategy = "merge".into();
    assert!(refused(&run(&forge, &tampered)).contains(&Block::FingerprintMismatch));
    untouched(&forge);
    // Hôte autre que github.com.
    let mut pr = PrRef::github("acme", "app", 12).unwrap();
    pr.host = "ghe.example:8443".into();
    assert_eq!(SquashScope::new(&pr, "synth-user", "s", "p"), Err(Block::Host));
}

#[test]
fn squash_message_relu_configurable_ou_fixe() {
    let forge = RecetteForge::three_commits();
    let edited = SquashMessage { title: "Tâche A\u{202E} relue\u{0007}".into(), body: "Ligne 1\nLigne 2".into(), configurable: true };
    let consent = preview(&scope(), &view(&forge), &forge.capabilities(), Some(&edited)).unwrap();
    assert_eq!(consent.message.title, "Tâche A relue", "texte tiers nettoyé");
    assert!(matches!(run(&forge, &consent), SquashResult::Merged(_)));
    forge.with(|w| assert_eq!(w.tip().message, "Tâche A relue\n\nLigne 1\nLigne 2"));

    // Fixé par la forge : présenté, jamais remplacé.
    let forge = RecetteForge::three_commits();
    forge.with(|w| w.message_configurable = false);
    let v = view(&forge);
    let blocks = preview(&scope(), &v, &forge.capabilities(), Some(&edited)).unwrap_err();
    assert_eq!(blocks, vec![Block::MessageNotConfigurable]);
    let consent = preview(&scope(), &v, &forge.capabilities(), None).unwrap();
    assert!(!consent.message.configurable);
    assert_eq!(consent.message.title, "Session acme (#12)");
    assert!(matches!(run(&forge, &consent), SquashResult::Merged(_)));
    let empty = SquashMessage { title: "  ".into(), body: String::new(), configurable: true };
    assert!(preview(&scope(), &view(&RecetteForge::three_commits()), &forge.capabilities(), Some(&empty)).unwrap_err().contains(&Block::MessageInvalid));
}

#[test]
fn squash_conditions_de_la_forge_et_provenance_de_la_ci() {
    let cases: Vec<Case> = vec![
        (|w| w.checks_on_head = false, Block::ChecksOtherRevision { tested: None }),
        (|w| w.checks = Gate::Blocked, Block::ChecksFailing),
        (|w| w.checks = Gate::Pending, Block::ChecksPending),
        (|w| w.reviews = Gate::Blocked, Block::ReviewsMissing),
        (|w| w.threads = Gate::Blocked, Block::ThreadsOpen),
        (|w| w.mergeable = Mergeability::Conflicting, Block::Conflict),
        (|w| w.draft = true, Block::Draft),
        (|w| w.permission = Permission::Denied, Block::PermissionDenied),
        (|w| w.permission = Permission::BypassOnly, Block::AdminBypassOnly),
        (|w| w.open = false, Block::NotOpen),
    ];
    for (change, expected) in cases {
        let forge = RecetteForge::three_commits();
        forge.with(change);
        let blocks = preview(&scope(), &view(&forge), &forge.capabilities(), None).unwrap_err();
        let found = blocks.iter().any(|b| match (b, &expected) {
            (Block::ChecksOtherRevision { .. }, Block::ChecksOtherRevision { .. }) => true,
            _ => *b == expected,
        });
        assert!(found, "{expected:?} absent de {blocks:?}");
    }
    // Aucune option de contournement ni de suppression de branche dans les requêtes.
    let forge = RecetteForge::three_commits();
    let c = agreed(&forge);
    let request = merge_request(&c);
    let json = serde_json::to_string(&request).unwrap().to_ascii_lowercase();
    assert!(!json.contains("bypass") && !json.contains("delete") && !json.contains("admin"), "{json}");
    assert_eq!(request.merge_method, "squash");
}

#[test]
fn squash_motifs_en_anglais_et_en_francais() {
    with_language(Language::English, || {
        assert!(Block::SquashForbidden.text().contains("No other method is used"));
        assert!(Block::MustReconcile.text().contains("Read the pull request again"));
        assert!(Block::HeadChanged { consented: "a".repeat(40), current: "b".repeat(40) }.text().starts_with("The head changed from aaaaaaa to bbbbbbb"));
    });
    with_language(Language::French, || {
        assert!(Block::SquashForbidden.text().contains("Aucune autre méthode n’est utilisée"));
        assert!(Block::BaseLockUnavailable.text().contains("ne peut pas figer la base"));
        assert!(Block::AdminBypassOnly.text().contains("ne contourne jamais"));
    });
}
