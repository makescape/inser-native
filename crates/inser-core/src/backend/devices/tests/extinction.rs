//! U57-G01 (US57, 57b) : « Éteindre cet appareil », geste confirmé et exclusif. Verrou consultatif
//! par appareil, pris sans attendre avant la revalidation et tenu par la tâche du service jusqu'à
//! la fin de l'unique commande et du constat ; confirmation liée au bail et à sa génération ;
//! 60 s monotones pour toute l'opération ; `Off` constaté : réservation rendue, sinon gardée.
//! Doublures SYNTHÉTIQUES, horloges murale et monotone factices, deux services sur le même
//! journal. Processus réels : des copies de ce binaire de test, tuées pendant un arrêt, et
//! (U57-G02, Unix) un faux `simctl`, script shell lancé par le vrai `ProcessRunner`. Aucun vrai
//! `simctl`, `adb`, simulateur ni émulateur.

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt as _;

use super::super::synthetic::StopEffect;
use super::*;
use crate::test_wait::PATIENCE;

fn files(b: &Bench, platform: Platform, device: &DeviceId) -> Vec<(String, Vec<u8>)> {
    let dir = b._dir.path().join(Ledger::device_dir(platform, device));
    let mut out: Vec<_> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap()).map(|e| (e.file_name().to_string_lossy().into_owned(), std::fs::read(e.path()).unwrap())).collect();
    out.sort();
    out
}

/// Aucune entrée du journal, sur aucun appareil, ne porte de marqueur `releasing_until`.
fn no_marker_written(b: &Bench) {
    for dir in std::fs::read_dir(b._dir.path()).unwrap().map(|e| e.unwrap().path()).filter(|p| p.is_dir()) {
        for file in std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()) {
            assert!(!std::fs::read_to_string(&file).unwrap().contains("releasing_until"), "{file:?}");
        }
    }
}

fn held(b: &Bench, platform: Platform, device: &DeviceId) -> (u64, Hold) {
    match b.bench.ledger.read(platform, device) {
        Top::Held { generation, hold } => (generation, hold),
        other => panic!("attendu une réservation : {other:?}"),
    }
}

fn stop(bench: &DeviceBench, reservation: &Reservation) -> DeviceFuture<StopOutcome> {
    bench.shutdown(&reservation.lease(), StopConsent::confirmed(reservation), &UserGesture::explicit())
}

/// `Off` au premier relevé, pour l'iPad lancé par l'utilisateur et l'iPhone démarré par la
/// session : une commande chacun, la réservation rendue, le verrou aussitôt libre. L'iPad est
/// éteint aussi : la confirmation le disait, aucune provenance n'est consultée. (U57-G02 : le
/// second cas visait l'émulateur Android, qui n'est plus éteint par Inser.)
#[tokio::test]
async fn u57g01_off_constate_reservation_rendue() {
    let b = bench();
    let g = UserGesture::explicit();
    let ipad = b.bench.reserve(&alice(), Platform::Ios, &id("SIM-2")).await.unwrap();
    assert_eq!(ipad.hold.origin, StartOrigin::StartedElsewhere);
    assert_eq!(stop(&b.bench, &ipad).await, Ok(StopOutcome::Released));
    assert!(matches!(b.bench.ledger.read(Platform::Ios, &id("SIM-2")), Top::Released { by, .. } if by == alice()));
    assert_eq!((b.ios.shutdowns(), b.ios.power(&id("SIM-2"))), (1, Power::Off));
    let iphone = b.bench.reserve(&alice(), Platform::Ios, &id("SIM-1")).await.unwrap().lease();
    let booted = b.bench.boot(&iphone, &g).await.unwrap();
    assert_eq!(stop(&b.bench, &booted).await, Ok(StopOutcome::Released));
    assert_eq!((b.ios.shutdowns(), b.ios.power(&id("SIM-1"))), (2, Power::Off));
    assert_eq!(b.android.shutdowns(), 0);
    assert!(b.pace.sleeps().is_empty(), "constaté au premier relevé : aucune attente");
    // Le verrou est rendu : une autre instance réserve aussitôt.
    assert!(b.twin().reserve(&bob(), Platform::Ios, &id("SIM-2")).await.is_ok());
    no_marker_written(&b);
}

/// Deux services sur le même journal : pendant un arrêt (commande retenue), réserver, reprendre,
/// relire au retour, renouveler, démarrer, ouvrir, lire les applications, capturer, libérer et
/// éteindre une seconde fois sont refusés « en cours d'arrêt », sans relevé ni écriture, depuis
/// l'autre instance comme depuis la même.
#[tokio::test]
async fn u57g01_gestes_refuses_pendant_un_arret() {
    let b = bench();
    let g = UserGesture::explicit();
    let sim = id("SIM-2");
    let r = b.bench.reserve(&alice(), Platform::Ios, &sim).await.unwrap();
    let lease = r.lease();
    let gate = b.ios.hold_next_shutdown();
    let stopping = stop(&b.bench, &r);
    assert!(gate.wait_started(PATIENCE), "commande lancée");
    // Passé la mi-échéance : une relecture renouvellerait (écriture) si elle passait.
    b.advance(8 * MINUTE);
    let other = b.twin();
    let (calls, before) = (b.ios.calls(), files(&b, Platform::Ios, &sim));
    assert_eq!(other.reserve(&bob(), Platform::Ios, &sim).await.unwrap_err(), DeviceError::Stopping);
    assert_eq!(other.take_over_expired(&bob(), Platform::Ios, &sim, r.generation).await.unwrap_err(), DeviceError::Stopping);
    assert_eq!(other.reserve(&alice(), Platform::Ios, &sim).await.unwrap_err(), DeviceError::Stopping, "reprise par le même détenteur");
    assert_eq!(other.resume(&alice()).await, vec![Err((sim.clone(), DeviceError::Stopping))]);
    assert_eq!(other.refresh(&lease, &g).await.unwrap_err(), DeviceError::Stopping, "renouvellement");
    assert_eq!(other.boot(&lease, &g).await.unwrap_err(), DeviceError::Stopping);
    assert_eq!(other.open(&lease, OpenConsent::confirmed(&lease, &AppId::new("com.example.shop"))).await.unwrap_err(), DeviceError::Stopping);
    assert_eq!(other.apps(&lease).await.unwrap_err(), DeviceError::Stopping);
    assert_eq!(other.capture(&lease, &g).await.unwrap_err(), DeviceError::Stopping);
    assert_eq!(other.release(&lease), Err(DeviceError::Stopping));
    assert_eq!(stop(&other, &r).await, Err(DeviceError::Stopping), "un second arrêt");
    assert_eq!(b.bench.refresh(&lease, &g).await.unwrap_err(), DeviceError::Stopping, "même instance");
    assert_eq!(b.bench.release(&lease), Err(DeviceError::Stopping), "même instance");
    assert_eq!(b.ios.calls(), calls, "refusés avant tout relevé");
    assert_eq!(files(&b, Platform::Ios, &sim), before, "aucune écriture pendant l'arrêt");
    assert_eq!(DeviceError::Stopping.choices(), vec![Choice::ChooseAnother, Choice::CheckAgain, Choice::CaptureWindow, Choice::AddManually]);
    gate.open();
    assert_eq!(stopping.await, Ok(StopOutcome::Released));
    assert_eq!(b.ios.shutdowns(), 1);
    assert!(other.reserve(&bob(), Platform::Ios, &sim).await.is_ok(), "verrou rendu à la fin");
}

/// Un geste ordinaire en cours (verrou partagé tenu) : l'arrêt est refusé sans commande, avec
/// un motif distinct ; deux gestes ordinaires ne se gênent pas.
#[tokio::test]
async fn u57g01_arret_refuse_pendant_un_autre_geste() {
    let b = bench();
    let sim = id("SIM-2");
    let r = b.bench.reserve(&alice(), Platform::Ios, &sim).await.unwrap();
    let ledger = Ledger::open(b._dir.path());
    let ordinary = ledger.lock(Platform::Ios, &sim, LockMode::Shared).unwrap();
    assert!(b.twin().refresh(&r.lease(), &UserGesture::explicit()).await.is_ok(), "deux gestes ordinaires");
    assert_eq!(stop(&b.bench, &r).await, Err(DeviceError::InUse));
    assert_eq!(b.ios.shutdowns(), 0);
    drop(ordinary);
    assert_eq!(stop(&b.bench, &r).await, Ok(StopOutcome::Released));
}

/// La vue disparaît pendant une commande lente (futur abandonné) : la tâche du service continue,
/// garde le verrou jusqu'à la fin de la commande, constate, rend la réservation, puis le verrou.
#[tokio::test]
async fn u57g01_vue_disparue_verrou_garde_jusqu_a_la_fin() {
    let b = bench();
    let sim = id("SIM-2");
    let r = b.bench.reserve(&alice(), Platform::Ios, &sim).await.unwrap();
    let gate = b.ios.hold_next_shutdown();
    drop(stop(&b.bench, &r));
    assert!(gate.wait_started(PATIENCE), "commande lancée malgré l'abandon");
    let other = b.twin();
    assert_eq!(other.reserve(&bob(), Platform::Ios, &sim).await.unwrap_err(), DeviceError::Stopping);
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(other.reserve(&bob(), Platform::Ios, &sim).await.unwrap_err(), DeviceError::Stopping, "toujours tenu, commande en cours");
    assert!(matches!(b.bench.ledger.read(Platform::Ios, &sim), Top::Held { .. }));
    gate.open();
    let ledger = Ledger::open(b._dir.path());
    let finished = crate::test_wait::until(Duration::from_millis(5), || ledger.lock(Platform::Ios, &sim, LockMode::Exclusive).is_ok());
    assert!(finished, "verrou jamais rendu");
    // Rendu après l'écriture : la réservation est déjà rendue quand le verrou se libère.
    assert!(matches!(ledger.read(Platform::Ios, &sim), Top::Released { by, .. } if by == alice()));
    assert_eq!((b.ios.shutdowns(), b.ios.power(&sim)), (1, Power::Off));
    assert!(other.reserve(&bob(), Platform::Ios, &sim).await.is_ok());
}

#[cfg(unix)]
const CHILD_DIR: &str = "INSER_U57G01_CHILD_DIR";
#[cfg(unix)]
const CHILD_READY: &str = "U57G01-ARRET-EN-COURS";

