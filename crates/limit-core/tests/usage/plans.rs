use super::{account, append, estimates::response, log, row, Store, TODAY};
use rusqlite::Connection;
use serde_json::json;
use std::fs;

fn sol(at: i64, id: &str, input: i64, plan: Option<&str>) -> String {
    response(at, id, None, "gpt-6.2-sol", [input, 0, 0], plan)
}

fn sample(store: &Store, sec: i64, remaining: f64, plan: Option<&str>, disconnected: bool) {
    let mut quota = account("a");
    quota.sample.recorded_at = TODAY / 1000 + sec;
    quota.sample.remaining_percent = remaining;
    quota.plan_type = plan.map(str::to_owned);
    store
        .record_for_source("wsl", &quota, disconnected)
        .unwrap();
}

#[test]
fn pro_100_uses_response_time_even_when_the_plan_id_stays_the_same() {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let path = log(dir.path(), "main", Some("a"), None);
    let store = Store::memory().unwrap();
    let change = chrono::DateTime::parse_from_rfc3339("2026-10-29T17:05:00Z")
        .unwrap()
        .timestamp_millis()
        - TODAY;
    for t in 0..=3 {
        sample(
            &store,
            change / 1000 - 90 + 60 * t,
            100. - 10. * t as f64,
            Some("prolite"),
            false,
        );
    }
    // 校准两端依赖连续采样。跨界段同一会话同一模型，不能合并后套一个倍率。
    append(
        &path,
        &(sol(change - 60_000, "a", 2_500_000, None)
            + &sol(change - 1, "before", 1_000_000, Some("prolite"))
            + &sol(change, "after", 1_000_000, Some("prolite"))
            + &sol(change + 60_000, "b", 5_000_000, None)),
    );
    let query = |start, end| {
        store
            .usage(
                dir.path(),
                "wsl",
                &account("a").account_key,
                TODAY + change + start..TODAY + change + end,
                0,
            )
            .unwrap()
    };
    let report = query(-1, 1);
    assert_eq!(report.calibration.samples, 2);
    assert_eq!(report.sessions[0].breakdown.len(), 1);
    assert_eq!(report.sessions[0].breakdown[0].estimated_quota, Some(6.));
    assert_eq!(
        query(-1, 0).sessions[0].breakdown[0].estimated_quota,
        Some(4.)
    );
    assert_eq!(
        query(0, 1).sessions[0].breakdown[0].estimated_quota,
        Some(2.)
    );
    let basis = serde_json::to_value(&report.calibration).unwrap();
    assert!(basis["plans"]
        .as_array()
        .unwrap()
        .iter()
        .any(|p| p["name"] == "Pro 100" && p["untilMs"] == TODAY + change && p["multiplier"] == 5));
}

fn turn_response(at: i64, id: &str, turn: &str, plan: Option<&str>) -> String {
    response(at, id, Some(turn), "gpt-6.2-sol", [1_000_000, 0, 0], plan)
}

