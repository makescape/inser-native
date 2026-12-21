//! Tests purs en mémoire : aucune trame n'est écrite, aucun processus n'est lancé.

use super::claude::{Bridge, BRIDGE_PROTOCOL, SDK_VERSION, parse_args};
use super::parent::{Parent, SYNTH_MODEL, Scenario};
use super::BRIDGE_NAME;
use serde_json::{Value, json};

const THREAD: &str = "T1";

fn bridge_args(extra: &[&str]) -> Vec<String> {
    let mut args = vec![
        "--orcharness-sdk-cli", "/fixture/bin/claude", "-p", "--verbose", "--output-format", "stream-json",
        "--input-format", "stream-json", "--tools", "", "--permission-prompt-tool", "stdio", "--setting-sources=",
    ];
    args.extend_from_slice(extra);
    args.into_iter().map(String::from).collect()
}

fn bridge(extra: &[&str]) -> Bridge {
    Bridge::new(parse_args(&bridge_args(extra)).expect("arguments du pont"))
}

fn user(text: &str) -> String {
    json!({"type":"user","message":{"role":"user","content":text}}).to_string()
}

fn control(id: &str, request: Value) -> String {
    json!({"type":"control_request","request_id":id,"request":request}).to_string()
}

/// Réponse de l'hôte au `delegate` telle que Codex la reçoit pour un outil dynamique.
fn kernel_reply(call: &str, text: &str, success: bool) -> Value {
    json!({"id":call, "result":{"contentItems":[{"type":"inputText","text":text}], "success":success}})
}

fn final_text(frames: &[Value]) -> &str {
    assert_eq!(frames.len(), 2, "{frames:?}");
    assert_eq!(frames[0]["method"], "item/completed");
    assert_eq!(frames[0]["params"]["item"]["type"], "agentMessage");
    assert_eq!(frames[1]["method"], "turn/completed");
    assert_eq!(frames[1]["params"]["turn"]["status"], "completed");
    frames[0]["params"]["item"]["text"].as_str().unwrap()
}

#[test]
fn le_basename_du_pont_est_reserve_au_test() {
    assert_eq!(BRIDGE_NAME, "inser-test-claude-sdk");
}

#[test]
fn mixed_test_lance_un_seul_delegate_sur_deux_moteurs_distincts() {
    let mut parent = Parent::default();
    let call = parent.start("MIXED_TEST", THREAD, "U1").expect("délégation");
    assert_eq!(call["method"], "item/tool/call");
    let params = &call["params"];
    assert_eq!((params["threadId"].as_str(), params["turnId"].as_str()), (Some(THREAD), Some("U1")));
    assert_eq!(params["tool"], "delegate");
    assert_eq!(call["id"], params["callId"]);
    let agents = params["arguments"]["agents"].as_array().unwrap();
    assert_eq!(agents.len(), 2);
    assert_eq!(agents[0], json!({"engine":"codex","title":"Lecture","prompt":"WAIT_TEST A"}));
    assert_eq!(agents[1], json!({"engine":"claude","title":"Synthèse","prompt":"SYNTH_TEST B","model":SYNTH_MODEL}));
    // Forme lue par le Kernel : `engine` ou `agent`, jamais les deux.
    assert!(agents.iter().all(|a| a.get("agent").is_none()));
    let engines: std::collections::BTreeSet<_> = agents.iter().map(|a| a["engine"].as_str().unwrap()).collect();
    assert_eq!(engines.len(), 2, "moteurs distincts");
}

