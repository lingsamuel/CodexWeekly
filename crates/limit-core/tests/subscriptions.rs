use limit_core::subscriptions::{parse_antigravity, parse_grok};
use serde_json::json;

#[test]
fn antigravity_preserves_pool_boundaries_and_treats_epoch_as_unopened() {
    let response = json!({
        "status": "SUCCESS", "command": {"name": "usage", "data": {"groups": [
            {"name": "Gemini Models", "buckets": [
                {"id":"gemini-weekly", "window":"weekly", "remaining_fraction":0.75, "reset_time":"2026-12-15T00:00:00Z"},
                {"id":"gemini-5h", "window":"5h", "remaining_fraction":1, "reset_time":"1970-01-01T00:00:00Z"}
            ]},
            {"name": "Claude and GPT", "buckets": [
                {"id":"3p-weekly", "window":"weekly", "remaining_fraction":0},
                {"id":"3p-5h", "window":"5h", "remaining_fraction":0.9, "disabled":true}
            ]},
            {"name": "Unavailable", "buckets": [{"id":"other-weekly", "window":"weekly"}]}
        ]}}
    });
    let pools = parse_antigravity(&response, 55);
    assert_eq!(pools.len(), 2);
    assert_eq!(pools[0].id, "gemini");
    assert_eq!(pools[0].windows[0].remaining_percent, 75.0);
    assert!(pools[0].windows[0].resets_at.unwrap() > 55);
    assert_eq!(pools[0].windows[1].remaining_percent, 100.0);
    assert_eq!(pools[0].windows[1].resets_at, None);
    assert_eq!(pools[1].id, "3p");
    assert_eq!(pools[1].windows[1].remaining_percent, 0.0);
}

#[test]
fn grok_plan_usage_uses_subscription_window_and_ignores_session_usage() {
    let mut response = json!({
        "status": "ok", "plan": "Premium", "period": "weekly", "usedPercent": 25,
        "resetsAt": "2026-12-06T14:10:02Z", "payAsYouGo": {"mode":"unlimited","usedCents":0}
    });
    let groups = parse_grok(&response, 55);
    assert_eq!(groups[0].windows[0].remaining_percent, 75.0);
    assert_eq!(groups[0].windows[0].window_minutes, 10_080);
    assert!(groups[0].windows[0].resets_at.unwrap() > 55);
    response["period"] = json!("monthly");
    let groups = parse_grok(&response, 55);
    assert_eq!(groups[0].name, "月额度");
    assert_eq!(groups[0].windows[0].window_minutes, 0);
    assert!(parse_grok(&json!({"session":{"usedPercent":50}}), 55).is_empty());
}
