use limit_core::{
    settings::Settings,
    store::{usage::SubscriptionLogs, Store},
    subscriptions::parse_grok,
};
use serde_json::{json, Value};
use std::{collections::HashSet, fs, io::Write, path::Path};

#[test]
fn subscription_history_is_automatic_and_independent_of_log_support() {
    let store = Store::memory().unwrap();
    let parse = |period, at, used| {
        parse_grok(
            &json!({
                "status":"ok", "period":period, "usedPercent":used, "resetsAt":900
            }),
            at,
        )
    };
    let first = parse("weekly", 100, 10);
    let next = parse("weekly", 110, 12);
    let monthly = parse("monthly", 120, 70);
    let after = parse("monthly", 130, 73);
    let resumed = parse("weekly", 140, 45);
    let key = "grok:local";
    store.record_subscription(key, &first, &[]).unwrap();
    store
        .record_subscription("other:local", &monthly, &[])
        .unwrap();
    store.record_subscription(key, &next, &first).unwrap();
    store.record_subscription(key, &monthly, &next).unwrap();
    store.record_subscription(key, &after, &monthly).unwrap();
    store.record_subscription(key, &resumed, &after).unwrap();
    store
        .record_subscription("other:local", &after, &monthly)
        .unwrap();
    assert!(store.latest().unwrap().is_none());
    let groups = store.subscription_history_groups(key, 0).unwrap();
    assert_eq!(groups.len(), 2);
    assert_eq!(groups[0].id, "weekly");
    assert_eq!(groups[1].primary().unwrap().window_minutes, 0);
    assert!(store
        .subscription_history_groups("grok:elsewhere", 0)
        .unwrap()
        .is_empty());
    let weekly = store
        .subscription_usage(
            Some(&SubscriptionLogs::default()),
            key,
            "weekly",
            100000..141000,
            0,
        )
        .unwrap();
    assert_eq!(weekly.quota_used, Some(2.));
    assert!(weekly.incomplete && !weekly.quota_only && weekly.quota_partial);
    let observed = store
        .subscription_usage(None, "other:local", "monthly", 120000..130001, 0)
        .unwrap();
    assert!(observed.quota_only && !observed.incomplete && !observed.quota_partial);
    assert_eq!(observed.quota_used, Some(3.));
    let query = |range| {
        store
            .subscription_usage(None, key, "monthly", range, 0)
            .unwrap()
    };
    assert_eq!(query(130000..130001).quota_used, Some(3.));
    assert_eq!(query(120010..130000).quota_used, Some(0.));
    assert_eq!(query(130001..135000).quota_used, None);
    assert!(!query(120001..121000).quota_partial);
}

fn append(home: &Path, id: &str, rows: &[Value]) {
    let dir = home.join("sessions").join("workspace").join(id);
    fs::create_dir_all(&dir).unwrap();
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("updates.jsonl"))
        .unwrap();
    for row in rows {
        writeln!(file, "{row}").unwrap();
    }
}

fn update(ms: i64, update: Value) -> Value {
    json!({"timestamp":999,"params":{"_meta":{"agentTimestampMs":ms,"eventId":format!("e{ms}")},"update":update}})
}

fn turn(ms: i64, id: &str) -> Value {
    update(
        ms,
        json!({"sessionUpdate":"turn_completed","prompt_id":id,"stop_reason":"cancelled",
        "usage":{"inputTokens":100,"outputTokens":20,"totalTokens":120,"cachedReadTokens":80,
        "modelUsage":{
            "fast":{"inputTokens":60,"outputTokens":10,"totalTokens":70,"cachedReadTokens":50},
            "slow":{"inputTokens":40,"outputTokens":10,"totalTokens":50,"cachedReadTokens":30}
        }}}),
    )
}

#[test]
fn grok_turns_use_original_time_and_ignore_inherited_history_and_replays() {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let home = dir.path();
    let store = Store::open(&home.join("index.db")).unwrap();
    let logs: SubscriptionLogs = serde_json::from_value(json!({
        "format":"grok", "home": home, "incomplete":false,
        "sessions":{
            "root":{"created":"1970-01-01T00:01:39Z","title":"private title","project":"demo","directory":"/private/workspace"},
            "child":{"kind":"subagent","parent":"root"},
            "fork":{"kind":"fork","forked":"1970-01-01T00:01:42Z"}
        }
    })).unwrap();
    let user = update(
        100000,
        json!({"sessionUpdate":"user_message_chunk","_meta":{"modelId":"fast","promptIndex":1},
        "content":{"text":"private body"}}),
    );
    let rows = [user.clone(), user, turn(101000, "a"), turn(101000, "a")];
    for id in ["root", "fork", "child"] {
        append(home, id, &rows);
    }
    let query = |range| {
        store
            .subscription_usage(Some(&logs), "grok:local", "weekly", range, 0)
            .unwrap()
    };
    let first = query(100000..101000);
    assert_eq!(
        (
            first.sessions.len(),
            first.sessions[0].messages,
            first.sessions[0].total
        ),
        (1, 1, 0)
    );
    assert_eq!(first.sessions[0].created_ms, Some(99000));
    let tokens = query(101000..102000);
    assert!(!tokens.incomplete && tokens.unknown.is_empty());
    assert_eq!(tokens.sessions.len(), 1);
    let s = &tokens.sessions[0];
    assert_eq!(
        (
            s.input,
            s.cached,
            s.output,
            s.total,
            s.messages,
            s.agent_tokens
        ),
        (200, 160, 40, 240, 0, 120)
    );
    assert_eq!(s.detail.project.as_deref(), Some("demo"));
    assert_eq!(
        s.breakdown
            .iter()
            .find(|b| b.model.as_deref() == Some("fast"))
            .unwrap()
            .total,
        140
    );
    append(home, "fork", &[turn(102000, "b")]);
    let fork = query(102000..102001);
    assert_eq!(fork.sessions[0].detail.id, "fork");
    assert_eq!(fork.sessions[0].total, 120);
    append(
        home,
        "child",
        &[update(
            103000,
            json!({"sessionUpdate":"turn_completed","prompt_id":"no-count"}),
        )],
    );
    assert!(query(103000..104000).incomplete);
    assert!(!query(100000..103000).incomplete);
    drop(store);
    let data = fs::read(home.join("index.db")).unwrap();
    for secret in ["private body", "private title", "/private/"] {
        assert!(!data.windows(secret.len()).any(|w| w == secret.as_bytes()));
    }
}

