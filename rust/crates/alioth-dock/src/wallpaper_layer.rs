use crate::effects::set_rgba;
use crate::gfx::{load_bitmap_from_bgra_ctx, parse_hex_rgb, GfxContext, WindowSurface};
use crate::icons::load_png_bitmap;
use alioth_core::config::Config;
use std::f32::consts::PI;
use std::sync::OnceLock;
use windows::core::{w, Interface, BOOL, HSTRING, PCWSTR};
use windows::Win32::Foundation::{GENERIC_READ, HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D1_GRADIENT_STOP, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap1, ID2D1RenderTarget, ID2D1SolidColorBrush, D2D1_BRUSH_PROPERTIES,
    D2D1_EXTEND_MODE_CLAMP, D2D1_GAMMA_2_2, D2D1_INTERPOLATION_MODE_MULTI_SAMPLE_LINEAR,
    D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES,
};
use windows::Win32::Graphics::Gdi::{
    MonitorFromPoint, ScreenToClient, ValidateRect, MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom,
    WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, EnumWindows, FindWindowExW, FindWindowW,
    GetSystemMetrics, GetWindowLongPtrW, LoadCursorW, RegisterClassExW, SendMessageTimeoutW,
    SetParent, SetWindowLongPtrW, SetWindowPos, ShowWindow, CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA,
    HICON, HWND_BOTTOM, IDC_ARROW, SMTO_NORMAL, SM_CXSCREEN, SM_CXVIRTUALSCREEN, SM_CYSCREEN,
    SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SWP_NOACTIVATE, SW_SHOWNOACTIVATE,
    WM_PAINT, WNDCLASSEXW, WS_CHILD, WS_CLIPSIBLINGS, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP,
    WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_POPUP, WS_VISIBLE,
};
use windows_numerics::{Matrix3x2, Vector2};

const WALLPAPER_CLASS: PCWSTR = w!("AliothWallpaperWnd");

#[derive(Clone, Debug, PartialEq)]
pub struct WallpaperConfig {
    pub enabled: bool,
    pub mode: String,
    pub color1: String,
    pub color2: String,
    pub gradient_angle: f32,
    pub gradient_direction: String,
    pub image_path: String,
    pub fit: String,
    pub blur_radius: f32,
    pub dim_opacity: f32,
    pub opacity: f32,
    pub monitor_mode: String,
}

impl WallpaperConfig {
    pub fn from_config(cfg: &Config) -> Self {
        let root = cfg.raw_data();
        let wp = root.get("widgets").and_then(|w| w.get("desktop_wallpaper"));
        let get_str = |k: &str, def: &str| -> String {
            wp.and_then(|o| o.get(k))
                .and_then(|v| v.as_str())
                .unwrap_or(def)
                .trim()
                .to_string()
        };
        let get_f = |k: &str, def: f64| -> f32 {
            wp.and_then(|o| o.get(k))
                .and_then(|v| v.as_f64())
                .unwrap_or(def) as f32
        };
        Self {
            enabled: wp
                .and_then(|o| o.get("enabled"))
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
            mode: get_str("mode", "gradient").to_ascii_lowercase(),
            color1: get_str("color1", "#0f172a"),
            color2: get_str("color2", "#1e3a5f"),
            gradient_angle: get_f("gradient_angle", 135.0),
            gradient_direction: get_str("gradient_direction", "diagonal").to_ascii_lowercase(),
            image_path: get_str("image_path", ""),
            fit: get_str("fit", "cover").to_ascii_lowercase(),
            blur_radius: get_f("blur_radius", 0.0).clamp(0.0, 30.0),
            dim_opacity: get_f("dim_opacity", 0.0).clamp(0.0, 0.92),
            opacity: get_f("opacity", 1.0).clamp(0.05, 1.0),
            monitor_mode: get_str("monitor_mode", "all").to_ascii_lowercase(),
        }
    }
}

pub struct WallpaperController {
    cfg: Option<WallpaperConfig>,
    window: Option<Box<WallpaperWindow>>,
}

