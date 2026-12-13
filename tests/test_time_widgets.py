from datetime import datetime, timezone
import ctypes
from ctypes import wintypes
from pathlib import Path
import sys
import tempfile
import threading
import time
import tkinter as tk
from types import SimpleNamespace
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from config import ConfigManager
from custom_menu import CustomMenu
from desktop_widgets import DesktopWidgetManager
from side_panels import SidePanelController
from time_widgets import Stopwatch, duration_text, time_zones, zoned_time, windows_zone, resolve_city_zone
from widget_appearance import SURFACE_STYLES
import window_utils


class TimeLogicTests(unittest.TestCase):
    def test_stopwatch_pause_resume_laps_and_reset_do_not_drift(self):
        now = [100.0]
        timer = Stopwatch(lambda: now[0])
        timer.toggle()
        now[0] = 110.25
        timer.lap()
        now[0] = 120.5
        timer.toggle()
        now[0] = 500
        self.assertEqual(timer.elapsed(), 20.5)
        timer.lap()
        self.assertEqual(timer.laps, [10.25])
        timer.toggle()
        now[0] = 510.75
        timer.lap()
        self.assertEqual(timer.laps, [10.25, 31.25])
        self.assertEqual(duration_text(timer.elapsed()), '00:00:31.25')
        self.assertEqual(duration_text(90061.75), '25:01:01.75')
        timer.reset()
        self.assertFalse(timer.running)
        self.assertEqual(timer.elapsed(), 0)
        self.assertFalse(timer.laps)

    def test_laps_have_a_bounded_memory_cost(self):
        timer = Stopwatch(lambda: 100)
        timer.toggle()
        for _ in range(1000):
            timer.lap()
        self.assertEqual(len(timer.laps), 100)

    def test_windows_zones_handle_dst_date_rollover_and_fractional_offsets(self):
        cases = [
            ('GMT Standard Time', (2026, 1, 1, 12), (2026, 1, 1, 12, 0)),
            ('GMT Standard Time', (2026, 7, 1, 12), (2026, 7, 1, 13, 0)),
            ('Tokyo Standard Time', (2026, 12, 31, 18), (2027, 1, 1, 3, 0)),
            ('India Standard Time', (2026, 1, 1, 12), (2026, 1, 1, 17, 30)),
            ('Nepal Standard Time', (2026, 1, 1, 12), (2026, 1, 1, 17, 45)),
            ('Central Standard Time (Mexico)', (2026, 7, 1, 12), (2026, 7, 1, 6, 0)),
        ]
        for key, utc, expected in cases:
            with self.subTest(key=key, utc=utc):
                self.assertEqual(zoned_time(key, datetime(*utc, tzinfo=timezone.utc)), datetime(*expected))
        self.assertIs(time_zones(), time_zones())
        with self.assertRaises(KeyError):
            zoned_time('Missing time zone', datetime.now(timezone.utc))

    def test_detected_iana_zones_map_to_windows_with_dst_and_fractional_offsets(self):
        for iana, windows in [('America/Mexico_City', 'Central Standard Time (Mexico)'),
                              ('America/Cancun', 'Eastern Standard Time (Mexico)'),
                              ('Europe/London', 'GMT Standard Time'), ('Asia/Kathmandu', 'Nepal Standard Time')]:
            self.assertEqual(windows_zone(iana), windows)
        self.assertEqual(zoned_time(windows_zone('Europe/London'), datetime(2026, 7, 1, 12, tzinfo=timezone.utc)).hour, 13)
        value = zoned_time(windows_zone('Asia/Kathmandu'), datetime(2026, 1, 1, 12, tzinfo=timezone.utc))
        self.assertEqual((value.hour, value.minute), (17, 45))
        for invalid in ['Invalid/Zone', '', None]:
            with self.assertRaises(ValueError):
                windows_zone(invalid)

    def test_detected_zone_cache_survives_restart_without_repeating_requests(self):
        from weather_widget import WeatherClient
        from unittest.mock import Mock
        city = {'name': 'Katmandú', 'country': 'Nepal', 'lat': 27.7172, 'lon': 85.3240}
        with tempfile.TemporaryDirectory(dir=Path(__file__).parent) as directory:
            path = Path(directory)/'world-cities.json'
            request = Mock(return_value=({'timeZone': 'Asia/Kathmandu'}, {}))
            client = WeatherClient(path, request=request)
            result = resolve_city_zone(client, city)
            self.assertEqual(result['zone'], 'Nepal Standard Time')
            self.assertEqual(result['iana_zone'], 'Asia/Kathmandu')
            self.assertEqual(resolve_city_zone(WeatherClient(path, request=request), city), result)
            self.assertEqual(request.call_count, 1)


class TimeWidgetTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(dir=Path(__file__).parent)
        self.addCleanup(self.temp.cleanup)
        self.config = ConfigManager(str(Path(self.temp.name)/'config.json'))
        for options in self.config.data['widgets'].values():
            options['enabled'] = False
        self.config.data['side_panels']['right'].update(enabled=True, widgets=['stopwatch', 'world_clock'], panel_width=400)
        self.config.data['side_panels']['left']['enabled'] = False
        self.config.save()
        self.root = tk.Tk()
        self.root.withdraw()
        self.addCleanup(self.root.destroy)
        self.errors = []
        self.root.report_callback_exception = lambda *args: self.errors.append(args)
        self.metrics = window_utils.get_screen_metrics(point=(0, 0))
        self.metrics.update(work_left=-4000, work_right=-2080, work_top=-4000, work_bottom=-3200,
                            work_w=1920, work_h=800, dpi_scale=1)
        for name in ('side_panels.get_screen_metrics', 'time_widgets.get_screen_metrics'):
            patcher = patch(name, return_value=self.metrics)
            patcher.start()
            self.addCleanup(patcher.stop)
        patcher = patch.object(SidePanelController, '_sync_guide')
        patcher.start()
        self.addCleanup(patcher.stop)
        self.manager = DesktopWidgetManager(self.root, self.config)
        self.addCleanup(self.manager.close)
        self.addCleanup(CustomMenu.close_all)
        self.panels = self.manager.side_panels
        self.panels.open_panel('right', animate=False)
        self.stopwatch = self.manager.widgets['stopwatch']
        self.world = self.manager.widgets['world_clock']

    def click(self, widget, action):
        rect = next(rect for rect, key in widget._zones if key == action)
        widget._click(SimpleNamespace(x=(rect[0]+rect[2])/2, y=(rect[1]+rect[3])/2))

    def wait_for(self, predicate):
        deadline = time.monotonic()+3
        while not predicate() and time.monotonic() < deadline:
            self.root.update()
            time.sleep(.01)
        self.assertTrue(predicate())

    def test_controls_keep_time_while_closed_without_running_callbacks(self):
        now = [100]
        self.stopwatch.timer.clock = lambda: now[0]
        self.click(self.stopwatch, 'toggle')
        now[0] = 115.25
        self.click(self.stopwatch, 'lap')
        self.assertEqual(self.stopwatch.timer.laps, [15.25])
        self.assertIsNotNone(self.stopwatch.update_job)
        self.panels.close_panel('right', animate=False)
        self.assertIsNone(self.stopwatch.update_job)
        self.assertIsNone(self.world.update_job)
        self.assertNotIn(self.stopwatch.top_hwnd, window_utils._surface_cache)
        now[0] = 200
        self.panels.open_panel('right', animate=False)
        self.assertEqual(self.stopwatch.timer.elapsed(), 100)
        self.click(self.stopwatch, 'toggle')
        self.assertIsNone(self.stopwatch.update_job)
        self.click(self.stopwatch, 'reset')
        self.assertEqual(self.stopwatch.timer.elapsed(), 0)
        self.assertFalse(self.stopwatch.timer.laps)
        self.manager.close()
        self.assertIsNone(self.panels._poll_job)
        self.assertFalse(self.errors)

    def test_compact_header_and_live_card_color_and_transparency(self):
        state = self.panels._panels['right']
        dy = state['drawer_rect'][1]
        self.assertLessEqual(self.stopwatch._panel_rect[1]-dy, 44)
        self.config.update_side_panel('right', {'panel_color': '#345678', 'panel_opacity': .55})
        self.manager.live_update()
        card = self.world._build_card_surface(260, 140)
        self.assertEqual(card.getpixel((130, 70)), (52, 86, 120, int(255*.55)))
        surface = window_utils._surface_cache[self.world.top_hwnd]
        self.assertEqual(surface[0:2], (self.world.win_w, self.world.win_h))
        with patch('time_widgets.datetime') as clock, patch.object(self.world, '_render') as render:
            clock.now.return_value = datetime(2026, 12, 12, 10, 15, 30, tzinfo=timezone.utc)
            self.world._start_update_loop()
            job = self.world.update_job
            self.root.after_cancel(job)
            self.world._tick()
            self.assertEqual(render.call_count, 1)

    def test_world_city_add_edit_remove_persists_and_menu_opens(self):
        self.click(self.world, 'add')
        modal = self.world._active_modal
        body = modal.winfo_children()[0]
        ui = self.world._lookup_ui
        found = {'name': 'Katmandú', 'country': 'Nepal', 'lat': 27.7172, 'lon': 85.3240}
        with patch.object(self.world._city_client, 'search', return_value=[found]), \
             patch('time_widgets.resolve_city_zone', return_value={**found, 'zone': 'Nepal Standard Time', 'iana_zone': 'Asia/Kathmandu'}):
            ui['query'].insert(0, 'Katmandú')
            self.world._search_cities()
            self.wait_for(lambda: len(ui['results']) == 1)
            ui['places'].selection_set(0)
            self.world._choose_city_result()
            self.wait_for(lambda: ui['selected'] is not None)
        color_button = next(child for child in body.winfo_children() if isinstance(child, tk.Button) and child.cget('text') == 'Color del nombre')
        with patch('time_widgets.colorchooser.askcolor', return_value=((255,180,0),'#ffb400')):
            color_button.invoke()
        next(child for child in body.winfo_children() if isinstance(child, tk.Button) and child.cget('text') == 'Guardar').invoke()
        self.assertIsNone(self.world._active_modal)
        cities = ConfigManager(self.config.config_path).get_widget('world_clock', 'cities')
        city = cities[-1]
        self.assertEqual((city['name'], city['zone']), ('Katmandú', 'Nepal Standard Time'))
        self.assertEqual(city['iana_zone'], 'Asia/Kathmandu')
        self.assertEqual(city['lat'], 27.7172)
        self.assertEqual(city['color'], '#ffb400')
        self.world._edit_city(city['id'])
        self.assertIsNotNone(self.world._active_modal)
        self.world._close_modal()
        self.world._settings_menu(SimpleNamespace(x_root=-3500, y_root=-3500))
        self.assertTrue(CustomMenu.has_active_menu())
        CustomMenu.close_all()
        self.world._remove_city(city['id'])
        self.assertEqual(len(ConfigManager(self.config.config_path).get_widget('world_clock', 'cities')), len(cities)-1)
        self.assertFalse(self.errors)

    def test_city_name_alone_cannot_be_saved_and_zone_failure_never_defaults_to_utc(self):
        original = len(self.world._cities())
        self.click(self.world, 'add')
        ui = self.world._lookup_ui
        ui['name'].set('París')
        self.world._save_city()
        self.assertEqual(len(self.world._cities()), original)
        self.assertIsNotNone(self.world._active_modal)
        found = {'name': 'París', 'region': 'Texas', 'country': 'Estados Unidos', 'lat': 33.66, 'lon': -95.55}
        ui['results'] = [found]
        ui['places'].insert(tk.END, 'París, Texas, Estados Unidos')
        ui['places'].selection_set(0)
        with patch('time_widgets.resolve_city_zone', side_effect=OSError('offline')):
            self.world._choose_city_result()
            self.wait_for(lambda: self.world._lookup_task is None)
        self.world._save_city()
        self.assertEqual(len(self.world._cities()), original)
        self.assertIsNone(ui['selected'])
        self.assertFalse(self.errors)

    def test_slow_city_search_does_not_block_tk_and_closing_cancels_lookup_poll(self):
        self.click(self.world, 'add')
        ui = self.world._lookup_ui
        ui['query'].insert(0, 'Mérida')
        release, started = threading.Event(), threading.Event()
        self.addCleanup(release.set)
        def delayed(_query):
            started.set()
            release.wait(3)
            return []
        with patch.object(self.world._city_client, 'search', side_effect=delayed):
            self.world._search_cities()
            self.assertTrue(started.wait(1))
            ran = []
            self.root.after(0, lambda: ran.append(True))
            self.root.update()
            self.assertTrue(ran)
            self.panels.close_panel('right', animate=False)
            self.assertIsNone(self.world._lookup_job)
            self.assertIsNone(self.world._active_modal)
            self.assertIsNone(self.world.update_job)
            release.set()
            self.wait_for(lambda: not self.world._lookup_task[3].empty())
        self.assertFalse(self.errors)

    def test_homonymous_city_search_keeps_the_selected_country_and_detected_zone(self):
        self.click(self.world, 'add')
        ui = self.world._lookup_ui
        choices = [{'name': 'Mérida', 'region': 'Yucatán', 'country': 'México', 'lat': 20.97, 'lon': -89.62},
                   {'name': 'Mérida', 'region': 'Extremadura', 'country': 'España', 'lat': 38.92, 'lon': -6.34}]
        def detect(_client, city):
            iana = 'Europe/Madrid' if city['country'] == 'España' else 'America/Merida'
            return {**city, 'iana_zone': iana, 'zone': windows_zone(iana)}
        with patch.object(self.world._city_client, 'search', return_value=choices), \
             patch('time_widgets.resolve_city_zone', side_effect=detect):
            ui['query'].insert(0, 'Mérida')
            self.world._search_cities()
            self.wait_for(lambda: len(ui['results']) == 2)
            self.assertIn('México', ui['places'].get(0))
            self.assertIn('España', ui['places'].get(1))
            ui['places'].selection_set(1)
            self.world._choose_city_result()
            self.wait_for(lambda: ui['selected'] is not None)
            self.world._save_city()
        city = ConfigManager(self.config.config_path).get_widget('world_clock', 'cities')[-1]
        self.assertEqual((city['name'], city['country'], city['lat']), ('Mérida', 'España', 38.92))
        self.assertEqual(city['zone'], 'Romance Standard Time')
        self.assertFalse(self.errors)

    def test_existing_city_can_change_display_name_and_color_without_another_lookup(self):
        current = self.world._cities()[0]
        self.world._edit_city(current['id'])
        with patch.object(self.world._city_client, 'request', side_effect=AssertionError('Unexpected network request')):
            self.world._lookup_ui['name'].set('Sede principal')
            self.world._lookup_ui['color'].set('#ffb400')
            self.world._save_city()
        saved = next(city for city in ConfigManager(self.config.config_path).get_widget('world_clock', 'cities')
                     if city['id'] == current['id'])
        self.assertEqual(saved['name'], 'Sede principal')
        self.assertEqual(saved['color'], '#ffb400')
        self.assertEqual(saved['zone'], current['zone'])
        self.assertFalse(self.errors)

    def test_world_city_drag_reorders_and_preserves_names_colors_and_zones(self):
        cities = [dict(city,color=('#fbbf24' if i == 0 else '#a78bfa')) for i,city in enumerate(self.world._cities())]
        self.config.update_widget('world_clock',{'cities':cities})
        self.world._render()
        first, last = self.world._city_row_rects[0][0], self.world._city_row_rects[-1][0]
        self.world._click(SimpleNamespace(x=first[0]+10,y=(first[1]+first[3])/2))
        event = SimpleNamespace(x=last[0]+10,y=last[3]-1)
        self.world._city_motion(event)
        self.assertTrue(self.world._city_dragging)
        self.assertTrue(self.panels.is_panel_busy('right'))
        self.world._city_release(event)
        saved = ConfigManager(self.config.config_path).get_widget('world_clock','cities')
        self.assertEqual([city['id'] for city in saved], [cities[1]['id'],cities[2]['id'],cities[0]['id']])
        self.assertEqual(saved[-1], cities[0])
        self.assertIsNone(self.world._active_modal)
        self.assertIsNone(self.world._city_scroll_job)

    def test_shared_appearance_applies_across_tabs_without_overwriting_desktop_preferences(self):
        self.config.update_widget('world_clock', {'bg_color':'#123456','opacity':.5})
        self.config.update_side_panel('right',{'panel_style':'oled','panel_color':'#345678','panel_opacity':.65,
            'tabs':[dict(id='a',name='Uno',start_pct=10,end_pct=45,widgets=['stopwatch']),
                    dict(id='b',name='Dos',start_pct=55,end_pct=90,widgets=['world_clock'])]})
        self.manager.live_update()
        for tab,widget in [('a',self.stopwatch),('b',self.world)]:
            self.assertTrue(self.panels.switch_tab('right',tab))
            self.assertEqual(widget.get_cfg('widget_style'),'oled')
            self.assertEqual(widget.get_cfg('bg_color'),'#345678')
            self.assertEqual(widget.get_cfg('opacity'),.65)
        self.assertEqual(self.config.get_widget('world_clock','bg_color'),'#123456')
        self.assertEqual(self.config.get_widget('world_clock','opacity'),.5)
        def surface_alpha(hwnd):
            width,height,*_,bits = window_utils._surface_cache[hwnd]
            return ctypes.string_at(bits.value+((height-5)*width+width//2)*4+3,1)[0]
        panel_alpha = surface_alpha(self.panels._panels['right']['drawer_hwnd'])
        self.config.update_side_panel('right',{'widget_opacity':.3})
        self.manager.live_update()
        for tab,widget in [('a',self.stopwatch),('b',self.world)]:
            self.assertTrue(self.panels.switch_tab('right',tab))
            self.assertEqual(widget.get_cfg('opacity'),.3)
            self.assertEqual(surface_alpha(widget.top_hwnd),int(255*.3))
            self.assertEqual(surface_alpha(self.panels._panels['right']['drawer_hwnd']),panel_alpha)
        saved = ConfigManager(self.config.config_path).data['side_panels']['right']
        self.assertEqual(saved['widget_opacity'],.3)
        self.assertEqual(saved['panel_opacity'],.65)
        self.panels.remove_widget_from_panel('world_clock')
        self.assertEqual(self.world.get_cfg('bg_color'),'#123456')
        self.assertEqual(self.world.get_cfg('opacity'),.5)

    def test_partial_cards_stay_visible_and_native_clipping_matches_the_viewport(self):
        self.metrics.update(work_bottom=self.metrics['work_top']+340,work_h=340)
        self.panels._layout_open_panel('right')
        state = self.panels._panels['right']
        self.assertGreater(state['content_h'],state['body_h'])
        self.assertFalse(self.world._panel_sleeping)
        self.assertIsNotNone(self.world._panel_clip)
        self.assertIn(self.world.top_hwnd,window_utils._surface_cache)
        region = window_utils.gdi32.CreateRectRgn(0,0,0,0)
        user32,gdi32 = window_utils.user32,window_utils.gdi32
        user32.GetWindowRgn.argtypes = [wintypes.HWND,wintypes.HRGN]
        gdi32.GetRgnBox.argtypes = [wintypes.HRGN,ctypes.POINTER(wintypes.RECT)]
        try:
            self.assertNotEqual(user32.GetWindowRgn(self.world.top_hwnd,region),0)
            box = wintypes.RECT()
            gdi32.GetRgnBox(region,ctypes.byref(box))
            self.assertEqual((box.left,box.top,box.right,box.bottom),self.world._panel_clip)
        finally:
            gdi32.DeleteObject(region)
        before = state['scroll_y']
        self.world.canvas.event_generate('<MouseWheel>',delta=-120)
        self.assertGreater(state['scroll_y'],before)
        top = self.stopwatch._panel_rect[1]+self.stopwatch.win_h
        self.assertEqual(self.world._panel_rect[1]-top,state['widget_gap'])
        self.assertFalse(self.stopwatch._panel_sleeping)

    def test_styles_have_distinct_surfaces_and_oled_stays_black(self):
        pixels = set()
        for style in SURFACE_STYLES:
            self.config.data['side_panels']['right'].update(panel_style=style,panel_color='')
            image = self.world._build_card_surface(260,140)
            pixel = image.getpixel((130,70))
            pixels.add(pixel[:3])
            if style == 'oled':
                self.assertEqual(pixel[:3],(0,0,0))
            if style == 'minimal':
                self.assertGreater(sum(pixel[:3]),100)
        self.assertEqual(len(pixels),len(SURFACE_STYLES))


if __name__ == '__main__':
    unittest.main()
