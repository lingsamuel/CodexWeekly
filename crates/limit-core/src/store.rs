use crate::{
    quota::{ParsedQuota, QuotaSample},
    settings::Preferences,
};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use std::{path::Path, time::Duration};

mod samples;
pub mod usage;
mod weekly_activation;
pub use weekly_activation::{is_rolling_estimate, ActivationDecision, ACTIVATION_SAMPLE_INTERVAL};

const ACCOUNT_HISTORY: &str = "WITH confirmed_links AS (
    SELECT email_key, MIN(account_key) AS account_key FROM personal_account_links
    GROUP BY email_key HAVING COUNT(*)=1
  ), current_account AS (
    SELECT COALESCE((SELECT account_key FROM confirmed_links WHERE email_key=?1), ?1) AS key
  ), account_history AS (
    SELECT key FROM current_account UNION
    SELECT email_key FROM confirmed_links WHERE account_key=(SELECT key FROM current_account)
  ) ";

pub struct Store {
    connection: Connection,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryPoint {
    #[serde(flatten)]
    pub sample: QuotaSample,
    pub segment: String,
    pub clipped: bool,
}

impl Store {
    pub fn open(path: &Path) -> rusqlite::Result<Self> {
        Self::initialize(Connection::open(path)?)
    }
    pub fn memory() -> rusqlite::Result<Self> {
        Self::initialize(Connection::open_in_memory()?)
    }

