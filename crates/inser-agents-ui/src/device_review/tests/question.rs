//! UIF-A03 (DEV-INS-93, recette RC57G défauts 2 et 3) : la question d'« Éteindre », de
//! « Libérer » et d'« Ouvrir » prend le focus sur « Annuler » dès son ouverture, au clic comme au
//! clavier ; Échap l'annule ; le focus revient au bouton qui l'a ouverte ; aucun bouton qui agit
//! n'a le focus d'avance. Puis deux homonymes de même version se distinguent dans la liste par la
//! fin de leur identifiant. La vue réelle, en anglais et en français, sur la doublure privée du
//! service (aucun outil exécuté) ; contexte de test GPUI, pas un rendu réel.

use super::*;

/// Le focus de `id` dans la dernière trame (`None` : absent).
fn focused(w: &mut Window, id: &'static str) -> Option<bool> {
    w.try_find(id).and_then(|n| n.focused())
}

/// Ouvre la question par `origin` (clic, ou Entrée si `keyboard` : `origin` a déjà le focus),
/// vérifie le focus sur `cancel` et son libellé, aucun focus sur `confirm`, puis la referme par
/// Échap (`escape`) ou par Entrée sur « Annuler » : la question disparaît, `origin` a de nouveau
/// le focus.
#[allow(clippy::too_many_arguments)]
fn ask_then_dismiss(r: &Rig, cx: &mut TestAppContext, language: Language, origin: &'static str, cancel: &'static str, confirm: &'static str, text: &'static str, keyboard: bool, escape: bool) {
    cx.update_window(r.window, |_, w, cx| {
        with_language(language, || {
            w.render_frame(cx);
            if keyboard {
                assert_eq!(focused(w, origin), Some(true), "{origin} a le focus avant Entrée");
                w.press("enter", cx);
            } else {
                w.click(origin, cx);
            }
            w.render_frame(cx);
            assert!(w.try_find(text).is_some(), "la question {text} est ouverte");
            assert_eq!(focused(w, cancel), Some(true), "« Annuler » a le focus ({language:?}, clavier : {keyboard})");
            let expected = if language == Language::French { "Annuler" } else { "Cancel" };
            assert_eq!(w.find(cancel).label(), Some(expected));
            assert_eq!(focused(w, confirm), Some(false), "{confirm} n'a pas le focus d'avance");
            w.press(if escape { "escape" } else { "enter" }, cx);
            w.render_frame(cx);
            assert!(w.try_find(text).is_none(), "la question {text} est fermée ({language:?}, Échap : {escape})");
            assert_eq!(focused(w, origin), Some(true), "le focus revient à {origin} ({language:?})");
        })
    })
    .unwrap();
    cx.run_until_parked();
}

/// « Éteindre cet appareil » : au clic puis au clavier, fermée par Échap puis par « Annuler »,
/// en anglais et en français. Aucune commande d'arrêt, la réservation reste.
#[gpui_kit::test]
fn uifa03_question_eteindre_focus_sur_annuler_echap_et_retour(cx: &mut TestAppContext) {
    let r = mount(cx);
    reserve_running(&r, cx);
    let before = r.ios.calls();
    for language in [Language::English, Language::French] {
        let ask = |cx: &mut TestAppContext, keyboard, escape| {
            ask_then_dismiss(&r, cx, language, "device-review-shutdown", "device-review-shutdown-cancel", "device-review-shutdown-confirm", "device-review-shutdown-text", keyboard, escape)
        };
        ask(cx, false, true);
        ask(cx, true, true);
        ask(cx, true, false);
        ask(cx, false, false);
    }
    assert_eq!(r.ios.calls(), before, "ni lecture ni commande");
    assert_eq!(r.ios.count("shutdown"), 0);
    assert_eq!(label(&r, cx, "device-review-target").as_deref(), Some("iPad Air · iOS 18.1 · Running · Reserved by this session"));
}

