import os
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from PIL import Image

from config import ConfigManager
from desktop_widgets import DesktopWidgetManager
import wallpaper_layer


class WallpaperRenderTests(unittest.TestCase):
    def test_solid_and_dim_rendering(self):
        img = wallpaper_layer.render_wallpaper_canvas(
            (0, 0, 120, 80),
            [(0, 0, 120, 80)],
            {"mode": "solid", "color1": "#204080", "dim_opacity": 0.0, "blur_radius": 0.0},
        )
        self.assertEqual(img.size, (120, 80))
        self.assertEqual(img.getpixel((60, 40)), (0x20, 0x40, 0x80))

        dimmed = wallpaper_layer.render_wallpaper_canvas(
            (0, 0, 120, 80),
            [(0, 0, 120, 80)],
            {"mode": "solid", "color1": "#808080", "dim_opacity": 0.5, "blur_radius": 0.0},
        )
        r, g, b = dimmed.getpixel((60, 40))
        self.assertAlmostEqual(r, 64, delta=2)
        self.assertAlmostEqual(g, 64, delta=2)
        self.assertAlmostEqual(b, 64, delta=2)

    def test_gradient_directions_render_smoothly(self):
        for direction in ("vertical", "horizontal", "diagonal", "diagonal_bl_tr", "radial"):
            img = wallpaper_layer.render_wallpaper_canvas(
                (0, 0, 160, 90),
                [(0, 0, 160, 90)],
                {
                    "mode": "gradient",
                    "color1": "#000000",
                    "color2": "#ffffff",
                    "gradient_direction": direction,
                },
            )
            self.assertEqual(img.size, (160, 90))
            if direction == "vertical":
                self.assertLess(img.getpixel((80, 0))[0], 10)
                self.assertGreater(img.getpixel((80, 89))[0], 245)
            elif direction == "horizontal":
                self.assertLess(img.getpixel((0, 45))[0], 10)
                self.assertGreater(img.getpixel((159, 45))[0], 245)
            elif direction == "radial":
                self.assertLess(img.getpixel((80, 45))[0], 30)
                self.assertGreater(img.getpixel((0, 0))[0], 220)

    def test_image_fits_and_blur(self):
        with tempfile.TemporaryDirectory(dir=Path(__file__).parent) as tmp:
            src = os.path.join(tmp, "sample.png")
            Image.new("RGB", (200, 100), (220, 50, 30)).save(src)
            for fit in ("cover", "contain", "stretch", "center"):
                img = wallpaper_layer.render_wallpaper_canvas(
                    (0, 0, 160, 160),
                    [(0, 0, 160, 160)],
                    {
                        "mode": "image",
                        "image_path": src,
                        "fit": fit,
                        "color1": "#101010",
                        "blur_radius": 4.0 if fit == "cover" else 0.0,
                    },
                )
                self.assertEqual(img.size, (160, 160))
                if fit == "contain":
                    # Top letterbox bar should use color1 (#101010)
                    self.assertEqual(img.getpixel((80, 5)), (0x10, 0x10, 0x10))
                    # Center should contain the red image
                    self.assertGreater(img.getpixel((80, 80))[0], 200)

    def test_multi_monitor_with_negative_left_origin(self):
        target = (-100, 0, 260, 90)
        monitors = [(-100, 0, 0, 90), (0, 0, 160, 90)]
        img = wallpaper_layer.render_wallpaper_canvas(
            target,
            monitors,
            {"mode": "gradient", "color1": "#000000", "color2": "#ffffff", "gradient_direction": "horizontal"},
        )
        self.assertEqual(img.size, (260, 90))
        # Left monitor starts dark at x=0 and ends bright at x=99
        self.assertLess(img.getpixel((1, 45))[0], 15)
        self.assertGreater(img.getpixel((98, 45))[0], 240)
        # Right monitor restarts dark at x=100 and ends bright at x=259
        self.assertLess(img.getpixel((101, 45))[0], 15)
        self.assertGreater(img.getpixel((258, 45))[0], 240)


