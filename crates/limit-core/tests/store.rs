use limit_core::{
    quota::{ParsedQuota, QuotaSample},
    settings::{Preferences, Settings, SourceKind},
    store::Store,
};

fn quota(account: &str, time: i64, remaining: f64, reset: i64) -> ParsedQuota {
    ParsedQuota {
        account_key: account.into(),
        personal_email_key: None,
        plan_type: None,
        sample: QuotaSample {
            recorded_at: time,
            remaining_percent: remaining,
            resets_at: Some(reset),
            window_minutes: 10080,
        },
    }
}

#[test]
fn confirmed_personal_identity_shares_legacy_history_without_merging_conflicting_ids() {
    let store = Store::memory().unwrap();
    store.record(&quota("current-id", 90, 95.0, 1000)).unwrap();
    let mut wsl = quota("current-id", 100, 80.0, 1000);
    wsl.personal_email_key = Some("legacy-email".into());
    let windows = quota("legacy-email", 110, 75.0, 1000);
    store.record_for_source("wsl", &wsl, false).unwrap();
    store.record_for_source("windows", &windows, false).unwrap();
    store
        .record_for_source("windows", &quota("legacy-email", 100, 79.0, 1000), false)
        .unwrap();
    for account in ["current-id", "legacy-email"] {
        let points = store.history(account, 0, 200).unwrap();
        assert_eq!(points.len(), 3);
        assert_eq!(points[1].sample.remaining_percent, 80.0);
    }
    let mut different = quota("different-id", 130, 50.0, 1000);
    different.personal_email_key = Some("legacy-email".into());
    store.record_for_source("wsl", &different, false).unwrap();
    assert_eq!(store.history("current-id", 0, 200).unwrap().len(), 2);
    assert_eq!(store.history("different-id", 0, 200).unwrap().len(), 1);
    assert_eq!(store.history("legacy-email", 0, 200).unwrap().len(), 2);
}

#[test]
fn history_is_isolated_by_account_and_sorted() {
    let store = Store::memory().unwrap();
    store.record(&quota("a", 100, 80.0, 1000)).unwrap();
    store.record(&quota("b", 110, 50.0, 1000)).unwrap();
    store.record(&quota("a", 120, 75.0, 1000)).unwrap();
    let points = store.history("a", 90, 200).unwrap();
    assert_eq!(points.len(), 2);
    assert_eq!(points[0].sample.remaining_percent, 80.0);
    assert_eq!(points[1].sample.recorded_at, 120);
    assert_ne!(
        points[0].segment, points[1].segment,
        "切回原账号后必须开始新段"
    );
    assert_eq!(store.latest().unwrap().unwrap().account_key, "a");
    assert_eq!(store.history("a", 115, 200).unwrap().len(), 1);
}

#[test]
fn sources_share_account_history_and_keep_their_own_last_readings() {
    let store = Store::memory().unwrap();
    store.record(&quota("a", 90, 95.0, 1000)).unwrap();
    assert!(store.latest_for_source("windows").unwrap().is_none());
    store
        .record_for_source("wsl:arch", &quota("a", 100, 80.0, 1000), false)
        .unwrap();
    store
        .record_for_source("windows", &quota("a", 100, 75.0, 1000), false)
        .unwrap();
    store
        .record_for_source("wsl:debian", &quota("a", 110, 74.0, 1000), false)
        .unwrap();
    store
        .record_for_source("wsl:debian", &quota("b", 120, 60.0, 1000), false)
        .unwrap();

    let arch = store.latest_for_source("wsl:arch").unwrap().unwrap();
    let windows = store.latest_for_source("windows").unwrap().unwrap();
    let debian = store.latest_for_source("wsl:debian").unwrap().unwrap();
    assert_eq!(arch.sample.remaining_percent, 80.0);
    assert_eq!(windows.sample.remaining_percent, 75.0);
    assert_eq!(debian.account_key, "b");
    assert_eq!(
        store.history(&windows.account_key, 0, 200).unwrap().len(),
        3
    );
    assert_eq!(store.history(&debian.account_key, 0, 200).unwrap().len(), 1);

    store.prune(110).unwrap();
    assert!(store.latest_for_source("windows").unwrap().is_none());
    assert!(store.latest_for_source("wsl:debian").unwrap().is_some());
}

#[test]
fn reset_and_offline_gaps_split_chart_segments() {
    let store = Store::memory().unwrap();
    for q in [
        quota("a", 100, 80.0, 1000),
        quota("a", 160, 79.0, 1000),
        quota("a", 220, 100.0, 2000),
        quota("a", 2000, 98.0, 2000),
    ] {
        store.record(&q).unwrap();
    }
    let points = store.history("a", 0, 3000).unwrap();
    assert_eq!(points[0].segment, points[1].segment);
    assert_ne!(points[1].segment, points[2].segment);
    assert_ne!(points[2].segment, points[3].segment);
}

