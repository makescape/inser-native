//! US33 : déroulé complet sur le double strict, sans GPUI. Nominal, conflit, borne, échec,
//! refus, données manquantes, coupure, reçu incomplet, retour sur la mission, activations
//! multiples et compteurs.

use std::collections::BTreeMap;

use super::double::{Fault, MISSION, Us33Host, compatible_route, conflicting_route, default_limits};
use super::*;
use crate::harness::assembly::{AssemblyHost, AttemptOutcome, CheckSpec, LimitOffer, LimitUnit, RETIRED};

fn host_of(h: &Us33Host) -> Option<&dyn AssemblyHost> {
    Some(h)
}

/// Relit, valide la version vue, assemble, contrôle.
fn verified(flow: &mut AssemblyFlow, h: &Us33Host) {
    flow.refresh(host_of(h)).unwrap();
    let p = flow.proposal().unwrap().clone();
    assert!(p.ready(), "{:?}", p.blockers());
    assert_eq!(flow.status(), FlowStatus::AwaitingAgreement);
    assert!(flow.agree(p.version(), p.digest()).unwrap());
    assert_eq!(flow.assemble(host_of(h)), Ok(true));
    assert_eq!(flow.status(), FlowStatus::Copied);
    assert_eq!(flow.run_checks(host_of(h)), Ok(true));
    assert_eq!(flow.status(), FlowStatus::Verified);
}

fn no_retired(h: &Us33Host) {
    for call in h.calls() {
        assert!(!RETIRED.contains(&call.as_str()) && !call.contains("plan_assembly") && !call.contains("budget_pool"), "{call}");
    }
}

// AC-33.1, SC-033 : A et B ont réussi, C dépend d'eux. Validée, la copie passe les contrôles :
// C démarre sur l'état assemblé vérifié, le projet et les sources sont inchangés, une preuve
// identifie chaque contribution.
#[test]
fn assembly_ac_33_1_dependant_sur_la_copie_verifiee_sources_inchangees() {
    let h = Us33Host::compatible();
    let (project, a1, b1) = (h.project(), h.attempt_files("a", 1).unwrap(), h.attempt_files("b", 1).unwrap());
    let mut flow = AssemblyFlow::new(MISSION);
    flow.refresh(host_of(&h)).unwrap();
    let p = flow.proposal().unwrap().clone();
    // Proposition : prérequis, tentatives retenues, contrôles, plafonds.
    assert_eq!(p.version(), 1);
    assert_eq!(p.prerequisites()[0].dependent, "c");
    assert_eq!(p.prerequisites()[0].after, ["a", "b"]);
    assert_eq!(p.retained().iter().map(|r| (r.node.as_str(), r.attempt)).collect::<Vec<_>>(), [("a", 1), ("b", 1)]);
    assert_eq!(p.checks()[0].command, "cargo test --offline");
    assert_eq!(p.limit_requests().len(), 1, "seul le plafond ferme est réservé, le coût inconnu ne l'est pas");
    assert!(flow.admission("c").contains(&Refusal::NoCopy));
    assert_eq!(flow.admit(host_of(&h), "c"), Err(Refusal::NoCopy));
    assert_eq!(flow.admission("a"), [Refusal::NotDependent, Refusal::NoCopy]);

    verified(&mut flow, &h);
    assert!(flow.admission("c").is_empty());
    assert_eq!(flow.admit(host_of(&h), "c"), Ok(true));
    assert_eq!(flow.status(), FlowStatus::Admitted);

    let copy = flow.copy().unwrap().clone();
    let starts = h.starts();
    assert_eq!(starts.len(), 1);
    assert_eq!((starts[0].0.as_str(), starts[0].1.as_str()), ("c", copy.digest.as_str()));
    assert_eq!(starts[0].2, h.copy_files(&copy.copy_id).unwrap(), "C reçoit exactement la copie");
    assert!(starts[0].2["src/lib.rs"].contains("pub mod schema;") && starts[0].2["src/lib.rs"].contains("pub mod route;"));
    assert_eq!(h.project(), project, "le projet n'est jamais modifié");
    assert_eq!((h.attempt_files("a", 1).unwrap(), h.attempt_files("b", 1).unwrap()), (a1, b1), "sources inchangées");
    assert_eq!(copy.contributions.iter().map(|c| (c.node.as_str(), c.attempt)).collect::<Vec<_>>(), [("a", 1), ("b", 1)]);
    assert!(copy.contributions.iter().all(|c| !c.checkpoint.is_empty() && c.digest.len() == 64));
    assert!(copy.path.starts_with("assemblies/"));
    assert!(matches!(&flow.checks()[0].1, CheckState::Passed(proof) if proof.copy_digest == copy.digest));
    assert_eq!(h.reservations(), 1);
    assert_eq!(h.pool()["tokens"], 300_000, "200 000 jetons réservés");
    no_retired(&h);
}

