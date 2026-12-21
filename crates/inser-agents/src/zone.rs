//! Heure locale et nombres localisés, pour l'usage dans le temps (`usageActivity.ts`,
//! `usageSummary.ts`). L'original lisait le fuseau de la webview par `Date` ; ici un [`Zone`]
//! explicite, [`LocalZone`] (celui de la machine) dans l'app, un fuseau fixe ou réglé dans les
//! tests (`process.env.TZ` de l'original).

use inser_core::i18n::is_fr;
use inser_core::tr_format;

use chrono::{Datelike, Duration, NaiveDate, NaiveDateTime, Offset, TimeZone, Timelike};

/// Un fuseau : son décalage à UTC (minutes, positif à l'est) à un instant donné.
pub trait Zone {
    fn offset_minutes(&self, utc_ms: i64) -> i32;
}

/// Le fuseau de la machine.
#[derive(Debug, Clone, Copy, Default)]
pub struct LocalZone;

impl Zone for LocalZone {
    fn offset_minutes(&self, utc_ms: i64) -> i32 {
        match chrono::Utc.timestamp_millis_opt(utc_ms).single() {
            Some(t) => chrono::Local.offset_from_utc_datetime(&t.naive_utc()).fix().local_minus_utc() / 60,
            None => 0,
        }
    }
}

/// Un décalage fixe (minutes, positif à l'est).
#[derive(Debug, Clone, Copy)]
pub struct FixedZone(pub i32);

impl Zone for FixedZone {
    fn offset_minutes(&self, _: i64) -> i32 {
        self.0
    }
}

impl<F: Fn(i64) -> i32> Zone for F {
    fn offset_minutes(&self, utc_ms: i64) -> i32 {
        self(utc_ms)
    }
}

const MINUTE: i64 = 60_000;
const DAY: i64 = 86_400_000;

/// L'heure locale de `utc_ms`.
pub fn to_local(zone: &dyn Zone, utc_ms: i64) -> NaiveDateTime {
    let ms = utc_ms + i64::from(zone.offset_minutes(utc_ms)) * MINUTE;
    chrono::DateTime::from_timestamp_millis(ms).map(|d| d.naive_utc()).unwrap_or_default()
}

/// L'instant d'une heure locale ; une heure ambiguë (retour à l'heure d'hiver) prend la
/// première, une heure sautée (passage à l'heure d'été) l'avance du décalage d'avant, comme `Date`.
pub fn from_local(zone: &dyn Zone, local: NaiveDateTime) -> i64 {
    let l = local.and_utc().timestamp_millis();
    let before = i64::from(zone.offset_minutes(l - DAY));
    let after = i64::from(zone.offset_minutes(l + DAY));
    let mut candidates: Vec<i64> =
        [before, after].iter().map(|o| l - o * MINUTE).filter(|c| to_local(zone, *c) == local).collect();
    candidates.sort();
    candidates.first().copied().unwrap_or(l - before * MINUTE)
}

/// Minuit local du jour de `local`.
pub fn midnight(date: NaiveDate) -> NaiveDateTime {
    date.and_hms_opt(0, 0, 0).unwrap_or_default()
}

/// Le jour de `ms` compté depuis le 1970-01-01.
pub fn days_from_epoch(date: NaiveDate) -> i64 {
    date.signed_duration_since(NaiveDate::from_ymd_opt(1970, 1, 1).unwrap_or_default()).num_days()
}

/// La date d'un jour compté depuis le 1970-01-01.
pub fn date_of_day(day: i64) -> NaiveDate {
    NaiveDate::from_ymd_opt(1970, 1, 1).unwrap_or_default() + Duration::days(day)
}

pub fn weekdays_short() -> &'static [&'static str; 7] {
    if is_fr() { &["lun.", "mar.", "mer.", "jeu.", "ven.", "sam.", "dim."] } else { &["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"] }
}
pub fn weekdays_long() -> &'static [&'static str; 7] {
    if is_fr() { &["lundi", "mardi", "mercredi", "jeudi", "vendredi", "samedi", "dimanche"] } else { &["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"] }
}
pub fn months_short() -> &'static [&'static str; 12] {
    if is_fr() { &["janv.", "févr.", "mars", "avr.", "mai", "juin", "juil.", "août", "sept.", "oct.", "nov.", "déc."] } else { &["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"] }
}
pub fn months_long() -> &'static [&'static str; 12] {
    if is_fr() { &[
    "janvier", "février", "mars", "avril", "mai", "juin", "juillet", "août", "septembre", "octobre", "novembre", "décembre",
] } else { &["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"] }
}

/// « dim. 25 oct. ».
pub fn short_date(date: NaiveDate) -> String {
    tr_format!(
        "{0}, {2} {1}", "{} {} {}",
        weekdays_short()[date.weekday().num_days_from_monday() as usize],
        date.day(),
        months_short()[date.month0() as usize]
    )
}

