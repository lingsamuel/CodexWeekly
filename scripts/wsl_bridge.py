"""恢复 WSL 用户的 Codex 环境并桥接标准输入输出。"""
import json
import os
import pathlib
import pwd
import shutil
import signal
import subprocess
import sys
import tempfile
import threading


class BridgeError(Exception):
    pass


def stop_process_group(process):
    try:
        os.killpg(process.pid, signal.SIGTERM)
    except ProcessLookupError:
        pass
    try:
        process.wait(timeout=2)
    except subprocess.TimeoutExpired:
        pass
    # 根 launcher 退出不代表所有后代都退出。
    try:
        os.killpg(process.pid, signal.SIGKILL)
    except ProcessLookupError:
        pass
    process.wait()


def apply_shell_environment(output):
    allowed = {'PATH', 'CODEX_HOME', 'GROK_HOME', 'NVM_DIR', 'HTTP_PROXY', 'HTTPS_PROXY', 'ALL_PROXY',
               'NO_PROXY', 'http_proxy', 'https_proxy', 'all_proxy', 'no_proxy'}
    for entry in output.split(b'\0'):
        key, separator, value = entry.partition(b'=')
        name = key.decode('utf-8', errors='replace')
        if separator and name in allowed:
            os.environ[name] = value.decode('utf-8', errors='surrogateescape')


def load_shell_environment():
    # Windows wsl.exe --exec 不加载 .zshrc/NVM/代理；仅在 WSL 内恢复运行需要的白名单。
    shell = pwd.getpwuid(os.getuid()).pw_shell
    if not shell or not pathlib.Path(shell).is_file():
        return
    process = subprocess.Popen([shell, '-ic', 'command env -0'], stdin=subprocess.DEVNULL,
                               stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, start_new_session=True)
    try:
        output, _ = process.communicate(timeout=5)
        if process.returncode == 0:
            apply_shell_environment(output)
    except subprocess.TimeoutExpired:
        raise BridgeError('WSL shell 初始化超时，请检查 shell 启动配置是否等待交互。') from None
    finally:
        stop_process_group(process)
        process.stdout.close()


def locate_codex():
    return [locate_cli("codex", (".local/bin", ".cargo/bin")), "app-server", "--listen", "stdio://"]


def locate_cli(name, paths):
    found = shutil.which(name)
    if found:
        return found
    # wsl.exe --exec 不加载交互 shell；NVM 安装的 Node 通常不在默认 PATH 中。
    roots = [pathlib.Path.home() / ".nvm" / "versions" / "node"]
    if os.environ.get("NVM_DIR"):
        roots.insert(0, pathlib.Path(os.environ["NVM_DIR"]) / "versions" / "node")
    candidates = []
    for root in roots:
        if root.is_dir():
            candidates.extend(root.glob(f"*/bin/{name}"))
    candidates.sort(key=lambda item: item.stat().st_mtime, reverse=True)
    for executable in candidates:
        if executable.is_file() and os.access(executable, os.X_OK):
            os.environ["PATH"] = str(executable.parent) + os.pathsep + os.environ.get("PATH", "")
            return str(executable)
    for directory in paths:
        executable = pathlib.Path.home() / directory / name
        if executable.is_file() and os.access(executable, os.X_OK):
            return str(executable)
    label = {"codex": "Codex", "agy": "Antigravity", "grok": "Grok"}[name]
    raise BridgeError(f"此 WSL 发行版中未找到 {label} CLI。请确认已安装且可从终端启动。")


def relay_quota_stdio(command):
    process = subprocess.Popen(command, stdin=subprocess.PIPE, stderr=subprocess.DEVNULL,
                               start_new_session=True)
    parent_closed = threading.Event()

    def forward_input():
        try:
            while True:
                chunk = os.read(sys.stdin.fileno(), 65536)
                if not chunk:
                    break
                process.stdin.write(chunk)
                process.stdin.flush()
        except OSError:
            pass
        finally:
            parent_closed.set()

    try:
        # Codex 直接写入祖先进程的 stdout。输入单独转发，取消时用 EOF 回收整个进程组。
        threading.Thread(target=forward_input, daemon=True).start()
        while not parent_closed.wait(0.05):
            status = process.poll()
            if status is not None:
                return status
        return 0
    finally:
        stop_process_group(process)
        process.stdin.close()


def codex_home():
    return pathlib.Path(os.environ.get('CODEX_HOME') or pathlib.Path.home() / '.codex').resolve()


