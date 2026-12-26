use crate::app_catalog::{copy_text_to_clipboard, paste_text_from_clipboard};
use crate::effects::set_rgba;
use crate::gfx::{parse_hex_rgb, GfxContext, WindowSurface};
use crate::icon_extract;
use crate::icons::load_png_bitmap;
use crate::launch::{execute_item, shell_exec};
use crate::layout::ItemKind;
use crate::menu::{prompt_text_modal, show_dock_menu, MenuEntry, MenuTheme};
use crate::settings_server::{self, WM_APP_RELOAD_CONFIG};
use crate::surface::{paint_surface_d2d, set_native_blur, surface_style_spec, system_dpi_scale};
use crate::time_alerts::{
    self, format_day_month, format_time_hms, hms, is_alarm_key, repeat_text, AlertEditorAction,
    TimeAlertsManager,
};
use crate::weather::{wmo_weather_info, WeatherCache};
use alioth_core::config::Config;
use alioth_core::paths::data_dir;
use alioth_core::todo_store::{self, AddTaskOpts};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{FILETIME, HWND, LPARAM, POINT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap1, ID2D1DeviceContext, ID2D1SolidColorBrush, ID2D1StrokeStyle,
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE,
    D2D1_INTERPOLATION_MODE_MULTI_SAMPLE_LINEAR, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_WORD_WRAPPING_NO_WRAP,
    DWRITE_WORD_WRAPPING_WRAP,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, ValidateRect, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::Graphics::Imaging::{CLSID_WICImagingFactory, IWICImagingFactory};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::SystemInformation::{
    GetLocalTime, GetSystemTime, GlobalMemoryStatusEx, MEMORYSTATUSEX,
};
use windows::Win32::System::Threading::GetSystemTimes;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyState, ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE,
    TRACKMOUSEEVENT,
};
use windows::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, FindWindowExW, GetClassNameW, GetCursorPos,
    GetTopWindow, GetWindow, GetWindowLongPtrW, GetWindowLongW, IsIconic, IsWindowVisible,
    KillTimer, LoadCursorW, PostMessageW, RegisterClassExW, SetCursor, SetForegroundWindow,
    SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA,
    GWL_EXSTYLE, GW_HWNDNEXT, HICON, HWND_NOTOPMOST, HWND_TOP, HWND_TOPMOST, IDC_ARROW, IDC_HAND,
    IDC_SIZENESW, IDC_SIZENS, IDC_SIZENWSE, IDC_SIZEWE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_SHOWWINDOW, SW_SHOWNOACTIVATE, WM_ACTIVATE, WM_CAPTURECHANGED, WM_CHAR, WM_DROPFILES,
    WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WM_RBUTTONUP,
    WM_SETCURSOR, WM_TIMER, WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows_numerics::Vector2;

const WM_MOUSELEAVE: u32 = 0x02A3;

type PriorityTagDef = (&'static str, &'static str, &'static str, (u8, u8, u8));
type TodoScrollRects = (D2D_RECT_F, D2D_RECT_F, D2D_RECT_F, D2D_RECT_F);

const PRIORITY_TAGS: [PriorityTagDef; 6] = [
    ("", "Sin etiqueta", "#64748b", (100, 116, 139)),
    ("urgente", "Urgente", "#ef4444", (239, 68, 68)),
    ("importante", "Importante", "#f59e0b", (245, 158, 11)),
    ("normal", "Normal", "#3b82f6", (59, 130, 246)),
    ("enfoque", "Enfoque", "#a855f7", (168, 85, 247)),
    ("rapida", "Rápida", "#10b981", (16, 185, 129)),
];

const NB_PALETTE: [(&str, &str); 11] = [
    ("Azul", "#3b82f6"),
    ("Verde", "#10b981"),
    ("Violeta", "#a855f7"),
    ("Ámbar", "#f59e0b"),
    ("Rojo", "#ef4444"),
    ("Turquesa", "#06b6d4"),
    ("Rosa", "#ec4899"),
    ("Índigo", "#6366f1"),
    ("Gris", "#94a3b8"),
    ("Blanco", "#ffffff"),
    ("Amarillo", "#facc15"),
];

const WIDGET_CLASS: PCWSTR = w!("AliothWidgetWnd");
const TODO_TIP_CLASS: PCWSTR = w!("AliothTodoTooltipWnd");
const TIMER_WIDGET_ID: usize = 91;

pub const WIDGET_IDS: [&str; 11] = [
    "clock",
    "battery",
    "system_monitor",
    "world_clock",
    "stopwatch",
    "weather",
    "todo_list",
    "notes",
    "quick_access",
    "pwa_apps",
    "desktop_minidock",
];

pub const PANEL_GEAR_WIDGETS: [&str; 6] = [
    "clock",
    "system_monitor",
    "battery",
    "quick_access",
    "pwa_apps",
    "desktop_minidock",
];

#[derive(Clone, Debug)]
pub struct PanelWidgetContext {
    pub widget_style: String,
    pub widget_color: String,
    pub panel_style: String,
    pub panel_color: String,
    pub widget_opacity: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopwatchView {
    Stopwatch,
    Alarm,
    Countdown,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct SystemStats {
    pub cpu_pct: f32,
    pub ram_pct: f32,
    pub ram_used_gb: f32,
    pub ram_total_gb: f32,
}

#[derive(Default)]
pub struct SystemStatsSampler {
    prev_idle: u64,
    prev_kernel: u64,
    prev_user: u64,
    initialized: bool,
}

impl SystemStatsSampler {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn sample(&mut self) -> SystemStats {
        let mut idle_ft = FILETIME::default();
        let mut kernel_ft = FILETIME::default();
        let mut user_ft = FILETIME::default();
        let mut cpu_pct = 0.0f32;
        if unsafe { GetSystemTimes(Some(&mut idle_ft), Some(&mut kernel_ft), Some(&mut user_ft)) }
            .is_ok()
        {
            let idle = ft_to_u64(idle_ft);
            let kernel = ft_to_u64(kernel_ft);
            let user = ft_to_u64(user_ft);
            if self.initialized {
                cpu_pct = compute_cpu_delta(
                    (self.prev_idle, self.prev_kernel, self.prev_user),
                    (idle, kernel, user),
                );
            }
            self.prev_idle = idle;
            self.prev_kernel = kernel;
            self.prev_user = user;
            self.initialized = true;
        }

        let mut mem = MEMORYSTATUSEX {
            dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        let mut ram_pct = 0.0f32;
        let mut ram_used_gb = 0.0f32;
        let mut ram_total_gb = 0.0f32;
        if unsafe { GlobalMemoryStatusEx(&mut mem) }.is_ok() {
            let total = mem.ullTotalPhys as f64;
            let avail = mem.ullAvailPhys as f64;
            if total > 0.0 {
                let used = (total - avail).max(0.0);
                let gib = 1024.0 * 1024.0 * 1024.0;
                ram_total_gb = (total / gib) as f32;
                ram_used_gb = (used / gib) as f32;
                ram_pct = ((used / total) * 100.0).clamp(0.0, 100.0) as f32;
            }
        }

        SystemStats {
            cpu_pct,
            ram_pct,
            ram_used_gb,
            ram_total_gb,
        }
    }
}

fn ft_to_u64(ft: FILETIME) -> u64 {
    (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime)
}

pub fn compute_cpu_delta(prev: (u64, u64, u64), cur: (u64, u64, u64)) -> f32 {
    let di = cur.0.saturating_sub(prev.0);
    let dk = cur.1.saturating_sub(prev.1);
    let du = cur.2.saturating_sub(prev.2);
    let total = dk.saturating_add(du);
    if total == 0 {
        return 0.0;
    }
    let busy = total.saturating_sub(di);
    ((busy as f64 / total as f64) * 100.0).clamp(0.0, 100.0) as f32
}

#[allow(dead_code)]
pub fn format_stopwatch_ms(ms: u64) -> String {
    let tenths = (ms / 100) % 10;
    let total_sec = ms / 1000;
    let sec = total_sec % 60;
    let min = (total_sec / 60) % 60;
    let hrs = total_sec / 3600;
    if hrs > 0 {
        format!("{hrs:02}:{min:02}:{sec:02}.{tenths}")
    } else {
        format!("{min:02}:{sec:02}.{tenths}")
    }
}

fn format_stopwatch_hms_cs(ms: u64) -> String {
    let cs = (ms / 10) % 100;
    let total_sec = ms / 1000;
    let sec = total_sec % 60;
    let min = (total_sec / 60) % 60;
    let hrs = total_sec / 3600;
    format!("{hrs:02}:{min:02}:{sec:02}.{cs:02}")
}

fn world_clock_display_py(zone: &str, format_24h: bool, show_seconds: bool) -> (String, String) {
    let local = unsafe { GetLocalTime() };
    let utc = unsafe { GetSystemTime() };
    let local_total = i32::from(local.wHour) * 60 + i32::from(local.wMinute);
    let utc_total = i32::from(utc.wHour) * 60 + i32::from(utc.wMinute);
    let mut local_off = local_total - utc_total;
    if local_off > 720 {
        local_off -= 1440;
    } else if local_off < -720 {
        local_off += 1440;
    }
    let Some(off) = zone_utc_offset_minutes(zone) else {
        let (tm, _) = world_clock_time(zone, format_24h, show_seconds);
        let sub = format!("{:02}/{:02} · Misma hora", local.wDay, local.wMonth);
        return (tm, sub);
    };
    let (tm, _) = format_utc_with_offset(
        i32::from(utc.wHour),
        i32::from(utc.wMinute),
        i32::from(utc.wSecond),
        off,
        format_24h,
        show_seconds,
    );
    let rel_min = off - local_off;
    let mut target_total = local_total + rel_min;
    let mut day_delta = 0i32;
    while target_total < 0 {
        target_total += 1440;
        day_delta -= 1;
    }
    while target_total >= 1440 {
        target_total -= 1440;
        day_delta += 1;
    }
    let (day, month) = shift_day_month(
        i32::from(local.wYear),
        i32::from(local.wMonth),
        i32::from(local.wDay),
        day_delta,
    );
    let rel_str = if rel_min == 0 {
        "Misma hora".to_string()
    } else {
        let sign = if rel_min > 0 { "+" } else { "-" };
        let ah = rel_min.abs() / 60;
        let am = rel_min.abs() % 60;
        if am == 0 {
            format!("{sign}{ah} h")
        } else {
            format!("{sign}{ah}:{am:02} h")
        }
    };
    (tm, format!("{day:02}/{month:02} · {rel_str}"))
}

fn shift_day_month(year: i32, month: i32, day: i32, delta: i32) -> (i32, i32) {
    let dim = |y: i32, m: i32| -> i32 {
        match m {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 => {
                if (y % 4 == 0 && y % 100 != 0) || (y % 400 == 0) {
                    29
                } else {
                    28
                }
            }
            _ => 30,
        }
    };
    let mut y = year;
    let mut m = month;
    let mut d = day + delta;
    while d > dim(y, m) {
        d -= dim(y, m);
        m += 1;
        if m > 12 {
            m = 1;
            y += 1;
        }
    }
    while d < 1 {
        m -= 1;
        if m < 1 {
            m = 12;
            y -= 1;
        }
        d += dim(y, m);
    }
    (d, m)
}

fn zone_utc_offset_minutes(zone: &str) -> Option<i32> {
    let z = zone.trim().to_ascii_lowercase();
    if z.contains("mexico") || z.contains("central standard time") {
        Some(-360)
    } else if z.contains("mountain") {
        Some(-420)
    } else if z.contains("pacific") && !z.contains("sa pacific") {
        Some(-480)
    } else if z.contains("eastern") || z.contains("sa pacific") {
        Some(-300)
    } else if z.contains("argentina") || z.contains("e. south america") {
        Some(-180)
    } else if z.contains("gmt") || z == "utc" {
        Some(0)
    } else if z.contains("w. europe") || z.contains("romance") || z.contains("central european") {
        Some(60)
    } else if z.contains("e. europe") || z.contains("israel") {
        Some(120)
    } else if z.contains("arabian") || z.contains("russian") {
        Some(180)
    } else if z.contains("india") {
        Some(330)
    } else if z.contains("china") || z.contains("singapore") || z.contains("taipei") {
        Some(480)
    } else if z.contains("tokyo") || z.contains("korea") {
        Some(540)
    } else if z.contains("aus eastern") {
        Some(600)
    } else {
        None
    }
}

pub fn format_utc_with_offset(
    utc_hour: i32,
    utc_min: i32,
    utc_sec: i32,
    offset_min: i32,
    format_24h: bool,
    show_seconds: bool,
) -> (String, String) {
    let mut mins = utc_hour * 60 + utc_min + offset_min;
    let mut day_delta = 0i32;
    while mins < 0 {
        mins += 1440;
        day_delta -= 1;
    }
    while mins >= 1440 {
        mins -= 1440;
        day_delta += 1;
    }
    let hh24 = mins / 60;
    let mm = mins % 60;
    let time_str = if format_24h {
        if show_seconds {
            format!("{hh24:02}:{mm:02}:{utc_sec:02}")
        } else {
            format!("{hh24:02}:{mm:02}")
        }
    } else {
        let suffix = if hh24 >= 12 { "PM" } else { "AM" };
        let hh12 = match hh24 % 12 {
            0 => 12,
            v => v,
        };
        if show_seconds {
            format!("{hh12:02}:{mm:02}:{utc_sec:02} {suffix}")
        } else {
            format!("{hh12:02}:{mm:02} {suffix}")
        }
    };
    let sign = if offset_min >= 0 { "+" } else { "-" };
    let oh = offset_min.abs() / 60;
    let om = offset_min.abs() % 60;
    let utc_tag = if om == 0 {
        format!("UTC{sign}{oh}")
    } else {
        format!("UTC{sign}{oh}:{om:02}")
    };
    let day_tag = match day_delta {
        -1 => format!("Ayer · {utc_tag}"),
        1 => format!("Mañana · {utc_tag}"),
        _ => format!("Hoy · {utc_tag}"),
    };
    (time_str, day_tag)
}

pub fn world_clock_time(zone: &str, format_24h: bool, show_seconds: bool) -> (String, String) {
    if let Some(off) = zone_utc_offset_minutes(zone) {
        let st = unsafe { GetSystemTime() };
        return format_utc_with_offset(
            i32::from(st.wHour),
            i32::from(st.wMinute),
            i32::from(st.wSecond),
            off,
            format_24h,
            show_seconds,
        );
    }
    let st = unsafe { GetLocalTime() };
    let hh = i32::from(st.wHour);
    let mm = i32::from(st.wMinute);
    let ss = i32::from(st.wSecond);
    let time_str = if format_24h {
        if show_seconds {
            format!("{hh:02}:{mm:02}:{ss:02}")
        } else {
            format!("{hh:02}:{mm:02}")
        }
    } else {
        let suffix = if hh >= 12 { "PM" } else { "AM" };
        let hh12 = match hh % 12 {
            0 => 12,
            v => v,
        };
        if show_seconds {
            format!("{hh12:02}:{mm:02}:{ss:02} {suffix}")
        } else {
            format!("{hh12:02}:{mm:02} {suffix}")
        }
    };
    (time_str, "Hora local".to_string())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TodoHoverZone {
    Notebook(usize),
    NewNotebook,
    Gear,
    Filter,
    Clear,
    Fab,
    ScrollUp,
    ScrollDown,
    Checkbox(String),
    TagPill(String),
    Delete(String),
    Task(String),
}

struct TodoTooltipWindow {
    hwnd: HWND,
    surface: WindowSurface,
    brush: ID2D1SolidColorBrush,
    stroke: ID2D1StrokeStyle,
    gfx: *const GfxContext,
    w: i32,
    h: i32,
    task_id: String,
    meta: String,
    lines: Vec<String>,
    accent: (u8, u8, u8),
}

impl Drop for TodoTooltipWindow {
    fn drop(&mut self) {
        if !self.hwnd.0.is_null() {
            unsafe {
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

fn ensure_todo_tip_class() -> Result<(), String> {
    static INIT: OnceLock<Result<(), String>> = OnceLock::new();
    INIT.get_or_init(|| {
        let hinst =
            unsafe { GetModuleHandleW(None) }.map_err(|e| format!("GetModuleHandleW: {e}"))?;
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(todo_tip_wndproc),
            hInstance: hinst.into(),
            lpszClassName: TODO_TIP_CLASS,
            ..Default::default()
        };
        if unsafe { RegisterClassExW(&wc) } == 0 {
            return Err("RegisterClassExW(AliothTodoTooltipWnd) falló".to_string());
        }
        Ok(())
    })
    .clone()
}

unsafe extern "system" fn todo_tip_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    if msg == WM_PAINT {
        let _ = unsafe { ValidateRect(Some(hwnd), None) };
        let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut TodoTooltipWindow;
        if !ptr.is_null() {
            unsafe { (&*ptr).render() };
        }
        return windows::Win32::Foundation::LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

impl TodoTooltipWindow {
    #[allow(clippy::too_many_arguments)]
    fn create(
        gfx: &GfxContext,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        task_id: String,
        meta: String,
        lines: Vec<String>,
        accent: (u8, u8, u8),
    ) -> Result<Box<Self>, String> {
        ensure_todo_tip_class()?;
        let hinst =
            unsafe { GetModuleHandleW(None) }.map_err(|e| format!("GetModuleHandleW: {e}"))?;
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP,
                TODO_TIP_CLASS,
                w!("Alioth Todo Tooltip"),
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
        .map_err(|e| format!("CreateWindowExW(todo_tip): {e}"))?;
        let surface = gfx.create_window_surface(hwnd, w as u32, h as u32)?;
        let brush = unsafe {
            surface.d2d_ctx.CreateSolidColorBrush(
                &windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: 1.0,
                },
                None,
            )
        }
        .map_err(|e| format!("CreateSolidColorBrush(todo_tip): {e}"))?;
        let stroke = gfx.create_round_stroke_style()?;
        let mut tip = Box::new(Self {
            hwnd,
            surface,
            brush,
            stroke,
            gfx: gfx as *const GfxContext,
            w,
            h,
            task_id,
            meta,
            lines,
            accent,
        });
        let ptr = (&mut *tip as *mut Self) as isize;
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr);
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        tip.render();
        Ok(tip)
    }

    fn render(&self) {
        self.surface.begin_draw();
        let ctx = &self.surface.d2d_ctx;
        let gfx = unsafe { &*self.gfx };
        let d = system_dpi_scale();
        let w = self.w as f32;
        let h = self.h as f32;
        let card = D2D_RECT_F {
            left: 1.0,
            top: 1.0,
            right: w - 1.0,
            bottom: h - 1.0,
        };
        let rr = D2D1_ROUNDED_RECT {
            rect: card,
            radiusX: 12.0 * d,
            radiusY: 12.0 * d,
        };
        set_rgba(&self.brush, 14, 19, 30, 246);
        unsafe {
            ctx.FillRoundedRectangle(&rr, &self.brush);
        }
        set_rgba(
            &self.brush,
            self.accent.0,
            self.accent.1,
            self.accent.2,
            195,
        );
        unsafe {
            ctx.DrawRoundedRectangle(&rr, &self.brush, (1.1 * d).max(1.0), Some(&self.stroke));
        }
        // Barra lateral izquierda de acento (idéntica a desktop_widgets.py:2113)
        let bar = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: 5.0 * d,
                top: 8.0 * d,
                right: 9.0 * d,
                bottom: h - 8.0 * d,
            },
            radiusX: 2.0 * d,
            radiusY: 2.0 * d,
        };
        set_rgba(
            &self.brush,
            self.accent.0,
            self.accent.1,
            self.accent.2,
            240,
        );
        unsafe {
            ctx.FillRoundedRectangle(&bar, &self.brush);
        }
        let pad_x = 16.0 * d;
        let pad_y = 9.0 * d;
        let meta_h = 16.0 * d;
        draw_text(
            ctx,
            gfx,
            &self.brush,
            &self.meta,
            9.5 * d,
            true,
            0,
            false,
            D2D_RECT_F {
                left: pad_x,
                top: pad_y,
                right: w - 10.0 * d,
                bottom: pad_y + meta_h,
            },
            (self.accent.0, self.accent.1, self.accent.2, 245),
        );
        let line_h = 16.5 * d;
        for (i, ln) in self.lines.iter().enumerate() {
            let y1 = pad_y + meta_h + 4.0 * d + (i as f32) * line_h;
            draw_text(
                ctx,
                gfx,
                &self.brush,
                ln,
                10.8 * d,
                false,
                0,
                false,
                D2D_RECT_F {
                    left: pad_x,
                    top: y1,
                    right: w - 10.0 * d,
                    bottom: y1 + line_h,
                },
                (248, 250, 252, 255),
            );
        }
        let _ = self.surface.end_draw_and_present();
    }
}

pub struct SharedWidgetRuntime {
    pub dock_hwnd: HWND,
    pub sw_running: bool,
    pub sw_acc_ms: u64,
    pub sw_started_at: Option<Instant>,
    pub sw_laps: Vec<u64>,
    pub sw_view: StopwatchView,
    pub sw_alarm_page: usize,
    pub sw_lap_scroll: usize,
    pub sw_confirming_alarm: bool,
    pub alerts: TimeAlertsManager,
    pub todo_input: String,
    pub todo_input_active: bool,
    pub todo_edit_task_id: Option<String>,
    pub todo_edit_buf: String,
    pub todo_rename_nb_id: Option<String>,
    pub todo_rename_buf: String,
    pub todo_create_tag_target_tid: Option<String>,
    pub todo_create_tag_buf: String,
    pub todo_create_tag_color_idx: usize,
    pub todo_scroll: usize,
    pub todo_tag_idx: usize,
    pub todo_hover_zone: Option<TodoHoverZone>,
    pub todo_hover_task_id: Option<String>,
    pub todo_hover_since: Option<Instant>,
    pub todo_hover_anchor: POINT,
    pub todo_hover_host_rect: Option<(i32, i32)>,
    todo_tooltip: Option<Box<TodoTooltipWindow>>,
    pub todo_drag_task_id: Option<String>,
    pub todo_drag_start_y: f32,
    pub todo_drag_cur_y: f32,
    pub todo_drag_active: bool,
    pub todo_drag_target_slot: Option<usize>,
    pub note_edit_id: Option<String>,
    pub note_edit_buf: String,
    pub note_search_active: bool,
    pub note_search_query: String,
    pub note_copied_until: Option<Instant>,
    pub minidock_hover_idx: Option<usize>,
    pub weather: WeatherCache,
    pub stats_sampler: SystemStatsSampler,
    pub stats: SystemStats,
    pub last_stats_at: Option<Instant>,
    pub icon_bitmaps: HashMap<String, ID2D1Bitmap1>,
    pub icon_failed: HashSet<String>,
    pub bg_bitmaps: HashMap<String, ID2D1Bitmap1>,
    pub bg_failed: HashSet<String>,
}

impl Default for SharedWidgetRuntime {
    fn default() -> Self {
        Self::new()
    }
}

impl SharedWidgetRuntime {
    pub fn new() -> Self {
        let mut sampler = SystemStatsSampler::new();
        let stats = sampler.sample();
        Self {
            dock_hwnd: HWND::default(),
            sw_running: false,
            sw_acc_ms: 0,
            sw_started_at: None,
            sw_laps: Vec::new(),
            sw_view: StopwatchView::Stopwatch,
            sw_alarm_page: 0,
            sw_lap_scroll: 0,
            sw_confirming_alarm: false,
            alerts: TimeAlertsManager::new(),
            todo_input: String::new(),
            todo_input_active: false,
            todo_edit_task_id: None,
            todo_edit_buf: String::new(),
            todo_rename_nb_id: None,
            todo_rename_buf: String::new(),
            todo_create_tag_target_tid: None,
            todo_create_tag_buf: String::new(),
            todo_create_tag_color_idx: 0,
            todo_scroll: 0,
            todo_tag_idx: 3, // "normal" por defecto
            todo_hover_zone: None,
            todo_hover_task_id: None,
            todo_hover_since: None,
            todo_hover_anchor: POINT::default(),
            todo_hover_host_rect: None,
            todo_tooltip: None,
            todo_drag_task_id: None,
            todo_drag_start_y: 0.0,
            todo_drag_cur_y: 0.0,
            todo_drag_active: false,
            todo_drag_target_slot: None,
            note_edit_id: None,
            note_edit_buf: String::new(),
            note_search_active: false,
            note_search_query: String::new(),
            note_copied_until: None,
            minidock_hover_idx: None,
            weather: WeatherCache::new(),
            stats_sampler: sampler,
            stats,
            last_stats_at: None,
            icon_bitmaps: HashMap::new(),
            icon_failed: HashSet::new(),
            bg_bitmaps: HashMap::new(),
            bg_failed: HashSet::new(),
        }
    }

    pub fn hide_todo_tooltip(&mut self) {
        self.todo_hover_task_id = None;
        self.todo_hover_since = None;
        self.todo_tooltip = None;
    }

    pub fn has_active_inline_edit(&self) -> bool {
        self.todo_input_active
            || self.todo_edit_task_id.is_some()
            || self.todo_rename_nb_id.is_some()
            || self.todo_create_tag_target_tid.is_some()
            || self.note_edit_id.is_some()
            || self.note_search_active
    }

    pub fn current_stopwatch_ms(&self) -> u64 {
        if self.sw_running {
            if let Some(t0) = self.sw_started_at {
                return self.sw_acc_ms + (t0.elapsed().as_millis() as u64);
            }
        }
        self.sw_acc_ms
    }

    pub fn refresh_stats_if_needed(&mut self, min_interval_ms: u64) {
        let due = self
            .last_stats_at
            .map(|t| t.elapsed() >= Duration::from_millis(min_interval_ms.max(400)))
            .unwrap_or(true);
        if due {
            self.stats = self.stats_sampler.sample();
            self.last_stats_at = Some(Instant::now());
        }
    }

    fn get_or_load_icon(
        &mut self,
        gfx: &GfxContext,
        target: &str,
        args: &str,
        icon_path: &str,
        px: u32,
        log: &mut dyn FnMut(&str),
    ) -> Option<ID2D1Bitmap1> {
        let key = format!(
            "{}|{}|{}",
            icon_path.trim().to_ascii_lowercase(),
            target.trim().to_ascii_lowercase(),
            args.trim()
        );
        if let Some(bmp) = self.icon_bitmaps.get(&key) {
            return Some(bmp.clone());
        }
        if self.icon_failed.contains(&key) {
            return None;
        }
        let wic: Option<IWICImagingFactory> =
            unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }.ok();
        let factory = wic.as_ref()?;
        if !icon_path.trim().is_empty() {
            let (bmp, _) = load_png_bitmap(factory, &gfx.d2d_ctx, icon_path, px, log);
            if let Some(b) = bmp {
                self.icon_bitmaps.insert(key, b.clone());
                return Some(b);
            }
        }
        if !target.trim().is_empty() {
            let cache = data_dir().join("cache").join("icons");
            if let Some(png) = icon_extract::extract_icon_to_png(target, args, &cache, px.max(48)) {
                let s = png.to_string_lossy().to_string();
                let (bmp, _) = load_png_bitmap(factory, &gfx.d2d_ctx, &s, px, log);
                if let Some(b) = bmp {
                    self.icon_bitmaps.insert(key, b.clone());
                    return Some(b);
                }
            }
        }
        self.icon_failed.insert(key);
        None
    }

    pub fn get_or_load_bg_image(
        &mut self,
        gfx: &GfxContext,
        path: &str,
        log: &mut dyn FnMut(&str),
    ) -> Option<ID2D1Bitmap1> {
        let trimmed = path.trim();
        if trimmed.is_empty() {
            return None;
        }
        let key = trimmed.to_ascii_lowercase();
        if let Some(bmp) = self.bg_bitmaps.get(&key) {
            return Some(bmp.clone());
        }
        if self.bg_failed.contains(&key) {
            return None;
        }
        let wic: Option<IWICImagingFactory> =
            unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }.ok();
        if let Some(factory) = wic.as_ref() {
            let (bmp, _) = load_png_bitmap(factory, &gfx.d2d_ctx, trimmed, 1024, log);
            if let Some(b) = bmp {
                self.bg_bitmaps.insert(key, b.clone());
                return Some(b);
            }
        }
        self.bg_failed.insert(key);
        None
    }
}

pub fn widget_natural_size(cfg: &Config, id: &str, panel_inner_w: Option<f32>) -> (f32, f32) {
    widget_natural_size_with_runtime(cfg, id, panel_inner_w, None)
}

pub fn widget_natural_size_with_runtime(
    cfg: &Config,
    id: &str,
    panel_inner_w: Option<f32>,
    runtime_opt: Option<&SharedWidgetRuntime>,
) -> (f32, f32) {
    let dpi = system_dpi_scale();
    let root = cfg.raw_data();
    let wobj = root.get("widgets").and_then(|w| w.get(id));
    let get_f = |k: &str, def: f64| -> f32 {
        wobj.and_then(|o| o.get(k))
            .and_then(|v| v.as_f64())
            .unwrap_or(def) as f32
    };
    let get_b = |k: &str, def: bool| -> bool {
        wobj.and_then(|o| o.get(k))
            .and_then(|v| v.as_bool())
            .unwrap_or(def)
    };
    let size_scale = get_f("size_scale", 1.0).clamp(0.65, 2.0);
    let minimized = get_b("minimized", false);
    let cw = get_f("custom_w", 0.0);
    let ch = get_f("custom_h", 0.0);
    let has_custom = panel_inner_w.is_none() && cw >= 120.0 && ch >= 64.0;

    let (nat_w, nat_h) = match id {
        "clock" => {
            if has_custom {
                (cw.clamp(140.0, 1200.0), ch.clamp(76.0, 720.0))
            } else {
                let preset = wobj
                    .and_then(|o| o.get("aspect_preset"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("auto")
                    .trim()
                    .to_ascii_lowercase();
                let (bw, bh) = match preset.as_str() {
                    "wide" => (330.0f32, 114.0f32),
                    "card" => (224.0, 168.0),
                    "square" => (196.0, 196.0),
                    _ => (274.0, 122.0),
                };
                (
                    (bw * size_scale * dpi).clamp(160.0 * dpi, 640.0 * dpi),
                    (bh * size_scale * dpi).clamp(96.0 * dpi, 380.0 * dpi),
                )
            }
        }
        "battery" => {
            let bstyle = wobj
                .and_then(|o| o.get("battery_style"))
                .and_then(|v| v.as_str())
                .unwrap_or("anillo")
                .trim()
                .to_ascii_lowercase();
            let (bw, bh) = match bstyle.as_str() {
                "pildora" => (210.0, 68.0),
                "vertical" => (190.0, 148.0),
                "arco" | "anillo" => (240.0, 118.0),
                "tarjeta" => (256.0, 122.0),
                _ => (240.0, 102.0),
            };
            if has_custom {
                (cw.clamp(140.0, 800.0), ch.clamp(68.0, 500.0))
            } else {
                (bw * size_scale * dpi, bh * size_scale * dpi)
            }
        }
        "system_monitor" => {
            if has_custom {
                (cw.clamp(180.0, 800.0), ch.clamp(96.0, 500.0))
            } else {
                (260.0 * size_scale * dpi, 134.0 * size_scale * dpi)
            }
        }
        "world_clock" => {
            let cnt = wobj
                .and_then(|o| o.get("cities"))
                .and_then(|v| v.as_array())
                .map(|a| a.len().clamp(1, 6))
                .unwrap_or(3);
            if has_custom {
                (cw.clamp(180.0, 800.0), ch.clamp(96.0, 640.0))
            } else {
                (
                    290.0 * size_scale * dpi,
                    (58.0 + (cnt as f32) * 48.0) * size_scale * dpi,
                )
            }
        }
        "stopwatch" => {
            let view = runtime_opt
                .map(|r| r.sw_view)
                .unwrap_or(StopwatchView::Stopwatch);
            let num_alarms = runtime_opt
                .map(|r| r.alerts.alarm_keys().len())
                .unwrap_or(0);
            let num_laps = runtime_opt.map(|r| r.sw_laps.len()).unwrap_or(0);
            let base_h = match view {
                StopwatchView::Alarm => {
                    let count = num_alarms.min(4) as f32;
                    (91.0 + 57.0 * count).max(168.0)
                }
                StopwatchView::Stopwatch => {
                    if panel_inner_w.is_some() {
                        168.0
                    } else {
                        let shown_laps = if has_custom {
                            num_laps.min(1)
                        } else {
                            num_laps.min(4)
                        };
                        168.0 + (shown_laps as f32) * 23.0
                    }
                }
                StopwatchView::Countdown => 172.0,
            };
            if has_custom && panel_inner_w.is_none() {
                (
                    cw.clamp(180.0, 800.0),
                    ch.max(base_h * size_scale * dpi).clamp(110.0, 620.0),
                )
            } else {
                (280.0 * size_scale * dpi, base_h * size_scale * dpi)
            }
        }
        "weather" => {
            let layout = wobj
                .and_then(|o| o.get("city_layout"))
                .and_then(|v| v.as_str())
                .unwrap_or("list");
            let locs_cnt = weather_locations(wobj).len().clamp(1, 3);
            let shown_rows = if layout.eq_ignore_ascii_case("tabs") {
                1usize
            } else {
                locs_cnt
            };
            let tabs_h = if layout.eq_ignore_ascii_case("tabs") && locs_cnt > 1 {
                26.0
            } else {
                0.0
            };
            if has_custom {
                (cw.clamp(180.0, 860.0), ch.clamp(84.0, 560.0))
            } else {
                (
                    290.0 * size_scale * dpi,
                    (58.0 + tabs_h + (shown_rows as f32) * 88.0) * size_scale * dpi,
                )
            }
        }
        "todo_list" => {
            let font_scale = get_f("font_scale", 1.0).clamp(0.60, 1.85);
            let item_spacing = get_f("item_spacing", 1.0).clamp(0.55, 2.5);
            let card_w = panel_inner_w.unwrap_or(320.0 * size_scale * dpi);
            let pad = 12.0 * dpi;
            let virt_inner = D2D_RECT_F {
                left: pad,
                top: pad,
                right: (card_w - pad).max(pad + 160.0 * dpi),
                bottom: 2400.0 * dpi,
            };
            let list_top = todo_list_top(cfg, virt_inner, dpi);
            let (_, total_list_h) =
                todo_compute_rows(cfg, virt_inner, dpi, font_scale, item_spacing, 0, false);
            let min_list_h = 64.0 * dpi;
            let footer_h = 44.0 * dpi;
            let auto_h = (list_top + total_list_h.max(min_list_h) + footer_h + pad)
                .clamp(220.0 * dpi, 760.0 * dpi);
            let auto_grow = get_b("auto_grow", false);
            if panel_inner_w.is_some() {
                (card_w, auto_h.clamp(220.0 * dpi, 720.0 * dpi))
            } else if has_custom {
                let h = if auto_grow {
                    ch.max(auto_h).clamp(200.0, 860.0)
                } else {
                    ch.clamp(200.0, 860.0)
                };
                (cw.clamp(220.0, 860.0), h)
            } else {
                (
                    320.0 * size_scale * dpi,
                    auto_h.clamp(240.0 * dpi, 560.0 * dpi),
                )
            }
        }
        "notes" => {
            if panel_inner_w.is_some() {
                (panel_inner_w.unwrap_or(304.0 * dpi), 380.0 * dpi)
            } else if has_custom {
                (cw.clamp(200.0, 860.0), ch.clamp(160.0, 760.0))
            } else {
                (310.0 * size_scale * dpi, 340.0 * size_scale * dpi)
            }
        }
        "quick_access" => {
            let cnt = wobj
                .and_then(|o| o.get("items"))
                .and_then(|v| v.as_array())
                .map(|a| a.len().max(1))
                .unwrap_or(2);
            let rows = cnt.div_ceil(4).clamp(1, 3);
            if has_custom {
                (cw.clamp(180.0, 860.0), ch.clamp(96.0, 560.0))
            } else {
                (
                    284.0 * size_scale * dpi,
                    (50.0 + (rows as f32) * 62.0) * size_scale * dpi,
                )
            }
        }
        "pwa_apps" => {
            let cnt = wobj
                .and_then(|o| o.get("apps"))
                .and_then(|v| v.as_array())
                .map(|a| a.len().max(1))
                .unwrap_or(3);
            let rows = cnt.div_ceil(3).clamp(1, 3);
            if has_custom {
                (cw.clamp(180.0, 860.0), ch.clamp(96.0, 560.0))
            } else {
                (
                    280.0 * size_scale * dpi,
                    (50.0 + (rows as f32) * 58.0) * size_scale * dpi,
                )
            }
        }
        "desktop_minidock" => {
            if has_custom {
                (cw.clamp(200.0, 960.0), ch.clamp(60.0, 200.0))
            } else {
                (330.0 * size_scale * dpi, 76.0 * size_scale * dpi)
            }
        }
        _ => (260.0 * dpi, 120.0 * dpi),
    };

    if let Some(pw) = panel_inner_w {
        (pw.max(200.0 * dpi), nat_h)
    } else if minimized {
        (nat_w.max(180.0 * dpi), (40.0 * dpi).round())
    } else {
        (nat_w, nat_h)
    }
}

pub fn widget_display_title(id: &str) -> &'static str {
    match id {
        "clock" => "Reloj",
        "battery" => "Batería",
        "system_monitor" => "Monitor del Sistema",
        "world_clock" => "Reloj Mundial",
        "stopwatch" => "Cronómetro",
        "weather" => "Clima",
        "todo_list" => "Lista de Tareas",
        "notes" => "Notas",
        "quick_access" => "Acceso Rápido",
        "pwa_apps" => "Web Apps (PWA)",
        "desktop_minidock" => "Mini Dockbar",
        _ => "Widget",
    }
}

fn minimize_btn_rect(rect: D2D_RECT_F, dpi: f32) -> D2D_RECT_F {
    let sz = 18.0 * dpi;
    let m = 8.0 * dpi;
    D2D_RECT_F {
        left: rect.right - m - sz,
        top: rect.top + m,
        right: rect.right - m,
        bottom: rect.top + m + sz,
    }
}

fn panel_gear_rect(rect: D2D_RECT_F, dpi: f32) -> D2D_RECT_F {
    let sz = 23.0 * dpi;
    let m = 9.0 * dpi;
    D2D_RECT_F {
        left: rect.right - m - sz,
        top: rect.top + m,
        right: rect.right - m,
        bottom: rect.top + m + sz,
    }
}

#[allow(clippy::too_many_arguments)]
pub fn draw_widget_card(
    ctx: &ID2D1DeviceContext,
    gfx: &GfxContext,
    brush: &ID2D1SolidColorBrush,
    stroke: &ID2D1StrokeStyle,
    cfg: &Config,
    id: &str,
    rect: D2D_RECT_F,
    runtime: &mut SharedWidgetRuntime,
    panel_ctx: Option<&PanelWidgetContext>,
    log: &mut dyn FnMut(&str),
) {
    let dpi = system_dpi_scale();
    let root = cfg.raw_data();
    let wobj = root.get("widgets").and_then(|w| w.get(id));
    let pa = panel_ctx.and_then(|_| {
        wobj.and_then(|o| o.get("panel_appearance"))
            .and_then(|v| v.as_object())
    });

    let style_name: &str = if let Some(pc) = panel_ctx {
        pa.and_then(|m| m.get("widget_style"))
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| {
                if !pc.widget_style.trim().is_empty() {
                    pc.widget_style.as_str()
                } else if !pc.panel_style.trim().is_empty() {
                    pc.panel_style.as_str()
                } else {
                    "cristal"
                }
            })
    } else {
        wobj.and_then(|o| o.get("widget_style"))
            .and_then(|v| v.as_str())
            .unwrap_or("cristal")
    };
    let op = if let Some(pc) = panel_ctx {
        pa.and_then(|m| m.get("opacity"))
            .and_then(|v| v.as_f64())
            .map(|v| v as f32)
            .unwrap_or(pc.widget_opacity)
            .clamp(0.12, 1.0)
    } else {
        wobj.and_then(|o| o.get("opacity"))
            .and_then(|v| v.as_f64())
            .unwrap_or(0.88) as f32
    }
    .clamp(0.12, 1.0);
    let bg_color: &str = if let Some(pc) = panel_ctx {
        if let Some(c) = pa.and_then(|m| m.get("bg_color")).and_then(|v| v.as_str()) {
            c
        } else if !pc.widget_color.trim().is_empty() {
            pc.widget_color.as_str()
        } else {
            pc.panel_color.as_str()
        }
    } else {
        wobj.and_then(|o| o.get("bg_color"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
    };
    let bg_image_path: &str = if panel_ctx.is_some() {
        pa.and_then(|m| m.get("bg_image"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
    } else {
        wobj.and_then(|o| o.get("bg_image"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
    };
    let bg_image_dim = wobj
        .and_then(|o| o.get("bg_image_dim"))
        .and_then(|v| v.as_f64())
        .unwrap_or(0.42) as f32;
    let bg_bmp = runtime.get_or_load_bg_image(gfx, bg_image_path, log);

    paint_surface_d2d(
        ctx,
        brush,
        stroke,
        rect,
        style_name,
        op,
        bg_color,
        bg_bmp.as_ref(),
        bg_image_dim,
        false,
        dpi,
    );

    let is_standalone = panel_ctx.is_none();
    let in_panel = panel_ctx.is_some();
    let minimized = is_standalone
        && wobj
            .and_then(|o| o.get("minimized"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

    unsafe {
        ctx.PushAxisAlignedClip(&rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
    }

    if minimized {
        let mbtn = minimize_btn_rect(rect, dpi);
        draw_text(
            ctx,
            gfx,
            brush,
            widget_display_title(id),
            11.5 * dpi,
            true,
            0,
            false,
            D2D_RECT_F {
                left: rect.left + 12.0 * dpi,
                top: rect.top,
                right: mbtn.left - 6.0 * dpi,
                bottom: rect.bottom,
            },
            (241, 245, 249, 235),
        );
        set_rgba(brush, 255, 255, 255, 26);
        unsafe {
            ctx.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: mbtn,
                    radiusX: 5.0 * dpi,
                    radiusY: 5.0 * dpi,
                },
                brush,
            );
        }
        draw_text(
            ctx,
            gfx,
            brush,
            "+",
            12.0 * dpi,
            true,
            1,
            false,
            mbtn,
            (248, 250, 252, 235),
        );
        unsafe {
            ctx.PopAxisAlignedClip();
        }
        return;
    }

    let font_scale = wobj
        .and_then(|o| o.get("font_scale"))
        .and_then(|v| v.as_f64())
        .unwrap_or(1.0)
        .clamp(0.60, 1.85) as f32;
    let item_spacing = wobj
        .and_then(|o| o.get("item_spacing"))
        .and_then(|v| v.as_f64())
        .unwrap_or(1.0)
        .clamp(0.55, 2.5) as f32;

    let pad = 12.0 * dpi;
    let inner = D2D_RECT_F {
        left: rect.left + pad,
        top: rect.top + pad,
        right: rect.right - pad,
        bottom: rect.bottom - pad,
    };

    match id {
        "clock" => draw_clock_widget(ctx, gfx, brush, stroke, wobj, inner, dpi, font_scale),
        "battery" => draw_battery_widget(ctx, gfx, brush, stroke, wobj, inner, dpi, font_scale),
        "system_monitor" => {
            runtime.refresh_stats_if_needed(1200);
            draw_system_monitor_widget(
                ctx,
                gfx,
                brush,
                runtime.stats,
                inner,
                dpi,
                font_scale,
                in_panel,
            );
        }
        "world_clock" => {
            draw_world_clock_widget(ctx, gfx, brush, wobj, inner, dpi, font_scale, item_spacing)
        }
        "stopwatch" => {
            draw_stopwatch_widget(ctx, gfx, brush, stroke, runtime, inner, dpi, font_scale)
        }
        "weather" => draw_weather_widget(
            ctx, gfx, brush, stroke, wobj, runtime, inner, dpi, font_scale,
        ),
        "todo_list" => draw_todo_widget(
            ctx,
            gfx,
            brush,
            stroke,
            cfg,
            runtime,
            inner,
            dpi,
            font_scale,
            item_spacing,
        ),
        "notes" => draw_notes_widget(ctx, gfx, brush, wobj, runtime, inner, dpi, font_scale),
        "quick_access" => draw_quick_access_widget(ctx, gfx, brush, wobj, runtime, inner, dpi, log),
        "pwa_apps" => draw_pwa_widget(ctx, gfx, brush, wobj, runtime, inner, dpi, log),
        "desktop_minidock" => {
            draw_minidock_widget(ctx, gfx, brush, stroke, runtime, inner, dpi, item_spacing)
        }
        _ => {}
    }

    if in_panel && PANEL_GEAR_WIDGETS.contains(&id) {
        let gr = panel_gear_rect(rect, dpi);
        set_rgba(brush, 148, 163, 184, 30);
        unsafe {
            ctx.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: gr,
                    radiusX: 6.0 * dpi,
                    radiusY: 6.0 * dpi,
                },
                brush,
            );
        }
        draw_text(
            ctx,
            gfx,
            brush,
            "⚙",
            11.0 * dpi,
            false,
            1,
            false,
            gr,
            (226, 232, 240, 235),
        );
    }

    if is_standalone {
        let mbtn = minimize_btn_rect(rect, dpi);
        set_rgba(brush, 255, 255, 255, 18);
        unsafe {
            ctx.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: mbtn,
                    radiusX: 5.0 * dpi,
                    radiusY: 5.0 * dpi,
                },
                brush,
            );
        }
        draw_text(
            ctx,
            gfx,
            brush,
            "−",
            11.0 * dpi,
            true,
            1,
            false,
            mbtn,
            (226, 232, 240, 195),
        );
    }

    unsafe {
        ctx.PopAxisAlignedClip();
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_text_styled(
    ctx: &ID2D1DeviceContext,
    gfx: &GfxContext,
    brush: &ID2D1SolidColorBrush,
    family: &str,
    text: &str,
    size: f32,
    bold: bool,
    italic: bool,
    align: i32,
    wrap: bool,
    rect: D2D_RECT_F,
    rgba: (u8, u8, u8, u8),
) {
    let Ok(fmt) = gfx.create_text_format(family, size.max(6.0), bold, italic) else {
        return;
    };
    unsafe {
        let a = match align {
            1 => DWRITE_TEXT_ALIGNMENT_CENTER,
            2 => DWRITE_TEXT_ALIGNMENT_TRAILING,
            _ => DWRITE_TEXT_ALIGNMENT_LEADING,
        };
        let _ = fmt.SetTextAlignment(a);
        let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let _ = fmt.SetWordWrapping(if wrap {
            DWRITE_WORD_WRAPPING_WRAP
        } else {
            DWRITE_WORD_WRAPPING_NO_WRAP
        });
        set_rgba(brush, rgba.0, rgba.1, rgba.2, rgba.3);
        let u16s: Vec<u16> = text.encode_utf16().collect();
        ctx.DrawText(
            &u16s,
            &fmt,
            &rect,
            brush,
            D2D1_DRAW_TEXT_OPTIONS_CLIP,
            DWRITE_MEASURING_MODE_NATURAL,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_text(
    ctx: &ID2D1DeviceContext,
    gfx: &GfxContext,
    brush: &ID2D1SolidColorBrush,
    text: &str,
    size: f32,
    bold: bool,
    align: i32,
    wrap: bool,
    rect: D2D_RECT_F,
    rgba: (u8, u8, u8, u8),
) {
    draw_text_styled(
        ctx, gfx, brush, "Segoe UI", text, size, bold, false, align, wrap, rect, rgba,
    );
}

fn format_local_spanish_date(st: &windows::Win32::Foundation::SYSTEMTIME) -> String {
    const DAYS: [&str; 7] = [
        "Domingo",
        "Lunes",
        "Martes",
        "Miércoles",
        "Jueves",
        "Viernes",
        "Sábado",
    ];
    const MONTHS: [&str; 12] = [
        "ene", "feb", "mar", "abr", "may", "jun", "jul", "ago", "sep", "oct", "nov", "dic",
    ];
    let d_name = DAYS.get(usize::from(st.wDayOfWeek)).copied().unwrap_or("");
    let m_idx = usize::from(st.wMonth).saturating_sub(1);
    let m_name = MONTHS.get(m_idx).copied().unwrap_or("");
    format!("{d_name}, {} {m_name}", st.wDay)
}

#[allow(clippy::too_many_arguments)]
fn draw_arc_segments(
    ctx: &ID2D1DeviceContext,
    brush: &ID2D1SolidColorBrush,
    stroke: &ID2D1StrokeStyle,
    cx: f32,
    cy: f32,
    radius: f32,
    start_deg: f32,
    sweep_deg: f32,
    thickness: f32,
    rgba: (u8, u8, u8, u8),
) {
    if sweep_deg.abs() < 0.5 || radius <= 1.0 {
        return;
    }
    let steps = ((sweep_deg.abs() / 5.0).ceil() as usize).clamp(4, 96);
    set_rgba(brush, rgba.0, rgba.1, rgba.2, rgba.3);
    let mut prev: Option<Vector2> = None;
    for i in 0..=steps {
        let t = (i as f32) / (steps as f32);
        let rad = (start_deg + sweep_deg * t).to_radians();
        let pt = Vector2 {
            x: cx + radius * rad.cos(),
            y: cy + radius * rad.sin(),
        };
        if let Some(p0) = prev {
            unsafe {
                ctx.DrawLine(p0, pt, brush, thickness, Some(stroke));
            }
        }
        prev = Some(pt);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_clock_widget(
    ctx: &ID2D1DeviceContext,
    gfx: &GfxContext,
    brush: &ID2D1SolidColorBrush,
    stroke: &ID2D1StrokeStyle,
    wobj: Option<&Value>,
    inner: D2D_RECT_F,
    dpi: f32,
    font_scale: f32,
) {
    let style_raw = wobj
        .and_then(|o| o.get("clock_style"))
        .and_then(|v| v.as_str())
        .unwrap_or("moderno")
        .trim()
        .to_ascii_lowercase();
    let clock_24h = wobj
        .and_then(|o| o.get("format_24h"))
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let show_seconds = wobj
        .and_then(|o| o.get("show_seconds"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let show_date = wobj
        .and_then(|o| o.get("show_date"))
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let font_bold = wobj
        .and_then(|o| o.get("font_bold"))
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let font_family = wobj
        .and_then(|o| o.get("font_family"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("Segoe UI");
    let alignment = match wobj
        .and_then(|o| o.get("alignment"))
        .and_then(|v| v.as_str())
        .unwrap_or("center")
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "left" | "izquierda" => 0,
        "right" | "derecha" => 2,
        _ => 1,
    };
    let time_rgb = parse_hex_rgb(
        wobj.and_then(|o| o.get("time_color"))
            .and_then(|v| v.as_str())
            .unwrap_or("#f8fafc"),
    );
    let date_rgb = parse_hex_rgb(
        wobj.and_then(|o| o.get("date_color"))
            .and_then(|v| v.as_str())
            .unwrap_or("#cbd5e1"),
    );

    let st = unsafe { GetLocalTime() };
    let hh24 = i32::from(st.wHour);
    let mm = i32::from(st.wMinute);
    let ss = i32::from(st.wSecond);
    let (hh_disp, ampm) = if clock_24h {
        (hh24, "")
    } else {
        let h12 = match hh24 % 12 {
            0 => 12,
            v => v,
        };
        (h12, if hh24 >= 12 { " PM" } else { " AM" })
    };
    let time_str = if show_seconds {
        format!("{hh_disp:02}:{mm:02}:{ss:02}{ampm}")
    } else {
        format!("{hh_disp:02}:{mm:02}{ampm}")
    };
    let date_str = format_local_spanish_date(&st);

    let w = (inner.right - inner.left).max(40.0);
    let h = (inner.bottom - inner.top).max(30.0);

    // 4 estilos analógicos: analogico, analogico_suizo, analogico_clasico, analogico_neon
    if style_raw.starts_with("analogico") || style_raw == "analog" {
        let is_swiss = style_raw == "analogico_suizo";
        let is_classic = style_raw == "analogico_clasico";
        let is_neon = style_raw == "analogico_neon";
        let side_by_side = w > h * 1.45 && show_date;
        let dial_h = if side_by_side {
            h
        } else if show_date {
            (h - 22.0 * dpi).max(36.0)
        } else {
            h
        };
        let r = (dial_h.min(if side_by_side { w * 0.48 } else { w }) * 0.46).max(16.0);
        let cx = if side_by_side {
            inner.left + r + 8.0 * dpi
        } else {
            (inner.left + inner.right) * 0.5
        };
        let cy = inner.top + dial_h * 0.5;

        let dial = D2D1_ELLIPSE {
            point: Vector2 { x: cx, y: cy },
            radiusX: r,
            radiusY: r,
        };
        if is_neon {
            set_rgba(brush, time_rgb.0, time_rgb.1, time_rgb.2, 42);
            unsafe {
                ctx.DrawEllipse(&dial, brush, 5.0 * dpi, None);
            }
            set_rgba(brush, time_rgb.0, time_rgb.1, time_rgb.2, 235);
            unsafe {
                ctx.DrawEllipse(&dial, brush, 1.8 * dpi, None);
            }
        } else if is_swiss {
            set_rgba(brush, 248, 250, 252, 235);
            unsafe {
                ctx.FillEllipse(&dial, brush);
            }
            set_rgba(brush, 30, 41, 59, 180);
            unsafe {
                ctx.DrawEllipse(&dial, brush, 1.6 * dpi, None);
            }
        } else if is_classic {
            set_rgba(brush, 24, 20, 16, 150);
            unsafe {
                ctx.FillEllipse(&dial, brush);
            }
            set_rgba(brush, 212, 175, 95, 215);
            unsafe {
                ctx.DrawEllipse(&dial, brush, 1.8 * dpi, None);
            }
        } else {
            set_rgba(brush, 255, 255, 255, 16);
            unsafe {
                ctx.FillEllipse(&dial, brush);
            }
            set_rgba(brush, 255, 255, 255, 80);
            unsafe {
                ctx.DrawEllipse(&dial, brush, 1.3 * dpi, None);
            }
        }

        // 12 marcas horarias
        for i in 0..12 {
            let ang = ((i as f32) * 30.0 - 90.0).to_radians();
            let major = i % 3 == 0;
            let len = if major { r * 0.18 } else { r * 0.10 };
            let p1 = Vector2 {
                x: cx + (r - len - 2.0 * dpi) * ang.cos(),
                y: cy + (r - len - 2.0 * dpi) * ang.sin(),
            };
            let p2 = Vector2 {
                x: cx + (r - 2.5 * dpi) * ang.cos(),
                y: cy + (r - 2.5 * dpi) * ang.sin(),
            };
            if is_swiss {
                set_rgba(brush, 15, 23, 42, 230);
            } else if is_classic {
                set_rgba(brush, 212, 175, 95, if major { 235 } else { 155 });
            } else if is_neon {
                set_rgba(
                    brush,
                    time_rgb.0,
                    time_rgb.1,
                    time_rgb.2,
                    if major { 240 } else { 150 },
                );
            } else {
                set_rgba(brush, 241, 245, 249, if major { 220 } else { 125 });
            }
            unsafe {
                ctx.DrawLine(
                    p1,
                    p2,
                    brush,
                    if major { 2.2 * dpi } else { 1.1 * dpi },
                    Some(stroke),
                );
            }
        }

        let hr_ang = ((((hh24 % 12) as f32) + (mm as f32) / 60.0) * 30.0 - 90.0).to_radians();
        let min_ang = (((mm as f32) + (ss as f32) / 60.0) * 6.0 - 90.0).to_radians();
        let sec_ang = ((ss as f32) * 6.0 - 90.0).to_radians();

        let hand_rgb = if is_swiss {
            (15, 23, 42)
        } else if is_classic {
            (245, 222, 179)
        } else {
            time_rgb
        };
        set_rgba(brush, hand_rgb.0, hand_rgb.1, hand_rgb.2, 245);
        unsafe {
            ctx.DrawLine(
                Vector2 { x: cx, y: cy },
                Vector2 {
                    x: cx + r * 0.52 * hr_ang.cos(),
                    y: cy + r * 0.52 * hr_ang.sin(),
                },
                brush,
                3.0 * dpi,
                Some(stroke),
            );
            ctx.DrawLine(
                Vector2 { x: cx, y: cy },
                Vector2 {
                    x: cx + r * 0.74 * min_ang.cos(),
                    y: cy + r * 0.74 * min_ang.sin(),
                },
                brush,
                2.0 * dpi,
                Some(stroke),
            );
        }
        if show_seconds || is_swiss {
            let s_rgb = if is_swiss {
                (220, 38, 38)
            } else if is_neon {
                (244, 114, 182)
            } else {
                (239, 68, 68)
            };
            set_rgba(brush, s_rgb.0, s_rgb.1, s_rgb.2, 240);
            let tip = Vector2 {
                x: cx + r * 0.78 * sec_ang.cos(),
                y: cy + r * 0.78 * sec_ang.sin(),
            };
            unsafe {
                ctx.DrawLine(
                    Vector2 { x: cx, y: cy },
                    tip,
                    brush,
                    1.3 * dpi,
                    Some(stroke),
                );
                if is_swiss {
                    ctx.FillEllipse(
                        &D2D1_ELLIPSE {
                            point: Vector2 {
                                x: cx + r * 0.64 * sec_ang.cos(),
                                y: cy + r * 0.64 * sec_ang.sin(),
                            },
                            radiusX: 3.2 * dpi,
                            radiusY: 3.2 * dpi,
                        },
                        brush,
                    );
                }
            }
        }
        set_rgba(brush, hand_rgb.0, hand_rgb.1, hand_rgb.2, 255);
        unsafe {
            ctx.FillEllipse(
                &D2D1_ELLIPSE {
                    point: Vector2 { x: cx, y: cy },
                    radiusX: 2.8 * dpi,
                    radiusY: 2.8 * dpi,
                },
                brush,
            );
        }

        if show_date {
            if side_by_side {
                let tx = cx + r + 14.0 * dpi;
                draw_text_styled(
                    ctx,
                    gfx,
                    brush,
                    font_family,
                    &time_str,
                    (18.0 * dpi * font_scale).clamp(12.0 * dpi, 34.0 * dpi),
                    font_bold,
                    false,
                    0,
                    false,
                    D2D_RECT_F {
                        left: tx,
                        top: inner.top + h * 0.16,
                        right: inner.right,
                        bottom: inner.top + h * 0.56,
                    },
                    (time_rgb.0, time_rgb.1, time_rgb.2, 245),
                );
                draw_text_styled(
                    ctx,
                    gfx,
                    brush,
                    font_family,
                    &date_str,
                    (11.5 * dpi * font_scale).clamp(9.0 * dpi, 20.0 * dpi),
                    false,
                    false,
                    0,
                    false,
                    D2D_RECT_F {
                        left: tx,
                        top: inner.top + h * 0.56,
                        right: inner.right,
                        bottom: inner.bottom,
                    },
                    (date_rgb.0, date_rgb.1, date_rgb.2, 215),
                );
            } else {
                draw_text_styled(
                    ctx,
                    gfx,
                    brush,
                    font_family,
                    &date_str,
                    (11.0 * dpi * font_scale).clamp(9.0 * dpi, 18.0 * dpi),
                    false,
                    false,
                    1,
                    false,
                    D2D_RECT_F {
                        left: inner.left,
                        top: inner.bottom - 20.0 * dpi,
                        right: inner.right,
                        bottom: inner.bottom,
                    },
                    (date_rgb.0, date_rgb.1, date_rgb.2, 220),
                );
            }
        }
        return;
    }

    // Estilo FLIP (tarjetas mecánicas partidas con bisagra central)
    if style_raw == "flip" {
        let mut pairs = vec![format!("{hh_disp:02}"), format!("{mm:02}")];
        if show_seconds {
            pairs.push(format!("{ss:02}"));
        }
        let date_h = if show_date { 22.0 * dpi } else { 0.0 };
        let cards_h = (h - date_h - 6.0 * dpi).max(34.0);
        let gap = 8.0 * dpi;
        let card_w = ((w - gap * ((pairs.len() - 1) as f32)) / (pairs.len() as f32))
            .min(cards_h * 1.15)
            .max(36.0 * dpi);
        let total_w = card_w * (pairs.len() as f32) + gap * ((pairs.len() - 1) as f32);
        let ox = match alignment {
            0 => inner.left,
            2 => (inner.right - total_w).max(inner.left),
            _ => inner.left + ((w - total_w) * 0.5).max(0.0),
        };
        let top = inner.top + 2.0 * dpi;
        let digit_sz = (cards_h * 0.62 * font_scale).clamp(18.0 * dpi, cards_h * 0.78);
        for (i, pair) in pairs.iter().enumerate() {
            let x1 = ox + (i as f32) * (card_w + gap);
            let cr = D2D_RECT_F {
                left: x1,
                top,
                right: x1 + card_w,
                bottom: top + cards_h,
            };
            let rr = D2D1_ROUNDED_RECT {
                rect: cr,
                radiusX: 10.0 * dpi,
                radiusY: 10.0 * dpi,
            };
            set_rgba(brush, 15, 20, 30, 220);
            unsafe {
                ctx.FillRoundedRectangle(&rr, brush);
            }
            set_rgba(brush, 255, 255, 255, 36);
            unsafe {
                ctx.DrawRoundedRectangle(&rr, brush, 1.0 * dpi, None);
            }
            draw_text_styled(
                ctx,
                gfx,
                brush,
                "Segoe UI",
                pair,
                digit_sz,
                true,
                false,
                1,
                false,
                cr,
                (time_rgb.0, time_rgb.1, time_rgb.2, 250),
            );
            // Bisagra horizontal central
            let mid_y = (cr.top + cr.bottom) * 0.5;
            set_rgba(brush, 0, 0, 0, 155);
            unsafe {
                ctx.DrawLine(
                    Vector2 {
                        x: cr.left + 2.0,
                        y: mid_y,
                    },
                    Vector2 {
                        x: cr.right - 2.0,
                        y: mid_y,
                    },
                    brush,
                    1.6 * dpi,
                    None,
                );
            }
        }
        if show_date {
            draw_text_styled(
                ctx,
                gfx,
                brush,
                font_family,
                &date_str,
                (11.5 * dpi * font_scale).clamp(9.0 * dpi, 18.0 * dpi),
                false,
                false,
                alignment,
                false,
                D2D_RECT_F {
                    left: inner.left,
                    top: inner.bottom - date_h,
                    right: inner.right,
                    bottom: inner.bottom,
                },
                (date_rgb.0, date_rgb.1, date_rgb.2, 215),
            );
        }
        return;
    }

    // Estilos digitales: moderno, minimal, neon, clasico, led
    let date_h = if show_date {
        (22.0 * dpi * font_scale.min(1.35)).min(h * 0.30)
    } else {
        0.0
    };
    let time_rect = D2D_RECT_F {
        left: inner.left,
        top: inner.top,
        right: inner.right,
        bottom: inner.bottom - date_h,
    };
    let time_h = (time_rect.bottom - time_rect.top).max(24.0);
    let chars = time_str.chars().count().max(4) as f32;
    let base_sz = (time_h * 0.68).min((w / chars) * 1.48);
    let font_sz = (base_sz * font_scale.clamp(0.65, 1.85)).clamp(16.0 * dpi, time_h * 0.94);

    match style_raw.as_str() {
        "led" => {
            let ghost = if show_seconds { "88:88:88" } else { "88:88" };
            draw_text_styled(
                ctx,
                gfx,
                brush,
                "Consolas",
                ghost,
                font_sz * 0.92,
                true,
                false,
                alignment,
                false,
                time_rect,
                (time_rgb.0, time_rgb.1, time_rgb.2, 34),
            );
            draw_text_styled(
                ctx,
                gfx,
                brush,
                "Consolas",
                &time_str,
                font_sz * 0.92,
                true,
                false,
                alignment,
                false,
                time_rect,
                (time_rgb.0, time_rgb.1, time_rgb.2, 252),
            );
        }
        "neon" => {
            let glow_rect = D2D_RECT_F {
                left: time_rect.left + 1.5 * dpi,
                top: time_rect.top + 1.5 * dpi,
                right: time_rect.right + 1.5 * dpi,
                bottom: time_rect.bottom + 1.5 * dpi,
            };
            draw_text_styled(
                ctx,
                gfx,
                brush,
                font_family,
                &time_str,
                font_sz,
                true,
                false,
                alignment,
                false,
                glow_rect,
                (time_rgb.0, time_rgb.1, time_rgb.2, 82),
            );
            draw_text_styled(
                ctx,
                gfx,
                brush,
                font_family,
                &time_str,
                font_sz,
                true,
                false,
                alignment,
                false,
                time_rect,
                (
                    time_rgb.0.saturating_add(35),
                    time_rgb.1.saturating_add(35),
                    time_rgb.2.saturating_add(35),
                    255,
                ),
            );
        }
        "clasico" | "clásico" | "editorial" => {
            draw_text_styled(
                ctx,
                gfx,
                brush,
                "Georgia",
                &time_str,
                font_sz * 0.94,
                font_bold,
                false,
                alignment,
                false,
                time_rect,
                (time_rgb.0, time_rgb.1, time_rgb.2, 248),
            );
            if show_date {
                set_rgba(brush, 212, 175, 95, 130);
                let line_y = time_rect.bottom;
                unsafe {
                    ctx.DrawLine(
                        Vector2 {
                            x: inner.left + w * 0.08,
                            y: line_y,
                        },
                        Vector2 {
                            x: inner.right - w * 0.08,
                            y: line_y,
                        },
                        brush,
                        1.0 * dpi,
                        None,
                    );
                }
            }
        }
        "minimal" => {
            draw_text_styled(
                ctx,
                gfx,
                brush,
                "Segoe UI Light",
                &time_str,
                font_sz,
                false,
                false,
                alignment,
                false,
                time_rect,
                (time_rgb.0, time_rgb.1, time_rgb.2, 246),
            );
        }
        _ => {
            // "moderno" y fallback
            draw_text_styled(
                ctx,
                gfx,
                brush,
                font_family,
                &time_str,
                font_sz,
                font_bold,
                false,
                alignment,
                false,
                time_rect,
                (time_rgb.0, time_rgb.1, time_rgb.2, 250),
            );
        }
    }

    if show_date {
        let d_sz = (12.0 * dpi * font_scale.clamp(0.75, 1.45)).clamp(9.5 * dpi, date_h * 0.85);
        draw_text_styled(
            ctx,
            gfx,
            brush,
            if style_raw == "clasico" || style_raw == "clásico" {
                "Georgia"
            } else {
                font_family
            },
            &date_str,
            d_sz,
            false,
            style_raw == "clasico" || style_raw == "clásico",
            alignment,
            false,
            D2D_RECT_F {
                left: inner.left,
                top: time_rect.bottom + 2.0 * dpi,
                right: inner.right,
                bottom: inner.bottom,
            },
            (date_rgb.0, date_rgb.1, date_rgb.2, 220),
        );
    }
}

fn format_battery_remaining(
    st: &SYSTEM_POWER_STATUS,
    ok: bool,
    charging: bool,
    ac_missing: bool,
) -> String {
    if ac_missing {
        return "Corriente AC".to_string();
    }
    if charging {
        return "Cargando".to_string();
    }
    if ok && st.BatteryLifeTime != u32::MAX && st.BatteryLifeTime > 60 {
        let mins = st.BatteryLifeTime / 60;
        let hrs = mins / 60;
        let rem = mins % 60;
        if hrs > 0 {
            return format!("{hrs}h {rem:02}m rest.");
        }
        return format!("{rem} min rest.");
    }
    "En batería".to_string()
}

#[allow(clippy::too_many_arguments)]
fn draw_battery_widget(
    ctx: &ID2D1DeviceContext,
    gfx: &GfxContext,
    brush: &ID2D1SolidColorBrush,
    stroke: &ID2D1StrokeStyle,
    wobj: Option<&Value>,
    inner: D2D_RECT_F,
    dpi: f32,
    font_scale: f32,
) {
    let mut st = SYSTEM_POWER_STATUS::default();
    let ok = unsafe { GetSystemPowerStatus(&mut st) }.is_ok();
    let pct = if ok && st.BatteryLifePercent <= 100 {
        st.BatteryLifePercent
    } else {
        100
    };
    let charging = ok && st.ACLineStatus == 1;
    let ac_missing = ok && (st.BatteryFlag & 128) != 0;
    let accent = wobj
        .and_then(|o| o.get("accent_color"))
        .and_then(|v| v.as_str())
        .unwrap_or("#38bdf8");
    let bstyle = wobj
        .and_then(|o| o.get("battery_style"))
        .and_then(|v| v.as_str())
        .unwrap_or("anillo")
        .trim()
        .to_ascii_lowercase();
    let (ar, ag, ab) = if charging {
        (52, 211, 153)
    } else if pct <= 20 && !ac_missing {
        (248, 113, 113)
    } else {
        parse_hex_rgb(accent)
    };
    let ratio = f32::from(pct.min(100)) / 100.0;
    let status_txt = format_battery_remaining(&st, ok, charging, ac_missing);
    let pct_txt = if ac_missing {
        "AC".to_string()
    } else {
        format!("{pct}%")
    };
    let w = (inner.right - inner.left).max(40.0);
    let h = (inner.bottom - inner.top).max(30.0);

    match bstyle.as_str() {
        "anillo" | "ring" => {
            let r = (h * 0.42).min(w * 0.28).max(16.0 * dpi);
            let cx = inner.left + r + 6.0 * dpi;
            let cy = (inner.top + inner.bottom) * 0.5;
            let thick = (5.5 * dpi).max(3.0);
            draw_arc_segments(
                ctx,
                brush,
                stroke,
                cx,
                cy,
                r,
                -90.0,
                360.0,
                thick,
                (255, 255, 255, 32),
            );
            draw_arc_segments(
                ctx,
                brush,
                stroke,
                cx,
                cy,
                r,
                -90.0,
                360.0 * ratio.max(0.02),
                thick,
                (ar, ag, ab, 245),
            );
            draw_text(
                ctx,
                gfx,
                brush,
                if charging { "⚡" } else { &pct_txt },
                (12.5 * dpi * font_scale).clamp(10.0 * dpi, r * 0.85),
                true,
                1,
                false,
                D2D_RECT_F {
                    left: cx - r,
                    top: cy - r * 0.5,
                    right: cx + r,
                    bottom: cy + r * 0.5,
                },
                (248, 250, 252, 248),
            );
            let tx = cx + r + 14.0 * dpi;
            draw_text(
                ctx,
                gfx,
                brush,
                "BATERÍA",
                9.5 * dpi * font_scale.min(1.25),
                true,
                0,
                false,
                D2D_RECT_F {
                    left: tx,
                    top: inner.top + 4.0 * dpi,
                    right: inner.right - 22.0 * dpi,
                    bottom: inner.top + 20.0 * dpi,
                },
                (148, 163, 184, 220),
            );
            draw_text(
                ctx,
                gfx,
                brush,
                &pct_txt,
                (22.0 * dpi * font_scale).clamp(14.0 * dpi, 36.0 * dpi),
                true,
                0,
                false,
                D2D_RECT_F {
                    left: tx,
                    top: inner.top + 20.0 * dpi,
                    right: inner.right,
                    bottom: inner.top + 54.0 * dpi,
                },
                (248, 250, 252, 250),
            );
            draw_text(
                ctx,
                gfx,
                brush,
                &status_txt,
                10.5 * dpi * font_scale.min(1.25),
                false,
                0,
                false,
                D2D_RECT_F {
                    left: tx,
                    top: inner.bottom - 22.0 * dpi,
                    right: inner.right,
                    bottom: inner.bottom,
                },
                (ar, ag, ab, 225),
            );
        }
        "arco" => {
            let r = (h * 0.44).min(w * 0.34).max(18.0 * dpi);
            let cx = (inner.left + inner.right) * 0.5;
            let cy = inner.top + r + 8.0 * dpi;
            let thick = (6.0 * dpi).max(3.5);
            draw_arc_segments(
                ctx,
                brush,
                stroke,
                cx,
                cy,
                r,
                150.0,
                240.0,
                thick,
                (255, 255, 255, 32),
            );
            draw_arc_segments(
                ctx,
                brush,
                stroke,
                cx,
                cy,
                r,
                150.0,
                240.0 * ratio.max(0.02),
                thick,
                (ar, ag, ab, 245),
            );
            draw_text(
                ctx,
                gfx,
                brush,
                &pct_txt,
                (19.0 * dpi * font_scale).clamp(13.0 * dpi, 32.0 * dpi),
                true,
                1,
                false,
                D2D_RECT_F {
                    left: cx - r,
                    top: cy - 14.0 * dpi,
                    right: cx + r,
                    bottom: cy + 14.0 * dpi,
                },
                (248, 250, 252, 250),
            );
            draw_text(
                ctx,
                gfx,
                brush,
                &status_txt,
                10.0 * dpi * font_scale.min(1.25),
                false,
                1,
                false,
                D2D_RECT_F {
                    left: inner.left,
                    top: inner.bottom - 18.0 * dpi,
                    right: inner.right,
                    bottom: inner.bottom,
                },
                (148, 163, 184, 225),
            );
        }
        "segmentado" => {
            draw_text(
                ctx,
                gfx,
                brush,
                "BATERÍA",
                9.5 * dpi,
                true,
                0,
                false,
                D2D_RECT_F {
                    left: inner.left,
                    top: inner.top,
                    right: inner.right - 22.0 * dpi,
                    bottom: inner.top + 16.0 * dpi,
                },
                (148, 163, 184, 220),
            );
            let seg_big = if charging {
                format!("{pct_txt} ⚡")
            } else {
                pct_txt.clone()
            };
            draw_text(
                ctx,
                gfx,
                brush,
                &seg_big,
                20.0 * dpi * font_scale,
                true,
                0,
                false,
                D2D_RECT_F {
                    left: inner.left,
                    top: inner.top + 16.0 * dpi,
                    right: inner.left + w * 0.52,
                    bottom: inner.top + 46.0 * dpi,
                },
                (248, 250, 252, 250),
            );
            draw_text(
                ctx,
                gfx,
                brush,
                &status_txt,
                10.0 * dpi,
                false,
                2,
                false,
                D2D_RECT_F {
                    left: inner.left + w * 0.45,
                    top: inner.top + 22.0 * dpi,
                    right: inner.right,
                    bottom: inner.top + 44.0 * dpi,
                },
                (148, 163, 184, 215),
            );
            let segs = 10usize;
            let gap = 4.0 * dpi;
            let sw = ((w - gap * ((segs - 1) as f32)) / (segs as f32)).max(4.0);
            let filled = ((ratio * (segs as f32)).round() as usize).clamp(1, segs);
            let top = inner.bottom - 18.0 * dpi;
            let bot = inner.bottom - 4.0 * dpi;
            for i in 0..segs {
                let sx = inner.left + (i as f32) * (sw + gap);
                if i < filled {
                    set_rgba(brush, ar, ag, ab, 238);
                } else {
                    set_rgba(brush, 255, 255, 255, 28);
                }
                unsafe {
                    ctx.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: sx,
                                top,
                                right: sx + sw,
                                bottom: bot,
                            },
                            radiusX: 3.0 * dpi,
                            radiusY: 3.0 * dpi,
                        },
                        brush,
                    );
                }
            }
        }
        "vertical" => {
            let bw = (38.0 * dpi).min(w * 0.34);
            let cap_h = 5.0 * dpi;
            let bx = inner.left + 6.0 * dpi;
            let body = D2D_RECT_F {
                left: bx,
                top: inner.top + cap_h + 2.0 * dpi,
                right: bx + bw,
                bottom: inner.bottom - 4.0 * dpi,
            };
            let cap = D2D_RECT_F {
                left: bx + bw * 0.28,
                top: inner.top,
                right: bx + bw * 0.72,
                bottom: inner.top + cap_h + 2.0 * dpi,
            };
            set_rgba(brush, 255, 255, 255, 95);
            unsafe {
                ctx.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: cap,
                        radiusX: 2.0 * dpi,
                        radiusY: 2.0 * dpi,
                    },
                    brush,
                );
                ctx.DrawRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: body,
                        radiusX: 7.0 * dpi,
                        radiusY: 7.0 * dpi,
                    },
                    brush,
                    1.6 * dpi,
                    None,
                );
            }
            let pad_in = 3.0 * dpi;
            let fill_max_h = (body.bottom - body.top - pad_in * 2.0).max(4.0);
            let fill_h = (fill_max_h * ratio).max(4.0);
            set_rgba(brush, ar, ag, ab, 235);
            unsafe {
                ctx.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: body.left + pad_in,
                            top: body.bottom - pad_in - fill_h,
                            right: body.right - pad_in,
                            bottom: body.bottom - pad_in,
                        },
                        radiusX: 4.5 * dpi,
                        radiusY: 4.5 * dpi,
                    },
                    brush,
                );
            }
            let tx = body.right + 14.0 * dpi;
            draw_text(
                ctx,
                gfx,
                brush,
                &pct_txt,
                22.0 * dpi * font_scale,
                true,
                0,
                false,
                D2D_RECT_F {
                    left: tx,
                    top: inner.top + h * 0.16,
                    right: inner.right,
                    bottom: inner.top + h * 0.58,
                },
                (248, 250, 252, 250),
            );
            draw_text(
                ctx,
                gfx,
                brush,
                &status_txt,
                10.5 * dpi,
                false,
                0,
                false,
                D2D_RECT_F {
                    left: tx,
                    top: inner.top + h * 0.58,
                    right: inner.right,
                    bottom: inner.bottom,
                },
                (ar, ag, ab, 225),
            );
        }
        "pildora" | "pill" => {
            let cy = (inner.top + inner.bottom) * 0.5;
            let bh = 14.0 * dpi;
            let pill_big = if charging {
                format!("⚡ {pct_txt}")
            } else {
                pct_txt.clone()
            };
            draw_text(
                ctx,
                gfx,
                brush,
                &pill_big,
                16.0 * dpi * font_scale,
                true,
                0,
                false,
                D2D_RECT_F {
                    left: inner.left,
                    top: inner.top,
                    right: inner.left + w * 0.46,
                    bottom: inner.bottom,
                },
                (248, 250, 252, 250),
            );
            let bar = D2D_RECT_F {
                left: inner.left + w * 0.44,
                top: cy - bh * 0.5,
                right: inner.right - 22.0 * dpi,
                bottom: cy + bh * 0.5,
            };
            set_rgba(brush, 255, 255, 255, 32);
            unsafe {
                ctx.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: bar,
                        radiusX: bh * 0.5,
                        radiusY: bh * 0.5,
                    },
                    brush,
                );
            }
            let fw = (bar.right - bar.left) * ratio.max(0.06);
            set_rgba(brush, ar, ag, ab, 240);
            unsafe {
                ctx.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: bar.left,
                            top: bar.top,
                            right: bar.left + fw,
                            bottom: bar.bottom,
                        },
                        radiusX: bh * 0.5,
                        radiusY: bh * 0.5,
                    },
                    brush,
                );
            }
        }
        _ => {
            // "neon", "tarjeta", "barra" y fallback
            let is_neon = bstyle == "neon";
            let is_card = bstyle == "tarjeta";
            draw_text(
                ctx,
                gfx,
                brush,
                "BATERÍA",
                9.5 * dpi,
                true,
                0,
                false,
                D2D_RECT_F {
                    left: inner.left,
                    top: inner.top,
                    right: inner.right - 24.0 * dpi,
                    bottom: inner.top + 16.0 * dpi,
                },
                (148, 163, 184, 220),
            );
            let big = if charging && !ac_missing {
                format!("{pct_txt} ⚡")
            } else {
                pct_txt
            };
            draw_text(
                ctx,
                gfx,
                brush,
                &big,
                22.0 * dpi * font_scale,
                true,
                0,
                false,
                D2D_RECT_F {
                    left: inner.left,
                    top: inner.top + 16.0 * dpi,
                    right: inner.left + w * 0.56,
                    bottom: inner.top + 50.0 * dpi,
                },
                if is_neon {
                    (ar, ag, ab, 255)
                } else {
                    (248, 250, 252, 248)
                },
            );
            if is_card {
                let badge = D2D_RECT_F {
                    left: inner.right - 88.0 * dpi,
                    top: inner.top + 22.0 * dpi,
                    right: inner.right,
                    bottom: inner.top + 44.0 * dpi,
                };
                set_rgba(brush, ar, ag, ab, 48);
                unsafe {
                    ctx.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: badge,
                            radiusX: 10.0 * dpi,
                            radiusY: 10.0 * dpi,
                        },
                        brush,
                    );
                }
                draw_text(
                    ctx,
                    gfx,
                    brush,
                    &status_txt,
                    9.5 * dpi,
                    true,
                    1,
                    false,
                    badge,
                    (ar, ag, ab, 245),
                );
            } else {
                draw_text(
                    ctx,
                    gfx,
                    brush,
                    &status_txt,
                    10.5 * dpi,
                    false,
                    2,
                    false,
                    D2D_RECT_F {
                        left: inner.left + w * 0.48,
                        top: inner.top + 22.0 * dpi,
                        right: inner.right,
                        bottom: inner.top + 46.0 * dpi,
                    },
                    (148, 163, 184, 220),
                );
            }
            let bar_h = 10.0 * dpi;
            let bar_bg = D2D_RECT_F {
                left: inner.left,
                top: inner.bottom - bar_h - 4.0 * dpi,
                right: inner.right,
                bottom: inner.bottom - 4.0 * dpi,
            };
            set_rgba(brush, 255, 255, 255, 32);
            unsafe {
                ctx.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: bar_bg,
                        radiusX: bar_h * 0.5,
                        radiusY: bar_h * 0.5,
                    },
                    brush,
                );
            }
            let fill_w = (bar_bg.right - bar_bg.left) * ratio.max(0.03);
            let fill_r = D2D_RECT_F {
                left: bar_bg.left,
                top: bar_bg.top,
                right: bar_bg.left + fill_w,
                bottom: bar_bg.bottom,
            };
            if is_neon {
                set_rgba(brush, ar, ag, ab, 75);
                unsafe {
                    ctx.DrawRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: fill_r,
                            radiusX: bar_h * 0.5,
                            radiusY: bar_h * 0.5,
                        },
                        brush,
                        4.0 * dpi,
                        None,
                    );
                }
            }
            set_rgba(brush, ar, ag, ab, 242);
            unsafe {
                ctx.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: fill_r,
                        radiusX: bar_h * 0.5,
                        radiusY: bar_h * 0.5,
                    },
                    brush,
                );
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_system_monitor_widget(
    ctx: &ID2D1DeviceContext,
    gfx: &GfxContext,
    brush: &ID2D1SolidColorBrush,
    stats: SystemStats,
    inner: D2D_RECT_F,
    dpi: f32,
    font_scale: f32,
    reserve_gear: bool,
) {
    let title_reserve = if reserve_gear { 32.0 * dpi } else { 22.0 * dpi };
    let title = if reserve_gear && (inner.right - inner.left - title_reserve) < 175.0 * dpi {
        "RENDIMIENTO"
    } else {
        "MONITOR DEL SISTEMA"
    };
    draw_text(
        ctx,
        gfx,
        brush,
        title,
        10.0 * dpi * font_scale.min(1.25),
        true,
        0,
        false,
        D2D_RECT_F {
            left: inner.left,
            top: inner.top,
            right: (inner.right - title_reserve).max(inner.left + 40.0 * dpi),
            bottom: inner.top + 18.0 * dpi,
        },
        (148, 163, 184, 220),
    );

    let rows = [
        (
            "CPU",
            stats.cpu_pct,
            format!("{:.0}%", stats.cpu_pct),
            (96, 165, 250),
        ),
        (
            "RAM",
            stats.ram_pct,
            format!(
                "{:.1}/{:.0} GB ({:.0}%)",
                stats.ram_used_gb, stats.ram_total_gb, stats.ram_pct
            ),
            (52, 211, 153),
        ),
    ];
    for (i, (label, pct, txt, rgb)) in rows.iter().enumerate() {
        let y = inner.top + (24.0 + (i as f32) * 44.0) * dpi;
        draw_text(
            ctx,
            gfx,
            brush,
            label,
            12.0 * dpi * font_scale,
            true,
            0,
            false,
            D2D_RECT_F {
                left: inner.left,
                top: y,
                right: inner.left + 60.0 * dpi,
                bottom: y + 18.0 * dpi,
            },
            (226, 232, 240, 235),
        );
        draw_text(
            ctx,
            gfx,
            brush,
            txt,
            11.5 * dpi * font_scale,
            false,
            2,
            false,
            D2D_RECT_F {
                left: inner.left + 60.0 * dpi,
                top: y,
                right: inner.right,
                bottom: y + 18.0 * dpi,
            },
            (203, 213, 225, 230),
        );
        let bg = D2D_RECT_F {
            left: inner.left,
            top: y + 22.0 * dpi,
            right: inner.right,
            bottom: y + 30.0 * dpi,
        };
        set_rgba(brush, 255, 255, 255, 28);
        unsafe {
            ctx.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: bg,
                    radiusX: 4.0 * dpi,
                    radiusY: 4.0 * dpi,
                },
                brush,
            );
        }
        let fill_w = (bg.right - bg.left) * (pct / 100.0).clamp(0.02, 1.0);
        set_rgba(brush, rgb.0, rgb.1, rgb.2, 230);
        unsafe {
            ctx.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: bg.left,
                        top: bg.top,
                        right: bg.left + fill_w,
                        bottom: bg.bottom,
                    },
                    radiusX: 4.0 * dpi,
                    radiusY: 4.0 * dpi,
                },
                brush,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_world_clock_widget(
    ctx: &ID2D1DeviceContext,
    gfx: &GfxContext,
    brush: &ID2D1SolidColorBrush,
    wobj: Option<&Value>,
    inner: D2D_RECT_F,
    dpi: f32,
    font_scale: f32,
    item_spacing: f32,
) {
    draw_text(
        ctx,
        gfx,
        brush,
        "Hora mundial",
        13.0 * dpi * font_scale.min(1.2),
        true,
        0,
        false,
        D2D_RECT_F {
            left: inner.left,
            top: inner.top,
            right: inner.right - 56.0 * dpi,
            bottom: inner.top + 22.0 * dpi,
        },
        (248, 250, 252, 245),
    );
    let btn_s = 22.0 * dpi;
    let gear_r = D2D_RECT_F {
        left: inner.right - btn_s,
        top: inner.top,
        right: inner.right,
        bottom: inner.top + btn_s,
    };
    let plus_r = D2D_RECT_F {
        left: gear_r.left - 5.0 * dpi - btn_s,
        top: inner.top,
        right: gear_r.left - 5.0 * dpi,
        bottom: inner.top + btn_s,
    };
    for (r, sym) in [(plus_r, "+"), (gear_r, "⚙")] {
        set_rgba(brush, 255, 255, 255, 20);
        unsafe {
            ctx.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: r,
                    radiusX: 6.0 * dpi,
                    radiusY: 6.0 * dpi,
                },
                brush,
            );
        }
        draw_text(
            ctx,
            gfx,
            brush,
            sym,
            11.0 * dpi,
            true,
            1,
            false,
            r,
            (226, 232, 240, 220),
        );
    }

    let f24 = wobj
        .and_then(|o| o.get("format_24h"))
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let sec = wobj
        .and_then(|o| o.get("show_seconds"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let cities = wobj
        .and_then(|o| o.get("cities"))
        .and_then(|v| v.as_array())
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    let row_step = (46.0 * item_spacing).clamp(36.0, 62.0) * dpi;
    for (i, city) in cities.iter().take(6).enumerate() {
        let name = city
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("Ciudad");
        let zone = city.get("zone").and_then(|v| v.as_str()).unwrap_or("");
        let (tm, tag) = world_clock_display_py(zone, f24, sec);
        let y = inner.top + 32.0 * dpi + (i as f32) * row_step;
        if y + 32.0 * dpi > inner.bottom + 2.0 * dpi {
            break;
        }
        draw_text(
            ctx,
            gfx,
            brush,
            name,
            12.2 * dpi * font_scale,
            true,
            0,
            false,
            D2D_RECT_F {
                left: inner.left,
                top: y,
                right: inner.right - 108.0 * dpi,
                bottom: y + 19.0 * dpi,
            },
            (248, 250, 252, 246),
        );
        draw_text(
            ctx,
            gfx,
            brush,
            &tag,
            9.8 * dpi * font_scale.min(1.2),
            false,
            0,
            false,
            D2D_RECT_F {
                left: inner.left,
                top: y + 19.0 * dpi,
                right: inner.right - 108.0 * dpi,
                bottom: y + 34.0 * dpi,
            },
            (148, 163, 184, 210),
        );
        draw_text(
            ctx,
            gfx,
            brush,
            &tm,
            19.5 * dpi * font_scale.clamp(0.8, 1.3),
            true,
            2,
            false,
            D2D_RECT_F {
                left: inner.right - 122.0 * dpi,
                top: y - 2.0 * dpi,
                right: inner.right - 2.0 * dpi,
                bottom: y + 30.0 * dpi,
            },
            (248, 250, 252, 252),
        );
    }
}

const SW_TAB_STOPWATCH_RGB: (u8, u8, u8) = (87, 225, 179);
const SW_TAB_ALARM_RGB: (u8, u8, u8) = (193, 165, 255);
const SW_TAB_COUNTDOWN_RGB: (u8, u8, u8) = (106, 210, 255);
const SW_ALARMS_PER_PAGE: usize = 4;

#[derive(Clone, Debug)]
enum StopwatchZone {
    Tab(StopwatchView),
    Gear,
    Toggle,
    Lap,
    Reset,
    AddAlarm,
    PrevPage,
    NextPage,
    Edit(String),
    Switch(String),
    Delete(String),
    Snooze(String),
    Dismiss(String),
    StartCountdown,
    PauseCountdown,
    DismissCountdown,
    EditCountdown,
}

fn stopwatch_accent(view: StopwatchView) -> (u8, u8, u8) {
    match view {
        StopwatchView::Stopwatch => SW_TAB_STOPWATCH_RGB,
        StopwatchView::Alarm => SW_TAB_ALARM_RGB,
        StopwatchView::Countdown => SW_TAB_COUNTDOWN_RGB,
    }
}

fn stopwatch_tab_rects(
    inner: D2D_RECT_F,
    dpi: f32,
) -> (
    D2D_RECT_F,
    D2D_RECT_F,
    [(StopwatchView, &'static str, D2D_RECT_F); 3],
) {
    let gear_s = 23.0 * dpi;
    let gear_r = D2D_RECT_F {
        left: inner.right - gear_s,
        top: inner.top,
        right: inner.right,
        bottom: inner.top + gear_s,
    };
    let bar = D2D_RECT_F {
        left: inner.left,
        top: inner.top,
        right: (gear_r.left - 6.0 * dpi).max(inner.left + 120.0 * dpi),
        bottom: inner.top + 24.0 * dpi,
    };
    let inset = 2.0 * dpi;
    let space = (bar.right - bar.left - inset * 2.0).max(90.0 * dpi);
    // Proportional widths for Cronómetro / Alarma / Temporizador
    let weights = [0.35f32, 0.27f32, 0.38f32];
    let mut x = bar.left + inset;
    let defs = [
        (StopwatchView::Stopwatch, "Cronómetro"),
        (StopwatchView::Alarm, "Alarma"),
        (StopwatchView::Countdown, "Temporizador"),
    ];
    let mut out = [
        (StopwatchView::Stopwatch, "Cronómetro", bar),
        (StopwatchView::Alarm, "Alarma", bar),
        (StopwatchView::Countdown, "Temporizador", bar),
    ];
    for i in 0..3 {
        let w = space * weights[i];
        out[i] = (
            defs[i].0,
            defs[i].1,
            D2D_RECT_F {
                left: x,
                top: bar.top + inset,
                right: x + w,
                bottom: bar.bottom - inset,
            },
        );
        x += w;
    }
    (bar, gear_r, out)
}

fn stopwatch_button_rects_n(
    inner: D2D_RECT_F,
    dpi: f32,
    count: usize,
    top_y: f32,
) -> Vec<D2D_RECT_F> {
    if count == 0 {
        return Vec::new();
    }
    let gap = 7.0 * dpi;
    let avail = (inner.right - inner.left - gap * ((count - 1) as f32)).max(60.0 * dpi);
    let bw = avail / (count as f32);
    let bh = 32.0 * dpi;
    (0..count)
        .map(|i| {
            let lx = inner.left + (i as f32) * (bw + gap);
            D2D_RECT_F {
                left: lx,
                top: top_y,
                right: lx + bw,
                bottom: top_y + bh,
            }
        })
        .collect()
}

fn stopwatch_hit_zones(
    runtime: &SharedWidgetRuntime,
    inner: D2D_RECT_F,
    dpi: f32,
) -> Vec<(D2D_RECT_F, StopwatchZone)> {
    let mut zones = Vec::new();
    let (_, gear_r, tabs) = stopwatch_tab_rects(inner, dpi);
    zones.push((gear_r, StopwatchZone::Gear));
    for (v, _, r) in tabs {
        zones.push((r, StopwatchZone::Tab(v)));
    }

    match runtime.sw_view {
        StopwatchView::Stopwatch => {
            let has_laps = !runtime.sw_laps.is_empty();
            let top = if has_laps {
                inner.top + 96.0 * dpi
            } else {
                (inner.bottom - 36.0 * dpi).max(inner.top + 76.0 * dpi)
            };
            let btns = stopwatch_button_rects_n(inner, dpi, 3, top);
            zones.push((btns[0], StopwatchZone::Toggle));
            zones.push((btns[1], StopwatchZone::Lap));
            zones.push((btns[2], StopwatchZone::Reset));
        }
        StopwatchView::Alarm => {
            let keys = runtime.alerts.alarm_keys();
            if keys.is_empty() {
                let top = (inner.bottom - 36.0 * dpi).max(inner.top + 76.0 * dpi);
                let btns = stopwatch_button_rects_n(inner, dpi, 1, top);
                zones.push((btns[0], StopwatchZone::AddAlarm));
                return zones;
            }
            let pages = keys.len().div_ceil(SW_ALARMS_PER_PAGE);
            let page = runtime.sw_alarm_page.min(pages.saturating_sub(1));
            let bar_top = inner.top + 32.0 * dpi;
            let bar_bot = inner.top + 56.0 * dpi;
            let mut add_right = inner.right;
            if pages > 1 {
                let step = 24.0 * dpi;
                zones.push((
                    D2D_RECT_F {
                        left: inner.right - step,
                        top: bar_top,
                        right: inner.right,
                        bottom: bar_bot,
                    },
                    StopwatchZone::NextPage,
                ));
                let prev_l = inner.right - 84.0 * dpi;
                zones.push((
                    D2D_RECT_F {
                        left: prev_l,
                        top: bar_top,
                        right: prev_l + step,
                        bottom: bar_bot,
                    },
                    StopwatchZone::PrevPage,
                ));
                add_right = prev_l - 6.0 * dpi;
            }
            zones.push((
                D2D_RECT_F {
                    left: inner.left,
                    top: bar_top,
                    right: add_right,
                    bottom: bar_bot,
                },
                StopwatchZone::AddAlarm,
            ));

            let list_top = bar_bot + 6.0 * dpi;
            let visible = keys.len().min(SW_ALARMS_PER_PAGE);
            let row_h = ((inner.bottom - list_top).max(52.0 * dpi)) / (visible as f32);
            let slice =
                &keys[page * SW_ALARMS_PER_PAGE..((page + 1) * SW_ALARMS_PER_PAGE).min(keys.len())];
            for (i, key) in slice.iter().enumerate() {
                let ry1 = list_top + (i as f32) * row_h;
                let ry2 = (ry1 + row_h - 4.0 * dpi).max(ry1 + 36.0 * dpi);
                let cy = (ry1 + ry2) * 0.5;
                let item = runtime.alerts.items.get(key);
                let ringing = item.is_some_and(|it| it.finished.is_some());
                let trash_s = if ringing { 22.0 * dpi } else { 26.0 * dpi };
                let trash_y = if ringing {
                    ((ry1 + cy) * 0.5) - trash_s * 0.5
                } else {
                    cy - trash_s * 0.5
                };
                let trash_r = D2D_RECT_F {
                    left: inner.right - 8.0 * dpi - trash_s,
                    top: trash_y,
                    right: inner.right - 8.0 * dpi,
                    bottom: trash_y + trash_s,
                };
                let ctrl_end = trash_r.left - 8.0 * dpi;
                if ringing {
                    let mid = (inner.left + inner.right) * 0.5;
                    zones.push((
                        D2D_RECT_F {
                            left: inner.left,
                            top: ry1,
                            right: ctrl_end,
                            bottom: cy - 1.0,
                        },
                        StopwatchZone::Edit(key.clone()),
                    ));
                    zones.push((
                        D2D_RECT_F {
                            left: inner.left + 8.0 * dpi,
                            top: cy + 1.0,
                            right: mid - 3.0 * dpi,
                            bottom: ry2 - 4.0 * dpi,
                        },
                        StopwatchZone::Snooze(key.clone()),
                    ));
                    zones.push((
                        D2D_RECT_F {
                            left: mid + 3.0 * dpi,
                            top: cy + 1.0,
                            right: inner.right - 8.0 * dpi,
                            bottom: ry2 - 4.0 * dpi,
                        },
                        StopwatchZone::Dismiss(key.clone()),
                    ));
                } else {
                    let sw_l = ctrl_end - 34.0 * dpi;
                    zones.push((
                        D2D_RECT_F {
                            left: inner.left,
                            top: ry1,
                            right: sw_l - 4.0 * dpi,
                            bottom: ry2,
                        },
                        StopwatchZone::Edit(key.clone()),
                    ));
                    zones.push((
                        D2D_RECT_F {
                            left: sw_l - 4.0 * dpi,
                            top: ry1,
                            right: ctrl_end + 3.0 * dpi,
                            bottom: ry2,
                        },
                        StopwatchZone::Switch(key.clone()),
                    ));
                }
                zones.push((trash_r, StopwatchZone::Delete(key.clone())));
            }
        }
        StopwatchView::Countdown => {
            let top = (inner.bottom - 36.0 * dpi).max(inner.top + 76.0 * dpi);
            let item = runtime.alerts.items.get("countdown");
            if item.is_some_and(|it| it.finished.is_some()) {
                let btns = stopwatch_button_rects_n(inner, dpi, 2, top);
                zones.push((btns[0], StopwatchZone::StartCountdown));
                zones.push((btns[1], StopwatchZone::DismissCountdown));
            } else if item.is_some_and(|it| it.at.is_some() || it.remaining.is_some()) {
                let btns = stopwatch_button_rects_n(inner, dpi, 3, top);
                zones.push((btns[0], StopwatchZone::PauseCountdown));
                zones.push((btns[1], StopwatchZone::EditCountdown));
                zones.push((btns[2], StopwatchZone::DismissCountdown));
            } else {
                let btns = stopwatch_button_rects_n(inner, dpi, 2, top);
                zones.push((btns[0], StopwatchZone::StartCountdown));
                zones.push((btns[1], StopwatchZone::EditCountdown));
            }
        }
    }
    zones
}

#[allow(clippy::too_many_arguments)]
fn draw_stopwatch_widget(
    ctx: &ID2D1DeviceContext,
    gfx: &GfxContext,
    brush: &ID2D1SolidColorBrush,
    stroke: &ID2D1StrokeStyle,
    runtime: &SharedWidgetRuntime,
    inner: D2D_RECT_F,
    dpi: f32,
    font_scale: f32,
) {
    let accent = stopwatch_accent(runtime.sw_view);
    let (bar_r, gear_r, tabs) = stopwatch_tab_rects(inner, dpi);

    // Tab bar container
    set_rgba(brush, 110, 132, 162, 34);
    unsafe {
        ctx.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: bar_r,
                radiusX: 8.0 * dpi,
                radiusY: 8.0 * dpi,
            },
            brush,
        );
    }
    set_rgba(brush, 180, 197, 219, 34);
    unsafe {
        ctx.DrawRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: bar_r,
                radiusX: 8.0 * dpi,
                radiusY: 8.0 * dpi,
            },
            brush,
            1.0,
            Some(stroke),
        );
    }

    for (view, lbl, tr) in tabs {
        let active = runtime.sw_view == view;
        let va = stopwatch_accent(view);
        if active {
            set_rgba(brush, va.0, va.1, va.2, 48);
            unsafe {
                ctx.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: tr,
                        radiusX: 6.0 * dpi,
                        radiusY: 6.0 * dpi,
                    },
                    brush,
                );
            }
            set_rgba(brush, va.0, va.1, va.2, 110);
            unsafe {
                ctx.DrawRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: tr,
                        radiusX: 6.0 * dpi,
                        radiusY: 6.0 * dpi,
                    },
                    brush,
                    1.0,
                    Some(stroke),
                );
            }
        }
        draw_text(
            ctx,
            gfx,
            brush,
            lbl,
            9.2 * dpi,
            true,
            1,
            false,
            tr,
            if active {
                (va.0, va.1, va.2, 255)
            } else {
                (201, 212, 228, 225)
            },
        );
        let pending = match view {
            StopwatchView::Stopwatch => runtime.sw_running,
            StopwatchView::Alarm => runtime.alerts.has_pending_alarms(),
            StopwatchView::Countdown => runtime.alerts.has_pending_countdown(),
        };
        if pending && !active {
            set_rgba(brush, va.0, va.1, va.2, 255);
            unsafe {
                ctx.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: Vector2 {
                            x: (tr.left + tr.right) * 0.5,
                            y: tr.bottom - 2.0 * dpi,
                        },
                        radiusX: (1.8 * dpi).max(1.5),
                        radiusY: (1.8 * dpi).max(1.5),
                    },
                    brush,
                );
            }
        }
    }

    // Gear button
    set_rgba(brush, 148, 163, 184, 28);
    unsafe {
        ctx.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: gear_r,
                radiusX: 6.0 * dpi,
                radiusY: 6.0 * dpi,
            },
            brush,
        );
    }
    draw_text(
        ctx,
        gfx,
        brush,
        "⚙",
        11.0 * dpi,
        false,
        1,
        false,
        gear_r,
        (226, 232, 240, 235),
    );

    let draw_sw_btn = |r: D2D_RECT_F, lbl: &str, primary: bool, disabled: bool| {
        if primary {
            set_rgba(brush, accent.0, accent.1, accent.2, 226);
        } else {
            set_rgba(brush, 144, 165, 197, 30);
        }
        unsafe {
            ctx.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: r,
                    radiusX: 9.0 * dpi,
                    radiusY: 9.0 * dpi,
                },
                brush,
            );
        }
        let fg = if primary {
            (10, 24, 34, 255)
        } else if disabled {
            (139, 152, 173, 180)
        } else {
            (228, 236, 247, 255)
        };
        draw_text(ctx, gfx, brush, lbl, 10.5 * dpi, true, 1, false, r, fg);
    };

    match runtime.sw_view {
        StopwatchView::Stopwatch => {
            let has_laps = !runtime.sw_laps.is_empty();
            let top = if has_laps {
                inner.top + 96.0 * dpi
            } else {
                (inner.bottom - 36.0 * dpi).max(inner.top + 76.0 * dpi)
            };
            let disp = format_stopwatch_hms_cs(runtime.current_stopwatch_ms());
            draw_text_styled(
                ctx,
                gfx,
                brush,
                "Consolas",
                &disp,
                (28.0 * dpi * font_scale.clamp(0.8, 1.25)).min(36.0 * dpi),
                true,
                false,
                1,
                false,
                D2D_RECT_F {
                    left: inner.left,
                    top: bar_r.bottom + 8.0 * dpi,
                    right: inner.right,
                    bottom: top - 6.0 * dpi,
                },
                (246, 249, 255, 255),
            );
            let toggle_lbl = if runtime.sw_running {
                "Pausar"
            } else if runtime.sw_acc_ms > 0 {
                "Reanudar"
            } else {
                "Iniciar"
            };
            let btns = stopwatch_button_rects_n(inner, dpi, 3, top);
            draw_sw_btn(btns[0], toggle_lbl, true, false);
            draw_sw_btn(
                btns[1],
                "Vuelta",
                false,
                !runtime.sw_running || runtime.sw_laps.len() >= 100,
            );
            draw_sw_btn(btns[2], "Reiniciar", false, false);

            if has_laps {
                let mut ly = top + 38.0 * dpi;
                let row_h = 21.0 * dpi;
                let start = runtime
                    .sw_laps
                    .len()
                    .saturating_sub(1 + runtime.sw_lap_scroll);
                for idx in (0..=start).rev() {
                    if ly + 10.0 * dpi > inner.bottom {
                        break;
                    }
                    let cur = runtime.sw_laps[idx];
                    let prev = if idx > 0 { runtime.sw_laps[idx - 1] } else { 0 };
                    let delta = cur.saturating_sub(prev);
                    let lr = D2D_RECT_F {
                        left: inner.left,
                        top: ly,
                        right: inner.right,
                        bottom: ly + row_h,
                    };
                    draw_text(
                        ctx,
                        gfx,
                        brush,
                        &format!("Vuelta {:02}", idx + 1),
                        9.6 * dpi,
                        false,
                        0,
                        false,
                        lr,
                        (169, 184, 207, 235),
                    );
                    draw_text(
                        ctx,
                        gfx,
                        brush,
                        &format!("+{}", format_stopwatch_hms_cs(delta)),
                        9.6 * dpi,
                        false,
                        2,
                        false,
                        lr,
                        (226, 232, 240, 245),
                    );
                    ly += row_h;
                }
            }
        }
        StopwatchView::Alarm => {
            let keys = runtime.alerts.alarm_keys();
            if keys.is_empty() {
                let top = (inner.bottom - 36.0 * dpi).max(inner.top + 76.0 * dpi);
                draw_text(
                    ctx,
                    gfx,
                    brush,
                    "⏰",
                    24.0 * dpi,
                    false,
                    1,
                    false,
                    D2D_RECT_F {
                        left: inner.left,
                        top: bar_r.bottom + 8.0 * dpi,
                        right: inner.right,
                        bottom: top - 28.0 * dpi,
                    },
                    (accent.0, accent.1, accent.2, 245),
                );
                draw_text(
                    ctx,
                    gfx,
                    brush,
                    "Sin alarmas",
                    10.5 * dpi,
                    false,
                    1,
                    false,
                    D2D_RECT_F {
                        left: inner.left,
                        top: top - 28.0 * dpi,
                        right: inner.right,
                        bottom: top - 6.0 * dpi,
                    },
                    (184, 198, 218, 235),
                );
                let btns = stopwatch_button_rects_n(inner, dpi, 1, top);
                draw_sw_btn(btns[0], "+ Nueva alarma", true, false);
                return;
            }
            let pages = keys.len().div_ceil(SW_ALARMS_PER_PAGE);
            let page = runtime.sw_alarm_page.min(pages.saturating_sub(1));
            let bar_top = inner.top + 32.0 * dpi;
            let bar_bot = inner.top + 56.0 * dpi;
            let mut add_right = inner.right;
            if pages > 1 {
                let step = 24.0 * dpi;
                let next_r = D2D_RECT_F {
                    left: inner.right - step,
                    top: bar_top,
                    right: inner.right,
                    bottom: bar_bot,
                };
                let prev_l = inner.right - 84.0 * dpi;
                let prev_r = D2D_RECT_F {
                    left: prev_l,
                    top: bar_top,
                    right: prev_l + step,
                    bottom: bar_bot,
                };
                for (br, lbl) in [(prev_r, "‹"), (next_r, "›")] {
                    set_rgba(brush, 148, 163, 184, 28);
                    unsafe {
                        ctx.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: br,
                                radiusX: 6.0 * dpi,
                                radiusY: 6.0 * dpi,
                            },
                            brush,
                        );
                    }
                    draw_text(
                        ctx,
                        gfx,
                        brush,
                        lbl,
                        12.0 * dpi,
                        true,
                        1,
                        false,
                        br,
                        (241, 245, 249, 250),
                    );
                }
                draw_text(
                    ctx,
                    gfx,
                    brush,
                    &format!("{}/{}", page + 1, pages),
                    9.4 * dpi,
                    true,
                    1,
                    false,
                    D2D_RECT_F {
                        left: prev_r.right,
                        top: bar_top,
                        right: next_r.left,
                        bottom: bar_bot,
                    },
                    (accent.0, accent.1, accent.2, 255),
                );
                add_right = prev_l - 6.0 * dpi;
            }
            let add_r = D2D_RECT_F {
                left: inner.left,
                top: bar_top,
                right: add_right,
                bottom: bar_bot,
            };
            set_rgba(brush, 148, 163, 184, 28);
            unsafe {
                ctx.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: add_r,
                        radiusX: 7.0 * dpi,
                        radiusY: 7.0 * dpi,
                    },
                    brush,
                );
            }
            let add_lbl = if add_right - inner.left > 104.0 * dpi {
                "+ Nueva alarma"
            } else {
                "+"
            };
            draw_text(
                ctx,
                gfx,
                brush,
                add_lbl,
                9.8 * dpi,
                true,
                1,
                false,
                add_r,
                (241, 245, 249, 250),
            );

            let list_top = bar_bot + 6.0 * dpi;
            let visible = keys.len().min(SW_ALARMS_PER_PAGE);
            let row_h = ((inner.bottom - list_top).max(52.0 * dpi)) / (visible as f32);
            let slice =
                &keys[page * SW_ALARMS_PER_PAGE..((page + 1) * SW_ALARMS_PER_PAGE).min(keys.len())];
            for (i, key) in slice.iter().enumerate() {
                let Some(item) = runtime.alerts.items.get(key) else {
                    continue;
                };
                let ry1 = list_top + (i as f32) * row_h;
                let ry2 = (ry1 + row_h - 4.0 * dpi).max(ry1 + 36.0 * dpi);
                let cy = (ry1 + ry2) * 0.5;
                let ringing = item.finished.is_some();
                let on = item.at.is_some() || ringing;
                set_rgba(
                    brush,
                    accent.0,
                    accent.1,
                    accent.2,
                    if on { 26 } else { 12 },
                );
                unsafe {
                    ctx.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: inner.left,
                                top: ry1,
                                right: inner.right,
                                bottom: ry2,
                            },
                            radiusX: 10.0 * dpi,
                            radiusY: 10.0 * dpi,
                        },
                        brush,
                    );
                }

                let trash_s = if ringing { 22.0 * dpi } else { 26.0 * dpi };
                let trash_y = if ringing {
                    ((ry1 + cy) * 0.5) - trash_s * 0.5
                } else {
                    cy - trash_s * 0.5
                };
                let trash_r = D2D_RECT_F {
                    left: inner.right - 8.0 * dpi - trash_s,
                    top: trash_y,
                    right: inner.right - 8.0 * dpi,
                    bottom: trash_y + trash_s,
                };
                set_rgba(brush, 251, 113, 133, 30);
                unsafe {
                    ctx.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: trash_r,
                            radiusX: 6.0 * dpi,
                            radiusY: 6.0 * dpi,
                        },
                        brush,
                    );
                }
                draw_text(
                    ctx,
                    gfx,
                    brush,
                    "🗑",
                    10.5 * dpi,
                    false,
                    1,
                    false,
                    trash_r,
                    (255, 146, 157, 245),
                );

                let (time_txt, cap_txt) = if let Some(fin) = item.finished {
                    (format_time_hms(fin), "Alarma cumplida".to_string())
                } else if item.snoozed {
                    (
                        format_time_hms(item.at.unwrap_or(0.0)),
                        format!("Aplazada · {}", hms(f64::from(item.seconds))),
                    )
                } else {
                    let mut c = repeat_text(&item.days);
                    if item.at.is_none() {
                        c = format!("Desactivada · {c}");
                    } else if item.days.is_empty() {
                        if let Some(at) = item.at {
                            c = format!("{c} · {}", format_day_month(at));
                        }
                    }
                    (hms(f64::from(item.seconds)), c)
                };
                let ctrl_end = trash_r.left - 8.0 * dpi;
                let text_end = if ringing {
                    ctrl_end
                } else {
                    ctrl_end - 40.0 * dpi
                };
                let tx = inner.left + 8.0 * dpi;
                draw_text(
                    ctx,
                    gfx,
                    brush,
                    &time_txt,
                    13.5 * dpi,
                    true,
                    0,
                    false,
                    D2D_RECT_F {
                        left: tx,
                        top: ry1 + 2.0 * dpi,
                        right: (tx + 76.0 * dpi).min(text_end),
                        bottom: if ringing { cy } else { cy + 2.0 * dpi },
                    },
                    if on {
                        (accent.0, accent.1, accent.2, 255)
                    } else {
                        (150, 164, 186, 220)
                    },
                );
                let alarm_name = if item.name.trim().is_empty() {
                    "Alarma"
                } else {
                    item.name.trim()
                };
                draw_text(
                    ctx,
                    gfx,
                    brush,
                    alarm_name,
                    10.2 * dpi,
                    true,
                    0,
                    false,
                    D2D_RECT_F {
                        left: tx + 78.0 * dpi,
                        top: ry1 + 2.0 * dpi,
                        right: text_end.max(tx + 84.0 * dpi),
                        bottom: if ringing { cy } else { cy + 2.0 * dpi },
                    },
                    if on {
                        (238, 242, 255, 250)
                    } else {
                        (172, 188, 209, 210)
                    },
                );
                if !ringing {
                    draw_text(
                        ctx,
                        gfx,
                        brush,
                        &cap_txt,
                        9.2 * dpi,
                        false,
                        0,
                        false,
                        D2D_RECT_F {
                            left: tx,
                            top: cy - 1.0 * dpi,
                            right: text_end.max(tx + 40.0 * dpi),
                            bottom: ry2 - 2.0 * dpi,
                        },
                        (172, 188, 209, 215),
                    );
                    let sw_r = D2D_RECT_F {
                        left: ctrl_end - 32.0 * dpi,
                        top: cy - 8.5 * dpi,
                        right: ctrl_end,
                        bottom: cy + 8.5 * dpi,
                    };
                    let sr = 8.5 * dpi;
                    if on {
                        set_rgba(brush, accent.0, accent.1, accent.2, 250);
                    } else {
                        set_rgba(brush, 140, 156, 184, 120);
                    }
                    unsafe {
                        ctx.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: sw_r,
                                radiusX: sr,
                                radiusY: sr,
                            },
                            brush,
                        );
                    }
                    let kx = if on { sw_r.right - sr } else { sw_r.left + sr };
                    if on {
                        set_rgba(brush, 29, 22, 46, 255);
                    } else {
                        set_rgba(brush, 230, 236, 246, 255);
                    }
                    unsafe {
                        ctx.FillEllipse(
                            &D2D1_ELLIPSE {
                                point: Vector2 { x: kx, y: cy },
                                radiusX: (sr - 2.5 * dpi).max(2.0),
                                radiusY: (sr - 2.5 * dpi).max(2.0),
                            },
                            brush,
                        );
                    }
                } else {
                    let mid = (inner.left + inner.right) * 0.5;
                    let b_snz = D2D_RECT_F {
                        left: inner.left + 8.0 * dpi,
                        top: cy + 1.0,
                        right: mid - 3.0 * dpi,
                        bottom: ry2 - 4.0 * dpi,
                    };
                    let b_dis = D2D_RECT_F {
                        left: mid + 3.0 * dpi,
                        top: cy + 1.0,
                        right: inner.right - 8.0 * dpi,
                        bottom: ry2 - 4.0 * dpi,
                    };
                    draw_sw_btn(b_snz, &format!("Aplazar {} min", item.snooze), true, false);
                    draw_sw_btn(b_dis, "Descartar", false, false);
                }
            }
        }
        StopwatchView::Countdown => {
            let top = (inner.bottom - 36.0 * dpi).max(inner.top + 76.0 * dpi);
            let item = runtime.alerts.items.get("countdown");
            let finished = item.is_some_and(|it| it.finished.is_some());
            let active = item.is_some_and(|it| it.at.is_some() || it.remaining.is_some());
            let paused = item.is_some_and(|it| it.remaining.is_some());
            let display_val = if finished {
                "00:00:00".to_string()
            } else if active {
                hms(runtime.alerts.remaining("countdown"))
            } else {
                hms(f64::from(item.map(|it| it.seconds).unwrap_or(300)))
            };
            let caption = if finished {
                "Tiempo cumplido"
            } else if paused {
                "En pausa"
            } else {
                ""
            };
            draw_text_styled(
                ctx,
                gfx,
                brush,
                "Consolas",
                &display_val,
                (30.0 * dpi * font_scale.clamp(0.8, 1.25)).min(38.0 * dpi),
                true,
                false,
                1,
                false,
                D2D_RECT_F {
                    left: inner.left,
                    top: bar_r.bottom + 8.0 * dpi,
                    right: inner.right,
                    bottom: top - (if caption.is_empty() { 14.0 } else { 24.0 }) * dpi,
                },
                (246, 249, 255, 255),
            );
            if !caption.is_empty() {
                draw_text(
                    ctx,
                    gfx,
                    brush,
                    caption,
                    10.0 * dpi,
                    false,
                    1,
                    false,
                    D2D_RECT_F {
                        left: inner.left,
                        top: top - 26.0 * dpi,
                        right: inner.right,
                        bottom: top - 10.0 * dpi,
                    },
                    (184, 198, 218, 240),
                );
            }
            if active {
                let total = f64::from(item.map(|it| it.seconds).unwrap_or(300).max(1));
                let pct = (runtime.alerts.remaining("countdown") / total).clamp(0.0, 1.0) as f32;
                let px1 = inner.left + (inner.right - inner.left) * 0.14;
                let px2 = inner.right - (inner.right - inner.left) * 0.14;
                let py = top - 9.0 * dpi;
                let ph = (3.0 * dpi).max(2.0);
                set_rgba(brush, 148, 163, 184, 58);
                unsafe {
                    ctx.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: px1,
                                top: py,
                                right: px2,
                                bottom: py + ph,
                            },
                            radiusX: ph * 0.5,
                            radiusY: ph * 0.5,
                        },
                        brush,
                    );
                }
                if pct > 0.0 {
                    set_rgba(brush, accent.0, accent.1, accent.2, 245);
                    unsafe {
                        ctx.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: px1,
                                    top: py,
                                    right: px1 + (px2 - px1) * pct,
                                    bottom: py + ph,
                                },
                                radiusX: ph * 0.5,
                                radiusY: ph * 0.5,
                            },
                            brush,
                        );
                    }
                }
            }
            if finished {
                let btns = stopwatch_button_rects_n(inner, dpi, 2, top);
                draw_sw_btn(btns[0], "Repetir", true, false);
                draw_sw_btn(btns[1], "Descartar", false, false);
            } else if active {
                let btns = stopwatch_button_rects_n(inner, dpi, 3, top);
                draw_sw_btn(
                    btns[0],
                    if paused { "Reanudar" } else { "Pausar" },
                    true,
                    false,
                );
                draw_sw_btn(btns[1], "Editar", false, false);
                draw_sw_btn(btns[2], "Detener", false, false);
            } else {
                let btns = stopwatch_button_rects_n(inner, dpi, 2, top);
                draw_sw_btn(btns[0], "Iniciar", true, false);
                draw_sw_btn(btns[1], "Ajustar", false, false);
            }
        }
    }
}

fn weather_locations(wobj: Option<&Value>) -> Vec<(String, Option<f64>, Option<f64>)> {
    let mut out = Vec::new();
    if let Some(arr) = wobj
        .and_then(|o| o.get("locations"))
        .and_then(|v| v.as_array())
    {
        for item in arr.iter().take(6) {
            if let Some(s) = item.as_str() {
                if !s.trim().is_empty() {
                    out.push((s.trim().to_string(), None, None));
                }
            } else if let Some(obj) = item.as_object() {
                let name = obj
                    .get("name")
                    .or_else(|| obj.get("city"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let lat = obj
                    .get("lat")
                    .or_else(|| obj.get("latitude"))
                    .and_then(|v| v.as_f64());
                let lon = obj
                    .get("lon")
                    .or_else(|| obj.get("longitude"))
                    .and_then(|v| v.as_f64());
                if !name.is_empty() {
                    out.push((name, lat, lon));
                }
            }
        }
    }
    if out.is_empty() {
        if let Some(active) = wobj
            .and_then(|o| o.get("active_location"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            out.push((active.to_string(), None, None));
        } else {
            out.push((
                "Ciudad de México".to_string(),
                Some(19.4326),
                Some(-99.1332),
            ));
        }
    }
    out
}

fn weather_active_location(wobj: Option<&Value>) -> (String, Option<f64>, Option<f64>) {
    let locs = weather_locations(wobj);
    let active = wobj
        .and_then(|o| o.get("active_location"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("");
    if !active.is_empty() {
        if let Some(found) = locs.iter().find(|(n, la, lo)| {
            if n.eq_ignore_ascii_case(active) {
                return true;
            }
            if let (Some(a), Some(b)) = (la, lo) {
                if format!("{a:.4},{b:.4}") == active {
                    return true;
                }
            }
            false
        }) {
            return found.clone();
        }
        if let Some(loc_obj) = wobj
            .and_then(|o| o.get("location"))
            .and_then(|v| v.as_object())
        {
            let nm = loc_obj
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or(active)
                .to_string();
            let la = loc_obj.get("lat").and_then(|v| v.as_f64());
            let lo = loc_obj.get("lon").and_then(|v| v.as_f64());
            if let (Some(a), Some(b)) = (la, lo) {
                if format!("{a:.4},{b:.4}") == active || nm.eq_ignore_ascii_case(active) {
                    return (nm, Some(a), Some(b));
                }
            }
        }
        return (active.to_string(), None, None);
    }
    locs.into_iter().next().unwrap_or_else(|| {
        (
            "Ciudad de México".to_string(),
            Some(19.4326),
            Some(-99.1332),
        )
    })
}

fn weather_header_rects(inner: D2D_RECT_F, dpi: f32) -> (D2D_RECT_F, D2D_RECT_F, D2D_RECT_F) {
    let btn_s = 22.0 * dpi;
    let gap = 5.0 * dpi;
    let gear_r = D2D_RECT_F {
        left: inner.right - btn_s,
        top: inner.top,
        right: inner.right,
        bottom: inner.top + btn_s,
    };
    let ref_r = D2D_RECT_F {
        left: gear_r.left - gap - btn_s,
        top: inner.top,
        right: gear_r.left - gap,
        bottom: inner.top + btn_s,
    };
    let unit_r = D2D_RECT_F {
        left: ref_r.left - gap - 26.0 * dpi,
        top: inner.top,
        right: ref_r.left - gap,
        bottom: inner.top + btn_s,
    };
    (unit_r, ref_r, gear_r)
}

#[allow(clippy::too_many_arguments)]
fn draw_weather_icon_d2d(
    ctx: &ID2D1DeviceContext,
    brush: &ID2D1SolidColorBrush,
    stroke: &ID2D1StrokeStyle,
    code: i64,
    is_day: bool,
    cx: f32,
    cy: f32,
    size: f32,
) {
    let r = size * 0.34;
    let sw = (size * 0.085).max(1.2);
    unsafe {
        if code == 0 {
            if is_day {
                set_rgba(brush, 250, 204, 21, 245);
                ctx.DrawEllipse(
                    &D2D1_ELLIPSE {
                        point: Vector2 { x: cx, y: cy },
                        radiusX: r * 0.65,
                        radiusY: r * 0.65,
                    },
                    brush,
                    sw,
                    None,
                );
                for i in 0..8 {
                    let a = ((i as f32) * 45.0).to_radians();
                    ctx.DrawLine(
                        Vector2 {
                            x: cx + r * 0.92 * a.cos(),
                            y: cy + r * 0.92 * a.sin(),
                        },
                        Vector2 {
                            x: cx + r * 1.25 * a.cos(),
                            y: cy + r * 1.25 * a.sin(),
                        },
                        brush,
                        sw,
                        Some(stroke),
                    );
                }
            } else {
                set_rgba(brush, 191, 219, 254, 240);
                ctx.DrawEllipse(
                    &D2D1_ELLIPSE {
                        point: Vector2 { x: cx, y: cy },
                        radiusX: r * 0.85,
                        radiusY: r * 0.85,
                    },
                    brush,
                    sw,
                    None,
                );
            }
            return;
        }
        if code == 1 || code == 2 {
            set_rgba(brush, 250, 204, 21, 235);
            ctx.DrawEllipse(
                &D2D1_ELLIPSE {
                    point: Vector2 {
                        x: cx - r * 0.45,
                        y: cy - r * 0.45,
                    },
                    radiusX: r * 0.48,
                    radiusY: r * 0.48,
                },
                brush,
                sw,
                None,
            );
        }
        let cloud_y = cy - r * 0.05;
        set_rgba(brush, 226, 232, 240, 235);
        let base_r = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: cx - r * 1.05,
                top: cloud_y - r * 0.25,
                right: cx + r * 1.05,
                bottom: cloud_y + r * 0.55,
            },
            radiusX: r * 0.40,
            radiusY: r * 0.40,
        };
        ctx.DrawRoundedRectangle(&base_r, brush, sw, Some(stroke));
        ctx.DrawEllipse(
            &D2D1_ELLIPSE {
                point: Vector2 {
                    x: cx - r * 0.22,
                    y: cloud_y - r * 0.35,
                },
                radiusX: r * 0.52,
                radiusY: r * 0.44,
            },
            brush,
            sw,
            None,
        );
        if (51..=99).contains(&code) {
            set_rgba(brush, 56, 189, 248, 240);
            for dx in [-0.52f32, 0.0, 0.52] {
                ctx.DrawLine(
                    Vector2 {
                        x: cx + r * dx,
                        y: cloud_y + r * 0.72,
                    },
                    Vector2 {
                        x: cx + r * dx - r * 0.14,
                        y: cloud_y + r * 1.15,
                    },
                    brush,
                    sw,
                    Some(stroke),
                );
            }
        }
    }
}

fn weather_tab_rects(
    wobj: Option<&Value>,
    inner: D2D_RECT_F,
    dpi: f32,
) -> (Vec<(String, D2D_RECT_F)>, f32) {
    let layout = wobj
        .and_then(|o| o.get("city_layout"))
        .and_then(|v| v.as_str())
        .unwrap_or("list");
    let locs = weather_locations(wobj);
    if !layout.eq_ignore_ascii_case("tabs") || locs.len() <= 1 {
        return (Vec::new(), inner.top + 30.0 * dpi);
    }
    let y1 = inner.top + 26.0 * dpi;
    let h = 21.0 * dpi;
    let gap = 5.0 * dpi;
    let mut x = inner.left;
    let mut pills = Vec::new();
    for (lname, _, _) in locs.into_iter().take(4) {
        let short: String = lname.chars().take(12).collect();
        let w = ((short.chars().count() as f32) * 6.2 * dpi + 16.0 * dpi)
            .clamp(44.0 * dpi, 108.0 * dpi);
        if x + w > inner.right && !pills.is_empty() {
            break;
        }
        pills.push((
            lname,
            D2D_RECT_F {
                left: x,
                top: y1,
                right: (x + w).min(inner.right),
                bottom: y1 + h,
            },
        ));
        x += w + gap;
    }
    (pills, y1 + h + 7.0 * dpi)
}

#[allow(clippy::too_many_arguments)]
fn draw_weather_widget(
    ctx: &ID2D1DeviceContext,
    gfx: &GfxContext,
    brush: &ID2D1SolidColorBrush,
    stroke: &ID2D1StrokeStyle,
    wobj: Option<&Value>,
    runtime: &SharedWidgetRuntime,
    inner: D2D_RECT_F,
    dpi: f32,
    font_scale: f32,
) {
    let mut locs = weather_locations(wobj);
    if locs.is_empty() {
        locs.push(weather_active_location(wobj));
    }
    for (lname, lat, lon) in locs.iter().take(4) {
        runtime
            .weather
            .request_if_needed(lname, *lat, *lon, runtime.dock_hwnd);
    }

    let units = wobj
        .and_then(|o| o.get("units"))
        .and_then(|v| v.as_str())
        .unwrap_or("celsius");
    let use_f = units.eq_ignore_ascii_case("fahrenheit");
    let city_layout = wobj
        .and_then(|o| o.get("city_layout"))
        .and_then(|v| v.as_str())
        .unwrap_or("list");
    let compact_forecast = wobj
        .and_then(|o| o.get("compact_forecast"))
        .and_then(|v| v.as_str())
        .unwrap_or("hours");
    let (unit_r, ref_r, gear_r) = weather_header_rects(inner, dpi);
    draw_text(
        ctx,
        gfx,
        brush,
        "Clima",
        13.0 * dpi,
        true,
        0,
        false,
        D2D_RECT_F {
            left: inner.left,
            top: inner.top,
            right: unit_r.left - 6.0 * dpi,
            bottom: inner.top + 22.0 * dpi,
        },
        (248, 250, 252, 245),
    );
    for (r, lbl) in [
        (unit_r, if use_f { "°C" } else { "°F" }),
        (ref_r, "↻"),
        (gear_r, "⚙"),
    ] {
        set_rgba(brush, 255, 255, 255, 20);
        unsafe {
            ctx.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: r,
                    radiusX: 6.0 * dpi,
                    radiusY: 6.0 * dpi,
                },
                brush,
            );
        }
        draw_text(
            ctx,
            gfx,
            brush,
            lbl,
            10.0 * dpi,
            true,
            1,
            false,
            r,
            (226, 232, 240, 225),
        );
    }

    let (tab_pills, mut cur_y) = weather_tab_rects(wobj, inner, dpi);
    let active_loc = weather_active_location(wobj);
    for (tname, tr) in &tab_pills {
        let is_act = tname.eq_ignore_ascii_case(&active_loc.0);
        set_rgba(
            brush,
            if is_act { 59 } else { 255 },
            if is_act { 130 } else { 255 },
            if is_act { 246 } else { 255 },
            if is_act { 165 } else { 18 },
        );
        unsafe {
            ctx.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: *tr,
                    radiusX: 7.0 * dpi,
                    radiusY: 7.0 * dpi,
                },
                brush,
            );
        }
        let short: String = tname.chars().take(12).collect();
        draw_text(
            ctx,
            gfx,
            brush,
            &short,
            9.2 * dpi,
            is_act,
            1,
            false,
            *tr,
            (248, 250, 252, if is_act { 255 } else { 210 }),
        );
    }

    let display_locs = if city_layout.eq_ignore_ascii_case("tabs") && locs.len() > 1 {
        vec![active_loc]
    } else {
        locs.into_iter().take(3).collect()
    };

    let w_avail = (inner.right - inner.left).max(100.0);
    let block_h = 86.0 * dpi;

    for (lname, _, _) in display_locs.iter() {
        if cur_y + 44.0 * dpi > inner.bottom {
            break;
        }
        let data = runtime.weather.get(lname);
        match data {
            Some(ref w) if !w.failed => {
                let (_, cond) = wmo_weather_info(w.code, w.is_day);
                let temp_num = if use_f {
                    format!("{:.0}°", w.temp_c * 9.0 / 5.0 + 32.0)
                } else {
                    format!("{:.0}°", w.temp_c)
                };
                draw_text(
                    ctx,
                    gfx,
                    brush,
                    lname,
                    12.2 * dpi * font_scale.min(1.2),
                    true,
                    0,
                    false,
                    D2D_RECT_F {
                        left: inner.left,
                        top: cur_y,
                        right: inner.right - 96.0 * dpi,
                        bottom: cur_y + 19.0 * dpi,
                    },
                    (248, 250, 252, 248),
                );
                draw_text(
                    ctx,
                    gfx,
                    brush,
                    cond,
                    9.8 * dpi,
                    false,
                    0,
                    false,
                    D2D_RECT_F {
                        left: inner.left,
                        top: cur_y + 18.0 * dpi,
                        right: inner.right - 96.0 * dpi,
                        bottom: cur_y + 33.0 * dpi,
                    },
                    (148, 163, 184, 210),
                );
                draw_weather_icon_d2d(
                    ctx,
                    brush,
                    stroke,
                    w.code,
                    w.is_day,
                    inner.right - 66.0 * dpi,
                    cur_y + 15.0 * dpi,
                    22.0 * dpi,
                );
                draw_text(
                    ctx,
                    gfx,
                    brush,
                    &temp_num,
                    20.5 * dpi * font_scale.clamp(0.85, 1.25),
                    true,
                    2,
                    false,
                    D2D_RECT_F {
                        left: inner.right - 52.0 * dpi,
                        top: cur_y - 2.0 * dpi,
                        right: inner.right,
                        bottom: cur_y + 30.0 * dpi,
                    },
                    (248, 250, 252, 252),
                );

                if cur_y + 72.0 * dpi <= inner.bottom {
                    let strip_y = cur_y + 39.0 * dpi;
                    let col_w = w_avail / 3.0;
                    let use_daily =
                        compact_forecast.eq_ignore_ascii_case("days") || w.hourly.len() < 3;
                    let slots: Vec<(String, i64, String)> = if use_daily && !w.daily.is_empty() {
                        w.daily
                            .iter()
                            .take(3)
                            .map(|d| {
                                let lo = if use_f {
                                    d.min_c * 9.0 / 5.0 + 32.0
                                } else {
                                    d.min_c
                                };
                                let hi = if use_f {
                                    d.max_c * 9.0 / 5.0 + 32.0
                                } else {
                                    d.max_c
                                };
                                (d.label.clone(), d.code, format!("{hi:.0}°/{lo:.0}°"))
                            })
                            .collect()
                    } else if w.hourly.len() >= 3 {
                        ["+6 h", "+12 h", "+24 h"]
                            .iter()
                            .enumerate()
                            .map(|(idx, lbl)| {
                                let hr = &w.hourly[idx.min(w.hourly.len() - 1)];
                                let t = if use_f {
                                    hr.temp_c * 9.0 / 5.0 + 32.0
                                } else {
                                    hr.temp_c
                                };
                                (lbl.to_string(), hr.code, format!("{t:.0}°"))
                            })
                            .collect()
                    } else {
                        w.daily
                            .iter()
                            .take(3)
                            .map(|d| {
                                let hi = if use_f {
                                    d.max_c * 9.0 / 5.0 + 32.0
                                } else {
                                    d.max_c
                                };
                                (d.label.clone(), d.code, format!("{hi:.0}°"))
                            })
                            .collect()
                    };
                    for (ci, (lbl, fcode, ft_str)) in slots.into_iter().enumerate() {
                        let cx0 = inner.left + (ci as f32) * col_w;
                        draw_weather_icon_d2d(
                            ctx,
                            brush,
                            stroke,
                            fcode,
                            w.is_day,
                            cx0 + 13.0 * dpi,
                            strip_y + 15.0 * dpi,
                            16.0 * dpi,
                        );
                        draw_text(
                            ctx,
                            gfx,
                            brush,
                            &lbl,
                            8.8 * dpi,
                            false,
                            0,
                            false,
                            D2D_RECT_F {
                                left: cx0 + 28.0 * dpi,
                                top: strip_y,
                                right: cx0 + col_w - 4.0 * dpi,
                                bottom: strip_y + 13.0 * dpi,
                            },
                            (148, 163, 184, 210),
                        );
                        draw_text(
                            ctx,
                            gfx,
                            brush,
                            &ft_str,
                            10.2 * dpi,
                            true,
                            0,
                            false,
                            D2D_RECT_F {
                                left: cx0 + 28.0 * dpi,
                                top: strip_y + 12.0 * dpi,
                                right: cx0 + col_w - 4.0 * dpi,
                                bottom: strip_y + 28.0 * dpi,
                            },
                            (241, 245, 249, 245),
                        );
                    }
                }
            }
            _ => {
                draw_text(
                    ctx,
                    gfx,
                    brush,
                    lname,
                    12.2 * dpi,
                    true,
                    0,
                    false,
                    D2D_RECT_F {
                        left: inner.left,
                        top: cur_y,
                        right: inner.right,
                        bottom: cur_y + 19.0 * dpi,
                    },
                    (248, 250, 252, 240),
                );
                draw_text(
                    ctx,
                    gfx,
                    brush,
                    "Obteniendo pronóstico...",
                    9.6 * dpi,
                    false,
                    0,
                    false,
                    D2D_RECT_F {
                        left: inner.left,
                        top: cur_y + 19.0 * dpi,
                        right: inner.right,
                        bottom: cur_y + 34.0 * dpi,
                    },
                    (148, 163, 184, 195),
                );
            }
        }
        cur_y += block_h;
    }

    draw_text(
        ctx,
        gfx,
        brush,
        "Open-Meteo",
        8.2 * dpi,
        false,
        0,
        false,
        D2D_RECT_F {
            left: inner.left,
            top: (inner.bottom - 13.0 * dpi).max(inner.top + 24.0 * dpi),
            right: inner.right,
            bottom: inner.bottom,
        },
        (148, 163, 184, 145),
    );
}

#[derive(Clone)]
struct TodoNotebookTab {
    id: String,
    name: String,
    color_rgb: (u8, u8, u8),
    pending_count: usize,
}

fn todo_notebooks_list(cfg: &Config) -> Vec<TodoNotebookTab> {
    let mut out = Vec::new();
    let Some(nbs) = cfg
        .raw_data()
        .pointer("/widgets/todo_list/notebooks")
        .and_then(|v| v.as_array())
    else {
        return out;
    };
    for nb in nbs {
        let id = nb
            .get("id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let name = nb
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("General")
            .trim()
            .to_string();
        let color_hex = nb
            .get("color")
            .and_then(|v| v.as_str())
            .unwrap_or("#60a5fa");
        let pending_count = nb
            .get("tasks")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter(|t| !t.get("done").and_then(|v| v.as_bool()).unwrap_or(false))
                    .count()
            })
            .unwrap_or(0);
        if !id.is_empty() {
            out.push(TodoNotebookTab {
                id,
                name,
                color_rgb: parse_hex_rgb(color_hex),
                pending_count,
            });
        }
    }
    out
}

fn todo_notebook_label(nb: &TodoNotebookTab) -> String {
    let count = nb.name.chars().count();
    let short: String = if count > 22 {
        let mut s: String = nb.name.chars().take(21).collect();
        s.push('…');
        s
    } else {
        nb.name.clone()
    };
    if nb.pending_count > 0 {
        format!("{short} ({})", nb.pending_count)
    } else {
        short
    }
}

fn todo_notebook_rects(
    cfg: &Config,
    inner: D2D_RECT_F,
    dpi: f32,
) -> (Vec<(TodoNotebookTab, D2D_RECT_F)>, Option<D2D_RECT_F>, f32) {
    let nbs = todo_notebooks_list(cfg);
    let mut y = inner.top;
    let h = 25.0 * dpi;
    if nbs.is_empty() {
        return (Vec::new(), None, y + h + 6.0 * dpi);
    }
    let gap = 5.0 * dpi;
    let row_gap = 4.0 * dpi;
    let plus_w = 24.0 * dpi;
    let gear_reserve = 26.0 * dpi;
    let mut row = 0usize;
    let mut x = inner.left;
    let mut pills = Vec::new();
    for nb in nbs {
        let lbl = todo_notebook_label(&nb);
        let row_max = if row == 0 {
            inner.right - gear_reserve
        } else {
            inner.right
        };
        let w = ((lbl.chars().count() as f32) * 7.0 * dpi + 26.0 * dpi).clamp(
            52.0 * dpi,
            (row_max - inner.left).max(52.0 * dpi).min(176.0 * dpi),
        );
        if x > inner.left && x + w > row_max {
            row += 1;
            y += h + row_gap;
            x = inner.left;
        }
        let cur_max = if row == 0 {
            inner.right - gear_reserve
        } else {
            inner.right
        };
        pills.push((
            nb,
            D2D_RECT_F {
                left: x,
                top: y,
                right: (x + w).min(cur_max),
                bottom: y + h,
            },
        ));
        x += w + gap;
    }
    let cur_max = if row == 0 {
        inner.right - gear_reserve
    } else {
        inner.right
    };
    if x + plus_w > cur_max {
        y += h + row_gap;
        x = inner.left;
    }
    let plus_rect = D2D_RECT_F {
        left: x,
        top: y,
        right: x + plus_w,
        bottom: y + h,
    };
    (pills, Some(plus_rect), y + h + 6.0 * dpi)
}

fn todo_filtered_indices(cfg: &Config) -> Vec<usize> {
    let root = cfg.raw_data();
    let todo = root.get("widgets").and_then(|w| w.get("todo_list"));
    let show_completed = todo
        .and_then(|o| o.get("show_completed"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let active_nb = todo
        .and_then(|o| o.get("active_notebook_id"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    let tasks = todo
        .and_then(|o| o.get("tasks"))
        .and_then(|v| v.as_array())
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    tasks
        .iter()
        .enumerate()
        .filter(|(_, t)| {
            let done = t.get("done").and_then(|v| v.as_bool()).unwrap_or(false);
            if !show_completed && done {
                return false;
            }
            if !active_nb.is_empty() && active_nb != "all" {
                let nb = t.get("notebook_id").and_then(|v| v.as_str()).unwrap_or("");
                if !nb.is_empty() && nb != active_nb {
                    return false;
                }
            }
            true
        })
        .map(|(i, _)| i)
        .collect()
}

fn todo_counts(cfg: &Config) -> (usize, usize) {
    let root = cfg.raw_data();
    let todo = root.get("widgets").and_then(|w| w.get("todo_list"));
    let active_nb = todo
        .and_then(|o| o.get("active_notebook_id"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    let tasks = todo
        .and_then(|o| o.get("tasks"))
        .and_then(|v| v.as_array())
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let mut pend = 0usize;
    let mut done = 0usize;
    for t in tasks {
        if !active_nb.is_empty() && active_nb != "all" {
            let nb = t.get("notebook_id").and_then(|v| v.as_str()).unwrap_or("");
            if !nb.is_empty() && nb != active_nb {
                continue;
            }
        }
        if t.get("done").and_then(|v| v.as_bool()).unwrap_or(false) {
            done += 1;
        } else {
            pend += 1;
        }
    }
    (pend, done)
}

fn todo_header_action_rects(cfg: &Config, inner: D2D_RECT_F, dpi: f32) -> (D2D_RECT_F, D2D_RECT_F) {
    let (_, _, sub_y1) = todo_notebook_rects(cfg, inner, dpi);
    let sub_h = 23.0 * dpi;
    let sub_y2 = sub_y1 + sub_h;
    let (pend_c, done_c) = todo_counts(cfg);
    let show_completed = cfg
        .raw_data()
        .pointer("/widgets/todo_list/show_completed")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let clr_w = if done_c > 0 && show_completed {
        (format!("Limpiar ({done_c})").chars().count() as f32 * 5.8 * dpi + 16.0 * dpi)
            .clamp(68.0 * dpi, 108.0 * dpi)
    } else {
        0.0
    };
    let flt_lbl = if show_completed {
        format!("Ver pendientes ({pend_c})")
    } else {
        format!("Ver completados ({done_c})")
    };
    let flt_w = (flt_lbl.chars().count() as f32 * 5.8 * dpi + 30.0 * dpi).clamp(
        112.0 * dpi,
        (inner.right - inner.left - clr_w - 8.0 * dpi).max(96.0 * dpi),
    );
    let max_fx2 = if clr_w > 0.0 {
        inner.right - clr_w - 6.0 * dpi
    } else {
        inner.right
    };
    let fx1 = ((inner.left + inner.right - flt_w) * 0.5)
        .clamp(inner.left, (max_fx2 - flt_w).max(inner.left));
    let toggle = D2D_RECT_F {
        left: fx1,
        top: sub_y1,
        right: (fx1 + flt_w).min(max_fx2),
        bottom: sub_y2,
    };
    let clear = if clr_w > 0.0 {
        D2D_RECT_F {
            left: inner.right - clr_w,
            top: sub_y1,
            right: inner.right,
            bottom: sub_y2,
        }
    } else {
        D2D_RECT_F {
            left: 0.0,
            top: 0.0,
            right: 0.0,
            bottom: 0.0,
        }
    };
    (clear, toggle)
}

fn todo_list_top(cfg: &Config, inner: D2D_RECT_F, dpi: f32) -> f32 {
    let (_, toggle_r) = todo_header_action_rects(cfg, inner, dpi);
    toggle_r.bottom + 12.0 * dpi
}

fn todo_add_fab_rect(inner: D2D_RECT_F, dpi: f32) -> D2D_RECT_F {
    let side = 28.0 * dpi;
    D2D_RECT_F {
        left: inner.right - side,
        top: inner.bottom - side,
        right: inner.right,
        bottom: inner.bottom,
    }
}

fn todo_input_and_tag_rects(inner: D2D_RECT_F, dpi: f32) -> (D2D_RECT_F, D2D_RECT_F) {
    let tag_w = 68.0 * dpi;
    let gap = 6.0 * dpi;
    let h = 28.0 * dpi;
    let top = (inner.bottom - h).max(inner.top + 48.0 * dpi);
    let inp = D2D_RECT_F {
        left: inner.left,
        top,
        right: (inner.right - tag_w - gap).max(inner.left + 80.0 * dpi),
        bottom: top + h,
    };
    let tag = D2D_RECT_F {
        left: inp.right + gap,
        top,
        right: inner.right,
        bottom: top + h,
    };
    (inp, tag)
}

fn parse_optional_hex_rgb(hex: &str) -> Option<(u8, u8, u8)> {
    let s = hex.trim().trim_start_matches('#');
    if s.len() != 6 || !s.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let r = u8::from_str_radix(&s[0..2], 16).ok()?;
    let g = u8::from_str_radix(&s[2..4], 16).ok()?;
    let b = u8::from_str_radix(&s[4..6], 16).ok()?;
    Some((r, g, b))
}

fn todo_wrap_lines(text: &str, max_chars: usize, max_lines: usize) -> Vec<String> {
    let cap = max_chars.max(8);
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return vec![String::new()];
    }
    let mut lines: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut cur_len = 0usize;
    let mut overflowed = false;

    for word in trimmed.split_whitespace() {
        let wlen = word.chars().count();
        if cur_len == 0 {
            if wlen <= cap {
                cur.push_str(word);
                cur_len = wlen;
            } else {
                // Palabra más larga que la línea: partir por caracteres
                let chars: Vec<char> = word.chars().collect();
                let mut pos = 0;
                while pos < chars.len() {
                    let end = (pos + cap).min(chars.len());
                    let chunk: String = chars[pos..end].iter().collect();
                    if end < chars.len() {
                        if lines.len() + 1 >= max_lines {
                            cur = chunk;
                            overflowed = true;
                            break;
                        }
                        lines.push(chunk);
                    } else {
                        cur = chunk;
                        cur_len = end - pos;
                    }
                    pos = end;
                }
                if overflowed {
                    break;
                }
            }
        } else if cur_len + 1 + wlen <= cap {
            cur.push(' ');
            cur.push_str(word);
            cur_len += 1 + wlen;
        } else if lines.len() + 1 >= max_lines {
            overflowed = true;
            break;
        } else {
            lines.push(std::mem::take(&mut cur));
            if wlen <= cap {
                cur.push_str(word);
                cur_len = wlen;
            } else {
                let chars: Vec<char> = word.chars().collect();
                let take = cap.min(chars.len());
                cur = chars[..take].iter().collect();
                cur_len = take;
                if take < chars.len() && lines.len() + 1 >= max_lines {
                    overflowed = true;
                    break;
                }
            }
        }
    }
    if !cur.is_empty() {
        if overflowed {
            let mut chars: Vec<char> = cur.chars().collect();
            if chars.len() >= cap {
                chars.truncate(cap.saturating_sub(1));
            }
            let mut last: String = chars.into_iter().collect();
            last = last.trim_end().to_string();
            last.push('…');
            lines.push(last);
        } else {
            lines.push(cur);
        }
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

fn todo_gear_rect(inner: D2D_RECT_F, dpi: f32) -> D2D_RECT_F {
    let sz = 25.0 * dpi;
    D2D_RECT_F {
        left: (inner.right - sz).max(inner.left),
        top: inner.top,
        right: inner.right,
        bottom: inner.top + sz,
    }
}

fn todo_scroll_track_rects(
    cfg: &Config,
    inner: D2D_RECT_F,
    dpi: f32,
    total_count: usize,
    visible_count: usize,
    scroll: usize,
) -> Option<(D2D_RECT_F, D2D_RECT_F, D2D_RECT_F, D2D_RECT_F)> {
    if total_count == 0 || (visible_count >= total_count && scroll == 0) {
        return None;
    }
    let list_top = todo_list_top(cfg, inner, dpi);
    let list_bottom = (inner.bottom - 34.0 * dpi).max(list_top + 48.0 * dpi);
    let sb_w = 13.0 * dpi;
    let btn_h = 15.0 * dpi;
    let x1 = (inner.right - sb_w).max(inner.left + 20.0 * dpi);
    let x2 = inner.right;
    let up_r = D2D_RECT_F {
        left: x1,
        top: list_top,
        right: x2,
        bottom: list_top + btn_h,
    };
    let down_r = D2D_RECT_F {
        left: x1,
        top: (list_bottom - btn_h).max(up_r.bottom + 8.0 * dpi),
        right: x2,
        bottom: list_bottom,
    };
    let track_r = D2D_RECT_F {
        left: x1,
        top: up_r.bottom + 2.0 * dpi,
        right: x2,
        bottom: down_r.top - 2.0 * dpi,
    };
    let track_h = (track_r.bottom - track_r.top).max(16.0 * dpi);
    let vis = visible_count.max(1).min(total_count);
    let max_off = total_count.saturating_sub(vis);
    let off = scroll.min(max_off);
    let thumb_h = (track_h * (vis as f32 / total_count as f32)).clamp(18.0 * dpi, track_h);
    let frac = if max_off > 0 {
        off as f32 / max_off as f32
    } else {
        0.0
    };
    let ty = track_r.top + frac * (track_h - thumb_h);
    let thumb_r = D2D_RECT_F {
        left: x1 + 2.0 * dpi,
        top: ty,
        right: x2 - 2.0 * dpi,
        bottom: ty + thumb_h,
    };
    Some((track_r, up_r, down_r, thumb_r))
}

struct TodoRowLayout {
    task_idx: usize,
    y1: f32,
    y2: f32,
    lines: Vec<String>,
    line_h: f32,
    chk_rect: D2D_RECT_F,
    del_rect: D2D_RECT_F,
    tag_rgb: Option<(u8, u8, u8)>,
    tag_text_rgb: Option<(u8, u8, u8)>,
    tag_label: String,
    tag_pill_rect: Option<D2D_RECT_F>,
    text_left: f32,
    text_right: f32,
}

#[allow(clippy::too_many_arguments)]
fn todo_compute_rows_with_scroll(
    cfg: &Config,
    inner: D2D_RECT_F,
    dpi: f32,
    font_scale: f32,
    item_spacing: f32,
    scroll: usize,
    respect_bottom: bool,
    reserve_scroll: bool,
) -> (Vec<TodoRowLayout>, f32, usize, bool) {
    let indices = todo_filtered_indices(cfg);
    let total_count = indices.len();
    let tasks = cfg
        .raw_data()
        .pointer("/widgets/todo_list/tasks")
        .and_then(|v| v.as_array())
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let list_top = todo_list_top(cfg, inner, dpi);
    let list_bottom = (inner.bottom - 34.0 * dpi).max(list_top + 32.0 * dpi);

    let fs = font_scale.clamp(0.75, 1.45);
    let chk_sz = (16.0 * dpi).max(14.0);
    let del_w = 18.0 * dpi;
    let right_gutter = if reserve_scroll { 16.0 * dpi } else { 0.0 };
    let eff_right = (inner.right - right_gutter).max(inner.left + 80.0 * dpi);
    let base_row_h = (32.0 * item_spacing).clamp(26.0, 48.0) * dpi;
    let line_h = (17.5 * dpi * fs).max(14.5 * dpi);
    let row_pad_v = (9.0 * item_spacing).clamp(6.0, 15.0) * dpi;
    // Ancho promedio conservador por carácter (incluyendo mayúsculas) para evitar cortes horizontales
    let char_w = (7.2 * dpi * fs).max(5.6 * dpi);

    let mut rows = Vec::new();
    let mut cur_y = list_top;
    let mut overflowed_bottom = false;
    for &task_idx in indices.iter().skip(scroll) {
        let Some(task) = tasks.get(task_idx) else {
            continue;
        };
        let text = task.get("text").and_then(|v| v.as_str()).unwrap_or("");
        let tag_color_raw = task.get("tag_color").and_then(|v| v.as_str()).unwrap_or("");
        let tag_rgb = parse_optional_hex_rgb(tag_color_raw);
        let tag_text_rgb = task
            .get("tag_text_color")
            .and_then(|v| v.as_str())
            .and_then(parse_optional_hex_rgb);
        let tag_label = task
            .get("tag_label")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let show_pill =
            tag_rgb.is_some() && !tag_label.is_empty() && !tag_label.eq_ignore_ascii_case("normal");

        let chk_left = inner.left + 4.0 * dpi;
        let chk_right = chk_left + chk_sz;
        let mut text_left = chk_right + 9.0 * dpi;
        let pill_w = if show_pill {
            ((tag_label.chars().count() as f32) * 5.8 * dpi + 12.0 * dpi)
                .clamp(38.0 * dpi, 86.0 * dpi)
        } else {
            0.0
        };
        if show_pill {
            text_left += pill_w + 6.0 * dpi;
        }
        let text_right = (eff_right - del_w - 4.0 * dpi).max(text_left + 42.0 * dpi);
        let max_chars = ((text_right - text_left) / char_w).floor().max(10.0) as usize;
        let lines = todo_wrap_lines(text, max_chars, 3);
        let rh = base_row_h.max((lines.len() as f32) * line_h + row_pad_v);
        if respect_bottom && !rows.is_empty() && cur_y + rh > list_bottom {
            overflowed_bottom = true;
            break;
        }
        let y1 = cur_y;
        let y2 = cur_y + rh;
        let first_line_cy = if lines.len() <= 1 {
            y1 + rh * 0.5
        } else {
            y1 + row_pad_v * 0.5 + line_h * 0.5
        };
        let chk_rect = D2D_RECT_F {
            left: chk_left,
            top: first_line_cy - chk_sz * 0.5,
            right: chk_right,
            bottom: first_line_cy + chk_sz * 0.5,
        };
        let del_rect = D2D_RECT_F {
            left: eff_right - del_w,
            top: first_line_cy - 10.0 * dpi,
            right: eff_right,
            bottom: first_line_cy + 10.0 * dpi,
        };
        let tag_pill_rect = if show_pill {
            let ph = (15.0 * dpi).max(13.0);
            Some(D2D_RECT_F {
                left: chk_right + 9.0 * dpi,
                top: first_line_cy - ph * 0.5,
                right: chk_right + 9.0 * dpi + pill_w,
                bottom: first_line_cy + ph * 0.5,
            })
        } else {
            None
        };
        rows.push(TodoRowLayout {
            task_idx,
            y1,
            y2,
            lines,
            line_h,
            chk_rect,
            del_rect,
            tag_rgb,
            tag_text_rgb,
            tag_label,
            tag_pill_rect,
            text_left,
            text_right,
        });
        cur_y = y2 + 2.0 * dpi;
    }
    let total_h = (cur_y - list_top).max(0.0);
    let needs_scroll = respect_bottom && (overflowed_bottom || scroll > 0);
    (rows, total_h, total_count, needs_scroll)
}

fn todo_compute_rows(
    cfg: &Config,
    inner: D2D_RECT_F,
    dpi: f32,
    font_scale: f32,
    item_spacing: f32,
    scroll: usize,
    respect_bottom: bool,
) -> (Vec<TodoRowLayout>, f32) {
    let (rows, total_h, _, needs_scroll) = todo_compute_rows_with_scroll(
        cfg,
        inner,
        dpi,
        font_scale,
        item_spacing,
        scroll,
        respect_bottom,
        false,
    );
    if needs_scroll {
        let (rows2, total_h2, _, _) = todo_compute_rows_with_scroll(
            cfg,
            inner,
            dpi,
            font_scale,
            item_spacing,
            scroll,
            respect_bottom,
            true,
        );
        return (rows2, total_h2);
    }
    (rows, total_h)
}

#[allow(clippy::too_many_arguments)]
fn draw_todo_widget(
    ctx: &ID2D1DeviceContext,
    gfx: &GfxContext,
    brush: &ID2D1SolidColorBrush,
    stroke: &ID2D1StrokeStyle,
    cfg: &Config,
    runtime: &SharedWidgetRuntime,
    inner: D2D_RECT_F,
    dpi: f32,
    font_scale: f32,
    item_spacing: f32,
) {
    let todo_obj = cfg
        .raw_data()
        .get("widgets")
        .and_then(|w| w.get("todo_list"));
    let show_completed = todo_obj
        .and_then(|o| o.get("show_completed"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let active_nb = todo_obj
        .and_then(|o| o.get("active_notebook_id"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    let tasks = todo_obj
        .and_then(|o| o.get("tasks"))
        .and_then(|v| v.as_array())
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let (pend_c, done_c) = todo_counts(cfg);

    // Fila 1: Pestañas de cuadernos directamente en cabecera (idéntico a desktop_widgets.py)
    let (nb_pills, plus_opt, _) = todo_notebook_rects(cfg, inner, dpi);
    let mut active_nb_rgb = (59u8, 130u8, 246u8);
    if runtime.todo_rename_nb_id.is_some() {
        let ren_r = D2D_RECT_F {
            left: inner.left,
            top: inner.top,
            right: (inner.right - 29.0 * dpi).max(inner.left + 80.0 * dpi),
            bottom: inner.top + 25.0 * dpi,
        };
        set_rgba(brush, 30, 41, 59, 240);
        unsafe {
            ctx.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: ren_r,
                    radiusX: 7.0 * dpi,
                    radiusY: 7.0 * dpi,
                },
                brush,
            );
        }
        set_rgba(brush, 96, 165, 250, 220);
        unsafe {
            ctx.DrawRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: ren_r,
                    radiusX: 7.0 * dpi,
                    radiusY: 7.0 * dpi,
                },
                brush,
                1.2 * dpi,
                None,
            );
        }
        draw_text(
            ctx,
            gfx,
            brush,
            &format!("Nombre: {}|", runtime.todo_rename_buf),
            10.0 * dpi,
            true,
            0,
            false,
            D2D_RECT_F {
                left: ren_r.left + 8.0 * dpi,
                top: ren_r.top,
                right: ren_r.right - 6.0 * dpi,
                bottom: ren_r.bottom,
            },
            (248, 250, 252, 255),
        );
    } else {
        for (nb_i, (nb, r)) in nb_pills.iter().enumerate() {
            let is_active = nb.id == active_nb
                || (active_nb.is_empty()
                    && nb_pills.first().map(|x| x.0.id.as_str()) == Some(nb.id.as_str()));
            let hovered_nb = matches!(runtime.todo_hover_zone, Some(TodoHoverZone::Notebook(idx)) if idx == nb_i);
            let (cr, cg, cb) = nb.color_rgb;
            if is_active {
                active_nb_rgb = (cr, cg, cb);
            }
            let lbl = todo_notebook_label(nb);
            if is_active {
                set_rgba(brush, cr, cg, cb, if hovered_nb { 108 } else { 86 });
                unsafe {
                    ctx.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: *r,
                            radiusX: 7.0 * dpi,
                            radiusY: 7.0 * dpi,
                        },
                        brush,
                    );
                }
                set_rgba(brush, cr, cg, cb, 235);
                unsafe {
                    ctx.DrawRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: *r,
                            radiusX: 7.0 * dpi,
                            radiusY: 7.0 * dpi,
                        },
                        brush,
                        1.0 * dpi,
                        None,
                    );
                    ctx.DrawLine(
                        Vector2 {
                            x: r.left + 6.0 * dpi,
                            y: r.bottom - 1.0 * dpi,
                        },
                        Vector2 {
                            x: r.right - 6.0 * dpi,
                            y: r.bottom - 1.0 * dpi,
                        },
                        brush,
                        2.0 * dpi,
                        Some(stroke),
                    );
                }
                draw_text(
                    ctx,
                    gfx,
                    brush,
                    &lbl,
                    10.0 * dpi,
                    true,
                    1,
                    false,
                    *r,
                    (255, 255, 255, 255),
                );
            } else {
                set_rgba(brush, 255, 255, 255, if hovered_nb { 34 } else { 16 });
                unsafe {
                    ctx.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: *r,
                            radiusX: 7.0 * dpi,
                            radiusY: 7.0 * dpi,
                        },
                        brush,
                    );
                }
                set_rgba(brush, 148, 163, 184, if hovered_nb { 110 } else { 48 });
                unsafe {
                    ctx.DrawRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: *r,
                            radiusX: 7.0 * dpi,
                            radiusY: 7.0 * dpi,
                        },
                        brush,
                        1.0 * dpi,
                        None,
                    );
                }
                let dot_r = 2.6 * dpi;
                let dot_cx = r.left + 8.0 * dpi;
                let dot_cy = (r.top + r.bottom) * 0.5;
                set_rgba(brush, cr, cg, cb, 230);
                unsafe {
                    ctx.FillEllipse(
                        &D2D1_ELLIPSE {
                            point: Vector2 {
                                x: dot_cx,
                                y: dot_cy,
                            },
                            radiusX: dot_r,
                            radiusY: dot_r,
                        },
                        brush,
                    );
                }
                draw_text(
                    ctx,
                    gfx,
                    brush,
                    &lbl,
                    10.0 * dpi,
                    false,
                    1,
                    false,
                    D2D_RECT_F {
                        left: r.left + 8.0 * dpi,
                        top: r.top,
                        right: r.right,
                        bottom: r.bottom,
                    },
                    if hovered_nb {
                        (241, 245, 249, 245)
                    } else {
                        (203, 213, 225, 225)
                    },
                );
            }
        }
        if let Some(pr) = plus_opt {
            let hovered_plus = matches!(runtime.todo_hover_zone, Some(TodoHoverZone::NewNotebook));
            set_rgba(brush, 255, 255, 255, if hovered_plus { 38 } else { 18 });
            unsafe {
                ctx.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: pr,
                        radiusX: 6.0 * dpi,
                        radiusY: 6.0 * dpi,
                    },
                    brush,
                );
            }
            set_rgba(brush, 148, 163, 184, if hovered_plus { 120 } else { 58 });
            unsafe {
                ctx.DrawRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: pr,
                        radiusX: 6.0 * dpi,
                        radiusY: 6.0 * dpi,
                    },
                    brush,
                    1.0 * dpi,
                    None,
                );
            }
            draw_text(
                ctx,
                gfx,
                brush,
                "+",
                12.0 * dpi,
                true,
                1,
                false,
                pr,
                (226, 232, 240, 235),
            );
        }
    }

    // Botón ⚙ de configuración de cuadernos en esquina superior derecha
    let gear_r = todo_gear_rect(inner, dpi);
    let hovered_gear = matches!(runtime.todo_hover_zone, Some(TodoHoverZone::Gear));
    set_rgba(brush, 255, 255, 255, if hovered_gear { 42 } else { 18 });
    unsafe {
        ctx.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: gear_r,
                radiusX: 6.0 * dpi,
                radiusY: 6.0 * dpi,
            },
            brush,
        );
    }
    set_rgba(brush, 148, 163, 184, if hovered_gear { 130 } else { 54 });
    unsafe {
        ctx.DrawRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: gear_r,
                radiusX: 6.0 * dpi,
                radiusY: 6.0 * dpi,
            },
            brush,
            1.0 * dpi,
            None,
        );
    }
    draw_text(
        ctx,
        gfx,
        brush,
        "⚙",
        11.5 * dpi,
        false,
        1,
        false,
        gear_r,
        if hovered_gear {
            (248, 250, 252, 255)
        } else {
            (186, 200, 218, 225)
        },
    );

    // Fila 2: Píldora centrada '✓ Ver completados (N)' + 'Limpiar (N)' opcional
    let (clear_r, toggle_r) = todo_header_action_rects(cfg, inner, dpi);
    let flt_rad = (toggle_r.bottom - toggle_r.top) * 0.5;
    if show_completed {
        set_rgba(brush, 16, 185, 129, 78);
    } else {
        set_rgba(brush, 255, 255, 255, 18);
    }
    unsafe {
        ctx.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: toggle_r,
                radiusX: flt_rad,
                radiusY: flt_rad,
            },
            brush,
        );
    }
    if show_completed {
        set_rgba(brush, 52, 211, 153, 215);
    } else {
        set_rgba(brush, 148, 163, 184, 92);
    }
    unsafe {
        ctx.DrawRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: toggle_r,
                radiusX: flt_rad,
                radiusY: flt_rad,
            },
            brush,
            1.0 * dpi,
            None,
        );
    }
    let fcy = (toggle_r.top + toggle_r.bottom) * 0.5;
    let fix = toggle_r.left + 10.0 * dpi;
    unsafe {
        if show_completed {
            set_rgba(brush, 236, 253, 245, 250);
            ctx.DrawLine(
                Vector2 {
                    x: fix + 4.0 * dpi,
                    y: fcy - 3.5 * dpi,
                },
                Vector2 { x: fix, y: fcy },
                brush,
                1.6 * dpi,
                Some(stroke),
            );
            ctx.DrawLine(
                Vector2 { x: fix, y: fcy },
                Vector2 {
                    x: fix + 4.0 * dpi,
                    y: fcy + 3.5 * dpi,
                },
                brush,
                1.6 * dpi,
                Some(stroke),
            );
            ctx.DrawLine(
                Vector2 { x: fix, y: fcy },
                Vector2 {
                    x: fix + 7.5 * dpi,
                    y: fcy,
                },
                brush,
                1.6 * dpi,
                Some(stroke),
            );
        } else {
            set_rgba(brush, 52, 211, 153, 245);
            ctx.DrawLine(
                Vector2 {
                    x: fix,
                    y: fcy + 0.5 * dpi,
                },
                Vector2 {
                    x: fix + 2.8 * dpi,
                    y: fcy + 3.2 * dpi,
                },
                brush,
                1.8 * dpi,
                Some(stroke),
            );
            ctx.DrawLine(
                Vector2 {
                    x: fix + 2.8 * dpi,
                    y: fcy + 3.2 * dpi,
                },
                Vector2 {
                    x: fix + 7.4 * dpi,
                    y: fcy - 3.0 * dpi,
                },
                brush,
                1.8 * dpi,
                Some(stroke),
            );
        }
    }
    let flt_lbl = if show_completed {
        format!("Ver pendientes ({pend_c})")
    } else {
        format!("Ver completados ({done_c})")
    };
    draw_text(
        ctx,
        gfx,
        brush,
        &flt_lbl,
        9.5 * dpi,
        true,
        0,
        false,
        D2D_RECT_F {
            left: fix + 12.0 * dpi,
            top: toggle_r.top,
            right: toggle_r.right - 6.0 * dpi,
            bottom: toggle_r.bottom,
        },
        if show_completed {
            (236, 253, 245, 255)
        } else {
            (226, 232, 240, 242)
        },
    );

    if clear_r.right > clear_r.left {
        let cr = (clear_r.bottom - clear_r.top) * 0.5;
        set_rgba(brush, 239, 68, 68, 128);
        unsafe {
            ctx.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: clear_r,
                    radiusX: cr,
                    radiusY: cr,
                },
                brush,
            );
        }
        set_rgba(brush, 252, 165, 165, 220);
        unsafe {
            ctx.DrawRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: clear_r,
                    radiusX: cr,
                    radiusY: cr,
                },
                brush,
                1.0 * dpi,
                None,
            );
        }
        draw_text(
            ctx,
            gfx,
            brush,
            &format!("Limpiar ({done_c})"),
            9.2 * dpi,
            true,
            1,
            false,
            clear_r,
            (254, 226, 226, 255),
        );
    }

    // Divisor sutil coloreado por el cuaderno activo (igual que Python)
    let div_y = toggle_r.bottom + 6.0 * dpi;
    set_rgba(brush, active_nb_rgb.0, active_nb_rgb.1, active_nb_rgb.2, 72);
    unsafe {
        ctx.DrawLine(
            Vector2 {
                x: inner.left,
                y: div_y,
            },
            Vector2 {
                x: inner.right,
                y: div_y,
            },
            brush,
            1.0 * dpi,
            None,
        );
    }

    let (rows, _, total_count, needs_scroll) = todo_compute_rows_with_scroll(
        cfg,
        inner,
        dpi,
        font_scale,
        item_spacing,
        runtime.todo_scroll,
        true,
        false,
    );
    let (rows, total_count, needs_scroll) = if needs_scroll {
        let (rows2, _, tc2, ns2) = todo_compute_rows_with_scroll(
            cfg,
            inner,
            dpi,
            font_scale,
            item_spacing,
            runtime.todo_scroll,
            true,
            true,
        );
        (rows2, tc2, ns2)
    } else {
        (rows, total_count, needs_scroll)
    };
    let scroll_rects = if needs_scroll {
        todo_scroll_track_rects(
            cfg,
            inner,
            dpi,
            total_count,
            rows.len(),
            runtime.todo_scroll,
        )
    } else {
        None
    };

    for (slot_idx, row) in rows.iter().enumerate() {
        let Some(task) = tasks.get(row.task_idx) else {
            continue;
        };
        let tid = task.get("id").and_then(|v| v.as_str()).unwrap_or("");
        let is_editing_task = !tid.is_empty() && runtime.todo_edit_task_id.as_deref() == Some(tid);
        let is_drag_src = runtime.todo_drag_active
            && !tid.is_empty()
            && runtime.todo_drag_task_id.as_deref() == Some(tid);
        let is_row_hovered = match &runtime.todo_hover_zone {
            Some(TodoHoverZone::Task(htid))
            | Some(TodoHoverZone::Checkbox(htid))
            | Some(TodoHoverZone::TagPill(htid))
            | Some(TodoHoverZone::Delete(htid)) => !tid.is_empty() && htid == tid,
            _ => false,
        };
        let done = task.get("done").and_then(|v| v.as_bool()).unwrap_or(false);

        // Fondo de hover o arrastre activo (igual que Python desktop_widgets.py)
        if is_drag_src || (is_row_hovered && !is_editing_task) {
            let row_bg = D2D_RECT_F {
                left: inner.left + 1.0 * dpi,
                top: row.y1 + 1.0 * dpi,
                right: row.del_rect.right + 1.0 * dpi,
                bottom: row.y2 - 1.0 * dpi,
            };
            if is_drag_src {
                set_rgba(brush, 56, 189, 248, 38);
            } else {
                set_rgba(brush, 255, 255, 255, 16);
            }
            unsafe {
                ctx.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: row_bg,
                        radiusX: 7.0 * dpi,
                        radiusY: 7.0 * dpi,
                    },
                    brush,
                );
            }
            if is_drag_src {
                set_rgba(brush, 56, 189, 248, 195);
                unsafe {
                    ctx.DrawRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: row_bg,
                            radiusX: 7.0 * dpi,
                            radiusY: 7.0 * dpi,
                        },
                        brush,
                        1.1 * dpi,
                        None,
                    );
                }
            }
        }

        // Barrita vertical de acento si tiene etiqueta real
        if let Some((er, eg, eb)) = row.tag_rgb {
            let bar_r = D2D_RECT_F {
                left: inner.left - 2.0 * dpi,
                top: row.y1 + 4.0 * dpi,
                right: inner.left + 1.0 * dpi,
                bottom: (row.y2 - 4.0 * dpi).max(row.y1 + 12.0 * dpi),
            };
            set_rgba(brush, er, eg, eb, if done { 120 } else { 240 });
            unsafe {
                ctx.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: bar_r,
                        radiusX: 1.5 * dpi,
                        radiusY: 1.5 * dpi,
                    },
                    brush,
                );
            }
        }

        // Casilla de verificación
        let chk = row.chk_rect;
        let chk_rad = (4.0 * dpi).max(3.0);
        let chk_hovered = matches!(
            &runtime.todo_hover_zone,
            Some(TodoHoverZone::Checkbox(htid)) if !tid.is_empty() && htid == tid
        );
        if done {
            set_rgba(brush, 16, 185, 129, if chk_hovered { 255 } else { 235 });
            unsafe {
                ctx.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: chk,
                        radiusX: chk_rad,
                        radiusY: chk_rad,
                    },
                    brush,
                );
                let cw = chk.right - chk.left;
                let ch = chk.bottom - chk.top;
                let p1 = Vector2 {
                    x: chk.left + cw * 0.22,
                    y: chk.top + ch * 0.52,
                };
                let p2 = Vector2 {
                    x: chk.left + cw * 0.44,
                    y: chk.top + ch * 0.74,
                };
                let p3 = Vector2 {
                    x: chk.left + cw * 0.78,
                    y: chk.top + ch * 0.28,
                };
                set_rgba(brush, 255, 255, 255, 255);
                let sw = (1.9 * dpi).max(1.5);
                ctx.DrawLine(p1, p2, brush, sw, Some(stroke));
                ctx.DrawLine(p2, p3, brush, sw, Some(stroke));
            }
        } else {
            set_rgba(brush, 22, 30, 46, if chk_hovered { 250 } else { 220 });
            unsafe {
                ctx.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: chk,
                        radiusX: chk_rad,
                        radiusY: chk_rad,
                    },
                    brush,
                );
            }
            let (or, og, ob, oa) = match row.tag_rgb {
                Some((er, eg, eb)) => (er, eg, eb, if chk_hovered { 255 } else { 230 }),
                None => (148, 163, 184, if chk_hovered { 255 } else { 215 }),
            };
            set_rgba(brush, or, og, ob, oa);
            unsafe {
                ctx.DrawRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: chk,
                        radiusX: chk_rad,
                        radiusY: chk_rad,
                    },
                    brush,
                    (if chk_hovered { 1.8 } else { 1.4 } * dpi).max(1.2),
                    None,
                );
            }
        }

        // Píldora de etiqueta de prioridad / personalizada
        if let (Some(pr), Some((er, eg, eb))) = (row.tag_pill_rect, row.tag_rgb) {
            let pill_hovered = matches!(
                &runtime.todo_hover_zone,
                Some(TodoHoverZone::TagPill(htid)) if !tid.is_empty() && htid == tid
            );
            let ph = (pr.bottom - pr.top) * 0.5;
            set_rgba(
                brush,
                er,
                eg,
                eb,
                if done {
                    44
                } else if pill_hovered {
                    118
                } else {
                    78
                },
            );
            unsafe {
                ctx.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: pr,
                        radiusX: ph,
                        radiusY: ph,
                    },
                    brush,
                );
            }
            set_rgba(brush, er, eg, eb, if done { 125 } else { 230 });
            unsafe {
                ctx.DrawRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: pr,
                        radiusX: ph,
                        radiusY: ph,
                    },
                    brush,
                    1.0 * dpi,
                    None,
                );
            }
            let (tr, tg, tb) = row.tag_text_rgb.unwrap_or_else(|| {
                let lum = 0.299 * f32::from(er) + 0.587 * f32::from(eg) + 0.114 * f32::from(eb);
                if lum > 205.0 {
                    (20, 24, 34)
                } else {
                    (248, 250, 252)
                }
            });
            draw_text(
                ctx,
                gfx,
                brush,
                &row.tag_label,
                8.5 * dpi,
                true,
                1,
                false,
                pr,
                (tr, tg, tb, if done { 165 } else { 250 }),
            );
        }

        let txt_sz = 12.2 * dpi * font_scale.clamp(0.75, 1.45);
        if is_editing_task {
            let edit_r = D2D_RECT_F {
                left: row.text_left - 4.0 * dpi,
                top: row.y1 + 2.0 * dpi,
                right: row.text_right,
                bottom: row.y2 - 2.0 * dpi,
            };
            set_rgba(brush, 59, 130, 246, 62);
            unsafe {
                ctx.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: edit_r,
                        radiusX: 5.0 * dpi,
                        radiusY: 5.0 * dpi,
                    },
                    brush,
                );
            }
            let disp_txt = format!("{}|", runtime.todo_edit_buf);
            draw_text(
                ctx,
                gfx,
                brush,
                &disp_txt,
                txt_sz,
                true,
                0,
                true,
                D2D_RECT_F {
                    left: row.text_left,
                    top: row.y1 + 2.0 * dpi,
                    right: row.text_right - 2.0 * dpi,
                    bottom: row.y2 - 2.0 * dpi,
                },
                (255, 255, 255, 255),
            );
        } else {
            let total_txt_h = (row.lines.len() as f32) * row.line_h;
            let block_y0 = row.y1 + ((row.y2 - row.y1) - total_txt_h) * 0.5;
            let txt_col = if done {
                (148, 163, 184, 180)
            } else {
                (241, 245, 249, 248)
            };
            for (li, line) in row.lines.iter().enumerate() {
                let ly1 = block_y0 + (li as f32) * row.line_h;
                let ly2 = ly1 + row.line_h;
                draw_text(
                    ctx,
                    gfx,
                    brush,
                    line,
                    txt_sz,
                    false,
                    0,
                    false,
                    D2D_RECT_F {
                        left: row.text_left,
                        top: ly1,
                        right: row.text_right,
                        bottom: ly2,
                    },
                    txt_col,
                );
                if done && !line.is_empty() {
                    let est_w = ((line.chars().count() as f32) * 6.0 * dpi * font_scale)
                        .min(row.text_right - row.text_left);
                    let sy = (ly1 + ly2) * 0.5;
                    set_rgba(brush, 148, 163, 184, 175);
                    unsafe {
                        ctx.DrawLine(
                            Vector2 {
                                x: row.text_left,
                                y: sy,
                            },
                            Vector2 {
                                x: row.text_left + est_w,
                                y: sy,
                            },
                            brush,
                            1.1 * dpi,
                            None,
                        );
                    }
                }
            }
        }

        // Botón eliminar × (más visible al pasar el mouse sobre la fila o la X)
        let del_hovered = matches!(
            &runtime.todo_hover_zone,
            Some(TodoHoverZone::Delete(htid)) if !tid.is_empty() && htid == tid
        );
        let del_col = if del_hovered {
            (248, 113, 113, 250)
        } else if is_row_hovered {
            (203, 213, 225, 195)
        } else {
            (148, 163, 184, 82)
        };
        draw_text(
            ctx,
            gfx,
            brush,
            "×",
            11.5 * dpi,
            del_hovered,
            1,
            false,
            row.del_rect,
            del_col,
        );

        // Línea azul cian indicando dónde caerá la tarea arrastrada
        if runtime.todo_drag_active && runtime.todo_drag_target_slot == Some(slot_idx) {
            set_rgba(brush, 56, 189, 248, 245);
            unsafe {
                ctx.DrawLine(
                    Vector2 {
                        x: inner.left + 2.0 * dpi,
                        y: row.y1,
                    },
                    Vector2 {
                        x: row.del_rect.right,
                        y: row.y1,
                    },
                    brush,
                    2.2 * dpi,
                    Some(stroke),
                );
            }
        }
    }
    if runtime.todo_drag_active
        && runtime.todo_drag_target_slot == Some(rows.len())
        && !rows.is_empty()
    {
        if let Some(last) = rows.last() {
            set_rgba(brush, 56, 189, 248, 245);
            unsafe {
                ctx.DrawLine(
                    Vector2 {
                        x: inner.left + 2.0 * dpi,
                        y: last.y2 + 1.0 * dpi,
                    },
                    Vector2 {
                        x: last.del_rect.right,
                        y: last.y2 + 1.0 * dpi,
                    },
                    brush,
                    2.2 * dpi,
                    Some(stroke),
                );
            }
        }
    }

    if let Some((track_r, up_r, down_r, thumb_r)) = scroll_rects {
        let up_h = matches!(runtime.todo_hover_zone, Some(TodoHoverZone::ScrollUp));
        let dn_h = matches!(runtime.todo_hover_zone, Some(TodoHoverZone::ScrollDown));
        set_rgba(brush, 255, 255, 255, 14);
        unsafe {
            ctx.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: track_r,
                    radiusX: 4.0 * dpi,
                    radiusY: 4.0 * dpi,
                },
                brush,
            );
        }
        set_rgba(brush, 148, 163, 184, 150);
        unsafe {
            ctx.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: thumb_r,
                    radiusX: 4.0 * dpi,
                    radiusY: 4.0 * dpi,
                },
                brush,
            );
        }
        draw_text(
            ctx,
            gfx,
            brush,
            "▲",
            8.0 * dpi,
            up_h,
            1,
            false,
            up_r,
            if up_h {
                (248, 250, 252, 245)
            } else {
                (148, 163, 184, 185)
            },
        );
        draw_text(
            ctx,
            gfx,
            brush,
            "▼",
            8.0 * dpi,
            dn_h,
            1,
            false,
            down_r,
            if dn_h {
                (248, 250, 252, 245)
            } else {
                (148, 163, 184, 185)
            },
        );
    }

    if rows.is_empty() {
        let empty_msg = if show_completed {
            "No hay tareas completadas aún."
        } else {
            "Sin pendientes. Pulsa + para crear."
        };
        draw_text(
            ctx,
            gfx,
            brush,
            empty_msg,
            11.0 * dpi,
            false,
            0,
            false,
            D2D_RECT_F {
                left: inner.left + 4.0 * dpi,
                top: todo_list_top(cfg, inner, dpi) + 6.0 * dpi,
                right: inner.right - 4.0 * dpi,
                bottom: inner.bottom - 34.0 * dpi,
            },
            (148, 163, 184, 210),
        );
    }

    // Pie de To-Do: crear etiqueta personalizada inline, barra de entrada rápida o botón flotante verde '+'
    if runtime.todo_create_tag_target_tid.is_some() {
        let (inp_r, tag_r) = todo_input_and_tag_rects(inner, dpi);
        set_rgba(brush, 255, 255, 255, 28);
        unsafe {
            ctx.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: inp_r,
                    radiusX: 8.0 * dpi,
                    radiusY: 8.0 * dpi,
                },
                brush,
            );
        }
        set_rgba(brush, 168, 85, 247, 210);
        unsafe {
            ctx.DrawRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: inp_r,
                    radiusX: 8.0 * dpi,
                    radiusY: 8.0 * dpi,
                },
                brush,
                1.2 * dpi,
                None,
            );
        }
        let inp_text = if runtime.todo_create_tag_buf.is_empty() {
            "Nombre etiqueta (Enter)|".to_string()
        } else {
            format!("Etiqueta: {}|", runtime.todo_create_tag_buf)
        };
        draw_text(
            ctx,
            gfx,
            brush,
            &inp_text,
            10.5 * dpi,
            false,
            0,
            false,
            D2D_RECT_F {
                left: inp_r.left + 8.0 * dpi,
                top: inp_r.top,
                right: inp_r.right - 8.0 * dpi,
                bottom: inp_r.bottom,
            },
            if runtime.todo_create_tag_buf.is_empty() {
                (192, 180, 224, 210)
            } else {
                (248, 250, 252, 255)
            },
        );
        let (cname, chex) = NB_PALETTE[runtime.todo_create_tag_color_idx % NB_PALETTE.len()];
        let (cr, cg, cb) = parse_hex_rgb(chex);
        set_rgba(brush, cr, cg, cb, 220);
        unsafe {
            ctx.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: tag_r,
                    radiusX: 8.0 * dpi,
                    radiusY: 8.0 * dpi,
                },
                brush,
            );
        }
        let lum = 0.299 * f32::from(cr) + 0.587 * f32::from(cg) + 0.114 * f32::from(cb);
        let tcol = if lum > 195.0 {
            (18, 22, 32, 255)
        } else {
            (255, 255, 255, 255)
        };
        draw_text(
            ctx,
            gfx,
            brush,
            cname,
            9.5 * dpi,
            true,
            1,
            false,
            tag_r,
            tcol,
        );
    } else if runtime.todo_input_active {
        let (inp_r, tag_r) = todo_input_and_tag_rects(inner, dpi);
        set_rgba(brush, 255, 255, 255, 28);
        unsafe {
            ctx.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: inp_r,
                    radiusX: 8.0 * dpi,
                    radiusY: 8.0 * dpi,
                },
                brush,
            );
        }
        set_rgba(brush, 96, 165, 250, 185);
        unsafe {
            ctx.DrawRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: inp_r,
                    radiusX: 8.0 * dpi,
                    radiusY: 8.0 * dpi,
                },
                brush,
                1.1 * dpi,
                None,
            );
        }
        let inp_text = if runtime.todo_input.is_empty() {
            "Escribe y pulsa Enter|"
        } else {
            &runtime.todo_input
        };
        draw_text(
            ctx,
            gfx,
            brush,
            inp_text,
            11.0 * dpi,
            false,
            0,
            false,
            D2D_RECT_F {
                left: inp_r.left + 8.0 * dpi,
                top: inp_r.top,
                right: inp_r.right - 8.0 * dpi,
                bottom: inp_r.bottom,
            },
            if runtime.todo_input.is_empty() {
                (148, 163, 184, 195)
            } else {
                (248, 250, 252, 250)
            },
        );
        let (_, tag_lbl, _, (tr, tg, tb)) =
            PRIORITY_TAGS[runtime.todo_tag_idx % PRIORITY_TAGS.len()];
        set_rgba(brush, tr, tg, tb, 185);
        unsafe {
            ctx.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: tag_r,
                    radiusX: 8.0 * dpi,
                    radiusY: 8.0 * dpi,
                },
                brush,
            );
        }
        draw_text(
            ctx,
            gfx,
            brush,
            tag_lbl,
            9.5 * dpi,
            true,
            1,
            false,
            tag_r,
            (255, 255, 255, 250),
        );
    } else {
        let fab = todo_add_fab_rect(inner, dpi);
        let rad = (fab.right - fab.left) * 0.5;
        set_rgba(brush, 16, 185, 129, 225);
        unsafe {
            ctx.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: fab,
                    radiusX: rad,
                    radiusY: rad,
                },
                brush,
            );
            let cx = (fab.left + fab.right) * 0.5;
            let cy = (fab.top + fab.bottom) * 0.5;
            let arm = 5.5 * dpi;
            set_rgba(brush, 255, 255, 255, 255);
            ctx.DrawLine(
                Vector2 { x: cx - arm, y: cy },
                Vector2 { x: cx + arm, y: cy },
                brush,
                2.0 * dpi,
                Some(stroke),
            );
            ctx.DrawLine(
                Vector2 { x: cx, y: cy - arm },
                Vector2 { x: cx, y: cy + arm },
                brush,
                2.0 * dpi,
                Some(stroke),
            );
        }
    }
}

fn notes_action_bar_rects(
    wobj: Option<&Value>,
    inner: D2D_RECT_F,
    dpi: f32,
) -> (D2D_RECT_F, D2D_RECT_F, D2D_RECT_F, f32) {
    let (_, cat_bottom) = notes_category_rects(wobj, inner, dpi);
    let y1 = cat_bottom + 2.0 * dpi;
    let h = 26.0 * dpi;
    let gap = 6.0 * dpi;
    let new_w = 78.0 * dpi;
    let copy_w = 64.0 * dpi;
    let new_r = D2D_RECT_F {
        left: inner.left,
        top: y1,
        right: (inner.left + new_w).min(inner.right),
        bottom: y1 + h,
    };
    let copy_r = D2D_RECT_F {
        left: new_r.right + gap,
        top: y1,
        right: (new_r.right + gap + copy_w).min(inner.right),
        bottom: y1 + h,
    };
    let search_r = D2D_RECT_F {
        left: copy_r.right + gap,
        top: y1,
        right: inner.right,
        bottom: y1 + h,
    };
    (new_r, copy_r, search_r, y1 + h + 8.0 * dpi)
}

fn notes_category_rects(
    wobj: Option<&Value>,
    inner: D2D_RECT_F,
    dpi: f32,
) -> (Vec<(String, D2D_RECT_F)>, f32) {
    let cats: Vec<String> = wobj
        .and_then(|o| o.get("categories"))
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| {
                    v.as_str()
                        .or_else(|| v.get("name").and_then(|n| n.as_str()))
                        .map(|s| s.trim().to_string())
                })
                .filter(|s| !s.is_empty())
                .take(5)
                .collect()
        })
        .unwrap_or_default();
    let y1 = inner.top + 28.0 * dpi;
    let h = 24.0 * dpi;
    let gap = 6.0 * dpi;
    let mut x = inner.left;
    let mut entries = vec!["Todas".to_string()];
    if cats.is_empty() {
        entries.push("General".to_string());
    } else {
        entries.extend(cats);
    }
    let mut out = Vec::new();
    for c in entries {
        let w =
            ((c.chars().count() as f32) * 6.8 * dpi + 18.0 * dpi).clamp(48.0 * dpi, 110.0 * dpi);
        if x + w > inner.right && !out.is_empty() {
            break;
        }
        out.push((
            c,
            D2D_RECT_F {
                left: x,
                top: y1,
                right: (x + w).min(inner.right),
                bottom: y1 + h,
            },
        ));
        x += w + gap;
    }
    (out, y1 + h + 6.0 * dpi)
}

fn notes_header_rects(inner: D2D_RECT_F, dpi: f32) -> (D2D_RECT_F, D2D_RECT_F) {
    let h = 22.0 * dpi;
    let menu_w = 24.0 * dpi;
    let view_w = 56.0 * dpi;
    let gap = 5.0 * dpi;
    let menu_r = D2D_RECT_F {
        left: (inner.right - menu_w).max(inner.left),
        top: inner.top,
        right: inner.right,
        bottom: inner.top + h,
    };
    let view_r = D2D_RECT_F {
        left: (menu_r.left - gap - view_w).max(inner.left),
        top: inner.top,
        right: (menu_r.left - gap).max(inner.left),
        bottom: inner.top + h,
    };
    (view_r, menu_r)
}

fn notes_categories_list(wobj: Option<&Value>) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(arr) = wobj
        .and_then(|o| o.get("categories"))
        .and_then(|v| v.as_array())
    {
        for v in arr {
            let s = v
                .as_str()
                .or_else(|| v.get("name").and_then(|n| n.as_str()))
                .unwrap_or("")
                .trim();
            if !s.is_empty() && !out.iter().any(|x: &String| x.eq_ignore_ascii_case(s)) {
                out.push(s.to_string());
            }
        }
    }
    if out.is_empty() {
        out.push("General".to_string());
    }
    out
}

fn notes_filtered_indices(wobj: Option<&Value>, search_query: &str) -> Vec<usize> {
    let notes = wobj
        .and_then(|o| o.get("notes"))
        .and_then(|v| v.as_array())
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let act_cat = wobj
        .and_then(|o| o.get("active_category"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    let q = search_query.trim().to_ascii_lowercase();
    let mut out: Vec<usize> = notes
        .iter()
        .enumerate()
        .filter(|(_, n)| {
            let cat_ok = if act_cat.is_empty()
                || act_cat.eq_ignore_ascii_case("todas")
                || act_cat == "all"
            {
                true
            } else {
                n.get("category")
                    .and_then(|v| v.as_str())
                    .map(|c| c.eq_ignore_ascii_case(act_cat))
                    .unwrap_or(false)
            };
            if !cat_ok {
                return false;
            }
            if q.is_empty() {
                return true;
            }
            let title = n
                .get("title")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let content = n
                .get("content")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let cat = n
                .get("category")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            title.contains(&q) || content.contains(&q) || cat.contains(&q)
        })
        .map(|(i, _)| i)
        .collect();
    out.sort_by_key(|&i| {
        let pinned = notes[i]
            .get("pinned")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if pinned {
            0u8
        } else {
            1u8
        }
    });
    out
}

fn notes_card_layout(
    view: &str,
    filtered_len: usize,
    avail_w: f32,
    avail_h: f32,
    dpi: f32,
) -> (bool, usize, f32, f32) {
    let is_list = view.eq_ignore_ascii_case("list");
    let is_grid = !is_list && filtered_len > 1 && avail_w >= 260.0 * dpi;
    let cols = if is_grid { 2usize } else { 1usize };
    let gap = 8.0 * dpi;
    let card_w = (avail_w - gap * ((cols - 1) as f32)) / (cols as f32);
    let card_h = if is_list {
        68.0 * dpi
    } else if filtered_len == 1 {
        avail_h.min(240.0 * dpi)
    } else if is_grid {
        116.0 * dpi
    } else {
        110.0 * dpi
    };
    (is_grid, cols, card_w, card_h)
}

#[allow(clippy::too_many_arguments)]
fn draw_notes_widget(
    ctx: &ID2D1DeviceContext,
    gfx: &GfxContext,
    brush: &ID2D1SolidColorBrush,
    wobj: Option<&Value>,
    runtime: &SharedWidgetRuntime,
    inner: D2D_RECT_F,
    dpi: f32,
    font_scale: f32,
) {
    let copied = runtime
        .note_copied_until
        .map(|t| Instant::now() < t)
        .unwrap_or(false);
    let view = wobj
        .and_then(|o| o.get("view"))
        .and_then(|v| v.as_str())
        .unwrap_or("grid");
    let def_color = wobj
        .and_then(|o| o.get("default_color"))
        .and_then(|v| v.as_str())
        .unwrap_or("#1e3a5f");
    let def_fs = wobj
        .and_then(|o| o.get("default_font_size"))
        .and_then(|v| v.as_f64())
        .unwrap_or(11.0)
        .clamp(8.5, 16.0) as f32;
    let act_cat = wobj
        .and_then(|o| o.get("active_category"))
        .and_then(|v| v.as_str())
        .unwrap_or("Todas");
    let def_op = wobj
        .and_then(|o| o.get("default_note_opacity"))
        .and_then(|v| v.as_f64())
        .unwrap_or(0.36)
        .clamp(0.18, 0.90) as f32;
    let card_alpha = ((def_op * 255.0).round() as i32).clamp(48, 230) as u8;
    let sel_id = wobj
        .and_then(|o| o.get("selected_id"))
        .and_then(|v| v.as_str())
        .unwrap_or("");

    // Fila 1: Título "Notas" + toggle vista (Cuadrícula/Lista) + botón ⚙
    let (view_r, menu_r) = notes_header_rects(inner, dpi);
    draw_text(
        ctx,
        gfx,
        brush,
        "Notas",
        13.5 * dpi,
        true,
        0,
        false,
        D2D_RECT_F {
            left: inner.left,
            top: inner.top,
            right: (view_r.left - 6.0 * dpi).max(inner.left + 40.0 * dpi),
            bottom: inner.top + 22.0 * dpi,
        },
        (248, 250, 252, 248),
    );
    // Coincide con Python notes_widget.py: muestra la vista a la que se cambiará al hacer clic.
    let view_lbl = if view.eq_ignore_ascii_case("list") {
        "Cuad."
    } else {
        "Lista"
    };
    for (btn_r, lbl) in [(view_r, view_lbl), (menu_r, "⚙")] {
        set_rgba(brush, 255, 255, 255, 18);
        unsafe {
            ctx.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: btn_r,
                    radiusX: 6.0 * dpi,
                    radiusY: 6.0 * dpi,
                },
                brush,
            );
        }
        set_rgba(brush, 148, 163, 184, 52);
        unsafe {
            ctx.DrawRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: btn_r,
                    radiusX: 6.0 * dpi,
                    radiusY: 6.0 * dpi,
                },
                brush,
                1.0 * dpi,
                None,
            );
        }
        draw_text(
            ctx,
            gfx,
            brush,
            lbl,
            9.2 * dpi,
            true,
            1,
            false,
            btn_r,
            (226, 232, 240, 230),
        );
    }

    // Fila 2: Categorías ("Todas", "General", ...)
    let (cat_pills, _) = notes_category_rects(wobj, inner, dpi);
    for (cname, cr) in &cat_pills {
        let is_act =
            cname.eq_ignore_ascii_case(act_cat) || (act_cat.trim().is_empty() && cname == "Todas");
        set_rgba(
            brush,
            if is_act { 59 } else { 255 },
            if is_act { 130 } else { 255 },
            if is_act { 246 } else { 255 },
            if is_act { 165 } else { 18 },
        );
        unsafe {
            ctx.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: *cr,
                    radiusX: 7.0 * dpi,
                    radiusY: 7.0 * dpi,
                },
                brush,
            );
        }
        if !is_act {
            set_rgba(brush, 148, 163, 184, 52);
            unsafe {
                ctx.DrawRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: *cr,
                        radiusX: 7.0 * dpi,
                        radiusY: 7.0 * dpi,
                    },
                    brush,
                    1.0 * dpi,
                    None,
                );
            }
        }
        draw_text(
            ctx,
            gfx,
            brush,
            cname,
            10.0 * dpi,
            is_act,
            1,
            false,
            *cr,
            (248, 250, 252, if is_act { 255 } else { 220 }),
        );
    }

    // Fila 3: Barra de acciones [+ Nueva] [Copiar] [Buscar notas...]
    let (new_r, copy_r, search_r, list_top) = notes_action_bar_rects(wobj, inner, dpi);
    set_rgba(brush, 16, 185, 129, 228);
    unsafe {
        ctx.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: new_r,
                radiusX: 7.0 * dpi,
                radiusY: 7.0 * dpi,
            },
            brush,
        );
    }
    draw_text(
        ctx,
        gfx,
        brush,
        "+ Nueva",
        10.2 * dpi,
        true,
        1,
        false,
        new_r,
        (255, 255, 255, 252),
    );

    set_rgba(brush, 255, 255, 255, 18);
    unsafe {
        ctx.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: copy_r,
                radiusX: 7.0 * dpi,
                radiusY: 7.0 * dpi,
            },
            brush,
        );
    }
    set_rgba(brush, 148, 163, 184, 58);
    unsafe {
        ctx.DrawRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: copy_r,
                radiusX: 7.0 * dpi,
                radiusY: 7.0 * dpi,
            },
            brush,
            1.0 * dpi,
            None,
        );
    }
    draw_text(
        ctx,
        gfx,
        brush,
        if copied { "¡Listo!" } else { "Copiar" },
        10.0 * dpi,
        true,
        1,
        false,
        copy_r,
        if copied {
            (52, 211, 153, 250)
        } else {
            (241, 245, 249, 235)
        },
    );

    if search_r.right - search_r.left >= 56.0 * dpi {
        let search_lit = runtime.note_search_active || !runtime.note_search_query.is_empty();
        set_rgba(
            brush,
            255,
            255,
            255,
            if runtime.note_search_active { 26 } else { 14 },
        );
        unsafe {
            ctx.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: search_r,
                    radiusX: 7.0 * dpi,
                    radiusY: 7.0 * dpi,
                },
                brush,
            );
        }
        if runtime.note_search_active {
            set_rgba(brush, 96, 165, 250, 195);
        } else {
            set_rgba(brush, 148, 163, 184, 48);
        }
        unsafe {
            ctx.DrawRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: search_r,
                    radiusX: 7.0 * dpi,
                    radiusY: 7.0 * dpi,
                },
                brush,
                1.0 * dpi,
                None,
            );
        }
        let has_q = !runtime.note_search_query.is_empty();
        let clr_w = if has_q { 20.0 * dpi } else { 0.0 };
        let disp_q = if runtime.note_search_active {
            if runtime.note_search_query.is_empty() {
                "Escribe para filtrar...|".to_string()
            } else {
                format!("{}|", runtime.note_search_query)
            }
        } else if has_q {
            runtime.note_search_query.clone()
        } else {
            "Buscar notas...".to_string()
        };
        draw_text(
            ctx,
            gfx,
            brush,
            &disp_q,
            9.5 * dpi,
            false,
            0,
            false,
            D2D_RECT_F {
                left: search_r.left + 8.0 * dpi,
                top: search_r.top,
                right: (search_r.right - 6.0 * dpi - clr_w).max(search_r.left + 20.0 * dpi),
                bottom: search_r.bottom,
            },
            if search_lit {
                (248, 250, 252, 245)
            } else {
                (148, 163, 184, 175)
            },
        );
        if has_q {
            let clr_r = D2D_RECT_F {
                left: search_r.right - clr_w,
                top: search_r.top,
                right: search_r.right - 2.0 * dpi,
                bottom: search_r.bottom,
            };
            draw_text(
                ctx,
                gfx,
                brush,
                "×",
                11.0 * dpi,
                true,
                1,
                false,
                clr_r,
                (148, 163, 184, 220),
            );
        }
    }

    let notes = wobj
        .and_then(|o| o.get("notes"))
        .and_then(|v| v.as_array())
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let filtered = notes_filtered_indices(wobj, &runtime.note_search_query);
    let footer_h = 20.0 * dpi;
    let body_bottom = (inner.bottom - footer_h - 4.0 * dpi).max(list_top + 60.0 * dpi);

    if filtered.is_empty() {
        let empty_txt = if !runtime.note_search_query.trim().is_empty() {
            "Sin coincidencias en Notas."
        } else {
            "Pulsa '+ Nueva' para crear una nota."
        };
        draw_text(
            ctx,
            gfx,
            brush,
            empty_txt,
            11.0 * dpi,
            false,
            1,
            false,
            D2D_RECT_F {
                left: inner.left,
                top: list_top,
                right: inner.right,
                bottom: body_bottom,
            },
            (148, 163, 184, 185),
        );
    } else {
        let avail_w = (inner.right - inner.left).max(80.0);
        let avail_h = (body_bottom - list_top).max(80.0);
        let (is_grid, cols, card_w, card_h) =
            notes_card_layout(view, filtered.len(), avail_w, avail_h, dpi);
        let gap = 8.0 * dpi;

        for (pos, &n_idx) in filtered
            .iter()
            .take(if is_grid { 6 } else { 4 })
            .enumerate()
        {
            let col = pos % cols;
            let row = pos / cols;
            let x1 = inner.left + (col as f32) * (card_w + gap);
            let y1 = list_top + (row as f32) * (card_h + gap);
            let y2 = (y1 + card_h).min(body_bottom);
            if y2 - y1 < 36.0 * dpi {
                break;
            }
            let Some(n) = notes.get(n_idx) else {
                continue;
            };
            let nid = n.get("id").and_then(|v| v.as_str()).unwrap_or("");
            let title = n
                .get("title")
                .and_then(|v| v.as_str())
                .unwrap_or("Nueva nota");
            let content = n.get("content").and_then(|v| v.as_str()).unwrap_or("");
            let col_hex = n
                .get("color")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(def_color);
            let pinned = n.get("pinned").and_then(|v| v.as_bool()).unwrap_or(false);
            let (nr, ng, nb) = parse_hex_rgb(col_hex);
            let is_editing = runtime.note_edit_id.as_deref() == Some(nid) && !nid.is_empty();
            let is_selected = is_editing || (!sel_id.is_empty() && sel_id == nid) || pos == 0;

            let card_r = D2D_RECT_F {
                left: x1,
                top: y1,
                right: x1 + card_w,
                bottom: y2,
            };
            // Fondo azul/color oscuro suave estilo sticky-note de notes_widget.py
            set_rgba(brush, nr, ng, nb, card_alpha);
            unsafe {
                ctx.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: card_r,
                        radiusX: 10.0 * dpi,
                        radiusY: 10.0 * dpi,
                    },
                    brush,
                );
            }
            if is_selected {
                set_rgba(brush, 226, 232, 240, if is_editing { 245 } else { 195 });
                unsafe {
                    ctx.DrawRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: card_r,
                            radiusX: 10.0 * dpi,
                            radiusY: 10.0 * dpi,
                        },
                        brush,
                        1.4 * dpi,
                        None,
                    );
                }
            }

            // Puntos grip ⋮⋮ arriba izquierda + título + píldora menú/eliminar arriba derecha
            set_rgba(brush, 203, 213, 225, 165);
            for gx in 0..2 {
                for gy in 0..3 {
                    unsafe {
                        ctx.FillEllipse(
                            &D2D1_ELLIPSE {
                                point: Vector2 {
                                    x: x1 + 10.0 * dpi + (gx as f32) * 3.8 * dpi,
                                    y: y1 + 10.0 * dpi + (gy as f32) * 3.8 * dpi,
                                },
                                radiusX: 1.1 * dpi,
                                radiusY: 1.1 * dpi,
                            },
                            brush,
                        );
                    }
                }
            }

            let btn_s = 20.0 * dpi;
            let del_r = D2D_RECT_F {
                left: x1 + card_w - btn_s - 6.0 * dpi,
                top: y1 + 6.0 * dpi,
                right: x1 + card_w - 6.0 * dpi,
                bottom: y1 + 6.0 * dpi + btn_s,
            };
            set_rgba(brush, 255, 255, 255, 26);
            unsafe {
                ctx.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: del_r,
                        radiusX: 6.0 * dpi,
                        radiusY: 6.0 * dpi,
                    },
                    brush,
                );
            }
            draw_text(
                ctx,
                gfx,
                brush,
                "×",
                11.5 * dpi,
                true,
                1,
                false,
                del_r,
                (226, 232, 240, 225),
            );

            let title_disp = if pinned {
                format!("★ {title}")
            } else {
                title.to_string()
            };
            draw_text(
                ctx,
                gfx,
                brush,
                &title_disp,
                11.5 * dpi * font_scale.min(1.2),
                true,
                0,
                false,
                D2D_RECT_F {
                    left: x1 + 22.0 * dpi,
                    top: y1 + 6.0 * dpi,
                    right: del_r.left - 6.0 * dpi,
                    bottom: y1 + 26.0 * dpi,
                },
                if pinned {
                    (250, 204, 21, 250)
                } else {
                    (248, 250, 252, 250)
                },
            );

            let disp_body = if is_editing {
                format!("{}|", runtime.note_edit_buf)
            } else {
                content.to_string()
            };
            if !disp_body.is_empty() {
                draw_text(
                    ctx,
                    gfx,
                    brush,
                    &disp_body,
                    def_fs * dpi * font_scale.min(1.25),
                    false,
                    0,
                    true,
                    D2D_RECT_F {
                        left: x1 + 10.0 * dpi,
                        top: y1 + 30.0 * dpi,
                        right: x1 + card_w - 10.0 * dpi,
                        bottom: y2 - 12.0 * dpi,
                    },
                    (226, 232, 240, 235),
                );
            }

            // Indicador inferior centrado tipo handle (como notes_widget.py)
            let h_w = 24.0 * dpi;
            let h_cx = x1 + card_w * 0.5;
            set_rgba(brush, 226, 232, 240, 175);
            unsafe {
                ctx.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: h_cx - h_w * 0.5,
                            top: y2 - 6.0 * dpi,
                            right: h_cx + h_w * 0.5,
                            bottom: y2 - 3.5 * dpi,
                        },
                        radiusX: 1.5 * dpi,
                        radiusY: 1.5 * dpi,
                    },
                    brush,
                );
            }
        }
    }

    // Pie sutil: "1 nota · Clic para escribir" / "N notas · Clic para escribir"
    let footer_str = if runtime.note_edit_id.is_some() {
        "Editando · Pulsa Esc para guardar".to_string()
    } else if filtered.len() == 1 {
        "1 nota · Clic para escribir".to_string()
    } else {
        format!("{} notas · Clic para escribir", filtered.len())
    };
    draw_text(
        ctx,
        gfx,
        brush,
        &footer_str,
        9.4 * dpi,
        false,
        0,
        false,
        D2D_RECT_F {
            left: inner.left,
            top: inner.bottom - footer_h,
            right: inner.right,
            bottom: inner.bottom,
        },
        (148, 163, 184, 195),
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_quick_access_widget(
    ctx: &ID2D1DeviceContext,
    gfx: &GfxContext,
    brush: &ID2D1SolidColorBrush,
    wobj: Option<&Value>,
    runtime: &mut SharedWidgetRuntime,
    inner: D2D_RECT_F,
    dpi: f32,
    log: &mut dyn FnMut(&str),
) {
    draw_text(
        ctx,
        gfx,
        brush,
        "ACCESO RÁPIDO",
        10.0 * dpi,
        true,
        0,
        false,
        D2D_RECT_F {
            left: inner.left,
            top: inner.top,
            right: inner.right - 22.0 * dpi,
            bottom: inner.top + 18.0 * dpi,
        },
        (148, 163, 184, 220),
    );
    let items = wobj
        .and_then(|o| o.get("items"))
        .and_then(|v| v.as_array())
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let cols = 4usize;
    let cw = (inner.right - inner.left) / (cols as f32);
    let icon_sz = 32.0 * dpi;
    let row_h = 58.0 * dpi;
    for (i, it) in items.iter().take(12).enumerate() {
        let col = i % cols;
        let row = i / cols;
        let x1 = inner.left + (col as f32) * cw;
        let y1 = inner.top + 22.0 * dpi + (row as f32) * row_h;
        let name = it.get("name").and_then(|v| v.as_str()).unwrap_or("App");
        let target = it.get("target").and_then(|v| v.as_str()).unwrap_or("");
        let args = it.get("args").and_then(|v| v.as_str()).unwrap_or("");
        let icon_p = it.get("icon_path").and_then(|v| v.as_str()).unwrap_or("");
        let icon_r = D2D_RECT_F {
            left: x1 + (cw - icon_sz) * 0.5,
            top: y1 + 2.0 * dpi,
            right: x1 + (cw + icon_sz) * 0.5,
            bottom: y1 + 2.0 * dpi + icon_sz,
        };
        if let Some(bmp) =
            runtime.get_or_load_icon(gfx, target, args, icon_p, (64.0 * dpi) as u32, log)
        {
            unsafe {
                ctx.DrawBitmap(
                    &bmp,
                    Some(&icon_r),
                    1.0,
                    D2D1_INTERPOLATION_MODE_MULTI_SAMPLE_LINEAR,
                    None,
                    None,
                );
            }
        } else {
            set_rgba(brush, 59, 130, 246, 175);
            unsafe {
                ctx.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: icon_r,
                        radiusX: 8.0 * dpi,
                        radiusY: 8.0 * dpi,
                    },
                    brush,
                );
            }
        }
        draw_text(
            ctx,
            gfx,
            brush,
            name,
            9.5 * dpi,
            false,
            1,
            false,
            D2D_RECT_F {
                left: x1 + 2.0 * dpi,
                top: icon_r.bottom + 2.0 * dpi,
                right: x1 + cw - 2.0 * dpi,
                bottom: y1 + row_h - 2.0 * dpi,
            },
            (226, 232, 240, 235),
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_pwa_widget(
    ctx: &ID2D1DeviceContext,
    gfx: &GfxContext,
    brush: &ID2D1SolidColorBrush,
    wobj: Option<&Value>,
    runtime: &mut SharedWidgetRuntime,
    inner: D2D_RECT_F,
    dpi: f32,
    log: &mut dyn FnMut(&str),
) {
    draw_text(
        ctx,
        gfx,
        brush,
        "WEB APPS (PWA)",
        10.0 * dpi,
        true,
        0,
        false,
        D2D_RECT_F {
            left: inner.left,
            top: inner.top,
            right: inner.right - 22.0 * dpi,
            bottom: inner.top + 18.0 * dpi,
        },
        (148, 163, 184, 220),
    );
    let apps = wobj
        .and_then(|o| o.get("apps"))
        .and_then(|v| v.as_array())
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let cols = 3usize;
    let cw = (inner.right - inner.left) / (cols as f32);
    let row_h = 54.0 * dpi;
    let palette = [
        (16, 185, 129),
        (59, 130, 246),
        (168, 85, 247),
        (245, 158, 11),
    ];
    for (i, app) in apps.iter().take(9).enumerate() {
        let col = i % cols;
        let row = i / cols;
        let x1 = inner.left + (col as f32) * cw;
        let y1 = inner.top + 22.0 * dpi + (row as f32) * row_h;
        let name = app.get("name").and_then(|v| v.as_str()).unwrap_or("Web");
        let target = app
            .get("target")
            .or_else(|| app.get("url"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let icon_p = app.get("icon_path").and_then(|v| v.as_str()).unwrap_or("");
        let tile = D2D_RECT_F {
            left: x1 + 4.0 * dpi,
            top: y1 + 2.0 * dpi,
            right: x1 + cw - 4.0 * dpi,
            bottom: y1 + row_h - 6.0 * dpi,
        };
        let is_local_target =
            !target.is_empty() && !target.to_ascii_lowercase().starts_with("http");
        let bmp = if !icon_p.trim().is_empty() || is_local_target {
            runtime.get_or_load_icon(gfx, target, "", icon_p, (48.0 * dpi) as u32, log)
        } else {
            None
        };
        if let Some(b) = bmp {
            set_rgba(brush, 255, 255, 255, 18);
            unsafe {
                ctx.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: tile,
                        radiusX: 10.0 * dpi,
                        radiusY: 10.0 * dpi,
                    },
                    brush,
                );
            }
            let isz = 22.0 * dpi;
            let icx = (tile.left + tile.right) * 0.5;
            let ir = D2D_RECT_F {
                left: icx - isz * 0.5,
                top: tile.top + 4.0 * dpi,
                right: icx + isz * 0.5,
                bottom: tile.top + 4.0 * dpi + isz,
            };
            unsafe {
                ctx.DrawBitmap(
                    &b,
                    Some(&ir),
                    1.0,
                    D2D1_INTERPOLATION_MODE_MULTI_SAMPLE_LINEAR,
                    None,
                    None,
                );
            }
            draw_text(
                ctx,
                gfx,
                brush,
                name,
                9.0 * dpi,
                true,
                1,
                false,
                D2D_RECT_F {
                    left: tile.left + 2.0 * dpi,
                    top: ir.bottom + 1.0 * dpi,
                    right: tile.right - 2.0 * dpi,
                    bottom: tile.bottom - 1.0 * dpi,
                },
                (241, 245, 249, 240),
            );
        } else {
            let c = palette[i % palette.len()];
            set_rgba(brush, c.0, c.1, c.2, 165);
            unsafe {
                ctx.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: tile,
                        radiusX: 10.0 * dpi,
                        radiusY: 10.0 * dpi,
                    },
                    brush,
                );
            }
            draw_text(
                ctx,
                gfx,
                brush,
                name,
                10.5 * dpi,
                true,
                1,
                false,
                tile,
                (255, 255, 255, 248),
            );
        }
    }
}

const MINIDOCK_ACTIONS: [(&str, &str); 5] = [
    ("show_desktop", "Escritorio"),
    ("lock_pc", "Bloquear"),
    ("taskmgr", "Rendimiento"),
    ("recycle_bin", "Papelera"),
    ("snipping_tool", "Recortes"),
];

fn minidock_button_rects(
    inner: D2D_RECT_F,
    dpi: f32,
    item_spacing: f32,
) -> Vec<(usize, &'static str, &'static str, D2D_RECT_F)> {
    let n = MINIDOCK_ACTIONS.len();
    let sp = item_spacing.clamp(0.55, 2.50);
    let avail_w = (inner.right - inner.left).max(120.0 * dpi);
    let desired_gap = 6.0 * dpi * sp;
    let max_btn =
        ((avail_w - desired_gap * ((n - 1) as f32)) / (n as f32)).clamp(24.0 * dpi, 46.0 * dpi);
    let slot = ((avail_w - 8.0 * dpi) / (n as f32)).clamp(28.0 * dpi, 52.0 * dpi);
    let btn_sz = max_btn.min((slot - 4.0 * dpi).clamp(24.0 * dpi, 46.0 * dpi));
    let gap = desired_gap
        .min((avail_w - (n as f32) * btn_sz) / ((n - 1).max(1) as f32))
        .clamp(2.0 * dpi, 22.0 * dpi);
    let total = (n as f32) * btn_sz + ((n - 1) as f32) * gap;
    let ox = inner.left + (avail_w - total) * 0.5;
    let cy = (inner.top + inner.bottom) * 0.5;
    MINIDOCK_ACTIONS
        .iter()
        .enumerate()
        .map(|(i, (act, lbl))| {
            let bx1 = ox + (i as f32) * (btn_sz + gap);
            let r = D2D_RECT_F {
                left: bx1,
                top: cy - btn_sz * 0.5,
                right: bx1 + btn_sz,
                bottom: cy + btn_sz * 0.5,
            };
            (i, *act, *lbl, r)
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn draw_minidock_widget(
    ctx: &ID2D1DeviceContext,
    gfx: &GfxContext,
    brush: &ID2D1SolidColorBrush,
    stroke: &ID2D1StrokeStyle,
    runtime: &SharedWidgetRuntime,
    inner: D2D_RECT_F,
    dpi: f32,
    item_spacing: f32,
) {
    for (i, act_id, lbl, r) in minidock_button_rects(inner, dpi, item_spacing) {
        let hovered = runtime.minidock_hover_idx == Some(i);
        if hovered {
            set_rgba(brush, 59, 130, 246, 92);
            unsafe {
                ctx.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: r,
                        radiusX: 10.0 * dpi,
                        radiusY: 10.0 * dpi,
                    },
                    brush,
                );
            }
            set_rgba(brush, 96, 165, 250, 210);
            unsafe {
                ctx.DrawRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: r,
                        radiusX: 10.0 * dpi,
                        radiusY: 10.0 * dpi,
                    },
                    brush,
                    1.2 * dpi,
                    None,
                );
            }
        }
        let bw = r.right - r.left;
        let bh = r.bottom - r.top;
        let isz = (bw.min(bh) * if hovered { 0.82 } else { 0.72 }).max(18.0);
        let cx = (r.left + r.right) * 0.5;
        let cy = (r.top + r.bottom) * 0.5 - if hovered { 2.0 * dpi } else { 0.0 };
        let icon_r = D2D_RECT_F {
            left: cx - isz * 0.5,
            top: cy - isz * 0.5,
            right: cx + isz * 0.5,
            bottom: cy + isz * 0.5,
        };
        crate::icons::draw_action_vector_icon(ctx, brush, stroke, icon_r, act_id);
        if hovered {
            draw_text(
                ctx,
                gfx,
                brush,
                lbl,
                8.2 * dpi,
                true,
                1,
                false,
                D2D_RECT_F {
                    left: r.left - 8.0 * dpi,
                    top: r.bottom - 9.0 * dpi,
                    right: r.right + 8.0 * dpi,
                    bottom: (r.bottom + 4.0 * dpi).min(inner.bottom + 6.0 * dpi),
                },
                (248, 250, 252, 245),
            );
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum WidgetClickOutcome {
    None,
    Repaint,
    FocusTyping,
    ReloadConfig,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum WidgetMoveOutcome {
    None,
    Repaint,
}

fn pt_in(x: f32, y: f32, r: D2D_RECT_F) -> bool {
    x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
}

fn todo_scale_params(cfg: &Config) -> (f32, f32) {
    let font_scale = cfg
        .raw_data()
        .pointer("/widgets/todo_list/font_scale")
        .and_then(|v| v.as_f64())
        .unwrap_or(1.0)
        .clamp(0.60, 1.85) as f32;
    let item_spacing = cfg
        .raw_data()
        .pointer("/widgets/todo_list/item_spacing")
        .and_then(|v| v.as_f64())
        .unwrap_or(1.0)
        .clamp(0.55, 2.5) as f32;
    (font_scale, item_spacing)
}

fn todo_rows_and_scroll(
    cfg: &Config,
    inner: D2D_RECT_F,
    dpi: f32,
    scroll: usize,
) -> (Vec<TodoRowLayout>, Option<TodoScrollRects>, usize) {
    let (font_scale, item_spacing) = todo_scale_params(cfg);
    let (rows, _, total_count, needs_scroll) = todo_compute_rows_with_scroll(
        cfg,
        inner,
        dpi,
        font_scale,
        item_spacing,
        scroll,
        true,
        false,
    );
    let (rows, total_count, needs_scroll) = if needs_scroll {
        let (rows2, _, tc2, ns2) = todo_compute_rows_with_scroll(
            cfg,
            inner,
            dpi,
            font_scale,
            item_spacing,
            scroll,
            true,
            true,
        );
        (rows2, tc2, ns2)
    } else {
        (rows, total_count, needs_scroll)
    };
    let scroll_rects = if needs_scroll {
        todo_scroll_track_rects(cfg, inner, dpi, total_count, rows.len(), scroll)
    } else {
        None
    };
    (rows, scroll_rects, total_count)
}

fn todo_custom_tags(cfg: &Config) -> Vec<(String, String, String, String)> {
    cfg.raw_data()
        .pointer("/widgets/todo_list/custom_tags")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|t| {
                    let key = t
                        .get("id")
                        .or_else(|| t.get("key"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    let lbl = t
                        .get("label")
                        .or_else(|| t.get("name"))
                        .and_then(|v| v.as_str())
                        .unwrap_or(&key)
                        .trim()
                        .to_string();
                    let col = t
                        .get("color")
                        .and_then(|v| v.as_str())
                        .unwrap_or("#3b82f6")
                        .trim()
                        .to_string();
                    let tcol = t
                        .get("text_color")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    if key.is_empty() && lbl.is_empty() {
                        None
                    } else {
                        Some((
                            if key.is_empty() { lbl.clone() } else { key },
                            lbl,
                            col,
                            tcol,
                        ))
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

fn todo_apply_task_tag(
    config_path: &Path,
    tid: &str,
    tag_id: &str,
    tag_lbl: &str,
    tag_col: &str,
    tag_text_col: Option<&str>,
) -> bool {
    Config::mutate_file(config_path, |root| {
        let todo = &mut root["widgets"]["todo_list"];
        todo_store::ensure_todo_structure(todo);
        if let Some(nbs) = todo.get_mut("notebooks").and_then(|v| v.as_array_mut()) {
            for nb in nbs.iter_mut() {
                if let Some(arr) = nb.get_mut("tasks").and_then(|v| v.as_array_mut()) {
                    for t in arr.iter_mut() {
                        if t.get("id").and_then(|v| v.as_str()) == Some(tid) {
                            t["tag"] = json!(tag_id);
                            t["tag_label"] = json!(tag_lbl);
                            t["tag_color"] = json!(tag_col);
                            if let Some(tc) = tag_text_col.filter(|s| !s.is_empty()) {
                                t["tag_text_color"] = json!(tc);
                            } else if let Some(obj) = t.as_object_mut() {
                                obj.remove("tag_text_color");
                            }
                        }
                    }
                }
            }
        }
        todo_store::ensure_todo_structure(todo);
        Ok(())
    })
    .is_ok()
}

fn todo_move_task_to_notebook(config_path: &Path, tid: &str, target_nb_id: &str) -> bool {
    Config::mutate_file(config_path, |root| {
        let todo = &mut root["widgets"]["todo_list"];
        todo_store::ensure_todo_structure(todo);
        let mut extracted: Option<Value> = None;
        if let Some(nbs) = todo.get_mut("notebooks").and_then(|v| v.as_array_mut()) {
            for nb in nbs.iter_mut() {
                if let Some(arr) = nb.get_mut("tasks").and_then(|v| v.as_array_mut()) {
                    if let Some(pos) = arr
                        .iter()
                        .position(|t| t.get("id").and_then(|v| v.as_str()) == Some(tid))
                    {
                        extracted = Some(arr.remove(pos));
                        break;
                    }
                }
            }
            if let Some(task_val) = extracted {
                for nb in nbs.iter_mut() {
                    if nb.get("id").and_then(|v| v.as_str()) == Some(target_nb_id) {
                        if let Some(arr) = nb.get_mut("tasks").and_then(|v| v.as_array_mut()) {
                            arr.insert(0, task_val);
                        } else {
                            nb["tasks"] = json!([task_val]);
                        }
                        break;
                    }
                }
            }
        }
        todo_store::ensure_todo_structure(todo);
        Ok(())
    })
    .is_ok()
}

fn reorder_visible_slot<T, F: Fn(&T) -> &str>(
    arr: &mut Vec<T>,
    get_id: F,
    src_id: &str,
    visible_ids: &[String],
    target_slot: usize,
) -> bool {
    let Some(src_pos) = arr.iter().position(|x| get_id(x) == src_id) else {
        return false;
    };
    let anchor: Option<(String, bool)> = if target_slot < visible_ids.len() {
        Some((visible_ids[target_slot].clone(), false))
    } else {
        visible_ids.last().map(|last| (last.clone(), true))
    };
    let Some((anchor_id, insert_after)) = anchor else {
        return false;
    };
    if anchor_id == src_id && !insert_after {
        return false;
    }
    let item = arr.remove(src_pos);
    let insert_at = if let Some(apos) = arr.iter().position(|x| get_id(x) == anchor_id) {
        if insert_after {
            apos + 1
        } else {
            apos
        }
    } else {
        arr.len()
    };
    let clamped = insert_at.min(arr.len());
    arr.insert(clamped, item);
    clamped != src_pos
}

fn todo_reorder_task_slot(
    config_path: &Path,
    src_tid: &str,
    visible_ids: &[String],
    target_slot: usize,
) -> bool {
    let mut changed = false;
    let ok = Config::mutate_file(config_path, |root| {
        let todo = &mut root["widgets"]["todo_list"];
        todo_store::ensure_todo_structure(todo);
        let act_id = todo
            .get("active_notebook_id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if let Some(nbs) = todo.get_mut("notebooks").and_then(|v| v.as_array_mut()) {
            for nb in nbs.iter_mut() {
                let nid = nb.get("id").and_then(|v| v.as_str()).unwrap_or("");
                if !act_id.is_empty() && nid != act_id {
                    continue;
                }
                if let Some(arr) = nb.get_mut("tasks").and_then(|v| v.as_array_mut()) {
                    changed = reorder_visible_slot(
                        arr,
                        |t| t.get("id").and_then(|v| v.as_str()).unwrap_or(""),
                        src_tid,
                        visible_ids,
                        target_slot,
                    );
                }
            }
        }
        todo_store::ensure_todo_structure(todo);
        Ok(())
    })
    .is_ok();
    ok && changed
}

fn todo_swap_active_notebook(config_path: &Path, dir: isize) -> bool {
    let mut changed = false;
    let ok = Config::mutate_file(config_path, |root| {
        let todo = &mut root["widgets"]["todo_list"];
        todo_store::ensure_todo_structure(todo);
        let act_id = todo
            .get("active_notebook_id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if let Some(nbs) = todo.get_mut("notebooks").and_then(|v| v.as_array_mut()) {
            if let Some(pos) = nbs
                .iter()
                .position(|n| n.get("id").and_then(|v| v.as_str()) == Some(act_id.as_str()))
            {
                let next = (pos as isize) + dir;
                if next >= 0 && (next as usize) < nbs.len() {
                    nbs.swap(pos, next as usize);
                    changed = true;
                }
            }
        }
        todo_store::ensure_todo_structure(todo);
        Ok(())
    })
    .is_ok();
    ok && changed
}

const WIDGET_STYLE_PRESETS: [(&str, &str); 9] = [
    ("cristal", "Cristal Oscuro"),
    ("neon", "Neón Ciberpunk"),
    ("minimal", "Minimalista"),
    ("oled", "Negro OLED"),
    ("acrilico", "Acrílico Azul"),
    ("editorial", "Editorial Dorado"),
    ("grafito", "Grafito"),
    ("aurora", "Aurora"),
    ("liquid_glass", "Liquid Glass"),
];

const CMD_W_MINIMIZE: usize = 9001;
const CMD_W_LOCK: usize = 9002;
const CMD_W_PIN: usize = 9003;
const CMD_W_LAYER_FRONT: usize = 9004;
const CMD_W_LAYER_BACK: usize = 9005;
const CMD_W_AUTO_COLLAPSE: usize = 9006;
const CMD_W_ANCHOR_TL: usize = 9010;
const CMD_W_ANCHOR_TC: usize = 9011;
const CMD_W_ANCHOR_TR: usize = 9012;
const CMD_W_ANCHOR_BL: usize = 9013;
const CMD_W_ANCHOR_BR: usize = 9014;
const CMD_W_RESET_POS: usize = 9015;
const CMD_W_STYLE_BASE: usize = 9020; // 9020..9029
const CMD_W_BG_COLOR: usize = 9030;
const CMD_W_BG_CLEAR: usize = 9031;
const CMD_W_SIZE_80: usize = 9040;
const CMD_W_SIZE_100: usize = 9041;
const CMD_W_SIZE_130: usize = 9042;
const CMD_W_SIZE_160: usize = 9043;
const CMD_W_OP_35: usize = 9050;
const CMD_W_OP_65: usize = 9051;
const CMD_W_OP_88: usize = 9052;
const CMD_W_OP_100: usize = 9053;
const CMD_W_INHERIT_PANEL: usize = 9060;
const CMD_W_PANEL_APPEARANCE: usize = 9061;
const CMD_W_REMOVE_FROM_PANEL: usize = 9062;
const CMD_W_SETTINGS_WIDGET: usize = 9063;
const CMD_W_SETTINGS_GENERAL: usize = 9064;
const CMD_W_HIDE: usize = 9065;
const CMD_W_SW_NEW_ALARM: usize = 9101;
const CMD_W_SW_COUNTDOWN: usize = 9102;

fn append_common_widget_menu_entries(
    entries: &mut Vec<MenuEntry>,
    cfg: &Config,
    id: &str,
    panel_side: Option<&str>,
) {
    let wobj = cfg.raw_data().get("widgets").and_then(|w| w.get(id));
    let get_b = |k: &str, def: bool| -> bool {
        wobj.and_then(|o| o.get(k))
            .and_then(|v| v.as_bool())
            .unwrap_or(def)
    };
    let get_s = |k: &str, def: &str| -> String {
        wobj.and_then(|o| o.get(k))
            .and_then(|v| v.as_str())
            .unwrap_or(def)
            .to_string()
    };
    let get_f = |k: &str, def: f64| -> f64 {
        wobj.and_then(|o| o.get(k))
            .and_then(|v| v.as_f64())
            .unwrap_or(def)
    };
    let pa = if panel_side.is_some() {
        wobj.and_then(|o| o.get("panel_appearance"))
            .and_then(|v| v.as_object())
    } else {
        None
    };

    if panel_side.is_some() {
        entries.push(MenuEntry::header("Solo este widget"));
        entries.push(
            MenuEntry::action(CMD_W_SETTINGS_WIDGET, "Configurar este widget...")
                .with_icon("settings"),
        );
    } else {
        let is_min = get_b("minimized", false);
        entries.push(
            MenuEntry::checked(
                CMD_W_MINIMIZE,
                if is_min {
                    "Expandir widget"
                } else {
                    "Minimizar widget"
                },
                is_min,
            )
            .with_icon("minimize"),
        );
        let cur_anc = get_s("anchor_preset", "");
        let pos_items = vec![
            MenuEntry::checked(
                CMD_W_LOCK,
                "Bloquear posición fija",
                get_b("lock_position", false),
            ),
            MenuEntry::checked(
                CMD_W_PIN,
                "Fijar al fondo del escritorio",
                get_b("pinned_to_desktop", true),
            ),
            MenuEntry::action(CMD_W_LAYER_FRONT, "Traer al frente de los iconos"),
            MenuEntry::action(CMD_W_LAYER_BACK, "Enviar detrás de los iconos"),
            MenuEntry::checked(
                CMD_W_AUTO_COLLAPSE,
                "Auto-desplegar al pasar el mouse",
                get_b("auto_collapse", false),
            ),
            MenuEntry::separator(),
            MenuEntry::header("Posición Rápida"),
            MenuEntry::checked(CMD_W_ANCHOR_TL, "Superior Izquierda", cur_anc == "top_left"),
            MenuEntry::checked(CMD_W_ANCHOR_TC, "Superior Centro", cur_anc == "top_center"),
            MenuEntry::checked(CMD_W_ANCHOR_TR, "Superior Derecha", cur_anc == "top_right"),
            MenuEntry::checked(
                CMD_W_ANCHOR_BL,
                "Inferior Izquierda",
                cur_anc == "bottom_left",
            ),
            MenuEntry::checked(
                CMD_W_ANCHOR_BR,
                "Inferior Derecha",
                cur_anc == "bottom_right",
            ),
            MenuEntry::separator(),
            MenuEntry::action(CMD_W_RESET_POS, "Restablecer posición inicial"),
        ];
        entries
            .push(MenuEntry::submenu("Posición y Comportamiento", pos_items).with_icon("position"));
    }

    let cur_ws = if panel_side.is_some() {
        pa.and_then(|m| m.get("widget_style"))
            .and_then(|v| v.as_str())
            .unwrap_or("cristal")
            .to_string()
    } else {
        get_s("widget_style", "cristal")
    };
    let mut sty_items: Vec<MenuEntry> = WIDGET_STYLE_PRESETS
        .iter()
        .enumerate()
        .map(|(i, (key, lbl))| MenuEntry::checked(CMD_W_STYLE_BASE + i, *lbl, cur_ws == *key))
        .collect();
    sty_items.push(MenuEntry::separator());
    sty_items.push(MenuEntry::action(
        CMD_W_BG_COLOR,
        "Elegir color de fondo...",
    ));
    let has_custom_bg = if panel_side.is_some() {
        pa.is_some_and(|m| m.contains_key("bg_color") || m.contains_key("bg_image"))
    } else {
        !get_s("bg_color", "").is_empty() || !get_s("bg_image", "").is_empty()
    };
    if has_custom_bg {
        sty_items.push(MenuEntry::danger(
            CMD_W_BG_CLEAR,
            "Restaurar fondo original",
        ));
    }
    entries.push(MenuEntry::submenu("Estilo y Fondo", sty_items).with_icon("style"));

    let cur_op = if panel_side.is_some() {
        pa.and_then(|m| m.get("opacity"))
            .and_then(|v| v.as_f64())
            .unwrap_or(0.88)
    } else {
        get_f("opacity", 0.88)
    };
    let mut sz_items = Vec::new();
    if panel_side.is_none() {
        let cur_scale = get_f("size_scale", 1.0);
        sz_items.push(MenuEntry::checked(
            CMD_W_SIZE_80,
            "Pequeño (80%)",
            (cur_scale - 0.8).abs() < 0.08,
        ));
        sz_items.push(MenuEntry::checked(
            CMD_W_SIZE_100,
            "Mediano (100%)",
            (cur_scale - 1.0).abs() < 0.08,
        ));
        sz_items.push(MenuEntry::checked(
            CMD_W_SIZE_130,
            "Grande (130%)",
            (cur_scale - 1.3).abs() < 0.08,
        ));
        sz_items.push(MenuEntry::checked(
            CMD_W_SIZE_160,
            "Extra Grande (160%)",
            (cur_scale - 1.6).abs() < 0.08,
        ));
        sz_items.push(MenuEntry::separator());
    }
    sz_items.push(MenuEntry::checked(
        CMD_W_OP_35,
        "Muy Transparente (35%)",
        (cur_op - 0.35).abs() < 0.12,
    ));
    sz_items.push(MenuEntry::checked(
        CMD_W_OP_65,
        "Cristal Suave (65%)",
        (cur_op - 0.65).abs() < 0.12,
    ));
    sz_items.push(MenuEntry::checked(
        CMD_W_OP_88,
        "Estándar (88%)",
        (cur_op - 0.88).abs() < 0.08,
    ));
    sz_items.push(MenuEntry::checked(
        CMD_W_OP_100,
        "Sólido (100%)",
        cur_op >= 0.96,
    ));
    entries.push(
        MenuEntry::submenu(
            if panel_side.is_some() {
                "Opacidad de la tarjeta"
            } else {
                "Tamaño y Transparencia"
            },
            sz_items,
        )
        .with_icon("size"),
    );

    if panel_side.is_some() {
        let inheriting = pa.is_none_or(|m| m.is_empty());
        entries.push(
            MenuEntry::checked(CMD_W_INHERIT_PANEL, "Usar apariencia global", inheriting)
                .with_icon("refresh"),
        );
        entries.push(MenuEntry::separator());
        entries.push(
            MenuEntry::action(CMD_W_PANEL_APPEARANCE, "Apariencia del panel...").with_icon("panel"),
        );
        entries.push(
            MenuEntry::action(CMD_W_REMOVE_FROM_PANEL, "Sacar del Panel Lateral")
                .with_icon("unpin"),
        );
        entries.push(MenuEntry::danger(CMD_W_HIDE, "Ocultar este widget").with_icon("close"));
    } else {
        entries.push(MenuEntry::separator());
        entries.push(
            MenuEntry::action(CMD_W_SETTINGS_GENERAL, "Configuración General...")
                .with_icon("settings"),
        );
        entries.push(MenuEntry::danger(CMD_W_HIDE, "Ocultar este widget").with_icon("close"));
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_common_widget_menu_action(
    picked: usize,
    gfx: &GfxContext,
    owner_hwnd: HWND,
    cfg: &Config,
    config_path: &Path,
    id: &str,
    panel_side: Option<&str>,
    screen_pt: POINT,
    dock_hwnd: HWND,
) -> Option<WidgetClickOutcome> {
    let wobj = cfg.raw_data().get("widgets").and_then(|w| w.get(id));
    let get_b = |k: &str, def: bool| -> bool {
        wobj.and_then(|o| o.get(k))
            .and_then(|v| v.as_bool())
            .unwrap_or(def)
    };
    let set_appearance = |field: &str, val: Value| -> bool {
        Config::mutate_file(config_path, |root| {
            if panel_side.is_some() {
                if !root["widgets"][id]["panel_appearance"].is_object() {
                    root["widgets"][id]["panel_appearance"] = json!({});
                }
                root["widgets"][id]["panel_appearance"][field] = val;
            } else {
                root["widgets"][id][field] = val;
            }
            Ok(())
        })
        .is_ok()
    };

    match picked {
        CMD_W_MINIMIZE => {
            let next = !get_b("minimized", false);
            if Config::mutate_file(config_path, |root| {
                root["widgets"][id]["minimized"] = json!(next);
                Ok(())
            })
            .is_ok()
            {
                post_reload(dock_hwnd);
                return Some(WidgetClickOutcome::ReloadConfig);
            }
        }
        CMD_W_LOCK => {
            let next = !get_b("lock_position", false);
            if Config::mutate_file(config_path, |root| {
                root["widgets"][id]["lock_position"] = json!(next);
                Ok(())
            })
            .is_ok()
            {
                post_reload(dock_hwnd);
                return Some(WidgetClickOutcome::ReloadConfig);
            }
        }
        CMD_W_PIN => {
            let next = !get_b("pinned_to_desktop", true);
            if Config::mutate_file(config_path, |root| {
                root["widgets"][id]["pinned_to_desktop"] = json!(next);
                Ok(())
            })
            .is_ok()
            {
                post_reload(dock_hwnd);
                return Some(WidgetClickOutcome::ReloadConfig);
            }
        }
        CMD_W_LAYER_FRONT | CMD_W_LAYER_BACK => {
            let layer = if picked == CMD_W_LAYER_FRONT {
                "front"
            } else {
                "back"
            };
            if Config::mutate_file(config_path, |root| {
                root["widgets"][id]["desktop_icon_layer"] = json!(layer);
                root["widgets"][id]["pinned_to_desktop"] = json!(true);
                Ok(())
            })
            .is_ok()
            {
                post_reload(dock_hwnd);
                return Some(WidgetClickOutcome::ReloadConfig);
            }
        }
        CMD_W_AUTO_COLLAPSE => {
            let next = !get_b("auto_collapse", false);
            if Config::mutate_file(config_path, |root| {
                root["widgets"][id]["auto_collapse"] = json!(next);
                Ok(())
            })
            .is_ok()
            {
                post_reload(dock_hwnd);
                return Some(WidgetClickOutcome::ReloadConfig);
            }
        }
        CMD_W_ANCHOR_TL | CMD_W_ANCHOR_TC | CMD_W_ANCHOR_TR | CMD_W_ANCHOR_BL | CMD_W_ANCHOR_BR => {
            let (nat_w, nat_h) = widget_natural_size(cfg, id, None);
            let hmon = unsafe { MonitorFromPoint(screen_pt, MONITOR_DEFAULTTONEAREST) };
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let _ = unsafe { GetMonitorInfoW(hmon, &mut mi) };
            let work = mi.rcWork;
            let m = (20.0 * system_dpi_scale()).round() as i32;
            let ww = nat_w.round() as i32;
            let wh = nat_h.round() as i32;
            let (anc, nx, ny) = match picked {
                CMD_W_ANCHOR_TL => ("top_left", work.left + m, work.top + m),
                CMD_W_ANCHOR_TC => (
                    "top_center",
                    work.left + ((work.right - work.left - ww) / 2).max(0),
                    work.top + m,
                ),
                CMD_W_ANCHOR_TR => (
                    "top_right",
                    (work.right - ww - m).max(work.left),
                    work.top + m,
                ),
                CMD_W_ANCHOR_BL => (
                    "bottom_left",
                    work.left + m,
                    (work.bottom - wh - m).max(work.top),
                ),
                _ => (
                    "bottom_right",
                    (work.right - ww - m).max(work.left),
                    (work.bottom - wh - m).max(work.top),
                ),
            };
            if Config::mutate_file(config_path, |root| {
                root["widgets"][id]["x"] = json!(nx);
                root["widgets"][id]["y"] = json!(ny);
                root["widgets"][id]["anchor_preset"] = json!(anc);
                Ok(())
            })
            .is_ok()
            {
                post_reload(dock_hwnd);
                return Some(WidgetClickOutcome::ReloadConfig);
            }
        }
        CMD_W_RESET_POS => {
            if Config::mutate_file(config_path, |root| {
                root["widgets"][id]["x"] = json!(80);
                root["widgets"][id]["y"] = json!(80);
                if let Some(obj) = root
                    .pointer_mut(&format!("/widgets/{id}"))
                    .and_then(|v| v.as_object_mut())
                {
                    obj.remove("custom_w");
                    obj.remove("custom_h");
                    obj.remove("anchor_preset");
                    obj.insert("minimized".to_string(), json!(false));
                }
                Ok(())
            })
            .is_ok()
            {
                post_reload(dock_hwnd);
                return Some(WidgetClickOutcome::ReloadConfig);
            }
        }
        c if (CMD_W_STYLE_BASE..CMD_W_STYLE_BASE + WIDGET_STYLE_PRESETS.len()).contains(&c) => {
            let (style_key, _) = WIDGET_STYLE_PRESETS[c - CMD_W_STYLE_BASE];
            if set_appearance("widget_style", json!(style_key)) {
                post_reload(dock_hwnd);
                return Some(WidgetClickOutcome::ReloadConfig);
            }
        }
        CMD_W_BG_COLOR => {
            let cur_hex = wobj
                .and_then(|o| o.get("bg_color"))
                .and_then(|v| v.as_str())
                .unwrap_or("#111827");
            let theme = MenuTheme::from_config(cfg);
            if let Some(entered) = prompt_text_modal(
                gfx,
                owner_hwnd,
                "Color de fondo",
                "Escribe un color hexadecimal (#RRGGBB):",
                cur_hex,
                theme,
            ) {
                let hex = entered.trim().to_string();
                if hex.starts_with('#') && hex.len() == 7 && set_appearance("bg_color", json!(hex))
                {
                    post_reload(dock_hwnd);
                    return Some(WidgetClickOutcome::ReloadConfig);
                }
            }
        }
        CMD_W_BG_CLEAR => {
            if Config::mutate_file(config_path, |root| {
                let ptr = if panel_side.is_some() {
                    format!("/widgets/{id}/panel_appearance")
                } else {
                    format!("/widgets/{id}")
                };
                if let Some(obj) = root.pointer_mut(&ptr).and_then(|v| v.as_object_mut()) {
                    obj.remove("bg_color");
                    obj.remove("bg_image");
                }
                Ok(())
            })
            .is_ok()
            {
                post_reload(dock_hwnd);
                return Some(WidgetClickOutcome::ReloadConfig);
            }
        }
        CMD_W_SIZE_80 | CMD_W_SIZE_100 | CMD_W_SIZE_130 | CMD_W_SIZE_160 => {
            let s = match picked {
                CMD_W_SIZE_80 => 0.8,
                CMD_W_SIZE_100 => 1.0,
                CMD_W_SIZE_130 => 1.3,
                _ => 1.6,
            };
            if Config::mutate_file(config_path, |root| {
                root["widgets"][id]["size_scale"] = json!(s);
                if let Some(obj) = root
                    .pointer_mut(&format!("/widgets/{id}"))
                    .and_then(|v| v.as_object_mut())
                {
                    obj.remove("custom_w");
                    obj.remove("custom_h");
                }
                Ok(())
            })
            .is_ok()
            {
                post_reload(dock_hwnd);
                return Some(WidgetClickOutcome::ReloadConfig);
            }
        }
        CMD_W_OP_35 | CMD_W_OP_65 | CMD_W_OP_88 | CMD_W_OP_100 => {
            let op = match picked {
                CMD_W_OP_35 => 0.35,
                CMD_W_OP_65 => 0.65,
                CMD_W_OP_88 => 0.88,
                _ => 1.0,
            };
            if set_appearance("opacity", json!(op)) {
                post_reload(dock_hwnd);
                return Some(WidgetClickOutcome::ReloadConfig);
            }
        }
        CMD_W_INHERIT_PANEL => {
            if Config::mutate_file(config_path, |root| {
                root["widgets"][id]["panel_appearance"] = json!({});
                Ok(())
            })
            .is_ok()
            {
                post_reload(dock_hwnd);
                return Some(WidgetClickOutcome::ReloadConfig);
            }
        }
        CMD_W_PANEL_APPEARANCE => {
            if let Some(side) = panel_side {
                let sec = format!("side-panel-{side}");
                let _ = settings_server::open_settings_ui(
                    config_path,
                    dock_hwnd.0 as usize,
                    None,
                    None,
                    Some(&sec),
                );
            }
        }
        CMD_W_REMOVE_FROM_PANEL => {
            if let Some(side) = panel_side {
                if Config::mutate_file(config_path, |root| {
                    if let Some(sp) = root
                        .pointer_mut(&format!("/side_panels/{side}"))
                        .and_then(|v| v.as_object_mut())
                    {
                        if let Some(arr) = sp.get_mut("widgets").and_then(|v| v.as_array_mut()) {
                            arr.retain(|x| x.as_str() != Some(id));
                        }
                        if let Some(tabs) = sp.get_mut("tabs").and_then(|v| v.as_array_mut()) {
                            for t in tabs {
                                if let Some(arr) =
                                    t.get_mut("widgets").and_then(|v| v.as_array_mut())
                                {
                                    arr.retain(|x| x.as_str() != Some(id));
                                }
                            }
                        }
                    }
                    Ok(())
                })
                .is_ok()
                {
                    post_reload(dock_hwnd);
                    return Some(WidgetClickOutcome::ReloadConfig);
                }
            }
        }
        CMD_W_SETTINGS_WIDGET => {
            let _ = settings_server::open_settings_ui(
                config_path,
                dock_hwnd.0 as usize,
                None,
                None,
                Some(id),
            );
        }
        CMD_W_SETTINGS_GENERAL => {
            let _ = settings_server::open_settings_ui(
                config_path,
                dock_hwnd.0 as usize,
                None,
                None,
                None,
            );
        }
        CMD_W_HIDE => {
            if Config::mutate_file(config_path, |root| {
                root["widgets"][id]["enabled"] = json!(false);
                Ok(())
            })
            .is_ok()
            {
                post_reload(dock_hwnd);
                return Some(WidgetClickOutcome::ReloadConfig);
            }
        }
        _ => return None,
    }
    Some(WidgetClickOutcome::None)
}

#[allow(clippy::too_many_arguments)]
fn open_widget_common_menu(
    gfx: &GfxContext,
    owner_hwnd: HWND,
    cfg: &Config,
    config_path: &Path,
    id: &str,
    panel_side: Option<&str>,
    screen_pt: POINT,
    runtime: &mut SharedWidgetRuntime,
    dock_hwnd: HWND,
) -> WidgetClickOutcome {
    let mut entries = Vec::new();
    if id == "stopwatch" {
        entries.push(MenuEntry::action(CMD_W_SW_NEW_ALARM, "Nueva alarma...").with_icon("alarm"));
        entries.push(MenuEntry::action(CMD_W_SW_COUNTDOWN, "Temporizador...").with_icon("timer"));
        entries.push(MenuEntry::separator());
    }
    append_common_widget_menu_entries(&mut entries, cfg, id, panel_side);
    let theme = MenuTheme::from_config(cfg);
    if let Some(picked) = show_dock_menu(gfx, owner_hwnd, screen_pt, &entries, theme) {
        if picked == CMD_W_SW_NEW_ALARM {
            let key = runtime.alerts.new_alarm_key();
            let defaults = runtime.alerts.options(&key);
            return apply_alert_editor_result(
                time_alerts::open_time_alert_editor(
                    gfx, owner_hwnd, cfg, &key, None, &defaults, None,
                ),
                &key,
                runtime,
                config_path,
                dock_hwnd,
            );
        }
        if picked == CMD_W_SW_COUNTDOWN {
            let existing = runtime.alerts.items.get("countdown").cloned();
            let defaults = runtime.alerts.options("countdown");
            let dl = runtime.alerts.deadline;
            return apply_alert_editor_result(
                time_alerts::open_time_alert_editor(
                    gfx,
                    owner_hwnd,
                    cfg,
                    "countdown",
                    existing.as_ref(),
                    &defaults,
                    dl,
                ),
                "countdown",
                runtime,
                config_path,
                dock_hwnd,
            );
        }
        if let Some(out) = handle_common_widget_menu_action(
            picked,
            gfx,
            owner_hwnd,
            cfg,
            config_path,
            id,
            panel_side,
            screen_pt,
            dock_hwnd,
        ) {
            return out;
        }
    }
    WidgetClickOutcome::None
}

fn apply_alert_editor_result(
    act: AlertEditorAction,
    kind: &str,
    runtime: &mut SharedWidgetRuntime,
    config_path: &Path,
    dock_hwnd: HWND,
) -> WidgetClickOutcome {
    match act {
        AlertEditorAction::None => WidgetClickOutcome::None,
        AlertEditorAction::Save {
            seconds,
            options,
            enabled,
        } => {
            if is_alarm_key(kind) {
                runtime
                    .alerts
                    .save_alarm(kind, seconds, options, enabled, config_path, dock_hwnd);
                runtime.sw_view = StopwatchView::Alarm;
            } else {
                let active_same = runtime.alerts.items.get("countdown").is_some_and(|it| {
                    (it.at.is_some() || it.remaining.is_some()) && it.seconds == seconds
                });
                if active_same {
                    runtime
                        .alerts
                        .update_countdown_options(options, config_path, dock_hwnd);
                } else {
                    runtime
                        .alerts
                        .start("countdown", seconds, options, config_path, dock_hwnd);
                }
                runtime.sw_view = StopwatchView::Countdown;
            }
            WidgetClickOutcome::ReloadConfig
        }
        AlertEditorAction::Delete => {
            if is_alarm_key(kind) {
                runtime.alerts.remove_alarm(kind, config_path, dock_hwnd);
            }
            WidgetClickOutcome::ReloadConfig
        }
        AlertEditorAction::Dismiss(min) => {
            runtime.alerts.dismiss(kind, min, config_path, dock_hwnd);
            WidgetClickOutcome::ReloadConfig
        }
        AlertEditorAction::PauseResume => {
            runtime.alerts.pause_resume(config_path, dock_hwnd);
            WidgetClickOutcome::ReloadConfig
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn notes_open_card_menu(
    gfx: &GfxContext,
    owner_hwnd: HWND,
    cfg: &Config,
    config_path: &Path,
    note: &Value,
    note_idx: usize,
    screen_pt: POINT,
    runtime: &mut SharedWidgetRuntime,
    dock_hwnd: HWND,
) -> WidgetClickOutcome {
    let wobj = cfg.raw_data().get("widgets").and_then(|w| w.get("notes"));
    let nid = note
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let title = note.get("title").and_then(|v| v.as_str()).unwrap_or("Nota");
    let content = note.get("content").and_then(|v| v.as_str()).unwrap_or("");
    let pinned = note
        .get("pinned")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let cur_col = note.get("color").and_then(|v| v.as_str()).unwrap_or("");
    let cur_cat = note
        .get("category")
        .and_then(|v| v.as_str())
        .unwrap_or("General");
    let cats = notes_categories_list(wobj);

    let mut entries = vec![
        MenuEntry::header(title),
        MenuEntry::action(1, "Editar nota"),
        MenuEntry::action(2, "Copiar contenido"),
        MenuEntry::checked(3, "Fijar nota arriba", pinned),
        MenuEntry::separator(),
        MenuEntry::header("Color de tarjeta"),
    ];
    for (pi, (cname, chex)) in NB_PALETTE.iter().enumerate() {
        let chk = !cur_col.is_empty() && cur_col.eq_ignore_ascii_case(chex);
        entries.push(MenuEntry::checked_swatch(20 + pi, *cname, chk, Some(*chex)));
    }
    entries.push(MenuEntry::separator());
    entries.push(MenuEntry::header("Categoría"));
    for (ci, cat) in cats.iter().enumerate() {
        if ci < 15 {
            entries.push(MenuEntry::checked(
                50 + ci,
                cat,
                cur_cat.eq_ignore_ascii_case(cat),
            ));
        }
    }
    entries.push(MenuEntry::separator());
    entries.push(MenuEntry::danger(99, "Eliminar nota"));

    let picked = show_dock_menu(
        gfx,
        owner_hwnd,
        screen_pt,
        &entries,
        MenuTheme::from_config(cfg),
    );
    match picked {
        Some(1) if !nid.is_empty() => {
            runtime.note_search_active = false;
            runtime.note_edit_id = Some(nid);
            runtime.note_edit_buf = content.to_string();
            return WidgetClickOutcome::FocusTyping;
        }
        Some(2) => {
            let txt = if content.is_empty() { title } else { content };
            if !txt.is_empty() && copy_text_to_clipboard(txt) {
                runtime.note_copied_until = Some(Instant::now() + Duration::from_millis(1200));
                return WidgetClickOutcome::Repaint;
            }
        }
        Some(3) => {
            if Config::mutate_file(config_path, |root| {
                if let Some(arr) = root
                    .pointer_mut("/widgets/notes/notes")
                    .and_then(|v| v.as_array_mut())
                {
                    if let Some(item) = arr.get_mut(note_idx) {
                        item["pinned"] = json!(!pinned);
                    }
                }
                Ok(())
            })
            .is_ok()
            {
                post_reload(dock_hwnd);
                return WidgetClickOutcome::ReloadConfig;
            }
        }
        Some(code) if (20..20 + NB_PALETTE.len()).contains(&code) => {
            let (_, chex) = NB_PALETTE[code - 20];
            if Config::mutate_file(config_path, |root| {
                if let Some(arr) = root
                    .pointer_mut("/widgets/notes/notes")
                    .and_then(|v| v.as_array_mut())
                {
                    if let Some(item) = arr.get_mut(note_idx) {
                        item["color"] = json!(chex);
                    }
                }
                Ok(())
            })
            .is_ok()
            {
                post_reload(dock_hwnd);
                return WidgetClickOutcome::ReloadConfig;
            }
        }
        Some(code) if (50..65).contains(&code) => {
            if let Some(cat) = cats.get(code - 50) {
                let next_cat = cat.clone();
                if Config::mutate_file(config_path, |root| {
                    if let Some(arr) = root
                        .pointer_mut("/widgets/notes/notes")
                        .and_then(|v| v.as_array_mut())
                    {
                        if let Some(item) = arr.get_mut(note_idx) {
                            item["category"] = json!(next_cat);
                        }
                    }
                    Ok(())
                })
                .is_ok()
                {
                    post_reload(dock_hwnd);
                    return WidgetClickOutcome::ReloadConfig;
                }
            }
        }
        Some(99) => {
            if runtime.note_edit_id.as_deref() == Some(nid.as_str()) {
                runtime.note_edit_id = None;
                runtime.note_edit_buf.clear();
            }
            if Config::mutate_file(config_path, |root| {
                if let Some(arr) = root
                    .pointer_mut("/widgets/notes/notes")
                    .and_then(|v| v.as_array_mut())
                {
                    if note_idx < arr.len() {
                        arr.remove(note_idx);
                    }
                }
                Ok(())
            })
            .is_ok()
            {
                post_reload(dock_hwnd);
                return WidgetClickOutcome::ReloadConfig;
            }
        }
        _ => {}
    }
    WidgetClickOutcome::None
}

#[allow(clippy::too_many_arguments)]
fn notes_open_organizer_menu(
    gfx: &GfxContext,
    owner_hwnd: HWND,
    cfg: &Config,
    config_path: &Path,
    screen_pt: POINT,
    runtime: &mut SharedWidgetRuntime,
    dock_hwnd: HWND,
) -> WidgetClickOutcome {
    let wobj = cfg.raw_data().get("widgets").and_then(|w| w.get("notes"));
    let view = wobj
        .and_then(|o| o.get("view"))
        .and_then(|v| v.as_str())
        .unwrap_or("grid");
    let act_cat = wobj
        .and_then(|o| o.get("active_category"))
        .and_then(|v| v.as_str())
        .unwrap_or("Todas");
    let cats = notes_categories_list(wobj);

    let mut entries = vec![
        MenuEntry::header("Organizador de Notas"),
        MenuEntry::action(1, "+ Crear nueva nota"),
        MenuEntry::checked(2, "Vista en cuadrícula", !view.eq_ignore_ascii_case("list")),
        MenuEntry::checked(3, "Vista en lista", view.eq_ignore_ascii_case("list")),
    ];
    if !runtime.note_search_query.is_empty() {
        entries.push(MenuEntry::action(4, "Limpiar filtro de búsqueda"));
    }
    entries.push(MenuEntry::separator());
    entries.push(MenuEntry::header("Filtrar por categoría"));
    entries.push(MenuEntry::checked(
        10,
        "Todas",
        act_cat.is_empty() || act_cat.eq_ignore_ascii_case("todas"),
    ));
    for (ci, c) in cats.iter().enumerate() {
        if ci < 15 {
            entries.push(MenuEntry::checked(
                11 + ci,
                c,
                act_cat.eq_ignore_ascii_case(c),
            ));
        }
    }

    let picked = show_dock_menu(
        gfx,
        owner_hwnd,
        screen_pt,
        &entries,
        MenuTheme::from_config(cfg),
    );
    match picked {
        Some(1) => {
            let ts = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(1);
            let new_id = format!("note_{ts}");
            let def_col = wobj
                .and_then(|o| o.get("default_color"))
                .and_then(|v| v.as_str())
                .unwrap_or("#1e3a5f")
                .to_string();
            let cat_val = if act_cat.eq_ignore_ascii_case("todas") || act_cat.is_empty() {
                "General".to_string()
            } else {
                act_cat.to_string()
            };
            if Config::mutate_file(config_path, |root| {
                let entry = json!({
                    "id": new_id,
                    "title": "Nueva nota",
                    "content": "",
                    "color": def_col,
                    "category": cat_val
                });
                if let Some(arr) = root
                    .pointer_mut("/widgets/notes/notes")
                    .and_then(|v| v.as_array_mut())
                {
                    arr.insert(0, entry);
                } else {
                    root["widgets"]["notes"]["notes"] = json!([entry]);
                }
                root["widgets"]["notes"]["selected_id"] = json!(new_id);
                Ok(())
            })
            .is_ok()
            {
                runtime.note_search_active = false;
                runtime.note_edit_id = Some(new_id);
                runtime.note_edit_buf.clear();
                post_reload(dock_hwnd);
                return WidgetClickOutcome::FocusTyping;
            }
        }
        Some(2) | Some(3) => {
            let next_view = if picked == Some(3) { "list" } else { "grid" };
            if Config::mutate_file(config_path, |root| {
                root["widgets"]["notes"]["view"] = json!(next_view);
                Ok(())
            })
            .is_ok()
            {
                post_reload(dock_hwnd);
                return WidgetClickOutcome::ReloadConfig;
            }
        }
        Some(4) => {
            runtime.note_search_query.clear();
            runtime.note_search_active = false;
            return WidgetClickOutcome::Repaint;
        }
        Some(10) => {
            if Config::mutate_file(config_path, |root| {
                root["widgets"]["notes"]["active_category"] = json!("Todas");
                Ok(())
            })
            .is_ok()
            {
                post_reload(dock_hwnd);
                return WidgetClickOutcome::ReloadConfig;
            }
        }
        Some(code) if (11..26).contains(&code) => {
            if let Some(cat) = cats.get(code - 11) {
                let next_cat = cat.clone();
                if Config::mutate_file(config_path, |root| {
                    root["widgets"]["notes"]["active_category"] = json!(next_cat);
                    Ok(())
                })
                .is_ok()
                {
                    post_reload(dock_hwnd);
                    return WidgetClickOutcome::ReloadConfig;
                }
            }
        }
        _ => {}
    }
    WidgetClickOutcome::None
}

fn todo_save_custom_tag(
    config_path: &Path,
    label: &str,
    color_hex: &str,
    apply_to_tid: Option<&str>,
) -> bool {
    let clean = label.trim();
    if clean.is_empty() {
        return false;
    }
    let id_slug: String = clean
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == '_' || *c == '-')
        .collect::<String>()
        .to_ascii_lowercase();
    let tag_id = if id_slug.is_empty() {
        "custom".to_string()
    } else {
        id_slug
    };
    Config::mutate_file(config_path, |root| {
        let todo = &mut root["widgets"]["todo_list"];
        todo_store::ensure_todo_structure(todo);
        let tags = todo.as_object_mut().and_then(|o| {
            o.entry("custom_tags")
                .or_insert_with(|| json!([]))
                .as_array_mut()
        });
        if let Some(arr) = tags {
            if let Some(ex) = arr.iter_mut().find(|t| {
                t.get("label")
                    .or_else(|| t.get("name"))
                    .and_then(|v| v.as_str())
                    .map(|s| s.eq_ignore_ascii_case(clean))
                    .unwrap_or(false)
            }) {
                ex["color"] = json!(color_hex);
            } else {
                arr.push(json!({
                    "id": tag_id,
                    "label": clean,
                    "color": color_hex,
                }));
            }
        }
        if let Some(tid) = apply_to_tid.filter(|s| !s.is_empty()) {
            if let Some(nbs) = todo.get_mut("notebooks").and_then(|v| v.as_array_mut()) {
                for nb in nbs.iter_mut() {
                    if let Some(arr) = nb.get_mut("tasks").and_then(|v| v.as_array_mut()) {
                        for t in arr.iter_mut() {
                            if t.get("id").and_then(|v| v.as_str()) == Some(tid) {
                                t["tag"] = json!(tag_id);
                                t["tag_label"] = json!(clean);
                                t["tag_color"] = json!(color_hex);
                                if let Some(obj) = t.as_object_mut() {
                                    obj.remove("tag_text_color");
                                }
                            }
                        }
                    }
                }
            }
        }
        todo_store::ensure_todo_structure(todo);
        Ok(())
    })
    .is_ok()
}

fn todo_delete_custom_tag(config_path: &Path, label: &str) -> bool {
    let mut changed = false;
    let ok = Config::mutate_file(config_path, |root| {
        let todo = &mut root["widgets"]["todo_list"];
        if let Some(arr) = todo.get_mut("custom_tags").and_then(|v| v.as_array_mut()) {
            let before = arr.len();
            arr.retain(|t| {
                t.get("label")
                    .or_else(|| t.get("name"))
                    .and_then(|v| v.as_str())
                    .map(|s| !s.eq_ignore_ascii_case(label))
                    .unwrap_or(true)
            });
            changed = arr.len() != before;
        }
        Ok(())
    })
    .is_ok();
    ok && changed
}

#[allow(clippy::too_many_arguments)]
fn todo_open_task_menu(
    gfx: &GfxContext,
    owner_hwnd: HWND,
    cfg: &Config,
    config_path: &Path,
    tid: &str,
    ttext: &str,
    cur_tag_label: &str,
    cur_tag_color: &str,
    screen_pt: POINT,
    runtime: &mut SharedWidgetRuntime,
    dock_hwnd: HWND,
    include_row_actions: bool,
) -> WidgetClickOutcome {
    let custom_tags = todo_custom_tags(cfg);
    let nbs = todo_notebooks_list(cfg);
    let active_nb = cfg
        .raw_data()
        .pointer("/widgets/todo_list/active_notebook_id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    let mut entries = Vec::new();
    if include_row_actions {
        entries.push(MenuEntry::header("Tarea"));
        entries.push(MenuEntry::action(1, "Editar texto"));
        entries.push(MenuEntry::action(2, "Mover arriba"));
        entries.push(MenuEntry::action(3, "Mover abajo"));
        entries.push(MenuEntry::separator());
    }
    entries.push(MenuEntry::header("Etiqueta / Prioridad"));
    for (i, (key, lbl, col_hex, _)) in PRIORITY_TAGS.iter().enumerate() {
        let checked = if key.is_empty() {
            cur_tag_label.is_empty() && cur_tag_color.is_empty()
        } else {
            cur_tag_label.eq_ignore_ascii_case(lbl)
        };
        if key.is_empty() {
            entries.push(MenuEntry::checked(10 + i, *lbl, checked));
        } else {
            entries.push(MenuEntry::checked_swatch(
                10 + i,
                *lbl,
                checked,
                Some(*col_hex),
            ));
        }
    }
    for (ci, (_, lbl, col_hex, _)) in custom_tags.iter().enumerate() {
        if ci < 20 {
            let checked = cur_tag_label.eq_ignore_ascii_case(lbl);
            entries.push(MenuEntry::checked_swatch(
                40 + ci,
                lbl,
                checked,
                Some(col_hex.as_str()),
            ));
        }
    }
    entries.push(MenuEntry::action(39, "+ Nueva etiqueta personalizada..."));
    entries.push(MenuEntry::separator());
    entries.push(MenuEntry::header("Color rápido"));
    for (pi, (cname, chex)) in NB_PALETTE.iter().enumerate() {
        let checked = !cur_tag_color.is_empty() && cur_tag_color.eq_ignore_ascii_case(chex);
        entries.push(MenuEntry::checked_swatch(
            70 + pi,
            *cname,
            checked,
            Some(*chex),
        ));
    }
    let other_nbs: Vec<&TodoNotebookTab> = nbs.iter().filter(|n| n.id != active_nb).collect();
    if !other_nbs.is_empty() {
        entries.push(MenuEntry::separator());
        entries.push(MenuEntry::header("Mover a cuaderno"));
        for (ni, nb) in other_nbs.iter().enumerate() {
            if ni < 15 {
                let hex = format!(
                    "#{:02x}{:02x}{:02x}",
                    nb.color_rgb.0, nb.color_rgb.1, nb.color_rgb.2
                );
                entries.push(MenuEntry::checked_swatch(
                    100 + ni,
                    todo_notebook_label(nb),
                    false,
                    Some(hex.as_str()),
                ));
            }
        }
    }
    if include_row_actions {
        entries.push(MenuEntry::separator());
        entries.push(MenuEntry::danger(20, "Eliminar tarea"));
    }

    let picked = show_dock_menu(
        gfx,
        owner_hwnd,
        screen_pt,
        &entries,
        MenuTheme::from_config(cfg),
    );
    match picked {
        Some(1) if include_row_actions => {
            runtime.todo_input_active = false;
            runtime.todo_rename_nb_id = None;
            runtime.todo_edit_task_id = Some(tid.to_string());
            runtime.todo_edit_buf = ttext.to_string();
            return WidgetClickOutcome::FocusTyping;
        }
        Some(2) | Some(3) if include_row_actions => {
            let move_up = picked == Some(2);
            if Config::mutate_file(config_path, |root| {
                let todo = &mut root["widgets"]["todo_list"];
                todo_store::ensure_todo_structure(todo);
                let act_id = todo
                    .get("active_notebook_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                if let Some(nbs_arr) = todo.get_mut("notebooks").and_then(|v| v.as_array_mut()) {
                    for nb in nbs_arr.iter_mut() {
                        let nid = nb.get("id").and_then(|v| v.as_str()).unwrap_or("");
                        if !act_id.is_empty() && nid != act_id {
                            continue;
                        }
                        if let Some(arr) = nb.get_mut("tasks").and_then(|v| v.as_array_mut()) {
                            if let Some(pos) = arr
                                .iter()
                                .position(|t| t.get("id").and_then(|v| v.as_str()) == Some(tid))
                            {
                                if move_up && pos > 0 {
                                    arr.swap(pos, pos - 1);
                                } else if !move_up && pos + 1 < arr.len() {
                                    arr.swap(pos, pos + 1);
                                }
                            }
                        }
                    }
                }
                todo_store::ensure_todo_structure(todo);
                Ok(())
            })
            .is_ok()
            {
                post_reload(dock_hwnd);
                return WidgetClickOutcome::ReloadConfig;
            }
        }
        Some(code) if (10..10 + PRIORITY_TAGS.len()).contains(&code) => {
            let (tag_key, _, _, _) = PRIORITY_TAGS[code - 10];
            let (tag_id, tag_lbl, tag_col) = if tag_key.is_empty() {
                (String::new(), String::new(), String::new())
            } else {
                todo_store::resolve_tag(tag_key)
            };
            if todo_apply_task_tag(config_path, tid, &tag_id, &tag_lbl, &tag_col, None) {
                post_reload(dock_hwnd);
                return WidgetClickOutcome::ReloadConfig;
            }
        }
        Some(39) => {
            runtime.todo_input_active = false;
            runtime.todo_edit_task_id = None;
            runtime.todo_rename_nb_id = None;
            runtime.todo_create_tag_target_tid = Some(tid.to_string());
            runtime.todo_create_tag_buf.clear();
            return WidgetClickOutcome::FocusTyping;
        }
        Some(code) if (40..60).contains(&code) => {
            if let Some((k, l, c, tc)) = custom_tags.get(code - 40) {
                if todo_apply_task_tag(config_path, tid, k, l, c, Some(tc.as_str())) {
                    post_reload(dock_hwnd);
                    return WidgetClickOutcome::ReloadConfig;
                }
            }
        }
        Some(code) if (70..70 + NB_PALETTE.len()).contains(&code) => {
            let (_, chex) = NB_PALETTE[code - 70];
            let next_lbl = if cur_tag_label.is_empty() {
                "Normal"
            } else {
                cur_tag_label
            };
            if todo_apply_task_tag(config_path, tid, "normal", next_lbl, chex, None) {
                post_reload(dock_hwnd);
                return WidgetClickOutcome::ReloadConfig;
            }
        }
        Some(code) if (100..115).contains(&code) => {
            if let Some(nb) = other_nbs.get(code - 100) {
                if todo_move_task_to_notebook(config_path, tid, &nb.id) {
                    post_reload(dock_hwnd);
                    return WidgetClickOutcome::ReloadConfig;
                }
            }
        }
        Some(20) if include_row_actions => {
            let nb_arg = if active_nb.is_empty() {
                None
            } else {
                Some(active_nb.as_str())
            };
            if todo_store::delete_task(config_path, tid, nb_arg).is_ok() {
                post_reload(dock_hwnd);
                return WidgetClickOutcome::ReloadConfig;
            }
        }
        _ => {}
    }
    WidgetClickOutcome::None
}

#[allow(clippy::too_many_arguments)]
fn todo_open_notebooks_menu(
    gfx: &GfxContext,
    owner_hwnd: HWND,
    cfg: &Config,
    config_path: &Path,
    screen_pt: POINT,
    runtime: &mut SharedWidgetRuntime,
    dock_hwnd: HWND,
    panel_side: Option<&str>,
) -> WidgetClickOutcome {
    let nbs = todo_notebooks_list(cfg);
    let active_id = cfg
        .raw_data()
        .pointer("/widgets/todo_list/active_notebook_id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let active_nb = nbs
        .iter()
        .find(|n| n.id == active_id)
        .or_else(|| nbs.first())
        .cloned();
    let show_completed = cfg
        .raw_data()
        .pointer("/widgets/todo_list/show_completed")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let auto_grow = cfg
        .raw_data()
        .pointer("/widgets/todo_list/auto_grow")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);

    let mut entries = vec![
        MenuEntry::header("Cuadernos y Lista"),
        MenuEntry::action(1, "Crear nuevo cuaderno"),
    ];
    if let Some(ref cur) = active_nb {
        entries.push(MenuEntry::action(2, format!("Renombrar \"{}\"", cur.name)));
        entries.push(MenuEntry::action(3, "Mover cuaderno a la izquierda"));
        entries.push(MenuEntry::action(4, "Mover cuaderno a la derecha"));
        if nbs.len() > 1 {
            entries.push(MenuEntry::danger(5, format!("Eliminar \"{}\"", cur.name)));
        }
        entries.push(MenuEntry::separator());
        entries.push(MenuEntry::header("Color del cuaderno"));
        let cur_hex = format!(
            "#{:02x}{:02x}{:02x}",
            cur.color_rgb.0, cur.color_rgb.1, cur.color_rgb.2
        );
        for (pi, (cname, chex)) in NB_PALETTE.iter().enumerate() {
            entries.push(MenuEntry::checked_swatch(
                20 + pi,
                *cname,
                cur_hex.eq_ignore_ascii_case(chex),
                Some(*chex),
            ));
        }
    }
    entries.push(MenuEntry::separator());
    entries.push(MenuEntry::action(8, "+ Nueva etiqueta personalizada..."));
    let custom_tags = todo_custom_tags(cfg);
    if !custom_tags.is_empty() {
        entries.push(MenuEntry::header("Eliminar etiqueta personalizada"));
        for (ci, (_, lbl, _, _)) in custom_tags.iter().enumerate() {
            if ci < 15 {
                entries.push(MenuEntry::danger(140 + ci, format!("Eliminar \"{lbl}\"")));
            }
        }
    }
    entries.push(MenuEntry::separator());
    entries.push(MenuEntry::checked(
        6,
        "Mostrar tareas completadas",
        show_completed,
    ));
    entries.push(MenuEntry::checked(
        7,
        "Auto-expandir lista verticalmente",
        auto_grow,
    ));
    if panel_side.is_some() {
        entries.push(MenuEntry::separator());
        append_common_widget_menu_entries(&mut entries, cfg, "todo_list", panel_side);
    }

    let picked = show_dock_menu(
        gfx,
        owner_hwnd,
        screen_pt,
        &entries,
        MenuTheme::from_config(cfg),
    );
    if let Some(code) = picked {
        if let Some(out) = handle_common_widget_menu_action(
            code,
            gfx,
            owner_hwnd,
            cfg,
            config_path,
            "todo_list",
            panel_side,
            screen_pt,
            dock_hwnd,
        ) {
            return out;
        }
    }
    match picked {
        Some(8) => {
            runtime.todo_input_active = false;
            runtime.todo_edit_task_id = None;
            runtime.todo_rename_nb_id = None;
            runtime.todo_create_tag_target_tid = Some(String::new());
            runtime.todo_create_tag_buf.clear();
            return WidgetClickOutcome::FocusTyping;
        }
        Some(code) if (140..155).contains(&code) => {
            if let Some((_, lbl, _, _)) = custom_tags.get(code - 140) {
                if todo_delete_custom_tag(config_path, lbl) {
                    post_reload(dock_hwnd);
                    return WidgetClickOutcome::ReloadConfig;
                }
            }
        }
        Some(1) => {
            let next_num = nbs.len() + 1;
            let (_, col) = NB_PALETTE[next_num % NB_PALETTE.len()];
            let new_name = format!("Lista {next_num}");
            if todo_store::manage_notebook(config_path, "add", &new_name, None, Some(col), true)
                .is_ok()
            {
                runtime.todo_scroll = 0;
                post_reload(dock_hwnd);
                return WidgetClickOutcome::ReloadConfig;
            }
        }
        Some(2) => {
            if let Some(cur) = active_nb {
                runtime.todo_input_active = false;
                runtime.todo_edit_task_id = None;
                runtime.todo_rename_nb_id = Some(cur.id);
                runtime.todo_rename_buf = cur.name;
                return WidgetClickOutcome::FocusTyping;
            }
        }
        Some(3) => {
            if todo_swap_active_notebook(config_path, -1) {
                post_reload(dock_hwnd);
                return WidgetClickOutcome::ReloadConfig;
            }
        }
        Some(4) => {
            if todo_swap_active_notebook(config_path, 1) {
                post_reload(dock_hwnd);
                return WidgetClickOutcome::ReloadConfig;
            }
        }
        Some(5) => {
            if let Some(cur) = active_nb {
                if todo_store::manage_notebook(config_path, "delete", &cur.id, None, None, false)
                    .is_ok()
                {
                    runtime.todo_scroll = 0;
                    post_reload(dock_hwnd);
                    return WidgetClickOutcome::ReloadConfig;
                }
            }
        }
        Some(6) => {
            if Config::mutate_file(config_path, |root| {
                root["widgets"]["todo_list"]["show_completed"] = json!(!show_completed);
                Ok(())
            })
            .is_ok()
            {
                post_reload(dock_hwnd);
                return WidgetClickOutcome::ReloadConfig;
            }
        }
        Some(7) => {
            if Config::mutate_file(config_path, |root| {
                root["widgets"]["todo_list"]["auto_grow"] = json!(!auto_grow);
                Ok(())
            })
            .is_ok()
            {
                post_reload(dock_hwnd);
                return WidgetClickOutcome::ReloadConfig;
            }
        }
        Some(code) if (20..20 + NB_PALETTE.len()).contains(&code) => {
            if let Some(cur) = active_nb {
                let (_, chex) = NB_PALETTE[code - 20];
                if todo_store::manage_notebook(
                    config_path,
                    "color",
                    &cur.id,
                    None,
                    Some(chex),
                    false,
                )
                .is_ok()
                {
                    post_reload(dock_hwnd);
                    return WidgetClickOutcome::ReloadConfig;
                }
            }
        }
        _ => {}
    }
    WidgetClickOutcome::None
}

pub fn commit_all_inline_edits(
    config_path: &Path,
    runtime: &mut SharedWidgetRuntime,
    dock_hwnd: HWND,
) -> bool {
    let mut reloaded = false;
    if let Some(edit_tid) = runtime.todo_edit_task_id.take() {
        let new_text = runtime.todo_edit_buf.trim().to_string();
        runtime.todo_edit_buf.clear();
        if !new_text.is_empty()
            && Config::mutate_file(config_path, |root| {
                let todo = &mut root["widgets"]["todo_list"];
                todo_store::ensure_todo_structure(todo);
                if let Some(nbs) = todo.get_mut("notebooks").and_then(|v| v.as_array_mut()) {
                    for nb in nbs.iter_mut() {
                        if let Some(arr) = nb.get_mut("tasks").and_then(|v| v.as_array_mut()) {
                            for t in arr.iter_mut() {
                                if t.get("id").and_then(|v| v.as_str()) == Some(edit_tid.as_str()) {
                                    t["text"] = json!(new_text);
                                }
                            }
                        }
                    }
                }
                todo_store::ensure_todo_structure(todo);
                Ok(())
            })
            .is_ok()
        {
            reloaded = true;
        }
    }
    if let Some(nb_id) = runtime.todo_rename_nb_id.take() {
        let new_name = runtime.todo_rename_buf.trim().to_string();
        runtime.todo_rename_buf.clear();
        if !new_name.is_empty()
            && todo_store::manage_notebook(
                config_path,
                "rename",
                &nb_id,
                Some(&new_name),
                None,
                false,
            )
            .is_ok()
        {
            reloaded = true;
        }
    }
    if runtime.todo_input_active {
        runtime.todo_input_active = false;
        let text = runtime.todo_input.trim().to_string();
        runtime.todo_input.clear();
        if !text.is_empty() {
            let active_nb = Config::load(config_path)
                .ok()
                .and_then(|c| {
                    c.raw_data()
                        .pointer("/widgets/todo_list/active_notebook_id")
                        .and_then(|v| v.as_str())
                        .map(str::to_string)
                })
                .unwrap_or_else(|| "General".to_string());
            let tag_id = PRIORITY_TAGS[runtime.todo_tag_idx % PRIORITY_TAGS.len()]
                .0
                .to_string();
            if todo_store::add_task(
                config_path,
                &AddTaskOpts {
                    text,
                    notebook: active_nb,
                    tag: tag_id,
                    source: "widget".into(),
                    deduplicate: true,
                    ..Default::default()
                },
            )
            .map(|v| v.get("added").and_then(|b| b.as_bool()).unwrap_or(false))
            .unwrap_or(false)
            {
                reloaded = true;
            }
        }
    }
    if let Some(target_tid) = runtime.todo_create_tag_target_tid.take() {
        let lbl = runtime.todo_create_tag_buf.trim().to_string();
        runtime.todo_create_tag_buf.clear();
        let (_, chex) = NB_PALETTE[runtime.todo_create_tag_color_idx % NB_PALETTE.len()];
        if !lbl.is_empty() && todo_save_custom_tag(config_path, &lbl, chex, Some(&target_tid)) {
            reloaded = true;
        }
    }
    runtime.note_search_active = false;
    if let Some(edit_id) = runtime.note_edit_id.take() {
        let content = runtime.note_edit_buf.clone();
        runtime.note_edit_buf.clear();
        let first_line = content
            .lines()
            .next()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(36).collect::<String>());
        if Config::mutate_file(config_path, |root| {
            if let Some(arr) = root
                .pointer_mut("/widgets/notes/notes")
                .and_then(|v| v.as_array_mut())
            {
                for item in arr.iter_mut() {
                    if item.get("id").and_then(|v| v.as_str()) == Some(edit_id.as_str()) {
                        item["content"] = json!(content);
                        if let Some(ref title) = first_line {
                            let cur_t = item.get("title").and_then(|v| v.as_str()).unwrap_or("");
                            if cur_t.is_empty() || cur_t == "Nueva nota" {
                                item["title"] = json!(title);
                            }
                        }
                        break;
                    }
                }
            }
            Ok(())
        })
        .is_ok()
        {
            reloaded = true;
        }
    }
    if reloaded {
        post_reload(dock_hwnd);
    }
    reloaded
}

#[allow(clippy::too_many_arguments)]
pub fn handle_widget_click(
    gfx: &GfxContext,
    owner_hwnd: HWND,
    cfg: &Config,
    config_path: &Path,
    id: &str,
    rect: D2D_RECT_F,
    px: f32,
    py: f32,
    screen_pt: POINT,
    runtime: &mut SharedWidgetRuntime,
    dock_hwnd: HWND,
    panel_side: Option<&str>,
    log: &mut dyn FnMut(&str),
) -> WidgetClickOutcome {
    let dpi = system_dpi_scale();
    if panel_side.is_some()
        && PANEL_GEAR_WIDGETS.contains(&id)
        && pt_in(px, py, panel_gear_rect(rect, dpi))
    {
        return open_widget_common_menu(
            gfx,
            owner_hwnd,
            cfg,
            config_path,
            id,
            panel_side,
            screen_pt,
            runtime,
            dock_hwnd,
        );
    }
    let pad = 12.0 * dpi;
    let inner = D2D_RECT_F {
        left: rect.left + pad,
        top: rect.top + pad,
        right: rect.right - pad,
        bottom: rect.bottom - pad,
    };

    match id {
        "battery" => {
            let _ = shell_exec(
                "open",
                "ms-settings:powersleep",
                "",
                "Energía y batería",
                log,
            );
            return WidgetClickOutcome::None;
        }
        "stopwatch" => {
            let hit = stopwatch_hit_zones(runtime, inner, dpi)
                .into_iter()
                .rev()
                .find(|(r, _)| pt_in(px, py, *r))
                .map(|(_, z)| z);
            if let Some(zone) = hit {
                match zone {
                    StopwatchZone::Tab(v) => {
                        runtime.sw_view = v;
                        return WidgetClickOutcome::Repaint;
                    }
                    StopwatchZone::Gear => {
                        return open_widget_common_menu(
                            gfx,
                            owner_hwnd,
                            cfg,
                            config_path,
                            "stopwatch",
                            panel_side,
                            screen_pt,
                            runtime,
                            dock_hwnd,
                        );
                    }
                    StopwatchZone::Toggle => {
                        if runtime.sw_running {
                            runtime.sw_acc_ms = runtime.current_stopwatch_ms();
                            runtime.sw_running = false;
                            runtime.sw_started_at = None;
                        } else {
                            runtime.sw_started_at = Some(Instant::now());
                            runtime.sw_running = true;
                        }
                        return WidgetClickOutcome::Repaint;
                    }
                    StopwatchZone::Lap => {
                        if runtime.sw_running && runtime.sw_laps.len() < 100 {
                            let cur = runtime.current_stopwatch_ms();
                            runtime.sw_laps.push(cur);
                            runtime.sw_lap_scroll = 0;
                        }
                        return WidgetClickOutcome::Repaint;
                    }
                    StopwatchZone::Reset => {
                        runtime.sw_running = false;
                        runtime.sw_acc_ms = 0;
                        runtime.sw_started_at = None;
                        runtime.sw_laps.clear();
                        runtime.sw_lap_scroll = 0;
                        return WidgetClickOutcome::Repaint;
                    }
                    StopwatchZone::AddAlarm => {
                        let key = runtime.alerts.new_alarm_key();
                        let defaults = runtime.alerts.options(&key);
                        return apply_alert_editor_result(
                            time_alerts::open_time_alert_editor(
                                gfx, owner_hwnd, cfg, &key, None, &defaults, None,
                            ),
                            &key,
                            runtime,
                            config_path,
                            dock_hwnd,
                        );
                    }
                    StopwatchZone::PrevPage => {
                        runtime.sw_alarm_page = runtime.sw_alarm_page.saturating_sub(1);
                        return WidgetClickOutcome::Repaint;
                    }
                    StopwatchZone::NextPage => {
                        let pages = runtime
                            .alerts
                            .alarm_keys()
                            .len()
                            .div_ceil(SW_ALARMS_PER_PAGE)
                            .max(1);
                        runtime.sw_alarm_page = (runtime.sw_alarm_page + 1).min(pages - 1);
                        return WidgetClickOutcome::Repaint;
                    }
                    StopwatchZone::Edit(key) => {
                        let existing = runtime.alerts.items.get(&key).cloned();
                        let defaults = runtime.alerts.options(&key);
                        return apply_alert_editor_result(
                            time_alerts::open_time_alert_editor(
                                gfx,
                                owner_hwnd,
                                cfg,
                                &key,
                                existing.as_ref(),
                                &defaults,
                                None,
                            ),
                            &key,
                            runtime,
                            config_path,
                            dock_hwnd,
                        );
                    }
                    StopwatchZone::Switch(key) => {
                        runtime.alerts.toggle_alarm(&key, config_path, dock_hwnd);
                        return WidgetClickOutcome::ReloadConfig;
                    }
                    StopwatchZone::Delete(key) => {
                        if let Some(item) = runtime.alerts.items.get(&key).cloned() {
                            let label = format!(
                                "{} · {}",
                                if item.name.trim().is_empty() {
                                    "Alarma"
                                } else {
                                    item.name.trim()
                                },
                                hms(f64::from(item.seconds))
                            );
                            let msg_w: Vec<u16> = format!("¿Eliminar «{label}»?")
                                .encode_utf16()
                                .chain(std::iter::once(0))
                                .collect();
                            let title_w: Vec<u16> = "Eliminar alarma"
                                .encode_utf16()
                                .chain(std::iter::once(0))
                                .collect();
                            runtime.sw_confirming_alarm = true;
                            let res = unsafe {
                                windows::Win32::UI::WindowsAndMessaging::MessageBoxW(
                                    Some(owner_hwnd),
                                    PCWSTR(msg_w.as_ptr()),
                                    PCWSTR(title_w.as_ptr()),
                                    windows::Win32::UI::WindowsAndMessaging::MB_YESNO
                                        | windows::Win32::UI::WindowsAndMessaging::MB_ICONQUESTION
                                        | windows::Win32::UI::WindowsAndMessaging::MB_DEFBUTTON2,
                                )
                            };
                            runtime.sw_confirming_alarm = false;
                            if res == windows::Win32::UI::WindowsAndMessaging::IDYES {
                                runtime.alerts.remove_alarm(&key, config_path, dock_hwnd);
                                return WidgetClickOutcome::ReloadConfig;
                            }
                        }
                        return WidgetClickOutcome::Repaint;
                    }
                    StopwatchZone::Snooze(key) => {
                        if let Some(snz) = runtime.alerts.items.get(&key).map(|it| it.snooze) {
                            runtime
                                .alerts
                                .dismiss(&key, Some(snz), config_path, dock_hwnd);
                            return WidgetClickOutcome::ReloadConfig;
                        }
                    }
                    StopwatchZone::Dismiss(key) => {
                        runtime.alerts.dismiss(&key, None, config_path, dock_hwnd);
                        return WidgetClickOutcome::ReloadConfig;
                    }
                    StopwatchZone::StartCountdown => {
                        let secs = runtime
                            .alerts
                            .items
                            .get("countdown")
                            .map(|it| it.seconds)
                            .unwrap_or(300);
                        let opts = runtime.alerts.options("countdown");
                        runtime
                            .alerts
                            .start("countdown", secs, opts, config_path, dock_hwnd);
                        return WidgetClickOutcome::ReloadConfig;
                    }
                    StopwatchZone::PauseCountdown => {
                        runtime.alerts.pause_resume(config_path, dock_hwnd);
                        return WidgetClickOutcome::ReloadConfig;
                    }
                    StopwatchZone::DismissCountdown => {
                        runtime
                            .alerts
                            .dismiss("countdown", None, config_path, dock_hwnd);
                        return WidgetClickOutcome::ReloadConfig;
                    }
                    StopwatchZone::EditCountdown => {
                        let existing = runtime.alerts.items.get("countdown").cloned();
                        let defaults = runtime.alerts.options("countdown");
                        let dl = runtime.alerts.deadline;
                        return apply_alert_editor_result(
                            time_alerts::open_time_alert_editor(
                                gfx,
                                owner_hwnd,
                                cfg,
                                "countdown",
                                existing.as_ref(),
                                &defaults,
                                dl,
                            ),
                            "countdown",
                            runtime,
                            config_path,
                            dock_hwnd,
                        );
                    }
                }
            }
        }
        "todo_list" => {
            runtime.hide_todo_tooltip();
            let gear_r = todo_gear_rect(inner, dpi);
            if pt_in(px, py, gear_r) {
                if commit_all_inline_edits(config_path, runtime, dock_hwnd) {
                    return WidgetClickOutcome::ReloadConfig;
                }
                return todo_open_notebooks_menu(
                    gfx,
                    owner_hwnd,
                    cfg,
                    config_path,
                    screen_pt,
                    runtime,
                    dock_hwnd,
                    panel_side,
                );
            }

            let (clear_r, toggle_r) = todo_header_action_rects(cfg, inner, dpi);
            if clear_r.right > clear_r.left && pt_in(px, py, clear_r) {
                runtime.todo_input_active = false;
                runtime.todo_rename_nb_id = None;
                let active_nb = cfg
                    .raw_data()
                    .pointer("/widgets/todo_list/active_notebook_id")
                    .and_then(|v| v.as_str());
                if todo_store::clear_completed(config_path, active_nb).is_ok() {
                    post_reload(dock_hwnd);
                    return WidgetClickOutcome::ReloadConfig;
                }
                return WidgetClickOutcome::None;
            }
            if pt_in(px, py, toggle_r) {
                runtime.todo_input_active = false;
                runtime.todo_rename_nb_id = None;
                let cur = cfg
                    .raw_data()
                    .get("widgets")
                    .and_then(|w| w.get("todo_list"))
                    .and_then(|o| o.get("show_completed"))
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                if Config::mutate_file(config_path, |root| {
                    root["widgets"]["todo_list"]["show_completed"] = json!(!cur);
                    Ok(())
                })
                .is_ok()
                {
                    post_reload(dock_hwnd);
                    return WidgetClickOutcome::ReloadConfig;
                }
                return WidgetClickOutcome::None;
            }

            // Click en pestañas de cuadernos o botón '+'
            let (nb_pills, plus_opt, _) = todo_notebook_rects(cfg, inner, dpi);
            if runtime.todo_rename_nb_id.is_none() {
                for (nb, r) in &nb_pills {
                    if pt_in(px, py, *r) {
                        let _ = commit_all_inline_edits(config_path, runtime, dock_hwnd);
                        runtime.todo_scroll = 0;
                        let nb_id = nb.id.clone();
                        if todo_store::manage_notebook(
                            config_path,
                            "switch",
                            &nb_id,
                            None,
                            None,
                            true,
                        )
                        .is_ok()
                        {
                            post_reload(dock_hwnd);
                            return WidgetClickOutcome::ReloadConfig;
                        }
                        return WidgetClickOutcome::None;
                    }
                }
                if let Some(pr) = plus_opt {
                    if pt_in(px, py, pr) {
                        let _ = commit_all_inline_edits(config_path, runtime, dock_hwnd);
                        let next_num = nb_pills.len() + 1;
                        let (_, col) = NB_PALETTE[next_num % NB_PALETTE.len()];
                        let new_name = format!("Lista {next_num}");
                        if todo_store::manage_notebook(
                            config_path,
                            "add",
                            &new_name,
                            None,
                            Some(col),
                            true,
                        )
                        .is_ok()
                        {
                            runtime.todo_scroll = 0;
                            post_reload(dock_hwnd);
                            return WidgetClickOutcome::ReloadConfig;
                        }
                        return WidgetClickOutcome::None;
                    }
                }
            }

            if runtime.todo_create_tag_target_tid.is_some() {
                let (inp_r, tag_r) = todo_input_and_tag_rects(inner, dpi);
                if pt_in(px, py, tag_r) {
                    runtime.todo_create_tag_color_idx =
                        (runtime.todo_create_tag_color_idx + 1) % NB_PALETTE.len();
                    return WidgetClickOutcome::Repaint;
                }
                if pt_in(px, py, inp_r) {
                    return WidgetClickOutcome::FocusTyping;
                }
                if commit_all_inline_edits(config_path, runtime, dock_hwnd) {
                    return WidgetClickOutcome::ReloadConfig;
                }
            } else if runtime.todo_input_active {
                let (inp_r, tag_r) = todo_input_and_tag_rects(inner, dpi);
                if pt_in(px, py, tag_r) {
                    runtime.todo_tag_idx = (runtime.todo_tag_idx + 1) % PRIORITY_TAGS.len();
                    return WidgetClickOutcome::Repaint;
                }
                if pt_in(px, py, inp_r) {
                    return WidgetClickOutcome::FocusTyping;
                }
                if commit_all_inline_edits(config_path, runtime, dock_hwnd) {
                    return WidgetClickOutcome::ReloadConfig;
                }
            } else {
                let fab = todo_add_fab_rect(inner, dpi);
                if pt_in(px, py, fab) {
                    let _ = commit_all_inline_edits(config_path, runtime, dock_hwnd);
                    runtime.todo_input_active = true;
                    return WidgetClickOutcome::FocusTyping;
                }
            }

            let (rows, scroll_rects, total_count) =
                todo_rows_and_scroll(cfg, inner, dpi, runtime.todo_scroll);
            if let Some((track_r, up_r, down_r, _)) = scroll_rects {
                let max_scroll = total_count.saturating_sub(rows.len().max(1));
                if pt_in(px, py, up_r) {
                    runtime.todo_scroll = runtime.todo_scroll.saturating_sub(1);
                    return WidgetClickOutcome::Repaint;
                }
                if pt_in(px, py, down_r) {
                    runtime.todo_scroll = (runtime.todo_scroll + 1).min(max_scroll);
                    return WidgetClickOutcome::Repaint;
                }
                if pt_in(px, py, track_r) {
                    let frac = ((py - track_r.top) / (track_r.bottom - track_r.top).max(1.0))
                        .clamp(0.0, 1.0);
                    runtime.todo_scroll =
                        ((frac * max_scroll as f32).round() as usize).min(max_scroll);
                    return WidgetClickOutcome::Repaint;
                }
            }

            if let Some(row) = rows.iter().find(|r| py >= r.y1 && py <= r.y2) {
                if let Some(task_obj) = cfg
                    .raw_data()
                    .pointer(&format!("/widgets/todo_list/tasks/{}", row.task_idx))
                {
                    let tid = task_obj.get("id").and_then(|v| v.as_str()).unwrap_or("");
                    let cur_done = task_obj
                        .get("done")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    let active_nb = cfg
                        .raw_data()
                        .pointer("/widgets/todo_list/active_notebook_id")
                        .and_then(|v| v.as_str());
                    if !tid.is_empty() {
                        let chk_hit = D2D_RECT_F {
                            left: row.chk_rect.left - 3.0 * dpi,
                            top: row.chk_rect.top - 3.0 * dpi,
                            right: row.chk_rect.right + 3.0 * dpi,
                            bottom: row.chk_rect.bottom + 3.0 * dpi,
                        };
                        let del_hit = D2D_RECT_F {
                            left: row.del_rect.left - 2.0 * dpi,
                            top: row.del_rect.top - 2.0 * dpi,
                            right: row.del_rect.right + 2.0 * dpi,
                            bottom: row.del_rect.bottom + 2.0 * dpi,
                        };
                        if pt_in(px, py, chk_hit) {
                            let _ = commit_all_inline_edits(config_path, runtime, dock_hwnd);
                            if todo_store::set_task_done(config_path, tid, !cur_done, active_nb)
                                .is_ok()
                            {
                                post_reload(dock_hwnd);
                                return WidgetClickOutcome::ReloadConfig;
                            }
                            return WidgetClickOutcome::Repaint;
                        }
                        if pt_in(px, py, del_hit) {
                            let _ = commit_all_inline_edits(config_path, runtime, dock_hwnd);
                            if todo_store::delete_task(config_path, tid, active_nb).is_ok() {
                                post_reload(dock_hwnd);
                                return WidgetClickOutcome::ReloadConfig;
                            }
                            return WidgetClickOutcome::Repaint;
                        }
                        if let Some(tpr) = row.tag_pill_rect {
                            if pt_in(px, py, tpr) {
                                let _ = commit_all_inline_edits(config_path, runtime, dock_hwnd);
                                let ttext =
                                    task_obj.get("text").and_then(|v| v.as_str()).unwrap_or("");
                                let cur_lbl = task_obj
                                    .get("tag_label")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("");
                                let cur_col = task_obj
                                    .get("tag_color")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("");
                                return todo_open_task_menu(
                                    gfx,
                                    owner_hwnd,
                                    cfg,
                                    config_path,
                                    tid,
                                    ttext,
                                    cur_lbl,
                                    cur_col,
                                    screen_pt,
                                    runtime,
                                    dock_hwnd,
                                    false,
                                );
                            }
                        }
                        // Si ya se estaba editando ESTA misma tarea, seguir editando
                        if runtime.todo_edit_task_id.as_deref() == Some(tid) {
                            return WidgetClickOutcome::FocusTyping;
                        }
                        let _ = commit_all_inline_edits(config_path, runtime, dock_hwnd);
                        // Preparar posible arrastre vertical (> 6 px) o edición inline al soltar
                        runtime.todo_drag_task_id = Some(tid.to_string());
                        runtime.todo_drag_start_y = py;
                        runtime.todo_drag_cur_y = py;
                        runtime.todo_drag_active = false;
                        runtime.todo_drag_target_slot = None;
                        return WidgetClickOutcome::Repaint;
                    }
                }
            }
            if runtime.has_active_inline_edit()
                && commit_all_inline_edits(config_path, runtime, dock_hwnd)
            {
                return WidgetClickOutcome::ReloadConfig;
            }
            return WidgetClickOutcome::None;
        }
        "notes" => {
            let wobj = cfg.raw_data().get("widgets").and_then(|w| w.get("notes"));
            let (view_r, menu_r) = notes_header_rects(inner, dpi);
            if pt_in(px, py, view_r) {
                let _ = commit_all_inline_edits(config_path, runtime, dock_hwnd);
                let cur_view = wobj
                    .and_then(|o| o.get("view"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("grid");
                let next_view = if cur_view.eq_ignore_ascii_case("list") {
                    "grid"
                } else {
                    "list"
                };
                if Config::mutate_file(config_path, |root| {
                    root["widgets"]["notes"]["view"] = json!(next_view);
                    Ok(())
                })
                .is_ok()
                {
                    post_reload(dock_hwnd);
                    return WidgetClickOutcome::ReloadConfig;
                }
                return WidgetClickOutcome::None;
            }
            if pt_in(px, py, menu_r) {
                let _ = commit_all_inline_edits(config_path, runtime, dock_hwnd);
                return notes_open_organizer_menu(
                    gfx,
                    owner_hwnd,
                    cfg,
                    config_path,
                    screen_pt,
                    runtime,
                    dock_hwnd,
                );
            }

            let (cat_pills, _) = notes_category_rects(wobj, inner, dpi);
            for (cname, cr) in &cat_pills {
                if pt_in(px, py, *cr) {
                    let _ = commit_all_inline_edits(config_path, runtime, dock_hwnd);
                    let next_cat = cname.clone();
                    if Config::mutate_file(config_path, |root| {
                        root["widgets"]["notes"]["active_category"] = json!(next_cat);
                        Ok(())
                    })
                    .is_ok()
                    {
                        post_reload(dock_hwnd);
                        return WidgetClickOutcome::ReloadConfig;
                    }
                    return WidgetClickOutcome::None;
                }
            }

            let (new_r, copy_r, search_r, list_top) = notes_action_bar_rects(wobj, inner, dpi);
            if search_r.right - search_r.left >= 56.0 * dpi && pt_in(px, py, search_r) {
                if !runtime.note_search_query.is_empty() && px >= search_r.right - 22.0 * dpi {
                    runtime.note_search_query.clear();
                    runtime.note_search_active = false;
                    return WidgetClickOutcome::Repaint;
                }
                if runtime.note_edit_id.is_some() {
                    let _ = commit_all_inline_edits(config_path, runtime, dock_hwnd);
                }
                runtime.note_search_active = true;
                return WidgetClickOutcome::FocusTyping;
            }
            if pt_in(px, py, new_r) {
                let _ = commit_all_inline_edits(config_path, runtime, dock_hwnd);
                let ts = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis())
                    .unwrap_or(1);
                let new_id = format!("note_{ts}");
                let def_col = wobj
                    .and_then(|o| o.get("default_color"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("#1e3a5f")
                    .to_string();
                let act_cat = wobj
                    .and_then(|o| o.get("active_category"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("General")
                    .to_string();
                let cat_val = if act_cat.eq_ignore_ascii_case("todas") || act_cat.is_empty() {
                    "General".to_string()
                } else {
                    act_cat
                };
                if Config::mutate_file(config_path, |root| {
                    let entry = json!({
                        "id": new_id,
                        "title": "Nueva nota",
                        "content": "",
                        "color": def_col,
                        "category": cat_val
                    });
                    if let Some(arr) = root
                        .pointer_mut("/widgets/notes/notes")
                        .and_then(|v| v.as_array_mut())
                    {
                        arr.insert(0, entry);
                    } else {
                        root["widgets"]["notes"]["notes"] = json!([entry]);
                    }
                    root["widgets"]["notes"]["selected_id"] = json!(new_id);
                    Ok(())
                })
                .is_ok()
                {
                    runtime.note_edit_id = Some(new_id);
                    runtime.note_edit_buf.clear();
                    post_reload(dock_hwnd);
                    return WidgetClickOutcome::FocusTyping;
                }
                return WidgetClickOutcome::None;
            }
            if pt_in(px, py, copy_r) {
                let _ = commit_all_inline_edits(config_path, runtime, dock_hwnd);
                let notes = wobj
                    .and_then(|o| o.get("notes"))
                    .and_then(|v| v.as_array())
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                let sel_id = wobj
                    .and_then(|o| o.get("selected_id"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let target = notes
                    .iter()
                    .find(|n| {
                        !sel_id.is_empty() && n.get("id").and_then(|v| v.as_str()) == Some(sel_id)
                    })
                    .or_else(|| notes.first());
                if let Some(n) = target {
                    let content = n.get("content").and_then(|v| v.as_str()).unwrap_or("");
                    let title = n.get("title").and_then(|v| v.as_str()).unwrap_or("");
                    let txt = if content.is_empty() { title } else { content };
                    if !txt.is_empty() && copy_text_to_clipboard(txt) {
                        runtime.note_copied_until =
                            Some(Instant::now() + Duration::from_millis(1200));
                        return WidgetClickOutcome::Repaint;
                    }
                }
                return WidgetClickOutcome::None;
            }

            let notes = wobj
                .and_then(|o| o.get("notes"))
                .and_then(|v| v.as_array())
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let filtered = notes_filtered_indices(wobj, &runtime.note_search_query);
            let footer_h = 20.0 * dpi;
            let body_bottom = (inner.bottom - footer_h - 4.0 * dpi).max(list_top + 60.0 * dpi);
            let avail_w = (inner.right - inner.left).max(80.0);
            let avail_h = (body_bottom - list_top).max(80.0);
            let view = wobj
                .and_then(|o| o.get("view"))
                .and_then(|v| v.as_str())
                .unwrap_or("grid");
            let (is_grid, cols, card_w, card_h) =
                notes_card_layout(view, filtered.len(), avail_w, avail_h, dpi);
            let gap = 8.0 * dpi;
            let btn_s = 20.0 * dpi;

            for (pos, &n_idx) in filtered
                .iter()
                .take(if is_grid { 6 } else { 4 })
                .enumerate()
            {
                let col = pos % cols;
                let row = pos / cols;
                let x1 = inner.left + (col as f32) * (card_w + gap);
                let y1 = list_top + (row as f32) * (card_h + gap);
                let card_r = D2D_RECT_F {
                    left: x1,
                    top: y1,
                    right: x1 + card_w,
                    bottom: (y1 + card_h).min(body_bottom),
                };
                if pt_in(px, py, card_r) {
                    if let Some(n) = notes.get(n_idx) {
                        let nid = n
                            .get("id")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        let content = n.get("content").and_then(|v| v.as_str()).unwrap_or("");
                        let del_r = D2D_RECT_F {
                            left: x1 + card_w - btn_s - 6.0 * dpi,
                            top: y1 + 6.0 * dpi,
                            right: x1 + card_w - 6.0 * dpi,
                            bottom: y1 + 6.0 * dpi + btn_s,
                        };
                        if pt_in(px, py, del_r) {
                            if runtime.note_edit_id.as_deref() == Some(nid.as_str()) {
                                runtime.note_edit_id = None;
                                runtime.note_edit_buf.clear();
                            }
                            if Config::mutate_file(config_path, |root| {
                                if let Some(arr) = root
                                    .pointer_mut("/widgets/notes/notes")
                                    .and_then(|v| v.as_array_mut())
                                {
                                    if n_idx < arr.len() {
                                        arr.remove(n_idx);
                                    }
                                }
                                Ok(())
                            })
                            .is_ok()
                            {
                                post_reload(dock_hwnd);
                                return WidgetClickOutcome::ReloadConfig;
                            }
                            return WidgetClickOutcome::None;
                        }
                        if !nid.is_empty() {
                            runtime.note_search_active = false;
                            runtime.note_edit_id = Some(nid);
                            runtime.note_edit_buf = content.to_string();
                            return WidgetClickOutcome::FocusTyping;
                        }
                    }
                }
            }
            if runtime.has_active_inline_edit()
                && !commit_all_inline_edits(config_path, runtime, dock_hwnd)
            {
                return WidgetClickOutcome::Repaint;
            }
        }
        "quick_access" => {
            let items = cfg
                .raw_data()
                .get("widgets")
                .and_then(|w| w.get("quick_access"))
                .and_then(|o| o.get("items"))
                .and_then(|v| v.as_array())
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let cols = 4usize;
            let cw = (inner.right - inner.left) / (cols as f32);
            if py >= inner.top + 22.0 * dpi {
                let col = ((px - inner.left) / cw).floor() as isize;
                let row = ((py - (inner.top + 22.0 * dpi)) / (58.0 * dpi)).floor() as isize;
                if col >= 0 && col < cols as isize && row >= 0 {
                    let idx = (row as usize) * cols + (col as usize);
                    if let Some(it) = items.get(idx) {
                        let target = it.get("target").and_then(|v| v.as_str()).unwrap_or("");
                        let args = it.get("args").and_then(|v| v.as_str()).unwrap_or("");
                        let name = it.get("name").and_then(|v| v.as_str()).unwrap_or("App");
                        if !target.is_empty() {
                            let _ = shell_exec("open", target, args, name, log);
                        }
                    }
                }
            }
        }
        "pwa_apps" => {
            let apps = cfg
                .raw_data()
                .get("widgets")
                .and_then(|w| w.get("pwa_apps"))
                .and_then(|o| o.get("apps"))
                .and_then(|v| v.as_array())
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let cols = 3usize;
            let cw = (inner.right - inner.left) / (cols as f32);
            if py >= inner.top + 22.0 * dpi {
                let col = ((px - inner.left) / cw).floor() as isize;
                let row = ((py - (inner.top + 22.0 * dpi)) / (54.0 * dpi)).floor() as isize;
                if col >= 0 && col < cols as isize && row >= 0 {
                    let idx = (row as usize) * cols + (col as usize);
                    if let Some(app) = apps.get(idx) {
                        let url = app.get("url").and_then(|v| v.as_str()).unwrap_or("");
                        let name = app
                            .get("name")
                            .and_then(|v| v.as_str())
                            .unwrap_or("Web App");
                        if !url.is_empty() {
                            let _ = shell_exec("open", url, "", name, log);
                        }
                    }
                }
            }
        }
        "desktop_minidock" => {
            let item_sp = cfg
                .raw_data()
                .pointer("/widgets/desktop_minidock/item_spacing")
                .and_then(|v| v.as_f64())
                .unwrap_or(1.0)
                .clamp(0.55, 2.50) as f32;
            for (_, act_id, lbl, r) in minidock_button_rects(inner, dpi, item_sp) {
                if pt_in(px, py, r) {
                    let _ = execute_item(
                        ItemKind::Action,
                        lbl,
                        "",
                        "",
                        act_id,
                        false,
                        config_path,
                        dock_hwnd.0 as usize,
                        log,
                    );
                    return WidgetClickOutcome::Repaint;
                }
            }
        }
        "weather" => {
            let wobj = cfg.raw_data().get("widgets").and_then(|w| w.get("weather"));
            let (unit_r, ref_r, gear_r) = weather_header_rects(inner, dpi);
            let (tab_pills, _) = weather_tab_rects(wobj, inner, dpi);
            for (tname, tr) in &tab_pills {
                if pt_in(px, py, *tr) {
                    let next_loc = tname.clone();
                    if Config::mutate_file(config_path, |root| {
                        root["widgets"]["weather"]["active_location"] = json!(next_loc);
                        Ok(())
                    })
                    .is_ok()
                    {
                        post_reload(dock_hwnd);
                        return WidgetClickOutcome::ReloadConfig;
                    }
                    return WidgetClickOutcome::None;
                }
            }
            if pt_in(px, py, unit_r) {
                let cur = wobj
                    .and_then(|o| o.get("units"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("celsius");
                let next = if cur.eq_ignore_ascii_case("fahrenheit") {
                    "celsius"
                } else {
                    "fahrenheit"
                };
                if Config::mutate_file(config_path, |root| {
                    root["widgets"]["weather"]["units"] = json!(next);
                    Ok(())
                })
                .is_ok()
                {
                    post_reload(dock_hwnd);
                    return WidgetClickOutcome::ReloadConfig;
                }
                return WidgetClickOutcome::None;
            }
            if pt_in(px, py, ref_r) {
                for (lname, lat, lon) in weather_locations(wobj).into_iter().take(3) {
                    runtime.weather.invalidate(&lname);
                    runtime
                        .weather
                        .request_if_needed(&lname, lat, lon, dock_hwnd);
                }
                return WidgetClickOutcome::Repaint;
            }
            if pt_in(px, py, gear_r) {
                let _ = settings_server::open_settings_ui(
                    config_path,
                    dock_hwnd.0 as usize,
                    Some("widgets"),
                    None,
                    None,
                );
                return WidgetClickOutcome::None;
            }
            return WidgetClickOutcome::None;
        }
        _ => {}
    }
    WidgetClickOutcome::None
}

#[allow(clippy::too_many_arguments)]
pub fn handle_widget_right_click(
    gfx: &GfxContext,
    owner_hwnd: HWND,
    cfg: &Config,
    config_path: &Path,
    id: &str,
    rect: D2D_RECT_F,
    px: f32,
    py: f32,
    screen_pt: POINT,
    runtime: &mut SharedWidgetRuntime,
    dock_hwnd: HWND,
    panel_side: Option<&str>,
    log: &mut dyn FnMut(&str),
) -> Option<WidgetClickOutcome> {
    let dpi = system_dpi_scale();
    let pad = 12.0 * dpi;
    let inner = D2D_RECT_F {
        left: rect.left + pad,
        top: rect.top + pad,
        right: rect.right - pad,
        bottom: rect.bottom - pad,
    };

    match id {
        "stopwatch" => {
            return Some(open_widget_common_menu(
                gfx,
                owner_hwnd,
                cfg,
                config_path,
                "stopwatch",
                panel_side,
                screen_pt,
                runtime,
                dock_hwnd,
            ));
        }
        "todo_list" => {
            runtime.hide_todo_tooltip();
            let (rows, _, _) = todo_rows_and_scroll(cfg, inner, dpi, runtime.todo_scroll);
            if let Some(row) = rows.iter().find(|r| py >= r.y1 && py <= r.y2) {
                let task_idx = row.task_idx;
                let task_obj = cfg
                    .raw_data()
                    .pointer(&format!("/widgets/todo_list/tasks/{task_idx}"))?;
                let tid = task_obj
                    .get("id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                if tid.is_empty() {
                    return None;
                }
                let ttext = task_obj
                    .get("text")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let cur_lbl = task_obj
                    .get("tag_label")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let cur_col = task_obj
                    .get("tag_color")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                return Some(todo_open_task_menu(
                    gfx,
                    owner_hwnd,
                    cfg,
                    config_path,
                    &tid,
                    &ttext,
                    cur_lbl,
                    cur_col,
                    screen_pt,
                    runtime,
                    dock_hwnd,
                    true,
                ));
            }
            let (nb_pills, _, _) = todo_notebook_rects(cfg, inner, dpi);
            if pt_in(px, py, todo_gear_rect(inner, dpi))
                || nb_pills.iter().any(|(_, r)| pt_in(px, py, *r))
            {
                return Some(todo_open_notebooks_menu(
                    gfx,
                    owner_hwnd,
                    cfg,
                    config_path,
                    screen_pt,
                    runtime,
                    dock_hwnd,
                    panel_side,
                ));
            }
        }
        "notes" => {
            let wobj = cfg.raw_data().get("widgets").and_then(|w| w.get("notes"));
            let (_, _, _, list_top) = notes_action_bar_rects(wobj, inner, dpi);
            let notes = wobj
                .and_then(|o| o.get("notes"))
                .and_then(|v| v.as_array())
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let filtered = notes_filtered_indices(wobj, &runtime.note_search_query);
            let footer_h = 20.0 * dpi;
            let body_bottom = (inner.bottom - footer_h - 4.0 * dpi).max(list_top + 60.0 * dpi);
            let avail_w = (inner.right - inner.left).max(80.0);
            let avail_h = (body_bottom - list_top).max(80.0);
            let view = wobj
                .and_then(|o| o.get("view"))
                .and_then(|v| v.as_str())
                .unwrap_or("grid");
            let (is_grid, cols, card_w, card_h) =
                notes_card_layout(view, filtered.len(), avail_w, avail_h, dpi);
            let gap = 8.0 * dpi;

            for (pos, &n_idx) in filtered
                .iter()
                .take(if is_grid { 6 } else { 4 })
                .enumerate()
            {
                let col = pos % cols;
                let row = pos / cols;
                let x1 = inner.left + (col as f32) * (card_w + gap);
                let y1 = list_top + (row as f32) * (card_h + gap);
                let card_r = D2D_RECT_F {
                    left: x1,
                    top: y1,
                    right: x1 + card_w,
                    bottom: (y1 + card_h).min(body_bottom),
                };
                if pt_in(px, py, card_r) {
                    if let Some(n) = notes.get(n_idx) {
                        return Some(notes_open_card_menu(
                            gfx,
                            owner_hwnd,
                            cfg,
                            config_path,
                            n,
                            n_idx,
                            screen_pt,
                            runtime,
                            dock_hwnd,
                        ));
                    }
                }
            }
            let (view_r, menu_r) = notes_header_rects(inner, dpi);
            if pt_in(px, py, view_r) || pt_in(px, py, menu_r) || py < list_top {
                return Some(notes_open_organizer_menu(
                    gfx,
                    owner_hwnd,
                    cfg,
                    config_path,
                    screen_pt,
                    runtime,
                    dock_hwnd,
                ));
            }
        }
        "quick_access" => {
            let items = cfg
                .raw_data()
                .pointer("/widgets/quick_access/items")
                .and_then(|v| v.as_array())
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let cols = 4usize;
            let cw = (inner.right - inner.left) / (cols as f32);
            if py >= inner.top + 22.0 * dpi {
                let col = ((px - inner.left) / cw).floor() as isize;
                let row = ((py - (inner.top + 22.0 * dpi)) / (58.0 * dpi)).floor() as isize;
                if col >= 0 && col < cols as isize && row >= 0 {
                    let idx = (row as usize) * cols + (col as usize);
                    let it = items.get(idx)?;
                    let name = it.get("name").and_then(|v| v.as_str()).unwrap_or("Acceso");
                    let target = it.get("target").and_then(|v| v.as_str()).unwrap_or("");
                    let args = it.get("args").and_then(|v| v.as_str()).unwrap_or("");
                    let mut entries = vec![
                        MenuEntry::header(name),
                        MenuEntry::action(1, "Abrir").with_icon("open"),
                        MenuEntry::danger(2, "Quitar acceso rápido").with_icon("delete"),
                    ];
                    entries.push(MenuEntry::separator());
                    append_common_widget_menu_entries(
                        &mut entries,
                        cfg,
                        "quick_access",
                        panel_side,
                    );
                    match show_dock_menu(
                        gfx,
                        owner_hwnd,
                        screen_pt,
                        &entries,
                        MenuTheme::from_config(cfg),
                    ) {
                        Some(1) if !target.is_empty() => {
                            let _ = shell_exec("open", target, args, name, log);
                        }
                        Some(2)
                            if Config::mutate_file(config_path, |root| {
                                if let Some(arr) = root
                                    .pointer_mut("/widgets/quick_access/items")
                                    .and_then(|v| v.as_array_mut())
                                {
                                    if idx < arr.len() {
                                        arr.remove(idx);
                                    }
                                }
                                Ok(())
                            })
                            .is_ok() =>
                        {
                            post_reload(dock_hwnd);
                            return Some(WidgetClickOutcome::ReloadConfig);
                        }
                        Some(code) => {
                            if let Some(out) = handle_common_widget_menu_action(
                                code,
                                gfx,
                                owner_hwnd,
                                cfg,
                                config_path,
                                "quick_access",
                                panel_side,
                                screen_pt,
                                dock_hwnd,
                            ) {
                                return Some(out);
                            }
                        }
                        _ => {}
                    }
                    return Some(WidgetClickOutcome::None);
                }
            }
        }
        "pwa_apps" => {
            let apps = cfg
                .raw_data()
                .pointer("/widgets/pwa_apps/apps")
                .and_then(|v| v.as_array())
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let cols = 3usize;
            let cw = (inner.right - inner.left) / (cols as f32);
            if py >= inner.top + 22.0 * dpi {
                let col = ((px - inner.left) / cw).floor() as isize;
                let row = ((py - (inner.top + 22.0 * dpi)) / (54.0 * dpi)).floor() as isize;
                if col >= 0 && col < cols as isize && row >= 0 {
                    let idx = (row as usize) * cols + (col as usize);
                    let app = apps.get(idx)?;
                    let name = app.get("name").and_then(|v| v.as_str()).unwrap_or("Web");
                    let url = app
                        .get("target")
                        .or_else(|| app.get("url"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let mut entries = vec![
                        MenuEntry::header(name),
                        MenuEntry::action(1, "Abrir Web App").with_icon("open"),
                        MenuEntry::danger(2, "Quitar Web App").with_icon("delete"),
                    ];
                    entries.push(MenuEntry::separator());
                    append_common_widget_menu_entries(&mut entries, cfg, "pwa_apps", panel_side);
                    match show_dock_menu(
                        gfx,
                        owner_hwnd,
                        screen_pt,
                        &entries,
                        MenuTheme::from_config(cfg),
                    ) {
                        Some(1) if !url.is_empty() => {
                            let _ = shell_exec("open", url, "", name, log);
                        }
                        Some(2)
                            if Config::mutate_file(config_path, |root| {
                                if let Some(arr) = root
                                    .pointer_mut("/widgets/pwa_apps/apps")
                                    .and_then(|v| v.as_array_mut())
                                {
                                    if idx < arr.len() {
                                        arr.remove(idx);
                                    }
                                }
                                Ok(())
                            })
                            .is_ok() =>
                        {
                            post_reload(dock_hwnd);
                            return Some(WidgetClickOutcome::ReloadConfig);
                        }
                        Some(code) => {
                            if let Some(out) = handle_common_widget_menu_action(
                                code,
                                gfx,
                                owner_hwnd,
                                cfg,
                                config_path,
                                "pwa_apps",
                                panel_side,
                                screen_pt,
                                dock_hwnd,
                            ) {
                                return Some(out);
                            }
                        }
                        _ => {}
                    }
                    return Some(WidgetClickOutcome::None);
                }
            }
        }
        "weather" => {
            let wobj = cfg.raw_data().get("widgets").and_then(|w| w.get("weather"));
            let cf = wobj
                .and_then(|o| o.get("compact_forecast"))
                .and_then(|v| v.as_str())
                .unwrap_or("hours");
            let cl = wobj
                .and_then(|o| o.get("city_layout"))
                .and_then(|v| v.as_str())
                .unwrap_or("list");
            let use_f = wobj
                .and_then(|o| o.get("units"))
                .and_then(|v| v.as_str())
                .unwrap_or("celsius")
                .eq_ignore_ascii_case("fahrenheit");
            let locs = weather_locations(wobj);
            let active_loc = weather_active_location(wobj);

            let mut entries = vec![
                MenuEntry::header("Clima"),
                MenuEntry::checked(
                    1,
                    "Pronóstico por horas (+6/+12/+24 h)",
                    !cf.eq_ignore_ascii_case("days"),
                ),
                MenuEntry::checked(
                    2,
                    "Pronóstico por días (3 días)",
                    cf.eq_ignore_ascii_case("days"),
                ),
                MenuEntry::separator(),
                MenuEntry::header("Ciudades"),
                MenuEntry::checked(
                    3,
                    "Diseño en lista vertical",
                    !cl.eq_ignore_ascii_case("tabs"),
                ),
                MenuEntry::checked(4, "Diseño en pestañas", cl.eq_ignore_ascii_case("tabs")),
            ];
            if locs.len() > 1 {
                entries.push(MenuEntry::separator());
                for (li, (lname, _, _)) in locs.iter().take(6).enumerate() {
                    entries.push(MenuEntry::checked(
                        20 + li,
                        lname,
                        lname.eq_ignore_ascii_case(&active_loc.0),
                    ));
                }
            }
            entries.push(MenuEntry::separator());
            entries.push(MenuEntry::checked(5, "Usar Fahrenheit (°F)", use_f));
            entries.push(MenuEntry::action(6, "Actualizar ahora").with_icon("refresh"));
            entries.push(MenuEntry::separator());
            append_common_widget_menu_entries(&mut entries, cfg, "weather", panel_side);

            match show_dock_menu(
                gfx,
                owner_hwnd,
                screen_pt,
                &entries,
                MenuTheme::from_config(cfg),
            ) {
                Some(1) => {
                    if Config::mutate_file(config_path, |root| {
                        root["widgets"]["weather"]["compact_forecast"] = json!("hours");
                        Ok(())
                    })
                    .is_ok()
                    {
                        post_reload(dock_hwnd);
                        return Some(WidgetClickOutcome::ReloadConfig);
                    }
                }
                Some(2) => {
                    if Config::mutate_file(config_path, |root| {
                        root["widgets"]["weather"]["compact_forecast"] = json!("days");
                        Ok(())
                    })
                    .is_ok()
                    {
                        post_reload(dock_hwnd);
                        return Some(WidgetClickOutcome::ReloadConfig);
                    }
                }
                Some(3) => {
                    if Config::mutate_file(config_path, |root| {
                        root["widgets"]["weather"]["city_layout"] = json!("list");
                        Ok(())
                    })
                    .is_ok()
                    {
                        post_reload(dock_hwnd);
                        return Some(WidgetClickOutcome::ReloadConfig);
                    }
                }
                Some(4) => {
                    if Config::mutate_file(config_path, |root| {
                        root["widgets"]["weather"]["city_layout"] = json!("tabs");
                        Ok(())
                    })
                    .is_ok()
                    {
                        post_reload(dock_hwnd);
                        return Some(WidgetClickOutcome::ReloadConfig);
                    }
                }
                Some(5) => {
                    let next_u = if use_f { "celsius" } else { "fahrenheit" };
                    if Config::mutate_file(config_path, |root| {
                        root["widgets"]["weather"]["units"] = json!(next_u);
                        Ok(())
                    })
                    .is_ok()
                    {
                        post_reload(dock_hwnd);
                        return Some(WidgetClickOutcome::ReloadConfig);
                    }
                }
                Some(6) => {
                    for (lname, lat, lon) in locs.into_iter().take(4) {
                        runtime.weather.invalidate(&lname);
                        runtime
                            .weather
                            .request_if_needed(&lname, lat, lon, dock_hwnd);
                    }
                    return Some(WidgetClickOutcome::Repaint);
                }
                Some(code) if (20..26).contains(&code) => {
                    if let Some((lname, _, _)) = locs.get(code - 20) {
                        let next_loc = lname.clone();
                        if Config::mutate_file(config_path, |root| {
                            root["widgets"]["weather"]["active_location"] = json!(next_loc);
                            Ok(())
                        })
                        .is_ok()
                        {
                            post_reload(dock_hwnd);
                            return Some(WidgetClickOutcome::ReloadConfig);
                        }
                    }
                }
                Some(code) => {
                    if let Some(out) = handle_common_widget_menu_action(
                        code,
                        gfx,
                        owner_hwnd,
                        cfg,
                        config_path,
                        "weather",
                        panel_side,
                        screen_pt,
                        dock_hwnd,
                    ) {
                        return Some(out);
                    }
                }
                _ => {}
            }
            return Some(WidgetClickOutcome::None);
        }
        _ => {}
    }
    Some(open_widget_common_menu(
        gfx,
        owner_hwnd,
        cfg,
        config_path,
        id,
        panel_side,
        screen_pt,
        runtime,
        dock_hwnd,
    ))
}

pub fn handle_widget_wheel(
    cfg: &Config,
    id: &str,
    delta_lines: i32,
    runtime: &mut SharedWidgetRuntime,
) -> bool {
    if id == "stopwatch" {
        return match runtime.sw_view {
            StopwatchView::Alarm => {
                let pages = runtime
                    .alerts
                    .alarm_keys()
                    .len()
                    .div_ceil(SW_ALARMS_PER_PAGE)
                    .max(1);
                let next = if delta_lines > 0 {
                    runtime.sw_alarm_page.saturating_sub(1)
                } else {
                    (runtime.sw_alarm_page + 1).min(pages - 1)
                };
                if next != runtime.sw_alarm_page {
                    runtime.sw_alarm_page = next;
                    true
                } else {
                    false
                }
            }
            StopwatchView::Stopwatch if !runtime.sw_laps.is_empty() => {
                let max_s = runtime.sw_laps.len().saturating_sub(1);
                let next = if delta_lines > 0 {
                    runtime.sw_lap_scroll.saturating_sub(1)
                } else {
                    (runtime.sw_lap_scroll + 1).min(max_s)
                };
                if next != runtime.sw_lap_scroll {
                    runtime.sw_lap_scroll = next;
                    true
                } else {
                    false
                }
            }
            _ => false,
        };
    }
    if id == "todo_list" {
        return handle_todo_wheel(cfg, delta_lines, runtime);
    }
    false
}

pub fn handle_todo_wheel(
    cfg: &Config,
    delta_lines: i32,
    runtime: &mut SharedWidgetRuntime,
) -> bool {
    let total = todo_filtered_indices(cfg).len();
    let max_scroll = total.saturating_sub(1);
    let next = if delta_lines < 0 {
        (runtime.todo_scroll + (-delta_lines) as usize).min(max_scroll)
    } else {
        runtime.todo_scroll.saturating_sub(delta_lines as usize)
    };
    if next != runtime.todo_scroll {
        runtime.todo_scroll = next;
        true
    } else {
        false
    }
}

#[allow(clippy::too_many_arguments)]
pub fn handle_widget_mousemove(
    cfg: &Config,
    id: &str,
    rect: D2D_RECT_F,
    px: f32,
    py: f32,
    screen_pt: POINT,
    host_win_rect: (i32, i32, i32, i32),
    runtime: &mut SharedWidgetRuntime,
) -> WidgetMoveOutcome {
    if id == "desktop_minidock" {
        let dpi = system_dpi_scale();
        let pad = 12.0 * dpi;
        let inner = D2D_RECT_F {
            left: rect.left + pad,
            top: rect.top + pad,
            right: rect.right - pad,
            bottom: rect.bottom - pad,
        };
        let item_sp = cfg
            .raw_data()
            .pointer("/widgets/desktop_minidock/item_spacing")
            .and_then(|v| v.as_f64())
            .unwrap_or(1.0)
            .clamp(0.55, 2.50) as f32;
        let next = minidock_button_rects(inner, dpi, item_sp)
            .into_iter()
            .find(|(_, _, _, r)| pt_in(px, py, *r))
            .map(|(i, _, _, _)| i);
        if next != runtime.minidock_hover_idx {
            runtime.minidock_hover_idx = next;
            return WidgetMoveOutcome::Repaint;
        }
        return WidgetMoveOutcome::None;
    }
    if id != "todo_list" {
        return WidgetMoveOutcome::None;
    }
    let dpi = system_dpi_scale();
    let pad = 12.0 * dpi;
    let inner = D2D_RECT_F {
        left: rect.left + pad,
        top: rect.top + pad,
        right: rect.right - pad,
        bottom: rect.bottom - pad,
    };

    let (rows, scroll_rects, _) = todo_rows_and_scroll(cfg, inner, dpi, runtime.todo_scroll);
    let mut dirty = false;

    if runtime.todo_drag_task_id.is_some() {
        runtime.todo_drag_cur_y = py;
        if !runtime.todo_drag_active && (py - runtime.todo_drag_start_y).abs() > 6.0 * dpi {
            runtime.todo_drag_active = true;
            runtime.hide_todo_tooltip();
            dirty = true;
        }
        if runtime.todo_drag_active {
            let slot = rows
                .iter()
                .position(|r| py < (r.y1 + r.y2) * 0.5)
                .unwrap_or(rows.len());
            if runtime.todo_drag_target_slot != Some(slot) {
                runtime.todo_drag_target_slot = Some(slot);
                dirty = true;
            }
        }
        return if dirty {
            WidgetMoveOutcome::Repaint
        } else {
            WidgetMoveOutcome::None
        };
    }

    let (clear_r, toggle_r) = todo_header_action_rects(cfg, inner, dpi);
    let (nb_pills, plus_opt, _) = todo_notebook_rects(cfg, inner, dpi);
    let gear_r = todo_gear_rect(inner, dpi);

    let mut next_zone = None;
    let mut hover_tid: Option<String> = None;

    if pt_in(px, py, gear_r) {
        next_zone = Some(TodoHoverZone::Gear);
    } else if clear_r.right > clear_r.left && pt_in(px, py, clear_r) {
        next_zone = Some(TodoHoverZone::Clear);
    } else if pt_in(px, py, toggle_r) {
        next_zone = Some(TodoHoverZone::Filter);
    } else if runtime.todo_rename_nb_id.is_none() && nb_pills.iter().any(|(_, r)| pt_in(px, py, *r))
    {
        if let Some(i) = nb_pills.iter().position(|(_, r)| pt_in(px, py, *r)) {
            next_zone = Some(TodoHoverZone::Notebook(i));
        }
    } else if runtime.todo_rename_nb_id.is_none()
        && plus_opt.map(|pr| pt_in(px, py, pr)).unwrap_or(false)
    {
        next_zone = Some(TodoHoverZone::NewNotebook);
    } else if !runtime.todo_input_active && pt_in(px, py, todo_add_fab_rect(inner, dpi)) {
        next_zone = Some(TodoHoverZone::Fab);
    } else if let Some((_, up_r, down_r, _)) = scroll_rects {
        if pt_in(px, py, up_r) {
            next_zone = Some(TodoHoverZone::ScrollUp);
        } else if pt_in(px, py, down_r) {
            next_zone = Some(TodoHoverZone::ScrollDown);
        }
    }

    if next_zone.is_none() {
        let tasks = cfg
            .raw_data()
            .pointer("/widgets/todo_list/tasks")
            .and_then(|v| v.as_array())
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        if let Some(row) = rows.iter().find(|r| py >= r.y1 && py <= r.y2) {
            let tid = tasks
                .get(row.task_idx)
                .and_then(|t| t.get("id"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if !tid.is_empty() {
                hover_tid = Some(tid.clone());
                let chk_hit = D2D_RECT_F {
                    left: row.chk_rect.left - 3.0 * dpi,
                    top: row.chk_rect.top - 3.0 * dpi,
                    right: row.chk_rect.right + 3.0 * dpi,
                    bottom: row.chk_rect.bottom + 3.0 * dpi,
                };
                let del_hit = D2D_RECT_F {
                    left: row.del_rect.left - 2.0 * dpi,
                    top: row.del_rect.top - 2.0 * dpi,
                    right: row.del_rect.right + 2.0 * dpi,
                    bottom: row.del_rect.bottom + 2.0 * dpi,
                };
                if pt_in(px, py, chk_hit) {
                    next_zone = Some(TodoHoverZone::Checkbox(tid));
                } else if pt_in(px, py, del_hit) {
                    next_zone = Some(TodoHoverZone::Delete(tid));
                } else if row
                    .tag_pill_rect
                    .map(|pr| pt_in(px, py, pr))
                    .unwrap_or(false)
                {
                    next_zone = Some(TodoHoverZone::TagPill(tid));
                } else {
                    next_zone = Some(TodoHoverZone::Task(tid));
                }
            }
        }
    }

    runtime.todo_hover_anchor = screen_pt;
    runtime.todo_hover_host_rect = Some((host_win_rect.0, host_win_rect.2));

    let suppress_tip = runtime.has_active_inline_edit() || crate::menu::is_menu_active();
    let want_tip_tid = if suppress_tip { None } else { hover_tid };
    if want_tip_tid != runtime.todo_hover_task_id {
        runtime.todo_hover_task_id = want_tip_tid.clone();
        runtime.todo_hover_since = want_tip_tid.as_ref().map(|_| Instant::now());
        if runtime
            .todo_tooltip
            .as_ref()
            .map(|t| Some(&t.task_id) != want_tip_tid.as_ref())
            .unwrap_or(false)
        {
            runtime.todo_tooltip = None;
        }
    }

    if next_zone != runtime.todo_hover_zone {
        runtime.todo_hover_zone = next_zone;
        dirty = true;
    }

    if dirty {
        WidgetMoveOutcome::Repaint
    } else {
        WidgetMoveOutcome::None
    }
}

pub fn handle_widget_lbuttonup(
    cfg: &Config,
    config_path: &Path,
    id: &str,
    rect: D2D_RECT_F,
    runtime: &mut SharedWidgetRuntime,
    dock_hwnd: HWND,
) -> WidgetClickOutcome {
    if id != "todo_list" {
        return WidgetClickOutcome::None;
    }
    let Some(drag_tid) = runtime.todo_drag_task_id.take() else {
        return WidgetClickOutcome::None;
    };
    let was_active = runtime.todo_drag_active;
    let target_slot = runtime.todo_drag_target_slot.take();
    runtime.todo_drag_active = false;

    if was_active {
        if let Some(slot) = target_slot {
            let dpi = system_dpi_scale();
            let pad = 12.0 * dpi;
            let inner = D2D_RECT_F {
                left: rect.left + pad,
                top: rect.top + pad,
                right: rect.right - pad,
                bottom: rect.bottom - pad,
            };
            let (rows, _, _) = todo_rows_and_scroll(cfg, inner, dpi, runtime.todo_scroll);
            let tasks = cfg
                .raw_data()
                .pointer("/widgets/todo_list/tasks")
                .and_then(|v| v.as_array())
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let visible_ids: Vec<String> = rows
                .iter()
                .filter_map(|r| {
                    tasks
                        .get(r.task_idx)
                        .and_then(|t| t.get("id"))
                        .and_then(|v| v.as_str())
                        .map(str::to_string)
                })
                .collect();
            if todo_reorder_task_slot(config_path, &drag_tid, &visible_ids, slot) {
                post_reload(dock_hwnd);
                return WidgetClickOutcome::ReloadConfig;
            }
        }
        return WidgetClickOutcome::Repaint;
    }

    // Click normal sobre el texto de la tarea -> abrir editor inline
    let tasks = cfg
        .raw_data()
        .pointer("/widgets/todo_list/tasks")
        .and_then(|v| v.as_array())
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    if let Some(task) = tasks
        .iter()
        .find(|t| t.get("id").and_then(|v| v.as_str()) == Some(drag_tid.as_str()))
    {
        let ttext = task
            .get("text")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        runtime.todo_input_active = false;
        runtime.todo_rename_nb_id = None;
        runtime.todo_edit_task_id = Some(drag_tid);
        runtime.todo_edit_buf = ttext;
        return WidgetClickOutcome::FocusTyping;
    }
    WidgetClickOutcome::Repaint
}

pub fn sync_todo_tooltip(gfx: &GfxContext, cfg: &Config, runtime: &mut SharedWidgetRuntime) {
    if runtime.todo_drag_active || runtime.has_active_inline_edit() || crate::menu::is_menu_active()
    {
        runtime.todo_tooltip = None;
        return;
    }
    let Some(tid) = runtime.todo_hover_task_id.clone() else {
        runtime.todo_tooltip = None;
        return;
    };
    let ready = runtime
        .todo_hover_since
        .map(|t| t.elapsed() >= Duration::from_millis(220))
        .unwrap_or(false);
    if !ready {
        return;
    }
    if runtime
        .todo_tooltip
        .as_ref()
        .map(|tip| tip.task_id == tid)
        .unwrap_or(false)
    {
        return;
    }
    let tasks = cfg
        .raw_data()
        .pointer("/widgets/todo_list/tasks")
        .and_then(|v| v.as_array())
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let Some(task) = tasks
        .iter()
        .find(|t| t.get("id").and_then(|v| v.as_str()) == Some(tid.as_str()))
    else {
        runtime.todo_tooltip = None;
        return;
    };
    let text = task
        .get("text")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    if text.is_empty() {
        runtime.todo_tooltip = None;
        return;
    }
    let done = task.get("done").and_then(|v| v.as_bool()).unwrap_or(false);
    let tag_lbl = task
        .get("tag_label")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    let tag_col = task.get("tag_color").and_then(|v| v.as_str()).unwrap_or("");
    let accent = parse_optional_hex_rgb(tag_col).unwrap_or((59, 130, 246));
    let meta = match (tag_lbl.is_empty(), done) {
        (true, true) => "Completada".to_string(),
        (true, false) => "Tarea pendiente".to_string(),
        (false, true) => format!("{tag_lbl} · Completada"),
        (false, false) => tag_lbl.to_string(),
    };
    let lines = todo_wrap_lines(text, 44, 6);
    let d = system_dpi_scale();
    let max_chars = lines
        .iter()
        .map(|l| l.chars().count())
        .chain(std::iter::once(meta.chars().count()))
        .max()
        .unwrap_or(18);
    let w = ((max_chars as f32 * 6.5 * d + 34.0 * d).clamp(210.0 * d, 360.0 * d)).round() as i32;
    let h = ((lines.len() as f32 * 16.5 * d + 36.0 * d).clamp(58.0 * d, 190.0 * d)).round() as i32;

    let anchor = runtime.todo_hover_anchor;
    let hmon = unsafe { MonitorFromPoint(anchor, MONITOR_DEFAULTTONEAREST) };
    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let _ = unsafe { GetMonitorInfoW(hmon, &mut mi) };
    let work = mi.rcWork;

    let (host_left, host_right) = runtime
        .todo_hover_host_rect
        .unwrap_or((anchor.x - 40, anchor.x + 40));
    let gap = (10.0 * d).round() as i32;
    let mut x = if host_right + gap + w <= work.right {
        host_right + gap
    } else if host_left - gap - w >= work.left {
        host_left - gap - w
    } else {
        (anchor.x + gap).min(work.right - w).max(work.left)
    };
    x = x.clamp(work.left, (work.right - w).max(work.left));
    let y = (anchor.y - h / 2).clamp(work.top, (work.bottom - h).max(work.top));

    runtime.todo_tooltip =
        TodoTooltipWindow::create(gfx, x, y, w, h, tid, meta, lines, accent).ok();
}

pub fn handle_notes_typing(
    config_path: &Path,
    ch_opt: Option<char>,
    vk: Option<u16>,
    runtime: &mut SharedWidgetRuntime,
    dock_hwnd: HWND,
) -> Option<bool> {
    if runtime.note_search_active {
        if let Some(code) = vk {
            if code == 0x56 && (unsafe { GetKeyState(0x11) } < 0) {
                if let Some(clip) = paste_text_from_clipboard() {
                    for ch in clip.replace(['\r', '\n'], " ").chars() {
                        if ch >= ' ' && runtime.note_search_query.chars().count() < 64 {
                            runtime.note_search_query.push(ch);
                        }
                    }
                }
                return Some(false);
            }
            if code == 0x08 {
                runtime.note_search_query.pop();
                return Some(false);
            }
            if code == 0x1B {
                runtime.note_search_active = false;
                runtime.note_search_query.clear();
                return Some(false);
            }
            if code == 0x0D {
                runtime.note_search_active = false;
                return Some(false);
            }
        }
        if let Some(ch) = ch_opt {
            if ch >= ' ' && runtime.note_search_query.chars().count() < 64 {
                runtime.note_search_query.push(ch);
                return Some(false);
            }
        }
        return None;
    }
    let edit_id = runtime.note_edit_id.clone()?;
    if let Some(code) = vk {
        if code == 0x56 && (unsafe { GetKeyState(0x11) } < 0) {
            if let Some(clip) = paste_text_from_clipboard() {
                for ch in clip.replace("\r\n", "\n").chars() {
                    if (ch >= ' ' || ch == '\n') && runtime.note_edit_buf.len() < 480 {
                        runtime.note_edit_buf.push(ch);
                    }
                }
            }
            return Some(false);
        }
        if code == 0x08 {
            runtime.note_edit_buf.pop();
            return Some(false);
        }
        if code == 0x1B {
            let content = runtime.note_edit_buf.clone();
            let first_line = content
                .lines()
                .next()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.chars().take(36).collect::<String>());
            runtime.note_edit_id = None;
            runtime.note_edit_buf.clear();
            let ok = Config::mutate_file(config_path, |root| {
                if let Some(arr) = root
                    .pointer_mut("/widgets/notes/notes")
                    .and_then(|v| v.as_array_mut())
                {
                    for item in arr.iter_mut() {
                        if item.get("id").and_then(|v| v.as_str()) == Some(edit_id.as_str()) {
                            item["content"] = json!(content);
                            if let Some(ref title) = first_line {
                                let cur_t =
                                    item.get("title").and_then(|v| v.as_str()).unwrap_or("");
                                if cur_t.is_empty() || cur_t == "Nueva nota" {
                                    item["title"] = json!(title);
                                }
                            }
                            break;
                        }
                    }
                }
                Ok(())
            })
            .is_ok();
            if ok {
                post_reload(dock_hwnd);
                return Some(true);
            }
            return Some(false);
        }
        if code == 0x0D {
            if runtime.note_edit_buf.len() < 480 {
                runtime.note_edit_buf.push('\n');
            }
            return Some(false);
        }
    }
    if let Some(ch) = ch_opt {
        if ch >= ' ' && runtime.note_edit_buf.len() < 480 {
            runtime.note_edit_buf.push(ch);
            return Some(false);
        }
    }
    None
}

pub fn handle_todo_typing(
    config_path: &Path,
    ch_opt: Option<char>,
    vk: Option<u16>,
    runtime: &mut SharedWidgetRuntime,
    dock_hwnd: HWND,
) -> Option<bool> {
    if let Some(target_tid) = runtime.todo_create_tag_target_tid.clone() {
        if let Some(code) = vk {
            if code == 0x56 && (unsafe { GetKeyState(0x11) } < 0) {
                if let Some(clip) = paste_text_from_clipboard() {
                    for ch in clip.replace(['\r', '\n'], " ").chars() {
                        if ch >= ' ' && runtime.todo_create_tag_buf.chars().count() < 20 {
                            runtime.todo_create_tag_buf.push(ch);
                        }
                    }
                }
                return Some(false);
            }
            if code == 0x08 {
                runtime.todo_create_tag_buf.pop();
                return Some(false);
            }
            if code == 0x1B {
                runtime.todo_create_tag_target_tid = None;
                runtime.todo_create_tag_buf.clear();
                return Some(false);
            }
            if code == 0x0D {
                let lbl = runtime.todo_create_tag_buf.trim().to_string();
                runtime.todo_create_tag_target_tid = None;
                runtime.todo_create_tag_buf.clear();
                let (_, chex) = NB_PALETTE[runtime.todo_create_tag_color_idx % NB_PALETTE.len()];
                if !lbl.is_empty()
                    && todo_save_custom_tag(config_path, &lbl, chex, Some(&target_tid))
                {
                    post_reload(dock_hwnd);
                    return Some(true);
                }
                return Some(false);
            }
        }
        if let Some(ch) = ch_opt {
            if ch >= ' ' && runtime.todo_create_tag_buf.chars().count() < 20 {
                runtime.todo_create_tag_buf.push(ch);
                return Some(false);
            }
        }
        return None;
    }
    if let Some(nb_id) = runtime.todo_rename_nb_id.clone() {
        if let Some(code) = vk {
            if code == 0x56 && (unsafe { GetKeyState(0x11) } < 0) {
                if let Some(clip) = paste_text_from_clipboard() {
                    for ch in clip.chars() {
                        if ch >= ' ' && runtime.todo_rename_buf.chars().count() < 22 {
                            runtime.todo_rename_buf.push(ch);
                        }
                    }
                }
                return Some(false);
            }
            if code == 0x08 {
                runtime.todo_rename_buf.pop();
                return Some(false);
            }
            if code == 0x1B {
                runtime.todo_rename_nb_id = None;
                runtime.todo_rename_buf.clear();
                return Some(false);
            }
            if code == 0x0D {
                let new_name = runtime.todo_rename_buf.trim().to_string();
                runtime.todo_rename_nb_id = None;
                runtime.todo_rename_buf.clear();
                if !new_name.is_empty()
                    && todo_store::manage_notebook(
                        config_path,
                        "rename",
                        &nb_id,
                        Some(&new_name),
                        None,
                        false,
                    )
                    .is_ok()
                {
                    post_reload(dock_hwnd);
                    return Some(true);
                }
                return Some(false);
            }
        }
        if let Some(ch) = ch_opt {
            if ch >= ' ' && runtime.todo_rename_buf.chars().count() < 22 {
                runtime.todo_rename_buf.push(ch);
                return Some(false);
            }
        }
        return None;
    }
    if let Some(edit_tid) = runtime.todo_edit_task_id.clone() {
        if let Some(code) = vk {
            if code == 0x56 && (unsafe { GetKeyState(0x11) } < 0) {
                if let Some(clip) = paste_text_from_clipboard() {
                    for ch in clip.replace(['\r', '\n'], " ").chars() {
                        if ch >= ' ' && runtime.todo_edit_buf.len() < 160 {
                            runtime.todo_edit_buf.push(ch);
                        }
                    }
                }
                return Some(false);
            }
            if code == 0x08 {
                runtime.todo_edit_buf.pop();
                return Some(false);
            }
            if code == 0x1B {
                runtime.todo_edit_task_id = None;
                runtime.todo_edit_buf.clear();
                return Some(false);
            }
            if code == 0x0D {
                let new_text = runtime.todo_edit_buf.trim().to_string();
                runtime.todo_edit_task_id = None;
                runtime.todo_edit_buf.clear();
                if !new_text.is_empty()
                    && Config::mutate_file(config_path, |root| {
                        let todo = &mut root["widgets"]["todo_list"];
                        todo_store::ensure_todo_structure(todo);
                        if let Some(nbs) = todo.get_mut("notebooks").and_then(|v| v.as_array_mut())
                        {
                            for nb in nbs.iter_mut() {
                                if let Some(arr) =
                                    nb.get_mut("tasks").and_then(|v| v.as_array_mut())
                                {
                                    for t in arr.iter_mut() {
                                        if t.get("id").and_then(|v| v.as_str())
                                            == Some(edit_tid.as_str())
                                        {
                                            t["text"] = json!(new_text);
                                        }
                                    }
                                }
                            }
                        }
                        todo_store::ensure_todo_structure(todo);
                        Ok(())
                    })
                    .is_ok()
                {
                    post_reload(dock_hwnd);
                    return Some(true);
                }
                return Some(false);
            }
        }
        if let Some(ch) = ch_opt {
            if ch >= ' ' && runtime.todo_edit_buf.len() < 160 {
                runtime.todo_edit_buf.push(ch);
                return Some(false);
            }
        }
        return None;
    }
    if !runtime.todo_input_active {
        return None;
    }
    if let Some(code) = vk {
        if code == 0x56 && (unsafe { GetKeyState(0x11) } < 0) {
            if let Some(clip) = paste_text_from_clipboard() {
                for ch in clip.replace(['\r', '\n'], " ").chars() {
                    if ch >= ' ' && runtime.todo_input.len() < 120 {
                        runtime.todo_input.push(ch);
                    }
                }
            }
            return Some(false);
        }
        if code == 0x08 {
            runtime.todo_input.pop();
            return Some(false);
        }
        if code == 0x1B {
            runtime.todo_input_active = false;
            return Some(false);
        }
        if code == 0x0D {
            let text = runtime.todo_input.trim().to_string();
            runtime.todo_input.clear();
            runtime.todo_input_active = false;
            if !text.is_empty() {
                let active_nb = Config::load(config_path)
                    .ok()
                    .and_then(|c| {
                        c.raw_data()
                            .pointer("/widgets/todo_list/active_notebook_id")
                            .and_then(|v| v.as_str())
                            .map(str::to_string)
                    })
                    .unwrap_or_else(|| "General".to_string());
                let tag_id = PRIORITY_TAGS[runtime.todo_tag_idx % PRIORITY_TAGS.len()]
                    .0
                    .to_string();
                let ok = todo_store::add_task(
                    config_path,
                    &AddTaskOpts {
                        text,
                        notebook: active_nb,
                        tag: tag_id,
                        source: "widget".into(),
                        deduplicate: true,
                        ..Default::default()
                    },
                )
                .map(|v| v.get("added").and_then(|b| b.as_bool()).unwrap_or(false))
                .unwrap_or(false);
                if ok {
                    post_reload(dock_hwnd);
                    return Some(true);
                }
            }
            return Some(false);
        }
    }
    if let Some(ch) = ch_opt {
        if ch >= ' ' && runtime.todo_input.len() < 120 {
            runtime.todo_input.push(ch);
            return Some(false);
        }
    }
    None
}

fn post_reload(dock_hwnd: HWND) {
    if !dock_hwnd.0.is_null() {
        unsafe {
            let _ = PostMessageW(Some(dock_hwnd), WM_APP_RELOAD_CONFIG, WPARAM(0), LPARAM(0));
        }
    }
}

pub struct DesktopWidgetsController {
    windows: HashMap<String, Box<StandaloneWidgetWindow>>,
}

impl Default for DesktopWidgetsController {
    fn default() -> Self {
        Self::new()
    }
}

/// Encuentra la ventana de aplicación normal visible más baja por encima del escritorio
/// (exactamente igual que `desktop_widgets.py::find_lowest_app_above_desktop`).
/// En Windows 11, usar `HWND_BOTTOM` esconde los widgets detrás de `Progman`/`WorkerW`.
fn find_lowest_normal_app_above_desktop(exclude: &HashSet<isize>) -> Option<HWND> {
    let mut lowest: Option<HWND> = None;
    let mut cur = unsafe { GetTopWindow(None) }.ok()?;
    let mut steps = 0usize;
    while !cur.0.is_null() && steps < 512 {
        steps += 1;
        let raw = cur.0 as isize;
        if !exclude.contains(&raw) && unsafe { IsWindowVisible(cur) }.as_bool() {
            let mut buf = [0u16; 64];
            let n = unsafe { GetClassNameW(cur, &mut buf) };
            let cls = String::from_utf16_lossy(&buf[..n.max(0) as usize]);
            if cls == "Progman" {
                break;
            }
            if cls == "WorkerW" {
                let has_dv = unsafe {
                    FindWindowExW(Some(cur), None, w!("SHELLDLL_DefView"), PCWSTR::null())
                }
                .map(|h| !h.0.is_null())
                .unwrap_or(false);
                if has_dv {
                    break;
                }
            } else if !cls.starts_with("Alioth")
                && cls != "Shell_TrayWnd"
                && cls != "Shell_SecondaryTrayWnd"
                && cls != "Windows.UI.Core.CoreWindow"
                && !unsafe { IsIconic(cur) }.as_bool()
            {
                let ex = unsafe { GetWindowLongW(cur, GWL_EXSTYLE) } as u32;
                let is_tool = (ex & WS_EX_TOOLWINDOW.0) != 0;
                let is_top = (ex & WS_EX_TOPMOST.0) != 0;
                if !is_tool && !is_top {
                    lowest = Some(cur);
                }
            }
        }
        cur = match unsafe { GetWindow(cur, GW_HWNDNEXT) } {
            Ok(next) => next,
            Err(_) => break,
        };
    }
    lowest
}

fn apply_widget_zorder(
    hwnd: HWND,
    pinned_to_desktop: bool,
    force_lift: bool,
    dock_hwnd: HWND,
    exclude: &HashSet<isize>,
) {
    if hwnd.0.is_null() {
        return;
    }
    unsafe {
        if force_lift {
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            if !dock_hwnd.0.is_null() {
                let _ = SetWindowPos(
                    hwnd,
                    Some(dock_hwnd),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
            return;
        }
        if !pinned_to_desktop {
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            return;
        }
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_NOTOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
        let anchor = find_lowest_normal_app_above_desktop(exclude).unwrap_or(HWND_TOP);
        let _ = SetWindowPos(
            hwnd,
            Some(anchor),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }
}

impl DesktopWidgetsController {
    pub fn new() -> Self {
        Self {
            windows: HashMap::new(),
        }
    }

    pub fn dismiss_all(&mut self) {
        self.windows.clear();
    }

    /// Re-aplica el Z-order correcto de escritorio (encima de Progman/WorkerW, debajo de apps).
    pub fn refresh_zorder(&mut self, lift_active: bool, dock_hwnd: HWND) {
        let mut excl: HashSet<isize> = self.windows.values().map(|w| w.hwnd.0 as isize).collect();
        if !dock_hwnd.0.is_null() {
            excl.insert(dock_hwnd.0 as isize);
        }
        for win in self.windows.values() {
            apply_widget_zorder(
                win.hwnd,
                win.pinned_to_desktop,
                lift_active && win.pinned_to_desktop,
                dock_hwnd,
                &excl,
            );
        }
    }

    /// Eleva temporalmente los widgets fijados al escritorio justo debajo de la Dockbar
    /// cuando ésta se revela (si `general.show_widgets_on_dock_hover == true`) y los devuelve
    /// sobre el escritorio (debajo de apps abiertas) al ocultarse.
    pub fn set_dock_lift(&mut self, active: bool, dock_hwnd: HWND) {
        self.refresh_zorder(active, dock_hwnd);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn sync(
        &mut self,
        gfx: &GfxContext,
        cfg: &Config,
        dock_hwnd: HWND,
        config_path: &Path,
        hosted_in_panels: &HashSet<String>,
        runtime: &mut SharedWidgetRuntime,
        y_offset: i32,
        log: &mut dyn FnMut(&str),
    ) {
        runtime.dock_hwnd = dock_hwnd;
        if !runtime.alerts.is_loaded() {
            runtime.alerts.load_from_config(cfg);
        }
        let root = cfg.raw_data();
        for id in WIDGET_IDS {
            let wobj = root.get("widgets").and_then(|w| w.get(id));
            let enabled = wobj
                .and_then(|o| o.get("enabled"))
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            if !enabled || hosted_in_panels.contains(id) {
                self.windows.remove(id);
                continue;
            }

            let raw_x = wobj
                .and_then(|o| o.get("x"))
                .and_then(|v| v.as_i64())
                .unwrap_or(80) as i32;
            let raw_y = wobj
                .and_then(|o| o.get("y"))
                .and_then(|v| v.as_i64())
                .unwrap_or(80) as i32;
            let locked = wobj
                .and_then(|o| o.get("lock_position"))
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let pinned_to_desktop = wobj
                .and_then(|o| o.get("pinned_to_desktop"))
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            let (nat_w, nat_h) = widget_natural_size(cfg, id, None);
            let w = nat_w.round() as i32;
            let h = nat_h.round() as i32;
            let (x, y) = clamp_widget_pos(raw_x, raw_y, w, h, y_offset);

            if let Some(win) = self.windows.get_mut(id) {
                win.sync_props(gfx, cfg, x, y, w, h, locked, pinned_to_desktop, log);
            } else {
                match StandaloneWidgetWindow::create(
                    gfx,
                    cfg,
                    dock_hwnd,
                    config_path.to_path_buf(),
                    id.to_string(),
                    runtime as *mut SharedWidgetRuntime,
                    x,
                    y,
                    w,
                    h,
                    locked,
                    pinned_to_desktop,
                    y_offset,
                    log,
                ) {
                    Ok(win) => {
                        self.windows.insert(id.to_string(), win);
                    }
                    Err(e) => {
                        log(&format!("[WIDGET:{id}] Error creando ventana: {e}"));
                    }
                }
            }
        }
    }
}

fn clamp_widget_pos(raw_x: i32, raw_y: i32, w: i32, h: i32, y_offset: i32) -> (i32, i32) {
    if y_offset >= 1500 {
        return (raw_x.clamp(0, 1200), raw_y.clamp(0, 600) + y_offset);
    }
    let pt = POINT {
        x: raw_x + w / 2,
        y: raw_y + h / 2,
    };
    let hmon = unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST) };
    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let _ = unsafe { GetMonitorInfoW(hmon, &mut mi) };
    let work = mi.rcWork;
    let x = raw_x.clamp(work.left, (work.right - w).max(work.left));
    let y = raw_y.clamp(work.top, (work.bottom - h).max(work.top));
    (x, y)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ResizeEdge {
    None,
    North,
    South,
    East,
    West,
    NorthEast,
    NorthWest,
    SouthEast,
    SouthWest,
}

struct StandaloneWidgetWindow {
    hwnd: HWND,
    dock_hwnd: HWND,
    gfx: *const GfxContext,
    config_path: PathBuf,
    cfg: Config,
    id: String,
    runtime: *mut SharedWidgetRuntime,
    surface: WindowSurface,
    brush: ID2D1SolidColorBrush,
    stroke: ID2D1StrokeStyle,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    full_h: i32,
    locked: bool,
    pinned_to_desktop: bool,
    hover_expanded: bool,
    y_offset: i32,
    dragging: bool,
    resizing: ResizeEdge,
    hover_edge: ResizeEdge,
    drag_start_cursor: POINT,
    drag_start_win: (i32, i32),
    resize_start_size: (i32, i32),
    timer_ms: u32,
}

impl Drop for StandaloneWidgetWindow {
    fn drop(&mut self) {
        if !self.hwnd.0.is_null() {
            unsafe {
                if self.timer_ms > 0 {
                    let _ = KillTimer(Some(self.hwnd), TIMER_WIDGET_ID);
                }
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

impl StandaloneWidgetWindow {
    #[allow(clippy::too_many_arguments)]
    fn create(
        gfx: &GfxContext,
        cfg: &Config,
        dock_hwnd: HWND,
        config_path: PathBuf,
        id: String,
        runtime: *mut SharedWidgetRuntime,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        locked: bool,
        pinned_to_desktop: bool,
        y_offset: i32,
        log: &mut dyn FnMut(&str),
    ) -> Result<Box<Self>, String> {
        ensure_widget_class()?;
        let hinst =
            unsafe { GetModuleHandleW(None) }.map_err(|e| format!("GetModuleHandleW: {e}"))?;
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP,
                WIDGET_CLASS,
                w!("Alioth Widget"),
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
        .map_err(|e| format!("CreateWindowExW(widget): {e}"))?;

        if id == "quick_access" {
            unsafe {
                DragAcceptFiles(hwnd, true);
            }
        }

        let surface = gfx.create_window_surface(hwnd, w as u32, h as u32)?;
        let brush = unsafe {
            surface.d2d_ctx.CreateSolidColorBrush(
                &windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: 1.0,
                },
                None,
            )
        }
        .map_err(|e| format!("CreateSolidColorBrush(widget): {e}"))?;
        let stroke = gfx.create_round_stroke_style()?;

        let mut win = Box::new(Self {
            hwnd,
            dock_hwnd,
            gfx: gfx as *const GfxContext,
            config_path,
            cfg: cfg.clone(),
            id,
            runtime,
            surface,
            brush,
            stroke,
            x,
            y,
            w,
            h,
            full_h: h,
            locked,
            pinned_to_desktop,
            hover_expanded: false,
            y_offset,
            dragging: false,
            resizing: ResizeEdge::None,
            hover_edge: ResizeEdge::None,
            drag_start_cursor: POINT::default(),
            drag_start_win: (x, y),
            resize_start_size: (w, h),
            timer_ms: 0,
        });
        let ptr = (&mut *win as *mut Self) as isize;
        let mut excl = HashSet::new();
        excl.insert(hwnd.0 as isize);
        if !dock_hwnd.0.is_null() {
            excl.insert(dock_hwnd.0 as isize);
        }
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr);
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        apply_widget_zorder(hwnd, pinned_to_desktop, false, dock_hwnd, &excl);
        win.apply_blur();
        win.refresh_timer();
        win.render(log);
        Ok(win)
    }

    fn apply_blur(&self) {
        let dpi = system_dpi_scale();
        let wobj = self
            .cfg
            .raw_data()
            .get("widgets")
            .and_then(|w| w.get(&self.id));
        let style = wobj
            .and_then(|o| o.get("widget_style"))
            .and_then(|v| v.as_str())
            .unwrap_or("cristal");
        let op = wobj
            .and_then(|o| o.get("opacity"))
            .and_then(|v| v.as_f64())
            .unwrap_or(0.88) as f32;
        let spec = surface_style_spec(style, false);
        let enable = spec.wants_blur && op > 0.02;
        let rad = (spec.radius * dpi).round() as i32;
        set_native_blur(self.hwnd, enable, Some((self.w, self.h, rad)));
    }

    fn is_minimized(&self) -> bool {
        self.cfg
            .raw_data()
            .get("widgets")
            .and_then(|w| w.get(&self.id))
            .and_then(|o| o.get("minimized"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
    }

    fn auto_collapse(&self) -> bool {
        self.cfg
            .raw_data()
            .get("widgets")
            .and_then(|w| w.get(&self.id))
            .and_then(|o| o.get("auto_collapse"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
    }

    fn effective_minimized(&self) -> bool {
        self.is_minimized() || (self.auto_collapse() && !self.hover_expanded)
    }

    fn apply_auto_collapse_height(&mut self, log: &mut dyn FnMut(&str)) {
        let dpi = system_dpi_scale();
        let want_h = if self.effective_minimized() {
            (40.0 * dpi).round() as i32
        } else {
            self.full_h
        };
        if want_h != self.h {
            self.h = want_h;
            unsafe {
                let _ = SetWindowPos(
                    self.hwnd,
                    None,
                    0,
                    0,
                    self.w,
                    self.h,
                    SWP_NOMOVE | SWP_NOACTIVATE,
                );
                let gfx = &*self.gfx;
                let _ = gfx.resize_surface(&self.surface, self.w as u32, self.h as u32);
            }
            self.apply_blur();
            self.render(log);
        }
    }

    fn hit_resize_edge(&self, x: f32, y: f32) -> ResizeEdge {
        if self.locked || self.effective_minimized() {
            return ResizeEdge::None;
        }
        let m = 9.0 * system_dpi_scale();
        let wf = self.w as f32;
        let hf = self.h as f32;
        let on_l = x >= 0.0 && x <= m;
        let on_r = x >= wf - m && x <= wf;
        let on_t = y >= 0.0 && y <= m;
        let on_b = y >= hf - m && y <= hf;
        match (on_l, on_r, on_t, on_b) {
            (true, _, true, _) => ResizeEdge::NorthWest,
            (_, true, true, _) => ResizeEdge::NorthEast,
            (true, _, _, true) => ResizeEdge::SouthWest,
            (_, true, _, true) => ResizeEdge::SouthEast,
            (true, _, _, _) => ResizeEdge::West,
            (_, true, _, _) => ResizeEdge::East,
            (_, _, true, _) => ResizeEdge::North,
            (_, _, _, true) => ResizeEdge::South,
            _ => ResizeEdge::None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn sync_props(
        &mut self,
        gfx: &GfxContext,
        cfg: &Config,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        locked: bool,
        pinned_to_desktop: bool,
        log: &mut dyn FnMut(&str),
    ) {
        self.cfg = cfg.clone();
        self.locked = locked;
        self.pinned_to_desktop = pinned_to_desktop;
        self.full_h = h;
        let eff_h = if self.effective_minimized() {
            (40.0 * system_dpi_scale()).round() as i32
        } else {
            h
        };
        let bounds_changed = x != self.x || y != self.y || w != self.w || eff_h != self.h;
        let size_changed = w != self.w || eff_h != self.h;
        self.x = x;
        self.y = y;
        self.w = w;
        self.h = eff_h;
        if bounds_changed && !self.dragging && self.resizing == ResizeEdge::None {
            unsafe {
                let _ = SetWindowPos(self.hwnd, None, x, y, w, eff_h, SWP_NOACTIVATE);
            }
            let mut excl = HashSet::new();
            excl.insert(self.hwnd.0 as isize);
            if !self.dock_hwnd.0.is_null() {
                excl.insert(self.dock_hwnd.0 as isize);
            }
            apply_widget_zorder(self.hwnd, pinned_to_desktop, false, self.dock_hwnd, &excl);
        }
        if size_changed {
            let _ = gfx.resize_surface(&self.surface, w as u32, eff_h as u32);
        }
        self.apply_blur();
        self.refresh_timer();
        self.render(log);
    }

    fn desired_timer_ms(&self) -> u32 {
        let wobj = self
            .cfg
            .raw_data()
            .get("widgets")
            .and_then(|w| w.get(&self.id));
        match self.id.as_str() {
            "clock" | "world_clock" => {
                let sec = wobj
                    .and_then(|o| o.get("show_seconds"))
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                if sec {
                    1000
                } else {
                    15000
                }
            }
            "battery" => 30000,
            "weather" => 60000,
            "system_monitor" => {
                let s = wobj
                    .and_then(|o| o.get("update_interval_sec"))
                    .and_then(|v| v.as_u64())
                    .unwrap_or(2)
                    .clamp(1, 30);
                (s * 1000) as u32
            }
            "stopwatch" => {
                let rt = unsafe { &*self.runtime };
                if rt.sw_running {
                    100
                } else if rt.alerts.has_active_schedules() {
                    500
                } else {
                    0
                }
            }
            "todo_list" => {
                let rt = unsafe { &*self.runtime };
                if rt.todo_hover_task_id.is_some() || rt.todo_drag_task_id.is_some() {
                    75
                } else {
                    0
                }
            }
            _ => 0,
        }
    }

    fn refresh_timer(&mut self) {
        let want = self.desired_timer_ms();
        if want != self.timer_ms {
            unsafe {
                if self.timer_ms > 0 {
                    let _ = KillTimer(Some(self.hwnd), TIMER_WIDGET_ID);
                }
                if want > 0 {
                    let _ = SetTimer(Some(self.hwnd), TIMER_WIDGET_ID, want, None);
                }
            }
            self.timer_ms = want;
        }
    }

    fn render(&mut self, log: &mut dyn FnMut(&str)) {
        self.surface.begin_draw();
        let rect = D2D_RECT_F {
            left: 1.0,
            top: 1.0,
            right: (self.w as f32) - 1.0,
            bottom: (self.h as f32) - 1.0,
        };
        unsafe {
            let gfx = &*self.gfx;
            let rt = &mut *self.runtime;
            draw_widget_card(
                &self.surface.d2d_ctx,
                gfx,
                &self.brush,
                &self.stroke,
                &self.cfg,
                &self.id,
                rect,
                rt,
                None,
                log,
            );
        }
        let _ = self.surface.end_draw_and_present();
    }

    fn open_context_menu(&mut self, pt: POINT) {
        let rt = unsafe { &mut *self.runtime };
        let _ = open_widget_common_menu(
            unsafe { &*self.gfx },
            self.hwnd,
            &self.cfg,
            &self.config_path,
            &self.id,
            None,
            pt,
            rt,
            self.dock_hwnd,
        );
    }
}

fn ensure_widget_class() -> Result<(), String> {
    static CLASS_INIT: OnceLock<Result<(), String>> = OnceLock::new();
    CLASS_INIT
        .get_or_init(|| {
            let hinst =
                unsafe { GetModuleHandleW(None) }.map_err(|e| format!("GetModuleHandleW: {e}"))?;
            let cursor =
                unsafe { LoadCursorW(None, IDC_ARROW) }.map_err(|e| format!("LoadCursorW: {e}"))?;
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(widget_wndproc),
                hInstance: hinst.into(),
                hIcon: HICON::default(),
                hCursor: cursor,
                lpszClassName: WIDGET_CLASS,
                ..Default::default()
            };
            let atom = unsafe { RegisterClassExW(&wc) };
            if atom == 0 {
                return Err("RegisterClassExW(AliothWidgetWnd) falló".to_string());
            }
            Ok(())
        })
        .clone()
}

unsafe extern "system" fn widget_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut StandaloneWidgetWindow;
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let st = unsafe { &mut *ptr };
    let mut noop = |_m: &str| {};

    match msg {
        WM_PAINT => {
            let _ = unsafe { ValidateRect(Some(hwnd), None) };
            st.render(&mut noop);
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_WIDGET_ID {
                let rt = unsafe { &mut *st.runtime };
                if st.id == "system_monitor" {
                    rt.stats = rt.stats_sampler.sample();
                    rt.last_stats_at = Some(Instant::now());
                    st.render(&mut noop);
                } else if st.id == "todo_list" {
                    let lmb_down = (unsafe { GetAsyncKeyState(0x01) } as u16 & 0x8000) != 0;
                    if !lmb_down && rt.todo_drag_task_id.is_some() {
                        rt.todo_drag_task_id = None;
                        rt.todo_drag_active = false;
                        rt.todo_drag_target_slot = None;
                        st.render(&mut noop);
                    }
                    unsafe { sync_todo_tooltip(&*st.gfx, &st.cfg, rt) };
                    st.refresh_timer();
                } else {
                    st.render(&mut noop);
                }
            }
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_SETCURSOR => {
            let edge = if st.resizing != ResizeEdge::None {
                st.resizing
            } else {
                st.hover_edge
            };
            let cursor_id = match edge {
                ResizeEdge::East | ResizeEdge::West => IDC_SIZEWE,
                ResizeEdge::North | ResizeEdge::South => IDC_SIZENS,
                ResizeEdge::NorthWest | ResizeEdge::SouthEast => IDC_SIZENWSE,
                ResizeEdge::NorthEast | ResizeEdge::SouthWest => IDC_SIZENESW,
                ResizeEdge::None => {
                    if st.id == "todo_list" {
                        let rt = unsafe { &*st.runtime };
                        if rt.todo_drag_active {
                            IDC_SIZENS
                        } else if rt.todo_hover_zone.is_some() {
                            IDC_HAND
                        } else {
                            IDC_ARROW
                        }
                    } else if st.id == "desktop_minidock" {
                        let rt = unsafe { &*st.runtime };
                        if rt.minidock_hover_idx.is_some() {
                            IDC_HAND
                        } else {
                            IDC_ARROW
                        }
                    } else {
                        IDC_ARROW
                    }
                }
            };
            if let Ok(cur) = unsafe { LoadCursorW(None, cursor_id) } {
                unsafe {
                    SetCursor(Some(cur));
                }
                return windows::Win32::Foundation::LRESULT(1);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) as u16) as i16;
            let lines = i32::from(delta) / 120;
            if lines != 0
                && unsafe { handle_widget_wheel(&st.cfg, &st.id, lines, &mut *st.runtime) }
            {
                st.render(&mut noop);
            }
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let dpi = system_dpi_scale();
            let rect = D2D_RECT_F {
                left: 1.0,
                top: 1.0,
                right: (st.w as f32) - 1.0,
                bottom: (st.h as f32) - 1.0,
            };
            // Botón minimizar/restaurar en esquina superior derecha
            if pt_in(x, y, minimize_btn_rect(rect, dpi)) {
                let next_min = !st.is_minimized();
                let id = st.id.clone();
                if Config::mutate_file(&st.config_path, |root| {
                    root["widgets"][&id]["minimized"] = json!(next_min);
                    Ok(())
                })
                .is_ok()
                {
                    post_reload(st.dock_hwnd);
                }
                return windows::Win32::Foundation::LRESULT(0);
            }
            // Redimensionado por los 8 bordes y esquinas
            let edge = st.hit_resize_edge(x, y);
            if edge != ResizeEdge::None {
                let mut cur = POINT::default();
                let _ = unsafe { GetCursorPos(&mut cur) };
                st.resizing = edge;
                st.drag_start_cursor = cur;
                st.drag_start_win = (st.x, st.y);
                st.resize_start_size = (st.w, st.h);
                unsafe {
                    SetCapture(hwnd);
                }
                return windows::Win32::Foundation::LRESULT(0);
            }
            if !st.effective_minimized() {
                let mut cur_pt = POINT::default();
                let _ = unsafe { GetCursorPos(&mut cur_pt) };
                let outcome = unsafe {
                    handle_widget_click(
                        &*st.gfx,
                        hwnd,
                        &st.cfg,
                        &st.config_path,
                        &st.id,
                        rect,
                        x,
                        y,
                        cur_pt,
                        &mut *st.runtime,
                        st.dock_hwnd,
                        None,
                        &mut noop,
                    )
                };
                if st.id == "todo_list" && unsafe { (*st.runtime).todo_drag_task_id.is_some() } {
                    unsafe {
                        SetCapture(hwnd);
                    }
                }
                match outcome {
                    WidgetClickOutcome::FocusTyping => {
                        unsafe {
                            let _ = SetForegroundWindow(hwnd);
                        }
                        st.refresh_timer();
                        st.render(&mut noop);
                        return windows::Win32::Foundation::LRESULT(0);
                    }
                    WidgetClickOutcome::Repaint => {
                        st.refresh_timer();
                        st.render(&mut noop);
                        return windows::Win32::Foundation::LRESULT(0);
                    }
                    WidgetClickOutcome::ReloadConfig => {
                        return windows::Win32::Foundation::LRESULT(0);
                    }
                    WidgetClickOutcome::None => {}
                }
            }
            if !st.locked {
                let mut cur = POINT::default();
                let _ = unsafe { GetCursorPos(&mut cur) };
                st.dragging = true;
                st.drag_start_cursor = cur;
                st.drag_start_win = (st.x, st.y);
                unsafe {
                    SetCapture(hwnd);
                }
            }
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_MOUSEMOVE => {
            if st.resizing != ResizeEdge::None {
                let mut cur = POINT::default();
                let _ = unsafe { GetCursorPos(&mut cur) };
                let dx = cur.x - st.drag_start_cursor.x;
                let dy = cur.y - st.drag_start_cursor.y;
                let dpi = system_dpi_scale();
                let min_w = (150.0 * dpi).round() as i32;
                let min_h = (76.0 * dpi).round() as i32;
                let (mut nx, mut ny, mut nw, mut nh) = (
                    st.drag_start_win.0,
                    st.drag_start_win.1,
                    st.resize_start_size.0,
                    st.resize_start_size.1,
                );
                match st.resizing {
                    ResizeEdge::East | ResizeEdge::NorthEast | ResizeEdge::SouthEast => {
                        nw = (st.resize_start_size.0 + dx).clamp(min_w, 1200);
                    }
                    ResizeEdge::West | ResizeEdge::NorthWest | ResizeEdge::SouthWest => {
                        let cand_w = (st.resize_start_size.0 - dx).clamp(min_w, 1200);
                        nx = st.drag_start_win.0 + (st.resize_start_size.0 - cand_w);
                        nw = cand_w;
                    }
                    _ => {}
                }
                match st.resizing {
                    ResizeEdge::South | ResizeEdge::SouthEast | ResizeEdge::SouthWest => {
                        nh = (st.resize_start_size.1 + dy).clamp(min_h, 900);
                    }
                    ResizeEdge::North | ResizeEdge::NorthEast | ResizeEdge::NorthWest => {
                        let cand_h = (st.resize_start_size.1 - dy).clamp(min_h, 900);
                        ny = st.drag_start_win.1 + (st.resize_start_size.1 - cand_h);
                        nh = cand_h;
                    }
                    _ => {}
                }
                if nx != st.x || ny != st.y || nw != st.w || nh != st.h {
                    let size_changed = nw != st.w || nh != st.h;
                    st.x = nx;
                    st.y = ny;
                    st.w = nw;
                    st.h = nh;
                    st.full_h = nh;
                    unsafe {
                        let _ = SetWindowPos(hwnd, None, nx, ny, nw, nh, SWP_NOACTIVATE);
                        if size_changed {
                            let gfx = &*st.gfx;
                            let _ = gfx.resize_surface(&st.surface, nw as u32, nh as u32);
                        }
                    }
                    st.apply_blur();
                    st.render(&mut noop);
                }
            } else if st.dragging {
                let mut cur = POINT::default();
                let _ = unsafe { GetCursorPos(&mut cur) };
                let nx = st.drag_start_win.0 + (cur.x - st.drag_start_cursor.x);
                let ny = st.drag_start_win.1 + (cur.y - st.drag_start_cursor.y);
                st.x = nx;
                st.y = ny;
                unsafe {
                    let _ = SetWindowPos(hwnd, None, nx, ny, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);
                }
            } else {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                let _ = unsafe { TrackMouseEvent(&mut tme) };
                if st.auto_collapse() && !st.hover_expanded {
                    st.hover_expanded = true;
                    st.apply_auto_collapse_height(&mut noop);
                }
                let x = (lparam.0 & 0xFFFF) as i16 as f32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
                st.hover_edge = st.hit_resize_edge(x, y);
                if (st.id == "todo_list" || st.id == "desktop_minidock")
                    && !st.effective_minimized()
                {
                    let mut cur = POINT::default();
                    let _ = unsafe { GetCursorPos(&mut cur) };
                    let rect = D2D_RECT_F {
                        left: 1.0,
                        top: 1.0,
                        right: (st.w as f32) - 1.0,
                        bottom: (st.h as f32) - 1.0,
                    };
                    let mv = unsafe {
                        handle_widget_mousemove(
                            &st.cfg,
                            &st.id,
                            rect,
                            x,
                            y,
                            cur,
                            (st.x, st.y, st.x + st.w, st.y + st.h),
                            &mut *st.runtime,
                        )
                    };
                    st.refresh_timer();
                    if mv == WidgetMoveOutcome::Repaint {
                        st.render(&mut noop);
                    }
                }
            }
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_MOUSELEAVE => {
            st.hover_edge = ResizeEdge::None;
            if st.id == "todo_list" {
                let rt = unsafe { &mut *st.runtime };
                let had_zone = rt.todo_hover_zone.take().is_some();
                rt.hide_todo_tooltip();
                st.refresh_timer();
                if had_zone {
                    st.render(&mut noop);
                }
            } else if st.id == "desktop_minidock" {
                let rt = unsafe { &mut *st.runtime };
                if rt.minidock_hover_idx.take().is_some() {
                    st.render(&mut noop);
                }
            }
            if st.auto_collapse()
                && st.hover_expanded
                && !st.dragging
                && st.resizing == ResizeEdge::None
            {
                st.hover_expanded = false;
                st.apply_auto_collapse_height(&mut noop);
            }
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_LBUTTONUP | WM_CAPTURECHANGED => {
            if st.id == "todo_list" && unsafe { (*st.runtime).todo_drag_task_id.is_some() } {
                unsafe {
                    let _ = ReleaseCapture();
                }
                let rect = D2D_RECT_F {
                    left: 1.0,
                    top: 1.0,
                    right: (st.w as f32) - 1.0,
                    bottom: (st.h as f32) - 1.0,
                };
                if msg == WM_LBUTTONUP {
                    let outcome = unsafe {
                        handle_widget_lbuttonup(
                            &st.cfg,
                            &st.config_path,
                            &st.id,
                            rect,
                            &mut *st.runtime,
                            st.dock_hwnd,
                        )
                    };
                    st.refresh_timer();
                    match outcome {
                        WidgetClickOutcome::FocusTyping => {
                            unsafe {
                                let _ = SetForegroundWindow(hwnd);
                            }
                            st.render(&mut noop);
                        }
                        WidgetClickOutcome::Repaint => st.render(&mut noop),
                        WidgetClickOutcome::ReloadConfig | WidgetClickOutcome::None => {}
                    }
                } else {
                    let rt = unsafe { &mut *st.runtime };
                    rt.todo_drag_task_id = None;
                    rt.todo_drag_active = false;
                    rt.todo_drag_target_slot = None;
                    st.refresh_timer();
                    st.render(&mut noop);
                }
                return windows::Win32::Foundation::LRESULT(0);
            }
            if st.resizing != ResizeEdge::None {
                st.resizing = ResizeEdge::None;
                unsafe {
                    let _ = ReleaseCapture();
                }
                let id = st.id.clone();
                let sx = st.x;
                let sy = if st.y_offset >= 1500 {
                    st.y - st.y_offset
                } else {
                    st.y
                };
                let sw = st.w;
                let sh = st.h;
                if Config::mutate_file(&st.config_path, |root| {
                    root["widgets"][&id]["x"] = json!(sx);
                    root["widgets"][&id]["y"] = json!(sy);
                    root["widgets"][&id]["custom_w"] = json!(sw);
                    root["widgets"][&id]["custom_h"] = json!(sh);
                    Ok(())
                })
                .is_ok()
                {
                    post_reload(st.dock_hwnd);
                }
            } else if st.dragging {
                st.dragging = false;
                unsafe {
                    let _ = ReleaseCapture();
                }
                let save_y = if st.y_offset >= 1500 {
                    st.y - st.y_offset
                } else {
                    st.y
                };
                let id = st.id.clone();
                let sx = st.x;
                if Config::mutate_file(&st.config_path, |root| {
                    root["widgets"][&id]["x"] = json!(sx);
                    root["widgets"][&id]["y"] = json!(save_y);
                    Ok(())
                })
                .is_ok()
                {
                    post_reload(st.dock_hwnd);
                }
            }
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_RBUTTONUP => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let mut pt = POINT::default();
            let _ = unsafe { GetCursorPos(&mut pt) };
            let rect = D2D_RECT_F {
                left: 1.0,
                top: 1.0,
                right: (st.w as f32) - 1.0,
                bottom: (st.h as f32) - 1.0,
            };
            if !st.effective_minimized() {
                if let Some(outcome) = unsafe {
                    handle_widget_right_click(
                        &*st.gfx,
                        hwnd,
                        &st.cfg,
                        &st.config_path,
                        &st.id,
                        rect,
                        x,
                        y,
                        pt,
                        &mut *st.runtime,
                        st.dock_hwnd,
                        None,
                        &mut noop,
                    )
                } {
                    if outcome == WidgetClickOutcome::FocusTyping {
                        unsafe {
                            let _ = SetForegroundWindow(hwnd);
                        }
                        st.render(&mut noop);
                    } else if outcome == WidgetClickOutcome::Repaint {
                        st.render(&mut noop);
                    }
                    return windows::Win32::Foundation::LRESULT(0);
                }
            }
            st.open_context_menu(pt);
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_DROPFILES => {
            if st.id == "quick_access" {
                let hdrop = HDROP(wparam.0 as *mut std::ffi::c_void);
                let count = unsafe { DragQueryFileW(hdrop, 0xFFFF_FFFF, None) };
                let mut added_any = false;
                for idx in 0..count {
                    let needed = unsafe { DragQueryFileW(hdrop, idx, None) };
                    if needed > 0 {
                        let mut buf = vec![0u16; (needed as usize) + 2];
                        let got = unsafe { DragQueryFileW(hdrop, idx, Some(&mut buf)) };
                        if got > 0 {
                            let target = String::from_utf16_lossy(&buf[..got as usize]);
                            let name = Path::new(&target)
                                .file_stem()
                                .and_then(|s| s.to_str())
                                .unwrap_or("Acceso")
                                .to_string();
                            let _ = Config::mutate_file(&st.config_path, |root| {
                                let entry = json!({
                                    "id": format!("qa_{idx}_{}", name.len()),
                                    "name": name,
                                    "target": target,
                                    "type": "app",
                                    "icon_path": ""
                                });
                                if let Some(arr) = root
                                    .pointer_mut("/widgets/quick_access/items")
                                    .and_then(|v| v.as_array_mut())
                                {
                                    arr.push(entry);
                                } else {
                                    root["widgets"]["quick_access"]["items"] = json!([entry]);
                                }
                                added_any = true;
                                Ok(())
                            });
                        }
                    }
                }
                unsafe { DragFinish(hdrop) };
                if added_any {
                    post_reload(st.dock_hwnd);
                }
            }
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            if st.id == "todo_list" {
                if let Some(reloaded) = unsafe {
                    handle_todo_typing(
                        &st.config_path,
                        None,
                        Some(vk),
                        &mut *st.runtime,
                        st.dock_hwnd,
                    )
                } {
                    if !reloaded {
                        st.render(&mut noop);
                    }
                    return windows::Win32::Foundation::LRESULT(0);
                }
            } else if st.id == "notes" {
                if let Some(reloaded) = unsafe {
                    handle_notes_typing(
                        &st.config_path,
                        None,
                        Some(vk),
                        &mut *st.runtime,
                        st.dock_hwnd,
                    )
                } {
                    if !reloaded {
                        st.render(&mut noop);
                    }
                    return windows::Win32::Foundation::LRESULT(0);
                }
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_CHAR => {
            if st.id == "todo_list" {
                if let Some(ch) = char::from_u32(wparam.0 as u32) {
                    if let Some(reloaded) = unsafe {
                        handle_todo_typing(
                            &st.config_path,
                            Some(ch),
                            None,
                            &mut *st.runtime,
                            st.dock_hwnd,
                        )
                    } {
                        if !reloaded {
                            st.render(&mut noop);
                        }
                        return windows::Win32::Foundation::LRESULT(0);
                    }
                }
            } else if st.id == "notes" {
                if let Some(ch) = char::from_u32(wparam.0 as u32) {
                    if let Some(reloaded) = unsafe {
                        handle_notes_typing(
                            &st.config_path,
                            Some(ch),
                            None,
                            &mut *st.runtime,
                            st.dock_hwnd,
                        )
                    } {
                        if !reloaded {
                            st.render(&mut noop);
                        }
                        return windows::Win32::Foundation::LRESULT(0);
                    }
                }
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_ACTIVATE => {
            let state = (wparam.0 & 0xFFFF) as u32;
            if state == 0 && !crate::menu::is_menu_active() {
                let rt = unsafe { &mut *st.runtime };
                rt.hide_todo_tooltip();
                if rt.has_active_inline_edit()
                    && !commit_all_inline_edits(&st.config_path, rt, st.dock_hwnd)
                {
                    st.render(&mut noop);
                }
                st.refresh_timer();
            }
            windows::Win32::Foundation::LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_card_layout_distinguishes_list_and_grid_even_for_one_note() {
        let (_, cols_l, _, h_l) = notes_card_layout("list", 1, 320.0, 400.0, 1.0);
        let (_, cols_g, _, h_g) = notes_card_layout("grid", 1, 320.0, 400.0, 1.0);
        assert_eq!(cols_l, 1);
        assert_eq!(cols_g, 1);
        assert!(
            h_l < h_g,
            "list card ({h_l}) should be more compact than grid ({h_g})"
        );
        let (is_g2, cols_g2, _, _) = notes_card_layout("grid", 3, 320.0, 400.0, 1.0);
        assert!(is_g2);
        assert_eq!(cols_g2, 2);
    }

    #[test]
    fn todo_notebook_label_preserves_full_short_names_and_truncates_long_ones() {
        let nb = TodoNotebookTab {
            id: "nb_4".to_string(),
            name: "Ideas Rápidas".to_string(),
            color_rgb: (245, 158, 11),
            pending_count: 0,
        };
        assert_eq!(todo_notebook_label(&nb), "Ideas Rápidas");
        let nb_long = TodoNotebookTab {
            id: "nb_x".to_string(),
            name: "Pendientes Clínicos Urgentes Extra".to_string(),
            color_rgb: (239, 68, 68),
            pending_count: 3,
        };
        let lbl = todo_notebook_label(&nb_long);
        assert!(lbl.ends_with("… (3)"));
    }

    #[test]
    fn cpu_delta_computes_expected_percentage() {
        // total delta = 1000, idle delta = 250 -> 75% busy
        let pct = compute_cpu_delta((100, 200, 300), (350, 700, 800));
        assert!((pct - 75.0).abs() < 0.01);
        assert_eq!(compute_cpu_delta((10, 20, 30), (10, 20, 30)), 0.0);
    }

    #[test]
    fn utc_offset_wraps_across_midnight_cleanly() {
        let (tm, day) = format_utc_with_offset(2, 15, 0, -360, true, false);
        assert_eq!(tm, "20:15");
        assert!(day.starts_with("Ayer"));

        let (tm2, day2) = format_utc_with_offset(20, 30, 5, 540, false, true);
        assert_eq!(tm2, "05:30:05 AM");
        assert!(day2.starts_with("Mañana"));
    }

    #[test]
    fn stopwatch_format_works_for_minutes_and_hours() {
        assert_eq!(format_stopwatch_ms(65_400), "01:05.4");
        assert_eq!(format_stopwatch_ms(3_661_200), "01:01:01.2");
    }

    #[test]
    fn todo_wrap_lines_preserves_words_and_ellipsizes_overflow() {
        let lines = todo_wrap_lines("Crear portal medico completo con recetas digitales", 16, 2);
        assert_eq!(lines.len(), 2);
        assert!(lines[1].ends_with('…'));
    }

    #[test]
    fn reorder_visible_slot_moves_item_among_visible_subset() {
        #[derive(Debug, PartialEq)]
        struct Item(&'static str);
        let mut arr = vec![Item("done1"), Item("t1"), Item("t2"), Item("t3")];
        let visible = vec!["t1".to_string(), "t2".to_string(), "t3".to_string()];
        // Move t1 down to slot 3 (after t3)
        assert!(reorder_visible_slot(&mut arr, |x| x.0, "t1", &visible, 3));
        let ids: Vec<&str> = arr.iter().map(|x| x.0).collect();
        assert_eq!(ids, vec!["done1", "t2", "t3", "t1"]);
        // Move t3 up to slot 0 (before t2)
        let vis2 = vec!["t2".to_string(), "t3".to_string(), "t1".to_string()];
        assert!(reorder_visible_slot(&mut arr, |x| x.0, "t3", &vis2, 0));
        let ids2: Vec<&str> = arr.iter().map(|x| x.0).collect();
        assert_eq!(ids2, vec!["done1", "t3", "t2", "t1"]);
    }

    #[test]
    fn notes_filter_respects_query_and_pinned_priority() {
        let wobj = json!({
            "active_category": "Todas",
            "notes": [
                {"id": "1", "title": "Normal", "content": "receta medica", "category": "General", "pinned": false},
                {"id": "2", "title": "Oculta", "content": "otra cosa", "category": "Trabajo", "pinned": false},
                {"id": "3", "title": "Importante", "content": "receta urgente", "category": "Trabajo", "pinned": true}
            ]
        });
        let idx = notes_filtered_indices(Some(&wobj), "receta");
        assert_eq!(idx, vec![2, 0]);
    }
}
