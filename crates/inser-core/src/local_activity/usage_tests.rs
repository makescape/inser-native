//! Relevés synthétiques uniquement, sans requêtes ni accès aux profils de la machine.
use super::*;
use serde_json::{json, Value};

const DATE: &str = "2026-12-01T10:00:00Z";
const MODEL: &str = "gpt-6.3-astra";

fn cli(path: &Path, session: &str, events: &[Value]) {
    let mut lines = vec![json!({"type":"session_meta","payload":{"id":session}}).to_string()];
    lines.extend(events.iter().map(Value::to_string));
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, lines.join("\n")).unwrap();
}

fn start(turn: &str) -> Value {
    json!({"timestamp":DATE, "type":"event_msg", "payload":{"type":"task_started","turn_id":turn}})
}

fn context(turn: &str, model: &str) -> Value {
    json!({"timestamp":DATE, "type":"turn_context", "payload":{"turn_id":turn, "model":model}})
}

fn count(total: u64, input: u64, read: u64, output: u64) -> Value {
    json!({
        "timestamp":DATE,"type":"event_msg",
        "payload":{"type":"token_count","info":{
            "total_token_usage":{"total_tokens":total},
            "last_token_usage":{"input_tokens":input,"cached_input_tokens":read,
                "cache_write_input_tokens":0,"output_tokens":output,"reasoning_output_tokens":output/2,"total_tokens":input+output}
        }}
    })
}

fn read(home: &Path) -> Report {
    LocalHistory::default().read_filtered(Some(home), None, 0, i64::MAX, Some(ManagedSessions::default()), None)
}

#[test]
fn codex_prices_disjoint_tokens_per_request_including_equal_timestamp_deltas() {
    let temp = tempfile::tempdir().unwrap();
    let input = [
        start("turn-a"),
        context("turn-a", MODEL),
        count(200_100, 200_000, 150_000, 100),
        count(200_100, 200_000, 150_000, 100),
        count(400_200, 200_000, 150_000, 100),
        count(700_300, 300_000, 250_000, 100),
    ];
    for (i, id) in ["one", "copy"].into_iter().enumerate() {
        cli(&temp.path().join(format!("sessions/{i}.jsonl")), id, &input);
    }
    let report = read(temp.path());
    assert!(report.warnings.is_empty());
    let p = &report.providers[0];
    assert_eq!((p.tasks, p.slots[0].turns, p.slots[0].tokens), (1, 1, 700_300));
    assert_eq!(p.buckets.len(), 1);
    let b = &p.buckets[0];
    assert_eq!((b.reports, b.counts.input, b.counts.cache_read, b.counts.output), (3, 150_000, 550_000, 300));
    assert!(b.reference && b.long);
    assert!((b.cost_usd.unwrap() - (2.0 * 464_000.0 + 1_006_000.0) / 1e6).abs() < 1e-12);
}

#[test]
fn cli_partial_copies_share_their_cumulative_intervals_and_preserve_known_requests() {
    let temp = tempfile::tempdir().unwrap();
    let session = temp.path().join("sessions");
    for (name, end) in [("a", 200), ("b", 300)] {
        cli(
            &session.join(format!("{name}.jsonl")),
            name,
            &[start("same"), context("same", MODEL), count(100, 90, 40, 10), count(end, 90, 40, 10)],
        );
    }
    let p = &read(temp.path()).providers[0];
    assert_eq!((p.slots[0].turns, p.slots[0].tokens), (1, 300));
    assert_eq!(p.buckets.len(), 1);
    assert_eq!(p.buckets[0].reports, 3);
    assert!((p.buckets[0].cost_usd.unwrap() - 3.0 * 816.0 / 1e6).abs() < 1e-12);
}

