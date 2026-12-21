//! Port de `settings/schedules.ts` — page « Planifications » (pur). Les tâches que l'hôte lance à
//! heure fixe (`schedules.json`, `harness_schedules`) : heures locales `HH:MM` ou intervalle en
//! minutes compté depuis chaque minuit, sur des jours de la semaine ; pas de syntaxe cron, pas de
//! fuseau par planification. La vue ne donne pas la prochaine exécution : la page l'estime d'après
//! la règle ([`estimate_next_run`]) et l'affiche comme une estimation.
//!
//! Le fuseau (`Intl.DateTimeFormat` + `timeZone` dans l'original) est un [`Zone`] : l'heure locale
//! de la machine dans l'application, UTC ou Paris (règles de l'Union européenne) dans les tests.

use inser_core::i18n::tr;
use inser_core::tr_format;

use chrono::{Datelike, Offset, TimeZone as _};

use crate::harness::{ScheduleApproval, ScheduleEntry, ScheduleRule, ScheduleRun, ScheduleView};

/// US40 : règles programmées du nouveau contrat (registre du service), distinctes de cette page
/// historique.
pub mod rules;
/// US41 : déclencheurs d'événements (mise en mots des décisions du service).
pub mod triggers;

/// Jour d'une règle, lundi d'abord.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ScheduleDay {
    Mon,
    Tue,
    Wed,
    Thu,
    Fri,
    Sat,
    Sun,
}

pub const DAYS: [ScheduleDay; 7] =
    [ScheduleDay::Mon, ScheduleDay::Tue, ScheduleDay::Wed, ScheduleDay::Thu, ScheduleDay::Fri, ScheduleDay::Sat, ScheduleDay::Sun];

impl ScheduleDay {
    pub fn as_str(self) -> &'static str {
        ["mon", "tue", "wed", "thu", "fri", "sat", "sun"][self as usize]
    }
    pub fn parse(s: &str) -> Option<Self> {
        DAYS.into_iter().find(|d| d.as_str() == s)
    }
    /// « lundi ».
    pub fn name(self) -> &'static str {
        crate::zone::weekdays_long()[self as usize]
    }
    /// Initiales des boutons de jours (« Lu »).
    pub fn short(self) -> &'static str {
        [tr("Mo", "Lu"), tr("Tu", "Ma"), tr("We", "Me"), tr("Th", "Je"), tr("Fr", "Ve"), "Sa", tr("Su", "Di")][self as usize]
    }
}

/// Les modes proposés à une planification : jamais Yolo (refusé à la lecture du fichier).
pub const SCHEDULE_MODES: [&str; 2] = ["auto", "plan"];

const DAY_MS: i64 = 86_400_000;

// ---------- fuseau ----------

/// Le fuseau des heures murales : celui de la machine, UTC, ou Paris (règles européennes, pour
/// les tests et les exemples).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Zone {
    #[default]
    Local,
    Utc,
    EuropeParis,
}

/// Le dernier dimanche d'un mois, à 01:00 UTC (changement d'heure européen).
fn last_sunday_1h_utc(year: i32, month: u32) -> i64 {
    let (ny, nm) = if month == 12 { (year + 1, 1) } else { (year, month + 1) };
    let first_next = chrono::NaiveDate::from_ymd_opt(ny, nm, 1).unwrap_or_default();
    let last = first_next.pred_opt().unwrap_or(first_next);
    let back = last.weekday().num_days_from_sunday() as i64;
    let sunday = last - chrono::Duration::days(back);
    sunday.and_hms_opt(1, 0, 0).unwrap_or_default().and_utc().timestamp_millis()
}

impl Zone {
    /// Décalage à UTC à l'instant `ms`, en ms.
    pub fn offset_ms(self, ms: i64) -> i64 {
        match self {
            Zone::Utc => 0,
            Zone::Local => chrono::Local
                .timestamp_millis_opt(ms)
                .single()
                .map_or(0, |d| d.offset().fix().local_minus_utc() as i64 * 1000),
            Zone::EuropeParis => {
                let year = chrono::DateTime::from_timestamp_millis(ms).map_or(1970, |d| d.year());
                let summer = ms >= last_sunday_1h_utc(year, 3) && ms < last_sunday_1h_utc(year, 10);
                if summer { 7_200_000 } else { 3_600_000 }
            }
        }
    }

    /// L'heure murale de `ms`, à la minute, lue comme si c'était de l'UTC.
    pub fn wall_as_utc(self, ms: i64) -> i64 {
        let wall = ms + self.offset_ms(ms);
        wall - wall.rem_euclid(60_000)
    }
}

/// Les champs d'une heure murale (`wall` : lue comme de l'UTC).
fn wall_parts(wall: i64) -> chrono::NaiveDateTime {
    chrono::DateTime::from_timestamp_millis(wall).map(|d| d.naive_utc()).unwrap_or_default()
}

// ---------- textes ----------

/// « 02:30 », « 08:00 et 13:15 », « 08:00, 12:00 et 18:00 ».
fn list(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => tr_format!("{} and {last}", "{} et {last}", rest.join(", ")),
    }
}

