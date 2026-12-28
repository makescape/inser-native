//! ANI-A02 : l'image de la page dans la vraie vue, sur le double synthétique du moteur
//! (`inser_agents::review::preview::double`). Aucun navigateur, processus, socket ni réseau ;
//! atlas sans GPU de la plateforme de test (il compte les textures, sans pixels).
//!
//! La vue est montée dans une colonne ([`Column`]) qui peut la cacher (autre onglet) et porte une
//! sonde peinte juste après elle : à **chaque** dessin de la fenêtre, demandé par l'essai ou fait
//! d'office par la plateforme de test, la sonde relève ce que la surface vient de peindre
//! ([`PreviewPane::painted_frame`] : image décodée et présente dans l'atlas de la fenêtre).

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use futures::channel::oneshot;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, Bounds, RenderImage, TestAppContext, WindowBounds, WindowOptions, point, size};
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::review::preview::double::{FakeControl, FakeEngine, PNG_1X1, frame_marker};
use inser_agents::review::preview::{open_verified, set_preview_host};
use inser_core::backend::preview::{EngineCapabilities, EngineCommand, EngineEvent, InputRefusal, PreviewHost, TabId};
use inser_core::session_panel::servers::{ProcessIdentity, VerifiedLink};
use inser_core::{Core, Paths};

use super::*;

#[derive(Default)]
pub(super) struct Trace {
    gate: Option<oneshot::Receiver<()>>,
    resume: Option<oneshot::Sender<()>>,
    started: Vec<Arc<[u8]>>,
    decoded: Vec<Arc<RenderImage>>,
    track_textures: bool,
}

impl Trace {
    pub(super) fn start(&mut self, frame: &PreviewFrame) -> Option<oneshot::Receiver<()>> {
        self.started.push(frame.png.clone());
        self.gate.take()
    }

    pub(super) fn finish(&mut self, image: &Arc<RenderImage>) {
        if self.track_textures {
            self.decoded.push(image.clone());
        }
    }
}

impl PreviewPane {
    fn painted_frame(pane: &Entity<Self>, window: &Window, cx: &App) -> Option<(Arc<[u8]>, Arc<RenderImage>)> {
        let (frame, image, _) = pane.read(cx).painted.as_ref()?;
        window.has_image_atlas_entry(image).then(|| (frame.png.clone(), image.clone()))
    }

    fn decode_log(pane: &Entity<Self>, cx: &App) -> (Vec<Arc<[u8]>>, Vec<Arc<RenderImage>>) {
        let trace = &pane.read(cx).trace;
        (trace.started.clone(), trace.decoded.clone())
    }

    fn hold_decodes(pane: &Entity<Self>, hold: bool, cx: &mut App) {
        pane.update(cx, |this, _| {
            if hold {
                let (tx, rx) = oneshot::channel();
                this.trace.gate = Some(rx);
                this.trace.resume = Some(tx);
            } else {
                this.trace.resume.take().unwrap().send(()).unwrap();
            }
        });
    }
}

/// Un dessin de la fenêtre vu par la sonde : la vue cachée, ou ce que sa surface a peint (repère
/// de l'image, `None` : rien).
#[derive(Clone, Debug, PartialEq)]
enum Seen {
    Hidden,
    Painted(Option<String>),
}

type Probe = Rc<RefCell<Vec<Seen>>>;

/// La colonne de droite réduite à l'onglet d'aperçu, plus la sonde.
struct Column {
    /// `None` : l'onglet d'aperçu a été retiré de la colonne.
    pane: Option<Entity<PreviewPane>>,
    shown: Rc<Cell<bool>>,
    probe: Probe,
    check_each_paint: bool,
    /// Durée de chaque dessin sur le fil principal : du rendu de la colonne à la peinture de la
    /// sonde (rendu, mise en page, préparation et peinture de toute la fenêtre).
    draw_time: Rc<RefCell<Vec<Duration>>>,
    started: Rc<Cell<Option<std::time::Instant>>>,
}

impl Render for Column {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let (pane, probe, shown) = (self.pane.clone(), self.probe.clone(), self.shown.get());
        self.started.set(Some(std::time::Instant::now()));
        let (started, draw_time) = (self.started.clone(), self.draw_time.clone());
        div()
            .size_full()
            .flex()
            .flex_col()
            // Dans le seul essai de continuité, retirer la texture avant la peinture. Ainsi
            // une entrée de l'atlas laissée par le dessin précédent ne suffit pas à la sonde.
            .when(self.check_each_paint, |d| {
                let target = self.pane.clone().unwrap();
                d.child(canvas(|_, _, _| {}, move |_, _, window, cx| {
                    if let Some((_, image, _)) = &target.read(cx).painted {
                        window.drop_image(image.clone()).unwrap();
                    }
                }).absolute().size_0())
            })
            .when(shown, |d| d.children(self.pane.clone()))
            .child(
                canvas(
                    |_, _, _| {},
                    move |_, _, window, cx| {
                        let seen = match &pane {
                            Some(pane) if shown => Seen::Painted(PreviewPane::painted_frame(pane, window, cx).map(|(png, _)| marker_of(&png))),
                            _ => Seen::Hidden,
                        };
                        probe.borrow_mut().push(seen);
                        if let Some(t) = started.take() {
                            draw_time.borrow_mut().push(t.elapsed());
                        }
                    },
                )
                .absolute()
                .size_0(),
            )
    }
}

struct Live {
    _dir: tempfile::TempDir,
    _core: Arc<Core>,
    engine: FakeControl,
    id: u64,
    tab: TabId,
    window: AnyWindowHandle,
    pane: Entity<PreviewPane>,
    column: Entity<Column>,
    shown: Rc<Cell<bool>>,
    probe: Probe,
}

