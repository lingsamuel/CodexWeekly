use crate::{activity, source::CodexSource, state::AppState};
use limit_core::store::{usage::UsageReport, Store};
use std::time::Duration;
use tauri::{AppHandle, Manager, State};

// 共享索引只允许一个写入者。独立于主状态锁和 daemon 连接，避免首次扫描阻塞圆环刷新。
static INDEX_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// 前端提供毫秒选区、历史序号和可选的 AGY 模型组，实际来源由应用状态确定。
#[tauri::command]
pub async fn get_usage(
    app: AppHandle,
    state: State<'_, AppState>,
    start_ms: i64,
    end_ms: i64,
    revision: u64,
    pool: Option<String>,
) -> Result<UsageReport, String> {
    if start_ms >= end_ms {
        return Err("请在额度图上拖选时间段。".into());
    }
    let scan = INDEX_LOCK.lock().await;
    let changed = "当前额度来源或账号已变化，请重新选择。";
    let (source, source_revision, account_or_pool) = {
        let data = state.lock()?;
        if let Some(pool) = &pool {
            (
                data.antigravity_source(revision, pool)
                    .ok_or(changed)?
                    .clone(),
                revision,
                pool.clone(),
            )
        } else {
            if data.history_revision != revision {
                return Err(changed.into());
            }
            (
                data.source.clone().ok_or(changed)?,
                data.source_revision,
                data.quota.as_ref().ok_or(changed)?.account_key.clone(),
            )
        }
    };
    let (home, logs) = if pool.is_some() {
        // 目录不可用时仍可从本机数据库计算选区内的观测消耗。
        (
            Default::default(),
            Some(source.antigravity_logs().await.unwrap_or_default()),
        )
    } else {
        (
            source
                .usage_home(state.daemon.codex_home(source_revision))
                .await?,
            None,
        )
    };
    let key = source.cache_key().to_owned();
    let db = app
        .path()
        .app_data_dir()
        .map_err(|_| "无法访问应用数据。")?
        .join(crate::DATABASE_NAME);
    let mut report = tauri::async_runtime::spawn_blocking(move || {
        let _scan = scan;
        let store = Store::open(&db).map_err(|_| "无法打开用量索引。".to_owned())?;
        let cutoff = crate::state::history_cutoff() * 1000;
        if let Some(logs) = logs {
            store.antigravity_usage(&logs, &key, &account_or_pool, start_ms..end_ms, cutoff)
        } else {
            store.usage(&home, &key, &account_or_pool, start_ms..end_ms, cutoff)
        }
        .map_err(|err| err.to_string())
    })
    .await
    .map_err(|_| "本地用量分析中断。")??;
    report.source = match &source {
        CodexSource::Windows => "Windows 本机".to_owned(),
        CodexSource::Wsl { distro, .. } => format!("WSL · {distro}"),
    };
    if let Some(pool) = pool {
        state
            .lock()?
            .antigravity_source(revision, &pool)
            .ok_or(changed)?;
        return Ok(report);
    }
    if state.lock()?.history_revision != revision {
        return Err(changed.into());
    }
    // 名称来自只读接口。daemon 离线时仍保留本地索引的标题与目录归属。
    let _ = tokio::time::timeout(
        Duration::from_secs(3),
        activity::describe_usage(&state.daemon, &source, source_revision, &mut report),
    )
    .await;
    if state.lock()?.history_revision != revision {
        return Err(changed.into());
    }
    Ok(report)
}
