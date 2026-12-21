//! U57-G01 (US57, 57b) : « Éteindre cet appareil » dans la vue, en anglais et en français, dans
//! chaque état : offert, question nominative, arrêt en cours, réservation rendue, arrêt non
//! confirmé, éteint mais non libéré, confirmation périmée, refus pendant un arrêt, ligne expirée
//! cliquable. U57-G02 : aucun « Éteindre » sur l'émulateur Android (une phrase le dit), question
//! qui distingue deux homonymes, nom changé. Le vrai service sur une doublure privée (aucun outil
//! exécuté), temps monotone factice ; l'arrêt tourne sur la tâche réelle du service. Contexte de
//! test GPUI, pas un rendu réel.

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt as _;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use inser_core::backend::devices::Top;

use super::*;

fn some(texts: [&str; 2]) -> [Option<String>; 2] {
    texts.map(|t| Some(t.to_owned()))
}

const SHUTDOWN: [&str; 2] = ["Shut down this device", "Éteindre cet appareil"];
const WORKING: [&str; 2] = ["Shutting the device down…", "Arrêt de l’appareil…"];
const UNCONFIRMED: [&str; 2] = ["Shutdown not confirmed. The reservation is kept: refresh the state, or release it.", "Arrêt non confirmé. La réservation est gardée : relis l’état ou libère-la."];

/// Laisse la tâche du service finir l'arrêt (elle tourne hors de l'exécuteur de test) et sa
/// réponse arriver à la vue.
fn settle(r: &Rig, cx: &mut TestAppContext) {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        cx.run_until_parked();
        let working = r.view.read_with(cx, |v, _| v.flow().is_some_and(DeviceFlow::is_working));
        if !working || Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn other_bench(r: &Rig) -> DeviceBench {
    let c = r.clock.clone();
    DeviceBench::new("mac-a", vec![r.ios.clone() as Arc<dyn DeviceAdapter>], Ledger::open(r._dir.path()), Arc::new(move || c.load(Ordering::SeqCst)))
}

/// L'iPad lancé par l'utilisateur : « Éteindre » offert, question nominative sans appel d'outil,
/// « Annuler » revient ; confirmé, une commande, « Appareil éteint. Réservation rendue. ».
/// Offert en démarrage, jamais éteint ni en état inconnu.
#[gpui_kit::test]
fn u57g01_vue_question_nominative_puis_reservation_rendue(cx: &mut TestAppContext) {
    let r = mount(cx);
    // L'arrêt tourne sur la tâche propre du service, un vrai fil : sa réponse réveille la vue
    // depuis ce fil.
    cx.executor().allow_parking();
    reserve_running(&r, cx);
    assert_eq!(both(&r, cx, "device-review-shutdown"), some(SHUTDOWN));
    let before = r.ios.calls();
    click(&r, cx, "device-review-shutdown");
    assert_eq!(r.ios.calls(), before, "la question ne relit rien");
    assert_eq!(
        both(&r, cx, "device-review-shutdown-text"),
        some([
            "Shut down iPad Air (iOS 18.1, ID SIM-2)? It will be shut down even if you or another program started it. The reservation will be released.",
            "Éteindre iPad Air (iOS 18.1, identifiant SIM-2) ? Il sera éteint même si toi ou un autre programme l’avez démarré. La réservation sera rendue.",
        ])
    );
    assert_eq!(both(&r, cx, "device-review-shutdown-confirm"), some(["Shut down", "Éteindre"]));
    assert_eq!(both(&r, cx, "device-review-shutdown-cancel"), some(["Cancel", "Annuler"]));
    for gone in ["device-review-shutdown", "device-review-release", "device-review-refresh-state"] {
        assert!(!present(&r, cx, gone), "{gone}");
    }
    click(&r, cx, "device-review-shutdown-cancel");
    assert_eq!(label(&r, cx, "device-review-target").as_deref(), Some("iPad Air · iOS 18.1 · Running · Reserved by this session"));
    assert_eq!(r.ios.count("shutdown"), 0);
    click(&r, cx, "device-review-shutdown");
    click(&r, cx, "device-review-shutdown-confirm");
    settle(&r, cx);
    assert_eq!(both(&r, cx, "device-review-stopped"), some(["Device shut down. Reservation released.", "Appareil éteint. Réservation rendue."]));
    for gone in ["device-review-refresh-state", "device-review-release", "device-review-target", "device-review-shutdown"] {
        assert!(!present(&r, cx, gone), "{gone}");
    }
    assert_eq!((r.ios.count("shutdown"), r.ios.devices.lock().unwrap()[1].power), (1, Power::Off));
    click(&r, cx, "device-review-done");
    assert!(present(&r, cx, "device-review-list"));
    assert!(futures::executor::block_on(other_bench(&r).reserve(&Holder::new("kernel", "t2"), Platform::Ios, &DeviceId::new("SIM-2"))).is_ok(), "rendue");
    // L'iPhone éteint : pas offert ; en démarrage : offert ; état inconnu : pas offert.
    click(&r, cx, "device-review-list");
    click(&r, cx, "device-review-device-1");
    assert!(!present(&r, cx, "device-review-shutdown"), "éteint");
    for (power, offered) in [(Power::Booting, true), (Power::Unknown, false), (Power::Running, true)] {
        r.ios.with(&DeviceId::new("SIM-1"), |d| d.power = power).unwrap();
        click(&r, cx, "device-review-refresh-state");
        assert_eq!(present(&r, cx, "device-review-shutdown"), offered, "{power:?}");
    }
    assert_eq!(r.ios.count("shutdown"), 1);
}

/// Code de fin nul sans extinction : « Arrêt non confirmé », la réservation reste montrée avec
/// « Relire l'état », « Libérer » et « Retour », sans nouvel « Éteindre » ; relue, le geste
/// revient. Puis `Off` constaté mais réservation non écrite : « Appareil éteint, réservation non
/// libérée », libérable.
#[gpui_kit::test]
fn u57g01_vue_arret_non_confirme_puis_eteint_non_libere(cx: &mut TestAppContext) {
    let r = mount(cx);
    // L'arrêt tourne sur la tâche propre du service, un vrai fil : sa réponse réveille la vue
    // depuis ce fil.
    cx.executor().allow_parking();
    reserve_running(&r, cx);
    *r.ios.stop_leaves.lock().unwrap() = Some(Power::Running);
    click(&r, cx, "device-review-shutdown");
    click(&r, cx, "device-review-shutdown-confirm");
    settle(&r, cx);
    assert_eq!(both(&r, cx, "device-review-stopped"), some(UNCONFIRMED));
    assert_eq!(both(&r, cx, "device-review-target"), some(["iPad Air · iOS 18.1 · Running · Reserved by this session", "iPad Air · iOS 18.1 · Allumé · Réservé par cette session"]));
    assert_eq!(both(&r, cx, "device-review-refresh-state"), some(["Refresh state", "Relire l’état"]));
    assert_eq!(both(&r, cx, "device-review-release"), some(["Release", "Libérer"]));
    assert_eq!(both(&r, cx, "device-review-back"), some(["Back", "Retour"]));
    assert!(!present(&r, cx, "device-review-shutdown"), "aucune seconde commande depuis le compte rendu");
    assert_eq!(r.ios.count("shutdown"), 1);
    click(&r, cx, "device-review-refresh-state");
    assert!(present(&r, cx, "device-review-shutdown"), "relue allumée : un nouveau geste confirmé est possible");
    // `Off` constaté, mais le journal refuse l'écriture (permissions Unix).
    #[cfg(unix)]
    eteint_non_libere(&r, cx);
}

#[cfg(unix)]
fn eteint_non_libere(r: &Rig, cx: &mut TestAppContext) {
    let journal = r._dir.path().join(Ledger::device_dir(Platform::Ios, &DeviceId::new("SIM-2")));
    let locked = journal.clone();
    *r.ios.on_stop.lock().unwrap() = Some(Box::new(move || std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)).unwrap()));
    click(r, cx, "device-review-shutdown");
    click(r, cx, "device-review-shutdown-confirm");
    settle(r, cx);
    std::fs::set_permissions(&journal, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(
        both(r, cx, "device-review-stopped"),
        some([
            "Device shut down, reservation not released. Release it so another session can use it.",
            "Appareil éteint, réservation non libérée. Libère-la pour qu’une autre session puisse l’utiliser.",
        ])
    );
    assert_eq!(label(r, cx, "device-review-target").as_deref(), Some("iPad Air · iOS 18.1 · Off · Reserved by this session"));
    assert_eq!(r.ios.count("shutdown"), 2);
    click(r, cx, "device-review-release");
    click(r, cx, "device-review-release-confirm");
    assert_eq!(label(r, cx, "device-review-released").as_deref(), Some("Reservation released. Inser did not shut the device down."));
}

