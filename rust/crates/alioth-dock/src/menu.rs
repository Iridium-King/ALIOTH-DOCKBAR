use crate::effects::set_rgba;
use crate::gfx::{parse_hex_rgb, GfxContext, WindowSurface};
use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    ID2D1SolidColorBrush, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_ELLIPSE,
    D2D1_ROUNDED_RECT,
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
use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW,
    KillTimer, LoadCursorW, RegisterClassExW, SetTimer, ShowWindow, TranslateMessage, CS_HREDRAW,
    CS_VREDRAW, HICON, IDC_ARROW, SW_SHOWNOACTIVATE, WM_PAINT, WM_TIMER, WNDCLASSEXW,
    WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows_numerics::Vector2;

const MENU_CLASS: PCWSTR = w!("AliothCustomMenuWnd");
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
    },
    Separator,
    Header(String),
    Submenu {
        label: String,
        items: Vec<MenuEntry>,
    },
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
            tone: 0,
            swatch: None,
        }
    }

    pub fn checked(id: usize, label: impl Into<String>, checked: bool) -> Self {
        Self::Action {
            id,
            label: label.into(),
            checked,
            danger: false,
            accent: false,
            disabled: false,
            tone: 0,
            swatch: None,
        }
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
            tone: 0,
            swatch: swatch.filter(|s| !s.trim().is_empty()).map(str::to_string),
        }
    }

    pub fn accent(id: usize, label: impl Into<String>) -> Self {
        Self::Action {
            id,
            label: label.into(),
            checked: false,
            danger: false,
            accent: true,
            disabled: false,
            tone: 0,
            swatch: None,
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
            tone: 1,
            swatch: None,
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
            tone: 2,
            swatch: None,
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
            tone: 0,
            swatch: None,
        }
    }

    pub fn submenu(label: impl Into<String>, items: Vec<MenuEntry>) -> Self {
        Self::Submenu {
            label: label.into(),
            items,
        }
    }

    pub fn header(label: impl Into<String>) -> Self {
        Self::Header(label.into())
    }

    pub fn separator() -> Self {
        Self::Separator
    }
}

#[derive(Clone)]
struct RowGeom {
    index: usize,
    y1: f32,
    y2: f32,
    is_interactive: bool,
    band: usize,
}