// Plusieurs activations : un seul accord, une seule copie, un seul contrôle, un seul départ.
#[test]
fn assembly_activations_multiples_un_seul_effet_et_compteurs() {
    let h = Us33Host::compatible();
    let mut flow = AssemblyFlow::new(MISSION);
    verified(&mut flow, &h);
    let p = flow.proposal().unwrap().clone();
    assert_eq!(flow.agree(p.version(), p.digest()), Ok(false));
    assert_eq!(flow.assemble(host_of(&h)), Ok(false));
    assert_eq!(flow.run_checks(host_of(&h)), Ok(false));
    assert_eq!(flow.admit(host_of(&h), "c"), Ok(true));
    assert_eq!(flow.admit(host_of(&h), "c"), Ok(false));
    flow.refresh(host_of(&h)).unwrap();
    assert_eq!(flow.proposal().unwrap().version(), 1, "même retenue : même version");
    assert_eq!((h.count("materialize"), h.count("check"), h.count("start_dependent"), h.count("reserve")), (1, 1, 1, 1));
    assert_eq!((h.copies(), h.reservations(), h.starts().len()), (1, 1, 1));
    let c = flow.counters();
    assert_eq!((c.materializes, c.checks, c.starts, c.reserves, c.proposals), (1, 1, 1, 1, 1));
}

// AC-33.2 : B entre en conflit. Les dépendants restent bloqués ; la nouvelle tentative de B
// produit une nouvelle version, la précédente reste lisible ; puis le résultat assemblé est
// vérifié.
#[test]
fn assembly_ac_33_2_conflit_nouvelle_tentative_nouvelle_version() {
    let h = Us33Host::conflicting();
    let mut flow = AssemblyFlow::new(MISSION);
    flow.refresh(host_of(&h)).unwrap();
    let v1 = flow.proposal().unwrap().clone();
    assert_eq!(flow.status(), FlowStatus::Blocked);
    assert!(matches!(v1.blockers(), [Blocker::Conflict(c)] if c.path == "src/lib.rs" && c.nodes == ["a", "b"] && c.line == 2));
    assert_eq!(v1.expected(), None);
    assert_eq!(flow.agree(v1.version(), v1.digest()), Err(Refusal::Blocked));
    assert_eq!(flow.assemble(host_of(&h)), Err(Refusal::Blocked));
    assert!(flow.admission("c").contains(&Refusal::Blocked));
    assert_eq!(flow.admit(host_of(&h), "c"), Err(Refusal::Blocked));
    assert_eq!(v1.retryable(), ["b"]);
    assert_eq!(flow.retry(host_of(&h), "a"), Err(Refusal::NotRetryable));

    assert_eq!(flow.retry(host_of(&h), "b"), Ok(2));
    let v2 = flow.proposal().unwrap().clone();
    assert_eq!((v2.version(), v2.supersedes()), (2, Some(1)));
    assert_ne!(v2.digest(), v1.digest());
    assert_eq!(flow.history().len(), 1);
    assert_eq!(flow.history()[0].proposal, v1, "la proposition caduque reste lisible telle quelle");
    assert_eq!(flow.history()[0].by, 2);
    let attempts: Vec<(u32, bool)> = flow.attempts("b").iter().map(|a| (a.attempt, a.files == conflicting_route())).collect();
    assert_eq!(attempts, [(1, true), (2, false)], "la tentative précédente reste lisible");
    // L'ancienne version ne peut plus être validée.
    assert_eq!(flow.agree(v1.version(), v1.digest()), Err(Refusal::ProposalChanged));
    assert!(flow.admission("c").contains(&Refusal::NoCopy));
    verified(&mut flow, &h);
    assert_eq!(flow.admit(host_of(&h), "c"), Ok(true));
    assert_eq!(h.copies(), 1);
    no_retired(&h);
}

