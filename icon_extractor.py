import os
import re
import shutil
import hashlib
import ctypes
from ctypes import wintypes
from PIL import Image, ImageDraw, ImageFont, ImageColor, ImageChops, ImageFilter
from window_utils import alpha_rounded_rect

user32 = ctypes.windll.user32
gdi32 = ctypes.windll.gdi32
shell32 = ctypes.windll.shell32

class ICONINFO(ctypes.Structure):
    _fields_ = [
        ('fIcon', wintypes.BOOL),
        ('xHotspot', wintypes.DWORD),
        ('yHotspot', wintypes.DWORD),
        ('hbmMask', wintypes.HBITMAP),
        ('hbmColor', wintypes.HBITMAP)
    ]

class BITMAPINFOHEADER(ctypes.Structure):
    _fields_ = [
        ('biSize', wintypes.DWORD),
        ('biWidth', wintypes.LONG),
        ('biHeight', wintypes.LONG),
        ('biPlanes', wintypes.WORD),
        ('biBitCount', wintypes.WORD),
        ('biCompression', wintypes.DWORD),
        ('biSizeImage', wintypes.DWORD),
        ('biXPelsPerMeter', wintypes.LONG),
        ('biYPelsPerMeter', wintypes.LONG),
        ('biClrUsed', wintypes.DWORD),
        ('biClrImportant', wintypes.DWORD)
    ]

class SHFILEINFO(ctypes.Structure):
    _fields_ = [
        ('hIcon', wintypes.HICON),
        ('iIcon', ctypes.c_int),
        ('dwAttributes', wintypes.DWORD),
        ('szDisplayName', wintypes.WCHAR * 260),
        ('szTypeName', wintypes.WCHAR * 80)
    ]

ole32 = ctypes.windll.ole32

class BITMAP(ctypes.Structure):
    _fields_ = [
        ('bmType', ctypes.c_long),
        ('bmWidth', ctypes.c_long),
        ('bmHeight', ctypes.c_long),
        ('bmWidthBytes', ctypes.c_long),
        ('bmPlanes', wintypes.WORD),
        ('bmBitsPixel', wintypes.WORD),
        ('bmBits', ctypes.c_void_p),
    ]

class SIZE(ctypes.Structure):
    _fields_ = [('cx', ctypes.c_long), ('cy', ctypes.c_long)]

class GUID(ctypes.Structure):
    _fields_ = [
        ('Data1', wintypes.DWORD),
        ('Data2', wintypes.WORD),
        ('Data3', wintypes.WORD),
        ('Data4', ctypes.c_byte * 8),
    ]

IID_IShellItemImageFactory = GUID(
    0xBCC18B79, 0xBA16, 0x442F,
    (ctypes.c_byte * 8)(0x80, 0xC4, 0x8A, 0x59, 0xC3, 0x0C, 0x46, 0x3B)
)

shell32.SHCreateItemFromParsingName.argtypes = [
    wintypes.LPCWSTR, ctypes.c_void_p, ctypes.POINTER(GUID), ctypes.POINTER(ctypes.c_void_p)
]
shell32.SHCreateItemFromParsingName.restype = ctypes.HRESULT
gdi32.GetObjectW.argtypes = [wintypes.HGDIOBJ, ctypes.c_int, ctypes.c_void_p]
gdi32.GetObjectW.restype = ctypes.c_int

# Setup proper 64-bit ctypes prototypes
gdi32.GetDIBits.argtypes = [
    wintypes.HDC, wintypes.HBITMAP, wintypes.UINT, wintypes.UINT,
    ctypes.c_void_p, ctypes.c_void_p, wintypes.UINT
]
user32.GetDC.restype = wintypes.HDC
user32.ReleaseDC.argtypes = [wintypes.HWND, wintypes.HDC]
gdi32.DeleteObject.argtypes = [wintypes.HGDIOBJ]
user32.DestroyIcon.argtypes = [wintypes.HICON]

from app_paths import app_dir as _app_dir

CACHE_DIR = os.path.join(_app_dir(), "cache", "icons")
os.makedirs(CACHE_DIR, exist_ok=True)

def _hbitmap_to_pil(hbm):
    """Converts a Win32 HBITMAP of any resolution to a PIL RGBA Image using real bitmap dimensions."""
    if not hbm:
        return None
    try:
        bm = BITMAP()
        if not gdi32.GetObjectW(hbm, ctypes.sizeof(BITMAP), ctypes.byref(bm)):
            return None
        w = int(bm.bmWidth)
        h = int(bm.bmHeight)
        if w <= 0 or h <= 0:
            return None

        hdc = user32.GetDC(0)
        bih = BITMAPINFOHEADER()
        bih.biSize = ctypes.sizeof(BITMAPINFOHEADER)
        bih.biWidth = w
        bih.biHeight = -h  # Top-down bitmap
        bih.biPlanes = 1
        bih.biBitCount = 32
        bih.biCompression = 0

        buf = (ctypes.c_byte * (w * h * 4))()
        scanlines = gdi32.GetDIBits(hdc, hbm, 0, h, ctypes.byref(buf), ctypes.byref(bih), 0)
        user32.ReleaseDC(0, hdc)
        if scanlines == 0:
            return None

        img = Image.frombuffer('RGBA', (w, h), buf, 'raw', 'BGRA', 0, 1).copy()
        alpha_extrema = img.getextrema()[3]
        if alpha_extrema[0] == 0 and alpha_extrema[1] == 0:
            img = img.convert('RGB').convert('RGBA')
        return img
    except Exception as e:
        print(f"[IconExtractor] _hbitmap_to_pil error: {e}")
        return None

def hicon_to_pil(hicon, size=128):
    """Converts a Win32 HICON to a PIL RGBA Image without cropping high-DPI bitmaps."""
    if not hicon:
        return None
    try:
        ii = ICONINFO()
        if not user32.GetIconInfo(hicon, ctypes.byref(ii)):
            return None
        img = _hbitmap_to_pil(ii.hbmColor)
        if ii.hbmColor:
            gdi32.DeleteObject(ii.hbmColor)
        if ii.hbmMask:
            gdi32.DeleteObject(ii.hbmMask)
        if img and size and img.size != (size, size):
            img = img.resize((size, size), Image.Resampling.LANCZOS)
        return img
    except Exception as e:
        print(f"[IconExtractor] Error converting HICON to PIL: {e}")
        return None

