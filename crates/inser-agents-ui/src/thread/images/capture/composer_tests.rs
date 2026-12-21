//! US25 (I49-A02) : la prise d'une fenêtre raccordée au compositeur d'une session de bureau.
//! Menu « + », geste explicite, brouillon exact, doublon, changement de brouillon ou de profil,
//! dépassement pendant l'aperçu, refus, fenêtre disparue, annulation et compositeur quitté.
//! Sélecteur SYNTHÉTIQUE injecté (`Desk`) : aucune fenêtre, aucun écran ni presse-papiers réels.
//! Ces tests exercent la vue en contexte de test GPUI ; ils ne valent pas rendu réel.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

use gpui_kit::{AnyWindowHandle, AppContext as _, Bounds, Entity, Focusable as _, TestAppContext, WindowBounds, WindowOptions, size, test::TestWindowExt as _};
use inser_agents::compose::attachments::{ATTACHMENT_LIMITS, draft_file};
use inser_agents::compose::drafts::{Draft, DraftsStore};
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::harness::PermissionMode;
use inser_agents::persist::{Storage, set_storage};
use inser_agents::store::AgentsStore;
use inser_agents::thread::images::capture::file_name;
use inser_agents::toasts::ToastsStore;
use inser_core::backend::window_capture::{Captured, CapturedFrame, Picked, WindowSelection, WindowToken};
use inser_core::i18n::{Language, with_language};

use super::*;
use crate::thread::composer::Composer;

const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];

/// Ce que ferait l'utilisateur dans le sélecteur du système.
#[derive(Clone, Copy)]
enum Choice {
    Window(usize),
    Deny,
}

#[derive(Default)]
struct DeskState {
    choices: VecDeque<Choice>,
    closed: Vec<usize>,
    denied: bool,
    live: HashMap<u64, usize>,
    next: u64,
    picks: usize,
    captures: usize,
}

/// Deux fenêtres synthétiques « Rapport » : 0 (rouge, 4 × 3, échelle 1, écran 1) et 1 (bleue,
/// 8 × 6, échelle 2, écran 2). Sans choix écrit, le sélecteur est annulé.
#[derive(Default)]
struct Desk(Mutex<DeskState>);

impl Desk {
    fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn state(&self) -> std::sync::MutexGuard<'_, DeskState> {
        self.0.lock().unwrap()
    }

    fn choose(&self, choice: Choice) {
        self.state().choices.push_back(choice);
    }

    fn counts(&self) -> (usize, usize, usize) {
        let s = self.state();
        (s.picks, s.captures, s.live.len())
    }
}

impl WindowPicker for Desk {
    fn pick(&self, _: UserGesture) -> Picked {
        let mut s = self.state();
        s.picks += 1;
        let picked = match s.choices.pop_front() {
            None => Err(CaptureError::Cancelled),
            Some(Choice::Deny) => Err(CaptureError::PermissionDenied),
            Some(Choice::Window(i)) if s.closed.contains(&i) => Err(CaptureError::TargetGone),
            Some(Choice::Window(i)) => {
                s.next += 1;
                let token = s.next;
                s.live.insert(token, i);
                Ok(WindowSelection { window: WindowToken::from_raw(token), title: "Rapport".into(), scale: if i == 1 { 2.0 } else { 1.0 } })
            }
        };
        Box::pin(std::future::ready(picked))
    }

    fn capture(&self, selection: &WindowSelection) -> Captured {
        let mut s = self.state();
        let frame = (|| {
            if s.denied {
                return Err(CaptureError::PermissionDenied);
            }
            let i = *s.live.get(&selection.window.raw()).ok_or(CaptureError::TargetGone)?;
            if s.closed.contains(&i) {
                return Err(CaptureError::TargetGone);
            }
            let (w, h, scale, color) = if i == 1 { (8, 6, 2.0, BLUE) } else { (4, 3, 1.0, RED) };
            CapturedFrame::new(selection.window, w, h, scale, color.repeat((w * h) as usize))
        })();
        if frame.is_ok() {
            s.captures += 1;
        }
        Box::pin(std::future::ready(frame))
    }

    fn release(&self, selection: &WindowSelection) {
        self.state().live.remove(&selection.window.raw());
    }
}