// AC-33.2 : un nouveau résultat rend la proposition vérifiée caduque ; son contrôle devient
// obsolète, le dépendant reste bloqué jusqu'à une nouvelle vérification.
#[test]
fn assembly_ac_33_2_nouveau_resultat_rend_la_proposition_et_le_controle_caducs() {
    let h = Us33Host::compatible();
    let mut flow = AssemblyFlow::new(MISSION);
    verified(&mut flow, &h);
    let old_copy = flow.copy().unwrap().clone();
    let mut files = compatible_route();
    files.insert("src/route.rs".into(), "pub fn route() -> &'static str { \"/export/v2\" }\n".into());
    assert_eq!(h.push_result("b", AttemptOutcome::Succeeded, files), 2);
    flow.refresh(host_of(&h)).unwrap();
    assert_eq!(flow.proposal().unwrap().version(), 2);
    assert!(flow.copy().is_none());
    assert!(matches!(&flow.checks()[0].1, CheckState::Obsolete(p) if p.copy_digest == old_copy.digest));
    assert_eq!(flow.history()[0].copy.as_ref(), Some(&old_copy));
    let reasons = flow.admission("c");
    assert!(reasons.contains(&Refusal::NoCopy), "{reasons:?}");
    assert_eq!(flow.admit(host_of(&h), "c"), Err(Refusal::NoCopy));
    assert!(!flow.agreed(), "l'accord ne vaut que pour la version vue");
    assert_eq!(flow.assemble(host_of(&h)), Err(Refusal::NotAgreed));
    assert!(h.starts().is_empty());
    // Le double refuse aussi une ancienne proposition.
    let stale = crate::harness::assembly::DependentStart {
        mission: MISSION.into(),
        dependent: "c".into(),
        proposal: old_copy.proposal.clone(),
        copy_id: old_copy.copy_id.clone(),
        copy_digest: old_copy.digest.clone(),
        reservation: "res-1".into(),
        proofs: vec![],
    };
    assert!(matches!(h.start_dependent(&stale), Err(crate::harness::assembly::HostError::Refused { .. })));
    verified(&mut flow, &h);
    assert!(matches!(&flow.checks()[0].1, CheckState::Passed(_)));
    assert_eq!(flow.admit(host_of(&h), "c"), Ok(true));
    assert_eq!((h.copies(), h.starts().len()), (2, 1));
}

// AC-33.2 : B échoue ou dépasse une borne : blocage, nouvelle tentative, dépendants bloqués.
#[test]
fn assembly_ac_33_2_echec_ou_borne_bloquent_puis_nouvelle_tentative() {
    for outcome in [AttemptOutcome::Failed { reason: "tests rouges".into() }, AttemptOutcome::OverLimit { limit: "tokens".into() }] {
        let h = Us33Host::compatible();
        h.set_outcome("b", outcome.clone());
        let mut flow = AssemblyFlow::new(MISSION);
        flow.refresh(host_of(&h)).unwrap();
        let p = flow.proposal().unwrap();
        assert!(p.blockers().iter().any(|b| matches!(b, Blocker::NotSucceeded { node, outcome: o, .. } if node == "b" && *o == outcome)));
        assert_eq!(flow.admit(host_of(&h), "c"), Err(Refusal::Blocked));
        // Pas de nouvelle tentative prévue : refus de l'hôte, sans effet.
        assert!(matches!(flow.retry(host_of(&h), "b"), Err(Refusal::Host(_))));
        assert_eq!(flow.proposal().unwrap().version(), 1);
        h.plan_retry("b", AttemptOutcome::Succeeded, compatible_route());
        assert_eq!(flow.retry(host_of(&h), "b"), Ok(2));
        assert_eq!(flow.proposal().unwrap().version(), 2);
        assert_eq!(flow.attempts("b")[0].outcome, outcome, "la tentative précédente reste lisible");
        assert!(flow.admission("c").contains(&Refusal::NoCopy));
        verified(&mut flow, &h);
        assert_eq!(h.copies(), 1);
    }
}