#[test]
fn direct_neighbors_outside_the_selection_restore_a_sample_until_evidence_changes() {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let path = log(dir.path(), "main", Some("a"), None);
    let db = dir.path().join("estimate.sqlite3");
    let store = Store::open(&db).unwrap();
    for t in 0..=2 {
        sample(&store, t * 60, 100. - 10. * t as f64, None, false);
    }
    let query = || {
        store
            .usage(
                dir.path(),
                "wsl",
                &account("a").account_key,
                TODAY + 20..TODAY + 21,
                0,
            )
            .unwrap()
    };
    append(
        &path,
        &(turn_response(10, "left", "t", Some("pro"))
            + &turn_response(20, "mid", "t", None)
            + &row(21, "compacted", json!({}))),
    );
    assert_eq!(query().sessions[0].breakdown[0].estimated_quota, None);
    append(
        &path,
        &(turn_response(30, "right", "t", Some("pro"))
            + &sol(60_001, "cal", 3_000_000, Some("pro"))),
    );
    let report = query();
    assert_eq!(report.calibration.samples, 2);
    let part = &report.sessions[0].breakdown[0];
    assert_eq!((part.total, part.estimated_tokens), (1_000_000, 1_000_000));
    assert!((part.estimated_quota.unwrap() - 10. / 3.).abs() < 1e-9);
    let conn = Connection::open(&db).unwrap();
    assert!(conn
        .query_row(
            "SELECT plan_type FROM usage_events WHERE event_key='r:mid'",
            [],
            |r| r.get::<_, Option<String>>(0)
        )
        .unwrap()
        .is_none());
    let copy = path.with_file_name("copy.jsonl");
    fs::copy(&path, &copy).unwrap();
    assert_eq!(query().calibration.samples, 2);
    let text = fs::read_to_string(&copy).unwrap();
    fs::write(&copy, text.replacen("\"pro\"", "\"plus\"", 1)).unwrap();
    let conflict = query();
    assert_eq!(conflict.calibration.samples, 1);
    assert_eq!(conflict.sessions[0].breakdown[0].estimated_tokens, 0);
}

#[test]
fn isolated_missing_plan_requires_unambiguous_direct_neighbors_in_one_turn() {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let path = log(dir.path(), "main", Some("a"), None);
    let store = Store::memory().unwrap();
    for t in 0..=2 {
        sample(&store, t * 60, 100. - 10. * t as f64, None, false);
        if t < 2 {
            append(
                &path,
                &sol(t * 60_000, &format!("cal-{t}"), 1_000_000, Some("pro")),
            );
        }
    }
    let pro = Some("pro");
    // 旧采样无套餐。另取一段有明确切换记录的采样，不能被邻居覆盖。
    sample(&store, 140, 80., pro, false);
    sample(&store, 145, 80., None, false);
    sample(&store, 150, 80., Some("plus"), false);
    for (i, reason) in [
        "different",
        "unknown",
        "absent",
        "turn",
        "message",
        "two",
        "same time",
        "gap",
        "direct",
        "valid",
        "switch",
    ]
    .iter()
    .enumerate()
    {
        let start = if *reason == "switch" {
            145_000
        } else {
            130_000 + i as i64 * 100
        };
        let turn = i.to_string();
        let entry = |offset, id: &str, plan| {
            turn_response(start + offset, &format!("{turn}-{id}"), &turn, plan)
        };
        let mut events = entry(0, "a", pro);
        match *reason {
            "message" => events += &super::user(start + 5, "msg"),
            "two" => events += &entry(5, "missing", None),
            "same time" => events += &entry(0, "same", pro),
            "gap" => events += "{broken\n",
            _ => (),
        }
        events += &entry(
            10,
            "mid",
            match *reason {
                "unknown" => Some("unknown"),
                "direct" => Some("plus"),
                _ => None,
            },
        );
        events += &match *reason {
            "different" => entry(20, "b", Some("plus")),
            "absent" => sol(start + 20, "no-turn", 1_000_000, pro),
            "turn" => turn_response(start + 20, "changed", "another", pro),
            _ => entry(20, "b", pro),
        };
        append(&path, &events);
        let at = TODAY + start + 10;
        let report = store
            .usage(dir.path(), "wsl", &account("a").account_key, at..at + 1, 0)
            .unwrap();
        let part = &report.sessions[0].breakdown[0];
        let expected = match *reason {
            "valid" => Some(10.),
            "direct" => Some(200.),
            _ => None,
        };
        if let Some(amount) = expected {
            assert!(
                (part.estimated_quota.unwrap() - amount).abs() < 1e-9,
                "{reason}"
            );
        } else {
            assert_eq!(part.estimated_quota, None, "{reason}");
        }
        assert_eq!(
            part.estimated_tokens,
            if expected.is_some() { 1_000_000 } else { 0 },
            "{reason}"
        );
    }
}

