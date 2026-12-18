use super::{account, append, log, row, Store, TODAY};
use limit_core::store::usage::UsageReport;
use serde_json::json;
use std::fs;

fn priced(ms: i64, id: &str, model: &str, input: i64, cached: i64, output: i64) -> String {
    response(ms, id, None, model, [input, cached, output], Some("plus"))
}

pub(super) fn response(
    ms: i64,
    id: &str,
    turn: Option<&str>,
    model: &str,
    [input, cached, output]: [i64; 3],
    plan: Option<&str>,
) -> String {
    let usage = json!({"total_tokens":input+output, "input_tokens":input,
        "cached_input_tokens":cached,"output_tokens":output,"reasoning_output_tokens":output/2});
    let record = row(
        ms,
        "token_usage_record",
        json!({"response_id":id,"turn_id":turn,"model":model,"usage":usage}),
    );
    let Some(plan) = plan else { return record };
    record
        + &row(
            ms + 1,
            "event_msg",
            json!({"type":"token_count",
        "rate_limits":{"limit_id":"codex","plan_type":plan},"info":{"last_token_usage":usage}}),
        )
}

#[test]
fn sol_and_terra_fit_together_and_only_their_prices_differ() {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let path = log(dir.path(), "main", Some("a"), None);
    let store = Store::memory().unwrap();
    let mut a = account("a");
    // 只用两款 6.1 训练，等价的输入各降 10 点，6.2 Sol 也应能估值。
    for t in 0..=2 {
        a.sample.recorded_at = TODAY / 1000 + t * 60;
        a.sample.remaining_percent = 100. - 10. * t as f64;
        store.record_for_source("wsl", &a, false).unwrap();
    }
    let terra = "gpt-6.1-terra";
    let sol = "gpt-6.1-sol";
    append(
        &path,
        &(priced(0, "a", sol, 1_000_000, 0, 0) + &priced(60_000, "b", terra, 2_000_000, 0, 0)),
    );
    for model in [terra, sol, "gpt-6.2-sol", "gpt-6.2-astra"] {
        append(
            &path,
            &priced(120_001, model, model, 1_000_000, 500_000, 20_000),
        );
    }
    let report = store
        .usage(
            dir.path(),
            "wsl",
            &a.account_key,
            TODAY + 120_000..TODAY + 121_000,
            0,
        )
        .unwrap();
    assert_eq!(report.calibration.samples, 2);
    let parts = &report.sessions[0].breakdown;
    let amount = |name: &str| {
        parts
            .iter()
            .find(|p| p.model.as_deref() == Some(name))
            .unwrap()
            .estimated_quota
    };
    assert_eq!(amount(sol), Some(6.25));
    assert_eq!(amount("gpt-6.2-sol"), amount(sol));
    assert_eq!(amount(terra), Some(3.125));
    assert_eq!(amount("gpt-6.2-astra"), None);
}

#[test]
fn estimates_use_independent_history_and_respect_model_agent_and_account_boundaries() {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let main = log(dir.path(), "main", Some("a"), None);
    let child = log(dir.path(), "child", Some("a"), Some("main"));
    let unknown = log(dir.path(), "legacy", None, None);
    let store = Store::memory().unwrap();
    let mut a = account("a");
    let astra = "gpt-6.2-astra";
    let sol = "gpt-6.2-sol";
    // 三段的真实消耗均为 10 点。权重分别为 (8,0)、(0,4)、(4,2)。
    for t in 0..=3 {
        a.sample.recorded_at = TODAY / 1000 + 60 * t;
        a.sample.remaining_percent = 100. - 10. * t as f64;
        store.record_for_source("wsl", &a, false).unwrap();
    }
    append(
        &main,
        &(priced(0, "a", astra, 1_000_000, 0, 0)
            + &priced(60_000, "b", sol, 2_000_000, 0, 0)
            + &priced(120_000, "c", astra, 500_000, 0, 0)
            + &priced(121_000, "d", sol, 1_000_000, 0, 0)
            + &priced(190_000, "e", "gpt-6.3-astra", 1_000_000, 500_000, 20_000)
            + &priced(190_010, "e", "gpt-6.3-astra", 1_000_000, 500_000, 20_000)
            + &priced(190_020, "f", "other", 500, 0, 0)),
    );
    append(&child, &priced(190_005, "z", sol, 500_000, 0, 0));
    append(&unknown, &priced(190_010, "u", sol, 500_000, 0, 0));
    let query = |start, end| {
        store
            .usage(
                dir.path(),
                "wsl",
                &a.account_key,
                TODAY + start..TODAY + end,
                0,
            )
            .unwrap()
    };
    let result = query(190_000, 191_000);
    assert_eq!(result.calibration.samples, 3);
    assert!(result.quota_used.is_none());
    let part = |name: &str| {
        result.sessions[0]
            .breakdown
            .iter()
            .find(|p| p.model.as_deref() == Some(name))
            .unwrap()
    };
    let newer = part("gpt-6.3-astra");
    assert_eq!(newer.cached, 500_000);
    assert_eq!(newer.estimated_tokens, 1_020_000);
    assert!((newer.estimated_quota.unwrap() - 5. * 1.25 / 3.).abs() < 1e-9);
    assert_eq!(part(sol).estimated_quota, Some(2.5));
    assert!(part("other").estimated_quota.is_none());
    assert!(result.unknown[0].breakdown[0].estimated_quota.is_none());
    let sum = |r: &UsageReport| {
        r.sessions[0]
            .breakdown
            .iter()
            .filter_map(|p| p.estimated_quota)
            .sum::<f64>()
    };
    assert!((sum(&query(0, 191_000)) - sum(&query(0, 190_000)) - sum(&result)).abs() < 1e-8);
}

