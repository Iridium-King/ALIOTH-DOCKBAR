from pathlib import Path
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch
import uuid

sys.path.insert(0,str(Path(__file__).resolve().parents[1]))
from config import ConfigManager
from desktop_widgets import DesktopWidgetManager
from dock_window import DockWindow
from local_state import create_instance_mutex
from widget_runtime import WidgetRuntime
import window_utils


class ShutdownTests(unittest.TestCase):
    def test_other_widgets_are_hidden_when_panel_cleanup_raises(self):
        manager = DesktopWidgetManager.__new__(DesktopWidgetManager)
        manager._close_folder_groups = Mock()
        manager.side_panels = SimpleNamespace(close=Mock(side_effect=RuntimeError('panel failure')))
        background = SimpleNamespace(hide=Mock())
        card = SimpleNamespace(hide=Mock())
        manager.widgets = SimpleNamespace(instantiated_values=lambda:[background,card])
        with patch('builtins.print'):
            manager.close()
        manager._close_folder_groups.assert_called_once()
        background.hide.assert_called_once_with(animate=False)
        card.hide.assert_called_once_with(animate=False)

    def test_runtime_releases_its_mutex_when_manager_cleanup_raises(self):
        runtime = WidgetRuntime.__new__(WidgetRuntime)
        runtime.active = True
        runtime.root = Mock()
        runtime.job = 'watch-job'
        runtime.manager = SimpleNamespace(close=Mock(side_effect=RuntimeError('manager failure')))
        runtime.mutex = 123
        with patch('widget_runtime.close_instance_mutex') as release:
            with self.assertRaises(RuntimeError):
                runtime.close()
            release.assert_called_once_with(123)
        self.assertFalse(runtime.active)
        self.assertIsNone(runtime.manager)
        self.assertIsNone(runtime.job)
        self.assertIsNone(runtime.mutex)

    def test_dock_exits_once_even_when_resource_cleanup_raises(self):
        dock = DockWindow.__new__(DockWindow)
        dock.root = Mock()
        dock._close_resources = Mock(side_effect=RuntimeError('cleanup failure'))
        with patch('builtins.print'):
            dock.close()
            dock.close()
        self.assertTrue(dock.user_wants_exit)
        dock._close_resources.assert_called_once()
        dock.root.quit.assert_called_once()
        dock.root.destroy.assert_called_once()

    def test_main_exits_with_background_without_canvas_and_open_side_panel(self):
        output,errors = sys.stdout,sys.stderr
        try:
            import main
        finally:
            sys.stdout,sys.stderr = output,errors
        import settings_server
        created,backgrounds,runtimes,callback_errors = [],[],[],[]

        class Background:
            is_desktop_background = True
            widget_id = 'desktop_wallpaper'
            window = top_hwnd = None
            is_dragging = is_resizing = False

            def __init__(self,root,config,on_open_settings=None):
                self.visible = False
                self.hide_count = 0
                backgrounds.append(self)

            def is_enabled(self):
                return True

            def is_active(self):
                return self.visible

            def show(self):
                self.visible = True
                return True

            def ensure_attached(self):
                pass

            def hide(self,animate=False):
                self.visible = False
                self.hide_count += 1

        metrics = window_utils.get_screen_metrics(point=(0,0))
        metrics.update(work_left=-4000,work_right=-2080,work_top=-4000,work_bottom=-3200,
                       mon_left=-4000,mon_right=-2080,mon_top=-4000,mon_bottom=-3200,
                       work_w=1920,work_h=800,dpi_scale=1,dpi=96)
        with tempfile.TemporaryDirectory(dir=Path(__file__).parent) as directory:
            config = ConfigManager(str(Path(directory)/'config.json'))
            config.data['general'].update(start_with_windows=False,media_capsule_enabled=False)
            for widget in config.data['widgets'].values():
                widget['enabled'] = False
            config.data['widgets']['desktop_wallpaper']['enabled'] = True
            config.data['side_panels']['right'].update(enabled=True,widgets=['stopwatch','world_clock'])
            config.save()

            def make_runtime(*args,**kwargs):
                runtime = WidgetRuntime(*args,**kwargs)
                runtimes.append(runtime)
                return runtime

            def make_dock(*args,**kwargs):
                dock = DockWindow(*args,**kwargs)
                created.append(dock)
                dock.root.report_callback_exception = lambda *args:callback_errors.append(args)
                destroy = dock.root.destroy

                def overdue():
                    callback_errors.append('Salida bloqueada')
                    dock.root.quit()
                    dock.root.destroy()

                watchdog = dock.root.after(3000,overdue)

                def finish_destroy():
                    dock.root.after_cancel(watchdog)
                    destroy()

                dock.root.destroy = finish_destroy

                def show_panel():
                    runtimes[0].manager.side_panels.open_panel('right',animate=False)
                    self.assertTrue(runtimes[0].manager.side_panels._wheel_bindings)

                dock.root.after(180,show_panel)
                dock.root.after(450,dock.close)
                return dock

            unique = 'Local\\AliothShutdownTest_'+uuid.uuid4().hex
            with patch('config.ConfigManager',return_value=config), \
                 patch('dock_window.DockWindow',side_effect=make_dock), \
                 patch('widget_runtime.WidgetRuntime',side_effect=make_runtime), \
                 patch('desktop_widgets._create_wallpaper_widget',side_effect=Background), \
                 patch.object(DockWindow,'_collect_open_windows',return_value=(set(),[],[])), \
                 patch('dock_window.get_screen_metrics',return_value=metrics), \
                 patch('side_panels.get_screen_metrics',return_value=metrics), \
                 patch('hotkey_manager.GlobalHotkeyManager'), \
                 patch.object(settings_server,'SERVER_PORT',0), \
                 patch('main.create_stop_event',return_value=None), \
                 patch('widget_runtime.create_instance_mutex',side_effect=lambda _:create_instance_mutex(unique)):
                self.assertTrue(main.run_dock())
            self.assertFalse(callback_errors,callback_errors)
            self.assertEqual(len(backgrounds),1)
            self.assertFalse(hasattr(backgrounds[0],'canvas'))
            self.assertEqual(backgrounds[0].hide_count,1)
            self.assertFalse(backgrounds[0].visible)
            self.assertFalse(runtimes[0].active)
            self.assertIsNone(runtimes[0].manager)
            self.assertIsNone(runtimes[0].mutex)
            self.assertIsNone(settings_server._server_instance)
            self.assertFalse(created[0].root.tk.call('after','info'))
            self.assertNotIn(created[0].hwnd,window_utils._surface_cache)


if __name__ == '__main__':
    unittest.main()