#[cfg(unix)]
fn solo(dir: &std::path::Path) -> (DeviceBench, Arc<SyntheticAdapter>) {
    let ios = Arc::new(SyntheticAdapter::new(Platform::Ios));
    ios.add(SyntheticDevice::new("SIM-2", "iPad Air", "18.1", Power::Running));
    (DeviceBench::new("mac-a", vec![ios.clone() as Arc<dyn DeviceAdapter>], Ledger::open(dir), system_clock()), ios)
}

/// Le processus qui éteint meurt pendant la commande (tué), sans outil vivant (la doublure
/// retient la commande dans le processus) : le système rend le verrou, aucune échéance n'est à
/// attendre, et la réservation reste à son détenteur, relisible et libérable. L'arrêt est mené
/// par une copie réelle de ce binaire de test, tuée par `SIGKILL`. Avec un outil réel encore
/// vivant, voir `u57g02_outil_vivant_garde_le_verrou_apres_la_mort_d_inser`.
#[cfg(unix)]
#[tokio::test]
async fn u57g01_processus_tue_verrou_rendu() {
    if let Ok(dir) = std::env::var(CHILD_DIR) {
        // Côté enfant : réserver, lancer l'arrêt, commande retenue, puis attendre la fin.
        let (bench, ios) = solo(std::path::Path::new(&dir));
        let r = bench.reserve(&alice(), Platform::Ios, &id("SIM-2")).await.unwrap();
        let gate = ios.hold_next_shutdown();
        let _stopping = stop(&bench, &r);
        assert!(gate.wait_started(PATIENCE));
        // Sur sa propre ligne : libtest a déjà écrit « test … » sans retour à la ligne.
        println!("\n{CHILD_READY}");
        use std::io::Read as _;
        let _ = std::io::stdin().read(&mut [0u8; 1]);
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "backend::devices::tests::extinction::u57g01_processus_tue_verrou_rendu", "--nocapture", "--test-threads=1"])
        .env(CHILD_DIR, dir.path())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let stdout = child.stdout.take().unwrap();
    let (seen, ready) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        use std::io::BufRead as _;
        for line in std::io::BufReader::new(stdout).lines().map_while(Result::ok) {
            if line.contains(CHILD_READY) {
                let _ = seen.send(());
            }
        }
    });
    let started = ready.recv_timeout(PATIENCE);
    let (bench, _ios) = solo(dir.path());
    let sim = id("SIM-2");
    let lease = match bench.ledger.read(Platform::Ios, &sim) {
        Top::Held { hold, .. } => Lease { platform: Platform::Ios, device: sim.clone(), holder: hold.holder, lease_id: hold.lease_id },
        other => {
            let _ = child.kill();
            panic!("l'enfant n'a pas réservé : {other:?} ({started:?})")
        }
    };
    let during = (bench.reserve(&bob(), Platform::Ios, &sim).await, bench.refresh(&lease, &UserGesture::explicit()).await);
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(started.is_ok(), "arrêt jamais lancé dans l'enfant");
    assert_eq!(during.0.unwrap_err(), DeviceError::Stopping);
    assert_eq!(during.1.unwrap_err(), DeviceError::Stopping);
    // Processus tué : verrou rendu par le système, aussitôt.
    let r = bench.refresh(&lease, &UserGesture::explicit()).await.unwrap();
    assert_eq!((r.hold.holder.clone(), r.lease()), (alice(), lease.clone()), "réservation gardée à son détenteur");
    assert!(matches!(bench.reserve(&bob(), Platform::Ios, &sim).await, Err(DeviceError::HeldByOther { .. })));
    assert_eq!(bench.release(&lease), Ok(Released));
}

/// La commande d'arrêt répond avec un code nul sans éteindre : relevés jusqu'à l'échéance des
/// 60 s monotones, une seule commande, « Arrêt non confirmé », réservation gardée et renouvelée,
/// relisible et libérable. Le temps restant est transmis à chaque appel. (U57-G02 : joué sur
/// l'iPhone démarré par la session au lieu de l'émulateur Android.)
#[tokio::test]
async fn u57g01_code_zero_sans_extinction_arret_non_confirme() {
    let b = bench();
    let g = UserGesture::explicit();
    let pixel = b.bench.reserve(&alice(), Platform::Ios, &id("SIM-1")).await.unwrap().lease();
    let booted = b.bench.boot(&pixel, &g).await.unwrap();
    b.ios.next_stop_effect(StopEffect::Ignored);
    let out = stop(&b.bench, &booted).await.unwrap();
    let StopOutcome::Unconfirmed { reservation, error } = &out else { panic!("{out:?}") };
    assert_eq!((reservation.lease(), reservation.generation, reservation.power, error), (pixel.clone(), booted.generation + 1, Power::Running, &None));
    assert_eq!(b.pace.now(), STOP_BUDGET, "l'opération entière tient dans 60 s monotones");
    assert_eq!(b.ios.shutdowns(), 1, "une seule commande");
    let budgets = b.ios.budgets();
    let mut expected = vec![(Operation::List, STOP_BUDGET), (Operation::Stop, STOP_BUDGET)];
    expected.extend((0..60).map(|s| (Operation::List, STOP_BUDGET - Duration::from_secs(s))));
    assert_eq!(budgets, expected, "chaque appel reçoit le temps restant");
    let (generation, hold) = held(&b, Platform::Ios, &id("SIM-1"));
    assert_eq!((generation, hold.holder, hold.releasing_until), (booted.generation + 1, alice(), None));
    assert_eq!(out.message(), "Shutdown not confirmed. The reservation is kept: refresh the state, or release it.");
    // Relire puis libérer restent possibles ; rien n'est renvoyé à l'appareil.
    assert_eq!(b.bench.refresh(&pixel, &g).await.unwrap().power, Power::Running);
    assert_eq!(b.bench.release(&pixel), Ok(Released));
    assert_eq!(b.ios.shutdowns(), 1);
    no_marker_written(&b);
}

/// `Off` constaté après quelques relevés, alors que l'horloge murale recule d'un jour pendant
/// le constat : seul le temps monotone compte.
#[tokio::test]
async fn u57g01_recul_d_horloge_pendant_l_arret() {
    let b = bench();
    let sim = id("SIM-2");
    let r = b.bench.reserve(&alice(), Platform::Ios, &sim).await.unwrap();
    b.ios.next_stop_effect(StopEffect::Leaves(Power::Booting));
    let (ios, clock) = (b.ios.clone(), b.clock.clone());
    b.pace.on_sleep(move |now| {
        clock.fetch_sub(24 * 60 * MINUTE / 4, Ordering::SeqCst);
        if now >= Duration::from_secs(5) {
            ios.set_power(&DeviceId::new("SIM-2"), Power::Off);
        }
    });
    assert_eq!(stop(&b.bench, &r).await, Ok(StopOutcome::Released));
    assert_eq!(b.pace.sleeps().len(), 5);
    // Jamais constaté, horloge reculée à chaque relevé : fin à 60 s monotones quand même.
    let b = bench();
    let r = b.bench.reserve(&alice(), Platform::Ios, &sim).await.unwrap();
    b.ios.next_stop_effect(StopEffect::Ignored);
    let clock = b.clock.clone();
    b.pace.on_sleep(move |_| {
        clock.fetch_sub(60 * MINUTE, Ordering::SeqCst);
    });
    let out = stop(&b.bench, &r).await.unwrap();
    assert!(matches!(&out, StopOutcome::Unconfirmed { .. }), "{out:?}");
    assert_eq!(b.pace.now(), STOP_BUDGET);
    let now = b.clock.load(Ordering::SeqCst);
    assert_eq!(out.reservation().unwrap().hold.expires_at, now + RESERVATION_TTL, "renouvelée sur l'heure murale actuelle");
}

/// `Unknown` ou cible disparue après la commande : jamais un arrêt constaté. À la revalidation,
/// `Unknown` ou `Off` : aucune commande.
#[tokio::test]
async fn u57g01_unknown_ou_cible_disparue() {
    let b = bench();
    let sim = id("SIM-2");
    let r = b.bench.reserve(&alice(), Platform::Ios, &sim).await.unwrap();
    b.ios.next_stop_effect(StopEffect::Leaves(Power::Unknown));
    let out = stop(&b.bench, &r).await.unwrap();
    let StopOutcome::Unconfirmed { reservation, error: None } = &out else { panic!("{out:?}") };
    assert_eq!((reservation.lease(), reservation.power), (r.lease(), Power::Unknown));
    assert_eq!(b.ios.shutdowns(), 1);
    // Revalidation sur `Unknown` : refus, aucune commande.
    assert_eq!(stop(&b.bench, reservation).await, Err(DeviceError::Uncertain));
    assert_eq!(b.ios.shutdowns(), 1);
    assert_eq!(b.bench.release(&r.lease()), Ok(Released));
    // Cible disparue de la liste.
    let b = bench();
    let r = b.bench.reserve(&alice(), Platform::Ios, &sim).await.unwrap();
    b.ios.next_stop_effect(StopEffect::Vanishes);
    let out = stop(&b.bench, &r).await.unwrap();
    let StopOutcome::Unconfirmed { reservation, error } = &out else { panic!("{out:?}") };
    assert_eq!((reservation.lease(), error), (r.lease(), &Some(DeviceError::NotFound)));
    assert_eq!(out.message(), "Shutdown not confirmed. The reservation is kept: refresh the state, or release it. This device is no longer listed.");
    assert!(matches!(b.bench.ledger.read(Platform::Ios, &sim), Top::Held { hold, .. } if hold.holder == alice()));
    assert_eq!(b.bench.release(&r.lease()), Ok(Released));
    // Déjà éteint à la revalidation : aucune commande, réservation gardée.
    let iphone = b.bench.reserve(&alice(), Platform::Ios, &id("SIM-1")).await.unwrap();
    assert_eq!(stop(&b.bench, &iphone).await, Err(DeviceError::AlreadyOff));
    assert_eq!(b.ios.shutdowns(), 1);
    assert!(matches!(b.bench.ledger.read(Platform::Ios, &id("SIM-1")), Top::Held { .. }));
}

