# 多订阅额度轮播

Antigravity 和 Grok 都使用**系统默认 WSL 发行版**，不受「Codex 来源」影响。请在该发行版安装并登录对应的 CLI。

- **Antigravity** 需要已登录 Google 订阅账号，且 `agy usage --json` 能返回额度。多模型组账号首次同步后可选择模型组，默认优先显示 Gemini Models。
- **Grok** 使用 `grok usage --json` 返回的订阅周期。旧版 CLI 提示暂无订阅数据时，可先在 Grok 内运行 `/usage`。

## 如何看圆环

同时有两个额度窗口时，上弧表示 5 小时余量，下弧表示 7 天余量。只有一个窗口时使用整圈。右侧会话气泡和「额度趋势」始终只反映 Codex 的数据。

主圆环每 12 秒轮播一次已同步的订阅。悬停角标会暂停轮播，锁定悬浮窗后仍可通过角标切换订阅。

同步失败的订阅暂不参与轮播，手动切换过去仍可查看本次运行中最后一次有效读数。所有订阅都未同步成功时，主圆环显示 Codex 的连接状态。

## 连接诊断

在 Windows 可运行 `CodexWeekly.exe --diagnose C:\path\quota.json --provider antigravity` 检查应用到 WSL CLI 的采集链路。检查 Grok 时使用 `--provider grok`。诊断报告只包含归一化的额度或问题提示。
