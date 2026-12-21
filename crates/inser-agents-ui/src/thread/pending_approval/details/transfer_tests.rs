use std::sync::{Arc, Mutex};

use futures::channel::oneshot;
use gpui_kit::{AnyWindowHandle, TestAppContext, test::TestWindowExt as _};
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::harness::{
    HarnessClient,
    mock::{MockHarness, MockOptions},
    set_harness_client,
};
use inser_agents::persist::{Storage, set_storage};
use inser_agents::store::HarnessLink;
use serde_json::{Value, json};

use super::*;

const ID: &str = "card-1";
const VAULT: &str = "harness_secret_value_set";
const ANSWER: &str = "harness_answer";
const DUMMY: &str = "fixture-only";
const REASON: &str = "Check which service receives this request.";

fn setup(cx: &mut TestAppContext) -> (Entity<AgentsStore>, MockHarness) {
    let mock = MockHarness::new(MockOptions::instant());
    let store = cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        crate::init(cx);
        set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
        let store = cx.new(|_| {
            let mut s = AgentsStore::empty();
            s.link = HarnessLink::Ready;
            s.denial_note_protocol = Some(1);
            s.cards.insert(
                ID.into(),
                serde_json::from_value(json!({
                    "id": ID, "taskId":"session", "turn":1, "kind":"host_call",
                    "name":"secret.call", "groupable":false, "summary":"Call the service",
                    "secretRequest":{"identity":"demo", "hosts":["example.test"]}
                }))
                .unwrap(),
            );
            s
        });
        AgentsStore::set_global(cx, store.clone());
        store
    });
    (store, mock)
}

fn open(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<PendingApproval>) {
    cx.update(|cx| {
        let card = AgentsStore::global(cx).read(cx).cards[ID].clone();
        gpui_kit::open_window(Default::default(), cx, |w, cx| {
            cx.new(|cx| PendingApproval::new(card, None, w, cx))
        })
        .unwrap()
    })
}

fn enter_value(view: &Entity<PendingApproval>, value: &str, w: &mut Window, cx: &mut App) {
    w.render_frame(cx);
    let input = view.read(cx).value.as_ref().unwrap();
    assert!(input.read(cx).value().is_empty());
    w.focus(&input.focus_handle(cx), cx);
    w.render_frame(cx);
    w.input(value, cx);
    assert!(
        !view
            .read(cx)
            .value
            .as_ref()
            .unwrap()
            .read(cx)
            .value()
            .is_empty()
    );
}

fn close(window: AnyWindowHandle, view: Entity<PendingApproval>, cx: &mut TestAppContext) {
    drop(view);
    cx.update_window(window, |_, w, _| w.remove_window())
        .unwrap();
}

#[gpui_kit::test]
fn le_motif_suit_la_carte_sans_secret_ni_decision(cx: &mut TestAppContext) {
    let (_, mock) = setup(cx);
    let (source, old) = open(cx);
    cx.update_window(source, |_, w, cx| {
        enter_value(&old, DUMMY, w, cx);
        w.click("approval-more-trigger", cx);
        w.click("approval-with-note", cx);
        w.input(REASON, cx);
    })
    .unwrap();
    close(source, old, cx);
    let (target, new) = open(cx);
    cx.update_window(target, |_, w, cx| {
        w.render_frame(cx);
        let view = new.read(cx);
        let note = &view.editor.as_ref().unwrap().input;
        assert_eq!(note.read(cx).value().as_ref(), REASON);
        assert!(!note.focus_handle(cx).is_focused(w));
        assert!(view.value.as_ref().unwrap().read(cx).value().is_empty());
        assert!(!view.secret.filled);
        assert_ne!(w.find("approval-note-send").disabled(), Some(true));
        w.click("approval-note-cancel", cx);
    })
    .unwrap();
    close(target, new, cx);
    let (back, _) = open(cx);
    cx.update_window(back, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("approval-note").is_none());
        w.click("approval-more-trigger", cx);
        w.click("approval-with-note", cx);
        assert_eq!(w.find("approval-note-send").disabled(), Some(true));
    })
    .unwrap();
    cx.run_until_parked();
    assert!(mock.calls_to(ANSWER).is_empty());
    assert!(mock.calls_to(VAULT).is_empty());
}