/// Commande lente : la vue montre l'arrêt en cours ; la session est quittée (le parcours de t1
/// ne l'attend plus). Depuis une autre session, la ligne, expirée, est cliquable mais refusée
/// « en cours d'arrêt » ; au retour dans t1, la relecture l'est aussi. La tâche du service finit
/// seule et rend la réservation ; la cible redevient réservable.
#[gpui_kit::test]
fn u57g01_vue_refus_pendant_l_arret_et_vue_quittee(cx: &mut TestAppContext) {
    const STOPPING: [&str; 2] = ["A shutdown tool is still running for this device. Nothing was done; check again in a moment. If this lasts, a leftover simctl process is holding the device: quit it in Activity Monitor, then check again.", "Un outil d’arrêt est encore en cours pour cet appareil. Rien n’a été fait ; vérifie de nouveau dans un instant. Si cela dure, un processus simctl resté actif garde l’appareil : quitte-le dans le Moniteur d’activité, puis vérifie de nouveau."];
    let r = mount(cx);
    cx.executor().allow_parking();
    reserve_running(&r, cx);
    let (started_tx, started) = mpsc::channel();
    let (go, go_rx) = mpsc::channel::<()>();
    *r.ios.on_stop.lock().unwrap() = Some(Box::new(move || {
        let _ = started_tx.send(());
        let _ = go_rx.recv();
    }));
    click(&r, cx, "device-review-shutdown");
    click(&r, cx, "device-review-shutdown-confirm");
    assert!(started.recv_timeout(Duration::from_secs(60)).is_ok(), "commande lancée");
    cx.run_until_parked();
    assert_eq!(both(&r, cx, "device-review-working"), some(WORKING));
    // La session t1 est quittée : sa vue de l'arrêt disparaît. Plus tard, son bail paraît échu.
    let d2 = dest("t2", cx);
    r.view.update(cx, |v, cx| v.set_session(d2, Holder::new("kernel", "t2"), "Fil 2", cx));
    r.clock.fetch_add(RESERVATION_TTL + 1, Ordering::SeqCst);
    click(&r, cx, "device-review-list");
    click(&r, cx, "device-review-device-0");
    assert_eq!(both(&r, cx, "device-review-error"), some(STOPPING));
    assert!(present(&r, cx, "device-review-choice-check") && !present(&r, cx, "device-review-choice-take-over"));
    let d1 = dest("t1", cx);
    r.view.update(cx, |v, cx| v.set_session(d1, Holder::new("kernel", "t1"), "Fil 1", cx));
    click(&r, cx, "device-review-resume");
    assert_eq!(both(&r, cx, "device-review-error"), some(STOPPING), "relecture au retour : refusée aussi");
    let ledger = Ledger::open(r._dir.path());
    assert!(matches!(ledger.read(Platform::Ios, &DeviceId::new("SIM-2")), Top::Held { .. }), "rien d'écrit pendant la commande");
    go.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    while !matches!(ledger.read(Platform::Ios, &DeviceId::new("SIM-2")), Top::Released { .. }) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(matches!(ledger.read(Platform::Ios, &DeviceId::new("SIM-2")), Top::Released { .. }), "la tâche du service a fini sans la vue");
    let free = || futures::executor::block_on(other_bench(&r).refresh(&inser_core::backend::devices::Lease { platform: Platform::Ios, device: DeviceId::new("SIM-2"), holder: Holder::new("kernel", "t1"), lease_id: 0 }, &UserGesture::explicit()));
    let deadline = Instant::now() + Duration::from_secs(60);
    while free() == Err(DeviceError::Stopping) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(free(), Err(DeviceError::Lost), "verrou rendu");
    cx.run_until_parked();
    let d2 = dest("t2", cx);
    r.view.update(cx, |v, cx| v.set_session(d2, Holder::new("kernel", "t2"), "Fil 2", cx));
    click(&r, cx, "device-review-choice-check");
    click(&r, cx, "device-review-device-0");
    assert_eq!(label(&r, cx, "device-review-target").as_deref(), Some("iPad Air · iOS 18.1 · Off · Reserved by this session"));
    assert_eq!(r.ios.count("shutdown"), 1);
}

