#[path = "usage/estimates.rs"]
mod estimates;
#[path = "usage/models.rs"]
mod models;
#[path = "usage/plans.rs"]
mod plans;
#[path = "usage/resume.rs"]
mod resume;

use limit_core::{
    quota::{parse_quota, ParsedQuota},
    store::Store,
};
use serde_json::{json, Value};
use std::{fs, io::Write, path::Path};

fn account(id: &str) -> ParsedQuota {
    parse_quota(
        &json!({"accountId":id,"rateLimits":{"primary":{
            "windowDurationMins":10080,"usedPercent":10,"resetsAt":9000
        }}}),
        100,
    )
    .unwrap()
}

fn log(home: &Path, id: &str, owner: Option<&str>, parent: Option<&str>) -> std::path::PathBuf {
    let dir = home.join("sessions/2026/10/01");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("rollout-{id}.jsonl"));
    let source = match parent {
        None => json!("vscode"),
        Some(p) => json!({"subagent":{"thread_spawn":{"parent_thread_id":p}}}),
    };
    let date = "2026-10-01T00:00:00Z";
    fs::write(&path,format!("{}\n",json!({"timestamp":date,"type":"session_meta","payload":{
        "timestamp":date,"id":id,"creator_account_id":owner,"source":source,"cwd":"/test/project"
    }}))).unwrap();
    path
}

const TODAY: i64 = 1791676800000; // 2026-10-11 00:00:00 UTC
fn row(ms: i64, kind: &str, payload: Value) -> String {
    let timestamp = chrono::DateTime::from_timestamp_millis(TODAY + ms)
        .unwrap()
        .to_rfc3339();
    format!(
        "{}\n",
        json!({"timestamp":timestamp,"type":kind,"payload":payload})
    )
}
fn user(ms: i64, id: &str) -> String {
    row(
        ms,
        "event_msg",
        json!({"type":"item_completed","item":{"type":"UserMessage","id":id,"content":[{"text":"private-body"}]}}),
    )
}
fn tokens(ms: i64, id: &str, total: i64) -> String {
    row(
        ms,
        "token_usage_record",
        json!({"response_id":id,"usage":{
        "input_tokens":total-3,"cached_input_tokens":2,"output_tokens":3,"reasoning_output_tokens":1,"total_tokens":total
    },"thread_token_usage":{"total_tokens":999}}),
    )
}
fn append(path: &Path, text: &str) {
    fs::OpenOptions::new()
        .append(true)
        .open(path)
        .unwrap()
        .write_all(text.as_bytes())
        .unwrap();
}

#[test]
fn resume_and_incremental_index_respect_boundaries_and_archive_moves() {
    let home = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let path = log(home.path(), "root", Some("a"), None);
    let store = Store::memory().unwrap();
    let key = account("a").account_key;
    let query = |start, end| {
        store
            .usage(home.path(), "wsl", &key, TODAY + start..TODAY + end, 0)
            .unwrap()
    };
    append(
        &path,
        &(user(-864000000, "old") + &tokens(-864000000, "before", 150) + &tokens(0, "cross", 11)),
    );
    let first = query(0, 1000);
    assert_eq!(first.sessions.len(), 1);
    let s = &first.sessions[0];
    assert_eq!(
        (s.messages, s.total, s.created_ms),
        (0, 11, Some(TODAY - 864000000))
    );
    let pending = tokens(999, "later", 40);
    append(
        &path,
        &(user(1, "m") + &user(1, "m") + &user(3, "additional") + &pending[..55]),
    );
    assert_eq!(query(0, 1000).sessions[0].total, 11);
    append(
        &path,
        &(pending[55..].to_string() + &pending + &tokens(1000, "next", 50)),
    );
    let archive = home.path().join("archived_sessions");
    fs::create_dir_all(&archive).unwrap();
    let moved = archive.join(path.file_name().unwrap());
    fs::rename(&path, &moved).unwrap();
    fs::write(
        home.path().join("session_index.jsonl"),
        "{\"id\":\"root\",\"thread_name\":\"title\"}\n",
    )
    .unwrap();
    let today = query(0, 1000);
    assert!(!today.incomplete);
    let s = &today.sessions[0];
    assert_eq!(
        (
            s.messages,
            s.total,
            s.input,
            s.output,
            s.cached,
            s.reasoning
        ),
        (2, 51, 45, 6, 4, 2)
    );
    assert_eq!((s.first_ms, s.last_ms), (TODAY, TODAY + 999));
    assert_eq!(s.detail.working_directory.as_deref(), Some("project"));
    assert_eq!(s.detail.title.as_deref(), Some("title"));
    assert_eq!(query(1000, 1100).sessions[0].total, 50);
    let both = query(-864000000, 1100);
    assert_eq!(both.sessions.len(), 1);
    assert_eq!(
        (both.sessions[0].total, both.sessions[0].messages),
        (251, 3)
    );
    let replaced = log(home.path(), "root", Some("a"), None);
    append(&replaced, &tokens(2, "replaced", 23));
    fs::remove_file(&moved).unwrap();
    assert_eq!(query(0, 1000).sessions[0].total, 23);
}