/// Le compositeur de la session « a » (la session « b » a son propre brouillon).
fn mount(cx: &mut TestAppContext, picker: Option<Arc<dyn WindowPicker>>) -> (AnyWindowHandle, Entity<Composer>, Entity<AgentsStore>) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        crate::init(cx);
        set_window_picker(picker, cx);
        let store = cx.new(|_| {
            let mut s = AgentsStore::empty();
            for id in ["a", "b"] {
                s.tasks.insert(id.into(), serde_json::from_value(serde_json::json!({ "taskId": id, "repo": "/r", "engine": "codex", "state": "running" })).unwrap());
                s.meta.entry(id.into()).or_default().mode = Some(PermissionMode::Auto);
            }
            s.models.insert("codex".into(), vec![]);
            s.rpc_protocol = Some(3);
            s
        });
        AgentsStore::set_global(cx, store.clone());
        DraftsStore::global(cx).update(cx, |d, cx| {
            d.set_draft("a", Draft::text("Voir la capture"), cx);
            d.set_draft("b", Draft::text("Autre fil"), cx);
        });
        let (window, composer) = reopen(cx);
        (window, composer, store)
    })
}

/// Un nouveau compositeur de « a », comme au retour sur la session.
fn reopen(cx: &mut App) -> (AnyWindowHandle, Entity<Composer>) {
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(900.0), px(720.0)) })),
        ..Default::default()
    };
    let (window, composer) = gpui_kit::open_window(options, cx, |w, cx| cx.new(|cx| Composer::new("a", w, cx))).unwrap();
    (window, composer)
}

fn capture_of(cx: &mut TestAppContext, composer: &Entity<Composer>) -> Entity<WindowCapture> {
    composer.read_with(cx, |c, _| c.window_capture().clone())
}

fn files(cx: &mut TestAppContext, key: &str) -> Vec<DraftFile> {
    cx.update(|cx| DraftsStore::global(cx).read(cx).draft(key).files)
}

/// « + » puis « Capturer une fenêtre… », au clic.
fn open_from_menu(cx: &mut TestAppContext, window: AnyWindowHandle) {
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click("composer-attach", cx);
        w.render_frame(cx);
        w.click("attach-capture-window", cx);
    })
    .unwrap();
    cx.run_until_parked();
}

/// Jusqu'à l'aperçu de la fenêtre choisie.
fn to_preview(cx: &mut TestAppContext, window: AnyWindowHandle) {
    open_from_menu(cx, window);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("window-capture-target").label(), Some("Window “Rapport”"));
        assert_eq!(w.find("window-capture").label(), Some("Capture a window"), "le dialogue s'ouvre au-dessus du fil");
        w.click("window-capture-confirm", cx);
    })
    .unwrap();
    cx.run_until_parked();
}

#[gpui_kit::test]
fn us25_compositeur_entree_du_menu_selon_le_selecteur_et_le_fil(cx: &mut TestAppContext) {
    let desk = Desk::new();
    let (window, _composer, store) = mount(cx, None);
    // Sans sélecteur installé : seul « Joindre des fichiers… ».
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click("composer-attach", cx);
        w.render_frame(cx);
        assert!(w.try_find("attach-files").is_some());
        assert!(w.try_find("attach-capture-window").is_none());
        w.click("composer-attach", cx);
    })
    .unwrap();
    cx.update(|cx| set_window_picker(Some(desk.clone()), cx));
    cx.update_window(window, |_, w, cx| {
        with_language(Language::French, || {
            w.render_frame(cx);
            w.click("composer-attach", cx);
            w.render_frame(cx);
            assert_eq!(w.find("attach-capture-window").label(), Some("Capturer une fenêtre…"));
            w.click("composer-attach", cx);
        });
        w.render_frame(cx);
        w.click("composer-attach", cx);
        w.render_frame(cx);
        assert_eq!(w.find("attach-capture-window").label(), Some("Capture a window…"));
        w.click("composer-attach", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(desk.counts(), (0, 0, 0), "ouvrir le menu n'ouvre pas le sélecteur");
    // Bash texte seul : pas de « + », donc pas de capture.
    store.update(cx, |s, cx| {
        s.bash = true;
        cx.notify();
    });
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("composer-attach").is_none());
        assert!(w.try_find("window-capture").is_none());
    })
    .unwrap();
    assert_eq!(desk.counts(), (0, 0, 0));
}

