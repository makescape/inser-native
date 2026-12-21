//! US26 (I50-A02) : le panneau tel que la colonne de revue l'héberge. Il suit lui-même le
//! brouillon, le titre, le profil et la connexion de sa session. La capture de fenêtre (US25)
//! part au compositeur ouvert du fil visé, et l'ajout manuel au sélecteur de fichiers de ce même
//! brouillon. Doublure privée, aucun outil exécuté. Ces tests ne valent pas rendu réel.

use inser_agents::store::HarnessLink;

use super::*;
use crate::thread::composer::Composer;

fn options() -> WindowOptions {
    WindowOptions { window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(520.0), px(760.0)) })), ..Default::default() }
}

/// Le panneau de la session `task`, comme la colonne de revue le crée.
fn hosted(cx: &mut TestAppContext, task: &'static str) -> (AnyWindowHandle, Entity<DeviceReview>) {
    cx.update(|cx| {
        let (window, view) = gpui_kit::open_window(options(), cx, |_, cx| cx.new(|cx| DeviceReview::for_session(task, cx))).unwrap();
        (window, view)
    })
}

fn composer(cx: &mut TestAppContext, task: &'static str) -> (AnyWindowHandle, Entity<Composer>) {
    cx.update(|cx| {
        let (window, composer) = gpui_kit::open_window(options(), cx, |w, cx| cx.new(|cx| Composer::new(task, w, cx))).unwrap();
        (window, composer)
    })
}

fn press(window: AnyWindowHandle, cx: &mut TestAppContext, id: &'static str) {
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click(id, cx);
    })
    .unwrap();
    cx.run_until_parked();
}

fn shown(window: AnyWindowHandle, cx: &mut TestAppContext, id: &'static str) -> bool {
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.try_find(id).is_some()
    })
    .unwrap()
}

fn holder_of(view: &Entity<DeviceReview>, cx: &mut TestAppContext) -> Option<Holder> {
    view.read_with(cx, |v, _| v.flow().map(|f| f.holder().clone()))
}

fn link(store: &Entity<AgentsStore>, cx: &mut TestAppContext, link: HarnessLink) {
    store.update(cx, |s, cx| {
        s.link = link;
        cx.notify();
    });
    cx.run_until_parked();
}

fn capture_open(composer: &Entity<Composer>, cx: &mut TestAppContext) -> bool {
    composer.read_with(cx, |c, cx| c.window_capture().read(cx).is_open())
}

/// T128 : la destination suit la génération du brouillon sans geste ; la connexion perdue
/// exige la relecture de la réservation ; un autre profil a son propre parcours et la
/// réservation du premier attend d'être relue. Rien n'est arrêté.
#[gpui_kit::test]
fn us26_hote_suit_brouillon_profil_et_connexion_de_la_session(cx: &mut TestAppContext) {
    let r = mount(cx);
    let (w, view) = hosted(cx, "t1");
    let store = cx.update(AgentsStore::global);
    assert_eq!(view.read_with(cx, |v, _| v.destination().cloned()), Some(dest("t1", cx)));
    assert_eq!(holder_of(&view, cx), Some(Holder::new("kernel", "t1")));
    // Brouillon envoyé (vidé) : nouvelle génération, suivie par le panneau.
    let before = dest("t1", cx).draft_version;
    cx.update(|cx| DraftsStore::global(cx).update(cx, |d, cx| d.set_draft("t1", Draft::default(), cx)));
    cx.run_until_parked();
    let after = dest("t1", cx);
    assert_ne!(after.draft_version, before);
    assert_eq!(view.read_with(cx, |v, _| v.destination().cloned()), Some(after));

    press(w, cx, "device-review-list");
    press(w, cx, "device-review-device-1");
    assert!(shown(w, cx, "device-review-target"));
    // Connexion perdue pendant l'essai : plus aucune action avant relecture, même revenue.
    link(&store, cx, HarnessLink::Lost { reason: "arrêt".into(), attempts: None });
    assert!(shown(w, cx, "device-review-stale") && !shown(w, cx, "device-review-release"));
    link(&store, cx, HarnessLink::Ready);
    assert!(shown(w, cx, "device-review-stale"), "la reconnexion ne vaut pas relecture");
    press(w, cx, "device-review-resume");
    assert!(!shown(w, cx, "device-review-stale") && shown(w, cx, "device-review-target"));

    // Autre profil : autre détenteur, autre parcours ; la réservation Kernel est relue au retour.
    store.update(cx, |s, cx| {
        s.rpc_protocol = Some(2);
        cx.notify();
    });
    cx.run_until_parked();
    assert_eq!(holder_of(&view, cx), Some(Holder::new("legacy", "t1")));
    assert!(shown(w, cx, "device-review-list"));
    store.update(cx, |s, cx| {
        s.rpc_protocol = Some(3);
        cx.notify();
    });
    cx.run_until_parked();
    assert_eq!(holder_of(&view, cx), Some(Holder::new("kernel", "t1")));
    assert!(shown(w, cx, "device-review-stale"));
    press(w, cx, "device-review-resume");
    assert!(shown(w, cx, "device-review-target"));
    assert_eq!(r.ios.count("shutdown") + r.ios.count("boot"), 0, "ni démarrage ni arrêt implicite");
}

