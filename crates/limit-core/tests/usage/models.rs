use super::{account, append, log, row, tokens, user, Store, TODAY};
use limit_core::store::usage::UsageSession;
use serde_json::{json, Value};
use std::fs;

fn context(ms: i64, turn: &str, model: Option<&str>, effort: Option<&str>) -> String {
    row(
        ms,
        "turn_context",
        json!({"turn_id":turn, "model":model, "effort":effort}),
    )
}

fn in_turn(line: String, turn: &str, model: Option<&str>) -> String {
    let mut value: Value = serde_json::from_str(&line).unwrap();
    value["payload"]["turn_id"] = json!(turn);
    if let Some(model) = model {
        value["payload"]["model"] = json!(model);
    }
    format!("{value}\n")
}

// 每个组合只返回一行，消息、Token 和子代理消耗必须同时对齐。
fn check(row: &UsageSession, model: Option<&str>, effort: Option<&str>, expected: (i64, i64, i64)) {
    let mut matches = row
        .breakdown
        .iter()
        .filter(|p| p.model.as_deref() == model && p.effort.as_deref() == effort);
    let part = matches.next().unwrap();
    assert_eq!((part.messages, part.total, part.agent_tokens), expected);
    assert!(matches.next().is_none());
    let totals = row.breakdown.iter().fold((0, 0, 0), |(m, t, a), p| {
        (m + p.messages, t + p.total, a + p.agent_tokens)
    });
    assert_eq!(totals, (row.messages, row.total, row.agent_tokens));
}

#[test]
fn splits_turns_and_preserves_response_model_and_child_settings() {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let main = log(dir.path(), "main", Some("a"), None);
    let child = log(dir.path(), "child", Some("a"), Some("main"));
    let store = Store::memory().unwrap();
    let key = account("a").account_key;
    let model = Some("model-a");
    let high = Some("high");
    append(
        &main,
        &(context(-20, "one", model, high)
            + &in_turn(user(-10, "old"), "one", None)
            + &in_turn(tokens(0, "x", 10), "one", None)
            + &context(1, "two", model, Some("xhigh"))
            + &in_turn(user(2, "new"), "two", None)
            + &in_turn(tokens(3, "y", 20), "two", Some("model-b"))
            + &in_turn(tokens(5, "z", 30), "two", None)
            + &in_turn(tokens(6, "x", 10), "one", None)
            + &in_turn(tokens(7, "late", 12), "one", None)),
    );
    append(
        &child,
        &(context(0, "one", Some("model-c"), Some("low"))
            + &in_turn(tokens(2, "agent", 14), "one", None)
            + &context(3, "other", model, high)
            + &in_turn(tokens(4, "shared", 19), "other", None)),
    );
    let result = store
        .usage(dir.path(), "wsl", &key, TODAY..TODAY + 8, 0)
        .unwrap();
    assert_eq!(result.sessions.len(), 1);
    let s = &result.sessions[0];
    assert_eq!((s.messages, s.total, s.agent_tokens), (1, 105, 33));
    assert_eq!((s.first_ms, s.last_ms), (TODAY, TODAY + 7));
    assert_eq!(s.breakdown.len(), 4);
    check(s, model, high, (0, 41, 19));
    check(s, model, Some("xhigh"), (1, 30, 0));
    check(s, Some("model-b"), Some("xhigh"), (0, 20, 0));
    check(s, Some("model-c"), Some("low"), (0, 14, 14));
    let earlier = store
        .usage(dir.path(), "wsl", &key, TODAY - 20..TODAY, 0)
        .unwrap();
    check(&earlier.sessions[0], model, high, (1, 0, 0));
}