/// Les jours d'une règle, dans la langue affichée : absents ou les sept, « tous les jours ».
pub fn describe_days(days: Option<&[String]>) -> String {
    let Some(days) = days else { return tr("every day", "tous les jours").into() };
    let set: Vec<ScheduleDay> = DAYS.into_iter().filter(|d| days.iter().any(|x| x == d.as_str())).collect();
    if days.iter().any(|d| ScheduleDay::parse(d).is_none()) {
        return tr_format!("days {}", "jours {}", days.join(", "));
    }
    match set.as_slice() {
        s if s.len() == 7 => tr("every day", "tous les jours").into(),
        [one] => tr_format!("on {}", "le {}", one.name()),
        [ScheduleDay::Sat, ScheduleDay::Sun] => tr("on weekends", "le week-end").into(),
        s => {
            let contiguous = s.windows(2).all(|w| w[1] as usize == w[0] as usize + 1);
            if contiguous && s.len() >= 3 {
                tr_format!("{} through {}", "du {} au {}", s[0].name(), s[s.len() - 1].name())
            } else {
                tr_format!("on {}", "les {}", list(&s.iter().map(|d| d.name().to_string()).collect::<Vec<_>>()))
            }
        }
    }
}

/// Les premiers créneaux d'un intervalle, comptés depuis minuit (`count` : 3 dans l'original).
pub fn interval_slots(every: u32, count: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut minute = 0u32;
    while minute < 24 * 60 && out.len() < count && every > 0 {
        out.push(format!("{:02}:{:02}", minute / 60, minute % 60));
        minute += every;
    }
    out
}

/// « toutes les heures », « toutes les 4 h », « toutes les 90 min ».
pub fn describe_every(every: u32) -> String {
    if every == 60 {
        tr("every hour", "toutes les heures").into()
    } else if every % 60 == 0 {
        tr_format!("every {} hours", "toutes les {} h", every / 60)
    } else {
        tr_format!("every {every} min", "toutes les {every} min")
    }
}

/// La règle, lisible : « À 02:30, du lundi au vendredi ». Heure locale de la machine.
pub fn describe_rule(rule: &ScheduleRule) -> String {
    let when = match (&rule.times, rule.every_minutes) {
        (Some(times), _) if !times.is_empty() => {
            let mut sorted = times.clone();
            sorted.sort();
            tr_format!("at {}", "à {}", list(&sorted))
        }
        (_, Some(every)) if every > 0 => {
            let slots = interval_slots(every, 3);
            let more = if (every as usize) * slots.len() < 24 * 60 { "…" } else { "" };
            tr_format!("{} from midnight ({}{more})", "{} depuis minuit ({}{more})", describe_every(every), slots.join(", "))
        }
        _ => tr("no time set", "sans heure").into(),
    };
    let text = format!("{when}, {}", describe_days(rule.days.as_deref()));
    let mut chars = text.chars();
    chars.next().map(|c| c.to_uppercase().collect::<String>() + chars.as_str()).unwrap_or_default()
}

/// Les heures d'une saisie libre (« 08:00, 13:15 ») : séparées par des virgules ou des espaces.
pub fn times_of(text: &str) -> Vec<String> {
    text.split(|c: char| c.is_whitespace() || c == ',' || c == ';').filter(|s| !s.is_empty()).map(str::to_string).collect()
}

/// Une consigne sur une ligne, coupée à `max` caractères (90 dans l'original).
pub fn short_prompt(prompt: &str, max: usize) -> String {
    let line = prompt.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() > max {
        let cut: String = line.chars().take(max.saturating_sub(1)).collect();
        format!("{}…", cut.trim_end())
    } else {
        line
    }
}


/// Une date en heure locale : « ven. 27 nov., 02:30 ».
pub fn format_when(ms: i64, zone: Zone) -> String {
    let d = wall_parts(zone.wall_as_utc(ms));
    format!("{}, {}", crate::zone::short_date(d.date()), d.format("%H:%M"))
}

/// Ton d'une ligne d'exécution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RunTone {
    Muted,
    Warn,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunLine {
    pub tone: RunTone,
    pub text: String,
}

/// Ce que l'hôte dit des exécutions, en une ligne, et son ton.
pub fn run_line(run: Option<&ScheduleRun>, max_failures: u32, zone: Zone) -> RunLine {
    let line = |tone, text: String| RunLine { tone, text };
    let Some(run) = run else {
        let message = tr(
            "The host has not seen this schedule yet. It checks the file every 30 seconds.",
            "Pas encore vue par l'hôte : il relit le fichier toutes les 30 s.",
        );
        return line(RunTone::Muted, message.into());
    };
    if let Some(disabled) = run.disabled.as_deref().filter(|d| !d.is_empty()) {
        return line(
            RunTone::Error,
            tr_format!(
                "Stopped by the host: {disabled}. Edit the schedule to restart it.",
                "Arrêtée par l'hôte : {disabled}. La modifier la relance."
            ),
        );
    }
    let starting = run.starting.as_deref().filter(|s| !s.is_empty());
    if let Some(reason) = run.start_reason.as_deref().filter(|r| !r.is_empty()) {
        let s = starting.map(|s| format!(" ({s})")).unwrap_or_default();
        return line(
            RunTone::Warn,
            tr_format!(
                "Check the previous run{s} before another can start: {reason}",
                "Exécution à vérifier{s}, aucune autre ne part avant : {reason}"
            ),
        );
    }
    if let Some(s) = starting {
        return line(RunTone::Muted, tr_format!("Starting run: {s}", "Exécution en cours de démarrage : {s}"));
    }
    let n = run.failures;
    let failures = if n > 0 {
        let s = if n > 1 { "s" } else { "" };
        tr_format!(" · {n} consecutive failed start{s} of {max_failures}", " · {n} démarrage{s} échoué{s} de suite sur {max_failures}")
    } else {
        String::new()
    };
    let tone = if n > 0 { RunTone::Warn } else { RunTone::Muted };
    match run.last_slot_ms {
        Some(last) => {
            let task = run.last_task.as_deref().filter(|t| !t.is_empty()).map(|t| format!(" · {t}")).unwrap_or_default();
            line(tone, tr_format!("Last run: {}{task}{failures}", "Dernière exécution : {}{task}{failures}", format_when(last, zone)))
        }
        None => line(tone, tr_format!("No runs since {}{failures}", "Aucune exécution depuis {}{failures}", format_when(run.since_ms, zone))),
    }
}