def extract_shell_image_factory(parsing_name, size=128, *, icon_only=False):
    if not parsing_name:
        return None
    initialized = False
    factory = ctypes.c_void_p()
    bitmap = wintypes.HBITMAP()
    release = None
    try:
        try:
            initialized = ole32.CoInitialize(None) in (0, 1)
        except OSError:
            pass
        hr = shell32.SHCreateItemFromParsingName(str(parsing_name), None, ctypes.byref(IID_IShellItemImageFactory), ctypes.byref(factory))
        if hr != 0 or not factory.value:
            return None
        table = ctypes.cast(factory.value, ctypes.POINTER(ctypes.POINTER(ctypes.c_void_p))).contents
        get_image = ctypes.WINFUNCTYPE(ctypes.HRESULT, ctypes.c_void_p, SIZE, ctypes.c_int, ctypes.POINTER(wintypes.HBITMAP))(table[3])
        release = ctypes.WINFUNCTYPE(wintypes.ULONG, ctypes.c_void_p)(table[2])
        flags = 0x4 if icon_only else 0  # SIIGBF_ICONONLY
        if get_image(factory.value, SIZE(size, size), flags, ctypes.byref(bitmap)) != 0 or not bitmap.value:
            return None
        image = _hbitmap_to_pil(bitmap)
        return image.resize((size, size), Image.Resampling.LANCZOS) if image and image.size != (size, size) else image
    except Exception:
        return None
    finally:
        if bitmap.value:
            gdi32.DeleteObject(bitmap)
        if release:
            release(factory.value)
        if initialized:
            ole32.CoUninitialize()


def extract_hicon_from_file(file_path, icon_index=0, size=128):
    """Extracts HICON of requested size using PrivateExtractIconsW."""
    hicon = wintypes.HICON()
    pId = wintypes.UINT()
    ret = user32.PrivateExtractIconsW(
        file_path, icon_index, size, size,
        ctypes.byref(hicon), ctypes.byref(pId), 1, 0
    )
    if ret > 0 and hicon.value:
        return hicon
    return None

def extract_shell_icon(path, size=128):
    """Extracts crisp shell icon using IShellItemImageFactory first, SHGetFileInfo fallback."""
    img = extract_shell_image_factory(path, size=size)
    if img:
        return img
    sfi = SHFILEINFO()
    res = shell32.SHGetFileInfoW(path, 0, ctypes.byref(sfi), ctypes.sizeof(sfi), 0x000000100 | 0x000000000)
    if res and sfi.hIcon:
        img = hicon_to_pil(sfi.hIcon, size=size)
        user32.DestroyIcon(sfi.hIcon)
        return img
    return None

def create_fallback_icon(name, size=128):
    """Creates an attractive modern macOS-style rounded icon with the first letter."""
    img = Image.new('RGBA', (size, size), (0, 0, 0, 0))
    draw = ImageDraw.Draw(img)

    # Gradient-like background
    h = int(hashlib.md5(name.encode('utf-8')).hexdigest()[:6], 16)
    r = 50 + (h % 150)
    g = 70 + ((h >> 4) % 150)
    b = 90 + ((h >> 8) % 150)

    corner = int(size * 0.22)
    draw.rounded_rectangle([4, 4, size - 4, size - 4], radius=corner, fill=(r, g, b, 240), outline=(255, 255, 255, 70), width=2)

    # Initial letter
    letter = name[0].upper() if name else "?"
    try:
        font = ImageFont.truetype("arial.ttf", int(size * 0.48))
    except Exception:
        font = ImageFont.load_default()

    bbox = draw.textbbox((0, 0), letter, font=font)
    w = bbox[2] - bbox[0]
    h_text = bbox[3] - bbox[1]
    draw.text(((size - w) / 2, (size - h_text) / 2 - 4), letter, fill=(255, 255, 255, 255), font=font)

    return img

def resolve_target_and_icon(path):
    """
    Given any dropped path (file, .lnk, folder, .url, or exe name):
    Returns (name, target, args, icon_cache_path)
    """
    if not os.path.exists(path):
        which_path = shutil.which(path)
        if which_path:
            path = which_path

    path = os.path.normpath(path)
    base_name = os.path.splitext(os.path.basename(path))[0]
    target = path
    args = ""
    icon_source = path
    icon_index = 0

    if path.lower().endswith('.lnk'):
        try:
            import win32com.client
            shell = win32com.client.Dispatch("WScript.Shell")
            shortcut = shell.CreateShortcut(path)
            if shortcut.TargetPath:
                target = shortcut.TargetPath
            if shortcut.Arguments:
                args = shortcut.Arguments
            if shortcut.IconLocation:
                parts = shortcut.IconLocation.split(',')
                if parts[0].strip():
                    icon_source = parts[0].strip()
                    if len(parts) > 1:
                        try:
                            icon_index = int(parts[1])
                        except Exception:
                            icon_index = 0
            else:
                icon_source = target
            if shortcut.Description:
                # Optionally use shortcut description if suitable
                pass
        except Exception as e:
            print(f"[IconExtractor] Error reading .lnk {path}: {e}")

    elif path.lower().endswith('.url'):
        # Internet shortcut file
        try:
            with open(path, 'r', encoding='utf-8', errors='ignore') as f:
                for line in f:
                    if line.startswith('URL='):
                        target = line.strip().split('=', 1)[1]
                    elif line.startswith('IconFile='):
                        icon_source = line.strip().split('=', 1)[1]
                    elif line.startswith('IconIndex='):
                        try:
                            icon_index = int(line.strip().split('=', 1)[1])
                        except Exception:
                            pass
        except Exception as e:
            print(f"[IconExtractor] Error reading .url {path}: {e}")

    # Extract icon and cache it (v2 cache avoids legacy 32px cropped icons)
    key = f"v2:{icon_source}:{icon_index}:{base_name}"
    cache_filename = f"v2_{hashlib.md5(key.encode('utf-8')).hexdigest()}.png"
    cached_path = os.path.join(CACHE_DIR, cache_filename)

    if not os.path.exists(cached_path):
        img = None
        if icon_source.startswith("shell:"):
            img = extract_shell_image_factory(icon_source, size=128)
        elif icon_source.lower().endswith(('.png', '.jpg', '.jpeg', '.bmp', '.ico')):
            try:
                img = Image.open(icon_source).convert('RGBA')
                img = img.resize((128, 128), Image.Resampling.LANCZOS)
            except Exception:
                pass

        # Try PrivateExtractIconsW for executables/DLLs
        if img is None and os.path.exists(icon_source) and icon_source.lower().endswith(('.exe', '.dll', '.ico')):
            hicon = extract_hicon_from_file(icon_source, icon_index=icon_index, size=128)
            if hicon:
                img = hicon_to_pil(hicon, size=128)
                user32.DestroyIcon(hicon)

        # High-res IShellItemImageFactory for files (.xlsm, .pdf, .docx), folders & shortcuts
        if img is None and os.path.exists(path):
            img = extract_shell_icon(path, size=128)

        # Fallback to custom letter badge
        if img is None:
            img = create_fallback_icon(base_name, size=128)

        try:
            img.save(cached_path, format="PNG")
        except Exception as e:
            print(f"[IconExtractor] Error saving cached icon: {e}")

    return {
        "name": base_name,
        "target": target,
        "args": args,
        "icon_path": cached_path
    }