#[test]
fn late_context_survives_restarts_without_inventing_missing_fields() {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let path = log(dir.path(), "main", None, None);
    let db = dir.path().join("weekly.sqlite3");
    let query = || {
        Store::open(&db)
            .unwrap()
            .usage(dir.path(), "wsl", "a", TODAY..TODAY + 10, 0)
            .unwrap()
    };
    append(
        &path,
        &(in_turn(tokens(1, "r1", 35), "t1", None) + &context(2, "t2", None, Some("high"))),
    );
    check(&query().unknown[0], None, None, (0, 35, 0));
    append(
        &path,
        &(in_turn(tokens(3, "r2", 25), "t2", None)
            + &in_turn(user(4, "m"), "other", None)
            + &in_turn(tokens(5, "r3", 10), "absent", Some("model-b"))
            + &context(11, "t1", Some("model-a"), Some("low"))),
    );
    let result = query();
    assert!(result.sessions.is_empty());
    let s = &result.unknown[0];
    assert!(!s.incomplete);
    check(s, Some("model-a"), Some("low"), (0, 35, 0));
    check(s, None, Some("high"), (0, 25, 0));
    check(s, Some("model-b"), None, (0, 10, 0));
    check(s, None, None, (1, 0, 0));
}

#[test]
fn legacy_events_follow_only_an_open_turn() {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let path = log(dir.path(), "old", None, None);
    let db = dir.path().join("weekly.sqlite3");
    let query = || {
        Store::open(&db)
            .unwrap()
            .usage(dir.path(), "wsl", "a", TODAY..TODAY + 10, 0)
            .unwrap()
    };
    append(
        &path,
        &(row(0, "event_msg", json!({"type":"task_started","turn_id":"t"}))
            + &row(1, "event_msg", json!({"type":"user_message"}))
            + &context(2, "t", Some("one"), Some("medium"))),
    );
    check(&query().unknown[0], Some("one"), Some("medium"), (1, 0, 0));
    append(
        &path,
        &(row(
            3,
            "event_msg",
            json!({"type":"token_count","info":{
                "total_token_usage":{"total_tokens":150},"last_token_usage":{"total_tokens":150}
            }}),
        ) + &row(
            4,
            "event_msg",
            json!({"type":"task_complete","turn_id":"t"}),
        ) + &row(5, "event_msg", json!({"type":"user_message"}))),
    );
    let report = query();
    check(&report.unknown[0], Some("one"), Some("medium"), (1, 150, 0));
    check(&report.unknown[0], None, None, (1, 0, 0));
}

#[test]
fn existing_checkpoints_backfill_unchanged_files_once_per_source() {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let path = log(dir.path(), "main", Some("a"), None);
    let db = dir.path().join("weekly.sqlite3");
    append(
        &path,
        &(context(-1, "t", Some("one"), Some("medium")) + &in_turn(tokens(1, "x", 50), "t", None)),
    );
    let a = account("a");
    let meta = fs::metadata(path).unwrap();
    let modified = meta
        .modified()
        .unwrap()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos() as i64;
    // 0.1.25 已保存完整的读取位置和未拆分的事件。模拟两个独立来源都读到文件末尾。
    let old = rusqlite::Connection::open(&db).unwrap();
    old.execute_batch("CREATE TABLE usage_logs (
        id INTEGER PRIMARY KEY,source_key TEXT,filename TEXT,modified INTEGER,position INTEGER,
        guard BLOB,state TEXT,UNIQUE(source_key,filename));
        CREATE TABLE usage_events(log_id INTEGER,event_key TEXT,at_ms INTEGER,message INTEGER,
          missing INTEGER,total INTEGER,input INTEGER,cached INTEGER,output INTEGER,reasoning INTEGER,
          PRIMARY KEY(log_id,event_key)) WITHOUT ROWID;
        CREATE TABLE preferences(id INTEGER PRIMARY KEY,value TEXT);
        INSERT INTO preferences VALUES(1,'{\"locked\":true}');").unwrap();
    for (id, source) in [(1, "wsl"), (2, "win")] {
        old.execute("INSERT INTO usage_logs VALUES(?1,?2,'rollout-main.jsonl',?3,?4,X'',?5)",
            rusqlite::params![id,source,modified,meta.len() as i64,json!({"thread":"main","account":a.account_key,"included":true,"has_responses":true,"forked":false}).to_string()]).unwrap();
        old.execute(
            "INSERT INTO usage_events VALUES(?1,'r:x',?2,0,0,50,47,2,3,1)",
            rusqlite::params![id, TODAY + 1],
        )
        .unwrap();
    }
    drop(old);
    let query = |source| {
        Store::open(&db)
            .unwrap()
            .usage(dir.path(), source, &a.account_key, TODAY..TODAY + 10, 0)
            .unwrap()
    };
    let first = query("wsl");
    check(&first.sessions[0], Some("one"), Some("medium"), (0, 50, 0));
    let connection = rusqlite::Connection::open(&db).unwrap();
    connection
        .execute_batch(
            "CREATE TRIGGER reject_reindex BEFORE INSERT ON usage_events WHEN NEW.log_id=1
        BEGIN SELECT RAISE(ABORT,'unchanged log reindexed'); END;",
        )
        .unwrap();
    drop(connection);
    check(
        &query("wsl").sessions[0],
        Some("one"),
        Some("medium"),
        (0, 50, 0),
    );
    check(
        &query("win").sessions[0],
        Some("one"),
        Some("medium"),
        (0, 50, 0),
    );
    assert!(Store::open(&db).unwrap().preferences().unwrap().locked);
}

