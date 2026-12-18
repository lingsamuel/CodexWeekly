# 系统架构与技术契约

## 总体结构

- **核心层（`crates/limit-core`）**：独立于 Tauri/Win32，集中存放协议解析、业务规则、SQLite 访问与用量估算，保证在 WSL 快速回归。
- **宿主层（`src-tauri`）**：管理单实例、系统托盘、Overlay/Dashboard 双窗口生命周期、原生 Win32 恢复与鼠标穿透、采集调度与无界面诊断入口。
- **前端层（`src`）**：单页 React 应用通过 `?view=overlay` 区分悬浮窗与主面板。生产构建经 Tauri `custom-protocol` 内嵌；CSP `connect-src` 仅开放 `ipc:`、`http://ipc.localhost` 与 `https://codex-resets.com`。
- **WSL 桥接（`scripts/wsl_bridge.py`）**：仅用 Python 3 标准库。在目标 WSL 发行版中按白名单恢复 PATH、代理、NVM Node、`~/.local/bin`、`~/.cargo/bin` 与 `CODEX_HOME`，代理 stdio/proxy 进程并在父管道关闭或退出时清理整个进程组。

## 采集与来源隔离

- **来源类型**：`windows`（支持 npm/CLI 与 Microsoft Store 内置程序）、`wsl`（默认发行版或指定发行版）。手选某发行版与系统默认指向同一发行版视为同一实际来源；默认发行版变更后下次刷新自动跟随。
- **共享代理链路（`src-tauri/src/daemon.rs`）**：额度采集与会话状态共用一条通过 `codex app-server proxy` 建立的 WebSocket 控制连接，RPC 串行收发；传输错误或来源切换时回收旧代理。
  - 额度采集（`collector.rs`）：优先经 daemon 查询（12 秒超时）；不可用、超时或无有效额度的单轮回退到临时 stdio `app-server`，读完即退出。两种链路共用 `limit-core/src/quota_rpc.rs` 解析。
  - 会话状态（`activity.rs`）：每 15 秒通过现有 daemon 读取，不主动拉起新 daemon；无 daemon 时隐藏气泡，不影响额度圆环。
  - 用量目录复用（`usage.rs`）：WSL 优先复用当前活连接在 daemon 初始化时返回的 `codexHome`；来源切换后失效，取不到时回退桥接 shell 解析。
- **多订阅采集（`subscriptions.rs`）**：Antigravity 与 Grok 固定走系统默认 WSL 发行版，与 Codex 来源和故障完全隔离。
  - Grok 仅支持 Grok Build CLI 2.x（Unified），通过不带会话 ID 的 `grok usage --json` 读取订阅额度。由 CLI 管理登录和后台服务，采集失败时标记离线，不回退到旧版 ACP 接口。周、月读数按实际周期分别保存。订阅自动记录主周期，日志分析单独注册，详见[多提供商用量设计](provider-usage.md)。
  - AGY 通过 `agy usage --json` 读取额度，按发行版和组独立保存周曲线。选区分析按需读取默认 WSL 的会话日志，详见 [Antigravity 额度趋势与选区分析](antigravity-usage.md)。
- **并发与修订序号**：`AppState` 维护来源/历史切换序号；异步采样、历史曲线与选区用量返回时必须匹配当前序号，防止快速切换 `A → B → A` 时旧响应回写界面或数据库。

## SQLite 存储契约

文件路径：`%APPDATA%\dev.lingsamuel.codexweeklyoverlay\weekly.sqlite3`，当前 `PRAGMA user_version = 4`。所有提供商的历史与用量事件由 `historyRetentionDays` 统一控制，缺省或 null 表示不限。缩短期限时保存与清理同一事务提交，放宽后按需重建索引。

版本 4 在同一事务内为 `samples`、`source_latest` 和 `usage_events` 增加可空的 `plan_type`，旧额度读数保持原样。仅 Codex 文件断点失效，下次分析该来源时按需重读并逐文件提交。响应与快照跨越增量断点时，保留待核对的响应键和计数。详见[套餐切换与周额度估算](codex-plan-estimates.md)。

