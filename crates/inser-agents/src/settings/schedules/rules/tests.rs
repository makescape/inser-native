//! T204 · T206 : transitions d'heure, arrêt prolongé, chevauchement, plafond, édition d'une règle
//! suspendue et migration désactivée, sur hôte de test strict, horloge contrôlée et dossier
//! temporaire neuf. Aucun appel aux anciennes méthodes `harness_schedules*`.
use super::*;
use crate::harness::{ScheduleApproval, ScheduleEntry, ScheduleRule};
use inser_core::harness::schedule::{
    Admission, AdmissionRequest, AdmitError, Clock, Host, HostCapability, Lookup, Scheduler, ServiceLimits, Snapshot,
};
use inser_core::harness::service;
use inser_core::i18n::{Language, with_language};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

const MIN: i64 = 60_000;

fn utc(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> i64 {
    chrono::NaiveDate::from_ymd_opt(y, mo, d).unwrap().and_hms_opt(h, mi, 0).unwrap().and_utc().timestamp_millis()
}

/// Heure d'hiver de Paris (UTC+1).
fn winter(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> i64 {
    utc(y, mo, d, h, mi) - 60 * MIN
}

#[derive(Clone)]
struct TestClock(Rc<Cell<i64>>);

impl Clock for TestClock {
    fn now_ms(&self) -> i64 {
        self.0.get()
    }
}

/// Hôte strict : admet chaque clé une fois, compte les répétitions.
#[derive(Clone)]
struct TestHost {
    profile: PathBuf,
    admitted: Rc<RefCell<Vec<String>>>,
    repeated: Rc<Cell<usize>>,
}

impl Host for TestHost {
    fn capability(&self) -> HostCapability {
        HostCapability {
            profile: self.profile.clone(),
            mode: service::Mode::Persistent,
            generation: Some(1),
            writer: true,
            admission: Admission::Guaranteed,
        }
    }
    fn admit(&mut self, request: &AdmissionRequest) -> Result<String, AdmitError> {
        let mut admitted = self.admitted.borrow_mut();
        if admitted.contains(&request.key) {
            self.repeated.set(self.repeated.get() + 1);
        } else {
            admitted.push(request.key.clone());
        }
        Ok(format!("reçu-{}", admitted.len()))
    }
    fn lookup(&mut self, key: &str, _: i64) -> Lookup {
        if self.admitted.borrow().iter().any(|k| k == key) { Lookup::Admitted("reçu".into()) } else { Lookup::Absent }
    }
}

struct Bench {
    _tmp: tempfile::TempDir,
    clock: TestClock,
    host: TestHost,
    scheduler: Scheduler<TestHost, TestClock>,
}

fn bench(now: i64) -> Bench {
    let tmp = tempfile::tempdir().unwrap();
    let profile = std::path::absolute(tmp.path().join("profil-fictif")).unwrap();
    let dir = tmp.path().join("profil-fictif.service").join("schedules");
    let clock = TestClock(Rc::new(Cell::new(now)));
    let host = TestHost { profile: profile.clone(), admitted: Rc::default(), repeated: Rc::default() };
    let scheduler = Scheduler::open(&dir, &profile, host.clone(), clock.clone(), ServiceLimits::default()).unwrap();
    Bench { _tmp: tmp, clock, host, scheduler }
}

fn draft(times: &str) -> RuleDraft {
    RuleDraft { id: "nuit".into(), name: "Vérification nocturne".into(), times: times.into(), prompt: "Relis les tests.".into(), ..new_draft("claude", "/tmp/projet-fictif") }
}

fn spec(times: &str) -> Spec {
    spec_of(&draft(times)).unwrap()
}

fn texts(snap: &Snapshot) -> Vec<String> {
    snap.occurrences.iter().map(|o| outcome_text(o).1).collect()
}

#[test]
fn formulaire_vers_version_et_retour() {
    let d = draft("03:00, 02:30");
    let s = spec_of(&d).unwrap();
    assert_eq!(s.calendar.times, ["02:30", "03:00"]);
    assert_eq!(s.zone, DEFAULT_ZONE);
    assert_eq!(s.destination.mode, RunMode::Plan);
    assert_eq!(s.limits.failure_threshold, 3);
    assert_eq!(parse_cost(""), Ok(None));
    assert_eq!(parse_cost("0,50"), Ok(Some(500_000)));
    assert_eq!(parse_cost("1.25"), Ok(Some(1_250_000)));
    assert!(parse_cost("abc").is_err());
    assert!(spec_of(&RuleDraft { max_cost: "-1".into(), ..d.clone() }).is_err());
    assert!(spec_of(&RuleDraft { failure_threshold: "x".into(), ..d.clone() }).is_err());
    assert!(spec_of(&RuleDraft { zone: "Lune/Base".into(), ..d.clone() }).unwrap_err().contains("Lune/Base"));
    assert!(spec_of(&RuleDraft { times: "".into(), ..d.clone() }).is_err());
    assert_eq!(cost_text(42_000), "$0.04");
    with_language(Language::French, || assert_eq!(cost_text(1_250_000), "1,25 $"));
    let mut b = bench(winter(2026, 12, 1, 12, 0));
    let rule = b.scheduler.create("nuit", s.clone()).unwrap();
    let back = draft_of_rule(&rule);
    assert_eq!(spec_of(&back).unwrap(), s);
    assert_eq!(back.revision, Some(1));
}

#[test]
fn occurrences_saisonnieres_expliquees_fr_en() {
    let s = spec("02:30");
    let spring = next_occurrences(&s, utc(2026, 3, 27, 12, 0), 3).unwrap();
    assert_eq!(spring[1].when, "Sun, Mar 29, 02:30");
    assert_eq!(spring[1].note.as_deref(), Some("This time does not exist (spring change): skipped and logged."));
    assert!(spring[0].note.is_none());
    let autumn = with_language(Language::French, || next_occurrences(&s, utc(2026, 10, 24, 12, 0), 3).unwrap());
    assert_eq!(autumn[0].when, "dim. 25 oct., 02:30");
    assert_eq!(autumn[0].note.as_deref(), Some("Cette heure existe deux fois (retour à l'heure d'hiver) : seule la première part."));
    assert_eq!(calendar_text(&s.calendar), "02:30, every day");
    let weekdays = Calendar { times: vec!["09:00".into(), "13:15".into()], days: vec![Weekday::Mon, Weekday::Fri] };
    assert_eq!(calendar_text(&weekdays), "09:00 and 13:15, on Monday and Friday");
    with_language(Language::French, || assert_eq!(calendar_text(&weekdays), "09:00 et 13:15, les lundi et vendredi"));
}

/// AC-40.2 et T204 : changement d'heure, arrêt prolongé, chevauchement et plafond, chacun expliqué.
#[test]
fn transitions_arret_chevauchement_et_plafond_expliques() {
    let mut b = bench(utc(2026, 3, 27, 12, 0));
    let mut s = spec("02:30, 03:00");
    s.limits.max_runs_per_day = 1;
    b.scheduler.create("nuit", s).unwrap();
    b.scheduler.activate("nuit", 1).unwrap();
    let rule = b.scheduler.rule("nuit").unwrap();
    // Prochain départ : 02:30 du samedi, et l'omission du dimanche annoncée.
    let next = next_departure(&rule, utc(2026, 3, 27, 12, 0));
    assert!(next.text.starts_with("Next run: Sat, Mar 28, 02:30"), "{}", next.text);
    // Samedi : 02:30 part et travaille encore à 03:00.
    b.clock.0.set(utc(2026, 3, 28, 1, 30));
    let key = b.scheduler.tick().admitted.remove(0);
    b.clock.0.set(utc(2026, 3, 28, 2, 0));
    b.scheduler.tick();
    let rule = b.scheduler.rule("nuit").unwrap();
    let busy = next_departure(&rule, b.clock.now_ms());
    assert!(busy.notes.iter().any(|n| n.contains("still working")), "{busy:?}");
    assert!(busy.notes.iter().any(|n| n.contains("Mar 29, 02:30") && n.contains("skipped")), "{busy:?}");
    b.scheduler.finish("nuit", &key, RunStatus::Succeeded, Some(42_000), vec!["carte-1".into()]).unwrap();
    // Dimanche : 02:30 absente, 03:00 part (plafond d'une par jour non atteint ce jour-là).
    b.clock.0.set(utc(2026, 3, 29, 1, 0));
    let key = b.scheduler.tick().admitted.remove(0);
    assert_eq!(key, "nuit/20260329T0300");
    b.scheduler.finish("nuit", &key, RunStatus::Succeeded, None, Vec::new()).unwrap();
    // Hôte arrêté jusqu'au mercredi midi, puis plafond quotidien atteint le jeudi.
    b.clock.0.set(utc(2026, 4, 1, 10, 0));
    assert!(b.scheduler.tick().admitted.is_empty());
    b.clock.0.set(utc(2026, 4, 2, 0, 30));
    let key = b.scheduler.tick().admitted.remove(0);
    b.scheduler.finish("nuit", &key, RunStatus::Failed, None, Vec::new()).unwrap();
    b.clock.0.set(utc(2026, 4, 2, 1, 0));
    b.scheduler.tick();
    let snap = b.scheduler.snapshot();
    let lines = texts(&snap);
    assert_eq!(lines[0], "Succeeded · cost $0.04 · 1 approval still waiting");
    assert_eq!(lines[1], "Skipped: the previous run was still working.");
    assert_eq!(lines[2], "Skipped: this time does not exist (spring change).");
    assert_eq!(lines[3], "Succeeded");
    assert!(lines.iter().filter(|l| *l == "Skipped: the service was not running at that time. Missed runs are not caught up.").count() == 6, "{lines:?}");
    assert_eq!(lines[lines.len() - 2], "Failed");
    assert_eq!(lines[lines.len() - 1], "Skipped: daily cap reached.");
    with_language(Language::French, || {
        let fr = texts(&snap);
        assert_eq!(fr[0], "Réussie · coût 0,04 $ · 1 accord toujours en attente");
        assert_eq!(fr[2], "Omise : cette heure n'existe pas (passage à l'heure d'été).");
    });
    assert_eq!(b.host.repeated.get(), 0);
    assert_eq!(b.host.admitted.borrow().len(), 3);
}

/// AC-40.3 et T204 : édition d'une règle suspendue, historique conservé par version.
#[test]
fn edition_d_une_regle_suspendue_et_historique_par_version() {
    let mut b = bench(winter(2026, 12, 1, 12, 0));
    b.scheduler.create("nuit", spec("02:30")).unwrap();
    b.scheduler.activate("nuit", 1).unwrap();
    for day in 2..=4 {
        b.clock.0.set(winter(2026, 12, day, 2, 30));
        let key = b.scheduler.tick().admitted.remove(0);
        b.scheduler.finish("nuit", &key, RunStatus::Failed, Some(1_000), Vec::new()).unwrap();
    }
    b.clock.0.set(winter(2026, 12, 4, 12, 0));
    let edited = b.scheduler.edit("nuit", 1, spec("04:00")).unwrap();
    let departure = next_departure(&edited, b.clock.now_ms());
    assert_eq!(departure.tone, Tone::Warn);
    assert!(departure.text.contains("3 consecutive failures"), "{}", departure.text);
    assert!(departure.notes.iter().any(|n| n.contains("Editing keeps it paused")), "{departure:?}");
    let snap = b.scheduler.snapshot();
    let history = history_by_version(&edited, &snap.occurrences);
    assert_eq!(history.iter().map(|h| h.revision).collect::<Vec<_>>(), [2, 1]);
    assert!(history[0].lines.is_empty());
    assert_eq!(history[0].calendar, "04:00, every day");
    assert_eq!(history[1].lines.len(), 3);
    assert!(history[1].lines.iter().all(|l| l.text == "Failed · cost < $0.01"));
    assert_eq!(history[1].lines[0].when, "Fri, Dec 4, 02:30", "le plus récent d'abord");
    with_language(Language::French, || {
        let h = history_by_version(&edited, &snap.occurrences);
        assert_eq!(h[0].origin, "Version 2 · modifiée");
        assert_eq!(h[1].origin, "Version 1 · créée");
        assert!(next_departure(&edited, b.clock.now_ms()).text.contains("3 échecs consécutifs"));
    });
    // Réactivation explicite : l'échéance passée pendant la pause n'est pas rejouée.
    b.clock.0.set(winter(2026, 12, 5, 4, 1));
    let active = b.scheduler.activate("nuit", 2).unwrap();
    assert!(b.scheduler.tick().admitted.is_empty());
    assert!(next_departure(&active, b.clock.now_ms()).text.starts_with("Next run: Sun, Dec 6, 04:00"));
}

/// T206 : bilan de migration désactivée, sans ancien appel ni départ.
#[test]
fn migration_desactivee_sans_ancien_appel() {
    let legacy = |id: &str, rule: ScheduleRule, mode: &str| ScheduleEntry {
        id: id.into(),
        enabled: true,
        rule,
        project: "/Users/dev/projet".into(),
        prompt: "Relis les commits d'hier.".into(),
        engine: "codex".into(),
        instance: None,
        mode: mode.into(),
        model: Some("gpt-6.1-sol".into()),
        effort: None,
        approval: None,
    };
    let times = |t: &[&str]| ScheduleRule { times: Some(t.iter().map(|s| s.to_string()).collect()), every_minutes: None, days: Some(vec!["mon".into(), "fri".into()]) };
    let entries = vec![
        legacy("revue-nocturne", times(&["02:30"]), "auto"),
        ScheduleEntry { approval: Some(ScheduleApproval { coordinator: "desk-1".into(), common_dir: None, directory_identity: None, system: None, system_digest: None }), ..legacy("proposee", times(&["08:00"]), "plan") },
        legacy("toutes-4h", ScheduleRule { times: None, every_minutes: Some(240), days: None }, "plan"),
        legacy("toutes-15min", ScheduleRule { times: None, every_minutes: Some(15), days: None }, "plan"),
        legacy("risquee", times(&["03:00"]), "yolo"),
    ];
    let report = migration_report(&entries, "Europe/Paris", &["revue-nocturne".to_string()]);
    assert_eq!(report.len(), 5);
    assert_eq!(report[0].proposed_id, "revue-nocturne-2", "identifiant déjà pris");
    let first = report[0].spec.as_ref().unwrap();
    assert_eq!(first.destination.mode, RunMode::Auto);
    assert_eq!(first.calendar.days, [Weekday::Mon, Weekday::Fri]);
    assert!(report[0].notes.iter().any(|n| n.contains("this computer's clock")));
    assert!(report[0].notes.iter().any(|n| n.contains("migrated paused")));
    assert!(report[1].notes.iter().any(|n| n.contains("approved")));
    assert_eq!(report[2].spec.as_ref().unwrap().calendar.times, ["00:00", "04:00", "08:00", "12:00", "16:00", "20:00"]);
    assert!(report[3].spec.as_ref().unwrap_err().contains("more than 24"));
    assert!(report[4].spec.as_ref().unwrap_err().contains("yolo"));
    assert_eq!(migration_summary(&report), "5 old schedules: 3 can be taken over as paused rules, 2 need changes. None is enabled.");
    with_language(Language::French, || {
        assert_eq!(
            migration_summary(&report),
            "5 anciennes planifications : 3 peuvent être reprises comme règles suspendues, 2 demandent des changements. Aucune n'est activée."
        );
    });
    // Reprise volontaire : suspendue, rien ne part.
    let mut b = bench(winter(2026, 12, 6, 12, 0));
    for line in report.iter().filter(|l| l.spec.is_ok()) {
        let rule = b.scheduler.migrate(&line.proposed_id, line.spec.clone().unwrap(), &line.legacy_id).unwrap();
        assert!(matches!(rule.state, RuleState::Paused { .. }));
        assert!(next_departure(&rule, b.clock.now_ms()).text.contains("Taken over from the old Schedules screen"));
    }
    b.clock.0.set(winter(2026, 12, 7, 12, 0));
    assert!(b.scheduler.tick().admitted.is_empty());
    assert!(b.host.admitted.borrow().is_empty());
}

/// Capacité US39 et garantie d'admission sont présentées séparément ; refus sans contournement.
#[test]
fn capacite_et_garantie_distinctes() {
    let view = service::ServiceView {
        incompatible: None,
        mode: Ok(service::Mode::Persistent),
        owner: service::Owner::Running { generation: 4, pid: 1 },
        interrupted: None,
        uncertain: Vec::new(),
        last_failure: None,
        stopped: false,
    };
    let connection = service::Connection { generation: 4, cursor: 0, writer: true, interrupted: false, uncertain: 0 };
    let profile = Path::new("/tmp/profil-fictif");
    let upstream = inser_core::harness::schedule::UpstreamHost::from_service(profile, &view, Some(&connection));
    let lines = capability_lines(&upstream.capability(), profile, false);
    assert_eq!(lines.host, "Background service: running (generation 4), this window writes to the profile.");
    assert!(lines.admission.contains("no idempotent admission"), "{}", lines.admission);
    assert!(lines.block.as_deref().is_some_and(|b| b.contains("no idempotent admission")));
    let bound = service::ServiceView { mode: Ok(service::Mode::Bound), owner: service::Owner::Absent, ..view };
    let lines = with_language(Language::French, || {
        capability_lines(&inser_core::harness::schedule::UpstreamHost::from_service(profile, &bound, None).capability(), profile, false)
    });
    assert_eq!(lines.host, "Service en arrière-plan : profil lié à la fenêtre.");
    assert!(lines.block.as_deref().is_some_and(|b| b.contains("lié à la fenêtre")));
    let demo = TestHost { profile: profile.to_path_buf(), admitted: Rc::default(), repeated: Rc::default() };
    let lines = capability_lines(&demo.capability(), profile, true);
    assert_eq!(lines.admission, "Idempotent admission: provided by the test double only. No real run starts.");
    assert!(lines.block.is_none());
}
