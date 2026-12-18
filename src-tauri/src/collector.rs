use crate::{
    daemon::Daemon,
    source::{AppServerMode, CodexSource},
    state::{broadcast, now, ActivationStatus, AppData, AppState},
    weekly_activation,
};
use limit_core::{
    quota::{ParsedQuota, QuotaSample},
    quota_rpc::{read_windows, read_windows_with_rpc},
    store::{is_rolling_estimate, ActivationDecision, ACTIVATION_SAMPLE_INTERVAL},
    weekly_activation_rpc::ActivationOutcome,
};
use std::time::Duration;
use tauri::{AppHandle, Manager};
use tokio::io::BufReader;

pub(crate) async fn fetch(
    daemon: &Daemon,
    source: &CodexSource,
    revision: u64,
) -> Result<(ParsedQuota, Option<QuotaSample>, &'static str), String> {
    // 连不上 daemon 或无法验证周额度时，沿用独立进程查询，额度与会话故障各自处理。
    let preferred = tokio::time::timeout(
        Duration::from_secs(12),
        read_windows_with_rpc(
            |request| daemon.rpc(source, revision, request),
            source.cache_key(),
            now,
        ),
    )
    .await;
    if let Ok(Ok((quota, short))) = preferred {
        return Ok((quota, short, "daemon"));
    }
    fetch_stdio(source)
        .await
        .map(|(quota, short)| (quota, short, "stdio"))
}

async fn fetch_stdio(source: &CodexSource) -> Result<(ParsedQuota, Option<QuotaSample>), String> {
    let mut child = source
        .app_server(AppServerMode::Quota)
        .await?
        .spawn()
        .map_err(|_| source.launch_error())?;
    let mut writer = child.stdin.take().ok_or("无法连接 Codex app-server。")?;
    let mut reader = BufReader::new(child.stdout.take().ok_or("无法读取 Codex 输出。")?);
    let result = tokio::time::timeout(
        Duration::from_secs(25),
        read_windows(&mut reader, &mut writer, source.cache_key(), now),
    )
    .await
    .unwrap_or_else(|_| Err("读取 Codex 额度超时，请检查所选实例的网络。".into()));
    // WSL 通过父管道 EOF 回收进程组，原生 app-server 也可正常退出。
    drop(writer);
    drop(reader);
    let _ = tokio::time::timeout(Duration::from_secs(3), child.wait()).await;
    result
}

pub fn start(app: AppHandle) {
    let monitor_app = app.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            let state = monitor_app.state::<AppState>();
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(10)) => {},
                _ = state.shutdown.notified() => return,
            }
            let _ = crate::windows::ensure_overlay_on_screen(&monitor_app);
        }
    });
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        let mut source_changed = state.source_changed.subscribe();
        loop {
            let (source, revision, changed) = {
                let Ok(mut data) = state.lock() else {
                    return;
                };
                let previous = data.source_revision;
                let source = state.resolve_source(&mut data);
                source_changed.borrow_and_update();
                (
                    source,
                    data.source_revision,
                    previous != data.source_revision,
                )
            };
            if changed {
                broadcast(&app);
            }
            let result = match source {
                Ok(source) => tokio::select! {
                    result = fetch(&state.daemon, &source, revision) => result.map(|(quota, short, _)| (source, quota, short)),
                    _ = source_changed.changed() => continue,
                    _ = state.shutdown.notified() => return,
                },
                Err(error) => Err(error),
            };
            let (decision, candidate) = {
                let Ok(mut data) = state.lock() else { return };
                if data.source_revision != revision {
                    continue;
                }
                match result {
                    Ok((source, quota, short)) => {
                        let decision = record_quota(&mut data, &source, &quota);
                        let candidate =
                            (decision == ActivationDecision::Send).then(|| (source, quota.clone()));
                        data.set_quota(Some(quota));
                        data.codex_short = short;
                        (decision, candidate)
                    }
                    Err(error) => {
                        data.status = "offline";
                        data.error = Some(error);
                        data.next_sample_starts_segment = true;
                        (ActivationDecision::Idle, None)
                    }
                }
            };
            broadcast(&app);
            let mut check_again = decision == ActivationDecision::CheckAgain;
            if let Some((source, quota)) = candidate {
                let result = tokio::select! {
                    result = attempt_activation(&app, &state, &source, revision, &quota) => result,
                    _ = state.shutdown.notified() => return,
                };
                let attempted = matches!(result, Ok(ActivationOutcome::Attempted { .. }));
                check_again = matches!(result, Ok(ActivationOutcome::Skipped));
                if let Ok(mut data) = state.lock() {
                    if data.source_revision == revision
                        && data.preferences.settings.auto_start_weekly_window
                    {
                        match result {
                            Ok(ActivationOutcome::Skipped) => {}
                            Ok(ActivationOutcome::Attempted {
                                number,
                                output_received,
                            }) => {
                                let detail = if output_received {
                                    "已确认模型执行"
                                } else {
                                    "执行结果待确认"
                                };
                                data.activation = Some(ActivationStatus::Attempted(format!(
                                    "第 {number} 次尝试{detail}，正在复查重置时间。"
                                )));
                            }
                            Err(error) => {
                                data.activation = Some(ActivationStatus::Unavailable(error))
                            }
                        }
                    }
                }
                broadcast(&app);
                if attempted {
                    continue;
                }
            }
            let mut seconds = state
                .lock()
                .map(|data| data.preferences.settings.poll_interval_secs)
                .unwrap_or(60);
            if check_again {
                seconds = seconds.min(ACTIVATION_SAMPLE_INTERVAL as u64);
            }
            // 单一循环串行采集。来源切换立即取消旧连接，普通刷新请求合并到下一轮。
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(seconds)) => {},
                _ = source_changed.changed() => {},
                _ = state.refresh.notified() => {},
                _ = state.shutdown.notified() => return,
            }
        }
    });
}

