//! B07 et D05. Le TestPlatform de GPUI garde le presse-papiers en mémoire. L'action Paste
//! traverse le champ réellement focalisé, y compris le traitement des chemins de fichiers.

use super::*;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, Bounds, ClipboardEntry, ClipboardItem, TestAppContext, WindowBounds, WindowOptions, size};
use inser_agents::compose::attachments::{draft_file, split_attachments};
use inser_agents::compose::drafts::Draft;
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::harness::{HarnessClient, mock::{MockHarness, MockOptions}, set_harness_client};
use inser_agents::persist::{Storage, set_storage};
use inser_agents::thread::rows::{Row, build_rows};

fn new_session(cx: &mut TestAppContext) -> (AnyWindowHandle, MockHarness) {
    let mock = MockHarness::new(MockOptions::instant());
    let (window, store) = cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
        inser_ui::mode::AppMode::set_agents(cx, true);
        inser_agents_ui::init(cx);
        crate::init(cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(720.0), px(480.0)) })),
            ..Default::default()
        };
        let (window, view) = gpui_kit::open_window(options, cx, |w, cx| cx.new(|cx| crate::AgentsView::new(w, cx))).unwrap();
        (window, view.read(cx).store().clone())
    });
    cx.run_until_parked();
    store.update(cx, |s, cx| {
        s.nav_open = false;
        s.context_open = false;
        s.new_session(None, cx);
    });
    cx.run_until_parked();
    (window, mock)
}

#[gpui_kit::test]
fn p01_escape_avant_le_statut_running_du_deuxieme_tour(cx: &mut TestAppContext) {
    use inser_agents::harness::TaskState;
    use std::sync::{Arc, Mutex};

    let (window, mock) = new_session(cx);
    cx.simulate_window_resize(window, size(px(1296.), px(838.)));
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.input("e2e-P01 un", cx);
        w.press("enter", cx);
    }).unwrap();
    cx.run_until_parked();
    let id = cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        let id = AgentsStore::global(cx).read(cx).shown_panes()[0].clone();
        w.press("escape", cx);
        id
    }).unwrap();
    cx.run_until_parked();
    mock.step();
    cx.run_until_parked();
    assert_eq!(mock.calls_to("harness_stop").len(), 1);
    // L'écho du deuxième message précède son statut Running. Un Échap dans cet
    // intervalle doit être exécuté dès l'admission du message par le harness.
    let (release, delayed) = futures::channel::oneshot::channel::<()>();
    let delayed = Mutex::new(Some(delayed));
    mock.set_override("harness_send", Some(Arc::new(move |params, mock| {
        let delayed = delayed.lock().unwrap().take().expect("un seul envoi du deuxième tour");
        let mock = mock.clone();
        Box::pin(async move {
            delayed.await.unwrap();
            mock.real_call("harness_send", params).await
        })
    })));
    let focus = cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("composer-mode").label(), Some("Auto"));
        w.click("composer-mode", cx);
        w.click(("mode", 2usize), cx);
        assert_eq!(w.find("composer-mode").label(), Some("Yolo"));
        w.click("composer-field", cx);
        w.input("e2e-P01 deux", cx);
        let focus = w.focused(cx).expect("champ focalisé pendant la saisie");
        w.press("enter", cx);
        focus
    }).unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        let store = AgentsStore::global(cx);
        assert_eq!(store.read(cx).tasks[&id].state, TaskState::Idle);
        assert_eq!(store.read(cx).echoes[&id].text, "e2e-P01 deux");
        assert!(focus.is_focused(w), "Entrée doit laisser le focus dans le champ");
        w.press("escape", cx);
        assert!(focus.is_focused(w));
        w.press("enter", cx);
    }).unwrap();
    assert_eq!(mock.calls_to("harness_stop").len(), 1, "le deuxième envoi reste en transit");
    release.send(()).unwrap();
    cx.run_until_parked();
    assert_eq!(mock.calls_to("harness_stop").len(), 2, "le second Échap attend le début du tour");
    assert_eq!(mock.calls_to("harness_send").len(), 1);
    assert_eq!(mock.calls_to("harness_send")[0]["permissionMode"], "full");
    mock.set_override("harness_send", None);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        let store = AgentsStore::global(cx);
        assert_eq!(store.read(cx).tasks[&id].state, TaskState::Idle);
        assert!(!store.read(cx).queues.contains_key(&id));
        assert!(w.try_find("composer-stop").is_none());
        assert_eq!(w.find("composer-mode").label(), Some("Yolo"));
        w.click("composer-field", cx);
        w.input("e2e-P01 trois", cx);
        w.press("enter", cx);
    }).unwrap();
    cx.run_until_parked();
    assert_eq!(mock.calls_to("harness_send").len(), 2);
    assert_eq!(mock.calls_to("harness_send")[1]["consigne"], "e2e-P01 trois");
    cx.update(|cx| {
        let store = AgentsStore::global(cx);
        let rows = build_rows(&store.read(cx).logs[&id].entries, false);
        let users: Vec<_> = rows.iter().filter_map(|row| match row {
            Row::User(user) => Some(user.text.as_str()),
            _ => None,
        }).collect();
        assert_eq!(users, ["e2e-P01 un", "e2e-P01 deux", "e2e-P01 trois"]);
    });
}