/// 从显式指定的 0.1.25 单实例数据库快照验证原位升级。用副本读入原实例日志，不操作运行中的数据库。
#[test]
#[ignore = "需设置 CODEX_USAGE_SNAPSHOT 和 CODEX_USAGE_HOME，原日志应仍然可读"]
fn migrate_local_snapshot_and_compare_events() {
    use rusqlite::Connection;
    use std::{env, path::PathBuf, time::Instant};
    let source_db = PathBuf::from(env::var_os("CODEX_USAGE_SNAPSHOT").unwrap());
    let home = PathBuf::from(env::var_os("CODEX_USAGE_HOME").unwrap());
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let db = dir.path().join("upgrade.sqlite3");
    fs::copy(&source_db, &db).unwrap();
    let prior = Connection::open(&db).unwrap();
    let (source,key,from,to):(String,String,i64,i64)=prior.query_row(
        "SELECT l.source_key,s.account_key,min(e.at_ms),max(e.at_ms)
         FROM usage_logs l JOIN source_latest s USING(source_key) JOIN usage_events e ON l.id=e.log_id
         GROUP BY l.source_key ORDER BY count(*) DESC LIMIT 1",[],
        |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap();
    drop(prior);
    for _ in 0..2 {
        let store = Store::open(&db).unwrap();
        let start = Instant::now();
        let report = store
            .usage(&home, &source, &key, from..to + 1, from)
            .unwrap();
        assert!(!report.sessions.is_empty());
        let mut switches = 0;
        for row in report.sessions.iter().chain(&report.unknown) {
            let mut sums = (0, 0, 0);
            for part in &row.breakdown {
                sums.0 += part.messages;
                sums.1 += part.total;
                sums.2 += part.agent_tokens;
            }
            assert_eq!(sums, (row.messages, row.total, row.agent_tokens));
            if row.breakdown.len() > 1 {
                switches += 1;
            }
        }
        println!(
            "读取耗时 {:?}，会话 {}，多组合会话 {}",
            start.elapsed(),
            report.sessions.len(),
            switches
        );
    }
    let current = Connection::open(&db).unwrap();
    current
        .execute("ATTACH DATABASE ?1 AS prior", [source_db.to_str().unwrap()])
        .unwrap();
    let differences: i64 = current
        .query_row(
            "SELECT count(*) FROM (
            SELECT log_id,event_key,at_ms,message,missing,total,input,cached,output,reasoning
            FROM prior.usage_events
            EXCEPT SELECT log_id,event_key,at_ms,message,missing,total,input,cached,output,reasoning
            FROM main.usage_events
         )",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(differences, 0);
    for statement in [
        "SELECT count(*) FROM (
            SELECT account_key,recorded_at,remaining_percent,resets_at,window_minutes,
                   segment_start,poll_interval_secs,last_at,last_resets_at FROM prior.samples
            EXCEPT
            SELECT account_key,recorded_at,remaining_percent,resets_at,window_minutes,
                   segment_start,poll_interval_secs,last_at,last_resets_at FROM main.samples
        )",
        "SELECT count(*) FROM (SELECT * FROM prior.preferences EXCEPT SELECT * FROM main.preferences)",
    ]{
        assert_eq!(current.query_row(statement,[],|r|r.get::<_,i64>(0)).unwrap(),0);
    }
    // 旧版没有索引压缩日志。只允许此前不在快照中的压缩文件带来额外事件。
    let (old, now, backfilled): (i64, i64, i64) = current
        .query_row(
            "SELECT (SELECT count(*) FROM prior.usage_events), count(*),
                    count(*) FILTER (WHERE l.filename GLOB '*.jsonl.zst' AND
                        l.id NOT IN (SELECT id FROM prior.usage_logs))
             FROM main.usage_events e JOIN main.usage_logs l ON l.id=e.log_id
             WHERE e.at_ms BETWEEN ?1 AND ?2",
            [from, to],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(old + backfilled, now);
    println!("原有事件 {old} 条全部一致，压缩日志补入 {backfilled} 条");
}

#[test]
fn optional_metadata_cannot_drop_usage_or_the_other_dimension() {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let path = log(dir.path(), "main", Some("a"), None);
    let bad_effort = row(
        0,
        "turn_context",
        json!({"turn_id":"one","model":"m","effort":{"opaque":1}}),
    );
    let bad_model = row(
        1,
        "token_usage_record",
        json!({"turn_id":"one","model":42,"response_id":"r1","usage":{"total_tokens":20}}),
    );
    let escaped = in_turn(tokens(2, "r2", 50), "one", Some("vendor/model"))
        .replace("vendor/model", r"vendor\/model");
    append(&path, &(bad_effort + &bad_model + &escaped));
    let report = Store::memory()
        .unwrap()
        .usage(
            dir.path(),
            "wsl",
            &account("a").account_key,
            TODAY..TODAY + 10,
            0,
        )
        .unwrap();
    assert!(!report.incomplete);
    let s = &report.sessions[0];
    check(s, Some("m"), None, (0, 20, 0));
    check(s, Some("vendor/model"), None, (0, 50, 0));
}

#[test]
fn copy_can_supply_context_but_not_duplicate_a_response() {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let path = log(dir.path(), "main", Some("a"), None);
    let copy = path.with_file_name("copy.jsonl");
    fs::copy(&path, &copy).unwrap();
    append(&path, &in_turn(tokens(0, "same", 25), "t", None));
    append(
        &copy,
        &(in_turn(tokens(3, "same", 25), "t", None) + &context(4, "t", Some("a"), Some("high"))),
    );
    let store = Store::memory().unwrap();
    let report = store
        .usage(
            dir.path(),
            "wsl",
            &account("a").account_key,
            TODAY..TODAY + 2,
            0,
        )
        .unwrap();
    check(&report.sessions[0], Some("a"), Some("high"), (0, 25, 0));
}

#[test]
fn old_context_is_retained_only_when_still_needed() {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let path = log(dir.path(), "main", Some("a"), None);
    let db = dir.path().join("weekly.sqlite3");
    let store = Store::open(&db).unwrap();
    let key = account("a").account_key;
    append(
        &path,
        &(context(-1100, "expired", Some("earlier"), None)
            + &in_turn(tokens(-1050, "old", 50), "expired", None)
            + &context(-1000, "active", Some("current"), Some("medium"))
            + &in_turn(tokens(1, "new", 30), "active", None)),
    );
    let report = store
        .usage(dir.path(), "wsl", &key, TODAY..TODAY + 10, TODAY)
        .unwrap();
    check(
        &report.sessions[0],
        Some("current"),
        Some("medium"),
        (0, 30, 0),
    );
    let count = || {
        rusqlite::Connection::open(&db)
            .unwrap()
            .query_row("SELECT count(*) FROM usage_turns", [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap()
    };
    assert_eq!(count(), 1);
    store.prune(TODAY / 1000).unwrap();
    assert_eq!(count(), 1);
    store.prune(TODAY / 1000 + 1).unwrap();
    assert_eq!(count(), 0);
}
