//! Fuseaux IANA d'une règle : une table fermée, sans base du système ni dépendance. Un nom absent
//! de la table est refusé avec sa raison, jamais remplacé par l'heure de la machine.
//!
//! Règles appliquées : Union européenne (dernier dimanche de mars et d'octobre à 01:00 UTC, depuis
//! 1996) et États-Unis (deuxième dimanche de mars et premier dimanche de novembre à 02:00 locales,
//! depuis 2007). Les autres fuseaux de la table n'ont pas d'heure d'été.
use crate::i18n::tr;
use crate::tr_format;
use chrono::{Datelike, NaiveDate, NaiveDateTime};

const MINUTE_MS: i64 = 60_000;
const DAY_MS: i64 = 86_400_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Rule {
    /// Décalage fixe, en minutes.
    Fixed(i32),
    /// Heure d'été européenne : décalage standard en minutes.
    Eu(i32),
    /// Heure d'été américaine : décalage standard en minutes.
    Us(i32),
}

const ZONES: &[(&str, Rule)] = &[
    ("UTC", Rule::Fixed(0)),
    ("Etc/UTC", Rule::Fixed(0)),
    ("Europe/Paris", Rule::Eu(60)),
    ("Europe/Brussels", Rule::Eu(60)),
    ("Europe/Luxembourg", Rule::Eu(60)),
    ("Europe/Monaco", Rule::Eu(60)),
    ("Europe/Zurich", Rule::Eu(60)),
    ("Europe/Berlin", Rule::Eu(60)),
    ("Europe/Amsterdam", Rule::Eu(60)),
    ("Europe/Madrid", Rule::Eu(60)),
    ("Europe/Rome", Rule::Eu(60)),
    ("Europe/Vienna", Rule::Eu(60)),
    ("Europe/Prague", Rule::Eu(60)),
    ("Europe/Warsaw", Rule::Eu(60)),
    ("Europe/Stockholm", Rule::Eu(60)),
    ("Europe/Oslo", Rule::Eu(60)),
    ("Europe/Copenhagen", Rule::Eu(60)),
    ("Europe/London", Rule::Eu(0)),
    ("Europe/Dublin", Rule::Eu(0)),
    ("Europe/Lisbon", Rule::Eu(0)),
    ("Europe/Athens", Rule::Eu(120)),
    ("Europe/Helsinki", Rule::Eu(120)),
    ("Europe/Bucharest", Rule::Eu(120)),
    ("America/New_York", Rule::Us(-300)),
    ("America/Toronto", Rule::Us(-300)),
    ("America/Chicago", Rule::Us(-360)),
    ("America/Denver", Rule::Us(-420)),
    ("America/Los_Angeles", Rule::Us(-480)),
    ("America/Phoenix", Rule::Fixed(-420)),
    ("America/Sao_Paulo", Rule::Fixed(-180)),
    ("Africa/Casablanca", Rule::Fixed(60)),
    ("Africa/Abidjan", Rule::Fixed(0)),
    ("Africa/Dakar", Rule::Fixed(0)),
    ("Indian/Reunion", Rule::Fixed(240)),
    ("America/Martinique", Rule::Fixed(-240)),
    ("America/Guadeloupe", Rule::Fixed(-240)),
    ("Pacific/Noumea", Rule::Fixed(660)),
    ("Asia/Kolkata", Rule::Fixed(330)),
    ("Asia/Shanghai", Rule::Fixed(480)),
    ("Asia/Singapore", Rule::Fixed(480)),
    ("Asia/Tokyo", Rule::Fixed(540)),
    ("Australia/Brisbane", Rule::Fixed(600)),
];

/// Un fuseau pris en charge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Zone {
    name: &'static str,
    rule: Rule,
}

/// Une heure murale dans un fuseau.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resolution {
    Single(i64),
    /// L'heure n'existe pas ce jour-là (passage à l'heure d'été) ; `nominal_ms` : l'instant du saut,
    /// pour l'ordre du journal et le moment où l'omission est consignée.
    Gap { nominal_ms: i64 },
    /// L'heure existe deux fois (retour à l'heure d'hiver).
    Fold { first_ms: i64, second_ms: i64 },
}

fn last_sunday(year: i32, month: u32) -> NaiveDate {
    let (ny, nm) = if month == 12 { (year + 1, 1) } else { (year, month + 1) };
    let last = NaiveDate::from_ymd_opt(ny, nm, 1).and_then(|d| d.pred_opt()).unwrap_or_default();
    last - chrono::Duration::days(i64::from(last.weekday().num_days_from_sunday()))
}

