//! US23 · T116 · Moteur réel sans l'exécuter : messages du protocole inventés, tube simulé en
//! mémoire, plan de lancement, validation de l'exécutable et profils éphémères.

use super::cdp::{key_events, modifier_bits, pump, CdpCodec, Framer, MessageTooLarge, MAX_MESSAGE_BYTES};
use super::launch::{create_profile, launch_plan, remove_profile, FORBIDDEN_FLAGS, PROFILE_MARKER};
use super::*;

use serde_json::{json, Value};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn viewport() -> Viewport {
    Viewport::clamped(800, 600, 200)
}

fn bytes(v: Value) -> Vec<u8> {
    serde_json::to_vec(&v).unwrap()
}

/// Une cible attachée et prête : rend le codec et les ids des messages de réglage.
fn ready_codec() -> CdpCodec {
    let mut c = CdpCodec::new(viewport());
    let start = c.start();
    assert!(c.incoming(&bytes(json!({ "id": start[0]["id"], "result": {} }))).events.is_empty(), "le refus des téléchargements ne suffit pas");
    let create = start.iter().find(|m| m["method"] == "Target.createTarget").unwrap()["id"].as_u64().unwrap();
    let inc = c.incoming(&bytes(json!({ "id": create, "result": { "targetId": "T1" } })));
    let attach = &inc.replies[0];
    assert_eq!(attach["method"], "Target.attachToTarget");
    assert_eq!(attach["params"], json!({ "targetId": "T1", "flatten": true }));
    let inc = c.incoming(&bytes(json!({ "id": attach["id"], "result": { "sessionId": "S1" } })));
    let setup: Vec<u64> = inc.replies.iter().map(|m| m["id"].as_u64().unwrap()).collect();
    let mut ready = Vec::new();
    for id in setup {
        ready.extend(c.incoming(&bytes(json!({ "id": id, "result": {} }))).events);
    }
    assert_eq!(ready, vec![EngineEvent::Ready]);
    c
}

fn method(messages: &[Value]) -> Vec<&str> {
    messages.iter().map(|m| m["method"].as_str().unwrap()).collect()
}

#[test]
fn framing_splits_on_nul_and_refuses_oversized_messages() {
    let mut f = Framer::default();
    assert_eq!(f.push(b"{\"a\":1}\0{\"b\"").unwrap(), vec![b"{\"a\":1}".to_vec()]);
    assert_eq!(f.push(b":2}\0").unwrap(), vec![b"{\"b\":2}".to_vec()]);
    let mut f = Framer::default();
    assert_eq!(f.push(&vec![b'x'; MAX_MESSAGE_BYTES + 1]), Err(MessageTooLarge));
    assert_eq!(cdp::encode(&json!({ "id": 1 })).last(), Some(&0));
}

#[test]
fn startup_denies_downloads_creates_its_own_target_and_enables_the_guard() {
    let mut c = CdpCodec::new(viewport());
    assert!(c.command(&EngineCommand::Navigate("http://127.0.0.1:3000/".into())).is_empty(), "rien avant d'être prêt");
    let start = c.start();
    assert_eq!(method(&start), vec!["Browser.setDownloadBehavior", "Target.setDiscoverTargets", "Target.createTarget"]);
    assert_eq!(start[0]["params"], json!({ "behavior": "deny" }));
    assert_eq!(start[2]["params"], json!({ "url": "about:blank" }));
    let create = start[2]["id"].as_u64().unwrap();
    let attach = c.incoming(&bytes(json!({ "id": create, "result": { "targetId": "T1" } }))).replies;
    let setup = c.incoming(&bytes(json!({ "id": attach[0]["id"], "result": { "sessionId": "S1" } }))).replies;
    assert_eq!(method(&setup), vec!["Page.enable", "Fetch.enable", "Emulation.setDeviceMetricsOverride", "Emulation.setFocusEmulationEnabled", "Page.setInterceptFileChooserDialog"]);
    assert!(setup.iter().all(|m| m["sessionId"] == "S1"));
    assert_eq!(setup[1]["params"]["patterns"], json!([{ "urlPattern": "*", "resourceType": "Document", "requestStage": "Request" }]));
    assert_eq!(setup[2]["params"], json!({ "width": 800, "height": 600, "deviceScaleFactor": 2.0, "mobile": false }));
    // Une garde refusée : jamais prêt.
    let inc = c.incoming(&bytes(json!({ "id": setup[1]["id"], "error": { "code": -32000, "message": "Fetch indisponible" } })));
    assert_eq!(inc.events, vec![EngineEvent::StartFailed("Fetch indisponible".into())]);
    for m in [&setup[0], &setup[2], &setup[3], &setup[4]] {
        assert!(c.incoming(&bytes(json!({ "id": m["id"], "result": {} }))).events.is_empty());
    }
    // Échec de création de la cible.
    let mut c = CdpCodec::new(viewport());
    let id = c.start()[2]["id"].clone();
    assert!(matches!(c.incoming(&bytes(json!({ "id": id, "error": { "message": "non" } }))).events[..], [EngineEvent::StartFailed(_)]));
}

