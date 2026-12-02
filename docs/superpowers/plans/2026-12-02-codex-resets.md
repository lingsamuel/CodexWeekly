# Codex Resets 额外重置提示实施计划

- [x] 新增 `src/lib/codexResets.ts`：响应解析、`regular`/`banked` 判断与覆盖文案；配套 `src/lib/codexResets.test.ts`。新增 `src/lib/useCodexResets.ts` 负责加载与 10 分钟轮询，演示模式返回固定数据。
- [x] `QuotaRing` 支持额外重置的 caption 样式；`Overlay` 在已安排即时重置时覆盖倒计时，并在悬停提示注明数据来源。
- [x] 主面板新增「社区追踪的额外重置」区块与样式，复用现有配色、Icon 与 `dateTime` 格式化。
- [x] 更新 CSP、演示数据与 `src/tests/browser-check.mjs`，核验覆盖、不覆盖、失败降级与主面板区块，留存截图。
- [x] 同步 README、版本元数据与 `docs/verification.md`，运行测试后一次提交。