| 表 | 职责 |
| --- | --- |
| `samples` | 按 Codex 账号哈希、`agy:<发行版 ID>:<组 ID>` 或 `grok:<发行版 ID>:<周期>` 存储主周期额度同值段（首次观测与最后确认时间、原始精度余量、窗口长度）。 |
| `weekly_observations` | 周窗口激活判定所需的近期观测证据（独立于同值合并）。 |
| `source_latest` | 各实例最后一次成功同步的读数与重置时间，用于离线回显。 |
| `personal_account_links` | 跨版本个人账号 ID 与登录邮箱映射，使新旧协议延续同一条曲线（组织工作区按工作区 ID 隔离）。 |
| `weekly_activation` | 各账号每轮滚动重置的自动启动状态与尝试计数（持久化防重启丢失）。 |
| `preferences` | 单行 JSON 设置（刷新间隔、来源、悬浮窗窗口/占比、开关、保存的悬浮窗位置等）。 |
| `usage_logs` / `usage_events` / `usage_turns` / `usage_boundaries` | Codex 按来源与账号、其他订阅按 `<提供商前缀>:<发行版 ID>` 建立的会话日志增量索引（文件偏移、去重响应事件、轮次模型/档位配置、续聊边界）。不存聊天正文、工具输出、标题或凭证。 |

## 悬浮窗几何、恢复与穿透

- **窗口生命周期**：主面板关闭即销毁以释放 WebView2 内存，打开时重建；悬浮窗固定 176×176 逻辑像素（展开会话详情时按屏幕可用空间向左或向右扩展，圆环原地不动）。
- **锁定与命中穿透（`overlay_input.rs`）**：锁定时悬浮窗保持不可聚焦，圆环与空白区域穿透鼠标；前端通过 `ResizeObserver` 上报会话气泡、展开列表与订阅角标的区域矩形，原生侧据此拦截悬停、滚轮、点击切换订阅与左键拖动。
- **多屏与息屏恢复（`overlay_geometry.rs` / `overlay_recovery.rs`）**：
  - 仅用户手动拖动完成时持久化位置，并带保存版本号避免异步覆盖；系统 `Moved`、副屏断开临时回退到主屏、最小化坐标 `(-32000,-32000)` 均不覆盖保存位置。
  - 悬浮窗禁用系统最小化；收到最小化消息时中断拖动并进入恢复流程。
  - 屏幕电源、系统唤醒、显示器、工作区和 DPI 事件经 750ms 防抖合并后在 UI 线程恢复；另设 10 秒兜底检查（息屏、拖动与保存期间暂停）。
  - 恢复顺序：若用户显示偏好为开启且窗口处于 iconic，先用 `SW_SHOWNOACTIVATE` 解除最小化，再按目标 HWND 实时 DPI 校正位置/尺寸、同步 WebView 子窗口边界并恢复合成表面，不重新加载页面。用户手动隐藏时不主动显示。

## 低资源与诊断契约

- **低开销约束**：事件驱动 SVG，无持续 CSS/RAF 动画；静态悬浮窗使用软件合成；托盘图标仅在额度或在线状态变化时重绘为 RGBA（倒计时与时间指针更新不触发托盘重绘）；批量日志索引在后台执行，不持有 `AppState` 锁。
- **无界面诊断 CLI（`src-tauri/src/lib.rs`）**：
  - `--diagnose <json路径> [--source windows|wsl --distro <名称>]`（输出版本、额度与链路 `daemon`/`stdio`，无凭证/账号 ID）
  - `--diagnose <json路径> --provider antigravity|grok`
  - `--diagnose-sessions <json路径> [--source windows|wsl --distro <名称>]`（以诊断进程自身启动时间为界，仅输出计数、版本与错误，不含标题或内容）
