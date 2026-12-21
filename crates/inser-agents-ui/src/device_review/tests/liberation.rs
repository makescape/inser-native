//! U57-F01 (US57, 57a) : la vue rendue en anglais et en français. « Libérer » demande une
//! confirmation sans appeler le service, ne promet aucun arrêt et n'affirme aucun état qu'il n'a
//! pas lu ; la réservation rendue, le message le dit. « Relire l'état » est offert partout où la
//! réservation est montrée, quel que soit l'état relu, ne part pas deux fois et n'a pas de
//! minuteur. Doublure privée, aucun outil exécuté ; contexte de test GPUI, pas un rendu réel.

use std::time::Duration;

use super::*;

const RELEASED: [&str; 2] = ["Reservation released. Inser did not shut the device down.", "Réservation libérée. Inser n’a pas éteint l’appareil."];
const REFRESH: [&str; 2] = ["Refresh state", "Relire l’état"];

fn some(texts: [&str; 2]) -> [Option<String>; 2] {
    texts.map(|t| Some(t.to_owned()))
}

/// Aucun mot qui affirmerait l'état de l'appareil ou promettrait un arrêt.
fn claims_nothing(text: &str) {
    let lower = text.to_lowercase();
    for word in ["running", "stopped", "stop it", "keeps", "allumé", "arrêt", "reste"] {
        assert!(!lower.contains(word), "« {word} » dans « {text} »");
    }
}

/// L'iPhone éteint réservé, jamais démarré : la libération ne dit pas qu'il reste allumé.
#[gpui_kit::test]
fn u57f01_vue_dialogue_et_message_sans_appel_d_outil(cx: &mut TestAppContext) {
    let r = mount(cx);
    click(&r, cx, "device-review-list");
    click(&r, cx, "device-review-device-1");
    assert_eq!(label(&r, cx, "device-review-target").as_deref(), Some("iPhone 15 · iOS 17.5 · Off · Reserved by this session"));
    let before = r.ios.calls();
    click(&r, cx, "device-review-release");
    assert_eq!(r.ios.calls(), before, "le dialogue ne relit rien");
    let text = both(&r, cx, "device-review-release-text");
    assert_eq!(
        text,
        some([
            "Release iPhone 15? Another session can then reserve it. Inser won’t shut it down.",
            "Libérer iPhone 15 ? Une autre session pourra ensuite le réserver. Inser ne l’éteindra pas.",
        ])
    );
    for t in text.iter().flatten() {
        claims_nothing(&t.replace("won’t shut it down", "").replace("ne l’éteindra pas", ""));
    }
    assert_eq!(both(&r, cx, "device-review-release-confirm"), some(["Release", "Libérer"]));
    assert_eq!(both(&r, cx, "device-review-release-cancel"), some(["Cancel", "Annuler"]));
    for gone in ["device-review-stop", "device-review-keep", "device-review-keep-reason", "device-review-refresh-state", "device-review-target"] {
        assert!(!present(&r, cx, gone), "{gone}");
    }
    // Annuler : retour à la réservation, inchangée.
    click(&r, cx, "device-review-release-cancel");
    assert_eq!(label(&r, cx, "device-review-target").as_deref(), Some("iPhone 15 · iOS 17.5 · Off · Reserved by this session"));
    assert!(present(&r, cx, "device-review-boot"));
    // Libérer, outil absent : la réservation est rendue quand même, sans aucun appel.
    *r.ios.tool.lock().unwrap() = ToolState::Missing;
    click(&r, cx, "device-review-release");
    click(&r, cx, "device-review-release-confirm");
    let done = both(&r, cx, "device-review-released");
    assert_eq!(done, some(RELEASED));
    for t in done.iter().flatten() {
        claims_nothing(t);
    }
    assert_eq!(r.ios.calls(), before, "aucun appel d'outil de « Libérer » à la fin");
    assert_eq!((r.ios.count("shutdown"), r.ios.devices.lock().unwrap()[0].power), (0, Power::Off));
    assert!(!present(&r, cx, "device-review-refresh-state"));
    click(&r, cx, "device-review-done");
    assert!(present(&r, cx, "device-review-list"));
    // Réservable de nouveau par une autre session.
    let bench = cx.update(|cx| device_bench(cx).unwrap());
    *r.ios.tool.lock().unwrap() = ToolState::Available;
    assert!(futures::executor::block_on(bench.reserve(&Holder::new("kernel", "t2"), Platform::Ios, &DeviceId::new("SIM-1"))).is_ok());
}

/// Bail repris par une autre session : la libération est refusée avec son motif, sans écrire.
#[gpui_kit::test]
fn u57f01_vue_liberation_refusee_bail_perdu(cx: &mut TestAppContext) {
    let r = mount(cx);
    reserve_running(&r, cx);
    r.clock.fetch_add(RESERVATION_TTL + 1, Ordering::SeqCst);
    let bench = cx.update(|cx| device_bench(cx).unwrap());
    let bob = Holder::new("kernel", "t2");
    let Err(DeviceError::ExpiredHeldByOther { generation }) = futures::executor::block_on(bench.reserve(&bob, Platform::Ios, &DeviceId::new("SIM-2"))) else { panic!() };
    futures::executor::block_on(bench.take_over_expired(&bob, Platform::Ios, &DeviceId::new("SIM-2"), generation)).unwrap();
    click(&r, cx, "device-review-release");
    click(&r, cx, "device-review-release-confirm");
    assert_eq!(
        both(&r, cx, "device-review-error"),
        some(["This reservation is no longer yours. Nothing was done to the device.", "Cette réservation n’est plus la tienne. Rien n’a été fait sur l’appareil."])
    );
    assert!(!present(&r, cx, "device-review-released"));
    assert!(matches!(futures::executor::block_on(bench.reserve(&Holder::new("kernel", "t1"), Platform::Ios, &DeviceId::new("SIM-2"))), Err(DeviceError::HeldByOther { .. })), "Bob reste détenteur");
}

