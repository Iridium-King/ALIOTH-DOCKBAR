use crate::app_catalog::paste_text_from_clipboard;
use crate::effects::set_rgba;
use crate::gfx::{parse_hex_rgb, GfxContext, WindowSurface};
use crate::surface::set_native_blur;
use alioth_core::config::Config;
use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap1, ID2D1SolidColorBrush, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_DRAW_TEXT_OPTIONS_NONE,
    D2D1_ELLIPSE, D2D1_INTERPOLATION_MODE_MULTI_SAMPLE_LINEAR, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteTextFormat, DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
    DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, ValidateRect, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, GetKeyState, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW,
    GetWindowLongPtrW, KillTimer, LoadCursorW, RegisterClassExW, SetForegroundWindow, SetTimer,
    SetWindowLongPtrW, ShowWindow, TranslateMessage, CREATESTRUCTW, CS_HREDRAW, CS_VREDRAW,
    GWLP_USERDATA, HICON, IDC_ARROW, SW_SHOW, SW_SHOWNOACTIVATE, WM_CHAR, WM_KEYDOWN,
    WM_LBUTTONDOWN, WM_NCCREATE, WM_PAINT, WM_TIMER, WNDCLASSEXW, WS_EX_NOACTIVATE,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows_numerics::Vector2;

const MENU_CLASS: PCWSTR = w!("AliothCustomMenuWnd");
const PROMPT_CLASS: PCWSTR = w!("AliothPromptModalWnd");
const TIMER_MENU_POLL_ID: usize = 71;
static MENU_ACTIVE_COUNT: AtomicUsize = AtomicUsize::new(0);

pub fn is_menu_active() -> bool {
    MENU_ACTIVE_COUNT.load(Ordering::Relaxed) > 0
}

struct MenuActiveGuard;

impl MenuActiveGuard {
    fn new() -> Self {
        MENU_ACTIVE_COUNT.fetch_add(1, Ordering::Relaxed);
        Self
    }
}

