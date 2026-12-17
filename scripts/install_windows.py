"""使用 Windows Python 3.11+ 原位更新当前用户已安装的 Codex Weekly 便携版。"""
import argparse
from contextlib import closing
import hashlib
import io
import os
from pathlib import Path
import sqlite3
import tempfile
import zipfile

from package_windows import portable_archive


def read_package(archive, target):
    """先校验整个包，内存中保留已校验的内容，避免退出后再读到另一个包。"""
    payload = archive.read_bytes()
    expected = archive.with_suffix(".zip.sha256").read_text(encoding="utf-8").split()[0]
    if hashlib.sha256(payload).hexdigest() != expected:
        raise ValueError("便携包 SHA-256 不匹配。")
    files = {}
    with zipfile.ZipFile(io.BytesIO(payload)) as package:
        for member in package.infolist():
            name = Path(member.filename).relative_to("CodexWeekly-windows-x64")
            if not (target / name).resolve().is_relative_to(target) or ".." in name.parts:
                raise ValueError(f"文件超出安装目录，{name}")
            if not member.is_dir():
                files[name] = package.read(member)
    if not {Path("CodexWeekly.exe"), Path("WebView2Loader.dll")} <= files.keys():
        raise ValueError("便携包缺少程序或 WebView2Loader.dll。")
    return files


def check_database(connection):
    result = connection.execute("PRAGMA quick_check").fetchone()
    if result != ("ok",):
        raise RuntimeError(f"数据库完整性检查失败，{result}")


def backup_installation(target, files, database, backup):
    """SQLite 在线备份包含 WAL 中已提交的数据。校验通过后原子替换唯一的备份。"""
    with tempfile.NamedTemporaryFile(dir=backup.parent, delete=False) as staging:
        temporary = Path(staging.name)
    try:
        with zipfile.ZipFile(temporary, "w", zipfile.ZIP_DEFLATED) as package:
            for name in files:
                if (target / name).is_file():
                    package.write(target / name, f"program/{name.as_posix()}")
            if database.is_file():
                with closing(sqlite3.connect(database.as_uri() + "?mode=ro", uri=True)) as source, \
                        closing(sqlite3.connect(":memory:")) as snapshot:
                    source.backup(snapshot)
                    check_database(snapshot)
                    package.writestr("weekly.sqlite3", snapshot.serialize())
        with zipfile.ZipFile(temporary) as package:
            if package.testzip() is not None:
                raise RuntimeError("安装备份校验失败。")
        temporary.replace(backup)
    finally:
        temporary.unlink(missing_ok=True)


def restore_files(target, touched, backup):
    """只还原本次写过的程序文件，保留包外文件和启动后产生的用户数据。"""
    with zipfile.ZipFile(backup) as saved:
        for name in reversed(touched):
            previous = f"program/{name.as_posix()}"
            path = target / name
            if previous in saved.namelist():
                path.write_bytes(saved.read(previous))
            else:
                path.unlink(missing_ok=True)


def install(target, files, database, backup, check, tray):
    executable = target / "CodexWeekly.exe"
    pid = tray.installed_process(executable)
    state = tray.capture(pid) if pid else None
    changes = [name for name, content in files.items()
               if not (target / name).is_file() or (target / name).read_bytes() != content]
    print(f"目标 {target}，进程 {pid}，共 {len(files)} 个文件，需更新 {len(changes)} 个。")
    if check or not changes:
        return
    if pid:
        tray.quit_app(pid)
    touched = []
    try:
        backup_installation(target, files, database, backup)
        if tray.installed_process(executable):
            raise RuntimeError("程序在备份期间重新启动，取消替换。")
        for name in changes:
            path = target / name
            path.parent.mkdir(parents=True, exist_ok=True)
            touched.append(name)
            path.write_bytes(files[name])
        for name, content in files.items():
            if (target / name).read_bytes() != content:
                raise RuntimeError(f"安装文件校验失败，{name}")
        if state:
            pid = tray.restart(executable, *state)
        if database.is_file():
            with closing(sqlite3.connect(database.as_uri() + "?mode=ro", uri=True)) as current:
                check_database(current)
    except Exception:
        running = tray.installed_process(executable)
        if touched:
            if running:
                tray.quit_app(running)
            restore_files(target, touched, backup)
        if state and (touched or not running):
            tray.restart(executable, *state)
        raise
    print(f"安装校验通过，进程 {pid}，备份 {backup}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="只检查便携包、当前安装和运行状态")
    args = parser.parse_args()
    if os.name != "nt":
        parser.error("请使用 Windows Python 运行，WSL 中可使用 py.exe -3。")
    import windows_tray

    root = Path(__file__).resolve().parents[1]
    archive, version = portable_archive(root)
    target = (Path(os.environ["LOCALAPPDATA"]) / "Programs/CodexWeekly").resolve()
    if not (target / "CodexWeekly.exe").is_file():
        parser.error(f"未找到既有安装，{target}")
    database = Path(os.environ["APPDATA"]) / "dev.lingsamuel.codexweeklyoverlay/weekly.sqlite3"
    files = read_package(archive, target)
    print(f"Codex Weekly {version} 便携包校验通过。")
    install(target, files, database, archive.parent / "windows-upgrade.zip", args.check, windows_tray)


if __name__ == "__main__":
    main()
