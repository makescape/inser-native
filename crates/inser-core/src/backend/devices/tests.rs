//! US26 (T126, T127) : réservation exclusive, outils absents, interruption et libération ciblée,
//! sur doublures SYNTHÉTIQUES uniquement. Aucun simulateur, émulateur, outil Xcode ou Android
//! n'est détecté ni lancé : les adaptateurs de production sont exercés avec un exécuteur factice
//! qui n'ouvre aucun processus.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::synthetic::{SyntheticAdapter, SyntheticDevice};
use super::*;
use crate::backend::window_capture::UserGesture;
use crate::i18n::{with_language, Language};

const MINUTE: u64 = 60;

type SleepHook = Box<dyn FnMut(Duration) + Send>;

/// Temps monotone factice : il n'avance que par [`FakePace::advance`] ou par les pauses du
/// constat d'arrêt, qui jouent `on_sleep` avec le nouveau temps.
#[derive(Default)]
struct FakePace {
    now: Mutex<Duration>,
    on_sleep: Mutex<Option<SleepHook>>,
    sleeps: Mutex<Vec<Duration>>,
    /// À la n-ième lecture à venir, le temps saute de la durée donnée (lecture comprise).
    jump: Mutex<Option<(usize, Duration)>>,
}

impl FakePace {
    /// La `nth` lecture à partir de maintenant (1 : la prochaine) voit le temps avancé de `by`.
    #[cfg_attr(not(unix), allow(dead_code))]
    fn jump_on_read(&self, nth: usize, by: Duration) {
        *self.jump.lock().unwrap() = Some((nth, by));
    }

    fn advance(&self, by: Duration) {
        *self.now.lock().unwrap() += by;
    }

    fn on_sleep(&self, hook: impl FnMut(Duration) + Send + 'static) {
        *self.on_sleep.lock().unwrap() = Some(Box::new(hook));
    }

    fn sleeps(&self) -> Vec<Duration> {
        self.sleeps.lock().unwrap().clone()
    }
}

impl Pace for FakePace {
    fn now(&self) -> Duration {
        let mut now = self.now.lock().unwrap();
        let mut jump = self.jump.lock().unwrap();
        if let Some((nth, by)) = *jump {
            if nth <= 1 {
                *now += by;
                *jump = None;
            } else {
                *jump = Some((nth - 1, by));
            }
        }
        *now
    }

    fn sleep(&self, duration: Duration) {
        let now = {
            let mut now = self.now.lock().unwrap();
            *now += duration;
            *now
        };
        self.sleeps.lock().unwrap().push(duration);
        if let Some(hook) = self.on_sleep.lock().unwrap().as_mut() {
            hook(now);
        }
    }
}

struct Bench {
    bench: DeviceBench,
    ios: Arc<SyntheticAdapter>,
    android: Arc<SyntheticAdapter>,
    clock: Arc<AtomicU64>,
    pace: Arc<FakePace>,
    _dir: tempfile::TempDir,
}

impl Bench {
    fn advance(&self, seconds: u64) {
        self.clock.fetch_add(seconds, Ordering::SeqCst);
    }

    /// Une seconde instance d'Inser sur la même machine : même journal, mêmes appareils, même
    /// temps monotone ; ses propres observations.
    fn twin(&self) -> DeviceBench {
        let clock = self.clock.clone();
        DeviceBench::new(
            "mac-a",
            vec![self.ios.clone() as Arc<dyn DeviceAdapter>, self.android.clone()],
            Ledger::open(self._dir.path()),
            Arc::new(move || clock.load(Ordering::SeqCst)),
        )
        .with_pace(self.pace.clone())
    }
}

