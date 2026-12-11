"""
Global Hotkey Manager for Alioth Dockbar.
Uses standard Win32 RegisterHotKey API with a dedicated hidden message window.
"""
import ctypes
from ctypes import wintypes
import threading
import win32api
import win32con
import win32gui

user32 = ctypes.WinDLL("user32", use_last_error=True)
user32.RegisterHotKey.argtypes = (wintypes.HWND, ctypes.c_int, wintypes.UINT, wintypes.UINT)
user32.RegisterHotKey.restype = wintypes.BOOL
user32.UnregisterHotKey.argtypes = (wintypes.HWND, ctypes.c_int)
user32.UnregisterHotKey.restype = wintypes.BOOL

# Modifiers
MOD_ALT = 0x0001
MOD_CONTROL = 0x0002
MOD_SHIFT = 0x0004
MOD_WIN = 0x0008
MOD_NOREPEAT = 0x4000

# Virtual Keys
VK_SPACE = 0x20
VK_A = ord('A')
VK_F = ord('F')

class GlobalHotkeyManager:
    """
    Spawns a clean background thread running a native Win32 message loop
    to capture RegisterHotKey messages and dispatch callbacks safely to the UI queue.
    """

    def __init__(self, on_spotlight=None, on_launchpad=None):
        self.on_spotlight = on_spotlight
        self.on_launchpad = on_launchpad
        self._thread = None
        self._hwnd = None
        self._running = False
        self._hotkey_ids = {}

    def start(self):
        if self._thread and self._thread.is_alive():
            return
        self._running = True
        self._thread = threading.Thread(target=self._run_hotkey_loop, daemon=True, name="AliothHotkeyListener")
        self._thread.start()

    def stop(self):
        self._running = False
        hwnd = self._hwnd
        if hwnd:
            try:
                win32gui.PostMessage(hwnd, win32con.WM_CLOSE, 0, 0)
            except win32gui.error:
                pass
        if self._thread and self._thread is not threading.current_thread():
            self._thread.join(timeout=1.0)

    def _wnd_proc(self, hwnd, msg, wparam, lparam):
        if msg == win32con.WM_HOTKEY:
            hk_id = wparam
            if hk_id == 1001:  # Spotlight
                if callable(self.on_spotlight):
                    self.on_spotlight()
                return 0
            elif hk_id == 1002:  # Launchpad
                if callable(self.on_launchpad):
                    self.on_launchpad()
                return 0
        elif msg in (win32con.WM_CLOSE, win32con.WM_DESTROY):
            win32gui.PostQuitMessage(0)
            return 0
        return win32gui.DefWindowProc(hwnd, msg, wparam, lparam)

    def _run_hotkey_loop(self):
        wnd_class = f"AliothHotkeyReceiverWnd_{threading.get_native_id()}"
        instance = win32api.GetModuleHandle(None)
        wc = win32gui.WNDCLASS()
        wc.lpfnWndProc = self._wnd_proc
        wc.lpszClassName = wnd_class
        wc.hInstance = instance
        registered = False
        try:
            win32gui.RegisterClass(wc)
            registered = True
            self._hwnd = win32gui.CreateWindowEx(
                0, wnd_class, "AliothHotkeyReceiver", 0,
                0, 0, 0, 0, 0, 0, instance, None,
            )
            if not self._running:
                return
            candidates = (
                (1001, "Spotlight", (
                    (MOD_WIN | MOD_ALT, VK_SPACE, "Win+Alt+Space"),
                    (MOD_ALT, VK_SPACE, "Alt+Space"),
                    (MOD_CONTROL | MOD_SHIFT, VK_SPACE, "Ctrl+Shift+Space"),
                )),
                (1002, "Launchpad", (
                    (MOD_WIN | MOD_ALT, VK_A, "Win+Alt+A"),
                    (MOD_CONTROL | MOD_ALT, VK_SPACE, "Ctrl+Alt+Space"),
                    (MOD_WIN | MOD_SHIFT, VK_F, "Win+Shift+F"),
                )),
            )
            for hotkey_id, label, shortcuts in candidates:
                for modifiers, key, name in shortcuts:
                    if user32.RegisterHotKey(self._hwnd, hotkey_id, modifiers | MOD_NOREPEAT, key):
                        self._hotkey_ids[hotkey_id] = (modifiers, key)
                        print(f"[Hotkeys] Atajo {label} activado: {name}")
                        break
            if self._running:
                win32gui.PumpMessages()
        except win32gui.error as exc:
            print(f"[Hotkeys] Error en el receptor de atajos: {exc}")
        finally:
            hwnd, self._hwnd = self._hwnd, None
            try:
                if hwnd:
                    for hotkey_id in self._hotkey_ids:
                        user32.UnregisterHotKey(hwnd, hotkey_id)
                    win32gui.DestroyWindow(hwnd)
            finally:
                self._hotkey_ids.clear()
                self._running = False
                if registered:
                    win32gui.UnregisterClass(wnd_class, instance)
            print("[Hotkeys] Loop de atajos finalizado.")
