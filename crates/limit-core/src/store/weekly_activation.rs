use super::{sample_row, Store};
use crate::quota::{ParsedQuota, QuotaSample, WEEK_MINUTES};
use rusqlite::{params, OptionalExtension};

pub const ACTIVATION_SAMPLE_INTERVAL: i64 = 30;
const CLOCK_TOLERANCE: u64 = 15;
const WEEK_SECONDS: i64 = WEEK_MINUTES as i64 * 60;
const MAX_ATTEMPTS: u8 = 3;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ActivationDecision {
    Idle,
    Settled,
    CheckAgain,
    Send,
    Warn,
}

#[derive(Default)]
struct AttemptHistory {
    attempts: u8,
    attempted_at: i64,
    warned: bool,
}

/// 从额度服务返回的原始采样判断日期是否仍为「当前时刻加七天」。
pub fn is_rolling_estimate(sample: &QuotaSample) -> bool {
    sample.remaining_percent == 100.0
        && sample.resets_at.is_some_and(|reset| {
            reset.abs_diff(sample.recorded_at.saturating_add(WEEK_SECONDS)) <= CLOCK_TOLERANCE
        })
}

fn continues_rolling(previous: &QuotaSample, current: &QuotaSample) -> bool {
    is_rolling_estimate(previous)
        && is_rolling_estimate(current)
        && previous
            .resets_at
            .zip(current.resets_at)
            .is_some_and(|(before, after)| {
                after > before
                    && (after - before).abs_diff(current.recorded_at - previous.recorded_at)
                        <= CLOCK_TOLERANCE
            })
}

