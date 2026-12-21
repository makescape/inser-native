//! Mesure des lignes du Markdown dans le vrai fil. GPUI peint la surbrillance
//! d'une recherche à partir des boîtes des glyphes, avant application du masque.
//! Elle permet de détecter un débordement caché par un parent qui coupe le texte.

use super::{ThreadView, entry, pending_queue, thread};
use crate::theme::{CONTENT_MAX_REM, ThreadTheme, alpha};
use gpui_kit::{
    App, AppContext as _, Bounds, Context, ElementId, Entity, IntoElement, ParentElement, Pixels, Render, Styled, TestAppContext,
    TextRun, Window, WindowBounds, WindowOptions, div, px, size, test::TestWindowExt as _,
};
use inser_agents::harness::{DeltaKind, Role};
use inser_agents::store::Delta;
use inser_ui::appearance::{FONT_SIZE_DEFAULT, FONT_SIZE_MAX, FONT_SIZE_MIN};
use inser_ui::typography::{self, TextRole};

struct Layout {
    sidebar: Pixels,
    context: Pixels,
    thread: Entity<ThreadView>,
}

impl Render for Layout {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .child(div().w(self.sidebar).flex_none())
            .child(self.thread.clone())
            .child(div().w(self.context).flex_none())
    }
}

#[derive(Clone, Copy)]
enum Probe<'a> {
    Tail(&'a str),
    Long(&'a str, TextRole),
    Image(&'a str),
    Fence(&'a str),
}

fn check_lines(w: &Window, cx: &App, id: &'static str, sides: (f32, f32), font: u8, probe: Probe) {
    let th = ThreadTheme::get(cx);
    let timeline = w.find("thread-timeline").bounds();
    let composer = w.find("composer-a").bounds();
    let message = w.find(id).bounds();
    let user = id.starts_with("user");
    let context = format!("{font}px {id} fil {timeline:?}, message {message:?}");
    assert_eq!(timeline.left(), px(sides.0), "{context}");
    assert_eq!(timeline.right(), w.viewport_size().width - px(sides.1), "{context}");
    let margin = if timeline.size.width >= px(640.) { th.rem(3.) } else { px(12.) };
    let available = (timeline.size.width - margin * 2.).min(th.rem(CONTENT_MAX_REM));
    assert!((composer.size.width - available).abs() <= px(1.), "{context}, saisie {composer:?}");
    assert!(
        message.left() >= composer.left() - px(0.5) && (message.right() - composer.right()).abs() <= px(0.5),
        "{context}, saisie {composer:?}"
    );
    let max = if user { available * 0.8 } else { available };
    assert!(message.size.width <= max + px(1.), "{context}");
    assert!(message.left() >= timeline.left() + px(12.) && message.right() <= timeline.right() - px(12.), "{context}");
    let inset = if user { px(12.) } else { px(4.) };
    let inside = |child: Bounds<Pixels>| {
        assert!(
            child.left() >= message.left() + inset - px(0.5) && child.right() <= message.right() - inset + px(0.5),
            "{context}, élément {child:?} hors du contenu"
        );
    };
    let (query, style) = match probe {
        Probe::Image(alt) => {
            let frame = w.find(ElementId::Name(format!("th-image-0-{alt}").into())).bounds();
            inside(frame);
            assert!(frame.size.width > px(0.) && frame.size.width <= px(144.), "{context}, image {frame:?}");
            return;
        }
        Probe::Fence(_) => {
            let frame = w.find("pre").bounds();
            inside(frame);
            assert!(frame.size.height > th.rem(5.), "{context}, ligne de code non repliée {frame:?}");
            return;
        }
        Probe::Long(q, style) => (q, style),
        Probe::Tail(q) => (q, typography::CHAT_MESSAGE),
    };
    let scale = w.scale_factor();
    let left = (message.left() + inset).scale(scale);
    let right = (message.right() - inset).scale(scale);
    let color: gpui_kit::Background = alpha(th.warning, 0.45).into();
    let mut count = 0;
    let mut width = 0.0;
    for mark in w.painted_quads().into_iter().filter(|q| q.background == color) {
        let line = mark.bounds;
        let mask = mark.content_mask.bounds;
        // La peinture arrondit les limites au pixel physique.
        assert!(
            line.left().as_f32() >= left.as_f32() - 1. && line.right().as_f32() <= right.as_f32() + 1.,
            "{context}, ligne {line:?} hors de {left:?}–{right:?}"
        );
        assert!(line.left() >= mask.left() && line.right() <= mask.right(), "{context}, ligne {line:?} coupée par {mask:?}");
        count += 1;
        width += line.size.width.as_f32() / scale;
    }
    if matches!(probe, Probe::Long(..)) {
        assert!(count > 1, "{context}, {count} lignes surlignées");
    }
    // Les lignes réunies doivent contenir le texte en entier, y compris le
    // dernier mot du delta et les extrémités d'un mot sans espaces.
    let run = TextRun {
        len: query.len(),
        font: style.font(),
        color: th.foreground.into(),
        background_color: None,
        strikethrough: None,
        underline: None,
    };
    let full = w.text_system().shape_line(query.to_owned().into(), style.text_size(cx), &[run], None).width;
    assert!(
        (width - f32::from(full)).abs() <= count as f32 / scale + 1.,
        "{context}, {count} lignes, {width}px au lieu de {full:?}"
    );
}

fn exercise(cx: &mut TestAppContext, source: &str, probe: Probe) {
    let query = match probe {
        Probe::Tail(q) | Probe::Long(q, _) | Probe::Image(q) | Probe::Fence(q) => q,
    };
    let long = matches!(probe, Probe::Long(..) | Probe::Fence(_));
    let (_, store, _) = thread(cx);
    let (window, layout) = cx.update(|cx| {
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(1280.), px(800.)) })),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, |w, cx| {
            let thread = cx.new(|cx| ThreadView::new("a", w, cx));
            cx.new(|_| Layout { thread, sidebar: px(0.), context: px(0.) })
        })
        .unwrap()
    });
    let timeline = layout.read_with(cx, |l, cx| l.thread.read(cx).timeline().clone());
    for (id, key, role) in [
        ("user-msg-11:0", "user:11:0", Some(Role::User)),
        ("assistant-msg-12:0", "text:12:0", Some(Role::Assistant)),
        ("assistant-msg-delta", "text:delta", None),
    ] {
        store.update(cx, |s, cx| {
            // Le journal est remplacé, y compris à nombre d'entrées constant.
            s.epoch += 1;
            s.queues.insert("a".into(), pending_queue(12));
            let log = s.logs.get_mut("a").unwrap();
            log.entries = match role {
                Some(role) => vec![entry(if role == Role::User { 11 } else { 12 }, role, source)],
                None => vec![entry(13, Role::User, "Consigne")],
            };
            let initial = if matches!(probe, Probe::Tail(_)) { source.strip_suffix(query).unwrap() } else { source };
            log.delta = role.is_none().then(|| Delta { kind: DeltaKind::Text, text: initial.into() });
            cx.notify();
        });
        cx.run_until_parked();
        if role.is_none() && matches!(probe, Probe::Tail(_)) {
            store.update(cx, |s, cx| {
                s.logs.get_mut("a").unwrap().delta.as_mut().unwrap().text.push_str(query);
                cx.notify();
            });
            cx.run_until_parked();
        }
        timeline.update(cx, |t, cx| {
            t.reveal_hit(query, key, 0, &[], cx);
            cx.notify();
        });
        cx.run_until_parked();
        // Les très longs messages ont une fenêtre de test assez haute pour mesurer
        // toutes les lignes. Le scénario de flux garde les dimensions d'un vrai écran.
        for font in [FONT_SIZE_DEFAULT, FONT_SIZE_MIN, FONT_SIZE_MAX] {
            cx.update(|cx| inser_ui::appearance::set(cx, |a| a.font_size = font));
            // Redimensionnement de la même fenêtre. Les panneaux occupent
            // leur largeur réelle sans charger le shell, qui dépend de cette crate.
            for (width, height, sidebar, context) in [
                (1280., 800., 0., 0.),
                (1280., 800., 268., 0.),
                (1280., 800., 268., 320.),
                (960., 600., 268., 320.),
                (960., 600., 268., 0.),
                (720., 480., 268., 0.),
                (720., 480., 0., 386.),
                (1280., 800., 268., 0.),
            ] {
                layout.update(cx, |l, cx| {
                    l.sidebar = px(sidebar);
                    l.context = px(context);
                    cx.notify();
                });
                cx.simulate_window_resize(
                    window,
                    size(
                        px(width),
                        px(if long {
                            10000.
                        } else if role.is_some() {
                            800.
                        } else {
                            height
                        }),
                    ),
                );
                cx.run_until_parked();
                cx.update_window(window, |_, w, cx| {
                    w.render_frame(cx);
                    check_lines(w, cx, id, (sidebar, context), font, probe);
                })
                .unwrap();
            }
        }
    }
}