fn nth_sunday(year: i32, month: u32, n: u32) -> NaiveDate {
    let first = NaiveDate::from_ymd_opt(year, month, 1).unwrap_or_default();
    let to_sunday = (7 - first.weekday().num_days_from_sunday()) % 7;
    first + chrono::Duration::days(i64::from(to_sunday + 7 * (n - 1)))
}

fn at(date: NaiveDate, hour: u32) -> i64 {
    date.and_hms_opt(hour, 0, 0).unwrap_or_default().and_utc().timestamp_millis()
}

impl Zone {
    /// Le fuseau `name`, ou le refus expliqué.
    pub fn parse(name: &str) -> Result<Zone, String> {
        ZONES.iter().find(|(n, _)| *n == name).map(|&(name, rule)| Zone { name, rule }).ok_or_else(|| {
            tr_format!(
                "The time zone {name} is not supported for scheduled rules yet. Choose one from the list.",
                "Le fuseau {name} n'est pas encore pris en charge pour les règles programmées. Choisis-en un dans la liste."
            )
        })
    }

    /// Les noms acceptés, dans l'ordre de la table.
    pub fn supported() -> impl Iterator<Item = &'static str> {
        ZONES.iter().map(|(n, _)| *n)
    }

    pub fn name(&self) -> &'static str {
        self.name
    }

    /// Ce fuseau change-t-il d'heure ?
    pub fn has_dst(&self) -> bool {
        !matches!(self.rule, Rule::Fixed(_))
    }

    /// Décalage à UTC à l'instant `at_ms`, en minutes.
    pub fn offset_minutes(&self, at_ms: i64) -> i32 {
        let year = chrono::DateTime::from_timestamp_millis(at_ms).map_or(1970, |d| d.year());
        match self.rule {
            Rule::Fixed(o) => o,
            Rule::Eu(std) => {
                let start = at(last_sunday(year, 3), 1);
                let end = at(last_sunday(year, 10), 1);
                if at_ms >= start && at_ms < end { std + 60 } else { std }
            }
            Rule::Us(std) => {
                let start = at(nth_sunday(year, 3, 2), 2) - i64::from(std) * MINUTE_MS;
                let end = at(nth_sunday(year, 11, 1), 2) - i64::from(std + 60) * MINUTE_MS;
                if at_ms >= start && at_ms < end { std + 60 } else { std }
            }
        }
    }

    /// L'heure murale de `at_ms`.
    pub fn civil_of(&self, at_ms: i64) -> NaiveDateTime {
        let wall = at_ms + i64::from(self.offset_minutes(at_ms)) * MINUTE_MS;
        chrono::DateTime::from_timestamp_millis(wall).map(|d| d.naive_utc()).unwrap_or_default()
    }

    /// L'instant d'une heure murale : unique, absente ou double.
    pub fn resolve(&self, civil: NaiveDateTime) -> Resolution {
        let base = civil.and_utc().timestamp_millis();
        let (std, dst) = match self.rule {
            Rule::Fixed(o) => return Resolution::Single(base - i64::from(o) * MINUTE_MS),
            Rule::Eu(o) | Rule::Us(o) => (o, o + 60),
        };
        let mut valid: Vec<i64> = [dst, std]
            .into_iter()
            .map(|o| base - i64::from(o) * MINUTE_MS)
            .filter(|&t| self.civil_of(t) == civil)
            .collect();
        valid.sort_unstable();
        valid.dedup();
        match valid.as_slice() {
            [one] => Resolution::Single(*one),
            [first, second, ..] => Resolution::Fold { first_ms: *first, second_ms: *second },
            [] => Resolution::Gap { nominal_ms: self.transition(base) },
        }
    }

    /// L'instant du saut qui fait disparaître l'heure murale `base` (lue comme de l'UTC).
    fn transition(&self, base: i64) -> i64 {
        let before = self.offset_minutes(base - DAY_MS);
        let after = self.offset_minutes(base + DAY_MS);
        let (mut lo, mut hi) = (base - i64::from(after) * MINUTE_MS, base - i64::from(before) * MINUTE_MS);
        while hi - lo > MINUTE_MS {
            let mid = lo + (hi - lo) / 2;
            if self.offset_minutes(mid) == after { hi = mid } else { lo = mid }
        }
        hi - hi.rem_euclid(MINUTE_MS)
    }
}

/// L'explication des heures saisonnières, à montrer avant l'activation.
pub fn seasonal_rules() -> &'static str {
    tr(
        "When a time does not exist (spring change), that slot is skipped and logged. When it happens twice (autumn change), only the first one runs.",
        "Quand une heure n'existe pas (passage à l'heure d'été), ce créneau est omis et consigné. Quand elle existe deux fois (retour à l'heure d'hiver), seule la première part.",
    )
}
