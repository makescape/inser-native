//! Usage dans le temps simulé (`harness_usage_summary`, fin de `mock.ts`) : une activité fixée par
//! l'heure UTC, pas par l'appel ; deux plages qui se recouvrent disent la même chose.


use super::util::{Mulberry32, js_round};
use crate::harness::contract::{CostSplit, ProviderTasks, UsageBucket, UsageSummary};

/// Une tranche d'usage : 15 minutes UTC.
pub const USAGE_SLOT: i64 = 15 * 60_000;
const USAGE_HOUR: i64 = 3_600_000;
/// Plage la plus longue que le harness accepte.
pub const USAGE_MAX_DAYS: i64 = 100;
/// Date de la table de prix du harness simulé.
pub const USAGE_PRICES_AS_OF: &str = "2026-11-15";

struct Price {
    input: f64,
    cache_read: f64,
    cache_write: f64,
    cache_write_long: f64,
    output: f64,
}

/// Un modèle de l'activité simulée et son prix en dollars par million de tokens (`None` : sans prix).
struct UsageModel {
    provider: Option<&'static str>,
    model: Option<&'static str>,
    price: Option<Price>,
}

const fn price(input: f64, cache_read: f64, cache_write: f64, cache_write_long: f64, output: f64) -> Option<Price> {
    Some(Price { input, cache_read, cache_write, cache_write_long, output })
}

const OPUS: UsageModel = UsageModel { provider: Some("claude"), model: Some("claude-opus-4-5"), price: price(5.0, 0.5, 6.25, 10.0, 25.0) };
const SONNET: UsageModel =
    UsageModel { provider: Some("claude"), model: Some("claude-sonnet-4-5"), price: price(3.0, 0.3, 3.75, 6.0, 15.0) };
const CODEX: UsageModel = UsageModel { provider: Some("chatgpt"), model: Some("gpt-5.1-codex"), price: price(1.25, 0.125, 0.0, 0.0, 10.0) };
// Un modèle OpenRouter : absent de la table de prix du harness.
const QWEN: UsageModel = UsageModel { provider: Some("opencode"), model: Some("openrouter/qwen3-coder"), price: None };
// Un rapport dont le moteur ne nomme pas le modèle : compté au prix du rapport.
const UNNAMED: UsageModel = UsageModel { provider: Some("claude"), model: None, price: price(3.0, 0.3, 3.75, 6.0, 15.0) };
// Un ancien événement dont le tour n'a pas pu être retrouvé.
const ORPHAN: UsageModel = UsageModel { provider: None, model: Some("claude-sonnet-4-5"), price: price(3.0, 0.3, 3.75, 6.0, 15.0) };

/// Une tranche simulée d'un modèle : tokens tirés de `rng`, coût d'après son prix.
fn usage_bucket(slot_start_ms: i64, m: &UsageModel, rng: &mut Mulberry32, cost_split: CostSplit) -> UsageBucket {
    let input = js_round(2_000.0 + rng.next_f64() * 30_000.0);
    let claude = m.provider == Some("claude");
    let cache_read = js_round(input * 3.0 * rng.next_f64());
    let cache_write = if claude { js_round(input * 0.3 * rng.next_f64()) } else { 0.0 };
    let cache_write_long = if claude && rng.next_f64() < 0.2 { js_round(input * 0.1 * rng.next_f64()) } else { 0.0 };
    let output = js_round(500.0 + rng.next_f64() * 8_000.0);
    let reports = 1 + rng.below(4) as u64;
    let cost_usd = m.price.as_ref().map(|p| {
        js_round(
            (input * p.input
                + cache_read * p.cache_read
                + cache_write * p.cache_write
                + cache_write_long * p.cache_write_long
                + output * p.output)
                / 1e6
                * 1e6,
        ) / 1e6
    });
    UsageBucket {
        slot_start_ms,
        provider: m.provider.map(str::to_string),
        model: m.model.map(str::to_string),
        input: input as u64,
        cache_read: cache_read as u64,
        cache_write: cache_write as u64,
        cache_write_long: cache_write_long as u64,
        output: output as u64,
        cost_usd,
        cost_split,
        cost_estimated: false,
        reports,
    }
}