/// « Relire l'état » dans chaque état relu (éteint, démarrage, allumé, inconnu) : offert, et
/// l'état affiché suit. Rien n'est démarré ni arrêté.
#[gpui_kit::test]
fn u57f01_vue_relire_l_etat_dans_chaque_etat(cx: &mut TestAppContext) {
    let r = mount(cx);
    reserve_running(&r, cx);
    assert_eq!(both(&r, cx, "device-review-refresh-state"), some(REFRESH));
    for power in [Power::Booting, Power::Off, Power::Unknown, Power::Running] {
        r.ios.with(&DeviceId::new("SIM-2"), |d| d.power = power).unwrap();
        click(&r, cx, "device-review-refresh-state");
        let shown = [Language::English, Language::French].map(|language| with_language(language, || format!("iPad Air · iOS 18.1 · {} · {}", power.label(), availability_label(inser_core::backend::devices::Availability::Mine))));
        assert_eq!(both(&r, cx, "device-review-target"), shown.map(Some), "{power:?}");
        assert_eq!(both(&r, cx, "device-review-refresh-state"), some(REFRESH), "{power:?}");
        assert!(present(&r, cx, "device-review-release"), "{power:?}");
        assert_eq!(present(&r, cx, "device-review-boot"), power == Power::Off, "{power:?} : « Démarrer » seulement éteint");
    }
    assert_eq!((r.ios.count("boot"), r.ios.count("shutdown")), (0, 0));
}

/// Offert aussi avec l'application ouverte et avec la pièce jointe, jamais pendant l'aperçu, le
/// dialogue, une demande en cours, ni quand la réservation doit être relue.
#[gpui_kit::test]
fn u57f01_vue_relire_l_etat_depuis_la_reservation_seulement(cx: &mut TestAppContext) {
    let r = mount(cx);
    reserve_running(&r, cx);
    click(&r, cx, "device-review-apps");
    click(&r, cx, "device-review-app-0");
    assert!(!present(&r, cx, "device-review-refresh-state"), "accord d'ouverture");
    click(&r, cx, "device-review-open-confirm");
    assert!(present(&r, cx, "device-review-capture"));
    assert_eq!(both(&r, cx, "device-review-refresh-state"), some(REFRESH), "application ouverte");
    click(&r, cx, "device-review-refresh-state");
    assert!(present(&r, cx, "device-review-capture"), "toujours prête à capturer");
    click(&r, cx, "device-review-capture");
    assert!(!present(&r, cx, "device-review-refresh-state"), "aperçu");
    click(&r, cx, "device-review-attach");
    assert!(present(&r, cx, "device-review-attached"));
    assert_eq!(both(&r, cx, "device-review-refresh-state"), some(REFRESH), "pièce jointe");
    click(&r, cx, "device-review-refresh-state");
    assert!(present(&r, cx, "device-review-attached") && present(&r, cx, "device-review-remove"), "la pièce reste retirable");
    click(&r, cx, "device-review-release");
    assert!(!present(&r, cx, "device-review-refresh-state"), "dialogue de libération");
    click(&r, cx, "device-review-release-cancel");
    r.view.update(cx, |v, cx| v.connection_lost(cx));
    assert!(present(&r, cx, "device-review-stale") && !present(&r, cx, "device-review-refresh-state"), "à relire d'abord");
    click(&r, cx, "device-review-resume");
    assert!(present(&r, cx, "device-review-refresh-state"));
}

/// Un double clic, puis un nouvel appel pendant la relecture : un seul relevé. Puis le temps
/// passe : aucun relevé de plus (pas de minuteur).
#[gpui_kit::test]
fn u57f01_vue_relire_l_etat_ne_part_pas_deux_fois_sans_minuteur(cx: &mut TestAppContext) {
    let r = mount(cx);
    reserve_running(&r, cx);
    let lists = r.ios.count("list");
    cx.update_window(r.window, |_, w, cx| w.double_click("device-review-refresh-state", cx)).unwrap();
    assert_eq!(both(&r, cx, "device-review-working"), some(["Reading the device state again…", "Relecture de l’état de l’appareil…"]));
    assert!(!present(&r, cx, "device-review-refresh-state") && !present(&r, cx, "device-review-release"));
    r.view.update(cx, |v, cx| v.refresh_state(cx));
    cx.run_until_parked();
    assert_eq!(r.ios.count("list"), lists + 1, "une seule relecture");
    assert!(present(&r, cx, "device-review-refresh-state"));
    cx.executor().advance_clock(Duration::from_secs(20 * 60));
    cx.run_until_parked();
    assert_eq!(r.ios.count("list"), lists + 1, "rien n'est relu sans geste");
    assert_eq!((r.ios.count("boot"), r.ios.count("shutdown")), (0, 0));
}
