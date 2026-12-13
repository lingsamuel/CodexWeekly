# 模型和推理档位用量实施计划

> 使用 `superpowers:subagent-driven-development` 分工，设计、实现和验收记录一起提交。

**目标**　按模型、推理档位或两者的组合查看选区用量，切换视图时保持原有选区和概览。

**架构**　复用 Rust 日志解析、SQLite 断点、账号筛选、事件去重和子代理归属。在现有会话结果中附带按模型和档位拆分的计数。React 从这份结果计算三种视图，切换时不访问日志。

**技术栈**　Rust、rusqlite、React、TypeScript、Playwright。

## 日志与索引

- [x] 在 `crates/limit-core/tests/usage.rs` 和 `usage/models.rs` 增加模型和档位切换、异步写入、升级断点、跨选区、未知值和子代理场景。先运行 `cargo test -p limit-core --locked --test usage` 验证缺少新结果。
- [x] 修改 `crates/limit-core/src/store/usage/events.rs` 与 `index.rs`，按会话和轮次关联上下文与响应，保留逐次上报模型。升级后的第一次分析按来源复用现有日志读取流程，完成的文件不再重读。
- [x] 在 `crates/limit-core/src/store/usage/mod.rs` 的同一条去重查询中分组。沿用父链合并，组合按主会话内的相同模型与档位归并。验证每个组合的消息、Token 和子代理 Token 合计与会话一致。

## 界面与验收

- [x] 在 `src/lib/usage.test.ts`、`src/tests/browser-check.mjs` 覆盖交叉分组、排序、缺失字段、账号隔离、窄窗口和切换组别时的查询次数。
- [x] 调整 `src/lib/types.ts`、`src/lib/usage.ts`、`src/lib/api.ts`、`src/components/UsageAnalysis.tsx` 和样式。每个会话的 `breakdown` 条目为 `{ model, effort, messages, total, agentTokens, incomplete }`，模型和档位可以各自为空。
- [x] 对照本机跨模型与同模型换档样本，验证原有索引升级后历史、设置和原统计不丢失。运行 `cargo test --locked -p limit-core`、Windows 目标 Clippy、`npm test` 和 `npm run check`。
- [x] 更新 README、使用手册及版本。用 `bash scripts/build-windows.sh --skip-tests` 生成可移植包，运行 `node src/tests/browser-check.mjs` 和完整性校验，记录验证范围并提交。