#[test]
fn mixed_three_test_repete_les_titres_et_garde_l_ordre() {
    assert_eq!(Scenario::of("MIXED_THREE_TEST"), Some(Scenario::MixedThree));
    assert_eq!(Scenario::of("Please MIXED_TEST now"), Some(Scenario::Mixed));
    let mut parent = Parent::default();
    let call = parent.start("MIXED_THREE_TEST", THREAD, "U2").unwrap();
    let agents = call["params"]["arguments"]["agents"].as_array().unwrap().clone();
    assert_eq!(agents.len(), 3);
    let titles: Vec<_> = agents.iter().map(|a| a["title"].as_str().unwrap()).collect();
    assert_eq!(titles, ["Lecture", "Synthèse", "Synthèse"]);
    let engines: Vec<_> = agents.iter().map(|a| a["engine"].as_str().unwrap()).collect();
    assert_eq!(engines, ["codex", "claude", "claude"]);
    assert_eq!(agents[1]["model"], SYNTH_MODEL);
    assert!(agents[2].get("model").is_none(), "le troisième garde le modèle par défaut");
    // Deux enfants homonymes : l'issue suit la position, pas le titre.
    let text = "status: ok (12 ms)\n=== codex · Lecture (FAILED) ===\nWaiting for stop.\n\n[Stopped before its report (interrupted by the user): its engine and its cell were stopped; only its last complete message is kept, and any text it had not completed is lost.]\n\n=== claude · Synthèse (report) ===\nSYNTH_TEST B answered by claude-fixture-test\n\n=== claude · Synthèse (FAILED) ===\nThe sub-agent gave no answer";
    let id = call["id"].as_str().unwrap().to_owned();
    let said = final_text(&parent.reply(&kernel_reply(&id, text, true), THREAD, "U2")).to_owned();
    assert!(said.starts_with("MIXED_THREE_TEST complete"), "{said}");
    assert!(said.contains("1. Lecture (codex): stopped"), "{said}");
    assert!(said.contains(&format!("2. Synthèse (claude, model {SYNTH_MODEL}): completed")), "{said}");
    assert!(said.contains("3. Synthèse (claude): failed"), "{said}");
    // Aucune donnée brute des rapports n'est recopiée.
    for raw in ["Waiting for stop", "answered by", "gave no answer", "12 ms"] {
        assert!(!said.contains(raw), "{raw} recopié : {said}");
    }
}

#[test]
fn le_parent_rapporte_chaque_issue_selon_le_retour_recu() {
    let mut parent = Parent::default();
    let call = parent.start("MIXED_TEST", THREAD, "U1").unwrap();
    let id = call["id"].as_str().unwrap().to_owned();
    let text = "status: ok (40 ms)\n=== codex · Lecture (FAILED) ===\n[Stopped before its report (interrupted by the user): lost.]\n\n=== claude · Synthèse (report) ===\nSYNTH_TEST B answered by claude-fixture-test";
    let frames = parent.reply(&kernel_reply(&id, text, true), THREAD, "U1");
    let said = final_text(&frames);
    assert_eq!(frames[0]["params"]["turnId"], "U1");
    assert!(said.starts_with("MIXED_TEST complete: 2 sub-agents on 2 distinct engines"), "{said}");
    assert!(said.contains("1. Lecture (codex): stopped"), "{said}");
    assert!(said.contains("2. Synthèse (claude, model claude-fixture-test): completed"), "{said}");
    assert!(!said.contains("answered by") && !said.contains("40 ms"), "{said}");
}

#[test]
fn un_rapport_inattendu_ou_absent_n_est_pas_declare_reussi() {
    let mut parent = Parent::default();
    let id = parent.start("MIXED_TEST", THREAD, "U1").unwrap()["id"].as_str().unwrap().to_owned();
    // Un rapport sous un autre moteur ne vaut pas celui de Synthèse, et le second manque.
    let text = "status: ok (1 ms)\n=== codex · Synthèse (report) ===\nok";
    let said = final_text(&parent.reply(&kernel_reply(&id, text, true), THREAD, "U1")).to_owned();
    assert!(said.contains("1. Lecture (codex): unverified"), "{said}");
    assert!(said.contains("2. Synthèse (claude, model claude-fixture-test): no report received"), "{said}");
    assert!(!said.contains("completed"), "{said}");
}

