import os
import sys
import gc
import re
import time
import math
import queue
import subprocess
import struct
import uuid
import ctypes
from collections import OrderedDict
from ctypes import wintypes
import tkinter as tk
from tkinter import messagebox, simpledialog, colorchooser, filedialog
from PIL import Image, ImageTk, ImageDraw, ImageFont, ImageFilter

import icon_extractor
import window_utils
from config import ConfigManager
from custom_menu import CustomMenu
from window_utils import (
    launch_target,
    set_tool_window,
    update_layered_pil,
    release_layered_surface,
    flatten_pil_for_colorkey,
    alpha_rounded_rect,
    alpha_ellipse,
    alpha_line,
    resolve_styled_font,
    find_lowest_app_above_desktop,
    get_battery_status,
    resolve_shortcut_target,
    open_file_location,
    copy_files_to_clipboard,
    copy_text_to_clipboard,
    share_path_via_email,
    show_file_properties,
    ask_styled_text,
    get_screen_metrics,
    hex_to_rgb,
    tooltip_style,
    tooltip_size,
    draw_tooltip,
)

user32 = ctypes.windll.user32
gdi32 = ctypes.windll.gdi32
shell32 = ctypes.windll.shell32
comctl32 = ctypes.windll.comctl32
kernel32 = ctypes.windll.kernel32
ole32 = ctypes.windll.ole32

class _WIN_GUID(ctypes.Structure):
    _fields_ = [
        ("Data1", wintypes.DWORD),
        ("Data2", wintypes.WORD),
        ("Data3", wintypes.WORD),
        ("Data4", ctypes.c_ubyte * 8),
    ]

class _PROPERTYKEY(ctypes.Structure):
    _fields_ = [("fmtid", _WIN_GUID), ("pid", wintypes.DWORD)]

class _PROPVARIANT(ctypes.Structure):
    _fields_ = [
        ("vt", wintypes.WORD),
        ("r1", wintypes.WORD),
        ("r2", wintypes.WORD),
        ("r3", wintypes.WORD),
        ("ptr", ctypes.c_void_p),
        ("extra", ctypes.c_void_p),
    ]

_IID_IPropertyStore = _WIN_GUID(
    0x886D8EEB, 0x8CF2, 0x4446,
    (ctypes.c_ubyte * 8)(0x8D, 0x02, 0xCD, 0xBA, 0x1D, 0xBD, 0xCF, 0x99),
)
_PKEY_AppUserModel_ID = _PROPERTYKEY(
    _WIN_GUID(
        0x9F4C2855, 0x9F79, 0x4B39,
        (ctypes.c_ubyte * 8)(0xA8, 0xD0, 0xE1, 0xD4, 0x2D, 0xE1, 0xD5, 0xF3),
    ),
    5,
)

try:
    shell32.SHGetPropertyStoreForWindow.argtypes = [wintypes.HWND, ctypes.POINTER(_WIN_GUID), ctypes.POINTER(ctypes.c_void_p)]
    shell32.SHGetPropertyStoreForWindow.restype = ctypes.HRESULT
    ole32.PropVariantClear.argtypes = [ctypes.POINTER(_PROPVARIANT)]
except Exception:
    pass


def _get_window_aumid(hwnd):
    """Reads Win32 System.AppUserModel.ID from a top-level HWND via SHGetPropertyStoreForWindow."""
    p_store = ctypes.c_void_p()
    try:
        hr = shell32.SHGetPropertyStoreForWindow(wintypes.HWND(hwnd), ctypes.byref(_IID_IPropertyStore), ctypes.byref(p_store))
        if hr != 0 or not p_store.value:
            return ""
        vtable = ctypes.cast(p_store.value, ctypes.POINTER(ctypes.POINTER(ctypes.c_void_p))).contents
        get_value = ctypes.WINFUNCTYPE(ctypes.HRESULT, ctypes.c_void_p, ctypes.POINTER(_PROPERTYKEY), ctypes.POINTER(_PROPVARIANT))(vtable[5])
        release = ctypes.WINFUNCTYPE(wintypes.ULONG, ctypes.c_void_p)(vtable[2])
        pv = _PROPVARIANT()
        out = ""
        try:
            hr2 = get_value(p_store.value, ctypes.byref(_PKEY_AppUserModel_ID), ctypes.byref(pv))
            if hr2 == 0 and pv.vt == 31 and pv.ptr:
                out = ctypes.wstring_at(pv.ptr) or ""
        finally:
            try:
                ole32.PropVariantClear(ctypes.byref(pv))
            except Exception:
                pass
            try:
                release(p_store.value)
            except Exception:
                pass
        return out.strip()
    except Exception:
        return ""

try:
    import pythoncom
    import win32clipboard
    import win32com.server.util
    HAS_PYWIN32_OLE = True
except Exception:
    HAS_PYWIN32_OLE = False

# Win32 Constants
WM_DROPFILES = 0x0233
GWL_EXSTYLE = -20
WS_EX_TOOLWINDOW = 0x00000080
WS_EX_LAYERED = 0x00080000
HWND_TOP = 0
HWND_BOTTOM = 1
HWND_TOPMOST = ctypes.c_void_p(-1).value
HWND_NOTOPMOST = ctypes.c_void_p(-2).value
SWP_NOMOVE = 0x0002
SWP_NOSIZE = 0x0001
SWP_NOACTIVATE = 0x0010
SWP_SHOWWINDOW = 0x0040

# OLE DROPEFFECT Constants (Standard oleidl.h)
DROPEFFECT_NONE = 0
DROPEFFECT_COPY = 1
DROPEFFECT_MOVE = 2
DROPEFFECT_LINK = 4
DROPEFFECT_SCROLL = 0x80000000

SUBCLASSPROC = ctypes.WINFUNCTYPE(
    ctypes.c_longlong,
    wintypes.HWND,
    wintypes.UINT,
    wintypes.WPARAM,
    wintypes.LPARAM,
    ctypes.c_size_t,
    ctypes.c_size_t
)

if HAS_PYWIN32_OLE:
    class DockOleDropTarget:
        """
        Crash-safe OLE IDropTarget for Windows 11 Explorer & Desktop drag-and-drop.
        IMPORTANT: Never call Win32 GUI/message APIs (SetWindowPos, UpdateLayeredWindow)
        or Tkinter methods (root.after, winfo_*) synchronously inside COM callbacks,
        because re-entering Tcl_DoOneEvent/Win32 during COM RPC corrupts Python 3.12's GIL
        state (0xc0000409). Mutate pure Python state & queue drops for the Tk mainloop.
        """
        _com_interfaces_ = [pythoncom.IID_IDropTarget]
        _public_methods_ = ['DragEnter', 'DragOver', 'DragLeave', 'Drop']

        def __init__(self, dock):
            self.dock = dock

        def DragEnter(self, data_obj, key_state, pt, effect):
            self.dock.is_revealed = True
            self.dock._need_topmost_reveal = True
            self.dock.last_leave_time = time.time()
            self.dock.is_dragging_item = True
            self.dock.mouse_inside_dock = True
            self.dock._drag_leave_ts = 0.0
            self.DragOver(key_state, pt, effect)
            return DROPEFFECT_COPY | DROPEFFECT_LINK

        def DragOver(self, key_state, pt, effect):
            try:
                cx = pt[0] - getattr(self.dock, "dock_x", 0)
                cy = pt[1] - getattr(self.dock, "dock_y", 0)
                now = time.time()
                self.dock.drag_cur_x = cx
                self.dock.drag_cur_y = cy
                self.dock.is_revealed = True
                self.dock.last_leave_time = now
                self.dock._last_drag_over_ts = now
                self.dock._drag_leave_ts = 0.0
                self.dock.is_dragging_item = True
                self.dock.mouse_inside_dock = True

                self.dock.drag_merge_mode = False
                self.dock.drag_target_idx = None

                rects = list(self.dock.item_rects)
                items = list(self.dock.items)
                hovered_item_idx = None
                for i, rect in enumerate(rects):
                    center_x = (rect[0] + rect[2]) / 2.0
                    if abs(cx - center_x) < (rect[2] - rect[0]) * 0.4:
                        if i < len(items) and items[i].get("type") in ("app", "group", "action", "running_win"):
                            self.dock.drag_merge_mode = True
                            self.dock.drag_target_idx = i
                            hovered_item_idx = i
                            break

                # Spring-Loaded Hover Tracking (Hover-to-Activate window / flyout)
                if hovered_item_idx is not None:
                    if getattr(self.dock, "_spring_hover_idx", None) != hovered_item_idx:
                        self.dock._spring_hover_idx = hovered_item_idx
                        self.dock._spring_hover_start = now
                        self.dock._spring_hover_triggered = False
                    elif not getattr(self.dock, "_spring_hover_triggered", False):
                        if (now - getattr(self.dock, "_spring_hover_start", now)) >= 0.42:
                            self.dock._spring_hover_triggered = True
                            self.dock._pending_spring_activate_idx = hovered_item_idx
                else:
                    self.dock._spring_hover_idx = None
                    self.dock._spring_hover_start = 0.0
                    self.dock._spring_hover_triggered = False

                if not self.dock.drag_merge_mode:
                    ins_idx = len(items)
                    for i, rect in enumerate(rects):
                        mid = (rect[0] + rect[2]) / 2.0
                        if cx < mid:
                            ins_idx = i
                            break
                    self.dock.drag_target_idx = ins_idx

                self.dock._dirty = True
            except Exception:
                pass
            return DROPEFFECT_COPY | DROPEFFECT_LINK

        def DragLeave(self):
            # Defer drag-end check to Tk mainloop so brief alpha-gap flickers don't cancel drop
            self.dock._drag_leave_ts = time.time()
            self.dock._spring_hover_idx = None
            self.dock._spring_hover_start = 0.0
            self.dock._spring_hover_triggered = False
            self.dock._spring_active_idx = None
            self.dock._dirty = True

        def Drop(self, data_obj, key_state, pt, effect):
            try:
                cx = pt[0] - getattr(self.dock, "dock_x", 0)
                paths = self._extract_paths(data_obj)
                self.dock.is_dragging_item = False
                self.dock.drag_target_idx = None
                self.dock.drag_merge_mode = False
                self.dock._drag_leave_ts = 0.0
                self.dock.last_leave_time = time.time()
                self.dock._spring_hover_idx = None
                self.dock._spring_hover_start = 0.0
                self.dock._spring_hover_triggered = False
                self.dock._spring_active_idx = None
                self.dock._dirty = True
                if paths:
                    self.dock._drop_queue.put((paths, cx))
            except Exception as e:
                print(f"[OLE Drop] Error: {e}")
            return DROPEFFECT_COPY

        def _extract_paths(self, data_obj):
            paths = []
            # 1. Standard CF_HDROP (Windows Explorer / Start Menu file drop)
            try:
                etc = (win32clipboard.CF_HDROP, None, pythoncom.DVASPECT_CONTENT, -1, pythoncom.TYMED_HGLOBAL)
                stg = data_obj.GetData(etc)
                raw = stg.data
                if isinstance(raw, (bytes, bytearray)):
                    pFiles, pt_x, pt_y, fNC, fWide = struct.unpack_from('IIIIi', raw, 0)
                    file_data = raw[pFiles:]
                    if fWide:
                        text = file_data.decode('utf-16le', errors='ignore')
                    else:
                        text = file_data.decode('ansi', errors='ignore')
                    paths = [p.strip() for p in text.split('\x00') if p.strip()]
                elif isinstance(raw, int):
                    count = shell32.DragQueryFileW(raw, 0xFFFFFFFF, None, 0)
                    buf = ctypes.create_unicode_buffer(1024)
                    for i in range(count):
                        shell32.DragQueryFileW(raw, i, buf, 1024)
                        if buf.value:
                            paths.append(buf.value)
                if paths:
                    return paths
            except Exception as e:
                pass

            # 2. CF_UNICODETEXT / String fallback
            try:
                etc = (win32clipboard.CF_UNICODETEXT, None, pythoncom.DVASPECT_CONTENT, -1, pythoncom.TYMED_HGLOBAL)
                stg = data_obj.GetData(etc)
                raw = stg.data
                if isinstance(raw, (bytes, bytearray)):
                    text = raw.decode('utf-16le', errors='ignore')
                else:
                    text = str(raw)
                for line in text.splitlines():
                    clean = line.strip().strip('"').strip("'")
                    if os.path.exists(clean) or clean.lower().startswith("http"):
                        paths.append(clean)
                if paths:
                    return paths
            except Exception:
                pass

            return paths

# Setup 64-bit ctypes prototypes for safe Win32 API calls
user32.SetWindowPos.argtypes = [
    wintypes.HWND, wintypes.HWND,
    ctypes.c_int, ctypes.c_int, ctypes.c_int, ctypes.c_int,
    wintypes.UINT
]
user32.SetWindowPos.restype = wintypes.BOOL
user32.FindWindowW.argtypes = [wintypes.LPCWSTR, wintypes.LPCWSTR]
user32.FindWindowW.restype = wintypes.HWND
user32.FindWindowExW.argtypes = [wintypes.HWND, wintypes.HWND, wintypes.LPCWSTR, wintypes.LPCWSTR]
user32.FindWindowExW.restype = wintypes.HWND
user32.GetWindow.argtypes = [wintypes.HWND, wintypes.UINT]
user32.GetWindow.restype = wintypes.HWND
user32.IsWindow.argtypes = [wintypes.HWND]
user32.IsWindow.restype = wintypes.BOOL
user32.IsIconic.argtypes = [wintypes.HWND]
user32.IsIconic.restype = wintypes.BOOL
user32.ShowWindow.argtypes = [wintypes.HWND, ctypes.c_int]
user32.ShowWindow.restype = wintypes.BOOL
user32.GetForegroundWindow.restype = wintypes.HWND
user32.IsWindowVisible.argtypes = [wintypes.HWND]
user32.IsWindowVisible.restype = wintypes.BOOL
user32.GetWindowThreadProcessId.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.DWORD)]
user32.GetWindowThreadProcessId.restype = wintypes.DWORD
user32.BringWindowToTop.argtypes = [wintypes.HWND]
user32.BringWindowToTop.restype = wintypes.BOOL
user32.SetForegroundWindow.argtypes = [wintypes.HWND]
user32.SetForegroundWindow.restype = wintypes.BOOL
user32.AttachThreadInput.argtypes = [wintypes.DWORD, wintypes.DWORD, wintypes.BOOL]
user32.AttachThreadInput.restype = wintypes.BOOL
user32.SwitchToThisWindow.argtypes = [wintypes.HWND, wintypes.BOOL]
user32.SwitchToThisWindow.restype = None
user32.PostMessageW.argtypes = [wintypes.HWND, wintypes.UINT, wintypes.WPARAM, wintypes.LPARAM]
user32.PostMessageW.restype = wintypes.BOOL
kernel32.GetCurrentThreadId.restype = wintypes.DWORD
kernel32.OpenProcess.argtypes = [wintypes.DWORD, wintypes.BOOL, wintypes.DWORD]
kernel32.OpenProcess.restype = wintypes.HANDLE
kernel32.CloseHandle.argtypes = [wintypes.HANDLE]
kernel32.CloseHandle.restype = wintypes.BOOL
kernel32.TerminateProcess.argtypes = [wintypes.HANDLE, wintypes.UINT]
kernel32.TerminateProcess.restype = wintypes.BOOL
kernel32.GetCurrentProcess.restype = wintypes.HANDLE
kernel32.SetProcessWorkingSetSize.argtypes = [wintypes.HANDLE, ctypes.c_size_t, ctypes.c_size_t]
kernel32.SetProcessWorkingSetSize.restype = wintypes.BOOL


class _PROCESS_MEMORY_COUNTERS_EX(ctypes.Structure):
    _fields_ = [
        ("cb", wintypes.DWORD), ("PageFaultCount", wintypes.DWORD),
        ("PeakWorkingSetSize", ctypes.c_size_t), ("WorkingSetSize", ctypes.c_size_t),
        ("QuotaPeakPagedPoolUsage", ctypes.c_size_t), ("QuotaPagedPoolUsage", ctypes.c_size_t),
        ("QuotaPeakNonPagedPoolUsage", ctypes.c_size_t), ("QuotaNonPagedPoolUsage", ctypes.c_size_t),
        ("PagefileUsage", ctypes.c_size_t), ("PeakPagefileUsage", ctypes.c_size_t),
        ("PrivateUsage", ctypes.c_size_t),
    ]


try:
    kernel32.K32GetProcessMemoryInfo.argtypes = [wintypes.HANDLE, ctypes.POINTER(_PROCESS_MEMORY_COUNTERS_EX), wintypes.DWORD]
    kernel32.K32GetProcessMemoryInfo.restype = wintypes.BOOL
except Exception:
    pass


def _process_memory_mb():
    """Returns (private_mb, working_set_mb, peak_working_set_mb) for the current process."""
    try:
        c = _PROCESS_MEMORY_COUNTERS_EX()
        c.cb = ctypes.sizeof(c)
        if kernel32.K32GetProcessMemoryInfo(kernel32.GetCurrentProcess(), ctypes.byref(c), c.cb):
            return (round(c.PrivateUsage / 1048576, 1), round(c.WorkingSetSize / 1048576, 1), round(c.PeakWorkingSetSize / 1048576, 1))
    except Exception:
        pass
    return (0.0, 0.0, 0.0)

shell32.DragQueryFileW.argtypes = [ctypes.c_void_p, wintypes.UINT, wintypes.LPWSTR, wintypes.UINT]
shell32.DragQueryFileW.restype = wintypes.UINT
shell32.DragAcceptFiles.argtypes = [wintypes.HWND, wintypes.BOOL]
shell32.DragAcceptFiles.restype = None
shell32.DragQueryPoint.argtypes = [ctypes.c_void_p, ctypes.POINTER(wintypes.POINT)]
shell32.DragQueryPoint.restype = wintypes.BOOL
shell32.DragFinish.argtypes = [ctypes.c_void_p]
shell32.DragFinish.restype = None
try:
    user32.ChangeWindowMessageFilterEx.argtypes = [wintypes.HWND, wintypes.UINT, wintypes.DWORD, ctypes.c_void_p]
    user32.ChangeWindowMessageFilterEx.restype = wintypes.BOOL
except Exception:
    pass

comctl32.DefSubclassProc.argtypes = [wintypes.HWND, wintypes.UINT, wintypes.WPARAM, wintypes.LPARAM]
comctl32.DefSubclassProc.restype = ctypes.c_longlong
comctl32.SetWindowSubclass.argtypes = [wintypes.HWND, SUBCLASSPROC, ctypes.c_size_t, ctypes.c_size_t]
comctl32.SetWindowSubclass.restype = wintypes.BOOL
comctl32.RemoveWindowSubclass.argtypes = [wintypes.HWND, SUBCLASSPROC, ctypes.c_size_t]
comctl32.RemoveWindowSubclass.restype = wintypes.BOOL