// AC-33.2 : B échoue ou dépasse une borne APRÈS la vérification de la copie (même tentative,
// nouveau résultat). Le dépendant reste bloqué, l'hôte refuse aussi le départ, puis une
// nouvelle tentative de B révise la proposition ; l'ancienne copie et son contrôle restent
// lisibles, obsolètes.
#[test]
fn assembly_ac_33_2_echec_apres_verification_bloque_le_dependant() {
    for outcome in [AttemptOutcome::Failed { reason: "tests rouges".into() }, AttemptOutcome::OverLimit { limit: "tokens".into() }] {
        let h = Us33Host::compatible();
        let mut flow = AssemblyFlow::new(MISSION);
        verified(&mut flow, &h);
        let old = flow.copy().unwrap().clone();
        let proofs: Vec<_> = flow.checks().into_iter().filter_map(|(_, s)| if let CheckState::Passed(p) = s { Some(p) } else { None }).collect();
        let reservation = flow.reservation().unwrap().id.clone();
        h.set_outcome("b", outcome.clone());
        flow.refresh(host_of(&h)).unwrap();
        assert_eq!(flow.status(), FlowStatus::Blocked, "{outcome:?}");
        assert!(flow.admission("c").contains(&Refusal::Blocked));
        assert_eq!(flow.admit(host_of(&h), "c"), Err(Refusal::Blocked));
        assert_eq!(h.count("start_dependent"), 0);
        // Le double, strict, refuse aussi un départ sur une copie dont une contribution a échoué.
        let stale = crate::harness::assembly::DependentStart {
            mission: MISSION.into(),
            dependent: "c".into(),
            proposal: old.proposal.clone(),
            copy_id: old.copy_id.clone(),
            copy_digest: old.digest.clone(),
            reservation,
            proofs,
        };
        assert!(matches!(h.start_dependent(&stale), Err(crate::harness::assembly::HostError::Refused { .. })));
        assert!(h.starts().is_empty());
        h.plan_retry("b", AttemptOutcome::Succeeded, compatible_route());
        assert_eq!(flow.retry(host_of(&h), "b"), Ok(2));
        assert_eq!(flow.proposal().unwrap().version(), 2);
        assert_eq!(flow.history()[0].copy.as_ref(), Some(&old), "l'ancienne copie reste lisible");
        assert!(matches!(&flow.checks()[0].1, CheckState::Obsolete(p) if p.copy_digest == old.digest));
        assert_eq!(flow.attempts("b")[0].outcome, outcome, "la tentative précédente reste lisible");
        verified(&mut flow, &h);
        assert_eq!(flow.admit(host_of(&h), "c"), Ok(true));
        assert_eq!((h.copies(), h.starts().len()), (2, 1));
    }
}

// AC-33.2 : la nouvelle tentative demandée est d'abord « en cours » : les dépendants restent
// bloqués. Son résultat (même numéro de tentative) est un nouveau résultat : il produit une
// nouvelle version, et C démarre sur le code de ce résultat, vérifié.
#[test]
fn assembly_ac_33_2_resultat_de_la_tentative_en_cours_revise_la_proposition() {
    let h = Us33Host::compatible();
    h.set_outcome("b", AttemptOutcome::Failed { reason: "tests rouges".into() });
    h.plan_retry("b", AttemptOutcome::Running, compatible_route());
    let mut flow = AssemblyFlow::new(MISSION);
    flow.refresh(host_of(&h)).unwrap();
    assert_eq!(flow.retry(host_of(&h), "b"), Ok(2));
    let v2 = flow.proposal().unwrap().clone();
    assert_eq!(v2.version(), 2);
    assert!(v2.blockers().iter().any(|b| matches!(b, Blocker::NotSucceeded { node, attempt: 2, outcome: AttemptOutcome::Running } if node == "b")));
    assert_eq!(flow.status(), FlowStatus::Blocked);
    assert_eq!(flow.admit(host_of(&h), "c"), Err(Refusal::Blocked));
    assert_eq!(flow.retry(host_of(&h), "b"), Err(Refusal::NotRetryable), "une tentative en cours ne se relance pas");
    let mut done = compatible_route();
    done.insert("src/route.rs".into(), "pub fn route() -> &'static str { \"/export/final\" }\n".into());
    h.complete("b", AttemptOutcome::Succeeded, done);
    flow.refresh(host_of(&h)).unwrap();
    let v3 = flow.proposal().unwrap().clone();
    assert_eq!((v3.version(), v3.supersedes()), (3, Some(2)), "un nouveau résultat invalide la proposition antérieure");
    assert_eq!(flow.history().iter().map(|s| (s.proposal.version(), s.by)).collect::<Vec<_>>(), [(1, 2), (2, 3)]);
    assert_eq!(flow.agree(v2.version(), v2.digest()), Err(Refusal::ProposalChanged));
    verified(&mut flow, &h);
    assert_eq!(flow.admit(host_of(&h), "c"), Ok(true));
    let starts = h.starts();
    assert!(starts[0].2["src/route.rs"].contains("/export/final"), "C reçoit le code du dernier résultat");
    assert_eq!(h.copies(), 1);
    no_retired(&h);
}