/// La confirmation est périmée par un renouvellement fait ailleurs : refus, motif FR et EN,
/// aucune commande, réservation gardée ; relue, une nouvelle décision éteint.
#[gpui_kit::test]
fn u57g01_vue_confirmation_perimee(cx: &mut TestAppContext) {
    let r = mount(cx);
    // L'arrêt tourne sur la tâche propre du service, un vrai fil : sa réponse réveille la vue
    // depuis ce fil.
    cx.executor().allow_parking();
    reserve_running(&r, cx);
    click(&r, cx, "device-review-shutdown");
    r.clock.fetch_add(8 * 60, Ordering::SeqCst);
    let lease = r.view.read_with(cx, |v, _| v.flow().unwrap().lease().unwrap());
    futures::executor::block_on(other_bench(&r).refresh(&lease, &UserGesture::explicit())).unwrap();
    click(&r, cx, "device-review-shutdown-confirm");
    settle(&r, cx);
    assert_eq!(
        both(&r, cx, "device-review-error"),
        some([
            "The device or its reservation changed since you confirmed. Nothing was sent to the device; refresh the state, then decide again.",
            "L’appareil ou sa réservation a changé depuis ta confirmation. Rien n’a été envoyé à l’appareil ; relis l’état, puis décide de nouveau.",
        ])
    );
    assert_eq!(r.ios.count("shutdown"), 0);
    click(&r, cx, "device-review-back");
    click(&r, cx, "device-review-refresh-state");
    click(&r, cx, "device-review-shutdown");
    click(&r, cx, "device-review-shutdown-confirm");
    settle(&r, cx);
    assert_eq!(label(&r, cx, "device-review-stopped").as_deref(), Some("Device shut down. Reservation released."));
    assert_eq!(r.ios.count("shutdown"), 1);
}

/// La réservation expirée d'une autre session est cliquable dans la liste ; la reprise reste un
/// geste explicite, après le refus qui la relit.
#[gpui_kit::test]
fn u57g01_vue_ligne_expiree_cliquable_reprise_explicite(cx: &mut TestAppContext) {
    let r = mount(cx);
    // L'arrêt tourne sur la tâche propre du service, un vrai fil : sa réponse réveille la vue
    // depuis ce fil.
    cx.executor().allow_parking();
    reserve_running(&r, cx);
    r.clock.fetch_add(RESERVATION_TTL + 1, Ordering::SeqCst);
    let d2 = dest("t2", cx);
    r.view.update(cx, |v, cx| v.set_session(d2, Holder::new("kernel", "t2"), "Fil 2", cx));
    click(&r, cx, "device-review-list");
    assert_eq!(
        both(&r, cx, "device-review-device-0"),
        some(["iPad Air · iOS 18.1 · Running · Another session’s reservation expired", "iPad Air · iOS 18.1 · Allumé · Réservation d’une autre session expirée"])
    );
    let disabled = cx.update_window(r.window, |_, w, cx| {
        w.render_frame(cx);
        w.find("device-review-device-0").disabled()
    });
    assert_ne!(disabled.unwrap(), Some(true), "cliquable");
    click(&r, cx, "device-review-device-0");
    assert!(label(&r, cx, "device-review-error").unwrap().starts_with("Another session’s reservation expired."));
    assert_eq!(both(&r, cx, "device-review-choice-take-over"), some(["Use this expired reservation", "Reprendre cette réservation expirée"]));
    click(&r, cx, "device-review-choice-take-over");
    assert_eq!(label(&r, cx, "device-review-target").as_deref(), Some("iPad Air · iOS 18.1 · Running · Reserved by this session"));
}

const ROWS: [&str; 4] = ["device-review-device-0", "device-review-device-1", "device-review-device-2", "device-review-device-3"];

/// Les lignes de la liste dont le libellé commence par `name`.
fn rows(r: &Rig, cx: &mut TestAppContext, name: &str) -> Vec<&'static str> {
    ROWS.into_iter().filter(|id| label(r, cx, id).is_some_and(|l| l.starts_with(name))).collect()
}

/// U57-G02 · décision 1 : l'émulateur Android allumé et réservé n'offre pas « Éteindre » ; une
/// phrase dit de l'éteindre depuis sa propre fenêtre, puis « Relire l'état » ou « Libérer », en
/// anglais et en français, réservé comme application ouverte. Éteint depuis sa fenêtre et relu,
/// la phrase disparaît ; libéré sans aucune commande d'arrêt.
#[gpui_kit::test]
fn u57g02_vue_android_sans_eteindre(cx: &mut TestAppContext) {
    const ELSEWHERE: [&str; 2] = [
        "Inser doesn’t shut down Android emulators: shut it down from its own window, then choose “Refresh state” or “Release”.",
        "Inser n’éteint pas les émulateurs Android : éteins-le depuis sa propre fenêtre, puis choisis « Relire l’état » ou « Libérer ».",
    ];
    let r = mount(cx);
    r.android.with(&DeviceId::new("Pixel_8"), |d| d.power = Power::Running).unwrap();
    click(&r, cx, "device-review-list");
    let row = rows(&r, cx, "Pixel 8");
    assert_eq!(row.len(), 1, "{row:?}");
    click(&r, cx, row[0]);
    assert!(label(&r, cx, "device-review-target").unwrap().starts_with("Pixel 8 · Android"));
    assert!(!present(&r, cx, "device-review-shutdown"), "pas de bouton");
    assert_eq!(both(&r, cx, "device-review-shutdown-elsewhere"), some(ELSEWHERE));
    assert_eq!(both(&r, cx, "device-review-refresh-state"), some(["Refresh state", "Relire l’état"]));
    assert_eq!(both(&r, cx, "device-review-release"), some(["Release", "Libérer"]));
    // Application ouverte : toujours aucun bouton, la même phrase.
    click(&r, cx, "device-review-apps");
    click(&r, cx, "device-review-app-0");
    click(&r, cx, "device-review-open-confirm");
    assert!(present(&r, cx, "device-review-capture"));
    assert!(!present(&r, cx, "device-review-shutdown"));
    assert_eq!(both(&r, cx, "device-review-shutdown-elsewhere"), some(ELSEWHERE));
    // Éteint depuis sa fenêtre, relu : plus de phrase ; « Libérer » rend la réservation.
    r.android.with(&DeviceId::new("Pixel_8"), |d| d.power = Power::Off).unwrap();
    click(&r, cx, "device-review-refresh-state");
    assert!(label(&r, cx, "device-review-target").unwrap().contains("Off"));
    assert!(!present(&r, cx, "device-review-shutdown-elsewhere") && !present(&r, cx, "device-review-shutdown"));
    click(&r, cx, "device-review-release");
    click(&r, cx, "device-review-release-confirm");
    assert_eq!(label(&r, cx, "device-review-released").as_deref(), Some("Reservation released. Inser did not shut the device down."));
    assert_eq!(r.android.count("shutdown"), 0, "aucune commande d'arrêt");
    // Le simulateur iOS allumé garde son bouton, sans la phrase.
    click(&r, cx, "device-review-done");
    reserve_running(&r, cx);
    assert!(present(&r, cx, "device-review-shutdown") && !present(&r, cx, "device-review-shutdown-elsewhere"));
}

