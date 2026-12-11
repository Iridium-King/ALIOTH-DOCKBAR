import json
import os
from pathlib import Path
import sys
import tempfile
import time
import tkinter as tk
from types import SimpleNamespace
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

    @patch("group_flyout.user32.GetAsyncKeyState", return_value=0)
    def test_large_folder_scrolls_and_opens_the_item_in_the_visible_cell(self, _keys):
        self.manager.apply_settings({"appearance": {
            "folder_label_gap": 21, "folder_label_lines": 4,
            "folder_open_animation": "ninguno",
        }})
        items = [{"id": str(i), "name": f"Elemento {i}"} for i in range(90)]
        opened = []
        folder = GroupFlyout(
            self.root, {"id": "grp", "name": "Apps", "items": items},
            (10, 10, 60, 60), config_mgr=self.manager, on_launch=opened.append,
        )
        self.addCleanup(lambda: folder.close(animate=False))
        self.pump()
        self.assertGreater(folder.rows, folder.visible_rows)
        self.assertLessEqual(folder.win_h, folder.screen["work_h"])
        self.assertEqual(folder.window.winfo_height(), folder.win_h)
        folder._scroll_rows(folder.rows)
        self.assertEqual(folder.item_boxes[-1][4]["id"], items[-1]["id"])
        x1, y1, x2, y2, _ = folder.item_boxes[-1]
        click = SimpleNamespace(x=(x1 + x2) // 2, y=(y1 + y2) // 2)
        folder._on_press(click)
        folder._on_release(click)
        self.assertEqual(opened, [items[-1]])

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
        self.assertEqual(APP_VERSION, '2.6.1')

    def test_todo_inline_task_saves_and_notebooks_modal_fits_and_resizes(self):
        widgets = DesktopWidgetManager(self.root, self.manager)
        self.addCleanup(widgets.close)
        todo = widgets.widgets['todo_list']
        todo.show()
        self.pump()

        todo._open_new_task_modal()
        self.pump()
        self.assertIsNotNone(todo._inline_editor)
        task_id = todo._inline_task_id
        todo._inline_editor.replace_selection("Tarea de prueba")
        self.assertTrue(todo._finish_inline_task())
        self.assertIsNone(todo._inline_editor)
        stored = ConfigManager(self.manager.config_path).get_widget('todo_list', 'notebooks')
        task = next(task for nb in stored for task in nb['tasks'] if task['id'] == task_id)
        self.assertEqual(task['text'], "Tarea de prueba")

        todo._open_notebooks_modal()
        self.pump()
        nb_modal = todo._active_modal
        self.assertIsNotNone(nb_modal)
        self.assertTrue(nb_modal.winfo_exists())
        nb_w, nb_h = nb_modal.winfo_width(), nb_modal.winfo_height()
        metrics = get_screen_metrics(nb_modal)
        self.assertLessEqual(nb_w, metrics['work_w'])
        self.assertLessEqual(nb_h, metrics['work_h'])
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

    def test_todo_custom_tag_survives_reload_and_stays_assigned(self):
        widgets = DesktopWidgetManager(self.root, self.manager)
        self.addCleanup(widgets.close)
        todo = widgets.widgets['todo_list']
        todo.show()
        self.pump()
        todo._open_new_task_modal()
        task_id = todo._inline_task_id
        todo._inline_editor.replace_selection("Tarea con etiqueta")
        self.assertTrue(todo._finish_inline_task())

        todo._open_create_tag_modal(task_id)
        self.pump()
        body = todo._active_modal.winfo_children()[0]
        entry = next(child for child in body.winfo_children() if isinstance(child, tk.Entry))
        entry.insert(0, "Seguimiento")
        save = body.winfo_children()[-1].winfo_children()[0]
        save.event_generate("<ButtonRelease-1>", x=5, y=5)
        self.pump()
        self.assertIsNone(todo._active_modal)

        stored = ConfigManager(self.manager.config_path)
        tag, = stored.get_widget('todo_list', 'custom_tags')
        task = next(task for nb in stored.get_widget('todo_list', 'notebooks')
                    for task in nb['tasks'] if task['id'] == task_id)
        self.assertEqual(tag['name'], "Seguimiento")
        self.assertEqual(task['tag'], tag['id'])
        self.assertEqual(task['tag_color'], tag['color'])

    def test_folder_bg_opacity_controls_card_alpha_and_keeps_hit_test_floor(self):
        self.manager.set('appearance', 'folder_open_animation', 'ninguno')
        self.manager.set('appearance', 'folder_bg_opacity', 0.25)
        folder = GroupFlyout(
            self.root,
            {'id': 'grp_op', 'name': 'Apps', 'items': [{'id': 'c1', 'name': 'Uno', 'target': ''}]},
            (10, 10, 60, 60),
            config_mgr=self.manager,
        )
        self.addCleanup(lambda: folder.close(animate=False))
        self.pump()
        bg_low = folder._build_background()
        center_a_low = bg_low.getpixel((bg_low.width // 2, bg_low.height // 2))[3]
        self.assertGreaterEqual(center_a_low, 50)
        self.assertLessEqual(center_a_low, 80)

        self.manager.set('appearance', 'folder_bg_opacity', 0.0)
        folder.refresh_style()
        bg_zero = folder._build_background()
        center_a_zero = bg_zero.getpixel((bg_zero.width // 2, bg_zero.height // 2))[3]
        self.assertEqual(center_a_zero, 4)

        self.manager.set('appearance', 'folder_bg_opacity', 0.95)
        folder.refresh_style()
        bg_high = folder._build_background()
        center_a_high = bg_high.getpixel((bg_high.width // 2, bg_high.height // 2))[3]
        self.assertGreaterEqual(center_a_high, 235)

    @patch("group_flyout.user32.GetAsyncKeyState", return_value=0)
    def test_folder_open_animations_complete_and_release_buffers(self, _keys):
        for style in ('elevacion', 'despliegue', 'rebote_suave', 'zoom_suave', 'cascada', 'cortina', 'energia', 'pulso_borde', 'ninguno'):
            with self.subTest(style=style):
                self.manager.set('appearance', 'folder_open_animation', style)
                self.manager.set('appearance', 'folder_open_anim_speed', 1.4)
                folder = GroupFlyout(
                    self.root,
                    {
                        'id': f'grp_{style}',
                        'name': 'Apps',
                        'items': [
                            {'id': 'c1', 'name': 'Uno', 'target': ''},
                            {'id': 'c2', 'name': 'Dos', 'target': ''},
                        ],
                    },
                    (10, 10, 60, 60),
                    config_mgr=self.manager,
                )
                if style != 'ninguno':
                    self.assertIsNotNone(folder._open_anim_job)
                self.pump(.38)
                self.assertIsNone(folder._open_anim_job)
                self.assertIsNone(folder._anim_snapshot)
                self.assertTrue(folder.window.winfo_exists())
                handle = folder.top_hwnd
                folder.close(animate=False)
                self.assertIsNone(folder.window)
                self.assertNotIn(handle, _surface_cache)
                self.assertFalse(self.root.tk.call('after', 'info'))

    def test_folder_animation_speed_and_frame0_timing(self):
        self.manager.set('appearance', 'folder_open_animation', 'zoom_suave')
        self.manager.set('appearance', 'folder_open_anim_speed', 0.5)
        folder = GroupFlyout(
            self.root,
            {'id': 'grp_spd', 'name': 'Apps', 'items': [{'id': 'c1', 'name': 'Uno', 'target': ''}]},
            (10, 10, 60, 60),
            config_mgr=self.manager,
        )
        self.addCleanup(lambda: folder.close(animate=False))
        # Immediately after creation, animation MUST be active (never skipped on frame 0)
        self.assertIsNotNone(folder._open_anim_job)
        self.pump(.22)
        # At 0.5x speed (0.60s duration), animation must still be running at 0.22s
        self.assertIsNotNone(folder._open_anim_job)
        self.pump(.50)
        self.assertIsNone(folder._open_anim_job)
        self.assertIsNone(folder._anim_snapshot)

    def test_widget_manager_dock_lift_promotes_and_restores_pinned_widgets(self):
        import desktop_widgets as dw
        widgets = DesktopWidgetManager(self.root, self.manager)
        self.addCleanup(widgets.close)
        todo = widgets.widgets['todo_list']
        todo.show()
        self.pump()
        hwnd = todo.top_hwnd
        self.manager.set('general', 'show_widgets_on_dock_hover', True)
        with patch.object(dw, 'find_lowest_app_above_desktop', return_value=(456, 0)):
            widgets.set_dock_lift(True)
            self.assertTrue(widgets.dock_lift_active)
            self.assertEqual(todo._last_z_state, ('dock_lift_top', 0))
            self.assertTrue(dw.user32.GetWindowLongW(hwnd, -20) & 0x00000008)
            widgets.set_dock_lift(False)
            self.assertFalse(widgets.dock_lift_active)
            self.assertEqual(todo._last_z_state, ('below_app', 456))
            self.assertFalse(dw.user32.GetWindowLongW(hwnd, -20) & 0x00000008)

            # Even if a pinned widget somehow retained WS_EX_TOPMOST with matching _last_z_state, sync_z_order clears it
            dw.user32.SetWindowPos(hwnd, dw.HWND_TOPMOST, 0, 0, 0, 0, dw.SWP_NOMOVE | dw.SWP_NOSIZE | dw.SWP_NOACTIVATE)
            self.assertTrue(dw.user32.GetWindowLongW(hwnd, -20) & 0x00000008)
            widgets.sync_z_order()
            self.assertFalse(dw.user32.GetWindowLongW(hwnd, -20) & 0x00000008)

    def test_dock_and_pinned_widget_have_independent_win32_z_order(self):
        import desktop_widgets as dw
        from window_utils import set_tool_window, is_hwnd_behind, GWLP_HWNDPARENT, GWL_EXSTYLE
        app = tk.Toplevel(self.root)
        app.geometry('260x200+80+80')
        self.addCleanup(lambda: app.winfo_exists() and app.destroy())
        dock_win = tk.Toplevel(self.root)
        dock_win.overrideredirect(True)
        dock_win.geometry('240x50+80+320')
        self.addCleanup(lambda: dock_win.winfo_exists() and dock_win.destroy())
        dock_hwnd = set_tool_window(dock_win, layered=False, no_activate=True, owner_group='dock')

        self.manager.set('general', 'show_widgets_on_dock_hover', False)
        widgets = DesktopWidgetManager(self.root, self.manager)
        self.addCleanup(widgets.close)
        todo = widgets.widgets['todo_list']
        todo.show()
        self.pump()
        app_hwnd = dw.user32.GetAncestor(app.winfo_id(), 2) or app.winfo_id()
        w_hwnd = todo.top_hwnd

        # Dock and desktop widgets must NEVER share the same Win32 hidden owner HWND
        dock_owner = dw.user32.GetWindowLongPtrW(dock_hwnd, GWLP_HWNDPARENT)
        widget_owner = dw.user32.GetWindowLongPtrW(w_hwnd, GWLP_HWNDPARENT)
        self.assertTrue(dock_owner)
        self.assertTrue(widget_owner)
        self.assertNotEqual(dock_owner, widget_owner)

        with patch.object(dw, 'find_lowest_app_above_desktop', return_value=(app_hwnd, 0)):
            todo._last_z_state = None
            widgets.sync_z_order()
            self.pump()
            self.assertTrue(is_hwnd_behind(w_hwnd, app_hwnd))

            # Promoting dock to TOPMOST must NOT pull pinned widget above the app
            dw.user32.SetWindowPos(dock_hwnd, dw.HWND_TOPMOST, 0, 0, 0, 0, dw.SWP_NOMOVE | dw.SWP_NOSIZE | dw.SWP_NOACTIVATE | dw.SWP_SHOWWINDOW)
            self.pump()
            self.assertTrue(is_hwnd_behind(w_hwnd, app_hwnd))
            self.assertTrue(dw.user32.GetWindowLongW(dock_hwnd, GWL_EXSTYLE) & 0x00000008)

            # Re-syncing pinned widget below app must NOT demote dock or cause flicker
            todo._last_z_state = None
            widgets.sync_z_order()
            self.pump()
            self.assertTrue(dw.user32.GetWindowLongW(dock_hwnd, GWL_EXSTYLE) & 0x00000008)
            self.assertFalse(is_hwnd_behind(dock_hwnd, app_hwnd))

    def test_custom_launcher_uses_folder_open_animations(self):
        import app_launcher
        from PIL import Image
        saved_catalog = app_launcher._CATALOG_CACHE, app_launcher._CATALOG_TS
        saved_thumbs = app_launcher._THUMB_CACHE.copy()
        sample_app = {'name': 'Demo', 'target': 'demo.exe', 'args': '', 'icon_src': ''}
        app_launcher._CATALOG_CACHE = [sample_app]
        app_launcher._THUMB_CACHE[('Demo', 'demo.exe')] = Image.new('RGBA', (50, 50), (50, 120, 200, 255))

        def _restore():
            app_launcher._CATALOG_CACHE, app_launcher._CATALOG_TS = saved_catalog
            app_launcher._THUMB_CACHE.clear()
            app_launcher._THUMB_CACHE.update(saved_thumbs)

        self.addCleanup(_restore)
        with patch.object(app_launcher, 'warm_launcher_cache', new=lambda **_kw: None):
            for style in ('elevacion', 'despliegue', 'rebote_suave', 'zoom_suave', 'cascada', 'cortina', 'energia', 'pulso_borde', 'ninguno'):
                with self.subTest(style=style):
                    self.manager.set('appearance', 'folder_open_animation', style)
                    self.manager.set('appearance', 'folder_open_anim_speed', 1.6)
                    launcher = app_launcher.CustomAppLauncher(
                        self.root,
                        dock_pos='bottom',
                        anchor_x=200,
                        anchor_y=700,
                        config_mgr=self.manager,
                        activate_on_open=False,
                    )
                    self.assertTrue(launcher.opened_by_hover)
                    if style == 'ninguno':
                        bg = launcher._build_bg()
                        r, g, b, _a = bg.getpixel((launcher.CARD_W // 2, 18))
                        self.assertGreaterEqual(r, 140)
                        self.assertGreaterEqual(g, 140)
                        self.assertGreaterEqual(b, 140)
                        self.assertLessEqual(abs(r - b), 30)
                    if style != 'ninguno':
                        self.assertIsNotNone(launcher._open_anim_job)
                    self.pump(.34)
                    self.assertIsNone(launcher._open_anim_job)
                    self.assertIsNone(launcher._anim_snapshot)
                    self.assertTrue(launcher.window.winfo_exists())
                    handle = launcher.top_hwnd
                    launcher.close(animate=False)
                    self.assertIsNone(launcher.window)
                    self.assertNotIn(handle, _surface_cache)
                    self.assertFalse(self.root.tk.call('after', 'info'))

    def test_wave_across_separator_and_clock_keeps_positions_stable(self):
        from dock_window import DockWindow
        self.manager.set('general', 'media_capsule_enabled', False)
        self.manager.set('appearance', 'base_icon_size', 48)
        self.manager.set('appearance', 'icon_spacing', 10)
        self.manager.set('appearance', 'max_zoom', 1.7)
        self.manager.set('appearance', 'wave_radius', 140)
        items = [{'id': f'app_{i}', 'type': 'app', 'name': f'App {i}', 'target': ''} for i in range(6)]
        items.append({'id': 'sep_1', 'type': 'separator'})
        items.extend({'id': f'app_r_{i}', 'type': 'app', 'name': f'AppR {i}', 'target': ''} for i in range(4))
        items.append({'id': 'clk_1', 'type': 'clock', 'name': 'Reloj'})
        self.manager.set_items(items)
        with patch.object(DockWindow, '_collect_open_windows', return_value=(set(), [], [])):
            dock = DockWindow(self.manager)
        self.addCleanup(dock.close)
        dock.is_revealed = True
        dock.mouse_inside_dock = True
        dock._wave_hover_blend = 1.0
        dock._pill_hover_blend = 1.0
        dock._render_composite_dock()

        # Sweep from normal icons across the separator: total zoomed width must remain constant (zero tremble)
        sep_idx = 6
        left_cx = (dock.item_rects[4][0] + dock.item_rects[4][2]) * 0.5
        sep_cx = (dock.item_rects[sep_idx][0] + dock.item_rects[sep_idx][2]) * 0.5
        dock._calculate_wave(left_cx, hover_blend=1.0)
        sum_normal = sum(dock.target_sizes[i] * dock._item_aspect(dock.items[i]) for i in range(len(dock.items)))
        dock._calculate_wave(sep_cx, hover_blend=1.0)
        sum_sep = sum(dock.target_sizes[i] * dock._item_aspect(dock.items[i]) for i in range(len(dock.items)))
        self.assertAlmostEqual(sum_normal, sum_sep, delta=0.5)

        # Hovering the rightmost clock must NOT pull far-left icons rightward
        dock._wave_cursor_x = left_cx
        dock._calculate_wave(left_cx, hover_blend=1.0)
        dock.current_sizes = list(dock.target_sizes)
        dock._render_composite_dock()
        first_icon_x_on_normal = dock.item_rects[0][0]

        clk_cx = (dock.item_rects[-1][0] + dock.item_rects[-1][2]) * 0.5
        dock._wave_cursor_x = clk_cx
        dock._calculate_wave(clk_cx, hover_blend=1.0)
        dock.current_sizes = list(dock.target_sizes)
        dock._render_composite_dock()
        first_icon_x_on_clock = dock.item_rects[0][0]
        self.assertLessEqual(abs(first_icon_x_on_normal - first_icon_x_on_clock), 1)

    def test_normalize_icon_visual_size_preserves_translucent_liquid_glass_icons(self):
        import icon_extractor
        from PIL import Image, ImageDraw
        # Simulate a 128x128 Liquid Glass icon: translucent body (alpha=110) + opaque top-left highlight (alpha=240)
        im = Image.new('RGBA', (128, 128), (0, 0, 0, 0))
        d = ImageDraw.Draw(im, 'RGBA')
        d.rounded_rectangle([6, 6, 122, 122], radius=28, fill=(220, 235, 245, 110))
        d.arc([10, 10, 58, 68], start=180, end=270, fill=(255, 255, 255, 240), width=4)

        norm = icon_extractor.normalize_icon_visual_size(im, normalize=True, fill_ratio=0.90, scale_mult=1.0)
        bbox = norm.getchannel('A').point(lambda a: 255 if a >= 64 else 0).getbbox()
        self.assertIsNotNone(bbox)
        # Must remain centered and full-sized (~115px), NOT zoomed & cropped to the top-left corner
        self.assertGreaterEqual(bbox[2] - bbox[0], 105)
        self.assertGreaterEqual(bbox[3] - bbox[1], 105)
        self.assertAlmostEqual((bbox[0] + bbox[2]) * 0.5, 64.0, delta=3.0)
        self.assertAlmostEqual((bbox[1] + bbox[3]) * 0.5, 64.0, delta=3.0)


if __name__ == '__main__':
    unittest.main(verbosity=2)
