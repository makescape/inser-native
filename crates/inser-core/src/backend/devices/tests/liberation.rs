//! U57-F01 (US57, 57a) : « Libérer » rend seulement la réservation. Le bail est vérifié dans le
//! journal et `Released` publié ; aucun adaptateur n'est appelé (compteur de la doublure
//! synthétique : tout appel qui exécuterait `simctl` ou `adb` en production). « Relire l'état »
//! relit la cible sans rien démarrer ni arrêter. Les anciens journaux (provenance, marqueur
//! `releasing_until`) restent lisibles, sous la même règle que `main`. Doublures SYNTHÉTIQUES
//! seulement : aucun outil, simulateur ni émulateur réel.

use super::*;

/// Les fichiers de génération d'un appareil, nom et contenu, pour prouver qu'un refus n'écrit
/// rien.
fn files(b: &Bench, platform: Platform, device: &DeviceId) -> Vec<(String, Vec<u8>)> {
    let dir = b._dir.path().join(Ledger::device_dir(platform, device));
    let mut out: Vec<_> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap()).map(|e| (e.file_name().to_string_lossy().into_owned(), std::fs::read(e.path()).unwrap())).collect();
    out.sort();
    out
}

fn calls(b: &Bench) -> (usize, usize) {
    (b.ios.calls(), b.android.calls())
}

/// iPhone démarré par la session, application ouverte ; puis libéré : zéro appel d'outil, aucun
/// arrêt, l'appareil reste allumé. Sur les deux plateformes.
#[tokio::test]
async fn u57f01_liberer_n_appelle_aucun_outil() {
    let b = bench();
    let gesture = UserGesture::explicit();
    let shop = AppId::new("com.example.shop");
    for (platform, device) in [(Platform::Ios, id("SIM-1")), (Platform::Android, id("Pixel_8_API_34"))] {
        let lease = b.bench.reserve(&alice(), platform, &device).await.unwrap().lease();
        b.bench.boot(&lease, &gesture).await.unwrap();
        b.bench.open(&lease, OpenConsent::confirmed(&lease, &shop)).await.unwrap();
        let before = calls(&b);
        assert_eq!(b.bench.release(&lease), Ok(Released));
        assert_eq!(calls(&b), before, "{platform:?} : aucun appel d'outil pendant la libération");
        assert!(matches!(b.bench.ledger.read(platform, &device), Top::Released { by, .. } if by == alice()));
    }
    assert_eq!((b.ios.shutdowns(), b.android.shutdowns()), (0, 0));
    assert_eq!((b.ios.power(&id("SIM-1")), b.android.power(&id("Pixel_8_API_34"))), (Power::Running, Power::Running));
}

/// Outil absent puis outil en panne : la libération vaut quand même, et la panne n'est pas
/// consommée (le relevé suivant échoue encore : la libération ne l'a pas appelé).
#[tokio::test]
async fn u57f01_liberer_outil_absent_ou_en_panne() {
    let b = bench();
    let ipad = b.bench.reserve(&alice(), Platform::Ios, &id("SIM-2")).await.unwrap().lease();
    let pixel = b.bench.reserve(&alice(), Platform::Android, &id("Pixel_8_API_34")).await.unwrap().lease();
    b.ios.set_tool(ToolState::Missing);
    assert_eq!(b.bench.release(&ipad), Ok(Released), "simctl absent");
    b.android.fail_next_list(DeviceError::Failed("adb: exit 1".into()));
    let before = calls(&b);
    assert_eq!(b.bench.release(&pixel), Ok(Released), "adb en panne");
    assert_eq!(calls(&b), before);
    assert_eq!(b.bench.reserve(&bob(), Platform::Android, &id("Pixel_8_API_34")).await.unwrap_err(), DeviceError::Failed("adb: exit 1".into()), "panne intacte : la libération ne l'a pas touchée");
    // Sans aucun adaptateur pour la plateforme (service réduit), le journal suffit encore.
    b.ios.set_tool(ToolState::Available);
    let other = DeviceBench::new("mac-a", Vec::new(), Ledger::open(b._dir.path()), system_clock());
    let lease = b.twin().reserve(&alice(), Platform::Ios, &id("SIM-1")).await.unwrap().lease();
    assert_eq!(other.release(&lease), Ok(Released));
}

