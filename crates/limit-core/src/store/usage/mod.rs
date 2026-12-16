mod estimate;
mod events;
mod index;

use super::{HistoryPoint, Store};
use crate::activity::SessionDetail;
pub use estimate::Calibration;
use events::LogState;
use rusqlite::params;
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::{BufRead, BufReader},
    ops::Range,
    path::Path,
};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum UsageError {
    #[error("找不到可读取的 Codex 会话目录，请检查所选来源。")]
    Unavailable,
    #[error("无法访问所选实例的会话记录。")]
    Io(#[from] std::io::Error),
    #[error("无法更新本地用量索引，请检查应用数据目录。")]
    Database(#[from] rusqlite::Error),
    #[error("无法读取本地用量索引。")]
    Invalid(#[from] serde_json::Error),
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageReport {
    pub source: String,
    pub sessions: Vec<UsageSession>,
    pub unknown: Vec<UsageSession>,
    pub unassigned_tokens: i64,
    pub unknown_unassigned_tokens: i64,
    pub incomplete: bool,
    pub quota_used: Option<f64>,
    pub quota_partial: bool,
    pub calibration: Calibration,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageSession {
    pub detail: SessionDetail,
    pub created_ms: Option<i64>,
    pub first_ms: i64,
    pub last_ms: i64,
    pub messages: i64,
    pub total: i64,
    pub input: i64,
    pub cached: i64,
    pub output: i64,
    pub reasoning: i64,
    pub agent_tokens: i64,
    pub incomplete: bool,
    pub breakdown: Vec<UsageBreakdown>,
}

/// 同一顶层会话的一种模型与推理强度组合，缺失字段单独保留。
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageBreakdown {
    pub model: Option<String>,
    pub effort: Option<String>,
    pub messages: i64,
    pub total: i64,
    pub agent_tokens: i64,
    pub input: i64,
    pub cached: i64,
    pub output: i64,
    pub estimated_quota: Option<f64>,
    pub estimated_tokens: i64,
    pub incomplete: bool,
}

impl Store {
    /// 在独立的后台连接上串行调用。时间均为 Unix 毫秒，包含起点、排除终点。
    pub fn usage(
        &self,
        home: &Path,
        source: &str,
        account: &str,
        range: Range<i64>,
        cutoff: i64,
    ) -> Result<UsageReport, UsageError> {
        let (mut logs, mut incomplete) = self.index_logs(home, source, cutoff)?;
        let history = self.history(account, 0, i64::MAX)?;
        let (quota_used, quota_partial) = Self::quota_change(&history, &range);
        let mut statement = self.account_query("SELECT key FROM account_history")?;
        let keys = statement
            .query_map([account], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<HashSet<_>>>()?;
        // 同一会话的旧副本可能缺少账号字段，优先采用具备明确归属的日志。
        let known: HashSet<_> = logs
            .values()
            .filter(|log| log.account.is_some())
            .map(|log| log.thread.clone())
            .collect();
        logs.retain(|_, log| {
            log.included
                && match &log.account {
                    Some(key) => keys.contains(key),
                    None => !known.contains(&log.thread),
                }
        });
        let threads = logs
            .values()
            .map(|log| (log.thread.as_str(), log))
            .collect::<HashMap<_, _>>();
        let roots = logs
            .iter()
            .map(|(&id, log)| (id, root_thread(log, &threads)))
            .collect::<HashMap<_, _>>();
        let mut samples = estimate::samples(&history, cutoff);
        let totals = self.usage_totals(range, &logs, &roots, &mut samples, &mut incomplete)?;
        let mut report = UsageReport {
            source: source.to_owned(),
            sessions: Vec::new(),
            unknown: Vec::new(),
            unassigned_tokens: 0,
            unknown_unassigned_tokens: 0,
            incomplete,
            quota_used,
            quota_partial,
            calibration: Calibration::fit(samples),
        };
        let mut groups = HashMap::new();
        for (id, mut entry) in totals {
            let origin = &logs[&id];
            let Some(root) = roots[&id] else {
                if origin.account.is_some() {
                    report.unassigned_tokens += entry.total;
                } else {
                    report.unknown_unassigned_tokens += entry.total;
                }
                report.incomplete = true;
                continue;
            };
            // 账号未知的子代理不能凭父链推定账号。
            let unknown = origin.account.is_none() || root.account.is_none();
            if !unknown {
                for part in &mut entry.breakdown {
                    part.estimate(&report.calibration);
                }
            }
            if origin.parent.is_some() {
                entry.detail = root.detail();
                entry.created_ms = root.created;
            }
            let key = (unknown, &root.thread);
            match groups.entry(key) {
                std::collections::hash_map::Entry::Vacant(slot) => {
                    slot.insert(entry);
                }
                std::collections::hash_map::Entry::Occupied(mut slot) => {
                    slot.get_mut().merge(entry)
                }
            }
        }
        let titles = read_titles(home, groups.keys().map(|(_, id)| id.as_str()).collect());
        for ((unknown, id), mut session) in groups {
            session.detail.title = titles.get(id).cloned();
            if unknown {
                report.unknown.push(session);
            } else {
                report.sessions.push(session);
            }
        }
        Ok(report)
    }

    fn usage_totals(
        &self,
        range: Range<i64>,
        logs: &HashMap<i64, LogState>,
        roots: &HashMap<i64, Option<&LogState>>,
        samples: &mut [estimate::Sample],
        incomplete: &mut bool,
    ) -> rusqlite::Result<Vec<(i64, UsageSession)>> {
        // 文件白名单已限定来源和账号。只有存在副本时才跨文件核对最早时间，
        // 避免重放事件落在选区外时，另一份副本又被计入相邻选区。
        // 响应与轮次配置可能分属同一会话的两个副本。先合并轮次，冲突字段留空，避免多行联接放大消耗。
        let ids = serde_json::to_string(&logs.keys().collect::<Vec<_>>())
            .expect("文件序号可编码为数字数组");
        // 第 0 段是用户选区，其余为校准样本。共用一次账号筛选、响应去重和模型关联。
        let ranges = std::iter::once(&range)
            .chain(samples.iter().map(|s| &s.range))
            .map(|r| [r.start, r.end])
            .collect::<Vec<_>>();
        let ranges = serde_json::to_string(&ranges).expect("毫秒范围可编码为数字数组");
        // 只有无标识的旧消息才需要核对同毫秒的正式消息。让 SQLite 展开 selected，
        // 按时间索引查找去重后的事件，避免为全部响应排序或生成中间表。
        let mut stmt = self.connection.prepare(
            "WITH files AS MATERIALIZED (
                SELECT id,json_extract(state,'$.thread') AS thread,
                       count(*) OVER (PARTITION BY json_extract(state,'$.thread')) AS copies
                FROM usage_logs WHERE id IN (SELECT value FROM json_each(?1))
             ), turns AS MATERIALIZED (
                SELECT f.thread,t.turn_id,
                       CASE WHEN min(t.model)=max(t.model) THEN min(t.model) END AS model,
                       CASE WHEN min(t.effort)=max(t.effort) THEN min(t.effort) END AS effort
                FROM files f JOIN usage_turns t ON t.log_id=f.id GROUP BY f.thread,t.turn_id
             ), intervals AS MATERIALIZED (
                SELECT key AS bucket, json_extract(value,'$[0]') AS first_ms,
                       json_extract(value,'$[1]') AS end_ms FROM json_each(?2)
             ), selected AS NOT MATERIALIZED (
                SELECT e.*, f.thread, i.bucket,
                       e.total=e.input+e.output AND e.cached<=e.input AS has_counts
                FROM intervals i CROSS JOIN usage_events e INDEXED BY usage_time JOIN files f ON f.id=e.log_id
                WHERE e.at_ms>=i.first_ms AND e.at_ms<i.end_ms AND (f.copies=1 OR NOT EXISTS (
                    SELECT 1 FROM files other JOIN usage_events earlier ON earlier.log_id=other.id
                    WHERE other.thread=f.thread AND earlier.event_key=e.event_key
                      AND (earlier.at_ms,earlier.log_id)<(e.at_ms,e.log_id)
                ))
             )
             SELECT s.log_id, min(s.at_ms) FILTER (WHERE NOT missing),max(s.at_ms) FILTER (WHERE NOT missing),
                    sum(message),sum(total),sum(input),sum(cached),sum(output),sum(reasoning),
                    max(max(missing)) OVER (PARTITION BY s.bucket,s.log_id),
                    coalesce(s.reported_model,t.model) AS model_name,t.effort,s.bucket
             FROM selected s LEFT JOIN turns t ON t.thread=s.thread AND t.turn_id=s.turn_id
             WHERE s.event_key NOT LIKE 'legacy:%' OR NOT EXISTS (
                 SELECT 1 FROM selected m WHERE m.at_ms=s.at_ms AND m.thread=s.thread
                   AND m.bucket=s.bucket AND m.event_key LIKE 'm:%'
             )
             GROUP BY s.bucket,s.log_id,model_name,t.effort,s.has_counts")?;
        let mut rows = stmt.query(params![ids, ranges])?;
        let mut totals = Vec::new();
        while let Some(row) = rows.next()? {
            let id = row.get(0)?;
            let Some(log) = logs.get(&id) else {
                continue;
            };
            let missing: bool = row.get(9)?;
            let bucket = row.get::<_, u32>(12)? as usize;
            if bucket == 0 {
                *incomplete |= missing;
            } else if missing {
                samples[bucket - 1].invalidate();
                continue;
            }
            if let Some(first_ms) = row.get::<_, Option<i64>>(1)? {
                // 先按实际执行会话的配置拆分，再沿父链汇总。子代理的消息在解析阶段已排除。
                let messages = row.get(3)?;
                let total = row.get(4)?;
                let agent_tokens = if log.parent.is_some() { total } else { 0 };
                let part = UsageBreakdown {
                    model: row.get(10)?,
                    effort: row.get(11)?,
                    messages,
                    total,
                    agent_tokens,
                    incomplete: missing,
                    input: row.get(5)?,
                    cached: row.get(6)?,
                    output: row.get(7)?,
                    estimated_quota: None,
                    estimated_tokens: 0,
                };
                if bucket != 0 {
                    let assigned = log.account.is_some()
                        && roots[&id].is_some_and(|root| root.account.is_some());
                    samples[bucket - 1].include(&part, assigned);
                    continue;
                }
                totals.push((
                    id,
                    UsageSession {
                        detail: log.detail(),
                        created_ms: log.created,
                        first_ms,
                        last_ms: row.get(2)?,
                        messages,
                        total,
                        input: part.input,
                        cached: part.cached,
                        output: part.output,
                        reasoning: row.get(8)?,
                        agent_tokens,
                        incomplete: missing,
                        breakdown: vec![part],
                    },
                ));
            }
        }
        Ok(totals)
    }

    /// 用真实采样端点判断区间覆盖。重置或断线处重新取基准，不把相邻两段相减。
    fn quota_change(points: &[HistoryPoint], range: &Range<i64>) -> (Option<f64>, bool) {
        let mut used = None;
        let mut partial = points
            .first()
            .is_none_or(|p| p.sample.recorded_at * 1000 > range.start)
            || points
                .last()
                .is_none_or(|p| p.sample.recorded_at * 1000 < range.end - 1);
        for [before, after] in points.array_windows::<2>() {
            let at = after.sample.recorded_at * 1000;
            if at < range.start || before.sample.recorded_at * 1000 >= range.end {
                continue;
            }
            if before.segment != after.segment {
                if before.sample.recorded_at * 1000 < range.end - 1 {
                    partial = true;
                }
                continue;
            }
            let sum = used.get_or_insert(0.);
            if at < range.end {
                *sum += (before.sample.remaining_percent - after.sample.remaining_percent).max(0.);
            }
        }
        (used, partial || used.is_none())
    }
}

impl UsageSession {
    fn merge(&mut self, other: Self) {
        self.first_ms = self.first_ms.min(other.first_ms);
        self.last_ms = self.last_ms.max(other.last_ms);
        self.messages += other.messages;
        self.total += other.total;
        self.input += other.input;
        self.cached += other.cached;
        self.output += other.output;
        self.reasoning += other.reasoning;
        self.agent_tokens += other.agent_tokens;
        self.incomplete |= other.incomplete;
        for part in other.breakdown {
            if let Some(existing) = self
                .breakdown
                .iter_mut()
                .find(|p| p.model == part.model && p.effort == part.effort)
            {
                existing.messages += part.messages;
                existing.total += part.total;
                existing.input += part.input;
                existing.cached += part.cached;
                existing.output += part.output;
                existing.estimated_tokens += part.estimated_tokens;
                if let Some(amount) = part.estimated_quota {
                    *existing.estimated_quota.get_or_insert(0.) += amount;
                }
                existing.agent_tokens += part.agent_tokens;
                existing.incomplete |= part.incomplete;
            } else {
                self.breakdown.push(part);
            }
        }
    }
}

fn root_thread<'a>(
    mut log: &'a LogState,
    threads: &HashMap<&str, &'a LogState>,
) -> Option<&'a LogState> {
    let mut visited = HashSet::new();
    while let Some(parent) = &log.parent {
        if !visited.insert(parent) {
            return None;
        }
        log = threads.get(parent.as_str())?;
    }
    Some(log)
}

// 本地会话名称索引会追加重命名记录；名称只用于本次展示，不持久化到额度库。
fn read_titles(home: &Path, threads: HashSet<&str>) -> HashMap<String, String> {
    let mut titles = HashMap::new();
    if threads.is_empty() {
        return titles;
    }
    if let Ok(file) = File::open(home.join("session_index.jsonl")) {
        for line in BufReader::new(file).lines().map_while(Result::ok) {
            if let Ok(item) = serde_json::from_str::<serde_json::Value>(&line) {
                if let (Some(id), Some(title)) = (item["id"].as_str(), item["thread_name"].as_str())
                {
                    if threads.contains(id) {
                        titles.insert(id.to_owned(), title.to_owned());
                    }
                }
            }
        }
    }
    titles
}
