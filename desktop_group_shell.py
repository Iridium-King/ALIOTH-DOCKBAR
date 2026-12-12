import os
import ctypes
import struct
import time
from ctypes import wintypes
from stat import FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_SYSTEM

import pythoncom
import win32clipboard
import win32con
import win32gui
import winerror
from win32com.shell import shell, shellcon

RECYCLE_BIN = "::{645FF040-5081-101B-9F08-00AA002F954E}"


def desktop_roots():
    return tuple(dict.fromkeys(
        shell.SHGetFolderPath(0, location, None, 0)
        for location in (shellcon.CSIDL_DESKTOPDIRECTORY, shellcon.CSIDL_COMMON_DESKTOPDIRECTORY)
    ))


def file_key(path):
    return os.path.normcase(os.path.normpath(path))


def scan_folder(path):
    visible = []
    with os.scandir(path) as items:
        for item in items:
            try:
                attributes = item.stat(follow_symlinks=False).st_file_attributes
            except OSError:
                continue
            if not attributes & (FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM):
                visible.append(item.path)
    return sorted(visible, key=lambda item: os.path.basename(item).casefold())


def icon_bitmap(path, size, custom_icon=None, previews=True, circle=None):
    image = _icon_bitmap(path, size, custom_icon, previews)
    if image is None or not circle:
        return image
    from PIL import Image, ImageChops, ImageDraw

    diameter, dx, dy = circle
    left = image.width//2 - dx - diameter//2
    top = image.height//2 - dy - diameter//2
    mask = Image.new("L", (image.width*3, image.height*3))
    ImageDraw.Draw(mask).ellipse((left*3, top*3, (left+diameter)*3-1, (top+diameter)*3-1), fill=255)
    image = image.convert("RGBA")
    image.putalpha(ImageChops.multiply(image.getchannel("A"), mask.resize(image.size, Image.Resampling.BOX)))
    return image


