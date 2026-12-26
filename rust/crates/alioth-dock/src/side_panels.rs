use crate::desktop_widgets::{
    commit_all_inline_edits, draw_widget_card, handle_notes_typing, handle_todo_typing,
    handle_todo_wheel, handle_widget_click, handle_widget_lbuttonup, handle_widget_mousemove,
    handle_widget_right_click, handle_widget_wheel, sync_todo_tooltip,
    widget_natural_size_with_runtime, PanelWidgetContext, SharedWidgetRuntime, WidgetClickOutcome,
    WidgetMoveOutcome,
};
use crate::effects::set_rgba;
use crate::gfx::{parse_hex_rgb, GfxContext, WindowSurface};
use crate::menu::is_menu_active;
use crate::settings_server::{self, WM_APP_RELOAD_CONFIG};
use crate::surface::{
    paint_surface_d2d, set_native_blur_box, surface_style_spec, system_dpi_scale,
};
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
    ID2D1DeviceContext, ID2D1SolidColorBrush, ID2D1StrokeStyle, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE, D2D1_ROUNDED_RECT,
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
    GetAsyncKeyState, ReleaseCapture, SetCapture, SetFocus, TrackMouseEvent, TME_LEAVE,
    TRACKMOUSEEVENT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos, GetForegroundWindow,
    GetWindowLongPtrW, KillTimer, LoadCursorW, PostMessageW, RegisterClassExW, SetCursor,
    SetForegroundWindow, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, CS_HREDRAW,
    CS_VREDRAW, GWLP_USERDATA, HICON, IDC_ARROW, IDC_HAND, IDC_SIZENS, IDC_SIZEWE, SWP_NOACTIVATE,
    SWP_NOSIZE, SW_HIDE, SW_SHOWNOACTIVATE, WM_ACTIVATE, WM_APP, WM_CAPTURECHANGED, WM_CHAR,
    WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WM_RBUTTONUP,
    WM_SETCURSOR, WM_TIMER, WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows_numerics::Vector2;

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
const HEADER_H: f32 = 38.0;
const TAB_BAR_H: f32 = 28.0;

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
    pub widget_style: String,
    pub widget_color: String,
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
            panel_width: get_i("panel_width", 360).clamp(220, 640),
            panel_opacity: get_f("panel_opacity", 0.90).clamp(0.20, 1.0),
            widget_opacity: get_f("widget_opacity", 0.78).clamp(0.15, 1.0),
            panel_style: get_s("panel_style", "cristal").to_ascii_lowercase(),
            panel_color: get_s("panel_color", ""),
            widget_style: get_s("widget_style", "").to_ascii_lowercase(),
            widget_color: get_s("widget_color", ""),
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
            widget_style: String::new(),
            widget_color: String::new(),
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
        if !runtime.alerts.is_loaded() {
            runtime.alerts.load_from_config(cfg);
        }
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
            let p_bounds = compute_panel_bounds(sp_cfg, side, cfg, y_offset);
            if let Some(drw) = drawer_slot.as_mut() {
                drw.sync_props(gfx, cfg, sp_cfg.clone(), p_bounds, log);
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
                    log,
                ) {
                    Ok(d) => *drawer_slot = Some(d),
                    Err(e) => log(&format!("[SIDEPANEL:{:?}] Error abriendo panel: {e}", side)),
                }
            }
        }
        if let Some(edge) = edge_slot.as_mut() {
            edge.set_visible(drawer_slot.is_none());
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn open_side(
        &mut self,
        side: PanelSide,
        tab_idx: Option<usize>,
        gfx: &GfxContext,
        cfg: &Config,
        dock_hwnd: HWND,
        config_path: &Path,
        runtime: &mut SharedWidgetRuntime,
        y_offset: i32,
        log: &mut dyn FnMut(&str),
    ) {
        let (sp_cfg, drawer_slot, edge_slot) = match side {
            PanelSide::Left => (&self.left_cfg, &mut self.left_drawer, &mut self.left_edge),
            PanelSide::Right => (
                &self.right_cfg,
                &mut self.right_drawer,
                &mut self.right_edge,
            ),
        };
        if !sp_cfg.enabled {
            return;
        }
        let target_tab_id = tab_idx
            .and_then(|i| sp_cfg.tabs.get(i))
            .map(|t| t.id.clone());
        if let Some(drw) = drawer_slot.as_mut() {
            if drw.is_closing {
                drw.cancel_closing();
            }
            if let Some(tid) = target_tab_id {
                drw.switch_to_tab(&tid, log);
            }
            if let Some(edge) = edge_slot.as_mut() {
                edge.set_visible(false);
            }
            return;
        }
        let p_bounds = compute_panel_bounds(sp_cfg, side, cfg, y_offset);
        let mut launch_cfg = sp_cfg.clone();
        if let Some(tid) = target_tab_id {
            launch_cfg.active_tab = tid;
        }
        match SidePanelDrawer::create(
            gfx,
            cfg,
            dock_hwnd,
            config_path.to_path_buf(),
            side,
            launch_cfg,
            runtime as *mut SharedWidgetRuntime,
            p_bounds,
            log,
        ) {
            Ok(d) => {
                *drawer_slot = Some(d);
                if let Some(edge) = edge_slot.as_mut() {
                    edge.set_visible(false);
                }
            }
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
                None,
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
            PanelSide::Left => {
                self.left_drawer = None;
                if let Some(edge) = self.left_edge.as_mut() {
                    edge.set_visible(true);
                }
            }
            PanelSide::Right => {
                self.right_drawer = None;
                if let Some(edge) = self.right_edge.as_mut() {
                    edge.set_visible(true);
                }
            }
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

fn panel_width_bounds(work: RECT, dpi: f32) -> (i32, i32) {
    let work_w = (work.right - work.left).max(480);
    let min_w = ((220.0 * dpi).round() as i32).max(220);
    let cap_by_screen = ((work_w as f32) * 0.55).round() as i32;
    let cap_by_dpi = (640.0 * dpi).round() as i32;
    let max_w = cap_by_screen.min(cap_by_dpi).max(min_w + 40);
    (min_w, max_w)
}

fn top_dock_reserve_px(cfg: &Config, dpi: f32) -> i32 {
    let raw = cfg.raw_data();
    let pos = raw
        .pointer("/general/position")
        .and_then(|v| v.as_str())
        .unwrap_or("bottom");
    if !pos.eq_ignore_ascii_case("top") {
        return 0;
    }
    let autohide = raw
        .pointer("/general/autohide")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if autohide {
        return 0;
    }
    let icon_sz = raw
        .pointer("/appearance/icon_size")
        .and_then(|v| v.as_f64())
        .unwrap_or(56.0)
        .clamp(32.0, 96.0) as f32;
    let edge_off = raw
        .pointer("/appearance/edge_offset")
        .and_then(|v| v.as_f64())
        .unwrap_or(6.0)
        .clamp(0.0, 64.0) as f32;
    // Margen para que la cabecera de los paneles laterales no quede bajo la Dockbar fija superior.
    ((32.0 + edge_off + icon_sz + 24.0) * dpi).round() as i32
}

fn compute_panel_bounds(
    sp: &SidePanelConfig,
    side: PanelSide,
    cfg: &Config,
    y_offset: i32,
) -> RECT {
    let work = primary_work_area();
    let dpi = system_dpi_scale();
    let (min_w, max_w) = panel_width_bounds(work, dpi);
    let w = ((sp.panel_width as f32) * dpi).round() as i32;
    let w = w.clamp(min_w, max_w);
    let top_reserve = if y_offset >= 1500 {
        0
    } else {
        top_dock_reserve_px(cfg, dpi)
    };
    let top = work.top + y_offset + top_reserve;
    let bottom = (work.bottom + y_offset).max(top + 320);
    match side {
        PanelSide::Left => RECT {
            left: work.left,
            top,
            right: work.left + w,
            bottom,
        },
        PanelSide::Right => RECT {
            left: work.right - w,
            top,
            right: work.right,
            bottom,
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
    hover_tab_idx: usize,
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
            hover_tab_idx: 0,
        });
        let ptr = (&mut *win as *mut Self) as isize;
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr);
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        win.render();
        Ok(win)
    }

    fn set_visible(&mut self, vis: bool) {
        if !vis && self.hover_armed {
            self.hover_armed = false;
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_EDGE_HOVER_ID);
            }
        }
        unsafe {
            let _ = ShowWindow(self.hwnd, if vis { SW_SHOWNOACTIVATE } else { SW_HIDE });
        }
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
            let a = (self.cfg.guide_opacity * 255.0).round() as u8;
            let gw = (self.cfg.guide_width_px as f32).clamp(1.0, w);
            let gx = match self.side {
                PanelSide::Left => 0.0,
                PanelSide::Right => (w - gw).max(0.0),
            };
            let n = self.cfg.tabs.len().max(1);
            let seg_h = h / (n as f32);
            for i in 0..n {
                let (r, g, b) = if n > 1 {
                    parse_hex_rgb(&self.cfg.tabs[i].color)
                } else {
                    parse_hex_rgb(&self.cfg.guide_color)
                };
                let y1 = (i as f32) * seg_h + 3.0;
                let y2 = (((i + 1) as f32) * seg_h - 3.0).max(y1 + 6.0);
                set_rgba(&self.brush, r, g, b, a);
                unsafe {
                    ctx.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: gx,
                                top: y1,
                                right: gx + gw,
                                bottom: y2,
                            },
                            radiusX: gw * 0.5,
                            radiusY: gw * 0.5,
                        },
                        &self.brush,
                    );
                }
            }
        }
        let _ = self.surface.end_draw_and_present();
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DrawerHover {
    None,
    Pin,
    Gear,
    Close,
    Tab(usize),
    Scroll,
    Resize,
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
    surface: WindowSurface,
    brush: ID2D1SolidColorBrush,
    stroke: ID2D1StrokeStyle,
    title_fmt: IDWriteTextFormat,
    tab_fmt: IDWriteTextFormat,
    dpi: f32,
    scroll_y: f32,
    outside_since: Option<Instant>,
    last_refresh_at: Instant,
    slide_started_at: Option<Instant>,
    slide_from_x: i32,
    is_closing: bool,
    close_started_at: Option<Instant>,
    close_from_x: i32,
    hover: DrawerHover,
    is_resizing: bool,
    resize_start_x: i32,
    resize_start_w: i32,
    is_scrolling: bool,
    scroll_anchor_y: i32,
    scroll_anchor_offset: f32,
    edge_hover_tab: Option<String>,
    edge_hover_since: Option<Instant>,
}