#[test]
fn different_plans_share_a_fit_and_one_thread_keeps_each_responses_multiplier() {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let path = log(dir.path(), "main", Some("a"), None);
    let store = Store::memory().unwrap();
    // 旧采样没有套餐。10 月 11 日 Pro 100 尚未扩容，Pro 200 同样的下降需要四倍输入。
    for t in 0..=4 {
        sample(&store, t * 60, 100. - 10. * t as f64, None, false);
    }
    append(
        &path,
        &(sol(1, "a", 2_500_000, Some("prolite"))
            + &sol(60_001, "b", 10_000_000, Some("pro"))
            + &sol(120_001, "c", 1_000_000, Some("pro"))
            + &sol(120_010, "d", 1_000_000, Some("prolite"))
            + &sol(180_001, "unconfirmed", 1_000_000, None)),
    );
    let query = |start, end| {
        store
            .usage(
                dir.path(),
                "wsl",
                &account("a").account_key,
                TODAY + start..TODAY + end,
                0,
            )
            .unwrap()
    };
    let series = [("plus", 20.), ("prolite", 4.), ("pro", 1.), ("promax", 0.4)];
    for (i, (plan, _)) in series.iter().enumerate() {
        append(
            &path,
            &sol(250_000 + 10 * i as i64, plan, 1_000_000, Some(plan)),
        );
    }
    let report = query(250_000, 250_040);
    assert_eq!(
        report.calibration.samples, 2,
        "混合套餐和套餐不明的段不能参与拟合"
    );
    assert_eq!(report.calibration.rates[2].coefficient, Some(10.));
    assert_eq!(report.sessions.len(), 1);
    assert_eq!(report.sessions[0].breakdown.len(), 1);
    let part = &report.sessions[0].breakdown[0];
    assert_eq!((part.total, part.estimated_tokens), (4_000_000, 4_000_000));
    assert!((part.estimated_quota.unwrap() - 25.4).abs() < 1e-9);
    for (i, (_, amount)) in series.iter().enumerate() {
        let t = 250_000 + 10 * i as i64;
        assert_eq!(
            query(t, t + 10).sessions[0].breakdown[0].estimated_quota,
            Some(*amount)
        );
    }
    let mixed = query(120_000, 240_000);
    let part = &mixed.sessions[0].breakdown[0];
    assert_eq!(
        (part.total, part.estimated_tokens, part.estimated_quota),
        (3_000_000, 2_000_000, Some(5.))
    );
    assert_eq!(mixed.quota_used, Some(20.));
}

#[test]
fn sampled_plan_requires_two_continuous_matching_endpoints_and_never_overrides_a_snapshot() {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let path = log(dir.path(), "main", Some("a"), None);
    let store = Store::memory().unwrap();
    for (t, remaining, plan, gap) in [
        (0, 100., "prolite", false),
        (60, 90., "prolite", false),
        (120, 90., "pro", false),
        (180, 80., "pro", false),
        (240, 70., "pro", false),
        (300, 70., "pro", true),
        (360, 70., "pro", false),
        (420, 60., "prolite", false),
    ] {
        sample(&store, t, remaining, Some(plan), gap);
    }
    let key = account("a").account_key;
    let points = store.history(&key, 0, i64::MAX).unwrap();
    assert_eq!(points.len(), 8);
    assert_eq!(points[1].plan_type.as_deref(), Some("prolite"));
    assert_eq!(points[2].plan_type.as_deref(), Some("pro"));
    assert_eq!(points[1].segment, points[2].segment);
    assert_eq!(
        store
            .latest_for_source("wsl")
            .unwrap()
            .unwrap()
            .plan_type
            .as_deref(),
        Some("prolite")
    );
    append(
        &path,
        &(sol(1, "cal-1", 2_500_000, None)
            + &sol(120_000, "cal-2", 10_000_000, None)
            + &sol(180_001, "conflict", 1_000_000, Some("plus"))
            + &sol(330_000, "supported", 1_000_000, None)),
    );
    let query = |start, end| {
        store
            .usage(dir.path(), "wsl", &key, TODAY + start..TODAY + end, 0)
            .unwrap()
    };
    for (at, plan) in [
        (-10, None),
        (90_000, None),
        (270_000, None),
        (310_000, Some("business")),
        (320_000, Some("unknown")),
        (380_000, None),
        (430_000, None),
    ] {
        append(&path, &sol(at, &at.to_string(), 1_000_000, plan));
    }
    let report = query(-10, 440_000);
    assert_eq!(
        report.calibration.samples, 2,
        "有冲突或跨套餐下降的区间必须排除"
    );
    let part = &report.sessions[0].breakdown[0];
    assert_eq!(
        (part.total, part.estimated_tokens, part.estimated_quota),
        (21_500_000, 14_500_000, Some(41.))
    );
    assert_eq!(report.quota_used, Some(40.));
    assert_eq!(
        query(270_000, 330_000).sessions[0].breakdown[0].estimated_quota,
        None
    );
}

