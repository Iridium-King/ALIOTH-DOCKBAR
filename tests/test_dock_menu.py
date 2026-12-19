import sys
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock, patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from config import ConfigManager, DEFAULT_CONFIG
from dock_window import DockMenu, DockWindow
from desktop_widgets import (BatteryWidget, ClockWidget, DesktopMiniDockWidget, PwaWidget,
                             QuickAccessWidget, SysMonitorWidget, TodoListWidget)
from notes_widget import NotesWidget
from side_panels import PANEL_WIDGET_IDS
from time_widgets import StopwatchWidget, WorldClockWidget
from weather_widget import WeatherWidget


class DockMenuTests(unittest.TestCase):
    def menu(self, kind, theme="black"):
        dock = DockWindow.__new__(DockWindow)
        dock.root = Mock()
        dock._close_html_panels = dock._cancel_hover_preview_timer = Mock()
        dock._close_active_preview = dock._refresh_open_windows_now = Mock()
        dock._pick_custom_icon, dock._rename_item, dock._remove_item = Mock(), Mock(), Mock()
        dock._activate_window, dock._pin_running_app, dock._close_running_window = Mock(), Mock(), Mock()
        dock._clock_icon_cache = dock._bat_icon_cache = None
        dock.icon_cache = {}
        dock.item_rects = [(0, 0, 40, 40)]
        dock.items = [dict(id="a", type=kind, name="Ejemplo " * 12, hwnd=15)] if kind else []
        dock.pinned_items = dock.items
        dock.config_mgr = ConfigManager.__new__(ConfigManager)
        dock.config_mgr.data = {"appearance": {"dock_menu_theme": theme}}
        dock.running_windows = [{"hwnd": 15}]
        with patch.object(DockMenu, "show", autospec=True) as show:
            dock._on_right_click(SimpleNamespace(x=20, y=10, x_root=200, y_root=100))
        return dock, show.call_args.args[0]

    def test_pinned_buttons_are_first_and_dispatch_only_the_clicked_action(self):
        for kind in ("app", "group", "action"):
            dock, menu = self.menu(kind)
            rows, _, _ = menu._build_layout()
            buttons = [(a, b, r) for a, b, r in rows if "bounds" in r]
            self.assertEqual([r["label"] for _, _, r in buttons], ["Cambiar icono", "Renombrar", "Quitar del Dock"])
            self.assertEqual(rows[2:5], buttons)
            self.assertLess(next(i for i, (_, _, r) in enumerate(rows) if r.get("icon") == "size"),
                            next(i for i, (_, _, r) in enumerate(rows) if r.get("label") == "Dockbar"))
            for (a, b, row), callback in zip(buttons, (dock._pick_custom_icon, dock._rename_item, dock._remove_item)):
                left, right = row["bounds"]
                menu._on_click(SimpleNamespace(x=right, y=(a + b) // 2))
                callback.assert_not_called()
                menu._on_click(SimpleNamespace(x=(left + right) // 2, y=(a + b) // 2))
                callback.assert_called_once_with(dock.items[0])

    def test_running_windows_only_offer_valid_buttons(self):
        dock, menu = self.menu("running_win")
        buttons = [r for _, _, r in menu._build_layout()[0] if "bounds" in r]
        self.assertEqual([r["label"] for r in buttons], ["Mostrar", "Anclar", "Cerrar"])
        for row in buttons:
            row["command"]()
        dock._activate_window.assert_called_once_with(15, item_id="a")
        dock._pin_running_app.assert_called_once_with(dock.items[0])
        dock._close_running_window.assert_called_once_with(15)
        dock._remove_item.assert_not_called()

    def test_blank_dock_and_flyouts_use_the_selected_theme(self):
        for theme in ("black", "porcelain"):
            dock, menu = self.menu(None, theme)
            self.assertEqual(menu.items[0]["label"], "Dockbar")
            icons = next(it for it in menu.items if it.get("icon") == "icons")
            menu.menu_window = Mock()
            work = dict(work_left=0, work_right=1920, work_top=0, work_bottom=1080)
            with patch("custom_menu.get_screen_metrics", return_value=work), patch.object(DockMenu, "show"), \
                    patch.object(menu, "_render"):
                menu._open_submenu_for(icons, 0)
            sub = menu._active_submenu
            self.assertEqual(sub.light, theme == "porcelain")
            self.assertEqual([i["command"] for i in sub.items], [dock._toggle_standardize_all_icons, dock._toggle_lock])
            self.assertEqual(sub.render_to_pil().getpixel((10, 25))[:3], menu.render_to_pil().getpixel((10, 25))[:3])

    def test_compact_layout_fits_and_buttons_remain_distinct(self):
        for kind in ("app", "group", "action", "running_win", "clock", "battery", "separator", None):
            _, menu = self.menu(kind)
            for scale in (1, 1.25, 1.5, 2):
                menu.scale = scale
                height = menu._build_layout()[2]
                rows, _, height = menu._build_layout(min(1, 680 / height))
                self.assertLessEqual(height, 681)
                for index, (a, b, row) in enumerate(rows):
                    if "bounds" in row:
                        x = sum(row["bounds"]) // 2
                        self.assertEqual(menu._row_index_at((a + b) // 2, x), index)
                if scale == 2:
                    self.assertEqual(menu.render_to_pil().size, (menu.width, height))

    def test_default_and_settings_patch_preserve_other_options(self):
        self.assertEqual(DEFAULT_CONFIG["appearance"]["dock_menu_theme"], "black")
        config = ConfigManager.__new__(ConfigManager)
        config.load = Mock(return_value={"appearance": {"base_icon_size": 56}})
        config.save = Mock()
        with patch("config._ConfigFileMutex"):
            config.apply_settings({"appearance": {"dock_menu_theme": "porcelain"}})
            config.save.assert_called_once_with({"appearance": {"base_icon_size": 56, "dock_menu_theme": "porcelain"}})
            with self.assertRaises(ValueError):
                config.apply_settings({"appearance": {"dock_menu_theme": "unknown"}})
            self.assertEqual(config.save.call_count, 1)


class WidgetMenuTests(unittest.TestCase):
    def setUp(self):
        self.config = ConfigManager.__new__(ConfigManager)
        self.config.config_path = "test.json"
        self.config.data = {"appearance": {}, "widgets": {"notes":{"notes":[{"id":"note"}]}}}
        self.config.set_widget = Mock()
        self.show = self.enterContext(patch.object(DockMenu, "show", autospec=True))
        self.event = SimpleNamespace(x=15, y=10, x_root=50, y_root=60)

    def test_desktop_and_both_panels_follow_current_dock_theme(self):
        self.enterContext(patch("app_search.get_installed_pwas", return_value=[]))
        self.enterContext(patch("weather_widget.WeatherClient"))
        widgets = [cls(Mock(), self.config, Mock()) for cls in (
            ClockWidget, StopwatchWidget, WorldClockWidget, WeatherWidget, TodoListWidget,
            NotesWidget, BatteryWidget, SysMonitorWidget, QuickAccessWidget, PwaWidget, DesktopMiniDockWidget)]
        self.assertEqual({w.widget_id for w in widgets}, set(PANEL_WIDGET_IDS))
        for widget in widgets:
            widget.window = Mock()
            widget._on_remove_from_panel = Mock()
            for side in (None, "left", "right"):
                widget._panel_side = side
                for theme in ("black", "porcelain"):
                    with self.subTest(widget=widget.widget_id, side=side, theme=theme):
                        self.config.data["appearance"]["dock_menu_theme"] = theme
                        self.show.reset_mock()
                        widget._on_context_menu(self.event)
                        self.show.assert_called_once()
                        menu = self.show.call_args.args[0]
                        self.assertEqual(menu.light, theme == "porcelain")
                        menu.scale = 1
                        preview = menu.render_to_pil()
                        self.assertEqual(preview.width, 324)
                        self.assertEqual(preview.getpixel((0, 0))[3], 0)
                        self.assertEqual(preview.getpixel((10, 25))[0], 248 if menu.light else 24)
                        if side:
                            command = next(i for i in menu.items if i.get("icon") == "panel")
                            command["command"]()
                            widget.on_open_settings.assert_called_with(section="side-panel-"+side)

    def test_stopwatch_gear_and_nested_note_colors(self):
        self.config.data["appearance"]["dock_menu_theme"] = "porcelain"
        timer = StopwatchWidget(Mock(), self.config)
        timer.window = Mock()
        timer._settings_menu()
        menu = self.show.call_args.args[0]
        self.assertTrue(menu.light)
        self.assertEqual([i["icon"] for i in menu.items[:2]], ["alarm", "timer"])
        notes = NotesWidget(Mock(), self.config)
        notes._note_menu("note", self.event)
        menu = self.show.call_args.args[0]
        work = dict(work_left=0, work_right=1920, work_top=0, work_bottom=1080)
        for label in ("Lápiz", "Color del lápiz"):
            section = next(i for i in menu.items if i.get("label") == label)
            menu.menu_window = Mock()
            with patch("custom_menu.get_screen_metrics", return_value=work), patch.object(menu, "_render"):
                menu._open_submenu_for(section, 0)
            menu = menu._active_submenu
            self.assertTrue(menu.light)
        menu.scale = 1
        menu._build_layout()
        self.assertIn((15, 23, 42, 255), menu.render_to_pil().getdata())
        self.assertTrue(callable(menu.items[0]["command"]))