class DockWindow:
    def __init__(self, config_manager, on_open_settings=None):
        self.config_mgr = config_manager
        self.on_open_settings = on_open_settings

        self.root = tk.Tk()
        self.root.title("Alioth Dockbar")
        self.root.overrideredirect(True)
        self.root.attributes("-toolwindow", True)
        self.transparent_key = "#010203"
        self.root.config(bg=self.transparent_key)

        # Make layered toolwindow (true per-pixel alpha + never appears in taskbar or Alt+Tab)
        self.root.update_idletasks()
        self.hwnd = int(self.root.wm_frame(), 16) if self.root.wm_frame() else self.root.winfo_id()
        self._set_tool_window()

        # Canvas
        self.canvas = tk.Canvas(
            self.root,
            bg=self.transparent_key,
            highlightthickness=0,
            bd=0
        )
        self.canvas.pack(fill=tk.BOTH, expand=True)

        # State
        self.items = []
        self.icon_cache = {}          # item_id -> PIL.Image (128x128)
        self._scaled_icon_cache = OrderedDict()
        self._pill_cache = OrderedDict()
        self._pill_9slice_cache = OrderedDict()
        self._wave_layout_cache = None
        self.current_sizes = []       # Animated item sizes
        self.target_sizes = []        # Target item sizes
        self.item_rects = []          # Bounding boxes [(x1, y1, x2, y2), ...]
        self.hovered_index = None
        self.mouse_inside_dock = False
        self.mouse_canvas_pos = (-1, -1)
        self._wave_cursor_x = None
        self._wave_hover_blend = 0.0
        self._pill_hover_blend = 0.0
        self._disp_to_pinned = []
        self.drag_target_pin_idx = None
        self._toast_text = ""
        self._toast_until = 0.0
        self.current_photo = None     # Fallback PhotoImage reference
        self._has_rendered = False
        self._dirty = True
        self._last_hover_rendered = None
        self._last_anim_time = time.perf_counter()
        self._font_cache = OrderedDict()

        # Crash-safe OLE drag-drop queue & deferred flags
        self._drop_queue = queue.SimpleQueue()
        self._need_topmost_reveal = False
        self._drag_leave_ts = 0.0
        self._last_drag_over_ts = 0.0

        # Auto-hide / Edge reveal state
        self.is_revealed = True
        self.last_leave_time = time.time()
        self._widget_lift_cb = None
        self._widget_state_cb = None
        self._widget_trim_cb = None
        self._hwnd_meta_cache = {}
        self._widgets_lifted = False
        self._widget_leave_time = 0.0
        self.edge_check_job = None
        self.anim_job = None
        self.user_wants_exit = False

        # Flyout, Group hover & Live Window Preview state
        self.active_flyout = None
        self._hover_group_timer = None
        self._hover_group_idx = None
        self.flyout_leave_time = 0
        self.active_preview = None
        self._hover_preview_timer = None
        self._hover_preview_idx = None
        self.preview_leave_time = 0

        # Drag item within dock (reorder / group) & long-click guard
        self.press_x = 0
        self.press_y = 0
        self.press_time = 0.0
        self.pressed_idx = None
        self.is_dragging_item = False
        self.drag_target_idx = None
        self.drag_merge_mode = False

        # Drag and drop subclass proc reference to prevent GC
        self._subclass_proc_ref = None

        # Effects and Indicators
        self.bouncing_items = {}       # item_id -> (first frame time, effect)
        self.running_exes = set()      # set of running non-shell executable basenames
        self.running_windows = []      # list of (exe_base, title_lower, cls_lower)
        self._last_running_sig = ()
        self.pinned_items = []
        self.dynamic_open_items = []
        self._dynamic_icon_cache = OrderedDict()
        self._last_dynamic_sig = ()
        self._pwa_name_cache = {}
        self.active_launcher = None
        self._hover_launcher_timer = None
        self._hover_launcher_idx = None
        self._launcher_owner_id = None
        self.launcher_leave_time = 0
        self.active_spotlight = None
        self.active_launchpad = None
        self._bat_cache = None
        self._bat_cache_ts = 0.0
        self._bat_icon_cache = None
        self._last_bat_draw_ts = 0.0
        self._clock_icon_cache = None
        self._last_clock_tick = ""
        self.media_capsule = None

        # Click-outside immediate autohide & Show Desktop Z-order tracking
        self._prev_btn_down = False
        self._btn_down_pt = (0, 0)
        self._prev_fg_hwnd = 0
        self._desktop_hwnd = 0
        self._was_on_desktop = False

        # Setup Drag and Drop
        self._setup_drag_and_drop()

        # Bind events
        self.canvas.bind("<Motion>", self._on_mouse_move)
        self.canvas.bind("<Enter>", self._on_mouse_enter)
        self.canvas.bind("<Leave>", self._on_mouse_leave)
        self.canvas.bind("<Button-1>", self._on_button_press)
        self.canvas.bind("<B1-Motion>", self._on_button_drag)
        self.canvas.bind("<ButtonRelease-1>", self._on_button_release)
        self.canvas.bind("<Button-2>", self._on_middle_click)
        self.canvas.bind("<Button-3>", self._on_right_click)

        # Initial load
        self.reload_items()
        self.update_geometry()
        if self.media_capsule:
            try:
                self.media_capsule.sync_visibility()
            except Exception:
                pass

        # Start loops
        self._start_animation_loop()
        self._start_edge_sensor_loop()
        self._scan_job = self.root.after(350, self._scan_running_apps)
        self._idle_trim_job = self.root.after(4500, lambda: self._idle_memory_trim(force=True))

    def _warm_launcher_bg(self):
        try:
            import app_launcher
            app_launcher.warm_launcher_cache()
        except Exception:
            pass

    def _add_app_from_launcher(self, app):
        if not app:
            return
        new_item = {
            "type": "app",
            "name": (app.get("name") or "App").strip(),
            "target": (app.get("target") or "").strip(),
            "args": (app.get("args") or "").strip(),
            "icon_path": "",
        }
        if not new_item["target"]:
            return
        self.config_mgr.add_item(new_item)
        self.reload_items()
        self.update_geometry()
        self._render_composite_dock()
        self._show_toast(f"Agregado al Dock: {new_item['name']}")

    def _get_dock_groups(self):
        return [it for it in self.pinned_items if it.get("type") == "group"]

    def _add_app_from_launcher_to_group(self, app, group_id=None, new_group_name=None):
        if not app:
            return
        new_child = {
            "id": str(uuid.uuid4()),
            "type": "app",
            "name": (app.get("name") or "App").strip(),
            "target": (app.get("target") or "").strip(),
            "args": (app.get("args") or "").strip(),
            "icon_path": "",
            "run_as_admin": False,
        }
        if not new_child["target"]:
            return
        if new_group_name:
            self.config_mgr.create_group(name=new_group_name, items_list=[new_child])
            msg = f"Carpeta '{new_group_name}' creada"
        elif group_id:
            self.config_mgr.add_child_to_group(group_id, new_child)
            grp_nm = next((g.get("name", "Carpeta") for g in self.pinned_items if g.get("id") == group_id), "Carpeta")
            msg = f"Añadido a '{grp_nm}'"
        else:
            return
        self.reload_items()
        self.update_geometry()
        self._render_composite_dock()
        self._show_toast(msg)

    def _show_toast(self, text, duration=1.8):
        self._toast_text = (text or "").strip()
        self._toast_until = time.monotonic() + max(0.6, float(duration)) if self._toast_text else 0.0
        self._dirty = True

    @staticmethod
    def _is_browser_pwa_window(w):
        """Returns True if w is a standalone Chrome/Edge/Brave PWA or App-mode window (not a normal browser window)."""
        aum = (w.get("aumid_l") or "").strip()
        cls_l = w.get("cls_l", "")
        title_l = w.get("title_l", "")
        if title_l.startswith("configuración - alioth dockbar"):
            return False
        if "_crx_" in aum or aum.startswith(("apps.", "chrome._crx_", "msedge._crx_", "microsoft.msedge._crx_")):
            return True
        if cls_l.startswith("chrome_widgetwin") and w.get("exe_base") in ("chrome.exe", "msedge.exe", "brave.exe"):
            browser_suffixes = (" - google chrome", " - microsoft edge", " - microsoft\u200b edge", " - brave", " - chromium")
            if not any(title_l.endswith(sfx) for sfx in browser_suffixes):
                return True
        return False

    def _collect_open_windows(self, include_dynamic=True):
        """Enumerates visible non-cloaked top-level app windows (including PWAs, UWP apps, and folder apps) via pure Win32."""
        running = set()
        win_records = []
        open_windows = []
        my_pid = os.getpid()
        show_open = include_dynamic and bool(self.config_mgr.get("general", "show_open_windows", False))
        dwmapi = ctypes.windll.dwmapi

        ignore_classes = {
            "Progman", "WorkerW", "Shell_TrayWnd", "Shell_SecondaryTrayWnd",
            "Windows.UI.Core.CoreWindow", "TaskListThumbnailWnd", "NotifyIconOverflowWindow",
            "TopLevelWindowForOverflowXamlIsland", "Xaml_WindowedPopupClass",
            "ForegroundStaging", "EdgeUiInputTopWndClass", "MultitaskingViewFrame"
        }
        ignore_exes = {
            "searchhost.exe", "startmenuexperiencehost.exe", "shellexperiencehost.exe",
            "textinputhost.exe", "lockapp.exe", "explorer.exe"
        }
        live_hwnds = set()

        def enum_proc(hwnd, lParam):
            if not user32.IsWindowVisible(hwnd) or hwnd == self.hwnd:
                return True
            title_len = user32.GetWindowTextLengthW(hwnd)
            if title_len <= 0:
                return True
            ex_style = user32.GetWindowLongW(hwnd, GWL_EXSTYLE)
            if ex_style & WS_EX_TOOLWINDOW:
                return True
            cls_buf = ctypes.create_unicode_buffer(64)
            user32.GetClassNameW(hwnd, cls_buf, 64)
            cls_name = cls_buf.value
            if cls_name in ignore_classes:
                return True
            # Skip owned popup/tool dialogs unless explicitly marked WS_EX_APPWINDOW
            if user32.GetWindow(hwnd, 4) and not (ex_style & 0x00040000):
                return True
            cloaked = ctypes.c_int(0)
            try:
                dwmapi.DwmGetWindowAttribute(hwnd, 14, ctypes.byref(cloaked), ctypes.sizeof(cloaked))
                if cloaked.value:
                    return True
            except Exception:
                pass

            pid = wintypes.DWORD()
            user32.GetWindowThreadProcessId(hwnd, ctypes.byref(pid))
            pid_val = int(pid.value or 0)
            if not pid_val or pid_val == my_pid:
                return True

            hwnd_i = int(hwnd)
            live_hwnds.add(hwnd_i)
            cached = self._hwnd_meta_cache.get(hwnd_i)
            if cached is not None and cached[0] == pid_val and cached[1] == cls_name:
                exe_path, exe_base, cls_l, aumid_raw, aumid_l = cached[2:]
            else:
                exe_path = ""
                hProc = kernel32.OpenProcess(0x1000, False, pid_val)
                if hProc:
                    try:
                        buf = ctypes.create_unicode_buffer(1024)
                        size = wintypes.DWORD(1024)
                        if kernel32.QueryFullProcessImageNameW(hProc, 0, buf, ctypes.byref(size)):
                            exe_path = buf.value
                    finally:
                        kernel32.CloseHandle(hProc)

                if not exe_path:
                    return True

                exe_base = os.path.basename(exe_path).lower()
                cls_l = cls_name.lower()
                aumid_raw = ""
                if cls_l.startswith("chrome_widgetwin") or exe_base in (
                    "chrome.exe", "msedge.exe", "brave.exe", "applicationframehost.exe",
                    "whatsapp.root.exe", "whatsapp.exe", "ms-teams.exe", "claude.exe", "codex.exe", "electron.exe"
                ):
                    aumid_raw = _get_window_aumid(hwnd)
                aumid_l = aumid_raw.lower()
                self._hwnd_meta_cache[hwnd_i] = (pid_val, cls_name, exe_path, exe_base, cls_l, aumid_raw, aumid_l)

            tbuf = ctypes.create_unicode_buffer(title_len + 1)
            user32.GetWindowTextW(hwnd, tbuf, title_len + 1)
            title = tbuf.value.strip()
            if title.startswith("Configuración - Alioth Dockbar"):
                return True

            # Enumerate inactive/active Windows 11 File Explorer tabs (capped at 20)
            tabs_l = []
            if exe_base == "explorer.exe" and cls_name == "CabinetWClass":
                child = 0
                for _ in range(20):
                    child = user32.FindWindowExW(hwnd, child, "ShellTabWindowClass", None)
                    if not child:
                        break
                    clen = user32.GetWindowTextLengthW(child)
                    if clen > 0:
                        cb = ctypes.create_unicode_buffer(clen + 1)
                        user32.GetWindowTextW(child, cb, clen + 1)
                        ctitle = cb.value.strip().lower()
                        if ctitle:
                            tabs_l.append(ctitle)

            win_records.append({
                "hwnd": hwnd_i,
                "pid": pid_val,
                "exe_base": exe_base,
                "exe_path": exe_path,
                "title": title or os.path.splitext(exe_base)[0],
                "title_l": title.lower(),
                "cls_l": cls_l,
                "aumid": aumid_raw,
                "aumid_l": aumid_l,
                "iconic": bool(user32.IsIconic(hwnd)),
                "tabs_l": tabs_l,
            })

            if exe_base not in ("explorer.exe", "applicationframehost.exe", "chrome_proxy.exe", "msedge_proxy.exe"):
                running.add(exe_base)
            return True

        WNDENUMPROC = ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)
        user32.EnumWindows(WNDENUMPROC(enum_proc), 0)
        for stale_hw in [k for k in self._hwnd_meta_cache if k not in live_hwnds]:
            del self._hwnd_meta_cache[stale_hw]

        if show_open and win_records:
            # Exclude ONLY windows already represented directly as top-level icons on the main dockbar
            # (apps inside folders and unpinned PWAs ARE shown in the open-apps section!)
            prev_wins = self.running_windows
            self.running_windows = win_records
            top_pinned_hwnds = set()
            folder_child_by_hwnd = {}
            try:
                for pit in self.pinned_items:
                    ptype = pit.get("type")
                    if ptype == "app":
                        mw, _ = self.get_matching_windows(pit)
                        for w in mw:
                            top_pinned_hwnds.add(w["hwnd"])
                    elif ptype == "group":
                        for sub in pit.get("items", pit.get("children", [])):
                            mw, _ = self.get_matching_windows(sub)
                            for w in mw:
                                folder_child_by_hwnd.setdefault(w["hwnd"], sub)
            finally:
                self.running_windows = prev_wins

            seen_keys = set()
            browser_suffixes = (" - Google Chrome", " - Microsoft Edge", " - Microsoft\u200b Edge", " - Brave", " - Chromium")
            for w in win_records:
                if len(open_windows) >= 14:
                    break
                if w["hwnd"] in top_pinned_hwnds:
                    continue
                exe_b = w["exe_base"]
                is_explorer_folder = (exe_b == "explorer.exe" and w["cls_l"] == "cabinetwclass")
                if exe_b in ignore_exes and not is_explorer_folder:
                    continue
                is_pwa = self._is_browser_pwa_window(w)
                if exe_b == "applicationframehost.exe" and not w["aumid_l"] and not w["title"]:
                    continue

                matched_sub = folder_child_by_hwnd.get(w["hwnd"])
                if matched_sub and matched_sub.get("id"):
                    dyn_key = f"sub:{matched_sub['id']}"
                elif is_explorer_folder:
                    dyn_key = f"folder:{w['hwnd']}"
                elif is_pwa or exe_b == "applicationframehost.exe":
                    dyn_key = f"pwa:{w['aumid_l'] or w['title_l']}"
                else:
                    dyn_key = f"exe:{w['exe_path'].lower()}"

                if dyn_key in seen_keys:
                    continue
                seen_keys.add(dyn_key)

                if matched_sub and matched_sub.get("name"):
                    short_name = matched_sub["name"]
                    pref_icon = matched_sub.get("icon_path", "")
                else:
                    pref_icon = ""
                    disp_title = w["title"] or os.path.splitext(os.path.basename(w["exe_path"]))[0]
                    if is_explorer_folder:
                        for esfx in (" - Explorador de archivos", " - File Explorer", " y 1 pestaña más - Explorador de archivos"):
                            if disp_title.endswith(esfx) and len(disp_title) > len(esfx):
                                disp_title = disp_title[:-len(esfx)].strip()
                        if " - Explorador de archivos" in disp_title:
                            disp_title = disp_title.split(" - Explorador de archivos")[0].strip()
                        elif " - File Explorer" in disp_title:
                            disp_title = disp_title.split(" - File Explorer")[0].strip()
                    else:
                        for sfx in browser_suffixes:
                            if disp_title.endswith(sfx) and len(disp_title) > len(sfx):
                                disp_title = disp_title[:-len(sfx)].strip()
                        if not is_pwa and " - " in disp_title and exe_b not in ("whatsapp.root.exe", "whatsapp.exe"):
                            tail = disp_title.split(" - ")[-1].strip()
                            if len(tail) >= 3:
                                disp_title = tail
                    short_name = (disp_title[:25] + "…") if len(disp_title) > 27 else disp_title
                open_windows.append((w["hwnd"], w["exe_path"], short_name, w.get("aumid", ""), dyn_key, pref_icon))

        return running, win_records, open_windows

    def _refresh_open_windows_now(self):
        try:
            running, win_records, _ = self._collect_open_windows(include_dynamic=False)
            self.running_exes = running
            self.running_windows = win_records
            self._indicator_states = None
        except Exception:
            pass

    def _scan_running_apps(self):
        if getattr(self, "_scan_job", None):
            self.root.after_cancel(self._scan_job)
            self._scan_job = None
        try:
            if hasattr(self.root, "winfo_exists") and self.root.winfo_exists():
                m = get_screen_metrics(self.root)
                cur_sig = (max(self.root.winfo_screenwidth(), m["screen_w"]), max(self.root.winfo_screenheight(), m["screen_h"]), m["dpi"])
                if getattr(self, "_last_screen_sig", None) not in (None, cur_sig):
                    self.update_geometry()
                    if self.active_flyout and self.active_flyout.window and self.active_flyout.window.winfo_exists():
                        self.active_flyout.refresh_style()
                self._last_screen_sig = cur_sig
            show_open = bool(self.config_mgr.get("general", "show_open_windows", False))
            running, win_records, open_windows = self._collect_open_windows()
            self.running_exes = running
            self.running_windows = win_records
            self._indicator_states = None
            if not show_open:
                open_windows = []

            new_sig = tuple((dkey, name, pic) for _, _, name, _, dkey, pic in open_windows) if show_open else ()
            if new_sig != self._last_dynamic_sig:
                self._last_dynamic_sig = new_sig
                dyn_list = []
                for hwnd, exe_path, name, aumid_raw, dyn_key, pref_icon in open_windows:
                    dyn_id = f"dyn_{abs(hash(dyn_key)) & 0xFFFFFF:x}"
                    it = {
                        "id": dyn_id,
                        "type": "running_win",
                        "name": name,
                        "target": exe_path,
                        "aumid": aumid_raw,
                        "dyn_key": dyn_key,
                        "icon_path": pref_icon,
                        "hwnd": hwnd,
                        "is_dynamic": True,
                    }
                    cache_lookup = f"{dyn_key}|{pref_icon}"
                    cached_ic = self._dynamic_icon_cache.get(cache_lookup)
                    if cached_ic is None:
                        while len(self._dynamic_icon_cache) >= 32:
                            self._dynamic_icon_cache.popitem(last=False)
                        ic_sz = self._optimal_icon_cache_size()
                        if pref_icon and os.path.exists(pref_icon):
                            cached_ic = icon_extractor.get_or_create_icon(it, size=ic_sz)
                        else:
                            cached_ic = icon_extractor.get_window_icon(
                                hwnd, exe_path=exe_path, aumid=aumid_raw, name=name, size=ic_sz
                            )
                        self._dynamic_icon_cache[cache_lookup] = cached_ic
                    else:
                        self._dynamic_icon_cache.move_to_end(cache_lookup)
                    self.icon_cache[dyn_id] = self._apply_item_icon_sizing(cached_ic, it)
                    dyn_list.append(it)
                active_ids = {it.get('id') for it in self.pinned_items} | {it['id'] for it in dyn_list}
                for key in list(self.icon_cache):
                    if key not in active_ids:
                        del self.icon_cache[key]
                for key in list(self._scaled_icon_cache):
                    if key[0] not in active_ids:
                        del self._scaled_icon_cache[key]
                active_keys = {f"{key}|{icon}" for _, _, _, _, key, icon in open_windows}
                for key in list(self._dynamic_icon_cache):
                    if key not in active_keys:
                        del self._dynamic_icon_cache[key]
                self.dynamic_open_items = dyn_list
                self._rebuild_display_items()
                self.update_geometry()
            elif show_open:
                # Refresh live HWND handles even when same open items remain active
                hwnd_map = {dkey: hw for hw, _, _, _, dkey, _ in open_windows}
                for d_it in self.dynamic_open_items:
                    hw = hwnd_map.get(d_it.get("dyn_key", ""))
                    if hw:
                        d_it["hwnd"] = hw
            dots = self._running_indicators() if self.config_mgr.get("appearance", "show_running_indicators", True) else ()
            if dots != self._last_running_sig:
                self._last_running_sig = dots
                self._dirty = True
        except Exception:
            pass
        if not getattr(self, "user_wants_exit", False):
            self._scan_job = self.root.after(1500, self._scan_running_apps)

    def _get_pwa_manifest_tokens(self, target, args):
        """Extracts original PWA title tokens from Chrome/Edge Web Applications\\_crx_<id>\\*.ico."""
        key = ((target or "").lower(), (args or "").lower())
        if not hasattr(self, "_pwa_name_cache"):
            self._pwa_name_cache = {}
        cached = self._pwa_name_cache.get(key)
        if cached is not None:
            return cached
        tokens = []
        try:
            _ico_path, stem = icon_extractor.find_browser_pwa_ico(target, args)
            stem_l = (stem or "").strip().lower()
            if len(stem_l) >= 3:
                tokens.append(stem_l)
                for sep in (" · ", " - ", " | "):
                    if sep in stem_l:
                        for part in stem_l.split(sep):
                            part = part.strip()
                            if len(part) >= 3 and part not in tokens:
                                tokens.append(part)
        except Exception:
            pass
        self._pwa_name_cache[key] = tokens
        return tokens

    def get_matching_windows(self, it):
        """
        Returns (matched_window_dicts, can_kill) for an app, folder, script, group, or running_win.
        can_kill is True whenever at least one open window matches; terminate_item_processes safely
        isolates shared-process hosts (PWAs, Explorer, multi-workbook Office) so only that window ends.
        """
        wins = getattr(self, "running_windows", ())
        it_type = it.get("type", "app")

        if it_type == "running_win":
            hwnd_it = it.get("hwnd")
            aumid_it = (it.get("aumid") or "").strip().lower()
            if aumid_it:
                matches = [w for w in wins if w.get("aumid_l") == aumid_it]
                if not matches and hwnd_it:
                    matches = [w for w in wins if w["hwnd"] == hwnd_it]
            else:
                matches = [w for w in wins if w["hwnd"] == hwnd_it]
                if not matches:
                    t_exe = os.path.basename((it.get("target") or "").strip()).lower()
                    if t_exe and t_exe != "explorer.exe":
                        matches = [w for w in wins if w["exe_base"] == t_exe and not self._is_browser_pwa_window(w)]
            return matches, bool(matches)

        if it_type == "group":
            seen = set()
            matches = []
            for sub in it.get("items", it.get("children", [])):
                swins, _ = self.get_matching_windows(sub)
                for w in swins:
                    if w["hwnd"] not in seen:
                        seen.add(w["hwnd"])
                        matches.append(w)
            return matches, bool(matches)

        if it_type != "app":
            return [], False

        target = (it.get("target") or "").strip()
        target_exe = os.path.basename(target).lower()
        target_ext = os.path.splitext(target_exe)[1]
        args_l = (it.get("args") or "").lower()
        name_raw = (it.get("name") or "").strip().lower()
        clean_name = re.sub(r"\s*\([^)]*\)\s*", " ", name_raw).strip()

        is_shell_app = "shell:appsfolder\\" in args_l
        is_browser_proxy = (
            target_exe in ("chrome_proxy.exe", "msedge_proxy.exe")
            or "--app-id=" in args_l
            or "--app=" in args_l
        )

        # Case A: Pinned filesystem folder (matches File Explorer CabinetWClass title or Windows 11 tab title)
        is_folder_path = (
            target
            and target_exe != "explorer.exe"
            and not is_shell_app
            and not target.lower().startswith(("http://", "https://", "shell:"))
            and not args_l
            and ((target_ext == "" and ("\\" in target or "/" in target)) or os.path.isdir(target))
        )
        if is_folder_path:
            folder_base = os.path.basename(os.path.normpath(target)).lower()
            if not folder_base:
                return [], False
            matches = []
            for w in wins:
                if w["exe_base"] == "explorer.exe" and w["cls_l"] == "cabinetwclass":
                    t = w["title_l"]
                    candidates = [t] + w.get("tabs_l", [])
                    if any(
                        c == folder_base
                        or c.startswith(folder_base + " - ")
                        or c.endswith("\\" + folder_base)
                        for c in candidates
                    ):
                        matches.append(w)
            return matches, bool(matches)

        # Case B: UWP / Store / Shell:AppsFolder or standalone Edge/Chrome PWA proxy
        if is_shell_app or is_browser_proxy:
            m_app_id = re.search(r"--app-id=([^\s\"']+)", args_l)
            if m_app_id:
                app_id = m_app_id.group(1).strip()
                if app_id:
                    m = [w for w in wins if app_id in w.get("aumid_l", "")]
                    if m:
                        return m, True

            if is_shell_app:
                m_aumid = re.search(r"shell:appsfolder\\([^\"]+)", args_l)
                if m_aumid:
                    expected_aumid = m_aumid.group(1).strip()
                    pkg_prefix = expected_aumid.split("!", 1)[0] if "!" in expected_aumid else expected_aumid
                    m = [
                        w for w in wins
                        if w.get("aumid_l", "") == expected_aumid
                        or (pkg_prefix and len(pkg_prefix) >= 6 and pkg_prefix in w.get("aumid_l", ""))
                    ]
                    if m:
                        return m, True

            if "whatsapp" in args_l:
                m = [
                    w for w in wins
                    if w["exe_base"] in ("whatsapp.exe", "whatsapp.root.exe")
                    or (w["exe_base"] == "applicationframehost.exe" and "whatsapp" in w["title_l"])
                ]
                return m, bool(m)
            if "msteams" in args_l:
                m = [
                    w for w in wins
                    if w["exe_base"] in ("ms-teams.exe", "teams.exe")
                    or (w["exe_base"] == "applicationframehost.exe" and "teams" in w["title_l"])
                ]
                return m, bool(m)
            if "anthropicclaude" in args_l:
                m = [
                    w for w in wins
                    if w["exe_base"] == "claude.exe"
                    or (w["exe_base"] in ("claude.exe", "electron.exe", "applicationframehost.exe") and "claude" in w["title_l"])
                ]
                return m, bool(m)
            if "openai.codex" in args_l:
                m = [
                    w for w in wins
                    if w["exe_base"] == "codex.exe"
                    or (w["exe_base"] in ("codex.exe", "electron.exe", "applicationframehost.exe") and "codex" in w["title_l"])
                ]
                return m, bool(m)

            browser_tab_suffixes = (" - google chrome", " - microsoft edge", " - microsoft\u200b edge", " - chromium")
            tokens = []
            for tok in self._get_pwa_manifest_tokens(target, it.get("args") or ""):
                if tok not in tokens:
                    tokens.append(tok)
            if len(clean_name) >= 3 and clean_name not in tokens:
                tokens.append(clean_name)
                for sep in (" - ", " · ", " | "):
                    if sep in clean_name:
                        for part in clean_name.split(sep):
                            part = part.strip()
                            if len(part) >= 4 and part not in tokens:
                                tokens.append(part)
            for domain_kw in ("chatgpt", "powerapps", "keep.google", "claude", "gemini"):
                if domain_kw in args_l and domain_kw not in tokens:
                    tokens.append(domain_kw)
            if not tokens:
                return [], False

            m = []
            for w in wins:
                aum = w.get("aumid_l", "")
                is_standalone_pwa = (
                    aum.startswith(("chrome._crx_", "msedge._crx_"))
                    or (w["cls_l"].startswith("chrome_widgetwin") and not any(w["title_l"].endswith(sfx) for sfx in browser_tab_suffixes))
                    or w["exe_base"] == "applicationframehost.exe"
                )
                if is_standalone_pwa and any(tok in w["title_l"] for tok in tokens):
                    m.append(w)
            return m, bool(m)

        # Case C: Plain File Explorer shortcut
        if target_exe == "explorer.exe":
            m = [w for w in wins if w["exe_base"] == "explorer.exe" and w["cls_l"] == "cabinetwclass"]
            return m, bool(m)

        # Case D: Scripts (.bat, .cmd, .ps1, .vbs)
        if target_ext in (".bat", ".cmd", ".ps1", ".vbs"):
            stem = os.path.splitext(target_exe)[0]
            parent_dir = os.path.basename(os.path.dirname(target)).lower()
            kws = []
            if stem not in ("iniciar", "start", "run", "main", "launch") and len(stem) >= 4:
                kws.append(stem)
            if len(clean_name) >= 4 and clean_name not in kws:
                kws.append(clean_name)
            if parent_dir and len(parent_dir) >= 4 and parent_dir not in kws:
                kws.append(parent_dir)
            script_hosts = ("cmd.exe", "powershell.exe", "pwsh.exe", "windowsterminal.exe", "conhost.exe", "python.exe", "pythonw.exe")
            m = [w for w in wins if w["exe_base"] in script_hosts and any(k in w["title_l"] for k in kws)]
            return m, bool(m)

        # Case E: Documents (.xlsm, .xlsx, .docx, .pdf, etc.)
        if target_ext in (".xlsm", ".xlsx", ".xls", ".docx", ".doc", ".pptx", ".ppt", ".pdf", ".txt", ".csv"):
            doc_stem = os.path.splitext(target_exe)[0]
            if len(doc_stem) < 4:
                return [], False
            m = [w for w in wins if doc_stem in w["title_l"]]
            return m, bool(m)

        # Case F: Standard desktop executable (exclude standalone PWAs when matching plain browser .exe)
        if not target_exe:
            return [], False
        if target_exe in ("chrome.exe", "msedge.exe", "brave.exe"):
            m = [w for w in wins if w["exe_base"] == target_exe and not self._is_browser_pwa_window(w)]
        else:
            m = [w for w in wins if w["exe_base"] == target_exe]
        return m, bool(m)

    def _is_item_running(self, it):
        """Accurately determines whether a dock item is open."""
        matches, _ = self.get_matching_windows(it)
        return bool(matches)

    def _running_indicators(self):
        if getattr(self, "_indicator_states", None) is None:
            self._indicator_states = tuple(self._is_item_running(it) for it in self.items)
        return self._indicator_states

    def _display_idx_to_pinned_idx(self, disp_idx):
        if disp_idx is None or not (0 <= disp_idx < len(self._disp_to_pinned)):
            return None
        return self._disp_to_pinned[disp_idx]

    def _display_insert_to_pinned_idx(self, disp_idx):
        if disp_idx is None:
            return len(self.pinned_items)
        if disp_idx >= len(self._disp_to_pinned):
            return len(self.pinned_items)
        if disp_idx <= 0:
            return 0
        for d in range(disp_idx, len(self._disp_to_pinned)):
            p = self._disp_to_pinned[d]
            if p is not None:
                return p
        return len(self.pinned_items)

    def _set_open_windows_position(self, pos_val):
        val = (pos_val or "right").strip().lower()
        if val not in ("left", "center", "right"):
            val = "right"
        self.config_mgr.set("general", "open_windows_position", val)
        self._rebuild_display_items()
        self.update_geometry()
        self._render_composite_dock()

    def _toggle_show_open_windows(self):
        cur = bool(self.config_mgr.get("general", "show_open_windows", False))
        self.config_mgr.set("general", "show_open_windows", not cur)
        self.live_update()

    def _rebuild_display_items(self):
        base_size = float(self.config_mgr.get("appearance", "base_icon_size", 48))
        prev_sz_by_id = {
            it.get("id"): float(sz)
            for it, sz in zip(self.items, self.current_sizes)
            if it.get("id")
        }

        pinned = list(self.pinned_items)
        combined = []
        disp_to_pinned = []
        show_open = bool(self.config_mgr.get("general", "show_open_windows", False))

        if show_open and self.dynamic_open_items:
            dyn_items = list(self.dynamic_open_items)
            ow_pos = (self.config_mgr.get("general", "open_windows_position", "right") or "right").strip().lower()
            if ow_pos not in ("left", "center", "right"):
                ow_pos = "right"

            def _emit_dyn_sep(sep_id):
                combined.append({"id": sep_id, "type": "separator", "is_dynamic": True})
                disp_to_pinned.append(None)

            def _emit_pinned_slice(start_i, end_i):
                for p_i in range(start_i, end_i):
                    combined.append(pinned[p_i])
                    disp_to_pinned.append(p_i)

            def _emit_dyn():
                for d_it in dyn_items:
                    combined.append(d_it)
                    disp_to_pinned.append(None)

            if ow_pos == "left":
                _emit_dyn()
                if pinned and pinned[0].get("type") != "separator":
                    _emit_dyn_sep("__dyn_sep_r__")
                _emit_pinned_slice(0, len(pinned))
            elif ow_pos == "center" and pinned:
                mid = (len(pinned) + 1) // 2
                _emit_pinned_slice(0, mid)
                if mid > 0 and pinned[mid - 1].get("type") != "separator":
                    _emit_dyn_sep("__dyn_sep_l__")
                _emit_dyn()
                if mid < len(pinned) and pinned[mid].get("type") != "separator":
                    _emit_dyn_sep("__dyn_sep_r__")
                _emit_pinned_slice(mid, len(pinned))
            else:
                _emit_pinned_slice(0, len(pinned))
                if pinned and pinned[-1].get("type") != "separator":
                    _emit_dyn_sep("__dyn_sep__")
                _emit_dyn()
        else:
            combined = pinned
            disp_to_pinned = list(range(len(pinned)))

        self.items = combined
        if getattr(self, "bouncing_items", None):
            visible = {item.get("id") for item in combined}
            for item_id in self.bouncing_items.keys() - visible:
                self.bouncing_items.pop(item_id)
        self._indicator_states = None
        self._disp_to_pinned = disp_to_pinned
        self.current_sizes = [prev_sz_by_id.get(it.get("id"), base_size) for it in combined]
        self.target_sizes = [base_size] * len(combined)
        self._rest_wave_size = None
        self._dirty = True

    def _activate_window(self, hwnd, tuck_after=True, item_id=None):
        try:
            if not hwnd or not user32.IsWindow(hwnd):
                return
            if user32.IsIconic(hwnd):
                user32.ShowWindow(hwnd, 9)  # SW_RESTORE
            else:
                user32.ShowWindow(hwnd, 5)  # SW_SHOW

            fg = user32.GetForegroundWindow()
            my_tid = kernel32.GetCurrentThreadId()
            fg_tid = user32.GetWindowThreadProcessId(fg, None) if fg else 0
            attached = False
            if fg_tid and fg_tid != my_tid:
                try:
                    attached = bool(user32.AttachThreadInput(my_tid, fg_tid, True))
                except Exception:
                    attached = False
            try:
                user32.BringWindowToTop(hwnd)
                ok = user32.SetForegroundWindow(hwnd)
                if not ok:
                    user32.SwitchToThisWindow(hwnd, True)
            finally:
                if attached:
                    try:
                        user32.AttachThreadInput(my_tid, fg_tid, False)
                    except Exception:
                        pass

            if item_id and self._trigger_launch_effect(item_id, reveal=True):
                return
            if tuck_after and self.config_mgr.get("general", "autohide", True):
                self.root.after(60, lambda: self._tuck_behind_windows(reason="activate"))
        except Exception as e:
            print(f"[Dock] Error activating window: {e}")

    def close_item_windows(self, item):
        """Posts WM_CLOSE gracefully to all open top-level windows matching the given dock item."""
        self._refresh_open_windows_now()
        wins, _ = self.get_matching_windows(item)
        seen = set()
        for w in wins:
            hw = w.get("hwnd")
            if hw and hw not in seen and user32.IsWindow(hw):
                seen.add(hw)
                try:
                    user32.PostMessageW(hw, 0x0010, 0, 0)  # WM_CLOSE
                except Exception:
                    pass
        if seen and not getattr(self, "user_wants_exit", False):
            self.root.after(280, self._scan_running_apps)
            self.root.after(700, self._scan_running_apps)

    @staticmethod
    def _force_end_window_only(hwnd):
        """Force-closes a single HWND via Win32 EndTask/SC_CLOSE without terminating shared host processes."""
        try:
            if not hwnd or not user32.IsWindow(hwnd):
                return
            user32.PostMessageW(wintypes.HWND(hwnd), 0x0112, 0xF060, 0)  # WM_SYSCOMMAND / SC_CLOSE
            user32.PostMessageW(wintypes.HWND(hwnd), 0x0010, 0, 0)       # WM_CLOSE
            try:
                user32.EndTask.argtypes = [wintypes.HWND, wintypes.BOOL, wintypes.BOOL]
                user32.EndTask.restype = wintypes.BOOL
                user32.EndTask(wintypes.HWND(hwnd), False, True)
            except Exception:
                pass
        except Exception:
            pass

    def terminate_item_processes(self, item):
        """
        Ends task for the requested item while strictly isolating shared host processes:
        - If 2 Chrome/Edge PWAs or multiple workbooks share a PID, ONLY the targeted window(s) end.
        - If UWP ApplicationFrameHost wraps an app, resolves and terminates the real child CoreWindow PID.
        - If a standalone app owns its PID exclusively, terminates that PID immediately.
        """
        self._refresh_open_windows_now()
        protected_exes = {
            "explorer.exe", "dwm.exe", "csrss.exe", "winlogon.exe",
            "svchost.exe", "sihost.exe", "shellexperiencehost.exe"
        }
        shared_browser_hosts = {"chrome.exe", "msedge.exe", "brave.exe"}
        my_pid = os.getpid()
        sub_items = (
            item.get("items", item.get("children", []))
            if item.get("type") == "group"
            else [item]
        )

        matched_wins = []
        matched_hwnds = set()
        for sub in sub_items:
            wins, _ = self.get_matching_windows(sub)
            for w in wins:
                hw = w.get("hwnd")
                if hw and hw not in matched_hwnds:
                    matched_hwnds.add(hw)
                    matched_wins.append(w)

        all_wins = getattr(self, "running_windows", ())
        pids_to_terminate = set()
        hwnds_to_end_only = set()

        for w in matched_wins:
            hw = w.get("hwnd")
            pid = w.get("pid", 0)
            exe_b = w.get("exe_base", "")
            if not hw or pid == my_pid:
                continue

            # 1. UWP host: find isolated child CoreWindow process inside ApplicationFrameHost
            if exe_b == "applicationframehost.exe":
                child_pids = set()
                try:
                    WNDENUMPROC = ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)
                    def _child_cb(ch_hwnd, _lp):
                        cpid = wintypes.DWORD()
                        user32.GetWindowThreadProcessId(ch_hwnd, ctypes.byref(cpid))
                        if cpid.value and cpid.value not in (pid, my_pid):
                            child_pids.add(int(cpid.value))
                        return True
                    user32.EnumChildWindows(wintypes.HWND(hw), WNDENUMPROC(_child_cb), 0)
                except Exception:
                    pass
                if child_pids:
                    pids_to_terminate.update(child_pids)
                hwnds_to_end_only.add(hw)
                continue

            # 2. Protected shells, shared browsers/PWAs, or PIDs owning ANY other unmatched window -> end ONLY this HWND!
            pid_has_other_windows = any(
                ow.get("pid") == pid and ow.get("hwnd") not in matched_hwnds
                for ow in all_wins
            )
            if exe_b in protected_exes or exe_b in shared_browser_hosts or pid_has_other_windows:
                hwnds_to_end_only.add(hw)
            else:
                hwnds_to_end_only.add(hw)
                if pid:
                    pids_to_terminate.add(pid)

        for hw in hwnds_to_end_only:
            self._force_end_window_only(hw)

        for pid in pids_to_terminate:
            try:
                hProc = kernel32.OpenProcess(0x0001, False, pid)  # PROCESS_TERMINATE
                if hProc:
                    try:
                        kernel32.TerminateProcess(hProc, 1)
                    finally:
                        kernel32.CloseHandle(hProc)
            except Exception:
                pass

        if (pids_to_terminate or hwnds_to_end_only) and not getattr(self, "user_wants_exit", False):
            self.root.after(220, self._scan_running_apps)
            self.root.after(620, self._scan_running_apps)

    def _pin_running_app(self, item):
        exe_path = (item.get("target") or "").strip()
        aumid = (item.get("aumid") or "").strip()
        if not exe_path and not aumid:
            return

        new_target = exe_path
        new_args = ""
        new_icon_path = ""
        disp_name = (item.get("name") or "").strip()

        aumid_l = aumid.lower()
        if "_crx_" in aumid_l and exe_path:
            raw_id = aumid_l.split("_crx_", 1)[1].split("!", 1)[0].strip("._- ")
            if raw_id:
                new_args = f"--app-id={raw_id}"
                ico_p, stem = icon_extractor.find_browser_pwa_ico(exe_path, new_args)
                if ico_p:
                    new_icon_path = icon_extractor.import_custom_icon(ico_p) or ico_p
                if not disp_name and stem:
                    disp_name = stem
        elif "!" in aumid:
            new_target = "explorer.exe"
            new_args = f"shell:AppsFolder\\{aumid}"

        if not new_args and exe_path:
            res = icon_extractor.resolve_target_and_icon(exe_path)
            new_target = res["target"]
            new_args = res.get("args", "")
            new_icon_path = res["icon_path"]
            if not disp_name:
                disp_name = res["name"]

        if not new_icon_path:
            live_ic = self.icon_cache.get(item.get("id"))
            if live_ic is not None:
                try:
                    icon_extractor.ensure_cache_dir()
                    key_h = icon_extractor.hashlib.md5(f"{new_target}|{new_args}|{aumid}".encode("utf-8", "ignore")).hexdigest()[:14]
                    out_png = os.path.join(icon_extractor.CACHE_DIR, f"v2_pin_{key_h}.png")
                    live_ic.save(out_png, "PNG")
                    new_icon_path = out_png
                except Exception:
                    pass

        new_item = {
            "type": "app",
            "name": disp_name or "Aplicación",
            "target": new_target,
            "args": new_args,
            "icon_path": new_icon_path,
            "run_as_admin": False,
        }
        self.config_mgr.add_item(new_item)
        self._last_dynamic_sig = None
        self.reload_items()
        self.update_geometry()

    def _close_running_window(self, hwnd):
        try:
            if hwnd and user32.IsWindow(hwnd):
                user32.PostMessageW(hwnd, 0x0010, 0, 0)  # WM_CLOSE
        except Exception:
            pass

    def _set_tool_window(self):
        try:
            top = set_tool_window(self.root, layered=True, no_activate=True, owner_group="dock")
            if top:
                self.hwnd = top
                print(f"[Dock] Layered tool window set successfully on HWND {hex(top)}")
        except Exception as e:
            print(f"[Dock] Error setting toolwindow style: {e}")

    def _setup_drag_and_drop(self):
        try:
            canvas_hwnd = self.canvas.winfo_id()
            ole_ok = False

            if HAS_PYWIN32_OLE:
                try:
                    pythoncom.OleInitialize()
                    self._ole_drop_target = win32com.server.util.wrap(DockOleDropTarget(self), pythoncom.IID_IDropTarget)
                    pythoncom.RegisterDragDrop(self.hwnd, self._ole_drop_target)
                    if canvas_hwnd and canvas_hwnd != self.hwnd:
                        try:
                            pythoncom.RegisterDragDrop(canvas_hwnd, self._ole_drop_target)
                        except Exception:
                            pass
                    ole_ok = True
                    print("[Dock] OLE Drag & Drop target registered successfully.")
                except Exception as e:
                    print(f"[Dock] Note on OLE Drag & Drop: {e}")

            for h in (self.hwnd, canvas_hwnd):
                try:
                    user32.ChangeWindowMessageFilterEx(h, WM_DROPFILES, 1, None)
                    user32.ChangeWindowMessageFilterEx(h, 0x0049, 1, None) # WM_COPYGLOBALDATA
                    user32.ChangeWindowMessageFilterEx(h, 0x004A, 1, None) # WM_COPYDATA
                except Exception:
                    pass

            # Only attach legacy WM_DROPFILES subclass when OLE RegisterDragDrop is unavailable
            if not ole_ok:
                for h in (self.hwnd, canvas_hwnd):
                    shell32.DragAcceptFiles(h, True)

                def wnd_proc(hwnd, msg, wparam, lparam, id_subclass, ref_data):
                    if msg == WM_DROPFILES:
                        hDrop = wparam
                        count = shell32.DragQueryFileW(hDrop, 0xFFFFFFFF, None, 0)
                        dropped_paths = []
                        buf = ctypes.create_unicode_buffer(1024)
                        for i in range(count):
                            shell32.DragQueryFileW(hDrop, i, buf, 1024)
                            if buf.value:
                                dropped_paths.append(buf.value)
                        pt = wintypes.POINT()
                        shell32.DragQueryPoint(hDrop, ctypes.byref(pt))
                        shell32.DragFinish(hDrop)
                        if dropped_paths:
                            self._drop_queue.put((dropped_paths, pt.x))
                        return 0
                    return comctl32.DefSubclassProc(hwnd, msg, wparam, lparam)

                self._subclass_proc_ref = SUBCLASSPROC(wnd_proc)
                comctl32.SetWindowSubclass(self.hwnd, self._subclass_proc_ref, 101, 0)
                comctl32.SetWindowSubclass(canvas_hwnd, self._subclass_proc_ref, 102, 0)
        except Exception as e:
            print(f"[Dock] Error setting up Drag & Drop: {e}")

    def _handle_dropped_files(self, paths, drop_x):
        # Check if dropped directly onto an existing group or app item (auto-grouping / open-with / Outlook attach)
        target_group_idx = None
        target_app_idx = None
        for i, rect in enumerate(self.item_rects):
            if i < len(self.items):
                item_cx = (rect[0] + rect[2]) / 2.0
                item_w = rect[2] - rect[0]
                if abs(drop_x - item_cx) < (item_w * 0.45):
                    if self.items[i].get("type") == "group":
                        target_group_idx = i
                        break
                    elif self.items[i].get("type") in ("app", "action", "running_win"):
                        target_app_idx = i
                        break

        if target_app_idx is not None:
            existing_app = self.items[target_app_idx]
            app_target = existing_app.get("target", "") or existing_app.get("exe_path", "")
            app_hwnd = existing_app.get("hwnd", 0)

            is_outlook = window_utils.is_outlook_target(app_target, existing_app.get("name", "")) or (
                bool(app_hwnd) and window_utils.is_outlook_hwnd(app_hwnd)
            )
            if is_outlook and window_utils.is_attachable_for_outlook(paths):
                window_utils.attach_paths_to_outlook_async(
                    paths,
                    parent=self.root,
                    target_hwnd=app_hwnd or None,
                    on_error=lambda msg: messagebox.showerror("Outlook", msg, parent=self.root),
                )
                return

            # If dropped items are document/media files and target_app has a valid executable, perform "Abrir con..."
            exec_exts = ('.exe', '.lnk', '.bat', '.cmd', '.url')
            is_all_docs = any(os.path.exists(p) for p in paths) and all(
                not p.lower().endswith(exec_exts) for p in paths if os.path.exists(p)
            )
            if is_all_docs and app_target and (os.path.exists(app_target) or app_target.lower().endswith(".exe")):
                try:
                    args = " ".join(f'"{p}"' for p in paths)
                    shell32.ShellExecuteW(None, "open", app_target, args, None, 1)
                    return
                except Exception as ex:
                    print(f"[Dock] Error launching app with dropped file: {ex}")

        if self.config_mgr.get("general", "locked", False):
            messagebox.showinfo("Dock Bloqueado", "El Dock está bloqueado para evitar modificaciones. Desbloquéalo desde el menú contextual.", parent=self.root)
            return

        if target_group_idx is not None:
            pin_grp_idx = self._display_idx_to_pinned_idx(target_group_idx)
            if pin_grp_idx is not None:
                pinned_copy = self.config_mgr.get_items()
                group_item = pinned_copy[pin_grp_idx]
                items_list = group_item.setdefault("items", group_item.get("children", []))
                for path in paths:
                    if not os.path.exists(path) and not path.lower().startswith("http"):
                        continue
                    item_data = icon_extractor.resolve_target_and_icon(path)
                    new_child = {
                        "id": str(icon_extractor.hashlib.md5(path.encode()).hexdigest()[:12]),
                        "type": "app",
                        "name": item_data["name"],
                        "target": item_data["target"],
                        "args": item_data.get("args", ""),
                        "icon_path": item_data["icon_path"],
                        "run_as_admin": False
                    }
                    items_list.append(new_child)
                self.config_mgr.set_items(pinned_copy)
                self.reload_items()
                self._render_composite_dock()
                return

        if target_app_idx is not None:
            pin_app_idx = self._display_idx_to_pinned_idx(target_app_idx)
            if pin_app_idx is not None:
                pinned_copy = self.config_mgr.get_items()
                base_app = pinned_copy[pin_app_idx]
                new_items_list = [base_app]
                for path in paths:
                    if not os.path.exists(path) and not path.lower().startswith("http"):
                        continue
                    item_data = icon_extractor.resolve_target_and_icon(path)
                    new_child = {
                        "id": str(icon_extractor.hashlib.md5(path.encode()).hexdigest()[:12]),
                        "type": "app",
                        "name": item_data["name"],
                        "target": item_data["target"],
                        "args": item_data.get("args", ""),
                        "icon_path": item_data["icon_path"],
                        "run_as_admin": False
                    }
                    new_items_list.append(new_child)
                new_group = {
                    "id": str(uuid.uuid4()),
                    "type": "group",
                    "name": f"Grupo ({base_app.get('name', 'Apps')})",
                    "items": new_items_list
                }
                pinned_copy[pin_app_idx] = new_group
                self.config_mgr.set_items(pinned_copy)
                self.reload_items()
                self.update_geometry()
                return

        # Determine drop index mapped cleanly to pinned list
        disp_ins = len(self.items)
        for i, rect in enumerate(self.item_rects):
            if drop_x < (rect[0] + rect[2]) / 2:
                disp_ins = i
                break
        insert_idx = self._display_insert_to_pinned_idx(disp_ins)

        for path in paths:
            if not os.path.exists(path) and not path.lower().startswith("http"):
                continue
            item_data = icon_extractor.resolve_target_and_icon(path)
            new_item = {
                "type": "app",
                "name": item_data["name"],
                "target": item_data["target"],
                "args": item_data.get("args", ""),
                "icon_path": item_data["icon_path"],
                "run_as_admin": False
            }
            self.config_mgr.add_item(new_item, insert_idx)
            insert_idx += 1

        self.reload_items()
        self.update_geometry()

    def _apply_item_icon_sizing(self, pil_img, item=None):
        """Applies global optical size standardization and/or per-item scale adjustment."""
        if pil_img is None:
            return None
        std_all = bool(self.config_mgr.get("appearance", "standardize_icon_sizes", False))
        it = item or {}
        norm_item = bool(it.get("normalize_icon", False))
        scale_mult = float(it.get("icon_scale", 1.0) or 1.0)
        if std_all or norm_item or abs(scale_mult - 1.0) > 0.01:
            return icon_extractor.normalize_icon_visual_size(
                pil_img,
                normalize=(std_all or norm_item),
                fill_ratio=0.90,
                scale_mult=scale_mult,
            )
        return pil_img

    def _optimal_icon_cache_size(self):
        try:
            base_sz = float(self.config_mgr.get("appearance", "base_icon_size", 48) or 48)
            max_z = float(self.config_mgr.get("appearance", "max_zoom", 1.7) or 1.7)
            return max(64, min(160, int(math.ceil(base_sz * max(1.0, max_z) * 1.12))))
        except Exception:
            return 128

    def reload_items(self):
        """Loads pinned items from config, caches icons (including system actions), and merges dynamic open apps."""
        self.pinned_items = self.config_mgr.get_items()
        base_size = self.config_mgr.get("appearance", "base_icon_size", 48)
        ic_sz = self._optimal_icon_cache_size()

        # Clear and reload icon cache (upgrade legacy pre-v2 cached icons cleanly)
        self.icon_cache.clear()
        self._scaled_icon_cache.clear()
        self._pill_cache.clear()
        self._pill_9slice_cache.clear()
        self._bat_icon_cache = None
        self._clock_icon_cache = None
        for it in self.pinned_items:
            it_id = it.get("id")
            if it.get("type") in ("app", "group", "action"):
                ic_p = it.get("icon_path", "")
                if ic_p:
                    bname = os.path.basename(ic_p)
                    if ("cache" in ic_p.lower() and "icons" in ic_p.lower()) and not (bname.startswith("v2_") or bname.startswith("custom_")):
                        it["icon_path"] = ""
                raw_ic = icon_extractor.get_or_create_icon(
                    it, size=ic_sz, appearance=self.config_mgr.data.get("appearance", {}))
                self.icon_cache[it_id] = self._apply_item_icon_sizing(raw_ic, it)

        # Re-attach dynamic icons if show_open_windows is active
        if self.config_mgr.get("general", "show_open_windows", False):
            for d_it in self.dynamic_open_items:
                ek = f"{d_it.get('dyn_key', '')}|{d_it.get('icon_path', '')}"
                if ek in self._dynamic_icon_cache:
                    self.icon_cache[d_it["id"]] = self._apply_item_icon_sizing(self._dynamic_icon_cache[ek], d_it)
        else:
            self.dynamic_open_items = []
            self._last_dynamic_sig = ()

        self._rebuild_display_items()
        gc.collect()

    @staticmethod
    def _normalize_dock_clock_style(raw):
        st = (raw or "cristal").strip().lower()
        return {"wide_5_3": "cristal", "digital": "cristal", "flip_wide": "flip"}.get(st, st)

    def _get_dock_clock_aspect_key(self):
        app = self.config_mgr.data.get("appearance", {})
        if "dock_clock_aspect" in app and app.get("dock_clock_aspect"):
            ap = str(app["dock_clock_aspect"]).strip().lower()
            if ap in ("1_1", "4_3", "5_3", "2_1"):
                return ap
        raw_st = (self.config_mgr.get("appearance", "dock_clock_style", "cristal") or "cristal").lower()
        return "5_3" if raw_st in ("wide_5_3", "flip_wide", "glass_split", "cristal") else "1_1"

    def _get_dock_clock_aspect_val(self):
        return {"1_1": 1.0, "4_3": 4.0 / 3.0, "5_3": 5.0 / 3.0, "2_1": 2.0}.get(self._get_dock_clock_aspect_key(), 5.0 / 3.0)

    def _get_dock_clock_scale(self):
        try:
            return max(0.75, min(1.35, float(self.config_mgr.get("appearance", "dock_clock_scale", 1.0) or 1.0)))
        except Exception:
            return 1.0

    def _item_aspect(self, it):
        """Returns width/height aspect ratio for a dock item."""
        if it and it.get("type") == "clock":
            return self._get_dock_clock_aspect_val() * self._get_dock_clock_scale()
        return 1.0

    def _item_width(self, it, height_size):
        return max(4, int(round(float(height_size) * self._item_aspect(it))))

    def update_geometry(self):
        """Calculates dock window position and dimension based on screen bounds."""
        pos = self.config_mgr.get("general", "position", "bottom")
        base_size = self.config_mgr.get("appearance", "base_icon_size", 48)
        max_zoom = self.config_mgr.get("appearance", "max_zoom", 1.7)
        max_icon_h = int(base_size * max_zoom)
        pad_x = self.config_mgr.get("appearance", "dock_padding_x", 16)
        pad_y = self.config_mgr.get("appearance", "dock_padding_y", 8)
        bg_scale = max(0.4, min(1.5, float(self.config_mgr.get("appearance", "dock_bg_scale", 1.0) or 1.0)))
        bg_tilt = max(0, min(40, int(self.config_mgr.get("appearance", "dock_bg_tilt", 0) or 0)))
        eff_pad_x = max(8, int(pad_x * (0.75 + 0.25 * bg_scale)))
        dock_pill_h_est = max(18, int((base_size + (pad_y * 2)) * bg_scale))
        tilt_extra = int(dock_pill_h_est * 0.72 * (bg_tilt / 40.0)) * 2 if bg_tilt > 0 else 0
        spacing = self.config_mgr.get("appearance", "icon_spacing", 10)

        # Estimate tight max width with wave expansion (smaller buffer = faster 60+ FPS blits)
        num_items = max(1, len(self.items))
        lbl_font_sz = max(8, min(36, int(self.config_mgr.get("appearance", "label_font_size", 12) or 12)))
        label_clearance = max(78, int(lbl_font_sz * 2.5) + 32) if self.config_mgr.get("appearance", "show_labels", True) else 58
        
        dock_h = max(max_icon_h + (pad_y * 2), dock_pill_h_est + 12) + label_clearance
        rest_items_w = sum(base_size * self._item_aspect(it) for it in self.items) if self.items else base_size
        max_aspect = max((self._item_aspect(it) for it in self.items), default=1.0)
        wave_extra = base_size * max_aspect * max(0.2, max_zoom - 1.0) * min(num_items, 3.6)
        dock_w = int(rest_items_w + wave_extra + (eff_pad_x * 2) + tilt_extra + (spacing * max(0, num_items - 1)) + 96)
        
        sw = self.root.winfo_screenwidth()
        sh = self.root.winfo_screenheight()
        if hasattr(self.root, "winfo_exists") and self.root.winfo_exists():
            m = get_screen_metrics(self.root)
            sw = max(sw, m["screen_w"])
            sh = max(sh, m["screen_h"])
            self._last_screen_sig = (sw, sh, m["dpi"])

        dock_w = min(dock_w, sw - 20)
        dock_h = min(dock_h, sh - 20)
        x = (sw - dock_w) // 2

        edge_offset = int(self.config_mgr.get("appearance", "edge_offset", 6))

        if pos == "bottom":
            y = sh - dock_h - edge_offset
        elif pos == "top":
            y = 32 + edge_offset  # Clearance for top taskbar
        elif pos == "left":
            x = edge_offset
            y = (sh - dock_h) // 2
        elif pos == "right":
            x = sw - dock_w - edge_offset
            y = (sh - dock_h) // 2
        else:
            y = sh - dock_h - edge_offset

        self.dock_w = dock_w
        self.dock_h = dock_h
        self.dock_x = x
        self.dock_y = y

        self.root.geometry(f"{dock_w}x{dock_h}+{x}+{y}")
        self.canvas.config(width=dock_w, height=dock_h)

        try:
            if self.is_revealed:
                user32.SetWindowPos(
                    self.hwnd, HWND_TOPMOST,
                    int(x), int(y), int(dock_w), int(dock_h),
                    SWP_SHOWWINDOW | SWP_NOACTIVATE
                )
            else:
                SWP_NOZORDER = 0x0004
                user32.SetWindowPos(
                    self.hwnd, 0,
                    int(x), int(y), int(dock_w), int(dock_h),
                    SWP_NOZORDER | SWP_SHOWWINDOW | SWP_NOACTIVATE
                )
            if not self.is_revealed:
                self._place_above_desktop_below_apps()
        except Exception as e:
            print(f"[Dock] SetWindowPos error: {e}")
        self._dirty = True
        if self.media_capsule is None and self.config_mgr.get('general', 'media_capsule_enabled', False):
            try:
                from media_capsule import MediaCapsule
                self.media_capsule = MediaCapsule(self)
            except Exception as exc:
                print(f'[Dock] Multimedia: {exc}')
        if getattr(self, "media_capsule", None):
            try:
                self.media_capsule.sync_visibility()
            except Exception:
                pass

    def live_update(self):
        """Immediately updates items and geometry in real-time."""
        if not self.config_mgr.get("general", "autohide", True):
            self.is_revealed = True
        if not self.config_mgr.get("general", "show_widgets_on_dock_hover", False):
            self._sync_widget_lift(False)
        self.reload_items()
        self.update_geometry()
        if self.active_flyout and self.active_flyout.window and self.active_flyout.window.winfo_exists():
            try:
                self.active_flyout.refresh_style()
            except Exception:
                pass
        self._dirty = True
        self._render_composite_dock()

    def _get_launch_effect_name(self):
        app_cfg = self.config_mgr.data.get("appearance", {})
        if "launch_effect" in app_cfg:
            eff = str(app_cfg.get("launch_effect") or "gota_energia").strip().lower()
        else:
            eff = "gota_energia" if app_cfg.get("bounce_on_launch", True) else "ninguno"
        valid = {"gota_energia", "rebote", "gota_rebote", "pulso_neon", "levitacion", "pop_elastico", "ninguno"}
        return eff if eff in valid else "gota_energia"

    def _launch_effect_duration(self):
        speed = float(self.config_mgr.get("appearance", "launch_effect_speed", 1.0) or 1.0)
        return 1.38 / max(0.35, min(3.0, speed))

    def _launch_effect_remaining(self, item_id):
        entry = self.bouncing_items.get(item_id)
        if not entry:
            return 0
        start, _ = entry
        elapsed = 0 if start is None else time.monotonic() - start
        return max(0, self._launch_effect_duration() - elapsed)

    def _trigger_launch_effect(self, item_id, force=False, reveal=False):
        if not item_id or not any(it.get("id") == item_id for it in self.items):
            return False
        eff = self._get_launch_effect_name()
        if eff == "ninguno":
            if force:
                eff = "gota_energia"
            else:
                return False
        self.bouncing_items[item_id] = (None, eff)
        if reveal:
            self.is_revealed = True
            user32.SetWindowPos(self.hwnd, HWND_TOPMOST, 0, 0, 0, 0,
                                SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW | SWP_NOACTIVATE)
        self._dirty = True
        return True

    def preview_launch_effect(self):
        """Reveals the dockbar briefly and triggers the configured launch effect on a central icon."""
        self.is_revealed = True
        self.last_leave_time = time.time() + 1.6
        try:
            user32.SetWindowPos(self.hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW | SWP_NOACTIVATE)
        except Exception:
            pass
        candidates = [it for it in self.items if it.get("type") in ("app", "group", "action", "running_win") and it.get("id")]
        if candidates:
            target_it = candidates[len(candidates) // 2]
            self._trigger_launch_effect(target_it["id"], force=True)

    def force_reveal(self):
        """Immediately brings the dockbar to the front (e.g. second-instance trigger)."""
        self.is_revealed = True
        self.last_leave_time = time.time()
        try:
            user32.SetWindowPos(self.hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW)
        except Exception:
            pass
        if self.on_open_settings:
            self.on_open_settings()

    def _get_font(self, ttf_name, size):
        key = (ttf_name, int(size))
        f = self._font_cache.get(key)
        if f is None:
            try:
                f = ImageFont.truetype(ttf_name, int(size))
            except Exception:
                try:
                    f = ImageFont.truetype("segoeui.ttf", int(size))
                except Exception:
                    f = ImageFont.load_default()
            while len(self._font_cache) >= 24:
                self._font_cache.popitem(last=False)
            self._font_cache[key] = f
        else:
            self._font_cache.move_to_end(key)
        return f

    # -------------------------------------------------------------
    # Mouse & Animation Wave Mathematics
    # -------------------------------------------------------------
    def _is_cursor_in_dock_envelope(self, pt_x, pt_y):
        """Returns True if screen point is within the continuous active dock pill + zoom crown."""
        if not self.is_revealed:
            return False
        dx = getattr(self, "dock_x", 0)
        dy = getattr(self, "dock_y", 0)
        pb = getattr(self, "pill_bounds", None)
        if pb:
            px1, py1, px2, py2 = dx + pb[0], dy + pb[1], dx + pb[2], dy + pb[3]
        else:
            px1 = dx
            py1 = dy
            px2 = dx + getattr(self, "dock_w", 600)
            py2 = dy + getattr(self, "dock_h", 80)
        base_size = float(self.config_mgr.get("appearance", "base_icon_size", 48))
        max_zoom = float(self.config_mgr.get("appearance", "max_zoom", 1.7))
        pos = self.config_mgr.get("general", "position", "bottom")
        extra_zoom = int(base_size * max(0.0, max_zoom - 1.0)) + 16
        if pos == "top":
            env_top = py1 - 8
            env_bot = py2 + extra_zoom
        else:
            env_top = min(py1, py2 - int(base_size * max_zoom) - 14) - 6
            env_bot = py2 + 8
        return (px1 - 14 <= pt_x <= px2 + 14) and (env_top <= pt_y <= env_bot)

    def _on_mouse_enter(self, event):
        if getattr(self, "active_launchpad", None) and self.active_launchpad.window and self.active_launchpad.window.winfo_exists():
            return
        self.mouse_inside_dock = True
        self.is_revealed = True
        if self._wave_cursor_x is None and hasattr(event, "x"):
            self._wave_cursor_x = float(event.x)
        self._dirty = True
        try:
            user32.SetWindowPos(self.hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW | SWP_NOACTIVATE)
        except Exception:
            pass

    def _on_mouse_leave(self, event):
        if getattr(self, "is_dragging_item", False):
            return
        pt = wintypes.POINT()
        user32.GetCursorPos(ctypes.byref(pt))
        try:
            hit_hwnd = user32.WindowFromPoint(pt)
            hit_root = user32.GetAncestor(hit_hwnd, 2) if hit_hwnd else 0
            if hit_root == self.hwnd:
                return
            if self.mouse_inside_dock and not CustomMenu.has_active_menu() and self._is_cursor_in_dock_envelope(pt.x, pt.y):
                # Cursor is still inside continuous dock/zoom envelope (crossing alpha gap between icons)
                if hit_root == 0 or not (user32.GetWindowLongW(hit_root, GWL_EXSTYLE) & 0x00000080):
                    return
        except Exception:
            pass
        self.mouse_inside_dock = False
        self.hovered_index = None
        self.mouse_canvas_pos = (-1, -1)
        self.last_leave_time = time.time()
        self._cancel_hover_group_timer()
        self._cancel_hover_preview_timer()
        self._cancel_hover_launcher_timer()
        self._dirty = True

    def _on_mouse_move(self, event):
        self.mouse_inside_dock = True
        self.mouse_canvas_pos = (event.x, event.y)
        if self._wave_cursor_x is None:
            self._wave_cursor_x = float(event.x)
        self._check_hover_flyouts()

    def _check_hover_flyouts(self):
        if getattr(self, "is_dragging_item", False) or CustomMenu.has_active_menu():
            self._cancel_hover_group_timer()
            self._cancel_hover_preview_timer()
            self._cancel_hover_launcher_timer()
            return

        if self.hovered_index is not None and 0 <= self.hovered_index < len(self.items):
            item = self.items[self.hovered_index]
            it_type = item.get("type")
            if it_type == "group":
                self._cancel_hover_preview_timer()
                self._cancel_hover_launcher_timer()
                self._close_active_preview()
                if self._hover_group_idx != self.hovered_index:
                    self._hover_group_idx = self.hovered_index
                    if self._hover_group_timer:
                        try:
                            self.root.after_cancel(self._hover_group_timer)
                        except Exception:
                            pass
                    # Auto-open group after 220ms hover debounce
                    self._hover_group_timer = self.root.after(220, lambda idx=self.hovered_index: self._trigger_hover_group(idx))
                return
            elif it_type == "action" and item.get("action_type") == "app_launcher" and self.config_mgr.get("general", "launcher_mode", "custom") == "custom":
                self._cancel_hover_group_timer()
                self._cancel_hover_preview_timer()
                self._close_active_preview()
                if getattr(self, "_hover_launcher_idx", None) != self.hovered_index:
                    self._hover_launcher_idx = self.hovered_index
                    if getattr(self, "_hover_launcher_timer", None):
                        try:
                            self.root.after_cancel(self._hover_launcher_timer)
                        except Exception:
                            pass
                    # Auto-open custom app launcher after 220ms hover debounce (matching folders)
                    self._hover_launcher_timer = self.root.after(220, lambda idx=self.hovered_index: self._trigger_hover_launcher(idx))
                return
            elif it_type in ("app", "running_win"):
                self._cancel_hover_group_timer()
                self._cancel_hover_launcher_timer()
                if self._hover_preview_idx != self.hovered_index:
                    self._hover_preview_idx = self.hovered_index
                    if self._hover_preview_timer:
                        try:
                            self.root.after_cancel(self._hover_preview_timer)
                        except Exception:
                            pass
                    # Show Windows 11-style live window preview after 280ms hover debounce
                    self._hover_preview_timer = self.root.after(280, lambda idx=self.hovered_index: self._trigger_hover_preview(idx))
                return

        self._cancel_hover_group_timer()
        self._cancel_hover_preview_timer()
        self._cancel_hover_launcher_timer()

    def _cancel_hover_group_timer(self):
        if self._hover_group_timer:
            try:
                self.root.after_cancel(self._hover_group_timer)
            except Exception:
                pass
            self._hover_group_timer = None
        self._hover_group_idx = None

    def _cancel_hover_launcher_timer(self):
        timer = getattr(self, "_hover_launcher_timer", None)
        if timer:
            try:
                self.root.after_cancel(timer)
            except Exception:
                pass
            self._hover_launcher_timer = None
        self._hover_launcher_idx = None

    def _close_active_launcher(self, animate=True):
        launcher = getattr(self, "active_launcher", None)
        if launcher:
            self.active_launcher = None
            if animate:
                self._closing_launcher = launcher
            try:
                launcher.close(animate=animate)
            except Exception:
                pass
        elif not animate and getattr(self, "_closing_launcher", None):
            try:
                self._closing_launcher.close(animate=False)
            except Exception:
                pass
            self._closing_launcher = None
        if not animate:
            self._closing_launcher = None
        self._launcher_owner_id = None
        self.launcher_leave_time = 0

    def _tick_popover_hover_leave(self, owner_id, cursor_over_dock, cursor_over_popover, busy, leave_attr, close_fn):
        """Closes a hover-opened dock popover promptly when the cursor leaves both the card and its dock icon."""
        hover_on_owner = (
            owner_id is not None
            and cursor_over_dock
            and self.hovered_index is not None
            and 0 <= self.hovered_index < len(self.items)
            and self.items[self.hovered_index].get("id") == owner_id
        )
        hover_other_icon = (
            cursor_over_dock
            and self.hovered_index is not None
            and not hover_on_owner
        )
        if cursor_over_popover or busy or hover_on_owner:
            setattr(self, leave_attr, 0)
            return
        leave_ts = getattr(self, leave_attr, 0)
        if leave_ts == 0:
            setattr(self, leave_attr, time.time())
            return
        close_delay = 0.06 if hover_other_icon else 0.14
        if time.time() - leave_ts >= close_delay:
            close_fn()
            setattr(self, leave_attr, 0)

    def _cancel_hover_preview_timer(self):
        if self._hover_preview_timer:
            try:
                self.root.after_cancel(self._hover_preview_timer)
            except Exception:
                pass
            self._hover_preview_timer = None
        self._hover_preview_idx = None

    def _close_active_preview(self, animate=True):
        if self.active_preview:
            try:
                self.active_preview.close(animate=animate)
            except Exception:
                pass
            self.active_preview = None
            self.preview_leave_time = 0

    def _trigger_hover_group(self, idx):
        self._hover_group_timer = None
        if not (0 <= idx < len(self.items)) or not self.item_rects or idx >= len(self.item_rects):
            return
        if not self.mouse_inside_dock or self.hovered_index != idx:
            return
        item = self.items[idx]
        if item.get("type") != "group":
            return
        self._close_active_preview()
        self._close_active_launcher()
        if self.active_flyout and self.active_flyout.window and self.active_flyout.window.winfo_exists():
            if self.active_flyout.group_item.get("id") == item.get("id"):
                return
            self.active_flyout.close()
        self._open_group_flyout(item, self.item_rects[idx])

    def _trigger_hover_launcher(self, idx):
        self._hover_launcher_timer = None
        if not (0 <= idx < len(self.items)) or not self.item_rects or idx >= len(self.item_rects):
            return
        if not self.mouse_inside_dock or self.hovered_index != idx:
            return
        item = self.items[idx]
        if item.get("type") != "action" or item.get("action_type") != "app_launcher":
            return
        if self.config_mgr.get("general", "launcher_mode", "custom") != "custom":
            return
        self._close_active_preview()
        if self.active_flyout and self.active_flyout.window and self.active_flyout.window.winfo_exists():
            try:
                self.active_flyout.close()
            except Exception:
                pass
            self.active_flyout = None
        if self.active_launcher and self.active_launcher.window and self.active_launcher.window.winfo_exists():
            if getattr(self, "_launcher_owner_id", None) == item.get("id"):
                return
        self._open_custom_launcher(item, self.item_rects[idx], activate_on_open=False)

    def _trigger_hover_preview(self, idx):
        self._hover_preview_timer = None
        if CustomMenu.has_active_menu() or getattr(self, "is_dragging_item", False):
            return
        if not (0 <= idx < len(self.items)) or not self.item_rects or idx >= len(self.item_rects):
            return
        if not self.mouse_inside_dock or self.hovered_index != idx:
            return
        item = self.items[idx]
        if item.get("type") not in ("app", "running_win"):
            return
        remaining = self._launch_effect_remaining(item.get("id"))
        if remaining:
            self._hover_preview_timer = self.root.after(
                math.ceil(remaining * 1000), lambda: self._trigger_hover_preview(idx))
            return
        self._refresh_open_windows_now()
        wins, _ = self.get_matching_windows(item)
        if not wins:
            self._close_active_preview()
            return
        if self.active_preview and self.active_preview.window and self.active_preview.window.winfo_exists():
            same_item = (self.active_preview.app_item.get("id") == item.get("id"))
            same_hwnds = ([w.get("hwnd") for w in self.active_preview.windows] == [w.get("hwnd") for w in wins[: self.active_preview.MAX_WINDOWS]])
            if same_item and same_hwnds:
                return
        self._open_window_preview(item, self.item_rects[idx], wins=wins)

    def _open_window_preview(self, item, item_rect, wins=None):
        try:
            self._close_active_preview()
            self._close_active_launcher()
            if self.active_flyout and self.active_flyout.window and self.active_flyout.window.winfo_exists():
                try:
                    self.active_flyout.close()
                except Exception:
                    pass
                self.active_flyout = None
            if wins is None:
                self._refresh_open_windows_now()
                wins, _ = self.get_matching_windows(item)
            if not wins:
                return

            from window_preview import WindowPreviewFlyout
            pos = self.config_mgr.get("general", "position", "bottom")
            can_new = (item.get("type") == "app")

            def _refresh_fn(it=item):
                self._refresh_open_windows_now()
                return self.get_matching_windows(it)[0]

            def _on_prev_close():
                self.active_preview = None
                self.preview_leave_time = 0

            self.active_preview = WindowPreviewFlyout(
                self.root,
                item,
                wins,
                item_rect,
                dock_pos=pos,
                app_icon_pil=self.icon_cache.get(item.get("id")),
                on_select_window=lambda hw: self._activate_window(hw, item_id=item.get("id")),
                on_close_window=lambda hw: self._close_running_window(hw),
                on_new_instance=(lambda it=item: self._launch_item(it)) if can_new else None,
                on_close_all=lambda it=item: self.close_item_windows(it),
                on_close=_on_prev_close,
                refresh_windows_fn=_refresh_fn,
            )
            self._dirty = True
        except Exception as e:
            print(f"[Dock] Error opening window preview: {e}")

    def _wave_item_max_zoom(self, item, max_zoom):
        """Returns effective vertical zoom so wide widgets (clock) share the same horizontal expansion budget as icons."""
        if item and item.get("type") == "clock":
            aspect = max(1.0, self._item_aspect(item))
            return 1.0 + max(0.0, float(max_zoom) - 1.0) / aspect
        return float(max_zoom)

    def _wave_layout(self, base_size, spacing, max_zoom, wave_radius):
        widths = tuple(base_size * self._item_aspect(it) for it in self.items)
        zooms = tuple(self._wave_item_max_zoom(it, max_zoom) for it in self.items)
        key = (base_size, spacing, wave_radius, widths, zooms)
        cached = getattr(self, "_wave_layout_cache", None)
        if cached and cached[0] == key:
            return cached[1]

        pitch = max(24.0, base_size + spacing)
        radius = max(1, round(wave_radius / pitch)) * pitch
        total = sum(widths) + spacing * max(0, len(widths) - 1)
        centers = []
        x = 0.0
        for width in widths:
            centers.append(x + width * 0.5)
            x += width + spacing

        # Maximum expansion depends on the layout, never on the animated cursor position.
        samples = centers + [(a + b) * 0.5 for a, b in zip(centers, centers[1:])]
        expansion = 0.0
        for center in samples:
            extra = 0.0
            for i, item_center in enumerate(centers):
                dist = abs(center - item_center)
                if dist < radius:
                    factor = 0.5 * (1.0 + math.cos(math.pi * (dist / radius)))
                    extra += widths[i] * (zooms[i] - 1.0) * factor
            expansion = max(expansion, extra)
        layout = (widths, total, radius, zooms, expansion)
        self._wave_layout_cache = (key, layout)
        return layout

    def _calculate_wave(self, cursor_x, hover_blend=1.0):
        base_size = float(self.config_mgr.get("appearance", "base_icon_size", 48))
        max_zoom = float(self.config_mgr.get("appearance", "max_zoom", 1.7))
        wave_radius = max(24.0, float(self.config_mgr.get("appearance", "wave_radius", 140)))
        spacing = float(self.config_mgr.get("appearance", "icon_spacing", 10))
        n = len(self.items)
        if n == 0:
            self.target_sizes = []
            self.hovered_index = None
            return

        if len(self.target_sizes) != n:
            self.target_sizes = [base_size] * n

        blend = max(0.0, min(1.0, float(hover_blend)))
        if cursor_x is None or blend <= 0.001:
            for i in range(n):
                self.target_sizes[i] = base_size
            if not self.mouse_inside_dock:
                self.hovered_index = None
            return

        # Compute magnification strictly against unzoomed rest centers with a pitch-harmonic cosine kernel.
        # Separators participate in slot spacing (while keeping their drawn line fixed) so crossing them
        # never introduces a width hole or icon tremble; wide clock widgets cap horizontal growth to 1 icon budget.
        win_w = getattr(self, "dock_w", 600)
        rest_widths, rest_total_w, eff_radius, zooms, _ = self._wave_layout(base_size, spacing, max_zoom, wave_radius)
        rest_x = (win_w - rest_total_w) * 0.5

        closest_idx = None
        min_dist = float('inf')

        for i in range(n):
            rw = rest_widths[i]
            rest_cx = rest_x + rw * 0.5
            rest_x += rw + spacing

            dist = abs(cursor_x - rest_cx)
            if dist < eff_radius:
                u = dist / eff_radius
                factor = 0.5 * (1.0 + math.cos(math.pi * u))
                it_zoom = zooms[i]
                self.target_sizes[i] = base_size * (1.0 + (it_zoom - 1.0) * factor * blend)
            else:
                self.target_sizes[i] = base_size

            # Hit-testing uses live rendered rects so hover tooltips/clicks stay exact under magnification
            hit_cx = ((self.item_rects[i][0] + self.item_rects[i][2]) * 0.5) if i < len(self.item_rects) else rest_cx
            hit_dist = abs(cursor_x - hit_cx)
            if hit_dist < min_dist:
                min_dist = hit_dist
                closest_idx = i

        if self.mouse_inside_dock and blend > 0.05 and closest_idx is not None:
            closest_w = rest_widths[closest_idx]
            self.hovered_index = closest_idx if min_dist < (closest_w * max_zoom * 0.65) else None
        else:
            self.hovered_index = None

    def _start_animation_loop(self):
        """Runs smooth dt-interpolated 60+ FPS animation loop and safely drains OLE drops."""
        self._last_anim_time = time.perf_counter()
        self._tick_animation()

    def _tick_animation(self):
        tick_ms = 120
        try:
            # 1. Apply deferred topmost reveal from COM drag callbacks safely on Tk thread
            if getattr(self, "_need_topmost_reveal", False):
                self._need_topmost_reveal = False
                self.is_revealed = True
                try:
                    user32.SetWindowPos(self.hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW | SWP_NOACTIVATE)
                except Exception:
                    pass

            # 2. Drain queued external OLE/WM_DROPFILES drops safely on Tk thread
            while not self._drop_queue.empty():
                try:
                    paths, drop_x = self._drop_queue.get_nowait()
                    if paths:
                        self._handle_dropped_files(paths, drop_x)
                except Exception as drop_ex:
                    print(f"[Dock] Drop handle error: {drop_ex}")

            # 3. Process deferred DragLeave cleanly (avoids flicker over alpha gaps)
            leave_ts = getattr(self, "_drag_leave_ts", 0.0)
            if leave_ts > 0.0 and (time.time() - leave_ts) >= 0.09:
                self._drag_leave_ts = 0.0
                if (time.time() - getattr(self, "_last_drag_over_ts", 0.0)) >= 0.08:
                    pt = wintypes.POINT()
                    user32.GetCursorPos(ctypes.byref(pt))
                    dock_rect = wintypes.RECT()
                    user32.GetWindowRect(self.hwnd, ctypes.byref(dock_rect))
                    inside = (dock_rect.left - 12 <= pt.x <= dock_rect.right + 12) and (dock_rect.top - 16 <= pt.y <= dock_rect.bottom + 12)
                    if not inside:
                        self.is_dragging_item = False
                        self.drag_target_idx = None
                        self.drag_target_pin_idx = None
                        self.drag_merge_mode = False
                        self._dirty = True

            # 4. Keep size vectors defensively synced to self.items
            base_size = float(self.config_mgr.get("appearance", "base_icon_size", 48))
            n_items = len(self.items)
            if len(self.current_sizes) != n_items:
                self.current_sizes = [base_size] * n_items
                self._rest_wave_size = None
                self._dirty = True
            if len(self.target_sizes) != n_items:
                self.target_sizes = [base_size] * n_items
                self._rest_wave_size = None
                self._dirty = True

            # 5. Frame-rate-independent critically-damped macOS wave physics
            now_perf = time.perf_counter()
            dt = min(0.04, max(0.004, now_perf - getattr(self, "_last_anim_time", now_perf)))
            self._last_anim_time = now_perf

            prev_pill_blend = self._pill_hover_blend
            pill_hovered = self.mouse_inside_dock
            if self._pill_hover_blend > 0.0:
                pt_pill = wintypes.POINT()
                if user32.GetCursorPos(ctypes.byref(pt_pill)):
                    pill_hovered = self._is_cursor_in_dock_envelope(pt_pill.x, pt_pill.y)
            pill_target = 1.0 if self.is_revealed and pill_hovered else 0.0
            pill_alpha = 1.0 - math.exp(-(12.5 if pill_target else 11.0) * dt)
            self._pill_hover_blend += (pill_target - self._pill_hover_blend) * pill_alpha
            if abs(pill_target - self._pill_hover_blend) < 0.002:
                self._pill_hover_blend = pill_target

            prev_blend = self._wave_hover_blend
            if self.mouse_inside_dock and self.is_revealed and not CustomMenu.has_active_menu():
                pt_cur = wintypes.POINT()
                if user32.GetCursorPos(ctypes.byref(pt_cur)):
                    raw_cx = float(pt_cur.x - getattr(self, "dock_x", 0))
                    if self._wave_cursor_x is None:
                        self._wave_cursor_x = raw_cx
                    elif abs(raw_cx - self._wave_cursor_x) > 0.35:
                        alpha_cur = 1.0 - math.exp(-20.0 * dt)
                        self._wave_cursor_x += (raw_cx - self._wave_cursor_x) * alpha_cur
                alpha_in = 1.0 - math.exp(-12.5 * dt)
                self._wave_hover_blend += (1.0 - self._wave_hover_blend) * alpha_in
                if self._wave_hover_blend > 0.998:
                    self._wave_hover_blend = 1.0
            else:
                alpha_out = 1.0 - math.exp(-11.0 * dt)
                self._wave_hover_blend += (0.0 - self._wave_hover_blend) * alpha_out
                if self._wave_hover_blend < 0.002:
                    self._wave_hover_blend = 0.0
                    self._wave_cursor_x = None

            needs_redraw = abs(self._wave_hover_blend - prev_blend) > 0.002 or self._pill_hover_blend != prev_pill_blend
            at_rest = self._wave_cursor_x is None and self._wave_hover_blend == 0.0
            if not at_rest or getattr(self, "_rest_wave_size", None) != base_size:
                self._calculate_wave(self._wave_cursor_x, hover_blend=self._wave_hover_blend)
                alpha_ease = 1.0 - math.exp(-16.0 * dt)
                moved = False
                for i in range(n_items):
                    diff = self.target_sizes[i] - self.current_sizes[i]
                    if abs(diff) > 0.22:
                        self.current_sizes[i] += diff * alpha_ease
                        moved = True
                    elif diff:
                        self.current_sizes[i] = self.target_sizes[i]
                        moved = True
                self._rest_wave_size = base_size if at_rest and not moved else None
                needs_redraw = needs_redraw or moved
            elif not self.mouse_inside_dock:
                self.hovered_index = None

            if self._toast_text and time.monotonic() >= self._toast_until:
                self._toast_text = ""
                self._dirty = True

            is_bouncing = bool(getattr(self, "bouncing_items", {}))
            hover_changed = (self.hovered_index != getattr(self, "_last_hover_rendered", None))
            is_dragging = getattr(self, "is_dragging_item", False)

            if needs_redraw or is_bouncing or is_dragging or hover_changed or getattr(self, "_dirty", False) or not getattr(self, "_has_rendered", False):
                self._dirty = False
                self._last_hover_rendered = self.hovered_index
                self._render_composite_dock()

            if is_bouncing or needs_redraw or (0.0 < self._wave_hover_blend < 1.0) or (0.0 < self._pill_hover_blend < 1.0):
                tick_ms = 16
            elif is_dragging or self.mouse_inside_dock:
                tick_ms = 25
            else:
                tick_ms = 150
        except Exception as ex:
            print(f"[Dock] Animation tick error: {ex}")
        finally:
            if not getattr(self, "user_wants_exit", False):
                try:
                    self.anim_job = self.root.after(tick_ms, self._tick_animation)
                except Exception:
                    pass

    # -------------------------------------------------------------
    # Off-screen Pillow Rendering (Zero Flicker, True Alpha Pill)
    # -------------------------------------------------------------
    @staticmethod
    def _rounded_rect_perimeter_pts(x1, y1, x2, y2, r, step=4.0):
        """Samples evenly-spaced points along a rounded rectangle perimeter for dashed/dotted borders."""
        r = max(2, min(r, (x2 - x1) / 2.0, (y2 - y1) / 2.0))
        segs = []
        def _add_line(ax, ay, bx, by):
            d = math.hypot(bx - ax, by - ay)
            n = max(1, int(d / step))
            for k in range(n):
                t = k / n
                segs.append((ax + (bx - ax) * t, ay + (by - ay) * t))
        def _add_arc(cx, cy, start_deg, end_deg):
            arc_len = abs(end_deg - start_deg) * math.pi / 180.0 * r
            n = max(3, int(arc_len / step))
            for k in range(n):
                ang = math.radians(start_deg + (end_deg - start_deg) * (k / n))
                segs.append((cx + r * math.cos(ang), cy + r * math.sin(ang)))
        _add_line(x1 + r, y1, x2 - r, y1)
        _add_arc(x2 - r, y1 + r, -90, 0)
        _add_line(x2, y1 + r, x2, y2 - r)
        _add_arc(x2 - r, y2 - r, 0, 90)
        _add_line(x2 - r, y2, x1 + r, y2)
        _add_arc(x1 + r, y2 - r, 90, 180)
        _add_line(x1, y2 - r, x1, y1 + r)
        _add_arc(x1 + r, y1 + r, 180, 270)
        return segs

    def _get_battery_cached(self):
        now = time.monotonic()
        if self._bat_cache is None or (now - getattr(self, "_bat_cache_ts", 0.0)) >= 4.0:
            self._bat_cache = get_battery_status()
            self._bat_cache_ts = now
        return self._bat_cache

    def _get_battery_icon_img(self, size, bat_info, style):
        pct = int(bat_info.get("percent", 100)) if bat_info.get("has_battery") else 100
        charging = bool(bat_info.get("charging", False))
        key = (int(size), pct, charging, str(style))
        if self._bat_icon_cache and self._bat_icon_cache[0] == key:
            return self._bat_icon_cache[1]
        s = max(24, int(size))
        hi_s = s * 2
        hi = Image.new("RGBA", (hi_s, hi_s), (0, 0, 0, 0))
        hd = ImageDraw.Draw(hi, "RGBA")
        if pct <= 15 and not charging:
            acc = (239, 68, 68)
        elif pct <= 30 and not charging:
            acc = (245, 158, 11)
        elif charging:
            acc = (56, 189, 248)
        else:
            acc = (34, 197, 94)

        cx = cy = hi_s // 2
        # Match exact visual outer bounds of folder/app squircle icons (~3.2% inset)
        pad = max(4, int(hi_s * 0.032))
        rad = int(hi_s * 0.24)
        hd.rounded_rectangle([pad, pad, hi_s - pad - 1, hi_s - pad - 1], radius=rad, fill=(18, 25, 42, 232), outline=(255, 255, 255, 78), width=3)
        alpha_rounded_rect(hi, [pad + 4, pad + 3, hi_s - pad - 5, hi_s // 2], radius=max(6, rad - 6), fill=(255, 255, 255, 14))
        hd = ImageDraw.Draw(hi, "RGBA")

        st = (style or "ring").lower()
        lbl = f"{pct}%" if bat_info.get("has_battery") else "AC"
        if st == "bar":
            bx1, bx2 = int(hi_s * 0.14), int(hi_s * 0.80)
            by1, by2 = int(hi_s * 0.28), int(hi_s * 0.62)
            hd.rounded_rectangle([bx1, by1, bx2, by2], radius=max(6, int(hi_s * 0.05)), fill=(255, 255, 255, 28), outline=(226, 232, 240, 215), width=max(3, int(hi_s * 0.022)))
            hd.rounded_rectangle([bx2 + 3, by1 + (by2 - by1) // 4, bx2 + max(8, int(hi_s * 0.05)), by2 - (by2 - by1) // 4], radius=3, fill=(226, 232, 240, 215))
            fw = max(6, int((bx2 - bx1 - 12) * (pct / 100.0)))
            hd.rounded_rectangle([bx1 + 6, by1 + 6, bx1 + 6 + fw, by2 - 6], radius=4, fill=(*acc, 245))
            f_pct = self._get_font("segoeuib.ttf", max(16, int(hi_s * 0.21)))
            hd.text((cx, int(hi_s * 0.79)), lbl, fill=(248, 250, 252, 255), font=f_pct, anchor="mm")
        elif st == "pill":
            hd.rounded_rectangle([int(hi_s * 0.11), int(hi_s * 0.24), int(hi_s * 0.89), int(hi_s * 0.76)], radius=int(hi_s * 0.26), fill=(*acc, 60), outline=(*acc, 235), width=max(4, int(hi_s * 0.028)))
            f_pct = self._get_font("segoeuib.ttf", max(18, int(hi_s * 0.26)))
            hd.text((cx, cy), lbl, fill=(248, 250, 252, 255), font=f_pct, anchor="mm")
        elif st == "minimal":
            f_pct = self._get_font("segoeuib.ttf", max(20, int(hi_s * 0.30)))
            hd.text((cx, cy - int(hi_s * 0.06)), lbl, fill=(*acc, 255), font=f_pct, anchor="mm")
            bar_w = int(hi_s * 0.66)
            bx1 = cx - bar_w // 2
            hd.rounded_rectangle([bx1, int(hi_s * 0.72), bx1 + bar_w, int(hi_s * 0.80)], radius=4, fill=(255, 255, 255, 48))
            hd.rounded_rectangle([bx1, int(hi_s * 0.72), bx1 + max(6, int(bar_w * (pct / 100.0))), int(hi_s * 0.80)], radius=4, fill=(*acc, 248))
        else:
            # "ring" gauge (default) — full-scale crisp ring matching folder icon visual weight
            r_in = int(hi_s * 0.35)
            th = max(6, int(hi_s * 0.085))
            hd.arc([cx - r_in, cy - r_in, cx + r_in, cy + r_in], start=0, end=360, fill=(255, 255, 255, 42), width=th)
            span = int(360 * (pct / 100.0))
            if span > 0:
                hd.arc([cx - r_in, cy - r_in, cx + r_in, cy + r_in], start=-90, end=-90 + span, fill=(*acc, 252), width=th)
            f_pct = self._get_font("segoeuib.ttf", max(16, int(hi_s * (0.22 if pct >= 100 else 0.25))))
            hd.text((cx, cy), lbl, fill=(248, 250, 252, 255), font=f_pct, anchor="mm")

        if charging:
            bx = int(hi_s * 0.83)
            by = int(hi_s * 0.19)
            sc = hi_s / 148.0
            hd.polygon([
                (bx + 2 * sc, by - 8 * sc), (bx - 6 * sc, by + 1 * sc),
                (bx + 1 * sc, by + 1 * sc), (bx - 2 * sc, by + 9 * sc),
                (bx + 7 * sc, by - 1 * sc), (bx, by - 1 * sc),
            ], fill=(250, 204, 21, 255))

        img = hi.resize((s, s), Image.Resampling.LANCZOS)
        self._bat_icon_cache = (key, img)
        return img

    def _draw_dock_analog_face(self, hi, hd, cx, cy, r, style, now_lt, show_sec, acc_rgb):
        if style == "analog_light":
            face_c, rim_c = (244, 247, 250, 246), (100, 116, 139, 240)
            tick_maj, tick_min = (15, 23, 42, 245), (100, 116, 139, 175)
            hr_c, mn_c, sec_c = (15, 23, 42, 255), (51, 65, 85, 250), (220, 38, 38, 255)
        elif style == "analog_gold":
            face_c, rim_c = (18, 16, 14, 242), (212, 175, 55, 240)
            tick_maj, tick_min = (234, 199, 98, 245), (161, 128, 48, 150)
            hr_c, mn_c, sec_c = (245, 215, 118, 255), (248, 245, 235, 250), (239, 68, 68, 255)
        elif style == "analog_minimal":
            face_c, rim_c = (16, 20, 29, 228), (226, 232, 240, 145)
            tick_maj, tick_min = (226, 232, 240, 195), (148, 163, 184, 70)
            hr_c, mn_c, sec_c = (*acc_rgb, 255), (203, 213, 225, 245), (56, 189, 248, 255)
        elif style == "neon_ring":
            face_c, rim_c = (9, 13, 24, 242), (30, 41, 59, 190)
            tick_maj, tick_min = (34, 211, 238, 225), (56, 189, 248, 110)
            hr_c, mn_c, sec_c = (34, 211, 238, 255), (224, 242, 254, 250), (244, 114, 182, 255)
        else:
            face_c, rim_c = (15, 23, 42, 236), (*acc_rgb, 205)
            tick_maj, tick_min = (226, 232, 240, 215), (226, 232, 240, 125)
            hr_c, mn_c, sec_c = (*acc_rgb, 255), (248, 250, 252, 250), (56, 189, 248, 255)

        hd.ellipse([cx - r, cy - r, cx + r, cy + r], fill=face_c, outline=rim_c, width=max(2, int(r * 0.08)))
        if style == "neon_ring":
            sweep = max(8, int((now_lt.tm_sec if show_sec else now_lt.tm_min) * 6.0))
            hd.arc([cx - r + 2, cy - r + 2, cx + r - 2, cy + r - 2], start=-90, end=-90 + sweep, fill=(34, 211, 238, 250), width=max(3, int(r * 0.10)))
        if style != "analog_minimal":
            for k_h in range(12):
                ang = math.radians(k_h * 30 - 90)
                r1 = r - max(5, int(r * (0.24 if k_h % 3 == 0 else 0.14)))
                r2 = r - max(2, int(r * 0.07))
                hd.line(
                    [(cx + math.cos(ang) * r1, cy + math.sin(ang) * r1),
                     (cx + math.cos(ang) * r2, cy + math.sin(ang) * r2)],
                    fill=tick_maj if k_h % 3 == 0 else tick_min,
                    width=max(2, int(r * 0.06)) if k_h % 3 == 0 else max(1, int(r * 0.03))
                )
        else:
            for k_h in (0, 3, 6, 9):
                ang = math.radians(k_h * 30 - 90)
                hd.ellipse([cx + math.cos(ang) * (r * 0.80) - 2, cy + math.sin(ang) * (r * 0.80) - 2,
                            cx + math.cos(ang) * (r * 0.80) + 2, cy + math.sin(ang) * (r * 0.80) + 2], fill=tick_maj)
        h_ang = math.radians(((now_lt.tm_hour % 12) + now_lt.tm_min / 60.0) * 30.0 - 90.0)
        m_ang = math.radians((now_lt.tm_min + now_lt.tm_sec / 60.0) * 6.0 - 90.0)
        hd.line([(cx, cy), (cx + math.cos(h_ang) * (r * 0.50), cy + math.sin(h_ang) * (r * 0.50))], fill=hr_c, width=max(3, int(r * 0.11)))
        hd.line([(cx, cy), (cx + math.cos(m_ang) * (r * 0.72), cy + math.sin(m_ang) * (r * 0.72))], fill=mn_c, width=max(2, int(r * 0.075)))
        if show_sec or style in ("analog", "analog_light", "analog_gold", "analog_minimal"):
            sec_ang = math.radians(now_lt.tm_sec * 6.0 - 90.0)
            hd.line([(cx, cy), (cx + math.cos(sec_ang) * (r * 0.78), cy + math.sin(sec_ang) * (r * 0.78))], fill=sec_c, width=max(1, int(r * 0.04)))
        cap = max(3, int(r * 0.09))
        hd.ellipse([cx - cap, cy - cap, cx + cap, cy + cap], fill=sec_c)

    def _get_clock_icon_img(self, size):
        now_lt = time.localtime()
        style = self._normalize_dock_clock_style(self.config_mgr.get("appearance", "dock_clock_style", "cristal"))
        aspect_key = self._get_dock_clock_aspect_key()
        aspect_val = self._get_dock_clock_aspect_val()
        clk_scale = self._get_dock_clock_scale()
        use_24h = bool(self.config_mgr.get("appearance", "dock_clock_24h", True))
        show_sec = bool(self.config_mgr.get("appearance", "dock_clock_seconds", False))
        show_date = bool(self.config_mgr.get("appearance", "dock_clock_show_date", True))
        col_hex = self.config_mgr.get("appearance", "dock_clock_color", "#f8fafc") or "#f8fafc"
        acc_rgb = hex_to_rgb(col_hex)
        font_fam = (self.config_mgr.get("appearance", "dock_clock_font_family", "Segoe UI") or "Segoe UI").strip()
        try:
            font_scale = max(0.60, min(1.60, float(self.config_mgr.get("appearance", "dock_clock_font_scale", 1.0) or 1.0)))
        except Exception:
            font_scale = 1.0
        font_bold = bool(self.config_mgr.get("appearance", "dock_clock_font_bold", True))
        font_italic = bool(self.config_mgr.get("appearance", "dock_clock_font_italic", False))

        hr = now_lt.tm_hour
        ampm = ""
        if not use_24h:
            ampm = " PM" if hr >= 12 else " AM"
            hr = hr % 12 or 12
        t_str = f"{hr:02d}:{now_lt.tm_min:02d}"
        s_str = f":{now_lt.tm_sec:02d}" if show_sec else ""
        dias = ("Lun", "Mar", "Mié", "Jue", "Vie", "Sáb", "Dom")
        meses = ("Ene", "Feb", "Mar", "Abr", "May", "Jun", "Jul", "Ago", "Sep", "Oct", "Nov", "Dic")
        d_str = f"{dias[now_lt.tm_wday]} {now_lt.tm_mday}" if show_date else ""
        d_wide_str = f"{dias[now_lt.tm_wday]} {now_lt.tm_mday} {meses[now_lt.tm_mon - 1]}" if show_date else ""
        analog_styles = ("analog", "analog_light", "analog_gold", "analog_minimal", "neon_ring")
        is_analog = style in analog_styles
        key = (
            int(size), style, aspect_key, round(clk_scale, 2), t_str,
            f"{now_lt.tm_sec:02d}" if (show_sec or is_analog) else "",
            ampm, d_str, d_wide_str, col_hex,
            font_fam, round(font_scale, 2), font_bold, font_italic,
        )
        if self._clock_icon_cache and self._clock_icon_cache[0] == key:
            return self._clock_icon_cache[1]

        s = max(24, int(size))
        is_wide = (aspect_val >= 1.25)
        out_w = max(24, int(round(s * aspect_val * clk_scale)))
        out_h = s
        hi_w, hi_h = out_w * 2, out_h * 2
        hi = Image.new("RGBA", (hi_w, hi_h), (0, 0, 0, 0))
        hd = ImageDraw.Draw(hi, "RGBA")

        def _fit_clk_font(base_px, text, max_w, max_h=None, min_px=9, is_sub=False):
            px = max(min_px, int(round(base_px * font_scale)))
            use_bold = font_bold
            f = resolve_styled_font(font_fam, px, bold=use_bold, italic=font_italic)
            while px > min_px:
                tw = hd.textlength(text, font=f)
                th_ok = True
                if max_h is not None:
                    bb = hd.textbbox((0, 0), text or "00", font=f)
                    th_ok = (bb[3] - bb[1]) <= max_h
                if tw <= max_w and th_ok:
                    break
                px -= 1
                f = resolve_styled_font(font_fam, px, bold=use_bold, italic=font_italic)
            return f

        v_inset = int((1.0 - clk_scale) * hi_h * 0.42) if clk_scale < 0.99 else 0
        pad_x = max(4, int(hi_h * 0.032))
        pad_y = max(4, int(hi_h * 0.032) + v_inset)
        box = [pad_x, pad_y, hi_w - pad_x - 1, hi_h - pad_y - 1]
        box_w = max(20, box[2] - box[0])
        box_h = max(20, box[3] - box[1])
        cx = (box[0] + box[2]) / 2.0
        cy = (box[1] + box[3]) / 2.0
        rad = min(int(box_h * 0.24), int(box_w * 0.24))
        time_disp = (t_str + s_str) if use_24h else (t_str + s_str + ampm)
        date_disp = (d_wide_str if (is_wide and box_w >= box_h * 1.45) else d_str)

        def _draw_time_date_pair(tcx, f_t, col_t, f_d, col_d, gap_px):
            tb = hd.textbbox((0, 0), time_disp, font=f_t)
            db = hd.textbbox((0, 0), date_disp, font=f_d)
            th_ink = max(6, tb[3] - tb[1])
            dh_ink = max(5, db[3] - db[1])
            tot = th_ink + gap_px + dh_ink
            top = cy - tot / 2.0
            hd.text((tcx, top + th_ink / 2.0), time_disp, fill=col_t, font=f_t, anchor="mm")
            hd.text((tcx, top + th_ink + gap_px + dh_ink / 2.0), date_disp, fill=col_d, font=f_d, anchor="mm")

        if is_analog:
            if not is_wide:
                r_d = min(box_w, box_h) / 2.0 - 2
                if style == "neon_ring":
                    hd.ellipse([cx - r_d, cy - r_d, cx + r_d, cy + r_d], fill=(9, 13, 24, 240), outline=(30, 41, 59, 190), width=5)
                    sweep = max(8, int((now_lt.tm_sec if show_sec else now_lt.tm_min) * 6.0))
                    hd.arc([cx - r_d + 2, cy - r_d + 2, cx + r_d - 2, cy + r_d - 2], start=-90, end=-90 + sweep, fill=(34, 211, 238, 250), width=6)
                    f_t = _fit_clk_font(box_h * 0.24, t_str, r_d * 1.68, max_h=box_h * (0.36 if d_str else 0.54))
                    if d_str:
                        f_d = _fit_clk_font(box_h * 0.14, d_str, r_d * 1.50, max_h=box_h * 0.24, min_px=8, is_sub=True)
                        tb = hd.textbbox((0, 0), t_str, font=f_t)
                        db = hd.textbbox((0, 0), d_str, font=f_d)
                        th_i = max(6, tb[3] - tb[1])
                        dh_i = max(5, db[3] - db[1])
                        gp = max(2, int(box_h * 0.04))
                        top_y = cy - (th_i + gp + dh_i) / 2.0
                        hd.text((cx, top_y + th_i / 2.0), t_str, fill=(*acc_rgb, 255), font=f_t, anchor="mm")
                        hd.text((cx, top_y + th_i + gp + dh_i / 2.0), d_str, fill=(56, 189, 248, 235), font=f_d, anchor="mm")
                    else:
                        hd.text((cx, cy), t_str, fill=(*acc_rgb, 255), font=f_t, anchor="mm")
                else:
                    self._draw_dock_analog_face(hi, hd, cx, cy, r_d, style, now_lt, show_sec, acc_rgb)
            else:
                card_fill = (241, 245, 249, 242) if style == "analog_light" else ((18, 16, 14, 238) if style == "analog_gold" else ((9, 13, 24, 240) if style == "neon_ring" else (18, 25, 42, 232)))
                card_out = (148, 163, 184, 150) if style == "analog_light" else ((212, 175, 55, 165) if style == "analog_gold" else ((34, 211, 238, 185) if style == "neon_ring" else (255, 255, 255, 78)))
                txt_main = (15, 23, 42, 255) if style == "analog_light" else ((245, 215, 118, 255) if style == "analog_gold" else (*acc_rgb, 255))
                txt_sub = (71, 85, 105, 235) if style == "analog_light" else (203, 213, 225, 240)
                hd.rounded_rectangle(box, radius=rad, fill=card_fill, outline=card_out, width=3)
                r_d = max(14, int(box_h * 0.38))
                dial_cx = box[0] + r_d + int(box_h * 0.12)
                self._draw_dock_analog_face(hi, hd, dial_cx, cy, r_d, style, now_lt, show_sec, acc_rgb)
                left_x = dial_cx + r_d + max(8, int(box_h * 0.11))
                avail_w = max(24, box[2] - int(box_h * 0.10) - left_x)
                f_t = _fit_clk_font(box_h * (0.34 if date_disp else 0.42), time_disp, avail_w, max_h=box_h * (0.48 if date_disp else 0.74))
                if date_disp:
                    f_d = _fit_clk_font(box_h * 0.18, date_disp, avail_w, max_h=box_h * 0.28, min_px=8, is_sub=True)
                    tb = hd.textbbox((0, 0), time_disp, font=f_t)
                    db = hd.textbbox((0, 0), date_disp, font=f_d)
                    th_i = max(6, tb[3] - tb[1])
                    dh_i = max(5, db[3] - db[1])
                    gp = max(3, int(box_h * 0.05))
                    top_y = cy - (th_i + gp + dh_i) / 2.0
                    hd.text((left_x, top_y + th_i / 2.0), time_disp, fill=txt_main, font=f_t, anchor="lm")
                    hd.text((left_x, top_y + th_i + gp + dh_i / 2.0), date_disp, fill=txt_sub, font=f_d, anchor="lm")
                else:
                    hd.text((left_x, cy), time_disp, fill=txt_main, font=f_t, anchor="lm")

            img = hi.resize((out_w, out_h), Image.Resampling.LANCZOS)
            self._clock_icon_cache = (key, img, None)
            return img

        # Digital styles (adapt smoothly to 1:1, 4:3, 5:3, and 2:1)
        inner_w = max(20, box_w - int(box_h * 0.16))
        if style == "flip":
            hd.rounded_rectangle(box, radius=rad, fill=(14, 18, 28, 238), outline=(148, 163, 184, 88), width=3)
            hr_part, mn_part = t_str.split(":")[:2]
            gap_x = max(4, int(box_w * 0.04))
            tile_w = int((box_w - int(box_h * 0.18) - gap_x) * 0.48)
            tile_h = int(box_h * (0.54 if date_disp else 0.72))
            tile_y1 = box[1] + int(box_h * 0.09) if date_disp else int(cy - tile_h / 2.0)
            start_x = int(cx - (tile_w * 2 + gap_x) / 2.0)
            f_flip = _fit_clk_font(min(tile_h * 0.70, tile_w * 0.68), "88", tile_w * 0.86, max_h=tile_h * 0.84)
            for idx_p, txt_p in enumerate((hr_part, mn_part)):
                tx1 = start_x + idx_p * (tile_w + gap_x)
                tx2 = tx1 + tile_w
                hd.rounded_rectangle([tx1, tile_y1, tx2, tile_y1 + tile_h], radius=max(5, int(tile_h * 0.16)), fill=(24, 32, 50, 250), outline=(255, 255, 255, 60), width=2)
                hd.text(((tx1 + tx2) / 2.0, tile_y1 + tile_h / 2.0), txt_p, fill=(*acc_rgb, 255), font=f_flip, anchor="mm")
                hd.line([(tx1 + 2, tile_y1 + tile_h // 2), (tx2 - 2, tile_y1 + tile_h // 2)], fill=(8, 11, 18, 220), width=2)
            if date_disp:
                f_d = _fit_clk_font(box_h * 0.18, date_disp, inner_w, max_h=box_h * 0.26, min_px=8, is_sub=True)
                hd.text((cx, box[3] - int(box_h * 0.15)), date_disp, fill=(203, 213, 225, 240), font=f_d, anchor="mm")
        elif style == "glass_split" and is_wide:
            hd.rounded_rectangle(box, radius=rad, fill=(16, 23, 39, 235), outline=(96, 165, 250, 120), width=3)
            bar_x = box[0] + int(box_h * 0.11)
            hd.rounded_rectangle([bar_x, box[1] + int(box_h * 0.18), bar_x + 6, box[3] - int(box_h * 0.18)], radius=3, fill=(56, 189, 248, 245))
            left_x = bar_x + 12
            right_x = box[2] - int(box_h * 0.10)
            split_mid_gap = max(8, int(box_w * 0.05))
            f_t = _fit_clk_font(box_h * (0.42 if not show_sec else 0.32), t_str + s_str, box_w * 0.46, max_h=box_h * 0.78)
            hd.text((left_x, cy), t_str + s_str, fill=(*acc_rgb, 255), font=f_t, anchor="lm")
            if d_wide_str:
                day_u = dias[now_lt.tm_wday].upper()
                mon_u = f"{now_lt.tm_mday} {meses[now_lt.tm_mon - 1]}"
                max_rw = max(20, right_x - (left_x + hd.textlength(t_str + s_str, font=f_t) + split_mid_gap))
                f_day = _fit_clk_font(box_h * 0.20, day_u, min(box_w * 0.32, max_rw), max_h=box_h * 0.34, is_sub=True)
                f_mon = _fit_clk_font(box_h * 0.17, mon_u, min(box_w * 0.32, max_rw), max_h=box_h * 0.30, min_px=8, is_sub=True)
                hd.text((right_x, cy - int(box_h * 0.15)), day_u, fill=(56, 189, 248, 245), font=f_day, anchor="rm")
                hd.text((right_x, cy + int(box_h * 0.16)), mon_u, fill=(203, 213, 225, 240), font=f_mon, anchor="rm")
            elif ampm:
                f_ap = _fit_clk_font(box_h * 0.22, ampm.strip(), box_w * 0.24, max_h=box_h * 0.40, is_sub=True)
                hd.text((right_x, cy), ampm.strip(), fill=(203, 213, 225, 240), font=f_ap, anchor="rm")
        else:
            if style == "neon":
                hd.rounded_rectangle(box, radius=rad, fill=(9, 13, 24, 242), outline=(56, 189, 248, 230), width=4)
                t_col, d_col = (56, 189, 248, 255), (*acc_rgb, 230)
            elif style == "led":
                hd.rounded_rectangle(box, radius=rad, fill=(6, 10, 14, 244), outline=(16, 185, 129, 195), width=3)
                t_col, d_col = (52, 211, 153, 255), (167, 243, 208, 230)
            elif style == "minimal":
                t_col, d_col = (*acc_rgb, 255), (203, 213, 225, 235)
            elif style == "pill":
                pill_b = [box[0], box[1] + int(box_h * 0.10), box[2], box[3] - int(box_h * 0.10)]
                hd.rounded_rectangle(pill_b, radius=int(box_h * 0.34), fill=(0, 120, 212, 86), outline=(56, 189, 248, 225), width=3)
                t_col, d_col = (*acc_rgb, 255), (224, 242, 254, 240)
            else:
                # "cristal" / fallback
                hd.rounded_rectangle(box, radius=rad, fill=(18, 25, 42, 232), outline=(255, 255, 255, 78), width=3)
                alpha_rounded_rect(hi, [box[0] + 4, box[1] + 3, box[2] - 4, int(cy)], radius=max(6, rad - 6), fill=(255, 255, 255, 14))
                hd = ImageDraw.Draw(hi, "RGBA")
                t_col, d_col = (*acc_rgb, 255), (186, 198, 216, 245)

            base_px = int(box_h * (0.38 if is_wide else 0.30) * (0.88 if date_disp else 1.08))
            if show_sec:
                base_px = int(base_px * 0.80)
            if not use_24h:
                base_px = int(base_px * 0.88)
            f_t = _fit_clk_font(max(14, base_px), time_disp, inner_w, max_h=box_h * (0.50 if date_disp else 0.78))
            if date_disp:
                f_d = _fit_clk_font(max(10, int(box_h * (0.20 if is_wide else 0.17))), date_disp, inner_w, max_h=box_h * 0.30, min_px=8, is_sub=True)
                _draw_time_date_pair(cx, f_t, t_col, f_d, d_col, max(3, int(box_h * 0.05)))
            else:
                hd.text((cx, cy), time_disp, fill=t_col, font=f_t, anchor="mm")

        img = hi.resize((out_w, out_h), Image.Resampling.LANCZOS)
        self._clock_icon_cache = (key, img, None)
        return img

    @staticmethod
    def _draw_liquid_droplet(composite, cx, cy, rx, ry, base_rgb, hi_rgb, alpha):
        """Draws a thick, plump, smoothly rounded glossy water-energy teardrop with soft luminous aura."""
        if alpha <= 6 or rx < 2 or ry < 2:
            return
        pad = max(8, int(max(rx, ry) * 0.65))
        bw = int((rx + pad) * 2)
        bh = int((ry + pad) * 2)
        ss = 2
        patch = Image.new("RGBA", (bw * ss, bh * ss), (0, 0, 0, 0))
        pd = ImageDraw.Draw(patch, "RGBA")
        pcx, pcy = bw * ss / 2.0, bh * ss / 2.0
        rxs, rys = rx * ss, ry * ss
        er, eg, eb = base_rgb
        hr, hg, hb = hi_rgb

        # Soft energy halo behind teardrop
        pd.ellipse([pcx - rxs * 1.45, pcy - rys * 1.15, pcx + rxs * 1.45, pcy + rys * 1.25], fill=(er, eg, eb, int(alpha * 0.34)))
        # Rounded bottom bulb + smooth organic top tear cap (zero sharp jagged vertices!)
        bulb_cy = pcy + rys * 0.24
        pd.ellipse([pcx - rxs, bulb_cy - rxs, pcx + rxs, bulb_cy + rxs], fill=(er, eg, eb, int(alpha * 0.94)))
        # Smoothly tapered rounded neck using stacked overlapping circles -> super fluid organic teardrop
        for step_k in range(1, 7):
            frac = step_k / 6.0
            nr = max(2.0, rxs * (1.0 - frac * 0.78) ** 0.85)
            ny = bulb_cy - rys * 1.18 * frac
            pd.ellipse([pcx - nr, ny - nr, pcx + nr, ny + nr], fill=(er, eg, eb, int(alpha * 0.94)))
        # Inner bright electric-cyan energy core
        pd.ellipse([pcx - rxs * 0.68, bulb_cy - rxs * 0.68, pcx + rxs * 0.68, bulb_cy + rxs * 0.68], fill=(hr, hg, 255, int(alpha * 0.78)))
        # Glossy white curved specular crescent highlight
        sp_r = max(2.0, rxs * 0.30)
        pd.ellipse([pcx - rxs * 0.45 - sp_r, bulb_cy - rxs * 0.22 - sp_r, pcx - rxs * 0.45 + sp_r, bulb_cy - rxs * 0.22 + sp_r], fill=(245, 252, 255, min(255, int(alpha * 0.96))))

        soft = patch.filter(ImageFilter.GaussianBlur(radius=1.2))
        patch = Image.alpha_composite(soft, patch)
        small = patch.resize((bw, bh), Image.Resampling.LANCZOS)
        composite.alpha_composite(small, (int(cx - bw // 2), int(cy - bh // 2)))

    @staticmethod
    def _draw_rounded_orb(composite, cx, cy, r, base_rgb, hi_rgb, alpha):
        """Draws a glossy rounded water-energy bead with soft cyan-blue aura & white specular dot."""
        if alpha <= 6 or r < 1.5:
            return
        er, eg, eb = base_rgb
        hr, hg, hb = hi_rgb
        ri = max(2, int(round(r)))
        alpha_ellipse(composite, [cx - ri - 3, cy - ri - 3, cx + ri + 3, cy + ri + 3], fill=(er, eg, eb, int(alpha * 0.42)))
        alpha_ellipse(composite, [cx - ri, cy - ri, cx + ri, cy + ri], fill=(er, eg, eb, int(alpha * 0.92)), outline=(hr, hg, 255, min(255, int(alpha))), width=1)
        inner_r = max(1, int(ri * 0.52))
        alpha_ellipse(composite, [cx - inner_r, cy - inner_r, cx + inner_r, cy + inner_r], fill=(hr, hg, 255, int(alpha * 0.85)))
        sp = max(1, int(ri * 0.32))
        alpha_ellipse(composite, [cx - int(ri * 0.35) - sp, cy - int(ri * 0.35) - sp, cx - int(ri * 0.35) + sp, cy - int(ri * 0.35) + sp], fill=(250, 254, 255, min(255, int(alpha * 0.95))))

    @staticmethod
    def _rounded_polygon_pts(corners, radius, steps_per_corner=10):
        """Builds a smooth closed polyline with quadratic-Bezier rounded corners."""
        n = len(corners)
        pts = []
        for i in range(n):
            p_prev = corners[(i - 1) % n]
            p_cur = corners[i]
            p_next = corners[(i + 1) % n]
            v1x, v1y = p_prev[0] - p_cur[0], p_prev[1] - p_cur[1]
            v2x, v2y = p_next[0] - p_cur[0], p_next[1] - p_cur[1]
            l1 = math.hypot(v1x, v1y) or 1.0
            l2 = math.hypot(v2x, v2y) or 1.0
            d = min(float(radius), l1 * 0.42, l2 * 0.42)
            ax, ay = p_cur[0] + (v1x / l1) * d, p_cur[1] + (v1y / l1) * d
            bx, by = p_cur[0] + (v2x / l2) * d, p_cur[1] + (v2y / l2) * d
            for st in range(steps_per_corner + 1):
                t = st / float(steps_per_corner)
                mt = 1.0 - t
                px = mt * mt * ax + 2.0 * mt * t * p_cur[0] + t * t * bx
                py = mt * mt * ay + 2.0 * mt * t * p_cur[1] + t * t * by
                pts.append((px, py))
        return pts

    @staticmethod
    def _resample_closed_polyline(pts, step=4.0):
        """Resamples a closed polygon perimeter at uniform arc-length intervals."""
        out = []
        n = len(pts)
        if n < 2:
            return pts
        for i in range(n):
            x1, y1 = pts[i]
            x2, y2 = pts[(i + 1) % n]
            seg = math.hypot(x2 - x1, y2 - y1)
            if seg < 0.5:
                continue
            k = max(1, int(seg / max(1.0, step)))
            for j in range(k):
                t = j / float(k)
                out.append((x1 + (x2 - x1) * t, y1 + (y2 - y1) * t))
        return out

    def _render_composite_dock(self):
        win_w = getattr(self, "dock_w", self.canvas.winfo_width())
        win_h = getattr(self, "dock_h", self.canvas.winfo_height())
        if win_w <= 1 or win_h <= 1:
            return

        base_size = self.config_mgr.get("appearance", "base_icon_size", 48)
        spacing = self.config_mgr.get("appearance", "icon_spacing", 10)
        pad_x = self.config_mgr.get("appearance", "dock_padding_x", 16)
        pad_y = self.config_mgr.get("appearance", "dock_padding_y", 8)
        bg_scale = max(0.4, min(1.5, float(self.config_mgr.get("appearance", "dock_bg_scale", 1.0) or 1.0)))
        bg_tilt = max(0, min(40, int(self.config_mgr.get("appearance", "dock_bg_tilt", 0) or 0)))
        eff_pad_x = max(8, int(pad_x * (0.75 + 0.25 * bg_scale)))
        corner_radius = self.config_mgr.get("appearance", "corner_radius", 20)
        bg_hex = self.config_mgr.get("appearance", "bg_color", "#181a20")
        bg_opacity = float(self.config_mgr.get("appearance", "bg_opacity", 0.82))
        border_enabled = bool(self.config_mgr.get("appearance", "border_enabled", True))
        border_hex = self.config_mgr.get("appearance", "border_color", "#ffffff")
        border_opacity = float(self.config_mgr.get("appearance", "border_opacity", 0.18))
        border_w = max(1, min(6, int(self.config_mgr.get("appearance", "border_width", 1) or 1)))
        border_style = (self.config_mgr.get("appearance", "border_style", "solid") or "solid").lower()
        pos = self.config_mgr.get("general", "position", "bottom")
        edge_offset = int(self.config_mgr.get("appearance", "edge_offset", 6))

        # Create 32-bit transparent RGBA surface (RGBA draw mode avoids punching alpha cutouts)
        composite = Image.new("RGBA", (win_w, win_h), (0, 0, 0, 0))
        draw = ImageDraw.Draw(composite, "RGBA")

        # Calculate width of all items
        num_items = len(self.items)
        if num_items == 0:
            # Empty dock notice
            return

        f_widths = [float(self.current_sizes[i]) * self._item_aspect(self.items[i]) for i in range(num_items)]
        total_content_w = sum(f_widths) + (float(spacing) * max(0, num_items - 1))
        max_zoom = float(self.config_mgr.get("appearance", "max_zoom", 1.7))
        wave_radius = max(24.0, float(self.config_mgr.get("appearance", "wave_radius", 140)))
        _, rest_content_w, eff_radius, zooms, wave_extra = self._wave_layout(base_size, spacing, max_zoom, wave_radius)
        pill_content_w = rest_content_w + wave_extra * self._pill_hover_blend
        dock_pill_h = max(18, int(round((base_size + (pad_y * 2)) * bg_scale)))
        tilt_inset = int(round(min(dock_pill_h * 0.72, pill_content_w * 0.16) * (bg_tilt / 40.0))) if bg_tilt > 0 else 0
        dock_pill_w = int(round(pill_content_w + (eff_pad_x * 2) + (tilt_inset * 2)))

        # Center pill horizontally with symmetric rounding
        pill_x1 = int(round((win_w - dock_pill_w) * 0.5))
        pill_x2 = pill_x1 + dock_pill_w
        
        # Position pill vertically
        label_reserve = 30 if self.config_mgr.get("appearance", "show_labels", True) else 4
        if pos == "bottom":
            pill_y2 = win_h
            pill_y1 = pill_y2 - dock_pill_h
        else: # top or lateral
            pill_y1 = label_reserve
            pill_y2 = pill_y1 + dock_pill_h

        # Hit-testable dropzone halo when dragging (prevents UpdateLayeredWindow alpha==0 DragLeave drops)
        drag_halo = getattr(self, "is_dragging_item", False) or getattr(self, "_external_drag_active", False)
        if drag_halo:
            dz_x1 = max(0, pill_x1 - 24)
            dz_y1 = max(2, pill_y1 - 18)
            dz_x2 = min(win_w, pill_x2 + 24)
            dz_y2 = min(win_h, pill_y2 + 4)
            draw.rounded_rectangle(
                [dz_x1, dz_y1, dz_x2, dz_y2],
                radius=corner_radius + 6,
                fill=(59, 130, 246, 12),
                outline=(96, 165, 250, 150),
                width=2
            )

        # Draw 2x Supersampled Antialiased macOS Glass Rounded Pill or 3D Perspective Shelf (cached)
        bg_rgb = hex_to_rgb(bg_hex)
        bg_rgba = (*bg_rgb, max(4, int(255 * bg_opacity)))
        border_rgb = hex_to_rgb(border_hex)
        border_rgba = (*border_rgb, int(255 * border_opacity))
        round_all = bool(self.config_mgr.get("appearance", "round_all_corners", True))
        self.pill_bounds = (pill_x1, pill_y1, pill_x2, pill_y2)

        pill_w_int = max(4, pill_x2 - pill_x1)
        pill_h_int = max(4, pill_y2 - pill_y1)
        flat_mode = "all"
        if not round_all and edge_offset == 0:
            if pos == "bottom":
                flat_mode = "flat_bottom"
            elif pos == "top":
                flat_mode = "flat_top"

        pill_key = (pill_w_int, pill_h_int, corner_radius, bg_rgba, border_enabled, border_rgba, border_w, border_style, flat_mode, tilt_inset, pos)
        pill_img = self._pill_cache.get(pill_key)
        can_9slice = (tilt_inset == 0 and border_style in ("solid", "double", "neon"))
        if pill_img is None and can_9slice:
            cap_w = max(8, min(corner_radius, pill_h_int // 2) + 6)
            if pill_w_int >= cap_w * 2 + 2:
                tmpl_w = cap_w * 2 + 8
                s_key = (pill_h_int, corner_radius, bg_rgba, border_enabled, border_rgba, border_w, border_style, flat_mode, cap_w)
                tmpl = self._pill_9slice_cache.get(s_key)
                if tmpl is None:
                    while len(self._pill_9slice_cache) >= 4:
                        self._pill_9slice_cache.popitem(last=False)
                    ss = 2
                    hi_w, hi_h = tmpl_w * ss, pill_h_int * ss
                    hi_r = min(corner_radius * ss, hi_h // 2, hi_w // 2)
                    hi = Image.new("RGBA", (hi_w, hi_h), (0, 0, 0, 0))
                    hd = ImageDraw.Draw(hi)
                    if flat_mode == "flat_bottom":
                        rect_pts = [0, 0, hi_w - 1, hi_h + hi_r]
                    elif flat_mode == "flat_top":
                        rect_pts = [0, -hi_r, hi_w - 1, hi_h - 1]
                    else:
                        rect_pts = [0, 0, hi_w - 1, hi_h - 1]
                    hd.rounded_rectangle(rect_pts, radius=hi_r, fill=bg_rgba)
                    if border_enabled and border_rgba[3] > 2:
                        bw_hi = border_w * ss
                        pad_b = max(1, bw_hi // 2)
                        b_pts = [rect_pts[0] + pad_b, rect_pts[1] + pad_b, rect_pts[2] - pad_b, rect_pts[3] - pad_b]
                        if border_style == "neon":
                            glow_a = max(15, int(border_rgba[3] * 0.35))
                            hd.rounded_rectangle(b_pts, radius=max(4, hi_r - pad_b), outline=(border_rgb[0], border_rgb[1], border_rgb[2], glow_a), width=bw_hi * 3)
                            hd.rounded_rectangle(b_pts, radius=max(4, hi_r - pad_b), outline=border_rgba, width=bw_hi)
                        elif border_style == "double":
                            w1 = max(2, bw_hi // 2)
                            hd.rounded_rectangle(b_pts, radius=max(4, hi_r - pad_b), outline=border_rgba, width=w1)
                            ins = bw_hi + ss * 3
                            in_pts = [b_pts[0] + ins, b_pts[1] + ins, b_pts[2] - ins, b_pts[3] - ins]
                            if in_pts[2] > in_pts[0] + 20 and in_pts[3] > in_pts[1] + 20:
                                hd.rounded_rectangle(in_pts, radius=max(4, hi_r - pad_b - ins), outline=border_rgba, width=w1)
                        else:
                            hd.rounded_rectangle(b_pts, radius=max(4, hi_r - pad_b), outline=border_rgba, width=bw_hi)
                    tmpl = hi.resize((tmpl_w, pill_h_int), Image.Resampling.LANCZOS)
                    self._pill_9slice_cache[s_key] = tmpl
                else:
                    self._pill_9slice_cache.move_to_end(s_key)
                mid_w = pill_w_int - cap_w * 2
                left_c = tmpl.crop((0, 0, cap_w, pill_h_int))
                mid_c = tmpl.crop((cap_w, 0, cap_w + 4, pill_h_int)).resize((mid_w, pill_h_int), Image.Resampling.NEAREST)
                right_c = tmpl.crop((tmpl_w - cap_w, 0, tmpl_w, pill_h_int))
                pill_img = Image.new("RGBA", (pill_w_int, pill_h_int), (0, 0, 0, 0))
                pill_img.paste(left_c, (0, 0))
                pill_img.paste(mid_c, (cap_w, 0))
                pill_img.paste(right_c, (cap_w + mid_w, 0))
                del mid_c
        if pill_img is None:
            ss = 2
            hi_w, hi_h = pill_w_int * ss, pill_h_int * ss
            hi_r = min(corner_radius * ss, hi_h // 2, hi_w // 2)
            hi = Image.new("RGBA", (hi_w, hi_h), (0, 0, 0, 0))
            hd = ImageDraw.Draw(hi)
            if tilt_inset > 0:
                hi_ins = min(tilt_inset * ss, hi_w // 4)
                if pos == "top":
                    outer_corners = [
                        (0, 0), (hi_w - 1, 0),
                        (hi_w - 1 - hi_ins, hi_h - 1), (hi_ins, hi_h - 1)
                    ]
                else:
                    outer_corners = [
                        (hi_ins, 0), (hi_w - 1 - hi_ins, 0),
                        (hi_w - 1, hi_h - 1), (0, hi_h - 1)
                    ]
                poly_pts = self._rounded_polygon_pts(outer_corners, hi_r, steps_per_corner=10)
                hd.polygon(poly_pts, fill=bg_rgba)
                # Subtle 3D glass depth rim along the wider front edge
                lip_a = max(14, min(90, int(bg_rgba[3] * 0.24)))
                if pos == "top":
                    hd.line([(hi_r // 2, ss * 2), (hi_w - hi_r // 2, ss * 2)], fill=(255, 255, 255, lip_a), width=ss * 2)
                else:
                    hd.line([(hi_r // 2, hi_h - ss * 2), (hi_w - hi_r // 2, hi_h - ss * 2)], fill=(255, 255, 255, lip_a), width=ss * 2)
                if border_enabled and border_rgba[3] > 2:
                    bw_hi = border_w * ss
                    pad_b = max(1, bw_hi // 2)
                    if pos == "top":
                        b_corners = [
                            (pad_b, pad_b), (hi_w - 1 - pad_b, pad_b),
                            (hi_w - 1 - hi_ins - pad_b, hi_h - 1 - pad_b), (hi_ins + pad_b, hi_h - 1 - pad_b)
                        ]
                    else:
                        b_corners = [
                            (hi_ins + pad_b, pad_b), (hi_w - 1 - hi_ins - pad_b, pad_b),
                            (hi_w - 1 - pad_b, hi_h - 1 - pad_b), (pad_b, hi_h - 1 - pad_b)
                        ]
                    b_poly = self._rounded_polygon_pts(b_corners, max(4, hi_r - pad_b), steps_per_corner=10)
                    closed_b = b_poly + [b_poly[0]]
                    if border_style == "neon":
                        glow_a = max(15, int(border_rgba[3] * 0.35))
                        hd.line(closed_b, fill=(border_rgb[0], border_rgb[1], border_rgb[2], glow_a), width=bw_hi * 3, joint="curve")
                        hd.line(closed_b, fill=border_rgba, width=bw_hi, joint="curve")
                    elif border_style == "double":
                        w1 = max(2, bw_hi // 2)
                        hd.line(closed_b, fill=border_rgba, width=w1, joint="curve")
                        ins = bw_hi + ss * 3
                        if hi_w - 2 * (hi_ins + ins) > 24 and hi_h - 2 * ins > 16:
                            if pos == "top":
                                in_c = [(ins, ins), (hi_w - 1 - ins, ins), (hi_w - 1 - hi_ins - ins, hi_h - 1 - ins), (hi_ins + ins, hi_h - 1 - ins)]
                            else:
                                in_c = [(hi_ins + ins, ins), (hi_w - 1 - hi_ins - ins, ins), (hi_w - 1 - ins, hi_h - 1 - ins), (ins, hi_h - 1 - ins)]
                            in_poly = self._rounded_polygon_pts(in_c, max(4, hi_r - pad_b - ins), steps_per_corner=8)
                            hd.line(in_poly + [in_poly[0]], fill=border_rgba, width=w1, joint="curve")
                    elif border_style in ("dashed", "dotted"):
                        u_pts = self._resample_closed_polyline(b_poly, step=4.0)
                        if border_style == "dashed":
                            dash_on, dash_off = 5, 4
                            cyc = dash_on + dash_off
                            for idx_p in range(len(u_pts)):
                                if (idx_p % cyc) < dash_on:
                                    hd.line([u_pts[idx_p], u_pts[(idx_p + 1) % len(u_pts)]], fill=border_rgba, width=bw_hi)
                        else:
                            step_d = max(3, int(bw_hi * 1.45))
                            rad_d = max(2, bw_hi // 2)
                            for idx_p in range(0, len(u_pts), step_d):
                                px_d, py_d = u_pts[idx_p]
                                hd.ellipse([px_d - rad_d, py_d - rad_d, px_d + rad_d, py_d + rad_d], fill=border_rgba)
                    else:
                        hd.line(closed_b, fill=border_rgba, width=bw_hi, joint="curve")
            else:
                if flat_mode == "flat_bottom":
                    rect_pts = [0, 0, hi_w - 1, hi_h + hi_r]
                elif flat_mode == "flat_top":
                    rect_pts = [0, -hi_r, hi_w - 1, hi_h - 1]
                else:
                    rect_pts = [0, 0, hi_w - 1, hi_h - 1]
                hd.rounded_rectangle(rect_pts, radius=hi_r, fill=bg_rgba)
                if border_enabled and border_rgba[3] > 2:
                    bw_hi = border_w * ss
                    pad_b = max(1, bw_hi // 2)
                    b_pts = [rect_pts[0] + pad_b, rect_pts[1] + pad_b, rect_pts[2] - pad_b, rect_pts[3] - pad_b]
                    if border_style == "neon":
                        glow_a = max(15, int(border_rgba[3] * 0.35))
                        hd.rounded_rectangle(b_pts, radius=max(4, hi_r - pad_b), outline=(border_rgb[0], border_rgb[1], border_rgb[2], glow_a), width=bw_hi * 3)
                        hd.rounded_rectangle(b_pts, radius=max(4, hi_r - pad_b), outline=border_rgba, width=bw_hi)
                    elif border_style == "double":
                        w1 = max(2, bw_hi // 2)
                        hd.rounded_rectangle(b_pts, radius=max(4, hi_r - pad_b), outline=border_rgba, width=w1)
                        ins = bw_hi + ss * 3
                        in_pts = [b_pts[0] + ins, b_pts[1] + ins, b_pts[2] - ins, b_pts[3] - ins]
                        if in_pts[2] > in_pts[0] + 20 and in_pts[3] > in_pts[1] + 20:
                            hd.rounded_rectangle(in_pts, radius=max(4, hi_r - pad_b - ins), outline=border_rgba, width=w1)
                    elif border_style in ("dashed", "dotted"):
                        pts = self._rounded_rect_perimeter_pts(b_pts[0], b_pts[1], b_pts[2], b_pts[3], max(4, hi_r - pad_b), step=4.0)
                        if border_style == "dashed":
                            dash_on, dash_off = 5, 4
                            cyc = dash_on + dash_off
                            for idx_p in range(len(pts)):
                                if (idx_p % cyc) < dash_on and idx_p + 1 < len(pts):
                                    hd.line([pts[idx_p], pts[idx_p + 1]], fill=border_rgba, width=bw_hi)
                        else:
                            step_d = max(3, int(bw_hi * 1.45))
                            rad_d = max(2, bw_hi // 2)
                            for idx_p in range(0, len(pts), step_d):
                                px_d, py_d = pts[idx_p]
                                hd.ellipse([px_d - rad_d, py_d - rad_d, px_d + rad_d, py_d + rad_d], fill=border_rgba)
                    else:
                        hd.rounded_rectangle(b_pts, radius=max(4, hi_r - pad_b), outline=border_rgba, width=bw_hi)
            pill_img = hi.resize((pill_w_int, pill_h_int), Image.Resampling.LANCZOS)
        if pill_key in self._pill_cache:
            self._pill_cache.move_to_end(pill_key)
        else:
            image_bytes = pill_img.width * pill_img.height * 4
            if image_bytes <= 2 * 1024 * 1024:
                if can_9slice:
                    self._pill_cache.clear()
                while self._pill_cache and (len(self._pill_cache) >= 8 or sum(im.width * im.height * 4 for im in self._pill_cache.values()) + image_bytes > 2 * 1024 * 1024):
                    self._pill_cache.popitem(last=False)
                self._pill_cache[pill_key] = pill_img

        if drag_halo:
            composite.alpha_composite(pill_img, (pill_x1, pill_y1))
        else:
            composite.paste(pill_img, (pill_x1, pill_y1))

        # Draw Items (Icons and Separators) using pure-float center coordinates for zero step jitter
        self.item_rects = []
        pill_left_x = (win_w - pill_content_w) * 0.5
        slack = pill_content_w - total_content_w
        wave_cx = getattr(self, "_wave_cursor_x", None)
        if wave_cx is not None and self._wave_hover_blend > 0.001 and slack > 0.0:
            rest_start = (win_w - rest_content_w) * 0.5
            rest_end = rest_start + rest_content_w
            left_missing = max(0.0, (rest_start + eff_radius) - wave_cx)
            right_missing = max(0.0, wave_cx - (rest_end - eff_radius))
            tot_missing = left_missing + right_missing
            left_frac = (left_missing / tot_missing) if tot_missing > 1e-3 else 0.5
            f_cur_x = pill_left_x + slack * left_frac
        else:
            f_cur_x = (win_w - total_content_w) * 0.5
        eff_dur = self._launch_effect_duration()
        eff_rgb = hex_to_rgb(self.config_mgr.get("appearance", "launch_effect_color", "#0078d4"))
        er, eg, eb = eff_rgb
        er_hi, eg_hi, eb_hi = min(255, er + 55), min(255, eg + 115), min(255, eb + 45)
        now_eff = time.monotonic()
        overlays = []

        # Rest baseline adapts cleanly to independent dock_bg_scale without changing icon sizes
        rest_pad_v = max(4, (dock_pill_h - int(base_size)) // 2)
        running_dots = self._running_indicators() if self.config_mgr.get("appearance", "show_running_indicators", True) else ()
        for i, it in enumerate(self.items):
            f_size = float(self.current_sizes[i]) if i < len(self.current_sizes) else float(base_size)
            if abs(f_size - base_size) < 0.25:
                f_size = float(base_size)
            size = max(12, int(round(f_size)))
            f_item_w = f_widths[i]
            item_w = max(4, int(round(f_item_w)))
            f_icx = f_cur_x + f_item_w * 0.5
            cur_x = int(round(f_cur_x))
            it_type = it.get("type", "app")
            it_id = it.get("id")

            # On bottom dock, align items to bottom baseline so only the icon expands UPWARDS
            if pos == "bottom":
                baseline_bottom = pill_y2 - rest_pad_v
                item_y = baseline_bottom - f_size
            elif pos == "top":
                baseline_top = pill_y1 + rest_pad_v
                item_y = baseline_top
            else:
                item_y = pill_y1 + (dock_pill_h - f_size) * 0.5

            # Launch Effects (Water/Energy Droplet, Classic Bounce, Neon Pulse, Levitation, Elastic Pop)
            active_eff = None
            p_eff = 0.0
            decay = 0.0
            eff_scale = 1.0
            bounce_dy = 0.0
            b_entry = self.bouncing_items.get(it_id)
            if b_entry is not None:
                b_start, b_eff = b_entry
                if b_start is None:
                    b_start = now_eff
                    self.bouncing_items[it_id] = (b_start, b_eff)
                p_eff = (now_eff - b_start) / max(0.12, eff_dur)
                if 0.0 <= p_eff < 1.0 and b_eff != "ninguno":
                    active_eff = b_eff
                    decay = max(0.0, 1.0 - p_eff)
                    if b_eff == "rebote":
                        bounce_dy = -abs(math.sin(p_eff * math.pi * 3.0)) * (base_size * 0.44) * (decay ** 1.15)
                        eff_scale = 1.0 + 0.08 * math.cos(p_eff * math.pi * 6.0) * decay
                    elif b_eff == "gota_energia":
                        # Phase 1 drop impact at p=0.26 -> gentle elastic liquid cushion dip + rise
                        if p_eff >= 0.22:
                            sp_p = (p_eff - 0.22) / 0.78
                            bounce_dy = math.sin(sp_p * math.pi * 2.0) * (base_size * 0.10) * ((1.0 - sp_p) ** 1.2)
                            eff_scale = 1.0 + 0.09 * math.sin(sp_p * math.pi * 2.5) * (1.0 - sp_p)
                    elif b_eff == "gota_rebote":
                        if p_eff >= 0.20:
                            sp_p = (p_eff - 0.20) / 0.80
                            bounce_dy = -abs(math.sin(sp_p * math.pi * 3.0)) * (base_size * 0.42) * ((1.0 - sp_p) ** 1.1)
                            eff_scale = 1.0 + 0.08 * math.sin(sp_p * math.pi * 3.0) * (1.0 - sp_p)
                    elif b_eff == "pulso_neon":
                        eff_scale = 1.0 + 0.16 * math.sin(p_eff * math.pi * 2.0) * decay
                        bounce_dy = -math.sin(p_eff * math.pi) * (base_size * 0.14)
                    elif b_eff == "levitacion":
                        bounce_dy = -math.sin(p_eff * math.pi) * (base_size * 0.36)
                    elif b_eff == "pop_elastico":
                        eff_scale = 1.0 + 0.24 * math.sin(p_eff * math.pi * 2.2) * (decay ** 1.1)
                        bounce_dy = -math.sin(p_eff * math.pi) * (base_size * 0.16) * decay
                else:
                    self.bouncing_items.pop(it_id, None)

            if pos == "top":
                item_y = min(win_h - size - 2, item_y - bounce_dy)
            else:
                item_y = max(2, item_y + bounce_dy)

            if it_type == "separator":
                sep_hex = self.config_mgr.get("appearance", "separator_color", "#ffffff") or "#ffffff"
                sep_rgb = hex_to_rgb(sep_hex)
                sep_op = float(self.config_mgr.get("appearance", "separator_opacity", 0.28) if self.config_mgr.get("appearance", "separator_opacity", None) is not None else 0.28)
                sep_rgba = (*sep_rgb, max(12, min(255, int(255 * sep_op))))
                sep_w = max(1, min(6, int(self.config_mgr.get("appearance", "separator_width", 2) or 2)))
                sep_st = (self.config_mgr.get("appearance", "separator_style", "solid") or "solid").lower()
                sep_h = int(dock_pill_h * 0.58)
                sy1 = pill_y1 + (dock_pill_h - sep_h) // 2
                sy2 = sy1 + sep_h
                sx = int(round(f_icx))
                if sep_st == "dashed":
                    y_c = sy1
                    while y_c < sy2:
                        y_e = min(sy2, y_c + 6)
                        alpha_line(composite, [(sx, y_c), (sx, y_e)], fill=sep_rgba, width=sep_w)
                        y_c += 10
                elif sep_st == "dotted":
                    y_c = sy1 + 2
                    rad_s = max(1, sep_w // 2 + 1)
                    while y_c <= sy2 - 2:
                        alpha_ellipse(composite, [sx - rad_s, y_c - rad_s, sx + rad_s, y_c + rad_s], fill=sep_rgba)
                        y_c += max(6, rad_s * 3)
                elif sep_st == "double":
                    off = max(2, sep_w)
                    alpha_line(composite, [(sx - off, sy1), (sx - off, sy2)], fill=sep_rgba, width=max(1, sep_w // 2 + 1))
                    alpha_line(composite, [(sx + off, sy1), (sx + off, sy2)], fill=sep_rgba, width=max(1, sep_w // 2 + 1))
                elif sep_st == "glow":
                    alpha_line(composite, [(sx, sy1), (sx, sy2)], fill=(*sep_rgb, max(18, int(sep_rgba[3] * 0.35))), width=sep_w + 6)
                    alpha_line(composite, [(sx, sy1), (sx, sy2)], fill=sep_rgba, width=sep_w)
                else:
                    alpha_line(composite, [(sx, sy1), (sx, sy2)], fill=sep_rgba, width=sep_w)
                self.item_rects.append((cur_x, pill_y1, cur_x + item_w, pill_y2))
            else:
                icx = int(round(f_icx))
                icy = int(round(item_y + f_size * 0.5))
                floor_y = int(pill_y2 - 5 if pos == "bottom" else pill_y1 + 5)

                # Under-icon fluid water-energy splash waves / rounded orbital aurora / volumetric beam
                if active_eff in ("gota_energia", "gota_rebote"):
                    # Phase 2 starts smoothly right as the thick falling droplet impacts (p >= 0.20)
                    if p_eff >= 0.20:
                        sp_t = min(1.0, (p_eff - 0.20) / 0.80)
                        sp_ease = 1.0 - (1.0 - sp_t) ** 3
                        sp_dec = (1.0 - sp_t) ** 1.15
                        # 1) Smooth layered radial water-energy bloom pool beneath icon
                        for bloom_m, bloom_a in ((1.05, 42), (0.78, 74), (0.54, 115)):
                            br = int(size * (0.42 + 0.32 * math.sin(sp_t * math.pi)) * bloom_m)
                            alpha_ellipse(composite, [icx - br, icy - br, icx + br, icy + br], fill=(er, eg, eb, int(bloom_a * sp_dec)))
                        # 2) Three ultra-fluid 3D concentric liquid-energy waves across dock floor
                        for rw_i, dly in enumerate((0.0, 0.14, 0.29)):
                            if sp_t >= dly:
                                lp = min(1.0, (sp_t - dly) / max(0.1, 1.0 - dly))
                                l_ease = 1.0 - (1.0 - lp) ** 2.6
                                ld = (1.0 - lp) ** 1.05
                                rx_f = int(size * (0.32 + 1.52 * l_ease))
                                ry_f = max(6, int(rx_f * 0.27))
                                ra_glow = int((145 - rw_i * 22) * ld)
                                ra_mid = int((238 - rw_i * 28) * ld)
                                ra_hi = int((255 - rw_i * 30) * ld)
                                if ra_mid > 8:
                                    # Soft wide outer energy glow + lush Outlook-blue body + crisp cyan-white rounded crest
                                    alpha_ellipse(composite, [icx - rx_f, floor_y - ry_f, icx + rx_f, floor_y + ry_f], outline=(er, eg, eb, ra_glow), width=10 if rw_i == 0 else 7)
                                    alpha_ellipse(composite, [icx - rx_f, floor_y - ry_f, icx + rx_f, floor_y + ry_f], fill=(er, eg, eb, int(46 * ld)) if rw_i == 0 else None, outline=(er, eg, eb, ra_mid), width=5 if rw_i == 0 else 4)
                                    alpha_ellipse(composite, [icx - rx_f + 2, floor_y - ry_f + 1, icx + rx_f - 2, floor_y + ry_f - 1], outline=(er_hi, eg_hi, 255, ra_hi), width=2)
                        # 3) Organic rounded back splash cushion (overlapping rounded liquid domes, zero sharp spikes)
                        if sp_t < 0.78:
                            dome_p = sp_t / 0.78
                            dome_rise = math.sin(dome_p * math.pi)
                            dome_a = int(200 * (1.0 - dome_p * 0.72))
                            for lobe_x, lobe_r_m, lobe_h_m in ((-0.46, 0.24, 0.36), (-0.24, 0.28, 0.46), (0.0, 0.30, 0.42), (0.24, 0.28, 0.46), (0.46, 0.24, 0.36)):
                                lx = int(icx + lobe_x * size * (0.8 + 0.55 * dome_p))
                                ly = int(floor_y - size * lobe_h_m * dome_rise)
                                lr = max(4, int(size * lobe_r_m * (0.65 + 0.45 * dome_rise)))
                                alpha_ellipse(composite, [lx - lr, ly - lr, lx + lr, ly + lr], fill=(er, eg, eb, int(dome_a * 0.58)), outline=(er_hi, eg_hi, 255, int(dome_a * 0.92)), width=2)
                elif active_eff == "pulso_neon":
                    pulse = math.sin(p_eff * math.pi)
                    e_out = 1.0 - (1.0 - p_eff) ** 2.4
                    for r_m, a_m in ((0.96, 46), (0.72, 82), (0.50, 120)):
                        rr = int(size * (r_m + 0.26 * pulse))
                        alpha_ellipse(composite, [icx - rr, icy - rr, icx + rr, icy + rr], fill=(er, eg, eb, int(a_m * decay)))
                    ang_s = int((e_out * 480) % 360)
                    r_orb = int(size * (0.58 + 0.28 * e_out))
                    draw.arc([icx - r_orb, icy - r_orb, icx + r_orb, icy + r_orb], start=ang_s, end=ang_s + 135, fill=(er, eg, eb, int(190 * decay)), width=7)
                    draw.arc([icx - r_orb, icy - r_orb, icx + r_orb, icy + r_orb], start=ang_s + 6, end=ang_s + 128, fill=(er_hi, eg_hi, 255, int(245 * decay)), width=3)
                    draw.arc([icx - r_orb, icy - r_orb, icx + r_orb, icy + r_orb], start=ang_s + 180, end=ang_s + 315, fill=(er, eg, eb, int(170 * decay)), width=6)
                    draw.arc([icx - r_orb, icy - r_orb, icx + r_orb, icy + r_orb], start=ang_s + 186, end=ang_s + 308, fill=(255, 255, 255, int(225 * decay)), width=2)
                elif active_eff == "levitacion":
                    lift_s = math.sin(p_eff * math.pi)
                    pad_rx = int(size * (0.52 + 0.22 * lift_s))
                    pad_ry = max(5, int(size * 0.15))
                    beam_w = max(9, int(size * 0.36 * lift_s))
                    top_b, bot_b = min(icy, floor_y), max(icy, floor_y)
                    if bot_b - top_b > 4:
                        alpha_rounded_rect(composite, [icx - beam_w - 4, top_b, icx + beam_w + 4, bot_b], radius=beam_w + 4, fill=(er, eg, eb, int(42 * lift_s)))
                        alpha_rounded_rect(composite, [icx - beam_w, top_b, icx + beam_w, bot_b], radius=beam_w, fill=(er_hi, eg_hi, 255, int(68 * lift_s)))
                        for ring_off in (0.0, 0.5):
                            ry_l = int(bot_b - (bot_b - top_b) * ((p_eff * 1.8 + ring_off) % 1.0))
                            alpha_ellipse(composite, [icx - beam_w - 5, ry_l - 4, icx + beam_w + 5, ry_l + 4], outline=(er_hi, eg_hi, 255, int(215 * lift_s)), width=3)
                    alpha_ellipse(composite, [icx - pad_rx, floor_y - pad_ry, icx + pad_rx, floor_y + pad_ry], fill=(er, eg, eb, int(155 * lift_s)), outline=(er_hi, eg_hi, 255, int(235 * lift_s)), width=3)
                elif active_eff == "pop_elastico":
                    e_out = 1.0 - (1.0 - p_eff) ** 2.6
                    r_fl = int(size * (0.52 + 0.36 * e_out))
                    alpha_ellipse(composite, [icx - r_fl, icy - r_fl, icx + r_fl, icy + r_fl], fill=(er, eg, eb, int(92 * decay)))
                    r_sw = int(size * (0.36 + 1.05 * e_out))
                    alpha_ellipse(composite, [icx - r_sw, icy - r_sw, icx + r_sw, icy + r_sw], outline=(er, eg, eb, int(195 * decay)), width=6)
                    alpha_ellipse(composite, [icx - r_sw + 2, icy - r_sw + 2, icx + r_sw - 2, icy + r_sw - 2], outline=(er_hi, eg_hi, 255, int(235 * decay)), width=2)
                elif active_eff == "rebote":
                    sh_rx = max(7, int(size * (0.42 - 0.16 * min(1.0, abs(bounce_dy) / max(1.0, base_size * 0.4)))))
                    alpha_ellipse(composite, [icx - sh_rx, floor_y - 4, icx + sh_rx, floor_y + 4], fill=(0, 0, 0, int(125 * decay)))

                # App / Group / Action / Battery / Clock icon rendering
                if it_type == "battery":
                    bat_info = self._get_battery_cached()
                    bat_st = self.config_mgr.get("appearance", "dock_battery_style", "ring")
                    icon_img = self._get_battery_icon_img(size, bat_info, bat_st)
                    draw_sz = max(12, int(round(f_size * eff_scale))) if abs(eff_scale - 1.0) > 0.01 else size
                    dx_ic = int(round(f_icx - draw_sz * 0.5))
                    dy_ic = max(1, int(round(icy - draw_sz * 0.5))) if draw_sz != size else max(1, int(round(item_y)))
                    if draw_sz != icon_img.width:
                        icon_img = icon_img.resize((draw_sz, draw_sz), Image.Resampling.BICUBIC)
                    composite.alpha_composite(icon_img, (dx_ic, dy_ic))
                elif it_type == "clock":
                    clk_max_z = zooms[i]
                    clk_ref_sz = max(24, int(round(float(base_size) * clk_max_z)))
                    icon_img = self._get_clock_icon_img(clk_ref_sz)
                    draw_w = max(12, int(round(f_item_w * eff_scale)))
                    draw_h = max(12, int(round(f_size * eff_scale)))
                    dx_ic = int(round(f_icx - draw_w * 0.5))
                    dy_ic = max(1, int(round(icy - draw_h * 0.5))) if abs(eff_scale - 1.0) > 0.01 else max(1, int(round(item_y)))
                    if icon_img.size != (draw_w, draw_h):
                        key, source, scaled = self._clock_icon_cache
                        if scaled is None or scaled.size != (draw_w, draw_h):
                            scaled = source.resize((draw_w, draw_h), Image.Resampling.BICUBIC)
                            self._clock_icon_cache = (key, source, scaled)
                        icon_img = scaled
                    composite.alpha_composite(icon_img, (dx_ic, dy_ic))
                else:
                    icon_img = self.icon_cache.get(it_id)
                    if icon_img:
                        draw_sz = max(12, int(round(f_size * eff_scale))) if abs(eff_scale - 1.0) > 0.01 else size
                        sk = (it_id, draw_sz)
                        resized = self._scaled_icon_cache.get(sk)
                        if resized is None:
                            is_moving = (i < len(self.target_sizes) and abs(f_size - self.target_sizes[i]) > 0.75)
                            if is_moving and draw_sz != int(round(base_size)):
                                resized = icon_img.resize((draw_sz, draw_sz), Image.Resampling.BILINEAR)
                            else:
                                while len(self._scaled_icon_cache) >= 192:
                                    self._scaled_icon_cache.popitem(last=False)
                                resamp = Image.Resampling.LANCZOS if draw_sz == int(round(base_size)) else Image.Resampling.BICUBIC
                                resized = icon_img.resize((draw_sz, draw_sz), resamp)
                                self._scaled_icon_cache[sk] = resized
                        else:
                            self._scaled_icon_cache.move_to_end(sk)
                        dx_ic = int(round(f_icx - draw_sz * 0.5))
                        dy_ic = max(1, int(round(icy - draw_sz * 0.5))) if draw_sz != size else max(1, int(round(item_y)))
                        composite.alpha_composite(resized, (dx_ic, dy_ic))

                if active_eff in ("gota_energia", "gota_rebote", "pop_elastico"):
                    overlays.append((active_eff, p_eff, decay, icx, icy, item_y, size, floor_y))

                # Running app indicator (customizable type, color & size)
                if running_dots and running_dots[i]:
                    ind_st = (self.config_mgr.get("appearance", "indicator_style", "dot") or "dot").lower()
                    ind_rgb = hex_to_rgb(self.config_mgr.get("appearance", "indicator_color", "#60a5fa") or "#60a5fa")
                    ind_sz = max(3, min(12, int(self.config_mgr.get("appearance", "indicator_size", 4) or 4)))
                    dot_cx = icx
                    dot_cy = int(pill_y2 - 5 if pos == "bottom" else pill_y1 + 5)
                    if ind_st == "pill":
                        hw = max(6, int(ind_sz * 1.8))
                        hh = max(2, ind_sz // 2)
                        draw.rounded_rectangle([dot_cx - hw, dot_cy - hh, dot_cx + hw, dot_cy + hh], radius=hh, fill=(*ind_rgb, 245), outline=(255, 255, 255, 175), width=1)
                    elif ind_st == "line":
                        hw = max(10, int(size * 0.24 + ind_sz * 1.4))
                        hh = max(1, ind_sz // 3 + 1)
                        alpha_line(composite, [(dot_cx - hw, dot_cy), (dot_cx + hw, dot_cy)], fill=(*ind_rgb, 95), width=hh * 3)
                        draw.rounded_rectangle([dot_cx - hw, dot_cy - hh, dot_cx + hw, dot_cy + hh], radius=hh, fill=(*ind_rgb, 255))
                    elif ind_st == "ring":
                        r = max(3, ind_sz // 2 + 1)
                        draw.ellipse([dot_cx - r, dot_cy - r, dot_cx + r, dot_cy + r], outline=(*ind_rgb, 255), width=2)
                    elif ind_st == "diamond":
                        r = max(3, ind_sz // 2 + 1)
                        draw.polygon([(dot_cx, dot_cy - r), (dot_cx + r, dot_cy), (dot_cx, dot_cy + r), (dot_cx - r, dot_cy)], fill=(*ind_rgb, 245), outline=(255, 255, 255, 190))
                    else:
                        r = max(2, ind_sz // 2 + 1)
                        draw.ellipse([dot_cx - r, dot_cy - r, dot_cx + r, dot_cy + r], fill=(*ind_rgb, 245), outline=(255, 255, 255, 185))

                # Notification badge (if any)
                badge_val = it.get("badge")
                if badge_val:
                    b_str = str(badge_val).strip()
                    bx2 = int(cur_x + size + 2)
                    by1 = int(item_y - 2)
                    bw = max(16, len(b_str) * 8 + 6)
                    bh = 16
                    draw.rounded_rectangle([bx2 - bw, by1, bx2, by1 + bh], radius=8, fill=(239, 68, 68, 255), outline=(255, 255, 255, 220), width=1)
                    f_bdg = self._get_font("segoeui.ttf", 9)
                    draw.text((bx2 - bw + 4, by1 + 1), b_str[:3], fill=(255, 255, 255, 255), font=f_bdg)

                self.item_rects.append((cur_x, int(round(item_y)), int(round(f_cur_x + f_item_w)), int(round(item_y + f_size))))

            f_cur_x += f_item_w + float(spacing)

        # Draw splashes after all icons so a neighboring icon cannot cover them.
        for active_eff, p_eff, decay, icx, icy, item_y, size, floor_y in overlays:
            if active_eff in ("gota_energia", "gota_rebote"):
                # Phase 1 (0.00 -> 0.28): Plump thick glossy water-energy teardrop plunging smoothly onto icon!
                if p_eff < 0.29:
                    dp1 = min(1.0, p_eff / 0.26)
                    fall_ease = dp1 ** 2.1
                    end_y = int(icy + size * 0.06)
                    start_y = min(end_y, max(12, math.ceil(size * .44), int(item_y - size * .95)))
                    drop_cy = int(start_y + (end_y - start_y) * fall_ease)
                    # Drop grows thick & slightly stretches vertically as it accelerates, flattens right on impact
                    squash = 1.0 + 0.18 * dp1 if dp1 < 0.85 else max(0.65, 1.18 - (dp1 - 0.85) * 3.0)
                    drop_rx = max(7, int(size * 0.23 / math.sqrt(squash)))
                    drop_ry = max(9, int(size * 0.32 * squash))
                    fade1 = 250 if dp1 < 0.88 else int(250 * max(0.0, (0.29 - p_eff) / 0.06))
                    self._draw_liquid_droplet(composite, icx, drop_cy, drop_rx, drop_ry, (er, eg, eb), (er_hi, eg_hi, eb_hi), fade1)
                    # Soft trailing energy bead following the main thick droplet
                    if dp1 > 0.12 and dp1 < 0.86:
                        tr_y = max(6, drop_cy - int(drop_ry * 1.45))
                        self._draw_rounded_orb(composite, icx, tr_y, max(3, drop_rx * 0.42), (er, eg, eb), (er_hi, eg_hi, eb_hi), int(fade1 * 0.72))

                # Phase 2 (0.20 -> 1.00): Rounded fluid water-energy splash crown + smooth glossy beads!
                if p_eff >= 0.20:
                    sp_t = min(1.0, (p_eff - 0.20) / 0.80)
                    sp_ease = 1.0 - (1.0 - sp_t) ** 2.4
                    sp_dec = (1.0 - sp_t) ** 1.15
                    # Thick smooth curved liquid-energy splash arc embracing lower rim of icon
                    cr_rx = int(size * (0.56 + 0.34 * sp_ease))
                    cr_ry = int(size * (0.24 + 0.20 * math.sin(sp_t * math.pi)))
                    crown_a = int(245 * sp_dec)
                    if crown_a > 8:
                        draw.arc([icx - cr_rx, floor_y - cr_ry * 2, icx + cr_rx, floor_y + 4], start=10, end=170, fill=(er, eg, eb, int(crown_a * 0.78)), width=9)
                        draw.arc([icx - cr_rx + 2, floor_y - cr_ry * 2 + 2, icx + cr_rx - 2, floor_y + 2], start=14, end=166, fill=(er_hi, eg_hi, 255, crown_a), width=4)
                        draw.arc([icx - cr_rx + 4, floor_y - cr_ry * 2 + 4, icx + cr_rx - 4, floor_y], start=24, end=156, fill=(245, 253, 255, int(crown_a * 0.85)), width=2)
                    # 10 smooth glossy rounded water-energy beads & mini-droplets arcing fluidly outward
                    orb_specs = [
                        (-156, 1.05, 5.2, 0.00), (-140, 1.28, 6.8, 0.02), (-120, 1.46, 7.6, 0.00),
                        (-102, 1.38, 6.4, 0.04), (-78, 1.40, 6.4, 0.03), (-60, 1.48, 7.6, 0.00),
                        (-40, 1.28, 6.8, 0.02), (-24, 1.05, 5.2, 0.00), (-130, 0.92, 4.4, 0.10), (-50, 0.92, 4.4, 0.10),
                    ]
                    for ang_deg, spd_m, o_rad, o_dly in orb_specs:
                        if sp_t < o_dly:
                            continue
                        op = min(1.0, (sp_t - o_dly) / max(0.15, 0.92 - o_dly))
                        ang_r = math.radians(ang_deg)
                        dist_o = size * spd_m * (1.0 - (1.0 - op) ** 2.0)
                        grav_o = (size * 0.72) * (op ** 2.0)
                        ox = int(icx + math.cos(ang_r) * dist_o)
                        oy = max(6, int(icy + math.sin(ang_r) * dist_o + grav_o))
                        oa = int(250 * (1.0 - op ** 1.45))
                        cur_r = o_rad * (1.0 - op * 0.36)
                        self._draw_rounded_orb(composite, ox, oy, cur_r, (er, eg, eb), (er_hi, eg_hi, eb_hi), oa)
            elif active_eff == "pop_elastico":
                e_out = 1.0 - (1.0 - p_eff) ** 2.2
                for k_ang in range(10):
                    ang = (k_ang * math.pi / 5.0) + (p_eff * 0.38)
                    dist_p = size * (0.42 + 0.76 * e_out)
                    px = int(icx + math.cos(ang) * dist_p)
                    py = max(5, int(icy + math.sin(ang) * dist_p))
                    self._draw_rounded_orb(composite, px, py, max(2.5, 5.5 * decay), (er, eg, eb), (er_hi, eg_hi, eb_hi), int(245 * decay))

        # Draw Drag & Drop Indicators (Reorder insertion line or Group Merge aura)
        if getattr(self, "is_dragging_item", False):
            # Draw semi-transparent floating ghost under cursor
            if self.pressed_idx is not None and 0 <= self.pressed_idx < len(self.items):
                drag_it = self.items[self.pressed_idx]
                ghost_img = self.icon_cache.get(drag_it.get("id"))
                if ghost_img and hasattr(self, "drag_cur_x") and hasattr(self, "drag_cur_y"):
                    g_size = int(base_size * 1.15)
                    resized_ghost = ghost_img.resize((g_size, g_size), Image.Resampling.LANCZOS)
                    # 75% opacity
                    alpha = resized_ghost.split()[3].point(lambda p: int(p * 0.75))
                    resized_ghost.putalpha(alpha)
                    gx = int(self.drag_cur_x - g_size // 2)
                    gy = int(self.drag_cur_y - g_size // 2)
                    composite.alpha_composite(resized_ghost, (gx, gy))
            elif hasattr(self, "drag_cur_x") and hasattr(self, "drag_cur_y") and self.drag_cur_x >= 0:
                # External file being dragged from Windows Explorer
                g_size = int(base_size * 1.0)
                gx = int(self.drag_cur_x - g_size // 2)
                gy = int(self.drag_cur_y - g_size // 2)
                draw.rounded_rectangle([gx, gy, gx + g_size, gy + g_size], radius=10, fill=(30, 41, 59, 225), outline=(96, 165, 250, 245), width=2)
                f_drag = self._get_font("segoeuib.ttf", max(14, int(g_size * 0.48)))
                draw.text((gx + g_size / 2.0, gy + g_size / 2.0), "+", fill=(255, 255, 255, 255), font=f_drag, anchor="mm")

            if self.drag_target_idx is not None:
                if getattr(self, "drag_merge_mode", False):
                    if 0 <= self.drag_target_idx < len(self.item_rects):
                        tr = self.item_rects[self.drag_target_idx]
                        pad_m = 4
                        is_spring = (getattr(self, "_spring_active_idx", None) == self.drag_target_idx)
                        fill_color = (16, 185, 129, 95) if is_spring else (59, 130, 246, 90)
                        outline_color = (52, 211, 153, 240) if is_spring else (96, 165, 250, 240)
                        alpha_rounded_rect(
                            composite,
                            [tr[0] - pad_m, tr[1] - pad_m, tr[2] + pad_m, tr[3] + pad_m],
                            radius=12,
                            fill=fill_color,
                            outline=outline_color,
                            width=2
                        )
                        f_badge = self._get_font("segoeui.ttf", 9)
                        badge_text = "Ventana Activa (Soltar en app)" if is_spring else "Compartir / Agrupar"
                        draw.text((tr[0] - 8, max(2, tr[1] - 16)), badge_text, fill=(240, 253, 250, 255) if is_spring else (191, 219, 254, 255), font=f_badge)
                else:
                    if self.drag_target_idx < len(self.item_rects):
                        line_x = self.item_rects[self.drag_target_idx][0] - (spacing // 2)
                    elif self.item_rects:
                        line_x = self.item_rects[-1][2] + (spacing // 2)
                    else:
                        line_x = pill_x1 + pad_x
                    draw.line([(line_x, pill_y1 + 4), (line_x, pill_y2 - 4)], fill=(59, 130, 246, 255), width=3)

        # Draw Tooltip Label for Hovered Item (suppressed while a group flyout or window preview is open)
        flyout_open = bool(self.active_flyout and self.active_flyout.window and self.active_flyout.window.winfo_exists())
        preview_open = bool(self.active_preview and self.active_preview.window and self.active_preview.window.winfo_exists())
        if not flyout_open and not preview_open and self.config_mgr.get("appearance", "show_labels", True) and self.hovered_index is not None and not getattr(self, "is_dragging_item", False):
            if (0 <= self.hovered_index < len(self.items)
                    and self.items[self.hovered_index].get("id") not in self.bouncing_items):
                it = self.items[self.hovered_index]
                if it.get("type") == "battery":
                    bi = self._get_battery_cached()
                    pct = bi.get("percent", 100)
                    chg = " (Cargando)" if bi.get("charging") else ""
                    name = f"Batería: {pct}%{chg}" if bi.get("has_battery") else "Corriente AC"
                    self._draw_tooltip_label(draw, name, self.item_rects[self.hovered_index], pill_y1, pill_y2, win_w, pos)
                elif it.get("type") == "clock":
                    lt = time.localtime()
                    dias = ("Lunes", "Martes", "Miércoles", "Jueves", "Viernes", "Sábado", "Domingo")
                    meses = ("Ene", "Feb", "Mar", "Abr", "May", "Jun", "Jul", "Ago", "Sep", "Oct", "Nov", "Dic")
                    name = f"{lt.tm_hour:02d}:{lt.tm_min:02d}:{lt.tm_sec:02d}  •  {dias[lt.tm_wday]} {lt.tm_mday} {meses[lt.tm_mon - 1]}"
                    self._draw_tooltip_label(draw, name, self.item_rects[self.hovered_index], pill_y1, pill_y2, win_w, pos)
                elif it.get("type") in ("app", "group", "action", "running_win"):
                    name = it.get("name", "")
                    if name:
                        self._draw_tooltip_label(draw, name, self.item_rects[self.hovered_index], pill_y1, pill_y2, win_w, pos)

        # Transient confirmation toast (clipboard copy / folder add)
        if getattr(self, "_toast_text", "") and time.monotonic() < getattr(self, "_toast_until", 0.0):
            self._draw_tooltip_label(draw, self._toast_text, (win_w // 2 - 40, pill_y1, win_w // 2 + 40, pill_y2), pill_y1, pill_y2, win_w, pos)

        # True 32-bit Per-Pixel Alpha rendering via Win32 UpdateLayeredWindow:
        # Background pill is independently translucent while icons/text remain 100% opaque & razor sharp!
        dock_x = getattr(self, "dock_x", 0)
        dock_y = getattr(self, "dock_y", 0)
        self._has_rendered = True
        if not update_layered_pil(self.hwnd, dock_x, dock_y, composite):
            key_rgb = hex_to_rgb(self.transparent_key)
            final_img = flatten_pil_for_colorkey(composite, key_rgb)
            self.current_photo = ImageTk.PhotoImage(final_img)
            self.canvas.delete("all")
            self.canvas.create_image(0, 0, anchor=tk.NW, image=self.current_photo)

    def _draw_tooltip_label(self, draw, text, item_rect, pill_y1, pill_y2, win_w, pos):
        style = tooltip_style(lambda key, default: self.config_mgr.get("appearance", key, default))
        lbl_w, lbl_h = tooltip_size(draw, text, style)

        center_x = (item_rect[0] + item_rect[2]) // 2
        lbl_x1 = max(4, min(win_w - lbl_w - 4, center_x - (lbl_w // 2)))
        lbl_x2 = lbl_x1 + lbl_w

        if pos == "bottom":
            lbl_y2 = min(pill_y1, item_rect[1]) - 6
            lbl_y1 = max(2, lbl_y2 - lbl_h)
            lbl_y2 = lbl_y1 + lbl_h
        else:
            lbl_y1 = pill_y2 + 6
            lbl_y2 = lbl_y1 + lbl_h

        draw_tooltip(draw, text, (lbl_x1, lbl_y1, lbl_x2, lbl_y2), style)

    # -------------------------------------------------------------
    # Screen Edge Sensor & Maximized Window Behavior
    # -------------------------------------------------------------
    def _start_edge_sensor_loop(self):
        self._check_edge_sensor()

    def _is_dock_overlapped(self):
        """Checks if the active foreground window intersects the dock pill bounds."""
        try:
            fg = user32.GetForegroundWindow()
            if not fg or fg == self.hwnd or not user32.IsWindowVisible(fg):
                return False
            cls_buf = ctypes.create_unicode_buffer(64)
            user32.GetClassNameW(fg, cls_buf, 64)
            # Ignore desktop shells / taskbar when checking overlap
            if cls_buf.value in ("Progman", "WorkerW", "Shell_TrayWnd"):
                return False
            fg_rect = wintypes.RECT()
            dock_rect = wintypes.RECT()
            user32.GetWindowRect(fg, ctypes.byref(fg_rect))
            user32.GetWindowRect(self.hwnd, ctypes.byref(dock_rect))
            pb = getattr(self, "pill_bounds", None)
            if pb:
                px1 = dock_rect.left + pb[0]
                py1 = dock_rect.top + pb[1]
                px2 = dock_rect.left + pb[2]
                py2 = dock_rect.top + pb[3]
            else:
                px1, py1, px2, py2 = dock_rect.left, dock_rect.top, dock_rect.right, dock_rect.bottom
            return not (fg_rect.right <= px1 or fg_rect.left >= px2 or fg_rect.bottom <= py1 or fg_rect.top >= py2)
        except Exception:
            return False

    def _find_desktop_hwnd(self):
        """Locates the Windows Desktop host HWND (Progman or WorkerW owning SHELLDLL_DefView)."""
        cached = getattr(self, "_desktop_hwnd", 0)
        if cached and user32.IsWindow(cached) and user32.FindWindowExW(cached, 0, "SHELLDLL_DefView", None):
            return cached
        progman = user32.FindWindowW("Progman", None)
        if progman and user32.FindWindowExW(progman, 0, "SHELLDLL_DefView", None):
            self._desktop_hwnd = progman
            return progman
        found = [0]
        try:
            WNDENUMPROC = ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)
            def _cb(hwnd, _lp):
                if user32.FindWindowExW(hwnd, 0, "SHELLDLL_DefView", None):
                    found[0] = hwnd
                    return False
                return True
            user32.EnumWindows(WNDENUMPROC(_cb), 0)
        except Exception:
            pass
        self._desktop_hwnd = found[0] or progman or 0
        return self._desktop_hwnd

    def _is_normal_app_window(self, hwnd):
        """Returns True if hwnd is a visible, non-minimized, non-cloaked, non-shell normal application window."""
        if not hwnd or hwnd == self.hwnd or not user32.IsWindowVisible(hwnd) or user32.IsIconic(hwnd):
            return False
        ex = user32.GetWindowLongW(hwnd, GWL_EXSTYLE)
        # Skip toolwindows and always-on-top overlays
        if (ex & WS_EX_TOOLWINDOW) or (ex & 0x00000008):
            return False
        ignore_cls = {
            "Progman", "WorkerW", "Shell_TrayWnd", "Shell_SecondaryTrayWnd",
            "Windows.UI.Core.CoreWindow", "TaskListThumbnailWnd", "NotifyIconOverflowWindow",
            "TopLevelWindowForOverflowXamlIsland", "Xaml_WindowedPopupClass",
            "EdgeUiInputTopWndClass", "MultitaskingViewFrame", "ForegroundStaging"
        }
        cbuf = ctypes.create_unicode_buffer(64)
        user32.GetClassNameW(hwnd, cbuf, 64)
        if cbuf.value in ignore_cls:
            return False
        if user32.GetWindowTextLengthW(hwnd) <= 0:
            return False
        cloaked = ctypes.c_int(0)
        try:
            ctypes.windll.dwmapi.DwmGetWindowAttribute(hwnd, 14, ctypes.byref(cloaked), ctypes.sizeof(cloaked))
            if cloaked.value:
                return False
        except Exception:
            pass
        r = wintypes.RECT()
        if not user32.GetWindowRect(hwnd, ctypes.byref(r)):
            return False
        if (r.right - r.left) <= 40 or (r.bottom - r.top) <= 40:
            return False
        return True

    def _inspect_desktop_zorder(self):
        """
        Checks whether the Desktop shell (Progman/WorkerW owning SHELLDLL_DefView) has been
        raised ABOVE self.hwnd (e.g. during Windows Show Desktop / Win+D / taskbar corner).
        Walks strictly via GetWindow(GW_HWNDPREV) from self.hwnd so it never relies on
        EnumWindows ordering quirks on Windows 11.
        Returns (desktop_hwnd, dock_is_behind_desktop).
        """
        desk = self._find_desktop_hwnd()
        behind_desk = False
        if desk and self.hwnd:
            cur = user32.GetWindow(self.hwnd, 3)  # GW_HWNDPREV (walk upwards)
            steps = 0
            while cur and steps < 600:
                if cur == desk:
                    behind_desk = True
                    break
                cur = user32.GetWindow(cur, 3)
                steps += 1
        self._last_zorder_info = (desk, behind_desk)
        return desk, behind_desk

    def get_debug_status(self):
        """Returns lightweight live diagnostics for /api/dock_status."""
        desk, behind_desk = getattr(self, "_last_zorder_info", (0, False))
        fg = user32.GetForegroundWindow()
        fg_title = ""
        try:
            b = ctypes.create_unicode_buffer(128)
            user32.GetWindowTextW(fg, b, 128)
            fg_title = b.value
        except Exception:
            pass
        ex = user32.GetWindowLongW(self.hwnd, GWL_EXSTYLE) if self.hwnd else 0
        above_fg = bool(fg and fg != self.hwnd and self._is_window_above(self.hwnd, fg))
        dots = [it.get("name") for it in self.items if self._is_item_running(it)]
        wins_sample = [
            f"{w['exe_base']}:{w['cls_l']}:{w['title'][:25]}" + (f"[{w['aumid_l'][:28]}]" if w.get("aumid_l") else "")
            for w in getattr(self, "running_windows", [])[:12]
        ]
        flyout_open = bool(self.active_flyout and self.active_flyout.window and self.active_flyout.window.winfo_exists())
        preview_open = bool(self.active_preview and self.active_preview.window and self.active_preview.window.winfo_exists())
        return {
            "hwnd": hex(self.hwnd) if self.hwnd else None,
            "is_revealed": bool(self.is_revealed),
            "topmost": bool(ex & 0x00000008),
            "noactivate": bool(ex & 0x08000000),
            "mouse_inside_dock": bool(self.mouse_inside_dock),
            "autohide": bool(self.config_mgr.get("general", "autohide", True)),
            "desk": hex(desk) if desk else None,
            "behind_desk": bool(behind_desk),
            "apps_above_desk": bool(self._find_lowest_app_above_desktop()),
            "above_fg": above_fg,
            "menu_active_count": CustomMenu.sync_active_count(),
            "flyout_open": flyout_open,
            "preview_open": preview_open,
            "is_dragging_item": bool(getattr(self, "is_dragging_item", False)),
            "mem_private_mb": _process_memory_mb()[0],
            "mem_working_set_mb": _process_memory_mb()[1],
            "mem_peak_working_set_mb": _process_memory_mb()[2],
            "scaled_icon_cache": len(self._scaled_icon_cache),
            "idle_trimmed": bool(getattr(self, "_idle_trimmed", False)),
            "last_hide_reason": getattr(self, "_last_hide_reason", ""),
            "fg_hwnd": hex(fg) if fg else None,
            "fg_title": fg_title,
            "running_dots": dots,
            "running_windows": wins_sample,
        }

    def _find_lowest_app_above_desktop(self):
        """
        Uses top-to-bottom Win32 Z-order scan so raised Windows 11 'Mostrar escritorio' WorkerW
        sheets (Taskbar corner, Dockbar button, or Win+D) are detected immediately even when
        normal app windows remain non-minimized behind WorkerW.
        """
        now = time.monotonic()
        foreground = user32.GetForegroundWindow()
        cached = getattr(self, '_desktop_scan_cache', None)
        if cached and now - cached[0] < .18 and foreground == cached[1] and (not cached[2] or user32.IsWindow(cached[2])):
            return cached[2]
        lowest_app, desk_cover = find_lowest_app_above_desktop(exclude_hwnds=(self.hwnd,))
        self._desktop_scan_cache = (now, foreground, lowest_app)
        if desk_cover:
            self._desktop_hwnd = desk_cover
        return lowest_app

    def _place_above_desktop_below_apps(self):
        """
        Places self.hwnd strictly BELOW all visible normal application windows when any exist above
        the desktop, AND keeps self.hwnd visible above DWM's raised WorkerW sheet when NO normal app
        windows are above the desktop (e.g. Taskbar 'Mostrar escritorio' / Win+D).
        """
        if not self.hwnd or not user32.IsWindow(self.hwnd):
            return
        try:
            anchor = self._find_lowest_app_above_desktop()
            if anchor:
                self.root.attributes("-topmost", False)
                user32.SetWindowPos(self.hwnd, HWND_NOTOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE)
                user32.SetWindowPos(self.hwnd, anchor, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE)
            else:
                self.root.attributes("-topmost", True)
                user32.SetWindowPos(self.hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW)
            if getattr(self, "media_capsule", None):
                self.media_capsule.sync_z_order(self.is_revealed, anchor or 0)
        except Exception:
            pass

    def _show_without_activation(self):
        foreground = user32.GetForegroundWindow()
        user32.ShowWindow(self.hwnd, 4)  # SW_SHOWNOACTIVATE
        if (foreground and foreground != self.hwnd
                and user32.GetForegroundWindow() == self.hwnd and user32.IsWindow(foreground)):
            user32.SetForegroundWindow(foreground)

    def _ensure_visible_on_desktop(self):
        """
        Keeps the dockbar visible right after Show Desktop (Win+D / taskbar corner / Dock button)
        above WorkerW/Progman while staying strictly BELOW any open normal app windows!
        """
        try:
            if not self.hwnd or not user32.IsWindow(self.hwnd):
                return
            was_visible = bool(user32.IsWindowVisible(self.hwnd))
            if user32.IsIconic(self.hwnd):
                self._show_without_activation()
                was_visible = False
            desk, behind_desk = self._inspect_desktop_zorder()
            if behind_desk or not was_visible:
                if not was_visible:
                    self._show_without_activation()
                    self._dirty = True
                if self.is_revealed:
                    self.root.attributes("-topmost", True)
                    user32.SetWindowPos(self.hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW)
                    if getattr(self, "media_capsule", None):
                        self.media_capsule.sync_z_order(True, 0)
                else:
                    self._place_above_desktop_below_apps()
        except Exception:
            pass

    def _is_window_above(self, hwnd_a, hwnd_b):
        """Returns True if hwnd_a sits above hwnd_b in Win32 Z-order."""
        cur = user32.GetWindow(hwnd_b, 3)  # GW_HWNDPREV
        steps = 0
        while cur and steps < 600:
            if cur == hwnd_a:
                return True
            cur = user32.GetWindow(cur, 3)
            steps += 1
        return False

    def _idle_memory_trim(self, force=False):
        """
        Releases transient animation caches and returns unused pages to Windows while the dock is
        idle. Rate-limited; never touches live state, so it is 100% safe on low-RAM machines.
        """
        if self.mouse_inside_dock or CustomMenu.has_active_menu() or getattr(self, "is_dragging_item", False):
            return
        now = time.monotonic()
        if not force and (now - getattr(self, "_last_mem_trim_ts", 0.0) < 35.0):
            return
        self._last_mem_trim_ts = now
        try:
            rest = int(float(self.config_mgr.get("appearance", "base_icon_size", 48)))
            for k in [k for k in self._scaled_icon_cache if k[1] != rest]:
                del self._scaled_icon_cache[k]
            while len(self._pill_cache) > 1:
                self._pill_cache.popitem(last=False)
            while len(self._pill_9slice_cache) > 1:
                self._pill_9slice_cache.popitem(last=False)
            while len(self._font_cache) > 8:
                self._font_cache.popitem(last=False)
            srv_mod = sys.modules.get("settings_server")
            app_search_mod = sys.modules.get("app_search")
            if app_search_mod is not None and hasattr(app_search_mod, "clear_caches"):
                if srv_mod is None or not getattr(srv_mod, "has_active_panel", lambda: False)():
                    app_search_mod.clear_caches()
            if not getattr(self, "active_launchpad", None):
                lp_mod = sys.modules.get("launchpad_window")
                if lp_mod is not None and hasattr(lp_mod, "trim_caches"):
                    lp_mod.trim_caches()
            if not getattr(self, "active_spotlight", None):
                sp_mod = sys.modules.get("spotlight_window")
                if sp_mod is not None and hasattr(sp_mod, "trim_caches"):
                    sp_mod.trim_caches()
            if not getattr(self, "active_launcher", None):
                al_mod = sys.modules.get("app_launcher")
                if al_mod is not None and hasattr(al_mod, "trim_caches"):
                    al_mod.trim_caches()
            wtrim = getattr(self, "_widget_trim_cb", None)
            if wtrim:
                wtrim()
            gc.collect()
            try:
                trim_val = ctypes.c_size_t(-1).value
                kernel32.SetProcessWorkingSetSize(kernel32.GetCurrentProcess(), trim_val, trim_val)
            except Exception:
                pass

        except Exception as e:
            print(f"[Dock] Idle memory trim note: {e}")

    def _sync_widget_lift(self, want_lift):
        want = bool(want_lift) and bool(self.config_mgr.get("general", "show_widgets_on_dock_hover", False))
        if want == getattr(self, "_widgets_lifted", False):
            return
        self._widgets_lifted = want
        cb = getattr(self, "_widget_lift_cb", None)
        if cb:
            try:
                cb(want)
            except Exception:
                pass

    def _tuck_behind_windows(self, reason=""):
        """
        Tucks the dockbar strictly behind ALL open normal app windows while staying above the
        Desktop wallpaper (Progman/WorkerW) and resets hover state so idle CPU drops to ~0%.
        """
        self.is_revealed = False
        self._sync_widget_lift(False)
        self._last_hide_reason = reason
        self._tucked_at = time.time()
        self._idle_trimmed = False
        self._cancel_hover_group_timer()
        self._cancel_hover_preview_timer()
        self._cancel_hover_launcher_timer()
        self._close_active_preview()
        self._close_active_launcher()
        if self.active_flyout and self.active_flyout.window and self.active_flyout.window.winfo_exists():
            try:
                self.active_flyout.close()
            except Exception:
                pass
            self.active_flyout = None
        if self.mouse_inside_dock or self.hovered_index is not None:
            self.mouse_inside_dock = False
            self.hovered_index = None
            self.mouse_canvas_pos = (-1, -1)
            base_size = float(self.config_mgr.get("appearance", "base_icon_size", 48))
            if any(abs(t - base_size) > 0.1 for t in self.target_sizes):
                self.target_sizes = [base_size] * len(self.items)
                self._dirty = True
        self._place_above_desktop_below_apps()

    def _check_edge_sensor(self):
        # An immediate check replaces the scheduled one.
        job = getattr(self, "edge_check_job", None)
        self.edge_check_job = None
        if job:
            self.root.after_cancel(job)
        if getattr(self, "user_wants_exit", False):
            return
        was_revealed = self.is_revealed
        autohide = self.config_mgr.get("general", "autohide", True)
        pos = self.config_mgr.get("general", "position", "bottom")
        edge_thickness = self.config_mgr.get("general", "edge_trigger_thickness", 4)
        delay = float(self.config_mgr.get("general", "autohide_delay", 1.2))

        pt = wintypes.POINT()
        user32.GetCursorPos(ctypes.byref(pt))

        sw = self.root.winfo_screenwidth()
        sh = self.root.winfo_screenheight()

        # Check BOTH live state (0x8000) AND transition-since-last-poll (0x0001) so fast clicks are NEVER missed!
        st_l = user32.GetAsyncKeyState(0x01)
        st_r = user32.GetAsyncKeyState(0x02)
        btn_down_now = bool((st_l | st_r) & 0x8000)
        btn_just_pressed = bool((st_l | st_r) & 0x0001) or (btn_down_now and not self._prev_btn_down)
        if btn_down_now and not self._prev_btn_down:
            self._btn_down_pt = (pt.x, pt.y)
        self._prev_btn_down = btn_down_now

        is_ole_dragging = getattr(self, "is_dragging_item", False)
        self._external_drag_active = False

        # Process Spring-Loaded Activation triggered by OLE DragOver
        pending_spring_idx = getattr(self, "_pending_spring_activate_idx", None)
        if pending_spring_idx is not None:
            self._pending_spring_activate_idx = None
            if 0 <= pending_spring_idx < len(self.items):
                sp_item = self.items[pending_spring_idx]
                sp_type = sp_item.get("type", "app")
                if sp_type == "group":
                    if not self.active_flyout:
                        self._open_group_flyout(sp_item, self.item_rects[pending_spring_idx])
                elif sp_type in ("app", "running_win"):
                    self._refresh_open_windows_now()
                    wins, _ = self.get_matching_windows(sp_item)
                    if wins:
                        if len(wins) == 1:
                            self._activate_window(wins[0]["hwnd"], tuck_after=False)
                        else:
                            self._open_window_preview(sp_item, self.item_rects[pending_spring_idx], wins=wins)
                    self._spring_active_idx = pending_spring_idx
                    self._dirty = True

        at_edge = False
        trigger = edge_thickness + 2
        if pos == "bottom" and pt.y >= (sh - trigger):
            at_edge = True
        elif pos == "top" and pt.y <= (trigger + 32):
            at_edge = True
        elif pos == "left" and pt.x <= (trigger):
            at_edge = True
        elif pos == "right" and pt.x >= (sw - trigger):
            at_edge = True

        # Pixel-accurate hit-test against the ACTUAL visible layered dockbar pixels
        # (ignores the ~95px transparent air above the pill used for zoom/tooltips!).
        cursor_over_dock = False
        try:
            hit_hwnd = user32.WindowFromPoint(pt)
            hit_root = user32.GetAncestor(hit_hwnd, 2) if hit_hwnd else 0
            if hit_root == self.hwnd:
                cursor_over_dock = True
            elif self.mouse_inside_dock and not CustomMenu.has_active_menu() and self._is_cursor_in_dock_envelope(pt.x, pt.y):
                if hit_root == 0 or not (user32.GetWindowLongW(hit_root, GWL_EXSTYLE) & 0x00000080):
                    cursor_over_dock = True
        except Exception:
            pass

        # Self-heal stale mouse_inside_dock if Tkinter missed <Leave> (let _tick_animation smooth wave out)
        if self.mouse_inside_dock and not cursor_over_dock and not is_ole_dragging:
            self.mouse_inside_dock = False
            self.hovered_index = None
            self.mouse_canvas_pos = (-1, -1)
            self.last_leave_time = time.time()
            self._cancel_hover_group_timer()
            self._cancel_hover_preview_timer()
            self._cancel_hover_launcher_timer()
            self._dirty = True

        # Check if cursor is over active group flyout
        cursor_over_flyout = False
        if self.active_flyout and self.active_flyout.window and self.active_flyout.window.winfo_exists():
            try:
                hwnd = getattr(self.active_flyout, "top_hwnd", None) or user32.GetAncestor(self.active_flyout.window.winfo_id(), 2) or self.active_flyout.window.winfo_id()
                rect = wintypes.RECT()
                user32.GetWindowRect(hwnd, ctypes.byref(rect))
                if (rect.left <= pt.x <= rect.right) and (rect.top <= pt.y <= rect.bottom):
                    cursor_over_flyout = True
            except Exception:
                pass

        # Check if cursor is over Media Capsule or Custom Launcher
        cursor_over_capsule = False
        mc = getattr(self, "media_capsule", None)
        if mc and mc.top_hwnd and user32.IsWindowVisible(mc.top_hwnd):
            try:
                crect = wintypes.RECT()
                user32.GetWindowRect(mc.top_hwnd, ctypes.byref(crect))
                if (crect.left - 4 <= pt.x <= crect.right + 4) and (crect.top - 4 <= pt.y <= crect.bottom + 4):
                    cursor_over_capsule = True
            except Exception:
                pass

        launchpad_open = bool(getattr(self, "active_launchpad", None) and self.active_launchpad.window and self.active_launchpad.window.winfo_exists())
        spotlight_open = bool(getattr(self, "active_spotlight", None) and self.active_spotlight.window and self.active_spotlight.window.winfo_exists())
        if launchpad_open:
            # Pause dockbar Z-order/autohide interference while fullscreen Launchpad owns the screen
            self.edge_check_job = self.root.after(90, self._check_edge_sensor)
            return

        launcher_open = bool(self.active_launcher and self.active_launcher.window and self.active_launcher.window.winfo_exists()) or spotlight_open
        cursor_over_launcher = False
        for ov in (self.active_launcher, getattr(self, "active_spotlight", None)):
            if ov and ov.window and ov.window.winfo_exists():
                try:
                    lhwnd = getattr(ov, "top_hwnd", None) or user32.GetAncestor(ov.window.winfo_id(), 2) or ov.window.winfo_id()
                    lrect = wintypes.RECT()
                    user32.GetWindowRect(lhwnd, ctypes.byref(lrect))
                    pad = 8 if ov is self.active_launcher else 0
                    if (lrect.left - pad <= pt.x <= lrect.right + pad) and (lrect.top - pad <= pt.y <= lrect.bottom + pad):
                        cursor_over_launcher = True
                        break
                except Exception:
                    pass

        # Check if cursor is over active live window preview flyout
        cursor_over_preview = False
        if self.active_preview and self.active_preview.window and self.active_preview.window.winfo_exists():
            try:
                hwnd = getattr(self.active_preview, "top_hwnd", None) or user32.GetAncestor(self.active_preview.window.winfo_id(), 2) or self.active_preview.window.winfo_id()
                rect = wintypes.RECT()
                user32.GetWindowRect(hwnd, ctypes.byref(rect))
                if (rect.left - 14 <= pt.x <= rect.right + 14) and (rect.top - 14 <= pt.y <= rect.bottom + 14):
                    cursor_over_preview = True
            except Exception:
                pass

        flyout_dragging = bool(self.active_flyout and getattr(self.active_flyout, "is_dragging", False))
        menu_open = CustomMenu.has_active_menu()
        cursor_over_menu = CustomMenu.is_point_inside_any(pt.x, pt.y, pad=8) if menu_open else False
        flyout_modal = bool(self.active_flyout and getattr(self.active_flyout, "modal_open", False))

        # Self-heal stuck dragging state if a drag ended without Drop/ButtonRelease-1
        if is_ole_dragging and not btn_down_now and (time.time() - getattr(self, "_last_drag_over_ts", 0.0)) > 0.35:
            self.is_dragging_item = False
            self.drag_target_idx = None
            self.drag_merge_mode = False
            self.pressed_idx = None
            self._dirty = True
            is_ole_dragging = False

        # Reveal ONLY on physical screen edge touch or genuine unoccluded visible-pixel hover
        if at_edge or cursor_over_dock:
            if not self.is_revealed:
                self.is_revealed = True
                try:
                    self.root.attributes("-topmost", True)
                    user32.SetWindowPos(self.hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW | SWP_NOACTIVATE)
                    if mc:
                        mc.sync_z_order(True, 0)
                except Exception:
                    pass
                self._dirty = True
            self.last_leave_time = time.time()
        elif cursor_over_flyout or cursor_over_preview or cursor_over_launcher or flyout_dragging or menu_open or cursor_over_menu or flyout_modal:
            if not self.is_revealed:
                self.is_revealed = True
                try:
                    self.root.attributes("-topmost", True)
                    user32.SetWindowPos(self.hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW | SWP_NOACTIVATE)
                    if mc:
                        mc.sync_z_order(True, 0)
                except Exception:
                    pass
                self._dirty = True
            self.last_leave_time = time.time()
            if cursor_over_flyout or flyout_dragging or menu_open or cursor_over_menu or flyout_modal:
                self.flyout_leave_time = 0
            if cursor_over_preview or menu_open or cursor_over_menu:
                self.preview_leave_time = 0
            if cursor_over_launcher or menu_open or cursor_over_menu:
                self.launcher_leave_time = 0
        else:
            pass

        # Requirement #11: Close Dockbar folders & custom launcher promptly whenever mouse leaves them (and their owner icon!)
        if self.active_flyout and self.active_flyout.window and self.active_flyout.window.winfo_exists():
            def _close_flyout():
                try:
                    self.active_flyout.close()
                except Exception:
                    pass
                self.active_flyout = None
            self._tick_popover_hover_leave(
                self.active_flyout.group_item.get("id"),
                cursor_over_dock,
                cursor_over_flyout,
                flyout_dragging or menu_open or cursor_over_menu or flyout_modal,
                "flyout_leave_time",
                _close_flyout,
            )

        launcher_modal = bool(self.active_launcher and getattr(self.active_launcher, "_modal_open", False))
        if self.active_launcher and self.active_launcher.window and self.active_launcher.window.winfo_exists():
            self._tick_popover_hover_leave(
                getattr(self, "_launcher_owner_id", None),
                cursor_over_dock,
                cursor_over_launcher,
                menu_open or cursor_over_menu or launcher_modal,
                "launcher_leave_time",
                self._close_active_launcher,
            )

        if self.active_preview and self.active_preview.window and self.active_preview.window.winfo_exists():
            if not cursor_over_preview and not cursor_over_dock and not menu_open and not cursor_over_menu:
                if self.preview_leave_time == 0:
                    self.preview_leave_time = time.time()
                elif time.time() - self.preview_leave_time > 0.38:
                    self._close_active_preview()
            else:
                self.preview_leave_time = 0

        menu_open = CustomMenu.has_active_menu()
        flyout_open = bool(self.active_flyout and self.active_flyout.window and self.active_flyout.window.winfo_exists())
        preview_open = bool(self.active_preview and self.active_preview.window and self.active_preview.window.winfo_exists())

        show_widgets_hover = bool(self.config_mgr.get("general", "show_widgets_on_dock_hover", False))
        widget_over, widget_busy = (False, False)
        if show_widgets_hover and getattr(self, "_widgets_lifted", False):
            state_cb = getattr(self, "_widget_state_cb", None)
            if state_cb:
                try:
                    widget_over, widget_busy = state_cb(pt.x, pt.y)
                except Exception:
                    widget_over, widget_busy = (False, False)
        if widget_over or widget_busy:
            self.last_leave_time = time.time()
            self._widget_leave_time = time.time()

        # Instant click-outside detection (triggers immediately on mouse-DOWN outside dock/flyout/preview/lifted-widgets!)
        clicked_outside = (
            btn_just_pressed and not cursor_over_dock and not cursor_over_flyout
            and not cursor_over_preview and not cursor_over_launcher
            and not flyout_dragging and not at_edge
            and not menu_open and not cursor_over_menu and not flyout_modal and not launcher_modal
            and not widget_over and not widget_busy
        )

        own_popover_hwnds = {self.hwnd}
        for ov in (self.active_launcher, getattr(self, "active_spotlight", None), self.active_flyout, self.active_preview):
            if ov and getattr(ov, "window", None):
                try:
                    if ov.window.winfo_exists():
                        ov_hwnd = getattr(ov, "top_hwnd", None) or user32.GetAncestor(ov.window.winfo_id(), 2) or ov.window.winfo_id()
                        if ov_hwnd:
                            own_popover_hwnds.add(ov_hwnd)
                except Exception:
                    pass
        fg_now = user32.GetForegroundWindow()
        fg_cls = ""
        if fg_now:
            try:
                _c = ctypes.create_unicode_buffer(64)
                user32.GetClassNameW(fg_now, _c, 64)
                fg_cls = _c.value
            except Exception:
                fg_cls = ""
        is_shell_fg = fg_cls in ("Progman", "WorkerW", "Shell_TrayWnd", "Shell_SecondaryTrayWnd")
        fg_changed_outside = (
            fg_now != 0 and fg_now not in own_popover_hwnds and fg_now != self._prev_fg_hwnd
            and not is_shell_fg
            and not cursor_over_dock and not cursor_over_flyout and not cursor_over_preview and not cursor_over_launcher
            and not flyout_dragging and not at_edge
            and not menu_open and not cursor_over_menu and not flyout_modal and not launcher_modal
            and not widget_over and not widget_busy
        )
        fg_switched_to_shell = (fg_now != self._prev_fg_hwnd and is_shell_fg)
        self._prev_fg_hwnd = fg_now

        if user32.IsIconic(self.hwnd):
            try:
                self._show_without_activation()
            except Exception:
                pass

        # Instant recovery when user clicks Taskbar 'Mostrar escritorio' or Win+D
        if fg_switched_to_shell and not self._find_lowest_app_above_desktop():
            try:
                self.root.attributes("-topmost", True)
                user32.SetWindowPos(self.hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW)
                if mc:
                    mc.sync_z_order(self.is_revealed, 0)
            except Exception:
                pass

        # Periodically refresh Dockbar battery & clock items if present
        if any(it.get("type") == "battery" for it in self.items):
            if time.monotonic() - getattr(self, "_last_bat_draw_ts", 0.0) >= 4.0:
                self._last_bat_draw_ts = time.monotonic()
                self._dirty = True
        if any(it.get("type") == "clock" for it in self.items):
            lt_c = time.localtime()
            st_c = self._normalize_dock_clock_style(self.config_mgr.get("appearance", "dock_clock_style", "cristal"))
            show_sec_c = bool(self.config_mgr.get("appearance", "dock_clock_seconds", False)) or (st_c in ("analog", "analog_light", "analog_gold", "analog_minimal", "neon_ring"))
            ck = f"{lt_c.tm_hour}:{lt_c.tm_min}:{lt_c.tm_sec}" if show_sec_c else f"{lt_c.tm_hour}:{lt_c.tm_min}"
            if ck != getattr(self, "_last_clock_tick", ""):
                self._last_clock_tick = ck
                self._dirty = True

        # A click outside still takes priority over the launch animation.
        if autohide and self.is_revealed and not menu_open and not cursor_over_menu and not flyout_modal and not launcher_modal and not cursor_over_dock and not cursor_over_flyout and not cursor_over_preview and not cursor_over_launcher and not flyout_dragging and not at_edge and not is_ole_dragging and not widget_over and not widget_busy:
            timed_out = not (btn_down_now or flyout_open or preview_open or launcher_open) and time.time() - self.last_leave_time > delay
            if clicked_outside or ((fg_changed_outside or timed_out) and not getattr(self, "bouncing_items", None)):
                self._tuck_behind_windows(reason="click" if clicked_outside else ("fg" if fg_changed_outside else "delay"))
        elif autohide and (not self.is_revealed):
            # Keep dock AND media capsule strictly behind apps when apps exist above desktop, OR above WorkerW during Show Desktop
            try:
                has_topmost = bool(user32.GetWindowLongW(self.hwnd, GWL_EXSTYLE) & 0x00000008)
                anchor_app = self._find_lowest_app_above_desktop()
                has_apps = bool(anchor_app)
                if has_apps and has_topmost:
                    self._tuck_behind_windows(reason="heal_topmost")
                elif (not has_apps) and (not has_topmost):
                    self._place_above_desktop_below_apps()
                # Strict Media Capsule Z-order lockstep (never stays topmost when dock is tucked behind open apps!)
                if mc and mc.hwnd and user32.IsWindow(mc.hwnd) and not cursor_over_capsule:
                    mc_topmost = bool(user32.GetWindowLongW(mc.hwnd, GWL_EXSTYLE) & 0x00000008)
                    if has_apps and (mc_topmost or (fg_now and fg_now != self.hwnd and fg_now != mc.hwnd and not is_shell_fg and self._is_window_above(mc.hwnd, fg_now))):
                        mc.sync_z_order(False, fg_now if (fg_now and not is_shell_fg) else anchor_app)
                    elif (not has_apps) and (not mc_topmost):
                        mc.sync_z_order(False, 0)
            except Exception:
                pass

        # 1b. Sync optional desktop widget lift when Dockbar is activated by hover
        if not show_widgets_hover:
            self._sync_widget_lift(False)
        elif autohide:
            self._sync_widget_lift(self.is_revealed)
        else:
            hovering_dock_area = (
                cursor_over_dock or at_edge or self.mouse_inside_dock
                or flyout_open or preview_open or launcher_open
                or menu_open or cursor_over_menu or flyout_modal or is_ole_dragging
            )
            if hovering_dock_area or (getattr(self, "_widgets_lifted", False) and (widget_over or widget_busy)):
                self._widget_leave_time = time.time()
                self._sync_widget_lift(True)
            elif getattr(self, "_widgets_lifted", False):
                if clicked_outside or fg_changed_outside or (not btn_down_now and (time.time() - getattr(self, "_widget_leave_time", 0.0) > delay)):
                    self._sync_widget_lift(False)

        # 2. Show Desktop recovery & foreground Z-order self-heal
        now_z = time.monotonic()
        z_interval = 0.16 if self.is_revealed else 0.35
        if now_z - getattr(self, "_last_z_scan_ts", 0.0) >= z_interval:
            self._last_z_scan_ts = now_z
            desk, behind_desk = self._inspect_desktop_zorder()
            vis_now = bool(user32.IsWindowVisible(self.hwnd))
            edge_reveal = (
                was_revealed and self.is_revealed and at_edge
                and not (flyout_open or cursor_over_menu or cursor_over_flyout or cursor_over_preview or cursor_over_launcher)
            )
            if behind_desk or not vis_now or edge_reveal:
                try:
                    if not vis_now:
                        self._show_without_activation()
                        self._dirty = True
                    if self.is_revealed:
                        self.root.attributes("-topmost", True)
                        user32.SetWindowPos(self.hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW)
                        if mc:
                            mc.sync_z_order(True, 0)
                    else:
                        self._place_above_desktop_below_apps()
                except Exception:
                    pass
            elif autohide and (not self.is_revealed) and fg_now and fg_now != self.hwnd and not is_shell_fg:
                if mc and mc.hwnd and user32.IsWindow(mc.hwnd) and not cursor_over_capsule and self._is_window_above(mc.hwnd, fg_now):
                    mc.sync_z_order(False, fg_now)
                try:
                    if user32.IsWindowVisible(fg_now) and not user32.IsIconic(fg_now) and self._find_lowest_app_above_desktop():
                        fg_pid = wintypes.DWORD()
                        user32.GetWindowThreadProcessId(fg_now, ctypes.byref(fg_pid))
                        if fg_pid.value and fg_pid.value != os.getpid():
                            if self._is_window_above(self.hwnd, fg_now):
                                self._place_above_desktop_below_apps()
                                if self._is_window_above(self.hwnd, fg_now):
                                    user32.SetWindowPos(self.hwnd, HWND_NOTOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE)
                                    user32.SetWindowPos(self.hwnd, fg_now, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE)
                except Exception:
                    pass

        # 3. Low-RAM friendly idle trim: once per hide, after 12s fully idle (no menu/flyout/preview/drag)
        if (not self.is_revealed and not menu_open and not flyout_open and not preview_open
                and not is_ole_dragging and not btn_down_now and not getattr(self, "_idle_trimmed", True)
                and (time.time() - getattr(self, "_tucked_at", time.time())) >= 12.0):
            self._idle_trimmed = True
            self._idle_memory_trim()

        poll_ms = 25 if (self.is_revealed or at_edge or cursor_over_dock or cursor_over_flyout or cursor_over_preview or btn_down_now or is_ole_dragging) else 80
        self.edge_check_job = self.root.after(poll_ms, self._check_edge_sensor)

    # -------------------------------------------------------------
    # Actions: Drag & Drop (Reorder / Merge into Group), Launching, Context Menus
    # -------------------------------------------------------------
    def _close_html_panels(self, force=False, reason="dock_click"):
        if not force and self.config_mgr and bool(self.config_mgr.get("general", "settings_keep_open", False)):
            return
        try:
            import settings_server
            settings_server.close_settings_ui(force=force, reason=reason)
        except Exception:
            pass

    def _on_button_press(self, event):
        self._close_html_panels()
        self._cancel_hover_preview_timer()
        self._close_active_preview()
        self.press_x = event.x
        self.press_y = event.y
        self.press_time = time.monotonic()
        self.pressed_idx = self._get_item_index_at(event.x, event.y)
        self.is_dragging_item = False
        self.drag_target_idx = None
        self.drag_merge_mode = False

    def _on_middle_click(self, event):
        self._close_html_panels()
        self._cancel_hover_preview_timer()
        self._close_active_preview()
        idx = self._get_item_index_at(event.x, event.y)
        if idx is not None and 0 <= idx < len(self.items):
            item = self.items[idx]
            if item.get("type") == "app":
                self._launch_item(item)
            elif item.get("type") == "group":
                self._trigger_launch_effect(item.get("id"))
                self._open_group_flyout(item, self.item_rects[idx])
            elif item.get("type") == "action":
                self._execute_system_action(item.get("action_type"), owner_item=item)
            elif item.get("type") == "running_win":
                self._activate_window(item.get("hwnd"), item_id=item.get("id"))

    def _on_button_drag(self, event):
        if self.config_mgr.get("general", "locked", False):
            return
        if self.pressed_idx is None or self.pressed_idx >= len(self.items):
            return

        dx = event.x - self.press_x
        dy = event.y - self.press_y
        if not self.is_dragging_item and (abs(dx) > 7 or abs(dy) > 7):
            pressed_it = self.items[self.pressed_idx]
            if pressed_it.get("type") != "separator" and not pressed_it.get("is_dynamic"):
                self.is_dragging_item = True

        if self.is_dragging_item:
            self.drag_cur_x = event.x
            self.drag_cur_y = event.y
            target_idx = None
            target_pin_idx = None
            merge_mode = False

            src_pin = self._display_idx_to_pinned_idx(self.pressed_idx)
            src_type = self.pinned_items[src_pin].get("type") if (src_pin is not None and 0 <= src_pin < len(self.pinned_items)) else None
            src_groupable = src_type in ("app", "action", "group")
            for disp_i, pin_i in enumerate(self._disp_to_pinned):
                if pin_i is None or disp_i >= len(self.item_rects):
                    continue
                rect = self.item_rects[disp_i]
                center_x = (rect[0] + rect[2]) / 2.0
                item_w = rect[2] - rect[0]

                # Hovering directly over another pinned app, system action, or group (excluding itself)
                if src_groupable and abs(event.x - center_x) < (item_w * 0.42) and pin_i != src_pin:
                    if self.pinned_items[pin_i].get("type") in ("app", "group", "action"):
                        target_idx = disp_i
                        target_pin_idx = pin_i
                        merge_mode = True
                        break
                elif event.x < center_x:
                    target_idx = disp_i
                    target_pin_idx = pin_i
                    merge_mode = False
                    break

            if target_idx is None:
                target_idx = len(self.item_rects)
                target_pin_idx = len(self.pinned_items)
                merge_mode = False

            self.drag_target_idx = target_idx
            self.drag_target_pin_idx = target_pin_idx
            self.drag_merge_mode = merge_mode
            self._render_composite_dock()

    def _on_button_release(self, event):
        if self.is_dragging_item:
            src_idx = self._display_idx_to_pinned_idx(self.pressed_idx)
            tgt_idx = self.drag_target_pin_idx if self.drag_target_pin_idx is not None else self._display_insert_to_pinned_idx(self.drag_target_idx)
            is_merge = self.drag_merge_mode

            self.is_dragging_item = False
            self.pressed_idx = None
            self.drag_target_idx = None
            self.drag_target_pin_idx = None
            self.drag_merge_mode = False

            if is_merge and tgt_idx is not None and src_idx is not None and src_idx != tgt_idx:
                self.config_mgr.merge_into_group(src_idx, tgt_idx)
                self.reload_items()
                self.update_geometry()
            elif tgt_idx is not None and src_idx is not None:
                to_idx = tgt_idx
                if to_idx > src_idx:
                    to_idx -= 1
                if 0 <= to_idx < len(self.pinned_items) and to_idx != src_idx:
                    self.config_mgr.move_item(src_idx, to_idx)
                    self.reload_items()
                    self.update_geometry()
                else:
                    self._render_composite_dock()
            else:
                self._render_composite_dock()
        else:
            # Simple short click without dragging (long holds >= 0.42s or drag-off do NOT launch!)
            held = time.monotonic() - getattr(self, "press_time", 0.0)
            idx = self.pressed_idx
            self.pressed_idx = None
            rel_idx = self._get_item_index_at(event.x, event.y)
            if held >= 0.42 or rel_idx != idx:
                return
            if idx is not None and 0 <= idx < len(self.items):
                item = self.items[idx]
                it_type = item.get("type")
                if it_type == "app":
                    shift_held = bool(getattr(event, "state", 0) & 0x0001)
                    if shift_held:
                        self._launch_item(item)
                    else:
                        self._refresh_open_windows_now()
                        wins, _ = self.get_matching_windows(item)
                        if not wins:
                            self._launch_item(item)
                        elif len(wins) == 1 and (wins[0]["iconic"] or wins[0]["hwnd"] != user32.GetForegroundWindow()):
                            self._activate_window(wins[0]["hwnd"], item_id=item.get("id"))
                        else:
                            self._trigger_launch_effect(item.get("id"))
                            self._open_window_preview(item, self.item_rects[idx], wins=wins)
                elif it_type == "group":
                    self._trigger_launch_effect(item.get("id"))
                    self._open_group_flyout(item, self.item_rects[idx])
                elif it_type == "action":
                    self._execute_system_action(item.get("action_type"), anchor_rect=self.item_rects[idx], owner_item=item)
                elif it_type == "battery":
                    self._trigger_launch_effect(item.get("id"))
                    self._open_power_options()
                elif it_type == "clock":
                    self._trigger_launch_effect(item.get("id"))
                    os.startfile("ms-settings:dateandtime")
                elif it_type == "running_win":
                    self._activate_window(item.get("hwnd"), item_id=item.get("id"))

    def _open_group_flyout(self, group_item, item_rect):
        try:
            self._cancel_hover_preview_timer()
            self._cancel_hover_launcher_timer()
            self._close_active_preview()
            self._close_active_launcher()
            if self.active_flyout and self.active_flyout.window and self.active_flyout.window.winfo_exists():
                try:
                    self.active_flyout.close()
                except Exception:
                    pass
                self.active_flyout = None

            from group_flyout import GroupFlyout
            def on_launch(sub_item):
                if sub_item.get("type") == "action":
                    self._trigger_launch_effect(group_item.get("id"))
                    self._execute_system_action(sub_item.get("action_type"), anchor_rect=item_rect)
                else:
                    self._launch_item(sub_item, owner_id=group_item.get("id"))
            
            def on_modified(action=None, group_id=None, child_id=None):
                if action == "ungroup" and group_id:
                    self.config_mgr.ungroup(group_id)
                elif action == "extract" and group_id and child_id is not None:
                    self.config_mgr.extract_from_group(group_id, child_id)
                else:
                    self.config_mgr._dirty_sections.add("items")
                    self.config_mgr.save()
                self.reload_items()
                self.update_geometry()
                self._render_composite_dock()

            def on_close():
                self.active_flyout = None
                self.flyout_leave_time = 0

            def on_pick_child_icon(group_id, child_id):
                if self.on_open_settings:
                    try:
                        self.on_open_settings(pick_icon_id=group_id, child_id=child_id)
                    except TypeError:
                        self.on_open_settings()

            pos = self.config_mgr.get("general", "position", "bottom")
            self.active_flyout = GroupFlyout(
                self.root,
                group_item,
                item_rect,
                dock_pos=pos,
                on_launch=on_launch,
                on_group_modified=on_modified,
                on_close=on_close,
                on_pick_child_icon=on_pick_child_icon,
                get_item_windows_fn=self.get_matching_windows,
                refresh_windows_fn=self._refresh_open_windows_now,
                on_activate_window=lambda hw: self._activate_window(hw, item_id=group_item.get("id")),
                on_close_windows=lambda sub: self.close_item_windows(sub),
                on_kill_process=lambda sub: self.terminate_item_processes(sub),
                is_locked_fn=lambda: bool(self.config_mgr.get("general", "locked", False)),
                config_mgr=self.config_mgr,
            )
        except Exception as e:
            print(f"[Dock] Error opening group flyout: {e}")

    def toggle_spotlight(self):
        """Toggles the Universal Spotlight search bar."""
        if getattr(self, "active_spotlight", None) and self.active_spotlight.window and self.active_spotlight.window.winfo_exists():
            try:
                self.active_spotlight.close()
            except Exception:
                pass
            self.active_spotlight = None
        else:
            if getattr(self, "active_launcher", None):
                try:
                    self.active_launcher.close()
                except Exception:
                    pass
                self.active_launcher = None
            if getattr(self, "active_launchpad", None):
                try:
                    self.active_launchpad.close()
                except Exception:
                    pass
                self.active_launchpad = None
            from spotlight_window import UniversalSpotlight
            def _on_sp_close():
                self.active_spotlight = None
            self.active_spotlight = UniversalSpotlight(
                self.root,
                on_close=_on_sp_close,
                config_mgr=self.config_mgr,
                on_add_to_dock=self._add_app_from_launcher,
                on_toast=self._show_toast,
            )

    def toggle_launchpad(self):
        """Toggles the Fullscreen macOS-style Launchpad."""
        if getattr(self, "active_launchpad", None) and self.active_launchpad.window and self.active_launchpad.window.winfo_exists():
            try:
                self.active_launchpad.close()
            except Exception:
                pass
            self.active_launchpad = None
        else:
            if getattr(self, "active_launcher", None):
                try:
                    self.active_launcher.close()
                except Exception:
                    pass
                self.active_launcher = None
            if getattr(self, "active_spotlight", None):
                try:
                    self.active_spotlight.close()
                except Exception:
                    pass
                self.active_spotlight = None
            from launchpad_window import FullscreenLaunchpad
            def _on_lp_close():
                self.active_launchpad = None
            self.active_launchpad = FullscreenLaunchpad(
                self.root,
                on_close=_on_lp_close,
                config_mgr=self.config_mgr,
                on_add_to_dock=self._add_app_from_launcher,
                on_open_settings=self.on_open_settings,
            )

    def _open_custom_launcher(self, owner_item=None, anchor_rect=None, activate_on_open=True):
        from app_launcher import CustomAppLauncher
        self._close_active_preview()
        if self.active_flyout and self.active_flyout.window and self.active_flyout.window.winfo_exists():
            try:
                self.active_flyout.close()
            except Exception:
                pass
            self.active_flyout = None
        self._close_active_launcher(animate=False)

        pos = self.config_mgr.get("general", "position", "bottom")
        owner_id = owner_item.get("id") if owner_item else None

        def _on_launch_done():
            self.active_launcher = None
            self._launcher_owner_id = None
            self.launcher_leave_time = 0

        ax, ay = None, None
        owner_screen_rect = None
        if anchor_rect:
            dx = getattr(self, "dock_x", 0)
            dy = getattr(self, "dock_y", 0)
            owner_screen_rect = (
                int(dx + anchor_rect[0]),
                int(dy + anchor_rect[1]),
                int(dx + anchor_rect[2]),
                int(dy + anchor_rect[3]),
            )
            ax = int(dx + (anchor_rect[0] + anchor_rect[2]) // 2)
            pb = getattr(self, "pill_bounds", (0, 0, getattr(self, "dock_w", 600), getattr(self, "dock_h", 80)))
            if pos == "bottom":
                ay = int(dy + pb[1])
            elif pos == "top":
                ay = int(dy + pb[3])
            elif pos == "left":
                ax = int(dx + pb[2])
                ay = int(dy + (anchor_rect[1] + anchor_rect[3]) // 2)
            else:
                ax = int(dx + pb[0])
                ay = int(dy + (anchor_rect[1] + anchor_rect[3]) // 2)

        self._launcher_owner_id = owner_id
        self.launcher_leave_time = 0
        self.active_launcher = CustomAppLauncher(
            self.root,
            dock_pos=pos,
            anchor_x=ax,
            anchor_y=ay,
            on_close=_on_launch_done,
            on_launch_feedback=lambda: self._trigger_launch_effect(owner_id),
            on_add_to_dock=self._add_app_from_launcher,
            get_dock_groups=self._get_dock_groups,
            on_add_to_group=self._add_app_from_launcher_to_group,
            config_mgr=self.config_mgr,
            activate_on_open=activate_on_open,
            owner_rect=owner_screen_rect,
        )

    def _execute_system_action(self, action_type, anchor_rect=None, owner_item=None):
        if owner_item:
            self._trigger_launch_effect(owner_item.get("id"))
        try:
            if action_type == "spotlight":
                self.toggle_spotlight()
                return
            elif action_type == "launchpad":
                self.toggle_launchpad()
                return
            elif action_type == "app_launcher":
                self._cancel_hover_launcher_timer()
                mode = self.config_mgr.get("general", "launcher_mode", "custom")
                if mode == "fullscreen":
                    self.toggle_launchpad()
                    return
                elif mode == "windows":
                    from app_launcher import open_windows_start_menu
                    open_windows_start_menu()
                else:
                    if self.active_launcher and self.active_launcher.window and self.active_launcher.window.winfo_exists():
                        if getattr(self.active_launcher, "opened_by_hover", False):
                            self.active_launcher.activate_for_typing()
                        else:
                            self._close_active_launcher()
                    else:
                        self._open_custom_launcher(owner_item=owner_item, anchor_rect=anchor_rect, activate_on_open=True)
                return
            if action_type == "show_desktop":
                try:
                    import pythoncom
                    import win32com.client
                    try:
                        pythoncom.CoInitialize()
                    except Exception:
                        pass
                    win32com.client.Dispatch("Shell.Application").ToggleDesktop()
                except Exception:
                    try:
                        VK_LWIN = 0x5B
                        VK_D = 0x44
                        KEYEVENTF_KEYUP = 0x0002
                        user32.keybd_event(VK_LWIN, 0, 0, 0)
                        user32.keybd_event(VK_D, 0, 0, 0)
                        user32.keybd_event(VK_D, 0, KEYEVENTF_KEYUP, 0)
                        user32.keybd_event(VK_LWIN, 0, KEYEVENTF_KEYUP, 0)
                    except Exception:
                        pass
                # Re-assert Dockbar visibility on the Desktop right after Windows finishes Show Desktop
                self.root.after(90, self._ensure_visible_on_desktop)
                self.root.after(260, self._ensure_visible_on_desktop)
                self.root.after(520, self._ensure_visible_on_desktop)
            elif action_type == "lock_pc":
                ctypes.windll.user32.LockWorkStation()
            elif action_type == "taskmgr":
                subprocess.Popen(["taskmgr.exe"])
            elif action_type == "recycle_bin":
                subprocess.Popen(["explorer.exe", "::{645FF040-5081-101B-9F08-00AA002F954E}"])
            elif action_type == "snipping_tool":
                try:
                    os.startfile("ms-screenclip:")
                except Exception:
                    subprocess.Popen(["snippingtool.exe"])
            elif action_type == "settings":
                os.startfile("ms-settings:")
            elif action_type == "display_settings":
                os.startfile("ms-settings:display")
            elif action_type == "sound_settings":
                os.startfile("ms-settings:sound")
            elif action_type == "apps_features":
                os.startfile("ms-settings:appsfeatures")
            elif action_type == "control_panel":
                subprocess.Popen(["control.exe"])
            elif action_type == "network_settings":
                os.startfile("ms-settings:network")
            elif action_type == "bluetooth_settings":
                os.startfile("ms-settings:bluetooth")
            elif action_type == "shutdown_pc":
                subprocess.Popen(["shutdown.exe", "/s", "/t", "0"], creationflags=0x08000000)
            elif action_type == "restart_pc":
                subprocess.Popen(["shutdown.exe", "/r", "/t", "0"], creationflags=0x08000000)
            elif action_type == "logoff_pc":
                subprocess.Popen(["shutdown.exe", "/l"], creationflags=0x08000000)
            elif action_type == "dock_settings":
                self._open_settings()
            elif action_type == "dock_exit":
                self.close()
        except Exception as e:
            print(f"[Dock] Error executing action {action_type}: {e}")

    def _ungroup_item(self, item):
        self.config_mgr.ungroup(item.get("id"))
        self.reload_items()
        self.update_geometry()

    def _add_share_submenu(self, menu, target, name=""):
        raw = (target or "").strip()
        if not raw or raw.lower().startswith("shell:"):
            return
        res = resolve_shortcut_target(raw)
        local_p = res if (res and os.path.exists(res)) else (raw if os.path.exists(raw) else "")
        is_web = raw.lower().startswith(("http://", "https://"))
        if not local_p and not is_web:
            return
        sec_sh = menu.add_section("Compartir", expanded=False)
        if local_p:
            sec_sh.add_command(
                "Copiar archivo (pegar para compartir)",
                lambda p=local_p: self._show_toast("Archivo copiado para pegar y compartir" if copy_files_to_clipboard([p]) else "No se pudo copiar archivo"),
            )
            sec_sh.add_command("Enviar por correo electrónico...", lambda p=local_p, n=name: share_path_via_email(p, n))
            sec_sh.add_command(
                "Copiar ruta del archivo",
                lambda p=local_p: self._show_toast("Ruta copiada al portapapeles" if copy_text_to_clipboard(p) else "Error al copiar ruta"),
            )
            sec_sh.add_separator()
            sec_sh.add_command("Propiedades de Windows...", lambda p=local_p: show_file_properties(p))
        else:
            sec_sh.add_command(
                "Copiar enlace",
                lambda p=raw: self._show_toast("Enlace copiado al portapapeles" if copy_text_to_clipboard(p) else "Error al copiar enlace"),
            )
            sec_sh.add_command("Enviar enlace por correo...", lambda p=raw, n=name: share_path_via_email(p, n))

    def _on_right_click(self, event):
        self._close_html_panels()
        self._cancel_hover_preview_timer()
        self._close_active_preview()
        self._refresh_open_windows_now()
        idx = self._get_item_index_at(event.x, event.y)
        menu = CustomMenu(self.root)

        if idx is not None and 0 <= idx < len(self.items):
            item = self.items[idx]
            if item.get("type") == "app":
                menu.add_header(f"Elemento · {(item.get('name') or 'Aplicación')[:24]}")
                menu.add_command("Cambiar icono...", lambda: self._pick_custom_icon(item), accent=CustomMenu.YELLOW)
                wins, can_kill = self.get_matching_windows(item)
                if wins:
                    if len(wins) == 1:
                        menu.add_command("Mostrar ventana abierta", lambda hw=wins[0]["hwnd"]: self._activate_window(hw, item_id=item.get("id")))
                    else:
                        menu.add_command(f"Elegir ventana abierta ({len(wins)})...", lambda it=item, r=self.item_rects[idx]: self._open_window_preview(it, r))
                    menu.add_command(f"Abrir nueva ventana de {item.get('name')}", lambda: self._launch_item(item))
                    close_lbl = "Cerrar ventana" if len(wins) == 1 else f"Cerrar todas las ventanas ({len(wins)})"
                    menu.add_command(close_lbl, lambda it=item: self.close_item_windows(it), danger=not can_kill)
                    if can_kill:
                        menu.add_command("Finalizar tarea", lambda it=item: self.terminate_item_processes(it), danger=True)
                else:
                    menu.add_command(f"Abrir {item.get('name')}", lambda: self._launch_item(item))

                raw_tgt = (item.get("target") or "").strip()
                res_tgt = resolve_shortcut_target(raw_tgt) if raw_tgt else ""
                has_local = bool((res_tgt and os.path.exists(res_tgt)) or (raw_tgt and os.path.exists(raw_tgt)))
                if has_local:
                    menu.add_command("Abrir ubicación del archivo", lambda it=item: self._open_file_location(it))
                self._add_share_submenu(menu, raw_tgt, item.get("name", ""))

                self._add_icon_size_submenu(menu, item)

                sec_item = menu.add_section("Editar y gestionar", expanded=False)
                sec_item.add_command("Restaurar icono original", lambda it=item: self._restore_original_icon(it), accent=CustomMenu.RED)
                sec_item.add_command("Cambiar nombre...", lambda: self._rename_item(item))
                sec_item.add_separator()
                sec_item.add_command("Ejecutar como administrador", lambda: self._launch_as_admin(item))
                sec_item.add_command("Insertar separador aquí", lambda: self._insert_separator(idx))
                sec_item.add_separator()
                sec_item.add_command("Quitar del Dock", lambda: self._remove_item(item), danger=True, accent=CustomMenu.RED)

                sec_mv = menu.add_section("Mover a carpeta", expanded=False)
                sec_mv.add_command("Crear nueva carpeta con este elemento...", lambda it=item: self._wrap_item_in_new_group(it))
                existing_groups = [g for g in self.pinned_items if g.get("type") == "group"]
                if existing_groups:
                    sec_mv.add_separator()
                    for grp in existing_groups:
                        gid = grp.get("id")
                        gname = grp.get("name", "Carpeta")
                        sec_mv.add_command(f"Carpeta: {gname}", lambda it=item, target_gid=gid: self._move_item_to_existing_group(it, target_gid))
                menu.add_separator()
            elif item.get("type") == "group":
                menu.add_header(f"Carpeta · {(item.get('name') or 'Carpeta')[:24]}")
                menu.add_command("Cambiar icono de carpeta...", lambda: self._pick_custom_icon(item), accent=CustomMenu.YELLOW)
                wins, can_kill = self.get_matching_windows(item)
                menu.add_command(f"Abrir carpeta {item.get('name')}", lambda: self._open_group_flyout(item, self.item_rects[idx]))
                if wins:
                    menu.add_command(f"Cerrar ventanas abiertas ({len(wins)})", lambda it=item: self.close_item_windows(it), danger=not can_kill)
                    if can_kill:
                        menu.add_command("Finalizar tareas de la carpeta", lambda it=item: self.terminate_item_processes(it), danger=True)

                self._add_icon_size_submenu(menu, item)

                sec_grp = menu.add_section("Opciones de carpeta", expanded=False)
                if item.get("icon_path"):
                    sec_grp.add_command("Restaurar icono original de carpeta", lambda it=item: self._restore_original_icon(it), accent=CustomMenu.RED)
                sec_grp.add_command("Renombrar carpeta...", lambda: self._rename_item(item))
                sec_grp.add_command("Desagrupar elementos", lambda: self._ungroup_item(item))
                sec_grp.add_command("Insertar separador aquí", lambda: self._insert_separator(idx))
                sec_grp.add_separator()
                sec_grp.add_command("Quitar carpeta del Dock", lambda: self._remove_item(item), danger=True, accent=CustomMenu.RED)

                sec_grp_act = menu.add_section("Añadir acción a esta carpeta", expanded=False)
                gid = item.get("id")
                for act_entry in self._windows_action_menu_defs():
                    if act_entry is None:
                        sec_grp_act.add_separator()
                    else:
                        a_type, a_lbl, a_name, a_danger = act_entry
                        sec_grp_act.add_command(a_lbl, lambda g=gid, t=a_type, n=a_name: self._add_system_action_to_group(g, t, n), danger=a_danger)
                menu.add_separator()
            elif item.get("type") == "action":
                menu.add_header(f"Acción · {(item.get('name') or 'Sistema')[:24]}")
                menu.add_command("Cambiar icono...", lambda: self._pick_custom_icon(item), accent=CustomMenu.YELLOW)
                menu.add_command(f"Ejecutar {item.get('name')}", lambda: self._execute_system_action(item.get("action_type"), owner_item=item))

                self._add_icon_size_submenu(menu, item)

                sec_act = menu.add_section("Editar y gestionar", expanded=False)
                if item.get("icon_path"):
                    sec_act.add_command("Restaurar icono original", lambda it=item: self._restore_original_icon(it), accent=CustomMenu.RED)
                sec_act.add_command("Cambiar nombre...", lambda: self._rename_item(item))
                sec_act.add_command("Insertar separador aquí", lambda: self._insert_separator(idx))
                sec_act.add_separator()
                sec_act.add_command("Quitar del Dock", lambda: self._remove_item(item), danger=True, accent=CustomMenu.RED)

                sec_mv = menu.add_section("Mover a carpeta", expanded=False)
                sec_mv.add_command("Crear nueva carpeta con esta acción...", lambda it=item: self._wrap_item_in_new_group(it))
                existing_groups = [g for g in self.pinned_items if g.get("type") == "group"]
                if existing_groups:
                    sec_mv.add_separator()
                    for grp in existing_groups:
                        gid = grp.get("id")
                        gname = grp.get("name", "Carpeta")
                        sec_mv.add_command(f"Carpeta: {gname}", lambda it=item, target_gid=gid: self._move_item_to_existing_group(it, target_gid))
                menu.add_separator()
            elif item.get("type") == "running_win":
                wins, can_kill = self.get_matching_windows(item)
                menu.add_header("Programa / Ventana Abierta")
                menu.add_command(f"Mostrar {item.get('name')}", lambda hw=item.get("hwnd"): self._activate_window(hw, item_id=item.get("id")))
                menu.add_command("Anclar permanentemente a la Dockbar", lambda it=item: self._pin_running_app(it))
                raw_tgt = (item.get("target") or "").strip()
                if raw_tgt and os.path.exists(raw_tgt):
                    menu.add_command("Abrir ubicación del archivo", lambda it=item: self._open_file_location(it))
                self._add_share_submenu(menu, raw_tgt, item.get("name", ""))
                cur_owp = (self.config_mgr.get("general", "open_windows_position", "right") or "right").lower()
                sec_owp = menu.add_section("Posición de ventanas abiertas", expanded=False)
                sec_owp.add_command("A la izquierda", lambda: self._set_open_windows_position("left"), checked=(cur_owp == "left"))
                sec_owp.add_command("En medio (Centro)", lambda: self._set_open_windows_position("center"), checked=(cur_owp == "center"))
                sec_owp.add_command("A la derecha", lambda: self._set_open_windows_position("right"), checked=(cur_owp == "right"))
                menu.add_command("Cerrar ventana", lambda hw=item.get("hwnd"): self._close_running_window(hw), danger=not can_kill)
                if can_kill:
                    menu.add_command("Finalizar tarea", lambda it=item: self.terminate_item_processes(it), danger=True)
                menu.add_separator()
            elif item.get("type") == "battery":
                menu.add_header("Widget de Batería en Dockbar")
                cur_bs = (self.config_mgr.get("appearance", "dock_battery_style", "ring") or "ring").lower()
                sec_bs = menu.add_section("Estilo de Batería en Dock", expanded=True)
                for bst_id, bst_lbl in [("ring", "Anillo Circular"), ("bar", "Barra Clásica"), ("pill", "Píldora"), ("minimal", "Minimalista")]:
                    sec_bs.add_command(bst_lbl, lambda s=bst_id: self._set_dock_battery_style(s), checked=(cur_bs == bst_id))
                menu.add_command("Configuración de Energía Windows...", self._open_power_options)
                menu.add_command("Insertar separador aquí", lambda: self._insert_separator(idx))
                menu.add_command("Quitar batería del Dock", lambda: self._remove_item(item), danger=True, accent=CustomMenu.RED)
                menu.add_separator()
            elif item.get("type") == "clock":
                menu.add_header("Widget de Reloj en Dockbar")
                cur_cs = self._normalize_dock_clock_style(self.config_mgr.get("appearance", "dock_clock_style", "cristal"))
                cur_ap = self._get_dock_clock_aspect_key()
                cur_sc = self._get_dock_clock_scale()

                sec_ap = menu.add_section("Proporción del Reloj", expanded=False)
                for ap_id, ap_lbl in (
                    ("1_1", "Cuadrado (1:1)"),
                    ("4_3", "Compacto (4:3)"),
                    ("5_3", "Horizontal (5:3)"),
                    ("2_1", "Panorámico (2:1)"),
                ):
                    sec_ap.add_command(ap_lbl, lambda a=ap_id: self._set_dock_clock_opt("dock_clock_aspect", a), checked=(cur_ap == ap_id))

                sec_sz = menu.add_section("Tamaño del Reloj", expanded=False)
                for sc_val, sc_lbl in ((0.80, "Compacto (80%)"), (1.0, "Estándar (100%)"), (1.15, "Grande (115%)"), (1.30, "Extra Grande (130%)")):
                    sec_sz.add_command(sc_lbl, lambda v=sc_val: self._set_dock_clock_opt("dock_clock_scale", v), checked=(abs(cur_sc - sc_val) < 0.06))

                cur_ff = (self.config_mgr.get("appearance", "dock_clock_font_family", "Segoe UI") or "Segoe UI").strip()
                try:
                    cur_fsc = float(self.config_mgr.get("appearance", "dock_clock_font_scale", 1.0) or 1.0)
                except Exception:
                    cur_fsc = 1.0
                cur_fb = bool(self.config_mgr.get("appearance", "dock_clock_font_bold", True))
                cur_fi = bool(self.config_mgr.get("appearance", "dock_clock_font_italic", False))
                sec_ty = menu.add_section("Tipografía de Letras", expanded=False)
                for ff_opt in ("Segoe UI", "Calibri", "Arial", "Consolas", "Georgia", "Trebuchet MS", "Verdana"):
                    sec_ty.add_command(f"Fuente: {ff_opt}", lambda f=ff_opt: self._set_dock_clock_opt("dock_clock_font_family", f), checked=(cur_ff == ff_opt))
                sec_ty.add_separator()
                for fsv, fsl in ((0.80, "Letras 80%"), (1.0, "Letras 100%"), (1.20, "Letras 120%"), (1.40, "Letras 140%")):
                    sec_ty.add_command(fsl, lambda v=fsv: self._set_dock_clock_opt("dock_clock_font_scale", v), checked=(abs(cur_fsc - fsv) < 0.06))
                sec_ty.add_separator()
                sec_ty.add_command("Negrita", lambda: self._set_dock_clock_opt("dock_clock_font_bold", not cur_fb), checked=cur_fb)
                sec_ty.add_command("Cursiva", lambda: self._set_dock_clock_opt("dock_clock_font_italic", not cur_fi), checked=cur_fi)

                sec_cs = menu.add_section("Estilo Visual del Reloj", expanded=True)
                for cst_id, cst_lbl in [
                    ("cristal", "Cristal Oscuro"),
                    ("glass_split", "Doble Columna Cristal"),
                    ("flip", "Flip Retro"),
                    ("neon", "Neón Digital"),
                    ("minimal", "Minimalista"),
                    ("pill", "Píldora Azul"),
                    ("led", "LED Estudio"),
                    ("analog", "Analógico Oscuro"),
                    ("analog_light", "Analógico Suizo (Claro)"),
                    ("analog_gold", "Analógico Dorado (Lujo)"),
                    ("analog_minimal", "Analógico Minimalista"),
                    ("neon_ring", "Anillo Neón"),
                ]:
                    sec_cs.add_command(cst_lbl, lambda s=cst_id: self._set_dock_clock_opt("dock_clock_style", s), checked=(cur_cs == cst_id))
                menu.add_command("Formato 24 horas", lambda: self._set_dock_clock_opt("dock_clock_24h", not bool(self.config_mgr.get("appearance", "dock_clock_24h", True))), checked=bool(self.config_mgr.get("appearance", "dock_clock_24h", True)))
                menu.add_command("Mostrar segundero", lambda: self._set_dock_clock_opt("dock_clock_seconds", not bool(self.config_mgr.get("appearance", "dock_clock_seconds", False))), checked=bool(self.config_mgr.get("appearance", "dock_clock_seconds", False)))
                menu.add_command("Mostrar fecha", lambda: self._set_dock_clock_opt("dock_clock_show_date", not bool(self.config_mgr.get("appearance", "dock_clock_show_date", True))), checked=bool(self.config_mgr.get("appearance", "dock_clock_show_date", True)))
                menu.add_command("Fecha y Hora de Windows...", lambda: os.startfile("ms-settings:dateandtime"))
                menu.add_command("Insertar separador aquí", lambda: self._insert_separator(idx))
                menu.add_command("Quitar reloj del Dock", lambda: self._remove_item(item), danger=True, accent=CustomMenu.RED)
                menu.add_separator()
            elif item.get("type") == "separator" and not item.get("is_dynamic"):
                menu.add_command("Quitar separador", lambda: self._remove_item(item), danger=True, accent=CustomMenu.RED)
                menu.add_separator()

        # General Dock options (categorized with clean monochrome headers)
        clicked_empty = not (idx is not None and 0 <= idx < len(self.items))
        menu.add_header("Añadir")
        sec_add = menu.add_section("Añadir a la Dockbar", expanded=clicked_empty)
        sec_add.add_command("Añadir programa o archivo...", self._add_item_manually)
        sec_add.add_command("Crear nueva carpeta...", self._create_empty_group)
        sec_add.add_command("Widget: Reloj y Fecha en Dockbar", self._add_clock_dock_item)
        sec_add.add_command("Widget: Porcentaje de Batería", self._add_battery_dock_item)
        sec_add.add_command("Botón: Lanzador de Apps (Inicio)", lambda: self._add_system_action("app_launcher", "Aplicaciones"))
        sec_add.add_command("Botón: Spotlight Universal", lambda: self._add_system_action("spotlight", "Spotlight"))
        sec_add.add_command("Botón: Launchpad Pantalla Completa", lambda: self._add_system_action("launchpad", "Launchpad"))
        sec_add.add_command("Insertar separador al final", lambda: self._insert_separator(len(self.pinned_items)))
        sec_add.add_separator()
        sec_add.add_command("Botón: Ajustes del Dock", lambda: self._add_system_action("dock_settings", "Ajustes Dock"))
        sec_add.add_command("Botón: Detener Dockbar", lambda: self._add_system_action("dock_exit", "Detener Dock"))

        sec_win = menu.add_section("Acciones de Windows", expanded=False)
        sec_win.add_command("Carpeta: Energía (Apagar, Reiniciar, Bloquear...)", self._add_power_actions_group)
        sec_win.add_separator()
        for act_entry in self._windows_action_menu_defs():
            if act_entry is None:
                sec_win.add_separator()
            else:
                a_type, a_lbl, a_name, a_danger = act_entry
                sec_win.add_command(a_lbl, lambda t=a_type, n=a_name: self._add_system_action(t, n), danger=a_danger)

        menu.add_separator()
        menu.add_header("Dockbar")
        cur_ow_on = bool(self.config_mgr.get("general", "show_open_windows", False))
        cur_owp = (self.config_mgr.get("general", "open_windows_position", "right") or "right").lower()
        sec_ow = menu.add_section("Apps / carpetas abiertas", expanded=False)
        sec_ow.add_command("Mostrar abiertas en Dockbar", self._toggle_show_open_windows, checked=cur_ow_on)
        sec_ow.add_separator()
        sec_ow.add_command("Posición: Izquierda", lambda: self._set_open_windows_position("left"), checked=(cur_owp == "left"))
        sec_ow.add_command("Posición: En medio (Centro)", lambda: self._set_open_windows_position("center"), checked=(cur_owp == "center"))
        sec_ow.add_command("Posición: Derecha", lambda: self._set_open_windows_position("right"), checked=(cur_owp == "right"))
        menu.add_command("Configuración de Alioth Dockbar...", self._open_settings)

        is_std = bool(self.config_mgr.get("appearance", "standardize_icon_sizes", False))
        menu.add_command("Estandarizar tamaño de todos los iconos", self._toggle_standardize_all_icons, checked=is_std)

        is_locked = self.config_mgr.get("general", "locked", False)
        menu.add_command("Bloquear iconos del Dock", self._toggle_lock, checked=is_locked)

        menu.add_separator()
        menu.add_command("Salir de Alioth Dockbar", self.close, danger=True)

        menu.show(event.x_root, event.y_root)

    def _add_icon_size_submenu(self, menu, item):
        """Adds per-item icon size controls + global icon standardization to an item's context menu."""
        if not item:
            return
        cur_scale = float(item.get("icon_scale", 1.0) or 1.0)
        cur_pct = int(round(cur_scale * 100))
        is_norm = bool(item.get("normalize_icon", False))
        is_std_all = bool(self.config_mgr.get("appearance", "standardize_icon_sizes", False))

        sec_sz = menu.add_section(f"Tamaño de este icono ({cur_pct}%)", expanded=False)
        sec_sz.add_command(
            "Ajustar al tamaño estándar del Dock",
            lambda it=item: self._toggle_item_normalize_icon(it),
            checked=(is_norm or is_std_all),
        )
        sec_sz.add_separator()
        sec_sz.add_command("Aumentar tamaño (+10%)", lambda it=item: self._adjust_item_icon_scale(it, +0.10))
        sec_sz.add_command("Reducir tamaño (-10%)", lambda it=item: self._adjust_item_icon_scale(it, -0.10))
        for pct_val in (80, 90, 100, 110, 120):
            sec_sz.add_command(
                f"Escala fija: {pct_val}%",
                lambda it=item, v=pct_val / 100.0: self._set_item_icon_scale(it, v),
                checked=(abs(cur_scale - (pct_val / 100.0)) < 0.03),
            )
        sec_sz.add_separator()
        sec_sz.add_command(
            "Estandarizar TODOS los iconos del Dock",
            self._toggle_standardize_all_icons,
            checked=is_std_all,
        )

    def _toggle_item_normalize_icon(self, item):
        it_id = item.get("id")
        if not it_id:
            return
        new_val = not bool(item.get("normalize_icon", False))
        self.config_mgr.update_item(it_id, {"normalize_icon": new_val})
        self.reload_items()
        self._dirty = True
        self._render_composite_dock()
        self._show_toast("Icono estandarizado" if new_val else "Tamaño original restaurado")

    def _adjust_item_icon_scale(self, item, delta):
        cur = float(item.get("icon_scale", 1.0) or 1.0)
        self._set_item_icon_scale(item, round(max(0.65, min(1.35, cur + delta)), 2))

    def _set_item_icon_scale(self, item, new_scale):
        it_id = item.get("id")
        if not it_id:
            return
        clamped = round(max(0.65, min(1.35, float(new_scale))), 2)
        self.config_mgr.update_item(it_id, {"icon_scale": clamped})
        self.reload_items()
        self._dirty = True
        self._render_composite_dock()
        self._show_toast(f"Escala del icono: {int(round(clamped * 100))}%")

    def _toggle_standardize_all_icons(self):
        cur = bool(self.config_mgr.get("appearance", "standardize_icon_sizes", False))
        new_val = not cur
        self.config_mgr.set("appearance", "standardize_icon_sizes", new_val)
        self.reload_items()
        self._dirty = True
        self._render_composite_dock()
        self._show_toast("Todos los iconos estandarizados" if new_val else "Estandarización global desactivada")

    def _get_item_index_at(self, x, y):
        for i, rect in enumerate(self.item_rects):
            if rect[0] <= x <= rect[2] and rect[1] <= y <= rect[3]:
                return i
        return None

    def _launch_item(self, item, owner_id=None):
        if item.get("type") == "action":
            self._execute_system_action(item.get("action_type"), owner_item=item)
            return
        target = item.get("target", "")
        args = item.get("args", "")
        if not target:
            return

        try:
            launch_target(target, args)
        except Exception as e:
            messagebox.showerror("Error al abrir", f"No se pudo iniciar '{target}':\n{e}", parent=self.root)
            return

        self._trigger_launch_effect(owner_id or item.get("id"), reveal=True)

    def _launch_as_admin(self, item):
        target = item.get("target", "")
        args = item.get("args", "")
        try:
            shell32.ShellExecuteW(None, "runas", target, args, None, 1)
        except Exception as e:
            messagebox.showerror("Error de elevación", f"No se pudo ejecutar como administrador:\n{e}")

    def _open_file_location(self, item):
        target = (item.get("target") or "").strip()
        if target:
            open_file_location(target)

    @staticmethod
    def _windows_action_menu_defs():
        return [
            ("show_desktop", "Mostrar Escritorio", "Mostrar Escritorio", False),
            ("display_settings", "Configuración de Pantalla", "Pantalla", False),
            ("control_panel", "Panel de Control", "Panel de Control", False),
            ("settings", "Configuración de Windows", "Configuración", False),
            ("apps_features", "Desinstalar Aplicaciones", "Desinstalar Apps", False),
            ("sound_settings", "Sonido y Volumen", "Sonido", False),
            ("network_settings", "Red e Internet", "Red", False),
            ("bluetooth_settings", "Bluetooth y Dispositivos", "Bluetooth", False),
            ("taskmgr", "Administrador de Tareas", "Admin. Tareas", False),
            ("recycle_bin", "Papelera de Reciclaje", "Papelera", False),
            ("snipping_tool", "Recortes", "Recortes", False),
            None,
            ("lock_pc", "Bloquear Equipo", "Bloquear Equipo", False),
            ("logoff_pc", "Cerrar Sesión", "Cerrar Sesión", False),
            ("restart_pc", "Reiniciar Equipo", "Reiniciar", False),
            ("shutdown_pc", "Apagar Equipo", "Apagar", True),
        ]

    def _add_system_action(self, action_type, name):
        new_act = {
            "type": "action",
            "name": name,
            "action_type": action_type
        }
        self.config_mgr.add_item(new_act)
        self.reload_items()
        self.update_geometry()

    def _add_system_action_to_group(self, group_id, action_type, name):
        new_act = {
            "id": str(uuid.uuid4()),
            "type": "action",
            "name": name,
            "action_type": action_type
        }
        self.config_mgr.add_child_to_group(group_id, new_act)
        self.reload_items()
        self.update_geometry()
        self._render_composite_dock()

    def _create_empty_group(self):
        name = ask_styled_text("Nueva Carpeta", "Nombre de la nueva carpeta:", initialvalue="Acciones de Windows", parent=self.root)
        if name is None or not name.strip():
            return
        self.config_mgr.create_group(name=name.strip(), items_list=[])
        self.reload_items()
        self.update_geometry()

    def _add_power_actions_group(self):
        power_items = [
            {"id": str(uuid.uuid4()), "type": "action", "name": "Bloquear Equipo", "action_type": "lock_pc"},
            {"id": str(uuid.uuid4()), "type": "action", "name": "Cerrar Sesión", "action_type": "logoff_pc"},
            {"id": str(uuid.uuid4()), "type": "action", "name": "Reiniciar", "action_type": "restart_pc"},
            {"id": str(uuid.uuid4()), "type": "action", "name": "Apagar", "action_type": "shutdown_pc"},
        ]
        self.config_mgr.create_group(name="Energía", items_list=power_items)
        self.reload_items()
        self.update_geometry()

    def _wrap_item_in_new_group(self, item):
        it_id = item.get("id")
        if not it_id:
            return
        default_name = "Energía" if item.get("action_type") in ("shutdown_pc", "restart_pc", "logoff_pc", "lock_pc") else (
            "Acciones de Windows" if item.get("type") == "action" else f"Grupo ({item.get('name', 'Apps')})"
        )
        name = ask_styled_text("Nueva Carpeta", "Nombre de la carpeta:", initialvalue=default_name, parent=self.root)
        if name is None or not name.strip():
            return
        items = self.config_mgr.get_items()
        for i, it in enumerate(items):
            if it.get("id") == it_id:
                new_group = {
                    "id": str(uuid.uuid4()),
                    "type": "group",
                    "name": name.strip(),
                    "icon_path": "",
                    "items": [it],
                }
                items[i] = new_group
                self.config_mgr.set_items(items)
                self.reload_items()
                self.update_geometry()
                return

    def _move_item_to_existing_group(self, item, target_group_id):
        it_id = item.get("id")
        if not it_id or not target_group_id:
            return
        self.config_mgr.move_item_to_group(it_id, target_group_id)
        self.reload_items()
        self.update_geometry()

    def _open_power_options(self):
        for uri in ("ms-settings:powersleep", "ms-settings:batterysaver"):
            try:
                os.startfile(uri)
                return
            except Exception:
                pass
        try:
            subprocess.Popen(["control.exe", "powercfg.cpl"])
        except Exception:
            pass

    def _add_battery_dock_item(self):
        new_bat = {"type": "battery", "name": "Batería"}
        self.config_mgr.add_item(new_bat)
        self.reload_items()
        self.update_geometry()

    def _set_dock_battery_style(self, st_id):
        self.config_mgr.set("appearance", "dock_battery_style", st_id)
        self._bat_icon_cache = None
        self._dirty = True

    def _add_clock_dock_item(self):
        new_clk = {"type": "clock", "name": "Reloj"}
        self.config_mgr.add_item(new_clk)
        self.reload_items()
        self.update_geometry()

    def _set_dock_clock_opt(self, key, val):
        self.config_mgr.set("appearance", key, val)
        self._clock_icon_cache = None
        if key in ("dock_clock_style", "dock_clock_aspect", "dock_clock_scale"):
            self.update_geometry()
        self._dirty = True

    def _restore_original_icon(self, item):
        restored = icon_extractor.restore_original_icon(item)
        item["icon_path"] = restored
        if item.get("id"):
            self.config_mgr.update_item(item["id"], {"icon_path": restored})
        self.reload_items()
        self._render_composite_dock()

    def _pick_custom_icon(self, item):
        # Opens the visual Collections Picker modal (with Explorer fallback button inside!)
        item_id = item.get("id")
        if self.on_open_settings and item_id:
            try:
                self.on_open_settings(pick_icon_id=item_id)
                return
            except TypeError:
                pass
        # Fallback if no HTML settings callback available
        from app_paths import resolve_resource
        initial_dir = resolve_resource("assets", "icon_packs")
        if item.get("type") == "group":
            group_icons_dir = os.path.join(initial_dir, "Carpetas de Colores")
            if os.path.isdir(group_icons_dir):
                initial_dir = group_icons_dir
        path = filedialog.askopenfilename(
            initialdir=initial_dir,
            title="Seleccionar Icono o Imagen (PNG, ICO, DLL, EXE)",
            filetypes=[
                ("Todos los formatos de icono e imagen", "*.png;*.ico;*.dll;*.exe;*.jpg;*.jpeg;*.bmp"),
                ("Imágenes PNG", "*.png"),
                ("Iconos de Windows ICO", "*.ico"),
                ("Librerías y Ejecutables DLL/EXE", "*.dll;*.exe"),
                ("Todos los archivos", "*.*")
            ]
        )
        if path:
            cached_path = icon_extractor.import_custom_icon(path)
            if cached_path:
                item["icon_path"] = cached_path
                self.config_mgr.update_item(item["id"], {"icon_path": cached_path})
                self.reload_items()
                self._render_composite_dock()
            else:
                messagebox.showwarning("Formato no compatible", "No se pudo extraer el icono de este archivo.")

    def _rename_item(self, item):
        new_name = ask_styled_text("Cambiar Nombre", "Introduce la nueva etiqueta para este icono:", initialvalue=item.get("name", ""), parent=self.root)
        if new_name is not None and new_name.strip():
            try:
                self.config_mgr.rename_item(item.get('id'), new_name)
            except (OSError, ValueError, TimeoutError) as exc:
                messagebox.showerror('Cambiar nombre', str(exc), parent=self.root)
                return
            self.reload_items()
            self._render_composite_dock()

    def _insert_separator(self, index):
        new_sep = {"type": "separator"}
        pin_idx = self._display_insert_to_pinned_idx(index)
        self.config_mgr.add_item(new_sep, pin_idx)
        self.reload_items()
        self.update_geometry()

    def _remove_item(self, item):
        self.config_mgr.remove_item(item.get("id"))
        self.reload_items()
        self.update_geometry()

    def _add_item_manually(self):
        path = filedialog.askopenfilename(
            title="Seleccionar Programa o Archivo",
            filetypes=[("Todos los archivos", "*.*")]
        )
        if path:
            self._handle_dropped_files([path], 9999)

    def _toggle_lock(self):
        locked = not self.config_mgr.get("general", "locked", False)
        self.config_mgr.set("general", "locked", locked)

    def _open_settings(self):
        if self.on_open_settings:
            self.on_open_settings()

    def close(self):
        if getattr(self,'_exit_cleanup_started',False):
            return
        self._exit_cleanup_started = True
        self.user_wants_exit = True
        try:
            self._close_resources()
        except Exception as exc:
            print(f'[Dock] Error durante el cierre: {exc}')
        finally:
            try:
                self.root.quit()
            except Exception:
                pass
            try:
                self.root.destroy()
            except Exception:
                pass

    def _close_resources(self):
        callback = getattr(self, "on_before_close", None)
        if callback:
            try:
                callback()
            except Exception as exc:
                print(f'[Dock] Error al cerrar los widgets: {exc}')
        if getattr(self, "_scan_job", None):
            self.root.after_cancel(self._scan_job)
            self._scan_job = None
        if getattr(self, "_idle_trim_job", None):
            self.root.after_cancel(self._idle_trim_job)
            self._idle_trim_job = None
        self._cancel_hover_group_timer()
        self._cancel_hover_preview_timer()
        self._cancel_hover_launcher_timer()
        self._close_active_preview(animate=False)
        if getattr(self, "media_capsule", None):
            try:
                self.media_capsule.hide()
            except Exception:
                pass
        if getattr(self, "active_launcher", None) or getattr(self, "_closing_launcher", None):
            self._close_active_launcher(animate=False)
        if getattr(self, "active_spotlight", None):
            try:
                self.active_spotlight.close()
            except Exception:
                pass
            self.active_spotlight = None
        if getattr(self, "active_launchpad", None):
            try:
                self.active_launchpad.close()
            except Exception:
                pass
            self.active_launchpad = None
        if self.active_flyout:
            try:
                self.active_flyout.close(animate=False)
            except Exception:
                pass
            self.active_flyout = None
        self._close_html_panels(force=True, reason="dock_exit")
        if self.edge_check_job:
            try:
                self.root.after_cancel(self.edge_check_job)
            except Exception:
                pass
            self.edge_check_job = None
        if self.anim_job:
            try:
                self.root.after_cancel(self.anim_job)
            except Exception:
                pass
            self.anim_job = None
        try:
            if self._subclass_proc_ref:
                comctl32.RemoveWindowSubclass(self.hwnd, self._subclass_proc_ref, 101)
                try:
                    comctl32.RemoveWindowSubclass(self.canvas.winfo_id(), self._subclass_proc_ref, 102)
                except Exception:
                    pass
                self._subclass_proc_ref = None
        except Exception:
            pass
        try:
            if HAS_PYWIN32_OLE and hasattr(self, "_ole_drop_target"):
                try:
                    pythoncom.RevokeDragDrop(self.canvas.winfo_id())
                except Exception:
                    pass
                try:
                    pythoncom.RevokeDragDrop(self.hwnd)
                except Exception:
                    pass
        except Exception:
            pass
        release_layered_surface(self.hwnd)
        self.icon_cache.clear()
        self._scaled_icon_cache.clear()
        self._pill_cache.clear()
        self._pill_9slice_cache.clear()
        self._clock_icon_cache = None
        self._font_cache.clear()
        self._hwnd_meta_cache.clear()