#[test]
fn unlimited_upgrades_and_extending_retention_reindex_unchanged_files() {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let home = dir.path();
    let db = home.join("index.db");
    let store = Store::open(&db).unwrap();
    let mut prefs = store.preferences().unwrap();
    let legacy: Settings = serde_json::from_str(r#"{"grokEnabled":true}"#).unwrap();
    let now = 400 * 86400;
    assert_eq!(legacy.history_cutoff(now), 0);
    prefs.settings.history_retention_days = Some(0);
    assert!(prefs.settings.validate().is_err());
    prefs.settings.history_retention_days = None;
    let logs: SubscriptionLogs = serde_json::from_value(json!({
        "format":"grok","home":home,"sessions":{"root":{}},"incomplete":false
    }))
    .unwrap();
    let old = (now - 180 * 86400) * 1000;
    let recent = (now - 86400) * 1000;
    append(home, "root", &[turn(old, "old"), turn(recent, "recent")]);
    let query = |cutoff| {
        store
            .subscription_usage(
                Some(&logs),
                "grok:local",
                "weekly",
                cutoff..now * 1000,
                cutoff,
            )
            .unwrap()
            .sessions[0]
            .total
    };
    let raw = rusqlite::Connection::open(&db).unwrap();
    assert_eq!(query((now - 90 * 86400) * 1000), 120);
    raw.execute(
        "UPDATE usage_logs SET state=json_remove(state,'$.indexed_from')",
        [],
    )
    .unwrap();
    assert_eq!(query(0), 240);
    for ms in [old, recent] {
        let samples = parse_grok(
            &json!({"status":"ok","period":"weekly","usedPercent":23}),
            ms / 1000,
        );
        store
            .record_subscription("grok:local", &samples, &[])
            .unwrap();
    }
    assert_eq!(store.history_start().unwrap(), Some(old / 1000));
    prefs.settings.history_retention_days = Some(1);
    store.update_retention(&prefs, now).unwrap();
    assert_eq!(store.history_start().unwrap(), Some(recent / 1000));
    assert_eq!(query(prefs.settings.history_cutoff(now) * 1000), 120);
    assert_eq!(
        raw.query_row("SELECT count(*) FROM usage_events", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        2
    );
    prefs.settings.history_retention_days = None;
    store.update_retention(&prefs, now).unwrap();
    assert_eq!(query(0), 240);
    assert_eq!(store.history_start().unwrap(), Some(recent / 1000));
}

#[test]
#[ignore = "只读本机 Grok Unified 会话，以唯一轮次 ID 独立核对计量"]
fn compare_local_grok_updates() {
    let output = std::process::Command::new("python3")
        .args(["../../scripts/wsl_bridge.py", "--grok-logs"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let logs: SubscriptionLogs = serde_json::from_slice(&output.stdout).unwrap();
    let mut seen = HashSet::new();
    let mut expected = [0; 4];
    for cwd in fs::read_dir(logs.home.join("sessions"))
        .unwrap()
        .flatten()
        .filter(|f| f.path().is_dir())
    {
        for session in fs::read_dir(cwd.path()).unwrap().flatten() {
            let path = session.path().join("updates.jsonl");
            if !path.is_file() {
                continue;
            }
            for line in fs::read_to_string(path)
                .unwrap()
                .lines()
                .filter(|l| l.contains("turn_completed"))
            {
                let row: Value = serde_json::from_str(line).unwrap();
                let u = &row["params"]["update"];
                if u["sessionUpdate"] != "turn_completed"
                    || !u["usage"].is_object()
                    || !seen.insert(u["prompt_id"].as_str().unwrap().to_string())
                {
                    continue;
                }
                for (i, k) in [
                    "inputTokens",
                    "cachedReadTokens",
                    "outputTokens",
                    "totalTokens",
                ]
                .iter()
                .enumerate()
                {
                    expected[i] += u["usage"][k].as_i64().unwrap();
                }
            }
        }
    }
    let report = Store::memory()
        .unwrap()
        .subscription_usage(Some(&logs), "grok:local", "weekly", 0..i64::MAX, 0)
        .unwrap();
    let mut actual = [0; 4];
    for s in &report.sessions {
        for (i, v) in [s.input, s.cached, s.output, s.total].iter().enumerate() {
            actual[i] += v;
        }
    }
    println!(
        "{} metered turns, {} sessions",
        seen.len(),
        report.sessions.len()
    );
    assert!(!seen.is_empty());
    assert_eq!(expected, actual);
}