fn record_quota(
    data: &mut AppData,
    source: &CodexSource,
    quota: &ParsedQuota,
) -> ActivationDecision {
    if data.quota.as_ref().map(|last| &last.account_key) != Some(&quota.account_key) {
        data.history_revision += 1;
        data.activation = None;
    }
    let cutoff = data.preferences.settings.history_cutoff(now());
    let persisted = data
        .store
        .record_for_source(source.cache_key(), quota, data.next_sample_starts_segment)
        .and_then(|_| data.store.prune(cutoff));
    if persisted.is_err() {
        data.status = "offline";
        data.next_sample_starts_segment = true;
        data.error =
            Some("额度已读取，但本地历史保存失败。请检查应用数据目录的可用空间和权限。".into());
        return ActivationDecision::Idle;
    }
    data.status = "online";
    data.error = None;
    data.next_sample_starts_segment = false;
    // 关闭功能时仍处理已启动的周期，重开后沿用当前周期正确的尝试次数。
    let decision = data.store.weekly_activation(quota);
    if !data.preferences.settings.auto_start_weekly_window {
        data.activation = None;
        return ActivationDecision::Idle;
    }
    match decision {
        Ok(decision) => {
            match decision {
                ActivationDecision::Idle => {
                    if !matches!(data.activation, Some(ActivationStatus::Ready)) {
                        data.activation = None;
                    }
                }
                ActivationDecision::Settled => data.activation = Some(ActivationStatus::Ready),
                ActivationDecision::Warn => data.activation = Some(ActivationStatus::Warning),
                ActivationDecision::Send | ActivationDecision::CheckAgain => {
                    if matches!(data.activation, None | Some(ActivationStatus::Ready)) {
                        data.activation = Some(ActivationStatus::Checking);
                    }
                }
            }
            decision
        }
        Err(_) => {
            data.activation = Some(ActivationStatus::Unavailable(
                "无法保存周窗口尝试记录。".into(),
            ));
            ActivationDecision::Idle
        }
    }
}

async fn attempt_activation(
    app: &AppHandle,
    state: &AppState,
    source: &CodexSource,
    revision: u64,
    quota: &ParsedQuota,
) -> Result<ActivationOutcome, String> {
    let directory = app
        .path()
        .app_data_dir()
        .map_err(|_| "无法定位应用数据目录。")?;
    weekly_activation::attempt(source, &directory, |fresh| {
        let data = state.lock()?;
        if data.source_revision != revision
            || !data.preferences.settings.auto_start_weekly_window
            || !is_rolling_estimate(&fresh.sample)
        {
            return Ok(None);
        }
        let same = data
            .store
            .same_quota_account(&quota.account_key, &fresh.account_key)
            .map_err(|_| "无法确认隔离会话的 Codex 账号。")?;
        if !same {
            return Err("隔离会话与当前读取额度的 Codex 账号不一致。".into());
        }
        data.store
            .reserve_weekly_activation(quota, now())
            .map_err(|_| "无法保存周窗口尝试记录。".into())
    })
    .await
}