impl Drop for MenuActiveGuard {
    fn drop(&mut self) {
        MENU_ACTIVE_COUNT.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Tema unificado de menús contextuales (`dock_menu.py`: `black` / `porcelain`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum MenuTheme {
    #[default]
    Black,
    Porcelain,
}

impl MenuTheme {
    pub fn from_config(cfg: &Config) -> Self {
        if cfg
            .get_str("appearance", "dock_menu_theme", "black")
            .trim()
            .eq_ignore_ascii_case("porcelain")
        {
            Self::Porcelain
        } else {
            Self::Black
        }
    }

    fn palette(self) -> MenuPalette {
        match self {
            Self::Porcelain => MenuPalette {
                bg: (248, 247, 251, 228),
                fg: (33, 31, 41, 255),
                muted: (99, 95, 112, 255),
                red: (175, 38, 52, 255),
                yellow: (128, 86, 0, 255),
                hover: (133, 82, 204, 36),
                danger_hover: (238, 58, 69, 33),
                tile: (31, 24, 50, 17),
                divider: (38, 28, 54, 44),
                border: (38, 28, 54, 40),
                accent: (105, 59, 165, 255),
                field_bg: (233, 230, 240, 255),
            },
            Self::Black => MenuPalette {
                bg: (24, 24, 27, 218),
                fg: (243, 243, 245, 255),
                muted: (183, 183, 192, 255),
                red: (255, 131, 132, 255),
                yellow: (255, 218, 76, 255),
                hover: (255, 255, 255, 42),
                danger_hover: (238, 58, 69, 33),
                tile: (255, 255, 255, 23),
                divider: (255, 255, 255, 43),
                border: (255, 255, 255, 34),
                accent: (255, 255, 255, 255),
                field_bg: (40, 41, 47, 255),
            },
        }
    }
}

#[derive(Clone, Copy)]
struct MenuPalette {
    bg: (u8, u8, u8, u8),
    fg: (u8, u8, u8, u8),
    muted: (u8, u8, u8, u8),
    red: (u8, u8, u8, u8),
    yellow: (u8, u8, u8, u8),
    hover: (u8, u8, u8, u8),
    danger_hover: (u8, u8, u8, u8),
    tile: (u8, u8, u8, u8),
    divider: (u8, u8, u8, u8),
    border: (u8, u8, u8, u8),
    accent: (u8, u8, u8, u8),
    field_bg: (u8, u8, u8, u8),
}

/// Glifos Fluent/MDL2 mapeados 1:1 desde `dock_menu.py::_GLYPHS`.
pub fn menu_glyph(key: &str) -> Option<&'static str> {
    Some(match key {
        "picture" => "\u{e91b}",
        "rename" => "\u{e70f}",
        "unpin" => "\u{e77a}",
        "show" => "\u{e7b3}",
        "pin" => "\u{e718}",
        "close" => "\u{e711}",
        "open" => "\u{e8a7}",
        "new" => "\u{e78b}",
        "folder" => "\u{e8b7}",
        "share" => "\u{e72d}",
        "size" => "\u{e740}",
        "more" => "\u{e712}",
        "move" => "\u{e8de}",
        "stop" => "\u{ea39}",
        "windows" => "\u{e7f4}",
        "add" => "\u{e710}",
        "apps" => "\u{e8b7}",
        "icons" => "\u{e8a9}",
        "position" => "\u{e7c4}",
        "settings" => "\u{e713}",
        "exit" => "\u{f3b1}",
        "run" => "\u{e768}",
        "clock" => "\u{e823}",
        "battery" => "\u{e83f}",
        "separator" => "\u{e738}",
        "style" => "\u{e790}",
        "font" => "\u{e8d2}",
        "delete" => "\u{e74d}",
        "copy" => "\u{e8c8}",
        "search" => "\u{e721}",
        "refresh" => "\u{e72c}",
        "tag" => "\u{e8ec}",
        "city" => "\u{e707}",
        "alarm" => "\u{ea8f}",
        "timer" => "\u{e916}",
        "minimize" => "\u{e921}",
        "up" => "\u{e70e}",
        "down" => "\u{e70d}",
        "panel" => "\u{e8a1}",
        "check" => "\u{e73e}",
        "left" => "\u{e76b}",
        "right" => "\u{e76c}",
        "cut" => "\u{e8c6}",
        "paste" => "\u{e77f}",
        "undo" => "\u{e7a7}",
        "info" => "\u{e946}",
        "archive" => "\u{e7b8}",
        _ => return None,
    })
}

#[derive(Clone)]
pub enum MenuTileTarget {
    Command(usize),
    Submenu(Vec<MenuEntry>),
}

#[derive(Clone)]
pub struct MenuTile {
    pub label: String,
    pub icon: &'static str,
    pub danger: bool,
    pub target: MenuTileTarget,
}

impl MenuTile {
    pub fn command(id: usize, icon: &'static str, label: impl Into<String>) -> Self {
        let danger = matches!(icon, "unpin" | "close" | "delete");
        Self {
            label: label.into(),
            icon,
            danger,
            target: MenuTileTarget::Command(id),
        }
    }

    pub fn submenu(icon: &'static str, label: impl Into<String>, items: Vec<MenuEntry>) -> Self {
        Self {
            label: label.into(),
            icon,
            danger: false,
            target: MenuTileTarget::Submenu(items),
        }
    }
}

#[derive(Clone)]
pub enum MenuEntry {
    Action {
        id: usize,
        label: String,
        checked: bool,
        danger: bool,
        accent: bool,
        disabled: bool,
        swatch: Option<String>,
        tone: u8,
        icon: Option<&'static str>,
    },
    Separator,
    Header(String),
    Submenu {
        label: String,
        icon: Option<&'static str>,
        items: Vec<MenuEntry>,
    },
    Identity {
        title: String,
        subtitle: String,
        bitmap: Option<ID2D1Bitmap1>,
    },
    Tiles(Vec<MenuTile>),
}

impl MenuEntry {
    pub fn action(id: usize, label: impl Into<String>) -> Self {
        Self::Action {
            id,
            label: label.into(),
            checked: false,
            danger: false,
            accent: false,
            disabled: false,
            swatch: None,
            tone: 0,
            icon: None,
        }
    }

    pub fn action_icon(id: usize, label: impl Into<String>, icon: &'static str) -> Self {
        Self::action(id, label).with_icon(icon)
    }

    pub fn checked(id: usize, label: impl Into<String>, checked: bool) -> Self {
        Self::Action {
            id,
            label: label.into(),
            checked,
            danger: false,
            accent: false,
            disabled: false,
            swatch: None,
            tone: 0,
            icon: None,
        }
    }

    #[allow(dead_code)]
    pub fn checked_icon(
        id: usize,
        label: impl Into<String>,
        checked: bool,
        icon: &'static str,
    ) -> Self {
        Self::checked(id, label, checked).with_icon(icon)
    }

    pub fn checked_swatch(
        id: usize,
        label: impl Into<String>,
        checked: bool,
        swatch: Option<&str>,
    ) -> Self {
        Self::Action {
            id,
            label: label.into(),
            checked,
            danger: false,
            accent: false,
            disabled: false,
            swatch: swatch.filter(|s| !s.trim().is_empty()).map(str::to_string),
            tone: 0,
            icon: None,
        }
    }

    #[allow(dead_code)]
    pub fn accent(id: usize, label: impl Into<String>) -> Self {
        Self::Action {
            id,
            label: label.into(),
            checked: false,
            danger: false,
            accent: true,
            disabled: false,
            swatch: None,
            tone: 0,
            icon: None,
        }
    }

    pub fn yellow(id: usize, label: impl Into<String>) -> Self {
        Self::Action {
            id,
            label: label.into(),
            checked: false,
            danger: false,
            accent: true,
            disabled: false,
            swatch: None,
            tone: 1,
            icon: None,
        }
    }

    pub fn red(id: usize, label: impl Into<String>) -> Self {
        Self::Action {
            id,
            label: label.into(),
            checked: false,
            danger: false,
            accent: true,
            disabled: false,
            swatch: None,
            tone: 2,
            icon: None,
        }
    }

    pub fn danger(id: usize, label: impl Into<String>) -> Self {
        Self::Action {
            id,
            label: label.into(),
            checked: false,
            danger: true,
            accent: false,
            disabled: false,
            swatch: None,
            tone: 0,
            icon: None,
        }
    }

    pub fn danger_icon(id: usize, label: impl Into<String>, icon: &'static str) -> Self {
        Self::danger(id, label).with_icon(icon)
    }

    pub fn submenu(label: impl Into<String>, items: Vec<MenuEntry>) -> Self {
        Self::Submenu {
            label: label.into(),
            icon: None,
            items,
        }
    }

    pub fn submenu_icon(
        label: impl Into<String>,
        icon: &'static str,
        items: Vec<MenuEntry>,
    ) -> Self {
        Self::Submenu {
            label: label.into(),
            icon: Some(icon),
            items,
        }
    }

    pub fn identity(
        title: impl Into<String>,
        subtitle: impl Into<String>,
        bitmap: Option<ID2D1Bitmap1>,
    ) -> Self {
        Self::Identity {
            title: title.into(),
            subtitle: subtitle.into(),
            bitmap,
        }
    }

    pub fn tiles(tiles: Vec<MenuTile>) -> Self {
        Self::Tiles(tiles)
    }

    pub fn header(label: impl Into<String>) -> Self {
        Self::Header(label.into())
    }

    pub fn separator() -> Self {
        Self::Separator
    }

    pub fn with_icon(mut self, ico: &'static str) -> Self {
        match &mut self {
            Self::Action { icon, .. } | Self::Submenu { icon, .. } => *icon = Some(ico),
            _ => {}
        }
        self
    }
}

/// Deduplica separadores iniciales, consecutivos y finales como en `dock_menu.py`.
fn normalize_entries(raw: &[MenuEntry]) -> Vec<MenuEntry> {
    let mut out = Vec::with_capacity(raw.len());
    for entry in raw {
        if matches!(entry, MenuEntry::Separator)
            && (out.is_empty() || matches!(out.last(), Some(MenuEntry::Separator)))
        {
            continue;
        }
        out.push(entry.clone());
    }
    while matches!(out.last(), Some(MenuEntry::Separator)) {
        out.pop();
    }
    out
}

#[derive(Clone)]
struct RowGeom {
    index: usize,
    y1: f32,
    y2: f32,
    is_interactive: bool,
    tile_bounds: Vec<(f32, f32)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct HitTarget {
    row: usize,
    tile: Option<usize>,
}

struct MenuPopup {
    hwnd: HWND,
    surface: WindowSurface,
    brush: ID2D1SolidColorBrush,
    item_fmt: IDWriteTextFormat,
    header_fmt: IDWriteTextFormat,
    title_fmt: IDWriteTextFormat,
    small_fmt: IDWriteTextFormat,
    small_center_fmt: IDWriteTextFormat,
    shortcut_fmt: IDWriteTextFormat,
    symbol_16_fmt: IDWriteTextFormat,
    symbol_22_fmt: IDWriteTextFormat,
    symbol_11_fmt: IDWriteTextFormat,
    symbol_24_fmt: IDWriteTextFormat,
    entries: Vec<MenuEntry>,
    rows: Vec<RowGeom>,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    draw_scale: f32,
    corner_radius: f32,
    is_submenu: bool,
    has_gutter: bool,
    has_swatches: bool,
    submenu_side_left: bool,
    hovered: Option<HitTarget>,
    open_sub: Option<HitTarget>,
    theme: MenuTheme,
}

impl Drop for MenuPopup {
    fn drop(&mut self) {
        if !self.hwnd.0.is_null() {
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

fn compute_popup_layout(
    entries: &[MenuEntry],
    is_submenu: bool,
    scale: f32,
    compact_ratio: f32,
) -> (i32, i32, f32, Vec<RowGeom>) {
    let cr = compact_ratio.clamp(0.62, 1.0);
    let draw_scale = scale * (cr / 0.82).min(1.0);
    let max_chars = entries
        .iter()
        .map(|e| match e {
            MenuEntry::Action { label, .. } | MenuEntry::Submenu { label, .. } => {
                label.chars().count()
            }
            MenuEntry::Header(t) => t.chars().count(),
            _ => 0,
        })
        .max()
        .unwrap_or(18);
    let w = if is_submenu {
        ((max_chars as f32 * 7.8 + 82.0) * draw_scale)
            .clamp(224.0 * draw_scale, 390.0 * draw_scale)
            .round() as i32
    } else {
        let auto_w = ((max_chars as f32 * 7.5 + 88.0) * draw_scale).round();
        (324.0 * draw_scale.max(1.0))
            .max(auto_w)
            .min(410.0 * draw_scale.max(1.0))
            .round() as i32
    };

    let mut rows = Vec::with_capacity(entries.len());
    let mut y = 8.0f32;
    for (idx, entry) in entries.iter().enumerate() {
        let rh = match entry {
            MenuEntry::Identity { .. } => 49.0,
            MenuEntry::Tiles(_) => 72.0,
            MenuEntry::Header(_) => 25.0,
            MenuEntry::Separator => 11.0,
            MenuEntry::Action { .. } | MenuEntry::Submenu { .. } => 33.0,
        };
        let top = (y * scale * cr).round();
        let bottom = ((y + rh) * scale * cr).round();
        let (is_interactive, tile_bounds, eff_bottom) = match entry {
            MenuEntry::Action { disabled, .. } => (!disabled, Vec::new(), bottom),
            MenuEntry::Submenu { .. } => (true, Vec::new(), bottom),
            MenuEntry::Tiles(tiles) if !tiles.is_empty() => {
                let gap = (6.0 * draw_scale).round();
                let margin = (12.0 * draw_scale).round();
                let n = tiles.len() as f32;
                let step = (w as f32 - 2.0 * margin + gap) / n;
                let mut bounds = Vec::with_capacity(tiles.len());
                for i in 0..tiles.len() {
                    let x1 = margin + (i as f32 * step).round();
                    let x2 = margin + ((i as f32 + 1.0) * step).round() - gap;
                    bounds.push((x1, x2));
                }
                (true, bounds, bottom - (6.0 * scale * cr).round())
            }
            _ => (false, Vec::new(), bottom),
        };
        rows.push(RowGeom {
            index: idx,
            y1: top,
            y2: eff_bottom,
            is_interactive,
            tile_bounds,
        });
        y += rh;
    }
    let total_h = ((y + 8.0) * scale * cr).round() as i32;
    (w, total_h, draw_scale, rows)
}

fn pick_symbol_font(gfx: &GfxContext, px: f32) -> Result<IDWriteTextFormat, String> {
    let fmt = gfx
        .create_text_format("Segoe Fluent Icons", px, false, false)
        .or_else(|_| gfx.create_text_format("Segoe MDL2 Assets", px, false, false))
        .or_else(|_| gfx.create_text_format("Segoe UI Symbol", px, false, false))?;
    unsafe {
        let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
        let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
    }
    Ok(fmt)
}

fn truncate_to_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut s: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    s.push('…');
    s
}

impl MenuPopup {
    #[allow(clippy::too_many_arguments)]
    fn create(
        gfx: &GfxContext,
        raw_entries: Vec<MenuEntry>,
        anchor_x: i32,
        anchor_y: i32,
        parent_rect: Option<RECT>,
        scale: f32,
        theme: MenuTheme,
    ) -> Result<Self, String> {
        register_menu_class()?;
        let entries = normalize_entries(&raw_entries);
        let is_submenu = parent_rect.is_some();

        let mon = work_rect_at(POINT {
            x: anchor_x,
            y: anchor_y,
        });
        let margin = 8;
        let max_h = ((mon.bottom - mon.top) - 20).max(160);

        let (mut w, mut h, mut draw_scale, mut rows) =
            compute_popup_layout(&entries, is_submenu, scale, 1.0);
        if h > max_h {
            let ratio = (max_h as f32 / h as f32).clamp(0.62, 1.0);
            let res = compute_popup_layout(&entries, is_submenu, scale, ratio);
            w = res.0;
            h = res.1;
            draw_scale = res.2;
            rows = res.3;
        }
        let corner_radius = (18.0 * draw_scale).round();

        let (x, y) = if let Some(pr) = parent_rect {
            let overlap = (4.0 * scale).round() as i32;
            let x_right = pr.right - overlap;
            let x_left = pr.left - w + overlap;
            let rx = if x_right + w <= mon.right - margin {
                x_right
            } else if x_left >= mon.left + margin {
                x_left
            } else {
                (mon.right - w - margin).max(mon.left + margin)
            };
            let ry = anchor_y.clamp(
                mon.top + margin,
                (mon.bottom - h - margin).max(mon.top + margin),
            );
            (rx, ry)
        } else {
            let rx = anchor_x.clamp(
                mon.left + margin,
                (mon.right - w - margin).max(mon.left + margin),
            );
            let mut ry = if anchor_y + h > mon.bottom - margin {
                anchor_y - h
            } else {
                anchor_y
            };
            ry = ry.clamp(
                mon.top + margin,
                (mon.bottom - h - margin).max(mon.top + margin),
            );
            (rx, ry)
        };

        let hinst =
            unsafe { GetModuleHandleW(None) }.map_err(|e| format!("GetModuleHandleW: {e}"))?;
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                MENU_CLASS,
                PCWSTR::null(),
                WS_POPUP,
                x,
                y,
                w,
                h,
                None,
                None,
                Some(hinst.into()),
                None,
            )
        }
        .map_err(|e| format!("CreateWindowExW(menu): {e}"))?;

        let surface = gfx.create_window_surface(hwnd, w as u32, h as u32)?;
        let brush = unsafe {
            surface.d2d_ctx.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: 1.0,
                },
                None,
            )
        }
        .map_err(|e| format!("CreateSolidColorBrush(menu): {e}"))?;

        let s = draw_scale;
        let item_fmt = gfx.create_text_format("Segoe UI", 13.0 * s, false, false)?;
        unsafe {
            let _ = item_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let _ = item_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = item_fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        }
        let header_fmt = gfx.create_text_format("Segoe UI", 11.2 * s, true, false)?;
        unsafe {
            let _ = header_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let _ = header_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = header_fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        }
        let title_fmt = gfx.create_text_format("Segoe UI", 16.0 * s, true, false)?;
        unsafe {
            let _ = title_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let _ = title_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = title_fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        }
        let small_fmt = gfx.create_text_format("Segoe UI", 11.5 * s, false, false)?;
        unsafe {
            let _ = small_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let _ = small_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = small_fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        }
        let small_center_fmt = gfx.create_text_format("Segoe UI", 11.2 * s, false, false)?;
        unsafe {
            let _ = small_center_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = small_center_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = small_center_fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        }
        let shortcut_fmt = gfx.create_text_format("Segoe UI", 11.5 * s, false, false)?;
        unsafe {
            let _ = shortcut_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING);
            let _ = shortcut_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = shortcut_fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        }

        let symbol_16_fmt = pick_symbol_font(gfx, 15.5 * s)?;
        let symbol_22_fmt = pick_symbol_font(gfx, 21.0 * s)?;
        let symbol_11_fmt = pick_symbol_font(gfx, 10.5 * s)?;
        let symbol_24_fmt = pick_symbol_font(gfx, 23.0 * s)?;

        let has_gutter = !is_submenu
            || entries.iter().any(|e| match e {
                MenuEntry::Action { checked, icon, .. } => *checked || icon.is_some(),
                MenuEntry::Submenu { icon, .. } => icon.is_some(),
                _ => false,
            });
        let has_swatches = entries.iter().any(|e| {
            matches!(
                e,
                MenuEntry::Action {
                    swatch: Some(_),
                    ..
                }
            )
        });

        set_native_blur(hwnd, true, Some((w, h, corner_radius as i32)));

        let mut popup = Self {
            hwnd,
            surface,
            brush,
            item_fmt,
            header_fmt,
            title_fmt,
            small_fmt,
            small_center_fmt,
            shortcut_fmt,
            symbol_16_fmt,
            symbol_22_fmt,
            symbol_11_fmt,
            symbol_24_fmt,
            entries,
            rows,
            x,
            y,
            w,
            h,
            draw_scale,
            corner_radius,
            is_submenu,
            has_gutter,
            has_swatches,
            submenu_side_left: false,
            hovered: None,
            open_sub: None,
            theme,
        };
        popup.render()?;
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        Ok(popup)
    }

