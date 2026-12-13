import copy
from pathlib import Path
import sys
import tempfile
import tkinter as tk
from unittest.mock import Mock, patch
import unittest
from PIL import Image

sys.path.insert(0,str(Path(__file__).resolve().parents[1]))
from config import ConfigManager
from desktop_folder_groups import DesktopFolderGroups
from desktop_group_shell import file_identity, file_key
from dock_window import DockWindow
from group_flyout import GroupFlyout
import window_utils


class RenameTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(dir=Path(__file__).parent)
        self.addCleanup(self.temp.cleanup)
        self.directory = Path(self.temp.name)
        self.shortcut = self.directory/'Anterior.lnk'
        self.shortcut.write_bytes(b'shortcut content')
        self.config = ConfigManager(str(self.directory/'config.json'))
        self.config.set_items([
            dict(id='app',type='app',name='Anterior',target=str(self.shortcut),args='--example'),
            dict(id='group',type='group',name='Carpeta',items=[
                dict(id='child',type='app',name='Elemento',target=str(self.shortcut),icon_path='custom.png')])])

    def saved(self):
        return ConfigManager(self.config.config_path).get_items()

    def dock(self):
        dock = DockWindow.__new__(DockWindow)
        dock.root = None
        dock.config_mgr = self.config
        dock.items = self.config.get_items()
        dock.reload_items = Mock(side_effect=lambda:setattr(dock,'items',self.config.get_items()))
        dock._render_composite_dock = Mock()
        return dock

    def flyout(self):
        flyout = GroupFlyout.__new__(GroupFlyout)
        flyout.window = None
        flyout.config_mgr = self.config
        flyout.group_item = self.config.get_items()[1]
        flyout.on_group_modified = Mock(side_effect=self.config.save)
        flyout._render = Mock()
        return flyout

    def test_dock_refreshes_the_name_after_config_objects_are_replaced_during_the_dialog(self):
        dock = self.dock()
        item = dock.items[0]

        def dialog(*args,**kwargs):
            self.config.load()
            dock.items = self.config.get_items()
            self.config.set('appearance','base_icon_size',50)
            return 'Nombre nuevo áé'

        with patch('dock_window.ask_styled_text',side_effect=dialog):
            dock._rename_item(item)
        self.assertEqual(self.saved()[0]['name'],'Nombre nuevo áé')
        self.assertEqual(dock.items[0]['name'],'Nombre nuevo áé')
        dock.reload_items.assert_called_once()
        dock._render_composite_dock.assert_called_once()
        self.assertTrue(self.shortcut.exists())
        self.assertEqual(self.shortcut.read_bytes(),b'shortcut content')

    def test_native_dock_dialog_saves_the_entered_name_and_refreshes_its_tooltip(self):
        for options in self.config.data['widgets'].values():
            options['enabled'] = False
        metrics = window_utils.get_screen_metrics(point=(0,0))
        metrics.update(work_left=-4000,work_right=-2080,work_top=-4000,work_bottom=-2920,
                       mon_left=-4000,mon_right=-2080,mon_top=-4000,mon_bottom=-2920,
                       work_w=1920,work_h=1080,dpi_scale=1,dpi=96)
        with patch.object(DockWindow,'_collect_open_windows',return_value=(set(),[],[])), \
             patch('dock_window.get_screen_metrics',return_value=metrics), \
             patch('window_utils.get_screen_metrics',return_value=metrics), \
             patch('dock_window.icon_extractor.get_or_create_icon',side_effect=lambda *a,**k:Image.new('RGBA',(64,64),'#38bdf8')), \
             patch('window_utils.force_window_foreground'):
            dock = DockWindow(self.config)
            errors = []
            dock.root.report_callback_exception = lambda *args:errors.append(args)
            try:
                def submit():
                    dialog = next(child for child in dock.root.winfo_children() if isinstance(child,tk.Toplevel))
                    entry = next(child for child in dialog.winfo_children() if isinstance(child,tk.Entry))
                    entry.delete(0,tk.END)
                    entry.insert(0,'Nombre actualizado ñ')
                    canvas = next(child for child in dialog.winfo_children() if isinstance(child,tk.Canvas))
                    width,height = dialog.winfo_width(),dialog.winfo_height()
                    canvas.event_generate('<Button-1>',x=round(width*(1-69/430)),y=round(height*(1-34/184)))

                timeout = dock.root.after(2000,lambda:[child.destroy() for child in dock.root.winfo_children() if isinstance(child,tk.Toplevel)])
                dock.root.after(60,submit)
                dock._rename_item(dock.items[0])
                dock.root.after_cancel(timeout)
                self.assertFalse(errors,errors)
                self.assertEqual(self.saved()[0]['name'],'Nombre actualizado ñ')
                self.assertEqual(dock.items[0]['name'],'Nombre actualizado ñ')
                dock.hovered_index = 0
                with patch.object(dock,'_draw_tooltip_label',wraps=dock._draw_tooltip_label) as tooltip:
                    dock._render_composite_dock()
                    self.assertIn('Nombre actualizado ñ',[call.args[1] for call in tooltip.call_args_list])
            finally:
                dock.close()

    def test_dock_group_and_child_names_persist_after_config_saves(self):
        for child in (True,False):
            with self.subTest(child=child):
                flyout = self.flyout()
                selected = flyout.group_item['items'][0] if child else flyout.group_item
                self.config.set('appearance','icon_spacing',12)
                external = ConfigManager(self.config.config_path)
                external.update_item('app',{'args':'--external'})
                with patch('group_flyout.ask_styled_text',return_value='Renombrado'):
                    if child:
                        flyout._rename_child(selected)
                    else:
                        flyout._rename_group()
                group = self.saved()[1]
                self.assertEqual((group['items'][0] if child else group)['name'],'Renombrado')
                self.assertEqual((flyout.group_item['items'][0] if child else flyout.group_item)['name'],'Renombrado')
                self.assertEqual(group['items'][0]['icon_path'],'custom.png')
                self.assertEqual(self.saved()[0]['args'],'--external')

    def test_cancel_and_deleted_items_do_not_change_or_restore_items(self):
        dock = self.dock()
        before = copy.deepcopy(self.saved())
        with patch('dock_window.ask_styled_text',return_value=None):
            dock._rename_item(dock.items[0])
        self.assertEqual(self.saved(),before)

        def remove(*args,**kwargs):
            self.config.remove_item('app')
            return 'Nuevo'

        with patch('dock_window.ask_styled_text',side_effect=remove), patch('dock_window.messagebox.showerror') as error:
            dock._rename_item(dock.items[0])
        error.assert_called_once()
        self.assertNotIn('app',[item['id'] for item in self.saved()])

    def test_config_renames_by_id_and_supports_legacy_children(self):
        items = self.config.get_items()
        group = items[1]
        group['children'] = group.pop('items')
        self.config.set_items([group,items[0]])
        self.config.rename_item('child','Hijo nuevo',group_id='group')
        self.config.rename_item('app','Acceso nuevo')
        self.assertEqual(self.saved()[0]['children'][0]['name'],'Hijo nuevo')
        self.assertEqual(self.saved()[1]['name'],'Acceso nuevo')
        self.assertEqual(self.saved()[1]['target'],str(self.shortcut))

    def controller(self):
        ctrl = DesktopFolderGroups.__new__(DesktopFolderGroups)
        ctrl.root = None
        ctrl.config = self.config
        identity = file_identity(str(self.shortcut))
        ctrl.groups = [dict(id='desktop-group',name='Grupo',items=[dict(path=str(self.shortcut),id=identity)])]
        ctrl.positions = {file_key(str(self.shortcut)):[24,48]}
        self.config.update_widget('desktop_groups',dict(groups=ctrl.groups,positions=ctrl.positions,
            custom_icons={file_key(str(self.shortcut)):'custom.ico'},show_extensions=False))
        ctrl.focus = ('file',str(self.shortcut))
        ctrl.desktop_selection = {str(self.shortcut)}
        ctrl.panel_selection = {str(self.shortcut)}
        ctrl.items = [str(self.shortcut)]
        ctrl.entries = {}
        ctrl.group = None
        ctrl.z_order = {}
        ctrl._draw_desktop = Mock()
        ctrl._refresh_panel = Mock()
        ctrl._schedule_close = Mock()
        ctrl.rename_target = None
        return ctrl,identity

    def test_desktop_and_group_file_rename_keep_shortcut_extension_and_organization(self):
        ctrl,identity = self.controller()
        ctrl.rename_state = dict(window=Mock(),text=Mock(),kind='file',key=str(self.shortcut),
                                 suffix='.lnk',identity=identity,busy=False)
        ctrl.rename_state['text'].get.return_value = 'Nuevo acceso'
        ctrl._finish_rename()
        renamed = self.directory/'Nuevo acceso.lnk'
        self.assertTrue(renamed.exists())
        self.assertFalse(self.shortcut.exists())
        self.assertEqual(renamed.read_bytes(),b'shortcut content')
        options = ConfigManager(self.config.config_path).data['widgets']['desktop_groups']
        self.assertEqual(options['groups'][0]['items'][0]['path'],str(renamed))
        self.assertEqual(options['positions'][file_key(str(renamed))],[24,48])
        self.assertEqual(options['custom_icons'][file_key(str(renamed))],'custom.ico')
        self.assertIn(str(renamed),ctrl.desktop_selection)
        self.assertIn(str(renamed),ctrl.panel_selection)

    def test_desktop_group_title_persists_and_file_collisions_do_not_overwrite(self):
        ctrl,identity = self.controller()
        ctrl.rename_state = dict(window=Mock(),text=Mock(),kind='group',key='desktop-group',busy=False)
        ctrl.rename_state['text'].get.return_value = 'Grupo nuevo'
        ctrl._finish_rename()
        self.assertEqual(ConfigManager(self.config.config_path).get_widget('desktop_groups','groups')[0]['name'],'Grupo nuevo')
        target = self.directory/'Ocupado.lnk'
        target.write_bytes(b'existing')
        with self.assertRaises(FileExistsError):
            ctrl._apply_rename(str(self.shortcut),target.name,identity)
        self.assertEqual(self.shortcut.read_bytes(),b'shortcut content')
        self.assertEqual(target.read_bytes(),b'existing')


if __name__ == '__main__':
    unittest.main()
