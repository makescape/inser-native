//! DEV-INS-179. La recherche appartient à la grille focalisée, sans lancer de shell.

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, TestAppContext, actions};

use super::*;
use super::selection_tests::{ID, feed, session};

actions!(terminal_find_tests, [ThreadFind]);

const SHORTCUT: &str = if cfg!(target_os = "macos") { "cmd-f" } else { "ctrl-shift-f" };

fn terminal(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<TaskTerminal>) {
    let (window, terminal) = session(cx);
    cx.update(|cx| {
        crate::review::init(cx);
        inser_terminal::init(cx);
        let thread = inser_ui::keys::binding("ctrl-f", ThreadFind, Some("AgentsView"), cx);
        cx.bind_keys([thread]);
        cx.on_action(|_: &ThreadFind, _| panic!("raccourci du terminal détourné vers le fil"));
    });
    feed(&terminal, cx, &format!("MIMOSA ÉTÉ 茶\r\n{}mimosa été 茶", "ligne\r\n".repeat(80)));
    (window, terminal)
}

fn emulator<'a>(terminal: &Entity<TaskTerminal>, cx: &'a App) -> &'a Emulator {
    &terminal.read(cx).screens.read(cx).emulators[&ID]
}

#[gpui_kit::test]
fn fs10_cellules_sgr8_larges_jamais_rendues_ni_copiees(cx: &mut TestAppContext) {
    let (window, terminal) = terminal(cx);
    feed(&terminal, cx, "début \x1b[8m茶A\u{301}\x1b[0m fin");
    cx.update_window(window, |_, w, cx| {
        terminal.update(cx, |t, cx| t.with_emulator(cx, |e| e.select_all()));
        w.render_frame(cx);
        let frame = frame_of(emulator(&terminal, cx), &Palette::from_tokens(cx.tokens()), true, true);
        let visible = |s: &str| !s.contains(['茶', 'A', '\u{301}']);
        assert!(frame.rows.iter().flatten().all(|c| visible(&c.text)), "glyphe masqué dans la peinture");
        assert!(visible_text(&terminal.read(cx).screens, ID, cx).iter().all(|s| visible(s)), "glyphe masqué dans le texte accessible");
        let mut matches = find_rows::Matches::default();
        for query in ["茶", "A", "début  fin", "\0"] {
            matches.scan(emulator(&terminal, cx), query);
            assert_eq!(matches.count(), 0, "une recherche ne doit pas traverser une cellule masquée");
        }
        cx.write_to_clipboard(ClipboardItem::new_string("avant".into()));
        w.focus(&terminal.focus_handle(cx), cx);
        w.press("ctrl-c", cx);
        assert!(cx.read_from_clipboard().and_then(|c| c.text()).as_deref() == Some("avant"));
        assert!(emulator(&terminal, cx).has_selection());
        w.press(&inser_ui::keys::keystrokes_for("ctrl-shift-i", cfg!(target_os = "macos")), cx);
        assert!(crate::thread::excerpt_inbox::ExcerptInbox::global(cx).read(cx).pending.is_none());
        w.right_click(("task-terminal", ID), cx);
        w.render_frame(cx);
        w.click("task-terminal-copy", cx);
        w.click("task-terminal-add", cx);
        assert!(cx.read_from_clipboard().and_then(|c| c.text()).as_deref() == Some("avant"));
        assert!(crate::thread::excerpt_inbox::ExcerptInbox::global(cx).read(cx).pending.is_none());
        assert!(w.try_find("task-terminal-select-all").is_some());
    }).unwrap();
}

#[gpui_kit::test]
fn fs10_ctrl_f_ctrl_a_et_echap_sans_recherche_restent_au_shell(cx: &mut TestAppContext) {
    let (window, terminal) = terminal(cx);
    cx.update_window(window, |_, w, cx| {
        w.focus(&terminal.focus_handle(cx), cx);
        for key in ["ctrl-f", "ctrl-a", "escape"] {
            terminal.update(cx, |t, cx| t.with_emulator(cx, |e| e.scroll(50)));
            w.render_frame(cx);
            assert!(emulator(&terminal, cx).display_offset() > 0);
            w.press(key, cx);
            w.render_frame(cx);
            assert!(w.try_find("terminal-find").is_none());
            assert!(!emulator(&terminal, cx).has_selection());
            assert_eq!(emulator(&terminal, cx).display_offset(), 0, "saisie habituelle {key}");
        }
    }).unwrap();
}

#[gpui_kit::test]
fn fs10_menu_dans_un_programme_qui_capture_la_souris_et_refus_apres_reconnexion(cx: &mut TestAppContext) {
    let (window, terminal) = terminal(cx);
    output(ID, "\x1b[?1000h", cx);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.right_click(("task-terminal", ID), cx);
        w.render_frame(cx);
        assert!(w.try_find("task-terminal-find").is_some());
        AgentsStore::global(cx).update(cx, |s, _| s.epoch += 1);
        w.click("task-terminal-select-all", cx);
        assert!(!emulator(&terminal, cx).has_selection());
    }).unwrap();
}