/// Un iPhone éteint, un iPad lancé par l'utilisateur, un émulateur Android éteint.
fn bench() -> Bench {
    let dir = tempfile::tempdir().unwrap();
    let ios = Arc::new(SyntheticAdapter::new(Platform::Ios));
    ios.add(SyntheticDevice::new("SIM-1", "iPhone 15", "17.5", Power::Off).app("com.example.shop", "Shop", "2.3").screen(6, 12, [10, 20, 200, 255]));
    ios.add(SyntheticDevice::new("SIM-2", "iPad Air", "18.1", Power::Running).app("com.example.shop", "Shop", "2.3").screen(12, 8, [200, 20, 10, 255]));
    let android = Arc::new(SyntheticAdapter::new(Platform::Android));
    android.add(SyntheticDevice::new("Pixel_8_API_34", "Pixel 8", "14", Power::Off).app("com.example.shop", "Shop", "2.4.0").screen(16, 9, [20, 200, 20, 255]));
    let clock = Arc::new(AtomicU64::new(1_000_000));
    let c = clock.clone();
    let pace = Arc::new(FakePace::default());
    let bench = DeviceBench::new(
        "mac-a",
        vec![ios.clone() as Arc<dyn DeviceAdapter>, android.clone()],
        Ledger::open(dir.path()),
        Arc::new(move || c.load(Ordering::SeqCst)),
    )
    .with_pace(pace.clone());
    Bench { bench, ios, android, clock, pace, _dir: dir }
}

fn alice() -> Holder {
    Holder::new("kernel", "task-a")
}

fn bob() -> Holder {
    Holder::new("kernel", "task-b")
}

fn id(raw: &str) -> DeviceId {
    DeviceId::new(raw)
}

#[tokio::test]
async fn us26_deux_demandeurs_une_seule_reservation() {
    let b = bench();
    let mine = b.bench.reserve(&alice(), Platform::Ios, &id("SIM-1")).await.unwrap();
    assert_eq!((mine.hold.holder.clone(), mine.hold.origin), (alice(), StartOrigin::NotStarted));
    // Une autre session, même depuis une autre instance d'Inser : refus, aucune prise de contrôle.
    let other = b.twin();
    let refused = other.reserve(&bob(), Platform::Ios, &id("SIM-1")).await.unwrap_err();
    assert!(matches!(refused, DeviceError::HeldByOther { .. }), "{refused:?}");
    assert_eq!(refused.choices(), vec![Choice::ChooseAnother, Choice::CheckAgain, Choice::CaptureWindow, Choice::AddManually]);
    // Même session, même profil : la réservation est reprise, pas doublée.
    let again = b.bench.reserve(&alice(), Platform::Ios, &id("SIM-1")).await.unwrap();
    assert_eq!(again.lease(), mine.lease());
    // Même session sous un autre profil : un autre détenteur.
    let other_profile = Holder::new("autre-profil", "task-a");
    assert!(matches!(b.bench.reserve(&other_profile, Platform::Ios, &id("SIM-1")).await, Err(DeviceError::HeldByOther { .. })));
    assert_eq!((b.ios.boots(), b.ios.shutdowns()), (0, 0), "réserver ne démarre ni n'arrête rien");
}