#[test]
fn zstd_logs_count_archived_and_active_sessions_once_across_compression() {
    let home = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let root = log(home.path(), "root", Some("a"), None);
    let legacy = row(3, "event_msg", json!({"type":"user_message"}));
    append(&root, &(user(0, "m") + &tokens(1, "r", 12) + &legacy));
    let child = log(home.path(), "child", Some("a"), Some("root"));
    append(
        &child,
        &(tokens(2, "child", 30) + &tokens(10, "outside", 99)),
    );
    let store = Store::memory().unwrap();
    let key = account("a").account_key;
    let check = || {
        let report = store
            .usage(home.path(), "wsl", &key, TODAY..TODAY + 10, 0)
            .unwrap();
        assert!(!report.incomplete);
        assert_eq!(report.sessions.len(), 1);
        let s = &report.sessions[0];
        assert_eq!((s.messages, s.total, s.agent_tokens), (2, 42, 30));
    };
    check();
    let archive = home.path().join("archived_sessions");
    fs::create_dir(&archive).unwrap();
    for (plain, compressed) in [
        (&root, archive.join("rollout-root.jsonl.zst")),
        (&child, child.with_extension("jsonl.zst")),
    ] {
        let bytes = zstd::encode_all(fs::File::open(plain).unwrap(), 1).unwrap();
        fs::write(compressed, bytes).unwrap();
    }
    fs::write(archive.join("unrelated.zst"), b"not a log").unwrap();
    check();
    fs::remove_file(&root).unwrap();
    fs::remove_file(&child).unwrap();
    check();
}