#[test]
fn paused_requests_map_main_frame_redirect_and_subframe() {
    let mut c = ready_codec();
    let main = c.incoming(&bytes(json!({ "method": "Fetch.requestPaused", "sessionId": "S1", "params": {
        "requestId": "R1", "frameId": "T1", "resourceType": "Document", "request": { "url": "http://exemple.invalid/" }, "redirectedRequestId": "R0" } })));
    assert_eq!(main.events, vec![EngineEvent::NavigationRequest { request: "R1".into(), url: "http://exemple.invalid/".into(), main_frame: true, redirect: true }]);
    let sub = c.incoming(&bytes(json!({ "method": "Fetch.requestPaused", "sessionId": "S1", "params": {
        "requestId": "R2", "frameId": "F9", "resourceType": "Document", "request": { "url": "http://127.0.0.1:3000/frame" } } })));
    assert_eq!(sub.events, vec![EngineEvent::NavigationRequest { request: "R2".into(), url: "http://127.0.0.1:3000/frame".into(), main_frame: false, redirect: false }]);
    // Un événement d'une autre session est ignoré.
    assert!(c.incoming(&bytes(json!({ "method": "Fetch.requestPaused", "sessionId": "AUTRE", "params": { "requestId": "R3", "frameId": "T1", "request": { "url": "http://x.invalid/" } } }))).events.is_empty());
    assert_eq!(method(&c.command(&EngineCommand::Continue("R1".into()))), vec!["Fetch.continueRequest"]);
    let fail = c.command(&EngineCommand::Fail("R1".into()));
    assert_eq!(fail[0]["params"], json!({ "requestId": "R1", "errorReason": "Aborted" }));
}

#[test]
fn frames_are_decoded_acknowledged_and_bounded() {
    let mut c = ready_codec();
    let png = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    let data = data_encoding::BASE64.encode(&png);
    let inc = c.incoming(&bytes(json!({ "method": "Page.screencastFrame", "sessionId": "S1", "params": { "data": data, "sessionId": 7, "metadata": {} } })));
    assert_eq!(inc.events, vec![EngineEvent::Frame { png: png.to_vec(), ack: 7 }]);
    let bad = c.incoming(&bytes(json!({ "method": "Page.screencastFrame", "sessionId": "S1", "params": { "data": "%%%", "sessionId": 8 } })));
    assert_eq!(bad.events, vec![EngineEvent::Frame { png: vec![], ack: 8 }], "acquittée même illisible");
    let ack = c.command(&EngineCommand::AckFrame(7));
    assert_eq!((ack[0]["method"].as_str(), &ack[0]["params"]), (Some("Page.screencastFrameAck"), &json!({ "sessionId": 7 })));
    let setup = c.command(&EngineCommand::Foreground(true));
    assert!(setup.is_empty(), "ne pas filmer le document vierge initial");
    let committed = c.incoming(&bytes(json!({"method":"Page.frameNavigated","sessionId":"S1","params":{"frame":{"id":"T1","url":"http://127.0.0.1:3000/"}}})));
    assert!(committed.replies.is_empty(), "la page n'est pas encore active");
    let start = c.incoming(&bytes(json!({"method":"Page.loadEventFired","sessionId":"S1","params":{}}))).replies;
    assert_eq!(method(&start), vec!["Page.startScreencast", "Page.getNavigationHistory"]);
    let history = c.incoming(&bytes(json!({"id":start[1]["id"],"result":{"currentIndex":1,"entries":[{"id":1,"url":"about:blank"},{"id":2,"url":"http://127.0.0.1:3000/"}]}})));
    assert_eq!(history.events, [EngineEvent::History {can_go_back:false,can_go_forward:false}]);
    assert_eq!(start[0]["params"], json!({ "format": "png", "maxWidth": 1600, "maxHeight": 1200, "everyNthFrame": 1 }));
    let resize = c.command(&EngineCommand::Resize(Viewport::clamped(400, 300, 100)));
    // U23-A03 : la diffusion repart à la confirmation de la taille.
    assert_eq!(method(&resize), vec!["Emulation.setDeviceMetricsOverride"]);
    let confirmed = c.incoming(&bytes(json!({ "id": resize[0]["id"], "result": {} }))).replies;
    assert_eq!(method(&confirmed), vec!["Page.stopScreencast", "Page.startScreencast"]);
    assert_eq!(method(&c.command(&EngineCommand::Foreground(false))), vec!["Page.stopScreencast"]);
    assert_eq!(method(&c.command(&EngineCommand::Resize(Viewport::clamped(500, 300, 100)))), vec!["Emulation.setDeviceMetricsOverride"]);
}

