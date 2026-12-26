use crate::app_catalog::paste_text_from_clipboard;
use crate::effects::set_rgba;
use crate::gfx::{GfxContext, WindowSurface};
use crate::menu::{show_dock_menu, MenuEntry, MenuTheme};
use crate::settings_server::WM_APP_RELOAD_CONFIG;
use crate::surface::{set_native_blur, system_dpi_scale};
use alioth_core::config::Config;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::ffi::c_void;
use std::path::Path;
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{FILETIME, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    ID2D1SolidColorBrush, ID2D1StrokeStyle, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, ValidateRect, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::Storage::FileSystem::FileTimeToLocalFileTime;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetKeyState, SetFocus, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIIF_NOSOUND, NIM_ADD,
    NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
    GetWindowLongPtrW, LoadCursorW, LoadIconW, MessageBoxW, PeekMessageW, PostMessageW,
    RegisterClassExW, SetCursor, SetForegroundWindow, SetTimer, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, TranslateMessage, CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, HWND_TOPMOST, IDC_ARROW,
    IDC_HAND, IDI_INFORMATION, MB_DEFBUTTON2, MB_ICONQUESTION, MB_YESNO, MSG, PM_REMOVE,
    SWP_NOACTIVATE, SW_SHOW, SW_SHOWNOACTIVATE, WM_APP, WM_CHAR, WM_CLOSE, WM_DESTROY, WM_KEYDOWN,
    WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WM_SETCURSOR, WM_TIMER, WM_USER,
    WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_POPUP,
};
use windows_numerics::Vector2;

pub const TITLE_ALARM: &str = "Alarma";
pub const TITLE_COUNTDOWN: &str = "Temporizador";

pub const PLACES: [(&str, &str); 6] = [
    ("center", "Centro de la pantalla"),
    ("top_left", "Esquina superior izquierda"),
    ("top_right", "Esquina superior derecha"),
    ("bottom_left", "Esquina inferior izquierda"),
    ("bottom_right", "Esquina inferior derecha"),
    ("windows", "Solo notificaciones de Windows"),
];

pub const SOUNDS: [(&str, &str); 4] = [
    ("SystemAsterisk", "Información"),
    ("SystemExclamation", "Atención"),
    ("SystemHand", "Alerta"),
    ("silent", "Sin sonido"),
];

pub const DAYS: [&str; 7] = ["Lun", "Mar", "Mié", "Jue", "Vie", "Sáb", "Dom"];

const BG_RGBA: (u8, u8, u8, u8) = (17, 24, 39, 250);
const BORDER_RGBA: (u8, u8, u8, u8) = (52, 72, 97, 255);
const FG_RGBA: (u8, u8, u8, u8) = (241, 245, 249, 255);
const MUTED_RGBA: (u8, u8, u8, u8) = (165, 180, 202, 255);
const FIELD_RGBA: (u8, u8, u8, u8) = (32, 47, 71, 255);
const FIELD_FOCUS_RGBA: (u8, u8, u8, u8) = (44, 64, 96, 255);
const ACCENT_RGBA: (u8, u8, u8, u8) = (193, 165, 255, 255);
const ACCENT_HOVER_RGBA: (u8, u8, u8, u8) = (214, 195, 255, 255);
const PRIMARY_RGBA: (u8, u8, u8, u8) = (4, 120, 87, 255);
const PRIMARY_HOVER_RGBA: (u8, u8, u8, u8) = (5, 150, 105, 255);
const DANGER_BG_RGBA: (u8, u8, u8, u8) = (57, 37, 56, 255);
const DANGER_HOVER_RGBA: (u8, u8, u8, u8) = (96, 46, 67, 255);
const DANGER_FG_RGBA: (u8, u8, u8, u8) = (255, 180, 196, 255);
const SEC_BG_RGBA: (u8, u8, u8, u8) = (38, 53, 77, 255);
const SEC_HOVER_RGBA: (u8, u8, u8, u8) = (55, 75, 107, 255);
const ERR_FG_RGBA: (u8, u8, u8, u8) = (253, 164, 175, 255);

const WM_MOUSELEAVE: u32 = 0x02A3;
pub const WM_ALERT_TRAY_MIN: u32 = WM_APP + 501;
pub const WM_ALERT_TRAY_MAX: u32 = WM_APP + 560;

const POPUP_CLASS: PCWSTR = w!("AliothTimeAlertPopupWnd");
const EDITOR_CLASS: PCWSTR = w!("AliothTimeAlertEditorWnd");

const SND_ALIAS: u32 = 0x0001_0000;
const SND_ASYNC: u32 = 0x0000_0001;
const SND_NODEFAULT: u32 = 0x0000_0002;

#[link(name = "winmm")]
extern "system" {
    fn PlaySoundW(psz_sound: *const u16, hmod: *mut c_void, fdw_sound: u32) -> i32;
}

#[link(name = "user32")]
extern "system" {
    fn MessageBeep(utype: u32) -> i32;
}

#[derive(Clone, Debug, PartialEq)]
pub struct AlertOptions {
    pub place: String,
    pub sound: String,
    pub intrusive: bool,
    pub snooze: u32,
    pub name: String,
    pub days: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AlertItem {
    pub seconds: u32,
    pub place: String,
    pub sound: String,
    pub intrusive: bool,
    pub snooze: u32,
    pub name: String,
    pub days: Vec<u8>,
    pub at: Option<f64>,
    pub remaining: Option<f64>,
    pub finished: Option<f64>,
    pub snoozed: bool,
}

impl AlertItem {
    pub fn to_json(&self, is_alarm: bool) -> Value {
        let mut obj = Map::new();
        obj.insert("seconds".to_string(), json!(self.seconds));
        obj.insert("place".to_string(), json!(self.place));
        obj.insert("sound".to_string(), json!(self.sound));
        obj.insert("intrusive".to_string(), json!(self.intrusive));
        obj.insert("snooze".to_string(), json!(self.snooze));
        if is_alarm {
            obj.insert("name".to_string(), json!(self.name));
            obj.insert("days".to_string(), json!(self.days));
        }
        if let Some(at) = self.at {
            obj.insert("at".to_string(), json!(at));
        }
        if let Some(rem) = self.remaining {
            obj.insert("remaining".to_string(), json!(rem));
        }
        if let Some(fin) = self.finished {
            obj.insert("finished".to_string(), json!(fin));
        }
        if self.snoozed {
            obj.insert("snoozed".to_string(), json!(true));
        }
        Value::Object(obj)
    }

    pub fn options(&self) -> AlertOptions {
        AlertOptions {
            place: self.place.clone(),
            sound: self.sound.clone(),
            intrusive: self.intrusive,
            snooze: self.snooze,
            name: self.name.clone(),
            days: self.days.clone(),
        }
    }
}

pub fn now_epoch_s() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

pub fn is_alarm_key(key: &str) -> bool {
    key == "alarm"
        || (key.starts_with("alarm:")
            && key.len() > 6
            && key[6..].chars().all(|c| c.is_ascii_digit()))
}

pub fn repeat_text(days: &[u8]) -> String {
    if days.is_empty() {
        return "Una vez".to_string();
    }
    let mut sorted: Vec<u8> = days.iter().copied().filter(|&d| d < 7).collect();
    sorted.sort_unstable();
    sorted.dedup();
    if sorted.len() == 7 {
        return "Todos los días".to_string();
    }
    if sorted == [0, 1, 2, 3, 4] {
        return "Lunes a viernes".to_string();
    }
    if sorted == [5, 6] {
        return "Fin de semana".to_string();
    }
    sorted
        .iter()
        .map(|&d| DAYS[d as usize])
        .collect::<Vec<_>>()
        .join(" · ")
}

pub fn hms(seconds: f64) -> String {
    let total = seconds.max(0.0).ceil() as u64;
    let mins_total = total / 60;
    let s = total % 60;
    let h = mins_total / 60;
    let m = mins_total % 60;
    format!("{h:02}:{m:02}:{s:02}")
}

/// Convierte epoch seconds UTC a (year, month 1..12, day 1..31, hour 0..23, min 0..59, sec 0..59, weekday 0=Lun..6=Dom)
/// usando la zona horaria local de Windows.
pub fn local_datetime_from_epoch(epoch_s: f64) -> (i32, u32, u32, u32, u32, u32, u8) {
    let secs = epoch_s.floor() as i64;
    let ticks = (secs.saturating_add(11_644_473_600)).saturating_mul(10_000_000);
    let ft_utc = FILETIME {
        dwLowDateTime: (ticks as u64 & 0xFFFF_FFFF) as u32,
        dwHighDateTime: ((ticks as u64) >> 32) as u32,
    };
    let mut ft_local = FILETIME::default();
    let ok = unsafe { FileTimeToLocalFileTime(&ft_utc, &mut ft_local) }.is_ok();
    let chosen = if ok { ft_local } else { ft_utc };
    let local_ticks = ((u64::from(chosen.dwHighDateTime)) << 32) | u64::from(chosen.dwLowDateTime);
    let local_secs = (local_ticks / 10_000_000) as i64 - 11_644_473_600;
    civil_from_epoch(local_secs)
}

/// Devuelve el offset local respecto a UTC en segundos para un instante epoch.
fn local_offset_seconds_at(epoch_s: f64) -> i64 {
    let secs = epoch_s.floor() as i64;
    let ticks = (secs.saturating_add(11_644_473_600)).saturating_mul(10_000_000);
    let ft_utc = FILETIME {
        dwLowDateTime: (ticks as u64 & 0xFFFF_FFFF) as u32,
        dwHighDateTime: ((ticks as u64) >> 32) as u32,
    };
    let mut ft_local = FILETIME::default();
    if unsafe { FileTimeToLocalFileTime(&ft_utc, &mut ft_local) }.is_ok() {
        let lt = ((u64::from(ft_local.dwHighDateTime)) << 32) | u64::from(ft_local.dwLowDateTime);
        let local_secs = (lt / 10_000_000) as i64 - 11_644_473_600;
        local_secs - secs
    } else {
        0
    }
}

/// Howard Hinnant civil-from-days: convierte segundos desde 1970-01-01 a (Y, M, D, h, m, s, weekday 0=Lun..6=Dom).
fn civil_from_epoch(epoch_secs: i64) -> (i32, u32, u32, u32, u32, u32, u8) {
    let days = epoch_secs.div_euclid(86_400);
    let sod = epoch_secs.rem_euclid(86_400) as u32;
    let hour = sod / 3600;
    let minute = (sod % 3600) / 60;
    let second = sod % 60;
    // 1970-01-01 fue jueves (3 en 0=Lun..6=Dom)
    let weekday = (days + 3).rem_euclid(7) as u8;

    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = (y + if m <= 2 { 1 } else { 0 }) as i32;
    (year, m as u32, d as u32, hour, minute, second, weekday)
}

/// Convierte fecha civil local a días desde 1970-01-01.
fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = (y as i64) - if m <= 2 { 1 } else { 0 };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400) as u64;
    let mp = if m > 2 { m - 3 } else { m + 9 } as u64;
    let doy = (153 * mp + 2) / 5 + (d as u64) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + (doe as i64) - 719_468
}

pub fn next_alarm_with_offset(value: u32, now_epoch_s: f64, days: &[u8], offset_secs: i64) -> f64 {
    let local_now = now_epoch_s.floor() as i64 + offset_secs;
    let (y, m, d, _h, _min, _s, _wd) = civil_from_epoch(local_now);
    let today_days = days_from_civil(y, m, d);
    let target_local_base = today_days * 86_400 + i64::from(value);
    let mut target_days = today_days;
    if (target_local_base - offset_secs) as f64 <= now_epoch_s {
        target_days += 1;
    }
    let clean_days: Vec<u8> = days.iter().copied().filter(|&dd| dd < 7).collect();
    if !clean_days.is_empty() {
        let wd = (target_days + 3).rem_euclid(7) as u8;
        let advance = clean_days
            .iter()
            .map(|&dd| (i64::from(dd) - i64::from(wd)).rem_euclid(7))
            .min()
            .unwrap_or(0);
        target_days += advance;
    }
    (target_days * 86_400 + i64::from(value) - offset_secs) as f64
}

