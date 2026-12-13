from pathlib import Path
import sys
import tkinter as tk
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from PIL import Image, ImageTk
import win32con
import win32gui
import desktop_drag_preview as preview_module
from desktop_drag_preview import DragPreview
from desktop_folder_groups import DesktopFolderGroups
import window_utils


class DragPreviewTests(unittest.TestCase):
    def test_preview_moves_without_pixel_uploads_or_stealing_focus(self):
        foreground = win32gui.GetForegroundWindow()
        source = Image.new('RGBA', (48, 48), (20, 60, 140, 255))
        with patch.object(preview_module, 'update_layered_pil', wraps=window_utils.update_layered_pil) as upload:
            preview = DragPreview([source], (-2000, -2000))
            self.addCleanup(preview.close)
            hwnd = preview.hwnd
            style = win32gui.GetWindowLong(hwnd, win32con.GWL_EXSTYLE)
            self.assertTrue(style & win32con.WS_EX_TRANSPARENT)
            self.assertTrue(style & win32con.WS_EX_NOACTIVATE)
            surface = window_utils._surface_cache[hwnd]
            for x in range(-1900, -1800):
                preview.move(x, -2100)
            self.assertIs(window_utils._surface_cache[hwnd], surface)
            self.assertEqual(upload.call_count, 1)
            self.assertEqual(win32gui.GetWindowRect(hwnd)[:2], (-1801-preview.offset[0], -2100-preview.offset[1]))
            preview.move(20, 20)
            self.assertNotEqual(win32gui.WindowFromPoint((20, 20)), hwnd)
            self.assertEqual(win32gui.GetForegroundWindow(), foreground)
            preview.close()
            preview.close()
            self.assertFalse(win32gui.IsWindow(hwnd))
            self.assertNotIn(hwnd, window_utils._surface_cache)

    def test_multiple_items_are_bounded_and_release_every_surface(self):
        images = [Image.new('RGBA', (384, 384), (index*40, 80, 170, 255)) for index in range(4)]
        initial = set(window_utils._surface_cache)
        for _ in range(20):
            preview = DragPreview(images, (-2000, -2000), count=50)
            self.addCleanup(preview.close)
            width, height = window_utils._surface_cache[preview.hwnd][:2]
            self.assertLessEqual(width, 122)
            self.assertLessEqual(height, 122)
            preview.close()
        self.assertEqual(set(window_utils._surface_cache), initial)

    def test_upload_failure_destroys_the_preview_window(self):
        created = []
        create_window = win32gui.CreateWindowEx

        def create_preview(*args):
            hwnd = create_window(*args)
            created.append(hwnd)
            return hwnd

        with patch.object(preview_module, 'update_layered_pil', return_value=False), \
             patch.object(preview_module.win32gui, 'CreateWindowEx', side_effect=create_preview):
            with self.assertRaises(OSError):
                DragPreview([Image.new('RGBA', (48, 48))], (-2000, -2000))
        self.assertEqual(len(created), 1)
        self.assertFalse(win32gui.IsWindow(created[0]))
        self.assertNotIn(created[0], window_utils._surface_cache)

    def test_group_uses_visible_thumbnails_without_modifying_its_cached_background(self):
        root = tk.Tk()
        root.withdraw()
        self.addCleanup(root.destroy)
        canvas = tk.Canvas(root)
        photo = ImageTk.PhotoImage(Image.new('RGBA', (16, 16), 'blue'), master=root)
        canvas.create_image(132, 112, image=photo, tags=('group-g',))
        controller = DesktopFolderGroups.__new__(DesktopFolderGroups)
        controller._get_group = Mock(return_value={'id': 'g', 'items': []})
        controller._group_style = Mock(return_value=('#263953', 0))
        appearance = ('classic', 0, False, '#7dd3fc', 1.2)
        controller._folder_appearance = Mock(return_value=appearance)
        controller.desktop_size = 64
        controller.tiles = {('group', 'g'): (canvas, (0, 0, 1920, 1080))}
        controller.group_bounds = {'g': (100, 80, 64, 64)}
        controller.icons = {('file', 16): photo}
        background = controller._folder_image(64, 64, '#263953', *appearance)
        result = controller._drag_icon('group', 'g')
        self.assertEqual(result.getpixel((32, 32)), (0, 0, 255, 255))
        self.assertIsNone(background.getbbox())


