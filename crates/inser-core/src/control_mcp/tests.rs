//! US42 · serveur MCP de lecture d'Inser. Données, horloge et clients synthétiques : aucun
//! vrai serveur, profil, réseau ni programme. Les flux sont des paires anonymes en mémoire ou
//! une socket Unix éphémère dans un dossier de test.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;

use serde_json::{json, Value};

use super::*;

/// US43 · propositions d'action (créer, envoyer, guider, arrêter).
mod actions;
/// US89 · le pont stdio fourni par inser, sur de vrais processus.
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod bridge;

const T0: i64 = 1_800_000_000_000;
const MINUTE: i64 = 60_000;

struct ManualClock(AtomicI64);

impl Clock for ManualClock {
    fn now_ms(&self) -> i64 {
        self.0.load(Ordering::SeqCst)
    }
}

impl ManualClock {
    fn advance(&self, ms: i64) {
        self.0.fetch_add(ms, Ordering::SeqCst);
    }
}

const ALPHA: &str = "/synthetic/home/someone/alpha";
const BETA: &str = "/synthetic/home/someone/beta";
const GAMMA: &str = "/synthetic/home/someone/gamma";

fn session(key: &str, project: &str, state: SessionState, updated: i64) -> SessionRecord {
    SessionRecord {
        key: key.into(),
        project: project.into(),
        state,
        updated_at_ms: Some(T0 - updated * MINUTE),
        activity: ActivitySummary { pending_approvals: 1, pending_questions: 0, changed_files: Some(3) },
        turn: None,
        stop_target: None,
        steerable: false,
    }
}

/// Cinq sessions dans alpha, trois dans beta, une dans gamma, entrelacées dans le temps.
fn snapshot() -> ControlSnapshot {
    ControlSnapshot {
        projects: [ALPHA, BETA, GAMMA].iter().map(|k| ProjectRecord { key: k.to_string(), label: k.to_string() }).collect(),
        sessions: vec![
            session("task-alpha-1", ALPHA, SessionState::Running, 1),
            session("task-beta-1", BETA, SessionState::Idle, 2),
            session("task-alpha-2", ALPHA, SessionState::Waiting, 3),
            session("task-beta-2", BETA, SessionState::Failed, 4),
            session("task-alpha-3", ALPHA, SessionState::Idle, 5),
            session("task-gamma-1", GAMMA, SessionState::Running, 6),
            session("task-alpha-4", ALPHA, SessionState::Closed, 7),
            session("task-beta-3", BETA, SessionState::Idle, 8),
            session("task-alpha-5", ALPHA, SessionState::Archived, 9),
        ],
        complete: true,
        profile: Some("profil-synthetique".into()),
    }
}

fn fixture() -> (Arc<ControlMcp>, Arc<ManualClock>) {
    let clock = Arc::new(ManualClock(AtomicI64::new(T0)));
    let server = Arc::new(ControlMcp::with_clock(clock.clone(), [7u8; 32]));
    server.publish(snapshot());
    (server, clock)
}

#[test]
fn le_controle_mcp_reste_eteint() {
    let (server, _) = fixture();
    crate::policy::with_rules(r#"{"schema": 1, "organization": "Exemple", "remote": "off"}"#, || server.set_enabled(true));
    assert!(!server.enabled());
    server.set_enabled(true);
    assert!(server.enabled());
}

fn enabled() -> (Arc<ControlMcp>, Arc<ManualClock>) {
    let (server, clock) = fixture();
    server.set_enabled(true);
    (server, clock)
}

fn grant(server: &ControlMcp, name: &str, projects: &[&str], categories: &[Category], duration: GrantDuration) -> ClientId {
    server
        .grant(GrantRequest {
            name: name.into(),
            projects: projects.iter().map(|p| p.to_string()).collect(),
            categories: categories.iter().copied().collect(),
            duration,
        })
        .expect("autorisation acceptée")
}

fn read_all(server: &ControlMcp, name: &str, projects: &[&str]) -> ClientId {
    grant(server, name, projects, &[Category::Sessions, Category::Activity], GrantDuration::UntilClose)
}

fn call(ch: &mut Channel, id: u64, method: &str, params: Value) -> Value {
    let line = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string();
    serde_json::from_str(&ch.handle_line(&line).expect("une réponse")).unwrap()
}

fn tool(ch: &mut Channel, id: u64, name: &str, args: Value) -> Value {
    call(ch, id, "tools/call", json!({ "name": name, "arguments": args }))
}

fn initialize(ch: &mut Channel) -> Value {
    call(ch, 0, "initialize", json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "fictif", "version": "0" } }))
}

fn ready(server: &Arc<ControlMcp>, client: &ClientId) -> Channel {
    let mut ch = server.channel(client);
    let r = initialize(&mut ch);
    assert!(r["result"].is_object(), "{r}");
    assert!(ch.handle_line(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).is_none());
    ch
}

fn ok(r: &Value) -> &Value {
    assert_eq!(r["result"]["isError"], json!(false), "{r}");
    &r["result"]["structuredContent"]
}

fn tool_error(r: &Value) -> String {
    assert_eq!(r["result"]["isError"], json!(true), "{r}");
    r["result"]["structuredContent"]["error"].as_str().unwrap().to_string()
}

fn rpc_error(r: &Value) -> i64 {
    assert!(r.get("result").is_none(), "{r}");
    r["error"]["code"].as_i64().unwrap()
}

/// Tous les identifiants de session d'un client, page par page, et le nombre de pages.
fn every_session(ch: &mut Channel, limit: u64) -> (Vec<Value>, usize) {
    let mut out = Vec::new();
    let mut pages = 0;
    let mut cursor: Option<String> = None;
    loop {
        let args = match &cursor {
            Some(c) => json!({ "cursor": c }),
            None => json!({ "limit": limit }),
        };
        let r = tool(ch, 10 + pages as u64, "list_sessions", args);
        let page = ok(&r).clone();
        pages += 1;
        out.extend(page["sessions"].as_array().unwrap().iter().cloned());
        match page["nextCursor"].as_str() {
            Some(c) => cursor = Some(c.into()),
            None => return (out, pages),
        }
    }
}