impl Default for WallpaperController {
    fn default() -> Self {
        Self::new()
    }
}

impl WallpaperController {
    pub fn new() -> Self {
        Self {
            cfg: None,
            window: None,
        }
    }

    pub fn dismiss(&mut self) {
        self.window = None;
        self.cfg = None;
    }

    pub fn sync(
        &mut self,
        gfx: &GfxContext,
        cfg: &Config,
        y_offset: i32,
        log: &mut dyn FnMut(&str),
    ) {
        let next = WallpaperConfig::from_config(cfg);
        if !next.enabled {
            self.dismiss();
            return;
        }
        let unchanged = self.cfg.as_ref() == Some(&next) && self.window.is_some();
        if unchanged {
            return;
        }

        let bounds = target_wallpaper_bounds(&next, y_offset);
        let bitmap = load_wallpaper_bitmap(gfx, &next, bounds.2 as u32, bounds.3 as u32, log);

        if let Some(win) = self.window.as_mut() {
            win.update(gfx, next.clone(), bounds, bitmap);
        } else {
            match WallpaperWindow::create(gfx, next.clone(), bounds, y_offset, bitmap) {
                Ok(win) => {
                    log(&format!(
                        "[WALLPAPER] Capa creada ({}x{} modo={})",
                        bounds.2, bounds.3, next.mode
                    ));
                    self.window = Some(win);
                }
                Err(e) => {
                    log(&format!("[WALLPAPER] Error creando capa: {e}"));
                }
            }
        }
        self.cfg = Some(next);
    }

    pub fn on_display_change(
        &mut self,
        gfx: &GfxContext,
        cfg: &Config,
        y_offset: i32,
        log: &mut dyn FnMut(&str),
    ) {
        self.cfg = None;
        self.sync(gfx, cfg, y_offset, log);
    }
}

fn target_wallpaper_bounds(cfg: &WallpaperConfig, y_offset: i32) -> (i32, i32, i32, i32) {
    if y_offset >= 1500 {
        return (0, y_offset, 640, 360);
    }
    if cfg.monitor_mode == "primary" {
        let _ = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
        let w = unsafe { GetSystemMetrics(SM_CXSCREEN) }.max(800);
        let h = unsafe { GetSystemMetrics(SM_CYSCREEN) }.max(600);
        (0, 0, w, h)
    } else {
        let x = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
        let y = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
        let w = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) }.max(800);
        let h = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) }.max(600);
        (x, y, w, h)
    }
}

fn box_blur_bgra_3pass(buf: &mut [u8], w: usize, h: usize, radius: usize) {
    if radius == 0 || w < 2 || h < 2 || buf.len() < w * h * 4 {
        return;
    }
    let r = radius.min(w.max(h) / 2);
    let mut tmp = vec![0u8; w * h * 4];
    for _ in 0..3 {
        // Horizontal
        for y in 0..h {
            let row = y * w * 4;
            for c in 0..4 {
                let mut sum: u32 = 0;
                let mut cnt: u32 = 0;
                for x in 0..=r.min(w - 1) {
                    sum += u32::from(buf[row + x * 4 + c]);
                    cnt += 1;
                }
                for x in 0..w {
                    tmp[row + x * 4 + c] = (sum / cnt.max(1)) as u8;
                    if x + r + 1 < w {
                        sum += u32::from(buf[row + (x + r + 1) * 4 + c]);
                        cnt += 1;
                    }
                    if x >= r {
                        sum -= u32::from(buf[row + (x - r) * 4 + c]);
                        cnt -= 1;
                    }
                }
            }
        }
        // Vertical
        for x in 0..w {
            for c in 0..4 {
                let mut sum: u32 = 0;
                let mut cnt: u32 = 0;
                for y in 0..=r.min(h - 1) {
                    sum += u32::from(tmp[(y * w + x) * 4 + c]);
                    cnt += 1;
                }
                for y in 0..h {
                    buf[(y * w + x) * 4 + c] = (sum / cnt.max(1)) as u8;
                    if y + r + 1 < h {
                        sum += u32::from(tmp[((y + r + 1) * w + x) * 4 + c]);
                        cnt += 1;
                    }
                    if y >= r {
                        sum -= u32::from(tmp[((y - r) * w + x) * 4 + c]);
                        cnt -= 1;
                    }
                }
            }
        }
    }
}

