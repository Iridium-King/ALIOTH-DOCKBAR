import copy
from pathlib import Path
import sys
import tempfile
import tkinter as tk
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch
from PIL import Image

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from config import ConfigManager, DEFAULT_CONFIG
from desktop_widgets import BaseDesktopWidget, DesktopWidgetManager
from side_panels import SidePanelController
import window_utils


class SidePanelVisualTests(unittest.TestCase):
    def setUp(self):
        self.data = copy.deepcopy(DEFAULT_CONFIG)
        self.config = SimpleNamespace(data=self.data)
        self.config.update_side_panel = lambda side, values: self.data['side_panels'][side].update(values)
        self.open_settings = Mock()
        self.panels = SidePanelController(None, self.config, Mock(), on_open_settings=self.open_settings)
        self.state = self.panels._panels['left']
        self.state.update(is_open=True, drawer_win=Mock(), drawer_hwnd=1,
                          drawer_rect=(0, 0, 400, 800), widgets_hosted=['clock', 'todo_list'],
                          body_h=700, content_h=300)

    def render(self, side='left', scale=1):
        with patch('side_panels.get_screen_metrics', return_value={'dpi_scale': scale}):
            self.panels._render_drawer_backdrop(side, force=True, present=False)
        return self.panels._panels[side]['drawer_surf']

    def test_every_style_keeps_background_opacity_without_an_outer_border(self):
        for style in ('cristal', 'neon', 'minimal', 'oled', 'acrilico', 'editorial', 'grafito', 'aurora'):
            for opacity in (.2, .55, 1):
                with self.subTest(style=style, opacity=opacity):
                    self.data['side_panels']['left'].update(panel_style=style, panel_opacity=opacity)
                    image = self.render()
                    self.assertEqual(image.getpixel((398, 200)), image.getpixel((200, 200)))
                    expected = round(255*opacity)
                    self.assertEqual(image.getpixel((200, 200))[3], expected)

    def test_header_buttons_remain_separate_at_small_widths_and_high_dpi(self):
        for scale in (1, 1.25, 2):
            with self.subTest(scale=scale):
                width = round(220*scale)
                self.state.update(drawer_rect=(0, 0, width, 800), pad_x=round(16*scale), header_h=round(60*scale))
                self.render(scale=scale)
                previous = 0
                for name in ('pin', 'gear', 'close'):
                    left, top, right, bottom = self.state[f'{name}_rect']
                    self.assertGreater(left, previous)
                    self.assertLessEqual(right, width)
                    self.assertGreaterEqual(bottom-top, 28)
                    self.assertFalse(self.panels._hit_resize_edge('left', (left+right)/2, (top+bottom)/2))
                    previous = right

    def test_header_actions_keep_pinning_settings_and_close(self):
        self.render()
        self.panels._render_drawer_backdrop = Mock()
        self.panels.close_panel = Mock()
        for name in ('pin', 'gear', 'close'):
            left, top, right, bottom = self.state[f'{name}_rect']
            self.panels._on_drawer_click('left', SimpleNamespace(x=(left+right)/2, y=(top+bottom)/2))
            if name == 'pin':
                self.assertTrue(self.data['side_panels']['left']['pinned_open'])
        self.open_settings.assert_called_once_with(section='side-panel-left')
        self.assertFalse(self.data['side_panels']['left']['pinned_open'])
        self.panels.close_panel.assert_called_once_with('left', animate=True)

    def test_scroll_drag_is_separate_from_resizing_and_releases_mouse_capture(self):
        self.state.update(body_h=600, content_h=1800, drawer_canvas=Mock())
        self.render()
        left, top, right, bottom = self.state['scroll_thumb_rect']
        event = SimpleNamespace(x=(left+right)/2, y=(top+bottom)/2, y_root=(top+bottom)/2+100)
        self.assertFalse(self.panels._hit_resize_edge('left', event.x, event.y))
        self.panels._scroll_panel = Mock()
        self.panels._render_drawer_backdrop = Mock()
        self.panels._on_drawer_click('left', event)
        self.assertTrue(self.state['is_scrolling'])
        self.assertFalse(self.state['is_resizing'])
        self.assertTrue(self.panels.is_panel_busy('left'))
        event.y_root += 200
        self.panels._on_drawer_drag('left', event)
        self.assertGreater(self.state['scroll_y'], 0)
        self.assertLessEqual(self.state['scroll_y'], 1200)
        self.panels._scroll_panel.assert_called_once_with('left')
        self.panels._on_drawer_release('left', event)
        self.assertFalse(self.state['is_scrolling'])
        self.state['drawer_canvas'].grab_release.assert_called_once()

    def test_style_surfaces_are_borderless_and_cached_when_returning_to_desktop(self):
        widget = BaseDesktopWidget.__new__(BaseDesktopWidget)
        widget._panel_side, widget._card_bg_cache = None, None
        widget._get_effective_scale = Mock(return_value=1)
        widget.get_cfg = lambda key, default=None: default
        desktop = widget._build_card_surface(260, 140)
        widget._panel_side = 'left'
        hosted = widget._build_card_surface(260, 140)
        self.assertEqual(hosted.getpixel((2, 70)), hosted.getpixel((130, 70)))
        self.assertEqual(hosted.getpixel((130, 70)), desktop.getpixel((130, 70)))
        self.assertEqual(hosted.getpixel((130, 70))[3], desktop.getpixel((130, 70))[3])
        widget._panel_side = None
        self.assertEqual(widget._build_card_surface(260, 140).tobytes(), desktop.tobytes())

    def test_hosted_card_preserves_custom_color_image_and_opacity(self):
        widget = BaseDesktopWidget.__new__(BaseDesktopWidget)
        widget._panel_side, widget._card_bg_cache = 'left', None
        widget._get_effective_scale = Mock(return_value=1)
        options = {'bg_color': '#345678', 'opacity': .55}
        widget.get_cfg = lambda key, default=None: options.get(key, default)
        card = widget._build_card_surface(260, 140)
        self.assertEqual(card.getpixel((130, 70)), (52, 86, 120, int(255*.55)))
        with tempfile.TemporaryDirectory(dir=Path(__file__).parent) as directory:
            path = Path(directory)/'background.png'
            Image.new('RGB', (40, 40), (75, 50, 100)).save(path)
            options.update(bg_image=str(path), bg_image_dim=0)
            card = widget._build_card_surface(260, 140)
            self.assertEqual(card.getpixel((130, 70)), (75, 50, 100, int(255*.55)))

    def test_edge_guide_highlights_with_its_configured_color_and_reuses_its_surface(self):
        self.data['side_panels']['left']['enabled'] = True
        self.state.update(is_open=False, guide_win=Mock(), guide_hwnd=1)
        metrics = {'dpi_scale': 1, 'mon_left': 0, 'mon_top': 0, 'mon_right': 1920, 'mon_bottom': 1080}
        with patch('side_panels.user32.SetWindowPos'), patch('side_panels.update_layered_pil') as upload:
            self.panels._sync_guide('left', metrics)
            normal = upload.call_args.args[3]
            self.state['guide_hovered'] = True
            self.panels._sync_guide('left', metrics)
            highlighted = upload.call_args.args[3]
            self.panels._sync_guide('left', metrics)
            self.assertEqual(upload.call_count, 2)
            point = (normal.width//2, normal.height//2)
            self.assertEqual(normal.getpixel(point)[:3], highlighted.getpixel(point)[:3])
            self.assertGreater(highlighted.getpixel(point)[3], normal.getpixel(point)[3])

    def test_the_single_guide_uses_its_own_color_and_stays_connected_between_segments(self):
        cfg = self.data['side_panels']['left']
        cfg.update(enabled=True,guide_color='#123456',tabs=[
            dict(id='a',name='Uno',color='#ff0000',widgets=[]),
            dict(id='b',name='Dos',color='#00ff00',widgets=[])])
        self.state.update(is_open=False,guide_win=Mock(),guide_hwnd=1)
        metrics = {'dpi_scale':1,'mon_left':0,'mon_top':0,'mon_right':1920,'mon_bottom':1080}
        with patch('side_panels.user32.SetWindowPos'),patch('side_panels.update_layered_pil') as upload:
            self.panels._sync_guide('left',metrics)
            guide = upload.call_args.args[3]
            self.assertTrue(all(guide.getpixel((guide.width//2,y))[3] > 0 for y in range(guide.height)))
            self.assertEqual({pixel[:3] for pixel in guide.getdata() if pixel[3]}, {(18,52,86)})
            cfg['tabs'][0]['color'] = '#ffffff'
            self.panels._sync_guide('left',metrics)
            self.assertEqual(upload.call_count,1)
            cfg['guide_color'] = '#abcdef'
            self.panels._sync_guide('left',metrics)
            self.assertEqual(upload.call_count,2)
            guide = upload.call_args.args[3]
            self.assertEqual(guide.getpixel((guide.width//2,guide.height//4))[:3],(171,205,239))
            self.assertEqual(cfg['tabs'][0]['color'],'#ffffff')

    def test_scrolling_reuses_visible_widget_pixels_and_cleans_up_when_closed(self):
        with tempfile.TemporaryDirectory(dir=Path(__file__).parent) as directory:
            config = ConfigManager(str(Path(directory)/'config.json'))
            for options in config.data['widgets'].values():
                options['enabled'] = False
            config.data['side_panels']['left'].update(enabled=True, widgets=['clock', 'todo_list', 'battery'])
            config.data['side_panels']['right']['enabled'] = False
            config.save()
            root = tk.Tk()
            root.withdraw()
            self.addCleanup(root.destroy)
            metrics = window_utils.get_screen_metrics(point=(0, 0))
            metrics.update(work_left=-4000, work_right=-2080, work_top=-4000, work_bottom=-3200,
                           work_w=1920, work_h=800, dpi_scale=1)
            with patch('side_panels.get_screen_metrics', side_effect=lambda *args, **kwargs: metrics), \
                 patch.object(SidePanelController, '_sync_guide'):
                manager = DesktopWidgetManager(root, config)
                self.addCleanup(manager.close)
                panels = manager.side_panels
                panels.open_panel('left', animate=False)
                state = panels._panels['left']
                metrics['work_bottom'] = metrics['work_top']+state['header_h']+2*state['pad_y']+state['content_h']-40
                panels._layout_open_panel('left')
                todo = manager.widgets['todo_list']
                surface = window_utils._surface_cache[todo.top_hwnd]
                before = todo._panel_rect
                with patch.object(todo, '_render', wraps=todo._render) as redraw:
                    panels._on_drawer_wheel('left', SimpleNamespace(delta=-120))
                    left, top, right, bottom = state['scroll_thumb_rect']
                    x, y = (left+right)/2, (top+bottom)/2
                    event = SimpleNamespace(x=x, y=y, y_root=state['drawer_rect'][1]+y)
                    panels._on_drawer_click('left', event)
                    self.assertIs(root.grab_current(), state['drawer_canvas'])
                    event.y_root += 50
                    panels._on_drawer_drag('left', event)
                    panels._on_drawer_release('left', event)
                    self.assertIsNone(root.grab_current())
                    redraw.assert_not_called()
                self.assertNotEqual(before, todo._panel_rect)
                self.assertIs(window_utils._surface_cache[todo.top_hwnd], surface)
                panels.close_panel('left', animate=False)
                self.assertFalse(state['widget_layout'])
                self.assertNotIn(todo.top_hwnd, window_utils._surface_cache)


if __name__ == '__main__':
    unittest.main()
