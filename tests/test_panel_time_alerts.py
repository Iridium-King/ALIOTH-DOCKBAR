import copy
from datetime import datetime
from types import SimpleNamespace
from unittest import TestCase
from unittest.mock import Mock, patch

from config import ConfigManager, DEFAULT_CONFIG
from desktop_widgets import BaseDesktopWidget, DesktopWidgetManager, _PANEL_GEAR_WIDGETS
from side_panels import PANEL_WIDGET_IDS
from time_alerts import TimeAlerts, Popup, WindowsNotice, hms, next_alarm, popup_position, position
from time_widgets import StopwatchWidget


class MemoryConfig:
    def __init__(self):
        self.data = {"side_panels": {"left": {"panel_style": "oled", "panel_color": "#111122",
                                             "panel_opacity": .54}, "right": {}}, "widgets": {}}

    def get_widget(self, name, key, default=None):
        return self.data["widgets"].get(name, {}).get(key, default)

    def set_widget(self, name, key, value):
        self.data["widgets"].setdefault(name, {})[key] = copy.deepcopy(value)


class TimerTests(TestCase):
    def setUp(self):
        self.clock = self.enterContext(patch("time_alerts.time"))
        self.clock.time.return_value = datetime(2026, 1, 4, 23, 59, 50).timestamp()
        self.clock.monotonic.return_value = 200
        self.root = Mock()
        self.config = MemoryConfig()
        self.owner = StopwatchWidget(self.root, self.config)
        self.alerts = self.owner.alerts
        self.notify = self.enterContext(patch.object(self.alerts, "_notify"))
        self.options = dict(place="center", sound="silent", intrusive=False, snooze=7)

    def advance(self, seconds):
        self.clock.time.return_value += seconds
        self.clock.monotonic.return_value += seconds
        self.alerts._tick()

    def test_next_day_and_invalid_duration(self):
        now = self.clock.time()
        self.assertEqual(next_alarm(0, now), now + 10)
        self.assertEqual(next_alarm(86390, now), now + 86400)
        self.assertEqual(hms(.25), "00:00:01")
        for kind, duration in (("alarm", 86400), ("countdown", 0), ("countdown", 360000)):
            with self.assertRaises(ValueError):
                self.alerts.start(kind, duration, self.options)

    def test_simultaneous_expiry_sleep_snooze_and_dismiss(self):
        self.alerts.start("alarm", 0, self.options)
        self.alerts.start("countdown", 10, self.options)
        self.owner.set_panel_sleeping(True)
        self.assertIsNotNone(self.alerts.job)
        self.advance(10)
        self.assertEqual([c.args[0] for c in self.notify.call_args_list], ["alarm", "countdown"])
        self.assertIsNone(self.alerts.job)
        self.alerts.dismiss("alarm", 0)
        self.alerts.dismiss("alarm", 61)
        self.assertIsNone(self.alerts.job)
        for minutes in (1, 7, 60):
            self.alerts.dismiss("alarm", minutes)
            self.advance(minutes*60-1)
            self.assertEqual(self.alerts.remaining("alarm"), 1)
            self.advance(1)
            self.assertIn("finished", self.alerts.items["alarm"])
        self.alerts.dismiss("alarm")
        self.advance(8000)
        self.assertEqual(self.notify.call_count, 5)
        self.assertFalse(self.alerts.status("alarm"))

    def test_weekdays_today_next_week_and_no_selection(self):
        monday = datetime(2026, 1, 5, 8).timestamp()
        self.assertEqual(next_alarm(9*3600, monday, [0, 4]), monday+3600)
        self.assertEqual(next_alarm(8*3600, monday, [0]), monday+7*86400)
        self.assertEqual(next_alarm(8*3600, monday, [0, 4]), monday+4*86400)
        self.assertEqual(next_alarm(8*3600, monday, []), monday+86400)

    def test_repeat_survives_snooze_rename_dismiss_and_unanswered_notice(self):
        a = self.alerts
        a.start("alarm", 0, dict(self.options, days=[0, 2], name="Reunión"))
        self.advance(10)
        first = self.clock.time()
        self.assertEqual(a.items["alarm"]["at"], first+2*86400)
        a.dismiss("alarm", 7)
        a.save_alarm("alarm", 0, dict(a.options("alarm"), name="Equipo"), True)
        self.assertEqual(a.remaining("alarm"), 420)
        self.advance(420)
        a.dismiss("alarm")
        self.assertNotIn("finished", a.items["alarm"])
        self.assertEqual(a.items["alarm"]["seconds"], 0)
        self.assertEqual(a.items["alarm"]["at"], first+2*86400)
        self.advance(2*86400-420)
        self.advance(5*86400)
        self.assertEqual(self.notify.call_count, 4)
        self.assertEqual(a.items["alarm"]["at"], first+9*86400)
        self.assertEqual(a.items["alarm"]["name"], "Equipo")

    def test_independent_alarms_restore_legacy_toggle_reschedule_and_delete(self):
        a = self.alerts
        a.start("alarm", 0, self.options)
        key = a.new_alarm_key()
        a.start(key, 0, dict(self.options, name="Salida", days=[0]))
        self.advance(10)
        self.assertEqual([c.args[0] for c in self.notify.call_args_list], ["alarm", key])
        a.dismiss("alarm", 7)
        a.dismiss(key)
        self.owner._act("alarm")
        self.owner._act("switch:"+key)
        self.assertNotIn("at", a.items[key])
        self.assertEqual(a.remaining("alarm"), 420)
        a.close()
        restored = TimeAlerts(self.owner)
        self.assertEqual(restored.alarm_keys(), ["alarm", key])
        self.assertEqual(restored.remaining("alarm"), 420)
        self.assertEqual(restored.items[key]["name"], "Salida")
        self.assertNotIn("at", restored.items[key])
        restored.toggle_alarm(key)
        self.assertEqual(restored.remaining(key), 7*86400)
        restored.save_alarm(key, 0, dict(restored.options(key), days=[1]), True)
        self.assertEqual(restored.remaining(key), 86400)
        restored.remove_alarm("alarm")
        self.assertEqual(restored.alarm_keys(), [key])
        self.assertIsNotNone(restored.job)
        self.assertEqual(TimeAlerts(self.owner).remaining(key), 86400)
        self.assertNotEqual(restored.new_alarm_key(), key)
        restored.remove_alarm(key)
        self.assertIsNone(restored.job)

    def test_alarm_list_pages_and_hit_areas(self):
        widget = self.owner
        widget._act("alarm")
        for i in range(5):
            self.alerts.start(self.alerts.new_alarm_key(), 60*i, dict(self.options, name="N"*40))
        widget.window = widget.canvas = True
        widget._render_to_canvas = Mock()
        widget._set_window_size_live = Mock()
        widget._panel_side = "left"
        for width, scale in [(188, 1), (320, 1), (430, 2)]:
            widget.dpi_scale, widget._panel_target_w = scale, width
            widget.win_w, widget.win_h = widget._compute_full_dims()
            widget._act("next")
            self.assertIn("edit:alarm:5", {action for _, action in widget._zones})
            widget._act("previous")
            zones = {action:rect for rect, action in widget._zones}
            self.assertTrue({"add", "previous", "next", "edit:alarm", "switch:alarm:4", "delete:alarm:4"} <= zones.keys())
            self.assertLess(zones["switch:alarm:4"][2], zones["delete:alarm:4"][0])
            for action, (x, y, right, bottom) in zones.items():
                self.assertEqual(widget._hit((x+right)/2, (y+bottom)/2), action)
                self.assertTrue(0 <= x < right <= width and 0 <= y < bottom <= widget.win_h)
        with patch.object(self.alerts, "edit") as edit:
            widget._act("edit:alarm:3")
            edit.assert_called_with("alarm:3")
            widget._act("add")
            edit.assert_called_with("alarm:6")
        self.advance(70)
        zones = {action:rect for rect, action in widget._zones}
        self.assertLess(zones["delete:alarm:2"][3], zones["snooze:alarm:2"][1])
        widget._act("snooze:alarm:2")
        self.assertEqual(self.alerts.remaining("alarm:2"), 420)
        self.assertIn("finished", self.alerts.items["alarm"])

    def test_delete_button_confirms_only_selected_alarm_and_refreshes_list(self):
        w, a = self.owner, self.alerts
        w._act("alarm")
        a.start("alarm", 0, self.options)
        a.save_alarm("alarm:2", 52260, dict(a.options("alarm:2"), name="Salida"), False)
        w.window = w.canvas = True
        w._panel_side, w._panel_target_w = "left", 320
        w._render_to_canvas, w._set_window_size_live = Mock(), Mock()
        w.win_w, w.win_h = w._compute_full_dims()
        w._render()

        def click_delete(key):
            x, y, right, bottom = next(r for r, action in w._zones if action == "delete:"+key)
            w._click(SimpleNamespace(x=(x+right)//2, y=(y+bottom)//2))

        with patch("time_widgets.messagebox.askyesno", side_effect=[False, True, True]) as confirm:
            click_delete("alarm:2")
            self.assertIn("Salida · 14:31:00", confirm.call_args.args[1])
            self.assertEqual(a.alarm_keys(), ["alarm", "alarm:2"])
            self.assertNotIn("at", a.items["alarm:2"])
            self.assertFalse(w._confirming_alarm)
            click_delete("alarm:2")
            self.assertEqual(TimeAlerts(w).alarm_keys(), ["alarm"])
            self.assertIn("at", a.items["alarm"])
            self.assertNotIn("delete:alarm:2", {action for _, action in w._zones})
            click_delete("alarm")
            self.assertEqual(a.alarm_keys(), [])
            self.assertIsNone(a.job)
            self.assertIn("edit", {action for _, action in w._zones})

    def test_simultaneous_popups_use_names_and_nonoverlapping_positions(self):
        a = self.alerts
        a.start("alarm:2", 0, dict(self.options, name="Junta"))
        self.advance(10)
        with patch("time_alerts.Popup") as popup:
            TimeAlerts._notify(a, "alarm:2")
            self.assertEqual(popup.call_args.args[2], "Junta")
        metrics = dict(work_left=-1400, work_top=10, work_w=1400, work_h=720, dpi_scale=1)
        for place in ["center", "bottom_right", "top_left"]:
            occupied = []
            for _ in range(6):
                x, y = popup_position(metrics, 320, 160, place, occupied)
                self.assertTrue(-1400 <= x <= -320 and 10 <= y <= 570)
                self.assertFalse(any(abs(ox-x) < 320 and abs(oy-y) < 160 for ox, oy, _, _ in occupied))
                occupied.append((x, y, 320, 160))

    def test_countdown_pauses_keeps_precision_and_restores(self):
        self.alerts.start("countdown", 75, self.options)
        self.advance(3.25)
        self.alerts.pause_resume()
        self.advance(100)
        self.assertAlmostEqual(self.alerts.remaining("countdown"), 71.75)
        self.alerts.pause_resume()
        self.advance(10)
        self.alerts.close()
        restored = TimeAlerts(self.owner)
        self.assertEqual(restored.status("countdown"), "00:01:02")
        self.clock.time.return_value += 900
        self.assertAlmostEqual(restored.remaining("countdown"), 61.75)
        restored.dismiss("countdown")
        self.assertIsNone(restored.job)

    def test_pending_alarm_restores_before_panel_opens(self):
        self.alerts.start("alarm", 1, self.options)
        manager = DesktopWidgetManager.__new__(DesktopWidgetManager)
        manager.config_mgr = self.config
        manager.side_panels = Mock()
        manager.side_panels.get_assigned_side.return_value = "left"
        manager.widgets = Mock()
        manager.widgets.is_instantiated.return_value = False
        manager.widgets.__getitem__ = Mock(return_value=self.owner)
        manager._restore_panel_alerts()
        manager.widgets.__getitem__.assert_called_once_with("stopwatch")
        self.assertIsNone(self.owner.window)
        self.alerts.close()
        self.assertIsNone(self.alerts.job)

    def test_alarm_and_countdown_do_not_reset_stopwatch(self):
        self.owner.timer.toggle()
        self.owner.timer.lap()
        self.alerts.start("countdown", 3, self.options)
        self.alerts.start("alarm", 0, self.options)
        self.advance(3)
        self.notify.assert_called_once_with("countdown")
        self.alerts.dismiss("alarm")
        self.advance(60)
        self.notify.assert_called_once_with("countdown")
        self.assertTrue(self.owner.timer.running)
        self.assertEqual(len(self.owner.timer.laps), 1)

    def test_stopwatch_hit_areas_fit_narrow_panels(self):
        widget = self.owner
        widget.window = widget.canvas = True
        widget._panel_side = "left"
        widget._render_to_canvas = Mock()
        for width, scale in [(188, 1), (320, 1), (430, 2)]:
            widget.dpi_scale = scale
            widget._panel_target_w = width
            widget._set_window_size_live = Mock()
            for name, actions in (("stopwatch", {"reset","toggle"}), ("alarm", {"edit"}),
                                  ("countdown", {"start","edit"})):
                widget.view = name
                widget.win_w, widget.win_h = widget._compute_full_dims()
                widget._render()
                zones = {key: rect for rect, key in widget._zones}
                self.assertEqual(set(zones), {"stopwatch","alarm","countdown","settings"} | actions)
                self.assertLess(zones["stopwatch"][2], zones["alarm"][0])
                self.assertLess(zones["alarm"][2], zones["countdown"][0])
                for key, (x, y, right, bottom) in zones.items():
                    self.assertEqual(widget._hit((x+right)/2, (y+bottom)/2), key)
                    self.assertLessEqual(right, width)
                    self.assertLessEqual(bottom, widget.win_h)

    def test_tabs_keep_time_and_laps_without_opening_an_editor(self):
        widget = self.owner
        widget.timer.clock = self.clock.monotonic
        widget.window = widget.canvas = True
        widget._render = Mock()
        widget._panel_side = "left"
        widget._act("toggle")
        self.assertIsNotNone(widget.update_job)
        self.advance(4)
        widget._act("lap")
        with patch.object(self.alerts, "edit") as edit:
            widget._act("countdown")
            self.assertIsNone(widget.update_job)
            widget._act("start")
            self.advance(20)
            widget._act("pause")
            self.assertEqual(self.alerts.remaining("countdown"),280)
            widget._act("alarm")
            self.advance(30)
            widget._act("countdown")
            self.assertEqual(widget._view_content()[0], "00:04:40")
            widget._act("pause")
            widget._act("stopwatch")
            self.assertIsNotNone(widget.update_job)
            self.advance(4)
            self.assertEqual(widget.timer.elapsed(),58)
            self.assertEqual(widget.timer.laps,[4])
            self.assertEqual(self.alerts.remaining("countdown"),276)
            edit.assert_not_called()

    def test_alarm_tab_snoozes_cancels_and_reactivates(self):
        self.owner._act("alarm")
        self.alerts.start("alarm", 0, self.options)
        self.advance(10)
        self.assertIn("snooze", dict(self.owner._view_content()[2]).values())
        self.owner._act("snooze")
        self.assertEqual(self.alerts.remaining("alarm"), 420)
        self.owner._act("dismiss")
        self.assertNotIn("at", self.alerts.items["alarm"])
        self.owner._act("start")
        self.assertEqual(self.alerts.remaining("alarm"), 86400)
        self.assertEqual(self.alerts.items["alarm"]["snooze"], 7)

    def test_corners_on_secondary_monitor(self):
        metrics = dict(work_left=-1920, work_top=-40, work_w=1920, work_h=1040, dpi_scale=1)
        for place, expected in {"center": (-1120, 400), "top_left": (-1904, -24),
                                "bottom_right": (-336, 824), "top_right": (-336, -24),
                                "bottom_left": (-1904, 824)}.items():
            self.assertEqual(position(metrics, 320, 160, place), expected)

    def test_native_route_uses_no_app_popup(self):
        self.alerts.start("alarm", 0, {**self.options, "place":"windows"})
        self.advance(10)
        with patch("time_alerts.WindowsNotice") as native, patch("time_alerts.Popup") as popup, \
                patch("time_alerts.play_sound"):
            TimeAlerts._notify(self.alerts, "alarm")
            native.assert_called_once()
            self.assertIn("aplazar 7 min", native.call_args.args[-1])
            popup.assert_not_called()

    def test_editor_blocks_invalid_input_and_saves_each_notification_mode(self):
        fields, menus, actions = [], [], {}
        def variable(_, value):
            entry = SimpleNamespace(value=value, trace_add=Mock())
            entry.set = lambda v: setattr(entry, "value", v)
            entry.get = lambda: entry.value
            fields.append(entry)
            return entry
        def combo(_, values, **kwargs):
            menu = Mock()
            def current(index=None):
                if index is not None:
                    menu.index = index
                return menu.index
            menu.current = current
            menu.get = lambda: values[menu.index]
            menus.append(menu)
            return menu
        metrics = dict(work_left=0, work_top=0, work_w=1600, work_h=900, dpi_scale=1)
        with patch("time_alerts.tk") as tk, patch("time_alerts.ttk.Combobox", side_effect=combo), \
                patch("time_alerts._apply_win11_rounded_modal"), patch("time_alerts.get_screen_metrics",return_value=metrics), \
                patch("time_alerts.play_sound") as play:
            tk.StringVar.side_effect = variable
            tk.BooleanVar.side_effect = variable
            tk.Button.side_effect = lambda _, text, command, **kw: actions.update({text:command}) or Mock()
            tk.Toplevel.return_value.winfo_reqwidth.return_value = 320
            tk.Toplevel.return_value.winfo_reqheight.return_value = 450
            self.owner._act("alarm")
            self.owner._act("edit")
            hour = tk.Spinbox.call_args_list[0].kwargs["textvariable"]
            hour.set("24")
            actions["Programar"]()
            self.assertNotIn("alarm", self.alerts.items)
            hour.set("00")
            fields[-1].set("61")
            actions["Programar"]()
            self.assertNotIn("alarm", self.alerts.items)
            fields[-1].set("12")
            tk.Entry.call_args.kwargs["textvariable"].set("  Reunión  ")
            actions["Lu"]()
            actions["Vi"]()
            actions["Do"]()
            actions["Do"]()
            menus[0].current(5)
            menus[1].current(2)
            actions["Probar"]()
            play.assert_called_once_with("SystemHand")
            actions["Programar"]()
            self.assertEqual(self.alerts.items["alarm"]["snooze"],12)
            self.assertEqual(self.alerts.items["alarm"]["place"],"windows")
            self.assertEqual(self.alerts.items["alarm"]["name"],"Reunión")
            self.assertEqual(self.alerts.items["alarm"]["days"],[0,4])
            self.owner._act("countdown")
            self.owner._act("edit")
            actions["Iniciar"]()
            self.assertEqual(self.alerts.items["countdown"]["place"],"bottom_right")
            self.assertEqual(self.alerts.remaining("countdown"),300)
            self.advance(10)
            self.owner._act("edit")
            actions["Guardar"]()
            self.assertEqual(self.alerts.remaining("countdown"),290)

    def test_native_click_snoozes_and_releases_callback(self):
        self.alerts.start("alarm", 0, {**self.options, "place":"windows"})
        self.advance(10)
        self.root.winfo_id.return_value = 42
        with patch("win32gui.Shell_NotifyIcon") as shell, patch("win32gui.LoadIcon", return_value=1), \
                patch("time_alerts.comctl32") as ctl, patch("time_alerts.SUBCLASSPROC", lambda f:f):
            native = WindowsNotice(self.alerts, "alarm", "Alarma", "Prueba")
            self.alerts.notices["alarm"] = native
            message = shell.call_args_list[0].args[1][3]
            native.proc(42, message, native.uid, 0x405, 0, 0)
            self.root.after_idle.call_args.args[0]()
            self.assertEqual(self.alerts.remaining("alarm"), 420)
            self.assertEqual(shell.call_count, 3)
            ctl.RemoveWindowSubclass.assert_called_once()

    def test_native_click_only_snoozes_the_selected_alarm(self):
        a = self.alerts
        for key in ["alarm", "alarm:2", "alarm:3"]:
            a.start(key, 0, dict(self.options, place="windows", name=key))
        self.advance(10)
        self.root.winfo_id.return_value = 42
        with patch("win32gui.Shell_NotifyIcon") as shell, patch("win32gui.LoadIcon", return_value=1), \
                patch("time_alerts.comctl32"), patch("time_alerts.SUBCLASSPROC", lambda f:f):
            for key in a.alarm_keys():
                TimeAlerts._notify(a, key)
            self.assertEqual(len({n.uid for n in a.notices.values()}), 3)
            native = a.notices["alarm:2"]
            message = shell.call_args_list[2].args[1][3]
            native.proc(42, message, native.uid, 0x405, 0, 0)
            self.root.after_idle.call_args.args[0]()
            self.assertEqual(a.remaining("alarm:2"), 420)
            self.assertEqual(set(a.notices), {"alarm", "alarm:3"})
            a.close()

    def test_alarm_editor_rounding_small_screen_and_individual_deletion(self):
        import tkinter as tk
        from tkinter import ttk

        def controls(parent):
            for w in parent.winfo_children():
                yield w
                yield from controls(w)

        root = tk.Tk()
        root.withdraw()
        self.addCleanup(root.destroy)
        self.alerts.root = root
        self.addCleanup(self.alerts.close)
        metrics = dict(work_left=0, work_top=0, work_w=1024, work_h=480, dpi_scale=1)
        with patch("time_alerts.get_screen_metrics", return_value=metrics), \
                patch("time_alerts._apply_win11_rounded_modal"), patch.object(tk.Toplevel,"deiconify"), \
                patch.object(tk.Toplevel,"lift"), patch.object(tk.Toplevel,"focus_force"), \
                patch("time_alerts.messagebox.askyesno", side_effect=[False,True]):
            self.alerts.start("alarm", 0, self.options)
            self.owner._act("alarm")
            self.owner._act("add")
            win = self.owner._active_modal
            self.assertFalse(win.winfo_ismapped())
            self.assertLessEqual(win.winfo_reqheight(), metrics["work_h"]-48)
            widgets = list(controls(win))
            self.assertTrue(any(isinstance(w, ttk.Scrollbar) for w in widgets))
            for w in widgets:
                if isinstance(w, (tk.Entry, tk.Spinbox, tk.Button, ttk.Combobox)):
                    self.assertIsInstance(w.master, tk.Canvas)
            next(w for w in widgets if type(w) is tk.Entry).insert(0, "Equipo")
            buttons = {w.cget("text"):w for w in widgets if type(w) is tk.Button}
            buttons["Mi"].invoke()
            buttons["Vi"].invoke()
            buttons["Programar"].invoke()
            self.assertEqual(self.alerts.items["alarm:2"]["name"], "Equipo")
            self.assertEqual(self.alerts.items["alarm:2"]["days"], [2, 4])
            self.owner._act("edit:alarm:2")
            widgets = list(controls(self.owner._active_modal))
            self.assertEqual(next(w for w in widgets if type(w) is tk.Entry).get(), "Equipo")
            delete = next(w for w in widgets if type(w) is tk.Button and w.cget("text") == "Eliminar")
            delete.invoke()
            self.assertEqual(len(self.alerts.alarm_keys()), 2)
            delete.invoke()
            self.assertEqual(self.alerts.alarm_keys(), ["alarm"])

    def test_popup_timeout_and_intrusive_repeat_are_separate(self):
        metrics = dict(work_left=0, work_top=0, work_w=1600, work_h=900, dpi_scale=1, work_bottom=900)
        with patch("time_alerts.tk") as tk, patch("time_alerts.set_tool_window") as tool, \
                patch("time_alerts._apply_win11_rounded_modal"), patch("time_alerts.get_screen_metrics", return_value=metrics):
            win = tk.Toplevel.return_value
            win.winfo_reqwidth.return_value = 300
            win.winfo_reqheight.return_value = 160
            for intrusive, ms in [(False,15000), (True,6000)]:
                self.alerts.items["alarm"] = {**self.options, "sound":"SystemHand", "intrusive":intrusive}
                popup = Popup(self.alerts, "alarm", "Alarma", "Prueba")
                self.assertEqual(tool.call_args.kwargs["no_activate"], not intrusive)
                self.assertEqual(self.root.after.call_args.args[0], ms)
                popup.close()
                self.root.after_cancel.assert_called_with(self.root.after.return_value)


class PanelAppearanceTests(TestCase):
    def test_global_batch_preserves_other_settings_and_unselected_customizations(self):
        cfg = ConfigManager.__new__(ConfigManager)
        data = copy.deepcopy(DEFAULT_CONFIG)
        data["widgets"]["clock"].update(bg_color="#506070", panel_appearance={"bg_color":"#111111"})
        data["widgets"]["notes"].update(panel_appearance={"opacity":.7})
        cfg.load = Mock(return_value=data)
        cfg.save = Mock()
        values = {"widget_style":"aurora", "widget_color":"#abcdef", "widget_opacity":.42}
        with patch("config._ConfigFileMutex"):
            cfg.apply_settings({"side_panels":{"left":values, "right":values},
                                "widgets":{"clock":{"panel_appearance":{}}}})
        cfg.save.assert_called_once()
        cfg.data = cfg.save.call_args.args[0]
        for wid in ("clock","notes"):
            widget = BaseDesktopWidget(None, cfg, wid)
            for side in ("left","right"):
                widget._panel_side = side
                self.assertEqual(widget.get_cfg("widget_style"), "aurora")
                self.assertEqual(widget.get_cfg("bg_color"), "#abcdef")
                self.assertEqual(widget.get_cfg("opacity"), .7 if wid == "notes" else .42)
                self.assertEqual(cfg.data["side_panels"][side]["panel_color"], data["side_panels"][side]["panel_color"])
        self.assertEqual(cfg.get_widget("clock","bg_color"), "#506070")

    def test_gear_links_to_widget_and_panel_separately(self):
        for wid in PANEL_WIDGET_IDS:
            opened = Mock()
            widget = BaseDesktopWidget(None, MemoryConfig(), wid, on_open_settings=opened)
            widget._panel_side = "right"
            menu = Mock()
            widget._append_common_menu_items(menu)
            commands = {call.args[0]:call.args[1] for call in menu.add_command.call_args_list}
            commands["Apariencia del panel..."]()
            opened.assert_called_with(section="side-panel-right")
            commands["Configurar este widget..."]()
            opened.assert_called_with(section=wid)
            self.assertIn("Usar apariencia global", commands)

    def test_each_card_keeps_desktop_and_panel_appearance_separate(self):
        config = MemoryConfig()
        for wid in PANEL_WIDGET_IDS:
            widget = BaseDesktopWidget(None, config, wid)
            widget.set_cfg("bg_color", "#345678")
            widget._panel_side = "left"
            self.assertEqual(widget.get_cfg("bg_color"), "#111122")
            widget.set_cfg("opacity", .21)
            widget.set_cfg("widget_style", "neon")
            self.assertEqual(widget.get_cfg("opacity"), .21)
            self.assertEqual(widget.get_cfg("widget_style"), "neon")
            self.assertEqual(config.data["side_panels"]["left"]["panel_opacity"], .54)
            widget._redraw_now = Mock()
            widget._inherit_panel_appearance()
            self.assertEqual(widget.get_cfg("opacity"), .54)
            widget._panel_side = None
            self.assertEqual(widget.get_cfg("bg_color"), "#345678")

    def test_gear_press_has_priority_over_underlying_widget(self):
        for wid in _PANEL_GEAR_WIDGETS:
            widget = BaseDesktopWidget(None, MemoryConfig(), wid)
            widget._panel_side = "left"
            widget._on_context_menu = Mock()
            widget._on_drag_start = Mock()
            x,y,x2,y2 = widget._panel_gear_rect(widget.win_w,widget.win_h)
            widget._on_primary_press(SimpleNamespace(x=(x+x2)/2, y=(y+y2)/2))
            widget._on_context_menu.assert_called_once()
            widget._on_drag_start.assert_not_called()
