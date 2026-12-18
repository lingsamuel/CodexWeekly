use super::{account, append, log, row, Store, TODAY};
use serde_json::{json, Value};
use std::{fs, path::Path};

const SOL: &str = "gpt-6.2-sol";
const FROM: i64 = 1792545002505 - TODAY;

fn main_log(dir: &Path) -> std::path::PathBuf {
    let file = log(dir, "main", Some("a"), None);
    let mut header: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
    header["payload"]["originator"] = json!("codex-tui");
    fs::write(&file, format!("{header}\n")).unwrap();
    file
}

fn start(ms: i64, turn: &str, model: &str, effort: &str) -> String {
    row(
        ms,
        "event_msg",
        json!({"type":"task_started","turn_id":turn}),
    ) + &row(
        ms,
        "turn_context",
        json!({"turn_id":turn,"model":model,"effort":effort}),
    ) + &row(
        ms,
        "event_msg",
        json!({"type":"item_completed","turn_id":turn,"item":{"type":"UserMessage","id":turn}}),
    )
}

fn finish(ms: i64, turn: &str) -> String {
    row(
        ms,
        "event_msg",
        json!({"type":"task_complete","turn_id":turn}),
    )
}

fn request(ms: i64, turn: &str, id: &str, input: i64, cached: i64, plan: &str) -> String {
    let usage = json!({"total_tokens":input+100,"input_tokens":input,"cached_input_tokens":cached,"output_tokens":100,"reasoning_output_tokens":70});
    row(
        ms,
        "token_usage_record",
        json!({"turn_id":turn,"response_id":id,"usage":usage}),
    ) + &row(
        ms,
        "event_msg",
        json!({"type":"token_count","rate_limits":{"plan_type":plan},"info":{"last_token_usage":usage}}),
    )
}

// 两段样本各 10 点，定出每百万普通输入 10 点。校准响应均在承诺日期前。
fn calibrated(dir: &Path) -> Store {
    let store = Store::memory().unwrap();
    let mut a = account("a");
    a.plan_type = Some("pro".into());
    let path = log(dir, "calibration", Some("a"), None);
    for t in 0..=2 {
        a.sample.recorded_at = TODAY / 1000 + t * 60;
        a.sample.remaining_percent = 100. - 10. * t as f64;
        store.record_for_source("wsl", &a, false).unwrap();
        if t < 2 {
            append(
                &path,
                &row(
                    t * 60000,
                    "token_usage_record",
                    json!({"response_id":t.to_string(),"model":SOL,"usage":{"input_tokens":1000000,"total_tokens":1000000}}),
                ),
            );
        }
    }
    // 单独覆盖续聊选区。快照迟到或不匹配时，采样只证明套餐，不能证明续聊优惠。
    for offset in [-1, 1] {
        a.sample.recorded_at = (TODAY + FROM) / 1000 + offset;
        store.record_for_source("wsl", &a, false).unwrap();
    }
    store
}