impl Drop for SidePanelDrawer {
    fn drop(&mut self) {
        if !self.runtime.is_null() {
            let rt = unsafe { &mut *self.runtime };
            rt.hide_todo_tooltip();
            rt.todo_drag_task_id = None;
            rt.todo_drag_active = false;
            rt.todo_drag_target_slot = None;
            rt.todo_hover_zone = None;
            if rt.has_active_inline_edit() {
                let _ = commit_all_inline_edits(&self.config_path, rt, self.dock_hwnd);
            }
        }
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
        let title_fmt = gfx.create_text_format("Segoe UI", 10.5 * dpi, false, false)?;
        let tab_fmt = gfx.create_text_format("Segoe UI", 9.5 * dpi, true, false)?;
        unsafe {
            let _ = title_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let _ = title_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = title_fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            let _ = tab_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = tab_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = tab_fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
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
            surface,
            brush,
            stroke,
            title_fmt,
            tab_fmt,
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
            is_closing: false,
            close_started_at: None,
            close_from_x: bounds.left,
            hover: DrawerHover::None,
            is_resizing: false,
            resize_start_x: 0,
            resize_start_w: w,
            is_scrolling: false,
            scroll_anchor_y: 0,
            scroll_anchor_offset: 0.0,
            edge_hover_tab: None,
            edge_hover_since: None,
        });
        let ptr = (&mut *win as *mut Self) as isize;
        win.apply_blur();
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr);
            let _ = SetTimer(Some(hwnd), TIMER_PANEL_WATCH_ID, 60, None);
            if animate_slide {
                let _ = SetTimer(Some(hwnd), TIMER_PANEL_SLIDE_ID, 16, None);
            }
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        win.render(log);
        Ok(win)
    }

    fn switch_to_tab(&mut self, tab_id: &str, log: &mut dyn FnMut(&str)) {
        if self.active_tab_id != tab_id && self.sp_cfg.tabs.iter().any(|t| t.id == tab_id) {
            self.active_tab_id = tab_id.to_string();
            self.scroll_y = 0.0;
            self.render(log);
        }
    }

    fn apply_blur(&self) {
        let w = (self.bounds.right - self.bounds.left).max(220);
        let h = (self.bounds.bottom - self.bounds.top).max(260);
        let spec = surface_style_spec(&self.sp_cfg.panel_style, true);
        let enable = spec.wants_blur && self.sp_cfg.panel_opacity > 0.02;
        let rad = (spec.radius * self.dpi).round() as i32;
        let clip = match self.side {
            PanelSide::Left => (-rad, 0, w, h, rad),
            PanelSide::Right => (0, 0, w + rad, h, rad),
        };
        set_native_blur_box(self.hwnd, enable, Some(clip));
    }

    fn pad_x(&self) -> f32 {
        (16.0 * self.dpi).max(10.0)
    }

    fn scroll_geometry(&self, max_scroll: f32) -> Option<(D2D_RECT_F, D2D_RECT_F)> {
        if max_scroll <= 1.0 {
            return None;
        }
        let d = self.dpi;
        let w = (self.bounds.right - self.bounds.left) as f32;
        let h = (self.bounds.bottom - self.bounds.top) as f32;
        let content_top = self.tabs_bottom() + 8.0 * d;
        let track_y1 = content_top;
        let track_y2 = (h - 12.0 * d).max(track_y1 + 40.0);
        let track_h = track_y2 - track_y1;
        let view_h = (h - content_top - 12.0 * d).max(100.0);
        let total_h = view_h + max_scroll;
        let thumb_h = (track_h * (view_h / total_h.max(1.0)))
            .max(32.0 * d)
            .min(track_h);
        let travel = (track_h - thumb_h).max(1.0);
        let thumb_y = track_y1 + travel * (self.scroll_y / max_scroll).clamp(0.0, 1.0);
        let pad_x = self.pad_x();
        let thumb_w = (4.0 * d).max(3.0);
        let sb_x = match self.side {
            PanelSide::Left => w - pad_x + 4.0 * d,
            PanelSide::Right => pad_x - 8.0 * d,
        };
        let hit_pad = 4.0 * d;
        let track_r = D2D_RECT_F {
            left: sb_x - hit_pad,
            top: track_y1,
            right: sb_x + thumb_w + hit_pad,
            bottom: track_y2,
        };
        let thumb_r = D2D_RECT_F {
            left: sb_x,
            top: thumb_y,
            right: sb_x + thumb_w,
            bottom: thumb_y + thumb_h,
        };
        Some((track_r, thumb_r))
    }

    fn hit_resize_edge(&self, x: f32, y: f32) -> bool {
        let w = (self.bounds.right - self.bounds.left) as f32;
        let h = (self.bounds.bottom - self.bounds.top) as f32;
        if y < 0.0 || y > h {
            return false;
        }
        let grab = self.pad_x().max(12.0 * self.dpi);
        match self.side {
            PanelSide::Left => x >= w - grab && x <= w,
            PanelSide::Right => x >= 0.0 && x <= grab,
        }
    }

    fn compute_hover(&self, x: f32, y: f32) -> DrawerHover {
        let (pin_r, gear_r, close_r) = self.header_buttons();
        if pt_in_f(x, y, close_r) {
            return DrawerHover::Close;
        }
        if pt_in_f(x, y, gear_r) {
            return DrawerHover::Gear;
        }
        if pt_in_f(x, y, pin_r) {
            return DrawerHover::Pin;
        }
        for (i, (_, _, _, trect)) in self.tab_rects().into_iter().enumerate() {
            if pt_in_f(x, y, trect) {
                return DrawerHover::Tab(i);
            }
        }
        let (_, max_scroll) = self.stacked_widget_rects();
        if let Some((track_r, _)) = self.scroll_geometry(max_scroll) {
            if pt_in_f(x, y, track_r) {
                return DrawerHover::Scroll;
            }
        }
        if self.hit_resize_edge(x, y) {
            return DrawerHover::Resize;
        }
        DrawerHover::None
    }

    fn sync_props(
        &mut self,
        gfx: &GfxContext,
        cfg: &Config,
        sp_cfg: SidePanelConfig,
        bounds: RECT,
        log: &mut dyn FnMut(&str),
    ) {
        self.cfg = cfg.clone();
        if !sp_cfg.tabs.iter().any(|t| t.id == self.active_tab_id) {
            self.active_tab_id = sp_cfg.active_tab.clone();
        }
        self.sp_cfg = sp_cfg;
        if self.is_resizing {
            self.render(log);
            return;
        }
        let bounds_changed = self.bounds != bounds;
        let size_changed = (self.bounds.right - self.bounds.left) != (bounds.right - bounds.left)
            || (self.bounds.bottom - self.bounds.top) != (bounds.bottom - bounds.top);
        self.bounds = bounds;
        if bounds_changed {
            let w = (bounds.right - bounds.left).max(220);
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
        let pad_x = self.pad_x();
        let y1 = self.header_h() + 2.0 * d;
        let y2 = y1 + (TAB_BAR_H - 3.0) * d;
        let gap = (4.0 * d).max(3.0);
        let avail = (w - pad_x * 2.0).max(80.0);
        let count = self.sp_cfg.tabs.len();
        let n = count as f32;
        let pill_w = ((avail - gap * (n - 1.0)) / n).max(32.0 * d);
        let mut x = pad_x;
        let mut out = Vec::new();
        for (i, tab) in self.sp_cfg.tabs.iter().enumerate() {
            let right = if i + 1 == count {
                w - pad_x
            } else {
                (x + pill_w).min(w - pad_x)
            };
            out.push((
                tab.id.clone(),
                tab.name.clone(),
                parse_hex_rgb(&tab.color),
                D2D_RECT_F {
                    left: x,
                    top: y1,
                    right,
                    bottom: y2,
                },
            ));
            x = right + gap;
        }
        out
    }

    fn header_buttons(&self) -> (D2D_RECT_F, D2D_RECT_F, D2D_RECT_F) {
        let d = self.dpi;
        let w = (self.bounds.right - self.bounds.left) as f32;
        let pad_x = self.pad_x();
        let btn = (28.0 * d).max(26.0);
        let top = (self.header_h() - btn) * 0.5;
        let gap = 6.0 * d;
        let close_r = D2D_RECT_F {
            left: w - pad_x - btn,
            top,
            right: w - pad_x,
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
        let pad_x = self.pad_x();
        let inner_w = (w - pad_x * 2.0).max(180.0);
        let gap = self.sp_cfg.widget_gap * d;
        let content_top = self.tabs_bottom() + 6.0 * d;
        let mut cur_y = content_top - self.scroll_y;
        let mut out = Vec::new();
        let mut total_h = 0.0f32;
        let rt_ref = unsafe { self.runtime.as_ref() };
        for wid in self.sp_cfg.active_widgets(&self.active_tab_id) {
            let (_, wh) = widget_natural_size_with_runtime(&self.cfg, wid, Some(inner_w), rt_ref);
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
        let pad_x = self.pad_x();
        let spec = surface_style_spec(&self.sp_cfg.panel_style, true);
        let rad = (spec.radius * d).max(12.0);
        // Flush contra el borde del monitor: esquinas rectas afuera, redondeadas hacia adentro
        let panel_rect = match self.side {
            PanelSide::Left => D2D_RECT_F {
                left: -rad,
                top: 0.0,
                right: w - 1.0,
                bottom: h,
            },
            PanelSide::Right => D2D_RECT_F {
                left: 1.0,
                top: 0.0,
                right: w + rad,
                bottom: h,
            },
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

        let accent_rgb = parse_hex_rgb(&self.sp_cfg.guide_color);
        let active_widgets = self.sp_cfg.active_widgets(&self.active_tab_id);
        let active_tab_name = self
            .sp_cfg
            .tabs
            .iter()
            .find(|t| t.id == self.active_tab_id)
            .map(|t| t.name.as_str())
            .unwrap_or("General");
        let base_title = if self.sp_cfg.tabs.len() > 1 {
            active_tab_name.to_string()
        } else {
            let cnt = active_widgets.len();
            if cnt == 1 {
                "1 widget".to_string()
            } else {
                format!("{cnt} widgets")
            }
        };
        let title = if self.is_resizing {
            format!("{base_title} · {} px", (w / d).round() as i32)
        } else {
            base_title
        };

        let (pin_r, gear_r, close_r) = self.header_buttons();
        set_rgba(&self.brush, 148, 163, 184, 235);
        let t_u16: Vec<u16> = title.encode_utf16().collect();
        unsafe {
            ctx.DrawText(
                &t_u16,
                &self.title_fmt,
                &D2D_RECT_F {
                    left: pad_x,
                    top: 2.0 * d,
                    right: pin_r.left - 8.0 * d,
                    bottom: self.header_h(),
                },
                &self.brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }

        // Botones de cabecera 100% vectoriales Direct2D
        for (kind, rect, hov, active) in [
            (
                0u8,
                pin_r,
                self.hover == DrawerHover::Pin,
                self.sp_cfg.pinned_open,
            ),
            (1u8, gear_r, self.hover == DrawerHover::Gear, false),
            (2u8, close_r, self.hover == DrawerHover::Close, false),
        ] {
            let (hr, hg, hb) = if kind == 2 {
                (248u8, 113u8, 113u8)
            } else {
                accent_rgb
            };
            if hov || active {
                set_rgba(&self.brush, hr, hg, hb, if hov { 58 } else { 38 });
                unsafe {
                    ctx.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect,
                            radiusX: 8.0 * d,
                            radiusY: 8.0 * d,
                        },
                        &self.brush,
                    );
                }
            }
            let icon_rgb = if hov || active {
                (hr, hg, hb, 255)
            } else {
                (226, 232, 240, 235)
            };
            draw_panel_header_icon(ctx, &self.brush, &self.stroke, kind, rect, icon_rgb, d);
        }

        // Barra de pestañas alineada al 100% del ancho útil (cuando hay 2+ tabs configurados)
        for (i, (tid, tname, (tr, tg, tb), trect)) in self.tab_rects().into_iter().enumerate() {
            let active = tid == self.active_tab_id;
            let hov = self.hover == DrawerHover::Tab(i);
            set_rgba(
                &self.brush,
                tr,
                tg,
                tb,
                if active {
                    102
                } else if hov {
                    55
                } else {
                    22
                },
            );
            unsafe {
                ctx.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: trect,
                        radiusX: 7.0 * d,
                        radiusY: 7.0 * d,
                    },
                    &self.brush,
                );
            }
            set_rgba(&self.brush, 241, 245, 249, if active { 255 } else { 225 });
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
        let (stacked, max_scroll) = self.stacked_widget_rects();
        unsafe {
            ctx.PushAxisAlignedClip(&clip_r, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            let gfx = &*self.gfx;
            let rt = &mut *self.runtime;
            for (wid, wrect) in &stacked {
                if wrect.bottom < clip_r.top || wrect.top > clip_r.bottom {
                    continue;
                }
                let pctx = PanelWidgetContext {
                    widget_style: self.sp_cfg.widget_style.clone(),
                    widget_color: self.sp_cfg.widget_color.clone(),
                    panel_style: self.sp_cfg.panel_style.clone(),
                    panel_color: self.sp_cfg.panel_color.clone(),
                    widget_opacity: self.sp_cfg.widget_opacity,
                };
                draw_widget_card(
                    ctx,
                    gfx,
                    &self.brush,
                    &self.stroke,
                    &self.cfg,
                    wid,
                    *wrect,
                    rt,
                    Some(&pctx),
                    log,
                );
            }
            ctx.PopAxisAlignedClip();
        }

        // Scrollbar vertical arrastrable cuando hay overflow
        if let Some((_, thumb_r)) = self.scroll_geometry(max_scroll) {
            let active_sb = self.is_scrolling || self.hover == DrawerHover::Scroll;
            if active_sb {
                set_rgba(&self.brush, accent_rgb.0, accent_rgb.1, accent_rgb.2, 225);
            } else {
                set_rgba(&self.brush, 148, 163, 184, 125);
            }
            let rr = (thumb_r.right - thumb_r.left) * 0.5;
            unsafe {
                ctx.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: thumb_r,
                        radiusX: rr,
                        radiusY: rr,
                    },
                    &self.brush,
                );
            }
        }

        // Guía cromática sutil en el borde exterior para cambiar de pestaña moviendo el mouse al borde.
        if !self.sp_cfg.pinned_open && self.sp_cfg.tabs.len() > 1 && self.sp_cfg.guide_enabled {
            let work = primary_work_area();
            let work_h = (work.bottom - work.top).max(400) as f32;
            let act_top = (work.top as f32 + (self.sp_cfg.act_start_pct / 100.0) * work_h)
                - (self.bounds.top as f32);
            let act_bot = (work.top as f32 + (self.sp_cfg.act_end_pct / 100.0) * work_h)
                - (self.bounds.top as f32);
            let act_h = (act_bot - act_top).max(40.0);
            let n = self.sp_cfg.tabs.len();
            let seg_h = act_h / (n as f32);
            let gw = (self.sp_cfg.guide_width_px as f32).clamp(2.0, 6.0);
            let gx = match self.side {
                PanelSide::Left => 0.0,
                PanelSide::Right => (w - gw).max(0.0),
            };
            for (i, tab) in self.sp_cfg.tabs.iter().enumerate() {
                let (tr, tg, tb) = parse_hex_rgb(&tab.color);
                let is_active = tab.id == self.active_tab_id;
                let is_hov = self.edge_hover_tab.as_deref() == Some(tab.id.as_str());
                let alpha = if is_hov {
                    245
                } else if is_active {
                    185
                } else {
                    115
                };
                let y1 = (act_top + (i as f32) * seg_h + 3.0).max(4.0);
                let y2 = (act_top + ((i + 1) as f32) * seg_h - 3.0)
                    .min(h - 4.0)
                    .max(y1 + 8.0);
                set_rgba(&self.brush, tr, tg, tb, alpha);
                unsafe {
                    ctx.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: gx,
                                top: y1,
                                right: gx + gw,
                                bottom: y2,
                            },
                            radiusX: gw * 0.5,
                            radiusY: gw * 0.5,
                        },
                        &self.brush,
                    );
                }
            }
        }

        // Píldora vertical de redimensionado en el borde interior (solo visible en hover/resize como Python)
        let active_rsz = self.is_resizing || self.hover == DrawerHover::Resize;
        if active_rsz {
            let grip_h = 54.0 * d;
            let grip_w = (4.0 * d).max(3.0);
            let grip_cx = match self.side {
                PanelSide::Left => w - (pad_x * 0.42).max(5.0 * d),
                PanelSide::Right => (pad_x * 0.42).max(5.0 * d),
            };
            let grip_cy = self.header_h() + (h - self.header_h()) * 0.5;
            let grip_r = D2D_RECT_F {
                left: grip_cx - grip_w * 0.5,
                top: grip_cy - grip_h * 0.5,
                right: grip_cx + grip_w * 0.5,
                bottom: grip_cy + grip_h * 0.5,
            };
            set_rgba(&self.brush, accent_rgb.0, accent_rgb.1, accent_rgb.2, 240);
            unsafe {
                ctx.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: grip_r,
                        radiusX: grip_w * 0.5,
                        radiusY: grip_w * 0.5,
                    },
                    &self.brush,
                );
            }
        }

        let _ = self.surface.end_draw_and_present();
    }

    fn start_closing(&mut self) {
        if self.is_closing {
            return;
        }
        if !self.runtime.is_null() {
            let rt = unsafe { &mut *self.runtime };
            rt.hide_todo_tooltip();
            rt.todo_drag_task_id = None;
            rt.todo_drag_active = false;
            rt.todo_drag_target_slot = None;
            if rt.has_active_inline_edit() {
                let _ = commit_all_inline_edits(&self.config_path, rt, self.dock_hwnd);
            }
        }
        if self.bounds.top >= 1400 {
            self.request_close();
            return;
        }
        self.is_closing = true;
        self.slide_started_at = None;
        self.close_started_at = Some(Instant::now());
        self.close_from_x = self.bounds.left;
        unsafe {
            let _ = SetTimer(Some(self.hwnd), TIMER_PANEL_SLIDE_ID, 16, None);
        }
    }

    fn cancel_closing(&mut self) {
        if !self.is_closing {
            return;
        }
        self.is_closing = false;
        self.close_started_at = None;
        let mut wr = RECT::default();
        let _ =
            unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindowRect(self.hwnd, &mut wr) };
        self.slide_from_x = wr.left;
        self.slide_started_at = Some(Instant::now());
        unsafe {
            let _ = SetTimer(Some(self.hwnd), TIMER_PANEL_SLIDE_ID, 16, None);
        }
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