#[test]
fn cli_partial_copy_of_the_last_request_does_not_hide_an_earlier_gap() {
    let temp = tempfile::tempdir().unwrap();
    for (full, detailed) in [("a", true), ("b", true), ("a", false), ("b", false)] {
        for id in ["a", "b"] {
            let mut rows = vec![start("same"), context("same", MODEL)];
            let mut last = count(300, 90, 40, 10);
            if id == full {
                rows.push(count(100, 90, 40, 10));
                if !detailed {
                    last["payload"]["info"]["last_token_usage"] = Value::Null;
                }
            }
            rows.push(last);
            cli(&temp.path().join(format!("sessions/{id}.jsonl")), id, &rows);
        }
        let p = &read(temp.path()).providers[0];
        assert_eq!(p.slots[0].tokens, 300);
        assert_eq!(p.buckets.iter().map(|b| b.unclassified).sum::<u64>(), 200);
    }
}

#[test]
fn cli_clock_rollback_keeps_both_deltas_in_their_own_slots() {
    let temp = tempfile::tempdir().unwrap();
    let mut first = count(100, 90, 40, 10);
    first["timestamp"] = json!("2026-12-01T10:15:00Z");
    let events = [start("a"), context("a", MODEL), first, count(200, 90, 40, 10)];
    cli(&temp.path().join("sessions/one.jsonl"), "one", &events);
    let begin = time(DATE).unwrap();
    let get =
        |since, until| LocalHistory::default().read_filtered(Some(temp.path()), None, since, until, Some(ManagedSessions::default()), None);
    let full = get(0, i64::MAX);
    let slots = &full.providers[0].slots;
    assert_eq!(slots.len(), 2);
    for (index, instant) in [begin, begin + SLOT_MS].into_iter().enumerate() {
        assert_eq!(slots[index].tokens, 100);
        assert_eq!(get(instant, instant).providers[0].slots, &slots[index..=index]);
    }
}

#[test]
fn cli_an_explicit_priority_tier_on_a_copy_prevents_reference_pricing_in_either_order() {
    let temp = tempfile::tempdir().unwrap();
    for priority in ["a", "b"] {
        for id in ["a", "b"] {
            let mut ctx = context("same", MODEL);
            if id == priority {
                ctx["payload"]["service_tier"] = json!("priority");
            }
            cli(&temp.path().join(format!("sessions/{id}.jsonl")), id, &[start("same"), ctx, count(100, 90, 40, 10)]);
        }
        let p = &read(temp.path()).providers[0];
        assert_eq!(p.slots[0].tokens, 100);
        assert_eq!(p.buckets[0].cost_usd, None);
    }
}

#[test]
fn cli_resumed_fragment_without_last_uses_the_previous_files_counter_before_the_period() {
    let temp = tempfile::tempdir().unwrap();
    let session = temp.path().join("sessions");
    cli(&session.join("one.jsonl"), "one", &[start("first"), context("first", MODEL), count(100, 90, 40, 10)]);
    let mut resumed = count(120, 10, 5, 10);
    resumed["timestamp"] = json!("2026-12-01T10:15:00Z");
    resumed["payload"]["info"]["last_token_usage"] = Value::Null;
    cli(&session.join("two.jsonl"), "one", &[context("second", MODEL), resumed]);
    let begin = time(DATE).unwrap();
    let report =
        LocalHistory::default().read_filtered(Some(temp.path()), None, begin + 1, begin + SLOT_MS, Some(ManagedSessions::default()), None);
    let p = &report.providers[0];
    assert_eq!(p.slots[0].tokens, 20);
    assert_eq!(p.buckets[0].unclassified, 20);
    assert_eq!(p.buckets[0].cost_usd, None);
}

#[test]
fn cli_rejects_an_unsupported_tier_at_any_depth_even_with_an_explicit_default() {
    let temp = tempfile::tempdir().unwrap();
    let mut nested = count(100, 90, 40, 10);
    nested["payload"]["info"]["last_token_usage"]["serviceTier"] = json!("priority");
    let mut malformed = count(200, 90, 40, 10);
    malformed["payload"]["info"]["total_token_usage"]["service_tier"] = json!(42);
    let mut conflict = count(300, 90, 40, 10);
    conflict["payload"]["service_tier"] = json!("default");
    conflict["payload"]["info"]["service_tier"] = json!("fast");
    let mut priority = context("b", MODEL);
    priority["payload"]["service_tier"] = json!("priority");
    let events =
        [start("a"), context("a", MODEL), nested, malformed, conflict, start("b"), priority, context("b", MODEL), count(400, 90, 40, 10)];
    cli(&temp.path().join("sessions/one.jsonl"), "one", &events);
    let p = &read(temp.path()).providers[0];
    assert_eq!(p.slots[0].tokens, 400);
    assert_eq!(p.buckets.len(), 1);
    assert_eq!((p.buckets[0].cost_usd, p.buckets[0].reports), (None, 4));
}

