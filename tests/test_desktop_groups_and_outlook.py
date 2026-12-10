import os
import shutil
import sys
import tempfile
import threading
import time
import unittest
import zipfile
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock, patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import app_paths
import desktop_folder_groups as dfg
import window_utils
from desktop_group_shell import _FileDragSource, file_identity, file_key
from dock_window import DockWindow
import winerror


class _FakeConfig:
    def __init__(self, groups=None, positions=None):
        self.groups = groups or []
        self.positions = positions or {}
        self.saved_calls = 0

    def update_widget(self, key, payload):
        self.saved_calls += 1
        self.groups = payload["groups"]
        self.positions = payload["positions"]

    def load(self):
        return {}

    def get_widget(self, key, field, default=None):
        return default


def _make_group_controller(root_dir, groups):
    ctrl = object.__new__(dfg.DesktopFolderGroups)
    ctrl.root = None
    ctrl.config = _FakeConfig(groups=groups, positions={})
    ctrl.groups = groups
    ctrl.positions = {}
    ctrl.roots = (root_dir,)
    ctrl.entries = {}
    ctrl.identities = {}
    ctrl.moved_members = {}
    ctrl.missing_since = {}
    ctrl.recheck_desktop_at = 0.0
    ctrl._missing_grace_seconds = 1.5
    ctrl.available = set()
    ctrl.folder = None
    ctrl.group = None
    ctrl.cells = []
    ctrl.icon_metrics = (32, 9, 5)
    ctrl.desktop_selection = set()
    ctrl.focus = None
    ctrl.surfaces = []
    ctrl._save = lambda g, p, **opt: (
        ctrl.config.update_widget("desktop_groups", {"groups": g, "positions": p})
        or setattr(ctrl, "groups", g)
        or setattr(ctrl, "positions", p)
        or True
    )
    ctrl._desktop_layout = lambda g, p: ([], [])
    ctrl._draw_desktop = lambda layout=None: None
    ctrl._refresh_panel = lambda: None
    ctrl._set_icon_metrics = lambda *a: None
    ctrl._get_group = lambda gid: next((g for g in ctrl.groups if g["id"] == gid), None)
    return ctrl


class DesktopGroupsReconciliationTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(dir=Path(__file__).parent)
        self.addCleanup(self.temp.cleanup)
        self.desktop = self.temp.name

    def _touch(self, name, content="data"):
        p = os.path.join(self.desktop, name)
        Path(p).write_text(content, encoding="utf-8")
        return p

    def test_atomic_save_changes_inode_without_eviction_or_duplication(self):
        report = self._touch("Reporte.xlsx", "v1")
        old_id = file_identity(report)
        groups = [{"id": "g1", "name": "Trabajo", "items": [{"path": report, "id": old_id}]}]
        ctrl = _make_group_controller(self.desktop, groups)
        ctrl._read_desktop(initial=True)

        # Simulate Office/OneDrive atomic save: write temp, delete/replace target -> new st_ino
        tmp = self._touch("~WRL0001.tmp", "v2")
        os.replace(tmp, report)
        new_id = file_identity(report)
        self.assertNotEqual(old_id, new_id)

        ctrl._read_desktop(initial=False)
        self.assertEqual(len(ctrl.groups[0]["items"]), 1)
        self.assertEqual(ctrl.groups[0]["items"][0]["id"], new_id)
        self.assertTrue(ctrl._matches(ctrl.groups[0]["items"][0]))

    def test_temp_file_holding_old_inode_is_ignored_as_rename_candidate(self):
        doc = self._touch("Plan.docx", "v1")
        old_id = file_identity(doc)
        groups = [{"id": "g1", "name": "Docs", "items": [{"path": doc, "id": old_id}]}]
        ctrl = _make_group_controller(self.desktop, groups)
        ctrl._read_desktop(initial=True)

        # Rename original to temp name (~$Plan.docx or .tmp) and create fresh Plan.docx
        tmp_backup = os.path.join(self.desktop, "ABCD1234.tmp")
        os.replace(doc, tmp_backup)
        self._touch("Plan.docx", "v2")

        ctrl._read_desktop(initial=False)
        self.assertEqual(len(ctrl.groups[0]["items"]), 1)
        self.assertEqual(file_key(ctrl.groups[0]["items"][0]["path"]), file_key(doc))

    def test_external_rename_updates_path_without_duplicating(self):
        src = self._touch("Borrador.txt", "hello")
        fid = file_identity(src)
        groups = [{"id": "g1", "name": "Notas", "items": [{"path": src, "id": fid}]}]
        ctrl = _make_group_controller(self.desktop, groups)
        ctrl._read_desktop(initial=True)

        dst = os.path.join(self.desktop, "Final.txt")
        os.replace(src, dst)
        ctrl._read_desktop(initial=False)
        self.assertEqual(len(ctrl.groups[0]["items"]), 1)
        self.assertEqual(file_key(ctrl.groups[0]["items"][0]["path"]), file_key(dst))

    def test_deduplicates_within_and_across_groups_keeping_valid_owner(self):
        f1 = self._touch("Libro.xlsx", "ok")
        fid = file_identity(f1)
        groups = [
            {"id": "g1", "name": "G1", "items": [{"path": f1, "id": "stale:999"}]},
            {"id": "g2", "name": "G2", "items": [{"path": f1, "id": fid}, {"path": f1, "id": fid}]},
        ]
        ctrl = _make_group_controller(self.desktop, groups)
        ctrl._read_desktop(initial=True)
        self.assertEqual(ctrl.groups[0]["items"], [])
        self.assertEqual(len(ctrl.groups[1]["items"]), 1)
        self.assertEqual(ctrl.groups[1]["items"][0]["id"], fid)

    def test_move_icons_replaces_stale_entry_without_creating_duplicate(self):
        f1 = self._touch("Hoja.xlsx", "v1")
        groups = [{"id": "g1", "name": "G1", "items": [{"path": f1, "id": "stale:123"}]}]
        ctrl = _make_group_controller(self.desktop, groups)
        ctrl.entries = {file_key(f1): f1}
        ctrl._move_icons([f1], "g1")
        self.assertEqual(len(ctrl.groups[0]["items"]), 1)
        self.assertEqual(ctrl.groups[0]["items"][0]["id"], file_identity(f1))

    def test_missing_file_pruned_at_startup_and_after_grace_window_only(self):
        ghost = os.path.join(self.desktop, "TeamViewer.lnk")
        groups = [{"id": "g1", "name": "G1", "items": [{"path": ghost, "id": "1:1"}]}]
        ctrl = _make_group_controller(self.desktop, groups)
        ctrl._read_desktop(initial=True)
        self.assertEqual(ctrl.groups[0]["items"], [])

        # Live tick: keep during grace window, prune once grace elapses
        real_file = self._touch("TempGone.txt", "bye")
        fid = file_identity(real_file)
        ctrl.groups = [{"id": "g1", "name": "G1", "items": [{"path": real_file, "id": fid}]}]
        ctrl._read_desktop(initial=True)
        os.remove(real_file)

        with patch("desktop_folder_groups.time.monotonic", return_value=100.0):
            ctrl._read_desktop(initial=False)
            self.assertEqual(len(ctrl.groups[0]["items"]), 1)
            self.assertGreater(ctrl.recheck_desktop_at, 100.0)

        with patch("desktop_folder_groups.time.monotonic", return_value=102.0):
            ctrl._read_desktop(initial=False)
            self.assertEqual(ctrl.groups[0]["items"], [])

    def test_missing_file_kept_when_root_scan_fails(self):
        ghost = os.path.join(self.desktop, "Offline.txt")
        groups = [{"id": "g1", "name": "G1", "items": [{"path": ghost, "id": "1:1"}]}]
        ctrl = _make_group_controller(self.desktop, groups)
        with patch("desktop_folder_groups.scan_folder", side_effect=OSError("offline")):
            ctrl._read_desktop(initial=True)
        self.assertEqual(len(ctrl.groups[0]["items"]), 1)

    def test_panel_item_available_normalizes_case(self):
        ctrl = _make_group_controller(self.desktop, [])
        ctrl.available = {file_key(r"C:\Desk\Report.PDF")}
        self.assertTrue(ctrl._panel_item_available(r"c:\desk\report.pdf"))

    def test_refresh_desktop_clears_caches_rescans_and_refreshes_panel(self):
        existing = self._touch("Activo.txt", "ok")
        ghost = os.path.join(self.desktop, "Desaparecido.txt")
        groups = [{"id": "g1", "name": "G1", "items": [{"path": existing, "id": file_identity(existing)}, {"path": ghost, "id": "99:99"}]}]
        ctrl = _make_group_controller(self.desktop, groups)
        ctrl.icon_generation = 4
        ctrl.icons = {"k": "img"}
        ctrl._tile_stamp_cache = {"s": "stamp"}
        ctrl.z_order = {1: 2}
        ctrl.rename_state = None
        ctrl.group = "g1"
        ctrl.surfaces = [((0, 0, 100, 100), None, None)]
        ctrl.menu_open = False
        drawn = []
        refreshed = []
        synced = []
        ctrl._draw_desktop = lambda layout=None: drawn.append(True)
        ctrl._refresh_panel = lambda: refreshed.append(True)
        ctrl._sync_z_order = lambda: synced.append(True)
        ctrl._monitor_areas = lambda: ((0, 0, 100, 100),)
        ctrl._apply_pending_drop = lambda: None

        with patch("desktop_folder_groups.desktop_roots", return_value=(self.desktop,)):
            res = ctrl._refresh_desktop()
            self.assertEqual(res, "break")
            self.assertEqual(ctrl.icon_generation, 5)
            self.assertEqual(ctrl.icons, {})
            self.assertEqual(ctrl._tile_stamp_cache, {})
            self.assertEqual(len(ctrl.groups[0]["items"]), 1)
            self.assertEqual(drawn, [True])
            self.assertEqual(refreshed, [True])
            self.assertEqual(synced, [True])

            ctrl.rename_state = {"busy": False}
            self.assertEqual(ctrl._refresh_desktop(), "break")
            self.assertEqual(ctrl.icon_generation, 5)

    def test_desktop_context_menu_includes_refresh_option(self):
        ctrl = _make_group_controller(self.desktop, [])

        class _FakeMenu:
            def __init__(self):
                self.items = [("existing", None)]
                self.commands = []

            def add_separator(self):
                self.items.append(("sep", None))

            def add_command(self, label, cb, checked=False):
                self.items.append(("cmd", label))
                self.commands.append((label, cb, checked))

        menu = _FakeMenu()
        ctrl._add_desktop_options(menu)
        self.assertEqual(menu.items[1], ("sep", None))
        self.assertEqual(menu.commands[0][0], "Actualizar escritorio\tF5")
        self.assertEqual(menu.commands[0][1], ctrl._refresh_desktop)


