use crate::desktop_widgets::SharedWidgetRuntime;
use crate::effects::set_rgba;
use crate::gfx::{parse_hex_rgb, GfxContext, WindowSurface};
use crate::icon_extract;
use crate::icons::load_png_bitmap;
use crate::launch::shell_exec;
use crate::settings_server::WM_APP_RELOAD_CONFIG;
use alioth_core::config::Config;
use alioth_core::paths::data_dir;
use serde_json::json;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap1, ID2D1SolidColorBrush, ID2D1StrokeStyle, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_INTERPOLATION_MODE_MULTI_SAMPLE_LINEAR, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, ValidateRect, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::Graphics::Imaging::{CLSID_WICImagingFactory, IWICImagingFactory};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos, GetWindowLongPtrW, LoadCursorW,
    PostMessageW, RegisterClassExW, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, HICON, HWND_BOTTOM, IDC_ARROW,
    SWP_NOACTIVATE, SWP_NOSIZE, SW_SHOW, SW_SHOWNOACTIVATE, WM_ACTIVATE, WM_APP, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

pub const WM_APP_DESKTOP_GROUP_OPEN_POPUP: u32 = WM_APP + 44;
pub const WM_APP_DESKTOP_GROUP_CLOSE_POPUP: u32 = WM_APP + 45;

const GROUP_CLASS: PCWSTR = w!("AliothDesktopGroupWnd");
const GROUP_POPUP_CLASS: PCWSTR = w!("AliothDesktopGroupPopupWnd");

#[derive(Clone, Debug)]
pub struct GroupEntryItem {
    pub name: String,
    pub target: String,
    pub args: String,
    pub icon_path: String,
}

#[derive(Clone, Debug)]
pub struct DesktopGroupSpec {
    pub id: String,
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub items: Vec<GroupEntryItem>,
    pub bg_rgb: (u8, u8, u8),
    pub bg_alpha: u8,
    pub outline_enabled: bool,
    pub outline_rgb: (u8, u8, u8),
    pub outline_width: f32,
    pub card_size: i32,
    pub label_font_size: f32,
}

pub struct DesktopGroupsController {
    specs: Vec<DesktopGroupSpec>,
    cards: HashMap<String, Box<DesktopGroupCard>>,
    popup: Option<Box<DesktopGroupPopup>>,
}

impl Default for DesktopGroupsController {
    fn default() -> Self {
        Self::new()
    }
}

impl DesktopGroupsController {
    pub fn new() -> Self {
        Self {
            specs: Vec::new(),
            cards: HashMap::new(),
            popup: None,
        }
    }

    pub fn dismiss_all(&mut self) {
        self.popup = None;
        self.cards.clear();
        self.specs.clear();
    }

