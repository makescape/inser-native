//! US90 · AC-90.2 sur harness simulé (`MockOptions::message_origin`, formes du Kernel candidat) :
//! une demande approuvée d'un client MCP part avec son origine (nom local, identifiant opaque de
//! la demande, jamais la `requestKey`) sur `harness_start`, `harness_steer`, `harness_send` et
//! `harness_resume`, la file persistée la garde à travers un redémarrage, « Modifier » la retire,
//! et le fil la lit sur la seule ligne de ce message, en direct puis en relecture. Sans annonce de
//! l'hôte : rien n'est envoyé, écrit ni montré.

use std::collections::BTreeMap;

use super::*;
use crate::thread::rows::{Row, build_rows};

/// Un harness simulé, guidage servi, origine annoncée ou non (`announced`), objectifs au choix.
fn origin_store(cx: &mut TestAppContext, announced: bool, goal: bool) -> Entity<AgentsStore> {
    let flags: BTreeMap<String, bool> = [("runtime.goal".to_string(), goal)].into();
    fresh_with(cx, MockOptions {
        seed: Some(7),
        steering: Some(MockSteering::default()),
        message_origin: announced,
        flags_file: Some(flags),
        ..MockOptions::instant()
    })
}

/// Une session locale libre sur `REPO` : le projet est connu, son message n'a pas d'origine.
async fn local_session(s: &Entity<AgentsStore>, cx: &mut TestAppContext) -> String {
    connect(s, cx).await;
    let task = NewTask {
        repo: Some(REPO.into()),
        engine: "codex".into(),
        placement: Some(Placement::Worktree),
        mode: Some(PermissionMode::Auto),
        consigne: "Premier tour.".into(),
        ..Default::default()
    };
    let t = act(s, cx, |s, cx| s.start_task(task, cx));
    cx.run_until_parked();
    let id = t.await.expect("démarrée");
    settle(s, cx);
    id
}

/// Approuve `rid` sur le bureau et l'exécute par le chemin local.
async fn approve(server: &Arc<ControlMcp>, s: &Entity<AgentsStore>, cx: &mut TestAppContext, rid: &RequestId) {
    server.decide(rid, true).expect("approuvée");
    admit(server, s, cx).await;
}

fn from_x(rid: &RequestId) -> MessageOrigin {
    MessageOrigin { client: "X".into(), request: rid.as_str().into() }
}

fn on_wire(rid: &RequestId) -> Value {
    json!({ "client": "X", "request": rid.as_str() })
}

/// Les lignes utilisateur du fil tel que le store le tient, avec leur origine.
fn user_lines(s: &Entity<AgentsStore>, cx: &mut TestAppContext, id: &str) -> Vec<(String, Option<MessageOrigin>)> {
    read(s, cx, |s| {
        build_rows(&s.logs[id].entries, false)
            .into_iter()
            .filter_map(|r| match r {
                Row::User(u) => Some((u.text, u.origin)),
                _ => None,
            })
            .collect()
    })
}

/// La session créée par la demande `rid`.
fn created_by(server: &ControlMcp, rid: &RequestId) -> String {
    server.requests().into_iter().find(|r| r.id == *rid).and_then(|r| r.result_session).expect("session créée")
}

fn calls(cx: &mut TestAppContext, method: &str) -> Vec<Value> {
    mock(cx).calls_to(method)
}

/// La session créée et les quatre demandes.
struct Four {
    session: String,
    create: RequestId,
    guide: RequestId,
    send: RequestId,
    resume: RequestId,
}