/// U57-G02 · décision 3 : deux simulateurs homonymes (« iPad Air », iOS 18.1) se distinguent dans
/// la question par la fin de leur UDID, en anglais et en français.
#[gpui_kit::test]
fn u57g02_vue_homonymes_distingues_dans_la_question(cx: &mut TestAppContext) {
    let r = mount(cx);
    r.ios.devices.lock().unwrap().push(Fake { id: "0F1E2D3C-0000-4000-8000-0000000000A3", name: "iPad Air", os: "18.1", power: Power::Running, marker: 3, screen: (12, 8) });
    let mut questions = Vec::new();
    for n in 0..2 {
        click(&r, cx, "device-review-list");
        let twins = rows(&r, cx, "iPad Air");
        assert_eq!(twins.len(), 2, "{twins:?}");
        click(&r, cx, twins[n]);
        click(&r, cx, "device-review-shutdown");
        questions.push(both(&r, cx, "device-review-shutdown-text"));
        click(&r, cx, "device-review-shutdown-cancel");
        click(&r, cx, "device-review-release");
        click(&r, cx, "device-review-release-confirm");
        click(&r, cx, "device-review-done");
    }
    let expected = |id: &str, fr_id: &str| {
        [
            Some(format!("Shut down iPad Air (iOS 18.1, ID {id})? It will be shut down even if you or another program started it. The reservation will be released.")),
            Some(format!("Éteindre iPad Air (iOS 18.1, identifiant {fr_id}) ? Il sera éteint même si toi ou un autre programme l’avez démarré. La réservation sera rendue.")),
        ]
    };
    questions.sort();
    let mut wanted = vec![expected("SIM-2", "SIM-2"), expected("…0000A3", "…0000A3")];
    wanted.sort();
    assert_eq!(questions, wanted);
    assert_eq!(r.ios.count("shutdown"), 0);
}

/// U57-G02 · décision 3 : le simulateur est renommé après la question. Confirmé, l'accord (UDID et
/// nom montrés) est périmé : refus sans commande, motif en anglais et en français. Relue, la
/// question montre le nouveau nom, et la confirmation éteint.
#[gpui_kit::test]
fn u57g02_vue_nom_change_perime_puis_nouveau_nom(cx: &mut TestAppContext) {
    let r = mount(cx);
    cx.executor().allow_parking();
    reserve_running(&r, cx);
    click(&r, cx, "device-review-shutdown");
    assert!(label(&r, cx, "device-review-shutdown-text").unwrap().starts_with("Shut down iPad Air (iOS 18.1, ID SIM-2)?"));
    r.ios.with(&DeviceId::new("SIM-2"), |d| d.name = "iPad Air (recette)").unwrap();
    click(&r, cx, "device-review-shutdown-confirm");
    settle(&r, cx);
    assert_eq!(
        both(&r, cx, "device-review-error"),
        some([
            "The device or its reservation changed since you confirmed. Nothing was sent to the device; refresh the state, then decide again.",
            "L’appareil ou sa réservation a changé depuis ta confirmation. Rien n’a été envoyé à l’appareil ; relis l’état, puis décide de nouveau.",
        ])
    );
    assert_eq!(r.ios.count("shutdown"), 0, "aucune commande");
    click(&r, cx, "device-review-back");
    click(&r, cx, "device-review-refresh-state");
    assert_eq!(label(&r, cx, "device-review-target").as_deref(), Some("iPad Air (recette) · iOS 18.1 · Running · Reserved by this session"));
    click(&r, cx, "device-review-shutdown");
    assert_eq!(
        both(&r, cx, "device-review-shutdown-text"),
        some([
            "Shut down iPad Air (recette) (iOS 18.1, ID SIM-2)? It will be shut down even if you or another program started it. The reservation will be released.",
            "Éteindre iPad Air (recette) (iOS 18.1, identifiant SIM-2) ? Il sera éteint même si toi ou un autre programme l’avez démarré. La réservation sera rendue.",
        ])
    );
    click(&r, cx, "device-review-shutdown-confirm");
    settle(&r, cx);
    assert_eq!(label(&r, cx, "device-review-stopped").as_deref(), Some("Device shut down. Reservation released."));
    assert_eq!(r.ios.count("shutdown"), 1);
}

const STALE: [&str; 2] = [
    "The device or its reservation changed since you confirmed. Nothing was sent to the device; refresh the state, then decide again.",
    "L’appareil ou sa réservation a changé depuis ta confirmation. Rien n’a été envoyé à l’appareil ; relis l’état, puis décide de nouveau.",
];
const VIEW_CHANGED: [&str; 2] = ["The view changed before your click was handled. Nothing was sent or changed.", "L’affichage a changé avant que ton clic soit traité. Rien n’a été envoyé ni modifié."];

