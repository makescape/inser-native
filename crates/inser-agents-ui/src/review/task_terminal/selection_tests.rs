//! DEV-INS-156. Les terminaux de la fenêtre de test ont fini leur démarrage sans shell.
//! On leur donne une grille déterministe et un dossier, aucun processus ni appel au modèle.

use gpui_kit::test::{ClickOptions, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, Role, TestAppContext};
use inser_agents::compose::drafts::DraftsStore;
use inser_agents::compose::excerpts::{EXCERPT_MAX_BYTES, ExcerptRefusal, Origin, Saved};
use inser_agents::review::tabs::{ReviewTab, ReviewTabs};
use inser_agents::store::{AgentsStore, HarnessLink};
use inser_ui::actions::{AddSelectionToMessage, AddToMessage};

use super::*;
use crate::thread::excerpt_inbox::ExcerptInbox;

pub(super) const TASK: &str = "t-nom";
pub(super) const ID: u64 = 7;

pub(super) fn session(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<TaskTerminal>) {
    let (window, terminal, _) = name_tests::pair(cx);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.render_frame(cx);
    }).unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        AgentsStore::global(cx).update(cx, |s, _| {
            s.link = HarnessLink::Ready;
            s.connected = true;
            for id in [TASK, "b"] {
                s.tasks.insert(id.into(), serde_json::from_value(serde_json::json!({
                    "taskId": id, "repo": "/r", "engine": "claude", "state": "idle"
                })).unwrap());
            }
            s.panes = vec![TASK.into()];
        });
        ReviewTabs::global(cx).update(cx, |tabs, cx| tabs.show(TASK, ReviewTab::Terminal { id: ID }, cx));
        TaskTerminals::global(cx).update(cx, |t, cx| {
            assert!(t.terminals_of(TASK).contains(&ID));
            t.views.insert(ID, TermView::Exited { folder: "/r/copie".into(), code: Some(0) });
            cx.notify();
        });
        let key = inser_ui::keys::binding("ctrl-shift-i", AddToMessage, Some("Terminal"), cx);
        cx.bind_keys([key]);
        cx.on_action(|_: &AddSelectionToMessage, _| panic!("ne pas utiliser le routage de l’éditeur"));
    });
    (window, terminal)
}

pub(super) fn feed(terminal: &Entity<TaskTerminal>, cx: &mut TestAppContext, text: &str) {
    terminal.update(cx, |t, cx| t.with_emulator(cx, |e| {
        let grid = e.size();
        *e = Emulator::new(grid.cols, grid.rows);
        e.feed(text.as_bytes());
    }));
}

fn select(terminal: &Entity<TaskTerminal>, at: usize, cx: &mut App) {
    terminal.update(cx, |t, cx| t.with_emulator(cx, |e| {
        e.start_selection(SelectKind::Word, ViewPoint { row: 0, col: at }, Side::Left);
    }));
}

fn shortcut(w: &mut Window, cx: &mut App) {
    w.press(&inser_ui::keys::keystrokes_for("ctrl-shift-i", cfg!(target_os = "macos")), cx);
}

#[gpui_kit::test]
fn clic_droit_propose_exactement_le_mot_selectionne_et_annulation(cx: &mut TestAppContext) {
    let (window, terminal) = session(cx);
    feed(&terminal, cx, "RECETTE-TERMINAL-ABRICOT\r\nligne voisine");
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        let at = point(px(21.0), px(14.0));
        w.click_with_options(("task-terminal", ID), ClickOptions::new().with_count(2).with_offset(at), cx);
        w.render_frame(cx);
        assert_eq!(terminal.read(cx).screens.read(cx).emulators[&ID].selection_text().as_deref(), Some("RECETTE-TERMINAL-ABRICOT"));
        w.click_with_options(("task-terminal", ID), ClickOptions::new().with_button(MouseButton::Right).with_offset(at), cx);
        w.render_frame(cx);
        let add = w.try_find("task-terminal-add").expect("Ajouter au message");
        assert_eq!(add.role(), Some(Role::MenuItem));
        assert_eq!(add.label(), Some("Add to message"));
        w.click("task-terminal-add", cx);
        let inbox = ExcerptInbox::global(cx);
        let proposal = inbox.read(cx).pending_for(TASK).expect("la sélection du clic droit reste intacte sous le menu");
        assert_eq!(proposal.prepared.as_ref().unwrap().text, "RECETTE-TERMINAL-ABRICOT");
        assert!(proposal.can_add());
        inbox.update(cx, |i, cx| i.cancel(cx));
        assert!(inbox.read(cx).pending.is_none());
        assert_eq!(DraftsStore::global(cx).read(cx).excerpts_version(TASK), 0);
    }).unwrap();
}

