//! US40 · Règles programmées du nouveau contrat (pur). Le registre appartient au service
//! (`inser_core::harness::schedule`) ; cette logique met en mots ses versions, occurrences et refus,
//! FR puis EN, et prépare le bilan de migration des planifications de l'ancien écran.
//!
//! Rien ici n'appelle `harness_schedules` ni `harness_schedules_save` : le bilan de migration lit
//! des entrées déjà chargées et ne propose que des règles **suspendues**.
use inser_core::harness::schedule::{
    self as core, Admission, Calendar, Destination, EndReason, HostCapability, Limits, Occurrence, Origin, Outcome, PauseReason, Planned, Rule,
    RuleState, RunMode, RunStatus, SkipReason, SlotKind, Spec, Tick, Weekday,
};
use inser_core::harness::service::Mode;
use inser_core::i18n::tr;
use inser_core::tr_format;
use std::path::Path;

use crate::harness::ScheduleEntry;

/// Le fuseau proposé à une nouvelle règle.
pub const DEFAULT_ZONE: &str = "Europe/Paris";

pub const WEEKDAYS: [Weekday; 7] = [Weekday::Mon, Weekday::Tue, Weekday::Wed, Weekday::Thu, Weekday::Fri, Weekday::Sat, Weekday::Sun];

/// Ton d'une ligne.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tone {
    Muted,
    Ok,
    Warn,
    Error,
}

// ---------- formulaire ----------

/// Le formulaire d'une version, en texte saisissable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleDraft {
    pub id: String,
    pub name: String,
    pub zone: String,
    /// Heures `HH:MM` séparées par des virgules ou des espaces.
    pub times: String,
    /// Aucun : tous les jours.
    pub days: Vec<Weekday>,
    pub project: String,
    pub prompt: String,
    pub engine: String,
    pub model: String,
    pub mode: RunMode,
    pub max_runs_per_day: String,
    pub max_runs_total: String,
    /// En dollars (« 0,50 »).
    pub max_cost: String,
    pub failure_threshold: String,
    pub max_minutes: String,
    /// La version vue, pour une modification.
    pub revision: Option<u32>,
}

/// Une nouvelle règle : plan, bornes par défaut, fuseau de Paris.
pub fn new_draft(engine: &str, project: &str) -> RuleDraft {
    let limits = Limits::default();
    RuleDraft {
        id: String::new(),
        name: String::new(),
        zone: DEFAULT_ZONE.into(),
        times: String::new(),
        days: Vec::new(),
        project: project.into(),
        prompt: String::new(),
        engine: engine.into(),
        model: String::new(),
        mode: RunMode::Plan,
        max_runs_per_day: limits.max_runs_per_day.to_string(),
        max_runs_total: String::new(),
        max_cost: String::new(),
        failure_threshold: limits.failure_threshold.to_string(),
        max_minutes: limits.max_minutes.to_string(),
        revision: None,
    }
}

