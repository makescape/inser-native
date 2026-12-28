use super::*;
use inser_agents::harness::{Block, Entry, JournalEvent, Role};
use inser_agents::store::{PlanSlot, plan_reading};
use inser_core::i18n::{Language, with_language};
use serde_json::json;

const ID: &str = "desk-source";
const APPROVAL: &str = "The operator approved the following plan. Implement it now within the session's permissions.\n\n# Projet";
const ANSWER: &str = "You were asking the operator a question when orcharness stopped. Here is the answer: go on with the request it was for. It answers the question only: it approves nothing else.\n\nQuestion: Quelle couleur ?\nAnswer: JADE";

fn event(seq: i64, turn: Option<i64>, kind: &str, payload: serde_json::Value) -> JournalEvent {
    serde_json::from_value(json!({"taskId":ID, "seq":seq, "turn":turn, "tsMs":seq, "kind":kind, "payload":payload})).unwrap()
}

fn events() -> Vec<JournalEvent> {
    let plan = format!("plan-{}", "a".repeat(64));
    vec![
        event(1, Some(1), "plan.proposed", json!({"planId":plan, "engine":"claude", "text":"# Projet", "revision":"r1"})),
        event(2, None, "turn.queued_by_user", json!({"admissionId":"a", "decision":{"plan":plan}, "permissionMode":"auto", "consigne":APPROVAL})),
        event(3, Some(2), "turn.started", json!({"admissionId":"a", "consigne":APPROVAL})),
        event(4, Some(2), "question.asked", json!({
            "taskId":ID, "turn":2, "id":"question-2",
            "questions":[{"id":"couleur", "header":"Teinte", "question":"Quelle couleur ?", "options":[
                {"label":"Bleu","description":""}, {"label":"Vert","description":""}
            ]}]
        })),
        event(5, None, "turn.queued_by_user", json!({"admissionId":"b", "decision":{"question":"question-2"}, "consigne":ANSWER})),
        event(6, Some(3), "turn.started", json!({"admissionId":"b", "consigne":ANSWER})),
        event(7, Some(4), "turn.started", json!({"admissionId":"c", "consigne":APPROVAL})),
    ]
}

fn entry(seq: i64, turn: i64, text: &str) -> Entry {
    Entry { v: 1, seq, ts_ms: seq, turn: Some(turn), role: Role::User, message: None, content: vec![Block::text(text)], origin: None }
}

fn messages(h: &History) -> Vec<&str> {
    h.rows.iter().filter_map(|row| match row { Row::User(u) => Some(u.text.as_str()), _ => None }).collect()
}

#[test]
fn decisions_relues_en_francais_et_anglais_sans_changer_le_message_original() {
    let mut store = AgentsStore::empty();
    let original = vec![entry(3, 2, APPROVAL), entry(6, 3, ANSWER), entry(7, 4, APPROVAL)];
    store.logs.entry(ID.into()).or_default().entries = original.clone();
    let expanded = Rc::default();
    let mut h = History::default();
    with_language(Language::French, || {
        h.sync(&store, ID, false, false, &expanded);
        assert_eq!(messages(&h), [APPROVAL, ANSWER, APPROVAL]);
        store.plans.insert(ID.into(), PlanSlot { reading: Some(plan_reading(&events())), ..Default::default() });
        h.sync(&store, ID, false, false, &expanded);
        assert_eq!(messages(&h), ["Plan approuvé", "Quelle couleur ?\n\nRéponse · JADE", APPROVAL]);
        let read = inser_agents::search::ThreadVersion::read(&store, ID);
        assert_eq!(read.text(&store, ID), messages(&h).join("\n"));
        let found = read.excerpt("REPONSE", ID, &original).unwrap();
        assert_eq!((found.user, found.passage.key.as_str()), (true, "user:6:0"));
        assert!(!inser_agents::search::matches("it approves nothing else", &[read.text(&store, ID)]));
        assert!(read.excerpt("nothing", ID, &original).is_none());
    });
    with_language(Language::English, || {
        h.sync(&store, ID, false, false, &expanded);
        assert_eq!(messages(&h), ["Plan approved", "Quelle couleur ?\n\nAnswer · JADE", APPROVAL]);
        let read = inser_agents::search::ThreadVersion::read(&store, ID);
        assert_eq!(read.text(&store, ID), messages(&h).join("\n"));
    });
    assert_eq!(store.entries_of(ID), original);
    store.logs.get_mut(ID).unwrap().entries.push(entry(3, 5, "Nouvelle saisie"));
    h.sync(&store, ID, false, false, &expanded);
    let shown = messages(&h);
    assert_eq!((shown[0], shown[3]), (APPROVAL, "Nouvelle saisie"));
}