/// L'heure locale (0 à 23) de `utc_ms`.
pub fn local_hour(zone: &dyn Zone, utc_ms: i64) -> u32 {
    to_local(zone, utc_ms).hour()
}

/// Séparateur des milliers à la française (espace fine insécable, comme `toLocaleString("fr-FR")`).
pub const GROUP: char = '\u{202f}';

/// Un entier groupé selon la langue affichée.
pub fn group(n: i64) -> String {
    let out = group_digits(&n.unsigned_abs().to_string());
    if n < 0 { format!("-{out}") } else { out }
}

/// Groupement des chiffres sans conversion en entier de taille limitée.
pub fn group_digits(digits: &str) -> String {
    grouped(digits, if is_fr() { GROUP } else { ',' })
}

pub(crate) fn grouped(digits: &str, separator: char) -> String {
    let mut out = String::with_capacity(digits.len() + digits.len() / 3 * separator.len_utf8());
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(separator);
        }
        out.push(c);
    }
    out
}

/// N'accepter les virgules de groupement que par groupes complets de trois chiffres.
pub(crate) fn integer_digits(text: &str) -> Option<String> {
    let mut groups = text.split(',');
    let first = groups.next()?;
    if first.is_empty() || (text.contains(',') && first.len() > 3) || !first.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if !groups.all(|g| g.len() == 3 && g.bytes().all(|b| b.is_ascii_digit())) {
        return None;
    }
    Some(text.replace(',', ""))
}

/// Un nombre localisé, entre `min` et `max` décimales : « 1 234,5 ».
pub fn number(value: f64, min: usize, max: usize) -> String {
    localized_number(value, min, max, is_fr())
}

fn localized_number(value: f64, min: usize, max: usize, french: bool) -> String {
    let scale = 10f64.powi(max as i32);
    let rounded = (value * scale).round() / scale;
    let text = format!("{:.*}", max, rounded.abs());
    let (int, frac) = text.split_once('.').unwrap_or((&text, ""));
    let mut frac = frac.to_string();
    while frac.len() > min && frac.ends_with('0') {
        frac.pop();
    }
    let int = grouped(int, if french { GROUP } else { ',' });
    let decimal = if french { ',' } else { '.' };
    let sign = if rounded < 0.0 { "-" } else { "" };
    if frac.is_empty() { format!("{sign}{int}") } else { format!("{sign}{int}{decimal}{frac}") }
}

/// Format français explicite, indépendant de la langue affichée.
pub fn fr_number(value: f64, min: usize, max: usize) -> String {
    localized_number(value, min, max, true)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Europe/Paris (règles de l'UE) : +1, +2 du dernier dimanche de mars au dernier d'octobre, 1 h UTC.
    pub(crate) fn paris(utc_ms: i64) -> i32 {
        let Some(t) = chrono::DateTime::from_timestamp_millis(utc_ms) else { return 60 };
        let y = t.year();
        let last_sunday = |month: u32| {
            let last = NaiveDate::from_ymd_opt(y, month, 31).unwrap_or_default();
            last - Duration::days(i64::from(last.weekday().num_days_from_sunday()))
        };
        let start = last_sunday(3).and_hms_opt(1, 0, 0).unwrap_or_default().and_utc().timestamp_millis();
        let end = last_sunday(10).and_hms_opt(1, 0, 0).unwrap_or_default().and_utc().timestamp_millis();
        if utc_ms >= start && utc_ms < end { 120 } else { 60 }
    }

    #[test]
    fn local_round_trip_and_ambiguous() {
        let z: &dyn Zone = &paris;
        // 25/10/2026 : 2:30 locale deux fois ; la première (CEST) est prise.
        let local = NaiveDate::from_ymd_opt(2026, 10, 25).unwrap().and_hms_opt(2, 30, 0).unwrap();
        assert_eq!(from_local(z, local), chrono::Utc.with_ymd_and_hms(2026, 10, 25, 0, 30, 0).unwrap().timestamp_millis());
        let t = chrono::Utc.with_ymd_and_hms(2026, 7, 1, 12, 0, 0).unwrap().timestamp_millis();
        assert_eq!(from_local(z, to_local(z, t)), t);
    }

    #[test]
    fn english_numbers() {
        assert_eq!(group(1234), "1,234");
        assert_eq!(group(i64::MIN), "-9,223,372,036,854,775,808");
        assert_eq!(number(-1234.5, 2, 2), "-1,234.50");
        assert_eq!(number(12.345, 0, 1), "12.3");
        assert_eq!(number(2.0, 0, 1), "2");
    }

    #[test]
    fn french_numbers() {
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            assert_eq!(group(1234), "1\u{202f}234");
            assert_eq!(group(999), "999");
            assert_eq!(fr_number(1234.5, 2, 2), "1\u{202f}234,50");
            assert_eq!(fr_number(12.345, 0, 1), "12,3");
            assert_eq!(fr_number(2.0, 0, 1), "2");
        });
    }
}
