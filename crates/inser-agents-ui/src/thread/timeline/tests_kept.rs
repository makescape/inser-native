//! Une session ouverte depuis un message d'une autre : son fil montre d'abord les messages gardés,
//! lus dans la session d'origine, puis d'où elle vient, puis la suite.

use super::*;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, Bounds, TestAppContext, WindowBounds, WindowOptions, size};
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::harness::mock::named::NamedTurns;
use inser_agents::harness::mock::{MockHarness, MockOptions};
use inser_agents::harness::{Block, Entry, HarnessClient, Role, set_harness_client};
use inser_agents::persist::{Storage, set_storage};
use inser_agents::store::HarnessLink;
use serde_json::json;

const SOURCE: &str = "desk-source";
const FORK: &str = "desk-fork";

fn entry(seq: i64, turn: Option<i64>, role: Role, block: Block) -> Entry {
    Entry { v: 1, seq, ts_ms: seq, turn, role, message: None, content: vec![block], origin: None }
}

fn exchange(first: i64, turn: i64, text: &str) -> [Entry; 2] {
    [entry(first, Some(turn), Role::User, Block::text(text)), entry(first + 1, Some(turn), Role::Assistant, Block::text(format!("Answer to {text}")))]
}

fn notice(seq: i64, kind: &str, text: String) -> Entry {
    entry(seq, None, Role::System, Block::Notice { kind: kind.into(), text })
}

/// La session d'origine a trois messages (le deuxième, annulé, a laissé son numéro) ; la nouvelle
/// part du message 3 et a déjà une suite.
fn opened(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<AgentsStore>) {
    let mock = MockHarness::new(MockOptions::instant());
    NamedTurns::install(&mock);
    cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        set_harness_client(cx, Some(HarnessClient::new(mock)));
        crate::init(cx);
        let store = cx.new(|_| {
            let mut s = AgentsStore::empty();
            (s.link_retry_ms, s.liveness_ms) = (0, None);
            (s.connected, s.link, s.rpc_protocol) = (true, HarnessLink::Ready, Some(4));
            s.harness_methods = Some(["harness_undo_turn", "harness_redo_turn", "harness_turn_history", "harness_fork_task", "harness_fork_receipt"].map(String::from).into());
            s.session_protocols.turn_history_protocol = Some(1);
            s.session_protocols.variant_fork_protocol = Some(1);
            for id in [SOURCE, FORK] {
                let task = json!({"taskId": id, "repo": "/r", "engine": "claude", "state": "idle"});
                s.tasks.insert(id.into(), serde_json::from_value(task).unwrap());
            }
            s.catalog = inser_agents::catalog::set_title(&s.catalog, SOURCE, Some("Sort the fruit"));
            s.catalog = inser_agents::catalog::set_title(&s.catalog, FORK, Some("Another way"));
            let mut source: Vec<Entry> = exchange(1, 1, "First.").into();
            source.extend(exchange(5, 3, "Third."));
            source.push(notice(7, "task.forked", format!("forked to {FORK} at turn 1, before turn 3")));
            let mut fork = vec![notice(8, "task.forked_from", format!("forked from {SOURCE} at turn 1, before turn 3"))];
            fork.extend(exchange(9, 1, "Again."));
            for (id, entries) in [(SOURCE, source), (FORK, fork)] {
                let log = s.logs.entry(id.into()).or_default();
                (log.loaded, log.entries) = (true, entries);
            }
            s
        });
        AgentsStore::set_global(cx, store.clone());
        (window(FORK, cx), store)
    })
}

fn window(id: &'static str, cx: &mut App) -> AnyWindowHandle {
    let bounds = WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(900.0), px(1400.0)) });
    let options = WindowOptions { window_bounds: Some(bounds), ..Default::default() };
    gpui_kit::open_window(options, cx, move |w, cx| cx.new(|cx| crate::thread::view::ThreadView::new(id, w, cx))).unwrap().0
}

/// Les noms accessibles des lignes et de leurs boutons, dans l'ordre du fil.
fn labels(window: AnyWindowHandle, prefixes: &[&str], cx: &mut TestAppContext) -> Vec<String> {
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        let mut found: Vec<(Pixels, String)> = gpui_kit::base::test_support::snapshots(w)
            .into_iter()
            .filter(|s| s.path().last().is_some_and(|id| matches!(id, ElementId::Name(n) if prefixes.iter().any(|p| n.starts_with(p)))))
            .filter_map(|s| Some((s.bounds().top(), s.label()?.to_string())))
            .collect();
        found.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
        found.into_iter().map(|(_, label)| label).collect()
    })
    .unwrap()
}