// SC-033 : un budget obligatoire indisponible bloque le départ ; la réservation est atomique.
#[test]
fn assembly_sc_033_budget_obligatoire_indisponible_et_reservation_atomique() {
    // Inconnu ou non garanti : bloqué dès la proposition.
    for offer in [
        LimitOffer { name: "tokens".into(), unit: LimitUnit::Tokens, ceiling: None, mandatory: true, guaranteed: true },
        LimitOffer { name: "tokens".into(), unit: LimitUnit::Tokens, ceiling: Some(10), mandatory: true, guaranteed: false },
    ] {
        let h = Us33Host::compatible().with_limits(vec![offer], BTreeMap::from([("tokens".into(), 100)]));
        let mut flow = AssemblyFlow::new(MISSION);
        flow.refresh(host_of(&h)).unwrap();
        let p = flow.proposal().unwrap().clone();
        assert!(p.blockers().contains(&Blocker::LimitUnavailable { name: "tokens".into() }));
        assert_eq!(flow.agree(p.version(), p.digest()), Err(Refusal::Blocked));
        assert_eq!(h.count("reserve") + h.count("materialize"), 0);
    }
    // Garanti mais le reste du pool ne suffit pas pour tous : rien n'est retenu.
    let limits = vec![
        LimitOffer { name: "tokens".into(), unit: LimitUnit::Tokens, ceiling: Some(1_000), mandatory: true, guaranteed: true },
        LimitOffer { name: "seconds".into(), unit: LimitUnit::Seconds, ceiling: Some(600), mandatory: true, guaranteed: true },
    ];
    let pool = BTreeMap::from([("tokens".into(), 5_000), ("seconds".into(), 100)]);
    let h = Us33Host::compatible().with_limits(limits, pool.clone());
    let mut flow = AssemblyFlow::new(MISSION);
    flow.refresh(host_of(&h)).unwrap();
    let p = flow.proposal().unwrap().clone();
    flow.agree(p.version(), p.digest()).unwrap();
    assert!(matches!(flow.assemble(host_of(&h)), Err(Refusal::Host(r)) if r.contains("seconds")));
    assert_eq!(h.pool(), pool, "tout ou rien : aucun jeton retenu");
    assert_eq!((h.reservations(), h.count("materialize"), h.copies()), (0, 0, 0));
    assert!(flow.admission("c").contains(&Refusal::NoCopy));
}

// Un contrôle en échec bloque le départ ; aucun départ n'est tenté.
#[test]
fn assembly_controle_en_echec_bloque_le_dependant() {
    let h = Us33Host::compatible();
    h.fail_checks(true);
    let mut flow = AssemblyFlow::new(MISSION);
    flow.refresh(host_of(&h)).unwrap();
    let p = flow.proposal().unwrap().clone();
    flow.agree(p.version(), p.digest()).unwrap();
    flow.assemble(host_of(&h)).unwrap();
    assert_eq!(flow.admission("c").first(), Some(&Refusal::ChecksMissing(vec!["tests".into()])));
    flow.run_checks(host_of(&h)).unwrap();
    assert_eq!(flow.status(), FlowStatus::CheckFailed);
    assert_eq!(flow.admit(host_of(&h), "c"), Err(Refusal::ChecksFailed(vec!["tests".into()])));
    assert_eq!(h.count("start_dependent"), 0);
}

