# 多订阅额度轮播

1. 在系统默认 WSL 发行版安装并登录要使用的 CLI。从 WSL 直接运行 `agy usage --json` 或 `grok usage --json`，确认能查询订阅额度。
2. 打开 Codex Weekly 主面板，在「连接设置」勾选要显示的订阅，再保存设置。多模型组的 Antigravity 账号可以在数据首次返回后选择模型组，默认优先显示 Gemini Models。
3. 有多家成功取得额度时，主圆环每 12 秒轮播一次。其他订阅继续在左上角纵排，同步中的订阅或同步失败的订阅在取得新读数后加入轮播。没有成功读数时，主圆环显示 Codex 的连接状态。有两种窗口时，上弧是五小时余量，下弧是七天余量。只有一种窗口时，额度沿整圈绘制。

悬停角标时会暂停轮播，并显示来源名称、各窗口的百分比和重置时间。同步失败时可以查看本次运行中该来源最后一次有效读数。右侧两个会话气泡来自 Codex，「额度趋势」展示 Codex 的历史。

点击角标会立即把该订阅切到主圆环，锁定悬浮窗时也可以点击。如果点开同步失败的订阅，主圆环会显示它的连接状态和已有读数。下一轮继续显示已同步的订阅。

Antigravity 需要能运行 `agy usage --json` 的 CLI 与 Google 订阅登录。Grok 使用 CLI 返回的订阅周期，旧版 CLI 提示暂无订阅数据时可先在 Grok 内运行 `/usage`。两项都使用系统默认 WSL 发行版，Codex 可在「Codex 来源」独立选择实例。

在 Windows 可运行 `CodexWeekly.exe --diagnose C:\path\quota.json --provider antigravity` 检查应用到 WSL CLI 的采集链路。检查 Grok 时使用 `--provider grok`。诊断报告只包含归一化的额度或问题提示。
