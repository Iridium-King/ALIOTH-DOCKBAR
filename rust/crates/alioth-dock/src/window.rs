use crate::gfx::{parse_hex_color, GfxContext};
use crate::icons::{load_dock_items, reload_bitmaps, sync_dock_items, DockItemEntry};
use crate::launch::execute_item;
use crate::layout::{ItemKind, LayoutConfig, LayoutItem, RectF, WaveAnimator};
use crate::settings_server::{self, WM_APP_RELOAD_CONFIG};
use alioth_core::config::Config;
use std::collections::HashMap;
use std::ffi::c_void;
use std::fs;
use std::path::Path;
use std::time::{Instant, SystemTime};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    ID2D1SolidColorBrush, D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_INTERPOLATION_MODE_MULTI_SAMPLE_LINEAR,
    D2D1_ROUNDED_RECT,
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
    DispatchMessageW, GetCursorPos, GetMessageW, GetWindowLongPtrW, LoadCursorW, PeekMessageW,
    PostQuitMessage, RegisterClassExW, SetForegroundWindow, SetTimer, SetWindowLongPtrW,
    SetWindowPos, ShowWindow, TrackPopupMenu, TranslateMessage, CREATESTRUCTW, CS_HREDRAW,
    CS_VREDRAW, GWLP_USERDATA, HICON, IDC_ARROW, MF_SEPARATOR, MF_STRING, PM_REMOVE,
    SWP_NOACTIVATE, SWP_NOZORDER, SW_SHOWNOACTIVATE, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON,
    WM_CREATE, WM_DESTROY, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCCREATE, WM_PAINT, WM_QUIT,
    WM_RBUTTONUP, WM_TIMER, WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows_numerics::Vector2;

const WM_MOUSELEAVE: u32 = 0x02A3;
const TIMER_CLOCK_ID: usize = 1;

const CMD_OPEN_ITEM: usize = 1001;
const CMD_PICK_ICON: usize = 1002;
const CMD_OPEN_SETTINGS: usize = 1003;
const CMD_EXIT: usize = 1004;

struct AppearanceStyle {
    layout_cfg: LayoutConfig,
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
}

impl AppearanceStyle {
    fn from_config(cfg: &Config) -> Self {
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
            },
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
    mouse_inside: bool,
    mouse_entered: bool,
    tracking_leave: bool,
    cursor_local_x: Option<f64>,
    cursor_local_y: Option<f64>,
    pending_click: Option<(f64, f64)>,
    pending_context_menu: Option<(f64, f64)>,
    dirty: bool,
    clock_tick: bool,
    reload_config: bool,
}