/// Bail perdu au profit d'une autre session (reprise explicite après expiration) : la
/// libération d'Alice est refusée sans rien écrire, Bob reste détenteur ; idem après une
/// libération déjà faite, et sur un journal illisible.
#[tokio::test]
async fn u57f01_bail_perdu_refus_sans_ecriture() {
    let b = bench();
    let sim = id("SIM-1");
    let lease = b.bench.reserve(&alice(), Platform::Ios, &sim).await.unwrap().lease();
    b.advance(RESERVATION_TTL + 1);
    let DeviceError::ExpiredHeldByOther { generation } = b.bench.reserve(&bob(), Platform::Ios, &sim).await.unwrap_err() else { panic!() };
    let taken = b.bench.take_over_expired(&bob(), Platform::Ios, &sim, generation).await.unwrap();
    let (before, seen) = (files(&b, Platform::Ios, &sim), calls(&b));
    assert_eq!(b.bench.release(&lease), Err(DeviceError::Lost));
    assert_eq!((files(&b, Platform::Ios, &sim), calls(&b)), (before, seen), "refus : aucun fichier, aucun appel");
    assert!(matches!(b.bench.ledger.read(Platform::Ios, &sim), Top::Held { hold, .. } if hold.holder == bob() && hold.lease_id == taken.hold.lease_id));
    // Un bail forgé du même détenteur (autre identifiant) ne libère rien non plus.
    let forged = Lease { lease_id: taken.hold.lease_id + 1, ..taken.lease() };
    assert_eq!(b.bench.release(&forged), Err(DeviceError::Lost));
    // Bob libère ; rejouée, la libération est refusée sans écriture.
    assert_eq!(b.bench.release(&taken.lease()), Ok(Released));
    let before = files(&b, Platform::Ios, &sim);
    assert_eq!(b.bench.release(&taken.lease()), Err(DeviceError::Lost));
    assert_eq!(files(&b, Platform::Ios, &sim), before);
    // Journal illisible : incertain, rien n'est écrasé.
    let pixel = b.bench.reserve(&alice(), Platform::Android, &id("Pixel_8_API_34")).await.unwrap();
    let dir = b._dir.path().join(Ledger::device_dir(Platform::Android, &id("Pixel_8_API_34")));
    std::fs::write(dir.join(format!("{:020}.json", pixel.generation + 1)), b"{ tronque").unwrap();
    assert_eq!(b.bench.release(&pixel.lease()), Err(DeviceError::Uncertain));
    assert_eq!(std::fs::read(dir.join(format!("{:020}.json", pixel.generation + 1))).unwrap(), b"{ tronque");
}