/// La confirmation porte le bail et sa génération : périmée par un renouvellement (autre
/// instance de la même session), forgée pour un autre appareil, ou bail perdu : aucune commande.
#[tokio::test]
async fn u57g01_confirmation_perimee_par_un_renouvellement() {
    let b = bench();
    let g = UserGesture::explicit();
    let sim = id("SIM-2");
    let shown = b.bench.reserve(&alice(), Platform::Ios, &sim).await.unwrap();
    let consent = StopConsent::confirmed(&shown);
    b.advance(8 * MINUTE);
    let renewed = b.twin().refresh(&shown.lease(), &g).await.unwrap();
    assert_eq!((renewed.lease(), renewed.generation), (shown.lease(), shown.generation + 1), "même bail, génération suivante");
    assert_eq!(b.bench.shutdown(&shown.lease(), consent, &g).await, Err(DeviceError::StaleConsent));
    assert_eq!(b.ios.shutdowns(), 0);
    // Pour un autre appareil : refus avant tout.
    let iphone = b.bench.reserve(&alice(), Platform::Ios, &id("SIM-1")).await.unwrap();
    assert_eq!(b.bench.shutdown(&renewed.lease(), StopConsent::confirmed(&iphone), &g).await, Err(DeviceError::ConsentMismatch));
    // Une nouvelle confirmation, sur la génération relue : une commande.
    assert_eq!(stop(&b.bench, &renewed).await, Ok(StopOutcome::Released));
    assert_eq!(b.ios.shutdowns(), 1);
    // Bail perdu (libéré, repris par Bob) : refus, aucune commande.
    let bobs = b.bench.reserve(&bob(), Platform::Ios, &sim).await.unwrap();
    let _ = bobs;
    assert_eq!(stop(&b.bench, &renewed).await, Err(DeviceError::Lost));
    assert_eq!(b.ios.shutdowns(), 1);
}

/// Une commande par confirmation : un arrêt non confirmé renouvelle la réservation, et la même
/// confirmation, rejouée, est périmée. Une commande en échec : un seul relevé, aucune attente.
#[tokio::test]
async fn u57g01_une_commande_par_confirmation() {
    let b = bench();
    let sim = id("SIM-2");
    let r = b.bench.reserve(&alice(), Platform::Ios, &sim).await.unwrap();
    b.ios.fail_next_shutdown(DeviceError::Failed("simctl: exit 149".into()));
    let out = stop(&b.bench, &r).await.unwrap();
    let StopOutcome::Unconfirmed { reservation, error } = &out else { panic!("{out:?}") };
    assert_eq!(error, &Some(DeviceError::Failed("simctl: exit 149".into())));
    assert_eq!((b.ios.shutdowns(), b.pace.sleeps().len()), (1, 0), "un relevé après l'échec, sans attente");
    assert_eq!(b.bench.shutdown(&r.lease(), StopConsent::confirmed(&r), &UserGesture::explicit()).await, Err(DeviceError::StaleConsent), "rejouée");
    assert_eq!(b.ios.shutdowns(), 1);
    assert_eq!(stop(&b.bench, reservation).await, Ok(StopOutcome::Released), "nouveau geste confirmé");
    assert_eq!(b.ios.shutdowns(), 2);
}

/// `Off` constaté mais `Released` non écrit (dossier du journal en lecture seule) : « Appareil
/// éteint, réservation non libérée », bail gardé et libérable ensuite.
#[cfg(unix)]
#[tokio::test]
async fn u57g01_ecriture_de_released_en_echec() {
    let b = bench();
    let sim = id("SIM-2");
    let r = b.bench.reserve(&alice(), Platform::Ios, &sim).await.unwrap();
    let dir = b._dir.path().join(Ledger::device_dir(Platform::Ios, &sim));
    let locked = dir.clone();
    b.ios.before_next_shutdown(move || std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)).unwrap());
    let out = stop(&b.bench, &r).await;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    let out = out.unwrap();
    let StopOutcome::OffKept(kept) = &out else { panic!("{out:?}") };
    assert_eq!((kept.lease(), kept.generation, kept.power), (r.lease(), r.generation, Power::Off));
    assert_eq!(b.ios.power(&sim), Power::Off);
    assert_eq!(held(&b, Platform::Ios, &sim).0, r.generation, "rien d'écrit");
    assert_eq!(out.message(), "Device shut down, reservation not released. Release it so another session can use it.");
    with_language(Language::French, || assert_eq!(out.message(), "Appareil éteint, réservation non libérée. Libère-la pour qu’une autre session puisse l’utiliser."));
    assert_eq!(b.bench.release(&r.lease()), Ok(Released));
    assert_eq!(b.ios.shutdowns(), 1);
}

/// Anciennes échéances, horloge reculée : un marqueur `releasing_until` lointain vaut au plus
/// 300 s de temps réel depuis sa première observation, un bail lointain au plus 900 s ; puis la
/// réservation d'une autre session se reprend par un geste explicite lié à sa génération. Le
/// détenteur, lui, renouvelle à mi-durée de temps réel.
#[tokio::test]
async fn u57g01_echeances_anciennes_bornees_en_temps_monotone() {
    const DAY: u64 = 24 * 60 * MINUTE;
    let b = bench();
    let sim = id("SIM-2");
    let mine = b.bench.reserve(&alice(), Platform::Ios, &sim).await.unwrap();
    // Un ancien client a écrit un marqueur, puis l'horloge a reculé d'un jour.
    let (generation, mut hold) = held(&b, Platform::Ios, &sim);
    let now = b.clock.load(Ordering::SeqCst);
    hold.releasing_until = Some(now + DAY);
    hold.expires_at = now + DAY;
    b.bench.ledger.write("mac-a", Platform::Ios, &sim, generation + 1, LedgerEvent::Held(hold)).unwrap();
    assert_eq!(b.bench.reserve(&alice(), Platform::Ios, &sim).await.unwrap_err(), DeviceError::Releasing);
    b.pace.advance(Duration::from_secs(LEGACY_MARKER_BOUND - 1));
    assert_eq!(b.bench.reserve(&alice(), Platform::Ios, &sim).await.unwrap_err(), DeviceError::Releasing);
    b.pace.advance(Duration::from_secs(1));
    let again = b.bench.reserve(&alice(), Platform::Ios, &sim).await.unwrap();
    assert_eq!((again.lease(), again.hold.releasing_until), (mine.lease(), None), "levé à 300 s, rendu au détenteur");
    // Le bail de Bob, écrit avant un recul d'horloge d'un jour, puis abandonné.
    let iphone = id("SIM-1");
    let bobs = b.bench.reserve(&bob(), Platform::Ios, &iphone).await.unwrap();
    let (generation, mut hold) = held(&b, Platform::Ios, &iphone);
    hold.expires_at = b.clock.load(Ordering::SeqCst) + DAY;
    b.bench.ledger.write("mac-a", Platform::Ios, &iphone, generation + 1, LedgerEvent::Held(hold)).unwrap();
    let other = b.twin();
    assert!(matches!(other.reserve(&alice(), Platform::Ios, &iphone).await, Err(DeviceError::HeldByOther { .. })));
    b.pace.advance(Duration::from_secs(RESERVATION_TTL - 1));
    assert!(matches!(other.reserve(&alice(), Platform::Ios, &iphone).await, Err(DeviceError::HeldByOther { .. })));
    let listed = |listing: &Listing| listing.devices.iter().find(|l| l.device.id == iphone).unwrap().availability_for(&alice());
    assert_eq!(listed(&other.list(&UserGesture::explicit()).await), Availability::HeldByOther);
    b.pace.advance(Duration::from_secs(1));
    assert_eq!(listed(&other.list(&UserGesture::explicit()).await), Availability::ExpiredOther);
    let DeviceError::ExpiredHeldByOther { generation } = other.reserve(&alice(), Platform::Ios, &iphone).await.unwrap_err() else { panic!() };
    assert!(matches!(other.take_over_expired(&alice(), Platform::Ios, &iphone, generation - 1).await, Err(DeviceError::Contended)), "liée à la génération relue");
    let taken = other.take_over_expired(&alice(), Platform::Ios, &iphone, generation).await.unwrap();
    assert_eq!(taken.hold.holder, alice());
    assert_eq!(b.bench.release(&bobs.lease()), Err(DeviceError::Lost));
    // Le détenteur renouvelle à mi-durée de temps réel, même si l'heure murale dit le contraire.
    let (generation, mut hold) = held(&b, Platform::Ios, &iphone);
    hold.expires_at = b.clock.load(Ordering::SeqCst) + DAY;
    b.bench.ledger.write("mac-a", Platform::Ios, &iphone, generation + 1, LedgerEvent::Held(hold)).unwrap();
    assert_eq!(other.refresh(&taken.lease(), &UserGesture::explicit()).await.unwrap().generation, generation + 1, "pas encore à mi-durée");
    b.pace.advance(Duration::from_secs(RESERVATION_TTL / 2));
    assert_eq!(other.refresh(&taken.lease(), &UserGesture::explicit()).await.unwrap().generation, generation + 2, "renouvelée à mi-durée de temps réel");
    no_marker_written_except_legacy(&b);
}

/// Seul l'ancien marqueur, écrit par le test comme une version antérieure, a jamais porté
/// `releasing_until` : il a été remplacé, rien ne le recopie.
fn no_marker_written_except_legacy(b: &Bench) {
    for device in [id("SIM-1"), id("SIM-2")] {
        let Top::Held { hold, .. } = b.bench.ledger.read(Platform::Ios, &device) else { panic!() };
        assert_eq!(hold.releasing_until, None);
    }
}

/// Les textes, en anglais et en français.
#[test]
fn u57g01_messages_en_anglais_et_en_francais() {
    let out = StopOutcome::Unconfirmed { reservation: Reservation { machine: "m".into(), platform: Platform::Ios, device: id("X"), generation: 2, hold: Hold::new(alice(), 1, "iPad", "18", Power::Running, StartOrigin::StartedElsewhere, 0, 1), power: Power::Running }, error: None };
    assert_eq!(StopOutcome::Released.message(), "Device shut down. Reservation released.");
    assert_eq!(DeviceError::Stopping.message(), "A shutdown tool is still running for this device. Nothing was done; check again in a moment. If this lasts, a leftover simctl process is holding the device: quit it in Activity Monitor, then check again.");
    assert_eq!(DeviceError::StaleConsent.message(), "The device or its reservation changed since you confirmed. Nothing was sent to the device; refresh the state, then decide again.");
    with_language(Language::French, || {
        assert_eq!(DeviceError::StaleConsent.message(), "L’appareil ou sa réservation a changé depuis ta confirmation. Rien n’a été envoyé à l’appareil ; relis l’état, puis décide de nouveau.")
    });
    with_language(Language::French, || {
        assert_eq!(StopOutcome::Released.message(), "Appareil éteint. Réservation rendue.");
        assert_eq!(out.message(), "Arrêt non confirmé. La réservation est gardée : relis l’état ou libère-la.");
        assert_eq!(DeviceError::Stopping.message(), "Un outil d’arrêt est encore en cours pour cet appareil. Rien n’a été fait ; vérifie de nouveau dans un instant. Si cela dure, un processus simctl resté actif garde l’appareil : quitte-le dans le Moniteur d’activité, puis vérifie de nouveau.");
        assert_eq!(DeviceError::InUse.message(), "Une autre action sur cet appareil est en cours. Il n’a pas été éteint ; réessaie dans un instant.");
        assert_eq!(DeviceError::AlreadyOff.message(), "L’appareil est déjà éteint. Rien n’a été envoyé ; la réservation est gardée.");
        assert_eq!(DeviceError::Timeout.message(), "L’outil n’a pas répondu à temps. Son effet est inconnu : rien n’est relancé et l’appareil reste tel quel.");
    });
    assert_eq!(DeviceError::Timeout.message(), "The tool didn’t answer in time. Its effect is unknown, so nothing is retried and the device is left as it is.");
}