#[test]
fn estimates_exclude_disconnections_and_incomplete_calibration_intervals() {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let main = log(dir.path(), "main", Some("a"), None);
    let store = Store::memory().unwrap();
    let mut a = account("a");
    for (t, remaining, gap) in [
        (0, 100., false),
        (1, 90., false),
        (2, 50., true),
        (3, 40., false),
        (4, 30., false),
    ] {
        a.sample.recorded_at = TODAY / 1000 + 60 * t;
        a.sample.remaining_percent = remaining;
        store.record_for_source("win", &a, gap).unwrap();
    }
    let model = "gpt-6.2-sol";
    for i in 0..=4 {
        append(
            &main,
            &priced(i * 60_000 + 1, &i.to_string(), model, 1_000_000, 0, 0),
        );
    }
    append(&main, &priced(121_000, "unknown", "other", 1_000_000, 0, 0));
    let query = || {
        store
            .usage(
                dir.path(),
                "win",
                &a.account_key,
                TODAY + 240_000..TODAY + 241_000,
                0,
            )
            .unwrap()
    };
    let valid = query();
    assert_eq!(valid.calibration.samples, 2);
    assert_eq!(valid.sessions[0].breakdown[0].estimated_quota, Some(10.));
    // 同一组合里只有总数的响应不影响其他响应的估值，但不算入覆盖率。
    append(
        &main,
        &row(
            240_002,
            "token_usage_record",
            json!({"response_id":"partial","model":model,"usage":{"total_tokens":700}}),
        ),
    );
    let partial = query();
    assert_eq!(partial.sessions[0].breakdown.len(), 1);
    let part = &partial.sessions[0].breakdown[0];
    assert_eq!(
        (part.total, part.estimated_tokens, part.estimated_quota),
        (1_000_700, 1_000_000, Some(10.))
    );
    append(
        &main,
        &row(
            182_000,
            "token_usage_record",
            json!({"response_id":"gap","usage":{"total_tokens":500}}),
        ),
    );
    let sparse = query();
    assert!(sparse.sessions[0].breakdown[0].estimated_quota.is_none());
    assert_eq!(sparse.sessions[0].total, 1_000_700);
}