class _FakeAttachments:
    def __init__(self):
        self.added = []
        self.snapshots = []

    def Add(self, path, attach_type=1):
        self.added.append((path, attach_type))
        if path.lower().endswith(".zip") and os.path.isfile(path):
            with zipfile.ZipFile(path, "r") as zf:
                self.snapshots.append(sorted(zf.namelist()))


class _FakeMail:
    def __init__(self, sent=False, mail_class=43, subject="Correo de prueba"):
        self.Class = mail_class
        self.Sent = sent
        self.Subject = subject
        self.Attachments = _FakeAttachments()
        self.displayed = []
        self.replies = []
        self.GetInspector = _FakeWindow(win_class=35, current_item=self)

    def Display(self, modal=False):
        self.displayed.append(modal)

    def ReplyAll(self):
        reply = _FakeMail()
        self.replies.append(reply)
        return reply


class _FakeWindow:
    def __init__(self, win_class, current_item=None, inline_response=None, window_state=2, selection=(), hwnd=0):
        self.Class = win_class
        self.CurrentItem = current_item
        self.ActiveInlineResponse = inline_response
        self.WindowState = window_state
        self.activated = 0
        self.Selection = _FakeCollection(selection)
        self.HWND = hwnd

    def Activate(self):
        self.activated += 1


class _FakeCollection:
    def __init__(self, items):
        self._items = list(items)
        self.Count = len(self._items)

    def Item(self, idx):
        return self._items[idx - 1]


class _FakeOutlook:
    def __init__(self, active_window=None, explorers=(), inspectors=()):
        self._active_window = active_window
        self.Explorers = _FakeCollection(explorers)
        self.Inspectors = _FakeCollection(inspectors)
        self.created_items = []

    def ActiveWindow(self):
        return self._active_window

    def CreateItem(self, item_type):
        mail = _FakeMail(sent=False, mail_class=43)
        self.created_items.append((item_type, mail))
        return mail


class OutlookSmartAttachTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(dir=Path(__file__).parent)
        self.addCleanup(self.temp.cleanup)

    def _file(self, rel, text="abc"):
        path = os.path.join(self.temp.name, rel)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        Path(path).write_text(text, encoding="utf-8")
        return path

    def test_creates_new_email_when_no_draft_or_reply_open(self):
        doc = self._file("Informe.pdf")
        explorer = _FakeWindow(win_class=34, inline_response=None)
        outlook = _FakeOutlook(active_window=explorer, explorers=[explorer], inspectors=[])

        res = window_utils.attach_paths_to_outlook([doc], outlook_factory=lambda: outlook)
        self.assertTrue(res["ok"])
        self.assertEqual(res["mode"], "new")
        self.assertEqual(len(outlook.created_items), 1)
        mail = outlook.created_items[0][1]
        self.assertEqual(mail.Attachments.added, [(os.path.abspath(doc), 1)])
        self.assertEqual(mail.displayed, [False])

    def test_attaches_to_active_unsent_inspector_without_new_email(self):
        doc = self._file("Archivo.zip", "")
        with zipfile.ZipFile(doc, "w") as zf:
            zf.writestr("hola.txt", "contenido")
        draft = _FakeMail(sent=False)
        insp = _FakeWindow(win_class=35, current_item=draft, window_state=1)
        outlook = _FakeOutlook(active_window=insp, explorers=[], inspectors=[insp])

        res = window_utils.attach_paths_to_outlook([doc], outlook_factory=lambda: outlook)
        self.assertTrue(res["ok"], res.get("error"))
        self.assertEqual(res["mode"], "existing")
        self.assertEqual(outlook.created_items, [])
        self.assertEqual(draft.Attachments.added, [(os.path.abspath(doc), 1)])
        self.assertEqual(insp.WindowState, 2)
        self.assertEqual(insp.activated, 1)

    def test_attaches_to_active_inline_reply_in_explorer(self):
        doc = self._file("Respuesta.docx")
        inline = _FakeMail(sent=False)
        explorer = _FakeWindow(win_class=34, inline_response=inline)
        outlook = _FakeOutlook(active_window=explorer, explorers=[explorer], inspectors=[])

        res = window_utils.attach_paths_to_outlook([doc], outlook_factory=lambda: outlook)
        self.assertEqual(res["mode"], "existing")
        self.assertEqual(outlook.created_items, [])
        self.assertEqual(inline.Attachments.added, [(os.path.abspath(doc), 1)])
        self.assertEqual(explorer.activated, 1)

    def test_replies_to_open_email_without_using_unrelated_background_draft(self):
        doc = self._file("Datos.xlsx")
        read_only = _FakeMail(sent=True)
        read_win = _FakeWindow(win_class=35, current_item=read_only)
        draft = _FakeMail(sent=False)
        draft_win = _FakeWindow(win_class=35, current_item=draft)
        outlook = _FakeOutlook(active_window=read_win, explorers=[], inspectors=[read_win, draft_win])

        res = window_utils.attach_paths_to_outlook([doc], outlook_factory=lambda: outlook)
        self.assertEqual(res["mode"], "reply_all")
        self.assertEqual(read_only.Attachments.added, [])
        self.assertEqual(draft.Attachments.added, [])
        self.assertEqual(read_only.replies[0].Attachments.added, [(os.path.abspath(doc), 1)])
        self.assertEqual(read_only.replies[0].displayed, [False])
        self.assertEqual(outlook.created_items, [])

    def test_replies_to_all_when_received_email_is_open(self):
        doc = self._file("SoloLectura.pdf")
        read_only = _FakeMail(sent=True)
        read_win = _FakeWindow(win_class=35, current_item=read_only)
        outlook = _FakeOutlook(active_window=read_win, explorers=[], inspectors=[read_win])

        res = window_utils.attach_paths_to_outlook([doc], outlook_factory=lambda: outlook)
        self.assertEqual(res["mode"], "reply_all")
        self.assertEqual(read_only.Attachments.added, [])
        self.assertEqual(len(read_only.replies), 1)
        self.assertEqual(outlook.created_items, [])

    def test_replies_to_all_for_selected_email_in_explorer(self):
        doc = self._file("Respuesta.pdf")
        original = _FakeMail(sent=True)
        explorer = _FakeWindow(34, selection=[original])
        outlook = _FakeOutlook(active_window=explorer, explorers=[explorer])

        res = window_utils.attach_paths_to_outlook([doc], outlook_factory=lambda: outlook)

        self.assertEqual(res["mode"], "reply_all", res.get("error"))
        self.assertEqual(original.replies[0].Attachments.added, [(os.path.abspath(doc), 1)])
        self.assertEqual(original.replies[0].displayed, [False])
        self.assertEqual(outlook.created_items, [])

    def test_target_window_takes_priority_over_unrelated_active_draft(self):
        doc = self._file("Destino.txt")
        draft = _FakeMail()
        active = _FakeWindow(35, current_item=draft, hwnd=101)
        original = _FakeMail(sent=True)
        target = _FakeWindow(34, selection=[original], hwnd=202)
        outlook = _FakeOutlook(active_window=active, explorers=[target], inspectors=[active])

        res = window_utils.attach_paths_to_outlook([doc], outlook_factory=lambda: outlook, target_hwnd=202)

        self.assertEqual(res["mode"], "reply_all", res.get("error"))
        self.assertEqual(draft.Attachments.added, [])
        self.assertEqual(len(original.replies[0].Attachments.added), 1)

    def test_unknown_target_window_does_not_attach_to_active_draft(self):
        doc = self._file("Destino.txt")
        draft = _FakeMail()
        active = _FakeWindow(35, current_item=draft, hwnd=101)
        outlook = _FakeOutlook(active_window=active, inspectors=[active])

        res = window_utils.attach_paths_to_outlook([doc], outlook_factory=lambda: outlook, target_hwnd=999)

        self.assertFalse(res["ok"])
        self.assertEqual(draft.Attachments.added, [])
        self.assertEqual(outlook.created_items, [])

    def test_multiple_selected_messages_require_one_message(self):
        doc = self._file("Seleccion.txt")
        originals = [_FakeMail(sent=True), _FakeMail(sent=True)]
        explorer = _FakeWindow(34, selection=originals)
        outlook = _FakeOutlook(active_window=explorer, explorers=[explorer])

        res = window_utils.attach_paths_to_outlook([doc], outlook_factory=lambda: outlook)

        self.assertFalse(res["ok"])
        self.assertIn("un solo correo", res["error"])
        self.assertTrue(all(not original.replies for original in originals))
        self.assertEqual(outlook.created_items, [])

    def test_failed_reply_all_does_not_create_empty_email(self):
        doc = self._file("Respuesta.txt")
        original = _FakeMail(sent=True)
        explorer = _FakeWindow(34, selection=[original])
        outlook = _FakeOutlook(active_window=explorer, explorers=[explorer])

        with patch.object(original, "ReplyAll", side_effect=RuntimeError("Respuesta bloqueada")):
            res = window_utils.attach_paths_to_outlook([doc], outlook_factory=lambda: outlook)

        self.assertFalse(res["ok"])
        self.assertEqual(outlook.created_items, [])

    def test_zip_error_is_reported(self):
        outlook = _FakeOutlook()
        with patch("window_utils.prepare_outlook_attachments", side_effect=OSError("No se pudo comprimir")):
            res = window_utils.attach_paths_to_outlook(["Carpeta"], outlook_factory=lambda: outlook)

        self.assertFalse(res["ok"])
        self.assertIn("comprimir", res["error"])

    def test_auto_zips_uncompressed_folder_and_cleans_temp_dir(self):
        self._file(os.path.join("MiCarpeta", "a.txt"), "1")
        self._file(os.path.join("MiCarpeta", "sub", "b.txt"), "2")
        folder = os.path.join(self.temp.name, "MiCarpeta")
        zip_file = self._file("Existente.zip", "")
        with zipfile.ZipFile(zip_file, "w") as zf:
            zf.writestr("dentro.txt", "ok")
        outlook = _FakeOutlook()

        res = window_utils.attach_paths_to_outlook([folder, zip_file], outlook_factory=lambda: outlook)
        self.assertTrue(res["ok"], res.get("error"))
        mail = outlook.created_items[0][1]
        self.assertEqual(len(mail.Attachments.added), 2)
        zipped_path = mail.Attachments.added[0][0]
        self.assertTrue(zipped_path.endswith("MiCarpeta.zip"))
        self.assertIn("MiCarpeta/a.txt", mail.Attachments.snapshots[0])
        self.assertIn("MiCarpeta/sub/b.txt", mail.Attachments.snapshots[0])
        # Temporary directory cleaned up after attachment
        self.assertFalse(os.path.exists(os.path.dirname(zipped_path)))

    def test_outlook_target_and_attachable_checks(self):
        doc = self._file("Nota.txt")
        folder = os.path.join(self.temp.name, "Dir")
        os.makedirs(folder, exist_ok=True)
        exe = self._file("Tool.exe")

        self.assertTrue(window_utils.is_outlook_target(r"C:\Program Files\Microsoft Office\root\Office16\OUTLOOK.EXE"))
        self.assertFalse(window_utils.is_outlook_target(r"C:\Windows\notepad.exe"))
        self.assertTrue(window_utils.is_attachable_for_outlook([doc, folder]))
        self.assertFalse(window_utils.is_attachable_for_outlook([exe]))

    def test_version_updated(self):
        self.assertEqual(app_paths.APP_VERSION, "2.5.2")


