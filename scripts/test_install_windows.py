import hashlib
from pathlib import Path
import sqlite3
import tempfile
import unittest
from unittest.mock import Mock
import zipfile

from install_windows import install, read_package


class UpgradeTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(dir=Path(__file__).resolve().parents[1])
        self.addCleanup(temp.cleanup)
        root = Path(temp.name)
        self.target = root / "installed"
        self.target.mkdir()
        self.executable = self.target / "CodexWeekly.exe"
        self.executable.write_bytes(b"previous")
        self.files = {Path("CodexWeekly.exe"): b"current", Path("manual/help.md"): b"help"}
        self.backup = root / "windows-upgrade.zip"
        self.db = root / "weekly.sqlite3"
        self.connection = sqlite3.connect(self.db)
        self.addCleanup(self.connection.close)
        self.connection.execute("PRAGMA journal_mode=WAL")
        self.connection.execute("CREATE TABLE samples (value INTEGER)")
        self.tray = Mock()
        self.tray.installed_process.return_value = None

    def upgrade(self, check=False):
        with unittest.mock.patch("builtins.print"):
            install(self.target, self.files, self.db, self.backup, check, self.tray)

    def test_preflight_and_repeat_preserve_the_previous_backup(self):
        self.upgrade(check=True)
        self.assertFalse(self.backup.exists())
        self.assertEqual(self.executable.read_bytes(), b"previous")
        self.upgrade()
        self.assertEqual(self.executable.read_bytes(), b"current")
        saved = self.backup.read_bytes()
        self.upgrade()
        self.assertEqual(self.backup.read_bytes(), saved)
        self.tray.restart.assert_not_called()

    def test_multiple_upgrades_retain_one_restorable_snapshot_including_wal(self):
        for version in range(1, 11):
            self.connection.execute("INSERT INTO samples VALUES (?)", (version,))
            self.connection.commit()
            self.files[Path("CodexWeekly.exe")] = str(version).encode()
            self.upgrade()
        self.assertEqual(list(self.backup.parent.glob("*.zip")), [self.backup])
        with zipfile.ZipFile(self.backup) as saved:
            self.assertEqual(saved.read("program/CodexWeekly.exe"), b"9")
            self.assertEqual(saved.namelist().count("weekly.sqlite3"), 1)
            restored = saved.extract("weekly.sqlite3", self.target)
        connection = sqlite3.connect(restored)
        self.addCleanup(connection.close)
        self.assertEqual(connection.execute("SELECT SUM(value) FROM samples").fetchone(), (55,))

    def test_failed_restart_rolls_back_only_packaged_files(self):
        self.tray.installed_process.side_effect = [12, None, 13]
        self.tray.capture.return_value = (True, None)
        self.tray.restart.side_effect = [RuntimeError("startup failed"), 14]
        unrelated = self.target / "notes.txt"
        unrelated.write_bytes(b"mine")
        with self.assertRaisesRegex(RuntimeError, "startup failed"):
            self.upgrade()
        self.assertEqual(self.executable.read_bytes(), b"previous")
        self.assertFalse((self.target / "manual/help.md").exists())
        self.assertEqual(unrelated.read_bytes(), b"mine")
        self.assertEqual(self.tray.restart.call_count, 2)

    def test_corrupt_package_is_rejected_before_install(self):
        archive = self.backup.parent / "app.zip"
        archive.write_bytes(b"corrupt")
        archive.with_suffix(".zip.sha256").write_text(hashlib.sha256(b"expected").hexdigest())
        with self.assertRaisesRegex(ValueError, "SHA-256"):
            read_package(archive, self.target)

    def test_failed_snapshot_keeps_old_backup_and_restarts_without_copying(self):
        self.tray.installed_process.side_effect = [12, None]
        self.tray.capture.return_value = (False, None)
        self.backup.write_bytes(b"previous backup")
        with unittest.mock.patch("install_windows.check_database", side_effect=RuntimeError("bad db")):
            with self.assertRaisesRegex(RuntimeError, "bad db"):
                self.upgrade()
        self.assertEqual(self.executable.read_bytes(), b"previous")
        self.assertEqual(self.backup.read_bytes(), b"previous backup")
        self.tray.restart.assert_called_once_with(self.executable, False, None)
