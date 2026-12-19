import copy
import io
import math
import re
import time
import tkinter as tk
import uuid
from tkinter import colorchooser, messagebox, ttk

from PIL import Image, ImageDraw

from desktop_widgets import BaseDesktopWidget, TodoListWidget, _apply_win11_rounded_modal, _hex_to_rgb
from window_utils import (
    alpha_rounded_rect, animate_window, enable_frameless_resize,
    resolve_styled_font, set_tool_window, settings_gear_icon,
)


BG = "#111622"
FIELD = "#0b0e16"
FG = "#e2e8f0"
MUTED = "#94a3b8"
PALETTE = TodoListWidget.NOTEBOOK_PALETTE
DRAW_W, DRAW_H = 1000, 520


def _runs(note):
    runs = note.get("runs") or []
    if "".join(run.get("text", "") for run in runs) != note.get("text", ""):
        return [{"text": note.get("text", "")}]
    return runs


def _text_layout(note, width, scale=1.0, max_lines=None):
    size = max(9, int(note.get("font_size", 12) * scale))
    fonts = {(b, i): resolve_styled_font("Segoe UI", size, bold=b, italic=i)
             for b in (False, True) for i in (False, True)}
    line_h = max(f.getmetrics()[0] for f in fonts.values()) + max(f.getmetrics()[1] for f in fonts.values()) + 3
    lines, line, x = [], [], 0.0
    clipped = False
    for run in _runs(note):
        font = fonts[bool(run.get("bold")), bool(run.get("italic"))]
        for token in re.findall(r"\n|[^\S\n]+|[^\s]+", run.get("text", "")):
            if token == "\n":
                lines.append(line)
                line, x = [], 0.0
            else:
                tw = font.getlength(token)
                if x and x + tw > width:
                    lines.append(line)
                    line, x = [], 0.0
                # Split long words without losing any characters.
                for char in token:
                    cw = font.getlength(char)
                    if x and x + cw > width:
                        lines.append(line)
                        line, x = [], 0.0
                    if max_lines is not None and len(lines) >= max_lines:
                        clipped = True
                        break
                    line.append((x, char, font))
                    x += cw
            if max_lines is not None and len(lines) >= max_lines:
                clipped = True
                break
        if clipped:
            break
    if not clipped:
        lines.append(line)
    return lines[:max_lines] if max_lines else lines, line_h, clipped


def _draw_text(draw, lines, line_h, x, y, fill=FG):
    ascent = max((font.getmetrics()[0] for line in lines for _, _, font in line), default=0)
    for row, line in enumerate(lines):
        for offset, text, font in line:
            draw.text((x + offset, y + row * line_h + ascent), text, font=font, fill=fill, anchor="ls")


def _draw_strokes(draw, strokes, box):
    x, y, w, h = box
    scale = min(w / DRAW_W, h / DRAW_H)
    x += (w - DRAW_W * scale) / 2
    y += (h - DRAW_H * scale) / 2
    for stroke in strokes:
        points = [(x + p[0] * scale, y + p[1] * scale)
                  for p in stroke.get("points", [])]
        if not points:
            continue
        color = stroke.get("color", "#e2e8f0")
        width = max(1, int(stroke.get("width", 3) * scale))
        if len(points) > 1:
            draw.line(points, fill=color, width=width, joint="curve")
        r = max(1, width / 2)
        for px, py in (points[0], points[-1]):
            draw.ellipse((px - r, py - r, px + r, py + r), fill=color)


def _ink(rgb):
    light = sum(c * weight for c, weight in zip(rgb, (0.2126, 0.7152, 0.0722))) > 155
    return ("#0f172a", "#334155") if light else ("#f8fafc", "#cbd5e1")


def _note_image(note):
    width, pad = 1000, 36
    lines, line_h, _ = _text_layout(note, width - 2 * pad, scale=1.6)
    title_lines, title_lh, _ = _text_layout({"text": note.get("title") or "Sin título", "font_size": 26}, width - 2 * pad)
    title_h = len(title_lines) * title_lh
    text_h = len(lines) * line_h
    strokes = note.get("strokes") or []
    text_y = 36 + title_h + 20
    height = text_y + text_h + pad + (DRAW_H + 24 if strokes else 0)
    color = _hex_to_rgb(note.get("color", "#3b82f6"), (59, 130, 246))
    opacity = max(0.05, min(1.0, float(note.get("opacity", 0.35))))
    bg = tuple(int(c * opacity + d * (1 - opacity)) for c, d in zip(color, (17, 22, 34)))
    image = Image.new("RGB", (width, height), bg)
    draw = ImageDraw.Draw(image)
    ink, _ = _ink(bg)
    if note.get("text_color") in ("#000000", "#ffffff"):
        ink = note["text_color"]
    _draw_text(draw, title_lines, title_lh, pad, 28, ink)
    _draw_text(draw, lines, line_h, pad, text_y, ink)
    if strokes:
        _draw_strokes(draw, strokes, (pad, text_y + text_h + 24, width - 2 * pad, DRAW_H))
    return image


