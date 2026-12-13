import ctypes
from pathlib import Path
import queue
import threading
import time
import tkinter as tk
import uuid
from types import SimpleNamespace
from ctypes import wintypes
from datetime import datetime, timezone
from functools import lru_cache
from tkinter import colorchooser
from urllib.parse import urlencode
import webbrowser

from PIL import ImageDraw

from desktop_widgets import BaseDesktopWidget, _apply_win11_rounded_modal, _hex_to_rgb
from window_utils import alpha_rounded_rect, fit_window_to_screen, get_screen_metrics, settings_gear_icon


class _SystemTime(ctypes.Structure):
    _fields_ = [(name, wintypes.WORD) for name in
                ("year", "month", "weekday", "day", "hour", "minute", "second", "millisecond")]


class _TimeZone(ctypes.Structure):
    _fields_ = [("bias", wintypes.LONG), ("standard_name", wintypes.WCHAR * 32),
                ("standard_date", _SystemTime), ("standard_bias", wintypes.LONG),
                ("daylight_name", wintypes.WCHAR * 32), ("daylight_date", _SystemTime),
                ("daylight_bias", wintypes.LONG), ("key", wintypes.WCHAR * 128),
                ("disabled", ctypes.c_ubyte)]


@lru_cache(maxsize=1)
def time_zones():
    zones = {}
    index = 0
    while True:
        zone = _TimeZone()
        result = ctypes.windll.advapi32.EnumDynamicTimeZoneInformation(index, ctypes.byref(zone))
        if result == 259:
            return zones
        if result:
            raise OSError(result, "No se pudieron leer las zonas horarias de Windows")
        zones[zone.key] = zone
        index += 1


def zoned_time(key, utc):
    utc = utc.astimezone(timezone.utc)
    source = _SystemTime(utc.year, utc.month, 0, utc.day, utc.hour, utc.minute, utc.second, 0)
    result = _SystemTime()
    zone = time_zones()[key] if key is not None else None
    if not ctypes.windll.kernel32.SystemTimeToTzSpecificLocalTimeEx(
            ctypes.byref(zone) if zone is not None else None, ctypes.byref(source), ctypes.byref(result)):
        raise ctypes.WinError()
    return datetime(result.year, result.month, result.day, result.hour, result.minute, result.second)


@lru_cache(maxsize=128)
def windows_zone(iana_zone):
    if not isinstance(iana_zone, str) or not iana_zone or len(iana_zone) > 128:
        raise ValueError('Zona horaria de ciudad inválida')
    function = ctypes.WinDLL('icu.dll').ucal_getWindowsTimeZoneID
    function.argtypes = [ctypes.c_wchar_p, ctypes.c_int32, ctypes.c_wchar_p, ctypes.c_int32,
                        ctypes.POINTER(ctypes.c_int32)]
    function.restype = ctypes.c_int32
    result, error = ctypes.create_unicode_buffer(128), ctypes.c_int32()
    length = function(iana_zone, -1, result, len(result), ctypes.byref(error))
    if error.value > 0 or not 0 < length < len(result) or result.value not in time_zones():
        raise ValueError('No se pudo identificar la zona horaria de la ciudad')
    return result.value


def resolve_city_zone(client, city):
    from weather_widget import location_key
    key, now = location_key(city), time.time()
    with client.lock:
        cached = client.cache.get('time_zones', {}).get(key)
        if cached and cached.get('expires', 0) > now and cached.get('zone') in time_zones():
            return {**city, 'zone': cached['zone'], 'iana_zone': cached['iana_zone']}
    data, _ = client.request('https://timeapi.io/api/timezone/coordinate?'+urlencode(
        {'latitude': round(float(city['lat']), 4), 'longitude': round(float(city['lon']), 4)}))
    iana = data.get('timeZone', '')
    zone = windows_zone(iana)
    with client.lock:
        zones = client.cache.setdefault('time_zones', {})
        zones[key] = {'zone': zone, 'iana_zone': iana, 'expires': now+30*86400}
        while len(zones) > 40:
            zones.pop(next(iter(zones)))
        client._save()
    return {**city, 'zone': zone, 'iana_zone': iana}