/// U57-G02 · décision 1 : « Éteindre » n'est pas proposé pour un émulateur Android. Le service
/// refuse la demande avant tout outil (aucun relevé, aucune commande, aucune écriture, verrou non
/// pris) ; la réservation reste relisible et libérable. Réserver, démarrer, ouvrir, capturer et
/// libérer ne changent pas.
#[tokio::test]
async fn u57g02_android_refuse_avant_tout_outil() {
    let b = bench();
    let g = UserGesture::explicit();
    let pixel = id("Pixel_8_API_34");
    let lease = b.bench.reserve(&alice(), Platform::Android, &pixel).await.unwrap().lease();
    let booted = b.bench.boot(&lease, &g).await.unwrap();
    assert_eq!(booted.power, Power::Running);
    let opened = b.bench.open(&lease, OpenConsent::confirmed(&lease, &AppId::new("com.example.shop"))).await.unwrap();
    assert!(b.bench.capture(&lease, &g).await.is_ok(), "capturer ne change pas");
    let (calls, before) = (b.android.calls(), files(&b, Platform::Android, &pixel));
    assert_eq!(stop(&b.bench, &opened).await, Err(DeviceError::ShutdownNotOffered(Platform::Android)));
    assert_eq!(b.android.calls(), calls, "refusé avant tout outil, relevé compris");
    assert_eq!(b.android.shutdowns(), 0);
    assert_eq!(files(&b, Platform::Android, &pixel), before, "rien d'écrit");
    assert!(Ledger::open(b._dir.path()).lock(Platform::Android, &pixel, LockMode::Exclusive).is_ok(), "verrou jamais pris");
    assert!(!Platform::Android.can_shut_down() && Platform::Ios.can_shut_down());
    assert_eq!(DeviceError::ShutdownNotOffered(Platform::Android).choices(), Vec::<Choice>::new());
    assert_eq!(
        DeviceError::ShutdownNotOffered(Platform::Android).message(),
        "Inser doesn’t shut down Android emulators. Nothing was sent; shut it down from its own window, then refresh the state or release the reservation."
    );
    with_language(Language::French, || {
        assert_eq!(
            DeviceError::ShutdownNotOffered(Platform::Android).message(),
            "Inser n’éteint pas les émulateurs Android. Rien n’a été envoyé ; éteins-le depuis sa propre fenêtre, puis relis l’état ou libère la réservation."
        )
    });
    // Éteint depuis sa propre fenêtre : « Relire l'état » le voit, « Libérer » rend la réservation.
    b.android.set_power(&pixel, Power::Off);
    assert_eq!(b.bench.refresh(&lease, &g).await.unwrap().power, Power::Off);
    assert_eq!(b.bench.release(&lease), Ok(Released));
    assert_eq!(b.android.shutdowns(), 0);
}

/// U57-G02 · décision 3 : la confirmation porte l'UDID et le nom montrés. L'appareil renommé
/// depuis : refus sans commande ; relue, la réservation prend le nom relu, et une nouvelle
/// confirmation éteint.
#[tokio::test]
async fn u57g02_nom_change_perime_la_confirmation() {
    let b = bench();
    let g = UserGesture::explicit();
    let sim = id("SIM-2");
    let shown = b.bench.reserve(&alice(), Platform::Ios, &sim).await.unwrap();
    assert_eq!(shown.hold.device_name, "iPad Air");
    let consent = StopConsent::confirmed(&shown);
    assert_eq!((consent.device(), consent.name()), (&sim, "iPad Air"));
    b.ios.rename(&sim, "iPad Air (recette)");
    assert_eq!(b.bench.shutdown(&shown.lease(), consent, &g).await, Err(DeviceError::StaleConsent));
    assert_eq!(b.ios.shutdowns(), 0, "aucune commande");
    assert_eq!(held(&b, Platform::Ios, &sim).0, shown.generation, "rien d'écrit");
    let again = b.bench.refresh(&shown.lease(), &g).await.unwrap();
    assert_eq!((again.hold.device_name.as_str(), again.generation, again.lease()), ("iPad Air (recette)", shown.generation + 1, shown.lease()), "le nom relu est écrit");
    assert_eq!(stop(&b.bench, &again).await, Ok(StopOutcome::Released));
    assert_eq!(b.ios.shutdowns(), 1);
}

/// U57-G02 · décision 6 : l'échéance est absolue, fixée à l'appel. Elle passe pendant la commande
/// (temps monotone factice avancé de 60 s par la commande, qui éteint bien l'appareil) : aucun
/// relevé n'est lancé ensuite, l'arrêt reste « non confirmé » (`Timeout`) et la réservation est
/// gardée ; « Relire l'état » constate ensuite l'appareil éteint.
#[tokio::test]
async fn u57g02_echeance_absolue_aucun_releve_apres() {
    let b = bench();
    let sim = id("SIM-2");
    let r = b.bench.reserve(&alice(), Platform::Ios, &sim).await.unwrap();
    let pace = b.pace.clone();
    b.ios.before_next_shutdown(move || pace.advance(STOP_BUDGET));
    let out = stop(&b.bench, &r).await.unwrap();
    let StopOutcome::Unconfirmed { reservation, error } = &out else { panic!("{out:?}") };
    assert_eq!((reservation.lease(), error), (r.lease(), &Some(DeviceError::Timeout)));
    assert_eq!(b.ios.budgets(), vec![(Operation::List, STOP_BUDGET), (Operation::Stop, STOP_BUDGET)], "aucun relevé après l'échéance");
    assert_eq!((b.ios.shutdowns(), b.ios.power(&sim)), (1, Power::Off), "éteint, mais pas constaté dans le délai");
    assert!(b.pace.sleeps().is_empty());
    assert_eq!(b.bench.refresh(&r.lease(), &UserGesture::explicit()).await.unwrap().power, Power::Off);
}

/// U57-G02 · décision 4 : les deux bornes monotones partent de la première lecture de la
/// génération, ici par la liste. Après un recul d'horloge (bail et marqueur à +1 jour), la
/// reprise est possible à 900 s, sans attendre 300 s de plus pour le marqueur ; un marqueur
/// encore valable bloque la reprise jusqu'à 300 s, même si le bail est échu à l'heure murale.
#[tokio::test]
async fn u57g02_bornes_monotones_depuis_la_premiere_lecture() {
    const DAY: u64 = 24 * 60 * MINUTE;
    let listed = |listing: &Listing, device: &DeviceId| listing.devices.iter().find(|l| l.device.id == *device).unwrap().availability_for(&alice());
    // Bail et marqueur à +1 jour : reprise à 900 s.
    let b = bench();
    let iphone = id("SIM-1");
    b.bench.reserve(&bob(), Platform::Ios, &iphone).await.unwrap();
    let (generation, mut hold) = held(&b, Platform::Ios, &iphone);
    let now = b.clock.load(Ordering::SeqCst);
    (hold.expires_at, hold.releasing_until) = (now + DAY, Some(now + DAY));
    b.bench.ledger.write("mac-a", Platform::Ios, &iphone, generation + 1, LedgerEvent::Held(hold)).unwrap();
    let other = b.twin();
    assert_eq!(listed(&other.list(&UserGesture::explicit()).await, &iphone), Availability::HeldByOther, "première lecture");
    b.pace.advance(Duration::from_secs(RESERVATION_TTL - 1));
    assert!(matches!(other.reserve(&alice(), Platform::Ios, &iphone).await, Err(DeviceError::HeldByOther { .. })));
    b.pace.advance(Duration::from_secs(1));
    assert_eq!(listed(&other.list(&UserGesture::explicit()).await, &iphone), Availability::ExpiredOther);
    let taken = other.take_over_expired(&alice(), Platform::Ios, &iphone, generation + 1).await;
    assert_eq!(taken.map(|r| r.hold.holder), Ok(alice()), "repris à 900 s, pas à 1 200 s");
    // Bail échu à l'heure murale, marqueur à +1 jour : jamais avant 300 s.
    let b = bench();
    b.bench.reserve(&bob(), Platform::Ios, &iphone).await.unwrap();
    let (generation, mut hold) = held(&b, Platform::Ios, &iphone);
    let now = b.clock.load(Ordering::SeqCst);
    (hold.expires_at, hold.releasing_until) = (now - 1, Some(now + DAY));
    b.bench.ledger.write("mac-a", Platform::Ios, &iphone, generation + 1, LedgerEvent::Held(hold)).unwrap();
    let other = b.twin();
    assert_eq!(listed(&other.list(&UserGesture::explicit()).await, &iphone), Availability::ExpiredOther, "première lecture");
    b.pace.advance(Duration::from_secs(LEGACY_MARKER_BOUND - 1));
    assert_eq!(other.take_over_expired(&alice(), Platform::Ios, &iphone, generation + 1).await.unwrap_err(), DeviceError::Releasing, "299 s");
    b.pace.advance(Duration::from_secs(1));
    let taken = other.take_over_expired(&alice(), Platform::Ios, &iphone, generation + 1).await;
    assert_eq!(taken.map(|r| r.hold.holder), Ok(alice()), "300 s depuis la première lecture");
}

/// Un faux `simctl` réel (Unix) : un script shell joué par le vrai `ProcessRunner`. `list
/// devices --json` décrit un iPad allumé, éteint une fois le fichier `off` créé ; `shutdown`
/// note son numéro de processus dans `tool.pid`, puis joue `body`.
#[cfg(unix)]
mod fake_simctl {
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::time::Duration;

