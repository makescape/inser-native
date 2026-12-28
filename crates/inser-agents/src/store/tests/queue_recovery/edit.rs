//! PI-01. Une demande en file appartient toujours au même fil, même après relance.
use super::*;
use crate::compose::drafts::{Draft, DraftFile};
use crate::compose::excerpts::{Capture, DraftScope, Origin};

fn choice() -> TurnChoice {
    TurnChoice { model: Some("haiku".into()), effort: Some("low".into()), fast: Some(None) }
}

fn other() -> TurnChoice {
    TurnChoice { model: Some("sonnet".into()), effort: Some("high".into()), fast: Some(Some("fast".into())) }
}

fn catalog(s: &mut AgentsStore) {
    s.models.insert("claude".into(), serde_json::from_value(json!([
        {"id":"sonnet", "name":"Sonnet", "efforts":["high"], "modes":["auto"], "fast":{"id":"fast","description":"Rapide"}},
        {"id":"haiku", "name":"Haiku", "efforts":["low","high"], "modes":["auto"]}
    ])).unwrap());
}

fn file() -> DraftFile {
    DraftFile { name: "note.txt".into(), size: 2, content: "data:text/plain;base64,b2s=".into() }
}

const FREE: &str = "Quote from thread \"libre\", thread z, message 2 by assistant:\n```\nMELON\n```";

fn prepare(s: &Entity<AgentsStore>, cx: &mut TestAppContext, id: &str) -> String {
    act(s, cx, |s, cx| {
        catalog(s);
        s.tasks.get_mut(id).unwrap().state = TaskState::Running;
        s.choose(id, choice(), cx);
        let drafts = DraftsStore::global(cx);
        let scope = DraftScope { profile: s.draft_profile(), task: id.into() };
        let text = drafts.update(cx, |d, cx| {
            d.load(cx);
            d.set_draft(id, Draft { text: FREE.into(), files: vec![file()] }, cx);
            d.add_excerpt(&scope, d.excerpts_version(id), Capture {
                origin: Origin::File { machine: inser_ui::workspace::LOCAL_MACHINE.into(), root: None, path: "fruit.txt".into(), unsaved: false },
                first_line: 1, last_line: 1, columns: None, text: "FRAMBOISE".into(),
            }, None, cx).unwrap();
            d.outgoing(id, &scope.profile, FREE, cx).unwrap()
        });
        assert!(s.queue_checked_draft(id, ComposedMessage { text, files: vec![file()], mode: Some(PermissionMode::Auto), choice: choice() }, None, cx));
        drafts.update(cx, |d, cx| {
            assert!(d.drop_draft(id, cx));
            assert!(d.flush(id, cx));
        });
        s.choose(id, other(), cx);
        s.queues[id].items[0].id.clone()
    })
}

#[gpui_kit::test]
async fn pi01_modifier_retrouve_le_choix_et_les_pieces_de_la_file_relue(cx: &mut TestAppContext) {
    let (s, id) = idle_task(cx).await;
    let mid = prepare(&s, cx, &id);
    act(&s, cx, |s, cx| s.hold_queue(&id, cx));
    let s = restart(&s, cx).await;
    assert!(sent_texts(cx).is_empty());
    act(&s, cx, |s, cx| {
        catalog(s);
        s.choose(&id, other(), cx);
        assert!(s.edit_queued(&id, &mid, cx));
        assert_eq!(s.task_choice(&id), choice());
    });
    assert!(queued(&s, cx, &id).is_empty());
    cx.update(|cx| DraftsStore::global(cx).update(cx, |d, cx| {
        d.reset(cx);
        d.load(cx);
        assert_eq!(d.draft(&id), Draft { text: FREE.into(), files: vec![file()] });
        assert_eq!(d.excerpt_set(&id).unwrap().excerpts().next().unwrap().text, "FRAMBOISE");
    }));
    let s = restart(&s, cx).await;
    assert!(sent_texts(cx).is_empty());
    assert!(queued(&s, cx, &id).is_empty());
}

#[gpui_kit::test]
async fn pi01_un_autre_brouillon_reste_entier_et_la_file_attend(cx: &mut TestAppContext) {
    let (s, id) = idle_task(cx).await;
    let mid = prepare(&s, cx, &id);
    let before = Draft { text: "Ne pas fusionner".into(), files: vec![file()] };
    cx.update(|cx| DraftsStore::global(cx).update(cx, |d, cx| {
        d.set_draft(&id, before.clone(), cx);
        assert!(d.flush(&id, cx));
    }));
    assert!(!act(&s, cx, |s, cx| s.edit_queued(&id, &mid, cx)));
    assert_eq!(cx.update(|cx| DraftsStore::global(cx).read(cx).draft(&id)), before);
    assert_eq!(read(&s, cx, |s| s.task_choice(&id)), other());
    turn_ends(&s, cx, &id);
    let s = restart(&s, cx).await;
    assert!(sent_texts(cx).is_empty());
    assert_eq!(queued(&s, cx, &id)[0].id, mid);
}

#[gpui_kit::test]
async fn pi01_un_modele_disparu_ne_devient_pas_le_premier_du_catalogue(cx: &mut TestAppContext) {
    let (s, id) = idle_task(cx).await;
    let mid = prepare(&s, cx, &id);
    act(&s, cx, |s, cx| {
        s.models.get_mut("claude").unwrap().truncate(1);
        assert!(!s.edit_queued(&id, &mid, cx));
        assert_eq!(s.task_choice(&id), other());
    });
    assert_eq!(draft(cx, &id), "");
    turn_ends(&s, cx, &id);
    let s = restart(&s, cx).await;
    assert!(sent_texts(cx).is_empty());
    assert_eq!(queued(&s, cx, &id)[0].id, mid);
    assert!(errors(cx).iter().any(|e| e.contains("model")));
}