const ROWS: [&str; 3] = ["user-msg-", "assistant-msg-", "notice-"];

#[gpui_kit::test]
fn dev_ins_189_la_filiation_bash_separe_le_dossier_de_la_reponse_et_ne_devine_pas_la_source(cx: &mut TestAppContext) {
    let (_, store) = opened(cx);
    store.update(cx, |s, cx| {
        s.bash = true;
        s.catalog = inser_agents::catalog::set_title(&s.catalog, FORK, Some("Sort the fruit"));
        let mut marker = notice(1, "conversation.forked", "2".into());
        marker.turn = Some(0);
        s.logs.get_mut(FORK).unwrap().entries = vec![marker];
        cx.notify();
    });
    let window = cx.update(|cx| {
        let bounds = WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(420.0), px(750.0)) });
        let options = WindowOptions { window_bounds: Some(bounds), ..Default::default() };
        gpui_kit::open_window(options, cx, move |w, cx| cx.new(|cx| crate::thread::view::ThreadView::new(FORK, w, cx))).unwrap().0
    });
    let shown = labels(window, &["notice-"], cx);
    assert_eq!(shown.len(), 1);
    assert!(shown[0].contains("Summary through response 2") && shown[0].contains("Shared folder"));
    assert!(!shown[0].contains("Sort the fruit") && !shown[0].contains("desk-"));
    assert!(labels(window, &["fork-open-"], cx).is_empty());
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        let folder = w.try_find("fork-shared-folder-1:0").expect("partage visible sur sa propre ligne");
        assert!(folder.visible());
    }).unwrap();
}

#[gpui_kit::test]
fn les_messages_gardes_se_lisent_en_tete_du_fil(cx: &mut TestAppContext) {
    let (window, store) = opened(cx);
    let shown = labels(window, &ROWS, cx);
    assert_eq!(shown, [
        "Messages kept from “Sort the fruit”",
        "User message: First.",
        "Agent message: Answer to First.",
        "Continues “Sort the fruit”, from message 3",
        "User message: Again.",
        "Agent message: Answer to Again.",
    ]);
    // Un message repris ne s'annule pas d'ici ; celui de cette session, si.
    assert_eq!(labels(window, &["rewind-undo", "rewind-to-"], cx), ["Undo this message"]);

    // La session d'origine annule le message gardé : il ne peut plus se montrer, et c'est dit.
    store.update(cx, |s, cx| {
        s.logs.get_mut(SOURCE).unwrap().entries.retain(|e| e.turn != Some(1));
        cx.notify();
    });
    let shown = labels(window, &ROWS, cx);
    assert!(shown.len() == 3 && shown[0].contains("were undone in that session since"), "{shown:?}");

    // Supprimée : le fil le dit, sans identifiant.
    store.update(cx, |s, cx| {
        s.tasks.shift_remove(SOURCE);
        s.logs.remove(SOURCE);
        cx.notify();
    });
    let shown = labels(window, &ROWS, cx);
    assert!(shown[0].starts_with("Continues a deleted session, from message 3. That session was deleted"), "{shown:?}");
    assert!(!shown.concat().contains("desk-"));
    assert!(labels(window, &["fork-open-"], cx).is_empty());
}

/// Les deux fils nomment l'autre session par son titre ; un clic l'ouvre.
#[gpui_kit::test]
fn le_titre_de_l_autre_session_l_ouvre(cx: &mut TestAppContext) {
    let (window, store) = opened(cx);
    assert_eq!(labels(window, &["fork-open-"], cx), ["Open “Sort the fruit”", "Open “Sort the fruit”"]);
    cx.update_window(window, |_, w, cx| {
        let id = gpui_kit::base::test_support::snapshots(w).into_iter().find_map(|s| match s.path().last() {
            Some(ElementId::Name(n)) if n.starts_with("fork-open-8") => Some(n.clone()),
            _ => None,
        }).expect("le titre du séparateur");
        w.click(ElementId::Name(id), cx);
    }).unwrap();
    cx.run_until_parked();
    assert_eq!(store.read_with(cx, |s, _| s.shown_panes()), [SOURCE]);

    let source = cx.update(|cx| self::window(SOURCE, cx));
    let shown = labels(source, &ROWS, cx);
    assert_eq!(shown.last().map(String::as_str), Some("New session from message 3: “Another way”"), "{shown:?}");
}

