//! US25 (T125) : le dialogue sur deux fenêtres synthétiques homonymes, la cible disparue,
//! l'ajout manuel, le changement de fil. Aucune fenêtre, aucun écran ni presse-papiers réels.
//! Ces tests exercent la vue en contexte de test GPUI ; ils ne valent pas rendu réel (voir le
//! reçu I49-A01 pour la fixture à rendre par le coordinateur).

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Mutex;

use gpui_kit::{AnyWindowHandle, AppContext as _, Bounds, Entity, TestAppContext, WindowBounds, WindowOptions, size, test::TestWindowExt as _};
use inser_core::backend::window_capture::{Captured, CapturedFrame, Picked, WindowSelection, WindowToken};
use inser_core::i18n::{Language, with_language};

use super::*;

/// Deux fenêtres « Rapport » : 1 (rouge, échelle 1) et 2 (bleue, échelle 2) ; l'utilisateur
/// choisit `chosen` dans le sélecteur.
struct Twins {
    chosen: u64,
    closed: Mutex<Vec<u64>>,
    live: Mutex<HashMap<u64, u64>>,
    released: Mutex<Vec<u64>>,
    captures: Mutex<usize>,
    picks: std::sync::atomic::AtomicUsize,
}

impl Twins {
    fn new(chosen: u64) -> Arc<Self> {
        Arc::new(Self { chosen, closed: Mutex::default(), live: Mutex::default(), released: Mutex::default(), captures: Mutex::default(), picks: Default::default() })
    }

    fn close(&self, window: u64) {
        self.closed.lock().unwrap().push(window);
    }

    fn captures(&self) -> usize {
        *self.captures.lock().unwrap()
    }
}

impl Twins {
    fn frame(&self, selection: &WindowSelection) -> Result<CapturedFrame, CaptureError> {
        let window = *self.live.lock().unwrap().get(&selection.window.raw()).ok_or(CaptureError::TargetGone)?;
        if self.closed.lock().unwrap().contains(&window) {
            return Err(CaptureError::TargetGone);
        }
        let (w, h, color) = if window == 2 { (8, 6, [0, 0, 255, 255]) } else { (4, 3, [255, 0, 0, 255]) };
        *self.captures.lock().unwrap() += 1;
        CapturedFrame::new(selection.window, w, h, window as f32, color.repeat((w * h) as usize))
    }
}

impl WindowPicker for Twins {
    fn pick(&self, _: UserGesture) -> Picked {
        // Un jeton neuf par sélection : 102, puis 202…
        let token = 100 * (self.picks.fetch_add(1, std::sync::atomic::Ordering::SeqCst) as u64 + 1) + self.chosen;
        self.live.lock().unwrap().insert(token, self.chosen);
        let selection = WindowSelection { window: WindowToken::from_raw(token), title: "Rapport".into(), scale: self.chosen as f32 };
        Box::pin(std::future::ready(Ok(selection)))
    }

    fn capture(&self, selection: &WindowSelection) -> Captured {
        Box::pin(std::future::ready(self.frame(selection)))
    }

    fn release(&self, selection: &WindowSelection) {
        self.live.lock().unwrap().remove(&selection.window.raw());
        self.released.lock().unwrap().push(selection.window.raw());
    }
}

fn dest(task: &str) -> Destination {
    Destination { host: "local".into(), profile: "kernel".into(), task: task.into(), draft_version: 0 }
}

type Events = (Rc<RefCell<Vec<WindowCaptureAttached>>>, Rc<RefCell<Vec<Destination>>>);

fn open(cx: &mut TestAppContext, picker: Option<Arc<dyn WindowPicker>>) -> (AnyWindowHandle, Entity<WindowCapture>, Events) {
    let attached: Rc<RefCell<Vec<WindowCaptureAttached>>> = Rc::default();
    let manual: Rc<RefCell<Vec<Destination>>> = Rc::default();
    let (a, m) = (attached.clone(), manual.clone());
    let (window, view) = cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_window_picker(picker, cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(720.0), px(600.0)) })),
            ..Default::default()
        };
        let (window, view) = gpui_kit::open_window(options, cx, |_, cx| cx.new(WindowCapture::new)).unwrap();
        cx.subscribe(&view, move |_, e: &WindowCaptureAttached, _| a.borrow_mut().push(WindowCaptureAttached { destination: e.destination.clone(), file: e.file.clone(), take: e.take })).detach();
        cx.subscribe(&view, move |_, e: &WindowCaptureManualAdd, _| m.borrow_mut().push(e.destination.clone())).detach();
        (window, view)
    });
    (window, view, (attached, manual))
}