fn link() -> VerifiedLink {
    VerifiedLink {
        url: "http://127.0.0.1:3000/".into(),
        mode: LinkMode::Verified,
        task_id: "desk-a".into(),
        process: Some(ProcessIdentity { pid: 3000, started: 1 }),
        checked_at_ms: inser_agents::now_ms(),
    }
}

/// Un aperçu en direct sur le double (sélection d'élément annoncée), monté dans sa colonne.
fn open_live(cx: &mut TestAppContext) -> Live {
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let core = Arc::new(
        Core::new(Paths { data_dir: Some(dir.path().join("roaming")), local_data_dir: Some(dir.path().join("local")) }).unwrap(),
    );
    let (engine, control) = FakeEngine::new(EngineCapabilities::full("fake").with_proof(true, true));
    let host = Arc::new(PreviewHost::new(Ok(Arc::new(engine)), dir.path().join("profiles")));
    cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        cx.set_global(inser_ui::core::CoreHandle(core.clone()));
        inser_agents::review::tabs::ReviewTabs::init(cx);
        set_local_store(cx, LocalStore::memory());
        set_preview_host(cx, Some(host));
    });
    let id = cx.update(|cx| open_verified(cx, "desk-a", link()));
    let (shown, probe): (Rc<Cell<bool>>, Probe) = (Rc::new(Cell::new(true)), Rc::default());
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(640.0), px(480.0)) })),
        ..Default::default()
    };
    let (column_shown, column_probe) = (shown.clone(), probe.clone());
    let (window, column) = cx
        .update(|cx| {
            gpui_kit::open_window(options, cx, move |window, cx| {
                let pane = cx.new(|cx| PreviewPane::new(id, "desk-a", window, cx));
                cx.new(|_| Column { pane: Some(pane), shown: column_shown, probe: column_probe, check_each_paint: false, draw_time: Rc::default(), started: Rc::default() })
            })
        })
        .unwrap();
    let pane = cx.update(|cx| column.read(cx).pane.clone()).unwrap();
    let mut live = Live { _dir: dir, _core: core, engine: control, id, tab: TabId(0), window, pane, column, shown, probe };
    settle(cx, &live, "en direct", |cx| snap(cx, id).is_some_and(|s| s.status == PreviewStatus::Live && !s.frame_is_stale && s.viewport.width < 640));
    live.tab = snap(cx, id).unwrap().tab;
    settle(cx, &live, "première image peinte", |cx| painted(cx, &live).is_some());
    live
}

fn render(cx: &mut TestAppContext, window: AnyWindowHandle) {
    cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
    cx.run_until_parked();
}

fn settle(cx: &mut TestAppContext, live: &Live, what: &str, mut done: impl FnMut(&mut TestAppContext) -> bool) {
    let reached = crate::test_wait::until(Duration::from_millis(5), || {
        render(cx, live.window);
        cx.executor().advance_clock(Duration::from_millis(50));
        render(cx, live.window);
        done(cx)
    });
    assert!(reached, "délai dépassé : {what}");
}

fn snap(cx: &mut TestAppContext, id: u64) -> Option<TabSnapshot> {
    cx.update(|cx| PreviewTabs::global(cx).read(cx).entry(id).and_then(|e| e.snapshot().cloned()))
}

/// Envoie l'image `png` par le double et attend qu'elle soit publiée ; la plateforme de test
/// dessine d'office ce qui a changé, la sonde le relève.
fn emit(cx: &mut TestAppContext, live: &Live, png: &[u8]) {
    live.engine.emit(live.tab, EngineEvent::Frame { png: png.to_vec(), ack: 1 });
    let reached = crate::test_wait::until(Duration::from_millis(1), || {
        cx.run_until_parked();
        snap(cx, live.id).and_then(|s| s.frame).is_some_and(|f| *f.png == *png)
    });
    assert!(reached, "délai dépassé : image publiée");
}

/// Une image du double, distincte de toutes les autres par son repère.
fn page(k: usize) -> Vec<u8> {
    let mut png = PNG_1X1.to_vec();
    png.extend_from_slice(format!("|ani|{k}").as_bytes());
    png
}

fn marker_of(png: &[u8]) -> String {
    frame_marker(png).unwrap_or_default()
}

/// Dessine la fenêtre ; ce que la surface a peint dans ce dessin.
fn painted(cx: &mut TestAppContext, live: &Live) -> Option<(Arc<[u8]>, Arc<RenderImage>)> {
    let pane = live.pane.clone();
    cx.update_window(live.window, |_, w, cx| {
        w.render_frame(cx);
        PreviewPane::painted_frame(&pane, w, cx)
    })
    .unwrap()
}

/// Les dessins relevés depuis `from`, la vue montrée.
fn draws_since(live: &Live, from: usize) -> Vec<Option<String>> {
    live.probe.borrow()[from..].iter().filter_map(|s| match s {
        Seen::Painted(p) => Some(p.clone()),
        Seen::Hidden => None,
    }).collect()
}

fn label_of(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) -> String {
    cx.update_window(window, |_, w, _| w.find(id).label().map(str::to_string).unwrap_or_default()).unwrap()
}

/// Les textures de `images` encore présentes dans l'atlas de la fenêtre.
fn live_textures(cx: &mut TestAppContext, window: AnyWindowHandle, images: &[Arc<RenderImage>]) -> usize {
    cx.update_window(window, |_, w, _| images.iter().filter(|i| w.has_image_atlas_entry(i)).count()).unwrap()
}