#[test]
fn navigation_history_and_failures_are_reported() {
    let mut c = ready_codec();
    let inc = c.incoming(&bytes(json!({ "method": "Page.frameNavigated", "sessionId": "S1", "params": { "frame": { "id": "T1", "url": "http://127.0.0.1:3000/a", "urlFragment": "#x" } } })));
    assert_eq!(inc.events, vec![EngineEvent::Committed { url: "http://127.0.0.1:3000/a#x".into() }]);
    assert!(inc.replies.is_empty());
    let active = c.incoming(&bytes(json!({"method":"Page.loadEventFired","sessionId":"S1","params":{}})));
    assert_eq!(method(&active.replies), vec!["Page.getNavigationHistory"]);
    let history = active.replies[0]["id"].clone();
    let inc = c.incoming(&bytes(json!({ "id": history, "result": { "currentIndex": 1, "entries": [{ "id": 10, "url": "u0" }, { "id": 11, "url": "u1" }] } })));
    assert_eq!(inc.events, vec![EngineEvent::History { can_go_back: true, can_go_forward: false }]);
    // Sous-cadre : aucune validation du cadre principal.
    assert!(c.incoming(&bytes(json!({ "method": "Page.frameNavigated", "sessionId": "S1", "params": { "frame": { "id": "F2", "parentId": "T1", "url": "http://x.invalid/" } } }))).events.is_empty());

    let back = c.command(&EngineCommand::Back);
    assert_eq!(method(&back), vec!["Page.getNavigationHistory"]);
    let inc = c.incoming(&bytes(json!({ "id": back[0]["id"], "result": { "currentIndex": 1, "entries": [{ "id": 10, "url": "u0" }, { "id": 11, "url": "u1" }] } })));
    assert_eq!(inc.replies[0]["method"], "Page.navigateToHistoryEntry");
    assert_eq!(inc.replies[0]["params"], json!({ "entryId": 10 }));
    let fwd = c.command(&EngineCommand::Forward);
    let inc = c.incoming(&bytes(json!({ "id": fwd[0]["id"], "result": { "currentIndex": 1, "entries": [{ "id": 10 }, { "id": 11 }] } })));
    assert!(inc.replies.is_empty());
    assert!(inc.events.contains(&EngineEvent::LoadFailed { url: String::new(), error: "net::ERR_ABORTED".into() }), "navigation impossible : rien n'attend");

    let nav = c.command(&EngineCommand::Navigate("http://127.0.0.1:3000/b".into()));
    let inc = c.incoming(&bytes(json!({ "id": nav[0]["id"], "result": { "frameId": "T1", "errorText": "net::ERR_CONNECTION_REFUSED" } })));
    assert_eq!(inc.events, vec![EngineEvent::LoadFailed { url: "http://127.0.0.1:3000/b".into(), error: "net::ERR_CONNECTION_REFUSED".into() }]);
    let inc = c.incoming(&bytes(json!({ "method": "Page.navigatedWithinDocument", "sessionId": "S1", "params": { "frameId": "T1", "url": "http://127.0.0.1:3000/b#y" } })));
    assert_eq!(inc.events, vec![EngineEvent::SameDocument { url: "http://127.0.0.1:3000/b#y".into() }]);
    assert_eq!(c.incoming(&bytes(json!({ "method": "Page.loadEventFired", "sessionId": "S1", "params": {} }))).events, vec![EngineEvent::Loaded]);
}

#[test]
fn popups_dialogs_crashes_and_detach_are_contained() {
    let mut c = ready_codec();
    let inc = c.incoming(&bytes(json!({ "method": "Target.targetCreated", "params": { "targetInfo": { "targetId": "T2", "openerId": "T1", "type": "page", "url": "http://exemple.invalid/pop" } } })));
    assert_eq!(inc.events, vec![EngineEvent::Popup { url: "http://exemple.invalid/pop".into() }]);
    assert_eq!((inc.replies[0]["method"].as_str(), &inc.replies[0]["params"]), (Some("Target.closeTarget"), &json!({ "targetId": "T2" })));
    // Une cible d'un autre ouvreur n'est pas touchée.
    assert!(c.incoming(&bytes(json!({ "method": "Target.targetCreated", "params": { "targetInfo": { "targetId": "T3", "type": "page", "url": "about:blank" } } }))).replies.is_empty());
    let dialog = c.incoming(&bytes(json!({ "method": "Page.javascriptDialogOpening", "sessionId": "S1", "params": { "message": "?" } })));
    assert_eq!(dialog.replies[0]["params"], json!({ "accept": false }));
    assert_eq!(c.incoming(&bytes(json!({ "method": "Inspector.targetCrashed", "sessionId": "S1", "params": {} }))).events, vec![EngineEvent::RendererCrashed]);
    assert!(c.incoming(&bytes(json!({ "method": "Target.detachedFromTarget", "params": { "sessionId": "S1" } }))).fatal.is_some());
    assert!(c.incoming(b"pas du json").events.iter().any(|e| matches!(e, EngineEvent::Protocol(_))));
}

