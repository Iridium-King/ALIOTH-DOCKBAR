import ctypes
from ctypes import wintypes
from pathlib import Path
import sys
import tempfile
import tkinter as tk
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from PIL import Image

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from config import ConfigManager
from desktop_folder_groups import DesktopFolderGroups
from desktop_widgets import DesktopWidgetManager
from group_flyout import GroupFlyout
from widget_appearance import paint_surface
import window_utils as wu


class LiquidGlassTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(dir=Path(__file__).parent)
        self.addCleanup(self.temp.cleanup)
        self.config = ConfigManager(str(Path(self.temp.name)/'config.json'))

    def test_surface_preserves_opacity_custom_color_and_transparent_corners(self):
        for alpha in [20, 128, 255]:
            image = Image.new('RGBA', (300, 180))
            paint_surface(image, (2, 2, 297, 177), 24, 'liquid_glass', alpha, color=(40, 80, 100))
            self.assertEqual(image.getpixel((150, 90))[3], alpha)
            self.assertEqual(image.getpixel((0, 0))[3], 0)
            self.assertNotEqual(image.getpixel((150, 12))[:3], image.getpixel((150, 165))[:3])
            self.assertGreater(image.getpixel((150, 90))[2], image.getpixel((150, 90))[0])

    def test_global_group_style_overrides_individual_styles_and_keeps_items(self):
        groups = [{'id': 'a', 'name': 'Grupo', 'background_style': 'solid', 'items': [{'path': 'documento.pdf'}]}]
        self.config.update_widget('desktop_groups', {'groups': groups})
        self.config.apply_settings({'widgets': {'desktop_groups': {'group_background_style': 'liquid_glass'}}})
        data = ConfigManager(self.config.config_path).data['widgets']['desktop_groups']
        self.assertEqual(data['group_background_style'], 'liquid_glass')
        self.assertNotIn('background_style', data['groups'][0])
        self.assertEqual(data['groups'][0]['items'], groups[0]['items'])

    def test_dock_group_background_caches_glass_and_preserves_caret(self):
        flyout = GroupFlyout.__new__(GroupFlyout)
        flyout.config_mgr = self.config
        flyout.win_w, flyout.win_h, flyout.caret_side, flyout.caret_pos = 320, 240, 'bottom', 160
        flyout.footer_h, flyout.pad_bottom, flyout.pad_x = 28, 12, 14
        flyout._bg_cache = None
        self.config.data['appearance']['folder_panel_style'] = 'liquid_glass'
        image = flyout._build_background()
        self.assertIs(image, flyout._build_background())
        self.assertGreater(image.getpixel((160, 240-flyout.SHADOW_M+3))[3], 0)
        self.assertEqual(image.getpixel((0, 0))[3], 0)
        self.config.data['appearance']['folder_bg_opacity'] = 0
        self.assertEqual(flyout._build_background().getpixel((160, 120))[3], 4)
        self.config.data['appearance']['folder_panel_style'] = 'default'
        self.assertIsNot(image, flyout._build_background())
        self.config.data['appearance']['folder_bg_opacity'] = .9
        card = flyout._build_background()
        margin = flyout.SHADOW_M
        center = card.getpixel((160, 120))
        for x in (margin - 1, margin, margin + 1):
            pixel = card.getpixel((x, 120))
            self.assertLessEqual(pixel[0] * pixel[3], (center[0] + 5) * center[3])


class NativeGlassTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(dir=Path(__file__).parent)
        self.addCleanup(self.temp.cleanup)
        self.config = ConfigManager(str(Path(self.temp.name)/'config.json'))
        for widget in self.config.data['widgets'].values():
            widget['enabled'] = False
        self.config.data['side_panels']['left']['enabled'] = False
        self.config.data['side_panels']['right'].update(enabled=True, widgets=['world_clock'], panel_width=400,
                                                       panel_style='liquid_glass', widget_opacity=.55)
        self.config.save()
        self.root = tk.Tk()
        self.root.withdraw()
        self.addCleanup(self.root.destroy)
        metrics = wu.get_screen_metrics(point=(0, 0))
        metrics.update(work_left=-4000, work_right=-2080, work_top=-4000, work_bottom=-3200,
                       work_w=1920, work_h=800, dpi_scale=1)
        for target, kwargs in [('side_panels.get_screen_metrics', {'return_value': metrics}),
                               ('side_panels.SidePanelController._sync_guide', {})]:
            patcher = patch(target, **kwargs)
            patcher.start()
            self.addCleanup(patcher.stop)
        self.manager = DesktopWidgetManager(self.root, self.config)
        self.addCleanup(self.manager.close)
        self.panels = self.manager.side_panels
        self.panels.open_panel('right', animate=False)
        self.widget = self.manager.widgets['world_clock']

    def test_native_material_keeps_rounded_corners_viewport_clip_and_disables_cleanly(self):
        hwnd = self.widget.top_hwnd
        self.assertIn(hwnd, wu._native_blur)
        self.assertIn(self.panels._panels['right']['drawer_hwnd'], wu._native_blur)
        self.assertTrue(wu.set_window_clip(hwnd, (0, 40, self.widget.win_w, self.widget.win_h)))
        region = wu.gdi32.CreateRectRgn(0, 0, 0, 0)
        wu.user32.GetWindowRgn.argtypes = [wintypes.HWND, wintypes.HRGN]
        wu.gdi32.PtInRegion.argtypes = [wintypes.HRGN, ctypes.c_int, ctypes.c_int]
        try:
            self.assertTrue(wu.user32.GetWindowRgn(hwnd, region))
            self.assertFalse(wu.gdi32.PtInRegion(region, self.widget.win_w//2, 10))
            self.assertFalse(wu.gdi32.PtInRegion(region, 2, self.widget.win_h-2))
            self.assertTrue(wu.gdi32.PtInRegion(region, self.widget.win_w//2, 70))
        finally:
            wu.gdi32.DeleteObject(region)
        wu.set_window_clip(hwnd)
        self.config.update_side_panel('right', {'panel_style': 'oled'})
        self.manager.live_update()
        self.assertNotIn(hwnd, wu._native_blur)
        self.assertNotIn(self.panels._panels['right']['drawer_hwnd'], wu._native_blur)
        self.assertEqual(self.widget._build_card_surface(320, 180).getpixel((160, 90)), (0, 0, 0, int(255*.55)))

    def test_open_close_cycles_release_native_blur_and_keep_gdi_resources_bounded(self):
        wu.user32.GetGuiResources.argtypes = [wintypes.HANDLE, wintypes.DWORD]
        wu.user32.GetGuiResources.restype = wintypes.DWORD
        process = wu.kernel32.GetCurrentProcess()
        before = wu.user32.GetGuiResources(process, 0)
        for _ in range(8):
            self.panels.close_panel('right', animate=False)
            self.assertNotIn(self.widget.top_hwnd, wu._native_blur)
            self.assertIsNone(self.widget.update_job)
            self.panels.open_panel('right', animate=False)
            self.assertIn(self.widget.top_hwnd, wu._native_blur)
        self.assertLessEqual(wu.user32.GetGuiResources(process, 0), before+8)

    def test_desktop_group_background_enables_native_glass_without_touching_desktop_icons(self):
        groups = DesktopFolderGroups.__new__(DesktopFolderGroups)
        groups.config, groups.group_backgrounds, groups.expanded_group = self.config, {}, None
        groups.panel = SimpleNamespace(state=lambda: 'normal')
        self.config.data['widgets']['desktop_groups']['group_background_style'] = 'liquid_glass'
        try:
            groups._update_group_background('__panel', {'name': 'Prueba'}, -4000, -4000, 320, 180, 4.8)
            hwnd = groups.group_backgrounds['__panel']['hwnd']
            self.assertIn(hwnd, wu._native_blur)
            self.assertEqual(wu._surface_cache[hwnd][:2], (320, 180))
            groups._update_group_background('__panel', {'name': 'Prueba', 'background_opacity': 0}, -4000, -4000, 320, 180, 4.8)
            self.assertNotIn(hwnd, wu._native_blur)
            bits = wu._surface_cache[hwnd][-1]
            self.assertEqual(ctypes.string_at(bits.value+(90*320+160)*4+3, 1)[0], 0)
        finally:
            groups._remove_group_background('__panel')
        self.assertNotIn(hwnd, wu._native_blur)

    def test_native_clip_preserves_the_popup_caret_and_releases_its_region(self):
        hwnd = wu.user32.CreateWindowExW(0x80080, 'Static', '', 0x80000000, -4000, -4000, 320, 220,
                                        None, None, None, None)
        region = wu.gdi32.CreateRectRgn(0, 0, 0, 0)
        try:
            self.assertTrue(wu.set_native_blur(hwnd, True, box=(20, 20, 300, 190), radius=24,
                                              polygons=(((142, 189), (178, 189), (160, 209)),)))
            wu.user32.GetWindowRgn.argtypes = [wintypes.HWND, wintypes.HRGN]
            wu.gdi32.PtInRegion.argtypes = [wintypes.HRGN, ctypes.c_int, ctypes.c_int]
            self.assertTrue(wu.user32.GetWindowRgn(hwnd, region))
            self.assertTrue(wu.gdi32.PtInRegion(region, 160, 200))
            self.assertFalse(wu.gdi32.PtInRegion(region, 120, 200))
            self.assertFalse(wu.gdi32.PtInRegion(region, 21, 21))
            wu.release_layered_surface(hwnd)
            self.assertNotIn(hwnd, wu._native_blur)
            self.assertEqual(wu.user32.GetWindowRgn(hwnd, region), 0)
        finally:
            wu.release_layered_surface(hwnd)
            wu.gdi32.DeleteObject(region)
            wu.user32.DestroyWindow(hwnd)


if __name__ == '__main__':
    unittest.main()
