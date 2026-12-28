use super::*;
use crate::harness::HarnessStatus;
use crate::persist::set_storage;
use crate::store::HarnessLink;
use gpui_kit::TestAppContext;
use serde_json::json;

#[gpui_kit::test]
async fn refus_conserve_et_reponse_acceptee_efface_le_brouillon(cx: &mut TestAppContext) {
    use std::sync::Arc;
    use crate::harness::{HarnessClient, mock::{MockHarness, MockOptions}, set_harness_client};
    use gpui_kit::AppContext as _;

    let mock = MockHarness::new(MockOptions::instant());
    let (store, key) = cx.update(|cx| {
        set_storage(cx, Storage::memory());
        set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
        let mut s = session("/a", &request());
        let task: crate::harness::TaskView = serde_json::from_value(json!({
            "taskId":"session-a", "repo":"/projet", "engine":"claude", "state":"closed"
        })).unwrap();
        s.tasks.insert(task.task_id.clone(), task);
        let key = key(&s.draft_profile(), "session-a");
        jade(&s, cx);
        (cx.new(|_| s), key)
    });
    let answers = QuestionAnswers::from([("couleur".to_owned(), vec!["JADE 🟢".to_owned()])]);
    mock.set_override("harness_answer_question", Some(Arc::new(|_, _| Box::pin(async { Err("session occupée".into()) }))));
    store.update(cx, |s, cx| s.answer_question("question-a", answers.clone(), cx)).await;
    store.update(cx, |s, cx| {
        assert!(s.question_error("question-a").is_some());
        assert_eq!(QuestionDraft::open(request(), s, cx).replies[0].other, "  JADE 🟢  ");
    });
    mock.set_override("harness_answer_question", Some(Arc::new(|_, _| Box::pin(async { Ok(serde_json::Value::Null) }))));
    store.update(cx, |s, cx| s.answer_question("question-a", answers, cx)).await;
    store.update(cx, |s, cx| {
        assert!(s.question_for("session-a").is_none());
        assert!(storage(cx).get(&key).is_none());
    });
}

fn request() -> QuestionRequest {
    serde_json::from_value(json!({
        "id":"question-a", "taskId":"session-a", "turn":7,
        "questions":[
            {"id":"couleur", "header":"Teinte", "question":"Quelle couleur ?", "options":[
                {"label":"Bleu","description":""}, {"label":"Vert","description":""}]},
            {"id":"formes", "header":"Formes", "question":"Quel motif ?", "multiSelect":true, "options":[
                {"label":"Carré","description":""}, {"label":"Rond","description":""}]}
        ]
    })).unwrap()
}

fn session(path: &str, request: &QuestionRequest) -> AgentsStore {
    let status: HarnessStatus = serde_json::from_value(json!({
        "available":true, "rpcProtocol":4, "version":"orcharness-kernel dev", "dataDir":path,
    })).unwrap();
    let mut store = AgentsStore::empty();
    store.link = HarnessLink::Ready;
    store.connected = true;
    store.rpc_protocol = status.rpc_protocol;
    store.learn_steering_profile(Some(&status));
    store.questions.insert(request.id.clone(), request.clone());
    store
}

fn jade(s: &AgentsStore, cx: &App) -> QuestionDraft {
    let mut d = QuestionDraft::open(request(), s, cx);
    d.replies[0].choices.insert(2);
    d.replies[0].other = "  JADE 🟢  ".into();
    d.replies[1].choices.extend([0, 1, 2]);
    d.page = 1;
    d.save(s, cx);
    d
}

#[gpui_kit::test]
fn retour_du_choix_multiple_inacheve_et_saisie_privee(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    cx.update(|cx| {
        let s = session("/dossier-prive", &request());
        set_storage(cx, Storage::dir(dir.path()));
        assert_eq!(jade(&s, cx).warning(), None);
        let path = storage(cx).key_path(&key(&s.draft_profile(), "session-a")).unwrap();
        let json = std::fs::read_to_string(&path).unwrap();
        for secret in ["dossier-prive", "question-a", "session-a", "Quelle couleur", "Vert"] {
            assert!(!json.contains(secret) && !path.file_name().unwrap().to_string_lossy().contains(secret));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o077, 0);
        }
        set_storage(cx, Storage::dir(dir.path()));
        let mut d = QuestionDraft::open(request(), &session("/dossier-prive", &request()), cx);
        assert_eq!(d.page, 1);
        assert_eq!(d.replies[0].other, "  JADE 🟢  ");
        assert_eq!(d.answers_through(0).unwrap()["couleur"], ["JADE 🟢"]);
        assert!(d.answers_through(1).is_err(), "Autre est coché et encore vide");
        d.replies[1].other = "Triangle".into();
        assert_eq!(d.answers_through(1).unwrap()["formes"], ["Carré", "Rond", "Triangle"]);
    });
}

