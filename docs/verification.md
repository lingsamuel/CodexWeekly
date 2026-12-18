# 测试与验证指南

按变更范围选择对应验证，避免对未变动的同批代码机械重跑。

## 1. 常规自动化验证（WSL）

```sh
npm run check                                                      # TypeScript 类型检查
npm test                                                           # 前端单元测试
npm run build                                                      # 生产构建（供浏览器回归使用）
cargo test -p limit-core --locked                                  # 核心库与 SQLite/估算测试
cargo test -p codex-weekly-overlay --test overlay_geometry --locked # 悬浮窗几何与恢复状态机测试
cargo clippy -p limit-core -- -D warnings                          # 核心库静态检查
cargo clippy -p codex-weekly-overlay --target x86_64-pc-windows-gnu -- -D warnings
python3 -m unittest discover -s scripts -p 'test_*.py'             # WSL 桥接与原位安装脚本测试
```

## 2. 浏览器回归与发布资源 CSP 检查

先完成 `npm run build`，用 `npm run dev` 启动本机 1420 端口的预览服务，再运行 `node src/tests/browser-check.mjs`。
- 验证悬浮窗单/双窗口、时间指针、额外重置、多订阅轮播、会话气泡展开/计时、主面板时间轴实时预览与选区用量分析，以及 Codex / AGY / Grok 切换、换组或周期、离线回显、旧请求隔离、跨年时间轴和保留期限设置。
- 校验发布资源在生产 CSP 下违规数为 0、页面运行错误为 0，且自动生成 16384 字节托盘 RGBA。
- 涉及视觉布局改动时，检查生成的截图（含 100% / 150% 缩放与窄窗口无溢出）。

## 3. 依赖本地真实数据的可选测试

本机 WSL 安装 Grok Unified 2.x 且有计量记录时，可运行 `cargo test -p limit-core --locked --test grok compare_local_grok_updates -- --ignored --nocapture`。测试只读会话更新流，按唯一轮次 ID 核对输入、缓存、输出与总 Token，不访问生产数据库。

本机 WSL 安装 AGY 且有两份对应的 transcript 时，可运行 `cargo test -p limit-core --locked --test antigravity compare_local_antigravity_transcripts -- --ignored --nocapture`。该项只读本机日志与会话摘要，用内存索引对比完整 transcript 的计数。核对期间避免向测试会话追加消息。

Codex 核心库另有 3 项默认 `#[ignore]` 的真实数据核对测试（需提供独立 SQLite 备份快照，**严禁直接指向正在运行的生产数据库**；SQL 导出需保留 `PRAGMA user_version`）：

```sh
# 1) 单会话逐响应对比
CODEX_USAGE_SAMPLE=/path/to/session.jsonl \
  cargo test -p limit-core --locked --test usage compare_local_usage_with_raw_responses -- --ignored --nocapture

# 2) 旧版索引迁移与事件一致性核对
CODEX_USAGE_SNAPSHOT=/path/to/weekly.sqlite3 CODEX_USAGE_HOME=/path/to/.codex \
  cargo test -p limit-core --locked --test usage migrate_local_snapshot_and_compare_events -- --ignored --nocapture

# 3) 真实选区周额度估算对比（左闭右开 Unix 毫秒，需包含已校准且有单价的模型用量）
CODEX_USAGE_SNAPSHOT=/path/to/weekly.sqlite3 CODEX_USAGE_HOME=/path/to/.codex \
  CODEX_USAGE_FROM_MS=<start_ms> CODEX_USAGE_TO_MS=<end_ms> \
  cargo test -p limit-core --locked --test usage compare_local_quota_estimates -- --ignored --nocapture
```

跨套餐验证时，把区间中点放在切换时间。测试核对整段和前后两段的估值、覆盖 Token、总 Token 和消息数，并按套餐输出原始索引的响应条数和时间范围。未支持的旧模型也能核对套餐归属。四档倍率和旧库迁移由 `usage` 的 `plans` 测试用可控样本验证。

## 4. Windows 原生隔离桌面恢复验收

修改窗口恢复、最小化、穿透或 DPI 逻辑后，使用独立 identifier 构建测试程序（防止单实例 mutex 影响用户正在运行的正式实例），并通过隔离桌面脚本验证：

```sh
# 1) 构建隔离测试版（仅用于测试，不可作为正式发行包）
TAURI_CONFIG='{"identifier":"dev.lingsamuel.codexweeklyrecoverytest"}' \
  cargo build -p codex-weekly-overlay --release --features custom-protocol --target x86_64-pc-windows-gnu --locked

# 2) 携带同目录 WebView2Loader.dll 与 MinGW DLL 后在 Windows PowerShell 运行
powershell -ExecutionPolicy Bypass -File scripts/verify-overlay-recovery.ps1 \
  -Executable <测试exe路径> -OutputDirectory <输出目录>
```

## 5. 打包、原位升级与只读诊断

- 便携包构建：`bash scripts/build-windows.sh`（当前代码已通过测试时可加 `--skip-tests`），检查 `artifacts/CodexWeekly-<ver>-windows-x64.zip`、`.sha256` 及包内不含 `docs/`。
- 原位升级：按 `docs/windows-upgrade.md` 执行 `install_windows.py`（先 `--check` 预检，再执行替换并自动验证单实例、托盘、悬浮窗与数据库完整性）。
- 实机只读诊断（不启动界面、不改状态）：
  - `CodexWeekly.exe --diagnose <out.json> [--source windows|wsl --distro <name>]`
  - `CodexWeekly.exe --diagnose <out.json> --provider antigravity|grok`
    - Grok 在默认 WSL 发行版使用已登录的 Unified 2.x。对照 `grok usage --json`，确认诊断中的周期、重置时间和剩余百分比（`100 - usedPercent`）一致。
  - `CodexWeekly.exe --diagnose-sessions <out.json> [--source windows|wsl --distro <name>]`