struct MenuPopup {
    hwnd: HWND,
    surface: WindowSurface,
    brush: ID2D1SolidColorBrush,
    item_fmt: IDWriteTextFormat,
    header_fmt: IDWriteTextFormat,
    glyph_fmt: IDWriteTextFormat,
    arrow_fmt: IDWriteTextFormat,
    entries: Vec<MenuEntry>,
    rows: Vec<RowGeom>,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    scale: f32,
    hovered_row: Option<usize>,
    open_sub_row: Option<usize>,
    glass_alpha: u8,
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

impl MenuPopup {
    #[allow(clippy::too_many_arguments)]
    fn create(
        gfx: &GfxContext,
        entries: Vec<MenuEntry>,
        anchor_x: i32,
        anchor_y: i32,
        parent_rect: Option<RECT>,
        scale: f32,
        glass_alpha: u8,
    ) -> Result<Self, String> {
        register_menu_class()?;

        let pad_v = (8.0 * scale).round();
        let item_h = (32.0 * scale).round();
        let header_h = (22.0 * scale).round();
        let sep_h = (9.0 * scale).round();

        // Calcula el ancho óptimo sin recortar etiquetas razonables.
        let max_chars = entries
            .iter()
            .map(|e| match e {
                MenuEntry::Action { label, .. } | MenuEntry::Submenu { label, .. } => {
                    label.chars().count()
                }
                MenuEntry::Header(t) => t.chars().count(),
                MenuEntry::Separator => 0,
            })
            .max()
            .unwrap_or(18);
        let w = ((max_chars as f32 * 7.6 + 78.0) * scale)
            .clamp(248.0 * scale, 390.0 * scale)
            .round() as i32;

        let mut rows = Vec::with_capacity(entries.len());
        let mut cur_y = pad_v;
        let mut band = 0usize;
        for (idx, entry) in entries.iter().enumerate() {
            let h = match entry {
                MenuEntry::Separator => {
                    let y1 = cur_y;
                    let y2 = y1 + sep_h;
                    rows.push(RowGeom {
                        index: idx,
                        y1,
                        y2,
                        is_interactive: false,
                        band,
                    });
                    band = band.wrapping_add(1);
                    cur_y = y2;
                    continue;
                }
                MenuEntry::Header(_) => header_h,
                MenuEntry::Action { .. } | MenuEntry::Submenu { .. } => item_h,
            };
            let y1 = cur_y;
            let y2 = y1 + h;
            let is_interactive = match entry {
                MenuEntry::Action { disabled, .. } => !disabled,
                MenuEntry::Submenu { .. } => true,
                MenuEntry::Header(_) | MenuEntry::Separator => false,
            };
            rows.push(RowGeom {
                index: idx,
                y1,
                y2,
                is_interactive,
                band,
            });
            cur_y = y2;
        }
        let h = (cur_y + pad_v).round() as i32;

        let mon = monitor_rect_at(POINT {
            x: anchor_x,
            y: anchor_y,
        });
        let margin = 8;

        let (x, y) = if let Some(pr) = parent_rect {
            let gap = 4;
            let x_right = pr.right + gap;
            let x_left = pr.left - w - gap;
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
            let mon_h = (mon.bottom - mon.top).max(400);
            let open_above = anchor_y > mon.top + (mon_h * 55 / 100);
            let mut ry = if open_above {
                anchor_y - h - 4
            } else {
                anchor_y + 4
            };
            let rx = anchor_x.clamp(
                mon.left + margin,
                (mon.right - w - margin).max(mon.left + margin),
            );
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

        let item_fmt = gfx.create_text_format("Segoe UI", 13.0 * scale, false, false)?;
        unsafe {
            let _ = item_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let _ = item_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = item_fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        }
        let header_fmt = gfx.create_text_format("Segoe UI", 10.2 * scale, true, false)?;
        unsafe {
            let _ = header_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let _ = header_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = header_fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        }
        let glyph_fmt = gfx.create_text_format("Segoe UI", 12.5 * scale, true, false)?;
        unsafe {
            let _ = glyph_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = glyph_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        }
        let arrow_fmt = gfx.create_text_format("Segoe UI", 14.0 * scale, false, false)?;
        unsafe {
            let _ = arrow_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING);
            let _ = arrow_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        }

        let mut popup = Self {
            hwnd,
            surface,
            brush,
            item_fmt,
            header_fmt,
            glyph_fmt,
            arrow_fmt,
            entries,
            rows,
            x,
            y,
            w,
            h,
            scale,
            hovered_row: None,
            open_sub_row: None,
            glass_alpha,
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

    fn hit_test_local_row(&self, lx: f32, ly: f32) -> Option<usize> {
        if lx < 0.0 || lx > self.w as f32 {
            return None;
        }
        for r in &self.rows {
            if r.is_interactive && ly >= r.y1 && ly < r.y2 {
                return Some(r.index);
            }
        }
        None
    }

    fn render(&mut self) -> Result<(), String> {
        let s = self.scale;
        let ctx = &self.surface.d2d_ctx;
        let radius = 13.0 * s;
        let card = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: 0.5,
                top: 0.5,
                right: self.w as f32 - 0.5,
                bottom: self.h as f32 - 0.5,
            },
            radiusX: radius,
            radiusY: radius,
        };

        self.surface.begin_draw();

        // Cristal oscuro translúcido estilo macOS / CustomMenu Python
        set_rgba(&self.brush, 22, 23, 27, self.glass_alpha);
        unsafe {
            ctx.FillRoundedRectangle(&card, &self.brush);
        }

        // Bandas alternadas por sección para mayor claridad visual
        let band_inset = 5.0 * s;
        let mut band_start = 0usize;
        while band_start < self.rows.len() {
            let b_id = self.rows[band_start].band;
            let mut band_end = band_start;
            while band_end + 1 < self.rows.len() && self.rows[band_end + 1].band == b_id {
                band_end += 1;
            }
            if b_id % 2 == 1 {
                let top = self.rows[band_start].y1;
                let bot = self.rows[band_end].y2;
                let band_rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: band_inset,
                        top,
                        right: self.w as f32 - band_inset,
                        bottom: bot,
                    },
                    radiusX: 8.0 * s,
                    radiusY: 8.0 * s,
                };
                set_rgba(&self.brush, 255, 255, 255, 10);
                unsafe {
                    ctx.FillRoundedRectangle(&band_rr, &self.brush);
                }
            }
            band_start = band_end + 1;
        }

        // Resplandor sutil en el borde superior del cristal
        set_rgba(&self.brush, 255, 255, 255, 36);
        unsafe {
            ctx.DrawLine(
                Vector2 { x: radius, y: 1.5 },
                Vector2 {
                    x: self.w as f32 - radius,
                    y: 1.5,
                },
                &self.brush,
                1.0,
                None,
            );
        }

        // Borde exterior nítido
        set_rgba(&self.brush, 255, 255, 255, 58);
        unsafe {
            ctx.DrawRoundedRectangle(&card, &self.brush, 1.0, None);
        }

