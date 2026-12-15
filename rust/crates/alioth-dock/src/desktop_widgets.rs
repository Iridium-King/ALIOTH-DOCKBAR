use crate::app_catalog::copy_text_to_clipboard;
use crate::clock::{draw_clock_in_ctx, normalize_clock_style, ClockStyleSpec};
use crate::effects::set_rgba;
use crate::gfx::{parse_hex_rgb, GfxContext, WindowSurface};
use crate::icon_extract;
use crate::icons::load_png_bitmap;
use crate::launch::shell_exec;
use crate::layout::RectF;
use crate::menu::{show_context_menu, MenuEntry};
use crate::settings_server::{self, WM_APP_RELOAD_CONFIG};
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
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_DRAW_TEXT_OPTIONS_CLIP,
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
use windows::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos, GetWindowLongPtrW, KillTimer,
    LoadCursorW, PostMessageW, RegisterClassExW, SetForegroundWindow, SetTimer, SetWindowLongPtrW,
    SetWindowPos, ShowWindow, CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, HICON, HWND_BOTTOM,
    HWND_NOTOPMOST, IDC_ARROW, SWP_NOACTIVATE, SWP_NOSIZE, SW_SHOWNOACTIVATE, WM_CHAR,
    WM_DROPFILES, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONUP,
    WM_TIMER, WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_POPUP,
};

const WIDGET_CLASS: PCWSTR = w!("AliothWidgetWnd");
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

pub struct SharedWidgetRuntime {
    pub sw_running: bool,
    pub sw_acc_ms: u64,
    pub sw_started_at: Option<Instant>,
    pub sw_laps: Vec<u64>,
    pub todo_input: String,
    pub todo_input_active: bool,
    pub todo_scroll: usize,
    pub note_copied_until: Option<Instant>,
    pub stats_sampler: SystemStatsSampler,
    pub stats: SystemStats,
    pub last_stats_at: Option<Instant>,
    pub icon_bitmaps: HashMap<String, ID2D1Bitmap1>,
    pub icon_failed: HashSet<String>,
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
            sw_running: false,
            sw_acc_ms: 0,
            sw_started_at: None,
            sw_laps: Vec::new(),
            todo_input: String::new(),
            todo_input_active: false,
            todo_scroll: 0,
            note_copied_until: None,
            stats_sampler: sampler,
            stats,
            last_stats_at: None,
            icon_bitmaps: HashMap::new(),
            icon_failed: HashSet::new(),
        }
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
}

