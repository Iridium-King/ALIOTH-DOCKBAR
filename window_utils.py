import os
import subprocess
from collections import OrderedDict
from functools import lru_cache
import ctypes
from ctypes import wintypes
import tkinter as tk


def launch_target(target, args=""):
    """Open a Windows app, file or URI with the registered handler."""
    target = target.strip()
    args = (args or "").strip()
    name = target.lower()
    if name in ("explorer.exe", "explorer") and args.lower().startswith("shell:"):
        subprocess.Popen(["explorer.exe", args])
    elif args and not name.startswith(("http://", "https://", "shell:")):
        os.startfile(target, arguments=args)
    else:
        os.startfile(target)


user32 = ctypes.windll.user32
gdi32 = ctypes.windll.gdi32
kernel32 = ctypes.windll.kernel32

HWND_TOPMOST = ctypes.c_void_p(-1).value
GA_ROOT = 2
GWL_EXSTYLE = -20
GWLP_HWNDPARENT = -8
WS_EX_TOOLWINDOW = 0x00000080
WS_EX_LAYERED = 0x00080000
WS_EX_APPWINDOW = 0x00040000
WS_EX_NOACTIVATE = 0x08000000
SWP_NOSIZE = 0x0001
SWP_NOMOVE = 0x0002
SWP_NOZORDER = 0x0004
SWP_FRAMECHANGED = 0x0020
SWP_NOACTIVATE = 0x0010
SWP_SHOWWINDOW = 0x0040
ULW_ALPHA = 0x00000002
AC_SRC_OVER = 0
AC_SRC_ALPHA = 1

class BITMAPINFOHEADER(ctypes.Structure):
    _fields_ = [
        ("biSize", wintypes.DWORD),
        ("biWidth", wintypes.LONG),
        ("biHeight", wintypes.LONG),
        ("biPlanes", wintypes.WORD),
        ("biBitCount", wintypes.WORD),
        ("biCompression", wintypes.DWORD),
        ("biSizeImage", wintypes.DWORD),
        ("biXPelsPerMeter", wintypes.LONG),
        ("biYPelsPerMeter", wintypes.LONG),
        ("biClrUsed", wintypes.DWORD),
        ("biClrImportant", wintypes.DWORD),
    ]

class BLENDFUNCTION(ctypes.Structure):
    _fields_ = [
        ("BlendOp", ctypes.c_byte),
        ("BlendFlags", ctypes.c_byte),
        ("SourceConstantAlpha", ctypes.c_byte),
        ("AlphaFormat", ctypes.c_byte),
    ]

# Proper 64-bit Win32 ctypes prototypes (prevents OverflowError on handles > 0x7FFFFFFF)
user32.CreateWindowExW.argtypes = [
    wintypes.DWORD, wintypes.LPCWSTR, wintypes.LPCWSTR, wintypes.DWORD,
    ctypes.c_int, ctypes.c_int, ctypes.c_int, ctypes.c_int,
    wintypes.HWND, wintypes.HMENU, wintypes.HINSTANCE, wintypes.LPVOID
]
user32.CreateWindowExW.restype = wintypes.HWND

user32.GetAncestor.argtypes = [wintypes.HWND, wintypes.UINT]
user32.GetAncestor.restype = wintypes.HWND

user32.GetWindowLongW.argtypes = [wintypes.HWND, ctypes.c_int]
user32.GetWindowLongW.restype = wintypes.LONG

user32.SetWindowLongW.argtypes = [wintypes.HWND, ctypes.c_int, wintypes.LONG]
user32.SetWindowLongW.restype = wintypes.LONG

user32.SetWindowLongPtrW.argtypes = [wintypes.HWND, ctypes.c_int, ctypes.c_void_p]
user32.SetWindowLongPtrW.restype = ctypes.c_void_p

user32.SetWindowPos.argtypes = [
    wintypes.HWND, wintypes.HWND,
    ctypes.c_int, ctypes.c_int, ctypes.c_int, ctypes.c_int,
    wintypes.UINT
]
user32.SetWindowPos.restype = wintypes.BOOL

user32.GetWindowRect.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.RECT)]
user32.GetWindowRect.restype = wintypes.BOOL

user32.GetForegroundWindow.restype = wintypes.HWND
user32.GetWindowThreadProcessId.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.DWORD)]
user32.GetWindowThreadProcessId.restype = wintypes.DWORD
user32.AttachThreadInput.argtypes = [wintypes.DWORD, wintypes.DWORD, wintypes.BOOL]
user32.AttachThreadInput.restype = wintypes.BOOL
user32.BringWindowToTop.argtypes = [wintypes.HWND]
user32.BringWindowToTop.restype = wintypes.BOOL
user32.SetForegroundWindow.argtypes = [wintypes.HWND]
user32.SetForegroundWindow.restype = wintypes.BOOL
user32.SetFocus.argtypes = [wintypes.HWND]
user32.SetFocus.restype = wintypes.HWND
user32.IsWindow.argtypes = [wintypes.HWND]
user32.IsWindow.restype = wintypes.BOOL
user32.IsWindowVisible.argtypes = [wintypes.HWND]
user32.IsWindowVisible.restype = wintypes.BOOL
user32.SwitchToThisWindow.argtypes = [wintypes.HWND, wintypes.BOOL]
kernel32.GetCurrentThreadId.restype = wintypes.DWORD
kernel32.OpenProcess.argtypes = [wintypes.DWORD, wintypes.BOOL, wintypes.DWORD]
kernel32.OpenProcess.restype = wintypes.HANDLE
kernel32.QueryFullProcessImageNameW.argtypes = [wintypes.HANDLE, wintypes.DWORD, wintypes.LPWSTR, ctypes.POINTER(wintypes.DWORD)]
kernel32.QueryFullProcessImageNameW.restype = wintypes.BOOL
kernel32.CloseHandle.argtypes = [wintypes.HANDLE]
kernel32.CloseHandle.restype = wintypes.BOOL

class _MONITORINFO(ctypes.Structure):
    _fields_ = [
        ("cbSize", wintypes.DWORD),
        ("rcMonitor", wintypes.RECT),
        ("rcWork", wintypes.RECT),
        ("dwFlags", wintypes.DWORD),
    ]

user32.MonitorFromWindow.argtypes = [wintypes.HWND, wintypes.DWORD]
user32.MonitorFromWindow.restype = ctypes.c_void_p

user32.MonitorFromPoint.argtypes = [wintypes.POINT, wintypes.DWORD]
user32.MonitorFromPoint.restype = ctypes.c_void_p

user32.GetMonitorInfoW.argtypes = [ctypes.c_void_p, ctypes.POINTER(_MONITORINFO)]
user32.GetMonitorInfoW.restype = wintypes.BOOL

try:
    _shcore = ctypes.windll.shcore
    _shcore.GetDpiForMonitor.argtypes = [ctypes.c_void_p, ctypes.c_int, ctypes.POINTER(wintypes.UINT), ctypes.POINTER(wintypes.UINT)]
    _shcore.GetDpiForMonitor.restype = ctypes.HRESULT
except Exception:
    _shcore = None

user32.GetWindow.argtypes = [wintypes.HWND, wintypes.UINT]
user32.GetWindow.restype = wintypes.HWND

user32.WindowFromPoint.argtypes = [wintypes.POINT]
user32.WindowFromPoint.restype = wintypes.HWND

user32.GetDC.argtypes = [wintypes.HWND]
user32.GetDC.restype = wintypes.HDC

user32.ReleaseDC.argtypes = [wintypes.HWND, wintypes.HDC]
user32.ReleaseDC.restype = ctypes.c_int

user32.UpdateLayeredWindow.argtypes = [
    wintypes.HWND, wintypes.HDC,
    ctypes.POINTER(wintypes.POINT), ctypes.POINTER(wintypes.SIZE),
    wintypes.HDC, ctypes.POINTER(wintypes.POINT),
    wintypes.COLORREF, ctypes.POINTER(BLENDFUNCTION), wintypes.DWORD
]
user32.UpdateLayeredWindow.restype = wintypes.BOOL

gdi32.CreateCompatibleDC.argtypes = [wintypes.HDC]
gdi32.CreateCompatibleDC.restype = wintypes.HDC

gdi32.DeleteDC.argtypes = [wintypes.HDC]
gdi32.DeleteDC.restype = wintypes.BOOL

gdi32.CreateDIBSection.argtypes = [
    wintypes.HDC, ctypes.POINTER(BITMAPINFOHEADER), wintypes.UINT,
    ctypes.POINTER(ctypes.c_void_p), wintypes.HANDLE, wintypes.DWORD
]
gdi32.CreateDIBSection.restype = wintypes.HBITMAP

gdi32.SelectObject.argtypes = [wintypes.HDC, wintypes.HGDIOBJ]
gdi32.SelectObject.restype = wintypes.HGDIOBJ

gdi32.DeleteObject.argtypes = [wintypes.HGDIOBJ]
gdi32.CreateRectRgn.argtypes = [ctypes.c_int, ctypes.c_int, ctypes.c_int, ctypes.c_int]
gdi32.CreateRectRgn.restype = wintypes.HRGN
user32.SetWindowRgn.argtypes = [wintypes.HWND, wintypes.HRGN, wintypes.BOOL]
user32.SetWindowRgn.restype = ctypes.c_int
gdi32.DeleteObject.restype = wintypes.BOOL

_shared_hidden_owner = None
_hidden_owners = {}

def get_hidden_owner_hwnd(group="default"):
    global _shared_hidden_owner
    key = str(group or "default")
    hwnd = _hidden_owners.get(key)
    if hwnd and user32.IsWindow(hwnd):
        return hwnd
    try:
        hwnd = user32.CreateWindowExW(
            0, "Static", f"AliothHiddenOwner_{key}", 0,
            0, 0, 0, 0, None, None, None, None
        )
    except Exception as e:
        print(f"[WindowUtils] Error creating hidden owner ({key}): {e}")
        hwnd = 0
    _hidden_owners[key] = hwnd
    if key == "default":
        _shared_hidden_owner = hwnd
    return hwnd

def set_tool_window(tk_win, owner_hwnd=None, layered=False, no_activate=False, owner_group="default"):
    """
    Guarantees that a Tkinter window NEVER appears in the Windows Taskbar
    or Alt+Tab switcher under Windows 10/11.
    Optionally enables WS_EX_LAYERED for true per-pixel alpha via UpdateLayeredWindow,
    and WS_EX_NOACTIVATE so clicks on floating dock surfaces don't steal foreground focus.
    Use distinct owner_group names for surfaces that must maintain independent Win32 Z-order
    (e.g. Dockbar vs individual Desktop Widgets) so TOPMOST/NOTOPMOST on one never drags another.
    """
    try:
        tk_win.update_idletasks()
        inner_hwnd = tk_win.winfo_id()
        top_hwnd = user32.GetAncestor(inner_hwnd, GA_ROOT) or inner_hwnd

        target_owner = owner_hwnd if owner_hwnd else get_hidden_owner_hwnd(owner_group)
        if target_owner and top_hwnd != target_owner:
            user32.SetWindowLongPtrW(top_hwnd, GWLP_HWNDPARENT, target_owner)

        style = user32.GetWindowLongW(top_hwnd, GWL_EXSTYLE)
        style = (style | WS_EX_TOOLWINDOW) & ~WS_EX_APPWINDOW
        if layered:
            style |= WS_EX_LAYERED
        if no_activate:
            style |= WS_EX_NOACTIVATE
        user32.SetWindowLongW(top_hwnd, GWL_EXSTYLE, style)
        user32.SetWindowPos(
            top_hwnd, 0, 0, 0, 0, 0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED | SWP_NOACTIVATE
        )
        return top_hwnd
    except Exception as e:
        print(f"[WindowUtils] Error setting tool window: {e}")
        return None


def force_window_foreground(tk_win, top_hwnd=None, focus_widget=None):
    """
    Reliably grants Win32 foreground and keyboard focus to an overrideredirect tool window
    even when opened from a WS_EX_NOACTIVATE dockbar or hover timer.
    Uses standard Win32 AttachThreadInput (zero hooks).
    """
    if not tk_win or not tk_win.winfo_exists():
        return
    try:
        hwnd = top_hwnd or user32.GetAncestor(tk_win.winfo_id(), GA_ROOT) or tk_win.winfo_id()
        ex = user32.GetWindowLongW(hwnd, GWL_EXSTYLE)
        if ex & WS_EX_NOACTIVATE:
            user32.SetWindowLongW(hwnd, GWL_EXSTYLE, ex & ~WS_EX_NOACTIVATE)
            user32.SetWindowPos(
                hwnd, 0, 0, 0, 0, 0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED | SWP_NOACTIVATE
            )

        fg_hwnd = user32.GetForegroundWindow()
        cur_tid = kernel32.GetCurrentThreadId()
        fg_tid = user32.GetWindowThreadProcessId(fg_hwnd, None) if fg_hwnd else 0

        attached = False
        if fg_tid and fg_tid != cur_tid:
            attached = bool(user32.AttachThreadInput(fg_tid, cur_tid, True))
        try:
            user32.SetWindowPos(
                hwnd, HWND_TOPMOST, 0, 0, 0, 0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW
            )
            user32.BringWindowToTop(hwnd)
            ok = user32.SetForegroundWindow(hwnd)
            if not ok and fg_hwnd and user32.IsWindowVisible(hwnd):
                user32.SwitchToThisWindow(hwnd, True)
            user32.SetFocus(hwnd)
        finally:
            if attached:
                user32.AttachThreadInput(fg_tid, cur_tid, False)

        tk_win.lift()
        tk_win.focus_force()
        if focus_widget and focus_widget.winfo_exists():
            focus_widget.focus_set()
    except Exception:
        try:
            tk_win.focus_force()
            if focus_widget and focus_widget.winfo_exists():
                focus_widget.focus_set()
        except Exception:
            pass

