import gzip
import json
import math
import os
from pathlib import Path
import queue
import tempfile
import threading
import time
import tkinter as tk
import webbrowser
from datetime import datetime
from email.utils import parsedate_to_datetime
from functools import lru_cache
from urllib.parse import urlencode

from PIL import Image, ImageDraw

from app_paths import APP_VERSION
from desktop_widgets import _apply_win11_rounded_modal
from time_widgets import _TimeWidget
from window_utils import alpha_rounded_rect, fit_window_to_screen, get_screen_metrics


MET_URL = 'https://api.met.no/weatherapi/locationforecast/2.0/compact'
MET_CREDIT = 'https://docs.api.met.no/doc/License.html'
OSM_CREDIT = 'https://www.openstreetmap.org/copyright'
WEATHER_CACHE_LIMIT = 12


def request_json(url, headers=None):
    import pythoncom
    import win32com.client
    pythoncom.CoInitialize()
    try:
        request = win32com.client.Dispatch('WinHttp.WinHttpRequest.5.1')
        request.SetTimeouts(5000, 5000, 8000, 12000)
        request.Open('GET', url, False)
        for key, value in {'User-Agent': f'AliothDockbar/{APP_VERSION} (https://github.com/Iridium-King/ALIOTH-DOCKBAR)',
                           'Accept': 'application/json', 'Accept-Encoding': 'gzip', **(headers or {})}.items():
            request.SetRequestHeader(key, value)
        request.Send()
        response_headers = {}
        for line in request.GetAllResponseHeaders().splitlines():
            key, separator, value = line.partition(':')
            if separator:
                response_headers[key.lower()] = value.strip()
        if request.Status == 304:
            return None, response_headers
        if request.Status != 200:
            raise OSError(f'El servicio de clima respondió HTTP {request.Status}')
        body = bytes(request.ResponseBody)
        if response_headers.get('content-encoding') == 'gzip':
            body = gzip.decompress(body)
        if len(body) > 2_000_000:
            raise ValueError('Respuesta de clima demasiado grande')
        return json.loads(body.decode('utf-8')), response_headers
    finally:
        pythoncom.CoUninitialize()


def location_key(location):
    lat, lon = float(location['lat']), float(location['lon'])
    if not math.isfinite(lat) or not math.isfinite(lon) or not -90 <= lat <= 90 or not -180 <= lon <= 180:
        raise ValueError('Coordenadas de ciudad inválidas')
    return f'{lat:.4f},{lon:.4f}'


class WeatherClient:
    def __init__(self, cache_path, request=None, clock=None):
        self.path = Path(cache_path)
        self.request = request or request_json
        self.clock = clock or time.time
        self.lock = threading.RLock()
        self.cache = {}
        self.last_search = 0
        try:
            if self.path.stat().st_size < 2_000_000:
                data = json.loads(self.path.read_text(encoding='utf-8'))
                if isinstance(data, dict):
                    self.cache = data
        except (OSError, ValueError):
            pass
        weather = self.cache.get('weather', {})
        if isinstance(weather, dict) and weather.get('key'):
            self.cache['weather'] = {weather['key']: weather}

    def _save(self):
        with self.lock:
            temporary = None
            try:
                self.path.parent.mkdir(parents=True, exist_ok=True)
                with tempfile.NamedTemporaryFile(mode='w', encoding='utf-8', dir=self.path.parent,
                                                 suffix='.tmp', delete=False) as handle:
                    temporary = handle.name
                    json.dump(self.cache, handle, ensure_ascii=False, separators=(',', ':'))
                os.replace(temporary, self.path)
            except OSError:
                pass
            finally:
                if temporary and os.path.exists(temporary):
                    os.remove(temporary)

    def cached(self, location):
        key = location_key(location)
        with self.lock:
            weather = self.cache.get('weather', {})
            entry = weather.pop(key, None)
            if entry:
                weather[key] = entry
            return entry

    def fetch(self, location):
        key, now = location_key(location), self.clock()
        previous = self.cached(location)
        if previous and now < previous.get('expires', 0):
            return previous
        lat, lon = key.split(',')
        headers = {'If-Modified-Since': previous['modified']} if previous and previous.get('modified') else {}
        data, response = self.request(MET_URL+'?'+urlencode({'lat': lat, 'lon': lon}), headers)
        if data is None:
            if not previous:
                raise ValueError('No hay clima guardado para esta ciudad')
            data = previous['data']
        forecast_view(data, now)
        expires = now+3*3600
        try:
            expires = max(expires, parsedate_to_datetime(response['expires']).timestamp())
        except (KeyError, ValueError, TypeError):
            pass
        entry = {'key': key, 'data': data, 'fetched': now, 'expires': expires,
                 'modified': response.get('last-modified', (previous or {}).get('modified', ''))}
        with self.lock:
            weather = self.cache.setdefault('weather', {})
            weather[key] = entry
            while len(weather) > WEATHER_CACHE_LIMIT:
                weather.pop(next(iter(weather)))
            self._save()
        return entry

    def search(self, query_text):
        query_text = query_text.strip()[:120]
        if len(query_text) < 2:
            raise ValueError('Escribe al menos dos letras')
        key = query_text.casefold()
        with self.lock:
            places = self.cache.get('places', {})
            if key in places:
                return places[key]
        wait = self.last_search+1-time.monotonic()
        if wait > 0:
            time.sleep(wait)
        self.last_search = time.monotonic()
        data, _ = self.request('https://photon.komoot.io/api/?'+urlencode({'q': query_text, 'limit': 6}))
        results, seen = [], set()
        for feature in data.get('features', [])[:6]:
            props = feature.get('properties', {})
            coords = feature.get('geometry', {}).get('coordinates', [])
            if len(coords) < 2 or not props.get('name'):
                continue
            city = {'name': props['name'], 'region': props.get('state', ''), 'country': props.get('country', ''),
                    'lat': coords[1], 'lon': coords[0]}
            city_key = location_key(city)
            if city_key not in seen:
                seen.add(city_key)
                results.append(city)
        with self.lock:
            places = self.cache.setdefault('places', {})
            places[key] = results
            while len(places) > 20:
                places.pop(next(iter(places)))
            self._save()
        return results