#[gpui_kit::test]
fn fs10_recherche_focalisee_et_navigation_dans_l_historique(cx: &mut TestAppContext) {
    let (window, terminal) = terminal(cx);
    let initial = cx.update(|cx| emulator(&terminal, cx).size());
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.focus(&terminal.focus_handle(cx), cx);
        w.press(SHORTCUT, cx);
        w.render_frame(cx);
        assert!(w.try_find("terminal-find").is_some(), "rechercher dans cette grille");
        w.input("MIMOSA", cx);
    }).unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("terminal-find-count").label(), Some("2 of 2"));
        assert_eq!(emulator(&terminal, cx).size(), initial);
        assert_eq!(emulator(&terminal, cx).selection_text().as_deref(), Some("mimosa"));
        w.press("enter", cx);
        w.render_frame(cx);
        assert_eq!(w.find("terminal-find-count").label(), Some("1 of 2"));
        assert!(emulator(&terminal, cx).display_offset() > 0);
        assert_eq!(emulator(&terminal, cx).selection_text().as_deref(), Some("MIMOSA"));
        w.press("shift-enter", cx);
        w.render_frame(cx);
        assert_eq!(w.find("terminal-find-count").label(), Some("2 of 2"));
        assert_eq!(emulator(&terminal, cx).display_offset(), 0);
        w.press("escape", cx);
        w.render_frame(cx);
        assert!(w.try_find("terminal-find").is_none());
        assert!(terminal.read(cx).focus.is_focused(w));
        assert!(!emulator(&terminal, cx).has_selection());
    }).unwrap();
}

#[gpui_kit::test]
fn fs10_menu_sans_selection_et_retour_a_la_derniere_ligne(cx: &mut TestAppContext) {
    let (window, terminal) = terminal(cx);
    cx.update_window(window, |_, w, cx| {
        terminal.update(cx, |t, cx| t.with_emulator(cx, |e| e.scroll(50)));
        w.render_frame(cx);
        w.right_click(("task-terminal", ID), cx);
        w.render_frame(cx);
        assert!(w.try_find("task-terminal-select-all").is_some(), "menu sans sélection");
        // MenuItem communique l'état désactivé au nœud d'accessibilité synthétique.
        // Vérifier l'absence d'effet des deux clics et le maintien du menu.
        cx.write_to_clipboard(ClipboardItem::new_string("avant".into()));
        for id in ["task-terminal-add", "task-terminal-copy"] {
            w.click(id, cx);
            w.render_frame(cx);
            assert!(w.try_find("task-terminal-select-all").is_some());
        }
        assert!(crate::thread::excerpt_inbox::ExcerptInbox::global(cx).read(cx).pending.is_none());
        assert!(cx.read_from_clipboard().and_then(|c| c.text()).as_deref() == Some("avant"));
        w.click("task-terminal-select-all", cx);
        let text = emulator(&terminal, cx).selection_text().unwrap();
        assert!(text.starts_with("MIMOSA ÉTÉ 茶") && text.ends_with("mimosa été 茶"));
        w.right_click(("task-terminal", ID), cx);
        w.render_frame(cx);
        w.click("task-terminal-latest", cx);
        assert_eq!(emulator(&terminal, cx).display_offset(), 0);
        assert_eq!(emulator(&terminal, cx).selection_text(), Some(text));
    }).unwrap();
}

fn search(window: AnyWindowHandle, terminal: &Entity<TaskTerminal>, query: &str, cx: &mut TestAppContext) {
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.focus(&terminal.focus_handle(cx), cx);
        w.press(SHORTCUT, cx);
        w.render_frame(cx);
        w.input(query, cx);
    }).unwrap();
    cx.run_until_parked();
}

fn output(id: u64, text: &str, cx: &mut TestAppContext) {
    cx.update(|cx| TaskTerminals::global(cx).update(cx, |_, cx| {
        cx.emit(TaskTerminalsEvent::Output { id, data: text.to_string() });
    }));
    cx.run_until_parked();
}

#[gpui_kit::test]
fn fs10_litteral_cellules_larges_et_accents_composes_ou_non(cx: &mut TestAppContext) {
    let (window, terminal) = terminal(cx);
    feed(&terminal, cx, "前\x1b[34mÉTÉ 茶\x1b[0m suite\r\n茶e\u{301}te\u{301} 茶 [x].*");
    search(window, &terminal, "ete 茶", cx);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("terminal-find-count").label(), Some("2 of 2"));
        assert_eq!(emulator(&terminal, cx).selection_text().as_deref(), Some("e\u{301}te\u{301} 茶"));
        w.click("terminal-find-previous", cx);
        assert_eq!(emulator(&terminal, cx).selection_text().as_deref(), Some("ÉTÉ 茶"));
        w.click("terminal-find-next", cx);
        assert_eq!(emulator(&terminal, cx).selection_text().as_deref(), Some("e\u{301}te\u{301} 茶"));
        w.press(SHORTCUT, cx);
        w.input("[x].*", cx);
    }).unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("terminal-find-count").label(), Some("1 of 1"));
        assert_eq!(emulator(&terminal, cx).selection_text().as_deref(), Some("[x].*"));
        w.click("terminal-find-close", cx);
        assert!(terminal.read(cx).focus.is_focused(w));
    }).unwrap();
}

