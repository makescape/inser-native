//! US29 (DEV-INS-53) : l'objectif et ses limites partent avec la création, sans tour préalable.

use std::sync::Arc;

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext};
use inser_agents::compose::attachments::draft_file;
use inser_agents::compose::drafts::{DraftsStore, NEW_DRAFT};
use inser_agents::compose::storage::{LocalStore, set_local_store};
use serde_json::json;
use inser_agents::harness::mock::{MockHarness, MockOptions};
use inser_agents::harness::{HarnessClient, set_harness_client};
use inser_agents::persist::{Storage, set_storage};
use inser_agents::store::AgentsStore;

const GOAL_METHODS: [&str; 3] = ["harness_goal_set", "harness_goal_get", "harness_goal_control"];

fn settle(cx: &mut TestAppContext, mock: &MockHarness) {
    for _ in 0..6 {
        cx.run_until_parked();
        mock.settle();
    }
    cx.run_until_parked();
}

/// La vraie vue des agents sur la nouvelle session, l'hôte annonçant `methods`.
fn open(cx: &mut TestAppContext, mock: &MockHarness, methods: &[&str]) -> (AnyWindowHandle, Entity<AgentsStore>) {
    let (window, store) = cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
        inser_ui::mode::AppMode::set_agents(cx, true);
        inser_agents_ui::init(cx);
        crate::init(cx);
        let (window, view) = gpui_kit::open_window(Default::default(), cx, |w, cx| cx.new(|cx| crate::AgentsView::new(w, cx))).unwrap();
        (window, view.read(cx).store().clone())
    });
    settle(cx, mock);
    store.update(cx, |s, cx| {
        s.nav_open = false;
        s.context_open = false;
        s.goal_protocol = Some(1);
        s.harness_methods = Some(methods.iter().map(|m| m.to_string()).collect());
        s.new_session(None, cx);
    });
    settle(cx, mock);
    (window, store)
}

#[gpui_kit::test]
fn dev_ins_198_objectif_retrouve_en_nouvelle_session_meme_sous_bash(cx: &mut TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    let (window, store) = open(cx, &mock, &GOAL_METHODS);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.input("/goal", cx);
        w.press("enter", cx);
        w.render_frame(cx);
        w.input("MIRABELLE", cx);
    }).unwrap();
    settle(cx, &mock);
    let drafts = cx.update(DraftsStore::global);
    drafts.update(cx, |d, cx| {
        assert_eq!(d.draft(NEW_DRAFT).text, "MIRABELLE");
        assert!(d.flush(NEW_DRAFT, cx));
        d.reset(cx);
        d.load(cx);
    });
    let (window, quick) = cx.update(|cx| gpui_kit::open_window(Default::default(), cx, |w, cx| {
        cx.new(|cx| super::QuickStart::new(super::DraftSlot::Primary, w, cx))
    }).unwrap());
    assert_eq!(quick.read_with(cx, |q, cx| q.text(cx)), "MIRABELLE");
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("goal-chip").is_some(), "la relance a retiré la pastille");
    }).unwrap();
    store.update(cx, |s, cx| { s.bash = true; s.goal_protocol = None; cx.notify(); });
    settle(cx, &mock);
    cx.update_window(window, |_, w, cx| {
        quick.update(cx, |q, cx| q.focus(w, cx));
        w.render_frame(cx);
        w.press("enter", cx);
        w.render_frame(cx);
        assert!(w.try_find("goal-chip").is_some());
        assert!(w.find("goal-bash-draft").label().unwrap().contains("Bash"));
    }).unwrap();
    settle(cx, &mock);
    assert_eq!(drafts.read_with(cx, |d, _| d.draft(NEW_DRAFT).text), "MIRABELLE");
    assert!(mock.calls_to("harness_start").is_empty());
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click("goal-chip", cx);
        w.render_frame(cx);
        assert!(w.try_find("goal-chip").is_none());
        assert!(w.try_find("goal-bash-draft").is_none());
    }).unwrap();
    drafts.update(cx, |d, cx| {
        assert!(d.flush(NEW_DRAFT, cx));
        d.reset(cx);
        d.load(cx);
        assert_eq!(d.draft(NEW_DRAFT).text, "MIRABELLE");
        assert!(!d.goal_mode(NEW_DRAFT), "le retrait explicite doit survivre sans nouvelle frappe");
    });
    assert!(mock.calls_to("harness_start").is_empty());
}