#[gpui_kit::test]
fn un_id_reutilise_ne_recupere_pas_le_motif(cx: &mut TestAppContext) {
    let (store, mock) = setup(cx);
    for change in ["turn", "epoch", "closed"] {
        let (source, old) = open(cx);
        cx.update_window(source, |_, w, cx| {
            w.render_frame(cx);
            w.click("approval-more-trigger", cx);
            w.click("approval-with-note", cx);
            w.input(REASON, cx);
        })
        .unwrap();
        close(source, old, cx);
        let card = cx.update(|cx| {
            store.update(cx, |s, cx| {
                let card = s.cards[ID].clone();
                match change {
                    "turn" => s.cards[ID].turn += 1,
                    "epoch" => s.epoch += 1,
                    _ => {
                        s.cards.shift_remove(ID);
                    }
                }
                cx.notify();
                card
            })
        });
        if change == "closed" {
            cx.update(|cx| {
                store.update(cx, |s, cx| {
                    s.cards.insert(ID.into(), card);
                    cx.notify();
                })
            });
        }
        let (target, view) = open(cx);
        cx.update_window(target, |_, w, cx| {
            w.render_frame(cx);
            assert!(view.read(cx).editor.is_none(), "{change}");
            assert!(w.try_find("approval-note").is_none());
        })
        .unwrap();
        close(target, view, cx);
    }
    assert!(mock.calls_to(ANSWER).is_empty());
}

#[gpui_kit::test]
fn la_meme_vue_reinitialise_ses_champs_apres_changement_de_store(cx: &mut TestAppContext) {
    let (store, mock) = setup(cx);
    let (window, view) = open(cx);
    cx.update_window(window, |_, w, cx| {
        enter_value(&view, DUMMY, w, cx);
        w.click("approval-more-trigger", cx);
        w.click("approval-with-note", cx);
        w.input(REASON, cx);
    })
    .unwrap();
    cx.update(|cx| {
        let card = store.read(cx).cards[ID].clone();
        let other = cx.new(|_| {
            let mut s = AgentsStore::empty();
            s.link = HarnessLink::Ready;
            s.denial_note_protocol = Some(1);
            s.cards.insert(ID.into(), card);
            s
        });
        AgentsStore::set_global(cx, other);
        view.update(cx, |_, cx| cx.notify());
    });
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("approval-note").is_none());
        assert!(w.try_find("approve-deny").is_some());
        assert!(
            view.read(cx)
                .value
                .as_ref()
                .unwrap()
                .read(cx)
                .value()
                .is_empty()
        );
        assert!(!view.read(cx).secret.filled);
    })
    .unwrap();
    assert!(mock.calls_to(ANSWER).is_empty());
    assert!(mock.calls_to(VAULT).is_empty());
}