/// Clique `id` sur la trame dessinée maintenant, mais `meanwhile` passe entre l'appui et le
/// relâchement, sans nouvelle trame : le gestionnaire appelé est celui de la trame montrée au clic,
/// comme un clic en file traité après un changement de session.
fn click_on_shown_frame(r: &Rig, cx: &mut TestAppContext, id: &'static str, meanwhile: impl FnOnce(&mut DeviceReview, &mut Context<DeviceReview>)) {
    use gpui_kit::InputEvent as _;
    let view = r.view.clone();
    cx.update_window(r.window, |_, w, cx| {
        w.render_frame(cx);
        let position = w.find(id).bounds().center();
        let modifiers = gpui_kit::Modifiers::default();
        let button = gpui_kit::MouseButton::Left;
        w.dispatch_event(gpui_kit::MouseMoveEvent { position, pressed_button: None, modifiers }.to_platform_input(), cx);
        w.dispatch_event(gpui_kit::MouseDownEvent { button, position, modifiers, click_count: 1, first_mouse: false }.to_platform_input(), cx);
        view.update(cx, meanwhile);
        w.dispatch_event(gpui_kit::MouseUpEvent { button, position, modifiers, click_count: 1 }.to_platform_input(), cx);
    })
    .unwrap();
    cx.run_until_parked();
}

/// U57-G03 · constat 1, scénario exact de la revue, dans la vraie vue à deux sessions. B (t2) a
/// ouvert la question d'arrêt de l'iPhone qu'elle a démarré ; elle est quittée pendant la question.
/// A (t1) réserve l'iPad, ouvre sa question ; le clic sur « Éteindre » de A est traité après le
/// retour à B. Refus sans commande (ni pour A ni pour B), motif de confirmation périmée ; les deux
/// réservations restent, à relire ; une nouvelle décision sur A éteint seulement l'iPad.
#[gpui_kit::test]
fn u57g03_vue_clic_de_a_traite_apres_le_retour_a_b(cx: &mut TestAppContext) {
    let r = mount(cx);
    cx.executor().allow_parking();
    let (d1, d2) = (dest("t1", cx), dest("t2", cx));
    // B : l'iPhone, réservé puis démarré par la session, question d'arrêt ouverte.
    r.view.update(cx, |v, cx| v.set_session(d2.clone(), Holder::new("kernel", "t2"), "Fil 2", cx));
    click(&r, cx, "device-review-list");
    let row = rows(&r, cx, "iPhone 15");
    click(&r, cx, row[0]);
    click(&r, cx, "device-review-boot");
    click(&r, cx, "device-review-shutdown");
    assert!(label(&r, cx, "device-review-shutdown-text").unwrap().starts_with("Shut down iPhone 15 (iOS 17.5, ID SIM-1)?"));
    // B quittée pendant la question ; A : l'iPad, question d'arrêt ouverte.
    r.view.update(cx, |v, cx| v.set_session(d1.clone(), Holder::new("kernel", "t1"), "Fil 1", cx));
    reserve_running(&r, cx);
    click(&r, cx, "device-review-shutdown");
    assert!(label(&r, cx, "device-review-shutdown-text").unwrap().starts_with("Shut down iPad Air (iOS 18.1, ID SIM-2)?"));
    // Le clic sur « Éteindre » de A, traité après le retour à B.
    click_on_shown_frame(&r, cx, "device-review-shutdown-confirm", |v, cx| v.set_session(d2.clone(), Holder::new("kernel", "t2"), "Fil 2", cx));
    settle(&r, cx);
    assert_eq!(r.ios.count("shutdown"), 0, "aucune commande, ni pour B ni pour A");
    assert_eq!(label(&r, cx, "device-review-notice").as_deref(), Some(STALE[0]));
    let powers = || r.ios.devices.lock().unwrap().iter().map(|d| d.power).collect::<Vec<_>>();
    assert_eq!(powers(), [Power::Running, Power::Running]);
    let ledger = Ledger::open(r._dir.path());
    for (device, task) in [("SIM-1", "t2"), ("SIM-2", "t1")] {
        assert!(matches!(ledger.read(Platform::Ios, &DeviceId::new(device)), Top::Held { hold, .. } if hold.holder == Holder::new("kernel", task)), "{device} toujours à {task}");
    }
    // B est toujours à relire ; relue, sa question a disparu, l'iPhone reste réservé et allumé.
    assert!(present(&r, cx, "device-review-stale") && !present(&r, cx, "device-review-shutdown-confirm"));
    click(&r, cx, "device-review-resume");
    assert_eq!(label(&r, cx, "device-review-target").as_deref(), Some("iPhone 15 · iOS 17.5 · Running · Reserved by this session"));
    assert!(!present(&r, cx, "device-review-shutdown-text"));
    // A, relue, puis une nouvelle décision : seul l'iPad s'éteint.
    r.view.update(cx, |v, cx| v.set_session(d1, Holder::new("kernel", "t1"), "Fil 1", cx));
    click(&r, cx, "device-review-resume");
    click(&r, cx, "device-review-shutdown");
    click(&r, cx, "device-review-shutdown-confirm");
    settle(&r, cx);
    assert_eq!(label(&r, cx, "device-review-stopped").as_deref(), Some("Device shut down. Reservation released."));
    assert_eq!((r.ios.count("shutdown"), powers()), (1, vec![Power::Running, Power::Off]));
}

/// U57-G03 · constat 1, même session : la connexion se perd entre l'affichage de la question et
/// le traitement du clic. Refus sans commande, motif de confirmation périmée en anglais et en
/// français (le motif est écrit dans la langue du clic).
#[gpui_kit::test]
fn u57g03_vue_connexion_perdue_avant_le_clic(cx: &mut TestAppContext) {
    let r = mount(cx);
    cx.executor().allow_parking();
    reserve_running(&r, cx);
    for (language, expected) in [(Language::English, STALE[0]), (Language::French, STALE[1])] {
        click(&r, cx, "device-review-shutdown");
        with_language(language, || click_on_shown_frame(&r, cx, "device-review-shutdown-confirm", |v, cx| v.connection_lost(cx)));
        settle(&r, cx);
        assert_eq!(r.ios.count("shutdown"), 0, "{language:?} : aucune commande");
        assert_eq!(label(&r, cx, "device-review-notice").as_deref(), Some(expected));
        assert!(present(&r, cx, "device-review-stale"));
        click(&r, cx, "device-review-resume");
        assert_eq!(label(&r, cx, "device-review-target").as_deref(), Some("iPad Air · iOS 18.1 · Running · Reserved by this session"));
    }
}