def import_custom_icon(source_path, size=128):
    """
    Imports custom icon from PNG, ICO, DLL, EXE, JPG, BMP.
    Returns path to saved PNG in cache/icons/.
    """
    if not os.path.exists(source_path):
        return None

    ext = os.path.splitext(source_path)[1].lower()
    key = f"custom:{source_path}"
    cache_filename = f"custom_{hashlib.md5(key.encode('utf-8')).hexdigest()}.png"
    cached_path = os.path.join(CACHE_DIR, cache_filename)

    img = None
    if ext in ('.png', '.jpg', '.jpeg', '.bmp'):
        try:
            img = Image.open(source_path).convert('RGBA')
            img = img.resize((size, size), Image.Resampling.LANCZOS)
        except Exception as e:
            print(f"[IconExtractor] Error reading image {source_path}: {e}")

    elif ext == '.ico':
        try:
            ico_img = Image.open(source_path)
            best = None
            max_dim = 0
            for i in range(getattr(ico_img, "n_frames", 1)):
                ico_img.seek(i)
                w, h = ico_img.size
                if w * h > max_dim:
                    max_dim = w * h
                    best = ico_img.copy()
            if best:
                img = best.convert('RGBA').resize((size, size), Image.Resampling.LANCZOS)
        except Exception:
            pass

        if img is None:
            hicon = extract_hicon_from_file(source_path, icon_index=0, size=size)
            if hicon:
                img = hicon_to_pil(hicon, size=size)
                user32.DestroyIcon(hicon)

    elif ext in ('.dll', '.exe', '.icl'):
        hicon = extract_hicon_from_file(source_path, icon_index=0, size=size)
        if hicon:
            img = hicon_to_pil(hicon, size=size)
            user32.DestroyIcon(hicon)

    if img:
        try:
            img.save(cached_path, format="PNG")
            return cached_path
        except Exception as e:
            print(f"[IconExtractor] Error saving custom icon: {e}")
    return None

def circular_preview(size, count):
    side = max(1, round(size * (.54 if count == 1 else .35 if count == 2 else .28)))
    center = (size - side) // 2
    offset = round(size * (.20 if count == 2 else .16))
    if count == 1:
        return side, [(center, center)]
    left, right = center - offset, center + offset
    if count == 2:
        return side, [(left, center), (right, center)]
    bottom = [(center, right)] if count == 3 else [(left, right), (right, right)]
    return side, [(left, left), (right, left), *bottom]