#[test]
fn resumes_across_files_and_checkpoints_only_once_without_changing_tokens() {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let path = main_log(dir.path());
    let next = path.with_file_name("next.jsonl");
    fs::copy(&path, &next).unwrap();
    let store = calibrated(dir.path());
    let query = |from, to| {
        store
            .usage(
                dir.path(),
                "wsl",
                &account("a").account_key,
                TODAY + from..TODAY + to,
                0,
            )
            .unwrap()
    };
    append(
        &path,
        &(start(FROM, "prev", SOL, "high")
            + &request(FROM + 1, "prev", "a", 40000, 0, "pro")
            + &request(FROM + 2, "prev", "b", 100000, 0, "pro")
            + &finish(FROM + 3, "prev")),
    );
    append(&next, &start(FROM + 4, "next", SOL, "high"));
    let first = request(FROM + 5, "next", "c", 101000, 20000, "pro");
    let (usage, plan) = first.split_once('\n').unwrap();
    append(&next, &format!("{usage}\n"));
    let amount = |from, to| {
        query(from, to).sessions[0].breakdown[0]
            .estimated_quota
            .unwrap()
    };
    assert!((amount(FROM + 5, FROM + 6) - 0.825).abs() < 1e-10);
    append(
        &next,
        &(plan.to_owned() + &first + &request(FROM + 6, "next", "d", 110000, 0, "pro")),
    );
    let result = query(FROM + 5, FROM + 6);
    let s = &result.sessions[0];
    assert_eq!(
        (s.input, s.cached, s.output, s.reasoning, s.total),
        (101000, 20000, 100, 70, 101100)
    );
    assert!((s.breakdown[0].estimated_quota.unwrap() - 0.065).abs() < 1e-10);
    assert!((amount(FROM + 6, FROM + 7) - 1.105).abs() < 1e-10);
    assert!((amount(FROM, FROM + 7) - amount(FROM, FROM + 5) - 1.17).abs() < 1e-10);
}

#[test]
fn calibration_uses_the_same_resume_weight_as_selection() {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let path = main_log(dir.path());
    let store = Store::memory().unwrap();
    let mut a = account("a");
    for t in 0..=2 {
        a.sample.recorded_at = (TODAY + FROM) / 1000 + t * 60;
        a.sample.remaining_percent = 100. - 10. * t as f64;
        store.record_for_source("wsl", &a, false).unwrap();
        if t < 2 {
            let ms = FROM + t * 60000;
            let prev = format!("prev{t}");
            let next = format!("next{t}");
            append(
                &path,
                &(start(ms, &prev, SOL, "high")
                    + &request(ms + 1, &prev, &prev, 100000, 0, "pro")
                    + &finish(ms + 2, &prev)
                    + &start(ms + 3, &next, SOL, "high")
                    + &request(ms + 4, &next, &next, 100000, 0, "pro")),
            );
        }
    }
    let q = store
        .usage(
            dir.path(),
            "wsl",
            &a.account_key,
            TODAY + FROM + 4..TODAY + FROM + 5,
            0,
        )
        .unwrap();
    assert_eq!(q.calibration.samples, 2);
    assert!(
        (q.sessions[0].breakdown[0].estimated_quota.unwrap() - 10. * 5500. / 106000.).abs() < 1e-9
    );
}