fn micros_text(micros: u64) -> String {
    let text = format!("{}.{:06}", micros / 1_000_000, micros % 1_000_000);
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// Le formulaire de la dernière version d'une règle.
pub fn draft_of_rule(rule: &Rule) -> RuleDraft {
    let Some(version) = rule.latest() else { return new_draft("", "") };
    let s = &version.spec;
    RuleDraft {
        id: rule.id.clone(),
        name: s.name.clone(),
        zone: s.zone.clone(),
        times: s.calendar.times.join(", "),
        days: s.calendar.days.clone(),
        project: s.destination.project.clone(),
        prompt: s.destination.prompt.clone(),
        engine: s.destination.engine.clone(),
        model: s.destination.model.clone().unwrap_or_default(),
        mode: s.destination.mode,
        max_runs_per_day: s.limits.max_runs_per_day.to_string(),
        max_runs_total: s.limits.max_runs_total.map(|n| n.to_string()).unwrap_or_default(),
        max_cost: s.limits.max_cost_micros.map(micros_text).unwrap_or_default(),
        failure_threshold: s.limits.failure_threshold.to_string(),
        max_minutes: s.limits.max_minutes.to_string(),
        revision: Some(version.revision),
    }
}

/// Un montant en dollars (« 0,50 », « 1.25 ») en millionièmes ; vide : aucun plafond.
pub fn parse_cost(text: &str) -> Result<Option<u64>, String> {
    let text = text.trim().replace(',', ".");
    if text.is_empty() {
        return Ok(None);
    }
    let refused = || tr_format!("{text} is not an amount in dollars.", "{text} n'est pas un montant en dollars.");
    let (units, decimals) = text.split_once('.').unwrap_or((&text, ""));
    if units.is_empty() || !units.bytes().all(|b| b.is_ascii_digit()) || !decimals.bytes().all(|b| b.is_ascii_digit()) || decimals.len() > 6 {
        return Err(refused());
    }
    let units: u64 = units.parse().map_err(|_| refused())?;
    let fraction: u64 = if decimals.is_empty() { 0 } else { format!("{decimals:0<6}").parse().map_err(|_| refused())? };
    units.checked_mul(1_000_000).and_then(|u| u.checked_add(fraction)).map(Some).ok_or_else(refused)
}

fn number(text: &str, label: &str) -> Result<u32, String> {
    text.trim().parse::<u32>().map_err(|_| tr_format!("{label}: enter a whole number.", "{label} : saisis un nombre entier."))
}

/// La version saisie, validée comme le service la validera.
pub fn spec_of(d: &RuleDraft) -> Result<Spec, String> {
    let mut times = super::times_of(&d.times);
    times.sort();
    times.dedup();
    let days = if d.days.len() == WEEKDAYS.len() { Vec::new() } else { WEEKDAYS.into_iter().filter(|w| d.days.contains(w)).collect() };
    let total = d.max_runs_total.trim();
    let spec = Spec {
        name: d.name.trim().into(),
        zone: d.zone.trim().into(),
        calendar: Calendar { times, days },
        destination: Destination {
            project: d.project.trim().into(),
            prompt: d.prompt.clone(),
            engine: d.engine.trim().into(),
            model: Some(d.model.trim().to_string()).filter(|m| !m.is_empty()),
            mode: d.mode,
        },
        limits: Limits {
            max_runs_per_day: number(&d.max_runs_per_day, tr("Runs per day", "Exécutions par jour"))?,
            max_runs_total: if total.is_empty() { None } else { Some(number(total, tr("Total runs", "Exécutions au total"))?) },
            max_cost_micros: parse_cost(&d.max_cost)?,
            failure_threshold: number(&d.failure_threshold, tr("Failure threshold", "Seuil d'échecs"))?,
            max_minutes: number(&d.max_minutes, tr("Minutes per run", "Minutes par exécution"))?,
        },
    };
    core::validate(&spec)?;
    Ok(spec)
}

// ---------- textes ----------

/// « $0.04 », « 0,04 $ » ; sous un cent, « < $0.01 ».
pub fn cost_text(micros: u64) -> String {
    if micros > 0 && micros < 10_000 {
        return tr("< $0.01", "< 0,01 $").into();
    }
    let cents = (micros + 5_000) / 10_000;
    tr_format!("${}.{:02}", "{},{:02} $", cents / 100, cents % 100)
}

pub fn weekday_name(day: Weekday) -> &'static str {
    crate::zone::weekdays_long()[day as usize]
}

/// « 02:30 et 03:00, tous les jours ».
pub fn calendar_text(calendar: &Calendar) -> String {
    let mut times = calendar.times.clone();
    times.sort();
    times.dedup();
    let days: Option<Vec<String>> =
        (!calendar.days.is_empty()).then(|| WEEKDAYS.into_iter().filter(|w| calendar.days.contains(w)).map(|w| day_code(w).to_string()).collect());
    format!("{}, {}", super::list(&times), super::describe_days(days.as_deref()))
}

