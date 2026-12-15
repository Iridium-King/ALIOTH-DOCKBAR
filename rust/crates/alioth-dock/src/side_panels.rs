use crate::desktop_widgets::{
    draw_widget_card, handle_notes_typing, handle_todo_typing, handle_todo_wheel,
    handle_widget_click, widget_natural_size, SharedWidgetRuntime, WidgetClickOutcome,
};
use crate::effects::set_rgba;
use crate::gfx::{parse_hex_rgb, GfxContext, WindowSurface};
use crate::settings_server::{self, WM_APP_RELOAD_CONFIG};
use crate::surface::{paint_surface_d2d, set_native_blur, surface_style_spec, system_dpi_scale};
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
    SWP_NOACTIVATE, SWP_NOSIZE, SW_SHOWNOACTIVATE, WM_APP, WM_CHAR, WM_KEYDOWN, WM_LBUTTONDOWN,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WM_TIMER, WNDCLASSEXW, WS_EX_NOACTIVATE,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

pub const WM_APP_SIDE_PANEL_LEFT_TRIGGER: u32 = WM_APP + 40;
pub const WM_APP_SIDE_PANEL_RIGHT_TRIGGER: u32 = WM_APP + 41;
pub const WM_APP_SIDE_PANEL_CLOSE: u32 = WM_APP + 42;
pub const WM_APP_TEST_SIDE_PANEL: u32 = WM_APP + 43;
pub const WM_APP_PREVIEW_SIDE_PANEL_ZONE: u32 = WM_APP + 46;

const EDGE_CLASS: PCWSTR = w!("AliothSidePanelEdgeWnd");
const PANEL_CLASS: PCWSTR = w!("AliothSidePanelWnd");
const PREVIEW_CLASS: PCWSTR = w!("AliothZonePreviewWnd");
const WM_MOUSELEAVE: u32 = 0x02A3;
const TIMER_EDGE_HOVER_ID: usize = 92;
const TIMER_PANEL_WATCH_ID: usize = 93;
const TIMER_PANEL_SLIDE_ID: usize = 94;
const TIMER_ZONE_PREVIEW_ID: usize = 95;
const HEADER_H: f32 = 44.0;
const TAB_BAR_H: f32 = 30.0;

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
pub struct SidePanelTab {
    pub id: String,
    pub name: String,
    pub color: String,
    pub widgets: Vec<String>,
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
    pub widget_opacity: f32,
    pub panel_style: String,
    pub panel_color: String,
    pub panel_bg_image: String,
    pub panel_bg_image_dim: f32,
    pub pinned_open: bool,
    pub widget_gap: f32,
    pub widgets: Vec<String>,
    pub tabs: Vec<SidePanelTab>,
    pub active_tab: String,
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
        let widgets: Vec<String> = p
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

        let mut tabs: Vec<SidePanelTab> = p
            .and_then(|o| o.get("tabs"))
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .take(8)
                    .enumerate()
                    .filter_map(|(i, item)| {
                        let obj = item.as_object()?;
                        let id = obj
                            .get("id")
                            .and_then(|v| v.as_str())
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string)
                            .unwrap_or_else(|| format!("tab_{}", i + 1));
                        let name = obj
                            .get("name")
                            .and_then(|v| v.as_str())
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string)
                            .unwrap_or_else(|| format!("Pestaña {}", i + 1));
                        let color = obj
                            .get("color")
                            .and_then(|v| v.as_str())
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .unwrap_or("#60a5fa")
                            .to_string();
                        let tw: Vec<String> = obj
                            .get("widgets")
                            .and_then(|v| v.as_array())
                            .map(|warr| {
                                warr.iter()
                                    .filter_map(|x| x.as_str())
                                    .map(|s| s.trim().to_string())
                                    .filter(|s| !s.is_empty())
                                    .collect()
                            })
                            .unwrap_or_default();
                        Some(SidePanelTab {
                            id,
                            name,
                            color,
                            widgets: tw,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();

        if tabs.is_empty() {
            tabs.push(SidePanelTab {
                id: "general".to_string(),
                name: "General".to_string(),
                color: "#60a5fa".to_string(),
                widgets: widgets.clone(),
            });
        }
        let raw_active = get_s("active_tab", "");
        let active_tab = if tabs.iter().any(|t| t.id == raw_active) {
            raw_active
        } else {
            tabs[0].id.clone()
        };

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
            panel_width: get_i("panel_width", 380).clamp(240, 820),
            panel_opacity: get_f("panel_opacity", 0.90).clamp(0.20, 1.0),
            widget_opacity: get_f("widget_opacity", 0.78).clamp(0.15, 1.0),
            panel_style: get_s("panel_style", "cristal").to_ascii_lowercase(),
            panel_color: get_s("panel_color", ""),
            panel_bg_image: get_s("panel_bg_image", ""),
            panel_bg_image_dim: get_f("panel_bg_image_dim", 0.42).clamp(0.0, 0.9),
            pinned_open: get_b("pinned_open", false),
            widget_gap: get_f("widget_gap", 10.0).clamp(4.0, 32.0),
            widgets,
            tabs,
            active_tab,
        }
    }

