//! Défilement de la liste virtualisée, avec ou sans lignes encore non mesurées.

use super::*;
use gpui_kit::{AnyWindowHandle, ScrollDelta, TestAppContext, WindowBounds, WindowOptions, size, test::TestWindowExt as _};
use inser_agents::harness::{Block, Entry, Role};
use inser_agents::store::Delta;

fn timeline(cx: &mut TestAppContext, delta: &str) -> (AnyWindowHandle, Entity<AgentsStore>, Entity<Timeline>) {
    let setup = cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        crate::init(cx);
        let store = cx.new(|_| {
            let mut s = AgentsStore::empty();
            s.tasks.insert("a".into(), serde_json::from_value(serde_json::json!({
                "taskId": "a", "repo": "/r", "engine": "codex", "state": "running"
            })).unwrap());
            let log = s.logs.entry("a".into()).or_default();
            log.loaded = true;
            log.entries = (1..=79).map(|seq| {
                let role = if seq % 2 == 1 { Role::User } else { Role::Assistant };
                let text = if seq == 1 || seq == 41 { "Constellation" } else { "Message" };
                Entry { v: 1, seq, ts_ms: seq, turn: Some((seq + 1) / 2), role, message: None, content: vec![Block::text(text)], origin: None }
            }).collect();
            log.delta = Some(Delta { kind: DeltaKind::Text, text: delta.into() });
            s
        });
        AgentsStore::set_global(cx, store.clone());
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(720.), px(320.)) })),
            ..Default::default()
        };
        let (window, timeline) = gpui_kit::open_window(options, cx, |w, cx| cx.new(|cx| Timeline::new("a", w, cx))).unwrap();
        (window, store, timeline)
    });
    cx.run_until_parked();
    setup
}

fn append_delta(store: &Entity<AgentsStore>, cx: &mut TestAppContext) {
    store.update(cx, |s, cx| {
        s.logs.get_mut("a").unwrap().delta.as_mut().unwrap().text.push_str("\nSuite");
        cx.notify();
    });
    cx.run_until_parked();
}

fn transferer(cx: &mut TestAppContext, position: ReadingPosition) -> (AnyWindowHandle, Entity<Timeline>) {
    let restored = cx.update(|cx| {
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(480.), px(240.)) })),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, |w, cx| {
            let view = cx.new(|cx| Timeline::new("a", w, cx));
            view.update(cx, |t, cx| t.restore(position, cx));
            view
        }).unwrap()
    });
    cx.run_until_parked();
    restored
}

#[gpui_kit::test]
fn transfert_retrouve_le_message_et_le_tour_deplie_apres_chargement_du_passe(cx: &mut TestAppContext) {
    let (window, store, view) = timeline(cx, "Début");
    let older = store.update(cx, |s, cx| {
        let entries = &mut s.logs.get_mut("a").unwrap().entries;
        entries[77].content.insert(0, Block::Reasoning { text: "Étape intermédiaire".into() });
        cx.notify();
        entries.drain(..4).collect::<Vec<_>>()
    });
    cx.run_until_parked();
    let fold = view.update(cx, |t, cx| {
        let id = t.items.iter().find_map(|item| match item {
            Item::Row { row: DisplayRow::Fold(fold), .. } => Some(fold.id.clone()),
            _ => None,
        }).unwrap();
        t.toggle(&id, cx);
        id
    });
    let (position, before, key) = cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.scroll("thread-timeline", ScrollDelta::Pixels(point(px(0.), px(493.))), cx);
        w.render_frame(cx);
        let t = view.read(cx);
        let before = t.list.logical_scroll_top();
        assert!(!t.list.is_following_tail(), "{before:?}");
        assert!(before.offset_in_item > px(0.), "{before:?}");
        let Item::Row { row, .. } = &t.items[before.item_ix] else { panic!("message attendu") };
        (t.position(), before, row.id().to_owned())
    }).unwrap();
    // Deux anciens tours arrivent entre la capture et la première image de la nouvelle liste.
    store.update(cx, |s, cx| {
        s.logs.get_mut("a").unwrap().entries.splice(..0, older);
        cx.notify();
    });
    let (other, restored) = transferer(cx, position);
    for delta in [false, true] {
        if delta {
            append_delta(&store, cx);
        }
        cx.update_window(other, |_, w, cx| {
            w.render_frame(cx);
            let t = restored.read(cx);
            let after = t.list.logical_scroll_top();
            assert_eq!(after.item_ix, before.item_ix + 4);
            assert_eq!(after.offset_in_item, before.offset_in_item);
            assert!(matches!(&t.items[after.item_ix], Item::Row { row, .. } if row.id() == key));
            assert!(t.items.iter().any(|item| matches!(item, Item::Row { row: DisplayRow::Fold(f), .. } if f.id == fold && f.expanded)));
            assert!(t.items.iter().any(|item| matches!(item, Item::Row { row: DisplayRow::Work { .. }, .. })));
            assert!(!t.list.is_following_tail());
            assert!(w.try_find("scroll-to-end").is_some());
        }).unwrap();
    }
}