pub fn next_alarm(value: u32, now_epoch_s: f64, days: &[u8]) -> f64 {
    let off = local_offset_seconds_at(now_epoch_s);
    next_alarm_with_offset(value, now_epoch_s, days, off)
}

pub fn format_time_hms(epoch_s: f64) -> String {
    let (_, _, _, h, m, s, _) = local_datetime_from_epoch(epoch_s);
    format!("{h:02}:{m:02}:{s:02}")
}

pub fn format_day_month(epoch_s: f64) -> String {
    let (_, m, d, _, _, _, _) = local_datetime_from_epoch(epoch_s);
    format!("{d:02}/{m:02}")
}

pub fn format_day_month_hms(epoch_s: f64) -> String {
    let (_, m, d, h, min, s, _) = local_datetime_from_epoch(epoch_s);
    format!("{d:02}/{m:02} a las {h:02}:{min:02}:{s:02}")
}

pub fn base_position(
    work: (i32, i32, i32, i32),
    dpi: f32,
    w: i32,
    h: i32,
    place: &str,
) -> (i32, i32) {
    let (wl, wt, wr, wb) = work;
    let ww = wr - wl;
    let wh = wb - wt;
    let dx = ww - w;
    let dy = wh - h;
    let gap = (16.0 * dpi).round() as i32;
    let (mut x, mut y) = (dx / 2, dy / 2);
    if PLACES.iter().any(|(k, _)| *k == place) && place.contains('_') {
        x = if place.ends_with("left") {
            gap
        } else {
            dx - gap
        };
        y = if place.starts_with("top") {
            gap
        } else {
            dy - gap
        };
    }
    (wl + x.max(0), wt + y.max(0))
}

pub fn popup_position(
    work: (i32, i32, i32, i32),
    dpi: f32,
    w: i32,
    h: i32,
    place: &str,
    occupied: &[(i32, i32, i32, i32)],
) -> (i32, i32) {
    let (x, y) = base_position(work, dpi, w, h, place);
    if occupied.is_empty() {
        return (x, y);
    }
    let (left, top, right, bottom) = work;
    let mut xs = vec![x];
    let mut ys = vec![y];
    for &(ox, oy, ow, oh) in occupied {
        xs.push(ox - w - 10);
        xs.push(ox + ow + 10);
        ys.push(oy + oh + 10);
        ys.push(oy - h - 10);
    }
    for &px in &xs {
        for &py in &ys {
            if left <= px && px <= right - w && top <= py && py <= bottom - h {
                let overlaps = occupied.iter().any(|&(ox, oy, ow, oh)| {
                    ox < px + w && px < ox + ow && oy < py + h && py < oy + oh
                });
                if !overlaps {
                    return (px, py);
                }
            }
        }
    }
    (x, y)
}

pub fn play_sound(sound: &str) {
    if sound == "silent" || !SOUNDS.iter().any(|(k, _)| *k == sound) {
        return;
    }
    let wide: Vec<u16> = sound.encode_utf16().chain(std::iter::once(0)).collect();
    let ok = unsafe {
        PlaySoundW(
            wide.as_ptr(),
            std::ptr::null_mut(),
            SND_ALIAS | SND_ASYNC | SND_NODEFAULT,
        )
    };
    if ok == 0 {
        unsafe {
            let _ = MessageBeep(0);
        }
    }
}

fn place_label(key: &str) -> &'static str {
    PLACES
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, l)| *l)
        .unwrap_or("Centro de la pantalla")
}

fn sound_label(key: &str) -> &'static str {
    SOUNDS
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, l)| *l)
        .unwrap_or("Información")
}

#[allow(clippy::too_many_arguments)]
fn draw_txt(
    ctx: &windows::Win32::Graphics::Direct2D::ID2D1DeviceContext,
    gfx: &GfxContext,
    brush: &ID2D1SolidColorBrush,
    family: &str,
    text: &str,
    size: f32,
    bold: bool,
    align: i32,
    wrap: bool,
    rect: D2D_RECT_F,
    rgba: (u8, u8, u8, u8),
) {
    let Ok(fmt) = gfx.create_text_format(family, size.max(7.0), bold, false) else {
        return;
    };
    unsafe {
        let _ = fmt.SetTextAlignment(match align {
            1 => DWRITE_TEXT_ALIGNMENT_CENTER,
            2 => windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT_TRAILING,
            _ => DWRITE_TEXT_ALIGNMENT_LEADING,
        });
        let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let _ = fmt.SetWordWrapping(if wrap {
            DWRITE_WORD_WRAPPING_WRAP
        } else {
            DWRITE_WORD_WRAPPING_NO_WRAP
        });
        set_rgba(brush, rgba.0, rgba.1, rgba.2, rgba.3);
        let wide: Vec<u16> = text.encode_utf16().collect();
        ctx.DrawText(
            &wide,
            &fmt,
            &rect,
            brush,
            D2D1_DRAW_TEXT_OPTIONS_CLIP,
            DWRITE_MEASURING_MODE_NATURAL,
        );
    }
}

fn pt_in(x: f32, y: f32, r: D2D_RECT_F) -> bool {
    x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
}

fn monitor_work_area(hwnd: HWND) -> (i32, i32, i32, i32) {
    let hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if unsafe { GetMonitorInfoW(hmon, &mut mi) }.as_bool() {
        let rc = mi.rcWork;
        (rc.left, rc.top, rc.right, rc.bottom)
    } else {
        (0, 0, 1920, 1040)
    }
}

// ---------------------------------------------------------------------------
// PopupNotice (Direct2D aviso flotante)
// ---------------------------------------------------------------------------

struct PopupNotice {
    hwnd: HWND,
    surface: WindowSurface,
    brush: ID2D1SolidColorBrush,
    stroke: ID2D1StrokeStyle,
    gfx: *const GfxContext,
    w: i32,
    h: i32,
    rect: (i32, i32, i32, i32),
    _kind: String,
    is_alarm: bool,
    title: String,
    detail: String,
    snooze_min: u32,
    sound: String,
    intrusive: bool,
    hover_btn: u8,                       // 0=none, 1=snooze, 2=dismiss
    pending_action: Option<Option<u32>>, // Some(Some(snooze)) | Some(None=dismiss)
    created_at: Instant,
    last_sound_at: Instant,
}

impl PopupNotice {
    fn snooze_rect(&self, dpi: f32) -> D2D_RECT_F {
        let pad = 18.0 * dpi;
        let gap = 8.0 * dpi;
        let bh = 34.0 * dpi;
        let by = (self.h as f32) - pad - bh;
        let half = ((self.w as f32) - pad * 2.0 - gap) * 0.5;
        D2D_RECT_F {
            left: pad,
            top: by,
            right: pad + half,
            bottom: by + bh,
        }
    }

    fn dismiss_rect(&self, dpi: f32) -> D2D_RECT_F {
        let pad = 18.0 * dpi;
        let gap = 8.0 * dpi;
        let bh = 34.0 * dpi;
        let by = (self.h as f32) - pad - bh;
        if self.is_alarm {
            let half = ((self.w as f32) - pad * 2.0 - gap) * 0.5;
            D2D_RECT_F {
                left: pad + half + gap,
                top: by,
                right: (self.w as f32) - pad,
                bottom: by + bh,
            }
        } else {
            D2D_RECT_F {
                left: pad,
                top: by,
                right: (self.w as f32) - pad,
                bottom: by + bh,
            }
        }
    }

    fn render(&self) {
        let dpi = system_dpi_scale();
        let gfx = unsafe { &*self.gfx };
        let ctx = &self.surface.d2d_ctx;
        self.surface.begin_draw();
        unsafe {
            ctx.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            ctx.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));
        }
        let w = self.w as f32;
        let h = self.h as f32;
        let rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: 1.0,
                top: 1.0,
                right: w - 1.0,
                bottom: h - 1.0,
            },
            radiusX: 14.0 * dpi,
            radiusY: 14.0 * dpi,
        };
        set_rgba(&self.brush, BG_RGBA.0, BG_RGBA.1, BG_RGBA.2, BG_RGBA.3);
        unsafe { ctx.FillRoundedRectangle(&rr, &self.brush) };
        set_rgba(
            &self.brush,
            BORDER_RGBA.0,
            BORDER_RGBA.1,
            BORDER_RGBA.2,
            BORDER_RGBA.3,
        );
        unsafe {
            ctx.DrawRoundedRectangle(&rr, &self.brush, (1.2 * dpi).max(1.0), Some(&self.stroke))
        };

        let pad = 18.0 * dpi;
        draw_txt(
            ctx,
            gfx,
            &self.brush,
            "Segoe UI",
            &self.title,
            15.0 * dpi,
            true,
            0,
            true,
            D2D_RECT_F {
                left: pad,
                top: 14.0 * dpi,
                right: w - pad,
                bottom: 54.0 * dpi,
            },
            FG_RGBA,
        );
        draw_txt(
            ctx,
            gfx,
            &self.brush,
            "Segoe UI",
            &self.detail,
            10.5 * dpi,
            false,
            0,
            true,
            D2D_RECT_F {
                left: pad,
                top: 52.0 * dpi,
                right: w - pad,
                bottom: h - 60.0 * dpi,
            },
            MUTED_RGBA,
        );

        if self.is_alarm {
            let sr = self.snooze_rect(dpi);
            let bg = if self.hover_btn == 1 {
                PRIMARY_HOVER_RGBA
            } else {
                PRIMARY_RGBA
            };
            set_rgba(&self.brush, bg.0, bg.1, bg.2, bg.3);
            unsafe {
                ctx.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: sr,
                        radiusX: 9.0 * dpi,
                        radiusY: 9.0 * dpi,
                    },
                    &self.brush,
                );
            }
            let lbl = format!("Aplazar {} min", self.snooze_min);
            draw_txt(
                ctx,
                gfx,
                &self.brush,
                "Segoe UI",
                &lbl,
                10.5 * dpi,
                true,
                1,
                false,
                sr,
                FG_RGBA,
            );
        }

        let dr = self.dismiss_rect(dpi);
        let dbg = if self.is_alarm {
            if self.hover_btn == 2 {
                SEC_HOVER_RGBA
            } else {
                SEC_BG_RGBA
            }
        } else if self.hover_btn == 2 {
            PRIMARY_HOVER_RGBA
        } else {
            PRIMARY_RGBA
        };
        set_rgba(&self.brush, dbg.0, dbg.1, dbg.2, dbg.3);
        unsafe {
            ctx.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: dr,
                    radiusX: 9.0 * dpi,
                    radiusY: 9.0 * dpi,
                },
                &self.brush,
            );
        }
        draw_txt(
            ctx,
            gfx,
            &self.brush,
            "Segoe UI",
            "Descartar",
            10.5 * dpi,
            true,
            1,
            false,
            dr,
            FG_RGBA,
        );
        let _ = self.surface.end_draw_and_present();
    }
}

