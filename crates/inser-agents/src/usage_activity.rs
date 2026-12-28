//! Activité de la page « Forfait et usage » (port de `usageActivity.ts`, pur). Le harness compte
//! les tours et tokens par jour et par heure locaux, un fournisseur à la fois
//! (`harness_activity`) ; les historiques locaux (`local_activity`, sur demande) arrivent par
//! quart d'heure UTC et sont rangés ici sur les jours et heures de la fenêtre. Le montant estimé est signalé, un
//! coût inconnu n'est jamais compté pour zéro.
//!
//! Les fonctions qui dépendent de l'heure locale prennent un [`Zone`] ([`LocalZone`] dans l'app).

use inser_core::i18n::{is_fr, tr};
use inser_core::tr_format;

use std::collections::{BTreeMap, BTreeSet};

use chrono::Datelike;

use crate::harness::{DayActivity, LocalProvider, ProviderActivity};
use crate::zone::{
    LocalZone, months_long, months_short, weekdays_long, Zone, date_of_day, days_from_epoch, number, group_digits, local_hour,
    to_local,
};

pub const DAY_MS: i64 = 86_400_000;
/// 53 colonnes d'une semaine : une année, lundi en haut.
pub const WEEKS: i64 = 53;

/// Ce que mesure le calendrier : les tours commencés, ou les tokens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HeatMetric {
    Turns,
    Tokens,
}

/// Le décalage de la fenêtre à UTC (minutes, positif à l'est), comme `harness_activity` l'attend.
pub fn utc_offset_minutes(now: i64, zone: &dyn Zone) -> i32 {
    zone.offset_minutes(now)
}

/// Le décalage de la machine maintenant.
pub fn local_utc_offset_minutes(now: i64) -> i32 {
    utc_offset_minutes(now, &LocalZone)
}

/// Début de l'année lue : 53 semaines avant `now`.
pub fn activity_since(now: i64) -> i64 {
    now - WEEKS * 7 * DAY_MS
}

/// Le jour local de `ms`, compté depuis le 1970-01-01 (même compte que le harness).
pub fn local_day(ms: i64, zone: &dyn Zone) -> i64 {
    days_from_epoch(to_local(zone, ms).date())
}

/// Lundi 0 … dimanche 6 ; le jour 0 (1970-01-01) était un jeudi.
pub fn weekday(day: i64) -> i64 {
    (day + 3).rem_euclid(7)
}

/// Le lundi de la plus ancienne des 53 semaines.
pub fn first_day(today: i64) -> i64 {
    today - weekday(today) - (WEEKS - 1) * 7
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Day {
    pub turns: u64,
    pub tokens: u64,
}

/// Les fournisseurs retenus : tous, ou celui d'un onglet.
pub fn select_providers<'a>(data: &'a [ProviderActivity], only: Option<&str>) -> Vec<&'a ProviderActivity> {
    data.iter().filter(|p| only.is_none_or(|o| p.provider == o)).collect()
}

/// Le journal du harness ne compte encore aucun tour pour les fournisseurs retenus, et les
/// historiques locaux ne sont pas inclus : la page le dit, sans quoi un mur de zéros passe pour
/// une panne. Journal pas encore lu (`None`) : rien à dire.
pub fn journal_empty_hint(journal: Option<&[ProviderActivity]>, only: Option<&str>, local: bool) -> bool {
    let Some(journal) = journal else { return false };
    !local && select_providers(journal, only).iter().all(|p| p.cost_usd.is_none() && p.days.iter().all(|d| d.turns == 0 && d.tokens == 0))
}

/// Les jours des fournisseurs retenus, additionnés, par jour.
pub fn merge_days(data: &[ProviderActivity], only: Option<&str>) -> BTreeMap<i64, Day> {
    let mut days: BTreeMap<i64, Day> = BTreeMap::new();
    for p in select_providers(data, only) {
        for d in &p.days {
            let entry = days.entry(d.day).or_default();
            entry.turns = entry.turns.saturating_add(d.turns);
            entry.tokens = entry.tokens.saturating_add(d.tokens);
        }
    }
    days
}