_surface_cache = {}  # top_hwnd -> (w, h, hdc_mem, hbm, old_bm, bits_ptr)
_native_blur = {}


class _AccentPolicy(ctypes.Structure):
    _fields_ = [('state', ctypes.c_int), ('flags', ctypes.c_int),
                ('color', ctypes.c_uint32), ('animation', ctypes.c_int)]


class _CompositionData(ctypes.Structure):
    _fields_ = [('attribute', ctypes.c_int), ('data', ctypes.c_void_p), ('size', ctypes.c_size_t)]


def _set_blur_policy(hwnd, enabled):
    try:
        function = user32.SetWindowCompositionAttribute
        function.argtypes = [wintypes.HWND, ctypes.POINTER(_CompositionData)]
        function.restype = wintypes.BOOL
        policy = _AccentPolicy(3 if enabled else 0, 0, 0, 0)
        data = _CompositionData(19, ctypes.cast(ctypes.byref(policy), ctypes.c_void_p), ctypes.sizeof(policy))
        return bool(function(hwnd, ctypes.byref(data)))
    except (OSError, AttributeError):
        return False


def set_native_blur(hwnd, enabled, box=None, radius=0, clip=None, polygons=()):
    previous = _native_blur.get(hwnd)
    if not enabled:
        if previous:
            _native_blur.pop(hwnd, None)
            _set_blur_policy(hwnd, False)
            set_window_clip(hwnd, clip)
        return True
    if not hwnd or box is None:
        return False
    state = {'box': tuple(round(value) for value in box), 'radius': max(0, round(radius)),
             'clip': tuple(clip) if clip is not None else None,
             'polygons': tuple(tuple(tuple(round(value) for value in point) for point in polygon) for polygon in polygons)}
    if state == previous:
        return True
    if previous is None and not _set_blur_policy(hwnd, True):
        return False
    _native_blur[hwnd] = state
    if set_window_clip(hwnd, clip):
        return True
    _native_blur.pop(hwnd, None)
    _set_blur_policy(hwnd, False)
    return False

def release_layered_surface(top_hwnd, *, keep_blur=False):
    """Frees cached GDI DIBSection / MemDC for a destroyed layered window."""
    if not keep_blur:
        set_native_blur(top_hwnd, False)
    entry = _surface_cache.pop(top_hwnd, None)
    if entry:
        _, _, hdc_mem, hbm, old_bm, _ = entry
        try:
            gdi32.SelectObject(hdc_mem, old_bm)
            gdi32.DeleteObject(hbm)
            gdi32.DeleteDC(hdc_mem)
        except Exception:
            pass

def update_layered_pos_alpha(top_hwnd, x, y, alpha=255):
    """Updates position and constant alpha of an already-uploaded layered surface with zero pixel copy."""
    if not top_hwnd:
        return False
    entry = _surface_cache.get(top_hwnd)
    if not entry:
        return False
    try:
        w, h, hdc_mem, *_ = entry
        pt_dst = wintypes.POINT(int(x), int(y))
        sz = wintypes.SIZE(int(w), int(h))
        pt_src = wintypes.POINT(0, 0)
        bf = BLENDFUNCTION(AC_SRC_OVER, 0, max(0, min(255, int(alpha))), AC_SRC_ALPHA)
        return bool(user32.UpdateLayeredWindow(
            top_hwnd, None,
            ctypes.byref(pt_dst), ctypes.byref(sz),
            hdc_mem, ctypes.byref(pt_src),
            0, ctypes.byref(bf), ULW_ALPHA
        ))
    except Exception:
        return False


def _copy_layered_pixels(image, address):
    """Stream premultiplied BGRA into the DIB without cropping each strip."""
    from PIL import Image

    w, h = image.size
    row_bytes = w * 4
    size = row_bytes * h
    limit = max(128 * 1024, row_bytes)
    if size > limit:
        try:
            image.load()
            encoder = Image._getencoder("RGBA", "raw", ("BGRa",))
            encoder.setimage(image.im)
            offset = 0
            while True:
                _, status, data = encoder.encode(limit)
                if status < 0 or not data or offset + len(data) > size:
                    break
                ctypes.memmove(address + offset, data, len(data))
                offset += len(data)
                del data
                if status:
                    if offset == size:
                        return
                    break
        except (AttributeError, TypeError, ValueError, OSError):
            pass

    # Small surfaces and Pillow versions without a compatible streaming encoder.
    rows = limit // row_bytes
    for top in range(0, h, rows):
        block = image if h <= rows else image.crop((0, top, w, min(h, top + rows)))
        try:
            data = block.tobytes('raw', 'BGRa')
        except ValueError:
            data = block.convert('RGBa').tobytes('raw', 'BGRa')
        ctypes.memmove(address + top * row_bytes, data, len(data))
        del block, data


def update_layered_pil(top_hwnd, x, y, pil_rgba, alpha=255):
    """
    Renders a PIL RGBA Image directly to a WS_EX_LAYERED HWND with true 32-bit
    per-pixel alpha compositing (premultiplied BGRA) using Win32 UpdateLayeredWindow.
    Reuses a DIBSection and MemDC per window and surface size.
    """
    if not top_hwnd or pil_rgba is None:
        return False
    try:
        if pil_rgba.mode != "RGBA":
            pil_rgba = pil_rgba.convert("RGBA")
        w, h = pil_rgba.size
        if w <= 0 or h <= 0:
            return False

        # Ensure WS_EX_LAYERED is set (only check once per cached surface)
        entry = _surface_cache.get(top_hwnd)
        hdc_screen = user32.GetDC(0)
        if not hdc_screen:
            return False

        try:
            if entry is None or entry[0] != w or entry[1] != h:
                if entry is not None:
                    release_layered_surface(top_hwnd, keep_blur=True)
                style = user32.GetWindowLongW(top_hwnd, GWL_EXSTYLE)
                if not (style & WS_EX_LAYERED):
                    user32.SetWindowLongW(top_hwnd, GWL_EXSTYLE, style | WS_EX_LAYERED)
                hdc_mem = gdi32.CreateCompatibleDC(hdc_screen)
                if not hdc_mem:
                    return False
                bmi = BITMAPINFOHEADER(
                    ctypes.sizeof(BITMAPINFOHEADER),
                    w, -h, 1, 32, 0, 0, 0, 0, 0, 0
                )
                bits = ctypes.c_void_p()
                hbm = gdi32.CreateDIBSection(hdc_mem, ctypes.byref(bmi), 0, ctypes.byref(bits), None, 0)
                if not hbm or not bits.value:
                    if hbm:
                        gdi32.DeleteObject(hbm)
                    gdi32.DeleteDC(hdc_mem)
                    return False
                old_bm = gdi32.SelectObject(hdc_mem, hbm)
                if not old_bm or old_bm == ctypes.c_void_p(-1).value:
                    gdi32.DeleteObject(hbm)
                    gdi32.DeleteDC(hdc_mem)
                    return False
                entry = (w, h, hdc_mem, hbm, old_bm, bits)
                _surface_cache[top_hwnd] = entry
            else:
                _, _, hdc_mem, _, _, bits = entry

            _copy_layered_pixels(pil_rgba, bits.value)

            pt_dst = wintypes.POINT(int(x), int(y))
            sz = wintypes.SIZE(int(w), int(h))
            pt_src = wintypes.POINT(0, 0)
            bf = BLENDFUNCTION(AC_SRC_OVER, 0, max(0, min(255, int(alpha))), AC_SRC_ALPHA)

            ok = user32.UpdateLayeredWindow(
                top_hwnd, hdc_screen,
                ctypes.byref(pt_dst), ctypes.byref(sz),
                hdc_mem, ctypes.byref(pt_src),
                0, ctypes.byref(bf), ULW_ALPHA
            )
            if not ok:
                # Auto-recover from ERROR_INVALID_PARAMETER (87) caused when Tkinter or
                # SW_HIDE switches a layered window out of UpdateLayeredWindow mode.
                cur_ex = user32.GetWindowLongW(top_hwnd, GWL_EXSTYLE)
                user32.SetWindowLongW(top_hwnd, GWL_EXSTYLE, cur_ex & ~WS_EX_LAYERED)
                user32.SetWindowLongW(top_hwnd, GWL_EXSTYLE, cur_ex | WS_EX_LAYERED)
                if top_hwnd in _native_blur:
                    _set_blur_policy(top_hwnd, True)
                ok = user32.UpdateLayeredWindow(
                    top_hwnd, hdc_screen,
                    ctypes.byref(pt_dst), ctypes.byref(sz),
                    hdc_mem, ctypes.byref(pt_src),
                    0, ctypes.byref(bf), ULW_ALPHA
                )
            return bool(ok)
        finally:
            user32.ReleaseDC(0, hdc_screen)
    except Exception as e:
        print(f"[WindowUtils] UpdateLayeredWindow error: {e}")
        return False


def cancel_window_animation(window):
    job = getattr(window, '_motion_job', None)
    if job:
        try:
            window.after_cancel(job)
        except tk.TclError:
            pass
    window._motion_job = None


def animate_window(window, showing=True, on_done=None, layered_hwnd=None):
    """Short, cancellable transition; reuses the existing layered surface."""
    import time
    cancel_window_animation(window)
    if not window.winfo_exists():
        return
    if not getattr(window, "_motion_destroy_bound", False):
        def stop_on_destroy(event):
            if event.widget is window:
                cancel_window_animation(window)

        window.bind("<Destroy>", stop_on_destroy, add="+")
        window._motion_destroy_bound = True
    started = time.monotonic()
    x, y = window.winfo_x(), window.winfo_y()
    if layered_hwnd and layered_hwnd in _surface_cache:
        rect = wintypes.RECT()
        if user32.GetWindowRect(layered_hwnd, ctypes.byref(rect)):
            x, y = rect.left, rect.top
    enabled = wintypes.BOOL(True)
    user32.SystemParametersInfoW(0x1042, 0, ctypes.byref(enabled), 0)

    def step():
        window._motion_job = None
        if not window.winfo_exists():
            return
        progress = min(1.0, (time.monotonic() - started) / .13) if enabled.value else 1.0
        eased = 1 - (1 - progress) ** 3
        opacity = eased if showing else 1 - eased
        entry = _surface_cache.get(layered_hwnd)
        if entry:
            w, h, dc, *_ = entry
            point = wintypes.POINT(x, y + int((1 - opacity) * 6))
            size = wintypes.SIZE(w, h)
            source = wintypes.POINT(0, 0)
            blend = BLENDFUNCTION(AC_SRC_OVER, 0, int(opacity * 255), AC_SRC_ALPHA)
            user32.UpdateLayeredWindow(layered_hwnd, None, ctypes.byref(point), ctypes.byref(size), dc, ctypes.byref(source), 0, ctypes.byref(blend), ULW_ALPHA)
        elif not layered_hwnd:
            window.attributes('-alpha', opacity)
        if progress < 1:
            window._motion_job = window.after(25, step)
        elif on_done:
            on_done()
    step()


FLYOUT_ANIM_STYLES = (
    "elevacion",
    "despliegue",
    "rebote_suave",
    "zoom_suave",
    "cascada",
    "cortina",
    "energia",
    "pulso_borde",
    "ninguno",
)


def stop_layered_open_animation(owner, render_final_fn=None):
    """Cancels an active flyout open animation and releases its cached frame buffer."""
    job = getattr(owner, "_open_anim_job", None)
    if job:
        try:
            owner.parent.after_cancel(job)
        except Exception:
            pass
        owner._open_anim_job = None
    owner._anim_snapshot = None
    if (
        render_final_fn is not None
        and not getattr(owner, "_closing", False)
        and getattr(owner, "window", None)
        and owner.window.winfo_exists()
    ):
        render_final_fn()