def duration_text(seconds):
    hundredths = max(0, int(seconds * 100))
    total, fraction = divmod(hundredths, 100)
    hours, remainder = divmod(total, 3600)
    minutes, secs = divmod(remainder, 60)
    return f"{hours:02}:{minutes:02}:{secs:02}.{fraction:02}"


class Stopwatch:
    def __init__(self, clock=None):
        self.clock = clock or time.perf_counter
        self.accumulated = 0.0
        self.started = None
        self.laps = []

    @property
    def running(self):
        return self.started is not None

    def elapsed(self):
        return self.accumulated + (self.clock() - self.started if self.running else 0)

    def toggle(self):
        if self.running:
            self.accumulated = self.elapsed()
            self.started = None
        else:
            self.started = self.clock()

    def reset(self):
        self.accumulated = 0.0
        self.started = None
        self.laps.clear()

    def lap(self):
        if self.running and len(self.laps) < 100:
            self.laps.append(self.elapsed())


class _TimeWidget(BaseDesktopWidget):
    def __init__(self, root, config_mgr, widget_id, height, on_open_settings=None):
        super().__init__(root, config_mgr, widget_id, default_x=380, default_y=48,
                         default_w=320, default_h=height, on_open_settings=on_open_settings)
        self._zones = []
        self._hover = None
        self._active_modal = None

    def _min_w(self):
        return int(220 * self.dpi_scale)

    def show(self):
        created = super().show()
        if created and self.canvas:
            self.canvas.bind("<Button-1>", self._click)
            self.canvas.bind("<Motion>", self._motion, add="+")
            self.canvas.bind("<Leave>", self._leave, add="+")
        return created

    def hide(self, animate=True):
        self._close_modal()
        super().hide(animate)

    def _close_modal(self):
        modal, self._active_modal = self._active_modal, None
        if modal is not None and modal.winfo_exists():
            modal.destroy()

    def _hit(self, x, y):
        return next((action for (x1, y1, x2, y2), action in reversed(self._zones)
                     if x1 <= x <= x2 and y1 <= y <= y2), None)

    def _click(self, event):
        action = self._hit(event.x, event.y)
        if action:
            self._act(action)
        else:
            super()._on_drag_start(event)

    def _motion(self, event):
        hover = self._hit(event.x, event.y)
        if hover != self._hover:
            self._hover = hover
            self._render()
        if hover:
            self._set_cursor("hand2")

    def _leave(self, _event):
        if self._hover:
            self._hover = None
            self._render()

    def _button(self, image, draw, rect, label, action, accent=False):
        s = self._get_effective_scale()
        hovered = self._hover == action
        fill = (16, 185, 129, 210 if hovered else 170) if accent else (148, 163, 184, 48 if hovered else 24)
        alpha_rounded_rect(image, rect, radius=max(5, round(8*s)), fill=fill)
        cx, cy = (rect[0]+rect[2])/2, (rect[1]+rect[3])/2
        if label == "gear":
            size = max(16, round(18*s))
            image.alpha_composite(settings_gear_icon(size, (226, 232, 240, 245)),
                                  (round(cx-size/2), round(cy-size/2)))
        else:
            font = self._get_styled_font(11.5*s, bold_default=True)
            while len(label) > 1 and draw.textlength(label, font=font) > rect[2]-rect[0]-8*s:
                label = label[:-2] + "…"
            draw.text((cx, cy), label, font=font, fill=(241, 245, 249), anchor="mm")
        self._zones.append((rect, action))

    def _header(self, image, draw, title, add=False):
        self._zones = []
        s = self._get_effective_scale()
        pad, top, size = round(14*s), round(10*s), round(26*s)
        end = self.win_w-pad
        self.min_btn_rect = (0, 0, 0, 0)
        if self._panel_side is None:
            self._draw_min_button(image, draw, end-size, top, end, top+size)
            end -= size+round(6*s)
        self._button(image, draw, (end-size, top, end, top+size), "gear", "settings")
        if add:
            end -= size+round(6*s)
            self._button(image, draw, (end-size, top, end, top+size), "+", "add")
        font = self._get_styled_font(12*s, bold_default=True)
        while len(title) > 1 and draw.textlength(title, font=font) > end-size-pad-8*s:
            title = title[:-2]+"…"
        draw.text((pad, top+size/2), title, font=font, fill=(226, 232, 240), anchor="lm")

    def _settings_menu(self):
        from custom_menu import CustomMenu
        menu = CustomMenu(self.window)
        self._append_common_menu_items(menu)
        menu.show(self.window.winfo_pointerx(), self.window.winfo_pointery())