#[test]
fn un_refus_du_kernel_est_signale_sans_issue_inventee() {
    // Refus avant tout départ : sortie d'erreur sans section.
    let mut parent = Parent::default();
    let id = parent.start("MIXED_TEST", THREAD, "U3").unwrap()["id"].as_str().unwrap().to_owned();
    let refusal = kernel_reply(&id, "status: error\ndelegate: the engine `claude` acts with its own tools", false);
    let said = final_text(&parent.reply(&refusal, THREAD, "U3")).to_owned();
    assert!(said.starts_with("MIXED_TEST refused: delegate was refused before any sub-agent started"), "{said}");
    assert!(!said.contains("own tools") && !said.contains("completed"), "{said}");
    // Erreur explicite de protocole : seul le code est rapporté.
    let mut parent = Parent::default();
    let id = parent.start("MIXED_THREE_TEST", THREAD, "U4").unwrap()["id"].as_str().unwrap().to_owned();
    let error = json!({"id":id, "error":{"code":-32602,"message":"secret detail /Users/x"}});
    let said = final_text(&parent.reply(&error, THREAD, "U4")).to_owned();
    assert!(said.starts_with("MIXED_THREE_TEST refused: the Kernel answered delegate with protocol error -32602"), "{said}");
    assert!(!said.contains("secret") && !said.contains("/Users"), "{said}");
    // Réponse illisible : ni réussite ni refus inventés.
    let mut parent = Parent::default();
    let id = parent.start("MIXED_TEST", THREAD, "U5").unwrap()["id"].as_str().unwrap().to_owned();
    let said = final_text(&parent.reply(&json!({"id":id, "result":{}}), THREAD, "U5")).to_owned();
    assert!(said.starts_with("MIXED_TEST unverified"), "{said}");
}

#[test]
fn une_reponse_perimee_ou_rejouee_ne_termine_jamais_deux_fois() {
    let mut parent = Parent::default();
    let id = parent.start("MIXED_TEST", THREAD, "U1").unwrap()["id"].as_str().unwrap().to_owned();
    let text = "status: ok (1 ms)\n=== codex · Lecture (report) ===\na\n\n=== claude · Synthèse (report) ===\nb";
    // Mauvais tour : ignorée, l'appel reste en attente.
    assert!(parent.reply(&kernel_reply(&id, text, true), THREAD, "U9").is_empty());
    assert_eq!(parent.reply(&kernel_reply(&id, text, true), THREAD, "U1").len(), 2);
    // Rejouée après la fin : aucune trame.
    assert!(parent.reply(&kernel_reply(&id, text, true), THREAD, "U1").is_empty());
    // Interruption du parent puis réponse tardive : aucune fin supplémentaire.
    let id = parent.start("MIXED_TEST", THREAD, "U2").unwrap()["id"].as_str().unwrap().to_owned();
    parent.cancel();
    assert!(parent.reply(&kernel_reply(&id, text, true), THREAD, "U2").is_empty());
    // Reprise : un nouveau tour relance une délégation neuve et se termine une fois.
    let next = parent.start("MIXED_TEST", THREAD, "U3").unwrap()["id"].as_str().unwrap().to_owned();
    assert_ne!(next, id);
    assert_eq!(parent.reply(&kernel_reply(&next, text, true), THREAD, "U3").len(), 2);
}

#[test]
fn les_autres_scenarios_et_leurs_appels_restent_au_double_codex() {
    let mut parent = Parent::default();
    for prompt in ["CHILD_TEST", "WAIT_TEST A", "PLAIN_TEST", "ADMISSIONS_TEST", "PLAN_TEST", "Edit the example.", "SYNTH_TEST B"] {
        assert!(parent.start(prompt, THREAD, "U1").is_none(), "{prompt}");
    }
    for id in ["c1", "d2", "worker3", "admission-0", "msg-U1"] {
        assert!(!Parent::owns(&json!(id)), "{id}");
    }
    assert!(!Parent::owns(&Value::Null));
    let id = parent.start("MIXED_TEST", THREAD, "U1").unwrap()["id"].clone();
    assert!(Parent::owns(&id));
    // Les réponses des autres scénarios ne sont jamais consommées ici.
    assert!(parent.reply(&json!({"id":"d1","result":{}}), THREAD, "U1").is_empty());
}

