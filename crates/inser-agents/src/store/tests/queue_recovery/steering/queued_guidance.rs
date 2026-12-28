//! PI-01. Une ligne de file peut guider le tour sans passer par le brouillon.
use super::*;

fn witness(task: &str) -> Value {
    json!([
        {"taskId":task,"kind":"turn.started","seq":10,"turn":2,"tsMs":80,"payload":{"engine":"orcharness-claude"}},
        {"taskId":task,"kind":"task.model_selected","seq":9,"tsMs":70,
            "payload":{"engine":"claude","model":"claude-haiku-5-5","effort":"low"}},
        {"taskId":task,"kind":"task.created","seq":1,"tsMs":10,"payload":{"permissionMode":"auto","truncated":"…"}}
    ])
}

fn journal(cx: &mut TestAppContext, log: Value) {
    mock(cx).set_override("harness_journal", Some(Arc::new(move |params, m| {
        if params["kinds"].as_array().is_some_and(|k| k.iter().any(|k| k == "turn.started")) {
            return futures::future::ready(Ok(log.clone())).boxed();
        }
        m.real_call("harness_journal", params)
    })));
}

fn haiku(s: &mut AgentsStore) {
    s.models.insert("claude".into(), serde_json::from_value(json!([{
        "id":"haiku", "resolvedId":"claude-haiku-5-5", "name":"Haiku",
        "efforts":["low","medium","high"], "defaultEffort":"medium", "modes":["auto"]
    }])).unwrap());
}

fn medium(s: &mut AgentsStore, id: &str, model: &str, cx: &mut gpui_kit::Context<AgentsStore>) -> QueuedSteer {
    let choice = TurnChoice { model: Some(model.into()), effort: Some("medium".into()), fast: Some(None) };
    s.choose(id, choice.clone(), cx);
    let m = ComposedMessage { choice, mode: Some(PermissionMode::Auto), ..message("ABRICOT") };
    assert!(s.queue_checked_draft(id, m, None, cx));
    s.queued_steer(id, &s.queues[id].items[0]).expect("bouton disponible")
}

#[gpui_kit::test]
async fn dev_ins_219_premier_tour_claude_effort_non_rapporte(cx: &mut TestAppContext) {
    // Dans le catalogue de test, Sonnet a le même défaut explicite que Haiku 5.5.
    let model = "claude-sonnet-5";
    for (effort, reported) in [("medium", true), ("high", true), ("medium", false)] {
        let s = fresh_with(cx, MockOptions { seed: Some(7), steering: steering(SteerReply::Natural), ..MockOptions::instant() });
        connect(&s, cx).await;
        let models = act(&s, cx, |s, cx| s.load_models("claude", false, None, cx));
        cx.run_until_parked();
        models.await;
        let start = act(&s, cx, |s, cx| {
            s.start_task(NewTask {
                repo: Some("C:/Projets/inser".into()), engine: "claude".into(),
                placement: Some(Placement::Worktree), mode: Some(PermissionMode::Auto),
                consigne: "PISTACHE".into(), model: Some(model.into()), effort: Some(effort.into()),
                ..Default::default()
            }, cx)
        });
        cx.run_until_parked();
        let id = start.await.expect("démarrée");
        while read(&s, cx, |s| s.visible_turn(&id)).is_none() && mock(cx).step() {
            cx.run_until_parked();
        }
        let target = act(&s, cx, |s, cx| {
            assert_eq!(s.visible_turn(&id), Some(1));
            medium(s, &id, model, cx)
        });
        let mut events = json!([
            {"taskId":id,"kind":"task.model_selected","seq":1646,"tsMs":90,
                "payload":{"engine":"claude","model":model,"effort":null,"fast":null}},
            {"taskId":id,"kind":"turn.started","seq":1641,"turn":1,"tsMs":80,
                "payload":{"engine":"orcharness-claude","consigne":"PISTACHE"}},
            {"taskId":id,"kind":"task.created","seq":1633,"tsMs":10,"payload":{"permissionMode":"auto"}}
        ]);
        if reported {
            events[0]["payload"]["requested"] = json!({"model":model, "effort":effort, "fast":null});
        }
        journal(cx, events);
        set_draft(cx, &id, "ABRICOT");
        mock(cx).clear_calls();
        act(&s, cx, |s, cx| s.steer_queued(&target, cx)).unwrap();
        cx.run_until_parked();
        let ok = effort == "medium" && reported;
        assert_eq!(counts(cx), (usize::from(ok), 0, 0), "{effort} {reported}");
        assert_eq!(queued(&s, cx, &id).is_empty(), ok);
        assert_eq!(draft(cx, &id), "ABRICOT");
    }
}

