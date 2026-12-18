import importlib.util
import json
import os
import pathlib
import select
import signal
import sqlite3
import subprocess
import sys
import tempfile
import time
import unittest
from unittest.mock import patch

MODULE = pathlib.Path(__file__).with_name("wsl_bridge.py")


class BridgeTests(unittest.TestCase):
    def test_shell_environment_only_imports_runtime_allowlist(self):
        spec = importlib.util.spec_from_file_location("wsl_bridge", MODULE)
        bridge = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(bridge)
        environment = b'PATH=/expected/node/bin\0https_proxy=http://localhost:7890\0CODEX_HOME=/existing/codex\0PRIVATE_ACCESS_TOKEN=private\0'
        with patch.dict(os.environ, {}, clear=True):
            bridge.apply_shell_environment(environment)
            self.assertEqual(os.environ['PATH'], '/expected/node/bin')
            self.assertEqual(os.environ['CODEX_HOME'], '/existing/codex')
            self.assertIn('https_proxy', os.environ)
            self.assertNotIn('PRIVATE_ACCESS_TOKEN', os.environ)

    def start_bridge(self, server, *, arguments=(), home=None):
        wrapper = f"""
import sys
import os
import pathlib
namespace = {{'__name__': 'test_bridge'}}
exec(compile({MODULE.read_text()!r}, 'wsl_bridge.py', 'exec'), namespace)
namespace['locate_codex'] = lambda: [sys.executable, '-u', '-c', {server!r}]
home = {str(home) if home else None!r}
if home:
    pathlib.Path.home = classmethod(lambda cls: pathlib.Path(home))
    os.environ['CODEX_HOME'] = str(pathlib.Path(home) / 'existing')
sys.argv = ['wsl_bridge', *{list(arguments)!r}]
sys.exit(namespace['main']())
"""
        return subprocess.Popen([sys.executable, '-u', '-c', wrapper], stdin=subprocess.PIPE,
                                stdout=subprocess.PIPE, stderr=subprocess.PIPE)

    def readline(self, bridge):
        self.assertTrue(select.select([bridge.stdout], [], [], 5)[0], '桥接未返回输出')
        return bridge.stdout.readline()

    def test_forwards_typed_messages_while_parent_pipe_is_open(self):
        server = """
import sys
for line in sys.stdin.buffer:
    sys.stdout.buffer.write(line)
    sys.stdout.buffer.flush()
"""
        with self.start_bridge(server) as bridge:
            try:
                for message in [{'id': 1, 'method': 'initialize'}, {'id': 2, 'method': 'account/rateLimits/read'}]:
                    bridge.stdin.write((json.dumps(message) + '\n').encode())
                    bridge.stdin.flush()
                    self.assertEqual(json.loads(self.readline(bridge)), message)
            finally:
                bridge.stdin.close()
                bridge.stdin = None
                _, errors = bridge.communicate(timeout=5)
            self.assertEqual(bridge.returncode, 0, errors.decode())

    def test_antigravity_summary_reads_committed_wal_and_excludes_bodies(self):
        with tempfile.TemporaryDirectory(dir=MODULE.parent.parent) as root:
            home = pathlib.Path(root) / '.gemini' / 'antigravity-cli'
            home.mkdir(parents=True)
            projects = home.parent / 'config' / 'projects'
            projects.mkdir(parents=True)
            (projects / 'one.json').write_text(json.dumps({'id': 'p', 'name': 'Example'}))
            db = sqlite3.connect(home / 'conversation_summaries.db')
            self.addCleanup(db.close)
            db.execute('PRAGMA journal_mode=WAL')
            db.execute('CREATE TABLE conversation_summaries (conversation_id, parent_conversation_id, '
                       'step_count, title, project_id, workspace_uris, preview)')
            db.execute('INSERT INTO conversation_summaries VALUES (?,?,?,?,?,?,?)',
                       ('child', 'root', 3, 'title', 'p', '["file:///work/a%20b"]', 'private-body'))
            db.commit()
            with self.start_bridge('', arguments=['--antigravity-logs'], home=root) as bridge:
                data, errors = bridge.communicate(timeout=5)
            self.assertEqual(bridge.returncode, 0, errors.decode())
            self.assertNotIn(b'private-body', data)
            self.assertEqual(json.loads(data), {
                'home': str(home), 'incomplete': False, 'sessions': {'child': {
                    'title': 'title', 'parent': 'root', 'steps': 3, 'project_id': 'p',
                    'project': 'Example', 'directory': '/work/a b'}}})
            self.assertEqual(db.execute('SELECT preview FROM conversation_summaries').fetchone(), ('private-body',))
            db.close()

    def test_grok_logs_only_return_attribution_and_distinguish_forks_from_children(self):
        with tempfile.TemporaryDirectory(dir=MODULE.parent.parent) as root:
            home = pathlib.Path(root) / '.grok'
            sessions = home / 'sessions' / 'workspace'
            for name in ('root', 'child', 'fork', 'empty'):
                folder = sessions / name
                folder.mkdir(parents=True)
                summary = {'info': {'id': name, 'cwd': '/project/src'}, 'git_root_dir': '/project',
                           'session_summary': 'private body', 'num_chat_messages': 1}
                if name == 'fork':
                    summary.update(session_kind='fork', parent_session_id='root', forked_at='2026-01-01T00:00:00Z')
                if name == 'child':
                    summary.update(session_kind='subagent')
                (folder / 'summary.json').write_text(json.dumps(summary))
                if name != 'empty':
                    (folder / 'updates.jsonl').write_text('private body')
            child = sessions / 'root' / 'subagents' / 'agent'
            child.mkdir(parents=True)
            (child / 'meta.json').write_text(json.dumps({
                'child_session_id': 'child', 'parent_session_id': 'root', 'prompt': 'private prompt'}))
            with patch.dict(os.environ, {'GROK_HOME': str(home)}), self.start_bridge('', arguments=['--grok-logs']) as bridge:
                data, errors = bridge.communicate(timeout=5)
            self.assertEqual(bridge.returncode, 0, errors.decode())
            self.assertNotIn(b'private', data)
            result = json.loads(data)
            self.assertFalse(result['incomplete'])
            self.assertEqual(set(result['sessions']), {'root', 'child', 'fork'})
            self.assertEqual(result['sessions']['child']['parent'], 'root')
            self.assertNotIn('parent', result['sessions']['fork'])
            self.assertEqual(result['sessions']['root']['project'], 'project')

    def test_usage_home_returns_resolved_codex_directory_without_starting_codex(self):
        with tempfile.TemporaryDirectory(dir=MODULE.parent.parent) as root:
            home = pathlib.Path(root)
            (home / 'existing').mkdir()
            with self.start_bridge("raise SystemExit(9)", arguments=['--usage-home'], home=home) as bridge:
                output, errors = bridge.communicate(timeout=5)
                self.assertEqual(bridge.returncode, 0, errors.decode())
                self.assertEqual(json.loads(output), str((home / 'existing').resolve()))

    def test_weekly_activation_isolates_configuration_and_cleans_up_its_home(self):
        server = """
import json, os, pathlib, sys
home = pathlib.Path(os.environ['CODEX_HOME'])
print(json.dumps({
    'home': str(home), 'cwd': str(pathlib.Path.cwd()), 'args': sys.argv[1:],
    'instructions': (home / 'AGENTS.md').exists(), 'config': (home / 'config.toml').exists(),
    'auth_target': str((home / 'auth.json').readlink())
}), flush=True)
sys.stdin.read()
"""
        with tempfile.TemporaryDirectory(dir=MODULE.parent.parent) as root:
            home = pathlib.Path(root)
            existing = home / 'existing'
            existing.mkdir()
            (existing / 'auth.json').write_text('{}')
            (existing / 'config.toml').write_text('[mcp_servers.example]\ncommand = "example"\n')
            (existing / 'AGENTS.md').write_text('Test instructions')
            arguments = ['--weekly-activation', json.dumps(['--disable', 'hooks'])]
            with self.start_bridge(server, arguments=arguments, home=home) as bridge:
                result = json.loads(self.readline(bridge))
                bridge.stdin.close()
                bridge.stdin = None
                _, errors = bridge.communicate(timeout=5)
                self.assertEqual(bridge.returncode, 0, errors.decode())
            self.assertNotEqual(result['home'], str(existing))
            self.assertEqual(result['cwd'], result['home'])
            self.assertEqual(result['args'], ['--disable', 'hooks'])
            self.assertFalse(result['instructions'])
            self.assertFalse(result['config'])
            self.assertEqual(result['auth_target'], str(existing / 'auth.json'))
            self.assertFalse(pathlib.Path(result['home']).exists())
            self.assertTrue((existing / 'auth.json').is_file())

    def test_parent_eof_reaps_process_group_including_descendants_ignoring_sigterm(self):
        server = """
import os, subprocess, sys, time
child = subprocess.Popen([sys.executable, '-u', '-c',
    'import signal,time;signal.signal(signal.SIGTERM,signal.SIG_IGN);print("ready",flush=True);time.sleep(30)'],
    stdout=subprocess.PIPE)
child.stdout.readline()
print(os.getpid(), child.pid, flush=True)
time.sleep(30)
"""
        with self.start_bridge(server) as bridge:
            group = None
            try:
                group, child = map(int, self.readline(bridge).split())
                bridge.stdin.close()
                bridge.stdin = None
                _, errors = bridge.communicate(timeout=5)
                self.assertEqual(bridge.returncode, 0, errors.decode())
                status = pathlib.Path(f'/proc/{child}/status')
                deadline = time.monotonic() + 1
                while True:
                    try:
                        if '\nState:\tZ' in status.read_text():
                            break
                    except FileNotFoundError:
                        break
                    self.assertLess(time.monotonic(), deadline, 'app-server 后代仍在运行')
                    time.sleep(0.01)
            finally:
                if group is not None:
                    try:
                        os.killpg(group, signal.SIGKILL)
                    except ProcessLookupError:
                        pass
                if bridge.poll() is None:
                    bridge.kill()


if __name__ == "__main__":
    unittest.main()
