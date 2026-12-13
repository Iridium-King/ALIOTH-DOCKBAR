from collections import OrderedDict
import ctypes
import os
import sys
from pathlib import Path
import tempfile
import threading
import time
import tkinter as tk
import unittest
import uuid
from unittest.mock import patch
from types import SimpleNamespace

from PIL import Image, ImageDraw
import win32con
import win32gui
from config import ConfigManager
from desktop_widgets import PwaWidget
from dock_window import DockWindow
from group_flyout import GroupFlyout
import hotkey_manager
import icon_extractor
import local_state
from local_state import create_instance_mutex
import todo_store
from widget_runtime import WidgetRuntime
import window_utils


class Scheduler:
    def __init__(self):
        self.jobs = {}
        self.sequence = 0

    def after(self, delay, callback):
        self.sequence += 1
        self.jobs[self.sequence] = callback
        return self.sequence

    def after_cancel(self, job):
        self.jobs.pop(job, None)


class ScanTests(unittest.TestCase):
    def test_desktop_order_uses_one_scan_and_rechecks_missing_windows(self):
        order = {}
        native = window_utils.user32
        with patch.object(native, 'GetTopWindow', return_value=9), \
             patch.object(native, 'GetWindow', side_effect=[4, 1, 0, 7]) as walk:
            window_utils.find_lowest_app_above_desktop(exclude_hwnds=(9, 4, 1), z_order=order)
            self.assertTrue(window_utils.is_hwnd_behind(4, 9, order))
            self.assertFalse(window_utils.is_hwnd_behind(4, 1, order))
            self.assertEqual(walk.call_count, 3)
            self.assertTrue(window_utils.is_hwnd_behind(7, 1, order))
            self.assertEqual(walk.call_count, 4)

    def test_repeated_refresh_has_one_timer_and_no_closed_window_icons(self):
        dock = DockWindow.__new__(DockWindow)
        dock.root = Scheduler()
        dock.config_mgr = type('Config', (), {'get': lambda *_: True})()
        dock.items = []
        dock.pinned_items = [{'id': 'pinned'}]
        dock.icon_cache = {'pinned': Image.new('RGBA', (128, 128))}
        dock._scaled_icon_cache = OrderedDict()
        dock._dynamic_icon_cache = OrderedDict()
        dock._last_dynamic_sig = ()
        dock._last_running_sig = ()
        dock._rebuild_display_items = lambda: None
        dock.update_geometry = lambda: None
        with patch.object(icon_extractor, 'get_window_icon', side_effect=lambda *a, **k: Image.new('RGBA', (128, 128))):
            for index in range(50):
                dock._collect_open_windows = lambda i=index: (set(), [], [(i + 1, 'app.exe', str(i), '', str(i), '')])
                dock._scan_running_apps()
                self.assertEqual(len(dock.root.jobs), 1)
                self.assertEqual(len(dock.icon_cache), 2)
                self.assertEqual(len(dock._dynamic_icon_cache), 1)
                dyn_id = dock.dynamic_open_items[0]['id']
                dock._scaled_icon_cache[(dyn_id, 60)] = Image.new('RGBA', (60, 60))
            dock._collect_open_windows = lambda: (set(), [], [])
            dock._scan_running_apps()
        self.assertEqual(set(dock.icon_cache), {'pinned'})
        self.assertFalse(dock._dynamic_icon_cache)
        self.assertFalse(dock._scaled_icon_cache)

    def test_shell_com_initialization_is_balanced_on_failure(self):
        for initialized in (0, 1, -2147417850):
            with patch.object(icon_extractor.ole32, 'CoInitialize', return_value=initialized), \
                 patch.object(icon_extractor.ole32, 'CoUninitialize') as release, \
                 patch.object(icon_extractor.shell32, 'SHCreateItemFromParsingName', return_value=-1):
                self.assertIsNone(icon_extractor.extract_shell_image_factory('test'))
                self.assertEqual(release.call_count, int(initialized in (0, 1)))


class ImageResourceTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(dir=Path(__file__).parent)
        self.addCleanup(self.temp.cleanup)
        self.config = ConfigManager(os.path.join(self.temp.name, 'config.json'))
        self.root = tk.Tk()
        self.root.withdraw()
        self.addCleanup(self.root.destroy)

    def test_panel_reuses_backdrop_and_releases_sleeping_widget_pixels(self):
        from desktop_widgets import DesktopWidgetManager
        from side_panels import SidePanelController

        for options in self.config.data['widgets'].values():
            options['enabled'] = False
        panel = self.config.data['side_panels']['left']
        panel.update(enabled=True, pinned_open=False, widgets=['notes'])
        with patch.object(SidePanelController, '_sync_guide'):
            manager = DesktopWidgetManager(self.root, self.config)
            self.addCleanup(manager.close)
            panels = manager.side_panels
            for _ in range(2):
                panels.open_panel('left', animate=False)
                widget = manager.widgets['notes']
                state = panels._panels['left']
                drawer = state['drawer_hwnd']
                self.assertIn(widget.top_hwnd, window_utils._surface_cache)
                self.assertIn(drawer, window_utils._surface_cache)
                self.assertIsNone(state['drawer_surf'])
                x, y = state['drawer_rect'][:2]
                with patch('side_panels.update_layered_pil', wraps=window_utils.update_layered_pil) as upload:
                    panels._present_drawer('left', x, y, 180)
                    upload.assert_not_called()
                    window_utils.release_layered_surface(drawer)
                    panels._present_drawer('left', x, y)
                    upload.assert_called_once()
                panels.close_panel('left', animate=False)
                self.assertIsNone(widget._card_bg_cache)
                self.assertNotIn(widget.top_hwnd, window_utils._surface_cache)
                self.assertNotIn(drawer, window_utils._surface_cache)

    def test_wallpaper_strips_preserve_opaque_pixels_at_every_row(self):
        from wallpaper_layer import DesktopWallpaperWidget

        widget = DesktopWallpaperWidget(None, self.config)
        self.addCleanup(widget._release_bitmap)
        image = Image.frombytes('RGB', (513, 255), bytes(range(255)) * (513 * 3))
        self.assertTrue(widget._upload_rgb_to_dib(image))
        actual = ctypes.string_at(widget._bits_ptr, image.width * image.height * 4)
        self.assertEqual(actual, image.convert('RGBA').tobytes('raw', 'BGRA'))

    def test_wave_layout_updates_after_clock_or_spacing_change(self):
        dock = DockWindow.__new__(DockWindow)
        dock.config_mgr = self.config
        dock.items = [{'type': 'app'}, {'type': 'clock'}]
        self.config.data['appearance']['dock_clock_aspect'] = '1_1'
        first = dock._wave_layout(48, 10, 1.7, 140)
        self.assertIs(first, dock._wave_layout(48, 10, 1.7, 140))
        self.config.data['appearance']['dock_clock_aspect'] = '2_1'
        wide = dock._wave_layout(48, 10, 1.7, 140)
        self.assertGreater(wide[1], first[1])
        self.assertEqual(dock._wave_layout(48, 15, 1.7, 140)[1], wide[1] + 5)

    def test_pwa_cache_contains_only_display_sized_images_and_clears_on_hide(self):
        source = os.path.join(self.temp.name, 'large.png')
        Image.new('RGBA', (1024, 1024), 'blue').save(source)
        widget = PwaWidget(self.root, self.config)
        for index in range(40):
            icon = widget._get_pwa_icon({'id': str(index), 'icon_src': source}, 48)
            self.assertEqual(icon.size, (48, 48))
        self.assertLessEqual(len(widget._icon_cache), 32)
        widget.hide(animate=False)
        self.assertFalse(widget._icon_cache)
        self.assertIsNone(widget.photo_ref)

    def test_large_layered_surface_has_identical_pixels(self):
        top = tk.Toplevel(self.root)
        self.addCleanup(top.destroy)
        handle = window_utils.set_tool_window(top, layered=True)
        self.addCleanup(lambda: window_utils.release_layered_surface(handle))
        top.geometry('530x515+0+0')
        top.update_idletasks()
        image = Image.new('RGBA', (530, 515), (120, 40, 200, 80))
        draw = ImageDraw.Draw(image)
        for y in range(515):
            draw.line((0, y, 529, y), fill=(y % 256, 40, 200, (y * 3) % 256))
        self.assertTrue(window_utils.update_layered_pil(handle, 0, 0, image))
        entry = window_utils._surface_cache[handle]
        actual = ctypes.string_at(entry[5], 530 * 515 * 4)
        self.assertEqual(actual, image.convert('RGBa').tobytes('raw', 'BGRa'))

    def test_shared_runtime_imports_external_tasks_and_releases_windows(self):
        import time
        unique = 'Local\\AliothWidgetsTest_' + uuid.uuid4().hex
        with patch('widget_runtime.create_instance_mutex', side_effect=lambda _: create_instance_mutex(unique)):
            runtime = WidgetRuntime(self.root, self.config)
        self.addCleanup(runtime.close)
        self.assertTrue(runtime.active)
        self.assertIs(runtime.root, self.root)
        self.assertIs(runtime.config, self.config)
        added = todo_store.add_task('External change', config_path=self.config.config_path)
        deadline = time.monotonic() + .6
        while time.monotonic() < deadline:
            self.root.update()
            time.sleep(.01)
        notebooks = runtime.manager.widgets['todo_list'].get_cfg('notebooks')
        self.assertTrue(any(task['id'] == added['task']['id'] for nb in notebooks for task in nb['tasks']))
        runtime.close()
        self.assertIsNone(runtime.manager)
        self.assertIsNone(runtime.job)
        self.assertIsNone(runtime.mutex)


