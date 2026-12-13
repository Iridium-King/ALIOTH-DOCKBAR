import ctypes
import math
import os
import time
import uuid
from ctypes import wintypes
from PIL import Image, ImageFilter, ImageOps

# Module-isolated WinDLL instances so custom argtypes never collide with ctypes.windll singletons
user32 = ctypes.WinDLL("user32", use_last_error=True)
gdi32 = ctypes.WinDLL("gdi32")
kernel32 = ctypes.WinDLL("kernel32")
d3d11 = ctypes.WinDLL("d3d11")
dxgi = ctypes.WinDLL("dxgi")

# Win32 constants
WS_CHILD = 0x40000000
WS_POPUP = 0x80000000
WS_VISIBLE = 0x10000000
WS_CLIPSIBLINGS = 0x04000000

WS_EX_LAYERED = 0x00080000
WS_EX_TOOLWINDOW = 0x00000080
WS_EX_NOACTIVATE = 0x08000000
WS_EX_TRANSPARENT = 0x00000020
WS_EX_NOREDIRECTIONBITMAP = 0x00200000

GWL_STYLE = -16
GWL_EXSTYLE = -20
GW_CHILD = 5
GW_HWNDNEXT = 2

SWP_NOSIZE = 0x0001
SWP_NOMOVE = 0x0002
SWP_NOZORDER = 0x0004
SWP_NOACTIVATE = 0x0010
SWP_FRAMECHANGED = 0x0020
SWP_SHOWWINDOW = 0x0040

SMTO_NORMAL = 0x0000
LWA_ALPHA = 0x00000002
ULW_ALPHA = 0x00000002
AC_SRC_OVER = 0
AC_SRC_ALPHA = 1
SRCCOPY = 0x00CC0020
DIB_RGB_COLORS = 0

WM_ERASEBKGND = 0x0014
WM_PAINT = 0x000F
WM_NCHITTEST = 0x0084
WM_MOUSEACTIVATE = 0x0021
WM_DISPLAYCHANGE = 0x007E
WM_DESTROY = 0x0002

HTTRANSPARENT = -1
MA_NOACTIVATE = 3

RDW_INVALIDATE = 0x0001
RDW_ERASE = 0x0004
RDW_ALLCHILDREN = 0x0080
RDW_UPDATENOW = 0x0100

SM_CXSCREEN = 0
SM_CYSCREEN = 1
SM_XVIRTUALSCREEN = 76
SM_YVIRTUALSCREEN = 77
SM_CXVIRTUALSCREEN = 78
SM_CYVIRTUALSCREEN = 79

D3D_DRIVER_TYPE_HARDWARE = 1
D3D_DRIVER_TYPE_WARP = 5
D3D11_CREATE_DEVICE_BGRA_SUPPORT = 0x20
D3D11_SDK_VERSION = 7

DXGI_FORMAT_B8G8R8A8_UNORM = 87
DXGI_USAGE_RENDER_TARGET_OUTPUT = 0x20
DXGI_SCALING_STRETCH = 0
DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL = 3
DXGI_ALPHA_MODE_IGNORE = 3
DXGI_MWA_NO_ALT_ENTER = 2

LRESULT = ctypes.c_ssize_t
WPARAM = ctypes.c_size_t
LPARAM = ctypes.c_ssize_t

WNDPROC = ctypes.WINFUNCTYPE(LRESULT, wintypes.HWND, wintypes.UINT, WPARAM, LPARAM)
ENUMWINDOWSPROC = ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, LPARAM)
MONITORENUMPROC = ctypes.WINFUNCTYPE(
    wintypes.BOOL, ctypes.c_void_p, wintypes.HDC, ctypes.POINTER(wintypes.RECT), LPARAM
)


class WNDCLASSEXW(ctypes.Structure):
    _fields_ = [
        ("cbSize", wintypes.UINT),
        ("style", wintypes.UINT),
        ("lpfnWndProc", WNDPROC),
        ("cbClsExtra", ctypes.c_int),
        ("cbWndExtra", ctypes.c_int),
        ("hInstance", wintypes.HINSTANCE),
        ("hIcon", wintypes.HICON),
        ("hCursor", wintypes.HANDLE),
        ("hbrBackground", wintypes.HBRUSH),
        ("lpszMenuName", wintypes.LPCWSTR),
        ("lpszClassName", wintypes.LPCWSTR),
        ("hIconSm", wintypes.HICON),
    ]


class PAINTSTRUCT(ctypes.Structure):
    _fields_ = [
        ("hdc", wintypes.HDC),
        ("fErase", wintypes.BOOL),
        ("rcPaint", wintypes.RECT),
        ("fRestore", wintypes.BOOL),
        ("fIncUpdate", wintypes.BOOL),
        ("rgbReserved", ctypes.c_byte * 32),
    ]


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
        ("BlendOp", ctypes.c_ubyte),
        ("BlendFlags", ctypes.c_ubyte),
        ("SourceConstantAlpha", ctypes.c_ubyte),
        ("AlphaFormat", ctypes.c_ubyte),
    ]


class GUID(ctypes.Structure):
    _fields_ = [
        ("Data1", wintypes.DWORD),
        ("Data2", wintypes.WORD),
        ("Data3", wintypes.WORD),
        ("Data4", ctypes.c_ubyte * 8),
    ]

    @classmethod
    def from_str(cls, s):
        return cls.from_buffer_copy(uuid.UUID(s).bytes_le)


class DXGI_SWAP_CHAIN_DESC1(ctypes.Structure):
    _fields_ = [
        ("Width", wintypes.UINT),
        ("Height", wintypes.UINT),
        ("Format", wintypes.UINT),
        ("Stereo", wintypes.BOOL),
        ("SampleCount", wintypes.UINT),
        ("SampleQuality", wintypes.UINT),
        ("BufferUsage", wintypes.UINT),
        ("BufferCount", wintypes.UINT),
        ("Scaling", wintypes.UINT),
        ("SwapEffect", wintypes.UINT),
        ("AlphaMode", wintypes.UINT),
        ("Flags", wintypes.UINT),
    ]


IID_IDXGIFactory2 = GUID.from_str("50c83a1c-e072-4c48-87b0-3630fa36a6d0")
IID_ID3D11Texture2D = GUID.from_str("6f15aaf2-d208-4e89-9ab4-489535d34f9c")
IID_IDXGIDevice3 = GUID.from_str("6007896c-3244-4afd-bf18-a6d3beda5023")


# 64-bit safe Win32 prototypes
kernel32.GetModuleHandleW.argtypes = [wintypes.LPCWSTR]
kernel32.GetModuleHandleW.restype = wintypes.HINSTANCE

user32.RegisterClassExW.argtypes = [ctypes.POINTER(WNDCLASSEXW)]
user32.RegisterClassExW.restype = wintypes.ATOM

user32.DefWindowProcW.argtypes = [wintypes.HWND, wintypes.UINT, WPARAM, LPARAM]
user32.DefWindowProcW.restype = LRESULT

user32.CreateWindowExW.argtypes = [
    wintypes.DWORD, wintypes.LPCWSTR, wintypes.LPCWSTR, wintypes.DWORD,
    ctypes.c_int, ctypes.c_int, ctypes.c_int, ctypes.c_int,
    wintypes.HWND, wintypes.HMENU, wintypes.HINSTANCE, wintypes.LPVOID,
]
user32.CreateWindowExW.restype = wintypes.HWND

user32.DestroyWindow.argtypes = [wintypes.HWND]
user32.DestroyWindow.restype = wintypes.BOOL

user32.FindWindowW.argtypes = [wintypes.LPCWSTR, wintypes.LPCWSTR]
user32.FindWindowW.restype = wintypes.HWND

user32.FindWindowExW.argtypes = [wintypes.HWND, wintypes.HWND, wintypes.LPCWSTR, wintypes.LPCWSTR]
user32.FindWindowExW.restype = wintypes.HWND