#[test]
fn input_is_mapped_to_mouse_keyboard_text_and_focus_queries() {
    let mut c = ready_codec();
    let m = Modifiers { shift: true, ctrl: false, alt: false, meta: true };
    assert_eq!(modifier_bits(m), 12);
    let click = c.command(&EngineCommand::Click { x: 5.0, y: 6.0, button: PointerButton::Left, count: 2, modifiers: Modifiers::default() });
    assert_eq!(click.iter().map(|m| m["params"]["type"].as_str().unwrap()).collect::<Vec<_>>(), vec!["mousePressed", "mouseReleased"]);
    assert_eq!(click[0]["params"]["clickCount"], 2);
    let wheel = c.command(&EngineCommand::Scroll { x: 1.0, y: 2.0, dx: 0.0, dy: 120.0 });
    assert_eq!(wheel[0]["params"]["type"], "mouseWheel");
    assert_eq!(c.command(&EngineCommand::Text("é".into()))[0]["params"], json!({ "text": "é" }));
    let (down, up) = key_events(Key::Enter, Modifiers::default());
    assert_eq!((down["type"].as_str(), down["text"].as_str(), up["type"].as_str()), (Some("keyDown"), Some("\r"), Some("keyUp")));
    let (down, _) = key_events(Key::Tab, Modifiers { shift: true, ..Modifiers::default() });
    assert_eq!((down["type"].as_str(), down["modifiers"].as_u64()), (Some("rawKeyDown"), Some(8)));
    let (down, _) = key_events(Key::Char('a'), Modifiers { meta: true, ..Modifiers::default() });
    assert_eq!(down["commands"], json!(["selectAll"]));
    assert!(down.get("text").is_none(), "un raccourci n'insère pas de texte");
    let mut c = ready_codec();
    let click = c.command(&EngineCommand::Click{x:6.0,y:8.0,button:PointerButton::Left,count:1,modifiers:Modifiers::default()});
    assert!(c.command(&EngineCommand::QueryFocus).is_empty(), "le clic doit être livré avant la lecture du focus");
    let focus = c.incoming(&bytes(json!({"id":click[1]["id"],"result":{}}))).replies;
    assert_eq!(focus[0]["method"], "Runtime.evaluate");
    assert_eq!(focus[0]["params"]["expression"], cdp::FOCUS_EXPRESSION);
    let inc = c.incoming(&bytes(json!({ "id": focus[0]["id"], "result": { "result": { "type": "object", "value": { "tag": "input", "editable": true } } } })));
    assert_eq!(inc.events, vec![EngineEvent::Focus { editable: true, element: Some("input".into()) }]);
}

#[tokio::test]
async fn pump_carries_messages_over_a_private_pipe_and_closes_cleanly() {
    let (engine_side, inser_side) = tokio::io::duplex(1 << 20);
    let (reader, writer) = tokio::io::split(inser_side);
    let (mut engine_read, mut engine_write) = tokio::io::split(engine_side);
    let (cmd_tx, cmd_rx) = tokio::sync::mpsc::channel(8);
    let (ev_tx, mut ev_rx) = tokio::sync::mpsc::channel(8);
    let task = tokio::spawn(pump(reader, writer, CdpCodec::new(viewport()), cmd_rx, ev_tx));

    // Le moteur simulé lit les trois premiers messages et répond à la création de cible.
    let mut framer = Framer::default();
    let mut received = Vec::new();
    let mut buf = vec![0u8; 4096];
    while received.len() < 3 {
        let n = engine_read.read(&mut buf).await.unwrap();
        received.extend(framer.push(&buf[..n]).unwrap());
    }
    let deny: Value = serde_json::from_slice(&received[0]).unwrap();
    let mut accepted = bytes(json!({ "id": deny["id"], "result": {} }));
    accepted.push(0);
    engine_write.write_all(&accepted).await.unwrap();
    let create: Value = serde_json::from_slice(&received[2]).unwrap();
    assert_eq!(create["method"], "Target.createTarget");
    let mut reply = bytes(json!({ "id": create["id"], "result": { "targetId": "T1" } }));
    reply.push(0);
    engine_write.write_all(&reply).await.unwrap();
    loop {
        let n = engine_read.read(&mut buf).await.unwrap();
        let msgs = framer.push(&buf[..n]).unwrap();
        if let Some(m) = msgs.iter().map(|m| serde_json::from_slice::<Value>(m).unwrap()).find(|m| m["method"] == "Target.attachToTarget") {
            let mut r = bytes(json!({ "id": m["id"], "result": { "sessionId": "S1" } }));
            r.push(0);
            engine_write.write_all(&r).await.unwrap();
            break;
        }
    }
    let mut setup = Vec::new();
    while setup.len() < 5 {
        let n = engine_read.read(&mut buf).await.unwrap();
        setup.extend(framer.push(&buf[..n]).unwrap().into_iter().map(|m| serde_json::from_slice::<Value>(&m).unwrap()));
    }
    for m in &setup {
        let mut r = bytes(json!({ "id": m["id"], "result": {} }));
        r.push(0);
        engine_write.write_all(&r).await.unwrap();
    }
    let ready = tokio::time::timeout(crate::test_wait::PATIENCE, ev_rx.recv()).await.unwrap();
    assert_eq!(ready, Some(EngineEvent::Ready));

    // Une commande part, la fermeture de la file demande Browser.close.
    cmd_tx.send(EngineCommand::Text("abc".into())).await.unwrap();
    drop(cmd_tx);
    let result = tokio::time::timeout(crate::test_wait::PATIENCE, task).await.unwrap().unwrap();
    assert_eq!(result, Ok(()));
    let mut tail = Vec::new();
    while let Ok(Ok(n)) = tokio::time::timeout(Duration::from_millis(200), engine_read.read(&mut buf)).await {
        if n == 0 {
            break;
        }
        tail.extend(framer.push(&buf[..n]).unwrap().into_iter().map(|m| serde_json::from_slice::<Value>(&m).unwrap()));
    }
    // US24 : les sondes partent après Ready, avant toute commande de l'onglet.
    let mut expected = cdp::PROOF_PROBES.to_vec();
    expected.extend(["Input.insertText", "Browser.close"]);
    assert_eq!(method(&tail), expected);
}

