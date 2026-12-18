use crate::{
    source::{wsl_bridge, CodexSource},
    state::{broadcast, history_cutoff, now, AppData, AppState},
};
use limit_core::{
    quota::WEEK_MINUTES,
    settings::Settings,
    store::Store,
    subscriptions::{parse_antigravity, parse_grok, QuotaGroup},
};
use serde::Serialize;
use std::{process::Stdio, time::Duration};
use tauri::{AppHandle, Manager};
use tokio::io::AsyncReadExt;

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Provider {
    Antigravity,
    Grok,
}

impl Provider {
    fn argument(self) -> &'static str {
        match self {
            Self::Antigravity => "--antigravity-usage",
            Self::Grok => "--grok-usage",
        }
    }

    fn unavailable(self) -> &'static str {
        match self {
            Self::Antigravity => "请在默认 WSL 发行版确认已登录 Antigravity，并检查 agy usage --json。",
            Self::Grok => "Grok 仅支持 Unified 2.x。请在默认 WSL 发行版用 grok --version 确认版本，登录后检查 grok usage --json。",
        }
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SubscriptionSnapshot {
    provider: Provider,
    #[serde(skip)]
    source: Option<CodexSource>,
    revision: u64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    history_groups: Vec<QuotaGroup>,
    #[serde(skip_serializing_if = "Option::is_none")]
    history_error: Option<String>,
    status: &'static str,
    groups: Vec<QuotaGroup>,
    error: Option<String>,
}

impl SubscriptionSnapshot {
    fn new(provider: Provider) -> Self {
        Self {
            provider,
            source: None,
            revision: 0,
            history_groups: Vec::new(),
            history_error: None,
            status: "connecting",
            groups: Vec::new(),
            error: None,
        }
    }

    /// 停用或更换发行版立即作废在途请求，切回同一发行版也不复用旧序号。
    pub fn reset(&mut self) {
        let revision = self.revision + 1;
        *self = Self::new(self.provider);
        self.revision = revision;
    }

    fn select_source(&mut self, source: Option<CodexSource>, store: &Store) {
        self.reset();
        if let (Provider::Antigravity, Some(instance)) = (self.provider, &source) {
            match store.antigravity_history_groups(instance.cache_key(), history_cutoff()) {
                Ok(groups) => self.history_groups = groups,
                Err(_) => self.history_error = Some("无法恢复 AGY 额度历史。".into()),
            }
        }
        self.source = source;
    }

    /// 历史组与实时轮播分开维护。短窗不能代替缺失的周余量。
    fn record_history(&mut self, store: &Store, groups: &[QuotaGroup]) {
        let (Provider::Antigravity, Some(source)) = (self.provider, &self.source) else {
            return;
        };
        let previous = if self.status == "online" && self.history_error.is_none() {
            self.groups.as_slice()
        } else {
            &[]
        };
        if store
            .record_antigravity(source.cache_key(), groups, previous)
            .and_then(|_| store.prune(history_cutoff()))
            .is_err()
        {
            self.history_error = Some("AGY 额度已读取，但本地历史保存失败。".into());
            return;
        }
        self.history_error = None;
        let cutoff = history_cutoff();
        self.history_groups
            .retain(|g| g.windows.iter().any(|s| s.recorded_at >= cutoff));
        for group in groups {
            if !group
                .windows
                .iter()
                .any(|s| s.window_minutes == WEEK_MINUTES)
            {
                continue;
            }
            if let Some(old) = self.history_groups.iter_mut().find(|g| g.id == group.id) {
                old.clone_from(group);
            } else {
                self.history_groups.push(group.clone());
            }
        }
    }

    pub fn enabled(&self, settings: &Settings) -> bool {
        match self.provider {
            Provider::Antigravity => settings.antigravity_enabled,
            Provider::Grok => settings.grok_enabled,
        }
    }
}

impl AppData {
    /// 历史和选区只能访问当前默认发行版已采集的模型组，不接受前端提供的目录或账号键。
    pub fn antigravity_source(&self, revision: u64, pool: &str) -> Option<&CodexSource> {
        let agy = self
            .subscriptions
            .iter()
            .find(|s| matches!(s.provider, Provider::Antigravity))?;
        if !agy.enabled(&self.preferences.settings)
            || agy.revision != revision
            || !agy.history_groups.iter().any(|g| g.id == pool)
        {
            return None;
        }
        agy.source.as_ref()
    }
}

pub(crate) fn initial_snapshots() -> [SubscriptionSnapshot; 2] {
    [Provider::Antigravity, Provider::Grok].map(SubscriptionSnapshot::new)
}

