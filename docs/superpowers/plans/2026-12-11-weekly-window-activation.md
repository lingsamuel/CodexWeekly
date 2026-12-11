# 重置后自动启动周额度窗口实施计划

> 使用 `superpowers:executing-plans` 执行。设计与实现作为一个功能提交。

**目标**是在周额度恢复、服务仍返回滚动日期时，自动执行短 Codex 轮次并核对窗口是否固定。

**架构**沿用后台额度采集、SQLite 账号历史、stdio App Server 和现有状态广播。临时会话使用独立目录及文件型登录，由原生 Windows 启动器和 WSL 桥接分别准备。

**技术栈**为 Rust、SQLite、Tauri、React 和 Python WSL 桥接。

- [x] 在 `crates/limit-core/src/store/weekly_activation.rs` 基于原始额度历史确认 30 秒以上的时间漂移。用账号关联规则合并历史和重试状态。SQLite 在发送前更新次数，三次后的新样本决定警告。为自然重置、提前重置、手动使用、账号及来源切换和第三次失败编写行为测试。
- [x] 扩展 `quota_rpc.rs` 中既有的 stdio 传输以读取轮次通知，在 `weekly_activation_rpc.rs` 验证生效配置与临时会话的指令来源。模拟协议覆盖实际输出后立即中断、超时收尾和隔离失败。
- [x] 在 `src-tauri/src/weekly_activation.rs` 与 `scripts/wsl_bridge.py` 启动隔离的 App Server。现有收集器驱动检测及会话，重新查询额度并广播状态。
- [x] 在 `Dashboard.tsx`、`Overlay.tsx` 及其样式中加入开启设置、执行状态和警告。同步使用文档与版本号至 0.1.16。
- [x] 执行核心库、前端、桥接和窗口几何测试，检查 Windows 目标，并通过仓库构建脚本生成可移植包。
- [x] 按用户要求在当前安装目录原位更新，核对文件哈希、原设置与历史，重启后确认首条新采样。
