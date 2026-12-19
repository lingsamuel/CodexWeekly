# Codex Weekly

Windows x64 桌面悬浮窗，显示 Codex（及可选 Antigravity / Grok）的实时额度、消耗节奏与会话状态。

## 运行要求

- Windows 10/11 x64、[Microsoft Edge WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/) 与已登录的 Codex。
- 解压便携包后直接运行 `CodexWeekly.exe`，保留同目录的所有 DLL。
- **Windows 本机**：支持 Codex CLI（含 npm 安装）与 Microsoft Store 版内置程序，无需 WSL。
- **WSL**：所选发行版需安装 Python 3 与支持 `codex app-server` 的 Codex CLI。

## 使用说明

- **托盘驻留**：关闭主面板后悬浮窗与托盘继续运行，彻底退出请用托盘右键菜单。
- **锁定穿透**：锁定悬浮窗后，圆环与空白区域穿透鼠标；会话气泡和订阅角标仍可悬停、点击与拖动。
- **多屏恢复**：副屏断开时悬浮窗暂移至主屏，重连后回到原位；手动隐藏的状态在系统唤醒后保持不变。
- **会话气泡与提示音**：
  - 蓝泡为工作中会话（含等待确认），红泡仅统计**本次启动后完成且回执未读**的顶层会话（不含子代理与已归档会话）。状态来自现有 Codex daemon，未运行时隐藏气泡。
  - 出现新的工作中会话或未读完成时，详情自动展开 8 秒。
  - 完成提示音默认开启（隐藏悬浮窗后仍有效），每次刷新最多响一声；程序只读，不修改原客户端的已读回执。
- **额度节奏与额外重置**：
  - 主环和订阅角标上的绿色指针沿额度弧顺时针移动，表示当前窗口已过的时间比例。双窗口模式上弧为 5 小时、下弧为 7 天，各有一枚指针。底部节奏按周额度判断（单窗口按当前窗口判断）。剩余额度与剩余时间占比相差 ≤ 5 个百分点显示「用量平稳」。
  - 琥珀色额外重置倒计时来自 [Codex Resets](https://codex-resets.com/zh-CN) 公开公告（每 10 分钟只读拉取，不上传本地数据）。备用重置券不影响倒计时；确认本账号已提前重置后自动恢复普通倒计时。
- **周窗口自动启动**：默认开启。周额度恢复后若重置时间随查询持续后移，程序会在隔离的临时会话（禁用 MCP、记忆、全局指令与工具）中发送一条真实请求以固定重置时间，可能消耗少量额度；每轮最多重试 3 次，仍未固定时显示警告。依赖文件型 Codex 登录与符号链接，可在「连接设置」关闭。
- **多订阅轮播**：Antigravity 与 Grok 固定读取**系统默认 WSL 发行版**，独立于 Codex 来源。已同步订阅每 12 秒轮播一次，同步失败的订阅自动跳过（仍可点击角标查看上次读数）。
  - Antigravity 需能运行 `agy usage --json`。
  - Grok 仅支持 [Grok Build CLI 2.x（Unified）](https://docs.grok.com/build/whats-new)。从 1.x 升级可运行 `grok update --channel unified`，登录后用 `grok usage --json` 确认能读取订阅额度。
- **选区用量分析**：Codex 支持按会话预估周额度。Antigravity（AGY）按模型组记录周余量，Grok 按套餐记录周或月余量。两者均可查看默认 WSL 中按会话、项目和模型汇总的消息与 Token，详见 [用量分析口径与隐私说明](manual/usage-analysis.md)。

## 隐私、排障与诊断

- **本地数据**：保存在 `%APPDATA%\dev.lingsamuel.codexweeklyoverlay\weekly.sqlite3`（额度历史与按需建立的用量索引默认不限天数，可设置保留期限），不保存聊天正文、工具输出、会话标题或登录凭证，不上传本地数据。
- **连接异常**：先在目标环境确认 `codex --version` 可运行且已登录（WSL 另需 `python3 --version`）；离线时沿用当前实例最后一次成功读数。
- **只读诊断**（自动退出，报告不含凭证、账号 ID 或会话内容）：
  - 额度：`CodexWeekly.exe --diagnose C:\path\quota.json [--source windows|wsl --distro <名称>]`
  - 其他订阅：`CodexWeekly.exe --diagnose C:\path\quota.json --provider antigravity|grok`
  - 会话：`CodexWeekly.exe --diagnose-sessions C:\path\sessions.json [--source windows|wsl --distro <名称>]`