    use super::super::super::ios::SimctlAdapter;
    use super::super::super::tools::ProcessRunner;
    use super::super::*;

    pub const UDID: &str = "0F1E2D3C-0000-4000-8000-0000000000A2";

    const SCRIPT: &str = r#"#!/bin/sh
D='@DIR@'
case "$1" in
list)
  if [ -f "$D/off" ]; then S=Shutdown; else S=Booted; fi
  printf '{"devices":{"com.apple.CoreSimulator.SimRuntime.iOS-18-1":[{"udid":"@UDID@","name":"iPad Air","state":"%s","isAvailable":true}]}}' "$S"
  ;;
shutdown)
  echo $$ > "$D/tool.pid.tmp" && mv "$D/tool.pid.tmp" "$D/tool.pid"
  @BODY@
  ;;
esac
"#;

    /// Écrit le script dans `dir/simctl`.
    pub fn write(dir: &Path, body: &str) -> PathBuf {
        let path = dir.join("simctl");
        std::fs::write(&path, SCRIPT.replace("@DIR@", dir.to_str().unwrap()).replace("@UDID@", UDID).replace("@BODY@", body)).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    /// Le service sur le vrai `SimctlAdapter` et le vrai `ProcessRunner`, outil = le script.
    pub fn bench(dir: &Path, runtime: &tokio::runtime::Runtime) -> DeviceBench {
        bench_on(dir, ProcessRunner::new(runtime.handle().clone()))
    }

    /// [`bench`], sur l'exécuteur `runner`.
    pub fn bench_on(dir: &Path, runner: ProcessRunner) -> DeviceBench {
        let runner = Arc::new(runner);
        let ios = SimctlAdapter::new(runner, vec![dir.join("simctl")], dir.join("scratch")).supported(true);
        DeviceBench::new("mac-a", vec![Arc::new(ios) as Arc<dyn DeviceAdapter>], Ledger::open(dir.join("journal")), system_clock())
    }

    pub fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap()
    }

    /// Le numéro du processus de l'outil, une fois `shutdown` lancé.
    pub fn tool_pid(dir: &Path) -> Option<String> {
        let path = dir.join("tool.pid");
        if !crate::test_wait::until(Duration::from_millis(5), || path.exists()) {
            return None;
        }
        Some(std::fs::read_to_string(path).ok()?.trim().to_owned())
    }

    /// Le processus existe-t-il encore (zombie compris) ?
    pub fn alive(pid: &str) -> bool {
        std::process::Command::new("/bin/sh").args(["-c", &format!("kill -0 {pid} 2>/dev/null")]).status().unwrap().success()
    }
}

#[cfg(unix)]
const TOOL_CHILD_DIR: &str = "INSER_U57G02_TOOL_CHILD_DIR";
#[cfg(unix)]
const TOOL_CHILD_READY: &str = "U57G02-OUTIL-LANCE";

/// U57-G02 · décision 2 : Inser est tué (`SIGKILL`) pendant `simctl shutdown`. L'outil, un vrai
/// processus (le faux `simctl`), reçoit un duplicata du fichier verrouillé comme entrée
/// standard : le verrou reste tenu tant qu'il vit, après la mort d'Inser, puis se libère à sa
/// fin. La commande déjà transmise aboutit sans Inser (limite documentée) ; la réservation
/// reste à son détenteur, relisible et libérable. Copies réelles de ce binaire de test.
#[cfg(unix)]
#[test]
fn u57g02_outil_vivant_garde_le_verrou_apres_la_mort_d_inser() {
    if let Ok(dir) = std::env::var(TOOL_CHILD_DIR) {
        // Côté enfant (Inser) : réserver, lancer l'arrêt, attendre que l'outil tourne, puis la fin.
        let dir = std::path::PathBuf::from(dir);
        let runtime = fake_simctl::runtime();
        let bench = fake_simctl::bench(&dir, &runtime);
        let r = runtime.block_on(bench.reserve(&alice(), Platform::Ios, &id(fake_simctl::UDID))).unwrap();
        let _stopping = stop(&bench, &r);
        assert!(fake_simctl::tool_pid(&dir).is_some(), "outil lancé");
        println!("\n{TOOL_CHILD_READY}");
        use std::io::Read as _;
        let _ = std::io::stdin().read(&mut [0u8; 1]);
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    fake_simctl::write(dir.path(), r#"while [ ! -f "$D/go" ]; do sleep 0.02; done; : > "$D/off""#);
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "backend::devices::tests::extinction::u57g02_outil_vivant_garde_le_verrou_apres_la_mort_d_inser", "--nocapture", "--test-threads=1"])
        .env(TOOL_CHILD_DIR, dir.path())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let stdout = child.stdout.take().unwrap();
    let (seen, ready) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        use std::io::BufRead as _;
        for line in std::io::BufReader::new(stdout).lines().map_while(Result::ok) {
            if line.contains(TOOL_CHILD_READY) {
                let _ = seen.send(());
            }
        }
    });
    let started = ready.recv_timeout(PATIENCE);
    let pid = fake_simctl::tool_pid(dir.path());
    let runtime = fake_simctl::runtime();
    let bench = fake_simctl::bench(dir.path(), &runtime);
    let sim = id(fake_simctl::UDID);
    let lease = match bench.ledger.read(Platform::Ios, &sim) {
        Top::Held { hold, .. } => Lease { platform: Platform::Ios, device: sim.clone(), holder: hold.holder, lease_id: hold.lease_id },
        other => {
            let _ = child.kill();
            let _ = std::fs::write(dir.path().join("go"), "");
            panic!("l'enfant n'a pas réservé : {other:?} ({started:?})")
        }
    };
    let g = UserGesture::explicit();
    let during = runtime.block_on(bench.reserve(&bob(), Platform::Ios, &sim));
    child.kill().unwrap();
    child.wait().unwrap();
    // Inser est mort ; l'outil vit encore et tient le verrou par son entrée standard.
    let after_kill = runtime.block_on(bench.refresh(&lease, &g));
    std::thread::sleep(Duration::from_millis(200));
    let later = runtime.block_on(bench.refresh(&lease, &g));
    let tool_alive = pid.as_deref().is_some_and(fake_simctl::alive);
    std::fs::write(dir.path().join("go"), "").unwrap();
    // L'outil finit : le verrou se libère avec lui.
    let freed = crate::test_wait::until(Duration::from_millis(5), || runtime.block_on(bench.refresh(&lease, &g)) != Err(DeviceError::Stopping));
    let tool_gone = pid.as_deref().is_some_and(|pid| crate::test_wait::until(Duration::from_millis(5), || !fake_simctl::alive(pid)));
    assert!(started.is_ok() && pid.is_some(), "arrêt jamais lancé dans l'enfant");
    assert_eq!(during.unwrap_err(), DeviceError::Stopping);
    assert_eq!(after_kill.unwrap_err(), DeviceError::Stopping, "Inser tué, outil vivant : verrou tenu");
    assert_eq!(later.unwrap_err(), DeviceError::Stopping, "toujours tenu 200 ms plus tard");
    assert!(tool_alive, "l'outil a survécu au SIGKILL d'Inser");
    assert!(freed, "verrou jamais libéré après la fin de l'outil");
    assert!(tool_gone, "outil fini");
    // La commande transmise a abouti sans Inser : l'appareil est éteint, la réservation gardée.
    let r = runtime.block_on(bench.refresh(&lease, &g)).unwrap();
    assert_eq!((r.lease(), r.power), (lease.clone(), Power::Off));
    assert!(matches!(runtime.block_on(bench.reserve(&bob(), Platform::Ios, &sim)), Err(DeviceError::HeldByOther { .. })));
    assert_eq!(bench.release(&lease), Ok(Released));
}

/// Le délai réel laissé au faux `simctl` dans les tests de délai expiré : assez long pour que le
/// premier lancement d'un script neuf (parfois plus de 500 ms sous macOS) écrive son numéro.
#[cfg(unix)]
const TOOL_DELAY: Duration = Duration::from_secs(5);

/// U57-G02 · décisions 2 et 6 : délai expiré pendant `simctl shutdown` (temps monotone factice
/// amené à `TOOL_DELAY` de l'échéance, délai réel de l'outil). L'outil est tué, sa fin attendue, puis
/// le verrou rendu : à l'instant où le verrou se libère, l'outil n'existe plus. Une commande,
/// « Arrêt non confirmé » avec le motif `Timeout`, réservation gardée.
#[cfg(unix)]
#[test]
fn u57g02_delai_expire_outil_fini_avant_le_deverrouillage() {
    let dir = tempfile::tempdir().unwrap();
    fake_simctl::write(dir.path(), "exec sleep 30");
    let runtime = fake_simctl::runtime();
    let pace = Arc::new(FakePace::default());
    let bench = fake_simctl::bench(dir.path(), &runtime).with_pace(pace.clone());
    let sim = id(fake_simctl::UDID);
    let r = runtime.block_on(bench.reserve(&alice(), Platform::Ios, &sim)).unwrap();
    // Lectures : départ, avant le relevé, avant la commande (saut : `TOOL_DELAY` reste).
    pace.jump_on_read(3, STOP_BUDGET - TOOL_DELAY);
    let ledger = Ledger::open(dir.path().join("journal"));
    let watcher = {
        let dir = dir.path().to_path_buf();
        let sim = sim.clone();
        std::thread::spawn(move || {
            let pid = fake_simctl::tool_pid(&dir)?;
            let ledger = Ledger::open(dir.join("journal"));
            let freed = crate::test_wait::until(Duration::from_millis(1), || ledger.lock(Platform::Ios, &sim, LockMode::Exclusive).is_ok());
            Some((freed, fake_simctl::alive(&pid), pid))
        })
    };
    let started = std::time::Instant::now();
    let out = runtime.block_on(stop(&bench, &r)).unwrap();
    let elapsed = started.elapsed();
    let seen = watcher.join().unwrap();
    let StopOutcome::Unconfirmed { reservation, error } = &out else { panic!("{out:?}") };
    assert_eq!((reservation.lease(), error), (r.lease(), &Some(DeviceError::Timeout)));
    let (freed, alive_at_unlock, pid) = seen.expect("outil jamais lancé");
    assert!(freed, "verrou jamais rendu");
    assert!(!alive_at_unlock, "verrou rendu alors que l'outil vivait encore");
    assert!(!fake_simctl::alive(&pid), "outil terminé");
    assert!(elapsed < Duration::from_secs(20), "l'outil (30 s) a été tué au délai : {elapsed:?}");
    assert!(matches!(ledger.read(Platform::Ios, &sim), Top::Held { hold, .. } if hold.holder == alice()));
    assert!(!dir.path().join("off").exists());
}

