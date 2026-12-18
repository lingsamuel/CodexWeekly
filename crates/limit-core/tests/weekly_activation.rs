use limit_core::{
    quota::{ParsedQuota, QuotaSample, WEEK_MINUTES},
    store::{ActivationDecision, Store},
};

const WEEK: i64 = WEEK_MINUTES as i64 * 60;
const RESET: i64 = 1_797_221_100;

fn quota(account: &str, at: i64, remaining: f64, resets_at: i64) -> ParsedQuota {
    ParsedQuota {
        account_key: account.into(),
        personal_email_key: None,
        plan_type: None,
        sample: QuotaSample {
            recorded_at: at,
            remaining_percent: remaining,
            resets_at: Some(resets_at),
            window_minutes: WEEK_MINUTES,
        },
    }
}

fn rolling(account: &str, at: i64) -> ParsedQuota {
    quota(account, at, 100.0, at + WEEK - 1)
}

fn observe(store: &Store, source: &str, quota: &ParsedQuota) -> ActivationDecision {
    store.record_for_source(source, quota, false).unwrap();
    store.weekly_activation(quota).unwrap()
}

#[test]
fn natural_and_early_resets_are_detected_from_the_same_pattern() {
    for previous_reset in [RESET, RESET + 3 * 86400] {
        let store = Store::memory().unwrap();
        observe(
            &store,
            "windows",
            &quota("a", RESET - 18, 0.0, previous_reset),
        );
        assert_eq!(
            observe(&store, "windows", &rolling("a", RESET + 43)),
            ActivationDecision::CheckAgain
        );
        assert_eq!(
            observe(&store, "windows", &rolling("a", RESET + 104)),
            ActivationDecision::Send
        );
    }
}

#[test]
fn early_reset_survives_consumption_restart_and_source_change() {
    let directory = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let db = directory.path().join("weekly.sqlite3");
    let store = Store::open(&db).unwrap();
    // 12 月 12 日，旧周期的最后一次确认比新周期起点早 31 秒，首次看到满额晚 31 秒。
    let start = 1_797_048_111;
    let old_end = 1_797_584_915;
    for at in [start - 153, start - 31] {
        observe(&store, "wsl", &quota("a", at, 25.0, old_end));
    }
    let restored = quota("a", start + 31, 100.0, start + WEEK);
    observe(&store, "wsl", &restored);
    assert_eq!(store.early_weekly_reset_at(&restored).unwrap(), Some(start));
    observe(&store, "wsl", &quota("a", start + 92, 100.0, start + WEEK));
    drop(store);

    let store = Store::open(&db).unwrap();
    let cached = store.latest_for_source("wsl").unwrap().unwrap();
    assert_eq!(store.early_weekly_reset_at(&cached).unwrap(), Some(start));
    let used = quota("a", start + 160, 98.0, start + WEEK);
    observe(&store, "windows", &used);
    assert_eq!(store.early_weekly_reset_at(&used).unwrap(), Some(start));
    let other = quota("b", start + 165, 100.0, start + WEEK);
    observe(&store, "windows", &other);
    assert_eq!(store.early_weekly_reset_at(&other).unwrap(), None);
}

#[test]
fn early_reset_requires_recovery_and_a_new_window_before_the_old_one_expires() {
    for (old_percent, old_end, new_percent, new_end, expected) in [
        (25.0, RESET, 100.0, RESET + WEEK, None),
        (25.0, RESET + 86400, 100.0, RESET + 86401, None),
        (25.0, RESET + 86400, 100.0, RESET + WEEK - 3600, None),
        (100.0, RESET + WEEK - 60, 100.0, RESET + WEEK, None),
        (25.0, RESET + 86400, 24.0, RESET + WEEK, None),
        (25.0, RESET + 86400, 97.0, RESET + WEEK, Some(RESET)),
    ] {
        let store = Store::memory().unwrap();
        observe(&store, "wsl", &quota("a", RESET - 60, old_percent, old_end));
        let current = quota("a", RESET + 1, new_percent, new_end);
        observe(&store, "wsl", &current);
        assert_eq!(store.early_weekly_reset_at(&current).unwrap(), expected);
    }
}

#[test]
fn rolling_estimates_do_not_move_the_original_recovery_forward() {
    let store = Store::memory().unwrap();
    observe(&store, "wsl", &quota("a", RESET - 60, 42.0, RESET + 86400));
    for at in [RESET + 1, RESET + 32, RESET + 120] {
        let current = rolling("a", at);
        observe(&store, "wsl", &current);
        assert_eq!(store.early_weekly_reset_at(&current).unwrap(), Some(RESET));
    }
}

#[test]
fn full_allowance_alone_isnt_evidence_of_a_reset_or_still_rolling() {
    let store = Store::memory().unwrap();
    observe(&store, "windows", &rolling("unobserved", RESET));
    assert_eq!(
        observe(&store, "windows", &rolling("unobserved", RESET + 61)),
        ActivationDecision::Idle
    );

    observe(&store, "windows", &quota("a", RESET - 60, 70.0, RESET));
    observe(&store, "windows", &rolling("a", RESET + 43));
    let manual_window = RESET + 56 + WEEK;
    assert_eq!(
        observe(
            &store,
            "windows",
            &quota("a", RESET + 104, 100.0, manual_window)
        ),
        ActivationDecision::Idle,
    );
    assert_eq!(
        observe(
            &store,
            "windows",
            &quota("a", RESET + 165, 100.0, manual_window)
        ),
        ActivationDecision::Idle,
    );
    assert_eq!(
        observe(&store, "windows", &rolling("a", RESET + 226)),
        ActivationDecision::CheckAgain
    );
}