// ---------- prochaine exécution (estimée) ----------
//
// Hypothèses (voir l'original) : créneaux muraux locaux, intervalle depuis chaque minuit ; seul le
// dernier créneau manqué part, une fois ; un échec consomme son créneau ; arrêtée, suspendue ou à
// réconcilier : pas d'estimation ; pas encore vue : le premier créneau à venir. Heure sautée au
// printemps : créneau sauté ; heure répétée à l'automne : première occurrence.

/// Pourquoi il n'y a pas d'estimation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NoRunReason {
    Suspended,
    Stopped,
    Blocked,
    NoSlot,
}

/// Ce que la page estime de la prochaine exécution d'une planification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NextRun {
    None(NoRunReason),
    /// Un créneau passé pas encore traité ; `late` : au-delà du tour de l'hôte et de sa marge.
    Due { slot_ms: i64, late: bool },
    Next { at_ms: i64 },
}

/// Délai après un créneau au-delà duquel il est « en retard ».
pub const DUE_GRACE_MS: i64 = 90_000;
/// Jours parcourus pour trouver un créneau.
const HORIZON_DAYS: i64 = 8;

/// L'instant d'une heure murale dans le fuseau : `None` si elle n'existe pas ce jour-là (heure
/// sautée), la première occurrence si elle existe deux fois.
pub fn wall_to_instant(wall: i64, zone: Zone) -> Option<i64> {
    let mut offsets = vec![zone.wall_as_utc(wall - DAY_MS) - (wall - DAY_MS), zone.wall_as_utc(wall + DAY_MS) - (wall + DAY_MS)];
    offsets.dedup();
    offsets.into_iter().map(|o| wall - o).filter(|&t| zone.wall_as_utc(t) == wall).min()
}

/// Les minutes depuis minuit des créneaux d'une règle, croissantes ; les heures illisibles ignorées.
fn rule_minutes(rule: &ScheduleRule) -> Vec<i64> {
    if let Some(times) = rule.times.as_ref().filter(|t| !t.is_empty()) {
        let mut out: Vec<i64> = times
            .iter()
            .filter_map(|t| {
                let (h, m) = t.split_once(':')?;
                if h.len() != 2 || m.len() != 2 || !h.bytes().chain(m.bytes()).all(|b| b.is_ascii_digit()) {
                    return None;
                }
                let (h, m): (i64, i64) = (h.parse().ok()?, m.parse().ok()?);
                (h < 24 && m < 60).then_some(h * 60 + m)
            })
            .collect();
        out.sort_unstable();
        out.dedup();
        return out;
    }
    match rule.every_minutes {
        Some(every) if every > 0 => (0..24 * 60).step_by(every as usize).collect(),
        _ => vec![],
    }
}

/// Les créneaux de la règle autour de `from`, jour par jour (`forward` : vers l'avenir), dans l'ordre du parcours.
fn slots(rule: &ScheduleRule, from: i64, forward: bool, zone: Zone) -> Vec<i64> {
    let mut minutes = rule_minutes(rule);
    if !forward {
        minutes.reverse();
    }
    let today = zone.wall_as_utc(from);
    let midnight = today - today.rem_euclid(DAY_MS);
    let step = if forward { 1 } else { -1 };
    let mut out = Vec::new();
    for i in 0..=HORIZON_DAYS {
        let day = midnight + step * i * DAY_MS;
        if let Some(days) = &rule.days {
            // 1970-01-01 était un jeudi.
            let weekday = DAYS[((day.div_euclid(DAY_MS) + 3).rem_euclid(7)) as usize];
            if !days.iter().any(|d| d == weekday.as_str()) {
                continue;
            }
        }
        out.extend(minutes.iter().filter_map(|m| wall_to_instant(day + m * 60_000, zone)));
    }
    out
}

/// Le premier créneau strictement après `after`, ou `None` (règle sans créneau lisible).
pub fn next_slot_after(rule: &ScheduleRule, after: i64, zone: Zone) -> Option<i64> {
    slots(rule, after, true, zone).into_iter().find(|&at| at > after)
}

/// Le dernier créneau à `at` ou avant, sur la semaine écoulée, ou `None`.
pub fn last_slot_at_or_before(rule: &ScheduleRule, at: i64, zone: Zone) -> Option<i64> {
    slots(rule, at, false, zone).into_iter().find(|&t| t <= at)
}