#[tokio::test]
async fn pump_reports_a_closed_engine_pipe() {
    let (engine_side, inser_side) = tokio::io::duplex(4096);
    let (reader, writer) = tokio::io::split(inser_side);
    let (_cmd_tx, cmd_rx) = tokio::sync::mpsc::channel(8);
    let (ev_tx, _ev_rx) = tokio::sync::mpsc::channel(8);
    let task = tokio::spawn(pump(reader, writer, CdpCodec::new(viewport()), cmd_rx, ev_tx));
    drop(engine_side);
    let result = tokio::time::timeout(crate::test_wait::PATIENCE, task).await.unwrap().unwrap();
    assert!(result.is_err());
}

// ---------- lancement ----------

#[cfg(target_os = "macos")]
fn fake_executable(dir: &std::path::Path, name: &str, mode: u32) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join(name);
    // Jamais exécuté : seule sa forme est contrôlée.
    std::fs::write(&path, b"fichier inerte").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
    path
}

#[cfg(target_os = "macos")]
#[test]
fn only_an_explicit_trusted_executable_is_accepted() {
    use launch::TrustedExecutable;
    let dir = tempfile::tempdir().unwrap();
    let good = fake_executable(dir.path(), "chrome-headless-shell", 0o755);
    let exe = TrustedExecutable::validate(&good, &[]).expect("exécutable accepté");
    assert_eq!(exe.path(), std::fs::canonicalize(&good).unwrap());
    assert!(matches!(TrustedExecutable::validate(std::path::Path::new("chrome-headless-shell"), &[]), Err(UnavailableReason::NotTrusted(_))));
    assert!(matches!(TrustedExecutable::validate(&dir.path().join("absent"), &[]), Err(UnavailableReason::NotTrusted(_))));
    let wrong = fake_executable(dir.path(), "Google Chrome", 0o755);
    assert!(matches!(TrustedExecutable::validate(&wrong, &[]), Err(UnavailableReason::NotTrusted(_))));
    let other = tempfile::tempdir().unwrap();
    let writable = fake_executable(other.path(), "chrome-headless-shell", 0o777);
    assert!(matches!(TrustedExecutable::validate(&writable, &[]), Err(UnavailableReason::NotTrusted(_))));
    let third = tempfile::tempdir().unwrap();
    let inert = fake_executable(third.path(), "chrome-headless-shell", 0o644);
    assert!(matches!(TrustedExecutable::validate(&inert, &[]), Err(UnavailableReason::NotTrusted(_))));
    // Dans un dossier de projet ou de session : refusé.
    assert!(matches!(TrustedExecutable::validate(&good, &[dir.path().to_path_buf()]), Err(UnavailableReason::NotTrusted(_))));
    assert!(matches!(launch::engine_from_host(None, &[]), Err(UnavailableReason::NotProvided)));
    let Ok(engine) = launch::engine_from_host(Some(&good), &[]) else { panic!("moteur construit sans lancement") };
    assert_eq!(engine.capabilities().missing(), None);
    let caps = engine.capabilities();
    assert!(caps.element_selection && caps.diagnostics && caps.proof_checked_at_launch, "US24 annoncée, ouverte après démonstration");
}

#[cfg(target_os = "macos")]
#[test]
fn the_launch_plan_uses_private_pipes_a_blank_profile_and_no_inherited_environment() {
    let dir = tempfile::tempdir().unwrap();
    let exe = launch::TrustedExecutable::validate(&fake_executable(dir.path(), "chrome-headless-shell", 0o755), &[]).unwrap();
    let profile = std::path::Path::new("/tmp/inser-preview-test/s-x/t1");
    let plan = launch_plan(&exe, profile, Viewport::clamped(1024, 768, 100), &Reach::Local("127.0.0.2".into()));
    let has = |flag: &str| plan.args.iter().any(|a| a == flag);
    assert!(has("--remote-debugging-pipe"));
    assert!(has(&format!("--user-data-dir={}", profile.display())));
    assert!(has("--use-mock-keychain"));
    assert!(has("--deny-permission-prompts"));
    assert!(has("--window-size=1024,768"));
    for arg in &plan.args {
        for flag in FORBIDDEN_FLAGS {
            assert!(!arg.starts_with(flag), "{arg} interdit");
        }
        assert!(!arg.contains("Library/Application Support"), "aucun profil de l'utilisateur : {arg}");
    }
    assert_eq!(plan.args.iter().filter(|a| a.starts_with("--user-data-dir")).count(), 1);
    let keys: Vec<&str> = plan.env.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(keys, vec!["HOME", "TMPDIR", "PATH"]);
    assert!(plan.env.iter().all(|(k, v)| k == "PATH" || v.starts_with("/tmp/inser-preview-test/")));
    assert_eq!(plan.current_dir, profile);
    // DEV-INS-323 : sans accord, le moteur ne connaît que ce Mac et l'hôte du lien vérifié.
    let rule = "--host-resolver-rules=MAP * ~NOTFOUND , EXCLUDE localhost , EXCLUDE *.localhost , EXCLUDE 127.0.0.1 , EXCLUDE ::1 , EXCLUDE 127.0.0.2";
    assert!(has(rule), "{:?}", plan.args);
    assert!(has("--force-webrtc-ip-handling-policy=disable_non_proxied_udp"));
    assert_eq!(plan.args.last().map(String::as_str), Some("about:blank"));
    let open = launch_plan(&exe, profile, Viewport::clamped(1024, 768, 100), &Reach::Anywhere);
    assert!(!open.args.iter().any(|a| a.contains("resolver") || a.contains("webrtc")));
}