/// Création, guidage du tour 1, envoi sur la session libre, message local, puis reprise de la
/// session fermée par un message MCP.
async fn four_ways(s: &Entity<AgentsStore>, cx: &mut TestAppContext) -> (Arc<ControlMcp>, Four) {
    let (server, _, _, mut ch) = server_with(s, cx, &[ActionKind::CreateSession, ActionKind::SendMessage, ActionKind::GuideTurn]);
    let project = project_id(&mut ch);
    mock(cx).clear_calls();
    let create = request_id(&tool(&mut ch, "create_session", json!({ "requestKey": "c-1", "project": project, "prompt": "Crée le test." })));
    approve(&server, s, cx, &create).await;
    let id = created_by(&server, &create);
    // Le démarrage simulé est différé : une minuterie à la fois, jusqu'au tour 1 en cours.
    while read(s, cx, |s| s.visible_turn(&id)) != Some(1) {
        assert!(mock(cx).step(), "plus de minuterie avant le tour 1");
        cx.run_until_parked();
    }
    publish(&server, s, cx);
    let session = session_id(&mut ch, "running");
    let guide = request_id(&tool(&mut ch, "guide_turn", json!({ "requestKey": "g-1", "session": session, "turn": 1, "text": GUIDE })));
    approve(&server, s, cx, &guide).await;
    act(s, cx, |s, cx| s.reconcile_external(&server, cx));
    assert_eq!(status(&mut ch, &guide)["status"], "done");
    settle(s, cx);
    publish(&server, s, cx);
    let send = request_id(&tool(&mut ch, "send_message", json!({ "requestKey": "m-1", "session": session, "text": "Envoi MCP." })));
    approve(&server, s, cx, &send).await;
    settle(s, cx);
    // Écrit sur le bureau : jamais d'origine.
    assert!(act(s, cx, |s, cx| s.queue_message(&id, message("Écrit ici."), cx)));
    settle(s, cx);
    let close = act(s, cx, |s, cx| s.close(&id, cx));
    cx.run_until_parked();
    close.await;
    settle(s, cx);
    assert!(matches!(read(s, cx, |s| s.tasks[&id].state), TaskState::Closed), "fermée");
    publish(&server, s, cx);
    let resume = request_id(&tool(&mut ch, "send_message", json!({ "requestKey": "m-2", "session": session, "text": "Reprise MCP." })));
    approve(&server, s, cx, &resume).await;
    settle(s, cx);
    (server, Four { session: id, create, guide, send, resume })
}

// AC-90.2 : les quatre méthodes portent l'origine de la demande ; le fil la montre sur chaque
// ligne de ces messages, jamais sur le message écrit ici, en direct puis après un redémarrage
// d'inser qui relit le transcript.
#[gpui_kit::test]
async fn ac_90_2_quatre_parcours_portent_le_client_en_direct_et_apres_redemarrage(cx: &mut TestAppContext) {
    let s = origin_store(cx, true, false);
    local_session(&s, cx).await;
    let (_server, f) = four_ways(&s, cx).await;
    assert_eq!(calls(cx, "harness_start").iter().map(|p| p["origin"].clone()).collect::<Vec<_>>(), [on_wire(&f.create)]);
    assert_eq!(
        calls(cx, "harness_steer"),
        [json!({ "taskId": f.session, "expectedTurn": 1, "text": GUIDE, "origin": on_wire(&f.guide) })]
    );
    let sends = calls(cx, "harness_send");
    assert_eq!(sends.len(), 2, "{sends:?}");
    assert_eq!(sends[0]["origin"], on_wire(&f.send));
    assert!(sends[1].get("origin").is_none(), "message écrit ici : {}", sends[1]);
    assert_eq!(calls(cx, "harness_resume").iter().map(|p| p["origin"].clone()).collect::<Vec<_>>(), [on_wire(&f.resume)]);
    // La demande est l'identifiant opaque, jamais la clé du client.
    for rid in [&f.create, &f.guide, &f.send, &f.resume] {
        assert!(rid.as_str().starts_with("r_") && !["c-1", "g-1", "m-1", "m-2"].contains(&rid.as_str()));
    }
    let expected = vec![
        ("Crée le test.".to_string(), Some(from_x(&f.create))),
        (GUIDE.to_string(), Some(from_x(&f.guide))),
        ("Envoi MCP.".to_string(), Some(from_x(&f.send))),
        ("Écrit ici.".to_string(), None),
        ("Reprise MCP.".to_string(), Some(from_x(&f.resume))),
    ];
    assert_eq!(user_lines(&s, cx, &f.session), expected, "en direct");
    let s = restart(&s, cx).await;
    let t = act(&s, cx, |s, cx| s.load_transcript(&f.session, true, cx));
    cx.run_until_parked();
    t.await;
    assert_eq!(user_lines(&s, cx, &f.session), expected, "relu après redémarrage");
}

// Sans annonce : les mêmes parcours partent sans `origin`, la file n'en écrit pas, le fil n'en
// montre aucune.
#[gpui_kit::test]
async fn sans_annonce_rien_n_est_envoye_ni_montre(cx: &mut TestAppContext) {
    let s = origin_store(cx, false, false);
    local_session(&s, cx).await;
    assert!(!read(&s, cx, |s| s.message_origin_offered()));
    let (_server, f) = four_ways(&s, cx).await;
    for method in ["harness_start", "harness_steer", "harness_send", "harness_resume"] {
        let sent = calls(cx, method);
        assert!(!sent.is_empty(), "{method}");
        for p in sent {
            assert!(p.get("origin").is_none() && !p.to_string().contains("\"origin\""), "{method} : {p}");
        }
    }
    assert_eq!(calls(cx, "harness_steer"), [json!({ "taskId": f.session, "expectedTurn": 1, "text": GUIDE })]);
    assert!(user_lines(&s, cx, &f.session).iter().all(|(_, o)| o.is_none()));
    assert!(storage(cx).all(StoreName::Queue).unwrap().iter().all(|(_, v)| v.get("origin").is_none()));
}

