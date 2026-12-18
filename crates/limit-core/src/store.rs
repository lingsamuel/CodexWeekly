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
    #[serde(skip)]
    pub plan_type: Option<String>,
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
        store.initialize_plan_types()?;
        Ok(store)
    }

    /// 旧采样不能用今天的套餐回填。仅让 Codex 的日志断点失效，下次选区分析再逐文件补索引。
    fn initialize_plan_types(&self) -> rusqlite::Result<()> {
        let db = &self.connection;
        if db.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))? >= 4 {
            return Ok(());
        }
        let tx = db.unchecked_transaction()?;
        // 从最早的数据库回放采样时，已经使用支持套餐的同值压缩逻辑。
        if !tx.column_exists(None, "samples", "plan_type")? {
            tx.execute_batch("ALTER TABLE samples ADD COLUMN plan_type TEXT;")?;
        }
        tx.execute_batch(
            "ALTER TABLE source_latest ADD COLUMN plan_type TEXT;
             ALTER TABLE usage_events ADD COLUMN plan_type TEXT;
             UPDATE usage_logs SET position=0 WHERE source_key NOT GLOB '*:*';",
        )?;
        tx.pragma_update(None, "user_version", 4)?;
        tx.commit()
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
            "SELECT account_key,last_at,remaining_percent,last_resets_at,window_minutes,plan_type FROM samples
             WHERE account_key NOT GLOB '*:*' ORDER BY recorded_at DESC,rowid DESC LIMIT 1",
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
            "INSERT INTO source_latest(source_key,account_key,recorded_at,remaining_percent,resets_at,window_minutes,plan_type)
             VALUES(?1,?2,?3,?4,?5,?6,?7) ON CONFLICT(source_key) DO UPDATE SET account_key=excluded.account_key,
             recorded_at=excluded.recorded_at,remaining_percent=excluded.remaining_percent,
             resets_at=excluded.resets_at,window_minutes=excluded.window_minutes,plan_type=excluded.plan_type",
            params![source, quota.account_key, sample.recorded_at, sample.remaining_percent, sample.resets_at, sample.window_minutes, quota.plan_type],
        )?;
        transaction.commit()
    }

    pub fn latest_for_source(&self, source: &str) -> rusqlite::Result<Option<ParsedQuota>> {
        self.connection.query_row(
            "SELECT account_key,recorded_at,remaining_percent,resets_at,window_minutes,plan_type FROM source_latest WHERE source_key=?1",
            [source], quota_row,
        ).optional()
    }

    /// 曲线、悬停与区间统计共用同值区间的完整首尾点。再次抽样会改变余量变化的时刻。
    /// 范围外的端点裁切到边界，标记为仅供绘图和悬停使用。
    pub fn history(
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
                      segment_start, recorded_at<?2 AS clipped, account_key, id, plan_type FROM spans
               UNION ALL
               SELECT MIN(last_at,?3), remaining_percent, last_resets_at, window_minutes,
                      segment_start, last_at>?3, account_key, id, plan_type FROM spans WHERE last_at>recorded_at
             )
             SELECT at,remaining_percent,resets_at,window_minutes,segment_start,clipped,plan_type FROM endpoints
             ORDER BY at,clipped,(account_key=(SELECT key FROM current_account)) DESC,id DESC",
        )?;
        let mut points = statement
            .query_map(params![account, since, until], |row| {
                Ok(HistoryPoint {
                    sample: sample_row(row, 0)?,
                    segment: row.get::<_, i64>(4)?.to_string(),
                    clipped: row.get(5)?,
                    plan_type: row.get(6)?,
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

    /// 从已有时间索引取得最早记录。各 Tab 共用时间轴，切换时不截断当前范围。
    pub fn history_start(&self) -> rusqlite::Result<Option<i64>> {
        self.connection
            .query_row("SELECT min(recorded_at) FROM samples", [], |row| row.get(0))
    }

    pub fn prune(&self, before: i64) -> rusqlite::Result<()> {
        if before == 0 {
            return Ok(());
        }
        let transaction = self.connection.unchecked_transaction()?;
        self.prune_before(&transaction, before)?;
        transaction.commit()
    }

    fn prune_before(
        &self,
        transaction: &rusqlite::Transaction<'_>,
        before: i64,
    ) -> rusqlite::Result<()> {
        transaction.execute(
            "DELETE FROM samples WHERE recorded_at<?1 AND last_at<?1",
            [before],
        )?;
        transaction.execute(
            "DELETE FROM weekly_observations WHERE recorded_at<?1",
            [before],
        )?;
        transaction.execute(
            "DELETE FROM usage_boundaries WHERE at_ms<?1",
            [before * 1000],
        )?;
        transaction.execute("DELETE FROM usage_events WHERE at_ms<?1", [before * 1000])?;
        self.prune_usage_turns(before * 1000)?;
        transaction.execute("DELETE FROM source_latest WHERE recorded_at<?1", [before])?;
        Ok(())
    }

    /// 保存期限与清理同一事务提交。放宽时只让断点失效，下次分析按需重读原始日志。
    pub fn update_retention(&self, preferences: &Preferences, now: i64) -> rusqlite::Result<()> {
        let tx = self.connection.unchecked_transaction()?;
        let old = self.preferences()?.settings.history_retention_days;
        let new = preferences.settings.history_retention_days;
        self.save_preferences(preferences)?;
        if old.is_some_and(|days| new.is_none_or(|n| n > days)) {
            tx.execute("UPDATE usage_logs SET position=0", [])?;
        }
        let cutoff = preferences.settings.history_cutoff(now);
        if cutoff > 0 {
            self.prune_before(&tx, cutoff)?;
        }
        tx.commit()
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
        plan_type: row.get(5)?,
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