#[gpui_kit::test]
async fn dev_ins_219_bash_choix_exact_au_meme_numero_que_le_depart(cx: &mut TestAppContext) {
    for level in [Some("medium"), Some("high"), None] {
        let (s, id) = running_turn(cx, steering(SteerReply::Natural), "claude", 2).await;
        let target = act(&s, cx, |s, cx| {
            s.bash = true;
            s.bash_composer = true;
            haiku(s);
            medium(s, &id, "haiku", cx)
        });
        let mut events = witness(&id);
        events[0]["payload"] = json!({"consigne":"PISTACHE"});
        events[1]["seq"] = json!(10);
        events[1]["payload"] = json!({"engine":"claude","model":"haiku","effort":level,"fast":null});
        journal(cx, events);
        mock(cx).clear_calls();
        act(&s, cx, |s, cx| s.steer_queued(&target, cx)).unwrap();
        cx.run_until_parked();
        assert_eq!(counts(cx), (usize::from(level == Some("medium")), 0, 0), "{level:?}");
    }
}

#[gpui_kit::test]
async fn dev_ins_219_effort_implicite_exige_admission_du_tour_et_defaut_declare(cx: &mut TestAppContext) {
    for field in ["ok", "admission", "autre", "effort", "défaut", "compte", "absence", "ambigu", "sélection", "rapide",
        "ancien", "demandé", "autre rapide", "autre modèle", "autre tour", "malformé", "manquant"] {
        let (s, id) = running_turn(cx, steering(SteerReply::Natural), "claude", 2).await;
        let target = act(&s, cx, |s, cx| {
            haiku(s);
            if field == "défaut" { s.models.get_mut("claude").unwrap()[0].default_effort = None; }
            medium(s, &id, "haiku", cx)
        });
        let mut events = witness(&id);
        events[0]["payload"]["admissionId"] = json!("t2");
        events[1]["seq"] = json!(11);
        events[1]["payload"]["effort"] = Value::Null;
        events[1]["payload"]["requested"] = json!({"model":"haiku","effort":"medium","fast":null});
        let mut receipt = json!({"taskId":id,"kind":"turn.queued_by_user","seq":8,"tsMs":65,
            "payload":{"admissionId":"t2","model":{"model":"haiku","effort":"medium","fast":null}}});
        match field {
            "admission" => receipt["payload"]["admissionId"] = json!("t1"),
            "autre" => receipt["payload"]["model"]["model"] = json!("sonnet"),
            "effort" => receipt["payload"]["model"]["effort"] = json!("high"),
            "compte" => act(&s, cx, |s, _| s.tasks.get_mut(&id).unwrap().account = Some("autre".into())),
            "sélection" => events[1]["payload"]["effort"] = json!("high"),
            "rapide" => receipt["payload"]["model"]["fast"] = json!("fast"),
            "ancien" => events[1]["seq"] = json!(9),
            "demandé" => events[1]["payload"]["requested"]["effort"] = json!("high"),
            "autre rapide" => events[1]["payload"]["requested"]["fast"] = json!("fast"),
            "autre modèle" => events[1]["payload"]["requested"]["model"] = json!("sonnet"),
            "autre tour" => events[1]["turn"] = json!(1),
            "malformé" => events[1]["payload"]["requested"]["fast"] = json!(true),
            "manquant" => events[1]["payload"]["requested"] = Value::Null,
            "ambigu" => events.as_array_mut().unwrap().push(receipt.clone()),
            _ => {}
        }
        if field != "absence" { events.as_array_mut().unwrap().push(receipt); }
        journal(cx, events);
        mock(cx).clear_calls();
        let launched = act(&s, cx, |s, cx| s.steer_queued(&target, cx));
        assert_eq!(launched.is_ok(), field != "compte");
        cx.run_until_parked();
        assert_eq!(counts(cx), (usize::from(field == "ok"), 0, 0), "{field}");
        assert_eq!(queued(&s, cx, &id).is_empty(), field == "ok");
    }
}