pub fn widget_natural_size(cfg: &Config, id: &str, panel_inner_w: Option<f32>) -> (f32, f32) {
    let root = cfg.raw_data();
    let wobj = root.get("widgets").and_then(|w| w.get(id));
    let get_f = |k: &str, def: f64| -> f32 {
        wobj.and_then(|o| o.get(k))
            .and_then(|v| v.as_f64())
            .unwrap_or(def) as f32
    };

    let (nat_w, nat_h) = match id {
        "clock" => {
            let scale = get_f("size_scale", 1.0).clamp(0.5, 2.2);
            let cw = get_f("custom_w", 0.0);
            let ch = get_f("custom_h", 0.0);
            if panel_inner_w.is_none() && cw >= 120.0 && ch >= 80.0 {
                (cw.clamp(140.0, 900.0), ch.clamp(90.0, 520.0))
            } else {
                (
                    (320.0 * scale).clamp(200.0, 520.0),
                    (144.0 * scale).clamp(110.0, 260.0),
                )
            }
        }
        "battery" => (240.0, 96.0),
        "system_monitor" => (260.0, 128.0),
        "world_clock" => {
            let cnt = wobj
                .and_then(|o| o.get("cities"))
                .and_then(|v| v.as_array())
                .map(|a| a.len().clamp(1, 5))
                .unwrap_or(3);
            (280.0, 44.0 + (cnt as f32) * 34.0)
        }
        "stopwatch" => (256.0, 136.0),
        "weather" => {
            let compact = wobj
                .and_then(|o| o.get("compact"))
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            (272.0, if compact { 96.0 } else { 150.0 })
        }
        "todo_list" => {
            let cw = get_f("custom_w", 320.0).clamp(240.0, 560.0);
            let ch = get_f("custom_h", 340.0).clamp(210.0, 620.0);
            let tasks = todo_filtered_indices(cfg).len();
            let auto_h = (118.0 + (tasks.clamp(2, 9) as f32) * 30.0).clamp(190.0, 400.0);
            if panel_inner_w.is_some() {
                (cw, auto_h)
            } else {
                (cw, ch)
            }
        }
        "notes" => (296.0, 240.0),
        "quick_access" => {
            let cnt = wobj
                .and_then(|o| o.get("items"))
                .and_then(|v| v.as_array())
                .map(|a| a.len().max(1))
                .unwrap_or(2);
            let rows = cnt.div_ceil(4).clamp(1, 3);
            (280.0, 48.0 + (rows as f32) * 60.0)
        }
        "pwa_apps" => {
            let cnt = wobj
                .and_then(|o| o.get("apps"))
                .and_then(|v| v.as_array())
                .map(|a| a.len().max(1))
                .unwrap_or(3);
            let rows = cnt.div_ceil(3).clamp(1, 3);
            (276.0, 48.0 + (rows as f32) * 56.0)
        }
        "desktop_minidock" => (320.0, 74.0),
        _ => (260.0, 120.0),
    };

    if let Some(pw) = panel_inner_w {
        (pw.max(200.0), nat_h)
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
    opacity_override: Option<f32>,
    log: &mut dyn FnMut(&str),
) {
    let root = cfg.raw_data();
    let wobj = root.get("widgets").and_then(|w| w.get(id));
    let op = opacity_override
        .unwrap_or_else(|| {
            wobj.and_then(|o| o.get("opacity"))
                .and_then(|v| v.as_f64())
                .unwrap_or(0.88) as f32
        })
        .clamp(0.25, 1.0);
    let alpha = (op * 238.0).round() as u8;

    let card = D2D1_ROUNDED_RECT {
        rect,
        radiusX: 16.0,
        radiusY: 16.0,
    };
    set_rgba(brush, 20, 24, 34, alpha);
    unsafe {
        ctx.FillRoundedRectangle(&card, brush);
    }
    set_rgba(brush, 255, 255, 255, 38);
    unsafe {
        ctx.DrawRoundedRectangle(&card, brush, 1.0, Some(stroke));
    }

    unsafe {
        ctx.PushAxisAlignedClip(&rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
    }

    let pad = 12.0;
    let inner = D2D_RECT_F {
        left: rect.left + pad,
        top: rect.top + pad,
        right: rect.right - pad,
        bottom: rect.bottom - pad,
    };

    match id {
        "clock" => draw_clock_widget(ctx, gfx, brush, stroke, wobj, inner),
        "battery" => draw_battery_widget(ctx, gfx, brush, stroke, wobj, inner),
        "system_monitor" => {
            runtime.refresh_stats_if_needed(1200);
            draw_system_monitor_widget(ctx, gfx, brush, runtime.stats, inner);
        }
        "world_clock" => draw_world_clock_widget(ctx, gfx, brush, wobj, inner),
        "stopwatch" => draw_stopwatch_widget(ctx, gfx, brush, runtime, inner),
        "weather" => draw_weather_widget(ctx, gfx, brush, wobj, inner),
        "todo_list" => draw_todo_widget(ctx, gfx, brush, cfg, runtime, inner),
        "notes" => draw_notes_widget(ctx, gfx, brush, wobj, runtime, inner),
        "quick_access" => draw_quick_access_widget(ctx, gfx, brush, wobj, runtime, inner, log),
        "pwa_apps" => draw_pwa_widget(ctx, gfx, brush, wobj, inner),
        "desktop_minidock" => draw_minidock_widget(ctx, gfx, brush, cfg, runtime, inner, log),
        _ => {}
    }

    unsafe {
        ctx.PopAxisAlignedClip();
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
    let Ok(fmt) = gfx.create_text_format("Segoe UI", size, bold, false) else {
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

fn draw_clock_widget(
    ctx: &ID2D1DeviceContext,
    gfx: &GfxContext,
    brush: &ID2D1SolidColorBrush,
    stroke: &ID2D1StrokeStyle,
    wobj: Option<&Value>,
    inner: D2D_RECT_F,
) {
    let style_raw = wobj
        .and_then(|o| o.get("clock_style"))
        .and_then(|v| v.as_str())
        .unwrap_or("cristal");
    let clock_24h = wobj
        .and_then(|o| o.get("format_24h"))
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let show_seconds = wobj
        .and_then(|o| o.get("show_seconds"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let font_bold = wobj
        .and_then(|o| o.get("font_bold"))
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let font_scale = wobj
        .and_then(|o| o.get("font_scale"))
        .and_then(|v| v.as_f64())
        .unwrap_or(1.5) as f32;
    let time_hex = wobj
        .and_then(|o| o.get("time_color"))
        .and_then(|v| v.as_str())
        .unwrap_or("#f8fafc");
    let rgb = parse_hex_rgb(time_hex);
    let st_norm = match style_raw.trim().to_ascii_lowercase().as_str() {
        "moderno" | "modern" => "minimal",
        other => normalize_clock_style(other),
    };
    let spec = ClockStyleSpec {
        style_name: st_norm,
        clock_24h,
        show_seconds,
        show_date: true,
        color_rgb: rgb,
        font_family: "Segoe UI",
        font_scale: font_scale.clamp(0.8, 2.2),
        font_bold,
        font_italic: false,
    };
    let rf = RectF {
        x1: f64::from(inner.left),
        y1: f64::from(inner.top),
        x2: f64::from(inner.left.max(inner.right.max(inner.left + 40.0))),
        y2: f64::from(inner.top.max(inner.bottom.max(inner.top + 40.0))),
    };
    let mut cache = HashMap::new();
    draw_clock_in_ctx(ctx, gfx, brush, stroke, &mut cache, &spec, rf);
}

fn draw_battery_widget(
    ctx: &ID2D1DeviceContext,
    gfx: &GfxContext,
    brush: &ID2D1SolidColorBrush,
    stroke: &ID2D1StrokeStyle,
    wobj: Option<&Value>,
    inner: D2D_RECT_F,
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
    let (ar, ag, ab) = if charging {
        (52, 211, 153)
    } else if pct <= 20 && !ac_missing {
        (248, 113, 113)
    } else {
        parse_hex_rgb(accent)
    };

    draw_text(
        ctx,
        gfx,
        brush,
        "BATERÍA",
        10.0,
        true,
        0,
        false,
        D2D_RECT_F {
            left: inner.left,
            top: inner.top,
            right: inner.right,
            bottom: inner.top + 18.0,
        },
        (148, 163, 184, 220),
    );

    let big = if ac_missing {
        "AC Conectado".to_string()
    } else if charging {
        format!("{pct}% ⚡")
    } else {
        format!("{pct}%")
    };
    draw_text(
        ctx,
        gfx,
        brush,
        &big,
        22.0,
        true,
        0,
        false,
        D2D_RECT_F {
            left: inner.left,
            top: inner.top + 18.0,
            right: inner.right,
            bottom: inner.top + 48.0,
        },
        (248, 250, 252, 245),
    );

    let bar_bg = D2D_RECT_F {
        left: inner.left,
        top: inner.bottom - 16.0,
        right: inner.right,
        bottom: inner.bottom - 6.0,
    };
    set_rgba(brush, 255, 255, 255, 32);
    unsafe {
        ctx.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: bar_bg,
                radiusX: 5.0,
                radiusY: 5.0,
            },
            brush,
        );
    }
    let ratio = f32::from(pct.min(100)) / 100.0;
    let fill_w = (bar_bg.right - bar_bg.left) * ratio.max(0.03);
    set_rgba(brush, ar, ag, ab, 235);
    unsafe {
        ctx.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: bar_bg.left,
                    top: bar_bg.top,
                    right: bar_bg.left + fill_w,
                    bottom: bar_bg.bottom,
                },
                radiusX: 5.0,
                radiusY: 5.0,
            },
            brush,
        );
    }
    let _ = stroke;
}

fn draw_system_monitor_widget(
    ctx: &ID2D1DeviceContext,
    gfx: &GfxContext,
    brush: &ID2D1SolidColorBrush,
    stats: SystemStats,
    inner: D2D_RECT_F,
) {
    draw_text(
        ctx,
        gfx,
        brush,
        "MONITOR DEL SISTEMA",
        10.0,
        true,
        0,
        false,
        D2D_RECT_F {
            left: inner.left,
            top: inner.top,
            right: inner.right,
            bottom: inner.top + 18.0,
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
        let y = inner.top + 24.0 + (i as f32) * 42.0;
        draw_text(
            ctx,
            gfx,
            brush,
            label,
            12.0,
            true,
            0,
            false,
            D2D_RECT_F {
                left: inner.left,
                top: y,
                right: inner.left + 60.0,
                bottom: y + 18.0,
            },
            (226, 232, 240, 235),
        );
        draw_text(
            ctx,
            gfx,
            brush,
            txt,
            11.5,
            false,
            2,
            false,
            D2D_RECT_F {
                left: inner.left + 60.0,
                top: y,
                right: inner.right,
                bottom: y + 18.0,
            },
            (203, 213, 225, 230),
        );
        let bg = D2D_RECT_F {
            left: inner.left,
            top: y + 21.0,
            right: inner.right,
            bottom: y + 29.0,
        };
        set_rgba(brush, 255, 255, 255, 28);
        unsafe {
            ctx.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: bg,
                    radiusX: 4.0,
                    radiusY: 4.0,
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
                    radiusX: 4.0,
                    radiusY: 4.0,
                },
                brush,
            );
        }
    }
}

fn draw_world_clock_widget(
    ctx: &ID2D1DeviceContext,
    gfx: &GfxContext,
    brush: &ID2D1SolidColorBrush,
    wobj: Option<&Value>,
    inner: D2D_RECT_F,
) {
    draw_text(
        ctx,
        gfx,
        brush,
        "RELOJ MUNDIAL",
        10.0,
        true,
        0,
        false,
        D2D_RECT_F {
            left: inner.left,
            top: inner.top,
            right: inner.right,
            bottom: inner.top + 18.0,
        },
        (148, 163, 184, 220),
    );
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

    for (i, city) in cities.iter().take(5).enumerate() {
        let name = city
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("Ciudad");
        let zone = city.get("zone").and_then(|v| v.as_str()).unwrap_or("");
        let (tm, tag) = world_clock_time(zone, f24, sec);
        let y = inner.top + 22.0 + (i as f32) * 34.0;
        draw_text(
            ctx,
            gfx,
            brush,
            name,
            12.0,
            true,
            0,
            false,
            D2D_RECT_F {
                left: inner.left,
                top: y,
                right: inner.right - 92.0,
                bottom: y + 18.0,
            },
            (241, 245, 249, 240),
        );
        draw_text(
            ctx,
            gfx,
            brush,
            &tag,
            9.5,
            false,
            0,
            false,
            D2D_RECT_F {
                left: inner.left,
                top: y + 16.0,
                right: inner.right - 92.0,
                bottom: y + 30.0,
            },
            (148, 163, 184, 200),
        );
        draw_text(
            ctx,
            gfx,
            brush,
            &tm,
            14.5,
            true,
            2,
            false,
            D2D_RECT_F {
                left: inner.right - 96.0,
                top: y + 2.0,
                right: inner.right,
                bottom: y + 28.0,
            },
            (96, 165, 250, 245),
        );
    }
}

fn stopwatch_button_rects(inner: D2D_RECT_F) -> (D2D_RECT_F, D2D_RECT_F, D2D_RECT_F) {
    let bw = ((inner.right - inner.left) - 16.0) / 3.0;
    let top = inner.bottom - 32.0;
    let bot = inner.bottom - 2.0;
    (
        D2D_RECT_F {
            left: inner.left,
            top,
            right: inner.left + bw,
            bottom: bot,
        },
        D2D_RECT_F {
            left: inner.left + bw + 8.0,
            top,
            right: inner.left + bw * 2.0 + 8.0,
            bottom: bot,
        },
        D2D_RECT_F {
            left: inner.left + bw * 2.0 + 16.0,
            top,
            right: inner.right,
            bottom: bot,
        },
    )
}

fn draw_stopwatch_widget(
    ctx: &ID2D1DeviceContext,
    gfx: &GfxContext,
    brush: &ID2D1SolidColorBrush,
    runtime: &SharedWidgetRuntime,
    inner: D2D_RECT_F,
) {
    draw_text(
        ctx,
        gfx,
        brush,
        "CRONÓMETRO",
        10.0,
        true,
        0,
        false,
        D2D_RECT_F {
            left: inner.left,
            top: inner.top,
            right: inner.right,
            bottom: inner.top + 16.0,
        },
        (148, 163, 184, 220),
    );
    let disp = format_stopwatch_ms(runtime.current_stopwatch_ms());
    draw_text(
        ctx,
        gfx,
        brush,
        &disp,
        28.0,
        true,
        1,
        false,
        D2D_RECT_F {
            left: inner.left,
            top: inner.top + 18.0,
            right: inner.right,
            bottom: inner.top + 56.0,
        },
        (248, 250, 252, 250),
    );
    if let Some(last_lap) = runtime.sw_laps.last() {
        draw_text(
            ctx,
            gfx,
            brush,
            &format!(
                "Vuelta {}: {}",
                runtime.sw_laps.len(),
                format_stopwatch_ms(*last_lap)
            ),
            10.5,
            false,
            1,
            false,
            D2D_RECT_F {
                left: inner.left,
                top: inner.top + 54.0,
                right: inner.right,
                bottom: inner.top + 72.0,
            },
            (148, 163, 184, 220),
        );
    }

    let (b1, b2, b3) = stopwatch_button_rects(inner);
    let btns = [
        (
            b1,
            if runtime.sw_running {
                "Pausar"
            } else {
                "Iniciar"
            },
            if runtime.sw_running {
                (245, 158, 11)
            } else {
                (59, 130, 246)
            },
        ),
        (b2, "Vuelta", (71, 85, 105)),
        (b3, "Reiniciar", (239, 68, 68)),
    ];
    for (r, lbl, rgb) in btns {
        set_rgba(brush, rgb.0, rgb.1, rgb.2, 200);
        unsafe {
            ctx.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: r,
                    radiusX: 8.0,
                    radiusY: 8.0,
                },
                brush,
            );
        }
        draw_text(
            ctx,
            gfx,
            brush,
            lbl,
            11.0,
            true,
            1,
            false,
            r,
            (255, 255, 255, 245),
        );
    }
}