#[gpui_kit::test]
fn transfert_retrouve_le_milieu_du_delta_malgre_un_decalage_d_historique(cx: &mut TestAppContext) {
    let (window, store, view) = timeline(cx, &"Une ligne du message\n".repeat(90));
    let older = store.update(cx, |s, cx| {
        cx.notify();
        s.logs.get_mut("a").unwrap().entries.drain(..2).collect::<Vec<_>>()
    });
    cx.run_until_parked();
    let (position, before) = cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.scroll("thread-timeline", ScrollDelta::Pixels(point(px(0.), px(600.))), cx);
        w.render_frame(cx);
        let t = view.read(cx);
        let top = t.list.logical_scroll_top();
        assert!(matches!(t.items[top.item_ix], Item::Delta(_)));
        assert!(!t.list.is_following_tail() && top.offset_in_item > px(0.));
        (t.position(), top)
    }).unwrap();
    store.update(cx, |s, cx| {
        s.logs.get_mut("a").unwrap().entries.splice(..0, older);
        cx.notify();
    });
    append_delta(&store, cx);
    let (other, restored) = transferer(cx, position);
    cx.update_window(other, |_, w, cx| {
        w.render_frame(cx);
        let t = restored.read(cx);
        let after = t.list.logical_scroll_top();
        assert_eq!(after.item_ix, before.item_ix + 2, "{before:?} → {after:?}");
        assert_eq!(after.offset_in_item, before.offset_in_item);
        assert!(matches!(&t.items[after.item_ix], Item::Delta(text) if text.ends_with("Suite")));
        assert!(!t.list.is_following_tail());
        assert!(w.try_find("scroll-to-end").is_some());
    }).unwrap();
}

#[gpui_kit::test]
fn transfert_retrouve_le_travail_consulte_malgre_le_repli_du_tour(cx: &mut TestAppContext) {
    let (window, store, view) = timeline(cx, &"Une ligne du message\n".repeat(40));
    store.update(cx, |s, cx| {
        s.logs.get_mut("a").unwrap().entries.push(Entry {
            v: 1, seq: 80, ts_ms: 80, turn: Some(40), role: Role::Assistant, message: None,
            content: vec![Block::Reasoning { text: "Étape intermédiaire".into() }],
            origin: None,
        });
        cx.notify();
    });
    cx.run_until_parked();
    let work = view.update(cx, |t, cx| {
        let id = t.items.iter().find_map(|item| match item {
            Item::Row { row: DisplayRow::Work { row, .. }, .. } => Some(row.id.clone()),
            _ => None,
        }).unwrap();
        t.toggle(&id, cx);
        id
    });
    let (position, before) = cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        let t = view.read(cx);
        let item_ix = row_index(&t.items, &work).unwrap();
        t.list.scroll_to(ListOffset { item_ix, offset_in_item: px(8.) });
        w.render_frame(cx);
        let t = view.read(cx);
        let before = t.list.logical_scroll_top();
        assert_eq!(before.item_ix, item_ix);
        assert!(before.offset_in_item > px(0.));
        assert!(!t.list.is_following_tail());
        (t.position(), before)
    }).unwrap();
    // Le tour se termine entre les deux fenêtres. La réponse prend la place du travail dans la liste repliée.
    store.update(cx, |s, cx| {
        let log = s.logs.get_mut("a").unwrap();
        let text = log.delta.take().unwrap().text;
        log.entries.push(Entry {
            v: 1, seq: 81, ts_ms: 81, turn: Some(40), role: Role::Assistant, message: None,
            content: vec![Block::text(text)],
            origin: None,
        });
        s.tasks.get_mut("a").unwrap().state = TaskState::Idle;
        cx.notify();
    });
    let (other, restored) = transferer(cx, position);
    cx.update_window(other, |_, w, cx| {
        w.render_frame(cx);
        let t = restored.read(cx);
        let after = t.list.logical_scroll_top();
        let Item::Row { row, .. } = &t.items[after.item_ix] else { panic!("travail attendu") };
        assert_eq!(row.id(), work);
        assert_eq!(after.offset_in_item, before.offset_in_item);
        assert!(t.open.contains(&work));
        assert!(t.items.iter().any(|item| matches!(item, Item::Row { row: DisplayRow::Fold(f), .. } if f.expanded)));
        assert!(!t.list.is_following_tail());
        assert!(w.try_find("scroll-to-end").is_some());
    }).unwrap();
}