#[gpui_kit::test]
fn nouvelle_session_sur_le_meme_fond_que_le_fil(cx: &mut TestAppContext) {
    use inser_ui::tokens::ThemeChoice;
    let (window, _) = new_session(cx);
    for theme in ThemeChoice::ALL {
        cx.update(|cx| inser_ui::appearance::set(cx, |a| a.theme = theme));
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            let surface = w.find("quick-start").bounds().size;
            let scale = w.scale_factor();
            let thread: gpui_kit::Background = ThreadTheme::get(cx).background.into();
            assert!(w.painted_quads().iter().any(|q| {
                q.background == thread && q.bounds.size == surface.scale(scale)
            }), "le fond de la nouvelle session diffère de celui du fil en {theme:?}");
        }).unwrap();
    }
}

fn paste(cx: &mut TestAppContext, item: ClipboardItem) -> (AnyWindowHandle, MockHarness) {
    let (window, mock) = new_session(cx);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        cx.write_to_clipboard(item);
        w.dispatch_action(Box::new(gpui_kit::base::input::Paste), cx);
    }).unwrap();
    cx.run_until_parked();
    assert!(mock.calls_to("harness_start").is_empty());
    assert!(mock.calls_to("harness_send").is_empty());
    (window, mock)
}

fn send_once(cx: &mut TestAppContext, window: AnyWindowHandle, mock: &MockHarness, expected: Draft) {
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(DraftsStore::global(cx).read(cx).draft(NEW_DRAFT), expected);
        assert!(mock.calls_to("harness_start").is_empty());
        assert!(mock.calls_to("harness_send").is_empty());
        w.press("enter", cx);
    }).unwrap();
    cx.run_until_parked();
    mock.settle();
    cx.run_until_parked();
    let starts = mock.calls_to("harness_start");
    assert_eq!(starts.len(), 1);
    assert!(mock.calls_to("harness_send").is_empty());
    assert_eq!(starts[0]["consigne"], expected.text);
    let files = starts[0]["attachments"].as_array().expect("pièces jointes");
    assert_eq!(files.len(), expected.files.len());
    for (sent, draft) in files.iter().zip(&expected.files) {
        assert_eq!(sent["name"], draft.name);
        assert_eq!(sent["content"], draft.content);
    }
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(DraftsStore::global(cx).read(cx).draft(NEW_DRAFT), empty_draft());
        let store = AgentsStore::global(cx);
        let s = store.read(cx);
        let rows = build_rows(&s.logs[&s.shown_panes()[0]].entries, false);
        let users: Vec<_> = rows.iter().filter_map(|row| match row {
            Row::User(user) => Some(split_attachments(&user.text)),
            _ => None,
        }).collect();
        assert_eq!(users.len(), 1, "une seule bulle utilisateur");
        let (text, files) = &users[0];
        assert_eq!(text, &expected.text);
        assert!(files.iter().map(|f| &f.name).eq(expected.files.iter().map(|f| &f.name)));
    }).unwrap();
}