/// Un message du moteur pour la page de l'essai.
fn of_page(method: &str, params: Value) -> Vec<u8> {
    bytes(json!({ "method": method, "sessionId": "S1", "params": params }))
}

/// DEV-INS-323 : chaque hôte est signalé une fois, WebSocket compris ; un document garde sa décision.
#[test]
fn the_page_reports_each_requested_host_once() {
    let hosts = |url: &str| requested_host(url).map(|(host, _)| host);
    assert_eq!(hosts("ws://exemple.invalid:81/x").as_deref(), Some("exemple.invalid"));
    assert_eq!(hosts("https://u:p@[2001:db8::1]:8/x").as_deref(), Some("[2001:db8::1]"));
    assert_eq!(hosts("data:text/plain,a://b"), None);
    assert_eq!(hosts("blob:http://127.0.0.1:1/x"), None);

    let mut c = ready_codec();
    let mut told = |method: &str, params: Value| c.incoming(&of_page(method, params)).events;
    let request = |kind: &str, url: &str| json!({ "requestId": "1", "loaderId": "L", "frameId": "F9", "type": kind, "request": { "url": url, "method": "GET" } });
    assert_eq!(told("Network.requestWillBeSent", request("Image", "http://un.invalid/a")), vec![EngineEvent::HostRequested("un.invalid".into(), 80)]);
    assert_eq!(told("Network.requestWillBeSent", request("Fetch", "http://un.invalid/b")), vec![]);
    assert_eq!(told("Network.requestWillBeSent", request("Document", "http://deux.invalid/")), vec![]);
    assert_eq!(told("Network.webSocketCreated", json!({ "requestId": "2", "url": "wss://trois.invalid/x" })), vec![EngineEvent::HostRequested("trois.invalid".into(), 443)]);
}

#[test]
fn profiles_are_private_per_session_and_tab_and_removed_only_with_their_marker() {
    let base = tempfile::tempdir().unwrap();
    let root = base.path().join("apercus");
    let a1 = create_profile(&root, "session-a", TabId(1)).unwrap();
    let a2 = create_profile(&root, "session-a", TabId(2)).unwrap();
    let b1 = create_profile(&root, "session-b", TabId(1)).unwrap();
    assert_ne!(a1, a2);
    assert_ne!(a1.parent(), b1.parent(), "dossier propre à chaque session");
    assert_eq!(a1.parent(), a2.parent());
    assert!(a1.join(PROFILE_MARKER).is_file() && a1.join("tmp").is_dir());
    assert_eq!(std::fs::read_dir(&a1).unwrap().count(), 2, "profil vierge : témoin et tmp seulement");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&a1).unwrap().permissions().mode() & 0o777, 0o700);
    }
    // Un nom de session hostile ne sort pas de la base.
    let odd = create_profile(&root, "../../etc", TabId(3)).unwrap();
    assert!(odd.starts_with(&root));
    assert!(create_profile(std::path::Path::new("relatif"), "a", TabId(1)).is_err());

    // Un dossier sans témoin, la base elle-même ou un chemin extérieur ne sont jamais supprimés.
    let foreign = root.join(a1.parent().unwrap().file_name().unwrap()).join("etranger");
    std::fs::create_dir(&foreign).unwrap();
    assert!(remove_profile(&root, &foreign).is_err());
    assert!(foreign.is_dir());
    assert!(remove_profile(&root, &root).is_err());
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join(PROFILE_MARKER), "inser-preview v1 x 1").unwrap();
    assert!(remove_profile(&root, outside.path()).is_err());
    assert!(outside.path().is_dir());

    remove_profile(&root, &a1).unwrap();
    assert!(!a1.exists());
    assert!(a2.is_dir() && b1.is_dir(), "les autres onglets restent");
    remove_profile(&root, &b1).unwrap();
    assert!(!b1.parent().unwrap().exists(), "dossier de session vide retiré");
}

#[test]
fn restored_document_can_be_displayed_even_without_load_event() {
    let mut c = ready_codec();
    c.command(&EngineCommand::Foreground(true));
    let inc = c.incoming(&bytes(json!({"method":"Page.frameNavigated","sessionId":"S1","params":{
        "type":"BackForwardCacheRestore","frame":{"id":"T1","url":"http://127.0.0.1:3000/"}
    }})));
    assert_eq!(inc.events, [EngineEvent::Committed {url:"http://127.0.0.1:3000/".into()}, EngineEvent::Loaded]);
    assert_eq!(method(&inc.replies), vec!["Page.startScreencast", "Page.getNavigationHistory"]);
}

#[test]
fn profiles_never_remove_a_sibling_or_a_non_managed_copy() {
    let base=tempfile::tempdir().unwrap();
    let root=base.path().join("previews");
    let a=create_profile(&root,"recette",TabId(1)).unwrap();
    let b=create_profile(&root,"recette",TabId(2)).unwrap();
    let sibling=a.with_file_name("copie");
    std::fs::create_dir(&sibling).unwrap();
    std::fs::copy(a.join(PROFILE_MARKER),sibling.join(PROFILE_MARKER)).unwrap();
    assert!(remove_profile(&root,&sibling).is_err());
    assert!(sibling.exists());
    std::fs::copy(a.join(PROFILE_MARKER),b.join(PROFILE_MARKER)).unwrap();
    assert!(remove_profile(&root,&b).is_err());
    assert!(a.exists() && b.exists());
}