/// Les historiques locaux rangés comme le harness range son journal : jour et heure locaux de
/// chaque quart d’heure, montant connu et couverture des requêtes tarifées.
pub fn from_local(local: &[LocalProvider], zone: &dyn Zone) -> Vec<ProviderActivity> {
    local
        .iter()
        .map(|p| {
            let mut days: BTreeMap<i64, DayActivity> = BTreeMap::new();
            let mut hours = vec![0u64; 24];
            for s in &p.slots {
                let day = local_day(s.start_ms, zone);
                let entry = days.entry(day).or_insert(DayActivity { day, turns: 0, tokens: 0 });
                entry.turns = entry.turns.saturating_add(s.turns);
                entry.tokens = entry.tokens.saturating_add(s.tokens);
                hours[local_hour(zone, s.start_ms) as usize] += s.turns;
            }
            let tokens = p.slots.iter().map(|s| s.tokens).fold(0_u64, u64::saturating_add);
            let mut priced = 0_u64;
            let mut cost_usd = None;
            let mut cost_estimated = false;
            for b in &p.buckets {
                if let Some(usd) = b.cost_usd {
                    priced = priced.saturating_add(b.tokens());
                    cost_usd = Some(cost_usd.unwrap_or(0.0) + usd);
                    cost_estimated |= b.cost_estimated(&p.provider);
                }
            }
            ProviderActivity {
                provider: p.provider.clone(),
                tasks: p.tasks,
                days: days.into_values().collect(),
                hours,
                cost_usd,
                cost_complete: priced == tokens,
                cost_estimated,
            }
        })
        .collect()
}

fn complete(p: &ProviderActivity) -> bool {
    // Un rapport budgétaire peut précéder la première notification de tokens.
    match p.cost_usd {
        Some(_) => p.cost_complete,
        None => !p.days.iter().any(|d| d.tokens > 0),
    }
}

/// Addition des montants connus seulement, sans confondre un prix de zéro et un prix absent.
pub fn merge_providers(journal: &[ProviderActivity], local: &[ProviderActivity]) -> Vec<ProviderActivity> {
    let mut out = journal.to_vec();
    for incoming in local {
        if incoming.days.is_empty() {
            continue;
        }
        let Some(p) = out.iter_mut().find(|x| x.provider == incoming.provider) else {
            out.push(incoming.clone());
            continue;
        };
        let complete = complete(p) && complete(incoming);
        let mut days: BTreeMap<i64, DayActivity> = p.days.iter().map(|d| (d.day, d.clone())).collect();
        for d in &incoming.days {
            let entry = days.entry(d.day).or_insert(DayActivity { day: d.day, turns: 0, tokens: 0 });
            entry.turns = entry.turns.saturating_add(d.turns);
            entry.tokens = entry.tokens.saturating_add(d.tokens);
        }
        p.days = days.into_values().collect();
        p.tasks = p.tasks.saturating_add(incoming.tasks);
        p.hours = (0..24).map(|h| p.hours.get(h).copied().unwrap_or(0) + incoming.hours.get(h).copied().unwrap_or(0)).collect();
        p.cost_usd = match (p.cost_usd, incoming.cost_usd) {
            (Some(a), Some(b)) => Some(a + b),
            (a, b) => a.or(b),
        };
        p.cost_complete = complete;
        p.cost_estimated |= incoming.cost_estimated;
    }
    out
}

/// Quatre crans coupés aux quartiles des jours actifs ; 0 reste aux jours sans travail.
pub fn levels(values: &[u64]) -> impl Fn(u64) -> u8 + use<> {
    let mut sorted: Vec<u64> = values.iter().copied().filter(|v| *v > 0).collect();
    sorted.sort_unstable();
    let at = |share: f64| {
        if sorted.is_empty() { 0 } else { sorted[(sorted.len() - 1).min((sorted.len() as f64 * share).floor() as usize)] }
    };
    let cuts = [at(0.25), at(0.5), at(0.75)];
    move |value| if value == 0 { 0 } else { 1 + cuts.iter().filter(|cut| value >= **cut).count() as u8 }
}

/// Jours d'affilée avec du travail : la série encore vivante aujourd'hui ou hier, et la plus longue.
pub fn streaks(active: impl IntoIterator<Item = i64>, today: i64) -> (u32, u32) {
    let days: BTreeSet<i64> = active.into_iter().collect();
    let mut longest = 0;
    for &day in &days {
        if days.contains(&(day - 1)) {
            continue;
        }
        let mut length = 1;
        while days.contains(&(day + length)) {
            length += 1;
        }
        longest = longest.max(length as u32);
    }
    let mut cursor = if days.contains(&today) { today } else { today - 1 };
    let mut current = 0;
    while days.contains(&cursor) {
        current += 1;
        cursor -= 1;
    }
    (current, longest)
}

