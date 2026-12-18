use crate::quota::{hash_account_id, parse_quota_windows, ParsedQuota, QuotaSample};
use serde_json::{json, Value};
use std::{future::Future, time::Duration};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt};

const MAX_RESPONSE_BYTES: u64 = 2 * 1024 * 1024;
const DISCONNECTED: &str = "Codex app-server 已退出或连接断开。";

/// 额度采集使用的已初始化 RPC 连接。请求可在后台采集任务中等待。
pub trait QuotaRpc {
    fn request(&mut self, request: Value) -> impl Future<Output = Result<Value, String>> + Send;
}

impl<F, Reply> QuotaRpc for F
where
    F: FnMut(Value) -> Reply,
    Reply: Future<Output = Result<Value, String>> + Send,
{
    fn request(&mut self, request: Value) -> impl Future<Output = Result<Value, String>> + Send {
        self(request)
    }
}

pub(crate) struct StdioRpc<R, W> {
    reader: R,
    writer: W,
    id: u64,
}

impl<R, W> StdioRpc<R, W>
where
    R: AsyncBufRead + Unpin + Send,
    W: AsyncWrite + Unpin + Send,
{
    pub(crate) async fn initialize(reader: R, writer: W) -> Result<Self, String> {
        let mut rpc = Self {
            reader,
            writer,
            id: 0,
        };
        (&mut rpc).request(json!({"method":"initialize","params":{"clientInfo":{
            "name":"codex_weekly_overlay","title":"Codex Weekly Overlay","version":env!("CARGO_PKG_VERSION")
        },"capabilities":{"experimentalApi":true}}})).await?;
        send(&mut rpc.writer, json!({"method":"initialized","params":{}})).await?;
        Ok(rpc)
    }

    pub(crate) async fn send_request(&mut self, mut request: Value) -> Result<u64, String> {
        self.id += 1;
        request["id"] = json!(self.id);
        send(&mut self.writer, request).await?;
        Ok(self.id)
    }

    pub(crate) async fn receive(&mut self) -> Result<Value, String> {
        receive(&mut self.reader).await
    }
}

impl<R, W> QuotaRpc for &mut StdioRpc<R, W>
where
    R: AsyncBufRead + Unpin + Send,
    W: AsyncWrite + Unpin + Send,
{
    async fn request(&mut self, request: Value) -> Result<Value, String> {
        let id = self.send_request(request).await?;
        loop {
            if let Some(result) = response(self.receive().await?, id) {
                return result;
            }
        }
    }
}

/// 从已启动的 Codex app-server 读取周额度。调用方负责超时和进程回收。
pub async fn read_quota(
    reader: &mut (impl AsyncBufRead + Unpin + Send),
    writer: &mut (impl AsyncWrite + Unpin + Send),
    source_key: &str,
    recorded_at: impl FnOnce() -> i64,
) -> Result<ParsedQuota, String> {
    read_windows(reader, writer, source_key, recorded_at)
        .await
        .map(|(weekly, _)| weekly)
}

/// 为同一次采集读取周窗口和可选的五小时窗口。
pub async fn read_windows(
    reader: &mut (impl AsyncBufRead + Unpin + Send),
    writer: &mut (impl AsyncWrite + Unpin + Send),
    source_key: &str,
    recorded_at: impl FnOnce() -> i64,
) -> Result<(ParsedQuota, Option<QuotaSample>), String> {
    let mut rpc = StdioRpc::initialize(reader, writer).await?;
    read_windows_with_rpc(&mut rpc, source_key, recorded_at).await
}

/// 通过已完成初始化的连接读取额度与账号，供不同传输共用同一套历史归属规则。
pub async fn read_quota_with_rpc(
    rpc: impl QuotaRpc,
    source_key: &str,
    recorded_at: impl FnOnce() -> i64,
) -> Result<ParsedQuota, String> {
    read_windows_with_rpc(rpc, source_key, recorded_at)
        .await
        .map(|(weekly, _)| weekly)
}