#[cfg(unix)]
#[test]
fn profiles_require_real_directories() {
    use std::os::unix::fs::symlink;
    let base=tempfile::tempdir().unwrap();
    let root=base.path().join("previews");
    let outside=tempfile::tempdir().unwrap();
    let a=create_profile(&root,"recette",TabId(1)).unwrap();
    let dir=a.parent().unwrap().to_path_buf();
    remove_profile(&root,&a).unwrap();
    symlink(outside.path(),&dir).unwrap();
    assert!(create_profile(&root,"recette",TabId(2)).is_err());
    assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(),0);
}

/// Reprise au démarrage : un témoin verrouillé est sauté, c'est voulu (autre instance). Une copie
/// du verrou gardée par un enfant lancé par `fork` dans un autre fil, jusqu'à son `exec`, le fait
/// paraître réservé un court moment : la condition est donc attendue, bornée.
fn reap_until(root: &std::path::Path, done: impl Fn() -> bool) -> bool {
    crate::test_wait::until(Duration::from_millis(10), || {
        super::launch::reap(root, Duration::ZERO);
        done()
    })
}

#[test]
fn profiles_reap_only_old_closed_managed_tabs() {
    let base=tempfile::tempdir().unwrap();
    let root=base.path().join("previews");
    let (active, lease) = super::launch::leased_profile(&root,"recette",TabId(1)).unwrap();
    let old=create_profile(&root,"recette",TabId(2)).unwrap();
    let foreign=active.with_file_name("copie");
    std::fs::create_dir(&foreign).unwrap();
    super::launch::reap(&root,std::time::Duration::from_secs(3600));
    assert!(old.is_dir());
    assert!(reap_until(&root, || !old.exists()), "profil fermé et ancien jamais retiré");
    assert!(active.is_dir() && foreign.is_dir());
    drop(lease);
    assert!(reap_until(&root, || !active.exists()), "profil rendu jamais retiré");
    assert!(foreign.is_dir());
}

/// Le banc commun des verrous : un enfant arrêté entre `fork` et `exec` ([`crate::file_lock`]).
#[cfg(target_os = "macos")]
use crate::file_lock::testing::ForkedChild;

