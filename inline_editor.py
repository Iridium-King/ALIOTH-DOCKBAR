import re

from PIL import Image, ImageDraw

from window_utils import force_window_foreground, resolve_styled_font


class CanvasTextEditor:
    """Text input painted on the existing layered widget, without another window."""

    def __init__(self, owner, text="", runs=None, on_change=None, on_finish=None,
                 single_line=False, enter_finishes=False, rich=False):
        self.owner = owner
        self.text = text
        self.styles = [(False, False)] * len(text)
        if runs and "".join(r.get("text", "") for r in runs) == text:
            self.styles = [style for run in runs
                           for style in [(bool(run.get("bold")), bool(run.get("italic")))]
                           for _ in run.get("text", "")]
        self.cursor = self.anchor = len(text)
        self.typing = self.styles[-1] if self.styles else (False, False)
        self.on_change = on_change
        self.on_finish = on_finish
        self.single_line = single_line
        self.enter_finishes = enter_finishes
        self.rich = rich
        self.rect = (0, 0, 0, 0)
        self.lines = []
        self.scroll = 0
        self.line_h = 18
        self.padding = 4
        self._ascent = 14
        self.visible_rows = 1
        self._layout_key = None
        self._history = []
        self._future = []
        self._blink_job = None
        self._caret = True
        self._closed = False
        self._ensure_caret = True

    def blur(self):
        def finish():
            if not self._closed and self.owner.canvas and self.owner.canvas.focus_displayof() is not self.owner.canvas:
                if self.on_finish:
                    self.on_finish()
        self.owner.root.after_idle(finish)

    def focus(self):
        force_window_foreground(self.owner.window, self.owner.top_hwnd, self.owner.canvas)
        if self._blink_job is None:
            self._blink_job = self.owner.root.after(550, self._blink)

    def _blink(self):
        self._blink_job = None
        if not self._closed and not self.owner._panel_sleeping:
            self._caret = not self._caret
            self.owner._render()
            if not self._closed:
                self._blink_job = self.owner.root.after(550, self._blink)

    def close(self):
        self._closed = True
        if self._blink_job is not None:
            self.owner.root.after_cancel(self._blink_job)
            self._blink_job = None

    def runs(self):
        result = []
        for char, (bold, italic) in zip(self.text, self.styles):
            if result and (result[-1]["bold"], result[-1]["italic"]) == (bold, italic):
                result[-1]["text"] += char
            else:
                result.append({"text": char, "bold": bold, "italic": italic})
        return result

    def _snapshot(self):
        return self.text, self.styles[:], self.cursor, self.anchor

    def _remember(self):
        self._history.append(self._snapshot())
        del self._history[:-60]
        self._future.clear()

    def _changed(self):
        self._layout_key = None
        self._caret = True
        self._ensure_caret = True
        if self.on_change:
            self.on_change()
        self.owner._render()

    def replace_selection(self, value):
        if self.single_line:
            value = value.replace("\r", " ").replace("\n", " ")
        else:
            value = value.replace("\r\n", "\n").replace("\r", "\n")
        a, b = sorted((self.cursor, self.anchor))
        self._remember()
        self.text = self.text[:a] + value + self.text[b:]
        self.styles[a:b] = [self.typing] * len(value)
        self.cursor = self.anchor = a + len(value)
        self._changed()

    def toggle(self, index):
        if not self.rich:
            return
        a, b = sorted((self.cursor, self.anchor))
        style = list(self.typing)
        style[index] = not (all(v[index] for v in self.styles[a:b]) if a != b else style[index])
        self.typing = tuple(style)
        if a != b:
            self._remember()
            for pos in range(a, b):
                current = list(self.styles[pos])
                current[index] = style[index]
                self.styles[pos] = tuple(current)
            self._changed()
        else:
            self.owner._render()

    def undo(self, redo=False):
        source, target = (self._future, self._history) if redo else (self._history, self._future)
        if source:
            target.append(self._snapshot())
            self.text, self.styles, self.cursor, self.anchor = source.pop()
            self._changed()

    def _move(self, index, shift=False):
        self.cursor = max(0, min(len(self.text), index))
        if not shift:
            self.anchor = self.cursor
        if self.styles:
            self.typing = self.styles[max(0, self.cursor - 1)]
        self._caret = True
        self._ensure_caret = True
        self.owner._render()

    def _row(self):
        return next((i for i in range(len(self.lines) - 1, -1, -1)
                     if self.cursor >= self.lines[i][0]), 0)

    def _x(self, row, index):
        for pos, x, _char, _font, width in self.lines[row][2]:
            if pos >= index:
                return x
        glyphs = self.lines[row][2]
        return glyphs[-1][1] + glyphs[-1][4] if glyphs else 0

    def _index_at(self, row, x):
        start, end, glyphs = self.lines[max(0, min(len(self.lines) - 1, row))]
        for pos, gx, _char, _font, width in glyphs:
            if x < gx + width / 2:
                return pos
        return end

    def contains(self, x, y):
        a, b, c, d = self.rect
        return a <= x <= c and b <= y <= d

    def pointer(self, x, y, extend=False, word=False):
        if not self.lines:
            return
        row = self.scroll + int((y - self.rect[1] - self.padding) / self.line_h)
        index = self._index_at(row, x - self.rect[0] - self.padding)
        if word and self.text:
            a = b = min(index, len(self.text) - 1)
            while a > 0 and not self.text[a - 1].isspace():
                a -= 1
            while b < len(self.text) and not self.text[b].isspace():
                b += 1
            self.anchor, self.cursor = a, b
            self.owner._render()
        else:
            self._move(index, extend)

    def wheel(self, delta):
        self.scroll = max(0, min(max(0, len(self.lines) - self.visible_rows),
                                 self.scroll + (-2 if delta > 0 else 2)))
        self.owner._render()

    def key(self, event):
        ctrl, shift = bool(event.state & 4), bool(event.state & 1)
        if event.state & (8 | 0x20000) and event.char and event.char.isprintable():
            ctrl = False
        key = event.keysym.lower()
        a, b = sorted((self.cursor, self.anchor))
        if ctrl:
            if key == "a":
                self.anchor, self.cursor = 0, len(self.text)
            elif key in ("c", "x"):
                if a != b:
                    self.owner.root.clipboard_clear()
                    self.owner.root.clipboard_append(self.text[a:b])
                    if key == "x":
                        self.replace_selection("")
            elif key == "v":
                try:
                    self.replace_selection(self.owner.root.clipboard_get())
                except Exception:
                    pass
            elif key in ("z", "y"):
                self.undo(key == "y" or shift)
            elif key in ("b", "i"):
                self.toggle(0 if key == "b" else 1)
            elif key == "s":
                if self.on_change:
                    self.on_change()
            elif key not in ("left", "right", "home", "end", "return"):
                return "break"
            if key not in ("left", "right", "home", "end", "return"):
                self.owner._render()
                return "break"
        if key in ("return", "kp_enter"):
            if self.single_line or ctrl or (self.enter_finishes and not shift):
                if self.on_finish:
                    self.on_finish()
            else:
                self.replace_selection("\n")
        elif key == "escape":
            if self.on_finish:
                self.on_finish()
        elif key in ("backspace", "delete"):
            if a == b:
                self.anchor = max(0, a - 1) if key == "backspace" else min(len(self.text), b + 1)
            if self.cursor != self.anchor:
                self.replace_selection("")
        elif key in ("left", "right"):
            step = -1 if key == "left" else 1
            target = (a if step < 0 else b) if a != b and not shift else self.cursor + step
            if ctrl:
                if step < 0:
                    match = re.search(r"\S+\s*$", self.text[:self.cursor])
                    target = match.start() if match else 0
                else:
                    match = re.search(r"\S+\s*", self.text[self.cursor:])
                    target = self.cursor + match.end() if match else len(self.text)
            self._move(target, shift)
        elif key in ("home", "end"):
            if ctrl:
                target = 0 if key == "home" else len(self.text)
            else:
                row = self._row()
                target = self.lines[row][0 if key == "home" else 1] if self.lines else 0
            self._move(target, shift)
        elif key in ("up", "down", "prior", "next") and self.lines:
            row = self._row()
            step = -1 if key in ("up", "prior") else 1
            if key in ("prior", "next"):
                step *= self.visible_rows
            self._move(self._index_at(row + step, self._x(row, self.cursor)), shift)
        elif key == "tab":
            self.replace_selection("    ")
        elif event.char and (event.char.isprintable() or event.char == "\t"):
            self.replace_selection(event.char)
        self.owner._render()
        return "break"

    def draw(self, image, rect, size=12, scale=1, fg="#f8fafc", placeholder="Escribe aquí…"):
        self.rect = tuple(int(v) for v in rect)
        x1, y1, x2, y2 = self.rect
        width, height = max(1, x2 - x1), max(1, y2 - y1)
        font_size = max(9, int(size * scale))
        self.padding = max(4, int(4 * scale))
        pad = self.padding
        cache_key = (self.text, tuple(self.styles), width, font_size, pad)
        if cache_key != self._layout_key:
            fonts = {style: resolve_styled_font("Segoe UI", font_size, bold=style[0], italic=style[1])
                     for style in ((False, False), (True, False), (False, True), (True, True))}
            self._ascent = max(font.getmetrics()[0] for font in fonts.values())
            descent = max(font.getmetrics()[1] for font in fonts.values())
            self.line_h = self._ascent + descent + max(2, int(2 * scale))
            self.lines = []
            start, x, glyphs = 0, 0, []
            for token in re.finditer(r"\n|[^\S\n]+|[^\s]+", self.text):
                value = token.group()
                if value == "\n":
                    self.lines.append((start, token.start(), glyphs))
                    start, x, glyphs = token.end(), 0, []
                    continue
                token_width = sum(fonts[self.styles[i]].getlength(self.text[i]) for i in range(token.start(), token.end()))
                if x and x + token_width > width - 2 * pad - 6:
                    self.lines.append((start, token.start(), glyphs))
                    start, x, glyphs = token.start(), 0, []
                for i in range(token.start(), token.end()):
                    font = fonts[self.styles[i]]
                    cw = font.getlength(self.text[i])
                    if x and x + cw > width - 2 * pad - 6:
                        self.lines.append((start, i, glyphs))
                        start, x, glyphs = i, 0, []
                    glyphs.append((i, x, self.text[i], font, cw))
                    x += cw
            self.lines.append((start, len(self.text), glyphs))
            self._layout_key = cache_key
        self.visible_rows = max(1, (height - 2 * pad) // self.line_h)
        row = self._row()
        if self._ensure_caret:
            self.scroll = max(0, min(self.scroll, row))
            if row >= self.scroll + self.visible_rows:
                self.scroll = row - self.visible_rows + 1
            self._ensure_caret = False
        layer = Image.new("RGBA", (width, height), (0, 0, 0, 0))
        draw = ImageDraw.Draw(layer)
        a, b = sorted((self.cursor, self.anchor))
        for line_index, (_start, _end, glyphs) in enumerate(self.lines[self.scroll:self.scroll + self.visible_rows]):
            y = pad + line_index * self.line_h
            for pos, x, char, font, cw in glyphs:
                if a <= pos < b:
                    draw.rectangle((pad + x, y, pad + x + cw, y + self.line_h), fill=(37, 99, 235, 210))
                draw.text((pad + x, y + self._ascent), char, font=font, fill=fg, anchor="ls")
        if not self.text and placeholder:
            draw.text((pad, pad + self._ascent), placeholder, font=resolve_styled_font("Segoe UI", font_size), fill="#94a3b8", anchor="ls")
        if self._caret and self.scroll <= row < self.scroll + self.visible_rows:
            x = pad + self._x(row, self.cursor)
            y = pad + (row - self.scroll) * self.line_h
            draw.line((x, y, x, min(height - 1, y + self.line_h - 2)), fill=fg, width=max(1, int(scale)))
        if len(self.lines) > self.visible_rows:
            thumb = max(8, height * self.visible_rows / len(self.lines))
            top = (height - thumb) * self.scroll / max(1, len(self.lines) - self.visible_rows)
            draw.rounded_rectangle((width - 4, top, width - 2, top + thumb), radius=1, fill="#64748b")
        image.alpha_composite(layer, (x1, y1))