fn draw_panel_header_icon(
    ctx: &ID2D1DeviceContext,
    brush: &ID2D1SolidColorBrush,
    stroke: &ID2D1StrokeStyle,
    kind: u8,
    rect: D2D_RECT_F,
    rgba: (u8, u8, u8, u8),
    dpi: f32,
) {
    let cx = (rect.left + rect.right) * 0.5;
    let cy = (rect.top + rect.bottom) * 0.5;
    let r = ((rect.right - rect.left).min(rect.bottom - rect.top) * 0.24).max(4.0 * dpi);
    let sw = (1.6 * dpi).max(1.2);
    set_rgba(brush, rgba.0, rgba.1, rgba.2, rgba.3);
    unsafe {
        match kind {
            0 => {
                // Chincheta vertical clásica (idéntica a side_panels.py)
                // Tapa superior
                ctx.DrawLine(
                    Vector2 {
                        x: cx - r * 0.62,
                        y: cy - r * 0.86,
                    },
                    Vector2 {
                        x: cx + r * 0.62,
                        y: cy - r * 0.86,
                    },
                    brush,
                    sw,
                    Some(stroke),
                );
                // Lados del cuerpo
                ctx.DrawLine(
                    Vector2 {
                        x: cx - r * 0.42,
                        y: cy - r * 0.86,
                    },
                    Vector2 {
                        x: cx - r * 0.46,
                        y: cy - r * 0.14,
                    },
                    brush,
                    sw,
                    Some(stroke),
                );
                ctx.DrawLine(
                    Vector2 {
                        x: cx + r * 0.42,
                        y: cy - r * 0.86,
                    },
                    Vector2 {
                        x: cx + r * 0.46,
                        y: cy - r * 0.14,
                    },
                    brush,
                    sw,
                    Some(stroke),
                );
                // Base del cuerpo (ensanchada)
                ctx.DrawLine(
                    Vector2 {
                        x: cx - r * 0.82,
                        y: cy + r * 0.16,
                    },
                    Vector2 {
                        x: cx + r * 0.82,
                        y: cy + r * 0.16,
                    },
                    brush,
                    sw,
                    Some(stroke),
                );
                ctx.DrawLine(
                    Vector2 {
                        x: cx - r * 0.46,
                        y: cy - r * 0.14,
                    },
                    Vector2 {
                        x: cx - r * 0.82,
                        y: cy + r * 0.16,
                    },
                    brush,
                    sw,
                    Some(stroke),
                );
                ctx.DrawLine(
                    Vector2 {
                        x: cx + r * 0.46,
                        y: cy - r * 0.14,
                    },
                    Vector2 {
                        x: cx + r * 0.82,
                        y: cy + r * 0.16,
                    },
                    brush,
                    sw,
                    Some(stroke),
                );
                // Aguja inferior
                ctx.DrawLine(
                    Vector2 {
                        x: cx,
                        y: cy + r * 0.16,
                    },
                    Vector2 {
                        x: cx,
                        y: cy + r * 0.96,
                    },
                    brush,
                    sw,
                    Some(stroke),
                );
            }
            1 => {
                // Engranaje vectorial (anillo + 6 dientes)
                ctx.DrawEllipse(
                    &D2D1_ELLIPSE {
                        point: Vector2 { x: cx, y: cy },
                        radiusX: r * 0.55,
                        radiusY: r * 0.55,
                    },
                    brush,
                    sw,
                    None,
                );
                for i in 0..6 {
                    let ang = ((i as f32) * 60.0).to_radians();
                    ctx.DrawLine(
                        Vector2 {
                            x: cx + r * 0.62 * ang.cos(),
                            y: cy + r * 0.62 * ang.sin(),
                        },
                        Vector2 {
                            x: cx + r * 0.98 * ang.cos(),
                            y: cy + r * 0.98 * ang.sin(),
                        },
                        brush,
                        sw,
                        Some(stroke),
                    );
                }
            }
            _ => {
                // Cerrar × vectorial
                ctx.DrawLine(
                    Vector2 {
                        x: cx - r * 0.72,
                        y: cy - r * 0.72,
                    },
                    Vector2 {
                        x: cx + r * 0.72,
                        y: cy + r * 0.72,
                    },
                    brush,
                    sw,
                    Some(stroke),
                );
                ctx.DrawLine(
                    Vector2 {
                        x: cx + r * 0.72,
                        y: cy - r * 0.72,
                    },
                    Vector2 {
                        x: cx - r * 0.72,
                        y: cy + r * 0.72,
                    },
                    brush,
                    sw,
                    Some(stroke),
                );
            }
        }
    }
}