/// Aucune sortie ne porte un chemin, une clé interne de session ni un nom de dossier parent.
fn assert_minimal(text: &str) {
    for forbidden in ["/synthetic", "someone", "task-", "home"] {
        assert!(!text.contains(forbidden), "« {forbidden} » exposé : {text}");
    }
}

// ---------- refus par défaut ----------

/// Le serveur est éteint au départ : aucune initialisation, aucune donnée, aucun point d'entrée.
#[test]
fn eteint_par_defaut_aucune_donnee() {
    let (server, _) = fixture();
    assert!(!server.enabled());
    let x = read_all(&server, "client X", &[ALPHA]);
    let mut ch = server.channel(&x);
    let r = initialize(&mut ch);
    assert_eq!(rpc_error(&r), UNAUTHORIZED);
    let r = tool(&mut ch, 1, "list_projects", json!({}));
    assert_eq!(rpc_error(&r), UNAUTHORIZED);
    assert!(!r.to_string().contains("alpha"));
    assert!(server.refusals().iter().all(|e| e.reason == RefusalReason::ServerOff));
    assert!(!server.refusals().is_empty());
    // Allumé puis éteint : la même voie redevient muette.
    server.set_enabled(true);
    let mut ch = ready(&server, &x);
    assert!(ok(&tool(&mut ch, 1, "list_projects", json!({})))["projects"].as_array().unwrap().len() == 1);
    server.set_enabled(false);
    assert_eq!(rpc_error(&tool(&mut ch, 2, "list_projects", json!({}))), UNAUTHORIZED);
}

/// Un client inconnu (jamais autorisé) n'a rien, même serveur allumé.
#[test]
fn client_inconnu_refuse() {
    let (server, _) = enabled();
    let mut ch = server.channel(&ClientId::from_raw("x_inexistant"));
    assert_eq!(rpc_error(&initialize(&mut ch)), UNAUTHORIZED);
    assert_eq!(server.refusals().last().unwrap().reason, RefusalReason::UnknownClient);
}

/// Une autorisation exige un nom, au moins un projet connu et une catégorie ; jamais deux
/// clients actifs du même nom.
#[test]
fn autorisation_validee() {
    let (server, _) = fixture();
    let req = |name: &str, projects: &[&str], cats: &[Category]| GrantRequest {
        name: name.into(),
        projects: projects.iter().map(|p| p.to_string()).collect(),
        categories: cats.iter().copied().collect(),
        duration: GrantDuration::Minutes(15),
    };
    assert_eq!(server.grant(req(" ", &[ALPHA], &[Category::Sessions])), Err(GrantError::EmptyName));
    assert_eq!(server.grant(req("X", &[], &[Category::Sessions])), Err(GrantError::NoProject));
    assert_eq!(server.grant(req("X", &["/ailleurs"], &[Category::Sessions])), Err(GrantError::UnknownProject));
    assert_eq!(server.grant(req("X", &[ALPHA], &[])), Err(GrantError::NoCategory));
    assert!(server.grant(req("X", &[ALPHA], &[Category::Sessions])).is_ok());
    assert_eq!(server.grant(req(" X ", &[BETA], &[Category::Sessions])), Err(GrantError::DuplicateName));
    assert_eq!(server.grant(req(&"n".repeat(65), &[BETA], &[Category::Sessions])), Err(GrantError::NameTooLong));
    assert_eq!(server.clients().len(), 1);
}

// ---------- AC-42.1 · deux clients, métadonnées minimales ----------

/// SC-042 : deux clients limités à des projets disjoints ne voient aucune donnée croisée.
#[test]
fn deux_clients_disjoints_sans_donnee_croisee() {
    let (server, _) = enabled();
    let x = read_all(&server, "X", &[ALPHA]);
    let y = read_all(&server, "Y", &[BETA]);
    let mut cx = ready(&server, &x);
    let mut cy = ready(&server, &y);

    let px = tool(&mut cx, 1, "list_projects", json!({}));
    let py = tool(&mut cy, 1, "list_projects", json!({}));
    let px = ok(&px)["projects"].as_array().unwrap().clone();
    let py = ok(&py)["projects"].as_array().unwrap().clone();
    assert_eq!(px.len(), 1);
    assert_eq!(py.len(), 1);
    assert_eq!(px[0]["name"], "alpha");
    assert_eq!(px[0]["sessions"], 5);
    assert_eq!(py[0]["name"], "beta");
    assert_ne!(px[0]["id"], py[0]["id"]);

    let (sx, _) = every_session(&mut cx, 50);
    let (sy, _) = every_session(&mut cy, 50);
    assert_eq!(sx.len(), 5);
    assert_eq!(sy.len(), 3);
    assert!(sx.iter().all(|s| s["project"] == px[0]["id"]));
    assert!(sy.iter().all(|s| s["project"] == py[0]["id"]));

    // Un identifiant de X n'a aucun sens pour Y : même réponse qu'un identifiant inventé.
    let foreign = tool(&mut cy, 5, "get_session_status", json!({ "session": sx[0]["id"] }));
    let invented = tool(&mut cy, 5, "get_session_status", json!({ "session": "s_0000000000000000" }));
    assert_eq!(tool_error(&foreign), "not_found");
    assert_eq!(foreign, invented);
    let foreign_project = tool(&mut cy, 6, "list_sessions", json!({ "project": px[0]["id"] }));
    let invented_project = tool(&mut cy, 6, "list_sessions", json!({ "project": "p_0000000000000000" }));
    assert_eq!(tool_error(&foreign_project), "not_found");
    assert_eq!(foreign_project, invented_project);

    // Les identifiants sont opaques et propres au client : deux clients sur le même projet
    // n'en partagent aucun.
    let z = read_all(&server, "Z", &[ALPHA]);
    let mut cz = ready(&server, &z);
    let (sz, _) = every_session(&mut cz, 50);
    let ids = |v: &[Value]| v.iter().map(|s| s["id"].as_str().unwrap().to_string()).collect::<BTreeSet<_>>();
    assert!(ids(&sx).is_disjoint(&ids(&sz)));
}

