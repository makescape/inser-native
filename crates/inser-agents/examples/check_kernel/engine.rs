//! Double du programme Codex. L'entrée/sortie standard ne parle qu'au Kernel lancé pour le test.

use serde_json::{Value, json};
use std::io::{BufRead, Write};

pub fn run() -> anyhow::Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("codex-cli 0.164.0");
        return Ok(());
    }
    if args.first().is_some_and(|s| s == "debug") {
        let model = json!({"slug": "gpt-test", "display_name": "Fixture", "visibility": "list", "context_window": 32768});
        println!("{}", json!({"models": [model]}));
        return Ok(());
    }
    if args.first().is_some_and(|s| s == "login") {
        println!("Logged in with ChatGPT");
        return Ok(());
    }
    let thread = "T1";
    let mut turn = String::new();
    let mut n = 0;
    let mut mixed = crate::second_fixture::Parent::default();
    for line in std::io::stdin().lock().lines() {
        let request: Value = serde_json::from_str(&line?)?;
        let id = &request["id"];
        let reply = |result: Value| println!("{}", json!({"id": id, "result": result}));
        let message = |turn: &str, text: &str| {
            let item = json!({"type": "agentMessage", "id": format!("msg-{turn}"), "text": text});
            let params = json!({"threadId": thread, "turnId": turn, "item": item});
            println!("{}", json!({"method": "item/completed", "params": params}));
        };
        let finish = |turn: &str, status: &str| {
            let params = json!({"threadId": thread, "turn": {"id": turn, "status": status, "items": []}});
            println!("{}", json!({"method": "turn/completed", "params": params}));
        };
        match request["method"].as_str() {
            Some("initialize") => {
                reply(json!({"userAgent": "offline/0.164.0 (inser)", "codexHome": std::env::var("CODEX_HOME").ok()}))
            }
            Some("initialized") => {}
            Some("account/read") => {
                let account = json!({"type": "chatgpt", "email": "demo@example.invalid", "planType": "pro"});
                reply(json!({"account": account, "requiresOpenaiAuth": true}));
            }
            Some("account/rateLimits/read") => {
                let exhausted = std::env::current_exe()?.with_file_name("quota-exhausted").try_exists()?;
                let used = if exhausted { 100 } else { 12 };
                let reset = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_secs() + 300;
                let limits = json!({
                    "limitId": "codex", "planType": "pro",
                    "primary": { "usedPercent": used, "windowDurationMins": 300, "resetsAt": reset },
                    "secondary": null, "credits": null
                });
                reply(json!({"rateLimits": limits, "rateLimitsByLimitId": {"codex": limits}}));
            }
            Some("thread/start" | "thread/resume") => reply(json!({"thread": {"id": thread}, "model": "gpt-test"})),
            Some("turn/start") => {
                n += 1;
                turn = format!("U{n}");
                reply(json!({"turn": {"id": turn, "status": "inProgress", "items": []}}));
                let description = "Test.\n### `apply_patch`\nA tool.\n### `run_code`\nA tool.";
                let tools =
                    json!([{"type": "custom", "name": "exec", "description": description}, {"type": "function", "name": "wait"}]);
                let item = json!({
                    "id": "tools", "type": "additional_tools", "role": "developer",
                    "tools": [{"type": "namespace", "name": "functions", "description": "", "tools": tools}]
                });
                let params = json!({"threadId": thread, "turnId": turn, "item": item});
                println!("{}", json!({"method": "rawResponseItem/completed", "params": params}));
                let prompt = request["params"]["input"][0]["text"].as_str().unwrap_or_default();
                if prompt.contains("Summarize this historical conversation") {
                    message(&turn, "COMPACT_TEST: kept the original task and example.txt.");
                    finish(&turn, "completed");
                    continue;
                }
                if prompt.contains("COMPACT_TEST") {
                    let usage = json!({
                        "inputTokens":890, "cachedInputTokens":0, "outputTokens":10,
                        "reasoningOutputTokens":0, "totalTokens":900
                    });
                    let params = json!({
                        "threadId":thread, "turnId":turn,
                        "tokenUsage":{"last":usage, "total":usage, "modelContextWindow":1000}
                    });
                    println!("{}", json!({"method":"thread/tokenUsage/updated", "params":params}));
                }
                if prompt.contains("PLAN_TEST") {
                    // Comme Codex, seule une proposition structurée termine un tour de plan.
                    if prompt.contains("The operator approved the following plan.") {
                        message(&turn, "PLAN_TEST executed once.");
                    } else {
                        let text = if prompt.contains("préserve la migration") {
                            "PLAN_TEST B — préserve la migration"
                        } else {
                            "PLAN_TEST A — examiner la migration"
                        };
                        let item = json!({"type":"plan", "id":format!("plan-{turn}"), "text":text});
                        let params = json!({"threadId":thread, "turnId":turn, "item":item});
                        println!("{}", json!({"method":"item/completed", "params":params}));
                    }
                    finish(&turn, "completed");
                } else if prompt.contains("STEP_FAILURE_TEST") {
                    message(&turn, "Step A in progress.");
                    // Laisser le temps de suspendre les départs depuis l'onglet Mission.
                    let current_turn = turn.clone();
                    std::thread::spawn(move || {
                        std::thread::sleep(std::time::Duration::from_secs(8));
                        let params = json!({"threadId":"T1", "turn": {"id":current_turn, "status":"failed",
                            "error":{"message":"STEP_FAILURE_TEST"}, "items":[]}});
                        println!("{}", json!({"method":"turn/completed","params":params}));
                    });
                } else if prompt.contains("ADMISSIONS_TEST") {
                    // Trois travailleurs hors plan occupent trois des quatre places du Kernel.
                    admission_tool(thread, &turn, 0);
                } else if prompt.contains("WAIT_TEST") {
                    message(&turn, "Waiting for stop.");
                } else if prompt.contains("CHILD_TEST") {
                    // En recette locale, les trois moteurs restent actifs jusqu'à une interruption.
                    // Le Kernel connaît ici les deux enfants du tour et le travailleur autonome.
                    let call = format!("worker{n}");
                    let params = json!({
                        "threadId":thread, "turnId":turn, "callId":call, "tool":"spawn_task",
                        "arguments":{"engine":"codex","title":"Worker C","prompt":"WAIT_TEST C"}
                    });
                    println!("{}", json!({"id":call, "method":"item/tool/call", "params":params}));
                } else if let Some(call) = mixed.start(prompt, thread, &turn) {
                    // MIXED_TEST et MIXED_THREE_TEST : un seul delegate sur Codex et Claude.
                    println!("{call}");
                } else {
                    let call = format!("c{n}");
                    let path = if prompt.contains("PLAIN_TEST") { "example.txt" } else { ".env" };
                    let code = format!("orcharness.write_file('{path}', 'MODE_TEST=1\\n')\nprint('done')");
                    let params = json!({"threadId": thread, "turnId": turn, "callId": call, "tool": "run_code", "arguments": {"code": code}});
                    println!("{}", json!({"id": call, "method": "item/tool/call", "params": params}));
                }
            }
            None if let Some(step) = id.as_str().and_then(|s| s.strip_prefix("admission-"))
                .and_then(|n| n.parse::<u32>().ok()) => {
                if step <= 3 {
                    admission_tool(thread, &turn, step + 1);
                } else {
                    message(&turn, "ADMISSIONS_TEST waiting.");
                }
            }
            None if crate::second_fixture::Parent::owns(id) => {
                for frame in mixed.reply(&request, thread, &turn) {
                    println!("{frame}");
                }
            }
            None if id.as_str().is_some_and(|s| s.starts_with("worker")) => {
                let call = format!("d{n}");
                let params = json!({
                    "threadId":thread, "turnId":turn, "callId":call, "tool":"delegate",
                    "arguments":{"agents":[
                        {"engine":"codex","title":"Recherche","prompt":"WAIT_TEST A"},
                        {"engine":"codex","title":"Recherche","prompt":"WAIT_TEST B"}
                    ]}
                });
                println!("{}", json!({"id":call, "method":"item/tool/call", "params":params}));
            }
            None if id.as_str().is_some_and(|s| s.starts_with('d')) => {
                message(&turn, "CHILD_TEST complete.");
                finish(&turn, "completed");
            }
            None if id.as_str().is_some_and(|s| s.starts_with('c')) => {
                message(&turn, "Received the Kernel response.");
                finish(&turn, "completed");
            }
            Some("turn/steer") => {
                let p = &request["params"];
                anyhow::ensure!(!turn.is_empty() && p["threadId"] == thread && p["expectedTurnId"] == turn);
                anyhow::ensure!(p["input"][0]["text"].as_str().is_some_and(|s| !s.trim().is_empty()));
                reply(json!({"turnId": turn}));
            }
            Some("turn/interrupt") => {
                mixed.cancel();
                reply(json!({}));
                finish(&turn, "interrupted");
            }
            _ if !id.is_null() => {
                println!("{}", json!({"id": id, "error": {"code": -32601, "message": "Unsupported fixture method"}}))
            }
            _ => {}
        }
        std::io::stdout().flush()?;
    }
    Ok(())
}

/// Le plan réel ne peut lancer que A. B en dépend et C attend une place.
fn admission_tool(thread: &str, turn: &str, step: u32) {
    let (tool, arguments) = match step {
        0..=2 => ("spawn_task", json!({
            "engine":"codex","title":format!("Slot {step}"),"prompt":format!("WAIT_TEST SLOT {step}")
        })),
        3 => ("plan_tasks", json!({"tasks":[
            {"id":"a","engine":"codex","title":"Data schema","prompt":"STEP_FAILURE_TEST"},
            {"id":"b","engine":"codex","title":"Export route","prompt":"WAIT_TEST B","after":["a"]},
            {"id":"c","engine":"codex","title":"Export tests","prompt":"WAIT_TEST C"}
        ]})),
        _ => ("wait", json!({"timeout":60})),
    };
    let call = format!("admission-{step}");
    let params = json!({"threadId":thread, "turnId":turn, "callId":call, "tool":tool, "arguments":arguments});
    println!("{}", json!({"id":call, "method":"item/tool/call", "params":params}));
}