#[gpui_kit::test]
fn transfert_suit_les_nouveaux_deltas_si_la_lecture_est_en_bas(cx: &mut TestAppContext) {
    let (window, store, view) = timeline(cx, "Début");
    let position = cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        let t = view.read(cx);
        assert!(t.list.is_following_tail());
        t.position()
    }).unwrap();
    append_delta(&store, cx);
    let (other, restored) = transferer(cx, position);
    append_delta(&store, cx);
    cx.update_window(other, |_, w, cx| {
        w.render_frame(cx);
        let t = restored.read(cx);
        assert!(t.list.is_following_tail());
        assert!(t.items.iter().any(|it| matches!(it, Item::Delta(text) if text == "Début\nSuite\nSuite")));
        assert!(w.try_find("scroll-to-end").is_none());
        let last = w.find("assistant-msg-delta").bounds();
        let viewport = w.find("thread-timeline").bounds();
        assert!(viewport.top() <= last.top() && last.bottom() <= viewport.bottom());
    }).unwrap();
}

#[gpui_kit::test]
fn un_fil_qui_tient_sur_un_ecran_reste_en_bas(cx: &mut TestAppContext) {
    let (window, store, view) = timeline(cx, "Début");
    store.update(cx, |s, cx| {
        s.logs.get_mut("a").unwrap().entries.truncate(1);
        cx.notify();
    });
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("user-msg-1:0").is_some() && w.try_find("assistant-msg-delta").is_some());
        w.scroll("thread-timeline", ScrollDelta::Pixels(point(px(0.), px(100.))), cx);
        w.render_frame(cx);
        assert!(view.read(cx).list.is_following_tail());
        assert!(w.try_find("scroll-to-end").is_none());
    }).unwrap();
}

#[gpui_kit::test]
fn retour_manuel_en_bas_reactive_le_suivi(cx: &mut TestAppContext) {
    let (window, store, view) = timeline(cx, "Début");
    let list = view.read_with(cx, |t, _| t.list.clone());
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.scroll("thread-timeline", ScrollDelta::Pixels(point(px(0.), px(300.))), cx);
        w.render_frame(cx);
        assert!(w.try_find("scroll-to-end").is_some());
        w.scroll("thread-timeline", ScrollDelta::Pixels(point(px(0.), px(-600.))), cx);
        w.render_frame(cx);
        assert!(list.is_following_tail());
        assert!(w.try_find("scroll-to-end").is_none());
    }).unwrap();
    append_delta(&store, cx);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(list.is_following_tail());
        assert!(w.find("assistant-msg-delta").bounds().bottom() <= w.find("thread-timeline").bounds().bottom());
    }).unwrap();
}

#[gpui_kit::test]
fn retour_en_bas_pendant_le_flux_avec_des_lignes_non_mesurees(cx: &mut TestAppContext) {
    let (window, store, view) = timeline(cx, "Début");
    let list = view.read_with(cx, |t, _| t.list.clone());
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(list.is_following_tail());
        assert!(w.try_find("scroll-to-end").is_none());
        w.scroll("thread-timeline", ScrollDelta::Pixels(point(px(0.), px(900.))), cx);
        w.render_frame(cx);
        assert!(!list.is_following_tail());
        assert_eq!(list.is_scrolled_to_end(), None);
    }).unwrap();
    append_delta(&store, cx);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("scroll-to-end").is_some());
        w.click("scroll-to-end", cx);
        w.render_frame(cx);
        assert!(list.is_following_tail());
    }).unwrap();
    append_delta(&store, cx);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("scroll-to-end").is_none());
        let last = w.find("assistant-msg-delta").bounds();
        let viewport = w.find("thread-timeline").bounds();
        assert!(viewport.top() <= last.top() && last.bottom() <= viewport.bottom());
    }).unwrap();
}