def weather_text(symbol):
    for token, label in (('thunder', 'Tormenta'), ('sleet', 'Aguanieve'), ('snow', 'Nieve'),
                         ('rain', 'Lluvia'), ('fog', 'Niebla'), ('partlycloudy', 'Parcialmente nublado'),
                         ('cloudy', 'Nublado'), ('fair', 'Poco nublado'), ('clearsky', 'Despejado')):
        if token in symbol:
            return label
    return 'Sin descripción'


def forecast_view(data, now=None):
    now = time.time() if now is None else now
    series = data['properties']['timeseries']
    if not series:
        raise ValueError('El servicio no devolvió pronóstico')
    points = [(datetime.fromisoformat(item['time'].replace('Z', '+00:00')).timestamp(), item['data']) for item in series]
    current_at, current = min(points, key=lambda point: abs(point[0]-now))
    details = current['instant']['details']
    temperature, wind, humidity = (float(details[field]) for field in ('air_temperature', 'wind_speed', 'relative_humidity'))
    if not all(math.isfinite(value) for value in (temperature, wind, humidity)) or not -100 < temperature < 70:
        raise ValueError('Valores de clima inválidos')
    vapour = humidity/100*6.105*math.exp(17.27*temperature/(237.7+temperature))
    period = current.get('next_1_hours') or current.get('next_6_hours') or {}
    view = {'temperature': temperature, 'feels': temperature+.33*vapour-.70*wind-4,
            'wind': wind*3.6, 'rain': period.get('details', {}).get('precipitation_amount'),
            'rain_hours': 1 if 'next_1_hours' in current else 6,
            'symbol': period.get('summary', {}).get('symbol_code', ''), 'at': current_at, 'days': [], 'hours': []}
    for hours in (6, 12, 24):
        target = now+hours*3600
        stamp, row = min(points, key=lambda point: abs(point[0]-target))
        if stamp < now or abs(stamp-target) > 3*3600:
            continue
        block = row.get('next_1_hours') or row.get('next_6_hours') or {}
        view['hours'].append({'label': f'+{hours} h', 'temperature': float(row['instant']['details']['air_temperature']),
                              'symbol': block.get('summary', {}).get('symbol_code', ''), 'at': stamp})
    start = max(current_at, now-3600)
    for day in range(3):
        rows = [(stamp, row) for stamp, row in points if start+day*86400 <= stamp < start+(day+1)*86400]
        if not rows:
            continue
        temperatures = [float(row['instant']['details']['air_temperature']) for _, row in rows]
        rain, symbols = 0, []
        for stamp, row in rows:
            next_at = next((value for value, _ in points if value > stamp), stamp+21600)
            hours = 1 if next_at-stamp < 7200 else 6
            block = row.get(f'next_{hours}_hours', {})
            rain += float(block.get('details', {}).get('precipitation_amount') or 0)
            symbols.append(block.get('summary', {}).get('symbol_code', ''))
        symbol = max(symbols, key=lambda value: sum(weight for token, weight in
                     (('thunder', 16), ('snow', 8), ('sleet', 8), ('rain', 4), ('cloudy', 2)) if token in value))
        view['days'].append({'label': f'{day*24}–{(day+1)*24} h', 'min': min(temperatures),
                             'max': max(temperatures), 'rain': rain, 'symbol': symbol})
    return view


def temperature_text(value, unit='celsius'):
    value = value*9/5+32 if unit == 'fahrenheit' else value
    return f'{value:.0f}°'