user32.EnumWindows.argtypes = [ENUMWINDOWSPROC, LPARAM]
user32.EnumWindows.restype = wintypes.BOOL

user32.EnumDisplayMonitors.argtypes = [wintypes.HDC, ctypes.POINTER(wintypes.RECT), MONITORENUMPROC, LPARAM]
user32.EnumDisplayMonitors.restype = wintypes.BOOL

user32.SendMessageTimeoutW.argtypes = [
    wintypes.HWND, wintypes.UINT, WPARAM, LPARAM,
    wintypes.UINT, wintypes.UINT, ctypes.POINTER(ctypes.c_size_t),
]
user32.SendMessageTimeoutW.restype = LRESULT

user32.SetParent.argtypes = [wintypes.HWND, wintypes.HWND]
user32.SetParent.restype = wintypes.HWND

user32.GetParent.argtypes = [wintypes.HWND]
user32.GetParent.restype = wintypes.HWND

user32.SetWindowLongW.argtypes = [wintypes.HWND, ctypes.c_int, wintypes.LONG]
user32.SetWindowLongW.restype = wintypes.LONG

user32.GetWindowLongW.argtypes = [wintypes.HWND, ctypes.c_int]
user32.GetWindowLongW.restype = wintypes.LONG

user32.SetLayeredWindowAttributes.argtypes = [wintypes.HWND, wintypes.COLORREF, ctypes.c_ubyte, wintypes.DWORD]
user32.SetLayeredWindowAttributes.restype = wintypes.BOOL

user32.UpdateLayeredWindow.argtypes = [
    wintypes.HWND, wintypes.HDC,
    ctypes.POINTER(wintypes.POINT), ctypes.POINTER(wintypes.SIZE),
    wintypes.HDC, ctypes.POINTER(wintypes.POINT),
    wintypes.COLORREF, ctypes.POINTER(BLENDFUNCTION), wintypes.DWORD,
]
user32.UpdateLayeredWindow.restype = wintypes.BOOL

user32.GetWindow.argtypes = [wintypes.HWND, wintypes.UINT]
user32.GetWindow.restype = wintypes.HWND

user32.GetClassNameW.argtypes = [wintypes.HWND, wintypes.LPWSTR, ctypes.c_int]
user32.GetClassNameW.restype = ctypes.c_int

user32.IsWindowVisible.argtypes = [wintypes.HWND]
user32.IsWindowVisible.restype = wintypes.BOOL

user32.SetWindowPos.argtypes = [
    wintypes.HWND, wintypes.HWND, ctypes.c_int, ctypes.c_int, ctypes.c_int, ctypes.c_int, wintypes.UINT
]
user32.SetWindowPos.restype = wintypes.BOOL

user32.GetWindowRect.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.RECT)]
user32.GetWindowRect.restype = wintypes.BOOL

user32.IsWindow.argtypes = [wintypes.HWND]
user32.IsWindow.restype = wintypes.BOOL

user32.ShowWindow.argtypes = [wintypes.HWND, ctypes.c_int]
user32.ShowWindow.restype = wintypes.BOOL

user32.BeginPaint.argtypes = [wintypes.HWND, ctypes.POINTER(PAINTSTRUCT)]
user32.BeginPaint.restype = wintypes.HDC

user32.EndPaint.argtypes = [wintypes.HWND, ctypes.POINTER(PAINTSTRUCT)]
user32.EndPaint.restype = wintypes.BOOL

user32.InvalidateRect.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.RECT), wintypes.BOOL]
user32.InvalidateRect.restype = wintypes.BOOL

user32.UpdateWindow.argtypes = [wintypes.HWND]
user32.UpdateWindow.restype = wintypes.BOOL

user32.RedrawWindow.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.RECT), wintypes.HRGN, wintypes.UINT]
user32.RedrawWindow.restype = wintypes.BOOL

user32.GetDC.argtypes = [wintypes.HWND]
user32.GetDC.restype = wintypes.HDC

d3d11.D3D11CreateDevice.argtypes = [
    ctypes.c_void_p, ctypes.c_int, ctypes.c_void_p, wintypes.UINT,
    ctypes.c_void_p, wintypes.UINT, wintypes.UINT,
    ctypes.POINTER(ctypes.c_void_p), ctypes.POINTER(wintypes.UINT), ctypes.POINTER(ctypes.c_void_p),
]
d3d11.D3D11CreateDevice.restype = ctypes.c_long

dxgi.CreateDXGIFactory1.argtypes = [ctypes.POINTER(GUID), ctypes.POINTER(ctypes.c_void_p)]
dxgi.CreateDXGIFactory1.restype = ctypes.c_long

user32.ReleaseDC.argtypes = [wintypes.HWND, wintypes.HDC]
user32.ReleaseDC.restype = ctypes.c_int

gdi32.CreateCompatibleDC.argtypes = [wintypes.HDC]
gdi32.CreateCompatibleDC.restype = wintypes.HDC

gdi32.DeleteDC.argtypes = [wintypes.HDC]
gdi32.DeleteDC.restype = wintypes.BOOL

gdi32.CreateDIBSection.argtypes = [
    wintypes.HDC, ctypes.POINTER(BITMAPINFOHEADER), wintypes.UINT,
    ctypes.POINTER(ctypes.c_void_p), wintypes.HANDLE, wintypes.DWORD,
]
gdi32.CreateDIBSection.restype = wintypes.HBITMAP

gdi32.SelectObject.argtypes = [wintypes.HDC, wintypes.HGDIOBJ]
gdi32.SelectObject.restype = wintypes.HGDIOBJ

gdi32.DeleteObject.argtypes = [wintypes.HGDIOBJ]
gdi32.DeleteObject.restype = wintypes.BOOL

gdi32.BitBlt.argtypes = [
    wintypes.HDC, ctypes.c_int, ctypes.c_int, ctypes.c_int, ctypes.c_int,
    wintypes.HDC, ctypes.c_int, ctypes.c_int, wintypes.DWORD,
]
gdi32.BitBlt.restype = wintypes.BOOL


_CLASS_NAME = "AliothDesktopWallpaperLayerClass"
_class_registered = False
_wndproc_ref = None
_instances_by_hwnd = {}


def _hex_to_rgb(value, default=(15, 23, 42)):
    try:
        s = str(value or "").strip().lstrip("#")
        if len(s) == 3:
            s = "".join(c * 2 for c in s)
        if len(s) == 6:
            return int(s[0:2], 16), int(s[2:4], 16), int(s[4:6], 16)
    except Exception:
        pass
    return default


def enumerate_monitor_rects():
    """Returns list of monitor rectangles (left, top, right, bottom) in virtual screen coordinates."""
    rects = []

    def _cb(_hmon, _hdc, rect_ptr, _lparam):
        if rect_ptr:
            r = rect_ptr.contents
            rects.append((int(r.left), int(r.top), int(r.right), int(r.bottom)))
        return True

    cb = MONITORENUMPROC(_cb)
    try:
        user32.EnumDisplayMonitors(0, None, cb, 0)
    except Exception:
        pass
    if not rects:
        w = max(320, int(user32.GetSystemMetrics(SM_CXSCREEN) or 1920))
        h = max(240, int(user32.GetSystemMetrics(SM_CYSCREEN) or 1080))
        rects.append((0, 0, w, h))
    return rects


