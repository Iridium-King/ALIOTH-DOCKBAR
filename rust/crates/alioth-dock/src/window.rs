use crate::autohide::{
    set_dock_topmost, AutohideController, TIMER_AUTOHIDE_WATCH_ID, WM_APP_EDGE_TRIGGER,
};
use crate::effects::{
    draw_over_icon, draw_under_icon, launch_effect_duration, EffectManager, ItemEffectPose,
    LaunchEffectKind,
};
use crate::flyout::{
    ungroup_in_config, FlyoutEvent, GroupFlyout, TIMER_FLYOUT_WATCH_ID, TIMER_GROUP_HOVER_ID,
};
use crate::gfx::{parse_hex_color, parse_hex_rgb, GfxContext};
use crate::icons::{
    draw_action_vector_icon, draw_battery_icon, draw_group_fallback_icon, load_dock_items,
    reload_bitmaps, sync_dock_items, BatteryCache, DockItemEntry,
};
use crate::launch::{execute_item, open_file_location, shell_exec};
use crate::layout::{ItemKind, LayoutConfig, LayoutItem, RectF, WaveAnimator};
use crate::settings_server::{
    self, WM_APP_OPEN_SETTINGS, WM_APP_PREVIEW_EFFECT, WM_APP_RELOAD_CONFIG, WM_APP_REVEAL_DOCK,
};
use alioth_core::config::Config;
use std::collections::HashMap;
use std::ffi::c_void;
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    ID2D1SolidColorBrush, ID2D1StrokeStyle, D2D1_DRAW_TEXT_OPTIONS_NONE,
    D2D1_INTERPOLATION_MODE_MULTI_SAMPLE_LINEAR, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteTextFormat, IDWriteTextLayout, DWRITE_MEASURING_MODE_NATURAL,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_METRICS,
    DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, CreateRectRgn, CreateRoundRectRgn, DeleteObject, GetMonitorInfoW,
    MonitorFromPoint, ScreenToClient, SetWindowRgn, ValidateRect, HRGN, MONITORINFO,
    MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, GetCursorPos, GetMessageW, GetWindowLongPtrW, KillTimer, LoadCursorW,
    PeekMessageW, PostQuitMessage, RegisterClassExW, SetForegroundWindow, SetTimer,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, TrackPopupMenu, TranslateMessage, CREATESTRUCTW,
    CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, HICON, IDC_ARROW, MF_SEPARATOR, MF_STRING, PM_REMOVE,
    SWP_NOACTIVATE, SWP_NOZORDER, SW_SHOWNOACTIVATE, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON,
    WM_CREATE, WM_DESTROY, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCCREATE, WM_PAINT, WM_QUIT,
    WM_RBUTTONUP, WM_TIMER, WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows_numerics::Vector2;

const WM_MOUSELEAVE: u32 = 0x02A3;
const TIMER_CLOCK_ID: usize = 1;
const TIMER_SHOW_DESKTOP_Z_ID: usize = 5;

const CMD_OPEN_ITEM: usize = 1001;
const CMD_PICK_ICON: usize = 1002;
const CMD_OPEN_SETTINGS: usize = 1003;
const CMD_EXIT: usize = 1004;
const CMD_RUN_ADMIN: usize = 1005;
const CMD_OPEN_LOCATION: usize = 1006;
const CMD_UNGROUP_FOLDER: usize = 1007;

struct GeneralPolicy {
    position: String,
    autohide: bool,
    autohide_delay: f64,
    edge_trigger_thickness: i32,
}

impl GeneralPolicy {
    fn from_config(cfg: &Config) -> Self {
        let pos_raw = cfg
            .get_str("general", "position", "bottom")
            .trim()
            .to_ascii_lowercase();
        let position = match pos_raw.as_str() {
            "top" | "bottom" | "left" | "right" => pos_raw,
            _ => "bottom".to_string(),
        };
        Self {
            position,
            autohide: cfg.get_bool("general", "autohide", true),
            autohide_delay: cfg
                .get_f64("general", "autohide_delay", 1.2)
                .clamp(0.15, 10.0),
            edge_trigger_thickness: cfg
                .get_i64("general", "edge_trigger_thickness", 4)
                .clamp(1, 16) as i32,
        }
    }
}

struct AppearanceStyle {
    layout_cfg: LayoutConfig,
    edge_offset: i32,
    bg_color: D2D1_COLOR_F,
    border_enabled: bool,
    border_color: D2D1_COLOR_F,
    border_width: f32,
    round_all_corners: bool,
    show_labels: bool,
    label_bg: D2D1_COLOR_F,
    label_border: D2D1_COLOR_F,
    label_fg: D2D1_COLOR_F,
    label_font_family: String,
    label_font_size: f32,
    label_bold: bool,
    label_italic: bool,
    separator_color: D2D1_COLOR_F,
    separator_width: f32,
    clock_24h: bool,
    clock_color: D2D1_COLOR_F,
    clock_font_family: String,
    clock_font_scale: f32,
    clock_font_bold: bool,
    clock_font_italic: bool,
    battery_style: String,
    effect_duration: f64,
    effect_base_rgb: (u8, u8, u8),
    effect_hi_rgb: (u8, u8, u8),
}

impl AppearanceStyle {
    fn from_config(cfg: &Config, position: &str) -> Self {
        let base_icon_size = cfg.get_f64("appearance", "base_icon_size", 96.0).max(24.0);
        let max_zoom = cfg.get_f64("appearance", "max_zoom", 1.85).max(1.0);
        let wave_radius = cfg.get_f64("appearance", "wave_radius", 140.0).max(24.0);
        let icon_spacing = cfg.get_f64("appearance", "icon_spacing", 15.0).max(0.0);
        let pad_x = cfg.get_f64("appearance", "dock_padding_x", 16.0).max(4.0);
        let pad_y = cfg.get_f64("appearance", "dock_padding_y", 8.0).max(2.0);
        let bg_scale = cfg
            .get_f64("appearance", "dock_bg_scale", 1.0)
            .clamp(0.4, 1.5);
        let bg_tilt = cfg
            .get_f64("appearance", "dock_bg_tilt", 0.0)
            .clamp(0.0, 40.0);
        let corner_radius = cfg.get_f64("appearance", "corner_radius", 24.0).max(0.0);
        let edge_offset = cfg.get_i64("appearance", "edge_offset", 0).clamp(0, 120) as i32;

        let bg_hex = cfg.get_str("appearance", "bg_color", "#1e222d");
        let bg_opacity = cfg.get_f64("appearance", "bg_opacity", 0.78) as f32;
        let border_enabled = cfg.get_bool("appearance", "border_enabled", true);
        let border_hex = cfg.get_str("appearance", "border_color", "#ffffff");
        let border_opacity = cfg.get_f64("appearance", "border_opacity", 0.24) as f32;
        let border_width = cfg
            .get_f64("appearance", "border_width", 1.0)
            .clamp(1.0, 6.0) as f32;
        let round_all_corners = cfg.get_bool("appearance", "round_all_corners", true);

        let show_labels = cfg.get_bool("appearance", "show_labels", true);
        let lbl_bg_hex = cfg.get_str("appearance", "label_bg", "#121318");
        let lbl_bg_op = cfg
            .get_f64("appearance", "label_bg_opacity", 0.90)
            .clamp(0.0, 1.0) as f32;
        let lbl_fg_hex = cfg.get_str("appearance", "label_fg", "#ffffff");
        let label_font_family = cfg
            .get_str("appearance", "label_font_family", "Segoe UI")
            .to_string();
        let label_font_size = cfg
            .get_f64("appearance", "label_font_size", 27.0)
            .clamp(8.0, 36.0) as f32;
        let label_bold = cfg.get_bool("appearance", "label_bold", true);
        let label_italic = cfg.get_bool("appearance", "label_italic", false);

        let sep_hex = cfg.get_str("appearance", "separator_color", "#ffffff");
        let sep_op = cfg
            .get_f64("appearance", "separator_opacity", 0.32)
            .clamp(0.05, 1.0) as f32;
        let separator_width = cfg
            .get_f64("appearance", "separator_width", 2.0)
            .clamp(1.0, 6.0) as f32;

        let clock_24h = cfg.get_bool("appearance", "dock_clock_24h", true);
        let clock_hex = cfg.get_str("appearance", "dock_clock_color", "#f8fafc");
        let clock_font_family = cfg
            .get_str("appearance", "dock_clock_font_family", "Segoe UI")
            .to_string();
        let clock_font_scale = cfg
            .get_f64("appearance", "dock_clock_font_scale", 1.0)
            .clamp(0.6, 1.8) as f32;
        let clock_font_bold = cfg.get_bool("appearance", "dock_clock_font_bold", true);
        let clock_font_italic = cfg.get_bool("appearance", "dock_clock_font_italic", false);
        let battery_style = cfg
            .get_str("appearance", "dock_battery_style", "ring")
            .to_string();

        let effect_duration = launch_effect_duration(cfg);
        let (er, eg, eb) =
            parse_hex_rgb(cfg.get_str("appearance", "launch_effect_color", "#0078d4"));
        let effect_hi_rgb = (
            er.saturating_add(55),
            eg.saturating_add(115),
            eb.saturating_add(45),
        );

        Self {
            layout_cfg: LayoutConfig {
                base_icon_size,
                max_zoom,
                wave_radius,
                icon_spacing,
                pad_x,
                pad_y,
                bg_scale,
                bg_tilt,
                corner_radius,
                top_dock: position == "top",
            },
            edge_offset,
            bg_color: parse_hex_color(bg_hex, bg_opacity.max(0.02)),
            border_enabled,
            border_color: parse_hex_color(border_hex, border_opacity),
            border_width,
            round_all_corners,
            show_labels,
            label_bg: parse_hex_color(lbl_bg_hex, lbl_bg_op),
            label_border: D2D1_COLOR_F {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 0.22 * lbl_bg_op,
            },
            label_fg: parse_hex_color(lbl_fg_hex, 1.0),
            label_font_family,
            label_font_size,
            label_bold,
            label_italic,
            separator_color: parse_hex_color(sep_hex, sep_op),
            separator_width,
            clock_24h,
            clock_color: parse_hex_color(clock_hex, 1.0),
            clock_font_family,
            clock_font_scale,
            clock_font_bold,
            clock_font_italic,
            battery_style,
            effect_duration,
            effect_base_rgb: (er, eg, eb),
            effect_hi_rgb,
        }
    }
}

