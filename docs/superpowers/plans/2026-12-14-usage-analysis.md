# Codex 选区用量分析实施计划

> 按 superpowers:subagent-driven-development 分工，在同一份设计与数据契约下验证，文档和实现一次提交。

**目标**　从额度图选择任意起止时刻，查询当前实例与账号的会话、消息、Token 和区间额度变化。

**架构**　React 仅在松手时提交区间。Tauri 解析当前 Codex 来源并在后台更新索引。Rust 在既有 SQLite 内按来源增量记录事件，按账号过滤、合并子代理并查询未降采样的历史。

**技术栈**　React、TypeScript、SVG、Tauri、Rust、rusqlite、WSL Python 桥。

---

### 1. 图表和明细

- [x] 在 `src/tests/browser-check.mjs` 先用真实鼠标拖动和延迟响应验证选择、清除、来源切换与过期查询。补充 `src/lib/usage.test.ts` 的汇总和分组用例。
- [x] 在 `src/components/HistoryChart.tsx` 复用 SVG 变换与悬停位置，在 `src/views/Dashboard.tsx` 传入历史序号。引入 `src/components/UsageAnalysis.tsx`、`src/lib/usage.ts` 和相关样式。接口在 `src/lib/api.ts` 与 `src/lib/types.ts`。
- [x] 运行 `npm test`、`npm run check`。构建后在项目开发服务器运行 `node src/tests/browser-check.mjs`，核对窄窗口、双向选择和发布 CSP。

### 2. 索引和统计

- [x] 在 `crates/limit-core/tests/usage.rs` 验证同一会话跨天、无新消息的消耗、边界与去重、父子会话、账号和实例、日志变化及额度断档。用 `cargo test -p limit-core --test usage` 验证缺少实现。
- [x] 在 `crates/limit-core/src/store/usage` 实现日志读取、事件增量索引与查询。复用 Store 账号关联、采样段、会话项目展示。日志按完整行提交进度，响应与消息各自按标识去重。
- [x] 运行 `cargo test --locked -p limit-core`。用只读日志在独立项目临时库对照逐响应合计。

### 3. 接入和交付

- [x] 在 `scripts/test_wsl_bridge.py` 验证 WSL 实际 Codex 目录，扩展 `scripts/wsl_bridge.py` 与 `src-tauri/src/source.rs`。在 `src-tauri/src/usage.rs` 通过独立连接串行更新索引、检查来源与历史序号，复用 `activity.rs` 的项目与标题，注册 `get_usage`。
- [x] 请求使用毫秒与当前历史序号。按下列接口核对前后端和演示模式。每行含会话详情、创建及活动时间、消息和 Token 各项，由前端统一汇总及排序。

```ts
command('get_usage', { startMs, endMs, revision })
```

- [x] 运行 `python3 -m unittest discover -s scripts -p 'test_*.py'`、Windows 目标 Clippy、窗口几何测试。同步 README、使用手册与版本后用 `bash scripts/build-windows.sh --skip-tests` 生成可移植包，校验摘要。检查差异并提交 `feat: usage: 支持拖选时间段分析会话与 Token 用量`。