impl Store {
    /// 从同账号已保存的周额度读取最近一次提前恢复的新窗口起点，供社区公告匹配。
    pub fn early_weekly_reset_at(&self, quota: &ParsedQuota) -> rusqlite::Result<Option<i64>> {
        // 同值段的尾部可能已变成另一条滚动预估。用旧段末次确认对比新段首次读数，
        // 只在原周期尚未到期且两次采样之间开启了新周期时认定为提前恢复。
        self.account_query(
            ", changes AS (
               SELECT recorded_at, remaining_percent, resets_at, window_minutes,
                      resets_at - ?3 AS started_at,
                      lag(last_at) OVER history AS previous_at,
                      lag(last_resets_at) OVER history AS previous_end,
                      lag(remaining_percent) OVER history AS previous_remaining,
                      lag(window_minutes) OVER history AS previous_minutes
               FROM samples
               WHERE account_key IN (SELECT key FROM account_history) AND recorded_at<=?2
               WINDOW history AS (ORDER BY recorded_at, rowid)
             )
             SELECT min(started_at, recorded_at) FROM changes
             WHERE window_minutes=?4 AND previous_minutes=?4
               AND remaining_percent>previous_remaining AND previous_end>recorded_at
               AND resets_at>previous_end+?5 AND previous_at<recorded_at
               AND started_at BETWEEN previous_at-?5 AND recorded_at+?5
             ORDER BY recorded_at DESC LIMIT 1",
        )?
        .query_row(
            params![
                quota.account_key,
                quota.sample.recorded_at,
                WEEK_SECONDS,
                WEEK_MINUTES,
                CLOCK_TOLERANCE as i64
            ],
            |row| row.get(0),
        )
        .optional()
    }

    /// 仅合并已由 Codex 账号信息确认过的同一身份。
    pub fn same_quota_account(&self, expected: &str, actual: &str) -> rusqlite::Result<bool> {
        self.account_query("SELECT EXISTS(SELECT 1 FROM account_history WHERE key=?2)")?
            .query_row(params![expected, actual], |row| row.get(0))
    }

    fn activation_attempts(&self, account: &str) -> rusqlite::Result<AttemptHistory> {
        Ok(self
            .account_query(
                "SELECT attempts,attempted_at,warned FROM weekly_activation
             WHERE account_key IN (SELECT key FROM account_history)
             ORDER BY attempted_at DESC, attempts DESC LIMIT 1",
            )?
            .query_row([account], |row| {
                Ok(AttemptHistory {
                    attempts: row.get(0)?,
                    attempted_at: row.get(1)?,
                    warned: row.get(2)?,
                })
            })
            .optional()?
            .unwrap_or_default())
    }

    fn write_activation(&self, account: &str, history: &AttemptHistory) -> rusqlite::Result<()> {
        self.account_query(
            "INSERT INTO weekly_activation(account_key,attempts,attempted_at,warned)
             VALUES((SELECT key FROM current_account),?2,?3,?4)
             ON CONFLICT(account_key) DO UPDATE SET attempts=excluded.attempts,
             attempted_at=excluded.attempted_at,warned=excluded.warned",
        )?
        .execute(params![
            account,
            history.attempts,
            history.attempted_at,
            history.warned
        ])?;
        Ok(())
    }

    /// 确认窗口需要相隔至少 30 秒的原始读数。保留间隔内的手动刷新、最近可比较
    /// 的读数及一次旧窗口证据。秒级主键使每个账号最多占用 32 行。
    pub(super) fn record_observation(&self, quota: &ParsedQuota) -> rusqlite::Result<()> {
        let sample = &quota.sample;
        self.connection
            .prepare_cached(
                "INSERT OR REPLACE INTO weekly_observations(account_key,recorded_at,resets_at)
                 VALUES(?1,?2,?3)",
            )?
            .execute(params![
                quota.account_key,
                sample.recorded_at,
                sample.resets_at
            ])?;
        self.connection
            .prepare_cached(
                "DELETE FROM weekly_observations WHERE account_key=?1
                 AND recorded_at < (SELECT MAX(recorded_at) FROM weekly_observations
                                WHERE account_key=?1 AND recorded_at<=?2)
                 AND recorded_at IS NOT (SELECT MAX(recorded_at) FROM weekly_observations
                                WHERE account_key=?1 AND recorded_at<=?2
                                  AND resets_at<=recorded_at+?3)",
            )?
            .execute(params![
                quota.account_key,
                sample.recorded_at - ACTIVATION_SAMPLE_INTERVAL,
                WEEK_SECONDS - ACTIVATION_SAMPLE_INTERVAL
            ])?;
        Ok(())
    }

    /// 采样成功后调用。需要两次新读数来确认重试，避免把服务更新延迟当成本轮失败。
    pub fn weekly_activation(&self, quota: &ParsedQuota) -> rusqlite::Result<ActivationDecision> {
        let account = &quota.account_key;
        let current = &quota.sample;
        let history = self.activation_attempts(account)?;
        let previous = if current.remaining_percent == 100.0 {
            self.account_query(
                "SELECT recorded_at,remaining_percent,resets_at,?3 FROM weekly_readings
                 WHERE account_key IN (SELECT key FROM account_history) AND recorded_at<=?2
                 ORDER BY recorded_at DESC,(account_key=(SELECT key FROM current_account)) DESC LIMIT 1",
            )?
            .query_row(
                params![account, current.recorded_at - ACTIVATION_SAMPLE_INTERVAL, WEEK_MINUTES],
                |row| sample_row(row, 0),
            )
            .optional()?
        } else {
            None
        };

        let stable = current.resets_at.is_some()
            && previous
                .as_ref()
                .is_some_and(|sample| sample.resets_at == current.resets_at);
        if current.remaining_percent < 100.0 || stable {
            if history.attempts != 0 {
                self.account_query(
                    "DELETE FROM weekly_activation WHERE account_key IN (SELECT key FROM account_history)",
                )?.execute([account])?;
                return Ok(ActivationDecision::Settled);
            }
            return Ok(ActivationDecision::Idle);
        }
        if history.warned {
            return Ok(ActivationDecision::Warn);
        }

        let pending = is_rolling_estimate(current) || history.attempts != 0;
        let Some(previous) = previous.filter(|sample| {
            sample.recorded_at > history.attempted_at && continues_rolling(sample, current)
        }) else {
            return Ok(if pending {
                ActivationDecision::CheckAgain
            } else {
                ActivationDecision::Idle
            });
        };
        if history.attempts == MAX_ATTEMPTS {
            self.write_activation(
                account,
                &AttemptHistory {
                    warned: true,
                    ..history
                },
            )?;
            return Ok(ActivationDecision::Warn);
        }
        // 已用额度或此前明显短于七天的倒计时，表明曾有一个已经启动的周窗口。
        // 这也允许剩余百分比一直被服务约整为 100% 的账号触发下一次重置。
        if history.attempts == 0 {
            let had_window = self
                .account_query(
                    "SELECT EXISTS(SELECT 1 FROM weekly_readings
                 WHERE account_key IN (SELECT key FROM account_history) AND recorded_at<?2
                 AND (remaining_percent<100 OR resets_at<=recorded_at+?3))",
                )?
                .query_row(
                    params![
                        account,
                        previous.recorded_at,
                        WEEK_SECONDS - ACTIVATION_SAMPLE_INTERVAL
                    ],
                    |row| row.get::<_, bool>(0),
                )?;
            if !had_window {
                return Ok(ActivationDecision::Idle);
            }
        }
        Ok(ActivationDecision::Send)
    }

    /// 在写入 turn/start 前记录尝试。即使程序在收到回执前退出，次数也不会重置。
    pub fn reserve_weekly_activation(
        &self,
        quota: &ParsedQuota,
        at: i64,
    ) -> rusqlite::Result<Option<u8>> {
        let transaction = self.connection.unchecked_transaction()?;
        if self.weekly_activation(quota)? != ActivationDecision::Send {
            transaction.commit()?;
            return Ok(None);
        }
        let history = self.activation_attempts(&quota.account_key)?;
        let attempts = history.attempts + 1;
        self.write_activation(
            &quota.account_key,
            &AttemptHistory {
                attempts,
                attempted_at: at,
                warned: false,
            },
        )?;
        transaction.commit()?;
        Ok(Some(attempts))
    }
}