impl Drop for PopupNotice {
    fn drop(&mut self) {
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

fn ensure_popup_class() -> Result<(), String> {
    static INIT: OnceLock<Result<(), String>> = OnceLock::new();
    INIT.get_or_init(|| {
        let hinst = unsafe { GetModuleHandleW(None) }.map_err(|e| e.to_string())?;
        let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.map_err(|e| e.to_string())?;
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(popup_wndproc),
            hInstance: hinst.into(),
            hCursor: cursor,
            lpszClassName: POPUP_CLASS,
            ..Default::default()
        };
        if unsafe { RegisterClassExW(&wc) } == 0 {
            return Err("RegisterClassExW(AliothTimeAlertPopupWnd) falló".to_string());
        }
        Ok(())
    })
    .clone()
}

unsafe extern "system" fn popup_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut PopupNotice;
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let st = unsafe { &mut *ptr };
    let dpi = system_dpi_scale();
    match msg {
        WM_PAINT => {
            let _ = unsafe { ValidateRect(Some(hwnd), None) };
            st.render();
            LRESULT(0)
        }
        WM_SETCURSOR => {
            let cid = if st.hover_btn != 0 {
                IDC_HAND
            } else {
                IDC_ARROW
            };
            if let Ok(cur) = unsafe { LoadCursorW(None, cid) } {
                unsafe { SetCursor(Some(cur)) };
                return LRESULT(1);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_MOUSEMOVE => {
            let mut tme = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            let _ = unsafe { TrackMouseEvent(&mut tme) };
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let hov = if st.is_alarm && pt_in(x, y, st.snooze_rect(dpi)) {
                1
            } else if pt_in(x, y, st.dismiss_rect(dpi)) {
                2
            } else {
                0
            };
            if hov != st.hover_btn {
                st.hover_btn = hov;
                st.render();
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            if st.hover_btn != 0 {
                st.hover_btn = 0;
                st.render();
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            if st.is_alarm && pt_in(x, y, st.snooze_rect(dpi)) {
                st.pending_action = Some(Some(st.snooze_min));
            } else if pt_in(x, y, st.dismiss_rect(dpi)) {
                st.pending_action = Some(None);
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            if wparam.0 == 0x1B {
                st.pending_action = Some(None);
                return LRESULT(0);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_CLOSE => {
            st.pending_action = Some(None);
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

impl PopupNotice {
    #[allow(clippy::too_many_arguments)]
    fn create(
        gfx: &GfxContext,
        owner_hwnd: HWND,
        kind: &str,
        item: &AlertItem,
        title: String,
        detail: String,
        occupied: &[(i32, i32, i32, i32)],
    ) -> Result<Box<Self>, String> {
        ensure_popup_class()?;
        let dpi = system_dpi_scale();
        let is_alarm = is_alarm_key(kind);
        let w = (336.0 * dpi).round() as i32;
        let h = (154.0 * dpi).round() as i32;
        let work = monitor_work_area(owner_hwnd);
        let (x, y) = popup_position(work, dpi, w, h, &item.place, occupied);
        let ex_style = WS_EX_TOPMOST
            | WS_EX_TOOLWINDOW
            | WS_EX_NOREDIRECTIONBITMAP
            | if item.intrusive {
                windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE(0)
            } else {
                WS_EX_NOACTIVATE
            };
        let hinst = unsafe { GetModuleHandleW(None) }.map_err(|e| e.to_string())?;
        let hwnd = unsafe {
            CreateWindowExW(
                ex_style,
                POPUP_CLASS,
                w!("Alioth Time Alert"),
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
        .map_err(|e| format!("CreateWindowExW(popup): {e}"))?;
        set_native_blur(hwnd, false, Some((w, h, (14.0 * dpi).round() as i32)));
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
        .map_err(|e| e.to_string())?;
        let stroke = gfx.create_round_stroke_style()?;
        let now = Instant::now();
        let mut p = Box::new(Self {
            hwnd,
            surface,
            brush,
            stroke,
            gfx: gfx as *const GfxContext,
            w,
            h,
            rect: (x, y, w, h),
            _kind: kind.to_string(),
            is_alarm,
            title,
            detail,
            snooze_min: item.snooze,
            sound: item.sound.clone(),
            intrusive: item.intrusive,
            hover_btn: 0,
            pending_action: None,
            created_at: now,
            last_sound_at: now,
        });
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, (&mut *p as *mut Self) as isize);
            let _ = ShowWindow(
                hwnd,
                if item.intrusive {
                    SW_SHOW
                } else {
                    SW_SHOWNOACTIVATE
                },
            );
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                x,
                y,
                w,
                h,
                if item.intrusive {
                    windows::Win32::UI::WindowsAndMessaging::SET_WINDOW_POS_FLAGS(0)
                } else {
                    SWP_NOACTIVATE
                },
            );
            if item.intrusive {
                let _ = SetForegroundWindow(hwnd);
            }
        }
        p.render();
        Ok(p)
    }
}

// ---------------------------------------------------------------------------
// WindowsNotice (Shell_NotifyIconW balloon)
// ---------------------------------------------------------------------------

struct WindowsNotice {
    hwnd: HWND,
    uid: u32,
    created_at: Instant,
}

fn fill_wide_buf<const N: usize>(buf: &mut [u16; N], text: &str) {
    let mut i = 0;
    for cu in text.encode_utf16() {
        if i + 1 >= N {
            break;
        }
        buf[i] = cu;
        i += 1;
    }
    buf[i] = 0;
}

impl WindowsNotice {
    fn create(hwnd: HWND, uid: u32, title: &str, detail: &str) -> Result<Self, String> {
        let icon = unsafe { LoadIconW(None, IDI_INFORMATION) }.map_err(|e| e.to_string())?;
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: uid,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_APP + uid,
            hIcon: icon,
            ..Default::default()
        };
        fill_wide_buf(&mut nid.szTip, &format!("Alioth · {title}"));
        if !unsafe { Shell_NotifyIconW(NIM_ADD, &nid) }.as_bool() {
            return Err("Shell_NotifyIconW(NIM_ADD) falló".to_string());
        }
        nid.uFlags = NIF_INFO;
        fill_wide_buf(&mut nid.szInfoTitle, &format!("Alioth · {title}"));
        fill_wide_buf(&mut nid.szInfo, detail);
        nid.dwInfoFlags = NIIF_INFO | NIIF_NOSOUND;
        nid.Anonymous.uTimeout = 15_000;
        let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid) };
        Ok(Self {
            hwnd,
            uid,
            created_at: Instant::now(),
        })
    }
}

impl Drop for WindowsNotice {
    fn drop(&mut self) {
        let nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: self.uid,
            ..Default::default()
        };
        let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &nid) };
    }
}

enum ActiveNotice {
    Popup(Box<PopupNotice>),
    Windows(WindowsNotice),
}

// ---------------------------------------------------------------------------
// TimeAlertsManager
// ---------------------------------------------------------------------------

pub struct TimeAlertsManager {
    pub items: HashMap<String, AlertItem>,
    pub order: Vec<String>,
    pub deadline: Option<Instant>,
    pub focus_alarm: Option<String>,
    notices: HashMap<String, ActiveNotice>,
    pub pending_tray_clicks: Vec<(u32, u32)>,
    loaded: bool,
}

impl Default for TimeAlertsManager {
    fn default() -> Self {
        Self::new()
    }
}

impl TimeAlertsManager {
    pub fn new() -> Self {
        Self {
            items: HashMap::new(),
            order: Vec::new(),
            deadline: None,
            focus_alarm: None,
            notices: HashMap::new(),
            pending_tray_clicks: Vec::new(),
            loaded: false,
        }
    }

    pub fn is_loaded(&self) -> bool {
        self.loaded
    }

    pub fn load_from_config(&mut self, cfg: &Config) {
        let saved = cfg
            .raw_data()
            .pointer("/widgets/stopwatch/time_alerts")
            .and_then(|v| v.as_object());
        let mut next_items = HashMap::new();
        let mut next_order = Vec::new();
        let mut next_deadline = None;
        let now = now_epoch_s();

        if let Some(map) = saved {
            for (kind, val) in map {
                if kind != "countdown" && !is_alarm_key(kind) {
                    continue;
                }
                let Some(obj) = val.as_object() else {
                    continue;
                };
                let place = obj
                    .get("place")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let sound = obj
                    .get("sound")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                if !PLACES.iter().any(|(k, _)| *k == place)
                    || !SOUNDS.iter().any(|(k, _)| *k == sound)
                {
                    continue;
                }
                let Some(snooze_u64) = obj.get("snooze").and_then(|v| v.as_u64()) else {
                    continue;
                };
                if !(1..=60).contains(&snooze_u64) {
                    continue;
                }
                let Some(secs_u64) = obj.get("seconds").and_then(|v| v.as_u64()) else {
                    continue;
                };
                if secs_u64 >= 360_000 {
                    continue;
                }
                let check_ts = |k: &str| -> Result<Option<f64>, ()> {
                    match obj.get(k) {
                        None | Some(Value::Null) => Ok(None),
                        Some(v) => match v.as_f64() {
                            Some(x) if (0.0..=32_503_680_000.0).contains(&x) => Ok(Some(x)),
                            _ => Err(()),
                        },
                    }
                };
                let (Ok(at), Ok(remaining), Ok(finished)) =
                    (check_ts("at"), check_ts("remaining"), check_ts("finished"))
                else {
                    continue;
                };
                let is_alarm = is_alarm_key(kind);
                if is_alarm && secs_u64 >= 86_400 {
                    continue;
                }
                let mut days = Vec::new();
                let mut name = String::new();
                if is_alarm {
                    if let Some(arr) = obj.get("days").and_then(|v| v.as_array()) {
                        for dv in arr {
                            if let Some(d) = dv.as_u64() {
                                if d < 7 {
                                    days.push(d as u8);
                                }
                            }
                        }
                        days.sort_unstable();
                        days.dedup();
                    }
                    if let Some(s) = obj.get("name").and_then(|v| v.as_str()) {
                        name = s.chars().take(40).collect();
                    }
                }
                let intrusive = obj
                    .get("intrusive")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(is_alarm);
                let snoozed = obj
                    .get("snoozed")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                if kind == "countdown" {
                    if let Some(at_s) = at {
                        let rem = at_s - now;
                        next_deadline = Some(if rem >= 0.0 {
                            Instant::now() + Duration::from_secs_f64(rem)
                        } else {
                            Instant::now()
                        });
                    }
                }
                next_items.insert(
                    kind.clone(),
                    AlertItem {
                        seconds: secs_u64 as u32,
                        place,
                        sound,
                        intrusive,
                        snooze: snooze_u64 as u32,
                        name,
                        days,
                        at,
                        remaining,
                        finished,
                        snoozed,
                    },
                );
                next_order.push(kind.clone());
            }
        }
        // Mantener orden de alarmas consistente (alarm, alarm:2, alarm:3...)
        next_order.sort_by(|a, b| {
            let num = |s: &str| -> (u8, u32) {
                if s == "alarm" {
                    (0, 1)
                } else if let Some(rest) = s.strip_prefix("alarm:") {
                    (0, rest.parse::<u32>().unwrap_or(999))
                } else {
                    (1, 0)
                }
            };
            num(a).cmp(&num(b)).then_with(|| a.cmp(b))
        });

        self.items = next_items;
        self.order = next_order;
        self.deadline = next_deadline;
        self.loaded = true;
    }

    pub fn alarm_keys(&self) -> Vec<String> {
        self.order
            .iter()
            .filter(|k| is_alarm_key(k) && self.items.contains_key(*k))
            .cloned()
            .collect()
    }

    pub fn has_pending_alarms(&self) -> bool {
        self.items
            .iter()
            .any(|(k, it)| is_alarm_key(k) && (it.at.is_some() || it.finished.is_some()))
    }

    pub fn has_pending_countdown(&self) -> bool {
        self.items
            .get("countdown")
            .is_some_and(|it| it.at.is_some() || it.finished.is_some())
    }

    pub fn has_active_schedules(&self) -> bool {
        self.items.values().any(|it| it.at.is_some()) || !self.notices.is_empty()
    }

    pub fn new_alarm_key(&self) -> String {
        let mut key = "alarm".to_string();
        let mut n = 1u32;
        while self.items.contains_key(&key) {
            n += 1;
            key = format!("alarm:{n}");
        }
        key
    }

    pub fn options(&self, kind: &str) -> AlertOptions {
        let is_alarm = is_alarm_key(kind);
        if let Some(prev) = self.items.get(kind) {
            prev.options()
        } else {
            AlertOptions {
                place: if is_alarm { "center" } else { "bottom_right" }.to_string(),
                sound: if is_alarm {
                    "SystemExclamation"
                } else {
                    "SystemAsterisk"
                }
                .to_string(),
                intrusive: is_alarm,
                snooze: 5,
                name: String::new(),
                days: Vec::new(),
            }
        }
    }

    pub fn remaining(&self, kind: &str) -> f64 {
        let Some(item) = self.items.get(kind) else {
            return 0.0;
        };
        if item.at.is_none() {
            return item.remaining.unwrap_or(0.0);
        }
        if kind == "countdown" {
            if let Some(dl) = self.deadline {
                return dl
                    .checked_duration_since(Instant::now())
                    .map(|d| d.as_secs_f64())
                    .unwrap_or(0.0);
            }
        }
        (item.at.unwrap_or(0.0) - now_epoch_s()).max(0.0)
    }

    pub fn update_countdown_options(
        &mut self,
        opts: AlertOptions,
        config_path: &Path,
        dock_hwnd: HWND,
    ) {
        if let Some(it) = self.items.get_mut("countdown") {
            it.place = opts.place;
            it.sound = opts.sound;
            it.intrusive = opts.intrusive;
            it.snooze = opts.snooze.clamp(1, 60);
            self.persist(config_path, dock_hwnd);
        }
    }

    fn persist(&self, config_path: &Path, dock_hwnd: HWND) {
        let mut map = Map::new();
        for k in &self.order {
            if let Some(it) = self.items.get(k) {
                map.insert(k.clone(), it.to_json(is_alarm_key(k)));
            }
        }
        let val = Value::Object(map);
        if Config::mutate_file(config_path, |root| {
            root["widgets"]["stopwatch"]["time_alerts"] = val;
            Ok(())
        })
        .is_ok()
            && !dock_hwnd.0.is_null()
        {
            unsafe {
                let _ = PostMessageW(Some(dock_hwnd), WM_APP_RELOAD_CONFIG, WPARAM(0), LPARAM(0));
            }
        }
    }

    pub fn clear_notice(&mut self, kind: &str) {
        self.notices.remove(kind);
    }

    pub fn close_all(&mut self) {
        self.notices.clear();
    }

    pub fn start(
        &mut self,
        kind: &str,
        seconds: u32,
        opts: AlertOptions,
        config_path: &Path,
        dock_hwnd: HWND,
    ) {
        let is_alarm = is_alarm_key(kind);
        if is_alarm {
            if seconds >= 86_400 {
                return;
            }
        } else if seconds == 0 || seconds >= 360_000 {
            return;
        }
        self.clear_notice(kind);
        let now = now_epoch_s();
        let at = if is_alarm {
            let t = next_alarm(seconds, now, &opts.days);
            self.focus_alarm = Some(kind.to_string());
            t
        } else {
            self.deadline = Some(Instant::now() + Duration::from_secs(u64::from(seconds)));
            now + f64::from(seconds)
        };
        let mut days = opts.days;
        days.sort_unstable();
        days.dedup();
        self.items.insert(
            kind.to_string(),
            AlertItem {
                seconds,
                place: opts.place,
                sound: opts.sound,
                intrusive: opts.intrusive,
                snooze: opts.snooze.clamp(1, 60),
                name: opts.name.chars().take(40).collect(),
                days,
                at: Some(at),
                remaining: None,
                finished: None,
                snoozed: false,
            },
        );
        if !self.order.iter().any(|k| k == kind) {
            self.order.push(kind.to_string());
        }
        self.persist(config_path, dock_hwnd);
    }

    pub fn save_alarm(
        &mut self,
        kind: &str,
        seconds: u32,
        opts: AlertOptions,
        enabled: bool,
        config_path: &Path,
        dock_hwnd: HWND,
    ) {
        let mut clean_days = opts.days.clone();
        clean_days.sort_unstable();
        clean_days.dedup();
        let same_time = self
            .items
            .get(kind)
            .is_some_and(|it| it.seconds == seconds && it.days == clean_days && it.at.is_some());
        if enabled && !same_time {
            self.start(kind, seconds, opts, config_path, dock_hwnd);
            return;
        }
        self.clear_notice(kind);
        if enabled {
            if let Some(it) = self.items.get_mut(kind) {
                it.place = opts.place;
                it.sound = opts.sound;
                it.intrusive = opts.intrusive;
                it.snooze = opts.snooze.clamp(1, 60);
                it.name = opts.name.chars().take(40).collect();
                it.days = clean_days;
                it.finished = None;
            }
        } else {
            self.items.insert(
                kind.to_string(),
                AlertItem {
                    seconds,
                    place: opts.place,
                    sound: opts.sound,
                    intrusive: opts.intrusive,
                    snooze: opts.snooze.clamp(1, 60),
                    name: opts.name.chars().take(40).collect(),
                    days: clean_days,
                    at: None,
                    remaining: None,
                    finished: None,
                    snoozed: false,
                },
            );
            if !self.order.iter().any(|k| k == kind) {
                self.order.push(kind.to_string());
            }
        }
        self.focus_alarm = Some(kind.to_string());
        self.persist(config_path, dock_hwnd);
    }

    pub fn toggle_alarm(&mut self, kind: &str, config_path: &Path, dock_hwnd: HWND) {
        let Some(it) = self.items.get(kind).cloned() else {
            return;
        };
        let enabled = it.at.is_none() && it.finished.is_none();
        self.save_alarm(
            kind,
            it.seconds,
            it.options(),
            enabled,
            config_path,
            dock_hwnd,
        );
    }

    pub fn remove_alarm(&mut self, kind: &str, config_path: &Path, dock_hwnd: HWND) {
        self.clear_notice(kind);
        self.items.remove(kind);
        self.order.retain(|k| k != kind);
        self.persist(config_path, dock_hwnd);
    }

    pub fn pause_resume(&mut self, config_path: &Path, dock_hwnd: HWND) {
        let Some(it) = self.items.get("countdown").cloned() else {
            return;
        };
        if it.at.is_some() {
            let rem = self.remaining("countdown");
            if rem <= 0.0 {
                return;
            }
            if let Some(m) = self.items.get_mut("countdown") {
                m.at = None;
                m.remaining = Some(rem);
            }
            self.deadline = None;
        } else if let Some(rem) = it.remaining {
            if let Some(m) = self.items.get_mut("countdown") {
                m.remaining = None;
                m.at = Some(now_epoch_s() + rem);
            }
            self.deadline = Some(Instant::now() + Duration::from_secs_f64(rem.max(0.0)));
        } else {
            return;
        }
        self.persist(config_path, dock_hwnd);
    }

    pub fn dismiss(
        &mut self,
        kind: &str,
        minutes: Option<u32>,
        config_path: &Path,
        dock_hwnd: HWND,
    ) {
        let Some(it) = self.items.get(kind).cloned() else {
            return;
        };
        if let Some(min) = minutes {
            if !is_alarm_key(kind) || it.finished.is_none() || !(1..=60).contains(&min) {
                return;
            }
        }
        self.clear_notice(kind);
        let Some(m) = self.items.get_mut(kind) else {
            return;
        };
        let had_finished = m.finished.take().is_some();
        m.remaining = None;
        m.snoozed = false;
        if let Some(min) = minutes {
            let until = now_epoch_s() + f64::from(min) * 60.0;
            if m.at.is_none_or(|cur| until < cur) {
                m.at = Some(until);
                m.snoozed = true;
            }
        } else if !had_finished || m.days.is_empty() {
            m.at = None;
        }
        if kind == "countdown" {
            self.deadline = None;
        }
        self.persist(config_path, dock_hwnd);
    }

    fn alloc_tray_uid(&self, kind: &str) -> u32 {
        let mut uid = if is_alarm_key(kind) { 501u32 } else { 502u32 };
        let used: Vec<u32> = self
            .notices
            .values()
            .filter_map(|n| match n {
                ActiveNotice::Windows(w) => Some(w.uid),
                _ => None,
            })
            .collect();
        while used.contains(&uid) || (uid == 502 && is_alarm_key(kind)) {
            uid += 1;
        }
        uid
    }

    fn notify(&mut self, gfx: &GfxContext, owner_hwnd: HWND, kind: &str) {
        let Some(item) = self.items.get(kind).cloned() else {
            return;
        };
        self.clear_notice(kind);
        let is_alarm = is_alarm_key(kind);
        let title = if is_alarm {
            if item.name.trim().is_empty() {
                TITLE_ALARM.to_string()
            } else {
                item.name.clone()
            }
        } else {
            TITLE_COUNTDOWN.to_string()
        };
        let mut detail = if is_alarm {
            let fin = item.finished.unwrap_or_else(now_epoch_s);
            format!("Programada para las {}", format_time_hms(fin))
        } else {
            format!("Tiempo cumplido · {}", hms(f64::from(item.seconds)))
        };
        play_sound(&item.sound);

        if item.place == "windows" {
            if is_alarm {
                detail.push_str(&format!(". Pulsa para aplazar {} min.", item.snooze));
            }
            let uid = self.alloc_tray_uid(kind);
            if let Ok(wn) = WindowsNotice::create(owner_hwnd, uid, &title, &detail) {
                self.notices
                    .insert(kind.to_string(), ActiveNotice::Windows(wn));
            }
            return;
        }
        let occupied: Vec<(i32, i32, i32, i32)> = self
            .notices
            .values()
            .filter_map(|n| match n {
                ActiveNotice::Popup(p) => Some(p.rect),
                _ => None,
            })
            .collect();
        if let Ok(p) = PopupNotice::create(gfx, owner_hwnd, kind, &item, title, detail, &occupied) {
            self.notices
                .insert(kind.to_string(), ActiveNotice::Popup(p));
        }
    }

    /// Revisa vencimientos, clics en popups/bandeja, repetición sonora y autocierre discreto.
    /// Devuelve true si hubo algún cambio de estado visible en el widget.
    pub fn poll(
        &mut self,
        gfx: &GfxContext,
        owner_hwnd: HWND,
        config_path: &Path,
        dock_hwnd: HWND,
    ) -> bool {
        let mut changed = false;

        // 1. Procesar clics de notificaciones de Windows (Shell_NotifyIconW)
        let clicks = std::mem::take(&mut self.pending_tray_clicks);
        for (uid, ev) in clicks {
            // NIN_BALLOONUSERCLICK = WM_USER + 5 = 0x0405, WM_LBUTTONUP = 0x0202
            if ev == WM_USER + 5 || ev == 0x0202 {
                let target_kind = self.notices.iter().find_map(|(k, n)| match n {
                    ActiveNotice::Windows(w) if w.uid == uid => Some(k.clone()),
                    _ => None,
                });
                if let Some(kind) = target_kind {
                    let delay = if is_alarm_key(&kind) {
                        self.items.get(&kind).map(|it| it.snooze)
                    } else {
                        None
                    };
                    self.dismiss(&kind, delay, config_path, dock_hwnd);
                    changed = true;
                }
            }
        }

        // 2. Procesar acciones en popups Direct2D + repetición de sonido + auto-cierre
        let mut popup_actions: Vec<(String, Option<u32>)> = Vec::new();
        let mut to_close: Vec<String> = Vec::new();
        let now_i = Instant::now();
        for (kind, notice) in self.notices.iter_mut() {
            match notice {
                ActiveNotice::Popup(p) => {
                    if let Some(act) = p.pending_action.take() {
                        popup_actions.push((kind.clone(), act));
                    } else if p.intrusive {
                        if p.sound != "silent"
                            && now_i.duration_since(p.last_sound_at) >= Duration::from_secs(6)
                        {
                            play_sound(&p.sound);
                            p.last_sound_at = now_i;
                        }
                    } else if now_i.duration_since(p.created_at) >= Duration::from_secs(15) {
                        to_close.push(kind.clone());
                    }
                }
                ActiveNotice::Windows(w) => {
                    if now_i.duration_since(w.created_at) >= Duration::from_secs(60) {
                        to_close.push(kind.clone());
                    }
                }
            }
        }
        for kind in to_close {
            self.clear_notice(&kind);
        }
        for (kind, act) in popup_actions {
            self.dismiss(&kind, act, config_path, dock_hwnd);
            changed = true;
        }

        // 3. Disparar alarmas/temporizadores vencidos
        let due: Vec<String> = self
            .order
            .iter()
            .filter(|k| {
                self.items
                    .get(*k)
                    .is_some_and(|it| it.at.is_some() && self.remaining(k) <= 0.0)
            })
            .cloned()
            .collect();
        if !due.is_empty() {
            let now = now_epoch_s();
            for kind in &due {
                let is_alarm = is_alarm_key(kind);
                if let Some(it) = self.items.get_mut(kind) {
                    if let Some(old_at) = it.at.take() {
                        it.finished = Some(old_at);
                    }
                    it.snoozed = false;
                    if is_alarm {
                        if !it.days.is_empty() {
                            it.at = Some(next_alarm(it.seconds, now, &it.days));
                        }
                        self.focus_alarm = Some(kind.clone());
                    }
                }
                if kind == "countdown" {
                    self.deadline = None;
                }
            }
            self.persist(config_path, dock_hwnd);
            for kind in &due {
                self.notify(gfx, owner_hwnd, kind);
            }
            changed = true;
        }
        changed
    }
}

// ---------------------------------------------------------------------------
// Modal Direct2D para editar Alarma / Temporizador
// ---------------------------------------------------------------------------

pub enum AlertEditorAction {
    None,
    Save {
        seconds: u32,
        options: AlertOptions,
        enabled: bool,
    },
    Delete,
    Dismiss(Option<u32>),
    PauseResume,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EditorField {
    None,
    Name,
    Hour,
    Min,
    Sec,
    Snooze,
}

struct EditorState {
    surface: WindowSurface,
    brush: ID2D1SolidColorBrush,
    stroke: ID2D1StrokeStyle,
    gfx: *const GfxContext,
    w: i32,
    h: i32,
    dpi: f32,
    theme: MenuTheme,
    is_alarm: bool,
    is_existing: bool,
    is_active: bool,
    is_finished: bool,
    snooze_hint: u32,
    item_seconds: u32,
    item_days: Vec<u8>,
    item_at: Option<f64>,
    item_snoozed: bool,
    item_remaining: Option<f64>,
    deadline: Option<Instant>,
    enabled: bool,
    name: String,
    h_str: String,
    m_str: String,
    s_str: String,
    days: [bool; 7],
    place_idx: usize,
    sound_idx: usize,
    intrusive: bool,
    snooze_str: String,
    focus: EditorField,
    clear_on_digit: bool,
    error_msg: String,
    hover_id: u16,
    done: bool,
    result: AlertEditorAction,
    zones: Vec<(D2D_RECT_F, u16)>,
}

impl EditorState {
    fn parsed_time(&self) -> Option<u32> {
        let parse_part = |s: &str| -> Option<u32> {
            let t = s.trim();
            if t.is_empty() || t.len() > 2 || !t.chars().all(|c| c.is_ascii_digit()) {
                return None;
            }
            t.parse::<u32>().ok()
        };
        let h = parse_part(&self.h_str)?;
        let m = parse_part(&self.m_str)?;
        let s = parse_part(&self.s_str)?;
        let total = h * 3600 + m * 60 + s;
        let ok_h = if self.is_alarm {
            h <= 23
        } else {
            h <= 99 && total > 0
        };
        if m <= 59 && s <= 59 && ok_h {
            Some(total)
        } else {
            None
        }
    }

    fn selected_days(&self) -> Vec<u8> {
        (0..7u8).filter(|&i| self.days[i as usize]).collect()
    }

    fn adjust_num_field(&mut self, field: EditorField, delta: i32) {
        match field {
            EditorField::Hour => {
                let max_v = if self.is_alarm { 23i32 } else { 99i32 };
                let cur = self.h_str.trim().parse::<i32>().unwrap_or(0);
                let next = (cur + delta).rem_euclid(max_v + 1);
                self.h_str = format!("{next:02}");
            }
            EditorField::Min => {
                let cur = self.m_str.trim().parse::<i32>().unwrap_or(0);
                let next = (cur + delta).rem_euclid(60);
                self.m_str = format!("{next:02}");
            }
            EditorField::Sec => {
                let cur = self.s_str.trim().parse::<i32>().unwrap_or(0);
                let next = (cur + delta).rem_euclid(60);
                self.s_str = format!("{next:02}");
            }
            EditorField::Snooze => {
                let cur = self.snooze_str.trim().parse::<i32>().unwrap_or(5);
                let next = (cur + delta).clamp(1, 60);
                self.snooze_str = next.to_string();
            }
            _ => {}
        }
        self.error_msg.clear();
    }

    fn try_save(&mut self) {
        let Some(secs) = self.parsed_time() else {
            self.error_msg = "Revisa la hora o la duración.".to_string();
            return;
        };
        let snooze_val = self.snooze_str.trim().parse::<u32>().ok();
        let Some(snooze) = snooze_val.filter(|v| (1..=60).contains(v)) else {
            self.error_msg = "Elige de 1 a 60 minutos.".to_string();
            return;
        };
        let clean_name = self.name.split_whitespace().collect::<Vec<_>>().join(" ");
        if self.is_alarm && clean_name.chars().count() > 40 {
            self.error_msg = "El nombre admite hasta 40 caracteres.".to_string();
            return;
        }
        let opts = AlertOptions {
            place: PLACES[self.place_idx].0.to_string(),
            sound: SOUNDS[self.sound_idx].0.to_string(),
            intrusive: self.intrusive,
            snooze,
            name: if self.is_alarm {
                clean_name
            } else {
                String::new()
            },
            days: if self.is_alarm {
                self.selected_days()
            } else {
                Vec::new()
            },
        };
        self.result = AlertEditorAction::Save {
            seconds: secs,
            options: opts,
            enabled: if self.is_alarm { self.enabled } else { true },
        };
        self.done = true;
    }

    fn render(&mut self) {
        self.zones.clear();
        let mut extra_zones: Vec<(D2D_RECT_F, u16)> = Vec::new();
        let d = self.dpi;
        let w = self.w as f32;
        let h = self.h as f32;
        let pad = 20.0 * d;
        let gfx = unsafe { &*self.gfx };
        let ctx = &self.surface.d2d_ctx;
        self.surface.begin_draw();
        unsafe {
            ctx.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            ctx.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));
        }
        let card = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: 1.0,
                top: 1.0,
                right: w - 1.0,
                bottom: h - 1.0,
            },
            radiusX: 16.0 * d,
            radiusY: 16.0 * d,
        };
        set_rgba(&self.brush, BG_RGBA.0, BG_RGBA.1, BG_RGBA.2, BG_RGBA.3);
        unsafe { ctx.FillRoundedRectangle(&card, &self.brush) };
        set_rgba(
            &self.brush,
            BORDER_RGBA.0,
            BORDER_RGBA.1,
            BORDER_RGBA.2,
            BORDER_RGBA.3,
        );
        unsafe {
            ctx.DrawRoundedRectangle(&card, &self.brush, (1.1 * d).max(1.0), Some(&self.stroke))
        };

        let mut y = 14.0 * d;
        let title = if self.is_alarm {
            if self.is_existing {
                "Editar alarma"
            } else {
                "Nueva alarma"
            }
        } else {
            TITLE_COUNTDOWN
        };
        draw_txt(
            ctx,
            gfx,
            &self.brush,
            "Segoe UI",
            title,
            15.0 * d,
            true,
            0,
            false,
            D2D_RECT_F {
                left: pad,
                top: y,
                right: w - pad - 110.0 * d,
                bottom: y + 28.0 * d,
            },
            FG_RGBA,
        );
        // Switch "Activa" para alarmas
        if self.is_alarm {
            let sw_r = D2D_RECT_F {
                left: w - pad - 92.0 * d,
                top: y + 2.0 * d,
                right: w - pad,
                bottom: y + 26.0 * d,
            };
            draw_txt(
                ctx,
                gfx,
                &self.brush,
                "Segoe UI",
                "Activa",
                10.0 * d,
                false,
                0,
                false,
                D2D_RECT_F {
                    left: sw_r.left,
                    top: sw_r.top,
                    right: sw_r.right - 40.0 * d,
                    bottom: sw_r.bottom,
                },
                FG_RGBA,
            );
            let pill = D2D_RECT_F {
                left: sw_r.right - 36.0 * d,
                top: sw_r.top + 3.0 * d,
                right: sw_r.right,
                bottom: sw_r.bottom - 3.0 * d,
            };
            let pr = (pill.bottom - pill.top) * 0.5;
            if self.enabled {
                set_rgba(
                    &self.brush,
                    ACCENT_RGBA.0,
                    ACCENT_RGBA.1,
                    ACCENT_RGBA.2,
                    248,
                );
            } else {
                set_rgba(&self.brush, 120, 136, 160, 140);
            }
            unsafe {
                ctx.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: pill,
                        radiusX: pr,
                        radiusY: pr,
                    },
                    &self.brush,
                );
            }
            let kx = if self.enabled {
                pill.right - pr
            } else {
                pill.left + pr
            };
            let ky = (pill.top + pill.bottom) * 0.5;
            if self.enabled {
                set_rgba(&self.brush, 29, 22, 46, 255);
            } else {
                set_rgba(&self.brush, 230, 236, 246, 255);
            }
            unsafe {
                ctx.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: Vector2 { x: kx, y: ky },
                        radiusX: (pr - 2.5 * d).max(2.0),
                        radiusY: (pr - 2.5 * d).max(2.0),
                    },
                    &self.brush,
                );
            }
            self.zones.push((sw_r, 1));
        }
        y += 34.0 * d;

        // Nombre (solo alarmas)
        if self.is_alarm {
            draw_txt(
                ctx,
                gfx,
                &self.brush,
                "Segoe UI",
                "Nombre",
                9.8 * d,
                false,
                0,
                false,
                D2D_RECT_F {
                    left: pad,
                    top: y,
                    right: pad + 58.0 * d,
                    bottom: y + 32.0 * d,
                },
                MUTED_RGBA,
            );
            let nr = D2D_RECT_F {
                left: pad + 62.0 * d,
                top: y,
                right: w - pad,
                bottom: y + 32.0 * d,
            };
            let fbg = if self.focus == EditorField::Name {
                FIELD_FOCUS_RGBA
            } else {
                FIELD_RGBA
            };
            set_rgba(&self.brush, fbg.0, fbg.1, fbg.2, fbg.3);
            unsafe {
                ctx.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: nr,
                        radiusX: 10.0 * d,
                        radiusY: 10.0 * d,
                    },
                    &self.brush,
                );
            }
            if self.focus == EditorField::Name {
                set_rgba(
                    &self.brush,
                    ACCENT_RGBA.0,
                    ACCENT_RGBA.1,
                    ACCENT_RGBA.2,
                    180,
                );
                unsafe {
                    ctx.DrawRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: nr,
                            radiusX: 10.0 * d,
                            radiusY: 10.0 * d,
                        },
                        &self.brush,
                        1.0 * d,
                        Some(&self.stroke),
                    );
                }
            }
            let shown = if self.name.is_empty() && self.focus != EditorField::Name {
                "Alarma".to_string()
            } else if self.focus == EditorField::Name {
                format!("{}|", self.name)
            } else {
                self.name.clone()
            };
            draw_txt(
                ctx,
                gfx,
                &self.brush,
                "Segoe UI",
                &shown,
                10.8 * d,
                false,
                0,
                false,
                D2D_RECT_F {
                    left: nr.left + 10.0 * d,
                    top: nr.top,
                    right: nr.right - 10.0 * d,
                    bottom: nr.bottom,
                },
                if self.name.is_empty() && self.focus != EditorField::Name {
                    MUTED_RGBA
                } else {
                    FG_RGBA
                },
            );
            self.zones.push((nr, 2));
            y += 40.0 * d;
        }

        // Banner si ya venció
        if self.is_finished {
            let banner_txt = if self.is_alarm {
                "Alarma cumplida".to_string()
            } else {
                format!("Tiempo cumplido · {}", hms(f64::from(self.item_seconds)))
            };
            draw_txt(
                ctx,
                gfx,
                &self.brush,
                "Segoe UI",
                &banner_txt,
                10.0 * d,
                false,
                0,
                false,
                D2D_RECT_F {
                    left: pad,
                    top: y,
                    right: w - pad,
                    bottom: y + 18.0 * d,
                },
                MUTED_RGBA,
            );
            y += 22.0 * d;
            let gap = 8.0 * d;
            let bh = 30.0 * d;
            if self.is_alarm {
                let half = (w - pad * 2.0 - gap) * 0.5;
                let sr = D2D_RECT_F {
                    left: pad,
                    top: y,
                    right: pad + half,
                    bottom: y + bh,
                };
                self.draw_btn(
                    &mut extra_zones,
                    sr,
                    &format!("Aplazar {} min", self.snooze_hint),
                    3,
                    true,
                    false,
                );
                let dr = D2D_RECT_F {
                    left: pad + half + gap,
                    top: y,
                    right: w - pad,
                    bottom: y + bh,
                };
                self.draw_btn(&mut extra_zones, dr, "Descartar", 4, false, false);
            } else {
                let dr = D2D_RECT_F {
                    left: pad,
                    top: y,
                    right: w - pad,
                    bottom: y + bh,
                };
                self.draw_btn(&mut extra_zones, dr, "Descartar", 4, true, false);
            }
            y += 38.0 * d;
        } else if !self.is_alarm {
            let caption = if self.is_active {
                let rem = if let Some(r) = self.item_remaining {
                    r
                } else if let Some(dl) = self.deadline {
                    dl.checked_duration_since(Instant::now())
                        .map(|du| du.as_secs_f64())
                        .unwrap_or(0.0)
                } else {
                    0.0
                };
                format!(
                    "{}{}",
                    if self.item_remaining.is_some() {
                        "En pausa · "
                    } else {
                        "En curso · "
                    },
                    hms(rem)
                )
            } else {
                "Duración del temporizador".to_string()
            };
            draw_txt(
                ctx,
                gfx,
                &self.brush,
                "Segoe UI",
                &caption,
                9.8 * d,
                false,
                0,
                false,
                D2D_RECT_F {
                    left: pad,
                    top: y,
                    right: w - pad,
                    bottom: y + 18.0 * d,
                },
                MUTED_RGBA,
            );
            y += 22.0 * d;
        }

        // H:M:S selector
        let gap = 8.0 * d;
        let col_w = (w - pad * 2.0 - gap * 2.0) / 3.0;
        let parts = [
            (
                "Horas",
                &self.h_str.clone(),
                EditorField::Hour,
                10u16,
                11u16,
                12u16,
            ),
            (
                "Minutos",
                &self.m_str.clone(),
                EditorField::Min,
                13u16,
                14u16,
                15u16,
            ),
            (
                "Segundos",
                &self.s_str.clone(),
                EditorField::Sec,
                16u16,
                17u16,
                18u16,
            ),
        ];
        for (i, (lbl, val, field, id_box, id_minus, id_plus)) in parts.iter().enumerate() {
            let lx = pad + (i as f32) * (col_w + gap);
            draw_txt(
                ctx,
                gfx,
                &self.brush,
                "Segoe UI",
                lbl,
                9.0 * d,
                false,
                1,
                false,
                D2D_RECT_F {
                    left: lx,
                    top: y,
                    right: lx + col_w,
                    bottom: y + 16.0 * d,
                },
                MUTED_RGBA,
            );
            let br = D2D_RECT_F {
                left: lx,
                top: y + 18.0 * d,
                right: lx + col_w,
                bottom: y + 58.0 * d,
            };
            let fbg = if self.focus == *field {
                FIELD_FOCUS_RGBA
            } else {
                FIELD_RGBA
            };
            set_rgba(&self.brush, fbg.0, fbg.1, fbg.2, fbg.3);
            unsafe {
                ctx.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: br,
                        radiusX: 11.0 * d,
                        radiusY: 11.0 * d,
                    },
                    &self.brush,
                );
            }
            if self.focus == *field {
                set_rgba(
                    &self.brush,
                    ACCENT_RGBA.0,
                    ACCENT_RGBA.1,
                    ACCENT_RGBA.2,
                    190,
                );
                unsafe {
                    ctx.DrawRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: br,
                            radiusX: 11.0 * d,
                            radiusY: 11.0 * d,
                        },
                        &self.brush,
                        1.0 * d,
                        Some(&self.stroke),
                    );
                }
            }
            let minus_r = D2D_RECT_F {
                left: br.left + 2.0 * d,
                top: br.top + 4.0 * d,
                right: br.left + 22.0 * d,
                bottom: br.bottom - 4.0 * d,
            };
            let plus_r = D2D_RECT_F {
                left: br.right - 22.0 * d,
                top: br.top + 4.0 * d,
                right: br.right - 2.0 * d,
                bottom: br.bottom - 4.0 * d,
            };
            draw_txt(
                ctx,
                gfx,
                &self.brush,
                "Segoe UI",
                "−",
                13.0 * d,
                true,
                1,
                false,
                minus_r,
                if self.hover_id == *id_minus {
                    ACCENT_RGBA
                } else {
                    MUTED_RGBA
                },
            );
            draw_txt(
                ctx,
                gfx,
                &self.brush,
                "Consolas",
                val,
                18.0 * d,
                true,
                1,
                false,
                br,
                FG_RGBA,
            );
            draw_txt(
                ctx,
                gfx,
                &self.brush,
                "Segoe UI",
                "+",
                13.0 * d,
                true,
                1,
                false,
                plus_r,
                if self.hover_id == *id_plus {
                    ACCENT_RGBA
                } else {
                    MUTED_RGBA
                },
            );
            self.zones.push((br, *id_box));
            self.zones.push((minus_r, *id_minus));
            self.zones.push((plus_r, *id_plus));
        }
        y += 66.0 * d;

        // Días de repetición (solo alarmas)
        if self.is_alarm {
            let sel = self.selected_days();
            draw_txt(
                ctx,
                gfx,
                &self.brush,
                "Segoe UI",
                &format!("Repetir · {}", repeat_text(&sel)),
                9.6 * d,
                false,
                0,
                false,
                D2D_RECT_F {
                    left: pad,
                    top: y,
                    right: w - pad,
                    bottom: y + 18.0 * d,
                },
                MUTED_RGBA,
            );
            y += 22.0 * d;
            let dgap = 4.0 * d;
            let dw = (w - pad * 2.0 - dgap * 6.0) / 7.0;
            for (i, dname) in DAYS.iter().enumerate() {
                let dr = D2D_RECT_F {
                    left: pad + (i as f32) * (dw + dgap),
                    top: y,
                    right: pad + (i as f32) * (dw + dgap) + dw,
                    bottom: y + 32.0 * d,
                };
                let id = 20 + i as u16;
                let active = self.days[i];
                let hov = self.hover_id == id;
                let bg = if active {
                    if hov {
                        ACCENT_HOVER_RGBA
                    } else {
                        ACCENT_RGBA
                    }
                } else if hov {
                    SEC_HOVER_RGBA
                } else {
                    FIELD_RGBA
                };
                let fg = if active { BG_RGBA } else { FG_RGBA };
                set_rgba(&self.brush, bg.0, bg.1, bg.2, bg.3);
                unsafe {
                    ctx.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: dr,
                            radiusX: 9.0 * d,
                            radiusY: 9.0 * d,
                        },
                        &self.brush,
                    );
                }
                let short: String = dname.chars().take(2).collect();
                draw_txt(
                    ctx,
                    gfx,
                    &self.brush,
                    "Segoe UI",
                    &short,
                    9.8 * d,
                    true,
                    1,
                    false,
                    dr,
                    fg,
                );
                self.zones.push((dr, id));
            }
            y += 40.0 * d;
        } else if self.is_active {
            let pr = D2D_RECT_F {
                left: pad,
                top: y,
                right: w - pad,
                bottom: y + 30.0 * d,
            };
            let lbl = if self.item_remaining.is_some() {
                "Reanudar"
            } else {
                "Pausar"
            };
            self.draw_btn(&mut extra_zones, pr, lbl, 5, false, false);
            y += 38.0 * d;
        }

        // Mostrar aviso en
        draw_txt(
            ctx,
            gfx,
            &self.brush,
            "Segoe UI",
            "Mostrar aviso en",
            9.6 * d,
            false,
            0,
            false,
            D2D_RECT_F {
                left: pad,
                top: y,
                right: w - pad,
                bottom: y + 18.0 * d,
            },
            MUTED_RGBA,
        );
        y += 20.0 * d;
        let place_r = D2D_RECT_F {
            left: pad,
            top: y,
            right: w - pad,
            bottom: y + 32.0 * d,
        };
        self.draw_combo(
            &mut extra_zones,
            place_r,
            place_label(PLACES[self.place_idx].0),
            30,
        );
        y += 38.0 * d;

        // Intrusivo toggle
        let native = PLACES[self.place_idx].0 == "windows";
        let intr_r = D2D_RECT_F {
            left: pad,
            top: y,
            right: w - pad,
            bottom: y + 24.0 * d,
        };
        let chk_r = D2D_RECT_F {
            left: pad,
            top: y + 4.0 * d,
            right: pad + 16.0 * d,
            bottom: y + 20.0 * d,
        };
        set_rgba(
            &self.brush,
            if self.intrusive && !native {
                ACCENT_RGBA.0
            } else {
                FIELD_RGBA.0
            },
            if self.intrusive && !native {
                ACCENT_RGBA.1
            } else {
                FIELD_RGBA.1
            },
            if self.intrusive && !native {
                ACCENT_RGBA.2
            } else {
                FIELD_RGBA.2
            },
            if native { 110 } else { 255 },
        );
        unsafe {
            ctx.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: chk_r,
                    radiusX: 4.0 * d,
                    radiusY: 4.0 * d,
                },
                &self.brush,
            );
        }
        if self.intrusive && !native {
            draw_txt(
                ctx,
                gfx,
                &self.brush,
                "Segoe UI",
                "✓",
                10.0 * d,
                true,
                1,
                false,
                chk_r,
                BG_RGBA,
            );
        }
        draw_txt(
            ctx,
            gfx,
            &self.brush,
            "Segoe UI",
            "Intrusivo · repetir hasta responder",
            9.8 * d,
            false,
            0,
            false,
            D2D_RECT_F {
                left: chk_r.right + 8.0 * d,
                top: intr_r.top,
                right: intr_r.right,
                bottom: intr_r.bottom,
            },
            if native {
                (148, 163, 184, 140)
            } else {
                FG_RGBA
            },
        );
        if !native {
            self.zones.push((intr_r, 31));
        }
        y += 24.0 * d;

        let hint = if native {
            "Windows controla la visibilidad y duración."
        } else if self.intrusive {
            "Se mantiene al frente hasta responder."
        } else {
            "Discreto · 15 segundos sin quitar el foco."
        };
        draw_txt(
            ctx,
            gfx,
            &self.brush,
            "Segoe UI",
            hint,
            9.0 * d,
            false,
            0,
            false,
            D2D_RECT_F {
                left: pad,
                top: y,
                right: w - pad,
                bottom: y + 18.0 * d,
            },
            MUTED_RGBA,
        );
        y += 24.0 * d;

        // Sonido + Probar
        draw_txt(
            ctx,
            gfx,
            &self.brush,
            "Segoe UI",
            "Sonido",
            9.6 * d,
            false,
            0,
            false,
            D2D_RECT_F {
                left: pad,
                top: y,
                right: w - pad,
                bottom: y + 18.0 * d,
            },
            MUTED_RGBA,
        );
        y += 20.0 * d;
        let test_w = 82.0 * d;
        let sound_r = D2D_RECT_F {
            left: pad,
            top: y,
            right: w - pad - test_w - 8.0 * d,
            bottom: y + 32.0 * d,
        };
        self.draw_combo(
            &mut extra_zones,
            sound_r,
            sound_label(SOUNDS[self.sound_idx].0),
            32,
        );
        let test_r = D2D_RECT_F {
            left: sound_r.right + 8.0 * d,
            top: y,
            right: w - pad,
            bottom: y + 32.0 * d,
        };
        self.draw_btn(&mut extra_zones, test_r, "Probar", 33, false, false);
        y += 40.0 * d;

        // Aplazar (solo alarmas)
        if self.is_alarm {
            draw_txt(
                ctx,
                gfx,
                &self.brush,
                "Segoe UI",
                "Aplazar de 1 a 60 min",
                9.8 * d,
                false,
                0,
                false,
                D2D_RECT_F {
                    left: pad,
                    top: y,
                    right: w - pad - 104.0 * d,
                    bottom: y + 32.0 * d,
                },
                MUTED_RGBA,
            );
            let sr = D2D_RECT_F {
                left: w - pad - 98.0 * d,
                top: y,
                right: w - pad,
                bottom: y + 32.0 * d,
            };
            let sbg = if self.focus == EditorField::Snooze {
                FIELD_FOCUS_RGBA
            } else {
                FIELD_RGBA
            };
            set_rgba(&self.brush, sbg.0, sbg.1, sbg.2, sbg.3);
            unsafe {
                ctx.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: sr,
                        radiusX: 10.0 * d,
                        radiusY: 10.0 * d,
                    },
                    &self.brush,
                );
            }
            let minus_r = D2D_RECT_F {
                left: sr.left + 2.0 * d,
                top: sr.top,
                right: sr.left + 28.0 * d,
                bottom: sr.bottom,
            };
            let plus_r = D2D_RECT_F {
                left: sr.right - 28.0 * d,
                top: sr.top,
                right: sr.right - 2.0 * d,
                bottom: sr.bottom,
            };
            draw_txt(
                ctx,
                gfx,
                &self.brush,
                "Segoe UI",
                "−",
                12.0 * d,
                true,
                1,
                false,
                minus_r,
                MUTED_RGBA,
            );
            draw_txt(
                ctx,
                gfx,
                &self.brush,
                "Segoe UI",
                &self.snooze_str,
                11.0 * d,
                true,
                1,
                false,
                sr,
                FG_RGBA,
            );
            draw_txt(
                ctx,
                gfx,
                &self.brush,
                "Segoe UI",
                "+",
                12.0 * d,
                true,
                1,
                false,
                plus_r,
                MUTED_RGBA,
            );
            self.zones.push((sr, 40));
            self.zones.push((minus_r, 41));
            self.zones.push((plus_r, 42));
            y += 40.0 * d;
        }

        // Summary / Error
        let (summary_txt, summary_col) = if !self.error_msg.is_empty() {
            (self.error_msg.clone(), ERR_FG_RGBA)
        } else if self.is_alarm {
            let txt = match self.parsed_time() {
                None => "Usa el formato de 24 horas".to_string(),
                Some(_) if !self.enabled => "Desactivada".to_string(),
                Some(secs) => {
                    let sel = self.selected_days();
                    let same = secs == self.item_seconds && sel == self.item_days;
                    let when = if same {
                        self.item_at
                            .unwrap_or_else(|| next_alarm(secs, now_epoch_s(), &sel))
                    } else {
                        next_alarm(secs, now_epoch_s(), &sel)
                    };
                    let pref = if same && self.item_snoozed {
                        "Aplazada"
                    } else {
                        "Próxima"
                    };
                    format!("{pref} · {}", format_day_month_hms(when))
                }
            };
            (txt, ACCENT_RGBA)
        } else {
            (String::new(), MUTED_RGBA)
        };
        if !summary_txt.is_empty() {
            draw_txt(
                ctx,
                gfx,
                &self.brush,
                "Segoe UI",
                &summary_txt,
                9.8 * d,
                false,
                0,
                false,
                D2D_RECT_F {
                    left: pad,
                    top: y,
                    right: w - pad,
                    bottom: y + 20.0 * d,
                },
                summary_col,
            );
        }

        // Footer buttons
        let fby = h - pad - 34.0 * d;
        let half = (w - pad * 2.0 - 8.0 * d) * 0.5;
        let left_r = D2D_RECT_F {
            left: pad,
            top: fby,
            right: pad + half,
            bottom: fby + 34.0 * d,
        };
        let right_r = D2D_RECT_F {
            left: pad + half + 8.0 * d,
            top: fby,
            right: w - pad,
            bottom: fby + 34.0 * d,
        };
        if self.is_alarm && self.is_existing {
            self.draw_btn(&mut extra_zones, left_r, "Eliminar", 50, false, true);
        } else if self.is_active {
            self.draw_btn(&mut extra_zones, left_r, "Detener", 51, false, false);
        } else {
            self.draw_btn(&mut extra_zones, left_r, "Volver", 52, false, false);
        }
        let action_lbl = if self.is_alarm {
            if self.is_existing {
                "Guardar"
            } else {
                "Programar"
            }
        } else if self.is_active {
            "Guardar"
        } else {
            "Iniciar"
        };
        self.draw_btn(&mut extra_zones, right_r, action_lbl, 53, true, false);
        self.zones.extend(extra_zones);

        let _ = self.surface.end_draw_and_present();
    }

    fn draw_btn(
        &self,
        zones: &mut Vec<(D2D_RECT_F, u16)>,
        r: D2D_RECT_F,
        text: &str,
        id: u16,
        primary: bool,
        danger: bool,
    ) {
        let d = self.dpi;
        let hov = self.hover_id == id;
        let (bg, fg) = if primary {
            (
                if hov {
                    PRIMARY_HOVER_RGBA
                } else {
                    PRIMARY_RGBA
                },
                FG_RGBA,
            )
        } else if danger {
            (
                if hov {
                    DANGER_HOVER_RGBA
                } else {
                    DANGER_BG_RGBA
                },
                DANGER_FG_RGBA,
            )
        } else {
            (if hov { SEC_HOVER_RGBA } else { SEC_BG_RGBA }, FG_RGBA)
        };
        set_rgba(&self.brush, bg.0, bg.1, bg.2, bg.3);
        unsafe {
            self.surface.d2d_ctx.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: r,
                    radiusX: 10.0 * d,
                    radiusY: 10.0 * d,
                },
                &self.brush,
            );
        }
        let gfx = unsafe { &*self.gfx };
        draw_txt(
            &self.surface.d2d_ctx,
            gfx,
            &self.brush,
            "Segoe UI",
            text,
            10.2 * d,
            true,
            1,
            false,
            r,
            fg,
        );
        zones.push((r, id));
    }

    fn draw_combo(&self, zones: &mut Vec<(D2D_RECT_F, u16)>, r: D2D_RECT_F, text: &str, id: u16) {
        let d = self.dpi;
        let hov = self.hover_id == id;
        let bg = if hov { FIELD_FOCUS_RGBA } else { FIELD_RGBA };
        set_rgba(&self.brush, bg.0, bg.1, bg.2, bg.3);
        unsafe {
            self.surface.d2d_ctx.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: r,
                    radiusX: 10.0 * d,
                    radiusY: 10.0 * d,
                },
                &self.brush,
            );
        }
        let gfx = unsafe { &*self.gfx };
        draw_txt(
            &self.surface.d2d_ctx,
            gfx,
            &self.brush,
            "Segoe UI",
            text,
            10.0 * d,
            false,
            0,
            false,
            D2D_RECT_F {
                left: r.left + 12.0 * d,
                top: r.top,
                right: r.right - 26.0 * d,
                bottom: r.bottom,
            },
            FG_RGBA,
        );
        draw_txt(
            &self.surface.d2d_ctx,
            gfx,
            &self.brush,
            "Segoe UI",
            "▾",
            10.0 * d,
            false,
            1,
            false,
            D2D_RECT_F {
                left: r.right - 24.0 * d,
                top: r.top,
                right: r.right - 6.0 * d,
                bottom: r.bottom,
            },
            ACCENT_RGBA,
        );
        zones.push((r, id));
    }
}