def run_layered_open_animation(
    owner,
    style,
    speed,
    win_x,
    win_y,
    win_w,
    win_h,
    side,
    anchor_local,
    compose_fn,
    present_frame_fn,
    present_pos_alpha_fn,
    render_final_fn,
    glow_bbox=None,
    glow_radius=18,
    prepare_cascade_fn=None,
):
    """Plays the configured folder/launcher opening animation on a layered Toplevel."""
    import math
    import time
    from PIL import Image, ImageChops, ImageDraw

    stop_layered_open_animation(owner)
    style = str(style or "despliegue").strip().lower()
    if style not in FLYOUT_ANIM_STYLES:
        style = "despliegue"
    if style == "ninguno":
        render_final_fn()
        return

    speed = max(0.3, min(2.5, float(1.0 if speed is None else speed)))
    base_dur = {
        "elevacion": 0.28,
        "despliegue": 0.28,
        "rebote_suave": 0.34,
        "zoom_suave": 0.26,
        "cascada": 0.36,
        "cortina": 0.28,
        "energia": 0.30,
        "pulso_borde": 0.32,
    }.get(style, 0.28)
    dur = max(0.09, base_dur / speed)

    glow_overlay = None
    if style == "cascada":
        if prepare_cascade_fn is not None:
            prepare_cascade_fn()
        snapshot = None
    else:
        snapshot = compose_fn()
        if style == "pulso_borde" and glow_bbox is not None:
            glow_overlay = Image.new("RGBA", (win_w, win_h), (0, 0, 0, 0))
            alpha_rounded_rect(
                glow_overlay,
                glow_bbox,
                radius=glow_radius,
                outline=(96, 165, 250, 210),
                width=3,
            )
    owner._anim_snapshot = snapshot

    w, h = int(win_w), int(win_h)
    ax, ay = float(anchor_local[0]), float(anchor_local[1])

    def _shift_xy(shift_px):
        if side == "bottom":
            return win_x, int(round(win_y + shift_px))
        if side == "top":
            return win_x, int(round(win_y - shift_px))
        if side == "left":
            return int(round(win_x - shift_px)), win_y
        return int(round(win_x + shift_px)), win_y

    is_hw_slide = style in ("elevacion", "rebote_suave")
    hw_uploaded = False
    if is_hw_slide and snapshot is not None:
        sx0, sy0 = _shift_xy(32.0)
        hw_uploaded = present_frame_fn(snapshot, x=sx0, y=sy0, alpha=28)

    started = time.monotonic()

    def step():
        nonlocal hw_uploaded
        owner._open_anim_job = None
        if getattr(owner, "_closing", False) or not owner.window or not owner.window.winfo_exists():
            owner._anim_snapshot = None
            return
        t = min(1.0, (time.monotonic() - started) / dur)
        if t >= 1.0:
            owner._anim_snapshot = None
            if is_hw_slide and hw_uploaded:
                present_pos_alpha_fn(win_x, win_y, 255)
            else:
                render_final_fn()
            return

        if is_hw_slide and hw_uploaded:
            if style == "elevacion":
                eased = 1.0 - (1.0 - t) ** 4
                shift = (1.0 - eased) * 32.0
                alpha_v = int(round(255 * min(1.0, 0.12 + 0.88 * (t / 0.52))))
            else:
                s = 1.0 + 2.2 * ((t - 1.0) ** 3) + 1.2 * ((t - 1.0) ** 2)
                shift = (1.0 - s) * 34.0
                alpha_v = int(round(255 * min(1.0, 0.16 + 0.84 * (t / 0.38))))
            px, py = _shift_xy(shift)
            present_pos_alpha_fn(px, py, alpha_v)
        elif style == "cascada":
            frame = compose_fn(cascade_t=t)
            present_frame_fn(frame)
            del frame
        else:
            snap = owner._anim_snapshot
            if snap is None:
                render_final_fn()
                return
            if is_hw_slide:
                eased = 1.0 - (1.0 - t) ** 4
                shift = (1.0 - eased) * 32.0
                alpha_v = int(round(255 * min(1.0, 0.16 + 0.84 * (t / 0.45))))
                px, py = _shift_xy(shift)
                present_frame_fn(snap, x=px, y=py, alpha=alpha_v)
            elif style in ("despliegue", "zoom_suave"):
                eased = 1.0 - (1.0 - t) ** 3
                min_sc = 0.86 if style == "despliegue" else 0.62
                scale = min(1.0, min_sc + (1.0 - min_sc) * eased)
                shift = (1.0 - eased) * (24.0 if style == "despliegue" else 14.0)
                dx = -shift if side == "left" else (shift if side == "right" else 0.0)
                dy = shift if side == "bottom" else (-shift if side == "top" else 0.0)
                alpha_v = int(round(255 * min(1.0, 0.16 + 0.84 * (t / 0.45))))
                sw_i = max(8, int(round(w * scale)))
                sh_i = max(8, int(round(h * scale)))
                scaled = snap.resize((sw_i, sh_i), Image.Resampling.BILINEAR)
                ox_i = max(0, min(w - sw_i, int(round(ax - ax * (sw_i / float(w)) + dx))))
                oy_i = max(0, min(h - sh_i, int(round(ay - ay * (sh_i / float(h)) + dy))))
                frame = Image.new("RGBA", (w, h), (0, 0, 0, 0))
                frame.paste(scaled, (ox_i, oy_i))
                del scaled
                present_frame_fn(frame, alpha=alpha_v)
                del frame
            elif style == "cortina":
                eased = 1.0 - (1.0 - t) ** 3
                frac = 0.16 + 0.84 * eased
                alpha_v = int(round(255 * min(1.0, 0.20 + 0.80 * (t / 0.42))))
                frame = Image.new("RGBA", (w, h), (0, 0, 0, 0))
                if side == "bottom":
                    ch = max(12, int(round(h * frac)))
                    y0 = h - ch
                    frame.paste(snap.crop((0, y0, w, h)), (0, y0))
                elif side == "top":
                    ch = max(12, int(round(h * frac)))
                    frame.paste(snap.crop((0, 0, w, ch)), (0, 0))
                elif side == "left":
                    cw = max(12, int(round(w * frac)))
                    frame.paste(snap.crop((0, 0, cw, h)), (0, 0))
                else:
                    cw = max(12, int(round(w * frac)))
                    x0 = w - cw
                    frame.paste(snap.crop((x0, 0, w, h)), (x0, 0))
                present_frame_fn(frame, alpha=alpha_v)
                del frame
            elif style == "pulso_borde":
                eased = 1.0 - (1.0 - t) ** 3
                shift = (1.0 - eased) * 26.0
                alpha_v = int(round(255 * min(1.0, 0.18 + 0.82 * (t / 0.42))))
                px, py = _shift_xy(shift)
                pulse = math.sin(math.pi * t)
                if glow_overlay is not None and pulse > 0.05:
                    ov = glow_overlay.copy()
                    ov.putalpha(ov.getchannel("A").point(lambda a, p=pulse: int(a * p)))
                    frame = Image.alpha_composite(snap, ov)
                    del ov
                else:
                    frame = snap
                present_frame_fn(frame, x=px, y=py, alpha=alpha_v)
                if frame is not snap:
                    del frame
            else:
                eased = 1.0 - (1.0 - t) ** 3
                shift = (1.0 - eased) * 26.0
                alpha_v = int(round(255 * min(1.0, 0.18 + 0.82 * (t / 0.44))))
                px, py = _shift_xy(shift)
                sheen_a = int(round(82 * math.sin(math.pi * t)))
                if sheen_a > 4:
                    sweep_x = int(round(-w * 0.4 + (w * 1.8) * eased))
                    band = Image.new("RGBA", (w, h), (0, 0, 0, 0))
                    bd = ImageDraw.Draw(band, "RGBA")
                    bd.polygon([
                        (sweep_x - 42, 0),
                        (sweep_x + 28, 0),
                        (sweep_x - 40, h),
                        (sweep_x - 110, h),
                    ], fill=(224, 242, 254, sheen_a))
                    band.putalpha(ImageChops.multiply(band.getchannel("A"), snap.getchannel("A")))
                    frame = Image.alpha_composite(snap, band)
                    del band
                else:
                    frame = snap
                present_frame_fn(frame, x=px, y=py, alpha=alpha_v)
                if frame is not snap:
                    del frame

        if not getattr(owner, "_closing", False) and owner.window and owner.window.winfo_exists():
            owner._open_anim_job = owner.parent.after(14, step)

    step()


def enable_native_motion(window):
    window.update_idletasks()
    hwnd = user32.GetAncestor(window.winfo_id(), GA_ROOT) or window.winfo_id()
    disabled = wintypes.BOOL(False)
    try:
        ctypes.windll.dwmapi.DwmSetWindowAttribute(hwnd, 3, ctypes.byref(disabled), ctypes.sizeof(disabled))
    except OSError:
        pass
    animate_window(window)


def set_window_clip(hwnd, rect=None):
    blur = _native_blur.get(hwnd)
    if blur:
        gdi32.CreateRoundRectRgn.argtypes = [ctypes.c_int]*6
        gdi32.CreateRoundRectRgn.restype = wintypes.HRGN
        gdi32.CombineRgn.argtypes = [wintypes.HRGN, wintypes.HRGN, wintypes.HRGN, ctypes.c_int]
        gdi32.CombineRgn.restype = ctypes.c_int
        region = gdi32.CreateRoundRectRgn(*blur['box'], blur['radius']*2, blur['radius']*2)
        if not region:
            return False
        gdi32.CreatePolygonRgn.argtypes = [ctypes.POINTER(wintypes.POINT), ctypes.c_int, ctypes.c_int]
        gdi32.CreatePolygonRgn.restype = wintypes.HRGN
        for polygon in blur['polygons']:
            points = (wintypes.POINT*len(polygon))(*(wintypes.POINT(*point) for point in polygon))
            extra = gdi32.CreatePolygonRgn(points, len(points), 1)
            if extra:
                gdi32.CombineRgn(region, region, extra, 2)
                gdi32.DeleteObject(extra)
        if rect is not None:
            crop = gdi32.CreateRectRgn(*rect)
            if not crop:
                gdi32.DeleteObject(region)
                return False
            gdi32.CombineRgn(region, region, crop, 1)
            gdi32.DeleteObject(crop)
        blur['clip'] = tuple(rect) if rect is not None else None
    else:
        region = gdi32.CreateRectRgn(*rect) if rect is not None else None
    if (rect is not None or blur) and not region:
        return False
    if user32.SetWindowRgn(hwnd, region, True):
        return True
    if region:
        gdi32.DeleteObject(region)
    return False


def flatten_pil_for_colorkey(pil_rgba, key_rgb=(1, 2, 3), alpha_threshold=50):
    """Pure-Pillow colorkey flatten fallback when UpdateLayeredWindow is unavailable."""
    from PIL import Image
    if pil_rgba.mode != "RGBA":
        pil_rgba = pil_rgba.convert("RGBA")
    bg = Image.new("RGB", pil_rgba.size, key_rgb)
    mask = pil_rgba.getchannel("A").point(lambda a: 255 if a >= alpha_threshold else 0)
    out = Image.composite(pil_rgba.convert("RGB"), bg, mask)
    return out.convert("RGBA")


def alpha_rounded_rect(base_img, box, radius=8, fill=None, outline=None, width=1):
    """True Porter-Duff alpha-composited rounded rectangle on an RGBA Pillow image (never punches alpha holes)."""
    from PIL import Image, ImageDraw
    x1, y1, x2, y2 = [int(round(v)) for v in box]
    pad = max(2, int(width) + 1)
    bx1 = max(0, x1 - pad)
    by1 = max(0, y1 - pad)
    bx2 = min(base_img.width, x2 + pad + 1)
    by2 = min(base_img.height, y2 + pad + 1)
    pw, ph = bx2 - bx1, by2 - by1
    if pw <= 0 or ph <= 0:
        return
    patch = Image.new("RGBA", (pw, ph), (0, 0, 0, 0))
    pd = ImageDraw.Draw(patch)
    pd.rounded_rectangle(
        [x1 - bx1, y1 - by1, x2 - bx1, y2 - by1],
        radius=radius,
        fill=fill,
        outline=outline,
        width=width
    )
    base_img.alpha_composite(patch, (bx1, by1))


@lru_cache(maxsize=32)
def settings_gear_icon(size, color):
    import math
    from PIL import Image, ImageDraw

    scale = 4
    unit = size * scale / 24
    image = Image.new("RGBA", (size * scale, size * scale))
    draw = ImageDraw.Draw(image)
    stroke = max(2, round(1.6 * unit))
    points = []
    for tooth in range(8):
        for phase, radius in ((-.5, 7.2), (-.33, 7.2), (-.22, 9.2), (.22, 9.2), (.33, 7.2), (.5, 7.2)):
            angle = (tooth + phase) * math.tau / 8
            points.append(((12 + math.cos(angle) * radius) * unit, (12 + math.sin(angle) * radius) * unit))
    draw.line(points + [points[0]], fill=color, width=stroke, joint="curve")
    draw.ellipse((8.8 * unit, 8.8 * unit, 15.2 * unit, 15.2 * unit), outline=color, width=stroke)
    return image.resize((size, size), Image.Resampling.LANCZOS)


def alpha_ellipse(base_img, box, fill=None, outline=None, width=1):
    """True Porter-Duff alpha-composited ellipse on an RGBA Pillow image."""
    from PIL import Image, ImageDraw
    x1, y1, x2, y2 = [int(round(v)) for v in box]
    pad = max(2, int(width) + 1)
    bx1 = max(0, x1 - pad)
    by1 = max(0, y1 - pad)
    bx2 = min(base_img.width, x2 + pad + 1)
    by2 = min(base_img.height, y2 + pad + 1)
    pw, ph = bx2 - bx1, by2 - by1
    if pw <= 0 or ph <= 0:
        return
    patch = Image.new("RGBA", (pw, ph), (0, 0, 0, 0))
    pd = ImageDraw.Draw(patch)
    pd.ellipse([x1 - bx1, y1 - by1, x2 - bx1, y2 - by1], fill=fill, outline=outline, width=width)
    base_img.alpha_composite(patch, (bx1, by1))


def alpha_line(base_img, pts, fill, width=1):
    """True Porter-Duff alpha-composited line on an RGBA Pillow image."""
    from PIL import Image, ImageDraw
    xs = [p[0] for p in pts]
    ys = [p[1] for p in pts]
    pad = max(2, int(width) + 2)
    bx1 = max(0, int(min(xs)) - pad)
    by1 = max(0, int(min(ys)) - pad)
    bx2 = min(base_img.width, int(max(xs)) + pad + 1)
    by2 = min(base_img.height, int(max(ys)) + pad + 1)
    pw, ph = bx2 - bx1, by2 - by1
    if pw <= 0 or ph <= 0:
        return
    patch = Image.new("RGBA", (pw, ph), (0, 0, 0, 0))
    pd = ImageDraw.Draw(patch)
    shifted = [(p[0] - bx1, p[1] - by1) for p in pts]
    pd.line(shifted, fill=fill, width=width)
    base_img.alpha_composite(patch, (bx1, by1))


# Shared bounded cache for styled TTF fonts (Regular / Bold / Italic / Bold-Italic)
_FONT_VARIANTS = {
    "Segoe UI": ("segoeui.ttf", "segoeuib.ttf", "segoeuii.ttf", "segoeuiz.ttf"),
    "Calibri": ("calibri.ttf", "calibrib.ttf", "calibrii.ttf", "calibriz.ttf"),
    "Arial": ("arial.ttf", "arialbd.ttf", "ariali.ttf", "arialbi.ttf"),
    "Consolas": ("consola.ttf", "consolab.ttf", "consolai.ttf", "consolaz.ttf"),
    "Georgia": ("georgia.ttf", "georgiab.ttf", "georgiai.ttf", "georgiaz.ttf"),
    "Trebuchet MS": ("trebuc.ttf", "trebucbd.ttf", "trebuci.ttf", "trebucbi.ttf"),
    "Verdana": ("verdana.ttf", "verdanab.ttf", "verdanai.ttf", "verdanaz.ttf"),
    "Tahoma": ("tahoma.ttf", "tahomabd.ttf", "segoeuii.ttf", "segoeuiz.ttf"),
}
_shared_font_cache = OrderedDict()