/// La prochaine exécution estimée d'une planification à `now`.
pub fn estimate_next_run(schedule: &ScheduleView, now: i64, zone: Zone) -> NextRun {
    let (entry, run) = (&schedule.entry, schedule.run.as_ref());
    if !entry.enabled {
        return NextRun::None(NoRunReason::Suspended);
    }
    if run.is_some_and(|r| r.disabled.as_deref().is_some_and(|d| !d.is_empty())) {
        return NextRun::None(NoRunReason::Stopped);
    }
    if run.is_some_and(|r| r.start_reason.as_deref().is_some_and(|d| !d.is_empty())) {
        return NextRun::None(NoRunReason::Blocked);
    }
    // Une exécution en cours d'admission traite le dernier créneau : seul le suivant reste à venir.
    if let Some(run) = run.filter(|r| r.starting.as_deref().is_none_or(str::is_empty))
        && let Some(last) = last_slot_at_or_before(&entry.rule, now, zone)
        && last >= run.since_ms
        && run.last_slot_ms.is_none_or(|l| last > l)
    {
        return NextRun::Due { slot_ms: last, late: now - last > DUE_GRACE_MS };
    }
    match next_slot_after(&entry.rule, now, zone) {
        Some(at_ms) => NextRun::Next { at_ms },
        None => NextRun::None(NoRunReason::NoSlot),
    }
}

/// « dans 5 min », « dans 2 h 05 », « dans 3 j ».
pub fn until_text(at: i64, now: i64) -> String {
    let min = ((at - now).max(0) as f64 / 60_000.0).ceil() as i64;
    if min < 1 {
        return tr("in less than a minute", "dans moins d'une minute").into();
    }
    if min < 60 {
        return tr_format!("in {min} min", "dans {min} min");
    }
    let h = min / 60;
    if h < 24 {
        let rest = if min % 60 != 0 { tr_format!(" {:02}m", " {:02}", min % 60) } else { String::new() };
        return tr_format!("in {h}h{rest}", "dans {h} h{rest}");
    }
    tr_format!("in {}d", "dans {} j", (min as f64 / 1440.0).round() as i64)
}

/// « 14:30 » en heure locale.
fn clock(ms: i64, zone: Zone) -> String {
    wall_parts(zone.wall_as_utc(ms)).format("%H:%M").to_string()
}

/// « 14:30 » le jour même, « demain 02:30 », sinon « lun. 7 déc., 02:30 ».
fn when(ms: i64, now: i64, zone: Zone) -> String {
    let day = |t: i64| zone.wall_as_utc(t).div_euclid(DAY_MS);
    match day(ms) - day(now) {
        0 => clock(ms, zone),
        1 => tr_format!("tomorrow at {}", "demain {}", clock(ms, zone)),
        -1 => tr_format!("yesterday at {}", "hier {}", clock(ms, zone)),
        _ => format_when(ms, zone),
    }
}

fn estimate_hint() -> &'static str {
    tr(
        "Estimated from the rule in local time. The host can start up to 30 seconds later and skips a slot if the previous run is still active.",
        "Estimée d'après la règle, heure locale de la machine : l'hôte part jusqu'à 30 s plus tard et saute un créneau dont l'exécution précédente tourne encore.",
    )
}

/// Ton de la ligne « prochaine exécution ».
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NextTone {
    Muted,
    Warn,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NextRunLine {
    pub tone: NextTone,
    pub text: String,
    /// Info-bulle.
    pub title: String,
    pub at: i64,
}

/// La ligne « prochaine exécution » d'une planification, ou `None` quand il n'y a rien à estimer.
pub fn next_run_line(next: NextRun, now: i64, zone: Zone) -> Option<NextRunLine> {
    let hint = estimate_hint();
    match next {
        NextRun::None(_) => None,
        NextRun::Next { at_ms } => Some(NextRunLine {
            tone: NextTone::Muted,
            text: tr_format!("Next run around {}, {} (estimated)", "Prochaine vers {}, {} (estimée)", when(at_ms, now, zone), until_text(at_ms, now)),
            title: format!("{}. {hint}", format_when(at_ms, zone)),
            at: at_ms,
        }),
        NextRun::Due { slot_ms, late } => {
            let slot = when(slot_ms, now, zone);
            Some(if !late {
                NextRunLine {
                    tone: NextTone::Muted,
                    text: tr_format!("Due soon · {slot} slot (estimated)", "Prochaine imminente : créneau de {slot} (estimée)"),
                    title: format!("{}. {hint}", format_when(slot_ms, zone)),
                    at: slot_ms,
                }
            } else {
                NextRunLine {
                    tone: NextTone::Warn,
                    text: tr_format!(
                        "Overdue · no known run for {slot} (estimated). Refresh to check.",
                        "En retard : créneau de {slot} sans exécution connue (estimée). Relire pour vérifier."
                    ),
                    title: tr_format!(
                        "{}. If running, the host will start the latest missed slot on its next check. {hint}",
                        "{}. L'hôte lance le dernier créneau manqué à son prochain tour, s'il tourne. {hint}",
                        format_when(slot_ms, zone)
                    ),
                    at: slot_ms,
                }
            })
        }
    }
}

// ---------- formulaire ----------

/// Heures fixes ou intervalle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RuleKind {
    Times,
    Every,
}

/// Le formulaire d'une planification : les champs exacts de `ScheduleEntry`, en texte saisissable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduleDraft {
    pub id: String,
    pub enabled: bool,
    pub kind: RuleKind,
    /// Heures `HH:MM` séparées par des virgules.
    pub times: String,
    pub every: String,
    /// Jours cochés ; les sept : champ `days` omis (tous les jours).
    pub days: Vec<ScheduleDay>,
    pub project: String,
    pub prompt: String,
    pub engine: String,
    /// `""` : l'instance par défaut du moteur (champ omis).
    pub instance: String,
    pub mode: String,
    pub model: String,
    pub effort: String,
    pub approval: Option<ScheduleApproval>,
}