        for row in &self.rows {
            let entry = &self.entries[row.index];
            match entry {
                MenuEntry::Separator => {
                    let mid_y = 0.5 * (row.y1 + row.y2);
                    set_rgba(&self.brush, 255, 255, 255, 26);
                    unsafe {
                        ctx.DrawLine(
                            Vector2 {
                                x: 12.0 * s,
                                y: mid_y,
                            },
                            Vector2 {
                                x: self.w as f32 - 12.0 * s,
                                y: mid_y,
                            },
                            &self.brush,
                            1.0,
                            None,
                        );
                    }
                }
                MenuEntry::Header(title) => {
                    let r = D2D_RECT_F {
                        left: 14.0 * s,
                        top: row.y1,
                        right: self.w as f32 - 12.0 * s,
                        bottom: row.y2,
                    };
                    set_rgba(&self.brush, 148, 163, 184, 215);
                    let u16s: Vec<u16> = title.to_uppercase().encode_utf16().collect();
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
                    ..
                } => {
                    let is_hovered = self.hovered_row == Some(row.index) && !disabled;
                    if is_hovered {
                        let hr = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: 7.0 * s,
                                top: row.y1 + 2.0 * s,
                                right: self.w as f32 - 7.0 * s,
                                bottom: row.y2 - 2.0 * s,
                            },
                            radiusX: 8.0 * s,
                            radiusY: 8.0 * s,
                        };
                        if *danger {
                            set_rgba(&self.brush, 239, 68, 68, 72);
                        } else {
                            set_rgba(&self.brush, 59, 130, 246, 86);
                        }
                        unsafe {
                            ctx.FillRoundedRectangle(&hr, &self.brush);
                        }
                        if *danger {
                            set_rgba(&self.brush, 248, 113, 113, 140);
                        } else {
                            set_rgba(&self.brush, 96, 165, 250, 140);
                        }
                        unsafe {
                            ctx.DrawRoundedRectangle(&hr, &self.brush, 1.0, None);
                        }
                    }

                    // Checkmark o swatch de color a la izquierda
                    let cy = 0.5 * (row.y1 + row.y2);
                    if let Some(hex) = swatch.as_deref() {
                        let (sr, sg, sb) = parse_hex_rgb(hex);
                        let el = D2D1_ELLIPSE {
                            point: Vector2 { x: 18.0 * s, y: cy },
                            radiusX: 5.5 * s,
                            radiusY: 5.5 * s,
                        };
                        set_rgba(&self.brush, sr, sg, sb, 255);
                        unsafe {
                            ctx.FillEllipse(&el, &self.brush);
                        }
                        set_rgba(&self.brush, 255, 255, 255, 190);
                        unsafe {
                            ctx.DrawEllipse(&el, &self.brush, 1.0, None);
                        }
                    } else if *checked {
                        let cr = D2D_RECT_F {
                            left: 9.0 * s,
                            top: row.y1,
                            right: 26.0 * s,
                            bottom: row.y2,
                        };
                        set_rgba(&self.brush, 96, 165, 250, 255);
                        let chk: Vec<u16> = "✓".encode_utf16().collect();
                        unsafe {
                            ctx.DrawText(
                                &chk,
                                &self.glyph_fmt,
                                &cr,
                                &self.brush,
                                D2D1_DRAW_TEXT_OPTIONS_NONE,
                                DWRITE_MEASURING_MODE_NATURAL,
                            );
                        }
                    }

                    let text_left = if *checked || swatch.is_some() {
                        28.0 * s
                    } else {
                        14.0 * s
                    };
                    let tr = D2D_RECT_F {
                        left: text_left,
                        top: row.y1,
                        right: self.w as f32 - 12.0 * s,
                        bottom: row.y2,
                    };
                    if *disabled {
                        set_rgba(&self.brush, 148, 163, 184, 115);
                    } else if *tone == 1 {
                        set_rgba(&self.brush, 255, 218, 76, 255);
                    } else if *tone == 2 {
                        set_rgba(&self.brush, 255, 116, 116, 255);
                    } else if *danger {
                        set_rgba(&self.brush, 252, 165, 165, 250);
                    } else if *accent || *checked {
                        set_rgba(&self.brush, 147, 197, 253, 255);
                    } else {
                        set_rgba(&self.brush, 244, 247, 252, 245);
                    }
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
                MenuEntry::Submenu { label, .. } => {
                    let is_active =
                        self.hovered_row == Some(row.index) || self.open_sub_row == Some(row.index);
                    if is_active {
                        let hr = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: 7.0 * s,
                                top: row.y1 + 2.0 * s,
                                right: self.w as f32 - 7.0 * s,
                                bottom: row.y2 - 2.0 * s,
                            },
                            radiusX: 8.0 * s,
                            radiusY: 8.0 * s,
                        };
                        set_rgba(&self.brush, 59, 130, 246, 78);
                        unsafe {
                            ctx.FillRoundedRectangle(&hr, &self.brush);
                        }
                        set_rgba(&self.brush, 96, 165, 250, 128);
                        unsafe {
                            ctx.DrawRoundedRectangle(&hr, &self.brush, 1.0, None);
                        }
                    }

