"""
Auto-deploying edge side panels (Paneles Laterales) for Alioth Dockbar.
Hosts grouped desktop widgets inside a frosted-glass edge drawer triggered by
hovering a user-defined screen-edge activation area, with optional edge guide
indicator, Pin toggle, live edge-zone preview, and zero-CPU sleeping when closed.
Uses pure Win32 GetCursorPos + UpdateLayeredWindow (zero global hooks).
"""
import ctypes
import math
import time
import tkinter as tk
from ctypes import wintypes
from functools import lru_cache
from PIL import Image, ImageDraw, ImageChops
from config import side_panel_tabs
from widget_appearance import paint_surface

from window_utils import (
    set_tool_window,
    update_layered_pil,
    update_layered_pos_alpha,
    release_layered_surface,
    alpha_rounded_rect,
    alpha_line,
    settings_gear_icon,
    resolve_styled_font,
    get_screen_metrics,
    is_hwnd_behind,
    set_window_clip,
    set_native_blur,
)

user32 = ctypes.windll.user32

GWL_EXSTYLE = -20
WS_EX_TRANSPARENT = 0x00000020
WS_EX_TOPMOST = 0x00000008
HWND_TOPMOST = ctypes.c_void_p(-1).value
SWP_NOSIZE = 0x0001
SWP_NOMOVE = 0x0002
SWP_NOZORDER = 0x0004
SWP_NOACTIVATE = 0x0010
SWP_FRAMECHANGED = 0x0020
SWP_SHOWWINDOW = 0x0040
SW_HIDE = 0
SW_SHOWNOACTIVATE = 4

PANEL_WIDGET_IDS = (
    "clock",
    "stopwatch",
    "world_clock",
    "weather",
    "todo_list",
    "notes",
    "battery",
    "system_monitor",
    "quick_access",
    "pwa_apps",
    "desktop_minidock",
)


def _hex_to_rgb(hex_str, default=(56, 189, 248)):
    try:
        h = str(hex_str or "").strip().lstrip("#")
        if len(h) == 3:
            h = "".join(c * 2 for c in h)
        if len(h) == 6:
            return tuple(int(h[i:i + 2], 16) for i in (0, 2, 4))
    except Exception:
        pass
    return default


@lru_cache(maxsize=32)
def _header_icon(kind, size, color):
    if kind == 'gear':
        return settings_gear_icon(size, color)
    scale = 3
    image = Image.new('RGBA', (size*scale, size*scale))
    draw = ImageDraw.Draw(image)
    unit = size*scale/24
    stroke = max(2, round(1.6*unit))

    def line(points):
        draw.line([(x*unit, y*unit) for x, y in points], fill=color, width=stroke, joint='curve')

    if kind == 'pin':
        line([(7, 4), (17, 4)])
        line([(9, 4), (9, 11), (6, 15), (18, 15), (15, 11), (15, 4)])
        line([(12, 15), (12, 21)])
    else:
        line([(7, 7), (17, 17)])
        line([(7, 17), (17, 7)])
    return image.resize((size, size), Image.Resampling.LANCZOS)


def _make_click_through(hwnd):
    if not hwnd:
        return
    try:
        style = user32.GetWindowLongW(int(hwnd), GWL_EXSTYLE)
        if not (style & WS_EX_TRANSPARENT):
            user32.SetWindowLongW(int(hwnd), GWL_EXSTYLE, style | WS_EX_TRANSPARENT)
            user32.SetWindowPos(
                int(hwnd), 0, 0, 0, 0, 0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED | SWP_NOACTIVATE,
            )
    except Exception:
        pass


def compute_zone_rect(metrics, side, start_pct, end_pct, thickness_px):
    """Computes physical screen rect (x1, y1, x2, y2, thickness_scaled) for the edge trigger zone."""
    s = max(1.0, float(metrics.get("dpi_scale", 1.0) or 1.0))
    ml, mt = int(metrics["mon_left"]), int(metrics["mon_top"])
    mr, mb = int(metrics["mon_right"]), int(metrics["mon_bottom"])
    mh = max(120, mb - mt)

    st = max(0, min(95, int(round(float(start_pct if start_pct is not None else 20)))))
    en = max(st + 5, min(100, int(round(float(end_pct if end_pct is not None else 80)))))
    thick = max(2, min(48, int(round(float(thickness_px if thickness_px is not None else 6) * s))))

    y1 = mt + int(round(mh * (st / 100.0)))
    y2 = mt + int(round(mh * (en / 100.0)))
    if y2 - y1 < 24:
        y2 = min(mb, y1 + 24)

    if str(side).lower() == "left":
        x1 = ml
        x2 = ml + thick
    else:
        x1 = mr - thick
        x2 = mr
    return x1, y1, x2, y2, thick