/// Le coût équivalent API des fournisseurs retenus : `usd` `None` quand aucun montant n'est
/// journalisé ; `complete` faux dès qu'une part n'a pas de coût connu.
pub fn activity_cost(data: &[ProviderActivity], only: Option<&str>) -> (Option<f64>, bool) {
    let selected = select_providers(data, only);
    let amounts: Vec<f64> = selected.iter().filter_map(|p| p.cost_usd).collect();
    let usd = (!amounts.is_empty()).then(|| amounts.iter().sum());
    let complete = selected.iter().all(|p| complete(p));
    (usd, complete)
}

/// Couverture par origine pour la sélection courante. Sur les anciens journaux Kernel,
/// un montant partiel ne donne pas le nombre de tokens tarifés.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SourceUsage {
    pub name: &'static str,
    pub tokens: u64,
    pub cost: Option<f64>,
    pub estimated: bool,
    pub priced: Option<u64>,
    pub reference: bool,
}

pub fn sources(journal: &[ProviderActivity], bash: &[LocalProvider], local: &[LocalProvider], only: Option<&str>) -> Vec<SourceUsage> {
    let mut out = Vec::new();
    let mut kernel = SourceUsage { name: "Kernel", priced: Some(0), ..SourceUsage::default() };
    for p in select_providers(journal, only) {
        let n = p.days.iter().map(|d| d.tokens).fold(0_u64, u64::saturating_add);
        kernel.tokens = kernel.tokens.saturating_add(n);
        if let Some(cost) = p.cost_usd {
            kernel.estimated |= p.cost_estimated;
            kernel.reference |= p.provider == "chatgpt" && p.cost_estimated;
            kernel.cost = Some(kernel.cost.unwrap_or_default() + cost);
            kernel.priced = kernel.priced.filter(|_| complete(p)).map(|k| k.saturating_add(n));
        }
    }
    if kernel.tokens > 0 || kernel.cost.is_some() {
        out.push(kernel);
    }
    for (is_bash, providers) in [(true, bash), (false, local)] {
        for p in providers.iter().filter(|p| only.is_none_or(|o| o == p.provider)) {
            let name = match (is_bash, p.provider.as_str()) {
                (true, _) => "Bash",
                (false, "chatgpt") => tr("Local Codex", "Codex local"),
                (false, "claude") => tr("Local Claude Code", "Claude Code local"),
                _ => tr("Local", "Local"),
            };
            let n = p.slots.iter().map(|s| s.tokens).fold(0_u64, u64::saturating_add);
            if n == 0 {
                continue;
            }
            let source = if let Some(row) = out.iter_mut().find(|row| row.name == name) {
                row
            } else {
                out.push(SourceUsage { name, priced: Some(0), ..SourceUsage::default() });
                out.last_mut().expect("source ajoutée")
            };
            source.tokens = source.tokens.saturating_add(n);
            for b in &p.buckets {
                if let Some(cost) = b.cost_usd {
                    source.estimated |= b.cost_estimated(&p.provider);
                    source.reference |= b.reference;
                    source.cost = Some(source.cost.unwrap_or_default() + cost);
                    source.priced = source.priced.map(|k| k.saturating_add(b.tokens()));
                }
            }
        }
    }
    out
}

// ---------- libellés ----------

/// Groupement des milliers selon la langue affichée.
pub fn count(n: u64) -> String {
    group_digits(&n.to_string())
}

/// « 0 tour », « 1 tour », « 12 tours ».
pub fn plural(n: u64, word: &str) -> String {
    format!("{} {word}{}", count(n), if n > 1 || (n == 0 && !is_fr()) { "s" } else { "" })
}

/// « 999 », « 1,2 k », « 3,4 M », « 2 Md ».
pub fn compact(n: f64) -> String {
    let (scaled, unit) = if n >= 1e9 {
        (n / 1e9, tr("B", " Md"))
    } else if n >= 1e6 {
        (n / 1e6, tr("M", " M"))
    } else if n >= 1e3 {
        (n / 1e3, tr("K", " k"))
    } else {
        return format!("{}", n.round() as i64);
    };
    format!("{}{unit}", number((scaled * 10.0).round() / 10.0, 0, 1))
}

/// « 1 234,50 $ ».
pub fn usd(value: f64) -> String {
    tr_format!("${}", "{} $", number(value, 2, 2))
}

/// « 3 novembre », ou « mardi 3 novembre 2026 » (jour compté depuis 1970, en UTC).
pub fn day_label(day: i64, full: bool) -> String {
    let d = date_of_day(day);
    let short = tr_format!("{1} {0}", "{} {}", d.day(), months_long()[d.month0() as usize]);
    if full { tr_format!("{}, {short}, {}", "{} {short} {}", weekdays_long()[d.weekday().num_days_from_monday() as usize], d.year()) } else { short }
}

