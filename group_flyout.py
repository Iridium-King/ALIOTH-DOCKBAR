import os
import math
import subprocess
import time
import uuid
import ctypes
from ctypes import wintypes
import tkinter as tk
from tkinter import simpledialog, filedialog, messagebox
from PIL import Image, ImageTk, ImageDraw, ImageFont, ImageFilter, ImageChops, ImageColor

import icon_extractor
from widget_appearance import paint_surface
from custom_menu import CustomMenu
from window_utils import (
    get_screen_metrics,
    FLYOUT_ANIM_STYLES,
    animate_window,
    cancel_window_animation,
    run_layered_open_animation,
    stop_layered_open_animation,
    set_tool_window,
    update_layered_pil,
    update_layered_pos_alpha,
    release_layered_surface,
    set_native_blur,
    flatten_pil_for_colorkey,
    alpha_rounded_rect,
    alpha_ellipse,
    alpha_line,
    resolve_styled_font,
    resolve_shortcut_target,
    open_file_location,
    copy_files_to_clipboard,
    copy_text_to_clipboard,
    share_path_via_email,
    show_file_properties,
    ask_styled_text,
)

user32 = ctypes.windll.user32
shell32 = ctypes.windll.shell32

class GroupFlyout:
    """
    macOS Stacks-style floating dark glass card for Dock groups.
    Renders rounded corners, translucent background, dynamic grid of items,
    vector close button, and reliable click-outside dismissal.
    """
    SHADOW_M = 16      # transparent margin around card for soft drop shadow
    CARET = 10         # pointer arrow toward the dock icon
    CARD_R = 18        # card corner radius
    ICON_SZ = 56
    ICON_SZ_HOVER = 62
    LONG_PRESS_SEC = 0.42
    DRAG_THRESHOLD_PX = 6

    def __init__(self, parent, group_item, item_rect, dock_pos="bottom", on_launch=None, on_group_modified=None, on_close=None, on_pick_child_icon=None, get_item_windows_fn=None, on_activate_window=None, on_close_windows=None, on_kill_process=None, is_locked_fn=None, config_mgr=None, refresh_windows_fn=None):
        self.parent = parent
        self.group_item = group_item
        self.item_rect = item_rect  # (x1, y1, x2, y2)
        self.dock_pos = dock_pos
        self.on_launch = on_launch
        self.on_group_modified = on_group_modified
        self.on_close = on_close
        self.on_pick_child_icon = on_pick_child_icon
        self.get_item_windows_fn = get_item_windows_fn
        self.refresh_windows_fn = refresh_windows_fn
        self.on_activate_window = on_activate_window
        self.on_close_windows = on_close_windows
        self.on_kill_process = on_kill_process
        self.is_locked_fn = is_locked_fn
        self.config_mgr = config_mgr

        self.window = None
        self.canvas = None
        self.transparent_key = "#010203"
        self.hovered_idx = -1
        self.hovered_action = None
        self.item_boxes = []     # [(x1, y1, x2, y2, sub_item), ...]
        self.action_boxes = []   # [(x1, y1, x2, y2, action_name), ...]
        self.photo_ref = None
        self.child_icons = {}    # id -> PIL.Image (128x128)
        self._icon_variants = {}
        self._bg_cache = None
        self._font_cache = {}
        self.win_x = 0
        self.win_y = 0
        self.caret_side = "bottom"
        self.caret_pos = 120
        self.opened_time = 0
        self.mouse_was_released = False
        self.esc_was_released = False
        self._check_job = None
        self._fade_job = None
        self._refresh_job = None
        self._open_anim_job = None
        self._anim_snapshot = None
        self.active_menu = None
        self.modal_open = False

        # Drag-and-reorder & long-click guard state
        self.press_x = 0
        self.press_y = 0
        self.press_time = 0.0
        self.pressed_idx = -1
        self.pressed_action = None
        self.is_dragging = False
        self.drag_x = 0
        self.drag_y = 0
        self.drag_target_idx = -1
        self.first_row = 0

        self._load_icons()
        self._calculate_dimensions()
        self._create_window()

    def _get_items_list(self):
        if "items" not in self.group_item and "children" in self.group_item:
            self.group_item["items"] = self.group_item["children"]
        elif "items" not in self.group_item:
            self.group_item["items"] = []
        return self.group_item["items"]

    def _font(self, key):
        cache = getattr(self, "_font_cache", None)
        if cache is None:
            cache = self._font_cache = {}
        f = cache.get(key)
        if f is None:
            spec = {
                "title": ("segoeuib.ttf", 14),
                "pill": ("segoeuib.ttf", 10),
                "item": ("segoeui.ttf", 11),
                "btn": ("segoeuib.ttf", 11),
                "tip": ("segoeuib.ttf", 11),
                "empty": ("segoeui.ttf", 12),
            }[key]
            try:
                f = ImageFont.truetype(spec[0], spec[1])
            except Exception:
                f = ImageFont.load_default()
            cache[key] = f
        return f

    def _folder_option(self, key, default):
        return self.config_mgr.get("appearance", key, default) if self.config_mgr else default

    def _folder_number(self, key, default, low, high):
        try:
            return max(low, min(high, float(self._folder_option(key, default))))
        except (ValueError, TypeError, OverflowError):
            return default

    def _folder_color(self, key, default):
        try:
            rgb = ImageColor.getrgb(self._folder_option(key, default))
            return rgb if len(rgb) == 3 else ImageColor.getrgb(default)
        except (ValueError, TypeError, AttributeError):
            return ImageColor.getrgb(default)

    def _group_icon_options(self):
        config = getattr(self, "config_mgr", None)
        appearance = config.data.get("appearance", {}) if config else {}
        return {key: value for key, value in appearance.items() if key.startswith("folder_group_")}

    def _load_icons(self):
        items = self._get_items_list()
        self.child_icons.clear()
        self._icon_variants = {}
        self._folder_icon_options = self._group_icon_options()
        for it in items:
            it_id = it.get("id")
            try:
                self.child_icons[it_id] = icon_extractor.get_or_create_icon(
                    it, size=128, appearance=self._folder_icon_options)
            except Exception:
                self.child_icons[it_id] = None
        self._bg_cache = None

    def _icon_sizes(self):
        cfg = getattr(self, "config_mgr", None)
        if cfg is None:
            return self.ICON_SZ, self.ICON_SZ_HOVER
        try:
            sz = max(32, min(96, int(cfg.get("appearance", "folder_icon_size", self.ICON_SZ) or self.ICON_SZ)))
        except Exception:
            sz = self.ICON_SZ
        hov = min(108, sz + max(4, round(sz * 0.11)))
        return sz, hov

    def _icon_variant(self, it_id, size):
        """Returns (icon, shadow) pair resized once and cached (keeps hover redraws cheap)."""
        key = (it_id, size)
        v = self._icon_variants.get(key)
        if v is None:
            src = self.child_icons.get(it_id)
            if src is None and it_id not in self.child_icons:
                item = next((it for it in self._get_items_list() if it.get('id') == it_id), None)
                if item is not None:
                    src = icon_extractor.get_or_create_icon(
                        item, size=128, appearance=self._group_icon_options())
                    self.child_icons[it_id] = src
            if src is None:
                return None, None
            source = src if src.mode == "RGBA" else src.convert("RGBA")
            ic = source.resize((size, size), Image.Resampling.LANCZOS)
            pad = 8
            sh = Image.new("RGBA", (size + pad * 2, size + pad * 2), (0, 0, 0, 0))
            alpha = ic.getchannel("A").point(lambda a: int(a * 0.42))
            black = Image.new("RGBA", (size, size), (0, 0, 0, 255))
            black.putalpha(alpha)
            sh.alpha_composite(black, (pad, pad + 3))
            sh = sh.filter(ImageFilter.GaussianBlur(4))
            v = (ic, sh)
            self._icon_variants[key] = v
            base_sz, hov_sz = self._icon_sizes()
            if (it_id, base_sz) in self._icon_variants and (it_id, hov_sz) in self._icon_variants:
                self.child_icons.pop(it_id, None)
        return v

    def _label_style(self):
        cfg = self.config_mgr
        if cfg is None:
            return True, "Segoe UI", 11, False, False, (218, 226, 238)
        show_labels = bool(cfg.get("appearance", "folder_show_labels", True))
        fam = cfg.get("appearance", "folder_label_font_family", "Segoe UI") or "Segoe UI"
        try:
            fsz = max(8, min(28, int(cfg.get("appearance", "folder_label_font_size", 11) or 11)))
        except Exception:
            fsz = 11
        bold = bool(cfg.get("appearance", "folder_label_bold", False))
        italic = bool(cfg.get("appearance", "folder_label_italic", False))
        fg_hex = str(cfg.get("appearance", "folder_label_fg", "#dae2ee") or "#dae2ee").strip().lstrip("#")
        fg_rgb = (218, 226, 238)
        try:
            if len(fg_hex) == 3:
                fg_hex = "".join(c * 2 for c in fg_hex)
            if len(fg_hex) == 6:
                fg_rgb = tuple(int(fg_hex[i:i+2], 16) for i in (0, 2, 4))
        except Exception:
            pass
        return show_labels, fam, fsz, bold, italic, fg_rgb

    def _calculate_dimensions(self):
        items = self._get_items_list()
        n = len(items)
        if n <= 4:
            self.cols = max(1, n)
        elif n <= 8:
            self.cols = 4
        elif n <= 15:
            self.cols = 5
        else:
            self.cols = 6
        icon_sz, _icon_hov = self._icon_sizes()
        self._last_icon_sz = icon_sz
        show_labels, _fam, fsz, _bold, _italic, _fg = self._label_style()
        line_step = max(13, int(fsz * 1.28))
        label_lines = int(self._folder_number("folder_label_lines", 2, 1, 4))
        if show_labels:
            label_gap = int(self._folder_number("folder_label_gap", 0, 0, 30)) or max(9, int(fsz * 0.75))
            label_width = int(self._folder_number("folder_label_width", 0, 0, 260))
            self.cell_w = max(icon_sz + 24, label_width) if label_width else max(108, icon_sz + 48, 76 + fsz * 3, int(fsz * 5.6))
            self.cell_h = max(106, 11 + icon_sz + label_gap + int(line_step * (label_lines - .2)) + 12)
        else:
            self.cell_w = max(72, icon_sz + 36)
            self.cell_h = max(64, icon_sz + 24)
        self.pad_x = 14
        self.pad_top = 14
        self.footer_h = 38
        self.pad_bottom = 10

        ix1, iy1, ix2, iy2 = self.item_rect
        self.screen = get_screen_metrics(point=(
            self.parent.winfo_rootx() + (ix1 + ix2) // 2,
            self.parent.winfo_rooty() + (iy1 + iy2) // 2,
        ))
        available_w = max(1, self.screen["work_w"] - self.SHADOW_M * 2 - 8)
        grid_w = max(1, available_w - self.pad_x * 2)
        self.cell_w = min(self.cell_w, grid_w)
        self.cols = max(1, min(self.cols, grid_w // self.cell_w))
        self.rows = max(1, math.ceil(max(1, n) / self.cols))
        chrome_h = self.pad_top + self.footer_h + self.pad_bottom
        grid_h = self.screen["work_h"] - self.SHADOW_M * 2 - chrome_h - 8
        self.visible_rows = max(1, min(self.rows, grid_h // self.cell_h))
        self.first_row = min(self.first_row, self.rows - self.visible_rows)
        self.card_w = min(available_w, max(210, self.cols * self.cell_w + self.pad_x * 2))
        self.card_h = chrome_h + self.visible_rows * self.cell_h
        self.win_w = self.card_w + self.SHADOW_M * 2
        self.win_h = self.card_h + self.SHADOW_M * 2
        self._bg_cache = None

    def refresh_style(self):
        if not self.window or not self.window.winfo_exists():
            return
        self._stop_open_animation(render_final=False)
        if self._group_icon_options() != self._folder_icon_options:
            self._load_icons()
        cur_icon_sz, _ = self._icon_sizes()
        if getattr(self, "_last_icon_sz", None) != cur_icon_sz:
            self._icon_variants = {}
        self._calculate_dimensions()
        self._apply_geometry()
        self._render()

    def _compute_geometry(self):
        """Positions the card so its caret points at the dock icon, clamped to screen."""
        parent_x = self.parent.winfo_rootx()
        parent_y = self.parent.winfo_rooty()
        ix1, iy1, ix2, iy2 = self.item_rect
        s_ix1, s_ix2 = parent_x + ix1, parent_x + ix2
        s_iy1, s_iy2 = parent_y + iy1, parent_y + iy2
        icx = (s_ix1 + s_ix2) // 2
        icy = (s_iy1 + s_iy2) // 2
        M, C = self.SHADOW_M, self.CARET
        gap = 6

        pos = self.dock_pos if self.dock_pos in ("top", "bottom", "left", "right") else "bottom"
        if pos == "bottom":
            x = icx - self.win_w // 2
            y = s_iy1 - gap - C - M - self.card_h
        elif pos == "top":
            x = icx - self.win_w // 2
            y = s_iy2 + gap + C - M
        elif pos == "left":
            x = s_ix2 + gap + C - M
            y = icy - self.win_h // 2
        else:
            x = s_ix1 - gap - C - M - self.card_w
            y = icy - self.win_h // 2

        x = max(self.screen["work_left"] + 4, min(self.screen["work_right"] - self.win_w - 4, x))
        y = max(self.screen["work_top"] + 4, min(self.screen["work_bottom"] - self.win_h - 4, y))
        self.win_x, self.win_y = int(x), int(y)
        self.caret_side = pos
        lo = M + self.CARD_R + C
        if pos in ("top", "bottom"):
            self.caret_pos = max(lo, min(self.win_w - lo, icx - self.win_x))
        else:
            self.caret_pos = max(lo, min(self.win_h - lo, icy - self.win_y))

    def _apply_geometry(self):
        self._compute_geometry()
        if self.window and self.window.winfo_exists():
            self.window.geometry(f"{self.win_w}x{self.win_h}+{self.win_x}+{self.win_y}")
            if self.canvas:
                self.canvas.config(width=self.win_w, height=self.win_h)

    def _create_window(self):
        self.opened_time = time.time()
        self.mouse_was_released = False
        self._fade_step = 0
        self._revealed_once = False

        self.window = tk.Toplevel(self.parent)
        self._start_hidden = (self.window.state() == "withdrawn")
        self.window.withdraw()
        self.window.overrideredirect(True)
        self.window.attributes("-topmost", True)
        self.window.config(bg=self.transparent_key)

        self._compute_geometry()
        self.window.geometry(f"{self.win_w}x{self.win_h}+{self.win_x}+{self.win_y}")
        self.top_hwnd = set_tool_window(self.window, owner_hwnd=self.parent.winfo_id(), layered=True, no_activate=True)

        self.canvas = tk.Canvas(
            self.window,
            width=self.win_w,
            height=self.win_h,
            bg=self.transparent_key,
            highlightthickness=0,
            bd=0
        )
        self.canvas.pack(fill=tk.BOTH, expand=True)

        self.canvas.bind("<Motion>", self._on_motion)
        self.canvas.bind("<Leave>", self._on_leave)
        self.canvas.bind("<Button-1>", self._on_press)
        self.canvas.bind("<B1-Motion>", self._on_drag)
        self.canvas.bind("<ButtonRelease-1>", self._on_release)
        self.canvas.bind("<Button-3>", self._on_right_click)
        self.canvas.bind("<MouseWheel>", self._on_wheel)

        self.window.bind("<Escape>", lambda e: self.close())
        self.window.bind("<Destroy>", self._on_window_destroyed, add="+")

        self.window.update_idletasks()
        self.esc_was_released = False
        self._run_fade_in()
        self._check_click_outside()

    def _bg_opacity(self):
        cfg = getattr(self, "config_mgr", None)
        if cfg is None:
            return 0.92
        try:
            raw = cfg.get("appearance", "folder_bg_opacity", 0.92)
            return max(0.0, min(1.0, float(0.92 if raw is None else raw)))
        except Exception:
            return 0.92

    _ANIM_STYLES = FLYOUT_ANIM_STYLES

    def _open_animation_style(self):
        cfg = getattr(self, "config_mgr", None)
        if cfg is None:
            return "despliegue"
        try:
            style = str(cfg.get("appearance", "folder_open_animation", "despliegue") or "despliegue").strip().lower()
        except Exception:
            style = "despliegue"
        return style if style in self._ANIM_STYLES else "despliegue"

    def _open_animation_speed(self):
        cfg = getattr(self, "config_mgr", None)
        if cfg is None:
            return 1.0
        try:
            raw = cfg.get("appearance", "folder_open_anim_speed", 1.0)
            return max(0.3, min(2.5, float(1.0 if raw is None else raw)))
        except Exception:
            return 1.0

    def _stop_open_animation(self, render_final=False):
        stop_layered_open_animation(self, render_final_fn=(self._render if render_final else None))

    def _run_fade_in(self):
        M = self.SHADOW_M
        w, h = self.win_w, self.win_h
        side = self.caret_side
        if side == "bottom":
            anchor_local = (float(self.caret_pos), float(h - M))
        elif side == "top":
            anchor_local = (float(self.caret_pos), float(M))
        elif side == "left":
            anchor_local = (float(M), float(self.caret_pos))
        else:
            anchor_local = (float(w - M), float(self.caret_pos))

        def _prep_cascade():
            self._build_background()
            icon_sz, _ = self._icon_sizes()
            for child in self._get_items_list():
                self._icon_variant(child.get("id"), icon_sz)

        run_layered_open_animation(
            self,
            style=self._open_animation_style(),
            speed=self._open_animation_speed(),
            win_x=self.win_x,
            win_y=self.win_y,
            win_w=w,
            win_h=h,
            side=side,
            anchor_local=anchor_local,
            compose_fn=self._compose_frame,
            present_frame_fn=self._present_frame,
            present_pos_alpha_fn=self._present_pos_alpha,
            render_final_fn=self._render,
            glow_bbox=[M, M, w - M - 1, h - M - 1],
            glow_radius=self.CARD_R,
            prepare_cascade_fn=_prep_cascade,
        )

    def _check_click_outside(self):
        if getattr(self, "_closing", False) or not self.window or not self.window.winfo_exists():
            return

        now = time.time()
        menu_or_modal = CustomMenu.has_active_menu() or self.modal_open
        esc_down = bool(user32.GetAsyncKeyState(0x1B) & 0x8000)
        if menu_or_modal:
            self.esc_was_released = False
            self.mouse_was_released = False
        elif not esc_down:
            self.esc_was_released = True
        elif self.esc_was_released and (now - self.opened_time > 0.15):
            self.close()
            return

        l_down = bool(user32.GetAsyncKeyState(0x01) & 0x8000)
        r_down = bool(user32.GetAsyncKeyState(0x02) & 0x8000)

        if not menu_or_modal and not l_down and not r_down:
            self.mouse_was_released = True

        if self.mouse_was_released and not self.is_dragging and (now - self.opened_time > 0.2) and not menu_or_modal:
            if l_down or r_down:
                pt = wintypes.POINT()
                user32.GetCursorPos(ctypes.byref(pt))
                M = self.SHADOW_M
                inside = (self.win_x + M - 4 <= pt.x <= self.win_x + self.win_w - M + 4
                          and self.win_y + M - 4 <= pt.y <= self.win_y + self.win_h - M + 4)
                if not inside:
                    self.close()
                    return

        self._check_job = self.parent.after(40, self._check_click_outside)

    # ------------------------------------------------------------------
    # Rendering
    # ------------------------------------------------------------------
    def _build_background(self):
        """Static layer: soft outer shadow + gradient glass card with directional caret. Cached per layout."""
        w, h = self.win_w, self.win_h
        M, C, R = self.SHADOW_M, self.CARET, self.CARD_R
        bg_opacity = self._bg_opacity()
        style = self._folder_option('folder_panel_style', 'default')
        key = (w, h, self.caret_side, self.caret_pos, round(bg_opacity, 3), style)
        if self._bg_cache is not None and self._bg_cache[0] == key:
            return self._bg_cache[1]

        ss = 2
        W, H = w * ss, h * ss
        cx1, cy1, cx2, cy2 = M * ss, M * ss, (w - M) * ss, (h - M) * ss
        cp = self.caret_pos * ss
        c = C * ss

        # Card + caret silhouette mask
        mask = Image.new("L", (W, H), 0)
        md = ImageDraw.Draw(mask)
        md.rounded_rectangle([cx1, cy1, cx2 - 1, cy2 - 1], radius=R * ss, fill=255)
        side = self.caret_side
        if side == "bottom":
            md.polygon([(cp - c * 1.3, cy2 - 2), (cp + c * 1.3, cy2 - 2), (cp, cy2 + c)], fill=255)
        elif side == "top":
            md.polygon([(cp - c * 1.3, cy1 + 2), (cp + c * 1.3, cy1 + 2), (cp, cy1 - c)], fill=255)
        elif side == "left":
            md.polygon([(cx1 + 2, cp - c * 1.3), (cx1 + 2, cp + c * 1.3), (cx1 - c, cp)], fill=255)
        else:
            md.polygon([(cx2 - 2, cp - c * 1.3), (cx2 - 2, cp + c * 1.3), (cx2 + c, cp)], fill=255)

        if style == 'liquid_glass':
            background = Image.new('RGBA', (w, h))
            paint_surface(background, (0, 0, w-1, h-1), 0, style, max(4, round(bg_opacity*255)))
            background.putalpha(mask.resize((w, h), Image.Resampling.LANCZOS).point(lambda value: round(value*max(4, round(bg_opacity*255))/255)))
            self._bg_cache = (key, background)
            return background

        # Soft outer drop shadow computed at 1x (4x smaller/faster blur, never muddies transparent card interior)
        shadow = None
        if bg_opacity > 0.02:
            mask_1x = mask.resize((w, h), Image.Resampling.BILINEAR)
            sh_scale = 0.55 * (0.18 + 0.82 * bg_opacity)
            sh_alpha = mask_1x.point(lambda a: int(a * sh_scale))
            shadow = Image.new("RGBA", (w, h), (0, 0, 0, 0))
            shadow.putalpha(sh_alpha)
            shadow = shadow.transform((w, h), Image.AFFINE, (1, 0, 0, 0, 1, -5), resample=Image.Resampling.BILINEAR)
            shadow = shadow.filter(ImageFilter.GaussianBlur(7))
            outside_a = ImageChops.subtract(shadow.getchannel("A"), mask_1x)
            shadow.putalpha(outside_a)
            del mask_1x, sh_alpha, outside_a

        # Vertical gradient glass fill (alpha floor 4 keeps transparent surface hit-testable on Win32)
        card_alpha = max(4, int(round(255 * bg_opacity)))
        grad = Image.new("RGBA", (1, H))
        top_c, bot_c = (34, 39, 53), (16, 19, 27)
        for y in range(H):
            t = y / max(1, H - 1)
            grad.putpixel((0, y), (
                int(top_c[0] + (bot_c[0] - top_c[0]) * t),
                int(top_c[1] + (bot_c[1] - top_c[1]) * t),
                int(top_c[2] + (bot_c[2] - top_c[2]) * t),
                card_alpha,
            ))
        grad = grad.resize((W, H), Image.Resampling.NEAREST)
        card = Image.new("RGBA", (W, H), (0, 0, 0, 0))
        card.paste(grad, (0, 0), mask)
        del grad, mask, md
        card_1x = card.resize((w, h), Image.Resampling.LANCZOS)
        del card

        if shadow is not None:
            bg = Image.alpha_composite(shadow, card_1x)
            del shadow, card_1x
        else:
            bg = card_1x

        # Minimalist layout: subtle footer divider only
        ox = M
        footer_y = h - M - self.footer_h - self.pad_bottom + 8
        div_a = max(10, int(round(24 * (0.25 + 0.75 * bg_opacity))))
        alpha_line(bg, [(ox + self.pad_x, footer_y - 7), (w - M - self.pad_x, footer_y - 7)], fill=(255, 255, 255, div_a), width=1)

        self._bg_cache = (key, bg)
        return bg

    @staticmethod
    def _wrap_label(draw, text, font, max_w, max_lines=2):
        words = text.replace("_", "_\u200b").split()
        lines, cur = [], ""
        tokens = []
        for wd in words:
            if draw.textlength(wd, font=font) <= max_w:
                tokens.append(wd)
            else:
                chunk = ""
                for ch in wd:
                    if draw.textlength(chunk + ch, font=font) > max_w and chunk:
                        tokens.append(chunk)
                        chunk = ch
                    else:
                        chunk += ch
                if chunk:
                    tokens.append(chunk)
        for tk_ in tokens:
            cand = (cur + " " + tk_).strip() if cur else tk_
            if draw.textlength(cand, font=font) <= max_w:
                cur = cand
            else:
                if cur:
                    lines.append(cur)
                cur = tk_
        if cur:
            lines.append(cur)
        lines = [ln.replace("\u200b", "") for ln in lines]
        truncated = len(lines) > max_lines
        lines = lines[:max_lines]
        if truncated:
            last = lines[-1]
            while last and draw.textlength(last + "…", font=font) > max_w:
                last = last[:-1]
            lines[-1] = last + "…"
        return lines, truncated

    def _render(self, alpha_mult=1.0, rise=0):
        if getattr(self, "_closing", False) or not self.window or not self.window.winfo_exists():
            return

    def _compose_frame(self, alpha_mult=1.0, rise=0, cascade_t=None):
        w, h = self.win_w, self.win_h
        M = self.SHADOW_M
        ox, oy = M, M
        composite = self._build_background().copy()
        if cascade_t is not None and cascade_t < 0.42:
            bg_fade = max(0.05, min(1.0, cascade_t / 0.42))
            composite.putalpha(composite.getchannel("A").point(lambda v, f=bg_fade: int(v * f)))
        draw = ImageDraw.Draw(composite)
        show_labels, lbl_fam, lbl_sz, lbl_bold, lbl_italic, lbl_rgb = self._label_style()
        icon_sz, icon_sz_hover = self._icon_sizes()
        item_font = resolve_styled_font(lbl_fam, lbl_sz, bold=lbl_bold, italic=lbl_italic)
        line_step = max(13, int(lbl_sz * 1.28))
        btn_font = self._font("btn")
        tip_font = item_font
        label_lines = int(self._folder_number("folder_label_lines", 2, 1, 4))
        label_align = self._folder_option("folder_label_align", "center")
        show_tooltips = bool(self._folder_option("folder_show_tooltips", True))
        items = self._get_items_list()

        self.action_boxes = []

        # Grid (centered inside card)
        self.item_boxes = []
        grid_top = oy + self.pad_top
        grid_w = self.cols * self.cell_w
        gx0 = ox + (self.card_w - grid_w) // 2
        hovered_tip = None

        if items and cascade_t is None and self.refresh_windows_fn:
            self.refresh_windows_fn()

        if not items:
            draw.text((w / 2.0, grid_top + self.cell_h / 2.0 - 8), "Carpeta vacía", fill=(203, 213, 225, 235), font=self._font("empty"), anchor="mm")
            draw.text((w / 2.0, grid_top + self.cell_h / 2.0 + 12), "Clic derecho para añadir", fill=(148, 163, 184, 220), font=self._font("item"), anchor="mm")

        first = self.first_row * self.cols
        stop = min(len(items), first + self.visible_rows * self.cols)
        for idx in range(first, stop):
            child = items[idx]
            row, col = divmod(idx - first, self.cols)
            cx1 = gx0 + col * self.cell_w
            cy1 = grid_top + row * self.cell_h
            cx2, cy2 = cx1 + self.cell_w, cy1 + self.cell_h
            self.item_boxes.append((cx1, cy1, cx2, cy2, child))

            ip = 1.0
            if cascade_t is not None:
                stagger = min(0.54, (row + col) * 0.055)
                ip = max(0.0, min(1.0, (cascade_t - stagger) / 0.44))
                if ip <= 0.01:
                    continue

            is_drag_src = self.is_dragging and (idx == self.pressed_idx)
            is_drag_tgt = self.is_dragging and (idx == self.drag_target_idx) and (idx != self.pressed_idx)
            is_hov = (not self.is_dragging) and (idx == self.hovered_idx)
            if is_drag_tgt:
                alpha_rounded_rect(composite, [cx1 + 4, cy1 + 3, cx2 - 4, cy2 - 3], radius=14,
                                   fill=(59, 130, 246, 68), outline=(96, 165, 250, 235), width=2)
            elif is_hov:
                alpha_rounded_rect(composite, [cx1 + 4, cy1 + 3, cx2 - 4, cy2 - 3], radius=14,
                                   fill=(96, 165, 250, 46), outline=(147, 197, 253, 150), width=1)

            sz = icon_sz_hover if is_hov else icon_sz
            ic, sh = self._icon_variant(child.get("id"), sz)
            ix = cx1 + (self.cell_w - sz) // 2
            if show_labels:
                iy = cy1 + (8 if is_hov else 11)
            else:
                iy = cy1 + (self.cell_h - sz) // 2 - (2 if is_hov else 0)
            if cascade_t is not None:
                eased_ip = 1.0 - (1.0 - ip) ** 3
                pop_sc = 0.66 + 0.34 * (1.0 + 1.35 * ((ip - 1.0) ** 3) + 1.35 * ((ip - 1.0) ** 2))
                pop_sc = max(0.62, min(1.06, pop_sc))
                iy += (1.0 - eased_ip) * 14.0
                fade_ip = min(1.0, ip / 0.65)
                if ic is not None:
                    cur_sz = max(8, int(round(sz * pop_sc)))
                    ic_anim = ic.resize((cur_sz, cur_sz), Image.Resampling.BILINEAR) if cur_sz != sz else ic.copy()
                    if fade_ip < 0.995:
                        ic_anim.putalpha(ic_anim.getchannel("A").point(lambda a, f=fade_ip: int(a * f)))
                    dx_c = (sz - cur_sz) // 2
                    dy_c = (sz - cur_sz) // 2
                    composite.alpha_composite(ic_anim, (int(ix + dx_c), int(iy + dy_c)))
                    del ic_anim
            elif ic is not None:
                if is_drag_src:
                    ic_dim = ic.copy()
                    ic_dim.putalpha(ic_dim.getchannel("A").point(lambda a: int(a * 0.35)))
                    composite.alpha_composite(ic_dim, (int(ix), int(iy)))
                else:
                    composite.alpha_composite(sh, (int(ix - 8), int(iy - 8)))
                    composite.alpha_composite(ic, (int(ix), int(iy)))

            full = child.get("name", "App") or "App"
            truncated = False
            if show_labels:
                lines, truncated = self._wrap_label(draw, full, item_font, self.cell_w - 10, label_lines)
                label_gap = self._folder_number("folder_label_gap", 0, 0, 30) or max(9, int(lbl_sz * 0.75))
                ly = cy1 + 11 + icon_sz + label_gap
                if cascade_t is not None:
                    ly += (1.0 - (1.0 - (1.0 - ip) ** 3)) * 8.0
                    lbl_a = int(round(255 * min(1.0, ip / 0.72)))
                    col_txt = (*lbl_rgb, lbl_a)
                else:
                    col_txt = (148, 163, 184, 210) if is_drag_src else (*lbl_rgb, 255)
                label_x, anchor = ((cx1 + 5, "lm") if label_align == "left" else
                                   (cx2 - 5, "rm") if label_align == "right" else ((cx1 + cx2) / 2, "mm"))
                for li, ln in enumerate(lines):
                    draw.text((label_x, ly + li * line_step), ln, fill=col_txt, font=item_font, anchor=anchor)

            # Subtle running-app indicator dot below cell when open
            if self.get_item_windows_fn and cascade_t is None:
                try:
                    wins, _ = self.get_item_windows_fn(child)
                    if wins:
                        dcx = int((cx1 + cx2) // 2)
                        dcy = int(cy2 - 3 if show_labels else cy2 - 5)
                        alpha_ellipse(composite, [dcx - 3, dcy - 3, dcx + 3, dcy + 3], fill=(96, 165, 250, 245), outline=(255, 255, 255, 190), width=1)
                except Exception:
                    pass

            if is_hov and show_tooltips and (truncated or not show_labels) and not self.is_dragging:
                hovered_tip = (cx1, cy1, cx2, cy2, full)

        # Keep the footer visible while the grid scrolls.
        footer_y = h - M - self.footer_h - self.pad_bottom + 8
        scrollable = self.rows > self.visible_rows
        btn_w = min(136, self.card_w - self.pad_x * 2 - (60 if scrollable else 0))
        bh = 28
        bx1 = ox + (self.card_w - btn_w) // 2
        bx2 = bx1 + btn_w
        by1, by2 = footer_y, footer_y + bh
        self.action_boxes.append((bx1, by1, bx2, by2, "unpack"))

        hov = (self.hovered_action == "unpack")
        fill = (239, 68, 68, 155) if hov else (255, 255, 255, 16)
        outl = (252, 165, 165, 225) if hov else (255, 255, 255, 38)
        alpha_rounded_rect(composite, [bx1, by1, bx2, by2], radius=9, fill=fill, outline=outl, width=1)
        txt_col = (255, 255, 255, 255) if hov else (220, 228, 240, 255)
        label = "Desagrupar"
        tw = draw.textlength(label, font=btn_font)
        gw = 14
        sx = (bx1 + bx2) / 2.0 - (tw + gw) / 2.0
        cy = (by1 + by2) / 2.0
        alpha_rounded_rect(composite, [sx, cy - 4, sx + 4, cy], radius=1, fill=txt_col)
        alpha_rounded_rect(composite, [sx + 6, cy - 4, sx + 10, cy], radius=1, fill=txt_col)
        alpha_rounded_rect(composite, [sx, cy + 2, sx + 4, cy + 6], radius=1, fill=txt_col)
        alpha_rounded_rect(composite, [sx + 6, cy + 2, sx + 10, cy + 6], radius=1, fill=txt_col)
        draw.text((sx + gw, cy), label, fill=txt_col, font=btn_font, anchor="lm")

        if scrollable:
            for action, left, glyph, enabled in (
                ("previous", bx1 - 30, "‹", self.first_row > 0),
                ("next", bx2 + 4, "›", self.first_row + self.visible_rows < self.rows),
            ):
                right = left + 26
                if enabled:
                    self.action_boxes.append((left, by1, right, by2, action))
                fill = (96, 165, 250, 68) if self.hovered_action == action else (255, 255, 255, 16)
                alpha_rounded_rect(composite, [left, by1, right, by2], radius=9, fill=fill)
                color = (240, 246, 255, 255) if enabled else (148, 163, 184, 128)
                draw.text(((left + right) / 2, cy), glyph, font=btn_font, fill=color, anchor="mm")

        # Floating lifted icon under cursor while drag-reordering
        if self.is_dragging and 0 <= self.pressed_idx < len(items):
            drag_child = items[self.pressed_idx]
            ic, sh = self._icon_variant(drag_child.get("id"), icon_sz_hover)
            if ic is not None:
                fx = max(4, min(w - icon_sz_hover - 4, int(self.drag_x - icon_sz_hover // 2)))
                fy = max(4, min(h - icon_sz_hover - 4, int(self.drag_y - icon_sz_hover // 2)))
                ghost = ic.copy()
                ghost.putalpha(ghost.getchannel("A").point(lambda a: int(a * 0.84)))
                composite.alpha_composite(sh, (fx - 8, fy - 8))
                composite.alpha_composite(ghost, (fx, fy))

        # Tooltip for truncated names (floats cleanly above hovered cell / top rim without touching labels!)
        if hovered_tip and not self.is_dragging:
            hx1, hy1, hx2, hy2, full = hovered_tip
            tip_lines, _ = self._wrap_label(draw, full, tip_font, max(32, min(560, w - 40)),
                                            max_lines=max(1, (h - 28) // line_step))
            tw = max((draw.textlength(line, font=tip_font) for line in tip_lines), default=0) + 20
            th = len(tip_lines) * line_step + 12
            hcx = (hx1 + hx2) // 2
            tx1 = max(6, min(w - tw - 6, hcx - tw // 2))
            ty1 = max(4, min(h - th - 4, hy1 - th + 6))
            bg_rgb = self._folder_color("folder_tooltip_bg", "#080a10")
            fg_rgb = self._folder_color("folder_tooltip_fg", "#ffffff")
            border_rgb = self._folder_color("folder_tooltip_border", "#60a5fa")
            tip_alpha = round(255 * self._folder_number("folder_tooltip_opacity", .99, 0, 1))
            tip_radius = int(self._folder_number("folder_tooltip_radius", 9, 4, 24))
            alpha_rounded_rect(composite, (tx1, ty1, tx1 + tw, ty1 + th), radius=tip_radius,
                               fill=(*bg_rgb, tip_alpha), outline=(*border_rgb, min(210, tip_alpha)), width=1)
            for li, line in enumerate(tip_lines):
                draw.text((tx1 + tw / 2, ty1 + 6 + line_step * (li + .5)), line,
                          fill=(*fg_rgb, 255), font=tip_font, anchor="mm")

        if alpha_mult < 1.0 or rise:
            a = composite.getchannel("A").point(lambda v: int(v * alpha_mult))
            composite.putalpha(a)
            if rise:
                dy = rise if self.caret_side == "bottom" else (-rise if self.caret_side == "top" else 0)
                if 0 < dy < h:
                    shifted = Image.new("RGBA", composite.size, (0, 0, 0, 0))
                    shifted.alpha_composite(composite.crop((0, 0, w, h - dy)), (0, dy))
                    composite = shifted
                elif 0 < -dy < h:
                    shifted = Image.new("RGBA", composite.size, (0, 0, 0, 0))
                    shifted.alpha_composite(composite.crop((0, -dy, w, h)), (0, 0))
                    composite = shifted
        return composite

    def _reveal_layered_window(self, hwnd):
        if getattr(self, "_revealed_once", False):
            return
        self._revealed_once = True
        if not getattr(self, "_start_hidden", False):
            try:
                user32.SetWindowPos(hwnd, -1, 0, 0, 0, 0, 0x0001 | 0x0002 | 0x0010 | 0x0040)
            except Exception:
                pass

    def _present_pos_alpha(self, x, y, alpha=255):
        if getattr(self, "_closing", False) or not self.window or not self.window.winfo_exists():
            return False
        hwnd = getattr(self, "top_hwnd", None) or user32.GetAncestor(self.window.winfo_id(), 2) or self.window.winfo_id()
        ok = update_layered_pos_alpha(hwnd, x, y, alpha=alpha)
        if ok:
            self._reveal_layered_window(hwnd)
        return ok

    def _present_frame(self, composite, x=None, y=None, alpha=255):
        if getattr(self, "_closing", False) or not self.window or not self.window.winfo_exists():
            return False
        hwnd = getattr(self, "top_hwnd", None) or user32.GetAncestor(self.window.winfo_id(), 2) or self.window.winfo_id()
        px = self.win_x if x is None else x
        py = self.win_y if y is None else y
        if update_layered_pil(hwnd, px, py, composite, alpha=alpha):
            margin, caret, center = self.SHADOW_M, self.CARET, self.caret_pos
            left, top, right, bottom = margin, margin, self.win_w-margin, self.win_h-margin
            polygons = {
                'bottom': ((center-caret*1.3,bottom-1),(center+caret*1.3,bottom-1),(center,bottom+caret)),
                'top': ((center-caret*1.3,top+1),(center+caret*1.3,top+1),(center,top-caret)),
                'left': ((left+1,center-caret*1.3),(left+1,center+caret*1.3),(left-caret,center)),
                'right': ((right-1,center-caret*1.3),(right-1,center+caret*1.3),(right+caret,center)),
            }
            set_native_blur(hwnd, self._folder_option('folder_panel_style', 'default') == 'liquid_glass' and self._bg_opacity() > .02,
                            box=(left, top, right, bottom), radius=self.CARD_R, polygons=(polygons[self.caret_side],))
            self._reveal_layered_window(hwnd)
            return True
        if not getattr(self, "_revealed_once", False):
            self._revealed_once = True
            if not getattr(self, "_start_hidden", False):
                try:
                    self.window.deiconify()
                except Exception:
                    pass
        final_img = flatten_pil_for_colorkey(composite, (1, 2, 3))
        self.photo_ref = ImageTk.PhotoImage(final_img)
        self.canvas.delete("all")
        self.canvas.create_image(0, 0, anchor=tk.NW, image=self.photo_ref)
        return False

    def _render(self, alpha_mult=1.0, rise=0):
        if getattr(self, "_closing", False) or not self.window or not self.window.winfo_exists():
            return
        composite = self._compose_frame(alpha_mult=alpha_mult, rise=rise)
        self._present_frame(composite)

    def _on_motion(self, event):
        x, y = event.x, event.y
        new_hover = -1
        for idx, (x1, y1, x2, y2, child) in enumerate(self.item_boxes, self.first_row * self.cols):
            if x1 <= x <= x2 and y1 <= y <= y2:
                new_hover = idx
                break

        new_action = None
        for x1, y1, x2, y2, action in self.action_boxes:
            if x1 <= x <= x2 and y1 <= y <= y2:
                new_action = action
                break

        if new_hover != self.hovered_idx or new_action != self.hovered_action:
            self.hovered_idx = new_hover
            self.hovered_action = new_action
            if not getattr(self, "_open_anim_job", None):
                self._render()

    def _on_leave(self, event):
        if self.hovered_idx != -1 or self.hovered_action is not None:
            self.hovered_idx = -1
            self.hovered_action = None
            if not getattr(self, "_open_anim_job", None):
                self._render()

    def _scroll_rows(self, step):
        row = max(0, min(self.rows - self.visible_rows, self.first_row + step))
        if row == self.first_row:
            return
        self._stop_open_animation(render_final=False)
        self.first_row = row
        self.hovered_idx = -1
        self.hovered_action = None
        self.drag_target_idx = -1
        self._render()

    def _on_wheel(self, event):
        if event.delta and (self.pressed_idx < 0 or self.is_dragging):
            steps = max(1, abs(event.delta) // 120)
            self._scroll_rows(-steps if event.delta > 0 else steps)
            if self.is_dragging:
                self._on_drag(event)
        return "break"

    def _on_press(self, event):
        self._stop_open_animation(render_final=True)
        x, y = event.x, event.y
        self.press_x = x
        self.press_y = y
        self.press_time = time.monotonic()
        self.is_dragging = False
        self.drag_target_idx = -1
        self.pressed_action = None
        self.pressed_idx = -1

        for x1, y1, x2, y2, action in self.action_boxes:
            if x1 <= x <= x2 and y1 <= y <= y2:
                self.pressed_action = action
                return

        for idx, (x1, y1, x2, y2, _child) in enumerate(self.item_boxes, self.first_row * self.cols):
            if x1 <= x <= x2 and y1 <= y <= y2:
                self.pressed_idx = idx
                return

    def _on_drag(self, event):
        if self.pressed_idx < 0:
            return
        if self.is_locked_fn and self.is_locked_fn():
            return
        if not self.is_dragging:
            if math.hypot(event.x - self.press_x, event.y - self.press_y) <= self.DRAG_THRESHOLD_PX:
                return
            self.is_dragging = True

        self.drag_x = event.x
        self.drag_y = event.y
        best_idx = self.pressed_idx
        best_dist = float("inf")
        for idx, (x1, y1, x2, y2, _child) in enumerate(self.item_boxes, self.first_row * self.cols):
            cx, cy = (x1 + x2) * 0.5, (y1 + y2) * 0.5
            d = math.hypot(event.x - cx, event.y - cy)
            if d < best_dist:
                best_dist = d
                best_idx = idx
        self.drag_target_idx = best_idx
        self._render()

    def _on_release(self, event):
        held = time.monotonic() - self.press_time
        if self.is_dragging:
            src = self.pressed_idx
            dst = self.drag_target_idx
            self.is_dragging = False
            self.pressed_idx = -1
            self.drag_target_idx = -1
            self.pressed_action = None
            items = self._get_items_list()
            if 0 <= src < len(items) and 0 <= dst < len(items) and src != dst:
                moved = items.pop(src)
                items.insert(dst, moved)
                if self.on_group_modified:
                    self.on_group_modified()
            self._render()
            return

        src_idx = self.pressed_idx
        src_action = self.pressed_action
        self.pressed_idx = -1
        self.pressed_action = None
        self.drag_target_idx = -1

        # Guard: ignore long holds (>= LONG_PRESS_SEC) so accidental held clicks never launch
        if held >= self.LONG_PRESS_SEC:
            return

        x, y = event.x, event.y
        if src_action is not None:
            for x1, y1, x2, y2, action in self.action_boxes:
                if action == src_action and x1 <= x <= x2 and y1 <= y <= y2:
                    if action == "unpack":
                        self._unpack_group()
                    else:
                        self._scroll_rows(-1 if action == "previous" else 1)
                    return
            return

        src_idx -= self.first_row * self.cols
        if 0 <= src_idx < len(self.item_boxes):
            x1, y1, x2, y2, child = self.item_boxes[src_idx]
            if x1 <= x <= x2 and y1 <= y <= y2:
                self.close()
                if self.on_launch:
                    self.on_launch(child)

    def _activate_and_close(self, hwnd):
        self.close()
        if self.on_activate_window:
            self.on_activate_window(hwnd)

    def _close_child_windows(self, child):
        if self.on_close_windows:
            self.on_close_windows(child)
        if self.window and self.window.winfo_exists():
            self._schedule_refresh(300)

    def _kill_child_process(self, child):
        if self.on_kill_process:
            self.on_kill_process(child)
        if self.window and self.window.winfo_exists():
            self._schedule_refresh(280)

    def _schedule_refresh(self, delay):
        if self._refresh_job:
            self.parent.after_cancel(self._refresh_job)
        self._refresh_job = self.parent.after(delay, self._refresh)

    def _refresh(self):
        self._refresh_job = None
        self._render()

    def _on_right_click(self, event):
        self._stop_open_animation(render_final=True)
        x, y = event.x, event.y
        clicked_child = None
        for x1, y1, x2, y2, child in self.item_boxes:
            if x1 <= x <= x2 and y1 <= y <= y2:
                clicked_child = child
                break

        if self.active_menu:
            try:
                self.active_menu.close()
            except Exception:
                pass
            self.active_menu = None

        menu = CustomMenu(self.window)
        self.active_menu = menu
        if clicked_child:
            name = clicked_child.get("name", "Elemento")
            is_action = (clicked_child.get("type") == "action")
            if not is_action and self.get_item_windows_fn:
                try:
                    if self.refresh_windows_fn:
                        self.refresh_windows_fn()
                    wins, can_kill = self.get_item_windows_fn(clicked_child)
                except Exception:
                    wins, can_kill = [], False
                if wins:
                    menu.add_command("Mostrar ventana abierta", lambda hw=wins[0]["hwnd"]: self._activate_and_close(hw))
                    c_lbl = "Cerrar ventana" if len(wins) == 1 else f"Cerrar ventanas ({len(wins)})"
                    menu.add_command(c_lbl, lambda c=clicked_child: self._close_child_windows(c), danger=not can_kill)
                    if can_kill:
                        menu.add_command("Finalizar tarea", lambda c=clicked_child: self._kill_child_process(c), danger=True)
            primary_lbl = f"Ejecutar {name}" if is_action else f"Abrir {name}"
            menu.add_command(primary_lbl, lambda: self._launch_and_close(clicked_child))

            if not is_action:
                raw_tgt = (clicked_child.get("target") or "").strip()
                res_tgt = resolve_shortcut_target(raw_tgt) if raw_tgt else ""
                local_p = res_tgt if (res_tgt and os.path.exists(res_tgt)) else (raw_tgt if (raw_tgt and os.path.exists(raw_tgt)) else "")
                if local_p:
                    menu.add_command("Abrir ubicación del archivo", lambda c=clicked_child: self._open_location(c))
                is_url = raw_tgt.lower().startswith(("http://", "https://"))
                if local_p or is_url:
                    sec_sh = menu.add_section("Compartir", expanded=False)
                    if local_p:
                        sec_sh.add_command("Copiar archivo (pegar para compartir)", lambda p=local_p: copy_files_to_clipboard([p]))
                        sec_sh.add_command("Enviar por correo electrónico...", lambda p=local_p, n=name: share_path_via_email(p, n))
                        sec_sh.add_command("Copiar ruta del archivo", lambda p=local_p: copy_text_to_clipboard(p))
                        sec_sh.add_separator()
                        sec_sh.add_command("Propiedades de Windows...", lambda p=local_p: show_file_properties(p))
                    else:
                        sec_sh.add_command("Copiar enlace", lambda p=raw_tgt: copy_text_to_clipboard(p))
                        sec_sh.add_command("Enviar enlace por correo...", lambda p=raw_tgt, n=name: share_path_via_email(p, n))

            sec_el = menu.add_section("Editar elemento", expanded=False)
            sec_el.add_command("Cambiar icono...", lambda c=clicked_child: self._pick_child_icon(c), accent=CustomMenu.YELLOW)
            if (not is_action) or clicked_child.get("icon_path"):
                sec_el.add_command("Restaurar icono original", lambda c=clicked_child: self._restore_child_icon(c), accent=CustomMenu.RED)
            sec_el.add_command("Cambiar nombre...", lambda c=clicked_child: self._rename_child(c))
            if not is_action:
                sec_el.add_separator()
                sec_el.add_command("Ejecutar como administrador", lambda: self._launch_as_admin(clicked_child))
            sec_el.add_separator()
            sec_el.add_command("Sacar a la Dockbar", lambda c=clicked_child: self._extract_from_group(c))
            sec_el.add_command("Quitar de esta carpeta", lambda c=clicked_child: self._remove_from_group(c), danger=True, accent=CustomMenu.RED)
            menu.add_separator()

        sec_folder = menu.add_section("Opciones de carpeta", expanded=(clicked_child is None))
        sec_folder.add_command("Añadir archivo a esta carpeta...", self._add_file_to_group)
        sec_folder.add_command("Cambiar icono de la carpeta...", self._pick_group_icon, accent=CustomMenu.YELLOW)
        if self.group_item.get("icon_path"):
            sec_folder.add_command("Restaurar icono original de la carpeta", self._restore_group_icon, accent=CustomMenu.RED)
        sec_folder.add_command("Cambiar nombre de la carpeta...", self._rename_group)
        sec_folder.add_command("Desagrupar todos los elementos", self._unpack_group)

        if self.config_mgr is not None:
            cur_op = round(self._bg_opacity(), 2)
            sec_op = menu.add_section("Transparencia de carpeta", expanded=False)
            for pct, val in (("Muy Transparente (20%)", 0.20), ("Cristal Suave (50%)", 0.50), ("Equilibrado (75%)", 0.75), ("Estándar (92%)", 0.92), ("Sólido (100%)", 1.00)):
                sec_op.add_command(pct, lambda v=val: self._set_bg_opacity(v), checked=(abs(cur_op - val) < 0.08))

            cur_anim = self._open_animation_style()
            sec_anim = menu.add_section("Animación al desplegar", expanded=False)
            for a_key, a_lbl in (
                ("elevacion", "Elevación Seda (Ultra Fluida)"),
                ("despliegue", "Despliegue Elástico"),
                ("rebote_suave", "Rebote Elástico"),
                ("zoom_suave", "Zoom Pop"),
                ("cascada", "Cascada de Iconos"),
                ("cortina", "Cortina Desplegable"),
                ("energia", "Destello Cristal"),
                ("pulso_borde", "Pulso Luminoso"),
                ("ninguno", "Sin Animación"),
            ):
                sec_anim.add_command(a_lbl, lambda k=a_key: self._set_open_animation(k), checked=(cur_anim == a_key))

            cur_spd = round(self._open_animation_speed(), 1)
            sec_spd = menu.add_section("Rapidez de animación", expanded=False)
            for s_val, s_lbl in ((0.5, "Lenta (0.5x)"), (0.8, "Suave (0.8x)"), (1.0, "Normal (1.0x)"), (1.5, "Rápida (1.5x)"), (2.2, "Muy Rápida (2.2x)")):
                sec_spd.add_command(s_lbl, lambda v=s_val: self._set_open_anim_speed(v), checked=(abs(cur_spd - s_val) < 0.15))

        sec_win = menu.add_section("Añadir acción de Windows", expanded=False)
        win_actions = [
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
        for entry in win_actions:
            if entry is None:
                sec_win.add_separator()
            else:
                a_type, a_lbl, a_name, a_danger = entry
                sec_win.add_command(a_lbl, lambda t=a_type, n=a_name: self._add_action_to_group(t, n), danger=a_danger)

        menu.add_separator()
        menu.add_command("Cerrar", self.close)

        menu.show(event.x_root, event.y_root)

    def _launch_and_close(self, child):
        self.close()
        if self.on_launch:
            self.on_launch(child)

    def _launch_as_admin(self, child):
        self.close()
        target = child.get("target", "")
        args = child.get("args", "")
        try:
            shell32.ShellExecuteW(None, "runas", target, args, None, 1)
        except Exception as e:
            messagebox.showerror("Error", f"No se pudo ejecutar como administrador:\n{e}", parent=self.window)

    def _open_location(self, child):
        target = (child.get("target") or "").strip()
        if target:
            open_file_location(target)

    def _pick_group_icon(self):
        group_id = self.group_item.get("id")
        if self.on_pick_child_icon and group_id:
            self.close()
            self.on_pick_child_icon(group_id, None)
            return
        from app_paths import resolve_resource
        initial_dir = resolve_resource("assets", "icon_packs", "Carpetas de Colores")
        if not os.path.isdir(initial_dir):
            initial_dir = resolve_resource("assets", "icon_packs")
        self.modal_open = True
        try:
            path = filedialog.askopenfilename(
                parent=self.window,
                initialdir=initial_dir,
                title="Seleccionar Icono para la Carpeta",
                filetypes=[("Iconos e imágenes", "*.png;*.ico;*.dll;*.exe;*.jpg;*.jpeg;*.bmp"), ("Todos", "*.*")]
            )
        finally:
            self.modal_open = False
            self.mouse_was_released = False
        if path:
            cached = icon_extractor.import_custom_icon(path) or path
            self.group_item["icon_path"] = cached
            if self.on_group_modified:
                self.on_group_modified()

    def _restore_group_icon(self):
        self.group_item["icon_path"] = ""
        if self.on_group_modified:
            self.on_group_modified()

    def _restore_child_icon(self, child):
        restored = icon_extractor.restore_original_icon(child)
        child["icon_path"] = restored
        self._load_icons()
        if self.on_group_modified:
            self.on_group_modified()
        self._render()

    def _pick_child_icon(self, child):
        group_id = self.group_item.get("id")
        child_id = child.get("id")
        if self.on_pick_child_icon and group_id and child_id:
            self.close()
            self.on_pick_child_icon(group_id, child_id)
            return
        # Fallback to native file dialog if callback not attached
        from app_paths import resolve_resource
        initial_dir = resolve_resource("assets", "icon_packs")
        self.modal_open = True
        try:
            path = filedialog.askopenfilename(
                parent=self.window,
                initialdir=initial_dir,
                title="Seleccionar Icono (PNG, ICO, DLL, EXE)",
                filetypes=[("Iconos e imágenes", "*.png;*.ico;*.dll;*.exe;*.jpg;*.jpeg;*.bmp"), ("Todos", "*.*")]
            )
        finally:
            self.modal_open = False
            self.mouse_was_released = False
        if path:
            cached = icon_extractor.import_custom_icon(path) or path
            child["icon_path"] = cached
            self._load_icons()
            if self.on_group_modified:
                self.on_group_modified()
            self._render()

    def _rename_child(self, child):
        old_name = child.get("name", "Elemento")
        if self.window and self.window.winfo_exists():
            self.window.lift()
        self.modal_open = True
        try:
            new_name = ask_styled_text("Cambiar Nombre", "Nuevo nombre del elemento:", initialvalue=old_name, parent=self.window)
        finally:
            self.modal_open = False
            self.mouse_was_released = False
        if new_name and new_name.strip():
            if not self._save_rename(child, new_name, child=True):
                return
            if self.on_group_modified:
                self.on_group_modified()
            self._render()

    def _save_rename(self, item, name, child=False):
        if self.config_mgr and self.on_group_modified:
            try:
                self.config_mgr.rename_item(item.get('id'), name,
                                            group_id=self.group_item.get('id') if child else None)
                self.group_item = next(group for group in self.config_mgr.get_items()
                                       if group.get('id') == self.group_item.get('id'))
            except (OSError, ValueError, TimeoutError, StopIteration) as exc:
                messagebox.showerror('Cambiar nombre', str(exc), parent=self.window)
                return False
        else:
            item['name'] = name.strip()
        return True

    def _extract_from_group(self, child):
        child_id = child.get("id")
        self.close()
        if self.on_group_modified and child_id:
            self.on_group_modified("extract", self.group_item.get("id"), child_id)

    def _add_action_to_group(self, action_type, name):
        new_child = {
            "id": str(uuid.uuid4()),
            "type": "action",
            "name": name,
            "action_type": action_type,
        }
        items = self._get_items_list()
        items.append(new_child)
        self._load_icons()
        self._calculate_dimensions()
        self._apply_geometry()
        if self.on_group_modified:
            self.on_group_modified()
        self._render()

    def _remove_from_group(self, child):
        items = self._get_items_list()
        if child in items:
            items.remove(child)
        self._load_icons()
        self._calculate_dimensions()
        if self.on_group_modified:
            self.on_group_modified()
        if len(items) == 0:
            self.close()
        else:
            self._apply_geometry()
            self._render()

    def _add_file_to_group(self):
        if self.window and self.window.winfo_exists():
            self.window.lift()
        self.modal_open = True
        try:
            path = filedialog.askopenfilename(
                parent=self.window,
                title="Añadir Programa o Archivo al Grupo",
                filetypes=[("Todos los archivos", "*.*")]
            )
        finally:
            self.modal_open = False
            self.mouse_was_released = False
        if path:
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
            items = self._get_items_list()
            items.append(new_child)
            self._load_icons()
            self._calculate_dimensions()
            self._apply_geometry()
            if self.on_group_modified:
                self.on_group_modified()
            self._render()

    def _rename_group(self):
        old_name = self.group_item.get("name", "Carpeta")
        if self.window and self.window.winfo_exists():
            self.window.lift()
        self.modal_open = True
        try:
            new_name = ask_styled_text("Renombrar Carpeta", "Nuevo nombre de la carpeta:", initialvalue=old_name, parent=self.window)
        finally:
            self.modal_open = False
            self.mouse_was_released = False
        if new_name and new_name.strip():
            if not self._save_rename(self.group_item, new_name):
                return
            self._bg_cache = None
            if self.on_group_modified:
                self.on_group_modified()
            self._render()

    def _unpack_group(self):
        self.close()
        if self.on_group_modified:
            self.on_group_modified("ungroup", self.group_item.get("id"))

    def _set_bg_opacity(self, value):
        if self.config_mgr is None:
            return
        self.config_mgr.set("appearance", "folder_bg_opacity", round(max(0.0, min(1.0, float(value))), 2))
        self._bg_cache = None
        self._render()

    def _set_open_animation(self, style):
        if self.config_mgr is None:
            return
        self.config_mgr.set("appearance", "folder_open_animation", style)
        self._run_fade_in()

    def _set_open_anim_speed(self, speed):
        if self.config_mgr is None:
            return
        self.config_mgr.set("appearance", "folder_open_anim_speed", round(max(0.3, min(2.5, float(speed))), 1))
        self._run_fade_in()

    def close(self, animate=True):
        if getattr(self, '_closing', False):
            if not animate:
                self._finish_close()
            return
        self._closing = True
        self._stop_open_animation(render_final=False)
        callback, self.on_close = self.on_close, None
        if callback:
            try:
                callback()
            except Exception:
                pass
        if animate and self.window and self.window.winfo_exists():
            self.window.unbind('<Escape>')
            animate_window(self.window, showing=False, on_done=self._finish_close, layered_hwnd=self.top_hwnd)
        else:
            self._finish_close()

    def _on_window_destroyed(self, event):
        if event.widget is self.window:
            self._closing = True
            self.window = None
            self._finish_close()

    def _finish_close(self):
        self._stop_open_animation(render_final=False)
        if self._refresh_job:
            self.parent.after_cancel(self._refresh_job)
            self._refresh_job = None
        window, self.window = self.window, None
        if window:
            cancel_window_animation(window)
        if getattr(self, "active_menu", None):
            try:
                self.active_menu.close()
            except Exception:
                pass
            self.active_menu = None

        if getattr(self, "_fade_job", None):
            try:
                self.parent.after_cancel(self._fade_job)
            except Exception:
                pass
            self._fade_job = None

        if self._check_job:
            try:
                self.parent.after_cancel(self._check_job)
            except Exception:
                pass
            self._check_job = None

        if getattr(self, "top_hwnd", None):
            release_layered_surface(self.top_hwnd)
            self.top_hwnd = None

        if window:
            try:
                window.destroy()
            except Exception:
                pass

        self.photo_ref = None
        self.canvas = None
        self._bg_cache = None
        self._font_cache.clear()
        self.child_icons.clear()
        self._icon_variants.clear()
        self.item_boxes.clear()
        self.action_boxes.clear()

        if getattr(self, "on_close", None):
            try:
                self.on_close()
            except Exception:
                pass