#[gpui_kit::test]
fn coordinateur_et_travailleur_partagent_le_motif_mais_pas_le_champ(cx: &mut TestAppContext) {
    let (_, mock) = setup(cx);
    let (a, first) = open(cx);
    let (b, second) = open(cx);
    cx.update_window(a, |_, w, cx| {
        w.render_frame(cx);
        w.click("approval-more-trigger", cx);
        w.click("approval-with-note", cx);
        w.input(REASON, cx);
    })
    .unwrap();
    cx.update_window(b, |_, w, cx| {
        w.render_frame(cx);
        let input = &second.read(cx).editor.as_ref().unwrap().input;
        assert_ne!(input, &first.read(cx).editor.as_ref().unwrap().input);
        assert_eq!(input.read(cx).value().as_ref(), REASON);
        w.focus(&input.focus_handle(cx), cx);
        w.render_frame(cx);
        w.input("!", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(a, |_, w, cx| {
        w.render_frame(cx);
        let note = first
            .read(cx)
            .editor
            .as_ref()
            .unwrap()
            .input
            .read(cx)
            .value();
        assert!(note.contains(REASON) && note.contains('!'));
        assert_eq!(
            note,
            second
                .read(cx)
                .editor
                .as_ref()
                .unwrap()
                .input
                .read(cx)
                .value()
        );
        mock.set_override(
            ANSWER,
            Some(Arc::new(move |params, _| {
                assert_eq!(
                    params,
                    json!({"cardId":ID, "decision":"deny", "scope":"once", "note":note.as_ref()})
                );
                Box::pin(async { Ok(json!({})) })
            })),
        );
        w.click("approval-note-send", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(b, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("approval-note").is_none());
    })
    .unwrap();
    assert_eq!(
        mock.calls_to(ANSWER),
        [json!({"cardId":ID, "decision":"deny", "scope":"once"})]
    );
    assert!(mock.calls_to(VAULT).is_empty());
}

fn hold_vault(mock: &MockHarness) -> oneshot::Sender<Result<Value, String>> {
    let (tx, rx) = oneshot::channel();
    let gate = Mutex::new(Some(rx));
    mock.set_override(
        VAULT,
        Some(Arc::new(move |_, _| {
            let rx = gate
                .lock()
                .unwrap()
                .take()
                .expect("un seul envoi au coffre");
            Box::pin(async move { rx.await.unwrap() })
        })),
    );
    tx
}

#[gpui_kit::test]
fn le_coffre_en_cours_et_son_erreur_suivent_la_carte(cx: &mut TestAppContext) {
    let (_, mock) = setup(cx);
    let pending = hold_vault(&mock);
    let (source, old) = open(cx);
    cx.update_window(source, |_, w, cx| {
        enter_value(&old, DUMMY, w, cx);
        w.click("approve-allow", cx);
        assert!(
            old.read(cx)
                .value
                .as_ref()
                .unwrap()
                .read(cx)
                .value()
                .is_empty()
        );
    })
    .unwrap();
    close(source, old, cx);
    let (target, new) = open(cx);
    cx.run_until_parked();
    cx.update_window(target, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("approve-allow").label(), Some("Sending to vault…"));
        assert_eq!(w.find("approve-allow").disabled(), Some(true));
        assert_eq!(w.find("approve-deny").disabled(), Some(true));
        assert!(
            new.read(cx)
                .value
                .as_ref()
                .unwrap()
                .read(cx)
                .value()
                .is_empty()
        );
        w.click("approve-allow", cx);
    })
    .unwrap();
    pending.send(Err(format!("Denied {DUMMY}"))).unwrap();
    cx.run_until_parked();
    cx.update_window(target, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("approval-refused").label(), Some("Denied ***"));
        assert_ne!(w.find("approve-allow").disabled(), Some(true));
        assert!(
            new.read(cx)
                .value
                .as_ref()
                .unwrap()
                .read(cx)
                .value()
                .is_empty()
        );
    })
    .unwrap();
    assert_eq!(mock.calls_to(VAULT).len(), 1);
    assert!(mock.calls_to(ANSWER).is_empty());
}

#[gpui_kit::test]
fn une_erreur_non_expurgee_ne_suit_pas_la_demande(cx: &mut TestAppContext) {
    let (_, mock) = setup(cx);
    let pending = hold_vault(&mock);
    let (source, old) = open(cx);
    cx.update_window(source, |_, w, cx| {
        enter_value(&old, "xyz", w, cx);
        w.click("approve-allow", cx);
    })
    .unwrap();
    close(source, old, cx);
    pending.send(Err("raw error xyz".into())).unwrap();
    cx.run_until_parked();
    let (target, _) = open(cx);
    cx.update_window(target, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(
            w.find("approval-refused").label(),
            Some("The vault could not save the value. Check it and try again.")
        );
    })
    .unwrap();
    assert!(mock.calls_to(ANSWER).is_empty());
}

#[gpui_kit::test]
fn le_retour_du_coffre_repond_une_fois_au_bon_harness(cx: &mut TestAppContext) {
    let (store, mock) = setup(cx);
    for reconnect in [true, false] {
        let pending = hold_vault(&mock);
        let (source, old) = open(cx);
        cx.update_window(source, |_, w, cx| {
            enter_value(&old, DUMMY, w, cx);
            w.click("approve-allow", cx);
        })
        .unwrap();
        close(source, old, cx);
        if reconnect {
            cx.update(|cx| {
                store.update(cx, |s, cx| {
                    s.epoch += 1;
                    cx.notify();
                })
            });
        }
        let (target, new) = open(cx);
        pending
            .send(Ok(json!({
                "file":"demo.json", "state":"ready", "identities":[], "vault":"keychain"
            })))
            .unwrap();
        cx.run_until_parked();
        close(target, new, cx);
        if reconnect {
            assert!(mock.calls_to(ANSWER).is_empty());
        } else {
            assert_eq!(
                mock.calls_to(ANSWER),
                [json!({"cardId":ID, "decision":"allow", "scope":"once"})]
            );
        }
    }
}
