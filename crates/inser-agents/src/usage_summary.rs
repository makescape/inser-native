//! Détail « Coût et tokens » de la page « Forfait et usage » (port de `usageSummary.ts`, pur).
//! Le harness rend des tranches de 15 minutes UTC (`harness_usage_summary`) ; tous les fuseaux
//! réels ont un décalage multiple de 15 minutes, donc ces tranches se regroupent exactement en
//! heures et en jours locaux, changements d'heure compris. Un coût inconnu n'est
//! jamais compté, ses tokens le sont à part (« sans prix ») ; une répartition au prorata est signalée.
//!
//! Les fonctions qui dépendent de l'heure locale prennent un [`Zone`] ([`crate::zone::LocalZone`]).

use inser_core::i18n::tr;
use inser_core::tr_format;

use chrono::{Duration, Timelike};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use std::collections::HashMap;

use crate::harness::{CostSplit, EngineDescriptor, LocalProvider, ModelInfo, UsageBucket, UsageSummary};
use crate::zone::{Zone, number, from_local, group, midnight, short_date, to_local};

/// US31 · T154 : coût et durées par tentative d'une comparaison.
pub mod attempt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum UsagePeriod {
    #[serde(rename = "24h")]
    Day,
    #[serde(rename = "7d")]
    Week,
    #[serde(rename = "30d")]
    Month,
    #[serde(rename = "90d")]
    Quarter,
}

/// Mesure du détail : coût équivalent API, ou tokens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UsageMetric {
    Cost,
    Tokens,
}

/// Le tableau : une ligne par modèle, ou par jour (par heure sur 24 h).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UsageBreakdown {
    Model,
    Time,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UsageResolution {
    Hour,
    Day,
}

/// Une période proposée : sa valeur, son libellé, ses jours.
pub struct PeriodOption {
    pub value: UsagePeriod,
    pub label: &'static str,
    pub days: i64,
}

pub fn usage_periods() -> [PeriodOption; 4] {
    [
        PeriodOption { value: UsagePeriod::Day, label: tr("24h", "24 h"), days: 1 },
        PeriodOption { value: UsagePeriod::Week, label: tr("7d", "7 j"), days: 7 },
        PeriodOption { value: UsagePeriod::Month, label: tr("30d", "30 j"), days: 30 },
        PeriodOption { value: UsagePeriod::Quarter, label: tr("90d", "90 j"), days: 90 },
    ]
}

pub fn usage_metrics() -> [(UsageMetric, &'static str); 2] {
    [(UsageMetric::Cost, tr("Cost", "Coût")), (UsageMetric::Tokens, "Tokens")]
}

impl UsagePeriod {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Day => "24h",
            Self::Week => "7d",
            Self::Month => "30d",
            Self::Quarter => "90d",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        usage_periods().iter().map(|p| p.value).find(|p| p.as_str() == s)
    }
    pub fn days(self) -> i64 {
        usage_periods().iter().find(|p| p.value == self).map_or(1, |p| p.days)
    }
}

/// Une tranche du harness : 15 minutes.
pub const SLOT_MS: i64 = 15 * 60_000;
const HOUR_MS: i64 = 3_600_000;

/// Barres par heure pour 24 h, par jour au-delà.
pub fn resolution_of(period: UsagePeriod) -> UsageResolution {
    if period == UsagePeriod::Day { UsageResolution::Hour } else { UsageResolution::Day }
}

/// Une plage `[since_ms, until_ms)` en ms UTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Range {
    pub since_ms: i64,
    pub until_ms: i64,
}

/// Le début de l'heure locale qui contient `at` (une heure locale dure une heure réelle).
fn hour_start(at: i64, zone: &dyn Zone) -> i64 {
    let l = to_local(zone, at);
    at - i64::from(l.minute()) * 60_000 - i64::from(l.second()) * 1000 - i64::from(l.nanosecond() / 1_000_000)
}

/// La plage lue pour une période, bornes multiples de 15 minutes : 24 h, l'heure locale entamée
/// et les 23 précédentes ; N jours, de minuit local il y a N − 1 jours jusqu'à maintenant.
/// `until_ms` est la fin de la tranche de 15 minutes en cours.
pub fn period_range(period: UsagePeriod, now: i64, zone: &dyn Zone) -> Range {
    let until_ms = now.div_euclid(SLOT_MS) * SLOT_MS + SLOT_MS;
    if period == UsagePeriod::Day {
        return Range { since_ms: hour_start(now, zone) - 23 * HOUR_MS, until_ms };
    }
    let date = to_local(zone, now).date() - Duration::days(period.days() - 1);
    Range { since_ms: from_local(zone, midnight(date)), until_ms }
}

// ---------- totaux ----------

/// Ce qu'un ensemble de tranches a consommé.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UsageTotals {
    pub input: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub cache_write_long: u64,
    pub output: u64,
    /// Tous les tokens, les sans-prix compris.
    pub tokens: u64,
    /// Somme des montants connus. Aucun prix et un montant nul restent distincts.
    pub known_usd: Option<f64>,
    /// Tokens des tranches sans prix : leur coût n'est ni estimé ni compté.
    pub unpriced_tokens: u64,
    /// Une partie du coût vient d'une répartition au prorata.
    pub proportional: bool,
    pub estimated: bool,
    /// Totaux locaux dont le détail entrée, sortie et cache n'est pas connu.
    pub unclassified: u64,
    pub reports: u64,
}

pub fn empty_totals() -> UsageTotals {
    UsageTotals::default()
}

/// Les tokens d'une tranche, tous types confondus.
pub fn bucket_tokens(b: &UsageBucket) -> u64 {
    let missing = if let CostSplit::Unclassified(n) = b.cost_split { n } else { 0 };
    [b.input, b.cache_read, b.cache_write, b.cache_write_long, b.output].into_iter().fold(missing, u64::saturating_add)
}