/// Le fil ne garde des essais que ce qui tient encore.
#[gpui_kit::test]
fn les_annulations_se_regroupent_dans_le_fil(cx: &mut TestAppContext) {
    let (_, store) = opened(cx);
    let (_, timeline) = cx.update(|cx| gpui_kit::open_window(WindowOptions::default(), cx, |w, cx| cx.new(|cx| Timeline::new(FORK, w, cx))).unwrap());
    store.update(cx, |s, cx| {
        let log = s.logs.get_mut(FORK).unwrap();
        for (seq, kind, text) in [
            (20, "turn.undone", "turn 4 taken back · files kept"), (21, "turn.redone", "turn 4 put back · files kept"),
            (22, "turn.undone", "turn 4 taken back · files kept"), (23, "turn.undone", "turn 3 taken back · files kept"),
        ] {
            log.entries.push(notice(seq, kind, text.into()));
        }
        cx.notify();
    });
    cx.run_until_parked();
    let said: Vec<String> = timeline.read_with(cx, |t, _| t.items.iter().filter_map(|item| match item {
        Item::Row { row: DisplayRow::Notice(n), .. } if !crate::thread::rows_view::lineage::is_fork(n) => Some(format!("{} · {}", n.label, n.detail)),
        _ => None,
    }).collect());
    assert_eq!(said, ["Messages 3 and 4 undone · files kept as they were"]);
}

/// Les fichiers et les images d'un message repris se lisent dans la session d'où il vient.
#[gpui_kit::test]
fn un_message_repris_garde_sa_session_pour_ses_fichiers(cx: &mut TestAppContext) {
    let (window, _) = opened(cx);
    labels(window, &ROWS, cx);
    let (_, timeline) = cx.update(|cx| gpui_kit::open_window(WindowOptions::default(), cx, |w, cx| cx.new(|cx| Timeline::new(FORK, w, cx))).unwrap());
    let sessions: Vec<String> = timeline.update(cx, |t, cx| {
        let env = RowEnv { th: ThreadTheme::get(cx), task_id: FORK.into(), open: t.open.clone(), toggle: Rc::new(|_, _| {}), now: 0, find: None };
        t.items.iter().filter_map(|item| match item {
            Item::Row { row: row @ DisplayRow::User { .. }, .. } => Some(crate::thread::rows_view::lineage::row_env(row, &env).task_id.to_string()),
            _ => None,
        }).collect()
    });
    assert_eq!(sessions, [SOURCE, FORK]);
}

/// Citer un message repris l'ajoute au brouillon d'ici, avec sa vraie provenance ; la recherche le
/// trouve ; la fiche de la session ne parle que de son propre travail.
#[gpui_kit::test]
fn un_message_repris_se_cite_et_se_cherche_ici(cx: &mut TestAppContext) {
    let (window, _) = opened(cx);
    labels(window, &ROWS, cx);
    cx.update_window(window, |_, w, cx| {
        let id = gpui_kit::base::test_support::snapshots(w).into_iter().find_map(|s| match s.path().last() {
            Some(ElementId::Name(n)) if n.starts_with("user-quote-kept:") => Some(n.clone()),
            _ => None,
        }).expect("le bouton Citer du message repris");
        w.click(ElementId::Name(id), cx);
    }).unwrap();
    cx.run_until_parked();
    let quoting = |id: &str, cx: &mut TestAppContext| cx.update(|cx| crate::thread::references::QuoteDesk::global(cx).read(cx).picking(id).is_some());
    assert!(quoting(FORK, cx) && !quoting(SOURCE, cx));

    let (_, timeline) = cx.update(|cx| gpui_kit::open_window(WindowOptions::default(), cx, |w, cx| cx.new(|cx| Timeline::new(FORK, w, cx))).unwrap());
    timeline.read_with(cx, |t, _| {
        assert_eq!(t.count_matches("First."), 2);
        assert_eq!(t.shared_rows().iter().filter(|r| matches!(r, Row::User(_))).count(), 1);
        assert_eq!(t.rows().iter().filter(|r| matches!(r, Row::User(_))).count(), 2);
    });
}
