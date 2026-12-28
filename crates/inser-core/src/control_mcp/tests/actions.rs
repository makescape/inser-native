//! US43 · propositions d'action d'un client MCP : créer, envoyer, guider, arrêter. Chaque droit
//! est individuel (client, projet, action), éteint au départ ; chaque demande attend une
//! décision locale unique ; le reçu est lié au client, à l'opération et au contenu. Données,
//! horloge et clients synthétiques, en mémoire.

use super::*;

const KEY: &str = "req-0001";
const PROMPT: &str = "Corrige le test synthétique.";
const OBSERVED: ObservedTurn = ObservedTurn {
    created_seq: 71, created_ms: T0 - 120_000, turn: 7, started_seq: 202, generation: 3,
};

/// Alpha : une session qui travaille au tour 7 et accepte d'être guidée, une session libre.
fn action_snapshot() -> ControlSnapshot {
    let mut snap = snapshot();
    for s in &mut snap.sessions {
        if s.key == "task-alpha-1" {
            s.turn = Some(7);
            s.stop_target = Some(OBSERVED);
            s.steerable = true;
        }
    }
    snap
}

fn acting() -> (Arc<ControlMcp>, Arc<ManualClock>) {
    let (server, clock) = enabled();
    server.publish(action_snapshot());
    (server, clock)
}

fn allow(server: &ControlMcp, client: &ClientId, project: &str, action: ActionKind, limit: u32) {
    server.set_action_right(client, project, action, Some(limit)).expect("droit accordé");
}

fn session_id(ch: &mut Channel, state: &str) -> String {
    let (all, _) = every_session(ch, 50);
    all.iter().find(|s| s["state"] == state).expect("session")["id"].as_str().unwrap().to_string()
}

fn project_id(ch: &mut Channel, name: &str) -> String {
    let r = tool(ch, 90, "list_projects", json!({}));
    ok(&r)["projects"].as_array().unwrap().iter().find(|p| p["name"] == name).expect("projet")["id"].as_str().unwrap().to_string()
}

fn create(ch: &mut Channel, key: &str, project: &str, prompt: &str) -> Value {
    tool(ch, 20, "create_session", json!({ "requestKey": key, "project": project, "prompt": prompt }))
}

fn request_of(r: &Value) -> RequestId {
    RequestId::from_raw(ok(r)["request"].as_str().expect("reçu"))
}

fn status(ch: &mut Channel, id: &RequestId) -> Value {
    let r = tool(ch, 30, "get_request_status", json!({ "request": id.as_str() }));
    ok(&r).clone()
}

