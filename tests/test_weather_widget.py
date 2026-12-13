from datetime import datetime, timedelta, timezone
import copy
import json
from pathlib import Path
import sys
import tempfile
import threading
import time
import tkinter as tk
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from config import ConfigManager
from custom_menu import CustomMenu
from desktop_widgets import DesktopWidgetManager
from weather_widget import WeatherClient, WEATHER_CACHE_LIMIT, forecast_view, location_key, temperature_text
import window_utils


CITY = {'name': 'Ciudad de México', 'region': '', 'country': 'México', 'lat': 19.4326, 'lon': -99.1332}


def forecast(now):
    start = datetime.fromtimestamp(now, timezone.utc).replace(minute=0, second=0, microsecond=0)
    rows = []
    for hour in list(range(48))+list(range(48, 85, 6)):
        data = {'instant': {'details': {'air_temperature': 20+hour%4, 'wind_speed': 2, 'relative_humidity': 50}},
                'next_6_hours': {'summary': {'symbol_code': 'rain'}, 'details': {'precipitation_amount': 6}}}
        if hour < 48:
            data['next_1_hours'] = {'summary': {'symbol_code': 'rain'}, 'details': {'precipitation_amount': 1}}
        rows.append({'time': (start+timedelta(hours=hour)).isoformat().replace('+00:00', 'Z'), 'data': data})
    return {'properties': {'timeseries': rows}}


class WeatherDataTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(dir=Path(__file__).parent)
        self.addCleanup(self.temp.cleanup)
        self.path = Path(self.temp.name)/'cache'/'weather.json'
        self.now = datetime(2026, 12, 13, 3, tzinfo=timezone.utc).timestamp()

    def test_forecast_mixed_intervals_cover_72_hours_without_counting_rain_twice(self):
        view = forecast_view(forecast(self.now), self.now)
        self.assertEqual(view['temperature'], 20)
        self.assertAlmostEqual(view['feels'], 18.44, delta=.02)
        self.assertAlmostEqual(view['wind'], 7.2)
        self.assertEqual((view['rain'], view['rain_hours']), (1, 1))
        self.assertEqual([day['label'] for day in view['days']], ['0–24 h', '24–48 h', '48–72 h'])
        self.assertEqual([day['rain'] for day in view['days']], [24, 24, 24])
        self.assertEqual([hour['label'] for hour in view['hours']], ['+6 h', '+12 h', '+24 h'])
        self.assertEqual([hour['temperature'] for hour in view['hours']], [22, 20, 20])
        self.assertEqual([hour['at']-self.now for hour in view['hours']], [21600, 43200, 86400])
        self.assertEqual(temperature_text(0, 'fahrenheit'), '32°')
        self.assertEqual(temperature_text(-40, 'fahrenheit'), '-40°')

    def test_cache_survives_restart_and_revalidation_obeys_expiry(self):
        now = [self.now]
        request = Mock(side_effect=[(forecast(self.now), {'last-modified': 'Sun, 13 Dec 2026 03:00:00 GMT'}), (None, {})])
        client = WeatherClient(self.path, request=request, clock=lambda: now[0])
        first = client.fetch(CITY)
        self.assertEqual(client.fetch(CITY), first)
        self.assertEqual(request.call_count, 1)
        restored = WeatherClient(self.path, request=request, clock=lambda: now[0])
        self.assertEqual(restored.fetch(CITY), first)
        self.assertEqual(request.call_count, 1)
        now[0] += 10801
        restored.fetch(CITY)
        self.assertEqual(request.call_count, 2)
        self.assertEqual(request.call_args.args[1]['If-Modified-Since'], 'Sun, 13 Dec 2026 03:00:00 GMT')
        self.assertIn('lat=19.4326', request.call_args.args[0])
        self.assertGreater(restored.cached(CITY)['expires'], now[0])

    def test_network_failure_keeps_good_cache_and_bad_data_cannot_replace_it(self):
        now = [self.now]
        request = Mock(side_effect=[(forecast(self.now), {}), OSError('offline'), ({'properties': {'timeseries': []}}, {})])
        client = WeatherClient(self.path, request=request, clock=lambda: now[0])
        first = client.fetch(CITY)
        now[0] += 10801
        with self.assertRaises(OSError):
            client.fetch(CITY)
        with self.assertRaises(ValueError):
            client.fetch(CITY)
        self.assertEqual(client.cached(CITY), first)
        self.assertEqual(WeatherClient(self.path).cached(CITY), first)
        self.assertIsNone(client.cached({**CITY, 'lat': 20}))

    def test_search_preserves_accents_disambiguates_and_is_cached(self):
        response = {'features': [
            {'properties': {'name': 'Mérida', 'state': region, 'country': country},
             'geometry': {'coordinates': coords}}
            for region, country, coords in [('Yucatán', 'México', [-89.62, 20.97]), ('Extremadura', 'España', [-6.34, 38.91])]]}
        request = Mock(return_value=(response, {}))
        client = WeatherClient(self.path, request=request)
        result = client.search('Mérida')
        self.assertEqual([item['country'] for item in result], ['México', 'España'])
        self.assertEqual(result[0]['name'], 'Mérida')
        self.assertEqual(WeatherClient(self.path, request=request).search(' MÉRIDA '), result)
        self.assertEqual(request.call_count, 1)
        with self.assertRaises(ValueError):
            location_key({**CITY, 'lat': float('nan')})

    def test_multiple_city_cache_migrates_previous_format_and_remains_bounded(self):
        entry = {'key': location_key(CITY), 'data': forecast(self.now), 'fetched': self.now, 'expires': self.now+10800}
        self.path.parent.mkdir()
        self.path.write_text(json.dumps({'weather': entry}), encoding='utf-8')
        request = Mock(return_value=(forecast(self.now), {}))
        client = WeatherClient(self.path, request=request, clock=lambda: self.now)
        self.assertEqual(client.fetch(CITY), entry)
        request.assert_not_called()
        other = {**CITY, 'name': 'Mérida', 'lat': 20.97, 'lon': -89.62}
        second = client.fetch(other)
        restored = WeatherClient(self.path, request=request, clock=lambda: self.now)
        self.assertEqual(restored.fetch(CITY), entry)
        self.assertEqual(restored.fetch(other), second)
        self.assertEqual(request.call_count, 1)
        for index in range(WEATHER_CACHE_LIMIT+2):
            restored.fetch({**CITY, 'lat': index})
        self.assertEqual(len(restored.cache['weather']), WEATHER_CACHE_LIMIT)


class WeatherWindowTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(dir=Path(__file__).parent)
        self.addCleanup(self.temp.cleanup)
        self.config = ConfigManager(str(Path(self.temp.name)/'config.json'))
        for widget in self.config.data['widgets'].values():
            widget['enabled'] = False
        self.config.data['side_panels']['left']['enabled'] = False
        self.config.data['side_panels']['right'].update(enabled=True, widgets=['weather'], panel_width=400)
        self.config.data['widgets']['weather']['location'] = CITY
        self.config.save()
        self.root = tk.Tk()
        self.root.withdraw()
        self.addCleanup(self.root.destroy)
        self.errors = []
        self.root.report_callback_exception = lambda *args: self.errors.append(args)
        metrics = window_utils.get_screen_metrics(point=(0, 0))
        metrics.update(mon_left=-4000, mon_right=-2080, mon_top=-4000, mon_bottom=-3200,
                       work_left=-4000, work_right=-2080, work_top=-4000, work_bottom=-3200,
                       work_w=1920, work_h=800, dpi_scale=1)
        for target, kwargs in [('side_panels.get_screen_metrics', {'return_value': metrics}),
                               ('weather_widget.get_screen_metrics', {'return_value': metrics}),
                               ('side_panels.SidePanelController._sync_guide', {})]:
            patcher = patch(target, **kwargs)
            patcher.start()
            self.addCleanup(patcher.stop)
        now = time.time()
        self.entry = {'key': location_key(CITY), 'fetched': now, 'expires': now+10800, 'data': forecast(now)}
        fetch_patch = patch.object(WeatherClient, 'fetch', side_effect=lambda city: {**self.entry, 'key': location_key(city)})
        self.fetch = fetch_patch.start()
        self.addCleanup(fetch_patch.stop)
        self.manager = DesktopWidgetManager(self.root, self.config)
        self.addCleanup(self.manager.close)
        self.addCleanup(CustomMenu.close_all)
        self.panels = self.manager.side_panels
        self.config.update_side_panel('right', {'pinned_open': True})

    def wait_for(self, predicate):
        deadline = time.monotonic()+3
        while not predicate() and time.monotonic() < deadline:
            self.root.update()
            time.sleep(.01)
        self.assertTrue(predicate())

    def open_weather(self):
        self.panels.open_panel('right', animate=False)
        widget = self.manager.widgets['weather']
        self.wait_for(lambda: widget._state(widget._active_location())['entry'] is not None)
        return widget

    def test_lazy_widget_inherits_panel_transparency_and_units_do_not_refetch(self):
        self.assertFalse(self.manager.widgets.is_instantiated('weather'))
        widget = self.open_weather()
        self.assertIn(widget.top_hwnd, window_utils._surface_cache)
        self.config.update_side_panel('right', {'widget_opacity': .3, 'panel_opacity': .8, 'panel_style': 'oled'})
        self.manager.live_update()
        self.assertEqual(widget.get_cfg('opacity'), .3)
        self.assertEqual(widget._build_card_surface(320, 365).getpixel((160, 180)), (0, 0, 0, int(255*.3)))
        widget._set_units('fahrenheit')
        self.assertEqual(ConfigManager(self.config.config_path).get_widget('weather', 'units'), 'fahrenheit')
        self.assertEqual(self.fetch.call_count, 1)
        self.panels.close_panel('right', animate=False)
        self.assertIsNone(widget.update_job)
        self.assertNotIn(widget.top_hwnd, window_utils._surface_cache)
        self.panels.open_panel('right', animate=False)
        self.assertEqual(self.fetch.call_count, 1)
        self.assertFalse(self.errors)

    def test_city_picker_persists_selected_result_without_blocking_tk(self):
        widget = self.open_weather()
        other = {**CITY, 'name': 'Mérida', 'lat': 20.97, 'lon': -89.62}
        with patch.object(widget.client, 'search', return_value=[CITY, other]):
            widget._edit_location()
            ui = widget._search_ui
            ui['entry'].insert(0, 'Mérida')
            widget._begin_search()
            self.wait_for(lambda: len(ui['results']) == 2)
            ui['places'].selection_set(1)
            widget._save_location()
        self.assertIsNone(widget._active_modal)
        self.assertEqual(ConfigManager(self.config.config_path).get_widget('weather', 'location'), other)
        self.assertEqual(ConfigManager(self.config.config_path).get_widget('weather', 'locations'), [CITY, other])
        self.assertFalse(self.errors)

    def test_inflight_network_does_not_block_ui_hide_or_shutdown(self):
        release, started = threading.Event(), threading.Event()
        threads = []
        def delayed(_location):
            threads.append(threading.get_ident())
            started.set()
            release.wait(3)
            return self.entry
        self.fetch.side_effect = delayed
        self.addCleanup(release.set)
        self.panels.open_panel('right', animate=False)
        widget = self.manager.widgets['weather']
        self.assertTrue(started.wait(1))
        ran = []
        self.root.after(0, lambda: ran.append(True))
        self.root.update()
        self.assertTrue(ran)
        self.assertNotEqual(threads[0], threading.get_ident())
        self.panels.close_panel('right', animate=False)
        self.assertIsNone(widget.update_job)
        before = time.monotonic()
        self.manager.close()
        self.assertLess(time.monotonic()-before, .5)
        release.set()
        self.wait_for(lambda: not widget._tasks['forecast'].empty())
        self.assertFalse(self.errors)

    def test_offline_preserves_visible_cached_forecast_and_cleans_search_timer(self):
        widget = self.open_weather()
        state = widget._state(CITY)
        state['entry'] = {**self.entry, 'expires': 0}
        self.fetch.side_effect = OSError('offline')
        widget._start_update_loop()
        self.wait_for(lambda: bool(state['error']))
        self.assertEqual(state['entry']['data'], self.entry['data'])
        self.assertGreater(state['retry_at'], time.time())
        widget._edit_location()
        release = threading.Event()
        self.addCleanup(release.set)
        def search(_query):
            release.wait(3)
            return [CITY]
        with patch.object(widget.client, 'search', side_effect=search):
            widget._search_ui['entry'].insert(0, 'Mexico')
            widget._begin_search()
        self.assertIsNotNone(widget._search_job)
        widget._close_modal()
        self.assertIsNone(widget._search_job)
        release.set()
        self.wait_for(lambda: not widget._tasks['search'].empty())
        self.assertFalse(self.errors)

    def test_city_tabs_keep_forecasts_separate_and_compact_opens_selected_detail(self):
        cities = [CITY, {**CITY, 'name': 'Mérida', 'lat': 20.97, 'lon': -89.62},
                  {**CITY, 'name': 'Tokio', 'lat': 35.68, 'lon': 139.69}]
        self.config.update_widget('weather', {'locations': cities, 'city_layout': 'tabs'})
        def fetch(city):
            data = copy.deepcopy(self.entry['data'])
            for row in data['properties']['timeseries']:
                row['data']['instant']['details']['air_temperature'] = 5 if city['name'] == 'Tokio' else 25
            return {**self.entry, 'key': location_key(city), 'data': data}
        self.fetch.side_effect = fetch
        widget = self.open_weather()
        self.assertEqual(self.fetch.call_count, 1)
        widget._select_location(location_key(cities[2]))
        self.wait_for(lambda: widget._state(cities[2])['entry'] is not None)
        self.assertEqual(widget._city_view(cities[2])['temperature'], 5)
        self.assertEqual(widget._city_view(CITY)['temperature'], 25)
        widget._select_location(location_key(CITY))
        self.assertEqual(self.fetch.call_count, 2)
        full_height = widget.win_h
        widget._set_view(compact=True)
        self.assertLess(widget.win_h, full_height*.6)
        row = next(rect for rect, action in widget._zones if action == ('detail', location_key(CITY)))
        widget._click(SimpleNamespace(x=(row[0]+row[2])/2, y=(row[1]+row[3])/2))
        self.assertTrue(widget.get_cfg('compact'))
        self.assertFalse(widget._compact_view())
        self.assertEqual(widget.get_cfg('city_layout'), 'tabs')
        self.assertEqual(widget.win_h, full_height)
        self.assertEqual(self.fetch.call_count, 2)
        self.assertTrue(ConfigManager(self.config.config_path).get_widget('weather', 'compact'))
        self.panels.close_panel('right', animate=False)
        self.assertTrue(widget._compact_view())
        self.assertIsNone(widget.update_job)
        self.panels.open_panel('right', animate=False)
        self.assertLess(widget.win_h, full_height*.6)
        self.assertEqual(self.fetch.call_count, 2)
        self.assertFalse(self.errors)

    def test_list_compact_scroll_only_fetches_visible_cities_and_survives_restart(self):
        cities = [{**CITY, 'name': f'Ciudad {index}', 'lat': index} for index in range(6)]
        self.config.update_widget('weather', {'locations': cities, 'compact': True, 'city_layout': 'list'})
        widget = self.open_weather()
        self.wait_for(lambda: all(widget._state(city)['entry'] for city in cities[:3]))
        self.assertEqual(self.fetch.call_count, 3)
        self.assertNotIn(location_key(cities[-1]), widget._states)
        widget._wheel(SimpleNamespace(delta=-360, y=100))
        self.wait_for(lambda: widget._state(cities[-1])['entry'] is not None)
        self.assertGreater(widget._scroll_y, 0)
        self.assertGreater(self.fetch.call_count, 3)
        self.assertLessEqual(self.fetch.call_count, 6)
        compact_scroll = widget._scroll_y
        widget._select_location(location_key(cities[-1]), detail=True)
        self.assertFalse(widget._compact_view())
        self.panels.close_panel('right', animate=False)
        self.assertIsNone(widget.update_job)
        count = self.fetch.call_count
        self.panels.open_panel('right', animate=False)
        self.assertTrue(widget._compact_view())
        self.assertEqual(widget._scroll_y, compact_scroll)
        self.assertEqual(self.fetch.call_count, count)
        saved = ConfigManager(self.config.config_path).data['widgets']['weather']
        self.assertEqual(saved['locations'], cities)
        self.assertTrue(saved['compact'])
        self.assertEqual(saved['city_layout'], 'list')
        self.assertFalse(self.errors)

    def test_temporary_detail_survives_scrolling_out_of_view_and_resets_when_panel_closes_on_another_tab(self):
        self.config.update_widget('weather', {'compact': True})
        self.config.update_side_panel('right', {'tabs': [
            {'id': 'climate', 'name': 'Clima', 'widgets': ['weather']},
            {'id': 'other', 'name': 'Otra', 'widgets': []}]})
        self.manager.live_update()
        widget = self.open_weather()
        compact_height = widget.win_h
        widget._select_location(location_key(CITY), detail=True)
        widget.set_panel_sleeping(True)
        self.assertFalse(widget._compact_view())
        widget.set_panel_sleeping(False)
        self.assertGreater(widget.win_h, compact_height)
        self.assertTrue(self.panels.switch_tab('right', 'other'))
        self.assertFalse(widget._compact_view())
        self.panels.close_panel('right', animate=False)
        self.assertTrue(widget._compact_view())
        self.panels.open_panel('right', animate=False, tab_id='climate')
        self.assertEqual(widget.win_h, compact_height)
        self.assertEqual(self.fetch.call_count, 1)
        self.assertFalse(self.errors)

    def test_explicit_full_view_remains_full_after_panel_closes(self):
        self.config.update_widget('weather', {'compact': True})
        widget = self.open_weather()
        widget._select_location(location_key(CITY), detail=True)
        widget._set_view(compact=False)
        full_height = widget.win_h
        self.panels.close_panel('right', animate=False)
        self.panels.open_panel('right', animate=False)
        self.assertFalse(widget._compact_view())
        self.assertEqual(widget.win_h, full_height)
        self.assertFalse(ConfigManager(self.config.config_path).get_widget('weather', 'compact'))
        self.config.update_widget('weather', {'compact': True})
        self.manager.live_update()
        self.assertTrue(widget._compact_view())
        self.assertLess(widget.win_h, full_height)
        self.assertEqual(self.fetch.call_count, 1)
        self.assertFalse(self.errors)

    def test_settings_mode_change_loads_new_visible_cities_without_waiting_for_periodic_refresh(self):
        other = {**CITY, 'name': 'Mérida', 'lat': 20.97, 'lon': -89.62}
        self.config.update_widget('weather', {'locations': [CITY, other], 'city_layout': 'tabs'})
        widget = self.open_weather()
        self.assertEqual(self.fetch.call_count, 1)
        self.config.update_widget('weather', {'city_layout': 'list', 'compact': True})
        self.manager.live_update()
        self.wait_for(lambda: widget._state(other)['entry'] is not None)
        self.assertEqual(self.fetch.call_count, 2)
        self.assertTrue(widget.get_cfg('compact'))
        self.assertFalse(self.errors)

    def test_compact_forecast_switches_between_hours_and_days_without_fetching_again(self):
        self.config.update_widget('weather', {'compact': True})
        widget = self.open_weather()
        for mode in ['hours', 'days']:
            widget._set_view(compact_forecast=mode)
            self.assertEqual(ConfigManager(self.config.config_path).get_widget('weather', 'compact_forecast'), mode)
            for width in [300, 600]:
                widget._panel_target_w = width
                widget._render()
                self.assertTrue(any(action == ('detail', location_key(CITY)) for _, action in widget._zones))
        self.assertEqual(self.fetch.call_count, 1)
        self.panels.close_panel('right', animate=False)
        self.panels.open_panel('right', animate=False)
        self.assertTrue(widget._compact_view())
        self.assertEqual(widget.get_cfg('compact_forecast'), 'days')
        self.assertFalse(self.errors)

    def test_removing_city_during_request_cannot_restore_it_or_overwrite_another_forecast(self):
        widget = self.open_weather()
        other = {**CITY, 'name': 'Mérida', 'lat': 20.97, 'lon': -89.62}
        release = threading.Event()
        self.addCleanup(release.set)
        def delayed(city):
            release.wait(3)
            return {**self.entry, 'key': location_key(city)}
        self.fetch.side_effect = delayed
        self.config.update_widget('weather', {'locations': [CITY, other], 'city_layout': 'tabs'})
        widget._select_location(location_key(other))
        self.assertIn('forecast', widget._tasks)
        widget._remove_location(location_key(other))
        self.assertEqual(widget._locations(), [CITY])
        release.set()
        self.wait_for(lambda: 'forecast' not in widget._tasks)
        self.assertNotIn(location_key(other), widget._states)
        self.assertEqual(widget._state(CITY)['entry']['key'], location_key(CITY))
        widget._remove_location(location_key(CITY))
        self.assertFalse(widget._locations())
        self.assertIsNone(widget.get_cfg('location'))
        self.assertFalse(self.errors)


if __name__ == '__main__':
    unittest.main()