    pub fn close_popup(&mut self) {
        self.popup = None;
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
        let root = cfg.raw_data();
        let dg = root.get("widgets").and_then(|w| w.get("desktop_groups"));
        let enabled = dg
            .and_then(|o| o.get("enabled"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if !enabled {
            self.dismiss_all();
            return;
        }

        let icon_sz = dg
            .and_then(|o| o.get("desktop_icon_size"))
            .and_then(|v| v.as_i64())
            .unwrap_or(48)
            .clamp(32, 96) as i32;
        let bg_hex = dg
            .and_then(|o| o.get("group_background_color"))
            .and_then(|v| v.as_str())
            .unwrap_or("#263953");
        let bg_op = dg
            .and_then(|o| o.get("group_background_opacity"))
            .and_then(|v| v.as_f64())
            .unwrap_or(0.92)
            .clamp(0.15, 1.0) as f32;
        let out_en = dg
            .and_then(|o| o.get("group_outline_enabled"))
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        let out_hex = dg
            .and_then(|o| o.get("group_outline_color"))
            .and_then(|v| v.as_str())
            .unwrap_or("#7dd3fc");
        let out_w = dg
            .and_then(|o| o.get("group_outline_width"))
            .and_then(|v| v.as_f64())
            .unwrap_or(1.2)
            .clamp(0.5, 4.0) as f32;
        let label_sz = dg
            .and_then(|o| o.get("label_font_size"))
            .and_then(|v| v.as_f64())
            .unwrap_or(11.0)
            .clamp(8.0, 18.0) as f32;

        let bg_rgb = parse_hex_rgb(bg_hex);
        let out_rgb = parse_hex_rgb(out_hex);
        let bg_alpha = (bg_op * 235.0).round() as u8;
        let card_size = (icon_sz + 46).clamp(84, 152);

        let positions = dg
            .and_then(|o| o.get("positions"))
            .and_then(|v| v.as_object());
        let groups = dg
            .and_then(|o| o.get("groups"))
            .and_then(|v| v.as_array())
            .map(Vec::as_slice)
            .unwrap_or(&[]);

        let mut next_specs = Vec::new();
        let mut active_ids = Vec::new();
        for (idx, g) in groups.iter().enumerate() {
            let gid = g
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let gid = if gid.is_empty() {
                format!("group_{idx}")
            } else {
                gid
            };
            let gname = g
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("Grupo")
                .to_string();
            let pos_obj = positions
                .and_then(|m| m.get(&gid))
                .and_then(|v| v.as_object());
            let raw_x = pos_obj
                .and_then(|p| p.get("x"))
                .and_then(|v| v.as_i64())
                .unwrap_or(120 + (idx as i64) * 124) as i32;
            let raw_y = pos_obj
                .and_then(|p| p.get("y"))
                .and_then(|v| v.as_i64())
                .unwrap_or(140) as i32;
            let y = raw_y + if y_offset >= 1500 { y_offset } else { 0 };

            let items_arr = g
                .get("items")
                .or_else(|| g.get("children"))
                .and_then(|v| v.as_array())
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let items: Vec<GroupEntryItem> = items_arr
                .iter()
                .map(|it| GroupEntryItem {
                    name: it
                        .get("name")
                        .and_then(|v| v.as_str())
                        .unwrap_or("Elemento")
                        .to_string(),
                    target: it
                        .get("target")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                    args: it
                        .get("args")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                    icon_path: it
                        .get("icon_path")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                })
                .collect();

            active_ids.push(gid.clone());
            next_specs.push(DesktopGroupSpec {
                id: gid,
                name: gname,
                x: raw_x,
                y,
                items,
                bg_rgb,
                bg_alpha,
                outline_enabled: out_en,
                outline_rgb: out_rgb,
                outline_width: out_w,
                card_size,
                label_font_size: label_sz,
            });
        }

        self.cards.retain(|k, _| active_ids.contains(k));
        self.specs = next_specs;

        for (idx, spec) in self.specs.iter().enumerate() {
            if let Some(card) = self.cards.get_mut(&spec.id) {
                card.sync_spec(gfx, idx, spec.clone(), log);
            } else {
                match DesktopGroupCard::create(
                    gfx,
                    dock_hwnd,
                    config_path.to_path_buf(),
                    idx,
                    spec.clone(),
                    runtime as *mut SharedWidgetRuntime,
                    y_offset,
                    log,
                ) {
                    Ok(c) => {
                        self.cards.insert(spec.id.clone(), c);
                    }
                    Err(e) => {
                        log(&format!(
                            "[DESKGROUP] Error creando tarjeta '{}': {e}",
                            spec.name
                        ));
                    }
                }
            }
        }
    }

    pub fn open_popup_by_index(
        &mut self,
        idx: usize,
        gfx: &GfxContext,
        dock_hwnd: HWND,
        runtime: &mut SharedWidgetRuntime,
        y_offset: i32,
        log: &mut dyn FnMut(&str),
    ) {
        let Some(spec) = self.specs.get(idx).cloned() else {
            return;
        };
        if let Some(p) = self.popup.as_ref() {
            if p.spec.id == spec.id {
                self.popup = None;
                return;
            }
        }
        self.popup = None;
        match DesktopGroupPopup::create(
            gfx,
            dock_hwnd,
            spec,
            runtime as *mut SharedWidgetRuntime,
            y_offset,
            log,
        ) {
            Ok(p) => self.popup = Some(p),
            Err(e) => log(&format!("[DESKGROUP] Error creando popup: {e}")),
        }
    }
}

fn load_item_bmp(
    gfx: &GfxContext,
    it: &GroupEntryItem,
    runtime: *mut SharedWidgetRuntime,
    log: &mut dyn FnMut(&str),
) -> Option<ID2D1Bitmap1> {
    let rt = unsafe { &mut *runtime };
    let key = format!(
        "{}|{}|{}",
        it.icon_path.trim().to_ascii_lowercase(),
        it.target.trim().to_ascii_lowercase(),
        it.args.trim()
    );
    if let Some(b) = rt.icon_bitmaps.get(&key) {
        return Some(b.clone());
    }
    let wic: IWICImagingFactory =
        unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }.ok()?;
    if !it.icon_path.trim().is_empty() {
        let (bmp, _) = load_png_bitmap(&wic, &gfx.d2d_ctx, &it.icon_path, 64, log);
        if let Some(b) = bmp {
            rt.icon_bitmaps.insert(key, b.clone());
            return Some(b);
        }
    }
    if !it.target.trim().is_empty() {
        let cache = data_dir().join("cache").join("icons");
        if let Some(png) = icon_extract::extract_icon_to_png(&it.target, &it.args, &cache, 64) {
            let s = png.to_string_lossy().to_string();
            let (bmp, _) = load_png_bitmap(&wic, &gfx.d2d_ctx, &s, 64, log);
            if let Some(b) = bmp {
                rt.icon_bitmaps.insert(key, b.clone());
                return Some(b);
            }
        }
    }
    None
}

struct DesktopGroupCard {
    hwnd: HWND,
    dock_hwnd: HWND,
    gfx: *const GfxContext,
    config_path: PathBuf,
    idx: usize,
    spec: DesktopGroupSpec,
    runtime: *mut SharedWidgetRuntime,
    surface: WindowSurface,
    brush: ID2D1SolidColorBrush,
    stroke: ID2D1StrokeStyle,
    y_offset: i32,
    w: i32,
    h: i32,
    x: i32,
    y: i32,
    dragging: bool,
    moved: bool,
    drag_start_cursor: POINT,
    drag_start_win: (i32, i32),
}

impl Drop for DesktopGroupCard {
    fn drop(&mut self) {
        if !self.hwnd.0.is_null() {
            unsafe {
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

impl DesktopGroupCard {
    #[allow(clippy::too_many_arguments)]
    fn create(
        gfx: &GfxContext,
        dock_hwnd: HWND,
        config_path: PathBuf,
        idx: usize,
        spec: DesktopGroupSpec,
        runtime: *mut SharedWidgetRuntime,
        y_offset: i32,
        log: &mut dyn FnMut(&str),
    ) -> Result<Box<Self>, String> {
        ensure_group_class()?;
        let hinst =
            unsafe { GetModuleHandleW(None) }.map_err(|e| format!("GetModuleHandleW: {e}"))?;
        let w = spec.card_size;
        let h = spec.card_size + 26;
        let x = spec.x;
        let y = spec.y;
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP,
                GROUP_CLASS,
                w!("Alioth Desktop Group"),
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
        .map_err(|e| format!("CreateWindowExW(deskgroup): {e}"))?;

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
        .map_err(|e| format!("CreateSolidColorBrush(deskgroup): {e}"))?;
        let stroke = gfx.create_round_stroke_style()?;

        let mut card = Box::new(Self {
            hwnd,
            dock_hwnd,
            gfx: gfx as *const GfxContext,
            config_path,
            idx,
            spec,
            runtime,
            surface,
            brush,
            stroke,
            y_offset,
            w,
            h,
            x,
            y,
            dragging: false,
            moved: false,
            drag_start_cursor: POINT::default(),
            drag_start_win: (x, y),
        });
        let ptr = (&mut *card as *mut Self) as isize;
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr);
            let _ = SetWindowPos(hwnd, Some(HWND_BOTTOM), x, y, w, h, SWP_NOACTIVATE);
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        card.render(log);
        Ok(card)
    }

    fn sync_spec(
        &mut self,
        gfx: &GfxContext,
        idx: usize,
        spec: DesktopGroupSpec,
        log: &mut dyn FnMut(&str),
    ) {
        self.idx = idx;
        let nw = spec.card_size;
        let nh = spec.card_size + 26;
        let nx = spec.x;
        let ny = spec.y;
        let size_changed = nw != self.w || nh != self.h;
        let pos_changed = nx != self.x || ny != self.y;
        self.spec = spec;
        if (size_changed || pos_changed) && !self.dragging {
            self.x = nx;
            self.y = ny;
            self.w = nw;
            self.h = nh;
            unsafe {
                let _ = SetWindowPos(self.hwnd, Some(HWND_BOTTOM), nx, ny, nw, nh, SWP_NOACTIVATE);
            }
            if size_changed {
                let _ = gfx.resize_surface(&self.surface, nw as u32, nh as u32);
            }
        }
        self.render(log);
    }

    fn render(&self, log: &mut dyn FnMut(&str)) {
        self.surface.begin_draw();
        let ctx = &self.surface.d2d_ctx;
        let w = self.w as f32;
        let box_s = (self.w as f32) - 8.0;
        let box_rect = D2D_RECT_F {
            left: 4.0,
            top: 4.0,
            right: 4.0 + box_s,
            bottom: 4.0 + box_s,
        };
        let rr = D2D1_ROUNDED_RECT {
            rect: box_rect,
            radiusX: 16.0,
            radiusY: 16.0,
        };
        set_rgba(
            &self.brush,
            self.spec.bg_rgb.0,
            self.spec.bg_rgb.1,
            self.spec.bg_rgb.2,
            self.spec.bg_alpha,
        );
        unsafe {
            ctx.FillRoundedRectangle(&rr, &self.brush);
        }
        if self.spec.outline_enabled {
            set_rgba(
                &self.brush,
                self.spec.outline_rgb.0,
                self.spec.outline_rgb.1,
                self.spec.outline_rgb.2,
                210,
            );
            unsafe {
                ctx.DrawRoundedRectangle(
                    &rr,
                    &self.brush,
                    self.spec.outline_width,
                    Some(&self.stroke),
                );
            }
        }

        // 2x2 mini iconos
        let pad = 10.0;
        let gap = 6.0;
        let cell = (box_s - pad * 2.0 - gap) * 0.5;
        let gfx = unsafe { &*self.gfx };
        for (i, it) in self.spec.items.iter().take(4).enumerate() {
            let col = (i % 2) as f32;
            let row = (i / 2) as f32;
            let r = D2D_RECT_F {
                left: box_rect.left + pad + col * (cell + gap),
                top: box_rect.top + pad + row * (cell + gap),
                right: box_rect.left + pad + col * (cell + gap) + cell,
                bottom: box_rect.top + pad + row * (cell + gap) + cell,
            };
            if let Some(bmp) = load_item_bmp(gfx, it, self.runtime, log) {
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
            } else {
                set_rgba(&self.brush, 255, 255, 255, 45);
                unsafe {
                    ctx.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: r,
                            radiusX: 6.0,
                            radiusY: 6.0,
                        },
                        &self.brush,
                    );
                }
            }
        }

        // Etiqueta inferior
        if let Ok(fmt) = gfx.create_text_format("Segoe UI", self.spec.label_font_size, true, false)
        {
            unsafe {
                let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
                let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                set_rgba(&self.brush, 248, 250, 252, 240);
                let u16s: Vec<u16> = self.spec.name.encode_utf16().collect();
                ctx.DrawText(
                    &u16s,
                    &fmt,
                    &D2D_RECT_F {
                        left: 2.0,
                        top: box_rect.bottom + 2.0,
                        right: w - 2.0,
                        bottom: self.h as f32,
                    },
                    &self.brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }

        let _ = self.surface.end_draw_and_present();
    }
}

struct DesktopGroupPopup {
    hwnd: HWND,
    dock_hwnd: HWND,
    gfx: *const GfxContext,
    spec: DesktopGroupSpec,
    runtime: *mut SharedWidgetRuntime,
    surface: WindowSurface,
    brush: ID2D1SolidColorBrush,
    stroke: ID2D1StrokeStyle,
    w: i32,
    h: i32,
}

impl Drop for DesktopGroupPopup {
    fn drop(&mut self) {
        if !self.hwnd.0.is_null() {
            unsafe {
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

impl DesktopGroupPopup {
    fn create(
        gfx: &GfxContext,
        dock_hwnd: HWND,
        spec: DesktopGroupSpec,
        runtime: *mut SharedWidgetRuntime,
        y_offset: i32,
        log: &mut dyn FnMut(&str),
    ) -> Result<Box<Self>, String> {
        ensure_popup_class()?;
        let hinst =
            unsafe { GetModuleHandleW(None) }.map_err(|e| format!("GetModuleHandleW: {e}"))?;
        let count = spec.items.len().max(1);
        let cols = count.clamp(2, 4);
        let rows = count.div_ceil(cols).clamp(1, 4);
        let w = (cols as i32 * 84 + 32).max(220);
        let h = (rows as i32 * 76 + 54).max(150);

        let pt = POINT {
            x: spec.x,
            y: spec.y,
        };
        let hmon = unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST) };
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let _ = unsafe { GetMonitorInfoW(hmon, &mut mi) };
        let work = mi.rcWork;
        let x = spec
            .x
            .clamp(work.left + 8, (work.right - w - 8).max(work.left + 8));
        let y = if y_offset >= 1500 {
            spec.y + spec.card_size + 8
        } else {
            (spec.y + spec.card_size + 8)
                .clamp(work.top + 8, (work.bottom - h - 8).max(work.top + 8))
        };

        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP,
                GROUP_POPUP_CLASS,
                w!("Alioth Desktop Group Popup"),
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
        .map_err(|e| format!("CreateWindowExW(deskgroup popup): {e}"))?;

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
        .map_err(|e| format!("CreateSolidColorBrush(deskgroup popup): {e}"))?;
        let stroke = gfx.create_round_stroke_style()?;

        let mut pop = Box::new(Self {
            hwnd,
            dock_hwnd,
            gfx: gfx as *const GfxContext,
            spec,
            runtime,
            surface,
            brush,
            stroke,
            w,
            h,
        });
        let ptr = (&mut *pop as *mut Self) as isize;
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr);
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
        }
        pop.render(log);
        Ok(pop)
    }

    fn render(&self, log: &mut dyn FnMut(&str)) {
        self.surface.begin_draw();
        let ctx = &self.surface.d2d_ctx;
        let gfx = unsafe { &*self.gfx };
        let w = self.w as f32;
        let h = self.h as f32;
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
        set_rgba(&self.brush, 22, 26, 38, 240);
        unsafe {
            ctx.FillRoundedRectangle(&panel, &self.brush);
        }
        set_rgba(&self.brush, 255, 255, 255, 48);
        unsafe {
            ctx.DrawRoundedRectangle(&panel, &self.brush, 1.0, Some(&self.stroke));
        }

        if let Ok(fmt) = gfx.create_text_format("Segoe UI", 13.0, true, false) {
            unsafe {
                let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
                let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                set_rgba(&self.brush, 248, 250, 252, 245);
                let u16s: Vec<u16> = self.spec.name.encode_utf16().collect();
                ctx.DrawText(
                    &u16s,
                    &fmt,
                    &D2D_RECT_F {
                        left: 16.0,
                        top: 8.0,
                        right: w - 16.0,
                        bottom: 36.0,
                    },
                    &self.brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }

        let cols = self.spec.items.len().clamp(2, 4);
        let cw = (w - 24.0) / (cols as f32);
        for (i, it) in self.spec.items.iter().enumerate() {
            let col = i % cols;
            let row = i / cols;
            let x1 = 12.0 + (col as f32) * cw;
            let y1 = 44.0 + (row as f32) * 74.0;
            let icon_r = D2D_RECT_F {
                left: x1 + (cw - 38.0) * 0.5,
                top: y1 + 4.0,
                right: x1 + (cw + 38.0) * 0.5,
                bottom: y1 + 42.0,
            };
            if let Some(bmp) = load_item_bmp(gfx, it, self.runtime, log) {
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
            }
            if let Ok(lfmt) = gfx.create_text_format("Segoe UI", 10.0, false, false) {
                unsafe {
                    let _ = lfmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
                    let _ = lfmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                    let _ = lfmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                    set_rgba(&self.brush, 226, 232, 240, 235);
                    let u16s: Vec<u16> = it.name.encode_utf16().collect();
                    ctx.DrawText(
                        &u16s,
                        &lfmt,
                        &D2D_RECT_F {
                            left: x1 + 2.0,
                            top: y1 + 46.0,
                            right: x1 + cw - 2.0,
                            bottom: y1 + 68.0,
                        },
                        &self.brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }
        }
        let _ = self.surface.end_draw_and_present();
    }
}

fn ensure_group_class() -> Result<(), String> {
    static INIT: OnceLock<Result<(), String>> = OnceLock::new();
    INIT.get_or_init(|| {
        let hinst =
            unsafe { GetModuleHandleW(None) }.map_err(|e| format!("GetModuleHandleW: {e}"))?;
        let cursor =
            unsafe { LoadCursorW(None, IDC_ARROW) }.map_err(|e| format!("LoadCursorW: {e}"))?;
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(group_card_wndproc),
            hInstance: hinst.into(),
            hIcon: HICON::default(),
            hCursor: cursor,
            lpszClassName: GROUP_CLASS,
            ..Default::default()
        };
        if unsafe { RegisterClassExW(&wc) } == 0 {
            return Err("RegisterClassExW(AliothDesktopGroupWnd) falló".to_string());
        }
        Ok(())
    })
    .clone()
}

fn ensure_popup_class() -> Result<(), String> {
    static INIT: OnceLock<Result<(), String>> = OnceLock::new();
    INIT.get_or_init(|| {
        let hinst =
            unsafe { GetModuleHandleW(None) }.map_err(|e| format!("GetModuleHandleW: {e}"))?;
        let cursor =
            unsafe { LoadCursorW(None, IDC_ARROW) }.map_err(|e| format!("LoadCursorW: {e}"))?;
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(group_popup_wndproc),
            hInstance: hinst.into(),
            hIcon: HICON::default(),
            hCursor: cursor,
            lpszClassName: GROUP_POPUP_CLASS,
            ..Default::default()
        };
        if unsafe { RegisterClassExW(&wc) } == 0 {
            return Err("RegisterClassExW(AliothDesktopGroupPopupWnd) falló".to_string());
        }
        Ok(())
    })
    .clone()
}

unsafe extern "system" fn group_card_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut DesktopGroupCard;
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
        WM_LBUTTONDOWN => {
            let mut pt = POINT::default();
            let _ = unsafe { GetCursorPos(&mut pt) };
            st.dragging = true;
            st.moved = false;
            st.drag_start_cursor = pt;
            st.drag_start_win = (st.x, st.y);
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_MOUSEMOVE => {
            if st.dragging {
                let mut pt = POINT::default();
                let _ = unsafe { GetCursorPos(&mut pt) };
                let dx = pt.x - st.drag_start_cursor.x;
                let dy = pt.y - st.drag_start_cursor.y;
                if dx.abs() > 4 || dy.abs() > 4 {
                    st.moved = true;
                }
                if st.moved {
                    st.x = st.drag_start_win.0 + dx;
                    st.y = st.drag_start_win.1 + dy;
                    unsafe {
                        let _ =
                            SetWindowPos(hwnd, None, st.x, st.y, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);
                    }
                }
            }
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_LBUTTONUP => {
            if st.dragging {
                st.dragging = false;
                if st.moved {
                    let gid = st.spec.id.clone();
                    let sx = st.x;
                    let sy = if st.y_offset >= 1500 {
                        st.y - st.y_offset
                    } else {
                        st.y
                    };
                    if Config::mutate_file(&st.config_path, |root| {
                        root["widgets"]["desktop_groups"]["positions"][&gid] =
                            json!({ "x": sx, "y": sy });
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
                } else if !st.dock_hwnd.0.is_null() {
                    unsafe {
                        let _ = PostMessageW(
                            Some(st.dock_hwnd),
                            WM_APP_DESKTOP_GROUP_OPEN_POPUP,
                            WPARAM(st.idx),
                            LPARAM(0),
                        );
                    }
                }
            }
            windows::Win32::Foundation::LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

unsafe extern "system" fn group_popup_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut DesktopGroupPopup;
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
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let cols = st.spec.items.len().clamp(2, 4);
            let cw = ((st.w as f32) - 24.0) / (cols as f32);
            if y >= 44.0 {
                let col = ((x - 12.0) / cw).floor() as isize;
                let row = ((y - 44.0) / 74.0).floor() as isize;
                if col >= 0 && col < cols as isize && row >= 0 {
                    let idx = (row as usize) * cols + (col as usize);
                    if let Some(it) = st.spec.items.get(idx) {
                        if !it.target.is_empty() {
                            let _ = shell_exec("open", &it.target, &it.args, &it.name, &mut noop);
                        }
                        if !st.dock_hwnd.0.is_null() {
                            unsafe {
                                let _ = PostMessageW(
                                    Some(st.dock_hwnd),
                                    WM_APP_DESKTOP_GROUP_CLOSE_POPUP,
                                    WPARAM(0),
                                    LPARAM(0),
                                );
                            }
                        }
                    }
                }
            }
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) == 0 && !st.dock_hwnd.0.is_null() {
                unsafe {
                    let _ = PostMessageW(
                        Some(st.dock_hwnd),
                        WM_APP_DESKTOP_GROUP_CLOSE_POPUP,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