fn day_code(day: Weekday) -> &'static str {
    ["mon", "tue", "wed", "thu", "fri", "sat", "sun"][day as usize]
}

/// « dim. 25 oct., 02:30 » d'après la clé civile `AAAAMMJJTHHMM` (avec ou sans règle).
pub fn civil_when(key: &str) -> String {
    let civil = key.rsplit('/').next().unwrap_or(key);
    match chrono::NaiveDateTime::parse_from_str(civil, "%Y%m%dT%H%M") {
        Ok(at) => format!("{}, {}", crate::zone::short_date(at.date()), at.format("%H:%M")),
        Err(_) => civil.to_string(),
    }
}

fn omitted_note() -> &'static str {
    tr("This time does not exist (spring change): skipped and logged.", "Cette heure n'existe pas (passage à l'heure d'été) : omise et consignée.")
}

fn fold_note() -> &'static str {
    tr("This time happens twice (autumn change): only the first one runs.", "Cette heure existe deux fois (retour à l'heure d'hiver) : seule la première part.")
}

/// Une occurrence à venir et son traitement saisonnier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedLine {
    pub when: String,
    pub at_ms: i64,
    pub note: Option<String>,
}

fn planned_line(p: &Planned) -> PlannedLine {
    let note = match p.kind {
        SlotKind::Normal => None,
        SlotKind::Omitted => Some(omitted_note().to_string()),
        SlotKind::FirstOfTwo { .. } => Some(fold_note().to_string()),
    };
    PlannedLine { when: civil_when(&p.key), at_ms: p.at_ms, note }
}

/// Les `count` prochaines occurrences d'une version (simulation hors ligne, sans hôte).
pub fn next_occurrences(spec: &Spec, now: i64, count: usize) -> Result<Vec<PlannedLine>, String> {
    Ok(core::simulate(spec, now, count)?.iter().map(planned_line).collect())
}

/// Le mode d'exécution et ses droits.
pub fn mode_text(mode: RunMode) -> &'static str {
    match mode {
        RunMode::Plan => tr("Plan: reads and proposes, changes nothing", "Plan : lit et propose, ne modifie rien"),
        RunMode::Auto => tr(
            "Auto: edits without asking, in a separate Git copy; other actions wait for your approval",
            "Auto : modifie sans demander, dans une copie Git à part ; les autres actions attendent ton accord",
        ),
    }
}

/// Les bornes effectives, en une ligne.
pub fn limits_text(limits: &Limits) -> String {
    let mut parts = vec![
        tr_format!("up to {} runs a day", "{} exécutions par jour au plus", limits.max_runs_per_day),
        tr_format!("stopped after {} min of work", "arrêtée après {} min de travail", limits.max_minutes),
        tr_format!("paused after {} consecutive failures", "suspendue après {} échecs consécutifs", limits.failure_threshold),
    ];
    if let Some(n) = limits.max_runs_total {
        parts.push(tr_format!("{n} runs in total", "{n} exécutions au total"));
    }
    if let Some(c) = limits.max_cost_micros {
        parts.push(tr_format!("cost cap {}", "plafond de coût {}", cost_text(c)));
    }
    parts.join(" · ")
}

/// L'étiquette d'état.
pub fn state_tag(rule: &Rule) -> (Tone, &'static str) {
    match rule.state {
        RuleState::Draft => (Tone::Muted, tr("draft", "brouillon")),
        RuleState::Active { .. } => (Tone::Ok, tr("active", "active")),
        RuleState::Paused { .. } => (Tone::Warn, tr("paused", "suspendue")),
        RuleState::Archived { .. } => (Tone::Muted, tr("archived", "archivée")),
    }
}