// AC-33.3 : la connexion tombe après création de la copie. Seule une lecture est permise ; la
// copie est retrouvée, unique.
#[test]
fn assembly_ac_33_3_coupure_apres_creation_lecture_puis_copie_unique() {
    let h = Us33Host::compatible();
    h.fault(Fault::LoseAfterCreate);
    let mut flow = AssemblyFlow::new(MISSION);
    flow.refresh(host_of(&h)).unwrap();
    let p = flow.proposal().unwrap().clone();
    flow.agree(p.version(), p.digest()).unwrap();
    assert_eq!(flow.assemble(host_of(&h)), Err(Refusal::Uncertain));
    assert_eq!(flow.status(), FlowStatus::Uncertain(Uncertainty::Lost));
    // Plusieurs activations : aucune seconde matérialisation, aucun départ.
    assert_eq!(flow.assemble(host_of(&h)), Err(Refusal::Uncertain));
    assert_eq!(flow.admit(host_of(&h), "c"), Err(Refusal::Uncertain));
    assert_eq!(h.count("materialize"), 1);
    // Lecture qui échoue : l'état reste incertain.
    h.fault(Fault::ReadError);
    assert!(matches!(flow.reconcile(host_of(&h)), Err(Refusal::Host(_))));
    assert!(flow.uncertain().is_some());
    h.fault(Fault::PendingRead);
    assert_eq!(flow.reconcile(host_of(&h)), Ok(false));
    assert_eq!(flow.uncertain(), Some(&Uncertainty::Pending));
    assert_eq!(flow.reconcile(host_of(&h)), Ok(true));
    assert!(flow.recovered());
    assert_eq!((h.count("materialize"), h.copies()), (1, 1));
    assert_eq!(flow.assemble(host_of(&h)), Ok(false));
    assert_eq!(h.count("materialize"), 1);
    flow.run_checks(host_of(&h)).unwrap();
    assert_eq!(flow.admit(host_of(&h), "c"), Ok(true));
    no_retired(&h);
}

// Reçu incomplet : jamais pris pour une réussite ; la lecture tranche.
#[test]
fn assembly_recu_incomplet_reconcilie_sans_relancer() {
    let h = Us33Host::compatible();
    h.fault(Fault::IncompleteReceipt);
    let mut flow = AssemblyFlow::new(MISSION);
    flow.refresh(host_of(&h)).unwrap();
    let p = flow.proposal().unwrap().clone();
    flow.agree(p.version(), p.digest()).unwrap();
    assert_eq!(flow.assemble(host_of(&h)), Err(Refusal::Uncertain));
    assert_eq!(flow.uncertain(), Some(&Uncertainty::IncompleteReceipt));
    assert!(flow.copy().is_none());
    assert_eq!(flow.reconcile(host_of(&h)), Ok(true));
    assert_eq!((h.count("materialize"), h.copies(), h.count("read")), (1, 1, 2));
}

// Réponse perdue avant création : la lecture dit « rien créé », un seul nouvel essai crée la copie.
#[test]
fn assembly_reponse_perdue_avant_creation_nouvel_essai_sur() {
    let h = Us33Host::compatible();
    h.fault(Fault::LoseBeforeCreate);
    let mut flow = AssemblyFlow::new(MISSION);
    flow.refresh(host_of(&h)).unwrap();
    let p = flow.proposal().unwrap().clone();
    flow.agree(p.version(), p.digest()).unwrap();
    assert_eq!(flow.assemble(host_of(&h)), Err(Refusal::Uncertain));
    assert_eq!(flow.reconcile(host_of(&h)), Ok(false));
    assert!(flow.nothing_created() && flow.uncertain().is_none());
    assert_eq!(flow.assemble(host_of(&h)), Ok(true));
    assert_eq!((h.count("materialize"), h.copies(), h.reservations()), (2, 1, 1));
}

// AC-33.3 : retour sur la mission (nouvelle instance) : la copie existante est retrouvée par
// lecture, sans nouvel accord ni seconde matérialisation ; un départ déjà fait est relu.
#[test]
fn assembly_ac_33_3_retour_sur_la_mission_copie_retrouvee() {
    let h = Us33Host::compatible();
    h.fault(Fault::LoseAfterCreate);
    let mut first = AssemblyFlow::new(MISSION);
    first.refresh(host_of(&h)).unwrap();
    let p = first.proposal().unwrap().clone();
    first.agree(p.version(), p.digest()).unwrap();
    let _ = first.assemble(host_of(&h));
    drop(first);
    let mut back = AssemblyFlow::new(MISSION);
    back.refresh(host_of(&h)).unwrap();
    assert!(back.recovered() && back.copy().is_some());
    assert_eq!(back.status(), FlowStatus::Copied);
    assert_eq!((h.count("materialize"), h.copies()), (1, 1));
    back.run_checks(host_of(&h)).unwrap();
    // Départ dont la réponse se perd : relu, jamais relancé.
    h.fault(Fault::LoseStart);
    assert_eq!(back.admit(host_of(&h), "c"), Err(Refusal::Uncertain));
    assert!(back.start_uncertain("c"));
    assert_eq!(back.admit(host_of(&h), "c"), Err(Refusal::Uncertain));
    assert_eq!(h.count("start_dependent"), 1);
    back.refresh(host_of(&h)).unwrap();
    assert!(back.admitted().contains_key("c") && !back.start_uncertain("c"));
    assert_eq!(back.status(), FlowStatus::Admitted);
    let mut third = AssemblyFlow::new(MISSION);
    third.refresh(host_of(&h)).unwrap();
    assert_eq!(third.status(), FlowStatus::Admitted, "le départ fait est relu");
    // La seconde instance redemande la preuve de réservation (idempotente) : aucune nouvelle retenue.
    assert_eq!((h.count("start_dependent"), h.starts().len(), h.count("reserve"), h.reservations()), (1, 1, 2, 1));
    assert_eq!(h.pool()["tokens"], 300_000);
}