class OutlookDropChoiceTests(unittest.TestCase):
    def _attach(self, outlook, action, context=None, target_hwnd=None):
        with patch("window_utils.prepare_outlook_attachments", return_value=(["Informe.pdf"], [])):
            return window_utils.attach_paths_to_outlook(
                ["Informe.pdf"], outlook_factory=lambda: outlook, target_hwnd=target_hwnd, action=action, context=context)

    def test_matches_outlook_window_through_ole_window_interface(self):
        window = SimpleNamespace(_oleobj_=Mock())
        window._oleobj_.QueryInterface.return_value.GetWindow.return_value = 202
        outlook = _FakeOutlook(active_window=window)
        self.assertIs(window_utils._outlook_target_window(outlook, 202), window)

    def test_new_email_remains_available_when_target_cannot_be_identified(self):
        draft = _FakeMail()
        active = _FakeWindow(35, current_item=draft, hwnd=101)
        outlook = _FakeOutlook(active_window=active, inspectors=[active])
        context = window_utils._outlook_drop_context(outlook, target_hwnd=999)
        info = window_utils._outlook_choice_info(context)
        self.assertFalse(info["can_reply"])
        self.assertFalse(info["can_existing"])
        self.assertEqual(info["suggested"], "new")
        res = self._attach(outlook, "new", context, target_hwnd=999)
        self.assertTrue(res["ok"], res["error"])
        self.assertEqual(len(outlook.created_items), 1)
        self.assertEqual(draft.Attachments.added, [])

    def test_preview_identifies_the_message_and_suggests_reply_all(self):
        original = _FakeMail(sent=True, subject="Asunto identificado")
        window = _FakeWindow(34, selection=[original])
        outlook = _FakeOutlook(active_window=window)
        info = window_utils._outlook_choice_info(window_utils._outlook_drop_context(outlook, zone="preview"))
        self.assertEqual(info["suggested"], "reply_all")
        self.assertEqual(info["reply_subject"], original.Subject)
        self.assertTrue(info["can_reply"])
        self.assertEqual(original.replies, [])
        self.assertEqual(outlook.created_items, [])

    def test_unidentified_row_does_not_offer_reply_to_previously_selected_mail(self):
        original = _FakeMail(sent=True)
        outlook = _FakeOutlook(active_window=_FakeWindow(34, selection=[original]))
        with patch("window_utils._outlook_drop_zone", return_value="list"), \
             patch("window_utils._select_outlook_drop_row", return_value=False):
            context = window_utils._outlook_drop_context(outlook, drop_point=(10, 20))
        self.assertIsNone(context["mail"])
        self.assertEqual(context["suggested"], "new")
        self.assertFalse(self._attach(outlook, "reply_all", context)["ok"])
        self.assertEqual(original.replies, [])
        self.assertEqual(outlook.created_items, [])

    def test_specific_row_is_captured_before_later_selection_changes(self):
        previous, target, later = (_FakeMail(sent=True, subject=name) for name in ("Anterior", "Destino", "Otro"))
        window = _FakeWindow(34, selection=[previous])
        outlook = _FakeOutlook(active_window=window)

        def select_row(point):
            window.Selection = _FakeCollection([target])
            return True

        with patch("window_utils._outlook_drop_zone", return_value="list"), \
             patch("window_utils._select_outlook_drop_row", side_effect=select_row):
            context = window_utils._outlook_drop_context(outlook, drop_point=(10, 20))
        window.Selection = _FakeCollection([later])
        res = self._attach(outlook, "reply_all", context)
        self.assertTrue(res["ok"], res["error"])
        self.assertEqual(previous.replies, [])
        self.assertEqual(later.replies, [])
        self.assertEqual(target.replies[0].Attachments.added, [("Informe.pdf", 1)])

    def test_new_action_does_not_modify_an_open_response(self):
        draft = _FakeMail()
        outlook = _FakeOutlook(active_window=_FakeWindow(34, inline_response=draft))
        context = window_utils._outlook_drop_context(outlook)
        self.assertEqual(context["suggested"], "existing")
        self.assertTrue(self._attach(outlook, "new", context)["ok"])
        self.assertEqual(draft.Attachments.added, [])
        self.assertEqual(len(outlook.created_items), 1)

    def test_existing_action_reuses_captured_response(self):
        draft, other = _FakeMail(), _FakeMail()
        window = _FakeWindow(34, inline_response=draft)
        outlook = _FakeOutlook(active_window=window)
        context = window_utils._outlook_drop_context(outlook)
        window.ActiveInlineResponse = other
        self.assertTrue(self._attach(outlook, "existing", context)["ok"])
        self.assertEqual(draft.Attachments.added, [("Informe.pdf", 1)])
        self.assertEqual(other.Attachments.added, [])
        self.assertEqual(outlook.created_items, [])

    def test_unknown_zone_disables_reply_even_when_another_mail_is_selected(self):
        outlook = _FakeOutlook(active_window=_FakeWindow(34, selection=[_FakeMail(sent=True)]))
        with patch("window_utils._outlook_drop_zone", return_value="unknown"):
            info = window_utils._outlook_choice_info(window_utils._outlook_drop_context(outlook))
        self.assertFalse(info["can_reply"])

    def test_native_zone_detection_uses_window_ancestry(self):
        for name, zone in (("SUPERGRID", "list"), ("_WwG", "preview"), ("NetUIHWND", "ribbon")):
            with self.subTest(name=name), \
                 patch("win32gui.WindowFromPoint", return_value=11), \
                 patch("win32gui.GetAncestor", return_value=10), \
                 patch("win32gui.GetParent", return_value=10), \
                 patch("win32gui.GetClassName", side_effect=lambda hwnd: name if hwnd == 11 else "rctrl_renwnd32"):
                self.assertEqual(window_utils._outlook_drop_zone((20, 30), 10), zone)

    def test_frame_hit_within_a_visible_ribbon_is_treated_as_ribbon(self):
        with patch("win32gui.WindowFromPoint", return_value=10), \
             patch("win32gui.GetAncestor", return_value=10), \
             patch("win32gui.GetClassName", side_effect={10: "rctrl_renwnd32", 11: "MsoDockTop"}.__getitem__), \
             patch("win32gui.IsWindowVisible", return_value=True), \
             patch("win32gui.GetWindowRect", return_value=(0, 100, 500, 220)), \
             patch("win32gui.EnumChildWindows", side_effect=lambda root, callback, arg: callback(11, arg)):
            self.assertEqual(window_utils._outlook_drop_zone((50, 170), 10), "ribbon")
            self.assertEqual(window_utils._outlook_drop_zone((50, 300), 10), "unknown")

    def test_ribbon_opens_new_mail_with_attachment_without_showing_selector(self):
        original = _FakeMail(sent=True)
        outlook = _FakeOutlook(active_window=_FakeWindow(34, selection=[original]))
        callbacks, errors = [], []
        parent = SimpleNamespace(after=lambda delay, callback: callbacks.append(callback), winfo_exists=lambda: True)
        finished = threading.Event()
        with patch("window_utils._outlook_drop_zone", return_value="ribbon"), \
             patch("window_utils._show_outlook_drop_action") as selector, \
             patch("window_utils._outlook_drop_context") as mail_context, \
             patch("pythoncom.CoInitialize"), patch("pythoncom.CoUninitialize", side_effect=finished.set), \
             patch("win32com.client.Dispatch", return_value=outlook), \
             patch("window_utils.prepare_outlook_attachments", return_value=(["Informe.pdf"], [])):
            window_utils.attach_paths_to_outlook_async(["Informe.pdf"], parent=parent, drop_point=(50, 170), on_error=errors.append)
            self.assertTrue(finished.wait(3))
            callbacks.pop()()
            selector.assert_not_called()
            mail_context.assert_not_called()
        self.assertEqual(errors, [])
        self.assertEqual(original.replies, [])
        mail = outlook.created_items[0][1]
        self.assertEqual(mail.Attachments.added, [("Informe.pdf", 1)])
        self.assertEqual(mail.displayed, [False])

    def test_selector_draws_controls_before_showing_window(self):
        ui = Mock()
        font = Mock()
        font.measure.return_value = 100
        metrics = {"work_left": 0, "work_top": 0, "work_w": 1920, "work_h": 1080, "dpi_scale": 1.5}
        parent = Mock()
        with patch("window_utils.get_screen_metrics", return_value=metrics), \
             patch("window_utils.fit_window_to_screen", return_value=(750, 627)), \
             patch("window_utils.set_tool_window", return_value=None), \
             patch("tkinter.Toplevel", return_value=ui.dialog), patch("tkinter.Canvas", return_value=ui.canvas), \
             patch("tkinter.font.Font", return_value=font) as new_font:
            update = window_utils._show_outlook_drop_action(parent, ["Informe.pdf"], Mock())
        new_font.assert_called_once_with(root=parent, family="Segoe UI", size=10)
        calls = [call[0] for call in ui.mock_calls]
        self.assertLess(calls.index("canvas.create_text"), calls.index("dialog.deiconify"))
        self.assertIn("Buscando en Outlook…", [call.kwargs.get("text") for call in ui.canvas.create_text.call_args_list])
        update({"can_reply": True, "reply_subject": "Asunto identificado", "can_existing": False, "suggested": "reply_all"})
        self.assertIn("Asunto identificado", [call.kwargs.get("text") for call in ui.canvas.create_text.call_args_list])

    def test_accessibility_selects_mail_rows_but_not_group_headers(self):
        for role, selected in ((34, True), (28, True), (20, False)):
            with self.subTest(role=role):
                calls = []

                def invoke(dispid, *args):
                    calls.append(dispid)
                    return {-5006: role, -5007: 2, -5000: None}.get(dispid)

                accessible = SimpleNamespace(Invoke=invoke)
                self.assertEqual(window_utils._select_accessible_mail_row(accessible, 0), selected)
                self.assertEqual(-5014 in calls, selected)

    def _run_choice(self, action):
        main_thread = threading.get_ident()
        callbacks, errors, dialog_threads = [], [], []
        finished = threading.Event()
        draft = _FakeMail()
        outlook = _FakeOutlook(active_window=_FakeWindow(34, inline_response=draft))

        def after(delay, callback):
            self.assertEqual(threading.get_ident(), main_thread)
            callbacks.append(callback)

        parent = SimpleNamespace(after=after, winfo_exists=lambda: True)

        def show(parent, paths, on_choice, drop_point):
            dialog_threads.append(threading.get_ident())
            self.assertEqual(outlook.created_items, [])
            self.assertEqual(draft.Attachments.added, [])
            prepare.assert_not_called()
            dispatch.assert_not_called()
            return lambda info: on_choice(action)

        with patch("pythoncom.CoInitialize"), patch("pythoncom.CoUninitialize", side_effect=finished.set), \
             patch("win32com.client.Dispatch", return_value=outlook) as dispatch, \
             patch("window_utils.prepare_outlook_attachments", return_value=(["Informe.pdf"], [])) as prepare, \
             patch("window_utils._show_outlook_drop_action", side_effect=show):
            window_utils.attach_paths_to_outlook_async(["Informe.pdf"], parent=parent, on_error=errors.append)
            deadline = time.monotonic()+3
            while time.monotonic() < deadline:
                if callbacks:
                    callbacks.pop(0)()
                if finished.is_set() and not callbacks:
                    break
                finished.wait(.001)
            self.assertTrue(finished.is_set(), "El trabajador no finalizó")
            self.assertEqual(errors, [])
            self.assertEqual(dialog_threads, [main_thread])
            if action is None:
                prepare.assert_not_called()
        return outlook, draft

    def test_cancel_does_not_create_reply_email_or_archive(self):
        outlook, draft = self._run_choice(None)
        self.assertEqual(outlook.created_items, [])
        self.assertEqual(draft.Attachments.added, [])

    def test_selector_runs_on_ui_thread_before_creating_new_email(self):
        outlook, draft = self._run_choice("new")
        self.assertEqual(len(outlook.created_items), 1)
        self.assertEqual(outlook.created_items[0][1].displayed, [False])
        self.assertEqual(draft.Attachments.added, [])