struct RenderResources {
    pill_bg: ID2D1SolidColorBrush,
    pill_border: ID2D1SolidColorBrush,
    separator: ID2D1SolidColorBrush,
    label_bg: ID2D1SolidColorBrush,
    label_border: ID2D1SolidColorBrush,
    label_fg: ID2D1SolidColorBrush,
    clock_bg: ID2D1SolidColorBrush,
    clock_border: ID2D1SolidColorBrush,
    clock_fg: ID2D1SolidColorBrush,
    placeholder_bg: ID2D1SolidColorBrush,
    placeholder_border: ID2D1SolidColorBrush,
    placeholder_fg: ID2D1SolidColorBrush,
    fx_brush: ID2D1SolidColorBrush,
    round_stroke: ID2D1StrokeStyle,
    label_text_format: IDWriteTextFormat,
    last_label_layout: Option<(String, IDWriteTextLayout, f64, f64)>,
    clock_formats: HashMap<u32, IDWriteTextFormat>,
    placeholder_formats: HashMap<u32, IDWriteTextFormat>,
}

impl RenderResources {
    fn new(gfx: &GfxContext, style: &AppearanceStyle) -> Result<Self, String> {
        let ctx = &gfx.d2d_ctx;
        let brush = |c: &D2D1_COLOR_F| -> Result<ID2D1SolidColorBrush, String> {
            unsafe { ctx.CreateSolidColorBrush(c, None) }
                .map_err(|e| format!("CreateSolidColorBrush: {e}"))
        };

        let clock_bg_c = D2D1_COLOR_F {
            r: 0.08,
            g: 0.10,
            b: 0.15,
            a: 0.72,
        };
        let clock_border_c = D2D1_COLOR_F {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 0.22,
        };
        let ph_bg_c = D2D1_COLOR_F {
            r: 0.16,
            g: 0.20,
            b: 0.29,
            a: 0.85,
        };
        let ph_border_c = D2D1_COLOR_F {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 0.25,
        };
        let ph_fg_c = D2D1_COLOR_F {
            r: 0.94,
            g: 0.96,
            b: 0.99,
            a: 0.95,
        };

        let label_text_format = gfx.create_text_format(
            &style.label_font_family,
            style.label_font_size,
            style.label_bold,
            style.label_italic,
        )?;
        let round_stroke = gfx.create_round_stroke_style()?;

        Ok(Self {
            pill_bg: brush(&style.bg_color)?,
            pill_border: brush(&style.border_color)?,
            separator: brush(&style.separator_color)?,
            label_bg: brush(&style.label_bg)?,
            label_border: brush(&style.label_border)?,
            label_fg: brush(&style.label_fg)?,
            clock_bg: brush(&clock_bg_c)?,
            clock_border: brush(&clock_border_c)?,
            clock_fg: brush(&style.clock_color)?,
            placeholder_bg: brush(&ph_bg_c)?,
            placeholder_border: brush(&ph_border_c)?,
            placeholder_fg: brush(&ph_fg_c)?,
            fx_brush: brush(&ph_fg_c)?,
            round_stroke,
            label_text_format,
            last_label_layout: None,
            clock_formats: HashMap::new(),
            placeholder_formats: HashMap::new(),
        })
    }

    fn get_clock_format(
        &mut self,
        gfx: &GfxContext,
        style: &AppearanceStyle,
        size_px: u32,
    ) -> Option<IDWriteTextFormat> {
        if !self.clock_formats.contains_key(&size_px) {
            if self.clock_formats.len() >= 64 {
                self.clock_formats.clear();
            }
            if let Ok(fmt) = gfx.create_text_format(
                &style.clock_font_family,
                size_px as f32,
                style.clock_font_bold,
                style.clock_font_italic,
            ) {
                unsafe {
                    let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
                    let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                    let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                }
                self.clock_formats.insert(size_px, fmt);
            }
        }
        self.clock_formats.get(&size_px).cloned()
    }

    fn get_placeholder_format(
        &mut self,
        gfx: &GfxContext,
        size_px: u32,
    ) -> Option<IDWriteTextFormat> {
        if !self.placeholder_formats.contains_key(&size_px) {
            if self.placeholder_formats.len() >= 64 {
                self.placeholder_formats.clear();
            }
            if let Ok(fmt) = gfx.create_text_format("Segoe UI", size_px as f32, true, false) {
                unsafe {
                    let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
                    let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                    let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                }
                self.placeholder_formats.insert(size_px, fmt);
            }
        }
        self.placeholder_formats.get(&size_px).cloned()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RegionMode {
    RestPill(i32, i32, i32, i32),
    Expanded(i32, i32, i32, i32),
}

struct WindowInputState {
    shell_hook_msg: u32,
    mouse_inside: bool,
    mouse_entered: bool,
    mouse_left: bool,
    tracking_leave: bool,
    cursor_local_x: Option<f64>,
    cursor_local_y: Option<f64>,
    pending_click: Option<(f64, f64)>,
    pending_context_menu: Option<(f64, f64)>,
    dirty: bool,
    clock_tick: bool,
    autohide_watch_tick: bool,
    group_hover_tick: bool,
    flyout_watch_tick: bool,
    show_desktop_z_tick: bool,
    reload_config: bool,
    preview_effect: bool,
    reveal_dock: bool,
    open_settings: bool,
    edge_triggered: bool,
    pending_shell_hook: Option<usize>,
}

fn compute_window_bounds(
    style: &AppearanceStyle,
    position: &str,
    y_offset: i32,
) -> (i32, i32, i32, i32) {
    let (mon, work) = primary_monitor_and_work_area();
    let base_rect = if y_offset != 0 { work } else { mon };
    let win_w = (base_rect.right - base_rect.left).max(400);
    let label_reserve = if style.show_labels {
        f64::from(style.label_font_size) * 1.6 + 34.0
    } else {
        28.0
    };
    let win_h = (style.layout_cfg.base_icon_size * style.layout_cfg.max_zoom
        + label_reserve
        + style.layout_cfg.pad_y * 2.0)
        .ceil() as i32;
    let win_x = base_rect.left;
    let win_y = if y_offset != 0 {
        work.bottom - win_h - y_offset
    } else if position == "top" {
        mon.top + 32 + style.edge_offset
    } else {
        mon.bottom - win_h - style.edge_offset
    };
    (win_x, win_y, win_w, win_h)
}

fn file_mtime(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).ok()?.modified().ok()
}

pub fn run_dock(
    mut cfg: Config,
    y_offset: i32,
    start_settings_server: bool,
    open_settings_on_start: bool,
    log: &mut dyn FnMut(&str),
) -> Result<(), String> {
    let mut policy = GeneralPolicy::from_config(&cfg);
    let mut style = AppearanceStyle::from_config(&cfg, &policy.position);
    let (mut win_x, mut win_y, mut win_w, mut win_h) =
        compute_window_bounds(&style, &policy.position, y_offset);
    let mut last_cfg_mtime = file_mtime(cfg.path());

    let mut input = Box::new(WindowInputState {
        shell_hook_msg: 0,
        mouse_inside: false,
        mouse_entered: false,
        mouse_left: false,
        tracking_leave: false,
        cursor_local_x: None,
        cursor_local_y: None,
        pending_click: None,
        pending_context_menu: None,
        dirty: true,
        clock_tick: false,
        autohide_watch_tick: false,
        group_hover_tick: false,
        flyout_watch_tick: false,
        show_desktop_z_tick: false,
        reload_config: false,
        preview_effect: false,
        reveal_dock: false,
        open_settings: false,
        edge_triggered: false,
        pending_shell_hook: None,
    });

    let hwnd = create_dock_window(win_x, win_y, win_w, win_h, &mut input)?;
    let notify_hwnd = hwnd.0 as usize;
    log(&format!(
        "[Window] Ventana creada ({win_w}x{win_h} en {win_x},{win_y}, pos={})",
        policy.position
    ));

    let mut autohide = AutohideController::new(hwnd, policy.autohide, y_offset);
    input.shell_hook_msg = autohide.shell_hook_msg();

    if start_settings_server {
        match settings_server::ensure_started(cfg.path(), notify_hwnd) {
            Ok(srv) => log(&format!(
                "[Settings] Servidor HTTP iniciado en http://127.0.0.1:{}/",
                srv.port()
            )),
            Err(e) => log(&format!("[Settings] Error iniciando servidor HTTP: {e}")),
        }
    }
    if open_settings_on_start {
        match settings_server::open_settings_ui(cfg.path(), notify_hwnd, None, None, None) {
            Ok(port) => log(&format!(
                "[Settings] Panel abierto al inicio en http://127.0.0.1:{port}/"
            )),
            Err(e) => log(&format!("[Settings] Error abriendo panel al inicio: {e}")),
        }
    }

    let mut gfx = GfxContext::new(hwnd, win_w as u32, win_h as u32)?;
    let mut res = RenderResources::new(&gfx, &style)?;
    log("[Gfx] Direct3D11 + Direct2D + DirectComposition inicializados");

    let mut items = load_dock_items(
        &cfg,
        &gfx.d2d_ctx,
        style.layout_cfg.base_icon_size,
        style.layout_cfg.max_zoom,
        log,
    );
    log(&format!("[Items] Cargados {} elementos", items.len()));

    let mut layout_items: Vec<LayoutItem> = items.iter().map(|it| it.layout.clone()).collect();
    let mut animator = WaveAnimator::new(layout_items.len(), style.layout_cfg.base_icon_size);
    let (mut expanded_bounds, mut rest_pill) =
        compute_expanded_region_bounds(&layout_items, &style.layout_cfg, win_w, win_h);
    let mut last_region: Option<RegionMode> = None;

    let mut effect_mgr = EffectManager::new();
    let mut battery_cache = BatteryCache::new();
    let mut active_flyout: Option<GroupFlyout> = None;
    let mut hover_group_candidate: Option<usize> = None;
    let mut flyout_watch_armed = false;
    let context_menu_open = false;

    let (mon_rect, _) = primary_monitor_and_work_area();
    autohide.update_policy(
        policy.autohide,
        y_offset,
        mon_rect,
        &policy.position,
        policy.edge_trigger_thickness,
        win_x + rest_pill.x1.floor() as i32,
        win_x + rest_pill.x2.ceil() as i32,
    );

    schedule_next_minute_timer(hwnd);
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }

