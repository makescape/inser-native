//! Équivalent API d'une requête, avant toute agrégation. Le cache conserve les compteurs
//! et le palier signalé, jamais le prix calculé, qui suit la table embarquée.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::LazyLock;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Prices {
    as_of: String,
    models: BTreeMap<String, Model>,
}

#[derive(Deserialize)]
struct Model {
    standard: Rates,
    long: Option<Rates>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Rates {
    above: Option<u64>,
    input: f64,
    cache_read: f64,
    cache_write: Option<f64>,
    cache_write_long: Option<f64>,
    output: f64,
}

const TABLE: &str = include_str!("../openai-prices.json");

// Un modèle inconnu est écarté à la lecture. Quand la table évolue,
// il faut donc relire les relevés pour récupérer son identifiant.
pub(super) fn table_key() -> String {
    super::key(TABLE.as_bytes())
}

static PRICES: LazyLock<Option<Prices>> = LazyLock::new(|| {
    let prices: Prices = serde_json::from_str(TABLE).ok()?;
    chrono::NaiveDate::parse_from_str(&prices.as_of, "%Y-%m-%d").ok()?;
    Some(prices)
});

pub fn prices_as_of() -> Option<&'static str> {
    PRICES.as_ref().map(|p| p.as_of.as_str())
}

/// Seuls les identifiants de la table peuvent entrer dans le cache ou être affichés.
pub(super) fn model_name(value: Option<&str>) -> Option<String> {
    let id = value?;
    let id = id.strip_prefix("openai/").unwrap_or(id);
    PRICES.as_ref()?.models.get_key_value(id).map(|(key, _)| key.clone())
}

/// Le palier manquant permet seulement un équivalent de référence. Un palier annoncé
/// et non tarifé (p. ex. priority) ne doit jamais prendre le prix Standard.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub(super) enum Tier {
    #[default]
    Reference,
    Standard,
    Unknown,
}

impl Tier {
    pub(super) fn of(value: Option<&serde_json::Value>) -> Self {
        match value {
            None | Some(serde_json::Value::Null) => Self::Reference,
            Some(value) => match value.as_str() {
                Some("standard" | "default") => Self::Standard,
                _ => Self::Unknown,
            },
        }
    }

    /// Une annonce incompatible à un niveau du relevé interdit le tarif Standard.
    pub(super) fn with(self, value: Option<&serde_json::Value>) -> Self {
        match (self, Self::of(value)) {
            (Self::Unknown, _) | (_, Self::Unknown) => Self::Unknown,
            (Self::Standard, _) | (_, Self::Standard) => Self::Standard,
            _ => Self::Reference,
        }
    }
}

/// Catégories disjointes. L'entrée exclut les lectures et écritures de cache.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Counts {
    pub input: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    #[serde(default)]
    pub cache_write_long: u64,
    pub output: u64,
}

impl Counts {
    fn prompt(self) -> Option<u64> {
        self.input.checked_add(self.cache_read)?.checked_add(self.cache_write)?.checked_add(self.cache_write_long)
    }

    pub fn total(self) -> Option<u64> {
        self.prompt()?.checked_add(self.output)
    }

    pub(super) fn add(&mut self, more: Self) {
        self.input = self.input.saturating_add(more.input);
        self.cache_read = self.cache_read.saturating_add(more.cache_read);
        self.cache_write = self.cache_write.saturating_add(more.cache_write);
        self.cache_write_long = self.cache_write_long.saturating_add(more.cache_write_long);
        self.output = self.output.saturating_add(more.output);
    }
}

/// Le détail d'un relevé dont on connaît les catégories et le modèle éventuel.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(super) struct Request {
    pub model: Option<String>,
    pub tier: Tier,
    pub counts: Counts,
}

impl Request {
    fn cost(&self) -> Option<(f64, bool)> {
        if self.tier == Tier::Unknown {
            return None;
        }
        let model = PRICES.as_ref()?.models.get(self.model.as_deref()?)?;
        let n = self.counts;
        let rates = match &model.long {
            Some(long) if n.prompt()? > long.above? => long,
            _ => &model.standard,
        };
        let term = |tokens: u64, price: Option<f64>| {
            if tokens == 0 {
                Some(0.0)
            } else {
                Some(tokens as f64 * price?)
            }
        };
        let usd = (n.input as f64 * rates.input
            + n.cache_read as f64 * rates.cache_read
            + term(n.cache_write, rates.cache_write)?
            + term(n.cache_write_long, rates.cache_write_long)?
            + n.output as f64 * rates.output)
            / 1_000_000.0;
        (usd.is_finite() && usd >= 0.0).then_some((usd, rates.above.is_some()))
    }
}

/// Une tranche par modèle et couverture, avec et sans prix séparément. `unclassified`
/// garde les anciens totaux sans les attribuer artificiellement à l'entrée.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Bucket {
    pub start_ms: i64,
    pub model: Option<String>,
    pub counts: Counts,
    pub unclassified: u64,
    pub cost_usd: Option<f64>,
    pub reports: u64,
    pub reference: bool,
    pub long: bool,
}