/// I83 · course observée sous charge (profil encore là après la fermeture d'un onglet) : un enfant
/// lancé par `fork` dans un autre fil garde une copie du verrou du témoin jusqu'à son `exec`. La
/// fermeture rend son verrou mais ne peut pas le reprendre aussitôt ; elle attend, bornée, puis
/// retire le profil. La reprise au démarrage, elle, saute un témoin tenu.
#[cfg(target_os = "macos")]
#[test]
fn profiles_close_waits_for_a_lock_copy_inherited_by_a_fork() {
    let base=tempfile::tempdir().unwrap();
    let root=base.path().join("previews");
    let (profile, lease) = super::launch::leased_profile(&root,"recette",TabId(1)).unwrap();
    // L'ordre fautif, déterministe : la copie héritée tient encore le témoin après la fermeture.
    let holder = ForkedChild::hold();
    drop(lease);
    let probe = std::fs::OpenOptions::new().read(true).write(true).open(profile.join(PROFILE_MARKER)).unwrap();
    assert!(matches!(probe.try_lock(), Err(std::fs::TryLockError::WouldBlock)), "la copie héritée tient le témoin");
    drop(probe);
    super::launch::reap(&root, Duration::ZERO);
    assert!(profile.is_dir(), "la reprise saute un témoin tenu");
    // La fermeture de l'onglet, chemin de l'échec observé : elle attend la libération.
    let releaser = holder.release_soon();
    let closed = remove_profile(&root, &profile);
    releaser.join().unwrap();
    closed.unwrap();
    assert!(!profile.exists());
    // Un profil vraiment réservé n'est jamais retiré, même après l'attente bornée.
    let (held, lease) = super::launch::leased_profile(&root,"recette",TabId(2)).unwrap();
    assert_eq!(remove_profile(&root, &held).unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
    assert!(held.is_dir());
    drop(lease);
    remove_profile(&root, &held).unwrap();
    assert!(!held.exists());
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn us79_moteur_disparu_refuse_avant_tout_profil() {
    use crate::session_panel::servers::{LinkMode, VerifiedLink};
    let dir = tempfile::tempdir().unwrap();
    let path = fake_executable(dir.path(), launch::ENGINE_FILE_NAME, 0o755);
    let profiles = dir.path().join("profiles");
    let host = PreviewHost::new(launch::engine_from_host(Some(&path), &[]), profiles.clone());
    std::fs::remove_file(path).unwrap();
    let link = VerifiedLink {
        url: "http://127.0.0.1:8000/".into(), task_id: "a".into(),
        mode: LinkMode::Verified, process: None, checked_at_ms: 500,
    };
    let result = host.open(OpenRequest { session: "a", link: &link, viewport: viewport(), now_ms: 500, servers: None }).await;
    assert!(matches!(result, Err(OpenRefusal::Unavailable { reason: UnavailableReason::NotTrusted(_), external }) if external.url == link.url));
    assert!(host.open_tabs("a").is_empty() && !profiles.exists());
}

#[cfg(target_os = "macos")]
#[test]
fn us79_moteur_remplace_ou_racine_ajoutee() {
    let dir = tempfile::tempdir().unwrap();
    let path = fake_executable(dir.path(), launch::ENGINE_FILE_NAME, 0o755);
    let exe = launch::TrustedExecutable::validate(&path, &[]).unwrap();
    let program = std::ffi::CString::new(exe.path().as_os_str().as_encoded_bytes()).unwrap();
    exe.check_before_exec(&program).unwrap();
    let engine = exe.selection();
    assert!(engine.validate(&[]).is_ok());
    let alias = dir.path().join("alias");
    std::os::unix::fs::symlink(dir.path(), &alias).unwrap();
    assert!(engine.validate(&[alias]).is_err());
    std::fs::rename(&path, dir.path().join("old")).unwrap();
    fake_executable(dir.path(), launch::ENGINE_FILE_NAME, 0o755);
    assert!(engine.validate(&[]).is_err(), "même nom, mêmes droits, autre fichier");
    assert!(exe.check_before_exec(&program).is_err());
}

#[cfg(target_os = "macos")]
#[test]
fn us79_moteur_changement_pendant_le_controle_annule_le_lancement() {
    let dir = tempfile::tempdir().unwrap();
    let path = fake_executable(dir.path(), launch::ENGINE_FILE_NAME, 0o755);
    let source = launch::EngineSource::new(|| Err(UnavailableReason::NotProvided));
    let changing = source.clone();
    source.replace(move || {
        let checked = launch::TrustedExecutable::validate(&path, &[]);
        changing.replace(|| Err(UnavailableReason::NotProvided));
        checked
    });
    let result = source.checked(|_| panic!("aucun lancement après changement"));
    assert!(matches!(result, Err(UnavailableReason::NotTrusted(_))));
}

/// DEV-INS-307 : l'onglet de l'agent passe par un relais que rien ne résout, sauf pour les
/// serveurs du fil. Aucun autre onglet ne peut recevoir de relais.
#[cfg(target_os = "macos")]
#[test]
fn dev_ins_307_seuls_les_serveurs_du_fil_contournent_le_relais_ferme() {
    let dir = tempfile::tempdir().unwrap();
    let exe = launch::TrustedExecutable::validate(&fake_executable(dir.path(), "chrome-headless-shell", 0o755), &[]).unwrap();
    let plan = |reach: Reach| launch_plan(&exe, dir.path(), Viewport::clamped(1024, 768, 100), &reach).args;
    let args = plan(Reach::Servers("127.0.0.1".into(), vec![3000, 4000]));
    assert!(args.iter().any(|a| a == "--proxy-server=http://relais.invalid:1"), "{args:?}");
    let bypass = args.iter().find_map(|a| a.strip_prefix("--proxy-bypass-list=")).unwrap();
    let mut hosts = bypass.split(';');
    assert_eq!(hosts.next(), Some("<-loopback>"), "sans lui, tout ce Mac serait joignable");
    for host in hosts {
        assert!(host.ends_with(":3000") || host.ends_with(":4000"), "{host}");
    }
    for reach in [Reach::Local("127.0.0.1".into()), Reach::Anywhere] {
        assert!(!plan(reach).iter().any(|a| a.starts_with("--proxy")));
    }
}

/// DEV-INS-307 : sans le refus des téléchargements, confirmé par le moteur, l'onglet n'est jamais prêt.
/// Un fichier écrit malgré lui arrête le moteur.
#[test]
fn dev_ins_307_pas_d_onglet_sans_refus_confirme_des_telechargements() {
    let until_setup = |deny: Option<Value>| {
        let mut c = CdpCodec::new(viewport());
        let start = c.start();
        let mut events = vec![];
        if let Some(mut answer) = deny {
            answer["id"] = start[0]["id"].clone();
            events.extend(c.incoming(&bytes(answer)).events);
        }
        let attach = c.incoming(&bytes(json!({ "id": start[2]["id"], "result": { "targetId": "T1" } }))).replies;
        for m in c.incoming(&bytes(json!({ "id": attach[0]["id"], "result": { "sessionId": "S1" } }))).replies {
            events.extend(c.incoming(&bytes(json!({ "id": m["id"], "result": {} }))).events);
        }
        (c, events, start[0]["id"].clone())
    };
    assert_eq!(until_setup(Some(json!({ "error": { "code": -32000, "message": "refus impossible" } }))).1, [EngineEvent::StartFailed("refus impossible".into())]);
    let (mut c, events, deny) = until_setup(None);
    assert!(events.is_empty(), "sans réponse, le délai de démarrage le dira : {events:?}");
    assert_eq!(c.incoming(&bytes(json!({ "id": deny, "result": {} }))).events, [EngineEvent::Ready], "une réponse tardive suffit");

    let mut c = ready_codec();
    let event = |c: &mut CdpCodec, method: &str, params: Value| c.incoming(&bytes(json!({ "method": method, "sessionId": "S1", "params": params })));
    event(&mut c, "Page.downloadWillBegin", json!({ "frameId": "T1", "guid": "g", "suggestedFilename": "a.csv" }));
    let written = event(&mut c, "Page.downloadProgress", json!({ "guid": "g", "state": "completed" }));
    assert!(written.fatal.is_some() && written.events.is_empty());
}