#[gpui_kit::test]
fn lire_au_milieu_d_une_longue_reponse_pendant_le_flux(cx: &mut TestAppContext) {
    let (window, store, view) = timeline(cx, &"Une ligne du message\n".repeat(90));
    let list = view.read_with(cx, |t, _| t.list.clone());
    let before = cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.scroll("thread-timeline", ScrollDelta::Pixels(point(px(0.), px(100.))), cx);
        w.render_frame(cx);
        let top = list.logical_scroll_top();
        assert!(!list.is_following_tail());
        assert!(matches!(view.read(cx).items[top.item_ix], Item::Delta(_)));
        assert!(top.offset_in_item > px(0.));
        top
    }).unwrap();
    append_delta(&store, cx);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(list.logical_scroll_top(), before);
    }).unwrap();
}

fn finir_avec_repli(cx: &mut TestAppContext, en_deux_temps: bool, suivre: bool) {
    let (window, store, view) = timeline(cx, &"Une ligne du message\n".repeat(90));
    let list = view.read_with(cx, |t, _| t.list.clone());
    store.update(cx, |s, cx| {
        s.logs.get_mut("a").unwrap().entries.push(Entry {
            v: 1, seq: 80, ts_ms: 80, turn: Some(40), role: Role::Assistant, message: None,
            content: vec![Block::Reasoning { text: "Étape intermédiaire".into() }],
            origin: None,
        });
        cx.notify();
    });
    cx.run_until_parked();
    let before = cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        if !suivre {
            w.scroll("thread-timeline", ScrollDelta::Pixels(point(px(0.), px(600.))), cx);
            w.render_frame(cx);
        }
        let top = list.logical_scroll_top();
        assert_eq!(list.is_following_tail(), suivre);
        assert!(matches!(view.read(cx).items[top.item_ix], Item::Delta(_)));
        assert!(top.offset_in_item > px(0.));
        top
    }).unwrap();
    store.update(cx, |s, cx| {
        let log = s.logs.get_mut("a").unwrap();
        let text = log.delta.take().unwrap().text;
        log.entries.push(Entry {
            v: 1, seq: 81, ts_ms: 81, turn: Some(40), role: Role::Assistant, message: None,
            content: vec![Block::text(text)],
            origin: None,
        });
        if !en_deux_temps {
            s.tasks.get_mut("a").unwrap().state = TaskState::Idle;
        }
        cx.notify();
    });
    if en_deux_temps {
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("assistant-msg-81:0").is_some());
            assert_eq!(list.logical_scroll_top().offset_in_item, before.offset_in_item);
        }).unwrap();
        store.update(cx, |s, cx| {
            s.tasks.get_mut("a").unwrap().state = TaskState::Idle;
            cx.notify();
        });
    }
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        let after = list.logical_scroll_top();
        let items = &view.read(cx).items;
        assert!(items.iter().any(|item| matches!(item, Item::Row { row: DisplayRow::Fold(_), .. })));
        assert_eq!(list.is_following_tail(), suivre);
        if suivre {
            let last = w.find("assistant-msg-81:0").bounds();
            assert!(last.bottom() <= w.find("thread-timeline").bounds().bottom());
            assert!(w.try_find("scroll-to-end").is_none());
        } else {
            assert_eq!(after.offset_in_item, before.offset_in_item);
            assert!(after.item_ix < before.item_ix);
            assert!(matches!(&items[after.item_ix], Item::Row { row: DisplayRow::Assistant { row, meta: true }, .. } if row.id == "81:0"));
            assert!(w.try_find("scroll-to-end").is_some());
        }
    }).unwrap();
}

#[gpui_kit::test]
fn la_fin_du_tour_conserve_la_lecture_dans_la_reponse(cx: &mut TestAppContext) {
    finir_avec_repli(cx, false, false);
}

#[gpui_kit::test]
fn la_reponse_puis_le_repli_conservent_la_lecture(cx: &mut TestAppContext) {
    finir_avec_repli(cx, true, false);
}