// Seuls les tours écrits dans la fenêtre disent qu'une personne répond aux cartes
// (`attended: true`). Ceux d'un client MCP n'en disent rien, même sans annonce de l'origine :
// le harness garde alors la carte de Docker.
#[gpui_kit::test]
async fn seuls_les_tours_du_bureau_disent_qu_une_personne_repond(cx: &mut TestAppContext) {
    let s = origin_store(cx, false, false);
    local_session(&s, cx).await;
    let attended = |cx: &mut TestAppContext, method: &str| calls(cx, method).iter().map(|p| p.get("attended").cloned()).collect::<Vec<_>>();
    assert_eq!(attended(cx, "harness_start"), [Some(json!(true))], "session créée ici");
    let _ = four_ways(&s, cx).await;
    assert_eq!(attended(cx, "harness_start"), [None], "création MCP");
    assert_eq!(attended(cx, "harness_send"), [None, Some(json!(true))], "envoi MCP, puis message écrit ici");
    assert_eq!(attended(cx, "harness_resume"), [None], "reprise MCP");
    assert_eq!(attended(cx, "harness_steer"), [None], "guidage : pas un tour");
}

/// Une session locale dont le store voit un tour en cours (le harness simulé, lui, est libre) :
/// une demande approuvée d'envoyer y attend son tour dans la file.
async fn queued_from_x(s: &Entity<AgentsStore>, cx: &mut TestAppContext) -> (String, RequestId) {
    let id = local_session(s, cx).await;
    let (server, _, _, mut ch) = server_with(s, cx, &[ActionKind::SendMessage]);
    let session = session_id(&mut ch, "idle");
    let rid = request_id(&tool(&mut ch, "send_message", json!({ "requestKey": "q-1", "session": session, "text": "En file MCP." })));
    act(s, cx, |s, _| s.tasks.get_mut(&id).unwrap().state = TaskState::Running);
    mock(cx).clear_calls();
    approve(&server, s, cx, &rid).await;
    assert!(calls(cx, "harness_send").is_empty(), "en file");
    (id, rid)
}

// File puis redémarrage : l'origine est écrite avec le message, relue, puis envoyée.
#[gpui_kit::test]
async fn la_file_garde_l_origine_a_travers_un_redemarrage(cx: &mut TestAppContext) {
    let s = origin_store(cx, true, false);
    let (id, rid) = queued_from_x(&s, cx).await;
    let q = queued(&s, cx, &id);
    assert_eq!((q.len(), q[0].origin.clone()), (1, Some(from_x(&rid))));
    let written = storage(cx).all(StoreName::Queue).unwrap();
    assert!(written.iter().any(|(_, v)| v.to_string().contains(&format!("\"origin\":{{\"client\":\"X\",\"request\":\"{}\"}}", rid.as_str()))), "{written:?}");
    let s = restart(&s, cx).await;
    turn_ends(&s, cx, &id);
    let sends = calls(cx, "harness_send");
    assert_eq!(sends.len(), 1, "{sends:?}");
    assert_eq!((sends[0]["consigne"].clone(), sends[0]["origin"].clone()), (json!("En file MCP."), on_wire(&rid)));
    assert_eq!(user_lines(&s, cx, &id).last().cloned(), Some(("En file MCP.".to_string(), Some(from_x(&rid)))));
}