/// U57-G03 · constat 1, les autres gestes qui écrivent : « Libérer » confirmé sur A, traité après
/// le retour à B (qui avait ouvert sa propre confirmation de libération), ne rend aucune des deux
/// réservations ; une ligne de la liste de A, cliquée puis traitée dans B (sans réservation), ne
/// réserve rien pour B. Motif en anglais et en français.
#[gpui_kit::test]
fn u57g03_vue_gestes_qui_ecrivent_lies_a_la_trame_montree(cx: &mut TestAppContext) {
    let r = mount(cx);
    let (d1, d2) = (dest("t1", cx), dest("t2", cx));
    let ledger = Ledger::open(r._dir.path());
    let held_by = |device: &str, task: &str| matches!(ledger.read(Platform::Ios, &DeviceId::new(device)), Top::Held { hold, .. } if hold.holder == Holder::new("kernel", task));
    // B : l'iPhone réservé, confirmation de libération ouverte, puis quittée.
    r.view.update(cx, |v, cx| v.set_session(d2.clone(), Holder::new("kernel", "t2"), "Fil 2", cx));
    click(&r, cx, "device-review-list");
    let row = rows(&r, cx, "iPhone 15");
    click(&r, cx, row[0]);
    click(&r, cx, "device-review-release");
    assert!(present(&r, cx, "device-review-release-confirm"));
    // A : l'iPad réservé, confirmation de libération ; le clic est traité après le retour à B.
    r.view.update(cx, |v, cx| v.set_session(d1.clone(), Holder::new("kernel", "t1"), "Fil 1", cx));
    reserve_running(&r, cx);
    click(&r, cx, "device-review-release");
    with_language(Language::French, || click_on_shown_frame(&r, cx, "device-review-release-confirm", |v, cx| v.set_session(d2.clone(), Holder::new("kernel", "t2"), "Fil 2", cx)));
    assert!(held_by("SIM-1", "t2") && held_by("SIM-2", "t1"), "rien n'est rendu");
    assert_eq!(label(&r, cx, "device-review-notice").as_deref(), Some(VIEW_CHANGED[1]));
    assert!(!present(&r, cx, "device-review-released"));
    // B relue puis libérée ; A ensuite : sa liste, une ligne cliquée puis traitée dans B.
    click(&r, cx, "device-review-resume");
    click(&r, cx, "device-review-release");
    click(&r, cx, "device-review-release-confirm");
    click(&r, cx, "device-review-done");
    assert!(!held_by("SIM-1", "t2"));
    r.view.update(cx, |v, cx| v.set_session(d1, Holder::new("kernel", "t1"), "Fil 1", cx));
    click(&r, cx, "device-review-resume");
    click(&r, cx, "device-review-release");
    click(&r, cx, "device-review-release-confirm");
    click(&r, cx, "device-review-done");
    click(&r, cx, "device-review-list");
    let row = rows(&r, cx, "iPhone 15");
    click_on_shown_frame(&r, cx, row[0], |v, cx| v.set_session(d2.clone(), Holder::new("kernel", "t2"), "Fil 2", cx));
    assert!(matches!(ledger.read(Platform::Ios, &DeviceId::new("SIM-1")), Top::Released { .. }), "rien réservé pour B");
    assert_eq!(label(&r, cx, "device-review-notice").as_deref(), Some(VIEW_CHANGED[0]));
    assert_eq!(r.ios.count("shutdown"), 0);
}

/// Appuie sur `id` dans la trame dessinée maintenant ; `meanwhile` passe ensuite (il peut laisser
/// le service répondre), puis une NOUVELLE trame est dessinée et le bouton est relâché au même
/// endroit, sur un bouton de même identifiant de test. Rend vrai si un bouton `id` occupait
/// encore cet endroit dans la nouvelle trame (le scénario a bien eu lieu).
fn press_render_release(r: &Rig, cx: &mut TestAppContext, id: &'static str, meanwhile: impl FnOnce(&Rig, &mut TestAppContext)) -> bool {
    use gpui_kit::InputEvent as _;
    let modifiers = gpui_kit::Modifiers::default();
    let button = gpui_kit::MouseButton::Left;
    let position = cx
        .update_window(r.window, |_, w, cx| {
            w.render_frame(cx);
            let position = w.find(id).bounds().center();
            w.dispatch_event(gpui_kit::MouseMoveEvent { position, pressed_button: None, modifiers }.to_platform_input(), cx);
            w.dispatch_event(gpui_kit::MouseDownEvent { button, position, modifiers, click_count: 1, first_mouse: false }.to_platform_input(), cx);
            position
        })
        .unwrap();
    meanwhile(r, cx);
    cx.run_until_parked();
    let same_place = cx
        .update_window(r.window, |_, w, cx| {
            w.render_frame(cx);
            let same_place = w.try_find(id).is_some_and(|n| n.bounds().contains(&position));
            w.dispatch_event(gpui_kit::MouseUpEvent { button, position, modifiers, click_count: 1 }.to_platform_input(), cx);
            same_place
        })
        .unwrap();
    cx.run_until_parked();
    same_place
}

/// U57-G04 · point 1, réserver, scénario exact de la revue : appui sur la ligne 0 de A, passage à
/// B dont la liste diffère, nouveau rendu, relâchement sur la ligne 0 de B. L'identité du bouton
/// porte la session et l'appareil : l'appui de A ne se termine pas sur B, rien n'est réservé.
#[gpui_kit::test]
fn u57g04_vue_appui_sur_a_relache_sur_b_apres_rendu_reserver(cx: &mut TestAppContext) {
    let r = mount(cx);
    let (d1, d2) = (dest("t1", cx), dest("t2", cx));
    let ledger = Ledger::open(r._dir.path());
    // B liste d'abord : iPad Air en ligne 0.
    r.view.update(cx, |v, cx| v.set_session(d2.clone(), Holder::new("kernel", "t2"), "Fil 2", cx));
    click(&r, cx, "device-review-list");
    assert!(label(&r, cx, "device-review-device-0").unwrap().starts_with("iPad Air"));
    // Un iPad 10 apparaît ; A liste ensuite : l'iPad 10 en ligne 0.
    r.ios.devices.lock().unwrap().push(Fake { id: "SIM-0", name: "iPad 10", os: "17.0", power: Power::Running, marker: 1, screen: (8, 8) });
    r.view.update(cx, |v, cx| v.set_session(d1.clone(), Holder::new("kernel", "t1"), "Fil 1", cx));
    click(&r, cx, "device-review-list");
    assert!(label(&r, cx, "device-review-device-0").unwrap().starts_with("iPad 10"));
    let reused = press_render_release(&r, cx, "device-review-device-0", |r, cx| r.view.update(cx, |v, cx| v.set_session(d2.clone(), Holder::new("kernel", "t2"), "Fil 2", cx)));
    assert!(reused, "la ligne 0 de B occupe la place de celle de A");
    for device in ["SIM-0", "SIM-2"] {
        assert!(!matches!(ledger.read(Platform::Ios, &DeviceId::new(device)), Top::Held { .. }), "{device} réservé par un appui commencé ailleurs");
    }
    assert!(r.view.read_with(cx, |v, _| v.flow().is_some_and(|f| f.reservation().is_none())));
    assert!(label(&r, cx, "device-review-device-0").unwrap().starts_with("iPad Air"), "B montrée");
    // Un clic entier sur B réserve sa ligne 0, comme d'habitude.
    click(&r, cx, "device-review-device-0");
    assert_eq!(label(&r, cx, "device-review-target").as_deref(), Some("iPad Air · iOS 18.1 · Running · Reserved by this session"));
}