fn keep(seen: &mut Vec<Arc<RenderImage>>, image: Arc<RenderImage>) {
    if !seen.iter().any(|i| i.id == image.id) {
        seen.push(image);
    }
}

fn set_shown(cx: &mut TestAppContext, live: &Live, shown: bool) {
    live.shown.set(shown);
    let column = live.column.clone();
    cx.update(|cx| column.update(cx, |_, cx| cx.notify()));
}

/// Mesure (ANI-A02) : coût par image sur le fil principal, images de 1112 × 1592 pixels comme
/// celles du relevé RC23-A02. Les dessins sont chronométrés par la colonne ; le décodage, hors du
/// fil principal dans le produit, tourne entre les dessins sur le fil de l'essai et n'est pas
/// compté. L'atlas de test n'envoie aucun pixel au GPU : l'envoi de la texture n'est pas compté.
#[gpui_kit::test]
fn ani_mesure_cout_par_image(cx: &mut TestAppContext) {
    use inser_core::backend::preview::proof::{RgbaImage, encode_png};
    let mut live = open_live(cx);
    cx.simulate_window_resize(live.window, size(px(600.0), px(900.0)));
    settle(cx, &live, "vue haute", |cx| snap(cx, live.id).is_some_and(|s| s.viewport.height > 800 && !s.frame_is_stale));
    live.tab = snap(cx, live.id).unwrap().tab;
    let (w, h) = (1112u32, 1592u32);
    let frames: Vec<Vec<u8>> = (0..40u32)
        .map(|k| {
            let mut image = RgbaImage::filled(w, h, [255, 255, 255, 255]);
            for (i, px) in image.pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let (x, y) = (i as u32 % w, i as u32 / w);
                px.copy_from_slice(&[(x + k * 7) as u8, (y + k * 3) as u8, ((x ^ y) >> 2) as u8, 255]);
            }
            encode_png(&image)
        })
        .collect();
    let column = live.column.clone();
    let times = cx.update(|cx| column.read(cx).draw_time.clone());
    times.borrow_mut().clear();
    let from = live.probe.borrow().len();
    for png in &frames {
        emit(cx, &live, png);
    }
    let last = frames.last().unwrap().clone();
    settle(cx, &live, "dernière image peinte", |cx| painted(cx, &live).is_some_and(|(png, _)| *png == *last));
    let draws = draws_since(&live, from);
    let total: Duration = times.borrow().iter().sum();
    let max = times.borrow().iter().max().copied().unwrap_or_default();
    eprintln!(
        "ANI-A02 mesure : {} images de {w} × {h}, {} dessins, {} sans image, fil principal {:.2} ms par image, {:.2} ms par dessin, pire dessin {:.2} ms",
        frames.len(),
        draws.len(),
        draws.iter().filter(|d| d.is_none()).count(),
        total.as_secs_f64() * 1000.0 / frames.len() as f64,
        total.as_secs_f64() * 1000.0 / times.borrow().len().max(1) as f64,
        max.as_secs_f64() * 1000.0,
    );
    assert!(draws.iter().all(Option::is_some), "dessin sans image");
}

/// Page animée : 200 arrivées successives, sans forcer le rendu entre deux publications.
/// Aucun dessin de la fenêtre ne laisse la surface vide ; l'image peinte n'a jamais plus d'une
/// image de retard ; la dernière finit affichée.
#[gpui_kit::test]
fn ani_suite_rapide_jamais_vide_et_derniere_image(cx: &mut TestAppContext) {
    let live = open_live(cx);
    live.column.update(cx, |c, cx| {
        c.check_each_paint = true;
        cx.notify();
    });
    let from = live.probe.borrow().len();
    for k in 0..200 {
        let start = live.probe.borrow().len();
        emit(cx, &live, &page(k));
        let draws = draws_since(&live, start);
        assert!(draws.contains(&Some(marker_of(&page(k)))), "image {k} absente avant la suivante");
    }
    let last = page(199);
    settle(cx, &live, "dernière image peinte", |cx| painted(cx, &live).is_some_and(|(png, _)| *png == *last));
    let draws = draws_since(&live, from);
    assert!(draws.len() >= 200, "{} dessins relevés", draws.len());
    let empty = draws.iter().filter(|d| d.is_none()).count();
    eprintln!("200 publications, {} dessins, {empty} sans image", draws.len());
    assert_eq!(empty, 0, "{empty} dessins sur {} sans image", draws.len());
    // Les repères ne reculent pas.
    let order: Vec<usize> = draws.iter().flatten().filter_map(|m| m.rsplit('|').next()?.parse().ok()).collect();
    assert!(order.windows(2).all(|w| w[0] <= w[1]), "les images peintes reculent");
    assert_eq!(order.last(), Some(&199));
    assert_eq!(label_of(cx, live.window, "preview-frame"), "Page image");
}