    pub fn active_widgets(&self, selected_tab_id: &str) -> &[String] {
        if let Some(tab) = self.tabs.iter().find(|t| t.id == selected_tab_id) {
            return &tab.widgets;
        }
        if let Some(tab) = self.tabs.first() {
            return &tab.widgets;
        }
        &self.widgets
    }
}

pub struct SidePanelsController {
    left_cfg: SidePanelConfig,
    right_cfg: SidePanelConfig,
    left_edge: Option<Box<EdgeTriggerWindow>>,
    right_edge: Option<Box<EdgeTriggerWindow>>,
    left_drawer: Option<Box<SidePanelDrawer>>,
    right_drawer: Option<Box<SidePanelDrawer>>,
    zone_preview: Option<Box<ZonePreviewWindow>>,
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
            panel_width: 380,
            panel_opacity: 0.9,
            widget_opacity: 0.78,
            panel_style: "cristal".into(),
            panel_color: String::new(),
            panel_bg_image: String::new(),
            panel_bg_image_dim: 0.42,
            pinned_open: false,
            widget_gap: 10.0,
            widgets: Vec::new(),
            tabs: Vec::new(),
            active_tab: String::new(),
        };
        Self {
            left_cfg: empty.clone(),
            right_cfg: empty,
            left_edge: None,
            right_edge: None,
            left_drawer: None,
            right_drawer: None,
            zone_preview: None,
        }
    }

    pub fn dismiss_all(&mut self) {
        self.left_drawer = None;
        self.right_drawer = None;
        self.left_edge = None;
        self.right_edge = None;
        self.zone_preview = None;
    }

    pub fn hosted_widget_ids(&self) -> HashSet<String> {
        let mut set = HashSet::new();
        for sp in [&self.left_cfg, &self.right_cfg] {
            if !sp.enabled {
                continue;
            }
            for w in &sp.widgets {
                set.insert(w.clone());
            }
            for t in &sp.tabs {
                for w in &t.widgets {
                    set.insert(w.clone());
                }
            }
        }
        set
    }

    pub fn preview_zone(
        &mut self,
        gfx: &GfxContext,
        cfg: &Config,
        side: PanelSide,
        y_offset: i32,
        log: &mut dyn FnMut(&str),
    ) {
        let sp = SidePanelConfig::from_config(cfg, side);
        let work = primary_work_area();
        let work_h = (work.bottom - work.top).max(400) as f32;
        let top = work.top + ((sp.act_start_pct / 100.0) * work_h).round() as i32 + y_offset;
        let bot = work.top + ((sp.act_end_pct / 100.0) * work_h).round() as i32 + y_offset;
        let thick = ((sp.act_thickness_px as f32).max(12.0) * system_dpi_scale()).round() as i32;
        let bounds = match side {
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
        };
        let color = parse_hex_rgb(&sp.guide_color);
        self.zone_preview = None;
        match ZonePreviewWindow::create(gfx, bounds, color) {
            Ok(w) => self.zone_preview = Some(w),
            Err(e) => log(&format!("[SIDEPANEL] Error creando zone preview: {e}")),
        }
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
        runtime.dock_hwnd = dock_hwnd;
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
    active_tab_id: String,
    runtime: *mut SharedWidgetRuntime,
    bounds: RECT,
    edge_bounds: RECT,
    surface: WindowSurface,
    brush: ID2D1SolidColorBrush,
    stroke: ID2D1StrokeStyle,
    title_fmt: IDWriteTextFormat,
    tab_fmt: IDWriteTextFormat,
    btn_fmt: IDWriteTextFormat,
    dpi: f32,
    scroll_y: f32,
    outside_since: Option<Instant>,
    last_refresh_at: Instant,
    slide_started_at: Option<Instant>,
    slide_from_x: i32,
}