/// AC-42.1 : statut d'une session admise, résumé sans contenu ni droit d'agir.
#[test]
fn statut_resume_sans_contenu_ni_action() {
    let (server, _) = enabled();
    let x = read_all(&server, "X", &[ALPHA]);
    let mut cx = ready(&server, &x);
    let (sx, _) = every_session(&mut cx, 50);
    assert_eq!(sx[0]["state"], "running");
    assert_eq!(sx[1]["state"], "waiting");
    let r = tool(&mut cx, 2, "get_session_status", json!({ "session": sx[0]["id"] }));
    let status = ok(&r);
    assert_eq!(status["id"], sx[0]["id"]);
    assert_eq!(status["state"], "running");
    assert_eq!(status["activity"]["pendingApprovals"], 1);
    assert_eq!(status["activity"]["changedFiles"], 3);
    assert_eq!(status["incomplete"], false);
    assert_eq!(status["readOnly"], true);
    let keys: BTreeSet<&str> = status.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, ["activity", "id", "incomplete", "project", "readOnly", "state", "updatedAt"].into_iter().collect());
    assert_minimal(&r.to_string());

    // Sans la catégorie « activité » : l'état, jamais le résumé.
    let w = grant(&server, "W", &[ALPHA], &[Category::Sessions], GrantDuration::UntilClose);
    let mut cw = ready(&server, &w);
    let (sw, _) = every_session(&mut cw, 50);
    let r = tool(&mut cw, 2, "get_session_status", json!({ "session": sw[0]["id"] }));
    assert!(ok(&r).get("activity").is_none(), "{r}");

    // Sans la catégorie « sessions » : la liste des projets seulement.
    let p = grant(&server, "P", &[ALPHA], &[Category::Projects], GrantDuration::UntilClose);
    let mut cp = ready(&server, &p);
    let r = tool(&mut cp, 1, "list_sessions", json!({}));
    assert_eq!(tool_error(&r), "not_granted");
    let r = call(&mut cp, 2, "tools/list", json!({}));
    let names: Vec<&str> = r["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["list_projects"]);
}

