//! US31 · T154 : coût et durées par tentative d'une comparaison. Pur.
//!
//! Un coût absent n'est jamais 0 et ne participe à aucun total certain. Deux devises ne
//! s'additionnent pas ; un montant estimé reste à part d'un montant mesuré. Le temps écoulé
//! d'essais parallèles ne s'additionne pas : seule la durée cumulée des agents se somme.
//! Une même tentative relue plusieurs fois n'est comptée qu'une fois.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use inser_core::i18n::tr;
use inser_core::tr_format;
use serde::{Deserialize, Serialize};

use super::format_usd;
use crate::zone::number;

/// D'où vient un montant : relevé par l'hôte, ou calculé d'après un tarif.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CostOrigin {
    Measured,
    Estimated,
}

/// Le coût connu d'une tentative, avec son unité et son origine.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttemptCost {
    pub amount: f64,
    /// Code ISO 4217 en majuscules (`USD`, `EUR`).
    pub currency: String,
    pub origin: CostOrigin,
    /// Le relevé ou le tarif daté qui fonde le montant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

impl AttemptCost {
    pub fn valid(&self) -> bool {
        self.amount.is_finite() && self.amount >= 0.0 && self.currency.len() == 3 && self.currency.bytes().all(|b| b.is_ascii_uppercase())
    }
}

/// Les deux durées d'une tentative, mesurées séparément ; `None` : non mesurée.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttemptDurations {
    /// Du premier départ de tour à la dernière fin observée (horloge murale).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elapsed_ms: Option<u64>,
    /// Somme des tours terminés de l'agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_ms: Option<u64>,
}

/// Ce qu'une tentative apporte aux totaux.
#[derive(Debug, Clone, PartialEq)]
pub struct AttemptMeasure<'a> {
    pub attempt_id: &'a str,
    pub cost: Option<&'a AttemptCost>,
    pub durations: AttemptDurations,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct CurrencyTotal {
    pub measured: f64,
    pub estimated: f64,
    pub attempts: usize,
}

/// Les totaux d'un groupe : par devise, avec ce qui manque.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AttemptTotals {
    pub attempts: usize,
    pub by_currency: BTreeMap<String, CurrencyTotal>,
    /// Tentatives sans coût connu : jamais comptées à zéro.
    pub without_cost: usize,
    /// Durée cumulée des agents, sur les seules tentatives mesurées.
    pub agent_ms: u64,
    pub without_agent: usize,
    /// Le plus long temps écoulé : les essais tournent en parallèle.
    pub longest_elapsed_ms: Option<u64>,
    pub without_elapsed: usize,
}

impl AttemptTotals {
    /// Un seul montant certain : tout est connu, mesuré, dans une seule devise.
    pub fn certain(&self) -> bool {
        self.without_cost == 0 && self.by_currency.len() <= 1 && self.by_currency.values().all(|c| c.estimated == 0.0)
    }
}

/// Les totaux, une fois par tentative. Un coût invalide compte comme inconnu.
pub fn attempt_totals(measures: &[AttemptMeasure<'_>]) -> AttemptTotals {
    let mut seen = BTreeSet::new();
    let mut t = AttemptTotals::default();
    for m in measures.iter().filter(|m| seen.insert(m.attempt_id)) {
        t.attempts += 1;
        match m.cost.filter(|c| c.valid()) {
            None => t.without_cost += 1,
            Some(c) => {
                let total = t.by_currency.entry(c.currency.clone()).or_default();
                total.attempts += 1;
                match c.origin {
                    CostOrigin::Measured => total.measured += c.amount,
                    CostOrigin::Estimated => total.estimated += c.amount,
                }
            }
        }
        match m.durations.agent_ms {
            Some(ms) => t.agent_ms += ms,
            None => t.without_agent += 1,
        }
        match m.durations.elapsed_ms {
            Some(ms) => t.longest_elapsed_ms = Some(t.longest_elapsed_ms.map_or(ms, |l| l.max(ms))),
            None => t.without_elapsed += 1,
        }
    }
    t
}

/// L'ordre de deux coûts, seulement s'ils sont connus, valides et de même devise.
pub fn cost_cmp(a: Option<&AttemptCost>, b: Option<&AttemptCost>) -> Option<Ordering> {
    let (a, b) = (a.filter(|c| c.valid())?, b.filter(|c| c.valid())?);
    (a.currency == b.currency).then(|| a.amount.total_cmp(&b.amount))
}

fn amount(value: f64, currency: &str) -> String {
    if currency == "USD" { format_usd(value) } else { format!("{} {currency}", number(value, 2, 2)) }
}

/// « 0,42 $ », « ≈ 0,50 $ (estimé) », « 2,00 EUR », ou « Tarif inconnu » : jamais « 0 ».
pub fn cost_label(cost: Option<&AttemptCost>) -> String {
    match cost.filter(|c| c.valid()) {
        None => tr("Price unknown", "Tarif inconnu").into(),
        Some(c) if c.origin == CostOrigin::Estimated => {
            tr_format!("≈ {} (estimated)", "≈ {} (estimé)", amount(c.amount, &c.currency))
        }
        Some(c) => amount(c.amount, &c.currency),
    }
}

/// « 4 min 12 s », « 1 h 02 min », « < 1 s », ou « Non mesurée ».
pub fn duration_label(ms: Option<u64>) -> String {
    let Some(ms) = ms else { return tr("Not measured", "Non mesurée").into() };
    if ms < 1_000 {
        return "< 1 s".into();
    }
    let s = ms / 1_000;
    let (h, m, sec) = (s / 3_600, (s % 3_600) / 60, s % 60);
    match (h, m) {
        (0, 0) => format!("{sec} s"),
        (0, _) => format!("{m} min {sec} s"),
        _ => format!("{h} h {m:02} min"),
    }
}

/// Les totaux : un montant par devise et par origine, puis ce qui manque.
pub fn totals_label(t: &AttemptTotals) -> String {
    let mut parts = Vec::new();
    for (currency, total) in &t.by_currency {
        if total.measured > 0.0 || total.estimated == 0.0 {
            parts.push(amount(total.measured, currency));
        }
        if total.estimated > 0.0 {
            parts.push(tr_format!("estimated {}", "estimé {}", amount(total.estimated, currency)));
        }
    }
    let mut out = if parts.is_empty() {
        tr("No known cost", "Aucun coût connu").to_string()
    } else {
        tr_format!("Known cost: {}", "Coût connu : {}", parts.join(" · "))
    };
    if t.without_cost > 0 {
        let n = t.without_cost;
        out.push_str(&if n == 1 {
            tr(" · 1 trial without a price", " · 1 essai sans tarif").to_string()
        } else {
            tr_format!(" · {n} trials without a price", " · {n} essais sans tarif")
        });
    }
    out
}

#[cfg(test)]
#[path = "attempt_tests.rs"]
mod tests;