#[gpui_kit::test]
fn us25_compositeur_deux_homonymes_la_seconde_masquee_une_seule_piece_au_bon_brouillon(cx: &mut TestAppContext) {
    let desk = Desk::new();
    desk.choose(Choice::Window(1));
    let (window, composer, store) = mount(cx, Some(desk.clone()));
    to_preview(cx, window);
    let capture = capture_of(cx, &composer);
    let expected = capture.update(cx, |v, cx| {
        assert_eq!(v.stage(), Some(&Stage::Preview));
        v.set_tool(Tool::Mask, cx);
        v.apply(PixelRect { x: 4, y: 2, width: 2, height: 2 }, cx);
        let image = v.flow().unwrap().preview().unwrap();
        assert_eq!((image.width(), image.height()), (8, 6), "la seconde fenêtre, à son échelle");
        assert_eq!(image.rgba().chunks(4).filter(|p| *p == [0, 0, 0, 255]).count(), 4, "masque dans les pixels");
        assert!(image.rgba().chunks(4).all(|p| p != RED), "jamais la première fenêtre homonyme");
        draft_file(file_name(), &encode_png(&image))
    });
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("window-capture-destination").label(), Some("Will be added to a"));
        w.click("window-capture-attach", cx);
        w.render_frame(cx);
        assert!(w.try_find("window-capture").is_none(), "le dialogue se ferme");
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(files(cx, "a"), std::slice::from_ref(&expected), "une seule pièce : l'image finale, masquée");
    assert!(files(cx, "b").is_empty(), "jamais dans un autre brouillon");
    // Un doublon du même événement (même prise) est ignoré.
    let destination = cx.update(|cx| Destination { host: "local".into(), profile: crate::thread::excerpt_inbox::current_profile(cx), task: "a".into(), draft_version: 0 });
    let take = capture.read_with(cx, |v, _| v.generation);
    capture.update(cx, |_, cx| cx.emit(WindowCaptureAttached { destination, file: expected.clone(), take }));
    cx.run_until_parked();
    assert_eq!(files(cx, "a").len(), 1, "doublon ignoré");
    assert_eq!(desk.counts(), (1, 1, 0), "un sélecteur, une capture, sélection libérée");
    let queued = store.read_with(cx, |s, _| s.queues.get("a").map_or(0, |q| q.items.len()));
    assert_eq!(queued, 0, "rien n'est envoyé par la prise");
}

#[gpui_kit::test]
fn us25_compositeur_refus_puis_fenetre_disparue_zero_piece_zero_capture_de_secours(cx: &mut TestAppContext) {
    let desk = Desk::new();
    desk.choose(Choice::Deny);
    let (window, composer, _) = mount(cx, Some(desk.clone()));
    open_from_menu(cx, window);
    let capture = capture_of(cx, &composer);
    assert_eq!(capture.read_with(cx, |v, _| v.stage().cloned()), Some(Stage::Failed(CaptureError::PermissionDenied)));
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.find("window-capture-error").label().unwrap().starts_with("Screen capture isn’t allowed for Inser."));
        assert!(w.try_find("window-capture-manual").is_some(), "l'ajout manuel reste proposé");
        w.click("window-capture-close", cx);
        w.render_frame(cx);
        assert!(w.try_find("window-capture").is_none());
    })
    .unwrap();
    // Reprise : une fenêtre choisie, puis fermée avant la confirmation.
    desk.choose(Choice::Window(1));
    open_from_menu(cx, window);
    desk.state().closed.push(1);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click("window-capture-confirm", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(capture.read_with(cx, |v, _| v.stage().cloned()), Some(Stage::Failed(CaptureError::TargetGone)));
    cx.update_window(window, |_, w, cx| {
        with_language(Language::French, || {
            w.render_frame(cx);
            assert_eq!(w.find("window-capture-manual").label(), Some("Ajouter une image manuellement…"));
        });
    })
    .unwrap();
    assert!(files(cx, "a").is_empty() && files(cx, "b").is_empty(), "zéro pièce");
    assert_eq!(desk.counts(), (2, 0, 0), "zéro capture de secours, sélections libérées");
}

#[gpui_kit::test]
fn us25_compositeur_ajout_manuel_ouvre_le_parcours_image_du_meme_fil(cx: &mut TestAppContext) {
    let desk = Desk::new();
    desk.choose(Choice::Deny);
    let (window, composer, _) = mount(cx, Some(desk.clone()));
    open_from_menu(cx, window);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click("window-capture-manual", cx);
        w.render_frame(cx);
        assert!(w.try_find("window-capture").is_none());
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(composer.read_with(cx, |c, _| c.manual_image_requests()), 1, "le sélecteur de fichiers du fil « a » est demandé");
    assert!(files(cx, "a").is_empty());
}

