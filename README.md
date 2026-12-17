# Codex Weekly

薄荷绿的 Codex 周额度悬浮窗。Windows x64 桌面程序，Rust + Tauri 2 + React + SVG；网页界面使用系统 WebView2，无 Electron、C# 或 WinUI/WPF。

## 使用

需要 Windows 10/11 x64、[Microsoft Edge WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/) 和已登录的 Codex。解压可移植包后运行 `CodexWeekly.exe`，保留同目录的所有 DLL。可移植包不安装系统组件，NSIS 安装包包含 WebView2 安装引导。

- **Windows 本机**支持 Codex CLI（含 npm 安装）和 Microsoft Store 版 Codex 的内置程序，无需 WSL。
- **WSL** 需要在所选发行版安装 Python 3（仅标准库）和支持 `codex app-server` 的 Codex CLI。

### 悬浮窗与托盘

单击托盘图标或再次运行程序可打开主面板。关闭面板后圆环和托盘仍在运行，彻底退出请用托盘右键菜单。

- 在托盘菜单**锁定悬浮窗**后，圆环和空白区域允许鼠标穿透。仍可悬停气泡查看详情，或拖动气泡移动悬浮窗。
- **副屏断开**后，圆环暂时移到主屏，重连后恢复原位。通过托盘隐藏的悬浮窗在唤醒后仍保持隐藏。
- **蓝色气泡**统计工作中的会话（含等待确认），**红色气泡**只统计本次启动后完成且回执未读的会话。出现新的工作中会话或未读结果时，详情自动展开 8 秒。
- **任务完成提示音**默认开启，隐藏悬浮窗后仍有效，可在托盘菜单关闭。每次刷新最多响一声，同一轮只提醒一次。刷新前已读的结果不会触发提示，关闭期间检测到的结果也不会补响。

### 额度与重置