#[gpui_kit::test]
fn derniere_phrase_pendant_un_tour_et_douze_en_file(cx: &mut TestAppContext) {
    let text = "Le point d'entrée est `src/lib.ts`. Je fais la modification puis je relance les tests.";
    exercise(cx, text, Probe::Tail("je relance les tests."));
}

#[gpui_kit::test]
fn ligne_sans_espaces(cx: &mut TestAppContext) {
    let long = "m".repeat(4096);
    exercise(cx, &long, Probe::Long(&long, typography::CHAT_MESSAGE));
}

#[gpui_kit::test]
fn code_en_ligne_sans_espaces(cx: &mut TestAppContext) {
    let long = "a".repeat(4096);
    exercise(cx, &format!("Voir `{long}` ici."), Probe::Long(&long, typography::CODE_INLINE));
}

#[gpui_kit::test]
fn image_avec_une_description_de_300_caracteres(cx: &mut TestAppContext) {
    let description = "w".repeat(300);
    exercise(cx, &format!("![{description}](demo.png)"), Probe::Image(&description));
}

#[gpui_kit::test]
fn image_avec_une_description_courte(cx: &mut TestAppContext) {
    exercise(cx, "![logo](demo.png)", Probe::Image("logo"));
}

#[gpui_kit::test]
fn bloc_de_code_sans_espaces(cx: &mut TestAppContext) {
    let long = "x".repeat(1024);
    exercise(cx, &format!("```text\n{long}\n```"), Probe::Fence(&long));
}

#[gpui_kit::test]
fn tableau_avec_une_cellule_sans_espaces(cx: &mut TestAppContext) {
    let long = "b".repeat(300);
    exercise(cx, &format!("| Column | Value |\n| --- | --- |\n| 1 | {long} |"), Probe::Long(&long, typography::CHAT_TABLE));
}