fn add(t: &mut UsageTotals, b: &UsageBucket) {
    let tokens = bucket_tokens(b);
    t.input = t.input.saturating_add(b.input);
    t.cache_read = t.cache_read.saturating_add(b.cache_read);
    t.cache_write = t.cache_write.saturating_add(b.cache_write);
    t.cache_write_long = t.cache_write_long.saturating_add(b.cache_write_long);
    t.output = t.output.saturating_add(b.output);
    t.tokens = t.tokens.saturating_add(tokens);
    if let CostSplit::Unclassified(n) = b.cost_split {
        t.unclassified = t.unclassified.saturating_add(n);
    }
    match b.cost_usd {
        None => t.unpriced_tokens = t.unpriced_tokens.saturating_add(tokens),
        Some(c) => {
            *t.known_usd.get_or_insert(0.0) += c;
            t.estimated |= b.cost_estimated;
            if b.cost_split == CostSplit::Proportional {
                t.proportional = true;
            }
        }
    }
    t.reports = t.reports.saturating_add(b.reports);
}

/// Totaux de tranches : tokens par type, coût connu, tokens sans prix, présence de prorata.
pub fn totals(buckets: &[UsageBucket]) -> UsageTotals {
    let mut t = empty_totals();
    for b in buckets {
        add(&mut t, b);
    }
    t
}

/// La valeur d'une mesure.
pub fn metric_value(t: &UsageTotals, metric: UsageMetric) -> f64 {
    match metric {
        // Les parts et hauteurs ne portent que sur la somme connue.
        UsageMetric::Cost => t.known_usd.unwrap_or_default(),
        UsageMetric::Tokens => t.tokens as f64,
    }
}

/// Rien n'a été consommé sur la période.
pub fn is_empty(summary: &UsageSummary) -> bool {
    !summary.buckets.iter().any(|b| bucket_tokens(b) > 0 || b.reports > 0)
}

// ---------- répartitions ----------