fn ensure_editor_class() -> Result<(), String> {
    static INIT: OnceLock<Result<(), String>> = OnceLock::new();
    INIT.get_or_init(|| {
        let hinst = unsafe { GetModuleHandleW(None) }.map_err(|e| e.to_string())?;
        let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.map_err(|e| e.to_string())?;
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(editor_wndproc),
            hInstance: hinst.into(),
            hCursor: cursor,
            lpszClassName: EDITOR_CLASS,
            ..Default::default()
        };
        if unsafe { RegisterClassExW(&wc) } == 0 {
            return Err("RegisterClassExW(AliothTimeAlertEditorWnd) falló".to_string());
        }
        Ok(())
    })
    .clone()
}

unsafe extern "system" fn editor_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut EditorState;
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let st = unsafe { &mut *ptr };
    match msg {
        WM_PAINT => {
            let _ = unsafe { ValidateRect(Some(hwnd), None) };
            st.render();
            LRESULT(0)
        }
        WM_TIMER => {
            if !st.is_alarm && st.is_active {
                st.render();
            }
            LRESULT(0)
        }
        WM_SETCURSOR => {
            let cid = if st.hover_id != 0 {
                IDC_HAND
            } else {
                IDC_ARROW
            };
            if let Ok(cur) = unsafe { LoadCursorW(None, cid) } {
                unsafe { SetCursor(Some(cur)) };
                return LRESULT(1);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_MOUSEMOVE => {
            let mut tme = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            let _ = unsafe { TrackMouseEvent(&mut tme) };
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let hov = st
                .zones
                .iter()
                .rev()
                .find(|(r, _)| pt_in(x, y, *r))
                .map(|(_, id)| *id)
                .unwrap_or(0);
            if hov != st.hover_id {
                st.hover_id = hov;
                st.render();
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            if st.hover_id != 0 {
                st.hover_id = 0;
                st.render();
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) as u16) as i16;
            let step = if delta > 0 { 1 } else { -1 };
            let field = match st.hover_id {
                10..=12 => EditorField::Hour,
                13..=15 => EditorField::Min,
                16..=18 => EditorField::Sec,
                40..=42 => EditorField::Snooze,
                _ => st.focus,
            };
            if matches!(
                field,
                EditorField::Hour | EditorField::Min | EditorField::Sec | EditorField::Snooze
            ) {
                st.adjust_num_field(field, step);
                st.render();
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let hit = st
                .zones
                .iter()
                .rev()
                .find(|(r, _)| pt_in(x, y, *r))
                .map(|(_, id)| *id)
                .unwrap_or(0);
            match hit {
                1 => {
                    st.enabled = !st.enabled;
                    st.error_msg.clear();
                }
                2 => st.focus = EditorField::Name,
                3 => {
                    st.result = AlertEditorAction::Dismiss(Some(st.snooze_hint));
                    st.done = true;
                }
                4 => {
                    st.result = AlertEditorAction::Dismiss(None);
                    st.done = true;
                }
                5 => {
                    st.result = AlertEditorAction::PauseResume;
                    st.done = true;
                }
                10 => {
                    st.focus = EditorField::Hour;
                    st.clear_on_digit = true;
                }
                11 => st.adjust_num_field(EditorField::Hour, -1),
                12 => st.adjust_num_field(EditorField::Hour, 1),
                13 => {
                    st.focus = EditorField::Min;
                    st.clear_on_digit = true;
                }
                14 => st.adjust_num_field(EditorField::Min, -1),
                15 => st.adjust_num_field(EditorField::Min, 1),
                16 => {
                    st.focus = EditorField::Sec;
                    st.clear_on_digit = true;
                }
                17 => st.adjust_num_field(EditorField::Sec, -1),
                18 => st.adjust_num_field(EditorField::Sec, 1),
                20..=26 => {
                    let i = (hit - 20) as usize;
                    st.days[i] = !st.days[i];
                }
                30 => {
                    let mut pt = POINT::default();
                    let _ =
                        unsafe { windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut pt) };
                    let entries: Vec<MenuEntry> = PLACES
                        .iter()
                        .enumerate()
                        .map(|(i, (_, lbl))| MenuEntry::checked(i + 1, *lbl, i == st.place_idx))
                        .collect();
                    if let Some(pick) =
                        unsafe { show_dock_menu(&*st.gfx, hwnd, pt, &entries, st.theme) }
                    {
                        st.place_idx = (pick - 1).min(PLACES.len() - 1);
                    }
                }
                31 => st.intrusive = !st.intrusive,
                32 => {
                    let mut pt = POINT::default();
                    let _ =
                        unsafe { windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut pt) };
                    let entries: Vec<MenuEntry> = SOUNDS
                        .iter()
                        .enumerate()
                        .map(|(i, (_, lbl))| MenuEntry::checked(i + 1, *lbl, i == st.sound_idx))
                        .collect();
                    if let Some(pick) =
                        unsafe { show_dock_menu(&*st.gfx, hwnd, pt, &entries, st.theme) }
                    {
                        st.sound_idx = (pick - 1).min(SOUNDS.len() - 1);
                    }
                }
                33 => play_sound(SOUNDS[st.sound_idx].0),
                40 => {
                    st.focus = EditorField::Snooze;
                    st.clear_on_digit = true;
                }
                41 => st.adjust_num_field(EditorField::Snooze, -1),
                42 => st.adjust_num_field(EditorField::Snooze, 1),
                50 => {
                    let lbl = if st.name.trim().is_empty() {
                        format!("{}:{}:{}", st.h_str, st.m_str, st.s_str)
                    } else {
                        st.name.trim().to_string()
                    };
                    let msg_w: Vec<u16> = format!("¿Eliminar «{lbl}»?")
                        .encode_utf16()
                        .chain(std::iter::once(0))
                        .collect();
                    let title_w: Vec<u16> = "Eliminar alarma"
                        .encode_utf16()
                        .chain(std::iter::once(0))
                        .collect();
                    if unsafe {
                        MessageBoxW(
                            Some(hwnd),
                            PCWSTR(msg_w.as_ptr()),
                            PCWSTR(title_w.as_ptr()),
                            MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2,
                        )
                    } == windows::Win32::UI::WindowsAndMessaging::IDYES
                    {
                        st.result = AlertEditorAction::Delete;
                        st.done = true;
                    }
                }
                51 => {
                    st.result = AlertEditorAction::Dismiss(None);
                    st.done = true;
                }
                52 => {
                    st.done = true;
                }
                53 => st.try_save(),
                _ => st.focus = EditorField::None,
            }
            st.render();
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            let ctrl = (unsafe { GetKeyState(0x11) } as u16 & 0x8000) != 0;
            match vk {
                0x1B => st.done = true, // Esc
                0x0D => st.try_save(),  // Enter
                0x08 => {
                    // Backspace
                    match st.focus {
                        EditorField::Name => {
                            st.name.pop();
                        }
                        EditorField::Hour => {
                            st.h_str.pop();
                            st.clear_on_digit = false;
                        }
                        EditorField::Min => {
                            st.m_str.pop();
                            st.clear_on_digit = false;
                        }
                        EditorField::Sec => {
                            st.s_str.pop();
                            st.clear_on_digit = false;
                        }
                        EditorField::Snooze => {
                            st.snooze_str.pop();
                            st.clear_on_digit = false;
                        }
                        _ => {}
                    }
                    st.error_msg.clear();
                    st.render();
                }
                0x26 => {
                    // Up
                    st.adjust_num_field(st.focus, 1);
                    st.render();
                }
                0x28 => {
                    // Down
                    st.adjust_num_field(st.focus, -1);
                    st.render();
                }
                0x56 if ctrl && st.focus == EditorField::Name => {
                    if let Some(pasted) = paste_text_from_clipboard() {
                        let clean = pasted.replace(['\r', '\n'], " ");
                        let room = 40usize.saturating_sub(st.name.chars().count());
                        st.name.extend(clean.chars().take(room));
                        st.render();
                    }
                }
                0x41 if ctrl && st.focus == EditorField::Name => {
                    st.name.clear();
                    st.render();
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_CHAR => {
            if let Some(ch) = char::from_u32(wparam.0 as u32) {
                if !ch.is_control() {
                    match st.focus {
                        EditorField::Name => {
                            if st.name.chars().count() < 40 {
                                st.name.push(ch);
                                st.error_msg.clear();
                                st.render();
                            }
                        }
                        EditorField::Hour
                        | EditorField::Min
                        | EditorField::Sec
                        | EditorField::Snooze
                            if ch.is_ascii_digit() =>
                        {
                            let buf = match st.focus {
                                EditorField::Hour => &mut st.h_str,
                                EditorField::Min => &mut st.m_str,
                                EditorField::Sec => &mut st.s_str,
                                _ => &mut st.snooze_str,
                            };
                            if st.clear_on_digit || buf.len() >= 2 {
                                buf.clear();
                                st.clear_on_digit = false;
                            }
                            buf.push(ch);
                            st.error_msg.clear();
                            st.render();
                        }
                        _ => {}
                    }
                }
            }
            LRESULT(0)
        }
        WM_CLOSE | WM_DESTROY => {
            st.done = true;
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

pub fn open_time_alert_editor(
    gfx: &GfxContext,
    owner_hwnd: HWND,
    cfg: &Config,
    kind: &str,
    existing: Option<&AlertItem>,
    defaults: &AlertOptions,
    countdown_deadline: Option<Instant>,
) -> AlertEditorAction {
    if ensure_editor_class().is_err() {
        return AlertEditorAction::None;
    }
    let dpi = system_dpi_scale();
    let is_alarm = is_alarm_key(kind);
    let is_existing = existing.is_some();
    let is_active = existing.is_some_and(|it| it.at.is_some() || it.remaining.is_some());
    let is_finished = existing.is_some_and(|it| it.finished.is_some());
    let init_secs = existing.map(|it| it.seconds).unwrap_or_else(|| {
        if is_alarm {
            let (_, _, _, h, m, _, _) = local_datetime_from_epoch(now_epoch_s() + 300.0);
            h * 3600 + m * 60
        } else {
            300
        }
    });
    let h_val = init_secs / 3600;
    let m_val = (init_secs / 60) % 60;
    let s_val = init_secs % 60;
    let mut days_arr = [false; 7];
    for &dd in &defaults.days {
        if dd < 7 {
            days_arr[dd as usize] = true;
        }
    }
    let place_idx = PLACES
        .iter()
        .position(|(k, _)| *k == defaults.place)
        .unwrap_or(if is_alarm { 0 } else { 4 });
    let sound_idx = SOUNDS
        .iter()
        .position(|(k, _)| *k == defaults.sound)
        .unwrap_or(if is_alarm { 1 } else { 0 });

    let w = (352.0 * dpi).round() as i32;
    let base_h = if is_alarm { 478.0 } else { 376.0 }
        + if is_finished { 58.0 } else { 0.0 }
        + if !is_alarm && is_active { 38.0 } else { 0.0 };
    let h = (base_h * dpi).round() as i32;
    let work = monitor_work_area(owner_hwnd);
    let (x, y) = base_position(work, dpi, w, h, "center");

    let Ok(hinst) = (unsafe { GetModuleHandleW(None) }) else {
        return AlertEditorAction::None;
    };
    let Ok(hwnd) = (unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP,
            EDITOR_CLASS,
            w!("Alioth Time Alert Editor"),
            WS_POPUP,
            x,
            y,
            w,
            h,
            Some(owner_hwnd),
            None,
            Some(hinst.into()),
            None,
        )
    }) else {
        return AlertEditorAction::None;
    };
    set_native_blur(hwnd, false, Some((w, h, (16.0 * dpi).round() as i32)));
    let Ok(surface) = gfx.create_window_surface(hwnd, w as u32, h as u32) else {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        return AlertEditorAction::None;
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
        return AlertEditorAction::None;
    };
    let Ok(stroke) = gfx.create_round_stroke_style() else {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        return AlertEditorAction::None;
    };

    let st = Box::new(EditorState {
        surface,
        brush,
        stroke,
        gfx: gfx as *const GfxContext,
        w,
        h,
        dpi,
        theme: MenuTheme::from_config(cfg),
        is_alarm,
        is_existing,
        is_active,
        is_finished,
        snooze_hint: existing.map(|it| it.snooze).unwrap_or(defaults.snooze),
        item_seconds: init_secs,
        item_days: defaults.days.clone(),
        item_at: existing.and_then(|it| it.at),
        item_snoozed: existing.is_some_and(|it| it.snoozed),
        item_remaining: existing.and_then(|it| it.remaining),
        deadline: countdown_deadline,
        enabled: !is_existing || is_active || is_finished,
        name: defaults.name.clone(),
        h_str: format!("{h_val:02}"),
        m_str: format!("{m_val:02}"),
        s_str: format!("{s_val:02}"),
        days: days_arr,
        place_idx,
        sound_idx,
        intrusive: defaults.intrusive,
        snooze_str: defaults.snooze.to_string(),
        focus: if is_alarm {
            EditorField::Name
        } else {
            EditorField::Min
        },
        clear_on_digit: !is_alarm,
        error_msg: String::new(),
        hover_id: 0,
        done: false,
        result: AlertEditorAction::None,
        zones: Vec::new(),
    });
    let raw_st = Box::into_raw(st);
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, raw_st as isize);
        let _ = EnableWindow(owner_hwnd, false);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(Some(hwnd));
        if !is_alarm && is_active {
            let _ = SetTimer(Some(hwnd), 1, 500, None);
        }
        (*raw_st).render();
    }

    let mut msg = MSG::default();
    loop {
        if unsafe { (*raw_st).done } {
            break;
        }
        let ret = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        if ret.0 <= 0 {
            break;
        }
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    // Drain stray queued messages for this modal
    while unsafe { PeekMessageW(&mut msg, Some(hwnd), 0, 0, PM_REMOVE) }.as_bool() {}

    unsafe {
        let _ = EnableWindow(owner_hwnd, true);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        let _ = DestroyWindow(hwnd);
        let _ = SetForegroundWindow(owner_hwnd);
    }
    let st = unsafe { Box::from_raw(raw_st) };
    st.result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alarm_key_validation_matches_python() {
        assert!(is_alarm_key("alarm"));
        assert!(is_alarm_key("alarm:2"));
        assert!(is_alarm_key("alarm:15"));
        assert!(!is_alarm_key("countdown"));
        assert!(!is_alarm_key("alarm:"));
        assert!(!is_alarm_key("alarm:abc"));
    }

    #[test]
    fn repeat_text_formats_all_presets() {
        assert_eq!(repeat_text(&[]), "Una vez");
        assert_eq!(repeat_text(&[0, 1, 2, 3, 4, 5, 6]), "Todos los días");
        assert_eq!(repeat_text(&[0, 1, 2, 3, 4]), "Lunes a viernes");
        assert_eq!(repeat_text(&[5, 6]), "Fin de semana");
        assert_eq!(repeat_text(&[0, 2, 4]), "Lun · Mié · Vie");
    }

    #[test]
    fn hms_rounds_up_like_math_ceil() {
        assert_eq!(hms(0.0), "00:00:00");
        assert_eq!(hms(0.1), "00:00:01");
        assert_eq!(hms(61.0), "00:01:01");
        assert_eq!(hms(3661.2), "01:01:02");
    }

    #[test]
    fn next_alarm_handles_midnight_and_weekdays() {
        // 2026-12-25 10:00:00 UTC (Viernes = 4)
        let fri_10 = (days_from_civil(2026, 12, 25) * 86_400 + 10 * 3600) as f64;
        // Alarma 11:00 hoy -> mismo día
        let t1 = next_alarm_with_offset(11 * 3600, fri_10, &[], 0);
        assert_eq!(t1 as i64 - fri_10 as i64, 3600);
        // Alarma 09:00 ya pasó -> sábado 09:00 (+23h)
        let t2 = next_alarm_with_offset(9 * 3600, fri_10, &[], 0);
        assert_eq!(t2 as i64 - fri_10 as i64, 23 * 3600);
        // Solo lunes..viernes, alarma 09:00 ya pasó -> lunes 09:00 (+71h)
        let t3 = next_alarm_with_offset(9 * 3600, fri_10, &[0, 1, 2, 3, 4], 0);
        assert_eq!(t3 as i64 - fri_10 as i64, 71 * 3600);
    }

    #[test]
    fn snooze_preserves_repeat_days() {
        let mut mgr = TimeAlertsManager::new();
        let days = vec![0, 1, 2, 3, 4];
        mgr.items.insert(
            "alarm".to_string(),
            AlertItem {
                seconds: 8 * 3600,
                place: "center".to_string(),
                sound: "silent".to_string(),
                intrusive: true,
                snooze: 5,
                name: "Reunión".to_string(),
                days: days.clone(),
                at: None,
                remaining: None,
                finished: Some(now_epoch_s() - 1.0),
                snoozed: false,
            },
        );
        mgr.order.push("alarm".to_string());
        let tmp = std::env::temp_dir().join("alioth_time_alert_snooze_test.json");
        let _ = std::fs::write(&tmp, "{}");
        mgr.dismiss("alarm", Some(5), &tmp, HWND::default());
        let _ = std::fs::remove_file(&tmp);
        let it = mgr.items.get("alarm").unwrap();
        assert!(it.snoozed);
        assert_eq!(it.days, days);
        assert!(it.at.is_some());
        assert!(it.finished.is_none());
    }

    #[test]
    fn popup_position_stacks_six_nonoverlapping_popups() {
        let work = (0, 0, 1920, 1040);
        let w = 336;
        let h = 154;
        let mut occupied: Vec<(i32, i32, i32, i32)> = Vec::new();
        for _ in 0..6 {
            let (x, y) = popup_position(work, 1.0, w, h, "bottom_right", &occupied);
            assert!(x >= work.0 && x + w <= work.2 && y >= work.1 && y + h <= work.3);
            for &(ox, oy, ow, oh) in &occupied {
                let overlaps = ox < x + w && x < ox + ow && oy < y + h && y < oy + oh;
                assert!(!overlaps, "overlap between ({x},{y}) and ({ox},{oy})");
            }
            occupied.push((x, y, w, h));
        }
    }
}