/// Pourquoi une règle est suspendue.
pub fn pause_text(reason: PauseReason) -> String {
    match reason {
        PauseReason::Manual => tr("Paused.", "Suspendue.").into(),
        PauseReason::Failures { count } => {
            tr_format!("Paused after {count} consecutive failures.", "Suspendue après {count} échecs consécutifs.")
        }
        PauseReason::RunCap => tr("Paused: total run cap reached.", "Suspendue : plafond d'exécutions atteint.").into(),
        PauseReason::CostCap => tr("Paused: cost cap reached.", "Suspendue : plafond de coût atteint.").into(),
        PauseReason::Uncertain => tr(
            "Paused: a run's effect is unknown. Check its thread before enabling again.",
            "Suspendue : l'effet d'une exécution est inconnu. Vérifie son fil avant de la réactiver.",
        )
        .into(),
        PauseReason::Migrated => tr(
            "Taken over from the old Schedules screen: paused until you review and enable it.",
            "Reprise de l'ancien écran Planifications : suspendue jusqu'à ta relecture et ton activation.",
        )
        .into(),
    }
}

/// Le prochain départ d'une règle, ou pourquoi il n'y en a pas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Departure {
    pub tone: Tone,
    pub text: String,
    pub notes: Vec<String>,
}

/// Ce qui partira ensuite, avec les reports et omissions qui le précèdent (AC-40.2).
pub fn next_departure(rule: &Rule, now: i64) -> Departure {
    let departure = |tone, text: String, notes: Vec<String>| Departure { tone, text, notes };
    match rule.state {
        RuleState::Draft => departure(Tone::Muted, tr("Draft: nothing runs until you enable it.", "Brouillon : rien ne part avant ton activation.").into(), Vec::new()),
        RuleState::Archived { .. } => {
            departure(Tone::Muted, tr("Archived: no more runs. History is kept.", "Archivée : plus aucune exécution, historique gardé.").into(), Vec::new())
        }
        RuleState::Paused { reason, .. } => departure(
            Tone::Warn,
            pause_text(reason),
            vec![tr(
                "Editing keeps it paused. Enable it explicitly to resume; slots missed meanwhile won't run.",
                "La modifier la laisse suspendue. Réactive-la explicitement pour reprendre ; les créneaux passés entre-temps ne partiront pas.",
            )
            .into()],
        ),
        RuleState::Active { revision, .. } => {
            let Some(version) = rule.version(revision) else {
                return departure(Tone::Error, tr("The applied version is missing.", "La version appliquée est introuvable.").into(), Vec::new());
            };
            let mut notes = Vec::new();
            if rule.running.is_some() {
                notes.push(
                    tr(
                        "A run is still working: a slot that overlaps it is skipped, never queued.",
                        "Une exécution travaille encore : un créneau qui la chevauche est sauté, jamais mis en file.",
                    )
                    .into(),
                );
            }
            let upcoming = core::simulate(&version.spec, now, 8).unwrap_or_default();
            let mut text = tr("No upcoming slot.", "Aucun créneau à venir.").to_string();
            for p in &upcoming {
                let when = civil_when(&p.key);
                match p.kind {
                    SlotKind::Omitted => notes.push(tr_format!(
                        "{when} will be skipped: this time does not exist (spring change).",
                        "{when} sera omise : cette heure n'existe pas (passage à l'heure d'été)."
                    )),
                    kind => {
                        text = tr_format!("Next run: {when}", "Prochain départ : {when}");
                        if let SlotKind::FirstOfTwo { .. } = kind {
                            notes.push(fold_note().into());
                        }
                        break;
                    }
                }
            }
            departure(Tone::Muted, text, notes)
        }
    }
}

fn status_word(status: RunStatus) -> &'static str {
    match status {
        RunStatus::Succeeded => tr("Succeeded", "Réussie"),
        RunStatus::Failed => tr("Failed", "Échouée"),
        RunStatus::Cancelled => tr("Cancelled", "Annulée"),
    }
}