#[derive(Debug, Clone, PartialEq)]
pub struct ProviderRow {
    pub provider: Option<String>,
    pub totals: UsageTotals,
    pub tasks: Option<u64>,
    pub share: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ModelRow {
    pub provider: Option<String>,
    pub model: Option<String>,
    pub totals: UsageTotals,
    pub share: f64,
}

/// De la plus forte à la plus faible selon la mesure, puis par tokens, puis par nom (inconnu en dernier).
fn by_metric(a: (&UsageTotals, Option<&str>), b: (&UsageTotals, Option<&str>), metric: UsageMetric) -> std::cmp::Ordering {
    metric_value(b.0, metric)
        .total_cmp(&metric_value(a.0, metric))
        .then(b.0.tokens.cmp(&a.0.tokens))
        .then_with(|| crate::derive::locale_cmp(a.1.unwrap_or("\u{ffff}"), b.1.unwrap_or("\u{ffff}")))
}

fn shares(values: &[f64]) -> Vec<f64> {
    let sum: f64 = values.iter().sum();
    values.iter().map(|v| if sum > 0.0 { v / sum } else { 0.0 }).collect()
}

/// Un total par fournisseur, avec ses tâches distinctes et sa part, trié selon la mesure.
pub fn by_provider(summary: &UsageSummary, metric: UsageMetric) -> Vec<ProviderRow> {
    let mut rows: Vec<ProviderRow> = Vec::new();
    for b in &summary.buckets {
        let at = match rows.iter().position(|r| r.provider == b.provider) {
            Some(at) => at,
            None => {
                rows.push(ProviderRow { provider: b.provider.clone(), totals: empty_totals(), tasks: None, share: 0.0 });
                rows.len() - 1
            }
        };
        add(&mut rows[at].totals, b);
    }
    for p in &summary.providers {
        if let Some(row) = rows.iter_mut().find(|r| r.provider == p.provider) {
            row.tasks = Some(p.tasks);
        }
    }
    let s = shares(&rows.iter().map(|r| metric_value(&r.totals, metric)).collect::<Vec<_>>());
    for (r, share) in rows.iter_mut().zip(s) {
        r.share = share;
    }
    rows.sort_by(|a, b| by_metric((&a.totals, a.provider.as_deref()), (&b.totals, b.provider.as_deref()), metric));
    rows
}

/// Une ligne par fournisseur et modèle, triée selon la mesure.
pub fn by_model(buckets: &[UsageBucket], metric: UsageMetric) -> Vec<ModelRow> {
    let mut rows: Vec<ModelRow> = Vec::new();
    for b in buckets {
        let at = match rows.iter().position(|r| r.provider == b.provider && r.model == b.model) {
            Some(at) => at,
            None => {
                rows.push(ModelRow { provider: b.provider.clone(), model: b.model.clone(), totals: empty_totals(), share: 0.0 });
                rows.len() - 1
            }
        };
        add(&mut rows[at].totals, b);
    }
    let s = shares(&rows.iter().map(|r| metric_value(&r.totals, metric)).collect::<Vec<_>>());
    for (r, share) in rows.iter_mut().zip(s) {
        r.share = share;
    }
    rows.sort_by(|a, b| by_metric((&a.totals, a.model.as_deref()), (&b.totals, b.model.as_deref()), metric));
    rows
}

// ---------- par fournisseur (onglet d'un compte) ----------

/// Le fournisseur de chaque modèle d'après les catalogues déjà lus des moteurs (`harness_models`,
/// clés `moteur` ou `moteur@instance`) : un modèle que proposent des moteurs de fournisseurs
/// différents n'en a aucun. Jamais deviné d'après le nom du modèle.
pub fn catalog_owners(models: &HashMap<String, Vec<ModelInfo>>, engines: &[EngineDescriptor]) -> HashMap<String, String> {
    let mut owners: HashMap<String, Option<String>> = HashMap::new();
    for (key, list) in models {
        let engine = key.split('@').next().unwrap_or(key);
        let Some(provider) = engines.iter().find(|e| e.id == engine).map(|e| &e.provider) else { continue };
        for m in list {
            owners
                .entry(m.id.clone())
                .and_modify(|o| {
                    if o.as_ref() != Some(provider) {
                        *o = None;
                    }
                })
                .or_insert_with(|| Some(provider.clone()));
        }
    }
    owners.into_iter().filter_map(|(model, provider)| provider.map(|p| (model, p))).collect()
}

/// Les tranches sans fournisseur rattachées à celui du catalogue qui propose leur modèle
/// ([`catalog_owners`]) ; les autres gardent `None` (« Fournisseur inconnu »). Les tâches par
/// fournisseur restent celles du harness.
pub fn attribute(summary: &UsageSummary, owners: &HashMap<String, String>) -> UsageSummary {
    let mut out = summary.clone();
    for b in out.buckets.iter_mut().filter(|b| b.provider.is_none()) {
        b.provider = b.model.as_ref().and_then(|m| owners.get(m)).cloned();
    }
    out
}

/// Les historiques sont déjà dédoublonnés et tarifés par requête. Seules les tranches de
/// la période réellement reçue du Kernel sont ajoutées, même pendant une actualisation.
pub fn include_history(summary: &mut UsageSummary, providers: &[LocalProvider]) {
    for p in providers {
        let before = summary.buckets.len();
        for b in &p.buckets {
            if b.start_ms < summary.since_ms || b.start_ms >= summary.until_ms {
                continue;
            }
            summary.buckets.push(UsageBucket {
                slot_start_ms: b.start_ms,
                provider: Some(p.provider.clone()),
                model: b.model.clone(),
                input: b.counts.input,
                cache_read: b.counts.cache_read,
                cache_write: b.counts.cache_write,
                cache_write_long: b.counts.cache_write_long,
                output: b.counts.output,
                cost_usd: b.cost_usd,
                cost_estimated: b.cost_estimated(&p.provider),
                cost_split: if b.unclassified > 0 { CostSplit::Unclassified(b.unclassified) } else { CostSplit::Exact },
                reports: b.reports,
            });
        }
        if summary.buckets.len() != before {
            // Les sessions distinctes sur 53 semaines ne donnent pas celles de cette période.
            summary.providers.retain(|tasks| tasks.provider.as_deref() != Some(&p.provider));
        }
    }
}

/// Le détail d'un onglet : les tranches et les tâches de son fournisseur ; `None` (« Tous les
/// comptes ») : tout, fournisseur inconnu compris.
pub fn only_provider(summary: &UsageSummary, only: Option<&str>) -> UsageSummary {
    let Some(only) = only else { return summary.clone() };
    UsageSummary {
        buckets: summary.buckets.iter().filter(|b| b.provider.as_deref() == Some(only)).cloned().collect(),
        providers: summary.providers.iter().filter(|p| p.provider.as_deref() == Some(only)).cloned().collect(),
        ..summary.clone()
    }
}

/// La période sans consommation (AC-1.5), pour tous les comptes ou pour le fournisseur d'un onglet.
pub fn empty_text(provider_name: Option<&str>) -> String {
    match provider_name {
        None => tr("No activity in this period", "Aucune activité sur la période").into(),
        Some(name) => tr_format!("No activity for {name} in this period", "Aucune activité du fournisseur {name} sur la période"),
    }
}

// ---------- dans le temps ----------

/// Une heure ou un jour local : `[start_ms, end_ms)`, et ce qui y a été consommé.
#[derive(Debug, Clone, PartialEq)]
pub struct SeriesPoint {
    pub start_ms: i64,
    pub end_ms: i64,
    pub totals: UsageTotals,
}

/// Le début de l'heure ou du jour local suivant `start` (un jour local dure 23, 24 ou 25 heures).
fn next_start(start: i64, resolution: UsageResolution, zone: &dyn Zone) -> i64 {
    match resolution {
        UsageResolution::Hour => start + HOUR_MS,
        UsageResolution::Day => {
            let date = to_local(zone, start).date() + Duration::days(1);
            from_local(zone, midnight(date))
        }
    }
}

/// Le début de l'heure ou du jour local qui contient `at`.
fn start_of(at: i64, resolution: UsageResolution, zone: &dyn Zone) -> i64 {
    match resolution {
        UsageResolution::Hour => hour_start(at, zone),
        UsageResolution::Day => from_local(zone, midnight(to_local(zone, at).date())),
    }
}

/// La série par heure ou par jour local de la plage, heures et jours vides compris, du plus
/// ancien au plus récent. Une tranche hors de la plage est ignorée.
pub fn local_series(buckets: &[UsageBucket], resolution: UsageResolution, range: Range, zone: &dyn Zone) -> Vec<SeriesPoint> {
    let mut points: Vec<SeriesPoint> = Vec::new();
    let mut start = start_of(range.since_ms, resolution, zone);
    while start < range.until_ms {
        let end = next_start(start, resolution, zone);
        if end <= start {
            break;
        }
        points.push(SeriesPoint { start_ms: start, end_ms: end, totals: empty_totals() });
        start = end;
    }
    for b in buckets {
        if b.slot_start_ms < range.since_ms || b.slot_start_ms >= range.until_ms {
            continue;
        }
        // Les points sont contigus et triés : le dernier qui commence avant la tranche.
        let at = points.partition_point(|p| p.start_ms <= b.slot_start_ms);
        if let Some(p) = at.checked_sub(1).and_then(|i| points.get_mut(i))
            && b.slot_start_ms < p.end_ms
        {
            add(&mut p.totals, b);
        }
    }
    points
}

/// Les heures ou jours avec activité, du plus récent au plus ancien (tableau « Par jour »).
pub fn by_time(series: &[SeriesPoint]) -> Vec<SeriesPoint> {
    series.iter().rev().filter(|p| p.totals.tokens > 0 || p.totals.reports > 0).cloned().collect()
}

// ---------- libellés ----------

/// « 12,34 $ », « < 0,01 $ », « 0 $ ».
pub fn format_usd(usd: f64) -> String {
    if usd == 0.0 {
        return tr("$0", "0 $").into();
    }
    if usd > 0.0 && usd < 0.01 {
        return tr("< $0.01", "< 0,01 $").into();
    }
    tr_format!("${}", "{} $", number(usd, 2, 2))
}

/// Garder lisibles les estimations de quelques requêtes, même sous le centime.
pub fn estimated_usd(usd: f64) -> String {
    if usd > 0.0 && usd < 0.01 {
        if usd < 0.000001 {
            return tr("< $0.000001", "< 0,000001 $").into();
        }
        return tr_format!("≈ ${}", "≈ {} $", number(usd, 2, 6));
    }
    format!("≈ {}", format_usd(usd))
}

/// Une décimale sous 100, aucune au-delà : « 1,2 », « 12,5 », « 123 ».
fn short(n: f64) -> String {
    number(n, 0, if n.abs() < 100.0 { 1 } else { 0 })
}

/// « 850 », « 12,3 k », « 1,2 M », « 3,4 Md ».
pub fn format_tokens(n: f64) -> String {
    let abs = n.abs();
    if abs < 1_000.0 {
        return group(n.round() as i64);
    }
    // Arrondi d'abord : 999 950 s'écrit « 1 M », pas « 1 000 k ».
    if abs < 999_950.0 {
        return tr_format!("{}K", "{} k", short(n / 1_000.0));
    }
    if abs < 999_950_000.0 {
        return tr_format!("{}M", "{} M", short(n / 1_000_000.0));
    }
    tr_format!("{}B", "{} Md", short(n / 1_000_000_000.0))
}

/// Le nombre exact, groupé selon la langue affichée (infobulles, lecteurs d'écran).
pub fn exact_tokens(n: u64) -> String {
    crate::zone::group_digits(&n.to_string())
}

/// « Modèle non précisé » quand le moteur ne l'a pas nommé.
pub fn model_label(model: Option<&str>) -> String {
    model.unwrap_or(tr("Unspecified model", "Modèle non précisé")).to_string()
}

fn engine_of_provider<'a>(provider: &str, engines: &'a [EngineDescriptor]) -> Option<&'a EngineDescriptor> {
    engines.iter().find(|e| e.provider == provider)
}