fn pt_in_f(x: f32, y: f32, r: D2D_RECT_F) -> bool {
    x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
}

fn pt_in_rect_margin(pt: POINT, r: RECT, m: i32) -> bool {
    pt.x >= r.left - m && pt.x <= r.right + m && pt.y >= r.top - m && pt.y <= r.bottom + m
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
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let h = (st.bounds.bottom - st.bounds.top).max(1) as f32;
            let n = st.cfg.tabs.len().max(1);
            st.hover_tab_idx = ((y / h) * (n as f32)).floor().clamp(0.0, (n - 1) as f32) as usize;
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
                    let _ = unsafe {
                        PostMessageW(
                            Some(st.dock_hwnd),
                            msg_id,
                            WPARAM(st.hover_tab_idx + 1),
                            LPARAM(0),
                        )
                    };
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
                if st.is_closing {
                    if let Some(t0) = st.close_started_at {
                        let frac = (t0.elapsed().as_secs_f32() / 0.115).clamp(0.0, 1.0);
                        let ease = frac * frac;
                        let w = (st.bounds.right - st.bounds.left).max(220);
                        let target_x = match st.side {
                            PanelSide::Left => st.bounds.left - w - 12,
                            PanelSide::Right => st.bounds.right + 12,
                        };
                        let cur_x = st.close_from_x
                            + (((target_x - st.close_from_x) as f32) * ease).round() as i32;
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
                            st.close_started_at = None;
                            unsafe {
                                let _ = KillTimer(Some(hwnd), TIMER_PANEL_SLIDE_ID);
                            }
                            st.request_close();
                        }
                    }
                    return windows::Win32::Foundation::LRESULT(0);
                }
                if let Some(t0) = st.slide_started_at {
                    let frac = (t0.elapsed().as_secs_f32() / 0.14).clamp(0.0, 1.0);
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
                let rt = unsafe { &mut *st.runtime };
                let lmb_down = (unsafe { GetAsyncKeyState(0x01) } as u16 & 0x8000) != 0;

                // Autoliberar estados de arrastre/scroll/resize si LMB ya no está presionado
                if !lmb_down {
                    if st.is_scrolling {
                        st.is_scrolling = false;
                        unsafe {
                            let _ = ReleaseCapture();
                        }
                        need_repaint = true;
                    }
                    if st.is_resizing {
                        st.is_resizing = false;
                        unsafe {
                            let _ = ReleaseCapture();
                        }
                        let final_w = (st.bounds.right - st.bounds.left).max(220) as f32;
                        let logical_w = (final_w / st.dpi).round().clamp(220.0, 640.0) as i32;
                        st.sp_cfg.panel_width = logical_w;
                        let sk = st.side.key();
                        if Config::mutate_file(&st.config_path, |root| {
                            root["side_panels"][sk]["panel_width"] = json!(logical_w);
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
                        need_repaint = true;
                    }
                    if rt.todo_drag_task_id.is_some() {
                        rt.todo_drag_task_id = None;
                        rt.todo_drag_active = false;
                        rt.todo_drag_target_slot = None;
                        unsafe {
                            let _ = ReleaseCapture();
                        }
                        need_repaint = true;
                    }
                }

                let menu_open = is_menu_active();
                if rt.has_active_inline_edit() && !menu_open {
                    let fg = unsafe { GetForegroundWindow() };
                    if !fg.0.is_null() && fg != hwnd {
                        rt.hide_todo_tooltip();
                        if !commit_all_inline_edits(&st.config_path, rt, st.dock_hwnd) {
                            need_repaint = true;
                        }
                    }
                }

                let active_widgets = st.sp_cfg.active_widgets(&st.active_tab_id);
                if active_widgets.iter().any(|w| w == "todo_list") {
                    unsafe { sync_todo_tooltip(&*st.gfx, &st.cfg, rt) };
                }

                if active_widgets.iter().any(|w| w == "stopwatch")
                    && (rt.sw_running || rt.alerts.has_active_schedules())
                {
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

                let is_busy = st.is_resizing
                    || st.is_scrolling
                    || menu_open
                    || rt.sw_confirming_alarm
                    || rt.has_active_inline_edit()
                    || rt.todo_drag_active;
                if !st.sp_cfg.pinned_open {
                    let mut pt = POINT::default();
                    let _ = unsafe { GetCursorPos(&mut pt) };
                    let in_drawer = pt_in_rect_margin(pt, st.bounds, 4);

                    // Cambio rápido de pestaña al pasar el mouse por la zona cromática del borde lateral
                    // incluso cuando el panel está abierto/despegado (paridad con side_panels.py:579-591).
                    let mut edge_cand: Option<String> = None;
                    if st.sp_cfg.tabs.len() > 1 && !is_busy {
                        let work = primary_work_area();
                        let work_h = (work.bottom - work.top).max(400) as f32;
                        let act_top =
                            work.top + ((st.sp_cfg.act_start_pct / 100.0) * work_h).round() as i32;
                        let act_bot =
                            work.top + ((st.sp_cfg.act_end_pct / 100.0) * work_h).round() as i32;
                        let strip =
                            ((st.sp_cfg.act_thickness_px.max(10) as f32) * st.dpi).round() as i32;
                        let on_x = match st.side {
                            PanelSide::Left => pt.x >= work.left && pt.x <= work.left + strip,
                            PanelSide::Right => pt.x >= work.right - strip && pt.x <= work.right,
                        };
                        if on_x && pt.y >= act_top && pt.y <= act_bot && !lmb_down {
                            let n = st.sp_cfg.tabs.len();
                            let rel = (pt.y - act_top) as f32 / ((act_bot - act_top).max(1) as f32);
                            let idx =
                                (rel * (n as f32)).floor().clamp(0.0, (n - 1) as f32) as usize;
                            if let Some(tab) = st.sp_cfg.tabs.get(idx) {
                                edge_cand = Some(tab.id.clone());
                            }
                        }
                    }
                    if edge_cand != st.edge_hover_tab {
                        st.edge_hover_tab = edge_cand.clone();
                        st.edge_hover_since = edge_cand.as_ref().map(|_| Instant::now());
                        need_repaint = true;
                    }
                    let mut switched_tab = false;
                    if let Some(ref target_id) = edge_cand {
                        st.outside_since = None;
                        if st.is_closing && !menu_open {
                            st.cancel_closing();
                        }
                        if target_id != &st.active_tab_id {
                            let delay =
                                Duration::from_millis(u64::from(st.sp_cfg.open_delay_ms.min(600)));
                            if st.edge_hover_since.is_some_and(|t| t.elapsed() >= delay) {
                                let next_id = target_id.clone();
                                st.edge_hover_since = None;
                                st.switch_to_tab(&next_id, &mut noop);
                                switched_tab = true;
                            }
                        }
                    }
                    if need_repaint && !switched_tab {
                        st.render(&mut noop);
                    }

                    if in_drawer || edge_cand.is_some() {
                        st.outside_since = None;
                        if st.is_closing && !menu_open {
                            st.cancel_closing();
                        }
                    } else if !st.is_closing && !is_busy {
                        if lmb_down && st.slide_started_at.is_none() {
                            st.start_closing();
                        } else {
                            let since = st.outside_since.get_or_insert_with(Instant::now);
                            if since.elapsed() >= Duration::from_millis(180) {
                                st.start_closing();
                            }
                        }
                    } else if is_busy {
                        st.outside_since = None;
                    }
                } else {
                    st.outside_since = None;
                    st.edge_hover_tab = None;
                    st.edge_hover_since = None;
                }
            }
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_SETCURSOR => {
            let rt = unsafe { &*st.runtime };
            let cid = if st.is_resizing || st.hover == DrawerHover::Resize {
                IDC_SIZEWE
            } else if st.is_scrolling || st.hover != DrawerHover::None {
                IDC_HAND
            } else if rt.todo_drag_active {
                IDC_SIZENS
            } else if rt.todo_hover_zone.is_some() || rt.minidock_hover_idx.is_some() {
                IDC_HAND
            } else {
                IDC_ARROW
            };
            if let Ok(cur) = unsafe { LoadCursorW(None, cid) } {
                unsafe {
                    SetCursor(Some(cur));
                }
                return windows::Win32::Foundation::LRESULT(1);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_MOUSEMOVE => {
            if st.is_resizing {
                let mut pt = POINT::default();
                let _ = unsafe { GetCursorPos(&mut pt) };
                let dx = pt.x - st.resize_start_x;
                let work = primary_work_area();
                let (min_w, max_w) = panel_width_bounds(work, st.dpi);
                let delta = match st.side {
                    PanelSide::Left => dx,
                    PanelSide::Right => -dx,
                };
                let cand_w = (st.resize_start_w + delta).clamp(min_w, max_w);
                let cur_w = st.bounds.right - st.bounds.left;
                if cand_w != cur_w {
                    let h = (st.bounds.bottom - st.bounds.top).max(260);
                    let new_left = match st.side {
                        PanelSide::Left => work.left,
                        PanelSide::Right => work.right - cand_w,
                    };
                    st.bounds.left = new_left;
                    st.bounds.right = new_left + cand_w;
                    unsafe {
                        let _ = SetWindowPos(
                            hwnd,
                            None,
                            new_left,
                            st.bounds.top,
                            cand_w,
                            h,
                            SWP_NOACTIVATE,
                        );
                        let gfx = &*st.gfx;
                        let _ = gfx.resize_surface(&st.surface, cand_w as u32, h as u32);
                    }
                    st.apply_blur();
                    st.render(&mut noop);
                }
                return windows::Win32::Foundation::LRESULT(0);
            }
            if st.is_scrolling {
                let mut pt = POINT::default();
                let _ = unsafe { GetCursorPos(&mut pt) };
                let (_, max_scroll) = st.stacked_widget_rects();
                if let Some((track_r, thumb_r)) = st.scroll_geometry(max_scroll) {
                    let travel =
                        ((track_r.bottom - track_r.top) - (thumb_r.bottom - thumb_r.top)).max(1.0);
                    let dy = (pt.y - st.scroll_anchor_y) as f32;
                    let next =
                        (st.scroll_anchor_offset + dy * max_scroll / travel).clamp(0.0, max_scroll);
                    if (next - st.scroll_y).abs() > 0.5 {
                        st.scroll_y = next;
                        st.render(&mut noop);
                    }
                }
                return windows::Win32::Foundation::LRESULT(0);
            }
            let mut tme = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            let _ = unsafe { TrackMouseEvent(&mut tme) };
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let hov = st.compute_hover(x, y);
            let mut dirty = false;
            if hov != st.hover {
                st.hover = hov;
                dirty = true;
            }
            let rt = unsafe { &mut *st.runtime };
            let (stacked, _) = st.stacked_widget_rects();
            let todo_rect = stacked
                .iter()
                .find(|(wid, _)| wid == "todo_list")
                .map(|(_, r)| *r);
            if let Some(tr) = todo_rect {
                if rt.todo_drag_task_id.is_some() || pt_in_f(x, y, tr) {
                    let mut cur = POINT::default();
                    let _ = unsafe { GetCursorPos(&mut cur) };
                    let mv = handle_widget_mousemove(
                        &st.cfg,
                        "todo_list",
                        tr,
                        x,
                        y,
                        cur,
                        (
                            st.bounds.left,
                            st.bounds.top,
                            st.bounds.right,
                            st.bounds.bottom,
                        ),
                        rt,
                    );
                    if mv == WidgetMoveOutcome::Repaint {
                        dirty = true;
                    }
                } else {
                    if rt.todo_hover_zone.take().is_some() {
                        dirty = true;
                    }
                    rt.hide_todo_tooltip();
                }
            }
            let minidock_rect = stacked
                .iter()
                .find(|(wid, _)| wid == "desktop_minidock")
                .map(|(_, r)| *r);
            if let Some(mr) = minidock_rect {
                if pt_in_f(x, y, mr) {
                    let mut cur = POINT::default();
                    let _ = unsafe { GetCursorPos(&mut cur) };
                    let mv = handle_widget_mousemove(
                        &st.cfg,
                        "desktop_minidock",
                        mr,
                        x,
                        y,
                        cur,
                        (
                            st.bounds.left,
                            st.bounds.top,
                            st.bounds.right,
                            st.bounds.bottom,
                        ),
                        rt,
                    );
                    if mv == WidgetMoveOutcome::Repaint {
                        dirty = true;
                    }
                } else if rt.minidock_hover_idx.take().is_some() {
                    dirty = true;
                }
            }
            if dirty {
                st.render(&mut noop);
            }
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_MOUSELEAVE => {
            let mut dirty = false;
            if !st.is_resizing && !st.is_scrolling && st.hover != DrawerHover::None {
                st.hover = DrawerHover::None;
                dirty = true;
            }
            let rt = unsafe { &mut *st.runtime };
            if rt.todo_hover_zone.take().is_some() {
                dirty = true;
            }
            if rt.minidock_hover_idx.take().is_some() {
                dirty = true;
            }
            rt.hide_todo_tooltip();
            if dirty {
                st.render(&mut noop);
            }
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_LBUTTONUP | WM_CAPTURECHANGED => {
            let rt = unsafe { &mut *st.runtime };
            if rt.todo_drag_task_id.is_some() {
                unsafe {
                    let _ = ReleaseCapture();
                }
                if msg == WM_LBUTTONUP {
                    let (stacked, _) = st.stacked_widget_rects();
                    if let Some((_, tr)) = stacked.iter().find(|(wid, _)| wid == "todo_list") {
                        let outcome = handle_widget_lbuttonup(
                            &st.cfg,
                            &st.config_path,
                            "todo_list",
                            *tr,
                            rt,
                            st.dock_hwnd,
                        );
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
                    } else {
                        rt.todo_drag_task_id = None;
                        rt.todo_drag_active = false;
                        rt.todo_drag_target_slot = None;
                        st.render(&mut noop);
                    }
                } else {
                    rt.todo_drag_task_id = None;
                    rt.todo_drag_active = false;
                    rt.todo_drag_target_slot = None;
                    st.render(&mut noop);
                }
            }
            if st.is_scrolling {
                st.is_scrolling = false;
                unsafe {
                    let _ = ReleaseCapture();
                }
                st.render(&mut noop);
            }
            if st.is_resizing {
                st.is_resizing = false;
                unsafe {
                    let _ = ReleaseCapture();
                }
                let final_w = (st.bounds.right - st.bounds.left).max(220) as f32;
                let logical_w = (final_w / st.dpi).round().clamp(220.0, 640.0) as i32;
                st.sp_cfg.panel_width = logical_w;
                let sk = st.side.key();
                if Config::mutate_file(&st.config_path, |root| {
                    root["side_panels"][sk]["panel_width"] = json!(logical_w);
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
                st.render(&mut noop);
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
            let over_sw = stacked
                .iter()
                .any(|(wid, r)| wid == "stopwatch" && pt_in_f(lx, ly, *r));
            let lines = i32::from(delta) / 120;
            if over_sw
                && lines != 0
                && unsafe { handle_widget_wheel(&st.cfg, "stopwatch", lines, &mut *st.runtime) }
            {
                st.render(&mut noop);
                return windows::Win32::Foundation::LRESULT(0);
            }
            if over_todo
                && max_scroll < 2.0
                && lines != 0
                && unsafe { handle_todo_wheel(&st.cfg, lines, &mut *st.runtime) }
            {
                st.render(&mut noop);
                return windows::Win32::Foundation::LRESULT(0);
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
                if st.sp_cfg.pinned_open {
                    st.sp_cfg.pinned_open = false;
                    let sk = st.side.key();
                    if Config::mutate_file(&st.config_path, |root| {
                        root["side_panels"][sk]["pinned_open"] = json!(false);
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
                }
                st.start_closing();
                return windows::Win32::Foundation::LRESULT(0);
            }
            if pt_in_f(x, y, gear_r) {
                let rt = unsafe { &mut *st.runtime };
                if rt.has_active_inline_edit() {
                    let _ = commit_all_inline_edits(&st.config_path, rt, st.dock_hwnd);
                }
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
                st.sp_cfg.pinned_open = next_pin;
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
                st.render(&mut noop);
                return windows::Win32::Foundation::LRESULT(0);
            }

            // Click en pestañas del panel lateral
            for (tid, _, _, trect) in st.tab_rects() {
                if pt_in_f(x, y, trect) {
                    let rt = unsafe { &mut *st.runtime };
                    if rt.has_active_inline_edit() {
                        let _ = commit_all_inline_edits(&st.config_path, rt, st.dock_hwnd);
                    }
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

            // Click en barra de scroll arrastrable
            let (_, max_scroll) = st.stacked_widget_rects();
            if let Some((track_r, thumb_r)) = st.scroll_geometry(max_scroll) {
                if pt_in_f(x, y, track_r) {
                    if y < thumb_r.top || y > thumb_r.bottom {
                        let travel = ((track_r.bottom - track_r.top)
                            - (thumb_r.bottom - thumb_r.top))
                            .max(1.0);
                        let frac = ((y - track_r.top - (thumb_r.bottom - thumb_r.top) * 0.5)
                            / travel)
                            .clamp(0.0, 1.0);
                        st.scroll_y = frac * max_scroll;
                    }
                    let mut pt = POINT::default();
                    let _ = unsafe { GetCursorPos(&mut pt) };
                    st.is_scrolling = true;
                    st.scroll_anchor_y = pt.y;
                    st.scroll_anchor_offset = st.scroll_y;
                    unsafe {
                        SetCapture(hwnd);
                    }
                    st.render(&mut noop);
                    return windows::Win32::Foundation::LRESULT(0);
                }
            }

            // Click en borde interior de redimensionado del panel lateral
            if st.hit_resize_edge(x, y) {
                if st.slide_started_at.is_some() {
                    st.slide_started_at = None;
                    unsafe {
                        let _ = KillTimer(Some(hwnd), TIMER_PANEL_SLIDE_ID);
                    }
                }
                let mut pt = POINT::default();
                let _ = unsafe { GetCursorPos(&mut pt) };
                st.is_resizing = true;
                st.hover = DrawerHover::Resize;
                st.resize_start_x = pt.x;
                st.resize_start_w = (st.bounds.right - st.bounds.left).max(220);
                unsafe {
                    SetCapture(hwnd);
                }
                st.render(&mut noop);
                return windows::Win32::Foundation::LRESULT(0);
            }

            let (stacked, _) = st.stacked_widget_rects();
            let mut cur_pt = POINT::default();
            let _ = unsafe { GetCursorPos(&mut cur_pt) };
            let mut hit_widget = false;
            for (wid, wrect) in stacked {
                if pt_in_f(x, y, wrect) {
                    hit_widget = true;
                    let rt = unsafe { &mut *st.runtime };
                    let outcome = handle_widget_click(
                        unsafe { &*st.gfx },
                        hwnd,
                        &st.cfg,
                        &st.config_path,
                        &wid,
                        wrect,
                        x,
                        y,
                        cur_pt,
                        rt,
                        st.dock_hwnd,
                        Some(st.side.key()),
                        &mut noop,
                    );
                    if wid == "todo_list" && rt.todo_drag_task_id.is_some() {
                        unsafe {
                            SetCapture(hwnd);
                        }
                    }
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
            if !hit_widget {
                let rt = unsafe { &mut *st.runtime };
                if rt.has_active_inline_edit()
                    && !commit_all_inline_edits(&st.config_path, rt, st.dock_hwnd)
                {
                    st.render(&mut noop);
                }
            }
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_RBUTTONUP => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let mut pt = POINT::default();
            let _ = unsafe { GetCursorPos(&mut pt) };
            let (stacked, _) = st.stacked_widget_rects();
            for (wid, wrect) in stacked {
                if pt_in_f(x, y, wrect) {
                    if let Some(outcome) = unsafe {
                        handle_widget_right_click(
                            &*st.gfx,
                            hwnd,
                            &st.cfg,
                            &st.config_path,
                            &wid,
                            wrect,
                            x,
                            y,
                            pt,
                            &mut *st.runtime,
                            st.dock_hwnd,
                            Some(st.side.key()),
                            &mut noop,
                        )
                    } {
                        if outcome == WidgetClickOutcome::FocusTyping {
                            unsafe {
                                let _ = SetForegroundWindow(hwnd);
                                let _ = SetFocus(Some(hwnd));
                            }
                            st.render(&mut noop);
                        } else if outcome == WidgetClickOutcome::Repaint {
                            st.render(&mut noop);
                        }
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
        WM_ACTIVATE => {
            let state = (wparam.0 & 0xFFFF) as u32;
            if state == 0 && !is_menu_active() {
                let rt = unsafe { &mut *st.runtime };
                rt.hide_todo_tooltip();
                if rt.has_active_inline_edit()
                    && !commit_all_inline_edits(&st.config_path, rt, st.dock_hwnd)
                {
                    st.render(&mut noop);
                }
            }
            windows::Win32::Foundation::LRESULT(0)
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