#[test]
fn large_history_preserves_consumption_and_both_sides_of_a_reset() {
    let store = Store::memory().unwrap();
    for t in 0..1200 {
        store
            .record(&quota("a", t * 60, (1200 - t) as f64 / 12., 72120))
            .unwrap();
    }
    for (t, remaining) in [
        (1200, 0.),
        (1201, 0.),
        (1202, 100.),
        (1203, 100.),
        (1204, 99.),
    ] {
        let reset = if t < 1202 { 72120 } else { 676920 };
        store.record(&quota("a", t * 60, remaining, reset)).unwrap();
    }
    let points = store.history("a", 0, 1204 * 60).unwrap();
    let remaining_at = |at| {
        let i = points.partition_point(|p| p.sample.recorded_at <= at);
        points[i - 1].sample.remaining_percent
    };
    assert_eq!(remaining_at(72119), 0.);
    assert_eq!(remaining_at(72120), 100.);
    assert_eq!(remaining_at(72179), 100.);
    assert_eq!(remaining_at(72240), 99.);
    assert!(points
        .iter()
        .map(|p| p.sample.recorded_at)
        .eq((0..=1204).map(|t| t * 60)));
}

#[test]
fn prunes_old_records() {
    let store = Store::memory().unwrap();
    for t in 1..=100 {
        store
            .record(&quota("a", t, 100.0 - (t as f64), 1000))
            .unwrap();
    }
    let points = store.history("a", 1, 100).unwrap();
    assert_eq!(points.first().unwrap().sample.recorded_at, 1);
    assert_eq!(points.last().unwrap().sample.recorded_at, 100);
    store.prune(50).unwrap();
    assert_eq!(
        store
            .history("a", 0, 100)
            .unwrap()
            .first()
            .unwrap()
            .sample
            .recorded_at,
        50
    );
}

#[test]
fn preferences_roundtrip_and_validate_input() {
    let store = Store::memory().unwrap();
    let mut prefs = Preferences::default();
    prefs.settings.distro = "Arch".into();
    prefs.settings.show_weekly_quota = false;
    prefs.settings.five_hour_share = 63;
    prefs.locked = true;
    assert!(prefs.completion_sound);
    prefs.completion_sound = false;
    store.save_preferences(&prefs).unwrap();
    assert_eq!(store.preferences().unwrap(), prefs);
    for seconds in [0, 29, 3601] {
        assert!(Settings {
            poll_interval_secs: seconds,
            ..Settings::default()
        }
        .validate()
        .is_err());
    }
    assert!(Settings {
        distro: "--exec bad".into(),
        ..Settings::default()
    }
    .validate()
    .is_err());
    assert!(Settings {
        distro: "Arch\nother".into(),
        ..Settings::default()
    }
    .validate()
    .is_err());
}

#[test]
fn overlay_requires_a_visible_window_and_a_readable_split() {
    for (short, weekly, share, valid) in [
        (false, false, 40, false),
        (true, false, 20, true),
        (false, true, 80, true),
        (true, true, 19, false),
        (true, true, 81, false),
    ] {
        let settings = Settings {
            show_five_hour_quota: short,
            show_weekly_quota: weekly,
            five_hour_share: share,
            ..Settings::default()
        };
        assert_eq!(settings.validate().is_ok(), valid);
    }
}