/// 500 images, chacune peinte : une seule texture vivante, celle de l'image affichée ; zéro quand
/// l'onglet d'aperçu est fermé.
#[gpui_kit::test]
fn ani_textures_bornees_apres_500_images_et_rendues_a_la_fermeture(cx: &mut TestAppContext) {
    let live = open_live(cx);
    live.pane.update(cx, |p, _| p.trace.track_textures = true);
    let mut seen = Vec::new();
    use inser_core::backend::preview::proof::{RgbaImage, encode_png};
    for k in 0..500u16 {
        let [red, green] = k.to_le_bytes();
        let png = encode_png(&RgbaImage::filled(1, 1, [red, green, 42, 255]));
        emit(cx, &live, &png);
        let (shown, image) = painted(cx, &live).unwrap_or_else(|| panic!("image {k} non peinte"));
        assert_eq!(*shown, *png, "image {k}");
        assert_eq!(image.as_bytes(0).unwrap(), [42, green, red, 255], "pixels BGRA de l'image {k}");
        keep(&mut seen, image);
    }
    assert!(seen.len() >= 500, "{} textures observées", seen.len());
    assert_eq!(live_textures(cx, live.window, &seen), 1, "une seule texture vivante, celle de l'image affichée");
    // Toutes les images décodées par la vue, observées ou non.
    let pane = live.pane.clone();
    let (_, all) = cx.update(|cx| PreviewPane::decode_log(&pane, cx));
    assert_eq!(all.len(), 500, "un décodage par image");
    assert_eq!(live_textures(cx, live.window, &all), 1, "sur {} images décodées", all.len());
    cx.update(|cx| PreviewTabs::global(cx).update(cx, |p, cx| p.close(live.id, cx)));
    render(cx, live.window);
    assert_eq!(live_textures(cx, live.window, &seen), 0, "onglet fermé : textures rendues");
    assert_eq!(live_textures(cx, live.window, &all), 0, "onglet fermé : textures rendues");
    assert_eq!(label_of(cx, live.window, "preview-gone"), "This preview is closed.");
}

/// La vue quitte la fenêtre (onglet retiré de la colonne) : ses textures sont rendues.
#[gpui_kit::test]
fn ani_vue_quittee_textures_rendues(cx: &mut TestAppContext) {
    let live = open_live(cx);
    live.pane.update(cx, |p, _| p.trace.track_textures = true);
    let mut seen = Vec::new();
    for k in 0..20 {
        emit(cx, &live, &page(k));
        if let Some((_, image)) = painted(cx, &live) {
            keep(&mut seen, image);
        }
    }
    assert!(!seen.is_empty());
    assert_eq!(live_textures(cx, live.window, &seen), 1);
    let (_, all) = cx.update(|cx| PreviewPane::decode_log(&live.pane, cx));
    let Live { pane, column, window, .. } = live;
    drop(pane);
    cx.update(|cx| column.update(cx, |c, cx| {
        c.pane = None;
        cx.notify();
    }));
    drop(column);
    render(cx, window);
    render(cx, window);
    assert_eq!(live_textures(cx, window, &seen), 0, "vue quittée : textures rendues");
    assert_eq!(live_textures(cx, window, &all), 0, "vue quittée : textures rendues");
}

/// Une seule image en préparation à la fois : pendant qu'elle se décode (retenue ici, comme sur
/// une machine chargée), les images reçues ne lancent rien ; prête, elle est peinte, puis la plus
/// récente part ; les intermédiaires ne sont jamais décodées ni peintes. La page s'arrête : sa
/// dernière image est affichée.
#[gpui_kit::test]
fn ani_une_image_a_la_fois_intermediaires_sautees(cx: &mut TestAppContext) {
    let live = open_live(cx);
    let pane = live.pane.clone();
    for round in 0..3 {
        cx.update(|cx| PreviewPane::hold_decodes(&pane, true, cx));
        let (started_before, _) = cx.update(|cx| PreviewPane::decode_log(&pane, cx));
        let from = live.probe.borrow().len();
        let frames: Vec<Vec<u8>> = (0..6).map(|k| page(1000 * (round + 1) + k)).collect();
        for png in &frames {
            emit(cx, &live, png);
            render(cx, live.window);
        }
        let (started, _) = cx.update(|cx| PreviewPane::decode_log(&pane, cx));
        assert_eq!(started.len() - started_before.len(), 1, "tour {round} : une seule image en préparation");
        assert_eq!(*started[started_before.len()], *frames[0], "tour {round} : la première reçue");
        cx.update(|cx| PreviewPane::hold_decodes(&pane, false, cx));
        let last = frames.last().unwrap().clone();
        // Seule la fin du décodage doit provoquer les deux derniers dessins de la salve.
        let released = live.probe.borrow().len();
        cx.run_until_parked();
        assert_eq!(draws_since(&live, released).last(), Some(&Some(marker_of(&last))), "tour {round} : dernier dessin spontané");
        let (started, _) = cx.update(|cx| PreviewPane::decode_log(&pane, cx));
        let launched: Vec<String> = started[started_before.len()..].iter().map(|p| marker_of(p)).collect();
        assert_eq!(launched, vec![marker_of(&frames[0]), marker_of(&last)], "tour {round} : intermédiaires sautées");
        let draws = draws_since(&live, from);
        assert!(draws.iter().all(Option::is_some), "tour {round} : dessin vide");
        assert!(draws.contains(&Some(marker_of(&frames[0]))), "tour {round} : première image prête sautée");
        for skipped in &frames[1..5] {
            assert!(!draws.contains(&Some(marker_of(skipped))), "tour {round} : {} peinte", marker_of(skipped));
        }
        // Plus rien ne bouge : la dernière reste, aucun autre décodage.
        for _ in 0..3 {
            render(cx, live.window);
        }
        let (again, _) = cx.update(|cx| PreviewPane::decode_log(&pane, cx));
        assert_eq!(again.len(), started.len(), "tour {round} : page immobile, rien à décoder");
        assert_eq!(painted(cx, &live).map(|(png, _)| marker_of(&png)), Some(marker_of(&last)));
    }
}