def compute_target_geometry(monitor_mode="all"):
    """
    Returns (target_rect, monitor_rects) where target_rect is (left, top, width, height)
    and monitor_rects is the list of monitors intersecting the target canvas.
    """
    all_mons = enumerate_monitor_rects()
    mode = str(monitor_mode or "all").strip().lower()
    if mode == "primary":
        primary = None
        for r in all_mons:
            if r[0] == 0 and r[1] == 0:
                primary = r
                break
        if primary is None:
            pw = max(320, int(user32.GetSystemMetrics(SM_CXSCREEN) or 1920))
            ph = max(240, int(user32.GetSystemMetrics(SM_CYSCREEN) or 1080))
            primary = (0, 0, pw, ph)
        return (primary[0], primary[1], max(1, primary[2] - primary[0]), max(1, primary[3] - primary[1])), [primary]

    vx = int(user32.GetSystemMetrics(SM_XVIRTUALSCREEN))
    vy = int(user32.GetSystemMetrics(SM_YVIRTUALSCREEN))
    vw = int(user32.GetSystemMetrics(SM_CXVIRTUALSCREEN))
    vh = int(user32.GetSystemMetrics(SM_CYVIRTUALSCREEN))
    if vw <= 0 or vh <= 0:
        left = min(r[0] for r in all_mons)
        top = min(r[1] for r in all_mons)
        right = max(r[2] for r in all_mons)
        bottom = max(r[3] for r in all_mons)
        vx, vy, vw, vh = left, top, max(1, right - left), max(1, bottom - top)
    return (vx, vy, vw, vh), all_mons


def resolve_desktop_host():
    """
    Resolves the Windows Desktop shell parent strictly below desktop icons (SHELLDLL_DefView)
    and above the system wallpaper, supporting both:
    - Windows 11 24H2 / 25H2 Raised Desktop (Progman owns both SHELLDLL_DefView and WorkerW)
    - Windows 10 / Windows 11 <= 23H2 (sibling WorkerW behind SHELLDLL_DefView host)
    """
    progman = user32.FindWindowW("Progman", None)
    if not progman:
        return None

    res = ctypes.c_size_t(0)
    defview_in_progman = user32.FindWindowExW(progman, 0, "SHELLDLL_DefView", None)
    workerw_in_progman = user32.FindWindowExW(progman, 0, "WorkerW", None)
    if not (defview_in_progman and workerw_in_progman):
        try:
            user32.SendMessageTimeoutW(progman, 0x052C, 0x0000000D, 0x00000001, SMTO_NORMAL, 1000, ctypes.byref(res))
        except Exception:
            pass
        defview_in_progman = user32.FindWindowExW(progman, 0, "SHELLDLL_DefView", None)
        workerw_in_progman = user32.FindWindowExW(progman, 0, "WorkerW", None)
    progman_ex = user32.GetWindowLongW(progman, GWL_EXSTYLE)

    # Windows 11 24H2 / 25H2 Raised Desktop model
    if defview_in_progman and (workerw_in_progman or (progman_ex & WS_EX_NOREDIRECTIONBITMAP)):
        return {
            "mode": "win11_raised",
            "parent": int(progman),
            "insert_after": int(defview_in_progman),
            "progman": int(progman),
            "defview": int(defview_in_progman),
            "workerw": int(workerw_in_progman or 0),
        }

    # Classic split fallback (0x052C with 0, 0) for Win10 / Win11 <= 23H2
    if not workerw_in_progman:
        try:
            user32.SendMessageTimeoutW(progman, 0x052C, 0, 0, SMTO_NORMAL, 1000, ctypes.byref(res))
        except Exception:
            pass

    found_defview = [0]
    found_workerw = [0]

    def _enum_cb(top_hwnd, _lparam):
        dv = user32.FindWindowExW(top_hwnd, 0, "SHELLDLL_DefView", None)
        if dv:
            found_defview[0] = int(dv)
            ww = user32.FindWindowExW(0, top_hwnd, "WorkerW", None)
            if ww:
                found_workerw[0] = int(ww)
            return False
        return True

    cb = ENUMWINDOWSPROC(_enum_cb)
    user32.EnumWindows(cb, 0)

    if found_workerw[0]:
        return {
            "mode": "classic_workerw",
            "parent": int(found_workerw[0]),
            "insert_after": 0,
            "progman": int(progman),
            "defview": int(found_defview[0]),
            "workerw": int(found_workerw[0]),
        }

    # Fallback: attach directly inside Progman behind SHELLDLL_DefView if present
    defview_in_progman = defview_in_progman or user32.FindWindowExW(progman, 0, "SHELLDLL_DefView", None)
    if defview_in_progman:
        return {
            "mode": "win11_raised",
            "parent": int(progman),
            "insert_after": int(defview_in_progman),
            "progman": int(progman),
            "defview": int(defview_in_progman),
            "workerw": int(user32.FindWindowExW(progman, 0, "WorkerW", None) or 0),
        }
    return None


def _render_gradient_surface(w, h, c1, c2, direction="diagonal", angle_deg=135):
    """Fast, banding-free 2-color gradient renderer using tiny grid + C-level resampling."""
    w = max(1, int(w))
    h = max(1, int(h))
    d = str(direction or "diagonal").strip().lower()
    r1, g1, b1 = c1
    r2, g2, b2 = c2

    if d == "vertical":
        buf = bytearray(h * 3)
        denom = max(1, h - 1)
        for y in range(h):
            t = y / denom
            idx = y * 3
            buf[idx] = int(r1 + (r2 - r1) * t + 0.5)
            buf[idx + 1] = int(g1 + (g2 - g1) * t + 0.5)
            buf[idx + 2] = int(b1 + (b2 - b1) * t + 0.5)
        strip = Image.frombytes("RGB", (1, h), bytes(buf))
        return strip.resize((w, h), Image.Resampling.NEAREST)

    if d == "horizontal":
        buf = bytearray(w * 3)
        denom = max(1, w - 1)
        for x in range(w):
            t = x / denom
            idx = x * 3
            buf[idx] = int(r1 + (r2 - r1) * t + 0.5)
            buf[idx + 1] = int(g1 + (g2 - g1) * t + 0.5)
            buf[idx + 2] = int(b1 + (b2 - b1) * t + 0.5)
        strip = Image.frombytes("RGB", (w, 1), bytes(buf))
        return strip.resize((w, h), Image.Resampling.NEAREST)

    if d == "radial":
        gw, gh = min(192, w), min(108, h)
        buf = bytearray(gw * gh * 3)
        cx, cy = (gw - 1) / 2.0, (gh - 1) / 2.0
        max_dist = math.hypot(cx, cy) or 1.0
        pos = 0
        for y in range(gh):
            dy = y - cy
            for x in range(gw):
                t = min(1.0, math.hypot(x - cx, dy) / max_dist)
                buf[pos] = int(r1 + (r2 - r1) * t + 0.5)
                buf[pos + 1] = int(g1 + (g2 - g1) * t + 0.5)
                buf[pos + 2] = int(b1 + (b2 - b1) * t + 0.5)
                pos += 3
        small = Image.frombytes("RGB", (gw, gh), bytes(buf))
        return small.resize((w, h), Image.Resampling.BICUBIC)

    # Linear angled gradient (diagonal presets or custom angle)
    angle_map = {
        "diagonal": 135.0,
        "diagonal_tl_br": 135.0,
        "diagonal_bl_tr": 45.0,
        "diagonal_tr_bl": 225.0,
    }
    deg = angle_map.get(d, float(angle_deg if angle_deg is not None else 135.0))
    rad = math.radians(deg)
    # CSS-like angle: 0deg=bottom->top, 90deg=left->right, 135deg=top-left->bottom-right
    vx = math.sin(rad)
    vy = -math.cos(rad)

    gw, gh = min(160, w), min(90, h)
    # Project corners onto direction vector to normalize t cleanly into [0, 1]
    corners = [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)]
    projs = [x * vx + y * vy for x, y in corners]
    p_min, p_max = min(projs), max(projs)
    p_span = (p_max - p_min) or 1.0

    buf = bytearray(gw * gh * 3)
    inv_x = 1.0 / max(1, gw - 1)
    inv_y = 1.0 / max(1, gh - 1)
    pos = 0
    for y in range(gh):
        ny = y * inv_y
        y_term = ny * vy - p_min
        for x in range(gw):
            t = ((x * inv_x) * vx + y_term) / p_span
            if t < 0.0:
                t = 0.0
            elif t > 1.0:
                t = 1.0
            buf[pos] = int(r1 + (r2 - r1) * t + 0.5)
            buf[pos + 1] = int(g1 + (g2 - g1) * t + 0.5)
            buf[pos + 2] = int(b1 + (b2 - b1) * t + 0.5)
            pos += 3
    small = Image.frombytes("RGB", (gw, gh), bytes(buf))
    return small.resize((w, h), Image.Resampling.BILINEAR)