/// Deux instances d'Inser tiennent le même bail (même session reprise). L'une libère : l'autre
/// ne peut plus ni libérer ni agir (perdu, rien écrit), une reprise ne retrouve rien, et une
/// autre session réserve normalement : jamais deux détenteurs. Si la vue qui a libéré disparaît
/// avant d'en recevoir la réponse (session, vue ou Inser fermées), le journal est déjà cohérent.
#[tokio::test]
async fn u57f01_deux_instances_un_seul_detenteur() {
    let b = bench();
    let sim = id("SIM-1");
    let lease = b.bench.reserve(&alice(), Platform::Ios, &sim).await.unwrap().lease();
    b.bench.boot(&lease, &UserGesture::explicit()).await.unwrap();
    let twin = b.twin();
    let resumed: Vec<Lease> = twin.resume(&alice()).await.into_iter().map(|r| r.unwrap().lease()).collect();
    assert_eq!(resumed, vec![lease.clone()], "la seconde instance tient le même bail");
    let seen = calls(&b);
    assert_eq!(b.bench.release(&lease), Ok(Released));
    let before = files(&b, Platform::Ios, &sim);
    assert_eq!(twin.release(&lease), Err(DeviceError::Lost));
    assert_eq!(files(&b, Platform::Ios, &sim), before, "la seconde libération n'écrit rien");
    assert_eq!(calls(&b), seen);
    assert_eq!(twin.refresh(&lease, &UserGesture::explicit()).await, Err(DeviceError::Lost));
    assert!(twin.resume(&alice()).await.is_empty(), "plus rien à reprendre");
    let bobs = twin.reserve(&bob(), Platform::Ios, &sim).await.unwrap();
    assert_eq!((bobs.hold.origin, bobs.power), (StartOrigin::StartedElsewhere, Power::Running), "Bob trouve l'appareil allumé, démarré ailleurs");
    assert_eq!(b.bench.release(&lease), Err(DeviceError::Lost), "l'ancien bail ne libère pas celui de Bob");
    assert!(matches!(b.bench.ledger.read(Platform::Ios, &sim), Top::Held { hold, .. } if hold.holder == bob()));
    // Libération jamais lancée (Inser fermé avant le clic) : la réservation est toujours là.
    let pixel = b.bench.reserve(&alice(), Platform::Android, &id("Pixel_8_API_34")).await.unwrap().lease();
    drop(b.bench);
    assert_eq!(twin.resume(&alice()).await.into_iter().map(|r| r.unwrap().lease()).collect::<Vec<_>>(), vec![pixel]);
}

/// « Relire l'état » : un démarrage encore en cours devient visible sans passer par Libérer.
/// Ni démarrage ni arrêt ; un seul relevé par geste ; renouvelle à mi-échéance comme toute
/// action ; bail perdu et outil absent refusés.
#[tokio::test]
async fn u57f01_relire_l_etat_sans_effet() {
    let b = bench();
    let gesture = UserGesture::explicit();
    let sim = id("SIM-1");
    let lease = b.bench.reserve(&alice(), Platform::Ios, &sim).await.unwrap().lease();
    b.ios.set_power(&sim, Power::Booting);
    assert_eq!(b.bench.refresh(&lease, &gesture).await.unwrap().power, Power::Booting);
    b.ios.set_power(&sim, Power::Running);
    let before = b.ios.calls();
    let read = b.bench.refresh(&lease, &gesture).await.unwrap();
    assert_eq!((read.power, read.lease()), (Power::Running, lease.clone()));
    assert_eq!(b.ios.calls(), before + 1, "un seul relevé");
    assert_eq!((b.ios.boots(), b.ios.shutdowns()), (0, 0));
    // Rien n'est écrit tant que l'échéance est loin ; renouvelé à mi-échéance.
    let generation = read.generation;
    assert_eq!(b.bench.refresh(&lease, &gesture).await.unwrap().generation, generation);
    b.advance(RESERVATION_TTL / 2 + 1);
    let renewed = b.bench.refresh(&lease, &gesture).await.unwrap();
    assert_eq!((renewed.generation, renewed.lease()), (generation + 1, lease.clone()));
    b.ios.set_tool(ToolState::Missing);
    assert_eq!(b.bench.refresh(&lease, &gesture).await, Err(DeviceError::ToolMissing { platform: Platform::Ios, tool: "simctl".into() }));
    b.ios.set_tool(ToolState::Available);
    assert_eq!(b.bench.release(&lease), Ok(Released));
    assert_eq!(b.bench.refresh(&lease, &gesture).await, Err(DeviceError::Lost));
    assert_eq!((b.ios.boots(), b.ios.shutdowns(), b.ios.power(&sim)), (0, 0, Power::Running));
}