- **用量节奏**以匀速消耗为基准，指针标出截至当前可用掉的额度比例。双窗口时，上弧和下弧分别显示 5 小时和 7 天的余量，各有一枚时间指针，底部文字按周额度判断。单窗口时整圈和节奏都对应当前显示的额度。剩余额度与剩余时间的占比相差不超过 5 个百分点时显示「用量平稳」。超出这个范围时，余量占比偏低表示用得稍快，偏高表示用得稍慢。重置时间缺失或已过期时暂停判断。
- **额外重置**的琥珀色倒计时来自 [Codex Resets](https://codex-resets.com/zh-CN) 社区预告。预计重置早于正常重置时，指针和用量节奏按缩短后的周期计算。缺少周窗口时间但有余量时，悬停提示会给出平均每小时可用额度。备用重置券不影响倒计时。
- **周窗口自动启动**默认开启。额度恢复后，如果下次重置时间持续后移，程序会在独立临时会话中发送一条真实请求，可能消耗少量额度。可在「连接设置」关闭。[触发条件与重试规则](manual/weekly-window.md)
- **用量分析**只统计选区内的活动，包括跨天续聊。账号周额度消耗来自跨实例采样，会话用量和预估周额度来自当前实例的本地日志。[统计口径与数据范围](manual/usage-analysis.md)
- **多订阅轮播**每 12 秒切换一次已同步的订阅。「连接设置」中的 Antigravity 和 Grok 使用系统默认 WSL 发行版，独立于 Codex 来源。[多订阅配置与读数](manual/subscription-rotation.md)

## 额度和历史

周额度按服务返回的 10080 分钟窗口识别，兼容出现在 `primary` 或 `secondary` 的账号，显示 `100 - usedPercent`。额度采集使用只读账号查询。窗口重置时间以服务返回为准。

额度优先通过所选实例已有的 Codex daemon 查询，与会话状态共用代理连接。连接不可用、超时或未返回有效额度时，本轮启动临时 app-server 独立查询，读完即退出。

历史从首次成功同步开始，本地保留最近 90 天。默认每 60 秒采样一次，可设为 30～3600 秒。同一账号连续相同的周余量只保留首次和最后一次确认时间。余量按原始精度比较，断线重连、长时间未同步、切换账号或窗口长度变化时另起一段。升级会自动合并旧记录并回收空间，同值期间的逐次刷新明细不再保留。最近同步时间和重置倒计时继续随成功刷新更新。

两次采样之间，趋势图的悬停读数沿用前一次记录的余量。主图上的左右方向键只在真实采样点之间移动。

连接失败时显示当前实例最后一次成功同步的读数，并标记离线。没有该实例的缓存时显示占位。即使重置时间已过，也等待服务确认。历史按账号哈希分组，同一账号在 Windows 和 WSL 共用曲线。通过 daemon 查询时，以它当前使用的账号为准。首次采样到新账号时加载该账号的历史。升级会保留已有曲线，各实例的离线缓存从新版第一次成功采样起积累。系统默认 WSL 发行版改变后，下次刷新会切到实际发行版。

Windows 和 WSL 的 Codex 版本不同时，新版确认个人账号 ID 与登录邮箱后，曲线可延续旧版仅按邮箱识别的记录。组织工作区按工作区 ID 识别，旧协议缺少工作区 ID 时按当前实例记录。升级前仅存有邮箱哈希的历史缺少可恢复的工作区归属。

额外重置预告每 10 分钟从 codex-resets.com 读取一次，失败时沿用上次结果。请求不上传账号、额度或会话数据。预告按本地时间显示，实际重置以 Codex 的账号读数为准。

- 公告发布后，同一账号在原周窗口到期前余量回升，且重置时间表明已进入新周期，才会标记「本账号已重置」并恢复普通倒计时。单次读到 100% 不足以确认重置。
- 预计时间已过但公告仍在、账号尚未重置时，圆环显示「等待额外重置生效」，用量节奏恢复按正常周窗口计算。社区撤下安排后恢复普通倒计时。

应用数据位于 `%APPDATA%\dev.lingsamuel.codexweeklyoverlay\weekly.sqlite3`，包含额度、时间、账号分组哈希、各实例的最后读数和设置。首次拖选分析时建立本地会话用量索引，按文件变化增量读取，保留最近 90 天的事件，不保存聊天正文或标题。从 0.1.25 升级后，每个实例在首次分析时会重新读取日志，补齐模型和推理档位。凭证由所选实例中的 Codex 管理。程序退出时回收自己启动的桥接和 app-server。

## 故障恢复

1. 使用 Windows 本机时，确认 Codex 已安装并登录。CLI 用户可在 Windows 终端运行 `codex --version`。
2. 使用 WSL 时，先在目标发行版确认 `codex --version` 与 `python3 --version` 可运行。桥接在 WSL 内恢复 PATH、代理、NVM 和 CODEX_HOME 白名单。程序也支持常见的 NVM Node 安装和 `~/.local/bin`、`~/.cargo/bin` 中的 Codex。
3. 登录过期时，在所选实例恢复原有 Codex 登录。请求超时时检查该实例的网络。本地保存失败时检查应用数据目录权限与磁盘空间。

可用 `CodexWeekly.exe --diagnose C:\path\diagnostics.json --source windows` 验证 Windows 本机的只读额度连接，然后自动退出。默认诊断系统默认 WSL 发行版，亦可指定 `--source wsl --distro <发行版>`。成功时报告版本、额度及查询所用链路（`daemon` 或 `stdio`），失败时报告错误。报告无账号 ID 或凭证。

## 会话状态来源

气泡使用所选 Windows 或 WSL 实例中**现有 Codex daemon** 的真实状态，每 15 秒更新。通过原生 `codex app-server proxy` 和 WebSocket 控制连接读取完整分页会话列表；只统计 CLI、VS Code 与 app-server 的顶层交互会话，不包含子代理或已归档会话。蓝色采用 `active` 状态（包括等待确认）；红色须同时具备未读回执、最后一轮为 `completed`，且该轮真实 `completedAt` 不早于本次程序启动时刻。旧会话在启动后完成新一轮也计入，启动前的历史结果不计入；失败、中断或仍在生成的轮次不会冒充已完成。

启动时刻在程序入口固定，断线重连、刷新和实例切换都不重置，退出再启动才重新划定范围。完成时间缺失或无效时隐藏未知计数，不用会话的创建/更新时间猜测。红色表示“本次启动后完成且回执未读”；是否清除回执仍取决于原客户端，不能等同于确认用户实际没有阅读。

当前本机 0.164/0.165 协议已确认提供 `thread/list.readStates` 和最后轮次查询。气泡统计使用现有 daemon 的只读接口，统计范围为其管理的会话。没有 daemon 或接口不可用时隐藏气泡，额度圆环继续独立工作。

详情复用会话列表的标题和项目归属，项目名称通过 `project/list` 只读查询。未分配 Project 的会话按工作目录归组，目录缺失时归入“未归属”。缺少标题时显示“未命名会话”。详情数据只在本次运行中使用。

可用 `CodexWeekly.exe --diagnose-sessions C:\path\sessions.json --source windows` 无界面验证 Windows 会话统计，也支持与额度诊断相同的 WSL 参数。诊断进程也以自己的启动时间为界；报告只含计数、版本、启动时刻与错误说明，不含会话标题、预览、标识或内容。

## 开发和验证

Node.js 22.18+、npm、当前稳定版 Rust（本次验证为 1.99.1）、Python 3.11+。以锁文件中的依赖版本为准。Rust 核心库与 Windows UI 分离，可以直接在 WSL 测试：

```sh
npm ci
npm run check
npm test
npm run build
cargo test -p limit-core --locked
cargo test -p codex-weekly-overlay --test overlay_geometry --locked
cargo clippy -p limit-core -- -D warnings
python3 -m unittest discover -s scripts -p 'test_*.py'
```

网页预览：`npm run dev` 后访问 `http://127.0.0.1:1420/?demo=1`；悬浮窗预览用 `?view=overlay&demo=1`；额外重置预览用 `?demo=1&extra=1`；多订阅悬浮窗预览用 `?view=overlay&demo=1&subscriptions=1`。只有显式 `demo=1` 使用演示数据；普通浏览器无法访问本地额度，不会自动生成假数据。

Windows 桌面开发（安装 Visual Studio C++ 工具、Rust MSVC 和 WebView2）：`npm run tauri -- dev`。`custom-protocol` 特性用于发布内嵌网页资源，由 Tauri CLI 的 build 或本仓库发布脚本启用。直接使用 Cargo 发布构建时必须显式加 `--features custom-protocol`；开发服务器不是发布依赖。

WSL 交叉编译：安装 MinGW-w64 GCC、binutils 与 Windows GNU Rust 目标，然后运行 `bash scripts/build-windows.sh`。输出位于 `artifacts/`，包含完整可移植目录、ZIP 和 SHA-256；GNU 版自动包含锁定版本的 WebView2Loader 与实际导入的 MinGW DLL。

当前代码已经通过相应测试时，可使用 `bash scripts/build-windows.sh --skip-tests` 避免重复测试。可直接运行的目录固定为 `artifacts/CodexWeekly-windows-x64`，压缩包包含版本号；最多保留最新四份压缩包，不将 `docs` 开发文档打入发布包。

今后本机便携版原位升级统一使用仓库的 `scripts/install_windows.py`。构建验证后在 WSL 项目根目录运行 `py.exe -3 "$(wslpath -w "$PWD/scripts/install_windows.py")"`，追加 `--check` 仅预检。脚本只保留最近一次升级的数据库备份，详见开发文档 `docs/windows-upgrade.md`。

Windows MSVC 构建：运行 `powershell -ExecutionPolicy Bypass -File scripts/build-windows.ps1`。构建工具需要联网获取首次安装的依赖与 NSIS 工具。仓库不要求用户重新登录 Codex，也不提供 WSL/Codex 的自动安装功能。

## 资源使用

圆环采用事件驱动 SVG，没有持续动画或逐帧循环。静态界面使用软件合成以减少空闲 GPU 资源。主面板关闭后销毁。额度和会话统计通过一条轻量代理连接串行向现有 daemon 发送请求。会话统计缓存未变化的完成状态。退出仅关闭自己启动的代理。屏幕电源、显示器、工作区和 DPI 通知经 750 毫秒合并后恢复窗口与 WebView 边界，另保留每 10 秒的几何检查。息屏、拖动及位置保存期间暂停兜底恢复。内存包含共享 WebView2 运行时进程，不能仅用 exe 内存代表整个软件。实际测量与验证范围记录在 `docs/verification.md`。

## 协议参考

- [OpenAI Codex App Server](https://learn.chatgpt.com/docs/app-server)
- [Tauri 托盘](https://v2.tauri.app/learn/system-tray/)
- [Tauri 窗口 API](https://v2.tauri.app/reference/javascript/api/namespacewebviewwindow/)
