"""Keeps the Explorer icon view visible whenever Dockbar releases its pipe."""

import ctypes
import msvcrt
import os
import sys
import threading
import time
from ctypes import wintypes

import win32con
import win32gui
import win32process
from pywintypes import error as Win32Error

show_window_async = ctypes.windll.user32.ShowWindowAsync
show_window_async.argtypes = (wintypes.HWND, ctypes.c_int)
show_window_async.restype = wintypes.BOOL
get_std_handle = ctypes.windll.kernel32.GetStdHandle
get_std_handle.argtypes = (wintypes.DWORD,)
get_std_handle.restype = wintypes.HANDLE
is_hung_app_window = ctypes.windll.user32.IsHungAppWindow
is_hung_app_window.argtypes = (wintypes.HWND,)
is_hung_app_window.restype = wintypes.BOOL


def desktop_icon_window():
    views = []

    def visit(hwnd, _):
        try:
            if win32gui.GetClassName(hwnd) in ("Progman", "WorkerW"):
                view = win32gui.FindWindowEx(hwnd, 0, "SHELLDLL_DefView", None)
                icons = win32gui.FindWindowEx(view, 0, "SysListView32", None) if view else 0
                if icons:
                    views.append(icons)
        except Win32Error:
            pass  # Explorer may rebuild a window while it is being enumerated.
        return True

    win32gui.EnumWindows(visit, None)
    return next((hwnd for hwnd in views if win32gui.IsWindowVisible(hwnd)), views[0] if views else 0)


def restore_icons(hwnd, pid):
    if (
        hwnd and win32gui.IsWindow(hwnd)
        and win32process.GetWindowThreadProcessId(hwnd)[1] == pid
        and win32gui.GetClassName(hwnd) == "SysListView32"
        and win32gui.GetClassName(win32gui.GetParent(hwnd)) == "SHELLDLL_DefView"
    ):
        show_window_async(hwnd, win32con.SW_SHOWNOACTIVATE)


def run_recovery():
    hwnd = desktop_icon_window()
    if not hwnd:
        return
    pid = win32process.GetWindowThreadProcessId(hwnd)[1]
    input_pipe = sys.stdin.buffer if sys.stdin else os.fdopen(msvcrt.open_osfhandle(get_std_handle(-10), os.O_BINARY), "rb")
    output_pipe = sys.stdout.buffer if sys.stdout else os.fdopen(msvcrt.open_osfhandle(get_std_handle(-11), os.O_BINARY), "wb")
    originally_visible = bool(win32gui.IsWindowVisible(hwnd))
    restore = False
    try:
        output_pipe.write(f"{hwnd} {pid} {int(originally_visible)}\n".encode("ascii"))
        output_pipe.flush()
        owner = input_pipe.readline(40).strip()
        if not owner.isdigit() or not win32gui.IsWindow(int(owner)):
            return
        if originally_visible:
            restore = True
            if not show_window_async(hwnd, win32con.SW_HIDE):
                return
            deadline = time.monotonic() + 1.5
            while win32gui.IsWindowVisible(hwnd) and time.monotonic() < deadline:
                time.sleep(0.025)
            if win32gui.IsWindowVisible(hwnd):
                return
        output_pipe.write(b"ready\n")
        output_pipe.flush()
        released = threading.Event()

        def wait_for_release():
            try:
                os.read(input_pipe.fileno(), 1)
            except OSError:
                pass
            finally:
                released.set()

        threading.Thread(target=wait_for_release, daemon=True).start()
        owner = int(owner)
        while not released.wait(1):
            if not win32gui.IsWindow(owner) or is_hung_app_window(owner):
                break
    except OSError:
        pass  # A broken pipe also means that the owning Dockbar process is gone.
    finally:
        if restore:
            restore_icons(hwnd, pid)


if __name__ == "__main__":
    run_recovery()
