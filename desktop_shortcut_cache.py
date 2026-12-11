import ctypes
import os
import sqlite3
import time
from contextlib import closing
from pathlib import Path
from typing import NamedTuple

from pywintypes import com_error

from desktop_group_shell import file_key, shortcut_target


CACHE_PATH = Path(os.environ.get("LOCALAPPDATA", Path.home() / "AppData" / "Local")) / "AliothDockbar" / "shortcut-details.sqlite3"
CACHE_LIMIT = 512
REFRESH_INTERVAL = 300
RETRY_INTERVAL = 30


class ShortcutDetails(NamedTuple):
    stamp: str
    target: str
    modified: float | None
    checked_at: float


def read_cached_details(key):
    try:
        if not CACHE_PATH.is_file():
            return None
        with closing(sqlite3.connect(CACHE_PATH, timeout=0.025)) as db:
            row = db.execute(
                "SELECT stamp, target, modified, checked_at FROM shortcuts WHERE path = ?", (key,),
            ).fetchone()
        return ShortcutDetails(*row) if row else None
    except (OSError, sqlite3.Error):
        return None


def _save_details(key, details):
    try:
        CACHE_PATH.parent.mkdir(parents=True, exist_ok=True)
        with closing(sqlite3.connect(CACHE_PATH, timeout=0.25)) as db, db:
            db.execute(
                """CREATE TABLE IF NOT EXISTS shortcuts (
                    path TEXT PRIMARY KEY, stamp TEXT NOT NULL, target TEXT NOT NULL,
                    modified REAL, checked_at REAL NOT NULL
                )"""
            )
            db.execute(
                """INSERT INTO shortcuts VALUES (?, ?, ?, ?, ?)
                   ON CONFLICT(path) DO UPDATE SET stamp=excluded.stamp, target=excluded.target,
                   modified=excluded.modified, checked_at=excluded.checked_at
                   WHERE excluded.checked_at >= shortcuts.checked_at""",
                (key, *details),
            )
            db.execute(
                """DELETE FROM shortcuts WHERE path IN (
                    SELECT path FROM shortcuts ORDER BY checked_at DESC LIMIT -1 OFFSET ?
                )""",
                (CACHE_LIMIT,),
            )
    except (OSError, sqlite3.Error):
        pass


def _shortcut_stamp(path):
    info = os.stat(path, follow_symlinks=False)
    return f"{info.st_dev}:{info.st_ino}:{info.st_mtime_ns}:{info.st_size}"


def _destination_modified(target):
    drive, _ = os.path.splitdrive(target)
    if len(drive) == 2 and ctypes.windll.kernel32.GetDriveTypeW(ctypes.c_wchar_p(drive + os.sep)) != 4:
        return os.stat(target).st_mtime
    return None


def refresh_details(path, cached, results):
    started = time.time()
    key = file_key(path)
    try:
        stamp = _shortcut_stamp(path)
    except OSError:
        details = cached._replace(checked_at=started) if cached else ShortcutDetails("", "", None, started)
        results.put((key, details))
        return

    try:
        target = cached.target if cached and cached.target and cached.stamp == stamp else shortcut_target(path)
        try:
            modified = _destination_modified(target)
        except (OSError, ValueError, OverflowError):
            modified = cached.modified if cached and file_key(cached.target) == file_key(target) else None
        if stamp != _shortcut_stamp(path):
            raise OSError("El acceso directo cambió durante la consulta.")
    except (OSError, com_error):
        details = ShortcutDetails(stamp, "", None, started)
    else:
        details = ShortcutDetails(stamp, target, modified, started)
        _save_details(key, details)
    results.put((key, details))
