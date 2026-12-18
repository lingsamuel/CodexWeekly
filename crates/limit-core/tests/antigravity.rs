use limit_core::{
    quota::{ParsedQuota, QuotaSample, FIVE_HOUR_MINUTES, WEEK_MINUTES},
    store::{usage::SubscriptionLogs, Store},
    subscriptions::QuotaGroup,
};
use serde_json::{json, Value};
use std::{fs, io::Write, path::Path};

fn group(id: &str, time: i64, remaining: f64) -> QuotaGroup {
    QuotaGroup {
        id: id.into(),
        name: id.into(),
        windows: vec![QuotaSample {
            recorded_at: time,
            remaining_percent: remaining,
            resets_at: Some(10000),
            window_minutes: WEEK_MINUTES,
        }],
    }
}

#[test]
fn interleaved_pools_do_not_split_codex_or_each_other() {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let db = dir.path().join("history.sqlite3");
    let store = Store::open(&db).unwrap();
    let first = [group("gemini", 100, 100.), group("3p", 100, 60.)];
    let second = [group("gemini", 110, 95.), group("3p", 110, 60.)];
    let codex = |at, remaining| ParsedQuota {
        account_key: "codex".into(),
        personal_email_key: None,
        plan_type: None,
        sample: group("unused", at, remaining).windows.remove(0),
    };
    store.record(&codex(99, 80.)).unwrap();
    store.record_subscription("agy:wsl", &first, &[]).unwrap();
    store.record(&codex(105, 78.)).unwrap();
    store
        .record_subscription("agy:wsl", &second, &first)
        .unwrap();
    store.record_subscription("agy:other", &first, &[]).unwrap();
    assert_eq!(store.latest().unwrap().unwrap().sample.recorded_at, 105);
    let codex = store.history("codex", 0, 200).unwrap();
    assert_eq!(codex[0].segment, codex[1].segment);
    drop(store);
    let store = Store::open(&db).unwrap();
    let pools = store.subscription_history_groups("agy:wsl", 0).unwrap();
    assert_eq!(pools.len(), 2);
    assert_eq!(
        pools.iter().find(|p| p.id == "gemini").unwrap().windows[0].remaining_percent,
        95.
    );
    assert_eq!(
        store.subscription_history_groups("agy:other", 0).unwrap()[0].windows[0].recorded_at,
        100
    );
    let db = rusqlite::Connection::open(&db).unwrap();
    for table in ["weekly_observations", "weekly_activation", "source_latest"] {
        assert_eq!(
            db.query_row(&format!("SELECT count(*) FROM {table}"), [], |row| row
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM samples WHERE account_key=?1",
            [Store::subscription_key("agy:wsl", "3p")],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
    let mut short = group("gemini", 120, 30.);
    short.windows[0].window_minutes = FIVE_HOUR_MINUTES;
    store
        .record_subscription("agy:wsl", &[short], &second)
        .unwrap();
    let third = [group("gemini", 130, 80.)];
    store.record_subscription("agy:wsl", &third, &[]).unwrap();
    let mut reset = group("gemini", 140, 65.);
    reset.windows[0].resets_at = Some(20000);
    store
        .record_subscription("agy:wsl", &[reset], &third)
        .unwrap();
    let report = store
        .subscription_usage(
            Some(&SubscriptionLogs::default()),
            "agy:wsl",
            "gemini",
            100000..141000,
            0,
        )
        .unwrap();
    assert!(report.incomplete && report.quota_partial);
    assert_eq!(report.quota_used, Some(5.));
    let points = store
        .history(&Store::subscription_key("agy:wsl", "gemini"), 0, 200)
        .unwrap();
    assert_eq!(points.len(), 4);
    assert_ne!(points[1].segment, points[2].segment);
    assert_ne!(points[2].segment, points[3].segment);
    store.prune(125).unwrap();
    assert_eq!(
        store
            .subscription_history_groups("agy:wsl", 0)
            .unwrap()
            .len(),
        1
    );
    assert!(store
        .subscription_history_groups("agy:other", 0)
        .unwrap()
        .is_empty());
}

fn write_log(home: &Path, id: &str, name: &str, rows: &[Value]) {
    let dir = home.join("brain").join(id).join(".system_generated/logs");
    fs::create_dir_all(&dir).unwrap();
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join(name))
        .unwrap();
    for row in rows {
        writeln!(file, "{row}").unwrap();
    }
}

#[test]
fn steps_are_counted_once_per_instance_and_children_follow_their_root() {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let home = dir.path();
    let store = Store::open(&home.join("index.db")).unwrap();
    let logs: SubscriptionLogs = serde_json::from_value(json!({
        "home": home, "incomplete":false,
        "sessions": {
            "root":{"steps":2,"title":"private-title","project_id":"p","project":"project"},
            "child":{"steps":2,"parent":"root"},
            "empty":{"steps":0}
        }
    }))
    .unwrap();
    let message = json!({"step_index":0, "created_at":"1970-01-01T00:01:40Z","type":"USER_INPUT","source":"USER_EXPLICIT","content":"private-body"});
    let response = json!({"step_index":1, "created_at":"1970-01-01T00:01:41Z","type":"PLANNER_RESPONSE","model":"gemini",
        "input_tokens":5,"cache_read_tokens":80,"output_tokens":3});
    let rows = [message, response];
    for name in ["transcript.jsonl", "transcript_full.jsonl"] {
        write_log(home, "root", name, &rows);
    }
    write_log(home, "child", "transcript_full.jsonl", &rows);
    let query = |pool, range| {
        store
            .subscription_usage(Some(&logs), "agy:one", pool, range, 0)
            .unwrap()
    };
    let initial = query("gemini", 100000..101000);
    assert_eq!(
        (initial.sessions[0].messages, initial.sessions[0].total),
        (1, 0)
    );
    assert_eq!(initial.sessions[0].created_ms, Some(100000));
    let tokens = query("3p", 101000..102000);
    assert_eq!(tokens.sessions.len(), 1);
    assert!(tokens.unknown.is_empty() && !tokens.incomplete);
    let s = &tokens.sessions[0];
    assert_eq!(s.detail.title.as_deref(), Some("private-title"));
    assert_eq!(s.detail.project.as_deref(), Some("project"));
    assert_eq!(
        (
            s.input,
            s.cached,
            s.output,
            s.total,
            s.agent_tokens,
            s.messages
        ),
        (170, 160, 6, 176, 88, 0)
    );
    assert!(s
        .breakdown
        .iter()
        .all(|part| part.estimated_quota.is_none()));
    let extra = json!({"step_index":2,"type":"CHECKPOINT","created_at":"1970-01-01T00:01:42Z",
        "input_tokens":10,"cache_read_tokens":0,"output_tokens":2});
    write_log(home, "root", "transcript.jsonl", &[extra.clone(), extra]);
    let all = query("gemini", 100000..103000);
    let s = &all.sessions[0];
    assert_eq!((s.messages, s.total, s.agent_tokens), (1, 188, 88));
    assert_eq!(
        s.breakdown
            .iter()
            .find(|p| p.model.is_none())
            .unwrap()
            .total,
        12
    );
    let db = rusqlite::Connection::open(home.join("index.db")).unwrap();
    assert_eq!(
        db.query_row("SELECT count(*) FROM usage_logs", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        2
    );
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM usage_logs WHERE state LIKE '%private-%'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    fs::write(
        home.join("brain/root/.system_generated/logs/transcript.jsonl"),
        format!("{}\n", rows[0]),
    )
    .unwrap();
    let replaced = query("gemini", 100000..103000);
    assert_eq!(replaced.sessions[0].total, 88);
    assert!(
        replaced.incomplete,
        "摘要有两步但日志被截短，不能声称覆盖完整"
    );
    fs::remove_file(home.join("brain/child/.system_generated/logs/transcript_full.jsonl")).unwrap();
    assert!(query("gemini", 100000..103000).incomplete);
}

#[test]
#[ignore = "仅在安装 AGY 的 WSL 中只读核对本地 transcript"]
fn compare_local_antigravity_transcripts() {
    let output = std::process::Command::new("python3")
        .args(["../../scripts/wsl_bridge.py", "--antigravity-logs"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let logs: SubscriptionLogs = serde_json::from_slice(&output.stdout).unwrap();
    let store = Store::memory().unwrap();
    let report = store
        .subscription_usage(Some(&logs), "agy:local", "gemini", 0..i64::MAX, 0)
        .unwrap();
    let mut expected = [0; 4];
    for dir in fs::read_dir(logs.home.join("brain")).unwrap() {
        let path = dir
            .unwrap()
            .path()
            .join(".system_generated/logs/transcript_full.jsonl");
        if !path.is_file() {
            continue;
        }
        for line in fs::read_to_string(path).unwrap().lines() {
            let row: Value = serde_json::from_str(line).unwrap();
            for (i, key) in ["input_tokens", "cache_read_tokens", "output_tokens"]
                .iter()
                .enumerate()
            {
                expected[i] += row[key].as_i64().unwrap_or_default();
            }
            if row["type"] == "USER_INPUT" && row["source"] == "USER_EXPLICIT" {
                expected[3] += 1;
            }
        }
    }
    let mut actual = [0; 4];
    for s in &report.sessions {
        actual[0] += s.input - s.cached;
        actual[1] += s.cached;
        actual[2] += s.output;
        actual[3] += s.messages;
    }
    assert!(expected[0] > 0 && !report.incomplete);
    assert_eq!(actual, expected);
    println!(
        "主会话 {}，输入、缓存、输出、消息 {:?}",
        report.sessions.len(),
        actual
    );
}