#[gpui_kit::test]
fn dev_ins_271_retirer_goal_du_demarrage_bash_est_un_geste_local(cx: &mut TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    let (_, store) = open(cx, &mock, &[]);
    store.update(cx, |s, cx| {
        s.bash = true;
        s.bash_no_project = true;
        s.bash_composer = true;
        s.goal_protocol = None;
        cx.notify();
    });
    settle(cx, &mock);
    let drafts = cx.update(DraftsStore::global);
    let (window, quick) = cx.update(|cx| gpui_kit::open_window(Default::default(), cx, |w, cx| {
        cx.new(|cx| super::QuickStart::new(super::DraftSlot::Primary, w, cx))
    }).unwrap());
    for text in ["/goal", "/goal reprendre", "/goal /clear", "/goal !pwd", "/goal LISERON"] {
        cx.update_window(window, |_, w, cx| {
            quick.update(cx, |q, cx| {
                q.set_text(text, Some(text.len()), w, cx);
                q.focus(w, cx);
            });
            w.render_frame(cx);
            assert!(w.try_find("goal-remove-command").is_none());
            w.press("enter", cx);
            w.render_frame(cx);
            assert!(w.find("goal-refusal").label().unwrap().contains("Bash"), "{text}");
            assert_eq!(drafts.read(cx).draft(NEW_DRAFT).text, text);
            if text == "/goal LISERON" {
                w.click("goal-remove-command", cx);
                w.render_frame(cx);
                assert_eq!(quick.read(cx).text(cx), "LISERON");
                assert!(w.try_find("goal-refusal").is_none());
            } else {
                assert!(w.try_find("goal-remove-command").is_none(), "{text}");
            }
        }).unwrap();
    }
    settle(cx, &mock);
    assert!(store.read_with(cx, |s, _| s.is_bash()));
    assert!(mock.calls_to("harness_start").is_empty());
    assert!(mock.calls_to("harness_goal_set").is_empty());
    drafts.update(cx, |d, cx| {
        assert!(d.flush(NEW_DRAFT, cx));
        d.reset(cx);
        d.load(cx);
        assert_eq!(d.draft(NEW_DRAFT).text, "LISERON");
        assert!(!d.goal_mode(NEW_DRAFT));
    });
}

/// `/goal` arme la pastille, l'objectif saisi, Entrée : le dialogue de confirmation s'ouvre.
fn ask(cx: &mut TestAppContext, mock: &MockHarness, window: AnyWindowHandle, objective: &str) {
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.input("/goal", cx);
        w.press("enter", cx);
        w.render_frame(cx);
        w.input(objective, cx);
        w.press("enter", cx);
        w.render_frame(cx);
        assert!(w.try_find("goal-confirm-ok").is_some(), "dialogue de confirmation ouvert");
    })
    .unwrap();
    settle(cx, mock);
    assert!(mock.calls_to("harness_start").is_empty(), "rien ne part avant l'accord");
}

fn confirm(cx: &mut TestAppContext, mock: &MockHarness, window: AnyWindowHandle) {
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click("goal-confirm-ok", cx);
    })
    .unwrap();
    settle(cx, mock);
}

fn bounded(cx: &mut TestAppContext, mock: &MockHarness, lose_first: bool) -> (AnyWindowHandle, Entity<AgentsStore>) {
    let (window, store) = open(cx, mock, &GOAL_METHODS);
    store.update(cx, |s, _| {
        s.session_protocols.start_admission_protocol = Some(1);
        s.session_protocols.start_goal_protocol = Some(1);
    });
    let first = std::sync::atomic::AtomicBool::new(lose_first);
    mock.set_override("harness_start", Some(Arc::new(move |call, _| {
        let lose = first.swap(false, std::sync::atomic::Ordering::SeqCst);
        Box::pin(async move {
            if lose {
                return Err("harness stopped".into());
            }
            Ok(json!({"taskId": call["taskId"], "repo": call["repo"], "engine": call["engine"], "state": "starting"}))
        })
    })));
    (window, store)
}

#[gpui_kit::test]
fn dev_ins_198_objectif_refuse_retrouve_avec_sa_pastille(cx: &mut TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    let (window, _) = bounded(cx, &mock, false);
    mock.set_override("harness_start", Some(Arc::new(|_, _| Box::pin(async { Err("invalid goal".into()) }))));
    ask(cx, &mock, window, "MIRABELLE");
    confirm(cx, &mock, window);
    assert_eq!(mock.calls_to("harness_start").len(), 1);
    assert!(mock.calls_to("harness_send").is_empty());
    cx.update(DraftsStore::global).update(cx, |d, cx| {
        assert!(d.flush(NEW_DRAFT, cx));
        d.reset(cx);
        d.load(cx);
        assert_eq!(d.draft(NEW_DRAFT).text, "MIRABELLE");
        assert!(d.goal_mode(NEW_DRAFT));
    });
}