/// 在副本上核对实际选区。既检查跨选区可加性，也检查每个模型的估值没有遗漏或重复。
#[test]
#[ignore = "需本机用量快照、对应日志和有校准记录的选区"]
fn compare_local_quota_estimates() {
    use std::{env, path::PathBuf, time::Instant};
    let home = PathBuf::from(env::var_os("CODEX_USAGE_HOME").unwrap());
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let db = dir.path().join("estimates.sqlite3");
    fs::copy(env::var_os("CODEX_USAGE_SNAPSHOT").unwrap(), &db).unwrap();
    let (source, key): (String, String) = rusqlite::Connection::open(&db)
        .unwrap()
        .query_row(
            "SELECT source_key,account_key FROM source_latest ORDER BY recorded_at DESC LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    let from: i64 = env::var("CODEX_USAGE_FROM_MS").unwrap().parse().unwrap();
    let to: i64 = env::var("CODEX_USAGE_TO_MS").unwrap().parse().unwrap();
    let store = Store::open(&db).unwrap();
    let query = |range| {
        let start = Instant::now();
        let report = store.usage(&home, &source, &key, range, 0).unwrap();
        let mut total = 0.;
        let mut covered = 0;
        let mut tokens = 0;
        let mut messages = 0;
        for s in &report.sessions {
            tokens += s.total;
            messages += s.messages;
            for part in &s.breakdown {
                assert!(part.estimated_tokens <= part.total);
                if let Some(q) = part.estimated_quota {
                    assert!(q.is_finite() && q > 0.);
                    total += q;
                    covered += part.estimated_tokens;
                }
            }
        }
        println!(
            "{:?}，校准 {} 段，会话 {}，消息 {messages}，覆盖 {covered}/{tokens}，估算 {total:.4}，观测 {:?}，不完整 {}",
            start.elapsed(),
            report.calibration.samples,
            report.sessions.len(),
            report.quota_used,
            report.incomplete
        );
        (total, covered, tokens, messages)
    };
    let all = query(from..to);
    let mid = (from + to) / 2;
    let first = query(from..mid);
    let second = query(mid..to);
    assert!(all.0 > 0. && (all.0 - first.0 - second.0).abs() < 1e-8);
    assert_eq!((all.1, all.2), (first.1 + second.1, first.2 + second.2));
    assert_eq!(all.3, first.3 + second.3);
    // 套餐归属和模型支持范围独立。即使旧模型不可估，也能核对历史切换边界。
    let conn = rusqlite::Connection::open(&db).unwrap();
    let mut stmt = conn
        .prepare(
            "SELECT coalesce(e.plan_type,'未匹配'),count(*),
                datetime(min(e.at_ms)/1000,'unixepoch','localtime'),
                datetime(max(e.at_ms)/1000,'unixepoch','localtime')
         FROM usage_events e JOIN usage_logs l ON e.log_id=l.id
         WHERE l.source_key=?1 AND json_extract(l.state,'$.account')=?2
           AND e.total>0 AND e.at_ms>=?3 AND e.at_ms<?4
         GROUP BY e.plan_type ORDER BY min(e.at_ms)",
        )
        .unwrap();
    let mut rows = stmt
        .query(rusqlite::params![source, key, from, to])
        .unwrap();
    while let Some(r) = rows.next().unwrap() {
        println!(
            "套餐 {}，索引响应 {} 条，{} 至 {}",
            r.get::<_, String>(0).unwrap(),
            r.get::<_, i64>(1).unwrap(),
            r.get::<_, String>(2).unwrap(),
            r.get::<_, String>(3).unwrap()
        );
    }
}

#[test]
fn identical_model_proportions_cannot_borrow_a_fit_from_another_source() {
    let store = Store::memory().unwrap();
    let mut a = account("a");
    let first = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let second = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let wsl = log(first.path(), "main", Some("a"), None);
    let win = log(second.path(), "main", Some("a"), None);
    for i in 0..=3 {
        a.sample.recorded_at = TODAY / 1000 + 60 * i;
        a.sample.remaining_percent = 100. - 10. * i as f64;
        store.record_for_source("wsl", &a, false).unwrap();
        let event = priced(i * 60_000, &i.to_string(), "gpt-6.2-astra", 1_000_000, 0, 0);
        append(&wsl, &event);
        append(
            &win,
            &(event
                + &priced(
                    i * 60_000,
                    &format!("sol-{i}"),
                    "gpt-6.2-sol",
                    3_000_000,
                    0,
                    0,
                )),
        );
    }
    let range = TODAY..TODAY + 10;
    let known = store
        .usage(first.path(), "wsl", &a.account_key, range.clone(), 0)
        .unwrap();
    assert_eq!(known.sessions[0].breakdown[0].estimated_quota, Some(10.));
    let mixed = store
        .usage(second.path(), "win", &a.account_key, range, 0)
        .unwrap();
    assert_eq!(mixed.calibration.samples, 3);
    assert!(mixed
        .calibration
        .rates
        .iter()
        .all(|r| r.coefficient.is_none()));
    assert_eq!(mixed.sessions[0].total, 4_000_000);
}