fn load_blurred_wallpaper_bitmap(
    wic: &IWICImagingFactory,
    gfx: &GfxContext,
    path: &str,
    max_dim: u32,
    blur_radius: f32,
) -> Option<ID2D1Bitmap1> {
    let hpath = HSTRING::from(path);
    let decoder = unsafe {
        wic.CreateDecoderFromFilename(&hpath, None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)
    }
    .ok()?;
    let frame = unsafe { decoder.GetFrame(0) }.ok()?;
    let mut ow = 0u32;
    let mut oh = 0u32;
    unsafe { frame.GetSize(&mut ow, &mut oh) }.ok()?;
    if ow == 0 || oh == 0 {
        return None;
    }
    // Para blur rápido y ligero en RAM, limitamos a 1280px (el blur suaviza el reescalado GPU)
    let limit = max_dim.clamp(256, 1280);
    let (tw, th) = if ow.max(oh) > limit {
        let s = f64::from(limit) / f64::from(ow.max(oh));
        (
            ((f64::from(ow) * s).round() as u32).max(1),
            ((f64::from(oh) * s).round() as u32).max(1),
        )
    } else {
        (ow, oh)
    };

    let scaler = unsafe { wic.CreateBitmapScaler() }.ok()?;
    unsafe { scaler.Initialize(&frame, tw, th, WICBitmapInterpolationModeFant) }.ok()?;
    let conv = unsafe { wic.CreateFormatConverter() }.ok()?;
    unsafe {
        conv.Initialize(
            &scaler,
            &GUID_WICPixelFormat32bppPBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )
    }
    .ok()?;

    let stride = tw * 4;
    let mut buf = vec![0u8; (stride * th) as usize];
    unsafe { conv.CopyPixels(std::ptr::null(), stride, &mut buf) }.ok()?;
    let scaled_r =
        ((blur_radius * (tw as f32 / ow.max(1) as f32).min(1.0)).round() as usize).clamp(1, 32);
    box_blur_bgra_3pass(&mut buf, tw as usize, th as usize, scaled_r);
    load_bitmap_from_bgra_ctx(&gfx.d2d_ctx, tw, th, &buf).ok()
}

fn load_wallpaper_bitmap(
    gfx: &GfxContext,
    cfg: &WallpaperConfig,
    max_w: u32,
    max_h: u32,
    log: &mut dyn FnMut(&str),
) -> Option<ID2D1Bitmap1> {
    if cfg.mode != "image" || cfg.image_path.is_empty() {
        return None;
    }
    let wic: IWICImagingFactory =
        unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }.ok()?;
    let dim = max_w.max(max_h).clamp(512, 3840);
    if cfg.blur_radius > 0.5 {
        if let Some(blurred) =
            load_blurred_wallpaper_bitmap(&wic, gfx, &cfg.image_path, dim, cfg.blur_radius)
        {
            return Some(blurred);
        }
    }
    let (bmp, _) = load_png_bitmap(&wic, &gfx.d2d_ctx, &cfg.image_path, dim, log);
    bmp
}

struct EnumWorkerCtx {
    worker: HWND,
}

unsafe extern "system" fn enum_find_workerw(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let ctx = unsafe { &mut *(lparam.0 as *mut EnumWorkerCtx) };
    let defview =
        unsafe { FindWindowExW(Some(hwnd), None, w!("SHELLDLL_DefView"), PCWSTR::null()) };
    if let Ok(dv) = defview {
        if !dv.0.is_null() {
            if let Ok(next_w) =
                unsafe { FindWindowExW(None, Some(hwnd), w!("WorkerW"), PCWSTR::null()) }
            {
                if !next_w.0.is_null() {
                    ctx.worker = next_w;
                    return BOOL(0);
                }
            }
        }
    }
    BOOL(1)
}