/// Le contrat MCP : initialisation, version négociée, outils en lecture seule, aucune méthode
/// générale ; l'identité vient du canal, jamais du message.
#[test]
fn protocole_initialisation_et_outils() {
    let (server, _) = enabled();
    let x = read_all(&server, "X", &[ALPHA]);
    let mut ch = server.channel(&x);
    // Avant l'initialisation : refus.
    assert_eq!(rpc_error(&tool(&mut ch, 1, "list_projects", json!({}))), NOT_INITIALIZED);
    let r = call(&mut ch, 0, "initialize", json!({ "protocolVersion": "2099-01-01", "clientInfo": { "name": "Y" } }));
    assert_eq!(r["result"]["protocolVersion"], PROTOCOL_VERSIONS[0]);
    assert_eq!(r["result"]["serverInfo"]["name"], "inser-control");
    assert!(r["result"]["capabilities"]["tools"].is_object());
    assert!(r["result"]["capabilities"].get("resources").is_none());
    assert!(r["result"]["capabilities"].get("prompts").is_none());
    let r2 = call(&mut ch, 1, "initialize", json!({ "protocolVersion": "2024-11-05" }));
    assert_eq!(r2["result"]["protocolVersion"], "2024-11-05");
    assert!(ch.handle_line(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).is_none());
    assert_eq!(call(&mut ch, 2, "ping", json!({}))["result"], json!({}));

    let r = call(&mut ch, 3, "tools/list", json!({}));
    let tools = r["result"]["tools"].as_array().unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["list_projects", "list_sessions", "get_session_status"]);
    for t in tools {
        assert_eq!(t["annotations"]["readOnlyHint"], true, "{t}");
        assert_eq!(t["annotations"]["destructiveHint"], false, "{t}");
        assert_eq!(t["inputSchema"]["type"], "object", "{t}");
        assert_eq!(t["inputSchema"]["additionalProperties"], false, "{t}");
    }
    assert!(r["result"].get("nextCursor").is_none());

    // clientInfo « Y » ne change rien : le canal est celui de X.
    let p = tool(&mut ch, 4, "list_projects", json!({}));
    assert_eq!(ok(&p)["projects"][0]["name"], "alpha");

    // Aucune entrée RPC générale.
    for method in ["harness_task_start", "resources/list", "prompts/list", "completion/complete", "rpc", "logging/setLevel"] {
        assert_eq!(rpc_error(&call(&mut ch, 5, method, json!({}))), METHOD_NOT_FOUND, "{method}");
    }
    // Un appel sans identifiant n'obtient rien.
    assert!(ch.handle_line(r#"{"jsonrpc":"2.0","method":"tools/call","params":{"name":"list_projects"}}"#).is_none());
    // Texte illisible.
    let r: Value = serde_json::from_str(&ch.handle_line("{pas du json").unwrap()).unwrap();
    assert_eq!(r["error"]["code"], PARSE_ERROR);
    // Arguments inattendus refusés plutôt qu'ignorés.
    let r = tool(&mut ch, 6, "list_sessions", json!({ "path": "/etc" }));
    assert_eq!(rpc_error(&r), INVALID_PARAMS);
}

// ---------- pagination ----------

/// Filtrer avant de paginer : chaque page ne porte que le périmètre du client, le dernier
/// curseur est absent, et un curseur ne sert qu'à son client.
#[test]
fn pagination_filtree_et_curseur_lie() {
    let (server, _) = enabled();
    let x = read_all(&server, "X", &[ALPHA]);
    let y = read_all(&server, "Y", &[BETA, GAMMA]);
    let mut cx = ready(&server, &x);
    let mut cy = ready(&server, &y);

    let (sx, pages) = every_session(&mut cx, 2);
    assert_eq!((sx.len(), pages), (5, 3));
    let unique: BTreeSet<_> = sx.iter().map(|s| s["id"].as_str().unwrap()).collect();
    assert_eq!(unique.len(), 5);
    let (sy, pages) = every_session(&mut cy, 2);
    assert_eq!((sy.len(), pages), (4, 2));

    // Filtre par projet du client.
    let gamma = tool(&mut cy, 1, "list_projects", json!({}));
    let gamma = ok(&gamma)["projects"].as_array().unwrap().iter().find(|p| p["name"] == "gamma").unwrap()["id"].clone();
    let r = tool(&mut cy, 2, "list_sessions", json!({ "project": gamma }));
    assert_eq!(ok(&r)["sessions"].as_array().unwrap().len(), 1);

    // Le curseur de X présenté par Y : refusé et consigné.
    let page = tool(&mut cx, 3, "list_sessions", json!({ "limit": 2 }));
    let cursor = ok(&page)["nextCursor"].as_str().unwrap().to_string();
    let r = tool(&mut cy, 4, "list_sessions", json!({ "cursor": cursor }));
    assert_eq!(tool_error(&r), "invalid_cursor");
    assert_eq!(server.refusals().last().unwrap().reason, RefusalReason::InvalidCursor);
    // Un curseur accompagné d'autres arguments est refusé (il porte déjà son filtre).
    let r = tool(&mut cx, 5, "list_sessions", json!({ "cursor": cursor, "limit": 50 }));
    assert_eq!(tool_error(&r), "invalid_cursor");
    // Bornes de taille de page.
    assert_eq!(rpc_error(&tool(&mut cx, 6, "list_sessions", json!({ "limit": 0 }))), INVALID_PARAMS);
    assert_eq!(rpc_error(&tool(&mut cx, 6, "list_sessions", json!({ "limit": 51 }))), INVALID_PARAMS);
}

/// Un instantané incomplet, ou une session disparue entre deux pages, se signale.
#[test]
fn resultat_incomplet_signale() {
    let (server, _) = enabled();
    let x = read_all(&server, "X", &[ALPHA]);
    let mut cx = ready(&server, &x);
    let page = tool(&mut cx, 1, "list_sessions", json!({ "limit": 2 }));
    assert_eq!(ok(&page)["incomplete"], false);
    let cursor = ok(&page)["nextCursor"].as_str().unwrap().to_string();
    let mut snap = snapshot();
    snap.sessions.retain(|s| s.key != "task-alpha-3");
    server.publish(snap.clone());
    let r = tool(&mut cx, 2, "list_sessions", json!({ "cursor": cursor }));
    assert_eq!(ok(&r)["incomplete"], true);
    assert_eq!(ok(&r)["sessions"].as_array().unwrap().len(), 1);
    snap.complete = false;
    server.publish(snap);
    let r = tool(&mut cx, 3, "list_projects", json!({}));
    assert_eq!(ok(&r)["incomplete"], true);
}

// ---------- AC-42.2 · refus neutres et journal local ----------

/// Projet exclu, historique non accordé, mutation : refus neutres, raison lisible localement,
/// aucun argument recopié dans le journal.
#[test]
fn refus_neutres_et_journal_expurge() {
    let (server, _) = enabled();
    let x = read_all(&server, "X", &[ALPHA]);
    let mut cx = ready(&server, &x);
    let (sx, _) = every_session(&mut cx, 50);

    // Historique : jamais offert, quel que soit le client.
    let r = tool(&mut cx, 1, "get_session_status", json!({ "session": sx[0]["id"], "include": ["transcript"] }));
    assert_eq!(rpc_error(&r), INVALID_PARAMS);
    let r = tool(&mut cx, 2, "get_session_history", json!({ "session": sx[0]["id"] }));
    assert_eq!(rpc_error(&r), INVALID_PARAMS);
    // Mutation : refusée, jamais exécutée.
    let r = tool(&mut cx, 3, "send_message", json!({ "session": sx[0]["id"], "text": "SECRET-MARQUEUR" }));
    assert_eq!(rpc_error(&r), INVALID_PARAMS);
    assert_eq!(r["error"]["data"]["reason"], "read_only");
    let r = tool(&mut cx, 4, "stop_session", json!({ "session": sx[0]["id"] }));
    assert_eq!(r["error"]["data"]["reason"], "read_only");
    // Projet exclu.
    let r = tool(&mut cx, 5, "list_sessions", json!({ "project": "p_SECRET-MARQUEUR" }));
    assert_eq!(tool_error(&r), "not_found");

    let reasons: Vec<RefusalReason> = server.refusals().iter().map(|e| e.reason).collect();
    assert!(reasons.contains(&RefusalReason::HistoryNotOffered), "{reasons:?}");
    assert!(reasons.contains(&RefusalReason::MutationRefused), "{reasons:?}");
    assert!(reasons.contains(&RefusalReason::OutOfScope), "{reasons:?}");
    let journal = format!("{:?}", server.refusals());
    assert!(!journal.contains("SECRET-MARQUEUR"), "{journal}");
    assert!(!journal.contains("get_session_history"), "nom d'outil inconnu recopié : {journal}");
    assert!(server.refusals().iter().all(|e| e.client == "X"));
    let view = &server.clients()[0];
    assert_eq!(view.refusals, reasons.len() as u64);
    assert!(view.reads > 0);
    assert_eq!(view.last_read_at_ms, Some(T0));
    // Libellés locaux FR/EN disponibles pour chaque raison (vue des réglages).
    assert!(!RefusalReason::MutationRefused.code().is_empty());
}

/// Le journal des refus reste borné, sans perdre les plus récents.
#[test]
fn journal_borne() {
    let (server, _) = enabled();
    let x = read_all(&server, "X", &[ALPHA]);
    let mut cx = ready(&server, &x);
    for i in 0..(REFUSAL_LOG_CAP as u64 + 40) {
        tool(&mut cx, i, "list_sessions", json!({ "project": "p_x" }));
    }
    tool(&mut cx, 9999, "send_message", json!({}));
    let log = server.refusals();
    assert_eq!(log.len(), REFUSAL_LOG_CAP);
    assert_eq!(log.last().unwrap().reason, RefusalReason::MutationRefused);
    // Une requête démesurée est refusée sans être lue.
    let big = format!(r#"{{"jsonrpc":"2.0","id":1,"method":"ping","params":{{"x":"{}"}}}}"#, "a".repeat(MAX_LINE));
    let r: Value = serde_json::from_str(&cx.handle_line(&big).unwrap()).unwrap();
    assert_eq!(r["error"]["code"], INVALID_REQUEST);
}

// ---------- AC-42.3 · retrait pendant une lecture paginée ----------

/// SC-042 : après révocation, toute lecture du client échoue, y compris avec un ancien
/// curseur et après reconnexion ; l'autre client garde son périmètre ; les sessions publiées
/// ne bougent pas.
#[test]
fn retrait_pendant_pagination() {
    let (server, _) = enabled();
    let x = read_all(&server, "X", &[ALPHA]);
    let y = read_all(&server, "Y", &[BETA]);
    let mut cx = ready(&server, &x);
    let mut cy = ready(&server, &y);
    let px = tool(&mut cx, 1, "list_sessions", json!({ "limit": 2 }));
    let cursor_x = ok(&px)["nextCursor"].as_str().unwrap().to_string();
    let first_x = ok(&px)["sessions"][0]["id"].clone();
    let py = tool(&mut cy, 1, "list_sessions", json!({ "limit": 2 }));
    let cursor_y = ok(&py)["nextCursor"].as_str().unwrap().to_string();
    let before = server.published();

    assert!(server.revoke(&x));
    assert!(!server.revoke(&x), "deuxième retrait sans effet");

    assert_eq!(rpc_error(&tool(&mut cx, 2, "list_sessions", json!({ "cursor": cursor_x }))), UNAUTHORIZED);
    assert_eq!(rpc_error(&tool(&mut cx, 3, "get_session_status", json!({ "session": first_x }))), UNAUTHORIZED);
    assert_eq!(rpc_error(&call(&mut cx, 4, "tools/list", json!({}))), UNAUTHORIZED);
    // Reconnexion : refusée dès l'initialisation.
    let mut again = server.channel(&x);
    assert_eq!(rpc_error(&initialize(&mut again)), UNAUTHORIZED);
    assert!(server.refusals().iter().any(|e| e.reason == RefusalReason::Revoked && e.client == "X"));

    // Le même nom autorisé de nouveau : nouvelle identité, l'ancien curseur reste mort.
    let x2 = read_all(&server, "X", &[ALPHA]);
    assert_ne!(x2, x);
    let mut cx2 = ready(&server, &x2);
    assert_eq!(tool_error(&tool(&mut cx2, 5, "list_sessions", json!({ "cursor": cursor_x }))), "invalid_cursor");

    // Y poursuit sa lecture paginée, inchangée.
    let r = tool(&mut cy, 2, "list_sessions", json!({ "cursor": cursor_y }));
    assert_eq!(ok(&r)["sessions"].as_array().unwrap().len(), 1);
    assert_eq!(ok(&r)["incomplete"], false);
    // Le retrait ne touche ni l'instantané ni ses sessions : le serveur n'a aucune prise sur elles.
    assert_eq!(server.published(), before);
    assert_eq!(server.clients().iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["Y", "X"]);
}

/// L'expiration est vérifiée à chaque lecture, page comprise.
#[test]
fn expiration_a_chaque_lecture() {
    let (server, clock) = enabled();
    let x = grant(&server, "X", &[ALPHA], &[Category::Sessions], GrantDuration::Minutes(15));
    let mut cx = ready(&server, &x);
    let page = tool(&mut cx, 1, "list_sessions", json!({ "limit": 2 }));
    let cursor = ok(&page)["nextCursor"].as_str().unwrap().to_string();
    clock.advance(14 * MINUTE);
    assert_eq!(server.clients()[0].status, ClientStatus::Active);
    clock.advance(MINUTE);
    assert_eq!(server.clients()[0].status, ClientStatus::Expired);
    assert_eq!(rpc_error(&tool(&mut cx, 2, "list_sessions", json!({ "cursor": cursor }))), UNAUTHORIZED);
    assert_eq!(server.refusals().last().unwrap().reason, RefusalReason::Expired);
}

/// Un curseur vieillit seul, même sous une autorisation valide.
#[test]
fn curseur_expire() {
    let (server, clock) = enabled();
    let x = read_all(&server, "X", &[ALPHA]);
    let mut cx = ready(&server, &x);
    let page = tool(&mut cx, 1, "list_sessions", json!({ "limit": 2 }));
    let cursor = ok(&page)["nextCursor"].as_str().unwrap().to_string();
    clock.advance(CURSOR_TTL_MS + 1);
    assert_eq!(tool_error(&tool(&mut cx, 2, "list_sessions", json!({ "cursor": cursor }))), "invalid_cursor");
}

/// La fermeture d'Inser retire tout : autorisations, curseurs, voies.
#[test]
fn fermeture_retire_tout() {
    let (server, _) = enabled();
    let x = read_all(&server, "X", &[ALPHA]);
    let mut cx = ready(&server, &x);
    server.shutdown();
    assert!(!server.enabled());
    assert!(server.clients().is_empty());
    assert_eq!(rpc_error(&tool(&mut cx, 1, "list_projects", json!({}))), UNAUTHORIZED);
    // Rallumer après la fermeture est impossible.
    server.set_enabled(true);
    assert!(!server.enabled());
}

// ---------- flux réels : paire anonyme en mémoire, socket Unix éphémère ----------

async fn send(w: &mut (impl tokio::io::AsyncWrite + Unpin), v: Value) {
    use tokio::io::AsyncWriteExt as _;
    w.write_all(format!("{v}\n").as_bytes()).await.unwrap();
}

/// Un envoi qui peut échouer : le serveur a peut-être déjà fermé la voie.
async fn send_quiet(w: &mut (impl tokio::io::AsyncWrite + Unpin), v: Value) -> std::io::Result<()> {
    use tokio::io::AsyncWriteExt as _;
    w.write_all(format!("{v}\n").as_bytes()).await?;
    w.flush().await
}

async fn recv(r: &mut (impl tokio::io::AsyncBufRead + Unpin)) -> Option<Value> {
    use tokio::io::AsyncBufReadExt as _;
    let mut line = String::new();
    // Une voie fermée par le serveur peut finir sur une remise à zéro plutôt qu'une fin propre.
    let n = tokio::time::timeout(crate::test_wait::PATIENCE, r.read_line(&mut line)).await.expect("réponse à temps").unwrap_or(0);
    (n > 0).then(|| serde_json::from_str(&line).unwrap())
}

fn req(id: u64, method: &str, params: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
}

/// Paire de flux anonymes : deux clients, retrait de l'un pendant sa pagination, l'autre
/// continue ; la fermeture clôt les flux.
#[tokio::test]
async fn flux_memoire_deux_clients_et_retrait() {
    let (server, _) = enabled();
    let x = read_all(&server, "X", &[ALPHA]);
    let y = read_all(&server, "Y", &[BETA]);
    let (xa, xb) = tokio::io::duplex(64 * 1024);
    let (ya, yb) = tokio::io::duplex(64 * 1024);
    let (xr, xw) = tokio::io::split(xb);
    let (yr, yw) = tokio::io::split(yb);
    let tx = tokio::spawn(server.clone().serve(x.clone(), xr, xw));
    let ty = tokio::spawn(server.clone().serve(y.clone(), yr, yw));
    let (xr, mut xw) = tokio::io::split(xa);
    let (yr, mut yw) = tokio::io::split(ya);
    let mut xr = tokio::io::BufReader::new(xr);
    let mut yr = tokio::io::BufReader::new(yr);

    for (w, r) in [(&mut xw, &mut xr), (&mut yw, &mut yr)] {
        send(w, req(0, "initialize", json!({ "protocolVersion": "2025-06-18" }))).await;
        assert!(recv(r).await.unwrap()["result"].is_object());
        send(w, json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })).await;
    }
    send(&mut xw, req(1, "tools/call", json!({ "name": "list_sessions", "arguments": { "limit": 2 } }))).await;
    let page = recv(&mut xr).await.unwrap();
    let cursor = page["result"]["structuredContent"]["nextCursor"].as_str().unwrap().to_string();
    assert_minimal(&page.to_string());

    // Le retrait ferme le flux de X sans attendre sa prochaine demande : l'ancien curseur ne
    // trouve plus personne pour le servir.
    server.revoke(&x);
    assert!(recv(&mut xr).await.is_none(), "flux de X fermé au retrait");
    let _ = send_quiet(&mut xw, req(2, "tools/call", json!({ "name": "list_sessions", "arguments": { "cursor": cursor } }))).await;
    assert!(recv(&mut xr).await.is_none(), "aucune page après le retrait");

    send(&mut yw, req(1, "tools/call", json!({ "name": "list_sessions", "arguments": {} }))).await;
    let r = recv(&mut yr).await.unwrap();
    assert_eq!(r["result"]["structuredContent"]["sessions"].as_array().unwrap().len(), 3);

    server.shutdown();
    assert!(recv(&mut yr).await.is_none(), "flux clos à la fermeture");
    tx.await.unwrap().unwrap();
    ty.await.unwrap().unwrap();
}