/// U57-G04 · point 1, réserver, même session : une nouvelle liste arrive entre l'appui et le
/// relâchement, sans trame intermédiaire (lue d'avance, appliquée au modèle en une seule mise à
/// jour : une relecture par le geste passerait par une trame « en cours » qui annule déjà l'appui),
/// et met un autre appareil en ligne 0. L'appui sur l'iPad Air ne réserve pas l'iPad 10.
#[gpui_kit::test]
fn u57g04_vue_ligne_remplacee_par_un_autre_appareil_apres_rendu(cx: &mut TestAppContext) {
    let r = mount(cx);
    let ledger = Ledger::open(r._dir.path());
    click(&r, cx, "device-review-list");
    assert!(label(&r, cx, "device-review-device-0").unwrap().starts_with("iPad Air"));
    let reused = press_render_release(&r, cx, "device-review-device-0", |r, cx| {
        r.ios.devices.lock().unwrap().push(Fake { id: "SIM-0", name: "iPad 10", os: "17.0", power: Power::Running, marker: 1, screen: (8, 8) });
        let bench = cx.update(|cx| device_bench(cx).unwrap());
        let listing = futures::executor::block_on(bench.list(&UserGesture::explicit()));
        r.view.update(cx, |v, cx| {
            let flow = v.flow_mut().unwrap();
            let ticket = flow.begin_list().unwrap();
            flow.listed(ticket, listing);
            cx.notify();
        });
    });
    assert!(reused, "la ligne 0 relue occupe la même place");
    for device in ["SIM-0", "SIM-2"] {
        assert!(!matches!(ledger.read(Platform::Ios, &DeviceId::new(device)), Top::Held { .. }), "{device} réservé par un appui commencé sur une autre ligne");
    }
    assert!(label(&r, cx, "device-review-device-0").unwrap().starts_with("iPad 10"));
    click(&r, cx, "device-review-device-0");
    assert_eq!(label(&r, cx, "device-review-target").as_deref(), Some("iPad 10 · iOS 17.0 · Running · Reserved by this session"));
}

/// U57-G04 · point 1, confirmation d'« Éteindre » : appui sur « Éteindre » dans la question de A
/// (l'iPad), passage à B relue dont la question d'arrêt (l'iPhone) est ouverte, nouveau rendu,
/// relâchement au même endroit. Aucune commande : ni l'iPhone de B ni l'iPad de A. Le passage
/// est appliqué au modèle en une seule mise à jour (relecture de B lue d'avance) : la trame
/// suivante montre directement la question de B, sans la trame « à relire » qui, en usage
/// normal, annule déjà l'appui.
#[gpui_kit::test]
fn u57g04_vue_appui_sur_eteindre_de_a_relache_sur_b_apres_rendu(cx: &mut TestAppContext) {
    let r = mount(cx);
    cx.executor().allow_parking();
    let (d1, d2) = (dest("t1", cx), dest("t2", cx));
    r.view.update(cx, |v, cx| v.set_session(d2.clone(), Holder::new("kernel", "t2"), "Fil 2", cx));
    click(&r, cx, "device-review-list");
    let row = rows(&r, cx, "iPhone 15");
    click(&r, cx, row[0]);
    click(&r, cx, "device-review-boot");
    r.view.update(cx, |v, cx| v.set_session(d1.clone(), Holder::new("kernel", "t1"), "Fil 1", cx));
    reserve_running(&r, cx);
    click(&r, cx, "device-review-shutdown");
    assert!(label(&r, cx, "device-review-shutdown-text").unwrap().starts_with("Shut down iPad Air"));
    let reused = press_render_release(&r, cx, "device-review-shutdown-confirm", |r, cx| {
        let bench = cx.update(|cx| device_bench(cx).unwrap());
        let reread = futures::executor::block_on(bench.resume(&Holder::new("kernel", "t2")));
        r.view.update(cx, |v, cx| {
            v.set_session(d2.clone(), Holder::new("kernel", "t2"), "Fil 2", cx);
            let flow = v.flow_mut().unwrap();
            let ticket = flow.begin_resume().unwrap();
            flow.resumed(ticket, reread);
            assert!(flow.begin_stop());
            cx.notify();
        });
    });
    settle(&r, cx);
    assert!(reused, "le bouton de B occupe la place de celui de A");
    assert_eq!(r.ios.count("shutdown"), 0, "aucune commande");
    assert!(label(&r, cx, "device-review-shutdown-text").unwrap().starts_with("Shut down iPhone 15"), "la question de B est montrée");
    let ledger = Ledger::open(r._dir.path());
    for (device, task) in [("SIM-1", "t2"), ("SIM-2", "t1")] {
        assert!(matches!(ledger.read(Platform::Ios, &DeviceId::new(device)), Top::Held { hold, .. } if hold.holder == Holder::new("kernel", task)), "{device} toujours à {task}");
    }
    // Un clic entier sur la question de B éteint seulement l'iPhone.
    click(&r, cx, "device-review-shutdown-confirm");
    settle(&r, cx);
    assert_eq!(label(&r, cx, "device-review-stopped").as_deref(), Some("Device shut down. Reservation released."));
    assert_eq!(r.ios.count("shutdown"), 1);
}

