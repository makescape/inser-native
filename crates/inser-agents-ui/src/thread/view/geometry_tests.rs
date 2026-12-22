use super::ThreadView;
use super::tests::{entry, thread};
use gpui_kit::{
    AppContext as _, Bounds, Focusable as _, Pixels, ScrollDelta, TestAppContext, Window, WindowBounds, WindowOptions,
    point, px, size, test::TestWindowExt as _,
};
use inser_agents::compose::drafts::DraftsStore;
use inser_agents::compose::queue::{Hold, NewMessage, SessionQueue, empty_queue, enqueue};
use inser_agents::harness::{DeltaKind, Role};
use inser_agents::store::Delta;
use inser_core::i18n::{Language, is_fr, with_language};
use inser_ui::appearance::{FONT_SIZE_DEFAULT, FONT_SIZE_MAX, FONT_SIZE_MIN};
use inser_ui::metrics::{GAP, TITLE_BAR};

#[path = "horizontal_tests.rs"]
mod horizontal;

fn pending_queue(count: usize) -> SessionQueue {
    let mut queue = empty_queue();
    for i in 1..=count {
        queue = enqueue(
            &queue,
            NewMessage {
                bash: false,
                confirmed_to: None,
                id: format!("m-{i}"),
                task_id: "a".into(),
                text: format!("Consigne en attente {i}"),
                files: vec![],
                mode: None,
                model: None,
                effort: None,
                fast: None,
                engine: None,
                after_stop: false,
                origin: None,
                attended: false,
            },
            false,
        );
    }
    queue
}

fn check_layout(w: &Window, last_id: &'static str) -> Pixels {
    let page = w.viewport_size();
    let timeline = w.find("thread-timeline").bounds();
    let queue = w.find("queue-a").bounds();
    let composer = w.find("composer-a").bounds();
    let last = w.find(last_id).bounds();
    let mode = w.find("composer-mode").bounds();
    let field = w.find("composer-field").bounds();
    let stop = w.find("composer-stop").bounds();
    let fold = w.find("queue-fold").bounds();
    for zone in [timeline, queue, composer, mode, field, stop, fold] {
        assert!(
            zone.size.height > px(0.)
                && zone.top() >= px(0.)
                && zone.bottom() <= page.height
                && zone.size.width > px(0.)
                && zone.left() >= px(0.)
                && zone.right() <= page.width,
            "{zone:?} hors de {page:?}, fil {timeline:?}, file {queue:?}, saisie {composer:?}"
        );
    }
    assert!(timeline.bottom() <= queue.top(), "fil {timeline:?} sous la file {queue:?}");
    assert!(queue.bottom() <= composer.top(), "file {queue:?} sous la saisie {composer:?}");
    assert!(queue.top() <= fold.top() && fold.bottom() <= queue.bottom(), "repli {fold:?} hors de la file {queue:?}");
    if let Some(items) = w.try_find("queue-items") {
        let visible = items.bounds();
        let first = w.find("queued-m-1").bounds();
        assert!(fold.bottom() <= visible.top() && visible.bottom() <= queue.bottom(), "liste {visible:?} hors de la file {queue:?}");
        assert!(visible.top() <= first.top() && first.bottom() <= visible.bottom(), "ligne {first:?} hors de la liste {visible:?}");
    }
    assert!(composer.top() <= field.top() && field.bottom() <= stop.top(), "champ {field:?} sous le bouton {stop:?}");
    assert!(stop.bottom() <= mode.top() && mode.bottom() <= composer.bottom(), "mode {mode:?} hors de la saisie {composer:?}");
    assert!(
        last.size.height > px(0.) && timeline.top() <= last.top() && last.bottom() <= timeline.bottom(),
        "fin {last:?} hors du fil {timeline:?}"
    );
    timeline.size.height
}