    fn initialize(connection: Connection) -> rusqlite::Result<Self> {
        connection.busy_timeout(Duration::from_secs(2))?;
        connection.execute_batch(
            "PRAGMA journal_mode=WAL;
             CREATE TABLE IF NOT EXISTS source_latest (
               source_key TEXT PRIMARY KEY NOT NULL, account_key TEXT NOT NULL,
               recorded_at INTEGER NOT NULL, remaining_percent REAL NOT NULL,
               resets_at INTEGER, window_minutes INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS personal_account_links (
               email_key TEXT NOT NULL, account_key TEXT NOT NULL,
               PRIMARY KEY(email_key, account_key)
             );
             CREATE TABLE IF NOT EXISTS weekly_activation (
               account_key TEXT PRIMARY KEY NOT NULL, attempts INTEGER NOT NULL,
               attempted_at INTEGER NOT NULL, warned INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS preferences (id INTEGER PRIMARY KEY CHECK(id=1), value TEXT NOT NULL);"
        )?;
        let store = Self { connection };
        store.initialize_samples()?;
        store.initialize_usage()?;
        Ok(store)
    }

    pub fn record(&self, quota: &ParsedQuota) -> rusqlite::Result<()> {
        self.record_with_boundary(quota, false)
    }

    pub fn record_with_boundary(
        &self,
        quota: &ParsedQuota,
        disconnected: bool,
    ) -> rusqlite::Result<()> {
        let transaction = self.connection.unchecked_transaction()?;
        self.record_sample(
            quota,
            disconnected,
            self.preferences()?.settings.poll_interval_secs as i64,
        )?;
        transaction.commit()
    }

    /// 最后一次确认时间可能晚于该余量的首次出现时间。
    pub fn latest(&self) -> rusqlite::Result<Option<ParsedQuota>> {
        self.connection.query_row(
            "SELECT account_key,last_at,remaining_percent,last_resets_at,window_minutes FROM samples ORDER BY recorded_at DESC,rowid DESC LIMIT 1",
            [], quota_row,
        ).optional()
    }

    /// 曲线按账号共享，离线回显必须来自该实例最后一次成功的采样。
    pub fn record_for_source(
        &self,
        source: &str,
        quota: &ParsedQuota,
        disconnected: bool,
    ) -> rusqlite::Result<()> {
        let transaction = self.connection.unchecked_transaction()?;
        self.record_sample(
            quota,
            disconnected,
            self.preferences()?.settings.poll_interval_secs as i64,
        )?;
        if let Some(email_key) = &quota.personal_email_key {
            transaction.execute(
                "INSERT INTO personal_account_links(email_key,account_key) VALUES(?1,?2) ON CONFLICT DO NOTHING",
                params![email_key, quota.account_key],
            )?;
        }
        let sample = &quota.sample;
        transaction.execute(
            "INSERT INTO source_latest(source_key,account_key,recorded_at,remaining_percent,resets_at,window_minutes)
             VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(source_key) DO UPDATE SET account_key=excluded.account_key,
             recorded_at=excluded.recorded_at,remaining_percent=excluded.remaining_percent,
             resets_at=excluded.resets_at,window_minutes=excluded.window_minutes",
            params![source, quota.account_key, sample.recorded_at, sample.remaining_percent, sample.resets_at, sample.window_minutes],
        )?;
        transaction.commit()
    }

    pub fn latest_for_source(&self, source: &str) -> rusqlite::Result<Option<ParsedQuota>> {
        self.connection.query_row(
            "SELECT account_key,recorded_at,remaining_percent,resets_at,window_minutes FROM source_latest WHERE source_key=?1",
            [source], quota_row,
        ).optional()
    }

    /// 读取查询范围内的首尾点。与范围相交但端点在范围外时，标记绘图用的裁切点。
    pub fn history(
        &self,
        account: &str,
        since: i64,
        until: i64,
        max_points: usize,
    ) -> rusqlite::Result<Vec<HistoryPoint>> {
        Ok(downsample(
            self.history_points(account, since, until)?,
            max_points,
        ))
    }

    /// 曲线与区间统计共用未经降采样的真实读数、账号关联及同秒去重逻辑。
    fn history_points(
        &self,
        account: &str,
        since: i64,
        until: i64,
    ) -> rusqlite::Result<Vec<HistoryPoint>> {
        if since > until {
            return Ok(Vec::new());
        }
        // 同一时刻优先使用真实读数，再按已确认身份、写入顺序消除重复。
        let mut statement = self.account_query(
            ", spans AS (
               SELECT *, rowid AS id FROM samples WHERE account_key IN (SELECT key FROM account_history)
               AND last_at>=?2 AND recorded_at<=?3
             ), endpoints AS (
               SELECT MAX(recorded_at,?2) AS at, remaining_percent, resets_at, window_minutes,
                      segment_start, recorded_at<?2 AS clipped, account_key, id FROM spans
               UNION ALL
               SELECT MIN(last_at,?3), remaining_percent, last_resets_at, window_minutes,
                      segment_start, last_at>?3, account_key, id FROM spans WHERE last_at>recorded_at
             )
             SELECT at,remaining_percent,resets_at,window_minutes,segment_start,clipped FROM endpoints
             ORDER BY at,clipped,(account_key=(SELECT key FROM current_account)) DESC,id DESC",
        )?;
        let mut points = statement
            .query_map(params![account, since, until], |row| {
                Ok(HistoryPoint {
                    sample: sample_row(row, 0)?,
                    segment: row.get::<_, i64>(4)?.to_string(),
                    clipped: row.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        points.dedup_by_key(|point| point.sample.recorded_at);
        // 分段在采集时持久化；修改设置或缩放图表不会重新解释历史断线。
        Ok(points)
    }

    // 同一邮箱关联多个账号 ID 时，历史和发送次数都保留各自的归属。
    fn account_query(&self, sql: &str) -> rusqlite::Result<rusqlite::CachedStatement<'_>> {
        self.connection
            .prepare_cached(&format!("{ACCOUNT_HISTORY}{sql}"))
    }

    pub fn prune(&self, before: i64) -> rusqlite::Result<()> {
        let transaction = self.connection.unchecked_transaction()?;
        transaction.execute(
            "DELETE FROM samples WHERE recorded_at<?1 AND last_at<?1",
            [before],
        )?;
        transaction.execute(
            "DELETE FROM weekly_observations WHERE recorded_at<?1",
            [before],
        )?;
        transaction.execute("DELETE FROM usage_events WHERE at_ms<?1", [before * 1000])?;
        self.prune_usage_turns(before * 1000)?;
        transaction.execute("DELETE FROM source_latest WHERE recorded_at<?1", [before])?;
        transaction.commit()
    }

    pub fn preferences(&self) -> rusqlite::Result<Preferences> {
        let text: Option<String> = self
            .connection
            .query_row("SELECT value FROM preferences WHERE id=1", [], |row| {
                row.get(0)
            })
            .optional()?;
        text.map(|text| {
            serde_json::from_str(&text).map_err(|error| {
                rusqlite::Error::FromSqlConversionFailure(
                    0,
                    rusqlite::types::Type::Text,
                    Box::new(error),
                )
            })
        })
        .unwrap_or_else(|| Ok(Preferences::default()))
    }

    pub fn save_preferences(&self, preferences: &Preferences) -> rusqlite::Result<()> {
        let text = serde_json::to_string(preferences)
            .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))?;
        self.connection.execute("INSERT INTO preferences(id,value) VALUES(1,?1) ON CONFLICT(id) DO UPDATE SET value=excluded.value", [text])?;
        Ok(())
    }
}

fn quota_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ParsedQuota> {
    Ok(ParsedQuota {
        account_key: row.get(0)?,
        personal_email_key: None,
        sample: sample_row(row, 1)?,
    })
}

fn sample_row(row: &rusqlite::Row<'_>, offset: usize) -> rusqlite::Result<QuotaSample> {
    Ok(QuotaSample {
        recorded_at: row.get(offset)?,
        remaining_percent: row.get(offset + 1)?,
        resets_at: row.get(offset + 2)?,
        window_minutes: row.get(offset + 3)?,
    })
}

fn downsample(points: Vec<HistoryPoint>, max_points: usize) -> Vec<HistoryPoint> {
    let max_points = max_points.clamp(4, 4096);
    if points.len() <= max_points {
        return points;
    }
    // 保留每桶首尾与极值，避免简单等距抽样掩盖一次突发消耗。
    let chunk_size = points.len().div_ceil(max_points / 4);
    let mut selected = Vec::with_capacity(max_points);
    for chunk in points.chunks(chunk_size) {
        let min = chunk
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| {
                a.sample
                    .remaining_percent
                    .total_cmp(&b.sample.remaining_percent)
            })
            .unwrap()
            .0;
        let max = chunk
            .iter()
            .enumerate()
            .max_by(|(_, a), (_, b)| {
                a.sample
                    .remaining_percent
                    .total_cmp(&b.sample.remaining_percent)
            })
            .unwrap()
            .0;
        let mut indices = vec![0, min, max, chunk.len() - 1];
        indices.sort_unstable();
        indices.dedup();
        selected.extend(indices.into_iter().map(|index| chunk[index].clone()));
    }
    selected
}