/// La session `task` montrée, une capture en aperçu : `device` réservé (démarré si éteint),
/// Shop ouverte, l'écran capturé.
fn preview(r: &Rig, cx: &mut TestAppContext, task: &'static str, device: &str) {
    let d = dest(task, cx);
    r.view.update(cx, |v, cx| v.set_session(d, Holder::new("kernel", task), task, cx));
    click(r, cx, "device-review-list");
    let row = rows(r, cx, device);
    click(r, cx, row[0]);
    if present(r, cx, "device-review-boot") {
        click(r, cx, "device-review-boot");
    }
    click(r, cx, "device-review-apps");
    click(r, cx, "device-review-app-0");
    click(r, cx, "device-review-open-confirm");
    click(r, cx, "device-review-capture");
    assert!(present(r, cx, "device-review-shot"), "{task} : aperçu");
}

/// U57-G04 · point 3 : « Écarter » et « Utiliser ce fil » ont la garde de session des autres
/// gestes. Cliqués dans la trame de A et traités après le retour à B : l'aperçu de B est gardé,
/// son brouillon toujours à confirmer ; motif en anglais et en français.
#[gpui_kit::test]
fn u57g04_vue_ecarter_et_utiliser_ce_fil_lies_a_la_session(cx: &mut TestAppContext) {
    let r = mount(cx);
    let b_shot = |cx: &mut TestAppContext| r.view.read_with(cx, |v, _| v.flow().map(|f| (f.shot().is_some(), f.needs_confirmation())));
    // B : un aperçu dont le brouillon a été vidé (nouvelle génération, à confirmer) ; A : de même.
    for (task, device) in [("t2", "iPhone 15"), ("t1", "iPad Air")] {
        preview(&r, cx, task, device);
        cx.update(|cx| DraftsStore::global(cx).update(cx, |d, cx| d.set_draft(task, Draft::default(), cx)));
        let d = dest(task, cx);
        r.view.update(cx, |v, cx| v.set_session(d, Holder::new("kernel", task), task, cx));
        assert!(present(&r, cx, "device-review-use-thread"), "{task} : à confirmer");
    }
    let to_b = |v: &mut DeviceReview, cx: &mut Context<DeviceReview>| {
        let d = Destination { host: "local".into(), profile: "kernel".into(), task: "t2".into(), draft_version: DraftsStore::global(cx).read(cx).draft_generation("t2") };
        v.set_session(d, Holder::new("kernel", "t2"), "t2", cx);
    };
    let to_a = |r: &Rig, cx: &mut TestAppContext| {
        let d = dest("t1", cx);
        r.view.update(cx, |v, cx| v.set_session(d, Holder::new("kernel", "t1"), "t1", cx));
        click(r, cx, "device-review-resume");
    };
    click_on_shown_frame(&r, cx, "device-review-use-thread", to_b);
    assert_eq!(b_shot(cx), Some((true, true)), "B : aperçu gardé, toujours à confirmer");
    assert_eq!(label(&r, cx, "device-review-notice").as_deref(), Some(VIEW_CHANGED[0]));
    to_a(&r, cx);
    assert!(present(&r, cx, "device-review-discard"), "A : aperçu toujours là");
    with_language(Language::French, || click_on_shown_frame(&r, cx, "device-review-discard", to_b));
    assert_eq!(b_shot(cx), Some((true, true)), "B : aperçu non écarté");
    assert_eq!(label(&r, cx, "device-review-notice").as_deref(), Some(VIEW_CHANGED[1]));
    // Dans sa propre session, chaque geste agit.
    to_a(&r, cx);
    click(&r, cx, "device-review-use-thread");
    assert!(!present(&r, cx, "device-review-use-thread"));
    click(&r, cx, "device-review-discard");
    assert!(!present(&r, cx, "device-review-shot"));
}

/// Revue RU57G-R04 : appui sur « Reprendre » d'une réservation expirée (l'iPad), puis, sans trame
/// intermédiaire, le refus porte sur un autre appareil expiré (l'iPhone). Le relâchement ne reprend
/// ni l'un ni l'autre ; un clic entier reprend l'appareil affiché.
#[gpui_kit::test]
fn u57g05_vue_reprendre_vise_l_appareil_affiche(cx: &mut TestAppContext) {
    let r = mount(cx);
    let bench = cx.update(|cx| device_bench(cx).unwrap());
    let bob = Holder::new("kernel", "t9");
    for device in ["SIM-1", "SIM-2"] {
        futures::executor::block_on(bench.reserve(&bob, Platform::Ios, &DeviceId::new(device))).unwrap();
    }
    r.clock.fetch_add(RESERVATION_TTL + 1, Ordering::SeqCst);
    let ledger = Ledger::open(r._dir.path());
    let holder_of = |device: &str| match ledger.read(Platform::Ios, &DeviceId::new(device)) {
        Top::Held { hold, .. } => hold.holder.session,
        other => panic!("{other:?}"),
    };
    let refused = |r: &Rig, cx: &mut TestAppContext, device: &str| {
        let device = DeviceId::new(device);
        let bench = cx.update(|cx| device_bench(cx).unwrap());
        let result = futures::executor::block_on(bench.reserve(&Holder::new("kernel", "t1"), Platform::Ios, &device));
        assert!(matches!(result, Err(DeviceError::ExpiredHeldByOther { .. })), "{result:?}");
        r.view.update(cx, |v, cx| {
            let flow = v.flow_mut().unwrap();
            let ticket = flow.begin_reserve(Platform::Ios, device).unwrap();
            flow.reserved(ticket, result);
            cx.notify();
        });
    };
    click(&r, cx, "device-review-list");
    refused(&r, cx, "SIM-2");
    let reused = press_render_release(&r, cx, "device-review-choice-take-over", |r, cx| refused(r, cx, "SIM-1"));
    assert!(reused, "« Reprendre » occupe la même place");
    assert_eq!((holder_of("SIM-1"), holder_of("SIM-2")), ("t9".into(), "t9".into()), "rien n'est repris");
    click(&r, cx, "device-review-choice-take-over");
    assert_eq!((holder_of("SIM-1"), holder_of("SIM-2")), ("t1".into(), "t9".into()), "l'appareil affiché, lui seul");
}
