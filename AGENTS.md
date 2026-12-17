# Codex Weekly 项目开发指南（AI / 开发者入口）

本项目为 Windows x64 桌面悬浮窗（Rust + Tauri 2 + React + TypeScript + SVG + SQLite），支持在 WSL 下直接测试核心库与前端，并通过 MinGW 交叉编译 Windows 便携包。

## 模块职责

- `crates/limit-core/`：平台无关核心库（无桌面依赖，WSL 原生可测）。负责额度/会话/多订阅/周窗口激活的 RPC 与领域解析、设置校验、SQLite 持久化、日志增量索引与周额度估算校准。
- `src-tauri/`：Windows 桌面宿主。负责单实例、托盘、悬浮窗几何恢复与锁定穿透命中测试（`overlay_geometry` / `overlay_recovery` / `overlay_input`）、Windows/WSL 来源解析（`source`）、共享 daemon 代理（`daemon`）、后台调度（`collector` / `activity` / `subscriptions` / `weekly_activation` / `usage`）与无界面诊断 CLI。
- `src/`：React 前端（`views/Overlay.tsx` 与 `views/Dashboard.tsx` 共用前端产物）。纯事件驱动 SVG，无持续动画循环；托盘图标由前端 SVG 渲染为 RGBA 提交后端。
- `scripts/`：构建、打包、升级、WSL 桥接与原生恢复脚本（均受版本控制）。

## 关键不变量（改动前必读）

1. **文档与打包边界**：`scripts/package_windows.py` 打包 `README.md` 与 `manual/`。`README.md` 和 `manual/` 仅面向人类使用者，不得包含开发/构建/内部进度内容，不得复述界面已写明的操作；`docs/` 与 `AGENTS.md` 绝不打入发行包。
2. **只读与隔离原则**：额度查询、会话状态读取、日志索引全程只读，**绝不修改或清除原 Codex 客户端的已读回执**。唯一会发起真实模型请求的功能是「周窗口自动启动」，必须通过独立目录与符号链接隔离 `auth.json`，发送前校验 `instructionSources` 与禁用工具生效。
3. **来源切换并发安全**：切换 Codex 来源或账号时递增修订序号，迟到的异步采样、历史曲线或选区用量响应不得覆盖当前状态，且不得复用上一个来源的 WSL `codexHome`。
4. **SQLite 迁移与备份**：数据库位于 `%APPDATA%\dev.lingsamuel.codexweeklyoverlay\weekly.sqlite3`（当前 `PRAGMA user_version = 3`）。任何备份/导出必须保留 `user_version` 与 WAL 已提交数据；严禁直接覆盖用户数据库。
5. **窗口恢复与拖动竞态**：仅用户手动拖动结束时保存悬浮窗位置；系统 `Moved`、临时副屏回退、最小化坐标（`(-32000,-32000)`）严禁写入设置。解除最小化必须使用非激活方式（`SW_SHOWNOACTIVATE`）。
6. **发布构建特性**：发布内嵌前端必须启用 `--features custom-protocol`（由构建脚本处理）。版本号在 `Cargo.toml`、`package.json`、`src-tauri/tauri.conf.json` 三处同步。
7. **原位升级唯一路径**：替换本机安装必须使用 `scripts/install_windows.py`（见 `docs/windows-upgrade.md`），禁止临时手写覆盖脚本或直接运行 `artifacts/` 中的构建产物。

## 常用命令速查

```sh
# 常规验证（WSL）
npm ci && npm run check && npm test && npm run build
cargo test -p limit-core --locked
cargo test -p codex-weekly-overlay --test overlay_geometry --locked
cargo clippy -p limit-core -- -D warnings
cargo clippy -p codex-weekly-overlay --target x86_64-pc-windows-gnu -- -D warnings
python3 -m unittest discover -s scripts -p 'test_*.py'

# 网页预览（仅显式 demo=1 使用内置演示数据，无自动假数据）
npm run dev
# 主面板：http://127.0.0.1:1420/?demo=1
# 悬浮窗：http://127.0.0.1:1420/?view=overlay&demo=1
# 额外重置：&extra=1    多订阅：&subscriptions=1

# 构建 Windows x64 便携包（当前代码已测过可加 --skip-tests）
bash scripts/build-windows.sh [--skip-tests]

# Windows MSVC + NSIS 安装包
powershell -ExecutionPolicy Bypass -File scripts/build-windows.ps1

# 本机便携版原位升级（WSL 中调用 Windows Python；--check 仅预检）
py.exe -3 "$(wslpath -w "$PWD/scripts/install_windows.py")" [--check]
```

## 开发文档索引

- `docs/architecture.md`：进程/窗口架构、采集代理链路、SQLite 存储契约、穿透与恢复机制、资源约束
- `docs/domain-rules.md`：额度与历史压缩、额外重置、周窗口激活、多订阅、会话状态、用量统计与估算校准规则
- `docs/verification.md`：浏览器回归、本地真实快照测试、隔离桌面原生恢复验收与只读诊断命令
- `docs/windows-upgrade.md`：本机 Windows 便携版原位升级流程、校验、备份与回退契约