                    let tr = D2D_RECT_F {
                        left: 14.0 * s,
                        top: row.y1,
                        right: self.w as f32 - 26.0 * s,
                        bottom: row.y2,
                    };
                    set_rgba(&self.brush, 244, 247, 252, 245);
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

                    let ar = D2D_RECT_F {
                        left: self.w as f32 - 26.0 * s,
                        top: row.y1,
                        right: self.w as f32 - 12.0 * s,
                        bottom: row.y2,
                    };
                    set_rgba(&self.brush, 148, 163, 184, 230);
                    let chev: Vec<u16> = "›".encode_utf16().collect();
                    unsafe {
                        ctx.DrawText(
                            &chev,
                            &self.arrow_fmt,
                            &ar,
                            &self.brush,
                            D2D1_DRAW_TEXT_OPTIONS_NONE,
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

/// Muestra un menú contextual translúcido de cristal oscuro (con submenús en cascada)
/// y devuelve el `id` de la acción seleccionada o `None` si se canceló.
pub fn show_context_menu(
    gfx: &GfxContext,
    owner_hwnd: HWND,
    screen_pt: POINT,
    entries: &[MenuEntry],
    bg_opacity: f32,
) -> Option<usize> {
    if entries.is_empty() {
        return None;
    }
    let _menu_guard = MenuActiveGuard::new();
    let dpi = unsafe { GetDpiForSystem() };
    let scale = (f32::from(dpi as u16) / 96.0).max(1.0);
    // Mantiene la transparencia elegante estilo CustomMenu aunque la dockbar esté muy opaca o muy tenue.
    let eff_op = bg_opacity.clamp(0.72, 0.90);
    let glass_alpha = (eff_op * 255.0).round() as u8;

    let root = MenuPopup::create(
        gfx,
        entries.to_vec(),
        screen_pt.x,
        screen_pt.y,
        None,
        scale,
        glass_alpha,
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
            let mut hit_row: Option<usize> = None;
            if has_pt {
                for (d, pop) in stack.iter().enumerate().rev() {
                    if pop.contains(cur_pt.x, cur_pt.y) {
                        hit_depth = Some(d);
                        let lx = (cur_pt.x - pop.x) as f32;
                        let ly = (cur_pt.y - pop.y) as f32;
                        hit_row = pop.hit_test_local_row(lx, ly);
                        break;
                    }
                }
            }

            // Actualiza hover y abre/cierra submenús en cascada
            if let Some(d) = hit_depth {
                if stack[d].hovered_row != hit_row {
                    stack[d].hovered_row = hit_row;
                    let _ = stack[d].render();
                }
                if let Some(r_idx) = hit_row {
                    let sub_open = match &stack[d].entries[r_idx] {
                        MenuEntry::Submenu { items, .. } => Some(items.clone()),
                        _ => None,
                    };
                    if let Some(items) = sub_open {
                        if stack[d].open_sub_row != Some(r_idx) {
                            stack.truncate(d + 1);
                            stack[d].open_sub_row = Some(r_idx);
                            let _ = stack[d].render();
                            let pr = stack[d].rect();
                            let row_y = stack[d]
                                .rows
                                .iter()
                                .find(|rg| rg.index == r_idx)
                                .map(|rg| stack[d].y + rg.y1.round() as i32)
                                .unwrap_or(stack[d].y);
                            if let Ok(child) = MenuPopup::create(
                                gfx,
                                items,
                                pr.right,
                                row_y,
                                Some(pr),
                                scale,
                                glass_alpha,
                            ) {
                                stack.push(child);
                            }
                        }
                    } else if stack[d].open_sub_row.is_some() {
                        stack.truncate(d + 1);
                        stack[d].open_sub_row = None;
                        let _ = stack[d].render();
                    }
                }
            } else {
                for pop in &mut stack {
                    if pop.hovered_row.is_some() {
                        pop.hovered_row = None;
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
                    if let Some(r_idx) = hit_row {
                        if let MenuEntry::Action { id, disabled, .. } = &stack[d].entries[r_idx] {
                            if !disabled {
                                result = Some(*id);
                                break;
                            }
                        }
                    }
                } else {
                    // Clic fuera de todos los menús: cerrar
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

fn monitor_rect_at(pt: POINT) -> RECT {
    let hmon = unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST) };
    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if unsafe { GetMonitorInfoW(hmon, &mut mi) }.as_bool() {
        return mi.rcMonitor;
    }
    RECT {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1080,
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