// AC-33.3 : l'hôte ne sait pas assembler, ou aucun hôte : mode manuel, aucun appel.
#[test]
fn assembly_ac_33_3_hote_prive_de_la_fonction_mode_manuel() {
    let mut flow = AssemblyFlow::new(MISSION);
    assert_eq!(flow.refresh(None), Err(Refusal::Manual));
    assert_eq!(flow.status(), FlowStatus::Manual);
    assert_eq!(flow.assemble(None), Err(Refusal::Manual));
    assert_eq!(flow.admission("c"), [Refusal::Manual]);
    let h = Us33Host::compatible().unsupported();
    let mut flow = AssemblyFlow::new(MISSION);
    assert_eq!(flow.refresh(host_of(&h)), Err(Refusal::Manual));
    assert!(flow.is_manual());
    // Une fois manuel, plus aucun appel.
    assert_eq!(flow.reconcile(host_of(&h)), Err(Refusal::Manual));
    assert_eq!(flow.admit(host_of(&h), "c"), Err(Refusal::Manual));
    assert_eq!(h.calls(), ["snapshot"]);
    assert!(Refusal::Manual.message().contains("Nothing was sent"));
}

// Données manquantes : tentative absente, point final absent, base différente, aucun contrôle,
// cycle ; mission inconnue refusée.
#[test]
fn assembly_donnees_manquantes_bloquent() {
    let h = Us33Host::compatible().with_checks(vec![]);
    let mut flow = AssemblyFlow::new(MISSION);
    flow.refresh(host_of(&h)).unwrap();
    assert!(flow.proposal().unwrap().blockers().contains(&Blocker::NoChecks));

    let h = Us33Host::compatible().for_mission("autre");
    let mut flow = AssemblyFlow::new(MISSION);
    assert!(matches!(flow.refresh(host_of(&h)), Err(Refusal::Host(r)) if r.contains("unknown mission")));
    assert!(flow.proposal().is_none() && !flow.is_manual());

    let h = Us33Host::compatible();
    let mut snap = h.snapshot(MISSION).unwrap();
    let key = crate::harness::assembly::ProposalKey { id: "x".into(), version: 9 };
    snap.attempts.retain(|a| a.node != "b");
    snap.attempts[0].checkpoint = None;
    snap.attempts[0].base = "autre-base".into();
    let p = Proposal::draft(&snap, key.clone(), None);
    assert!(p.blockers().contains(&Blocker::MissingAttempt { node: "b".into() }));
    assert!(p.blockers().contains(&Blocker::MissingCheckpoint { node: "a".into(), attempt: 1 }));
    assert!(p.blockers().contains(&Blocker::BaseMismatch { node: "a".into(), attempt: 1 }));
    assert!(!p.ready());

    let mut cyclic = h.snapshot(MISSION).unwrap();
    cyclic.nodes[0].after = vec!["c".into()];
    let p = Proposal::draft(&cyclic, key.clone(), None);
    assert!(p.blockers().iter().any(|b| matches!(b, Blocker::Cycle { .. })));
    let mut unknown = h.snapshot(MISSION).unwrap();
    unknown.nodes[2].after.push("z".into());
    assert!(Proposal::draft(&unknown, key, None).blockers().contains(&Blocker::UnknownPrerequisite { node: "c".into(), missing: "z".into() }));
}