/// « Libérer » et « Ouvrir » : même composant, même règle. Rien n'est libéré ni ouvert.
#[gpui_kit::test]
fn uifa03_questions_liberer_et_ouvrir_focus_sur_annuler_echap_et_retour(cx: &mut TestAppContext) {
    let r = mount(cx);
    reserve_running(&r, cx);
    click(&r, cx, "device-review-apps");
    let before = r.ios.calls();
    let questions = [
        ("device-review-release", "device-review-release-cancel", "device-review-release-confirm", "device-review-release-text"),
        ("device-review-app-0", "device-review-open-cancel", "device-review-open-confirm", "device-review-confirm-text"),
    ];
    for language in [Language::English, Language::French] {
        for (origin, cancel, confirm, text) in questions {
            // Au clic, puis au clavier depuis le bouton qui a retrouvé le focus.
            for (keyboard, escape) in [(false, true), (true, true), (true, false)] {
                ask_then_dismiss(&r, cx, language, origin, cancel, confirm, text, keyboard, escape);
            }
        }
    }
    assert_eq!(r.ios.calls(), before, "ni libération ni ouverture");
    assert_eq!(label(&r, cx, "device-review-target").as_deref(), Some("iPad Air · iOS 18.1 · Running · Reserved by this session"));
}

/// Échap hors d'une question ne change rien ; le focus n'est pas déplacé tant qu'aucune
/// question ne s'ouvre (un clic refusé sans question, par exemple).
#[gpui_kit::test]
fn uifa03_echap_sans_question_ne_fait_rien(cx: &mut TestAppContext) {
    let r = mount(cx);
    reserve_running(&r, cx);
    cx.update_window(r.window, |_, w, cx| {
        w.render_frame(cx);
        w.click("device-review-shutdown", cx);
        w.press("escape", cx);
        w.render_frame(cx);
        assert_eq!(focused(w, "device-review-shutdown"), Some(true));
        w.press("escape", cx);
        w.render_frame(cx);
        assert_eq!(focused(w, "device-review-shutdown"), Some(true));
        assert!(w.try_find("device-review-shutdown-text").is_none());
    })
    .unwrap();
    assert_eq!(r.ios.count("shutdown"), 0);
}

/// Le texte de chaque ligne de la liste, en anglais puis en français.
fn listed(r: &Rig, cx: &mut TestAppContext) -> Vec<[Option<String>; 2]> {
    const IDS: [&str; 6] = ["device-review-device-0", "device-review-device-1", "device-review-device-2", "device-review-device-3", "device-review-device-4", "device-review-device-5"];
    IDS.into_iter().map(|id| both(r, cx, id)).filter(|l| l[0].is_some()).collect()
}

fn line(en: &str, fr: &str) -> [Option<String>; 2] {
    [Some(en.to_owned()), Some(fr.to_owned())]
}

/// Deux simulateurs de même nom et de même version montrent la fin de leur identifiant (six
/// derniers caractères, ou l'identifiant entier s'il est court) ; un homonyme d'une autre version
/// et les autres lignes ne changent pas. En anglais et en français.
#[gpui_kit::test]
fn uifa03_homonymes_de_meme_version_distingues_dans_la_liste(cx: &mut TestAppContext) {
    let r = mount(cx);
    r.ios.devices.lock().unwrap().push(Fake { id: "0F1E2D3C-0000-4000-8000-0000000000A3", name: "iPad Air", os: "18.1", power: Power::Running, marker: 3, screen: (12, 8) });
    r.ios.devices.lock().unwrap().push(Fake { id: "SIM-9", name: "iPad Air", os: "17.0", power: Power::Off, marker: 0, screen: (12, 8) });
    click(&r, cx, "device-review-list");
    assert_eq!(
        listed(&r, cx),
        vec![
            line("iPad Air · iOS 18.1 · ID …0000A3 · Running · Free", "iPad Air · iOS 18.1 · identifiant …0000A3 · Allumé · Libre"),
            line("iPad Air · iOS 18.1 · ID SIM-2 · Running · Free", "iPad Air · iOS 18.1 · identifiant SIM-2 · Allumé · Libre"),
            line("iPad Air · iOS 17.0 · Off · Free", "iPad Air · iOS 17.0 · Éteint · Libre"),
            line("iPhone 15 · iOS 17.5 · Off · Free", "iPhone 15 · iOS 17.5 · Éteint · Libre"),
            line("Pixel 8 · Android 14 · Off · Free", "Pixel 8 · Android 14 · Éteint · Libre"),
        ]
    );
    // L'identifiant est une ligne à part : une colonne étroite ne rogne ni lui ni la disponibilité.
    assert_eq!(both(&r, cx, "device-review-device-id-0"), line("ID …0000A3", "identifiant …0000A3"));
    assert_eq!(both(&r, cx, "device-review-device-id-1"), line("ID SIM-2", "identifiant SIM-2"));
    assert_eq!(both(&r, cx, "device-review-device-id-2"), [None, None]);
    // La ligne choisie est bien celle de son identifiant.
    click(&r, cx, "device-review-device-0");
    click(&r, cx, "device-review-shutdown");
    assert!(label(&r, cx, "device-review-shutdown-text").unwrap().contains("ID …0000A3"));
    assert_eq!(r.ios.count("shutdown"), 0);
}