    render_frame(
        hwnd,
        &cfg,
        &mut gfx,
        &mut res,
        &style,
        &mut items,
        &layout_items,
        &mut animator,
        &mut effect_mgr,
        &mut battery_cache,
        active_flyout.is_some(),
        win_w as f64,
        win_h as f64,
        false,
        expanded_bounds,
        &mut last_region,
        log,
    )?;
    input.dirty = false;

    // Si inicia con autohide=true y hay ventanas abiertas, arranca discretamente detrás de apps
    if autohide.enabled {
        autohide.tuck();
    }

    let mut animating = false;
    let mut busy = false;
    let mut last_tick = Instant::now();

    loop {
        if busy {
            let mut msg = Default::default();
            while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
                if msg.message == WM_QUIT {
                    drop(active_flyout.take());
                    unsafe {
                        let _ = DestroyWindow(hwnd);
                    }
                    return Ok(());
                }
                unsafe {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        } else {
            let mut msg = Default::default();
            let ret = unsafe { GetMessageW(&mut msg, None, 0, 0) };
            if ret.0 <= 0 {
                drop(active_flyout.take());
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                return Ok(());
            }
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
                if msg.message == WM_QUIT {
                    drop(active_flyout.take());
                    unsafe {
                        let _ = DestroyWindow(hwnd);
                    }
                    return Ok(());
                }
                unsafe {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            last_tick = Instant::now();
        }

        if input.edge_triggered {
            input.edge_triggered = false;
            autohide.reveal();
            autohide.sync_watch_timer(
                input.mouse_inside,
                active_flyout.is_some(),
                context_menu_open,
            );
            input.dirty = true;
        }

        if input.reveal_dock {
            input.reveal_dock = false;
            let cur_mtime = file_mtime(cfg.path());
            if cur_mtime != last_cfg_mtime {
                input.reload_config = true;
            }
            autohide.reveal();
            autohide.sync_watch_timer(
                input.mouse_inside,
                active_flyout.is_some(),
                context_menu_open,
            );
            input.dirty = true;
        }

        if input.open_settings {
            input.open_settings = false;
            if let Err(e) =
                settings_server::open_settings_ui(cfg.path(), notify_hwnd, None, None, None)
            {
                log(&format!(
                    "[Settings] Error abriendo configuración por mensaje: {e}"
                ));
            }
        }

        if input.mouse_entered {
            input.mouse_entered = false;
            autohide.on_dock_mouse_enter();
            let cur_mtime = file_mtime(cfg.path());
            if cur_mtime != last_cfg_mtime {
                input.reload_config = true;
            }
        }

        if input.mouse_left {
            input.mouse_left = false;
            cancel_group_hover_timer(hwnd, &mut hover_group_candidate);
            autohide.on_dock_mouse_leave(
                active_flyout.is_some(),
                context_menu_open,
                effect_mgr.is_active(),
            );
        }

        if input.reload_config {
            input.reload_config = false;
            last_cfg_mtime = file_mtime(cfg.path());
            close_flyout(hwnd, &mut active_flyout, &mut flyout_watch_armed);
            if let Err(e) = reload_config_in_place(
                hwnd,
                &mut cfg,
                y_offset,
                &mut policy,
                &mut style,
                &mut win_x,
                &mut win_y,
                &mut win_w,
                &mut win_h,
                &mut gfx,
                &mut res,
                &mut items,
                &mut layout_items,
                &mut animator,
                &mut expanded_bounds,
                &mut rest_pill,
                &mut last_region,
                &mut autohide,
                log,
            ) {
                log(&format!("[Config] Error en recarga en vivo: {e}"));
            } else {
                input.dirty = true;
            }
        }

        if input.preview_effect {
            input.preview_effect = false;
            let cur_mtime = file_mtime(cfg.path());
            if cur_mtime != last_cfg_mtime {
                last_cfg_mtime = cur_mtime;
                let _ = reload_config_in_place(
                    hwnd,
                    &mut cfg,
                    y_offset,
                    &mut policy,
                    &mut style,
                    &mut win_x,
                    &mut win_y,
                    &mut win_w,
                    &mut win_h,
                    &mut gfx,
                    &mut res,
                    &mut items,
                    &mut layout_items,
                    &mut animator,
                    &mut expanded_bounds,
                    &mut rest_pill,
                    &mut last_region,
                    &mut autohide,
                    log,
                );
            }
            autohide.reveal();
            autohide.last_leave_at = Instant::now() + Duration::from_millis(1600);
            autohide.sync_watch_timer(
                input.mouse_inside,
                active_flyout.is_some(),
                context_menu_open,
            );

            let candidates: Vec<&str> = items
                .iter()
                .filter(|it| {
                    matches!(
                        it.layout.kind,
                        ItemKind::App | ItemKind::Group | ItemKind::Action
                    ) && !it.id.is_empty()
                })
                .map(|it| it.id.as_str())
                .collect();
            if !candidates.is_empty() {
                let mid = candidates[candidates.len() / 2];
                effect_mgr.trigger(mid, &cfg, true);
                log(&format!(
                    "[Effects] Vista previa ejecutada en ítem '{}' ({:?})",
                    mid,
                    LaunchEffectKind::from_config(&cfg)
                ));
                input.dirty = true;
            }
        }

        if let Some(sh_wparam) = input.pending_shell_hook.take() {
            autohide.handle_shell_hook(
                sh_wparam,
                input.mouse_inside,
                active_flyout.as_ref().map(|f| f.hwnd),
                context_menu_open,
                effect_mgr.is_active(),
            );
        }

        if input.show_desktop_z_tick {
            input.show_desktop_z_tick = false;
            unsafe {
                let _ = KillTimer(Some(hwnd), TIMER_SHOW_DESKTOP_Z_ID);
            }
            if autohide.is_revealed || !autohide.enabled {
                set_dock_topmost(hwnd);
            } else {
                autohide.sync_tucked_zorder();
            }
        }

        if input.autohide_watch_tick {
            input.autohide_watch_tick = false;
            if autohide.on_watch_tick(
                policy.autohide_delay,
                input.mouse_inside,
                active_flyout.is_some(),
                context_menu_open,
                effect_mgr.is_active(),
            ) {
                close_flyout(hwnd, &mut active_flyout, &mut flyout_watch_armed);
                autohide.tuck();
                input.mouse_inside = false;
                input.dirty = true;
            }
        }

        if let Some((cx, cy)) = input.pending_click.take() {
            cancel_group_hover_timer(hwnd, &mut hover_group_candidate);
            if let Some(idx) = hit_test_item(&animator.last_rects, cx, cy) {
                if items[idx].layout.kind == ItemKind::Group {
                    let grp_id = items[idx].id.clone();
                    effect_mgr.trigger(&grp_id, &cfg, false);
                    let toggle_off = active_flyout
                        .as_ref()
                        .is_some_and(|fl| fl.group_id == grp_id);
                    if toggle_off {
                        close_flyout(hwnd, &mut active_flyout, &mut flyout_watch_armed);
                        autohide.sync_watch_timer(input.mouse_inside, false, context_menu_open);
                    } else {
                        open_group_at_index(
                            hwnd,
                            &gfx,
                            &cfg,
                            &policy.position,
                            win_x,
                            win_y,
                            &items,
                            &animator.last_rects,
                            idx,
                            &mut active_flyout,
                            &mut flyout_watch_armed,
                            log,
                        );
                        autohide.disarm_watch_timer();
                    }
                    input.dirty = true;
                } else {
                    close_flyout(hwnd, &mut active_flyout, &mut flyout_watch_armed);
                    let it = &items[idx];
                    let outcome = execute_item(
                        it.layout.kind,
                        &it.name,
                        &it.target,
                        &it.args,
                        &it.action_type,
                        it.run_as_admin,
                        cfg.path(),
                        notify_hwnd,
                        log,
                    );
                    if outcome.executed {
                        effect_mgr.trigger(&it.id, &cfg, false);
                        input.dirty = true;
                    }
                    if outcome.post_show_desktop {
                        unsafe {
                            let _ = SetTimer(Some(hwnd), TIMER_SHOW_DESKTOP_Z_ID, 180, None);
                        }
                    }
                }
            }
        }

        if let Some((cx, cy)) = input.pending_context_menu.take() {
            cancel_group_hover_timer(hwnd, &mut hover_group_candidate);
            close_flyout(hwnd, &mut active_flyout, &mut flyout_watch_armed);
            autohide.disarm_watch_timer();
            let menu_act = handle_context_menu(
                hwnd,
                cx,
                cy,
                &items,
                &animator.last_rects,
                cfg.path(),
                notify_hwnd,
                log,
            );
            match menu_act {
                ContextMenuResult::None => {}
                ContextMenuResult::LaunchedItem {
                    idx,
                    post_show_desktop,
                } => {
                    if let Some(it) = items.get(idx) {
                        effect_mgr.trigger(&it.id, &cfg, false);
                        input.dirty = true;
                    }
                    if post_show_desktop {
                        unsafe {
                            let _ = SetTimer(Some(hwnd), TIMER_SHOW_DESKTOP_Z_ID, 180, None);
                        }
                    }
                }
                ContextMenuResult::OpenGroup(idx) => {
                    if let Some(it) = items.get(idx) {
                        effect_mgr.trigger(&it.id, &cfg, false);
                    }
                    open_group_at_index(
                        hwnd,
                        &gfx,
                        &cfg,
                        &policy.position,
                        win_x,
                        win_y,
                        &items,
                        &animator.last_rects,
                        idx,
                        &mut active_flyout,
                        &mut flyout_watch_armed,
                        log,
                    );
                    input.dirty = true;
                }
                ContextMenuResult::ReloadConfig => {
                    input.reload_config = true;
                    input.dirty = true;
                }
            }
            autohide.last_leave_at = Instant::now();
            autohide.sync_watch_timer(input.mouse_inside, active_flyout.is_some(), false);
        }

        if input.group_hover_tick {
            input.group_hover_tick = false;
            unsafe {
                let _ = KillTimer(Some(hwnd), TIMER_GROUP_HOVER_ID);
            }
            if let Some(cand_idx) = hover_group_candidate.take() {
                if input.mouse_inside
                    && !context_menu_open
                    && animator.hovered_index == Some(cand_idx)
                    && items
                        .get(cand_idx)
                        .is_some_and(|it| it.layout.kind == ItemKind::Group)
                {
                    let already_same = active_flyout
                        .as_ref()
                        .is_some_and(|fl| fl.group_id == items[cand_idx].id);
                    if !already_same {
                        open_group_at_index(
                            hwnd,
                            &gfx,
                            &cfg,
                            &policy.position,
                            win_x,
                            win_y,
                            &items,
                            &animator.last_rects,
                            cand_idx,
                            &mut active_flyout,
                            &mut flyout_watch_armed,
                            log,
                        );
                        autohide.disarm_watch_timer();
                        input.dirty = true;
                    }
                }
            }
        }

        if input.flyout_watch_tick {
            input.flyout_watch_tick = false;
            let hov_dock_id = if input.mouse_inside {
                animator
                    .hovered_index
                    .and_then(|i| items.get(i))
                    .map(|it| it.id.as_str())
            } else {
                None
            };
            let dismiss = active_flyout
                .as_mut()
                .is_some_and(|fl| fl.should_dismiss(input.mouse_inside, hov_dock_id));
            if dismiss {
                close_flyout(hwnd, &mut active_flyout, &mut flyout_watch_armed);
                autohide.last_leave_at = Instant::now();
                autohide.sync_watch_timer(input.mouse_inside, false, context_menu_open);
                input.dirty = true;
            }
        }

        if let Some(fl) = active_flyout.as_mut() {
            match fl.poll_and_render(cfg.path(), notify_hwnd, log) {
                Ok(FlyoutEvent::None) => {}
                Ok(FlyoutEvent::CloseRequested) => {
                    close_flyout(hwnd, &mut active_flyout, &mut flyout_watch_armed);
                    autohide.last_leave_at = Instant::now();
                    autohide.sync_watch_timer(input.mouse_inside, false, context_menu_open);
                    input.dirty = true;
                }
                Ok(FlyoutEvent::ReloadConfig) => {
                    close_flyout(hwnd, &mut active_flyout, &mut flyout_watch_armed);
                    input.reload_config = true;
                    input.dirty = true;
                }
                Ok(FlyoutEvent::LaunchChild {
                    group_id,
                    child,
                    as_admin,
                }) => {
                    close_flyout(hwnd, &mut active_flyout, &mut flyout_watch_armed);
                    let outcome = execute_item(
                        child.kind,
                        &child.name,
                        &child.target,
                        &child.args,
                        &child.action_type,
                        as_admin || child.run_as_admin,
                        cfg.path(),
                        notify_hwnd,
                        log,
                    );
                    if outcome.executed {
                        effect_mgr.trigger(&group_id, &cfg, false);
                    }
                    if outcome.post_show_desktop {
                        unsafe {
                            let _ = SetTimer(Some(hwnd), TIMER_SHOW_DESKTOP_Z_ID, 180, None);
                        }
                    }
                    autohide.last_leave_at = Instant::now();
                    autohide.sync_watch_timer(input.mouse_inside, false, context_menu_open);
                    input.dirty = true;
                }
                Err(e) => {
                    log(&format!("[Flyout] Error de renderizado: {e}"));
                    close_flyout(hwnd, &mut active_flyout, &mut flyout_watch_armed);
                    input.dirty = true;
                }
            }
        }

        if input.clock_tick {
            input.clock_tick = false;
            schedule_next_minute_timer(hwnd);
            input.dirty = true;
        }

        if busy && input.mouse_inside {
            if let Some((cx, cy)) = client_cursor_pos(hwnd) {
                input.cursor_local_x = Some(cx);
                input.cursor_local_y = Some(cy);
            }
        }

        let now = Instant::now();
        let dt = now.duration_since(last_tick).as_secs_f64();
        last_tick = now;

        let prev_hov = animator.hovered_index;
        let pill_hovered = input.mouse_inside;
        let (needs_redraw, still_animating) = animator.step(
            &layout_items,
            &style.layout_cfg,
            win_w as f64,
            dt,
            input.mouse_inside,
            input.cursor_local_x,
            pill_hovered,
        );

        if animator.hovered_index != prev_hov {
            if let Some(h_idx) = animator
                .hovered_index
                .filter(|_| input.mouse_inside && !context_menu_open)
            {
                if items
                    .get(h_idx)
                    .is_some_and(|it| it.layout.kind == ItemKind::Group)
                {
                    let already_open = active_flyout
                        .as_ref()
                        .is_some_and(|fl| fl.group_id == items[h_idx].id);
                    if !already_open && hover_group_candidate != Some(h_idx) {
                        hover_group_candidate = Some(h_idx);
                        unsafe {
                            let _ = SetTimer(Some(hwnd), TIMER_GROUP_HOVER_ID, 220, None);
                        }
                    }
                } else {
                    cancel_group_hover_timer(hwnd, &mut hover_group_candidate);
                }
            } else {
                cancel_group_hover_timer(hwnd, &mut hover_group_candidate);
            }
        }

        let effects_running = effect_mgr.is_active();
        let want_expanded = input.mouse_inside || still_animating || effects_running;
        if needs_redraw || effects_running || input.dirty || animating != still_animating {
            input.dirty = false;
            render_frame(
                hwnd,
                &cfg,
                &mut gfx,
                &mut res,
                &style,
                &mut items,
                &layout_items,
                &mut animator,
                &mut effect_mgr,
                &mut battery_cache,
                active_flyout.is_some(),
                win_w as f64,
                win_h as f64,
                want_expanded,
                expanded_bounds,
                &mut last_region,
                log,
            )?;
            // Si el último efecto acaba de expirar en este frame, asegurar un pase limpio final
            if effects_running && !effect_mgr.is_active() {
                input.dirty = true;
                autohide.sync_watch_timer(
                    input.mouse_inside,
                    active_flyout.is_some(),
                    context_menu_open,
                );
            }
        }

        let flyout_anim = active_flyout.as_ref().is_some_and(|f| f.is_animating());
        animating = still_animating;
        busy = still_animating || effect_mgr.is_active() || flyout_anim || input.dirty;
    }
}

fn cancel_group_hover_timer(hwnd: HWND, candidate: &mut Option<usize>) {
    if candidate.take().is_some() {
        unsafe {
            let _ = KillTimer(Some(hwnd), TIMER_GROUP_HOVER_ID);
        }
    }
}

fn close_flyout(hwnd: HWND, active_flyout: &mut Option<GroupFlyout>, watch_armed: &mut bool) {
    if active_flyout.take().is_some() && *watch_armed {
        *watch_armed = false;
        unsafe {
            let _ = KillTimer(Some(hwnd), TIMER_FLYOUT_WATCH_ID);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn open_group_at_index(
    hwnd: HWND,
    gfx: &GfxContext,
    cfg: &Config,
    dock_pos: &str,
    win_x: i32,
    win_y: i32,
    items: &[DockItemEntry],
    rects: &[RectF],
    idx: usize,
    active_flyout: &mut Option<GroupFlyout>,
    watch_armed: &mut bool,
    log: &mut dyn FnMut(&str),
) {
    close_flyout(hwnd, active_flyout, watch_armed);
    let (Some(item), Some(r)) = (items.get(idx), rects.get(idx)) else {
        return;
    };
    let screen_rect = RECT {
        left: win_x + r.x1.round() as i32,
        top: win_y + r.y1.round() as i32,
        right: win_x + r.x2.round() as i32,
        bottom: win_y + r.y2.round() as i32,
    };
    match GroupFlyout::open(
        gfx,
        cfg,
        &item.id,
        item.children.clone(),
        screen_rect,
        dock_pos,
    ) {
        Ok(fl) => {
            *active_flyout = Some(fl);
            if !*watch_armed {
                *watch_armed = true;
                unsafe {
                    let _ = SetTimer(Some(hwnd), TIMER_FLYOUT_WATCH_ID, 45, None);
                }
            }
        }
        Err(e) => log(&format!(
            "[Flyout] Error abriendo carpeta '{}': {e}",
            item.name
        )),
    }
}

#[allow(clippy::too_many_arguments)]
fn reload_config_in_place(
    hwnd: HWND,
    cfg: &mut Config,
    y_offset: i32,
    policy: &mut GeneralPolicy,
    style: &mut AppearanceStyle,
    win_x: &mut i32,
    win_y: &mut i32,
    win_w: &mut i32,
    win_h: &mut i32,
    gfx: &mut GfxContext,
    res: &mut RenderResources,
    items: &mut Vec<DockItemEntry>,
    layout_items: &mut Vec<LayoutItem>,
    animator: &mut WaveAnimator,
    expanded_bounds: &mut (i32, i32, i32, i32),
    rest_pill: &mut RectF,
    last_region: &mut Option<RegionMode>,
    autohide: &mut AutohideController,
    log: &mut dyn FnMut(&str),
) -> Result<(), String> {
    cfg.reload()?;
    *policy = GeneralPolicy::from_config(cfg);
    *style = AppearanceStyle::from_config(cfg, &policy.position);
    let (nx, ny, nw, nh) = compute_window_bounds(style, &policy.position, y_offset);
    let size_changed = nw != *win_w || nh != *win_h;
    let pos_changed = nx != *win_x || ny != *win_y || size_changed;

    *win_x = nx;
    *win_y = ny;
    *win_w = nw;
    *win_h = nh;

    if pos_changed {
        unsafe {
            let _ = SetWindowPos(hwnd, None, nx, ny, nw, nh, SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }

    let prev = std::mem::take(items);
    if size_changed {
        *gfx = GfxContext::new(hwnd, nw as u32, nh as u32)?;
        *items = load_dock_items(
            cfg,
            &gfx.d2d_ctx,
            style.layout_cfg.base_icon_size,
            style.layout_cfg.max_zoom,
            log,
        );
    } else {
        *items = sync_dock_items(
            cfg,
            &gfx.d2d_ctx,
            style.layout_cfg.base_icon_size,
            style.layout_cfg.max_zoom,
            prev,
            log,
        );
    }

    *res = RenderResources::new(gfx, style)?;
    *layout_items = items.iter().map(|it| it.layout.clone()).collect();
    if animator.current_sizes.len() != layout_items.len() {
        *animator = WaveAnimator::new(layout_items.len(), style.layout_cfg.base_icon_size);
    }
    let (eb, rp) = compute_expanded_region_bounds(layout_items, &style.layout_cfg, nw, nh);
    *expanded_bounds = eb;
    *rest_pill = rp;
    *last_region = None;

    let (mon_rect, _) = primary_monitor_and_work_area();
    autohide.update_policy(
        policy.autohide,
        y_offset,
        mon_rect,
        &policy.position,
        policy.edge_trigger_thickness,
        nx + rp.x1.floor() as i32,
        nx + rp.x2.ceil() as i32,
    );

    log(&format!(
        "[Config] Recarga en vivo aplicada ({} elementos)",
        items.len()
    ));
    Ok(())
}

enum ContextMenuResult {
    None,
    LaunchedItem { idx: usize, post_show_desktop: bool },
    OpenGroup(usize),
    ReloadConfig,
}

#[allow(clippy::too_many_arguments)]
fn handle_context_menu(
    hwnd: HWND,
    cx: f64,
    cy: f64,
    items: &[DockItemEntry],
    rects: &[RectF],
    config_path: &Path,
    notify_hwnd: usize,
    log: &mut dyn FnMut(&str),
) -> ContextMenuResult {
    let hit_idx = hit_test_item(rects, cx, cy);
    let Ok(hmenu) = (unsafe { CreatePopupMenu() }) else {
        return ContextMenuResult::None;
    };

    if let Some(idx) = hit_idx {
        if let Some(it) = items.get(idx) {
            let label_name = if it.name.is_empty() {
                "Elemento"
            } else {
                it.name.as_str()
            };
            match it.layout.kind {
                ItemKind::App => {
                    let txt = HSTRING::from(format!("Abrir \"{label_name}\""));
                    let adm = HSTRING::from("Ejecutar como administrador");
                    unsafe {
                        let _ = AppendMenuW(hmenu, MF_STRING, CMD_OPEN_ITEM, PCWSTR(txt.as_ptr()));
                        let _ = AppendMenuW(hmenu, MF_STRING, CMD_RUN_ADMIN, PCWSTR(adm.as_ptr()));
                    }
                    let clean_t = it.target.trim().trim_matches('"');
                    if !clean_t.is_empty() && Path::new(clean_t).exists() {
                        let loc = HSTRING::from("Abrir ubicación del archivo");
                        unsafe {
                            let _ = AppendMenuW(
                                hmenu,
                                MF_STRING,
                                CMD_OPEN_LOCATION,
                                PCWSTR(loc.as_ptr()),
                            );
                        }
                    }
                }
                ItemKind::Action => {
                    let txt = HSTRING::from(format!("Ejecutar \"{label_name}\""));
                    unsafe {
                        let _ = AppendMenuW(hmenu, MF_STRING, CMD_OPEN_ITEM, PCWSTR(txt.as_ptr()));
                    }
                }
                ItemKind::Group => {
                    let opn = HSTRING::from(format!("Abrir carpeta \"{label_name}\""));
                    let ung = HSTRING::from("Desagrupar todos los elementos");
                    unsafe {
                        let _ = AppendMenuW(hmenu, MF_STRING, CMD_OPEN_ITEM, PCWSTR(opn.as_ptr()));
                        let _ =
                            AppendMenuW(hmenu, MF_STRING, CMD_UNGROUP_FOLDER, PCWSTR(ung.as_ptr()));
                    }
                }
                _ => {}
            }

            if !it.id.is_empty()
                && matches!(
                    it.layout.kind,
                    ItemKind::App | ItemKind::Action | ItemKind::Group
                )
            {
                let txt = HSTRING::from(format!("Cambiar icono de \"{label_name}\"..."));
                unsafe {
                    let _ = AppendMenuW(hmenu, MF_STRING, CMD_PICK_ICON, PCWSTR(txt.as_ptr()));
                    let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());
                }
            }
        }
    }

    let cfg_txt = HSTRING::from("Configuración de Alioth Dockbar...");
    let exit_txt = HSTRING::from("Salir de Alioth Dockbar (Rust)");
    unsafe {
        let _ = AppendMenuW(
            hmenu,
            MF_STRING,
            CMD_OPEN_SETTINGS,
            PCWSTR(cfg_txt.as_ptr()),
        );
        let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(hmenu, MF_STRING, CMD_EXIT, PCWSTR(exit_txt.as_ptr()));
    }

    let mut pt = POINT {
        x: cx.round() as i32,
        y: cy.round() as i32,
    };
    unsafe {
        let _ = ClientToScreen(hwnd, &mut pt);
        let _ = SetForegroundWindow(hwnd);
    }

    let cmd = unsafe {
        TrackPopupMenu(
            hmenu,
            TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY,
            pt.x,
            pt.y,
            None,
            hwnd,
            None,
        )
    }
    .0 as usize;

    unsafe {
        let _ = DestroyMenu(hmenu);
    }

    match cmd {
        CMD_OPEN_ITEM => {
            if let Some(idx) = hit_idx {
                if let Some(it) = items.get(idx) {
                    if it.layout.kind == ItemKind::Group {
                        return ContextMenuResult::OpenGroup(idx);
                    }
                    let out = execute_item(
                        it.layout.kind,
                        &it.name,
                        &it.target,
                        &it.args,
                        &it.action_type,
                        it.run_as_admin,
                        config_path,
                        notify_hwnd,
                        log,
                    );
                    if out.executed {
                        return ContextMenuResult::LaunchedItem {
                            idx,
                            post_show_desktop: out.post_show_desktop,
                        };
                    }
                }
            }
        }
        CMD_RUN_ADMIN => {
            if let Some(idx) = hit_idx {
                if let Some(it) = items.get(idx) {
                    if shell_exec("runas", &it.target, &it.args, &it.name, log) {
                        return ContextMenuResult::LaunchedItem {
                            idx,
                            post_show_desktop: false,
                        };
                    }
                }
            }
        }
        CMD_OPEN_LOCATION => {
            if let Some(it) = hit_idx.and_then(|i| items.get(i)) {
                open_file_location(&it.target, log);
            }
        }
        CMD_UNGROUP_FOLDER => {
            if let Some(it) = hit_idx.and_then(|i| items.get(i)) {
                if let Err(e) = ungroup_in_config(config_path, &it.id) {
                    log(&format!("[Group] Error desagrupando carpeta: {e}"));
                } else {
                    return ContextMenuResult::ReloadConfig;
                }
            }
        }
        CMD_PICK_ICON => {
            if let Some(it) = hit_idx.and_then(|i| items.get(i)) {
                if let Err(e) = settings_server::open_settings_ui(
                    config_path,
                    notify_hwnd,
                    Some(&it.id),
                    None,
                    None,
                ) {
                    log(&format!("[Settings] Error abriendo selector de icono: {e}"));
                }
            }
        }
        CMD_OPEN_SETTINGS => {
            if let Err(e) =
                settings_server::open_settings_ui(config_path, notify_hwnd, None, None, None)
            {
                log(&format!("[Settings] Error abriendo configuración: {e}"));
            }
        }
        CMD_EXIT => unsafe {
            PostQuitMessage(0);
        },
        _ => {}
    }

    ContextMenuResult::None
}

fn compute_expanded_region_bounds(
    layout_items: &[LayoutItem],
    cfg: &LayoutConfig,
    win_w: i32,
    win_h: i32,
) -> ((i32, i32, i32, i32), RectF) {
    let mut anim_rest = WaveAnimator::new(layout_items.len(), cfg.base_icon_size);
    let rest_frame = anim_rest.compute_frame(layout_items, cfg, f64::from(win_w), f64::from(win_h));

    let mut anim_exp = WaveAnimator::new(layout_items.len(), cfg.base_icon_size);
    anim_exp.pill_hover_blend = 1.0;
    let f = anim_exp.compute_frame(layout_items, cfg, f64::from(win_w), f64::from(win_h));
    let x1 = (f.pill.x1.floor() as i32 - 140).max(0);
    let x2 = (f.pill.x2.ceil() as i32 + 140).min(win_w);
    ((x1, 0, x2, win_h), rest_frame.pill)
}

struct PendingOverlay {
    pose: ItemEffectPose,
    icx: f64,
    icy: f64,
    item_y: f64,
    size: f64,
    floor_y: f64,
}

#[allow(clippy::too_many_arguments)]
fn render_frame(
    hwnd: HWND,
    cfg: &Config,
    gfx: &mut GfxContext,
    res: &mut RenderResources,
    style: &AppearanceStyle,
    items: &mut [DockItemEntry],
    layout_items: &[LayoutItem],
    animator: &mut WaveAnimator,
    effect_mgr: &mut EffectManager,
    battery_cache: &mut BatteryCache,
    flyout_open: bool,
    win_w: f64,
    win_h: f64,
    want_expanded: bool,
    expanded_bounds: (i32, i32, i32, i32),
    last_region: &mut Option<RegionMode>,
    log: &mut dyn FnMut(&str),
) -> Result<(), String> {
    let frame = animator.compute_frame(layout_items, &style.layout_cfg, win_w, win_h);
    let now_eff = Instant::now();
    let is_top = style.layout_cfg.top_dock;
    let floor_y = if is_top {
        frame.pill.y1 + 5.0
    } else {
        frame.pill.y2 - 5.0
    };

    gfx.begin_draw();

    let pill_r = (style.layout_cfg.corner_radius as f32)
        .min(frame.pill.height() as f32 * 0.5)
        .min(frame.pill.width() as f32 * 0.5);
    let pill_d2d_rect = if style.round_all_corners {
        D2D_RECT_F {
            left: frame.pill.x1 as f32,
            top: frame.pill.y1 as f32,
            right: frame.pill.x2 as f32,
            bottom: frame.pill.y2 as f32,
        }
    } else if is_top {
        D2D_RECT_F {
            left: frame.pill.x1 as f32,
            top: frame.pill.y1 as f32 - pill_r,
            right: frame.pill.x2 as f32,
            bottom: frame.pill.y2 as f32,
        }
    } else {
        D2D_RECT_F {
            left: frame.pill.x1 as f32,
            top: frame.pill.y1 as f32,
            right: frame.pill.x2 as f32,
            bottom: frame.pill.y2 as f32 + pill_r,
        }
    };
    let pill_rr = D2D1_ROUNDED_RECT {
        rect: pill_d2d_rect,
        radiusX: pill_r,
        radiusY: pill_r,
    };

    unsafe {
        gfx.d2d_ctx.FillRoundedRectangle(&pill_rr, &res.pill_bg);
    }
    if style.border_enabled && style.border_color.a > 0.01 {
        let inset = style.border_width * 0.5;
        let b_rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: pill_d2d_rect.left + inset,
                top: pill_d2d_rect.top + inset,
                right: pill_d2d_rect.right - inset,
                bottom: pill_d2d_rect.bottom - inset,
            },
            radiusX: (pill_r - inset).max(1.0),
            radiusY: (pill_r - inset).max(1.0),
        };
        unsafe {
            gfx.d2d_ctx
                .DrawRoundedRectangle(&b_rr, &res.pill_border, style.border_width, None);
        }
    }

    let mut overlays: Vec<PendingOverlay> = Vec::new();

    for (i, item) in items.iter().enumerate() {
        let base_r = frame.item_rects[i];
        if item.layout.kind == ItemKind::Separator {
            let cx = base_r.center_x() as f32;
            let sep_h = (frame.pill.height() * 0.58) as f32;
            let y1 = frame.pill.y1 as f32 + (frame.pill.height() as f32 - sep_h) * 0.5;
            let y2 = y1 + sep_h;
            unsafe {
                gfx.d2d_ctx.DrawLine(
                    Vector2 { x: cx, y: y1 },
                    Vector2 { x: cx, y: y2 },
                    &res.separator,
                    style.separator_width,
                    None,
                );
            }
            continue;
        }

        let pose_opt = effect_mgr.eval_item(
            &item.id,
            now_eff,
            style.effect_duration,
            style.layout_cfg.base_icon_size,
        );
        let (bounce_dy, eff_scale) = pose_opt
            .map(|p| (p.bounce_dy, p.eff_scale))
            .unwrap_or((0.0, 1.0));

        let raw_h = base_r.height();
        let raw_w = base_r.width();
        let item_y = if is_top {
            (base_r.y1 - bounce_dy).min((win_h - raw_h - 2.0).max(0.0))
        } else {
            (base_r.y1 + bounce_dy).max(2.0)
        };
        let icx = base_r.center_x();
        let icy = item_y + raw_h * 0.5;

        if let Some(pose) = pose_opt {
            draw_under_icon(
                &gfx.d2d_ctx,
                &res.fx_brush,
                &res.round_stroke,
                pose,
                icx,
                icy,
                raw_h,
                style.layout_cfg.base_icon_size,
                floor_y,
                style.effect_base_rgb,
                style.effect_hi_rgb,
            );
            if matches!(
                pose.kind,
                LaunchEffectKind::GotaEnergia
                    | LaunchEffectKind::GotaRebote
                    | LaunchEffectKind::PopElastico
            ) {
                overlays.push(PendingOverlay {
                    pose,
                    icx,
                    icy,
                    item_y,
                    size: raw_h,
                    floor_y,
                });
            }
        }

        let scaled_w = raw_w * eff_scale;
        let scaled_h = raw_h * eff_scale;
        let adj_rect = RectF {
            x1: icx - scaled_w * 0.5,
            y1: icy - scaled_h * 0.5,
            x2: icx + scaled_w * 0.5,
            y2: icy + scaled_h * 0.5,
        };

        match item.layout.kind {
            ItemKind::Clock => {
                draw_clock_item(gfx, res, style, adj_rect);
            }
            ItemKind::Battery => {
                if let Some(bmp) = item.bitmap.as_ref() {
                    draw_scaled_bitmap(&gfx.d2d_ctx, bmp, adj_rect, item.icon_scale, is_top);
                } else {
                    let bat_info = battery_cache.get();
                    let font_px = (adj_rect.height() as f32
                        * if bat_info.percent >= 100 { 0.22 } else { 0.25 })
                    .round()
                    .clamp(10.0, 44.0) as u32;
                    let fmt = res.get_placeholder_format(gfx, font_px);
                    let dst = D2D_RECT_F {
                        left: adj_rect.x1 as f32,
                        top: adj_rect.y1 as f32,
                        right: adj_rect.x2 as f32,
                        bottom: adj_rect.y2 as f32,
                    };
                    draw_battery_icon(
                        &gfx.d2d_ctx,
                        &res.fx_brush,
                        &res.round_stroke,
                        fmt.as_ref(),
                        dst,
                        bat_info,
                        &style.battery_style,
                    );
                }
            }
            ItemKind::Group => {
                if let Some(bmp) = item.bitmap.as_ref() {
                    draw_scaled_bitmap(&gfx.d2d_ctx, bmp, adj_rect, item.icon_scale, is_top);
                } else {
                    let dst = D2D_RECT_F {
                        left: adj_rect.x1 as f32,
                        top: adj_rect.y1 as f32,
                        right: adj_rect.x2 as f32,
                        bottom: adj_rect.y2 as f32,
                    };
                    draw_group_fallback_icon(
                        &gfx.d2d_ctx,
                        &res.fx_brush,
                        &res.round_stroke,
                        dst,
                        &item.children,
                        cfg,
                    );
                }
            }
            ItemKind::Action => {
                if let Some(bmp) = item.bitmap.as_ref() {
                    draw_scaled_bitmap(&gfx.d2d_ctx, bmp, adj_rect, item.icon_scale, is_top);
                } else {
                    let dst = D2D_RECT_F {
                        left: adj_rect.x1 as f32,
                        top: adj_rect.y1 as f32,
                        right: adj_rect.x2 as f32,
                        bottom: adj_rect.y2 as f32,
                    };
                    draw_action_vector_icon(
                        &gfx.d2d_ctx,
                        &res.fx_brush,
                        &res.round_stroke,
                        dst,
                        &item.action_type,
                    );
                }
            }
            _ => {
                if let Some(bmp) = item.bitmap.as_ref() {
                    draw_scaled_bitmap(&gfx.d2d_ctx, bmp, adj_rect, item.icon_scale, is_top);
                } else {
                    draw_placeholder_item(gfx, res, item, adj_rect);
                }
            }
        }
    }

    // Fase 2 de efectos sobre todos los iconos (gota cayendo, corona y perlas líquidas)
    for ov in overlays {
        draw_over_icon(
            &gfx.d2d_ctx,
            &res.fx_brush,
            &res.round_stroke,
            ov.pose,
            ov.icx,
            ov.icy,
            ov.item_y,
            ov.size,
            ov.floor_y,
            style.effect_base_rgb,
            style.effect_hi_rgb,
        );
    }

    if style.show_labels && !flyout_open {
        if let Some(idx) = animator.hovered_index {
            if let Some(item) = items.get(idx) {
                if item.layout.kind != ItemKind::Separator && !effect_mgr.has_item(&item.id) {
                    let label_text = resolve_hover_label(item, style.clock_24h, battery_cache);
                    if !label_text.is_empty() {
                        draw_hover_label(
                            gfx,
                            res,
                            style,
                            &label_text,
                            frame.item_rects[idx],
                            &frame.pill,
                            win_w,
                            win_h,
                        );
                    }
                }
            }
        }
    }

    let presented_ok = gfx.end_draw_and_present()?;
    if !presented_ok {
        log("[Gfx] Dispositivo perdido/recreando recursos Direct2D/DirectComposition...");
        *gfx = GfxContext::new(hwnd, win_w as u32, win_h as u32)?;
        *res = RenderResources::new(gfx, style)?;
        reload_bitmaps(
            items,
            &gfx.d2d_ctx,
            style.layout_cfg.base_icon_size,
            style.layout_cfg.max_zoom,
            log,
        );
    }

    update_window_region_mode(
        hwnd,
        &frame.pill,
        style.layout_cfg.corner_radius,
        want_expanded,
        expanded_bounds,
        last_region,
    );

    Ok(())
}

fn draw_scaled_bitmap(
    ctx: &windows::Win32::Graphics::Direct2D::ID2D1DeviceContext,
    bmp: &windows::Win32::Graphics::Direct2D::ID2D1Bitmap1,
    r: RectF,
    scale: f64,
    is_top: bool,
) {
    let w = r.width() * scale;
    let h = r.height() * scale;
    let cx = r.center_x();
    let dst = if is_top {
        D2D_RECT_F {
            left: (cx - w * 0.5) as f32,
            top: r.y1 as f32,
            right: (cx + w * 0.5) as f32,
            bottom: (r.y1 + h) as f32,
        }
    } else {
        D2D_RECT_F {
            left: (cx - w * 0.5) as f32,
            top: (r.y2 - h) as f32,
            right: (cx + w * 0.5) as f32,
            bottom: r.y2 as f32,
        }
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
}

fn draw_clock_item(gfx: &GfxContext, res: &mut RenderResources, style: &AppearanceStyle, r: RectF) {
    let ctx = &gfx.d2d_ctx;
    let rr = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: r.x1 as f32,
            top: r.y1 as f32,
            right: r.x2 as f32,
            bottom: r.y2 as f32,
        },
        radiusX: (r.height() * 0.22) as f32,
        radiusY: (r.height() * 0.22) as f32,
    };
    unsafe {
        ctx.FillRoundedRectangle(&rr, &res.clock_bg);
        ctx.DrawRoundedRectangle(&rr, &res.clock_border, 1.2, None);
    }

    let st = unsafe { GetLocalTime() };
    let text = if style.clock_24h {
        format!("{:02}:{:02}", st.wHour, st.wMinute)
    } else {
        let h12 = match st.wHour % 12 {
            0 => 12,
            v => v,
        };
        let ampm = if st.wHour >= 12 { "PM" } else { "AM" };
        format!("{h12}:{:02} {ampm}", st.wMinute)
    };

    let font_px = (r.height() as f32 * 0.36 * style.clock_font_scale)
        .round()
        .clamp(11.0, 56.0) as u32;
    if let Some(fmt) = res.get_clock_format(gfx, style, font_px) {
        let h_txt: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            ctx.DrawText(
                &h_txt,
                &fmt,
                &rr.rect,
                &res.clock_fg,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }
}

fn draw_placeholder_item(
    gfx: &GfxContext,
    res: &mut RenderResources,
    item: &DockItemEntry,
    r: RectF,
) {
    let ctx = &gfx.d2d_ctx;
    let rr = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: r.x1 as f32,
            top: r.y1 as f32,
            right: r.x2 as f32,
            bottom: r.y2 as f32,
        },
        radiusX: (r.height() * 0.24) as f32,
        radiusY: (r.height() * 0.24) as f32,
    };
    unsafe {
        ctx.FillRoundedRectangle(&rr, &res.placeholder_bg);
        ctx.DrawRoundedRectangle(&rr, &res.placeholder_border, 1.2, None);
    }

    let glyph = item
        .name
        .chars()
        .next()
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| "?".to_string());
    let font_px = (r.height() as f32 * 0.34).round().clamp(11.0, 42.0) as u32;
    if let Some(fmt) = res.get_placeholder_format(gfx, font_px) {
        let utf16: Vec<u16> = glyph.encode_utf16().collect();
        unsafe {
            ctx.DrawText(
                &utf16,
                &fmt,
                &rr.rect,
                &res.placeholder_fg,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }
}

fn resolve_hover_label(
    item: &DockItemEntry,
    clock_24h: bool,
    battery_cache: &mut BatteryCache,
) -> String {
    match item.layout.kind {
        ItemKind::Clock => {
            let st = unsafe { GetLocalTime() };
            let dias = [
                "Domingo",
                "Lunes",
                "Martes",
                "Miércoles",
                "Jueves",
                "Viernes",
                "Sábado",
            ];
            let meses = [
                "Ene", "Feb", "Mar", "Abr", "May", "Jun", "Jul", "Ago", "Sep", "Oct", "Nov", "Dic",
            ];
            let dia = dias.get(st.wDayOfWeek as usize).copied().unwrap_or("");
            let mes = meses
                .get((st.wMonth as usize).saturating_sub(1))
                .copied()
                .unwrap_or("");
            let time_s = if clock_24h {
                format!("{:02}:{:02}", st.wHour, st.wMinute)
            } else {
                let h12 = match st.wHour % 12 {
                    0 => 12,
                    v => v,
                };
                let ampm = if st.wHour >= 12 { "PM" } else { "AM" };
                format!("{h12}:{:02} {ampm}", st.wMinute)
            };
            format!("{time_s}  •  {dia} {} {mes}", st.wDay)
        }
        ItemKind::Battery => {
            let bi = battery_cache.get();
            if bi.has_battery {
                let chg = if bi.charging { " (Cargando)" } else { "" };
                format!("Batería: {}%{chg}", bi.percent)
            } else {
                "Corriente AC".to_string()
            }
        }
        _ => item.name.clone(),
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_hover_label(
    gfx: &GfxContext,
    res: &mut RenderResources,
    style: &AppearanceStyle,
    text: &str,
    item_rect: RectF,
    pill: &RectF,
    win_w: f64,
    win_h: f64,
) {
    let needs_rebuild = match res.last_label_layout.as_ref() {
        Some((cached_txt, _, _, _)) => cached_txt != text,
        None => true,
    };
    if needs_rebuild {
        let utf16: Vec<u16> = text.encode_utf16().collect();
        let Ok(layout) = (unsafe {
            gfx.dwrite_factory
                .CreateTextLayout(&utf16, &res.label_text_format, 1200.0, 120.0)
        }) else {
            return;
        };
        unsafe {
            let _ = layout.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        }
        let mut metrics = DWRITE_TEXT_METRICS::default();
        if unsafe { layout.GetMetrics(&mut metrics) }.is_err() {
            return;
        }
        res.last_label_layout = Some((
            text.to_string(),
            layout,
            f64::from(metrics.width),
            f64::from(metrics.height),
        ));
    }

    let Some((_, ref layout, text_w, text_h)) = res.last_label_layout else {
        return;
    };

    let pad_x = (style.label_font_size * 0.65).max(10.0) as f64;
    let pad_y = (style.label_font_size * 0.30).max(5.0) as f64;
    let lbl_w = text_w + pad_x * 2.0;
    let lbl_h = text_h + pad_y * 2.0;

    let cx = item_rect.center_x();
    let lbl_x1 = (cx - lbl_w * 0.5).clamp(4.0, (win_w - lbl_w - 4.0).max(4.0));
    let lbl_x2 = lbl_x1 + lbl_w;
    let (lbl_y1, lbl_y2) = if style.layout_cfg.top_dock {
        let y1 = (pill.y2.max(item_rect.y2) + 6.0).min((win_h - lbl_h - 2.0).max(2.0));
        (y1, y1 + lbl_h)
    } else {
        let y2 = (pill.y1.min(item_rect.y1) - 6.0).max(lbl_h + 2.0);
        ((y2 - lbl_h).max(2.0), y2)
    };

    let rr = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: lbl_x1 as f32,
            top: lbl_y1 as f32,
            right: lbl_x2 as f32,
            bottom: lbl_y2 as f32,
        },
        radiusX: (lbl_h * 0.30).max(6.0) as f32,
        radiusY: (lbl_h * 0.30).max(6.0) as f32,
    };

    let ctx = &gfx.d2d_ctx;
    if style.label_bg.a > 0.01 {
        unsafe {
            ctx.FillRoundedRectangle(&rr, &res.label_bg);
        }
        if style.label_border.a > 0.01 {
            unsafe {
                ctx.DrawRoundedRectangle(&rr, &res.label_border, 1.0, None);
            }
        }
    }

    unsafe {
        ctx.DrawTextLayout(
            Vector2 {
                x: (lbl_x1 + pad_x) as f32,
                y: (lbl_y1 + pad_y) as f32,
            },
            layout,
            &res.label_fg,
            D2D1_DRAW_TEXT_OPTIONS_NONE,
        );
    }
}

fn update_window_region_mode(
    hwnd: HWND,
    pill: &RectF,
    corner_radius: f64,
    want_expanded: bool,
    expanded_bounds: (i32, i32, i32, i32),
    last_region: &mut Option<RegionMode>,
) {
    let target = if want_expanded {
        RegionMode::Expanded(
            expanded_bounds.0,
            expanded_bounds.1,
            expanded_bounds.2,
            expanded_bounds.3,
        )
    } else {
        RegionMode::RestPill(
            pill.x1.floor() as i32,
            pill.y1.floor() as i32,
            pill.x2.ceil() as i32,
            pill.y2.ceil() as i32,
        )
    };

    if last_region.as_ref() == Some(&target) {
        return;
    }
    *last_region = Some(target);

    let hrgn: HRGN = match target {
        RegionMode::RestPill(x1, y1, x2, y2) => {
            let diam = (corner_radius * 2.0).round() as i32;
            unsafe { CreateRoundRectRgn(x1, y1, x2 + 1, y2 + 1, diam, diam) }
        }
        RegionMode::Expanded(x1, y1, x2, y2) => unsafe { CreateRectRgn(x1, y1, x2 + 1, y2 + 1) },
    };

    if hrgn.is_invalid() {
        return;
    }

    let applied = unsafe { SetWindowRgn(hwnd, Some(hrgn), false) };
    if applied == 0 {
        unsafe {
            let _ = DeleteObject(hrgn.into());
        }
    }
}

fn hit_test_item(rects: &[RectF], x: f64, y: f64) -> Option<usize> {
    rects
        .iter()
        .position(|r| x >= r.x1 && x <= r.x2 && y >= r.y1 && y <= r.y2)
}

fn client_cursor_pos(hwnd: HWND) -> Option<(f64, f64)> {
    let mut pt = POINT::default();
    unsafe {
        if GetCursorPos(&mut pt).is_ok() && ScreenToClient(hwnd, &mut pt).as_bool() {
            return Some((f64::from(pt.x), f64::from(pt.y)));
        }
    }
    None
}

fn schedule_next_minute_timer(hwnd: HWND) {
    let st = unsafe { GetLocalTime() };
    let ms = ((60u32.saturating_sub(u32::from(st.wSecond))) * 1000)
        .saturating_sub(u32::from(st.wMilliseconds))
        .max(100)
        + 50;
    unsafe {
        let _ = SetTimer(Some(hwnd), TIMER_CLOCK_ID, ms, None);
    }
}

fn primary_monitor_and_work_area() -> (RECT, RECT) {
    let hmon = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if unsafe { GetMonitorInfoW(hmon, &mut mi) }.as_bool() {
        return (mi.rcMonitor, mi.rcWork);
    }
    (
        RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        },
        RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        },
    )
}

fn create_dock_window(
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    input: &mut WindowInputState,
) -> Result<HWND, String> {
    let hinst = unsafe { GetModuleHandleW(None) }.map_err(|e| format!("GetModuleHandleW: {e}"))?;
    let class_name = w!("AliothDockbarProtoWnd");
    let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.ok();

    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(wnd_proc),
        hInstance: hinst.into(),
        hIcon: HICON::default(),
        hCursor: cursor.unwrap_or_default(),
        lpszClassName: class_name,
        ..Default::default()
    };