def _icon_bitmap(path, size, custom_icon, previews):
    import ctypes
    from stat import FILE_ATTRIBUTE_OFFLINE

    from icon_extractor import SHFILEINFO, extract_shell_image_factory, hicon_to_pil, shell32, user32

    from PIL import Image
    if path == RECYCLE_BIN:
        return extract_shell_image_factory(path, size, icon_only=True)
    if custom_icon:
        try:
            with Image.open(custom_icon) as source:
                image = source.convert("RGBA")
                image.thumbnail((size, size), Image.Resampling.LANCZOS)
                if path.startswith("group:"):
                    from PIL import ImageChops, ImageDraw

                    mask = Image.new("L", image.size)
                    width, height = image.size
                    ImageDraw.Draw(mask).rounded_rectangle(
                        (0, 0, width-1, height-1), radius=min(16, max(8, min(width, height)//3)), fill=255,
                    )
                    image.putalpha(ImageChops.multiply(image.getchannel("A"), mask))
                return image
        except OSError:
            pass
    attributes = os.stat(path, follow_symlinks=False).st_file_attributes
    flags = 0x100  # SHGFI_ICON
    if attributes & (FILE_ATTRIBUTE_OFFLINE | 0x40000 | 0x400000):  # Recall on open or data access.
        flags |= 0x10  # SHGFI_USEFILEATTRIBUTES. Never fetch cloud file data for an icon.
    else:
        ext = os.path.splitext(path)[1].lower()
        preview = previews and ext in (".jpg", ".jpeg", ".png", ".webp", ".bmp", ".gif", ".tif", ".tiff", ".pdf")
        if preview and ext == ".pdf":
            try:
                import pypdfium2 as pdfium

                with pdfium.PdfDocument(path) as document:
                    page = document[0]
                    try:
                        bitmap = page.render(scale=size/max(page.get_size()))
                        try:
                            return bitmap.to_pil().convert("RGBA")
                        finally:
                            bitmap.close()
                    finally:
                        page.close()
            except (ImportError, OSError, ValueError, RuntimeError, IndexError):
                pass
        if preview and ext != ".pdf":
            try:
                with Image.open(path) as source:
                    source.thumbnail((size, size), Image.Resampling.LANCZOS)
                    return source.convert("RGBA")
            except (OSError, ValueError):
                pass
        image = extract_shell_image_factory(path, size, icon_only=not preview)
        if image is not None:
            return image
    info = SHFILEINFO()
    if shell32.SHGetFileInfoW(path, attributes, ctypes.byref(info), ctypes.sizeof(info), flags) and info.hIcon:
        try:
            return hicon_to_pil(info.hIcon, size=size)
        finally:
            user32.DestroyIcon(info.hIcon)


def file_identity(path):
    try:
        info = os.stat(path, follow_symlinks=False)
        return f"{info.st_dev}:{info.st_ino}" if info.st_ino else None
    except OSError:
        return None


def delete_files(owner, paths):
    result, aborted = shell.SHFileOperation((
        owner, shellcon.FO_DELETE, "\0".join(paths)+"\0", None,
        shellcon.FOF_ALLOWUNDO | shellcon.FOF_WANTNUKEWARNING, None, None,
    ))
    if result and not aborted:
        raise OSError(result, "Windows no pudo eliminar todos los elementos seleccionados.")
    return not aborted


def shortcut_target(path):
    if not path.lower().endswith(".lnk"):
        return path
    pythoncom.CoInitialize()
    link = None
    try:
        link = pythoncom.CoCreateInstance(shell.CLSID_ShellLink, None, pythoncom.CLSCTX_INPROC_SERVER, shell.IID_IShellLink)
        link.QueryInterface(pythoncom.IID_IPersistFile).Load(path)
        target, _ = link.GetPath(0)
        if not target:
            raise OSError("El acceso directo no tiene una ubicación de archivo.")
        return os.path.expandvars(target)
    finally:
        link = None
        pythoncom.CoUninitialize()


def folder_target(path):
    if os.path.isdir(path):
        return path
    if path.lower().endswith(".lnk"):
        try:
            target = shortcut_target(path)
            return target if os.path.isdir(target) else None
        except (OSError, pythoncom.com_error):
            pass
    return None


def folder_drop_target(owner, path):
    """Shell IDropTarget for a folder path or RECYCLE_BIN (in-proc shell32 object)."""
    desktop = shell.SHGetDesktopFolder()
    if path == RECYCLE_BIN:
        pidl = shell.SHGetSpecialFolderLocation(owner, shellcon.CSIDL_BITBUCKET)
        return desktop.GetUIObjectOf(owner, [pidl], pythoncom.IID_IDropTarget, 0)[1]
    pidl, _ = shell.SHILCreateFromPath(os.path.abspath(path), 0)
    parent = desktop.BindToObject(pidl[:-1], None, shell.IID_IShellFolder) if len(pidl) > 1 else desktop
    return parent.GetUIObjectOf(owner, [pidl[-1:]], pythoncom.IID_IDropTarget, 0)[1]


def move_files(owner, paths, destination, copy=False):
    paths = tuple(dict.fromkeys(paths))
    destination = os.path.abspath(destination)
    if not os.path.isdir(destination):
        raise OSError("La carpeta de destino ya no está disponible.")
    for path in paths:
        source = os.path.abspath(path)
        same_drive = file_key(os.path.splitdrive(source)[0]) == file_key(os.path.splitdrive(destination)[0])
        if file_key(source) == file_key(destination) or (
                os.path.isdir(source) and same_drive and file_key(os.path.commonpath((source, destination))) == file_key(source)):
            raise ValueError("Una carpeta no puede colocarse dentro de sí misma.")
    paths = tuple(p for p in paths if copy or file_key(os.path.dirname(os.path.abspath(p))) != file_key(destination))
    if not paths:
        return False
    flags = shellcon.FOF_ALLOWUNDO | shellcon.FOF_WANTNUKEWARNING
    if copy and any(file_key(os.path.dirname(os.path.abspath(p))) == file_key(destination) for p in paths):
        flags |= shellcon.FOF_RENAMEONCOLLISION
    result, aborted = shell.SHFileOperation((
        owner, shellcon.FO_COPY if copy else shellcon.FO_MOVE, "\0".join(paths)+"\0",
        destination, flags, None, None,
    ))
    if result and not aborted:
        raise OSError(result, "Windows no pudo completar la transferencia.")
    return not aborted


def has_clipboard_files():
    return bool(ctypes.windll.user32.IsClipboardFormatAvailable(win32clipboard.CF_HDROP))


def _open_clipboard():
    for attempt in range(5):
        try:
            win32clipboard.OpenClipboard()
            return True
        except win32clipboard.error:
            if attempt < 4:
                time.sleep(0.02)
    return False


def set_clipboard_files(paths, cut=False):
    resolved = tuple(dict.fromkeys(os.path.abspath(p) for p in paths if p and p != RECYCLE_BIN))
    if not resolved:
        return False
    dropfiles = struct.pack("<IiiII", 20, 0, 0, 0, 1) + "".join(p + "\0" for p in resolved).encode("utf-16-le") + b"\x00\x00"
    effect_fmt = win32clipboard.RegisterClipboardFormat(shellcon.CFSTR_PREFERREDDROPEFFECT)
    effect_data = struct.pack("<I", shellcon.DROPEFFECT_MOVE if cut else shellcon.DROPEFFECT_COPY)
    if not _open_clipboard():
        raise OSError("No se pudo abrir el portapapeles de Windows.")
    try:
        win32clipboard.EmptyClipboard()
        win32clipboard.SetClipboardData(win32clipboard.CF_HDROP, dropfiles)
        win32clipboard.SetClipboardData(effect_fmt, effect_data)
    finally:
        win32clipboard.CloseClipboard()
    return True


def get_clipboard_files():
    if not has_clipboard_files():
        return (), False
    if not _open_clipboard():
        return (), False
    raw_paths = ()
    is_cut = False
    try:
        if win32clipboard.IsClipboardFormatAvailable(win32clipboard.CF_HDROP):
            raw_paths = win32clipboard.GetClipboardData(win32clipboard.CF_HDROP) or ()
        effect_fmt = win32clipboard.RegisterClipboardFormat(shellcon.CFSTR_PREFERREDDROPEFFECT)
        if win32clipboard.IsClipboardFormatAvailable(effect_fmt):
            raw_eff = win32clipboard.GetClipboardData(effect_fmt)
            if isinstance(raw_eff, (bytes, bytearray)) and len(raw_eff) >= 4:
                eff = int.from_bytes(raw_eff[:4], "little")
                is_cut = bool(eff & shellcon.DROPEFFECT_MOVE) and not bool(eff & shellcon.DROPEFFECT_COPY)
    except win32clipboard.error:
        return (), False
    finally:
        win32clipboard.CloseClipboard()
    paths = tuple(dict.fromkeys(os.path.abspath(p) for p in raw_paths if p and os.path.lexists(p)))
    return paths, is_cut


def clear_clipboard():
    if not _open_clipboard():
        return
    try:
        win32clipboard.EmptyClipboard()
    except win32clipboard.error:
        pass
    finally:
        win32clipboard.CloseClipboard()


def show_in_explorer(paths):
    folders = {}
    for path in (paths,) if isinstance(paths, str) else paths:
        pidl, _ = shell.SHILCreateFromPath(path, 0)
        _, children = folders.setdefault(file_key(os.path.dirname(path)), (pidl[:-1], []))
        children.append(pidl[-1:])
    for parent, children in folders.values():
        shell.SHOpenFolderAndSelectItems(parent, children)


def open_shortcut_location(paths):
    paths = (paths,) if isinstance(paths, str) else paths
    pythoncom.CoInitialize()
    try:
        show_in_explorer(tuple(dict.fromkeys(shortcut_target(path) for path in paths)))
    finally:
        pythoncom.CoUninitialize()


def can_open_with(path):
    try:
        return not os.path.isdir(shortcut_target(path))
    except (OSError, pythoncom.com_error):
        return False


class _OPENASINFO(ctypes.Structure):
    _fields_ = [("pcszFile", wintypes.LPCWSTR), ("pcszClass", wintypes.LPCWSTR), ("oaifInFlags", wintypes.UINT)]


def open_with(owner, path):
    target = shortcut_target(path)
    if os.path.isdir(target):
        raise ValueError("Selecciona un archivo para elegir con qué aplicación abrirlo.")
    info = _OPENASINFO(target, None, 0x00000004)  # OAIF_EXEC. Default apps are chosen in Windows Settings.
    dialog = ctypes.windll.shell32.SHOpenWithDialog
    dialog.argtypes = (wintypes.HWND, ctypes.POINTER(_OPENASINFO))
    dialog.restype = ctypes.c_long
    pythoncom.CoInitialize()
    try:
        result = dialog(owner, ctypes.byref(info))
    finally:
        pythoncom.CoUninitialize()
    if result < 0 and result & 0xffff != winerror.ERROR_CANCELLED and result != -2147467260:
        raise OSError(result, "Windows no pudo mostrar Abrir con.")


def choose_default_application(owner):
    pythoncom.CoInitialize()
    try:
        shell.ShellExecuteEx(hwnd=owner, lpVerb="open", lpFile="ms-settings:defaultapps",
                             nShow=win32con.SW_SHOWNORMAL)
    finally:
        pythoncom.CoUninitialize()


def _item_context(owner, paths):
    pidls = [shell.SHGetSpecialFolderLocation(owner, shellcon.CSIDL_BITBUCKET) if path == RECYCLE_BIN
             else shell.SHILCreateFromPath(path, 0)[0] for path in paths]
    if len({file_key(os.path.dirname(path)) for path in paths}) == 1:
        parent = shell.SHGetDesktopFolder()
        if len(pidls[0]) > 1:
            parent = parent.BindToObject(pidls[0][:-1], None, shell.IID_IShellFolder)
        _, context = parent.GetUIObjectOf(owner, [pidl[-1:] for pidl in pidls], shell.IID_IContextMenu, 0)
        return context
    items = shell.SHCreateShellItemArrayFromIDLists(pidls)
    return items.BindToHandler(None, shell.BHID_SFUIObject, shell.IID_IContextMenu)


def show_item_properties(owner, paths):
    paths = (paths,) if isinstance(paths, str) else tuple(paths)
    pythoncom.CoInitialize()
    context = None
    try:
        if paths == (RECYCLE_BIN,):
            pidl = shell.SHGetSpecialFolderLocation(owner, shellcon.CSIDL_BITBUCKET)
            shell.ShellExecuteEx(hwnd=owner, fMask=shellcon.SEE_MASK_INVOKEIDLIST,
                                 lpVerb="properties", lpIDList=pidl, nShow=win32con.SW_SHOWNORMAL)
        elif len(paths) == 1:
            shell.ShellExecuteEx(hwnd=owner, fMask=shellcon.SEE_MASK_INVOKEIDLIST, lpVerb="properties",
                                 lpFile=paths[0], nShow=win32con.SW_SHOWNORMAL)
        elif paths:
            context = _item_context(owner, paths)
            menu = win32gui.CreatePopupMenu()
            try:
                context.QueryContextMenu(menu, 0, 16, 0x7fff, shellcon.CMF_NORMAL)
                context.InvokeCommand((0, owner, "properties", None, None, win32con.SW_SHOWNORMAL, 0, 0))
            finally:
                win32gui.DestroyMenu(menu)
    finally:
        context = None
        pythoncom.CoUninitialize()


def compress_files(paths, destination):
    import tempfile
    import zipfile

    temporary = None
    try:
        with tempfile.NamedTemporaryFile(dir=os.path.dirname(destination), suffix=".zip", delete=False) as output:
            temporary = output.name
        excluded = {file_key(destination), file_key(temporary)}
        names = set()
        with zipfile.ZipFile(temporary, "w", zipfile.ZIP_DEFLATED) as archive:
            for path in paths:
                name = os.path.basename(os.path.normpath(path))
                base, ext = os.path.splitext(name)
                suffix = 2
                while name.casefold() in names:
                    name = f"{base} ({suffix}){ext}"
                    suffix += 1
                names.add(name.casefold())
                if not os.path.isdir(path):
                    archive.write(path, name)
                    continue
                def failed(error):
                    raise error
                for folder, dirs, files in os.walk(path, onerror=failed):
                    if os.path.islink(folder) or any(os.path.islink(os.path.join(folder, child)) for child in dirs):
                        raise OSError("La carpeta contiene enlaces. Selecciona los archivos originales para comprimirlos.")
                    relative = os.path.relpath(folder, path)
                    member = name if relative == "." else os.path.join(name, relative)
                    archive.write(folder, member)
                    for filename in files:
                        item = os.path.join(folder, filename)
                        if file_key(item) not in excluded:
                            archive.write(item, os.path.join(member, filename))
        os.replace(temporary, destination)
        temporary = None
    finally:
        if temporary:
            os.remove(temporary)


class _FileDragSource:
    _com_interfaces_ = [pythoncom.IID_IDropSource]
    _public_methods_ = ["QueryContinueDrag", "GiveFeedback"]

    def __init__(self, over_widget):
        self.over_widget = over_widget
        self.local_drop = None
        self.external_drop = False
        self.drop_point = None
        self._outlook_hwnd_cache = {}
        self.move_cursor = win32gui.LoadCursor(0, win32con.IDC_SIZEALL)
        self.blocked_cursor = win32gui.LoadCursor(0, win32con.IDC_NO)
        self.copy_cursor = win32gui.LoadCursor(0, win32con.IDC_ARROW)

    def _is_outlook_point(self, pt):
        try:
            hwnd = win32gui.WindowFromPoint(pt)
            root_hwnd = (win32gui.GetAncestor(hwnd, 2) or hwnd) if hwnd else 0
            if not root_hwnd:
                return False
            cached = self._outlook_hwnd_cache.get(root_hwnd)
            if cached is None:
                from window_utils import is_outlook_hwnd

                if len(self._outlook_hwnd_cache) >= 32:
                    self._outlook_hwnd_cache.clear()
                cached = is_outlook_hwnd(root_hwnd)
                self._outlook_hwnd_cache[root_hwnd] = cached
            return cached
        except Exception:
            return False

    def QueryContinueDrag(self, escape, keys):
        if escape or keys & win32con.MK_RBUTTON:
            return winerror.DRAGDROP_S_CANCEL
        if keys & win32con.MK_LBUTTON:
            return 0
        point = win32gui.GetCursorPos()
        zone = self.over_widget(*point)
        if zone:
            if zone != "blocked":
                self.local_drop = point
            return winerror.DRAGDROP_S_CANCEL
        self.external_drop = True
        self.drop_point = point
        if self._is_outlook_point(point):
            return winerror.DRAGDROP_S_CANCEL
        return winerror.DRAGDROP_S_DROP

    def GiveFeedback(self, effect):
        pt = win32gui.GetCursorPos()
        zone = self.over_widget(*pt)
        if zone:
            win32gui.SetCursor(self.blocked_cursor if zone == "blocked" else self.move_cursor)
            return 0
        if effect == shellcon.DROPEFFECT_NONE and self._is_outlook_point(pt):
            win32gui.SetCursor(self.copy_cursor)
            return 0
        return winerror.DRAGDROP_S_USEDEFAULTCURSORS


def drag_files(paths, over_widget, external_info=None):
    import ctypes
    from win32com.server.util import wrap

    pythoncom.OleInitialize()
    try:
        pidls = [shell.SHILCreateFromPath(path, 0)[0] for path in paths]
        data = shell.SHCreateShellItemArrayFromIDLists(pidls).BindToHandler(
            None, shell.BHID_DataObject, pythoncom.IID_IDataObject,
        )
        source = _FileDragSource(over_widget)
        try:
            effect = pythoncom.DoDragDrop(data, wrap(source, pythoncom.IID_IDropSource),
                                          shellcon.DROPEFFECT_COPY | shellcon.DROPEFFECT_MOVE | shellcon.DROPEFFECT_LINK)
            if source.external_drop and effect != shellcon.DROPEFFECT_MOVE:
                # Explorer can return NONE after performing an optimized move itself.
                for name in (shellcon.CFSTR_LOGICALPERFORMEDDROPEFFECT, shellcon.CFSTR_PERFORMEDDROPEFFECT):
                    fmt = win32clipboard.RegisterClipboardFormat(name)
                    try:
                        medium = data.GetData((fmt, None, pythoncom.DVASPECT_CONTENT, -1, pythoncom.TYMED_HGLOBAL))
                    except pythoncom.com_error:
                        continue
                    effect = int.from_bytes(medium.data[:4], "little")
                    break
        except pythoncom.com_error as exc:
            if exc.hresult != winerror.DRAGDROP_S_CANCEL:
                raise
            effect = shellcon.DROPEFFECT_NONE
        finally:
            del data
        if external_info is not None:
            external_info["external_drop"] = source.external_drop
            external_info["effect"] = int(effect)
            external_info["point"] = source.drop_point
        return source.local_drop, effect == shellcon.DROPEFFECT_MOVE
    finally:
        ctypes.windll.ole32.OleUninitialize()


def _command_verb(context, command):
    try:
        verb = context.GetCommandString(command, shellcon.GCS_VERBW)
        if isinstance(verb, bytes):
            verb = verb.decode("utf-16-le" if b"\0" in verb[:-1] else "utf-8")
        return verb.rstrip("\0").lower()
    except (AttributeError, TypeError, ValueError, pythoncom.com_error):
        return ""


def empty_recycle_bin(owner):
    try:
        shell.SHEmptyRecycleBin(owner, None, 0)
    except pythoncom.com_error as exc:
        if exc.hresult & 0xffff != winerror.ERROR_CANCELLED:
            raise


def recycle_bin_menu(owner, x, y, desktop_options=False, aligned=False):
    menu = win32gui.CreatePopupMenu()
    try:
        for command, label in ((1, "Abrir"), (2, "Vaciar Papelera…"), (3, "Propiedades")):
            win32gui.AppendMenu(menu, win32con.MF_STRING, command, label)
        if desktop_options:
            win32gui.AppendMenu(menu, win32con.MF_SEPARATOR, 0, None)
            win32gui.AppendMenu(menu, win32con.MF_STRING, 15, "Actualizar escritorio\tF5")
            win32gui.AppendMenu(menu, win32con.MF_STRING | (win32con.MF_CHECKED if aligned else 0),
                               5, "Alinear iconos a la cuadrícula")
            win32gui.AppendMenu(menu, win32con.MF_STRING, 6, "Traer icono al frente de los widgets")
            win32gui.AppendMenu(menu, win32con.MF_STRING, 7, "Enviar icono detrás de los widgets")
        try:
            win32gui.SetForegroundWindow(owner)
        except win32gui.error:
            pass
        command = win32gui.TrackPopupMenu(
            menu, win32con.TPM_RETURNCMD | win32con.TPM_RIGHTBUTTON, x, y, 0, owner, None,
        )
        win32gui.PostMessage(owner, win32con.WM_NULL, 0, 0)
        if command == 1:
            shell.ShellExecuteEx(hwnd=owner, lpVerb="open", lpFile="shell:RecycleBinFolder",
                                 nShow=win32con.SW_SHOWNORMAL)
        elif command == 2:
            empty_recycle_bin(owner)
        elif command == 3:
            show_item_properties(owner, RECYCLE_BIN)
        elif command in (5, 6, 7, 15):
            return {5: "align", 6: "front", 7: "back", 15: "refresh"}[command]
        return "invoked" if command else None
    finally:
        win32gui.DestroyMenu(menu)


def shell_menu(owner, paths, x, y, can_ungroup=False, extended=False, desktop_options=False, aligned=False):
    paths = (paths,) if isinstance(paths, str) else tuple(paths)
    if paths == (RECYCLE_BIN,):
        pythoncom.CoInitialize()
        try:
            try:
                result = _native_shell_menu(owner, paths, x, y, extended=extended,
                                            desktop_options=desktop_options, aligned=aligned)
            except (pythoncom.com_error, win32gui.error, AttributeError, TypeError):
                result = "fallback"
            if result == "fallback":
                return recycle_bin_menu(owner, x, y, desktop_options=desktop_options, aligned=aligned)
            return result
        finally:
            pythoncom.CoUninitialize()
    return _native_shell_menu(owner, paths, x, y, can_ungroup=can_ungroup, extended=extended,
                              desktop_options=desktop_options, aligned=aligned)


class _MeasureItem(ctypes.Structure):
    _fields_ = [("kind", wintypes.UINT), ("control", wintypes.UINT), ("command", wintypes.UINT),
                ("width", wintypes.UINT), ("height", wintypes.UINT), ("data", ctypes.c_size_t)]


class _DrawItem(ctypes.Structure):
    _fields_ = [("kind", wintypes.UINT), ("control", wintypes.UINT), ("command", wintypes.UINT),
                ("action", wintypes.UINT), ("state", wintypes.UINT), ("menu", wintypes.HMENU),
                ("dc", wintypes.HDC), ("rect", wintypes.RECT), ("data", ctypes.c_size_t)]


class _ShellMenuAccents:
    def __init__(self, menu, point, commands):
        import win32gui_struct
        from custom_menu import CustomMenu
        from window_utils import get_screen_metrics

        self.menu = menu
        self.items = {}
        self.scale = get_screen_metrics(point=point)["dpi_scale"]
        self.font, _, _, self.bold = CustomMenu._get_fonts(self.scale)
        for index in range(win32gui.GetMenuItemCount(menu)):
            command = win32gui.GetMenuItemID(menu, index)
            if command not in commands:
                continue
            buf, extras = win32gui_struct.EmptyMENUITEMINFO()
            win32gui.GetMenuItemInfo(menu, index, True, buf)
            item = win32gui_struct.UnpackMENUITEMINFO(buf)
            if not item.text or item.fType & win32con.MFT_OWNERDRAW:
                continue
            label, _, hint = item.text.replace("&", "").partition("\t")
            color = CustomMenu.YELLOW if command == 8 else CustomMenu.RED
            self.items[command] = label, hint, color
            buf, extras = win32gui_struct.PackMENUITEMINFO(
                fType=item.fType | win32con.MFT_OWNERDRAW, dwItemData=item.dwItemData)
            win32gui.SetMenuItemInfo(menu, index, True, buf)

    def handle(self, message, lparam):
        from PIL import Image, ImageDraw, ImageWin

        measure = message == win32con.WM_MEASUREITEM
        item = (_MeasureItem if measure else _DrawItem).from_address(lparam)
        if item.kind != win32con.ODT_MENU or item.command not in self.items:
            return False
        label, hint, color = self.items[item.command]
        if measure:
            item.width = round(self.bold.getlength(label) + self.font.getlength(hint) + 58*self.scale)
            item.height = round(26*self.scale)
            return True
        if item.menu != self.menu:
            return False
        r = item.rect
        width, height = r.right-r.left, r.bottom-r.top
        selected = item.state & win32con.ODS_SELECTED
        image = Image.new("RGB", (width, height), "#353942" if selected else "#1c1e24")
        draw = ImageDraw.Draw(image)
        if item.state & (win32con.ODS_DISABLED | win32con.ODS_GRAYED):
            color = "#999da8"
        draw.text((round(28*self.scale), height//2), label, font=self.bold, fill=color, anchor="lm")
        if hint:
            draw.text((width-round(12*self.scale), height//2), hint, font=self.font, fill="#ced1da", anchor="rm")
        ImageWin.Dib(image).draw(item.dc, (r.left, r.top, r.right, r.bottom))
        return True


def _native_shell_menu(owner, paths, x, y, can_ungroup=False, extended=False, desktop_options=False, aligned=False):
    from desktop_widgets import SUBCLASSPROC, comctl32

    system = paths == (RECYCLE_BIN,)
    context = _item_context(owner, paths)
    menu = win32gui.CreatePopupMenu()
    first_command = 16
    rename_command, ungroup_command, explorer_command = 1, 2, 3
    custom = {4: "compress", 5: "align", 6: "front", 7: "back", 8: "icon", 9: "reset_icon", 10: "delete",
              11: "properties", 12: "open_with", 13: "shortcut_location", 14: "default_application", 15: "refresh"}
    installed = False
    accents = None
    accent_commands = {ungroup_command, 8, 9, 10}
    subclass_id = 754
    menu2 = menu3 = None
    try:
        menu3 = context.QueryInterface(shell.IID_IContextMenu3)
    except (AttributeError, TypeError, pythoncom.com_error):
        try:
            menu2 = context.QueryInterface(shell.IID_IContextMenu2)
        except (AttributeError, TypeError, pythoncom.com_error):
            pass

    @SUBCLASSPROC
    def dispatch(hwnd, message, wparam, lparam, subclass, data):
        if message in (win32con.WM_INITMENUPOPUP, win32con.WM_DRAWITEM, win32con.WM_MEASUREITEM, win32con.WM_MENUCHAR):
            try:
                if accents and lparam and message in (win32con.WM_DRAWITEM, win32con.WM_MEASUREITEM):
                    if accents.handle(message, lparam):
                        return 1
                if menu3:
                    return menu3.HandleMenuMsg2(message, wparam, lparam) or 0
                if menu2 and message != win32con.WM_MENUCHAR:
                    menu2.HandleMenuMsg(message, wparam, lparam)
                    return int(message != win32con.WM_INITMENUPOPUP)
            except Exception:
                pass
        return comctl32.DefSubclassProc(hwnd, message, wparam, lparam)

    try:
        flags = (shellcon.CMF_NORMAL if system else shellcon.CMF_ITEMMENU) | (shellcon.CMF_EXTENDEDVERBS if extended else 0)
        context.QueryContextMenu(menu, 0, first_command, 0x7fff, flags)
        if system and not win32gui.GetMenuItemCount(menu):
            return "fallback"
        if not system:
            existing_verbs = set()
            for index in range(win32gui.GetMenuItemCount(menu)-1, -1, -1):
                command = win32gui.GetMenuItemID(menu, index)
                verb = _command_verb(context, command-first_command) if command >= first_command else ""
                existing_verbs.add(verb)
                if verb == "delete":
                    accent_commands.add(command)
                if command == -1:
                    text = ctypes.create_unicode_buffer(256)
                    get_label = ctypes.windll.user32.GetMenuStringW
                    get_label.argtypes = (wintypes.HMENU, wintypes.UINT, wintypes.LPWSTR, ctypes.c_int, wintypes.UINT)
                    get_label.restype = ctypes.c_int
                    get_label(menu, index, text, len(text), win32con.MF_BYPOSITION)
                    label = text.value.replace("&", "").lower()
                    if label.startswith(("abrir con", "open with")):
                        existing_verbs.add("openwith")
                if verb in ("rename", "properties"):
                    win32gui.DeleteMenu(menu, index, win32con.MF_BYPOSITION)
        win32gui.AppendMenu(menu, win32con.MF_SEPARATOR, 0, None)
        # The widget owns the editable label. Explorer's rename verb needs its own view.
        if len(paths) == 1 and not system:
            win32gui.AppendMenu(menu, win32con.MF_STRING, rename_command, "Renombrar\tF2")
            win32gui.AppendMenu(menu, win32con.MF_STRING, 8, "Cambiar icono…")
            win32gui.AppendMenu(menu, win32con.MF_STRING, 9, "Restaurar icono o miniatura")
        if not system:
            if len(paths) == 1 and can_open_with(paths[0]):
                if not existing_verbs & {"openas", "openwith"}:
                    win32gui.AppendMenu(menu, win32con.MF_STRING, 12, "Abrir con…")
                win32gui.AppendMenu(menu, win32con.MF_STRING, 14, "Elegir aplicación predeterminada…")
            if all(path.lower().endswith(".lnk") for path in paths) and not existing_verbs & {"opencontaining", "opencontainingfolder", "openfilelocation"}:
                win32gui.AppendMenu(menu, win32con.MF_STRING, 13, "Abrir ubicación del archivo")
            win32gui.AppendMenu(menu, win32con.MF_STRING, 11, "Propiedades")
            win32gui.AppendMenu(menu, win32con.MF_STRING, 10, "Eliminar…\tSupr")
            win32gui.AppendMenu(menu, win32con.MF_STRING, explorer_command, "Mostrar en el Explorador")
            win32gui.AppendMenu(menu, win32con.MF_STRING, 4, "Comprimir a ZIP…")
        if desktop_options:
            win32gui.AppendMenu(menu, win32con.MF_SEPARATOR, 0, None)
            win32gui.AppendMenu(menu, win32con.MF_STRING, 15, "Actualizar escritorio\tF5")
            win32gui.AppendMenu(menu, win32con.MF_STRING | (win32con.MF_CHECKED if aligned else 0), 5, "Alinear iconos a la cuadrícula")
            win32gui.AppendMenu(menu, win32con.MF_STRING, 6, "Traer iconos al frente de los widgets")
            win32gui.AppendMenu(menu, win32con.MF_STRING, 7, "Enviar iconos detrás de los widgets")
        if can_ungroup:
            win32gui.AppendMenu(menu, win32con.MF_STRING, ungroup_command, "Sacar del grupo")
        if menu2 or menu3 or not system:
            installed = comctl32.SetWindowSubclass(owner, dispatch, subclass_id, 0)
        if installed and not system:
            accents = _ShellMenuAccents(menu, (x, y), accent_commands)
        if system:
            try:
                win32gui.SetForegroundWindow(owner)
            except win32gui.error:
                pass
        command = win32gui.TrackPopupMenu(
            menu, win32con.TPM_RETURNCMD | win32con.TPM_RIGHTBUTTON, x, y, 0, owner, None,
        )
        if system:
            win32gui.PostMessage(owner, win32con.WM_NULL, 0, 0)
        if command in custom:
            return custom[command]
        if command == rename_command:
            return "rename"
        if command == ungroup_command:
            return "ungroup"
        if command == explorer_command:
            show_in_explorer(paths)
            return "invoked"
        if command and command >= first_command:
            verb = _command_verb(context, command-first_command)
            if verb in ("delete", "rename") and not system:
                return verb
            context.InvokeCommand((0, owner, command - first_command, None, None, win32con.SW_SHOWNORMAL, 0, 0))
            return "invoked"
    finally:
        if installed:
            comctl32.RemoveWindowSubclass(owner, dispatch, subclass_id)
        win32gui.DestroyMenu(menu)
