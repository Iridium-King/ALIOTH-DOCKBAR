import ctypes
import math
import os
import queue
import subprocess
import sys
import threading
import time
import tkinter as tk
import uuid
from collections import OrderedDict
from functools import lru_cache
from pathlib import Path
from tkinter import colorchooser, filedialog, font as tkfont, messagebox, simpledialog, ttk

import pythoncom
import win32api
import win32con
import win32file
import win32gui
import win32process
import win32event
from PIL import Image, ImageChops, ImageColor, ImageDraw, ImageFilter, ImageTk
from pywintypes import com_error, error as Win32Error
from win32com.server.util import wrap
from win32com.shell import shell, shellcon

from desktop_group_recovery import desktop_icon_window, restore_icons
from desktop_drag_preview import DragPreview
from desktop_shortcut_cache import CACHE_LIMIT, REFRESH_INTERVAL, RETRY_INTERVAL, read_cached_details, refresh_details
from desktop_group_shell import (
    RECYCLE_BIN, can_open_with, choose_default_application, clear_clipboard, compress_files, delete_files,
    desktop_roots, drag_files, empty_recycle_bin, file_identity, file_key, folder_drop_target, folder_target, get_clipboard_files,
    has_clipboard_files, icon_bitmap, move_files, open_shortcut_location, open_with, scan_folder,
    set_clipboard_files, shell_menu, show_in_explorer, show_item_properties,
)
from dock_menu import DockMenu
from window_utils import (attach_paths_to_outlook_async, draw_tooltip, find_lowest_app_above_desktop,
                          get_hidden_owner_hwnd, is_hwnd_behind, is_outlook_hwnd, release_layered_surface,
                          resolve_styled_font, set_tool_window, tooltip_size, tooltip_style,
                          update_layered_pil, update_layered_pos_alpha, set_native_blur)
from widget_appearance import paint_surface


KEY = "desktop_groups"
OVERFLOW = "desktop-overflow"
TRANSPARENT = "#010203"
BACKGROUND = "#172033"
FOREGROUND = "#eff5ff"
HEADER_HEIGHT = 58
PAD = 14
ICON_SIZES = (24, 32, 48, 64, 96)
CTRL_MASK = 0x0004


def _valid_windows_name(name):
    return (bool(name) and not name.endswith((".", " "))
            and not any(c in '<>:"/\\|?*' or ord(c) < 32 for c in name)
            and not (os.path.isreserved(name) if hasattr(os.path, "isreserved") else Path(name).is_reserved()))


def _rounded(canvas, x, y, right, bottom, radius, **options):
    r = max(0, min(radius, (right - x) / 2, (bottom - y) / 2))
    if r <= 1:
        return canvas.create_rectangle(x, y, right, bottom, **options)
    pts = []
    steps = 6
    corners = (
        (right - r, y + r, -math.pi / 2, 0.0),
        (right - r, bottom - r, 0.0, math.pi / 2),
        (x + r, bottom - r, math.pi / 2, math.pi),
        (x + r, y + r, math.pi, 3 * math.pi / 2),
    )
    for cx, cy, a0, a1 in corners:
        for i in range(steps + 1):
            angle = a0 + (a1 - a0) * i / steps
            pts.extend((cx + r * math.cos(angle), cy + r * math.sin(angle)))
    return canvas.create_polygon(*pts, smooth=False, **options)


class IconRecovery:
    def __init__(self, owner):
        self.owner = owner
        self.messages = queue.SimpleQueue()
        self.target = None
        self.ready = False
        self.started = time.monotonic()
        if getattr(sys, "frozen", False):
            args = [str(Path(sys.executable).with_name("AliothDesktopRecovery.exe")), "--desktop-group-recovery"]
        else:
            args = [sys.executable, str(Path(__file__).with_name("desktop_group_recovery.py"))]
        self.process = subprocess.Popen(
            args, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
            creationflags=subprocess.CREATE_NO_WINDOW,
        )
        threading.Thread(target=self._receive, daemon=True).start()

    def _receive(self):
        with self.process.stdout as output:
            for line in output:
                self.messages.put(line.decode("ascii").strip())

    def update(self):
        while not self.messages.empty():
            message = self.messages.get_nowait()
            if message == "ready":
                self.ready = True
            else:
                hwnd, pid, visible = map(int, message.split())
                self.target = (hwnd, pid) if visible else None
                self.hwnd = hwnd
                self.process.stdin.write(f"{self.owner}\n".encode("ascii"))
                self.process.stdin.flush()
                self.started = time.monotonic()
        exit_code = self.process.poll()
        if exit_code is not None:
            raise RuntimeError(f"El proceso de recuperación de iconos terminó (código {exit_code}).")
        if not self.ready and time.monotonic() - self.started > 4:
            raise RuntimeError("El proceso de recuperación de iconos no respondió en 4 s.")

    def close(self):
        try:
            self.process.stdin.close()
        except OSError:
            pass
        try:
            self.process.wait(timeout=0.2)
        except subprocess.TimeoutExpired:
            pass
        else:
            if self.target:
                restore_icons(*self.target)


class _DesktopDropTarget:
    """
    OLE IDropTarget COM gateway for Escritorio +.
    IMPORTANT: Never invoke Tkinter methods (winfo_*, itemconfigure, after, after_cancel, state)
    inside COM callbacks, because re-entering _tkinter during COM RPC corrupts _tkinter's
    thread state (0xc0000409). Mutate pure-Python/Win32 state and poll from the Tk mainloop.
    """
    _com_interfaces_ = [pythoncom.IID_IDropTarget]
    _public_methods_ = ["DragEnter", "DragOver", "DragLeave", "Drop"]

    def __init__(self, owner):
        self.owner = owner

    def DragEnter(self, data, keys, pt, effect):
        try:
            return self.owner._external_drag_enter(data, keys, effect)
        except Exception as exc:
            print(f"[DesktopGroups] drop: {exc}")
            return 0

    def DragOver(self, keys, pt, effect):
        try:
            return self.owner._external_drag_over(keys, effect)
        except Exception as exc:
            print(f"[DesktopGroups] drop: {exc}")
            return 0

    def DragLeave(self):
        try:
            self.owner._external_drag_leave()
        except Exception as exc:
            print(f"[DesktopGroups] drop: {exc}")
        return 0

    def Drop(self, data, keys, pt, effect):
        try:
            return self.owner._external_drop(data, keys, effect)
        except Exception as exc:
            print(f"[DesktopGroups] drop: {exc}")
            return 0