#[gpui_kit::test]
fn b07_coller_trois_lignes_attend_entree(cx: &mut TestAppContext) {
    let text = "e2e-B07 collé-un\ncollé-deux\ncollé-trois-B07";
    let (window, mock) = paste(cx, ClipboardItem::new_string(text.into()));
    send_once(cx, window, &mock, Draft::text(text));
}

fn bash_draft(cx: &mut TestAppContext, text: &str, repo: Option<&str>) -> (AnyWindowHandle, MockHarness) {
    let (window, mock) = paste(cx, ClipboardItem::new_string(text.into()));
    cx.update(|cx| {
        TaskDefaultsStore::global(cx).update(cx, |d, cx| {
            d.set_mode(PermissionMode::Auto, cx);
            d.set_placement(Placement::Folder, cx);
        });
        AgentsStore::global(cx).update(cx, |s, cx| {
            s.rpc_protocol = Some(4);
            s.bash = true;
            s.new_session(repo.map(str::to_owned), cx);
        });
    });
    cx.run_until_parked();
    (window, mock)
}

#[gpui_kit::test]
fn bash_entree_sans_projet_garde_le_brouillon(cx: &mut TestAppContext) {
    let text = "Ne pas envoyer sans projet.";
    let (window, mock) = bash_draft(cx, text, None);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.press("enter", cx);
    }).unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        assert_eq!(DraftsStore::global(cx).read(cx).draft(NEW_DRAFT), Draft::text(text));
        assert!(AgentsStore::global(cx).read(cx).shown_panes().is_empty());
    });
    assert!(mock.calls_to("harness_start").is_empty());
    assert!(mock.calls_to("harness_send").is_empty());
}

/// Depuis Bash 0.3.0, une session sans projet part comme avec le Kernel.
#[gpui_kit::test]
fn bash_sans_projet_part_quand_le_harness_l_accepte(cx: &mut TestAppContext) {
    let (window, mock) = bash_draft(cx, "Bonjour", None);
    cx.update(|cx| AgentsStore::global(cx).update(cx, |s, cx| {
        s.bash_no_project = true;
        cx.notify();
    }));
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.press("enter", cx);
    }).unwrap();
    cx.run_until_parked();
    let calls = mock.calls_to("harness_start");
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["placement"], "folder");
}

#[cfg(not(target_os = "linux"))]
#[gpui_kit::test]
fn bash_dialogue_distant_garde_tab_et_les_raccourcis_dans_le_formulaire(cx: &mut TestAppContext) {
    let text = "À conserver pendant le choix.";
    let (window, mock) = bash_draft(cx, text, None);
    let store = cx.update(AgentsStore::global);
    store.update(cx, |s, cx| s.set_adding_project(true, cx));
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(store.read(cx).adding_project);
        let palette = inser_ui::keys::keystrokes_for("ctrl-k", cfg!(target_os = "macos"));
        w.press(&palette, cx);
        assert!(!store.read(cx).palette_open, "la palette s'ouvre derrière le dialogue");
        w.press("enter", cx);
        assert!(store.read(cx).adding_project);
        assert_eq!(store.read(cx).draft_repo, None);
        w.input("/home/moi/éditeur de code", cx);
        let path = w.focused(cx).expect("dossier Linux");
        w.press("tab", cx);
        assert_eq!(w.find("add-project-submit").focused(), Some(true));
        w.press("tab", cx);
        assert_eq!(w.find("add-project-close").focused(), Some(true));
        w.press(&palette, cx);
        assert!(!store.read(cx).palette_open);
        w.press("tab", cx);
        assert!(path.is_focused(w));
        w.press("shift-tab", cx);
        assert_eq!(w.find("add-project-close").focused(), Some(true));
        w.press("shift-tab", cx);
        assert_eq!(w.find("add-project-submit").focused(), Some(true));
        w.press("enter", cx);
    }).unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        assert!(!store.read(cx).adding_project);
        assert_eq!(store.read(cx).draft_repo.as_deref(), Some("/home/moi/éditeur de code"));
        assert_eq!(DraftsStore::global(cx).read(cx).draft(NEW_DRAFT), Draft::text(text));
        assert!(mock.calls_to("harness_start").is_empty());
    });
}