class StopwatchWidget(_TimeWidget):
    def __init__(self, root, config_mgr, on_open_settings=None):
        super().__init__(root, config_mgr, "stopwatch", 210, on_open_settings)
        self.timer = Stopwatch()
        self._lap_offset = 0

    def _compute_full_dims(self):
        w,h = super()._compute_full_dims()
        if self._panel_side is not None:
            laps = getattr(getattr(self, 'timer', None), 'laps', [])
            h = round((164 + min(4,len(laps))*23*self._get_spacing_mult())*self._get_effective_scale())
            h = min(h,getattr(self,'_panel_body_h',h))
        return w,h

    def show(self):
        created = super().show()
        if created:
            self.canvas.bind("<MouseWheel>", self._wheel)
        return created

    def _start_update_loop(self):
        if self.update_job:
            self.root.after_cancel(self.update_job)
            self.update_job = None
        self._tick()

    def _tick(self):
        self.update_job = None
        if not self.window or self._panel_sleeping:
            return
        self._render()
        if self.timer.running:
            self.update_job = self.root.after(250 if self._is_collapsed_view() else 33, self._tick)

    def _act(self, action):
        if action == "settings":
            self._settings_menu()
            return
        if action == "toggle":
            self.timer.toggle()
        elif action == "reset":
            self.timer.reset()
            self._lap_offset = 0
        elif action == "lap":
            self.timer.lap()
            self._lap_offset = 0
        self._start_update_loop()

    def _wheel(self, event):
        self._lap_offset = max(0, min(max(0, len(self.timer.laps)-1), self._lap_offset + (-1 if event.delta > 0 else 1)))
        self._render()

    def _render(self):
        if not self.window or not self.canvas or self._panel_sleeping:
            return
        if not self.is_resizing:
            self._set_window_size_live(*self._compute_dims())
        elapsed = duration_text(self.timer.elapsed())
        if self._is_collapsed_view():
            self._zones = []
            self._render_collapsed_pill("Cronómetro", elapsed)
            return
        s = self._get_effective_scale()
        w, h = self.win_w, self.win_h
        image = self._build_card_surface(w, h)
        draw = ImageDraw.Draw(image)
        self._header(image, draw, "Cronómetro")
        font = self._get_styled_font(30*s, bold_default=True, default_family="Consolas")
        while font.size > 10 and draw.textlength(elapsed, font=font) > w-28*s:
            font = self._get_styled_font(font.size/self._get_font_scale()-1, bold_default=True, default_family="Consolas")
        draw.text((w/2, 68*s), elapsed, font=font, fill=(248, 250, 252), anchor="mm")
        pad, gap = round(14*s), round(6*s)
        bw = (w-2*pad-2*gap)//3
        toggle_label = "Pausar" if self.timer.running else ("Reanudar" if self.timer.accumulated else "Iniciar")
        for i, (label, action) in enumerate(((toggle_label, "toggle"),
                                              ("Vuelta", "lap"), ("Reiniciar", "reset"))):
            left = pad+i*(bw+gap)
            self._button(image, draw, (left, round(96*s), left+bw, round(124*s)), label, action, i == 0)
        y = round(141*s)
        small = self._get_styled_font(9*s)
        row_h = max(16, round(23*s*self._get_spacing_mult()))
        rows = max(0, 1+int((h-y-10*s)/row_h)) if h > y+10*s else 0
        laps = self.timer.laps
        for index in range(len(laps)-1-self._lap_offset, max(-1, len(laps)-1-self._lap_offset-rows), -1):
            lap = laps[index]
            delta = lap-(laps[index-1] if index else 0)
            draw.text((pad, y), f"Vuelta {index+1:02}", font=small, fill=(148, 163, 184), anchor="lm")
            draw.text((w-pad, y), f"+{duration_text(delta)}", font=small, fill=(226, 232, 240), anchor="rm")
            y += row_h
        if not laps and rows:
            draw.text((w/2, y), "Sin vueltas registradas", font=small, fill=(148, 163, 184), anchor="mm")
        self._render_to_canvas(image, w, h)


