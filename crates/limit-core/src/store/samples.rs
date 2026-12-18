use super::{quota_row, sample_row, ParsedQuota, Store};
use crate::subscriptions::QuotaGroup;
use rusqlite::{params, OptionalExtension};

impl Store {
    /// Codex 账号键是十六进制散列。订阅来源键包含提供商前缀与发行版 ID。
    pub fn subscription_key(source: &str, pool: &str) -> String {
        format!("{source}:{pool}")
    }

    /// 仅用于趋势页离线回显，不把旧组放回实时额度轮播。
    pub fn subscription_history_groups(
        &self,
        source: &str,
        cutoff: i64,
    ) -> rusqlite::Result<Vec<QuotaGroup>> {
        let prefix = Self::subscription_key(source, "");
        let mut stmt = self.connection.prepare(
            "SELECT substr(account_key,length(?1)+1),last_at,remaining_percent,last_resets_at,window_minutes
             FROM samples WHERE substr(account_key,1,length(?1))=?1 AND last_at>=?2
             GROUP BY account_key HAVING recorded_at=max(recorded_at) ORDER BY last_at DESC")?;
        let rows = stmt.query_map(params![prefix, cutoff], |row| {
            let id: String = row.get(0)?;
            Ok(QuotaGroup {
                name: id.clone(),
                id,
                windows: vec![sample_row(row, 1)?],
            })
        })?;
        rows.collect()
    }

    /// 上次成功且连续采集的组才可续段。缺组、停采和断线都从新段开始。
    pub fn record_subscription(
        &self,
        source: &str,
        groups: &[QuotaGroup],
        previous: &[QuotaGroup],
    ) -> rusqlite::Result<()> {
        let tx = self.connection.unchecked_transaction()?;
        let interval = self.preferences()?.settings.poll_interval_secs as i64;
        for group in groups {
            let Some(sample) = group.primary() else {
                continue;
            };
            let disconnected = !previous
                .iter()
                .any(|g| g.id == group.id && g.primary().is_some());
            self.record_sample(
                &ParsedQuota {
                    account_key: Self::subscription_key(source, &group.id),
                    personal_email_key: None,
                    plan_type: None,
                    sample: sample.clone(),
                },
                disconnected,
                interval,
            )?;
        }
        tx.commit()
    }

    /// 旧库按原采集顺序回放，复用实时写入的合并规则。版本与数据在同一事务提交。
    pub(super) fn initialize_samples(&self) -> rusqlite::Result<()> {
        let db = &self.connection;
        if db.pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))? >= 1 {
            return Ok(());
        }
        let transaction = db.unchecked_transaction()?;
        let upgrade = db.table_exists(None, "samples")?;
        if upgrade {
            db.execute_batch(
                "DROP INDEX IF EXISTS samples_time;
                 ALTER TABLE samples RENAME TO old_samples;",
            )?;
        }
        db.execute_batch(
            "CREATE TABLE samples (
               account_key TEXT NOT NULL, recorded_at INTEGER NOT NULL,
               remaining_percent REAL NOT NULL CHECK(remaining_percent BETWEEN 0 AND 100),
               resets_at INTEGER, window_minutes INTEGER NOT NULL,
               segment_start INTEGER NOT NULL, poll_interval_secs INTEGER NOT NULL,
               last_at INTEGER NOT NULL, last_resets_at INTEGER, plan_type TEXT,
               PRIMARY KEY(account_key, recorded_at)
             );
             CREATE INDEX samples_time ON samples(recorded_at);
             CREATE TABLE weekly_observations (
               account_key TEXT NOT NULL, recorded_at INTEGER NOT NULL,
               resets_at INTEGER, PRIMARY KEY(account_key, recorded_at)
             ) WITHOUT ROWID;
             CREATE VIEW weekly_readings AS
               SELECT account_key,recorded_at,remaining_percent,resets_at FROM samples WHERE remaining_percent<100
               UNION ALL
               SELECT account_key,last_at,remaining_percent,last_resets_at FROM samples
                 WHERE remaining_percent<100 AND last_at>recorded_at
               UNION ALL
               SELECT account_key,recorded_at,100.0,resets_at FROM weekly_observations;",
        )?;
        if upgrade {
            self.import_samples()?;
            db.execute_batch("DROP TABLE old_samples")?;
        }
        db.pragma_update(None, "user_version", 1)?;
        transaction.commit()?;
        if upgrade {
            // VACUUM 必须在事务外执行。只在旧库升级时回收空间，正常启动不重写数据库。
            db.execute_batch("VACUUM; PRAGMA wal_checkpoint(TRUNCATE);")?;
        }
        Ok(())
    }

    fn import_samples(&self) -> rusqlite::Result<()> {
        let mut statement = self.connection.prepare(
            "SELECT account_key,recorded_at,remaining_percent,resets_at,window_minutes,NULL,
                    segment_start,poll_interval_secs FROM old_samples ORDER BY recorded_at,rowid",
        )?;
        let mut rows = statement.query([])?;
        let mut previous = None;
        while let Some(row) = rows.next()? {
            let quota = quota_row(row)?;
            let segment = row.get::<_, i64>(6)?;
            // 旧版重置时刻每次后移也会分段。同一重置时间下的分段仍代表连接中断。
            let disconnected = previous
                .is_some_and(|(start, reset)| start != segment && reset == quota.sample.resets_at);
            self.record_sample(&quota, disconnected, row.get(7)?)?;
            previous = Some((segment, quota.sample.resets_at));
        }
        Ok(())
    }

    /// 调用方持有事务。跨度从首次读数开始，断线阈值从最近一次确认计算。
    pub(super) fn record_sample(
        &self,
        quota: &ParsedQuota,
        disconnected: bool,
        interval: i64,
    ) -> rusqlite::Result<()> {
        let current = &quota.sample;
        let db = &self.connection;
        let mut segment = current.recorded_at;
        // Codex 切换账号会断段；订阅各池并行采集，只与同池的上一次读数比较。
        let subscription = quota.account_key.contains(':');
        let filter = if subscription {
            "account_key=?1"
        } else {
            "account_key NOT GLOB '*:*'"
        };
        let mut stmt = db.prepare_cached(&format!(
            "SELECT account_key,last_at,remaining_percent,last_resets_at,window_minutes,plan_type,
                    segment_start,poll_interval_secs,rowid FROM samples WHERE {filter}
             ORDER BY recorded_at DESC,rowid DESC LIMIT 1"
        ))?;
        let previous = stmt
            .query_row(
                rusqlite::params_from_iter(subscription.then_some(&quota.account_key)),
                |row| {
                    Ok((
                        quota_row(row)?,
                        row.get::<_, i64>(6)?,
                        row.get::<_, i64>(7)?,
                        row.get::<_, i64>(8)?,
                    ))
                },
            )
            .optional()?;

        // 已有用量时，历史首尾就能证明窗口已启动。只有满额仍需区分固定和滚动重置。
        if !subscription && current.remaining_percent == 100.0 {
            self.record_observation(quota)?;
        }
        if let Some((last, start, poll, id)) = previous {
            let sample = last.sample;
            if !disconnected
                && last.account_key == quota.account_key
                && sample.window_minutes == current.window_minutes
                && (0..=(poll * 3).max(180)).contains(&(current.recorded_at - sample.recorded_at))
            {
                // 同值切换套餐仍保留新端点，实测曲线的连续性继续由原有规则决定。
                let same_value = current.remaining_percent == sample.remaining_percent;
                if same_value && quota.plan_type == last.plan_type {
                    db.prepare_cached(
                        "UPDATE samples SET last_at=?1,last_resets_at=?2,poll_interval_secs=?3,
                           resets_at=CASE WHEN recorded_at=?1 THEN ?2 ELSE resets_at END WHERE rowid=?4",
                    )?.execute(params![current.recorded_at, current.resets_at, interval, id])?;
                    return Ok(());
                }
                if same_value
                    || (current.resets_at == sample.resets_at
                        && (current.resets_at.is_some()
                            || current.remaining_percent < sample.remaining_percent))
                {
                    segment = start;
                }
            }
        }
        db.prepare_cached(
            "INSERT INTO samples(account_key,recorded_at,remaining_percent,resets_at,window_minutes,
                                 segment_start,poll_interval_secs,last_at,last_resets_at,plan_type)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?2,?4,?8) ON CONFLICT(account_key,recorded_at) DO UPDATE SET
             remaining_percent=excluded.remaining_percent,resets_at=excluded.resets_at,window_minutes=excluded.window_minutes,
             segment_start=excluded.segment_start,poll_interval_secs=excluded.poll_interval_secs,
             last_at=excluded.last_at,last_resets_at=excluded.last_resets_at,plan_type=excluded.plan_type",
        )?.execute(params![quota.account_key,current.recorded_at,current.remaining_percent,current.resets_at,
                            current.window_minutes,segment,interval,quota.plan_type])?;
        Ok(())
    }
}