impl Drop for SidePanelDrawer {
    fn drop(&mut self) {
        if !self.hwnd.0.is_null() {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_PANEL_WATCH_ID);
                let _ = KillTimer(Some(self.hwnd), TIMER_PANEL_SLIDE_ID);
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
        let dpi = system_dpi_scale();
        let hinst =
            unsafe { GetModuleHandleW(None) }.map_err(|e| format!("GetModuleHandleW: {e}"))?;
        let w = (bounds.right - bounds.left).max(240);
        let h = (bounds.bottom - bounds.top).max(260);
        let animate_slide = bounds.top < 1400;
        let start_x = if animate_slide {
            match side {
                PanelSide::Left => bounds.left - (w / 3).min(120),
                PanelSide::Right => bounds.left + (w / 3).min(120),
            }
        } else {
            bounds.left
        };

        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP,
                PANEL_CLASS,
                w!("Alioth Side Panel"),
                WS_POPUP,
                start_x,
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
        let title_fmt = gfx.create_text_format("Segoe UI", 13.5 * dpi, true, false)?;
        let tab_fmt = gfx.create_text_format("Segoe UI", 10.5 * dpi, true, false)?;
        let btn_fmt = gfx.create_text_format("Segoe UI Symbol", 12.5 * dpi, true, false)?;
        unsafe {
            let _ = title_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let _ = title_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = title_fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            let _ = tab_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = tab_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = tab_fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            let _ = btn_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = btn_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        }

        let active_tab_id = sp_cfg.active_tab.clone();
        let mut win = Box::new(Self {
            hwnd,
            dock_hwnd,
            gfx: gfx as *const GfxContext,
            config_path,
            cfg: cfg.clone(),
            side,
            sp_cfg,
            active_tab_id,
            runtime,
            bounds,
            edge_bounds,
            surface,
            brush,
            stroke,
            title_fmt,
            tab_fmt,
            btn_fmt,
            dpi,
            scroll_y: 0.0,
            outside_since: None,
            last_refresh_at: Instant::now(),
            slide_started_at: if animate_slide {
                Some(Instant::now())
            } else {
                None
            },
            slide_from_x: start_x,
        });
        let ptr = (&mut *win as *mut Self) as isize;
        win.apply_blur();
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr);
            let _ = SetTimer(Some(hwnd), TIMER_PANEL_WATCH_ID, 150, None);
            if animate_slide {
                let _ = SetTimer(Some(hwnd), TIMER_PANEL_SLIDE_ID, 16, None);
            }
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        win.render(log);
        Ok(win)
    }

    fn apply_blur(&self) {
        let w = (self.bounds.right - self.bounds.left).max(240);
        let h = (self.bounds.bottom - self.bounds.top).max(260);
        let spec = surface_style_spec(&self.sp_cfg.panel_style, true);
        let enable = spec.wants_blur && self.sp_cfg.panel_opacity > 0.02;
        let rad = (spec.radius * self.dpi).round() as i32;
        set_native_blur(self.hwnd, enable, Some((w, h, rad)));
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
        if !sp_cfg.tabs.iter().any(|t| t.id == self.active_tab_id) {
            self.active_tab_id = sp_cfg.active_tab.clone();
        }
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
        self.apply_blur();
        self.render(log);
    }

    fn header_h(&self) -> f32 {
        HEADER_H * self.dpi
    }

    fn tabs_bottom(&self) -> f32 {
        if self.sp_cfg.tabs.len() > 1 {
            self.header_h() + TAB_BAR_H * self.dpi + 6.0 * self.dpi
        } else {
            self.header_h()
        }
    }

    #[allow(clippy::type_complexity)]
    fn tab_rects(&self) -> Vec<(String, String, (u8, u8, u8), D2D_RECT_F)> {
        if self.sp_cfg.tabs.len() <= 1 {
            return Vec::new();
        }
        let d = self.dpi;
        let w = (self.bounds.right - self.bounds.left) as f32;
        let y1 = self.header_h() + 2.0 * d;
        let y2 = y1 + (TAB_BAR_H - 4.0) * d;
        let gap = 6.0 * d;
        let pad_x = 12.0 * d;
        let avail = (w - pad_x * 2.0).max(120.0);
        let n = self.sp_cfg.tabs.len() as f32;
        let pill_w = ((avail - gap * (n - 1.0)) / n).clamp(52.0 * d, 140.0 * d);
        let mut x = pad_x;
        let mut out = Vec::new();
        for tab in &self.sp_cfg.tabs {
            if x + pill_w > w - pad_x + 2.0 {
                break;
            }
            out.push((
                tab.id.clone(),
                tab.name.clone(),
                parse_hex_rgb(&tab.color),
                D2D_RECT_F {
                    left: x,
                    top: y1,
                    right: x + pill_w,
                    bottom: y2,
                },
            ));
            x += pill_w + gap;
        }
        out
    }

    fn header_buttons(&self) -> (D2D_RECT_F, D2D_RECT_F, D2D_RECT_F) {
        let d = self.dpi;
        let w = (self.bounds.right - self.bounds.left) as f32;
        let btn = 26.0 * d;
        let top = (self.header_h() - btn) * 0.5;
        let gap = 6.0 * d;
        let close_r = D2D_RECT_F {
            left: w - 10.0 * d - btn,
            top,
            right: w - 10.0 * d,
            bottom: top + btn,
        };
        let gear_r = D2D_RECT_F {
            left: close_r.left - gap - btn,
            top,
            right: close_r.left - gap,
            bottom: top + btn,
        };
        let pin_r = D2D_RECT_F {
            left: gear_r.left - gap - btn,
            top,
            right: gear_r.left - gap,
            bottom: top + btn,
        };
        (pin_r, gear_r, close_r)
    }

    fn stacked_widget_rects(&self) -> (Vec<(String, D2D_RECT_F)>, f32) {
        let d = self.dpi;
        let w = (self.bounds.right - self.bounds.left) as f32;
        let h = (self.bounds.bottom - self.bounds.top) as f32;
        let pad_x = 12.0 * d;
        let inner_w = (w - pad_x * 2.0).max(200.0);
        let gap = self.sp_cfg.widget_gap * d;
        let content_top = self.tabs_bottom() + 6.0 * d;
        let mut cur_y = content_top - self.scroll_y;
        let mut out = Vec::new();
        let mut total_h = 0.0f32;
        for wid in self.sp_cfg.active_widgets(&self.active_tab_id) {
            let (_, wh) = widget_natural_size(&self.cfg, wid, Some(inner_w));
            out.push((
                wid.clone(),
                D2D_RECT_F {
                    left: pad_x,
                    top: cur_y,
                    right: pad_x + inner_w,
                    bottom: cur_y + wh,
                },
            ));
            cur_y += wh + gap;
            total_h += wh + gap;
        }
        let view_h = (h - content_top - 12.0 * d).max(100.0);
        let max_scroll = (total_h - view_h).max(0.0);
        (out, max_scroll)
    }

    fn render(&mut self, log: &mut dyn FnMut(&str)) {
        self.surface.begin_draw();
        let ctx = &self.surface.d2d_ctx;
        let d = self.dpi;
        let w = (self.bounds.right - self.bounds.left) as f32;
        let h = (self.bounds.bottom - self.bounds.top) as f32;
        let panel_rect = D2D_RECT_F {
            left: 1.0,
            top: 1.0,
            right: w - 1.0,
            bottom: h - 1.0,
        };
        let bg_bmp = unsafe {
            let gfx = &*self.gfx;
            let rt = &mut *self.runtime;
            rt.get_or_load_bg_image(gfx, &self.sp_cfg.panel_bg_image, log)
        };
        paint_surface_d2d(
            ctx,
            &self.brush,
            &self.stroke,
            panel_rect,
            &self.sp_cfg.panel_style,
            self.sp_cfg.panel_opacity,
            &self.sp_cfg.panel_color,
            bg_bmp.as_ref(),
            self.sp_cfg.panel_bg_image_dim,
            true,
            d,
        );

        // Header
        let title = match self.side {
            PanelSide::Left => "Panel Izquierdo",
            PanelSide::Right => "Panel Derecho",
        };
        let (pin_r, gear_r, close_r) = self.header_buttons();
        set_rgba(&self.brush, 248, 250, 252, 240);
        let t_u16: Vec<u16> = title.encode_utf16().collect();
        unsafe {
            ctx.DrawText(
                &t_u16,
                &self.title_fmt,
                &D2D_RECT_F {
                    left: 16.0 * d,
                    top: 4.0 * d,
                    right: pin_r.left - 8.0 * d,
                    bottom: self.header_h(),
                },
                &self.brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }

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
                        radiusX: 7.0 * d,
                        radiusY: 7.0 * d,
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

        // Barra de pestañas (cuando hay 2+ tabs configurados)
        for (tid, tname, (tr, tg, tb), trect) in self.tab_rects() {
            let active = tid == self.active_tab_id;
            set_rgba(&self.brush, tr, tg, tb, if active { 185 } else { 36 });
            unsafe {
                ctx.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: trect,
                        radiusX: 11.0 * d,
                        radiusY: 11.0 * d,
                    },
                    &self.brush,
                );
            }
            if active {
                set_rgba(&self.brush, 255, 255, 255, 115);
                unsafe {
                    ctx.DrawRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: trect,
                            radiusX: 11.0 * d,
                            radiusY: 11.0 * d,
                        },
                        &self.brush,
                        1.0 * d,
                        None,
                    );
                }
            }
            set_rgba(&self.brush, 248, 250, 252, if active { 255 } else { 210 });
            let u16s: Vec<u16> = tname.encode_utf16().collect();
            unsafe {
                ctx.DrawText(
                    &u16s,
                    &self.tab_fmt,
                    &trect,
                    &self.brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }

        // Widgets alojados con clip estricto
        let clip_r = D2D_RECT_F {
            left: 4.0 * d,
            top: self.tabs_bottom() + 2.0 * d,
            right: w - 4.0 * d,
            bottom: h - 8.0 * d,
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
                    Some(self.sp_cfg.widget_opacity),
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
            if wparam.0 == TIMER_PANEL_SLIDE_ID {
                if let Some(t0) = st.slide_started_at {
                    let frac = (t0.elapsed().as_secs_f32() / 0.16).clamp(0.0, 1.0);
                    let ease = 1.0 - (1.0 - frac).powi(3);
                    let cur_x = st.slide_from_x
                        + (((st.bounds.left - st.slide_from_x) as f32) * ease).round() as i32;
                    unsafe {
                        let _ = SetWindowPos(
                            hwnd,
                            None,
                            cur_x,
                            st.bounds.top,
                            0,
                            0,
                            SWP_NOSIZE | SWP_NOACTIVATE,
                        );
                    }
                    if frac >= 1.0 {
                        st.slide_started_at = None;
                        unsafe {
                            let _ = KillTimer(Some(hwnd), TIMER_PANEL_SLIDE_ID);
                        }
                    }
                }
                return windows::Win32::Foundation::LRESULT(0);
            }
            if wparam.0 == TIMER_PANEL_WATCH_ID {
                let mut need_repaint = false;
                let rt = unsafe { &*st.runtime };
                let active_widgets = st.sp_cfg.active_widgets(&st.active_tab_id);
                if active_widgets.iter().any(|w| w == "stopwatch") && rt.sw_running {
                    need_repaint = true;
                } else if st.last_refresh_at.elapsed() >= Duration::from_secs(2) {
                    if active_widgets.iter().any(|w| {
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
            let delta = ((wparam.0 >> 16) as u16) as i16;
            let (stacked, max_scroll) = st.stacked_widget_rects();
            // Si el panel no necesita scroll o el cursor está sobre todo_list, scroll a todo_list
            let mut pt = POINT::default();
            let _ = unsafe { GetCursorPos(&mut pt) };
            let lx = (pt.x - st.bounds.left) as f32;
            let ly = (pt.y - st.bounds.top) as f32;
            let over_todo = stacked
                .iter()
                .any(|(wid, r)| wid == "todo_list" && pt_in_f(lx, ly, *r));
            if over_todo && max_scroll < 2.0 {
                let lines = i32::from(delta) / 120;
                if lines != 0 && unsafe { handle_todo_wheel(&st.cfg, lines, &mut *st.runtime) } {
                    st.render(&mut noop);
                    return windows::Win32::Foundation::LRESULT(0);
                }
            }
            let next =
                (st.scroll_y - (f32::from(delta) / 120.0) * (60.0 * st.dpi)).clamp(0.0, max_scroll);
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

            // Click en pestañas del panel lateral
            for (tid, _, _, trect) in st.tab_rects() {
                if pt_in_f(x, y, trect) {
                    if tid != st.active_tab_id {
                        st.active_tab_id = tid.clone();
                        st.scroll_y = 0.0;
                        let sk = st.side.key();
                        let _ = Config::mutate_file(&st.config_path, |root| {
                            root["side_panels"][sk]["active_tab"] = json!(tid);
                            Ok(())
                        });
                        st.render(&mut noop);
                    }
                    return windows::Win32::Foundation::LRESULT(0);
                }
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
                .or_else(|| {
                    handle_notes_typing(
                        &st.config_path,
                        None,
                        Some(vk),
                        &mut *st.runtime,
                        st.dock_hwnd,
                    )
                })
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
                    .or_else(|| {
                        handle_notes_typing(
                            &st.config_path,
                            Some(ch),
                            None,
                            &mut *st.runtime,
                            st.dock_hwnd,
                        )
                    })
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

struct ZonePreviewWindow {
    hwnd: HWND,
    bounds: RECT,
    color: (u8, u8, u8),
    surface: WindowSurface,
    brush: ID2D1SolidColorBrush,
}

impl Drop for ZonePreviewWindow {
    fn drop(&mut self) {
        if !self.hwnd.0.is_null() {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_ZONE_PREVIEW_ID);
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

impl ZonePreviewWindow {
    fn create(gfx: &GfxContext, bounds: RECT, color: (u8, u8, u8)) -> Result<Box<Self>, String> {
        ensure_preview_class()?;
        let hinst =
            unsafe { GetModuleHandleW(None) }.map_err(|e| format!("GetModuleHandleW: {e}"))?;
        let w = (bounds.right - bounds.left).max(8);
        let h = (bounds.bottom - bounds.top).max(40);
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP,
                PREVIEW_CLASS,
                w!("Alioth Zone Preview"),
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
        .map_err(|e| format!("CreateWindowExW(zone_preview): {e}"))?;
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
        .map_err(|e| format!("CreateSolidColorBrush(zone_preview): {e}"))?;
        let mut win = Box::new(Self {
            hwnd,
            bounds,
            color,
            surface,
            brush,
        });
        let ptr = (&mut *win as *mut Self) as isize;
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr);
            let _ = SetTimer(Some(hwnd), TIMER_ZONE_PREVIEW_ID, 2500, None);
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        win.render();
        Ok(win)
    }

    fn render(&self) {
        self.surface.begin_draw();
        let ctx = &self.surface.d2d_ctx;
        let w = (self.bounds.right - self.bounds.left).max(8) as f32;
        let h = (self.bounds.bottom - self.bounds.top).max(40) as f32;
        let (r, g, b) = self.color;
        set_rgba(&self.brush, r, g, b, 210);
        unsafe {
            ctx.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: 1.0,
                        top: 2.0,
                        right: w - 1.0,
                        bottom: h - 2.0,
                    },
                    radiusX: (w * 0.5).min(8.0),
                    radiusY: (w * 0.5).min(8.0),
                },
                &self.brush,
            );
        }
        let _ = self.surface.end_draw_and_present();
    }
}

fn ensure_preview_class() -> Result<(), String> {
    static INIT: OnceLock<Result<(), String>> = OnceLock::new();
    INIT.get_or_init(|| {
        let hinst =
            unsafe { GetModuleHandleW(None) }.map_err(|e| format!("GetModuleHandleW: {e}"))?;
        let cursor =
            unsafe { LoadCursorW(None, IDC_ARROW) }.map_err(|e| format!("LoadCursorW: {e}"))?;
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(preview_wndproc),
            hInstance: hinst.into(),
            hIcon: HICON::default(),
            hCursor: cursor,
            lpszClassName: PREVIEW_CLASS,
            ..Default::default()
        };
        if unsafe { RegisterClassExW(&wc) } == 0 {
            return Err("RegisterClassExW(AliothZonePreviewWnd) falló".to_string());
        }
        Ok(())
    })
    .clone()
}

unsafe extern "system" fn preview_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut ZonePreviewWindow;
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
        WM_TIMER => {
            if wparam.0 == TIMER_ZONE_PREVIEW_ID {
                unsafe {
                    let _ = KillTimer(Some(hwnd), TIMER_ZONE_PREVIEW_ID);
                    let _ = ShowWindow(hwnd, windows::Win32::UI::WindowsAndMessaging::SW_HIDE);
                }
            }
            windows::Win32::Foundation::LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