/// U57-G02 · décision 2, au niveau de l'exécuteur : le duplicata du verrou passé comme entrée
/// standard le garde tenu après la fermeture du descripteur du parent (sans déverrouillage
/// explicite) ; au délai, l'outil est tué et sa fin attendue avant la réponse `Timeout`. Runtime
/// à un seul fil : une fois `block_on` rendu, rien ne récolte plus un processus orphelin, donc un
/// outil tué mais pas attendu resterait visible (zombie).
#[cfg(unix)]
#[test]
fn u57g02_executeur_entree_standard_verrouillee_puis_outil_attendu() {
    use super::super::tools::{Limits, ProcessRunner, ToolFailure, ToolRunner};
    let dir = tempfile::tempdir().unwrap();
    let script = fake_simctl::write(dir.path(), "exec sleep 30");
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let runner = ProcessRunner::new(runtime.handle().clone());
    let open = || std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(dir.path().join("x.lock")).unwrap();
    let file = open();
    file.try_lock().unwrap();
    let run = runner.run_holding(&script, &["shutdown".into(), fake_simctl::UDID.into()], Limits { timeout: TOOL_DELAY, max_stdout: 1024 }, file.try_clone().unwrap());
    let pid_file = dir.path().join("tool.pid");
    let other = open();
    let (out, pid, while_alive) = runtime.block_on(async {
        let mut task = tokio::spawn(run);
        let started = tokio::time::timeout(PATIENCE, async {
            while !pid_file.exists() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        });
        tokio::select! {
            _ = started => {}
            early = &mut task => panic!("outil jamais lancé : {early:?}"),
        }
        // Le descripteur du parent fermé sans déverrouiller : seul l'outil garde le verrou.
        drop(file);
        let while_alive = other.try_lock();
        (task.await.unwrap(), std::fs::read_to_string(&pid_file).unwrap().trim().to_owned(), while_alive)
    });
    let dead = !fake_simctl::alive(&pid);
    let after = other.try_lock();
    assert!(matches!(while_alive, Err(std::fs::TryLockError::WouldBlock)), "outil vivant : verrou tenu par son entrée standard ({while_alive:?})");
    assert_eq!(out, Err(ToolFailure::Timeout));
    assert!(dead, "réponse `Timeout` rendue avant la fin constatée de l'outil");
    assert!(after.is_ok(), "outil fini : verrou libre ({after:?})");
}

/// Une doublure qui délègue à `SyntheticAdapter`. Armée, chaque relevé attend à une barrière que
/// tous les relevés armés soient en cours : les instances ont toutes lu le journal avant qu'aucune
/// n'écrive. `on_next_list` joue une action pendant le prochain relevé (après la lecture du
/// journal par l'appelant, avant son écriture).
struct Racing {
    inner: Arc<SyntheticAdapter>,
    gates: Mutex<Vec<Arc<std::sync::Barrier>>>,
    on_list: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    on_command: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl Racing {
    fn new(inner: Arc<SyntheticAdapter>) -> Arc<Self> {
        Arc::new(Self { inner, gates: Mutex::default(), on_list: Mutex::default(), on_command: Mutex::default() })
    }

    /// Les `parties` prochains relevés s'attendent les uns les autres.
    fn arm(&self, parties: usize) {
        let barrier = Arc::new(std::sync::Barrier::new(parties));
        *self.gates.lock().unwrap() = (0..parties).map(|_| barrier.clone()).collect();
    }

    fn on_next_list(&self, action: impl FnOnce() + Send + 'static) {
        *self.on_list.lock().unwrap() = Some(Box::new(action));
    }

    /// `action` est jouée pendant la prochaine commande de démarrage ou d'ouverture, après la
    /// relecture de l'appelant et avant son écriture finale.
    fn on_next_command(&self, action: impl FnOnce() + Send + 'static) {
        *self.on_command.lock().unwrap() = Some(Box::new(action));
    }

    fn command(&self) {
        let action = self.on_command.lock().unwrap().take();
        if let Some(action) = action {
            action();
        }
    }
}

impl DeviceAdapter for Racing {
    fn platform(&self) -> Platform {
        self.inner.platform()
    }
    fn tools(&self) -> Vec<ToolStatus> {
        self.inner.tools()
    }
    fn missing_for(&self, operation: Operation) -> Option<DeviceError> {
        self.inner.missing_for(operation)
    }
    fn list(&self) -> DeviceFuture<Vec<VirtualDevice>> {
        let gate = self.gates.lock().unwrap().pop();
        if let Some(gate) = gate {
            gate.wait();
        }
        let action = self.on_list.lock().unwrap().take();
        if let Some(action) = action {
            action();
        }
        self.inner.list()
    }
    fn boot(&self, device: &DeviceId) -> DeviceFuture<()> {
        self.command();
        self.inner.boot(device)
    }
    fn apps(&self, device: &DeviceId) -> DeviceFuture<Vec<AppInfo>> {
        self.inner.apps(device)
    }
    fn app_info(&self, device: &DeviceId, app: &AppId) -> DeviceFuture<Option<AppInfo>> {
        self.inner.app_info(device, app)
    }
    fn launch(&self, device: &DeviceId, app: &AppId) -> DeviceFuture<()> {
        self.command();
        self.inner.launch(device, app)
    }
    fn screenshot(&self, device: &DeviceId) -> DeviceFuture<crate::backend::window_capture::CapturedFrame> {
        self.inner.screenshot(device)
    }
    fn shutdown(&self, device: &DeviceId) -> DeviceFuture<()> {
        self.inner.shutdown(device)
    }
}

/// Une perte jouée pendant le relevé, à partir de la génération et de la réservation relues.
type Loss = Box<dyn Fn(u64, Hold) + Send + Sync>;

/// U57-G03 · constat 2 : deux instances d'Inser du même détenteur (même bail) relisent la même
/// génération d'un simulateur renommé, et toutes deux écrivent la suivante avec le nouveau nom.
/// La perdante relit une fois le journal : c'est un renouvellement du même bail, accepté ; aucune
/// fausse perte, les deux continuent. Une perte constatée pendant le relevé (libérée, reprise
/// par le même détenteur sous un autre bail, reprise par une autre session) reste `Lost`.
#[test]
fn u57g03_renommage_vu_par_deux_instances_du_meme_detenteur() {
    let b = bench();
    let racing = Racing::new(b.ios.clone());
    let instance = || {
        let clock = b.clock.clone();
        DeviceBench::new("mac-a", vec![racing.clone() as Arc<dyn DeviceAdapter>], Ledger::open(b._dir.path()), Arc::new(move || clock.load(Ordering::SeqCst))).with_pace(b.pace.clone())
    };
    let (one, two) = (instance(), instance());
    let g = UserGesture::explicit();
    let sim = id("SIM-2");
    let r = futures::executor::block_on(one.reserve(&alice(), Platform::Ios, &sim)).unwrap();
    let lease = r.lease();
    b.ios.rename(&sim, "iPad Air (recette)");
    racing.arm(2);
    let (first, second) = std::thread::scope(|s| {
        let a = s.spawn(|| futures::executor::block_on(one.refresh(&lease, &g)));
        let c = s.spawn(|| futures::executor::block_on(two.refresh(&lease, &g)));
        (a.join().unwrap(), c.join().unwrap())
    });
    for (n, got) in [first, second].into_iter().enumerate() {
        let got = got.unwrap_or_else(|e| panic!("instance {n} : fausse perte ({e:?}), le bail est toujours valide"));
        assert_eq!((got.lease(), got.generation, got.hold.device_name.as_str(), got.power), (lease.clone(), r.generation + 1, "iPad Air (recette)", Power::Running), "instance {n}");
    }
    let (generation, hold) = held(&b, Platform::Ios, &sim);
    assert_eq!((generation, hold.holder.clone(), hold.lease_id, hold.device_name.as_str()), (r.generation + 1, alice(), lease.lease_id, "iPad Air (recette)"));
    // Les deux continuent : relire, puis la question d'« Éteindre » porte le nouveau nom.
    assert_eq!(futures::executor::block_on(two.refresh(&lease, &g)).map(|x| x.hold.device_name), Ok("iPad Air (recette)".to_owned()));
    let shown = futures::executor::block_on(one.refresh(&lease, &g)).unwrap();
    assert_eq!(StopConsent::confirmed(&shown).name(), "iPad Air (recette)");
    // Pertes constatées pendant le relevé de `one`, alors qu'il écrirait un renommage : `Lost`.
    let ledger = Ledger::open(b._dir.path());
    let losses: Vec<(&str, Loss)> = vec![
        ("libérée par l'autre instance", {
            let two = two.clone();
            let lease = lease.clone();
            Box::new(move |_, _| assert_eq!(two.release(&lease), Ok(Released)))
        }),
        ("même détenteur, autre bail", {
            let ledger = ledger.clone();
            Box::new(move |generation, hold| ledger.write("mac-a", Platform::Ios, &id("SIM-2"), generation + 1, LedgerEvent::Held(Hold { lease_id: generation + 1, ..hold })).unwrap())
        }),
        ("autre session", {
            let ledger = ledger.clone();
            Box::new(move |generation, hold| ledger.write("mac-a", Platform::Ios, &id("SIM-2"), generation + 1, LedgerEvent::Held(Hold { holder: bob(), lease_id: generation + 1, ..hold })).unwrap())
        }),
    ];
    for (n, (what, lose)) in losses.into_iter().enumerate() {
        let mine = futures::executor::block_on(one.reserve(&alice(), Platform::Ios, &sim)).unwrap_or_else(|e| panic!("{what} : {e:?}"));
        let lease = mine.lease();
        b.ios.rename(&sim, &format!("iPad Air ({n})"));
        let (generation, hold) = held(&b, Platform::Ios, &sim);
        racing.on_next_list(move || lose(generation, hold));
        assert_eq!(futures::executor::block_on(one.refresh(&lease, &g)), Err(DeviceError::Lost), "{what}");
        // Rendu libre pour le cas suivant.
        match ledger.read(Platform::Ios, &sim) {
            Top::Held { generation, hold } => ledger.write("mac-a", Platform::Ios, &sim, generation + 1, LedgerEvent::Released { by: hold.holder, at: 0 }).unwrap(),
            Top::Released { .. } => {}
            other => panic!("{what} : {other:?}"),
        }
    }
}

/// U57-G04 · point 2 : pendant le démarrage ou l'ouverture menés par une instance (`one`), une
/// autre instance du même détenteur (`two`) relit le simulateur renommé et publie la génération
/// suivante. L'écriture finale de `one` perd la course : le journal est relu une fois, c'est un
/// renouvellement du même bail, le changement (origine, application) est écrit par-dessus, avec
/// le nom relu par `two`. Aucune fausse perte, et la commande n'est jamais rejouée. Une perte
/// constatée à cette relecture (autre session) reste `Lost`, toujours sans seconde commande.
#[test]
fn u57g04_conflit_a_la_fin_d_un_demarrage_ou_d_une_ouverture() {
    let b = bench();
    let racing = Racing::new(b.ios.clone());
    let instance = || {
        let clock = b.clock.clone();
        DeviceBench::new("mac-a", vec![racing.clone() as Arc<dyn DeviceAdapter>], Ledger::open(b._dir.path()), Arc::new(move || clock.load(Ordering::SeqCst))).with_pace(b.pace.clone())
    };
    let (one, two) = (Arc::new(instance()), Arc::new(instance()));
    let g = UserGesture::explicit();
    let shop = AppId::new("com.example.shop");
    // Pendant la commande : `two` relit l'appareil renommé et écrit N+1 (un vrai renouvellement).
    let renamed_by_two = |lease: Lease, sim: DeviceId, name: &'static str| {
        let (two, ios) = (two.clone(), b.ios.clone());
        move || {
            ios.rename(&sim, name);
            let got = std::thread::spawn(move || futures::executor::block_on(two.refresh(&lease, &UserGesture::explicit()))).join().unwrap();
            assert_eq!(got.map(|r| r.hold.device_name), Ok(name.to_owned()));
        }
    };
    // Démarrage.
    let sim = id("SIM-1");
    let r = futures::executor::block_on(one.reserve(&alice(), Platform::Ios, &sim)).unwrap();
    let lease = r.lease();
    racing.on_next_command(renamed_by_two(lease.clone(), sim.clone(), "iPhone 15 (recette)"));
    let booted = futures::executor::block_on(one.boot(&lease, &g)).unwrap_or_else(|e| panic!("démarrage : fausse perte ({e:?})"));
    assert_eq!(b.ios.boots(), 1, "démarrage jamais rejoué");
    assert_eq!(
        (booted.lease(), booted.generation, booted.hold.origin, booted.hold.device_name.as_str(), booted.power),
        (lease.clone(), r.generation + 2, StartOrigin::ThisSession, "iPhone 15 (recette)", Power::Running)
    );
    let (generation, hold) = held(&b, Platform::Ios, &sim);
    assert_eq!((generation, hold.lease_id, hold.origin, hold.device_name.as_str()), (r.generation + 2, lease.lease_id, StartOrigin::ThisSession, "iPhone 15 (recette)"));
    // Ouverture, sur l'appareil maintenant allumé.
    racing.on_next_command(renamed_by_two(lease.clone(), sim.clone(), "iPhone 15 (ouverture)"));
    let opened = futures::executor::block_on(one.open(&lease, OpenConsent::confirmed(&lease, &shop))).unwrap_or_else(|e| panic!("ouverture : fausse perte ({e:?})"));
    assert_eq!(b.ios.launches_of(&sim), 1, "ouverture jamais rejouée");
    // Une écriture concurrente a pu être une ouverture : l'application n'est pas retenue (U57-G05).
    assert_eq!((opened.generation, opened.hold.app.clone(), opened.hold.origin, opened.hold.device_name.as_str()), (generation + 2, None, StartOrigin::ThisSession, "iPhone 15 (ouverture)"));
    let (_, hold) = held(&b, Platform::Ios, &sim);
    assert_eq!((hold.app, hold.lease_id), (None, lease.lease_id));
    // Perte constatée à la relecture : reprise par une autre session pendant l'ouverture.
    let ledger = Ledger::open(b._dir.path());
    racing.on_next_command({
        let sim = sim.clone();
        move || {
            let Top::Held { generation, hold } = ledger.read(Platform::Ios, &sim) else { panic!("attendu une réservation") };
            ledger.write("mac-a", Platform::Ios, &sim, generation + 1, LedgerEvent::Held(Hold { holder: bob(), lease_id: generation + 1, ..hold })).unwrap();
        }
    });
    assert_eq!(futures::executor::block_on(one.open(&lease, OpenConsent::confirmed(&lease, &shop))), Err(DeviceError::Lost));
    assert_eq!(b.ios.launches_of(&sim), 2, "une seule commande pour ce geste");
    assert_eq!(held(&b, Platform::Ios, &sim).1.holder, bob());
}