async fn ready(cx: &mut TestAppContext, reply: SteerReply) -> (Entity<AgentsStore>, String, QueuedSteer) {
    let (s, id) = running_turn(cx, steering(reply), "claude", 2).await;
    journal(cx, witness(&id));
    let target = act(&s, cx, |s, cx| {
        s.models.insert("claude".into(), serde_json::from_value(json!([
            {"id":"haiku","resolvedId":"claude-haiku-5-5","name":"Haiku","efforts":["low","high"],"modes":["auto"]},
            {"id":"claude-sonnet-5","name":"Sonnet","efforts":["low","high"],"modes":["auto"]}
        ])).unwrap());
        let choice = TurnChoice { model: Some("haiku".into()), effort: Some("low".into()), fast: Some(None) };
        s.choose(&id, choice.clone(), cx);
        for text in ["A", "ABRICOT", "C"] {
            // Les deux autres messages conservent leur propre modèle de départ.
            let mut choice = choice.clone();
            if text != "ABRICOT" { choice.model = Some("claude-sonnet-5".into()); }
            let m = ComposedMessage { choice, mode: Some(PermissionMode::Auto), ..message(text) };
            assert!(s.queue_checked_draft(&id, m, None, cx));
        }
        s.queued_steer(&id, &s.queues[&id].items[1]).expect("bouton disponible")
    });
    set_draft(cx, &id, "ANANAS");
    mock(cx).clear_calls();
    (s, id, target)
}

#[gpui_kit::test]
async fn dev_ins_219_guider_la_ligne_ne_vide_pas_un_brouillon_identique(cx: &mut TestAppContext) {
    let (s, id, target) = ready(cx, SteerReply::Natural).await;
    set_draft(cx, &id, "ABRICOT");
    let before = queued(&s, cx, &id);
    act(&s, cx, |s, cx| {
        s.steer_queued(&target, cx).unwrap();
        assert!(s.steer_queued(&target, cx).is_err());
        s.send_queued_now(&id, &target.id, cx);
        s.remove_queued(&id, &target.id, cx);
        assert!(!s.edit_queued(&id, &target.id, cx));
    });
    cx.run_until_parked();
    assert_eq!(counts(cx), (1, 0, 0));
    assert_eq!(mock(cx).calls_to("harness_steer"), [json!({"taskId":id,"expectedTurn":2,"text":"ABRICOT"})]);
    assert_eq!(draft(cx, &id), "ABRICOT");
    assert_eq!(queued(&s, cx, &id), [before[0].clone(), before[2].clone()]);
    assert!(stored_intent(cx, &id).is_none());
    assert!(act(&s, cx, |s, cx| s.steer_queued(&target, cx)).is_err());
    settle(&s, cx);
    assert_eq!(sent_texts(cx), ["A", "C"]);
}

#[gpui_kit::test]
async fn dev_ins_219_coupure_et_relecture_sans_renvoi(cx: &mut TestAppContext) {
    for received in [true, false] {
        let (s, id, target) = ready(cx, SteerReply::Lost).await;
        act(&s, cx, |s, cx| s.steer_queued(&target, cx)).unwrap();
        cx.run_until_parked();
        assert_eq!(counts(cx), (1, 0, 0));
        assert_eq!(intent(&s, cx, &id).unwrap().phase, SteerPhase::Unverified);
        assert!(stored_intent(cx, &id).is_none());
        let s = restart(&s, cx).await;
        assert_eq!(intent(&s, cx, &id).unwrap().queued_id.as_ref(), Some(&target.id));
        assert!(act(&s, cx, |s, cx| s.resolve_steer(&id, received, cx)).is_err());
        act(&s, cx, |s, cx| {
            s.resume_queue(&id, cx);
            s.send_queued_now(&id, &target.id, cx);
            s.read_steer_journal(&id, cx).detach();
        });
        cx.run_until_parked();
        act(&s, cx, |s, cx| s.resolve_steer(&id, received, cx)).unwrap();
        assert_eq!(draft(cx, &id), "ANANAS");
        let s = restart(&s, cx).await;
        assert!(intent(&s, cx, &id).is_none());
        assert_eq!(mock(cx).steered().len(), 1);
        assert!(sent_texts(cx).is_empty());
        assert_eq!(queued(&s, cx, &id).iter().any(|m| m.id == target.id), !received);
        assert_eq!(hold(&s, cx, &id), Some(Hold::Failed));
    }
}

