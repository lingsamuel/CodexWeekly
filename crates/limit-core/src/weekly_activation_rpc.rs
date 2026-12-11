use crate::{
    quota::ParsedQuota,
    quota_rpc::{read_quota_with_rpc, response, QuotaRpc, StdioRpc},
};
use serde_json::{json, Value};
use std::time::Duration;
use tokio::io::{AsyncBufRead, AsyncWrite};
use tokio::time::timeout;

const DISABLED_FEATURES: &[&str] = &[
    "apps",
    "hooks",
    "memories",
    "plugins",
    "shell_tool",
    "multi_agent",
    "multi_agent_v2",
    "remote_plugin",
];

/// Windows 和 WSL 共用进程配置，功能开关在初始化之前生效。
pub fn isolated_server_args() -> Vec<String> {
    let mut args: Vec<String> = [
        "--strict-config",
        "-c",
        "project_doc_max_bytes=0",
        "-c",
        "mcp_servers={}",
        "-c",
        "web_search=\"disabled\"",
        "-c",
        "history.persistence=\"none\"",
        "-c",
        "cli_auth_credentials_store=\"file\"",
        "-c",
        "model_provider=\"openai\"",
        "-c",
        "mcp_oauth_credentials_store=\"file\"",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    for feature in DISABLED_FEATURES {
        args.extend(["--disable".to_owned(), (*feature).to_owned()]);
    }
    args
}

#[derive(Debug, PartialEq, Eq)]
pub enum ActivationOutcome {
    Skipped,
    Attempted { number: u8, output_received: bool },
}

/// 仅对调用方启动的独立 App Server 使用。调用方在返回后关闭管道并回收进程。
/// claim 会核验当前采样的账号范围并在发送请求前持久化尝试次数。
pub async fn activate_weekly_window(
    reader: &mut (impl AsyncBufRead + Unpin + Send),
    writer: &mut (impl AsyncWrite + Unpin + Send),
    source_key: &str,
    recorded_at: impl FnOnce() -> i64,
    claim: impl FnOnce(&ParsedQuota) -> Result<Option<u8>, String>,
) -> Result<ActivationOutcome, String> {
    let (mut rpc, quota, thread) = timeout(Duration::from_secs(20), async {
        let mut rpc = StdioRpc::initialize(reader, writer).await?;
        let config = (&mut rpc).request(json!({"method":"config/read","params":{}})).await?;
        verify_config(&config["config"])?;
        let quota = read_quota_with_rpc(&mut rpc, source_key, recorded_at).await?;
        let thread = (&mut rpc).request(json!({
            "method":"thread/start",
            "params":{"ephemeral":true,"environments":[],"approvalPolicy":"never","sandbox":"read-only"}
        })).await?;
        Ok::<_, String>((rpc, quota, thread))
    }).await.map_err(|_| "隔离会话准备超时。".to_string())??;
    let thread_id = thread["thread"]["id"]
        .as_str()
        .filter(|id| {
            !id.is_empty()
                && thread["thread"]["ephemeral"] == true
                && thread["modelProvider"] == "openai"
                && thread["instructionSources"]
                    .as_array()
                    .is_some_and(Vec::is_empty)
        })
        .ok_or("当前 Codex 无法确认临时会话已隔离全局或项目指令。")?;
    let Some(number) = claim(&quota)? else {
        return Ok(ActivationOutcome::Skipped);
    };

    let mut turn_id = None;
    let outcome = timeout(
        Duration::from_secs(20),
        observe_turn(&mut rpc, thread_id, &mut turn_id),
    )
    .await;
    let mut output_received = false;
    let mut finished = false;
    if let Ok(Ok((output, ended))) = outcome {
        output_received = output;
        finished = ended;
    }
    if let Some(turn_id) = turn_id.filter(|_| !finished) {
        let _ = timeout(
            Duration::from_secs(4),
            interrupt(&mut rpc, thread_id, &turn_id),
        )
        .await;
    }
    Ok(ActivationOutcome::Attempted {
        number,
        output_received,
    })
}

fn verify_config(config: &Value) -> Result<(), String> {
    let mcp_disabled = config["mcp_servers"].is_null()
        || config["mcp_servers"]
            .as_object()
            .is_some_and(|servers| servers.values().all(|server| server["enabled"] == false));
    if mcp_disabled
        && config["web_search"] == "disabled"
        && DISABLED_FEATURES
            .iter()
            .all(|name| config["features"][name] == false)
    {
        Ok(())
    } else {
        Err("当前 Codex 生效配置仍启用了会话工具，无法安全启动隔离会话。".into())
    }
}

async fn observe_turn<R, W>(
    rpc: &mut StdioRpc<R, W>,
    thread_id: &str,
    turn_id: &mut Option<String>,
) -> Result<(bool, bool), String>
where
    R: AsyncBufRead + Unpin + Send,
    W: AsyncWrite + Unpin + Send,
{
    let request = rpc
        .send_request(json!({
            "method":"turn/start","params":{"threadId":thread_id,
            "input":[{"type":"text","text":"只回复 OK。"}]}
        }))
        .await?;
    loop {
        let message = rpc.receive().await?;
        let params = &message["params"];
        // 服务器可能先发出轮次通知再返回 RPC 回执。专用线程只提交这一条消息。
        if params["threadId"] == thread_id {
            let method = message["method"].as_str();
            let id = match method {
                Some("turn/started" | "turn/completed") => params["turn"]["id"].as_str(),
                _ => params["turnId"].as_str(),
            };
            if let Some(id) = id
                .filter(|id| !id.is_empty() && turn_id.as_deref().is_none_or(|known| known == *id))
            {
                turn_id.get_or_insert_with(|| id.to_owned());
                match method {
                    Some(
                        "item/agentMessage/delta"
                        | "item/reasoning/summaryTextDelta"
                        | "item/reasoning/textDelta",
                    ) if params["delta"]
                        .as_str()
                        .is_some_and(|delta| !delta.is_empty()) =>
                    {
                        return Ok((true, false));
                    }
                    Some("turn/completed") => {
                        return Ok((params["turn"]["status"] == "completed", true))
                    }
                    _ => {}
                }
            }
        }
        if let Some(Ok(result)) = response(message, request) {
            if let Some(id) = result["turn"]["id"].as_str().filter(|id| !id.is_empty()) {
                turn_id.get_or_insert_with(|| id.to_owned());
            }
        }
    }
}

async fn interrupt<R, W>(
    rpc: &mut StdioRpc<R, W>,
    thread_id: &str,
    turn_id: &str,
) -> Result<(), String>
where
    R: AsyncBufRead + Unpin + Send,
    W: AsyncWrite + Unpin + Send,
{
    rpc.send_request(
        json!({"method":"turn/interrupt","params":{"threadId":thread_id,"turnId":turn_id}}),
    )
    .await?;
    loop {
        let message = rpc.receive().await?;
        let params = &message["params"];
        if message["method"] == "turn/completed"
            && params["threadId"] == thread_id
            && params["turn"]["id"] == turn_id
        {
            return Ok(());
        }
    }
}
