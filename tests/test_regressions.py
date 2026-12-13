import copy
from concurrent.futures import ThreadPoolExecutor
import http.client
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from unittest.mock import Mock, patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import config
import local_state
import settings_server as api
import todo_store
import window_utils


class StateTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(dir=Path(__file__).parent)
        self.addCleanup(self.temp.cleanup)
        self.config_path = os.path.join(self.temp.name, 'config.json')
        self.inbox = os.path.join(self.temp.name, 'todo_inbox.json')
        self.manager = config.ConfigManager(self.config_path)
        todo = self.manager.data['widgets']['todo_list']
        todo['tasks'] = []
        todo['notebooks'] = [{'id': 'nb_general', 'name': 'General', 'color': '#3b82f6', 'tasks': []}]
        todo['active_notebook_id'] = 'nb_general'
        self.manager.save()

    def test_unreadable_config_is_never_replaced(self):
        Path(self.config_path).write_text('{broken', encoding='utf8')
        with self.assertRaises(ValueError):
            config.ConfigManager(self.config_path)
        self.manager.data['general']['position'] = 'top'
        with self.assertRaises(ValueError):
            self.manager.save()
        self.assertEqual(Path(self.config_path).read_text(), '{broken')

    def test_two_editors_preserve_changes_and_unknown_settings(self):
        second = config.ConfigManager(self.config_path)
        self.manager.set_widget('clock', 'x', 10)
        second.set_widget('clock', 'y', 20)
        self.manager.data['custom_feature'] = {'value': 42}
        self.manager.save()
        data = self.manager.load()
        self.assertEqual((data['widgets']['clock']['x'], data['widgets']['clock']['y']), (10, 20))
        self.assertEqual(data['custom_feature'], {'value': 42})

    def test_reload_preserves_pending_local_changes(self):
        self.manager.data['appearance']['bg_color'] = '#123456'
        other = config.ConfigManager(self.config_path)
        other.set_widget('clock', 'x', 123)
        self.manager.load()
        self.manager.save()
        data = self.manager.load()
        self.assertEqual(data['appearance']['bg_color'], '#123456')
        self.assertEqual(data['widgets']['clock']['x'], 123)

    def test_global_group_transparency_updates_custom_groups_without_changing_content(self):
        groups = [
            {'id': 'one', 'name': 'Uno', 'items': [{'path': 'report.pdf'}],
             'background_opacity': .9, 'background_color': '#123456', 'pos': [20, 40], 'view': 'grid'},
            {'id': 'two', 'name': 'Dos', 'items': [], 'background_opacity': .2},
        ]
        self.manager.update_widget('desktop_groups', {
            'groups': groups, 'overflow_view': {'background_opacity': .8, 'view': 'list'},
        })
        self.manager.apply_settings({'widgets': {'desktop_groups': {'group_background_opacity': .35}}})
        actual = self.manager.load()['widgets']['desktop_groups']
        self.assertEqual(actual['group_background_opacity'], .35)
        self.assertEqual(actual['groups'], [
            {key: value for key, value in group.items() if key != 'background_opacity'} for group in groups
        ])
        self.assertEqual(actual['overflow_view'], {'view': 'list'})
        custom = copy.deepcopy(actual['groups'])
        custom[0]['background_opacity'] = .7
        self.manager.update_widget('desktop_groups', {'groups': custom})
        self.assertEqual(self.manager.get_widget('desktop_groups', 'groups')[0]['background_opacity'], .7)
        self.manager.apply_settings({'widgets': {'desktop_groups': {'group_background_opacity': .35}}})
        self.assertNotIn('background_opacity', self.manager.get_widget('desktop_groups', 'groups')[0])

    def test_global_group_changes_preserve_external_edits_and_other_overrides(self):
        groups = [{'id': 'one', 'name': 'Uno', 'items': [], 'background_color': '#112233',
                   'background_opacity': .6, 'desktop_size': 96, 'icon_size': 48}]
        self.manager.update_widget('desktop_groups', {'groups': groups})
        other = config.ConfigManager(self.config_path)
        latest = copy.deepcopy(groups)
        latest[0]['name'] = 'Nombre actualizado'
        latest[0]['items'] = [{'path': 'new.pdf'}]
        latest.append({'id': 'two', 'name': 'Dos', 'items': [], 'background_color': '#334455'})
        other.update_widget('desktop_groups', {'groups': latest})
        self.manager.update_widget('desktop_groups', {
            'groups': groups, 'group_background_color': '#abcdef', 'desktop_icon_size': 48,
        })
        actual = config.ConfigManager(self.config_path).get_widget('desktop_groups', 'groups')
        self.assertEqual([group['name'] for group in actual], ['Nombre actualizado', 'Dos'])
        self.assertEqual(actual[0]['items'], [{'path': 'new.pdf'}])
        self.assertTrue(all('background_color' not in group and 'desktop_size' not in group for group in actual))
        self.assertEqual(actual[0]['background_opacity'], .6)
        self.assertEqual(actual[0]['icon_size'], 48)
        other.update_widget('desktop_groups', {'item_layers': {'group:one': 'front', 'file.pdf': 'front'}})
        self.manager.update_widget('desktop_groups', {'icon_layer': 'back'})
        self.assertEqual(self.manager.get_widget('desktop_groups', 'item_layers'), {'file.pdf': 'front'})

    def test_open_group_refreshes_after_global_change_and_reapplying_same_value(self):
        import desktop_folder_groups as desktop

        groups = [{'id': 'one', 'name': 'Uno', 'items': [], 'background_opacity': .8}]
        self.manager.update_widget('desktop_groups', {'groups': groups})
        controller = desktop.DesktopFolderGroups.__new__(desktop.DesktopFolderGroups)
        controller.config, controller.groups = self.manager, copy.deepcopy(groups)
        controller.desktop, controller.recovery = 123, Mock()
        controller.last_tick = time.monotonic()
        controller.drag = controller.lasso = controller.rename_state = controller.animate_job = controller.external_drag = None
        controller.desktop_options = None
        area = (0, 0, 1920, 1080)
        controller.surfaces = [(area, None, None)]
        controller._monitor_areas = Mock(return_value=(area,))
        controller._sync_appearance = Mock(return_value=False)
        controller._folder_appearance = Mock(return_value=())
        controller._draw_desktop = Mock()
        controller._refresh_panel = Mock()
        controller._layout_panel = Mock()
        controller._refresh_tooltip = controller._sync_z_order = Mock()
        controller.watches, controller.recheck_desktop_at = [], 0
        controller.folder_watch, controller.group, controller.folder, controller.menu_open = None, 'one', None, False
        with patch.object(desktop, 'desktop_icon_window', return_value=123):
            controller.tick(set())
            self.manager.apply_settings({'widgets': {'desktop_groups': {'group_background_opacity': 1.0}}})
            controller.tick(set())
            controller._refresh_panel.assert_called_once()
            self.assertEqual(controller._group_style(controller.groups[0])[1], 1.0)
            controller.folder = 'nested'
            self.manager.apply_settings({'widgets': {'desktop_groups': {'group_background_opacity': .4}}})
            controller.tick(set())
            controller._layout_panel.assert_called_once()
            self.assertEqual(controller._group_style(controller.groups[0])[1], .4)

    def test_concurrent_reload_and_writes_preserve_all_keys(self):
        def write(index):
            self.manager.set('test_fields', str(index), index)
            self.manager.load()
        with ThreadPoolExecutor(max_workers=4) as pool:
            list(pool.map(write, range(20)))
        self.assertEqual(self.manager.load()['test_fields'], {str(i): i for i in range(20)})

    def test_modal_save_keeps_new_tasks_and_external_edits(self):
        first = todo_store.add_task('Original', config_path=self.config_path)['task']
        data = self.manager.load()
        before = copy.deepcopy(data['widgets']['todo_list']['notebooks'])
        local = copy.deepcopy(before)
        for notebook in local:
            for task in notebook['tasks']:
                if task['id'] == first['id']:
                    task['text'] = 'Edited locally'
        todo_store.add_task('New from Outlook', config_path=self.config_path)
        todo_store.set_task_done(first['id'], config_path=self.config_path)
        todo_store.commit_notebooks(local, before, config_path=self.config_path)
        tasks = todo_store.list_tasks(config_path=self.config_path)['tasks']
        self.assertEqual(len(tasks), 2)
        edited = next(t for t in tasks if t['id'] == first['id'])
        self.assertTrue(edited['done'])
        self.assertEqual(edited['text'], 'Edited locally')

    def test_inbox_arrival_during_import_survives(self):
        Path(self.inbox).write_text(json.dumps({'items': [{'text': 'First', 'id': '1'}]}), encoding='utf8')
        add = todo_store.add_task

        def concurrent_arrival(**kwargs):
            Path(self.inbox).write_text(json.dumps({'items': [{'text': 'Second', 'id': '2'}]}), encoding='utf8')
            return add(**kwargs)

        with patch.object(todo_store, 'add_task', side_effect=concurrent_arrival):
            self.assertEqual(todo_store.ingest_todo_inbox(self.inbox, config_path=self.config_path)['added'], 1)
        self.assertEqual(todo_store.ingest_todo_inbox(self.inbox, config_path=self.config_path)['added'], 1)
        self.assertEqual(todo_store.list_tasks(config_path=self.config_path)['count'], 2)

    def test_incomplete_inbox_remains_untouched(self):
        raw = '{"text":"good"}\n{"text":'
        Path(self.inbox).write_text(raw, encoding='utf8')
        with self.assertRaises(ValueError):
            todo_store.ingest_todo_inbox(self.inbox, config_path=self.config_path)
        self.assertEqual(Path(self.inbox).read_text(), raw)

    def test_bulk_import_saves_once(self):
        items = [{'text': f'Task {index}', 'id': str(index)} for index in range(30)]
        Path(self.inbox).write_text(json.dumps({'items': items}), encoding='utf8')
        with patch.object(todo_store, '_save_raw_config', wraps=todo_store._save_raw_config) as save:
            result = todo_store.ingest_todo_inbox(self.inbox, config_path=self.config_path)
        self.assertEqual(result['added'], 30)
        self.assertEqual(save.call_count, 1)

    def test_lock_timeout_stops_writer(self):
        with patch.object(local_state._kernel, 'WaitForSingleObject', return_value=258):
            with self.assertRaises(TimeoutError):
                with local_state.InterProcessLock():
                    self.fail('Entered without owning the lock')

    def test_lock_excludes_another_process(self):
        source = "from local_state import InterProcessLock\ntry:\n with InterProcessLock(timeout=100): pass\nexcept TimeoutError:\n raise SystemExit(7)"
        with local_state.InterProcessLock():
            result = subprocess.run([sys.executable, '-B', '-c', source], cwd=Path(__file__).resolve().parents[1], capture_output=True, timeout=5)
        self.assertEqual(result.returncode, 7, result.stderr.decode(errors='replace'))

    def test_windows_launch_preserves_quoted_arguments(self):
        destination = Path(self.temp.name) / 'argumentos recibidos.json'
        script = (
            "import json, pathlib, sys; "
            "pathlib.Path(sys.argv[1]).write_text(json.dumps(sys.argv[2:]), encoding='utf-8')"
        )
        arguments = ['dos palabras', 'A & B', 'comillas "dobles"']
        window_utils.launch_target(sys.executable, subprocess.list2cmdline(
            ['-B', '-c', script, str(destination), *arguments]
        ))
        deadline = time.monotonic() + 8
        while time.monotonic() < deadline:
            try:
                actual = json.loads(destination.read_text(encoding='utf-8'))
            except (FileNotFoundError, json.JSONDecodeError):
                time.sleep(0.05)
            else:
                self.assertEqual(actual, arguments)
                return
        self.fail('El proceso de prueba no escribió los argumentos recibidos.')

    def test_cli_and_mcp_read_the_same_store(self):
        todo_store.add_task('Synthetic integration task', config_path=self.config_path)
        setup = (
            "import functools,runpy,sys,todo_store; "
            f"todo_store.list_tasks=functools.partial(todo_store.list_tasks,config_path={self.config_path!r}); "
        )
        cwd = Path(__file__).resolve().parents[1]
        result = subprocess.run(
            [sys.executable, '-B', '-c', setup + "sys.argv=['todo_cli.py','list','--json']; runpy.run_module('todo_cli',run_name='__main__')"],
            cwd=cwd, capture_output=True, text=True, encoding='utf8', timeout=5,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout)['tasks'][0]['text'], 'Synthetic integration task')
        request = {'jsonrpc': '2.0', 'id': 1, 'method': 'tools/call', 'params': {'name': 'todo_list_tasks', 'arguments': {}}}
        result = subprocess.run(
            [sys.executable, '-B', '-c', setup + "runpy.run_module('todo_mcp_server',run_name='__main__')"],
            cwd=cwd, input=json.dumps(request) + '\n', capture_output=True, text=True, encoding='utf8', timeout=5,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        response = json.loads(result.stdout)
        payload = json.loads(response['result']['content'][0]['text'])
        self.assertEqual(payload['tasks'][0]['text'], 'Synthetic integration task')


class ApiTests(unittest.TestCase):
    def setUp(self):
        StateTests.setUp(self)
        api._config_mgr_ref = self.manager
        self.server = api.ReusableThreadingHTTPServer(('127.0.0.1', 0), api.SettingsApiHandler)
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self.thread.start()
        self.addCleanup(self.shutdown)

    def shutdown(self):
        api.close_settings_ui(reason='test_cleanup')
        self.server.shutdown()
        self.server.server_close()
        self.thread.join(timeout=2)

    def request(self, path, method='GET', data=None, authenticated=False, headers=None):
        conn = http.client.HTTPConnection('127.0.0.1', self.server.server_port, timeout=3)
        self.addCleanup(conn.close)
        extra = {'X-Alioth-Token': api._api_token} if authenticated else {}
        extra.update(headers or {})
        conn.request(method, path, body=json.dumps(data) if data is not None else None, headers=extra)
        response = conn.getresponse()
        body = response.read()
        return response, body

    def test_private_api_requires_session(self):
        response, _ = self.request('/api/config')
        self.assertEqual(response.status, 401)
        response, _ = self.request('/api/config', authenticated=True)
        self.assertEqual(response.status, 200)
        self.assertIsNone(response.getheader('Access-Control-Allow-Origin'))

    def test_second_server_cannot_share_port(self):
        with self.assertRaises(OSError):
            api.ReusableThreadingHTTPServer(('127.0.0.1', self.server.server_port), api.SettingsApiHandler)

    def test_cookie_bootstrap_and_foreign_origin(self):
        response, _ = self.request('/api/session', 'POST', authenticated=True)
        cookie = response.getheader('Set-Cookie')
        self.assertIn('HttpOnly; SameSite=Strict', cookie)
        response, _ = self.request('/api/config', headers={'Cookie': cookie.split(';')[0]})
        self.assertEqual(response.status, 200)
        response, _ = self.request('/api/config', authenticated=True, headers={'Origin': 'https://untrusted.invalid'})
        self.assertEqual(response.status, 403)
        response, _ = self.request('/api/config', authenticated=True, headers={'Host': 'untrusted.invalid'})
        self.assertEqual(response.status, 403)

    def test_only_public_assets_are_served(self):
        for target in ('/config.json', '/dock.log', '/main.py', '/assets/../config.json', '/assets/../../ALIOTH%20DOCKBAR-other/private.png'):
            response, _ = self.request(target)
            self.assertEqual(response.status, 403, target)
        response, _ = self.request('/assets/logo.png')
        self.assertEqual(response.status, 200)

    def test_rename_prefers_stable_ids_after_items_are_reordered_and_keeps_child_targets(self):
        self.manager.set_items([dict(id='app',type='app',name='Aplicación',target='example.lnk'),
                                dict(id='group',type='group',name='Grupo',items=[dict(id='child',type='app',name='Hijo',target='child.lnk')])])
        response, _ = self.request('/api/rename_item',method='POST',authenticated=True,
                                   data={'item_id':'group','index':0,'name':'Grupo nuevo'})
        self.assertEqual(response.status,200)
        self.assertEqual(self.manager.get_items()[0]['name'],'Aplicación')
        self.assertEqual(self.manager.get_items()[1]['name'],'Grupo nuevo')
        response, _ = self.request('/api/rename_item',method='POST',authenticated=True,
                                   data={'item_id':'group','child_id':'child','name':'Hijo nuevo'})
        self.assertEqual(response.status,200)
        child = config.ConfigManager(self.config_path).get_items()[1]['items'][0]
        self.assertEqual((child['name'],child['target']),('Hijo nuevo','child.lnk'))
        response, _ = self.request('/api/rename_item',method='POST',authenticated=True,
                                   data={'index':0,'name':'App nueva'})
        self.assertEqual(response.status,200)
        self.assertEqual(self.manager.get_items()[0]['name'],'App nueva')

    def test_panel_settings_shortcut_passes_its_side_to_the_main_window(self):
        with patch.object(api, '_on_open_settings_ref') as open_settings:
            response, _ = self.request('/api/open_settings?section=side-panel-right')
            self.assertEqual(response.status,200)
            open_settings.assert_called_once_with(section='side-panel-right')

    def test_side_panel_tabs_use_one_shared_screen_edge_zone(self):
        tabs = [dict(id='a', name='Trabajo', start_pct=10, end_pct=40, widgets=['todo_list']),
                dict(id='b', name='Tiempo', start_pct=60, end_pct=90, widgets=['stopwatch'])]
        response, _ = self.request('/api/set_side_panel', method='POST', authenticated=True,
                                   data={'side':'right', 'settings':{'tabs':tabs,'act_start_pct':25,'act_end_pct':85,'guide_color':'#123456'}})
        self.assertEqual(response.status, 200)
        tabs[1]['start_pct'] = 30
        response, body = self.request('/api/set_side_panel', method='POST', authenticated=True,
                                      data={'side':'right', 'settings':{'tabs':tabs}})
        self.assertEqual(response.status,200)
        saved = config.ConfigManager(self.config_path).data['side_panels']['right']
        self.assertEqual((saved['act_start_pct'],saved['act_end_pct']),(25,85))
        self.assertEqual(saved['guide_color'],'#123456')
        self.assertTrue(all('start_pct' not in tab and 'end_pct' not in tab for tab in saved['tabs']))

    def test_settings_round_trip_and_bad_payload(self):
        response, _ = self.request('/api/config', 'POST', {'general': {'position': 'top'}}, True)
        self.assertEqual(response.status, 200)
        self.assertEqual(self.manager.load()['general']['position'], 'top')
        response, _ = self.request('/api/config', 'POST', [], True)
        self.assertEqual(response.status, 400)

    def test_settings_reject_invalid_patch_without_saving_other_values(self):
        before = self.manager.load()
        for invalid in (
            {'widgets': False}, {'widgets': {'clock': []}},
            {'appearance': {'base_icon_size': 'grande'}},
            {'appearance': {'folder_group_opacity': 2}},
        ):
            with self.subTest(invalid=invalid):
                payload = {'general': {'locked': not before['general']['locked']}, **invalid}
                response, _ = self.request('/api/config', 'POST', payload, True)
                self.assertEqual(response.status, 400)
                self.assertEqual(self.manager.load(), before)

    def test_file_dialog_does_not_block_a_settings_write(self):
        entered = threading.Event()
        release = threading.Event()

        def dialog(**_):
            entered.set()
            release.wait(2)

        with patch.object(api, '_open_native_file_dialog', side_effect=dialog), ThreadPoolExecutor(1) as executor:
            pending = executor.submit(self.request, '/api/pick_file', 'POST', {}, True)
            try:
                self.assertTrue(entered.wait(1))
                response, _ = self.request('/api/config', 'POST', {'general': {'position': 'left'}}, True)
                self.assertEqual(response.status, 200)
                self.assertFalse(pending.done())
            finally:
                release.set()
            self.assertEqual(pending.result()[0].status, 200)

    def test_panel_stays_connected_until_explicit_close(self):
        api._active_panel_token = 'test-panel'
        api._server_shutting_down = False
        conn = http.client.HTTPConnection('127.0.0.1', self.server.server_port, timeout=3)
        self.addCleanup(conn.close)
        conn.request('GET', '/api/panel_events?token=test-panel', headers={'X-Alioth-Token': api._api_token})
        response = conn.getresponse()
        self.assertEqual(response.readline(), b': connected\n')
        api.close_settings_ui(reason='test_explicit_close')
        self.assertIn(b'event: close', response.read())

    def test_settings_keep_open_toggle_prevents_soft_close_and_updates_html(self):
        html_res, html_body = self.request('/')
        self.assertEqual(html_res.status, 200)
        html_text = html_body.decode('utf-8')
        self.assertIn('id="settings_keep_open"', html_text)
        self.assertIn('id="modal_settings_keep_open"', html_text)
        self.assertIn('if (!_keepSettingsOpen)', html_text)
        self.assertNotIn('Sincronizado en Vivo', html_text)

        res, _ = self.request('/api/config', 'POST', {'general': {'settings_keep_open': True}}, True)
        self.assertEqual(res.status, 200)
        self.assertTrue(self.manager.load()['general']['settings_keep_open'])

        api._active_panel_token = 'keep-open-panel'
        api._server_shutting_down = False
        conn = http.client.HTTPConnection('127.0.0.1', self.server.server_port, timeout=3)
        self.addCleanup(conn.close)
        conn.request('GET', '/api/panel_events?token=keep-open-panel', headers={'X-Alioth-Token': api._api_token})
        response = conn.getresponse()
        self.assertEqual(response.readline(), b': connected\n')

        # Soft close (force=False, e.g. dock click) must NOT close when settings_keep_open is True
        self.assertEqual(api.close_settings_ui(force=False, reason='dock_click'), 0)
        # Explicit force=True close (e.g. dock exit) still closes immediately
        api.close_settings_ui(force=True, reason='dock_exit')
        self.assertIn(b'event: close', response.read())


if __name__ == '__main__':
    unittest.main(verbosity=2)