#[gpui_kit::test]
fn la_carte_de_session_decale_messages_file_et_saisie_sans_reduire_le_defilement(cx: &mut TestAppContext) {
    let (window, store, view) = thread(cx);
    store.update(cx, |s, cx| {
        s.queues.insert("a".into(), pending_queue(47));
        let log = s.logs.get_mut("a").unwrap();
        log.entries = (1..=79)
            .map(|i| if i % 2 == 1 { entry(i, Role::User, "Consigne") } else { entry(i, Role::Assistant, "Réponse") })
            .collect();
        log.delta = Some(Delta { kind: DeltaKind::Text, text: "Dernière ligne visible".into() });
        cx.notify();
    });
    // Au seuil de la carte (1 012 px) le contenu est large de 40 rem. À 1 108 px
    // il retrouve 46 rem, puis son centre revient progressivement à celui du fil.
    for (width, inset, left, content) in [
        (334., 0., 12., 310.),
        (639., 0., 12., 615.),
        (640., 0., 48., 544.),
        (1012., 276., 48., 640.),
        (1108., 276., 48., 736.),
        (1200., 0., 232., 736.),
        (1200., 184., 140., 736.),
        (1384., 0., 324., 736.),
        (334., 0., 12., 310.),
    ] {
        cx.simulate_window_resize(window, size(px(width), px(800.)));
        view.update(cx, |v, cx| v.set_lane_inset(inset, cx));
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            check_layout(w, "assistant-msg-delta");
            let timeline = w.find("thread-timeline").bounds();
            assert_eq!(timeline.size.width, px(width));
            for id in ["assistant-msg-delta", "queue-a", "composer-a"] {
                let area = w.find(id).bounds();
                assert_eq!(area.left(), px(left), "{id} à {width} px");
                assert_eq!(area.size.width, px(content), "{id} à {width} px");
            }
            if inset > 0. {
                w.scroll("thread-timeline", ScrollDelta::Pixels(point(px(0.), px(900.))), cx);
                w.render_frame(cx);
                let button = w.find("scroll-to-end").bounds();
                assert!((button.center().x - px(left + content / 2.)).abs() <= px(0.5), "{button:?}");
                w.click("scroll-to-end", cx);
                w.render_frame(cx);
                check_layout(w, "assistant-msg-delta");
            }
        })
        .unwrap();
    }
}

#[gpui_kit::test]
fn la_carte_peut_suivre_le_bas_reel_de_la_recherche(cx: &mut TestAppContext) {
    let (window, _, view) = thread(cx);
    let changes = std::rc::Rc::new(std::cell::Cell::new(0));
    let _observe = cx.update(|cx| {
        let changes = changes.clone();
        cx.subscribe(&view, move |_, _: &super::FindVisibilityChanged, _| changes.set(changes.get() + 1))
    });
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(view.read(cx).find_bottom(cx), 0.);
        view.update(cx, |v, cx| v.open_find(w, cx));
        view.update(cx, |v, cx| v.open_find(w, cx));
    })
    .unwrap();
    for (font, width) in [(FONT_SIZE_DEFAULT, 1200.), (FONT_SIZE_MIN, 720.), (FONT_SIZE_MAX, 334.)] {
        cx.update(|cx| inser_ui::appearance::set(cx, |a| a.font_size = font));
        cx.simulate_window_resize(window, size(px(width), px(480.)));
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            let bar = w.find("find-bar").bounds();
            let timeline = w.find("thread-timeline").bounds();
            let expected = crate::theme::ThreadTheme::get(cx).rem(17.5).min(px(width - 24.));
            assert!((bar.size.width - expected).abs() <= px(0.5), "{font} px, {bar:?}");
            assert_eq!(bar.right(), timeline.right() - px(12.));
            let bottom = bar.bottom() - timeline.top();
            assert!((bottom - px(view.read(cx).find_bottom(cx))).abs() <= px(0.5), "{font} px, {bottom:?}");
        })
        .unwrap();
    }
    assert_eq!(changes.get(), 1);
    cx.update_window(window, |_, w, cx| w.press("escape", cx)).unwrap();
    cx.run_until_parked();
    assert_eq!(view.read_with(cx, |v, cx| v.find_bottom(cx)), 0.);
    assert_eq!(changes.get(), 2);
}