    fn rect(&self) -> RECT {
        RECT {
            left: self.x,
            top: self.y,
            right: self.x + self.w,
            bottom: self.y + self.h,
        }
    }

    fn contains(&self, sx: i32, sy: i32) -> bool {
        sx >= self.x && sx < self.x + self.w && sy >= self.y && sy < self.y + self.h
    }

    fn hit_test_local(&self, lx: f32, ly: f32) -> Option<HitTarget> {
        if lx < 0.0 || lx > self.w as f32 {
            return None;
        }
        for r in &self.rows {
            if r.is_interactive && ly >= r.y1 && ly < r.y2 {
                if !r.tile_bounds.is_empty() {
                    for (ti, (x1, x2)) in r.tile_bounds.iter().enumerate() {
                        if lx >= *x1 && lx < *x2 {
                            return Some(HitTarget {
                                row: r.index,
                                tile: Some(ti),
                            });
                        }
                    }
                    return None;
                }
                return Some(HitTarget {
                    row: r.index,
                    tile: None,
                });
            }
        }
        None
    }

    fn draw_symbol(
        &self,
        key: &str,
        cx: f32,
        cy: f32,
        fmt: &IDWriteTextFormat,
        c: (u8, u8, u8, u8),
    ) {
        let Some(ch) = menu_glyph(key) else {
            return;
        };
        let half = 18.0 * self.draw_scale;
        let rect = D2D_RECT_F {
            left: cx - half,
            top: cy - half,
            right: cx + half,
            bottom: cy + half,
        };
        set_rgba(&self.brush, c.0, c.1, c.2, c.3);
        let u16s: Vec<u16> = ch.encode_utf16().collect();
        unsafe {
            self.surface.d2d_ctx.DrawText(
                &u16s,
                fmt,
                &rect,
                &self.brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }

    fn render(&mut self) -> Result<(), String> {
        let s = self.draw_scale;
        let pal = self.theme.palette();
        let pad = (18.0 * s).round();
        let ctx = &self.surface.d2d_ctx;
        let card = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: 1.0,
                top: 1.0,
                right: self.w as f32 - 1.5,
                bottom: self.h as f32 - 1.5,
            },
            radiusX: self.corner_radius,
            radiusY: self.corner_radius,
        };

        self.surface.begin_draw();

        // Fondo unificado DockMenu (Negro o Porcelana) con blur nativo subyacente
        set_rgba(&self.brush, pal.bg.0, pal.bg.1, pal.bg.2, pal.bg.3);
        unsafe {
            ctx.FillRoundedRectangle(&card, &self.brush);
        }
        set_rgba(
            &self.brush,
            pal.border.0,
            pal.border.1,
            pal.border.2,
            pal.border.3,
        );
        unsafe {
            ctx.DrawRoundedRectangle(&card, &self.brush, 1.0, None);
        }

        let _ = self.is_submenu;
        for row in &self.rows {
            let mid = 0.5 * (row.y1 + row.y2);
            let entry = &self.entries[row.index];
            match entry {
                MenuEntry::Separator => {
                    set_rgba(
                        &self.brush,
                        pal.divider.0,
                        pal.divider.1,
                        pal.divider.2,
                        pal.divider.3,
                    );
                    unsafe {
                        ctx.DrawLine(
                            Vector2 { x: pad, y: mid },
                            Vector2 {
                                x: self.w as f32 - pad,
                                y: mid,
                            },
                            &self.brush,
                            1.0,
                            None,
                        );
                    }
                }
                MenuEntry::Identity {
                    title,
                    subtitle,
                    bitmap,
                } => {
                    let side = (36.0 * s).min((row.y2 - row.y1 - 2.0).max(20.0));
                    if let Some(bmp) = bitmap {
                        let dst = D2D_RECT_F {
                            left: pad,
                            top: mid - side * 0.5,
                            right: pad + side,
                            bottom: mid + side * 0.5,
                        };
                        unsafe {
                            ctx.DrawBitmap(
                                bmp,
                                Some(&dst),
                                1.0,
                                D2D1_INTERPOLATION_MODE_MULTI_SAMPLE_LINEAR,
                                None,
                                None,
                            );
                        }
                    } else {
                        self.draw_symbol(
                            "icons",
                            pad + side * 0.5,
                            mid,
                            &self.symbol_24_fmt,
                            pal.muted,
                        );
                    }
                    let tx = pad + side + 12.0 * s;
                    let max_chars = (((self.w as f32 - tx - pad) / (9.0 * s)).max(8.0)) as usize;
                    let fitted = truncate_to_chars(title, max_chars);
                    let tr = D2D_RECT_F {
                        left: tx,
                        top: mid - 20.0 * s,
                        right: self.w as f32 - pad,
                        bottom: mid + 2.0 * s,
                    };
                    set_rgba(&self.brush, pal.fg.0, pal.fg.1, pal.fg.2, pal.fg.3);
                    let tu16: Vec<u16> = fitted.encode_utf16().collect();
                    unsafe {
                        ctx.DrawText(
                            &tu16,
                            &self.title_fmt,
                            &tr,
                            &self.brush,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
                    }
                    let sr = D2D_RECT_F {
                        left: tx,
                        top: mid + 2.0 * s,
                        right: self.w as f32 - pad,
                        bottom: mid + 20.0 * s,
                    };
                    set_rgba(
                        &self.brush,
                        pal.muted.0,
                        pal.muted.1,
                        pal.muted.2,
                        pal.muted.3,
                    );
                    let su16: Vec<u16> = subtitle.encode_utf16().collect();
                    unsafe {
                        ctx.DrawText(
                            &su16,
                            &self.small_fmt,
                            &sr,
                            &self.brush,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
                    }
                }
                MenuEntry::Tiles(tiles) => {
                    for (ti, tile) in tiles.iter().enumerate() {
                        let Some(&(x1, x2)) = row.tile_bounds.get(ti) else {
                            continue;
                        };
                        let tgt = HitTarget {
                            row: row.index,
                            tile: Some(ti),
                        };
                        let active = self.hovered == Some(tgt) || self.open_sub == Some(tgt);
                        let fill = if active {
                            if tile.danger {
                                pal.danger_hover
                            } else {
                                pal.hover
                            }
                        } else {
                            pal.tile
                        };
                        let rr = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: x1,
                                top: row.y1,
                                right: x2,
                                bottom: row.y2,
                            },
                            radiusX: 10.0 * s,
                            radiusY: 10.0 * s,
                        };
                        set_rgba(&self.brush, fill.0, fill.1, fill.2, fill.3);
                        unsafe {
                            ctx.FillRoundedRectangle(&rr, &self.brush);
                        }
                        let col = if active {
                            if tile.danger {
                                pal.red
                            } else {
                                pal.accent
                            }
                        } else {
                            pal.fg
                        };
                        let cx = 0.5 * (x1 + x2);
                        self.draw_symbol(tile.icon, cx, mid - 10.0 * s, &self.symbol_22_fmt, col);
                        let lr = D2D_RECT_F {
                            left: x1 + 2.0 * s,
                            top: mid + 4.0 * s,
                            right: x2 - 2.0 * s,
                            bottom: row.y2 - 2.0 * s,
                        };
                        set_rgba(&self.brush, col.0, col.1, col.2, col.3);
                        let lu16: Vec<u16> = tile.label.encode_utf16().collect();
                        unsafe {
                            ctx.DrawText(
                                &lu16,
                                &self.small_center_fmt,
                                &lr,
                                &self.brush,
                                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                                DWRITE_MEASURING_MODE_NATURAL,
                            );
                        }
                    }
                }
                MenuEntry::Header(title) => {
                    let r = D2D_RECT_F {
                        left: pad,
                        top: row.y1,
                        right: self.w as f32 - pad,
                        bottom: row.y2,
                    };
                    set_rgba(
                        &self.brush,
                        pal.muted.0,
                        pal.muted.1,
                        pal.muted.2,
                        pal.muted.3,
                    );
                    let u16s: Vec<u16> = title.encode_utf16().collect();
                    unsafe {
                        ctx.DrawText(
                            &u16s,
                            &self.header_fmt,
                            &r,
                            &self.brush,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
                    }
                }
                MenuEntry::Action {
                    label,
                    checked,
                    danger,
                    accent,
                    disabled,
                    swatch,
                    tone,
                    icon,
                    ..
                } => {
                    let tgt = HitTarget {
                        row: row.index,
                        tile: None,
                    };
                    let active = self.hovered == Some(tgt) && !disabled;
                    if active {
                        let hr = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: 8.0 * s,
                                top: row.y1,
                                right: self.w as f32 - 8.0 * s,
                                bottom: row.y2 - 1.0,
                            },
                            radiusX: 8.0 * s,
                            radiusY: 8.0 * s,
                        };
                        let hf = if *danger { pal.danger_hover } else { pal.hover };
                        set_rgba(&self.brush, hf.0, hf.1, hf.2, hf.3);
                        unsafe {
                            ctx.FillRoundedRectangle(&hr, &self.brush);
                        }
                    }

                    let mut text_color = if *disabled {
                        (pal.muted.0, pal.muted.1, pal.muted.2, 130)
                    } else if *danger {
                        pal.red
                    } else if active {
                        pal.accent
                    } else {
                        pal.fg
                    };
                    if !disabled && (*tone == 1 || *tone == 2 || (active && *accent)) {
                        if *tone == 1 {
                            text_color = pal.yellow;
                        } else if *tone == 2 {
                            text_color = pal.red;
                        } else if active && *accent {
                            text_color = pal.accent;
                        }
                    }

                    let mut x = pad;
                    if self.has_gutter {
                        if *checked {
                            self.draw_symbol(
                                "check",
                                pad + 8.0 * s,
                                mid,
                                &self.symbol_16_fmt,
                                text_color,
                            );
                        } else if let Some(ico) = icon {
                            self.draw_symbol(
                                ico,
                                pad + 8.0 * s,
                                mid,
                                &self.symbol_16_fmt,
                                text_color,
                            );
                        }
                        x += 32.0 * s;
                    }
                    if self.has_swatches {
                        if let Some(hex) = swatch.as_deref() {
                            let (sr, sg, sb) = parse_hex_rgb(hex);
                            let el = D2D1_ELLIPSE {
                                point: Vector2 {
                                    x: x + 6.5 * s,
                                    y: mid,
                                },
                                radiusX: 6.0 * s,
                                radiusY: 6.0 * s,
                            };
                            set_rgba(&self.brush, sr, sg, sb, 255);
                            unsafe {
                                ctx.FillEllipse(&el, &self.brush);
                            }
                            set_rgba(
                                &self.brush,
                                pal.divider.0,
                                pal.divider.1,
                                pal.divider.2,
                                pal.divider.3,
                            );
                            unsafe {
                                ctx.DrawEllipse(&el, &self.brush, 1.0, None);
                            }
                        }
                        x += 23.0 * s;
                    }

                    let (main_lbl, shortcut) = match label.split_once('\t') {
                        Some((l, sc)) => (l, Some(sc)),
                        None => (label.as_str(), None),
                    };
                    let mut right = self.w as f32 - pad;
                    if let Some(sc) = shortcut {
                        let sc_w = (sc.chars().count() as f32 * 7.2 + 8.0) * s;
                        let scr = D2D_RECT_F {
                            left: right - sc_w,
                            top: row.y1,
                            right,
                            bottom: row.y2,
                        };
                        set_rgba(
                            &self.brush,
                            pal.muted.0,
                            pal.muted.1,
                            pal.muted.2,
                            pal.muted.3,
                        );
                        let su16: Vec<u16> = sc.encode_utf16().collect();
                        unsafe {
                            ctx.DrawText(
                                &su16,
                                &self.shortcut_fmt,
                                &scr,
                                &self.brush,
                                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                                DWRITE_MEASURING_MODE_NATURAL,
                            );
                        }
                        right -= sc_w + 10.0 * s;
                    }
                    let tr = D2D_RECT_F {
                        left: x,
                        top: row.y1,
                        right: right.max(x + 20.0),
                        bottom: row.y2,
                    };
                    set_rgba(
                        &self.brush,
                        text_color.0,
                        text_color.1,
                        text_color.2,
                        text_color.3,
                    );
                    let u16s: Vec<u16> = main_lbl.encode_utf16().collect();
                    unsafe {
                        ctx.DrawText(
                            &u16s,
                            &self.item_fmt,
                            &tr,
                            &self.brush,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
                    }
                }
                MenuEntry::Submenu { label, icon, .. } => {
                    let tgt = HitTarget {
                        row: row.index,
                        tile: None,
                    };
                    let active = self.hovered == Some(tgt) || self.open_sub == Some(tgt);
                    if active {
                        let hr = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: 8.0 * s,
                                top: row.y1,
                                right: self.w as f32 - 8.0 * s,
                                bottom: row.y2 - 1.0,
                            },
                            radiusX: 8.0 * s,
                            radiusY: 8.0 * s,
                        };
                        set_rgba(
                            &self.brush,
                            pal.hover.0,
                            pal.hover.1,
                            pal.hover.2,
                            pal.hover.3,
                        );
                        unsafe {
                            ctx.FillRoundedRectangle(&hr, &self.brush);
                        }
                    }

                    let col = if active { pal.accent } else { pal.fg };
                    let mut x = pad;
                    if self.has_gutter {
                        if let Some(ico) = icon {
                            self.draw_symbol(ico, pad + 8.0 * s, mid, &self.symbol_16_fmt, col);
                        }
                        x += 32.0 * s;
                    }
                    if self.has_swatches {
                        x += 23.0 * s;
                    }

                    let chev_key = if self.open_sub == Some(tgt) && self.submenu_side_left {
                        "left"
                    } else {
                        "right"
                    };
                    let chev_col = if active { col } else { pal.muted };
                    self.draw_symbol(
                        chev_key,
                        self.w as f32 - pad - 6.0 * s,
                        mid,
                        &self.symbol_11_fmt,
                        chev_col,
                    );

                    let tr = D2D_RECT_F {
                        left: x,
                        top: row.y1,
                        right: (self.w as f32 - pad - 22.0 * s).max(x + 20.0),
                        bottom: row.y2,
                    };
                    set_rgba(&self.brush, col.0, col.1, col.2, col.3);
                    let u16s: Vec<u16> = label.encode_utf16().collect();
                    unsafe {
                        ctx.DrawText(
                            &u16s,
                            &self.item_fmt,
                            &tr,
                            &self.brush,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
                    }
                }
            }
        }

