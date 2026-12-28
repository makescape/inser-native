//! Les mouvements passent par les événements GPUI de la seule fenêtre source.
//! Aucune session ni fenêtre du bureau de l'utilisateur n'est sollicitée.
use super::*;
use crate::view::panel_tests::{FIRST, Fixture, SECOND};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{ElementId, TestAppContext};
use inser_agents::store::Layout;

#[gpui_kit::test]
fn dev_ins_224_zoom_local_a_l_onglet_meme_apres_redimensionnement(cx: &mut TestAppContext) {
    use crate::view::panel_tests::touche;

    let app = Fixture::new(cx, 1296., 838.);
    cx.update_window(app.window, |_, w, cx| move_to_new_window(FIRST, w, cx)).unwrap();
    cx.run_until_parked();
    let (other, view) = detached(cx, FIRST);
    let large = gpui_kit::size(px(1120.), px(770.));
    cx.simulate_window_resize(other, large);
    app.store.update(cx, |s, cx| s.set_session_context(FIRST, true, cx));
    cx.run_until_parked();
    let width = cx.update_window(other, |_, w, cx| {
        w.render_frame(cx);
        let width = w.find("agents-context").bounds().size.width;
        w.click("agents-ctx-maximize", cx);
        width
    }).unwrap();
    cx.run_until_parked();
    cx.update_window(other, |_, w, _| assert!(w.try_find("composer-field").is_none())).unwrap();
    cx.simulate_window_resize(other, gpui_kit::size(px(500.), px(510.)));
    cx.run_until_parked();
    cx.update_window(other, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("agents-ctx-maximize").is_none());
        assert!(w.focused(cx).is_some_and(|f| f.is_rendered(w)));
    }).unwrap();
    cx.simulate_window_resize(other, large);
    cx.update(|cx| join(SECOND, other, None, cx));
    cx.run_until_parked();
    session_open(cx, other, SECOND);
    cx.update_window(other, |_, w, cx| w.dispatch_action(Box::new(inser_ui::actions::NextTab), cx)).unwrap();
    cx.run_until_parked();
    cx.update_window(other, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(view.read(cx).active_id(), FIRST);
        assert!(w.try_find("composer-field").is_none());
        assert!(w.find("agents-context").bounds().size.width > width);
    }).unwrap();
    touche(other, cx, "ctrl-f");
    cx.update_window(other, |_, w, _| {
        assert!(w.try_find("find-bar").is_some());
        assert_eq!(w.find("agents-context").bounds().size.width, width);
    }).unwrap();
}

#[gpui_kit::test]
fn dev_ins_224_la_detachee_ne_pilote_que_son_panneau(cx: &mut TestAppContext) {
    use crate::view::panel_tests::touche;
    use inser_agents::review::tabs::{ReviewTab, ReviewTabs, active_tab};

    let app = Fixture::new(cx, 1296., 838.);
    cx.update_window(app.window, |_, w, cx| move_to_new_window(FIRST, w, cx)).unwrap();
    cx.run_until_parked();
    let (other, _) = detached(cx, FIRST);
    cx.simulate_window_resize(other, gpui_kit::size(px(1120.), px(770.)));
    cx.update(|cx| ReviewTabs::global(cx).update(cx, |t, cx| t.show(FIRST, ReviewTab::Files, cx)));
    cx.run_until_parked();
    cx.update_window(other, |_, w, cx| w.click("composer-field", cx)).unwrap();
    if !cfg!(target_os = "macos") {
        touche(other, cx, "tab");
    }
    touche(other, cx, "ctrl-alt-e");
    cx.update_window(other, |_, w, cx| {
        assert!(w.try_find("composer-field").is_none());
        assert!(w.try_find("agents-window-context-handle").is_none());
        assert_eq!(active_tab(&ReviewTabs::global(cx).read(cx).tabs(FIRST)), &ReviewTab::Files);
    }).unwrap();
    touche(other, cx, "ctrl-d");
    cx.update(|cx| assert_eq!(active_tab(&ReviewTabs::global(cx).read(cx).tabs(FIRST)), &ReviewTab::Changes));
    touche(other, cx, "ctrl-alt-e");
    cx.update_window(other, |_, w, _| {
        assert!(w.try_find("agents-window-context-handle").is_some());
        assert!(w.try_find("composer-field").is_some());
    }).unwrap();
    touche(other, cx, "ctrl-d");
    cx.update_window(other, |_, w, _| assert!(w.try_find("agents-window-context-handle").is_none())).unwrap();
    cx.read(|cx| assert!(!app.store.read(cx).context_open));
}