class NotesWidget(BaseDesktopWidget):
    _get_modal_metrics = TodoListWidget._get_modal_metrics
    _position_modal = TodoListWidget._position_modal
    _make_rounded_btn = staticmethod(TodoListWidget._make_rounded_btn)
    _create_scrollable_body = staticmethod(TodoListWidget._create_scrollable_body)

    def __init__(self, root, config_mgr, on_open_settings=None):
        super().__init__(root, config_mgr, "notes", default_x=370, default_y=350,
                         default_w=460, default_h=380, on_open_settings=on_open_settings)
        self._zones = []
        self._hover = None
        self._active_modal = None
        self._editor_sync = None
        self._save_job = None
        self._status_job = None
        self._status = ""
        self._page = 0
        self._pages = 1
        self._query = ""
        self._group = ""
        self._tag = ""
        self._press = None
        self._visible_ids = set()
        self._save_failed = False
        self._inline_editor = None
        self._editing_note = None
        self._inline_field = "text"
        self._edit_order = []
        self._selecting_text = False
        self._stroke = None
        self._sketch_box = (0, 0, 1, 1)
        self._draw_history = []
        self._draw_future = []
        self._draw_history_note = None
        self._draw_tool = "pencil"
        self._pen_color = "#f8fafc"
        self._pen_width = 3
        self._card_rects = {}
        self._card_pages = [[]]
        self._card_resize = None
        self._card_drag = None
        self._card_space = 1
        self._card_top = 0
        self._card_bottom = 0
        self._drag_page_job = None
        self._drag_page_direction = 0

    def _compute_full_dims(self):
        w, h = super()._compute_full_dims()
        h = max(h, self._min_h())
        if self._panel_side is not None and getattr(self, "_panel_fill_h", None):
            h = self._panel_fill_h
        return w, h

    def _min_w(self):
        return int(320 * self.dpi_scale)

    def _min_h(self):
        return max(int(300 * self.dpi_scale), int(300 * self._get_effective_scale()))

    def _categories(self):
        return self.get_cfg("categories", []) or [{"id": "general", "name": "General", "color": PALETTE[0]}]

    def _notes(self):
        return self.get_cfg("notes", []) or []

    def _ordered_notes(self):
        order = {nid: index for index, nid in enumerate(self.get_cfg("note_order", []) or [])}
        return sorted(self._notes(), key=lambda n: (
            not n.get("pinned", False), n["id"] in order,
            order[n["id"]] if n["id"] in order else -float(n.get("updated", 0))))

    def _layout_cards(self, notes, cols, space, scale, gap):
        pages = [[]]
        used = 0
        for offset in range(0, len(notes), cols):
            row = []
            for note in notes[offset:offset + cols]:
                value = note.get("card_height")
                height = float(value) * scale if value is not None else 185 * scale
                automatic = value is None
                if self._card_resize and self._card_resize["id"] == note["id"]:
                    height = self._card_resize["current"]
                    automatic = False
                elif self._card_resize and note["id"] in self._card_resize["heights"]:
                    height = self._card_resize["heights"][note["id"]]
                    automatic = False
                row.append((note, min(space, max(int(130 * scale), int(height))), automatic))
            height = max(item[1] for item in row)
            if pages[-1] and used + gap + height > space:
                pages.append([])
                used = 0
            pages[-1].append((row, height))
            used += height + (gap if len(pages[-1]) > 1 else 0)
        for index, page in enumerate(pages):
            free = max(0, space - sum(height for _, height in page) - gap * max(0, len(page) - 1))
            automatic_rows = sum(any(auto for _, _, auto in row) for row, _ in page)
            extra = free // max(1, automatic_rows)
            pages[index] = [([(note, max(height, row_h + extra) if auto else height)
                              for note, height, auto in row],
                             row_h + extra if any(auto for _, _, auto in row) else row_h)
                            for row, row_h in page]
        return pages

    def _set_card_height(self, nid, height):
        notes = copy.deepcopy(self._notes())
        for note in notes:
            if note["id"] == nid:
                note["card_height"] = None if height is None else max(130, min(1200, int(height)))
                break
        self.config_mgr.update_widget(self.widget_id, {"notes": notes})
        self._render()

    def _inherited_card_height(self):
        notes = self._filtered() or self._ordered_notes()
        if not notes:
            return None
        selected = self._selected()
        reference = selected if selected and selected.get("card_height") is not None else next(
            (note for note in notes if note.get("card_height") is not None), notes[0])
        if reference.get("card_height") is not None:
            return reference["card_height"]
        rect = self._card_rects.get(reference["id"])
        return round((rect[3] - rect[1]) / self._get_effective_scale()) if rect else 185

    def _selected(self):
        nid = self.get_cfg("selected_id", "")
        return next((n for n in self._notes() if n["id"] == nid and nid in self._visible_ids), None)

    def _edit_selected(self):
        note = self._selected()
        if note:
            self._open_editor(note["id"])
        else:
            self._notify("Selecciona una nota")

    def _filtered(self):
        category = self.get_cfg("active_category", "")
        query = self._query.casefold().strip()
        groups = {g["id"]: g["name"] for g in self.get_cfg("groups", [])}
        notes = []
        for note in self._ordered_notes():
            if category and note.get("category") != category:
                continue
            if self._group and self._group not in note.get("groups", []):
                continue
            if self._tag and self._tag not in note.get("tags", []):
                continue
            haystack = " ".join([note.get("title", ""), note.get("text", ""),
                                 *note.get("tags", []),
                                 *(groups.get(g, "") for g in note.get("groups", []))])
            if query and query not in haystack.casefold():
                continue
            notes.append(note)
        if self._editing_note and self._edit_order:
            order = {nid: i for i, nid in enumerate(self._edit_order)}
            notes.sort(key=lambda n: order.get(n["id"], len(order)))
        return notes

    def show(self):
        created = super().show()
        if created and self.canvas:
            self.canvas.bind("<Button-1>", self._click)
            self.canvas.bind("<ButtonRelease-1>", self._release)
            self.canvas.bind("<Double-Button-1>", self._double_click)
            self.canvas.bind("<Motion>", self._motion, add="+")
            self.canvas.bind("<Leave>", self._leave, add="+")
            self.canvas.bind("<MouseWheel>", self._wheel)
            self.canvas.bind("<B1-Motion>", self._drag_inline)
            self.canvas.bind("<KeyPress>", self._inline_key)
            for key in ("Alt_L", "Alt_R"):
                self.canvas.bind(f"<KeyPress-{key}>", self._resize_modifier)
                self.canvas.bind(f"<KeyRelease-{key}>", self._resize_modifier)
            self.canvas.bind("<FocusOut>", lambda _e: self._inline_editor and self._inline_editor.blur())
        return created

    def hide(self, animate=True):
        self._cancel_card_gesture()
        if not self._close_modal():
            return
        if self._status_job:
            self.root.after_cancel(self._status_job)
            self._status_job = None
        super().hide(animate)

    def _start_update_loop(self):
        self._render()

    def _close_modal(self):
        if not self._finish_inline():
            return False
        if self._save_job:
            self.root.after_cancel(self._save_job)
            self._save_job = None
        self._editor_sync = None
        modal, self._active_modal = self._active_modal, None
        if modal is not None and modal.winfo_exists():
            modal.destroy()
        return True

    def _save_note(self, note):
        notes = copy.deepcopy(self._notes())
        previous = next((n for n in notes if n["id"] == note["id"]), None)
        compare = {k: v for k, v in note.items() if k != "updated"}
        if previous and not self._save_failed and compare == {k: v for k, v in previous.items() if k != "updated"}:
            return
        note = copy.deepcopy(note)
        note["updated"] = time.time()
        notes = [note if n["id"] == note["id"] else n for n in notes]
        if previous is None:
            notes.append(note)
        try:
            self.config_mgr.update_widget(self.widget_id, {"notes": notes, "selected_id": note["id"]})
        except Exception:
            self._save_failed = True
            raise
        self._save_failed = False
        self._render()

    def _notify(self, text):
        self._status = text
        if self._status_job:
            self.root.after_cancel(self._status_job)
        self._status_job = self.root.after(3000, self._clear_status)
        self._render()

    def _clear_status(self):
        self._status_job = None
        self._status = ""
        self._render()

    def _copy(self, as_image=False, note=None):
        if not self._flush_inline():
            return
        if note:
            note = next((n for n in self._notes() if n["id"] == note["id"]), note)
        else:
            note = self._selected()
        if not note:
            self._notify("Selecciona una nota")
            return
        try:
            if as_image:
                import win32clipboard
                image = _note_image(note)
                stream = io.BytesIO()
                image.save(stream, "BMP")
                data = stream.getvalue()[14:]
                win32clipboard.OpenClipboard()
                try:
                    win32clipboard.EmptyClipboard()
                    win32clipboard.SetClipboardData(win32clipboard.CF_DIB, data)
                finally:
                    win32clipboard.CloseClipboard()
            else:
                text = "\n\n".join(p for p in (note.get("title", ""), note.get("text", "")) if p)
                self.root.clipboard_clear()
                self.root.clipboard_append(text)
            self._notify("Imagen copiada" if as_image else "Nota copiada")
        except Exception as exc:
            messagebox.showerror("Copiar nota", str(exc), parent=self._active_modal or self.window)

    def _hit(self, x, y):
        return next((key for rect, key in reversed(self._zones)
                     if rect[0] <= x <= rect[2] and rect[1] <= y <= rect[3]), None)

    def _click(self, event):
        self._press = None
        self._selecting_text = False
        key = self._hit(event.x, event.y)
        if key and key[0] in ("card_drag", "card_resize"):
            if not self._finish_inline():
                return
            rect = self._card_rects.get(key[1])
            if rect is None:
                return
            if key[0] == "card_resize":
                self._card_resize = {"id": key[1], "start_y": event.y,
                                     "height": rect[3] - rect[1], "current": rect[3] - rect[1],
                                     "raw": rect[3] - rect[1], "top": rect[1], "guide": None,
                                     "alt": bool(event.state & (8 | 0x20000)),
                                     "grid_top": self._card_top, "grid_bottom": self._card_bottom,
                                     "gap": int(7 * self._get_effective_scale()),
                                     "references": dict(self._card_rects),
                                     "maximum": self._card_bottom - rect[1],
                                     "heights": {nid: r[3] - r[1] for nid, r in self._card_rects.items()}}
                self.is_dragging = True
                self._set_cursor("sb_v_double_arrow")
            else:
                self._card_drag = {"id": key[1], "start": (event.x, event.y), "active": False,
                                   "target": None, "after": False, "point": (event.x, event.y)}
                self.is_dragging = True
                self._set_cursor("fleur")
            self._press = None
            self.canvas.focus_set()
            if self._card_resize:
                self._render()
            return
        if self._inline_editor and self._inline_editor.contains(event.x, event.y):
            self._selecting_text = True
            self._inline_editor.pointer(event.x, event.y, extend=bool(event.state & 1))
            self._inline_editor.focus()
            return
        if self._is_in_resize_zone(event.x, event.y) or self._hit_min_button(event.x, event.y):
            return super()._on_drag_start(event)
        key = self._hit(event.x, event.y)
        if key and key[0] == "sketch":
            self._start_stroke(event)
            return
        if not key:
            return super()._on_drag_start(event)
        self._press = key
        if key[0] == "note":
            self.set_cfg("selected_id", key[1])
            self._render()

    def _release(self, event):
        if self._card_resize:
            state = self._card_resize
            self._cancel_card_gesture()
            self._set_card_height(state["id"], round(state["current"] / self._get_effective_scale()))
            return
        if self._card_drag:
            state = self._card_drag
            self._cancel_card_gesture()
            if state["active"] and state["target"]:
                self._reorder_note(state["id"], state["target"], state["after"])
            self._render()
            return
        if self._selecting_text:
            self._selecting_text = False
            return
        if self._stroke is not None:
            self._stroke = None
            self._schedule_inline_save()
            return
        key, self._press = self._press, None
        if self.is_dragging or self.is_resizing:
            return super()._on_drag_end(event)
        if key and key == self._hit(event.x, event.y):
            self._activate(key)

    def _double_click(self, event):
        if self._inline_editor and self._inline_editor.contains(event.x, event.y):
            self._inline_editor.pointer(event.x, event.y, word=True)
            return "break"
        key = self._hit(event.x, event.y)
        if key and key[0] == "note":
            self._press = None
            self._open_editor(key[1])
            return "break"

    def _activate(self, key):
        kind, value = key
        if kind == "action" and value == "copy":
            self._copy(note=self._editing_note)
            return
        if kind == "action" and value == "search":
            self._start_search()
            return
        if kind == "action" and value == "clear_search":
            self._clear_search()
            return
        if kind in ("note", "title"):
            self._open_editor(value, "title" if kind == "title" else "text")
            return
        if kind == "note_menu":
            self._note_menu(value)
            return
        if kind == "format":
            self._format(value)
            return
        if not self._finish_inline():
            return
        if kind == "category":
            self._page = 0
            self._group = self._tag = ""
            self.set_cfg("active_category", value)
            self._render()
        elif kind == "action":
            actions = {"new": self._open_editor, "edit": self._edit_selected,
                       "copy": self._copy, "filter": self._open_filters,
                       "categories": lambda: self._open_organizer("categories"),
                       "menu": self._menu, "view": self._toggle_view,
                       "prev": lambda: self._turn_page(-1), "next": lambda: self._turn_page(1)}
            actions[value]()

    def _motion(self, event):
        if self._card_drag or self._card_resize:
            return
        if self._inline_editor and self._inline_editor.contains(event.x, event.y):
            self._set_cursor("xterm")
            return
        key = self._hit(event.x, event.y)
        if key != self._hover:
            self._hover = key
            self._render()
        if not self._is_in_resize_zone(event.x, event.y):
            cursor = "sb_v_double_arrow" if key and key[0] == "card_resize" else "fleur" if key and key[0] == "card_drag" else "hand2" if key else ""
            self._set_cursor(cursor)

    def _leave(self, _event):
        if self._hover:
            self._hover = None
            self._render()

    def _wheel(self, event):
        if self._inline_editor and self._inline_editor.contains(event.x, event.y):
            self._inline_editor.wheel(event.delta)
            return "break"
        if not self._finish_inline():
            return "break"
        self._turn_page(-1 if event.delta > 0 else 1)
        return "break"

    def _turn_page(self, delta):
        self._page = max(0, min(self._pages - 1, self._page + delta))
        self._render()

    def _toggle_view(self):
        if not self._finish_inline():
            return
        self._page = 0
        self.set_cfg("view", "list" if self.get_cfg("view", "grid") == "grid" else "grid")
        self._render()

    def _button(self, image, draw, rect, text, key, accent=None, selected=False):
        hover = self._hover == key
        rgb = accent or (59, 130, 246)
        alpha_rounded_rect(image, rect, radius=max(5, int(7 * self._get_effective_scale())),
                           fill=(*rgb, (245 if hover else 205) if key == ("action", "new") else (100 if selected or hover else 24)),
                           outline=(*rgb, 220 if selected or hover else 85), width=1)
        font = resolve_styled_font("Segoe UI", max(9, int(10 * self._get_effective_scale())), bold=True)
        cx, cy = (rect[0] + rect[2]) / 2, (rect[1] + rect[3]) / 2
        if text == "⋯" and self._panel_side is not None:
            size = round((rect[3]-rect[1])*.72)
            image.alpha_composite(settings_gear_icon(size, (226, 232, 240, 245)),
                                  (round(cx-size/2), round(cy-size/2)))
        elif text == "⋯":
            r = max(1, self._get_effective_scale())
            for offset in (-4 * r, 0, 4 * r):
                draw.ellipse((cx + offset - r, cy - r, cx + offset + r, cy + r), fill=FG)
        else:
            text = self._fit(text, font, rect[2] - rect[0] - 8)
            draw.text((cx, cy), text, font=font, fill=FG, anchor="mm")
        self._zones.append((rect, key))

    def _render(self):
        if not self.window or not self.canvas or self._panel_sleeping:
            return
        notes = self._filtered()
        self._zones = []
        if self._is_collapsed_view():
            self._visible_ids = set()
            self._render_collapsed_pill("Notas", f"{len(notes)} notas", accent_rgb=(59, 130, 246))
            return
        s = self._get_effective_scale()
        w, h = self.win_w, self.win_h
        image = self._build_card_surface(w, h)
        draw = ImageDraw.Draw(image)
        pad, gap = int(14 * s), int(7 * s)
        font = resolve_styled_font("Segoe UI", max(10, int(11 * s)))
        small = resolve_styled_font("Segoe UI", max(9, int(9 * s)))
        title_font = resolve_styled_font("Segoe UI", max(11, int(12 * s)), bold=True)
        y, bh = int(12 * s), int(27 * s)
        self.min_btn_rect = (0, 0, 0, 0)
        end = w - pad
        if self._panel_side is None:
            self.min_btn_rect = (end - bh, y, end, y + bh)
            self._draw_min_button(image, draw, *self.min_btn_rect)
            end -= bh + gap
        self._button(image, draw, (end - bh, y, end, y + bh), "⋯", ("action", "menu"))
        end -= bh + gap
        draw.text((pad, y + bh / 2), "Notas", font=title_font, fill="#ffffff", anchor="lm")
        view_text = "Lista" if self.get_cfg("view", "grid") == "grid" else "Cuadrícula"
        vw = int(draw.textlength(view_text, font=small) + 22 * s)
        if end - vw > pad + 60 * s:
            self._button(image, draw, (end - vw, y, end, y + bh), view_text, ("action", "view"))
        y += bh + gap
        x = pad
        for category in [{"id": "", "name": "Todas", "color": PALETTE[0]}, *self._categories()]:
            label = category["name"][:14]
            tw = min(int(120 * s), int(draw.textlength(label, font=small) + 20 * s))
            if x + tw > w - pad - bh - gap:
                break
            self._button(image, draw, (x, y, x + tw, y + bh), label, ("category", category["id"]),
                         _hex_to_rgb(category.get("color", PALETTE[0]), (59, 130, 246)),
                         self.get_cfg("active_category", "") == category["id"])
            x += tw + gap
        self._button(image, draw, (w - pad - bh, y, w - pad, y + bh), "+", ("action", "categories"))
        y += bh + gap
        buttons = [("+ Nueva", "new", (16, 185, 129), 76), ("Copiar", "copy", None, 66)]
        x = pad
        for label, action, accent, width in buttons:
            bw = min(int(width * s), int((w - 2 * pad - 2 * gap) * 0.28))
            self._button(image, draw, (int(x), y, int(x + bw), y + bh), label, ("action", action), accent)
            x += bw + gap
        searching = self._inline_editor is not None and self._inline_field == "search"
        search_rect = (int(x), y, w - pad, y + bh)
        alpha_rounded_rect(image, search_rect, radius=int(9 * s), fill=(15, 23, 42, 225),
                           outline=(59, 130, 246, 230) if searching else (148, 163, 184, 95), width=1)
        self._zones.append((search_rect, ("action", "search")))
        ix, iy, radius = x + 11 * s, y + bh / 2 - s, 4 * s
        draw.ellipse((ix - radius, iy - radius, ix + radius, iy + radius), outline=MUTED, width=max(1, int(s)))
        draw.line((ix + 3 * s, iy + 3 * s, ix + 7 * s, iy + 7 * s), fill=MUTED, width=max(1, int(s)))
        text_rect = (int(x + 23 * s), y, w - pad - int((23 if self._query else 5) * s), y + bh)
        if searching:
            self._inline_editor.draw(image, text_rect, size=10, scale=s, placeholder="Buscar notas…")
        else:
            draw.text((text_rect[0] + 4, y + bh / 2),
                      self._fit(self._query or "Buscar notas…", small, text_rect[2] - text_rect[0] - 8),
                      font=small, fill=FG if self._query else MUTED, anchor="lm")
        if self._query:
            clear_rect = (w - pad - int(22 * s), y, w - pad, y + bh)
            cx, cy = (clear_rect[0] + clear_rect[2]) / 2, y + bh / 2
            arm = 3 * s
            draw.line((cx - arm, cy - arm, cx + arm, cy + arm), fill=MUTED, width=max(1, int(s)))
            draw.line((cx - arm, cy + arm, cx + arm, cy - arm), fill=MUTED, width=max(1, int(s)))
            self._zones.append((clear_rect, ("action", "clear_search")))
        y += bh + gap
        if self._tag or self._group:
            group = next((g["name"] for g in self.get_cfg("groups", []) if g["id"] == self._group), "")
            label = " · ".join(p for p in (f"#{self._tag}" if self._tag else "", group) if p)
            draw.text((pad, y), self._fit(label, small, w - 2 * pad), font=small, fill="#93c5fd")
            y += int(20 * s)
        bottom = h - int(34 * s)
        grid = self.get_cfg("view", "grid") == "grid"
        cols = 2 if grid else 1
        self._card_top, self._card_bottom = y, bottom
        self._card_space = max(1, bottom - y)
        pages = self._layout_cards(notes, cols, self._card_space, s, gap)
        self._card_pages = [[note["id"] for row, _ in page for note, _ in row] for page in pages]
        active_id = self._editing_note["id"] if self._editing_note else self._card_resize["id"] if self._card_resize else None
        if active_id:
            self._page = next((i for i, ids in enumerate(self._card_pages) if active_id in ids), self._page)
        self._pages = len(pages)
        self._page = max(0, min(self._page, self._pages - 1))
        card_w = int((w - 2 * pad - (cols - 1) * gap) / cols)
        selected = self.get_cfg("selected_id", "")
        self._visible_ids = set(self._card_pages[self._page])
        self._card_rects = {}
        visible = []
        cy = y
        for row, height in pages[self._page]:
            for column, (note, card_h) in enumerate(row):
                visible.append((note, pad + column * (card_w + gap), cy, card_h))
            cy += height + gap
        for note, cx, cy, row_h in visible:
            editing = self._editing_note is not None and self._editing_note["id"] == note["id"]
            if editing:
                note = self._editing_note
            rect = (cx, cy, cx + card_w, cy + row_h)
            self._card_rects[note["id"]] = rect
            key = ("note", note["id"])
            color = _hex_to_rgb(note.get("color", PALETTE[0]), (59, 130, 246))
            opacity = max(0.05, min(1.0, float(note.get("opacity", 0.35))))
            draw.rounded_rectangle(rect, radius=int(10 * s), fill=(*color, int(255 * opacity)),
                                   outline=(191, 219, 254, 255) if note["id"] == selected else (*color, 200),
                                   width=max(1, int(2 * s)) if note["id"] == selected else 1)
            ink, meta_ink = _ink(tuple(int(c * opacity + d * (1 - opacity))
                                      for c, d in zip(color, (17, 22, 34))))
            if note.get("text_color") in ("#000000", "#ffffff"):
                ink = meta_ink = note["text_color"]
            self._zones.append((rect, key))
            cp = int(10 * s)
            title = ("★ " if note.get("pinned") else "") + (note.get("title") or "Sin título")
            title_rect = (cx + int(25 * s), cy + 4, cx + card_w - int(32 * s), cy + int(29 * s))
            self._zones.append((title_rect, ("title", note["id"])))
            draw.text((title_rect[0], cy + cp), self._fit(title, title_font, title_rect[2] - title_rect[0]),
                      font=title_font, fill=ink, anchor="lt")
            grip = (cx + int(5 * s), cy + int(5 * s), cx + int(21 * s), cy + int(28 * s))
            for gx in (cx + 10 * s, cx + 15 * s):
                for gy in (cy + 11 * s, cy + 16 * s, cy + 21 * s):
                    draw.ellipse((gx - s, gy - s, gx + s, gy + s), fill=meta_ink)
            self._zones.append((grip, ("card_drag", note["id"])))
            self._button(image, draw, (cx + card_w - int(28 * s), cy + int(5 * s),
                                      cx + card_w - int(5 * s), cy + int(27 * s)),
                         "⋯", ("note_menu", note["id"]))
            text_y = cy + int(33 * s)
            meta_h = int(20 * s)
            strokes = note.get("strokes") or []
            preview_w = card_w - 2 * cp
            if strokes and not grid:
                preview_w -= int(78 * s)
            available_h = row_h - int(36 * s) - meta_h
            sketch_h = int(48 * s) if strokes and grid and available_h > 55 * s else 0
            line_h = max(14, int((note.get("font_size", 12) + 5) * s))
            max_lines = max(0, int((available_h - sketch_h) / line_h))
            if editing and self._inline_field == "title" and self._inline_editor:
                alpha_rounded_rect(image, title_rect, radius=4, fill=(15, 23, 42, 24))
                self._inline_editor.draw(image, title_rect, size=12, scale=s, fg=ink, placeholder="Título")
            if editing and self._inline_field != "title":
                toolbar_y = text_y
                controls = ([("Texto", "text"), ("↶", "undo"), ("↷", "redo"), ("✓", "done")]
                            if self._inline_field == "draw" else
                            ([("B", "bold"), ("I", "italic"), ("−", "smaller"), ("+", "larger"), ("✓", "done")]
                             if self._inline_field == "text" else [("✓", "done")]))
                control_w = min(int(29 * s), (card_w - 2 * cp - (len(controls) - 1) * 3) / len(controls))
                for ci, (label, action) in enumerate(controls):
                    bx = cx + cp + ci * (control_w + 3)
                    active = bool(self._inline_editor and action in ("bold", "italic")
                                  and self._inline_editor.typing[0 if action == "bold" else 1])
                    self._button(image, draw, (int(bx), toolbar_y, int(bx + control_w), toolbar_y + int(23 * s)),
                                 label, ("format", action), selected=active)
                edit_rect = (cx + cp, toolbar_y + int(28 * s), cx + card_w - cp, cy + row_h - meta_h - 3)
                alpha_rounded_rect(image, edit_rect, radius=5, fill=(15, 23, 42, 24), outline=(148, 163, 184, 65))
                if self._inline_editor:
                    label = {"tags": "Etiquetas, separadas por comas", "new_category": "Nombre de categoría", "new_group": "Nombre del grupo"}.get(self._inline_field, "Escribe aquí…")
                    self._inline_editor.draw(image, edit_rect, size=note.get("font_size", 12), scale=s, fg=ink, placeholder=label)
                else:
                    self._sketch_box = (edit_rect[0], edit_rect[1], edit_rect[2] - edit_rect[0], edit_rect[3] - edit_rect[1])
                    _draw_strokes(draw, strokes, self._sketch_box)
                    self._zones.append((edit_rect, ("sketch", note["id"])))
            elif max_lines:
                lines, lh, _ = _text_layout(note, max(20, preview_w), s, max_lines)
                lines = lines[:max(0, int((available_h - sketch_h) / lh))]
                _draw_text(draw, lines, lh, cx + cp, text_y, ink)
            if strokes and not (editing and self._inline_field != "title"):
                if grid and sketch_h:
                    _draw_strokes(draw, strokes, (cx + cp, cy + row_h - meta_h - sketch_h,
                                                  card_w - 2 * cp, sketch_h))
                elif not grid:
                    _draw_strokes(draw, strokes, (cx + card_w - int(80 * s), text_y,
                                                  int(66 * s), max(18, available_h)))
            category = next((c["name"] for c in self._categories() if c["id"] == note.get("category")), "")
            meta = " · ".join(p for p in (category, " ".join("#" + t for t in note.get("tags", [])),
                                          "✎" if strokes else "") if p)
            draw.text((cx + cp, cy + row_h - int(17 * s)), self._fit(meta, small, card_w - 2 * cp),
                      font=small, fill=meta_ink, anchor="lt")
            mid = cx + card_w / 2
            draw.line((mid - 14 * s, cy + row_h - 5 * s, mid + 14 * s, cy + row_h - 5 * s),
                      fill=meta_ink, width=max(1, int(2 * s)))
            self._zones.append(((cx + 4, cy + row_h - int(9 * s), cx + card_w - 4, cy + row_h - 1),
                                ("card_resize", note["id"])))
        self._render_resize_guides(image, draw, small, s, w, h)
        if self._card_drag and self._card_drag["active"]:
            state = self._card_drag
            target = self._card_rects.get(state["target"])
            if target:
                edge = target[3] if state["after"] else target[1]
                draw.line((target[0], edge, target[2], edge), fill="#34d399", width=max(2, int(3 * s)))
            note = next((n for n in self._notes() if n["id"] == state["id"]), {})
            px, py = state["point"]
            ghost_w = min(card_w, int(180 * s))
            px = max(0, min(w - ghost_w - 4, px + int(8 * s)))
            py = max(y, min(bottom - int(30 * s), py + int(8 * s)))
            alpha_rounded_rect(image, (px, py, px + ghost_w, py + int(28 * s)), radius=int(8 * s),
                               fill=(30, 41, 59, 230), outline=(52, 211, 153, 230))
            draw.text((px + int(7 * s), py + int(14 * s)), self._fit(note.get("title") or "Sin título", small, ghost_w - 14 * s),
                      fill=FG, font=small, anchor="lm")
        if not notes:
            draw.text((w / 2, (y + bottom) / 2), "Sin notas · Crea una con + Nueva", font=font,
                      fill=MUTED, anchor="mm")
        fy = h - int(27 * s)
        status = self._status or ("Guardado automático · ✓ para terminar" if self._editing_note else f"{len(notes)} notas · Clic para escribir")
        draw.text((pad, fy + 8 * s), self._fit(status, small, w - 2 * pad - 110 * s),
                  font=small, fill=MUTED, anchor="lm")
        self._button(image, draw, (w - pad - int(99 * s), fy, w - pad - int(74 * s), fy + int(21 * s)),
                     "‹", ("action", "prev"))
        draw.text((w - pad - int(49 * s), fy + int(10 * s)), f"{self._page + 1}/{self._pages}",
                  font=small, fill=MUTED, anchor="mm")
        self._button(image, draw, (w - pad - int(25 * s), fy, w - pad, fy + int(21 * s)),
                     "›", ("action", "next"))
        self._render_to_canvas(image, w, h)

    @staticmethod
    def _fit(text, font, width):
        if font.getlength(text) <= max(0, width):
            return text
        while text and font.getlength(text + "…") > width:
            text = text[:-1]
        return text + "…" if text else ""

    def _on_context_menu(self, event):
        key = self._hit(event.x, event.y)
        if key and key[0] in ("note", "title", "note_menu"):
            self.set_cfg("selected_id", key[1])
            self._render()
            self._note_menu(key[1], event)
            return
        self._menu(event)

    def _menu(self, event=None):
        if not self._close_modal():
            return
        menu = self._new_context_menu()
        menu.add_command("Nueva nota", self._open_editor, icon="add")
        note = self._selected()
        if note:
            menu.add_command("Editar nota seleccionada", lambda: self._open_editor(note["id"]), icon="rename")
            menu.add_command("Copiar texto", self._copy, icon="copy")
            menu.add_command("Copiar como imagen", lambda: self._copy(True), icon="picture")
            menu.add_command("Desfijar nota" if note.get("pinned") else "Fijar nota primero",
                             lambda: self._save_note(dict(note, pinned=not note.get("pinned", False))),
                             icon="unpin" if note.get("pinned") else "pin")
            menu.add_command("Eliminar nota", lambda: self._delete_note(note["id"]), danger=True, icon="delete")
        menu.add_separator()
        menu.add_command("Buscar, categorías, etiquetas y grupos", self._open_filters, icon="search")
        menu.add_command("Administrar categorías", lambda: self._open_organizer("categories"), icon="tag")
        menu.add_command("Administrar grupos", lambda: self._open_organizer("groups"), icon="folder")
        menu.add_command("Alternar cuadrícula / lista", self._toggle_view, icon="icons")
        menu.add_separator()
        self._append_common_menu_items(menu)
        x = event.x_root if event else self.window.winfo_rootx() + self.win_w - 35
        y = event.y_root if event else self.window.winfo_rooty() + 40
        menu.show(x, y)

    def _delete_note(self, nid):
        if messagebox.askyesno("Eliminar nota", "¿Eliminar esta nota y su dibujo?", parent=self._active_modal or self.window):
            self._editor_sync = None
            self._close_modal()
            self.config_mgr.update_widget(self.widget_id, {
                "notes": [n for n in self._notes() if n["id"] != nid], "selected_id": ""})
            self._render()

    def _modal(self, title, width=640, height=690):
        if not self._close_modal():
            return None
        metrics = self._get_modal_metrics()
        s = metrics["dpi_scale"]
        modal = tk.Toplevel(self.root)
        self._active_modal = modal
        modal.overrideredirect(True)
        modal.attributes("-topmost", True)
        modal.configure(bg="#243044")
        outer = tk.Frame(modal, bg=BG, highlightthickness=1, highlightbackground="#2b3952")
        outer.pack(fill=tk.BOTH, expand=True)
        header = tk.Frame(outer, bg="#151c2c")
        header.pack(fill=tk.X)
        label = tk.Label(header, text=title, bg="#151c2c", fg=FG, font=("Segoe UI", 13, "bold"))
        label.pack(side=tk.LEFT, padx=18, pady=12)
        self._pill(header, "×", self._close_modal, parent_bg="#151c2c").pack(side=tk.RIGHT, padx=10)
        drag = {}

        def start(e):
            drag.update(x=e.x_root - modal.winfo_x(), y=e.y_root - modal.winfo_y())

        def move(e):
            if drag:
                modal.geometry(f"+{e.x_root - drag['x']}+{e.y_root - drag['y']}")

        for widget in (header, label):
            widget.bind("<Button-1>", start)
            widget.bind("<B1-Motion>", move)
        footer = tk.Frame(outer, bg="#151c2c", padx=12, pady=8)
        footer.pack(side=tk.BOTTOM, fill=tk.X)
        _, _, body, _ = self._create_scrollable_body(outer, bg=BG, pad_x=18, pad_y=12, wheel_root=modal)
        mw = min(int(width * s), metrics["work_w"] - 24)
        mh = min(int(height * s), metrics["work_h"] - 24)
        self._position_modal(modal, mw, mh, metrics)
        enable_frameless_resize(modal, min_w=min(mw, int(380 * s)), min_h=min(mh, int(300 * s)))
        set_tool_window(modal, owner_hwnd=self.top_hwnd, owner_group="notes:editor")
        modal.protocol("WM_DELETE_WINDOW", self._close_modal)
        modal.bind("<Escape>", lambda _e: self._close_modal())
        _apply_win11_rounded_modal(modal)
        animate_window(modal)
        modal.focus_force()
        return modal, body, footer

    def _pill(self, parent, label, command, active=False, parent_bg=BG):
        return self._make_rounded_btn(parent, label, command, bg="#2563eb" if active else "#1e293b",
                                      fg=FG, hover_bg="#334d72", border_col="#334155",
                                      parent_bg=parent_bg, pad_x=10, pad_y=5,
                                      scale=self._get_modal_metrics()["dpi_scale"])

    @staticmethod
    def _label(parent, text):
        tk.Label(parent, text=text, bg=BG, fg=MUTED, font=("Segoe UI", 9, "bold"), anchor="w").pack(fill=tk.X, pady=(9, 4))

    @staticmethod
    def _entry(parent, variable):
        entry = tk.Entry(parent, textvariable=variable, bg=FIELD, fg=FG, insertbackground=FG,
                         relief=tk.FLAT, font=("Segoe UI", 11), highlightthickness=1,
                         highlightbackground="#334155", highlightcolor="#3b82f6")
        entry.pack(fill=tk.X, ipady=6)
        return entry

    def _open_filters(self):
        result = self._modal("Buscar y filtrar notas", 510, 510)
        if not result:
            return
        modal, body, footer = result
        query = tk.StringVar(value=self._query)
        self._label(body, "Buscar en título, contenido, etiquetas y grupos")
        entry = self._entry(body, query)
        categories = [("", "Todas las categorías"), *((c["id"], c["name"]) for c in self._categories())]
        groups = [("", "Todos los grupos"), *((g["id"], g["name"]) for g in self.get_cfg("groups", []))]
        tags = [("", "Todas las etiquetas"), *((t, t) for t in sorted({t for n in self._notes() for t in n.get("tags", [])}, key=str.casefold))]

        def selector(title, values, current):
            self._label(body, title)
            box = ttk.Combobox(body, values=[label for _, label in values], state="readonly", font=("Segoe UI", 11))
            box.pack(fill=tk.X, ipady=4)
            box.current(next((i for i, (key, _) in enumerate(values) if key == current), 0))
            return box

        cat = selector("Categoría", categories, self.get_cfg("active_category", ""))
        group = selector("Grupo · reúne notas de cualquier categoría", groups, self._group)
        tag = selector("Etiqueta", tags, self._tag)
        group.bind("<<ComboboxSelected>>", lambda _e: cat.current(0))

        def apply(clear=False):
            self._query = "" if clear else query.get()
            self._group = "" if clear else groups[max(0, group.current())][0]
            self._tag = "" if clear else tags[max(0, tag.current())][0]
            self._page = 0
            self.set_cfg("active_category", "" if clear else categories[max(0, cat.current())][0])
            self._close_modal()
            self._render()

        self._pill(footer, "Limpiar filtros", lambda: apply(True), parent_bg="#151c2c").pack(side=tk.LEFT)
        self._pill(footer, "Aplicar", apply, True, "#151c2c").pack(side=tk.RIGHT)
        modal.bind("<Return>", lambda _e: apply())
        entry.focus_set()

    def _open_organizer(self, kind):
        categories = kind == "categories"
        result = self._modal("Categorías" if categories else "Grupos de notas", 510, 520)
        if not result:
            return
        modal, body, footer = result
        items = copy.deepcopy(self._categories() if categories else self.get_cfg(kind, []))
        self._label(body, "Selecciona un elemento para cambiar su nombre, color o eliminarlo")
        listing = tk.Listbox(body, bg=FIELD, fg=FG, selectbackground="#2563eb", relief=tk.FLAT,
                             font=("Segoe UI", 11), height=7, exportselection=False)
        listing.pack(fill=tk.BOTH, expand=True)
        name = tk.StringVar()
        color = [PALETTE[0]]
        self._label(body, "Nombre")
        self._entry(body, name)

        def refresh(index=0):
            listing.delete(0, tk.END)
            for item in items:
                listing.insert(tk.END, item["name"])
            if items:
                index = min(index, len(items) - 1)
                listing.selection_set(index)
                select()

        def select(_e=None):
            selection = listing.curselection()
            if selection:
                item = items[selection[0]]
                name.set(item["name"])
                color[0] = item.get("color", PALETTE[0])
                color_btn.set_pill_style(new_bg=color[0])

        def pick_color():
            chosen = colorchooser.askcolor(color[0], parent=modal, title="Color")
            if chosen[1]:
                color[0] = chosen[1]
                color_btn.set_pill_style(new_bg=color[0])

        def commit(add=False):
            label = name.get().strip()
            if not label:
                return
            selection = listing.curselection()
            index = len(items) if add or not selection else selection[0]
            if any(i != index and item["name"].casefold() == label.casefold() for i, item in enumerate(items)):
                messagebox.showinfo("Nombre existente", "Usa un nombre diferente.", parent=modal)
                return
            if index == len(items):
                items.append({"id": uuid.uuid4().hex, "name": label, "color": color[0]})
            else:
                items[index].update(name=label, color=color[0])
            self.set_cfg(kind, copy.deepcopy(items))
            refresh(index)
            self._render()

        def delete():
            selection = listing.curselection()
            if not selection:
                return
            if categories and len(items) == 1:
                messagebox.showinfo("Categorías", "Conserva al menos una categoría.", parent=modal)
                return
            item = items[selection[0]]
            prompt = ("Las notas pasarán a la primera categoría." if categories else "Las notas se conservarán sin este grupo.")
            if not messagebox.askyesno("Eliminar", f"¿Eliminar «{item['name']}»?\n{prompt}", parent=modal):
                return
            items.pop(selection[0])
            notes = copy.deepcopy(self._notes())
            for note in notes:
                if categories and note.get("category") == item["id"]:
                    note["category"] = items[0]["id"]
                if not categories:
                    note["groups"] = [g for g in note.get("groups", []) if g != item["id"]]
            settings = {kind: copy.deepcopy(items), "notes": notes}
            if categories and self.get_cfg("active_category", "") == item["id"]:
                settings["active_category"] = ""
            if not categories and self._group == item["id"]:
                self._group = ""
            self.config_mgr.update_widget(self.widget_id, settings)
            name.set("")
            refresh()
            self._render()

        row = tk.Frame(body, bg=BG)
        row.pack(fill=tk.X, pady=12)
        color_btn = self._pill(row, "Color", pick_color)
        color_btn.pack(side=tk.LEFT)
        self._pill(row, "Añadir", lambda: commit(True)).pack(side=tk.LEFT, padx=5)
        self._pill(row, "Actualizar", commit).pack(side=tk.LEFT)
        self._pill(footer, "Eliminar", delete, parent_bg="#151c2c").pack(side=tk.LEFT)
        self._pill(footer, "Cerrar", self._close_modal, True, "#151c2c").pack(side=tk.RIGHT)
        listing.bind("<<ListboxSelect>>", select)
        refresh()

    def _start_search(self):
        if self._inline_editor and self._inline_field == "search":
            self._inline_editor.focus()
            return
        if not self._close_modal():
            return
        from inline_editor import CanvasTextEditor
        self._inline_field = "search"
        self._inline_editor = CanvasTextEditor(self, self._query, on_change=self._update_search,
                                               on_finish=self._finish_inline, single_line=True)
        self._render()
        self._inline_editor.focus()

    def _update_search(self):
        if self._inline_editor and self._inline_field == "search":
            self._query = self._inline_editor.text
            self._page = 0

    def _clear_search(self):
        if self._inline_editor and self._inline_field == "search":
            self._inline_editor.anchor = 0
            self._inline_editor.cursor = len(self._inline_editor.text)
            self._inline_editor.replace_selection("")
            self._inline_editor.focus()
        else:
            self._query = ""
            self._page = 0
            self._start_search()

    def _open_editor(self, nid=None, field="text"):
        if not self._finish_inline() or not self._close_modal():
            return
        note = copy.deepcopy(next((n for n in self._notes() if n["id"] == nid), None))
        if nid and note is None:
            self._notify("Selecciona una nota")
            return
        if note is None:
            note = {"id": uuid.uuid4().hex, "title": "", "text": "", "runs": [],
                    "tags": [self._tag] if self._tag else [],
                    "category": self.get_cfg("active_category", "") or self._categories()[0]["id"],
                    "groups": [self._group] if self._group else [], "pinned": False,
                    "color": self.get_cfg("default_color", PALETTE[0]),
                    "opacity": self.get_cfg("default_note_opacity", 0.35),
                    "font_size": self.get_cfg("default_font_size", 12), "strokes": [],
                    "card_height": self._inherited_card_height()}
            self._query = ""
            self._save_note(note)
        self._editing_note = note
        if self._draw_history_note != note["id"]:
            self._draw_history.clear()
            self._draw_future.clear()
            self._draw_history_note = note["id"]
        self._inline_field = field
        self._edit_order = [n["id"] for n in self._filtered()]
        self.set_cfg("selected_id", note["id"])
        if field != "draw":
            from inline_editor import CanvasTextEditor
            value = ", ".join(note.get("tags", [])) if field == "tags" else note.get(field, "")
            self._inline_editor = CanvasTextEditor(
                self, value, _runs(note) if field == "text" else None,
                on_change=self._schedule_inline_save, on_finish=self._finish_inline,
                single_line=field != "text", rich=field == "text")
        self._render()
        if self._inline_editor:
            self._inline_editor.focus()

    def _schedule_inline_save(self):
        if self._save_job:
            self.root.after_cancel(self._save_job)
        self._save_job = self.root.after(500, self._flush_inline)

    def _flush_inline(self, commit=False):
        if self._inline_field == "search":
            self._update_search()
            return True
        if self._save_job:
            self.root.after_cancel(self._save_job)
            self._save_job = None
        note, editor = self._editing_note, self._inline_editor
        if note is None:
            return True
        field = self._inline_field
        if editor:
            if field in ("new_category", "new_group"):
                if not commit:
                    return True
                name = editor.text.strip()
                if name:
                    key = "categories" if field == "new_category" else "groups"
                    items = copy.deepcopy(self._categories() if key == "categories" else self.get_cfg(key, []))
                    item = next((v for v in items if v["name"].casefold() == name.casefold()), None)
                    if item is None:
                        item = {"id": uuid.uuid4().hex, "name": name, "color": note["color"]}
                        items.append(item)
                    try:
                        self.set_cfg(key, items)
                    except Exception as exc:
                        self._notify("No se pudo guardar: " + str(exc))
                        return False
                    if key == "categories":
                        note["category"] = item["id"]
                    elif item["id"] not in note["groups"]:
                        note["groups"].append(item["id"])
            elif field == "tags":
                note["tags"] = list(dict.fromkeys(t.strip().lstrip("#") for t in editor.text.split(",")
                                                 if t.strip().lstrip("#")))
            else:
                note[field] = editor.text
                if field == "text":
                    note["runs"] = editor.runs()
        try:
            self._save_note(note)
            return True
        except Exception as exc:
            self._notify("No se pudo guardar: " + str(exc))
            return False

    def _finish_inline(self):
        if self._inline_editor and self._inline_field == "search":
            self._update_search()
            self._inline_editor.close()
            self._inline_editor = None
            self._inline_field = "text"
            self._render()
            return True
        if self._editing_note is None or getattr(self, "_finishing_inline", False):
            return True
        self._finishing_inline = True
        try:
            if not self._flush_inline(commit=True):
                return False
            if self._inline_editor:
                self._inline_editor.close()
            self._inline_editor = None
            self._editing_note = None
            self._edit_order = []
            self._stroke = None
            self._render()
            return True
        finally:
            self._finishing_inline = False

    def _inline_key(self, event):
        if event.keysym == "Escape" and (self._card_drag or self._card_resize):
            self._cancel_card_gesture()
            self._render()
            return "break"
        if self._inline_editor:
            if event.state & 4 and event.keysym.lower() == "s":
                self._flush_inline()
                return "break"
            return self._inline_editor.key(event)
        if self._editing_note and event.keysym == "Escape":
            self._finish_inline()
            return "break"

    def _format(self, action):
        if action == "done":
            self._finish_inline()
        elif action == "text" and self._editing_note:
            self._open_editor(self._editing_note["id"])
        elif action in ("undo", "redo") and self._inline_field == "draw":
            source, target = (self._draw_future, self._draw_history) if action == "redo" else (self._draw_history, self._draw_future)
            if source:
                target.append(copy.deepcopy(self._editing_note["strokes"]))
                self._editing_note["strokes"] = source.pop()
                self._schedule_inline_save()
                self._render()
        elif self._inline_editor:
            if action in ("bold", "italic"):
                self._inline_editor.toggle(0 if action == "bold" else 1)
            elif action in ("smaller", "larger"):
                note = self._editing_note
                note["font_size"] = max(9, min(36, note.get("font_size", 12) + (-1 if action == "smaller" else 1)))
                self._schedule_inline_save()
                self._render()
            self._inline_editor.focus()

    def _change_note(self, nid, **changes):
        note = copy.deepcopy(next((n for n in self._notes() if n["id"] == nid), None))
        if note:
            note.update(changes)
            self._save_note(note)

    def _note_menu(self, nid, event=None):
        if not self._finish_inline():
            return
        note = next((n for n in self._notes() if n["id"] == nid), None)
        if not note:
            return
        self.set_cfg("selected_id", nid)
        menu = self._new_context_menu()
        menu.add_command("Editar texto", lambda: self._open_editor(nid), icon="rename")
        menu.add_command("Cambiar título", lambda: self._open_editor(nid, "title"), icon="font")
        sizes = menu.add_section("Alto de tarjeta", icon="size")
        for label, height in (("Automático", None), ("Compacta (140)", 140), ("Mediana (220)", 220), ("Grande (320)", 320)):
            sizes.add_command(label, lambda value=height: self._set_card_height(nid, value),
                              checked=note.get("card_height") == height)
        colors = menu.add_section("Color", icon="style")
        for color, label in zip(PALETTE, TodoListWidget.COLOR_NAMES):
            colors.add_command(label, lambda c=color: self._change_note(nid, color=c), checked=note.get("color") == color, swatch=color)
        text_colors = menu.add_section("Color de fuente", icon="font")
        for color, label in ((None, "Automático"), ("#000000", "Negro"), ("#ffffff", "Blanco")):
            text_colors.add_command(label, lambda c=color: self._change_note(nid, text_color=c),
                                    checked=note.get("text_color") == color, swatch=color)
        opacity = menu.add_section("Opacidad", icon="picture")
        for value in (0.15, 0.35, 0.65, 0.85, 1.0):
            opacity.add_command(f"{round(value * 100)}%", lambda v=value: self._change_note(nid, opacity=v),
                                checked=abs(note.get("opacity", 0.35) - value) < 0.02)
        categories = menu.add_section("Categoría", icon="folder")
        for category in self._categories():
            categories.add_command(category["name"], lambda c=category["id"]: self._change_note(nid, category=c),
                                   checked=note.get("category") == category["id"])
        categories.add_command("+ Nueva categoría", lambda: self._open_editor(nid, "new_category"))
        menu.add_command("Etiquetas…", lambda: self._open_editor(nid, "tags"), icon="tag")
        groups = menu.add_section("Grupos", icon="apps")
        for group in self.get_cfg("groups", []):
            gid = group["id"]
            selected = gid in note.get("groups", [])
            members = [g for g in note.get("groups", []) if g != gid] if selected else [*note.get("groups", []), gid]
            groups.add_command(group["name"], lambda values=members: self._change_note(nid, groups=values), checked=selected)
        groups.add_command("+ Nuevo grupo", lambda: self._open_editor(nid, "new_group"))
        menu.add_command("Dibujar", lambda: self._open_editor(nid, "draw"), icon="rename")
        tools = menu.add_section("Lápiz", icon="style")
        tools.add_command("Lápiz", lambda: self._set_draw_tool(nid, "pencil"), checked=self._draw_tool == "pencil")
        tools.add_command("Borrador por trazos", lambda: self._set_draw_tool(nid, "eraser"), checked=self._draw_tool == "eraser")
        palette = tools.add_section("Color del lápiz")
        for color, label in zip(["#0f172a", *PALETTE], ["Negro", *TodoListWidget.COLOR_NAMES]):
            palette.add_command(label, lambda c=color: self._set_draw_tool(nid, "pencil", color=c), swatch=color)
        widths = tools.add_section("Grosor")
        for width in (1, 3, 5, 8, 12, 20):
            widths.add_command(str(width), lambda v=width: self._set_draw_tool(nid, "pencil", width=v), checked=self._pen_width == width)
        menu.add_command("Desfijar nota" if note.get("pinned") else "Fijar nota",
                         lambda: self._change_note(nid, pinned=not note.get("pinned", False)),
                         icon="unpin" if note.get("pinned") else "pin")
        menu.add_command("Copiar como imagen", lambda: self._copy(True, note), icon="copy")
        menu.add_command("Eliminar nota", lambda: self._delete_note(nid), danger=True, icon="delete")
        x = event.x_root if event else self.window.winfo_rootx() + self.win_w - 30
        y = event.y_root if event else self.window.winfo_rooty() + 100
        menu.show(x, y)

    def _set_draw_tool(self, nid, tool, color=None, width=None):
        self._draw_tool = tool
        if color:
            self._pen_color = color
        if width:
            self._pen_width = width
        self._open_editor(nid, "draw")

    def _draw_point(self, event):
        x, y, w, h = self._sketch_box
        scale = min(w / DRAW_W, h / DRAW_H)
        x += (w - DRAW_W * scale) / 2
        y += (h - DRAW_H * scale) / 2
        return [round(max(0, min(DRAW_W, (event.x - x) / scale)), 2),
                round(max(0, min(DRAW_H, (event.y - y) / scale)), 2)]

    def _start_stroke(self, event):
        self._draw_history.append(copy.deepcopy(self._editing_note["strokes"]))
        del self._draw_history[:-40]
        self._draw_future.clear()
        point = self._draw_point(event)
        if self._draw_tool == "eraser":
            self._stroke = "eraser"
            self._erase(point)
        else:
            self._stroke = {"color": self._pen_color, "width": self._pen_width, "points": [point]}
            self._editing_note["strokes"].append(self._stroke)
        self.canvas.focus_set()
        self._render()

    def _erase(self, point):
        def hit(stroke):
            points = stroke["points"]
            for a, b in zip(points, points[1:] or points):
                dx, dy = b[0] - a[0], b[1] - a[1]
                length = dx * dx + dy * dy
                t = max(0, min(1, ((point[0] - a[0]) * dx + (point[1] - a[1]) * dy) / length)) if length else 0
                if math.hypot(point[0] - a[0] - t * dx, point[1] - a[1] - t * dy) <= max(12, stroke["width"] / 2 + 8):
                    return True
            return False
        self._editing_note["strokes"] = [s for s in self._editing_note["strokes"] if not hit(s)]

    def _cancel_card_gesture(self):
        if self._drag_page_job:
            self.root.after_cancel(self._drag_page_job)
            self._drag_page_job = None
        self._drag_page_direction = 0
        if self._card_drag or self._card_resize:
            self.is_dragging = False
            self._set_cursor("")
        self._card_drag = None
        self._card_resize = None
        self._press = None

    def _reorder_note(self, nid, target, after):
        notes = self._ordered_notes()
        source = next((n for n in notes if n["id"] == nid), None)
        destination = next((n for n in notes if n["id"] == target), None)
        if not source or not destination or nid == target or bool(source.get("pinned")) != bool(destination.get("pinned")):
            return
        ids = [n["id"] for n in notes if n["id"] != nid]
        ids.insert(ids.index(target) + int(after), nid)
        self.set_cfg("note_order", ids)
        self._render()
        self._page = next((i for i, page in enumerate(self._card_pages) if nid in page), self._page)

    def _drag_page_step(self):
        self._drag_page_job = None
        if not self._card_drag or not self._card_drag["active"] or not self._drag_page_direction:
            return
        page = max(0, min(self._pages - 1, self._page + self._drag_page_direction))
        if page != self._page:
            self._page = page
            self._card_drag["target"] = None
            self._render()
            self._drag_page_job = self.root.after(650, self._drag_page_step)

    def _grid_resize_targets(self, state):
        targets = []
        seen = set()
        space = state["grid_bottom"] - state["grid_top"]
        for divisions in (2, 3, 4):
            unit = (space - (divisions - 1) * state["gap"]) / divisions
            if unit <= 0:
                continue
            targets.append({"kind": "fraction_height", "height": round(unit),
                            "label": f"1/{divisions} de alto"})
            for part in range(1, divisions):
                edge = round(state["grid_top"] + part * unit + (part - 1) * state["gap"])
                if edge not in seen:
                    seen.add(edge)
                    targets.append({"kind": "fraction", "height": edge - state["top"],
                                    "line": edge, "label": f"{part}/{divisions}"})
        return targets

    def _update_resize_height(self, raw, alt=False):
        state = self._card_resize
        if state is None:
            return
        scale = self._get_effective_scale()
        minimum = min(int(130 * scale), state["maximum"])
        raw = max(minimum, min(state["maximum"], raw))
        state["raw"], state["alt"] = raw, alt
        guide = state["guide"]
        if alt:
            guide = None
        else:
            candidates = []
            for nid, rect in state["references"].items():
                if nid == state["id"]:
                    continue
                for kind, height in (("bottom", rect[3] - state["top"]), ("height", rect[3] - rect[1])):
                    if minimum <= height <= state["maximum"] and abs(raw - height) <= 6 * scale:
                        candidates.append({"id": nid, "kind": kind, "height": height})
            candidates.extend(target for target in self._grid_resize_targets(state)
                              if minimum <= target["height"] <= state["maximum"] and abs(raw - target["height"]) <= 6 * scale)
            locked = guide and guide["kind"] != "step" and abs(raw - guide["height"]) <= 10 * scale
            if not locked:
                guide = min(candidates, key=lambda item: (abs(raw - item["height"]),
                            {"bottom": 0, "height": 1, "fraction": 2, "fraction_height": 3}[item["kind"]]), default=None)
                if guide is None:
                    step_height = round(round(raw / (8 * scale)) * 8 * scale)
                    if minimum <= step_height <= state["maximum"] and abs(raw - step_height) <= 2 * scale:
                        guide = {"kind": "step", "height": step_height, "label": "Paso de 8 px"}
        state["guide"] = guide
        state["current"] = guide["height"] if guide else raw

    def _resize_modifier(self, event):
        if self._card_resize:
            self._update_resize_height(self._card_resize["raw"], event.type == tk.EventType.KeyPress)
            self._render()
            return "break"

    def _render_resize_guides(self, image, draw, font, scale, width, height):
        state = self._card_resize
        if state is None:
            return
        rect = self._card_rects.get(state["id"])
        if rect is None:
            return
        color = "#38bdf8"
        guide = state["guide"]
        if guide:
            reference = self._card_rects.get(guide.get("id"))
            if guide["kind"] in ("bottom", "fraction", "step"):
                left = min(rect[0], reference[0]) if reference else rect[0]
                right = max(rect[2], reference[2]) if reference else rect[2]
                if guide["kind"] == "fraction":
                    left, right = 14 * scale, width - 14 * scale
                step = max(4, int(8 * scale))
                for x in range(int(left), int(right), step):
                    draw.line((x, rect[3], min(right, x + step * 0.6), rect[3]), fill=color, width=max(1, int(scale)))
            else:
                for box in (rect, reference):
                    if box is None:
                        continue
                    x = box[2] - int(5 * scale)
                    draw.line((x, box[1] + 2, x, box[3] - 2), fill=color, width=max(1, int(scale)))
                    for y in (box[1] + 2, box[3] - 2):
                        draw.line((x - 4 * scale, y, x + 2 * scale, y), fill=color, width=max(1, int(scale)))
        label = f"Alto: {round(state['current'] / scale)} px"
        if state["alt"]:
            label += " · Libre (Alt)"
        elif guide:
            label += " · " + {"bottom": "Alineado", "height": "Mismo alto"}.get(guide["kind"], guide.get("label", ""))
        else:
            label += " · Alt: libre"
        badge_w = min(width - 16, int(draw.textlength(label, font=font) + 18 * scale))
        x = max(8, min(width - badge_w - 8, int((rect[0] + rect[2] - badge_w) / 2)))
        y = max(4, min(height - int(30 * scale), int(rect[3] - 34 * scale)))
        alpha_rounded_rect(image, (x, y, x + badge_w, y + int(25 * scale)), radius=int(7 * scale),
                           fill=(15, 23, 42, 240), outline=(56, 189, 248, 230))
        draw.text((x + badge_w / 2, y + 12 * scale), self._fit(label, font, badge_w - 12 * scale),
                  fill="#f8fafc", font=font, anchor="mm")

    def _drag_cards(self, event):
        s = self._get_effective_scale()
        if self._card_resize:
            state = self._card_resize
            self._update_resize_height(state["height"] + event.y - state["start_y"],
                                       bool(event.state & (8 | 0x20000)))
            self._render()
            return
        state = self._card_drag
        state["point"] = (event.x, event.y)
        if not state["active"]:
            if math.hypot(event.x - state["start"][0], event.y - state["start"][1]) < 5 * s:
                return
            state["active"] = True
        source = next((n for n in self._notes() if n["id"] == state["id"]), {})
        candidates = [(nid, rect) for nid, rect in self._card_rects.items() if nid != state["id"]
                      and any(n["id"] == nid and bool(n.get("pinned")) == bool(source.get("pinned")) for n in self._notes())]
        if candidates:
            target, rect = min(candidates, key=lambda item: (
                max(item[1][0] - event.x, 0, event.x - item[1][2]) ** 2
                + max(item[1][1] - event.y, 0, event.y - item[1][3]) ** 2))
            state["target"] = target
            state["after"] = event.y >= (rect[1] + rect[3]) / 2
        else:
            state["target"] = None
        direction = -1 if event.y < self._card_top + 12 * s else 1 if event.y > self._card_bottom - 12 * s else 0
        if direction != self._drag_page_direction:
            if self._drag_page_job:
                self.root.after_cancel(self._drag_page_job)
                self._drag_page_job = None
            self._drag_page_direction = direction
            if direction:
                self._drag_page_job = self.root.after(600, self._drag_page_step)
        self._render()

    def _drag_inline(self, event):
        if self._card_drag or self._card_resize:
            self._drag_cards(event)
        elif self._selecting_text and self._inline_editor:
            self._inline_editor.pointer(event.x, event.y, extend=True)
        elif self._stroke is not None:
            point = self._draw_point(event)
            if self._stroke == "eraser":
                self._erase(point)
            elif point != self._stroke["points"][-1]:
                self._stroke["points"].append(point)
            self._render()
        else:
            self._on_drag_move(event)