#[gpui_kit::test]
fn us25_compositeur_brouillon_ou_profil_change_pendant_l_apercu_reconfirmer(cx: &mut TestAppContext) {
    let desk = Desk::new();
    desk.choose(Choice::Window(1));
    let (window, composer, store) = mount(cx, Some(desk.clone()));
    to_preview(cx, window);
    let capture = capture_of(cx, &composer);
    // Le brouillon visé disparaît (message parti ailleurs, session effacée), puis un autre naît.
    cx.update(|cx| DraftsStore::global(cx).update(cx, |d, cx| d.drop_draft("a", cx)));
    cx.run_until_parked();
    cx.update(|cx| DraftsStore::global(cx).update(cx, |d, cx| d.set_draft("a", Draft::text("Nouveau brouillon"), cx)));
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.find("window-capture-changed").label().unwrap().starts_with("The thread changed."));
        w.click("window-capture-attach", cx);
    })
    .unwrap();
    assert!(files(cx, "a").is_empty(), "ajout désactivé avant reconfirmation");
    // Un événement retardé pour l'ancien brouillon n'atteint aucun brouillon.
    let stale = cx.update(|cx| Destination { host: "local".into(), profile: crate::thread::excerpt_inbox::current_profile(cx), task: "a".into(), draft_version: 0 });
    let take = capture.read_with(cx, |v, _| v.generation);
    capture.update(cx, |_, cx| cx.emit(WindowCaptureAttached { destination: stale, file: draft_file("x.png", b"x"), take }));
    cx.run_until_parked();
    assert!(files(cx, "a").is_empty() && files(cx, "b").is_empty(), "retard refusé");
    assert!(cx.update(|cx| ToastsStore::global(cx).read(cx).items().iter().any(|t| t.text.contains("wasn’t added"))));
    // Changement de profil, puis retour : la destination doit quand même être reconfirmée.
    cx.update_window(window, |_, w, cx| w.click("window-capture-use-thread", cx)).unwrap();
    for protocol in [1, 3] {
        store.update(cx, |s, cx| {
            s.rpc_protocol = Some(protocol);
            cx.notify();
        });
        cx.run_until_parked();
    }
    assert!(capture.read_with(cx, |v, _| v.flow().unwrap().needs_confirmation()), "profil changé : reconfirmer, même en revenant");
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click("window-capture-use-thread", cx);
        w.render_frame(cx);
        w.click("window-capture-attach", cx);
    })
    .unwrap();
    cx.run_until_parked();
    let added = files(cx, "a");
    assert_eq!(added.len(), 1, "joint au brouillon reconfirmé");
    assert_eq!(cx.update(|cx| DraftsStore::global(cx).read(cx).draft("a").text), "Nouveau brouillon");
    assert!(files(cx, "b").is_empty());
}

#[gpui_kit::test]
fn us25_compositeur_depassement_pendant_l_apercu_refuse_sans_rien_joindre(cx: &mut TestAppContext) {
    let desk = Desk::new();
    desk.choose(Choice::Window(0));
    let (window, composer, _) = mount(cx, Some(desk.clone()));
    to_preview(cx, window);
    // Une autre fenêtre de la même session remplit le brouillon pendant l'aperçu.
    let full: Vec<DraftFile> = (0..ATTACHMENT_LIMITS.files).map(|i| draft_file(&format!("n{i}.txt"), b"x")).collect();
    cx.update(|cx| {
        DraftsStore::global(cx).update(cx, |d, cx| {
            let mut draft = d.draft("a");
            draft.files = full.clone();
            d.set_draft("a", draft, cx);
        })
    });
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click("window-capture-attach", cx);
        w.render_frame(cx);
        assert!(w.find("window-capture-notice").label().is_some_and(|l| !l.is_empty()), "le dépassement est dit");
        assert!(w.try_find("window-capture").is_some(), "l'aperçu reste ouvert");
    })
    .unwrap();
    assert_eq!(files(cx, "a"), full, "rien de plus n'est joint");
    let capture = capture_of(cx, &composer);
    assert!(capture.read_with(cx, |v, _| v.flow().unwrap().holds_original()));
    // Annulation au clavier : l'original est effacé, la sélection libérée, le focus revient au champ.
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.press("escape", cx);
        w.render_frame(cx);
        assert!(w.try_find("window-capture").is_none());
    })
    .unwrap();
    assert!(capture.read_with(cx, |v, _| v.flow().is_none()));
    assert_eq!(files(cx, "a"), full);
    assert_eq!(desk.counts(), (1, 1, 0));
}

