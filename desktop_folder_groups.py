import os
import queue
import subprocess
import sys
import threading
import time
import tkinter as tk
import uuid
from collections import OrderedDict
from pathlib import Path
from tkinter import colorchooser, filedialog, font as tkfont, messagebox, ttk

import win32api
import win32con
import win32file
import win32gui
import win32process
import win32event
from PIL import Image, ImageColor, ImageDraw, ImageTk
from pywintypes import com_error, error as Win32Error

from desktop_group_recovery import desktop_icon_window, restore_icons
from desktop_group_shell import (
    RECYCLE_BIN, can_open_with, choose_default_application, compress_files, delete_files, desktop_roots, drag_files,
    file_identity, file_key, folder_target, icon_bitmap, move_files, open_shortcut_location,
    open_with, scan_folder, shell_menu, show_in_explorer, show_item_properties,
)
from window_utils import (find_lowest_app_above_desktop, get_hidden_owner_hwnd, is_hwnd_behind,
                          release_layered_surface, set_tool_window, update_layered_pil, update_layered_pos_alpha)


KEY = "desktop_groups"
OVERFLOW = "desktop-overflow"
TRANSPARENT = "#010203"
BACKGROUND = "#172033"
FOREGROUND = "#eff5ff"
HEADER_HEIGHT = 44
PAD = 10
ICON_SIZES = (24, 32, 48, 64, 96)
CTRL_MASK = 0x0004


