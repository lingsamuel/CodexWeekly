use crate::{daemon::Daemon, source::CodexSource, subscriptions::SubscriptionSnapshot};
use limit_core::{
    activity::SessionCounts,
    quota::{ParsedQuota, QuotaSample},
    settings::{Preferences, Settings},
    store::Store,
};
use serde::Serialize;
use std::sync::{Mutex, MutexGuard};
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::{watch, Notify};

pub struct AppState {
    pub data: Mutex<AppData>,
    pub daemon: Daemon,
    pub refresh: Notify,
    pub activity_refresh: Notify,
    pub source_changed: watch::Sender<()>,
    pub subscription_refresh: watch::Sender<()>,
    pub shutdown: Notify,
}

pub struct AppData {
    pub store: Store,
    pub preferences: Preferences,
    pub source: Option<CodexSource>,
    pub source_revision: u64,
    pub history_revision: u64,
    pub quota: Option<ParsedQuota>,
    pub early_weekly_reset_at: Option<i64>,
    pub codex_short: Option<QuotaSample>,
    pub subscriptions: Vec<SubscriptionSnapshot>,
    pub status: &'static str,
    pub error: Option<String>,
    pub next_sample_starts_segment: bool,
    pub sessions: Option<SessionCounts>,
    pub session_error: Option<String>,
    pub activation: Option<ActivationStatus>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase", tag = "state", content = "detail")]
pub enum ActivationStatus {
    Checking,
    Attempted(String),
    Ready,
    Unavailable(String),
    Warning,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSnapshot {
    pub source_revision: u64,
    pub history_revision: u64,
    pub history_start: Option<i64>,
    pub quota: Option<QuotaSample>,
    pub early_weekly_reset_at: Option<i64>,
    pub codex_short: Option<QuotaSample>,
    pub subscriptions: Vec<SubscriptionSnapshot>,
    pub status: &'static str,
    pub error: Option<String>,
    pub locked: bool,
    pub overlay_visible: bool,
    #[serde(skip)]
    pub completion_sound: bool,
    pub settings: Settings,
    pub version: &'static str,
    pub sessions: Option<SessionCounts>,
    pub session_error: Option<String>,
    pub activation: Option<ActivationStatus>,
}

impl AppData {
    /// 读取缓存和实时采样时一并切换账号的重置证据，避免每次会话通知都查询历史。
    pub fn set_quota(&mut self, quota: Option<ParsedQuota>) {
        self.early_weekly_reset_at = quota
            .as_ref()
            .and_then(|current| self.store.early_weekly_reset_at(current).ok().flatten());
        self.quota = quota;
    }
}

impl AppState {
    pub fn lock(&self) -> Result<MutexGuard<'_, AppData>, String> {
        self.data
            .lock()
            .map_err(|_| "应用状态不可用，请退出后重新启动。".into())
    }

    /// 在持有应用状态锁时更新实际来源，采集和会话循环只使用这个已解析的实例。
    pub fn resolve_source(&self, data: &mut AppData) -> Result<CodexSource, String> {
        let result = CodexSource::resolve(&data.preferences.settings);
        if data.source.as_ref() != result.as_ref().ok() {
            data.source = result.as_ref().ok().cloned();
            data.source_revision += 1;
            data.history_revision += 1;
            let cached = data.source.as_ref().and_then(|source| {
                data.store
                    .latest_for_source(source.cache_key())
                    .ok()
                    .flatten()
            });
            data.set_quota(cached);
            data.sessions = None;
            data.codex_short = None;
            data.session_error = None;
            data.activation = None;
            data.status = "connecting";
            data.error = None;
            data.next_sample_starts_segment = true;
            // 即使切回同一来源，前一次连接的结果也属于不同的序号。
            self.source_changed.send_replace(());
        }
        result
    }

    pub fn snapshot(&self) -> Result<AppSnapshot, String> {
        let data = self.lock()?;
        Ok(AppSnapshot {
            source_revision: data.source_revision,
            history_revision: data.history_revision,
            history_start: data.store.history_start().ok().flatten(),
            quota: data.quota.as_ref().map(|quota| quota.sample.clone()),
            early_weekly_reset_at: data.early_weekly_reset_at,
            codex_short: data.codex_short.clone(),
            subscriptions: data
                .subscriptions
                .iter()
                .filter(|item| item.enabled(&data.preferences.settings))
                .cloned()
                .collect(),
            status: data.status,
            error: data.error.clone(),
            locked: data.preferences.locked,
            overlay_visible: data.preferences.overlay_visible,
            completion_sound: data.preferences.completion_sound,
            settings: data.preferences.settings.clone(),
            version: env!("CARGO_PKG_VERSION"),
            sessions: data.sessions.clone(),
            session_error: data.session_error.clone(),
            activation: data
                .activation
                .clone()
                .filter(|_| data.preferences.settings.auto_start_weekly_window),
        })
    }
}

pub fn broadcast(app: &AppHandle) {
    let app = app.clone();
    let handle = app.clone();
    // 在 UI 线程读取并发布当前快照，后台采集和设置切换的通知不会乱序覆盖托盘。
    let _ = handle.run_on_main_thread(move || {
        if let Ok(snapshot) = app.state::<AppState>().snapshot() {
            crate::tray::sync(&app, &snapshot);
            let _ = app.emit("state-changed", snapshot);
        }
    });
}

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}