/// Les valeurs proposées d'une nouvelle planification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftDefaults {
    pub engine: String,
    pub project: String,
    pub every: u32,
}

/// Le formulaire d'une planification existante, ou d'une nouvelle.
pub fn draft_of(entry: Option<&ScheduleEntry>, defaults: &DraftDefaults) -> ScheduleDraft {
    let Some(entry) = entry else {
        return ScheduleDraft {
            id: String::new(),
            enabled: true,
            kind: RuleKind::Times,
            times: String::new(),
            every: defaults.every.to_string(),
            days: DAYS.to_vec(),
            project: defaults.project.clone(),
            prompt: String::new(),
            engine: defaults.engine.clone(),
            instance: String::new(),
            mode: "plan".into(),
            model: String::new(),
            effort: String::new(),
            approval: None,
        };
    };
    let every = entry.rule.every_minutes;
    ScheduleDraft {
        id: entry.id.clone(),
        enabled: entry.enabled,
        kind: if every.is_some() { RuleKind::Every } else { RuleKind::Times },
        times: entry.rule.times.clone().unwrap_or_default().join(", "),
        every: every.unwrap_or(defaults.every).to_string(),
        days: match &entry.rule.days {
            Some(days) => DAYS.into_iter().filter(|d| days.iter().any(|x| x == d.as_str())).collect(),
            None => DAYS.to_vec(),
        },
        project: entry.project.clone(),
        prompt: entry.prompt.clone(),
        engine: entry.engine.clone(),
        instance: entry.instance.clone().unwrap_or_default(),
        mode: entry.mode.clone(),
        model: entry.model.clone().unwrap_or_default(),
        effort: entry.effort.clone().unwrap_or_default(),
        approval: entry.approval.clone(),
    }
}

/// L'entrée telle qu'elle s'envoie : facultatifs vides omis, jours omis quand ce sont les sept.
/// Un intervalle illisible part tel quel à 0 : le harness le refuse avec sa raison.
pub fn entry_of(d: &ScheduleDraft) -> ScheduleEntry {
    let mut rule = ScheduleRule::default();
    match d.kind {
        RuleKind::Times => rule.times = Some(times_of(&d.times)),
        RuleKind::Every => rule.every_minutes = Some(d.every.trim().parse().unwrap_or(0)),
    }
    if d.days.len() != DAYS.len() {
        rule.days = Some(DAYS.into_iter().filter(|day| d.days.contains(day)).map(|day| day.as_str().to_string()).collect());
    }
    let some = |s: &String| (!s.is_empty()).then(|| s.clone());
    ScheduleEntry {
        id: d.id.trim().into(),
        enabled: d.enabled,
        rule,
        project: d.project.trim().into(),
        prompt: d.prompt.clone(),
        engine: d.engine.clone(),
        instance: some(&d.instance),
        mode: d.mode.clone(),
        model: some(&d.model),
        effort: some(&d.effort),
        approval: d.approval.clone(),
    }
}

/// Ce qui manque avant d'envoyer (le reste, le harness le refuse avec sa raison).
pub fn missing(d: &ScheduleDraft) -> Option<&'static str> {
    if d.id.trim().is_empty() {
        return Some(tr("an ID", "un identifiant"));
    }
    if d.kind == RuleKind::Times && times_of(&d.times).is_empty() {
        return Some(tr("at least one time", "au moins une heure"));
    }
    if d.kind == RuleKind::Every && d.every.trim().is_empty() {
        return Some(tr("an interval", "un intervalle"));
    }
    if d.days.is_empty() {
        return Some(tr("at least one day", "au moins un jour"));
    }
    if d.project.trim().is_empty() {
        return Some(tr("a project folder", "un dossier de projet"));
    }
    if d.prompt.trim().is_empty() {
        return Some(tr("a prompt", "une consigne"));
    }
    None
}

/// Un identifiant proposé à partir d'un texte : minuscules, chiffres et `-`, une lettre d'abord, 40 au plus.
pub fn suggest_id(text: &str, taken: &[String]) -> String {
    let folded = crate::search::fold(text);
    let mut plain = String::new();
    for c in folded.chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            plain.push(c);
        } else if !plain.ends_with('-') {
            plain.push('-');
        }
    }
    let plain = plain.trim_start_matches(|c: char| !c.is_ascii_lowercase()).trim_end_matches('-').to_string();
    // 32 caractères au plus, coupés à la fin d'un mot (place pour un suffixe `-2`… sous les 40).
    let cut = if plain.len() > 32 {
        let head = &plain[..33];
        match head.rfind('-') {
            Some(at) if at > 0 => head[..at].to_string(),
            _ => plain[..32].to_string(),
        }
    } else {
        plain
    };
    let base = if cut.is_empty() { "planification".to_string() } else { cut };
    (1..)
        .map(|n| if n == 1 { base.clone() } else { format!("{base}-{n}") })
        .find(|id| !taken.contains(id))
        .unwrap_or(base)
}

/// La liste avec une entrée remplacée (par son id d'avant, `previous_id` : par défaut le sien) ou ajoutée en dernier.
pub fn with_schedule(entries: &[ScheduleEntry], entry: ScheduleEntry, previous_id: Option<&str>) -> Vec<ScheduleEntry> {
    let previous = previous_id.unwrap_or(&entry.id).to_string();
    let mut out = entries.to_vec();
    match out.iter().position(|e| e.id == previous) {
        Some(at) => out[at] = entry,
        None => out.push(entry),
    }
    out
}