/// Jusqu'à l'aperçu de la fenêtre `chosen`, pour le fil `t1`.
fn to_preview(cx: &mut TestAppContext, window: AnyWindowHandle, view: &Entity<WindowCapture>) {
    view.update(cx, |v, cx| {
        v.set_current(dest("t1"), "Fil 1", vec![], cx);
        v.start(dest("t1"), "Fil 1", UserGesture::explicit(), cx);
    });
    cx.run_until_parked();
    cx.update_window(window,|_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("window-capture-target").label(), Some("Window “Rapport”"));
        w.click("window-capture-confirm", cx);
    })
    .unwrap();
    cx.run_until_parked();
}

#[test]
fn us25_un_glissement_devient_un_rectangle_de_l_original() {
    // Image recadrée de 8 × 6 pixels à partir de (2, 0), affichée en 480 × 360.
    let display = display_size((8, 6));
    assert_eq!(display, (480.0, 360.0));
    assert_eq!(drag_rect((240.0, 120.0), (120.0, 60.0), display, (8, 6), (2, 0)), Some(PixelRect { x: 4, y: 1, width: 2, height: 1 }));
    assert_eq!(drag_rect((10.0, 10.0), (11.0, 40.0), display, (8, 6), (0, 0)), None, "un clic ne masque rien");
}

#[gpui_kit::test]
fn us25_deux_fenetres_homonymes_un_seul_ajout_de_la_seconde_masquee(cx: &mut TestAppContext) {
    let picker = Twins::new(2);
    let (window, view, (attached, manual)) = open(cx, Some(picker.clone()));
    to_preview(cx, window, &view);
    assert_eq!(view.read_with(cx, |v, _| v.stage().cloned()), Some(Stage::Preview));
    assert_eq!(*picker.released.lock().unwrap(), [102], "sélection système libérée après la capture");
    view.update(cx, |v, cx| {
        v.set_tool(Tool::Mask, cx);
        v.apply(PixelRect { x: 4, y: 2, width: 2, height: 2 }, cx);
        assert_eq!(v.flow().unwrap().masks().len(), 1);
        let image = v.flow().unwrap().preview().unwrap();
        assert_eq!(image.rgba().chunks(4).filter(|p| *p == [0, 0, 0, 255]).count(), 4);
        assert!(image.rgba().chunks(4).all(|p| p != [255, 0, 0, 255]), "jamais la première fenêtre");
    });
    cx.update_window(window,|_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("window-capture-preview").label(), Some("Preview of the image to add, 8 × 6 pixels. Drag to crop or mask."));
        assert_eq!(w.find("window-capture-destination").label(), Some("Will be added to Fil 1"));
        w.click("window-capture-attach", cx);
        w.render_frame(cx);
        assert!(w.try_find("window-capture").is_none(), "le dialogue se ferme");
    })
    .unwrap();
    let attached = attached.borrow();
    assert_eq!(attached.len(), 1, "une seule pièce");
    assert_eq!((attached[0].destination.task.as_str(), attached[0].file.name.as_str()), ("t1", "window-capture.png"));
    assert!(attached[0].file.content.starts_with("data:image/png;base64,"));
    assert_eq!((picker.captures(), manual.borrow().len()), (1, 0));
}