/// « Capturer une fenêtre à la place » : la prise US25 du compositeur ouvert du fil visé, au
/// brouillon exact ; sinon un motif. « Ajouter manuellement » : le sélecteur de fichiers de ce
/// même brouillon, jamais d'un autre profil ni d'un fil inconnu.
#[gpui_kit::test]
fn us26_hote_capture_de_fenetre_au_compositeur_du_fil_et_ajout_manuel(cx: &mut TestAppContext) {
    let _r = mount(cx);
    let d1 = dest("t1", cx);
    let refused = cx.update(|cx| start_window_capture(d1.clone(), "Fil 1", cx)).unwrap_err();
    assert_eq!(refused.as_ref(), "Open this thread to capture a window.");
    cx.update(|cx| {
        with_language(Language::French, || {
            assert_eq!(start_window_capture(d1.clone(), "Fil 1", cx).unwrap_err().as_ref(), "Ouvre ce fil pour capturer une fenêtre.");
        })
    });

    let (_, c1) = composer(cx, "t1");
    let (w2, c2) = composer(cx, "t2");
    cx.update(|cx| {
        register_composer(&c1, cx);
        register_composer(&c2, cx);
        register_composer(&c1, cx);
    });
    // Brouillon ou profil changés depuis la demande : refus, aucune prise ouverte.
    let stale = Destination { draft_version: d1.draft_version + 7, ..d1.clone() };
    assert!(cx.update(|cx| start_window_capture(stale, "Fil 1", cx)).is_err());
    let other = Destination { profile: "legacy".into(), ..d1.clone() };
    assert!(cx.update(|cx| start_window_capture(other, "Fil 1", cx)).is_err());
    assert!(!capture_open(&c1, cx) && !capture_open(&c2, cx));

    cx.update(|cx| start_window_capture(d1.clone(), "Fil 1", cx)).unwrap();
    assert!(capture_open(&c1, cx), "la prise du compositeur du fil visé");
    assert!(!capture_open(&c2, cx), "jamais celle d'un autre fil");

    // Compositeur fermé : plus de prise pour son fil.
    cx.update_window(w2, |_, w, _| w.remove_window()).unwrap();
    drop(c2);
    cx.run_until_parked();
    let d2 = dest("t2", cx);
    assert!(cx.update(|cx| start_window_capture(d2, "Fil 2", cx)).is_err());

    // Ajout manuel : fil inconnu et autre profil refusés ; sinon le sélecteur de ce brouillon.
    let unknown = Destination { task: "inconnu".into(), ..d1.clone() };
    assert!(cx.update(|cx| add_manually(unknown, cx)).is_err());
    let other = Destination { profile: "legacy".into(), ..d1.clone() };
    assert!(cx.update(|cx| add_manually(other, cx)).is_err());
    assert!(cx.update(|cx| add_manually(d1.clone(), cx)).is_ok());
    cx.run_until_parked();
    assert!(files(cx, "t1").is_empty(), "rien n'est joint sans choix de fichier");

    // Bash : texte seul, ni prise ni sélecteur.
    let store = cx.update(AgentsStore::global);
    store.update(cx, |s, _| s.bash = true);
    let bash = dest("t1", cx);
    let bash = Destination { profile: "bash".into(), ..bash };
    assert_eq!(cx.update(|cx| start_window_capture(bash.clone(), "Fil 1", cx)).unwrap_err().as_ref(), "Bash only accepts text.");
    assert_eq!(cx.update(|cx| add_manually(bash, cx)).unwrap_err().as_ref(), "Bash only accepts text.");
}