fn compute_window_bounds(style: &AppearanceStyle, y_offset: i32) -> (i32, i32, i32, i32) {
    let work = primary_work_area();
    let win_w = (work.right - work.left).max(400);
    let label_reserve = if style.show_labels {
        f64::from(style.label_font_size) * 1.6 + 22.0
    } else {
        16.0
    };
    let win_h = (style.layout_cfg.base_icon_size * style.layout_cfg.max_zoom
        + label_reserve
        + style.layout_cfg.pad_y * 2.0)
        .ceil() as i32;
    let win_x = work.left;
    let win_y = work.bottom - win_h - y_offset;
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
    let mut style = AppearanceStyle::from_config(&cfg);
    let (mut win_x, mut win_y, mut win_w, mut win_h) = compute_window_bounds(&style, y_offset);
    let mut last_cfg_mtime = file_mtime(cfg.path());

    let mut input = Box::new(WindowInputState {
        mouse_inside: false,
        mouse_entered: false,
        tracking_leave: false,
        cursor_local_x: None,
        cursor_local_y: None,
        pending_click: None,
        pending_context_menu: None,
        dirty: true,
        clock_tick: false,
        reload_config: false,
    });

    let hwnd = create_dock_window(win_x, win_y, win_w, win_h, &mut input)?;
    let notify_hwnd = hwnd.0 as usize;
    log(&format!(
        "[Window] Ventana creada ({win_w}x{win_h} en {win_x},{win_y})"
    ));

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
    let mut expanded_bounds =
        compute_expanded_region_bounds(&layout_items, &style.layout_cfg, win_w, win_h);
    let mut last_region: Option<RegionMode> = None;

    schedule_next_minute_timer(hwnd);
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }

    render_frame(
        hwnd,
        &mut gfx,
        &mut res,
        &style,
        &mut items,
        &layout_items,
        &mut animator,
        win_w as f64,
        win_h as f64,
        false,
        expanded_bounds,
        &mut last_region,
        log,
    )?;
    input.dirty = false;

    let mut animating = false;
    let mut last_tick = Instant::now();

    loop {
        if animating {
            let mut msg = Default::default();
            while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
                if msg.message == WM_QUIT {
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

        if input.mouse_entered {
            input.mouse_entered = false;
            let cur_mtime = file_mtime(cfg.path());
            if cur_mtime != last_cfg_mtime {
                input.reload_config = true;
            }
        }

        if input.reload_config {
            input.reload_config = false;
            last_cfg_mtime = file_mtime(cfg.path());
            if let Err(e) = reload_config_in_place(
                hwnd,
                &mut cfg,
                y_offset,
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
                &mut last_region,
                log,
            ) {
                log(&format!("[Config] Error en recarga en vivo: {e}"));
            } else {
                input.dirty = true;
            }
        }

        if let Some((cx, cy)) = input.pending_click.take() {
            if let Some(idx) = hit_test_item(&animator.last_rects, cx, cy) {
                let it = &items[idx];
                execute_item(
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
            }
        }

        if let Some((cx, cy)) = input.pending_context_menu.take() {
            handle_context_menu(
                hwnd,
                cx,
                cy,
                &items,
                &animator.last_rects,
                cfg.path(),
                notify_hwnd,
                log,
            );
        }

        if input.clock_tick {
            input.clock_tick = false;
            schedule_next_minute_timer(hwnd);
            input.dirty = true;
        }

        if animating && input.mouse_inside {
            if let Some((cx, cy)) = client_cursor_pos(hwnd) {
                input.cursor_local_x = Some(cx);
                input.cursor_local_y = Some(cy);
            }
        }

        let now = Instant::now();
        let dt = now.duration_since(last_tick).as_secs_f64();
        last_tick = now;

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

        let want_expanded = input.mouse_inside || still_animating;
        if needs_redraw || input.dirty || animating != still_animating {
            input.dirty = false;
            render_frame(
                hwnd,
                &mut gfx,
                &mut res,
                &style,
                &mut items,
                &layout_items,
                &mut animator,
                win_w as f64,
                win_h as f64,
                want_expanded,
                expanded_bounds,
                &mut last_region,
                log,
            )?;
        }

        animating = still_animating;
    }
}

#[allow(clippy::too_many_arguments)]
fn reload_config_in_place(
    hwnd: HWND,
    cfg: &mut Config,
    y_offset: i32,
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
    last_region: &mut Option<RegionMode>,
    log: &mut dyn FnMut(&str),
) -> Result<(), String> {
    cfg.reload()?;
    *style = AppearanceStyle::from_config(cfg);
    let (nx, ny, nw, nh) = compute_window_bounds(style, y_offset);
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
    *expanded_bounds = compute_expanded_region_bounds(layout_items, &style.layout_cfg, nw, nh);
    *last_region = None;

    log(&format!(
        "[Config] Recarga en vivo aplicada ({} elementos)",
        items.len()
    ));
    Ok(())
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
) {
    let hit_idx = hit_test_item(rects, cx, cy);
    let Ok(hmenu) = (unsafe { CreatePopupMenu() }) else {
        return;
    };

    if let Some(idx) = hit_idx {
        if let Some(it) = items.get(idx) {
            let label_name = if it.name.is_empty() {
                "Elemento"
            } else {
                it.name.as_str()
            };
            if it.layout.kind == ItemKind::App {
                let txt = HSTRING::from(format!("Abrir \"{label_name}\""));
                unsafe {
                    let _ = AppendMenuW(hmenu, MF_STRING, CMD_OPEN_ITEM, PCWSTR(txt.as_ptr()));
                }
            }
            if !it.id.is_empty() {
                let txt = HSTRING::from(format!("Cambiar icono de \"{label_name}\"..."));
                unsafe {
                    let _ = AppendMenuW(hmenu, MF_STRING, CMD_PICK_ICON, PCWSTR(txt.as_ptr()));
                }
            }
            if it.layout.kind == ItemKind::App || !it.id.is_empty() {
                unsafe {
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
            if let Some(it) = hit_idx.and_then(|i| items.get(i)) {
                execute_item(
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
}

fn compute_expanded_region_bounds(
    layout_items: &[LayoutItem],
    cfg: &LayoutConfig,
    win_w: i32,
    win_h: i32,
) -> (i32, i32, i32, i32) {
    let mut anim = WaveAnimator::new(layout_items.len(), cfg.base_icon_size);
    anim.pill_hover_blend = 1.0;
    let f = anim.compute_frame(layout_items, cfg, f64::from(win_w), f64::from(win_h));
    let x1 = (f.pill.x1.floor() as i32 - 48).max(0);
    let x2 = (f.pill.x2.ceil() as i32 + 48).min(win_w);
    (x1, 0, x2, win_h)
}

#[allow(clippy::too_many_arguments)]
fn render_frame(
    hwnd: HWND,
    gfx: &mut GfxContext,
    res: &mut RenderResources,
    style: &AppearanceStyle,
    items: &mut [DockItemEntry],
    layout_items: &[LayoutItem],
    animator: &mut WaveAnimator,
    win_w: f64,
    win_h: f64,
    want_expanded: bool,
    expanded_bounds: (i32, i32, i32, i32),
    last_region: &mut Option<RegionMode>,
    log: &mut dyn FnMut(&str),
) -> Result<(), String> {
    let frame = animator.compute_frame(layout_items, &style.layout_cfg, win_w, win_h);

    gfx.begin_draw();
    let ctx = &gfx.d2d_ctx;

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
        ctx.FillRoundedRectangle(&pill_rr, &res.pill_bg);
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
            ctx.DrawRoundedRectangle(&b_rr, &res.pill_border, style.border_width, None);
        }
    }

    for (i, item) in items.iter().enumerate() {
        let r = frame.item_rects[i];
        match item.layout.kind {
            ItemKind::Separator => {
                let cx = r.center_x() as f32;
                let sep_h = (frame.pill.height() * 0.58) as f32;
                let y1 = frame.pill.y1 as f32 + (frame.pill.height() as f32 - sep_h) * 0.5;
                let y2 = y1 + sep_h;
                unsafe {
                    ctx.DrawLine(
                        Vector2 { x: cx, y: y1 },
                        Vector2 { x: cx, y: y2 },
                        &res.separator,
                        style.separator_width,
                        None,
                    );
                }
            }
            ItemKind::Clock => {
                draw_clock_item(gfx, res, style, r);
            }
            _ => {
                if let Some(bmp) = item.bitmap.as_ref() {
                    let scale = item.icon_scale;
                    let w = r.width() * scale;
                    let h = r.height() * scale;
                    let cx = r.center_x();
                    let bottom = r.y2;
                    let dst = D2D_RECT_F {
                        left: (cx - w * 0.5) as f32,
                        top: (bottom - h) as f32,
                        right: (cx + w * 0.5) as f32,
                        bottom: bottom as f32,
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
                    draw_placeholder_item(gfx, res, item, r);
                }
            }
        }
    }

    if style.show_labels {
        if let Some(idx) = animator.hovered_index {
            if let Some(item) = items.get(idx) {
                if item.layout.kind != ItemKind::Separator {
                    let label_text = resolve_hover_label(item, style.clock_24h);
                    if !label_text.is_empty() {
                        draw_hover_label(
                            gfx,
                            res,
                            style,
                            &label_text,
                            frame.item_rects[idx],
                            frame.pill.y1,
                            win_w,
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

    let glyph = match item.layout.kind {
        ItemKind::Battery => "BAT".to_string(),
        ItemKind::Group => item
            .name
            .chars()
            .next()
            .map(|c| c.to_uppercase().to_string())
            .unwrap_or_else(|| "G".to_string()),
        _ => item
            .name
            .chars()
            .next()
            .map(|c| c.to_uppercase().to_string())
            .unwrap_or_else(|| "?".to_string()),
    };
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

fn resolve_hover_label(item: &DockItemEntry, clock_24h: bool) -> String {
    match item.layout.kind {
        ItemKind::Clock => {
            let st = unsafe { GetLocalTime() };
            if clock_24h {
                format!("{:02}:{:02}:{:02}", st.wHour, st.wMinute, st.wSecond)
            } else {
                let h12 = match st.wHour % 12 {
                    0 => 12,
                    v => v,
                };
                let ampm = if st.wHour >= 12 { "PM" } else { "AM" };
                format!("{h12}:{:02}:{:02} {ampm}", st.wMinute, st.wSecond)
            }
        }
        ItemKind::Battery => {
            if item.name.is_empty() {
                "Batería".to_string()
            } else {
                item.name.clone()
            }
        }
        _ => item.name.clone(),
    }
}

fn draw_hover_label(
    gfx: &GfxContext,
    res: &mut RenderResources,
    style: &AppearanceStyle,
    text: &str,
    item_rect: RectF,
    pill_y1: f64,
    win_w: f64,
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
    let lbl_y2 = (pill_y1.min(item_rect.y1) - 6.0).max(lbl_h + 2.0);
    let lbl_y1 = (lbl_y2 - lbl_h).max(2.0);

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

fn primary_work_area() -> RECT {
    let hmon = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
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

    let title = HSTRING::from("Alioth Dockbar (Rust Prototype)");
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
                if wparam.0 == TIMER_CLOCK_ID {
                    state.clock_tick = true;
                }
                return LRESULT(0);
            }
            WM_APP_RELOAD_CONFIG => {
                state.reload_config = true;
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