#[gpui_kit::test]
fn us25_compositeur_clavier_ouvre_la_prise_et_echap_annule(cx: &mut TestAppContext) {
    let desk = Desk::new();
    desk.choose(Choice::Window(1));
    let (window, composer, _) = mount(cx, Some(desk.clone()));
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click("composer-attach", cx);
        w.render_frame(cx);
        w.press("down", cx);
        w.render_frame(cx);
        w.press("enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    let capture = capture_of(cx, &composer);
    assert!(matches!(capture.read_with(cx, |v, _| v.stage().cloned()), Some(Stage::Selected(_))));
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(!composer.read(cx).focus_handle(cx).is_focused(w), "le clavier est dans le dialogue");
        w.press("escape", cx);
        w.render_frame(cx);
        assert!(w.try_find("window-capture").is_none());
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(composer.read(cx).focus_handle(cx).is_focused(w), "le clavier revient au champ");
    })
    .unwrap();
    assert_eq!(desk.counts(), (1, 0, 0), "annulé avant capture : rien capturé, sélection libérée");
    assert!(files(cx, "a").is_empty());
}

#[gpui_kit::test]
fn us25_compositeur_quitte_pendant_la_prise_rien_n_est_joint_et_tout_est_libere(cx: &mut TestAppContext) {
    // Quitté pendant l'aperçu (fil changé, volet fermé, session détachée ailleurs).
    let desk = Desk::new();
    desk.choose(Choice::Window(1));
    let (window, composer, _) = mount(cx, Some(desk.clone()));
    to_preview(cx, window);
    assert_eq!(desk.counts(), (1, 1, 0));
    drop(composer);
    cx.update_window(window, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
    assert!(files(cx, "a").is_empty());
    // Quitté pendant la sélection : la réponse tardive du sélecteur est seulement libérée.
    desk.choose(Choice::Window(0));
    let (window, composer) = cx.update(reopen);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click("composer-attach", cx);
        w.render_frame(cx);
        w.click("attach-capture-window", cx);
    })
    .unwrap();
    drop(composer);
    cx.update_window(window, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
    assert_eq!(desk.counts(), (2, 1, 0), "aucune sélection orpheline, aucune capture de plus");
    // Quitté avec une fenêtre choisie, avant confirmation : la sélection système est libérée.
    desk.choose(Choice::Window(1));
    let (window, composer) = cx.update(reopen);
    open_from_menu(cx, window);
    assert!(matches!(capture_of(cx, &composer).read_with(cx, |v, _| v.stage().cloned()), Some(Stage::Selected(_))));
    assert_eq!(desk.counts(), (3, 1, 1), "sélection tenue tant que la prise est ouverte");
    drop(composer);
    cx.update_window(window, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
    assert_eq!(desk.counts(), (3, 1, 0), "libérée à la fermeture du compositeur, sans capture");
    // Au retour, aucune prise ne reprend : la destination est à choisir de nouveau.
    let (window, composer) = cx.update(reopen);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("window-capture").is_none());
    })
    .unwrap();
    assert!(capture_of(cx, &composer).read_with(cx, |v, _| v.flow().is_none()));
    assert!(files(cx, "a").is_empty() && files(cx, "b").is_empty());
}

#[gpui_kit::test]
fn us25_remplacement_dans_un_autre_compositeur_sans_notification_intermediaire(cx: &mut TestAppContext) {
    let desk = Desk::new();
    desk.choose(Choice::Window(1));
    let (window, composer, _) = mount(cx, Some(desk.clone()));
    to_preview(cx, window);
    let capture = capture_of(cx, &composer);
    cx.update(|cx| DraftsStore::global(cx).update(cx, |d, cx| {
        d.drop_draft("a", cx);
        d.set_draft("a", Draft::text("Le brouillon suivant"), cx);
    }));
    cx.run_until_parked();
    assert!(capture.read_with(cx, |v, _| v.flow().unwrap().needs_confirmation()));
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click("window-capture-attach", cx);
    }).unwrap();
    cx.run_until_parked();
    assert!(files(cx,"a").is_empty() && files(cx,"b").is_empty());
}

#[gpui_kit::test]
fn us25_echap_apres_confirmation_au_pointeur_annule_l_apercu(cx: &mut TestAppContext) {
    let desk = Desk::new();
    desk.choose(Choice::Window(1));
    let (window, composer, _) = mount(cx, Some(desk.clone()));
    to_preview(cx, window);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.press("escape",cx);
        w.render_frame(cx);
        assert!(w.try_find("window-capture").is_none());
    }).unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(composer.read(cx).focus_handle(cx).is_focused(w));
    }).unwrap();
    assert!(files(cx,"a").is_empty());
    assert_eq!(desk.counts(), (1,1,0));
}