// Une file écrite avant le marqueur (ni `origin` ni `attended`), relue après une mise à jour :
// son message part sans dire qu'une personne répond aux cartes, ici celui d'un client MCP sur un
// hôte qui n'annonce pas l'origine. Un message écrit ici garde son marqueur au redémarrage.
#[gpui_kit::test]
async fn une_entree_de_file_ancienne_part_sans_attended(cx: &mut TestAppContext) {
    let s = origin_store(cx, false, false);
    let (id, _) = queued_from_x(&s, cx).await;
    assert!(act(&s, cx, |s, cx| s.queue_message(&id, message("Écrit ici."), cx)));
    let entries = storage(cx).all(StoreName::Queue).unwrap();
    let here = entries.iter().find(|(_, v)| v["text"] == "Écrit ici.").expect("écrit ici");
    assert_eq!(here.1["attended"], json!(true), "{}", here.1);
    let (key, mut legacy) = entries.iter().find(|(_, v)| v["text"] == "En file MCP.").cloned().expect("message MCP en file");
    legacy.as_object_mut().expect("objet").retain(|k, _| !matches!(k.as_str(), "attended" | "external" | "origin"));
    storage(cx).put(StoreName::Queue, &key, &legacy).unwrap();
    assert!(calls(cx, "harness_send").is_empty(), "rien n'est parti avant le redémarrage");
    let s = restart(&s, cx).await;
    let sent = |cx: &mut TestAppContext, text: &str| calls(cx, "harness_send").into_iter().find(|p| p["consigne"] == text);
    for _ in 0..3 {
        if sent(cx, "Écrit ici.").is_some() {
            break;
        }
        turn_ends(&s, cx, &id);
    }
    let mcp = sent(cx, "En file MCP.").expect("message MCP envoyé");
    assert!(mcp.get("attended").is_none(), "{mcp}");
    let here = sent(cx, "Écrit ici.").expect("message d'ici envoyé");
    assert_eq!(here["attended"], json!(true), "{here}");
}

// « Modifier » : le message revient au brouillon ; renvoyé d'ici, il part sans origine.
#[gpui_kit::test]
async fn un_message_modifie_ici_perd_son_origine(cx: &mut TestAppContext) {
    let s = origin_store(cx, true, false);
    let (id, rid) = queued_from_x(&s, cx).await;
    let qid = queued(&s, cx, &id)[0].id.clone();
    assert_eq!(queued(&s, cx, &id)[0].origin, Some(from_x(&rid)));
    assert!(act(&s, cx, |s, cx| s.edit_queued(&id, &qid, cx)));
    assert_eq!(draft(cx, &id), "En file MCP.");
    assert!(queued(&s, cx, &id).is_empty());
    assert!(act(&s, cx, |s, cx| s.queue_message(&id, message("En file MCP, revu."), cx)));
    assert!(queued(&s, cx, &id).iter().all(|m| m.origin.is_none()));
    turn_ends(&s, cx, &id);
    let sends = calls(cx, "harness_send");
    assert_eq!(sends.len(), 1, "{sends:?}");
    assert!(sends[0].get("origin").is_none(), "{}", sends[0]);
    assert!(user_lines(&s, cx, &id).iter().all(|(_, o)| o.is_none()));
}

// `/goal` : la ligne de la commande porte l'origine ; les tours d'objectif qui suivent, lancés
// par le harness, n'ont ni ligne ni étiquette.
#[gpui_kit::test]
async fn goal_porte_l_origine_et_le_tour_automatique_suivant_aucune(cx: &mut TestAppContext) {
    let s = origin_store(cx, true, true);
    local_session(&s, cx).await;
    let (server, _, _, mut ch) = server_with(&s, cx, &[ActionKind::CreateSession, ActionKind::SendMessage]);
    let project = project_id(&mut ch);
    let create = request_id(&tool(&mut ch, "create_session", json!({ "requestKey": "c-g", "project": project, "prompt": "/goal Un objectif bloqué" })));
    approve(&server, &s, cx, &create).await;
    settle(&s, cx);
    let id = created_by(&server, &create);
    publish(&server, &s, cx);
    let session = {
        let page = receipt(&tool(&mut ch, "list_sessions", json!({})));
        let mine = page["sessions"].as_array().unwrap().iter().filter(|x| x["state"] == "idle").count();
        assert_eq!(mine, 2, "{page}");
        // La plus récente : la session créée.
        page["sessions"][0]["id"].as_str().unwrap().to_string()
    };
    let resume = request_id(&tool(&mut ch, "send_message", json!({ "requestKey": "m-g", "session": session, "text": "/goal resume" })));
    approve(&server, &s, cx, &resume).await;
    settle(&s, cx);
    assert_eq!(
        user_lines(&s, cx, &id),
        [("/goal Un objectif bloqué".to_string(), Some(from_x(&create))), ("/goal resume".to_string(), Some(from_x(&resume)))]
    );
    let entries = read(&s, cx, |s| s.logs[&id].entries.clone());
    let goal_turns = entries.iter().filter(|e| e.content.iter().any(|b| matches!(b, Block::Notice { kind, .. } if kind == "turn.started"))).count();
    assert!(goal_turns >= 2, "au moins deux tours d'objectif");
    assert_eq!(entries.iter().filter(|e| e.origin.is_some()).count(), 2, "seules les deux commandes");
}
