mod antigravity;
mod estimate;
mod events;
mod grok;
mod index;
mod resume;
mod subscriptions;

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
pub use subscriptions::SubscriptionLogs;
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
    pub quota_only: bool,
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
    #[serde(skip)]
    resumed: i64,
    #[serde(skip)]
    plan: Option<&'static estimate::Plan>,
    pub estimated_quota: Option<f64>,
    pub estimated_tokens: i64,
    pub incomplete: bool,
}

impl UsageReport {
    fn observed(source: &str, history: &[HistoryPoint], range: &Range<i64>) -> Self {
        let (quota_used, quota_partial) = Store::quota_change(history, range);
        Self {
            source: source.to_owned(),
            sessions: Vec::new(),
            unknown: Vec::new(),
            unassigned_tokens: 0,
            unknown_unassigned_tokens: 0,
            incomplete: false,
            quota_only: false,
            quota_used,
            quota_partial,
            calibration: Calibration::fit(Vec::new()),
        }
    }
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
        self.usage_report(home, source, account, range, cutoff, None)
    }

    fn retain_account_logs(
        &self,
        account: &str,
        logs: &mut HashMap<i64, LogState>,
    ) -> rusqlite::Result<()> {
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
        Ok(())
    }

    fn usage_report(
        &self,
        home: &Path,
        source: &str,
        account: &str,
        range: Range<i64>,
        cutoff: i64,
        subscription: Option<&SubscriptionLogs>,
    ) -> Result<UsageReport, UsageError> {
        let (mut logs, mut incomplete) = match self.index_logs(home, source, cutoff, subscription) {
            Ok(index) => index,
            Err(UsageError::Unavailable | UsageError::Io(_)) if subscription.is_some() => {
                (HashMap::new(), true)
            }
            Err(err) => return Err(err),
        };
        let history = if let Some(metadata) = subscription {
            incomplete |= metadata.attach_parents(&mut logs);
            self.subscription_history(account, &range, cutoff)?
        } else {
            self.retain_account_logs(account, &mut logs)?;
            self.history(account, cutoff / 1000, i64::MAX)?
        };
        let threads = logs
            .values()
            .map(|log| (log.thread.as_str(), log))
            .collect::<HashMap<_, _>>();
        let roots = logs
            .iter()
            .map(|(&id, log)| (id, root_thread(log, &threads)))
            .collect::<HashMap<_, _>>();
        let mut samples = if subscription.is_some() {
            Vec::new()
        } else {
            estimate::samples(&history, cutoff)
        };
        let mut report = UsageReport::observed(source, &history, &range);
        let totals = self.usage_totals(
            &range,
            &history,
            &logs,
            &roots,
            &mut samples,
            &mut incomplete,
        )?;
        report.incomplete = incomplete;
        if !samples.is_empty() {
            report.calibration = Calibration::fit(samples);
        }
        let mut groups = HashMap::new();
        for (id, mut entry) in totals {
            let origin = &logs[&id];
            let Some(root) = roots[&id] else {
                if subscription.is_some() || origin.account.is_some() {
                    report.unassigned_tokens += entry.total;
                } else {
                    report.unknown_unassigned_tokens += entry.total;
                }
                report.incomplete = true;
                continue;
            };
            // 账号未知的子代理不能凭父链推定账号。
            let unknown =
                subscription.is_none() && (origin.account.is_none() || root.account.is_none());
            if !unknown && subscription.is_none() {
                for part in &mut entry.breakdown {
                    part.estimate(&report.calibration);
                }
            }
            if origin.parent.is_some() {
                // 订阅的父子关系来自本次只读摘要，可能在首次索引后才可用。
                if subscription.is_some() {
                    entry.messages = 0;
                    for part in &mut entry.breakdown {
                        part.messages = 0;
                    }
                    if entry.total == 0 {
                        continue;
                    }
                }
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
        let titles = subscription
            .is_none()
            .then(|| read_titles(home, groups.keys().map(|(_, id)| id.as_str()).collect()));
        for ((unknown, id), mut session) in groups {
            if let Some(detail) = subscription.and_then(|logs| logs.detail(id)) {
                session.detail = detail;
            } else if let Some(titles) = &titles {
                session.detail.title = titles.get(id).cloned();
            }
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
        range: &Range<i64>,
        history: &[HistoryPoint],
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
        let ranges = serde_json::to_string(&estimate::intervals(range, samples, history))
            .expect("毫秒范围与套餐可编码为 JSON");
        // 只有无标识的旧消息才需要核对同毫秒的正式消息。选区强制从时间索引取主键，
        // 再关联去重事件，避免每个候选区间都重新扫描全部日志。
        // 只对轮次边界排序，不能按选区截断。首响应必须紧接同一日志的开始，
        // 上轮结束可来自同线程的另一文件，跨文件同毫秒无法确定先后时跳过。
        // 从去重后的首响应按主键找两条边界，避免 SQLite 先扫描所有轮次结束再逐一匹配开始。
        // 同一响应的副本可补充套餐；冲突时明确标为未知，只在全无快照时采用前后采样。
        // 压缩后的快照可能已不是上一笔的用量。仅对仍缺套餐的线程查看选区外的相邻事件。
        // 先取相邻时间，再仅对这三个时刻查直接证据。去重后必须正好是三个不同时间的同轮响应，
        // 不能跨消息、缺口或同毫秒顺序不明的事件，也不能用推断结果继续传播。
        // 最终归并前须按扩容时间拆分。
        let mut stmt = self.connection.prepare(
            "WITH files AS MATERIALIZED (
                SELECT id,json_extract(state,'$.thread') AS thread,
                       count(*) OVER thread_files AS copies,
                       min(json_type(state,'$.resume') IS 'object') OVER thread_files AS tracked
                FROM usage_logs WHERE id IN (SELECT value FROM json_each(?1))
                WINDOW thread_files AS (PARTITION BY json_extract(state,'$.thread'))
             ), turns AS MATERIALIZED (
                SELECT f.thread,t.turn_id,
                       CASE WHEN min(t.model)=max(t.model) THEN min(t.model) END AS model,
                       CASE WHEN min(t.effort)=max(t.effort) THEN min(t.effort) END AS effort
                FROM files f JOIN usage_turns t ON t.log_id=f.id GROUP BY f.thread,t.turn_id
             ), markers AS (
                SELECT f.thread,b.*,
                       row_number() OVER (PARTITION BY f.thread,b.kind,b.event_key
                                          ORDER BY b.at_ms,b.log_id,b.id) AS occurrence
                FROM usage_boundaries b JOIN files f ON f.id=b.log_id WHERE f.tracked
             ), boundaries AS (
                SELECT thread,log_id,event_key,kind,at_ms,
                       lag(id) OVER seq AS start_id,lag(id,2) OVER seq AS prev_id
                FROM markers WHERE occurrence=1 OR kind='break'
                WINDOW seq AS (PARTITION BY thread ORDER BY at_ms,id)
             ), resumed AS MATERIALIZED (
                SELECT b.log_id,b.event_key,p.input-e.cached AS extra
                FROM boundaries b
                CROSS JOIN usage_boundaries start ON start.id=b.start_id AND start.kind='start'
                CROSS JOIN usage_boundaries prev ON prev.id=b.prev_id AND prev.kind='complete'
                CROSS JOIN usage_events p ON p.log_id=prev.log_id AND p.event_key=prev.event_key
                CROSS JOIN usage_events e ON e.log_id=b.log_id AND e.event_key=b.event_key
                CROSS JOIN turns pt ON pt.thread=b.thread AND pt.turn_id=p.turn_id
                CROSS JOIN turns et ON et.thread=b.thread AND et.turn_id=e.turn_id
                WHERE b.kind='first' AND start.event_key=e.turn_id
                  AND b.log_id=start.log_id AND (prev.log_id=b.log_id OR prev.at_ms<start.at_ms)
                  AND p.at_ms<=prev.at_ms AND e.at_ms BETWEEN start.at_ms AND b.at_ms
                  AND e.at_ms>=?3 AND p.turn_id!=e.turn_id AND p.input<=e.input AND p.input>e.cached
                  AND coalesce(p.reported_model,pt.model)=coalesce(e.reported_model,et.model)
                  AND pt.effort=et.effort
             ), intervals AS MATERIALIZED (
                SELECT json_extract(value,'$[0]') AS bucket, json_extract(value,'$[1]') AS first_ms,
                       json_extract(value,'$[2]') AS end_ms, json_extract(value,'$[3]') AS sampled_plan
                FROM json_each(?2)
             ), events AS NOT MATERIALIZED (
                SELECT e.*, f.thread,
                       CASE WHEN f.copies=1 THEN e.plan_type ELSE (
                           SELECT CASE WHEN min(c.plan_type)=max(c.plan_type) THEN min(c.plan_type)
                                       WHEN count(c.plan_type)>0 THEN 'unknown' END
                           FROM files other JOIN usage_events c ON c.log_id=other.id
                           WHERE other.thread=f.thread AND c.event_key=e.event_key
                       ) END AS direct_plan,
                       e.total=e.input+e.output AND e.cached<=e.input AS has_counts
                FROM usage_events e JOIN files f ON f.id=e.log_id
                WHERE f.copies=1 OR NOT EXISTS (
                    SELECT 1 FROM files other JOIN usage_events earlier ON earlier.log_id=other.id
                    WHERE other.thread=f.thread AND earlier.event_key=e.event_key
                      AND (earlier.at_ms,earlier.log_id)<(e.at_ms,e.log_id)
                )
             ), selected AS NOT MATERIALIZED (
                SELECT e.*,i.bucket,coalesce(e.direct_plan,i.sampled_plan) AS known_plan
                FROM intervals i CROSS JOIN usage_events u INDEXED BY usage_time
                CROSS JOIN events e ON e.log_id=u.log_id AND e.event_key=u.event_key
                WHERE u.at_ms>=i.first_ms AND u.at_ms<i.end_ms
             ), needs_plan AS MATERIALIZED (
                SELECT DISTINCT thread,at_ms,event_key,turn_id FROM selected
                WHERE known_plan IS NULL AND turn_id IS NOT NULL AND total>0 AND event_key GLOB 'r:*'
             ), timeline AS (
                SELECT f.thread,u.at_ms,
                       lag(u.at_ms) OVER seq AS prev_ms,lead(u.at_ms) OVER seq AS next_ms
                FROM (SELECT DISTINCT thread FROM needs_plan) n
                CROSS JOIN files f ON f.thread=n.thread CROSS JOIN usage_events u ON u.log_id=f.id
                GROUP BY f.thread,u.at_ms
                WINDOW seq AS (PARTITION BY f.thread ORDER BY u.at_ms)
             ), inferred AS MATERIALIZED (
                SELECT n.thread,n.event_key,min(e.direct_plan) AS plan
                FROM needs_plan n JOIN timeline t USING(thread,at_ms)
                CROSS JOIN usage_events u INDEXED BY usage_time ON u.at_ms IN (t.prev_ms,t.at_ms,t.next_ms)
                CROSS JOIN events e ON e.log_id=u.log_id AND e.event_key=u.event_key AND e.thread=n.thread
                GROUP BY n.thread,n.event_key
                HAVING count(*)=3 AND count(DISTINCT e.at_ms)=3
                  AND min(e.total)>0 AND max(e.missing)=0 AND min(e.turn_id IS n.turn_id)
                  AND count(e.direct_plan)=2 AND min(e.direct_plan)=max(e.direct_plan)
             )
             SELECT s.log_id, min(s.at_ms) FILTER (WHERE NOT missing),max(s.at_ms) FILTER (WHERE NOT missing),
                    sum(message),sum(total),sum(input),sum(cached),sum(output),sum(reasoning),
                    max(max(missing)) OVER (PARTITION BY s.bucket,s.log_id),
                    coalesce(s.reported_model,t.model) AS model_name,t.effort,s.bucket,
                    coalesce(sum(r.extra),0),coalesce(s.known_plan,p.plan) AS effective_plan
             FROM selected s LEFT JOIN turns t ON t.thread=s.thread AND t.turn_id=s.turn_id
             LEFT JOIN resumed r ON r.log_id=s.log_id AND r.event_key=s.event_key
             LEFT JOIN inferred p ON p.thread=s.thread AND p.event_key=s.event_key
             WHERE s.event_key NOT LIKE 'legacy:%' OR NOT EXISTS (
                 SELECT 1 FROM selected m WHERE m.at_ms=s.at_ms AND m.thread=s.thread
                   AND m.bucket=s.bucket AND m.event_key LIKE 'm:%'
             )
             GROUP BY s.bucket,s.log_id,model_name,t.effort,s.has_counts,effective_plan,s.at_ms<?4")?;
        let mut rows = stmt.query(params![
            ids,
            ranges,
            resume::ANNOUNCED_MS,
            estimate::PRO_100_CHANGE_MS
        ])?;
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
                    resumed: row.get(13)?,
                    plan: estimate::plan_at(row.get::<_, Option<String>>(14)?.as_deref(), first_ms),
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
                existing.resumed += part.resumed;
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
