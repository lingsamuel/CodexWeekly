# 复用 Codex daemon 查询周额度实施计划

**目标**　优先通过已有 Codex daemon 查询周额度，保留独立查询，并原位更新运行中的 Windows 应用。

- [x] 在 `crates/limit-core/tests/quota_rpc.rs` 验证已初始化的 RPC 客户端可复用额度和账号识别。让 `quota_rpc` 的 stdio 与 WebSocket 调用共用 `read_quota_with_rpc`。
- [x] 将 `src-tauri/src/activity.rs` 的代理连接与 RPC 移到 `src-tauri/src/daemon.rs`。由 `AppState` 持有连接，按来源序号隔离请求，并在传输错误时回收代理。
- [x] 在 `src-tauri/src/collector.rs` 优先读取 daemon，再沿用原有 stdio 采集。更新额度诊断、使用说明和版本号。
- [x] 用受版本控制的构建脚本验证并构建 Windows 可移植包。分别检查 WSL daemon 和 Windows stdio 的真实诊断结果，备份当前程序和 SQLite，原位替换并验证重启。