class _ZonePreviewOverlay:
    """Click-through live preview overlay showing exact monitor edge activation area."""

    def __init__(self, root):
        self.root = root
        self.win = None
        self.hwnd = None
        self.hide_job = None

    def show(self, side, start_pct=20, end_pct=80, thickness_px=6, color="#38bdf8", duration_ms=1700):
        if self.hide_job:
            try:
                self.root.after_cancel(self.hide_job)
            except Exception:
                pass
            self.hide_job = None

        side = "left" if str(side).lower() == "left" else "right"
        m = get_screen_metrics(point=(0, 0))
        s = max(1.0, float(m.get("dpi_scale", 1.0) or 1.0))
        zx1, zy1, zx2, zy2, thick = compute_zone_rect(m, side, start_pct, end_pct, thickness_px)
        zh = max(36, zy2 - zy1)

        st_i = max(0, min(95, int(round(float(start_pct or 0)))))
        en_i = max(st_i + 5, min(100, int(round(float(end_pct or 100)))))
        rgb = _hex_to_rgb(color, (56, 189, 248))
        side_lbl = "Izquierda" if side == "left" else "Derecha"
        badge_txt = f"Activación {side_lbl} • {st_i}%–{en_i}% ({int(round(float(thickness_px or 6)))} px)"

        f_badge = resolve_styled_font("Segoe UI", max(10, int(round(11.5 * s))), bold=True)
        tmp = Image.new("RGBA", (8, 8), (0, 0, 0, 0))
        td = ImageDraw.Draw(tmp)
        tw = int(td.textlength(badge_txt, font=f_badge))
        pill_w = tw + int(22 * s)
        pill_h = int(28 * s)
        gap = int(10 * s)

        win_w = thick + gap + pill_w + 8
        win_h = max(zh, pill_h + 8)
        win_x = zx1 if side == "left" else (zx2 - win_w)
        win_y = zy1

        surf = Image.new("RGBA", (win_w, win_h), (0, 0, 0, 0))
        bx1 = 0 if side == "left" else (win_w - thick)
        bx2 = bx1 + thick
        alpha_rounded_rect(
            surf,
            [bx1, 0, bx2, zh - 1],
            radius=max(3, min(8, thick // 2)),
            fill=(*rgb, 215),
            outline=(255, 255, 255, 240),
            width=1,
        )

        px1 = (bx2 + gap) if side == "left" else (bx1 - gap - pill_w)
        py1 = max(2, (zh - pill_h) // 2)
        alpha_rounded_rect(
            surf,
            [px1, py1, px1 + pill_w, py1 + pill_h],
            radius=pill_h // 2,
            fill=(15, 23, 42, 236),
            outline=(*rgb, 230),
            width=2,
        )
        d = ImageDraw.Draw(surf, "RGBA")
        d.text((px1 + pill_w / 2.0, py1 + pill_h / 2.0), badge_txt, fill=(248, 250, 252, 255), font=f_badge, anchor="mm")

        if not self.win or not self.win.winfo_exists():
            self.win = tk.Toplevel(self.root)
            self.win.overrideredirect(True)
            self.win.config(bg="#010203")
            self.hwnd = set_tool_window(self.win, owner_hwnd=None, layered=True, no_activate=True, owner_group="side_panel_preview")
            _make_click_through(self.hwnd)

        self.win.geometry(f"{win_w}x{win_h}+{win_x}+{win_y}")
        self.win.update_idletasks()
        user32.SetWindowPos(self.hwnd, HWND_TOPMOST, win_x, win_y, win_w, win_h, SWP_NOACTIVATE | SWP_SHOWWINDOW)
        update_layered_pil(self.hwnd, win_x, win_y, surf)
        self.hide_job = self.root.after(int(duration_ms), self.hide)

    def hide(self):
        if self.hide_job:
            try:
                self.root.after_cancel(self.hide_job)
            except Exception:
                pass
            self.hide_job = None
        if self.hwnd:
            release_layered_surface(self.hwnd)
        if self.win and self.win.winfo_exists():
            try:
                self.win.destroy()
            except Exception:
                pass
        self.win = None
        self.hwnd = None


_ZONE_PREVIEW_SINGLETON = None


def show_zone_preview_overlay(root, side, start_pct=20, end_pct=80, thickness_px=6, color="#38bdf8", duration_ms=1700):
    global _ZONE_PREVIEW_SINGLETON
    if root is None:
        return
    if _ZONE_PREVIEW_SINGLETON is None or _ZONE_PREVIEW_SINGLETON.root is not root:
        _ZONE_PREVIEW_SINGLETON = _ZonePreviewOverlay(root)
    _ZONE_PREVIEW_SINGLETON.show(side, start_pct, end_pct, thickness_px, color, duration_ms=duration_ms)


def hide_zone_preview_overlay():
    global _ZONE_PREVIEW_SINGLETON
    if _ZONE_PREVIEW_SINGLETON is not None:
        _ZONE_PREVIEW_SINGLETON.hide()


class SidePanelController:
    """Manages Left and Right auto-deploying edge side panels and their grouped widgets."""

    def __init__(self, root, config_mgr, manager, on_open_settings=None):
        self.root = root
        self.config_mgr = config_mgr
        self.manager = manager
        self.on_open_settings = on_open_settings
        self._closed = False
        self._poll_job = None
        self._relayout_jobs = {"left": None, "right": None}
        self._wheel_bindings = {}
        self._panels = {
            side: {
                "is_open": False,
                "drawer_win": None,
                "drawer_canvas": None,
                "drawer_hwnd": None,
                "drawer_rect": (0, 0, 0, 0),
                "drawer_sig": None,
                "drawer_surf": None,
                "anim_job": None,
                "pin_rect": (0, 0, 0, 0),
                "gear_rect": (0, 0, 0, 0),
                "close_rect": (0, 0, 0, 0),
                "hover_btn": None,
                "hover_resize": False,
                "is_scrolling": False,
                "scroll_rect": (0, 0, 0, 0),
                "scroll_thumb_rect": (0, 0, 0, 0),
                "scroll_anchor_y": 0,
                "scroll_anchor_offset": 0,
                "last_scroll_layout_ts": 0.0,
                "is_resizing": False,
                "resize_start_x": 0,
                "resize_start_w": 0,
                "live_panel_w": None,
                "last_resize_layout_ts": 0.0,
                "resize_dirty": False,
                "guide_win": None,
                "guide_hwnd": None,
                "guide_sig": None,
                "guide_hovered": False,
                "hover_enter_ts": 0.0,
                "hover_tab": None,
                "active_tab": None,
                "tab_rects": [],
                "leave_since": 0.0,
                "scroll_y": 0,
                "content_h": 0,
                "body_h": 0,
                "header_h": 38,
                "pad_x": 16,
                "pad_y": 4,
                "widgets_hosted": [],
                "widget_layout": [],
                "widget_gap": 16,
                "act_rect": (0, 0, 0, 0),
            }
            for side in ("left", "right")
        }
        self._assignments = {}  # widget_id -> "left" | "right"

    def _get_panel_cfg(self, side):
        sp = self.config_mgr.data.get("side_panels", {})
        if not isinstance(sp, dict):
            return {}
        cfg = sp.get(side, {})
        return cfg if isinstance(cfg, dict) else {}

    def get_assigned_side(self, widget_id):
        return self._assignments.get(widget_id)

    def _tabs(self, side):
        return side_panel_tabs(self._get_panel_cfg(side))

    def _active_tab(self, side):
        tabs = self._tabs(side)
        current = self._panels[side]["active_tab"]
        return next((tab for tab in tabs if tab["id"] == current), tabs[0])

    def _activation_rect(self, side, metrics):
        cfg = self._get_panel_cfg(side)
        return compute_zone_rect(metrics, side, cfg.get("act_start_pct", 20),
                                 cfg.get("act_end_pct", 80), cfg.get("act_thickness_px", 6))

    def _tab_at_edge(self, side, metrics, x, y, rect=None):
        rect = rect or self._activation_rect(side, metrics)
        x1, y1, x2, y2, _ = rect
        if not (x1 <= x <= x2 and y1 <= y < y2):
            return None
        for tab, (_, top, _, bottom, _) in self._activation_zones(side, metrics, rect):
            if top <= y < bottom:
                return tab["id"]
        return None

    def _activation_zones(self, side, metrics, rect=None):
        tabs = self._tabs(side)
        x1,y1,x2,y2,thickness = rect or self._activation_rect(side, metrics)
        height = y2-y1
        return [(tab,(x1,y1+height*i//len(tabs),x2,y1+height*(i+1)//len(tabs),thickness))
                for i,tab in enumerate(tabs)]

    def switch_tab(self, side, tab_id):
        st = self._panels[side]
        tab = next((tab for tab in self._tabs(side) if tab["id"] == tab_id), None)
        if tab is None or (st["is_open"] and self.is_panel_busy(side)):
            return False
        if st["active_tab"] != tab_id:
            for wid in st["widgets_hosted"]:
                if self.manager.widgets.is_instantiated(wid):
                    self.manager.widgets[wid].set_panel_sleeping(True)
            st["active_tab"] = tab_id
            st["widgets_hosted"] = [wid for wid in tab["widgets"] if self._assignments.get(wid) == side]
            st["scroll_y"] = 0
            st["hover_btn"] = None
        if st["is_open"]:
            self._layout_open_panel(side)
        return True

    def get_hosted_hwnds(self):
        out = set()
        for side, st in self._panels.items():
            if st["is_open"] and st["drawer_hwnd"]:
                out.add(int(st["drawer_hwnd"]))
        return out

    def preview_zone(self, side, start_pct=20, end_pct=80, thickness_px=6, color="#38bdf8"):
        show_zone_preview_overlay(self.root, side, start_pct, end_pct, thickness_px, color)

    def has_any_enabled(self):
        return any(bool(self._get_panel_cfg(s).get("enabled", False)) for s in ("left", "right"))

    def is_panel_busy(self, side, lmb_down=False):
        from custom_menu import CustomMenu
        if CustomMenu.has_active_menu():
            return True
        st = self._panels[side]
        if st.get("is_resizing") or st.get("is_scrolling"):
            return True
        for wid in st["widgets_hosted"]:
            if not self.manager.widgets.is_instantiated(wid):
                continue
            w = self.manager.widgets[wid]
            if getattr(w, '_city_dragging', False) or getattr(w, '_confirming_alarm', False):
                return True
            if getattr(w, "_inline_editor", None) is not None or getattr(w, "_editing_note", None) is not None:
                return True
            modal = getattr(w, "_active_modal", None)
            if modal is not None:
                try:
                    if modal.winfo_exists():
                        return True
                except Exception:
                    pass
                w._active_modal = None
            if getattr(w, "_ext_drag_hover", False):
                return True
            if lmb_down and (w.is_dragging or w.is_resizing or getattr(w, "_drag_task_active", False)):
                return True
        return False

    def get_hover_and_busy_state(self, pt_x, pt_y):
        over = False
        busy = False
        lmb_down = bool(user32.GetAsyncKeyState(0x01) & 0x8000)
        for side in ("left", "right"):
            st = self._panels[side]
            if st["is_open"]:
                x, y, w, h = st["drawer_rect"]
                if x - 4 <= pt_x <= x + w + 4 and y - 4 <= pt_y <= y + h + 4:
                    over = True
                if self.is_panel_busy(side, lmb_down=lmb_down):
                    busy = True
        return over, busy

    def _panel_width_bounds(self, metrics):
        s = max(1.0, float(metrics.get("dpi_scale", 1.0) or 1.0))
        work_w = max(480, int(metrics.get("work_w", 1280) or 1280))
        min_w = max(220, int(round(220 * s)))
        max_w = max(min_w + 40, min(int(work_w * 0.55), int(round(640 * s))))
        return min_w, max_w, s

    def _compute_inner_w(self, side, metrics):
        min_w, max_w, s = self._panel_width_bounds(metrics)
        st = self._panels[side]
        if st.get("live_panel_w") is not None:
            panel_w = max(min_w, min(max_w, int(st["live_panel_w"])))
        else:
            cfg = self._get_panel_cfg(side)
            panel_w = max(min_w, min(max_w, int(round(float(cfg.get("panel_width", 320) or 320) * s))))
        pad_x = max(10, int(round(16 * s)))
        inner_w = max(180, panel_w - pad_x * 2)
        return panel_w, inner_w, pad_x

    def sync_with_config(self):
        """Reconciles enabled side panels, exclusive widget ownership, guides, and open drawers."""
        if self._closed:
            return
        new_assign = {}
        for side in ("left", "right"):
            cfg = self._get_panel_cfg(side)
            if bool(cfg.get("enabled", False)):
                for wid in (wid for tab in self._tabs(side) for wid in tab["widgets"]):
                    ws = str(wid or "").strip()
                    if ws in PANEL_WIDGET_IDS and ws not in new_assign:
                        new_assign[ws] = side

        old_assign = self._assignments
        self._assignments = new_assign

        # Release widgets that were previously in a panel and are no longer assigned
        for wid, prev_side in list(old_assign.items()):
            if new_assign.get(wid) != prev_side and self.manager.widgets.is_instantiated(wid):
                w = self.manager.widgets[wid]
                if new_assign.get(wid) is None:
                    w._panel_side = None
                    if w.top_hwnd and w._panel_clip is not None:
                        set_window_clip(w.top_hwnd)
                        w._panel_clip = None
                    self._detach_wheel(w)
                    w._panel_target_w = None
                    w._panel_max_auto_h = None
                    w._panel_rect = None
                    w._in_panel_layout = False
                    w._on_panel_layout_dirty = None
                    w.set_panel_sleeping(False)
                    w._card_bg_cache = None
                    if bool(self.config_mgr.get_widget(wid, "enabled", False)):
                        w.show()
                        w._redraw_now()
                    else:
                        w.hide(animate=False)

        m = get_screen_metrics(point=(0, 0))
        for side in ("left", "right"):
            cfg = self._get_panel_cfg(side)
            st = self._panels[side]
            enabled = bool(cfg.get("enabled", False))
            if not enabled:
                st["widgets_hosted"] = []
                if st["is_open"]:
                    self.close_panel(side, animate=False)
                self._hide_guide(side)
                continue

            panel_w, inner_w, pad_x = self._compute_inner_w(side, m)
            st["pad_x"] = pad_x
            active = self._active_tab(side)
            st["active_tab"] = active["id"]
            hosted = [wid for wid in active["widgets"] if new_assign.get(wid) == side]
            for wid, owner in new_assign.items():
                if owner == side and wid not in hosted and self.manager.widgets.is_instantiated(wid):
                    widget = self.manager.widgets[wid]
                    widget._panel_side = side
                    widget.set_panel_sleeping(True)
            st["widgets_hosted"] = hosted
            for wid in hosted:
                if not self.manager.widgets.is_instantiated(wid):
                    continue
                w = self.manager.widgets[wid]
                w._panel_side = side
                w._panel_target_w = inner_w
                w._on_panel_layout_dirty = lambda sd=side: self.relayout_if_open(sd)

            pinned = bool(cfg.get("pinned_open", False))
            if pinned and not st["is_open"]:
                self.open_panel(side, animate=True)
            elif st["is_open"]:
                self._layout_open_panel(side, animate_open=False)
                self._hide_guide(side)
            else:
                for wid in hosted:
                    if self.manager.widgets.is_instantiated(wid):
                        self.manager.widgets[wid].set_panel_sleeping(True)
                self._sync_guide(side, m)

        self._ensure_cursor_poll()

    def remove_widget_from_panel(self, widget_id):
        for side in ("left", "right"):
            cfg = self._get_panel_cfg(side)
            tabs = self._tabs(side)
            if any(widget_id in tab["widgets"] for tab in tabs):
                for tab in tabs:
                    tab["widgets"] = [wid for wid in tab["widgets"] if wid != widget_id]
                patch = {"tabs": tabs} if cfg.get("tabs") else {"widgets": tabs[0]["widgets"]}
                self.config_mgr.update_side_panel(side, patch)
                break
        self.manager.live_update()

    def _ensure_cursor_poll(self):
        if self._closed:
            return
        need = self.has_any_enabled() or any(self._panels[s]["is_open"] for s in ("left", "right"))
        if need and self._poll_job is None:
            self._poll_job = self.root.after(45, self._poll_cursor)
        elif not need and self._poll_job is not None:
            try:
                self.root.after_cancel(self._poll_job)
            except Exception:
                pass
            self._poll_job = None

    def _poll_cursor(self):
        self._poll_job = None
        if self._closed:
            return
        if not self.has_any_enabled() and not any(self._panels[s]["is_open"] for s in ("left", "right")):
            return
        try:
            pt = wintypes.POINT()
            user32.GetCursorPos(ctypes.byref(pt))
            px, py = int(pt.x), int(pt.y)
            now = time.monotonic()
            lmb_down = bool(user32.GetAsyncKeyState(0x01) & 0x8000)

            metrics = None
            for side in ("left", "right"):
                st = self._panels[side]
                cfg = self._get_panel_cfg(side)
                if not bool(cfg.get("enabled", False)):
                    continue
                if metrics is None:
                    metrics = get_screen_metrics(point=(0, 0))
                rect = self._activation_rect(side, metrics)
                candidate = self._tab_at_edge(side, metrics, px, py, rect)
                if candidate != st["hover_tab"]:
                    st["hover_tab"] = candidate
                    st["hover_enter_ts"] = now if candidate else 0.0
                    self._sync_guide(side, metrics)
                if candidate and not lmb_down and (not st["is_open"] or candidate != st["active_tab"]):
                    if st["hover_enter_ts"] <= 0.0:
                        st["hover_enter_ts"] = now
                    delay_s = max(0.0, min(1.0, float(cfg.get("open_delay_ms", 120) or 0) / 1000.0))
                    if now-st["hover_enter_ts"] >= delay_s:
                        self.open_panel(side, animate=not st["is_open"], tab_id=candidate)
                        st["hover_enter_ts"] = 0.0
                if not st["is_open"]:
                    ax1, ay1, ax2, ay2, _ = rect
                    st['act_rect'] = (ax1,ay1,ax2,ay2)
                    near = max(18, int(round(20*metrics.get("dpi_scale", 1.0))))
                    guide_hovered = candidate is not None or ax1-near <= px <= ax2+near and ay1-near <= py <= ay2+near
                    if guide_hovered != st["guide_hovered"]:
                        st["guide_hovered"] = guide_hovered
                        self._sync_guide(side, metrics)
                else:
                    if st["is_scrolling"]:
                        if lmb_down:
                            self._step_panel_scroll(side, py)
                        else:
                            self._step_panel_scroll(side, py, force=True)
                            self._finish_panel_scroll(side)
                        continue
                    if st["is_resizing"]:
                        st["leave_since"] = 0.0
                        if lmb_down:
                            self._step_panel_resize(side, px)
                        else:
                            self._finish_panel_resize(side, px)
                        continue
                    if bool(cfg.get("pinned_open", False)):
                        st["leave_since"] = 0.0
                        continue
                    dx, dy, dw, dh = st["drawer_rect"]
                    in_drawer = (
                        (dx <= px <= dx + dw + 4 and dy <= py <= dy + dh)
                        if side == "left"
                        else (dx - 4 <= px <= dx + dw and dy <= py <= dy + dh)
                    )
                    if in_drawer or self.is_panel_busy(side, lmb_down=lmb_down):
                        st["leave_since"] = 0.0
                    elif lmb_down:
                        st["leave_since"] = 0.0
                        self.close_panel(side, animate=True)
                    else:
                        if st["leave_since"] <= 0.0:
                            st["leave_since"] = now
                        elif now - st["leave_since"] >= 0.18:
                            st["leave_since"] = 0.0
                            self.close_panel(side, animate=True)
        except Exception as exc:
            print(f"[SidePanels] Cursor poll error: {exc}")

        self._ensure_cursor_poll()

    def _sync_guide(self, side, metrics=None):
        st = self._panels[side]
        cfg = self._get_panel_cfg(side)
        if self._closed or st["is_open"] or not bool(cfg.get("enabled", False)) or not bool(cfg.get("guide_enabled", True)):
            self._hide_guide(side)
            return
        op = max(0.0, min(1.0, float(cfg.get("guide_opacity", 0.45) if cfg.get("guide_opacity") is not None else 0.45)))
        if op <= 0.01:
            self._hide_guide(side)
            return

        m = metrics or get_screen_metrics(point=(0, 0))
        s = max(1.0, float(m.get("dpi_scale", 1.0) or 1.0))
        zones = self._activation_zones(side,m)
        ay1, ay2 = min(rect[1] for _, rect in zones), max(rect[3] for _, rect in zones)
        gw = max(2, min(14, int(round(float(cfg.get("guide_width_px", 4) or 4) * s))))
        gh = ay2-ay1
        gx = m["mon_left"] if side == "left" else (m["mon_right"] - gw)
        gy = ay1
        color = cfg.get('guide_color','#38bdf8') or '#38bdf8'
        sig = (gx, gy, gw, gh, round(op, 2), color, side, st["guide_hovered"], st["hover_tab"],
               tuple((tab["id"],rect[1],rect[3]) for tab,rect in zones))
        if st["guide_win"] and st["guide_win"].winfo_exists() and st["guide_sig"] == sig:
            if st["guide_hwnd"]:
                user32.SetWindowPos(st["guide_hwnd"], HWND_TOPMOST, gx, gy, gw, gh, SWP_NOACTIVATE | SWP_SHOWWINDOW)
            return
        st["guide_sig"] = sig

        rgb = _hex_to_rgb(color,(56,189,248))
        normal_alpha = max(6,round((255 if st['guide_hovered'] and not st['hover_tab'] else 185)*op))
        surf = Image.new('RGBA',(gw,gh),(*rgb,normal_alpha))
        draw = ImageDraw.Draw(surf)
        r = max(1, gw // 2)
        for tab, rect in zones:
            if st['hover_tab'] == tab['id']:
                draw.rectangle((0,rect[1]-gy,gw-1,rect[3]-gy-1),fill=(*rgb,round(255*op)))
        for _,rect in zones[1:]:
            draw.line((0,rect[1]-gy,gw-1,rect[1]-gy),fill=(*rgb,max(3,round(normal_alpha*.55))))
        mask = Image.new('L',(gw,gh))
        ImageDraw.Draw(mask).rounded_rectangle((0,0,gw-1,gh-1),radius=r,fill=255)
        surf.putalpha(ImageChops.multiply(surf.getchannel('A'),mask))

        if not st["guide_win"] or not st["guide_win"].winfo_exists():
            win = tk.Toplevel(self.root)
            win.overrideredirect(True)
            win.config(bg="#010203")
            hwnd = set_tool_window(win, owner_hwnd=None, layered=True, no_activate=True, owner_group=f"side_guide:{side}")
            _make_click_through(hwnd)
            st["guide_win"] = win
            st["guide_hwnd"] = hwnd

        st["guide_win"].geometry(f"{gw}x{gh}+{gx}+{gy}")
        st["guide_win"].update_idletasks()
        user32.SetWindowPos(st["guide_hwnd"], HWND_TOPMOST, gx, gy, gw, gh, SWP_NOACTIVATE | SWP_SHOWWINDOW)
        update_layered_pil(st["guide_hwnd"], gx, gy, surf)

    def _hide_guide(self, side):
        st = self._panels[side]
        st["guide_sig"] = None
        if st["guide_hwnd"]:
            release_layered_surface(st["guide_hwnd"])
        if st["guide_win"] and st["guide_win"].winfo_exists():
            try:
                st["guide_win"].destroy()
            except Exception:
                pass
        st["guide_win"] = None
        st["guide_hwnd"] = None

    def open_panel(self, side, animate=True, tab_id=None):
        if self._closed:
            return
        st = self._panels[side]
        cfg = self._get_panel_cfg(side)
        if not bool(cfg.get("enabled", False)):
            return
        if tab_id is not None:
            was_open = st["is_open"]
            if not self.switch_tab(side, tab_id):
                return
            if was_open:
                st["leave_since"] = 0.0
                return
        st["is_open"] = True
        st["leave_since"] = 0.0
        self._hide_guide(side)
        self._layout_open_panel(side, animate_open=animate)
        self._ensure_cursor_poll()

    def _cancel_sidebar_anim(self, side):
        st = self._panels[side]
        job = st.get("anim_job")
        if job:
            try:
                self.root.after_cancel(job)
            except Exception:
                pass
            st["anim_job"] = None

    def _present_drawer(self, side, x, y, alpha=255):
        st = self._panels[side]
        hwnd = st["drawer_hwnd"]
        cfg = self.config_mgr.data.get('side_panels', {}).get(side, {})
        _, _, width, height = st['drawer_rect']
        radius = st.get('drawer_radius', 20)
        box = (-radius, 0, width-1, height) if side == 'left' else (1, 0, width+radius, height)
        if st["drawer_surf"] is None:
            if update_layered_pos_alpha(hwnd, x, y, alpha=alpha):
                set_native_blur(hwnd, cfg.get('panel_style') == 'liquid_glass', box=box, radius=radius)
                return
            self._render_drawer_backdrop(side, force=True, present=False)
        if update_layered_pil(hwnd, x, y, st["drawer_surf"], alpha=alpha):
            st["drawer_surf"] = None
            set_native_blur(hwnd, cfg.get('panel_style') == 'liquid_glass', box=box, radius=radius)

    def _animate_sidebar(self, side, showing=True, on_done=None):
        st = self._panels[side]
        self._cancel_sidebar_anim(side)
        win = st["drawer_win"]
        hwnd = st["drawer_hwnd"]
        dx, dy, dw, dh = st["drawer_rect"]
        if not win or not win.winfo_exists() or not hwnd or st["drawer_sig"] is None or dw <= 0 or dh <= 0:
            if on_done:
                try:
                    on_done()
                except Exception:
                    pass
            return

        m = get_screen_metrics(point=(0, 0))
        s = max(1.0, float(m.get("dpi_scale", 1.0) or 1.0))
        slide_px = int(round(28 * s))
        started = time.monotonic()
        duration = 0.115
        first_frame = [True]

        def step():
            st["anim_job"] = None
            if not win.winfo_exists():
                if on_done:
                    try:
                        on_done()
                    except Exception:
                        pass
                return
            progress = min(1.0, (time.monotonic() - started) / duration)
            eased = 1.0 - (1.0 - progress) ** 3
            frac = eased if showing else (1.0 - eased)
            shift = int(round((1.0 - frac) * slide_px))
            cur_x = (dx - shift) if side == "left" else (dx + shift)
            alpha = max(4, min(255, int(round(255 * frac))))
            try:
                if first_frame[0]:
                    user32.SetWindowPos(hwnd, HWND_TOPMOST, cur_x, dy, dw, dh, SWP_NOACTIVATE | SWP_SHOWWINDOW)
                    first_frame[0] = False
                else:
                    user32.SetWindowPos(hwnd, 0, cur_x, dy, dw, dh, SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW)
                self._present_drawer(side, cur_x, dy, alpha)
            except Exception:
                pass
            if progress < 1.0:
                st["anim_job"] = self.root.after(20, step)
            else:
                try:
                    user32.SetWindowPos(hwnd, 0, dx, dy, dw, dh, SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW)
                    if showing and st["drawer_surf"] is not None:
                        self._present_drawer(side, dx, dy)
                except Exception:
                    pass
                if on_done:
                    try:
                        on_done()
                    except Exception:
                        pass

        step()

    def close_panel(self, side, animate=True):
        st = self._panels[side]
        self._finish_panel_scroll(side, render=False)
        if not st["is_open"] and not st["drawer_win"]:
            return
        st["is_open"] = False
        st["hover_btn"] = None
        st["hover_resize"] = False
        st["is_resizing"] = False
        st["live_panel_w"] = None
        st["resize_dirty"] = False
        st["leave_since"] = 0.0
        self._cancel_sidebar_anim(side)

        for wid, owner in self._assignments.items():
            if owner == side and self.manager.widgets.is_instantiated(wid):
                callback = getattr(self.manager.widgets[wid], 'on_panel_closed', None)
                if callback:
                    try:
                        callback()
                    except Exception:
                        pass

        for wid in st["widgets_hosted"]:
            if self.manager.widgets.is_instantiated(wid):
                w = self.manager.widgets[wid]
                try:
                    w.set_panel_sleeping(True)
                except Exception:
                    pass

        win = st["drawer_win"]
        if animate and win and win.winfo_exists() and st["drawer_sig"] is not None:
            def _after_fade():
                if not st["is_open"]:
                    self._destroy_drawer(side)
                    self._sync_guide(side)
            self._animate_sidebar(side, showing=False, on_done=_after_fade)
        else:
            self._destroy_drawer(side)
            self._sync_guide(side)
        self._ensure_cursor_poll()

    def _destroy_drawer(self, side):
        st = self._panels[side]
        self._cancel_sidebar_anim(side)
        win = st["drawer_win"]
        hwnd = st["drawer_hwnd"]
        if hwnd:
            release_layered_surface(hwnd)
        if win and win.winfo_exists():
            try:
                win.destroy()
            except Exception:
                pass
        st["drawer_win"] = None
        st["drawer_canvas"] = None
        st["drawer_hwnd"] = None
        st["drawer_sig"] = None
        st["drawer_surf"] = None
        st["drawer_rect"] = (0, 0, 0, 0)
        st["widget_layout"] = []
        st["scroll_rect"] = st["scroll_thumb_rect"] = (0, 0, 0, 0)

    def relayout_if_open(self, side):
        if not self._panels[side]["is_open"]:
            return
        if self._relayout_jobs[side] is not None:
            return
        def _do():
            self._relayout_jobs[side] = None
            if self._panels[side]["is_open"]:
                self._layout_open_panel(side, animate_open=False)
        self._relayout_jobs[side] = self.root.after(25, _do)

    def _ensure_drawer_window(self, side):
        st = self._panels[side]
        if st["drawer_win"] and st["drawer_win"].winfo_exists():
            return
        win = tk.Toplevel(self.root)
        win.overrideredirect(True)
        win.config(bg="#020304")
        hwnd = set_tool_window(win, owner_hwnd=None, layered=True, no_activate=True, owner_group=f"side_drawer:{side}")
        border = ctypes.c_uint32(0xFFFFFFFE)
        ctypes.windll.dwmapi.DwmSetWindowAttribute(wintypes.HWND(hwnd), 34, ctypes.byref(border), ctypes.sizeof(border))
        canvas = tk.Canvas(win, bg="#020304", highlightthickness=0, bd=0)
        canvas.pack(fill=tk.BOTH, expand=True)

        canvas.bind("<Button-1>", lambda e, sd=side: self._on_drawer_click(sd, e))
        canvas.bind("<B1-Motion>", lambda e, sd=side: self._on_drawer_drag(sd, e))
        canvas.bind("<ButtonRelease-1>", lambda e, sd=side: self._on_drawer_release(sd, e))
        canvas.bind("<Motion>", lambda e, sd=side: self._on_drawer_motion(sd, e))
        canvas.bind("<Leave>", lambda _e, sd=side: self._on_drawer_leave(sd))
        canvas.bind("<MouseWheel>", lambda e, sd=side: self._on_drawer_wheel(sd, e))

        st["drawer_win"] = win
        st["drawer_canvas"] = canvas
        st["drawer_hwnd"] = hwnd

    def _hit_scroll_track(self, side, x, y):
        st = self._panels[side]
        left, top, right, bottom = st["scroll_rect"]
        return st["is_open"] and right > left and left <= x <= right and top <= y <= bottom

    def _step_panel_scroll(self, side, y_root, force=False):
        st = self._panels[side]
        if not st["is_open"] or not st["is_scrolling"]:
            return
        track, thumb = st["scroll_rect"], st["scroll_thumb_rect"]
        travel = max(1, track[3]-track[1]-(thumb[3]-thumb[1]))
        maximum = max(0, st["content_h"]-st["body_h"])
        offset = round(st["scroll_anchor_offset"]+(y_root-st["scroll_anchor_y"])*maximum/travel)
        offset = max(0, min(maximum, offset))
        now = time.monotonic()
        if offset != st["scroll_y"] and (force or now-st["last_scroll_layout_ts"] >= .028):
            st["scroll_y"] = offset
            st["last_scroll_layout_ts"] = now
            self._scroll_panel(side)

    def _finish_panel_scroll(self, side, render=True):
        st = self._panels[side]
        if not st["is_scrolling"]:
            return
        st["is_scrolling"] = False
        st["hover_btn"] = None
        if st["drawer_canvas"]:
            try:
                st["drawer_canvas"].grab_release()
                st["drawer_canvas"].config(cursor="")
            except tk.TclError:
                pass
        if render and st["is_open"]:
            self._render_drawer_backdrop(side, force=True)

    def _hit_resize_edge(self, side, x, y):
        st = self._panels[side]
        if any(rect[0] <= x <= rect[2] and rect[1] <= y <= rect[3] for rect, _ in st["tab_rects"]):
            return False
        if self._hit_scroll_track(side, x, y):
            return False
        for name in ("pin", "gear", "close"):
            r = st[f"{name}_rect"]
            if r[2] > r[0] and r[0] <= x <= r[2] and r[1] <= y <= r[3]:
                return False
        _, _, dw, dh = st["drawer_rect"]
        if dw <= 0 or dh <= 0:
            return False
        grab_w = max(10, int(st["pad_x"]))
        if side == "left":
            return (dw - grab_w) <= x <= dw and 0 <= y <= dh
        return 0 <= x <= grab_w and 0 <= y <= dh

    def _on_drawer_motion(self, side, event):
        st = self._panels[side]
        if st["is_resizing"] or st["is_scrolling"]:
            return
        x, y = event.x, event.y
        new_hov = None
        for rect, tab_id in st["tab_rects"]:
            if rect[0] <= x <= rect[2] and rect[1] <= y <= rect[3]:
                new_hov = ("tab", tab_id)
                break
        for name in ("pin", "gear", "close"):
            r = st[f"{name}_rect"]
            if r[2] > r[0] and r[0] <= x <= r[2] and r[1] <= y <= r[3]:
                new_hov = name
                break
        if new_hov is None and self._hit_scroll_track(side, x, y):
            new_hov = "scroll"
        new_rsz = False if new_hov else self._hit_resize_edge(side, x, y)
        if new_hov != st["hover_btn"] or new_rsz != st["hover_resize"]:
            st["hover_btn"] = new_hov
            st["hover_resize"] = new_rsz
            if st["drawer_canvas"]:
                try:
                    cur = "hand2" if new_hov else ("sb_h_double_arrow" if new_rsz else "")
                    st["drawer_canvas"].config(cursor=cur)
                except Exception:
                    pass
            self._render_drawer_backdrop(side, force=True)

    def _on_drawer_leave(self, side):
        st = self._panels[side]
        if st["is_resizing"] or st["is_scrolling"]:
            return
        if st["hover_btn"] is not None or st["hover_resize"]:
            st["hover_btn"] = None
            st["hover_resize"] = False
            if st["drawer_canvas"]:
                try:
                    st["drawer_canvas"].config(cursor="")
                except Exception:
                    pass
            self._render_drawer_backdrop(side, force=True)

    def _on_drawer_click(self, side, event):
        st = self._panels[side]
        x, y = event.x, event.y
        for rect, tab_id in st["tab_rects"]:
            if rect[0] <= x <= rect[2] and rect[1] <= y <= rect[3]:
                self.switch_tab(side, tab_id)
                return
        pr = st["pin_rect"]
        if pr[2] > pr[0] and pr[0] <= x <= pr[2] and pr[1] <= y <= pr[3]:
            cur = bool(self._get_panel_cfg(side).get("pinned_open", False))
            self.config_mgr.update_side_panel(side, {"pinned_open": not cur})
            self._render_drawer_backdrop(side, force=True)
            return
        gr = st["gear_rect"]
        if gr[2] > gr[0] and gr[0] <= x <= gr[2] and gr[1] <= y <= gr[3]:
            if self.on_open_settings:
                self.on_open_settings(section=f'side-panel-{side}')
            return
        cr = st["close_rect"]
        if cr[2] > cr[0] and cr[0] <= x <= cr[2] and cr[1] <= y <= cr[3]:
            if bool(self._get_panel_cfg(side).get("pinned_open", False)):
                self.config_mgr.update_side_panel(side, {"pinned_open": False})
            self.close_panel(side, animate=True)
            return
        if self._hit_scroll_track(side, x, y):
            thumb = st["scroll_thumb_rect"]
            track = st["scroll_rect"]
            if not thumb[1] <= y <= thumb[3]:
                travel = max(1, track[3]-track[1]-(thumb[3]-thumb[1]))
                maximum = max(0, st["content_h"]-st["body_h"])
                st["scroll_y"] = max(0, min(maximum, round((y-track[1]-(thumb[3]-thumb[1])/2)*maximum/travel)))
                self._scroll_panel(side)
            st["is_scrolling"] = True
            st["hover_btn"] = "scroll"
            st["scroll_anchor_y"] = int(event.y_root)
            st["scroll_anchor_offset"] = st["scroll_y"]
            st["last_scroll_layout_ts"] = 0.0
            if st["drawer_canvas"]:
                st["drawer_canvas"].grab_set()
            return
        if self._hit_resize_edge(side, x, y):
            self._cancel_sidebar_anim(side)
            st["is_resizing"] = True
            st["hover_resize"] = True
            st["hover_btn"] = None
            st["resize_start_x"] = int(event.x_root)
            st["resize_start_w"] = int(st["drawer_rect"][2])
            st["live_panel_w"] = int(st["drawer_rect"][2])
            st["last_resize_layout_ts"] = 0.0
            st["resize_dirty"] = False
            st["leave_since"] = 0.0
            if st["drawer_canvas"]:
                try:
                    st["drawer_canvas"].config(cursor="sb_h_double_arrow")
                except Exception:
                    pass
            self._render_drawer_backdrop(side, force=True)

    def _step_panel_resize(self, side, x_root):
        st = self._panels[side]
        if not st["is_resizing"] or not st["is_open"]:
            return
        m = get_screen_metrics(point=(0, 0))
        min_w, max_w, _ = self._panel_width_bounds(m)
        dx_root = int(x_root) - int(st["resize_start_x"])
        cand_w = max(min_w, min(max_w, int(st["resize_start_w"]) + (dx_root if side == "left" else -dx_root)))
        if cand_w != st["live_panel_w"]:
            st["live_panel_w"] = cand_w
            st["resize_dirty"] = True
        now = time.monotonic()
        if st["resize_dirty"] and (now - st["last_resize_layout_ts"] >= 0.028):
            st["last_resize_layout_ts"] = now
            st["resize_dirty"] = False
            self._layout_open_panel(side, animate_open=False)

    def _on_drawer_drag(self, side, event):
        if self._panels[side]["is_scrolling"]:
            self._step_panel_scroll(side, event.y_root)
        elif self._panels[side]["is_resizing"]:
            self._step_panel_resize(side, event.x_root)

    def _finish_panel_resize(self, side, x_root=None):
        st = self._panels[side]
        if not st["is_resizing"]:
            return
        m = get_screen_metrics(point=(0, 0))
        min_w, max_w, s = self._panel_width_bounds(m)
        if x_root is not None:
            dx_root = int(x_root) - int(st["resize_start_x"])
            st["live_panel_w"] = max(min_w, min(max_w, int(st["resize_start_w"]) + (dx_root if side == "left" else -dx_root)))
        final_phys_w = max(min_w, min(max_w, int(st["live_panel_w"] or st["drawer_rect"][2] or min_w)))
        logical_w = max(220, min(640, int(round(final_phys_w / s))))
        st["is_resizing"] = False
        st["live_panel_w"] = None
        st["resize_dirty"] = False
        st["leave_since"] = 0.0
        self.config_mgr.update_side_panel(side, {"panel_width": logical_w})
        if st["is_open"]:
            self._layout_open_panel(side, animate_open=False)
            pt = wintypes.POINT()
            user32.GetCursorPos(ctypes.byref(pt))
            dx, dy, _, _ = st["drawer_rect"]
            hov_rsz = self._hit_resize_edge(side, int(pt.x) - dx, int(pt.y) - dy)
            st["hover_resize"] = hov_rsz
            if st["drawer_canvas"]:
                try:
                    st["drawer_canvas"].config(cursor="sb_h_double_arrow" if hov_rsz else "")
                except Exception:
                    pass
            self._render_drawer_backdrop(side, force=True)
        else:
            st["hover_resize"] = False

    def _on_drawer_release(self, side, event):
        if self._panels[side]["is_scrolling"]:
            self._step_panel_scroll(side, event.y_root, force=True)
            self._finish_panel_scroll(side)
            return
        if self._panels[side]["is_resizing"]:
            self._finish_panel_resize(side, event.x_root)

    def _on_drawer_wheel(self, side, event):
        st = self._panels[side]
        max_scroll = max(0, st["content_h"] - st["body_h"])
        if max_scroll <= 0:
            return
        scale = max(1, self._panels[side]["pad_x"]/16)
        step = -round(event.delta/120*38*scale)
        if not step:
            return
        nxt = max(0, min(max_scroll, st["scroll_y"] + step))
        if nxt != st["scroll_y"]:
            st["scroll_y"] = nxt
            self._scroll_panel(side)

    def _attach_wheel(self, widget, side):
        canvas = getattr(widget,'canvas',None)
        if self._closed or canvas is None or not canvas.winfo_exists():
            return
        if side not in self._wheel_bindings:
            tag = f"side_panel_wheel_{id(self)}_{side}"
            command = self.root.bind_class(tag, '<MouseWheel>', lambda event: self._route_widget_wheel(side, event))
            self._wheel_bindings[side] = (tag, command)
        self._detach_wheel(widget)
        canvas.bindtags((self._wheel_bindings[side][0], *canvas.bindtags()))

    def _detach_wheel(self, widget):
        canvas = getattr(widget,'canvas',None)
        if canvas is None:
            return
        try:
            if not canvas.winfo_exists():
                return
            tags = {tag for tag, _ in self._wheel_bindings.values()}
            canvas.bindtags(tuple(tag for tag in canvas.bindtags() if tag not in tags))
        except tk.TclError:
            pass

    def _route_widget_wheel(self, side, event):
        st = self._panels[side]
        if not st['is_open']:
            return
        previous = st['scroll_y']
        self._on_drawer_wheel(side, event)
        if st['scroll_y'] != previous:
            return 'break'

    def _layout_open_panel(self, side, animate_open=False):
        st = self._panels[side]
        cfg = self._get_panel_cfg(side)
        m = get_screen_metrics(point=(0, 0))
        s = max(1.0, float(m.get("dpi_scale", 1.0) or 1.0))

        panel_w, inner_w, pad_x = self._compute_inner_w(side, m)
        pad_y = max(4, int(round(4 * s)))
        hdr_h = int(round((68 if len(self._tabs(side)) > 1 else 38) * s))
        gap = max(4, int(round(float(cfg.get('widget_gap', 8))*s)))
        st["pad_x"] = pad_x
        st["pad_y"] = pad_y
        st["header_h"] = hdr_h
        st["widget_gap"] = gap

        work_l, work_t = int(m["work_left"]), int(m["work_top"])
        work_r, work_b = int(m["work_right"]), int(m["work_bottom"])
        drawer_y = work_t
        drawer_h = max(240, work_b - work_t)
        drawer_x = work_l if side == "left" else (work_r - panel_w)
        st["drawer_rect"] = (drawer_x, drawer_y, panel_w, drawer_h)

        body_top = drawer_y + hdr_h + pad_y
        body_bot = drawer_y + drawer_h - pad_y
        body_h = max(80, body_bot - body_top)
        st["body_h"] = body_h

        hosted = list(st["widgets_hosted"])
        todo_cap = max(int(260 * s), min(int(620 * s), body_h - int(96 * s) * max(0, len(hosted) - 1)))

        # Pass 1: instantiate, wake, and measure actual widget heights at target sidebar width
        measured_widgets = []
        for wid in hosted:
            w = self.manager.widgets[wid]
            self.manager._wire_panel_callbacks(wid, w)
            w._panel_side = side
            w._panel_target_w = inner_w
            w._panel_body_h = body_h
            w._panel_max_auto_h = todo_cap if wid == "todo_list" else None
            if wid == "notes":
                w._panel_fill_h = body_h if len(hosted) == 1 else None
            w._in_panel_layout = True
            try:
                seed_y = w._panel_rect[1] if w._panel_rect is not None else body_top
                w._panel_rect = (drawer_x + pad_x, seed_y, inner_w)
                waking = w._panel_sleeping
                w.set_panel_sleeping(False, restart=False)
                if not w.show():  # New windows already render their first frame in show().
                    if waking:
                        w._refresh_dimensions()
                        w._start_update_loop()
                    else:
                        w._redraw_now()
            finally:
                w._in_panel_layout = False
            self._attach_wheel(w, side)
            measured_widgets.append((w, inner_w, max(int(48 * s), int(getattr(w, "win_h", 120) or 120))))

        for index, (widget, width, height) in enumerate(measured_widgets):
            if widget.widget_id != "notes":
                continue
            other_height = sum(wh for w, _, wh in measured_widgets if w is not widget)
            target_height = max(height, body_h - other_height - gap * max(0, len(measured_widgets) - 1))
            widget._panel_fill_h = target_height
            if target_height == height:
                continue
            widget._in_panel_layout = True
            try:
                widget._redraw_now()
            finally:
                widget._in_panel_layout = False
            measured_widgets[index] = (widget, width, widget.win_h)

        stack_h = sum(wh for _, _, wh in measured_widgets) + gap * max(0, len(measured_widgets) - 1)
        st["widget_layout"] = measured_widgets
        st["content_h"] = stack_h
        max_scroll = max(0, stack_h - body_h)
        st["scroll_y"] = max(0, min(max_scroll, st["scroll_y"]))

        self._ensure_drawer_window(side)
        win = st["drawer_win"]
        win.geometry(f"{panel_w}x{drawer_h}+{drawer_x}+{drawer_y}")
        if st["drawer_canvas"]:
            st["drawer_canvas"].config(width=panel_w, height=drawer_h)
        win.update_idletasks()
        self._render_drawer_backdrop(side, force=True, present=not animate_open)

        visible_widgets = self._position_panel_widgets(side)

        if animate_open:
            self._animate_sidebar(side, showing=True, on_done=lambda: self._apply_panel_z_order(side, visible_widgets))
            self._apply_panel_z_order(side, visible_widgets)
        else:
            self._apply_panel_z_order(side, visible_widgets)

    def _position_panel_widgets(self, side):
        st = self._panels[side]
        drawer_x, drawer_y, _, drawer_h = st["drawer_rect"]
        pad_x = st["pad_x"]
        body_top = drawer_y+st["header_h"]+st["pad_y"]
        body_bot = drawer_y+drawer_h-st["pad_y"]
        gap = st["widget_gap"]
        max_scroll = max(0, st["content_h"]-st["body_h"])
        measured_widgets = st["widget_layout"]
        cur_y = body_top - st["scroll_y"]
        visible_widgets = []
        for w, ww, wh in measured_widgets:
            wy1 = cur_y
            wy2 = cur_y + wh
            cur_y += wh + gap
            clip_top, clip_bottom = max(0, body_top-wy1), min(wh, body_bot-wy1)
            if clip_bottom <= clip_top:
                w.set_panel_sleeping(True)
                continue
            prev_rect = w._panel_rect
            new_rect = (drawer_x + pad_x, wy1, ww)
            w._panel_rect = new_rect
            w.set_panel_sleeping(False)
            clip = (0, clip_top, w.win_w, clip_bottom) if clip_top > 0 or clip_bottom < wh else None
            if w.top_hwnd and clip != w._panel_clip:
                if set_window_clip(w.top_hwnd, clip):
                    w._panel_clip = clip
            if w.window and w.window.winfo_exists():
                w._in_panel_layout = True
                try:
                    if prev_rect != new_rect:
                        w.window.geometry(f"{w.win_w}x{w.win_h}+{new_rect[0]}+{new_rect[1]}")
                        whw = w.top_hwnd or user32.GetAncestor(w.window.winfo_id(), 2) or w.window.winfo_id()
                        if whw:
                            user32.SetWindowPos(
                                int(whw), HWND_TOPMOST, int(new_rect[0]), int(new_rect[1]),
                                int(w.win_w), int(w.win_h), SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                            )
                        if w.widget_id == "battery":
                            w._redraw_now()
                finally:
                    w._in_panel_layout = False
            visible_widgets.append(w)

        return visible_widgets

    def _scroll_panel(self, side):
        if not self._panels[side]["widget_layout"]:
            self._layout_open_panel(side)
            return
        self._render_drawer_backdrop(side, force=True)
        self._apply_panel_z_order(side, self._position_panel_widgets(side))

    def _render_drawer_backdrop(self, side, force=False, present=True):
        st = self._panels[side]
        win = st["drawer_win"]
        hwnd = st["drawer_hwnd"]
        if not win or not win.winfo_exists() or not hwnd:
            return
        dx, dy, dw, dh = st["drawer_rect"]
        if dw <= 10 or dh <= 10:
            return

        cfg = self._get_panel_cfg(side)
        m = get_screen_metrics(point=(0, 0))
        s = max(1.0, float(m.get("dpi_scale", 1.0) or 1.0))
        p_style = (cfg.get("panel_style", "cristal") or "cristal").lower()
        op = max(0.20, min(1.0, float(cfg.get("panel_opacity", 0.90) or 0.90)))
        bg_alpha = max(24, int(round(255 * op)))
        pinned = bool(cfg.get("pinned_open", False))
        tabs = self._tabs(side)
        active_tab = self._active_tab(side)
        accent_rgb = _hex_to_rgb(cfg.get("guide_color", "#38bdf8"), (56, 189, 248))
        count = len(st["widgets_hosted"])
        max_scroll = max(0, st["content_h"] - st["body_h"])

        active_rsz = bool(st["hover_resize"] or st["is_resizing"])
        sig = (
            dx, dy, dw, dh, p_style, bg_alpha, pinned, accent_rgb,
            st["hover_btn"], bool(st["hover_resize"]), bool(st["is_resizing"]),
            count, st["scroll_y"], max_scroll, side, active_tab["id"], cfg.get('panel_color',''),
            tuple((tab["id"], tab["name"], tab["color"]) for tab in tabs),
        )
        if not force and st["drawer_sig"] == sig:
            return
        st["drawer_sig"] = sig

        rad = max(12, int(round(20*s)))
        st['drawer_radius'] = rad

        surf = Image.new("RGBA", (dw, dh), (0, 0, 0, 0))
        d = ImageDraw.Draw(surf, "RGBA")
        # Keep outermost pixels along the inner resize strip non-zero alpha so Win32 hit-tests them cleanly
        hit_strip = [max(0, dw - 4), 0, dw - 1, dh - 1] if side == "left" else [0, 0, min(dw - 1, 3), dh - 1]
        d.rectangle(hit_strip, fill=(0, 0, 0, 3))
        # Full-height vertical sidebar: flush flat against outer monitor edge, rounded on inner edge
        box_rect = [-rad, 0, dw - 2, dh - 1] if side == "left" else [1, 0, dw - 1 + rad, dh - 1]
        color = cfg.get('panel_color', '')
        panel_rgb = tuple(round(c*.55) for c in _hex_to_rgb(color)) if color else None
        paint_surface(surf, box_rect, rad, p_style, bg_alpha, color=panel_rgb, panel=True)

        # Header content
        hdr_h = st["header_h"]
        pad_x = st["pad_x"]
        cy_h = int(round(19*s)) if len(tabs) > 1 else hdr_h//2

        # Header action buttons: [Pin] [Gear] [Close]
        btn_s = max(28, int(round(30*s)))
        bgap = max(5, int(round(6*s)))
        cx2 = dw - pad_x
        cx1 = cx2 - btn_s
        by1 = cy_h - btn_s // 2
        by2 = by1 + btn_s
        gx2 = cx1 - bgap
        gx1 = gx2 - btn_s
        px2 = gx1 - bgap
        px1 = px2 - btn_s

        st["close_rect"] = (cx1, by1, cx2, by2)
        st["gear_rect"] = (gx1, by1, gx2, by2)
        st["pin_rect"] = (px1, by1, px2, by2)

        subtitle = f"{count} widget" if count == 1 else f"{count} widgets"
        if len(tabs) > 1:
            subtitle = active_tab["name"]
        if st["is_resizing"]:
            subtitle += f" · {int(round(dw/s))} px"
        f_sub = resolve_styled_font("Segoe UI", max(9, int(round(10*s))))
        available = max(24, px1-pad_x-int(round(8*s)))
        while len(subtitle) > 1 and d.textlength(subtitle, font=f_sub) > available:
            subtitle = subtitle[:-2].rstrip()+"…"
        d.text((pad_x, cy_h), subtitle, fill=(148, 163, 184, 235), font=f_sub, anchor="lm")

        icon_size = max(16, int(round(18*s)))
        for name in ("pin", "gear", "close"):
            rect = st[f"{name}_rect"]
            hovered = st["hover_btn"] == name
            selected = name == "pin" and pinned
            color = (226, 232, 240, 235)
            if hovered or selected:
                rgb = (248, 113, 113) if name == "close" else accent_rgb
                alpha_rounded_rect(surf, rect, radius=max(6, int(round(8*s))),
                                   fill=(*rgb, 46 if hovered else 32))
                color = (*rgb, 255)
            icon = _header_icon(name, icon_size, color)
            surf.alpha_composite(icon, (round((rect[0]+rect[2]-icon_size)/2),
                                       round((rect[1]+rect[3]-icon_size)/2)))

        st["tab_rects"] = []
        if len(tabs) > 1:
            gap = max(3, round(4*s))
            tab_w = (dw-2*pad_x-gap*(len(tabs)-1))/len(tabs)
            font = resolve_styled_font("Segoe UI", max(9, round(9*s)), bold=True)
            for index, tab in enumerate(tabs):
                left = round(pad_x+index*(tab_w+gap))
                rect = (left, round(38*s), round(left+tab_w), round(63*s))
                selected = tab["id"] == active_tab["id"]
                hovered = st["hover_btn"] == ("tab", tab["id"])
                rgb = _hex_to_rgb(tab["color"])
                alpha_rounded_rect(surf, rect, radius=max(5, round(7*s)),
                                   fill=(*rgb, 100 if selected else (55 if hovered else 22)))
                text = tab["name"]
                while len(text) > 1 and d.textlength(text, font=font) > tab_w-8*s:
                    text = text[:-2]+"…"
                d.text(((rect[0]+rect[2])/2, (rect[1]+rect[3])/2), text,
                       font=font, fill=(241, 245, 249, 255), anchor="mm")
                st["tab_rects"].append((rect, tab["id"]))

        st["scroll_rect"] = st["scroll_thumb_rect"] = (0, 0, 0, 0)
        if count == 0:
            f_empty = resolve_styled_font("Segoe UI", max(9, int(round(10 * s))), bold=False)
            d = ImageDraw.Draw(surf, "RGBA")
            d.text(
                (dw / 2.0, hdr_h + (dh - hdr_h) / 2.0),
                "Sin widgets asignados.\nAgrégales en Paneles Laterales.",
                fill=(148, 163, 184, 225), font=f_empty, anchor="mm", align="center",
            )
        elif max_scroll > 0:
            # Subtle vertical scroll thumb on inner edge
            track_y1 = hdr_h + st["pad_y"]
            track_y2 = dh - st["pad_y"]
            track_h = max(20, track_y2 - track_y1)
            thumb_h = min(track_h, max(int(round(32*s)), int(track_h * (st["body_h"] / max(1, st["content_h"])))))
            thumb_y = track_y1 + int((track_h - thumb_h) * (st["scroll_y"] / max(1, max_scroll)))
            sb_x = dw-pad_x+int(round(4*s)) if side == "left" else pad_x-int(round(8*s))
            thumb_w = max(3, int(round(4*s)))
            hit_pad = max(3, int(round(3*s)))
            st["scroll_rect"] = (sb_x-hit_pad, track_y1, sb_x+thumb_w+hit_pad, track_y2)
            st["scroll_thumb_rect"] = (sb_x, thumb_y, sb_x+thumb_w, thumb_y+thumb_h)
            thumb_color = (*accent_rgb, 215) if st["hover_btn"] == "scroll" else (148, 163, 184, 110)
            alpha_rounded_rect(surf, st["scroll_thumb_rect"], radius=max(2, thumb_w//2), fill=thumb_color)

        # Subtle centered vertical drag-grip pill on the inner edge for direct width resizing
        grip_h = int(round((54 if active_rsz else 40) * s))
        grip_w = max(3, int(round(4 * s)))
        grip_cx = (dw - max(5, pad_x // 2)) if side == "left" else max(5, pad_x // 2)
        grip_cy = hdr_h + max(grip_h, dh - hdr_h) // 2
        gx1 = max(2, min(dw - grip_w - 2, grip_cx - grip_w // 2))
        gy1 = max(hdr_h + 10, grip_cy - grip_h // 2)
        gy2 = min(dh - 10, gy1 + grip_h)
        if active_rsz and gy2 - gy1 >= 16:
            grip_col = (*accent_rgb, 240) if active_rsz else (203, 213, 225, 78)
            alpha_rounded_rect(surf, [gx1, gy1, gx1 + grip_w, gy2], radius=max(1, grip_w // 2), fill=grip_col)

        st["drawer_surf"] = surf
        if present:
            user32.SetWindowPos(hwnd, HWND_TOPMOST, dx, dy, dw, dh, SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW)
            self._present_drawer(side, dx, dy)

    def _apply_panel_z_order(self, side, visible_widgets=None):
        st = self._panels[side]
        d_hwnd = st["drawer_hwnd"]
        if not st["is_open"] or not d_hwnd:
            return
        if visible_widgets is None:
            visible_widgets = [
                self.manager.widgets[wid]
                for wid in st["widgets_hosted"]
                if self.manager.widgets.is_instantiated(wid)
            ]
        flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW
        if not user32.GetWindowLongW(d_hwnd, GWL_EXSTYLE) & WS_EX_TOPMOST:
            user32.SetWindowPos(d_hwnd, HWND_TOPMOST, 0, 0, 0, 0, flags)
        for w in visible_widgets:
            if w.window and w.window.winfo_exists() and not getattr(w, "_panel_sleeping", False):
                wh = w.top_hwnd or user32.GetAncestor(w.window.winfo_id(), 2) or w.window.winfo_id()
                if wh:
                    if not user32.IsWindowVisible(wh):
                        user32.ShowWindow(wh, SW_SHOWNOACTIVATE)
                    if not user32.GetWindowLongW(wh, GWL_EXSTYLE) & WS_EX_TOPMOST or is_hwnd_behind(wh, d_hwnd):
                        user32.SetWindowPos(wh, HWND_TOPMOST, 0, 0, 0, 0, flags)
                    w._last_z_state = ("panel_top", side)

    def sync_z_order(self):
        for side in ("left", "right"):
            st = self._panels[side]
            cfg = self._get_panel_cfg(side)
            if not bool(cfg.get("enabled", False)):
                continue
            if st["is_open"]:
                self._apply_panel_z_order(side)
            else:
                self._sync_guide(side)

    def trim_memory(self):
        for side in ("left", "right"):
            st = self._panels[side]
            if not st["is_open"]:
                st["drawer_sig"] = None

    def close(self):
        if self._closed:
            return
        self._closed = True
        for widget in self.manager.widgets.instantiated_values():
            self._detach_wheel(widget)
        for tag, command in self._wheel_bindings.values():
            try:
                self.root.unbind_class(tag, '<MouseWheel>')
                if command:
                    self.root.deletecommand(command)
            except tk.TclError:
                pass
        self._wheel_bindings.clear()
        for side in ("left", "right"):
            if self._relayout_jobs[side]:
                try:
                    self.root.after_cancel(self._relayout_jobs[side])
                except Exception:
                    pass
                self._relayout_jobs[side] = None
            self.close_panel(side, animate=False)
            self._hide_guide(side)
        if self._poll_job:
            try:
                self.root.after_cancel(self._poll_job)
            except Exception:
                pass
            self._poll_job = None
        hide_zone_preview_overlay()