/// Le nom du fournisseur (registre du harness), sa chaîne brute sinon ; `None` : « Fournisseur inconnu ».
pub fn provider_label(provider: Option<&str>, engines: &[EngineDescriptor]) -> String {
    let Some(provider) = provider else { return tr("Unknown provider", "Fournisseur inconnu").into() };
    engine_of_provider(provider, engines).map_or(provider.to_string(), |e| e.provider_name.clone())
}

/// L'id du moteur du fournisseur, clé de l'icône ; `None` : fournisseur absent du registre.
pub fn provider_icon_key(provider: Option<&str>, engines: &[EngineDescriptor]) -> Option<String> {
    engine_of_provider(provider?, engines).map(|e| e.id.clone())
}

/// Une heure (« 14 h », précédée du jour quand ce n'est pas celui de `now`) ou un jour (« lun. 3 nov. »).
pub fn point_label(start_ms: i64, resolution: UsageResolution, now: i64, zone: &dyn Zone) -> String {
    let d = to_local(zone, start_ms);
    let day = short_date(d.date());
    if resolution == UsageResolution::Day {
        return day;
    }
    let hour = tr_format!("{:02}:00", "{} h", d.hour());
    if d.date() == to_local(zone, now).date() { hour } else { format!("{day}, {hour}") }
}

/// « + 1,2 M tokens sans prix » sous le total.
pub fn unpriced_note(tokens: u64) -> String {
    let s = if tokens > 1 || (tokens == 0 && !inser_core::i18n::is_fr()) { "s" } else { "" };
    tr_format!("+ {} unpriced token{s}", "+ {} token{s} sans prix", format_tokens(tokens as f64))
}

/// Une date absente ou incohérente ne devient jamais celle de la table locale.
pub fn price_date(value: &str) -> Option<&str> {
    (value.len() == 10 && chrono::NaiveDate::parse_from_str(value, "%Y-%m-%d").is_ok()).then_some(value)
}

/// La valeur d'une mesure, mise en forme.
pub fn format_metric(t: &UsageTotals, metric: UsageMetric) -> String {
    match metric {
        UsageMetric::Cost => match t.known_usd {
            Some(usd) if t.estimated || t.proportional => estimated_usd(usd),
            Some(usd) => format_usd(usd),
            None if t.tokens == 0 && t.reports == 0 => tr("No activity", "Aucune activité").into(),
            None => tr("Unpriced", "Sans prix").into(),
        },
        UsageMetric::Tokens => format_tokens(t.tokens as f64),
    }
}

// ---------- préférences de la page ----------

/// Ce que mesure le calendrier de la page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HeatPref {
    Turns,
    Tokens,
}

/// Ce que la page « Forfait et usage » garde d'une ouverture à l'autre (revalidé à la lecture) :
/// période, mesure et tableau du détail ; onglet (`all` ou la clé d'un compte, `usage_key`) ;
/// mesure du calendrier ; et le choix d'inclure les historiques locaux.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsagePrefs {
    pub period: UsagePeriod,
    pub metric: UsageMetric,
    pub breakdown: UsageBreakdown,
    pub tab: String,
    pub heat: HeatPref,
    pub local: bool,
}

impl Default for UsagePrefs {
    fn default() -> Self {
        Self {
            period: UsagePeriod::Month,
            metric: UsageMetric::Cost,
            breakdown: UsageBreakdown::Model,
            tab: "all".into(),
            heat: HeatPref::Turns,
            local: false,
        }
    }
}

pub fn default_usage_prefs() -> UsagePrefs {
    UsagePrefs::default()
}

pub const USAGE_PREFS_KEY: &str = "inser.agents.usagePage";