#[gpui_kit::test]
fn raccourci_du_terminal_detache_masque_et_joint_une_seule_fois_a_son_fil(cx: &mut TestAppContext) {
    let (window, terminal) = session(cx);
    feed(&terminal, cx, "hors sélection\r\n\x1b[31mTOKEN=exemple\x1b[0m\r\nhors sélection");
    cx.update_window(window, |_, w, cx| {
        AgentsStore::global(cx).update(cx, |s, cx| {
            assert!(s.detach_session(TASK, cx));
            s.panes = vec!["b".into()];
        });
        w.focus(&terminal.focus_handle(cx), cx);
        terminal.update(cx, |t, cx| t.with_emulator(cx, |e| {
            e.start_selection(SelectKind::Line, ViewPoint { row: 1, col: 0 }, Side::Left);
        }));
        let drafts = DraftsStore::global(cx);
        let inbox = ExcerptInbox::global(cx);
        shortcut(w, cx);
        let p = inbox.read(cx).pending_for(TASK).unwrap();
        let text = p.prepared.as_ref().unwrap();
        assert_eq!((text.masked, text.text.as_str()), (1, "TOKEN=***"));
        assert_eq!(drafts.read(cx).excerpts_version(TASK), 0);
        assert!(inbox.read(cx).pending_for("b").is_none());
        // Une autre sélection ne remplace pas un aperçu en attente.
        select(&terminal, 0, cx);
        shortcut(w, cx);
        assert_eq!(inbox.update(cx, |i, cx| i.confirm(cx)), Ok(Saved::Kept));
        assert_eq!(inbox.update(cx, |i, cx| i.confirm(cx)), Err(ExcerptRefusal::Missing));
        let excerpt = drafts.read(cx).excerpt_set(TASK).unwrap().excerpts().next().unwrap();
        assert_eq!((excerpt.first_line, excerpt.last_line, excerpt.text.as_str()), (2, 2, "TOKEN=***"));
        assert!(matches!(&excerpt.origin, Origin::Terminal { cwd: Some(cwd), title: None, command: None, .. } if cwd == "/r/copie"));
        assert_eq!(drafts.read(cx).excerpts_version("b"), 0);
    }).unwrap();
}

#[gpui_kit::test]
fn la_selection_le_fil_et_le_profil_sont_relus_au_clic(cx: &mut TestAppContext) {
    let (window, terminal) = session(cx);
    feed(&terminal, cx, "mot mot");
    cx.update_window(window, |_, w, cx| {
        let store = AgentsStore::global(cx);
        let inbox = ExcerptInbox::global(cx);
        for change in ["colonnes", "lien", "fil", "profil"] {
            select(&terminal, 0, cx);
            w.render_frame(cx);
            w.right_click(("task-terminal", ID), cx);
            w.render_frame(cx);
            match change {
                "colonnes" => select(&terminal, 4, cx),
                "lien" => store.update(cx, |s, _| s.epoch += 1),
                "fil" => store.update(cx, |s, _| s.panes = vec!["b".into()]),
                _ => store.update(cx, |s, _| s.rpc_protocol = Some(1)),
            }
            w.click("task-terminal-add", cx);
            assert!(inbox.read(cx).pending.is_none(), "{change}");
            store.update(cx, |s, _| s.panes = vec![TASK.into()]);
        }
        // Même une nouvelle commande dans la grille d'origine ne vise pas le nouveau profil.
        w.focus(&terminal.focus_handle(cx), cx);
        shortcut(w, cx);
        assert!(inbox.read(cx).pending.is_none());
    }).unwrap();
}

#[gpui_kit::test]
fn le_menu_au_clavier_copie_ou_ferme_sans_joindre(cx: &mut TestAppContext) {
    let (window, terminal) = session(cx);
    feed(&terminal, cx, "abricot orange");
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.right_click(("task-terminal", ID), cx);
        w.render_frame(cx);
        assert!(w.try_find("task-terminal-find").is_some(), "le menu reste accessible sans sélection");
        w.press("escape", cx);
        select(&terminal, 1, cx);
        w.right_click(("task-terminal", ID), cx);
        w.press("escape", cx);
        assert!(w.try_find("task-terminal-add").is_none());
        assert!(terminal.read(cx).focus.is_focused(w));
        w.right_click(("task-terminal", ID), cx);
        w.press("down", cx);
        w.press("enter", cx);
        assert_eq!(cx.read_from_clipboard().and_then(|c| c.text()).as_deref(), Some("abricot"));
        assert!(ExcerptInbox::global(cx).read(cx).pending.is_none());
    }).unwrap();
}

#[gpui_kit::test]
fn le_plafond_du_brouillon_s_applique_a_la_selection(cx: &mut TestAppContext) {
    let (window, terminal) = session(cx);
    cx.update_window(window, |_, w, cx| {
        let inbox = ExcerptInbox::global(cx);
        w.focus(&terminal.focus_handle(cx), cx);
        for bytes in [EXCERPT_MAX_BYTES + 1, EXCERPT_MAX_BYTES] {
            terminal.update(cx, |t, cx| {
                t.with_emulator(cx, |e| {
                    *e = Emulator::new(bytes + 1, 1);
                    e.feed("x".repeat(bytes).as_bytes());
                    e.start_selection(SelectKind::Line, ViewPoint { row: 0, col: 0 }, Side::Left);
                });
                t.add_to_message(&AddToMessage, w, cx);
            });
            let result = inbox.update(cx, |i, cx| i.confirm(cx));
            if bytes > EXCERPT_MAX_BYTES {
                assert_eq!(result, Err(ExcerptRefusal::TooLarge { bytes, limit: EXCERPT_MAX_BYTES }));
                inbox.update(cx, |i, cx| i.cancel(cx));
            } else {
                assert_eq!(result, Ok(Saved::Kept));
            }
        }
    }).unwrap();
}