/// Ce qui a mis fin à une exécution, quand ce n'est pas son moteur.
fn end_text(reason: EndReason) -> &'static str {
    match reason {
        EndReason::TimeLimit => tr("stopped at the rule's time limit", "arrêtée à la durée maximale de la règle"),
        EndReason::StoppedByUser => tr("stopped by you", "arrêtée par toi"),
        EndReason::Interrupted => tr("the service or the session stopped during the run", "le service ou la session s'est arrêté pendant l'exécution"),
        EndReason::NotStarted => tr("the session could not start, nothing reached the engine", "la session n'a pas pu démarrer, rien n'est parti au moteur"),
    }
}

fn pending_text(n: usize) -> String {
    if n == 1 {
        tr("1 approval still waiting", "1 accord toujours en attente").into()
    } else {
        tr_format!("{n} approvals still waiting", "{n} accords toujours en attente")
    }
}

/// Une raison de saut, en clair.
pub fn skip_text(reason: SkipReason) -> &'static str {
    match reason {
        SkipReason::SpringGap => tr("Skipped: this time does not exist (spring change).", "Omise : cette heure n'existe pas (passage à l'heure d'été)."),
        SkipReason::HostDown => tr(
            "Skipped: the service was not running at that time. Missed runs are not caught up.",
            "Sautée : le service ne tournait pas à l'échéance. Les créneaux manqués ne sont pas rattrapés.",
        ),
        SkipReason::Overlap => tr("Skipped: the previous run was still working.", "Sautée : l'exécution précédente travaillait encore."),
        SkipReason::DailyCap => tr("Skipped: daily cap reached.", "Sautée : plafond quotidien atteint."),
        SkipReason::Interrupted => tr(
            "Skipped: interrupted before admission; the host confirmed nothing started.",
            "Sautée : interrompue avant l'admission ; l'hôte a confirmé que rien n'est parti.",
        ),
    }
}

/// Le traitement d'une occurrence, en une ligne, et son ton.
pub fn outcome_text(o: &Occurrence) -> (Tone, String) {
    match &o.outcome {
        Outcome::Finished { status, cost_micros, pending, reason, .. } => {
            let mut parts = vec![status_word(*status).to_string()];
            parts.extend(reason.map(|r| end_text(r).to_string()));
            if let Some(c) = cost_micros {
                parts.push(tr_format!("cost {}", "coût {}", cost_text(*c)));
            }
            if !pending.is_empty() {
                parts.push(pending_text(pending.len()));
            }
            let tone = match status {
                RunStatus::Succeeded => Tone::Ok,
                RunStatus::Failed => Tone::Error,
                RunStatus::Cancelled => Tone::Muted,
            };
            (if pending.is_empty() { tone } else { Tone::Warn }, parts.join(" · "))
        }
        Outcome::Admitted { pending, .. } if pending.is_empty() => (Tone::Muted, tr("Running", "En cours").into()),
        Outcome::Admitted { pending, .. } => (Tone::Warn, format!("{} · {}", tr("Running", "En cours"), pending_text(pending.len()))),
        Outcome::Reserved => (Tone::Warn, tr("Reserved, waiting for the host's receipt.", "Réservée, en attente du reçu de l'hôte.").into()),
        Outcome::Refused { reason } => {
            (Tone::Error, tr_format!("Refused by the host, nothing started: {reason}", "Refusée par l'hôte, rien n'est parti : {reason}"))
        }
        Outcome::Uncertain { reason } => (
            Tone::Error,
            tr_format!("Effect unknown, never retried. Check the thread: {reason}", "Effet inconnu, jamais répétée. Vérifie le fil : {reason}"),
        ),
        Outcome::Skipped { reason } => (Tone::Muted, skip_text(*reason).into()),
    }
}

/// Une ligne d'historique.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryLine {
    pub key: String,
    pub when: String,
    pub tone: Tone,
    pub text: String,
    /// La session de cette exécution, à ouvrir depuis l'historique.
    pub session: Option<String>,
}

/// L'historique d'une version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionHistory {
    pub revision: u32,
    /// « Version 2 · modifiée ».
    pub origin: String,
    pub calendar: String,
    pub lines: Vec<HistoryLine>,
}