#[test]
fn le_pont_n_accepte_que_les_arguments_de_l_adaptateur() {
    let args = parse_args(&bridge_args(&["--model", SYNTH_MODEL, "--orcharness-sdk-session", "S-1"])).unwrap();
    assert_eq!(args.model.as_deref(), Some(SYNTH_MODEL));
    assert_eq!(args.session, "S-1");
    let refused = |args: Vec<String>| parse_args(&args).unwrap_err();
    assert!(refused(bridge_args(&["--unknown"])).contains("Unsupported SDK bridge argument: --unknown"));
    assert!(refused(bridge_args(&["--model"])).contains("Unsupported SDK bridge argument: --model"));
    let mut relative = bridge_args(&[]);
    relative[1] = "claude".into();
    assert!(refused(relative).contains("absolute Claude Code executable"));
    let mut tools = bridge_args(&[]);
    tools[9] = "Bash".into();
    assert!(refused(tools).contains("Built-in tools must be disabled"));
    let without_cli: Vec<String> = bridge_args(&[]).into_iter().skip(2).collect();
    assert!(refused(without_cli).contains("absolute Claude Code executable"));
}

#[test]
fn le_pont_repond_a_l_initialisation_sans_compte() {
    let mut bridge = bridge(&[]);
    let frames = bridge.handle(&control("init-1", json!({"subtype":"initialize","sdkMcpServers":["kernel"]}))).unwrap();
    assert_eq!(frames.len(), 1);
    let response = &frames[0]["response"];
    assert_eq!(frames[0]["type"], "control_response");
    assert_eq!((response["subtype"].as_str(), response["request_id"].as_str()), (Some("success"), Some("init-1")));
    assert_eq!(response["response"]["bridgeVersion"], BRIDGE_PROTOCOL);
    assert_eq!(response["response"]["sdkVersion"], SDK_VERSION);
    assert_eq!(response["response"]["account"], json!({"tokenSource":"none"}));
    for (enabled, window) in [(json!(false), Value::Null), (Value::Null, json!(500000)), (Value::Null, Value::Null)] {
        let settings = json!({"autoCompactEnabled":enabled,"autoCompactWindow":window});
        let frames = bridge.handle(&control("flags", json!({"subtype":"apply_flag_settings","settings":settings}))).unwrap();
        assert_eq!(frames[0]["response"]["subtype"], "success");
    }
}