def resolve_styled_font(family="Segoe UI", size=12, bold=False, italic=False):
    """Returns a cached PIL ImageFont matching family, pixel size, bold, and italic."""
    from PIL import ImageFont
    sz = max(7, int(round(size)))
    fam = (family or "Segoe UI").strip()
    key = (fam, sz, bool(bold), bool(italic))
    cached = _shared_font_cache.get(key)
    if cached is not None:
        _shared_font_cache.move_to_end(key)
        return cached

    variants = _FONT_VARIANTS.get(fam) or _FONT_VARIANTS["Segoe UI"]
    idx = (3 if (bold and italic) else (1 if bold else (2 if italic else 0)))
    candidates = [variants[idx], variants[1 if bold else 0], "segoeuib.ttf" if bold else "segoeui.ttf"]

    font_obj = None
    for ttf in candidates:
        try:
            font_obj = ImageFont.truetype(ttf, sz)
            break
        except Exception:
            continue
    if font_obj is None:
        font_obj = ImageFont.load_default()

    while len(_shared_font_cache) >= 32:
        _shared_font_cache.popitem(last=False)
    _shared_font_cache[key] = font_obj
    return font_obj


def hex_to_rgb(hex_str):
    hex_str = hex_str.lstrip("#")
    if len(hex_str) == 3:
        hex_str = "".join([c*2 for c in hex_str])
    if len(hex_str) >= 6:
        return tuple(int(hex_str[i:i+2], 16) for i in (0, 2, 4))
    return (25, 27, 33)


def tooltip_style(get):
    size = max(8, min(36, int(get("label_font_size", 11) or 11)))
    font = resolve_styled_font(
        get("label_font_family", "Segoe UI"), size,
        bold=bool(get("label_bold", False)), italic=bool(get("label_italic", False)),
    )
    background = hex_to_rgb(get("label_bg", "#121318"))
    foreground = hex_to_rgb(get("label_fg", "#ffffff"))
    opacity = max(0.0, min(1.0, float(get("label_bg_opacity", 0.90))))
    return font, size, background, foreground, opacity


def tooltip_size(draw, text, style):
    font, size, *_ = style
    left, top, right, bottom = draw.textbbox((0, 0), text, font=font)
    return right-left+2*max(10, int(size*0.9)), bottom-top+2*max(5, int(size*0.45))


def draw_tooltip(draw, text, box, style):
    font, _, background, foreground, opacity = style
    left, top, right, bottom = box
    alpha = round(255*opacity)
    if alpha > 2:
        draw.rounded_rectangle(
            box, radius=max(6, int((bottom-top)*0.3)), fill=(*background, alpha),
        )
    x, y = (left+right)/2, (top+bottom)/2
    if opacity < 0.35:
        draw.text((x+1, y+1), text, fill=(0, 0, 0, 175), font=font, anchor="mm", align="center")
    draw.text((x, y), text, fill=(*foreground, 255), font=font, anchor="mm", align="center")


_IGNORE_APP_CLASSES = {
    "Progman", "WorkerW", "Shell_TrayWnd", "Shell_SecondaryTrayWnd",
    "Windows.UI.Core.CoreWindow", "TaskListThumbnailWnd", "NotifyIconOverflowWindow",
    "TopLevelWindowForOverflowXamlIsland", "Xaml_WindowedPopupClass",
    "EdgeUiInputTopWndClass", "MultitaskingViewFrame", "ForegroundStaging",
}


def find_lowest_app_above_desktop(exclude_hwnds=(), *, z_order=None):
    """
    Walks Win32 Z-order from TOP to BOTTOM (GetTopWindow -> GW_HWNDNEXT) to determine whether
    any visible normal application window is currently in front of the Windows Desktop shell
    (Progman / WorkerW).

    Why top-to-bottom:
    When the user triggers 'Mostrar escritorio' (Taskbar corner, Win+D, or ToggleDesktop()),
    Windows 11 raises a full-screen WorkerW / Progman sheet ABOVE non-minimized normal windows
    (so IsIconic remains False on those windows!). Scanning top-to-bottom hits that raised
    WorkerW/Progman sheet FIRST and stops immediately, returning (0, desk_hwnd) so both the
    Dockbar and Desktop Widgets stay visible on the desktop instead of hiding behind WorkerW!
    When normal app windows sit in front of the desktop, returns (lowest_visible_app_hwnd, desk_hwnd).
    """
    excl = {int(h) for h in (exclude_hwnds or ()) if h}
    if _shared_hidden_owner:
        excl.add(int(_shared_hidden_owner))
    for _oh in _hidden_owners.values():
        if _oh:
            excl.add(int(_oh))

    dwmapi = ctypes.windll.dwmapi
    sw = max(800, user32.GetSystemMetrics(0))
    sh = max(600, user32.GetSystemMetrics(1))

    lowest_app = 0
    desk_cover = 0
    cur = user32.GetTopWindow(0)
    steps = 0
    cbuf = ctypes.create_unicode_buffer(64)
    rect = wintypes.RECT()

    while cur and steps < 700:
        steps += 1
        cur_i = int(cur)
        if z_order is not None:
            z_order[cur_i] = steps
        nxt = user32.GetWindow(cur, 2)  # GW_HWNDNEXT (walk downwards)

        if cur_i in excl or not user32.IsWindowVisible(cur) or user32.IsIconic(cur):
            cur = nxt
            continue

        user32.GetClassNameW(cur, cbuf, 64)
        cls = cbuf.value

        # 1. Check if we reached the visible Desktop cover (Progman or raised Show-Desktop WorkerW)
        if cls in ("Progman", "WorkerW"):
            cloaked = ctypes.c_int(0)
            try:
                dwmapi.DwmGetWindowAttribute(cur, 14, ctypes.byref(cloaked), ctypes.sizeof(cloaked))
            except Exception:
                cloaked.value = 0
            if not cloaked.value:
                has_defview = bool(user32.FindWindowExW(cur, 0, "SHELLDLL_DefView", None))
                is_fullscreen = False
                if not has_defview and user32.GetWindowRect(cur, ctypes.byref(rect)):
                    is_fullscreen = ((rect.right - rect.left) >= int(sw * 0.75) and (rect.bottom - rect.top) >= int(sh * 0.75))
                if has_defview or is_fullscreen:
                    desk_cover = cur_i
                    break
            cur = nxt
            continue

        # 2. Check if cur is a normal visible non-topmost application window above the desktop
        ex = user32.GetWindowLongW(cur, GWL_EXSTYLE)
        if (ex & WS_EX_TOOLWINDOW) or (ex & 0x00000008):
            cur = nxt
            continue
        if cls in _IGNORE_APP_CLASSES:
            cur = nxt
            continue
        if user32.GetWindowTextLengthW(cur) <= 0:
            cur = nxt
            continue
        cloaked = ctypes.c_int(0)
        try:
            dwmapi.DwmGetWindowAttribute(cur, 14, ctypes.byref(cloaked), ctypes.sizeof(cloaked))
            if cloaked.value:
                cur = nxt
                continue
        except Exception:
            pass
        if not user32.GetWindowRect(cur, ctypes.byref(rect)):
            cur = nxt
            continue
        if (rect.right - rect.left) <= 40 or (rect.bottom - rect.top) <= 40:
            cur = nxt
            continue

        lowest_app = cur_i
        cur = nxt

    return lowest_app, desk_cover


def is_hwnd_behind(hwnd, ref_hwnd, order=None):
    """Returns True if hwnd sits strictly BELOW ref_hwnd in Win32 Z-order (e.g. behind raised WorkerW)."""
    if not hwnd or not ref_hwnd or int(hwnd) == int(ref_hwnd):
        return False
    if order and hwnd in order and ref_hwnd in order:
        return order[hwnd] > order[ref_hwnd]
    cur = user32.GetWindow(int(ref_hwnd), 2)  # GW_HWNDNEXT (walking downward from ref_hwnd)
    steps = 0
    while cur and steps < 600:
        if int(cur) == int(hwnd):
            return True
        cur = user32.GetWindow(cur, 2)
        steps += 1
    return False


_WALLPAPER_CACHE = {"path": "", "mtime": 0.0, "size": (0, 0), "img": None}


def clear_wallpaper_cache():
    """Releases cached blurred wallpaper image when trimming idle RAM."""
    _WALLPAPER_CACHE["path"] = ""
    _WALLPAPER_CACHE["mtime"] = 0.0
    _WALLPAPER_CACHE["size"] = (0, 0)
    _WALLPAPER_CACHE["img"] = None


def get_blurred_desktop_backdrop(x, y, w, h, screen_w, screen_h, blur_radius=16):
    """
    Returns an RGBA crop of the user's real Windows wallpaper at screen rect (x, y, w, h)
    with heavy Gaussian blur for genuine optical frosted-glass graph tracks (zero flicker, tiny RAM).
    """
    from PIL import Image, ImageOps, ImageFilter
    try:
        buf = ctypes.create_unicode_buffer(520)
        ok = user32.SystemParametersInfoW(0x0073, 520, buf, 0)  # SPI_GETDESKWALLPAPER
        wp_path = buf.value.strip() if ok else ""
        if wp_path and os.path.exists(wp_path):
            mt = os.path.getmtime(wp_path)
            sz = (max(320, int(screen_w)), max(240, int(screen_h)))
            if (
                _WALLPAPER_CACHE["img"] is None
                or _WALLPAPER_CACHE["path"] != wp_path
                or _WALLPAPER_CACHE["mtime"] != mt
                or _WALLPAPER_CACHE["size"] != sz
            ):
                with Image.open(wp_path) as raw:
                    # Downscale 1/2 for super-fast heavy optical blur + minimal RAM (<2 MB)
                    scale = min(.5, 960 / sz[0], 540 / sz[1])
                    half_sz = (max(1, int(sz[0] * scale)), max(1, int(sz[1] * scale)))
                    raw.draft("RGB", half_sz)
                    fitted = ImageOps.fit(raw, half_sz, method=Image.Resampling.BILINEAR).convert("RGB")
                    radius = max(1, max(6, int(blur_radius * .65)) * scale / .5)
                    blurred_wp = fitted.filter(ImageFilter.GaussianBlur(radius=radius))
                _WALLPAPER_CACHE["path"] = wp_path
                _WALLPAPER_CACHE["mtime"] = mt
                _WALLPAPER_CACHE["size"] = sz
                _WALLPAPER_CACHE["img"] = blurred_wp

            wp_half = _WALLPAPER_CACHE["img"]
            if wp_half is not None:
                sx, sy = wp_half.width / sz[0], wp_half.height / sz[1]
                hx1 = max(0, min(wp_half.width - 2, int(x * sx)))
                hy1 = max(0, min(wp_half.height - 2, int(y * sy)))
                hx2 = max(hx1 + 2, min(wp_half.width, int((x + w + 1) * sx)))
                hy2 = max(hy1 + 2, min(wp_half.height, int((y + h + 1) * sy)))
                crop = wp_half.crop((hx1, hy1, hx2, hy2)).resize((max(1, int(w)), max(1, int(h))), Image.Resampling.BILINEAR)
                return crop.convert("RGBA")
    except Exception:
        pass
    return None


class _SYSTEM_POWER_STATUS(ctypes.Structure):
    _fields_ = [
        ("ACLineStatus", ctypes.c_byte),
        ("BatteryFlag", ctypes.c_byte),
        ("BatteryLifePercent", ctypes.c_byte),
        ("SystemStatusFlag", ctypes.c_byte),
        ("BatteryLifeTime", wintypes.DWORD),
        ("BatteryFullLifeTime", wintypes.DWORD),
    ]