/// IPC Unix éphémère dans un dossier de test : une voie par client, privée, retirée au retrait
/// et à la fermeture ; aucune exposition réseau.
#[cfg(unix)]
#[tokio::test]
async fn ipc_unix_ephemere() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("ctl");
    let (server, _) = fixture();
    let x = read_all(&server, "X", &[ALPHA]);
    let y = read_all(&server, "Y", &[BETA]);
    // Éteint : aucune voie.
    assert!(server.listen_unix(&x, &root).is_err());
    server.set_enabled(true);
    let px = server.listen_unix(&x, &root).unwrap();
    let py = server.listen_unix(&y, &root).unwrap();
    assert_ne!(px, py);
    assert!(px.starts_with(&root));
    assert_eq!(std::fs::metadata(&root).unwrap().permissions().mode() & 0o777, 0o700);
    assert_eq!(std::fs::metadata(&px).unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(server.clients().iter().find(|c| c.id == x).unwrap().endpoint.as_deref(), Some(px.as_path()));

    let stream = tokio::net::UnixStream::connect(&px).await.unwrap();
    let (r, mut w) = stream.into_split();
    let mut r = tokio::io::BufReader::new(r);
    send(&mut w, req(0, "initialize", json!({ "protocolVersion": "2025-06-18" }))).await;
    assert!(recv(&mut r).await.unwrap()["result"].is_object());
    send(&mut w, req(1, "tools/call", json!({ "name": "list_projects", "arguments": {} }))).await;
    let r1 = recv(&mut r).await.unwrap();
    assert_eq!(r1["result"]["structuredContent"]["projects"][0]["name"], "alpha");

    server.revoke(&x);
    assert!(!px.exists(), "voie de X retirée");
    assert!(recv(&mut r).await.is_none(), "flux ouvert de X fermé au retrait");
    let _ = send_quiet(&mut w, req(2, "tools/call", json!({ "name": "list_projects", "arguments": {} }))).await;
    assert!(recv(&mut r).await.is_none());
    assert!(tokio::net::UnixStream::connect(&px).await.is_err(), "reconnexion impossible");

    let stream = tokio::net::UnixStream::connect(&py).await.unwrap();
    let (r, mut w) = stream.into_split();
    let mut r = tokio::io::BufReader::new(r);
    send(&mut w, req(0, "initialize", json!({}))).await;
    assert!(recv(&mut r).await.unwrap()["result"].is_object());
    send(&mut w, req(1, "tools/call", json!({ "name": "list_projects", "arguments": {} }))).await;
    assert_eq!(recv(&mut r).await.unwrap()["result"]["structuredContent"]["projects"][0]["name"], "beta");

    server.shutdown();
    assert!(!py.exists(), "voie de Y retirée à la fermeture");
    assert!(recv(&mut r).await.is_none());
}

