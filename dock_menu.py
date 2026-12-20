from functools import lru_cache

from PIL import Image, ImageDraw, ImageFont, ImageOps

from custom_menu import CustomMenu
from window_utils import resolve_styled_font, set_native_blur


_GLYPHS = {
    "picture": "\ue91b", "rename": "\ue70f", "unpin": "\ue77a",
    "show": "\ue7b3", "pin": "\ue718", "close": "\ue711",
    "open": "\ue8a7", "new": "\ue78b", "folder": "\ue8b7",
    "share": "\ue72d", "size": "\ue740", "more": "\ue712",
    "move": "\ue8de", "stop": "\uea39", "windows": "\ue7f4",
    "add": "\ue710", "apps": "\ue8b7", "icons": "\ue8a9", "position": "\ue7c4",
    "settings": "\ue713", "exit": "\uf3b1", "run": "\ue768",
    "clock": "\ue823", "battery": "\ue83f", "separator": "\ue738",
    "style": "\ue790", "font": "\ue8d2",
    "delete": "\ue74d", "copy": "\ue8c8", "search": "\ue721", "refresh": "\ue72c",
    "tag": "\ue8ec", "city": "\ue707", "alarm": "\uea8f", "timer": "\ue916",
    "minimize": "\ue921", "up": "\ue70e", "down": "\ue70d", "panel": "\ue8a1",
    "check": "\ue73e", "left": "\ue76b", "right": "\ue76c",
    "cut": "\ue8c6", "paste": "\ue77f", "undo": "\ue7a7",
    "info": "\ue946", "archive": "\ue7b8",
}


@lru_cache(maxsize=16)
def _symbol_font(size):
    for name in ("SegoeIcons.ttf", "segmdl2.ttf"):
        try:
            return ImageFont.truetype(name, size)
        except OSError:
            pass
    return None


def _fit(text, font, space):
    if font.getlength(text) <= space:
        return text
    lo, hi = 0, len(text)
    while lo < hi:
        mid = (lo + hi + 1) // 2
        if font.getlength(text[:mid] + "…") <= space:
            lo = mid
        else:
            hi = mid - 1
    return text[:lo].rstrip() + "…"


