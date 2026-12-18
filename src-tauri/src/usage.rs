use crate::{
    activity,
    source::CodexSource,
    state::{now, AppState},
    subscriptions::Provider,
};
use limit_core::store::{usage::UsageReport, Store};
use std::time::Duration;
use tauri::{AppHandle, Manager, State};

// 共享索引只允许一个写入者。独立于主状态锁和 daemon 连接，避免首次扫描阻塞圆环刷新。
pub(crate) static INDEX_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// 会话分析独立注册，未注册的订阅仍可查询选区实测消耗。
const LOG_ADAPTERS: &[(Provider, &str)] = &[
    (Provider::Antigravity, "--antigravity-logs"),
    (Provider::Grok, "--grok-logs"),
];

/// 前端只提供选区与趋势标识，实际来源由应用状态确定。
#[tauri::command]
pub async fn get_usage(
    app: AppHandle,
    state: State<'_, AppState>,
    start_ms: i64,
    end_ms: i64,
    revision: u64,
    provider: Option<Provider>,
    pool: Option<String>,
) -> Result<UsageReport, String> {
    if start_ms >= end_ms {
        return Err("请在额度图上拖选时间段。".into());
    }
    let scan = INDEX_LOCK.lock().await;
    let changed = "当前额度来源或账号已变化，请重新选择。";
    let (source, source_revision, account_or_pool, cutoff) = {
        let data = state.lock()?;
        let (source, id) = data
            .history_source(provider, revision, pool.as_deref())
            .ok_or(changed)?;
        (
            source.clone(),
            data.source_revision,
            id.to_owned(),
            data.preferences.settings.history_cutoff(now()) * 1000,
        )
    };
    let range = start_ms.max(cutoff)..end_ms;
    if range.is_empty() {
        return Err("选区已超出历史保留期限。".into());
    }
    let (home, logs, key) = if let Some(provider) = provider {
        // 目录不可用时仍可计算实测消耗，并提示统计不完整。
        let logs = match LOG_ADAPTERS.iter().find(|(id, _)| *id == provider) {
            Some((_, argument)) => {
                Some(source.subscription_logs(argument).await.unwrap_or_default())
            }
            None => None,
        };
        (Default::default(), logs, provider.source_key(&source))
    } else {
        (
            source
                .usage_home(state.daemon.codex_home(source_revision))
                .await?,
            None,
            source.cache_key().to_owned(),
        )
    };
    let db = app
        .path()
        .app_data_dir()
        .map_err(|_| "无法访问应用数据。")?
        .join(crate::DATABASE_NAME);
    let mut report = tauri::async_runtime::spawn_blocking(move || {
        let _scan = scan;
        let store = Store::open(&db).map_err(|_| "无法打开用量索引。".to_owned())?;
        if provider.is_some() {
            store.subscription_usage(logs.as_ref(), &key, &account_or_pool, range, cutoff)
        } else {
            store.usage(&home, &key, &account_or_pool, range, cutoff)
        }
        .map_err(|err| err.to_string())
    })
    .await
    .map_err(|_| "本地用量分析中断。")??;
    report.source = match &source {
        CodexSource::Windows => "Windows 本机".to_owned(),
        CodexSource::Wsl { distro, .. } => format!("WSL · {distro}"),
    };
    if provider.is_some() {
        state
            .lock()?
            .history_source(provider, revision, pool.as_deref())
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