/// L'onglet d'aperçu caché puis remontré (changement d'onglet de la colonne) pendant que la page
/// bouge : au retour, aucun dessin vide ; l'image la plus récente finit peinte.
#[gpui_kit::test]
fn ani_changement_d_onglet_et_retour_jamais_vide(cx: &mut TestAppContext) {
    let live = open_live(cx);
    for round in 0..3 {
        set_shown(cx, &live, false);
        render(cx, live.window);
        let mut last = Vec::new();
        for k in 0..5 {
            last = page(round * 10 + k);
            emit(cx, &live, &last);
        }
        let from = live.probe.borrow().len();
        set_shown(cx, &live, true);
        settle(cx, &live, "image la plus récente", |cx| painted(cx, &live).is_some_and(|(png, _)| *png == *last));
        let draws = draws_since(&live, from);
        assert!(!draws.is_empty() && draws.iter().all(Option::is_some), "tour {round} : au retour, dessins {draws:?}");
    }
}

/// Entre dans le mode sélection de la preuve.
fn start_pick(cx: &mut TestAppContext, live: &Live) {
    for id in ["preview-proof", "preview-proof-pick"] {
        cx.update_window(live.window, |_, w, cx| {
            w.render_frame(cx);
            w.click(id, cx);
        })
        .unwrap();
        render(cx, live.window);
    }
    assert!(cx.update(|cx| PreviewTabs::global(cx).read(cx).entry(live.id).is_some_and(|e| e.picking())), "mode sélection");
}

fn picks(live: &Live) -> usize {
    live.engine.commands(live.tab).iter().filter(|c| matches!(c, EngineCommand::Pick { .. })).count()
}

/// L'image peinte n'est pas `latest` : elle est dite figée, et une sélection sur elle est refusée
/// sans rien envoyer au moteur.
fn kept_image_is_frozen_and_refuses_selection(cx: &mut TestAppContext, live: &Live, latest: &Arc<[u8]>, what: &str) {
    let painted_now = painted(cx, live).map(|(png, _)| png);
    assert!(painted_now.is_some(), "{what} : la surface n'a rien peint");
    assert!(painted_now.is_some_and(|png| !Arc::ptr_eq(&png, latest)), "{what} : l'image gardée devait être l'ancienne");
    assert_eq!(label_of(cx, live.window, "preview-frame"), "Frozen image of the page", "{what} : l'image peinte n'est plus la page");
    let before = picks(live);
    cx.update_window(live.window, |_, w, cx| w.click_at("preview-surface", point(px(21.0), px(31.0)), cx)).unwrap();
    cx.run_until_parked();
    let notice = cx.update(|cx| PreviewTabs::global(cx).read(cx).entry(live.id).and_then(|e| e.notice()));
    assert_eq!(notice, Some(InputRefusal::StaleFrame), "{what} : sélection sur l'image gardée refusée");
    assert_eq!(picks(live), before, "{what} : rien n'est parti au moteur");
    assert!(cx.update(|cx| PreviewTabs::global(cx).read(cx).entry(live.id).is_some_and(|e| e.picking())), "{what} : la sélection reste ouverte");
}

/// Changement de taille, image de la nouvelle vue encore en préparation : l'image gardée (autre
/// vue) reste peinte, dite figée, et la sélection sur elle est refusée ; puis l'image de la
/// nouvelle vue la remplace, dite « Image de la page ».
#[gpui_kit::test]
fn ani_changement_de_taille_image_gardee_figee_et_selection_refusee(cx: &mut TestAppContext) {
    let live = open_live(cx);
    start_pick(cx, &live);
    let before = snap(cx, live.id).unwrap().viewport;
    let pane = live.pane.clone();
    cx.update(|cx| PreviewPane::hold_decodes(&pane, true, cx));

    // La nouvelle taille part après l'anti-rebond ; le double répond par une image de cette vue.
    let from = live.probe.borrow().len();
    cx.simulate_window_resize(live.window, size(px(520.0), px(400.0)));
    render(cx, live.window);
    let reached = crate::test_wait::until(Duration::from_millis(1), || {
        cx.executor().advance_clock(RESIZE_DEBOUNCE * 2);
        cx.run_until_parked();
        snap(cx, live.id).is_some_and(|s| s.viewport != before && s.frame.as_ref().is_some_and(|f| f.fields.viewport == s.viewport))
    });
    assert!(reached, "délai dépassé : image de la nouvelle vue publiée");
    let after = snap(cx, live.id).unwrap();
    assert!(!after.frame_is_stale, "la dernière image reçue est bien de la nouvelle vue");
    let latest = after.frame.unwrap().png;
    kept_image_is_frozen_and_refuses_selection(cx, &live, &latest, "changement de taille");
    let draws = draws_since(&live, from);
    assert!(draws.iter().all(Option::is_some), "changement de taille : dessins {draws:?}");

    cx.update(|cx| PreviewPane::hold_decodes(&pane, false, cx));
    settle(cx, &live, "image de la nouvelle vue peinte", |cx| painted(cx, &live).is_some_and(|(png, _)| Arc::ptr_eq(&png, &latest)));
    assert_eq!(label_of(cx, live.window, "preview-frame"), "Page image");
    assert!(draws_since(&live, from).iter().all(Option::is_some));
}