#[test]
fn an_unconfirmed_or_interrupted_prefix_keeps_the_original_price() {
    for case in [
        "before",
        "announced",
        "shrink",
        "compacted",
        "rollback",
        "aborted",
        "other model",
        "other effort",
        "no cache field",
        "missing",
        "mismatched snapshot",
        "different plan",
        "windows",
        "fork",
        "other client",
        "child",
        "no user",
    ] {
        let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        let path = main_log(dir.path());
        let store = calibrated(dir.path());
        let mut header: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        match case {
            "fork" => header["payload"]["forked_from_id"] = json!("prior"),
            "other client" => header["payload"]["originator"] = json!("desktop"),
            "child" => {
                log(dir.path(), "parent", Some("a"), None);
                header["payload"]["parent_thread_id"] = json!("parent");
            }
            _ => {}
        }
        fs::write(&path, format!("{header}\n")).unwrap();
        let ms = FROM - i64::from(case == "before");
        let model = if case == "other model" {
            "gpt-6.2-astra"
        } else {
            SOL
        };
        let effort = if case == "other effort" {
            "medium"
        } else {
            "high"
        };
        let previous = if case == "shrink" { 105000 } else { 100000 };
        append(
            &path,
            &(start(ms - 5, "old", model, effort)
                + &request(ms - 4, "old", "old", previous, 0, "pro")),
        );
        let barrier = match case {
            "compacted" => row(ms - 2, "compacted", json!({})),
            "rollback" => row(
                ms - 2,
                "event_msg",
                json!({"type":"thread_rolled_back","num_turns":1}),
            ),
            "missing" => "{bad json}\n".to_owned(),
            _ => String::new(),
        };
        if case == "aborted" {
            append(
                &path,
                &row(
                    ms - 3,
                    "event_msg",
                    json!({"type":"turn_aborted","turn_id":"old"}),
                ),
            );
        } else {
            append(&path, &finish(ms - 3, "old"));
        }
        append(&path, &barrier);
        let mut begin = start(ms - 1, "new", SOL, "high");
        if case == "no user" {
            begin = begin.lines().take(2).collect::<Vec<_>>().join("\n") + "\n";
        }
        append(&path, &begin);
        let plan = if case == "different plan" {
            "plus"
        } else {
            "pro"
        };
        let pair = request(ms, "new", "new", 101000, 0, plan);
        let mut lines = pair
            .lines()
            .map(|s| serde_json::from_str::<Value>(s).unwrap())
            .collect::<Vec<_>>();
        if case == "no cache field" {
            lines[0]["payload"]["usage"]
                .as_object_mut()
                .unwrap()
                .remove("cached_input_tokens");
        }
        if case == "mismatched snapshot" {
            lines[1]["payload"]["info"]["last_token_usage"]["input_tokens"] = json!(99999);
        }
        append(&path, &format!("{}\n{}\n", lines[0], lines[1]));
        let source = if case == "windows" { "windows" } else { "wsl" };
        let report = store
            .usage(
                dir.path(),
                source,
                &account("a").account_key,
                TODAY + ms..TODAY + ms + 1,
                0,
            )
            .unwrap();
        let part = &report.sessions[0].breakdown[0];
        let expected = match case {
            "announced" => 0.065,
            "different plan" => 1.015 * 20.,
            _ => 1.015,
        };
        assert_eq!(part.total, 101100, "{case}");
        assert!(
            (part.estimated_quota.unwrap() - expected).abs() < 1e-10,
            "{case}"
        );
    }
}

#[test]
fn duplicate_file_cannot_cancel_or_multiply_the_resume_discount() {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let path = main_log(dir.path());
    let store = calibrated(dir.path());
    append(
        &path,
        &(start(FROM, "prev", SOL, "high")
            + &request(FROM + 1, "prev", "old", 100000, 0, "pro")
            + &finish(FROM + 2, "prev")
            + &start(FROM + 3, "next", SOL, "high")
            + &request(FROM + 4, "next", "new", 101000, 0, "pro")),
    );
    fs::copy(&path, path.with_file_name("copy.jsonl")).unwrap();
    let q = store
        .usage(
            dir.path(),
            "wsl",
            &account("a").account_key,
            TODAY + FROM + 4..TODAY + FROM + 5,
            0,
        )
        .unwrap();
    let s = &q.sessions[0];
    assert_eq!(s.total, 101100);
    assert!((s.breakdown[0].estimated_quota.unwrap() - 0.065).abs() < 1e-9);
}

#[test]
fn a_response_after_compaction_establishes_a_new_baseline() {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let path = main_log(dir.path());
    let store = calibrated(dir.path());
    append(
        &path,
        &(start(FROM, "prev", SOL, "high")
            + &request(FROM + 1, "prev", "old", 100000, 0, "pro")
            + &row(FROM + 2, "compacted", json!({}))
            + &request(FROM + 3, "prev", "after", 20000, 0, "pro")
            + &finish(FROM + 4, "prev")
            + &start(FROM + 5, "next", SOL, "high")
            + &request(FROM + 6, "next", "new", 101000, 0, "pro")),
    );
    let q = store
        .usage(
            dir.path(),
            "wsl",
            &account("a").account_key,
            TODAY + FROM + 6..TODAY + FROM + 7,
            0,
        )
        .unwrap();
    assert!((q.sessions[0].breakdown[0].estimated_quota.unwrap() - 0.825).abs() < 1e-9);
}