#[gpui_kit::test]
fn la_fin_du_tour_suit_le_bas_si_on_y_est(cx: &mut TestAppContext) {
    finir_avec_repli(cx, false, true);
}

#[test]
fn transfert_retrouve_la_demande_ou_abandonne_son_decalage_si_elle_disparait() {
    let approval = |task: &str, id: &str| Item::Approval {
        card: serde_json::from_value(serde_json::json!({
            "id": id, "taskId": task, "turn": 1, "kind": "tool",
            "name": "fs.write", "summary": "test", "groupable": true
        })).unwrap(),
        from: None,
    };
    let question = |task: &str, id: &str| Item::Question {
        request: QuestionRequest { id: id.into(), task_id: task.into(), turn: 1, questions: vec![] },
        from: None,
    };
    let before = [approval("a", "1"), question("a", "1")];
    let after = [
        approval("b", "1"), approval("a", "2"), approval("a", "1"),
        question("b", "1"), question("a", "2"), question("a", "1"),
    ];
    for (item_ix, target) in [(0, 2), (1, 5)] {
        let top = ListOffset { item_ix, offset_in_item: px(17.) };
        let anchor = || ReadingAnchor::at(&before, item_ix);
        assert_eq!(anchor().resolve(&after, top), Some(ListOffset { item_ix: target, ..top }));
        let mut removed = after.to_vec();
        removed.remove(target);
        assert_eq!(anchor().resolve(&removed, top), None);
    }
}

#[test]
fn un_delta_ne_transfere_pas_la_lecture_a_une_autre_reponse() {
    use inser_agents::thread::rows::AssistantRow;
    let user = |id: &str| Item::Row {
        row: DisplayRow::User { row: UserRow { id: id.into(), ts: 1, text: "Même consigne".into(), quoted: None, origin: None }, time_break: false },
        turn: 0,
    };
    let reply = |id: &str, text: &str, progress| Item::Row {
        row: DisplayRow::Assistant { row: AssistantRow { id: id.into(), ts: 2, text: text.into(), progress, shown: vec![] }, meta: true },
        turn: 0,
    };
    let old = [user("u"), reply("a", "Résultat", false), Item::Delta("Résultat".into())];
    let top = ListOffset { item_ix: 2, offset_in_item: px(100.) };
    for next in [
        [user("u"), reply("a", "Résultat", false)],
        [user("u"), reply("b", "Autre texte", false)],
        [user("u"), reply("b", "Résultat", true)],
        [user("v"), reply("b", "Résultat", false)],
    ] {
        assert_eq!(reply_anchor(&old, &next, top), None);
    }

    // Deux envois identiques peuvent s'enchaîner avant la première image de la destination.
    let anchor = || ReadingAnchor::delta(&old[..2], "Résultat");
    assert_eq!(anchor().resolve(&old[..2], top), Some(ListOffset { item_ix: 0, offset_in_item: px(0.) }));
    let following = [user("u"), user("v"), Item::Delta("Résultat".into())];
    assert_eq!(anchor().resolve(&following, top), Some(ListOffset { item_ix: 0, offset_in_item: px(0.) }));
    assert_eq!(anchor().resolve(&following[1..], top), None);
    let completed = [user("u"), reply("b", "Résultat final", false), user("v"), Item::Delta("Résultat".into())];
    let expected = Some(ListOffset { item_ix: 1, ..top });
    assert_eq!(anchor().resolve(&completed, top), expected);
    assert_eq!(reply_anchor(&old, &completed, top), expected);
}

#[gpui_kit::test]
fn la_recherche_revele_les_messages_distants_dans_les_deux_sens(cx: &mut TestAppContext) {
    let (window, _, view) = timeline(cx, "Début");
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("user-msg-1:0").is_none());
        view.update(cx, |t, cx| t.set_find_open(true, cx));
    }).unwrap();
    for (key, id) in [("user:1:0", "user-msg-1:0"), ("user:41:0", "user-msg-41:0")] {
        view.update(cx, |t, cx| t.reveal_hit("Constellation", key, 0, &[], cx));
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(!view.read(cx).list.is_following_tail());
            let hit = w.find(id).bounds();
            let viewport = w.find("thread-timeline").bounds();
            assert!(hit.top() >= viewport.top() + px(FIND_BAR_PX) && hit.bottom() <= viewport.bottom());
        }).unwrap();
    }
}
