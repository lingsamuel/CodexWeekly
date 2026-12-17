# Windows 便携版原位升级

今后替换本机已安装的 Codex Weekly，统一运行受版本控制的 `scripts/install_windows.py`。构建和安装分开执行。不要临时编写替换脚本、手工覆盖程序或直接运行构建目录里的程序。

在项目根目录用 `bash scripts/build-windows.sh` 构建并完成相应验证。已通过同批测试时可加 `--skip-tests`。然后在 WSL 中运行下列命令，使用 Windows 的 Python 3.11 或更高版本访问当前用户的进程和 SQLite 数据库。

```sh
py.exe -3 "$(wslpath -w "$PWD/scripts/install_windows.py")"
```

Windows 下直接运行 `py -3 scripts/install_windows.py`。追加 `--check` 可仅检查包与安装目标，不退出程序或写入文件。

## 行为与边界

- 从当前项目版本定位便携 ZIP，先核对 SHA-256 和包内文件。只更新当前用户的 `%LOCALAPPDATA%\Programs\CodexWeekly` 既有安装，保留包外文件。
- 运行中时通过托盘的「退出 Codex Weekly」正常退出。退出失败时停止，不强杀进程。记录主面板位置和窗口状态，重启后还原。原本未运行时只替换文件。
- 备份将被覆盖的程序文件和数据库。无论升级多少次，始终只保留一份最新的数据库备份。新快照校验通过后替换 `artifacts/windows-upgrade.zip`，不按时间或版本另存。预检和文件完全一致时不备份。备份不提交也不打入发行包。
- 逐文件校验安装结果。运行中的实例重启后检查单实例、托盘、悬浮窗和数据库完整性。复制或启动失败时，在程序正常退出后回退本次替换的文件。保留数据库备份供排查，脚本不会用旧快照覆盖用户的新数据。