// ---------- protection de chaque voie ----------

/// Raccord de l'interface : la voie s'ouvre depuis un fil hors runtime (celui des réglages), sur
/// le runtime fourni, et le dossier par défaut reste un sous-dossier dédié.
#[cfg(unix)]
#[test]
fn voie_ouverte_hors_runtime() {
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("ctl");
    let (server, _) = fixture();
    let x = read_all(&server, "X", &[ALPHA]);
    assert!(server.open_endpoint(&x, runtime.handle(), &root).is_err(), "éteint : aucune voie");
    server.set_enabled(true);
    let path = server.open_endpoint(&x, runtime.handle(), &root).unwrap();
    assert_eq!(server.open_endpoint(&x, runtime.handle(), &root).unwrap(), path, "une seule voie par client");
    let reply = runtime.block_on(async {
        let (r, mut w) = tokio::net::UnixStream::connect(&path).await.unwrap().into_split();
        let mut r = tokio::io::BufReader::new(r);
        send(&mut w, req(0, "initialize", json!({}))).await;
        recv(&mut r).await.unwrap()
    });
    assert!(reply["result"].is_object());
    server.set_enabled(false);
    assert!(!path.exists(), "voie retirée à l'extinction");
    assert!(server.clients()[0].endpoint.is_none());
    assert_eq!(default_endpoint_dir().file_name().unwrap(), "inser-control");
}