fn draw_weather_widget(
    ctx: &ID2D1DeviceContext,
    gfx: &GfxContext,
    brush: &ID2D1SolidColorBrush,
    wobj: Option<&Value>,
    inner: D2D_RECT_F,
) {
    draw_text(
        ctx,
        gfx,
        brush,
        "CLIMA",
        10.0,
        true,
        0,
        false,
        D2D_RECT_F {
            left: inner.left,
            top: inner.top,
            right: inner.right,
            bottom: inner.top + 18.0,
        },
        (148, 163, 184, 220),
    );
    let active_loc = wobj
        .and_then(|o| o.get("active_location"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            wobj.and_then(|o| o.get("locations"))
                .and_then(|v| v.as_array())
                .and_then(|a| a.first())
                .and_then(|x| x.get("name"))
                .and_then(|v| v.as_str())
        })
        .unwrap_or("Sin ubicación configurada");
    let units = wobj
        .and_then(|o| o.get("units"))
        .and_then(|v| v.as_str())
        .unwrap_or("celsius");
    let unit_sym = if units.eq_ignore_ascii_case("fahrenheit") {
        "°F"
    } else {
        "°C"
    };

    draw_text(
        ctx,
        gfx,
        brush,
        active_loc,
        14.0,
        true,
        0,
        false,
        D2D_RECT_F {
            left: inner.left,
            top: inner.top + 22.0,
            right: inner.right,
            bottom: inner.top + 46.0,
        },
        (248, 250, 252, 245),
    );
    draw_text(
        ctx,
        gfx,
        brush,
        &format!("☀  --{unit_sym}  (Haz clic para abrir Clima)"),
        11.5,
        false,
        0,
        true,
        D2D_RECT_F {
            left: inner.left,
            top: inner.top + 50.0,
            right: inner.right,
            bottom: inner.bottom,
        },
        (148, 163, 184, 220),
    );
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

fn todo_input_rect(inner: D2D_RECT_F) -> D2D_RECT_F {
    D2D_RECT_F {
        left: inner.left,
        top: inner.top + 24.0,
        right: inner.right,
        bottom: inner.top + 52.0,
    }
}

fn draw_todo_widget(
    ctx: &ID2D1DeviceContext,
    gfx: &GfxContext,
    brush: &ID2D1SolidColorBrush,
    cfg: &Config,
    runtime: &SharedWidgetRuntime,
    inner: D2D_RECT_F,
) {
    let indices = todo_filtered_indices(cfg);
    let show_completed = cfg
        .raw_data()
        .get("widgets")
        .and_then(|w| w.get("todo_list"))
        .and_then(|o| o.get("show_completed"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    draw_text(
        ctx,
        gfx,
        brush,
        &format!("TAREAS ({})", indices.len()),
        10.5,
        true,
        0,
        false,
        D2D_RECT_F {
            left: inner.left,
            top: inner.top,
            right: inner.right - 90.0,
            bottom: inner.top + 20.0,
        },
        (148, 163, 184, 225),
    );

    let toggle_rect = D2D_RECT_F {
        left: inner.right - 92.0,
        top: inner.top,
        right: inner.right,
        bottom: inner.top + 20.0,
    };
    draw_text(
        ctx,
        gfx,
        brush,
        if show_completed {
            "Ocultar hechas"
        } else {
            "Ver hechas"
        },
        9.5,
        false,
        2,
        false,
        toggle_rect,
        (96, 165, 250, 230),
    );

    // Campo rápido "+ Nueva tarea..."
    let inp_r = todo_input_rect(inner);
    set_rgba(
        brush,
        255,
        255,
        255,
        if runtime.todo_input_active { 32 } else { 16 },
    );
    unsafe {
        ctx.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: inp_r,
                radiusX: 8.0,
                radiusY: 8.0,
            },
            brush,
        );
    }
    if runtime.todo_input_active {
        set_rgba(brush, 96, 165, 250, 175);
        unsafe {
            ctx.DrawRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: inp_r,
                    radiusX: 8.0,
                    radiusY: 8.0,
                },
                brush,
                1.0,
                None,
            );
        }
    }
    let inp_text = if runtime.todo_input.is_empty() {
        if runtime.todo_input_active {
            "Escribe tarea y pulsa Enter|"
        } else {
            "+ Nueva tarea..."
        }
    } else {
        &runtime.todo_input
    };
    draw_text(
        ctx,
        gfx,
        brush,
        inp_text,
        11.0,
        false,
        0,
        false,
        D2D_RECT_F {
            left: inp_r.left + 8.0,
            top: inp_r.top,
            right: inp_r.right - 8.0,
            bottom: inp_r.bottom,
        },
        if runtime.todo_input.is_empty() {
            (148, 163, 184, 185)
        } else {
            (248, 250, 252, 245)
        },
    );

    let tasks = cfg
        .raw_data()
        .get("widgets")
        .and_then(|w| w.get("todo_list"))
        .and_then(|o| o.get("tasks"))
        .and_then(|v| v.as_array())
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    let list_top = inp_r.bottom + 8.0;
    let row_h = 28.0;
    for (row_i, &task_idx) in indices.iter().skip(runtime.todo_scroll).enumerate() {
        let y1 = list_top + (row_i as f32) * row_h;
        let y2 = y1 + row_h - 2.0;
        if y2 > inner.bottom {
            break;
        }
        let Some(task) = tasks.get(task_idx) else {
            continue;
        };
        let text = task.get("text").and_then(|v| v.as_str()).unwrap_or("");
        let done = task.get("done").and_then(|v| v.as_bool()).unwrap_or(false);
        let chk = D2D_RECT_F {
            left: inner.left + 2.0,
            top: y1 + 5.0,
            right: inner.left + 17.0,
            bottom: y1 + 20.0,
        };
        if done {
            set_rgba(brush, 16, 185, 129, 220);
            unsafe {
                ctx.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: chk,
                        radiusX: 4.0,
                        radiusY: 4.0,
                    },
                    brush,
                );
            }
            draw_text(
                ctx,
                gfx,
                brush,
                "✓",
                10.0,
                true,
                1,
                false,
                chk,
                (255, 255, 255, 250),
            );
        } else {
            set_rgba(brush, 148, 163, 184, 190);
            unsafe {
                ctx.DrawRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: chk,
                        radiusX: 4.0,
                        radiusY: 4.0,
                    },
                    brush,
                    1.2,
                    None,
                );
            }
        }
        draw_text(
            ctx,
            gfx,
            brush,
            text,
            11.0,
            false,
            0,
            false,
            D2D_RECT_F {
                left: chk.right + 8.0,
                top: y1,
                right: inner.right,
                bottom: y2,
            },
            if done {
                (148, 163, 184, 170)
            } else {
                (241, 245, 249, 240)
            },
        );
    }
}