class DockMenu(CustomMenu):
    """Shared Dockbar and widget menu. Flyouts inherit the root palette."""

    def __init__(self, parent, theme="black", **kwargs):
        super().__init__(parent, **kwargs)
        self.light = self._root_menu.light if self._is_submenu else theme == "porcelain"
        self.blurred = False

    @classmethod
    def for_desktop(cls, parent, config):
        return cls(parent, theme=config.data.get("appearance", {}).get("dock_menu_theme", "black"))

    def add_identity(self, name, subtitle, image, actions):
        self.items.append(dict(type="identity", label=name, subtitle=subtitle, image=image))
        self.add_separator()
        self.items.append(dict(type="buttons", actions=[
            dict(type="item", icon=icon, label=label, command=command) for icon, label, command in actions
        ]))

    def arrange_as_buttons(self, count):
        self.items[-count:] = [dict(type="buttons", actions=self.items[-count:])]

    def add_command(self, label, command, *, icon=None, **kwargs):
        super().add_command(label, command, **kwargs)
        self.items[-1]["icon"] = icon

    def add_section(self, label, *, icon=None, **kwargs):
        section = super().add_section(label, **kwargs)
        self.items[-1]["icon"] = icon
        return section

    def _build_layout(self, compact_ratio=1.0):
        s = self.scale
        self._draw_scale = s * min(1, compact_ratio / 0.82)
        self.corner_radius = round(18 * self._draw_scale)
        self.width = self._compute_width() if self._is_submenu else round(324 * max(1, self._draw_scale))
        rows = []
        y = 8
        heights = {"identity": 49, "buttons": 72, "header": 25, "separator": 11}
        for item in self.items:
            kind = item["type"]
            if kind == "separator" and (not rows or rows[-1][2]["kind"] == "separator"):
                continue
            h = heights.get(kind, 33)
            top, bottom = round(y * s * compact_ratio), round((y + h) * s * compact_ratio)
            if kind == "buttons":
                actions = item["actions"]
                gap, margin = round(6 * self._draw_scale), round(12 * self._draw_scale)
                step = (self.width - 2 * margin + gap) / len(actions)
                for i, action in enumerate(actions):
                    bounds = (margin + round(i * step), margin + round((i + 1) * step) - gap)
                    row = dict(action, kind=action["type"], bounds=bounds, ref=action)
                    rows.append((top, bottom - round(6 * s * compact_ratio), row))
            else:
                row = dict(item, kind=kind, ref=item)
                if kind == "item" and "\t" in row["label"]:
                    row["label"], row["shortcut"] = row["label"].split("\t", 1)
                rows.append((top, bottom, row))
            y += h
        self._layout = rows
        self._cur_h = round((y + 8) * s * compact_ratio)
        return rows, [], self._cur_h

    def _render(self, h, x=None, y=None):
        if self.top_hwnd:
            self.blurred = set_native_blur(self.top_hwnd, True, box=(1, 1, self.width, h),
                                           radius=self.corner_radius)
        super()._render(h, x, y)

    def render_to_pil(self):
        if not self._layout:
            self._build_layout()
        w, h, s = self.width, self._cur_h, self._draw_scale
        light = self.light
        bg = (248, 247, 251) if light else (24, 24, 27)
        fg = "#211F29" if light else "#F3F3F5"
        muted = "#635F70" if light else "#B7B7C0"
        red = "#AF2634" if light else "#FF8384"
        hover = (133, 82, 204, 36) if light else (255, 255, 255, 42)
        danger_hover = (238, 58, 69, 33)
        tile = (31, 24, 50, 17) if light else (255, 255, 255, 23)
        divider = (38, 28, 54, 44) if light else (255, 255, 255, 43)
        accent = "#693BA5" if light else "#FFFFFF"
        img = Image.new("RGBA", (w, h))
        ImageDraw.Draw(img).rounded_rectangle((1, 1, w - 2, h - 2), self.corner_radius,
                                              fill=(*bg, 211 if self.blurred else 239))
        overlay = Image.new("RGBA", img.size)
        draw = ImageDraw.Draw(overlay)
        font, semibold, _, _ = self._get_fonts(s)
        small = resolve_styled_font(size=12 * s)
        title = resolve_styled_font(size=17 * s, bold=True)
        pad = round(18 * s)
        gutter = not self._is_submenu or any(r.get("checked") is not None for _, _, r in self._layout)
        swatches = any(r.get("swatch") for _, _, r in self._layout)

        def symbol(key, x, y, size, color):
            face = _symbol_font(round(size * s))
            if key and face:
                draw.text((x, y), _GLYPHS[key], font=face, fill=color, anchor="mm")

        for index, (top, bottom, row) in enumerate(self._layout):
            kind = row["kind"]
            mid = (top + bottom) // 2
            active = index == self.hovered_row_idx or (kind == "section" and self._active_section_ref is row["ref"])
            if kind == "separator":
                draw.line((pad, mid, w - pad, mid), fill=divider)
            elif kind == "identity":
                side = min(round(36 * s), bottom - top - 2)
                icon = row["image"]
                if icon is not None:
                    thumb = ImageOps.contain(icon, (side, side), Image.Resampling.LANCZOS)
                    overlay.alpha_composite(thumb.convert("RGBA"),
                                            (pad + (side - thumb.width) // 2, mid - thumb.height // 2))
                else:
                    symbol("icons", pad + side // 2, mid, 24, muted)
                x = pad + side + round(12 * s)
                draw.text((x, mid - round(9 * s)), _fit(row["label"], title, w - x - pad),
                          fill=fg, font=title, anchor="lm")
                draw.text((x, mid + round(10 * s)), row["subtitle"], fill=muted, font=small, anchor="lm")
            elif kind == "header":
                draw.text((pad, mid), _fit(row["label"], semibold, w-2*pad), fill=muted, font=semibold, anchor="lm")
            elif "bounds" in row:
                left, right = row["bounds"]
                x = (left + right) // 2
                danger = row["icon"] in ("unpin", "close")
                fill = danger_hover if danger else hover
                draw.rounded_rectangle((left, top, right - 1, bottom - 1), round(10 * s),
                                       fill=fill if active else tile)
                color = (red if danger else accent) if active else fg
                symbol(row["icon"], x, mid - round(10 * s), 22, color)
                draw.text((x, mid + round(14 * s)), row["label"], fill=color, font=small, anchor="mm")
            else:
                danger = row.get("danger")
                if active:
                    draw.rounded_rectangle((round(8 * s), top, w - round(8 * s), bottom - 1),
                                           round(8 * s), fill=danger_hover if danger else hover)
                color = red if danger else accent if active else fg
                if active and row.get("accent"):
                    color = row["accent"]
                    if light:
                        color = "#805600" if color == self.YELLOW else red
                icon = row.get("icon")
                x = pad
                if gutter:
                    symbol("check" if row.get("checked") else icon, pad + round(8 * s), mid, 16, color)
                    x += round(32 * s)
                if swatches:
                    if row.get("swatch"):
                        r = round(7 * s)
                        draw.rounded_rectangle((x, mid-r, x+2*r, mid+r), radius=round(4*s),
                                               fill=row["swatch"], outline=divider)
                    x += round(23 * s)
                right = w - pad
                if row.get("shortcut"):
                    draw.text((right, mid), row["shortcut"], fill=muted, font=small, anchor="rm")
                    right -= round(small.getlength(row["shortcut"]) + 12 * s)
                if kind == "section":
                    side = self._submenu_side if self._active_section_ref is row["ref"] else "right"
                    symbol(side, right - round(6 * s), mid, 11, color if active else muted)
                    right -= round(21 * s)
                draw.text((x, mid), _fit(row["label"], font, right - x), fill=color, font=font, anchor="lm")
        return Image.alpha_composite(img, overlay)
