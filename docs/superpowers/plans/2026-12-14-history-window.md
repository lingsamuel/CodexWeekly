# 额度趋势时间窗口实施计划

> 使用 superpowers:subagent-driven-development 分工，设计、实现和验收记录一起提交。

**目标**　用户可将 3 天窗口拖至 8 天前到 5 天前，仍能在主图拖选查询该时段的用量。

**架构**　按账号和来源重建趋势面板，面板保存宽度和历史截止秒，跟随最新时不固定截止秒。时间轴只在操作完成时提交，曲线和用量选择共用同一横轴。Rust 继续使用 Store::history 裁切端点。

**技术栈**　React、TypeScript、SVG、Tauri、SQLite、Playwright。

## 窗口计算和交互

- [x] 在 src/lib/history.test.ts 先写 72 小时平移 -120 小时、单边缩放、边界、最小宽度和固定时段刷新测试。用 node --experimental-strip-types --test src/lib/history.test.ts 确认现有逻辑缺少这些能力。
- [x] 在 src/lib/history.ts 统一计算窗口和边界。以秒存起止，以小时调整。平移限制在最近 90 天内并保持宽度，两端独立改变宽度，最小间隔为 3600 秒。
- [x] 在 src/components/HistoryTimeline.tsx 和样式中实现三个可聚焦的滑块，按下时固定坐标和时间基准。指针移动只预览，松开提交，取消不修改原窗口。方向键每次 1 小时，Shift 加方向键每次 24 小时。

## 数据与显示

- [x] 在 src/tests/browser-check.mjs 复用现有 Tauri 模拟和真实鼠标，断言主图读取参数为当前秒减 8 天和 5 天。测试键盘、空态、取消、刷新、返回最新、缩放及分析查询次数。
- [x] 将 src/views/Dashboard.tsx 的历史状态收拢到 src/components/HistoryPanel.tsx，按账号和来源隔离请求。把 src/lib/api.ts 和 src-tauri/src/commands.rs 的 get_history 入参改为 start、end 和 revision。使用同一绝对时段读取数据库和演示曲线。
- [x] 在 src/components/HistoryChart.tsx 中按提交的时段绘图，初次打开保留短记录自适应。换窗时撤下旧选区和查询结果，同窗刷新保留选区。保持悬停、方向键和主图双向拖选。

## 验收

- [x] 更新 README.md、manual/usage-analysis.md 和版本。用 bash scripts/build-windows.sh 执行测试并生成便携包，检查 Clippy、格式和包校验值。
- [x] 运行 npm run dev 和 node src/tests/browser-check.mjs，检查 360 像素及桌面布局、拖选时段和原有交互。在 docs/verification.md 记录验证结果并完成提交。