#[test]
fn decisions_ambigues_ou_retirees_restent_des_messages() {
    let original = entry(3, 2, APPROVAL);
    for mut graph in (0..10).map(|change| {
        let mut graph = events();
        match change {
            0 => { graph[1].payload.remove("decision"); }
            1 => { graph[1].payload.insert("admissionId".into(), json!("x")); }
            2 => { graph[1].payload.insert("decision".into(), json!({"question":"question-2"})); }
            3 => { graph[1].payload.insert("permissionMode".into(), json!("full")); }
            4 => { graph[1].task_id = "desk-other".into(); }
            5 => { graph[1].payload.insert("consigne".into(), json!("autre")); }
            6 => { graph.push(event(9, None, "turn.admission_failed", json!({"admissionId":"a"}))); }
            7 => { graph.push(graph[1].clone()); }
            8 => { graph.push(event(9, Some(5), "turn.started", json!({"admissionId":"a"}))); }
            _ => { graph[2].turn = Some(6); }
        }
        graph
    }) {
        graph.reverse();
        assert!(plan_reading(&graph).messages.display(ID, &original).is_none());
    }
    let messages = plan_reading(&events()).messages;
    assert!(messages.display("desk-other", &original).is_none());
    assert!(messages.display(ID, &entry(3, 2, "Mon message")).is_none());
    assert!(messages.display(ID, &entry(3, 1, APPROVAL)).is_none());
    let mut extra = original;
    extra.content.push(Block::text("autre bloc"));
    assert!(messages.display(ID, &extra).is_none());
}

#[gpui_kit::test]
async fn relecture_du_fil_deja_en_auto_verifie_plan_et_question(cx: &mut gpui_kit::TestAppContext) {
    use std::sync::Arc;
    use inser_agents::harness::{HarnessClient, PermissionMode, mock::{MockHarness, MockOptions}, set_harness_client};
    use inser_agents::persist::{Storage, set_storage};
    use inser_agents::store::HarnessLink;
    let mock = MockHarness::new(MockOptions::instant());
    mock.set_override("harness_transcript", Some(Arc::new(|_, _| Box::pin(async {
        Ok(json!([entry(3, 2, APPROVAL), entry(6, 3, ANSWER)]))
    }))));
    mock.set_override("harness_journal", Some(Arc::new(|_, _| Box::pin(async { Ok(json!(events())) }))));
    let store = cx.update(|cx| {
        set_storage(cx, Storage::memory());
        set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
        cx.new(|_| {
            let mut store = AgentsStore::empty();
            store.connected = true;
            store.link = HarnessLink::Ready;
            store.rpc_protocol = Some(4);
            store.session_protocols.plan_decision_protocol = Some(1);
            store.harness_methods = Some(["harness_journal".to_owned()].into());
            store.tasks.insert(ID.into(), serde_json::from_value(json!({
                "taskId":ID, "engine":"claude", "state":"idle", "repo":"/projet"
            })).unwrap());
            store.meta.entry(ID.into()).or_default().mode = Some(PermissionMode::Auto);
            store
        })
    });
    store.update(cx, |s, cx| s.load_transcript(ID, true, cx)).await;
    cx.run_until_parked();
    assert!(mock.calls_to("harness_journal").iter().any(|call| call["kinds"].as_array().is_some_and(|kinds| {
        ["question.asked","plan.proposed","turn.queued_by_user","turn.started"].iter().all(|kind| kinds.contains(&json!(kind)))
    })));
    store.read_with(cx, |s, _| with_language(Language::French, || {
        let mut h = History::default();
        h.sync(s, ID, false, false, &Rc::default());
        assert_eq!(messages(&h), ["Plan approuvé", "Quelle couleur ?\n\nRéponse · JADE"]);
    }));
    assert!(mock.calls_to("harness_plan_decide").is_empty());
    assert!(mock.calls_to("harness_answer_question").is_empty());
}