/// Revue RU57G-R04 : deux instances du même bail ouvrent deux applications en même temps. La
/// dernière à conclure ne sait pas laquelle est à l'écran : aucune n'est retenue, et la capture
/// demande d'en ouvrir une. Une seule ouverture ensuite rétablit tout.
#[test]
fn u57g05_deux_ouvertures_concurrentes_aucune_fausse_provenance() {
    let b = bench();
    let racing = Racing::new(b.ios.clone());
    let instance = || {
        let clock = b.clock.clone();
        DeviceBench::new("mac-a", vec![racing.clone() as Arc<dyn DeviceAdapter>], Ledger::open(b._dir.path()), Arc::new(move || clock.load(Ordering::SeqCst))).with_pace(b.pace.clone())
    };
    let (one, two) = (Arc::new(instance()), Arc::new(instance()));
    let g = UserGesture::explicit();
    let sim = id("SIM-9");
    b.ios.add(SyntheticDevice::new("SIM-9", "iPhone 16", "18.1", Power::Running).app("com.example.shop", "Shop", "2.3").app("com.example.maps", "Maps", "1.0").screen(6, 12, [1, 2, 3, 255]));
    let lease = futures::executor::block_on(one.reserve(&alice(), Platform::Ios, &sim)).unwrap().lease();
    let apps = futures::executor::block_on(one.apps(&lease)).unwrap();
    let (x, y) = (apps[0].id.clone(), apps[1].id.clone());
    racing.on_next_command({
        let (two, lease, y) = (two.clone(), lease.clone(), y.clone());
        move || {
            let consent = OpenConsent::confirmed(&lease, &y);
            let got = std::thread::spawn(move || futures::executor::block_on(two.open(&lease, consent))).join().unwrap();
            assert!(got.is_ok(), "{got:?}");
        }
    });
    let opened = futures::executor::block_on(one.open(&lease, OpenConsent::confirmed(&lease, &x))).unwrap();
    assert_eq!((opened.hold.app, held(&b, Platform::Ios, &sim).1.app), (None, None), "ni X ni Y");
    assert_eq!(futures::executor::block_on(one.capture(&lease, &g)).unwrap_err(), DeviceError::NoApp);
    assert_eq!(futures::executor::block_on(two.capture(&lease, &g)).unwrap_err(), DeviceError::NoApp);
    let opened = futures::executor::block_on(two.open(&lease, OpenConsent::confirmed(&lease, &y))).unwrap();
    assert_eq!(opened.hold.app, Some(y.clone()));
    assert!(futures::executor::block_on(one.capture(&lease, &g)).is_ok());
    // Revue RU57G-R05 : Y est déjà au journal et `two` la rouvre pendant l'ouverture de X.
    racing.on_next_command({
        let (two, lease, y) = (two.clone(), lease.clone(), y.clone());
        move || {
            let consent = OpenConsent::confirmed(&lease, &y);
            let got = std::thread::spawn(move || futures::executor::block_on(two.open(&lease, consent))).join().unwrap();
            assert!(got.is_ok(), "{got:?}");
        }
    });
    let opened = futures::executor::block_on(one.open(&lease, OpenConsent::confirmed(&lease, &x))).unwrap();
    assert_eq!(opened.hold.app, None, "ni X ni Y");
    // Revue RU57G-R06 : le journal ne nomme plus aucune application, et une écriture passe pendant
    // l'ouverture de X : toujours aucune.
    racing.on_next_command({
        let (two, lease, ios, sim) = (two.clone(), lease.clone(), b.ios.clone(), sim.clone());
        move || {
            ios.rename(&sim, "iPhone 16 (bis)");
            std::thread::spawn(move || futures::executor::block_on(two.refresh(&lease, &UserGesture::explicit()))).join().unwrap().unwrap();
        }
    });
    let opened = futures::executor::block_on(one.open(&lease, OpenConsent::confirmed(&lease, &x))).unwrap();
    assert_eq!(opened.hold.app, None);
    // La même application ouverte par les deux : aucun doute.
    racing.on_next_command({
        let (two, lease, x) = (two.clone(), lease.clone(), x.clone());
        move || {
            let consent = OpenConsent::confirmed(&lease, &x);
            std::thread::spawn(move || futures::executor::block_on(two.open(&lease, consent))).join().unwrap().unwrap();
        }
    });
    let opened = futures::executor::block_on(one.open(&lease, OpenConsent::confirmed(&lease, &x))).unwrap();
    assert_eq!(opened.hold.app, Some(x));
}

/// U57-G04 · point 4 : dès le premier message, l'arrêt de l'outil est dit **demandé**, l'outil
/// peut tourner encore, et le message dit comment le trouver (processus `simctl`, Moniteur
/// d'activité), en anglais et en français ; le détail d'une erreur suit.
#[test]
fn u57g04_outil_non_fini_arret_demande_et_comment_le_trouver() {
    const EN: &str = "Inser asked the shutdown tool to stop at its time limit, but didn’t see it end after waiting. It may still be running, and keeps the device locked until it ends. To find it, look for a simctl process in Activity Monitor; quit it, then refresh the state.";
    const FR: &str = "Inser a demandé à l’outil d’arrêt de s’arrêter à son délai, mais n’a pas vu sa fin après l’attente. Il tourne peut-être encore, et garde l’appareil verrouillé jusqu’à sa fin. Pour le trouver, cherche un processus simctl dans le Moniteur d’activité ; quitte-le, puis relis l’état.";
    assert_eq!(DeviceError::ToolNotEnded(String::new()).message(), EN);
    assert_eq!(DeviceError::ToolNotEnded("kill: refus".into()).message(), format!("{EN} Detail: kill: refus"));
    with_language(Language::French, || {
        assert_eq!(DeviceError::ToolNotEnded(String::new()).message(), FR);
        assert_eq!(DeviceError::ToolNotEnded("kill: refus".into()).message(), format!("{FR} Détail : kill: refus"));
    });
}