pub fn without_schedule(entries: &[ScheduleEntry], id: &str) -> Vec<ScheduleEntry> {
    entries.iter().filter(|e| e.id != id).cloned().collect()
}

pub fn with_enabled(entries: &[ScheduleEntry], id: &str, enabled: bool) -> Vec<ScheduleEntry> {
    entries.iter().map(|e| if e.id == id { ScheduleEntry { enabled, ..e.clone() } } else { e.clone() }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const PARIS: Zone = Zone::EuropeParis;

    fn sv(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    fn utc(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> i64 {
        // Comme `Date.UTC` : un jour ou une heure au-delà déborde sur la suite.
        let base = chrono::NaiveDate::from_ymd_opt(y, mo, 1).unwrap().and_hms_opt(0, 0, 0).unwrap().and_utc().timestamp_millis();
        base + (d as i64 - 1) * DAY_MS + h as i64 * 3_600_000 + mi as i64 * 60_000
    }

    /// Une heure murale de Paris en hiver (UTC+1), novembre 2026.
    fn winter(d: u32, h: u32, m: u32) -> i64 {
        utc(2026, 11, d, h, 0) - 3_600_000 + m as i64 * 60_000
    }

    fn rule(times: Option<&[&str]>, every: Option<u32>, days: Option<&[&str]>) -> ScheduleRule {
        ScheduleRule { times: times.map(sv), every_minutes: every, days: days.map(sv) }
    }

    fn nightly() -> ScheduleEntry {
        ScheduleEntry {
            id: "revue-nocturne".into(),
            enabled: true,
            rule: rule(Some(&["02:30"]), None, Some(&["mon", "tue", "wed", "thu", "fri"])),
            project: "C:\\Projets\\inser".into(),
            prompt: "Relis les commits d'hier.".into(),
            engine: "codex".into(),
            instance: Some("codex".into()),
            mode: "auto".into(),
            model: Some("gpt-6.1-sol".into()),
            effort: Some("medium".into()),
            approval: None,
        }
    }

    fn every4h() -> ScheduleEntry {
        ScheduleEntry { id: "x".into(), rule: rule(None, Some(240), None), ..nightly() }
    }

    fn seen_run() -> ScheduleRun {
        ScheduleRun { since_ms: winter(1, 0, 0), last_slot_ms: None, last_task: None, failures: 0, disabled: None, starting: None, start_reason: None }
    }

    fn defaults(project: &str) -> DraftDefaults {
        DraftDefaults { engine: "claude".into(), project: project.into(), every: 60 }
    }

    /// « planifications : jours en français »
    #[test]
    fn jours_en_francais() {
        let d = |v: &[&str]| describe_days(Some(&sv(v)));
        assert_eq!(describe_days(None), "every day");
        assert_eq!(d(&["mon", "tue", "wed", "thu", "fri", "sat", "sun"]), "every day");
        assert_eq!(d(&["mon", "tue", "wed", "thu", "fri"]), "Monday through Friday");
        assert_eq!(d(&["sat", "sun"]), "on weekends");
        assert_eq!(d(&["fri"]), "on Friday");
        assert_eq!(d(&["fri", "mon", "wed"]), "on Monday, Wednesday and Friday");
        assert_eq!(d(&["mon", "tue"]), "on Monday and Tuesday");
    }

    /// « planifications : la règle lisible, heures triées ou intervalle depuis minuit »
    #[test]
    fn regle_lisible() {
        assert_eq!(describe_rule(&nightly().rule), "At 02:30, Monday through Friday");
        assert_eq!(describe_rule(&rule(Some(&["13:15", "08:00"]), None, None)), "At 08:00 and 13:15, every day");
        assert_eq!(describe_rule(&rule(None, Some(240), None)), "Every 4 hours from midnight (00:00, 04:00, 08:00…), every day");
        assert_eq!(describe_rule(&rule(None, Some(720), Some(&["sun"]))), "Every 12 hours from midnight (00:00, 12:00), on Sunday");
        assert_eq!(describe_every(60), "every hour");
        assert_eq!(describe_every(90), "every 90 min");
        assert_eq!(interval_slots(90, 3), sv(&["00:00", "01:30", "03:00"]));
    }

    /// « planifications : consigne tronquée, date locale, exécutions telles que l'hôte les garde »
    #[test]
    fn consigne_date_executions() {
        assert_eq!(short_prompt("Relis\n  les commits", 90), "Relis les commits");
        assert_eq!(short_prompt(&"a".repeat(100), 10), format!("{}…", "a".repeat(9)));
        let slot = utc(2026, 11, 27, 1, 30);
        assert_eq!(format_when(slot, PARIS), "Fri, Nov 27, 02:30");
        assert_eq!(run_line(None, 3, PARIS).text, "The host has not seen this schedule yet. It checks the file every 30 seconds.");
        let run = ScheduleRun { since_ms: slot - DAY_MS, last_slot_ms: Some(slot), last_task: Some("desk-sched-x-1".into()), ..seen_run() };
        assert_eq!(
            run_line(Some(&run), 3, PARIS),
            RunLine { tone: RunTone::Muted, text: "Last run: Fri, Nov 27, 02:30 · desk-sched-x-1".into() }
        );
        assert!(run_line(Some(&ScheduleRun { failures: 2, ..run.clone() }), 3, PARIS).text.contains("2 consecutive failed starts of 3"));
        assert_eq!(
            run_line(Some(&ScheduleRun { disabled: Some("3 démarrages échoués de suite".into()), ..run.clone() }), 3, PARIS),
            RunLine { tone: RunTone::Error, text: "Stopped by the host: 3 démarrages échoués de suite. Edit the schedule to restart it.".into() }
        );
        assert_eq!(run_line(Some(&ScheduleRun { last_slot_ms: None, ..run.clone() }), 3, PARIS).text, "No runs since Thu, Nov 26, 02:30");
        let blocked = ScheduleRun { starting: Some("desk-sched-x-2".into()), start_reason: Some("journal illisible".into()), ..run };
        assert_eq!(run_line(Some(&blocked), 3, PARIS).tone, RunTone::Warn);
    }

    /// « planifications : le formulaire reprend les champs exacts et les rend sans rien ajouter »
    #[test]
    fn formulaire() {
        let draft = draft_of(Some(&nightly()), &defaults(""));
        assert_eq!(draft.kind, RuleKind::Times);
        assert_eq!(draft.times, "02:30");
        assert_eq!(draft.days, DAYS[..5].to_vec());
        assert_eq!((draft.instance.as_str(), draft.model.as_str()), ("codex", "gpt-6.1-sol"));
        assert_eq!(entry_of(&draft), nightly());
        let new = ScheduleDraft { id: "x".into(), kind: RuleKind::Every, every: "90".into(), prompt: "p".into(), ..draft_of(None, &defaults("C:\\P")) };
        assert_eq!(
            serde_json::to_value(entry_of(&new)).unwrap(),
            serde_json::json!({ "id": "x", "enabled": true, "rule": { "everyMinutes": 90 }, "project": "C:\\P", "prompt": "p", "engine": "claude", "mode": "plan" })
        );
        assert_eq!(times_of("08:00, 13:15 18:00"), sv(&["08:00", "13:15", "18:00"]));
        assert_eq!(missing(&draft_of(None, &defaults(""))), Some("an ID"));
        assert_eq!(missing(&ScheduleDraft { days: vec![], ..draft.clone() }), Some("at least one day"));
        assert_eq!(missing(&draft), None);
        let approved = ScheduleEntry {
            approval: Some(ScheduleApproval { coordinator: "desk-1".into(), common_dir: None, directory_identity: None, system: None, system_digest: None }),
            ..nightly()
        };
        assert_eq!(entry_of(&draft_of(Some(&approved), &defaults(""))), approved);
    }

    /// « planifications : identifiant proposé, liste modifiée à sa place »
    #[test]
    fn identifiant_et_liste() {
        assert_eq!(suggest_id("Revue nocturne des Dépôts !", &[]), "revue-nocturne-des-depots");
        assert_eq!(suggest_id("2 fois par jour", &[]), "fois-par-jour");
        assert_eq!(suggest_id("Mets à jour le changelog à partir des commits du jour.", &[]), "mets-a-jour-le-changelog-a");
        assert_eq!(suggest_id("", &sv(&["planification"])), "planification-2");
        let other = ScheduleEntry { id: "autre".into(), ..nightly() };
        let changed = ScheduleEntry { prompt: "x".into(), ..nightly() };
        assert_eq!(
            with_schedule(&[nightly(), other.clone()], changed, None).iter().map(|e| e.prompt.clone()).collect::<Vec<_>>(),
            sv(&["x", &nightly().prompt])
        );
        assert_eq!(with_schedule(&[nightly()], other.clone(), None).iter().map(|e| e.id.clone()).collect::<Vec<_>>(), sv(&["revue-nocturne", "autre"]));
        assert_eq!(without_schedule(&[nightly(), other.clone()], "revue-nocturne"), [other]);
        assert!(!with_enabled(&[nightly()], "revue-nocturne", false)[0].enabled);
    }

    /// « prochaine exécution : créneaux muraux, intervalle depuis minuit, jours »
    #[test]
    fn creneaux_muraux() {
        let now = winter(30, 10, 10);
        assert_eq!(next_slot_after(&rule(None, Some(240), None), now, PARIS), Some(winter(30, 12, 0)));
        assert_eq!(next_slot_after(&rule(None, Some(90), None), now, PARIS), Some(winter(30, 10, 30)));
        assert_eq!(next_slot_after(&rule(None, Some(240), None), winter(30, 12, 0), PARIS), Some(winter(30, 16, 0)));
        assert_eq!(next_slot_after(&rule(None, Some(720), None), winter(30, 13, 0), PARIS), Some(winter(30, 24, 0)));
        assert_eq!(next_slot_after(&rule(Some(&["13:15", "08:00"]), None, None), now, PARIS), Some(winter(30, 13, 15)));
        assert_eq!(next_slot_after(&nightly().rule, winter(27, 17, 0), PARIS), Some(winter(30, 2, 30)));
        let sunday = rule(Some(&["09:00"]), None, Some(&["sun"]));
        assert_eq!(next_slot_after(&sunday, now, PARIS), Some(winter(36, 9, 0)));
        assert_eq!(last_slot_at_or_before(&sunday, now, PARIS), Some(winter(29, 9, 0)));
        assert_eq!(last_slot_at_or_before(&rule(None, Some(240), None), winter(30, 12, 0), PARIS), Some(winter(30, 12, 0)));
        assert_eq!(next_slot_after(&rule(Some(&["25:00"]), None, None), now, PARIS), None);
    }

    /// « prochaine exécution : changement d'heure local »
    #[test]
    fn changement_d_heure() {
        assert_eq!(wall_to_instant(utc(2026, 3, 29, 2, 30), PARIS), None);
        assert_eq!(next_slot_after(&rule(Some(&["02:30"]), None, None), utc(2026, 3, 28, 23, 0), PARIS), Some(utc(2026, 3, 30, 0, 30)));
        assert_eq!(next_slot_after(&rule(None, Some(60), None), utc(2026, 3, 29, 0, 0), PARIS), Some(utc(2026, 3, 29, 1, 0)));
        assert_eq!(wall_to_instant(utc(2026, 10, 25, 2, 30), PARIS), Some(utc(2026, 10, 25, 0, 30)));
        assert_eq!(next_slot_after(&rule(Some(&["02:30"]), None, None), utc(2026, 10, 25, 0, 31), PARIS), Some(utc(2026, 10, 26, 1, 30)));
        assert_eq!(wall_to_instant(utc(2026, 10, 25, 2, 30), Zone::Utc), Some(utc(2026, 10, 25, 2, 30)));
    }

    /// « prochaine exécution : suspendue, arrêtée, à réconcilier, jamais vue, en retard »
    #[test]
    fn estimation() {
        let now = winter(30, 10, 10);
        let est = |entry: ScheduleEntry, run: Option<ScheduleRun>, at| estimate_next_run(&ScheduleView { entry, run }, at, PARIS);
        assert_eq!(est(ScheduleEntry { enabled: false, ..every4h() }, Some(seen_run()), now), NextRun::None(NoRunReason::Suspended));
        assert_eq!(
            est(every4h(), Some(ScheduleRun { disabled: Some("3 démarrages échoués de suite".into()), ..seen_run() }), now),
            NextRun::None(NoRunReason::Stopped)
        );
        assert_eq!(
            est(every4h(), Some(ScheduleRun { starting: Some("t".into()), start_reason: Some("journal illisible".into()), ..seen_run() }), now),
            NextRun::None(NoRunReason::Blocked)
        );
        assert_eq!(est(ScheduleEntry { rule: rule(Some(&["99:99"]), None, None), ..every4h() }, None, now), NextRun::None(NoRunReason::NoSlot));
        assert_eq!(est(every4h(), None, now), NextRun::Next { at_ms: winter(30, 12, 0) });
        assert_eq!(
            est(every4h(), Some(ScheduleRun { last_slot_ms: Some(winter(30, 8, 0)), failures: 2, ..seen_run() }), now),
            NextRun::Next { at_ms: winter(30, 12, 0) }
        );
        assert_eq!(est(every4h(), Some(seen_run()), now), NextRun::Due { slot_ms: winter(30, 8, 0), late: true });
        assert_eq!(est(every4h(), Some(ScheduleRun { since_ms: winter(30, 9, 0), ..seen_run() }), now), NextRun::Next { at_ms: winter(30, 12, 0) });
        let done8 = ScheduleRun { last_slot_ms: Some(winter(30, 8, 0)), ..seen_run() };
        assert_eq!(est(every4h(), Some(done8.clone()), winter(30, 12, 0) + 20_000), NextRun::Due { slot_ms: winter(30, 12, 0), late: false });
        assert_eq!(
            est(every4h(), Some(ScheduleRun { starting: Some("t".into()), ..done8 }), winter(30, 12, 0) + 20_000),
            NextRun::Next { at_ms: winter(30, 16, 0) }
        );
    }

    /// « prochaine exécution : la ligne affichée, toujours marquée estimée »
    #[test]
    fn ligne_affichee() {
        let now = winter(30, 10, 10);
        assert_eq!(until_text(now + 20_000, now), "in 1 min");
        assert_eq!(until_text(now, now), "in less than a minute");
        assert_eq!(until_text(now + 110 * 60_000, now), "in 1h 50m");
        assert_eq!(until_text(now + 120 * 60_000, now), "in 2h");
        assert_eq!(until_text(now + 3 * DAY_MS, now), "in 3d");
        assert_eq!(next_run_line(NextRun::None(NoRunReason::Suspended), now, PARIS), None);
        let next = next_run_line(NextRun::Next { at_ms: winter(30, 14, 30) }, now, PARIS).unwrap();
        assert_eq!((next.tone, next.text.as_str(), next.at), (NextTone::Muted, "Next run around 14:30, in 4h 20m (estimated)", winter(30, 14, 30)));
        assert!(next.title.starts_with("Mon, Nov 30, 14:30. Estimated"));
        assert_eq!(
            next_run_line(NextRun::Next { at_ms: winter(31, 2, 30) }, now, PARIS).unwrap().text,
            "Next run around tomorrow at 02:30, in 16h 20m (estimated)"
        );
        assert_eq!(
            next_run_line(NextRun::Next { at_ms: utc(2026, 12, 6, 8, 0) }, now, PARIS).unwrap().text,
            "Next run around Sun, Dec 6, 09:00, in 6d (estimated)"
        );
        assert_eq!(
            next_run_line(NextRun::Due { slot_ms: winter(30, 10, 10), late: false }, now, PARIS).unwrap().text,
            "Due soon · 10:10 slot (estimated)"
        );
        let late = next_run_line(NextRun::Due { slot_ms: winter(30, 8, 0), late: true }, now, PARIS).unwrap();
        assert_eq!(
            (late.tone, late.text.as_str()),
            (NextTone::Warn, "Overdue · no known run for 08:00 (estimated). Refresh to check.")
        );
    }
}