fn draw_notes_widget(
    ctx: &ID2D1DeviceContext,
    gfx: &GfxContext,
    brush: &ID2D1SolidColorBrush,
    wobj: Option<&Value>,
    runtime: &SharedWidgetRuntime,
    inner: D2D_RECT_F,
) {
    let copied = runtime
        .note_copied_until
        .map(|t| Instant::now() < t)
        .unwrap_or(false);
    draw_text(
        ctx,
        gfx,
        brush,
        if copied {
            "NOTAS · ¡Copiada!"
        } else {
            "NOTAS RÁPIDAS"
        },
        10.5,
        true,
        0,
        false,
        D2D_RECT_F {
            left: inner.left,
            top: inner.top,
            right: inner.right,
            bottom: inner.top + 18.0,
        },
        if copied {
            (52, 211, 153, 245)
        } else {
            (148, 163, 184, 225)
        },
    );

    let notes = wobj
        .and_then(|o| o.get("notes"))
        .and_then(|v| v.as_array())
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    if notes.is_empty() {
        draw_text(
            ctx,
            gfx,
            brush,
            "Sin notas guardadas.",
            11.5,
            false,
            1,
            false,
            inner,
            (148, 163, 184, 175),
        );
        return;
    }

    let row_h = 46.0;
    for (i, n) in notes.iter().take(4).enumerate() {
        let y1 = inner.top + 24.0 + (i as f32) * row_h;
        let y2 = y1 + row_h - 6.0;
        if y2 > inner.bottom {
            break;
        }
        let title = n.get("title").and_then(|v| v.as_str()).unwrap_or("Nota");
        let content = n.get("content").and_then(|v| v.as_str()).unwrap_or("");
        set_rgba(brush, 255, 255, 255, 16);
        unsafe {
            ctx.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: inner.left,
                        top: y1,
                        right: inner.right,
                        bottom: y2,
                    },
                    radiusX: 8.0,
                    radiusY: 8.0,
                },
                brush,
            );
        }
        draw_text(
            ctx,
            gfx,
            brush,
            title,
            11.0,
            true,
            0,
            false,
            D2D_RECT_F {
                left: inner.left + 8.0,
                top: y1 + 2.0,
                right: inner.right - 8.0,
                bottom: y1 + 20.0,
            },
            (248, 250, 252, 240),
        );
        draw_text(
            ctx,
            gfx,
            brush,
            content.lines().next().unwrap_or(""),
            10.0,
            false,
            0,
            false,
            D2D_RECT_F {
                left: inner.left + 8.0,
                top: y1 + 20.0,
                right: inner.right - 8.0,
                bottom: y2 - 2.0,
            },
            (148, 163, 184, 210),
        );
    }
}