class DragRoutingTests(unittest.TestCase):
    def controller(self):
        controller = DesktopFolderGroups.__new__(DesktopFolderGroups)
        controller.lasso = controller.drag = controller.panel = None
        controller._drag_preview = None
        controller.root = None
        controller.collapse_on_release = False
        controller.object_selection, controller.desktop_selection = set(), {'sample.txt'}
        controller.press = (('file', 'sample.txt'), 10, 20)
        controller._cancel = controller._hide_tooltip = Mock()
        controller._selected_paths = Mock(return_value=('sample.txt',))
        controller._drag_icon = Mock(return_value=Image.new('RGBA', (48, 48), 'blue'))
        controller._drop_zone = controller._hit = Mock(return_value=None)
        controller._highlight_drop = controller._sync_z_order = controller._schedule_close = Mock()
        controller.surfaces = []
        return controller

    def test_native_file_drag_updates_and_cleans_preview_on_cancel_or_error(self):
        for fails in (False, True):
            with self.subTest(fails=fails):
                controller = self.controller()
                event = SimpleNamespace(widget=Mock(), x_root=40, y_root=50)

                def drag(paths, over_widget, external_info):
                    self.assertIsNotNone(controller._drag_preview)
                    over_widget(100, 110)
                    if fails:
                        raise OSError('simulated drag failure')
                    return None, False

                with patch('desktop_folder_groups.DragPreview') as preview, \
                     patch('desktop_folder_groups.drag_files', side_effect=drag), \
                     patch('desktop_folder_groups.win32api.GetKeyState', return_value=0), \
                     patch('desktop_folder_groups.win32gui.GetForegroundWindow', return_value=123), \
                     patch('desktop_folder_groups.messagebox.showerror') as error:
                    controller._drag_motion(event)
                    preview.return_value.move.assert_called_once_with(100, 110)
                    preview.return_value.close.assert_called_once()
                    self.assertEqual(error.call_count, int(fails))
                self.assertIsNone(controller._drag_preview)
                self.assertIsNone(controller.drag)

    def test_group_preview_follows_pointer_and_closes_before_drop(self):
        controller = self.controller()
        controller.object_selection, controller.desktop_selection = {('group', 'group')}, set()
        controller.press = (('group', 'group'), 10, 20)
        controller.drop_target = None
        controller.label_press = controller.toggle_on_release = None
        controller._paint_tile = Mock()
        order = []
        controller._drop = Mock(side_effect=lambda *_: order.append('drop'))
        event = SimpleNamespace(widget=Mock(), x_root=40, y_root=50)
        with patch('desktop_folder_groups.DragPreview') as preview:
            preview.return_value.close.side_effect = lambda: order.append('close')
            controller._drag_motion(event)
            event.x_root, event.y_root = 100, 110
            controller._drag_motion(event)
            preview.return_value.move.assert_called_once_with(100, 110)
            controller._release(event, panel=False)
            self.assertEqual(order, ['close', 'drop'])
            self.assertIsNone(controller._drag_preview)

    def test_escape_closes_preview_without_dropping(self):
        controller = self.controller()
        controller.drag = ('group', 'group')
        controller._drag_preview = preview = Mock()
        controller._focus_tile = controller._paint_tile = controller.close_panel = Mock()
        controller.drop_target = None
        controller._drop = Mock()
        controller._escape(SimpleNamespace(widget=Mock()))
        preview.close.assert_called_once()
        controller._drop.assert_not_called()
        self.assertIsNone(controller._drag_preview)
        self.assertIsNone(controller.drag)

    def test_mixed_selection_shows_all_selected_items_count(self):
        controller = self.controller()
        controller.object_selection = {('group', 'g')}
        controller.cells = [('file', 'sample.txt', 0, 0), ('group', 'g', 100, 0)]
        controller.press = (('group', 'g'), 10, 20)
        with patch('desktop_folder_groups.DragPreview') as preview:
            controller._drag_motion(SimpleNamespace(widget=Mock(), x_root=40, y_root=50))
            self.assertEqual(preview.call_args.kwargs['count'], 2)
            self.assertEqual(len(preview.call_args.args[0]), 2)
            self.assertEqual(controller.drag[0], 'desktop')
            controller._hide_drag_preview()

    def test_preview_failure_leaves_the_drag_active(self):
        controller = self.controller()
        controller.drag = ('group', 'group')
        controller._drag_preview = preview = Mock()
        preview.move.side_effect = OSError('simulated preview failure')
        with patch('builtins.print'):
            controller._move_drag_preview(100, 110)
        preview.close.assert_called_once()
        self.assertEqual(controller.drag, ('group', 'group'))
        self.assertIsNone(controller._drag_preview)


if __name__ == '__main__':
    unittest.main()