#[test]
fn attempts_survive_reopening_and_source_switch_then_warn_until_the_window_starts() {
    let directory = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let db = directory.path().join("weekly.sqlite3");
    let mut store = Store::open(&db).unwrap();
    observe(&store, "windows", &quota("a", RESET - 61, 100.0, RESET));
    for (number, source) in [(1, "windows"), (2, "wsl"), (3, "windows")] {
        let at = RESET + i64::from(number) * 120;
        let first = rolling("a", at);
        let second = rolling("a", at + 30);
        assert_eq!(
            observe(&store, source, &first),
            ActivationDecision::CheckAgain
        );
        assert_eq!(observe(&store, source, &second), ActivationDecision::Send);
        assert_eq!(
            store.reserve_weekly_activation(&second, at + 31).unwrap(),
            Some(number)
        );
        assert_eq!(
            store.reserve_weekly_activation(&second, at + 32).unwrap(),
            None
        );
        drop(store);
        store = Store::open(&db).unwrap();
    }
    assert_eq!(
        observe(&store, "wsl", &rolling("a", RESET + 480)),
        ActivationDecision::CheckAgain
    );
    let newest = rolling("a", RESET + 510);
    assert_eq!(observe(&store, "wsl", &newest), ActivationDecision::Warn);
    assert_eq!(
        store
            .reserve_weekly_activation(&newest, RESET + 511)
            .unwrap(),
        None
    );
    assert_eq!(
        observe(&store, "other", &rolling("b", RESET + 511)),
        ActivationDecision::CheckAgain
    );

    let fixed_date = RESET + 520 + WEEK;
    observe(
        &store,
        "windows",
        &quota("a", RESET + 560, 100.0, fixed_date),
    );
    assert_eq!(
        observe(&store, "wsl", &quota("a", RESET + 595, 100.0, fixed_date)),
        ActivationDecision::Settled
    );
    observe(&store, "wsl", &rolling("a", RESET + 1_000));
    let new_reset = rolling("a", RESET + 1_030);
    assert_eq!(observe(&store, "wsl", &new_reset), ActivationDecision::Send);
    assert_eq!(
        store
            .reserve_weekly_activation(&new_reset, RESET + 1_031)
            .unwrap(),
        Some(1)
    );
}

#[test]
fn personal_identity_migration_reuses_the_same_attempt_budget() {
    let store = Store::memory().unwrap();
    observe(&store, "wsl", &quota("old-email", RESET - 61, 54.0, RESET));
    observe(&store, "wsl", &rolling("old-email", RESET));
    let first = rolling("old-email", RESET + 30);
    observe(&store, "wsl", &first);
    assert_eq!(
        store.reserve_weekly_activation(&first, RESET + 31).unwrap(),
        Some(1)
    );

    let mut sample = rolling("personal-id", RESET + 61);
    sample.personal_email_key = Some("old-email".into());
    assert_eq!(
        observe(&store, "windows", &sample),
        ActivationDecision::CheckAgain
    );
    sample = rolling("personal-id", RESET + 91);
    assert_eq!(
        observe(&store, "windows", &sample),
        ActivationDecision::Send
    );
    assert!(store
        .same_quota_account("old-email", "personal-id")
        .unwrap());
    assert_eq!(
        store
            .reserve_weekly_activation(&sample, RESET + 92)
            .unwrap(),
        Some(2)
    );
}

#[test]
fn a_long_full_window_keeps_reset_evidence_without_growing_history() {
    let directory = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let db = directory.path().join("weekly.sqlite3");
    let store = Store::open(&db).unwrap();
    for seconds in 0..=120 {
        observe(
            &store,
            "windows",
            &quota("a", RESET + seconds, 100.0, RESET + WEEK),
        );
    }
    let first = RESET + 180;
    assert_eq!(
        observe(&store, "windows", &rolling("a", first)),
        ActivationDecision::CheckAgain
    );
    observe(&store, "windows", &rolling("a", first + 18));
    drop(store);
    let store = Store::open(&db).unwrap();
    for seconds in 30..=200 {
        assert_eq!(
            observe(&store, "windows", &rolling("a", first + seconds)),
            ActivationDecision::Send
        );
    }
    let points = store.history("a", RESET, first + 200).unwrap();
    assert_eq!(points.len(), 2);
    assert_eq!(
        points.last().unwrap().sample,
        rolling("a", first + 200).sample
    );
    let conn = rusqlite::Connection::open(&db).unwrap();
    let size = |sql| conn.query_row(sql, [], |row| row.get::<_, i64>(0)).unwrap();
    assert_eq!(size("SELECT count(*) FROM samples"), 1);
    assert!(size("SELECT count(*) FROM weekly_observations") <= 32);
}