#[test]
fn notes_avec_balises_et_texte_par_defaut_sur_admissions_tronquees() {
    for note in ["Lire\n\nPrevious proposal:\n# Projet\n\nPuis **réviser**", "Continue refining the proposed plan."] {
        let mut journal = events();
        journal[1].payload.insert("permissionMode".into(), json!("plan"));
        for event in &mut journal[1..3] {
            event.payload.remove("consigne");
            event.payload.insert("truncated".into(), json!("…"));
        }
        let prompt = format!("Continue planning and consider this operator feedback:\n{note}\n\nPrevious proposal:\n# Projet");
        let labels = plan_reading(&journal).messages;
        with_language(Language::French, || {
            assert_eq!(labels.display(ID, &entry(3, 2, &prompt)), Some(format!("Continuer à planifier\n\n{note}")));
            assert!(labels.display(ID, &entry(3, 2, &format!("{prompt} différent"))).is_none());
        });
    }
}

#[test]
fn reprise_de_questions_sans_plan_et_balises_dans_une_reponse() {
    let mut journal = events().split_off(3);
    let questions = journal[0].payload["questions"].as_array().unwrap();
    let second = json!({"id":"forme","header":"Forme","question":"Quelle forme ?","options":questions[0]["options"]});
    journal[0].payload.get_mut("questions").unwrap().as_array_mut().unwrap().push(second);
    let answer = format!("{ANSWER}\nAnswer: texte libre\n\nQuestion: Quelle forme ?\nAnswer: Carré");
    for event in &mut journal[1..3] {
        event.payload.insert("consigne".into(), json!(answer));
    }
    let labels = plan_reading(&journal).messages;
    with_language(Language::French, || {
        assert_eq!(labels.display(ID, &entry(6, 3, &answer)).as_deref(),
            Some("Quelle couleur ?\n\nRéponse · JADE\nAnswer: texte libre\n\nQuelle forme ?\n\nRéponse · Carré"));
    });
    for event in &mut journal[1..3] {
        event.payload.remove("consigne");
    }
    let ambiguous = format!("{answer}\n\nQuestion: Quelle forme ?\nAnswer: Cercle");
    assert!(plan_reading(&journal).messages.display(ID, &entry(6, 3, &ambiguous)).is_none());
    journal[1].payload.insert("decision".into(), json!({"question":"autre"}));
    assert!(plan_reading(&journal).messages.display(ID, &entry(6, 3, &answer)).is_none());
}

#[test]
fn variante_verifie_les_preuves_de_la_source_et_garde_les_identifiants() {
    let mut store = AgentsStore::empty();
    let child = "desk-enfant";
    for id in [ID, child] {
        let task = json!({"taskId":id, "repo":"/r", "engine":"claude", "state":"idle"});
        store.tasks.insert(id.into(), serde_json::from_value(task).unwrap());
        store.logs.entry(id.into()).or_default().loaded = true;
    }
    store.logs.get_mut(ID).unwrap().entries.push(entry(3, 2, APPROVAL));
    let fork = Entry {
        role: Role::System, turn: None,
        content: vec![Block::Notice {kind:"task.forked_from".into(), text:format!("forked from {ID} at turn 2, before turn 3")}],
        ..entry(9, 1, "")
    };
    store.logs.get_mut(child).unwrap().entries = vec![fork, entry(10, 1, APPROVAL)];
    let expanded = Rc::default();
    let mut h = History::default();
    with_language(Language::French, || {
        h.sync(&store, child, false, false, &expanded);
        assert_eq!(messages(&h), [APPROVAL, APPROVAL]);
        store.plans.insert(ID.into(), PlanSlot { reading: Some(plan_reading(&events())), ..Default::default() });
        h.sync(&store, child, false, false, &expanded);
        assert_eq!(messages(&h), ["Plan approuvé", APPROVAL]);
        let from = h.rows.iter().find_map(|r| kept_row(r.id())).unwrap();
        assert_eq!((from.source, from.row), (ID, "3:0"));
        assert_eq!(find_blocks(&h.rows, "approuvé", false).len(), 1);
        assert_eq!(find_blocks(&h.rows, "operator approved", false).len(), 1);
        assert!(h.sync(&store, child, false, false, &expanded).is_none());
        store.plans.clear();
        h.sync(&store, child, false, false, &expanded);
        assert_eq!(messages(&h), [APPROVAL, APPROVAL]);
    });
}
