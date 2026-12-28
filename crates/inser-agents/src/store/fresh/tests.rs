use super::*;
use crate::compose::storage::{LocalStore, set_local_store};

#[test]
fn fresh_context_en_veille_exige_le_descripteur_du_meme_hote() {
    for (bash, engine, expected) in [(false, "claude", Isolation::Kernel), (true, "claude-bash", Isolation::Bash)] {
        let row = SessionListing {
            task_id: "desk-one".into(), repo: Some("/projet".into()), engine: Some(engine.into()),
            instance: Some(engine.into()), account: None, title: None, archived: false, created_at_ms: 2, updated_at_ms: 3,
        };
        let (tasks, complete) = super::super::pure::durable_tasks(&[row], vec![]);
        assert!(complete);
        let [mut task] = <[TaskView; 1]>::try_from(tasks).expect("une session de bureau durable");
        assert_eq!(task.isolation, None);
        assert!(fresh_engine(&task, bash, Some(expected)));
        assert!(!fresh_engine(&task, !bash, Some(expected)));
        assert!(!fresh_engine(&task, bash, None));
        assert!(!fresh_engine(&task, bash, Some(Isolation::Native)));
        task.state = TaskState::Idle;
        assert!(!fresh_engine(&task, bash, Some(expected)));
        task.isolation = Some(Isolation::Native);
        assert!(!fresh_engine(&task, bash, Some(expected)));
        task.isolation = Some(expected);
        assert!(!fresh_engine(&task, bash, Some(Isolation::Native)));
    }
}

#[test]
fn fresh_context_exige_la_creation_de_cette_session_seule() {
    let row = JournalEvent { seq: 9, ts_ms: 117, task_id: "one".into(), kind: "task.created".into(), turn: None, payload: Default::default() };
    let event = std::slice::from_ref(&row);
    assert_eq!(creation("one", 4, event), Ok(FreshContextGuard { expected_created: 9, expected_created_ms: 117, expected_turn: 4 }));
    assert!(creation("other", 4, event).is_err());
    assert!(creation("one", 0, event).is_err());
    assert!(creation("one", 4, &[]).is_err());
    assert!(creation("one", 4, &[row.clone(), row.clone()]).is_err());
    assert!(creation("one", 4, &[JournalEvent { seq: 0, ..row.clone() }]).is_err());
    assert!(creation("one", 4, &[JournalEvent { ts_ms: 0, ..row.clone() }]).is_err());
    assert!(creation("one", 4, &[JournalEvent { kind: "turn.started".into(), ..row }]).is_err());
}

#[gpui_kit::test]
fn fresh_context_survit_au_redemarrage_sans_file_et_sans_reenvoi(cx: &mut gpui_kit::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    cx.update(|cx| {
        let local = LocalStore::dir(dir.path());
        set_local_store(cx, local.clone());
        let storage = persist::Storage::dir(dir.path());
        persist::set_storage(cx, storage.clone());
        let store = cx.new(|_| AgentsStore::from_storage(&storage));
        let intent = Intent {
            key: new_message_id(151), profile: store.read(cx).draft_profile(), scope: "scope".into(), turn: 8,
            guard: Some(FreshContextGuard { expected_turn: 8, expected_created: 5, expected_created_ms: 100 }),
            sent: Some(digest("texte du brouillon")),
        };
        store.update(cx, |s, cx| {
            s.load_fresh_contexts(cx).unwrap();
            s.keep_fresh("t", intent.clone(), cx).unwrap();
            s.rt.fresh.sending.insert("t".into());
            s.cancel_fresh_context("t", cx);
            assert!(s.fresh_context_sending("t"));
            assert!(!s.fresh_context_uncertain("t"));
        });
        drop(store);
        assert!(local.read(StoreName::Queue).unwrap().entries.is_empty());
        assert!(!local.read(StoreName::Fresh).unwrap().entries[0].1.to_string().contains("texte du brouillon"));
        local.put(StoreName::Fresh, "broken", &json!({"key":"partial"})).unwrap();
        let recovered = cx.new(|_| AgentsStore::from_storage(&storage));
        recovered.update(cx, |s, cx| {
            s.load_fresh_contexts(cx).unwrap();
            assert!(s.fresh_context_armed("t") && s.fresh_context_uncertain("t"));
            assert!(!s.fresh_context_sending("t"));
            assert_eq!(s.rt.fresh.intents["t"], intent);
            assert!(s.fresh_context_armed("broken") && s.fresh_context_uncertain("broken"));
            assert!(!s.fresh_context_armed("other"));
            s.cancel_fresh_context("t", cx);
            assert!(!s.fresh_context_armed("t"));
            assert!(s.fresh_context_armed("broken"));
            s.cancel_fresh_context("broken", cx);
        });
        assert!(local.read(StoreName::Fresh).unwrap().entries.is_empty());
        assert!(local.read(StoreName::Queue).unwrap().entries.is_empty());
    });
}