fn origin_text(revision: u32, origin: &Origin) -> String {
    match origin {
        Origin::Created => tr_format!("Version {revision} · created", "Version {revision} · créée"),
        Origin::Edited => tr_format!("Version {revision} · edited", "Version {revision} · modifiée"),
        Origin::Migrated { legacy_id } => {
            tr_format!("Version {revision} · taken over from the old screen ({legacy_id})", "Version {revision} · reprise de l'ancien écran ({legacy_id})")
        }
    }
}

/// L'historique conservé par version, la plus récente d'abord, chaque occurrence la plus récente
/// d'abord (AC-40.3).
pub fn history_by_version(rule: &Rule, occurrences: &[Occurrence]) -> Vec<VersionHistory> {
    rule.versions
        .iter()
        .rev()
        .map(|v| {
            let mut lines: Vec<HistoryLine> = occurrences
                .iter()
                .filter(|o| o.rule == rule.id && o.revision == v.revision)
                .map(|o| {
                    let (tone, text) = outcome_text(o);
                    let session = match &o.outcome {
                        Outcome::Admitted { receipt, .. } | Outcome::Finished { receipt, .. } => Some(receipt.clone()),
                        _ => None,
                    };
                    HistoryLine { key: o.key.clone(), when: civil_when(&o.key), tone, text, session }
                })
                .collect();
            lines.reverse();
            VersionHistory { revision: v.revision, origin: origin_text(v.revision, &v.origin), calendar: calendar_text(&v.spec.calendar), lines }
        })
        .collect()
}

/// Ce que l'utilisateur accepte en réactivant une règle dont une exécution reste à vérifier.
pub fn reactivation_note(rule: &Rule) -> Option<&'static str> {
    (rule.state_reason() == Some(PauseReason::Uncertain)).then(|| {
        tr(
            "One run could not be proven: check the sessions first. It stays marked “to check”, is never sent again, and no longer holds back the next slots.",
            "Une exécution n'a pas pu être prouvée : vérifie d'abord les sessions. Elle reste « à vérifier », n'est jamais renvoyée et ne retient plus les créneaux suivants.",
        )
    })
}

/// Capacité de l'hôte US39 et garantie d'admission, présentées séparément.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapabilityLines {
    pub host: String,
    pub admission: String,
    /// Pourquoi rien ne partira, ou `None`.
    pub block: Option<String>,
}

pub fn capability_lines(capability: &HostCapability, profile: &Path, demo: bool) -> CapabilityLines {
    let host = match (capability.mode, capability.generation, capability.writer) {
        (Mode::Bound, ..) => tr("Background service: bound to the window.", "Service en arrière-plan : profil lié à la fenêtre.").to_string(),
        (Mode::Persistent, None, _) => tr("Background service: chosen but not running.", "Service en arrière-plan : choisi mais arrêté.").to_string(),
        (Mode::Persistent, Some(g), true) => tr_format!(
            "Background service: running (generation {g}), this window writes to the profile.",
            "Service en arrière-plan : actif (génération {g}), cette fenêtre écrit dans le profil."
        ),
        (Mode::Persistent, Some(g), false) => tr_format!(
            "Background service: running (generation {g}), read-only here.",
            "Service en arrière-plan : actif (génération {g}), lecture seule ici."
        ),
    };
    let admission = match &capability.admission {
        Admission::Guaranteed if demo => {
            tr("Idempotent admission: provided by the test double only. No real run starts.", "Admission idempotente : fournie par le double de test seulement. Aucune exécution réelle ne part.").to_string()
        }
        Admission::Guaranteed => tr("Idempotent admission: available.", "Admission idempotente : disponible.").to_string(),
        Admission::Unavailable(reason) => reason.clone(),
    };
    CapabilityLines { host, admission, block: core::check(capability, profile).map(|b| b.message()) }
}