// La proposition est immuable : empreinte stable, toute différence change l'empreinte.
#[test]
fn assembly_proposition_immuable_et_empreinte() {
    let h = Us33Host::compatible();
    let snap = h.snapshot(MISSION).unwrap();
    let key = crate::harness::assembly::ProposalKey { id: "m#v1".into(), version: 1 };
    let a = Proposal::draft(&snap, key.clone(), None);
    let b = Proposal::draft(&snap, key.clone(), None);
    assert_eq!(a.digest(), b.digest());
    assert!(a.intact());
    let mut other = snap.clone();
    other.checks.push(CheckSpec { name: "lint".into(), command: "cargo clippy".into() });
    assert_ne!(Proposal::draft(&other, key.clone(), None).digest(), a.digest());
    let mut other = snap.clone();
    other.limits = default_limits().into_iter().take(1).collect();
    assert_ne!(Proposal::draft(&other, key.clone(), None).digest(), a.digest());
    assert_ne!(Proposal::draft(&snap, crate::harness::assembly::ProposalKey { version: 2, ..key }, Some(1)).digest(), a.digest());
    // Accord sur une empreinte différente : refusé.
    let mut flow = AssemblyFlow::new(MISSION);
    flow.refresh(host_of(&h)).unwrap();
    let p = flow.proposal().unwrap().clone();
    assert_eq!(flow.agree(p.version(), "autre"), Err(Refusal::ProposalChanged));
    assert_eq!(flow.agree(p.version() + 1, p.digest()), Err(Refusal::ProposalChanged));
}

// Le double est strict : proposition non conforme, matérialisation sans réservation ou avec une
// empreinte inattendue, départ sans preuve.
#[test]
fn assembly_double_strict_refuse_les_demandes_incoherentes() {
    use crate::harness::assembly::{AttemptRef, HostError, MaterializeCall, ProposalRequest};
    let h = Us33Host::compatible();
    let bad = ProposalRequest { mission: MISSION.into(), retained: vec![AttemptRef { node: "a".into(), attempt: 1, ..Default::default() }] };
    assert!(matches!(h.propose(&bad), Err(HostError::Refused { .. })));
    // Bons numéros, mais sans le point final ni l'empreinte du résultat : refusé.
    let blind = ProposalRequest {
        mission: MISSION.into(),
        retained: vec![AttemptRef { node: "a".into(), attempt: 1, ..Default::default() }, AttemptRef { node: "b".into(), attempt: 1, ..Default::default() }],
    };
    assert!(matches!(h.propose(&blind), Err(HostError::Refused { reason }) if reason.contains("another result")));
    let good = super::proposal::request_for(&h.snapshot(MISSION).unwrap());
    assert!(good.retained.iter().all(|r| r.checkpoint.is_some() && r.digest.len() == 64));
    let key = h.propose(&good).unwrap();
    assert_eq!(h.propose(&good).unwrap(), key, "idempotent");
    let call = MaterializeCall { proposal: key.clone(), expected: "x".into(), reservation: "res-1".into(), idempotency: "k".into() };
    assert!(matches!(h.materialize(&call), Err(HostError::Refused { reason }) if reason.contains("reservation")));
    let r = h.reserve(&key, &[crate::harness::assembly::LimitRequest { name: "tokens".into(), unit: LimitUnit::Tokens, amount: 200_000 }]).unwrap();
    assert!(matches!(h.materialize(&MaterializeCall { reservation: r.id.clone(), ..call }), Err(HostError::Refused { reason }) if reason.contains("differs")));
    assert_eq!(h.copies(), 0);
}

#[test]
fn assembly_selection_du_double_seulement_sur_demande_explicite() {
    assert!(host_requested(true, Some("us33")));
    for (mock, env) in [(false, Some("us33")), (true, None), (true, Some("US33")), (true, Some("1")), (false, None)] {
        assert!(!host_requested(mock, env), "{mock} {env:?}");
    }
    assert_eq!(MOCK_ENV, "INSER_MOCK_ASSEMBLY");
    assert_eq!(assembly_mission("t", "c"), "t/c");
}

#[test]
fn assembly_messages_en_anglais_puis_francais() {
    use inser_core::i18n::{Language, with_language};
    assert_eq!(Refusal::NotAgreed.message(), "Validate this proposal version first.");
    with_language(Language::French, || {
        assert_eq!(Refusal::NotAgreed.message(), "Valide d’abord cette version de la proposition.");
        assert!(Refusal::ChecksMissing(vec!["tests".into()]).message().contains("Contrôles non exécutés"));
    });
}