#[test]
fn zstd_reloads_changed_frames_without_publishing_truncated_input() {
    let home = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let path = log(home.path(), "root", Some("a"), None);
    append(&path, &tokens(0, "first", 12));
    let mut frames = zstd::encode_all(fs::File::open(&path).unwrap(), 1).unwrap();
    fs::remove_file(&path).unwrap();
    let path = path.with_extension("jsonl.zst");
    let db = home.path().join("index.sqlite3");
    let store = Store::open(&db).unwrap();
    let key = account("a").account_key;
    let query = || {
        store
            .usage(home.path(), "wsl", &key, TODAY..TODAY + 10, 0)
            .unwrap()
    };
    fs::write(&path, &frames).unwrap();
    assert_eq!(query().sessions[0].total, 12);
    let connection = rusqlite::Connection::open(&db).unwrap();
    let indexed_bytes = || {
        connection
            .query_row("SELECT position FROM usage_logs", [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap()
    };
    assert_eq!(indexed_bytes(), frames.len() as i64);
    frames.extend(zstd::encode_all(tokens(1, "second", 23).as_bytes(), 1).unwrap());
    fs::write(&path, &frames[..frames.len() - 1]).unwrap();
    let broken = query();
    assert!(broken.incomplete);
    assert!(broken.sessions.is_empty());
    assert_eq!(
        connection
            .query_row("SELECT sum(total) FROM usage_events", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        12
    );
    fs::write(&path, &frames).unwrap();
    let complete = query();
    assert!(!complete.incomplete);
    assert_eq!(complete.sessions[0].total, 35);
    assert_eq!(indexed_bytes(), frames.len() as i64);
}

#[test]
fn groups_descendants_and_isolates_foreign_unknown_and_missing_parents() {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let home = dir.path();
    for (id, parent, owner, total) in [
        ("root", None, Some("a"), 10),
        ("child", Some("root"), Some("a"), 30),
        ("grandchild", Some("child"), Some("a"), 15),
        ("foreign", None, Some("b"), 20),
        ("other_child", Some("root"), Some("b"), 13),
        ("legacy", None, None, 25),
        ("orphan", Some("deleted"), Some("a"), 37),
    ] {
        let path = log(home, id, owner, parent);
        append(&path, &(user(2, id) + &tokens(5, id, total)));
    }
    let store = Store::memory().unwrap();
    let mut a = account("a");
    a.personal_email_key = Some("email".to_string());
    store.record_for_source("wsl", &a, false).unwrap();
    let report = store
        .usage(home, "wsl", "email", TODAY..TODAY + 10, 0)
        .unwrap();
    assert_eq!(report.sessions.len(), 1);
    let root = &report.sessions[0];
    assert_eq!((root.messages, root.total, root.agent_tokens), (1, 55, 45));
    assert_eq!(report.unknown.len(), 1);
    assert_eq!(report.unknown[0].total, 25);
    assert_eq!(report.unassigned_tokens, 37);
    let other = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let path = log(other.path(), "root", Some("a"), None);
    append(&path, &tokens(3, "local", 56));
    let desktop = store
        .usage(other.path(), "windows", "email", TODAY..TODAY + 10, 0)
        .unwrap();
    assert_eq!(desktop.sessions[0].total, 56);
    assert!(desktop.unknown.is_empty());
}

#[test]
fn interval_quota_uses_last_baseline_and_excludes_offline_drops() {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    log(dir.path(), "root", Some("a"), None);
    let store = Store::memory().unwrap();
    let mut a = account("a");
    for (t, remaining, reset, gap) in [
        (100, 90., 9000, false),
        (160, 86., 9000, false),
        (220, 85., 9000, false),
        (280, 70., 9000, true),
        (340, 65., 9000, false),
        (400, 100., 10000, false),
        (460, 98., 10000, false),
        (520, 50., 10000, false),
    ] {
        a.sample.recorded_at = t;
        a.sample.remaining_percent = remaining;
        a.sample.resets_at = Some(reset);
        store.record_for_source("wsl", &a, gap).unwrap();
    }
    let report = store
        .usage(dir.path(), "wsl", &a.account_key, 160000..520000, 0)
        .unwrap();
    assert_eq!(report.quota_used, Some(12.));
    assert!(report.quota_partial);
    let piece = store
        .usage(dir.path(), "wsl", &a.account_key, 160001..220001, 0)
        .unwrap();
    assert_eq!(piece.quota_used, Some(1.));
    assert!(!piece.quota_partial);
    assert!(piece.sessions.is_empty());
}

#[test]
fn legacy_counters_resume_and_do_not_duplicate_current_usage() {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let path = log(dir.path(), "root", None, None);
    let store = Store::memory().unwrap();
    let query = || {
        store
            .usage(dir.path(), "wsl", "a", TODAY..TODAY + 1000, 0)
            .unwrap()
    };
    let count = |ms, total, last| {
        row(
            ms,
            "event_msg",
            json!({"type":"token_count","info":{
                "total_token_usage":{"total_tokens":total},"last_token_usage":{"total_tokens":last}
            }}),
        )
    };
    append(
        &path,
        &(count(-5, 110, 110)
            + &row(
                0,
                "event_msg",
                json!({"type":"user_message","message":"private-body"}),
            )
            + &count(10, 130, 20)
            + &count(20, 130, 20)),
    );
    let r = query();
    assert_eq!((r.unknown[0].total, r.unknown[0].messages), (20, 1));
    append(
        &path,
        &(count(30, 170, 40) + &tokens(40, "new", 50) + &count(40, 220, 50)),
    );
    assert_eq!(query().unknown[0].total, 110);
}

#[test]
fn excludes_copied_events_and_reports_incomplete_input() {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let path = log(dir.path(), "branch", Some("a"), None);
    let store = Store::memory().unwrap();
    let key = account("a").account_key;
    let copied = row(
        1,
        "token_usage_record",
        json!({"thread_id":"original","response_id":"old","usage":{"total_tokens":99}}),
    );
    append(
        &path,
        &(copied
            + &row(
                2,
                "event_msg",
                json!({"type":"item_completed","thread_id":"original","item":{"type":"UserMessage","id":"old"}}),
            )
            + &user(3, "unique")
            + &tokens(4, "unique", 30)
            + "{bad json}\n"),
    );
    let r = store
        .usage(dir.path(), "wsl", &key, TODAY..TODAY + 10, 0)
        .unwrap();
    assert_eq!((r.sessions[0].messages, r.sessions[0].total), (1, 30));
    assert!(r.incomplete);
    assert!(r.quota_used.is_none());
}

/// 仅显式选择本地样本时执行，隔离读取单个会话，核对独立逐行统计和两次索引查询。
#[test]
#[ignore = "需设置 CODEX_USAGE_SAMPLE 为带逐响应记录的独立顶层会话日志路径"]
fn compare_local_usage_with_raw_responses() {
    use std::io::{BufRead, BufReader};
    let sample = std::path::PathBuf::from(std::env::var_os("CODEX_USAGE_SAMPLE").unwrap());
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let home = dir.path();
    fs::create_dir(home.join("sessions")).unwrap();
    let isolated = home.join("sessions/rollout-sample.jsonl");
    fs::copy(sample, &isolated).unwrap();
    let sample = isolated;
    let mut lines = BufReader::new(fs::File::open(&sample).unwrap()).lines();
    let header: Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
    let thread = &header["payload"]["id"];
    let a = account(header["payload"]["creator_account_id"].as_str().unwrap());
    let mut count = 0;
    let mut total = 0;
    let mut from = i64::MAX;
    let mut to = i64::MIN;
    let mut seen = std::collections::HashSet::new();
    let mut turns = std::collections::HashMap::new();
    let mut events = Vec::new();
    for line in lines {
        let e: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let payload = &e["payload"];
        if e["type"] == "turn_context" {
            turns.insert(
                payload["turn_id"].clone(),
                (payload["model"].clone(), payload["effort"].clone()),
            );
            continue;
        }
        if &payload["thread_id"] != thread {
            continue;
        }
        let ms = chrono::DateTime::parse_from_rfc3339(e["timestamp"].as_str().unwrap())
            .unwrap()
            .timestamp_millis();
        if e["type"] == "token_usage_record" && seen.insert(payload["response_id"].clone()) {
            total += payload["usage"]["total_tokens"].as_i64().unwrap();
        } else if e["type"] == "event_msg"
            && payload["type"] == "item_completed"
            && payload["item"]["type"] == "UserMessage"
        {
            count += 1;
        } else {
            continue;
        }
        events.push((
            payload["turn_id"].clone(),
            payload["model"].clone(),
            payload["usage"]["total_tokens"].as_i64(),
        ));
        from = from.min(ms);
        to = to.max(ms);
    }
    assert!(total > 0);
    // 独立按轮次连接完整样本，可覆盖先写响应、后写上下文的会话。
    let mut expected = std::collections::HashMap::new();
    for (turn, reported, usage) in events {
        let (configured, effort) = turns.get(&turn).cloned().unwrap_or_default();
        let model = if usage.is_some() && reported.is_string() {
            reported
        } else {
            configured
        };
        let part = expected.entry((model, effort)).or_insert((0i64, 0i64));
        if let Some(n) = usage {
            part.1 += n;
        } else {
            part.0 += 1;
        }
    }
    // 样本可能通过 WSL 的共享目录读取，测试索引不在网络文件系统上创建 WAL。
    let store = Store::memory().unwrap();
    for _ in 0..2 {
        let start = std::time::Instant::now();
        let report = store
            .usage(
                home,
                "fixture",
                &a.account_key,
                from..to + 1,
                from - 86400000,
            )
            .unwrap();
        let s = report
            .sessions
            .iter()
            .find(|s| s.detail.id == thread.as_str().unwrap())
            .unwrap();
        assert_eq!((s.total - s.agent_tokens, s.messages), (total, count));
        assert_eq!(s.breakdown.len(), expected.len());
        for part in &s.breakdown {
            let config = (json!(part.model), json!(part.effort));
            assert_eq!(expected[&config], (part.messages, part.total));
        }
        println!("逐轮核对组合数 {}", expected.len());
        assert!(!report.incomplete);
        println!(
            "耗时 {:?}，样本消息 {}，直接消耗 {}，缺失提示 {}",
            start.elapsed(),
            count,
            total,
            report.incomplete
        );
    }
}

#[test]
fn excludes_old_gaps_and_only_counts_confirmed_contiguous_quota() {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let path = log(dir.path(), "root", Some("a"), None);
    append(
        &path,
        &(tokens(-10000, "old", 12) + "invalid\n" + &tokens(100, "new", 19)),
    );
    let store = Store::memory().unwrap();
    let mut quota = account("a");
    for (time, remaining) in [(100, 90.), (160, 80.), (220, 70.)] {
        quota.sample.recorded_at = time;
        quota.sample.remaining_percent = remaining;
        store.record(&quota).unwrap();
    }
    let report = store
        .usage(
            dir.path(),
            "wsl",
            &quota.account_key,
            TODAY..TODAY + 1000,
            0,
        )
        .unwrap();
    assert_eq!(report.sessions[0].total, 19);
    assert!(!report.incomplete);
    let report = store
        .usage(dir.path(), "wsl", &quota.account_key, 125000..180000, 0)
        .unwrap();
    assert!(!report.quota_partial);
    assert_eq!(report.quota_used, Some(10.));
    let report = store
        .usage(dir.path(), "wsl", &quota.account_key, 130000..160000, 0)
        .unwrap();
    assert!(!report.quota_partial);
    assert_eq!(report.quota_used, Some(0.));
}

#[test]
fn incomplete_snapshots_and_expired_events_are_not_presented_as_zero() {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let path = log(dir.path(), "root", Some("a"), None);
    let store = Store::memory().unwrap();
    let key = account("a").account_key;
    let snapshot = row(
        100,
        "event_msg",
        json!({"type":"token_count","info":{
            "total_token_usage":{"total_tokens":150},"last_token_usage":{"total_tokens":10}
        }}),
    );
    append(&path, &(user(0, "m") + &snapshot));
    let r = store
        .usage(dir.path(), "wsl", &key, TODAY..TODAY + 500, 0)
        .unwrap();
    assert!(r.incomplete);
    assert_eq!(r.sessions[0].messages, 1);
    assert!(r.sessions[0].incomplete);
    store.prune(TODAY / 1000 + 1).unwrap();
    let r = store
        .usage(dir.path(), "wsl", &key, TODAY..TODAY + 500, TODAY + 1000)
        .unwrap();
    assert!(r.sessions.is_empty());
    assert!(!r.incomplete);
}

#[test]
fn unavailable_log_directory_is_not_reported_as_empty() {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let store = Store::memory().unwrap();
    assert!(store.usage(dir.path(), "wsl", "key", 0..10, 0).is_err());
}

#[test]
fn duplicate_files_partial_replacement_and_mixed_messages() {
    let home = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let path = log(home.path(), "same", Some("a"), None);
    let store = Store::memory().unwrap();
    let key = account("a").account_key;
    let legacy = row(1, "event_msg", json!({"type":"user_message"}));
    append(&path, &(legacy + &user(1, "m") + &tokens(2, "r", 14)));
    let duplicate = path.with_file_name("copy.jsonl");
    fs::copy(&path, &duplicate).unwrap();
    let query = || {
        store
            .usage(home.path(), "wsl", &key, TODAY..TODAY + 1000, 0)
            .unwrap()
    };
    let first = query();
    assert_eq!(
        (first.sessions[0].messages, first.sessions[0].total),
        (1, 14)
    );
    fs::remove_file(duplicate).unwrap();
    fs::write(path, "{").unwrap();
    let second = query();
    assert!(second.incomplete);
    assert!(second.sessions.is_empty());
}

#[test]
fn real_account_and_email_at_the_same_second_reuse_the_history_baseline() {
    let home = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    log(home.path(), "root", Some("a"), None);
    let mut a = account("a");
    a.personal_email_key = Some("old".into());
    let mut old = account("b");
    old.account_key = "old".into();
    let store = Store::memory().unwrap();
    store.record_for_source("win", &old, false).unwrap();
    a.sample.remaining_percent = 80.;
    store.record_for_source("wsl", &a, false).unwrap();
    a.sample.remaining_percent = 73.;
    a.sample.recorded_at = 160;
    store.record_for_source("wsl", &a, false).unwrap();
    let r = store
        .usage(home.path(), "wsl", &a.account_key, 100000..160001, 0)
        .unwrap();
    assert_eq!(r.quota_used, Some(7.));
}

#[test]
fn resumes_from_persistent_index_across_processes() {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let home = dir.path();
    let path = log(home, "persist", Some("a"), None);
    let db = home.join("weekly.sqlite3");
    let key = account("a").account_key;
    append(&path, &(user(1, "msg") + &tokens(1, "first", 10)));
    let query = || {
        Store::open(&db)
            .unwrap()
            .usage(home, "wsl", &key, TODAY..TODAY + 100, 0)
            .unwrap()
    };
    assert_eq!(query().sessions[0].total, 10);
    append(&path, &(tokens(2, "second", 15) + &tokens(1, "first", 10)));
    let result = query();
    assert_eq!(
        (result.sessions[0].messages, result.sessions[0].total),
        (1, 25)
    );
    let db = rusqlite::Connection::open(&db).unwrap();
    let cursor: i64 = db
        .query_row("SELECT position FROM usage_logs", [], |row| row.get(0))
        .unwrap();
    assert_eq!(cursor as u64, fs::metadata(path).unwrap().len());
    let count: i64 = db
        .query_row("SELECT count(*) FROM usage_events", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 3);
}

#[test]
fn legacy_messages_match_only_the_original_time_and_thread_across_copies() {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let main = log(dir.path(), "main", Some("a"), None);
    let copy = main.with_file_name("copy.jsonl");
    fs::copy(&main, &copy).unwrap();
    let other = log(dir.path(), "other", Some("a"), None);
    let legacy = |ms| row(ms, "event_msg", json!({"type":"user_message"}));
    // 副本补全了第 1 毫秒的消息，但第 2 毫秒只有选区外消息的重放。
    append(&main, &(user(0, "before") + &legacy(1) + &legacy(2)));
    append(&copy, &(user(1, "current") + &user(2, "before")));
    append(&other, &legacy(1));
    let store = Store::memory().unwrap();
    let key = account("a").account_key;
    let query = |start, end| {
        let report = store
            .usage(dir.path(), "wsl", &key, TODAY + start..TODAY + end, 0)
            .unwrap();
        report.sessions.iter().map(|s| s.messages).sum::<i64>()
    };
    assert_eq!(query(1, 2), 2);
    assert_eq!(query(2, 3), 1);
    assert_eq!(query(0, 3), 4);
}

#[test]
fn repeated_responses_in_different_files_belong_to_exactly_one_interval() {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let path = log(dir.path(), "same", Some("a"), None);
    let copy = path.with_file_name("replayed.jsonl");
    fs::copy(&path, &copy).unwrap();
    append(&path, &tokens(12, "answer", 50));
    append(&copy, &tokens(150, "answer", 50));
    let store = Store::memory().unwrap();
    let key = account("a").account_key;
    let query = |start, end| {
        store
            .usage(dir.path(), "wsl", &key, TODAY + start..TODAY + end, 0)
            .unwrap()
    };
    assert_eq!(query(0, 100).sessions[0].total, 50);
    assert!(query(100, 200).sessions.is_empty());
    assert_eq!(query(0, 200).sessions[0].total, 50);
}