fn find_workerw_behind_icons() -> Option<HWND> {
    if let Ok(progman) = unsafe { FindWindowW(w!("Progman"), PCWSTR::null()) } {
        if !progman.0.is_null() {
            let mut res = 0usize;
            let _ = unsafe {
                SendMessageTimeoutW(
                    progman,
                    0x052C,
                    WPARAM(0x0D),
                    LPARAM(0x01),
                    SMTO_NORMAL,
                    1000,
                    Some(&mut res),
                )
            };
        }
    }
    let mut ctx = EnumWorkerCtx {
        worker: HWND::default(),
    };
    let _ = unsafe { EnumWindows(Some(enum_find_workerw), LPARAM(&mut ctx as *mut _ as isize)) };
    if ctx.worker.0.is_null() {
        None
    } else {
        Some(ctx.worker)
    }
}

struct WallpaperWindow {
    hwnd: HWND,
    surface: WindowSurface,
    brush: ID2D1SolidColorBrush,
    cfg: WallpaperConfig,
    bitmap: Option<ID2D1Bitmap1>,
    w: i32,
    h: i32,
    parented_workerw: bool,
}

impl Drop for WallpaperWindow {
    fn drop(&mut self) {
        if !self.hwnd.0.is_null() {
            unsafe {
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

impl WallpaperWindow {
    fn create(
        gfx: &GfxContext,
        cfg: WallpaperConfig,
        bounds: (i32, i32, i32, i32),
        y_offset: i32,
        bitmap: Option<ID2D1Bitmap1>,
    ) -> Result<Box<Self>, String> {
        ensure_wallpaper_class()?;
        let hinst =
            unsafe { GetModuleHandleW(None) }.map_err(|e| format!("GetModuleHandleW: {e}"))?;

        let worker = if y_offset < 1500 {
            find_workerw_behind_icons()
        } else {
            None
        };

        let (style, ex_style, wx, wy, ww, wh) = if let Some(w_hwnd) = worker {
            let mut pt = POINT {
                x: bounds.0,
                y: bounds.1,
            };
            let _ = unsafe { ScreenToClient(w_hwnd, &mut pt) };
            (
                WS_CHILD | WS_CLIPSIBLINGS | WS_VISIBLE,
                WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP | WS_EX_TRANSPARENT,
                pt.x,
                pt.y,
                bounds.2,
                bounds.3,
            )
        } else {
            (
                WS_POPUP,
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP | WS_EX_TRANSPARENT,
                bounds.0,
                bounds.1,
                bounds.2,
                bounds.3,
            )
        };

        let hwnd = unsafe {
            CreateWindowExW(
                ex_style,
                WALLPAPER_CLASS,
                w!("Alioth Wallpaper"),
                style,
                wx,
                wy,
                ww,
                wh,
                worker,
                None,
                Some(hinst.into()),
                None,
            )
        }
        .map_err(|e| format!("CreateWindowExW(wallpaper): {e}"))?;

        if let Some(w_hwnd) = worker {
            unsafe {
                let _ = SetParent(hwnd, Some(w_hwnd));
                let _ = SetWindowPos(hwnd, None, wx, wy, ww, wh, SWP_NOACTIVATE);
            }
        } else {
            unsafe {
                let _ = SetWindowPos(hwnd, Some(HWND_BOTTOM), wx, wy, ww, wh, SWP_NOACTIVATE);
            }
        }

        let surface = gfx.create_window_surface(hwnd, ww as u32, wh as u32)?;
        let brush = unsafe {
            surface.d2d_ctx.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: 1.0,
                },
                None,
            )
        }
        .map_err(|e| format!("CreateSolidColorBrush(wallpaper): {e}"))?;

        let mut win = Box::new(Self {
            hwnd,
            surface,
            brush,
            cfg,
            bitmap,
            w: ww,
            h: wh,
            parented_workerw: worker.is_some(),
        });
        let ptr = (&mut *win as *mut Self) as isize;
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr);
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        let _ = win.render();
        Ok(win)
    }

    fn update(
        &mut self,
        gfx: &GfxContext,
        cfg: WallpaperConfig,
        bounds: (i32, i32, i32, i32),
        bitmap: Option<ID2D1Bitmap1>,
    ) {
        self.cfg = cfg;
        self.bitmap = bitmap;
        let size_changed = bounds.2 != self.w || bounds.3 != self.h;
        self.w = bounds.2;
        self.h = bounds.3;
        if size_changed {
            let z = if self.parented_workerw {
                None
            } else {
                Some(HWND_BOTTOM)
            };
            unsafe {
                let _ = SetWindowPos(
                    self.hwnd,
                    z,
                    bounds.0,
                    bounds.1,
                    self.w,
                    self.h,
                    SWP_NOACTIVATE,
                );
            }
            let _ = gfx.resize_surface(&self.surface, self.w as u32, self.h as u32);
        }
        let _ = self.render();
    }

    fn render(&self) -> Result<(), String> {
        self.surface.begin_draw();
        let ctx = &self.surface.d2d_ctx;
        let w = self.w as f32;
        let h = self.h as f32;
        let full = D2D_RECT_F {
            left: 0.0,
            top: 0.0,
            right: w,
            bottom: h,
        };
        let (r1, g1, b1) = parse_hex_rgb(&self.cfg.color1);
        let alpha = self.cfg.opacity;

        if self.cfg.mode == "image" {
            if let Some(bmp) = self.bitmap.as_ref() {
                let bmp_sz = unsafe { bmp.GetSize() };
                let bw = bmp_sz.width.max(1.0);
                let bh = bmp_sz.height.max(1.0);
                if self.cfg.fit == "tile" {
                    let mut y = 0.0f32;
                    while y < h {
                        let mut x = 0.0f32;
                        while x < w {
                            let tile_r = D2D_RECT_F {
                                left: x,
                                top: y,
                                right: x + bw,
                                bottom: y + bh,
                            };
                            unsafe {
                                ctx.DrawBitmap(
                                    bmp,
                                    Some(&tile_r),
                                    alpha,
                                    D2D1_INTERPOLATION_MODE_MULTI_SAMPLE_LINEAR,
                                    None,
                                    None,
                                );
                            }
                            x += bw;
                        }
                        y += bh;
                    }
                } else {
                    let dest = compute_fit_rect(w, h, bw, bh, &self.cfg.fit);
                    unsafe {
                        ctx.DrawBitmap(
                            bmp,
                            Some(&dest),
                            alpha,
                            D2D1_INTERPOLATION_MODE_MULTI_SAMPLE_LINEAR,
                            None,
                            None,
                        );
                    }
                }
                if self.cfg.dim_opacity > 0.01 {
                    set_rgba(
                        &self.brush,
                        0,
                        0,
                        0,
                        (self.cfg.dim_opacity * 255.0).round() as u8,
                    );
                    unsafe {
                        ctx.FillRectangle(&full, &self.brush);
                    }
                }
                let _ = self.surface.end_draw_and_present()?;
                return Ok(());
            }
        }

        if self.cfg.mode == "gradient" {
            let (r2, g2, b2) = parse_hex_rgb(&self.cfg.color2);
            let stops = [
                D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: D2D1_COLOR_F {
                        r: f32::from(r1) / 255.0,
                        g: f32::from(g1) / 255.0,
                        b: f32::from(b1) / 255.0,
                        a: alpha,
                    },
                },
                D2D1_GRADIENT_STOP {
                    position: 1.0,
                    color: D2D1_COLOR_F {
                        r: f32::from(r2) / 255.0,
                        g: f32::from(g2) / 255.0,
                        b: f32::from(b2) / 255.0,
                        a: alpha,
                    },
                },
            ];
            let angle_deg = match self.cfg.gradient_direction.as_str() {
                "horizontal" => 0.0,
                "vertical" => 90.0,
                _ => self.cfg.gradient_angle,
            };
            let rad = (angle_deg % 360.0) * PI / 180.0;
            let cx = w * 0.5;
            let cy = h * 0.5;
            let half = (w * w + h * h).sqrt() * 0.5;
            let dx = rad.cos() * half;
            let dy = rad.sin() * half;

            if let Ok(rt) = ctx.cast::<ID2D1RenderTarget>() {
                if let Ok(stop_col) = unsafe {
                    rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
                } {
                    let grad_props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                        startPoint: Vector2 {
                            x: cx - dx,
                            y: cy - dy,
                        },
                        endPoint: Vector2 {
                            x: cx + dx,
                            y: cy + dy,
                        },
                    };
                    let brush_props = D2D1_BRUSH_PROPERTIES {
                        opacity: 1.0,
                        transform: Matrix3x2::identity(),
                    };
                    if let Ok(grad) = unsafe {
                        rt.CreateLinearGradientBrush(&grad_props, Some(&brush_props), &stop_col)
                    } {
                        unsafe {
                            ctx.FillRectangle(&full, &grad);
                        }
                        let _ = self.surface.end_draw_and_present()?;
                        return Ok(());
                    }
                }
            }
        }

