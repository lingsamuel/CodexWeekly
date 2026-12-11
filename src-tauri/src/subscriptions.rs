use crate::{
    source::{wsl_bridge, CodexSource},
    state::{broadcast, now, AppState},
};
use limit_core::{
    settings::Settings,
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
            Self::Grok => "请在默认 WSL 发行版确认 Grok 已登录，检查 grok usage --json。若提示无订阅数据，可先在 Grok 内运行 /usage。",
        }
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SubscriptionSnapshot {
    provider: Provider,
    status: &'static str,
    groups: Vec<QuotaGroup>,
    error: Option<String>,
}

impl SubscriptionSnapshot {
    fn new(provider: Provider) -> Self {
        Self {
            provider,
            status: "connecting",
            groups: Vec::new(),
            error: None,
        }
    }

    pub fn enabled(&self, settings: &Settings) -> bool {
        match self.provider {
            Provider::Antigravity => settings.antigravity_enabled,
            Provider::Grok => settings.grok_enabled,
        }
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
    let mut previous_source = None;
    loop {
        refresh.borrow_and_update();
        let (enabled, interval) = match state.lock() {
            Ok(mut data) => {
                let enabled = data.subscriptions[index].enabled(&data.preferences.settings);
                if !enabled {
                    data.subscriptions[index] = SubscriptionSnapshot::new(provider);
                    previous_source = None;
                }
                (enabled, data.preferences.settings.poll_interval_secs)
            }
            Err(_) => return,
        };
        if enabled {
            let source = CodexSource::resolve_wsl("");
            // 默认发行版改变后，旧数据不能冒充当前发行版的额度。
            if previous_source.as_ref() != source.as_ref().ok() {
                previous_source = source.as_ref().ok().cloned();
                if let Ok(mut data) = state.lock() {
                    data.subscriptions[index] = SubscriptionSnapshot::new(provider);
                }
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
                if data.subscriptions[index].enabled(&data.preferences.settings) {
                    let snapshot = &mut data.subscriptions[index];
                    match result {
                        Ok(groups) => {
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
