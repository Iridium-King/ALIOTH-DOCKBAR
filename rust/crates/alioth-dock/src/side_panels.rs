use crate::desktop_widgets::{
    draw_widget_card, handle_todo_typing, handle_widget_click, widget_natural_size,
    SharedWidgetRuntime, WidgetClickOutcome,
};
use crate::effects::set_rgba;
use crate::gfx::{parse_hex_rgb, GfxContext, WindowSurface};
use crate::settings_server::{self, WM_APP_RELOAD_CONFIG};
use alioth_core::config::Config;
use serde_json::json;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{
    ID2D1SolidColorBrush, ID2D1StrokeStyle, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteTextFormat, DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, ValidateRect, MONITORINFO, MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SetFocus, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos, GetWindowLongPtrW, KillTimer,
    LoadCursorW, PostMessageW, RegisterClassExW, SetForegroundWindow, SetTimer, SetWindowLongPtrW,
    SetWindowPos, ShowWindow, CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, HICON, IDC_ARROW,
    SWP_NOACTIVATE, SW_SHOWNOACTIVATE, WM_APP, WM_CHAR, WM_KEYDOWN, WM_LBUTTONDOWN, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_PAINT, WM_TIMER, WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

pub const WM_APP_SIDE_PANEL_LEFT_TRIGGER: u32 = WM_APP + 40;
pub const WM_APP_SIDE_PANEL_RIGHT_TRIGGER: u32 = WM_APP + 41;
pub const WM_APP_SIDE_PANEL_CLOSE: u32 = WM_APP + 42;
pub const WM_APP_TEST_SIDE_PANEL: u32 = WM_APP + 43;

const EDGE_CLASS: PCWSTR = w!("AliothSidePanelEdgeWnd");
const PANEL_CLASS: PCWSTR = w!("AliothSidePanelWnd");
const WM_MOUSELEAVE: u32 = 0x02A3;
const TIMER_EDGE_HOVER_ID: usize = 92;
const TIMER_PANEL_WATCH_ID: usize = 93;
const HEADER_H: f32 = 44.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelSide {
    Left = 0,
    Right = 1,
}

impl PanelSide {
    pub fn key(self) -> &'static str {
        match self {
            PanelSide::Left => "left",
            PanelSide::Right => "right",
        }
    }

    pub fn from_wparam(wp: usize) -> Self {
        if wp == 0 {
            PanelSide::Left
        } else {
            PanelSide::Right
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SidePanelConfig {
    pub enabled: bool,
    pub act_start_pct: f32,
    pub act_end_pct: f32,
    pub act_thickness_px: i32,
    pub open_delay_ms: u32,
    pub guide_enabled: bool,
    pub guide_color: String,
    pub guide_opacity: f32,
    pub guide_width_px: i32,
    pub panel_width: i32,
    pub panel_opacity: f32,
    pub panel_style: String,
    pub panel_color: String,
    pub pinned_open: bool,
    pub widget_gap: f32,
    pub widgets: Vec<String>,
}

impl SidePanelConfig {
    pub fn from_config(cfg: &Config, side: PanelSide) -> Self {
        let p = cfg
            .raw_data()
            .get("side_panels")
            .and_then(|s| s.get(side.key()));
        let get_f = |k: &str, def: f64| -> f32 {
            p.and_then(|o| o.get(k))
                .and_then(|v| v.as_f64())
                .unwrap_or(def) as f32
        };
        let get_i = |k: &str, def: i64| -> i32 {
            p.and_then(|o| o.get(k))
                .and_then(|v| v.as_i64())
                .unwrap_or(def) as i32
        };
        let get_b = |k: &str, def: bool| -> bool {
            p.and_then(|o| o.get(k))
                .and_then(|v| v.as_bool())
                .unwrap_or(def)
        };
        let get_s = |k: &str, def: &str| -> String {
            p.and_then(|o| o.get(k))
                .and_then(|v| v.as_str())
                .unwrap_or(def)
                .trim()
                .to_string()
        };
        let widgets = p
            .and_then(|o| o.get("widgets"))
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|x| x.as_str())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default();

        let start_p = get_f("act_start_pct", 20.0).clamp(0.0, 90.0);
        let end_p = get_f("act_end_pct", 80.0).clamp(start_p + 5.0, 100.0);
        Self {
            enabled: get_b("enabled", false),
            act_start_pct: start_p,
            act_end_pct: end_p,
            act_thickness_px: get_i("act_thickness_px", 8).clamp(2, 24),
            open_delay_ms: get_i("open_delay_ms", 80).clamp(10, 1000) as u32,
            guide_enabled: get_b("guide_enabled", true),
            guide_color: get_s("guide_color", "#38bdf8"),
            guide_opacity: get_f("guide_opacity", 0.35).clamp(0.0, 1.0),
            guide_width_px: get_i("guide_width_px", 4).clamp(1, 12),
            panel_width: get_i("panel_width", 360).clamp(240, 640),
            panel_opacity: get_f("panel_opacity", 0.90).clamp(0.35, 1.0),
            panel_style: get_s("panel_style", "cristal").to_ascii_lowercase(),
            panel_color: get_s("panel_color", ""),
            pinned_open: get_b("pinned_open", false),
            widget_gap: get_f("widget_gap", 8.0).clamp(4.0, 28.0),
            widgets,
        }
    }
}

pub struct SidePanelsController {
    left_cfg: SidePanelConfig,
    right_cfg: SidePanelConfig,
    left_edge: Option<Box<EdgeTriggerWindow>>,
    right_edge: Option<Box<EdgeTriggerWindow>>,
    left_drawer: Option<Box<SidePanelDrawer>>,
    right_drawer: Option<Box<SidePanelDrawer>>,
}

impl Default for SidePanelsController {
    fn default() -> Self {
        Self::new()
    }
}

impl SidePanelsController {
    pub fn new() -> Self {
        let empty = SidePanelConfig {
            enabled: false,
            act_start_pct: 20.0,
            act_end_pct: 80.0,
            act_thickness_px: 8,
            open_delay_ms: 80,
            guide_enabled: false,
            guide_color: "#38bdf8".into(),
            guide_opacity: 0.0,
            guide_width_px: 4,
            panel_width: 360,
            panel_opacity: 0.9,
            panel_style: "cristal".into(),
            panel_color: String::new(),
            pinned_open: false,
            widget_gap: 8.0,
            widgets: Vec::new(),
        };
        Self {
            left_cfg: empty.clone(),
            right_cfg: empty,
            left_edge: None,
            right_edge: None,
            left_drawer: None,
            right_drawer: None,
        }
    }

    pub fn dismiss_all(&mut self) {
        self.left_drawer = None;
        self.right_drawer = None;
        self.left_edge = None;
        self.right_edge = None;
    }

    pub fn hosted_widget_ids(&self) -> HashSet<String> {
        let mut set = HashSet::new();
        if self.left_cfg.enabled {
            for w in &self.left_cfg.widgets {
                set.insert(w.clone());
            }
        }
        if self.right_cfg.enabled {
            for w in &self.right_cfg.widgets {
                set.insert(w.clone());
            }
        }
        set
    }

    #[allow(clippy::too_many_arguments)]
    pub fn sync(
        &mut self,
        gfx: &GfxContext,
        cfg: &Config,
        dock_hwnd: HWND,
        config_path: &Path,
        runtime: &mut SharedWidgetRuntime,
        y_offset: i32,
        log: &mut dyn FnMut(&str),
    ) {
        self.left_cfg = SidePanelConfig::from_config(cfg, PanelSide::Left);
        self.right_cfg = SidePanelConfig::from_config(cfg, PanelSide::Right);

        self.sync_side(
            PanelSide::Left,
            gfx,
            cfg,
            dock_hwnd,
            config_path,
            runtime,
            y_offset,
            log,
        );
        self.sync_side(
            PanelSide::Right,
            gfx,
            cfg,
            dock_hwnd,
            config_path,
            runtime,
            y_offset,
            log,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn sync_side(
        &mut self,
        side: PanelSide,
        gfx: &GfxContext,
        cfg: &Config,
        dock_hwnd: HWND,
        config_path: &Path,
        runtime: &mut SharedWidgetRuntime,
        y_offset: i32,
        log: &mut dyn FnMut(&str),
    ) {
        let (sp_cfg, edge_slot, drawer_slot) = match side {
            PanelSide::Left => (&self.left_cfg, &mut self.left_edge, &mut self.left_drawer),
            PanelSide::Right => (
                &self.right_cfg,
                &mut self.right_edge,
                &mut self.right_drawer,
            ),
        };
        if !sp_cfg.enabled {
            *drawer_slot = None;
            *edge_slot = None;
            return;
        }

        let edge_bounds = compute_edge_bounds(sp_cfg, side, y_offset);
        if let Some(edge) = edge_slot.as_mut() {
            edge.update(sp_cfg.clone(), edge_bounds);
        } else {
            match EdgeTriggerWindow::create(gfx, dock_hwnd, side, sp_cfg.clone(), edge_bounds) {
                Ok(w) => *edge_slot = Some(w),
                Err(e) => log(&format!(
                    "[SIDEPANEL:{:?}] Error creando trigger: {e}",
                    side
                )),
            }
        }

        let should_open = sp_cfg.pinned_open || drawer_slot.is_some();
        if should_open {
            let p_bounds = compute_panel_bounds(sp_cfg, side, y_offset);
            if let Some(drw) = drawer_slot.as_mut() {
                drw.sync_props(gfx, cfg, sp_cfg.clone(), p_bounds, edge_bounds, log);
            } else {
                match SidePanelDrawer::create(
                    gfx,
                    cfg,
                    dock_hwnd,
                    config_path.to_path_buf(),
                    side,
                    sp_cfg.clone(),
                    runtime as *mut SharedWidgetRuntime,
                    p_bounds,
                    edge_bounds,
                    log,
                ) {
                    Ok(d) => *drawer_slot = Some(d),
                    Err(e) => log(&format!("[SIDEPANEL:{:?}] Error abriendo panel: {e}", side)),
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn open_side(
        &mut self,
        side: PanelSide,
        gfx: &GfxContext,
        cfg: &Config,
        dock_hwnd: HWND,
        config_path: &Path,
        runtime: &mut SharedWidgetRuntime,
        y_offset: i32,
        log: &mut dyn FnMut(&str),
    ) {
        let (sp_cfg, drawer_slot) = match side {
            PanelSide::Left => (&self.left_cfg, &mut self.left_drawer),
            PanelSide::Right => (&self.right_cfg, &mut self.right_drawer),
        };
        if !sp_cfg.enabled || drawer_slot.is_some() {
            return;
        }
        let edge_bounds = compute_edge_bounds(sp_cfg, side, y_offset);
        let p_bounds = compute_panel_bounds(sp_cfg, side, y_offset);
        match SidePanelDrawer::create(
            gfx,
            cfg,
            dock_hwnd,
            config_path.to_path_buf(),
            side,
            sp_cfg.clone(),
            runtime as *mut SharedWidgetRuntime,
            p_bounds,
            edge_bounds,
            log,
        ) {
            Ok(d) => *drawer_slot = Some(d),
            Err(e) => log(&format!("[SIDEPANEL:{:?}] Error abriendo panel: {e}", side)),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn toggle_side(
        &mut self,
        side: PanelSide,
        gfx: &GfxContext,
        cfg: &Config,
        dock_hwnd: HWND,
        config_path: &Path,
        runtime: &mut SharedWidgetRuntime,
        y_offset: i32,
        log: &mut dyn FnMut(&str),
    ) {
        let is_open = match side {
            PanelSide::Left => self.left_drawer.is_some(),
            PanelSide::Right => self.right_drawer.is_some(),
        };
        if is_open {
            self.close_side(side);
        } else {
            self.open_side(
                side,
                gfx,
                cfg,
                dock_hwnd,
                config_path,
                runtime,
                y_offset,
                log,
            );
        }
    }

    pub fn close_side(&mut self, side: PanelSide) {
        match side {
            PanelSide::Left => self.left_drawer = None,
            PanelSide::Right => self.right_drawer = None,
        }
    }
}

fn primary_work_area() -> RECT {
    let hmon = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let _ = unsafe { GetMonitorInfoW(hmon, &mut mi) };
    mi.rcWork
}

fn compute_edge_bounds(sp: &SidePanelConfig, side: PanelSide, y_offset: i32) -> RECT {
    let work = primary_work_area();
    let work_h = (work.bottom - work.top).max(400) as f32;
    let top = work.top + ((sp.act_start_pct / 100.0) * work_h).round() as i32 + y_offset;
    let bot = work.top + ((sp.act_end_pct / 100.0) * work_h).round() as i32 + y_offset;
    let thick = sp.act_thickness_px.max(sp.guide_width_px).clamp(4, 24);
    match side {
        PanelSide::Left => RECT {
            left: work.left,
            top,
            right: work.left + thick,
            bottom: bot.max(top + 40),
        },
        PanelSide::Right => RECT {
            left: work.right - thick,
            top,
            right: work.right,
            bottom: bot.max(top + 40),
        },
    }
}

fn compute_panel_bounds(sp: &SidePanelConfig, side: PanelSide, y_offset: i32) -> RECT {
    let work = primary_work_area();
    let margin = 12;
    let w = sp
        .panel_width
        .clamp(240, (work.right - work.left).saturating_sub(40));
    let top = work.top + margin + y_offset;
    let bottom = work.bottom - margin + y_offset;
    match side {
        PanelSide::Left => RECT {
            left: work.left + 8,
            top,
            right: work.left + 8 + w,
            bottom: bottom.max(top + 320),
        },
        PanelSide::Right => RECT {
            left: work.right - w - 8,
            top,
            right: work.right - 8,
            bottom: bottom.max(top + 320),
        },
    }
}

struct EdgeTriggerWindow {
    hwnd: HWND,
    dock_hwnd: HWND,
    side: PanelSide,
    cfg: SidePanelConfig,
    bounds: RECT,
    surface: WindowSurface,
    brush: ID2D1SolidColorBrush,
    hover_armed: bool,
}

impl Drop for EdgeTriggerWindow {
    fn drop(&mut self) {
        if !self.hwnd.0.is_null() {
            unsafe {
                if self.hover_armed {
                    let _ = KillTimer(Some(self.hwnd), TIMER_EDGE_HOVER_ID);
                }
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

impl EdgeTriggerWindow {
    fn create(
        gfx: &GfxContext,
        dock_hwnd: HWND,
        side: PanelSide,
        cfg: SidePanelConfig,
        bounds: RECT,
    ) -> Result<Box<Self>, String> {
        ensure_edge_class()?;
        let hinst =
            unsafe { GetModuleHandleW(None) }.map_err(|e| format!("GetModuleHandleW: {e}"))?;
        let w = (bounds.right - bounds.left).max(4);
        let h = (bounds.bottom - bounds.top).max(40);
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP,
                EDGE_CLASS,
                w!("Alioth Side Trigger"),
                WS_POPUP,
                bounds.left,
                bounds.top,
                w,
                h,
                None,
                None,
                Some(hinst.into()),
                None,
            )
        }
        .map_err(|e| format!("CreateWindowExW(edge): {e}"))?;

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
        .map_err(|e| format!("CreateSolidColorBrush(edge): {e}"))?;

        let mut win = Box::new(Self {
            hwnd,
            dock_hwnd,
            side,
            cfg,
            bounds,
            surface,
            brush,
            hover_armed: false,
        });
        let ptr = (&mut *win as *mut Self) as isize;
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr);
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        win.render();
        Ok(win)
    }

    fn update(&mut self, cfg: SidePanelConfig, bounds: RECT) {
        let changed = self.cfg != cfg || self.bounds != bounds;
        self.cfg = cfg;
        self.bounds = bounds;
        if changed {
            let w = (bounds.right - bounds.left).max(4);
            let h = (bounds.bottom - bounds.top).max(40);
            unsafe {
                let _ = SetWindowPos(
                    self.hwnd,
                    None,
                    bounds.left,
                    bounds.top,
                    w,
                    h,
                    SWP_NOACTIVATE,
                );
            }
            self.render();
        }
    }

    fn render(&self) {
        self.surface.begin_draw();
        let ctx = &self.surface.d2d_ctx;
        let w = (self.bounds.right - self.bounds.left).max(4) as f32;
        let h = (self.bounds.bottom - self.bounds.top).max(40) as f32;

        // Alpha 1 en zona invisible para capturar mouse events de Win32 de forma fiable
        set_rgba(&self.brush, 0, 0, 0, 1);
        unsafe {
            ctx.FillRectangle(
                &D2D_RECT_F {
                    left: 0.0,
                    top: 0.0,
                    right: w,
                    bottom: h,
                },
                &self.brush,
            );
        }

        if self.cfg.guide_enabled && self.cfg.guide_opacity > 0.01 {
            let (r, g, b) = parse_hex_rgb(&self.cfg.guide_color);
            let a = (self.cfg.guide_opacity * 255.0).round() as u8;
            let gw = (self.cfg.guide_width_px as f32).clamp(1.0, w);
            let gx = match self.side {
                PanelSide::Left => 0.0,
                PanelSide::Right => (w - gw).max(0.0),
            };
            set_rgba(&self.brush, r, g, b, a);
            unsafe {
                ctx.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: gx,
                            top: 4.0,
                            right: gx + gw,
                            bottom: h - 4.0,
                        },
                        radiusX: gw * 0.5,
                        radiusY: gw * 0.5,
                    },
                    &self.brush,
                );
            }
        }
        let _ = self.surface.end_draw_and_present();
    }
}

struct SidePanelDrawer {
    hwnd: HWND,
    dock_hwnd: HWND,
    gfx: *const GfxContext,
    config_path: PathBuf,
    cfg: Config,
    side: PanelSide,
    sp_cfg: SidePanelConfig,
    runtime: *mut SharedWidgetRuntime,
    bounds: RECT,
    edge_bounds: RECT,
    surface: WindowSurface,
    brush: ID2D1SolidColorBrush,
    stroke: ID2D1StrokeStyle,
    title_fmt: IDWriteTextFormat,
    btn_fmt: IDWriteTextFormat,
    scroll_y: f32,
    outside_since: Option<Instant>,
    last_refresh_at: Instant,
}

impl Drop for SidePanelDrawer {
    fn drop(&mut self) {
        if !self.hwnd.0.is_null() {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_PANEL_WATCH_ID);
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

impl SidePanelDrawer {
    #[allow(clippy::too_many_arguments)]
    fn create(
        gfx: &GfxContext,
        cfg: &Config,
        dock_hwnd: HWND,
        config_path: PathBuf,
        side: PanelSide,
        sp_cfg: SidePanelConfig,
        runtime: *mut SharedWidgetRuntime,
        bounds: RECT,
        edge_bounds: RECT,
        log: &mut dyn FnMut(&str),
    ) -> Result<Box<Self>, String> {
        ensure_panel_class()?;
        let hinst =
            unsafe { GetModuleHandleW(None) }.map_err(|e| format!("GetModuleHandleW: {e}"))?;
        let w = (bounds.right - bounds.left).max(240);
        let h = (bounds.bottom - bounds.top).max(260);

        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP,
                PANEL_CLASS,
                w!("Alioth Side Panel"),
                WS_POPUP,
                bounds.left,
                bounds.top,
                w,
                h,
                None,
                None,
                Some(hinst.into()),
                None,
            )
        }
        .map_err(|e| format!("CreateWindowExW(sidepanel): {e}"))?;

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
        .map_err(|e| format!("CreateSolidColorBrush(sidepanel): {e}"))?;
        let stroke = gfx.create_round_stroke_style()?;
        let title_fmt = gfx.create_text_format("Segoe UI", 13.0, true, false)?;
        let btn_fmt = gfx.create_text_format("Segoe UI Symbol", 12.5, true, false)?;
        unsafe {
            let _ = title_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let _ = title_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = title_fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            let _ = btn_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = btn_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        }

        let mut win = Box::new(Self {
            hwnd,
            dock_hwnd,
            gfx: gfx as *const GfxContext,
            config_path,
            cfg: cfg.clone(),
            side,
            sp_cfg,
            runtime,
            bounds,
            edge_bounds,
            surface,
            brush,
            stroke,
            title_fmt,
            btn_fmt,
            scroll_y: 0.0,
            outside_since: None,
            last_refresh_at: Instant::now(),
        });
        let ptr = (&mut *win as *mut Self) as isize;
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr);
            let _ = SetTimer(Some(hwnd), TIMER_PANEL_WATCH_ID, 150, None);
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        win.render(log);
        Ok(win)
    }

    fn sync_props(
        &mut self,
        gfx: &GfxContext,
        cfg: &Config,
        sp_cfg: SidePanelConfig,
        bounds: RECT,
        edge_bounds: RECT,
        log: &mut dyn FnMut(&str),
    ) {
        self.cfg = cfg.clone();
        self.sp_cfg = sp_cfg;
        self.edge_bounds = edge_bounds;
        let bounds_changed = self.bounds != bounds;
        let size_changed = (self.bounds.right - self.bounds.left) != (bounds.right - bounds.left)
            || (self.bounds.bottom - self.bounds.top) != (bounds.bottom - bounds.top);
        self.bounds = bounds;
        if bounds_changed {
            let w = (bounds.right - bounds.left).max(240);
            let h = (bounds.bottom - bounds.top).max(260);
            unsafe {
                let _ = SetWindowPos(
                    self.hwnd,
                    None,
                    bounds.left,
                    bounds.top,
                    w,
                    h,
                    SWP_NOACTIVATE,
                );
            }
            if size_changed {
                let _ = gfx.resize_surface(&self.surface, w as u32, h as u32);
            }
        }
        self.render(log);
    }

    fn header_buttons(&self) -> (D2D_RECT_F, D2D_RECT_F, D2D_RECT_F) {
        let w = (self.bounds.right - self.bounds.left) as f32;
        let close_r = D2D_RECT_F {
            left: w - 34.0,
            top: 9.0,
            right: w - 10.0,
            bottom: 35.0,
        };
        let gear_r = D2D_RECT_F {
            left: w - 64.0,
            top: 9.0,
            right: w - 40.0,
            bottom: 35.0,
        };
        let pin_r = D2D_RECT_F {
            left: w - 94.0,
            top: 9.0,
            right: w - 70.0,
            bottom: 35.0,
        };
        (pin_r, gear_r, close_r)
    }

    fn stacked_widget_rects(&self) -> (Vec<(String, D2D_RECT_F)>, f32) {
        let w = (self.bounds.right - self.bounds.left) as f32;
        let h = (self.bounds.bottom - self.bounds.top) as f32;
        let inner_w = (w - 24.0).max(200.0);
        let gap = self.sp_cfg.widget_gap;
        let mut cur_y = HEADER_H + 8.0 - self.scroll_y;
        let mut out = Vec::new();
        let mut total_h = 0.0f32;
        for wid in &self.sp_cfg.widgets {
            let (_, wh) = widget_natural_size(&self.cfg, wid, Some(inner_w));
            out.push((
                wid.clone(),
                D2D_RECT_F {
                    left: 12.0,
                    top: cur_y,
                    right: 12.0 + inner_w,
                    bottom: cur_y + wh,
                },
            ));
            cur_y += wh + gap;
            total_h += wh + gap;
        }
        let view_h = (h - HEADER_H - 16.0).max(100.0);
        let max_scroll = (total_h - view_h).max(0.0);
        (out, max_scroll)
    }

    fn render(&mut self, log: &mut dyn FnMut(&str)) {
        self.surface.begin_draw();
        let ctx = &self.surface.d2d_ctx;
        let w = (self.bounds.right - self.bounds.left) as f32;
        let h = (self.bounds.bottom - self.bounds.top) as f32;
        let alpha = (self.sp_cfg.panel_opacity * 250.0)
            .round()
            .clamp(90.0, 252.0) as u8;
        let (br, bg, bb) = if !self.sp_cfg.panel_color.is_empty() {
            parse_hex_rgb(&self.sp_cfg.panel_color)
        } else {
            (15, 20, 32)
        };

        let panel = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: 1.0,
                top: 1.0,
                right: w - 1.0,
                bottom: h - 1.0,
            },
            radiusX: 18.0,
            radiusY: 18.0,
        };
        set_rgba(&self.brush, br, bg, bb, alpha);
        unsafe {
            ctx.FillRoundedRectangle(&panel, &self.brush);
        }
        set_rgba(&self.brush, 255, 255, 255, 46);
        unsafe {
            ctx.DrawRoundedRectangle(&panel, &self.brush, 1.0, Some(&self.stroke));
        }

        // Header
        let title = match self.side {
            PanelSide::Left => "Panel Izquierdo",
            PanelSide::Right => "Panel Derecho",
        };
        set_rgba(&self.brush, 248, 250, 252, 240);
        let t_u16: Vec<u16> = title.encode_utf16().collect();
        unsafe {
            ctx.DrawText(
                &t_u16,
                &self.title_fmt,
                &D2D_RECT_F {
                    left: 16.0,
                    top: 6.0,
                    right: w - 102.0,
                    bottom: HEADER_H,
                },
                &self.brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }

        let (pin_r, gear_r, close_r) = self.header_buttons();
        for (rect, glyph, active) in [
            (pin_r, "📌", self.sp_cfg.pinned_open),
            (gear_r, "⚙", false),
            (close_r, "×", false),
        ] {
            if active {
                set_rgba(&self.brush, 59, 130, 246, 175);
            } else {
                set_rgba(&self.brush, 255, 255, 255, 22);
            }
            unsafe {
                ctx.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect,
                        radiusX: 7.0,
                        radiusY: 7.0,
                    },
                    &self.brush,
                );
            }
            set_rgba(&self.brush, 241, 245, 249, 235);
            let g_u16: Vec<u16> = glyph.encode_utf16().collect();
            unsafe {
                ctx.DrawText(
                    &g_u16,
                    &self.btn_fmt,
                    &rect,
                    &self.brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }

        // Widgets alojados con clip estricto
        let clip_r = D2D_RECT_F {
            left: 4.0,
            top: HEADER_H + 2.0,
            right: w - 4.0,
            bottom: h - 8.0,
        };
        let (stacked, _) = self.stacked_widget_rects();
        unsafe {
            ctx.PushAxisAlignedClip(&clip_r, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            let gfx = &*self.gfx;
            let rt = &mut *self.runtime;
            for (wid, wrect) in &stacked {
                if wrect.bottom < clip_r.top || wrect.top > clip_r.bottom {
                    continue;
                }
                draw_widget_card(
                    ctx,
                    gfx,
                    &self.brush,
                    &self.stroke,
                    &self.cfg,
                    wid,
                    *wrect,
                    rt,
                    Some(0.62),
                    log,
                );
            }
            ctx.PopAxisAlignedClip();
        }

        let _ = self.surface.end_draw_and_present();
    }

    fn request_close(&self) {
        if !self.dock_hwnd.0.is_null() {
            unsafe {
                let _ = PostMessageW(
                    Some(self.dock_hwnd),
                    WM_APP_SIDE_PANEL_CLOSE,
                    WPARAM(self.side as usize),
                    LPARAM(0),
                );
            }
        }
    }
}

fn pt_in_f(x: f32, y: f32, r: D2D_RECT_F) -> bool {
    x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
}

fn pt_in_rect_i(pt: POINT, r: RECT) -> bool {
    pt.x >= r.left && pt.x <= r.right && pt.y >= r.top && pt.y <= r.bottom
}

fn ensure_edge_class() -> Result<(), String> {
    static INIT: OnceLock<Result<(), String>> = OnceLock::new();
    INIT.get_or_init(|| {
        let hinst =
            unsafe { GetModuleHandleW(None) }.map_err(|e| format!("GetModuleHandleW: {e}"))?;
        let cursor =
            unsafe { LoadCursorW(None, IDC_ARROW) }.map_err(|e| format!("LoadCursorW: {e}"))?;
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(edge_wndproc),
            hInstance: hinst.into(),
            hIcon: HICON::default(),
            hCursor: cursor,
            lpszClassName: EDGE_CLASS,
            ..Default::default()
        };
        if unsafe { RegisterClassExW(&wc) } == 0 {
            return Err("RegisterClassExW(AliothSidePanelEdgeWnd) falló".to_string());
        }
        Ok(())
    })
    .clone()
}

fn ensure_panel_class() -> Result<(), String> {
    static INIT: OnceLock<Result<(), String>> = OnceLock::new();
    INIT.get_or_init(|| {
        let hinst =
            unsafe { GetModuleHandleW(None) }.map_err(|e| format!("GetModuleHandleW: {e}"))?;
        let cursor =
            unsafe { LoadCursorW(None, IDC_ARROW) }.map_err(|e| format!("LoadCursorW: {e}"))?;
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(panel_wndproc),
            hInstance: hinst.into(),
            hIcon: HICON::default(),
            hCursor: cursor,
            lpszClassName: PANEL_CLASS,
            ..Default::default()
        };
        if unsafe { RegisterClassExW(&wc) } == 0 {
            return Err("RegisterClassExW(AliothSidePanelWnd) falló".to_string());
        }
        Ok(())
    })
    .clone()
}

unsafe extern "system" fn edge_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut EdgeTriggerWindow;
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let st = unsafe { &mut *ptr };

    match msg {
        WM_PAINT => {
            let _ = unsafe { ValidateRect(Some(hwnd), None) };
            st.render();
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let mut tme = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            let _ = unsafe { TrackMouseEvent(&mut tme) };
            if !st.hover_armed {
                st.hover_armed = true;
                let _ = unsafe {
                    SetTimer(Some(hwnd), TIMER_EDGE_HOVER_ID, st.cfg.open_delay_ms, None)
                };
            }
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_MOUSELEAVE => {
            if st.hover_armed {
                st.hover_armed = false;
                let _ = unsafe { KillTimer(Some(hwnd), TIMER_EDGE_HOVER_ID) };
            }
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_EDGE_HOVER_ID {
                st.hover_armed = false;
                let _ = unsafe { KillTimer(Some(hwnd), TIMER_EDGE_HOVER_ID) };
                let msg_id = match st.side {
                    PanelSide::Left => WM_APP_SIDE_PANEL_LEFT_TRIGGER,
                    PanelSide::Right => WM_APP_SIDE_PANEL_RIGHT_TRIGGER,
                };
                if !st.dock_hwnd.0.is_null() {
                    let _ =
                        unsafe { PostMessageW(Some(st.dock_hwnd), msg_id, WPARAM(0), LPARAM(0)) };
                }
            }
            windows::Win32::Foundation::LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

unsafe extern "system" fn panel_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut SidePanelDrawer;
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
            if wparam.0 == TIMER_PANEL_WATCH_ID {
                let mut need_repaint = false;
                let rt = unsafe { &*st.runtime };
                if st.sp_cfg.widgets.iter().any(|w| w == "stopwatch") && rt.sw_running {
                    need_repaint = true;
                } else if st.last_refresh_at.elapsed() >= Duration::from_secs(2) {
                    if st.sp_cfg.widgets.iter().any(|w| {
                        w == "clock"
                            || w == "world_clock"
                            || w == "system_monitor"
                            || w == "battery"
                    }) {
                        need_repaint = true;
                    }
                    st.last_refresh_at = Instant::now();
                }
                if need_repaint {
                    st.render(&mut noop);
                }
                if !st.sp_cfg.pinned_open {
                    let mut pt = POINT::default();
                    let _ = unsafe { GetCursorPos(&mut pt) };
                    let inside = pt_in_rect_i(pt, st.bounds) || pt_in_rect_i(pt, st.edge_bounds);
                    if inside {
                        st.outside_since = None;
                    } else {
                        let since = st.outside_since.get_or_insert_with(Instant::now);
                        if since.elapsed() >= Duration::from_millis(420) {
                            st.request_close();
                        }
                    }
                }
            }
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) as u16) as i16 as f32;
            let (_, max_scroll) = st.stacked_widget_rects();
            let next = (st.scroll_y - (delta / 120.0) * 60.0).clamp(0.0, max_scroll);
            if (next - st.scroll_y).abs() > 0.5 {
                st.scroll_y = next;
                st.render(&mut noop);
            }
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let (pin_r, gear_r, close_r) = st.header_buttons();
            if pt_in_f(x, y, close_r) {
                st.request_close();
                return windows::Win32::Foundation::LRESULT(0);
            }
            if pt_in_f(x, y, gear_r) {
                let _ = settings_server::open_settings_ui(
                    &st.config_path,
                    st.dock_hwnd.0 as usize,
                    Some("side_panels"),
                    None,
                    None,
                );
                return windows::Win32::Foundation::LRESULT(0);
            }
            if pt_in_f(x, y, pin_r) {
                let next_pin = !st.sp_cfg.pinned_open;
                let sk = st.side.key();
                if Config::mutate_file(&st.config_path, |root| {
                    root["side_panels"][sk]["pinned_open"] = json!(next_pin);
                    Ok(())
                })
                .is_ok()
                    && !st.dock_hwnd.0.is_null()
                {
                    unsafe {
                        let _ = PostMessageW(
                            Some(st.dock_hwnd),
                            WM_APP_RELOAD_CONFIG,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                }
                return windows::Win32::Foundation::LRESULT(0);
            }

            let (stacked, _) = st.stacked_widget_rects();
            for (wid, wrect) in stacked {
                if pt_in_f(x, y, wrect) {
                    let outcome = unsafe {
                        handle_widget_click(
                            &st.cfg,
                            &st.config_path,
                            &wid,
                            wrect,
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
                                let _ = SetFocus(Some(hwnd));
                            }
                            st.render(&mut noop);
                        }
                        WidgetClickOutcome::Repaint => st.render(&mut noop),
                        WidgetClickOutcome::ReloadConfig | WidgetClickOutcome::None => {}
                    }
                    break;
                }
            }
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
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
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_CHAR => {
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
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