#[test]
fn us26_course_entre_instances_jamais_deux_detenteurs() {
    // SC-026 : huit instances se disputent la même cible, trente tours de suite.
    let dir = tempfile::tempdir().unwrap();
    for round in 0..30u64 {
        let winners: Vec<bool> = std::thread::scope(|s| {
            let handles: Vec<_> = (0..8)
                .map(|n| {
                    let ledger = Ledger::open(dir.path());
                    s.spawn(move || {
                        let holder = Holder::new("kernel", &format!("task-{n}"));
                        let top = ledger.read(Platform::Android, &DeviceId::new("Pixel_8_API_34"));
                        let next = match top {
                            Top::Free { next } => next,
                            Top::Released { generation, .. } => generation + 1,
                            _ => return false,
                        };
                        let hold = Hold::new(holder, next, "Pixel 8", "14", Power::Off, StartOrigin::NotStarted, 0, u64::MAX);
                        ledger.write("mac-a", Platform::Android, &DeviceId::new("Pixel_8_API_34"), next, LedgerEvent::Held(hold)).is_ok()
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        assert_eq!(winners.iter().filter(|w| **w).count(), 1, "tour {round} : un seul détenteur");
        // Le gagnant libère pour le tour suivant.
        let ledger = Ledger::open(dir.path());
        let Top::Held { generation, hold } = ledger.read(Platform::Android, &DeviceId::new("Pixel_8_API_34")) else { panic!("tour {round}") };
        ledger.write("mac-a", Platform::Android, &DeviceId::new("Pixel_8_API_34"), generation + 1, LedgerEvent::Released { by: hold.holder, at: 0 }).unwrap();
    }
}

#[tokio::test]
async fn us26_outils_absents_motif_et_choix_sans_installation() {
    let b = bench();
    b.ios.set_tool(ToolState::Missing);
    let err = b.bench.reserve(&alice(), Platform::Ios, &id("SIM-1")).await.unwrap_err();
    assert_eq!(err, DeviceError::ToolMissing { platform: Platform::Ios, tool: "simctl".into() });
    assert_eq!(err.choices(), vec![Choice::ChooseAnother, Choice::CheckAgain, Choice::CaptureWindow, Choice::AddManually]);
    let tools = b.bench.tools();
    assert!(tools.iter().any(|t| t.platform == Platform::Ios && t.state == ToolState::Missing));
    assert!(tools.iter().any(|t| t.platform == Platform::Android && t.state == ToolState::Available));
    // Android : sans l'outil de démarrage, la réservation reste possible, le démarrage non.
    b.android.set_boot_tool(ToolState::Missing);
    let lease = b.bench.reserve(&alice(), Platform::Android, &id("Pixel_8_API_34")).await.unwrap().lease();
    let err = b.bench.boot(&lease, &UserGesture::explicit()).await.unwrap_err();
    assert_eq!(err, DeviceError::ToolMissing { platform: Platform::Android, tool: "emulator".into() });
    for language in [Language::English, Language::French] {
        with_language(language, || {
            let message = err.message().to_lowercase();
            assert!(!message.contains("réinitialis") && !message.contains("reset"), "{message}");
        });
    }
    assert!(err.message().contains("Nothing was installed"));
    with_language(Language::French, || assert!(err.message().contains("Rien n’a été installé")));
    assert_eq!((b.android.boots(), b.ios.boots(), b.android.installs()), (0, 0, 0));
}

#[tokio::test]
async fn us26_reservation_interrompue_relue_puis_liberee_sans_arret() {
    let b = bench();
    let lease = b.bench.reserve(&alice(), Platform::Android, &id("Pixel_8_API_34")).await.unwrap().lease();
    let booted = b.bench.boot(&lease, &UserGesture::explicit()).await.unwrap();
    assert_eq!(booted.hold.origin, StartOrigin::ThisSession);
    assert_eq!((booted.hold.boot_marker.as_deref(), booted.power), (None, Power::Running), "aucune marque retenue : elle ne servait qu'à l'arrêt");
    // Connexion perdue : la réservation expire. Une autre session ne la prend pas implicitement.
    b.advance(RESERVATION_TTL + MINUTE);
    let err = b.bench.reserve(&bob(), Platform::Android, &id("Pixel_8_API_34")).await.unwrap_err();
    let DeviceError::ExpiredHeldByOther { generation } = err else { panic!("{err:?}") };
    assert!(err.choices().contains(&Choice::TakeOverExpired { generation }));
    // Retour de la session : la réservation est relue et reprise.
    let resumed = b.bench.resume(&alice()).await;
    assert_eq!(resumed.len(), 1);
    let again = resumed.into_iter().next().unwrap().unwrap();
    assert_eq!((again.lease(), again.hold.origin), (lease.clone(), StartOrigin::ThisSession));
    // Démarré par cette session : la libération ne l'arrête pas pour autant.
    assert_eq!(b.bench.release(&lease), Ok(Released));
    assert_eq!((b.android.shutdowns(), b.android.power(&id("Pixel_8_API_34"))), (0, Power::Running));
    // Libérée : l'autre session peut la réserver normalement.
    assert!(b.bench.reserve(&bob(), Platform::Android, &id("Pixel_8_API_34")).await.is_ok());
    // Une libération rejouée est refusée, sans effet.
    assert_eq!(b.bench.release(&lease).unwrap_err(), DeviceError::Lost);
    assert_eq!(b.android.shutdowns(), 0);
}

#[tokio::test]
async fn us26_simulateur_lance_par_l_utilisateur_reste_actif() {
    let b = bench();
    let lease = b.bench.reserve(&alice(), Platform::Ios, &id("SIM-2")).await.unwrap().lease();
    assert_eq!(b.bench.release(&lease), Ok(Released));
    assert_eq!((b.ios.shutdowns(), b.ios.power(&id("SIM-2"))), (0, Power::Running));
}

#[tokio::test]
async fn us26_reprise_expiree_explicite_retire_tout_droit_d_arret() {
    let b = bench();
    let lease = b.bench.reserve(&alice(), Platform::Ios, &id("SIM-1")).await.unwrap().lease();
    b.bench.boot(&lease, &UserGesture::explicit()).await.unwrap();
    b.advance(RESERVATION_TTL + 1);
    let DeviceError::ExpiredHeldByOther { generation } = b.bench.reserve(&bob(), Platform::Ios, &id("SIM-1")).await.unwrap_err() else { panic!() };
    // Une décision périmée (génération dépassée) est refusée.
    assert!(b.bench.take_over_expired(&bob(), Platform::Ios, &id("SIM-1"), generation - 1).await.is_err());
    let taken = b.bench.take_over_expired(&bob(), Platform::Ios, &id("SIM-1"), generation).await.unwrap();
    assert_eq!(taken.hold.origin, StartOrigin::StartedElsewhere, "la provenance ne se transmet pas");
    // Alice revient : la réservation a été reprise, elle ne peut ni l'utiliser ni la libérer.
    assert_eq!(b.bench.release(&lease).unwrap_err(), DeviceError::Lost);
    assert!(b.bench.resume(&alice()).await.is_empty());
    assert_eq!(b.bench.release(&taken.lease()), Ok(Released));
    assert_eq!(b.ios.shutdowns(), 0);
    assert_eq!(b.ios.power(&id("SIM-1")), Power::Running);
}

#[tokio::test]
async fn us26_redemarrage_par_un_tiers_ou_demarrage_incertain_conserve_l_appareil() {
    let b = bench();
    let lease = b.bench.reserve(&alice(), Platform::Ios, &id("SIM-1")).await.unwrap().lease();
    b.bench.boot(&lease, &UserGesture::explicit()).await.unwrap();
    b.ios.restart(&id("SIM-1"));
    assert_eq!(b.bench.release(&lease), Ok(Released));
    assert_eq!((b.ios.shutdowns(), b.ios.power(&id("SIM-1"))), (0, Power::Running));

    // Démarrage dont l'effet est inconnu (délai dépassé) : jamais relancé, jamais arrêté.
    let lease = b.bench.reserve(&alice(), Platform::Android, &id("Pixel_8_API_34")).await.unwrap().lease();
    b.android.fail_next_boot(DeviceError::Timeout);
    assert_eq!(b.bench.boot(&lease, &UserGesture::explicit()).await.unwrap_err(), DeviceError::Timeout);
    b.android.set_power(&id("Pixel_8_API_34"), Power::Unknown);
    assert_eq!(b.bench.boot(&lease, &UserGesture::explicit()).await.unwrap_err(), DeviceError::Uncertain);
    assert_eq!(b.android.boots(), 1, "aucune relance à l'aveugle");
    b.android.set_power(&id("Pixel_8_API_34"), Power::Running);
    assert_eq!(b.bench.release(&lease), Ok(Released));
    assert_eq!((b.android.shutdowns(), b.android.power(&id("Pixel_8_API_34"))), (0, Power::Running));
}

#[tokio::test]
async fn us26_capture_qualifiee_ios_et_android_distinctes() {
    let b = bench();
    let gesture = UserGesture::explicit();
    let ios = b.bench.reserve(&alice(), Platform::Ios, &id("SIM-1")).await.unwrap().lease();
    // Sans application ouverte : rien n'est capturé.
    assert_eq!(b.bench.capture(&ios, &gesture).await.unwrap_err(), DeviceError::NotRunning);
    b.bench.boot(&ios, &gesture).await.unwrap();
    assert_eq!(b.bench.capture(&ios, &gesture).await.unwrap_err(), DeviceError::NoApp);
    let apps = b.bench.apps(&ios).await.unwrap();
    assert_eq!(apps.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), ["com.example.shop"]);
    // L'accord vaut pour cette cible et cette application seulement ; absente : rien n'est installé.
    let missing = AppId::new("com.example.absent");
    assert_eq!(b.bench.open(&ios, OpenConsent::confirmed(&ios, &missing)).await.unwrap_err(), DeviceError::AppMissing);
    let android = b.bench.reserve(&alice(), Platform::Android, &id("Pixel_8_API_34")).await.unwrap().lease();
    let shop = AppId::new("com.example.shop");
    assert_eq!(b.bench.open(&ios, OpenConsent::confirmed(&android, &shop)).await.unwrap_err(), DeviceError::ConsentMismatch);
    b.bench.open(&ios, OpenConsent::confirmed(&ios, &shop)).await.unwrap();
    let ios_shot = b.bench.capture(&ios, &gesture).await.unwrap();
    b.bench.boot(&android, &gesture).await.unwrap();
    b.bench.open(&android, OpenConsent::confirmed(&android, &shop)).await.unwrap();
    let android_shot = b.bench.capture(&android, &gesture).await.unwrap();
    let (p, q) = (&ios_shot.provenance, &android_shot.provenance);
    assert_eq!((p.platform, p.os_version.as_str(), p.app_id.as_str(), p.app_version.as_deref(), p.orientation), (Platform::Ios, "17.5", "com.example.shop", Some("2.3"), Orientation::Portrait));
    assert_eq!((q.platform, q.os_version.as_str(), q.app_version.as_deref(), q.orientation), (Platform::Android, "14", Some("2.4.0"), Orientation::Landscape));
    assert_eq!((p.app_observed, q.app_observed), (AppObservation::InFront, AppObservation::InFront));
    assert_eq!((p.device_id.as_str(), p.machine.as_str(), p.session.as_str()), ("SIM-1", "mac-a", "task-a"));
    assert_ne!(p.summary(), q.summary());
    assert_eq!((ios_shot.frame.width(), ios_shot.frame.height()), (6, 12));
    assert!(ios_shot.frame.rgba().chunks(4).all(|px| px == [10, 20, 200, 255]), "seule la cible réservée");
    // L'iPad lancé par l'utilisateur, non réservé, n'est jamais capturé ni ouvert.
    assert_eq!((b.ios.captures_of(&id("SIM-2")), b.ios.launches_of(&id("SIM-2"))), (0, 0));
    assert_eq!((b.ios.launches_of(&id("SIM-1")), b.android.installs()), (1, 0));
    // Une autre session ne capture pas avec un bail qui n'est pas le sien.
    let forged = Lease { holder: bob(), ..ios.clone() };
    assert_eq!(b.bench.capture(&forged, &gesture).await.unwrap_err(), DeviceError::Lost);
}

#[tokio::test]
async fn us26_cible_incertaine_physique_ou_journal_illisible_refusee() {
    let b = bench();
    b.ios.add(SyntheticDevice::new("PHONE-1", "iPhone personnel", "18.0", Power::Running).physical());
    assert_eq!(b.bench.reserve(&alice(), Platform::Ios, &id("PHONE-1")).await.unwrap_err(), DeviceError::Physical);
    let listing = b.bench.list(&UserGesture::explicit()).await;
    assert!(listing.devices.iter().all(|d| d.device.id.as_str() != "PHONE-1"), "aucun appareil physique proposé");
    assert_eq!(listing.devices.len(), 3);
    b.ios.set_power(&id("SIM-1"), Power::Unknown);
    assert_eq!(b.bench.reserve(&alice(), Platform::Ios, &id("SIM-1")).await.unwrap_err(), DeviceError::Uncertain);
    assert_eq!(b.bench.reserve(&alice(), Platform::Ios, &id("ABSENT")).await.unwrap_err(), DeviceError::NotFound);
    // Journal corrompu : l'attribution est refusée, rien n'est écrasé.
    let dir = b._dir.path().join(Ledger::device_dir(Platform::Android, &id("Pixel_8_API_34")));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("{:020}.json", 4)), b"{ tronque").unwrap();
    assert_eq!(b.bench.reserve(&alice(), Platform::Android, &id("Pixel_8_API_34")).await.unwrap_err(), DeviceError::Uncertain);
    assert_eq!(std::fs::read(dir.join(format!("{:020}.json", 4))).unwrap(), b"{ tronque");
    // La liste montre qui détient quoi, sans nom de session étrangère.
    b.bench.reserve(&bob(), Platform::Ios, &id("SIM-2")).await.unwrap();
    let listing = b.bench.list(&UserGesture::explicit()).await;
    let ipad = listing.devices.iter().find(|d| d.device.id.as_str() == "SIM-2").unwrap();
    assert_eq!(ipad.availability_for(&alice()), Availability::HeldByOther);
    let pixel = listing.devices.iter().find(|d| d.device.id.as_str() == "Pixel_8_API_34").unwrap();
    assert_eq!(pixel.availability_for(&alice()), Availability::Uncertain);
}

#[test]
fn us26_messages_en_anglais_et_en_francais() {
    assert!(DeviceError::HeldByOther { until: 0 }.message().starts_with("Another session is using this device."));
    assert!(DeviceError::Physical.message().contains("Personal and physical devices"));
    assert_eq!(Released.message(), "Reservation released. Inser did not shut the device down.");
    with_language(Language::French, || {
        assert!(DeviceError::HeldByOther { until: 0 }.message().starts_with("Une autre session utilise cet appareil."));
        assert_eq!(Released.message(), "Réservation libérée. Inser n’a pas éteint l’appareil.");
        assert_eq!(Platform::Android.label(), "Android");
        assert_eq!(Orientation::Landscape.label(), "paysage");
    });
}

#[tokio::test]
async fn us26_jeu_de_recette_synthetique_distinguable() {
    let dir = tempfile::tempdir().unwrap();
    let (ios, android) = super::synthetic::recipe();
    let bench = DeviceBench::new("local", vec![ios.clone() as Arc<dyn DeviceAdapter>, android.clone()], Ledger::open(dir.path()), system_clock());
    let listing = bench.list(&UserGesture::explicit()).await;
    assert_eq!(listing.devices.len(), 3);
    assert!(listing.refusals.is_empty());
    let holder = alice();
    let shop = AppId::new("com.example.shop");
    let mut shots = Vec::new();
    for (platform, device) in [(Platform::Ios, "0F1E2D3C-0000-4000-8000-000000000001"), (Platform::Android, "Pixel_8_API_34")] {
        let lease = bench.reserve(&holder, platform, &id(device)).await.unwrap().lease();
        bench.boot(&lease, &UserGesture::explicit()).await.unwrap();
        bench.open(&lease, OpenConsent::confirmed(&lease, &shop)).await.unwrap();
        shots.push(bench.capture(&lease, &UserGesture::explicit()).await.unwrap().provenance.orientation);
        assert_eq!(bench.release(&lease), Ok(Released));
    }
    assert_eq!(shots, [Orientation::Portrait, Orientation::Landscape]);
    assert_eq!(ios.power(&id("0F1E2D3C-0000-4000-8000-000000000002")), Power::Running, "l'iPad de l'utilisateur reste allumé");
    assert_eq!(ios.power(&id("0F1E2D3C-0000-4000-8000-000000000001")), Power::Running, "libéré, jamais éteint par Inser");
    assert_eq!((ios.shutdowns(), android.shutdowns(), android.power(&id("Pixel_8_API_34"))), (0, 0, Power::Running));
}

/// I50-A04 · un journal écrit avant le marqueur se relit sans lui ; une réservation ordinaire
/// ne l'écrit pas (fichiers inchangés).
#[test]
fn us26_marqueur_de_liberation_retrocompatible() {
    let hold = Hold::new(alice(), 3, "iPhone 15", "17.5", Power::Off, StartOrigin::NotStarted, 10, 20);
    let mut json = serde_json::to_value(&hold).unwrap();
    assert!(json.get("releasing_until").is_none(), "absent tant qu'aucune libération n'est en cours");
    assert_eq!(serde_json::from_value::<Hold>(json.clone()).unwrap(), hold);
    json["releasing_until"] = serde_json::json!(99);
    assert_eq!(serde_json::from_value::<Hold>(json).unwrap().releasing_until, Some(99));
}

/// I50-A03 · Codex P2 : l'application ouverte par la réservation n'est plus au premier plan
/// (retour à l'écran d'accueil, plantage, autre application) : aucune capture ne lui est
/// attribuée.
#[tokio::test]
async fn us26_capture_verifie_l_application_au_premier_plan() {
    let b = bench();
    let gesture = UserGesture::explicit();
    let (sim, shop) = (id("SIM-1"), AppId::new("com.example.shop"));
    let lease = b.bench.reserve(&alice(), Platform::Ios, &sim).await.unwrap().lease();
    b.bench.boot(&lease, &gesture).await.unwrap();
    b.bench.open(&lease, OpenConsent::confirmed(&lease, &shop)).await.unwrap();
    b.ios.set_foreground(&sim, None);
    assert_eq!(b.bench.capture(&lease, &gesture).await.unwrap_err(), DeviceError::NoApp, "écran d'accueil : la capture n'est pas attribuée à Shop");
    b.ios.set_foreground(&sim, Some("com.example.other"));
    assert_eq!(b.bench.capture(&lease, &gesture).await.unwrap_err(), DeviceError::NoApp, "autre application au premier plan");
    assert_eq!(b.ios.captures_of(&sim), 0, "rien n'est capturé sous une identité non observée");
    // De nouveau au premier plan : relevée avant et après la prise.
    b.ios.set_foreground(&sim, Some("com.example.shop"));
    let shot = b.bench.capture(&lease, &gesture).await.unwrap();
    assert_eq!((shot.provenance.app_id.as_str(), shot.provenance.app_observed), ("com.example.shop", AppObservation::InFront));
    assert_eq!(shot.provenance.summary(), "iOS 17.5 · iPhone 15 · Shop 2.3 · portrait", "relevée : rien à ajouter");
    // Premier plan illisible (comme sous simctl) : la provenance ne l'affirme pas.
    b.ios.hide_foreground();
    let shot = b.bench.capture(&lease, &gesture).await.unwrap();
    assert_eq!((shot.provenance.app_id.as_str(), shot.provenance.app_observed), ("com.example.shop", AppObservation::Unverified));
    // Le résumé (panneau, description de la pièce jointe) le dit, dans les deux langues.
    assert_eq!(shot.provenance.summary(), "iOS 17.5 · iPhone 15 · Shop 2.3 · portrait · foreground app not verified");
    with_language(Language::French, || {
        assert_eq!(shot.provenance.summary(), "iOS 17.5 · iPhone 15 · Shop 2.3 · portrait · application au premier plan non vérifiée");
    });
    // Une preuve antérieure, sans ce champ, est lue « non vérifiée ».
    let mut json = serde_json::to_value(&shot.provenance).unwrap();
    json.as_object_mut().unwrap().remove("app_observed");
    assert_eq!(serde_json::from_value::<Provenance>(json).unwrap().app_observed, AppObservation::Unverified);
}

mod extinction;
mod liberation;
mod production;