#[gpui_kit::test]
fn dialogue_projet_local_tab_revient_au_choix_des_actions(cx: &mut TestAppContext) {
    let (window, _) = paste(cx, ClipboardItem::new_string("À conserver".into()));
    let store = cx.update(AgentsStore::global);
    let input = cx.update_window(window, |_, w, cx| w.focused(cx).unwrap()).unwrap();
    store.update(cx, |s, cx| s.set_adding_project(true, cx));
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        let choices = w.focused(cx).unwrap();
        w.press("tab", cx);
        assert_eq!(w.find("add-project-close").focused(), Some(true));
        w.press("shift-tab", cx);
        assert!(choices.is_focused(w), "les choix du projet sont de nouveau accessibles aux flèches");
        w.press("escape", cx);
    }).unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(!store.read(cx).adding_project);
        assert!(input.is_focused(w));
    }).unwrap();
}

#[gpui_kit::test]
fn bash_refus_tardif_restitue_le_projet_le_plan_et_le_worktree(cx: &mut TestAppContext) {
    use std::sync::{Arc, Mutex};
    let text = "Analyse le dépôt, sans le modifier.";
    let project = "/home/moi/éditeur de code";
    let (window, mock) = bash_draft(cx, text, Some(project));
    let (tx, rx) = futures::channel::oneshot::channel::<()>();
    let waiting = Mutex::new(Some(rx));
    mock.set_override("harness_start", Some(Arc::new(move |_, _| {
        let response = waiting.lock().unwrap().take().expect("un seul démarrage");
        Box::pin(async move {
            response.await.unwrap();
            Err("Bash worktree placement needs a Git repository".into())
        })
    })));
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("Dossier").selected(), Some(true));
        assert_eq!(w.find("Dossier").label(), Some("Folder"));
        w.click("Worktree", cx);
        w.click("quick-start-mode", cx);
        w.click(("mode", 1usize), cx);
        assert_eq!(w.find("quick-start-mode").label(), Some("Plan"));
        assert_eq!(w.find("Worktree").selected(), Some(true));
        w.press("enter", cx);
    }).unwrap();
    cx.run_until_parked();
    let starts = mock.calls_to("harness_start");
    assert_eq!(starts.len(), 1);
    assert_eq!(starts[0]["permissionMode"], "plan");
    assert_eq!(starts[0]["placement"], "worktree");
    assert_eq!(starts[0]["repo"], project);
    // Laisser le volet provisoire se monter avant la réponse distante.
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(AgentsStore::global(cx).read(cx).shown_panes().len(), 1);
    }).unwrap();
    tx.send(()).unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        let store = AgentsStore::global(cx);
        assert!(store.read(cx).shown_panes().is_empty());
        assert_eq!(store.read(cx).draft_repo.as_deref(), Some(project));
        assert_eq!(DraftsStore::global(cx).read(cx).draft(NEW_DRAFT), Draft::text(text));
        assert_eq!((w.find("quick-start-mode").label(), w.find("Worktree").selected()), (Some("Plan"), Some(true)));
    }).unwrap();
    assert_eq!(mock.calls_to("harness_start").len(), 1);
}

#[gpui_kit::test]
fn d05_coller_un_chemin_joint_le_fichier_au_message(cx: &mut TestAppContext) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../e2e/fixtures/note-e2e.txt");
    let file = draft_file("note-e2e.txt", include_bytes!("../../../../e2e/fixtures/note-e2e.txt"));
    let item = ClipboardItem { entries: vec![ClipboardEntry::ExternalPaths(ExternalPaths([path].into_iter().collect()))] };
    let (window, mock) = paste(cx, item);
    let text = "e2e-D05 résume la pièce jointe";
    let mut draft = Draft { text: String::new(), files: vec![file] };
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(DraftsStore::global(cx).read(cx).draft(NEW_DRAFT), draft);
        w.input(text, cx);
    }).unwrap();
    cx.run_until_parked();
    draft.text = text.into();
    send_once(cx, window, &mock, draft);
}