/// La capacité vue depuis cette fenêtre, d'après son lien au service US39 : sans lien, le profil
/// est lié à la fenêtre ; avec lien, le propriétaire est décrit tel quel. Sert tant que le service
/// n'a pas rendu son registre ([`service_capability`]) : l'admission y est donc indisponible.
pub fn window_capability(link: Option<&inser_core::harness::service::Connection>) -> HostCapability {
    use inser_core::harness::service::{Owner, ServiceView};
    let view = ServiceView {
        incompatible: None,
        mode: Ok(if link.is_some() { Mode::Persistent } else { Mode::Bound }),
        owner: link.map_or(Owner::Absent, |c| Owner::Running { generation: c.generation, pid: 0 }),
        interrupted: None,
        uncertain: Vec::new(),
        last_failure: None,
        stopped: false,
    };
    core::Host::capability(&core::UpstreamHost::from_service(Path::new("profile"), &view, link))
}

/// La capacité rapportée par le propriétaire du service. C'est lui qui fait partir les règles : une
/// fenêtre en lecture seule ne les empêche pas, elle ne peut seulement pas les changer.
pub fn service_capability(capability: &HostCapability, window_writes: bool) -> CapabilityLines {
    let lines = capability_lines(capability, &capability.profile, false);
    let host = capability_lines(&HostCapability { writer: window_writes, ..capability.clone() }, &capability.profile, false).host;
    CapabilityLines { host, ..lines }
}

/// Les planifications de démonstration de l'ancien écran, pour la recette visuelle seulement.
pub fn demo_legacy_entries() -> Vec<ScheduleEntry> {
    let entry = |id: &str, times: &[&str], mode: &str| ScheduleEntry {
        id: id.into(),
        enabled: true,
        rule: crate::harness::ScheduleRule { times: Some(times.iter().map(|t| (*t).to_owned()).collect()), every_minutes: None, days: None },
        project: "/Users/demo/projets/atelier".into(),
        prompt: "Mets à jour le changelog à partir des commits du jour.".into(),
        engine: "claude".into(),
        instance: None,
        mode: mode.into(),
        model: None,
        effort: None,
        approval: None,
    };
    vec![entry("changelog-soir", &["19:00"], "plan"), entry("nettoyage-risque", &["23:00"], "yolo")]
}

/// Le bilan d'un réveil.
pub fn tick_text(tick: &Tick) -> String {
    if let Some(block) = &tick.blocked {
        return block.message();
    }
    let mut text = tr_format!(
        "{} started · {} skipped · {} already reserved",
        "{} partie(s) · {} sautée(s) · {} déjà réservée(s)",
        tick.admitted.len(),
        tick.skipped.len(),
        tick.duplicates
    );
    if !tick.uncertain.is_empty() {
        text.push_str(&tr_format!(" · {} to check", " · {} à vérifier", tick.uncertain.len()));
    }
    if !tick.refused.is_empty() {
        text.push_str(&tr_format!(" · {} refused", " · {} refusée(s)", tick.refused.len()));
    }
    text
}

// ---------- migration désactivée ----------

/// Une planification de l'ancien écran et sa reprise proposée, toujours suspendue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationLine {
    pub legacy_id: String,
    pub proposed_id: String,
    pub spec: Result<Spec, String>,
    pub notes: Vec<String>,
}