fn drag_from(cx: &mut TestAppContext, handle: AnyWindowHandle, element: &str, screen: Point<Pixels>) {
    cx.update_window(handle, |_, w, cx| {
        w.render_frame(cx);
        let from = w.find(ElementId::Name(element.to_owned().into())).bounds().center();
        let to = screen - drag::screen_bounds(w, cx).origin;
        w.drag(from, to, cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.read(|cx| assert!(!cx.has_active_drag()));
}

fn detached(cx: &mut TestAppContext, task: &str) -> (AnyWindowHandle, Entity<SessionWindow>) {
    cx.read(|cx| registry(cx).unwrap().read(cx).owner(task, cx).expect("detached tab"))
}

fn session_open(cx: &mut TestAppContext, window: AnyWindowHandle, id: &str) {
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        let composer = w.find(ElementId::Name(format!("composer-{id}").into())).bounds();
        let thread = w.find("thread-timeline").bounds();
        assert!(thread.bottom() <= composer.top() && composer.bottom() <= w.viewport_size().height);
        assert!(composer.left() >= thread.left() && composer.right() <= thread.right());
    })
    .unwrap();
}

#[gpui_kit::test]
fn pane_handle_is_quiet_on_hover_and_click_and_swaps_by_keyboard(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    let tooltip = std::rc::Rc::new(Cell::new(false));
    let created = tooltip.clone();
    let _observe = cx.update(|cx| {
        cx.observe_new::<gpui_kit::component::tooltip::Tooltip>(move |_, _, _| created.set(true))
    });
    let tooltip_requested = |cx: &mut TestAppContext| {
        cx.run_until_parked();
        cx.executor().advance_clock(std::time::Duration::from_secs(1));
        app.settle(cx);
        tooltip.replace(false)
    };
    cx.update_window(app.window, |_, w, cx| w.hover("pane-0-add", cx)).unwrap();
    assert!(tooltip_requested(cx));
    cx.update_window(app.window, |_, w, cx| w.hover("pane-0-move", cx)).unwrap();
    assert!(!tooltip_requested(cx));
    app.store.update(cx, |s, cx| s.open_session(SECOND, true, cx));
    app.settle(cx);
    cx.update_window(app.window, |_, w, cx| w.click("pane-0-move", cx)).unwrap();
    assert!(!tooltip_requested(cx));
    cx.read(|cx| {
        assert!(!cx.has_active_drag());
        assert_eq!(app.store.read(cx).shown_panes(), [FIRST, SECOND]);
    });
    for (key, order) in [("space", [SECOND, FIRST]), ("enter", [FIRST, SECOND])] {
        cx.update_window(app.window, |_, w, cx| w.press(key, cx)).unwrap();
        app.settle(cx);
        cx.read(|cx| {
            let s = app.store.read(cx);
            assert_eq!(s.shown_panes(), order);
            assert_eq!(s.shown_panes()[s.active_pane()], FIRST);
        });
    }
}

#[gpui_kit::test]
fn holding_a_pane_handle_never_paints_the_session_name_under_the_pointer(cx: &mut TestAppContext) {
    use gpui_kit::{MouseButton, VisualTestContext};
    use inser_ui::TokensExt as _;

    let app = Fixture::new(cx, 1296., 838.);
    app.store.update(cx, |s, cx| s.add_pane(cx));
    app.settle(cx);
    let mut scene = VisualTestContext::from_window(app.window, cx);
    // Trois points suffisent à déclencher le glisser GPUI avant le relâchement.
    // Le titre reste un témoin positif pour l’étiquette des autres sources de glisser.
    for (id, label) in [("pane-0-title", true), ("pane-0-move", false), ("pane-1-move", false)] {
        let start = scene.update(|w, _| w.find(id).bounds().center());
        let at = start + point(px(3.), px(0.));
        scene.simulate_mouse_down(start, MouseButton::Left, Default::default());
        scene.simulate_mouse_move(at, MouseButton::Left, Default::default());
        scene.run_until_parked();
        scene.update(|w, cx| {
            assert!(cx.has_active_drag());
            w.render_frame(cx);
            let surface: gpui_kit::Background = cx.tokens().raised.into();
            let below = (at + point(px(24.), px(26.))).scale(w.scale_factor());
            let painted = w.painted_quads().iter().any(|q| q.background == surface && q.bounds.contains(&below));
            assert_eq!(painted, label, "{id}");
        });
        scene.simulate_mouse_up(at, MouseButton::Left, Default::default());
        scene.run_until_parked();
    }
}

#[gpui_kit::test]
fn pane_handle_swaps_columns_and_rows_without_moving_their_drafts(cx: &mut TestAppContext) {
    use gpui_kit::{MouseButton, VisualTestContext};
    let app = Fixture::new(cx, 1296., 838.);
    app.type_draft(cx, FIRST);
    app.store.update(cx, |s, cx| s.open_session(SECOND, true, cx));
    app.settle(cx);
    let set = cx.read(|cx| registry(cx).unwrap());
    let bounds = cx.read(|cx| set.read(cx).main_bounds.get());
    let right = point(bounds.right() - px(145.), bounds.center().y);
    let mut scene = VisualTestContext::from_window(app.window, cx);
    let from = scene.update(|w, _| w.find("pane-0-move").bounds().center());
    scene.simulate_mouse_down(from, MouseButton::Left, Default::default());
    scene.simulate_mouse_move(right, MouseButton::Left, Default::default());
    scene.run_until_parked();
    scene.update(|w, cx| {
        w.render_frame(cx);
        let cue = w.find("agents-session-drop-preview").bounds();
        assert!(cue.left() > bounds.center().x && cue.contains(&right));
        w.press("escape", cx);
    });
    scene.simulate_mouse_up(right, MouseButton::Left, Default::default());
    app.settle(cx);
    cx.read(|cx| {
        assert!(set.read(cx).preview.is_none());
        assert_eq!(app.store.read(cx).shown_panes(), [FIRST, SECOND]);
    });
    // Même sur l’en-tête du voisin, la poignée échange les volets sans les empiler.
    drag_from(cx, app.window, "pane-0-move", point(right.x, bounds.top() + px(18.)));
    app.settle(cx);
    cx.read(|cx| {
        let s = app.store.read(cx);
        assert_eq!(s.layout, Layout::Cols);
        assert_eq!(s.shown_panes(), [SECOND, FIRST]);
        assert_eq!(s.active_pane(), 1);
    });
    app.store.update(cx, |s, cx| s.set_layout(Layout::Rows, cx));
    app.settle(cx);
    drag_from(cx, app.window, "pane-1-move", point(bounds.center().x, bounds.top() + px(160.)));
    app.settle(cx);
    cx.read(|cx| {
        let s = app.store.read(cx);
        assert_eq!(s.layout, Layout::Rows);
        assert_eq!(s.shown_panes(), [FIRST, SECOND]);
        assert_eq!(s.active_pane(), 0);
    });
    assert_eq!(cx.windows().len(), 1);
    app.check_draft(cx, FIRST);
}


#[gpui_kit::test]
fn grip_at_all_four_edges_changes_axis_and_preserves_composers(cx: &mut TestAppContext) {
    use inser_agents::compose::drafts::{DraftsStore, NEW_DRAFT};
    let app = Fixture::new(cx, 1296., 838.);
    app.type_draft(cx, FIRST);
    app.store.update(cx, |s, cx| s.add_pane(cx));
    app.settle(cx);
    cx.update_window(app.window, |_, w, cx| w.input("Next draft", cx)).unwrap();
    let bounds = cx.read(|cx| registry(cx).unwrap().read(cx).main_bounds.get());
    for (i, x, y, axis, order) in [
        (1, bounds.center().x - px(100.), bounds.top() + px(25.), Layout::Rows, [1, 0]),
        (1, bounds.right() - px(40.), bounds.center().y, Layout::Cols, [0, 1]),
        (0, bounds.center().x, bounds.bottom() - px(18.), Layout::Rows, [1, 0]),
        (0, bounds.left() + px(40.), bounds.center().y - px(100.), Layout::Cols, [0, 1]),
        // Le même ordre peut aussi changer d’axe sans permuter le contenu.
        (1, bounds.center().x, bounds.bottom() - px(18.), Layout::Rows, [0, 1]),
        (0, bounds.left() + px(36.), bounds.center().y, Layout::Cols, [0, 1]),
    ] {
        drag_from(cx, app.window, &format!("pane-{i}-move"), point(x, y));
        app.settle(cx);
        cx.update_window(app.window, |_, w, cx| {
            let s = app.store.read(cx);
            assert_eq!(s.pane_order(), order);
            assert_eq!(s.layout, axis);
            let first = w.find(ElementId::Name(format!("pane-{}", order[0]).into())).bounds();
            let last = w.find(ElementId::Name(format!("pane-{}", order[1]).into())).bounds();
            if axis == Layout::Cols {
                assert!(first.right() < last.left());
                assert_eq!(first.top(), last.top());
            } else {
                assert!(first.bottom() < last.top());
                assert_eq!(first.left(), last.left());
            }
            assert_eq!(DraftsStore::global(cx).read(cx).draft(NEW_DRAFT).text, "Next draft");
        }).unwrap();
        app.check_draft(cx, FIRST);
    }
    assert_eq!(cx.windows().len(), 1);
}

#[gpui_kit::test]
fn four_panes_swap_only_the_target_then_reflow_into_parallel_columns(cx: &mut TestAppContext) {
    use inser_agents::compose::drafts::DraftsStore;
    use inser_agents::store::DraftSlot::*;
    let app = Fixture::new(cx, 1296., 838.);
    app.type_draft(cx, FIRST);
    let inputs = [(Primary, "A"), (Second, "B"), (Third, "C")];
    for (index, (slot, text)) in inputs.into_iter().enumerate() {
        cx.update_window(app.window, |_, w, cx| {
            w.click(ElementId::Name(format!("pane-{index}-add").into()), cx);
        }).unwrap();
        app.settle(cx);
        cx.update_window(app.window, |_, w, cx| {
            assert_eq!(app.store.read(cx).draft_slot(app.store.read(cx).active_pane()), Some(slot));
            w.input(text, cx);
        }).unwrap();
        app.settle(cx);
    }
    let grips = |cx: &mut TestAppContext| cx.update_window(app.window, |_, w, _| {
        assert!(w.try_find("pane-0-add").is_none());
        [0, 1, 2, 3].map(|i| w.find(ElementId::Name(format!("pane-{i}-move").into())).bounds().center())
    }).unwrap();
    let [a, b, c, d] = grips(cx);
    assert!(a.x == c.x && b.x == d.x && a.y == b.y && c.y == d.y && c.y > a.y && b.x > a.x);
    drag_from(cx, app.window, "pane-3-move", point(a.x + px(155.), a.y + px(150.)));
    app.settle(cx);
    cx.read(|cx| {
        let s = app.store.read(cx);
        assert_eq!(s.layout, Layout::Grid);
        assert_eq!(s.pane_order(), [1, 2, 3, 0]);
        assert_eq!([1, 2, 3].map(|i| s.draft_slot(i)), [Some(Third), Some(Primary), Some(Second)]);
    });
    let bounds = cx.read(|cx| registry(cx).unwrap().read(cx).main_bounds.get());
    drag_from(cx, app.window, "pane-1-move", point(bounds.right() - px(20.), bounds.center().y));
    app.settle(cx);
    let positions = grips(cx);
    assert!(positions.windows(2).all(|p| p[0].x < p[1].x && p[0].y == p[1].y));
    cx.update(|cx| {
        let drafts = DraftsStore::global(cx);
        let s = app.store.read(cx);
        assert_eq!(s.layout, Layout::Cols);
        assert_eq!(s.pane_order(), [0, 1, 2, 3]);
        for (i, (slot, text)) in inputs.iter().enumerate() {
            assert_eq!(s.draft_slot(i + 1), Some(*slot));
            assert_eq!(drafts.read(cx).draft(slot.key()).text, *text);
        }
    });
    app.check_draft(cx, FIRST);
}

#[gpui_kit::test]
fn dragging_the_new_session_to_the_left_keeps_its_position_when_filled(cx: &mut TestAppContext) {
    use inser_agents::compose::drafts::{DraftsStore, NEW_DRAFT};
    let app = Fixture::new(cx, 1296., 838.);
    app.type_draft(cx, FIRST);
    app.store.update(cx, |s, cx| s.add_pane(cx));
    app.settle(cx);
    cx.update_window(app.window, |_, w, cx| w.input("Keep this draft", cx)).unwrap();
    app.settle(cx);
    let bounds = cx.read(|cx| registry(cx).unwrap().read(cx).main_bounds.get());
    drag_from(cx, app.window, "pane-1-move", point(px(1500.), px(430.)));
    assert_eq!(cx.windows().len(), 1);
    drag_from(cx, app.window, "pane-1-move", point(bounds.left() + px(155.), bounds.center().y));
    app.settle(cx);
    cx.update_window(app.window, |_, w, cx| {
        assert!(w.find("quick-start").bounds().right() <= w.find("thread-timeline").bounds().left());
        assert!(crate::active_thread(cx).is_none());
    }).unwrap();
    app.check_draft(cx, NEW_DRAFT);
    app.check_draft(cx, FIRST);
    app.store.update(cx, |s, cx| s.open_session(SECOND, false, cx));
    app.settle(cx);
    cx.update(|cx| {
        let s = app.store.read(cx);
        assert_eq!(s.shown_panes(), [SECOND, FIRST]);
        assert_eq!(s.active_pane(), 0);
        assert_eq!(DraftsStore::global(cx).read(cx).draft(NEW_DRAFT).text, "Keep this draft");
    });
}

#[gpui_kit::test]
fn desktop_to_window_to_split_keeps_draft_and_one_owner(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    app.type_draft(cx, FIRST);
    assert_eq!(cx.windows().len(), 1);
    drag_from(cx, app.window, "pane-0-title", point(px(1500.), px(430.)));
    assert_eq!(cx.windows().len(), 2);
    let (other, view) = detached(cx, FIRST);
    session_open(cx, other, FIRST);
    app.check_draft(cx, FIRST);
    cx.read(|cx| assert!(app.store.read(cx).shown_panes().is_empty()));
    // Sur l'écran de test de 1920 × 1080, seule la nouvelle fenêtre est à cet endroit.
    drag_from(cx, app.window, &format!("agents-session-card-{SECOND}"), point(px(1500.), px(430.)));
    assert_eq!(cx.windows().len(), 2);
    assert_eq!(detached(cx, SECOND).0, other);
    cx.read(|cx| {
        assert_eq!(view.read(cx).ids().collect::<Vec<_>>(), [FIRST, SECOND]);
        assert_eq!(view.read(cx).active_id(), SECOND);
    });
    session_open(cx, other, SECOND);
    // Un clic sur la liste active le bon onglet sans dupliquer de fil.
    app.store.update(cx, |s, cx| s.open_session(FIRST, false, cx));
    cx.run_until_parked();
    cx.read(|cx| {
        assert_eq!(view.read(cx).active_id(), FIRST);
        assert!(app.store.read(cx).shown_panes().is_empty());
    });
    let left = cx.read(|cx| registry(cx).unwrap().read(cx).main_bounds.get().left() + px(18.));
    assert!(left > px(0.) && left < px(480.));
    drag_from(cx, other, &format!("agents-window-tab-{FIRST}"), point(left, px(390.)));
    app.settle(cx);
    session_open(cx, app.window, FIRST);
    app.check_draft(cx, FIRST);
    cx.read(|cx| assert_eq!(view.read(cx).active_id(), SECOND));
    drag_from(cx, other, &format!("agents-window-tab-{SECOND}"), point(left, px(390.)));
    app.settle(cx);
    assert_eq!(cx.windows().len(), 1);
    cx.read(|cx| {
        let s = app.store.read(cx);
        assert_eq!(s.layout, Layout::Cols);
        assert_eq!(s.shown_panes(), [SECOND, FIRST]);
        assert!(!s.is_detached(FIRST) && !s.is_detached(SECOND));
    });
    app.check_draft(cx, FIRST);
}

#[gpui_kit::test]
fn keyboard_follows_the_session_back_without_clicking_the_composer(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    app.type_draft(cx, FIRST);
    let shortcut = inser_ui::keys::keystrokes_for("ctrl-shift-n", cfg!(target_os = "macos"));
    for _ in 0..2 {
        cx.update_window(app.window, |_, w, cx| w.press(&shortcut, cx)).unwrap();
        app.settle(cx);
        assert_eq!(cx.windows().len(), 2);
        let (other, _) = detached(cx, FIRST);
        session_open(cx, other, FIRST);
        cx.update_window(other, |_, w, cx| move_to_main_window(FIRST, w, cx)).unwrap();
        app.settle(cx);
        assert_eq!(cx.windows().len(), 1);
        session_open(cx, app.window, FIRST);
        cx.update_window(app.window, |_, w, cx| {
            let thread = registry(cx).unwrap().read(cx).readers[FIRST].view.upgrade().unwrap();
            let field = thread.read(cx).composer().clone();
            assert!(gpui_kit::Focusable::focus_handle(&field, cx).is_focused(w));
        })
        .unwrap();
        app.check_draft(cx, FIRST);
    }
}

#[gpui_kit::test]
fn reading_position_and_active_search_follow_the_tab(cx: &mut TestAppContext) {
    use inser_agents::harness::{Block, Entry, Role};
    let app = Fixture::new(cx, 1296., 838.);
    app.type_draft(cx, FIRST);
    app.store.update(cx, |s, cx| {
        s.logs.get_mut(FIRST).unwrap().entries = (1..=79)
            .map(|seq| Entry {
                v: 1,
                seq,
                ts_ms: seq,
                turn: Some((seq + 1) / 2),
                role: if seq % 2 == 1 { Role::User } else { Role::Assistant },
                message: None,
                content: vec![Block::text(if seq == 1 || seq == 41 { "Café" } else { "Message" })],
                origin: None,
            })
            .collect();
        cx.notify();
    });
    app.settle(cx);
    cx.update_window(app.window, |_, w, cx| {
        w.press(&inser_ui::keys::keystrokes_for("ctrl-f", cfg!(target_os = "macos")), cx);
    })
    .unwrap();
    app.settle(cx);
    cx.update_window(app.window, |_, w, cx| w.input("Café", cx)).unwrap();
    app.settle(cx);
    cx.update_window(app.window, |_, w, cx| w.press("enter", cx)).unwrap();
    app.settle(cx);
    let check = |window, cx: &mut TestAppContext| {
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find("find-count").label(), Some("2 of 2"));
            let hit = w.find("user-msg-41:0").bounds().center();
            assert!(w.find("thread-timeline").bounds().contains(&hit));
            assert!(w.try_find("scroll-to-end").is_some());
        })
        .unwrap();
        app.check_draft(cx, FIRST);
    };
    let navigate = |window, cx: &mut TestAppContext| {
        cx.update_window(window, |_, w, cx| w.press("enter", cx)).unwrap();
        cx.run_until_parked();
        app.check_draft(cx, FIRST);
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find("find-count").label(), Some("1 of 2"));
            w.press("shift-enter", cx);
        })
        .unwrap();
        cx.run_until_parked();
        check(window, cx);
    };
    check(app.window, cx);
    cx.update_window(app.window, |_, w, cx| move_to_new_window(FIRST, w, cx)).unwrap();
    cx.run_until_parked();
    let (from, _) = detached(cx, FIRST);
    check(from, cx);
    navigate(from, cx);
    cx.update_window(app.window, |_, w, cx| move_to_new_window(SECOND, w, cx)).unwrap();
    cx.run_until_parked();
    let (to, _) = detached(cx, SECOND);
    cx.update_window(to, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("find-bar").is_none());
    })
    .unwrap();
    cx.update(|cx| join(FIRST, to, None, cx));
    cx.run_until_parked();
    check(to, cx);
    navigate(to, cx);
    cx.update_window(to, |_, w, cx| move_to_main_window(FIRST, w, cx)).unwrap();
    app.settle(cx);
    check(app.window, cx);
    navigate(app.window, cx);

    // Une barre restée ouverte ne doit pas non plus reprendre le clavier
    // lorsque la personne est revenue écrire dans le brouillon.
    cx.update_window(app.window, |_, w, cx| {
        w.click("composer-field", cx);
        move_to_new_window(FIRST, w, cx);
    })
    .unwrap();
    cx.run_until_parked();
    let (other, _) = detached(cx, FIRST);
    check(other, cx);
    cx.update_window(other, |_, w, cx| {
        let thread = registry(cx).unwrap().read(cx).readers[FIRST].view.upgrade().unwrap();
        assert!(gpui_kit::Focusable::focus_handle(thread.read(cx).composer(), cx).is_focused(w));
    })
    .unwrap();

    // Un clic dans le champ reprend aussi la recherche. La sélection du « é »
    // doit être rétablie malgré ses deux octets UTF-8.
    cx.update_window(other, |_, w, cx| {
        let bar = w.find("find-bar").bounds();
        w.click_at("find-bar", point(px(95.), bar.size.height / 2.), cx);
        let thread = registry(cx).unwrap().read(cx).readers[FIRST].view.upgrade().unwrap();
        assert!(!gpui_kit::Focusable::focus_handle(thread.read(cx).composer(), cx).is_focused(w));
        w.press("shift-left", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(other, |_, w, cx| move_to_main_window(FIRST, w, cx)).unwrap();
    app.settle(cx);
    cx.update_window(app.window, |_, w, cx| w.input("è", cx)).unwrap();
    app.settle(cx);
    app.check_draft(cx, FIRST);
    cx.read(|cx| {
        let thread = registry(cx).unwrap().read(cx).readers[FIRST].view.upgrade().unwrap();
        assert_eq!(thread.read(cx).find_bar().unwrap().read(cx).query(), "Cafè");
    });
}

#[gpui_kit::test]
fn a_focus_change_before_the_next_frame_does_not_send_the_draft(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    app.type_draft(cx, FIRST);
    cx.update_window(app.window, |_, w, cx| {
        w.press(&inser_ui::keys::keystrokes_for("ctrl-f", cfg!(target_os = "macos")), cx);
    })
    .unwrap();
    app.settle(cx);
    cx.update_window(app.window, |_, w, cx| {
        let search = w.focused(cx).unwrap();
        w.click("composer-field", cx);
        assert!(!search.is_focused(w));
        // Transfert entre la prise de focus et le premier rendu du champ.
        w.focus(&search, cx);
        move_to_new_window(FIRST, w, cx);
    })
    .unwrap();
    cx.run_until_parked();
    let (other, _) = detached(cx, FIRST);
    cx.update_window(other, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("find-bar").is_some());
        w.press("enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    app.check_draft(cx, FIRST);
}

#[gpui_kit::test]
fn returning_after_a_click_in_the_detached_composer_leaves_search_open(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    app.type_draft(cx, FIRST);
    cx.update_window(app.window, |_, w, cx| {
        w.press(&inser_ui::keys::keystrokes_for("ctrl-f", cfg!(target_os = "macos")), cx);
    })
    .unwrap();
    app.settle(cx);
    cx.update_window(app.window, |_, w, cx| w.input("closed", cx)).unwrap();
    app.settle(cx);
    cx.update_window(app.window, |_, w, cx| move_to_new_window(FIRST, w, cx)).unwrap();
    cx.run_until_parked();
    let (other, _) = detached(cx, FIRST);
    cx.update_window(other, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("find-bar").is_some());
        w.click("composer-field", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(other, |_, w, cx| move_to_main_window(FIRST, w, cx)).unwrap();
    app.settle(cx);
    cx.update_window(app.window, |_, w, cx| {
        let thread = registry(cx).unwrap().read(cx).readers[FIRST].view.upgrade().unwrap();
        assert_eq!(thread.read(cx).find_bar().unwrap().read(cx).query(), "closed");
        assert!(gpui_kit::Focusable::focus_handle(thread.read(cx).composer(), cx).is_focused(w));
    })
    .unwrap();
    app.check_draft(cx, FIRST);
}

#[gpui_kit::test]
fn native_close_keeps_work_and_returns_the_session_to_the_list(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    app.type_draft(cx, FIRST);
    cx.update_window(app.window, |_, w, cx| move_to_new_window(FIRST, w, cx)).unwrap();
    cx.run_until_parked();
    let (other, _) = detached(cx, FIRST);
    app.store.update(cx, |s, cx| {
        s.open_session(SECOND, false, cx);
        s.set_session_context(FIRST, true, cx);
    });
    cx.run_until_parked();
    session_open(cx, other, FIRST);
    cx.read(|cx| {
        let s = app.store.read(cx);
        assert!(s.is_detached(FIRST));
        assert_eq!(s.shown_panes(), [SECOND]);
        assert!(!s.context_open);
    });
    cx.update_window(other, |_, w, _| w.remove_window()).unwrap();
    app.settle(cx);
    assert_eq!(cx.windows().len(), 1);
    cx.read(|cx| {
        let s = app.store.read(cx);
        assert!(!s.is_detached(FIRST));
        assert!(s.tasks.contains_key(FIRST));
        assert_eq!(s.shown_panes(), [SECOND]);
    });
    app.store.update(cx, |s, cx| s.open_session(FIRST, false, cx));
    app.settle(cx);
    session_open(cx, app.window, FIRST);
    app.check_draft(cx, FIRST);
}

#[gpui_kit::test]
fn transfer_between_two_secondary_windows_and_reorder(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    for id in [FIRST, SECOND] {
        cx.update_window(app.window, |_, w, cx| move_to_new_window(id, w, cx)).unwrap();
        cx.run_until_parked();
    }
    let (from, _) = detached(cx, FIRST);
    let (to, view) = detached(cx, SECOND);
    assert_ne!(from, to);
    cx.update(|cx| join(FIRST, to, Some(0), cx));
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 2);
    cx.read(|cx| {
        assert_eq!(view.read(cx).ids().collect::<Vec<_>>(), [FIRST, SECOND]);
        assert_eq!(view.read(cx).active_id(), FIRST);
        assert!(app.store.read(cx).is_detached(FIRST));
    });
    cx.update_window(to, |_, w, cx| {
        w.render_frame(cx);
        let start = w.find(ElementId::Name(format!("agents-window-tab-{FIRST}").into())).bounds().center();
        let end = w.find(ElementId::Name(format!("agents-window-tab-{SECOND}").into())).bounds().right();
        w.drag(start, point(end, px(19.)), cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.read(|cx| assert_eq!(view.read(cx).ids().collect::<Vec<_>>(), [SECOND, FIRST]));
    cx.update_window(app.window, |_, w, _| w.remove_window()).unwrap();
    cx.run_until_parked();
    assert!(cx.windows().is_empty());
    cx.read(|cx| {
        assert!(!app.store.read(cx).is_detached(FIRST));
        assert!(!app.store.read(cx).is_detached(SECOND));
    });
}

#[gpui_kit::test]
fn a_sidebar_drop_next_to_the_first_draft_keeps_it_and_targets_the_right_pane(cx: &mut TestAppContext) {
    use inser_agents::compose::drafts::{DraftsStore, NEW_DRAFT};
    let app = Fixture::new(cx, 1296., 838.);
    app.store.update(cx, |s, cx| s.new_session(None, cx));
    app.settle(cx);
    cx.update_window(app.window, |_, w, cx| w.input("Keep the first idea", cx)).unwrap();
    app.settle(cx);
    let bounds = cx.read(|cx| registry(cx).unwrap().read(cx).main_bounds.get());
    for id in [FIRST, SECOND] {
        drag_from(cx, app.window, &format!("agents-session-card-{id}"), point(bounds.right() - px(16.), bounds.center().y));
        app.settle(cx);
    }
    app.store.update(cx, |s, cx| {
        assert_eq!(s.pane_order(), [2, 0, 1]);
        assert_eq!(s.shown_panes(), [FIRST, SECOND]);
        assert_eq!(s.active_position(), 2);
        s.add_pane(cx);
    });
    app.settle(cx);
    let target = cx.update_window(app.window, |_, w, _| w.find("pane-3").bounds().center()).unwrap();
    let third = app.store.read_with(cx, |s, _| {
        s.tasks.keys().find(|id| id.as_str() != FIRST && id.as_str() != SECOND).unwrap().clone()
    });
    drag_from(cx, app.window, &format!("agents-session-card-{third}"), target);
    app.settle(cx);
    cx.update(|cx| {
        let drafts = DraftsStore::global(cx);
        let s = app.store.read(cx);
        assert_eq!(s.shown_panes(), [FIRST, SECOND, &third]);
        assert_eq!(s.pane_order(), [3, 0, 1, 2]);
        assert_eq!(s.active_position(), 3);
        assert_eq!(drafts.read(cx).draft(NEW_DRAFT).text, "Keep the first idea");
    });
}

#[gpui_kit::test]
fn studio_glisser_une_carte_garde_la_fenetre_detachee_et_son_brouillon(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    cx.update(|cx| inser_ui::appearance::set(cx, |a| a.template = inser_ui::tokens::Template::Studio));
    app.store.update(cx, |s, cx| {
        s.unsettle_sessions(&[FIRST.into(), SECOND.into()], cx);
        s.pin_session(SECOND, true, cx);
    });
    app.settle(cx);
    app.type_draft(cx, FIRST);
    drag_from(cx, app.window, &format!("agents-session-card-{FIRST}"), point(px(1500.), px(430.)));
    let (other, _) = detached(cx, FIRST);
    app.settle(cx);
    let dest = cx.update_window(app.window, |_, w, cx| {
        let b = w.find(ElementId::Name(format!("agents-session-card-{SECOND}").into())).bounds();
        drag::screen_bounds(w, cx).origin + point(b.center().x, b.top() + px(22.))
    }).unwrap();
    drag_from(cx, app.window, &format!("agents-session-card-{FIRST}"), dest);
    app.settle(cx);
    assert_eq!(detached(cx, FIRST).0, other);
    cx.read(|cx| assert!(app.store.read(cx).catalog[FIRST].pinned));
    app.check_draft(cx, FIRST);
}

#[gpui_kit::test]
fn every_edge_places_the_session_and_a_drop_in_the_list_is_ignored(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    drag_from(cx, app.window, &format!("agents-session-card-{SECOND}"), point(px(46.), px(155.)));
    cx.read(|cx| assert_eq!(app.store.read(cx).shown_panes(), [FIRST]));
    let bounds = cx.read(|cx| registry(cx).unwrap().read(cx).main_bounds.get());
    for (x, y, layout, active) in [
        (bounds.right() - px(18.), bounds.center().y, Layout::Cols, 1),
        (bounds.center().x, bounds.top() + px(18.), Layout::Rows, 0),
        (bounds.center().x, bounds.bottom() - px(18.), Layout::Rows, 1),
        (bounds.left() + px(18.), bounds.center().y, Layout::Cols, 0),
    ] {
        drag_from(cx, app.window, &format!("agents-session-card-{SECOND}"), point(x, y));
        cx.read(|cx| {
            let s = app.store.read(cx);
            assert_eq!(s.layout, layout);
            assert_eq!(s.active_pane(), active);
            assert_eq!(s.shown_panes()[active], SECOND);
            assert_eq!(s.shown_panes()[1 - active], FIRST);
        });
    }
}

#[gpui_kit::test]
fn goal_chip_keeps_the_first_confirmation_across_windows(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    app.store.update(cx, |s, _| s.goal_protocol = Some(1));
    cx.update_window(app.window, |_, w, cx| {
        w.render_frame(cx);
        w.click("composer-field", cx);
        w.input("/goal", cx);
        w.press("enter", cx);
        w.input("Keep the release green", cx);
        move_to_new_window(FIRST, w, cx);
    })
    .unwrap();
    cx.run_until_parked();
    let (other, _) = detached(cx, FIRST);
    cx.update_window(other, |_, w, cx| {
        w.render_frame(cx);
        assert!(inser_agents::compose::drafts::DraftsStore::global(cx).read(cx).goal_mode(FIRST));
        w.click("composer-field", cx);
        w.press("enter", cx);
        assert_eq!(w.find("goal-cancel").focused(), Some(true));
        w.press("escape", cx);
    })
    .unwrap();
    assert!(app.mock.calls_to("harness_send").is_empty());
    assert!(app.mock.calls_to("harness_resume").is_empty());
}

#[gpui_kit::test]
fn moving_an_inflight_goal_command_keeps_the_call_and_any_later_edits(cx: &mut TestAppContext) {
    use inser_agents::compose::drafts::DraftsStore;
    use std::sync::{Arc, Mutex};

    let app = Fixture::new(cx, 1296., 838.);
    app.store.update(cx, |s, _| s.goal_protocol = Some(1));
    let (tx, rx) = futures::channel::oneshot::channel::<()>();
    let waiting = Mutex::new(Some(rx));
    app.mock.set_override(
        "harness_goal_control",
        Some(Arc::new(move |_, _| {
            let response = waiting.lock().unwrap().take().expect("only one request");
            Box::pin(async move {
                response.await.unwrap();
                Ok(serde_json::json!({
                    "id":"g", "objective":"Check the release", "status":"paused", "createdMs":0,
                    "limits":{"continuations":10,"seconds":100}, "continuations":1,"tokensUsed":0
                }))
            })
        })),
    );
    cx.update_window(app.window, |_, w, cx| {
        w.render_frame(cx);
        w.click("composer-field", cx);
        w.input("/goal pause", cx);
        w.press("enter", cx);
        move_to_new_window(FIRST, w, cx);
    })
    .unwrap();
    cx.run_until_parked();
    let (other, _) = detached(cx, FIRST);
    app.settle(cx);
    cx.update_window(other, |_, w, cx| {
        w.render_frame(cx);
        assert!(app.store.read(cx).goals[FIRST].acting.is_some());
        w.click("composer-field", cx);
        w.press("enter", cx);
        w.input(" draft", cx);
    })
    .unwrap();
    cx.run_until_parked();
    let text = cx.update(|cx| DraftsStore::global(cx).read(cx).draft(FIRST).text);
    assert!(text.contains("draft"));
    tx.send(()).expect("the goal RPC survived the move");
    cx.run_until_parked();
    assert_eq!(app.mock.calls_to("harness_goal_control").len(), 1);
    cx.update(|cx| {
        let slot = &app.store.read(cx).goals[FIRST];
        assert!(slot.acting.is_none() && slot.error.is_none(), "{slot:?}");
        assert_eq!(DraftsStore::global(cx).read(cx).draft(FIRST).text, text);
    });
}

#[gpui_kit::test]
fn compact_context_can_be_toggled_and_searched_without_a_mouse(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    cx.update_window(app.window, |_, w, cx| move_to_new_window(FIRST, w, cx)).unwrap();
    cx.run_until_parked();
    let (other, _) = detached(cx, FIRST);
    cx.simulate_window_resize(other, gpui_kit::size(px(500.), px(510.)));
    cx.run_until_parked();
    cx.update_window(other, |_, w, cx| {
        let toggle = if cfg!(target_os = "macos") { "cmd-alt-b" } else { "ctrl-alt-b" };
        w.render_frame(cx);
        w.click("composer-field", cx);
        w.press(toggle, cx);
        assert!(w.try_find("composer-field").is_none());
        w.press(toggle, cx);
        assert!(w.try_find("composer-field").is_some());
        w.press(toggle, cx);
        assert!(w.try_find("composer-field").is_none());
        w.press(if cfg!(target_os = "macos") { "cmd-f" } else { "ctrl-f" }, cx);
        assert!(w.try_find("find-bar").is_some());
    })
    .unwrap();
}

#[gpui_kit::test]
fn studio_search_wakes_the_inactive_tab_behind_a_compact_review(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    app.store.update(cx, |s, cx| {
        let entries = &mut s.logs.get_mut(FIRST).unwrap().entries;
        let mut entry = entries[0].clone();
        entry.seq = entries.iter().map(|e| e.seq).max().unwrap() + 1;
        entry.role = inser_agents::harness::Role::Assistant;
        entry.content = vec![inser_agents::harness::Block::text("Café")];
        entries.push(entry);
        cx.notify();
    });
    cx.run_until_parked();
    cx.update_window(app.window, |_, w, cx| move_to_new_window(FIRST, w, cx)).unwrap();
    cx.run_until_parked();
    let (other, view) = detached(cx, FIRST);
    cx.simulate_window_resize(other, gpui_kit::size(px(500.), px(510.)));
    app.store.update(cx, |s, cx| s.set_session_context(FIRST, true, cx));
    cx.run_until_parked();
    cx.update_window(other, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("thread-timeline").is_none());
    }).unwrap();
    cx.update(|cx| join(SECOND, other, None, cx));
    cx.run_until_parked();
    cx.read(|cx| assert_eq!(view.read(cx).active_id(), SECOND));
    let passage = app.store.update(cx, |s, cx| {
        s.set_session_query("café", cx);
        s.open_session(FIRST, false, cx);
        inser_agents::search::ThreadVersion::read(s, FIRST).excerpt("café", FIRST, s.entries_of(FIRST)).unwrap().passage
    });
    cx.update(|cx| find_passage(FIRST, passage, cx));
    cx.run_until_parked();
    cx.update_window(other, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(view.read(cx).active_id(), FIRST);
        assert!(w.try_find("thread-timeline").is_some());
        assert!(w.find("find-bar").visible());
        let reader = registry(cx).unwrap().read(cx).readers[FIRST].view.upgrade().unwrap();
        let search = reader.read(cx).find_bar().unwrap().read(cx);
        assert_eq!(search.query(), "café");
        assert!(search.input_focus_handle(cx).is_focused(w));
    }).unwrap();
}

#[gpui_kit::test]
fn next_decision_reveals_the_request_in_the_owning_window(cx: &mut TestAppContext) {
    use inser_agents::thread::nav::ThreadNavEvent;
    use std::{cell::RefCell, rc::Rc};

    let app = Fixture::new(cx, 1296., 838.);
    let task = cx.read(|cx| {
        let s = app.store.read(cx);
        s.tasks.keys().find(|id| s.waiting(id)).unwrap().clone()
    });
    let requests = Rc::new(RefCell::new(Vec::new()));
    let track = requests.clone();
    let _events = cx.update(|cx| {
        let nav = ThreadNav::global(cx);
        cx.subscribe(&nav, move |_, event, _| {
            if let ThreadNavEvent::Decision(id) = event {
                track.borrow_mut().push(id.clone());
            }
        })
    });
    cx.update_window(app.window, |_, w, cx| move_to_new_window(&task, w, cx)).unwrap();
    cx.run_until_parked();
    let (other, view) = detached(cx, &task);
    cx.simulate_window_resize(other, gpui_kit::size(px(500.), px(510.)));
    cx.update(|cx| join(SECOND, other, None, cx));
    app.store.update(cx, |s, cx| s.set_session_context(&task, true, cx));
    cx.run_until_parked();
    cx.read(|cx| assert_eq!(view.read(cx).active_id(), SECOND));
    let next = if cfg!(target_os = "macos") { "cmd-shift-j" } else { "ctrl-shift-j" };
    for window in [app.window, other] {
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            w.click("composer-field", cx);
            w.press(next, cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(other, |_, w, cx| {
            w.simulate_next_frame(cx);
            w.render_frame(cx);
            assert_eq!(view.read(cx).active_id(), task);
            assert!(w.try_find("thread-timeline").is_some());
            w.simulate_next_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(requests.take().as_slice(), std::slice::from_ref(&task));
        cx.read(|cx| assert_eq!(app.store.read(cx).shown_panes(), [FIRST]));
        cx.update(|cx| join(SECOND, other, None, cx));
        cx.run_until_parked();
    }
}

#[gpui_kit::test]
fn a_lost_release_cannot_turn_the_next_click_into_a_drop(cx: &mut TestAppContext) {
    use gpui_kit::{MouseButton, VisualTestContext};

    let app = Fixture::new(cx, 1296., 838.);
    let mut scene = VisualTestContext::from_window(app.window, cx);
    let set = cx.read(|cx| registry(cx).unwrap());
    let bounds = cx.read(|cx| set.read(cx).main_bounds.get());
    let start =
        scene.update(|w, _| w.find(ElementId::Name(format!("agents-session-card-{SECOND}").into())).bounds().center());
    let edge = point(bounds.right() - px(16.), bounds.center().y);
    scene.simulate_mouse_down(start, MouseButton::Left, Default::default());
    scene.simulate_mouse_move(edge, MouseButton::Left, Default::default());
    cx.read(|cx| {
        assert!(cx.has_active_drag());
        assert!(matches!(set.read(cx).preview.unwrap().zone, Zone::Pane { edge: Some(SessionEdge::Right), .. }));
    });

    // Un menu natif a absorbé le relâchement. Aucun survol n'a précédé ce nouveau clic.
    scene.simulate_mouse_down(edge, MouseButton::Left, Default::default());
    scene.simulate_mouse_up(edge, MouseButton::Left, Default::default());
    cx.read(|cx| {
        assert_eq!(app.store.read(cx).shown_panes(), [FIRST]);
        assert!(set.read(cx).preview.is_none());
        assert!(!cx.has_active_drag());
    });

    // Le même geste complet reste disponible immédiatement.
    scene.simulate_mouse_down(start, MouseButton::Left, Default::default());
    scene.simulate_mouse_move(edge, MouseButton::Left, Default::default());
    scene.simulate_mouse_up(edge, MouseButton::Left, Default::default());
    cx.read(|cx| assert_eq!(app.store.read(cx).shown_panes(), [FIRST, SECOND]));
}

#[gpui_kit::test]
fn preview_tracks_the_edge_and_a_stale_drag_cannot_move_a_new_session(cx: &mut TestAppContext) {
    use gpui_kit::{MouseButton, VisualTestContext};

    let app = Fixture::new(cx, 1296., 838.);
    let mut scene = VisualTestContext::from_window(app.window, cx);
    let bounds = cx.read(|cx| registry(cx).unwrap().read(cx).main_bounds.get());
    let start =
        scene.update(|w, _| w.find(ElementId::Name(format!("agents-session-card-{SECOND}").into())).bounds().center());
    let edge = point(bounds.right() - px(16.), bounds.center().y);
    scene.simulate_mouse_down(start, MouseButton::Left, Default::default());
    scene.simulate_mouse_move(start + point(px(20.), px(0.)), MouseButton::Left, Default::default());
    scene.simulate_mouse_move(edge, MouseButton::Left, Default::default());
    scene.run_until_parked();
    scene.update(|w, cx| {
        w.render_frame(cx);
        let preview = w.find("agents-session-drop-preview").bounds();
        assert_eq!(preview.left(), bounds.center().x + px(inser_ui::metrics::GAP / 2. + 5.));
        assert_eq!(preview.right(), bounds.right() - px(5.));
        assert_eq!(preview.top(), bounds.top() + px(5.));
        assert_eq!(preview.bottom(), bounds.bottom() - px(5.));
    });
    let bottom = point(bounds.center().x, bounds.bottom() - px(16.));
    scene.simulate_mouse_move(bottom, MouseButton::Left, Default::default());
    scene.run_until_parked();
    scene.update(|w, cx| {
        w.render_frame(cx);
        let preview = w.find("agents-session-drop-preview").bounds();
        assert_eq!(preview.top(), bounds.center().y + px(inser_ui::metrics::GAP / 2. + 5.));
        assert_eq!(preview.left(), bounds.left() + px(5.));
    });
    app.store.update(cx, |s, _| s.epoch += 1);
    scene.simulate_mouse_up(bottom, MouseButton::Left, Default::default());
    scene.run_until_parked();
    scene.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("agents-session-drop-preview").is_none());
        assert_eq!(app.store.read(cx).shown_panes(), [FIRST]);
        assert!(!cx.has_active_drag());
    });
}

#[gpui_kit::test]
fn session_cards_share_the_choice_but_never_the_geometry(cx: &mut TestAppContext) {
    use crate::session_panel::SESSION_PANEL_ID;
    let app = Fixture::new(cx, 1296., 838.);
    let toggle = if cfg!(target_os = "macos") { "cmd-shift-b" } else { "ctrl-shift-b" };
    cx.update_window(app.window, |_, w, cx| move_to_new_window(SECOND, w, cx)).unwrap();
    cx.run_until_parked();
    let (other, _) = detached(cx, SECOND);
    for (window, id) in [(other, SECOND), (app.window, FIRST)] {
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            let panel = w.find(SESSION_PANEL_ID).bounds();
            let composer = w.find(ElementId::Name(format!("composer-{id}").into())).bounds();
            assert!(panel.top() <= px(inser_ui::metrics::TITLE_BAR + 14.));
            assert!(panel.left() >= composer.right() + px(31.));
        })
        .unwrap();
    }
    cx.update_window(other, |_, w, cx| {
        w.click("composer-field", cx);
        w.press(toggle, cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(other, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find(SESSION_PANEL_ID).is_none());
    })
    .unwrap();
    // À 740 px le raccourci ouvre uniquement la fiche temporaire de cette fenêtre.
    cx.simulate_window_resize(other, gpui_kit::size(px(740.), px(510.)));
    cx.run_until_parked();
    cx.update_window(other, |_, w, cx| {
        w.press(toggle, cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(other, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find(SESSION_PANEL_ID).is_some());
        assert!(w.try_find("agents-window-panel").is_some());
    })
    .unwrap();
    app.settle(cx);
    cx.update_window(app.window, |_, w, _| assert!(w.try_find(SESSION_PANEL_ID).is_some())).unwrap();
    cx.update_window(other, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find(SESSION_PANEL_ID).is_some());
        move_to_main_window(SECOND, w, cx);
    })
    .unwrap();
    app.settle(cx);
    cx.update_window(app.window, |_, w, _| assert!(w.try_find(SESSION_PANEL_ID).is_none())).unwrap();
    session_open(cx, app.window, SECOND);
}

#[gpui_kit::test]
fn failed_reconnect_keeps_the_draft_and_rebuilds_the_thread_when_it_returns(cx: &mut TestAppContext) {
    use inser_agents::store::HarnessLink;
    let app = Fixture::new(cx, 1296., 838.);
    app.type_draft(cx, FIRST);
    cx.update_window(app.window, |_, w, cx| move_to_new_window(FIRST, w, cx)).unwrap();
    cx.run_until_parked();
    let (other, _) = detached(cx, FIRST);
    let task = app.store.update(cx, |s, cx| {
        let task = s.tasks.shift_remove(FIRST).unwrap();
        s.link = HarnessLink::Lost { reason: "offline".into(), attempts: Some(2) };
        cx.notify();
        task
    });
    cx.run_until_parked();
    cx.update_window(other, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("agents-window-offline").is_some());
        assert!(w.try_find("composer-field").is_none());
    })
    .unwrap();
    app.check_draft(cx, FIRST);
    app.store.update(cx, |s, cx| {
        s.tasks.insert(FIRST.to_owned(), task);
        s.link = HarnessLink::Ready;
        s.epoch += 1;
        cx.notify();
    });
    cx.run_until_parked();
    session_open(cx, other, FIRST);
    app.check_draft(cx, FIRST);
}