/// « 3 nov. ».
pub fn day_short(day: i64) -> String {
    let d = date_of_day(day);
    tr_format!("{1} {0}", "{} {}", d.day(), months_short()[d.month0() as usize])
}

/// Le mois court d'un jour (« nov. »), pour l'en-tête du calendrier.
pub fn month_short(day: i64) -> &'static str {
    months_short()[date_of_day(day).month0() as usize]
}

/// La semaine qui commence `day` ouvre un mois (ses sept premiers jours).
pub fn opens_month(day: i64) -> bool {
    date_of_day(day).day() <= 7
}

pub fn metric_value(metric: HeatMetric, d: Option<&Day>) -> u64 {
    d.map_or(0, |d| if metric == HeatMetric::Turns { d.turns } else { d.tokens })
}

/// « 3 tours », « 1,2 k tokens ».
pub fn metric_text(metric: HeatMetric, value: u64) -> String {
    match metric {
        HeatMetric::Turns => plural(value, tr("turn", "tour")),
        HeatMetric::Tokens if value <= 1 => plural(value, "token"),
        HeatMetric::Tokens => format!("{} tokens", compact(value as f64)),
    }
}

/// « Aucun tour sur cette période. », « 1 234 tours sur 87 jours ».
pub fn heat_summary(metric: HeatMetric, total: u64, active_days: u64) -> String {
    if active_days == 0 {
        return match metric {
            HeatMetric::Turns => tr("No turns in this period.", "Aucun tour sur cette période.").into(),
            HeatMetric::Tokens => tr("No tokens recorded in this period.", "Aucun token mesuré sur cette période.").into(),
        };
    }
    tr_format!("{} over {}", "{} sur {}", metric_text(metric, total), plural(active_days, tr("day", "jour")))
}

// ---------- calendrier et graphiques ----------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeatCell {
    pub day: i64,
    pub value: u64,
    pub level: u8,
    pub future: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeatWeek {
    pub monday: i64,
    pub month: Option<&'static str>,
    pub cells: Vec<HeatCell>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heatmap {
    pub weeks: Vec<HeatWeek>,
    pub total: u64,
    pub active_days: u64,
    pub summary: String,
}

/// Le calendrier de 53 semaines finissant la semaine de `today` (jours à venir vides).
pub fn heatmap(days: &BTreeMap<i64, Day>, today: i64, metric: HeatMetric) -> Heatmap {
    let start = first_day(today);
    let values: Vec<u64> = (start..=today).map(|d| metric_value(metric, days.get(&d))).filter(|v| *v > 0).collect();
    let level = levels(&values);
    let weeks = (0..WEEKS)
        .map(|w| {
            let monday = start + w * 7;
            let cells = (0..7)
                .map(|i| {
                    let day = monday + i;
                    let value = if day <= today { metric_value(metric, days.get(&day)) } else { 0 };
                    HeatCell { day, value, level: if day <= today { level(value) } else { 0 }, future: day > today }
                })
                .collect();
            // Pas de mois sur les deux dernières colonnes : le libellé déborderait.
            HeatWeek { monday, month: (opens_month(monday) && w < WEEKS - 2).then(|| month_short(monday)), cells }
        })
        .collect();
    let total = values.iter().sum();
    let active = values.len() as u64;
    Heatmap { weeks, total, active_days: active, summary: heat_summary(metric, total, active) }
}

/// Une colonne d'un graphique empilé : son libellé et la valeur de chaque fournisseur retenu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Column {
    pub key: i64,
    pub label: String,
    pub values: Vec<u64>,
}

/// Les tokens des 30 derniers jours locaux, par fournisseur.
pub fn tokens_by_day(selected: &[&ProviderActivity], today: i64) -> Vec<Column> {
    (today - 29..=today)
        .map(|day| Column {
            key: day,
            label: day_label(day, false),
            values: selected.iter().map(|p| p.days.iter().find(|d| d.day == day).map_or(0, |d| d.tokens)).collect(),
        })
        .collect()
}

/// Les tours commencés à chaque heure locale, par fournisseur.
pub fn turns_by_hour(selected: &[&ProviderActivity]) -> Vec<Column> {
    (0..24)
        .map(|hour| Column {
            key: hour,
            label: tr_format!("{hour:02}:00 – {:02}:00", "{hour} h – {} h", hour + 1),
            values: selected.iter().map(|p| p.hours.get(hour as usize).copied().unwrap_or(0)).collect(),
        })
        .collect()
}