fn tool_names(ch: &mut Channel) -> Vec<String> {
    let r = call(ch, 40, "tools/list", json!({}));
    r["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect()
}

/// Un client qui lit alpha et beta et peut proposer des créations dans alpha.
fn creator(server: &Arc<ControlMcp>, name: &str, limit: u32) -> (ClientId, Channel, String) {
    let x = read_all(server, name, &[ALPHA, BETA]);
    allow(server, &x, ALPHA, ActionKind::CreateSession, limit);
    let mut ch = ready(server, &x);
    let alpha = project_id(&mut ch, "alpha");
    (x, ch, alpha)
}

// ---------- SC-043 ----------

/// SC-043 : trois demandes identiques, une seule demande, une seule décision, une seule
/// admission ; une version différente sous la même clé est refusée ; après l'effet, la même
/// demande rend le reçu connu sans rien admettre de plus.
#[test]
fn sc_043_trois_creations_identiques_une_seule_admission() {
    let (server, _) = acting();
    let (_, mut ch, alpha) = creator(&server, "X", 3);

    let first = create(&mut ch, KEY, &alpha, PROMPT);
    let id = request_of(&first);
    assert_eq!(ok(&first)["status"], "pending");
    assert_eq!(ok(&first)["operation"], "create_session");
    for _ in 0..2 {
        let again = create(&mut ch, KEY, &alpha, PROMPT);
        assert_eq!(ok(&again), ok(&first), "même clé, même contenu : le reçu connu");
    }
    assert_eq!(server.requests().len(), 1, "une seule demande");

    let changed = create(&mut ch, KEY, &alpha, "Autre consigne.");
    assert_eq!(tool_error(&changed), "key_conflict");
    assert_eq!(server.refusals().last().unwrap().reason, RefusalReason::KeyConflict);
    assert_eq!(server.requests().len(), 1);
    assert!(!format!("{:?}", server.refusals()).contains("Autre consigne"), "aucun contenu au journal");

    assert_eq!(server.decide(&id, true).expect("approuvée").state, RequestState::Approved);
    assert!(matches!(server.decide(&id, true), Err(DecideError::NotPending(_))), "une seule décision");
    let admitted = server.take_admissions();
    assert_eq!(admitted.len(), 1);
    assert_eq!((admitted[0].kind, admitted[0].project.as_str(), admitted[0].text.as_str()), (ActionKind::CreateSession, ALPHA, PROMPT));
    assert!(server.take_admissions().is_empty(), "admise une fois");
    assert_eq!(status(&mut ch, &id)["status"], "admitted");

    assert!(server.settle(&id, Settlement::Done { session: Some("task-alpha-new".into()) }));
    assert!(!server.settle(&id, Settlement::Indeterminate), "réglée une fois");
    let done = status(&mut ch, &id);
    assert_eq!(done["status"], "done");
    assert!(done["session"].as_str().unwrap().starts_with("s_"), "identifiant opaque : {done}");
    assert!(!done.to_string().contains("task-alpha-new"));

    for _ in 0..3 {
        let again = create(&mut ch, KEY, &alpha, PROMPT);
        assert_eq!(ok(&again)["status"], "done");
        assert_eq!(request_of(&again), id);
    }
    assert!(server.take_admissions().is_empty(), "aucune nouvelle admission");
    assert_eq!(server.requests().len(), 1);
    assert_eq!(server.origin_of("task-alpha-new").as_deref(), Some("X"), "provenance visible localement");
}

/// SC-043 : un client de lecture seule ne crée, ne guide, n'envoie ni n'arrête rien, même avec
/// toutes les catégories de lecture ; aucune demande n'est enregistrée.
#[test]
fn sc_043_client_de_lecture_seule_n_agit_jamais() {
    let (server, _) = acting();
    let r = read_all(&server, "R", &[ALPHA]);
    let mut ch = ready(&server, &r);
    assert_eq!(tool_names(&mut ch), ["list_projects", "list_sessions", "get_session_status"]);
    let alpha = project_id(&mut ch, "alpha");
    let running = session_id(&mut ch, "running");
    for (name, args) in [
        ("create_session", json!({ "requestKey": KEY, "project": alpha, "prompt": PROMPT })),
        ("send_message", json!({ "requestKey": KEY, "session": running, "text": PROMPT })),
        ("guide_turn", json!({ "requestKey": KEY, "session": running, "turn": 7, "text": PROMPT })),
        ("stop_turn", json!({ "requestKey": KEY, "session": running, "turn": 7 })),
    ] {
        let resp = tool(&mut ch, 1, name, args);
        assert_eq!(rpc_error(&resp), INVALID_PARAMS, "{name}");
        assert_eq!(resp["error"]["data"]["reason"], "read_only", "{name}");
    }
    assert!(server.requests().is_empty());
    assert!(server.take_admissions().is_empty());
    assert!(server.clients()[0].rights.is_empty(), "aucun droit d'agir par défaut");
    // L'état d'un tour n'est pas montré à qui ne peut pas le viser.
    let st = tool(&mut ch, 2, "get_session_status", json!({ "session": running }));
    assert!(ok(&st).get("turn").is_none(), "{st}");
}

// ---------- droits individuels ----------

/// Un droit par client, projet et action : créer dans alpha ne permet ni d'envoyer dans alpha,
/// ni de créer dans beta, même lisible ; un projet hors lecture ne peut pas être accordé.
#[test]
fn droits_individuels_par_client_projet_action() {
    let (server, _) = acting();
    let (x, mut ch, _) = creator(&server, "X", 2);
    assert_eq!(tool_names(&mut ch), ["list_projects", "list_sessions", "get_session_status", "create_session", "get_request_status"]);
    let beta = project_id(&mut ch, "beta");
    assert_eq!(tool_error(&create(&mut ch, "k-beta", &beta, PROMPT)), "not_permitted");
    let running = session_id(&mut ch, "running");
    let r = tool(&mut ch, 2, "send_message", json!({ "requestKey": "k-send", "session": running, "text": PROMPT }));
    assert_eq!(tool_error(&r), "not_permitted", "aucune bascule vers une autre action");
    assert_eq!(server.refusals().last().unwrap().reason, RefusalReason::ActionNotGranted);
    assert!(server.requests().is_empty());

    assert_eq!(server.set_action_right(&x, GAMMA, ActionKind::CreateSession, Some(1)), Err(RightError::ProjectOutOfScope));
    assert_eq!(server.set_action_right(&x, ALPHA, ActionKind::StopTurn, Some(0)), Err(RightError::InvalidLimit));
    assert_eq!(server.set_action_right(&x, ALPHA, ActionKind::StopTurn, Some(ACTION_LIMIT_MAX + 1)), Err(RightError::InvalidLimit));
    assert_eq!(server.set_action_right(&ClientId::from_raw("x_inconnu"), ALPHA, ActionKind::StopTurn, Some(1)), Err(RightError::UnknownClient));
    let rights = &server.clients()[0].rights;
    assert_eq!(rights.len(), 1);
    assert_eq!((rights[0].project.as_str(), rights[0].action, rights[0].limit, rights[0].used), (ALPHA, ActionKind::CreateSession, 2, 0));

    // Les annotations disent l'effet : aucun outil d'action ne se dit en lecture seule.
    let r = call(&mut ch, 3, "tools/list", json!({}));
    let t = r["result"]["tools"].as_array().unwrap().iter().find(|t| t["name"] == "create_session").unwrap().clone();
    assert_eq!(t["annotations"]["readOnlyHint"], false, "{t}");
    assert_eq!(t["inputSchema"]["additionalProperties"], false);
    assert!(t["inputSchema"]["required"].as_array().unwrap().contains(&json!("requestKey")));
}

/// Deux clients sur le même projet : demandes, reçus et identifiants restent séparés ; la même
/// clé chez un autre client est une autre demande ; un reçu étranger est introuvable.
#[test]
fn isolement_des_clients() {
    let (server, _) = acting();
    let (_, mut cx, alpha_x) = creator(&server, "X", 3);
    let (_, mut cy, alpha_y) = creator(&server, "Y", 3);
    assert_ne!(alpha_x, alpha_y, "identifiants propres à chaque client");
    let rx = request_of(&create(&mut cx, KEY, &alpha_x, PROMPT));
    let ry = request_of(&create(&mut cy, KEY, &alpha_y, PROMPT));
    assert_ne!(rx, ry);
    assert_eq!(server.requests().len(), 2);
    let foreign = tool(&mut cy, 5, "get_request_status", json!({ "request": rx.as_str() }));
    assert_eq!(tool_error(&foreign), "not_found");
    // Le projet vu par X, présenté par Y : introuvable.
    let mut cz = cy;
    assert_eq!(tool_error(&create(&mut cz, "k-2", &alpha_x, PROMPT)), "not_found");
    server.decide(&rx, false).expect("refusée localement");
    assert_eq!(status(&mut cz, &ry)["status"], "pending", "la décision de X ne touche pas Y");
    assert_eq!(status(&mut cx, &rx)["reason"], "denied");
}

// ---------- AC-43.1 · guidage du tour observé ----------

/// Le guidage vise le tour observé seulement : un autre tour, un tour fini ou un moteur qui ne
/// garantit pas le guidage sont refusés ; un changement de tour avant la décision aussi.
#[test]
fn ac_43_1_le_guidage_vise_le_seul_tour_observe() {
    let (server, _) = acting();
    let x = read_all(&server, "X", &[ALPHA]);
    allow(&server, &x, ALPHA, ActionKind::GuideTurn, 3);
    let mut ch = ready(&server, &x);
    let running = session_id(&mut ch, "running");
    let idle = session_id(&mut ch, "idle");
    let st = tool(&mut ch, 1, "get_session_status", json!({ "session": running }));
    assert_eq!(ok(&st)["turn"], 7, "le tour est lisible par qui peut le guider");
    let guide = |ch: &mut Channel, key: &str, session: &str, turn: u32| {
        tool(ch, 2, "guide_turn", json!({ "requestKey": key, "session": session, "turn": turn, "text": "garde l’API" }))
    };
    assert_eq!(tool_error(&guide(&mut ch, "g-6", &running, 6)), "turn_changed");
    assert_eq!(tool_error(&guide(&mut ch, "g-idle", &idle, 7)), "turn_changed", "tour fini");
    assert_eq!(server.refusals().last().unwrap().reason, RefusalReason::TurnChanged);

    let ok7 = guide(&mut ch, "g-7", &running, 7);
    let id = request_of(&ok7);
    assert_eq!(ok(&ok7)["turn"], 7);
    // Le tour 8 remplace le tour 7 avant la décision : refus, rien n'est admis.
    let mut snap = action_snapshot();
    snap.sessions.iter_mut().find(|s| s.key == "task-alpha-1").unwrap().turn = Some(8);
    server.publish(snap.clone());
    assert_eq!(server.decide(&id, true).unwrap_err(), DecideError::Refused(RequestRefusal::TurnChanged));
    assert_eq!(status(&mut ch, &id)["reason"], "turn_changed");
    assert!(server.take_admissions().is_empty());

    // Approuvée au bon tour : l'admission porte la session et le tour exacts.
    let id8 = request_of(&guide(&mut ch, "g-8", &running, 8));
    server.decide(&id8, true).expect("approuvée");
    let a = server.take_admissions();
    assert_eq!((a[0].session.as_deref(), a[0].turn), (Some("task-alpha-1"), Some(8)));

    // Un moteur qui ne garantit pas le guidage : refus explicite.
    snap.sessions.iter_mut().find(|s| s.key == "task-alpha-1").unwrap().steerable = false;
    server.publish(snap);
    assert_eq!(tool_error(&guide(&mut ch, "g-9", &running, 8)), "not_supported");
}

// ---------- AC-43.2 · plafond, permission absente, auto-approbation ----------

/// Plafond strict : les demandes en attente comptent ; une réservation libérée par un refus
/// ou une admission sans effet rend la place ; l'effet consommé ne revient pas.
#[test]
fn ac_43_2_plafond_strict() {
    let (server, _) = acting();
    let (x, mut ch, alpha) = creator(&server, "X", 2);
    let a = request_of(&create(&mut ch, "k-a", &alpha, PROMPT));
    let b = request_of(&create(&mut ch, "k-b", &alpha, PROMPT));
    assert_eq!(tool_error(&create(&mut ch, "k-c", &alpha, PROMPT)), "limit_reached");
    assert_eq!(server.refusals().last().unwrap().reason, RefusalReason::LimitReached);
    server.decide(&b, false).unwrap();
    let c = request_of(&create(&mut ch, "k-c", &alpha, PROMPT));
    server.decide(&a, true).unwrap();
    server.decide(&c, true).unwrap();
    let adm = server.take_admissions();
    assert_eq!(adm.len(), 2);
    assert!(server.settle(&a, Settlement::Done { session: None }));
    // Refusée par le moteur avant tout effet : la place revient.
    assert!(server.settle(&c, Settlement::Refused(RequestRefusal::TargetUnavailable)));
    assert_eq!(server.clients()[0].rights[0].used, 1);
    let d = request_of(&create(&mut ch, "k-d", &alpha, PROMPT));
    server.decide(&d, true).unwrap();
    assert_eq!(server.take_admissions().len(), 1);
    assert!(server.settle(&d, Settlement::Indeterminate));
    assert_eq!(server.clients()[0].rights[0].used, 2, "un effet incertain reste compté");
    assert_eq!(tool_error(&create(&mut ch, "k-e", &alpha, PROMPT)), "limit_reached");
    let _ = x;
}

/// Aucune approbation par le demandeur : aucun outil ne décide, et tout nom qui le tenterait
/// est refusé sans toucher la demande.
#[test]
fn ac_43_2_aucune_auto_approbation() {
    let (server, _) = acting();
    let (_, mut ch, alpha) = creator(&server, "X", 3);
    let id = request_of(&create(&mut ch, KEY, &alpha, PROMPT));
    for name in tool_names(&mut ch) {
        assert!(!["approve", "deny", "decide", "grant", "allow"].iter().any(|w| name.contains(w)), "{name}");
    }
    for name in ["approve_request", "deny_request", "decide_request", "grant_action", "allow_request", "harness_answer"] {
        let r = tool(&mut ch, 3, name, json!({ "request": id.as_str(), "decision": "allow" }));
        assert_eq!(rpc_error(&r), INVALID_PARAMS, "{name}");
    }
    assert_eq!(rpc_error(&call(&mut ch, 4, "harness_answer", json!({ "cardId": id.as_str() }))), METHOD_NOT_FOUND);
    assert_eq!(status(&mut ch, &id)["status"], "pending");
    assert!(server.take_admissions().is_empty());
    // Les arguments d'un outil d'action ne portent jamais de décision ni de mode.
    let r = tool(&mut ch, 5, "create_session", json!({ "requestKey": "k-2", "project": alpha, "prompt": PROMPT, "approved": true }));
    assert_eq!(rpc_error(&r), INVALID_PARAMS);
    let r = tool(&mut ch, 5, "create_session", json!({ "requestKey": "k-3", "project": alpha, "prompt": PROMPT, "mode": "full" }));
    assert_eq!(rpc_error(&r), INVALID_PARAMS);
    assert_eq!(server.requests().len(), 1);
}

// ---------- AC-43.3 · perte de réponse, révocation, expiration ----------

/// Réponse perdue : la même demande rend le même reçu à chaque étape ; un effet incertain
/// n'est jamais rejoué.
#[test]
fn ac_43_3_reponse_perdue_un_effet_au_plus() {
    let (server, _) = acting();
    let (_, mut ch, alpha) = creator(&server, "X", 3);
    let id = request_of(&create(&mut ch, KEY, &alpha, PROMPT));
    server.decide(&id, true).unwrap();
    assert_eq!(server.take_admissions().len(), 1);
    // Coupure : le client se reconnecte et renvoie la même demande.
    let mut again = ready(&server, &server.clients()[0].id);
    let r = create(&mut again, KEY, &alpha, PROMPT);
    assert_eq!((request_of(&r), ok(&r)["status"].as_str()), (id.clone(), Some("admitted")));
    assert!(server.settle(&id, Settlement::Indeterminate));
    let r = create(&mut again, KEY, &alpha, PROMPT);
    assert_eq!(ok(&r)["status"], "indeterminate");
    assert!(server.take_admissions().is_empty(), "jamais rejouée");
    assert_eq!(tool_error(&create(&mut again, KEY, &alpha, "Autre.")), "key_conflict");
}

#[test]
fn ac_90_1_arret_sans_preuve_hote_non_pris_en_charge() {
    let (server, _) = acting();
    let mut snap = action_snapshot();
    snap.sessions[0].stop_target = None;
    server.publish(snap);
    let x = read_all(&server, "X", &[ALPHA]);
    allow(&server, &x, ALPHA, ActionKind::StopTurn, 1);
    let mut ch = ready(&server, &x);
    let running = session_id(&mut ch, "running");
    let status = tool(&mut ch, 1, "get_session_status", json!({ "session": running }));
    assert_eq!(ok(&status)["turn"], 7);
    assert!(ok(&status).get("stopTarget").is_none());
    let stopped = tool(&mut ch, 2, "stop_turn", json!({ "requestKey": "sans-cible", "session": running, "turn": 7 }));
    assert_eq!(tool_error(&stopped), "not_supported");
    assert!(server.requests().is_empty());
}

#[test]
fn ac_90_1_preuve_incoherente_ou_perdue_inutilisable() {
    let (server, _) = acting();
    let x = read_all(&server, "X", &[ALPHA]);
    allow(&server, &x, ALPHA, ActionKind::StopTurn, 1);
    let mut ch = ready(&server, &x);
    let id = session_id(&mut ch, "running");
    let args = stop_args(&mut ch, &id, KEY);
    for malformed in [json!(false), json!(""), json!("0".repeat(65)), json!("z".repeat(64))] {
        let mut bad = args.clone();
        bad["stopTarget"] = malformed;
        assert_eq!(rpc_error(&tool(&mut ch, 1, "stop_turn", bad)), INVALID_PARAMS);
    }
    for target in [
        None,
        Some(ObservedTurn { created_seq: 0, ..OBSERVED }),
        Some(ObservedTurn { created_ms: 0, ..OBSERVED }),
        Some(ObservedTurn { turn: 8, ..OBSERVED }),
        Some(ObservedTurn { started_seq: OBSERVED.created_seq, ..OBSERVED }),
    ] {
        let mut snap = action_snapshot();
        snap.sessions[0].stop_target = target;
        server.publish(snap);
        assert!(stop_status(&mut ch, &id).get("stopTarget").is_none());
        assert_eq!(tool_error(&tool(&mut ch, 2, "stop_turn", args.clone())), "turn_changed");
    }
    assert!(server.requests().is_empty());
}

fn stop_status(ch: &mut Channel, id: &str) -> Value {
    ok(&tool(ch, 80, "get_session_status", json!({ "session": id }))).clone()
}

fn stop_args(ch: &mut Channel, id: &str, key: &str) -> Value {
    let s = stop_status(ch, id);
    let target = s["stopTarget"].as_str().expect("cible opaque du tour");
    json!({ "requestKey": key, "session": id, "turn": s["turn"], "stopTarget": target })
}

#[test]
fn ac_90_1_seul_le_client_autorise_observe_sa_cible_pour_ce_droit() {
    let (server, _) = acting();
    let x = read_all(&server, "X", &[ALPHA]);
    let y = read_all(&server, "Y", &[ALPHA]);
    let mut ch = ready(&server, &x);
    let id = session_id(&mut ch, "running");
    allow(&server, &x, ALPHA, ActionKind::GuideTurn, 1);
    let read = stop_status(&mut ch, &id);
    assert_eq!(read["turn"], 7);
    assert!(read.get("stopTarget").is_none());
    assert!(server.stop_projects().is_empty());
    let watch = server.watch_requests();
    allow(&server, &x, ALPHA, ActionKind::StopTurn, 1);
    assert!(watch.has_changed().unwrap());
    assert_eq!(server.stop_projects(), BTreeSet::from([ALPHA.into()]));
    let schema = call(&mut ch, 1, "tools/list", json!({}));
    let spec = schema["result"]["tools"].as_array().unwrap().iter().find(|t| t["name"] == "stop_turn").unwrap();
    assert_eq!(spec["inputSchema"]["required"], json!(["requestKey", "session", "turn", "stopTarget"]));
    let args = stop_args(&mut ch, &id, KEY);
    let read = stop_status(&mut ch, &id);
    assert_eq!(args["stopTarget"], read["stopTarget"]);
    for private in [ALPHA, "task-alpha-1", "profil-synthetique", "createdSeq", "startedSeq", "generation", "createdMs"] {
        assert!(!read.to_string().contains(private));
    }
    assert!(every_session(&mut ch, 20).0.iter().all(|s| s.get("stopTarget").is_none()));
    let mut missing = args.clone();
    missing.as_object_mut().unwrap().remove("stopTarget");
    assert_eq!(tool_error(&tool(&mut ch, 2, "stop_turn", missing)), "not_supported");
    allow(&server, &y, ALPHA, ActionKind::StopTurn, 1);
    let mut other = ready(&server, &y);
    let y_id = session_id(&mut other, "running");
    let mut foreign = stop_args(&mut other, &y_id, KEY);
    assert_ne!(args["stopTarget"], foreign["stopTarget"]);
    foreign["stopTarget"] = args["stopTarget"].clone();
    assert_eq!(tool_error(&tool(&mut other, 3, "stop_turn", foreign)), "turn_changed");
    allow(&server, &x, ALPHA, ActionKind::StopTurn, 2);
    assert_eq!(tool_error(&tool(&mut ch, 4, "stop_turn", args)), "turn_changed");
    assert!(server.requests().is_empty());
    server.set_enabled(false);
    assert!(server.stop_projects().is_empty());
    let watch = server.watch_requests();
    server.set_enabled(true);
    assert!(watch.has_changed().unwrap());
}

#[test]
fn ac_90_1_recreation_ou_reconnexion_entre_lecture_decision_et_admission() {
    for target in [
        Some(ObservedTurn { created_seq: 72, ..OBSERVED }),
        Some(ObservedTurn { created_ms: T0, ..OBSERVED }),
        Some(ObservedTurn { started_seq: 203, ..OBSERVED }),
        Some(ObservedTurn { generation: 4, ..OBSERVED }),
        None,
    ] {
        let (server, _) = acting();
        let x = read_all(&server, "X", &[ALPHA]);
        allow(&server, &x, ALPHA, ActionKind::StopTurn, 3);
        let mut ch = ready(&server, &x);
        let id = session_id(&mut ch, "running");
        let args = stop_args(&mut ch, &id, KEY);
        let pending = request_of(&tool(&mut ch, 1, "stop_turn", args.clone()));
        let approved = request_of(&tool(&mut ch, 2, "stop_turn", stop_args_value(&args, "avant")));
        server.decide(&approved, true).unwrap();
        let mut next = action_snapshot();
        next.sessions[0].stop_target = target;
        if target.is_none() {
            next = ControlSnapshot::default();
        }
        server.publish(next);
        assert_eq!(tool_error(&tool(&mut ch, 3, "stop_turn", stop_args_value(&args, "apres"))), "turn_changed");
        assert_eq!(server.decide(&pending, true), Err(DecideError::Refused(RequestRefusal::TurnChanged)));
        assert!(server.take_admissions().is_empty());
        assert_eq!(status(&mut ch, &approved)["reason"], "turn_changed");
        assert_eq!(server.clients()[0].rights[0].used, 0);
        let receipt = tool(&mut ch, 4, "stop_turn", args.clone());
        assert_eq!(request_of(&receipt), pending);
        assert_eq!(ok(&receipt)["reason"], "turn_changed");
        assert!(ok(&receipt).get("stopTarget").is_none());
        assert_eq!(server.requests().len(), 2);
    }
}

fn stop_args_value(args: &Value, key: &str) -> Value {
    let mut next = args.clone();
    next["requestKey"] = json!(key);
    next
}

#[test]
fn ac_90_1_la_preuve_admise_reste_celle_lue_et_scelle_le_recu() {
    let (server, _) = acting();
    let x = read_all(&server, "X", &[ALPHA]);
    allow(&server, &x, ALPHA, ActionKind::StopTurn, 1);
    let mut ch = ready(&server, &x);
    let id = session_id(&mut ch, "running");
    let args = stop_args(&mut ch, &id, KEY);
    let request = request_of(&tool(&mut ch, 1, "stop_turn", args.clone()));
    server.decide(&request, true).unwrap();
    assert!(server.stop_projects().contains(ALPHA));
    let admitted = server.take_admissions();
    assert_eq!(admitted.len(), 1);
    assert_eq!(admitted[0].turn, Some(7));
    assert_eq!(admitted[0].stop_target, Some(OBSERVED));
    server.settle(&request, Settlement::Indeterminate);
    let mut next = action_snapshot();
    next.sessions[0].stop_target = Some(ObservedTurn { started_seq: 250, ..OBSERVED });
    server.publish(next);
    let changed = stop_args(&mut ch, &id, KEY);
    assert_eq!(tool_error(&tool(&mut ch, 2, "stop_turn", changed)), "key_conflict");
    assert_eq!(ok(&tool(&mut ch, 3, "stop_turn", args))["status"], "indeterminate");
    assert!(server.take_admissions().is_empty());
}

/// Révocation : les demandes en attente ou approuvées non admises sont refusées, aucune
/// admission ne suit ; le reçu reste consultable localement ; le client n'obtient plus rien.
#[test]
fn ac_43_3_revocation_les_demandes_en_attente_expirent() {
    let (server, _) = acting();
    let (x, mut ch, alpha) = creator(&server, "X", 3);
    allow(&server, &x, ALPHA, ActionKind::StopTurn, 1);
    let running = session_id(&mut ch, "running");
    let args = stop_args(&mut ch, &running, "s-7");
    let stop = request_of(&tool(&mut ch, 1, "stop_turn", args));
    let made = request_of(&create(&mut ch, KEY, &alpha, PROMPT));
    server.decide(&made, true).unwrap();
    assert!(server.revoke(&x));
    let local: Vec<RequestView> = server.requests();
    assert_eq!(local.len(), 2);
    assert!(local.iter().all(|r| r.state == RequestState::Refused(RequestRefusal::Revoked)), "{local:?}");
    assert!(server.take_admissions().is_empty());
    assert!(matches!(server.decide(&stop, true), Err(DecideError::NotPending(_))));
    let r = tool(&mut ch, 2, "get_request_status", json!({ "request": stop.as_str() }));
    assert_eq!(rpc_error(&r), UNAUTHORIZED);
}

/// Expiration : une demande non décidée expire à l'heure dite (horloge simulée), une
/// autorisation expirée emporte ses demandes, un droit retiré aussi.
#[test]
fn expiration_et_retrait_d_un_droit() {
    let (server, clock) = acting();
    let (x, mut ch, alpha) = creator(&server, "X", 3);
    let old = request_of(&create(&mut ch, "k-old", &alpha, PROMPT));
    clock.advance(REQUEST_TTL_MS);
    assert_eq!(status(&mut ch, &old)["reason"], "expired");
    assert!(matches!(server.decide(&old, true), Err(DecideError::NotPending(RequestState::Refused(RequestRefusal::Expired)))));

    let pending = request_of(&create(&mut ch, "k-new", &alpha, PROMPT));
    server.set_action_right(&x, ALPHA, ActionKind::CreateSession, None).unwrap();
    assert_eq!(status(&mut ch, &pending)["reason"], "rights_changed");
    assert_eq!(tool_error(&create(&mut ch, "k-after", &alpha, PROMPT)), "not_permitted");

    // Autorisation d'une heure : ses demandes expirent avec elle.
    let t = grant(&server, "T", &[ALPHA], &[Category::Sessions], GrantDuration::Minutes(60));
    allow(&server, &t, ALPHA, ActionKind::CreateSession, 1);
    let mut ct = ready(&server, &t);
    let alpha_t = project_id(&mut ct, "alpha");
    let r = create(&mut ct, KEY, &alpha_t, PROMPT);
    let id = request_of(&r);
    clock.advance(9 * MINUTE);
    server.decide(&id, true).unwrap();
    clock.advance(55 * MINUTE);
    assert!(server.take_admissions().is_empty(), "autorisation expirée avant l'effet");
    let view = server.requests().into_iter().find(|r| r.id == id).unwrap();
    assert_eq!(view.state, RequestState::Refused(RequestRefusal::Expired));
}

/// Revérifié avant l'effet : profil changé, serveur éteint, résultat incomplet.
#[test]
fn profil_et_admission_reverifies() {
    let (server, _) = acting();
    let (_, mut ch, alpha) = creator(&server, "X", 3);
    let id = request_of(&create(&mut ch, KEY, &alpha, PROMPT));
    server.decide(&id, true).unwrap();
    let mut snap = action_snapshot();
    snap.profile = Some("profil-synthetique-2".into());
    server.publish(snap.clone());
    assert!(server.take_admissions().is_empty());
    assert_eq!(status(&mut ch, &id)["reason"], "profile_changed");
    // Harness non prêt : Inser ne garantit pas la cible, la proposition est refusée.
    snap.complete = false;
    server.publish(snap);
    assert_eq!(tool_error(&create(&mut ch, "k-2", &alpha, PROMPT)), "unavailable");
    // Serveur éteint : ce qui attend est refusé.
    server.publish(action_snapshot());
    let p = request_of(&create(&mut ch, "k-3", &alpha, PROMPT));
    server.set_enabled(false);
    let v = server.requests().into_iter().find(|r| r.id == p).unwrap();
    assert_eq!(v.state, RequestState::Refused(RequestRefusal::ServerOff));
}

/// Répétition concurrente sur plusieurs connexions : une seule demande, un seul reçu.
#[test]
fn repetition_concurrente_un_seul_recu() {
    let (server, _) = acting();
    let (x, mut ch, alpha) = creator(&server, "X", 3);
    let _ = tool_names(&mut ch);
    let handles: Vec<_> = (0..3)
        .map(|_| {
            let (server, x, alpha) = (server.clone(), x.clone(), alpha.clone());
            std::thread::spawn(move || {
                let mut ch = ready(&server, &x);
                ok(&create(&mut ch, KEY, &alpha, PROMPT))["request"].as_str().unwrap().to_string()
            })
        })
        .collect();
    let ids: BTreeSet<String> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    assert_eq!(ids.len(), 1);
    assert_eq!(server.requests().len(), 1);
}

/// Reçus bornés : au plus quelques demandes en attente par client ; les arguments trop longs
/// ou mal formés sont refusés sans enregistrement.
#[test]
fn recus_bornes_et_arguments_stricts() {
    let (server, _) = acting();
    let (_, mut ch, alpha) = creator(&server, "X", ACTION_LIMIT_MAX);
    for i in 0..PENDING_PER_CLIENT {
        request_of(&create(&mut ch, &format!("k-{i}"), &alpha, PROMPT));
    }
    assert_eq!(tool_error(&create(&mut ch, "k-trop", &alpha, PROMPT)), "too_many_requests");
    assert_eq!(server.requests().len(), PENDING_PER_CLIENT);
    let long = "x".repeat(TEXT_MAX + 1);
    assert_eq!(rpc_error(&create(&mut ch, "k-long", &alpha, &long)), INVALID_PARAMS);
    assert_eq!(rpc_error(&create(&mut ch, "", &alpha, PROMPT)), INVALID_PARAMS);
    assert_eq!(rpc_error(&create(&mut ch, "clé avec espace", &alpha, PROMPT)), INVALID_PARAMS);
    assert_eq!(rpc_error(&create(&mut ch, "k-vide", &alpha, "   ")), INVALID_PARAMS);
    assert_eq!(server.requests().len(), PENDING_PER_CLIENT);
}

#[test]
fn us43_droit_inchange_preserve_la_demande() {
    let (server, _) = acting();
    let (x, mut ch, alpha) = creator(&server, "X", 3);
    let request = request_of(&create(&mut ch, KEY, &alpha, PROMPT));
    allow(&server, &x, ALPHA, ActionKind::CreateSession, 3);
    assert_eq!(status(&mut ch, &request)["status"], "pending");
    allow(&server, &x, ALPHA, ActionKind::CreateSession, 1);
    assert_eq!(status(&mut ch, &request)["reason"], "rights_changed");
}