/// Navigation, image du nouveau document encore en préparation : même règle que pour la taille.
#[gpui_kit::test]
fn ani_navigation_image_gardee_figee_et_selection_refusee(cx: &mut TestAppContext) {
    let live = open_live(cx);
    start_pick(cx, &live);
    let pane = live.pane.clone();
    cx.update(|cx| PreviewPane::hold_decodes(&pane, true, cx));
    let from = live.probe.borrow().len();
    let generation = snap(cx, live.id).unwrap().generation;
    cx.update(|cx| PreviewTabs::global(cx).update(cx, |p, cx| p.navigate(live.id, "/next", cx))).unwrap();
    let reached = crate::test_wait::until(Duration::from_millis(1), || {
        cx.run_until_parked();
        snap(cx, live.id).is_some_and(|s| {
            s.generation != generation && s.url.ends_with("/next") && !s.frame_is_stale && s.frame.as_ref().is_some_and(|f| f.generation == s.generation)
        })
    });
    assert!(reached, "délai dépassé : image du nouveau document publiée");
    let latest = snap(cx, live.id).unwrap().frame.unwrap().png;
    kept_image_is_frozen_and_refuses_selection(cx, &live, &latest, "navigation");
    assert!(draws_since(&live, from).iter().all(Option::is_some), "navigation : dessin vide");

    cx.update(|cx| PreviewPane::hold_decodes(&pane, false, cx));
    settle(cx, &live, "image du nouveau document peinte", |cx| painted(cx, &live).is_some_and(|(png, _)| Arc::ptr_eq(&png, &latest)));
    assert_eq!(label_of(cx, live.window, "preview-frame"), "Page image");
}

#[gpui_kit::test]
fn ani_moteur_desactive_meme_sur_un_autre_onglet(cx: &mut TestAppContext) {
    let live = open_live(cx);
    let image = painted(cx, &live).unwrap().1;
    set_shown(cx, &live, false);
    render(cx, live.window);
    cx.update(|cx| set_preview_host(cx, None));
    render(cx, live.window);
    assert_eq!(live_textures(cx, live.window, &[image]), 0);
    set_shown(cx, &live, true);
    render(cx, live.window);
    assert!(painted(cx, &live).is_none());
    assert!(label_of(cx, live.window, "preview-closed-text").contains("turned off"));
}

#[gpui_kit::test]
fn ani_png_tronque_signale_sans_boucle_puis_reprise(cx: &mut TestAppContext) {
    let live = open_live(cx);
    let before = painted(cx, &live).unwrap().1;
    emit(cx, &live, &PNG_1X1[..24]);
    let count = live.pane.read_with(cx, |p, _| p.trace.started.len());
    for _ in 0..4 {
        render(cx, live.window);
    }
    assert_eq!(live.pane.read_with(cx, |p, _| p.trace.started.len()), count);
    assert_eq!(painted(cx, &live).unwrap().1.id, before.id);
    assert_eq!(label_of(cx, live.window, "preview-frame"), "Frozen image of the page");
    assert!(label_of(cx, live.window, "preview-status").starts_with("Unreadable image"));
    inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
        render(cx, live.window);
        assert!(label_of(cx, live.window, "preview-status").starts_with("Image illisible"));
        assert_eq!(label_of(cx, live.window, "preview-frame"), "Image figée de la page");
    });
    emit(cx, &live, &page(42));
    assert_ne!(painted(cx, &live).unwrap().1.id, before.id);
    assert_eq!(label_of(cx, live.window, "preview-frame"), "Page image");
}

#[gpui_kit::test]
fn ani_selection_attend_la_trame_affichee_apres_defilement(cx: &mut TestAppContext) {
    let live = open_live(cx);
    start_pick(cx, &live);
    cx.update(|cx| PreviewPane::hold_decodes(&live.pane, true, cx));
    let before = snap(cx, live.id).unwrap().frame.unwrap().png;
    let from = live.probe.borrow().len();
    cx.update_window(live.window, |_, w, cx| w.scroll("preview-surface", ScrollDelta::Pixels(point(px(0.), px(-80.))), cx)).unwrap();
    settle(cx, &live, "réponse à la molette", |cx| {
        live.engine.commands(live.tab).iter().any(|c| matches!(c, EngineCommand::Scroll { .. }))
            && snap(cx, live.id).unwrap().frame.is_some_and(|f| !Arc::ptr_eq(&before, &f.png))
    });
    let after = button_png(snap(cx, live.id).unwrap().viewport, 100);
    emit(cx, &live, &after);
    cx.update_window(live.window, |_, w, cx| w.click_at("preview-surface", point(px(21.0), px(31.0)), cx)).unwrap();
    cx.run_until_parked();
    assert_eq!(picks(&live), 0);
    assert_eq!(cx.update(|cx| PreviewTabs::global(cx).read(cx).entry(live.id).unwrap().notice()), Some(InputRefusal::StaleFrame));
    cx.update(|cx| PreviewPane::hold_decodes(&live.pane, false, cx));
    settle(cx, &live, "défilement peint", |cx| painted(cx, &live).is_some_and(|(png, _)| *png == after));
    assert!(draws_since(&live, from).iter().all(Option::is_some));
    select_save(cx, &live);
}