/// Une entrée telle que `main` l'écrivait après un démarrage par la session : origine, marque,
/// marque en attente. Elle se relit, se renouvelle (champs gardés tels quels) et se libère sans
/// appel d'outil.
#[tokio::test]
async fn u57f01_ancien_registre_avec_provenance() {
    let b = bench();
    let sim = id("SIM-1");
    let now = b.clock.load(Ordering::SeqCst);
    let dir = b._dir.path().join(Ledger::device_dir(Platform::Ios, &sim));
    std::fs::create_dir_all(&dir).unwrap();
    b.ios.restart(&sim);
    let seen = b.ios.list().await.unwrap().into_iter().find(|d| d.id == sim).unwrap().boot_marker.unwrap();
    let same = format!("\"{seen}\"");
    // Effacée sans condition à la première relecture, quels que soient la marque, l'attente, le
    // bail et l'état relevé : une version antérieure ouverte à côté ne peut plus la rattacher à un
    // démarrage fait par l'utilisateur (revues RU57F-R01 à R05).
    let marks = [(same.as_str(), false), ("\"autre-demarrage\"", false), ("null", true)];
    let powers = [Power::Running, Power::Booting, Power::Off, Power::Unknown];
    let cases = marks.into_iter().flat_map(|m| powers.into_iter().flat_map(move |p| [60, RESERVATION_TTL].map(|left| (m, p, left))));
    for (generation, ((marker, pending), power, left)) in (5u64..).zip(cases) {
        b.ios.set_power(&sim, power);
        let old = format!(
            r#"{{ "machine": "mac-a", "platform": "ios", "device": "SIM-1", "generation": {generation}, "event": {{ "Held": {{
  "holder": {{ "profile": "kernel", "session": "task-a" }}, "lease_id": 5, "device_name": "iPhone 15", "os_version": "17.5",
  "initial_power": "Off", "origin": "ThisSession", "boot_marker": {marker}, "marker_pending": {pending}, "app": "com.example.shop",
  "reserved_at": {now}, "expires_at": {} }} }} }}"#,
            now + left
        );
        std::fs::write(dir.join(format!("{generation:020}.json")), old).unwrap();
        let Top::Held { hold, .. } = b.bench.ledger.read(Platform::Ios, &sim) else { panic!("ancienne entrée illisible") };
        assert_eq!((hold.origin, hold.marker_pending, hold.releasing_until), (StartOrigin::ThisSession, pending, None));
        let resumed = b.bench.resume(&alice()).await;
        let [Ok(again)] = resumed.as_slice() else { panic!("reprise : {resumed:?}") };
        assert_eq!((again.generation, &again.hold.boot_marker, again.hold.marker_pending), (generation + 1, &None, false), "{marker} {power:?} {left}");
        let Top::Held { hold: in_ledger, .. } = b.bench.ledger.read(Platform::Ios, &sim) else { panic!() };
        assert_eq!(in_ledger, again.hold, "le journal dit la même chose");
        assert_eq!(again.hold.app, Some(AppId::new("com.example.shop")));
        let before = calls(&b);
        assert_eq!(b.bench.release(&again.lease()), Ok(Released));
        assert_eq!(calls(&b), before);
        // Pour le tour suivant : repartir d'un dossier neuf.
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
    }
    assert_eq!(b.ios.shutdowns(), 0);
}