#[gpui_kit::test]
fn autre_profil_tour_texte_ou_choix_ne_reprend_rien(cx: &mut TestAppContext) {
    cx.update(|cx| {
        set_storage(cx, Storage::memory());
        let mut s = session("/a", &request());
        let mut d = jade(&s, cx);
        for other in ["/b", ""] {
            assert_eq!(QuestionDraft::open(request(), &session(other, &request()), cx).count(), 0);
        }
        for change in 0..5 {
            let mut other = request();
            match change {
                0 => other.id.push('x'),
                1 => other.task_id.push('x'),
                2 => other.turn += 1,
                3 => other.questions[0].question.push('x'),
                _ => other.questions[0].options.swap(0, 1),
            }
            assert_eq!(QuestionDraft::open(other.clone(), &session("/a", &other), cx).count(), 0);
        }
        s.bash = true;
        assert_eq!(QuestionDraft::open(request(), &s, cx).count(), 0);
        s.bash = false;
        s.service_link = Some(inser_core::harness::service::Connection {
            writer: false, generation: 1, cursor: 0, interrupted: false, uncertain: 0,
        });
        assert_eq!(QuestionDraft::open(request(), &s, cx).count(), 0);
        s.service_link = None;
        s.rt.generation += 1;
        d.replies[0].other.clear();
        d.save(&s, cx);
        assert_eq!(QuestionDraft::open(request(), &s, cx).replies[0].other, "  JADE 🟢  ");
    });
}

#[gpui_kit::test]
fn deux_ecrivains_retard_refus_et_effacement_cible(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    cx.update(|cx| {
        set_storage(cx, Storage::dir(dir.path()));
        let s = session("/a", &request());
        let mut old = jade(&s, cx);
        let key = key(&s.draft_profile(), "session-a");
        let mut new = QuestionDraft::open(request(), &s, cx);
        {
            let _guard = storage(cx).guard(&key).unwrap();
            new.replies[0].other = "Récent".into();
            new.save(&s, cx);
            assert!(new.warning().is_some());
            assert_eq!(new.replies[0].other, "Récent");
            assert_eq!(QuestionDraft::open(request(), &s, cx).replies[0].other, "  JADE 🟢  ");
        }
        new.save(&s, cx);
        assert_eq!(new.warning(), None);
        old.replies[0].other = "Ancien".into();
        old.save(&s, cx);
        assert!(matches!(old.warning, Some(Warning::Conflict)));
        assert_eq!(QuestionDraft::open(request(), &s, cx).replies[0].other, "Récent");
        let mut replacement = request();
        replacement.turn += 1;
        let mut other = session("/a", &replacement);
        let mut answer = QuestionDraft::open(replacement.clone(), &other, cx);
        answer.replies[0].choices.insert(1);
        answer.save(&other, cx);
        s.forget_question_draft("session-a", Some(&request()), cx);
        assert_eq!(QuestionDraft::open(replacement, &other, cx).count(), 1);
        other.close_question("session-a", "question-a", cx);
        assert!(storage(cx).get(&key).is_none());
    });
}

#[gpui_kit::test]
fn brouillon_invalide_ou_trop_grand_et_echec_du_stockage(cx: &mut TestAppContext) {
    cx.update(|cx| {
        set_storage(cx, Storage::memory());
        let s = session("/a", &request());
        let key = key(&s.draft_profile(), "session-a");
        let mut d = jade(&s, cx);
        let storage = storage(cx);
        let before = storage.get(&key).unwrap();
        storage.set_failing(Some("disque plein"));
        d.replies[0].other = "Après".into();
        d.save(&s, cx);
        assert!(d.warning().is_some());
        assert_eq!(d.replies[0].other, "Après");
        storage.set_failing(None);
        d.replies[0].other = "x".repeat(MAX_BYTES + 1);
        d.save(&s, cx);
        assert!(d.warning().is_some());
        assert_eq!(storage.get(&key).unwrap(), before);
        for change in 0..5 {
            let mut data: serde_json::Value = serde_json::from_str(&before).unwrap();
            match change {
                0 => data["page"] = json!(2),
                1 => data["replies"][0]["choices"] = json!([0, 1]),
                2 => data["replies"][1]["choices"] = json!([99]),
                3 => data["replies"] = json!([]),
                _ => data["replies"][0]["other"] = json!("x".repeat(MAX_BYTES)),
            }
            storage.set_json(&key, &data).unwrap();
            let loaded = QuestionDraft::open(request(), &s, cx);
            assert_eq!((loaded.page, loaded.count()), (0, 0));
            assert!(loaded.warning().is_some());
        }
        s.forget_question_draft("session-a", None, cx);
        assert!(storage.get(&key).is_none());
    });
}