#[gpui_kit::test]
fn ani_arret_reprise_et_fermeture_de_la_fenetre(cx: &mut TestAppContext) {
    let live = open_live(cx);
    emit(cx, &live, &page(75));
    let image = painted(cx, &live).unwrap().1;
    live.engine.kill(live.tab);
    settle(cx, &live, "moteur interrompu", |cx| snap(cx, live.id).is_some_and(|s| matches!(s.status, PreviewStatus::Frozen(_))));
    assert_eq!(painted(cx, &live).unwrap().1.id, image.id, "la dernière image reste visible");
    assert_eq!(label_of(cx, live.window, "preview-frame"), "Frozen image of the page");
    cx.update_window(live.window, |_, w, cx| w.click("preview-resume", cx)).unwrap();
    settle(cx, &live, "reprise", |cx| {
        snap(cx, live.id).is_some_and(|s| s.status == PreviewStatus::Live && !s.frame_is_stale)
            && painted(cx, &live).is_some_and(|(_, next)| next.id != image.id)
    });
    assert_eq!(live_textures(cx, live.window, &[image]), 0);
    let last = Arc::downgrade(&painted(cx, &live).unwrap().1);
    let Live { pane, column, window, .. } = live;
    drop((pane, column));
    cx.update_window(window, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
    assert!(!cx.windows().contains(&window));
    assert!(last.upgrade().is_none(), "la fenêtre n'a gardé aucune référence à l'image");
}

fn anchor(cx: &mut TestAppContext, live: &Live) {
    let before = snap(cx, live.id).unwrap();
    let url = format!("{}#detail", before.url);
    live.engine.emit(live.tab, EngineEvent::NavigationRequest { request: "anchor".into(), url: url.clone(), main_frame: true, redirect: false });
    live.engine.emit(live.tab, EngineEvent::SameDocument { url: url.clone() });
    settle(cx, live, "ancre sans nouvelle image", |cx| {
        snap(cx, live.id).is_some_and(|s| s.url == url && s.generation > before.generation && !s.frame_is_stale
            && Arc::ptr_eq(&s.frame.unwrap().png, &before.frame.as_ref().unwrap().png))
    });
}

/// Le fond s'anime, le bouton garde son emplacement en pixels CSS.
fn button_png(view: Viewport, background: u8) -> Vec<u8> {
    use inser_core::backend::preview::proof::{PixelRect, RgbaImage, encode_png};
    let mut image = RgbaImage::filled(view.width, view.height, [background, 0, 0, 255]);
    image.fill(PixelRect { x: 10, y: 20, width: 40, height: 20 }, [12, 34, 56, 255]);
    encode_png(&image)
}

fn select_save(cx: &mut TestAppContext, live: &Live) {
    let view = snap(cx, live.id).unwrap().viewport;
    let (_, image) = painted(cx, live).unwrap();
    let at = (30 * view.width as usize + 20) * 4;
    assert_eq!(&image.as_bytes(0).unwrap()[at..at + 4], &[56, 34, 12, 255]);
    live.engine.set_element(Some(inser_core::backend::preview::RawElement {
        tag: "button".into(), role: None, name: Some("Save".into()), x: 10., y: 20., width: 40., height: 20.,
    }));
    cx.update_window(live.window, |_, w, cx| w.click_at("preview-surface", point(px(21.), px(31.)), cx)).unwrap();
    settle(cx, live, "cible de la sélection", |cx| {
        cx.update_window(live.window, |_, w, _| w.try_find("preview-proof-target").is_some()).unwrap()
    });
    assert_eq!(picks(live), 1);
    assert!(live.engine.commands(live.tab).iter().any(|c| matches!(c, EngineCommand::Pick { x, y, .. } if (x - 20.).abs() < 1.5 && (y - 30.).abs() < 1.5)));
    assert!(label_of(cx, live.window, "preview-proof-target").contains("button “Save”"));
}

#[gpui_kit::test]
fn ani_ancre_garde_les_pixels_et_actualise_la_selection(cx: &mut TestAppContext) {
    let live = open_live(cx);
    start_pick(cx, &live);
    let view = snap(cx, live.id).unwrap().viewport;
    emit(cx, &live, &button_png(view, 60));
    let image = painted(cx, &live).unwrap().1;
    let count = live.pane.read_with(cx, |p, _| p.trace.started.len());
    anchor(cx, &live);
    assert!(Arc::ptr_eq(&painted(cx, &live).unwrap().1, &image));
    assert_eq!(live.pane.read_with(cx, |p, _| p.trace.started.len()), count);
    assert_eq!(label_of(cx, live.window, "preview-frame"), "Page image");
    select_save(cx, &live);
}

#[gpui_kit::test]
fn ani_ancre_pendant_le_decodage_garde_la_generation_publiee(cx: &mut TestAppContext) {
    let live = open_live(cx);
    start_pick(cx, &live);
    cx.update(|cx| PreviewPane::hold_decodes(&live.pane, true, cx));
    let view = snap(cx, live.id).unwrap().viewport;
    emit(cx, &live, &button_png(view, 61));
    anchor(cx, &live);
    let current = snap(cx, live.id).unwrap();
    assert_eq!(label_of(cx, live.window, "preview-frame"), "Frozen image of the page");
    cx.update(|cx| PreviewPane::hold_decodes(&live.pane, false, cx));
    cx.run_until_parked();
    live.pane.read_with(cx, |p, _| {
        let (shown, _, _) = p.painted.as_ref().unwrap();
        assert!(Arc::ptr_eq(&shown.png, &current.frame.unwrap().png));
        assert_eq!(shown.generation, current.generation);
    });
    select_save(cx, &live);
}

#[gpui_kit::test]
fn ani_mouvement_refuse_puis_animation_stable_selectionnable(cx: &mut TestAppContext) {
    use inser_core::backend::preview::proof::{RawFieldSurvey, SurveyPage};
    let live = open_live(cx);
    start_pick(cx, &live);
    let view = snap(cx, live.id).unwrap().viewport;
    let position = SurveyPage { document: 1., width: view.width.into(), height: view.height.into(), scroll_y: 80., ..Default::default() };
    live.engine.set_fields(Some(RawFieldSurvey { page: Some(position), moving: true, scrolled: Some((0., 80.)), ..Default::default() }));
    let moving = button_png(view, 81);
    emit(cx, &live, &moving);
    assert!(*painted(cx, &live).unwrap().0 == moving);
    assert!(live.pane.read_with(cx, |p, _| p.painted.as_ref().unwrap().0.fields.moving));
    cx.update_window(live.window, |_, w, cx| w.click_at("preview-surface", point(px(21.), px(31.)), cx)).unwrap();
    cx.run_until_parked();
    assert_eq!(cx.update(|cx| PreviewTabs::global(cx).read(cx).entry(live.id).unwrap().notice()), Some(InputRefusal::StaleFrame));
    assert!(!live.engine.commands(live.tab).iter().any(|c| matches!(c, EngineCommand::Pick { .. } | EngineCommand::Click { .. } | EngineCommand::Capture { .. })));
    assert!(label_of(cx, live.window, "preview-notice").contains("click again"));
    inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
        render(cx, live.window);
        assert!(label_of(cx, live.window, "preview-notice").contains("clique à nouveau"));
    });
    live.engine.set_fields(Some(RawFieldSurvey { page: Some(position), ..Default::default() }));
    for k in 82..90 {
        let png = button_png(view, k);
        emit(cx, &live, &png);
        assert!(*painted(cx, &live).unwrap().0 == png);
    }
    select_save(cx, &live);
}