class SharedDockTests(unittest.TestCase):
    def test_hotkey_receiver_can_restart_and_dispatch_native_messages(self):
        with patch.object(hotkey_manager.user32, 'RegisterHotKey', return_value=True), \
             patch.object(hotkey_manager.user32, 'UnregisterHotKey', return_value=True):
            for _ in range(2):
                received = threading.Event()
                manager = hotkey_manager.GlobalHotkeyManager(on_spotlight=received.set)
                manager.start()
                try:
                    deadline = time.monotonic() + 2
                    while not manager._hwnd and time.monotonic() < deadline:
                        time.sleep(.01)
                    hwnd = manager._hwnd
                    self.assertTrue(hwnd)
                    win32gui.SendMessage(hwnd, win32con.WM_NULL, 0, 1 << 40)
                    win32gui.PostMessage(hwnd, win32con.WM_HOTKEY, 1001, 0)
                    self.assertTrue(received.wait(2))
                finally:
                    manager.stop()
                self.assertFalse(manager._thread.is_alive())
                self.assertFalse(win32gui.IsWindow(hwnd))
                self.assertFalse(manager._hotkey_ids)

    def test_destroying_folder_owner_cancels_timers_and_releases_surface(self):
        root = tk.Tk()
        root.withdraw()
        try:
            folder = GroupFlyout(root, {'id': 'group', 'items': []}, (10, 10, 60, 60))
            folder._render()
            hwnd = folder.top_hwnd
            self.assertIn(hwnd, window_utils._surface_cache)
            self.assertIsNotNone(folder._check_job)
            folder.close()
        finally:
            root.destroy()
        self.assertIsNone(folder.window)
        self.assertNotIn(hwnd, window_utils._surface_cache)
        self.assertFalse(root.tk.call('after', 'info'))

    def test_busy_settings_port_keeps_dock_and_native_panel_available_until_scoped_stop(self):
        output, errors = sys.stdout, sys.stderr
        try:
            import main
        finally:
            sys.stdout, sys.stderr = output, errors
        import settings_server

        with tempfile.TemporaryDirectory(dir=Path(__file__).parent) as directory, \
             settings_server.ReusableThreadingHTTPServer(
                 ('127.0.0.1', 0), settings_server.SettingsApiHandler
             ) as reserved:
            config = ConfigManager(os.path.join(directory, 'config.json'))
            config.set('general', 'start_with_windows', False)
            for name, options in config.data['widgets'].items():
                if options.get('enabled'):
                    config.set_widget(name, 'enabled', False)
            observed = []

            def make_dock(*args, **kwargs):
                dock = DockWindow(*args, **kwargs)
                close = dock.close

                def close_with_cleanup():
                    dock.root.after_cancel(watchdog)
                    close()

                def overdue():
                    observed.append("cierre fuera de plazo")
                    dock.close()

                def probe():
                    dock.on_open_settings()
                    observed.append(any(
                        isinstance(child, tk.Toplevel) and child.title().startswith('Configuración de Alioth Dockbar')
                        for child in dock.root.winfo_children()
                    ))
                    with patch.object(local_state, 'app_dir', return_value=os.path.join(directory, 'other')):
                        observed.append(local_state.request_stop())
                    observed.append(local_state.request_stop())

                dock.close = close_with_cleanup
                dock.root.after(200, probe)
                watchdog = dock.root.after(4000, overdue)
                return dock

            with patch('config.ConfigManager', return_value=config), \
                 patch('dock_window.DockWindow', side_effect=make_dock), \
                 patch.object(DockWindow, '_collect_open_windows', return_value=(set(), [], [])), \
                 patch.object(local_state, 'app_dir', return_value=directory), \
                 patch('hotkey_manager.GlobalHotkeyManager'), \
                 patch.object(settings_server, 'SERVER_PORT', reserved.server_port):
                self.assertTrue(main.run_dock())
            self.assertEqual(observed, [True, False, True])
            self.assertIsNone(settings_server._server_instance)

    def test_main_shutdown_leaves_no_tk_timers_or_widget_runtime(self):
        output, errors = sys.stdout, sys.stderr
        try:
            import main
        finally:
            sys.stdout, sys.stderr = output, errors
        import time
        import settings_server
        with tempfile.TemporaryDirectory(dir=Path(__file__).parent) as directory:
            config = ConfigManager(os.path.join(directory, 'config.json'))
            config.set('general', 'start_with_windows', False)
            created = []

            def make_dock(*args, **kwargs):
                dock = DockWindow(*args, **kwargs)
                created.append(dock)
                dock.root.after(600, dock.close)
                return dock

            unique = 'Local\\AliothMainTest_' + uuid.uuid4().hex
            with patch('config.ConfigManager', return_value=config), \
                 patch('dock_window.DockWindow', side_effect=make_dock), \
                 patch.object(DockWindow, '_collect_open_windows', return_value=(set(), [], [])), \
                 patch.object(settings_server, 'SERVER_PORT', 0), \
                 patch('widget_runtime.create_instance_mutex', side_effect=lambda _: create_instance_mutex(unique)):
                self.assertTrue(main.run_dock())
            self.assertFalse(created[0].root.tk.call('after', 'info'))
            self.assertIsNone(settings_server._server_instance)

    def test_shared_root_closes_widgets_and_loads_media_only_when_enabled(self):
        with tempfile.TemporaryDirectory(dir=Path(__file__).parent) as directory:
            config = ConfigManager(os.path.join(directory, 'config.json'))
            config.set('general', 'media_capsule_enabled', False)

            class Media:
                def __init__(self, dock):
                    self.dock = dock
                    self.window = self.hwnd = None
                    self.enabled = False

                def sync_visibility(self):
                    self.enabled = self.dock.config_mgr.get('general', 'media_capsule_enabled', False)

                def hide(self):
                    self.enabled = False

                def sync_z_order(self, *_):
                    pass

            unique = 'Local\\AliothSharedRootTest_' + uuid.uuid4().hex
            with patch.object(DockWindow, '_collect_open_windows', return_value=(set(), [], [])), \
                 patch.dict(sys.modules, {'media_capsule': SimpleNamespace(MediaCapsule=Media)}), \
                 patch('widget_runtime.create_instance_mutex', side_effect=lambda _: create_instance_mutex(unique)):
                dock = DockWindow(config)
                try:
                    self.assertIsNone(dock.media_capsule)
                    runtime = WidgetRuntime(dock.root, config)
                    dock.on_before_close = runtime.close
                    self.assertIs(runtime.root, dock.root)
                    self.assertTrue(runtime.manager.widgets['todo_list'].window.winfo_exists())
                    config.set('general', 'media_capsule_enabled', True)
                    dock.update_geometry()
                    self.assertTrue(dock.media_capsule.enabled)
                    config.set('general', 'media_capsule_enabled', False)
                    dock.update_geometry()
                    self.assertFalse(dock.media_capsule.enabled)
                    handle = dock.hwnd
                    dock.close()
                    self.assertFalse(runtime.active)
                    self.assertNotIn(handle, window_utils._surface_cache)
                finally:
                    if not dock.user_wants_exit:
                        dock.close()


if __name__ == '__main__':
    unittest.main(verbosity=2)