        let _ = self.surface.end_draw_and_present()?;
        Ok(())
    }
}

/// Muestra un menú contextual unificado (`black` o `porcelain`) con submenús en cascada.
pub fn show_dock_menu(
    gfx: &GfxContext,
    owner_hwnd: HWND,
    screen_pt: POINT,
    entries: &[MenuEntry],
    theme: MenuTheme,
) -> Option<usize> {
    if entries.is_empty() {
        return None;
    }
    let _menu_guard = MenuActiveGuard::new();
    let dpi = unsafe { GetDpiForSystem() };
    let scale = (f32::from(dpi as u16) / 96.0).max(1.0);

    let root = MenuPopup::create(
        gfx,
        entries.to_vec(),
        screen_pt.x,
        screen_pt.y,
        None,
        scale,
        theme,
    )
    .ok()?;
    let root_hwnd = root.hwnd;
    let mut stack: Vec<MenuPopup> = vec![root];

    unsafe {
        let _ = SetTimer(Some(root_hwnd), TIMER_MENU_POLL_ID, 16, None);
    }

    let opened_at = Instant::now();
    let mut prev_lbtn = (unsafe { GetAsyncKeyState(0x01) } as u16 & 0x8000) != 0;
    let mut prev_rbtn = (unsafe { GetAsyncKeyState(0x02) } as u16 & 0x8000) != 0;
    let mut prev_esc = (unsafe { GetAsyncKeyState(0x1B) } as u16 & 0x8000) != 0;
    let mut result: Option<usize> = None;

    let mut msg = Default::default();
    loop {
        let ret = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        if ret.0 <= 0 {
            break;
        }
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        if msg.message == WM_TIMER && msg.hwnd == root_hwnd && msg.wParam.0 == TIMER_MENU_POLL_ID {
            let esc_down = (unsafe { GetAsyncKeyState(0x1B) } as u16 & 0x8000) != 0;
            if esc_down && !prev_esc {
                break;
            }
            prev_esc = esc_down;

            let mut cur_pt = POINT::default();
            let has_pt = unsafe { GetCursorPos(&mut cur_pt) }.is_ok();

            let mut hit_depth: Option<usize> = None;
            let mut hit_tgt: Option<HitTarget> = None;
            if has_pt {
                for (d, pop) in stack.iter().enumerate().rev() {
                    if pop.contains(cur_pt.x, cur_pt.y) {
                        hit_depth = Some(d);
                        let lx = (cur_pt.x - pop.x) as f32;
                        let ly = (cur_pt.y - pop.y) as f32;
                        hit_tgt = pop.hit_test_local(lx, ly);
                        break;
                    }
                }
            }

            if let Some(d) = hit_depth {
                if stack[d].hovered != hit_tgt {
                    stack[d].hovered = hit_tgt;
                    let _ = stack[d].render();
                }
                if let Some(tgt) = hit_tgt {
                    let sub_open = match (&stack[d].entries[tgt.row], tgt.tile) {
                        (MenuEntry::Submenu { items, .. }, None) => Some(items.clone()),
                        (MenuEntry::Tiles(tiles), Some(ti)) => match tiles.get(ti) {
                            Some(MenuTile {
                                target: MenuTileTarget::Submenu(items),
                                ..
                            }) => Some(items.clone()),
                            _ => None,
                        },
                        _ => None,
                    };
                    if let Some(items) = sub_open {
                        if stack[d].open_sub != Some(tgt) {
                            stack.truncate(d + 1);
                            stack[d].open_sub = Some(tgt);
                            let pr = stack[d].rect();
                            let row_y = stack[d]
                                .rows
                                .iter()
                                .find(|rg| rg.index == tgt.row)
                                .map(|rg| stack[d].y + rg.y1.round() as i32)
                                .unwrap_or(stack[d].y);
                            if let Ok(child) = MenuPopup::create(
                                gfx,
                                items,
                                pr.right,
                                row_y,
                                Some(pr),
                                scale,
                                theme,
                            ) {
                                stack[d].submenu_side_left = child.x < pr.left;
                                let _ = stack[d].render();
                                stack.push(child);
                            } else {
                                let _ = stack[d].render();
                            }
                        }
                    } else if stack[d].open_sub.is_some() {
                        stack.truncate(d + 1);
                        stack[d].open_sub = None;
                        stack[d].submenu_side_left = false;
                        let _ = stack[d].render();
                    }
                }
            } else {
                for pop in &mut stack {
                    if pop.hovered.is_some() {
                        pop.hovered = None;
                        let _ = pop.render();
                    }
                }
            }

            let lbtn = (unsafe { GetAsyncKeyState(0x01) } as u16 & 0x8000) != 0;
            let rbtn = (unsafe { GetAsyncKeyState(0x02) } as u16 & 0x8000) != 0;
            let just_pressed_l = lbtn && !prev_lbtn;
            let just_pressed_r = rbtn && !prev_rbtn && opened_at.elapsed().as_millis() > 120;
            prev_lbtn = lbtn;
            prev_rbtn = rbtn;

            if just_pressed_l || just_pressed_r {
                if let Some(d) = hit_depth {
                    if let Some(tgt) = hit_tgt {
                        match (&stack[d].entries[tgt.row], tgt.tile) {
                            (MenuEntry::Action { id, disabled, .. }, None) if !disabled => {
                                result = Some(*id);
                                break;
                            }
                            (MenuEntry::Tiles(tiles), Some(ti)) => {
                                if let Some(MenuTile {
                                    target: MenuTileTarget::Command(id),
                                    ..
                                }) = tiles.get(ti)
                                {
                                    result = Some(*id);
                                    break;
                                }
                            }
                            _ => {}
                        }
                    }
                } else {
                    break;
                }
            }
        }
        let _ = owner_hwnd;
    }

    unsafe {
        let _ = KillTimer(Some(root_hwnd), TIMER_MENU_POLL_ID);
    }
    drop(stack);
    result
}