#[gpui_kit::test]
async fn dev_ins_219_refus_conserve_la_ligne_en_pause(cx: &mut TestAppContext) {
    for status in [SteerStatus::Busy, SteerStatus::Rejected, SteerStatus::Unsupported, SteerStatus::Unavailable] {
        let (s, id, target) = ready(cx, SteerReply::Status(status)).await;
        act(&s, cx, |s, cx| s.steer_queued(&target, cx)).unwrap();
        cx.run_until_parked();
        assert_eq!(counts(cx), (1, 0, 0));
        assert!(intent(&s, cx, &id).is_none());
        assert_eq!(draft(cx, &id), "ANANAS");
        let s = restart(&s, cx).await;
        assert_eq!(queued(&s, cx, &id).iter().map(|m| m.text.as_str()).collect::<Vec<_>>(), ["A", "ABRICOT", "C"]);
        assert_eq!(hold(&s, cx, &id), Some(Hold::Failed));
        assert_eq!(counts(cx), (1, 0, 0));
    }
}

#[gpui_kit::test]
async fn dev_ins_219_journal_du_meme_tour_et_reglages_exacts(cx: &mut TestAppContext) {
    for field in ["tour", "fil", "départ", "moteur", "mode", "modèle", "effort", "rapide", "objectif", "incomplet", "arrêt", "modèle perdu"] {
        let (s, id, target) = ready(cx, SteerReply::Natural).await;
        let mut events = witness(&id);
        match field {
            "tour" => events[0]["turn"] = json!(1),
            "fil" => events[0]["taskId"] = json!("autre"),
            "départ" => events[0]["payload"]["engine"] = json!("orcharness-codex"),
            "moteur" => events[1]["payload"]["engine"] = json!("codex"),
            "mode" => events[2]["payload"]["permissionMode"] = json!("plan"),
            "modèle" => events[1]["payload"]["model"] = json!("sonnet"),
            "effort" => events[1]["payload"]["effort"] = json!("high"),
            "rapide" => events[1]["payload"]["fast"] = json!("fast"),
            "objectif" => events[0]["payload"]["goal"] = json!({"id":"g42"}),
            "incomplet" => events[0]["payload"]["truncated"] = json!("…"),
            kind => {
                let kind = if kind == "arrêt" { "turn.interrupted" } else { "engine.claude.model_not_restored" };
                events.as_array_mut().unwrap().push(json!({"taskId":id, "kind":kind, "turn":2, "seq":11, "tsMs":90, "payload":{}}));
            }
        }
        journal(cx, events);
        act(&s, cx, |s, cx| s.steer_queued(&target, cx)).unwrap();
        settle(&s, cx);
        assert_eq!(counts(cx), (0, 0, 0), "{field}");
        assert_eq!(hold(&s, cx, &id), Some(Hold::Failed), "{field}");
        assert_eq!(queued(&s, cx, &id)[1].id, target.id);
        assert_eq!(draft(cx, &id), "ANANAS");
    }
}

#[gpui_kit::test]
async fn dev_ins_219_ancien_bouton_et_pieces_refuses(cx: &mut TestAppContext) {
    let (s, id, target) = ready(cx, SteerReply::Natural).await;
    act(&s, cx, |s, cx| {
        let original = s.queues[&id].items[1].clone();
        let mut stale = target.clone();
        stale.epoch += 1;
        assert!(s.steer_queued(&stale, cx).is_err());
        stale = target.clone();
        stale.turn += 1;
        assert!(s.steer_queued(&stale, cx).is_err());
        for field in ["fichier", "citation", "ancienne", "objectif", "mode", "révision", "compte", "moteur", "texte"] {
            let mut m = original.clone();
            match field {
                "fichier" => m.files.push(crate::compose::drafts::DraftFile { name: "note".into(), content: "eA==".into(), size: 1 }),
                "citation" => m.draft.as_mut().unwrap().pieces = Some(json!({"pieces":[]})),
                "ancienne" => m.draft = None,
                "objectif" => m.text = "/goal COING".into(),
                "mode" => m.mode = Some(PermissionMode::Plan),
                "révision" => m.conversation_revision = Some(2),
                "compte" => m.draft.as_mut().unwrap().destination = "autre compte".into(),
                "moteur" => m.engine = Some("codex".into()),
                _ => m.text = "nouveau texte".into(),
            }
            s.queues.get_mut(&id).unwrap().items[1] = m;
            assert!(s.steer_queued(&target, cx).is_err(), "{field}");
        }
        s.queues.get_mut(&id).unwrap().items[1] = original;
        s.session_protocols.steering_engines.clear();
        assert!(s.queued_steer(&id, &s.queues[&id].items[1]).is_none());
        assert!(s.steer_queued(&target, cx).is_err());
    });
    assert_eq!(counts(cx), (0, 0, 0));
    assert_eq!(draft(cx, &id), "ANANAS");
}