/// Une autorisation expirée sur un flux ouvert : la demande suivante est refusée, consignée,
/// puis la voie se ferme. L'autre client garde la sienne.
#[tokio::test]
async fn flux_expire_refuse_puis_ferme() {
    let (server, clock) = enabled();
    let x = grant(&server, "X", &[ALPHA], &[Category::Sessions], GrantDuration::Minutes(5));
    let y = read_all(&server, "Y", &[BETA]);
    let (xa, xb) = tokio::io::duplex(64 * 1024);
    let (ya, yb) = tokio::io::duplex(64 * 1024);
    let (sr, sw) = tokio::io::split(xb);
    let tx = tokio::spawn(server.clone().serve(x.clone(), sr, sw));
    let (sr, sw) = tokio::io::split(yb);
    let ty = tokio::spawn(server.clone().serve(y.clone(), sr, sw));
    let (xr, mut xw) = tokio::io::split(xa);
    let (yr, mut yw) = tokio::io::split(ya);
    let mut xr = tokio::io::BufReader::new(xr);
    let mut yr = tokio::io::BufReader::new(yr);
    for (w, r) in [(&mut xw, &mut xr), (&mut yw, &mut yr)] {
        send(w, req(0, "initialize", json!({}))).await;
        assert!(recv(r).await.unwrap()["result"].is_object());
    }
    clock.advance(5 * MINUTE);
    send(&mut xw, req(1, "tools/call", json!({ "name": "list_projects", "arguments": {} }))).await;
    assert_eq!(recv(&mut xr).await.unwrap()["error"]["code"], UNAUTHORIZED);
    assert!(recv(&mut xr).await.is_none(), "voie fermée après le refus");
    assert_eq!(server.refusals().last().unwrap().reason, RefusalReason::Expired);
    tx.await.unwrap().unwrap();

    send(&mut yw, req(1, "tools/call", json!({ "name": "list_projects", "arguments": {} }))).await;
    assert_eq!(recv(&mut yr).await.unwrap()["result"]["structuredContent"]["projects"][0]["name"], "beta");
    server.shutdown();
    assert!(recv(&mut yr).await.is_none());
    ty.await.unwrap().unwrap();
}

/// Retirer un client ferme ses flux, même inactifs, sans toucher ceux des autres ni l'instantané.
#[tokio::test]
async fn retrait_ferme_les_flux_inactifs() {
    let (server, _) = enabled();
    let x = read_all(&server, "X", &[ALPHA]);
    let y = read_all(&server, "Y", &[BETA]);
    let mut ends = Vec::new();
    let mut tasks = Vec::new();
    for c in [&x, &x, &y] {
        let (a, b) = tokio::io::duplex(64 * 1024);
        let (sr, sw) = tokio::io::split(b);
        tasks.push(tokio::spawn(server.clone().serve(c.clone(), sr, sw)));
        let (r, w) = tokio::io::split(a);
        ends.push((tokio::io::BufReader::new(r), w));
    }
    let before = server.published();
    assert!(server.revoke(&x));
    for (r, _) in ends.iter_mut().take(2) {
        assert!(recv(r).await.is_none(), "flux de X fermé");
    }
    let (yr, yw) = &mut ends[2];
    send(yw, req(0, "initialize", json!({}))).await;
    assert!(recv(yr).await.unwrap()["result"].is_object(), "Y garde sa voie");
    assert_eq!(server.published(), before);
    server.shutdown();
    for t in tasks {
        t.await.unwrap().unwrap();
    }
}