#[gpui_kit::test]
fn objectif_borne_depuis_la_nouvelle_session_sans_goal(cx: &mut TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    let (window, store) = bounded(cx, &mock, false);
    ask(cx, &mock, window, "Garde la release verte");
    // Les contrôles et limites de l'objectif borné sont proposés avant le départ.
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("goal-field-continuations").is_some(), "formulaire des limites");
    })
    .unwrap();
    confirm(cx, &mock, window);

    let starts = mock.calls_to("harness_start");
    assert_eq!(starts.len(), 1, "{starts:?}");
    assert_eq!(starts[0]["consigne"], "", "aucun premier tour en texte ordinaire");
    assert_eq!(starts[0]["goal"], json!({
        "objective": "Garde la release verte", "checks": [], "limits": {"continuations": 40, "seconds": 14400}
    }));
    assert!(starts[0]["idempotencyKey"].is_string());
    let id = starts[0]["taskId"].as_str().unwrap().to_string();
    assert!(store.read_with(cx, |s, _| s.tasks.contains_key(&id)), "défini sur la session démarrée");
    assert!(store.read_with(cx, |s, _| s.goals_confirmed.contains(&id)), "accord enregistré");
    assert!(mock.calls_to("harness_send").is_empty(), "aucun message `/goal` en plus");
    cx.update(DraftsStore::global).read_with(cx, |d, _| {
        assert!(d.draft(NEW_DRAFT).text.is_empty());
        assert!(!d.goal_mode(NEW_DRAFT), "le prochain brouillon est ordinaire");
    });

    // Une seconde confirmation (double clic tardif) ne relance rien.
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("goal-confirm-ok").is_none(), "dialogue refermé");
    })
    .unwrap();
    assert_eq!(mock.calls_to("harness_start").len(), 1);
    assert!(mock.calls_to("harness_goal_set").is_empty());
}

#[gpui_kit::test]
fn objectif_apres_reponse_perdue_garde_la_cle_et_les_bornes(cx: &mut TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    let (window, _) = bounded(cx, &mock, true);
    ask(cx, &mock, window, "Vérifie les tests");
    confirm(cx, &mock, window);
    let starts = mock.calls_to("harness_start");
    assert_eq!(starts.len(), 2);
    assert_eq!(starts[0], starts[1]);
    assert!(starts[0]["idempotencyKey"].is_string());
    assert!(mock.calls_to("harness_goal_set").is_empty());
}

#[gpui_kit::test]
fn une_capacite_perdue_ne_degrade_pas_un_objectif_en_message(cx: &mut TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    let (window, store) = bounded(cx, &mock, false);
    ask(cx, &mock, window, "Vérifie les tests");
    store.update(cx, |s, _| s.session_protocols.start_goal_protocol = None);
    confirm(cx, &mock, window);
    assert!(mock.calls_to("harness_start").is_empty());
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.find("goal-confirm-error").label().unwrap_or_default().contains("default goal limits"));
    }).unwrap();
}

#[gpui_kit::test]
fn un_objectif_borne_garde_les_pieces_et_le_dialogue_en_cas_de_refus(cx: &mut TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    let (window, _) = bounded(cx, &mock, false);
    ask(cx, &mock, window, "Vérifie les tests");
    let file = draft_file("note.txt", b"une note");
    cx.update(|cx| DraftsStore::global(cx).update(cx, |drafts, cx| {
        let mut draft = drafts.draft(NEW_DRAFT);
        draft.files.push(file.clone());
        drafts.set_draft(NEW_DRAFT, draft, cx);
    }));
    settle(cx, &mock);
    confirm(cx, &mock, window);
    assert!(mock.calls_to("harness_start").is_empty());
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(DraftsStore::global(cx).read(cx).draft(NEW_DRAFT).files, [file]);
        assert!(w.find("goal-confirm-error").label().unwrap_or_default().contains("attachments"));
    }).unwrap();
}

#[gpui_kit::test]
fn un_hote_qui_definit_seulement_apres_depart_annonce_les_limites_par_defaut(cx: &mut TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    let (window, store) = open(cx, &mock, &GOAL_METHODS);
    store.update(cx, |s, _| {
        s.goal_protocol = Some(2);
        s.session_protocols.start_admission_protocol = Some(1);
    });
    ask(cx, &mock, window, "Vérifie les tests");
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("goal-field-continuations").is_none());
        assert!(w.find("goal-confirm-error").label().unwrap_or_default().contains("default goal limits"));
    }).unwrap();
    confirm(cx, &mock, window);
    let starts = mock.calls_to("harness_start");
    assert_eq!(starts.len(), 1);
    assert_eq!(starts[0]["consigne"], "/goal Vérifie les tests");
    assert!(starts[0].get("goal").is_none());
    assert!(mock.calls_to("harness_goal_set").is_empty());
}

#[gpui_kit::test]
fn ancien_transport_garde_goal_depuis_la_nouvelle_session(cx: &mut TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    let (window, _) = open(cx, &mock, &["harness_goal_get", "harness_goal_control"]);
    ask(cx, &mock, window, "Garde la release verte");
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("goal-field-continuations").is_none(), "pas de formulaire sans harness_goal_set");
    })
    .unwrap();
    confirm(cx, &mock, window);
    let starts = mock.calls_to("harness_start");
    assert_eq!(starts.len(), 1, "{starts:?}");
    assert_eq!(starts[0]["consigne"], "/goal Garde la release verte");
    assert!(mock.calls_to("harness_goal_set").is_empty());
}