/// Le texte de `id` dans la fenêtre `window`, en anglais puis en français.
fn both_in(window: AnyWindowHandle, cx: &mut TestAppContext, id: &'static str) -> [Option<String>; 2] {
    cx.update_window(window, |_, w, cx| {
        [Language::English, Language::French].map(|language| {
            with_language(language, || {
                w.render_frame(cx);
                w.try_find(id).and_then(|n| n.label().map(str::to_owned))
            })
        })
    })
    .unwrap()
}

fn click_in(window: AnyWindowHandle, cx: &mut TestAppContext, id: &'static str) {
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click(id, cx);
    })
    .unwrap();
    cx.run_until_parked();
}

/// Recette RC57G (défaut 4), et `docs/appareils-virtuels.md` : après un redémarrage d'Inser (vue
/// et service neufs, même journal), le panneau ne propose pas « Relire la réservation » mais
/// « Chercher les appareils virtuels » ; la liste montre la cible « Réservé par cette session »,
/// et la choisir la relit et la reprend, sans commande à l'appareil.
#[gpui_kit::test]
fn uifa03_retour_apres_redemarrage_chercher_puis_reserve_par_cette_session(cx: &mut TestAppContext) {
    let r = mount(cx);
    reserve_running(&r, cx);
    let c = r.clock.clone();
    let bench = DeviceBench::new("mac-a", vec![r.ios.clone() as Arc<dyn DeviceAdapter>, r.android.clone()], Ledger::open(r._dir.path()), Arc::new(move || c.load(Ordering::SeqCst)));
    let d = dest("t1", cx);
    let (window, view) = cx.update(|cx| {
        set_device_bench(Some(Arc::new(bench)), cx);
        let options = WindowOptions { window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(520.0), px(760.0)) })), ..Default::default() };
        let (window, view) = gpui_kit::open_window(options, cx, |_, cx| cx.new(DeviceReview::new)).unwrap();
        (window, view)
    });
    view.update(cx, |v, cx| v.set_session(d, Holder::new("kernel", "t1"), "Fil 1", cx));
    assert_eq!(both_in(window, cx, "device-review-list"), line("Find virtual devices", "Chercher les appareils virtuels"));
    assert_eq!(both_in(window, cx, "device-review-resume"), [None, None], "pas de « Relire la réservation » après un redémarrage");
    let before = r.ios.count("shutdown") + r.ios.count("boot");
    click_in(window, cx, "device-review-list");
    assert_eq!(both_in(window, cx, "device-review-device-0"), line("iPad Air · iOS 18.1 · Running · Reserved by this session", "iPad Air · iOS 18.1 · Allumé · Réservé par cette session"));
    click_in(window, cx, "device-review-device-0");
    assert_eq!(both_in(window, cx, "device-review-target"), line("iPad Air · iOS 18.1 · Running · Reserved by this session", "iPad Air · iOS 18.1 · Allumé · Réservé par cette session"));
    assert_eq!(r.ios.count("shutdown") + r.ios.count("boot"), before, "aucune commande à l'appareil");
}
