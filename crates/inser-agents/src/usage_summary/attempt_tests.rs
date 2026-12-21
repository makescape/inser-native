//! US31 · T154 : agrégation par tentative, prix inconnus, devises et durées non comparables.
//! Données synthétiques uniquement.

use inser_core::i18n::{Language, with_language};

use super::*;

fn usd(amount: f64, origin: CostOrigin) -> AttemptCost {
    AttemptCost { amount, currency: "USD".into(), origin, source: None }
}

fn eur(amount: f64) -> AttemptCost {
    AttemptCost { amount, currency: "EUR".into(), origin: CostOrigin::Measured, source: None }
}

fn d(elapsed: Option<u64>, agent: Option<u64>) -> AttemptDurations {
    AttemptDurations { elapsed_ms: elapsed, agent_ms: agent }
}

#[test]
fn us31_un_cout_absent_n_est_jamais_zero_ni_compte() {
    let a = usd(0.42, CostOrigin::Measured);
    let measures = [
        AttemptMeasure { attempt_id: "g-v1-a1", cost: Some(&a), durations: d(Some(60_000), Some(50_000)) },
        AttemptMeasure { attempt_id: "g-v2-a1", cost: None, durations: d(Some(90_000), None) },
    ];
    let t = attempt_totals(&measures);
    assert_eq!(t.attempts, 2);
    assert_eq!(t.without_cost, 1);
    assert_eq!(t.by_currency.len(), 1);
    assert!((t.by_currency["USD"].measured - 0.42).abs() < 1e-9);
    assert_eq!(t.by_currency["USD"].attempts, 1);
    // Un total avec un prix absent n'est pas certain.
    assert!(!t.certain());
    assert_eq!(cost_label(None), "Price unknown");
    assert_ne!(cost_label(None), cost_label(Some(&usd(0.0, CostOrigin::Measured))));
    assert_eq!(cost_label(Some(&usd(0.0, CostOrigin::Measured))), "$0");
    assert!(totals_label(&t).contains("1 trial without a price"), "{}", totals_label(&t));
    with_language(Language::French, || {
        assert_eq!(cost_label(None), "Tarif inconnu");
        assert!(totals_label(&t).contains("1 essai sans tarif"), "{}", totals_label(&t));
    });
}

#[test]
fn us31_devises_distinctes_jamais_additionnees_et_estimation_signalee() {
    let a = usd(1.0, CostOrigin::Measured);
    let b = eur(2.0);
    let c = usd(0.5, CostOrigin::Estimated);
    let measures = [
        AttemptMeasure { attempt_id: "a", cost: Some(&a), durations: AttemptDurations::default() },
        AttemptMeasure { attempt_id: "b", cost: Some(&b), durations: AttemptDurations::default() },
        AttemptMeasure { attempt_id: "c", cost: Some(&c), durations: AttemptDurations::default() },
    ];
    let t = attempt_totals(&measures);
    assert_eq!(t.by_currency.keys().cloned().collect::<Vec<_>>(), ["EUR", "USD"]);
    assert!((t.by_currency["USD"].measured - 1.0).abs() < 1e-9);
    assert!((t.by_currency["USD"].estimated - 0.5).abs() < 1e-9);
    assert!((t.by_currency["EUR"].measured - 2.0).abs() < 1e-9);
    assert!(!t.certain(), "deux devises ou une estimation : rien de certain");
    let label = totals_label(&t);
    assert!(label.contains("EUR") && label.contains('$'), "{label}");
    assert!(label.contains("estimated"), "{label}");
    assert_eq!(cost_label(Some(&c)), "≈ $0.50 (estimated)");
    assert_eq!(cost_label(Some(&b)), "2.00 EUR");
    // Comparaison de coûts : jamais entre devises, jamais avec un inconnu.
    assert_eq!(cost_cmp(Some(&a), Some(&b)), None);
    assert_eq!(cost_cmp(Some(&a), None), None);
    assert_eq!(cost_cmp(Some(&c), Some(&a)), Some(std::cmp::Ordering::Less));
}

#[test]
fn us31_temps_ecoule_et_duree_cumulee_restent_separes() {
    let measures = [
        AttemptMeasure { attempt_id: "a", cost: None, durations: d(Some(120_000), Some(100_000)) },
        AttemptMeasure { attempt_id: "b", cost: None, durations: d(Some(300_000), Some(250_000)) },
        AttemptMeasure { attempt_id: "c", cost: None, durations: d(None, None) },
    ];
    let t = attempt_totals(&measures);
    // Les essais tournent en parallèle : le temps écoulé ne s'additionne pas.
    assert_eq!(t.longest_elapsed_ms, Some(300_000));
    assert_eq!(t.agent_ms, 350_000);
    assert_eq!((t.without_elapsed, t.without_agent), (1, 1));
    assert_eq!(duration_label(Some(252_000)), "4 min 12 s");
    assert_eq!(duration_label(Some(800)), "< 1 s");
    assert_eq!(duration_label(None), "Not measured");
    with_language(Language::French, || assert_eq!(duration_label(None), "Non mesurée"));
}

#[test]
fn us31_une_tentative_relue_deux_fois_n_est_comptee_qu_une_fois() {
    let a = usd(0.42, CostOrigin::Measured);
    let once = AttemptMeasure { attempt_id: "g-v1-a1", cost: Some(&a), durations: d(Some(1_000), Some(1_000)) };
    let t = attempt_totals(&[once.clone(), once]);
    assert_eq!(t.attempts, 1);
    assert!((t.by_currency["USD"].measured - 0.42).abs() < 1e-9);
    assert_eq!(t.agent_ms, 1_000);
    assert!(t.certain());
}

#[test]
fn us31_un_cout_invalide_est_refuse() {
    assert!(usd(1.0, CostOrigin::Measured).valid());
    assert!(!usd(-1.0, CostOrigin::Measured).valid());
    assert!(!usd(f64::NAN, CostOrigin::Measured).valid());
    assert!(!AttemptCost { amount: 1.0, currency: "dollars".into(), origin: CostOrigin::Measured, source: None }.valid());
}