/// Le nombre de connexions simultanées d'une voie est borné : la suivante est fermée aussitôt
/// et consignée ; une place libérée se reprend.
#[cfg(unix)]
#[tokio::test]
async fn ipc_unix_connexions_bornees() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("ctl");
    let (server, _) = enabled();
    let x = read_all(&server, "X", &[ALPHA]);
    let path = server.listen_unix(&x, &root).unwrap();
    let mut open = Vec::new();
    for _ in 0..CONNECTIONS_PER_CLIENT {
        let (r, mut w) = tokio::net::UnixStream::connect(&path).await.unwrap().into_split();
        let mut r = tokio::io::BufReader::new(r);
        send(&mut w, req(0, "initialize", json!({}))).await;
        assert!(recv(&mut r).await.unwrap()["result"].is_object());
        open.push((r, w));
    }
    let (r, _w) = tokio::net::UnixStream::connect(&path).await.unwrap().into_split();
    let mut r = tokio::io::BufReader::new(r);
    assert!(recv(&mut r).await.is_none(), "connexion de trop fermée");
    assert_eq!(server.refusals().last().unwrap().reason, RefusalReason::TooManyConnections);
    // Une place se libère : une nouvelle connexion est servie.
    drop(open.pop());
    // Une seule borne pour toute la reprise, attentes de `recv` comprises.
    let served = tokio::time::timeout(crate::test_wait::PATIENCE, async {
        loop {
            let (r, mut w) = tokio::net::UnixStream::connect(&path).await.unwrap().into_split();
            let mut r = tokio::io::BufReader::new(r);
            if send_quiet(&mut w, req(0, "initialize", json!({}))).await.is_ok() && recv(&mut r).await.is_some() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await;
    assert!(served.is_ok(), "place libérée reprise");
    server.shutdown();
}

/// Aucune voie dans un dossier ouvert à d'autres, ni sur un chemin que la socket ne peut pas
/// porter, ni à travers un lien ; rien n'est créé dans ces cas.
#[cfg(unix)]
#[tokio::test]
async fn ipc_unix_dossier_ouvert_ou_chemin_trop_long() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().unwrap();
    let (server, _) = enabled();
    let x = read_all(&server, "X", &[ALPHA]);
    let open = dir.path().join("ouvert");
    std::fs::create_dir(&open).unwrap();
    std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o755)).unwrap();
    let e = server.listen_unix(&x, &open).unwrap_err();
    assert_eq!(e.kind(), std::io::ErrorKind::PermissionDenied);
    assert_eq!(std::fs::read_dir(&open).unwrap().count(), 0);
    let long = dir.path().join("l".repeat(SOCKET_PATH_MAX));
    let e = server.listen_unix(&x, &long).unwrap_err();
    assert_eq!(e.kind(), std::io::ErrorKind::InvalidInput);
    assert!(!long.exists(), "aucun dossier créé");
    // Un lien vers un dossier privé n'est pas suivi.
    let private = dir.path().join("prive");
    std::fs::create_dir(&private).unwrap();
    std::fs::set_permissions(&private, std::fs::Permissions::from_mode(0o700)).unwrap();
    let link = dir.path().join("lien");
    std::os::unix::fs::symlink(&private, &link).unwrap();
    assert!(server.listen_unix(&x, &link).is_err());
    assert_eq!(std::fs::read_dir(&private).unwrap().count(), 0);
    assert!(server.clients()[0].endpoint.is_none());
}

/// Le pont stdio relaie un client MCP lancé en sous-processus vers sa voie locale, et s'arrête
/// quand la voie se ferme (retrait).
#[cfg(unix)]
#[tokio::test]
async fn pont_stdio_vers_la_voie() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("ctl");
    let (server, _) = enabled();
    let x = read_all(&server, "X", &[ALPHA]);
    let path = server.listen_unix(&x, &root).unwrap();
    // L'entrée et la sortie standard du pont, simulées par deux paires anonymes.
    let (stdin_client, stdin_bridge) = tokio::io::duplex(64 * 1024);
    let (stdout_bridge, stdout_client) = tokio::io::duplex(64 * 1024);
    let bridge = tokio::spawn({
        let path = path.clone();
        async move { bridge_unix(&path, stdin_bridge, stdout_bridge).await }
    });
    let mut w = stdin_client;
    let mut r = tokio::io::BufReader::new(stdout_client);
    send(&mut w, req(0, "initialize", json!({ "protocolVersion": "2025-06-18" }))).await;
    assert_eq!(recv(&mut r).await.unwrap()["result"]["serverInfo"]["name"], "inser-control");
    send(&mut w, req(1, "tools/call", json!({ "name": "list_projects", "arguments": {} }))).await;
    let page = recv(&mut r).await.unwrap();
    assert_eq!(page["result"]["structuredContent"]["projects"][0]["name"], "alpha");
    assert_minimal(&page.to_string());
    server.revoke(&x);
    assert!(recv(&mut r).await.is_none(), "sortie close au retrait");
    let end = tokio::time::timeout(crate::test_wait::PATIENCE, bridge).await.expect("pont arrêté").unwrap().unwrap();
    assert_eq!(end, BridgeEnd::ChannelClosed, "entrée encore ouverte : la voie a fermé");
    // Sans voie : le pont échoue sans rien écrire.
    let (_i, stdin_bridge) = tokio::io::duplex(1024);
    let (stdout_bridge, _o) = tokio::io::duplex(1024);
    assert!(bridge_unix(&path, stdin_bridge, stdout_bridge).await.is_err());
}