class DesktopFolderGroups:
    def __init__(self, root, config):
        self.root = root
        self.config = config
        self.groups = list(config.get_widget(KEY, "groups", []))
        self.positions = dict(config.get_widget(KEY, "positions", {}))
        self.roots = ()
        self.watches = []
        self.entries = {}
        self.identities = {}
        self.overflow = []
        self.surfaces = []
        self.front_surfaces = []
        self.selection_surfaces = []
        self.group_backgrounds = {}
        self.tile_overlays = {}
        self._tile_stamp_cache = {}
        self.tile_highlight_job = None
        self.widget_layers = {}
        self.hit_windows = {}
        self.cells = []
        self.tiles = {}
        self.icons = OrderedDict()
        self.icon_requests = OrderedDict()
        self.icon_job = None
        self.icon_work = None
        self.icon_results = None
        self.icon_pending = False
        self.icon_generation = 0
        self.icon_images = []
        self.panel_images = []
        self.desktop_icon_slots = {}
        self.panel_icon_slots = {}
        self.panel_cache_keys = set()
        self.panel = None
        self.group = None
        self.folder = None
        self.items = []
        self.selected_row = -1
        self.desktop_selection = set()
        self.object_selection = set()
        self.lasso = None
        self.panel_selection = set()
        self.collapse_on_release = False
        self.toggle_on_release = None
        self.hovered_row = -1
        self.row_tiles = {}
        self.tooltip_hwnd = 0
        self.tooltip_signature = None
        self.tooltip_requests = set()
        self.tooltip_results = queue.SimpleQueue()
        self.tooltip_details = OrderedDict()
        self.available = set()
        self.folder_watch = None
        self.moved_members = {}
        self.missing_since = {}
        self.recheck_desktop_at = 0.0
        self._missing_grace_seconds = 1.5
        self.watched_folder = None
        self.panel_bounds = None
        self.status = None
        self.label_font = tkfont.Font(root=root, family="Segoe UI", size=9)
        self.desktop_font = tkfont.Font(root=root, family="Segoe UI", size=9)
        self.header_font = tkfont.Font(root=root, family="Segoe UI", size=11, weight="bold")
        self.appearance = None
        self.icon_metrics = None
        self._sync_appearance()
        self.scroll = 0
        self.hover_job = self.leave_job = self.animate_job = self.load_job = None
        self.drag = self.press = self.focus = None
        self._drag_preview = None
        self.drop_target = None
        self.ole_drop_target = None
        self.drag_helper = None
        self.external_drag = None
        self.pending_drop = None
        self.root_hwnd = 0
        self.panel_hwnd = 0
        self.rows_hwnd = 0
        self.external_drop_highlight = None
        self.need_schedule_close = False
        self.external_drag_job = None
        self.cols = self.col_w = self.row_h = self.visible_rows = 0
        self.menu_open = False
        self.next_rebuild = 0
        self.last_tick = 0.0
        self.z_order = {}
        self._z_order_errors = set()
        self.recovery = None
        self.desktop = 0
        self.excluded = set()
        self.compress_job = None
        self.compress_result = None
        self.desktop_options = None
        self.rename_state = None
        self.rename_target = None
        self.desktop_labels = {}
        self.panel_labels = {}
        self.desktop_label_hits = {}
        self.panel_label_hits = {}
        self.panel_title_hit = None
        self.label_press = None
        self.group_bounds = {}
        self.expanded_group = None
        self.closing = False
        self.revive_on_hover = False
        self.panel_progress = 0.0
        self.panel_source = None
        self.compact_list = False

    def _sync_appearance(self):
        def bounded(key, default, lo, hi):
            try:
                return max(lo, min(hi, int(self.config.get_widget(KEY, key, default))))
            except (TypeError, ValueError, OverflowError):
                return default

        size = bounded("desktop_icon_size", 32, 24, 64)
        group_scale = bounded("group_icon_scale", 100, 50, 150) / 100
        font_size = bounded("label_font_size", 9, 7, 16)
        gap = bounded("label_gap", 5, 2, 16)
        background = self.config.get_widget(KEY, "show_icon_background", False)
        grid = (bounded("grid_width", 96, 64, 240), bounded("grid_height", 82, 64, 240),
                bounded("spacing_x", 0, 0, 96), bounded("spacing_y", 0, 0, 96))
        group_size = max((g.get("desktop_size") if g.get("desktop_size") in ICON_SIZES else size
                          for g in self.groups+[self.config.get_widget(KEY, "overflow_view", {})]), default=size)
        appearance = (size, font_size, gap, background, grid, group_size, group_scale)
        if appearance == self.appearance:
            return False
        self.appearance = appearance
        self.tile_background = background
        self.grid_width, self.grid_height, self.spacing_x, self.spacing_y = grid
        self.max_group_size = group_size
        self.group_icon_scale = group_scale
        self.icon_metrics = None
        self._set_icon_metrics(size, font_size, gap)
        return True

    def _set_icon_metrics(self, size, font_size, gap):
        if self.icon_metrics == (size, font_size, gap):
            return
        self.icon_metrics = size, font_size, gap
        self._tile_stamp_cache.clear()
        self.desktop_font.configure(size=font_size)
        self.desktop_size, self.label_gap = size, gap
        largest = max(size, self.max_group_size)
        self.cell_w = max(self.grid_width, self.desktop_font.measure("Escritorio") + 20, largest + 16)
        self.cell_h = max(self.grid_height, 8 + largest + gap + 2*self.desktop_font.metrics("linespace") + 8)
        self.step_x, self.step_y = self.cell_w+self.spacing_x, self.cell_h+self.spacing_y

    def show(self, *, initial=True):
        self.desktop = desktop_icon_window()
        areas = self._monitor_areas() if self.desktop else ()
        if not areas:
            self.next_rebuild = time.monotonic() + 1
            return
        # The helper waits for update() before hiding Explorer's icons.
        self.root_hwnd = self._hwnd(self.root)
        self.recovery = IconRecovery(self.root_hwnd)
        self.roots = desktop_roots()
        for path in self.roots:
            try:
                self.watches.append(win32file.FindFirstChangeNotification(path, False, 0x001F))
            except (OSError, Win32Error):
                pass
        self._read_desktop(initial=initial)
        self._build_surfaces(areas)
        self.root.update_idletasks()
        self.last_tick = time.monotonic()
        if not self.external_drag_job:
            self.external_drag_job = self.root.after(60, self._poll_external_drag)

    @staticmethod
    def _monitor_areas():
        try:
            areas = tuple(tuple(win32api.GetMonitorInfo(handle)["Work"])
                          for handle, _, _ in win32api.EnumDisplayMonitors())
        except Win32Error:
            return ()
        return areas if all(left < right and top < bottom for left, top, right, bottom in areas) else ()

    @staticmethod
    def _hwnd(window):
        return win32gui.GetAncestor(window.winfo_id(), 2) or window.winfo_id()

    @staticmethod
    def _place(window, x, y, w, h):
        win32gui.SetWindowPos(DesktopFolderGroups._hwnd(window), 0, x, y, w, h,
                              win32con.SWP_NOZORDER | win32con.SWP_NOACTIVATE)

    def _window(self, transparent=False):
        window = tk.Toplevel(self.root)
        window.withdraw()
        window.overrideredirect(True)
        window.attributes("-toolwindow", True)
        window.configure(bg=TRANSPARENT if transparent else BACKGROUND)
        if transparent:
            window.attributes("-transparentcolor", TRANSPARENT)
        window.bind("<Escape>", self._escape)
        window.bind("<Return>", self._enter)
        window.bind("<F5>", lambda _event: self._refresh_desktop())
        window.bind("<Map>", lambda event: self._mapped(window) if event.widget == window else None)
        window.bind("<FocusIn>", lambda event: self._sync_z_order() if event.widget == window else None)
        window.update_idletasks()
        window._top_hwnd = self._hwnd(window)
        set_tool_window(window, owner_group=KEY)
        self._register_drop(window)
        return window

    def _register_drop(self, widget):
        if self.ole_drop_target is False:
            return
        if self.ole_drop_target is None:
            try:
                pythoncom.OleInitialize()
                self.ole_drop_target = wrap(_DesktopDropTarget(self), pythoncom.IID_IDropTarget)
            except Exception as exc:
                self.ole_drop_target = False
                print(f"[DesktopGroups] drop init: {exc}")
                return
        hwnds = {self._hwnd(widget), widget.winfo_id()} if isinstance(widget, tk.Toplevel) else {widget.winfo_id()}
        registered = []
        for hwnd in hwnds:
            if not hwnd:
                continue
            try:
                pythoncom.RegisterDragDrop(hwnd, self.ole_drop_target)
                registered.append(hwnd)
            except com_error as exc:
                if exc.hresult != -2147221247:  # DRAGDROP_E_ALREADYREGISTERED
                    print(f"[DesktopGroups] RegisterDragDrop({hwnd}): {exc}")
            except Exception as exc:
                print(f"[DesktopGroups] RegisterDragDrop({hwnd}): {exc}")
        if registered:
            widget.bind("<Destroy>", lambda e, w=widget, h=tuple(registered): self._revoke_drop(h) if e.widget is w else None, add="+")

    @staticmethod
    def _revoke_drop(hwnds):
        for hwnd in hwnds:
            try:
                pythoncom.RevokeDragDrop(hwnd)
            except Exception:
                pass

    def _mapped(self, window):
        window._top_hwnd = self._hwnd(window)
        set_tool_window(window, owner_group=KEY)
        self.z_order.clear()
        self._sync_z_order()

    def _build_surfaces(self, areas):
        self._finish_rename(commit=False, redraw=False)
        for key in tuple(self.group_backgrounds):
            self._remove_group_background(key)
        self._clear_tile_overlays()
        self._clear_hit_windows()
        self._end_lasso(cancel=True)
        for _, window, _ in self.surfaces + self.front_surfaces + self.selection_surfaces:
            window.destroy()
        self.surfaces.clear()
        self.front_surfaces.clear()
        self.selection_surfaces.clear()
        self.z_order.clear()
        for area, front in ((area, front) for area in areas for front in (False, True)):
            left, top, right, bottom = area
            window = self._window(transparent=True)
            canvas = tk.Canvas(window, bg=TRANSPARENT, bd=0, highlightthickness=0, takefocus=1)
            canvas.pack(fill="both", expand=True)
            self._register_drop(canvas)
            self._bind_mouse(canvas, panel=False)
            window.geometry(f"{right-left}x{bottom-top}")
            self._place(window, left, top, right-left, bottom-top)
            window.deiconify()
            window.update_idletasks()
            self._place(window, left, top, right-left, bottom-top)
            (self.front_surfaces if front else self.surfaces).append((area, window, canvas))
        for area in areas:
            left, top, right, bottom = area
            window = self._window()
            window.attributes("-alpha", 1/255)
            canvas = tk.Canvas(window, bg=BACKGROUND, bd=0, highlightthickness=0, takefocus=1)
            canvas.pack(fill="both", expand=True)
            self._register_drop(canvas)
            self._bind_mouse(canvas, panel=False)
            window.geometry(f"{right-left}x{bottom-top}")
            window.deiconify()
            window.update_idletasks()
            self._place(window, left, top, right-left, bottom-top)
            self.selection_surfaces.append((area, window, canvas))
        self._draw_desktop()

    def _clear_hit_windows(self):
        for window in self.hit_windows.values():
            window.destroy()
        self.hit_windows.clear()

    def _sync_hit_windows(self, rectangles):
        for area, front in ((area, front) for area, _, _ in self.surfaces for front in (False, True)):
            key = (area, front)
            window = self.hit_windows.get(key)
            if not rectangles.get(key):
                if window:
                    window.withdraw()
                continue
            if window is None:
                # Color-keyed pixels pass mouse input through. Cover only the icon cells.
                window = self._window()
                window.attributes("-alpha", 1/255)
                self._bind_mouse(window, panel=False)
                self.hit_windows[key] = window
            rects = rectangles[key]
            withdrawn = window.state() == "withdrawn"
            if not withdrawn and rects == getattr(window, "_icon_rects", None):
                continue
            left, top, right, bottom = area
            hwnd = self._hwnd(window)
            region = win32gui.CreateRectRgnIndirect((0, 0, 0, 0)).Detach()
            try:
                part = win32gui.CreateRectRgnIndirect((0, 0, 0, 0)).Detach()
                try:
                    for rect in rects:
                        win32gui.SetRectRgn(part, *rect)
                        win32gui.CombineRgn(region, region, part, win32con.RGN_OR)
                finally:
                    win32gui.DeleteObject(part)
                win32gui.SetWindowRgn(hwnd, region, True)
            except Exception:
                win32gui.DeleteObject(region)
                raise
            window._icon_rects = rects
            if withdrawn:
                window.geometry(f"{right-left}x{bottom-top}")
                window.deiconify()
                window.update_idletasks()
                self._place(window, left, top, right-left, bottom-top)
                self.z_order.clear()

    @staticmethod
    def _is_temp_desktop_entry(path):
        name = os.path.basename(path).casefold()
        if not name:
            return False
        if name.startswith("~$") or name.endswith((".tmp", ".crdownload", ".part", ".partial")):
            return True
        return len(name) == 8 and all(ch in "0123456789abcdef" for ch in name)

    def _read_desktop(self, initial=False):
        entries = {}
        scanned = set()
        for path in self.roots:
            try:
                for entry in scan_folder(path):
                    entries[file_key(entry)] = entry
                scanned.add(file_key(path))
            except OSError:
                continue
        self.entries = entries
        self.identities.clear()

        exact_owner = {}
        missing_ids = set()
        for group in self.groups:
            gid = group["id"]
            for item in group["items"]:
                key = file_key(item["path"])
                saved_id = item.get("id")
                if key in entries and saved_id and saved_id == self._identity_for(key):
                    exact_owner.setdefault(key, gid)
                elif saved_id and not self._matches(item):
                    missing_ids.add(saved_id)

        candidates = {}
        if missing_ids:
            for entry in entries.values():
                if self._is_temp_desktop_entry(entry):
                    continue
                identity = self._identity_for(file_key(entry))
                if identity in missing_ids:
                    candidates.setdefault(identity, []).append(entry)

        now = time.monotonic()
        self.moved_members = {key: expiry for key, expiry in self.moved_members.items() if expiry > now}
        departed = {key for key in self.moved_members if key not in entries and file_key(os.path.dirname(key)) in scanned}
        for key in list(self.missing_since):
            if key in entries:
                self.missing_since.pop(key, None)

        seen_keys = set()
        updated = []
        for group in self.groups:
            gid = group["id"]
            items = []
            for item in group["items"]:
                key = file_key(item["path"])
                saved_id = item.get("id")
                if key in entries:
                    if key in exact_owner and exact_owner[key] != gid:
                        continue
                    if key in seen_keys:
                        continue
                    cur_id = self._identity_for(key)
                    if saved_id and saved_id != cur_id:
                        matches = [p for p in candidates.get(saved_id, ()) if file_key(p) != key]
                        if len(matches) == 1:
                            renamed_key = file_key(matches[0])
                            if renamed_key not in seen_keys:
                                items.append({**item, "path": matches[0]})
                                seen_keys.add(renamed_key)
                            self.missing_since.pop(key, None)
                            continue
                        items.append({**item, "path": entries[key], "id": cur_id})
                        seen_keys.add(key)
                        self.missing_since.pop(key, None)
                        continue
                    new_item = {**item, "path": entries[key]}
                    if cur_id and not saved_id:
                        new_item["id"] = cur_id
                    items.append(new_item)
                    seen_keys.add(key)
                    self.missing_since.pop(key, None)
                    continue

                matches = candidates.get(saved_id, ()) if saved_id else ()
                if len(matches) == 1:
                    renamed_key = file_key(matches[0])
                    self.missing_since.pop(key, None)
                    if renamed_key not in seen_keys:
                        items.append({**item, "path": matches[0]})
                        seen_keys.add(renamed_key)
                    continue
                if key in departed:
                    self.missing_since.pop(key, None)
                    continue
                parent_key = file_key(os.path.dirname(item["path"]))
                if parent_key in scanned:
                    if initial:
                        self.missing_since.pop(key, None)
                        continue
                    first_missing = self.missing_since.setdefault(key, now)
                    if now - first_missing >= self._missing_grace_seconds:
                        self.missing_since.pop(key, None)
                        continue
                    due = first_missing + self._missing_grace_seconds + 0.05
                    self.recheck_desktop_at = due if not self.recheck_desktop_at else min(self.recheck_desktop_at, due)
                if key not in seen_keys:
                    items.append(item)
                    seen_keys.add(key)
            updated.append({**group, "items": items})

        if updated != self.groups:
            if not self._save(updated, self.positions):
                return
        for key in departed:
            self.moved_members.pop(key, None)

    def _identity_for(self, key):
        if key not in self.identities:
            self.identities[key] = file_identity(self.entries[key])
        return self.identities[key]

    def _matches(self, item):
        key = file_key(item["path"])
        return key in self.entries and (not item.get("id") or item["id"] == self._identity_for(key))

    def _panel_item_available(self, path):
        if self.folder or self.group == OVERFLOW:
            return True
        return file_key(path) in self.available

    def _save(self, groups, positions, **options):
        try:
            self.config.update_widget(KEY, {"groups": groups, "positions": positions, **options})
        except (OSError, TimeoutError) as exc:
            self.config.load()
            messagebox.showerror("Escritorio +", f"No se pudo guardar la distribución.\n{exc}", parent=self.root)
            return False
        self.groups, self.positions = groups, positions
        return True

    def tick(self, excluded):
        self.excluded = excluded
        now = time.monotonic()
        hwnd = desktop_icon_window()
        if not hwnd:
            return
        if hwnd != self.desktop or (not self.recovery and now >= self.next_rebuild):
            initial = not self.last_tick
            self.close()
            self.show(initial=initial)
        if not self.recovery:
            return
        self.recovery.update()
        paused = now - self.last_tick > 5
        self.last_tick = now
        if paused:
            self.z_order.clear()
        if self.drag or self.lasso or self.rename_state or self.animate_job or self.external_drag:
            self._sync_z_order()
            return
        groups = list(self.config.get_widget(KEY, "groups", []))
        groups_changed = groups != self.groups
        self.groups = groups
        appearance_changed = self._sync_appearance()
        options = (self.config.get_widget(KEY, "align_to_grid", False),
                   self.config.get_widget(KEY, "icon_layer", "back"),
                   self.config.get_widget(KEY, "item_layers", {}),
                   self.config.get_widget(KEY, "grid_origin", "left"),
                   self.config.get_widget(KEY, "show_recycle_bin", True),
                   self.config.get_widget(KEY, "show_extensions", True),
                   self.config.get_widget(KEY, "group_background_color", "#263953"),
                   self.config.get_widget(KEY, "group_background_opacity", 1.0),
                   self.config.get_widget(KEY, "group_background_style", "solid"),
                   self.config.get_widget(KEY, "overflow_view", {}),
                   self._folder_appearance())
        options_changed = self.desktop_options is not None and options != self.desktop_options
        self.desktop_options = options
        areas = self._monitor_areas()
        if not areas:
            return
        if areas != tuple(area for area, _, _ in self.surfaces):
            self.close_panel(immediate=True)
            self._build_surfaces(areas)
            appearance_changed = options_changed = False
        elif paused and not self.menu_open:
            for item in self.group_backgrounds.values():
                item["signature"] = None
            options_changed = True
            print("[DesktopGroups] Redibujando tras una pausa de la interfaz.")
        changed = False
        for watch in self.watches:
            if win32event.WaitForSingleObject(watch, 0) == win32event.WAIT_OBJECT_0:
                win32file.FindNextChangeNotification(watch)
                changed = True
        recheck_due = bool(self.recheck_desktop_at and now >= self.recheck_desktop_at)
        if changed:
            self.icon_generation += 1
            self.icons.clear()
            self.recheck_desktop_at = 0.0
            self._read_desktop()
            self._apply_pending_drop()
        elif recheck_due:
            self.recheck_desktop_at = 0.0
            prev_groups = self.groups
            prev_entries = set(self.entries)
            self._read_desktop()
            if self.groups != prev_groups or set(self.entries) != prev_entries:
                changed = True
        if changed or groups_changed or appearance_changed or options_changed:
            self._draw_desktop()
            if self.group and not self.folder:
                self._refresh_panel()
            elif self.group and (groups_changed or appearance_changed or options_changed):
                self._layout_panel()
        if self.folder_watch and win32event.WaitForSingleObject(self.folder_watch, 0) == win32event.WAIT_OBJECT_0:
            self.icon_generation += 1
            self.icons.clear()
            try:
                win32file.FindNextChangeNotification(self.folder_watch)
            except (OSError, Win32Error):
                self._watch_folder(None)
            self._refresh_panel()
        if not self.menu_open:
            self._refresh_tooltip()
            self._sync_z_order()

    def _sync_z_order(self):
        layers = {}
        for _, window, _ in self.selection_surfaces:
            layers[self._hwnd(window)] = -1
        for front, surfaces in ((False, self.surfaces), (True, self.front_surfaces)):
            for _, window, _ in surfaces:
                layers[self._hwnd(window)] = 3 if front else 1
        for (_, front), window in self.hit_windows.items():
            if window.state() != "withdrawn":
                layers[self._hwnd(window)] = 3.5 if front else 1.5
        for item in self.group_backgrounds.values():
            if item["visible"]:
                layers[item["hwnd"]] = item["layer"]
        for item in self.tile_overlays.values():
            if item["visible"]:
                layers[item["hwnd"]] = item["layer"]
        desktop_layers = set(layers)
        if self.panel and self.panel.state() != "withdrawn":
            layers[self._hwnd(self.panel)] = 5
        if self.tooltip_signature is not None:
            layers[self.tooltip_hwnd] = 5.5
        if self.rename_state:
            layers[self._hwnd(self.rename_state["window"])] = 6
        order = {}
        lowest, desktop = find_lowest_app_above_desktop(exclude_hwnds=set(layers) | self.excluded, z_order=order)
        widgets = [hwnd for hwnd in self.excluded if win32gui.IsWindow(hwnd) and win32gui.IsWindowVisible(hwnd)
                   and not win32gui.GetWindowLong(hwnd, win32con.GWL_EXSTYLE) & win32con.WS_EX_TOPMOST]
        for hwnd in widgets:
            layers[hwnd] = {"front": 4, "back": 0}.get(self.widget_layers.get(hwnd), 2)
        handles = sorted(layers, key=lambda hwnd: layers[hwnd], reverse=True)
        anchor = lowest or win32con.HWND_TOP
        flags = (win32con.SWP_NOMOVE | win32con.SWP_NOSIZE | win32con.SWP_NOACTIVATE
                 | win32con.SWP_NOOWNERZORDER)
        process_id = win32api.GetCurrentProcessId()
        for hwnd in handles:
            try:
                if not win32gui.IsWindow(hwnd) or win32process.GetWindowThreadProcessId(hwnd)[1] != process_id:
                    self.z_order.pop(hwnd, None)
                    continue
                if hwnd in desktop_layers and (not win32gui.IsWindowVisible(hwnd) or win32gui.IsIconic(hwnd)):
                    win32gui.ShowWindow(hwnd, win32con.SW_SHOWNOACTIVATE)
                    order.clear()
                    self.z_order.pop(hwnd, None)
                if anchor and not win32gui.IsWindow(anchor):
                    self.z_order.pop(hwnd, None)
                    continue
                topmost = win32gui.GetWindowLong(hwnd, win32con.GWL_EXSTYLE) & win32con.WS_EX_TOPMOST
                if (self.z_order.get(hwnd) == anchor and not topmost
                        and not (anchor and is_hwnd_behind(anchor, hwnd, order))
                        and not (desktop and is_hwnd_behind(hwnd, desktop, order))):
                    anchor = hwnd
                    continue
                order.clear()
                if topmost:
                    win32gui.SetWindowPos(hwnd, win32con.HWND_NOTOPMOST, 0, 0, 0, 0, flags)
                win32gui.SetWindowPos(hwnd, anchor, 0, 0, 0, 0, flags)
            except Win32Error as exc:
                if exc.winerror not in (5, 1400):
                    raise
                self.z_order.pop(hwnd, None)
                if exc.winerror == 5 and hwnd not in self._z_order_errors:
                    self._z_order_errors.add(hwnd)
                    print(f"[DesktopGroups] Orden de ventana pospuesto hwnd={hwnd} anchor={anchor}: {exc}")
                continue
            self._z_order_errors.discard(hwnd)
            self.z_order[hwnd] = anchor
            anchor = hwnd

    def _draw_icon(self, canvas, path, size, x, y, slots, images, tags=(), circle=None):
        override = self.config.get_widget(KEY, "custom_icons", {}).get(file_key(path), {})
        custom = override.get("icon") if override and (
            not override.get("id") or override["id"] == file_identity(path)) else None
        key = (path, size, custom, True, circle, self.icon_generation)
        if slots is self.panel_icon_slots:
            self.panel_cache_keys.add(key)
        slot = canvas.create_image(x, y, tags=tags)
        slots.setdefault(key, []).append((canvas, slot))
        if key in self.icons:
            self.icons.move_to_end(key)
            if self.icons[key]:
                image = self.icons[key]
                canvas.itemconfigure(slot, image=image)
                images.append(image)
            return
        self.icon_requests[key] = None
        if self.icon_job is None:
            self.icon_job = self.root.after_idle(self._load_icons)

    @staticmethod
    def _read_icons(work, results):
        import pythoncom

        pythoncom.CoInitialize()
        try:
            while batch := work.get():
                images = []
                for key in batch:
                    try:
                        images.append((key, icon_bitmap(*key[:-1])))
                    except Exception:
                        images.append((key, None))
                results.put(images)
        finally:
            pythoncom.CoUninitialize()

    def _load_icons(self):
        self.icon_job = None
        if self.icon_pending and not self.icon_results.empty():
            self.icon_pending = False
            for key, image in self.icon_results.get_nowait():
                self.icon_requests.pop(key, None)
                if key not in self.desktop_icon_slots and key not in self.panel_icon_slots:
                    continue
                photo = ImageTk.PhotoImage(image, master=self.root) if image else None
                self.icons[key] = photo
                if photo:
                    for slots, images in ((self.desktop_icon_slots, self.icon_images), (self.panel_icon_slots, self.panel_images)):
                        for canvas, slot in slots.get(key, ()):
                            canvas.itemconfigure(slot, image=photo)
                            images.append(photo)
        if not self.icon_pending:
            batch = []
            while self.icon_requests and len(batch) < 8:
                key, _ = self.icon_requests.popitem(last=False)
                if key not in self.icons and (key in self.desktop_icon_slots or key in self.panel_icon_slots):
                    batch.append(key)
            if batch:
                if self.icon_work is None:
                    self.icon_work, self.icon_results = queue.SimpleQueue(), queue.SimpleQueue()
                    threading.Thread(target=self._read_icons, args=(self.icon_work, self.icon_results), daemon=True).start()
                self.icon_pending = True
                self.icon_work.put(batch)
        if self.icon_pending or self.icon_requests:
            self.icon_job = self.root.after(16, self._load_icons)
        self.trim_memory()

    def trim_memory(self):
        if len(self.icons) <= 128:
            return
        visible = self.desktop_icon_slots.keys() | self.panel_icon_slots.keys()
        limit = max(128, len(visible))
        if len(self.icons) > limit:
            for key in tuple(self.icons):
                if key not in visible:
                    self.icons.pop(key)
                    if len(self.icons) <= limit:
                        break

    def _valid_position(self, pos):
        return pos is not None and any(left <= pos[0] <= right-self.cell_w and top <= pos[1] <= bottom-self.cell_h
                                       for (left, top, right, bottom), _, _ in self.surfaces)

    def _desktop_layout(self, groups, file_positions=None, *, compact=False):
        if file_positions is None:
            file_positions = self.positions
        grouped = {file_key(item["path"]) for group in groups for item in group["items"] if self._matches(item)}
        system = [("system", RECYCLE_BIN, "Papelera", file_positions.get(RECYCLE_BIN))] if self.config.get_widget(KEY, "show_recycle_bin", True) else []
        cells = system + [("group", group["id"], group["name"], group.get("pos")) for group in groups]
        cells.extend(("file", path, self._display_name(path), file_positions.get(key))
                     for key, path in self.entries.items() if key not in grouped)
        # Keep all groups and the overflow entry reachable even on a smaller monitor.
        required = len(groups)+len(system) + int(len(cells) > len(groups)+len(system))
        size, pt, gap = self.appearance[:3]
        while True:
            self._set_icon_metrics(size, pt, gap)
            capacity = sum(max(0, 1+(r-l-self.cell_w)//self.step_x) * max(0, 1+(b-t-self.cell_h)//self.step_y)
                           for (l, t, r, b), _, _ in self.surfaces)
            if capacity >= required or (size, pt, gap) == (24, 7, 2):
                break
            size, pt, gap = max(24, size-4), max(7, pt-1), max(2, gap-2)
        if system and system[0][3] is None and self.surfaces:
            area = next((area for area, _, _ in self.surfaces if area[0] <= 0 < area[2] and area[1] <= 0 < area[3]),
                        self.surfaces[0][0])
            cells[0] = (*system[0][:3], (area[2]-self.cell_w, area[3]-self.cell_h))
        slots = (point for area, _, _ in self.surfaces for point in self._grid_slots(area))
        occupied = {}

        def reserve(pos):
            if not self._valid_position(pos):
                return False
            x, y = pos
            col, row = x//self.step_x, y//self.step_y
            for cx in (col-1, col, col+1):
                for cy in (row-1, row, row+1):
                    other = occupied.get((cx, cy))
                    if other and abs(x-other[0]) < self.step_x and abs(y-other[1]) < self.step_y:
                        return False
            occupied[col, row] = (x, y)
            return True

        layout = []
        for source, key, label, pos in cells:
            if pos is not None and self.config.get_widget(KEY, "align_to_grid", False):
                pos = self._fit(*pos, *pos)
            if not compact and reserve(pos):
                layout.append((source, key, label, tuple(pos)))
            else:
                layout.append((source, key, label, None))
        placed = []
        overflow = []
        for source, key, label, pos in layout:
            if pos is None:
                pos = next((point for point in slots if reserve(point)), None)
                if pos is None:
                    if source != "file":
                        if not compact:
                            return self._desktop_layout(groups, file_positions, compact=True)
                        raise RuntimeError("El escritorio no tiene espacio para mostrar todos los grupos.")
                    overflow.append(key)
                    continue
            placed.append((source, key, label, pos))
        if overflow:
            slot = next((i for i in range(len(placed)-1, -1, -1) if placed[i][0] == "file"), None)
            if slot is None:
                if not compact:
                    return self._desktop_layout(groups, file_positions, compact=True)
                raise RuntimeError("El escritorio no tiene espacio para mostrar los iconos sueltos.")
            _, path, _, position = placed[slot]
            placed[slot] = ("group", OVERFLOW, "Más iconos", position)
            overflow.insert(0, path)
        return placed, overflow

    def _draw_desktop(self, layout=None):
        if not self.surfaces:
            return
        placed, self.overflow = layout if layout is not None else self._desktop_layout(self.groups)
        self.desktop_selection.intersection_update(path for kind, path, _, _ in placed if kind == "file")
        self.object_selection.intersection_update((kind, path) for kind, path, _, _ in placed if kind != "file")
        if self.focus and self.focus not in {(kind, path) for kind, path, _, _ in placed}:
            self.focus = next(iter(self.object_selection), None)
            if self.focus is None and self.desktop_selection:
                self.focus = ("file", next(iter(self.desktop_selection)))
        if self.focus and self.focus[0] == "file" and self.focus[1] not in self.desktop_selection:
            self.focus = ("file", min(self.desktop_selection)) if self.desktop_selection else None
        for _, _, canvas in self.surfaces + self.front_surfaces:
            canvas.delete("all")
        self.icon_images.clear()
        self.desktop_icon_slots.clear()
        self.cells.clear()
        self.tiles.clear()
        self.desktop_labels.clear()
        self.desktop_label_hits.clear()
        self.group_bounds.clear()
        rectangles = {}
        backgrounds = set()
        folder_appearance = self._folder_appearance()
        for source, key, label, pos in placed:
            x, y = pos
            token = file_key(key) if source in ("file", "system") else "group:"+key
            front = self.config.get_widget(KEY, "item_layers", {}).get(
                token, self.config.get_widget(KEY, "icon_layer", "back")) == "front"
            area, _, canvas = next(surface for surface in (self.front_surfaces if front else self.surfaces)
                                   if surface[0][0] <= x < surface[0][2] and surface[0][1] <= y < surface[0][3])
            dx, dy = x-area[0], y-area[1]
            rectangles.setdefault((area, front), []).append((dx+3, dy+2, dx+self.cell_w-3, dy+self.cell_h-2))
            self.cells.append((source, key, x, y))
            tags = ("group-"+key,) if source == "group" else ()
            self.tiles[(source, key)] = (canvas, area, front, x+3, y+2, self.cell_w-6, self.cell_h-4)
            group = self._get_group(key) if source == "group" else None
            size = group.get("desktop_size") if group and group.get("desktop_size") in ICON_SIZES else self.desktop_size
            cx, cy = dx+self.cell_w//2, dy+(8+size//2 if label or self.rename_target == (source, key) else self.cell_h//2)
            if group:
                half = size//2
                self.group_bounds[key] = (x+self.cell_w//2-half, y+cy-dy-half, size, size)
                self._update_group_background(key, group, *self.group_bounds[key], 2.8 if front else 0.8)
                backgrounds.add(key)
            if source in ("file", "system"):
                self._draw_icon(canvas, key, size, cx, cy, self.desktop_icon_slots, self.icon_images)
            else:
                self._draw_group_icon(canvas, key, group, folder_appearance, size, cx, cy, tags)
            y_label = dy+8+size+self.label_gap
            self.desktop_labels[(source, key)] = (canvas, cx-(self.cell_w-12)//2, y_label,
                                                 self.cell_w-12, 2*self.desktop_font.metrics("linespace")+6, self.desktop_font)
            if label:
                caption = self._caption(label, self.cell_w-14, 2, font=self.desktop_font)
                options = dict(text=caption, anchor="n", justify="center", font=self.desktop_font, tags=tags)
                if not self.tile_background:
                    canvas.create_text(cx+1, y_label+1, fill="#15191f", **options)
                canvas.create_text(cx, y_label, fill=FOREGROUND, **options)
                if source == "file" or (source == "group" and key != OVERFLOW):
                    lines = caption.splitlines() or [caption]
                    tw = max(28, min(self.cell_w-10, max(self.desktop_font.measure(line) for line in lines)+10))
                    th = len(lines)*self.desktop_font.metrics("linespace")+6
                    sx_center = area[0]+cx
                    sy_top = area[1]+y_label-2
                    self.desktop_label_hits[(source, key)] = (sx_center-tw//2, sy_top, sx_center+tw//2, sy_top+th)
            if source == "group" and key == self.expanded_group:
                canvas.itemconfigure(tags[0], state="hidden")
        self._sync_hit_windows(rectangles)
        for key in tuple(self.group_backgrounds):
            if key != "__panel" and key not in backgrounds:
                self._remove_group_background(key)
        self._flush_tile_highlights(sync_z=False)
        if self.tooltip_signature and self.tooltip_signature[1][0] == "desktop":
            self._refresh_tooltip()
        self._sync_z_order()

    def _draw_group_icon(self, canvas, key, group, appearance, size, cx, cy, tags):
        style, _, outlined, _, width = appearance
        scaled = round(size * self.group_icon_scale) if style == "circle" else size
        inset = math.ceil(width + .5) if outlined else 1

        def draw(path, side, dx=0, dy=0):
            circle = (size-2*inset, dx, dy) if scaled > size else None
            self._draw_icon(canvas, path, side, cx+dx, cy+dy, self.desktop_icon_slots,
                            self.icon_images, tags=tags, circle=circle)

        if self.config.get_widget(KEY, "custom_icons", {}).get(file_key("group:"+key)):
            draw("group:"+key, round(scaled*.62) if style == "circle" else size)
            return
        preview = [item["path"] for item in group["items"][:4] if self._matches(item)] if group else []
        if preview and style == "circle":
            from icon_extractor import circular_preview
            miniature, points = circular_preview(scaled, len(preview))
            offset = scaled//2 - miniature//2
            for path, (px, py) in zip(preview, points):
                draw(path, miniature, px-offset, py-offset)
        elif preview:
            padding = max(3, size//8)
            miniature = max(8, (size-2*padding-2)//2) if style == "classic" else max(4, round(size*.29))
            offset = (miniature+2)//2
            preview_y = 0 if style == "classic" else round(size*.08)
            for i, path in enumerate(preview):
                draw(path, miniature, (i%2)*(miniature+2)-offset, preview_y+(i//2)*(miniature+2)-offset)
        elif style in ("classic", "circle"):
            canvas.create_text(cx, cy, text="\uE8B7", fill="#a3ccff",
                               font=("Segoe MDL2 Assets", -min(size, int(scaled*.68))), tags=tags)

    def _group_style(self, group):
        color = group.get("background_color") or self.config.get_widget(KEY, "group_background_color", "#263953")
        try:
            rgb = ImageColor.getrgb(color)
            if len(rgb) != 3:
                raise ValueError
        except (ValueError, TypeError, AttributeError):
            color = "#263953"
        try:
            opacity = group.get("background_opacity")
            if opacity is None:
                opacity = self.config.get_widget(KEY, "group_background_opacity", 1.0)
            opacity = max(0.0, min(1.0, float(opacity)))
        except (ValueError, TypeError, OverflowError):
            opacity = 1.0
        return color, opacity

    @staticmethod
    def _group_background_image(width, height, color, opacity, style='solid'):
        if style == 'liquid_glass':
            image = Image.new('RGBA', (width, height))
            paint_surface(image, (0, 0, width-1, height-1), min(20, max(8, min(width, height)//3)),
                          style, round(opacity*255), color=ImageColor.getrgb(color))
            return image
        scale = 3
        image = Image.new("RGBA", (width*scale, height*scale))
        alpha = round(opacity*255)
        rgb = ImageColor.getrgb(color)
        radius = min(20, max(8, min(width, height)//3))
        ImageDraw.Draw(image).rounded_rectangle(
            (0, 0, width*scale-1, height*scale-1), radius=radius*scale,
            fill=(*rgb, alpha),
        )
        return image.resize((width, height), Image.Resampling.LANCZOS)

    def _folder_appearance(self):
        style = self.config.get_widget(KEY, "group_folder_style", "outline")
        if style not in ("outline", "acrylic", "glass", "classic", "circle"):
            style = "outline"
        color = self.config.get_widget(KEY, "group_outline_color", "#7dd3fc")
        try:
            if len(ImageColor.getrgb(color)) != 3:
                raise ValueError
        except (ValueError, TypeError, AttributeError):
            color = "#7dd3fc"
        try:
            opacity = max(0.0, min(1.0, float(self.config.get_widget(KEY, "group_folder_opacity", .04))))
            width = max(.5, min(3.0, float(self.config.get_widget(KEY, "group_outline_width", 1.2))))
        except (ValueError, TypeError, OverflowError):
            opacity, width = .04, 1.2
        return style, opacity, bool(self.config.get_widget(KEY, "group_outline_enabled", True)), color, width

    @staticmethod
    @lru_cache(maxsize=64)
    def _folder_image(width, height, color, style, opacity, outlined, outline_color, outline_width):
        scale = 3
        w, h = width*scale, height*scale
        mask = Image.new("L", (w, h))
        draw = ImageDraw.Draw(mask)
        radius = max(2, round(min(w, h)*.1))
        if style == "circle":
            draw.ellipse((1, 1, w-2, h-2), fill=255)
        elif style == "classic":
            draw.rounded_rectangle((1, 1, w-2, h-2), radius=radius*2, fill=255)
        else:
            draw.rounded_rectangle((w*.04, h*.20, w*.96, h*.95), radius=radius, fill=255)
            draw.rounded_rectangle((w*.06, h*.12, w*.43, h*.34), radius=radius*.7, fill=255)
            draw.polygon(((w*.36, h*.12), (w*.42, h*.12), (w*.52, h*.22), (w*.35, h*.28)), fill=255)
        rgb = ImageColor.getrgb(color)
        image = Image.new("RGBA", (w, h))
        body = Image.new("RGBA", (w, h))
        paint = ImageDraw.Draw(body)
        for y in range(h):
            fraction = y/max(1, h-1)
            light = (.26*(1-fraction)) if style == "glass" else (.12*(1-fraction) if style == "acrylic" else 0)
            tint = tuple(round(c+(255-c)*light) for c in rgb)
            alpha = round(255*opacity*(.65+.35*fraction if style == "glass" else 1))
            paint.line((0, y, w, y), fill=(*tint, alpha))
        body.putalpha(ImageChops.multiply(body.getchannel("A"), mask))
        image.alpha_composite(body)
        if style in ("acrylic", "glass"):
            pocket = Image.new("RGBA", (w, h))
            ImageDraw.Draw(pocket).rounded_rectangle((w*.04, h*.57, w*.96, h*.95), radius=radius,
                                                     fill=(*rgb, round(opacity*80)))
            pocket.putalpha(ImageChops.multiply(pocket.getchannel("A"), mask))
            image.alpha_composite(pocket)
        if outlined:
            stroke = max(1, round(outline_width*scale))
            edge = ImageChops.subtract(mask, mask.filter(ImageFilter.MinFilter(stroke*2+1)))
            border = Image.new("RGBA", (w, h), ImageColor.getrgb(outline_color))
            border.putalpha(edge)
            image.alpha_composite(border)
            if style not in ("classic", "circle"):
                ImageDraw.Draw(image).line((w*.10, h*.58, w*.90, h*.58),
                                          fill=(*ImageColor.getrgb(outline_color), 130), width=max(1, stroke//2))
        return image.resize((width, height), Image.Resampling.LANCZOS)

    def _update_group_background(self, key, group, x, y, width, height, layer):
        color, opacity = self._group_style(group)
        surface_style = group.get('background_style') or self.config.get_widget(KEY, 'group_background_style', 'solid')
        folder_style = self._folder_appearance() if key != "__panel" else None
        signature = (int(x), int(y), width, height, color, opacity, folder_style, surface_style)
        item = self.group_backgrounds.get(key)
        if item is None:
            hwnd = win32gui.CreateWindowEx(
                win32con.WS_EX_TOOLWINDOW | win32con.WS_EX_NOACTIVATE | win32con.WS_EX_LAYERED | win32con.WS_EX_TRANSPARENT,
                "Static", "", win32con.WS_POPUP, int(x), int(y), width, height,
                get_hidden_owner_hwnd(KEY), 0, 0, None,
            )
            item = self.group_backgrounds[key] = {"hwnd": hwnd, "signature": None, "layer": layer, "visible": False}
        item["layer"] = layer
        if item["signature"] != signature:
            if folder_style is None:
                image = self._group_background_image(width, height, color, opacity, surface_style)
            else:
                image = self._folder_image(width, height, color, *folder_style)
            if not update_layered_pil(item["hwnd"], int(x), int(y), image):
                raise OSError("No se pudo dibujar el fondo del grupo.")
            set_native_blur(item['hwnd'], folder_style is None and surface_style == 'liquid_glass' and opacity > .02,
                            box=(0, 0, width, height), radius=min(20, max(8, min(width, height)//3)))
            item["signature"] = signature
            if key != self.expanded_group and (key != "__panel" or (self.panel and self.panel.state() != "withdrawn")):
                win32gui.ShowWindow(item["hwnd"], win32con.SW_SHOWNOACTIVATE)
                item["visible"] = True

    def _remove_group_background(self, key):
        item = self.group_backgrounds.pop(key, None)
        if item:
            release_layered_surface(item["hwnd"])
            win32gui.DestroyWindow(item["hwnd"])

    def _set_expanded_group(self, group_id):
        previous, self.expanded_group = self.expanded_group, group_id
        for key, hidden in ((previous, False), (group_id, True)):
            if key is None:
                continue
            for _, _, canvas in self.surfaces + self.front_surfaces:
                canvas.itemconfigure("group-"+key, state="hidden" if hidden else "normal")
            item = self.group_backgrounds.get(key)
            if item:
                win32gui.ShowWindow(item["hwnd"], win32con.SW_HIDE if hidden else win32con.SW_SHOWNOACTIVATE)
                item["visible"] = not hidden
        self._schedule_tile_highlights()

    def _tile_stamp(self, width, height, kind):
        outlined = kind != "selected_group" or self._folder_appearance()[2]
        cache_key = (width, height, kind, outlined)
        stamp = self._tile_stamp_cache.get(cache_key)
        if stamp is not None:
            return stamp
        scale = 3
        image = Image.new("RGBA", (width*scale, height*scale), (0, 0, 0, 0))
        radius = min(14, max(10, min(width, height)//5))
        styles = {
            "selected": ((140, 185, 245, 34), (186, 216, 255, 72)),
            "selected_group": ((140, 185, 245, 16), (186, 216, 255, 68)),
            "drop": ((56, 189, 148, 46), (136, 221, 191, 110)),
            "background": ((23, 32, 51, 145), (148, 175, 210, 42)),
        }
        fill, outline = styles[kind]
        half = max(1, scale//2)
        ImageDraw.Draw(image).rounded_rectangle(
            (half, half, width*scale-1-half, height*scale-1-half),
            radius=radius*scale,
            fill=fill,
            outline=outline if outlined else None,
            width=scale,
        )
        stamp = image.resize((width, height), Image.Resampling.LANCZOS)
        self._tile_stamp_cache[cache_key] = stamp
        return stamp

    def _tile_visual_kind(self, item_key):
        source, key = item_key
        if source == "group" and key == self.expanded_group:
            return None
        if item_key == self.drop_target:
            return "drop"
        if item_key == self.focus or item_key in self.object_selection or (source == "file" and key in self.desktop_selection):
            return "selected_group" if source == "group" else "selected"
        if self.tile_background and source != "group":
            return "background"
        return None

    def _schedule_tile_highlights(self):
        if not self.tile_highlight_job and self.surfaces:
            self.tile_highlight_job = self.root.after_idle(self._flush_tile_highlights)

    def _paint_tile(self, key):
        if key in self.tiles:
            self._schedule_tile_highlights()

    def _flush_tile_highlights(self, sync_z=True):
        self._cancel("tile_highlight_job")
        if not self.surfaces:
            self._clear_tile_overlays()
            return
        active = {}
        for item_key, (_, area, front, tx, ty, tw, th) in self.tiles.items():
            kind = self._tile_visual_kind(item_key)
            if kind:
                active.setdefault((area, front), []).append((tx, ty, tw, th, kind))
        valid_keys = {(area, front) for area, _, _ in self.surfaces for front in (False, True)}
        need_z = False
        for overlay_key in tuple(set(self.tile_overlays) | valid_keys):
            if overlay_key not in valid_keys:
                self._remove_tile_overlay(overlay_key)
                continue
            entries = active.get(overlay_key)
            overlay = self.tile_overlays.get(overlay_key)
            if not entries:
                if overlay and overlay["visible"]:
                    win32gui.ShowWindow(overlay["hwnd"], win32con.SW_HIDE)
                    signature = overlay["signature"]
                    if signature and signature[2] * signature[3] > 262144:
                        release_layered_surface(overlay["hwnd"])
                    overlay["visible"] = False
                    overlay["signature"] = None
                continue
            min_x = min(e[0] for e in entries)
            min_y = min(e[1] for e in entries)
            max_r = max(e[0]+e[2] for e in entries)
            max_b = max(e[1]+e[3] for e in entries)
            bw, bh = max_r-min_x, max_b-min_y
            signature = (min_x, min_y, bw, bh, tuple(entries), self._folder_appearance()[2])
            layer = 2.85 if overlay_key[1] else 0.85
            if overlay is None:
                hwnd = win32gui.CreateWindowEx(
                    win32con.WS_EX_TOOLWINDOW | win32con.WS_EX_NOACTIVATE | win32con.WS_EX_LAYERED | win32con.WS_EX_TRANSPARENT,
                    "Static", "", win32con.WS_POPUP, int(min_x), int(min_y), bw, bh,
                    get_hidden_owner_hwnd(KEY), 0, 0, None,
                )
                overlay = self.tile_overlays[overlay_key] = {"hwnd": hwnd, "signature": None, "layer": layer, "visible": False}
                need_z = True
            overlay["layer"] = layer
            if overlay["signature"] != signature:
                if len(entries) == 1:
                    _, _, tw, th, kind = entries[0]
                    image = self._tile_stamp(tw, th, kind)
                else:
                    image = Image.new("RGBA", (bw, bh), (0, 0, 0, 0))
                    for tx, ty, tw, th, kind in entries:
                        image.alpha_composite(self._tile_stamp(tw, th, kind), (tx-min_x, ty-min_y))
                if update_layered_pil(overlay["hwnd"], int(min_x), int(min_y), image):
                    overlay["signature"] = signature
            if not overlay["visible"]:
                win32gui.ShowWindow(overlay["hwnd"], win32con.SW_SHOWNOACTIVATE)
                overlay["visible"] = True
                need_z = True
        if sync_z and need_z:
            self._sync_z_order()

    def _remove_tile_overlay(self, key):
        item = self.tile_overlays.pop(key, None)
        if item:
            self.z_order.pop(item["hwnd"], None)
            release_layered_surface(item["hwnd"])
            win32gui.DestroyWindow(item["hwnd"])

    def _clear_tile_overlays(self):
        self._cancel("tile_highlight_job")
        for key in tuple(self.tile_overlays):
            self._remove_tile_overlay(key)

    @staticmethod
    def _selection_after_click(selection, path, toggle, keep):
        if toggle and path:
            return selection ^ {path}
        if keep and path in selection:
            return selection
        return {path} if path else set()

    def _focus_tile(self, item, *, toggle=False, keep=False):
        path = item[1] if item and item[0] == "file" else None
        previous_objects = self.object_selection
        if item and item[0] != "file":
            self.object_selection = (previous_objects ^ {item}) if toggle else (
                previous_objects if keep and item in previous_objects else {item})
            if item not in self.object_selection:
                item = next(iter(self.object_selection), None)
                if item is None and self.desktop_selection:
                    item = ("file", next(iter(self.desktop_selection)))
        elif not toggle and not (keep and path in self.desktop_selection):
            self.object_selection = set()
        previous = self.desktop_selection
        self.desktop_selection = previous if path is None and (toggle or (keep and item in previous_objects)) else self._selection_after_click(previous, path, toggle, keep)
        if path and path not in self.desktop_selection:
            item = ("file", min(self.desktop_selection)) if self.desktop_selection else None
        old, self.focus = self.focus, item
        for changed in previous ^ self.desktop_selection:
            self._paint_tile(("file", changed))
        for changed in previous_objects ^ self.object_selection:
            self._paint_tile(changed)
        self._paint_tile(old)
        self._paint_tile(item)

    def _hit(self, x, y):
        return next(((kind, key, left, top) for kind, key, left, top in self.cells
                     if not (kind == "group" and key == self.expanded_group)
                     and left <= x < left+self.cell_w and top <= y < top+self.cell_h), None)

    def _bind_mouse(self, canvas, panel):
        canvas.bind("<Motion>", self._panel_motion if panel else self._motion)
        canvas.bind("<Leave>", self._on_leave)
        canvas.bind("<ButtonPress-1>", lambda e: self._press(e, panel))
        canvas.bind("<B1-Motion>", self._drag_motion)
        canvas.bind("<ButtonRelease-1>", lambda e: self._release(e, panel))
        canvas.bind("<Double-Button-1>", lambda e: self._activate_at(e, panel))
        canvas.bind("<Button-3>", lambda e: self._context(e, panel))
        canvas.bind("<F2>", lambda e: self._rename_selected(panel))
        canvas.bind("<F5>", lambda _event: self._refresh_desktop())
        canvas.bind("<Delete>", lambda e: self._delete_selected(panel))
        canvas.bind("<Alt-Delete>", lambda e: self._delete_selected(panel))
        if not panel:
            for key, dx, dy in (("Left", -1, 0), ("Right", 1, 0), ("Up", 0, -1), ("Down", 0, 1)):
                canvas.bind(f"<{key}>", lambda e, dx=dx, dy=dy: self._next_tile(dx, dy))
        for binding in ("<Shift-F10>", "<KeyPress-Menu>"):
            canvas.bind(binding, lambda e: self._keyboard_context(e, panel))
        for seq in ("<Control-c>", "<Control-C>"):
            canvas.bind(seq, lambda e, p=panel: self._copy_selected(p, cut=False))
        for seq in ("<Control-x>", "<Control-X>"):
            canvas.bind(seq, lambda e, p=panel: self._copy_selected(p, cut=True))
        for seq in ("<Control-v>", "<Control-V>"):
            canvas.bind(seq, lambda e, p=panel: self._paste_at_context(p))

    def _next_tile(self, dx, dy):
        current = next((cell for cell in self.cells if cell[:2] == self.focus), None)
        target = None
        if current:
            x, y = current[2:]
            forward = [cell for cell in self.cells if (cell[2]-x)*dx+(cell[3]-y)*dy > 0]
            target = min(forward, key=lambda c: ((c[2]-x)*dy+(c[3]-y)*dx)**2*4
                         + (c[2]-x)**2+(c[3]-y)**2, default=None)
        elif self.cells:
            target = self.cells[0]
        if target:
            self._focus_tile(target[:2])
            canvas = self.tiles[target[:2]][0]
            canvas.focus_set()
        return "break"

    def _on_leave(self, _event):
        old, self.hovered_row = self.hovered_row, -1
        self._paint_row(old)
        if self.panel and _event.widget == self.rows:
            if getattr(self, "hovered_control", None):
                self._paint_panel_controls()
            if old >= 0:
                self._show_panel_name(self.selected_row)
        elif self.tooltip_signature and self.tooltip_signature[1][0] == "desktop":
            self._hide_tooltip()
        self._cancel("hover_job")
        self._schedule_close()

    def _cancel(self, name):
        job = getattr(self, name)
        if job:
            self.root.after_cancel(job)
            setattr(self, name, None)

    def _in_desktop_label(self, item_key, x_root, y_root):
        rect = self.desktop_label_hits.get(item_key)
        return bool(rect and rect[0] <= x_root < rect[2] and rect[1] <= y_root < rect[3])

    def _in_panel_label(self, row, x, y):
        rect = self.panel_label_hits.get(row)
        return bool(rect and rect[0] <= x < rect[2] and rect[1] <= y < rect[3])

    def _in_panel_title(self, x, y):
        rect = self.panel_title_hit
        return bool(rect and rect[0] <= x < rect[2] and rect[1] <= y < rect[3])

    def _motion(self, event):
        if self.menu_open or self.drag or self.lasso or self.rename_state:
            return
        cell = self._hit(event.x_root, event.y_root)
        self._show_desktop_name(cell[:2] if cell else None)
        if cell and cell[0] == "group":
            self._cancel("leave_job")
            if self._in_desktop_label(cell[:2], event.x_root, event.y_root):
                self._cancel("hover_job")
                return
            if self.group == cell[1]:
                return
            if getattr(self, "hover_target", None) != cell[1] or not self.hover_job:
                self._cancel("hover_job")
                self.hover_target = cell[1]
                self.hover_job = self.root.after(220, self.open_panel, cell[1])
        else:
            self._cancel("hover_job")
            self._schedule_close()

    def _schedule_close(self):
        if not self.leave_job and self.group and not self.closing and not self.drag and not self.lasso and not self.rename_state and not self.menu_open and not self.external_drag:
            self.leave_job = self.root.after(360, self._close_if_outside)

    def _close_if_outside(self):
        self.leave_job = None
        if self.external_drag:
            self.leave_job = self.root.after(360, self._close_if_outside)
            return
        if self.rename_state or self.lasso or self.closing:
            return
        from custom_menu import CustomMenu

        if CustomMenu.has_active_menu():
            self._schedule_close()
            return
        x, y = self.root.winfo_pointerxy()
        cell = self._hit(x, y)
        if not self.drag and not self.menu_open and not self._in_panel(x, y) and (not cell or cell[:2] != ("group", self.group)):
            self.close_panel(revive_on_hover=True)

    def _edit_group(self, group_id, remove=False):
        if group_id == OVERFLOW:
            return
        group = self._get_group(group_id)
        if not group:
            return
        if remove:
            edited = [item for item in self.groups if item["id"] != group_id]
        else:
            self._start_rename("group", group_id)
            return
        if self._save(edited, self.positions):
            self.close_panel(immediate=True)
            self._draw_desktop()

    def _get_group(self, group_id):
        if group_id == OVERFLOW:
            return {**self.config.get_widget(KEY, "overflow_view", {}), "id": OVERFLOW, "name": "Más iconos",
                    "items": [{"path": path} for path in self.overflow]}
        return next((group for group in self.groups if group["id"] == group_id), None)

    def _in_panel(self, x, y):
        if not self.panel or self.panel.state() == "withdrawn":
            return False
        left, top, right, bottom = win32gui.GetWindowRect(self._hwnd(self.panel))
        return left <= x < right and top <= y < bottom

    def open_panel(self, group_id, focus=False):
        self._cancel("hover_job")
        self._cancel("leave_job")
        cell = next((cell for cell in self.cells if cell[:2] == ("group", group_id)), None)
        if not cell:
            return
        if self.group == group_id and self.closing:
            self.closing = False
            self._animate(1.0)
            if focus:
                self.rows.focus_force()
            return
        if not self.panel:
            from desktop_widgets import _apply_win11_rounded_modal

            self.panel = self._window(transparent=True)
            self.rows = tk.Canvas(self.panel, bg=TRANSPARENT, bd=0, highlightthickness=0, takefocus=1)
            self.rows.pack(fill="both", expand=True)
            self._register_drop(self.rows)
            self.panel.update_idletasks()
            self.panel_hwnd = self.panel._top_hwnd
            self.rows_hwnd = self.rows.winfo_id()
            self._bind_mouse(self.rows, panel=True)
            self.rows.bind("<MouseWheel>", self._wheel)
            self.rows.bind("<Up>", lambda e: self._select_row(-self.cols))
            self.rows.bind("<Down>", lambda e: self._select_row(self.cols))
            self.rows.bind("<Left>", lambda e: self._select_row(-1))
            self.rows.bind("<Right>", lambda e: self._select_row(1))
            self.rows.bind("<Home>", lambda e: self._select_index(0))
            self.rows.bind("<End>", lambda e: self._select_index(len(self.items)-1))
            self.rows.bind("<BackSpace>", lambda e: self._go_back())
            self.rows.bind("<Alt-Left>", lambda e: self._go_back())
            self.rows.bind("<Control-MouseWheel>", self._zoom)
            self.scrollbar = ttk.Scrollbar(self.panel, orient="vertical", command=self._scrollbar_move)
            self.scrollbar.bind("<Enter>", lambda e: self._cancel("leave_job"))
            self.scrollbar.bind("<Leave>", self._on_leave)
            _apply_win11_rounded_modal(self.panel)
            border = ctypes.c_uint32(0xFFFFFFFE)  # DWMWA_COLOR_NONE
            ctypes.windll.dwmapi.DwmSetWindowAttribute(
                ctypes.c_void_p(self.panel_hwnd), 34, ctypes.byref(border), ctypes.sizeof(border))
        changed = self.group != group_id or self.panel.state() == "withdrawn"
        self.group = group_id
        if changed:
            self._hide_tooltip()
            self._cancel("animate_job")
            self._clear_panel_clip()
            self.panel.withdraw()
            background = self.group_backgrounds.get("__panel")
            if background:
                win32gui.ShowWindow(background["hwnd"], win32con.SW_HIDE)
                background["visible"] = False
            self.closing = False
            self.panel_progress = 0.0
            self._set_expanded_group(group_id)
            self.folder = None
            self.items = []
            self.panel_selection.clear()
            self.scroll = 0
            self.selected_row = -1
            self._refresh_panel()
            self.panel.attributes("-alpha", 0.0)
            self.panel.deiconify()
            self.panel.update_idletasks()
            self.panel_hwnd = self._hwnd(self.panel)
            self.panel._top_hwnd = self.panel_hwnd
            self.rows_hwnd = self.rows.winfo_id()
            self._place(self.panel, *self.panel_bounds)
            self.z_order.pop(self._hwnd(self.panel), None)
            self._sync_z_order()
            self._animate(1.0)
        if focus:
            self.rows.focus_force()

    def _animate(self, target, duration=None):
        self._cancel("animate_job")
        mode = self.config.get_widget(KEY, "group_animation", "expand")
        if mode not in ("expand", "fade", "slide", "none"):
            mode = "expand"
        if duration is None:
            try:
                duration = max(80, min(400, int(self.config.get_widget(KEY, "group_animation_ms", 160))))/1000
            except (ValueError, TypeError, OverflowError):
                duration = 0.16
        current = self.panel_progress
        start = time.monotonic()
        self._clear_panel_clip()

        def frame():
            self.animate_job = None
            phase = 1.0 if mode == "none" or duration <= 0 else min(1.0, (time.monotonic()-start)/duration)
            eased = 1-(1-phase)**3
            progress = current+(target-current)*eased
            self.panel_progress = progress
            alpha = progress if mode in ("fade", "slide") else 1.0
            px, py, width, height = self.panel_bounds
            if mode == "expand":
                self._clip_panel(progress)
            if mode == "slide":
                area = next(area for area, _, _ in self.surfaces if area[0] <= px < area[2] and area[1] <= py < area[3])
                py = min(area[3]-height, py+round(18*(1-progress)))
                self._place(self.panel, px, py, width, height)
            self.panel.attributes("-alpha", alpha)
            background = self.group_backgrounds.get("__panel")
            if background:
                update_layered_pos_alpha(background["hwnd"], px, py, round(alpha*255))
                if not background["visible"] and target:
                    win32gui.ShowWindow(background["hwnd"], win32con.SW_SHOWNOACTIVATE)
                    background["visible"] = True
            if phase < 1:
                self.animate_job = self.root.after(16, frame)
            elif target == 0:
                self._finish_panel_close()
            else:
                self._clear_panel_clip()
                self._place(self.panel, *self.panel_bounds)
                self._show_panel_name(self.hovered_row if self.hovered_row >= 0 else self.selected_row)

        frame()

    def _clip_panel(self, progress):
        px, py, width, height = self.panel_bounds
        sx, sy, sw, sh = self.panel_source
        x = round((sx-px)*(1-progress))
        y = round((sy-py)*(1-progress))
        w = max(1, round(sw+(width-sw)*progress))
        h = max(1, round(sh+(height-sh)*progress))
        handles = [self._hwnd(self.panel)]
        if "__panel" in self.group_backgrounds:
            handles.append(self.group_backgrounds["__panel"]["hwnd"])
        for hwnd in handles:
            region = win32gui.CreateRoundRectRgn(x, y, x+w+1, y+h+1, 24, 24).Detach()
            try:
                win32gui.SetWindowRgn(hwnd, region, True)
            except Exception:
                win32gui.DeleteObject(region)
                raise

    def _clear_panel_clip(self):
        if self.panel:
            win32gui.SetWindowRgn(self._hwnd(self.panel), 0, True)
        if "__panel" in self.group_backgrounds:
            win32gui.SetWindowRgn(self.group_backgrounds["__panel"]["hwnd"], 0, True)

    def close_panel(self, immediate=False, revive_on_hover=False):
        if self.tooltip_signature and self.tooltip_signature[1][0] == "panel":
            self._hide_tooltip()
        self._cancel("hover_job")
        self._cancel("leave_job")
        self._cancel("load_job")
        self._watch_folder(None)
        if immediate or not self.panel or self.panel.state() == "withdrawn":
            self._cancel("animate_job")
            self._finish_panel_close()
        elif not self.closing:
            self.closing = True
            self.revive_on_hover = revive_on_hover
            self._animate(0.0)

    def _finish_panel_close(self):
        self._clear_panel_clip()
        if self.panel:
            self.panel.withdraw()
            self.rows.delete("all")
            self.scrollbar.place_forget()
        self._remove_group_background("__panel")
        self._set_expanded_group(None)
        self.group = self.folder = None
        self.panel_bounds = None
        self.panel_source = None
        self.panel_progress = 0.0
        self.closing = False
        self.revive_on_hover = False
        self.items = []
        self.panel_selection.clear()
        self.panel_images.clear()
        for key in (self.panel_cache_keys | self.panel_icon_slots.keys())-self.desktop_icon_slots.keys():
            self.icons.pop(key, None)
            self.icon_requests.pop(key, None)
        self.panel_cache_keys.clear()
        self.panel_icon_slots.clear()
        self.panel_labels.clear()
        self.row_tiles.clear()
        self.available.clear()
        self.status = None
        self.selected_row = self.hovered_row = -1
        self.trim_memory()
        if self.surfaces:
            self._sync_z_order()

    def _watch_folder(self, path):
        if path == self.watched_folder:
            return
        if self.folder_watch:
            win32file.FindCloseChangeNotification(self.folder_watch)
        self.folder_watch = None
        self.watched_folder = path
        if path:
            try:
                self.folder_watch = win32file.FindFirstChangeNotification(path, False, 0x001F)
            except (OSError, Win32Error):
                pass

    def _refresh_panel(self):
        group = self._get_group(self.group)
        if not group:
            self.close_panel(immediate=True)
            return
        self._cancel("load_job")
        self._watch_folder(self.folder)
        def display(items, status=None):
            selected = self.items[self.selected_row] if 0 <= self.selected_row < len(self.items) else None
            self.items = items
            self.status = status
            self.panel_selection.intersection_update(items)
            if selected not in self.panel_selection:
                selected = next(iter(self.panel_selection), None)
            self.selected_row = items.index(selected) if selected in items else -1
            self.hovered_row = -1
            self._layout_panel()

        if self.folder:
            if not self.items:
                display([], "Cargando…")
            result = queue.SimpleQueue()
            folder = self.folder

            def read():
                try:
                    result.put(scan_folder(folder))
                except OSError:
                    result.put(None)

            def receive():
                if result.empty():
                    self.load_job = self.root.after(25, receive)
                    return
                self.load_job = None
                items = result.get_nowait()
                display(items or [], "Carpeta no disponible" if items is None else None)

            threading.Thread(target=read, daemon=True).start()
            self.load_job = self.root.after(25, receive)
        else:
            self.available = {file_key(item["path"]) for item in group["items"] if self._matches(item)}
            seen = set()
            paths = []
            for item in group["items"]:
                key = file_key(item["path"])
                if key not in seen:
                    seen.add(key)
                    paths.append(item["path"])
            display(paths)

    def _dock_icon_size(self):
        try:
            return max(32, min(96, int(self.config.get("appearance", "folder_icon_size", 56))))
        except (ValueError, TypeError):
            return 56

    def _layout_panel(self):
        group = self._get_group(self.group)
        cell = next((cell for cell in self.cells if cell[:2] == ("group", self.group)), None)
        if not cell or not group:
            self.close_panel(immediate=True)
            return
        _, _, x, y = cell
        left, top, right, bottom = next(area for area, _, _ in self.surfaces
                                       if area[0] <= x < area[2] and area[1] <= y < area[3])
        self.grid = group.get("view", "list") == "grid"
        self.compact_list = group.get("view") == "small_list"
        size = group.get("icon_size")
        self.icon_size = 16 if self.compact_list else (size if size in ICON_SIZES else self._dock_icon_size())
        line = self.label_font.metrics("linespace")
        self.row_h = self.icon_size + 2*line + 28 if self.grid else max(line, self.icon_size)+(6 if self.compact_list else 18)
        tile_w = max(128, self.icon_size+48)
        gutter = 16
        columns, rows, list_width = {"small": (2, 2, 300), "large": (6, 5, 480)}.get(
            group.get("panel_size"), (4, 3, 380))
        self.cols = min(columns, max(1, len(self.items)), max(1, (right-left-2*PAD-gutter)//tile_w)) if self.grid else 1
        self.panel_w = min(right-left, max(258, self.cols*tile_w+2*PAD+gutter) if self.grid else list_width)
        self.total_rows = (len(self.items)+self.cols-1)//self.cols
        room = bottom-top
        row_limit = rows if self.grid else rows*4+4 if self.compact_list else rows*2+2
        self.visible_rows = max(1, min(max(1, self.total_rows), row_limit,
                                       (room-HEADER_HEIGHT-PAD)//self.row_h))
        height = HEADER_HEIGHT+PAD+(self.visible_rows*self.row_h if self.items else 60)
        size = group.get("desktop_size") if group.get("desktop_size") in ICON_SIZES else self.desktop_size
        height = min(max(height, size), bottom-top)
        self.scroll = min(self.scroll, self._max_scroll())
        scrollable = self.total_rows > self.visible_rows
        self.col_w = (self.panel_w-2*PAD-(gutter if scrollable else 0))//self.cols
        self.panel_source = self.group_bounds.get(self.group, (
            x+self.cell_w//2-size//2, y+(8 if group["name"] else self.cell_h//2-size//2), size, size))
        sx, sy, _, _ = self.panel_source
        bounds = (max(left, min(sx, right-self.panel_w)), max(top, min(sy, bottom-height)), self.panel_w, height)
        self._update_group_background("__panel", group, bounds[0], bounds[1], self.panel_w, height, 4.8)
        if bounds != self.panel_bounds:
            self.panel_bounds = bounds
            self.panel.geometry(f"{self.panel_w}x{height}")
            self._place(self.panel, *bounds)
        if scrollable:
            self.scrollbar.place(x=self.panel_w-PAD-gutter+2, y=HEADER_HEIGHT+2, width=gutter-2,
                                 height=height-HEADER_HEIGHT-PAD)
        else:
            self.scrollbar.place_forget()
        self._draw_panel()

    def _caption(self, text, width, lines=1, font=None):
        font = self.label_font if font is None else font
        if font.measure(text) <= width:
            return text
        suffix = "…" if lines == 1 else ""
        low, high = 0, len(text)
        while low < high:
            mid = (low+high+1)//2
            if font.measure(text[:mid]+suffix) <= width:
                low = mid
            else:
                high = mid-1
        if lines == 1:
            return text[:low]+suffix
        return text[:low]+"\n"+self._caption(text[low:], width, font=font)

    def _display_name(self, path):
        name = os.path.basename(path)
        if self.config.get_widget(KEY, "show_extensions", True) or os.path.isdir(path):
            return name
        return os.path.splitext(name)[0] or name

    def _panel_control_at(self, x, y):
        if 13 <= y < HEADER_HEIGHT-13:
            if self.panel_w-PAD-32 <= x < self.panel_w-PAD:
                return "settings"
            if self.panel_w-PAD-112 <= x < self.panel_w-PAD-40:
                return "view"
        return None

    def _paint_panel_controls(self, control=None):
        self.hovered_control = control
        self.rows.configure(cursor="hand2" if control else "")
        group = self._get_group(self.group)
        if not group:
            return
        color, _ = self._group_style(group)
        rgb = ImageColor.getrgb(color)
        light = sum(c*w for c, w in zip(rgb, (0.2126, 0.7152, 0.0722))) > 160
        edge = "#7c8c9f" if light else "#647184"
        hover_edge = "#405a76" if light else "#c1cfdf"
        target = 0 if light else 255
        hover_fill = "#%02x%02x%02x" % tuple(round(c*.9+target*.1) for c in rgb)
        for name in ("view", "settings"):
            self.rows.itemconfigure("control-"+name, fill=hover_fill if name == control else color,
                                    outline=hover_edge if name == control else edge)

    def _draw_panel(self):
        if not self.group or not self.panel:
            return
        self.rows.delete("all")
        self.row_tiles.clear()
        self.panel_images.clear()
        self.panel_icon_slots.clear()
        self.panel_labels.clear()
        self.panel_label_hits.clear()
        self.panel_title_hit = None
        group = self._get_group(self.group)
        if not group:
            return
        color, opacity = self._group_style(group)
        rgb = ImageColor.getrgb(color)
        self.panel_light = opacity >= 0.5 and sum(c*w for c, w in zip(rgb, (0.2126, 0.7152, 0.0722))) > 160
        foreground = "#172033" if self.panel_light else FOREGROUND
        _rounded(self.rows, PAD, 8, self.panel_w-PAD, HEADER_HEIGHT-8, 10, fill=color, outline="")
        header_foreground = "#172033" if sum(c*w for c, w in zip(rgb, (0.2126, 0.7152, 0.0722))) > 160 else FOREGROUND
        title = "‹   " + os.path.basename(self.folder) if self.folder else group["name"]
        rendered_title = self._caption(title, max(20, self.panel_w-2*PAD-130), font=self.header_font)
        self.rows.create_text(PAD+4, HEADER_HEIGHT//2, anchor="w", text=rendered_title,
                              fill=header_foreground, font=self.header_font)
        if not self.folder and self.group and self.group != OVERFLOW and rendered_title.strip():
            tw = min(self.panel_w-2*PAD-124, self.header_font.measure(rendered_title)+8)
            self.panel_title_hit = (PAD, 10, PAD+4+tw, HEADER_HEIGHT-10)
        for name, left, right in (("view", self.panel_w-PAD-112, self.panel_w-PAD-40),
                                  ("settings", self.panel_w-PAD-32, self.panel_w-PAD)):
            _rounded(self.rows, left, 13, right, HEADER_HEIGHT-13, 8,
                     fill=color, outline="#647184", width=1, tags=("control-"+name,))
        self.rows.create_text(self.panel_w-PAD-76, HEADER_HEIGHT//2, text="Vista  ▾",
                              fill=header_foreground, font=self.label_font)
        self.rows.create_text(self.panel_w-PAD-16, HEADER_HEIGHT//2, text="\uE713",
                              fill=header_foreground, font=("Segoe MDL2 Assets", -18))
        self._paint_panel_controls()
        if not self.items:
            text = self.status or ("Carpeta vacía" if self.folder else "Arrastra aquí iconos del escritorio")
            self.rows.create_text(self.panel_w//2, HEADER_HEIGHT+28, text=text,
                                  fill=foreground if self.panel_light else "#aab9d0", font=self.label_font)
        first = self.scroll*self.cols
        for index, path in enumerate(self.items[first:first+self.visible_rows*self.cols], first):
            row, col = divmod(index-first, self.cols)
            x, y = PAD+col*self.col_w, HEADER_HEIGHT+row*self.row_h
            self.row_tiles[index] = _rounded(self.rows, x+2, y+2, x+self.col_w-2, y+self.row_h-2, 10,
                                             width=1, fill=BACKGROUND, outline=BACKGROUND)
            self._paint_row(index)
            available = self._panel_item_available(path)
            cx = x+self.col_w//2 if self.grid else x+9+self.icon_size//2
            cy = y+12+self.icon_size//2 if self.grid else y+self.row_h//2
            if available:
                self._draw_icon(self.rows, path, self.icon_size, cx, cy, self.panel_icon_slots, self.panel_images)
            label = self._display_name(path)
            if not available:
                self.rows.create_text(cx, cy, text="—", fill="#91a3b8", font=self.label_font)
                label = "No disponible · " + label
            label_x = cx if self.grid else x+self.icon_size+19
            label_y = y+self.icon_size+18 if self.grid else cy
            width = self.col_w-12 if self.grid else self.col_w-self.icon_size-26
            self.panel_labels[path] = (self.rows, label_x-width//2 if self.grid else label_x,
                                      label_y if self.grid else label_y-self.label_font.metrics("linespace")//2,
                                      width, (2 if self.grid else 1)*self.label_font.metrics("linespace")+6, self.label_font)
            rendered_label = self._caption(label, width, 2 if self.grid else 1)
            self.rows.create_text(label_x, label_y, anchor="n" if self.grid else "w",
                                  text=rendered_label,
                                  justify="center" if self.grid else "left", font=self.label_font,
                                  fill=foreground if available else ("#5b6572" if self.panel_light else "#99a8b9"))
            if available:
                lines = rendered_label.splitlines() or [rendered_label]
                linespace = self.label_font.metrics("linespace")
                if self.grid:
                    tw = max(28, min(width+6, max(self.label_font.measure(line) for line in lines)+10))
                    th = len(lines)*linespace+6
                    self.panel_label_hits[index] = (label_x-tw//2, label_y-2, label_x+tw//2, label_y-2+th)
                else:
                    tw = max(28, min(width+6, self.label_font.measure(rendered_label)+10))
                    th = linespace+6
                    self.panel_label_hits[index] = (label_x-3, label_y-th//2, label_x+tw, label_y+th//2)
        if self.total_rows:
            self.scrollbar.set(self.scroll/self.total_rows, min(1, (self.scroll+self.visible_rows)/self.total_rows))
        self._show_panel_name(self.hovered_row if self.hovered_row >= 0 else self.selected_row)

    def _shortcut_tooltip_details(self, path):
        key = file_key(path)
        if key not in self.tooltip_details:
            self._remember_shortcut_details(key, read_cached_details(key))
        self.tooltip_details.move_to_end(key)
        details = self.tooltip_details[key]
        age = time.time() - details.checked_at if details is not None else None
        interval = REFRESH_INTERVAL if details and details.target else RETRY_INTERVAL
        if ((age is None or not 0 <= age < interval)
                and key not in self.tooltip_requests and len(self.tooltip_requests) < 3):
            self.tooltip_requests.add(key)
            threading.Thread(target=refresh_details, args=(path, details, self.tooltip_results), daemon=True).start()
        if details is None:
            return None
        modified = "No disponible"
        if details.modified is not None:
            try:
                modified = time.strftime("%d/%m/%Y %H:%M:%S", time.localtime(details.modified))
            except (OSError, ValueError, OverflowError):
                pass
        return details.target or "No disponible", modified

    def _remember_shortcut_details(self, key, details):
        self.tooltip_details[key] = details
        self.tooltip_details.move_to_end(key)
        if len(self.tooltip_details) > CACHE_LIMIT:
            self.tooltip_details.popitem(last=False)

    def _hide_tooltip(self):
        if self.tooltip_signature is not None:
            self.tooltip_signature = None
            self.z_order.pop(self.tooltip_hwnd, None)
            win32gui.ShowWindow(self.tooltip_hwnd, win32con.SW_HIDE)

    def _show_desktop_name(self, item):
        tile = self.tiles.get(item)
        if tile is None or item == ("group", self.expanded_group):
            self._hide_tooltip()
            return
        kind, key = item
        _, area, _, x, y, width, height = tile
        name = None
        if kind == "group":
            group = self._get_group(key)
            name = (group and group["name"]) or "Grupo sin nombre"
        elif kind == "system":
            name = "Papelera"
        self._show_tooltip(("desktop", item), key if kind == "file" else None, name,
                           area, (x, y, width, height), (x+width//2, y+height//2))

    def _show_panel_name(self, index):
        if index not in self.row_tiles or not self.panel_bounds or self.panel_progress < 1.0 or self.closing:
            self._hide_tooltip()
            return
        panel_x, panel_y, _, _ = self.panel_bounds
        area = next((area for area, _, _ in self.surfaces
                     if area[0] <= panel_x < area[2] and area[1] <= panel_y < area[3]), None)
        if area is None:
            self._hide_tooltip()
            return
        row, column = divmod(index - self.scroll*self.cols, self.cols)
        center = (panel_x + PAD + column*self.col_w + self.col_w//2,
                  panel_y + HEADER_HEIGHT + row*self.row_h + self.row_h//2)
        self._show_tooltip(("panel", index), self.items[index], None, area, self.panel_bounds, center)

    def _show_tooltip(self, source, path, name, area, anchor, center):
        if self.drag or self.external_drag or self.lasso or self.rename_state or self.menu_open:
            self._hide_tooltip()
            return
        shortcut = bool(path and path.lower().endswith(".lnk"))
        details = self._shortcut_tooltip_details(path) if shortcut else None
        style = tooltip_style(lambda key, default: self.config.get("appearance", key, default))
        if self.config.get_widget(KEY, "tooltip_custom_style", False):
            try:
                style = tooltip_style(lambda key, default: self.config.get_widget(KEY, "tooltip_"+key, default))
            except (AttributeError, TypeError, ValueError, OverflowError):
                pass
        position = self.config.get_widget(KEY, "tooltip_position", "above")
        if position not in ("above", "below", "left", "right"):
            position = "above"
        signature = (path, source, name, anchor, center, area, style, position, details,
                     self.config.get_widget(KEY, "show_extensions", True))
        if signature == self.tooltip_signature:
            return

        left, top, right, bottom = area
        title = name if name is not None else self._display_name(path)
        if shortcut:
            image = self._shortcut_tooltip_image(title, details, style, right-left)
        else:
            draw = ImageDraw.Draw(Image.new("RGBA", (1, 1)))
            padding, _ = tooltip_size(draw, "", style)
            text = self._wrap_tooltip_text(title, style[0], max(1, min(480, right-left-padding-5)))
            width, height = tooltip_size(draw, text, style)
            image = Image.new("RGBA", (width+1, height+1))
            draw_tooltip(ImageDraw.Draw(image), text, (0, 0, width, height), style)
        width, height = image.size

        ax, ay, aw, ah = anchor
        center_x, center_y = center
        x = max(left, min(center_x-width//2, right-width))
        y = max(top, min(center_y-height//2, bottom-height))
        positions = {
            "above": (x, ay-height-6), "below": (x, ay+ah+6),
            "left": (ax-width-6, y), "right": (ax+aw+6, y),
        }
        preferred = positions[position]
        x, y = next(
            ((x, y) for x, y in (preferred, *positions.values())
             if left <= x <= right-width and top <= y <= bottom-height),
            (max(left, min(preferred[0], right-width)), max(top, min(preferred[1], bottom-height))),
        )
        if not self.tooltip_hwnd:
            self.tooltip_hwnd = win32gui.CreateWindowEx(
                win32con.WS_EX_TOOLWINDOW | win32con.WS_EX_NOACTIVATE | win32con.WS_EX_LAYERED | win32con.WS_EX_TRANSPARENT,
                "Static", "", win32con.WS_POPUP, x, y, width, height, get_hidden_owner_hwnd(KEY), 0, 0, None,
            )
        if not update_layered_pil(self.tooltip_hwnd, x, y, image):
            self._hide_tooltip()
            return
        was_visible = self.tooltip_signature is not None
        self.tooltip_signature = signature
        if not was_visible:
            win32gui.ShowWindow(self.tooltip_hwnd, win32con.SW_SHOWNOACTIVATE)
            self._sync_z_order()

    @staticmethod
    def _wrap_tooltip_text(text, font, max_width, path=False):
        lines = []
        start = end = split = 0
        separators = (os.sep, "/") if path else (" ", "-")
        while end < len(text):
            if end > start and font.getlength(text[start:end+1]) > max_width:
                start_next = split if split > start else end
                lines.append(text[start:start_next])
                start = end = start_next
                continue
            if text[end] in separators:
                split = end+1
            end += 1
        return "\n".join([*lines, text[start:]])

    def _shortcut_tooltip_image(self, title, details, style, available_width):
        title_font, size, background, foreground, opacity = style
        family = title_font.getname()[0] if hasattr(title_font, "getname") else "Segoe UI"
        title_size = max(12, size)
        if title_size != size and hasattr(title_font, "font_variant"):
            title_font = title_font.font_variant(size=title_size)
        path_font = resolve_styled_font(family, 16)
        date_font = resolve_styled_font(family, 15)
        label_font = resolve_styled_font(family, 12, bold=True)

        luminance = 0.2126*background[0] + 0.7152*background[1] + 0.0722*background[2]
        light = opacity >= 0.65 and luminance > 155
        body = (31, 41, 55) if light else (235, 240, 248)
        muted = (75, 85, 99) if light else (185, 198, 216)
        border = (20, 28, 39) if light else (232, 239, 250)
        pad_x, pad_y = 14, 11
        max_width = max(1, min(480, available_width-2*pad_x-5))
        measure = ImageDraw.Draw(Image.new("RGBA", (1, 1)))
        rows = [(title, title_font, foreground, 0, False)]
        if details is None:
            rows.append(("Consultando destino…", date_font, muted, 9, False))
        else:
            target, modified = details
            rows.extend((
                ("Ubicación", label_font, muted, 11, False),
                (target, path_font, body, 3, True),
                ("Última modificación", label_font, muted, 9, False),
                (modified, date_font, body, 3, False),
            ))

        width, y = 0, pad_y
        rule_y = 0
        laid_out = []
        for index, (value, font, color, gap, is_path) in enumerate(rows):
            text = self._wrap_tooltip_text(value, font, max_width, path=is_path)
            left, top, right, bottom = measure.multiline_textbbox((0, 0), text, font=font, spacing=3)
            y += gap
            laid_out.append((text, font, color, pad_x-left, y-top))
            width = max(width, right-left)
            y += bottom-top
            if index == 0:
                rule_y = y+4

        image = Image.new("RGBA", (math.ceil(width)+2*pad_x, math.ceil(y)+pad_y))
        draw = ImageDraw.Draw(image)
        if opacity > 0.01:
            draw.rounded_rectangle(
                (0, 0, image.width-1, image.height-1), radius=12,
                fill=(*background, round(255*opacity)),
            )
            draw.line((pad_x, rule_y, image.width-pad_x-1, rule_y), fill=(*border, round(45*opacity)))

        for text, font, color, x, y in laid_out:
            if opacity < 0.55:
                draw.multiline_text((x+1, y+1), text, fill=(0, 0, 0, 175), font=font, spacing=3)
            draw.multiline_text((x, y), text, fill=(*color, 255), font=font, spacing=3)
        return image

    def _refresh_tooltip(self):
        if self.tooltip_signature is not None:
            surface, item = self.tooltip_signature[1]
            if surface == "panel":
                self._show_panel_name(item)
            else:
                self._show_desktop_name(item)

    def _paint_row(self, index):
        if index not in self.row_tiles:
            return
        fill, edge = "", ""
        if 0 <= index < len(self.items) and self.items[index] in self.panel_selection:
            fill, edge = ("#c7dcf8", "#709ddb") if self.panel_light else ("#223752", "#4d6e96")
        elif index == self.hovered_row:
            fill, edge = ("#e1eaf8", "#8aadd4") if self.panel_light else ("#1e2c42", "#31445c")
        self.rows.itemconfigure(self.row_tiles[index], fill=fill, outline=edge)

    def _panel_motion(self, event):
        if self.closing and self.revive_on_hover:
            self.closing = False
            self._animate(1.0)
        self._cancel("leave_job")
        control = self._panel_control_at(event.x, event.y)
        if control != getattr(self, "hovered_control", None):
            self._paint_panel_controls(control)
        index = self._row_at(event.x, event.y)
        if index != self.hovered_row:
            old, self.hovered_row = self.hovered_row, index
            self._paint_row(old)
            self._paint_row(index)
        self._show_panel_name(index if index >= 0 else self.selected_row)

    def _max_scroll(self):
        return max(0, self.total_rows-self.visible_rows)

    def _scroll_to(self, row):
        row = max(0, min(row, self._max_scroll()))
        if row != self.scroll:
            self.scroll = row
            self.hovered_row = -1
            self._draw_panel()

    def _wheel(self, event):
        if event.delta:
            steps = max(1, abs(event.delta)//120)
            self._scroll_to(self.scroll + (-steps if event.delta > 0 else steps))
        return "break"

    def _scrollbar_move(self, action, value, units=None):
        if action == "moveto":
            self._scroll_to(round(float(value)*self.total_rows))
        else:
            self._scroll_to(self.scroll+int(value)*(self.visible_rows if units == "pages" else 1))

    def _select_row(self, offset):
        index = 0 if self.selected_row < 0 else self.selected_row+offset
        self._select_index(max(0, min(index, len(self.items)-1)))

    def _select_index(self, index, *, toggle=False, keep=False):
        path = self.items[index] if 0 <= index < len(self.items) else None
        previous = self.panel_selection
        self.panel_selection = self._selection_after_click(previous, path, toggle, keep)
        if path in self.panel_selection:
            self.selected_row = index
            self._scroll_to(min(max(self.scroll, index//self.cols-self.visible_rows+1), index//self.cols))
        else:
            self.selected_row = next((i for i, path in enumerate(self.items) if path in self.panel_selection), -1)
        changed = previous ^ self.panel_selection
        for i in self.row_tiles:
            if i < len(self.items) and self.items[i] in changed:
                self._paint_row(i)
        self._show_panel_name(self.selected_row)

    def _row_at(self, x, y):
        if not (PAD <= x < PAD+self.cols*self.col_w and HEADER_HEIGHT <= y < HEADER_HEIGHT+self.visible_rows*self.row_h):
            return -1
        index = (self.scroll+(y-HEADER_HEIGHT)//self.row_h)*self.cols+(x-PAD)//self.col_w
        return index if index < len(self.items) else -1

    def _press(self, event, panel):
        self._hide_drag_preview()
        self.collapse_on_release = False
        self.toggle_on_release = None
        self.label_press = None
        if panel and not self.group:
            return
        event.widget.focus_force()
        toggle = bool(event.state & CTRL_MASK)
        if panel:
            if event.y < HEADER_HEIGHT:
                control = self._panel_control_at(event.x, event.y) or ("back" if self.folder else "header")
                if control == "header" and not toggle and self.group and self.group != OVERFLOW and self._in_panel_title(event.x, event.y):
                    self.label_press = (True, ("group", self.group))
                self.press = ((control, self.group), event.x_root, event.y_root)
                return
            row = self._row_at(event.x, event.y)
            path = self.items[row] if row >= 0 else None
            was_sole = len(self.panel_selection) == 1 and path in self.panel_selection
            deferred = toggle and path in self.panel_selection
            if deferred:
                self.toggle_on_release = (True, ("file", path))
            if path or not toggle:
                self._select_index(row, toggle=toggle and not deferred, keep=True)
            if path and not toggle and self._panel_item_available(path) and (self.grid or was_sole) and self._in_panel_label(row, event.x, event.y):
                self.label_press = (True, ("file", path, row))
            item = ("file", path) if path in self.panel_selection else None
            selection = self.panel_selection
        else:
            cell = self._hit(event.x_root, event.y_root)
            if cell is None:
                self._start_lasso(event)
                return
            item = cell[:2] if cell else None
            deferred = toggle and (item in self.object_selection or (
                item and item[0] == "file" and item[1] in self.desktop_selection))
            if deferred:
                self.toggle_on_release = (False, item)
            if item or not toggle:
                self._focus_tile(item, toggle=toggle and not deferred, keep=True)
            if item and not toggle and self._in_desktop_label(item, event.x_root, event.y_root):
                self.label_press = (False, item)
            selection = self.desktop_selection
            if item and item[0] == "file" and item[1] not in selection:
                item = None
        count = len(selection) + (len(self.object_selection) if not panel else 0)
        self.collapse_on_release = bool(item and item[0] == "file" and not toggle and count > 1)
        self.press = (item, event.x_root, event.y_root) if item else None

    def _start_lasso(self, event):
        self._hide_tooltip()
        self.close_panel(immediate=True)
        self.press = self.drag = None
        self.toggle_on_release = None
        self.label_press = None
        self.lasso = {
            "x": event.x_root, "y": event.y_root, "widget": event.widget,
            "files": set(self.desktop_selection), "objects": set(self.object_selection),
            "toggle": bool(event.state & CTRL_MASK),
        }
        event.widget.grab_set()
        self._update_lasso(event)

    def _update_lasso(self, event):
        state = self.lasso
        if state is None:
            return
        left, right = sorted((state["x"], event.x_root))
        top, bottom = sorted((state["y"], event.y_root))
        hits = {(kind, key) for kind, key, x, y in self.cells
                if left < x+self.cell_w and right > x and top < y+self.cell_h and bottom > y}
        selected = hits ^ ({("file", p) for p in state["files"]} | state["objects"]) if state["toggle"] else hits
        before = {("file", p) for p in self.desktop_selection} | self.object_selection
        old_focus = self.focus
        self.desktop_selection = {key for kind, key in selected if kind == "file"}
        self.object_selection = {item for item in selected if item[0] != "file"}
        self.focus = next((cell[:2] for cell in self.cells if cell[:2] in selected), None)
        for item in before ^ selected | {old_focus, self.focus}:
            self._paint_tile(item)
        for area, _, canvas in self.front_surfaces:
            canvas.delete("selection")
            canvas.create_rectangle(left-area[0], top-area[1], right-area[0], bottom-area[1],
                                    outline="#8cbfff", fill="#28629c", stipple="gray50", tags="selection")

    def _end_lasso(self, cancel=False):
        state, self.lasso = self.lasso, None
        if state is None:
            return
        if cancel:
            before = {("file", p) for p in self.desktop_selection} | self.object_selection
            self.desktop_selection, self.object_selection = state["files"], state["objects"]
            after = {("file", p) for p in self.desktop_selection} | self.object_selection
            old_focus, self.focus = self.focus, next(iter(after), None)
            for item in before ^ after | {old_focus, self.focus}:
                self._paint_tile(item)
        for _, _, canvas in self.front_surfaces:
            canvas.delete("selection")
        try:
            state["widget"].grab_release()
        except tk.TclError:
            pass
        self.press = None

    def _move_selection(self, selected, x, y):
        origins = [cell for cell in self.cells if cell[:2] in selected]
        if not origins:
            return
        anchor = self._fit(x-self.cell_w//2, y-self.cell_h//2, x, y)
        if not anchor:
            return
        dx, dy = anchor[0]-origins[0][2], anchor[1]-origins[0][3]
        positions = dict(self.positions)
        groups = {group["id"]: dict(group) for group in self.groups}
        for kind, key, cx, cy in origins:
            pos = self._fit(cx+dx, cy+dy, x, y)
            if kind == "group" and key in groups:
                groups[key]["pos"] = pos
            elif kind in ("file", "system"):
                positions[file_key(key) if kind == "file" else key] = pos
        groups = list(groups.values())
        try:
            layout = self._desktop_layout(groups, positions)
        except RuntimeError as exc:
            messagebox.showinfo("Escritorio +", str(exc), parent=self.root)
            return
        if self._save(groups, positions):
            self._draw_desktop(layout)
            if self.group:
                self._layout_panel()

    def _drag_icon(self, kind, key):
        from icon_extractor import create_fallback_icon

        if kind == "group":
            group = self._get_group(key)
            size = group.get("desktop_size") if group and group.get("desktop_size") in ICON_SIZES else self.desktop_size
            image = self._folder_image(size, size, self._group_style(group)[0], *self._folder_appearance()).copy()
            tile, bounds = self.tiles.get((kind, key)), self.group_bounds.get(key)
            if tile and bounds:
                canvas, area = tile[:2]
                photos = {str(photo): photo for photo in self.icons.values() if photo}
                for item in canvas.find_withtag("group-"+key):
                    if canvas.type(item) == "image":
                        photo = photos.get(canvas.itemcget(item, "image"))
                        if photo:
                            icon = ImageTk.getimage(photo)
                            x, y = canvas.coords(item)
                            image.alpha_composite(icon, (round(x-bounds[0]+area[0]-icon.width/2),
                                                         round(y-bounds[1]+area[1]-icon.height/2)))
            return image if image.getbbox() else create_fallback_icon(group.get("name", "Grupo"), size=size)
        cached = [(abs(cache_key[1]-64), photo) for cache_key, photo in self.icons.items()
                  if cache_key[0] == key and photo]
        if cached:
            return ImageTk.getimage(min(cached, key=lambda entry: entry[0])[1])
        return create_fallback_icon(self._display_name(key), size=48)

    def _show_drag_preview(self, items, point, count=None):
        self._hide_drag_preview()
        try:
            images = [self._drag_icon(kind, key) for kind, key in items[:3]]
            self._drag_preview = DragPreview(images, point, count=len(items) if count is None else count)
        except Exception as exc:
            print(f"[DesktopGroups] Vista previa del arrastre: {exc}")

    def _move_drag_preview(self, x, y):
        preview = getattr(self, "_drag_preview", None)
        if preview:
            try:
                preview.move(x, y)
            except Exception as exc:
                self._hide_drag_preview()
                print(f"[DesktopGroups] Vista previa del arrastre: {exc}")

    def _hide_drag_preview(self):
        preview = getattr(self, "_drag_preview", None)
        self._drag_preview = None
        if preview:
            preview.close()

    def _drag_motion(self, event):
        self._move_drag_preview(event.x_root, event.y_root)
        if self.lasso:
            self._update_lasso(event)
            return
        if self.drag and self.drag[0] == "panel_group":
            self._update_panel_group_drag(event.x_root, event.y_root)
            return
        if not self.press or self.drag:
            return
        item, x, y = self.press
        if item[0] in ("header", "back"):
            if (not self.group or self.group == OVERFLOW or not self.panel or not self.panel_bounds
                    or abs(event.x_root-x)+abs(event.y_root-y) < 9):
                return
            self._cancel("hover_job")
            self._cancel("leave_job")
            self._cancel("animate_job")
            self.toggle_on_release = None
            self.label_press = None
            self.closing = False
            self.panel_progress = 1.0
            self._clear_panel_clip()
            self.panel.attributes("-alpha", 1.0)
            px0, py0, pw, ph = self.panel_bounds
            self.drag = ("panel_group", (self.group, x, y, px0, py0, pw, ph))
            event.widget.grab_set()
            event.widget.configure(cursor="fleur")
            self._update_panel_group_drag(event.x_root, event.y_root)
            return
        if item[0] not in ("file", "group", "system") or abs(event.x_root-x)+abs(event.y_root-y) < 9:
            return
        self._cancel("hover_job")
        self._cancel("leave_job")
        self.toggle_on_release = None
        self.label_press = None
        if self.object_selection and len(self.object_selection)+len(self.desktop_selection) > 1:
            selected = {("file", path) for path in self.desktop_selection} | self.object_selection
            self.drag = ("desktop", tuple(cell[:2] for cell in self.cells if cell[:2] in selected))
            self._show_drag_preview(self.drag[1], (event.x_root, event.y_root))
            self._hide_tooltip()
            event.widget.configure(cursor="fleur")
            return
        if item[0] in ("group", "system"):
            self.drag = item
            self._show_drag_preview((item,), (event.x_root, event.y_root))
            self._hide_tooltip()
            event.widget.configure(cursor="fleur")
            return
        panel = self.panel is not None and event.widget == self.rows
        paths = self._selected_paths(item[1], panel)
        if not paths or (panel and any(not self._panel_item_available(p) for p in paths)):
            return
        self.drag = ("file", paths)
        self._hide_tooltip()
        self.press = None
        self.collapse_on_release = False
        members = set(paths)
        from_folder = bool(panel and self.folder)
        foreground = win32gui.GetForegroundWindow()
        copy = False
        destinations = {}

        def destination_at(px, py, zone, cell):
            if zone == "panel":
                row = self._row_at(px-self.rows.winfo_rootx(), py-self.rows.winfo_rooty())
                path = self.items[row] if row >= 0 else None
            else:
                path = cell[1] if cell and cell[0] == "file" else None
            if path in members:
                return self.folder if zone == "panel" else None
            if path and path not in destinations:
                destinations[path] = folder_target(path)
            return destinations.get(path) or (self.folder if zone == "panel" else None)

        def over_widget(px, py):
            nonlocal foreground, copy
            self._move_drag_preview(px, py)
            copy = bool(win32api.GetKeyState(win32con.VK_CONTROL) & 0x8000)
            current = win32gui.GetForegroundWindow()
            if current != foreground:
                foreground = current
                self._sync_z_order()
            zone = self._drop_zone(px, py)
            cell = self._hit(px, py) if zone == "desktop" else None
            destination = destination_at(px, py, zone, cell) if zone else None
            target = cell[:2] if cell and cell[1] != OVERFLOW and cell[1] not in members else None
            self._highlight_drop(target)
            if zone and ((from_folder and not destination and not (cell and cell[0] == "system"))
                         or (zone == "panel" and not destination and (self.folder or self.group == OVERFLOW))
                         or (cell and cell[1] == OVERFLOW)):
                return "blocked"
            return zone

        try:
            self._show_drag_preview(tuple(("file", path) for path in paths[:3]),
                                    (event.x_root, event.y_root), count=len(paths))
            external_info = {}
            point, moved = drag_files(paths, over_widget, external_info=external_info)
            recycle_drop = point and (self._hit(*point) or (None,))[0] == "system"
            destination = destination_at(*point, self._drop_zone(*point), self._hit(*point)) if point else None
            if point and (not from_folder or recycle_drop or destination) and self.surfaces:
                self._drop(self.drag, *point, copy=copy)
            elif (not point and external_info.get("external_drop") and external_info.get("effect", 0) == 0
                  and external_info.get("point")):
                target_hwnd = win32gui.WindowFromPoint(external_info["point"])
                if target_hwnd and is_outlook_hwnd(target_hwnd):
                    attach_paths_to_outlook_async(
                        paths,
                        parent=self.root,
                        drop_point=external_info["point"],
                        target_hwnd=win32gui.GetAncestor(target_hwnd, 2) or target_hwnd,
                        on_error=lambda msg: messagebox.showerror("Outlook", msg, parent=self.root),
                    )
            elif moved and panel and not from_folder and self.group != OVERFLOW:
                expiry = time.monotonic() + 120
                self.moved_members.update((file_key(path), expiry) for path in paths)
                self._read_desktop()
                self._draw_desktop()
                self._refresh_panel()
        except (OSError, Win32Error, com_error) as exc:
            messagebox.showerror("Arrastrar archivos", f"Windows no pudo entregar la selección.\n{exc}", parent=self.root)
        finally:
            self._hide_drag_preview()
            self.drag = None
            self._highlight_drop(None)
            self._schedule_close()

    def _set_drop_highlight(self, target):
        if target != self.drop_target:
            old, self.drop_target = self.drop_target, target
            self._paint_tile(old)
            self._paint_tile(target)
            return True
        return False

    def _highlight_drop(self, target):
        if self._set_drop_highlight(target):
            self._flush_tile_highlights()
            self.root.update_idletasks()

    def _poll_external_drag(self):
        self.external_drag_job = None
        if not self.desktop:
            return
        try:
            if self.external_drag:
                self._hide_tooltip()
            refreshed = False
            while not self.tooltip_results.empty():
                key, details = self.tooltip_results.get_nowait()
                self.tooltip_requests.discard(key)
                self._remember_shortcut_details(key, details)
                refreshed = True
            if refreshed:
                self._refresh_tooltip()
            if not self.drag:
                target = self.external_drop_highlight if self.external_drag else None
                self._set_drop_highlight(target)
            if self.need_schedule_close and not self.external_drag:
                self.need_schedule_close = False
                self._schedule_close()
        except Exception as exc:
            print(f"[DesktopGroups] poll drag: {exc}")
        if self.desktop:
            self.external_drag_job = self.root.after(60, self._poll_external_drag)

    def _drop_root(self):
        root = self.roots[0] if self.roots else None
        return root if root and os.path.isdir(root) else None

    def _cached_folder_target(self, path):
        folders = self.external_drag["folders"]
        if path not in folders:
            folders[path] = folder_target(path)
        return folders[path]

    def _external_destination(self, x, y):
        zone = self._drop_zone(x, y)
        if not zone:
            return None
        root = self._drop_root()
        if zone == "panel":
            row = -1
            if self.rows_hwnd and self.cols and self.col_w and self.row_h and win32gui.IsWindow(self.rows_hwnd):
                rx, ry = win32gui.GetWindowRect(self.rows_hwnd)[:2]
                row = self._row_at(x-rx, y-ry)
            path = self.items[row] if 0 <= row < len(self.items) else None
            if path:
                folder = self._cached_folder_target(path)
                if folder:
                    return folder, None, None, None
            if self.folder:
                return self.folder, None, None, None
            if not root:
                return None
            return root, self.group if self.group != OVERFLOW else None, None, None
        cell = self._hit(x, y)
        if cell:
            kind, key = cell[:2]
            if kind == "system":
                return RECYCLE_BIN, None, None, cell[:2]
            if kind == "group":
                if not root:
                    return None
                return root, key if key != OVERFLOW else None, None, cell[:2]
            if kind == "file":
                folder = self._cached_folder_target(key)
                if folder:
                    return folder, None, None, cell[:2]
        if not root:
            return None
        return root, None, (x, y), None

    def _get_drag_helper(self):
        if self.drag_helper is None:
            try:
                self.drag_helper = pythoncom.CoCreateInstance(
                    shell.CLSID_DragDropHelper, None, pythoncom.CLSCTX_INPROC_SERVER, shell.IID_IDropTargetHelper,
                )
            except Exception:
                self.drag_helper = False
        return self.drag_helper or None

    def _external_drag_enter(self, data, keys, effect):
        if self.drag:
            return effect & (shellcon.DROPEFFECT_MOVE | shellcon.DROPEFFECT_COPY)
        self.external_drag = {"data": data, "dest": None, "target": None, "info": None, "targets": {}, "folders": {}}
        self.need_schedule_close = False
        result = self._external_retarget(keys, effect)
        helper = self._get_drag_helper()
        if helper:
            try:
                pt = win32gui.GetCursorPos()
                hwnd = win32gui.WindowFromPoint(pt)
                hwnd = (win32gui.GetAncestor(hwnd, 2) or hwnd) if hwnd else 0
                helper.DragEnter(hwnd, data, pt, result)
            except Exception:
                pass
        return result

    def _external_retarget(self, keys, effect):
        state = self.external_drag
        pt = win32gui.GetCursorPos()
        info = self._external_destination(*pt)
        dest = info[0] if info else None
        target = state["target"]
        if dest != state["dest"]:
            if target:
                try:
                    target.DragLeave()
                except Exception:
                    pass
            state["dest"] = dest
            target = None
            result = shellcon.DROPEFFECT_NONE
            if dest:
                if dest in state["targets"]:
                    target = state["targets"][dest]
                else:
                    try:
                        target = folder_drop_target(self.root_hwnd, dest)
                    except Exception:
                        target = None
                    state["targets"][dest] = target
                if target:
                    try:
                        result = int(target.DragEnter(state["data"], keys, pt, effect) or 0)
                    except Exception:
                        result = shellcon.DROPEFFECT_NONE
        else:
            if target:
                try:
                    result = int(target.DragOver(keys, pt, effect) or 0)
                except Exception:
                    result = shellcon.DROPEFFECT_NONE
            else:
                result = shellcon.DROPEFFECT_NONE
        state["target"] = target
        state["info"] = info
        self.external_drop_highlight = info[3] if info and result else None
        return result

    def _external_drag_over(self, keys, effect):
        if self.drag or not self.external_drag:
            return shellcon.DROPEFFECT_NONE
        result = self._external_retarget(keys, effect)
        helper = self._get_drag_helper()
        if helper:
            try:
                helper.DragOver(win32gui.GetCursorPos(), result)
            except Exception:
                pass
        return result

    def _external_drag_leave(self):
        state = self.external_drag
        if state and state["target"]:
            try:
                state["target"].DragLeave()
            except Exception:
                pass
        if self.drag_helper:
            try:
                self.drag_helper.DragLeave()
            except Exception:
                pass
        self.external_drop_highlight = None
        self.external_drag = None
        self.need_schedule_close = True

    def _external_drop(self, data, keys, effect):
        if self.drag or not self.external_drag:
            return shellcon.DROPEFFECT_NONE
        result = self._external_retarget(keys, effect)
        state, self.external_drag = self.external_drag, None
        self.external_drop_highlight = None
        pt = win32gui.GetCursorPos()
        helper = self._get_drag_helper()
        if helper:
            try:
                helper.Drop(data, pt, result)
            except Exception:
                pass
        target = state["target"]
        info = state["info"]
        if not target or result == shellcon.DROPEFFECT_NONE:
            if target:
                try:
                    target.DragLeave()
                except Exception:
                    pass
            self.need_schedule_close = True
            return shellcon.DROPEFFECT_NONE
        dest, group, point, _ = info
        root = self._drop_root()
        if root and file_key(dest) == file_key(root):
            try:
                before = {file_key(p) for p in scan_folder(dest)}
            except OSError:
                before = set(self.entries)
            self.pending_drop = {
                "root": file_key(dest),
                "before": before,
                "group": group,
                "point": point,
                "deadline": time.monotonic() + 20,
            }
        was_open, self.menu_open = self.menu_open, True
        try:
            result = int(target.Drop(data, keys, pt, effect) or 0)
        except com_error as exc:
            print(f"[DesktopGroups] drop: {exc}")
            result = shellcon.DROPEFFECT_NONE
        finally:
            self.menu_open = was_open
        self.need_schedule_close = True
        return result

    def _apply_pending_drop(self):
        pending = self.pending_drop
        if not pending:
            return
        try:
            if time.monotonic() > pending["deadline"]:
                self.pending_drop = None
                return
            fresh = [
                path for key, path in self.entries.items()
                if key not in pending["before"] and file_key(os.path.dirname(path)) == pending["root"]
            ]
            if not fresh:
                return
            pending["before"].update(file_key(path) for path in fresh)
            if pending["group"] and self._get_group(pending["group"]):
                self._move_icons(fresh, pending["group"])
            elif pending["point"]:
                positions = self._free_positions_near(fresh, *pending["point"])
                if positions:
                    self._move_icons(fresh, None, positions)
        except Exception as exc:
            print(f"[DesktopGroups] pending drop: {exc}")

    def _update_panel_group_drag(self, x_root, y_root):
        if not self.drag or self.drag[0] != "panel_group" or not self.panel or not self.panel_bounds:
            return
        self._hide_tooltip()
        _, x0, y0, px0, py0, pw, ph = self.drag[1]
        nx, ny = px0 + (x_root - x0), py0 + (y_root - y0)
        area = next((a for a, _, _ in self.surfaces if a[0] <= x_root < a[2] and a[1] <= y_root < a[3]), None)
        if area:
            left, top, right, bottom = area
            nx = max(left, min(nx, right - pw))
            ny = max(top, min(ny, bottom - ph))
        self.panel_bounds = (nx, ny, pw, ph)
        self._place(self.panel, nx, ny, pw, ph)
        background = self.group_backgrounds.get("__panel")
        if background:
            group = self._get_group(self.group)
            opacity = self._group_style(group)[1] if group else 1.0
            update_layered_pos_alpha(background["hwnd"], nx, ny, round(opacity * 255))
            if not background["visible"]:
                win32gui.ShowWindow(background["hwnd"], win32con.SW_SHOWNOACTIVATE)
                background["visible"] = True

    def _finish_panel_group_drag(self, state, x_root, y_root):
        group_id, x0, y0, px0, py0, pw, ph = state
        group = self._get_group(group_id)
        if not group or group_id == OVERFLOW:
            return
        dx, dy = x_root - x0, y_root - y0
        size = group.get("desktop_size") if group.get("desktop_size") in ICON_SIZES else self.desktop_size
        x_off = self.cell_w // 2 - size // 2
        y_off = 8 if group.get("name") else (self.cell_h // 2 - size // 2)
        raw_px, raw_py = px0 + dx, py0 + dy
        target_x, target_y = raw_px - x_off, raw_py - y_off
        area = next((a for a, _, _ in self.surfaces if a[0] <= x_root < a[2] and a[1] <= y_root < a[3]), None)
        if area:
            left, top, right, bottom = area
            if raw_px > right - pw and x_root >= right - self.cell_w:
                target_x = max(target_x, x_root - self.cell_w // 2)
            if raw_py > bottom - ph and y_root >= bottom - self.cell_h:
                target_y = max(target_y, y_root - self.cell_h // 2)
        pos = self._fit(target_x, target_y, x_root, y_root)
        if pos is None and self.panel_bounds:
            bx, by, bw, bh = self.panel_bounds
            pos = self._fit(target_x, target_y, bx + min(bw // 2, self.cell_w // 2), by + min(bh // 2, self.cell_h // 2))
        if pos is None:
            if self.group == group_id:
                self.panel_bounds = None
                self._layout_panel()
            return
        groups = [{**item, "pos": pos} if item["id"] == group_id else item for item in self.groups]
        old_metrics = self.icon_metrics
        try:
            layout = self._desktop_layout(groups, self.positions)
        except RuntimeError as exc:
            self._set_icon_metrics(*old_metrics)
            messagebox.showinfo("Escritorio +", str(exc), parent=self.root)
            if self.group == group_id:
                self.panel_bounds = None
                self._layout_panel()
            return
        if self._save(groups, self.positions):
            self._draw_desktop(layout)
            if self.group == group_id:
                self.panel_bounds = None
                self._layout_panel()
        else:
            self._set_icon_metrics(*old_metrics)
            if self.group == group_id:
                self.panel_bounds = None
                self._layout_panel()

    def _free_positions_near(self, paths, x, y, exclude=()):
        area = next((area for area, _, _ in self.surfaces if area[0] <= x < area[2] and area[1] <= y < area[3]), None)
        if not area:
            return {}
        anchor = self._fit(x-self.cell_w//2, y-self.cell_h//2, x, y)
        if not anchor:
            return {}
        ax, ay = anchor
        candidates = [(ax, ay)] + sorted(
            self._grid_slots(area),
            key=lambda p: ((p[0]-ax)**2 + (p[1]-ay)**2, p[1], p[0]),
        )
        excluded = {file_key(p) for p in exclude}
        taken = [(cx, cy) for kind, key, cx, cy in self.cells if not (kind == "file" and file_key(key) in excluded)]
        result = {}
        for path in paths:
            chosen = next(
                (p for p in candidates if all(abs(p[0]-cx) >= self.step_x or abs(p[1]-cy) >= self.step_y for cx, cy in taken)),
                None,
            )
            if chosen is None:
                break
            taken.append(chosen)
            result[file_key(path)] = list(chosen)
        return result

    def _set_clipboard(self, paths, cut=False):
        try:
            set_clipboard_files(paths, cut=cut)
        except Exception as exc:
            messagebox.showerror("Escritorio +", f"No se pudo copiar al portapapeles.\n{exc}", parent=self.root)

    def _copy_selected(self, panel, cut=False):
        if self.rename_state:
            return
        if panel:
            anchor = self.items[self.selected_row] if 0 <= self.selected_row < len(self.items) else next(iter(self.panel_selection), None)
            paths = tuple(p for p in (self._selected_paths(anchor, True) if anchor else ()) if self._panel_item_available(p))
        else:
            anchor = self.focus[1] if self.focus and self.focus[0] == "file" else next(iter(self.desktop_selection), None)
            paths = tuple(p for p in (self._selected_paths(anchor, False) if anchor else ()) if file_key(p) in self.entries)
            if not paths:
                group_ids = [key for kind, key in self.object_selection if kind == "group" and key != OVERFLOW]
                if not group_ids and self.focus and self.focus[0] == "group" and self.focus[1] != OVERFLOW:
                    group_ids = [self.focus[1]]
                collected = []
                for gid in group_ids:
                    group = self._get_group(gid)
                    if group:
                        collected.extend(item["path"] for item in group["items"] if self._matches(item))
                paths = tuple(dict.fromkeys(collected))
        if paths:
            self._set_clipboard(paths, cut=cut)
        return "break"

    def _paste_at_context(self, panel):
        if self.rename_state:
            return
        if panel and self.group:
            if self.folder:
                self._paste_files("folder", self.folder)
            elif self.group != OVERFLOW:
                self._paste_files("group", self.group)
            else:
                self._paste_files("desktop")
        else:
            if not self.desktop_selection and self.focus and self.focus[0] == "group" and self.focus[1] != OVERFLOW:
                self._paste_files("group", self.focus[1])
            else:
                self._paste_files("desktop")
        return "break"

    def _transfer_to_root(self, paths, root, copy):
        try:
            before = {file_key(p) for p in scan_folder(root)}
        except OSError:
            before = set(self.entries)
        owner = self.root_hwnd or self._hwnd(self.root)
        was_open, self.menu_open = self.menu_open, True
        ok = False
        try:
            ok = bool(move_files(owner, paths, root, copy=copy))
        except (OSError, ValueError, Win32Error, com_error) as exc:
            messagebox.showerror("Escritorio +", str(exc), parent=self.root)
        finally:
            self.menu_open = was_open
            if not copy and ok:
                self.moved_members.update((file_key(p), time.monotonic()+120) for p in paths)
            self._read_desktop()
        root_key = file_key(root)
        fresh = [entry for key, entry in self.entries.items()
                 if key not in before and file_key(os.path.dirname(entry)) == root_key]
        return ok, fresh

    def _paste_files(self, target_kind, target_value=None, drop_point=None):
        paths, is_cut = get_clipboard_files()
        if not paths:
            return
        if target_kind == "folder":
            was_open, self.menu_open = self.menu_open, True
            moved = False
            try:
                moved = bool(move_files(self.root_hwnd or self._hwnd(self.root), paths, target_value, copy=not is_cut))
            except (OSError, ValueError, Win32Error, com_error) as exc:
                messagebox.showerror("Escritorio +", str(exc), parent=self.root)
            finally:
                self.menu_open = was_open
                if is_cut and moved:
                    self.moved_members.update((file_key(p), time.monotonic()+120) for p in paths)
                self._read_desktop()
                self._draw_desktop()
                if self.group:
                    self._refresh_panel()
                self._schedule_close()
            if is_cut and moved:
                clear_clipboard()
            return
        root = self._drop_root()
        if not root:
            return
        on_desktop = [p for p in paths if file_key(p) in self.entries]
        external = [p for p in paths if file_key(p) not in self.entries]
        if target_kind == "group":
            if not target_value or target_value == OVERFLOW or not self._get_group(target_value):
                return
            if is_cut:
                if on_desktop:
                    self._move_icons(on_desktop, target_value)
                ext_ok = True
                if external:
                    ext_ok, fresh = self._transfer_to_root(external, root, copy=False)
                    if fresh:
                        self._move_icons(fresh, target_value)
                    else:
                        self._draw_desktop()
                        if self.group:
                            self._refresh_panel()
                if ext_ok:
                    clear_clipboard()
            else:
                _, fresh = self._transfer_to_root(paths, root, copy=True)
                if fresh:
                    self._move_icons(fresh, target_value)
                else:
                    self._draw_desktop()
                    if self.group:
                        self._refresh_panel()
            self._schedule_close()
            return
        point = drop_point
        if point is None:
            cx, cy = win32gui.GetCursorPos()
            if any(a[0] <= cx < a[2] and a[1] <= cy < a[3] for a, _, _ in self.surfaces):
                point = (cx, cy)
        if is_cut:
            if on_desktop:
                positions = self._free_positions_near(on_desktop, *point, exclude=on_desktop) if point else {}
                self._move_icons(on_desktop, None, positions=positions)
            ext_ok = True
            if external:
                ext_ok, fresh = self._transfer_to_root(external, root, copy=False)
                positions = self._free_positions_near(fresh, *point) if (point and fresh) else {}
                if fresh and positions:
                    self._move_icons(fresh, None, positions=positions)
                elif fresh:
                    self.desktop_selection = set(fresh)
                    self.focus = ("file", fresh[0])
                    self._draw_desktop()
                else:
                    self._draw_desktop()
                if self.group:
                    self._refresh_panel()
            if ext_ok:
                clear_clipboard()
        else:
            _, fresh = self._transfer_to_root(paths, root, copy=True)
            if fresh:
                positions = self._free_positions_near(fresh, *point) if point else {}
                if positions:
                    self._move_icons(fresh, None, positions=positions)
                else:
                    self.desktop_selection = set(fresh)
                    self.focus = ("file", fresh[0])
                    self._draw_desktop()
            else:
                self._draw_desktop()
            if self.group:
                self._refresh_panel()
        self._schedule_close()

    def _move_to_group(self, paths, group_id, source=None):
        if not group_id or group_id == OVERFLOW or not self._get_group(group_id):
            return
        on_desktop = [p for p in paths if file_key(p) in self.entries]
        external = [p for p in paths if file_key(p) not in self.entries]
        if on_desktop:
            self._move_icons(on_desktop, group_id, source=source)
        if external:
            root = self._drop_root()
            if root:
                _, fresh = self._transfer_to_root(external, root, copy=False)
                if fresh:
                    self._move_icons(fresh, group_id)
                else:
                    self._draw_desktop()
                    if self.group:
                        self._refresh_panel()
        self._schedule_close()

    def _move_to_new_group(self, paths, x, y, source=None):
        on_desktop = [p for p in paths if file_key(p) in self.entries]
        external = [p for p in paths if file_key(p) not in self.entries]
        members = list(on_desktop)
        if external:
            root = self._drop_root()
            if root:
                _, fresh = self._transfer_to_root(external, root, copy=False)
                members.extend(fresh)
        members = tuple(dict.fromkeys(m for m in members if file_key(m) in self.entries))
        if not members:
            return
        cell = next((c for c in self.cells if c[:2] == ("file", members[0])), None)
        pos = list(cell[2:]) if cell else None
        if pos is None:
            positions = self._free_positions_near([members[0]], x, y)
            pos = positions.get(file_key(members[0])) or self._fit(x-self.cell_w//2, y-self.cell_h//2, x, y)
        if pos is None:
            return
        group = {"id": uuid.uuid4().hex, "name": "Nuevo grupo", "view": "grid", "pos": pos, "items": []}
        if self.group:
            self.close_panel(immediate=True)
        self._move_icons(members, group["id"], source=source, new_group=group)
        self.root.after_idle(self._edit_group, group["id"])

    def _move_to_desktop(self, paths, source=None):
        on_desktop = [p for p in paths if file_key(p) in self.entries]
        external = [p for p in paths if file_key(p) not in self.entries]
        if on_desktop:
            self._move_icons(on_desktop, None, source=source)
        if external:
            root = self._drop_root()
            if root:
                self._transfer_files(external, root, copy=False)

    def _move_to_folder_dialog(self, paths, copy=False):
        initial = self.folder or os.path.dirname(paths[0]) if paths else self._drop_root()
        was_open, self.menu_open = self.menu_open, True
        try:
            destination = filedialog.askdirectory(
                parent=self.root,
                title="Copiar a carpeta" if copy else "Mover a carpeta",
                initialdir=initial,
                mustexist=True,
            )
        finally:
            self.menu_open = was_open
        if destination:
            self._transfer_files(paths, destination, copy=copy)
        else:
            self._schedule_close()

    def _add_transfer_actions(self, menu, paths, x, y, source):
        if source == OVERFLOW:
            source = None
            menu.add_command("Copiar elementos\tCtrl+C", lambda: self._set_clipboard(paths, cut=False), icon="copy")
            move_menu = menu.add_section("Mover elementos a", icon="move")
        else:
            menu.add_command("Cortar", lambda: self._set_clipboard(paths, cut=True), icon="cut")
            menu.add_command("Copiar", lambda: self._set_clipboard(paths, cut=False), icon="copy")
            move_menu = menu.add_section("Mover a", icon="move")
            menu.arrange_as_buttons(3)

        move_menu.add_header("Grupos")
        targets = [g for g in self.groups if g["id"] != source]
        for g in targets:
            label = g.get("name") or "Grupo sin nombre"
            move_menu.add_command(label, lambda gid=g["id"]: self._move_to_group(paths, gid, source=source))
        move_menu.add_command("Nuevo grupo…", lambda: self._move_to_new_group(paths, x, y, source=source))
        if source or self.folder:
            move_menu.add_command("Escritorio", lambda: self._move_to_desktop(paths, source=source))
        move_menu.add_separator()
        move_menu.add_command("Elegir carpeta…", lambda: self._move_to_folder_dialog(paths, copy=False))
        move_menu.add_command("Copiar a carpeta…", lambda: self._move_to_folder_dialog(paths, copy=True))

    def _release(self, event, panel):
        if self.lasso:
            self._update_lasso(event)
            self._end_lasso()
            return
        if self.drag and self.drag[0] == "file":
            return
        self._hide_drag_preview()
        drag, self.drag = self.drag, None
        toggle, self.toggle_on_release = self.toggle_on_release, None
        pressed, self.press = self.press, None
        label_pressed, self.label_press = self.label_press, None
        collapse, self.collapse_on_release = self.collapse_on_release, False
        if drag:
            event.widget.configure(cursor="")
            if drag[0] == "panel_group":
                event.widget.grab_release()
                self._finish_panel_group_drag(drag[1], event.x_root, event.y_root)
                self._schedule_close()
                return
            old, self.drop_target = self.drop_target, None
            self._paint_tile(old)
            self._drop(drag, event.x_root, event.y_root)
            self._schedule_close()
        elif toggle:
            from_panel, item = toggle
            if from_panel and item[1] in self.items:
                self._select_index(self.items.index(item[1]), toggle=True)
            elif not from_panel:
                self._focus_tile(item, toggle=True)
        else:
            if label_pressed and not collapse:
                in_panel_press, target_info = label_pressed
                if in_panel_press:
                    if target_info[0] == "group" and not self.folder and self.group == target_info[1] and self._in_panel_title(event.x, event.y):
                        self._edit_group(self.group)
                        return
                    if target_info[0] == "file":
                        _, path, row = target_info
                        if 0 <= row < len(self.items) and self.items[row] == path and self._panel_item_available(path) and self._in_panel_label(row, event.x, event.y):
                            self._rename_path(path)
                            return
                else:
                    kind, key = target_info
                    if self._in_desktop_label(target_info, event.x_root, event.y_root):
                        self._cancel("hover_job")
                        if kind == "file" and file_key(key) in self.entries:
                            self._rename_path(key)
                            return
                        if kind == "group" and key != OVERFLOW:
                            self._edit_group(key)
                            return
            if collapse and pressed:
                path = pressed[0][1]
                if panel and path in self.items:
                    self._select_index(self.items.index(path))
                elif not panel:
                    self._focus_tile(("file", path))
            elif panel and pressed and 0 <= event.y < HEADER_HEIGHT and pressed[0][1] == self.group:
                control = self._panel_control_at(event.x, event.y)
                if pressed[0][0] == "view" and control == "view":
                    self._view_menu(event.x_root, event.y_root)
                elif pressed[0][0] == "settings" and control == "settings":
                    self._group_settings_menu(event.x_root, event.y_root)
                elif pressed[0][0] == "back" and not control:
                    self._go_back()
            elif pressed and pressed[0][0] == "group":
                self.open_panel(pressed[0][1], focus=True)

    def _drop_zone(self, x, y):
        hit_window = win32gui.WindowFromPoint((x, y))
        hwnd = win32gui.GetAncestor(hit_window, 2) if hit_window else 0
        if self.group and self.panel_hwnd and hwnd == self.panel_hwnd and win32gui.IsWindowVisible(self.panel_hwnd):
            return "panel"
        for key, item in self.group_backgrounds.items():
            if hwnd == item["hwnd"]:
                return "panel" if key == "__panel" else "desktop"
        for item in self.tile_overlays.values():
            if hwnd == item["hwnd"]:
                return "desktop"
        for (left, top, right, bottom), window, _ in self.surfaces + self.front_surfaces + self.selection_surfaces:
            if left <= x < right and top <= y < bottom:
                area = (left, top, right, bottom)
                hits = [self.hit_windows.get((area, front)) for front in (False, True)]
                if (hwnd == getattr(window, "_top_hwnd", 0) or any(hit and hwnd == getattr(hit, "_top_hwnd", 0) for hit in hits)
                        or (hwnd and win32gui.GetClassName(hwnd) in ("Progman", "WorkerW"))):
                    return "desktop"
        return None

    def _drop(self, drag, x, y, copy=False):
        zone = self._drop_zone(x, y)
        if not zone:
            return
        kind, key = drag
        cell = self._hit(x, y)
        in_panel = zone == "panel"
        if kind == "desktop":
            if not in_panel:
                self._move_selection(key, x, y)
            return
        if kind == "file":
            if in_panel:
                row = self._row_at(x-self.rows.winfo_rootx(), y-self.rows.winfo_rooty())
                path = self.items[row] if row >= 0 else None
            else:
                path = cell[1] if cell and cell[0] == "file" else None
            destination = folder_target(path) if path and path not in key else None
            destination = destination or (self.folder if in_panel else None)
            if destination:
                self.root.after_idle(self._folder_drop_menu, key, path or self.folder, destination, x, y, copy)
                return
        if kind == "system" and not in_panel:
            position = self._fit(x-self.cell_w//2, y-self.cell_h//2, x, y)
            if position and self._save(self.groups, {**self.positions, RECYCLE_BIN: position}):
                self._draw_desktop()
            return
        if kind == "file" and not in_panel and cell and cell[0] == "system":
            self.root.after_idle(self._delete_paths, key)
            return
        if in_panel and self.folder:
            return
        target = self.group if in_panel else (cell[1] if cell and cell[0] == "group" else None)
        if kind == "group" and key != OVERFLOW and not in_panel:
            pos = self._fit(x-self.cell_w//2, y-self.cell_h//2, x, y)
            groups = [{**group, "pos": pos} if group["id"] == key else group for group in self.groups]
            if self._save(groups, self.positions):
                self.close_panel(immediate=True)
                self._draw_desktop()
        elif kind == "file" and target != OVERFLOW:
            paths = key
            if any(file_key(path) not in self.entries for path in paths):
                return
            if not in_panel and cell and cell[0] == "file" and cell[1] not in paths:
                self._create_drop_group(paths, cell[1], x, y)
                return
            positions = {} if target else self._drop_positions(paths, x, y)
            if target or positions:
                self._move_icons(paths, target, positions)

    def _drop_positions(self, paths, x, y):
        anchor = self._fit(x-self.cell_w//2, y-self.cell_h//2, x, y)
        if not anchor:
            return {}
        left, top, right, bottom = next(area for area, _, _ in self.surfaces
                                        if area[0] <= x < area[2] and area[1] <= y < area[3])
        ax, ay = anchor
        selected = set(paths)
        origins = {p: (cx, cy) for kind, p, cx, cy in self.cells if kind == "file" and p in selected}
        if len(origins) == len(paths):
            xs, ys = zip(*origins.values())
            if max(xs)-min(xs)+self.cell_w <= right-left and max(ys)-min(ys)+self.cell_h <= bottom-top:
                dx = max(left-min(xs), min(ax-origins[paths[0]][0], right-self.cell_w-max(xs)))
                dy = max(top-min(ys), min(ay-origins[paths[0]][1], bottom-self.cell_h-max(ys)))
                return {file_key(p): [cx+dx, cy+dy] for p, (cx, cy) in origins.items()}
        slots = self._grid_slots((left, top, right, bottom))
        nearest = sorted(slots, key=lambda p: ((p[0]-ax)**2+(p[1]-ay)**2, p[1], p[0]))
        return {file_key(p): list(pos) for p, pos in zip(paths, nearest)}

    def _transfer_files(self, paths, destination, copy):
        was_open, self.menu_open = self.menu_open, True
        try:
            move_files(self._hwnd(self.root), paths, destination, copy=copy)
        except (OSError, ValueError, Win32Error, com_error) as exc:
            messagebox.showerror("Escritorio +", str(exc), parent=self.root)
        finally:
            self.menu_open = was_open
            if not copy:
                self.moved_members.update((file_key(p), time.monotonic()+120) for p in paths)
            self._read_desktop()
            self._draw_desktop()
            if self.group:
                self._refresh_panel()
            self._schedule_close()

    def _folder_drop_menu(self, paths, target_path, destination, x, y, preferred_copy=False):
        paths = tuple(paths)
        self._cancel("hover_job")
        self._cancel("leave_job")
        menu = DockMenu.for_desktop(self.panel if self.group and self.panel else self.root, self.config)
        choices = (True, False) if preferred_copy else (False, True)
        for copy in choices:
            menu.add_command("Copiar a esta carpeta" if copy else "Mover a esta carpeta",
                             lambda copy=copy: self._transfer_files(paths, destination, copy), icon="copy" if copy else "move")
        if (target_path and file_key(target_path) in self.entries
                and all(file_key(path) in self.entries for path in paths)):
            menu.add_separator()
            menu.add_command("Crear grupo", lambda: self._create_drop_group(paths, target_path, x, y), icon="add")
        menu.show(x, y)

    def _create_drop_group(self, paths, target_path, x, y):
        members = tuple(dict.fromkeys((target_path, *paths)))
        if len(members) < 2 or any(file_key(path) not in self.entries for path in members):
            return
        cell = next((cell for cell in self.cells if cell[:2] == ("file", target_path)), None)
        pos = list(cell[2:]) if cell else self._fit(x-self.cell_w//2, y-self.cell_h//2, x, y)
        if pos is None:
            return
        group = {"id": uuid.uuid4().hex, "name": "", "view": "grid", "pos": pos, "items": []}
        if self.group:
            self.close_panel(immediate=True)
        self._move_icons(members, group["id"], new_group=group)

    def _fit(self, x, y, px, py):
        area = next((area for area, _, _ in self.surfaces if area[0] <= px < area[2] and area[1] <= py < area[3]), None)
        if not area:
            return None
        left, top, right, bottom = area
        if self.config.get_widget(KEY, "align_to_grid", False):
            x = min(self._grid_columns(area), key=lambda column: abs(column-x))
            y = top+round((y-top)/self.step_y)*self.step_y
            return [x, max(top, min(y, top+max(0, (bottom-top-self.cell_h)//self.step_y)*self.step_y))]
        return [max(left, min(x, right-self.cell_w)), max(top, min(y, bottom-self.cell_h))]

    def _grid_columns(self, area):
        left, _, right, _ = area
        span = max(0, right-left-self.cell_w)
        count = 1+span//self.step_x
        columns = [left+round(index*span/(count-1)) for index in range(count)] if count > 1 else [left]
        if self.config.get_widget(KEY, "grid_origin", "left") == "right":
            if count == 1:
                return [left+span]
            columns.reverse()
        return columns

    def _grid_slots(self, area):
        left, top, right, bottom = area
        xs = self._grid_columns(area)
        return ((x, y) for x in xs for y in range(top, bottom-self.cell_h+1, self.step_y))

    def _refresh_desktop(self):
        if getattr(self, "rename_state", None):
            return "break"
        self.icon_generation += 1
        self.icons.clear()
        self._tile_stamp_cache.clear()
        self.missing_since.clear()
        self.recheck_desktop_at = 0.0
        self.z_order.clear()
        try:
            self.roots = desktop_roots()
        except Exception:
            pass
        self._read_desktop(initial=True)
        self._apply_pending_drop()
        if self.surfaces:
            areas = self._monitor_areas()
            if areas and areas != tuple(area for area, _, _ in self.surfaces):
                self.close_panel(immediate=True)
                self._build_surfaces(areas)
            else:
                self._draw_desktop()
        if self.group:
            self._refresh_panel()
        if self.surfaces and not self.menu_open:
            self._sync_z_order()
        return "break"

    def _set_desktop_option(self, key, value):
        if self._save(self.groups, self.positions, **{key: value}):
            self.z_order.clear()
            self._draw_desktop()
            if self.group:
                self._layout_panel()
            self._sync_z_order()

    def _compress(self, paths):
        if self.compress_result is not None:
            messagebox.showinfo("Comprimir", "Ya hay una compresión en curso.", parent=self.root)
            return
        destination = filedialog.asksaveasfilename(
            parent=self.root, title="Comprimir a ZIP", defaultextension=".zip",
            filetypes=[("Archivo ZIP", "*.zip")], initialdir=os.path.dirname(paths[0]),
            initialfile=(os.path.splitext(os.path.basename(paths[0]))[0] if len(paths) == 1 else "Archivos")+".zip",
        )
        if not destination:
            return
        if file_key(destination) in {file_key(path) for path in paths}:
            messagebox.showerror("Comprimir", "El destino coincide con un archivo seleccionado.", parent=self.root)
            return
        result = queue.SimpleQueue()
        self.compress_result = result

        def work():
            try:
                compress_files(paths, destination)
                result.put(None)
            except Exception as exc:
                result.put(str(exc))

        def receive():
            self.compress_job = None
            if result.empty():
                self.compress_job = self.root.after(100, receive)
                return
            self.compress_result = None
            error = result.get_nowait()
            if error:
                messagebox.showerror("Comprimir", error, parent=self.root)
            else:
                messagebox.showinfo("Comprimir", f"Archivo creado.\n{destination}", parent=self.root)

        threading.Thread(target=work, daemon=True).start()
        self.compress_job = self.root.after(100, receive)

    def _set_item_layer(self, tokens, layer):
        layers = dict(self.config.get_widget(KEY, "item_layers", {}))
        layers.update((token, layer) for token in tokens)
        self._set_desktop_option("item_layers", layers)

    def _change_icon(self, path, reset=False):
        icons = dict(self.config.get_widget(KEY, "custom_icons", {}))
        if reset:
            icons.pop(file_key(path), None)
        else:
            from icon_extractor import import_custom_icon

            selected = filedialog.askopenfilename(
                parent=self.root, title="Cambiar icono",
                filetypes=[("Iconos e imágenes", "*.ico;*.png;*.jpg;*.jpeg;*.bmp;*.dll;*.exe"), ("Todos", "*.*")],
            )
            if not selected:
                return
            image = import_custom_icon(selected)
            if not image:
                messagebox.showerror("Cambiar icono", "No se pudo leer un icono de ese archivo.", parent=self.root)
                return
            icons[file_key(path)] = {"icon": image, "id": file_identity(path)}
        if self._save(self.groups, self.positions, custom_icons=icons):
            self.icon_generation += 1
            self.icons.clear()
            self._draw_desktop()
            if self.group:
                self._draw_panel()

    def _delete_selected(self, panel):
        if not panel:
            groups = {key for kind, key in self.object_selection if kind == "group" and key != OVERFLOW}
            if groups and messagebox.askyesno("Eliminar grupos", f"¿Quieres deshacer los {len(groups)} grupos seleccionados?",
                                            parent=self.root):
                if self._save([g for g in self.groups if g["id"] not in groups], self.positions):
                    self.object_selection.difference_update(("group", key) for key in groups)
                    self.close_panel(immediate=True)
                    self._draw_desktop()
        anchor = self.items[self.selected_row] if panel and 0 <= self.selected_row < len(self.items) else None
        if not panel:
            anchor = next(iter(self.desktop_selection), None)
        paths = self._selected_paths(anchor, panel) if anchor else ()
        if paths and all(self._panel_item_available(p) if panel else file_key(p) in self.entries for p in paths):
            self._delete_paths(paths)
        return "break"

    def _delete_paths(self, paths):
        if not paths or self.drag:
            return
        label = os.path.basename(paths[0]) if len(paths) == 1 else f"{len(paths)} elementos"
        if not messagebox.askyesno("Eliminar", f"¿Quieres eliminar {label}?\nWindows usará la Papelera cuando esté disponible.",
                                   parent=self.root):
            return
        self._cancel("hover_job")
        self._cancel("leave_job")
        was_open, self.menu_open = self.menu_open, True
        try:
            delete_files(self._hwnd(self.root), paths)
        except (OSError, Win32Error, com_error) as exc:
            messagebox.showerror("Eliminar", str(exc), parent=self.root)
        finally:
            self.menu_open = was_open
            self.moved_members.update((file_key(p), time.monotonic()+120) for p in paths)
            self._read_desktop()
            self._draw_desktop()
            if self.group:
                self._refresh_panel()
            self._schedule_close()

    def _create_folder(self, folder=None):
        title = "Nueva carpeta"
        was_open, self.menu_open = self.menu_open, True
        try:
            destination = folder or self._drop_root()
            if not destination:
                messagebox.showerror(title, "El escritorio no está disponible.", parent=self.root)
                return
            name = title
            while True:
                name = simpledialog.askstring(title, "Nombre de la carpeta", initialvalue=name, parent=self.root)
                if name is None:
                    return
                try:
                    if not _valid_windows_name(name):
                        raise ValueError("Escribe un nombre de carpeta válido para Windows.")
                    os.mkdir(os.path.join(destination, name))
                except FileExistsError:
                    messagebox.showerror(title, "Ya existe un elemento con ese nombre.", parent=self.root)
                except ValueError as exc:
                    messagebox.showerror(title, str(exc), parent=self.root)
                except OSError as exc:
                    messagebox.showerror(title, str(exc), parent=self.root)
                    return
                else:
                    break
            if folder is None:
                self._read_desktop()
                self._draw_desktop()
            elif self.folder == folder:
                self._refresh_panel()
        finally:
            self.menu_open = was_open
            self._schedule_close()

    def _add_desktop_options(self, menu):
        if menu.items:
            menu.add_separator()
        menu.add_command("Nueva carpeta…", self._create_folder, icon="folder")
        menu.add_command("Actualizar escritorio\tF5", self._refresh_desktop, icon="refresh")
        menu.add_command("Alinear iconos a la cuadrícula",
                         lambda: self._set_desktop_option("align_to_grid", not self.config.get_widget(KEY, "align_to_grid", False)),
                         checked=bool(self.config.get_widget(KEY, "align_to_grid", False)), icon="icons")
        menu.add_command("Traer iconos al frente de los widgets",
                         lambda: self._set_desktop_option("icon_layer", "front"), icon="up")
        menu.add_command("Enviar iconos detrás de los widgets",
                         lambda: self._set_desktop_option("icon_layer", "back"), icon="down")
        menu.add_separator()
        menu.add_command("Cambiar fondo de escritorio…", self._open_wallpaper_settings, icon="picture")

    def _open_wallpaper_settings(self):
        import settings_server

        try:
            settings_server.open_settings_ui(self.config, tk_root=self.root, section="desktop_wallpaper")
        except Exception as exc:
            messagebox.showerror("Fondo de escritorio", str(exc), parent=self.root)

    def _selected_paths(self, anchor, panel):
        selection = self.panel_selection if panel else self.desktop_selection
        if anchor not in selection:
            return ()
        ordered = self.items if panel else (path for kind, path, _, _ in self.cells if kind == "file")
        return (anchor, *(path for path in ordered if path != anchor and path in selection))

    def _move_icons(self, paths, target, positions=None, source=None, new_group=None):
        moving = {file_key(path): self.entries.get(file_key(path), path) for path in paths}
        if target:
            destination = new_group or self._get_group(target)
            if not destination:
                return
            dest_counts = {}
            for item in destination["items"]:
                k = file_key(item["path"])
                dest_counts[k] = dest_counts.get(k, 0) + 1
            other_keys = {
                file_key(item["path"])
                for g in self.groups
                if g["id"] != target
                for item in g["items"]
            }
            for item in destination["items"]:
                k = file_key(item["path"])
                if k in moving and dest_counts.get(k, 0) == 1 and k not in other_keys and self._matches(item):
                    moving.pop(k, None)
        if not moving:
            return
        groups = []
        for group in (self.groups + [new_group] if new_group else self.groups):
            seen = set()
            items = []
            for item in group["items"]:
                k = file_key(item["path"])
                if k in moving or k in seen:
                    continue
                seen.add(k)
                items.append(item)
            if group["id"] == target:
                for key, path in moving.items():
                    if key not in seen:
                        seen.add(key)
                        item_id = self._identity_for(key) if key in self.entries else file_identity(path)
                        items.append({"path": path, "id": item_id})
            groups.append({**group, "items": items})
        updated_positions = {**self.positions, **(positions or {})}
        old_metrics = self.icon_metrics
        try:
            layout = self._desktop_layout(groups, updated_positions)
        except RuntimeError as exc:
            self._set_icon_metrics(*old_metrics)
            messagebox.showinfo("Escritorio +", str(exc), parent=self.root)
            return
        if self._save(groups, updated_positions):
            if new_group:
                self.focus = ("group", target)
                self.desktop_selection.clear()
            elif not target and positions:
                self.desktop_selection = set(paths)
                self.focus = ("file", paths[0])
            self._draw_desktop(layout)
            if self.group and not self.folder:
                self._refresh_panel()
        else:
            self._set_icon_metrics(*old_metrics)

    def _activate_at(self, event, panel):
        self.label_press = None
        count = len(self.panel_selection) if panel else len(self.desktop_selection)+len(self.object_selection)
        if event.state & CTRL_MASK or count > 1:
            self._press(event, panel)
            return "break"
        if panel:
            if event.y < HEADER_HEIGHT:
                if not self._panel_control_at(event.x, event.y) and not self.folder and self.group and self.group != OVERFLOW:
                    self._edit_group(self.group)
                return "break"
            row = self._row_at(event.x, event.y)
            if row >= 0 and self._panel_item_available(self.items[row]):
                self._open_item(self.items[row], browse=True)
        else:
            cell = self._hit(event.x_root, event.y_root)
            if cell and cell[0] in ("file", "system"):
                self._open_item(cell[1])

    def _open_item(self, path, browse=False):
        try:
            if path == RECYCLE_BIN:
                win32api.ShellExecute(0, "open", "shell:RecycleBinFolder", None, None, win32con.SW_SHOWNORMAL)
                return
            if browse and os.path.isdir(path):
                self.folder = path
                self.items = []
                self.panel_selection.clear()
                self.scroll = 0
                self.selected_row = -1
                self._refresh_panel()
            else:
                os.startfile(path)
        except OSError as exc:
            messagebox.showerror("Escritorio +", f"No se pudo abrir el elemento.\n{exc}", parent=self.root)

    def _go_back(self):
        if self.folder:
            parent = os.path.dirname(self.folder)
            self.folder = None if file_key(parent) in {file_key(root) for root in self.roots} else parent
            self.items = []
            self.panel_selection.clear()
            self.scroll = 0
            self.selected_row = -1
            self._refresh_panel()
        return "break"

    def _enter(self, event):
        if self.panel and event.widget == self.rows:
            if 0 <= self.selected_row < len(self.items):
                path = self.items[self.selected_row]
                if self._panel_item_available(path):
                    self._open_item(path, browse=True)
        elif self.focus:
            kind, key = self.focus
            if kind == "group":
                self.open_panel(key, focus=True)
            elif kind in ("file", "system"):
                self._open_item(key)

    def _escape(self, event):
        self._hide_drag_preview()
        if self.lasso:
            self._end_lasso(cancel=True)
            return "break"
        if self.drag and self.drag[0] == "file":
            return "break"
        if self.drag and self.drag[0] == "panel_group":
            self.press = self.drag = None
            event.widget.grab_release()
            event.widget.configure(cursor="")
            self.panel_bounds = None
            if self.group:
                self._layout_panel()
            return "break"
        self.press = self.drag = None
        self.collapse_on_release = False
        self.label_press = None
        if not self.panel or event.widget != self.rows:
            self._focus_tile(None)
        old, self.drop_target = self.drop_target, None
        self._paint_tile(old)
        event.widget.configure(cursor="")
        self.close_panel()

    def _set_view(self, group_id, **changes):
        group = self._get_group(group_id)
        if not group:
            return
        if group_id == OVERFLOW:
            options = {**self.config.get_widget(KEY, "overflow_view", {}), **changes}
            saved = self._save(self.groups, self.positions, overflow_view=options)
        else:
            groups = [{**item, **changes} if item["id"] == group_id else item for item in self.groups]
            saved = self._save(groups, self.positions)
        if saved and ("desktop_size" in changes or "background_color" in changes or "background_opacity" in changes):
            self._sync_appearance()
            self._draw_desktop()
        if saved and self.group == group_id:
            self.scroll = 0
            self._layout_panel()
            if self.selected_row >= 0:
                self._select_index(self.selected_row, keep=True)

    def _zoom(self, event):
        if event.delta:
            choices = sorted(set(ICON_SIZES) | {self.icon_size})
            step = 1 if event.delta > 0 else -1
            index = max(0, min(choices.index(self.icon_size)+step, len(choices)-1))
            if choices[index] != self.icon_size:
                changes = {"icon_size": choices[index]}
                if self.compact_list:
                    changes["view"] = "list"
                self._set_view(self.group, **changes)
        return "break"

    def _add_view_options(self, menu, group_id):
        group = self._get_group(group_id)
        view = group.get("view", "list")
        for value, label in (("grid", "Cuadrícula"), ("list", "Lista"), ("small_list", "Lista pequeña")):
            menu.add_command(label, lambda v=value: self._set_view(group_id, view=v), checked=view == value)
        menu.add_separator()
        if view != "small_list":
            menu.add_header("Tamaño de los iconos")
            size = group.get("icon_size")
            menu.add_command(f"Como en la dockbar ({self._dock_icon_size()} px)",
                             lambda: self._set_view(group_id, icon_size=None), checked=size not in ICON_SIZES)
            for value in ICON_SIZES:
                menu.add_command(f"{value} px", lambda v=value: self._set_view(group_id, icon_size=v), checked=size == value)
        menu.add_header("Tamaño del grupo desplegado")
        for value, label in (("small", "Pequeño"), ("medium", "Mediano"), ("large", "Grande")):
            menu.add_command(label, lambda v=value: self._set_view(group_id, panel_size=v),
                             checked=group.get("panel_size", "medium") == value)

    def _add_group_appearance_options(self, menu, group_id):
        group = self._get_group(group_id)
        background = menu.add_section("Fondo del grupo", icon="style")
        background.add_command("Usar fondo global",
                               lambda: self._set_view(group_id, background_color=None, background_opacity=None),
                               checked=group.get("background_color") is None and group.get("background_opacity") is None)
        background.add_command("Elegir color…", lambda: self._pick_group_color(group_id))
        background.add_header("Transparencia")
        _, opacity = self._group_style(group)
        for transparency in (0, 25, 50, 75, 100):
            value = 1-transparency/100
            background.add_command(f"{transparency} %", lambda v=value: self._set_view(group_id, background_opacity=v),
                                   checked=abs(opacity-value) < 0.01)
        sizes = menu.add_section("Tamaño del icono del grupo", icon="size")
        sizes.add_command("Como los demás iconos", lambda: self._set_view(group_id, desktop_size=None),
                          checked=group.get("desktop_size") not in ICON_SIZES)
        for value in ICON_SIZES:
            sizes.add_command(f"{value} px", lambda v=value: self._set_view(group_id, desktop_size=v),
                              checked=group.get("desktop_size") == value)

    def _view_menu(self, x, y):
        self._cancel("leave_job")
        self._hide_tooltip()
        menu = DockMenu.for_desktop(self.panel, self.config)
        self._add_view_options(menu, self.group)
        menu.show(x, y)
        self._schedule_close()

    def _group_settings_menu(self, x, y):
        if not self.group:
            return
        self._cancel("leave_job")
        self._hide_tooltip()
        menu = DockMenu.for_desktop(self.panel, self.config)
        self._add_view_options(menu.add_section("Vista del grupo", icon="icons"), self.group)
        self._add_group_appearance_options(menu, self.group)
        menu.show(x, y)
        self._schedule_close()

    def _pick_group_color(self, group_id):
        group = self._get_group(group_id)
        if not group:
            return
        self._cancel("leave_job")
        was_open, self.menu_open = self.menu_open, True
        try:
            _, color = colorchooser.askcolor(color=self._group_style(group)[0], parent=self.root, title="Color del grupo")
            if color:
                self._set_view(group_id, background_color=color)
        finally:
            self.menu_open = was_open
            self._schedule_close()

    def _rename_selected(self, panel):
        if (len(self.panel_selection) if panel else len(self.desktop_selection)+len(self.object_selection)) > 1:
            return "break"
        if panel:
            if 0 <= self.selected_row < len(self.items):
                path = self.items[self.selected_row]
                if self._panel_item_available(path):
                    self._rename_path(path)
            elif not self.folder and self.group and self.group != OVERFLOW:
                self._edit_group(self.group)
        elif self.focus:
            kind, key = self.focus
            if kind == "file":
                self._rename_path(key)
            elif kind == "group":
                self._edit_group(key)
        return "break"

    def _rename_path(self, path):
        self._start_rename("file", path)

    def _start_rename(self, kind, key):
        self._finish_rename(commit=True)
        self._hide_tooltip()
        self._end_lasso(cancel=True)
        self._cancel("leave_job")
        self._cancel("hover_job")
        self.rename_target = (kind, key)
        if kind == "group":
            group = self._get_group(key)
            if not group or key == OVERFLOW:
                self.rename_target = None
                return
            initial, suffix, identity = group["name"], "", None
            if self.group == key and self.panel and self.panel.state() != "withdrawn" and not self.closing:
                label = (self.rows, PAD, 10, max(20, self.panel_w-2*PAD-124), HEADER_HEIGHT-20, self.header_font)
            else:
                self.close_panel(immediate=True)
                self._draw_desktop()
                label = self.desktop_labels.get((kind, key))
        else:
            initial = self._display_name(key)
            hidden = not self.config.get_widget(KEY, "show_extensions", True) and not os.path.isdir(key)
            suffix = os.path.splitext(os.path.basename(key))[1] if hidden else ""
            identity = file_identity(key)
            label = self.panel_labels.get(key) if self.group and key in self.items else None
            label = label or self.desktop_labels.get((kind, key))
        if not label:
            self.rename_target = None
            return
        canvas, x, y, width, height, font = label
        window = self._window()
        text = tk.Text(window, font=font, wrap="char", undo=True, bd=0, padx=2, pady=2,
                       bg="#ffffff", fg="#162033", insertbackground="#162033",
                       selectbackground="#2866b0", selectforeground="white",
                       highlightthickness=1, highlightbackground="#70acff", highlightcolor="#70acff")
        text.pack(fill="both", expand=True)
        text.insert("1.0", initial)
        selected = len(initial) if suffix or kind == "group" or os.path.isdir(key) else len(os.path.splitext(initial)[0])
        text.tag_add("sel", "1.0", f"1.{selected}")
        text.mark_set("insert", f"1.{selected}")
        state = {"window": window, "text": text, "kind": kind, "key": key, "suffix": suffix,
                 "identity": identity, "busy": False, "width": width, "height": height, "error": None}
        self.rename_state = state
        text.bind("<Return>", lambda e: self._finish_rename())
        text.bind("<Escape>", lambda e: self._finish_rename(commit=False))
        text.bind("<Tab>", lambda e: self._finish_rename())
        text.bind("<Control-a>", lambda e: self._select_rename_text(text))
        text.bind("<FocusOut>", lambda e: self.root.after_idle(self._rename_blur, state))
        window.geometry(f"{width}x{height}")
        self._place(window, canvas.winfo_rootx()+int(x), canvas.winfo_rooty()+int(y), width, height)
        window.deiconify()
        window.update_idletasks()
        self._place(window, canvas.winfo_rootx()+int(x), canvas.winfo_rooty()+int(y), width, height)
        text.focus_force()
        self._sync_z_order()

    def _rename_blur(self, state):
        if self.rename_state is state and not state["busy"] and state["text"].focus_get() != state["text"]:
            self._finish_rename()

    @staticmethod
    def _select_rename_text(text):
        text.tag_add("sel", "1.0", "end-1c")
        return "break"

    def _finish_rename(self, commit=True, redraw=True):
        state = self.rename_state
        if state is None or state["busy"]:
            return "break"
        state["busy"] = True
        if commit:
            name = state["text"].get("1.0", "end-1c")
            try:
                if state["kind"] == "group":
                    name = " ".join(name.splitlines()).strip()
                    groups = [{**g, "name": name} if g["id"] == state["key"] else g for g in self.groups]
                    if not self._save(groups, self.positions):
                        raise OSError("No se pudo guardar el nombre.")
                else:
                    if not name:
                        raise ValueError("Escribe un nombre de archivo.")
                    self._apply_rename(state["key"], name+state["suffix"], state["identity"])
            except (OSError, ValueError) as exc:
                state["busy"] = False
                if state["error"] is None:
                    state["error"] = tk.Label(state["window"], bg="#fff0f0", fg="#a11f28", justify="left",
                                              wraplength=state["width"]-4, font=("Segoe UI", 8))
                    state["error"].pack(side="bottom", fill="x", before=state["text"])
                state["error"].configure(text=str(exc))
                state["window"].geometry(f'{state["width"]}x{state["height"]+60}')
                self.root.after_idle(state["text"].focus_set)
                return "break"
        self.rename_state = self.rename_target = None
        state["window"].destroy()
        self.z_order.clear()
        if redraw:
            self._draw_desktop()
            if self.group:
                self._refresh_panel()
            self._schedule_close()
        return "break"

    def _apply_rename(self, path, name, identity):
        old = os.path.basename(path)
        if name == old:
            return
        if not _valid_windows_name(name):
            raise ValueError("Escribe un nombre de archivo válido para Windows.")
        if identity and file_identity(path) != identity:
            raise ValueError("El elemento cambió mientras se editaba el nombre.")
        new = os.path.join(os.path.dirname(path), name)
        os.rename(path, new)
        old_key, new_key = file_key(path), file_key(new)
        options = {}
        for key in ("custom_icons", "item_layers"):
            values = dict(self.config.get_widget(KEY, key, {}))
            if old_key in values:
                values[new_key] = values.pop(old_key)
                options[key] = values
        groups = [{**g, "items": [
            {**item, "path": new} if file_key(item["path"]) == old_key and
            (not item.get("id") or item["id"] == identity) else item for item in g["items"]
        ]} for g in self.groups]
        positions = self.positions.copy()
        if old_key in positions:
            positions[new_key] = positions.pop(old_key)
        if groups != self.groups or positions != self.positions or options:
            self._save(groups, positions, **options)
        if self.focus == ("file", path):
            self.focus = ("file", new)
        for selection in (self.desktop_selection, self.panel_selection):
            if path in selection:
                selection.remove(path)
                selection.add(new)
        if path in self.items:
            self.items[self.items.index(path)] = new
        if old_key in self.entries:
            self._read_desktop()
            self._draw_desktop()
        if self.group:
            self._refresh_panel()

    def _keyboard_context(self, event, panel):
        if panel:
            if not 0 <= self.selected_row < len(self.items):
                return "break"
            self._select_index(self.selected_row, keep=True)
            row, col = divmod(self.selected_row, self.cols)
            x = PAD+col*self.col_w+self.col_w//2
            y = HEADER_HEIGHT+(row-self.scroll)*self.row_h+self.row_h//2
        else:
            cell = next((cell for cell in self.cells if cell[:2] == self.focus), None)
            if not cell:
                return "break"
            x, y = cell[2]+self.cell_w//2-event.widget.winfo_rootx(), cell[3]+self.cell_h//2-event.widget.winfo_rooty()
        event.x, event.y = x, y
        event.x_root, event.y_root = x+event.widget.winfo_rootx(), y+event.widget.winfo_rooty()
        event.state &= ~1
        self._context(event, panel)
        return "break"

    def _file_action(self, action, paths, parent):
        was_open, self.menu_open = self.menu_open, True
        try:
            owner = self._hwnd(parent)
            if action == "properties":
                show_item_properties(owner, paths)
            elif action == "empty_recycle_bin":
                empty_recycle_bin(owner)
                self._refresh_desktop()
            elif action == "open_with":
                open_with(owner, paths[0])
            elif action == "shortcut_location":
                open_shortcut_location(paths)
            elif action == "default_application":
                choose_default_application(owner)
        except (OSError, ValueError, Win32Error, com_error) as exc:
            messagebox.showerror("Escritorio +", str(exc), parent=parent)
        finally:
            self.menu_open = was_open
            self._schedule_close()

    def _context(self, event, panel):
        if panel and not self.group:
            return
        self._cancel("leave_job")
        self._cancel("hover_job")
        row = self._row_at(event.x, event.y) if panel else -1
        cell = self._hit(event.x_root, event.y_root) if not panel else None
        event.widget.focus_force()
        if row >= 0:
            self._select_index(row, keep=True)
            self._hide_tooltip()
        elif cell:
            self._focus_tile(cell[:2], keep=True)
        recycle_bin = cell and cell[:2] == ("system", RECYCLE_BIN)
        if recycle_bin and (event.state & 1):
            self.menu_open = True
            try:
                action = shell_menu(self._hwnd(event.widget.winfo_toplevel()), (RECYCLE_BIN,), event.x_root, event.y_root,
                                    extended=True)
                if action == "align":
                    self._set_desktop_option("align_to_grid", not self.config.get_widget(KEY, "align_to_grid", False))
                elif action == "refresh":
                    self._refresh_desktop()
                    return "break"
                elif action in ("front", "back"):
                    self._set_item_layer((file_key(RECYCLE_BIN),), action)
                self.icon_generation += 1
                self.icons.clear()
                self._draw_desktop()
                return "break"
            except (OSError, Win32Error, com_error) as exc:
                print(f"[DesktopGroups] Menú de la Papelera: {exc}")
            finally:
                self.menu_open = False
                self._schedule_close()
        if recycle_bin:
            parent = event.widget.winfo_toplevel()
            menu = DockMenu.for_desktop(parent, self.config)
            menu.add_command("Abrir", lambda: self._open_item(RECYCLE_BIN), icon="open")
            menu.add_command("Vaciar Papelera…", lambda: self._file_action("empty_recycle_bin", (RECYCLE_BIN,), parent),
                             danger=True, icon="delete")
            menu.add_command("Propiedades", lambda: self._file_action("properties", (RECYCLE_BIN,), parent), icon="info")
            menu.show(event.x_root, event.y_root)
            return "break"
        path = self.items[row] if row >= 0 else (cell[1] if cell and cell[0] == "file" else None)
        paths = self._selected_paths(path, panel) if path else ()
        available = bool(paths) and all(self._panel_item_available(p) if panel else file_key(p) in self.entries for p in paths)
        source = self.group if panel and not self.folder and self.group != OVERFLOW else None
        if available and (event.state & 1):
            self.menu_open = True
            try:
                action = shell_menu(self._hwnd(event.widget.winfo_toplevel()), paths, event.x_root, event.y_root,
                                    can_ungroup=bool(source),
                                    extended=bool(event.state & 1))
                if action == "rename":
                    self._rename_path(path)
                elif action == "ungroup":
                    self._move_icons(paths, None, source=source)
                elif action == "compress":
                    self._compress(paths)
                elif action == "align":
                    self._set_desktop_option("align_to_grid", not self.config.get_widget(KEY, "align_to_grid", False))
                elif action == "refresh":
                    self._refresh_desktop()
                elif action in ("front", "back"):
                    self._set_item_layer(tuple(file_key(p) for p in paths), action)
                elif action == "icon":
                    self._change_icon(path)
                elif action == "reset_icon":
                    self._change_icon(path, reset=True)
                elif action == "delete":
                    self._delete_paths(paths)
                elif action in ("properties", "open_with", "shortcut_location", "default_application"):
                    self._file_action(action, paths, event.widget.winfo_toplevel())
                elif action == "invoked" and self.folder:
                    self._refresh_panel()
                return
            except Exception as exc:
                print(f"[DesktopGroups] Menú de Windows: {exc}")
            finally:
                self.menu_open = False
                self._schedule_close()
        menu = DockMenu.for_desktop(event.widget.winfo_toplevel(), self.config)
        if path:
            if available:
                if len(paths) == 1:
                    menu.add_command("Abrir", lambda: self._open_item(path), icon="open")
                    if can_open_with(path):
                        menu.add_command("Abrir con…", lambda: self._file_action("open_with", paths, event.widget.winfo_toplevel()),
                                         icon="open")
                        menu.add_command("Elegir aplicación predeterminada…",
                                         lambda: self._file_action("default_application", paths, event.widget.winfo_toplevel()),
                                         icon="apps")
                    menu.add_separator()
                self._add_transfer_actions(menu, paths, event.x_root, event.y_root, source)
                if has_clipboard_files():
                    dest_folder = folder_target(path) if len(paths) == 1 else None
                    if dest_folder:
                        menu.add_command("Pegar\tCtrl+V", lambda d=dest_folder: self._paste_files("folder", d), icon="paste")
                    elif panel:
                        menu.add_command("Pegar\tCtrl+V", lambda: self._paste_at_context(True), icon="paste")
                    else:
                        menu.add_command("Pegar\tCtrl+V",
                                         lambda x=event.x_root, y=event.y_root: self._paste_files("desktop", drop_point=(x, y)), icon="paste")
                menu.add_separator()
                if len(paths) == 1:
                    menu.add_command("Renombrar\tF2", lambda: self._rename_path(path), icon="rename")
                    menu.add_command("Cambiar icono…", lambda: self._change_icon(path),
                                     accent=DockMenu.YELLOW, icon="picture")
                    menu.add_command("Restaurar icono o miniatura", lambda: self._change_icon(path, reset=True),
                                     accent=DockMenu.RED, icon="undo")
                menu.add_command("Mostrar en el Explorador", lambda: show_in_explorer(paths), icon="folder")
                if all(p.lower().endswith(".lnk") for p in paths):
                    menu.add_command("Abrir ubicación del archivo",
                                     lambda: self._file_action("shortcut_location", paths, event.widget.winfo_toplevel()),
                                     icon="folder")
                menu.add_command("Propiedades", lambda: self._file_action("properties", paths, event.widget.winfo_toplevel()),
                                 icon="info")
                menu.add_command("Comprimir a ZIP…", lambda: self._compress(paths), icon="archive")
            if source:
                menu.add_command("Sacar del grupo", lambda: self._move_icons(paths, None, source=source),
                                 accent=DockMenu.RED, icon="unpin")
            if available:
                menu.add_separator()
                menu.add_command("Eliminar…\tSupr", lambda: self._delete_paths(paths), danger=True,
                                 accent=DockMenu.RED, icon="delete")
        elif panel and self.folder:
            menu.add_command("Nueva carpeta…", lambda folder=self.folder: self._create_folder(folder), icon="folder")
            if has_clipboard_files():
                menu.add_command("Pegar\tCtrl+V", lambda folder=self.folder: self._paste_files("folder", folder),
                                 icon="paste")
                menu.add_separator()
        else:
            group_id = cell[1] if cell and cell[0] == "group" else (self.group if panel else None)
            if group_id:
                group = self._get_group(group_id)
                members = tuple(item["path"] for item in group["items"] if self._matches(item)) if group else ()
                if has_clipboard_files() and group_id != OVERFLOW:
                    menu.add_command("Pegar\tCtrl+V", lambda gid=group_id: self._paste_files("group", gid), icon="paste")
                if members:
                    self._add_transfer_actions(menu, members, event.x_root, event.y_root, group_id)
                if (has_clipboard_files() and group_id != OVERFLOW) or members:
                    menu.add_separator()
                expanded = self.expanded_group == group_id
                menu.add_command("Contraer grupo" if expanded else "Expandir grupo",
                                 (lambda: self.close_panel()) if expanded else (lambda: self.open_panel(group_id, focus=True)),
                                 icon="up" if expanded else "down")
                self._add_view_options(menu.add_section("Vista del grupo", icon="icons"), group_id)
                self._add_group_appearance_options(menu, group_id)
                if panel and len(self.groups) > 1:
                    switch_menu = menu.add_section("Cambiar a grupo", icon="folder")
                    for g in self.groups:
                        switch_menu.add_command(
                            g.get("name") or "Grupo sin nombre",
                            lambda gid=g["id"]: self.open_panel(gid, focus=True),
                            checked=(g["id"] == group_id),
                        )
            elif has_clipboard_files():
                menu.add_command("Pegar\tCtrl+V",
                                 lambda x=event.x_root, y=event.y_root: self._paste_files("desktop", drop_point=(x, y)), icon="paste")
                menu.add_separator()
            if group_id and group_id != OVERFLOW:
                menu.add_command("Renombrar", lambda: self._edit_group(group_id), icon="rename")
                menu.add_command("Cambiar icono…", lambda: self._change_icon("group:"+group_id),
                                 accent=DockMenu.YELLOW, icon="picture")
                menu.add_command("Restaurar icono del grupo", lambda: self._change_icon("group:"+group_id, reset=True),
                                 accent=DockMenu.RED, icon="undo")
                menu.add_command("Eliminar grupo", lambda: self._edit_group(group_id, remove=True),
                                 accent=DockMenu.RED, icon="delete")
                if members:
                    menu.add_command("Comprimir a ZIP…", lambda: self._compress(members), icon="archive")
        if not panel and not cell:
            self._add_desktop_options(menu)
        if menu.items:
            menu.show(event.x_root, event.y_root)

    def close(self):
        self._hide_drag_preview()
        self._cancel("external_drag_job")
        self.external_drag = None
        self.external_drop_highlight = None
        self.need_schedule_close = False
        self.pending_drop = None
        self.missing_since.clear()
        self.recheck_desktop_at = 0.0
        self._finish_rename(commit=False, redraw=False)
        self._end_lasso(cancel=True)
        for key in tuple(self.group_backgrounds):
            self._remove_group_background(key)
        self._clear_tile_overlays()
        self._cancel("compress_job")
        if self.recovery:
            recovery, self.recovery = self.recovery, None
            recovery.close()
        self._hide_tooltip()
        self.close_panel(immediate=True)
        if self.tooltip_hwnd:
            release_layered_surface(self.tooltip_hwnd)
            win32gui.DestroyWindow(self.tooltip_hwnd)
            self.tooltip_hwnd = 0
        self._cancel("icon_job")
        if self.icon_work:
            self.icon_work.put(None)
            self.icon_work = self.icon_results = None
            self.icon_pending = False
        for watch in self.watches:
            win32file.FindCloseChangeNotification(watch)
        self.watches.clear()
        if self.panel:
            self.panel.destroy()
            self.panel = None
        self.panel_hwnd = 0
        self.rows_hwnd = 0
        self._clear_hit_windows()
        for _, window, _ in self.surfaces + self.front_surfaces + self.selection_surfaces:
            window.destroy()
        self.surfaces.clear()
        self.front_surfaces.clear()
        self.selection_surfaces.clear()
        self.cells.clear()
        self.tiles.clear()
        self.row_tiles.clear()
        self.icons.clear()
        self.icon_requests.clear()
        self.icon_images.clear()
        self.desktop_icon_slots.clear()
        self.desktop = 0