@lru_cache(maxsize=48)
def _weather_glyph(kind, night, size):
    image = Image.new('RGBA', (size*4, size*4))
    draw = ImageDraw.Draw(image)
    scale = size*4/24
    stroke = max(1, round(1.45*scale))

    def line(points, color='#cbd5e1'):
        points = [(round(x*scale), round(y*scale)) for x, y in points]
        draw.line(points, fill=color, width=stroke, joint='curve')
        for x, y in (points[0], points[-1]):
            r = stroke/2
            draw.ellipse((x-r, y-r, x+r, y+r), fill=color)

    def curve(points, controls):
        x0, y0 = points[-1]
        (x1, y1), (x2, y2), (x3, y3) = controls
        for index in range(1, 17):
            t, u = index/16, 1-index/16
            points.append((u**3*x0+3*u*u*t*x1+3*u*t*t*x2+t**3*x3,
                           u**3*y0+3*u*u*t*y1+3*u*t*t*y2+t**3*y3))

    def sky(cx, cy, r):
        if night:
            points = [(cx+r*.6, cy-r*.85)]
            curve(points, ((cx-r*1.5, cy-r*1.3), (cx-r*1.5, cy+r*1.6), (cx+r*.75, cy+r*.7)))
            curve(points, ((cx-r*.1, cy+r*.8), (cx-r*.6, cy-r*.1), points[0]))
            line(points, '#c4d9fa')
        else:
            draw.ellipse(((cx-r*.48)*scale, (cy-r*.48)*scale, (cx+r*.48)*scale, (cy+r*.48)*scale),
                         outline='#fbbf24', width=stroke)
            for index in range(8):
                angle = math.pi*index/4
                line([(cx+math.cos(angle)*r*.78, cy+math.sin(angle)*r*.78),
                      (cx+math.cos(angle)*r, cy+math.sin(angle)*r)], '#fbbf24')

    if kind in ('Despejado', 'Poco nublado', 'Parcialmente nublado'):
        sky(12 if kind == 'Despejado' else 7, 12 if kind == 'Despejado' else 6.8,
            8.5 if kind == 'Despejado' else 5)
    if kind == 'Despejado':
        return image.resize((size, size), Image.Resampling.LANCZOS)
    cloud = [(6, 16.5)]
    for controls in [((.5, 16.5), (.5, 9), (6, 9)), ((7.5, 2.7), (16.4, 3), (17.7, 9)),
                     ((23.8, 9), (23.8, 16.5), (18, 16.5))]:
        curve(cloud, controls)
    cloud.append(cloud[0])
    draw.polygon([(round(x*scale), round(y*scale)) for x, y in cloud], fill=(0, 0, 0, 0))
    line(cloud)
    if kind in ('Lluvia', 'Aguanieve'):
        for x in ((7, 17) if kind == 'Aguanieve' else (7, 12, 17)):
            line([(x, 19.5), (x-1, 22)], '#7dd3fc')
    if kind in ('Nieve', 'Aguanieve'):
        for x in ((7, 17) if kind == 'Nieve' else (12,)):
            for index in range(3):
                angle = index*math.pi/3
                dx, dy = math.cos(angle)*1.7, math.sin(angle)*1.7
                line([(x-dx, 21-dy), (x+dx, 21+dy)], '#bae6fd')
    if kind == 'Tormenta':
        line([(12, 18.5), (9.8, 21), (12, 21), (10.7, 23), (15, 19.4)], '#fbbf24')
    if kind == 'Niebla':
        line([(5, 20), (18, 20)])
        line([(8, 23), (21, 23)])
    return image.resize((size, size), Image.Resampling.LANCZOS)


def weather_icon(image, x, y, radius, symbol):
    size = max(16, round(radius*2.4))
    glyph = _weather_glyph(weather_text(symbol), 'night' in symbol, size)
    image.alpha_composite(glyph, (round(x-size/2), round(y-size/2)))


