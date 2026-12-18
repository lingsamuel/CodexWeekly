use crate::quota::{QuotaSample, FIVE_HOUR_MINUTES, WEEK_MINUTES};
use chrono::DateTime;
use serde::Serialize;
use serde_json::Value;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaGroup {
    pub id: String,
    pub name: String,
    pub windows: Vec<QuotaSample>,
}

impl QuotaGroup {
    /// 每池记录主周期，缺失时不让短窗接续已有趋势。月周期没有固定分钟数。
    pub fn primary(&self) -> Option<&QuotaSample> {
        self.windows
            .iter()
            .find(|s| s.window_minutes != FIVE_HOUR_MINUTES)
    }
}

/// 解析官方 CLI 的用量输出。分组是额度池，短窗和长窗都必须来自同一池。
pub fn parse_antigravity(value: &Value, now: i64) -> Vec<QuotaGroup> {
    if value["status"] != "SUCCESS" || value["command"]["name"] != "usage" {
        return Vec::new();
    }
    let groups = value["command"]["data"]["groups"].as_array();
    groups
        .into_iter()
        .flatten()
        .filter_map(|group| {
            let buckets = group["buckets"].as_array()?;
            let id = buckets
                .iter()
                .filter_map(|bucket| bucket["id"].as_str())
                .find_map(|id| {
                    id.strip_suffix("-weekly")
                        .or_else(|| id.strip_suffix("-5h"))
                })?;
            let name = group["name"]
                .as_str()
                .filter(|name| !name.is_empty())
                .unwrap_or(id);
            let windows = buckets
                .iter()
                .filter_map(|bucket| {
                    let minutes = match bucket["window"].as_str()? {
                        "weekly" => WEEK_MINUTES,
                        "5h" => FIVE_HOUR_MINUTES,
                        _ => return None,
                    };
                    // 周池跑满时，CLI 可能保留短窗的剩余比例，同时明确标记它不可用。
                    let remaining = if bucket["disabled"] == true {
                        0.0
                    } else {
                        bucket["remaining_fraction"].as_f64()? * 100.0
                    };
                    quota_sample(remaining, &bucket["reset_time"], minutes, now)
                })
                .collect::<Vec<_>>();
            (!windows.is_empty()).then(|| QuotaGroup {
                id: id.to_owned(),
                name: name.to_owned(),
                windows,
            })
        })
        .collect()
}

/// 计划用量由 Grok CLI 返回 usedPercent，会话 token 统计没有这一订阅窗口。
pub fn parse_grok(value: &Value, now: i64) -> Vec<QuotaGroup> {
    let Some(used) = value["usedPercent"]
        .as_f64()
        .filter(|_| value["status"] == "ok")
    else {
        return Vec::new();
    };
    let (id, name, minutes) = match value["period"].as_str() {
        Some("weekly") => ("weekly", "周额度", WEEK_MINUTES),
        // 自然月或账单周期的长度可变。没有起点时只显示余量与服务返回的重置日期。
        Some("monthly") => ("monthly", "月额度", 0),
        _ => return Vec::new(),
    };
    quota_sample(100.0 - used, &value["resetsAt"], minutes, now)
        .map(|sample| QuotaGroup {
            id: id.to_owned(),
            name: name.to_owned(),
            windows: vec![sample],
        })
        .into_iter()
        .collect()
}

fn quota_sample(percent: f64, reset: &Value, minutes: u32, now: i64) -> Option<QuotaSample> {
    if !(0.0..=100.0).contains(&percent) {
        return None;
    }
    let resets_at = reset
        .as_i64()
        .or_else(|| {
            DateTime::parse_from_rfc3339(reset.as_str()?)
                .ok()
                .map(|time| time.timestamp())
        })
        .filter(|time| *time > 0);
    Some(QuotaSample {
        remaining_percent: percent,
        resets_at,
        window_minutes: minutes,
        recorded_at: now,
    })
}
