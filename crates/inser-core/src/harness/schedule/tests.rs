//! US40 · essais sur double strict de service, horloge contrôlée et dossier temporaire exclusif.
//! Aucun travail réel, aucune planification du système, aucun réseau.
use super::double::{DoubleHost, Fault, ManualClock};
use super::*;
use chrono::NaiveDate;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

mod upstream;

const MIN: i64 = 60_000;
const HOUR: i64 = 60 * MIN;
const DAY: i64 = 24 * HOUR;

fn utc(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> i64 {
    NaiveDate::from_ymd_opt(y, mo, d).unwrap().and_hms_opt(h, mi, 0).unwrap().and_utc().timestamp_millis()
}

fn paris() -> Zone {
    Zone::parse("Europe/Paris").unwrap()
}

/// Une heure murale de Paris, première occurrence si elle est double.
fn wall(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> i64 {
    match paris().resolve(NaiveDate::from_ymd_opt(y, mo, d).unwrap().and_hms_opt(h, mi, 0).unwrap()) {
        Resolution::Single(t) | Resolution::Fold { first_ms: t, .. } => t,
        Resolution::Gap { .. } => panic!("heure absente"),
    }
}

struct Bench {
    _tmp: tempfile::TempDir,
    dir: PathBuf,
    profile: PathBuf,
}

/// Un dossier temporaire neuf, exclusif à l'essai.
fn bench() -> Bench {
    let tmp = tempfile::tempdir().unwrap();
    let profile = tmp.path().join("profil-fictif");
    let dir = tmp.path().join("profil-fictif.service").join("schedules");
    Bench { dir, profile, _tmp: tmp }
}

fn spec(times: &[&str]) -> Spec {
    Spec {
        name: "Vérification nocturne".into(),
        zone: "Europe/Paris".into(),
        calendar: Calendar { times: times.iter().map(|s| s.to_string()).collect(), days: Vec::new() },
        destination: Destination {
            project: "/tmp/projet-fictif".into(),
            prompt: "Relis les tests en échec et résume.".into(),
            engine: "claude".into(),
            model: None,
            mode: RunMode::Plan,
        },
        limits: Limits::default(),
    }
}

fn open(b: &Bench, host: &DoubleHost, clock: &ManualClock) -> Scheduler<DoubleHost, ManualClock> {
    reopen(|| Scheduler::open(&b.dir, &b.profile, host.clone(), clock.clone(), ServiceLimits::default())).unwrap()
}

/// Réouverture après une coupure simulée. Un enfant créé par `fork` dans un autre fil du même
/// processus (moteur d'aperçu, PTY) garde une copie du verrou jusqu'à son `exec` : seul ce refus
/// « autre propriétaire » est réessayé, jusqu'à la borne commune des tests
/// ([`crate::test_wait::PATIENCE`]) ; toute autre erreur sort tout de suite.
/// Un vrai second propriétaire reste refusé (tests qui appellent `Scheduler::open` directement).
fn reopen<T>(mut open: impl FnMut() -> Result<T, String>) -> Result<T, String> {
    let deadline = std::time::Instant::now() + crate::test_wait::PATIENCE;
    loop {
        match open() {
            Err(e) if (e.contains("Another owner already writes these scheduled rules") || e.contains("Un autre propriétaire écrit déjà ces règles programmées"))
                && std::time::Instant::now() < deadline =>
            {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            other => return other,
        }
    }
}

/// US50 · le registre rend son verrou explicitement à sa fermeture ([`crate::file_lock`]) : un
/// enfant lancé par `fork` dans un autre fil, qui garde une copie du descripteur jusqu'à son `exec`,
/// n'empêche pas la réouverture ; un vrai second propriétaire reste refusé.
#[cfg(target_os = "macos")]
#[test]
fn registre_rendu_est_libre_meme_si_un_enfant_garde_une_copie_du_verrou() {
    use crate::file_lock::testing::ForkedChild;
    let b = bench();
    let owner = |e: String| e.contains("Another owner already writes these scheduled rules") || e.contains("Un autre propriétaire écrit déjà ces règles programmées");
    let first = Registry::open(&b.dir, &b.profile).unwrap();
    let child = ForkedChild::hold();
    assert!(Registry::open(&b.dir, &b.profile).err().is_some_and(owner), "verrou tenu : le second propriétaire est refusé");
    drop(first);
    let reopened = Registry::open(&b.dir, &b.profile).expect("verrou rendu, copie héritée encore ouverte");
    assert!(Registry::open(&b.dir, &b.profile).err().is_some_and(owner), "rouvert : de nouveau exclusif");
    drop(reopened);
    child.release();
}

fn outcomes(s: &Snapshot, rule: &str) -> Vec<(String, Outcome)> {
    s.occurrences.iter().filter(|o| o.rule == rule).map(|o| (o.civil.clone(), o.outcome.clone())).collect()
}

fn files_in(dir: &Path) -> usize {
    std::fs::read_dir(dir).map_or(0, |d| d.count())
}

#[test]
fn fuseau_paris_transitions_et_refus() {
    let z = paris();
    let civil = |y, mo, d, h, mi| NaiveDate::from_ymd_opt(y, mo, d).unwrap().and_hms_opt(h, mi, 0).unwrap();
    assert_eq!(z.resolve(civil(2026, 3, 29, 2, 30)), Resolution::Gap { nominal_ms: utc(2026, 3, 29, 1, 0) });
    // Le jour du saut, 02:30 omise se range avant 03:00.
    let both = simulate(&spec(&["03:00", "02:30"]), utc(2026, 3, 28, 12, 0), 2).unwrap();
    assert_eq!(both.iter().map(|p| (p.civil.as_str(), p.kind)).collect::<Vec<_>>(), [
        ("2026-03-29 02:30", SlotKind::Omitted),
        ("2026-03-29 03:00", SlotKind::Normal)
    ]);
    assert_eq!(
        z.resolve(civil(2026, 10, 25, 2, 30)),
        Resolution::Fold { first_ms: utc(2026, 10, 25, 0, 30), second_ms: utc(2026, 10, 25, 1, 30) }
    );
    assert_eq!(z.resolve(civil(2026, 12, 16, 2, 30)), Resolution::Single(utc(2026, 12, 16, 1, 30)));
    assert_eq!(z.resolve(civil(2026, 7, 1, 2, 30)), Resolution::Single(utc(2026, 7, 1, 0, 30)));
    let ny = Zone::parse("America/New_York").unwrap();
    assert!(matches!(ny.resolve(civil(2026, 3, 8, 2, 30)), Resolution::Gap { .. }));
    assert!(matches!(ny.resolve(civil(2026, 11, 1, 1, 30)), Resolution::Fold { .. }));
    assert_eq!(Zone::parse("UTC").unwrap().resolve(civil(2026, 3, 29, 2, 30)), Resolution::Single(utc(2026, 3, 29, 2, 30)));
    let refused = Zone::parse("Mars/Olympus").unwrap_err();
    assert!(refused.contains("Mars/Olympus"), "{refused}");
    assert!(Zone::parse("../etc").is_err());
}

#[test]
fn simulation_trois_prochaines_occurrences_expliquees() {
    let s = spec(&["02:30"]);
    let spring = simulate(&s, utc(2026, 3, 27, 12, 0), 3).unwrap();
    assert_eq!(
        spring.iter().map(|p| (p.civil.as_str(), p.kind)).collect::<Vec<_>>(),
        [("2026-03-28 02:30", SlotKind::Normal), ("2026-03-29 02:30", SlotKind::Omitted), ("2026-03-30 02:30", SlotKind::Normal)]
    );
    let autumn = simulate(&s, utc(2026, 10, 24, 12, 0), 3).unwrap();
    assert_eq!(autumn[0].kind, SlotKind::FirstOfTwo { second_ms: utc(2026, 10, 25, 1, 30) });
    assert_eq!(autumn[0].at_ms, utc(2026, 10, 25, 0, 30));
    assert_eq!(autumn[1].civil, "2026-10-26 02:30");
    let weekdays = Spec { calendar: Calendar { times: vec!["09:00".into()], days: vec![Weekday::Mon] }, ..spec(&[]) };
    let next = simulate(&weekdays, wall(2026, 12, 16, 10, 0), 3).unwrap();
    assert_eq!(next.iter().map(|p| p.civil.as_str()).collect::<Vec<_>>(), ["2026-12-21 09:00", "2026-12-28 09:00", "2027-01-04 09:00"]);
    // La simulation n'écrit rien et ne demande aucun hôte.
    assert!(simulate(&Spec { zone: "Nowhere/City".into(), ..spec(&["02:30"]) }, 0, 3).is_err());
}

#[test]
fn validation_droits_limites_et_bornes() {
    assert!(validate(&spec(&["02:30"])).is_ok());
    let bad = |f: fn(&mut Spec)| {
        let mut s = spec(&["02:30"]);
        f(&mut s);
        validate(&s).unwrap_err()
    };
    bad(|s| s.calendar.times.clear());
    bad(|s| s.calendar.times = vec!["25:00".into()]);
    bad(|s| s.calendar.times = vec!["2:30".into()]);
    bad(|s| s.destination.project = "relatif/projet".into());
    bad(|s| s.destination.prompt = "  ".into());
    bad(|s| s.destination.prompt = "x".repeat(16 * 1024 + 1));
    bad(|s| s.limits.failure_threshold = 0);
    bad(|s| s.limits.max_runs_per_day = 0);
    bad(|s| s.limits.max_minutes = 0);
    bad(|s| s.zone = "Europe/Atlantis".into());
    // Aucun mode sans accord n'est représentable : Yolo est refusé dès la lecture.
    assert!(serde_json::from_value::<RunMode>(serde_json::json!("yolo")).is_err());
    assert!(serde_json::from_value::<RunMode>(serde_json::json!("plan")).is_ok());
}

/// AC-40.1 : l'échéance survient interface fermée, une exécution au plus, résultat, coût, accord en attente.
#[test]
fn ac40_1_une_execution_au_plus_resultat_cout_et_accord_en_attente() {
    let b = bench();
    let clock = ManualClock::at(wall(2026, 12, 15, 18, 0));
    let host = DoubleHost::persistent(&b.profile);
    {
        let mut s = open(&b, &host, &clock);
        let rule = s.create("nuit", spec(&["02:30"])).unwrap();
        assert_eq!(rule.state, RuleState::Draft);
        // Brouillon : rien ne part.
        clock.set(wall(2026, 12, 16, 2, 30));
        assert!(s.tick().admitted.is_empty());
        clock.set(wall(2026, 12, 16, 9, 0));
        s.activate("nuit", 1).unwrap();
        assert_eq!(s.next_wake(), Some(wall(2026, 12, 17, 2, 30)));
    }
    // L'interface est fermée : seul le propriétaire du service réveille le moteur.
    clock.set(wall(2026, 12, 17, 2, 30) + 20_000);
    let key = {
        let mut s = open(&b, &host, &clock);
        let tick = s.tick();
        assert_eq!(tick.admitted.len(), 1, "{tick:?}");
        // Livraison répétée du même réveil : aucune seconde admission.
        let again = s.tick();
        assert!(again.admitted.is_empty());
        let key = tick.admitted[0].clone();
        s.observe("nuit", &key, vec!["card-7".into()]).unwrap();
        key
    };
    clock.advance(20 * MIN);
    {
        let mut s = open(&b, &host, &clock);
        assert!(s.tick().admitted.is_empty());
        s.finish("nuit", &key, RunStatus::Succeeded, Some(42_000), vec!["card-7".into()]).unwrap();
    }
    assert_eq!(host.admitted().len(), 1);
    assert_eq!(host.repeated(), 0);
    assert_eq!(host.approvals_answered(), 0, "aucune décision humaine n'est rendue par le moteur");
    let snap = read_snapshot(&b.dir, &b.profile).unwrap().unwrap();
    let history = outcomes(&snap, "nuit");
    assert_eq!(history.len(), 1);
    match &history[0].1 {
        Outcome::Finished { status, cost_micros, pending, receipt, .. } => {
            assert_eq!(*status, RunStatus::Succeeded);
            assert_eq!(*cost_micros, Some(42_000));
            assert_eq!(pending, &["card-7".to_string()]);
            assert!(!receipt.is_empty());
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(snap.rules[0].cost_micros, 42_000);
}

/// Profil lié à la fenêtre, autre profil, client consultant ou absence de garantie amont : aucun départ.
#[test]
fn aucun_depart_sur_profil_lie_ou_sans_garantie_amont() {
    let b = bench();
    let clock = ManualClock::at(wall(2026, 12, 16, 1, 0));
    let host = DoubleHost::persistent(&b.profile);
    {
        let mut s = open(&b, &host, &clock);
        s.create("nuit", spec(&["02:30"])).unwrap();
        s.activate("nuit", 1).unwrap();
    }
    let slots = b.dir.join("slots").join("nuit");
    clock.set(wall(2026, 12, 16, 2, 30));
    type Expected = fn(&Block) -> bool;
    let cases: Vec<(DoubleHost, Expected)> = vec![
        (DoubleHost::bound(&b.profile), |b| *b == Block::BoundProfile),
        (DoubleHost::persistent(&b.profile).without_owner(), |b| *b == Block::NoOwner),
        (DoubleHost::persistent(&b.profile).reader(), |b| *b == Block::NotWriter),
        (DoubleHost::persistent(Path::new("/autre/profil")), |b| *b == Block::OtherProfile),
        (DoubleHost::persistent(&b.profile).without_guarantee(), |b| matches!(b, Block::NoGuarantee(_))),
    ];
    for (other, expected) in cases {
        let mut s = reopen(|| Scheduler::open(&b.dir, &b.profile, other.clone(), clock.clone(), ServiceLimits::default())).unwrap();
        let tick = s.tick();
        assert!(tick.blocked.as_ref().is_some_and(expected), "{tick:?}");
        assert!(!tick.blocked.as_ref().unwrap().message().is_empty());
        assert!(tick.admitted.is_empty());
        drop(s);
        assert!(other.admitted().is_empty());
        assert_eq!(files_in(&slots), 0, "aucune réservation sans propriétaire capable");
    }
    // Le service US39 réel ne promet aucune admission idempotente : refus explicite.
    let view = service::ServiceView {
        incompatible: None,
        mode: Ok(service::Mode::Persistent),
        owner: service::Owner::Running { generation: 3, pid: 1 },
        interrupted: None,
        uncertain: Vec::new(),
        last_failure: None,
        stopped: false,
    };
    let connection = service::Connection { generation: 3, cursor: 0, writer: true, interrupted: false, uncertain: 0 };
    let mut upstream = UpstreamHost::from_service(&b.profile, &view, Some(&connection));
    let cap = upstream.capability();
    assert_eq!((cap.mode, cap.generation, cap.writer), (service::Mode::Persistent, Some(3), true));
    assert!(matches!(cap.admission, Admission::Unavailable(_)));
    let request = AdmissionRequest {
        key: "nuit/20261216T0230".into(),
        rule: "nuit".into(),
        revision: 1,
        civil: "2026-12-16 02:30".into(),
        at_ms: wall(2026, 12, 16, 2, 30),
        destination: spec(&["02:30"]).destination,
        max_minutes: 60,
    };
    assert!(matches!(upstream.admit(&request), Err(AdmitError::Refused(_))));
    assert_eq!(upstream.lookup("nuit/20261216T0230", 0), Lookup::Unknown);
    let bound = service::ServiceView { mode: Ok(service::Mode::Bound), owner: service::Owner::Absent, ..view };
    assert_eq!(UpstreamHost::from_service(&b.profile, &bound, None).capability().mode, service::Mode::Bound);
}

/// AC-40.2 : hôte arrêté plusieurs jours, aucun rattrapage en rafale ; chevauchement sauté.
#[test]
fn ac40_2_hote_arrete_et_chevauchement_sans_rattrapage() {
    let b = bench();
    let clock = ManualClock::at(wall(2026, 12, 1, 12, 0));
    let host = DoubleHost::persistent(&b.profile);
    {
        let mut s = open(&b, &host, &clock);
        s.create("nuit", spec(&["02:30", "03:30"])).unwrap();
        s.activate("nuit", 1).unwrap();
        clock.set(wall(2026, 12, 2, 2, 30));
        assert_eq!(s.tick().admitted.len(), 1);
        // L'essai de 02:30 tourne encore à 03:30 : créneau sauté, pas de seconde exécution.
        clock.set(wall(2026, 12, 2, 3, 30));
        let tick = s.tick();
        assert!(tick.admitted.is_empty());
        assert_eq!(tick.skipped, vec![("nuit/20261202T0330".to_string(), SkipReason::Overlap)]);
    }
    {
        let mut s = open(&b, &host, &clock);
        s.finish("nuit", "nuit/20261202T0230", RunStatus::Succeeded, None, Vec::new()).unwrap();
    }
    // Hôte arrêté du 2 au 5 décembre à 10 h.
    clock.set(wall(2026, 12, 5, 10, 0));
    {
        let mut s = open(&b, &host, &clock);
        let tick = s.tick();
        assert!(tick.admitted.is_empty(), "aucun rattrapage : {tick:?}");
        assert_eq!(tick.skipped.len(), 6);
        assert!(tick.skipped.iter().all(|(_, r)| *r == SkipReason::HostDown));
        assert_eq!(s.next_wake(), Some(wall(2026, 12, 6, 2, 30)));
    }
    assert_eq!(host.admitted().len(), 1);
}

/// Arrêt prolongé : les créneaux manqués les plus récents consignés un par un, les autres résumés,
/// aucun départ ; le moteur reprend au créneau suivant.
#[test]
fn arret_prolonge_resume_borne_sans_rafale() {
    let b = bench();
    let clock = ManualClock::at(wall(2026, 10, 1, 12, 0));
    let host = DoubleHost::persistent(&b.profile);
    let limits = ServiceLimits { missed_records: 5, ..ServiceLimits::default() };
    let mut s = reopen(|| Scheduler::open(&b.dir, &b.profile, host.clone(), clock.clone(), limits)).unwrap();
    s.create("nuit", spec(&["02:30"])).unwrap();
    s.activate("nuit", 1).unwrap();
    assert!(s.tick().admitted.is_empty());
    // Trente jours sans service, heure d'hiver comprise.
    clock.set(wall(2026, 10, 31, 12, 0));
    let tick = s.tick();
    assert!(tick.admitted.is_empty());
    assert_eq!(tick.skipped.len(), 5);
    let snap = s.snapshot();
    assert_eq!(snap.occurrences.first().map(|o| o.civil.as_str()), Some("2026-10-27 02:30"));
    assert!(snap.journal.iter().any(|j| matches!(j.event, Event::MissedSummary { count: 25, .. })), "{:?}", snap.journal);
    clock.set(wall(2026, 11, 1, 2, 30));
    assert_eq!(s.tick().admitted, ["nuit/20261101T0230"]);
    drop(s);
    assert_eq!(host.admitted().len(), 1);
}

/// Changements d'heure : omission au printemps, un seul départ à l'heure double, horloge qui recule.
#[test]
fn changements_d_heure_omission_et_heure_double() {
    let b = bench();
    let clock = ManualClock::at(utc(2026, 3, 28, 12, 0));
    let host = DoubleHost::persistent(&b.profile);
    let mut s = open(&b, &host, &clock);
    s.create("nuit", spec(&["02:30"])).unwrap();
    s.activate("nuit", 1).unwrap();
    for minute in (0..=180).step_by(5) {
        clock.set(utc(2026, 3, 29, 0, 0) + minute * MIN);
        assert!(s.tick().admitted.is_empty());
    }
    // L'horloge du poste recule de deux heures : rien n'est rejoué.
    clock.set(utc(2026, 3, 29, 1, 0));
    assert!(s.tick().admitted.is_empty());
    let snap = s.snapshot();
    assert_eq!(outcomes(&snap, "nuit"), [("2026-03-29 02:30".to_string(), Outcome::Skipped { reason: SkipReason::SpringGap })]);

    clock.set(utc(2026, 10, 24, 12, 0));
    s.pause("nuit").unwrap();
    s.activate("nuit", 1).unwrap();
    let mut admitted = Vec::new();
    for minute in 0..=180 {
        clock.set(utc(2026, 10, 25, 0, 0) + minute * MIN);
        let tick = s.tick();
        for key in tick.admitted {
            s.finish("nuit", &key, RunStatus::Succeeded, None, Vec::new()).unwrap();
            admitted.push(key);
        }
    }
    assert_eq!(admitted, ["nuit/20261025T0230"]);
    let snap = s.snapshot();
    let fold = snap.occurrences.iter().find(|o| o.key == "nuit/20261025T0230").unwrap();
    assert_eq!(fold.at_ms, utc(2026, 10, 25, 0, 30));
    assert_eq!(fold.fold_second_ms, Some(utc(2026, 10, 25, 1, 30)));
    drop(s);
    assert_eq!(host.admitted().len(), 1);
}

/// AC-40.3 : seuil d'échecs, édition sans levée de pause, réactivation explicite sans rejouer.
#[test]
fn ac40_3_echecs_pause_edition_et_reactivation_explicite() {
    let b = bench();
    let clock = ManualClock::at(wall(2026, 12, 1, 12, 0));
    let host = DoubleHost::persistent(&b.profile);
    let mut s = open(&b, &host, &clock);
    s.create("nuit", spec(&["02:30"])).unwrap();
    s.activate("nuit", 1).unwrap();
    for day in 2..=4 {
        clock.set(wall(2026, 12, day, 2, 30));
        let tick = s.tick();
        assert_eq!(tick.admitted.len(), 1, "jour {day}");
        clock.advance(10 * MIN);
        s.finish("nuit", &tick.admitted[0], RunStatus::Failed, Some(1_000), Vec::new()).unwrap();
    }
    let rule = s.rule("nuit").unwrap();
    assert_eq!(rule.state_reason(), Some(PauseReason::Failures { count: 3 }));
    // Édition : nouvelle version, la pause reste.
    clock.set(wall(2026, 12, 4, 12, 0));
    let edited = s.edit("nuit", 1, spec(&["04:00"])).unwrap();
    assert_eq!(edited.versions.len(), 2);
    assert!(matches!(edited.state, RuleState::Paused { .. }));
    assert!(s.edit("nuit", 1, spec(&["05:00"])).is_err(), "révision périmée refusée");
    clock.set(wall(2026, 12, 5, 4, 0));
    assert!(s.tick().admitted.is_empty());
    // Réactivation : il faut avoir vu la dernière version.
    clock.set(wall(2026, 12, 5, 4, 1));
    assert!(s.activate("nuit", 1).is_err());
    s.activate("nuit", 2).unwrap();
    assert!(s.tick().admitted.is_empty(), "l'échéance de 04:00 passée pendant la pause n'est pas rejouée");
    clock.set(wall(2026, 12, 6, 4, 0));
    let tick = s.tick();
    assert_eq!(tick.admitted, ["nuit/20261206T0400"]);
    let snap = s.snapshot();
    let revisions: Vec<u32> = snap.occurrences.iter().map(|o| o.revision).collect();
    assert_eq!(revisions, [1, 1, 1, 2]);
    assert_eq!(snap.rules[0].consecutive_failures, 0);
    assert!(snap.journal.iter().any(|j| matches!(j.event, Event::Edited)));
    assert!(snap.journal.iter().any(|j| matches!(j.event, Event::Paused { reason: PauseReason::Failures { count: 3 } })));
}

/// Plafonds : par jour (créneau sauté), total et coût (pause), bornes plus strictes du service.
#[test]
fn plafonds_et_bornes_plus_strictes() {
    let b = bench();
    let clock = ManualClock::at(wall(2026, 12, 1, 12, 0));
    let host = DoubleHost::persistent(&b.profile);
    let limits = ServiceLimits { failure_threshold: 2, ..ServiceLimits::default() };
    let mut s = reopen(|| Scheduler::open(&b.dir, &b.profile, host.clone(), clock.clone(), limits)).unwrap();
    let mut daily = spec(&["02:30", "03:30"]);
    daily.limits.max_runs_per_day = 1;
    daily.limits.max_cost_micros = Some(5_000);
    s.create("nuit", daily).unwrap();
    s.activate("nuit", 1).unwrap();
    clock.set(wall(2026, 12, 2, 2, 30));
    let key = s.tick().admitted.remove(0);
    s.finish("nuit", &key, RunStatus::Succeeded, Some(2_000), Vec::new()).unwrap();
    clock.set(wall(2026, 12, 2, 3, 30));
    assert_eq!(s.tick().skipped, vec![("nuit/20261202T0330".to_string(), SkipReason::DailyCap)]);
    clock.set(wall(2026, 12, 3, 2, 30));
    let key = s.tick().admitted.remove(0);
    s.finish("nuit", &key, RunStatus::Succeeded, Some(3_500), Vec::new()).unwrap();
    assert_eq!(s.rule("nuit").unwrap().state_reason(), Some(PauseReason::CostCap));

    let mut total = spec(&["06:00"]);
    total.limits.max_runs_total = Some(1);
    s.create("une-fois", total).unwrap();
    s.activate("une-fois", 1).unwrap();
    clock.set(wall(2026, 12, 3, 6, 0));
    let key = s.tick().admitted.remove(0);
    s.finish("une-fois", &key, RunStatus::Succeeded, None, Vec::new()).unwrap();
    assert_eq!(s.rule("une-fois").unwrap().state_reason(), Some(PauseReason::RunCap));

    // Seuil du service (2) plus strict que celui de la règle (3).
    s.create("fragile", spec(&["07:00"])).unwrap();
    s.activate("fragile", 1).unwrap();
    for day in 4..=5 {
        clock.set(wall(2026, 12, day, 7, 0));
        let key = s.tick().admitted.remove(0);
        s.finish("fragile", &key, RunStatus::Failed, None, Vec::new()).unwrap();
    }
    assert_eq!(s.rule("fragile").unwrap().state_reason(), Some(PauseReason::Failures { count: 2 }));
    // Le refus de l'hôte compte comme un échec sans effet.
    s.create("refus", spec(&["08:00"])).unwrap();
    s.activate("refus", 1).unwrap();
    host.fault(Fault::Refuse("projet introuvable".into()));
    clock.set(wall(2026, 12, 6, 8, 0));
    let tick = s.tick();
    assert_eq!(tick.refused, ["refus/20261206T0800"]);
    assert_eq!(s.rule("refus").unwrap().consecutive_failures, 1);
}

/// Doublons : deux écrivains, deux réservations du même créneau, une seule admission.
#[test]
fn doublons_un_seul_ecrivain_et_reservation_atomique() {
    let b = bench();
    let clock = ManualClock::at(wall(2026, 12, 1, 12, 0));
    let host = DoubleHost::persistent(&b.profile);
    let other = DoubleHost::persistent(&b.profile);
    let mut s = open(&b, &host, &clock);
    let second = Scheduler::open(&b.dir, &b.profile, other, clock.clone(), ServiceLimits::default());
    assert!(second.is_err(), "un seul écrivain par registre");
    s.create("nuit", spec(&["02:30"])).unwrap();
    s.activate("nuit", 1).unwrap();
    // Une réservation concurrente (autre processus) a pris le créneau avant ce réveil.
    let taken = Occurrence::reserved("nuit", "20261202T0230", "2026-12-02 02:30", wall(2026, 12, 2, 2, 30), 1, 9);
    assert!(s.registry().reserve(&taken).unwrap());
    assert!(!s.registry().reserve(&taken).unwrap(), "la seconde réservation du même créneau échoue");
    clock.set(wall(2026, 12, 2, 2, 30));
    let tick = s.tick();
    assert!(tick.admitted.is_empty());
    drop(s);
    assert!(host.admitted().is_empty());
}

/// Coupure entre réservation et admission, puis reçu perdu : relecture avant reprise, jamais de répétition.
#[test]
fn reprise_apres_coupure_et_recu_perdu() {
    let b = bench();
    let clock = ManualClock::at(wall(2026, 12, 1, 12, 0));
    let host = DoubleHost::persistent(&b.profile);
    {
        let mut s = open(&b, &host, &clock);
        s.create("nuit", spec(&["02:30"])).unwrap();
        s.activate("nuit", 1).unwrap();
        // Coupure juste après la réservation : aucun appel à l'hôte.
        let reserved = Occurrence::reserved("nuit", "20261202T0230", "2026-12-02 02:30", wall(2026, 12, 2, 2, 30), 1, 1);
        assert!(s.registry().reserve(&reserved).unwrap());
    }
    clock.set(wall(2026, 12, 2, 2, 31));
    {
        let mut s = open(&b, &host, &clock);
        let tick = s.tick();
        assert!(tick.admitted.is_empty());
        let occ = s.snapshot().occurrences.into_iter().find(|o| o.key == "nuit/20261202T0230").unwrap();
        assert_eq!(occ.outcome, Outcome::Skipped { reason: SkipReason::Interrupted }, "absence prouvée par l'hôte");
    }
    // Reçu perdu : l'hôte a admis, la réponse s'est perdue.
    host.fault(Fault::LoseReceipt);
    clock.set(wall(2026, 12, 3, 2, 30));
    {
        let mut s = open(&b, &host, &clock);
        let tick = s.tick();
        assert_eq!(tick.uncertain, ["nuit/20261203T0230"]);
        assert_eq!(s.rule("nuit").unwrap().state_reason(), Some(PauseReason::Uncertain));
    }
    {
        let mut s = open(&b, &host, &clock);
        s.tick();
        let occ = s.snapshot().occurrences.into_iter().find(|o| o.key == "nuit/20261203T0230").unwrap();
        assert!(matches!(occ.outcome, Outcome::Admitted { .. }), "réconcilié par relecture : {occ:?}");
    }
    // Effet inconnu et hôte incapable de prouver : reste à vérifier, bloqué.
    host.fault(Fault::Uncertain);
    host.set_lookup_unknown(true);
    {
        let mut s = open(&b, &host, &clock);
        s.finish("nuit", "nuit/20261203T0230", RunStatus::Succeeded, None, Vec::new()).unwrap();
        clock.set(wall(2026, 12, 3, 9, 0));
        s.activate("nuit", 1).unwrap();
        clock.set(wall(2026, 12, 4, 2, 30));
        assert_eq!(s.tick().uncertain, ["nuit/20261204T0230"]);
    }
    {
        let mut s = open(&b, &host, &clock);
        s.tick();
        let occ = s.snapshot().occurrences.into_iter().find(|o| o.key == "nuit/20261204T0230").unwrap();
        assert!(matches!(occ.outcome, Outcome::Uncertain { .. }));
    }
    assert_eq!(host.admitted().len(), 1);
    assert_eq!(host.repeated(), 0);
}

/// Archivage, migration désactivée, distinction des profils et droits du dossier.
#[test]
fn archivage_migration_profils_et_permissions() {
    let b = bench();
    let clock = ManualClock::at(wall(2026, 12, 1, 12, 0));
    let host = DoubleHost::persistent(&b.profile);
    {
        let mut s = open(&b, &host, &clock);
        let migrated = s.migrate("ancienne", spec(&["02:30"]), "revue-nocturne").unwrap();
        assert_eq!(migrated.state_reason(), Some(PauseReason::Migrated));
        assert!(matches!(migrated.versions[0].origin, Origin::Migrated { .. }));
        clock.set(wall(2026, 12, 2, 2, 30));
        assert!(s.tick().admitted.is_empty(), "une migration ne démarre rien");
        s.create("nuit", spec(&["03:00"])).unwrap();
        s.archive("nuit").unwrap();
        assert!(s.activate("nuit", 1).is_err());
        assert!(s.edit("nuit", 1, spec(&["04:00"])).is_err());
        assert!(s.create("nuit", spec(&["04:00"])).is_err(), "identifiant déjà pris, historique gardé");
        assert!(s.create("../x", spec(&["04:00"])).is_err());
    }
    assert!(host.admitted().is_empty());
    // Un autre profil ne lit ni n'écrit ce registre.
    assert!(read_snapshot(&b.dir, Path::new("/autre/profil")).is_err());
    let other = DoubleHost::persistent(&b.profile);
    assert!(Scheduler::open(&b.dir, Path::new("/autre/profil"), other, clock.clone(), ServiceLimits::default()).is_err());
    // Lecture sans registre : rien n'est créé.
    let fresh = bench();
    assert!(read_snapshot(&fresh.dir, &fresh.profile).unwrap().is_none());
    assert!(!fresh.dir.exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&b.dir).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0, "dossier privé");
        let rule = std::fs::metadata(b.dir.join("rules").join("nuit.json")).unwrap().permissions().mode();
        assert_eq!(rule & 0o077, 0, "fichier privé");
        std::fs::set_permissions(&b.dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(read_snapshot(&b.dir, &b.profile).is_err(), "dossier ouvert aux autres refusé");
        let again = DoubleHost::persistent(&b.profile);
        assert!(Scheduler::open(&b.dir, &b.profile, again, clock.clone(), ServiceLimits::default()).is_err());
        std::fs::set_permissions(&b.dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
}

/// La recette visuelle : semaine simulée sur double, dossier temporaire neuf supprimé ensuite.
#[test]
fn recette_visuelle_sur_double() {
    let mut console = super::double::demo().unwrap();
    let root = console.root().to_path_buf();
    assert_eq!(Console::now_ms(&console), super::double::DEMO_NOW_MS);
    let snap = Console::snapshot(&console);
    assert!(snap.unreadable.is_empty(), "{:?}", snap.unreadable);
    let approval = vec![super::double::DEMO_APPROVAL.to_string()];
    assert!(snap.occurrences.iter().any(|o| matches!(&o.outcome, Outcome::Finished { pending, .. } if *pending == approval)));
    for reason in [SkipReason::HostDown, SkipReason::Overlap] {
        assert!(snap.occurrences.iter().any(|o| o.outcome == Outcome::Skipped { reason }), "{reason:?}");
    }
    let rule = |id: &str| snap.rules.iter().find(|r| r.id == id).unwrap().clone();
    assert_eq!(rule("rapport-hebdo").state_reason(), Some(PauseReason::Failures { count: 3 }));
    assert_eq!(rule("rapport-hebdo").versions.len(), 2);
    assert_eq!(rule("revue-ancienne").state_reason(), Some(PauseReason::Migrated));
    let verif = rule("verif-nocturne");
    let next = simulate(&verif.latest().unwrap().spec, Console::now_ms(&console), 3).unwrap();
    assert_eq!(next.iter().map(|p| p.kind).collect::<Vec<_>>(), [SlotKind::Normal, SlotKind::Normal, SlotKind::Omitted]);
    let tick = console.advance(DAY).unwrap();
    assert_eq!(tick.admitted, ["verif-nocturne/20270327T0230"]);
    assert_eq!(tick.skipped, vec![("verif-nocturne/20270327T0300".to_string(), SkipReason::Overlap)]);
    assert_eq!(console.host().repeated(), 0);
    drop(console);
    std::fs::remove_dir_all(root).unwrap();
}

/// SC-040 : une semaine simulée avec changement d'heure, arrêt et doublon ; chaque occurrence expliquée,
/// jamais deux travaux pour le même créneau.
#[test]
fn sc040_semaine_simulee() {
    for (begin, stop, restart, gap_day) in [
        // Automne : heure double le dimanche 25 octobre.
        (utc(2026, 10, 21, 23, 0), utc(2026, 10, 26, 0, 0), utc(2026, 10, 27, 12, 0), None),
        // Printemps : heure absente le dimanche 29 mars.
        (utc(2026, 3, 25, 23, 0), utc(2026, 3, 30, 0, 0), utc(2026, 3, 31, 12, 0), Some("2026-03-29 02:30")),
    ] {
        let b = bench();
        let clock = ManualClock::at(begin);
        let host = DoubleHost::persistent(&b.profile);
        {
            let mut s = open(&b, &host, &clock);
            s.create("nuit", spec(&["02:30"])).unwrap();
            s.activate("nuit", 1).unwrap();
        }
        let mut sched = Some(open(&b, &host, &clock));
        let mut running: Option<(String, i64)> = None;
        let mut t = begin;
        while t <= begin + 7 * DAY {
            clock.set(t);
            if t >= stop && t < restart {
                // Hôte arrêté : le moteur ne se réveille pas ; il est rouvert au redémarrage.
                sched = None;
            } else {
                let s = sched.get_or_insert_with(|| open(&b, &host, &clock));
                let tick = s.tick();
                // Doublon : le même réveil livré une seconde fois, puis une réservation concurrente.
                assert!(s.tick().admitted.is_empty());
                if let Some(key) = tick.admitted.into_iter().next() {
                    assert!(running.is_none(), "chevauchement");
                    let (rule, civil_key) = key.split_once('/').unwrap();
                    let copy = Occurrence::reserved(rule, civil_key, "copie", t, 1, 99);
                    assert!(!s.registry().reserve(&copy).unwrap());
                    running = Some((key, t + 20 * MIN));
                }
                if let Some((key, _)) = running.clone().filter(|(_, end)| t >= *end) {
                    s.finish("nuit", &key, RunStatus::Succeeded, Some(1_000), Vec::new()).unwrap();
                    running = None;
                }
            }
            t += 15 * MIN;
        }
        assert!(running.is_none());
        let snap = sched.take().map(|s| s.snapshot()).unwrap_or_else(|| read_snapshot(&b.dir, &b.profile).unwrap().unwrap());
        let civil: Vec<&str> = snap.occurrences.iter().map(|o| o.civil.as_str()).collect();
        let unique: BTreeSet<&str> = civil.iter().copied().collect();
        assert_eq!(civil.len(), unique.len(), "une occurrence par créneau civil");
        assert_eq!(civil.len(), 7, "{civil:?}");
        for occ in &snap.occurrences {
            let explained = match &occ.outcome {
                Outcome::Finished { status: RunStatus::Succeeded, .. } => true,
                Outcome::Skipped { reason: SkipReason::HostDown } => true,
                Outcome::Skipped { reason: SkipReason::SpringGap } => Some(occ.civil.as_str()) == gap_day,
                _ => false,
            };
            assert!(explained, "{occ:?}");
            assert!(snap.journal.iter().any(|j| j.key.as_deref() == Some(occ.key.as_str())), "journal de {}", occ.key);
        }
        assert_eq!(snap.occurrences.iter().filter(|o| o.outcome == Outcome::Skipped { reason: SkipReason::HostDown }).count(), 2);
        let finished = snap.occurrences.iter().filter(|o| matches!(o.outcome, Outcome::Finished { .. })).count();
        assert_eq!(host.admitted().len(), finished);
        assert_eq!(host.repeated(), 0, "aucune seconde admission du même créneau");
    }
}
