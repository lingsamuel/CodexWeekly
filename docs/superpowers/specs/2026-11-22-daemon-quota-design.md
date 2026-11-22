# 复用 Codex daemon 查询周额度

额度查询优先通过会话采集使用的 `codex app-server proxy` 连接同一来源已有的 daemon。两项采集各自保留刷新周期，共用一条 WebSocket 连接，单个 RPC 串行收发。连接随实际 Windows 或 WSL 来源切换而更换。退出时释放本程序启动的代理。

每轮额度采集最多用 12 秒尝试 daemon。连接、读取或解析失败时，沿用临时 stdio app-server 查询。两种链路共用额度与账号识别逻辑，并沿用现有历史与缓存规则。daemon 的单个 RPC 返回错误时，仍可在原连接上继续读取其他数据。会话接口不可用时，额度继续采集。

额度诊断复用相同的查询顺序，成功报告增加 `transport` 字段，其值为 `daemon` 或 `stdio`。验证已有 daemon 的 WSL 来源和无可连接 daemon 的 Windows 来源，再备份并原位替换运行中的 Windows 应用。