#[gpui_kit::test]
fn fs10_sortie_pendant_la_recherche_lecture_immediate_et_differee(cx: &mut TestAppContext) {
    let (window, terminal) = terminal(cx);
    search(window, &terminal, "mimosa", cx);
    output(42, "MIMOSA", cx);
    cx.update(|cx| assert!(emulator(&terminal, cx).has_selection()));
    output(ID, "\r\nMiMoSa", cx);
    cx.update_window(window, |_, w, cx| {
        w.press("enter", cx);
        w.render_frame(cx);
        assert_eq!(w.find("terminal-find-count").label(), Some("3 of 3"));
        assert_eq!(emulator(&terminal, cx).selection_text().as_deref(), Some("MiMoSa"));
    }).unwrap();
    output(ID, "\x1b[?1049h\x1b[2J\x1b[Hautre écran", cx);
    cx.executor().advance_clock(Duration::from_millis(150));
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("terminal-find-count").label(), Some("No results"));
        w.press("enter", cx);
        assert!(!emulator(&terminal, cx).has_selection());
    }).unwrap();
    output(ID, "\x1b[?1049l", cx);
    cx.update_window(window, |_, w, cx| {
        w.press("enter", cx);
        w.render_frame(cx);
        assert_eq!(w.find("terminal-find-count").label(), Some("2 of 3"));
    }).unwrap();
}

#[gpui_kit::test]
fn fs10_onglet_session_et_profil_ne_reprennent_pas_une_recherche(cx: &mut TestAppContext) {
    use inser_agents::review::tabs::{ReviewTab, ReviewTabs};
    use super::selection_tests::TASK;

    let (window, terminal) = terminal(cx);
    for change in ["onglet", "session", "profil"] {
        search(window, &terminal, "mimosa", cx);
        cx.update(|cx| {
            assert!(emulator(&terminal, cx).has_selection());
            if change == "onglet" {
                ReviewTabs::global(cx).update(cx, |tabs, cx| tabs.show(TASK, ReviewTab::Terminal { id: 42 }, cx));
            } else {
                AgentsStore::global(cx).update(cx, |s, cx| {
                    if change == "session" { s.panes = vec!["b".into()]; } else { s.epoch += 1; }
                    cx.notify();
                });
            }
        });
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("terminal-find").is_none(), "{change}");
            assert!(!emulator(&terminal, cx).has_selection());
            ReviewTabs::global(cx).update(cx, |tabs, cx| tabs.show(TASK, ReviewTab::Terminal { id: ID }, cx));
            AgentsStore::global(cx).update(cx, |s, _| s.panes = vec![TASK.into()]);
        }).unwrap();
    }
}

#[gpui_kit::test]
fn fs10_selection_manuelle_conservee_et_fleches_sautent_les_elements_inactifs(cx: &mut TestAppContext) {
    let (window, terminal) = terminal(cx);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.right_click(("task-terminal", ID), cx);
        w.press("up", cx);
        w.press("down", cx);
        w.press("enter", cx);
        w.render_frame(cx);
        assert!(w.try_find("terminal-find").is_some());
        w.input("mimosa", cx);
    }).unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.right_click(("task-terminal", ID), cx);
        w.render_frame(cx);
        w.click("task-terminal-select-all", cx);
        let all = emulator(&terminal, cx).selection_text().unwrap();
        w.press(SHORTCUT, cx);
        w.press("enter", cx);
        w.press("escape", cx);
        assert_eq!(emulator(&terminal, cx).selection_text(), Some(all));
        assert!(terminal.read(cx).focus.is_focused(w));
    }).unwrap();
}

#[test]
fn fs10_recherche_limitee_aux_lignes_conservees_sans_traverser_un_retour() {
    let mut emulator = Emulator::new(12, 3);
    emulator.feed(b"perdu\r\n");
    emulator.feed("a\r\n".repeat(inser_terminal::emulator::SCROLLBACK + 4).as_bytes());
    emulator.feed(b"AB\r\nCD\r\n0123456789abcd");
    let mut matches = find_rows::Matches::default();
    for query in ["perdu", "abcd", "9abc", ""] {
        matches.scan(&emulator, query);
        assert_eq!(matches.count(), 0, "{query}");
    }
    matches.scan(&emulator, "012345");
    assert_eq!(matches.count(), 1);
}