class DesktopDragRoutingTests(unittest.TestCase):
    def test_outlook_dock_icon_routes_files_to_the_matching_window(self):
        for item in ({"type": "app", "target": "OUTLOOK.EXE"},
                     {"type": "running_win", "hwnd": 202}):
            with self.subTest(item=item):
                dock = SimpleNamespace(items=[item], item_rects=[(0, 0, 48, 48)], root=Mock())
                with patch("dock_window.window_utils.is_attachable_for_outlook", return_value=True), \
                     patch("dock_window.window_utils.is_outlook_hwnd", return_value=True), \
                     patch("dock_window.window_utils.attach_paths_to_outlook_async") as attach:
                    DockWindow._handle_dropped_files(dock, ["Informe.pdf"], 24)
                attach.assert_called_once()
                self.assertEqual(attach.call_args.args, (["Informe.pdf"],))
                self.assertEqual(attach.call_args.kwargs["target_hwnd"], item.get("hwnd"))
                self.assertIs(attach.call_args.kwargs["parent"], dock.root)

    def test_outlook_drop_is_intercepted_before_native_attachment(self):
        source = object.__new__(_FileDragSource)
        source.over_widget = lambda x, y: None
        source._is_outlook_point = lambda point: True
        with patch("desktop_group_shell.win32gui.GetCursorPos", return_value=(400, 250)):
            result = source.QueryContinueDrag(False, 0)
        self.assertEqual(result, winerror.DRAGDROP_S_CANCEL)
        self.assertTrue(source.external_drop)
        self.assertEqual(source.drop_point, (400, 250))

    def test_escape_does_not_trigger_outlook_attachment(self):
        source = object.__new__(_FileDragSource)
        source.external_drop = False
        self.assertEqual(source.QueryContinueDrag(True, 0), winerror.DRAGDROP_S_CANCEL)
        self.assertFalse(source.external_drop)

    def test_other_app_keeps_native_drop(self):
        source = object.__new__(_FileDragSource)
        source.over_widget = lambda x, y: None
        source._is_outlook_point = lambda point: False
        with patch("desktop_group_shell.win32gui.GetCursorPos", return_value=(400, 250)):
            self.assertEqual(source.QueryContinueDrag(False, 0), winerror.DRAGDROP_S_DROP)

    def test_drag_from_title_or_adjacent_header_space_moves_group(self):
        for x in (30, 150):
            with self.subTest(x=x):
                ctrl = object.__new__(dfg.DesktopFolderGroups)
                ctrl.group, ctrl.folder = "g1", None
                ctrl.panel_w = 300
                ctrl.panel = Mock()
                ctrl.panel_bounds = (20, 20, 300, 200)
                ctrl.panel_title_hit = (11, 8, 100, 36)
                ctrl.lasso = ctrl.drag = None
                ctrl._cancel = Mock()
                ctrl._clear_panel_clip = Mock()
                ctrl._update_panel_group_drag = Mock()
                event = SimpleNamespace(widget=Mock(), x=x, y=20, x_root=x+20, y_root=40, state=0)
                ctrl._press(event, panel=True)
                event.x_root += 15
                ctrl._drag_motion(event)
                self.assertEqual(ctrl.drag[0], "panel_group")
                self.assertIsNone(ctrl.label_press)
                event.widget.grab_set.assert_called_once()
                ctrl._update_panel_group_drag.assert_called_once_with(event.x_root, event.y_root)
                ctrl._finish_panel_group_drag = Mock()
                ctrl._schedule_close = Mock()
                ctrl._release(event, panel=True)
                event.widget.grab_release.assert_called_once()
                ctrl._finish_panel_group_drag.assert_called_once()
                self.assertIsNone(ctrl.drag)


if __name__ == "__main__":
    unittest.main()