def _rounded(canvas, x, y, right, bottom, radius, **options):
    return canvas.create_polygon(
        x+radius, y, right-radius, y, right, y, right, y+radius, right, bottom-radius,
        right, bottom, right-radius, bottom, x+radius, bottom, x, bottom, x, bottom-radius,
        x, y+radius, x, y, smooth=True, splinesteps=8, **options,
    )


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
        if self.process.poll() is not None or (not self.ready and time.monotonic() - self.started > 4):
            raise RuntimeError("No se pudo iniciar la recuperación de los iconos del escritorio.")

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
        self.available = set()
        self.folder_watch = None
        self.moved_members = {}
        self.watched_folder = None
        self.panel_bounds = None
        self.status = None
        self.label_font = tkfont.Font(root=root, family="Segoe UI", size=9)
        self.desktop_font = tkfont.Font(root=root, family="Segoe UI", size=9)
        self.appearance = None
        self.icon_metrics = None
        self._sync_appearance()
        self.scroll = 0
        self.hover_job = self.leave_job = self.animate_job = self.load_job = None
        self.drag = self.press = self.focus = None
        self.drop_target = None
        self.menu_open = False
        self.next_rebuild = 0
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
        font_size = bounded("label_font_size", 9, 7, 16)
        gap = bounded("label_gap", 5, 2, 16)
        background = self.config.get_widget(KEY, "show_icon_background", False)
        grid = (bounded("grid_width", 96, 64, 240), bounded("grid_height", 82, 64, 240),
                bounded("spacing_x", 0, 0, 96), bounded("spacing_y", 0, 0, 96))
        group_size = max((g.get("desktop_size") if g.get("desktop_size") in ICON_SIZES else size
                          for g in self.groups+[self.config.get_widget(KEY, "overflow_view", {})]), default=size)
        appearance = (size, font_size, gap, background, grid, group_size)
        if appearance == self.appearance:
            return False
        self.appearance = appearance
        self.tile_background = background
        self.grid_width, self.grid_height, self.spacing_x, self.spacing_y = grid
        self.max_group_size = group_size
        self.icon_metrics = None
        self._set_icon_metrics(size, font_size, gap)
        return True

    def _set_icon_metrics(self, size, font_size, gap):
        if self.icon_metrics == (size, font_size, gap):
            return
        self.icon_metrics = size, font_size, gap
        self.desktop_font.configure(size=font_size)
        self.desktop_size, self.label_gap = size, gap
        largest = max(size, self.max_group_size)
        self.cell_w = max(self.grid_width, self.desktop_font.measure("Escritorio") + 20, largest + 16)
        self.cell_h = max(self.grid_height, 8 + largest + gap + 2*self.desktop_font.metrics("linespace") + 8)
        self.step_x, self.step_y = self.cell_w+self.spacing_x, self.cell_h+self.spacing_y

    def show(self):
        self.desktop = desktop_icon_window()
        if not self.desktop:
            self.next_rebuild = time.monotonic() + 1
            return
        self.roots = desktop_roots()
        for path in self.roots:
            try:
                self.watches.append(win32file.FindFirstChangeNotification(path, False, 0x001F))
            except (OSError, Win32Error):
                pass
        self._read_desktop()
        self._build_surfaces(self._monitor_areas())
        self.root.update_idletasks()
        self.recovery = IconRecovery(self._hwnd(self.root))

    @staticmethod
    def _monitor_areas():
        return tuple(tuple(win32api.GetMonitorInfo(handle)["Work"])
                     for handle, _, _ in win32api.EnumDisplayMonitors())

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
        window.bind("<Map>", lambda event: self._mapped(window) if event.widget == window else None)
        window.bind("<FocusIn>", lambda event: self._sync_z_order() if event.widget == window else None)
        window.update_idletasks()
        set_tool_window(window, owner_group=KEY)
        return window

    def _mapped(self, window):
        set_tool_window(window, owner_group=KEY)
        self.z_order.clear()
        self._sync_z_order()

    def _build_surfaces(self, areas):
        self._finish_rename(commit=False, redraw=False)
        for key in tuple(self.group_backgrounds):
            self._remove_group_background(key)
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
        if self.tile_background:
            self._clear_hit_windows()
            return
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

    def _read_desktop(self):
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

        missing = {item["id"] for group in self.groups for item in group["items"]
                   if item.get("id") and not self._matches(item)}
        candidates = {}
        if missing:
            for entry in entries.values():
                identity = self._identity_for(file_key(entry))
                if identity in missing:
                    candidates.setdefault(identity, []).append(entry)
        if missing or self.moved_members:
            now = time.monotonic()
            self.moved_members = {key: expiry for key, expiry in self.moved_members.items() if expiry > now}
            departed = {key for key in self.moved_members if key not in entries and file_key(os.path.dirname(key)) in scanned}
            updated = []
            for group in self.groups:
                items = []
                for item in group["items"]:
                    matches = candidates.get(item.get("id"), ())
                    if len(matches) == 1 and not self._matches(item):
                        items.append({**item, "path": matches[0]})
                    elif file_key(item["path"]) not in departed:
                        items.append(item)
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
        return path in self.available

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
        if hwnd != self.desktop or (not self.recovery and now >= self.next_rebuild):
            self.close()
            self.show()
        if not self.recovery:
            return
        self.recovery.update()
        if self.drag or self.lasso or self.rename_state or self.animate_job:
            self._sync_z_order()
            return
        appearance_changed = self._sync_appearance()
        options = (self.config.get_widget(KEY, "align_to_grid", False),
                   self.config.get_widget(KEY, "icon_layer", "back"),
                   self.config.get_widget(KEY, "item_layers", {}),
                   self.config.get_widget(KEY, "grid_origin", "left"),
                   self.config.get_widget(KEY, "show_recycle_bin", True),
                   self.config.get_widget(KEY, "show_extensions", True),
                   self.config.get_widget(KEY, "group_background_color", "#263953"),
                   self.config.get_widget(KEY, "group_background_opacity", 1.0))
        options_changed = options != self.desktop_options
        self.desktop_options = options
        areas = self._monitor_areas()
        if areas != tuple(area for area, _, _ in self.surfaces):
            self.close_panel(immediate=True)
            self._build_surfaces(areas)
        changed = False
        for watch in self.watches:
            if win32event.WaitForSingleObject(watch, 0) == win32event.WAIT_OBJECT_0:
                win32file.FindNextChangeNotification(watch)
                changed = True
        if changed:
            self.icon_generation += 1
            self.icons.clear()
            self._read_desktop()
        if changed or appearance_changed or options_changed:
            self._draw_desktop()
            if self.group and not self.folder:
                self._refresh_panel()
            elif self.group and appearance_changed:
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
            layers[item["hwnd"]] = item["layer"]
        if self.panel and self.panel.state() != "withdrawn":
            layers[self._hwnd(self.panel)] = 5
        if self.rename_state:
            layers[self._hwnd(self.rename_state["window"])] = 6
        lowest, desktop = find_lowest_app_above_desktop(exclude_hwnds=set(layers) | self.excluded)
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
                if anchor and not win32gui.IsWindow(anchor):
                    self.z_order.pop(hwnd, None)
                    continue
                topmost = win32gui.GetWindowLong(hwnd, win32con.GWL_EXSTYLE) & win32con.WS_EX_TOPMOST
                misplaced = bool(anchor and is_hwnd_behind(anchor, hwnd))
                if self.z_order.get(hwnd) == anchor and not topmost and not misplaced and not (desktop and is_hwnd_behind(hwnd, desktop)):
                    anchor = hwnd
                    continue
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

    def _draw_icon(self, canvas, path, size, x, y, slots, images, tags=()):
        override = self.config.get_widget(KEY, "custom_icons", {}).get(file_key(path), {})
        custom = override.get("icon") if override and (
            not override.get("id") or override["id"] == file_identity(path)) else None
        key = (path, size, custom, True, self.icon_generation)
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
        self.group_bounds.clear()
        rectangles = {}
        backgrounds = set()
        for source, key, label, pos in placed:
            x, y = pos
            token = file_key(key) if source in ("file", "system") else "group:"+key
            front = self.config.get_widget(KEY, "item_layers", {}).get(
                token, self.config.get_widget(KEY, "icon_layer", "back")) == "front"
            area, _, canvas = next(surface for surface in (self.front_surfaces if front else self.surfaces)
                                   if surface[0][0] <= x < surface[0][2] and surface[0][1] <= y < surface[0][3])
            dx, dy = x-area[0], y-area[1]
            if not self.tile_background:
                rectangles.setdefault((area, front), []).append((dx+3, dy+2, dx+self.cell_w-3, dy+self.cell_h-2))
            self.cells.append((source, key, x, y))
            tags = ("group-"+key,) if source == "group" else ()
            tile = _rounded(canvas, dx+4, dy+3, dx+self.cell_w-4, dy+self.cell_h-4, 10, width=1,
                            fill="", outline="", tags=tags)
            self.tiles[(source, key)] = canvas, tile
            self._paint_tile((source, key))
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
            elif self.config.get_widget(KEY, "custom_icons", {}).get(file_key("group:"+key)):
                self._draw_icon(canvas, "group:"+key, size, cx, cy, self.desktop_icon_slots, self.icon_images, tags=tags)
            else:
                group = self._get_group(key)
                preview = [item["path"] for item in group["items"][:4] if self._matches(item)] if group else []
                if preview:
                    padding = max(3, size//8)
                    miniature = max(8, (size-2*padding-2)//2)
                    offset = (miniature+2)//2
                    for i, path in enumerate(preview):
                        self._draw_icon(canvas, path, miniature, cx-offset+(i%2)*(miniature+2), cy-offset+(i//2)*(miniature+2),
                                        self.desktop_icon_slots, self.icon_images, tags=tags)
                else:
                    canvas.create_text(cx, cy, text="\uE8B7", fill="#a3ccff", font=("Segoe MDL2 Assets", -int(size*.68)), tags=tags)
            y_label = dy+8+size+self.label_gap
            self.desktop_labels[(source, key)] = (canvas, cx-(self.cell_w-12)//2, y_label,
                                                 self.cell_w-12, 2*self.desktop_font.metrics("linespace")+6, self.desktop_font)
            if label:
                caption = self._caption(label, self.cell_w-14, 2, font=self.desktop_font)
                options = dict(text=caption, anchor="n", justify="center", font=self.desktop_font, tags=tags)
                if not self.tile_background:
                    canvas.create_text(cx+1, y_label+1, fill="#15191f", **options)
                canvas.create_text(cx, y_label, fill=FOREGROUND, **options)
            if source == "group" and key == self.expanded_group:
                canvas.itemconfigure(tags[0], state="hidden")
        self._sync_hit_windows(rectangles)
        for key in tuple(self.group_backgrounds):
            if key != "__panel" and key not in backgrounds:
                self._remove_group_background(key)
        self._sync_z_order()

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
    def _group_background_image(width, height, color, opacity):
        scale = 3
        image = Image.new("RGBA", (width*scale, height*scale))
        alpha = round(opacity*255)
        rgb = ImageColor.getrgb(color)
        radius = min(16, max(8, min(width, height)//3))
        ImageDraw.Draw(image).rounded_rectangle(
            (0, 0, width*scale-1, height*scale-1), radius=radius*scale,
            fill=(*rgb, alpha), outline=(*rgb, alpha), width=scale,
        )
        return image.resize((width, height), Image.Resampling.LANCZOS)

    def _update_group_background(self, key, group, x, y, width, height, layer):
        color, opacity = self._group_style(group)
        signature = (int(x), int(y), width, height, color, opacity)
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
            image = self._group_background_image(width, height, color, opacity)
            if not update_layered_pil(item["hwnd"], int(x), int(y), image):
                raise OSError("No se pudo dibujar el fondo del grupo.")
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

    def _paint_tile(self, key):
        if key in self.tiles:
            fill, edge = (BACKGROUND, "#354459") if self.tile_background else ("", "")
            if key == self.drop_target:
                fill, edge = "#284b43", "#88ddbf"
            elif key == self.focus or key in self.object_selection or (key[0] == "file" and key[1] in self.desktop_selection):
                fill, edge = "#294568", "#8cbfff"
            if key[0] == "group":
                fill = ""
            canvas, tile = self.tiles[key]
            canvas.itemconfigure(tile, fill=fill, outline=edge)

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
        canvas.bind("<Delete>", lambda e: self._delete_selected(panel))
        canvas.bind("<Alt-Delete>", lambda e: self._delete_selected(panel))
        if not panel:
            for key, dx, dy in (("Left", -1, 0), ("Right", 1, 0), ("Up", 0, -1), ("Down", 0, 1)):
                canvas.bind(f"<{key}>", lambda e, dx=dx, dy=dy: self._next_tile(dx, dy))
        for binding in ("<Shift-F10>", "<KeyPress-Menu>"):
            canvas.bind(binding, lambda e: self._keyboard_context(e, panel))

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
            canvas, _ = self.tiles[target[:2]]
            canvas.focus_set()
        return "break"

    def _on_leave(self, _event):
        old, self.hovered_row = self.hovered_row, -1
        self._paint_row(old)
        self._cancel("hover_job")
        self._schedule_close()

    def _cancel(self, name):
        job = getattr(self, name)
        if job:
            self.root.after_cancel(job)
            setattr(self, name, None)

    def _motion(self, event):
        if self.menu_open or self.drag or self.lasso or self.rename_state:
            return
        cell = self._hit(event.x_root, event.y_root)
        if cell and cell[0] == "group":
            self._cancel("leave_job")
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
        if not self.leave_job and self.group and not self.closing and not self.drag and not self.lasso and not self.rename_state and not self.menu_open:
            self.leave_job = self.root.after(360, self._close_if_outside)

    def _close_if_outside(self):
        self.leave_job = None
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
        changed = self.group != group_id or self.panel.state() == "withdrawn"
        self.group = group_id
        if changed:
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
            self.available = {item["path"] for item in group["items"] if self._matches(item)}
            display([item["path"] for item in group["items"]])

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
        self.row_h = self.icon_size + 2*line + 16 if self.grid else max(line, self.icon_size)+(6 if self.compact_list else 12)
        tile_w = max(104, self.icon_size+34)
        gutter = 16
        columns, rows, list_width = {"small": (2, 2, 280), "large": (6, 5, 460)}.get(
            group.get("panel_size"), (4, 3, 356))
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

    def _draw_panel(self):
        if not self.group or not self.panel:
            return
        self.rows.delete("all")
        self.row_tiles.clear()
        self.panel_images.clear()
        self.panel_icon_slots.clear()
        self.panel_labels.clear()
        group = self._get_group(self.group)
        if not group:
            return
        color, opacity = self._group_style(group)
        rgb = ImageColor.getrgb(color)
        self.panel_light = opacity >= 0.5 and sum(c*w for c, w in zip(rgb, (0.2126, 0.7152, 0.0722))) > 160
        foreground = "#172033" if self.panel_light else FOREGROUND
        title = "‹   " + os.path.basename(self.folder) if self.folder else group["name"]
        self.rows.create_text(15, HEADER_HEIGHT//2, anchor="w", text=self._caption(title, self.panel_w-114),
                              fill=foreground, font=("Segoe UI", 10, "bold"))
        _rounded(self.rows, self.panel_w-78, 8, self.panel_w-10, HEADER_HEIGHT-8, 8,
                 fill="#253751", outline="#415877")
        self.rows.create_text(self.panel_w-44, HEADER_HEIGHT//2, text="Vista  ▾", fill=FOREGROUND, font=self.label_font)
        self.rows.create_line(PAD, HEADER_HEIGHT-2, self.panel_w-PAD, HEADER_HEIGHT-2, fill="#334563")
        if not self.items:
            text = self.status or ("Carpeta vacía" if self.folder else "Arrastra aquí iconos del escritorio")
            self.rows.create_text(self.panel_w//2, HEADER_HEIGHT+28, text=text,
                                  fill=foreground if self.panel_light else "#aab9d0", font=self.label_font)
        first = self.scroll*self.cols
        for index, path in enumerate(self.items[first:first+self.visible_rows*self.cols], first):
            row, col = divmod(index-first, self.cols)
            x, y = PAD+col*self.col_w, HEADER_HEIGHT+row*self.row_h
            self.row_tiles[index] = _rounded(self.rows, x+2, y+2, x+self.col_w-2, y+self.row_h-2, 8,
                                             width=1, fill=BACKGROUND, outline=BACKGROUND)
            self._paint_row(index)
            available = self._panel_item_available(path)
            cx = x+self.col_w//2 if self.grid else x+9+self.icon_size//2
            cy = y+8+self.icon_size//2 if self.grid else y+self.row_h//2
            if available:
                self._draw_icon(self.rows, path, self.icon_size, cx, cy, self.panel_icon_slots, self.panel_images)
            label = self._display_name(path)
            if not available:
                self.rows.create_text(cx, cy, text="—", fill="#91a3b8", font=self.label_font)
                label = "No disponible · " + label
            label_x = cx if self.grid else x+self.icon_size+19
            label_y = y+self.icon_size+10 if self.grid else cy
            width = self.col_w-12 if self.grid else self.col_w-self.icon_size-26
            self.panel_labels[path] = (self.rows, label_x-width//2 if self.grid else label_x,
                                      label_y if self.grid else label_y-self.label_font.metrics("linespace")//2,
                                      width, (2 if self.grid else 1)*self.label_font.metrics("linespace")+6, self.label_font)
            self.rows.create_text(label_x, label_y, anchor="n" if self.grid else "w",
                                  text=self._caption(label, width, 2 if self.grid else 1),
                                  justify="center" if self.grid else "left", font=self.label_font,
                                  fill=foreground if available else ("#5b6572" if self.panel_light else "#99a8b9"))
        if self.total_rows:
            self.scrollbar.set(self.scroll/self.total_rows, min(1, (self.scroll+self.visible_rows)/self.total_rows))

    def _paint_row(self, index):
        if index not in self.row_tiles:
            return
        fill, edge = "", ""
        if 0 <= index < len(self.items) and self.items[index] in self.panel_selection:
            fill, edge = ("#c7dcf8", "#709ddb") if self.panel_light else ("#294568", "#7eaee3")
        elif index == self.hovered_row:
            fill, edge = ("#e1eaf8", "#8aadd4") if self.panel_light else ("#223148", "#35475e")
        self.rows.itemconfigure(self.row_tiles[index], fill=fill, outline=edge)

    def _panel_motion(self, event):
        if self.closing and self.revive_on_hover:
            self.closing = False
            self._animate(1.0)
        self._cancel("leave_job")
        index = self._row_at(event.x, event.y)
        if index != self.hovered_row:
            old, self.hovered_row = self.hovered_row, index
            self._paint_row(old)
            self._paint_row(index)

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

    def _row_at(self, x, y):
        if not (PAD <= x < PAD+self.cols*self.col_w and HEADER_HEIGHT <= y < HEADER_HEIGHT+self.visible_rows*self.row_h):
            return -1
        index = (self.scroll+(y-HEADER_HEIGHT)//self.row_h)*self.cols+(x-PAD)//self.col_w
        return index if index < len(self.items) else -1

    def _press(self, event, panel):
        self.collapse_on_release = False
        self.toggle_on_release = None
        if panel and not self.group:
            return
        event.widget.focus_set()
        toggle = bool(event.state & CTRL_MASK)
        if panel:
            if event.y < HEADER_HEIGHT:
                control = "view" if event.x >= self.panel_w-80 else "back" if self.folder else None
                self.press = ((control, self.group), event.x_root, event.y_root) if control else None
                return
            row = self._row_at(event.x, event.y)
            path = self.items[row] if row >= 0 else None
            deferred = toggle and path in self.panel_selection
            if deferred:
                self.toggle_on_release = (True, ("file", path))
            if path or not toggle:
                self._select_index(row, toggle=toggle and not deferred, keep=True)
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
            selection = self.desktop_selection
            if item and item[0] == "file" and item[1] not in selection:
                item = None
        count = len(selection) + (len(self.object_selection) if not panel else 0)
        self.collapse_on_release = bool(item and item[0] == "file" and not toggle and count > 1)
        self.press = (item, event.x_root, event.y_root) if item else None

    def _start_lasso(self, event):
        self.close_panel(immediate=True)
        self.press = self.drag = None
        self.toggle_on_release = None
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

    def _drag_motion(self, event):
        if self.lasso:
            self._update_lasso(event)
            return
        if not self.press or self.drag:
            return
        item, x, y = self.press
        if item[0] not in ("file", "group", "system") or abs(event.x_root-x)+abs(event.y_root-y) < 9:
            return
        self._cancel("hover_job")
        self._cancel("leave_job")
        self.toggle_on_release = None
        if self.object_selection and len(self.object_selection)+len(self.desktop_selection) > 1:
            selected = {("file", path) for path in self.desktop_selection} | self.object_selection
            self.drag = ("desktop", tuple(cell[:2] for cell in self.cells if cell[:2] in selected))
            event.widget.configure(cursor="fleur")
            return
        if item[0] in ("group", "system"):
            self.drag = item
            event.widget.configure(cursor="fleur")
            return
        panel = self.panel is not None and event.widget == self.rows
        paths = self._selected_paths(item[1], panel)
        if not paths or (panel and any(not self._panel_item_available(p) for p in paths)):
            return
        self.drag = ("file", paths)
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
            point, moved = drag_files(paths, over_widget)
            recycle_drop = point and (self._hit(*point) or (None,))[0] == "system"
            destination = destination_at(*point, self._drop_zone(*point), self._hit(*point)) if point else None
            if point and (not from_folder or recycle_drop or destination) and self.surfaces:
                self._drop(self.drag, *point, copy=copy)
            elif moved and panel and not from_folder and self.group != OVERFLOW:
                expiry = time.monotonic() + 120
                self.moved_members.update((file_key(path), expiry) for path in paths)
                self._read_desktop()
                self._draw_desktop()
                self._refresh_panel()
        except (OSError, Win32Error, com_error) as exc:
            messagebox.showerror("Arrastrar archivos", f"Windows no pudo entregar la selección.\n{exc}", parent=self.root)
        finally:
            self.drag = None
            self._highlight_drop(None)
            self._schedule_close()

    def _highlight_drop(self, target):
        if target != self.drop_target:
            old, self.drop_target = self.drop_target, target
            self._paint_tile(old)
            self._paint_tile(target)
            self.root.update_idletasks()

    def _release(self, event, panel):
        if self.lasso:
            self._update_lasso(event)
            self._end_lasso()
            return
        if self.drag and self.drag[0] == "file":
            return
        drag, self.drag = self.drag, None
        toggle, self.toggle_on_release = self.toggle_on_release, None
        pressed, self.press = self.press, None
        collapse, self.collapse_on_release = self.collapse_on_release, False
        if drag:
            event.widget.configure(cursor="")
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
        elif collapse and pressed:
            path = pressed[0][1]
            if panel and path in self.items:
                self._select_index(self.items.index(path))
            elif not panel:
                self._focus_tile(("file", path))
        elif panel and pressed and 0 <= event.y < HEADER_HEIGHT and pressed[0][1] == self.group:
            if pressed[0][0] == "view" and event.x >= self.panel_w-80:
                self._view_menu(event.x_root, event.y_root)
            elif pressed[0][0] == "back" and event.x < self.panel_w-80:
                self._go_back()
        elif pressed and pressed[0][0] == "group":
            self.open_panel(pressed[0][1], focus=True)

    def _drop_zone(self, x, y):
        hit_window = win32gui.WindowFromPoint((x, y))
        hwnd = win32gui.GetAncestor(hit_window, 2) if hit_window else 0
        if self.group and self.panel and hwnd == self._hwnd(self.panel):
            return "panel"
        for key, item in self.group_backgrounds.items():
            if hwnd == item["hwnd"]:
                return "panel" if key == "__panel" else "desktop"
        for (left, top, right, bottom), window, _ in self.surfaces + self.front_surfaces + self.selection_surfaces:
            if left <= x < right and top <= y < bottom:
                area = (left, top, right, bottom)
                hits = [self.hit_windows.get((area, front)) for front in (False, True)]
                if (hwnd == self._hwnd(window) or any(hit and hwnd == self._hwnd(hit) for hit in hits)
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
        from custom_menu import CustomMenu

        paths = tuple(paths)
        self._cancel("hover_job")
        self._cancel("leave_job")
        menu = CustomMenu(self.panel if self.group and self.panel else self.root)
        choices = (True, False) if preferred_copy else (False, True)
        for copy in choices:
            menu.add_command("Copiar a esta carpeta" if copy else "Mover a esta carpeta",
                             lambda copy=copy: self._transfer_files(paths, destination, copy))
        if (target_path and file_key(target_path) in self.entries
                and all(file_key(path) in self.entries for path in paths)):
            menu.add_separator()
            menu.add_command("Crear grupo", lambda: self._create_drop_group(paths, target_path, x, y))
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

    def _add_desktop_options(self, menu, tokens=()):
        menu.add_command("Alinear iconos a la cuadrícula",
                         lambda: self._set_desktop_option("align_to_grid", not self.config.get_widget(KEY, "align_to_grid", False)),
                         checked=bool(self.config.get_widget(KEY, "align_to_grid", False)))
        menu.add_command("Traer iconos al frente de los widgets",
                         lambda: self._set_item_layer(tokens, "front") if tokens else self._set_desktop_option("icon_layer", "front"))
        menu.add_command("Enviar iconos detrás de los widgets",
                         lambda: self._set_item_layer(tokens, "back") if tokens else self._set_desktop_option("icon_layer", "back"))

    def _selected_paths(self, anchor, panel):
        selection = self.panel_selection if panel else self.desktop_selection
        if anchor not in selection:
            return ()
        ordered = self.items if panel else (path for kind, path, _, _ in self.cells if kind == "file")
        return (anchor, *(path for path in ordered if path != anchor and path in selection))

    def _move_icons(self, paths, target, positions=None, source=None, new_group=None):
        moving = {file_key(path): path for path in paths}
        if target:
            destination = new_group or self._get_group(target)
            if not destination:
                return
            for item in destination["items"]:
                if self._matches(item):
                    moving.pop(file_key(item["path"]), None)
        if not moving:
            return
        existing = {file_key(item["path"]): item for group in self.groups for item in group["items"]
                    if file_key(item["path"]) in moving and self._matches(item)}
        groups = []
        for group in (self.groups + [new_group] if new_group else self.groups):
            items = [item for item in group["items"] if file_key(item["path"]) not in moving
                     or not (group["id"] == source or (source is None and self._matches(item)))]
            if group["id"] == target:
                items.extend(existing.get(key) or {"path": path, "id": file_identity(path)}
                             for key, path in moving.items())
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
        count = len(self.panel_selection) if panel else len(self.desktop_selection)+len(self.object_selection)
        if event.state & CTRL_MASK or count > 1:
            self._press(event, panel)
            return "break"
        if panel:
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
        if self.lasso:
            self._end_lasso(cancel=True)
            return "break"
        if self.drag and self.drag[0] == "file":
            return "break"
        self.press = self.drag = None
        self.collapse_on_release = False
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
        background = menu.add_section("Fondo del grupo")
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
        sizes = menu.add_section("Tamaño del icono del grupo")
        sizes.add_command("Como los demás iconos", lambda: self._set_view(group_id, desktop_size=None),
                          checked=group.get("desktop_size") not in ICON_SIZES)
        for value in ICON_SIZES:
            sizes.add_command(f"{value} px", lambda v=value: self._set_view(group_id, desktop_size=v),
                              checked=group.get("desktop_size") == value)

    def _view_menu(self, x, y):
        from custom_menu import CustomMenu

        self._cancel("leave_job")
        menu = CustomMenu(self.panel)
        self._add_view_options(menu, self.group)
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
        self._finish_rename(commit=False)
        self._end_lasso(cancel=True)
        self._cancel("leave_job")
        self._cancel("hover_job")
        self.rename_target = (kind, key)
        if kind == "group":
            group = self._get_group(key)
            if not group or key == OVERFLOW:
                self.rename_target = None
                return
            self.close_panel(immediate=True)
            self._draw_desktop()
            initial, suffix, identity = group["name"], "", None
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
        if (not name or name.endswith((".", " ")) or any(c in '<>:"/\\|?*' or ord(c) < 32 for c in name)
                or (os.path.isreserved(name) if hasattr(os.path, "isreserved") else Path(name).is_reserved())):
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
        from custom_menu import CustomMenu

        if panel and not self.group:
            return
        self._cancel("leave_job")
        self._cancel("hover_job")
        row = self._row_at(event.x, event.y) if panel else -1
        cell = self._hit(event.x_root, event.y_root) if not panel else None
        event.widget.focus_set()
        if row >= 0:
            self._select_index(row, keep=True)
        elif cell:
            self._focus_tile(cell[:2], keep=True)
        if cell and cell[0] == "system":
            self.menu_open = True
            try:
                action = shell_menu(self._hwnd(event.widget.winfo_toplevel()), (RECYCLE_BIN,), event.x_root, event.y_root,
                                    desktop_options=True, aligned=bool(self.config.get_widget(KEY, "align_to_grid", False)))
                if action == "align":
                    self._set_desktop_option("align_to_grid", not self.config.get_widget(KEY, "align_to_grid", False))
                elif action in ("front", "back"):
                    self._set_item_layer((file_key(RECYCLE_BIN),), action)
                self.icon_generation += 1
                self.icons.clear()
                self._draw_desktop()
            except (OSError, Win32Error, com_error) as exc:
                messagebox.showerror("Papelera", str(exc), parent=self.root)
            finally:
                self.menu_open = False
                self._schedule_close()
            return
        path = self.items[row] if row >= 0 else (cell[1] if cell and cell[0] == "file" else None)
        paths = self._selected_paths(path, panel) if path else ()
        available = bool(paths) and all(self._panel_item_available(p) if panel else file_key(p) in self.entries for p in paths)
        source = self.group if panel and not self.folder and self.group != OVERFLOW else None
        if available:
            self.menu_open = True
            try:
                action = shell_menu(self._hwnd(event.widget.winfo_toplevel()), paths, event.x_root, event.y_root,
                                    can_ungroup=bool(source),
                                    extended=bool(event.state & 1), desktop_options=True,
                                    aligned=bool(self.config.get_widget(KEY, "align_to_grid", False)))
                if action == "rename":
                    self._rename_path(path)
                elif action == "ungroup":
                    self._move_icons(paths, None, source=source)
                elif action == "compress":
                    self._compress(paths)
                elif action == "align":
                    self._set_desktop_option("align_to_grid", not self.config.get_widget(KEY, "align_to_grid", False))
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
        menu = CustomMenu(event.widget.winfo_toplevel())
        if path:
            if available:
                if len(paths) == 1:
                    menu.add_command("Abrir", lambda: self._open_item(path))
                    if can_open_with(path):
                        menu.add_command("Abrir con…", lambda: self._file_action("open_with", paths, event.widget.winfo_toplevel()))
                        menu.add_command("Elegir aplicación predeterminada…",
                                         lambda: self._file_action("default_application", paths, event.widget.winfo_toplevel()))
                    menu.add_command("Renombrar", lambda: self._rename_path(path))
                    menu.add_command("Cambiar icono…", lambda: self._change_icon(path))
                    menu.add_command("Restaurar icono o miniatura", lambda: self._change_icon(path, reset=True))
                menu.add_command("Mostrar en el Explorador", lambda: show_in_explorer(paths))
                if all(p.lower().endswith(".lnk") for p in paths):
                    menu.add_command("Abrir ubicación del archivo",
                                     lambda: self._file_action("shortcut_location", paths, event.widget.winfo_toplevel()))
                menu.add_command("Propiedades", lambda: self._file_action("properties", paths, event.widget.winfo_toplevel()))
                menu.add_command("Comprimir a ZIP…", lambda: self._compress(paths))
                menu.add_command("Eliminar…", lambda: self._delete_paths(paths), danger=True)
            if source:
                menu.add_command("Sacar del grupo", lambda: self._move_icons(paths, None, source=source))
        else:
            group_id = cell[1] if cell and cell[0] == "group" else self.group
            if group_id:
                expanded = self.expanded_group == group_id
                menu.add_command("Contraer grupo" if expanded else "Expandir grupo",
                                 (lambda: self.close_panel()) if expanded else (lambda: self.open_panel(group_id, focus=True)))
                self._add_view_options(menu.add_section("Vista del grupo"), group_id)
                self._add_group_appearance_options(menu, group_id)
            if group_id and group_id != OVERFLOW:
                menu.add_command("Renombrar", lambda: self._edit_group(group_id))
                menu.add_command("Cambiar icono…", lambda: self._change_icon("group:"+group_id))
                menu.add_command("Restaurar icono del grupo", lambda: self._change_icon("group:"+group_id, reset=True))
                menu.add_command("Eliminar grupo", lambda: self._edit_group(group_id, remove=True))
                group = self._get_group(group_id)
                members = tuple(item["path"] for item in group["items"] if self._matches(item))
                if members:
                    menu.add_command("Comprimir a ZIP…", lambda: self._compress(members))
        tokens = tuple(file_key(p) for p in paths) if paths else (("group:"+cell[1],) if cell and cell[0] == "group" else ())
        self._add_desktop_options(menu, tokens)
        if menu.items:
            menu.show(event.x_root, event.y_root)

    def close(self):
        self._finish_rename(commit=False, redraw=False)
        self._end_lasso(cancel=True)
        for key in tuple(self.group_backgrounds):
            self._remove_group_background(key)
        self._cancel("compress_job")
        if self.recovery:
            recovery, self.recovery = self.recovery, None
            recovery.close()
        self.close_panel(immediate=True)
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