#[gpui_kit::test]
fn detached_file_palette_stays_in_its_session(cx: &mut TestAppContext) {
    use inser_agents::review::files::TaskFiles;
    let app = Fixture::new(cx, 1296., 838.);
    cx.update(|cx| cx.bind_keys([inser_ui::keys::binding("ctrl-p", inser_ui::actions::QuickOpen, None, cx)]));
    cx.update_window(app.window, |_, w, cx| move_to_new_window(FIRST, w, cx)).unwrap();
    cx.run_until_parked();
    let (other, _) = detached(cx, FIRST);
    app.store.update(cx, |s, cx| s.open_session(SECOND, false, cx));
    cx.run_until_parked();
    let key = inser_ui::keys::keystrokes_for("ctrl-p", cfg!(target_os = "macos"));
    cx.update_window(other, |_, w, cx| {
        w.render_frame(cx);
        w.click("composer-field", cx);
        w.press(&key, cx);
        w.render_frame(cx);
        assert!(w.try_find("agents-palette-notice").is_some());
        assert!(!app.store.read(cx).palette_open);
        w.input("rdme", cx);
    }).unwrap();
    cx.run_until_parked();
    cx.update_window(other, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find(("agents-palette-row", 0usize)).selected(), Some(true));
        w.press("enter", cx);
    }).unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        let files = TaskFiles::global(cx);
        assert_eq!(files.read(cx).files_of(FIRST).recent, ["README.md"]);
        assert!(files.read(cx).files_of(SECOND).recent.is_empty());
        let main = app.store.read(cx);
        assert_eq!(main.shown_panes(), [SECOND]);
        assert!(!main.context_open && !main.palette_open);
    });
    cx.update_window(other, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find(("agents-palette-row", 0usize)).is_none());
        assert!(w.context_stack().iter().any(|c| c.contains("AgentsView")));
        w.press(&key, cx);
        w.render_frame(cx);
        assert_eq!(w.find(("agents-palette-row", 0usize)).selected(), Some(true));
        w.press("escape", cx);
        w.render_frame(cx);
        assert!(w.context_stack().iter().any(|c| c.contains("AgentsView")));
    }).unwrap();
}

