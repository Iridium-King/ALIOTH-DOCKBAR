import json
import os
from pathlib import Path
import sys
import tempfile
import time
import tkinter as tk
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from app_paths import APP_VERSION
from config import ConfigManager
from desktop_widgets import DesktopWidgetManager
from group_flyout import GroupFlyout
from settings_window import SettingsWindow
from window_utils import _surface_cache, fit_window_to_screen, get_screen_metrics


class WindowTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(dir=Path(__file__).parent)
        self.addCleanup(self.temp.cleanup)
        self.manager = ConfigManager(os.path.join(self.temp.name, 'config.json'))
        self.root = tk.Tk()
        self.root.withdraw()
        self.errors = []
        self.root.report_callback_exception = lambda *args: self.errors.append(args)
        self.addCleanup(self.root.destroy)

    def pump(self, duration=.22):
        end = time.monotonic() + duration
        while time.monotonic() < end:
            self.root.update()
            time.sleep(.01)
        self.assertFalse(self.errors, self.errors)

    def test_folder_open_and_close_releases_surface(self):
        folder = GroupFlyout(self.root, {'id': 'test', 'name': 'Test', 'items': []}, (10, 10, 60, 60))
        self.pump()
        handle = folder.top_hwnd
        self.assertTrue(folder.window.winfo_exists())
        folder.close()
        folder.close()
        self.pump()
        self.assertIsNone(folder.window)
        self.assertNotIn(handle, _surface_cache)

    def test_folder_icon_size_and_large_label_font_resize_flyout(self):
        self.manager.set('appearance', 'folder_icon_size', 84)
        self.manager.set('appearance', 'folder_label_font_size', 24)
        folder = GroupFlyout(
            self.root,
            {'id': 'grp', 'name': 'Apps', 'items': [{'id': 'c1', 'name': 'Documento Muy Largo', 'target': ''}]},
            (10, 10, 60, 60),
            config_mgr=self.manager,
        )
        self.addCleanup(folder.close)
        self.pump()
        self.assertEqual(folder._icon_sizes()[0], 84)
        self.assertEqual(folder._label_style()[2], 24)
        self.assertGreaterEqual(folder.cell_w, 84 + 48)
        self.assertGreaterEqual(folder.cell_h, 11 + 84 + 18)
        self.manager.set('appearance', 'folder_icon_size', 40)
        folder.refresh_style()
        self.pump()
        self.assertEqual(folder._icon_sizes()[0], 40)

    def test_widget_minimize_restore_and_close(self):
        widgets = DesktopWidgetManager(self.root, self.manager)
        self.addCleanup(widgets.close)
        self.pump()
        widget = widgets.widgets['todo_list']
        widget.show()
        self.pump()
        widget._toggle_minimized()
        self.pump(.4)
        self.assertTrue(widget.get_cfg('minimized'))
        widget._toggle_minimized()
        self.pump(.4)
        self.assertFalse(widget.get_cfg('minimized'))
        widget.hide()
        self.pump()
        self.assertIsNone(widget.window)
        widgets.close()
        self.assertFalse(self.errors)

    def test_settings_open_maximize_minimize_restore_close(self):
        panel = SettingsWindow(self.manager)
        self.pump()
        panel.root.state('zoomed')
        self.pump()
        self.assertEqual(panel.root.state(), 'zoomed')
        panel.root.iconify()
        self.pump()
        self.assertEqual(panel.root.state(), 'iconic')
        panel.root.deiconify()
        panel.root.state('normal')
        self.pump()
        self.assertTrue(panel.root.winfo_exists())
        panel._save_and_close()
        self.pump()
        self.assertFalse(panel.root.winfo_exists())

    def test_widget_hide_can_be_interrupted_by_show(self):
        widgets = DesktopWidgetManager(self.root, self.manager)
        self.addCleanup(widgets.close)
        widget = widgets.widgets['todo_list']
        widget.show()
        self.pump()
        widget.hide()
        self.pump(.04)
        widget.show()
        self.pump()
        self.assertTrue(widget.window.winfo_exists())
        self.assertFalse(widget._hiding)

    def test_unrelated_settings_do_not_redraw_todo(self):
        widgets = DesktopWidgetManager(self.root, self.manager)
        self.addCleanup(widgets.close)
        todo = widgets.widgets['todo_list']
        todo.show()
        self.pump()
        with patch.object(todo, '_redraw_now', wraps=todo._redraw_now) as redraw:
            self.manager.set_widget('clock', 'font_size', 20)
            widgets.live_update()
            self.assertEqual(redraw.call_count, 0)

    def test_fit_window_to_screen_clamps_to_work_area(self):
        small = {'work_w': 1024, 'work_h': 600, 'dpi_scale': 1.0}
        w, h = fit_window_to_screen(1200, 900, metrics=small, min_w=320, min_h=240)
        self.assertLessEqual(w, int(1024 * 0.92))
        self.assertLessEqual(h, int(600 * 0.88))
        hidpi = {'work_w': 2736, 'work_h': 1744, 'dpi_scale': 2.0}
        w2, h2 = fit_window_to_screen(1160, 1060, metrics=hidpi, min_w=800, min_h=680)
        self.assertEqual((w2, h2), (1160, 1060))
        live = get_screen_metrics(self.root)
        self.assertGreater(live['screen_w'], 0)
        self.assertGreater(live['screen_h'], 0)
        self.assertGreaterEqual(live['dpi_scale'], 1.0)
        self.assertEqual(APP_VERSION, '2.1.0')

    def test_todo_task_and_notebooks_modals_fit_and_resize(self):
        widgets = DesktopWidgetManager(self.root, self.manager)
        self.addCleanup(widgets.close)
        todo = widgets.widgets['todo_list']
        todo.show()
        self.pump()

        # 1) New task modal fits all options & footer inside monitor bounds
        todo._open_new_task_modal()
        self.pump()
        modal = todo._active_modal
        self.assertIsNotNone(modal)
        self.assertTrue(modal.winfo_exists())
        m = get_screen_metrics(modal)
        mw, mh = modal.winfo_width(), modal.winfo_height()
        self.assertLessEqual(mw, m['work_w'])
        self.assertLessEqual(mh, m['work_h'])

        outer = modal.winfo_children()[0]
        foot = outer.winfo_children()[1]
        self.assertLessEqual(foot.winfo_y() + foot.winfo_height(), mh + 2)
        self.assertGreater(foot.winfo_height(), 20)

        # Simulate grip drag resize from bottom-right corner and verify persistence
        grip = foot.winfo_children()[0]
        sx = grip.winfo_rootx() + 4
        sy = grip.winfo_rooty() + 4
        grip.event_generate('<ButtonPress-1>', rootx=sx, rooty=sy)
        grip.event_generate('<B1-Motion>', rootx=sx + 70, rooty=sy + 60)
        grip.event_generate('<ButtonRelease-1>', rootx=sx + 70, rooty=sy + 60)
        self.pump()
        self.assertGreater(modal.winfo_width(), mw)
        self.assertGreater(modal.winfo_height(), mh)
        self.assertEqual(todo.get_cfg('task_modal_w'), modal.winfo_width())
        self.assertEqual(todo.get_cfg('task_modal_h'), modal.winfo_height())

        # 2) Notebooks modal fits and resizes cleanly too
        todo._open_notebooks_modal()
        self.pump()
        nb_modal = todo._active_modal
        self.assertIsNotNone(nb_modal)
        self.assertTrue(nb_modal.winfo_exists())
        nb_w, nb_h = nb_modal.winfo_width(), nb_modal.winfo_height()
        nb_outer = nb_modal.winfo_children()[0]
        nb_foot = nb_outer.winfo_children()[1]
        self.assertLessEqual(nb_foot.winfo_y() + nb_foot.winfo_height(), nb_h + 2)
        nb_grip = nb_foot.winfo_children()[0]
        nx = nb_grip.winfo_rootx() + 4
        ny = nb_grip.winfo_rooty() + 4
        nb_grip.event_generate('<ButtonPress-1>', rootx=nx, rooty=ny)
        nb_grip.event_generate('<B1-Motion>', rootx=nx + 60, rooty=ny + 50)
        nb_grip.event_generate('<ButtonRelease-1>', rootx=nx + 60, rooty=ny + 50)
        self.pump()
        self.assertGreater(nb_modal.winfo_width(), nb_w)
        self.assertGreater(nb_modal.winfo_height(), nb_h)

        todo._close_modal()
        self.pump(.3)


if __name__ == '__main__':
    unittest.main(verbosity=2)