#[gpui_kit::test]
fn p03_la_file_de_47_messages_laisse_visible_la_fin_du_fil(cx: &mut TestAppContext) {
    exercise_queue(cx, FONT_SIZE_DEFAULT);
}

#[gpui_kit::test]
fn p03_file_et_brouillon_en_taille_minimale(cx: &mut TestAppContext) {
    exercise_queue(cx, FONT_SIZE_MIN);
}

#[gpui_kit::test]
fn p03_file_et_brouillon_en_taille_maximale(cx: &mut TestAppContext) {
    exercise_queue(cx, FONT_SIZE_MAX);
}

#[gpui_kit::test]
fn p03_file_et_brouillon_en_taille_maximale_en_francais(cx: &mut TestAppContext) {
    with_language(Language::French, || exercise_queue(cx, FONT_SIZE_MAX));
}

fn exercise_queue(cx: &mut TestAppContext, font_size: u8) {
    let (small, store, small_view) = thread(cx);
    cx.update(|cx| inser_ui::appearance::set(cx, |a| a.font_size = font_size));
    let open = |cx: &mut TestAppContext, width, height| {
        cx.update(|cx| {
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds {
                    origin: Default::default(),
                    size: size(px(width), px(height)),
                })),
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, |w, cx| cx.new(|cx| ThreadView::new("a", w, cx))).unwrap().0
        })
    };
    let large = open(cx, 1280., 800.);
    // Surface du fil dans une fenêtre de 720 × 480 après retrait des barres, marges et bordures du volet.
    let pane_height = 480. - TITLE_BAR - GAP - 38. - 2.;
    let pane = open(cx, 720. - 2. * GAP - 2., pane_height);
    let narrow = open(cx, 336. - 2., pane_height);
    let stacked = open(cx, 720. - 2. * GAP - 2., 300. - 38. - 2.);
    store.update(cx, |s, cx| {
        let log = s.logs.get_mut("a").unwrap();
        log.entries = (1..=79)
            .map(|i| if i % 2 == 1 { entry(i, Role::User, "Consigne") } else { entry(i, Role::Assistant, "Réponse") })
            .collect();
        log.delta = Some(Delta { kind: DeltaKind::Text, text: "Dernière ligne visible".into() });
        cx.notify();
    });
    cx.run_until_parked();
    for window in [small, narrow, pane, large] {
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("queue-a").is_none());
            assert!(w.find("assistant-msg-delta").bounds().bottom() <= w.find("composer-a").bounds().top());
        })
        .unwrap();
    }
    store.update(cx, |s, cx| {
        s.queues.insert("a".into(), pending_queue(47));
        cx.notify();
    });
    cx.run_until_parked();
    for window in [small, narrow, pane, large] {
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find("queue-title").label(), Some(if is_fr() { "File d'attente · 47" } else { "Queue · 47" }));
            assert_eq!(w.find("composer-field").label(), Some(if is_fr() { "Compositeur" } else { "Composer" }));
            assert_eq!(w.find("queue-fold").label(), Some(if is_fr() { "Replier la file d’attente" } else { "Collapse queue" }));
            let open = check_layout(w, "assistant-msg-delta");
            w.click("queue-fold", cx);
            w.render_frame(cx);
            assert_eq!(w.find("queue-fold").label(), Some(if is_fr() { "Déplier la file d’attente" } else { "Expand queue" }));
            assert!(w.try_find("queue-items").is_none());
            assert!(check_layout(w, "assistant-msg-delta") > open);
            w.click("queue-fold", cx);
            w.render_frame(cx);
            assert_eq!(check_layout(w, "assistant-msg-delta"), open);
            let bottom = w.find("thread-timeline").bounds().bottom();
            w.scroll("thread-timeline", ScrollDelta::Pixels(point(px(0.), px(1200.))), cx);
            w.render_frame(cx);
            assert!(w.try_find("assistant-msg-delta").is_none_or(|m| m.bounds().top() >= bottom));
            w.scroll("thread-timeline", ScrollDelta::Pixels(point(px(0.), px(-2400.))), cx);
            w.render_frame(cx);
            assert_eq!(check_layout(w, "assistant-msg-delta"), open);
        })
        .unwrap();
    }
    store.update(cx, |s, cx| {
        let log = s.logs.get_mut("a").unwrap();
        log.delta = None;
        log.entries.push(entry(80, Role::Assistant, "Dernière ligne visible"));
        cx.notify();
    });
    cx.run_until_parked();
    for window in [small, narrow, pane, large] {
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            check_layout(w, "assistant-msg-80:0");
        })
        .unwrap();
    }
    let text = "Un\nDeux\nTrois\nQuatre\nCinq\nSix";
    cx.update_window(small, |_, w, cx| {
        w.focus(&small_view.read(cx).composer().focus_handle(cx), cx);
        w.input(text, cx);
    })
    .unwrap();
    cx.run_until_parked();
    for window in [small, narrow, pane] {
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(DraftsStore::global(cx).read(cx).draft("a").text, text);
            check_layout(w, "assistant-msg-80:0");
        })
        .unwrap();
    }
    // Au-delà du plafond de croissance, seul le texte doit défiler.
    let suffix = "\nLigne de brouillon".repeat(36);
    cx.update_window(small, |_, w, cx| w.input(&suffix, cx)).unwrap();
    cx.run_until_parked();
    let draft = format!("{text}{suffix}");
    for window in [small, narrow, pane, large] {
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(DraftsStore::global(cx).read(cx).draft("a").text, draft);
            check_layout(w, "assistant-msg-80:0");
            w.click("queue-fold", cx);
            w.render_frame(cx);
            check_layout(w, "assistant-msg-80:0");
            w.click("queue-fold", cx);
            w.render_frame(cx);
            check_layout(w, "assistant-msg-80:0");
        })
        .unwrap();
    }
    // Deux volets superposés à la hauteur minimale. Si tout ne tient pas à la
    // fois, le défilement du bas doit donner accès aux actions sans bouger le fil.
    cx.update_window(stacked, |_, w, cx| {
        w.render_frame(cx);
        let timeline = w.find("thread-timeline").bounds();
        let queue = w.find("queue-a").bounds();
        assert!(timeline.bottom() <= queue.top());
        assert!(w.find("queued-m-1").bounds().bottom() <= queue.bottom());
        assert!(queue.bottom() <= w.find("composer-a").bounds().top());
        w.scroll("queue-fold", ScrollDelta::Pixels(point(px(0.), px(-600.))), cx);
        w.render_frame(cx);
        assert_eq!(timeline, w.find("thread-timeline").bounds());
        assert!(timeline.bottom() <= w.find("composer-stop").bounds().top());
        assert!(w.find("composer-mode").bounds().bottom() <= w.viewport_size().height);
    })
    .unwrap();
    // L'action « Reprendre » et le statut d'arrêt partagent l'en-tête
    // avec le compteur et la commande de repli, même en français.
    store.update(cx, |s, cx| {
        s.queues.get_mut("a").unwrap().hold = Some(Hold::Stopped);
        cx.notify();
    });
    cx.run_until_parked();
    cx.update_window(narrow, |_, w, cx| {
        w.render_frame(cx);
        check_layout(w, "assistant-msg-80:0");
        let queue = w.find("queue-a").bounds();
        let fold = w.find("queue-fold").bounds();
        let resume = w.find("queue-resume").bounds();
        let title = w.find("queue-title").bounds();
        let status = w.find("queue-status").bounds();
        assert_eq!(w.find("queue-resume").label(), Some(if is_fr() { "Reprendre" } else { "Resume" }));
        assert!(status.size.width > px(0.) && title.right() <= status.left(), "titre {title:?}, statut {status:?}");
        assert!(status.right() <= resume.left() && resume.right() <= fold.left(), "statut {status:?}, reprise {resume:?}, repli {fold:?}");
        assert!(fold.right() <= queue.right(), "repli {fold:?} hors de la file {queue:?}");
    })
    .unwrap();
    assert_eq!(store.read_with(cx, |s, _| s.queues["a"].items.len()), 47);
}
