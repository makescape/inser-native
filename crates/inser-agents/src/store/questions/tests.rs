use super::*;
use crate::harness::mock::{MockHarness, MockOptions};
use crate::persist::{Storage, set_storage};
use gpui_kit::TestAppContext;
use inser_core::harness::service::Connection;
use serde_json::json;
use std::sync::Arc;

const ID: &str = "desk-211";
const QUESTION: &str = "question-1209";

fn request() -> QuestionRequest {
    serde_json::from_value(json!({
        "id": QUESTION, "taskId": ID, "turn": 1, "questions": [
            {"id":"couleur","header":"Teinte","question":"Quelle couleur ?", "options":[
                {"label":"Bleu","description":""},{"label":"Vert","description":""}]}
        ]
    })).unwrap()
}

fn setup(cx: &mut TestAppContext) -> (Entity<AgentsStore>, MockHarness) {
    let host = MockHarness::new(MockOptions::instant());
    host.set_override("harness_question_left", Some(Arc::new(|_, _| Box::pin(async {
        Ok(serde_json::to_value(request()).unwrap())
    }))));
    let store = cx.update(|cx| {
        set_storage(cx, Storage::memory());
        set_harness_client(cx, Some(HarnessClient::new(host.clone())));
        let mut s = AgentsStore::empty();
        let status: HarnessStatus = serde_json::from_value(json!({
            "available":true, "rpcProtocol":4, "version":"orcharness-kernel dev", "dataDir":"/profil-211"
        })).unwrap();
        s.link = HarnessLink::Ready;
        s.connected = true;
        s.rpc_protocol = status.rpc_protocol;
        s.session_protocols.dormant_decision_protocol = Some(1);
        s.harness_methods = Some(HashSet::from(["harness_question_left".into()]));
        s.learn_steering_profile(Some(&status));
        s.service_link = Some(Connection { generation: 1, cursor: 0, writer: true, interrupted: false, uncertain: 0 });
        s.tasks.insert(ID.into(), serde_json::from_value(json!({
            "taskId":ID, "repo":"/projet", "engine":"claude", "state":"closed"
        })).unwrap());
        cx.new(|_| s)
    });
    (store, host)
}

#[gpui_kit::test]
async fn la_question_est_lisible_avant_le_droit_de_repondre_et_le_brouillon_reste_prive(cx: &mut TestAppContext) {
    let (store, host) = setup(cx);
    for method in ["harness_transcript", "harness_journal"] {
        host.set_override(method, Some(Arc::new(|_, _| Box::pin(async { Ok(json!([])) }))));
    }
    store.update(cx, |s, cx| {
        s.questions.insert(QUESTION.into(), request());
        let mut d = QuestionDraft::open(request(), s, cx);
        d.replies[0].choices.insert(2);
        d.replies[0].other = "JADE".into();
        d.save(s, cx);
        assert_eq!(d.warning(), None);
        s.clear_questions();
        s.service_link.as_mut().unwrap().writer = false;
        s.load_transcript(ID, false, cx)
    }).await;
    cx.run_until_parked();
    store.update(cx, |s, cx| {
        assert_eq!(s.question_for(ID), Some(&request()));
        assert!(!s.dormant_decisions_offered());
        assert_eq!(QuestionDraft::open(request(), s, cx).count(), 0);
        s.answer_question(QUESTION, QuestionAnswers::new(), cx)
    }).await;
    assert!(host.calls_to("harness_answer_question").is_empty());
    store.update(cx, |s, cx| {
        s.link = HarnessLink::Connecting { attempt: 1 };
        s.connected = false;
        s.service_link.as_mut().unwrap().writer = true;
        assert!(!s.dormant_decisions_offered());
        let empty = QuestionDraft::open(request(), s, cx);
        assert_eq!(empty.count(), 0);
        s.link = HarnessLink::Ready;
        s.connected = true;
        assert!(s.dormant_decisions_offered());
        assert!(!empty.current(s));
        assert_eq!(QuestionDraft::open(request(), s, cx).replies[0].other, "JADE");
        s.load_transcript(ID, false, cx)
    }).await;
    cx.run_until_parked();
    assert_eq!(host.calls_to("harness_transcript").len(), 1);
    assert_eq!(host.calls_to("harness_question_left"), [json!({"taskId":ID})]);
    for method in ["harness_answer_question", "harness_resume", "harness_send"] {
        assert!(host.calls_to(method).is_empty());
    }
}

#[gpui_kit::test]
async fn la_relecture_tardive_ne_ressuscite_pas_la_question(cx: &mut TestAppContext) {
    for change in 0..6 {
        let (store, _) = setup(cx);
        store.update(cx, |s, cx| {
            let pending = s.refresh_left_question(ID, cx);
            match change {
                0 => s.close_question(ID, QUESTION, cx),
                1 => s.rt.generation += 1,
                2 => s.bash = true,
                3 => s.tasks.get_mut(ID).unwrap().state = TaskState::Starting,
                4 => s.session_protocols.dormant_decision_protocol = None,
                _ => set_harness_client(cx, None),
            }
            pending
        }).await;
        store.update(cx, |s, _| assert!(s.questions.is_empty(), "cas {change}"));
    }
}

#[gpui_kit::test]
async fn une_question_de_la_projection_precedente_est_retiree_sur_absence_confirmee(cx: &mut TestAppContext) {
    let (store, host) = setup(cx);
    host.set_override("harness_question_left", Some(Arc::new(|_, _| Box::pin(async { Ok(serde_json::Value::Null) }))));
    store.update(cx, |s, cx| {
        s.questions.insert(QUESTION.into(), request());
        s.service_link.as_mut().unwrap().writer = false;
        s.refresh_left_question(ID, cx)
    }).await;
    store.update(cx, |s, _| assert!(s.questions.is_empty()));
}

#[gpui_kit::test]
async fn pas_de_relecture_sur_hote_non_annonce_ou_deconnecte(cx: &mut TestAppContext) {
    for case in 0..6 {
        let (store, host) = setup(cx);
        store.update(cx, |s, cx| {
            match case {
                0 => s.harness_methods = None,
                1 => s.rpc_protocol = Some(3),
                2 => s.session_protocols.dormant_decision_protocol = None,
                3 => s.bash = true,
                4 => s.link = HarnessLink::Lost { reason: "arrêt".into(), attempts: None },
                _ => s.tasks.get_mut(ID).unwrap().state = TaskState::Running,
            }
            s.refresh_left_question(ID, cx)
        }).await;
        assert!(host.calls_to("harness_question_left").is_empty(), "cas {case}");
    }
}

#[gpui_kit::test]
async fn seule_la_derniere_lecture_compte_meme_si_la_question_est_absente(cx: &mut TestAppContext) {
    use futures::channel::oneshot;
    use parking_lot::Mutex;

    let (store, host) = setup(cx);
    let (release, wait) = oneshot::channel::<()>();
    let waiting = Mutex::new(Some(wait));
    host.set_override("harness_question_left", Some(Arc::new(move |_, _| {
        let wait = waiting.lock().take();
        Box::pin(async move {
            if let Some(wait) = wait {
                wait.await.unwrap();
                Ok(serde_json::to_value(request()).unwrap())
            } else {
                Ok(serde_json::Value::Null)
            }
        })
    })));
    let first = store.update(cx, |s, cx| s.refresh_left_question(ID, cx));
    cx.run_until_parked();
    store.update(cx, |s, cx| s.refresh_left_question(ID, cx)).await;
    release.send(()).unwrap();
    first.await;
    store.update(cx, |s, _| assert!(s.questions.is_empty()));
}