fn draw_quick_access_widget(
    ctx: &ID2D1DeviceContext,
    gfx: &GfxContext,
    brush: &ID2D1SolidColorBrush,
    wobj: Option<&Value>,
    runtime: &mut SharedWidgetRuntime,
    inner: D2D_RECT_F,
    log: &mut dyn FnMut(&str),
) {
    draw_text(
        ctx,
        gfx,
        brush,
        "ACCESO RÁPIDO",
        10.0,
        true,
        0,
        false,
        D2D_RECT_F {
            left: inner.left,
            top: inner.top,
            right: inner.right,
            bottom: inner.top + 18.0,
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
    for (i, it) in items.iter().take(12).enumerate() {
        let col = i % cols;
        let row = i / cols;
        let x1 = inner.left + (col as f32) * cw;
        let y1 = inner.top + 22.0 + (row as f32) * 58.0;
        let name = it.get("name").and_then(|v| v.as_str()).unwrap_or("App");
        let target = it.get("target").and_then(|v| v.as_str()).unwrap_or("");
        let args = it.get("args").and_then(|v| v.as_str()).unwrap_or("");
        let icon_p = it.get("icon_path").and_then(|v| v.as_str()).unwrap_or("");
        let icon_r = D2D_RECT_F {
            left: x1 + (cw - 32.0) * 0.5,
            top: y1 + 2.0,
            right: x1 + (cw + 32.0) * 0.5,
            bottom: y1 + 34.0,
        };
        if let Some(bmp) = runtime.get_or_load_icon(gfx, target, args, icon_p, 64, log) {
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
                        radiusX: 8.0,
                        radiusY: 8.0,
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
            9.5,
            false,
            1,
            false,
            D2D_RECT_F {
                left: x1 + 2.0,
                top: y1 + 36.0,
                right: x1 + cw - 2.0,
                bottom: y1 + 54.0,
            },
            (226, 232, 240, 235),
        );
    }
}

fn draw_pwa_widget(
    ctx: &ID2D1DeviceContext,
    gfx: &GfxContext,
    brush: &ID2D1SolidColorBrush,
    wobj: Option<&Value>,
    inner: D2D_RECT_F,
) {
    draw_text(
        ctx,
        gfx,
        brush,
        "WEB APPS (PWA)",
        10.0,
        true,
        0,
        false,
        D2D_RECT_F {
            left: inner.left,
            top: inner.top,
            right: inner.right,
            bottom: inner.top + 18.0,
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
        let y1 = inner.top + 22.0 + (row as f32) * 54.0;
        let name = app.get("name").and_then(|v| v.as_str()).unwrap_or("Web");
        let tile = D2D_RECT_F {
            left: x1 + 4.0,
            top: y1 + 2.0,
            right: x1 + cw - 4.0,
            bottom: y1 + 48.0,
        };
        let c = palette[i % palette.len()];
        set_rgba(brush, c.0, c.1, c.2, 165);
        unsafe {
            ctx.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: tile,
                    radiusX: 10.0,
                    radiusY: 10.0,
                },
                brush,
            );
        }
        draw_text(
            ctx,
            gfx,
            brush,
            name,
            10.5,
            true,
            1,
            false,
            tile,
            (255, 255, 255, 248),
        );
    }
}

fn draw_minidock_widget(
    ctx: &ID2D1DeviceContext,
    gfx: &GfxContext,
    _brush: &ID2D1SolidColorBrush,
    cfg: &Config,
    runtime: &mut SharedWidgetRuntime,
    inner: D2D_RECT_F,
    log: &mut dyn FnMut(&str),
) {
    let items: Vec<&Value> = cfg
        .raw_data()
        .get("items")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter(|x| x.get("type").and_then(|v| v.as_str()) == Some("app"))
                .take(8)
                .collect()
        })
        .unwrap_or_default();
    let count = items.len().max(1) as f32;
    let slot = ((inner.right - inner.left) / count).clamp(28.0, 44.0);
    let total = slot * (items.len() as f32);
    let ox = inner.left + ((inner.right - inner.left) - total) * 0.5;
    let cy = (inner.top + inner.bottom) * 0.5;
    let isz = (slot - 8.0).clamp(24.0, 38.0);
    for (i, it) in items.iter().enumerate() {
        let r = D2D_RECT_F {
            left: ox + (i as f32) * slot + (slot - isz) * 0.5,
            top: cy - isz * 0.5,
            right: ox + (i as f32) * slot + (slot + isz) * 0.5,
            bottom: cy + isz * 0.5,
        };
        let target = it.get("target").and_then(|v| v.as_str()).unwrap_or("");
        let args = it.get("args").and_then(|v| v.as_str()).unwrap_or("");
        let icon_p = it.get("icon_path").and_then(|v| v.as_str()).unwrap_or("");
        if let Some(bmp) = runtime.get_or_load_icon(gfx, target, args, icon_p, 64, log) {
            unsafe {
                ctx.DrawBitmap(
                    &bmp,
                    Some(&r),
                    1.0,
                    D2D1_INTERPOLATION_MODE_MULTI_SAMPLE_LINEAR,
                    None,
                    None,
                );
            }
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

fn pt_in(x: f32, y: f32, r: D2D_RECT_F) -> bool {
    x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
}

#[allow(clippy::too_many_arguments)]
pub fn handle_widget_click(
    cfg: &Config,
    config_path: &Path,
    id: &str,
    rect: D2D_RECT_F,
    px: f32,
    py: f32,
    runtime: &mut SharedWidgetRuntime,
    dock_hwnd: HWND,
    log: &mut dyn FnMut(&str),
) -> WidgetClickOutcome {
    let inner = D2D_RECT_F {
        left: rect.left + 12.0,
        top: rect.top + 12.0,
        right: rect.right - 12.0,
        bottom: rect.bottom - 12.0,
    };

    match id {
        "stopwatch" => {
            let (b1, b2, b3) = stopwatch_button_rects(inner);
            if pt_in(px, py, b1) {
                if runtime.sw_running {
                    runtime.sw_acc_ms = runtime.current_stopwatch_ms();
                    runtime.sw_running = false;
                    runtime.sw_started_at = None;
                } else {
                    runtime.sw_started_at = Some(Instant::now());
                    runtime.sw_running = true;
                }
                return WidgetClickOutcome::Repaint;
            } else if pt_in(px, py, b2) {
                let cur = runtime.current_stopwatch_ms();
                if cur > 0 {
                    runtime.sw_laps.push(cur);
                }
                return WidgetClickOutcome::Repaint;
            } else if pt_in(px, py, b3) {
                runtime.sw_running = false;
                runtime.sw_acc_ms = 0;
                runtime.sw_started_at = None;
                runtime.sw_laps.clear();
                return WidgetClickOutcome::Repaint;
            }
        }
        "todo_list" => {
            let toggle_rect = D2D_RECT_F {
                left: inner.right - 92.0,
                top: inner.top,
                right: inner.right,
                bottom: inner.top + 20.0,
            };
            if pt_in(px, py, toggle_rect) {
                runtime.todo_input_active = false;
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

            let inp_r = todo_input_rect(inner);
            if pt_in(px, py, inp_r) {
                runtime.todo_input_active = true;
                return WidgetClickOutcome::FocusTyping;
            }
            runtime.todo_input_active = false;

            let indices = todo_filtered_indices(cfg);
            let list_top = inp_r.bottom + 8.0;
            if py >= list_top && py <= inner.bottom {
                let row_i = ((py - list_top) / 28.0).floor() as usize;
                if let Some(&task_idx) = indices.get(runtime.todo_scroll + row_i) {
                    if let Some(task_obj) = cfg
                        .raw_data()
                        .pointer(&format!("/widgets/todo_list/tasks/{task_idx}"))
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
                        if !tid.is_empty()
                            && todo_store::set_task_done(config_path, tid, !cur_done, active_nb)
                                .is_ok()
                        {
                            post_reload(dock_hwnd);
                            return WidgetClickOutcome::ReloadConfig;
                        }
                    }
                }
            }
            return WidgetClickOutcome::Repaint;
        }
        "notes" => {
            let notes = cfg
                .raw_data()
                .get("widgets")
                .and_then(|w| w.get("notes"))
                .and_then(|o| o.get("notes"))
                .and_then(|v| v.as_array())
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            if py >= inner.top + 24.0 {
                let row_i = ((py - (inner.top + 24.0)) / 46.0).floor() as usize;
                if let Some(n) = notes.get(row_i) {
                    let content = n.get("content").and_then(|v| v.as_str()).unwrap_or("");
                    if !content.is_empty() && copy_text_to_clipboard(content) {
                        runtime.note_copied_until =
                            Some(Instant::now() + Duration::from_millis(1200));
                        return WidgetClickOutcome::Repaint;
                    }
                }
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
            if py >= inner.top + 22.0 {
                let col = ((px - inner.left) / cw).floor() as isize;
                let row = ((py - (inner.top + 22.0)) / 58.0).floor() as isize;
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
            if py >= inner.top + 22.0 {
                let col = ((px - inner.left) / cw).floor() as isize;
                let row = ((py - (inner.top + 22.0)) / 54.0).floor() as isize;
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
            let items: Vec<&Value> = cfg
                .raw_data()
                .get("items")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter(|x| x.get("type").and_then(|v| v.as_str()) == Some("app"))
                        .take(8)
                        .collect()
                })
                .unwrap_or_default();
            if !items.is_empty() {
                let slot = ((inner.right - inner.left) / (items.len() as f32)).clamp(28.0, 44.0);
                let total = slot * (items.len() as f32);
                let ox = inner.left + ((inner.right - inner.left) - total) * 0.5;
                if px >= ox && px <= ox + total {
                    let idx = ((px - ox) / slot).floor() as usize;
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
        "weather" => {
            let _ = shell_exec("open", "bingweather:", "", "Clima", log);
        }
        _ => {}
    }
    WidgetClickOutcome::None
}

pub fn handle_todo_typing(
    config_path: &Path,
    ch_opt: Option<char>,
    vk: Option<u16>,
    runtime: &mut SharedWidgetRuntime,
    dock_hwnd: HWND,
) -> Option<bool> {
    if !runtime.todo_input_active {
        return None;
    }
    if let Some(code) = vk {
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
                let ok = todo_store::add_task(
                    config_path,
                    &AddTaskOpts {
                        text,
                        notebook: active_nb,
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

impl DesktopWidgetsController {
    pub fn new() -> Self {
        Self {
            windows: HashMap::new(),
        }
    }

    pub fn dismiss_all(&mut self) {
        self.windows.clear();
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
    locked: bool,
    pinned_to_desktop: bool,
    y_offset: i32,
    dragging: bool,
    drag_start_cursor: POINT,
    drag_start_win: (i32, i32),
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
            locked,
            pinned_to_desktop,
            y_offset,
            dragging: false,
            drag_start_cursor: POINT::default(),
            drag_start_win: (x, y),
            timer_ms: 0,
        });
        let ptr = (&mut *win as *mut Self) as isize;
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr);
            let z = if pinned_to_desktop {
                HWND_BOTTOM
            } else {
                HWND_NOTOPMOST
            };
            let _ = SetWindowPos(hwnd, Some(z), x, y, w, h, SWP_NOACTIVATE);
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        win.refresh_timer();
        win.render(log);
        Ok(win)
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
        let bounds_changed = x != self.x || y != self.y || w != self.w || h != self.h;
        let size_changed = w != self.w || h != self.h;
        self.x = x;
        self.y = y;
        self.w = w;
        self.h = h;
        if bounds_changed && !self.dragging {
            let z = if pinned_to_desktop {
                HWND_BOTTOM
            } else {
                HWND_NOTOPMOST
            };
            unsafe {
                let _ = SetWindowPos(self.hwnd, Some(z), x, y, w, h, SWP_NOACTIVATE);
            }
        }
        if size_changed {
            let _ = gfx.resize_surface(&self.surface, w as u32, h as u32);
        }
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
        let entries = vec![
            MenuEntry::header(widget_display_title(&self.id)),
            MenuEntry::checked(1, "Bloquear posición", self.locked),
            MenuEntry::checked(2, "Fijar al fondo del escritorio", self.pinned_to_desktop),
            MenuEntry::separator(),
            MenuEntry::accent(3, "Configurar widget..."),
            MenuEntry::danger(4, "Ocultar widget"),
        ];
        let picked = unsafe { show_context_menu(&*self.gfx, self.hwnd, pt, &entries, 0.86) };
        let id = self.id.clone();
        match picked {
            Some(1) => {
                let next = !self.locked;
                if Config::mutate_file(&self.config_path, |root| {
                    root["widgets"][&id]["lock_position"] = json!(next);
                    Ok(())
                })
                .is_ok()
                {
                    post_reload(self.dock_hwnd);
                }
            }
            Some(2) => {
                let next = !self.pinned_to_desktop;
                if Config::mutate_file(&self.config_path, |root| {
                    root["widgets"][&id]["pinned_to_desktop"] = json!(next);
                    Ok(())
                })
                .is_ok()
                {
                    post_reload(self.dock_hwnd);
                }
            }
            Some(3) => {
                let _ = settings_server::open_settings_ui(
                    &self.config_path,
                    self.dock_hwnd.0 as usize,
                    Some("widgets"),
                    None,
                    None,
                );
            }
            Some(4)
                if Config::mutate_file(&self.config_path, |root| {
                    root["widgets"][&id]["enabled"] = json!(false);
                    Ok(())
                })
                .is_ok() =>
            {
                post_reload(self.dock_hwnd);
            }
            _ => {}
        }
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
                if st.id == "system_monitor" {
                    let rt = unsafe { &mut *st.runtime };
                    rt.stats = rt.stats_sampler.sample();
                    rt.last_stats_at = Some(Instant::now());
                }
                st.render(&mut noop);
            }
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let rect = D2D_RECT_F {
                left: 1.0,
                top: 1.0,
                right: (st.w as f32) - 1.0,
                bottom: (st.h as f32) - 1.0,
            };
            let outcome = unsafe {
                handle_widget_click(
                    &st.cfg,
                    &st.config_path,
                    &st.id,
                    rect,
                    x,
                    y,
                    &mut *st.runtime,
                    st.dock_hwnd,
                    &mut noop,
                )
            };
            match outcome {
                WidgetClickOutcome::FocusTyping => {
                    unsafe {
                        let _ = SetForegroundWindow(hwnd);
                    }
                    st.render(&mut noop);
                    return windows::Win32::Foundation::LRESULT(0);
                }
                WidgetClickOutcome::Repaint => {
                    st.refresh_timer();
                    st.render(&mut noop);
                    return windows::Win32::Foundation::LRESULT(0);
                }
                WidgetClickOutcome::ReloadConfig => return windows::Win32::Foundation::LRESULT(0),
                WidgetClickOutcome::None => {}
            }
            if !st.locked {
                let mut cur = POINT::default();
                let _ = unsafe { GetCursorPos(&mut cur) };
                st.dragging = true;
                st.drag_start_cursor = cur;
                st.drag_start_win = (st.x, st.y);
            }
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_MOUSEMOVE => {
            if st.dragging {
                let mut cur = POINT::default();
                let _ = unsafe { GetCursorPos(&mut cur) };
                let nx = st.drag_start_win.0 + (cur.x - st.drag_start_cursor.x);
                let ny = st.drag_start_win.1 + (cur.y - st.drag_start_cursor.y);
                st.x = nx;
                st.y = ny;
                unsafe {
                    let _ = SetWindowPos(hwnd, None, nx, ny, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);
                }
            }
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_LBUTTONUP => {
            if st.dragging {
                st.dragging = false;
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
            let mut pt = POINT::default();
            let _ = unsafe { GetCursorPos(&mut pt) };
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
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