def antigravity_logs():
    """只在分析选区时读取归属信息。由 WSL 本地 SQLite 读取已提交的 WAL。"""
    import sqlite3
    from contextlib import closing
    from urllib.parse import unquote, urlsplit

    root = pathlib.Path.home() / '.gemini'
    home = root / 'antigravity-cli'
    sessions = {}
    projects = {}
    for path in (root / 'config' / 'projects').glob('*.json'):
        try:
            project = json.loads(path.read_text(encoding='utf-8'))
            projects[project['id']] = project['name']
        except (OSError, ValueError, KeyError, TypeError):
            continue
    result = {'home': str(home), 'sessions': sessions, 'incomplete': False}
    uri = (home / 'conversation_summaries.db').as_uri() + '?mode=ro'
    try:
        with closing(sqlite3.connect(uri, uri=True, timeout=2)) as db:
            for cid, parent, steps, title, project, workspaces in db.execute(
                    'SELECT conversation_id, parent_conversation_id, step_count, title, '
                    'project_id, workspace_uris FROM conversation_summaries'):
                directory = None
                try:
                    paths = json.loads(workspaces or '[]')
                    if len(paths) == 1 and paths[0].startswith('file:'):
                        directory = unquote(urlsplit(paths[0]).path)
                except (ValueError, TypeError, AttributeError, KeyError):
                    pass
                sessions[cid] = {'parent': parent or None, 'steps': steps or 0, 'title': title,
                                 'project_id': project or None, 'project': projects.get(project),
                                 'directory': directory}
    except sqlite3.Error:
        result['incomplete'] = True
    return result


def grok_logs():
    """在 WSL 内只读枚举会话归属。逐轮计量由已有 Rust 增量索引读取。"""
    home = pathlib.Path(os.environ.get('GROK_HOME') or pathlib.Path.home() / '.grok').resolve()
    sessions = {}
    parents = {}
    result = {'home': str(home), 'format': 'grok', 'sessions': sessions, 'incomplete': False}
    for folder in (home / 'sessions').glob('*/*'):
        if not folder.is_dir():
            continue
        if not (folder / 'updates.jsonl').is_file():
            # 未发起过请求的空会话也有 summary 和系统消息。
            events = folder / 'events.jsonl'
            if (folder / 'usage.json').is_file() or (events.is_file() and events.stat().st_size):
                result['incomplete'] = True
            continue
        try:
            summary = json.loads((folder / 'summary.json').read_text(encoding='utf-8'))
            info = summary['info']
            if info['id'] != folder.name:
                raise ValueError('session id mismatch')
            project = summary.get('git_root_dir')
            sessions[folder.name] = {
                'title': summary.get('generated_title'), 'directory': info.get('cwd'),
                'project_id': project, 'project': pathlib.Path(project).name if project else None,
                'created': summary.get('created_at'), 'forked': summary.get('forked_at'),
                'kind': summary.get('session_kind'),
            }
            # fork 的 parent_session_id 表示继承历史，只有明确的子代理元数据允许合并。
            for path in (folder / 'subagents').glob('*/meta.json'):
                link = json.loads(path.read_text(encoding='utf-8'))
                if link['parent_session_id'] == folder.name:
                    parents[link['child_session_id']] = folder.name
        except (OSError, ValueError, KeyError, TypeError):
            result['incomplete'] = True
    for child, parent in parents.items():
        if child in sessions:
            sessions[child]['parent'] = parent
        else:
            result['incomplete'] = True
    return result


def relay_weekly_activation(command, arguments):
    """独立 Codex 目录仅引用已有的文件型登录，临时文件随进程退出清理。"""
    credentials = codex_home() / 'auth.json'
    if not credentials.is_file():
        raise BridgeError("所选 WSL 实例缺少可供隔离会话使用的文件型 Codex 登录。")
    app_data = pathlib.Path.home() / '.local' / 'share' / 'codex-weekly-overlay'
    app_data.mkdir(mode=0o700, parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='weekly-', dir=app_data) as directory:
        (pathlib.Path(directory) / 'auth.json').symlink_to(credentials)
        os.environ['CODEX_HOME'] = directory
        for name in ('CODEX_API_KEY', 'OPENAI_API_KEY', 'OPENAI_IDENTITY_TOKEN_FILE'):
            os.environ.pop(name, None)
        os.chdir(directory)
        return relay_quota_stdio(command + arguments)


def main():
    try:
        if '--restore-shell-environment' in sys.argv:
            load_shell_environment()
        if '--usage-home' in sys.argv:
            print(json.dumps(str(codex_home())), flush=True)
            return 0
        if '--grok-logs' in sys.argv:
            print(json.dumps(grok_logs()), flush=True)
            return 0
        if '--antigravity-logs' in sys.argv:
            print(json.dumps(antigravity_logs()), flush=True)
            return 0
        if '--antigravity-usage' in sys.argv:
            return relay_quota_stdio([locate_cli("agy", (".local/bin",)), "usage", "--json"])
        if '--grok-usage' in sys.argv:
            return relay_quota_stdio([locate_cli("grok", (".local/bin", ".grok/bin")), "usage", "--json"])
        command = locate_codex()
        if '--daemon-proxy' in sys.argv:
            # 代理保持原始 WebSocket 字节；关闭时既有 daemon 继续运行。
            os.execvpe(command[0], [command[0], 'app-server', 'proxy'], os.environ)
        if '--weekly-activation' in sys.argv:
            index = sys.argv.index('--weekly-activation')
            return relay_weekly_activation(command, json.loads(sys.argv[index + 1]))
        return relay_quota_stdio(command)
    except BridgeError as error:
        print(json.dumps({"bridgeError": str(error)}, ensure_ascii=False), flush=True)
    except Exception:
        print(json.dumps({"bridgeError": "WSL 额度桥接启动失败，请检查 Python 3 与 Codex CLI。"},
                         ensure_ascii=False), flush=True)
    return 1


if __name__ == "__main__":
    sys.exit(main())
