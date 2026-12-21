//! Les créneaux civils d'une règle dans son fuseau. Un créneau est identifié par sa date et son
//! heure murales (`AAAAMMJJTHHMM`), jamais par l'instant ni par la version de la règle.
use super::zone::{Resolution, Zone};
use super::{Calendar, Spec, Weekday};
use chrono::{Datelike, NaiveDate, NaiveDateTime, NaiveTime};

/// Au plus un an de créneaux parcourus : au-delà, l'arrêt de l'hôte est résumé.
pub(crate) const HORIZON_DAYS: i64 = 400;

/// Comment un créneau se place dans le fuseau.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum SlotKind {
    Normal,
    /// Heure absente (printemps) : omise et consignée.
    Omitted,
    /// Heure double (automne) : la première part, la seconde jamais.
    FirstOfTwo { second_ms: i64 },
}

/// Une occurrence prévue, telle que la simulation la montre.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Planned {
    /// `AAAAMMJJTHHMM`, sans la règle.
    pub key: String,
    /// « 2026-03-29 02:30 », heure murale du fuseau.
    pub civil: String,
    /// L'instant ; pour une heure omise, sa place nominale.
    pub at_ms: i64,
    pub kind: SlotKind,
}

pub(crate) fn weekday_of(date: NaiveDate) -> Weekday {
    match date.weekday() {
        chrono::Weekday::Mon => Weekday::Mon,
        chrono::Weekday::Tue => Weekday::Tue,
        chrono::Weekday::Wed => Weekday::Wed,
        chrono::Weekday::Thu => Weekday::Thu,
        chrono::Weekday::Fri => Weekday::Fri,
        chrono::Weekday::Sat => Weekday::Sat,
        chrono::Weekday::Sun => Weekday::Sun,
    }
}

/// `HH:MM` strict sur 24 heures.
pub(crate) fn parse_time(text: &str) -> Option<NaiveTime> {
    let (h, m) = text.split_once(':')?;
    if h.len() != 2 || m.len() != 2 || !h.bytes().chain(m.bytes()).all(|b| b.is_ascii_digit()) {
        return None;
    }
    NaiveTime::from_hms_opt(h.parse().ok()?, m.parse().ok()?, 0)
}

fn times(calendar: &Calendar) -> Vec<NaiveTime> {
    let mut out: Vec<NaiveTime> = calendar.times.iter().filter_map(|t| parse_time(t)).collect();
    out.sort_unstable();
    out.dedup();
    out
}

pub(crate) fn civil_key(civil: NaiveDateTime) -> String {
    civil.format("%Y%m%dT%H%M").to_string()
}

pub(crate) fn civil_text(civil: NaiveDateTime) -> String {
    civil.format("%Y-%m-%d %H:%M").to_string()
}

fn plan(zone: &Zone, civil: NaiveDateTime) -> Planned {
    let (at_ms, kind) = match zone.resolve(civil) {
        Resolution::Single(t) => (t, SlotKind::Normal),
        Resolution::Gap { nominal_ms } => (nominal_ms, SlotKind::Omitted),
        Resolution::Fold { first_ms, second_ms } => (first_ms, SlotKind::FirstOfTwo { second_ms }),
    };
    Planned { key: civil_key(civil), civil: civil_text(civil), at_ms, kind }
}

fn day_slots(calendar: &Calendar, zone: &Zone, date: NaiveDate, times: &[NaiveTime]) -> Vec<Planned> {
    if !calendar.days.is_empty() && !calendar.days.contains(&weekday_of(date)) {
        return Vec::new();
    }
    times.iter().map(|t| plan(zone, date.and_time(*t))).collect()
}

/// Les créneaux dont l'instant est dans `(after_ms, until_ms]`, dans l'ordre.
pub(crate) fn slots_in(calendar: &Calendar, zone: &Zone, after_ms: i64, until_ms: i64) -> Vec<Planned> {
    let times = times(calendar);
    if until_ms <= after_ms || times.is_empty() {
        return Vec::new();
    }
    let first = zone.civil_of(after_ms).date() - chrono::Duration::days(1);
    let last = zone.civil_of(until_ms).date() + chrono::Duration::days(1);
    let mut out = Vec::new();
    let mut date = first;
    while date <= last {
        out.extend(day_slots(calendar, zone, date, &times).into_iter().filter(|p| p.at_ms > after_ms && p.at_ms <= until_ms));
        date += chrono::Duration::days(1);
    }
    out.sort_by(|a, b| a.at_ms.cmp(&b.at_ms).then_with(|| a.key.cmp(&b.key)));
    out
}

/// Les `count` prochains créneaux strictement après `after_ms`, heures omises comprises.
pub(crate) fn next_slots(calendar: &Calendar, zone: &Zone, after_ms: i64, count: usize) -> Vec<Planned> {
    let times = times(calendar);
    let mut out = Vec::new();
    if times.is_empty() || count == 0 {
        return out;
    }
    let start = zone.civil_of(after_ms).date() - chrono::Duration::days(1);
    for offset in 0..=HORIZON_DAYS {
        let date = start + chrono::Duration::days(offset);
        let mut day: Vec<Planned> = day_slots(calendar, zone, date, &times).into_iter().filter(|p| p.at_ms > after_ms).collect();
        day.sort_by_key(|p| p.at_ms);
        for p in day {
            out.push(p);
            if out.len() == count {
                return out;
            }
        }
    }
    out
}

/// Simulation hors ligne : les `count` prochaines occurrences et leur traitement saisonnier.
/// N'écrit rien et ne demande aucun hôte.
pub fn simulate(spec: &Spec, after_ms: i64, count: usize) -> Result<Vec<Planned>, String> {
    super::validate(spec)?;
    let zone = Zone::parse(&spec.zone)?;
    Ok(next_slots(&spec.calendar, &zone, after_ms, count))
}