#[gpui_kit::test]
async fn pi01_echec_des_extraits_garde_la_demande_sans_depart_automatique(cx: &mut TestAppContext) {
    let (s, id) = idle_task(cx).await;
    let mid = prepare(&s, cx, &id);
    storage(cx).set_failing_put(StoreName::Drafts, &format!("{id}#extraits"), Some("disque plein"));
    assert!(!act(&s, cx, |s, cx| s.edit_queued(&id, &mid, cx)));
    assert_eq!(read(&s, cx, |s| s.task_choice(&id)), other());
    storage(cx).set_failing_put(StoreName::Drafts, "", None);
    let s = restart(&s, cx).await;
    assert!(sent_texts(cx).is_empty());
    assert_eq!(queued(&s, cx, &id)[0].id, mid);
    assert_eq!(draft(cx, &id), "");
    act(&s, cx, |s, cx| {
        catalog(s);
        assert!(s.edit_queued(&id, &mid, cx));
    });
    assert_eq!(draft(cx, &id), FREE);
}

#[gpui_kit::test]
async fn pi01_ancienne_consigne_litterale_sans_carte_ni_changement_de_modele(cx: &mut TestAppContext) {
    let (s, id) = idle_task(cx).await;
    let mid = queue_during_turn(&s, cx, &id, &[FREE]).remove(0);
    act(&s, cx, |s, cx| {
        s.choose(&id, other(), cx);
        assert!(s.edit_queued(&id, &mid, cx));
        assert_eq!(s.task_choice(&id), other());
        let drafts = DraftsStore::global(cx);
        assert_eq!(drafts.read(cx).draft(&id).text, FREE);
        assert!(drafts.read(cx).excerpt_set(&id).is_none());
    });
}

#[gpui_kit::test]
async fn pi01_le_mauvais_profil_ne_recupere_ni_le_message_ni_sa_suspension(cx: &mut TestAppContext) {
    let (s, id) = idle_task(cx).await;
    let mid = prepare(&s, cx, &id);
    act(&s, cx, |s, cx| {
        s.hold_queue(&id, cx);
        let profile = s.connected_profile().map(str::to_owned);
        let mut status: HarnessStatus = serde_json::from_value(json!({"available":true, "dataDir":"recette-2"})).unwrap();
        s.learn_steering_profile(Some(&status));
        s.select_queue_profile();
        s.load_queue(cx);
        assert!(!s.queues.contains_key(&id));
        assert!(!s.edit_queued(&id, &mid, cx));
        status.data_dir = profile;
        s.learn_steering_profile(Some(&status));
        s.select_queue_profile();
        s.load_queue(cx);
        assert_eq!(s.queues[&id].items[0].id, mid);
        assert_eq!(s.queues[&id].hold, Some(Hold::Stopped));
    });
    assert!(sent_texts(cx).is_empty());
}

#[gpui_kit::test]
async fn pi01_un_compte_un_moteur_ou_une_entree_modifiee_ne_remplace_pas_le_brouillon(cx: &mut TestAppContext) {
    let (s, id) = idle_task(cx).await;
    let mid = prepare(&s, cx, &id);
    act(&s, cx, |s, cx| {
        let before = s.tasks[&id].clone();
        s.tasks.get_mut(&id).unwrap().account = Some("autre".into());
        assert!(!s.edit_queued(&id, &mid, cx));
        s.tasks.insert(id.clone(), before.clone());
        s.tasks.get_mut(&id).unwrap().engine = "autre".into();
        assert!(!s.edit_queued(&id, &mid, cx));
        s.tasks.insert(id.clone(), before);
        s.queues.get_mut(&id).unwrap().items[0].text.push('!');
        assert!(!s.edit_queued(&id, &mid, cx));
        assert_eq!(s.task_choice(&id), other());
        assert_eq!(s.queues[&id].hold, Some(Hold::Failed));
    });
    assert!(draft(cx, &id).is_empty());
    assert!(sent_texts(cx).is_empty());
}

#[gpui_kit::test]
async fn pi01_un_alias_modifie_ne_change_pas_le_modele_et_plan_reste_limite(cx: &mut TestAppContext) {
    let (s, id) = idle_task(cx).await;
    act(&s, cx, |s, cx| {
        catalog(s);
        s.tasks.get_mut(&id).unwrap().state = TaskState::Running;
        let haiku = &mut s.models.get_mut("claude").unwrap()[1];
        haiku.resolved_id = Some("claude-haiku-5-5".into());
        haiku.modes.push(PermissionMode::Plan);
        let m = ComposedMessage { choice: choice(), mode: Some(PermissionMode::Plan), ..message(FREE) };
        assert!(s.queue_checked_draft(&id, m, None, cx));
        let mid = s.queues[&id].items[0].id.clone();
        s.choose(&id, other(), cx);
        s.models.get_mut("claude").unwrap()[1].resolved_id = Some("autre-modele".into());
        assert!(!s.edit_queued(&id, &mid, cx));
        assert_eq!(s.task_choice(&id), other());
        s.models.get_mut("claude").unwrap()[1].resolved_id = Some("claude-haiku-5-5".into());
        assert!(s.edit_queued(&id, &mid, cx));
        assert_eq!(s.mode_choice.get(&id), Some(&PermissionMode::Plan));
        assert_eq!(s.task_choice(&id), choice());
        let drafts = DraftsStore::global(cx);
        assert_eq!(drafts.read(cx).draft(&id).text, FREE);
        assert!(drafts.read(cx).excerpt_set(&id).is_none());
    });
    assert!(sent_texts(cx).is_empty());
}
