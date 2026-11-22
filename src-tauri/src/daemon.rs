use crate::source::{AppServerMode, CodexSource};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::time::Duration;
use tokio::{
    io::Join,
    process::{Child, ChildStdin, ChildStdout},
    sync::Mutex,
};
use tokio_tungstenite::{client_async, tungstenite::Message, WebSocketStream};

#[derive(Default)]
pub(crate) struct Daemon {
    connection: Mutex<ConnectionSlot>,
}

#[derive(Default)]
struct ConnectionSlot {
    revision: u64,
    client: Option<DaemonClient>,
    closed: bool,
}

impl ConnectionSlot {
    fn discard_before(&mut self, revision: u64) {
        if self.revision < revision {
            self.revision = revision;
            self.client = None;
        }
    }
}

impl Daemon {
    pub(crate) async fn close(&self) {
        let mut connection = self.connection.lock().await;
        connection.closed = true;
        connection.client = None;
    }

    pub(crate) async fn discard_before(&self, revision: u64) {
        self.connection.lock().await.discard_before(revision);
    }

    pub(crate) async fn rpc(
        &self,
        source: &CodexSource,
        revision: u64,
        request: Value,
    ) -> Result<Value, String> {
        let mut connection = self.connection.lock().await;
        if connection.closed {
            return Err("Codex 代理连接已关闭。".into());
        }
        connection.discard_before(revision);
        if connection.revision != revision {
            return Err("Codex 来源已切换。".into());
        }
        // 取消时释放可能只写入部分帧的代理，完整的 RPC 错误则允许其他查询继续复用连接。
        let mut client = match connection.client.take() {
            Some(client) => client,
            None => DaemonClient::connect(source).await?,
        };
        let result = client.rpc(request).await?;
        connection.client = Some(client);
        result.ok_or_else(|| "Codex daemon 暂不支持此只读查询。".into())
    }
}

struct DaemonClient {
    socket: WebSocketStream<Join<ChildStdout, ChildStdin>>,
    _process: Child,
    request_id: u64,
}

impl DaemonClient {
    async fn connect(source: &CodexSource) -> Result<Self, String> {
        let mut process = source
            .app_server(AppServerMode::DaemonProxy)
            .await?
            .spawn()
            .map_err(|_| source.launch_error())?;
        let reader = process.stdout.take().ok_or("无法读取 Codex 代理。")?;
        let writer = process.stdin.take().ok_or("无法连接 Codex 代理。")?;
        let (socket, _) = tokio::time::timeout(
            Duration::from_secs(12),
            client_async("ws://localhost/", tokio::io::join(reader, writer)),
        )
        .await
        .map_err(|_| "连接 Codex daemon 超时。".to_string())?
        .map_err(|_| "Codex daemon 暂不可用。".to_string())?;
        let mut client = Self {
            socket,
            _process: process,
            request_id: 0,
        };
        client
            .rpc(json!({
                "method": "initialize",
                "params": {
                    "clientInfo": {
                        "name": "codex_weekly_overlay",
                        "title": "Codex Weekly Overlay",
                        "version": env!("CARGO_PKG_VERSION"),
                    },
                    "capabilities": {"experimentalApi": true},
                },
            }))
            .await?
            .ok_or("Codex daemon 拒绝初始化。")?;
        client
            .socket
            .send(Message::Text(
                json!({"method":"initialized","params":{}})
                    .to_string()
                    .into(),
            ))
            .await
            .map_err(|_| "Codex 代理已断开。".to_string())?;
        Ok(client)
    }

    // 传输失败丢弃连接；服务端拒绝单个请求时仍可复用连接。
    async fn rpc(&mut self, mut request: Value) -> Result<Option<Value>, String> {
        self.request_id += 1;
        let id = self.request_id;
        request["id"] = json!(id);
        tokio::time::timeout(Duration::from_secs(8), async {
            self.socket
                .send(Message::Text(request.to_string().into()))
                .await
                .map_err(|_| "Codex 代理已断开。".to_string())?;
            while let Some(message) = self.socket.next().await {
                match message.map_err(|_| "Codex daemon 连接异常。".to_string())? {
                    Message::Text(text) => {
                        let value: Value = serde_json::from_str(&text)
                            .map_err(|_| "Codex daemon 协议响应无效。".to_string())?;
                        if value.get("id").and_then(Value::as_u64) == Some(id)
                            && value.get("method").is_none()
                        {
                            if value.get("error").is_some() {
                                return Ok(None);
                            }
                            return value
                                .get("result")
                                .filter(|result| result.is_object())
                                .cloned()
                                .map(Some)
                                .ok_or_else(|| "Codex daemon 响应不完整。".into());
                        }
                    }
                    Message::Ping(_) => self
                        .socket
                        .flush()
                        .await
                        .map_err(|_| "Codex daemon 连接已断开。".to_string())?,
                    Message::Close(_) => return Err("Codex daemon 已关闭连接。".into()),
                    _ => {}
                }
            }
            Err("Codex daemon 连接已断开。".into())
        })
        .await
        .map_err(|_| "读取 Codex daemon 超时。".to_string())?
    }
}