#[gpui_kit::test]
fn keyboard_tabs_can_scroll_and_the_main_palette_prevents_a_move(cx: &mut TestAppContext) {
    let app = Fixture::new(cx, 1296., 838.);
    cx.update_window(app.window, |_, w, cx| move_to_new_window(FIRST, w, cx)).unwrap();
    cx.run_until_parked();
    let (other, view) = detached(cx, FIRST);
    cx.simulate_window_resize(other, gpui_kit::size(px(500.), px(510.)));
    let ids = cx.read(|cx| {
        let s = app.store.read(cx);
        s.tasks.keys().filter(|id| id.as_str() != FIRST && s.can_move_session(id)).cloned().collect::<Vec<_>>()
    });
    assert!(ids.len() > 2);
    for id in &ids {
        cx.update(|cx| join(id, other, None, cx));
        cx.run_until_parked();
    }
    cx.update_window(other, |_, w, cx| {
        w.render_frame(cx);
        let last = ids.last().unwrap();
        let bounds = w.find(ElementId::Name(format!("agents-window-tab-{last}").into())).bounds();
        assert!(bounds.left() > px(0.) && bounds.right() < w.viewport_size().width, "{bounds:?}");
        assert!(view.read(cx).slot(bounds.center()).is_some());
        assert_eq!(view.read(cx).slot(point(px(2.), px(20.))), None);
        assert_eq!(view.read(cx).slot(point(w.viewport_size().width - px(20.), px(20.))), None);
        w.click("composer-field", cx);
        w.press(if cfg!(target_os = "macos") { "cmd-k" } else { "ctrl-k" }, cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.read(|cx| assert!(app.store.read(cx).palette_open));
    cx.update_window(other, |_, w, cx| move_to_main_window(FIRST, w, cx)).unwrap();
    cx.run_until_parked();
    cx.read(|cx| assert!(app.store.read(cx).is_detached(FIRST)));
    app.store.update(cx, |s, cx| s.set_palette_open(false, cx));
    cx.update_window(other, |_, w, cx| {
        w.render_frame(cx);
        let last = ids.last().unwrap();
        let tab = ElementId::Name(format!("agents-window-tab-{last}").into());
        for _ in 0..64 {
            if w.find(tab.clone()).focused() == Some(true) {
                break;
            }
            w.focus_next(cx);
            w.render_frame(cx);
        }
        assert_eq!(w.find(tab).focused(), Some(true));
        w.press("right", cx);
        assert_eq!(view.read(cx).active_id(), FIRST);
        w.press("end", cx);
        assert_eq!(view.read(cx).active_id(), ids.last().unwrap());
        w.press("home", cx);
        assert_eq!(view.read(cx).active_id(), FIRST);
        w.press("delete", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.read(|cx| {
        assert!(!app.store.read(cx).is_detached(FIRST));
        assert!(app.store.read(cx).tasks.contains_key(FIRST));
        assert_eq!(view.read(cx).active_id(), ids[0]);
    });
}


#[gpui_kit::test]
fn attention_deux_cartes_meme_tour_vise_la_seconde_dans_sa_fenetre(cx: &mut TestAppContext) {
    use inser_agents::attention::{Activation, AttentionStore, activate_alert};
    use inser_agents::thread::nav::ThreadNavEvent;
    use std::{cell::RefCell, rc::Rc};

    let app = Fixture::new(cx, 1296., 838.);
    let task = app.store.update(cx, |s,cx| {
        let mut card=s.cards.values().next().unwrap().clone();
        let task=card.task_id.clone();
        card.id="card-987654".into();
        s.cards.insert(card.id.clone(),card);
        cx.notify();
        task
    });
    cx.run_until_parked();
    let target=cx.update(|cx| {
        let a=AttentionStore::global(cx);
        a.read(cx).active().find(|i|i.source.key.request=="card-987654").expect("autre carte").source.key.clone()
    });
    let requests = Rc::new(RefCell::new(Vec::new()));
    let track = requests.clone();
    let _events = cx.update(|cx| {
        let nav=ThreadNav::global(cx);
        cx.subscribe(&nav, move |_, ev, _| match ev{
            ThreadNavEvent::Request(key)=>track.borrow_mut().push(key.clone()),
            ThreadNavEvent::Decision(_)=>panic!("ne pas viser la première"),
            _=>(),
        })
    });
    cx.update_window(app.window, |_,w,cx|move_to_new_window(&task,w,cx)).unwrap();
    cx.run_until_parked();
    let (other, view) = detached(cx, &task);
    cx.update(|cx| join(SECOND, other, None, cx));
    cx.run_until_parked();
    assert!(matches!(cx.update(|cx|activate_alert(&target.encode(),cx)),Activation::Opened{..}));
    assert_eq!(cx.update(|cx|activate_alert(&target.encode(),cx)),Activation::AlreadyOpen);
    cx.run_until_parked();
    cx.update_window(other,|_,w,cx|{
        w.simulate_next_frame(cx);
        w.render_frame(cx);
        assert_eq!(view.read(cx).active_id(),task);
        assert!(w.try_find("thread-timeline").is_some());
        w.simulate_next_frame(cx);
    }).unwrap();
    cx.run_until_parked();
    assert_eq!(requests.take(),[target]);
    assert!(app.mock.calls_to("harness_answer").is_empty());
}

/// La commande reste disponible des deux côtés du seuil dans la fenêtre détachée.
#[gpui_kit::test]
fn flo_a01_bouton_et_raccourci_detaches(cx: &mut TestAppContext) {
    use crate::session_panel::SESSION_PANEL_ID;
    use inser_core::i18n::{Language, with_language};
    // Le fil occupe la fenêtre moins quatre marges et son filet ; la colonne tient dès 1 012 px.
    let fits = 1012. + 4. * inser_ui::metrics::GAP + 2.;
    let toggle = if cfg!(target_os = "macos") { "cmd-shift-b" } else { "ctrl-shift-b" };
    let app = Fixture::new(cx, 1296., 838.);
    cx.update_window(app.window, |_, w, cx| move_to_new_window(SECOND, w, cx)).unwrap();
    cx.run_until_parked();
    let (other, _) = detached(cx, SECOND);
    let resize = |cx: &mut TestAppContext, width: f32| {
        cx.simulate_window_resize(other, gpui_kit::size(px(width), px(700.)));
        cx.run_until_parked();
        cx.update_window(other, |_, w, cx| w.render_frame(cx)).unwrap();
        cx.run_until_parked();
    };
    let state = |cx: &mut TestAppContext, language: Language| {
        cx.update_window(other, |_, w, cx| {
            with_language(language, || w.render_frame(cx));
            (w.try_find(SESSION_PANEL_ID).is_some(), w.try_find("agents-window-panel").map(|b| b.label().unwrap_or_default().to_owned()))
        })
        .unwrap()
    };
    for (language, label) in [(Language::English, "Session panel"), (Language::French, "Panneau de la session")] {
        for (width, open) in [(fits, true), (fits - 1., false), (600., false), (fits, true)] {
            resize(cx, width);
            assert_eq!(state(cx, language), (open, Some(label.to_owned())), "{width} {language:?}");
        }
    }
    resize(cx, fits - 1.);
    cx.update_window(other, |_, w, cx| {
        w.click("composer-field", cx);
        w.press(toggle, cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(state(cx, Language::English), (true, Some("Session panel".into())));
    resize(cx, fits);
    assert_eq!(state(cx, Language::English), (true, Some("Session panel".into())), "le choix « ouverte » revient");
    // Le bouton prend le clavier (et ferme la fiche), puis reste accessible sans colonne.
    cx.update_window(other, |_, w, cx| w.click("agents-window-panel", cx)).unwrap();
    cx.run_until_parked();
    assert_eq!(state(cx, Language::English), (false, Some("Session panel".into())));
    resize(cx, fits - 1.);
    assert_eq!(state(cx, Language::French), (false, Some("Panneau de la session".into())));
    cx.update_window(other, |_, w, cx| w.click("composer-field", cx)).unwrap();
    cx.update_window(other, |_, w, cx| w.input("Keep this draft", cx)).unwrap();
    cx.run_until_parked();
    app.check_draft(cx, SECOND);
    resize(cx, fits);
    assert_eq!(state(cx, Language::French), (false, Some("Panneau de la session".into())), "le choix « fermée » revient");
    app.settle(cx);
    cx.update_window(app.window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find(SESSION_PANEL_ID).is_some(), "la fenêtre principale garde sa fiche");
    })
    .unwrap();
}

/// La palette de la fenêtre détachée garde la commande au passage du seuil.
#[gpui_kit::test]
fn sp_a02_palette_reads_the_owner_window_and_follows_its_size(cx: &mut TestAppContext) {
    const TITLE: &str = "Agents: Toggle session panel";
    let fits = 1012. + 4. * inser_ui::metrics::GAP + 2.;
    let app = Fixture::new(cx, 1600., 838.);
    cx.update(inser_workbench::init);
    cx.update_window(app.window, |_, w, cx| move_to_new_window(SECOND, w, cx)).unwrap();
    cx.run_until_parked();
    let (other, _) = detached(cx, SECOND);
    let resize = |cx: &mut TestAppContext, width: f32| {
        cx.simulate_window_resize(other, gpui_kit::size(px(width), px(700.)));
        for _ in 0..3 {
            cx.run_until_parked();
            cx.update_window(other, |_, w, cx| w.render_frame(cx)).unwrap();
        }
        cx.run_until_parked();
    };
    let offered = |cx: &mut TestAppContext, window: AnyWindowHandle| {
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            (0..12u64).filter_map(|i| w.try_find(ElementId::NamedInteger("palette-row".into(), i))).any(|row| row.label() == Some(TITLE))
        })
        .unwrap()
    };
    app.settle(cx);
    assert!(cx.update_window(app.window, |_, w, cx| { w.render_frame(cx); w.try_find(crate::session_panel::SESSION_PANEL_ID).is_some() }).unwrap(), "la fiche principale tient");
    resize(cx, fits - 1.);
    cx.update_window(other, |_, w, cx| {
        w.click("composer-field", cx);
        inser_workbench::palette::open("> agents: toggle", w, cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert!(cx.update_window(other, |_, w, cx| { w.render_frame(cx); w.try_find(ElementId::NamedInteger("palette-row".into(), 0)).is_some() }).unwrap(), "la palette est ouverte dans la fenêtre détachée");
    assert!(offered(cx, other), "commande disponible en étroit");
    resize(cx, fits);
    assert!(offered(cx, other), "sa colonne revient, palette ouverte : commande proposée");
    resize(cx, fits - 1.);
    assert!(offered(cx, other), "sa colonne repart, commande conservée");
}

/// SP-A03 · La vraie palette du workbench ouverte dans une fenêtre détachée dont la colonne de
/// fiche tient. Rangées lues sur l'image dessinée : (libellé, sélectionnée).
struct DetachedPalette {
    other: AnyWindowHandle,
    fits: f32,
    language: inser_core::i18n::Language,
}

impl DetachedPalette {
    const ID: &'static str = "agents.toggleSessionPanel";

    /// Banc initialisé dans `language` : les titres des commandes y sont enregistrés.
    fn new(cx: &mut TestAppContext, language: inser_core::i18n::Language) -> (Fixture, Self) {
        use inser_core::i18n::with_language;
        let app = with_language(language, || Fixture::new(cx, 1600., 838.));
        with_language(language, || cx.update(inser_workbench::init));
        cx.update_window(app.window, |_, w, cx| move_to_new_window(SECOND, w, cx)).unwrap();
        cx.run_until_parked();
        let (other, _) = detached(cx, SECOND);
        let bench = Self { other, fits: 1012. + 4. * inser_ui::metrics::GAP + 2., language };
        app.settle(cx);
        bench.resize(cx, bench.fits);
        (app, bench)
    }

    fn resize(&self, cx: &mut TestAppContext, width: f32) {
        cx.simulate_window_resize(self.other, gpui_kit::size(px(width), px(700.)));
        for _ in 0..3 {
            self.draw(cx);
        }
    }

    fn draw(&self, cx: &mut TestAppContext) {
        cx.run_until_parked();
        let language = self.language;
        cx.update_window(self.other, |_, w, cx| inser_core::i18n::with_language(language, || w.render_frame(cx))).unwrap();
        cx.run_until_parked();
    }

    fn title(&self, cx: &mut TestAppContext) -> String {
        cx.update(|cx| inser_ui::commands::Commands::all(cx).iter().find(|c| c.id == Self::ID).expect("commande").title.to_string())
    }

    fn open(&self, cx: &mut TestAppContext, text: &'static str) {
        let language = self.language;
        cx.update_window(self.other, |_, w, cx| {
            inser_core::i18n::with_language(language, || {
                w.click("composer-field", cx);
                inser_workbench::palette::open(text, w, cx);
            })
        })
        .unwrap();
        self.draw(cx);
    }

    // La revue plein cadre retire réellement le fil et sa commande. Le premier arrêt de la barre
    // reste rendu, ce qui garde la même origine pour juger les autres commandes.
    fn open_from_review(&self, cx: &mut TestAppContext, text: &'static str) {
        self.resize(cx, 2400.);
        cx.update_window(self.other, |_, w, cx| w.click("agents-window-context", cx)).unwrap();
        self.draw(cx);
        cx.update_window(self.other, |_, w, cx| {
            w.blur(cx);
            w.focus_next(cx);
            w.render_frame(cx);
            assert!(w.focused(cx).is_some_and(|f| f.is_rendered(w)));
            inser_core::i18n::with_language(self.language, || inser_workbench::palette::open(text, w, cx))
        }).unwrap();
        self.draw(cx);
    }

    fn rows(&self, cx: &mut TestAppContext) -> Vec<(String, bool)> {
        self.draw(cx);
        cx.update_window(self.other, |_, w, _| {
            (0..12u64)
                .map_while(|i| w.try_find(ElementId::NamedInteger("palette-row".into(), i)))
                .map(|row| (row.label().unwrap_or_default().to_owned(), row.selected() == Some(true)))
                .collect()
        })
        .unwrap()
    }

    fn selected(&self, cx: &mut TestAppContext) -> Option<String> {
        self.rows(cx).into_iter().find(|(_, selected)| *selected).map(|(label, _)| label)
    }

    fn press(&self, cx: &mut TestAppContext, key: &str) {
        cx.update_window(self.other, |_, w, cx| w.press(key, cx)).unwrap();
        self.draw(cx);
    }

    /// Flèche bas jusqu'à `label` (au plus douze pas).
    fn choose(&self, cx: &mut TestAppContext, label: &str) {
        for _ in 0..12 {
            if self.selected(cx).as_deref() == Some(label) {
                return;
            }
            self.press(cx, "down");
        }
        panic!("{label} jamais sélectionnée : {:?}", self.rows(cx));
    }

    /// La fiche de la fenêtre détachée est rendue.
    fn card(&self, cx: &mut TestAppContext) -> bool {
        self.draw(cx);
        cx.update_window(self.other, |_, w, _| w.try_find(crate::session_panel::SESSION_PANEL_ID).is_some()).unwrap()
    }
}

/// SP-A03 · Point 2. La liste de la palette change sous l'utilisateur (la fenêtre franchit le
/// seuil de la revue plein cadre) : la commande choisie reste choisie, par identifiant, même si sa place
/// change. Si c'est elle qui disparaît, Entrée n'exécute rien (la palette reste ouverte, aucune
/// autre commande ne part) jusqu'à un nouveau choix. Doubles : harness simulé, plateforme GPUI
/// de test.
fn sp_a03_palette_keeps_its_choice(cx: &mut TestAppContext, language: inser_core::i18n::Language, query: &'static str) {
    let (app, palette) = DetachedPalette::new(cx, language);
    let title = palette.title(cx);
    assert!(palette.card(cx), "la fiche détachée est dans sa colonne");
    palette.open_from_review(cx, query);
    let rows = palette.rows(cx);
    let at = rows.iter().position(|(label, _)| *label == title).unwrap_or_else(|| panic!("{title} proposée : {rows:?}"));
    let next = rows.get(at + 1).map(|(label, _)| label.clone()).unwrap_or_else(|| panic!("une commande suit {title} : {rows:?}"));
    // Une commande placée après celle de la fiche est choisie ; la fiche perd sa colonne.
    palette.choose(cx, &next);
    palette.resize(cx, 680.);
    let rows = palette.rows(cx);
    assert!(rows.iter().all(|(label, _)| *label != title), "commande de la fiche retirée : {rows:?}");
    assert_eq!(palette.selected(cx).as_deref(), Some(next.as_str()), "le choix est gardé par identifiant : {rows:?}");
    palette.resize(cx, 2400.);
    assert_eq!(palette.selected(cx).as_deref(), Some(next.as_str()), "le retour de la commande ne déplace pas le choix");
    // La commande de la fiche est choisie, puis disparaît : Entrée ne fait rien.
    palette.press(cx, "up");
    assert_eq!(palette.selected(cx).as_deref(), Some(title.as_str()));
    palette.resize(cx, 680.);
    let rows = palette.rows(cx);
    assert!(!rows.is_empty() && rows.iter().all(|(label, selected)| *label != title && !selected), "aucune commande choisie : {rows:?}");
    palette.press(cx, "enter");
    assert_eq!(palette.rows(cx), rows, "Entrée sans choix : la palette reste ouverte, rien ne part");
    palette.resize(cx, 2400.);
    assert!(palette.card(cx), "la fiche n'a pas été basculée");
    let rows = palette.rows(cx);
    assert!(rows.iter().all(|(_, selected)| !selected), "le retour de la commande ne refait pas un choix : {rows:?}");
    palette.press(cx, "enter");
    assert!(!palette.rows(cx).is_empty() && palette.card(cx), "toujours rien sans nouveau choix");
    // Un nouveau choix de l'utilisateur rend Entrée à nouveau active.
    palette.choose(cx, &title);
    palette.press(cx, "enter");
    assert!(palette.rows(cx).is_empty(), "la palette se ferme sur la commande choisie");
    assert!(!palette.card(cx), "la commande choisie a basculé la fiche de cette fenêtre");
    assert!(app.mock.calls_to("harness_send").is_empty());
}

#[gpui_kit::test]
fn sp_a03_palette_keeps_its_choice_by_id_in_english(cx: &mut TestAppContext) {
    sp_a03_palette_keeps_its_choice(cx, inser_core::i18n::Language::English, "> agents: toggle");
}

#[gpui_kit::test]
fn sp_a03_palette_keeps_its_choice_by_id_in_french(cx: &mut TestAppContext) {
    sp_a03_palette_keeps_its_choice(cx, inser_core::i18n::Language::French, "> agents : afficher");
}

/// SP-A03 · Point 3. La fenêtre principale passe en mode Editor : la palette de la fenêtre
/// détachée, dont la colonne tient, propose toujours la commande de sa fiche, et l'exécute dans
/// cette fenêtre même sans colonne.
fn sp_a03_detached_palette_ignores_the_main_window_mode(cx: &mut TestAppContext, language: inser_core::i18n::Language, query: &'static str) {
    let (_app, palette) = DetachedPalette::new(cx, language);
    let title = palette.title(cx);
    cx.update(|cx| inser_ui::mode::AppMode::set_agents(cx, false));
    assert!(palette.card(cx), "fiche détachée dans sa colonne, fenêtre principale en Editor");
    palette.open(cx, query);
    let rows = palette.rows(cx);
    assert!(rows.iter().any(|(label, _)| *label == title), "commande proposée malgré le mode Editor : {rows:?}");
    palette.choose(cx, &title);
    palette.press(cx, "enter");
    assert!(palette.rows(cx).is_empty() && !palette.card(cx), "la commande bascule la fiche de la fenêtre détachée");
    palette.resize(cx, palette.fits - 1.);
    palette.open(cx, query);
    let rows = palette.rows(cx);
    assert!(rows.iter().any(|(label, _)| *label == title), "sans colonne : {rows:?}");
    palette.choose(cx, &title);
    palette.press(cx, "enter");
    assert!(palette.rows(cx).is_empty() && palette.card(cx), "la sélection explicite ouvre la fiche flottante");
    // Ouvrir la palette depuis la fiche, sans clic extérieur qui la fermerait déjà.
    cx.update_window(palette.other, |_, w, cx| {
        inser_core::i18n::with_language(language, || inser_workbench::palette::open(query, w, cx))
    }).unwrap();
    palette.draw(cx);
    assert!(palette.card(cx));
    palette.choose(cx, &title);
    palette.press(cx, "enter");
    assert!(palette.rows(cx).is_empty() && !palette.card(cx), "la même commande la referme");
    palette.open(cx, query);
    palette.choose(cx, &title);
    palette.press(cx, "enter");
    assert!(palette.card(cx));
    palette.press(cx, "escape");
    assert!(!palette.card(cx));
}

#[gpui_kit::test]
fn sp_a03_detached_palette_ignores_the_main_window_mode_in_english(cx: &mut TestAppContext) {
    sp_a03_detached_palette_ignores_the_main_window_mode(cx, inser_core::i18n::Language::English, "> agents: toggle");
}

#[gpui_kit::test]
fn sp_a03_detached_palette_ignores_the_main_window_mode_in_french(cx: &mut TestAppContext) {
    sp_a03_detached_palette_ignores_the_main_window_mode(cx, inser_core::i18n::Language::French, "> agents : afficher");
}

impl DetachedPalette {
    /// Une saisie dans le champ de la palette.
    fn type_text(&self, cx: &mut TestAppContext, text: &str) {
        let language = self.language;
        cx.update_window(self.other, |_, w, cx| inser_core::i18n::with_language(language, || w.input(text, cx))).unwrap();
        self.draw(cx);
    }

    /// La note de la palette (liste vide, chargement…), lue sur l'image dessinée.
    fn note(&self, cx: &mut TestAppContext) -> Option<String> {
        self.draw(cx);
        cx.update_window(self.other, |_, w, _| w.try_find("palette-note").and_then(|n| n.label().map(str::to_owned))).unwrap()
    }
}

/// SP-A04 · Point 1. La commande choisie disparaît et la liste passe par vide (la seule
/// commande retenue par la saisie est celle de la fiche, dont le fil est masqué) : à son retour,
/// rien n'est choisi et Entrée n'exécute rien. Une nouvelle saisie choisit de nouveau la
/// première ligne. Doubles : harness simulé, plateforme GPUI de test.
fn sp_a04_palette_choice_does_not_survive_an_empty_list(cx: &mut TestAppContext, language: inser_core::i18n::Language, query: &'static str, empty: &str) {
    let (app, palette) = DetachedPalette::new(cx, language);
    let title = palette.title(cx);
    palette.open_from_review(cx, query);
    assert_eq!(palette.rows(cx), vec![(title.clone(), true)], "la saisie ne retient que la commande de la fiche, choisie");
    palette.resize(cx, 680.);
    assert!(palette.rows(cx).is_empty(), "la liste passe par vide");
    assert_eq!(palette.note(cx).as_deref(), Some(empty));
    palette.resize(cx, 2400.);
    assert_eq!(palette.rows(cx), vec![(title.clone(), false)], "la commande revenue n'est pas rechoisie");
    palette.press(cx, "enter");
    assert!(!palette.rows(cx).is_empty() && palette.card(cx), "Entrée sans choix : rien ne part");
    // Une nouvelle saisie choisit la première ligne ; Entrée l'exécute.
    palette.type_text(cx, " ");
    assert_eq!(palette.rows(cx), vec![(title.clone(), true)], "nouvelle saisie : première ligne choisie");
    palette.press(cx, "enter");
    assert!(palette.rows(cx).is_empty() && !palette.card(cx), "la commande choisie bascule la fiche");
    assert!(app.mock.calls_to("harness_send").is_empty());
}

#[gpui_kit::test]
fn sp_a04_palette_choice_does_not_survive_an_empty_list_in_english(cx: &mut TestAppContext) {
    sp_a04_palette_choice_does_not_survive_an_empty_list(cx, inser_core::i18n::Language::English, "> toggle session panel", "No matching commands.");
}

#[gpui_kit::test]
fn sp_a04_palette_choice_does_not_survive_an_empty_list_in_french(cx: &mut TestAppContext) {
    sp_a04_palette_choice_does_not_survive_an_empty_list(cx, inser_core::i18n::Language::French, "> masquer le panneau de la session", "Aucune commande correspondante.");
}

/// SP-A04 · Point 1, ouverture rapide (mode fichiers) : même règle. Le fichier choisi le reste
/// quand l'index notifie, même à une autre place, et quand la fenêtre change de taille ; s'il
/// disparaît, rien n'est choisi et Entrée n'ouvre rien, même après une liste vide et le retour
/// du fichier. Une nouvelle saisie choisit la première ligne. Index de fichiers injecté (aucune
/// lecture du disque), dossier monté simulé.
fn sp_a04_quick_open_follows_the_chosen_file(cx: &mut TestAppContext, language: inser_core::i18n::Language, empty: &str) {
    use inser_ui::workspace::{FileKey, Folder, FolderStatus, WorkspaceHandle};
    use inser_workbench::palette::file_index::{FileIndexHandle, FileList};
    const FOLDER: u64 = 7;
    let (_app, palette) = DetachedPalette::new(cx, language);
    let index = cx.update(|cx| {
        if !cx.has_global::<WorkspaceHandle>() {
            WorkspaceHandle::init(cx);
        }
        WorkspaceHandle::get(cx).update(cx, |ws, cx| {
            ws.folders.push(Folder {
                id: FOLDER,
                root: FileKey { machine: "local".into(), path: "/synthetique/app".into() },
                name: "app".into(),
                status: FolderStatus::Mounted,
                remote: None,
                error: None,
            });
            cx.notify();
        });
        FileIndexHandle::get(cx)
    });
    // L'index notifie dans la langue du banc : la palette y relit sa liste et sa note.
    let list = |cx: &mut TestAppContext, files: &[&str]| {
        inser_core::i18n::with_language(language, || {
            index.update(cx, |i, cx| {
                i.set_watched(FOLDER, true);
                let files = files.iter().map(|f| (*f).to_owned()).collect();
                i.slots.get_mut(&FOLDER).unwrap().index = Some(std::rc::Rc::new(FileList { folder_id: FOLDER, machine: "local".into(), root: "/synthetique/app".into(), files, truncated: false }));
                cx.notify();
            })
        });
        palette.draw(cx);
    };
    let chosen = |cx: &mut TestAppContext| palette.selected(cx);
    list(cx, &["a.rs", "b.rs", "c.rs"]);
    palette.open(cx, "");
    assert_eq!(chosen(cx).as_deref(), Some("a.rs"), "l'ouverture choisit la première ligne");
    palette.press(cx, "down");
    assert_eq!(chosen(cx).as_deref(), Some("b.rs"));
    list(cx, &["a.rs", "b.rs", "c.rs"]);
    assert_eq!(chosen(cx).as_deref(), Some("b.rs"), "l'index notifie : le choix reste");
    list(cx, &["a.rs", "a0.rs", "b.rs", "c.rs"]);
    assert_eq!(chosen(cx).as_deref(), Some("b.rs"), "à sa nouvelle place");
    palette.resize(cx, palette.fits - 1.);
    assert_eq!(chosen(cx).as_deref(), Some("b.rs"), "la fenêtre change de taille : le choix reste");
    palette.resize(cx, palette.fits);
    assert_eq!(chosen(cx).as_deref(), Some("b.rs"));
    // Le fichier choisi disparaît.
    list(cx, &["a.rs", "a0.rs", "c.rs"]);
    let rows = palette.rows(cx);
    assert!(!rows.is_empty() && rows.iter().all(|(_, selected)| !selected), "rien n'est choisi : {rows:?}");
    palette.press(cx, "enter");
    assert_eq!(palette.rows(cx), rows, "Entrée sans choix : rien ne s'ouvre, la palette reste");
    list(cx, &[]);
    assert!(palette.rows(cx).is_empty());
    assert_eq!(palette.note(cx).as_deref(), Some(empty));
    list(cx, &["a.rs", "b.rs", "c.rs"]);
    let rows = palette.rows(cx);
    assert!(rows.len() == 3 && rows.iter().all(|(_, selected)| !selected), "après la liste vide, toujours rien de choisi : {rows:?}");
    palette.press(cx, "enter");
    assert_eq!(palette.rows(cx), rows, "toujours rien sans nouveau choix");
    palette.type_text(cx, "c");
    assert_eq!(chosen(cx).as_deref(), Some("c.rs"), "nouvelle saisie : première ligne choisie");
}

#[gpui_kit::test]
fn sp_a04_quick_open_follows_the_chosen_file_in_english(cx: &mut TestAppContext) {
    sp_a04_quick_open_follows_the_chosen_file(cx, inser_core::i18n::Language::English, "This folder is empty.");
}

#[gpui_kit::test]
fn sp_a04_quick_open_follows_the_chosen_file_in_french(cx: &mut TestAppContext) {
    sp_a04_quick_open_follows_the_chosen_file(cx, inser_core::i18n::Language::French, "Ce dossier ne contient aucun fichier.");
}

/// UIX-A01 · Point 2 (recette RCSP, défaut 3). La vraie palette est ouverte depuis le champ
/// d'adresse de la fiche détachée, puis la fenêtre rétrécit sous le seuil de la colonne : le
/// champ n'est plus rendu. Les commandes se jugent alors depuis l'endroit où ira le clavier à la
/// fermeture, le compositeur : les deux commandes restent proposées. Entrée
/// n'exécute que la commande choisie, et le clavier arrive au compositeur. Doubles : harness
/// simulé, plateforme GPUI de test ; aucune forge.
fn uix_a01_palette_from_a_hidden_field(cx: &mut TestAppContext, language: inser_core::i18n::Language, query: &'static str) {
    let (app, palette) = DetachedPalette::new(cx, language);
    let card = palette.title(cx);
    let context = cx.update(|cx| inser_ui::commands::Commands::all(cx).iter().find(|c| c.id == "agents.toggleContext").expect("commande").title.to_string());
    assert!(palette.card(cx), "la fiche détachée est dans sa colonne");
    let shown = |cx: &mut TestAppContext, id: &str| {
        palette.draw(cx);
        cx.update_window(palette.other, |_, w, _| w.try_find(ElementId::Name(id.to_owned().into())).is_some()).unwrap()
    };
    let in_composer = |cx: &mut TestAppContext| {
        palette.draw(cx);
        cx.update_window(palette.other, |_, w, cx| {
            let thread = registry(cx).unwrap().read(cx).readers[SECOND].view.upgrade().unwrap();
            let field = thread.read(cx).composer().clone();
            gpui_kit::Focusable::focus_handle(&field, cx).is_focused(w) && w.focused(cx).is_some_and(|f| f.is_rendered(w))
        })
        .unwrap()
    };
    cx.update(|cx| crate::session_panel::show_section(inser_agents::review::panel::Section::Actions, cx));
    cx.update_window(palette.other, |_, w, cx| {
        w.render_frame(cx);
        w.click("agents-sp-server-manual-add", cx);
    })
    .unwrap();
    assert!(shown(cx, "agents-sp-server-manual-submit"), "le champ d'adresse est ouvert");
    assert!(!in_composer(cx), "le champ d'adresse tient le clavier");
    cx.update_window(palette.other, |_, w, cx| inser_core::i18n::with_language(language, || inser_workbench::palette::open(query, w, cx))).unwrap();
    let rows = palette.rows(cx);
    assert!(rows.iter().any(|(l, _)| *l == context) && rows.iter().any(|(l, _)| *l == card), "avec la place, les deux commandes : {rows:?}");
    palette.choose(cx, &card);
    palette.resize(cx, palette.fits - 1.);
    assert!(!palette.card(cx) && !shown(cx, "agents-sp-server-manual-submit"), "ni fiche ni champ rendus");
    let rows = palette.rows(cx);
    assert!(rows.iter().any(|(l, _)| *l == context), "les commandes de session restent : {rows:?}");
    assert_eq!(palette.selected(cx).as_deref(), Some(card.as_str()), "la commande de fiche reste choisie");
    palette.resize(cx, palette.fits);
    assert_eq!(palette.selected(cx).as_deref(), Some(card.as_str()));
    palette.choose(cx, &context);
    palette.resize(cx, palette.fits - 1.);
    assert_eq!(palette.selected(cx).as_deref(), Some(context.as_str()));
    let closed = shown(cx, "agents-window-context");
    palette.press(cx, "enter");
    assert!(palette.rows(cx).is_empty(), "la palette se ferme sur la commande choisie");
    assert_eq!(shown(cx, "agents-window-context-open"), closed, "le panneau de contexte a basculé, une fois");
    assert!(in_composer(cx), "le clavier arrive au compositeur visible");
    assert!(!palette.card(cx), "la fiche n'a pas été basculée");
    assert!(app.mock.calls_to("harness_send").is_empty(), "rien n'est envoyé");
}

#[gpui_kit::test]
fn uix_a01_palette_from_a_hidden_field_in_english(cx: &mut TestAppContext) {
    uix_a01_palette_from_a_hidden_field(cx, inser_core::i18n::Language::English, "> agents: toggle");
}

#[gpui_kit::test]
fn uix_a01_palette_from_a_hidden_field_in_french(cx: &mut TestAppContext) {
    uix_a01_palette_from_a_hidden_field(cx, inser_core::i18n::Language::French, "> agents : afficher");
}

#[gpui_kit::test]
fn flo_a06_aller_retour_entre_onglets_et_retour_en_principale(cx: &mut TestAppContext) {
    use crate::view::panel_tests::{RUNNING, menu_visible, sans_arret};
    let app = Fixture::new(cx, 720., 480.);
    app.store.update(cx, |s, cx| s.open_session(RUNNING, false, cx));
    app.settle(cx);
    app.type_draft(cx, RUNNING);
    cx.update_window(app.window, |_, w, cx| move_to_new_window(FIRST, w, cx)).unwrap();
    cx.run_until_parked();
    let (other, _) = detached(cx, FIRST);
    cx.update(|cx| join(RUNNING, other, None, cx));
    cx.run_until_parked();
    session_open(cx, other, RUNNING);
    cx.update_window(other, |_, w, cx| w.click("composer-mode", cx)).unwrap();
    assert!(menu_visible(other, cx));
    cx.update_window(other, |_, w, cx| w.dispatch_action(Box::new(inser_ui::actions::NextTab), cx)).unwrap();
    cx.run_until_parked();
    session_open(cx, other, FIRST);
    assert!(!menu_visible(other, cx));
    cx.update_window(other, |_, w, cx| w.click(format!("agents-window-tab-{RUNNING}"), cx)).unwrap();
    cx.run_until_parked();
    session_open(cx, other, RUNNING);
    assert!(!menu_visible(other, cx));
    cx.update_window(other, |_, w, cx| w.click("composer-mode", cx)).unwrap();
    assert!(menu_visible(other, cx));
    cx.update_window(other, |_, w, cx| move_to_main_window(RUNNING, w, cx)).unwrap();
    app.settle(cx);
    session_open(cx, app.window, RUNNING);
    assert!(!menu_visible(app.window, cx));
    sans_arret(&app, cx);
    app.check_draft(cx, RUNNING);
}

#[derive(Clone, Copy, PartialEq)]
enum Retour {
    AutreOnglet,
    MemeSession,
    Compositeur,
}

fn approbation_detachee(cx: &mut TestAppContext, template: inser_ui::tokens::Template, retour: Retour) {
    use crate::view::panel_tests::{RUNNING, sans_arret, touche, tour_actif};
    let app = tour_actif(cx);
    cx.update(|cx| inser_ui::appearance::set(cx, |a| a.template = template));
    app.type_draft(cx, RUNNING);
    cx.update_window(app.window, |_, w, cx| move_to_new_window(FIRST, w, cx)).unwrap();
    cx.run_until_parked();
    let (other, _) = detached(cx, FIRST);
    cx.update(|cx| join(RUNNING, other, None, cx));
    cx.run_until_parked();
    app.demande_en_attente(cx);
    session_open(cx, other, RUNNING);
    cx.update_window(other, |_, w, cx| {
        w.click("approval-more-trigger", cx);
        assert!(w.find(("approval-more", 0usize)).visible());
    }).unwrap();
    if retour == Retour::Compositeur {
        use inser_agents::thread::nav::ThreadNav;
        cx.update_window(other, |_, w, cx| {
            let from = w.focused(cx).unwrap();
            ThreadNav::global(cx).update(cx, |nav, cx| nav.request_composer(RUNNING, from, cx));
        }).unwrap();
        cx.run_until_parked();
    }
    if retour == Retour::AutreOnglet {
        cx.update_window(other, |_, w, cx| w.dispatch_action(Box::new(inser_ui::actions::NextTab), cx)).unwrap();
        cx.run_until_parked();
        session_open(cx, other, FIRST);
    }
    cx.update_window(app.window, |_, w, cx| w.click(format!("agents-session-card-{RUNNING}"), cx)).unwrap();
    app.settle(cx);
    session_open(cx, other, RUNNING);
    let ouvert = cx.update_window(other, |_, w, _| w.try_find(("approval-more", 0usize)).is_some_and(|r| r.visible())).unwrap();
    if retour == Retour::Compositeur {
        cx.update_window(other, |_, w, _| assert!(w.context_stack().iter().any(|c| c.contains("AgentsComposer")))).unwrap();
    }
    if ouvert {
        touche(other, cx, "escape");
    }
    sans_arret(&app, cx);
    assert_eq!(ouvert, retour != Retour::AutreOnglet);
    cx.update_window(other, |_, w, _| {
        assert!(w.try_find(("approval-more", 0usize)).is_none());
        assert!(w.find("approval-more-trigger").visible());
    }).unwrap();
    assert!(app.mock.calls_to("harness_answer").is_empty());
    app.check_draft(cx, RUNNING);
}

#[gpui_kit::test]
fn flo_a07_approbation_aller_retour_studio_fr(cx: &mut TestAppContext) {
    use inser_core::i18n::{Language, with_language};
    with_language(Language::French, || approbation_detachee(cx, inser_ui::tokens::Template::Studio, Retour::AutreOnglet));
}

#[gpui_kit::test]
fn flo_a07_approbation_meme_session_classique_en(cx: &mut TestAppContext) {
    use inser_core::i18n::{Language, with_language};
    with_language(Language::English, || approbation_detachee(cx, inser_ui::tokens::Template::Classic, Retour::MemeSession));
}

#[gpui_kit::test]
fn flo_a07_approbation_retour_compositeur_classique_fr(cx: &mut TestAppContext) {
    use inser_core::i18n::{Language, with_language};
    with_language(Language::French, || approbation_detachee(cx, inser_ui::tokens::Template::Classic, Retour::Compositeur));
}

enum ParcoursPile {
    Changement,
    Reactivation { recherche: bool },
    Transfert,
}

fn pile_detachee(cx: &mut TestAppContext, template: inser_ui::tokens::Template, parcours: ParcoursPile) {
    use crate::session_panel::{SESSION_PANEL_ID, SessionPanelView, pr_stack::{StackCards, StackUiAction, assert_stack_released, link_stack}};
    use crate::view::panel_tests::{RUNNING, sans_arret, touche, tour_actif};
    use inser_core::session_panel::pr_stack::double::{Effects, StackDouble};
    use std::{cell::RefCell, rc::Rc, sync::Arc};

    let app = tour_actif(cx);
    let forge = StackDouble::three("acme", "app", "synth-user", [1, 2, 3]);
    cx.update(|cx| {
        inser_ui::appearance::set(cx, |a| a.template = template);
        SessionPanelView::offline_forge(cx);
        cx.default_global::<StackCards>().forge = Some(Arc::new(forge.clone()));
    });
    app.store.update(cx, |s, cx| {
        s.tasks.get_mut(FIRST).unwrap().state = inser_agents::harness::TaskState::Running;
        cx.notify();
    });
    app.type_draft(cx, RUNNING);
    let created: Rc<RefCell<Option<Entity<SessionPanelView>>>> = Rc::default();
    let _observe = cx.update(|cx| {
        let created = created.clone();
        cx.observe_new::<SessionPanelView>(move |_, _, cx| *created.borrow_mut() = Some(cx.entity()))
    });
    cx.update_window(app.window, |_, w, cx| move_to_new_window(FIRST, w, cx)).unwrap();
    cx.run_until_parked();
    let view = created.borrow_mut().take().expect("fiche détachée");
    let (other, _) = detached(cx, FIRST);
    cx.update(|cx| join(RUNNING, other, None, cx));
    let resize = |cx: &mut TestAppContext, width| {
        cx.simulate_window_resize(other, gpui_kit::size(px(width), px(1000.)));
        cx.run_until_parked();
        session_open(cx, other, RUNNING);
    };
    resize(cx, 720.);
    // Assez haute pour que toutes les sessions tiennent au-dessus du pied de la barre latérale.
    cx.simulate_window_resize(app.window, gpui_kit::size(px(720.), px(640.)));
    app.settle(cx);
    let select = |cx: &mut TestAppContext, id: &str| {
        cx.update_window(app.window, |_, w, cx| w.click(format!("agents-session-card-{id}"), cx)).unwrap();
        app.settle(cx);
        session_open(cx, other, id);
    };
    let stack = "agents-sp-stack-0-title";
    let open = |cx: &mut TestAppContext, other, view: &Entity<SessionPanelView>| {
        touche(other, cx, "ctrl-shift-b");
        cx.update_window(other, |_, w, _| assert!(w.try_find(SESSION_PANEL_ID).is_some(), "ouverture de la fiche")).unwrap();
        let active = link_stack(cx, view, &forge);
        cx.run_until_parked();
        cx.update_window(other, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find(stack).is_none());
            w.click("agents-sp-stack-0-open", cx);
        }).unwrap();
        cx.run_until_parked();
        cx.update_window(other, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.find(stack).visible());
            assert!(view.update(cx, |v, cx| v.pr_stack_surface_holds_focus(w, cx)));
        }).unwrap();
        active
    };
    let search = |cx: &mut TestAppContext| {
        session_open(cx, other, FIRST);
        touche(other, cx, "ctrl-f");
        cx.update_window(other, |_, w, _| {
            assert!(w.try_find(stack).is_none());
            assert!(w.find("find-bar").visible());
        }).unwrap();
        touche(other, cx, "escape");
        sans_arret(&app, cx);
        cx.read(|cx| assert!(app.store.read(cx).can_stop_turn(FIRST)));
        cx.update_window(other, |_, w, _| assert!(w.try_find("find-bar").is_none(), "premier Échap dans B")).unwrap();
        assert_stack_released(cx, &view);
    };
    if let ParcoursPile::Reactivation { recherche: true } = parcours {
        touche(other, cx, "ctrl-f");
    }
    let active = open(cx, other, &view);
    match parcours {
        ParcoursPile::Changement => {
            let (key, step, _) = view.update(cx, |v, cx| v.pr_stack_lines(0, &active, cx).unwrap());
            select(cx, FIRST);
            search(cx);
            select(cx, RUNNING);
            cx.update_window(other, |_, w, _| assert!(w.try_find(stack).is_none())).unwrap();
            open(cx, other, &view);
            // Même PR, même étape, mais le rappel du premier dialogue appartient à l'ancienne carte.
            view.update(cx, |v, cx| v.pr_stack_action(&key, step, StackUiAction::Close, cx));
            session_open(cx, other, RUNNING);
            cx.update_window(other, |_, w, _| assert!(w.try_find(stack).is_some(), "fermeture périmée")).unwrap();
            touche(other, cx, "escape");
            cx.update_window(other, |_, w, _| {
                assert!(w.try_find(stack).is_none());
                assert!(w.find(SESSION_PANEL_ID).visible());
            }).unwrap();
        }
        ParcoursPile::Reactivation { recherche } => {
            resize(cx, 1400.);
            select(cx, RUNNING);
            let held = cx.update_window(other, |_, w, cx| {
                assert!(w.find(stack).visible());
                assert_eq!(w.try_find("find-bar").is_some_and(|b| b.visible()), recherche);
                view.update(cx, |v, cx| v.pr_stack_surface_holds_focus(w, cx))
            }).unwrap();
            touche(other, cx, "escape");
            sans_arret(&app, cx);
            cx.update_window(other, |_, w, _| {
                assert!(w.try_find(stack).is_none(), "Échap quitte la pile en premier");
                assert_eq!(w.try_find("find-bar").is_some_and(|b| b.visible()), recherche);
                assert!(w.find(SESSION_PANEL_ID).visible());
            }).unwrap();
            assert!(held, "la pile garde le clavier");
        }
        ParcoursPile::Transfert => {
            // La même PR dans une autre fenêtre reste consultable quand A quitte B.
            app.store.update(cx, |s, cx| s.open_session(SECOND, false, cx));
            cx.simulate_window_resize(app.window, gpui_kit::size(px(720.), px(1000.)));
            app.settle(cx);
            session_open(cx, app.window, SECOND);
            cx.update_window(app.window, |_, w, cx| w.click("composer-field", cx)).unwrap();
            let main = cx.read(|cx| app.panel(cx));
            open(cx, app.window, &main);
            cx.update_window(other, |_, w, cx| move_to_new_window(RUNNING, w, cx)).unwrap();
            cx.run_until_parked();
            let (target, _) = detached(cx, RUNNING);
            assert_ne!(target, other);
            session_open(cx, target, RUNNING);
            cx.update_window(target, |_, w, _| assert!(w.try_find(stack).is_none())).unwrap();
            search(cx);
            cx.update_window(app.window, |_, w, cx| {
                w.render_frame(cx);
                assert!(w.find(stack).visible());
                assert!(main.update(cx, |v, cx| v.pr_stack_surface_holds_focus(w, cx)));
            }).unwrap();
            touche(app.window, cx, "escape");
            cx.update_window(app.window, |_, w, _| assert!(w.try_find(stack).is_none())).unwrap();
        }
    }
    sans_arret(&app, cx);
    app.check_draft(cx, RUNNING);
    let reads = if matches!(parcours, ParcoursPile::Reactivation { .. }) { 1 } else { 2 };
    assert_eq!(forge.effects(), Effects { reads, ..Default::default() });
}

#[gpui_kit::test]
fn flo_a08_pile_changement_onglet_studio_fr(cx: &mut TestAppContext) {
    use inser_core::i18n::{Language, with_language};
    with_language(Language::French, || pile_detachee(cx, inser_ui::tokens::Template::Studio, ParcoursPile::Changement));
}

#[gpui_kit::test]
fn flo_a08_pile_reactivation_colonne_classique_en(cx: &mut TestAppContext) {
    use inser_core::i18n::{Language, with_language};
    with_language(Language::English, || pile_detachee(cx, inser_ui::tokens::Template::Classic, ParcoursPile::Reactivation { recherche: true }));
}

#[gpui_kit::test]
fn flo_a08_pile_transfert_classique_fr(cx: &mut TestAppContext) {
    use inser_core::i18n::{Language, with_language};
    with_language(Language::French, || pile_detachee(cx, inser_ui::tokens::Template::Classic, ParcoursPile::Transfert));
}

#[gpui_kit::test]
fn flo_a08_pile_reactivation_sans_recherche_studio_en(cx: &mut TestAppContext) {
    use inser_core::i18n::{Language, with_language};
    with_language(Language::English, || pile_detachee(cx, inser_ui::tokens::Template::Studio, ParcoursPile::Reactivation { recherche: false }));
}