/// L'usage simulé de `[since_ms, until_ms)` : activité de 6 h à 21 h UTC, un jour UTC sur sept
/// vide, rien après `now_ms`. Plusieurs fournisseurs, un modèle sans prix, un modèle non nommé,
/// des paires à plusieurs modèles (`proportional`) et de rares fournisseurs inconnus.
pub fn usage_fixture(since_ms: i64, until_ms: i64, now_ms: i64) -> UsageSummary {
    let mut buckets: Vec<UsageBucket> = Vec::new();
    let mut reports: Vec<(Option<String>, u64)> = Vec::new();
    let mut h = since_ms.div_euclid(USAGE_HOUR);
    while h * USAGE_HOUR < until_ms {
        let hour_index = h;
        h += 1;
        let day = hour_index.div_euclid(24);
        let hour = hour_index.rem_euclid(24);
        if day % 7 == 3 || !(6..=21).contains(&hour) {
            continue;
        }
        let mut rng = Mulberry32::new((hour_index as u64).wrapping_mul(2654435761) as u32);
        if rng.next_f64() > 0.55 {
            continue;
        }
        let slot = hour_index * USAGE_HOUR + rng.below(4) as i64 * USAGE_SLOT;
        if slot < since_ms || slot >= until_ms || slot > now_ms {
            continue;
        }
        let roll = rng.next_f64();
        let mut out = Vec::new();
        if roll < 0.12 {
            out.push(usage_bucket(slot, &OPUS, &mut rng, CostSplit::Proportional));
            out.push(usage_bucket(slot, &SONNET, &mut rng, CostSplit::Proportional));
        } else {
            let m = if roll < 0.4 {
                &OPUS
            } else if roll < 0.6 {
                &SONNET
            } else if roll < 0.82 {
                &CODEX
            } else if roll < 0.95 {
                &QWEN
            } else if roll < 0.985 {
                &UNNAMED
            } else {
                &ORPHAN
            };
            out.push(usage_bucket(slot, m, &mut rng, CostSplit::Exact));
            // Un sous-agent Codex lancé par la même tâche, dans la même tranche.
            if m.provider == Some("claude") && rng.next_f64() < 0.25 {
                out.push(usage_bucket(slot, &CODEX, &mut rng, CostSplit::Exact));
            }
        }
        for b in out {
            match reports.iter_mut().find(|(p, _)| *p == b.provider) {
                Some((_, n)) => *n += b.reports,
                None => reports.push((b.provider.clone(), b.reports)),
            }
            buckets.push(b);
        }
    }
    buckets.sort_by(|a, b| {
        a.slot_start_ms
            .cmp(&b.slot_start_ms)
            .then_with(|| a.provider.clone().unwrap_or_default().cmp(&b.provider.clone().unwrap_or_default()))
            .then_with(|| a.model.clone().unwrap_or_default().cmp(&b.model.clone().unwrap_or_default()))
    });
    // Tâches distinctes : une pour une dizaine de rapports, au moins une.
    let mut providers: Vec<ProviderTasks> = reports
        .into_iter()
        .map(|(provider, n)| ProviderTasks { provider, tasks: (js_round(n as f64 / 10.0) as u64).max(1) })
        .collect();
    let key = |p: &Option<String>| p.clone().unwrap_or_else(|| "~".into());
    providers.sort_by(|a, b| b.tasks.cmp(&a.tasks).then_with(|| key(&a.provider).cmp(&key(&b.provider))));
    UsageSummary {
        since_ms,
        until_ms,
        read_at_ms: now_ms,
        prices_as_of: USAGE_PRICES_AS_OF.into(),
        buckets,
        providers,
    }
}