#[test]
fn le_pont_repond_a_synth_test_et_plain_test_sans_prix() {
    let mut bridge = bridge(&["--model", SYNTH_MODEL, "--orcharness-sdk-session", "S-1"]);
    let frames = bridge.handle(&user("SYNTH_TEST B")).unwrap();
    let kinds: Vec<_> = frames.iter().map(|f| f["type"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["system", "assistant", "result"]);
    assert_eq!(frames[0]["subtype"], "init");
    assert_eq!(frames[0]["tools"], json!(["mcp__kernel__run_code"]));
    assert_eq!(frames[0]["mcp_servers"][0]["name"], "kernel");
    assert_eq!(frames[0]["session_id"], "S-1");
    assert_eq!(frames[0]["model"], SYNTH_MODEL);
    let said = frames[1]["message"]["content"][0]["text"].as_str().unwrap();
    assert!(said.starts_with("SYNTH_TEST B") && said.contains(SYNTH_MODEL), "{said}");
    assert_eq!(frames[1]["message"]["model"], SYNTH_MODEL);
    assert_eq!(frames[2]["subtype"], "success");
    assert_eq!(frames[2]["is_error"], false);
    assert_eq!(frames[2]["result"], said);
    assert!(frames[2].get("total_cost_usd").is_none(), "prix volontairement absent");
    // Tour suivant : même session, pas de nouvelle initialisation.
    let frames = bridge.handle(&user("PLAIN_TEST")).unwrap();
    let kinds: Vec<_> = frames.iter().map(|f| f["type"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["assistant", "result"]);
    assert_eq!(frames[1]["result"], format!("PLAIN_TEST answered by {SYNTH_MODEL}."));
    assert_eq!(frames[1]["session_id"], "S-1");
}

#[test]
fn deux_modeles_se_distinguent_sur_plain_test() {
    let answer = |model: Option<&str>, change: Option<&str>| {
        let extra: Vec<&str> = model.map(|m| vec!["--model", m]).unwrap_or_default();
        let mut bridge = bridge(&extra);
        if let Some(model) = change {
            let frames = bridge.handle(&control("m", json!({"subtype":"set_model","model":model}))).unwrap();
            assert_eq!(frames[0]["response"]["response"]["model"], model);
        }
        let frames = bridge.handle(&user("PLAIN_TEST")).unwrap();
        frames.last().unwrap()["result"].as_str().unwrap().to_owned()
    };
    let a = answer(Some(SYNTH_MODEL), None);
    let b = answer(None, None);
    let c = answer(None, Some("claude-fixture-other"));
    assert_ne!(a, b);
    assert_eq!(c, "PLAIN_TEST answered by claude-fixture-other.");
}

#[test]
fn le_pont_accepte_le_texte_en_blocs_et_reprend_une_session() {
    let mut bridge = bridge(&["--orcharness-sdk-resume", "S-9"]);
    let blocks = json!({"type":"user","message":{"role":"user","content":[
        {"type":"image","source":{"type":"base64","media_type":"image/png","data":"AA=="}},
        {"type":"text","text":"Context.\nSYNTH_TEST C"}
    ]}});
    let frames = bridge.handle(&blocks.to_string()).unwrap();
    assert_eq!(frames[0]["session_id"], "S-9");
    assert!(frames.last().unwrap()["result"].as_str().unwrap().starts_with("SYNTH_TEST C"));
}

#[test]
fn le_pont_refuse_explicitement_ce_qu_il_ne_connait_pas() {
    let mut bridge = bridge(&[]);
    // Consigne inconnue : tour en erreur, aucun message de modèle.
    let frames = bridge.handle(&user("Edit the example.")).unwrap();
    let last = frames.last().unwrap();
    assert!(frames.iter().all(|f| f["type"] != "assistant"));
    assert_eq!((last["type"].as_str(), last["subtype"].as_str()), (Some("result"), Some("error_during_execution")));
    assert_eq!(last["is_error"], true);
    // Contrôle inconnu : réponse d'erreur, le pont continue.
    let frames = bridge.handle(&control("x-1", json!({"subtype":"mcp_status"}))).unwrap();
    assert_eq!(frames[0]["response"]["subtype"], "error");
    assert_eq!(frames[0]["response"]["request_id"], "x-1");
    assert!(frames[0]["response"]["error"].as_str().unwrap().contains("Unsupported"));
    // Paramètres invalides d'un contrôle connu : erreur explicite.
    let frames = bridge.handle(&control("f", json!({"subtype":"apply_flag_settings","settings":3}))).unwrap();
    assert_eq!(frames[0]["response"]["subtype"], "error");
    // Interruption hors tour : succès, rien en file.
    let frames = bridge.handle(&control("int-1", json!({"subtype":"interrupt"}))).unwrap();
    assert_eq!(frames[0]["response"]["response"], json!({"still_queued":[]}));
    // Trames ignorées sans effet.
    assert!(bridge.handle("").unwrap().is_empty());
    assert!(bridge.handle(r#"{"type":"keep_alive"}"#).unwrap().is_empty());
    // Erreurs fatales de protocole.
    for bad in [
        "not json".to_owned(),
        r#"{"type":"mystery"}"#.to_owned(),
        json!({"type":"control_request","request":{"subtype":"initialize"}}).to_string(),
        json!({"type":"user","message":{"role":"assistant","content":"PLAIN_TEST"}}).to_string(),
        json!({"type":"user","message":{"role":"user","content":[]}}).to_string(),
        json!({"type":"user","message":{"role":"user","content":[{"type":"image","source":{"type":"base64","media_type":"image/bmp","data":""}}]}}).to_string(),
        json!({"type":"user","message":{"role":"user","content":[{"type":"tool_result","content":"x"}]}}).to_string(),
        "x".repeat(super::claude::FRAME_LIMIT + 1),
    ] {
        assert!(bridge.handle(&bad).is_err(), "{}", &bad[..bad.len().min(80)]);
    }
}
