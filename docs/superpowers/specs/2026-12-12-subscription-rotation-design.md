# 多订阅额度轮播

现有悬浮窗用一个主圆环显示已启用订阅的额度，按固定顺序轮播同步成功且有读数的来源。轮到一家时显示提供商名称，其他已启用的订阅从左上角垂直排列。当前来源同步失败时立即让出主圆环，恢复后加入下一轮。没有同步成功的来源时，主圆环显示 Codex 的连接状态与已有读数。右侧用量之外的会话气泡继续读取 Codex daemon。

后台角标使用独立的品牌图形与进度弧。上弧表示五小时余量，下弧表示周余量。只有一个额度窗口时使用完整圆形底轨。角标悬停显示提供商全名、余量和重置时间，并暂缓轮播，方便对照读取。主窗口继续使用现有的百分比和倒计时版式，Codex 社区追加重置只在 Codex 显示。

点击后台角标立即将所选订阅显示在主圆环，锁定时由已有原生命中区域接收按下与抬起事件。手工查看可以显示连接中或失败的订阅。恢复自动轮播时从已同步的名单选择下一家。

Codex 沿用当前连接设置、采集、历史和周窗口自动启动逻辑，并从同一份额度响应提取短时窗口。Antigravity 和 Grok 可在主面板分别启用，使用系统默认 WSL 发行版内已有的 CLI 登录和只读 JSON 查询。新来源各自采样和报错，未配置或没有有效数据时显示等待或同步失败。外部 CLI 的额度输出没有可依赖的账号标识，本版在程序运行期为每家保留最后一份数据，历史曲线继续使用 Codex 样本。一次同步故障不会影响其他订阅。

验收覆盖双窗口和单窗口角标、单提供商模式、闲置提供商轮播、锁定穿透、失联读数以及旧版 Codex 数据。以 Windows 100% 缩放对应的实际像素检查图形标和角标是否与主环挤在一起。

额度格式参考 [Antigravity 官方额度文档](https://antigravity.google/docs/cli/commands/usage/) 和 [Grok CLI 2.0 的公开 JSON 样本](https://github.com/stablyai/orca/issues/54210)。图形标来源为 [Antigravity Press Assets](https://antigravity.google/press)、[Lobe Icons](https://github.com/lobehub/lobe-icons) 的 Codex 图标和 [SVG Logos](https://github.com/gilbarbara/logos) 的 Grok 图标。