#[test]
fn previous_settings_keep_their_wsl_source() {
    let settings: Settings =
        serde_json::from_str(r#"{"distro":"Arch","pollIntervalSecs":42}"#).unwrap();
    assert_eq!(settings.source, SourceKind::Wsl);
    assert_eq!(settings.distro, "Arch");
    assert_eq!(settings.poll_interval_secs, 42);
    assert!(settings.auto_start_weekly_window);
    assert!(settings.show_five_hour_quota && settings.show_weekly_quota);
    assert_eq!(settings.five_hour_share, 40);
    let windows: Settings = serde_json::from_str(r#"{"source":"windows"}"#).unwrap();
    assert_eq!(windows.source, SourceKind::Windows);
}

#[test]
fn legacy_preferences_enable_completion_sound_by_default() {
    let prefs: Preferences =
        serde_json::from_str(r#"{"overlayVisible":false,"locked":true}"#).unwrap();
    assert!(prefs.completion_sound);
    assert!(!prefs.overlay_visible);
    assert!(prefs.locked);
}

#[test]
fn a_failed_poll_splits_the_next_success_even_before_the_gap_threshold() {
    let store = Store::memory().unwrap();
    store.record(&quota("a", 100, 80.0, 1000)).unwrap();
    store
        .record_with_boundary(&quota("a", 220, 79.0, 1000), true)
        .unwrap();
    let points = store.history("a", 0, 1000).unwrap();
    assert_ne!(points[0].segment, points[1].segment);
}

#[test]
fn editing_poll_interval_does_not_reinterpret_old_history() {
    let store = Store::memory().unwrap();
    store.record(&quota("a", 100, 80.0, 1000)).unwrap();
    store.record(&quota("a", 400, 79.0, 1000)).unwrap();
    let before = store.history("a", 0, 1000).unwrap();
    let mut preferences = Preferences::default();
    preferences.settings.poll_interval_secs = 3600;
    store.save_preferences(&preferences).unwrap();
    let after = store.history("a", 0, 1000).unwrap();
    assert_ne!(before[0].segment, before[1].segment);
    assert_eq!(before[1].segment, after[1].segment);
}

#[test]
fn equal_readings_keep_real_endpoints_across_refreshes_and_range_limits() {
    let store = Store::memory().unwrap();
    for t in (100..=700).step_by(60) {
        store
            .record_for_source("windows", &quota("a", t, 72.25, 1000 + t % 7), false)
            .unwrap();
    }
    let latest = store.latest().unwrap().unwrap();
    assert_eq!(latest.sample.recorded_at, 700);
    assert_eq!(
        latest.sample,
        store.latest_for_source("windows").unwrap().unwrap().sample
    );
    let points = store.history("a", 0, 800).unwrap();
    assert_eq!(points.len(), 2);
    assert_eq!(points[0].sample, quota("a", 100, 72.25, 1002).sample);
    assert_eq!(points[1].sample, latest.sample);
    assert_eq!(points[0].segment, points[1].segment);

    store.record(&quota("a", 760, 72.24, 1000)).unwrap();
    store.prune(400).unwrap();
    let points = store.history("a", 450, 800).unwrap();
    assert_eq!(
        points
            .iter()
            .map(|p| (p.sample.recorded_at, p.sample.remaining_percent))
            .collect::<Vec<_>>(),
        [(450, 72.25), (700, 72.25), (760, 72.24)]
    );
    assert!(points[0].clipped);
    assert!(!points[1].clipped);
    let inside = store.history("a", 450, 550).unwrap();
    assert_eq!(
        inside
            .iter()
            .map(|p| p.sample.recorded_at)
            .collect::<Vec<_>>(),
        [450, 550]
    );
    assert!(inside.iter().all(|p| p.clipped));
    assert!(store.history("a", 701, 759).unwrap().is_empty());
    store.prune(701).unwrap();
    assert_eq!(store.history("a", 0, 800).unwrap().len(), 1);
}

#[test]
fn same_value_keeps_disconnect_gap_account_and_window_boundaries() {
    let store = Store::memory().unwrap();
    for t in [100, 160, 220, 280, 340] {
        store.record(&quota("a", t, 80.0, 1000)).unwrap();
    }
    store
        .record_with_boundary(&quota("a", 400, 80.0, 1000), true)
        .unwrap();
    store.record(&quota("a", 800, 80.0, 1000)).unwrap();
    store.record(&quota("b", 810, 80.0, 1000)).unwrap();
    store.record(&quota("a", 820, 80.0, 1000)).unwrap();
    let mut changed = quota("a", 830, 80.0, 1000);
    changed.sample.window_minutes = 300;
    store.record(&changed).unwrap();
    let points = store.history("a", 0, 900).unwrap();
    assert_eq!(
        points
            .iter()
            .map(|p| p.sample.recorded_at)
            .collect::<Vec<_>>(),
        [100, 340, 400, 800, 820, 830]
    );
    assert_eq!(points[0].segment, points[1].segment);
    assert!(points[1..].windows(2).all(|p| p[0].segment != p[1].segment));
}

#[test]
fn legacy_database_compacts_once_and_keeps_the_pending_window() {
    use limit_core::store::ActivationDecision;
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let path = dir.path().join("weekly.sqlite3");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "CREATE TABLE samples(account_key TEXT,recorded_at INTEGER,remaining_percent REAL,
             resets_at INTEGER,window_minutes INTEGER,segment_start INTEGER,poll_interval_secs INTEGER,
             PRIMARY KEY(account_key,recorded_at));
         INSERT INTO samples VALUES
           ('a',100,80.1,1000,10080,100,60),
           ('a',160,80.1,1000,10080,100,60),
           ('a',220,80.1,1001,10080,220,60),
           ('a',280,80.1,1001,10080,280,60),
           ('a',340,80.1,1001,10080,280,60),
           ('a',400,80.1,1001,10080,280,60),
           ('a',460,100,605260,10080,460,60),
           ('a',520,100,605320,10080,520,60),
           ('a',580,100,605380,10080,580,60);
         CREATE TABLE weekly_activation(account_key TEXT PRIMARY KEY,attempts INTEGER,attempted_at INTEGER,warned INTEGER);
         INSERT INTO weekly_activation VALUES ('a',1,521,0);",
    ).unwrap();
    drop(db);
    for _ in 0..2 {
        let store = Store::open(&path).unwrap();
        let points = store.history("a", 0, 600).unwrap();
        assert_eq!(
            points
                .iter()
                .map(|p| p.sample.recorded_at)
                .collect::<Vec<_>>(),
            [100, 220, 280, 400, 460, 580]
        );
        assert_ne!(points[1].segment, points[2].segment);
        let last = store.latest().unwrap().unwrap();
        assert_eq!(last.sample, quota("a", 580, 100.0, 605380).sample);
        assert_eq!(
            store.weekly_activation(&last).unwrap(),
            ActivationDecision::CheckAgain
        );
    }
    let store = Store::open(&path).unwrap();
    let fresh = quota("a", 610, 100.0, 605410);
    store.record(&fresh).unwrap();
    assert_eq!(
        store.reserve_weekly_activation(&fresh, 611).unwrap(),
        Some(2)
    );
}
