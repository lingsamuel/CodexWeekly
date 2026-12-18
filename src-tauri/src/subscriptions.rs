use crate::{
    source::{wsl_bridge, CodexSource},
    state::{broadcast, now, AppData, AppState},
};
use limit_core::{
    settings::Settings,
    store::Store,
    subscriptions::{parse_antigravity, parse_grok, QuotaGroup},
};
use serde::{Deserialize, Serialize};
use std::{process::Stdio, time::Duration};
use tauri::{AppHandle, Manager};
use tokio::io::AsyncReadExt;

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Provider {
    Antigravity,
    Grok,
}

impl Provider {
    /// 额度与日志共用来源前缀，沿用已发布的 AGY 历史键。
    pub fn source_key(self, source: &CodexSource) -> String {
        let prefix = match self {
            Self::Antigravity => "agy",
            Self::Grok => "grok",
        };
        format!("{prefix}:{}", source.cache_key())
    }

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

    fn select_source(&mut self, source: Option<CodexSource>, store: &Store, cutoff: i64) {
        self.reset();
        if let Some(instance) = &source {
            match store.subscription_history_groups(&self.provider.source_key(instance), cutoff) {
                Ok(groups) => self.history_groups = groups,
                Err(_) => self.history_error = Some("无法恢复本地额度历史。".into()),
            }
        }
        self.source = source;
    }

    pub fn update_retention(&mut self, cutoff: i64) {
        self.revision += 1;
        self.retain_history(cutoff);
    }

    fn retain_history(&mut self, cutoff: i64) {
        self.history_groups
            .retain(|g| g.primary().is_some_and(|s| s.recorded_at >= cutoff));
    }

    /// 历史组与实时轮播分开维护。未接入会话分析的订阅也会记录主周期。
    fn record_history(&mut self, store: &Store, groups: &[QuotaGroup], cutoff: i64) {
        let Some(source) = &self.source else {
            return;
        };
        let previous = if self.status == "online" && self.history_error.is_none() {
            self.groups.as_slice()
        } else {
            &[]
        };
        if store
            .record_subscription(&self.provider.source_key(source), groups, previous)
            .and_then(|_| store.prune(cutoff))
            .is_err()
        {
            self.history_error = Some("额度已读取，但本地历史保存失败。".into());
            return;
        }
        self.history_error = None;
        self.retain_history(cutoff);
        for group in groups.iter().filter(|g| g.primary().is_some()) {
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
    pub fn history_source(
        &self,
        provider: Option<Provider>,
        revision: u64,
        pool: Option<&str>,
    ) -> Option<(&CodexSource, &str)> {
        let Some(provider) = provider else {
            if pool.is_some() || self.history_revision != revision {
                return None;
            }
            return Some((self.source.as_ref()?, &self.quota.as_ref()?.account_key));
        };
        let subscription = self.subscriptions.iter().find(|s| s.provider == provider)?;
        if !subscription.enabled(&self.preferences.settings) || subscription.revision != revision {
            return None;
        }
        let pool = pool?;
        let group = subscription.history_groups.iter().find(|g| g.id == pool)?;
        Some((subscription.source.as_ref()?, &group.id))
    }
}

const PROVIDERS: &[Provider] = &[Provider::Antigravity, Provider::Grok];

pub(crate) fn initial_snapshots() -> Vec<SubscriptionSnapshot> {
    PROVIDERS
        .iter()
        .copied()
        .map(SubscriptionSnapshot::new)
        .collect()
}

pub(crate) fn start(app: AppHandle) {
    for (index, &provider) in PROVIDERS.iter().enumerate() {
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
                    snapshot.select_source(
                        source.as_ref().ok().cloned(),
                        &data.store,
                        data.preferences.settings.history_cutoff(now()),
                    );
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
                            snapshot.record_history(
                                &data.store,
                                &groups,
                                data.preferences.settings.history_cutoff(now()),
                            );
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