def _group_folder_tile(size, appearance):
    options = appearance or {}
    style = options.get("folder_group_style", "classic")
    if style not in ("outline", "acrylic", "glass", "classic", "circle"):
        style = "classic"
    def color(key, default):
        try:
            rgb = ImageColor.getrgb(options.get(key, default))
            return rgb if len(rgb) == 3 else ImageColor.getrgb(default)
        except (ValueError, TypeError, AttributeError):
            return ImageColor.getrgb(default)
    try:
        opacity = max(0.0, min(1.0, float(options.get("folder_group_opacity", 232 / 255))))
        border_width = max(0.5, min(3.0, float(options.get("folder_group_outline_width", 1.5))))
    except (ValueError, TypeError, OverflowError):
        opacity, border_width = 232 / 255, 1.5
    rgb = color("folder_group_color", "#202736")
    border_rgb = color("folder_group_outline_color", "#ffffff")
    outlined = bool(options.get("folder_group_outline_enabled", True))
    side = size * 2
    mask = Image.new("L", (side, side))
    shape = ImageDraw.Draw(mask)
    if style == "circle":
        pad = max(1, round(side * .03))
        shape.ellipse((pad, pad, side-pad-1, side-pad-1), fill=255)
    elif style == "classic":
        shape.rounded_rectangle((8, 8, side - 9, side - 9), radius=int(side * .24), fill=255)
    else:
        radius = max(2, round(side * .08))
        shape.rounded_rectangle((side*.04, side*.20, side*.96, side*.95), radius=radius, fill=255)
        shape.rounded_rectangle((side*.06, side*.12, side*.43, side*.34), radius=radius*.7, fill=255)
        shape.polygon(((side*.36, side*.12), (side*.42, side*.12),
                       (side*.52, side*.22), (side*.35, side*.28)), fill=255)
    tile = Image.new("RGBA", (side, side))
    draw = ImageDraw.Draw(tile)
    for y in range(side):
        t = y / max(1, side - 1)
        light = (.26 if style == "glass" else .12 if style == "acrylic" else 0) * (1-t)
        tint = tuple(round(c + (255-c)*light) for c in rgb)
        alpha = round(255 * opacity * (.65 + .35*t if style == "glass" else 1))
        draw.line((0, y, side, y), fill=(*tint, alpha))
    tile.putalpha(ImageChops.multiply(tile.getchannel("A"), mask))
    if style == "classic":
        alpha_rounded_rect(tile, (14, 12, side-15, side//2), radius=max(6, int(side*.24)-6),
                           fill=(255, 255, 255, round(18 * opacity * 255 / 232)))
    if outlined:
        stroke = max(1, round(border_width * 2))
        edge = ImageChops.subtract(mask, mask.filter(ImageFilter.MinFilter(stroke*2+1)))
        border = Image.new("RGBA", tile.size, (*border_rgb, 0))
        border.putalpha(edge.point(lambda a: round(a * (.33 if style == "classic" else .85))))
        tile = Image.alpha_composite(tile, border)
    return tile.resize((size, size), Image.Resampling.LANCZOS), style


def generate_group_icon(group_item, size=128, appearance=None):
    """
    Creates an iOS/macOS style preview tile for a folder/group containing miniature icons.
    """
    custom_icon = group_item.get("icon_path", "")
    if custom_icon and os.path.exists(custom_icon):
        try:
            img = Image.open(custom_icon).convert("RGBA")
            if img.size != (size, size):
                img = img.resize((size, size), Image.Resampling.LANCZOS)
            return img
        except Exception:
            pass

    base_tile, style = _group_folder_tile(size, appearance)

    sub_items = group_item.get("children", group_item.get("items", []))
    if not sub_items:
        if style not in ("classic", "circle"):
            return base_tile
        # Draw a crisp empty-folder vector silhouette inside the frosted glass tile
        s = size / 128.0
        ed = ImageDraw.Draw(base_tile, "RGBA")
        # Folder tab + body
        ed.rounded_rectangle(
            [int(26 * s), int(36 * s), int(62 * s), int(56 * s)],
            radius=max(3, int(6 * s)),
            fill=(96, 165, 250, 210),
        )
        ed.rounded_rectangle(
            [int(26 * s), int(46 * s), int(102 * s), int(94 * s)],
            radius=max(4, int(10 * s)),
            fill=(59, 130, 246, 225),
            outline=(191, 219, 254, 200),
            width=max(1, int(2 * s)),
        )
        return base_tile

    # 2x2 grid for up to 4 crisp mini icons
    if style == "circle":
        sub_size, positions = circular_preview(size, len(sub_items))
    else:
        inner_pad = int(size * (0.14 if style == "classic" else 0.18))
        grid_gap = int(size * 0.08)
        sub_size = max(1, (size - (inner_pad * 2) - grid_gap) // 2)
        top = inner_pad if style == "classic" else int(size * .32)
        step = sub_size + grid_gap
        positions = [(inner_pad + i%2*step, top + i//2*step) for i in range(4)]

    for idx, sub_it in enumerate(sub_items[:4]):
        sub_img = get_or_create_icon(sub_it, size=sub_size, appearance=appearance)
        if sub_img:
            sub_rgba = sub_img.convert("RGBA")
            if sub_rgba.size != (sub_size, sub_size):
                sub_rgba = sub_rgba.resize((sub_size, sub_size), Image.Resampling.LANCZOS)
            mask = Image.new("L", (sub_size, sub_size), 0)
            mask_draw = ImageDraw.Draw(mask)
            mask_draw.rounded_rectangle([0, 0, sub_size - 1, sub_size - 1], radius=max(4, int(sub_size * 0.22)), fill=255)
            clipped = sub_rgba.copy()
            clipped.putalpha(ImageChops.darker(sub_rgba.getchannel("A"), mask))
            x, y = positions[idx]
            base_tile.alpha_composite(clipped, (x, y))

    return base_tile

def create_action_icon(action_type, size=128):
    """Draws a modern, crisp vector icon for built-in system actions."""
    import math
    img = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    draw = ImageDraw.Draw(img)
    scale = size / 128.0

    pad = int(8 * scale)
    card_rect = [pad, pad, size - pad, size - pad]
    radius = int(24 * scale)

    if action_type == "show_desktop":
        # Deep blue background with desktop monitor
        draw.rounded_rectangle(card_rect, radius=radius, fill=(30, 58, 138, 240), outline=(96, 165, 250, 200), width=max(1, int(2 * scale)))
        mx1, my1 = int(28 * scale), int(30 * scale)
        mx2, my2 = int(100 * scale), int(78 * scale)
        draw.rounded_rectangle([mx1, my1, mx2, my2], radius=int(6 * scale), fill=(15, 23, 42, 255), outline=(147, 197, 253, 255), width=max(1, int(2 * scale)))
        draw.rounded_rectangle([mx1 + int(4*scale), my1 + int(4*scale), mx2 - int(4*scale), my2 - int(4*scale)], radius=int(3 * scale), fill=(56, 189, 248, 180))
        draw.rectangle([int(60 * scale), my2, int(68 * scale), int(90 * scale)], fill=(203, 213, 225, 255))
        draw.rounded_rectangle([int(46 * scale), int(90 * scale), int(82 * scale), int(96 * scale)], radius=int(3 * scale), fill=(226, 232, 240, 255))

    elif action_type == "lock_pc":
        draw.rounded_rectangle(card_rect, radius=radius, fill=(120, 53, 15, 240), outline=(251, 191, 36, 200), width=max(1, int(2 * scale)))
        cx, cy = int(64 * scale), int(52 * scale)
        r = int(18 * scale)
        w_sh = max(2, int(6 * scale))
        draw.arc([cx - r, cy - r, cx + r, cy + r], start=180, end=360, fill=(254, 243, 199, 255), width=w_sh)
        draw.line([(cx - r + w_sh//2, cy), (cx - r + w_sh//2, int(64 * scale))], fill=(254, 243, 199, 255), width=w_sh)
        draw.line([(cx + r - w_sh//2, cy), (cx + r - w_sh//2, int(64 * scale))], fill=(254, 243, 199, 255), width=w_sh)
        draw.rounded_rectangle([int(38 * scale), int(60 * scale), int(90 * scale), int(98 * scale)], radius=int(8 * scale), fill=(245, 158, 11, 255), outline=(254, 243, 199, 255), width=max(1, int(2 * scale)))
        draw.ellipse([int(60 * scale), int(70 * scale), int(68 * scale), int(78 * scale)], fill=(69, 26, 3, 255))
        draw.polygon([(int(62 * scale), int(76 * scale)), (int(66 * scale), int(76 * scale)), (int(67 * scale), int(88 * scale)), (int(61 * scale), int(88 * scale))], fill=(69, 26, 3, 255))

    elif action_type == "taskmgr":
        draw.rounded_rectangle(card_rect, radius=radius, fill=(15, 23, 42, 240), outline=(52, 211, 153, 200), width=max(1, int(2 * scale)))
        for gy in [42, 64, 86]:
            draw.line([(int(24 * scale), int(gy * scale)), (int(104 * scale), int(gy * scale))], fill=(30, 41, 59, 180), width=1)
        pts = [
            (int(24 * scale), int(68 * scale)),
            (int(42 * scale), int(68 * scale)),
            (int(52 * scale), int(36 * scale)),
            (int(62 * scale), int(94 * scale)),
            (int(72 * scale), int(54 * scale)),
            (int(84 * scale), int(74 * scale)),
            (int(94 * scale), int(68 * scale)),
            (int(104 * scale), int(68 * scale))
        ]
        draw.line(pts, fill=(52, 211, 153, 255), width=max(2, int(3.5 * scale)), joint="curve")

    elif action_type == "recycle_bin":
        draw.rounded_rectangle(card_rect, radius=radius, fill=(30, 41, 59, 240), outline=(148, 163, 184, 200), width=max(1, int(2 * scale)))
        draw.polygon([
            (int(42 * scale), int(48 * scale)),
            (int(86 * scale), int(48 * scale)),
            (int(80 * scale), int(98 * scale)),
            (int(48 * scale), int(98 * scale))
        ], fill=(71, 85, 105, 255), outline=(226, 232, 240, 255))
        draw.rounded_rectangle([int(36 * scale), int(40 * scale), int(92 * scale), int(48 * scale)], radius=int(3 * scale), fill=(148, 163, 184, 255))
        draw.rounded_rectangle([int(54 * scale), int(34 * scale), int(74 * scale), int(40 * scale)], radius=int(2 * scale), fill=(203, 213, 225, 255))
        draw.line([(int(54 * scale), int(56 * scale)), (int(56 * scale), int(90 * scale))], fill=(226, 232, 240, 200), width=max(1, int(2 * scale)))
        draw.line([(int(64 * scale), int(56 * scale)), (int(64 * scale), int(90 * scale))], fill=(226, 232, 240, 200), width=max(1, int(2 * scale)))
        draw.line([(int(74 * scale), int(56 * scale)), (int(72 * scale), int(90 * scale))], fill=(226, 232, 240, 200), width=max(1, int(2 * scale)))

    elif action_type == "snipping_tool":
        draw.rounded_rectangle(card_rect, radius=radius, fill=(88, 28, 135, 240), outline=(192, 132, 252, 200), width=max(1, int(2 * scale)))
        cx1, cy1, cx2, cy2 = int(34 * scale), int(34 * scale), int(94 * scale), int(94 * scale)
        draw.rectangle([cx1, cy1, cx2, cy2], outline=(233, 213, 255, 255), width=max(1, int(2 * scale)))
        cl = int(12 * scale)
        for x, y, dx, dy in [(cx1, cy1, 1, 1), (cx2, cy1, -1, 1), (cx1, cy2, 1, -1), (cx2, cy2, -1, -1)]:
            draw.line([(x, y), (x + dx * cl, y)], fill=(255, 255, 255, 255), width=max(2, int(3 * scale)))
            draw.line([(x, y), (x, y + dy * cl)], fill=(255, 255, 255, 255), width=max(2, int(3 * scale)))

    elif action_type in ("settings", "dock_settings"):
        # Rich purple/indigo dock card with mini colorful dock and gear
        draw.rounded_rectangle(card_rect, radius=radius, fill=(79, 70, 229, 240), outline=(165, 180, 252, 200), width=max(1, int(2 * scale)))
        cx, cy = int(64 * scale), int(52 * scale)
        r_out = int(22 * scale)
        r_in = int(10 * scale)
        draw.ellipse([cx - r_out, cy - r_out, cx + r_out, cy + r_out], fill=(224, 231, 255, 255))
        for deg in range(0, 360, 45):
            rad = math.radians(deg)
            tx = cx + int((r_out + 4 * scale) * math.cos(rad))
            ty = cy + int((r_out + 4 * scale) * math.sin(rad))
            tw = int(4 * scale)
            draw.rectangle([tx - tw, ty - tw, tx + tw, ty + tw], fill=(224, 231, 255, 255))
        draw.ellipse([cx - r_in, cy - r_in, cx + r_in, cy + r_in], fill=(79, 70, 229, 255))
        # Mini dock pill at the bottom
        dp_w = int(72 * scale)
        dp_h = int(14 * scale)
        dp_x1 = int(64 * scale) - dp_w // 2
        dp_y1 = int(88 * scale)
        draw.rounded_rectangle([dp_x1, dp_y1, dp_x1 + dp_w, dp_y1 + dp_h], radius=int(6*scale), fill=(30, 27, 75, 240), outline=(199, 210, 254, 200), width=1)
        colors = [(239, 68, 68), (59, 130, 246), (16, 185, 129), (245, 158, 11), (168, 85, 247)]
        for i, col in enumerate(colors):
            dot_x = dp_x1 + int((12 + i * 12) * scale)
            dot_y = dp_y1 + int(7 * scale)
            draw.ellipse([dot_x - int(3*scale), dot_y - int(3*scale), dot_x + int(3*scale), dot_y + int(3*scale)], fill=col)

    elif action_type == "dock_exit":
        # Crimson red card with power symbol
        draw.rounded_rectangle(card_rect, radius=radius, fill=(159, 18, 57, 240), outline=(251, 113, 133, 200), width=max(1, int(2 * scale)))
        cx, cy = int(64 * scale), int(64 * scale)
        r = int(24 * scale)
        w_pw = max(2, int(4.5 * scale))
        draw.arc([cx - r, cy - r, cx + r, cy + r], start=130, end=410, fill=(255, 255, 255, 255), width=w_pw)
        draw.line([(cx, cy - r - int(4*scale)), (cx, cy - int(2*scale))], fill=(255, 255, 255, 255), width=w_pw)

    elif action_type == "display_settings":
        # Monitor with brightness/display accent
        draw.rounded_rectangle(card_rect, radius=radius, fill=(30, 58, 138, 240), outline=(96, 165, 250, 200), width=max(1, int(2 * scale)))
        mx1, my1 = int(26 * scale), int(28 * scale)
        mx2, my2 = int(102 * scale), int(78 * scale)
        draw.rounded_rectangle([mx1, my1, mx2, my2], radius=int(6 * scale), fill=(15, 23, 42, 255), outline=(147, 197, 253, 255), width=max(1, int(2 * scale)))
        draw.rounded_rectangle([mx1 + int(4*scale), my1 + int(4*scale), mx2 - int(4*scale), my2 - int(4*scale)], radius=int(3 * scale), fill=(30, 41, 59, 255))
        scx, scy = int(64 * scale), int(53 * scale)
        draw.ellipse([scx - int(8*scale), scy - int(8*scale), scx + int(8*scale), scy + int(8*scale)], fill=(251, 191, 36, 255))
        for deg in range(0, 360, 45):
            rad = math.radians(deg)
            rx1 = scx + int(11 * scale * math.cos(rad))
            ry1 = scy + int(11 * scale * math.sin(rad))
            rx2 = scx + int(15 * scale * math.cos(rad))
            ry2 = scy + int(15 * scale * math.sin(rad))
            draw.line([(rx1, ry1), (rx2, ry2)], fill=(251, 191, 36, 255), width=max(1, int(2 * scale)))
        draw.rectangle([int(60 * scale), my2, int(68 * scale), int(92 * scale)], fill=(203, 213, 225, 255))
        draw.rounded_rectangle([int(46 * scale), int(92 * scale), int(82 * scale), int(98 * scale)], radius=int(3 * scale), fill=(226, 232, 240, 255))

    elif action_type == "sound_settings":
        # Speaker with sound waves
        draw.rounded_rectangle(card_rect, radius=radius, fill=(15, 118, 110, 240), outline=(45, 212, 191, 200), width=max(1, int(2 * scale)))
        pts_spk = [
            (int(32 * scale), int(52 * scale)),
            (int(46 * scale), int(52 * scale)),
            (int(66 * scale), int(36 * scale)),
            (int(66 * scale), int(92 * scale)),
            (int(46 * scale), int(76 * scale)),
            (int(32 * scale), int(76 * scale))
        ]
        draw.polygon(pts_spk, fill=(240, 253, 250, 255), outline=(204, 251, 241, 255))
        draw.arc([int(58 * scale), int(48 * scale), int(80 * scale), int(80 * scale)], start=-60, end=60, fill=(45, 212, 191, 255), width=max(2, int(3 * scale)))
        draw.arc([int(62 * scale), int(38 * scale), int(94 * scale), int(90 * scale)], start=-60, end=60, fill=(94, 234, 212, 255), width=max(2, int(3 * scale)))
        draw.arc([int(66 * scale), int(28 * scale), int(108 * scale), int(100 * scale)], start=-60, end=60, fill=(153, 246, 228, 255), width=max(2, int(3 * scale)))

    elif action_type == "apps_features":
        # Apps / Uninstall card: 3D box with app tiles
        draw.rounded_rectangle(card_rect, radius=radius, fill=(67, 56, 202, 240), outline=(129, 140, 248, 200), width=max(1, int(2 * scale)))
        for row in range(2):
            for col in range(2):
                bx = int((36 + col * 32) * scale)
                by = int((36 + row * 32) * scale)
                bw = int(24 * scale)
                tile_fill = (199, 210, 254, 255) if (row + col) % 2 == 0 else (224, 231, 255, 255)
                draw.rounded_rectangle([bx, by, bx + bw, by + bw], radius=int(5 * scale), fill=tile_fill, outline=(255, 255, 255, 200), width=1)
                draw.ellipse([bx + int(8*scale), by + int(8*scale), bx + int(16*scale), by + int(16*scale)], fill=(99, 102, 241, 255))

    elif action_type == "control_panel":
        # Control Panel: Sliders & Controls
        draw.rounded_rectangle(card_rect, radius=radius, fill=(30, 41, 59, 240), outline=(148, 163, 184, 200), width=max(1, int(2 * scale)))
        slider_ys = [44, 64, 84]
        knob_xs = [50, 78, 62]
        for y, kx in zip(slider_ys, knob_xs):
            sy = int(y * scale)
            draw.line([(int(32 * scale), sy), (int(96 * scale), sy)], fill=(100, 116, 139, 255), width=max(2, int(3 * scale)))
            k_cx = int(kx * scale)
            draw.ellipse([k_cx - int(7*scale), sy - int(7*scale), k_cx + int(7*scale), sy + int(7*scale)], fill=(56, 189, 248, 255), outline=(240, 249, 255, 255), width=max(1, int(2*scale)))

    elif action_type == "network_settings":
        # Globe with latitude/longitude
        draw.rounded_rectangle(card_rect, radius=radius, fill=(29, 78, 216, 240), outline=(96, 165, 250, 200), width=max(1, int(2 * scale)))
        gcx, gcy = int(64 * scale), int(64 * scale)
        gr = int(32 * scale)
        draw.ellipse([gcx - gr, gcy - gr, gcx + gr, gcy + gr], fill=(30, 58, 138, 255), outline=(147, 197, 253, 255), width=max(2, int(2.5 * scale)))
        draw.line([(gcx - gr, gcy), (gcx + gr, gcy)], fill=(147, 197, 253, 255), width=max(1, int(1.5 * scale)))
        draw.line([(gcx, gcy - gr), (gcx, gcy + gr)], fill=(147, 197, 253, 255), width=max(1, int(1.5 * scale)))
        draw.arc([gcx - int(16*scale), gcy - gr, gcx + int(16*scale), gcy + gr], start=-90, end=90, fill=(147, 197, 253, 255), width=max(1, int(1.5 * scale)))
        draw.arc([gcx - int(16*scale), gcy - gr, gcx + int(16*scale), gcy + gr], start=90, end=270, fill=(147, 197, 253, 255), width=max(1, int(1.5 * scale)))

    elif action_type == "bluetooth_settings":
        # Bluetooth rune
        draw.rounded_rectangle(card_rect, radius=radius, fill=(30, 64, 175, 240), outline=(147, 197, 253, 200), width=max(1, int(2 * scale)))
        bx = int(64 * scale)
        draw.line([(bx, int(30 * scale)), (bx, int(98 * scale))], fill=(255, 255, 255, 255), width=max(2, int(3.5 * scale)))
        pts_bt = [
            (int(46 * scale), int(46 * scale)),
            (int(82 * scale), int(76 * scale)),
            (bx, int(98 * scale)),
            (bx, int(30 * scale)),
            (int(82 * scale), int(52 * scale)),
            (int(46 * scale), int(82 * scale))
        ]
        draw.line(pts_bt, fill=(255, 255, 255, 255), width=max(2, int(3 * scale)), joint="miter")

    elif action_type == "shutdown_pc":
        # Deep crimson power-off card
        draw.rounded_rectangle(card_rect, radius=radius, fill=(136, 19, 55, 245), outline=(251, 113, 133, 225), width=max(1, int(2.5 * scale)))
        cx, cy = int(64 * scale), int(66 * scale)
        r = int(25 * scale)
        w_pw = max(2, int(5 * scale))
        draw.arc([cx - r, cy - r, cx + r, cy + r], start=300, end=240, fill=(255, 241, 242, 255), width=w_pw)
        draw.line([(cx, int(30 * scale)), (cx, int(62 * scale))], fill=(255, 255, 255, 255), width=w_pw)

    elif action_type == "restart_pc":
        # Vibrant amber/orange restart circular arrow card
        draw.rounded_rectangle(card_rect, radius=radius, fill=(154, 52, 18, 245), outline=(251, 146, 60, 225), width=max(1, int(2.5 * scale)))
        cx, cy = int(64 * scale), int(64 * scale)
        r = int(25 * scale)
        w_ar = max(2, int(5 * scale))
        draw.arc([cx - r, cy - r, cx + r, cy + r], start=35, end=315, fill=(255, 247, 237, 255), width=w_ar)
        ax, ay = cx + int(r * math.cos(math.radians(315))), cy + int(r * math.sin(math.radians(315)))
        draw.polygon([
            (ax + int(8 * scale), ay - int(2 * scale)),
            (ax - int(8 * scale), ay - int(10 * scale)),
            (ax - int(5 * scale), ay + int(8 * scale)),
        ], fill=(255, 247, 237, 255))

    elif action_type == "logoff_pc":
        # Indigo/violet sign-out door + arrow card
        draw.rounded_rectangle(card_rect, radius=radius, fill=(76, 29, 149, 245), outline=(196, 181, 253, 225), width=max(1, int(2.5 * scale)))
        w_ln = max(2, int(4.5 * scale))
        dx1, dy1, dx2, dy2 = int(32 * scale), int(32 * scale), int(68 * scale), int(96 * scale)
        draw.rounded_rectangle([dx1, dy1, dx2, dy2], radius=int(6 * scale), outline=(237, 233, 254, 255), width=w_ln)
        draw.rectangle([int(56 * scale), int(44 * scale), int(74 * scale), int(84 * scale)], fill=(76, 29, 149, 255))
        my = int(64 * scale)
        draw.line([(int(52 * scale), my), (int(96 * scale), my)], fill=(255, 255, 255, 255), width=w_ln)
        draw.polygon([
            (int(100 * scale), my),
            (int(84 * scale), my - int(12 * scale)),
            (int(84 * scale), my + int(12 * scale)),
        ], fill=(255, 255, 255, 255))

    elif action_type in ("app_launcher", "launchpad"):
        # macOS Launchpad / App Drawer 3x3 colorful rounded tiles on dark slate
        draw.rounded_rectangle(card_rect, radius=radius, fill=(22, 28, 45, 248), outline=(96, 165, 250, 215), width=max(1, int(2.5 * scale)))
        tile_colors = [
            (239, 68, 68, 255), (59, 130, 246, 255), (16, 185, 129, 255),
            (245, 158, 11, 255), (168, 85, 247, 255), (6, 182, 212, 255),
            (236, 72, 153, 255), (99, 102, 241, 255), (52, 211, 153, 255),
        ]
        tw = max(4, int(18 * scale))
        gap = max(3, int(8 * scale))
        start = int(64 * scale) - (tw * 3 + gap * 2) // 2
        idx_t = 0
        for r in range(3):
            for c in range(3):
                tx1 = start + c * (tw + gap)
                ty1 = start + r * (tw + gap)
                draw.rounded_rectangle([tx1, ty1, tx1 + tw, ty1 + tw], radius=max(2, int(5 * scale)), fill=tile_colors[idx_t])
                idx_t += 1

    elif action_type == "spotlight":
        # Spotlight magnifying glass on dark cyan card
        draw.rounded_rectangle(card_rect, radius=radius, fill=(15, 23, 42, 248), outline=(56, 189, 248, 220), width=max(1, int(2.5 * scale)))
        cx, cy = int(56 * scale), int(56 * scale)
        r = int(22 * scale)
        draw.ellipse([cx - r, cy - r, cx + r, cy + r], outline=(56, 189, 248, 255), width=max(2, int(4 * scale)))
        # Glass handle
        hx1, hy1 = int(72 * scale), int(72 * scale)
        hx2, hy2 = int(98 * scale), int(98 * scale)
        draw.line([(hx1, hy1), (hx2, hy2)], fill=(248, 250, 252, 255), width=max(3, int(6 * scale)))

    else:
        draw.rounded_rectangle(card_rect, radius=radius, fill=(30, 41, 59, 240), outline=(59, 130, 246, 200), width=max(1, int(2 * scale)))
        pts = [
            (int(68 * scale), int(28 * scale)),
            (int(44 * scale), int(68 * scale)),
            (int(62 * scale), int(68 * scale)),
            (int(58 * scale), int(100 * scale)),
            (int(84 * scale), int(56 * scale)),
            (int(68 * scale), int(56 * scale))
        ]
        draw.polygon(pts, fill=(250, 204, 21, 255))

    return img

def find_browser_pwa_ico(target, args):
    """Locates the installed Chrome/Edge PWA .ico file and display stem from --app-id=..."""
    args_str = args or ""
    m_id = re.search(r"--app-id=([^\s\"']+)", args_str, re.IGNORECASE)
    if not m_id:
        return None, ""
    app_id = m_id.group(1).strip()
    if not app_id:
        return None, ""

    prof_dir = "Default"
    m_prof = re.search(r'--profile-directory=(?:"([^"]+)"|([^\s]+))', args_str, re.IGNORECASE)
    if m_prof:
        prof_dir = (m_prof.group(1) or m_prof.group(2) or "Default").strip()

    local_app = os.environ.get("LOCALAPPDATA", "")
    chrome_root = os.path.join(local_app, r"Google\Chrome\User Data")
    edge_root = os.path.join(local_app, r"Microsoft\Edge\User Data")
    tgt_l = (target or "").lower()
    roots = [edge_root, chrome_root] if "edge" in tgt_l else [chrome_root, edge_root]

    for root in roots:
        if not os.path.isdir(root):
            continue
        prof_candidates = [prof_dir]
        try:
            for entry in os.listdir(root):
                if entry not in prof_candidates and os.path.isdir(os.path.join(root, entry, "Web Applications")):
                    prof_candidates.append(entry)
        except Exception:
            pass

        for prof in prof_candidates:
            crx_dir = os.path.join(root, prof, "Web Applications", f"_crx_{app_id}")
            if os.path.isdir(crx_dir):
                try:
                    for fname in os.listdir(crx_dir):
                        if fname.lower().endswith(".ico"):
                            full_ico = os.path.join(crx_dir, fname)
                            return full_ico, os.path.splitext(fname)[0].strip()
                except Exception:
                    pass
    return None, ""


def extract_ico_pil(ico_path, size=128):
    """Extracts the highest-resolution frame from an .ico file as a PIL RGBA image."""
    if not ico_path or not os.path.exists(ico_path):
        return None
    img = None
    try:
        ico_img = Image.open(ico_path)
        best = None
        max_dim = 0
        for i in range(getattr(ico_img, "n_frames", 1)):
            ico_img.seek(i)
            w, h = ico_img.size
            if w * h > max_dim:
                max_dim = w * h
                best = ico_img.copy()
        if best:
            img = best.convert("RGBA").resize((size, size), Image.Resampling.LANCZOS)
    except Exception:
        img = None

    if img is None:
        hicon = extract_hicon_from_file(ico_path, icon_index=0, size=size)
        if hicon:
            img = hicon_to_pil(hicon, size=size)
            user32.DestroyIcon(hicon)
    return img


def restore_original_icon(item, size=128):
    """
    Restores the native original icon path for an item (empty string for groups/actions
    so they revert to their default generated artwork; re-extracted cached PNG for apps).
    """
    if not item:
        return ""
    it_type = item.get("type", "app")
    if it_type in ("group", "action"):
        return ""

    target = (item.get("target") or "").strip()
    args = (item.get("args") or "").strip()
    name = (item.get("name") or "App").strip()
    if not target:
        return ""

    key = f"v2:orig:{target}:{args}"
    cache_filename = f"v2_orig_{hashlib.md5(key.encode('utf-8')).hexdigest()}.png"
    cached_path = os.path.join(CACHE_DIR, cache_filename)

    img = None
    # 1. UWP / Store / Shell:AppsFolder
    if target.lower() == "explorer.exe" and "shell:appsfolder\\" in args.lower():
        img = extract_shell_image_factory(args, size=size)
    elif target.lower().startswith("shell:"):
        img = extract_shell_image_factory(target, size=size)

    # 2. Chrome / Edge PWA (--app-id=...)
    if img is None and ("--app-id=" in args.lower() or os.path.basename(target).lower() in ("chrome_proxy.exe", "msedge_proxy.exe")):
        ico_path, _stem = find_browser_pwa_ico(target, args)
        if ico_path:
            img = extract_ico_pil(ico_path, size=size)

    # 3. Standard executable / DLL / ICO / file / folder / shortcut
    if img is None and target.lower().endswith((".exe", ".dll", ".ico")) and os.path.exists(target):
        hicon = extract_hicon_from_file(target, icon_index=0, size=size)
        if hicon:
            img = hicon_to_pil(hicon, size=size)
            user32.DestroyIcon(hicon)

    if img is None and os.path.exists(target):
        img = extract_shell_icon(target, size=size)

    if img is None:
        try:
            res = resolve_target_and_icon(target)
            rp = res.get("icon_path", "")
            if rp and os.path.exists(rp):
                return rp
        except Exception:
            pass
        img = create_fallback_icon(name, size=size)

    if img is not None:
        try:
            img.save(cached_path, format="PNG")
            return cached_path
        except Exception as e:
            print(f"[IconExtractor] Error saving restored original icon: {e}")
    return ""


def normalize_icon_visual_size(pil_img, normalize=True, fill_ratio=0.90, scale_mult=1.0):
    """
    Optically standardizes an icon based on its SOLID visible pixels (alpha >= 165,
    ignoring faint outer drop shadows/glows) so every icon aligns cleanly to the same
    visual height on the Dockbar, while preserving soft shadows and antialiasing cleanly.
    """
    if pil_img is None:
        return None
    try:
        im = pil_img.convert("RGBA") if pil_img.mode != "RGBA" else pil_img
        w, h = im.size
        if w <= 0 or h <= 0:
            return im
        scale_mult = max(0.60, min(1.35, float(scale_mult or 1.0)))
        if not normalize and abs(scale_mult - 1.0) < 0.01:
            return im

        alpha = im.getchannel("A")
        vis_bbox = alpha.point(lambda a: 255 if a > 24 else 0).getbbox()
        mid_bbox = alpha.point(lambda a: 255 if a >= 64 else 0).getbbox()
        solid_bbox = alpha.point(lambda a: 255 if a >= 165 else 0).getbbox()

        core_bbox = solid_bbox or mid_bbox or vis_bbox
        if not core_bbox:
            return im

        # For translucent / Liquid Glass icons, solid highlights (alpha >= 165) can cover only
        # a corner sheen while the glass body (alpha >= 64) spans the full icon artwork.
        if mid_bbox and solid_bbox:
            sw = max(1, solid_bbox[2] - solid_bbox[0])
            sh = max(1, solid_bbox[3] - solid_bbox[1])
            mw = max(1, mid_bbox[2] - mid_bbox[0])
            mh = max(1, mid_bbox[3] - mid_bbox[1])
            if mw > sw * 1.15 or mh > sh * 1.15:
                core_bbox = mid_bbox

        cx1, cy1, cx2, cy2 = core_bbox
        core_w = max(1, cx2 - cx1)
        core_h = max(1, cy2 - cy1)
        core_cx = (cx1 + cx2) * 0.5
        core_cy = (cy1 + cy2) * 0.5

        vx1, vy1, vx2, vy2 = vis_bbox or core_bbox
        vis_w = max(core_w, vx2 - vx1)
        vis_h = max(core_h, vy2 - vy1)

        if normalize:
            target_h = h * max(0.55, min(0.96, float(fill_ratio))) * scale_mult
            # Match visual height while never cropping visible translucent artwork beyond the canvas
            ratio = target_h / float(core_h)
            max_w_ratio = (w - 4.0) / float(vis_w)
            max_h_ratio = (h - 4.0) / float(vis_h)
            ratio = min(ratio, max_w_ratio, max_h_ratio)
        else:
            ratio = scale_mult
            max_w_ratio = (w - 4.0) / float(vis_w)
            max_h_ratio = (h - 4.0) / float(vis_h)
            ratio = min(ratio, max_w_ratio, max_h_ratio)

        # Resize the full artwork (keeping soft shadows/antialiased edges intact!)
        full_nw = max(1, int(round(w * ratio)))
        full_nh = max(1, int(round(h * ratio)))
        scaled_full = im.resize((full_nw, full_nh), Image.Resampling.LANCZOS)

        # Center the solid core precisely at (w/2, h/2)
        new_core_cx = core_cx * (full_nw / float(w))
        new_core_cy = core_cy * (full_nh / float(h))
        paste_x = int(round((w * 0.5) - new_core_cx))
        paste_y = int(round((h * 0.5) - new_core_cy))

        out = Image.new("RGBA", (w, h), (0, 0, 0, 0))
        # Safely crop source/destination overlap when scaled_full extends slightly beyond canvas
        src_x1 = max(0, -paste_x)
        src_y1 = max(0, -paste_y)
        src_x2 = min(full_nw, w - paste_x)
        src_y2 = min(full_nh, h - paste_y)
        if src_x2 > src_x1 and src_y2 > src_y1:
            region = scaled_full.crop((src_x1, src_y1, src_x2, src_y2))
            out.alpha_composite(region, (max(0, paste_x), max(0, paste_y)))
        return out
    except Exception:
        return pil_img


def get_or_create_icon(item, size=128, appearance=None):
    """Retrieves a PIL Image for a given dock item dict."""
    it_type = item.get("type", "app")
    if it_type == "group":
        return generate_group_icon(item, size=size, appearance=appearance)

    icon_path = item.get("icon_path", "")
    if icon_path and os.path.exists(icon_path):
        try:
            with Image.open(icon_path) as raw_im:
                if raw_im.mode in ("P", "1"):
                    raw_im = raw_im.convert("RGBA")
                img = raw_im.resize((size, size), Image.Resampling.LANCZOS).convert("RGBA")
            return img
        except Exception:
            pass

    if it_type == "action":
        return create_action_icon(item.get("action_type", ""), size=size)

    # Re-extract (also handles shell:AppsFolder\... and Chrome/Edge --app-id= PWAs)
    target = item.get("target", "")
    args = item.get("args", "")
    name = item.get("name", "App")
    if target.lower() == "explorer.exe" and "shell:appsfolder\\" in args.lower():
        im = extract_shell_image_factory(args.strip(), size=size)
        if im:
            return im
    if target and target.startswith("shell:"):
        im = extract_shell_image_factory(target, size=size)
        if im:
            return im
    if "--app-id=" in (args or "").lower():
        ico_path, _stem = find_browser_pwa_ico(target, args)
        if ico_path:
            im = extract_ico_pil(ico_path, size=size)
            if im:
                return im
    if target and (os.path.exists(target) or target.endswith(".exe")):
        res = resolve_target_and_icon(target)
        if res.get("icon_path") and os.path.exists(res["icon_path"]):
            item["icon_path"] = res["icon_path"]
            try:
                with Image.open(res["icon_path"]) as raw_im:
                    if raw_im.mode in ("P", "1"):
                        raw_im = raw_im.convert("RGBA")
                    return raw_im.resize((size, size), Image.Resampling.LANCZOS).convert("RGBA")
            except Exception:
                pass

    return create_fallback_icon(name, size=size)


def get_window_icon(hwnd, exe_path="", aumid="", name="App", size=128):
    """
    Resolves the highest-fidelity icon for a live open window (including Chrome/Edge PWAs,
    UWP/Store ApplicationFrameHost windows, and custom HWND icons via WM_GETICON/GCLP_HICON).
    """
    aumid_s = (aumid or "").strip()
    aumid_l = aumid_s.lower()

    # 1. Chrome / Edge standalone PWA via _crx_<app_id> in AUMID
    if "_crx_" in aumid_l:
        app_id = aumid_l.split("_crx_", 1)[1].split("!", 1)[0].strip("._ ")
        if app_id:
            ico_path, _ = find_browser_pwa_ico(exe_path or "chrome.exe", f"--app-id={app_id}")
            if ico_path:
                im = extract_ico_pil(ico_path, size=size)
                if im is not None:
                    return im

    # 2. UWP / Store / Shell AUMID via IShellItemImageFactory
    if aumid_s and ("!" in aumid_s or aumid_l.startswith(("microsoft.", "windows.", "com.", "openai."))):
        im = extract_shell_image_factory(f"shell:AppsFolder\\{aumid_s}", size=size)
        if im is not None:
            return im

    # 3. Live Win32 HWND big icon (WM_GETICON ICON_BIG=1, ICON_SMALL2=2, or class HICON)
    if hwnd:
        try:
            u32 = ctypes.windll.user32
            WM_GETICON = 0x007F
            SMTO_ABORTIFHUNG = 0x0002
            res_ptr = ctypes.c_size_t(0)
            for icon_type in (1, 2, 0):
                if u32.SendMessageTimeoutW(wintypes.HWND(hwnd), WM_GETICON, icon_type, 0, SMTO_ABORTIFHUNG, 120, ctypes.byref(res_ptr)):
                    if res_ptr.value:
                        # CopyIcon prevents destroying the window's own HICON inside hicon_to_pil
                        hcopy = u32.CopyIcon(wintypes.HICON(res_ptr.value))
                        if hcopy:
                            im = hicon_to_pil(hcopy, size=size)
                            if im is not None:
                                return im
            get_cls_ptr = getattr(u32, "GetClassLongPtrW", u32.GetClassLongW)
            for gcl_idx in (-14, -34):  # GCLP_HICON, GCLP_HICONSM
                h_cls = get_cls_ptr(wintypes.HWND(hwnd), gcl_idx)
                if h_cls:
                    hcopy = u32.CopyIcon(wintypes.HICON(h_cls))
                    if hcopy:
                        im = hicon_to_pil(hcopy, size=size)
                        if im is not None:
                            return im
        except Exception:
            pass

    # 4. Standard executable / shell icon fallback
    return get_or_create_icon({"type": "app", "name": name, "target": exe_path, "icon_path": ""}, size=size)