/// Un ancien marqueur `releasing_until` non échu (libération avec arrêt lancée par une version
/// antérieure, peut-être morte) : même règle que `main`, ni plus ni moins. Tant qu'il court,
/// ni reprise, ni nouvelle réservation, ni libération ; échu, la relecture le lève et la
/// réservation revient à son détenteur. Aucune écriture nouvelle ne le contient.
#[tokio::test]
async fn u57f01_ancien_marqueur_meme_regle_que_main() {
    // Durée du marqueur sur `main` (`RELEASE_CLAIM_TTL`), constante retirée avec l'arrêt.
    const OLD_CLAIM_TTL: u64 = 5 * MINUTE;
    let b = bench();
    let sim = id("SIM-1");
    let lease = b.bench.reserve(&alice(), Platform::Ios, &sim).await.unwrap();
    b.bench.boot(&lease.lease(), &UserGesture::explicit()).await.unwrap();
    // L'ancienne réclamation, comme `main` l'écrivait : bail propre, marqueur à 300 s.
    let Top::Held { generation, mut hold } = b.bench.ledger.read(Platform::Ios, &sim) else { panic!() };
    let now = b.clock.load(Ordering::SeqCst);
    hold.lease_id = generation + 1;
    hold.expires_at = now + RESERVATION_TTL;
    hold.releasing_until = Some(now + OLD_CLAIM_TTL);
    b.bench.ledger.write("mac-a", Platform::Ios, &sim, generation + 1, LedgerEvent::Held(hold.clone())).unwrap();
    let claim = Lease { lease_id: generation + 1, ..lease.lease() };
    b.advance(OLD_CLAIM_TTL - 1);
    let before = files(&b, Platform::Ios, &sim);
    assert_eq!(b.twin().resume(&alice()).await, vec![Err((sim.clone(), DeviceError::Releasing))]);
    assert_eq!(b.twin().reserve(&alice(), Platform::Ios, &sim).await.unwrap_err(), DeviceError::Releasing);
    assert!(matches!(b.twin().reserve(&bob(), Platform::Ios, &sim).await, Err(DeviceError::HeldByOther { .. })));
    assert_eq!(b.bench.release(&claim), Err(DeviceError::Releasing), "même sous le bail de la réclamation");
    assert_eq!(b.bench.release(&lease.lease()), Err(DeviceError::Lost), "l'ancien bail a été remplacé par la réclamation");
    assert_eq!(files(&b, Platform::Ios, &sim), before, "aucune écriture tant que le marqueur court");
    // Échu à la seconde prévue : levé à la relecture, rendu au même détenteur, puis libéré.
    b.advance(1);
    let resumed = b.twin().resume(&alice()).await;
    let [Ok(again)] = resumed.as_slice() else { panic!("reprise après échéance : {resumed:?}") };
    assert_eq!((again.hold.releasing_until, again.lease()), (None, claim.clone()));
    assert_eq!(b.bench.release(&claim), Ok(Released));
    assert!(b.bench.reserve(&bob(), Platform::Ios, &sim).await.is_ok());
    let written: Vec<String> = files(&b, Platform::Ios, &sim).into_iter().map(|(_, bytes)| String::from_utf8(bytes).unwrap()).collect();
    assert!(written.iter().all(|w| !w.contains("releasing_until")), "{written:?}");
    assert_eq!((b.ios.shutdowns(), b.ios.power(&sim)), (0, Power::Running));
}

/// Abandonné sous un ancien marqueur (personne ne revient) : une autre session voit la
/// réservation expirer à `expires_at`, comme sur `main`, et peut la reprendre explicitement.
#[tokio::test]
async fn u57f01_ancien_marqueur_abandonne_reprise_a_l_echeance_de_main() {
    let b = bench();
    let sim = id("SIM-1");
    let lease = b.bench.reserve(&alice(), Platform::Ios, &sim).await.unwrap().lease();
    let Top::Held { generation, mut hold } = b.bench.ledger.read(Platform::Ios, &sim) else { panic!() };
    let now = b.clock.load(Ordering::SeqCst);
    hold.lease_id = generation + 1;
    hold.expires_at = now + RESERVATION_TTL;
    hold.releasing_until = Some(now + 5 * MINUTE);
    b.bench.ledger.write("mac-a", Platform::Ios, &sim, generation + 1, LedgerEvent::Held(hold)).unwrap();
    b.advance(RESERVATION_TTL - 1);
    assert!(matches!(b.bench.reserve(&bob(), Platform::Ios, &sim).await, Err(DeviceError::HeldByOther { .. })));
    b.advance(1);
    let DeviceError::ExpiredHeldByOther { generation } = b.bench.reserve(&bob(), Platform::Ios, &sim).await.unwrap_err() else { panic!() };
    let taken = b.bench.take_over_expired(&bob(), Platform::Ios, &sim, generation).await.unwrap();
    assert_eq!(taken.hold.releasing_until, None);
    assert_eq!(b.bench.release(&lease), Err(DeviceError::Lost));
    assert_eq!(b.bench.release(&taken.lease()), Ok(Released));
}