#[test]
fn missing_polls_do_not_override_direct_evidence_and_snapshots_stop_at_boundaries() {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let path = log(dir.path(), "main", Some("a"), None);
    let store = Store::memory().unwrap();
    for (t, remaining, plan) in [
        (0, 100., Some("pro")),
        (30, 95., None),
        (60, 90., Some("pro")),
        (90, 85., None),
        (120, 80., Some("pro")),
    ] {
        sample(&store, t, remaining, plan, false);
    }
    let pair = sol(121_000, "interrupted", 1_000_000, Some("plus"));
    let (record, snapshot) = pair.split_once('\n').unwrap();
    append(
        &path,
        &(sol(1, "a", 1_000_000, Some("pro"))
            + &sol(60_001, "b", 1_000_000, Some("pro"))
            + record
            + "\n"
            + &row(121_000, "event_msg", json!({"type":"turn_aborted"}))
            + snapshot
            + &sol(122_000, "mismatch", 500_000, None)
            + snapshot
            + &sol(123_000, "superseded", 1_000_000, None)
            + &sol(124_000, "latest", 1_000_000, Some("pro"))),
    );
    let report = store
        .usage(
            dir.path(),
            "wsl",
            &account("a").account_key,
            TODAY + 120_000..TODAY + 125_000,
            0,
        )
        .unwrap();
    assert_eq!(report.calibration.samples, 2);
    let part = &report.sessions[0].breakdown[0];
    assert_eq!((part.total, part.estimated_tokens), (3_500_000, 1_000_000));
    assert!((part.estimated_quota.unwrap() - 10.).abs() < 1e-9);
}