fn animation_png(view: Viewport, color: u8, hidden: bool) -> Vec<u8> {
    use inser_core::backend::preview::proof::{PixelRect, RgbaImage, encode_png};
    let mut image = RgbaImage::filled(view.width, view.height, [60, 0, 0, 255]);
    if !hidden {
        image.fill(PixelRect { x: 10, y: 20, width: 40, height: 20 }, [12, 34, 56, 255]);
    }
    image.fill(PixelRect { x: 10, y: 140, width: 180, height: 4 }, [0, color, 0, 255]);
    encode_png(&image)
}

#[gpui_kit::test]
fn dev_ins_165_bouton_stable_pendant_animation_et_decodage(cx: &mut TestAppContext) {
    use inser_core::backend::preview::proof::{RawField, RawFieldSurvey, SurveyPage};
    let live = open_live(cx);
    start_pick(cx, &live);
    let view = snap(cx, live.id).unwrap().viewport;
    live.engine.set_fields(Some(RawFieldSurvey {
        page: Some(SurveyPage { document: 1., width: view.width.into(), height: view.height.into(), ..Default::default() }),
        fields: vec![RawField { id: 5, x: 10., y: 80., width: 140., height: 24. }],
        ..Default::default()
    }));
    let shown = animation_png(view, 60, false);
    emit(cx, &live, &shown);
    cx.update(|cx| PreviewPane::hold_decodes(&live.pane, true, cx));
    emit(cx, &live, &animation_png(view, 61, false));
    emit(cx, &live, &animation_png(view, 62, false));
    assert_eq!(&*painted(cx, &live).unwrap().0, &shown);
    select_save(cx, &live);
    cx.update(|cx| PreviewPane::hold_decodes(&live.pane, false, cx));
    cx.run_until_parked();
    let commands = live.engine.commands(live.tab);
    assert_eq!(commands.iter().filter(|c| matches!(c, EngineCommand::Capture { .. })).count(), 1);
    assert!(!commands.iter().any(|c| matches!(c, EngineCommand::Click { .. })));
}

#[gpui_kit::test]
fn dev_ins_165_cible_cachee_defilement_champ_remplace_et_cadre_refuses(cx: &mut TestAppContext) {
    use inser_core::backend::preview::proof::{RawField, RawFieldSurvey, SurveyPage};
    let live = open_live(cx);
    start_pick(cx, &live);
    let view = snap(cx, live.id).unwrap().viewport;
    let survey = RawFieldSurvey {
        page: Some(SurveyPage { document: 1., width: view.width.into(), height: view.height.into(), ..Default::default() }),
        fields: vec![RawField { id: 5, x: 10., y: 80., width: 140., height: 24. }],
        ..Default::default()
    };
    let shown = animation_png(view, 60, false);
    for i in 0..8 {
        live.engine.set_fields(Some(survey.clone()));
        emit(cx, &live, &shown);
        cx.update(|cx| PreviewPane::hold_decodes(&live.pane, true, cx));
        let mut next = survey.clone();
        match i {
            0 => {}, // disparition du bouton seul
            1 => next.page.as_mut().unwrap().scroll_y = 0.5,
            2 => next.fields[0].id += 1,
            3 => next.fields[0].x += 0.5,
            4 => next.opaque_frames = 1,
            5 => next.page.as_mut().unwrap().document += 1.,
            6 => next.page = None,
            _ => {
                // Même après retour à la géométrie initiale, l'ancienne image reste périmée.
                let mut other = survey.clone();
                other.fields[0].id += 1;
                live.engine.set_fields(Some(other));
                emit(cx, &live, &animation_png(view, 99, false));
            }
        }
        live.engine.set_fields(Some(next));
        emit(cx, &live, &animation_png(view, 61 + i, i == 0));
        assert_eq!(&*painted(cx, &live).unwrap().0, &shown);
        cx.update_window(live.window, |_, w, cx| w.click_at("preview-surface", point(px(21.), px(31.)), cx)).unwrap();
        cx.run_until_parked();
        assert_eq!(cx.update(|cx| PreviewTabs::global(cx).read(cx).entry(live.id).unwrap().notice()), Some(InputRefusal::StaleFrame));
        assert!(!live.engine.commands(live.tab).iter().any(|c| matches!(c, EngineCommand::Click { .. } | EngineCommand::Pick { .. } | EngineCommand::Capture { .. })));
        cx.update(|cx| PreviewPane::hold_decodes(&live.pane, false, cx));
        cx.run_until_parked();
    }
}
