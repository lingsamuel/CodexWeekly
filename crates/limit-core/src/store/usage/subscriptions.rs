//! 订阅的会话归属来自本次只读摘要，标题和完整路径不进入断点。
use super::{events::LogState, SessionDetail, Store, UsageError, UsageReport};
use chrono::DateTime;
use rusqlite::params;
use serde::Deserialize;
use std::{collections::HashMap, io, ops::Range, path::PathBuf};

#[derive(Clone, Copy, Default, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub(super) enum LogFormat {
    #[default]
    Antigravity,
    Grok,
}

#[derive(Deserialize, Default)]
pub struct SubscriptionLogs {
    pub home: PathBuf,
    #[serde(default)]
    pub(super) format: LogFormat,
    sessions: HashMap<String, Summary>,
    incomplete: bool,
}

#[derive(Deserialize)]
struct Summary {
    parent: Option<String>,
    steps: Option<u64>,
    title: Option<String>,
    project_id: Option<String>,
    project: Option<String>,
    directory: Option<String>,
    created: Option<String>,
    forked: Option<String>,
    kind: Option<String>,
}

fn millis(value: Option<&str>) -> Option<i64> {
    DateTime::parse_from_rfc3339(value?)
        .ok()
        .map(|date| date.timestamp_millis())
}

impl SubscriptionLogs {
    /// 分支的重放记录可能带有新的写入时间，只能与原始事件时间比较。
    pub(super) fn fork_time(&self, id: &str) -> io::Result<Option<i64>> {
        let info = self.sessions.get(id).ok_or(io::ErrorKind::InvalidData)?;
        if info.kind.as_deref() != Some("fork") && info.forked.is_none() {
            return Ok(None);
        }
        let time = millis(info.forked.as_deref())
            .or_else(|| millis(info.created.as_deref()))
            .ok_or(io::ErrorKind::InvalidData)?;
        Ok(Some(time))
    }

    /// 摘要可晚于日志写入，父子关系每次按最新摘要关联，不写入断点。
    pub(super) fn attach_parents(&self, logs: &mut HashMap<i64, LogState>) -> bool {
        let mut incomplete = self.incomplete;
        let mut indexed = HashMap::new();
        for log in logs.values_mut() {
            if let Some(info) = self.sessions.get(&log.thread) {
                log.parent = info.parent.clone();
                if self.format == LogFormat::Grok {
                    log.created = millis(info.created.as_deref());
                    if info.kind.as_deref() == Some("subagent") && log.parent.is_none() {
                        // 未找到父会话时按未归属消耗展示，不提升为用户主会话。
                        log.parent = Some(String::new());
                    }
                }
            } else {
                incomplete = true;
            }
            indexed.insert(&log.thread, log.agy_steps.unwrap_or(0));
        }
        incomplete
            || self.sessions.iter().any(|(id, info)| {
                // AGY 空会话有零步骤摘要，但不生成 transcript。Grok 仅枚举已有更新流的会话。
                match info.steps {
                    Some(steps) => indexed.get(id).copied().unwrap_or(0) < steps,
                    None => !indexed.contains_key(id),
                }
            })
    }

    pub(super) fn detail(&self, id: &str) -> Option<SessionDetail> {
        let info = self.sessions.get(id)?;
        let mut detail = SessionDetail::from_directory(id.to_owned(), info.directory.as_deref());
        detail.title = info.title.clone();
        detail.set_project(info.project_id.clone());
        detail.project = info.project.clone();
        Some(detail)
    }
}

impl Store {
    /// 订阅没有跨选区校准。只需额外保留两侧相邻的采样段，才能判定起点跌幅和终点覆盖。
    pub(super) fn subscription_history(
        &self,
        key: &str,
        range: &Range<i64>,
        cutoff: i64,
    ) -> rusqlite::Result<Vec<super::HistoryPoint>> {
        let (first, last): (i64, i64) = self.connection.query_row(
            "SELECT coalesce((SELECT max(recorded_at) FROM samples WHERE account_key=?1 AND recorded_at<?2),?2),
                    coalesce((SELECT min(recorded_at) FROM samples WHERE account_key=?1 AND recorded_at>=?3),?3)",
            params![key, range.start.saturating_add(999) / 1000, range.end.saturating_add(999) / 1000],
            |row| Ok((row.get(0)?, row.get(1)?)))?;
        self.history(key, first.max(cutoff / 1000), last)
    }

    /// 所有池共用同一订阅实例的日志，实测消耗只计算所选池。无日志适配时只返回实测结果。
    pub fn subscription_usage(
        &self,
        logs: Option<&SubscriptionLogs>,
        source: &str,
        pool: &str,
        range: Range<i64>,
        cutoff: i64,
    ) -> Result<UsageReport, UsageError> {
        let key = Self::subscription_key(source, pool);
        match logs {
            Some(logs) => self.usage_report(&logs.home, source, &key, range, cutoff, Some(logs)),
            None => {
                let history = self.subscription_history(&key, &range, cutoff)?;
                let mut report = UsageReport::observed(source, &history, &range);
                report.quota_only = true;
                Ok(report)
            }
        }
    }
}