#[gpui_kit::test]
fn us25_fenetre_disparue_aucune_autre_capture_et_ajout_manuel(cx: &mut TestAppContext) {
    let picker = Twins::new(2);
    let (window, view, (attached, manual)) = open(cx, Some(picker.clone()));
    view.update(cx, |v, cx| v.start(dest("t1"), "Fil 1", UserGesture::explicit(), cx));
    cx.run_until_parked();
    picker.close(2);
    cx.update_window(window,|_, w, cx| {
        w.render_frame(cx);
        w.click("window-capture-confirm", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(view.read_with(cx, |v, _| v.stage().cloned()), Some(Stage::Failed(CaptureError::TargetGone)));
    cx.update_window(window,|_, w, cx| {
        with_language(Language::French, || {
            w.render_frame(cx);
            assert_eq!(w.find("window-capture-manual").label(), Some("Ajouter une image manuellement…"));
            assert!(w.find("window-capture-error").label().unwrap().starts_with("La fenêtre choisie n’est plus disponible."));
        });
        w.render_frame(cx);
        assert_eq!(w.find("window-capture-manual").label(), Some("Add an image manually…"));
        w.click("window-capture-manual", cx);
    })
    .unwrap();
    assert_eq!(*manual.borrow(), [dest("t1")]);
    assert_eq!((attached.borrow().len(), picker.captures()), (0, 0), "zéro pièce, zéro capture de secours");
    assert_eq!(*picker.released.lock().unwrap(), [102]);
    assert!(view.read_with(cx, |v, _| v.flow().is_none()));
}

#[gpui_kit::test]
fn us25_changer_de_fil_desactive_l_ajout_jusqu_a_reconfirmation(cx: &mut TestAppContext) {
    let picker = Twins::new(2);
    let (window, view, (attached, _)) = open(cx, Some(picker.clone()));
    to_preview(cx, window, &view);
    view.update(cx, |v, cx| v.set_current(dest("t2"), "Fil 2", vec![], cx));
    cx.update_window(window,|_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("window-capture-changed").label(), Some("The thread changed. Add this image to Fil 2 instead?"));
        w.click("window-capture-attach", cx);
    })
    .unwrap();
    assert!(attached.borrow().is_empty(), "ajout désactivé tant que la destination n'est pas reconfirmée");
    view.update(cx, |v, cx| v.attach(cx));
    assert!(attached.borrow().is_empty());
    cx.update_window(window,|_, w, cx| {
        w.render_frame(cx);
        assert!(w.find("window-capture-notice").label().unwrap().contains("Confirm where to add"));
        w.click("window-capture-use-thread", cx);
        w.render_frame(cx);
        assert_eq!(w.find("window-capture-destination").label(), Some("Will be added to Fil 2"));
        w.click("window-capture-attach", cx);
    })
    .unwrap();
    assert_eq!(attached.borrow().iter().map(|a| a.destination.task.clone()).collect::<Vec<_>>(), ["t2"]);
}

#[gpui_kit::test]
fn us25_une_reponse_tardive_du_selecteur_ne_sert_pas_la_nouvelle_prise(cx: &mut TestAppContext) {
    let picker = Twins::new(2);
    let (_, view, (attached, _)) = open(cx, Some(picker.clone()));
    // Fermé puis relancé avant que le premier sélecteur réponde.
    view.update(cx, |v, cx| {
        v.start(dest("t1"), "Fil 1", UserGesture::explicit(), cx);
        v.dismiss(cx);
        v.start(dest("t2"), "Fil 2", UserGesture::explicit(), cx);
    });
    cx.run_until_parked();
    assert_eq!(*picker.released.lock().unwrap(), [102], "la première sélection est seulement libérée");
    let stage = view.read_with(cx, |v, _| v.stage().cloned());
    assert!(matches!(stage, Some(Stage::Selected(ref s)) if s.window.raw() == 202), "{stage:?}");
    view.update(cx, |v, cx| v.confirm(cx));
    cx.run_until_parked();
    view.update(cx, |v, cx| v.attach(cx));
    assert_eq!(attached.borrow().iter().map(|a| a.destination.task.clone()).collect::<Vec<_>>(), ["t2"]);
    assert_eq!(picker.captures(), 1);
}

#[gpui_kit::test]
fn us25_fermer_l_apercu_ou_sans_selecteur_rien_n_est_joint(cx: &mut TestAppContext) {
    let picker = Twins::new(1);
    let (window, view, (attached, _)) = open(cx, Some(picker.clone()));
    to_preview(cx, window, &view);
    cx.update_window(window,|_, w, cx| {
        w.render_frame(cx);
        w.click("window-capture-cancel", cx);
        w.render_frame(cx);
        assert!(w.try_find("window-capture").is_none());
    })
    .unwrap();
    assert!(view.read_with(cx, |v, _| v.flow().is_none()) && attached.borrow().is_empty());
    // Sans sélecteur installé : indisponible, seul l'ajout manuel est proposé.
    cx.update(|cx| set_window_picker(None, cx));
    assert!(!cx.update(|cx| window_capture_available(cx)));
    view.update(cx, |v, cx| v.start(dest("t1"), "Fil 1", UserGesture::explicit(), cx));
    assert_eq!(view.read_with(cx, |v, _| v.stage().cloned()), Some(Stage::Failed(CaptureError::Unavailable)));
    cx.update_window(window,|_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("window-capture-manual").is_some());
    })
    .unwrap();
    assert_eq!(picker.captures(), 1);
}

#[gpui_kit::test]
fn ani_fenetre_masquer_puis_fermer_rend_les_textures(cx: &mut TestAppContext) {
    let (window, view, _) = open(cx, Some(Twins::new(2)));
    to_preview(cx, window, &view);
    let shown = |cx: &mut TestAppContext| cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        let source = view.read(cx).shown.as_ref().unwrap().0.clone();
        let image = source.read(cx).texture();
        assert!(w.has_image_atlas_entry(&image));
        image
    }).unwrap();
    let before = shown(cx);
    crate::widgets::painted::check_return(cx, window, &view, &before);
    view.update(cx, |v, cx| {
        v.set_tool(Tool::Mask, cx);
        v.apply(PixelRect { x: 4, y: 2, width: 2, height: 2 }, cx);
    });
    cx.run_until_parked();
    let after = shown(cx);
    assert_ne!(before.id, after.id);
    cx.update_window(window, |_, w, _| assert!(!w.has_image_atlas_entry(&before))).unwrap();
    view.update(cx, |v, cx| v.dismiss(cx));
    cx.run_until_parked();
    cx.update_window(window, |_, w, _| assert!(!w.has_image_atlas_entry(&after))).unwrap();
}