#[test]
fn unknown_model_tier_or_counter_never_borrows_a_previous_price() {
    let temp = tempfile::tempdir().unwrap();
    let mut priority = context("b", MODEL);
    priority["payload"]["service_tier"] = json!("priority");
    let mut missing = count(500, 90, 40, 10);
    missing["payload"]["info"]["last_token_usage"]["cache_write_input_tokens"] = Value::Null;
    let input = [
        start("a"),
        context("a", MODEL),
        count(100, 90, 40, 10),
        start("b"),
        priority,
        count(200, 90, 40, 10),
        start("c"),
        count(300, 90, 40, 10),
        start("d"),
        context("d", "unsupported"),
        count(400, 90, 40, 10),
        start("e"),
        context("e", MODEL),
        missing,
        count(600, 90, 95, 10),
        count(700, 45, 5, 5),
    ];
    cli(&temp.path().join("sessions/history.jsonl"), "one", &input);
    let report = read(temp.path());
    let p = &report.providers[0];
    assert_eq!(p.slots[0].tokens, 700);
    assert_eq!(p.buckets.iter().filter(|b| b.cost_usd.is_none()).map(Bucket::tokens).sum::<u64>(), 600);
    assert_eq!(p.buckets.iter().map(|b| b.unclassified).sum::<u64>(), 300);
    assert_eq!(p.buckets.iter().filter_map(|b| b.cost_usd).sum::<f64>(), 816.0 / 1e6);
}

#[test]
fn a_resumed_first_request_and_undated_rows_never_move_old_tokens_to_a_new_date() {
    let temp = tempfile::tempdir().unwrap();
    let mut invalid = count(900, 90, 40, 10);
    invalid["timestamp"] = json!("2026-02-31T12:00:00Z");
    let prior = count(800, 90, 40, 10);
    let mut last = count(1_000, 90, 40, 10);
    last["timestamp"] = json!("2026-12-01T10:15:00Z");
    let input = [start("a"), context("a", MODEL), prior, invalid, last];
    cli(&temp.path().join("archived_sessions/a.jsonl"), "one", &input);
    let history = LocalHistory::default();
    let begin = time(DATE).unwrap();
    let get = |since, until| history.read_filtered(Some(temp.path()), None, since, until, Some(ManagedSessions::default()), None);
    assert_eq!(get(begin, begin).providers[0].slots[0].tokens, 100);
    let after = get(begin + 1, begin + SLOT_MS);
    assert_eq!(after.warnings.len(), 1);
    assert_eq!(after.providers[0].slots, [Slot { start_ms: begin + SLOT_MS, tokens: 100, turns: 0 }]);
    assert!(get(begin + 1, begin + SLOT_MS - 1).providers.is_empty());
}

#[test]
fn managed_codex_forks_do_not_reintroduce_the_original_requests() {
    let temp = tempfile::tempdir().unwrap();
    let mut events = vec![start("same"), context("same", MODEL), count(100, 90, 40, 10)];
    cli(&temp.path().join("sessions/a.jsonl"), "managed", &events);
    events.extend([start("new"), context("new", MODEL), count(200, 90, 40, 10)]);
    cli(&temp.path().join("sessions/b.jsonl"), "copy", &events);
    let mut managed = ManagedSessions::default();
    managed.codex.insert(key(b"managed"));
    let report = LocalHistory::default().read_filtered(Some(temp.path()), None, 0, i64::MAX, Some(managed), None);
    let p = &report.providers[0];
    assert_eq!((p.tasks, p.slots[0].turns, p.slots[0].tokens), (1, 1, 100));
}