impl Bucket {
    /// Requête au tarif de référence, utilisée aussi par les historiques simulés.
    pub fn codex_reference(start_ms: i64, model: &str, counts: Counts) -> Self {
        let request = Request { model: model_name(Some(model)), counts, tier: Tier::Reference };
        let price = request.cost();
        Self {
            start_ms,
            model: request.model,
            counts,
            cost_usd: price.map(|p| p.0),
            reports: 1,
            reference: price.is_some(),
            long: price.is_some_and(|p| p.1),
            unclassified: 0,
        }
    }

    pub fn tokens(&self) -> u64 {
        self.counts.total().unwrap_or(u64::MAX).saturating_add(self.unclassified)
    }

    /// Les seuls montants locaux d’OpenCode viennent des requêtes. Les autres
    /// restent des estimations, même quand Codex a indiqué le palier Standard.
    pub fn cost_estimated(&self, provider: &str) -> bool {
        self.cost_usd.is_some() && provider != "opencode"
    }
}

#[derive(Default)]
pub(super) struct Buckets(BTreeMap<(i64, Option<String>, bool), Bucket>);

impl Buckets {
    pub(super) fn add(&mut self, start_ms: i64, tokens: u64, request: Option<&Request>) {
        self.add_with_report(start_ms, tokens, request, None);
    }

    pub(super) fn add_with_report(&mut self, start_ms: i64, tokens: u64, request: Option<&Request>, reported_usd: Option<f64>) {
        if tokens == 0 {
            return;
        }
        let request = request.filter(|r| r.counts.total() == Some(tokens));
        let model = request.and_then(|r| model_name(r.model.as_deref()));
        let price = reported_usd.map(|usd| (usd, false)).or_else(|| request.and_then(Request::cost));
        let b = self.0.entry((start_ms, model.clone(), price.is_some())).or_insert_with(|| Bucket { start_ms, model, ..Bucket::default() });
        b.reports = b.reports.saturating_add(1);
        if let Some(r) = request {
            b.counts.add(r.counts);
            if let Some((usd, long)) = price {
                b.cost_usd = Some(b.cost_usd.unwrap_or_default() + usd);
                b.reference |= reported_usd.is_none() && r.tier == Tier::Reference;
                b.long |= long;
            }
        } else {
            b.unclassified = b.unclassified.saturating_add(tokens);
        }
    }

    pub(super) fn collect(self) -> Vec<Bucket> {
        self.0.into_values().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(input: u64) -> Request {
        Request {
            model: Some("gpt-6.3-astra".into()),
            tier: Tier::Reference,
            counts: Counts { input, cache_read: 10, output: 100, ..Counts::default() },
        }
    }

    #[test]
    fn rates_include_cache_and_switch_on_the_whole_prompt_only_above_the_threshold() {
        assert_eq!(prices_as_of(), Some("2026-12-21"));
        assert_eq!(request(271_990).cost(), Some(((271_990.0 * 8.0 + 4.0 + 4_000.0) / 1e6, false)));
        assert_eq!(request(271_991).cost(), Some(((271_991.0 * 16.0 + 8.0 + 6_000.0) / 1e6, true)));
        let mut r = request(10);
        r.counts.cache_write = 3;
        r.counts.cache_write_long = 2;
        assert_eq!(r.cost(), Some((4_154.0 / 1e6, false)));
        r.model = Some("gpt-6.1-sol".into());
        assert_eq!(r.cost(), None);
        r.counts.cache_write_long = 0;
        assert_eq!(r.cost(), Some((1_028.5 / 1e6, false)));
        r.tier = Tier::Unknown;
        assert_eq!(r.cost(), None);
        assert_eq!(model_name(Some("openai/gpt-6.3-astra")).as_deref(), Some("gpt-6.3-astra"));
        assert!(model_name(Some("other/gpt-6.3-astra")).is_none());
        assert!(model_name(Some("gpt-6.3-astra@fast")).is_none());
    }

    #[test]
    fn identical_slots_price_each_request_before_merging_and_keep_unpriced_tokens_separate() {
        let r = request(150_000);
        let mut b = Buckets::default();
        for _ in 0..2 {
            b.add(10, 150_110, Some(&r));
        }
        b.add(10, 150_110, Some(&Request { tier: Tier::Unknown, ..r.clone() }));
        b.add(10, 22, None);
        let out = b.collect();
        assert_eq!(out.len(), 3);
        assert_eq!(out.iter().map(Bucket::tokens).sum::<u64>(), 450_352);
        let priced = out.iter().find(|b| b.cost_usd.is_some()).unwrap();
        assert_eq!(priced.cost_usd, Some(2.0 * r.cost().unwrap().0));
        assert_eq!(priced.reports, 2);
        assert!(priced.reference && !priced.long);
    }
}