class DesktopHostResolutionTests(unittest.TestCase):
    def test_win11_raised_desktop_resolution(self):
        with patch.object(wallpaper_layer.user32, "FindWindowW", return_value=1001), \
             patch.object(wallpaper_layer.user32, "SendMessageTimeoutW", return_value=1), \
             patch.object(
                 wallpaper_layer.user32,
                 "FindWindowExW",
                 side_effect=lambda parent, after, cls, name: 2002 if (parent == 1001 and cls == "SHELLDLL_DefView") else (3003 if (parent == 1001 and cls == "WorkerW") else 0),
             ), \
             patch.object(wallpaper_layer.user32, "GetWindowLongW", return_value=wallpaper_layer.WS_EX_NOREDIRECTIONBITMAP):
            host = wallpaper_layer.resolve_desktop_host()
        self.assertIsNotNone(host)
        self.assertEqual(host["mode"], "win11_raised")
        self.assertEqual(host["parent"], 1001)
        self.assertEqual(host["insert_after"], 2002)
        self.assertEqual(host["workerw"], 3003)

    def test_classic_workerw_resolution(self):
        def fake_find_ex(parent, after, cls, name):
            if parent == 1001:
                return 0
            if parent == 4004 and cls == "SHELLDLL_DefView":
                return 5005
            if parent == 0 and after == 4004 and cls == "WorkerW":
                return 6006
            return 0

        def fake_enum(cb, lparam):
            cb(4004, lparam)
            return True

        with patch.object(wallpaper_layer.user32, "FindWindowW", return_value=1001), \
             patch.object(wallpaper_layer.user32, "SendMessageTimeoutW", return_value=1), \
             patch.object(wallpaper_layer.user32, "FindWindowExW", side_effect=fake_find_ex), \
             patch.object(wallpaper_layer.user32, "GetWindowLongW", return_value=0), \
             patch.object(wallpaper_layer.user32, "EnumWindows", side_effect=fake_enum):
            host = wallpaper_layer.resolve_desktop_host()
        self.assertIsNotNone(host)
        self.assertEqual(host["mode"], "classic_workerw")
        self.assertEqual(host["parent"], 6006)
        self.assertEqual(host["defview"], 5005)


class WallpaperLifecycleAndManagerTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(dir=Path(__file__).parent)
        self.addCleanup(self.temp.cleanup)
        self.cfg = ConfigManager(os.path.join(self.temp.name, "config.json"))

    def test_config_defaults_present_and_disabled_by_default(self):
        wp = self.cfg.data["widgets"]["desktop_wallpaper"]
        self.assertFalse(wp["enabled"])
        self.assertEqual(wp["mode"], "gradient")
        self.assertEqual(wp["fit"], "cover")
        self.assertEqual(wp["opacity"], 1.0)
        self.assertEqual(wp["monitor_mode"], "all")

    def test_opacity_only_change_skips_pil_rerender(self):
        widget = wallpaper_layer.DesktopWallpaperWidget(None, self.cfg)
        widget._hwnd = 12345
        widget._has_presented = True
        cfg = dict(self.cfg.data["widgets"]["desktop_wallpaper"])
        target = (0, 0, 100, 80)
        mons = [(0, 0, 100, 80)]
        widget._last_render_sig = widget._compute_render_sig(cfg, target, mons)
        widget._last_opacity = 1.0
        cfg["opacity"] = 0.65
        with patch.object(wallpaper_layer.user32, "IsWindow", return_value=True), \
             patch.object(wallpaper_layer, "render_wallpaper_canvas") as mock_render, \
             patch.object(widget, "_apply_opacity", return_value=166) as mock_opacity:
            widget._render(cfg=cfg, target_rect=target, monitor_rects=mons, force=False)
        mock_render.assert_not_called()
        mock_opacity.assert_called_once_with(0.65)

    def test_dib_upload_and_release_cleans_gdi_resources(self):
        import ctypes
        widget = wallpaper_layer.DesktopWallpaperWidget(None, self.cfg)
        img = Image.new("RGB", (64, 48), (12, 34, 56))
        self.assertTrue(widget._upload_rgb_to_dib(img))
        self.assertNotEqual(widget._hbm, 0)
        self.assertNotEqual(widget._hdc_mem, 0)
        self.assertEqual(widget._bm_size, (64, 48))
        # First pixel must be BGRA=(56, 34, 12, 255) so DWM on Win11 24H2+ composites opaquely
        px = list(ctypes.string_at(widget._bits_ptr, 4))
        self.assertEqual(px, [56, 34, 12, 255])
        widget._release_bitmap()
        self.assertEqual(widget._hbm, 0)
        self.assertEqual(widget._hdc_mem, 0)
        self.assertEqual(widget._bm_size, (0, 0))

    def test_manager_treats_wallpaper_as_background_only(self):
        # Disable normal widgets and test manager methods without touching real desktop
        for wid in list(self.cfg.data["widgets"].keys()):
            self.cfg.data["widgets"][wid]["enabled"] = False
        self.cfg.data["widgets"]["desktop_wallpaper"]["enabled"] = True

        with patch.object(wallpaper_layer.DesktopWallpaperWidget, "show") as mock_show, \
             patch.object(wallpaper_layer.DesktopWallpaperWidget, "hide") as mock_hide, \
             patch.object(wallpaper_layer.DesktopWallpaperWidget, "ensure_attached") as mock_ensure, \
             patch.object(wallpaper_layer.DesktopWallpaperWidget, "is_active", return_value=True):
            mgr = DesktopWidgetManager(None, self.cfg)
            self.assertIn("desktop_wallpaper", mgr.widgets)
            mock_show.assert_called_once()
            self.assertEqual(mgr.get_all_hwnds(), set())
            over, busy = mgr.get_hover_and_busy_state(50, 50)
            self.assertFalse(over)
            self.assertFalse(busy)
            mgr.sync_z_order()
            mock_ensure.assert_called_once()
            self.cfg.data["widgets"]["desktop_wallpaper"]["enabled"] = False
            mgr.live_update()
            mock_hide.assert_called_once()

    def test_dxgi_swapchain_renders_visible_pixels_under_noredirectionbitmap_parent(self):
        import ctypes
        from ctypes import wintypes

        u = ctypes.WinDLL("user32")
        g = wallpaper_layer.gdi32
        u.CreateWindowExW.argtypes = [
            wintypes.DWORD, wintypes.LPCWSTR, wintypes.LPCWSTR, wintypes.DWORD,
            ctypes.c_int, ctypes.c_int, ctypes.c_int, ctypes.c_int,
            wintypes.HWND, wintypes.HMENU, wintypes.HINSTANCE, wintypes.LPVOID,
        ]
        u.CreateWindowExW.restype = wintypes.HWND
        u.DestroyWindow.argtypes = [wintypes.HWND]
        u.DestroyWindow.restype = wintypes.BOOL
        u.SetLayeredWindowAttributes.argtypes = [wintypes.HWND, wintypes.COLORREF, ctypes.c_ubyte, wintypes.DWORD]
        u.SetLayeredWindowAttributes.restype = wintypes.BOOL
        u.SetWindowPos.argtypes = [
            wintypes.HWND, wintypes.HWND, ctypes.c_int, ctypes.c_int, ctypes.c_int, ctypes.c_int, wintypes.UINT
        ]
        u.SetWindowPos.restype = wintypes.BOOL
        u.PrintWindow.argtypes = [wintypes.HWND, wintypes.HDC, wintypes.UINT]
        u.PrintWindow.restype = wintypes.BOOL

        parent = u.CreateWindowExW(
            wallpaper_layer.WS_EX_NOREDIRECTIONBITMAP,
            "Static",
            "MockProgman",
            wallpaper_layer.WS_POPUP | wallpaper_layer.WS_VISIBLE,
            0, 0, 120, 90,
            None, None, None, None,
        )
        self.assertTrue(parent)
        self.addCleanup(lambda: u.DestroyWindow(parent))

        child = u.CreateWindowExW(
            wallpaper_layer.WS_EX_LAYERED | wallpaper_layer.WS_EX_TRANSPARENT | wallpaper_layer.WS_EX_NOACTIVATE,
            "Static",
            "MockChild",
            wallpaper_layer.WS_CHILD | wallpaper_layer.WS_VISIBLE | wallpaper_layer.WS_CLIPSIBLINGS,
            0, 0, 64, 48,
            parent, None, None, None,
        )
        self.assertTrue(child)
        self.addCleanup(lambda: u.DestroyWindow(child))
        self.assertTrue(u.SetLayeredWindowAttributes(child, 0, 255, wallpaper_layer.LWA_ALPHA))

        presenter = wallpaper_layer._DxgiSwapChainPresenter()
        self.addCleanup(presenter.release)

        ok, hr = presenter.present_pil_rgb(child, Image.new("RGB", (64, 48), (200, 20, 10)))
        self.assertTrue(ok, f"Present failed hr={hex(hr & 0xffffffff)}")

        def read_top_left_pixel(w, h):
            dc0 = wallpaper_layer.user32.GetDC(0)
            self.assertTrue(dc0)
            out_dc = g.CreateCompatibleDC(dc0)
            out_bits = ctypes.c_void_p()
            bmi = wallpaper_layer.BITMAPINFOHEADER(
                ctypes.sizeof(wallpaper_layer.BITMAPINFOHEADER),
                w, -h, 1, 32, 0, 0, 0, 0, 0, 0,
            )
            out_bm = g.CreateDIBSection(out_dc, ctypes.byref(bmi), 0, ctypes.byref(out_bits), None, 0)
            old_bm = g.SelectObject(out_dc, out_bm)
            try:
                self.assertTrue(u.PrintWindow(child, out_dc, 2))
                return list(ctypes.string_at(out_bits.value, 4))
            finally:
                g.SelectObject(out_dc, old_bm)
                g.DeleteObject(out_bm)
                g.DeleteDC(out_dc)
                wallpaper_layer.user32.ReleaseDC(0, dc0)

        self.assertEqual(read_top_left_pixel(64, 48), [10, 20, 200, 255])

        # Resize child window and re-present with new dimensions & color
        u.SetWindowPos(child, 0, 0, 0, 96, 72, wallpaper_layer.SWP_NOMOVE | wallpaper_layer.SWP_NOZORDER | wallpaper_layer.SWP_NOACTIVATE)
        ok2, hr2 = presenter.present_pil_rgb(child, Image.new("RGB", (96, 72), (30, 180, 40)))
        self.assertTrue(ok2, f"Resize present failed hr={hex(hr2 & 0xffffffff)}")
        self.assertEqual(read_top_left_pixel(96, 72), [40, 180, 30, 255])

        # Present tiny 16x16 solid buffer onto 96x72 child window + trim DXGI staging buffers
        ok3, hr3 = presenter.present_pil_rgb(child, Image.new("RGB", (16, 16), (30, 180, 40)))
        self.assertTrue(ok3, f"Stretch present failed hr={hex(hr3 & 0xffffffff)}")
        self.assertTrue(presenter.trim())

        dc0 = wallpaper_layer.user32.GetDC(0)
        out_dc = g.CreateCompatibleDC(dc0)
        out_bits = ctypes.c_void_p()
        bmi = wallpaper_layer.BITMAPINFOHEADER(
            ctypes.sizeof(wallpaper_layer.BITMAPINFOHEADER),
            96, -72, 1, 32, 0, 0, 0, 0, 0, 0,
        )
        out_bm = g.CreateDIBSection(out_dc, ctypes.byref(bmi), 0, ctypes.byref(out_bits), None, 0)
        old_bm = g.SelectObject(out_dc, out_bm)
        try:
            self.assertTrue(u.PrintWindow(child, out_dc, 2))
            raw = ctypes.string_at(out_bits.value, 96 * 72 * 4)
            self.assertEqual(list(raw[0:4]), [40, 180, 30, 255])
            off = (65 * 96 + 90) * 4
            self.assertEqual(list(raw[off:off + 4]), [40, 180, 30, 255])
        finally:
            g.SelectObject(out_dc, old_bm)
            g.DeleteObject(out_bm)
            g.DeleteDC(out_dc)
            wallpaper_layer.user32.ReleaseDC(0, dc0)

    def test_compute_optimal_render_geometry_modes(self):
        target = (0, 0, 1920, 1200)
        mons = [(0, 0, 1920, 1200)]

        t_solid, m_solid, _ = wallpaper_layer.compute_optimal_render_geometry(
            target, mons, {"mode": "solid", "color1": "#112233"}
        )
        self.assertEqual(t_solid, (0, 0, 16, 16))
        self.assertEqual(m_solid, [(0, 0, 16, 16)])

        t_grad, m_grad, _ = wallpaper_layer.compute_optimal_render_geometry(
            target, mons, {"mode": "gradient", "color1": "#000000", "color2": "#ffffff"}
        )
        self.assertEqual(t_grad, (0, 0, 480, 300))
        self.assertEqual(m_grad, [(0, 0, 480, 300)])

        with tempfile.TemporaryDirectory(dir=Path(__file__).parent) as tmp:
            img_file = os.path.join(tmp, "wp.png")
            Image.new("RGB", (64, 64), (10, 20, 30)).save(img_file)

            t_sharp, m_sharp, c_sharp = wallpaper_layer.compute_optimal_render_geometry(
                target, mons, {"mode": "image", "image_path": img_file, "blur_radius": 0.0}
            )
            self.assertEqual(t_sharp, (0, 0, 1920, 1200))
            self.assertEqual(m_sharp, [(0, 0, 1920, 1200)])
            self.assertEqual(c_sharp["blur_radius"], 0.0)

            t_blur, m_blur, c_blur = wallpaper_layer.compute_optimal_render_geometry(
                target, mons, {"mode": "image", "image_path": img_file, "blur_radius": 12.0}
            )
            self.assertEqual(t_blur, (0, 0, 960, 600))
            self.assertEqual(m_blur, [(0, 0, 960, 600)])
            self.assertEqual(c_blur["blur_radius"], 6.0)

    def test_lazy_widget_manager_skips_disabled_widgets(self):
        for wid in list(self.cfg.data["widgets"].keys()):
            self.cfg.data["widgets"][wid]["enabled"] = False
        self.cfg.data["widgets"]["desktop_wallpaper"]["enabled"] = True

        with patch.object(wallpaper_layer.DesktopWallpaperWidget, "show"), \
             patch.object(wallpaper_layer.DesktopWallpaperWidget, "hide"), \
             patch.object(wallpaper_layer.DesktopWallpaperWidget, "is_active", return_value=True):
            mgr = DesktopWidgetManager(None, self.cfg)
            self.assertEqual(set(dict.keys(mgr.widgets)), {"desktop_wallpaper"})
            self.assertFalse(mgr.widgets.is_instantiated("battery"))
            self.assertIn("battery", mgr.widgets)
            # Explicit lookup still instantiates on demand
            bat = mgr.widgets["battery"]
            self.assertEqual(bat.widget_id, "battery")
            self.assertTrue(mgr.widgets.is_instantiated("battery"))
            # Live update removes disabled widget cleanly once hidden
            self.cfg.data["widgets"]["desktop_wallpaper"]["enabled"] = False
            with patch.object(wallpaper_layer.DesktopWallpaperWidget, "is_active", return_value=False):
                mgr.live_update()
            self.assertFalse(mgr.widgets.is_instantiated("desktop_wallpaper"))
            self.assertFalse(mgr.widgets.is_instantiated("battery"))


if __name__ == "__main__":
    unittest.main()