/// Alias compatible para puntos de llamada que aún no pasan `MenuTheme`.
pub fn show_context_menu(
    gfx: &GfxContext,
    owner_hwnd: HWND,
    screen_pt: POINT,
    entries: &[MenuEntry],
    _bg_opacity: f32,
) -> Option<usize> {
    show_dock_menu(gfx, owner_hwnd, screen_pt, entries, MenuTheme::Black)
}

/// Diálogo modal nativo de texto (Direct2D + Win32) tematizado según `MenuTheme`.
pub fn prompt_text_modal(
    gfx: &GfxContext,
    owner_hwnd: HWND,
    title: &str,
    prompt: &str,
    initial: &str,
    theme: MenuTheme,
) -> Option<String> {
    let _menu_guard = MenuActiveGuard::new();
    if register_prompt_class().is_err() {
        return None;
    }
    let dpi = unsafe { GetDpiForSystem() };
    let s = (f32::from(dpi as u16) / 96.0).max(1.0);
    let w = (368.0 * s).round() as i32;
    let h = (156.0 * s).round() as i32;

    let mut anchor = POINT { x: 0, y: 0 };
    let _ = unsafe { GetCursorPos(&mut anchor) };
    let mon = work_rect_at(anchor);
    let x = mon.left + ((mon.right - mon.left) - w) / 2;
    let y = mon.top + ((mon.bottom - mon.top) - h) / 2;

    let mut state = Box::new(PromptState {
        buf: initial.to_string(),
        select_all: !initial.is_empty(),
        done: false,
        accepted: false,
        dirty: true,
        w,
        h,
        s,
        cancel_rect: D2D_RECT_F {
            left: w as f32 - 202.0 * s,
            top: h as f32 - 48.0 * s,
            right: w as f32 - 114.0 * s,
            bottom: h as f32 - 16.0 * s,
        },
        ok_rect: D2D_RECT_F {
            left: w as f32 - 104.0 * s,
            top: h as f32 - 48.0 * s,
            right: w as f32 - 18.0 * s,
            bottom: h as f32 - 16.0 * s,
        },
    });

    let hinst = unsafe { GetModuleHandleW(None) }.ok()?;
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            PROMPT_CLASS,
            PCWSTR::null(),
            WS_POPUP,
            x,
            y,
            w,
            h,
            Some(owner_hwnd),
            None,
            Some(hinst.into()),
            Some((&mut *state as *mut PromptState).cast::<c_void>()),
        )
    }
    .ok()?;

    let Ok(surface) = gfx.create_window_surface(hwnd, w as u32, h as u32) else {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        return None;
    };
    let Ok(brush) = (unsafe {
        surface.d2d_ctx.CreateSolidColorBrush(
            &D2D1_COLOR_F {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 1.0,
            },
            None,
        )
    }) else {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        return None;
    };
    let Ok(title_fmt) = gfx.create_text_format("Segoe UI", 14.5 * s, true, false) else {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        return None;
    };
    let Ok(body_fmt) = gfx.create_text_format("Segoe UI", 12.0 * s, false, false) else {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        return None;
    };
    let Ok(btn_fmt) = gfx.create_text_format("Segoe UI", 12.5 * s, true, false) else {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        return None;
    };
    unsafe {
        let _ = title_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let _ = body_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let _ = btn_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
        let _ = btn_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let _ = body_fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
    }

    set_native_blur(hwnd, true, Some((w, h, (16.0 * s).round() as i32)));
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(Some(hwnd));
    }

    let pal = theme.palette();
    let render_prompt = |st: &PromptState| {
        let ctx = &surface.d2d_ctx;
        surface.begin_draw();
        let card = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: 1.0,
                top: 1.0,
                right: st.w as f32 - 1.5,
                bottom: st.h as f32 - 1.5,
            },
            radiusX: 16.0 * s,
            radiusY: 16.0 * s,
        };
        set_rgba(&brush, pal.bg.0, pal.bg.1, pal.bg.2, 240);
        unsafe {
            ctx.FillRoundedRectangle(&card, &brush);
        }
        set_rgba(
            &brush,
            pal.border.0,
            pal.border.1,
            pal.border.2,
            pal.border.3,
        );
        unsafe {
            ctx.DrawRoundedRectangle(&card, &brush, 1.0, None);
        }
        let tr = D2D_RECT_F {
            left: 18.0 * s,
            top: 12.0 * s,
            right: st.w as f32 - 18.0 * s,
            bottom: 36.0 * s,
        };
        set_rgba(&brush, pal.fg.0, pal.fg.1, pal.fg.2, pal.fg.3);
        let tu16: Vec<u16> = title.encode_utf16().collect();
        unsafe {
            ctx.DrawText(
                &tu16,
                &title_fmt,
                &tr,
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
        let pr = D2D_RECT_F {
            left: 18.0 * s,
            top: 38.0 * s,
            right: st.w as f32 - 18.0 * s,
            bottom: 58.0 * s,
        };
        set_rgba(&brush, pal.muted.0, pal.muted.1, pal.muted.2, pal.muted.3);
        let pu16: Vec<u16> = prompt.encode_utf16().collect();
        unsafe {
            ctx.DrawText(
                &pu16,
                &body_fmt,
                &pr,
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
        let field = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: 18.0 * s,
                top: 64.0 * s,
                right: st.w as f32 - 18.0 * s,
                bottom: 96.0 * s,
            },
            radiusX: 8.0 * s,
            radiusY: 8.0 * s,
        };
        set_rgba(
            &brush,
            pal.field_bg.0,
            pal.field_bg.1,
            pal.field_bg.2,
            pal.field_bg.3,
        );
        unsafe {
            ctx.FillRoundedRectangle(&field, &brush);
        }
        set_rgba(&brush, 96, 165, 250, if st.select_all { 220 } else { 140 });
        unsafe {
            ctx.DrawRoundedRectangle(&field, &brush, 1.0, None);
        }
        let display = format!("{}|", st.buf);
        let fr = D2D_RECT_F {
            left: 28.0 * s,
            top: 64.0 * s,
            right: st.w as f32 - 28.0 * s,
            bottom: 96.0 * s,
        };
        set_rgba(&brush, pal.fg.0, pal.fg.1, pal.fg.2, pal.fg.3);
        let bu16: Vec<u16> = display.encode_utf16().collect();
        unsafe {
            ctx.DrawText(
                &bu16,
                &body_fmt,
                &fr,
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
        let cr = D2D1_ROUNDED_RECT {
            rect: st.cancel_rect,
            radiusX: 8.0 * s,
            radiusY: 8.0 * s,
        };
        set_rgba(&brush, pal.tile.0, pal.tile.1, pal.tile.2, pal.tile.3);
        unsafe {
            ctx.FillRoundedRectangle(&cr, &brush);
        }
        set_rgba(&brush, pal.fg.0, pal.fg.1, pal.fg.2, pal.fg.3);
        let cu16: Vec<u16> = "Cancelar".encode_utf16().collect();
        unsafe {
            ctx.DrawText(
                &cu16,
                &btn_fmt,
                &st.cancel_rect,
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
        let okr = D2D1_ROUNDED_RECT {
            rect: st.ok_rect,
            radiusX: 8.0 * s,
            radiusY: 8.0 * s,
        };
        set_rgba(&brush, 16, 185, 129, 230);
        unsafe {
            ctx.FillRoundedRectangle(&okr, &brush);
        }
        set_rgba(&brush, 255, 255, 255, 255);
        let ou16: Vec<u16> = "Guardar".encode_utf16().collect();
        unsafe {
            ctx.DrawText(
                &ou16,
                &btn_fmt,
                &st.ok_rect,
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
        let _ = surface.end_draw_and_present();
    };

    render_prompt(&state);
    state.dirty = false;

    let mut msg = Default::default();
    while !state.done {
        let ret = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        if ret.0 <= 0 {
            break;
        }
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        if state.dirty {
            render_prompt(&state);
            state.dirty = false;
        }
    }

    unsafe {
        let _ = DestroyWindow(hwnd);
    }
    if state.accepted {
        let trimmed = state.buf.trim().to_string();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        }
    } else {
        None
    }
}

struct PromptState {
    buf: String,
    select_all: bool,
    done: bool,
    accepted: bool,
    dirty: bool,
    w: i32,
    h: i32,
    s: f32,
    cancel_rect: D2D_RECT_F,
    ok_rect: D2D_RECT_F,
}

unsafe extern "system" fn prompt_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCCREATE {
        let cs = &*(lparam.0 as *const CREATESTRUCTW);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut PromptState;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let st = &mut *ptr;
    let _ = st.s;
    match msg {
        WM_PAINT => {
            let _ = ValidateRect(Some(hwnd), None);
            st.dirty = true;
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            let ctrl = (GetKeyState(0x11) as u16 & 0x8000) != 0;
            if vk == 0x0D {
                st.accepted = true;
                st.done = true;
                return LRESULT(0);
            }
            if vk == 0x1B {
                st.done = true;
                return LRESULT(0);
            }
            if ctrl && vk == b'A' as u16 {
                st.select_all = true;
                st.dirty = true;
                return LRESULT(0);
            }
            if ctrl && vk == b'V' as u16 {
                if let Some(pasted) = paste_text_from_clipboard() {
                    if st.select_all {
                        st.buf.clear();
                        st.select_all = false;
                    }
                    let clean: String = pasted
                        .chars()
                        .filter(|c| !c.is_control())
                        .take(80usize.saturating_sub(st.buf.chars().count()))
                        .collect();
                    st.buf.push_str(&clean);
                    st.dirty = true;
                }
                return LRESULT(0);
            }
            if vk == 0x08 {
                if st.select_all {
                    st.buf.clear();
                    st.select_all = false;
                } else {
                    st.buf.pop();
                }
                st.dirty = true;
                return LRESULT(0);
            }
            LRESULT(0)
        }
        WM_CHAR => {
            let ch_u16 = wparam.0 as u16;
            if let Some(ch) = char::from_u32(u32::from(ch_u16)) {
                if !ch.is_control() && st.buf.chars().count() < 80 {
                    if st.select_all {
                        st.buf.clear();
                        st.select_all = false;
                    }
                    st.buf.push(ch);
                    st.dirty = true;
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let in_r = |r: D2D_RECT_F| x >= r.left && x <= r.right && y >= r.top && y <= r.bottom;
            if in_r(st.ok_rect) {
                st.accepted = true;
                st.done = true;
            } else if in_r(st.cancel_rect) {
                st.done = true;
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn work_rect_at(pt: POINT) -> RECT {
    let hmon = unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST) };
    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if unsafe { GetMonitorInfoW(hmon, &mut mi) }.as_bool() {
        return mi.rcWork;
    }
    RECT {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1040,
    }
}

fn register_menu_class() -> Result<(), String> {
    let hinst = unsafe { GetModuleHandleW(None) }.map_err(|e| format!("GetModuleHandleW: {e}"))?;
    let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.ok();
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(menu_wnd_proc),
        hInstance: hinst.into(),
        hIcon: HICON::default(),
        hCursor: cursor.unwrap_or_default(),
        lpszClassName: MENU_CLASS,
        ..Default::default()
    };
    unsafe {
        RegisterClassExW(&wc);
    }
    Ok(())
}

fn register_prompt_class() -> Result<(), String> {
    let hinst = unsafe { GetModuleHandleW(None) }.map_err(|e| format!("GetModuleHandleW: {e}"))?;
    let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.ok();
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(prompt_wnd_proc),
        hInstance: hinst.into(),
        hIcon: HICON::default(),
        hCursor: cursor.unwrap_or_default(),
        lpszClassName: PROMPT_CLASS,
        ..Default::default()
    };
    unsafe {
        RegisterClassExW(&wc);
    }
    Ok(())
}

unsafe extern "system" fn menu_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_PAINT {
        let _ = ValidateRect(Some(hwnd), None);
        return LRESULT(0);
    }
    let _ = std::ptr::null::<c_void>();
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_entries_deduplicates_separators() {
        let raw = vec![
            MenuEntry::separator(),
            MenuEntry::separator(),
            MenuEntry::action(1, "Uno"),
            MenuEntry::separator(),
            MenuEntry::separator(),
            MenuEntry::action(2, "Dos"),
            MenuEntry::separator(),
        ];
        let norm = normalize_entries(&raw);
        assert_eq!(norm.len(), 3);
        assert!(matches!(norm[0], MenuEntry::Action { id: 1, .. }));
        assert!(matches!(norm[1], MenuEntry::Separator));
        assert!(matches!(norm[2], MenuEntry::Action { id: 2, .. }));
    }

    #[test]
    fn tiles_layout_has_distinct_nonoverlapping_bounds() {
        let entries = vec![
            MenuEntry::identity("App", "En ejecución", None),
            MenuEntry::separator(),
            MenuEntry::tiles(vec![
                MenuTile::command(1, "picture", "Cambiar icono"),
                MenuTile::command(2, "rename", "Renombrar"),
                MenuTile::command(3, "unpin", "Quitar del Dock"),
            ]),
        ];
        let (w, h, _ds, rows) = compute_popup_layout(&entries, false, 1.0, 1.0);
        assert_eq!(w, 324);
        assert!(h > 120);
        let bounds = &rows[2].tile_bounds;
        assert_eq!(bounds.len(), 3);
        assert!(bounds[0].1 < bounds[1].0);
        assert!(bounds[1].1 < bounds[2].0);
    }

    #[test]
    fn menu_glyphs_cover_v29_keys() {
        for key in [
            "picture",
            "rename",
            "unpin",
            "show",
            "pin",
            "close",
            "open",
            "new",
            "folder",
            "share",
            "size",
            "more",
            "move",
            "stop",
            "windows",
            "add",
            "apps",
            "icons",
            "position",
            "settings",
            "exit",
            "run",
            "clock",
            "battery",
            "separator",
            "style",
            "font",
            "delete",
            "copy",
            "search",
            "refresh",
            "tag",
            "city",
            "alarm",
            "timer",
            "minimize",
            "up",
            "down",
            "panel",
            "check",
            "left",
            "right",
            "cut",
            "paste",
            "undo",
            "info",
            "archive",
        ] {
            assert!(menu_glyph(key).is_some(), "Falta glifo para '{key}'");
        }
    }
}