/// La borne réduite, dans les tests, de l'attente de la fin de l'outil d'arrêt après son arrêt forcé.
#[cfg(unix)]
const STOP_WAIT_TEST: Duration = Duration::from_millis(300);

/// L'arrêt « forcé » des tests : `SIGTERM`, que le faux outil ignore (`trap '' TERM`). Un vrai
/// `SIGKILL` ne s'ignore pas : c'est la seule façon d'avoir un vrai processus qui survit à l'arrêt.
#[cfg(unix)]
fn term(child: &mut tokio::process::Child) -> std::io::Result<()> {
    let pid = child.id().ok_or_else(|| std::io::Error::other("déjà récolté"))?;
    let status = std::process::Command::new("/bin/kill").args(["-TERM", &pid.to_string()]).status()?;
    if status.success() { Ok(()) } else { Err(std::io::Error::other(format!("kill -TERM : {status}"))) }
}

/// Un arrêt forcé en échec.
#[cfg(unix)]
fn refused(_: &mut tokio::process::Child) -> std::io::Result<()> {
    Err(std::io::Error::other("refus simulé"))
}

/// Le corps du faux `simctl shutdown` qui ignore l'arrêt : il ne finit qu'une fois `go` créé.
/// Il s'arrête aussi si son dossier disparaît, et au plus tard après 30 s : jamais d'orphelin.
#[cfg(unix)]
const IGNORES_STOP: &str = r#"trap '' TERM; i=0; while [ ! -f "$D/go" ] && [ -d "$D" ] && [ $i -lt 1500 ]; do sleep 0.02; i=$((i+1)); done"#;

/// Crée `go` après `after` si le test ne l'a pas fait : sans attente bornée, l'arrêt resterait
/// bloqué ; ainsi le test échoue au lieu de pendre.
#[cfg(unix)]
fn release_tool_after(dir: &std::path::Path, after: Duration) {
    let go = dir.join("go");
    std::thread::spawn(move || {
        std::thread::sleep(after);
        let _ = std::fs::write(go, "");
    });
}

/// U57-G03 · point 3 : le faux `simctl shutdown` (vrai processus) ignore l'arrêt forcé au délai.
/// Après l'attente bornée (réduite ici), « Arrêt non confirmé » avec le motif « fin non
/// constatée », sans attendre la fin de l'outil ; aucun relevé. Le verrou n'est pas déverrouillé
/// explicitement : la copie d'Inser est seulement fermée, l'outil vivant garde la sienne, et
/// tout geste est refusé jusqu'à sa fin ; l'outil fini, le verrou se libère avec lui, la
/// réservation est relue et libérable.
#[cfg(unix)]
#[test]
fn u57g03_outil_qui_ignore_l_arret_non_confirme_sans_deverrouiller() {
    use super::super::tools::ProcessRunner;
    let dir = tempfile::tempdir().unwrap();
    fake_simctl::write(dir.path(), IGNORES_STOP);
    let runtime = fake_simctl::runtime();
    let pace = Arc::new(FakePace::default());
    let bench = fake_simctl::bench_on(dir.path(), ProcessRunner::new(runtime.handle().clone()).with_force_stop(STOP_WAIT_TEST, term)).with_pace(pace.clone());
    let sim = id(fake_simctl::UDID);
    let g = UserGesture::explicit();
    let r = runtime.block_on(bench.reserve(&alice(), Platform::Ios, &sim)).unwrap();
    // Lectures : départ, avant le relevé, avant la commande (saut : `TOOL_DELAY` reste).
    pace.jump_on_read(3, STOP_BUDGET - TOOL_DELAY);
    release_tool_after(dir.path(), Duration::from_secs(20));
    let started = std::time::Instant::now();
    let out = runtime.block_on(stop(&bench, &r)).unwrap();
    let elapsed = started.elapsed();
    let pid = fake_simctl::tool_pid(dir.path()).expect("outil jamais lancé");
    let alive_after = fake_simctl::alive(&pid);
    let refused_while_alive = runtime.block_on(bench.refresh(&r.lease(), &g));
    let probe = Ledger::open(dir.path().join("journal")).lock(Platform::Ios, &sim, LockMode::Exclusive).map(drop);
    let go_already = dir.path().join("go").exists();
    std::fs::write(dir.path().join("go"), "").unwrap();
    let freed = crate::test_wait::until(Duration::from_millis(5), || runtime.block_on(bench.refresh(&r.lease(), &g)) != Err(DeviceError::Stopping));
    let gone = crate::test_wait::until(Duration::from_millis(5), || !fake_simctl::alive(&pid));
    assert!(!go_already, "l'arrêt n'a rendu la main qu'après la fin de l'outil : attente non bornée ({elapsed:?}, {out:?})");
    let StopOutcome::Unconfirmed { reservation, error } = &out else { panic!("{out:?}") };
    assert_eq!(reservation.lease(), r.lease(), "réservation gardée");
    assert!(matches!(error, Some(DeviceError::ToolNotEnded(detail)) if detail.is_empty()), "{error:?}");
    assert!(elapsed < TOOL_DELAY + Duration::from_secs(5), "délai puis attente bornée : {elapsed:?}");
    assert!(alive_after, "le faux outil a ignoré l'arrêt");
    assert_eq!(refused_while_alive, Err(DeviceError::Stopping), "outil vivant : verrou tenu par sa copie, pas de déverrouillage explicite");
    // Le geste refusé dit pourquoi et quoi faire (point 4).
    assert_eq!(DeviceError::Stopping.message(), "A shutdown tool is still running for this device. Nothing was done; check again in a moment. If this lasts, a leftover simctl process is holding the device: quit it in Activity Monitor, then check again.");
    with_language(Language::French, || {
        assert_eq!(DeviceError::Stopping.message(), "Un outil d’arrêt est encore en cours pour cet appareil. Rien n’a été fait ; vérifie de nouveau dans un instant. Si cela dure, un processus simctl resté actif garde l’appareil : quitte-le dans le Moniteur d’activité, puis vérifie de nouveau.");
        assert_eq!(out.message(), "Arrêt non confirmé. La réservation est gardée : relis l’état ou libère-la. Inser a demandé à l’outil d’arrêt de s’arrêter à son délai, mais n’a pas vu sa fin après l’attente. Il tourne peut-être encore, et garde l’appareil verrouillé jusqu’à sa fin. Pour le trouver, cherche un processus simctl dans le Moniteur d’activité ; quitte-le, puis relis l’état.");
    });
    assert_eq!(out.message(), "Shutdown not confirmed. The reservation is kept: refresh the state, or release it. Inser asked the shutdown tool to stop at its time limit, but didn’t see it end after waiting. It may still be running, and keeps the device locked until it ends. To find it, look for a simctl process in Activity Monitor; quit it, then refresh the state.");
    assert!(matches!(probe, Err(LockRefusal::Stopping)), "{probe:?}");
    assert!(freed, "verrou jamais libéré après la fin de l'outil");
    assert!(gone, "outil fini");
    let again = runtime.block_on(bench.refresh(&r.lease(), &g)).unwrap();
    assert_eq!((again.lease(), again.power), (r.lease(), Power::Running));
    assert!(!dir.path().join("off").exists());
    assert_eq!(bench.release(&r.lease()), Ok(Released));
}

/// U57-G03 · point 3, au niveau de l'exécuteur : une erreur d'arrêt forcé n'est pas muette (elle
/// est dans le motif « fin non constatée ») ; un outil ordinaire (`run`) est tué au délai sans
/// attendre sa fin et sans passer par l'arrêt de l'outil d'arrêt, comme sur `main`.
#[cfg(unix)]
#[test]
fn u57g03_executeur_erreur_d_arret_rapportee_outil_ordinaire_sans_attente() {
    use super::super::tools::{Limits, ProcessRunner, ToolFailure, ToolRunner};
    let dir = tempfile::tempdir().unwrap();
    let script = fake_simctl::write(dir.path(), IGNORES_STOP);
    release_tool_after(dir.path(), Duration::from_secs(20));
    let runtime = fake_simctl::runtime();
    let runner = ProcessRunner::new(runtime.handle().clone()).with_force_stop(STOP_WAIT_TEST, refused);
    let file = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(dir.path().join("x.lock")).unwrap();
    let limits = Limits { timeout: Duration::from_secs(2), max_stdout: 1024 };
    let args: Vec<String> = vec!["shutdown".into(), fake_simctl::UDID.into()];
    let started = std::time::Instant::now();
    let out = runtime.block_on(runner.run_holding(&script, &args, limits, file));
    let elapsed = started.elapsed();
    let pid = fake_simctl::tool_pid(dir.path()).expect("outil jamais lancé");
    let alive = fake_simctl::alive(&pid);
    assert!(matches!(&out, Err(ToolFailure::NotEnded(detail)) if detail.contains("refus simulé")), "{out:?}");
    assert!(elapsed < Duration::from_secs(7), "attente bornée : {elapsed:?}");
    assert!(alive, "arrêt refusé : l'outil vit encore");
    assert_eq!(ToolFailure::NotEnded("kill: refus simulé".into()).into_error(Platform::Ios, "simctl"), DeviceError::ToolNotEnded("kill: refus simulé".into()));
    // Outil ordinaire : le même script, tué par `SIGKILL` au délai (l'arrêt injecté n'est pas joué).
    std::fs::remove_file(dir.path().join("tool.pid")).unwrap();
    let started = std::time::Instant::now();
    let out = runtime.block_on(runner.run(&script, &args, limits));
    let elapsed = started.elapsed();
    let pid = fake_simctl::tool_pid(dir.path()).expect("outil ordinaire jamais lancé");
    assert_eq!(out, Err(ToolFailure::Timeout));
    assert!(elapsed < Duration::from_secs(4), "tué sans attendre : {elapsed:?}");
    assert!(crate::test_wait::until(Duration::from_millis(5), || !fake_simctl::alive(&pid)), "outil ordinaire tué par SIGKILL");
    // Le premier outil, toujours vivant, finit.
    std::fs::write(dir.path().join("go"), "").unwrap();
}