#[gpui_kit::test]
async fn dev_ins_219_fin_pendant_la_lecture_ou_la_reponse(cx: &mut TestAppContext) {
    for checking in [true, false] {
        let (s, id, target) = ready(cx, SteerReply::Natural).await;
        let (release, wait) = futures::channel::oneshot::channel::<()>();
        let gate = wait.map(|_| ()).shared();
        let method = if checking { "harness_journal" } else { "harness_steer" };
        mock(cx).set_override(method, Some(Arc::new(move |params, m| {
            let wait = gate.clone();
            let result = if checking {
                Ok(witness(params["taskId"].as_str().unwrap()))
            } else {
                MockHarness::block_on(m.real_call(method, params))
            };
            async move { wait.await; result }.boxed()
        })));
        act(&s, cx, |s, cx| s.steer_queued(&target, cx)).unwrap();
        cx.run_until_parked();
        mock(cx).set_override(method, None);
        settle(&s, cx);
        assert_eq!(counts(cx), (usize::from(!checking), 0, 0));
        assert!(read(&s, cx, |s| s.queues[&id].guiding()));
        assert_eq!(read(&s, cx, |s| s.visible_turn(&id)), None);
        release.send(()).unwrap();
        settle(&s, cx);
        assert_eq!(draft(cx, &id), "ANANAS");
        assert!(intent(&s, cx, &id).is_none());
        if checking {
            assert_eq!(counts(cx), (0, 0, 0));
            assert_eq!(hold(&s, cx, &id), Some(Hold::Failed));
            assert_eq!(queued(&s, cx, &id)[1].id, target.id);
        } else {
            assert_eq!(counts(cx), (1, 0, 2));
            assert_eq!(sent_texts(cx), ["A", "C"]);
        }
    }
}

#[gpui_kit::test]
async fn dev_ins_219_durable_avant_le_guidage_et_en_cas_de_refus_du_disque(cx: &mut TestAppContext) {
    for allowed in [1, 2] {
        let (s, id, target) = ready(cx, SteerReply::Natural).await;
        let store = storage(cx);
        store.set_write_budget(Some(allowed));
        act(&s, cx, |s, cx| s.steer_queued(&target, cx)).unwrap();
        cx.run_until_parked();
        store.set_write_budget(None);
        assert_eq!(counts(cx), (usize::from(allowed == 2), 0, 0));
        let s = restart(&s, cx).await;
        assert!(sent_texts(cx).is_empty());
        assert_eq!(queued(&s, cx, &id)[1].id, target.id);
        if allowed == 1 {
            assert!(intent(&s, cx, &id).is_none(), "pas de guidage parti");
            assert_eq!(hold(&s, cx, &id), Some(Hold::Failed));
        } else {
            assert_eq!(intent(&s, cx, &id).unwrap().phase, SteerPhase::Unverified);
            assert_eq!(mock(cx).steered().len(), 1);
        }
    }
}

#[gpui_kit::test]
async fn dev_ins_219_reconnexion_avant_appel_ne_propose_pas_de_marquer_recue(cx: &mut TestAppContext) {
    let (s, id, target) = ready(cx, SteerReply::Natural).await;
    let m = mock(cx);
    m.set_override("harness_journal", Some(Arc::new(|_, _| futures::future::pending().boxed())));
    act(&s, cx, |s, cx| s.steer_queued(&target, cx)).unwrap();
    cx.run_until_parked();
    assert!(read(&s, cx, |s| s.queues[&id].guiding()));
    assert_eq!(queued(&s, cx, &id)[1].sent_at, None);
    m.set_override("harness_journal", None);
    act(&s, cx, |s, cx| s.disconnect(cx));
    connect(&s, cx).await;
    settle(&s, cx);
    assert!(intent(&s, cx, &id).is_none());
    assert_eq!(queued(&s, cx, &id)[1].state, QueueState::Waiting);
    assert_eq!(hold(&s, cx, &id), Some(Hold::Failed));
    assert_eq!(counts(cx), (0, 0, 0));
    assert_eq!(draft(cx, &id), "ANANAS");
}