        set_rgba(&self.brush, r1, g1, b1, (alpha * 255.0).round() as u8);
        unsafe {
            ctx.FillRectangle(&full, &self.brush);
        }
        let _ = self.surface.end_draw_and_present()?;
        Ok(())
    }
}

fn compute_fit_rect(win_w: f32, win_h: f32, img_w: f32, img_h: f32, fit: &str) -> D2D_RECT_F {
    match fit {
        "stretch" => D2D_RECT_F {
            left: 0.0,
            top: 0.0,
            right: win_w,
            bottom: win_h,
        },
        "center" => D2D_RECT_F {
            left: (win_w - img_w) * 0.5,
            top: (win_h - img_h) * 0.5,
            right: (win_w + img_w) * 0.5,
            bottom: (win_h + img_h) * 0.5,
        },
        "contain" => {
            let s = (win_w / img_w).min(win_h / img_h);
            let dw = img_w * s;
            let dh = img_h * s;
            D2D_RECT_F {
                left: (win_w - dw) * 0.5,
                top: (win_h - dh) * 0.5,
                right: (win_w + dw) * 0.5,
                bottom: (win_h + dh) * 0.5,
            }
        }
        _ => {
            let s = (win_w / img_w).max(win_h / img_h);
            let dw = img_w * s;
            let dh = img_h * s;
            D2D_RECT_F {
                left: (win_w - dw) * 0.5,
                top: (win_h - dh) * 0.5,
                right: (win_w + dw) * 0.5,
                bottom: (win_h + dh) * 0.5,
            }
        }
    }
}

fn ensure_wallpaper_class() -> Result<(), String> {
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
                lpfnWndProc: Some(wallpaper_wndproc),
                hInstance: hinst.into(),
                hIcon: HICON::default(),
                hCursor: cursor,
                lpszClassName: WALLPAPER_CLASS,
                ..Default::default()
            };
            let atom = unsafe { RegisterClassExW(&wc) };
            if atom == 0 {
                return Err("RegisterClassExW(AliothWallpaperWnd) falló".to_string());
            }
            Ok(())
        })
        .clone()
}

unsafe extern "system" fn wallpaper_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut WallpaperWindow;
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let st = unsafe { &mut *ptr };
    if msg == WM_PAINT {
        let _ = unsafe { ValidateRect(Some(hwnd), None) };
        let _ = st.render();
        return windows::Win32::Foundation::LRESULT(0);
    }
    let _ = RECT::default();
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}