class WorldClockWidget(_TimeWidget):
    def __init__(self, root, config_mgr, on_open_settings=None):
        super().__init__(root, config_mgr, "world_clock", 260, on_open_settings)
        self._signature = None
        self._row_offset = 0
        self._city_press = None
        self._city_dragging = False
        self._city_drop_slot = None
        self._city_row_rects = []
        self._city_scroll_job = None
        self._city_scroll_direction = 0
        self._lookup_task = None
        self._lookup_job = None
        self._lookup_ui = None
        self._lookup_id = 0
        self._city_client = None

    def _row_layout(self):
        scale = self._get_effective_scale()
        top = round((46+max(0, self._get_font_scale()-1)*12)*scale)
        return top, round(56*scale*max(.8, self._get_spacing_mult())), round(44*scale)

    def _compute_full_dims(self):
        w,h = super()._compute_full_dims()
        if self._panel_side is not None or self.get_cfg('custom_h') is None:
            top, row, tail = self._row_layout()
            h = top+(min(6,max(1,len(self._cities())))-1)*row+tail
            if self._panel_side is not None:
                h = min(h,getattr(self,'_panel_body_h',h))
        return w,h

    def _cities(self):
        return self.get_cfg("cities", []) or []

    def show(self):
        created = super().show()
        if created:
            self.canvas.bind("<MouseWheel>", self._wheel)
            self.canvas.bind('<B1-Motion>', self._city_motion)
            self.canvas.bind('<ButtonRelease-1>', self._city_release)
        return created

    def hide(self, animate=True):
        self._cancel_city_drag()
        super().hide(animate)

    def set_panel_sleeping(self, sleeping, *, restart=True):
        if sleeping:
            self._cancel_city_drag()
            self._close_modal()
        super().set_panel_sleeping(sleeping, restart=restart)

    def _click(self, event):
        action = self._hit(event.x,event.y)
        if any(city['id'] == action for city in self._cities()):
            self._city_press = (action,event.x,event.y)
            return
        super()._click(event)

    def _city_motion(self, event):
        if not self._city_press:
            return self._on_drag_move(event)
        _,x,y = self._city_press
        if not self._city_dragging and abs(event.x-x)+abs(event.y-y) < 6*self.dpi_scale:
            return
        self._city_dragging = True
        self._city_pointer_y = event.y
        self._city_drop_slot = self._row_offset + sum(event.y > (rect[1]+rect[3])/2 for rect,_ in self._city_row_rects)
        self._set_cursor('fleur')
        self._city_scroll_direction = 0
        if self._city_row_rects:
            if event.y < self._city_row_rects[0][0][1]+12*self.dpi_scale:
                self._city_scroll_direction = -1
            elif event.y > self._city_row_rects[-1][0][3]-12*self.dpi_scale:
                self._city_scroll_direction = 1
        if self._city_scroll_direction and self._city_scroll_job is None:
            self._city_scroll_job = self.root.after(240,self._scroll_city_drag)
        self._render()

    def _scroll_city_drag(self):
        self._city_scroll_job = None
        if not self._city_dragging or not self._city_scroll_direction:
            return
        previous = self._row_offset
        self._row_offset = max(0,min(max(0,len(self._cities())-len(self._city_row_rects)), previous+self._city_scroll_direction))
        if previous != self._row_offset:
            self._city_motion(SimpleNamespace(x=self._city_press[1],y=self._city_pointer_y))

    def _city_release(self, event):
        if not self._city_press:
            return self._on_drag_end(event)
        city_id = self._city_press[0]
        dragging, slot = self._city_dragging, self._city_drop_slot
        self._cancel_city_drag()
        if dragging and slot is not None:
            cities = list(self._cities())
            source = next((i for i,city in enumerate(cities) if city['id'] == city_id), None)
            if source is not None:
                city = cities.pop(source)
                cities.insert(max(0,min(len(cities),slot-(source<slot))),city)
                self.set_cfg('cities',cities)
                self._render()
        else:
            self._edit_city(city_id)

    def _cancel_city_drag(self):
        if self._city_scroll_job:
            self.root.after_cancel(self._city_scroll_job)
            self._city_scroll_job = None
        self._city_press = None
        self._city_dragging = False
        self._city_drop_slot = None
        self._city_scroll_direction = 0
        self._set_cursor('')

    def _start_update_loop(self):
        if self.update_job:
            self.root.after_cancel(self.update_job)
        self._signature = None
        self._tick()

    def _tick(self):
        self.update_job = None
        if not self.window or self._panel_sleeping:
            return
        now = datetime.now(timezone.utc)
        signature = (now.replace(microsecond=0) if self.get_cfg("show_seconds", False)
                     else now.replace(second=0, microsecond=0), tuple(time.tzname))
        if signature != self._signature:
            self._signature = signature
            self._render()
        self.update_job = self.root.after(1000, self._tick)

    def _wheel(self, event):
        self._row_offset = max(0, min(max(0, len(self._cities())-1), self._row_offset + (-1 if event.delta > 0 else 1)))
        self._render()

    def _act(self, action):
        if action == "settings":
            self._settings_menu()
        else:
            self._edit_city(None if action == "add" else action)

    def _toggle(self, key, default):
        self.set_cfg(key, not self.get_cfg(key, default))
        self._signature = None
        self._render()

    def _on_context_menu(self, event):
        self._settings_menu(event)

    def _settings_menu(self, event=None):
        from custom_menu import CustomMenu
        menu = CustomMenu(self.window)
        menu.add_command("Añadir ciudad...", lambda: self._edit_city())
        for city in self._cities():
            section = menu.add_section(city.get("name", "Ciudad"))
            section.add_command("Editar ciudad...", lambda item=city: self._edit_city(item["id"]))
            section.add_command("Quitar ciudad", lambda item=city: self._remove_city(item["id"]), danger=True)
        menu.add_command("Formato 24 horas", lambda: self._toggle("format_24h", True), checked=self.get_cfg("format_24h", True))
        menu.add_command("Mostrar segundos", lambda: self._toggle("show_seconds", False), checked=self.get_cfg("show_seconds", False))
        menu.add_separator()
        self._append_common_menu_items(menu)
        menu.show(event.x_root if event else self.window.winfo_pointerx(),
                  event.y_root if event else self.window.winfo_pointery())

    def _remove_city(self, city_id):
        self.set_cfg("cities", [city for city in self._cities() if city.get("id") != city_id])
        self._row_offset = 0
        self._render()

    def _close_modal(self):
        if self._lookup_job:
            self.root.after_cancel(self._lookup_job)
            self._lookup_job = None
        self._lookup_ui = None
        super()._close_modal()

    def _edit_city(self, city_id=None):
        self._close_modal()
        self._lookup_id += 1
        if self._city_client is None:
            from weather_widget import WeatherClient
            self._city_client = WeatherClient(Path(self.config_mgr.config_path).parent/'cache'/'world-cities.json')
        current = next((city for city in self._cities() if city.get("id") == city_id), {})
        modal = self._active_modal = tk.Toplevel(self.window)
        modal.title("Editar ciudad" if current else "Añadir ciudad")
        modal.configure(bg="#111622")
        modal.transient(self.window)
        modal.resizable(False, False)
        modal.protocol("WM_DELETE_WINDOW", self._close_modal)
        modal.bind("<Escape>", lambda _e: self._close_modal())
        body = tk.Frame(modal, bg="#111622", padx=20, pady=18)
        body.pack(fill=tk.BOTH, expand=True)
        name = tk.StringVar(value=current.get("name", ""))
        zone = tk.StringVar(value=current.get("iana_zone") or current.get('zone', 'Selecciona una ciudad de los resultados'))
        name_color = tk.StringVar(value=current.get('color','#e2e8f0'))
        tk.Label(body, text='Buscar ciudad y país', bg='#111622', fg='#cbd5e1', anchor='w').pack(fill=tk.X)
        row = tk.Frame(body, bg='#111622')
        row.pack(fill=tk.X, pady=(6, 8))
        entry = tk.Entry(row, bg='#0b0e16', fg='#f1f5f9', insertbackground='white', relief='flat', width=36)
        entry.insert(0, current.get('name', ''))
        entry.pack(side=tk.LEFT, fill=tk.X, expand=True, ipady=7, padx=(0, 8))
        search = tk.Button(row, text='Buscar', command=self._search_cities, bg='#1b3045', fg='white', relief='flat', padx=12, pady=5)
        search.pack(side=tk.RIGHT)
        entry.bind('<Return>', lambda _e: self._search_cities())
        places = tk.Listbox(body, width=54, height=5, bg='#0b0e16', fg='#e2e8f0', selectbackground='#155e75',
                            relief='flat', highlightthickness=0, exportselection=False)
        places.pack(fill=tk.X)
        places.bind('<<ListboxSelect>>', self._choose_city_result)
        tk.Label(body, text='Zona horaria detectada', bg='#111622', fg='#94a3b8', anchor='w').pack(fill=tk.X, pady=(10, 2))
        tk.Label(body, textvariable=zone, bg='#111622', fg='#e2e8f0', anchor='w').pack(fill=tk.X)
        tk.Label(body, text='Nombre para mostrar', bg='#111622', fg='#cbd5e1', anchor='w').pack(fill=tk.X, pady=(10, 5))
        tk.Entry(body, textvariable=name, bg='#0b0e16', fg='#f1f5f9', insertbackground='white', relief='flat').pack(fill=tk.X, ipady=7)
        error = tk.Label(body, text='', bg='#111622', fg='#f87171', anchor='w')
        error.pack(fill=tk.X, pady=4)

        def pick_name_color():
            value = colorchooser.askcolor(color=name_color.get(), parent=modal, title='Color del nombre')
            if value and value[1]:
                name_color.set(value[1])
                color_button.config(fg=value[1])

        color_button = tk.Button(body, text='Color del nombre', command=pick_name_color, bg='#1b2231',
                                 fg=name_color.get(), relief='flat', padx=12, pady=7)
        color_button.pack(anchor='w',pady=(0,8))

        save = tk.Button(body, text='Guardar', command=self._save_city, bg='#0d966d', fg='white', activebackground='#10b981',
                         relief='flat', padx=18, pady=7)
        save.pack(anchor='e')
        self._lookup_ui = {'query': entry, 'search': search, 'places': places, 'results': [], 'name': name, 'zone': zone,
                           'color': name_color, 'error': error, 'save': save, 'current': current, 'selected': None,
                           'pending': None, 'location_changed': False}
        credits = tk.Frame(body, bg='#111622')
        credits.pack(fill=tk.X, pady=(12, 0))
        for label, url in [('Photon · © OpenStreetMap', 'https://www.openstreetmap.org/copyright'), ('Zonas: TimeAPI', 'https://timeapi.io/')]:
            credit = tk.Label(credits, text=label, bg='#111622', fg='#94a3b8', cursor='hand2')
            credit.pack(side=tk.LEFT, padx=(0, 14))
            credit.bind('<Button-1>', lambda _e, link=url: webbrowser.open(link))
        modal.update_idletasks()
        _apply_win11_rounded_modal(modal)
        metrics = get_screen_metrics(self.window)
        width, height = fit_window_to_screen(modal.winfo_reqwidth(), modal.winfo_reqheight(), metrics)
        x = metrics["work_left"] + (metrics["work_w"]-width)//2
        y = metrics["work_top"] + (metrics["work_h"]-height)//2
        modal.geometry(f"{width}x{height}+{x}+{y}")
        entry.focus_set()
        if self._lookup_task:
            search.config(state=tk.DISABLED)
            save.config(state=tk.DISABLED)
            self._poll_city_lookup()

    def _search_cities(self):
        ui = self._lookup_ui
        if not ui or self._lookup_task:
            return
        query_text = ui['query'].get().strip()
        if len(query_text) < 2:
            ui['error'].config(text='Escribe al menos dos letras.')
            return
        ui['places'].delete(0, tk.END)
        ui['results'] = []
        ui['pending'] = None
        self._start_city_lookup('search', query_text)

    def _choose_city_result(self, _event=None):
        ui = self._lookup_ui
        if not ui:
            return
        selected = ui['places'].curselection()
        if not selected or selected[0] >= len(ui['results']):
            return
        city = ui['results'][selected[0]]
        ui['pending'], ui['selected'], ui['location_changed'] = city, None, True
        ui['name'].set(city['name'])
        ui['zone'].set('Consultando zona horaria…')
        ui['save'].config(state=tk.DISABLED)
        if not self._lookup_task:
            self._start_city_lookup('zone', dict(city))

    def _start_city_lookup(self, kind, payload):
        ui = self._lookup_ui
        if not ui or self._lookup_task:
            return
        client, results = self._city_client, queue.Queue(maxsize=1)
        self._lookup_task = (self._lookup_id, kind, payload, results)
        ui['search'].config(state=tk.DISABLED)
        ui['save'].config(state=tk.DISABLED)
        ui['error'].config(text='Buscando ciudades…' if kind == 'search' else 'Detectando zona horaria…', fg='#94a3b8')
        def work():
            try:
                results.put((client.search(payload) if kind == 'search' else resolve_city_zone(client, payload), ''))
            except Exception as error:
                results.put((None, str(error)))
        threading.Thread(target=work, daemon=True, name='Dockbar-city-search').start()
        self._poll_city_lookup()

    def _poll_city_lookup(self):
        self._lookup_job = None
        ui = self._lookup_ui
        if not ui or not self._lookup_task:
            return
        dialog_id, kind, payload, results = self._lookup_task
        try:
            result, error = results.get_nowait()
        except queue.Empty:
            self._lookup_job = self.root.after(120, self._poll_city_lookup)
            return
        self._lookup_task = None
        ui['search'].config(state=tk.NORMAL)
        ui['save'].config(state=tk.NORMAL)
        if dialog_id != self._lookup_id:
            return
        if kind == 'search':
            ui['results'] = result or []
            for city in ui['results']:
                ui['places'].insert(tk.END, ', '.join(dict.fromkeys(value for value in
                    (city['name'], city.get('region', ''), city.get('country', '')) if value)))
            message = 'No se pudo buscar. Revisa tu conexión e inténtalo de nuevo.' if error else (
                'Selecciona una ciudad.' if result else 'Sin resultados. Añade el país a la búsqueda.')
            ui['error'].config(text=message, fg='#f87171' if error else '#94a3b8')
        elif ui['pending'] != payload:
            if ui['pending']:
                self._start_city_lookup('zone', dict(ui['pending']))
        elif error:
            ui['zone'].set('Zona horaria sin verificar')
            ui['error'].config(text='No se pudo identificar la zona horaria. Reintenta seleccionando la ciudad.', fg='#f87171')
        else:
            ui['selected'] = result
            ui['zone'].set(result['iana_zone'])
            ui['error'].config(text='Ciudad y zona horaria verificadas.', fg='#34d399')

    def _save_city(self):
        ui = self._lookup_ui
        if not ui:
            return
        current = ui['current']
        location = ui['selected'] or (current if not ui['location_changed'] else None)
        if self._lookup_task or not location or location.get('zone') not in time_zones():
            ui['error'].config(text='Busca y selecciona una ciudad con zona horaria verificada.', fg='#f87171')
            return
        if not ui['name'].get().strip():
            ui['error'].config(text='Indica el nombre para mostrar.', fg='#f87171')
            return
        city = {**current, **location, 'id': current.get('id') or uuid.uuid4().hex[:12],
                'name': ui['name'].get().strip()[:60], 'color': ui['color'].get()}
        cities = [city if item.get('id') == current.get('id') else item for item in self._cities()]
        if not current:
            cities.append(city)
        self.set_cfg('cities', cities)
        self._close_modal()
        self._render()

    def _render(self):
        if not self.window or not self.canvas or self._panel_sleeping:
            return
        if not self.is_resizing:
            self._set_window_size_live(*self._compute_dims())
        cities = self._cities()
        if self._is_collapsed_view():
            self._zones = []
            self._render_collapsed_pill("Hora mundial", f"{len(cities)} ciudades")
            return
        s = self._get_effective_scale()
        w, h = self.win_w, self.win_h
        image = self._build_card_surface(w, h)
        draw = ImageDraw.Draw(image)
        self._header(image, draw, "Hora mundial", add=True)
        now = datetime.now(timezone.utc)
        local = zoned_time(None, now)
        hour_font = self._get_styled_font(22*s, bold_default=True)
        name_font, small = self._get_styled_font(11.5*s, bold_default=True), self._get_styled_font(10.5*s)
        y, row_h, tail = self._row_layout()
        pad = round(14*s)
        count = max(1, 1+int((h-y-tail)/row_h))
        self._row_offset = min(self._row_offset, max(0, len(cities)-count))
        fmt = "%H:%M" if self.get_cfg("format_24h", True) else "%I:%M %p"
        if self.get_cfg("show_seconds", False):
            fmt = fmt.replace(":%M", ":%M:%S")
        self._city_row_rects = []
        for city in cities[self._row_offset:self._row_offset+count]:
            rect = (pad,y-8*s,w-pad,min(h-8*s,y+row_h-8*s))
            if self._city_dragging and self._city_press[0] == city['id']:
                alpha_rounded_rect(image,rect,radius=round(8*s),fill=(56,189,248,35))
            try:
                value = zoned_time(city.get("zone", "UTC"), now)
                hours, minutes = divmod(abs(round((value-local).total_seconds()/60)), 60)
                sign = "+" if value >= local else "−"
                diff = "Misma hora" if not hours and not minutes else f"{sign}{hours} h" + (f" {minutes:02} min" if minutes else "")
                hour, detail = value.strftime(fmt), f"{value:%d/%m} · {diff}"
            except (KeyError, OSError, ValueError):
                hour, detail = "--:--", "Revisa la zona horaria"
            available = w-2*pad-draw.textlength(hour, font=hour_font)-12*s
            name = city.get("name", "Ciudad")
            while len(name) > 1 and draw.textlength(name, font=name_font) > available:
                name = name[:-2]+"…"
            draw.text((pad, y+8*s), name, font=name_font, fill=_hex_to_rgb(city.get('color','#e2e8f0')), anchor="lm")
            draw.text((w-pad, y+8*s), hour, font=hour_font, fill=(248, 250, 252), anchor="rm")
            draw.text((pad, y+28*s), detail, font=small, fill=(148, 163, 184), anchor="lm")
            self._zones.append((rect, city["id"]))
            self._city_row_rects.append((rect,city['id']))
            y += row_h
        if self._city_dragging and self._city_drop_slot is not None:
            local_slot = max(0,min(len(self._city_row_rects),self._city_drop_slot-self._row_offset))
            line_y = self._row_layout()[0]-round(8*s)+local_slot*row_h
            draw.line((pad,line_y,w-pad,line_y),fill=(56,189,248,255),width=max(2,round(2*s)))
        if not cities:
            draw.text((w/2, y+15*s), "Añade una ciudad con +", font=small, fill=(148, 163, 184), anchor="mm")
        self._render_to_canvas(image, w, h)