pub async fn read_windows_with_rpc(
    mut rpc: impl QuotaRpc,
    source_key: &str,
    recorded_at: impl FnOnce() -> i64,
) -> Result<(ParsedQuota, Option<QuotaSample>), String> {
    let mut limits = rpc
        .request(json!({"method":"account/rateLimits/read"}))
        .await?;
    let quota_id = identity(&limits, "accountId").map(str::to_owned);
    let account_read =
        rpc.request(json!({"method":"account/read","params":{"refreshToken":false}}));
    let response = if quota_id.is_some() {
        // 额度自带稳定 ID 时，兼容旧曲线的额外查询即使失败，仍可记录有效采样。
        tokio::time::timeout(Duration::from_secs(2), account_read)
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or_default()
    } else {
        account_read.await?
    };
    let account = &response["account"];
    let routing_id = identity(&response["workspaceRouting"], "chatgptAccountId");
    let workspace_id = routing_id.or_else(|| identity(account, "id"));
    let email = identity(account, "email");
    let personal = account["type"] == "chatgpt"
        && matches!(
            account["planType"].as_str(),
            Some("free" | "go" | "plus" | "pro" | "prolite" | "promax")
        );

    if quota_id.is_none() {
        if let Some(id) = workspace_id {
            limits["accountId"] = json!(id);
        } else if let Some(email) = email {
            limits["accountId"] = if personal {
                json!(email)
            } else {
                // 老协议只返回登录邮箱时，组织工作区可能共用邮箱。保留来源边界。
                let workspace = json!(["workspace", source_key, email, account["workspaceName"]]);
                Value::String(workspace.to_string())
            };
        }
    }
    let (mut quota, short) =
        parse_quota_windows(&limits, recorded_at()).map_err(|error| error.to_string())?;
    // 两次 RPC 之间可能切换账号。额度池自带的套餐优先，缺失时只接受同一账号的补充。
    if quota.plan_type.is_none()
        && workspace_id.is_some_and(|id| {
            (quota_id.as_deref() == Some(id)
                || identity(&limits, "accountKey") == Some(&quota.account_key))
                && hash_account_id(id) == quota.account_key
        })
    {
        quota.plan_type = identity(account, "planType").map(str::to_owned);
    }
    // 同时核对账号路由与额度 ID，避免在两个读取之间切换账号时错误关联邮箱。
    if personal && routing_id.is_some() && routing_id == quota_id.as_deref() {
        quota.personal_email_key = email.map(hash_account_id);
    }
    Ok((quota, short))
}

fn identity<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key)?.as_str().filter(|id| !id.is_empty())
}

async fn send(writer: &mut (impl AsyncWrite + Unpin), value: Value) -> Result<(), String> {
    let mut bytes = value.to_string().into_bytes();
    bytes.push(b'\n');
    writer.write_all(&bytes).await.map_err(|_| DISCONNECTED)?;
    writer.flush().await.map_err(|_| DISCONNECTED)?;
    Ok(())
}

async fn receive(reader: &mut (impl AsyncBufRead + Unpin)) -> Result<Value, String> {
    let mut bytes = Vec::new();
    let count = reader
        .take(MAX_RESPONSE_BYTES + 1)
        .read_until(b'\n', &mut bytes)
        .await
        .map_err(|_| DISCONNECTED)?;
    if count == 0 {
        return Err(DISCONNECTED.into());
    }
    if count as u64 > MAX_RESPONSE_BYTES {
        return Err("Codex 协议响应过大，已停止本次读取。".into());
    }
    let value: Value = serde_json::from_slice(&bytes)
        .map_err(|_| "Codex 返回了无法识别的协议数据，请更新 Codex。")?;
    if let Some(error) = value.get("bridgeError").and_then(Value::as_str) {
        return Err(error.to_owned());
    }
    Ok(value)
}

pub(crate) fn response(mut value: Value, id: u64) -> Option<Result<Value, String>> {
    if value.get("id").and_then(Value::as_u64) != Some(id) || value.get("method").is_some() {
        return None;
    }
    if let Some(error) = value.get("error") {
        let message = error["message"]
            .as_str()
            .unwrap_or_default()
            .to_ascii_lowercase();
        let reason = if ["auth", "login", "sign in", "unauthorized", "401"]
            .iter()
            .any(|word| message.contains(word))
        {
            "Codex 登录失效，请在所选实例中恢复登录。"
        } else {
            "Codex 无法完成请求，请检查所选实例的登录与网络。"
        };
        return Some(Err(reason.into()));
    }
    let result = value["result"].take();
    Some(
        result
            .is_object()
            .then_some(result)
            .ok_or_else(|| "Codex 返回了不完整的协议响应。".into()),
    )
}