#[test]
fn disk_cache_v3_rebuilds_v1_and_v2_and_never_contains_raw_identifiers_paths_or_prices() {
    let temp = tempfile::tempdir().unwrap();
    let store = temp.path().join("cache.json");
    fs::write(&store, br#"{"version":1,"files":[]}"#).unwrap();
    let events = [
        start("private-turn"),
        context("private-turn", "private-model"),
        count(100, 90, 40, 10),
        start("second"),
        context("second", &format!("openai/{MODEL}")),
        count(200, 90, 40, 10),
    ];
    cli(&temp.path().join("sessions/private-path.jsonl"), "private-session", &events);
    let load =
        || LocalHistory::with_cache(store.clone()).read_filtered(Some(temp.path()), None, 0, i64::MAX, Some(ManagedSessions::default()), None);
    let report = load();
    assert_eq!(load(), report);
    let cache = fs::read_to_string(&store).unwrap();
    assert!(cache.starts_with(r#"{"version":3,"#));
    let v2 = cache.replacen(r#""version":3"#, r#""version":2"#, 1).replace(MODEL, "gpt-6.2-sol");
    fs::write(&store, v2).unwrap();
    assert_eq!(load(), report);
    assert!(fs::read_to_string(&store).unwrap().starts_with(r#"{"version":3,"#));
    assert!(!cache.contains("openai/"));
    let old = cache.replace(&pricing::table_key(), "old-pricing-table");
    assert_ne!(old, cache);
    fs::write(&store, old).unwrap();
    assert_eq!(load(), report);
    assert!(fs::read_to_string(&store).unwrap().contains(&pricing::table_key()));
    assert!(cache.contains("cacheRead") && cache.contains(MODEL));
    assert!(!cache.contains("private-") && !cache.contains("costUsd"));
    assert!(!serde_json::to_string(&report).unwrap().contains("private-"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(fs::metadata(store).unwrap().permissions().mode() & 0o077, 0);
    }
}

fn bash_session(dir: &Path, fast: Option<&str>) -> PathBuf {
    let session = dir.join("session");
    fs::create_dir_all(&session).unwrap();
    fs::write(dir.join("orcharness-bash.data"), []).unwrap();
    fs::write(session.join("codex-fake.thread"), "managed").unwrap();
    fs::write(session.join("session.json"), json!({
        "taskId":"task", "engine":"codex","nativeId":"id","turns":2, "fast":fast,
        "turnEvents":[{"kind":"turn.started","turn":1,"tsMs":100},{"kind":"turn.started","turn":2,"tsMs":200}],
        "usage":[
            {"kind":"budget.usage","turn":1,"tsMs":120,"payload":{"models":[{"model":MODEL,"input":40,"output":10,"cacheRead":50,"cacheWrite":0}]}},
            {"kind":"engine.codex.usage","turn":1,"tsMs":120,"payload":{"tokenUsage":{"last":{"totalTokens":100}}}}
        ]
    }).to_string()).unwrap();
    session
}

fn bash_log(request: &str, ts: i64) -> String {
    [
        json!({"role":"start","ts_ms":ts-2,"backend":"codex","model":MODEL}),
        json!({"role":"assistant","ts_ms":ts-1,"turn":1,"model":MODEL,"message_id":request,
            "input_tokens":40,"cache_read_tokens":50,"cache_write_tokens":0,"output_tokens":1}),
        json!({"role":"assistant","ts_ms":ts,"turn":1,"model":MODEL,"message_id":request,
            "input_tokens":40,"cache_read_tokens":50,"cache_write_tokens":0,"output_tokens":10,"request_tokens":100}),
        json!({"role":"summary","ts_ms":ts+1,"input_tokens":40,"cache_read_tokens":50,"cache_write_tokens":0,"output_tokens":10}),
    ]
    .iter()
    .map(Value::to_string)
    .collect::<Vec<_>>()
    .join("\n")
}

#[test]
fn bash_keeps_each_turn_tier_and_nonoverlapping_cache_categories() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let session = bash_session(dir, None);
    let write = |n: u64, tier: Value, model: &str| {
        let rows = [
            json!({"role":"start", "backend":"codex", "model":model, "ts_ms":n*100, "service_tier":tier}),
            json!({"role":"assistant", "ts_ms":n*100+10, "turn":1, "message_id":"one", "service_tier":"default",
                "input_tokens":70, "cache_read_tokens":20, "cache_write_tokens":10, "output_tokens":5, "request_tokens":105}),
        ];
        fs::write(session.join(format!("{n}.jsonl")), rows.map(|row| row.to_string()).join("\n")).unwrap();
    };
    write(1, json!("priority"), MODEL);
    write(2, json!("standard"), MODEL);
    let read = || bash::read(dir, 0, 999, &ManagedSessions::default()).unwrap();
    let p = &read().providers[0];
    assert_eq!(p.slots[0].tokens, 210);
    assert_eq!(p.buckets.len(), 2);
    let priced = p.buckets.iter().find(|b| b.cost_usd.is_some()).unwrap();
    assert_eq!(priced.counts, Counts { input: 70, cache_read: 20, cache_write_long: 10, output: 5, ..Counts::default() });
    assert_eq!(priced.cost_usd, Some(968.0 / 1e6));
    assert!(!priced.reference);
    write(2, json!("standard"), "gpt-6.1-sol");
    assert!(read().providers[0].buckets.iter().all(|b| b.cost_usd.is_none()));
}

#[test]
fn bash_profile_counts_only_final_requests_and_filters_ranges_tiers_and_managed_sessions() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("bash");
    let session = bash_session(&dir, Some("priority"));
    fs::write(session.join("1.jsonl"), bash_log("req1", 110)).unwrap();
    fs::write(session.join("2.jsonl"), bash_log("req2", 210)).unwrap();
    fs::write(session.join("other.jsonl"), bash_log("ignored", 110)).unwrap();
    let read = |since, until| bash::read(&dir, since, until, &ManagedSessions::default()).unwrap();
    let report = read(100, 210);
    assert!(report.warnings.is_empty());
    let p = &report.providers[0];
    assert_eq!((p.tasks, p.slots[0].turns, p.slots[0].tokens), (1, 2, 200));
    assert_eq!(p.buckets.iter().filter_map(|b| b.cost_usd).sum::<f64>(), 740.0 / 1e6);
    assert_eq!(p.buckets.iter().filter(|b| b.cost_usd.is_none()).map(Bucket::tokens).sum::<u64>(), 100);
    assert_eq!(read(110, 110).providers[0].slots[0].tokens, 100);
    assert!(read(111, 199).providers.is_empty());
    let mut kernel = ManagedSessions::default();
    kernel.codex.insert(key(b"managed"));
    assert!(bash::read(&dir, 0, 999, &kernel).unwrap().providers.is_empty());
    cli(&temp.path().join("cli/sessions/one.jsonl"), "managed", &[start("x"), count(100, 90, 40, 10)]);
    let local = LocalHistory::default().read_filtered(
        Some(&temp.path().join("cli")),
        None,
        0,
        i64::MAX,
        Some(ManagedSessions::default()),
        Some(Ok(dir)),
    );
    assert!(local.providers.is_empty() && local.warnings.is_empty());
}

#[test]
fn bash_opencode_keeps_only_the_last_request_amount_including_zero() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let session = bash_session(dir, None);
    fs::write(session.join("session.json"), json!({
        "taskId":"sample", "engine":"opencode", "turns":2,
        "turnEvents":[{"kind":"turn.started","turn":1,"tsMs":100},{"kind":"turn.started","turn":2,"tsMs":200}],
        "usage":[
            {"kind":"budget.usage","turn":1,"tsMs":120,"payload":{"added":{"usd":0},"usd":0,
                "models":[{"input":40,"output":10,"cacheRead":50,"cacheWrite":0}]}},
            {"kind":"budget.usage","turn":2,"tsMs":220,"payload":{"added":{"usd":0},"usd":0,
                "models":[{"input":9,"output":0,"cacheRead":0,"cacheWrite":0}]}}
        ]
    }).to_string()).unwrap();
    let header = json!({"role":"start","backend":"opencode","ts_ms":100});
    let request = |id: &str, price: Value| json!({
        "role":"assistant","ts_ms":110,"turn":1,"model":"private-local/qwen","message_id":id,
        "input_tokens":40,"cache_read_tokens":50,"cache_write_tokens":0,"output_tokens":10,"request_tokens":100,
        "cost_usd":price
    });
    let read = |rows: &[Value]| {
        fs::write(session.join("1.jsonl"), rows.iter().map(Value::to_string).collect::<Vec<_>>().join("\n")).unwrap();
        let report = bash::read(dir, 0, 999, &ManagedSessions::default()).unwrap();
        assert!(report.warnings.is_empty());
        assert!(!serde_json::to_string(&report).unwrap().contains("private-local"));
        report.providers.into_iter().next().unwrap()
    };
    let first = read(&[header.clone(), request("a", json!(5)), request("a", json!(0))]);
    assert_eq!(first.slots[0].tokens, 109);
    assert_eq!(first.buckets.iter().filter_map(|b| b.cost_usd).collect::<Vec<_>>(), [0.0]);
    assert_eq!(first.buckets.iter().filter(|b| b.cost_usd.is_none()).map(Bucket::tokens).sum::<u64>(), 9);
    let mut missing = request("b", json!(0));
    missing.as_object_mut().unwrap().remove("cost_usd");
    let mixed = read(&[
        header, request("a", json!(0.25)), request("a", json!(0.5)), request("b", json!(0.25)), missing,
        request("c", Value::Null), request("d", json!(-1)), request("e", json!("0")), request("f", json!(0.25)),
        json!({"role":"result","ts_ms":119,"total_cost_usd":50}),
    ]);
    assert_eq!(mixed.slots[0].tokens, 609);
    assert_eq!(mixed.buckets.iter().filter_map(|b| b.cost_usd).collect::<Vec<_>>(), [0.75]);
    assert_eq!(mixed.buckets.iter().filter(|b| b.cost_usd.is_none()).map(Bucket::tokens).sum::<u64>(), 409);
    let mut child = request("child", json!(2));
    child["agent"] = json!({"batch":1,"n":1});
    let other = read(&[json!({"role":"start","backend":"acp","ts_ms":100}), request("a", json!(1))]);
    assert!(other.buckets.iter().all(|b| b.cost_usd.is_none()));
    let shared = read(&[json!({"role":"start","backend":"opencode","ts_ms":100}), request("a", json!(0)), child]);
    assert_eq!(shared.buckets.iter().filter_map(|b| b.cost_usd).collect::<Vec<_>>(), [0.0]);
    assert_eq!(shared.buckets.iter().filter(|b| b.cost_usd.is_none()).map(Bucket::tokens).sum::<u64>(), 109);
}

#[test]
fn bash_aggregate_without_request_stays_unpriced_and_unmarked_profiles_are_refused() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let session = bash_session(dir, None);
    let read = || bash::read(dir, 0, 999, &ManagedSessions::default());
    let report = read().unwrap();
    assert_eq!(report.providers[0].slots[0].tokens, 100);
    assert!(report.providers[0].buckets[0].cost_usd.is_none());
    fs::write(session.join("1.jsonl"), bash_log("req1", 0)).unwrap();
    let undated = read().unwrap();
    assert_eq!(undated.warnings.len(), 1);
    assert_eq!(undated.providers[0].slots[0].tokens, 0);
    fs::remove_file(dir.join("orcharness-bash.data")).unwrap();
    assert!(read().is_err());
    fs::write(dir.join("orcharness-bash.data"), []).unwrap();
    fs::write(dir.join("journal.sqlite3"), []).unwrap();
    assert!(read().is_err());
}