def _render_single_monitor_wallpaper(w, h, cfg, loaded_img=None):
    """Renders wallpaper RGB image for one monitor area of size (w, h)."""
    w = max(1, int(w))
    h = max(1, int(h))
    mode = str(cfg.get("mode", "gradient") or "gradient").strip().lower()
    c1 = _hex_to_rgb(cfg.get("color1", "#0f172a"), (15, 23, 42))
    c2 = _hex_to_rgb(cfg.get("color2", "#1e3a5f"), (30, 58, 95))
    fit = str(cfg.get("fit", "cover") or "cover").strip().lower()

    if mode == "image" and loaded_img is not None:
        if fit == "stretch":
            surf = loaded_img.resize((w, h), Image.Resampling.LANCZOS)
        elif fit == "contain":
            surf = Image.new("RGB", (w, h), c1)
            fitted = ImageOps.contain(loaded_img, (w, h), method=Image.Resampling.LANCZOS)
            surf.paste(fitted, ((w - fitted.width) // 2, (h - fitted.height) // 2))
        elif fit == "center":
            surf = Image.new("RGB", (w, h), c1)
            ox = (w - loaded_img.width) // 2
            oy = (h - loaded_img.height) // 2
            surf.paste(loaded_img, (ox, oy))
        else:
            surf = ImageOps.fit(loaded_img, (w, h), method=Image.Resampling.LANCZOS)
    elif mode == "solid":
        surf = Image.new("RGB", (w, h), c1)
    else:
        surf = _render_gradient_surface(
            w, h, c1, c2,
            direction=cfg.get("gradient_direction", "diagonal"),
            angle_deg=cfg.get("gradient_angle", 135),
        )

    try:
        blur_r = max(0.0, min(24.0, float(cfg.get("blur_radius", 0.0) or 0.0)))
    except Exception:
        blur_r = 0.0
    if blur_r >= 0.5:
        half_w = max(1, w // 2)
        half_h = max(1, h // 2)
        small = surf.resize((half_w, half_h), Image.Resampling.BILINEAR)
        small = small.filter(ImageFilter.GaussianBlur(radius=blur_r * 0.5))
        surf = small.resize((w, h), Image.Resampling.BILINEAR)

    try:
        dim = max(0.0, min(0.85, float(cfg.get("dim_opacity", 0.0) or 0.0)))
    except Exception:
        dim = 0.0
    if dim >= 0.01:
        black = Image.new("RGB", (w, h), (0, 0, 0))
        surf = Image.blend(surf, black, dim)

    return surf


def render_wallpaper_canvas(target_rect, monitor_rects, cfg):
    """
    Renders the full desktop wallpaper RGB image covering target_rect=(vx, vy, vw, vh),
    proportionally fitted per monitor so single-monitor and multi-monitor layouts stay crisp.
    """
    vx, vy, vw, vh = target_rect
    vw, vh = max(1, int(vw)), max(1, int(vh))
    c1 = _hex_to_rgb(cfg.get("color1", "#0f172a"), (15, 23, 42))

    mode = str(cfg.get("mode", "gradient") or "gradient").strip().lower()
    img_path = str(cfg.get("image_path", "") or "").strip()
    loaded_img = None
    if mode == "image" and img_path and os.path.isfile(img_path):
        try:
            with Image.open(img_path) as raw:
                raw.load()
                oriented = ImageOps.exif_transpose(raw) if raw.getexif().get(274, 1) != 1 else raw
                loaded_img = oriented if oriented.mode == "RGB" else oriented.convert("RGB")
            del raw, oriented
        except Exception as exc:
            print(f"[WallpaperLayer] No se pudo abrir imagen '{img_path}': {exc}")
            loaded_img = None

    try:
        if len(monitor_rects) == 1:
            m = monitor_rects[0]
            if m[0] == vx and m[1] == vy and (m[2] - m[0]) == vw and (m[3] - m[1]) == vh:
                return _render_single_monitor_wallpaper(vw, vh, cfg, loaded_img=loaded_img)

        canvas = Image.new("RGB", (vw, vh), c1)
        for m_left, m_top, m_right, m_bottom in monitor_rects:
            mw = max(1, m_right - m_left)
            mh = max(1, m_bottom - m_top)
            tile = _render_single_monitor_wallpaper(mw, mh, cfg, loaded_img=loaded_img)
            canvas.paste(tile, (m_left - vx, m_top - vy))
            tile.close()
        return canvas
    finally:
        if loaded_img is not None:
            try:
                loaded_img.close()
            except Exception:
                pass


def compute_optimal_render_geometry(target_rect, monitor_rects, cfg):
    """
    Computes an optimal SwapChain texture geometry for DXGI_SCALING_STRETCH so solid,
    gradient, and heavily blurred wallpapers use tiny GPU/commit buffers with identical visuals,
    while sharp local images stay at native monitor resolution.
    """
    vx, vy, vw, vh = target_rect
    vw = max(1, int(vw))
    vh = max(1, int(vh))
    mode = str(cfg.get("mode", "gradient") or "gradient").strip().lower()
    img_path = str(cfg.get("image_path", "") or "").strip()
    effective_mode = mode
    if mode == "image" and not (img_path and os.path.isfile(img_path)):
        effective_mode = "gradient"
    try:
        blur_r = max(0.0, min(24.0, float(cfg.get("blur_radius", 0.0) or 0.0)))
    except Exception:
        blur_r = 0.0

    if effective_mode == "solid":
        return (0, 0, 16, 16), [(0, 0, 16, 16)], dict(cfg)

    if effective_mode == "gradient":
        cap = 480.0 if len(monitor_rects) <= 1 else 640.0
        scale = min(1.0, cap / float(max(vw, vh)))
    else:
        scale = 0.5 if blur_r >= 8.0 else 1.0

    if scale >= 0.999:
        return target_rect, list(monitor_rects), dict(cfg)

    rw = max(16, int(round(vw * scale)))
    rh = max(16, int(round(vh * scale)))
    r_cfg = dict(cfg)
    if blur_r > 0.0:
        r_cfg["blur_radius"] = blur_r * scale

    if len(monitor_rects) == 1 and monitor_rects[0] == (vx, vy, vx + vw, vy + vh):
        r_mons = [(0, 0, rw, rh)]
    else:
        r_mons = []
        for ml, mt, mr, mb in monitor_rects:
            sx1 = max(0, min(rw - 1, int(round((ml - vx) * scale))))
            sy1 = max(0, min(rh - 1, int(round((mt - vy) * scale))))
            sx2 = max(sx1 + 1, min(rw, int(round((mr - vx) * scale))))
            sy2 = max(sy1 + 1, min(rh, int(round((mb - vy) * scale))))
            r_mons.append((sx1, sy1, sx2, sy2))
    return (0, 0, rw, rh), r_mons, r_cfg


def _wndproc(hwnd, msg, wparam, lparam):
    inst = _instances_by_hwnd.get(int(hwnd))
    if msg == WM_ERASEBKGND:
        return 1
    if msg == WM_NCHITTEST:
        return HTTRANSPARENT
    if msg == WM_MOUSEACTIVATE:
        return MA_NOACTIVATE
    if msg == WM_PAINT:
        ps = PAINTSTRUCT()
        hdc = user32.BeginPaint(hwnd, ctypes.byref(ps))
        try:
            if inst is not None and inst._hdc_mem and inst._hbm:
                bm_w, bm_h = inst._bm_size
                x1 = max(0, int(ps.rcPaint.left))
                y1 = max(0, int(ps.rcPaint.top))
                x2 = min(bm_w, int(ps.rcPaint.right))
                y2 = min(bm_h, int(ps.rcPaint.bottom))
                pw = x2 - x1
                ph = y2 - y1
                if pw > 0 and ph > 0:
                    gdi32.BitBlt(hdc, x1, y1, pw, ph, inst._hdc_mem, x1, y1, SRCCOPY)
        finally:
            user32.EndPaint(hwnd, ctypes.byref(ps))
        return 0
    if msg == WM_DISPLAYCHANGE:
        if inst is not None:
            inst._display_dirty = True
        return 0
    if msg == WM_DESTROY:
        _instances_by_hwnd.pop(int(hwnd), None)
        return 0
    return user32.DefWindowProcW(hwnd, msg, wparam, lparam)


def _ensure_window_class():
    global _class_registered, _wndproc_ref
    if _class_registered:
        return True
    _wndproc_ref = WNDPROC(_wndproc)
    hinst = kernel32.GetModuleHandleW(None)
    wc = WNDCLASSEXW()
    wc.cbSize = ctypes.sizeof(WNDCLASSEXW)
    wc.style = 0
    wc.lpfnWndProc = _wndproc_ref
    wc.cbClsExtra = 0
    wc.cbWndExtra = 0
    wc.hInstance = hinst
    wc.hIcon = None
    wc.hCursor = None
    wc.hbrBackground = None
    wc.lpszMenuName = None
    wc.lpszClassName = _CLASS_NAME
    wc.hIconSm = None
    atom = user32.RegisterClassExW(ctypes.byref(wc))
    if atom or kernel32.GetLastError() == 1410:  # ERROR_CLASS_ALREADY_EXISTS
        _class_registered = True
        return True
    return False


def _com_release(ptr):
    if ptr and getattr(ptr, "value", None):
        try:
            vt = ctypes.cast(ctypes.cast(ptr, ctypes.POINTER(ctypes.c_void_p))[0], ctypes.POINTER(ctypes.c_void_p))
            release_fn = ctypes.WINFUNCTYPE(wintypes.ULONG, ctypes.c_void_p)(vt[2])
            release_fn(ptr)
        except Exception:
            pass


def _copy_opaque_bgra(image, destination):
    """Convert strips into the destination buffer, keeping alpha opaque for DWM."""
    width, height = image.size
    rows = max(1, 32768 // width)
    for top in range(0, height, rows):
        bottom = min(height, top + rows)
        block = image if height <= rows else image.crop((0, top, width, bottom))
        data = block.convert("RGBA").tobytes("raw", "BGRA")
        ctypes.memmove(destination + top * width * 4, data, len(data))


class _DxgiSwapChainPresenter:
    """
    Lightweight D3D11 + DXGI Flip-Model SwapChain presenter for a WS_CHILD layered window.
    Required on Windows 11 24H2/25H2 where Progman uses WS_EX_NOREDIRECTIONBITMAP and DWM
    does not composite GDI child surfaces or GDI UpdateLayeredWindow sprites.
    Once Present(0, 0) latches the frame in DWM, CPU/GPU usage stays at 0%.
    """

    def __init__(self):
        self._dev = None
        self._ctx = None
        self._fac2 = None
        self._sc = None
        self._hwnd = 0
        self._size = (0, 0)

    def _ensure_device(self):
        if self._dev and self._ctx and self._fac2:
            return True
        self.release()
        dev = ctypes.c_void_p()
        ctx = ctypes.c_void_p()
        fl = wintypes.UINT()
        hr = d3d11.D3D11CreateDevice(
            None, D3D_DRIVER_TYPE_HARDWARE, None, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None, 0, D3D11_SDK_VERSION,
            ctypes.byref(dev), ctypes.byref(fl), ctypes.byref(ctx),
        )
        if hr < 0:
            hr = d3d11.D3D11CreateDevice(
                None, D3D_DRIVER_TYPE_WARP, None, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None, 0, D3D11_SDK_VERSION,
                ctypes.byref(dev), ctypes.byref(fl), ctypes.byref(ctx),
            )
        if hr < 0 or not dev.value or not ctx.value:
            _com_release(ctx)
            _com_release(dev)
            return False

        fac2 = ctypes.c_void_p()
        hr_fac = dxgi.CreateDXGIFactory1(ctypes.byref(IID_IDXGIFactory2), ctypes.byref(fac2))
        if hr_fac < 0 or not fac2.value:
            _com_release(fac2)
            _com_release(ctx)
            _com_release(dev)
            return False

        self._dev = dev
        self._ctx = ctx
        self._fac2 = fac2
        return True

    def ensure_swapchain(self, hwnd, w, h):
        w = max(1, int(w))
        h = max(1, int(h))
        hwnd = int(hwnd)
        if not hwnd or not self._ensure_device():
            return False

        if not self._sc or self._hwnd != hwnd:
            if self._sc:
                _com_release(self._sc)
                self._sc = None
            vt_fac = ctypes.cast(ctypes.cast(self._fac2, ctypes.POINTER(ctypes.c_void_p))[0], ctypes.POINTER(ctypes.c_void_p))
            create_sc = ctypes.WINFUNCTYPE(
                ctypes.c_long, ctypes.c_void_p, ctypes.c_void_p, wintypes.HWND,
                ctypes.POINTER(DXGI_SWAP_CHAIN_DESC1), ctypes.c_void_p, ctypes.c_void_p,
                ctypes.POINTER(ctypes.c_void_p),
            )(vt_fac[15])
            make_assoc = ctypes.WINFUNCTYPE(
                ctypes.c_long, ctypes.c_void_p, wintypes.HWND, wintypes.UINT
            )(vt_fac[8])

            desc = DXGI_SWAP_CHAIN_DESC1(
                w, h, DXGI_FORMAT_B8G8R8A8_UNORM, 0, 1, 0,
                DXGI_USAGE_RENDER_TARGET_OUTPUT, 2,
                DXGI_SCALING_STRETCH, DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                DXGI_ALPHA_MODE_IGNORE, 0,
            )
            sc = ctypes.c_void_p()
            hr = create_sc(self._fac2, self._dev, hwnd, ctypes.byref(desc), None, None, ctypes.byref(sc))
            if hr < 0 or not sc.value:
                _com_release(sc)
                return False
            make_assoc(self._fac2, hwnd, DXGI_MWA_NO_ALT_ENTER)
            self._sc = sc
            self._hwnd = hwnd
            self._size = (w, h)
            return True

        if self._size != (w, h):
            vt_sc = ctypes.cast(ctypes.cast(self._sc, ctypes.POINTER(ctypes.c_void_p))[0], ctypes.POINTER(ctypes.c_void_p))
            resize_buf = ctypes.WINFUNCTYPE(
                ctypes.c_long, ctypes.c_void_p, wintypes.UINT, wintypes.UINT, wintypes.UINT, wintypes.UINT, wintypes.UINT
            )(vt_sc[13])
            hr = resize_buf(self._sc, 2, w, h, DXGI_FORMAT_B8G8R8A8_UNORM, 0)
            if hr < 0:
                self.release()
                return self.ensure_swapchain(hwnd, w, h)
            self._size = (w, h)
        return True

    def present_pil_rgb(self, hwnd, pil_rgb):
        w, h = pil_rgb.size
        if w <= 0 or h <= 0:
            return False, -1
        if not self.ensure_swapchain(hwnd, w, h):
            return False, -1

        vt_sc = ctypes.cast(ctypes.cast(self._sc, ctypes.POINTER(ctypes.c_void_p))[0], ctypes.POINTER(ctypes.c_void_p))
        get_buffer = ctypes.WINFUNCTYPE(
            ctypes.c_long, ctypes.c_void_p, wintypes.UINT, ctypes.POINTER(GUID), ctypes.POINTER(ctypes.c_void_p)
        )(vt_sc[9])
        present = ctypes.WINFUNCTYPE(
            ctypes.c_long, ctypes.c_void_p, wintypes.UINT, wintypes.UINT
        )(vt_sc[8])

        bb = ctypes.c_void_p()
        hr_buf = get_buffer(self._sc, 0, ctypes.byref(IID_ID3D11Texture2D), ctypes.byref(bb))
        if hr_buf < 0 or not bb.value:
            _com_release(bb)
            return False, int(hr_buf)

        try:
            vt_ctx = ctypes.cast(ctypes.cast(self._ctx, ctypes.POINTER(ctypes.c_void_p))[0], ctypes.POINTER(ctypes.c_void_p))
            update_subresource = ctypes.WINFUNCTYPE(
                None, ctypes.c_void_p, ctypes.c_void_p, wintypes.UINT, ctypes.c_void_p,
                ctypes.c_void_p, wintypes.UINT, wintypes.UINT,
            )(vt_ctx[48])
            pixels = ctypes.create_string_buffer(w * h * 4)
            _copy_opaque_bgra(pil_rgb, ctypes.addressof(pixels))
            update_subresource(self._ctx, bb, 0, None, pixels, w * 4, 0)
            del pixels
        finally:
            _com_release(bb)

        hr_pres = present(self._sc, 0, 0)
        return (hr_pres >= 0), int(hr_pres)

    def trim(self):
        """Releases temporary D3D11/DXGI staging and driver buffers when idle."""
        if not self._dev or not getattr(self._dev, "value", None):
            return False
        try:
            vt_dev = ctypes.cast(ctypes.cast(self._dev, ctypes.POINTER(ctypes.c_void_p))[0], ctypes.POINTER(ctypes.c_void_p))
            qi = ctypes.WINFUNCTYPE(
                ctypes.c_long, ctypes.c_void_p, ctypes.POINTER(GUID), ctypes.POINTER(ctypes.c_void_p)
            )(vt_dev[0])
            dev3 = ctypes.c_void_p()
            hr = qi(self._dev, ctypes.byref(IID_IDXGIDevice3), ctypes.byref(dev3))
            if hr == 0 and dev3.value:
                try:
                    vt_dev3 = ctypes.cast(ctypes.cast(dev3, ctypes.POINTER(ctypes.c_void_p))[0], ctypes.POINTER(ctypes.c_void_p))
                    trim_fn = ctypes.WINFUNCTYPE(None, ctypes.c_void_p)(vt_dev3[17])
                    trim_fn(dev3)
                    return True
                finally:
                    _com_release(dev3)
        except Exception:
            pass
        return False

    def release(self):
        if self._sc:
            _com_release(self._sc)
        if self._ctx:
            _com_release(self._ctx)
        if self._fac2:
            _com_release(self._fac2)
        if self._dev:
            _com_release(self._dev)
        self._sc = None
        self._ctx = None
        self._fac2 = None
        self._dev = None
        self._hwnd = 0
        self._size = (0, 0)


class DesktopWallpaperWidget:
    """
    Ultra-lightweight native Win32 desktop background layer positioned strictly BELOW
    Windows desktop icons (SHELLDLL_DefView) and all Alioth Dockbar widgets.
    Zero polling loops, event-driven WM_PAINT from a single cached GDI HBITMAP,
    and full click/drag/context-menu passthrough to the native desktop.
    """
    is_desktop_background = True

    def __init__(self, root, config_mgr, on_open_settings=None):
        self.root = root
        self.config_mgr = config_mgr
        self.widget_id = "desktop_wallpaper"
        self.on_open_settings = on_open_settings

        # Compatibility attributes inspected by DesktopWidgetManager
        self.window = None
        self.top_hwnd = None
        self.is_dragging = False
        self.is_resizing = False
        self._active_modal = None
        self._hiding = False
        self._last_z_state = None

        self._hwnd = 0
        self._host = None
        self._dxgi = _DxgiSwapChainPresenter()
        self._has_presented = False
        self._hdc_mem = 0
        self._hbm = 0
        self._old_bm = 0
        self._bm_size = (0, 0)
        self._bits_ptr = 0
        self._rel_pos = (0, 0)
        self._last_render_sig = None
        self._last_opacity = None
        self._last_geom = None
        self._display_dirty = False
        self._last_health_check = 0.0
        self._needs_dxgi_trim = False
        self._last_present_ts = 0.0

    def get_cfg(self, key, default=None):
        return self.config_mgr.get_widget(self.widget_id, key, default)

    def set_cfg(self, key, value):
        self.config_mgr.set_widget(self.widget_id, key, value)

    def is_enabled(self):
        return bool(self.get_cfg("enabled", False))

    def is_active(self):
        return bool(self._hwnd and user32.IsWindow(self._hwnd))

    def _current_cfg_dict(self):
        raw = self.config_mgr.data.get("widgets", {}).get(self.widget_id, {})
        return dict(raw) if isinstance(raw, dict) else {}

    def _release_bitmap(self):
        if self._hdc_mem:
            try:
                if self._old_bm:
                    gdi32.SelectObject(self._hdc_mem, self._old_bm)
                if self._hbm:
                    gdi32.DeleteObject(self._hbm)
                gdi32.DeleteDC(self._hdc_mem)
            except Exception:
                pass
        self._hdc_mem = 0
        self._hbm = 0
        self._old_bm = 0
        self._bm_size = (0, 0)
        self._bits_ptr = 0

    def _upload_rgb_to_dib(self, pil_rgb):
        w, h = pil_rgb.size
        if w <= 0 or h <= 0:
            return False
        hdc_screen = user32.GetDC(0)
        if not hdc_screen:
            return False
        try:
            self._release_bitmap()
            hdc_mem = gdi32.CreateCompatibleDC(hdc_screen)
            if not hdc_mem:
                return False
            bmi = BITMAPINFOHEADER(
                ctypes.sizeof(BITMAPINFOHEADER),
                w, -h, 1, 32, 0, 0, 0, 0, 0, 0,
            )
            bits = ctypes.c_void_p()
            hbm = gdi32.CreateDIBSection(
                hdc_mem, ctypes.byref(bmi), DIB_RGB_COLORS, ctypes.byref(bits), None, 0
            )
            if not hbm or not bits.value:
                if hbm:
                    gdi32.DeleteObject(hbm)
                gdi32.DeleteDC(hdc_mem)
                return False
            self._hdc_mem = hdc_mem
            self._hbm = hbm
            self._old_bm = gdi32.SelectObject(hdc_mem, hbm)
            try:
                _copy_opaque_bgra(pil_rgb, bits.value)
            except Exception:
                self._release_bitmap()
                raise
            self._bm_size = (w, h)
            self._bits_ptr = bits.value
            return True
        finally:
            user32.ReleaseDC(0, hdc_screen)

    @staticmethod
    def _describe_children(parent):
        out = []
        cur = user32.GetWindow(parent, GW_CHILD)
        cbuf = ctypes.create_unicode_buffer(64)
        steps = 0
        while cur and steps < 20:
            steps += 1
            user32.GetClassNameW(cur, cbuf, 64)
            vis = int(bool(user32.IsWindowVisible(cur)))
            ex = int(user32.GetWindowLongW(cur, GWL_EXSTYLE)) & 0xFFFFFFFF
            out.append(f"{cbuf.value}({hex(int(cur))},vis={vis},ex={hex(ex)})")
            cur = user32.GetWindow(cur, GW_HWNDNEXT)
        return out

    @staticmethod
    def _opacity_to_alpha(opacity):
        try:
            op = max(0.05, min(1.0, float(1.0 if opacity is None else opacity)))
        except Exception:
            op = 1.0
        return op, max(13, min(255, int(round(op * 255.0))))

    def _apply_opacity(self, opacity=1.0):
        op, alpha_byte = self._opacity_to_alpha(opacity)
        if self._hwnd and user32.IsWindow(self._hwnd):
            cur_ex = user32.GetWindowLongW(self._hwnd, GWL_EXSTYLE)
            want_ex = cur_ex | WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE
            if want_ex != cur_ex:
                user32.SetWindowLongW(self._hwnd, GWL_EXSTYLE, want_ex)
            user32.SetLayeredWindowAttributes(self._hwnd, 0, alpha_byte, LWA_ALPHA)
        self._last_opacity = round(op, 3)
        return alpha_byte

    def _create_native_window(self, parent_hwnd, rel_x, rel_y, w, h, alpha_byte=255):
        if not _ensure_window_class():
            return 0
        if not parent_hwnd or not user32.IsWindow(int(parent_hwnd)):
            return 0
        hinst = kernel32.GetModuleHandleW(None)
        ex_style = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE
        style = WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS
        hwnd = user32.CreateWindowExW(
            ex_style,
            _CLASS_NAME,
            "AliothDesktopWallpaper",
            style,
            int(rel_x), int(rel_y), max(1, int(w)), max(1, int(h)),
            int(parent_hwnd), None, hinst, None,
        )
        if not hwnd:
            return 0
        _instances_by_hwnd[int(hwnd)] = self
        user32.SetLayeredWindowAttributes(hwnd, 0, max(13, min(255, int(alpha_byte))), LWA_ALPHA)
        return int(hwnd)

    def _destroy_hwnd_only(self):
        self._dxgi.release()
        self._release_bitmap()
        self._has_presented = False
        hwnd = self._hwnd
        self._hwnd = 0
        self.top_hwnd = None
        if hwnd:
            _instances_by_hwnd.pop(int(hwnd), None)
            if user32.IsWindow(hwnd):
                try:
                    user32.ShowWindow(hwnd, 0)  # SW_HIDE
                    user32.DestroyWindow(hwnd)
                except Exception:
                    pass

    def _present_layered_surface(self, opacity=1.0, log_once=False):
        if not self._hwnd or not self._hdc_mem or not self._hbm:
            return False
        w, h = self._bm_size
        if w <= 0 or h <= 0:
            return False
        try:
            op = max(0.05, min(1.0, float(1.0 if opacity is None else opacity)))
        except Exception:
            op = 1.0
        alpha_byte = max(13, min(255, int(round(op * 255.0))))
        rel_x, rel_y = self._rel_pos
        hdc_screen = user32.GetDC(0)
        if not hdc_screen:
            return False
        try:
            pt_dst = wintypes.POINT(int(rel_x), int(rel_y))
            sz = wintypes.SIZE(int(w), int(h))
            pt_src = wintypes.POINT(0, 0)
            bf = BLENDFUNCTION(AC_SRC_OVER, 0, alpha_byte, AC_SRC_ALPHA)
            ok = bool(user32.UpdateLayeredWindow(
                self._hwnd, hdc_screen,
                ctypes.byref(pt_dst), ctypes.byref(sz),
                self._hdc_mem, ctypes.byref(pt_src),
                0, ctypes.byref(bf), ULW_ALPHA,
            ))
            err = 0 if ok else ctypes.get_last_error()
            if not ok:
                cur_ex = user32.GetWindowLongW(self._hwnd, GWL_EXSTYLE)
                user32.SetWindowLongW(self._hwnd, GWL_EXSTYLE, cur_ex & ~WS_EX_LAYERED)
                user32.SetWindowLongW(self._hwnd, GWL_EXSTYLE, cur_ex | WS_EX_LAYERED)
                ok = bool(user32.UpdateLayeredWindow(
                    self._hwnd, hdc_screen,
                    ctypes.byref(pt_dst), ctypes.byref(sz),
                    self._hdc_mem, ctypes.byref(pt_src),
                    0, ctypes.byref(bf), ULW_ALPHA,
                ))
                err = 0 if ok else ctypes.get_last_error()
            if not ok:
                user32.SetLayeredWindowAttributes(self._hwnd, 0, alpha_byte, LWA_ALPHA)
                user32.InvalidateRect(self._hwnd, None, False)
                user32.UpdateWindow(self._hwnd)
            self._last_opacity = round(op, 3)
            if log_once:
                print(
                    f"[WallpaperLayer] Present ULW ok={ok} err={err} alpha={alpha_byte} "
                    f"size={w}x{h} rel=({rel_x},{rel_y})"
                )
            return ok
        finally:
            user32.ReleaseDC(0, hdc_screen)

    def _attach_to_host(self, host, target_rect, opacity=1.0):
        if not self._hwnd or not user32.IsWindow(self._hwnd) or not host:
            return False
        parent = int(host["parent"])
        if not parent or not user32.IsWindow(parent):
            return False

        p_rect = wintypes.RECT()
        if user32.GetWindowRect(parent, ctypes.byref(p_rect)):
            parent_left, parent_top = int(p_rect.left), int(p_rect.top)
        else:
            parent_left, parent_top = 0, 0

        vx, vy, vw, vh = target_rect
        rel_x = int(vx - parent_left)
        rel_y = int(vy - parent_top)
        self._rel_pos = (rel_x, rel_y)

        if int(user32.GetParent(self._hwnd) or 0) != parent:
            user32.SetParent(self._hwnd, parent)

        self._apply_opacity(opacity)

        insert_after = int(host.get("insert_after") or 0)
        flags = SWP_NOACTIVATE | SWP_SHOWWINDOW
        if insert_after and user32.IsWindow(insert_after):
            user32.SetWindowPos(self._hwnd, insert_after, rel_x, rel_y, int(vw), int(vh), flags)
        else:
            user32.SetWindowPos(self._hwnd, 0, rel_x, rel_y, int(vw), int(vh), flags | SWP_NOZORDER)

        # Ensure Progman's child WorkerW (if present on Win11 24H2+) remains behind our layer
        child_ww = int(host.get("workerw") or 0)
        if host.get("mode") == "win11_raised" and child_ww and user32.IsWindow(child_ww):
            if int(user32.GetParent(child_ww) or 0) == parent:
                user32.SetWindowPos(
                    child_ww, self._hwnd, 0, 0, 0, 0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                )

        user32.ShowWindow(self._hwnd, 8)  # SW_SHOWNA
        self._host = dict(host)
        self.top_hwnd = self._hwnd
        actual_parent = int(user32.GetParent(self._hwnd) or 0)
        children = self._describe_children(actual_parent) if actual_parent else []
        print(
            f"[WallpaperLayer] Attached mode={host.get('mode')} hwnd={hex(self._hwnd)} "
            f"parent={hex(actual_parent)} defview={hex(int(host.get('defview') or 0))} "
            f"workerw={hex(child_ww)} rel=({rel_x},{rel_y},{vw}x{vh}) children={children}"
        )
        return True

    def _compute_render_sig(self, cfg, target_rect, monitor_rects):
        img_path = str(cfg.get("image_path", "") or "").strip()
        mtime = 0.0
        if img_path and os.path.isfile(img_path):
            try:
                mtime = os.path.getmtime(img_path)
            except OSError:
                mtime = 0.0
        return (
            str(cfg.get("mode", "gradient") or "gradient").strip().lower(),
            img_path,
            mtime,
            str(cfg.get("fit", "cover") or "cover").strip().lower(),
            str(cfg.get("color1", "#0f172a") or "#0f172a").strip().lower(),
            str(cfg.get("color2", "#1e3a5f") or "#1e3a5f").strip().lower(),
            str(cfg.get("gradient_direction", "diagonal") or "diagonal").strip().lower(),
            round(float(cfg.get("gradient_angle", 135) or 135), 1),
            round(float(cfg.get("blur_radius", 0.0) or 0.0), 2),
            round(float(cfg.get("dim_opacity", 0.0) or 0.0), 3),
            str(cfg.get("monitor_mode", "all") or "all").strip().lower(),
            tuple(target_rect),
            tuple(monitor_rects),
        )

    def _ensure_child_window_for_host(self, host, target_rect, opacity=1.0):
        parent = int(host["parent"])
        p_rect = wintypes.RECT()
        if user32.GetWindowRect(parent, ctypes.byref(p_rect)):
            parent_left, parent_top = int(p_rect.left), int(p_rect.top)
        else:
            parent_left, parent_top = 0, 0
        vx, vy, vw, vh = target_rect
        rel_x = int(vx - parent_left)
        rel_y = int(vy - parent_top)

        if self._hwnd and user32.IsWindow(self._hwnd):
            cur_parent = int(user32.GetParent(self._hwnd) or 0)
            if cur_parent != parent:
                self._destroy_hwnd_only()

        if not self._hwnd or not user32.IsWindow(self._hwnd):
            _, alpha_byte = self._opacity_to_alpha(opacity)
            self._hwnd = self._create_native_window(parent, rel_x, rel_y, vw, vh, alpha_byte=alpha_byte)
            if not self._hwnd:
                return False
        return True

    def show(self):
        if not self.is_enabled():
            return
        self._hiding = False
        cfg = self._current_cfg_dict()
        host = resolve_desktop_host()
        if not host:
            print("[WallpaperLayer] No se encontró Progman/WorkerW del escritorio.")
            return
        target_rect, monitor_rects = compute_target_geometry(cfg.get("monitor_mode", "all"))
        opacity = cfg.get("opacity", 1.0)
        if not self._ensure_child_window_for_host(host, target_rect, opacity=opacity):
            print("[WallpaperLayer] Error al crear ventana nativa del fondo.")
            return
        self._attach_to_host(host, target_rect, opacity=opacity)
        self._last_geom = (target_rect, tuple(monitor_rects))
        self._render(cfg=cfg, target_rect=target_rect, monitor_rects=monitor_rects, force=True)

    def trim_memory(self):
        if self._dxgi:
            self._dxgi.trim()
        self._needs_dxgi_trim = False

    def _render(self, cfg=None, target_rect=None, monitor_rects=None, force=False):
        if not self._hwnd or not user32.IsWindow(self._hwnd):
            return
        if cfg is None:
            cfg = self._current_cfg_dict()
        if target_rect is None or monitor_rects is None:
            target_rect, monitor_rects = compute_target_geometry(cfg.get("monitor_mode", "all"))
        op, alpha_byte = self._opacity_to_alpha(cfg.get("opacity", 1.0))
        sig = self._compute_render_sig(cfg, target_rect, monitor_rects)
        if not force and sig == self._last_render_sig and self._has_presented:
            if round(op, 3) != self._last_opacity:
                self._apply_opacity(op)
            return

        r_target, r_mons, r_cfg = compute_optimal_render_geometry(target_rect, monitor_rects, cfg)
        img = render_wallpaper_canvas(r_target, r_mons, r_cfg)
        try:
            self._apply_opacity(op)
            ok, hr = self._dxgi.present_pil_rgb(self._hwnd, img)
            if ok:
                self._release_bitmap()
                self._has_presented = True
                self._last_render_sig = sig
                self._last_geom = (target_rect, tuple(monitor_rects))
                self._display_dirty = False
                if force:
                    self._dxgi.trim()
                    self._needs_dxgi_trim = False
                    w, h = img.size
                    print(
                        f"[WallpaperLayer] Present DXGI ok=True hr={hex(hr & 0xffffffff)} "
                        f"alpha={alpha_byte} buf={w}x{h} win={target_rect[2]}x{target_rect[3]} rel={self._rel_pos}"
                    )
                else:
                    self._needs_dxgi_trim = True
                    self._last_present_ts = time.monotonic()
            else:
                if r_target != target_rect or r_mons != list(monitor_rects) or r_cfg != cfg:
                    img.close()
                    img = render_wallpaper_canvas(target_rect, monitor_rects, cfg)
                if self._upload_rgb_to_dib(img):
                    self._has_presented = True
                    self._last_render_sig = sig
                    self._last_geom = (target_rect, tuple(monitor_rects))
                    self._display_dirty = False
                    if not self._present_layered_surface(opacity=op, log_once=bool(force)):
                        user32.InvalidateRect(self._hwnd, None, False)
                        user32.UpdateWindow(self._hwnd)
                    print(
                        f"[WallpaperLayer] DXGI fallback (hr={hex(hr & 0xffffffff)}) -> GDI layered"
                    )
        finally:
            try:
                img.close()
            except Exception:
                pass

    def _redraw_now(self):
        if not self.is_enabled():
            self.hide(animate=False)
            return
        if not self._hwnd or not user32.IsWindow(self._hwnd):
            self.show()
            return
        cfg = self._current_cfg_dict()
        target_rect, monitor_rects = compute_target_geometry(cfg.get("monitor_mode", "all"))
        geom = (target_rect, tuple(monitor_rects))
        opacity = cfg.get("opacity", 1.0)
        if geom != self._last_geom or not self._host or not user32.IsWindow(int(self._host.get("parent") or 0)):
            host = resolve_desktop_host()
            if host and self._ensure_child_window_for_host(host, target_rect, opacity=opacity):
                self._attach_to_host(host, target_rect, opacity=opacity)
        self._render(cfg=cfg, target_rect=target_rect, monitor_rects=monitor_rects, force=False)

    def ensure_attached(self):
        """
        Lightweight periodic health check (throttled to every 2.0s) that recovers cleanly
        if Explorer restarts, a second monitor is plugged/unplugged, or display size changes.
        """
        if not self.is_enabled():
            return
        now = time.monotonic()
        if self._needs_dxgi_trim and (now - self._last_present_ts) >= 2.0:
            self.trim_memory()
        if not self._display_dirty and (now - self._last_health_check) < 2.0:
            return
        self._last_health_check = now

        if not self._hwnd or not user32.IsWindow(self._hwnd):
            self.show()
            return

        cfg = self._current_cfg_dict()
        target_rect, monitor_rects = compute_target_geometry(cfg.get("monitor_mode", "all"))
        geom = (target_rect, tuple(monitor_rects))
        cur_parent = int(user32.GetParent(self._hwnd) or 0)
        want_parent = int((self._host or {}).get("parent") or 0)
        defview = int((self._host or {}).get("defview") or 0)

        need_reattach = (
            self._display_dirty
            or geom != self._last_geom
            or not want_parent
            or cur_parent != want_parent
            or not user32.IsWindow(want_parent)
            or (defview and not user32.IsWindow(defview))
        )
        if need_reattach:
            host = resolve_desktop_host()
            if host:
                opacity = cfg.get("opacity", 1.0)
                if self._ensure_child_window_for_host(host, target_rect, opacity=opacity):
                    self._attach_to_host(host, target_rect, opacity=opacity)
                    self._render(cfg=cfg, target_rect=target_rect, monitor_rects=monitor_rects, force=False)

    def hide(self, animate=False):
        self._hiding = True
        hwnd = self._hwnd
        host = self._host
        self._hwnd = 0
        self.top_hwnd = None
        self._host = None
        self._last_render_sig = None
        self._last_opacity = None
        self._last_geom = None
        self._display_dirty = False
        self._has_presented = False
        self._needs_dxgi_trim = False
        self._last_present_ts = 0.0

        # Release DXGI SwapChain & GDI bitmaps BEFORE destroying the HWND
        self._dxgi.release()
        self._release_bitmap()

        if hwnd:
            _instances_by_hwnd.pop(int(hwnd), None)
            if user32.IsWindow(hwnd):
                try:
                    user32.ShowWindow(hwnd, 0)  # SW_HIDE
                    user32.DestroyWindow(hwnd)
                except Exception:
                    pass

        # Repaint desktop shell cleanly so no stale pixels remain on the corporate wallpaper
        if host:
            seen = set()
            for key in ("workerw", "defview", "progman", "parent"):
                h = int(host.get(key) or 0)
                if h and h not in seen and user32.IsWindow(h):
                    seen.add(h)
                    try:
                        user32.RedrawWindow(
                            h, None, None,
                            RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN | RDW_UPDATENOW,
                        )
                    except Exception:
                        pass