#[test]
fn version_three_reindexes_logs_and_preserves_history_and_pending_pairs_across_restarts() {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let db = dir.path().join("weekly.sqlite3");
    let main = log(dir.path(), "main", Some("a"), None);
    let child = log(dir.path(), "child", Some("a"), Some("main"));
    let key = account("a").account_key;
    let query = |store: &Store| {
        store
            .usage(dir.path(), "wsl", &key, TODAY + 120_000..TODAY + 130_000, 0)
            .unwrap()
    };
    let store = Store::open(&db).unwrap();
    for t in 0..=2 {
        sample(&store, t * 60, 100. - 10. * t as f64, None, false);
    }
    append(
        &main,
        &(sol(0, "a", 1_000_000, Some("plus")) + &sol(60_000, "b", 1_000_000, Some("plus"))),
    );
    let pair = sol(120_010, "agent", 1_000_000, Some("prolite"));
    let (record, snapshot) = pair.split_once('\n').unwrap();
    append(&child, &format!("{record}\n"));
    assert_eq!(query(&store).sessions[0].total, 1_000_000);
    drop(store);
    // 保留 v3 的非零文件断点与全部旧计数，强制重新读取从未变更的主日志。
    let conn = Connection::open(&db).unwrap();
    conn.execute_batch(
        "ALTER TABLE samples DROP COLUMN plan_type;
        ALTER TABLE source_latest DROP COLUMN plan_type;
        ALTER TABLE usage_events DROP COLUMN plan_type;
        UPDATE usage_logs SET state=json_remove(state,'$.pending_response');
        PRAGMA user_version=3;",
    )
    .unwrap();
    drop(conn);
    let store = Store::open(&db).unwrap();
    let before = query(&store);
    assert_eq!(before.calibration.samples, 2);
    assert_eq!(before.sessions[0].breakdown[0].estimated_quota, None);
    assert!(store
        .history(&key, 0, i64::MAX)
        .unwrap()
        .iter()
        .all(|p| p.plan_type.is_none()));
    assert_eq!(
        store.latest().unwrap().unwrap().sample.remaining_percent,
        80.
    );
    drop(store);
    append(&child, snapshot);
    let store = Store::open(&db).unwrap();
    let after = query(&store);
    assert_eq!(after.sessions[0].agent_tokens, 1_000_000);
    assert_eq!(after.sessions[0].breakdown[0].estimated_quota, Some(2.));
    let conn = Connection::open(&db).unwrap();
    assert_eq!(
        conn.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
            .unwrap(),
        4
    );
    assert_eq!(
        conn.query_row(
            "SELECT count(*) FROM usage_events WHERE plan_type IS NOT NULL",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        3
    );
}

#[test]
fn legacy_counters_and_compressed_copies_keep_only_confirmed_plan_evidence() {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let path = log(dir.path(), "main", Some("a"), None);
    let store = Store::memory().unwrap();
    for t in 0..=2 {
        sample(&store, t * 60, 100. - 10. * t as f64, None, false);
        if t < 2 {
            append(
                &path,
                &sol(t * 60_000, &t.to_string(), 1_000_000, Some("plus")),
            );
        }
    }
    let old = log(dir.path(), "old", Some("a"), None);
    append(
        &old,
        &(row(
            121_000,
            "turn_context",
            json!({"turn_id":"t","model":"gpt-6.2-sol"}),
        ) + &row(
            121_001,
            "event_msg",
            json!({"type":"token_count","turn_id":"t",
            "rate_limits":{"plan_type":"prolite"},"info":{"total_token_usage":{"total_tokens":1000000},
            "last_token_usage":{"total_tokens":1000000,"input_tokens":1000000,"cached_input_tokens":0,"output_tokens":0}}}),
        )),
    );
    let query = || {
        store
            .usage(
                dir.path(),
                "wsl",
                &account("a").account_key,
                TODAY + 120_000..TODAY + 125_000,
                0,
            )
            .unwrap()
    };
    let pair = sol(122_000, "replay", 1_000_000, Some("pro"));
    let (record, snapshot) = pair.split_once('\n').unwrap();
    append(&path, &format!("{record}\n"));
    let first = query();
    assert_eq!(
        first
            .sessions
            .iter()
            .filter_map(|s| s.breakdown[0].estimated_quota)
            .sum::<f64>(),
        2.
    );
    let mut copy = fs::read_to_string(&path).unwrap();
    copy.push_str(snapshot);
    fs::write(
        path.with_extension("jsonl.zst"),
        zstd::encode_all(copy.as_bytes(), 1).unwrap(),
    )
    .unwrap();
    let second = query();
    assert_eq!(
        second.sessions.iter().map(|s| s.total).sum::<i64>(),
        2_000_000
    );
    assert_eq!(
        second
            .sessions
            .iter()
            .filter_map(|s| s.breakdown[0].estimated_quota)
            .sum::<f64>(),
        2.5
    );
    // 第一份日志出现冲突，不能凭枚举顺序决定同一事件的套餐。
    append(&path, &snapshot.replace("\"pro\"", "\"promax\""));
    let conflict = query();
    assert_eq!(
        conflict
            .sessions
            .iter()
            .map(|s| s.breakdown[0].estimated_tokens)
            .sum::<i64>(),
        1_000_000
    );
}