/// Valide un objet lu : champ absent ou invalide remis à son défaut.
pub fn parse_usage_prefs(input: &Value) -> UsagePrefs {
    let d = UsagePrefs::default();
    let Some(raw) = input.as_object() else { return d };
    let s = |k: &str| raw.get(k).and_then(Value::as_str);
    UsagePrefs {
        period: s("period").and_then(UsagePeriod::parse).unwrap_or(d.period),
        metric: match s("metric") {
            Some("cost") => UsageMetric::Cost,
            Some("tokens") => UsageMetric::Tokens,
            _ => d.metric,
        },
        breakdown: match s("breakdown") {
            Some("model") => UsageBreakdown::Model,
            Some("time") => UsageBreakdown::Time,
            _ => d.breakdown,
        },
        tab: s("tab").filter(|t| !t.is_empty() && t.len() <= 512).map_or(d.tab, str::to_string),
        heat: match s("heat") {
            Some("turns") => HeatPref::Turns,
            Some("tokens") => HeatPref::Tokens,
            _ => d.heat,
        },
        local: raw.get("local") == Some(&Value::Bool(true)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::ProviderTasks;
    use crate::zone::FixedZone;
    use crate::zone::tests::paris;
    use chrono::Datelike;
    use serde_json::json;

    const H: i64 = 3_600_000;
    const M: i64 = 60_000;

    fn utc(y: i32, m: u32, d: u32, h: u32, min: u32) -> i64 {
        chrono::NaiveDate::from_ymd_opt(y, m, d).unwrap().and_hms_opt(h, min, 0).unwrap().and_utc().timestamp_millis()
    }

    /// Pacific/Chatham autour de fin 2026 : +12:45, +13:45 depuis le 27/09/2026 (2:45 locale).
    fn chatham(ms: i64) -> i32 {
        if ms >= utc(2026, 9, 26, 14, 0) && ms < utc(2027, 4, 3, 14, 0) { 825 } else { 765 }
    }

    fn bucket(slot_start_ms: i64) -> UsageBucket {
        UsageBucket {
            slot_start_ms,
            provider: Some("claude".into()),
            model: Some("claude-opus-4-5".into()),
            input: 100,
            cache_read: 0,
            cache_write: 0,
            cache_write_long: 0,
            output: 0,
            cost_usd: Some(1.0),
            cost_split: CostSplit::Exact,
            cost_estimated: false,
            reports: 1,
        }
    }

    fn summary(buckets: Vec<UsageBucket>, providers: Vec<ProviderTasks>) -> UsageSummary {
        UsageSummary { since_ms: 0, until_ms: 0, read_at_ms: 0, prices_as_of: "2026-11-15".into(), buckets, providers }
    }

    #[test]
    fn bash_opencode_recorded_cost_is_not_a_reference_estimate() {
        use inser_core::local_activity::{Bucket, Counts};
        for usd in [0.0, 0.25] {
            let mut sm = summary(vec![], vec![]);
            sm.until_ms = SLOT_MS;
            let bash = LocalProvider {
                provider: "opencode".into(),
                buckets: vec![
                    Bucket { counts: Counts { input: 100, ..Counts::default() }, cost_usd: Some(usd), reports: 1, ..Bucket::default() },
                    Bucket { counts: Counts { output: 9, ..Counts::default() }, reports: 1, ..Bucket::default() },
                ],
                ..LocalProvider::default()
            };
            include_history(&mut sm, &[bash]);
            let total = totals(&sm.buckets);
            assert_eq!((total.tokens, total.known_usd, total.unpriced_tokens), (109, Some(usd), 9));
            assert!(!total.estimated && !total.proportional);
            assert_eq!(format_metric(&total, UsageMetric::Cost), format_usd(usd));
        }
    }

    #[test]
    fn local_detail_honors_both_bounds_and_preserves_partial_unknown_types_and_estimate() {
        use inser_core::local_activity::{Bucket, Counts};
        let cli = LocalProvider {
            provider: "chatgpt".into(),
            buckets: vec![
                Bucket { start_ms: 0, unclassified: 99, ..Bucket::default() },
                Bucket::codex_reference(SLOT_MS, "gpt-6.3-astra", Counts { input: 20_000, cache_read: 10_000, ..Counts::default() }),
                Bucket { start_ms: SLOT_MS, unclassified: 100, reports: 1, ..Bucket::default() },
                Bucket { start_ms: 2 * SLOT_MS, unclassified: 99, ..Bucket::default() },
            ],
            ..LocalProvider::default()
        };
        let mut sm = summary(vec![bucket(SLOT_MS)], vec![ProviderTasks { provider: Some("chatgpt".into()), tasks: 1 }]);
        sm.since_ms = SLOT_MS;
        sm.until_ms = 2 * SLOT_MS;
        include_history(&mut sm, &[cli]);
        let only = only_provider(&sm, Some("chatgpt"));
        let t = totals(&only.buckets);
        assert!(only.providers.is_empty());
        assert_eq!((t.tokens, t.unpriced_tokens, t.unclassified), (30_100, 100, 100));
        assert!(t.estimated && !t.proportional);
        assert_eq!(format_metric(&t, UsageMetric::Cost), "≈ $0.16");
        assert_eq!(totals(&sm.buckets).tokens, 30_200);
        let unknown = totals(&only.buckets[1..]);
        assert_eq!(format_metric(&unknown, UsageMetric::Cost), "Unpriced");
        let zero = UsageTotals { known_usd: Some(0.0), tokens: 101, ..unknown };
        assert_eq!(format_metric(&zero, UsageMetric::Cost), "$0");
        assert_eq!(format_metric(&empty_totals(), UsageMetric::Cost), "No activity");
        let blank = UsageBucket { input: 0, cost_usd: None, ..bucket(0) };
        assert_eq!(format_metric(&totals(&[blank]), UsageMetric::Cost), "Unpriced");
    }

    #[test]
    fn rpc_old_and_new_dates_estimates_and_partial_fields_are_independent() {
        let mut value = serde_json::to_value(summary(vec![bucket(0)], vec![])).unwrap();
        assert!(value["buckets"][0].get("costEstimated").is_none());
        value["pricesAsOf"] = Value::Null;
        let old: UsageSummary = serde_json::from_value(value.clone()).unwrap();
        assert!(price_date(&old.prices_as_of).is_none());
        assert!(!old.buckets[0].cost_estimated);
        value["buckets"][0]["costEstimated"] = json!(true);
        let new: UsageSummary = serde_json::from_value(value).unwrap();
        assert!(totals(&new.buckets).estimated);
        assert_eq!(format_metric(&totals(&new.buckets), UsageMetric::Cost), "≈ $1.00");
        assert_eq!(price_date("2026-12-21"), Some("2026-12-21"));
        for bad in ["missing", "2026-02-29", "21-12-2026", "2026-12-01T10:00Z"] {
            assert_eq!(price_date(bad), None);
        }
    }

    fn hours(points: &[SeriesPoint], zone: &dyn Zone) -> Vec<u32> {
        points.iter().map(|p| to_local(zone, p.start_ms).hour()).collect()
    }

    // « Paris, 7 jours sur le passage à l'heure d'hiver : jours locaux de 24 et 25 heures, tranches au bon jour »
    #[test]
    fn paris_week_over_dst() {
        let z: &dyn Zone = &paris;
        let now = utc(2026, 10, 26, 9, 20);
        assert_eq!(z.offset_minutes(now), 60);
        let range = period_range(UsagePeriod::Week, now, z);
        assert_eq!(range, Range { since_ms: utc(2026, 10, 19, 22, 0), until_ms: utc(2026, 10, 26, 9, 30) });
        let buckets = vec![
            bucket(utc(2026, 10, 24, 21, 45)),
            bucket(utc(2026, 10, 24, 22, 0)),
            bucket(utc(2026, 10, 25, 22, 45)),
            bucket(utc(2026, 10, 25, 23, 0)),
            bucket(utc(2026, 10, 26, 9, 15)),
            bucket(utc(2026, 10, 26, 9, 30)),
        ];
        let series = local_series(&buckets, UsageResolution::Day, range, z);
        assert_eq!(series.len(), 7);
        assert_eq!(series.iter().map(|p| to_local(z, p.start_ms).day()).collect::<Vec<_>>(), [20, 21, 22, 23, 24, 25, 26]);
        assert!(series.iter().all(|p| to_local(z, p.start_ms).hour() == 0));
        assert_eq!(series[5].end_ms - series[5].start_ms, 25 * H);
        assert_eq!(series[4].end_ms - series[4].start_ms, 24 * H);
        assert_eq!(series.iter().map(|p| p.totals.reports).collect::<Vec<_>>(), [0, 0, 0, 0, 1, 2, 2]);
        assert_eq!(by_time(&series).iter().map(|p| to_local(z, p.start_ms).day()).collect::<Vec<_>>(), [26, 25, 24]);
        assert_eq!(point_label(series[5].start_ms, UsageResolution::Day, now, z), "Sun, Oct 25");
    }

    // « Paris, 24 h sur le changement d'heure : 24 heures réelles, 2 h locale deux fois »
    #[test]
    fn paris_day_over_dst() {
        let z: &dyn Zone = &paris;
        let now = utc(2026, 10, 25, 9, 20);
        assert_eq!(z.offset_minutes(now), 60);
        let range = period_range(UsagePeriod::Day, now, z);
        assert_eq!(range, Range { since_ms: utc(2026, 10, 24, 10, 0), until_ms: utc(2026, 10, 25, 9, 30) });
        let series = local_series(&[bucket(utc(2026, 10, 25, 0, 15)), bucket(utc(2026, 10, 25, 1, 15))], UsageResolution::Hour, range, z);
        assert_eq!(series.len(), 24);
        let h = hours(&series, z);
        assert_eq!(h.iter().filter(|x| **x == 2).count(), 2);
        assert_eq!(h.last(), Some(&10));
        let twos: Vec<u64> = series.iter().filter(|p| to_local(z, p.start_ms).hour() == 2).map(|p| p.totals.reports).collect();
        assert_eq!(twos, [1, 1]);
        assert_eq!(point_label(series[23].start_ms, UsageResolution::Hour, now, z), "10:00");
        assert_eq!(point_label(series[0].start_ms, UsageResolution::Hour, now, z), "Sat, Oct 24, 12:00");
    }

    // « Kolkata : heures locales à la demi-heure UTC, tranches réparties exactement »
    #[test]
    fn kolkata() {
        let z = FixedZone(330);
        let now = utc(2026, 11, 30, 4, 50);
        let range = period_range(UsagePeriod::Day, now, &z);
        assert_eq!(range.since_ms, utc(2026, 11, 29, 5, 30));
        assert_eq!(range.until_ms, utc(2026, 11, 30, 5, 0));
        assert_eq!(range.since_ms % SLOT_MS, 0);
        let series = local_series(&[bucket(utc(2026, 11, 30, 4, 15)), bucket(utc(2026, 11, 30, 4, 30))], UsageResolution::Hour, range, &z);
        assert_eq!(series.len(), 24);
        assert_eq!(hours(&series, &z).last(), Some(&10));
        assert_eq!(series[22].totals.reports, 1);
        assert_eq!(series[23].totals.reports, 1);
        let days = period_range(UsagePeriod::Month, now, &z);
        assert_eq!(days.since_ms, utc(2026, 10, 31, 18, 30));
        assert_eq!(local_series(&[], UsageResolution::Day, days, &z).len(), 30);
    }

    // « Katmandou : décalage de trois quarts d'heure, bornes toujours multiples de 15 minutes »
    #[test]
    fn kathmandu() {
        let z = FixedZone(345);
        let now = utc(2026, 11, 30, 4, 35);
        let range = period_range(UsagePeriod::Day, now, &z);
        assert_eq!(range.since_ms, utc(2026, 11, 29, 5, 15));
        assert_eq!(range.since_ms % SLOT_MS, 0);
        assert_eq!(range.until_ms % SLOT_MS, 0);
        let series = local_series(&[bucket(utc(2026, 11, 30, 4, 0)), bucket(utc(2026, 11, 30, 4, 15))], UsageResolution::Hour, range, &z);
        assert_eq!(series[22].totals.reports, 1);
        assert_eq!(series[23].totals.reports, 1);
        let days = local_series(
            &[bucket(utc(2026, 11, 29, 18, 0)), bucket(utc(2026, 11, 29, 18, 15))],
            UsageResolution::Day,
            period_range(UsagePeriod::Week, now, &z),
            &z,
        );
        assert_eq!(days[days.len() - 2].totals.reports, 1);
        assert_eq!(days[days.len() - 1].totals.reports, 1);
    }

    // « Chatham : jour local qui change avant minuit UTC, 30 et 90 jours »
    #[test]
    fn chatham_days() {
        let z: &dyn Zone = &chatham;
        let now = utc(2026, 11, 30, 0, 0);
        assert_eq!(z.offset_minutes(now), 825);
        let range = period_range(UsagePeriod::Month, now, z);
        assert_eq!(range.since_ms % SLOT_MS, 0);
        assert_eq!(to_local(z, range.since_ms).hour(), 0);
        assert_eq!(to_local(z, range.since_ms).day(), 1);
        let series = local_series(&[bucket(utc(2026, 11, 29, 10, 0)), bucket(utc(2026, 11, 29, 10, 15))], UsageResolution::Day, range, z);
        assert_eq!(series.len(), 30);
        assert_eq!(series[28].totals.reports, 1);
        assert_eq!(series[29].totals.reports, 1);
        let long = period_range(UsagePeriod::Quarter, now, z);
        assert!(long.until_ms - long.since_ms < 100 * 24 * H);
        assert_eq!(long.since_ms % SLOT_MS, 0);
        assert_eq!(local_series(&[], UsageResolution::Day, long, z).len(), 90);
    }

    // « totaux : types de tokens, coût connu seulement, tokens sans prix, prorata signalé »
    #[test]
    fn totals_rules() {
        let mut a = bucket(0);
        (a.input, a.cache_read, a.cache_write, a.cache_write_long, a.output, a.cost_usd) = (10, 20, 3, 1, 5, Some(0.5));
        let mut b = bucket(SLOT_MS);
        (b.input, b.output, b.cost_usd, b.provider, b.model) =
            (100, 50, None, Some("opencode".into()), Some("openrouter/qwen3-coder".into()));
        let mut c = bucket(SLOT_MS);
        (c.input, c.cost_usd, c.cost_split) = (1, Some(0.25), CostSplit::Proportional);
        assert_eq!(
            totals(&[a, b, c]),
            UsageTotals {
                input: 111,
                cache_read: 20,
                cache_write: 3,
                cache_write_long: 1,
                output: 55,
                tokens: 190,
                known_usd: Some(0.75),
                unpriced_tokens: 150,
                proportional: true,
                estimated: false,
                unclassified: 0,
                reports: 3
            }
        );
        let mut d = bucket(0);
        (d.cost_split, d.cost_usd) = (CostSplit::Proportional, None);
        assert!(!totals(&[d]).proportional);
        assert_eq!(unpriced_note(150), "+ 150 unpriced tokens");
        assert_eq!(unpriced_note(1), "+ 1 unpriced token");
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            assert_eq!(unpriced_note(1), "+ 1 token sans prix");
            assert_eq!(unpriced_note(150), "+ 150 tokens sans prix");
        });
    }

    // « par fournisseur et par modèle : triés selon la mesure, parts, tâches distinctes »
    #[test]
    fn providers_and_models() {
        let b = |provider: Option<&str>, model: Option<&str>, input: u64, cost: Option<f64>| UsageBucket {
            provider: provider.map(Into::into),
            model: model.map(Into::into),
            input,
            cost_usd: cost,
            ..bucket(0)
        };
        let buckets = vec![
            b(Some("claude"), Some("claude-opus-4-5"), 100, Some(9.0)),
            b(Some("claude"), None, 50, Some(1.0)),
            b(Some("chatgpt"), Some("gpt-5.1-codex"), 1_000, Some(2.0)),
            b(Some("opencode"), Some("openrouter/qwen3-coder"), 400, None),
            b(None, Some("claude-sonnet-4-5"), 10, Some(0.0)),
        ];
        let s = summary(
            buckets.clone(),
            vec![ProviderTasks { provider: Some("claude".into()), tasks: 3 }, ProviderTasks { provider: Some("chatgpt".into()), tasks: 1 }],
        );
        let cost = by_provider(&s, UsageMetric::Cost);
        let names = |rows: &[ProviderRow]| rows.iter().map(|r| r.provider.clone()).collect::<Vec<_>>();
        let o = |v: &[Option<&str>]| v.iter().map(|s| s.map(str::to_string)).collect::<Vec<_>>();
        assert_eq!(names(&cost), o(&[Some("claude"), Some("chatgpt"), Some("opencode"), None]));
        assert!((cost[0].share - 10.0 / 12.0).abs() < 1e-9);
        assert_eq!(cost[0].tasks, Some(3));
        assert_eq!(cost[2].tasks, None);
        assert_eq!(cost[2].totals.unpriced_tokens, 400);
        assert_eq!(names(&by_provider(&s, UsageMetric::Tokens)), o(&[Some("chatgpt"), Some("opencode"), Some("claude"), None]));
        let models = |rows: Vec<ModelRow>| rows.into_iter().map(|r| r.model).collect::<Vec<_>>();
        assert_eq!(
            models(by_model(&buckets, UsageMetric::Cost)),
            o(&[Some("claude-opus-4-5"), Some("gpt-5.1-codex"), None, Some("openrouter/qwen3-coder"), Some("claude-sonnet-4-5")])
        );
        let tokens = by_model(&buckets, UsageMetric::Tokens);
        assert!((tokens.iter().map(|r| r.share).sum::<f64>() - 1.0).abs() < 1e-9);
        assert_eq!(
            models(tokens),
            o(&[Some("gpt-5.1-codex"), Some("openrouter/qwen3-coder"), Some("claude-opus-4-5"), None, Some("claude-sonnet-4-5")])
        );
        assert_eq!(totals(&buckets).tokens, 1_560);
        assert!(by_provider(&summary(vec![], vec![]), UsageMetric::Cost).is_empty());
    }

    // « période vide : aucune tranche, ou des tranches sans rien »
    #[test]
    fn empty_period() {
        assert!(is_empty(&summary(vec![], vec![])));
        let mut b = bucket(0);
        (b.input, b.reports) = (0, 0);
        assert!(is_empty(&summary(vec![b], vec![])));
        assert!(!is_empty(&summary(vec![bucket(0)], vec![])));
    }

    // « libellés : dollars, tokens « 1,2 M », modèle et fournisseur inconnus »
    #[test]
    fn labels() {
        let nb = |s: String| s.replace(['\u{202f}', '\u{a0}'], " ");
        assert_eq!(format_usd(0.0), "$0");
        assert_eq!(format_usd(0.004), "< $0.01");
        assert_eq!(nb(format_usd(1234.5)), "$1,234.50");
        assert_eq!(format_tokens(850.0), "850");
        assert_eq!(format_tokens(12_345.0), "12.3K");
        assert_eq!(format_tokens(123_456.0), "123K");
        assert_eq!(format_tokens(1_234_567.0), "1.2M");
        assert_eq!(format_tokens(999_960.0), "1M");
        assert_eq!(format_tokens(3_400_000_000.0), "3.4B");
        assert_eq!(model_label(None), "Unspecified model");
        assert_eq!(model_label(Some("gpt-5.1-codex")), "gpt-5.1-codex");
    }

    // « fournisseur : résolu par `EngineDescriptor.provider`, pas par l'id du moteur »
    #[test]
    fn provider_resolution() {
        let mut codex = crate::usage::tests::engine("codex");
        codex.provider_name = "ChatGPT".into();
        let mut claude = crate::usage::tests::engine("claude");
        claude.provider_name = "Claude".into();
        let engines = [codex, claude];
        assert_eq!(provider_label(Some("chatgpt"), &engines), "ChatGPT");
        assert_eq!(provider_icon_key(Some("chatgpt"), &engines).as_deref(), Some("codex"));
        assert_eq!(provider_label(Some("claude"), &engines), "Claude");
        assert_eq!(provider_icon_key(Some("claude"), &engines).as_deref(), Some("claude"));
        assert_eq!(provider_label(Some("codex"), &engines), "codex");
        assert_eq!(provider_icon_key(Some("codex"), &engines), None);
        assert_eq!(provider_label(Some("kiro"), &[]), "kiro");
        assert_eq!(provider_icon_key(Some("kiro"), &[]), None);
        assert_eq!(provider_label(None, &engines), "Unknown provider");
        assert_eq!(provider_icon_key(None, &engines), None);
    }

    // « onglet d'un compte : Coût et tokens restreint à son fournisseur ; un bucket sans
    // fournisseur n'est rattaché que par le catalogue des moteurs, jamais par son nom »
    #[test]
    fn par_fournisseur_et_rattachement_par_le_catalogue() {
        let engines = [crate::usage::tests::engine("claude"), crate::usage::tests::engine("codex"), crate::usage::tests::engine("opencode")];
        let m = |id: &str| ModelInfo { id: id.into(), resolved_id: None, name: id.into(), description: String::new(), context_window: None, efforts: vec![], default_effort: None, fast: None, modes: vec![] };
        let mut models = HashMap::new();
        models.insert("codex".to_string(), vec![m("gpt-6.2-sol"), m("partage")]);
        models.insert("claude@claude-cli".to_string(), vec![m("claude-opus-5-5"), m("partage")]);
        // Un moteur inconnu du registre ne dit rien.
        models.insert("disparu".to_string(), vec![m("orphelin")]);
        let owners = catalog_owners(&models, &engines);
        assert_eq!(owners.get("gpt-6.2-sol").map(String::as_str), Some("chatgpt"));
        assert_eq!(owners.get("claude-opus-5-5").map(String::as_str), Some("claude"));
        // Proposé par deux fournisseurs : aucun.
        assert_eq!(owners.get("partage"), None);
        assert_eq!(owners.get("orphelin"), None);

        let with = |provider: Option<&str>, model: Option<&str>| UsageBucket { provider: provider.map(str::to_string), model: model.map(str::to_string), ..bucket(0) };
        let read = summary(
            vec![
                with(Some("claude"), Some("claude-opus-5-5")),
                with(None, Some("gpt-6.2-sol")),
                // Le préfixe « gpt- » ne rattache rien : absent des catalogues.
                with(None, Some("gpt-inconnu")),
                with(None, Some("partage")),
                with(None, None),
            ],
            vec![ProviderTasks { provider: Some("claude".into()), tasks: 2 }, ProviderTasks { provider: None, tasks: 1 }],
        );
        let read = attribute(&read, &owners);
        let providers: Vec<Option<&str>> = read.buckets.iter().map(|b| b.provider.as_deref()).collect();
        assert_eq!(providers, [Some("claude"), Some("chatgpt"), None, None, None]);

        // Onglet Claude : ses tranches et ses tâches seulement, rien de GPT.
        let claude = only_provider(&read, Some("claude"));
        assert_eq!(claude.buckets.len(), 1);
        assert_eq!(claude.buckets[0].model.as_deref(), Some("claude-opus-5-5"));
        assert_eq!(claude.providers, [ProviderTasks { provider: Some("claude".into()), tasks: 2 }]);
        assert_eq!(by_provider(&claude, UsageMetric::Cost).len(), 1);
        // Onglet ChatGPT : le modèle rattaché par le catalogue ; pas de tâche connue du harness.
        let chatgpt = only_provider(&read, Some("chatgpt"));
        assert_eq!(chatgpt.buckets.len(), 1);
        assert!(chatgpt.providers.is_empty());
        assert_eq!(by_provider(&chatgpt, UsageMetric::Cost)[0].tasks, None);
        // Tous les comptes : tout, fournisseur inconnu compris.
        assert_eq!(only_provider(&read, None).buckets.len(), 5);
        assert!(by_provider(&read, UsageMetric::Cost).iter().any(|r| r.provider.is_none()));

        // Période vide pour l'onglet : dite comme telle, pas des zéros.
        let opencode = only_provider(&read, Some("opencode"));
        assert!(is_empty(&opencode));
        assert_eq!(empty_text(Some("OpenCode")), "No activity for OpenCode in this period");
        assert_eq!(empty_text(None), "No activity in this period");
    }

    // « préférences : revalidées, défaut 30 jours et Coût »
    #[test]
    fn prefs() {
        assert_eq!(parse_usage_prefs(&Value::Null), UsagePrefs::default());
        assert_eq!(
            serde_json::to_value(UsagePrefs::default()).unwrap(),
            json!({"period": "30d", "metric": "cost", "breakdown": "model", "tab": "all", "heat": "turns", "local": false})
        );
        assert_eq!(
            parse_usage_prefs(&json!({"period": "7d", "metric": "tokens", "breakdown": "time", "tab": "claude|a:", "heat": "tokens", "local": true})),
            UsagePrefs {
                period: UsagePeriod::Week,
                metric: UsageMetric::Tokens,
                breakdown: UsageBreakdown::Time,
                tab: "claude|a:".into(),
                heat: HeatPref::Tokens,
                local: true
            }
        );
        assert_eq!(parse_usage_prefs(&json!({"metric": "limits", "local": "oui", "tab": ""})), UsagePrefs::default());
        assert_eq!(parse_usage_prefs(&json!({"period": "365d", "metric": "€", "breakdown": 3})), UsagePrefs::default());
        assert_eq!(parse_usage_prefs(&json!([1, 2])), UsagePrefs::default());
    }

    // « une tranche à cheval sur la fin de la plage n'est pas comptée ; une plage d'une tranche marche »
    #[test]
    fn range_edges() {
        let z = FixedZone(0);
        let range = Range { since_ms: utc(2026, 1, 1, 0, 0), until_ms: utc(2026, 1, 1, 0, 15) };
        let series = local_series(&[bucket(range.since_ms), bucket(range.until_ms), bucket(range.since_ms - 15 * M)], UsageResolution::Hour, range, &z);
        assert_eq!(series.len(), 1);
        assert_eq!(series[0].totals.reports, 1);
    }
}