    unsafe {
        RegisterClassExW(&wc);
    }

    let title = HSTRING::from("Alioth Dockbar (Rust)");
    let state_ptr = (input as *mut WindowInputState) as *const c_void;

    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            class_name,
            PCWSTR(title.as_ptr()),
            WS_POPUP,
            x,
            y,
            w,
            h,
            None,
            None,
            Some(hinst.into()),
            Some(state_ptr),
        )
    }
    .map_err(|e| format!("CreateWindowExW falló: {e}"))?;

    Ok(hwnd)
}

unsafe extern "system" fn wnd_proc(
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

    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut WindowInputState;
    if !ptr.is_null() {
        let state = &mut *ptr;
        if state.shell_hook_msg != 0 && msg == state.shell_hook_msg {
            state.pending_shell_hook = Some(wparam.0);
            return LRESULT(0);
        }
        match msg {
            WM_CREATE => {
                return LRESULT(0);
            }
            WM_PAINT => {
                let _ = ValidateRect(Some(hwnd), None);
                return LRESULT(0);
            }
            WM_MOUSEMOVE => {
                let x = (lparam.0 & 0xFFFF) as i16 as f64;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f64;
                if !state.mouse_inside {
                    state.mouse_entered = true;
                }
                state.mouse_inside = true;
                state.cursor_local_x = Some(x);
                state.cursor_local_y = Some(y);
                state.dirty = true;
                if !state.tracking_leave {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    if TrackMouseEvent(&mut tme).is_ok() {
                        state.tracking_leave = true;
                    }
                }
                return LRESULT(0);
            }
            WM_MOUSELEAVE => {
                state.mouse_inside = false;
                state.mouse_left = true;
                state.tracking_leave = false;
                state.dirty = true;
                return LRESULT(0);
            }
            WM_LBUTTONUP => {
                let x = (lparam.0 & 0xFFFF) as i16 as f64;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f64;
                state.pending_click = Some((x, y));
                return LRESULT(0);
            }
            WM_RBUTTONUP => {
                let x = (lparam.0 & 0xFFFF) as i16 as f64;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f64;
                state.pending_context_menu = Some((x, y));
                return LRESULT(0);
            }
            WM_TIMER => {
                match wparam.0 {
                    TIMER_CLOCK_ID => state.clock_tick = true,
                    TIMER_AUTOHIDE_WATCH_ID => state.autohide_watch_tick = true,
                    TIMER_GROUP_HOVER_ID => state.group_hover_tick = true,
                    TIMER_FLYOUT_WATCH_ID => state.flyout_watch_tick = true,
                    TIMER_SHOW_DESKTOP_Z_ID => state.show_desktop_z_tick = true,
                    _ => {}
                }
                return LRESULT(0);
            }
            WM_APP_RELOAD_CONFIG => {
                state.reload_config = true;
                return LRESULT(0);
            }
            WM_APP_PREVIEW_EFFECT => {
                state.preview_effect = true;
                return LRESULT(0);
            }
            WM_APP_REVEAL_DOCK => {
                state.reveal_dock = true;
                return LRESULT(0);
            }
            WM_APP_OPEN_SETTINGS => {
                state.open_settings = true;
                return LRESULT(0);
            }
            WM_APP_EDGE_TRIGGER => {
                state.edge_triggered = true;
                return LRESULT(0);
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                return LRESULT(0);
            }
            _ => {}
        }
    }

    DefWindowProcW(hwnd, msg, wparam, lparam)
}