/// « 13 % des tours », « Moins de 1 % des tours » ; `None` sans valeur.
pub fn share(value: u64, total: u64, of: &str) -> Option<String> {
    if value == 0 || total == 0 {
        return None;
    }
    let percent = value as f64 / total as f64 * 100.0;
    Some(if percent < 1.0 { tr_format!("Less than 1% {of}", "Moins de 1 % {of}") } else { tr_format!("{}% {of}", "{} % {of}", percent.round() as i64) })
}

/// La couleur d'un fournisseur dans les graphiques : le nom d'un token du thème (jamais une
/// couleur écrite ici), celui des pastilles de moteur ; un autre fournisseur prend `fg_muted`.
pub fn provider_tone(provider: &str) -> &'static str {
    match provider {
        "claude" => "agent_claude",
        "chatgpt" => "agent_codex",
        "opencode" => "agent_opencode",
        _ => "fg_muted",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::LocalSlot;
    use crate::zone::FixedZone;
    use crate::zone::tests::paris;

    fn provider(name: &str, days: &[(i64, u64, u64)], cost: Option<f64>, complete: bool) -> ProviderActivity {
        ProviderActivity {
            provider: name.into(),
            tasks: days.len() as u64,
            days: days.iter().map(|&(day, turns, tokens)| DayActivity { day, turns, tokens }).collect(),
            hours: vec![0; 24],
            cost_usd: cost,
            cost_complete: complete,
            cost_estimated: false,
        }
    }

    // « journal sans tour pour le compte affiché, historiques locaux éteints : la page l'explique »
    #[test]
    fn indication_du_journal_vide() {
        let vide = [provider("claude", &[], None, true), provider("chatgpt", &[(20_000, 3, 10)], None, true)];
        assert!(journal_empty_hint(Some(&vide), Some("claude"), false));
        assert!(!journal_empty_hint(Some(&vide), Some("claude"), true));
        // Un tour dans le journal (onglet du compte ou tous les comptes) : rien à dire.
        assert!(!journal_empty_hint(Some(&vide), Some("chatgpt"), false));
        assert!(!journal_empty_hint(Some(&vide), None, false));
        // Aucun fournisseur, ou des jours sans tour : vide aussi.
        assert!(journal_empty_hint(Some(&[]), None, false));
        assert!(journal_empty_hint(Some(&[provider("claude", &[(20_000, 0, 0)], None, true)]), None, false));
        // Pas encore lu : rien.
        assert!(!journal_empty_hint(None, None, false));
    }

    fn utc(y: i32, m: u32, d: u32, h: u32, min: u32) -> i64 {
        chrono::NaiveDate::from_ymd_opt(y, m, d).unwrap().and_hms_opt(h, min, 0).unwrap().and_utc().timestamp_millis()
    }

    fn day_of(y: i32, m: u32, d: u32) -> i64 {
        utc(y, m, d, 0, 0) / DAY_MS
    }

    // « les jours se fusionnent entre les fournisseurs retenus »
    #[test]
    fn days_merge() {
        let data = [provider("claude", &[(10, 2, 100)], None, true), provider("chatgpt", &[(10, 1, 50), (11, 1, 1)], None, true)];
        assert_eq!(merge_days(&data, None)[&10], Day { turns: 3, tokens: 150 });
        assert_eq!(merge_days(&data, Some("claude")).len(), 1);
    }

    // « journal et historiques locaux s'additionnent par fournisseur, sans prix pour le local »
    #[test]
    fn journal_and_local_add_up() {
        let journal = vec![provider("chatgpt", &[(10, 2, 100)], Some(1.5), true)];
        let mut codex = provider("chatgpt", &[(10, 1, 50), (11, 1, 1)], None, false);
        codex.hours[15] = 2;
        let claude = provider("claude", &[(11, 3, 10)], None, false);
        let merged = merge_providers(&journal, &[codex, claude]);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].tasks, 3);
        assert_eq!(merged[0].hours[15], 2);
        assert_eq!(merge_days(&merged, None)[&10], Day { turns: 3, tokens: 150 });
        assert_eq!(merge_days(&merged, None)[&11], Day { turns: 4, tokens: 11 });
        assert_eq!(activity_cost(&merged, None), (Some(1.5), false));
        assert_eq!(journal[0].days.len(), 1);
        assert!(journal[0].cost_complete);
    }

    #[test]
    fn bash_opencode_observed_zero_merges_with_kernel_without_a_price_estimate() {
        use inser_core::local_activity::{Bucket, Counts};
        let kernel = [provider("opencode", &[(0, 13, 103_540)], Some(0.0), true)];
        let mut bash = [LocalProvider {
            provider: "opencode".into(), tasks: 1,
            slots: vec![LocalSlot { start_ms: 0, turns: 10, tokens: 42_449 }],
            buckets: vec![Bucket { counts: Counts { input: 42_449, ..Counts::default() }, cost_usd: Some(0.0), reports: 17, ..Bucket::default() }],
        }];
        let merged = merge_providers(&kernel, &from_local(&bash, &FixedZone(0)));
        assert_eq!(merge_days(&merged, None)[&0].tokens, 145_989);
        assert_eq!(activity_cost(&merged, None), (Some(0.0), true));
        assert!(!merged[0].cost_estimated);
        let row = &sources(&kernel, &bash, &[], None)[1];
        assert_eq!((row.name, row.cost, row.priced), ("Bash", Some(0.0), Some(42_449)));
        assert!(!row.estimated && !row.reference);
        bash[0].buckets[0].cost_usd = None;
        assert_eq!(activity_cost(&merge_providers(&kernel, &from_local(&bash, &FixedZone(0))), None), (Some(0.0), false));
    }

    #[test]
    fn coverage_respects_provider_scope_and_legacy_kernel_amounts() {
        use inser_core::local_activity::{Bucket, Counts};
        let priced = Bucket::codex_reference(0, "gpt-6.3-astra", Counts { input: 100, ..Counts::default() });
        let unknown = Bucket { unclassified: 50, reports: 1, ..Bucket::default() };
        let cli = [
            LocalProvider {
                provider: "chatgpt".into(), tasks: 1,
                slots: vec![LocalSlot { start_ms: 0, turns: 1, tokens: 150 }],
                buckets: vec![priced.clone(), unknown.clone()],
            },
            LocalProvider {
                provider: "claude".into(), tasks: 1,
                slots: vec![LocalSlot { start_ms: 0, turns: 1, tokens: 50 }],
                buckets: vec![unknown],
            },
        ];
        let bash = [LocalProvider {
            provider: "chatgpt".into(), tasks: 1,
            slots: vec![LocalSlot { start_ms: 0, turns: 1, tokens: 100 }],
            buckets: vec![priced.clone()],
        }];
        let kernel = [provider("chatgpt", &[(0, 1, 200)], Some(1.0), false)];
        let rows = sources(&kernel, &bash, &cli, Some("chatgpt"));
        assert_eq!(rows.iter().map(|r| r.name).collect::<Vec<_>>(), ["Kernel", "Bash", "Local Codex"]);
        assert_eq!(rows.iter().map(|r| r.priced).collect::<Vec<_>>(), [None, Some(100), Some(100)]);
        assert!(rows[2].reference && rows[2].estimated);
        assert_eq!(sources(&kernel, &bash, &cli, Some("claude"))[0].priced, Some(0));
        let local = from_local(&cli, &FixedZone(0));
        let journal = merge_providers(&kernel, &from_local(&bash, &FixedZone(0)));
        let all = merge_providers(&journal, &local);
        assert_eq!(activity_cost(&all, Some("claude")), (None, false));
        let (usd, complete) = activity_cost(&all, None);
        assert!(!complete);
        assert!((usd.unwrap() - 1.0016).abs() < 1e-12);
        assert_eq!(merge_days(&all, None)[&0], Day { turns: 4, tokens: 500 });
        assert!(all[0].cost_estimated);
        let empty = [provider("chatgpt", &[], None, true)];
        let only_priced = merge_providers(&empty, &from_local(&bash, &FixedZone(0)));
        assert_eq!(activity_cost(&only_priced, None), (priced.cost_usd, true));
    }

    #[test]
    fn a_partial_kernel_report_before_the_first_token_event_stays_partial() {
        let mut p = provider("chatgpt", &[], Some(1.0), false);
        p.cost_estimated = true;
        let kernel = [p];
        assert!(!journal_empty_hint(Some(&kernel), None, false));
        assert_eq!(activity_cost(&kernel, None), (Some(1.0), false));
        let rows = sources(&kernel, &[], &[], None);
        assert!(rows[0].reference && rows[0].estimated);
        assert_eq!(rows[0].priced, None);
        let local = [provider("chatgpt", &[(1, 1, 80)], Some(0.5), true)];
        assert_eq!(activity_cost(&merge_providers(&kernel, &local), None), (Some(1.5), false));
        let mut other = kernel[0].clone();
        other.provider = "claude".into();
        assert!(!sources(&[other], &[], &[], None)[0].reference);
    }

    #[test]
    fn an_absent_legacy_cost_never_turns_into_a_priced_zero() {
        let missing = [provider("chatgpt", &[(1, 0, 100)], None, true)];
        assert_eq!(activity_cost(&missing, None), (None, false));
        assert!(!journal_empty_hint(Some(&missing), None, false));
        let free = [provider("chatgpt", &[(1, 0, 100)], Some(0.0), true)];
        assert_eq!(activity_cost(&free, None), (Some(0.0), true));
        assert_eq!(activity_cost(&merge_providers(&missing, &free), None), (Some(0.0), false));
    }

    // « les semaines commencent le lundi »
    #[test]
    fn weeks_start_monday() {
        assert_eq!(weekday(0), 3);
        let today = day_of(2026, 11, 17);
        assert_eq!(weekday(today), 1);
        assert_eq!(weekday(first_day(today)), 0);
        assert!(today - first_day(today) < WEEKS * 7);
        assert!(today - first_day(today) >= (WEEKS - 1) * 7);
    }

    // « jour local : celui de la fenêtre, changements d'heure compris »
    #[test]
    fn local_day_with_dst() {
        assert_eq!(local_day(utc(2026, 3, 31, 23, 30), &paris), day_of(2026, 4, 1));
        assert_eq!(utc_offset_minutes(utc(2026, 7, 1, 0, 0), &paris), 120);
        assert_eq!(utc_offset_minutes(utc(2026, 1, 1, 0, 0), &paris), 60);
        // Los Angeles le 31 mars : heure d'été (-7).
        assert_eq!(local_day(utc(2026, 3, 31, 3, 0), &FixedZone(-420)), day_of(2026, 3, 30));
        assert_eq!(utc_offset_minutes(utc(2026, 1, 1, 0, 0), &FixedZone(330)), 330);
    }

    // « historiques locaux : quarts d'heure UTC rangés sur les jours et heures locaux, sans coût »
    #[test]
    fn local_history_slots() {
        let kolkata = FixedZone(330);
        let codex = &from_local(
            &[LocalProvider {
                provider: "chatgpt".into(),
                tasks: 2,
                buckets: vec![],
                slots: vec![
                    LocalSlot { start_ms: utc(2026, 11, 3, 18, 15), turns: 2, tokens: 40 },
                    LocalSlot { start_ms: utc(2026, 11, 3, 18, 30), turns: 1, tokens: 60 },
                ],
            }],
            &kolkata,
        )[0];
        assert_eq!(
            codex.days,
            vec![
                DayActivity { day: day_of(2026, 11, 3), turns: 2, tokens: 40 },
                DayActivity { day: day_of(2026, 11, 4), turns: 1, tokens: 60 }
            ]
        );
        assert_eq!(codex.hours[23], 2);
        assert_eq!(codex.hours[0], 1);
        assert_eq!((codex.tasks, codex.cost_usd, codex.cost_complete), (2, None, false));
    }

    // « niveaux aux quartiles et séries de jours »
    #[test]
    fn quartiles_and_streaks() {
        let level = levels(&[1, 2, 3, 4, 0]);
        assert_eq!(level(0), 0);
        assert_eq!(level(4), 4);
        assert!(level(1) >= 1);
        assert_eq!(levels(&[])(5), 4);
        assert_eq!(streaks([1, 2, 3, 7, 8], 9), (2, 3));
        assert_eq!(streaks([1, 2, 3, 7, 8], 8), (2, 3));
        assert_eq!(streaks([1], 5), (0, 1));
        assert_eq!(streaks([], 5), (0, 0));
    }

    // « un coût n'est jamais montré comme gratuit »
    #[test]
    fn cost_never_free() {
        let priced = provider("claude", &[(1, 1, 1)], Some(1.5), true);
        let unpriced = provider("chatgpt", &[(1, 1, 1)], None, false);
        assert_eq!(activity_cost(std::slice::from_ref(&priced), None), (Some(1.5), true));
        assert_eq!(activity_cost(&[priced.clone(), unpriced.clone()], None), (Some(1.5), false));
        assert_eq!(activity_cost(std::slice::from_ref(&unpriced), None), (None, false));
        assert_eq!(activity_cost(&[provider("x", &[], None, false)], None), (None, true));
        assert_eq!(activity_cost(&[priced, unpriced], Some("claude")), (Some(1.5), true));
    }

    #[test]
    fn english_labels() {
        assert_eq!(count(u64::MAX), "18,446,744,073,709,551,615");
        assert_eq!(compact(1_240.0), "1.2K");
        assert_eq!(compact(3_400_000.0), "3.4M");
        assert_eq!(plural(0, "turn"), "0 turns");
        assert_eq!(plural(1, "turn"), "1 turn");
        assert_eq!(day_label(day_of(2026, 11, 3), true), "Tuesday, November 3, 2026");
        assert_eq!(day_short(0), "Jan 1");
        assert_eq!(heat_summary(HeatMetric::Turns, 0, 0), "No turns in this period.");
        assert_eq!(heat_summary(HeatMetric::Turns, 1, 1), "1 turn over 1 day");
        assert_eq!(heat_summary(HeatMetric::Tokens, 1, 1), "1 token over 1 day");
        assert_eq!(share(126, 1000, "of turns").as_deref(), Some("13% of turns"));
        assert_eq!(usd(1234.5), "$1,234.50");
    }

    // « libellés en français »
    #[test]
    fn french_labels() {
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            assert_eq!(compact(999.0), "999");
            assert_eq!(compact(1_240.0), "1,2 k");
            assert_eq!(compact(3_400_000.0), "3,4 M");
            assert_eq!(compact(2_000.0), "2 k");
            assert_eq!(plural(0, "tour"), "0 tour");
            assert_eq!(plural(1234, "tour"), "1\u{202f}234 tours");
            assert_eq!(day_label(day_of(2026, 11, 3), true), "mardi 3 novembre 2026");
            assert_eq!(day_label(day_of(2026, 11, 3), false), "3 novembre");
            assert_eq!(day_short(0), "1 janv.");
            assert_eq!(heat_summary(HeatMetric::Turns, 0, 0), "Aucun tour sur cette période.");
            assert_eq!(heat_summary(HeatMetric::Turns, 1, 1), "1 tour sur 1 jour");
            assert_eq!(heat_summary(HeatMetric::Tokens, 1240, 2), "1,2 k tokens sur 2 jours");
            assert_eq!(share(4, 1000, "des 30 jours").as_deref(), Some("Moins de 1 % des 30 jours"));
            assert_eq!(share(126, 1000, "des tours").as_deref(), Some("13 % des tours"));
            assert_eq!(share(0, 1000, "des tours"), None);
            assert_eq!(usd(1234.5), "1\u{202f}234,50 $");
        });
    }

    // « calendrier : 53 semaines de sept jours, lundi en haut, jours à venir vides »
    #[test]
    fn calendar() {
        let today = day_of(2026, 11, 17);
        let mut days = BTreeMap::new();
        days.insert(today, Day { turns: 4, tokens: 400 });
        days.insert(today - 1, Day { turns: 1, tokens: 10 });
        days.insert(today + 1, Day { turns: 9, tokens: 9 });
        let map = heatmap(&days, today, HeatMetric::Turns);
        assert_eq!(map.weeks.len() as i64, WEEKS);
        assert!(map.weeks.iter().all(|w| w.cells.len() == 7 && weekday(w.monday) == 0));
        let last = &map.weeks[(WEEKS - 1) as usize].cells;
        assert_eq!(last[1], HeatCell { day: today, value: 4, level: 4, future: false });
        assert_eq!((last[2].value, last[2].level, last[2].future), (0, 0, true));
        assert_eq!((map.total, map.active_days, map.summary.as_str()), (5, 2, "5 turns over 2 days"));
        assert!(map.weeks.iter().any(|w| w.month == Some("Nov")));
        assert_eq!(map.weeks[(WEEKS - 1) as usize].month, None);
    }

    // « graphiques : 30 jours de tokens et 24 heures de tours, une valeur par fournisseur »
    #[test]
    fn charts() {
        let mut a = provider("claude", &[(100, 1, 50), (60, 1, 9)], None, true);
        a.hours[9] = 3;
        let b = provider("chatgpt", &[(71, 2, 20)], None, true);
        let days = tokens_by_day(&[&a, &b], 100);
        assert_eq!(days.len(), 30);
        assert_eq!(days[0].key, 71);
        assert_eq!(days[0].values, [0, 20]);
        assert_eq!(days[29].values, [50, 0]);
        let hours = turns_by_hour(&[&a, &b]);
        assert_eq!(hours.len(), 24);
        assert_eq!(hours[9], Column { key: 9, label: "09:00 – 10:00".into(), values: vec![3, 0] });
    }

    // « couleurs : des variables du thème, aucune couleur écrite »
    #[test]
    fn tones_are_tokens() {
        for p in ["claude", "chatgpt", "opencode", "openrouter", "autre"] {
            let t = provider_tone(p);
            assert!(t.chars().all(|c| c.is_ascii_lowercase() || c == '_'), "{t}");
        }
    }
}
