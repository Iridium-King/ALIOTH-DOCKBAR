import copy
from pathlib import Path
import sys
import tempfile
import tkinter as tk
from types import SimpleNamespace
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from config import ConfigManager, DEFAULT_CONFIG, side_panel_tabs
from desktop_folder_groups import DesktopFolderGroups
from desktop_widgets import DesktopWidgetManager
from side_panels import SidePanelController
from window_utils import get_screen_metrics, resolve_styled_font
import window_utils


def tabs():
    return [dict(id='work', name='Trabajo', color='#38bdf8', start_pct=10, end_pct=45, widgets=['todo_list']),
            dict(id='time', name='Tiempo', color='#a78bfa', start_pct=55, end_pct=90, widgets=['stopwatch', 'world_clock'])]


class PanelTabConfigTests(unittest.TestCase):
    def test_legacy_panel_keeps_its_widgets_and_edge_zone(self):
        cfg = dict(widgets=['clock', 'notes'], act_start_pct=25, act_end_pct=65, guide_color='#123456')
        tab = side_panel_tabs(cfg)[0]
        self.assertEqual(tab['widgets'],['clock','notes'])
        self.assertEqual((cfg['act_start_pct'],cfg['act_end_pct']),(25,65))
        self.assertEqual(tab['color'],'#38bdf8')
        self.assertNotIn('tabs', cfg)

    def test_tabs_are_exclusive_and_legacy_individual_zones_are_discarded(self):
        panels = copy.deepcopy(DEFAULT_CONFIG['side_panels'])
        ConfigManager._apply_side_panel(panels, 'right', {'tabs': tabs()})
        ConfigManager._apply_side_panel(panels, 'left', {'tabs': [dict(id='one', name='Uno', start_pct=20, end_pct=80, widgets=['todo_list'])]})
        self.assertNotIn('todo_list', panels['right']['widgets'])
        self.assertFalse(panels['right']['tabs'][0]['widgets'])
        overlap = tabs()
        overlap[1]['start_pct'] = 30
        ConfigManager._apply_side_panel(panels,'right',{'tabs':overlap})
        self.assertEqual((panels['right']['act_start_pct'],panels['right']['act_end_pct']),(20,80))
        self.assertEqual([tab['id'] for tab in panels['right']['tabs']],['work','time'])
        for tab in panels['right']['tabs']:
            self.assertNotIn('start_pct',tab)
            self.assertNotIn('end_pct',tab)

    def test_tooltip_details_keep_their_size_when_the_title_size_changes_and_have_no_border(self):
        widget = DesktopFolderGroups.__new__(DesktopFolderGroups)
        for size in (11, 30):
            with patch('desktop_folder_groups.resolve_styled_font', wraps=resolve_styled_font) as fonts:
                style = (resolve_styled_font('Segoe UI', size), size, (16, 18, 26), (255, 255, 255), .9)
                image = widget._shortcut_tooltip_image('Documento', ('C:/Carpeta/Documento.pdf', '12/12/2026 12:00'), style, 600)
                self.assertEqual([call.args[1] for call in fonts.call_args_list], [16, 15, 12])
                self.assertEqual(image.getpixel((image.width//2, 0)), (16, 18, 26, 230))


class PanelTabWindowTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(dir=Path(__file__).parent)
        self.addCleanup(self.temp.cleanup)
        self.config = ConfigManager(str(Path(self.temp.name)/'config.json'))
        for widget in self.config.data['widgets'].values():
            widget['enabled'] = False
        self.config.data['side_panels']['right'].update(enabled=True, tabs=tabs(), panel_width=400)
        self.config.data['side_panels']['left']['enabled'] = False
        self.config.save()
        self.root = tk.Tk()
        self.root.withdraw()
        self.addCleanup(self.root.destroy)
        self.metrics = get_screen_metrics(point=(0, 0))
        self.metrics.update(work_left=-4000, work_right=-2080, work_top=-4000, work_bottom=-3200,
                            mon_left=-4000, mon_right=-2080, mon_top=-4000, mon_bottom=-3200,
                            work_w=1920, work_h=800, dpi_scale=1)
        for target, options in [('side_panels.get_screen_metrics', {'return_value': self.metrics}),
                                ('side_panels.SidePanelController._sync_guide', {})]:
            patcher = patch(target, **options)
            patcher.start()
            self.addCleanup(patcher.stop)
        self.manager = DesktopWidgetManager(self.root, self.config)
        self.addCleanup(self.manager.close)
        self.panels = self.manager.side_panels

    def test_screen_edge_opens_its_tab_and_interior_hover_does_not_switch(self):
        side = 'right'
        x, top = self.metrics['mon_right']-2, self.metrics['mon_top']
        self.assertIsNone(self.panels._tab_at_edge(side, self.metrics, x-80, top+560))
        self.assertEqual(self.panels._tab_at_edge(side, self.metrics, x, top+160), 'work')
        self.assertEqual(self.panels._tab_at_edge(side, self.metrics, x, top+560), 'time')
        self.assertEqual(self.panels._tab_at_edge(side, self.metrics, x, top+400),'time')
        self.assertIsNone(self.panels._tab_at_edge(side,self.metrics,x,top+100))

        def cursor(pointer):
            pointer._obj.x, pointer._obj.y = x, top+560
            return True

        self.config.data['side_panels']['right']['open_delay_ms'] = 0
        with patch('side_panels.user32.GetCursorPos', side_effect=cursor), patch('side_panels.user32.GetAsyncKeyState', return_value=0):
            self.root.after_cancel(self.panels._poll_job)
            self.panels._poll_cursor()
        state = self.panels._panels[side]
        self.assertTrue(state['is_open'])
        self.assertEqual(state['active_tab'], 'time')
        self.assertEqual(state['widgets_hosted'], ['stopwatch', 'world_clock'])
        self.assertFalse(self.manager.widgets.is_instantiated('todo_list'))
        jobs = self.root.tk.call('after', 'info')
        cursor_jobs = [job for job in jobs if '_poll_cursor' in str(self.root.tk.call('after', 'info', job))]
        self.assertEqual(len(cursor_jobs), 1)

    def test_one_zone_is_divided_equally_without_gaps_as_tabs_are_added_or_removed(self):
        for side in ('left','right'):
            for count in (1,2,3,8,2):
                self.config.data['side_panels'][side].update(act_start_pct=13,act_end_pct=86,
                    tabs=[dict(id=str(i),name=str(i),color='#ff0000',widgets=[]) for i in range(count)])
                zones = self.panels._activation_zones(side,self.metrics)
                height = self.metrics['mon_bottom']-self.metrics['mon_top']
                first = self.metrics['mon_top']+round(height*.13)
                last = self.metrics['mon_top']+round(height*.86)
                self.assertEqual(zones[0][1][1],first)
                self.assertEqual(zones[-1][1][3],last)
                lengths = [rect[3]-rect[1] for _,rect in zones]
                self.assertLessEqual(max(lengths)-min(lengths),1)
                for (tab,rect),next_zone in zip(zones,zones[1:]+[None]):
                    self.assertEqual(self.panels._tab_at_edge(side,self.metrics,rect[0],(rect[1]+rect[3])//2),tab['id'])
                    if next_zone:
                        self.assertEqual(rect[3],next_zone[1][1])

    def test_switching_tabs_releases_surfaces_keeps_stopwatch_state_and_blocks_unfinished_edits(self):
        self.panels.open_panel('right', animate=False, tab_id='time')
        timer = self.manager.widgets['stopwatch']
        timer.timer.accumulated = 12
        self.assertTrue(self.panels.switch_tab('right', 'work'))
        self.assertTrue(timer._panel_sleeping)
        self.assertIsNone(timer.update_job)
        self.assertNotIn(timer.top_hwnd, window_utils._surface_cache)
        todo = self.manager.widgets['todo_list']
        todo._open_new_task_modal()
        self.assertFalse(self.panels.switch_tab('right', 'time'))
        self.assertEqual(self.panels._panels['right']['active_tab'], 'work')
        todo._finish_inline_task()
        self.assertTrue(self.panels.switch_tab('right', 'time'))
        self.assertEqual(timer.timer.elapsed(), 12)
        rect, _ = self.panels._panels['right']['tab_rects'][0]
        self.panels._on_drawer_click('right', SimpleNamespace(x=(rect[0]+rect[2])/2, y=(rect[1]+rect[3])/2))
        self.assertEqual(self.panels._panels['right']['active_tab'], 'work')

    def test_todo_add_button_is_after_the_last_task_and_remains_reachable_when_scrolled(self):
        self.panels.open_panel('right', animate=False, tab_id='work')
        todo = self.manager.widgets['todo_list']
        _, last_y, _ = todo._visible_row_spans[-1]
        left, top, right, bottom = todo.add_btn_rect
        self.assertGreaterEqual(top, last_y)
        self.assertGreater(left, todo.win_w/2)
        self.assertLessEqual(bottom, todo.win_h)
        self.assertLessEqual(right-left, 30*todo._get_effective_scale())
        todo._on_canvas_click(SimpleNamespace(x=(left+right)/2, y=(top+bottom)/2, state=0))
        self.assertIsNotNone(todo._inline_editor)
        self.assertEqual(todo._visible_row_spans[-1][2], todo._inline_task_id)
        todo._finish_inline_task()
        notebooks, notebook = todo._get_active_notebook()
        notebook['tasks'] = [dict(id=str(i), text='Tarea '+str(i), done=False) for i in range(25)]
        todo._save_notebooks(notebooks)
        todo._render()
        self.assertEqual(todo.add_btn_rect, (0, 0, 0, 0))
        todo.scroll_offset = 24
        todo._render()
        self.assertGreater(todo.add_btn_rect[2], todo.add_btn_rect[0])
        self.assertGreaterEqual(todo.add_btn_rect[1], todo._visible_row_spans[-1][1])

    def test_new_task_stays_after_last_pending_task_in_a_scrolled_notebook(self):
        self.panels.open_panel('right', animate=False, tab_id='work')
        todo = self.manager.widgets['todo_list']
        notebooks, notebook = todo._get_active_notebook()
        notebook['tasks'] = [dict(id=str(i), text=f'Tarea {i}', done=i == 23) for i in range(25)]
        todo._save_notebooks(notebooks)
        todo.set_cfg('show_completed', True)
        todo._open_new_task_modal()
        task_id = todo._inline_task_id
        self.assertEqual([row[2] for row in todo._visible_row_spans[-2:]], ['24', task_id])
        todo._inline_editor.replace_selection('Nueva tarea')
        self.assertTrue(todo._finish_inline_task())
        self.assertEqual(todo._visible_row_spans[-1][2], task_id)
        stored = ConfigManager(self.config.config_path).get_widget('todo_list', 'notebooks')
        tasks = next(nb['tasks'] for nb in stored if nb['id'] == notebook['id'])
        self.assertEqual([t['id'] for t in tasks], [str(i) for i in range(25)] + [task_id])
        self.assertEqual(tasks[-1]['text'], 'Nueva tarea')


if __name__ == '__main__':
    unittest.main()