class WeatherWidget(_TimeWidget):
    def __init__(self, root, config_mgr, on_open_settings=None):
        self._detail_open = False
        self._compact_preference = None
        self._compact_scroll_y = 0
        super().__init__(root, config_mgr, 'weather', 365, on_open_settings)
        self.client = WeatherClient(Path(config_mgr.config_path).parent/'cache'/'weather.json')
        self._tasks = {}
        self._states = {}
        self._scroll_y = 0
        self._search_job = None
        self._dialog_id = 0
        self._search_ui = None

    def _compute_full_dims(self):
        width, height = super()._compute_full_dims()
        scale, header, tabs, row, footer = self._layout_sizes(width)
        count = len(self._locations()) if self.get_cfg('city_layout', 'list') == 'list' else 1
        count = max(1, min(3 if self._compact_view() else 2, count))
        desired = header+tabs+row*count+footer
        if not self._locations():
            desired = header+round(160*scale)+footer
        if self._panel_side is not None:
            height = min(desired, max(header+tabs+footer+round(56*scale), getattr(self, '_panel_body_h', desired)))
        elif self._compact_view() or self.get_cfg('custom_h') is None:
            height = desired
        return width, height

    def _compact_view(self):
        preferred = bool(self.get_cfg('compact', False))
        if preferred != self._compact_preference:
            self._detail_open = False
            self._compact_preference = preferred
        return preferred and not self._detail_open

    def on_panel_closed(self):
        if self._detail_open:
            self._detail_open = False
            self._scroll_y = self._compact_scroll_y

    def _locations(self):
        locations = self.get_cfg('locations') or ([self.get_cfg('location')] if self.get_cfg('location') else [])
        result, seen = [], set()
        for city in locations:
            try:
                key = location_key(city)
                if city.get('name') and key not in seen:
                    seen.add(key)
                    result.append(city)
            except (KeyError, TypeError, ValueError):
                continue
        return result

    def _active_location(self):
        locations = self._locations()
        selected = self.get_cfg('active_location', '')
        return next((city for city in locations if location_key(city) == selected), locations[0] if locations else None)

    def _state(self, city):
        key = location_key(city)
        if key not in self._states:
            self._states[key] = {'entry': self.client.cached(city), 'error': '', 'retry_at': 0}
        return self._states[key]

    def _layout_sizes(self, width):
        scale = min(self._get_effective_scale(), width/290)
        header = round(40*self._get_effective_scale())
        tabs = round(32*scale) if self.get_cfg('city_layout', 'list') == 'tabs' and len(self._locations()) > 1 else 0
        compact_row = 82 if self._compact_stacked(width, scale) else 56
        return scale, header, tabs, round((compact_row if self._compact_view() else 284)*scale), round(20*scale)

    def _compact_stacked(self, width, scale):
        return width/(scale*max(1, self._get_font_scale())) < 360

    def _viewport(self):
        scale, header, tabs, row, footer = self._layout_sizes(self.win_w)
        locations = self._locations()
        if self.get_cfg('city_layout', 'list') == 'tabs' and locations:
            locations = [self._active_location()]
        height = max(1, self.win_h-header-tabs-footer)
        maximum = max(0, len(locations)*row-height)
        self._scroll_y = max(0, min(self._scroll_y, maximum))
        visible = [(index, city) for index, city in enumerate(locations)
                   if index*row < self._scroll_y+height and (index+1)*row > self._scroll_y]
        return scale, header+tabs, height, row, maximum, visible

    def show(self):
        created = super().show()
        if created:
            self.canvas.bind('<MouseWheel>', self._wheel)
        return created

    def _changed(self):
        if self._on_panel_layout_dirty:
            self._on_panel_layout_dirty()
        self._start_update_loop()

    def _set_view(self, **settings):
        if 'compact' in settings:
            self._detail_open = False
        self.config_mgr.update_widget('weather', settings)
        self._scroll_y = 0
        self._changed()

    def _select_location(self, key, detail=False):
        city = next((city for city in self._locations() if location_key(city) == key), None)
        if not city:
            return
        settings = {'active_location': key, 'location': city}
        if detail and self._compact_view():
            self._compact_scroll_y = self._scroll_y
            self._detail_open = True
        self.config_mgr.update_widget('weather', settings)
        if self.get_cfg('city_layout', 'list') == 'tabs':
            self._scroll_y = 0
        if detail and self.get_cfg('city_layout', 'list') == 'list':
            index = next(index for index, item in enumerate(self._locations()) if location_key(item) == key)
            self._scroll_y = index*self._layout_sizes(self.win_w)[3]
        self._changed()

    def _remove_location(self, key):
        locations = [city for city in self._locations() if location_key(city) != key]
        current = self._active_location()
        active = current if current and location_key(current) != key else (locations[0] if locations else None)
        self.config_mgr.update_widget('weather', {'locations': locations, 'location': active,
            'active_location': location_key(active) if active else ''})
        self._states.pop(key, None)
        self._scroll_y = 0
        self._changed()

    def _step_tab(self, delta):
        locations = self._locations()
        if not locations:
            return
        active = location_key(self._active_location())
        index = next(index for index, city in enumerate(locations) if location_key(city) == active)
        self._select_location(location_key(locations[(index+delta) % len(locations)]))

    def _wheel(self, event):
        scale, top, _, _, maximum, _ = self._viewport()
        if self.get_cfg('city_layout', 'list') == 'tabs' and event.y < top:
            self._step_tab(-1 if event.delta > 0 else 1)
            return 'break'
        target = max(0, min(maximum, self._scroll_y-round(event.delta/120*44*scale)))
        if target != self._scroll_y:
            self._scroll_y = target
            self._start_update_loop()
            return 'break'

    def _task(self, kind, key, function):
        if kind in self._tasks:
            return False
        results = queue.Queue(maxsize=1)
        def work():
            try:
                results.put((key, function(), ''))
            except Exception as exc:
                results.put((key, None, str(exc)))
        self._tasks[kind] = results
        threading.Thread(target=work, daemon=True, name=f'Dockbar-weather-{kind}').start()
        return True

    def _result(self, kind):
        results = self._tasks.get(kind)
        if results is None:
            return None
        try:
            result = results.get_nowait()
        except queue.Empty:
            return None
        self._tasks.pop(kind, None)
        return result

    def _start_update_loop(self):
        if self.update_job:
            self.root.after_cancel(self.update_job)
            self.update_job = None
        self._tick()

    def _redraw_now(self):
        self._refresh_dimensions()
        self._start_update_loop()

    def _tick(self):
        self.update_job = None
        if not self.window or self._panel_sleeping:
            return
        locations = {location_key(city): city for city in self._locations()}
        result = self._result('forecast')
        if result and result[0] in locations:
            key, entry, error = result
            state = self._state(locations[key])
            error = error or (entry and entry.get('key') != key)
            state['error'] = 'No se pudo actualizar el clima' if error else ''
            state['retry_at'] = time.time()+900 if error else 0
            if entry and not error:
                state['entry'] = entry
        self._render()
        visible = [city for _, city in self._viewport()[-1]]
        if self._is_collapsed_view():
            visible = [self._active_location()] if locations else []
        now = time.time()
        for city in visible:
            state = self._state(city)
            if now >= state['retry_at'] and (not state['entry'] or now >= state['entry'].get('expires', 0)):
                self._task('forecast', location_key(city), lambda city=dict(city), client=self.client: client.fetch(city))
                break
        keep = {location_key(city) for city in visible}
        for key in list(self._states):
            if key not in locations or (len(self._states) > WEATHER_CACHE_LIMIT and key not in keep):
                self._states.pop(key)
        self.update_job = self.root.after(120 if 'forecast' in self._tasks else 60000, self._tick)

    def _act(self, action):
        if isinstance(action, tuple):
            kind, key = action
            if kind == 'tab_step':
                self._step_tab(key)
            else:
                self._select_location(key, detail=kind == 'detail')
        elif action == 'settings':
            self._settings_menu()
        elif action in ('city', 'add'):
            self._edit_location()
        elif action == 'refresh':
            for state in self._states.values():
                state['retry_at'] = 0
            self._start_update_loop()
        elif action == 'units':
            self._set_units('fahrenheit' if self.get_cfg('units', 'celsius') == 'celsius' else 'celsius')
        elif action in ('met', 'osm'):
            webbrowser.open(MET_CREDIT if action == 'met' else OSM_CREDIT)

    def _set_units(self, unit):
        self.set_cfg('units', unit)
        self._render()

    def _on_context_menu(self, event):
        self._settings_menu(event)

    def _settings_menu(self, event=None):
        from custom_menu import CustomMenu
        menu = CustomMenu(self.window)
        menu.add_command('Añadir ciudad...', self._edit_location)
        menu.add_command('Vista compacta', lambda: self._set_view(compact=not self.get_cfg('compact', False)),
                         checked=self.get_cfg('compact', False))
        for mode, label in (('hours', 'Pronóstico compacto por horas'), ('days', 'Pronóstico compacto por días')):
            menu.add_command(label, lambda value=mode: self._set_view(compact_forecast=value),
                             checked=self.get_cfg('compact_forecast', 'hours') == mode)
        for mode, label in (('list', 'Ciudades en lista'), ('tabs', 'Ciudades en pestañas')):
            menu.add_command(label, lambda value=mode: self._set_view(city_layout=value),
                             checked=self.get_cfg('city_layout', 'list') == mode)
        for city in self._locations():
            key = location_key(city)
            section = menu.add_section(city['name'])
            section.add_command('Ver pronóstico', lambda value=key: self._select_location(value, detail=True))
            section.add_command('Quitar ciudad', lambda value=key: self._remove_location(value), danger=True)
        menu.add_command('Actualizar clima', lambda: self._act('refresh'))
        for unit, label in (('celsius', 'Grados Celsius (°C)'), ('fahrenheit', 'Grados Fahrenheit (°F)')):
            menu.add_command(label, lambda value=unit: self._set_units(value), checked=self.get_cfg('units', 'celsius') == unit)
        menu.add_separator()
        self._append_common_menu_items(menu)
        menu.show(event.x_root if event else self.window.winfo_pointerx(), event.y_root if event else self.window.winfo_pointery())

    def _close_modal(self):
        if self._search_job:
            self.root.after_cancel(self._search_job)
            self._search_job = None
        self._search_ui = None
        super()._close_modal()

    def set_panel_sleeping(self, sleeping, *, restart=True):
        if sleeping:
            self._close_modal()
        super().set_panel_sleeping(sleeping, restart=restart)

    def _edit_location(self):
        self._close_modal()
        self._dialog_id += 1
        modal = self._active_modal = tk.Toplevel(self.window)
        modal.title('Añadir ciudad al clima')
        modal.configure(bg='#111622')
        modal.transient(self.window)
        modal.resizable(False, False)
        modal.protocol('WM_DELETE_WINDOW', self._close_modal)
        modal.bind('<Escape>', lambda _e: self._close_modal())
        body = tk.Frame(modal, bg='#111622', padx=20, pady=18)
        body.pack(fill=tk.BOTH, expand=True)
        tk.Label(body, text='Ciudad y país', bg='#111622', fg='#e2e8f0', anchor='w').pack(fill=tk.X)
        row = tk.Frame(body, bg='#111622')
        row.pack(fill=tk.X, pady=(8, 12))
        entry = tk.Entry(row, bg='#0b0e16', fg='#f8fafc', insertbackground='white', relief='flat', width=36)
        entry.pack(side=tk.LEFT, fill=tk.X, expand=True, ipady=7, padx=(0, 8))
        button = tk.Button(row, text='Buscar', command=self._begin_search, bg='#1b3045', fg='white', relief='flat', padx=12, pady=5)
        button.pack(side=tk.RIGHT)
        entry.bind('<Return>', lambda _e: self._begin_search())
        places = tk.Listbox(body, height=6, width=54, bg='#0b0e16', fg='#e2e8f0', selectbackground='#155e75',
                            relief='flat', highlightthickness=0, exportselection=False)
        places.pack(fill=tk.X)
        status = tk.Label(body, text='Busca y selecciona la ciudad antes de guardar.', bg='#111622', fg='#94a3b8', anchor='w')
        status.pack(fill=tk.X, pady=8)
        self._search_ui = {'entry': entry, 'button': button, 'places': places, 'status': status, 'results': []}
        tk.Button(body, text='Añadir ciudad', command=self._save_location, bg='#0d966d', fg='white', relief='flat', padx=16, pady=7).pack(anchor='e')
        credit = tk.Label(body, text='Búsqueda: Photon · © OpenStreetMap contributors', bg='#111622', fg='#94a3b8', cursor='hand2')
        credit.pack(anchor='w', pady=(12, 0))
        credit.bind('<Button-1>', lambda _e: webbrowser.open(OSM_CREDIT))
        modal.update_idletasks()
        _apply_win11_rounded_modal(modal)
        metrics = get_screen_metrics(self.window)
        width, height = fit_window_to_screen(modal.winfo_reqwidth(), modal.winfo_reqheight(), metrics)
        modal.geometry(f"{width}x{height}+{metrics['work_left']+(metrics['work_w']-width)//2}+{metrics['work_top']+(metrics['work_h']-height)//2}")
        entry.focus_set()
        if 'search' in self._tasks:
            button.config(state=tk.DISABLED)
            self._poll_search()

    def _begin_search(self):
        ui = self._search_ui
        if not ui or 'search' in self._tasks:
            return
        query_text = ui['entry'].get().strip()
        if len(query_text) < 2:
            ui['status'].config(text='Escribe al menos dos letras.')
            return
        ui['button'].config(state=tk.DISABLED)
        ui['status'].config(text='Buscando ciudad…')
        ui['results'] = []
        ui['places'].delete(0, tk.END)
        client = self.client
        self._task('search', self._dialog_id, lambda: client.search(query_text))
        self._poll_search()

    def _poll_search(self):
        self._search_job = None
        ui = self._search_ui
        if not ui:
            return
        result = self._result('search')
        if result:
            dialog_id, places, error = result
            ui['button'].config(state=tk.NORMAL)
            if dialog_id == self._dialog_id:
                ui['results'] = places or []
                for city in ui['results']:
                    ui['places'].insert(tk.END, ', '.join(dict.fromkeys(part for part in
                        (city['name'], city['region'], city['country']) if part)))
                message = 'No se pudo consultar. Revisa tu conexión.' if error else ('Selecciona una ciudad.' if places else 'Sin resultados. Añade el país a la búsqueda.')
                ui['status'].config(text=message)
            return
        if 'search' in self._tasks:
            self._search_job = self.root.after(120, self._poll_search)

    def _save_location(self):
        ui = self._search_ui
        selected = ui['places'].curselection()
        if not selected:
            ui['status'].config(text='Selecciona una ciudad de los resultados.')
            return
        city = ui['results'][selected[0]]
        key = location_key(city)
        locations = self._locations()
        if all(location_key(item) != key for item in locations):
            locations.append(city)
        self.config_mgr.update_widget('weather', {'locations': locations, 'location': city, 'active_location': key})
        self._close_modal()
        index = next(index for index, item in enumerate(locations) if location_key(item) == key)
        self._scroll_y = index*self._layout_sizes(self.win_w)[3] if self.get_cfg('city_layout', 'list') == 'list' else 0
        self._changed()

    def _city_view(self, city):
        entry = self._state(city)['entry']
        if entry:
            try:
                return forecast_view(entry['data'])
            except (KeyError, TypeError, ValueError, OverflowError):
                pass
        return None

    def _text(self, draw, x, y, label, scale, size=12, bold=False, color='#e2e8f0', anchor='lm', width=None, fit=False):
        font = self._get_styled_font(size*scale, bold_default=bold)
        if width:
            length = draw.textlength(label, font=font)
            if fit and length > width:
                font = font.font_variant(size=max(8, int(font.size*width/length)))
            while len(label) > 1 and draw.textlength(label, font=font) > width:
                label = label[:-2]+'…'
        draw.text((x, round(y*scale)), label, font=font, fill=color, anchor=anchor)

    def _draw_city(self, city, width, height, scale):
        image = Image.new('RGBA', (width, height))
        draw = ImageDraw.Draw(image)
        pad, unit = round(14*scale), self.get_cfg('units', 'celsius')
        state, view = self._state(city), self._city_view(city)
        compact = self._compact_view()
        def text(x, y, label, **options):
            self._text(draw, x, y, label, scale, **options)
        if compact:
            if self._hover == ('detail', location_key(city)):
                alpha_rounded_rect(image, (pad//2, 0, width-pad//2, height-2), radius=round(9*scale), fill=(148, 163, 184, 18))
            stacked = self._compact_stacked(width, scale)
            current_width = round(76*scale*max(1, min(1.4, self._get_font_scale())))
            forecast_width = round(150*scale)
            current_left = width-pad-current_width if stacked else width-pad-forecast_width-current_width-12*scale
            text(pad, 15, city['name'], size=13, bold=True, width=current_left-pad-8*scale)
            description = weather_text(view['symbol']) if view else (state['error'] or 'Consultando pronóstico…')
            stale = view and time.time()-view['at'] > 3*3600
            if view and (state['error'] or stale):
                description += ' · datos anteriores'
            text(pad, 37, description, size=10, color='#fbbf24' if state['error'] or stale else '#94a3b8', width=current_left-pad-8*scale)
            value = temperature_text(view['temperature'], unit) if view else '—'
            text(current_left+current_width, 25, value, size=22, bold=True, anchor='rm', width=current_width-32*scale, fit=True)
            if view:
                weather_icon(image, current_left+13*scale, 26*scale, 12*scale, view['symbol'])
            daily = self.get_cfg('compact_forecast', 'hours') == 'days'
            forecast = (view.get('days', []) if daily else view.get('hours', [])) if view else []
            left = pad if stacked else width-pad-forecast_width
            cell_width = (width-2*pad)/3 if stacked else forecast_width/3
            for index in range(3):
                x = left+index*cell_width
                item = forecast[index] if index < len(forecast) else None
                label = (f'{(index+1)*24} h' if daily else f'+{(6,12,24)[index]} h')
                value = (temperature_text(item['min'], unit)+'/'+temperature_text(item['max'], unit) if daily else
                         temperature_text(item['temperature'], unit)) if item else '—'
                if stacked:
                    text(x+29*scale, 54, label, size=9, color='#94a3b8', width=cell_width-33*scale, fit=True)
                    text(x+29*scale, 72, value, size=10.5 if daily else 11.5, bold=True, width=cell_width-33*scale, fit=True)
                    if item:
                        weather_icon(image, x+12*scale, 65*scale, 9*scale, item['symbol'])
                else:
                    center = x+cell_width/2
                    text(center, 9, label, size=9, color='#94a3b8', anchor='mm', width=cell_width-4*scale, fit=True)
                    if item:
                        weather_icon(image, center, 27*scale, 8.5*scale, item['symbol'])
                    text(center, 46, value, size=10.5 if daily else 11.5, bold=True, anchor='mm', width=cell_width-4*scale, fit=True)
            return image
        text(pad, 12, city['name'], size=13, bold=True, width=width-2*pad)
        if not view:
            text(width/2, 113, 'Sin pronóstico' if state['error'] else 'Consultando pronóstico…', size=13, bold=True, anchor='mm', width=width-2*pad)
            text(width/2, 143, state['error'] or 'La consulta se realiza en segundo plano.', size=10, color='#94a3b8', anchor='mm', width=width-2*pad)
            return image
        text(pad, 54, temperature_text(view['temperature'], unit)+('C' if unit == 'celsius' else 'F'), size=34, bold=True)
        weather_icon(image, width-pad-35*scale, 56*scale, 29*scale, view['symbol'])
        text(pad, 79, weather_text(view['symbol']), color='#94a3b8', width=width-2*pad-80*scale)
        rain = '—' if view['rain'] is None else f"{view['rain']:.1f}"
        column = (width-2*pad)/3
        metrics = [('Sensación aprox.', temperature_text(view['feels'], unit)),
                   (f"Lluvia / {view['rain_hours']} h", rain+' mm'), ('Viento', f"{view['wind']:.0f} km/h")]
        for index, (label, value) in enumerate(metrics):
            x = pad+index*column
            text(x, 102, label, size=10, color='#94a3b8', width=column-6*scale, fit=True)
            text(x, 121, value, size=13, bold=True, width=column-6*scale, fit=True)
        text(pad, 144, 'Pronóstico · próximas 72 h', size=13, bold=True, width=width-2*pad)
        gap = round(6*scale)
        card_width = (width-2*pad-2*gap)/3
        for index, day in enumerate(view['days']):
            left = pad+index*(card_width+gap)
            center = left+card_width/2
            alpha_rounded_rect(image, (round(left), round(156*scale), round(left+card_width), round(262*scale)), radius=round(10*scale), fill=(148, 163, 184, 18))
            text(center, 172, day['label'], anchor='mm', width=card_width-10*scale, fit=True)
            weather_icon(image, center, 199*scale, 19*scale, day['symbol'])
            text(center, 232, temperature_text(day['min'], unit)+' / '+temperature_text(day['max'], unit),
                 size=14, bold=True, anchor='mm', width=card_width-10*scale, fit=True)
            text(center, 253, f"{day['rain']:.1f} mm", size=11.5, color='#cbd5e1', anchor='mm', width=card_width-10*scale, fit=True)
        stamp = datetime.fromtimestamp(state['entry']['fetched']).strftime('%d/%m %H:%M')
        stale = time.time()-view['at'] > 3*3600
        status = ('Sin actualizar · ' if state['error'] else ('Datos anteriores · ' if stale else 'Actualizado '))+stamp
        text(pad, 276, status, size=9, color='#fbbf24' if state['error'] or stale else '#94a3b8', width=width-2*pad)
        return image

    def _draw_tabs(self, image, draw, scale, top, height):
        cities = self._locations()
        active = location_key(self._active_location())
        index = next(index for index, city in enumerate(cities) if location_key(city) == active)
        pad, gap, arrow = round(14*scale), round(5*scale), round(24*scale)
        count = max(1, min(3, int((self.win_w-2*pad-2*(arrow+gap))/(72*scale))))
        start = index//count*count
        left, right = pad, self.win_w-pad
        if len(cities) > count:
            self._button(image, draw, (left, top+2, left+arrow, top+height-4), '‹', ('tab_step', -1))
            self._button(image, draw, (right-arrow, top+2, right, top+height-4), '›', ('tab_step', 1))
            left, right = left+arrow+gap, right-arrow-gap
        visible = cities[start:start+count]
        width = (right-left-gap*(len(visible)-1))/len(visible)
        for offset, city in enumerate(visible):
            x = left+offset*(width+gap)
            key = location_key(city)
            self._button(image, draw, (x, top+2, x+width, top+height-4), city['name'], ('select', key), key == active)

    def _render(self):
        if not self.window or not self.canvas or self._panel_sleeping:
            return
        if not self.is_resizing:
            self._set_window_size_live(*self._compute_dims())
        unit = self.get_cfg('units', 'celsius')
        if self._is_collapsed_view():
            city = self._active_location()
            view = self._city_view(city) if city else None
            self._zones = []
            self._render_collapsed_pill('Clima', (city['name']+' '+temperature_text(view['temperature'], unit)) if view else 'Añadir ciudad')
            return
        width, height = self.win_w, self.win_h
        scale, top, body_height, row_height, maximum, visible = self._viewport()
        image = self._build_card_surface(width, height)
        draw = ImageDraw.Draw(image)
        self._header(image, draw, 'Clima', add=True)
        add = next(rect for rect, action in self._zones if action == 'add')
        end = add[0]-6*scale
        self._button(image, draw, (end-30*scale, add[1], end, add[3]), '°F' if unit == 'celsius' else '°C', 'units')
        _, header, tabs, _, _ = self._layout_sizes(width)
        if tabs:
            self._draw_tabs(image, draw, scale, header, tabs)
        body = Image.new('RGBA', (width, body_height))
        for index, city in visible:
            y = index*row_height-self._scroll_y
            body.alpha_composite(self._draw_city(city, width, row_height, scale), (0, y))
            bottom = y+row_height if self._compact_view() else y+round(28*scale)
            rect = (round(10*scale), top+max(0, y), width-round(10*scale), top+min(body_height, bottom))
            if rect[3] > rect[1]:
                self._zones.append((rect, ('detail' if self._compact_view() else 'select', location_key(city))))
        if not self._locations():
            body_draw = ImageDraw.Draw(body)
            self._text(body_draw, width/2, min(body_height/scale/2-22, 113), 'Clima de tus ciudades', scale, size=13, bold=True, anchor='mm', width=width-28*scale)
            y = top+min(body_height//2+round(12*scale), round(157*scale))
            self._button(image, draw, (round(14*scale), y, width-round(14*scale), y+round(32*scale)), 'Añadir ciudad', 'add', True)
        image.alpha_composite(body, (0, top))
        if maximum:
            thumb = max(round(22*scale), round(body_height**2/(maximum+body_height)))
            y = top+round((body_height-thumb)*self._scroll_y/maximum)
            x = width-round(7*scale)
            alpha_rounded_rect(image, (x, y, x+max(2, round(2*scale)), y+thumb), radius=max(1, round(scale)), fill=(148, 163, 184, 125))
        pad = round(14*scale)
        for x, label, action, anchor in ((pad, 'MET Norway · CC BY 4.0', 'met', 'lm'),
                                       (width-pad, '© OpenStreetMap', 'osm', 'rm')):
            self._text(draw, x, (height-8*scale)/scale, label, scale, size=8, color='#94a3b8', anchor=anchor)
            extent = draw.textlength(label, font=self._get_styled_font(8*scale))
            self._zones.append(((x if anchor == 'lm' else x-extent, height-round(16*scale),
                                 x+extent if anchor == 'lm' else x, height), action))
        self._render_to_canvas(image, width, height)