def get_battery_status():
    """Returns live Windows battery percentage, AC charging state, and availability."""
    s = _SYSTEM_POWER_STATUS()
    try:
        if ctypes.windll.kernel32.GetSystemPowerStatus(ctypes.byref(s)):
            pct = int(s.BatteryLifePercent)
            if pct < 0:
                pct += 256
            has_battery = (pct != 255) and not (s.BatteryFlag & 128)
            if pct > 100:
                pct = 100
            charging = (s.ACLineStatus == 1) or bool(s.BatteryFlag & 8)
            life_sec = int(s.BatteryLifeTime)
            if life_sec == 0xFFFFFFFF or life_sec < 0:
                life_sec = -1
            return {
                "has_battery": has_battery,
                "percent": pct if has_battery else 100,
                "charging": bool(charging),
                "saver": bool(s.SystemStatusFlag & 1),
                "life_minutes": (life_sec // 60) if life_sec > 0 else None,
            }
    except Exception:
        pass
    return {"has_battery": False, "percent": 100, "charging": True, "saver": False, "life_minutes": None}


def resolve_shortcut_target(path):
    """Resolves a .lnk file target via native IShellLinkW COM (never WScript.Shell), or returns cleaned path."""
    raw = os.path.expandvars((path or "").strip().strip('"')).strip()
    if not raw:
        return ""
    if raw.lower().endswith(".lnk") and os.path.exists(raw):
        try:
            import pythoncom
            from win32com.shell import shell
            try:
                pythoncom.CoInitialize()
            except Exception:
                pass
            sl = pythoncom.CoCreateInstance(
                shell.CLSID_ShellLink, None, pythoncom.CLSCTX_INPROC_SERVER, shell.IID_IShellLink
            )
            pf = sl.QueryInterface(pythoncom.IID_IPersistFile)
            pf.Load(os.path.abspath(raw))
            tgt, _ = sl.GetPath(0)
            cleaned_tgt = os.path.expandvars((tgt or "").strip().strip('"')).strip()
            if cleaned_tgt and os.path.exists(cleaned_tgt):
                return cleaned_tgt
        except Exception:
            pass
    return raw


def open_file_location(path):
    """Opens Windows Explorer selecting the resolved file or folder via SHOpenFolderAndSelectItems."""
    import subprocess
    raw = os.path.expandvars((path or "").strip().strip('"')).strip()
    if not raw:
        return False
    resolved = resolve_shortcut_target(raw)
    target = resolved if (resolved and os.path.exists(resolved)) else (raw if os.path.exists(raw) else "")
    if not target:
        return False
    abs_p = os.path.abspath(target)
    try:
        ole32 = ctypes.windll.ole32
        shell32 = ctypes.windll.shell32
        ole32.CoInitialize(None)
        try:
            shell32.ILCreateFromPathW.argtypes = [wintypes.LPCWSTR]
            shell32.ILCreateFromPathW.restype = ctypes.c_void_p
            shell32.SHOpenFolderAndSelectItems.argtypes = [ctypes.c_void_p, wintypes.UINT, ctypes.c_void_p, wintypes.DWORD]
            shell32.SHOpenFolderAndSelectItems.restype = ctypes.HRESULT
            shell32.ILFree.argtypes = [ctypes.c_void_p]
            pidl = shell32.ILCreateFromPathW(abs_p)
            if pidl:
                try:
                    hr = shell32.SHOpenFolderAndSelectItems(pidl, 0, None, 0)
                    if hr == 0:
                        return True
                finally:
                    shell32.ILFree(pidl)
        finally:
            try:
                ole32.CoUninitialize()
            except Exception:
                pass
    except Exception:
        pass
    try:
        subprocess.Popen(["explorer.exe", f"/select,{abs_p}"])
        return True
    except Exception:
        return False


def copy_files_to_clipboard(paths):
    """Copies one or more existing file/folder paths onto the Windows clipboard as CF_HDROP for pasting."""
    import struct
    if isinstance(paths, (str, os.PathLike)):
        paths = [str(paths)]
    valid = []
    for p in paths or []:
        rp = resolve_shortcut_target(str(p))
        use_p = rp if (rp and os.path.exists(rp)) else os.path.expandvars(str(p or "").strip().strip('"')).strip()
        if use_p and os.path.exists(use_p):
            valid.append(os.path.abspath(use_p))
    if not valid:
        return False
    payload = struct.pack("<IiiII", 20, 0, 0, 0, 1) + ("\0".join(valid) + "\0\0").encode("utf-16-le")
    try:
        import win32clipboard
        win32clipboard.OpenClipboard()
        try:
            win32clipboard.EmptyClipboard()
            win32clipboard.SetClipboardData(win32clipboard.CF_HDROP, payload)
        finally:
            win32clipboard.CloseClipboard()
        return True
    except Exception:
        return False


def copy_text_to_clipboard(text):
    """Copies Unicode text cleanly onto the Windows clipboard."""
    if text is None:
        return False
    try:
        import win32clipboard
        win32clipboard.OpenClipboard()
        try:
            win32clipboard.EmptyClipboard()
            win32clipboard.SetClipboardData(win32clipboard.CF_UNICODETEXT, str(text))
        finally:
            win32clipboard.CloseClipboard()
        return True
    except Exception:
        return False


def share_path_via_email(path, display_name=""):
    """Shares a URL or local file via Outlook COM attachment (when available) or mailto: URI."""
    import urllib.parse
    raw = os.path.expandvars((path or "").strip().strip('"')).strip()
    if not raw:
        return False
    low = raw.lower()
    if low.startswith(("http://", "https://")):
        subj = urllib.parse.quote(display_name or "Enlace compartido")
        body = urllib.parse.quote(raw)
        try:
            os.startfile(f"mailto:?subject={subj}&body={body}")
            return True
        except Exception:
            return False

    resolved = resolve_shortcut_target(raw)
    target = resolved if (resolved and os.path.exists(resolved)) else (raw if os.path.exists(raw) else raw)
    if target and os.path.isfile(target):
        try:
            import pythoncom
            import win32com.client
            try:
                pythoncom.CoInitialize()
            except Exception:
                pass
            outlook = win32com.client.Dispatch("Outlook.Application")
            mail = outlook.CreateItem(0)
            mail.Subject = display_name or os.path.basename(target)
            mail.Attachments.Add(os.path.abspath(target))
            mail.Display(False)
            return True
        except Exception:
            pass
    try:
        subj = urllib.parse.quote(display_name or os.path.basename(target) or "Archivo compartido")
        body = urllib.parse.quote(os.path.abspath(target) if target else raw)
        os.startfile(f"mailto:?subject={subj}&body={body}")
        return True
    except Exception:
        return False


_OUTLOOK_EXEC_EXTS = (".exe", ".bat", ".cmd", ".url", ".msi", ".com")
_OUTLOOK_TEMP_PREFIX = "alioth_outlook_att_"
_OUTLOOK_ATTACH_NUMBER = "http://schemas.microsoft.com/mapi/proptag/0x0E210003"


def is_outlook_target(target_path, app_name=""):
    """Returns True if the target path (or resolved .lnk target) points to Outlook Classic."""
    raw = os.path.expandvars((target_path or "").strip().strip('"')).strip()
    candidates = [raw] if raw else []
    if raw and raw.lower().endswith(".lnk"):
        try:
            resolved = resolve_shortcut_target(raw)
            if resolved:
                candidates.append(resolved)
        except Exception:
            pass
    for candidate in candidates:
        if os.path.basename(os.path.normpath(candidate)).lower() == "outlook.exe":
            return True
    return False


def get_hwnd_process_name(hwnd):
    """Returns the lowercase executable basename (e.g. 'outlook.exe') owning the root window of hwnd."""
    if not hwnd:
        return ""
    try:
        root_hwnd = user32.GetAncestor(hwnd, GA_ROOT) or hwnd
        pid = wintypes.DWORD(0)
        user32.GetWindowThreadProcessId(root_hwnd, ctypes.byref(pid))
        if not pid.value:
            return ""
        handle = kernel32.OpenProcess(0x1000, False, pid.value)  # PROCESS_QUERY_LIMITED_INFORMATION
        if not handle:
            return ""
        try:
            size = wintypes.DWORD(1024)
            buf = ctypes.create_unicode_buffer(size.value)
            if kernel32.QueryFullProcessImageNameW(handle, 0, buf, ctypes.byref(size)):
                return os.path.basename(buf.value).lower()
        finally:
            kernel32.CloseHandle(handle)
    except Exception:
        pass
    return ""


def is_outlook_hwnd(hwnd):
    """Returns True if hwnd belongs to OUTLOOK.EXE (Outlook Classic)."""
    return bool(hwnd) and get_hwnd_process_name(hwnd) == "outlook.exe"


def _resolve_outlook_drop_item(path):
    """Resolves a dropped path, following .lnk shortcuts that point to documents or folders."""
    raw = os.path.expandvars((path or "").strip().strip('"')).strip()
    if not raw:
        return ""
    if raw.lower().endswith(".lnk"):
        try:
            resolved = resolve_shortcut_target(raw)
            if resolved and os.path.exists(resolved):
                if os.path.isdir(resolved) or not resolved.lower().endswith(_OUTLOOK_EXEC_EXTS):
                    return resolved
        except Exception:
            pass
    return raw


def is_attachable_for_outlook(paths):
    """Returns True when all existing dropped paths are documents, archives, folders, or links to them."""
    if not paths:
        return False
    valid = False
    for raw in paths:
        clean = os.path.expandvars((raw or "").strip().strip('"')).strip()
        if not clean or not os.path.exists(clean):
            continue
        valid = True
        resolved = _resolve_outlook_drop_item(clean)
        if os.path.isdir(resolved):
            continue
        low = resolved.lower()
        if low.endswith(_OUTLOOK_EXEC_EXTS) or low.endswith(".lnk"):
            return False
    return valid


def _cleanup_stale_outlook_temp_dirs(max_age_seconds=3600):
    import shutil
    import tempfile
    import time

    tmp_root = tempfile.gettempdir()
    cutoff = time.time() - max_age_seconds
    try:
        with os.scandir(tmp_root) as entries:
            for entry in entries:
                if entry.is_dir() and entry.name.startswith(_OUTLOOK_TEMP_PREFIX):
                    try:
                        if entry.stat().st_mtime < cutoff:
                            shutil.rmtree(entry.path, ignore_errors=True)
                    except OSError:
                        pass
    except OSError:
        pass


def _zip_folder_for_outlook(folder_path, temp_dir):
    import zipfile

    folder_norm = os.path.normpath(os.path.abspath(folder_path))
    base_name = os.path.basename(folder_norm) or "Carpeta"
    zip_path = os.path.join(temp_dir, f"{base_name}.zip")
    with zipfile.ZipFile(zip_path, "w", zipfile.ZIP_DEFLATED) as archive:
        for current_root, dirs, files in os.walk(folder_norm):
            dirs[:] = [d for d in dirs if not os.path.islink(os.path.join(current_root, d))]
            rel_root = os.path.relpath(current_root, folder_norm)
            member_dir = base_name if rel_root == "." else os.path.join(base_name, rel_root)
            if not files and not dirs:
                archive.write(current_root, member_dir)
            for filename in files:
                file_path = os.path.join(current_root, filename)
                if os.path.islink(file_path):
                    continue
                archive.write(file_path, os.path.join(member_dir, filename))
    return zip_path


def prepare_outlook_attachments(paths):
    """
    Normalizes dropped paths for Outlook attachment, auto-zipping normal folders.
    Returns (ready_files, temp_dirs) where temp_dirs must be removed after Attachments.Add().
    """
    import shutil
    import tempfile

    _cleanup_stale_outlook_temp_dirs()
    ready_files = []
    temp_dirs = []
    seen = set()
    try:
        for raw in paths or ():
            resolved = _resolve_outlook_drop_item(raw)
            if not resolved or not os.path.exists(resolved):
                continue
            abs_path = os.path.abspath(resolved)
            norm = os.path.normcase(os.path.normpath(abs_path))
            if norm in seen:
                continue
            seen.add(norm)
            if os.path.isdir(abs_path):
                temp_dir = tempfile.mkdtemp(prefix=_OUTLOOK_TEMP_PREFIX)
                temp_dirs.append(temp_dir)
                ready_files.append(_zip_folder_for_outlook(abs_path, temp_dir))
            elif os.path.isfile(abs_path):
                ready_files.append(abs_path)
    except Exception:
        for temp_dir in temp_dirs:
            shutil.rmtree(temp_dir, ignore_errors=True)
        raise
    return ready_files, temp_dirs


def _is_editable_mail(item):
    if item is None:
        return False
    try:
        return getattr(item, "Class", None) == 43 and not bool(getattr(item, "Sent", False))
    except Exception:
        return False


def _outlook_window_hwnd(window):
    try:
        return int(window.HWND) & 0xffffffff
    except Exception:
        try:
            import pythoncom
            return int(window._oleobj_.QueryInterface(pythoncom.IID_IOleWindow).GetWindow()) & 0xffffffff
        except Exception:
            return 0


def _outlook_drop_zone(point, target_hwnd):
    if point is None:
        return "dock"
    import win32gui

    def ribbon_class(name):
        return name == "msodock" or name.startswith(("netui", "msocommandbar", "msodocktop", "msoribbon", "ribbon"))

    try:
        hwnd = win32gui.WindowFromPoint(point)
        if not hwnd:
            return "unknown"
        root = win32gui.GetAncestor(hwnd, GA_ROOT) or hwnd
        if target_hwnd and (root & 0xffffffff) != (target_hwnd & 0xffffffff):
            return "unknown"
        names = []
        while hwnd:
            names.append(win32gui.GetClassName(hwnd).lower())
            if hwnd == root:
                break
            hwnd = win32gui.GetParent(hwnd)
        if any("supergrid" in name for name in names):
            return "list"
        if any(name in ("_wwg", "_wwb", "internet explorer_server", "olktextedit") for name in names):
            return "preview"
        if any(ribbon_class(name) for name in names):
            return "ribbon"

        # Some builds report the top-level frame at gaps between Ribbon controls.
        x, y = point
        ribbon_rects = []

        def collect_ribbon(child, _):
            name = win32gui.GetClassName(child).lower()
            if ribbon_class(name) and win32gui.IsWindowVisible(child):
                ribbon_rects.append(win32gui.GetWindowRect(child))
            return True

        win32gui.EnumChildWindows(root, collect_ribbon, None)
        if any(left <= x < right and top <= y < bottom for left, top, right, bottom in ribbon_rects):
            return "ribbon"
    except (win32gui.error, OSError):
        pass
    return "unknown"


def _select_accessible_mail_row(accessible, child_id):
    import pythoncom

    for _ in range(6):
        role = accessible.Invoke(-5006, 0, pythoncom.DISPATCH_PROPERTYGET, True, child_id)
        if role in (28, 34):
            accessible.Invoke(-5014, 0, pythoncom.DISPATCH_METHOD, False, 2, child_id)  # SELFLAG_TAKESELECTION
            state = accessible.Invoke(-5007, 0, pythoncom.DISPATCH_PROPERTYGET, True, child_id)
            return bool(state & 2)
        if child_id:
            child_id = 0
        else:
            parent = accessible.Invoke(-5000, 0, pythoncom.DISPATCH_PROPERTYGET, True)
            if parent is None:
                break
            accessible = parent.QueryInterface(pythoncom.IID_IDispatch)
    return False


def _select_outlook_drop_row(point):
    """Selects only the accessible mail row at the drop point; headers are excluded."""
    import pythoncom

    class Value(ctypes.Union):
        _fields_ = [("number", wintypes.LONG), ("pointers", ctypes.c_void_p * 2)]

    class Variant(ctypes.Structure):
        _fields_ = [("vt", ctypes.c_ushort), ("reserved", ctypes.c_ushort * 3), ("value", Value)]

    pointer = ctypes.c_void_p()
    child = Variant()
    oleacc = ctypes.OleDLL("oleacc")
    oleacc.AccessibleObjectFromPoint.argtypes = [wintypes.POINT, ctypes.POINTER(ctypes.c_void_p), ctypes.POINTER(Variant)]
    oleacc.AccessibleObjectFromPoint.restype = ctypes.HRESULT
    try:
        oleacc.AccessibleObjectFromPoint(wintypes.POINT(*point), ctypes.byref(pointer), ctypes.byref(child))
        if not pointer.value or child.vt != pythoncom.VT_I4:
            return False
        accessible = pythoncom.ObjectFromAddress(pointer.value, pythoncom.IID_IDispatch)
        return _select_accessible_mail_row(accessible, child.value.number)
    except Exception:
        return False
    finally:
        if pointer.value:
            vtable = ctypes.cast(pointer, ctypes.POINTER(ctypes.POINTER(ctypes.c_void_p))).contents
            ctypes.WINFUNCTYPE(wintypes.ULONG, ctypes.c_void_p)(vtable[2])(pointer)
        ctypes.OleDLL("oleaut32").VariantClear(ctypes.byref(child))


def _outlook_target_window(outlook, target_hwnd=None):
    try:
        active_win = outlook.ActiveWindow()
    except Exception:
        active_win = None
    if not target_hwnd:
        return active_win
    target_hwnd &= 0xffffffff
    if active_win is not None:
        if _outlook_window_hwnd(active_win) == target_hwnd:
            return active_win
    for name in ("Explorers", "Inspectors"):
        try:
            windows = getattr(outlook, name)
            for idx in range(1, windows.Count + 1):
                try:
                    window = windows.Item(idx)
                    if _outlook_window_hwnd(window) == target_hwnd:
                        return window
                except Exception:
                    continue
        except Exception:
            pass
    raise RuntimeError("No se pudo identificar la ventana de Outlook donde soltaste los archivos.")


def _outlook_drop_context(outlook, target_hwnd=None, drop_point=None, zone=None):
    context = {"mail": None, "draft": None, "window": None, "suggested": "new"}
    zone = zone if zone is not None else _outlook_drop_zone(drop_point, target_hwnd)
    if zone == "ribbon":
        return context
    try:
        window = _outlook_target_window(outlook, target_hwnd)
        if window is None:
            return context
        if window.Class == 35:
            item = window.CurrentItem
            if _is_editable_mail(item):
                context.update(draft=item, window=window)
            elif item.Class == 43:
                context["mail"] = item
        elif window.Class == 34:
            exact_row = zone != "list" or (
                _outlook_drop_zone(drop_point, target_hwnd) == "list" and _select_outlook_drop_row(drop_point))
            try:
                inline = window.ActiveInlineResponse
                if _is_editable_mail(inline):
                    context.update(draft=inline, window=window)
            except Exception:
                pass
            if exact_row and zone != "unknown" and window.Selection.Count == 1:
                item = window.Selection.Item(1)
                if item.Class == 43:
                    if _is_editable_mail(item):
                        if context["draft"] is None:
                            context.update(draft=item, window=None)
                    else:
                        context["mail"] = item
        if context["draft"] is not None:
            context["suggested"] = "existing"
        elif context["mail"] is not None and zone != "dock":
            context["suggested"] = "reply_all"
    except Exception:
        pass
    return context


def _outlook_choice_info(context):
    def subject(item):
        try:
            return str(item.Subject or "(sin asunto)").replace("\r", " ").replace("\n", " ")
        except Exception:
            return "(sin asunto)"
    return {"can_reply": context["mail"] is not None, "can_existing": context["draft"] is not None,
            "reply_subject": subject(context["mail"]), "draft_subject": subject(context["draft"]),
            "suggested": context["suggested"]}


def _outlook_mail_target(outlook, target_hwnd=None, action="auto", context=None):
    if action == "new":
        return outlook.CreateItem(0), None, "new"
    if action in ("reply_all", "existing"):
        context = context if context is not None else _outlook_drop_context(outlook, target_hwnd)
        item = context["mail" if action == "reply_all" else "draft"]
        if item is None:
            raise RuntimeError("El correo de destino no está disponible. Elige Correo nuevo.")
        if action == "reply_all":
            return item.ReplyAll(), None, action
        return item, context["window"], action
    if action != "auto":
        raise ValueError("Acción de Outlook no válida.")
    window = _outlook_target_window(outlook, target_hwnd)
    item = None
    if window is not None:
        if window.Class == 35:  # olInspector
            item = window.CurrentItem
        elif window.Class == 34:  # olExplorer
            try:
                inline = window.ActiveInlineResponse
            except Exception:
                inline = None
            if _is_editable_mail(inline):
                return inline, window, "existing"
            selection = window.Selection
            if selection.Count > 1:
                raise RuntimeError("Selecciona un solo correo para responder a todos.")
            if selection.Count == 1:
                item = selection.Item(1)
    if item is not None:
        if item.Class != 43:  # olMail
            raise RuntimeError("Selecciona un correo o abre una respuesta antes de adjuntar.")
        if _is_editable_mail(item):
            return item, window if window.Class == 35 else None, "existing"
        return item.ReplyAll(), None, "reply_all"
    return outlook.CreateItem(0), None, "new"


def _remove_outlook_attachment(mail, attachment):
    try:
        number = attachment.PropertyAccessor.GetProperty(_OUTLOOK_ATTACH_NUMBER)
    except Exception:
        number = None
    try:
        attachment.Delete()
    except Exception:
        # Outlook can report an error after deleting the attachment. Its Count
        # may still include the failed addition, so enumerate actual objects.
        if number is None or any(
            item.PropertyAccessor.GetProperty(_OUTLOOK_ATTACH_NUMBER) == number
            for item in mail.Attachments
        ):
            raise


def attach_paths_to_outlook(paths, outlook_factory=None, target_hwnd=None, action="auto", context=None):
    """Attaches to the target reply/draft, replies to all, or composes a new email."""
    import shutil

    ready_files, temp_dirs = [], []
    com_initialized = False
    try:
        if outlook_factory is None:
            import pythoncom
            import win32com.client

            pythoncom.CoInitialize()
            com_initialized = True
            outlook = win32com.client.Dispatch("Outlook.Application")
        else:
            outlook = outlook_factory()

        ready_files, temp_dirs = prepare_outlook_attachments(paths)
        if not ready_files:
            raise ValueError("No hay archivos válidos para adjuntar.")
        missing = next((path for path in ready_files if not os.path.isfile(path)), None)
        if missing:
            raise FileNotFoundError(f"No se encuentra el archivo para adjuntar: {os.path.basename(missing)}")

        mail, draft_win, mode = _outlook_mail_target(outlook, target_hwnd, action, context)
        added = []
        try:
            for file_path in ready_files:
                added.append(mail.Attachments.Add(file_path, 1))  # olByValue
        except Exception as exc:
            rollback_failed = False
            while added:
                try:
                    _remove_outlook_attachment(mail, added.pop())
                except Exception:
                    rollback_failed = True
            if rollback_failed:
                raise RuntimeError(
                    f"{exc}\nRevisa los adjuntos del borrador antes de reintentar. "
                    "No se pudieron retirar todos los archivos de este intento."
                ) from exc
            try:
                attachments = mail.Attachments
                stale = attachments.Count != sum(1 for _ in attachments)
            except Exception:
                stale = False
            if stale:
                raise RuntimeError(
                    f"{exc}\nOutlook no actualizó la lista de adjuntos. "
                    "Vuelve a abrir el borrador antes de reintentar."
                ) from exc
            raise
        finally:
            added.clear()
        if draft_win is not None:
            try:
                if getattr(draft_win, "WindowState", None) == 1:  # olMinimized
                    draft_win.WindowState = 2  # olNormalWindow
            except Exception:
                pass
            try:
                draft_win.Activate()
            except Exception:
                pass
        else:
            mail.Display(False)
            try:
                inspector = mail.GetInspector
                if inspector is not None:
                    inspector.Activate()
            except Exception:
                pass

        return {"ok": True, "mode": mode, "attached": list(ready_files), "error": None}
    except Exception as exc:
        return {"ok": False, "mode": None, "attached": [], "error": str(exc)}
    finally:
        for temp_dir in temp_dirs:
            shutil.rmtree(temp_dir, ignore_errors=True)
        if com_initialized:
            try:
                import pythoncom
                pythoncom.CoUninitialize()
            except Exception:
                pass


def _show_outlook_drop_action(parent, paths, on_choice, drop_point=None):
    from tkinter import font as tkfont

    background, foreground = "#1d2028", "#f4f7fc"
    metrics = get_screen_metrics(parent, point=drop_point)
    scale = max(1.0, min(2.0, metrics["dpi_scale"]))
    width, height = fit_window_to_screen(int(500*scale), int(418*scale), metrics=metrics, min_w=380, min_h=340)
    sx, sy = width/500, height/418
    body_font = tkfont.Font(root=parent, family="Segoe UI", size=10)
    dialog = tk.Toplevel(parent)
    dialog.withdraw()
    dialog.title("Adjuntar en Outlook")
    dialog.configure(bg=background)
    dialog.resizable(False, False)
    dialog.attributes("-topmost", True)
    left, top = metrics["work_left"], metrics["work_top"]
    right, bottom = left+metrics["work_w"], top+metrics["work_h"]
    x, y = left+(metrics["work_w"]-width)//2, top+(metrics["work_h"]-height)//2
    if drop_point and x-12 <= drop_point[0] < x+width+12 and y-12 <= drop_point[1] < y+height+48:
        px, py = drop_point
        if py+16+height+48 <= bottom:
            y = py+16
        elif py-height-48 >= top:
            y = py-height-48
        elif px+16+width <= right:
            x = px+16
        elif px-width-16 >= left:
            x = px-width-16
    dialog.geometry(f"{width}x{height}+{x}+{y}")
    canvas = tk.Canvas(dialog, bg=background, width=width, height=height, bd=0, highlightthickness=0, takefocus=True)
    canvas.pack(fill="both", expand=True)
    options = [("new", "Correo nuevo", "Abrir un correo vacío con los adjuntos", True)]
    selected = "new"
    closed = False

    def rounded(x1, y1, x2, y2, fill, outline=""):
        x1, x2, y1, y2, radius = x1*sx, x2*sx, y1*sy, y2*sy, 12*min(sx, sy)
        canvas.create_polygon(x1+radius, y1, x2-radius, y1, x2, y1, x2, y1+radius,
                              x2, y2-radius, x2, y2, x2-radius, y2, x1+radius, y2,
                              x1, y2, x1, y2-radius, x1, y1+radius, x1, y1,
                              smooth=True, fill=fill, outline=outline, width=2)

    def caption(text):
        text = str(text)
        while len(text) > 1 and body_font.measure(text) > 388*sx:
            text = text[:-2].rstrip()+"…"
        return text

    def draw():
        canvas.delete("all")
        canvas.create_text(24*sx, 26*sy, anchor="w", text="¿Cómo quieres adjuntar?", fill=foreground, font=("Segoe UI", 15, "bold"))
        canvas.create_text(24*sx, 57*sy, anchor="w", text=f"{len(paths)} elemento(s) · Carpetas como ZIP", fill="#a8b6ca", font=body_font)
        for index, (key, label, detail, available) in enumerate(options):
            top = 84+index*82
            chosen = key == selected
            rounded(20, top, 480, top+72, "#243b59" if chosen else "#272c36", "#70b0ff" if chosen else "#363d4c")
            color = foreground if available else "#768194"
            canvas.create_oval(36*sx, (top+19)*sy, 52*sx, (top+35)*sy, outline="#83baff" if chosen else "#768194", width=2)
            if chosen:
                canvas.create_oval(40*sx, (top+23)*sy, 48*sx, (top+31)*sy, fill="#83baff", outline="")
            canvas.create_text(66*sx, (top+23)*sy, anchor="w", text=label, fill=color, font=("Segoe UI", 11, "bold"))
            canvas.create_text(66*sx, (top+49)*sy, anchor="w", text=caption(detail), fill="#b7c5d9" if available else "#768194", font=body_font)
        canvas.create_text(24*sx, 344*sy, anchor="w", text="Revisa el correo y envíalo cuando esté listo.", fill="#a8b6ca", font=("Segoe UI", 9))
        rounded(254, 370, 356, 406, "#303744")
        rounded(366, 370, 480, 406, "#8fc1ff")
        canvas.create_text(305*sx, 388*sy, text="Cancelar", fill=foreground, font=body_font)
        canvas.create_text(423*sx, 388*sy, text="Continuar", fill="#142238", font=("Segoe UI", 10, "bold"))

    def update(info=None):
        if closed:
            return
        reply = bool(info and info["can_reply"])
        draft = bool(info and info["can_existing"])
        suggested = info.get("suggested") if info else None
        pending = "Buscando en Outlook…"
        options[1:] = [
            ("reply_all", "Responder a todos" + (" · Sugerida" if suggested == "reply_all" else ""), info["reply_subject"] if reply else
             (pending if info is None else "No se identificó un correo de destino"), reply),
            ("existing", "Adjuntar a la respuesta abierta" + (" · Sugerida" if suggested == "existing" else ""), info["draft_subject"] if draft else
             (pending if info is None else "No hay una respuesta o borrador activo"), draft),
        ]
        draw()

    def finish(action=None):
        nonlocal closed
        if not closed:
            closed = True
            on_choice(action)

    def close(action=None):
        finish(action)
        dialog.destroy()

    def click(event):
        nonlocal selected
        px, py = event.x/sx, event.y/sy
        if 370 <= py <= 406:
            if 254 <= px <= 356:
                close()
            elif 366 <= px <= 480:
                close(selected)
        elif 20 <= px <= 480:
            for index, (key, _, _, available) in enumerate(options):
                if available and 84+index*82 <= py <= 156+index*82:
                    selected = key
                    draw()
                    break

    def cycle(step):
        nonlocal selected
        enabled = [key for key, _, _, available in options if available]
        selected = enabled[(enabled.index(selected)+step) % len(enabled)]
        draw()
        return "break"

    canvas.bind("<ButtonRelease-1>", click)
    canvas.bind("<Up>", lambda event: cycle(-1))
    canvas.bind("<Down>", lambda event: cycle(1))
    canvas.bind("<Tab>", lambda event: cycle(1))
    dialog.bind("<Return>", lambda event: close(selected))
    dialog.bind("<Escape>", lambda event: close())
    dialog.bind("<Destroy>", lambda event: finish() if event.widget is dialog else None, add="+")
    dialog.protocol("WM_DELETE_WINDOW", close)
    update()
    hwnd = set_tool_window(dialog, no_activate=False, owner_group="dialog")
    try:
        dark, corner = ctypes.c_int(1), ctypes.c_int(2)
        ctypes.windll.dwmapi.DwmSetWindowAttribute(wintypes.HWND(hwnd), 20, ctypes.byref(dark), 4)
        ctypes.windll.dwmapi.DwmSetWindowAttribute(wintypes.HWND(hwnd), 33, ctypes.byref(corner), 4)
    except Exception:
        pass
    def activate():
        if not closed:
            try:
                dialog.grab_set()
            except tk.TclError:
                pass
            force_window_foreground(dialog, hwnd, canvas)

    dialog.deiconify()
    dialog.after(20, activate)
    return update


def attach_paths_to_outlook_async(paths, on_error=None, target_hwnd=None, parent=None, drop_point=None):
    """Keeps Outlook objects on one worker and the action selector on the Tk thread."""
    import queue
    import threading

    parent = parent if parent is not None else getattr(tk, "_default_root", None)
    if parent is None:
        if on_error:
            on_error("No hay una ventana disponible para elegir la acción de Outlook.")
        return
    paths_snapshot = tuple(paths or ())
    zone = _outlook_drop_zone(drop_point, target_hwnd)
    messages, choices = queue.Queue(), queue.Queue()
    update = None

    def _worker():
        if zone == "ribbon":
            messages.put(("done", attach_paths_to_outlook(paths_snapshot, action="new")))
            return

        import pythoncom
        import win32com.client

        initialized = False
        outlook = context = None
        try:
            pythoncom.CoInitialize()
            initialized = True
            try:
                outlook = win32com.client.Dispatch("Outlook.Application")
            except pythoncom.com_error:
                pass
            if outlook is not None:
                context = _outlook_drop_context(outlook, target_hwnd, drop_point, zone=zone)
            info = _outlook_choice_info(context) if context is not None else {"can_reply": False, "can_existing": False}
            messages.put(("context", info))
            action = choices.get()
            factory = (lambda: outlook) if outlook is not None else None
            result = {"ok": True} if action is None else attach_paths_to_outlook(
                paths_snapshot, outlook_factory=factory, target_hwnd=target_hwnd, action=action, context=context)
            messages.put(("done", result))
        except Exception as exc:
            messages.put(("done", {"ok": False, "error": str(exc)}))
        finally:
            context = outlook = None
            if initialized:
                pythoncom.CoUninitialize()

    def poll():
        try:
            if not parent.winfo_exists():
                choices.put(None)
                return
            while not messages.empty():
                kind, payload = messages.get_nowait()
                if kind == "context":
                    update(payload)
                else:
                    if not payload.get("ok"):
                        error = payload.get("error") or "No se pudo adjuntar en Outlook."
                        if on_error:
                            on_error(error)
                    return
            parent.after(30, poll)
        except (tk.TclError, RuntimeError):
            choices.put(None)

    if zone != "ribbon":
        update = _show_outlook_drop_action(parent, paths_snapshot, choices.put, drop_point)
    parent.after(30, poll)
    threading.Thread(target=_worker, daemon=True, name="OutlookDrop").start()


class _SHELLEXECUTEINFOW(ctypes.Structure):
    _fields_ = [
        ("cbSize", wintypes.DWORD),
        ("fMask", ctypes.c_ulong),
        ("hwnd", wintypes.HWND),
        ("lpVerb", wintypes.LPCWSTR),
        ("lpFile", wintypes.LPCWSTR),
        ("lpParameters", wintypes.LPCWSTR),
        ("lpDirectory", wintypes.LPCWSTR),
        ("nShow", ctypes.c_int),
        ("hInstApp", wintypes.HINSTANCE),
        ("lpIDList", ctypes.c_void_p),
        ("lpClass", wintypes.LPCWSTR),
        ("hkeyClass", wintypes.HKEY),
        ("dwHotKey", wintypes.DWORD),
        ("hMonitor", wintypes.HANDLE),
        ("hProcess", wintypes.HANDLE),
    ]


def show_file_properties(path):
    """Opens the native Windows Properties dialog for the given file/folder/shortcut."""
    raw = os.path.expandvars((path or "").strip().strip('"')).strip()
    if not raw:
        return False
    resolved = resolve_shortcut_target(raw)
    target = resolved if (resolved and os.path.exists(resolved)) else (raw if os.path.exists(raw) else "")
    if not target:
        return False
    try:
        shell32 = ctypes.windll.shell32
        shell32.ShellExecuteExW.argtypes = [ctypes.POINTER(_SHELLEXECUTEINFOW)]
        shell32.ShellExecuteExW.restype = wintypes.BOOL
        sei = _SHELLEXECUTEINFOW()
        sei.cbSize = ctypes.sizeof(_SHELLEXECUTEINFOW)
        sei.fMask = 0x0000000C  # SEE_MASK_INVOKEIDLIST
        sei.lpVerb = "properties"
        sei.lpFile = os.path.abspath(target)
        sei.nShow = 5
        return bool(shell32.ShellExecuteExW(ctypes.byref(sei)))
    except Exception:
        return False


def create_desktop_shortcut(target, name="", args=""):
    """
    Creates a native Windows .lnk shortcut on the user's Desktop using COM IShellLink
    (zero WScript.Shell, zero PowerShell). Returns the created .lnk path or "".
    """
    raw = os.path.expandvars((target or "").strip().strip('"')).strip()
    if not raw:
        return ""
    try:
        import re
        import pythoncom
        from win32com.shell import shell, shellcon

        pythoncom.CoInitialize()
        desktop_dir = shell.SHGetFolderPath(0, shellcon.CSIDL_DESKTOPDIRECTORY, None, 0)
        if not desktop_dir or not os.path.isdir(desktop_dir):
            return ""

        base = (name or "").strip()
        if not base:
            base = os.path.splitext(os.path.basename(raw.rstrip("\\/")))[0] or "Acceso directo"
        safe_base = re.sub(r'[<>:"/\\|?*]+', "_", base).strip(" .") or "Acceso directo"

        lnk_path = os.path.join(desktop_dir, f"{safe_base}.lnk")
        idx = 2
        while os.path.exists(lnk_path):
            lnk_path = os.path.join(desktop_dir, f"{safe_base} ({idx}).lnk")
            idx += 1

        link = pythoncom.CoCreateInstance(
            shell.CLSID_ShellLink,
            None,
            pythoncom.CLSCTX_INPROC_SERVER,
            shell.IID_IShellLink,
        )
        link.SetPath(raw)
        if args:
            link.SetArguments(str(args))
        work_dir = os.path.dirname(raw) if os.path.isfile(raw) else (raw if os.path.isdir(raw) else "")
        if work_dir and os.path.isdir(work_dir):
            link.SetWorkingDirectory(work_dir)
        link.SetDescription(base)

        pf = link.QueryInterface(pythoncom.IID_IPersistFile)
        pf.Save(lnk_path, 0)
        return lnk_path
    except Exception as e:
        print(f"[WindowUtils] create_desktop_shortcut error: {e}")
        return ""


def get_screen_metrics(widget_or_hwnd=None, point=None):
    """
    Detects monitor resolution, usable work area (excluding Windows Taskbar),
    and effective DPI scale for the target widget, HWND, or point.
    """
    sw = max(640, int(user32.GetSystemMetrics(0) or 1920))
    sh = max(480, int(user32.GetSystemMetrics(1) or 1080))
    mon_left, mon_top, mon_right, mon_bottom = 0, 0, sw, sh
    work_left, work_top, work_right, work_bottom = 0, 0, sw, sh
    hwnd = None

    if widget_or_hwnd is not None:
        if isinstance(widget_or_hwnd, int):
            hwnd = widget_or_hwnd
        elif hasattr(widget_or_hwnd, "winfo_exists"):
            try:
                if widget_or_hwnd.winfo_exists():
                    sw = max(sw, int(widget_or_hwnd.winfo_screenwidth() or sw))
                    sh = max(sh, int(widget_or_hwnd.winfo_screenheight() or sh))
                    inner_id = widget_or_hwnd.winfo_id()
                    hwnd = user32.GetAncestor(inner_id, GA_ROOT) or inner_id
            except Exception:
                hwnd = None

    hmon = None
    try:
        if point is not None:
            hmon = user32.MonitorFromPoint(wintypes.POINT(int(point[0]), int(point[1])), 2)
        elif hwnd:
            hmon = user32.MonitorFromWindow(hwnd, 2)
        else:
            hmon = user32.MonitorFromPoint(wintypes.POINT(0, 0), 2)
    except Exception:
        hmon = None

    got_monitor = False
    if hmon:
        try:
            mi = _MONITORINFO()
            mi.cbSize = ctypes.sizeof(_MONITORINFO)
            if user32.GetMonitorInfoW(hmon, ctypes.byref(mi)):
                m, w = mi.rcMonitor, mi.rcWork
                mon_left, mon_top, mon_right, mon_bottom = int(m.left), int(m.top), int(m.right), int(m.bottom)
                work_left, work_top, work_right, work_bottom = int(w.left), int(w.top), int(w.right), int(w.bottom)
                got_monitor = True
        except Exception:
            pass

    if not got_monitor:
        try:
            wr = wintypes.RECT()
            if user32.SystemParametersInfoW(0x0030, 0, ctypes.byref(wr), 0):
                work_left, work_top, work_right, work_bottom = int(wr.left), int(wr.top), int(wr.right), int(wr.bottom)
        except Exception:
            pass

    dpi = 96
    if _shcore is not None and hmon:
        try:
            dx = wintypes.UINT(96)
            dy = wintypes.UINT(96)
            if _shcore.GetDpiForMonitor(hmon, 0, ctypes.byref(dx), ctypes.byref(dy)) == 0 and dx.value > 0:
                dpi = int(dx.value)
        except Exception:
            pass
    if dpi == 96 and hwnd:
        try:
            wdpi = int(user32.GetDpiForWindow(hwnd) or 0)
            if wdpi > 0:
                dpi = wdpi
        except Exception:
            pass
    if dpi == 96:
        try:
            sdpi = int(user32.GetDpiForSystem() or 96)
            if sdpi > 0:
                dpi = sdpi
        except Exception:
            pass

    mon_w = max(320, mon_right - mon_left)
    mon_h = max(240, mon_bottom - mon_top)
    work_w = max(320, work_right - work_left)
    work_h = max(240, work_bottom - work_top)
    dpi_scale = max(1.0, float(dpi) / 96.0)
    return {
        "screen_w": mon_w,
        "screen_h": mon_h,
        "mon_left": mon_left,
        "mon_top": mon_top,
        "mon_right": mon_right,
        "mon_bottom": mon_bottom,
        "work_left": work_left,
        "work_top": work_top,
        "work_right": work_right,
        "work_bottom": work_bottom,
        "work_w": work_w,
        "work_h": work_h,
        "dpi": dpi,
        "dpi_scale": dpi_scale,
    }


def fit_window_to_screen(req_w, req_h, metrics=None, max_w_ratio=0.92, max_h_ratio=0.88, min_w=300, min_h=220):
    """Clamps requested window dimensions cleanly within the active monitor work area."""
    m = metrics or get_screen_metrics()
    max_w = max(240, int(m["work_w"] * max_w_ratio))
    max_h = max(200, int(m["work_h"] * max_h_ratio))
    eff_min_w = min(int(min_w), max_w)
    eff_min_h = min(int(min_h), max_h)
    w = max(eff_min_w, min(max_w, int(round(req_w))))
    h = max(eff_min_h, min(max_h, int(round(req_h))))
    return w, h


_FRAMELESS_RESIZE_CURSORS = {
    "nw": "size_nw_se",
    "se": "size_nw_se",
    "ne": "size_ne_sw",
    "sw": "size_ne_sw",
    "n": "sb_v_double_arrow",
    "s": "sb_v_double_arrow",
    "e": "sb_h_double_arrow",
    "w": "sb_h_double_arrow",
}


def enable_frameless_resize(
    window,
    min_w,
    min_h,
    max_w=None,
    max_h=None,
    grip=None,
    drag_widgets=(),
    on_resize=None,
    on_resize_end=None,
    margin=8,
):
    """
    Enables reliable 8-direction edge/corner resizing, bottom-right grip resizing,
    and optional header-bar dragging on a frameless overrideredirect Toplevel.
    Binds at Toplevel level so edge detection works across all child containers.
    """
    rsz = {
        "active": False,
        "dir": "",
        "drag": False,
        "sx": 0,
        "sy": 0,
        "sw": 0,
        "sh": 0,
        "wx": 0,
        "wy": 0,
        "last_w": 0,
        "last_h": 0,
        "dx": 0,
        "dy": 0,
        "cur": "",
        "min_w": int(min_w),
        "min_h": int(min_h),
        "max_w": max_w,
        "max_h": max_h,
    }
    drag_set = set(drag_widgets or ())

    def _detect_edge(e):
        if grip is not None and e.widget is grip:
            return "se"
        try:
            rx = e.x_root - window.winfo_x()
            ry = e.y_root - window.winfo_y()
            cw = window.winfo_width()
            ch = window.winfo_height()
        except Exception:
            return ""
        if cw <= 0 or ch <= 0:
            return ""
        d = ""
        if ry >= ch - margin:
            d += "s"
        elif ry <= margin:
            d += "n"
        if rx >= cw - margin:
            d += "e"
        elif rx <= margin:
            d += "w"
        return d

    def _set_cursor(cur_name):
        if rsz["cur"] != cur_name:
            rsz["cur"] = cur_name
            try:
                window.configure(cursor=cur_name)
            except Exception:
                pass

    def _on_motion(e):
        if rsz["active"] or rsz["drag"]:
            return
        d = _detect_edge(e)
        _set_cursor(_FRAMELESS_RESIZE_CURSORS.get(d, ""))

    def _on_press(e, forced_dir=""):
        if not window.winfo_exists():
            return
        d = forced_dir or _detect_edge(e)
        if d:
            rsz.update({
                "active": True,
                "drag": False,
                "dir": d,
                "sx": e.x_root,
                "sy": e.y_root,
                "sw": window.winfo_width(),
                "sh": window.winfo_height(),
                "wx": window.winfo_x(),
                "wy": window.winfo_y(),
                "last_w": window.winfo_width(),
                "last_h": window.winfo_height(),
            })
            _set_cursor(_FRAMELESS_RESIZE_CURSORS.get(d, ""))
            return
        if e.widget in drag_set:
            rsz["drag"] = True
            rsz["dx"] = e.x_root - window.winfo_x()
            rsz["dy"] = e.y_root - window.winfo_y()

    def _on_move(e):
        if not window.winfo_exists():
            return
        if rsz["active"]:
            m = get_screen_metrics(window)
            eff_max_w = int(rsz["max_w"]) if rsz["max_w"] else max(rsz["min_w"], int(m["work_w"] * 0.96))
            eff_max_h = int(rsz["max_h"]) if rsz["max_h"] else max(rsz["min_h"], int(m["work_h"] * 0.94))
            eff_min_w = min(rsz["min_w"], eff_max_w)
            eff_min_h = min(rsz["min_h"], eff_max_h)

            dx = e.x_root - rsz["sx"]
            dy = e.y_root - rsz["sy"]
            nw, nh, nx, ny = rsz["sw"], rsz["sh"], rsz["wx"], rsz["wy"]
            if "e" in rsz["dir"]:
                nw = max(eff_min_w, min(eff_max_w, rsz["sw"] + dx))
            if "w" in rsz["dir"]:
                nw = max(eff_min_w, min(eff_max_w, rsz["sw"] - dx))
                nx = rsz["wx"] + (rsz["sw"] - nw)
            if "s" in rsz["dir"]:
                nh = max(eff_min_h, min(eff_max_h, rsz["sh"] + dy))
            if "n" in rsz["dir"]:
                nh = max(eff_min_h, min(eff_max_h, rsz["sh"] - dy))
                ny = rsz["wy"] + (rsz["sh"] - nh)

            nx = max(m["mon_left"] - int(nw * 0.4), min(m["mon_right"] - int(nw * 0.6), int(nx)))
            ny = max(m["work_top"], min(m["work_bottom"] - 40, int(ny)))
            rsz["last_w"] = int(nw)
            rsz["last_h"] = int(nh)
            window.geometry(f"{int(nw)}x{int(nh)}+{int(nx)}+{int(ny)}")
            if callable(on_resize):
                try:
                    on_resize(int(nw), int(nh))
                except Exception:
                    pass
            return

        if rsz["drag"]:
            nx = e.x_root - rsz["dx"]
            ny = e.y_root - rsz["dy"]
            window.geometry(f"+{int(nx)}+{int(ny)}")

    def _on_release(_e):
        was_active = rsz["active"]
        rsz["active"] = False
        rsz["drag"] = False
        _set_cursor("")
        if was_active and callable(on_resize_end) and window.winfo_exists():
            try:
                fw = rsz["last_w"] or window.winfo_width()
                fh = rsz["last_h"] or window.winfo_height()
                on_resize_end(int(fw), int(fh))
            except Exception:
                pass

    window.bind("<Motion>", _on_motion, add="+")
    window.bind("<ButtonPress-1>", _on_press, add="+")
    window.bind("<B1-Motion>", _on_move, add="+")
    window.bind("<ButtonRelease-1>", _on_release, add="+")
    if grip is not None:
        grip.bind("<ButtonPress-1>", lambda e: (_on_press(e, "se"), "break")[1])
        grip.bind("<B1-Motion>", lambda e: (_on_move(e), "break")[1])
        grip.bind("<ButtonRelease-1>", lambda e: (_on_release(e), "break")[1])
    return rsz


def ask_styled_text(title, prompt, initialvalue="", parent=None, ok_text="Guardar", cancel_text="Cancelar"):
    """
    Modern monochrome dark-glass modal text prompt matching Alioth Dockbar's
    Launchpad / Spotlight / CustomMenu aesthetic (replaces legacy Tk simpledialog.askstring).
    Returns entered string or None if cancelled.
    """
    from PIL import Image, ImageDraw, ImageTk

    result = [None]
    created_root = False
    master = parent
    if master is None:
        master = getattr(tk, "_default_root", None)
    if master is None:
        master = tk.Tk()
        master.withdraw()
        created_root = True

    metrics = get_screen_metrics(master)
    s = metrics["dpi_scale"]
    W, H = fit_window_to_screen(int(430 * s), int(184 * s), metrics=metrics, min_w=320, min_h=150)
    sx = W / 430.0
    sy = H / 184.0
    sc = min(sx, sy)

    KEY_HEX = "#010203"
    KEY_RGB = (1, 2, 3)
    CARD_RGBA = (29, 30, 34, 255)
    ENTRY_HEX = "#2b2d33"
    ENTRY_RGBA = (43, 45, 51, 255)

    dlg = tk.Toplevel(master)
    dlg.title(title or "")
    dlg.overrideredirect(True)
    dlg.attributes("-topmost", True)
    dlg.attributes("-transparentcolor", KEY_HEX)
    dlg.attributes("-alpha", 0.94)
    dlg.configure(bg=KEY_HEX)

    px = metrics["work_left"] + (metrics["work_w"] - W) // 2
    py = metrics["work_top"] + int((metrics["work_h"] - H) * 0.42)
    dlg.geometry(f"{W}x{H}+{px}+{py}")

    top_hwnd = set_tool_window(dlg, owner_hwnd=None, layered=False, no_activate=False, owner_group="dialog")

    canvas = tk.Canvas(dlg, width=W, height=H, bg=KEY_HEX, highlightthickness=0, bd=0)
    canvas.place(x=0, y=0, width=W, height=H)

    var = tk.StringVar(master=dlg, value=str(initialvalue or ""))
    entry = tk.Entry(
        dlg,
        textvariable=var,
        bg=ENTRY_HEX,
        fg="#f8fafc",
        insertbackground="#ffffff",
        selectbackground="#525866",
        selectforeground="#ffffff",
        bd=0,
        highlightthickness=0,
        relief=tk.FLAT,
        font=("Segoe UI", 12),
    )
    entry.place(x=int(34 * sx), y=int(82 * sy), width=W - int(68 * sx), height=max(24, int(26 * sy)))

    state = {"hov": None, "drag": None, "photo": None}
    btn_cancel = (int(W - 224 * sx), int(H - 50 * sy), int(W - 126 * sx), int(H - 18 * sy))
    btn_ok = (int(W - 116 * sx), int(H - 50 * sy), int(W - 22 * sx), int(H - 18 * sy))
    btn_x = (int(W - 38 * sx), int(12 * sy), int(W - 12 * sx), int(38 * sy))

    def _render():
        if not dlg.winfo_exists():
            return
        ss = 2
        hi = Image.new("RGBA", (W * ss, H * ss), (0, 0, 0, 0))
        hd = ImageDraw.Draw(hi, "RGBA")
        # Outer dark-glass rounded card
        hd.rounded_rectangle(
            [2, 2, W * ss - 3, H * ss - 3],
            radius=max(16, int(36 * sc)),
            fill=CARD_RGBA,
            outline=(255, 255, 255, 85),
            width=max(2, int(2 * sc)),
        )
        # Header divider
        div_y_hi = int(45 * sy * ss)
        pad_hi = int(22 * sx * ss)
        hd.line([(pad_hi, div_y_hi), (W * ss - pad_hi, div_y_hi)], fill=(255, 255, 255, 22), width=2)
        # Rounded Search-style input pill with crisp WHITE border
        hd.rounded_rectangle(
            [pad_hi, int(75 * sy * ss), W * ss - pad_hi, int(116 * sy * ss)],
            radius=max(18, int(40 * sc)),
            fill=ENTRY_RGBA,
            outline=(255, 255, 255, 225),
            width=max(2, int(3 * sc)),
        )
        # Close (X) circular button
        cx2, cy2 = int((W - 25 * sx) * ss), int(25 * sy * ss)
        xr = max(16, int(22 * sc))
        xa = max(6, int(8 * sc))
        if state["hov"] == "x":
            hd.ellipse([cx2 - xr, cy2 - xr, cx2 + xr, cy2 + xr], fill=(64, 68, 78, 255))
        hd.line([(cx2 - xa, cy2 - xa), (cx2 + xa, cy2 + xa)], fill=(212, 214, 220, 255), width=max(2, int(3 * sc)))
        hd.line([(cx2 + xa, cy2 - xa), (cx2 - xa, cy2 + xa)], fill=(212, 214, 220, 255), width=max(2, int(3 * sc)))

        # Cancel pill button
        c1, c2, c3, c4 = [v * ss for v in btn_cancel]
        c_fill = (62, 65, 74, 255) if state["hov"] == "cancel" else (46, 48, 56, 255)
        hd.rounded_rectangle([c1, c2, c3, c4], radius=max(14, int(30 * sc)), fill=c_fill, outline=(255, 255, 255, 55), width=2)

        # Primary OK pill button (crisp white)
        o1, o2, o3, o4 = [v * ss for v in btn_ok]
        o_fill = (255, 255, 255, 255) if state["hov"] == "ok" else (238, 240, 244, 255)
        hd.rounded_rectangle([o1, o2, o3, o4], radius=max(14, int(30 * sc)), fill=o_fill)

        im = hi.resize((W, H), Image.Resampling.LANCZOS)
        d = ImageDraw.Draw(im, "RGBA")
        f_title = resolve_styled_font("Segoe UI", max(12, int(13 * sc)), bold=True)
        f_prompt = resolve_styled_font("Segoe UI", max(10, int(11 * sc)))
        f_btn = resolve_styled_font("Segoe UI", max(10, int(11 * sc)), bold=True)

        d.text((int(22 * sx), int(25 * sy)), str(title or ""), font=f_title, fill=(248, 250, 252, 255), anchor="lm")
        d.text((int(24 * sx), int(60 * sy)), str(prompt or ""), font=f_prompt, fill=(161, 165, 174, 255), anchor="lm")
        d.text(((btn_cancel[0] + btn_cancel[2]) // 2, (btn_cancel[1] + btn_cancel[3]) // 2), cancel_text, font=f_btn, fill=(228, 230, 236, 255), anchor="mm")
        d.text(((btn_ok[0] + btn_ok[2]) // 2, (btn_ok[1] + btn_ok[3]) // 2), ok_text, font=f_btn, fill=(18, 19, 23, 255), anchor="mm")

        flat = flatten_pil_for_colorkey(im, key_rgb=KEY_RGB, alpha_threshold=64)
        state["photo"] = ImageTk.PhotoImage(flat, master=dlg)
        canvas.delete("all")
        canvas.create_image(0, 0, image=state["photo"], anchor="nw")

    def _hit(x, y):
        for name, (x1, y1, x2, y2) in (("ok", btn_ok), ("cancel", btn_cancel), ("x", btn_x)):
            if x1 <= x <= x2 and y1 <= y <= y2:
                return name
        return None

    def _confirm(_e=None):
        result[0] = var.get()
        try:
            dlg.destroy()
        except Exception:
            pass

    def _cancel(_e=None):
        result[0] = None
        try:
            dlg.destroy()
        except Exception:
            pass

    def _on_motion(e):
        h = _hit(e.x, e.y)
        if h != state["hov"]:
            state["hov"] = h
            canvas.configure(cursor="hand2" if h else "")
            _render()

    def _on_press(e):
        h = _hit(e.x, e.y)
        if h == "ok":
            _confirm()
        elif h in ("cancel", "x"):
            _cancel()
        elif e.y <= int(46 * sy):
            state["drag"] = (e.x_root - dlg.winfo_x(), e.y_root - dlg.winfo_y())
        else:
            entry.focus_set()

    def _on_drag(e):
        if state["drag"]:
            dx, dy = state["drag"]
            dlg.geometry(f"+{e.x_root - dx}+{e.y_root - dy}")

    def _on_release(_e):
        state["drag"] = None

    canvas.bind("<Motion>", _on_motion)
    canvas.bind("<Button-1>", _on_press)
    canvas.bind("<B1-Motion>", _on_drag)
    canvas.bind("<ButtonRelease-1>", _on_release)
    dlg.bind("<Escape>", _cancel)
    entry.bind("<Escape>", _cancel)
    entry.bind("<Return>", _confirm)

    _render()

    def _focus_now():
        if not dlg.winfo_exists():
            return
        force_window_foreground(dlg, top_hwnd, entry)
        try:
            entry.select_range(0, tk.END)
            entry.icursor(tk.END)
        except Exception:
            pass

    dlg.after(20, _focus_now)
    dlg.grab_set()
    dlg.wait_window()
    if created_root:
        try:
            master.destroy()
        except Exception:
            pass
    return result[0]




