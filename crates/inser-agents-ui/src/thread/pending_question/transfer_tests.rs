use std::sync::Arc;

use gpui_kit::{AnyWindowHandle, Focusable as _, TestAppContext, test::TestWindowExt as _};
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::harness::{
    HarnessClient,
    mock::{MockHarness, MockOptions},
    set_harness_client,
};
use inser_agents::persist::{Storage, set_storage};

use super::*;

type QuestionWindow = (AnyWindowHandle, Entity<PendingQuestion>);
const ANSWER: &str = "harness_answer_question";
const OTHER: (&str, usize) = ("question-choice", 4);

#[gpui_kit::test]
async fn d50_autre_retrouve_apres_reconnexion_sans_envoi(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mock = MockHarness::new(MockOptions::instant());
    mock.set_override("harness_status", Some(Arc::new(|_, _| Box::pin(async {
        Ok(serde_json::json!({"available":true, "rpcProtocol":4, "version":"orcharness-kernel dev", "dataDir":"/profil-d50"}))
    }))));
    let store = cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::dir(dir.path()));
        set_local_store(cx, LocalStore::memory());
        crate::init(cx);
        set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
        let store = cx.new(|_| {
            let mut s = AgentsStore::empty();
            s.liveness_ms = None;
            s
        });
        AgentsStore::set_global(cx, store.clone());
        store
    });
    let mut request = tests::request();
    request.questions.truncate(1);
    request.questions[0].question = "Quelle couleur préfères-tu ?".into();
    request.questions[0].options.truncate(2);
    request.questions[0].options[0].label = "Bleu".into();
    request.questions[0].options[1].label = "Vert".into();
    let other = ("question-choice", 2usize);
    for restored in [false, true] {
        let connect = store.update(cx, |s, cx| s.connect(cx));
        cx.run_until_parked();
        connect.await;
        cx.run_until_parked();
        let (window, view) = cx.update(|cx| {
            store.update(cx, |s, cx| {
                s.questions.insert(request.id.clone(), request.clone());
                cx.notify();
            });
            let draft = draft_for(&request, &store, cx);
            gpui_kit::open_window(Default::default(), cx, |w, cx| {
                cx.new(|cx| PendingQuestion::new(draft, store.clone(), None, w, cx))
            }).unwrap()
        });
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            if !restored {
                w.click(other, cx);
                w.input("JADE", cx);
            }
        }).unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find(other).checked(), Some(true), "reprise = {restored}");
            assert_eq!(view.read(cx).input.read(cx).value().as_ref(), "JADE");
            assert_eq!(w.find("question-next").label(), Some("Answer"));
            assert_ne!(w.find("question-next").disabled(), Some(true));
        }).unwrap();
        assert!(mock.calls_to(ANSWER).is_empty());
        store.update(cx, |s, cx| s.disconnect(cx));
        cx.run_until_parked();
        cx.update(|cx| {
            assert!(cx.global::<Drafts>().0.is_empty());
            set_storage(cx, Storage::dir(dir.path()));
        });
    }
}

fn shared(cx: &mut TestAppContext, count: usize) -> (QuestionWindow, QuestionWindow, MockHarness) {
    let mock = MockHarness::new(MockOptions::instant());
    mock.set_override(
        ANSWER,
        Some(Arc::new(|_, _| {
            Box::pin(async { Ok(serde_json::Value::Null) })
        })),
    );
    let (a, b) = cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        crate::init(cx);
        set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
        let mut request = tests::request();
        request.questions.truncate(count);
        let store = cx.new(|_| {
            let mut s = AgentsStore::empty();
            s.questions.insert(request.id.clone(), request.clone());
            s
        });
        AgentsStore::set_global(cx, store.clone());
        let open = |cx: &mut App| {
            let draft = draft_for(&request, &store, cx);
            gpui_kit::open_window(Default::default(), cx, |w, cx| {
                cx.new(|cx| PendingQuestion::new(draft, store.clone(), None, w, cx))
            })
            .unwrap()
        };
        (open(cx), open(cx))
    });
    cx.update_window(a.0, |_, w, cx| {
        w.render_frame(cx);
        w.click(OTHER, cx);
        w.input("Avant", cx);
    })
    .unwrap();
    cx.run_until_parked();
    (a, b, mock)
}

#[gpui_kit::test]
fn la_reponse_visible_dans_les_deux_fenetres_est_envoyee_une_fois(cx: &mut TestAppContext) {
    let ((a, left), (b, right), mock) = shared(cx, 1);
    cx.update_window(b, |_, w, cx| {
        w.render_frame(cx);
        let field = right.read(cx).input.clone();
        assert_eq!(field.read(cx).value().as_ref(), "Avant");
        w.focus(&field.focus_handle(cx), cx);
        w.render_frame(cx);
        w.press(
            if cfg!(target_os = "macos") {
                "cmd-a"
            } else {
                "ctrl-a"
            },
            cx,
        );
        w.input("Après", cx);
        assert_eq!(field.read(cx).value().as_ref(), "Après");
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(a, |_, w, cx| {
        w.render_frame(cx);
        let field = &left.read(cx).input;
        assert!(field.focus_handle(cx).is_focused(w));
        assert_eq!(field.read(cx).value().as_ref(), "Après");
        w.press("enter", cx);
    })
    .unwrap();
    cx.update_window(b, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("question-next").disabled(), Some(true));
        w.press("enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    let calls = mock.calls_to(ANSWER);
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0]["answers"],
        serde_json::json!({"unique": ["Après"]})
    );
}

#[gpui_kit::test]
fn un_changement_retarde_ne_recrit_pas_la_page_suivante(cx: &mut TestAppContext) {
    let ((_, left), (b, right), mock) = shared(cx, 2);
    cx.update_window(b, |_, w, cx| {
        w.render_frame(cx);
        w.click("question-next", cx);
        w.click(OTHER, cx);
        w.input("Suite", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        let input = left.read(cx).input.clone();
        input.update(cx, |_, cx| cx.emit(InputEvent::Change));
    });
    cx.run_until_parked();
    cx.update(|cx| {
        let d = left.read(cx).draft.read(cx);
        assert_eq!(d.page, 1);
        assert_eq!(d.replies[0].other, "Avant");
        assert_eq!(d.replies[1].other, "Suite");
        for view in [left, right] {
            assert_eq!(view.read(cx).input.read(cx).value().as_ref(), "Suite");
        }
    });
    assert!(mock.calls_to(ANSWER).is_empty());
}

#[gpui_kit::test]
fn un_changement_deja_en_attente_ne_remplace_pas_une_reponse_plus_recente(cx: &mut TestAppContext) {
    let ((a, left), (_, right), mock) = shared(cx, 1);
    cx.update_window(a, |_, w, cx| {
        let input = left.read(cx).input.clone();
        input.update(cx, |field, cx| {
            field.set_value("Ancienne frappe", w, cx);
            cx.emit(InputEvent::Change);
        });
        // Le brouillon a changé, mais sa notification arrive après le Change de l'ancien champ.
        let draft = right.read(cx).draft.clone();
        draft.update(cx, |d, cx| {
            d.replies[0].other = "Plus récent".into();
            cx.notify();
        });
    })
    .unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        assert_eq!(left.read(cx).draft.read(cx).replies[0].other, "Plus récent");
        for view in [left, right] {
            assert_eq!(view.read(cx).input.read(cx).value().as_ref(), "Plus récent");
        }
    });
    assert!(mock.calls_to(ANSWER).is_empty());
}