fn legacy_spec(entry: &ScheduleEntry, zone: &str) -> Result<Spec, String> {
    let times: Vec<String> = match (&entry.rule.times, entry.rule.every_minutes) {
        (Some(times), _) if !times.is_empty() => times.clone(),
        (_, Some(every)) if every > 0 => {
            let slots: Vec<u32> = (0..24 * 60).step_by(every as usize).collect();
            if slots.len() > core::TIMES_MAX {
                return Err(tr_format!(
                    "Every {every} min gives more than 24 times a day: choose fixed times when you take it over.",
                    "Toutes les {every} min donne plus de 24 heures par jour : choisis des heures fixes à la reprise."
                ));
            }
            slots.iter().map(|m| format!("{:02}:{:02}", m / 60, m % 60)).collect()
        }
        _ => return Err(tr("The old schedule has no time.", "L'ancienne planification n'a pas d'heure.").into()),
    };
    let days = match &entry.rule.days {
        None => Vec::new(),
        Some(days) => {
            let mut out = Vec::new();
            for day in days {
                let index = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"].iter().position(|d| d == day).ok_or_else(|| {
                    tr_format!("Unknown day {day} in the old schedule.", "Jour inconnu {day} dans l'ancienne planification.")
                })?;
                out.push(WEEKDAYS[index]);
            }
            if out.len() == WEEKDAYS.len() { Vec::new() } else { WEEKDAYS.into_iter().filter(|w| out.contains(w)).collect() }
        }
    };
    let mode = match entry.mode.as_str() {
        "plan" => RunMode::Plan,
        "auto" => RunMode::Auto,
        other => {
            return Err(tr_format!(
                "Mode {other} is not allowed for scheduled rules. Choose Plan or Auto when you take it over.",
                "Le mode {other} n'est pas permis aux règles programmées. Choisis Plan ou Auto à la reprise."
            ))
        }
    };
    let spec = Spec {
        name: entry.id.clone(),
        zone: zone.into(),
        calendar: Calendar { times, days },
        destination: Destination {
            project: entry.project.clone(),
            prompt: entry.prompt.clone(),
            engine: entry.engine.clone(),
            model: entry.model.clone().filter(|m| !m.is_empty()),
            mode,
        },
        limits: Limits::default(),
    };
    core::validate(&spec)?;
    Ok(spec)
}

/// Le bilan de migration des planifications de l'ancien écran, déjà chargées. Aucune n'est
/// activée ; `taken` : identifiants de règles déjà pris.
pub fn migration_report(entries: &[ScheduleEntry], zone: &str, taken: &[String]) -> Vec<MigrationLine> {
    let mut taken = taken.to_vec();
    entries
        .iter()
        .map(|entry| {
            let proposed_id = if core::valid_id(&entry.id) && !taken.contains(&entry.id) {
                entry.id.clone()
            } else {
                super::suggest_id(&entry.id, &taken)
            };
            taken.push(proposed_id.clone());
            let mut notes = vec![tr_format!(
                "The old schedule followed this computer's clock: check the time zone ({zone}).",
                "L'ancienne planification suivait l'horloge de la machine : vérifie le fuseau ({zone})."
            )];
            if entry.enabled {
                notes.push(tr("Enabled in the old screen: migrated paused.", "Activée dans l'ancien écran : reprise suspendue.").into());
            }
            if entry.approval.is_some() {
                notes.push(
                    tr(
                        "Proposed by an agent and approved in the old screen: review it again before enabling.",
                        "Proposée par un agent et approuvée dans l'ancien écran : relis-la avant de l'activer.",
                    )
                    .into(),
                );
            }
            if entry.instance.is_some() || entry.effort.is_some() {
                notes.push(tr("The instance and effort are not kept.", "L'instance et l'effort ne sont pas repris.").into());
            }
            MigrationLine { legacy_id: entry.id.clone(), proposed_id, spec: legacy_spec(entry, zone), notes }
        })
        .collect()
}

/// « 5 anciennes planifications : 3 peuvent être reprises… Aucune n'est activée. »
pub fn migration_summary(lines: &[MigrationLine]) -> String {
    if lines.is_empty() {
        return tr("No old schedules to take over.", "Aucune ancienne planification à reprendre.").into();
    }
    let ok = lines.iter().filter(|l| l.spec.is_ok()).count();
    tr_format!(
        "{} old schedules: {ok} can be taken over as paused rules, {} need changes. None is enabled.",
        "{} anciennes planifications : {ok} peuvent être reprises comme règles suspendues, {} demandent des changements. Aucune n'est activée.",
        lines.len(),
        lines.len() - ok
    )
}

#[cfg(test)]
mod tests;