pub(crate) fn start(app: AppHandle) {
    for (index, provider) in [Provider::Antigravity, Provider::Grok]
        .into_iter()
        .enumerate()
    {
        tauri::async_runtime::spawn(collect(app.clone(), index, provider));
    }
}

async fn collect(app: AppHandle, index: usize, provider: Provider) {
    let state = app.state::<AppState>();
    let mut refresh = state.subscription_refresh.subscribe();
    loop {
        refresh.borrow_and_update();
        let (enabled, interval) = match state.lock() {
            Ok(data) => (
                data.subscriptions[index].enabled(&data.preferences.settings),
                data.preferences.settings.poll_interval_secs,
            ),
            Err(_) => return,
        };
        if enabled {
            let source = CodexSource::resolve_wsl("");
            let (revision, changed) = {
                let Ok(mut data) = state.lock() else { return };
                let data = &mut *data;
                let snapshot = &mut data.subscriptions[index];
                if !snapshot.enabled(&data.preferences.settings) {
                    continue;
                }
                let changed = snapshot.source.as_ref() != source.as_ref().ok();
                if changed {
                    snapshot.select_source(source.as_ref().ok().cloned(), &data.store);
                }
                (snapshot.revision, changed)
            };
            if changed {
                broadcast(&app);
            }
            let result = match source {
                Ok(CodexSource::Wsl { distro, .. }) => tokio::select! {
                    result = fetch(provider, &distro) => result,
                    _ = state.shutdown.notified() => return,
                },
                Ok(CodexSource::Windows) => unreachable!("订阅采集只解析 WSL 发行版"),
                Err(error) => Err(error),
            };
            if let Ok(mut data) = state.lock() {
                let data = &mut *data;
                let snapshot = &mut data.subscriptions[index];
                if snapshot.revision == revision && snapshot.enabled(&data.preferences.settings) {
                    match result {
                        Ok(groups) => {
                            snapshot.record_history(&data.store, &groups);
                            snapshot.groups = groups;
                            snapshot.status = "online";
                            snapshot.error = None;
                        }
                        Err(error) => {
                            snapshot.status = "offline";
                            snapshot.error = Some(error);
                        }
                    }
                }
            }
            broadcast(&app);
        }
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(interval)), if enabled => {},
            _ = refresh.changed() => {},
            _ = state.shutdown.notified() => return,
        }
    }
}

pub(crate) async fn fetch(provider: Provider, distro: &str) -> Result<Vec<QuotaGroup>, String> {
    const MAX_RESPONSE: u64 = 256 * 1024;
    let mut child = wsl_bridge(distro)
        .arg(provider.argument())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| "无法启动默认 WSL 发行版。")?;
    // WSL 桥接通过父管道 EOF 回收进程组，查询期间保留写端。
    let input = child.stdin.take();
    let mut output = child
        .stdout
        .take()
        .ok_or("无法读取 WSL 额度输出。")?
        .take(MAX_RESPONSE + 1);
    let mut bytes = Vec::new();
    let result = tokio::time::timeout(Duration::from_secs(20), async {
        output
            .read_to_end(&mut bytes)
            .await
            .map_err(|_| provider.unavailable())?;
        if bytes.len() as u64 > MAX_RESPONSE {
            return Err("额度输出过大，已停止本次查询。");
        }
        let status = child.wait().await.map_err(|_| provider.unavailable())?;
        let value: serde_json::Value =
            serde_json::from_slice(&bytes).map_err(|_| provider.unavailable())?;
        if !status.success() {
            return Err(value["bridgeError"]
                .as_str()
                .map(own_bridge_error)
                .unwrap_or_else(|| provider.unavailable()));
        }
        let groups = match provider {
            Provider::Antigravity => parse_antigravity(&value, now()),
            Provider::Grok => parse_grok(&value, now()),
        };
        if groups.is_empty() {
            Err(provider.unavailable())
        } else {
            Ok(groups)
        }
    })
    .await;
    drop(input);
    if !matches!(&result, Ok(Ok(_))) {
        drop(output);
        let _ = tokio::time::timeout(Duration::from_secs(3), child.wait()).await;
    }
    result
        .map_err(|_| "读取订阅额度超时，请检查 WSL 网络。".to_owned())?
        .map_err(str::to_owned)
}

fn own_bridge_error(message: &str) -> &'static str {
    if message.starts_with("此 WSL 发行版中未找到") {
        "默认 WSL 发行版中未找到 CLI，请确认已安装且可从终端启动。"
    } else {
        "WSL 额度桥接启动失败，请检查 Python 3 和 shell 启动配置。"
    }
}
