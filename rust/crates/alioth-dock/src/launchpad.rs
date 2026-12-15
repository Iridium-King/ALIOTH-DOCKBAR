use crate::app_catalog::{
    add_app_to_dock, app_in_dock, app_matches_category, load_installed_apps,
    load_launchpad_categories, paste_text_from_clipboard, CatalogApp, LaunchpadCategory,
};
use crate::effects::set_rgba;
use crate::gfx::{parse_hex_rgb, GfxContext, WindowSurface};
use crate::icon_extract;
use crate::icons;
use crate::launch::{open_file_location, shell_exec};
use crate::menu::{show_context_menu, MenuEntry};
use alioth_core::config::Config;
use alioth_core::paths::data_dir;
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap1, ID2D1SolidColorBrush, ID2D1StrokeStyle, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE, D2D1_INTERPOLATION_MODE_MULTI_SAMPLE_LINEAR,
    D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteTextFormat, DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, ValidateRect, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::Graphics::Imaging::{CLSID_WICImagingFactory, IWICImagingFactory};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, SetFocus, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_BACK, VK_CONTROL,
    VK_DELETE, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_RETURN, VK_RIGHT, VK_UP, VK_V,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos, GetWindowLongPtrW, KillTimer,
    LoadCursorW, PostMessageW, RegisterClassExW, SetForegroundWindow, SetTimer, SetWindowLongPtrW,
    ShowWindow, CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, HICON, IDC_ARROW, SW_SHOW, WM_ACTIVATE,
    WM_APP, WM_CHAR, WM_KEYDOWN, WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT,
    WM_RBUTTONUP, WM_TIMER, WNDCLASSEXW, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};
use windows_numerics::Vector2;

pub const WM_APP_LAUNCHPAD_CLOSE: u32 = WM_APP + 32;
pub const WM_APP_LAUNCHPAD_ICON: u32 = WM_APP + 33;

const LAUNCHPAD_CLASS: PCWSTR = w!("AliothLaunchpadWnd");
const WM_MOUSELEAVE: u32 = 0x02A3;
const TIMER_CARET_ID: usize = 82;
const INDEX_LETTERS: &str = "#ABCDEFGHIJKLMNOPQRSTUVWXYZ";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum LaunchpadMode {
    Fullscreen,
    Drawer,
}

fn app_icon_key(target: &str, args: &str) -> String {
    format!("{}|{}", target.trim().to_ascii_lowercase(), args.trim())
}

pub struct LaunchpadController {
    popup: Option<Box<LaunchpadPopup>>,
    bitmaps: HashMap<String, ID2D1Bitmap1>,
    failed_keys: HashSet<String>,
    pending_keys: HashSet<String>,
    queue: Arc<Mutex<Vec<(String, String, String)>>>,
    worker_running: Arc<AtomicBool>,
    active: Arc<AtomicBool>,
    rx: mpsc::Receiver<(String, Option<PathBuf>)>,
    tx: mpsc::Sender<(String, Option<PathBuf>)>,
}

impl Default for LaunchpadController {
    fn default() -> Self {
        Self::new()
    }
}

impl LaunchpadController {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            popup: None,
            bitmaps: HashMap::new(),
            failed_keys: HashSet::new(),
            pending_keys: HashSet::new(),
            queue: Arc::new(Mutex::new(Vec::new())),
            worker_running: Arc::new(AtomicBool::new(false)),
            active: Arc::new(AtomicBool::new(false)),
            rx,
            tx,
        }
    }

    pub fn is_open(&self) -> bool {
        self.popup.is_some()
    }

    pub fn dismiss(&mut self) {
        self.active.store(false, Ordering::Release);
        self.popup = None;
        if let Ok(mut q) = self.queue.lock() {
            q.clear();
        }
        self.pending_keys.clear();
        self.bitmaps.clear();
        while self.rx.try_recv().is_ok() {}
    }

    #[allow(clippy::too_many_arguments)]
    pub fn toggle(
        &mut self,
        gfx: &GfxContext,
        cfg: &Config,
        dock_hwnd: HWND,
        config_path: PathBuf,
        mode: LaunchpadMode,
        y_offset: i32,
        log: &mut dyn FnMut(&str),
    ) {
        if self.is_open() {
            self.dismiss();
        } else {
            self.open(gfx, cfg, dock_hwnd, config_path, mode, y_offset, log);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn open(
        &mut self,
        gfx: &GfxContext,
        cfg: &Config,
        dock_hwnd: HWND,
        config_path: PathBuf,
        mode: LaunchpadMode,
        y_offset: i32,
        log: &mut dyn FnMut(&str),
    ) {
        self.dismiss();
        self.active.store(true, Ordering::Release);
        let dpi = crate::surface::system_dpi_scale();
        let all_apps = load_installed_apps(false);
        let categories = load_launchpad_categories(cfg);
        let opacity = cfg
            .get_f64("appearance", "launchpad_opacity", 0.88)
            .clamp(0.40, 1.0) as f32;
        let icon_sz = (cfg
            .get_i64("appearance", "launchpad_icon_size", 72)
            .clamp(48, 110) as f32)
            * dpi;
        let label_sz = (cfg
            .get_i64("appearance", "launchpad_label_size", 11)
            .clamp(9, 18) as f32)
            * dpi;
        let label_rgb =
            parse_hex_rgb(cfg.get_str("appearance", "launchpad_label_color", "#f1f5f9"));

        let mut pt = POINT::default();
        let _ = unsafe { GetCursorPos(&mut pt) };
        let hmon = unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST) };
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let _ = unsafe { GetMonitorInfoW(hmon, &mut mi) };
        let mon = if mode == LaunchpadMode::Fullscreen {
            mi.rcMonitor
        } else {
            mi.rcWork
        };
        let mon_w = (mon.right - mon.left).max(800);
        let mon_h = (mon.bottom - mon.top).max(600);

        let dock_pos = cfg
            .get_str("general", "position", "bottom")
            .trim()
            .to_ascii_lowercase();
        let (x, y, w, h) = match mode {
            LaunchpadMode::Fullscreen => (mon.left, mon.top + y_offset, mon_w, mon_h),
            LaunchpadMode::Drawer => {
                let dw = ((920.0 * dpi).round() as i32).min(mon_w - 80).max(520);
                let dh = ((640.0 * dpi).round() as i32).min(mon_h - 100).max(420);
                let margin = (108.0 * dpi).round() as i32;
                let (dx, dy) = match dock_pos.as_str() {
                    "top" => (
                        mon.left + (mon_w - dw) / 2,
                        (mon.top + margin).min(mon.bottom - dh - 16),
                    ),
                    "left" => (
                        (mon.left + margin).min(mon.right - dw - 16),
                        mon.top + (mon_h - dh) / 2,
                    ),
                    "right" => (
                        (mon.right - dw - margin).max(mon.left + 16),
                        mon.top + (mon_h - dh) / 2,
                    ),
                    _ => (
                        mon.left + (mon_w - dw) / 2,
                        (mon.bottom - dh - margin).max(mon.top + 16),
                    ),
                };
                (dx, dy + y_offset, dw, dh)
            }
        };

        let Ok(popup) = LaunchpadPopup::create(
            gfx,
            dock_hwnd,
            config_path,
            mode,
            x,
            y,
            w,
            h,
            dpi,
            opacity,
            icon_sz,
            label_sz,
            label_rgb,
            all_apps,
            categories,
            &self.bitmaps,
        ) else {
            log("[LAUNCHPAD] No se pudo crear ventana Launchpad");
            return;
        };

        self.popup = Some(popup);
        self.request_missing_icons(dock_hwnd, (icon_sz.round() as u32).max(64));
        if let Some(p) = self.popup.as_mut() {
            let _ = p.render();
        }
    }

    pub fn poll_icons(&mut self, gfx: &GfxContext, log: &mut dyn FnMut(&str)) {
        if self.popup.is_none() || !self.active.load(Ordering::Acquire) {
            while self.rx.try_recv().is_ok() {}
            return;
        }
        let mut updated = false;
        let wic: Option<IWICImagingFactory> =
            unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }.ok();

        while let Ok((key, png_opt)) = self.rx.try_recv() {
            self.pending_keys.remove(&key);
            if let Some(path) = png_opt {
                if let Some(factory) = wic.as_ref() {
                    let s = path.to_string_lossy().to_string();
                    let (bmp, _trim) = icons::load_png_bitmap(factory, &gfx.d2d_ctx, &s, 128, log);
                    if let Some(b) = bmp {
                        self.bitmaps.insert(key, b);
                        updated = true;
                        continue;
                    }
                }
            }
            self.failed_keys.insert(key);
        }

        let missing = self.popup.as_ref().map(|p| {
            (
                p.collect_missing_keys(&self.bitmaps, &self.failed_keys, &self.pending_keys),
                p.dock_hwnd,
                (p.icon_sz.round() as u32).max(64),
            )
        });
        if let Some((need, dock_hwnd, sz)) = missing {
            if !need.is_empty() {
                self.enqueue_icon_batch(need, dock_hwnd, sz);
            }
        }
        if updated {
            if let Some(popup) = self.popup.as_mut() {
                popup.bitmaps = self.bitmaps.clone();
                let _ = popup.render();
            }
        }
    }

    fn request_missing_icons(&mut self, dock_hwnd: HWND, size_px: u32) {
        let Some(popup) = self.popup.as_ref() else {
            return;
        };
        let need = popup.collect_missing_keys(&self.bitmaps, &self.failed_keys, &self.pending_keys);
        if !need.is_empty() {
            self.enqueue_icon_batch(need, dock_hwnd, size_px);
        }
    }

    fn enqueue_icon_batch(
        &mut self,
        batch: Vec<(String, String, String)>,
        dock_hwnd: HWND,
        size_px: u32,
    ) {
        {
            let mut q = self.queue.lock().unwrap_or_else(|p| p.into_inner());
            for item in batch {
                if self.pending_keys.insert(item.0.clone()) {
                    q.push(item);
                }
            }
        }
        if self
            .worker_running
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            let queue = Arc::clone(&self.queue);
            let running = Arc::clone(&self.worker_running);
            let active = Arc::clone(&self.active);
            let tx = self.tx.clone();
            let hwnd_val = dock_hwnd.0 as usize;
            let sz = size_px.clamp(64, 128);
            std::thread::spawn(move || {
                let cache = data_dir().join("cache").join("icons");
                loop {
                    let next = {
                        let mut q = queue.lock().unwrap_or_else(|p| p.into_inner());
                        if !active.load(Ordering::Acquire) || q.is_empty() {
                            running.store(false, Ordering::Release);
                            None
                        } else {
                            Some(q.remove(0))
                        }
                    };
                    let Some((key, target, args)) = next else {
                        break;
                    };
                    let res = icon_extract::extract_icon_to_png(&target, &args, &cache, sz);
                    if !active.load(Ordering::Acquire) {
                        continue;
                    }
                    let _ = tx.send((key, res));
                    if hwnd_val != 0 {
                        unsafe {
                            let _ = PostMessageW(
                                Some(HWND(hwnd_val as *mut c_void)),
                                WM_APP_LAUNCHPAD_ICON,
                                WPARAM(0),
                                LPARAM(0),
                            );
                        }
                    }
                }
            });
        }
    }
}

#[derive(Clone)]
struct ChipGeom {
    cat_index: Option<usize>, // None = "Todas"
    label: String,
    color_rgb: (u8, u8, u8),
    rect: D2D_RECT_F,
}

struct LaunchpadPopup {
    hwnd: HWND,
    dock_hwnd: HWND,
    gfx: *const GfxContext,
    config_path: PathBuf,
    mode: LaunchpadMode,
    surface: WindowSurface,
    brush: ID2D1SolidColorBrush,
    stroke: ID2D1StrokeStyle,
    search_fmt: IDWriteTextFormat,
    chip_fmt: IDWriteTextFormat,
    label_fmt: IDWriteTextFormat,
    badge_fmt: IDWriteTextFormat,
    index_fmt: IDWriteTextFormat,
    width: i32,
    height: i32,
    dpi: f32,
    opacity: f32,
    icon_sz: f32,
    label_sz: f32,
    label_rgb: (u8, u8, u8),
    all_apps: Vec<CatalogApp>,
    categories: Vec<LaunchpadCategory>,
    active_cat: Option<usize>,
    filtered: Vec<CatalogApp>,
    query: String,
    scroll_y: f32,
    selected_card: Option<usize>,
    hovered_card: Option<usize>,
    hovered_chip: Option<usize>,
    hover_close: bool,
    caret_visible: bool,
    in_context_menu: bool,
    bitmaps: HashMap<String, ID2D1Bitmap1>,
    chips: Vec<ChipGeom>,
}

impl Drop for LaunchpadPopup {
    fn drop(&mut self) {
        if !self.hwnd.0.is_null() {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_CARET_ID);
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

impl LaunchpadPopup {
    #[allow(clippy::too_many_arguments)]
    fn create(
        gfx: &GfxContext,
        dock_hwnd: HWND,
        config_path: PathBuf,
        mode: LaunchpadMode,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        dpi: f32,
        opacity: f32,
        icon_sz: f32,
        label_sz: f32,
        label_rgb: (u8, u8, u8),
        all_apps: Vec<CatalogApp>,
        categories: Vec<LaunchpadCategory>,
        bitmaps: &HashMap<String, ID2D1Bitmap1>,
    ) -> Result<Box<Self>, String> {
        ensure_launchpad_class()?;
        let hinst =
            unsafe { GetModuleHandleW(None) }.map_err(|e| format!("GetModuleHandleW: {e}"))?;
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP,
                LAUNCHPAD_CLASS,
                w!("Alioth Launchpad"),
                WS_POPUP,
                x,
                y,
                width,
                height,
                None,
                None,
                Some(hinst.into()),
                None,
            )
        }
        .map_err(|e| format!("CreateWindowExW(launchpad): {e}"))?;

        let surface = gfx.create_window_surface(hwnd, width as u32, height as u32)?;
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
        .map_err(|e| format!("CreateSolidColorBrush(launchpad): {e}"))?;
        let stroke = gfx.create_round_stroke_style()?;
        let search_fmt = gfx.create_text_format("Segoe UI", 15.0 * dpi, false, false)?;
        let chip_fmt = gfx.create_text_format("Segoe UI", 12.5 * dpi, true, false)?;
        let label_fmt = gfx.create_text_format("Segoe UI", label_sz, false, false)?;
        let badge_fmt = gfx.create_text_format(
            "Segoe UI",
            (icon_sz * 0.42).clamp(18.0 * dpi, 48.0 * dpi),
            true,
            false,
        )?;
        let index_fmt = gfx.create_text_format("Segoe UI", 10.5 * dpi, true, false)?;

        unsafe {
            let _ = search_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let _ = search_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = search_fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);

            let _ = chip_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = chip_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = chip_fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);

            let _ = label_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = label_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
            let _ = label_fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);

            for fmt in [&badge_fmt, &index_fmt] {
                let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
                let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            }
        }

        let mut popup = Box::new(Self {
            hwnd,
            dock_hwnd,
            gfx: gfx as *const GfxContext,
            config_path,
            mode,
            surface,
            brush,
            stroke,
            search_fmt,
            chip_fmt,
            label_fmt,
            badge_fmt,
            index_fmt,
            width,
            height,
            dpi,
            opacity,
            icon_sz,
            label_sz,
            label_rgb,
            all_apps: all_apps.clone(),
            categories,
            active_cat: None,
            filtered: all_apps,
            query: String::new(),
            scroll_y: 0.0,
            selected_card: None,
            hovered_card: None,
            hovered_chip: None,
            hover_close: false,
            caret_visible: true,
            in_context_menu: false,
            bitmaps: bitmaps.clone(),
            chips: Vec::new(),
        });
        popup.rebuild_chips();

        let ptr = (&mut *popup as *mut Self) as isize;
        if mode == LaunchpadMode::Drawer {
            crate::surface::set_native_blur(
                hwnd,
                true,
                Some((width, height, (24.0 * dpi).round() as i32)),
            );
        }
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr);
            let _ = SetTimer(Some(hwnd), TIMER_CARET_ID, 530, None);
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
            let _ = SetFocus(Some(hwnd));
        }
        Ok(popup)
    }

    fn search_rect(&self) -> D2D_RECT_F {
        let d = self.dpi;
        let pill_w = (self.width as f32 * 0.44).clamp(280.0 * d, 480.0 * d);
        let left = (self.width as f32 - pill_w) * 0.5;
        let top = if self.mode == LaunchpadMode::Fullscreen {
            34.0 * d
        } else {
            20.0 * d
        };
        D2D_RECT_F {
            left,
            top,
            right: left + pill_w,
            bottom: top + 42.0 * d,
        }
    }

    fn close_rect(&self) -> D2D_RECT_F {
        let d = self.dpi;
        let top = if self.mode == LaunchpadMode::Fullscreen {
            36.0 * d
        } else {
            22.0 * d
        };
        D2D_RECT_F {
            left: self.width as f32 - 52.0 * d,
            top,
            right: self.width as f32 - 18.0 * d,
            bottom: top + 34.0 * d,
        }
    }

    fn rebuild_chips(&mut self) {
        self.chips.clear();
        let d = self.dpi;
        let sr = self.search_rect();
        let chip_y = sr.bottom + 14.0 * d;
        let chip_h = 28.0 * d;
        type ChipEntry = (Option<usize>, String, (u8, u8, u8));
        let mut entries: Vec<ChipEntry> = vec![(None, "Todas".to_string(), (96, 165, 250))];
        for (idx, cat) in self.categories.iter().enumerate() {
            entries.push((Some(idx), cat.label.clone(), parse_hex_rgb(&cat.color)));
        }
        let widths: Vec<f32> = entries
            .iter()
            .map(|(_, label, _)| {
                (label.chars().count() as f32 * 7.6 * d + 26.0 * d).clamp(64.0 * d, 220.0 * d)
            })
            .collect();
        let gap = 8.0 * d;
        let max_row_w = self.width as f32 - 72.0 * d;
        let total_w: f32 =
            widths.iter().sum::<f32>() + gap * (widths.len().saturating_sub(1) as f32);
        let mut x = if total_w <= max_row_w {
            (self.width as f32 - total_w) * 0.5
        } else {
            36.0 * d
        };
        for ((cat_idx, label, rgb), w) in entries.into_iter().zip(widths) {
            if x + w > self.width as f32 - 28.0 * d {
                break;
            }
            self.chips.push(ChipGeom {
                cat_index: cat_idx,
                label,
                color_rgb: rgb,
                rect: D2D_RECT_F {
                    left: x,
                    top: chip_y,
                    right: x + w,
                    bottom: chip_y + chip_h,
                },
            });
            x += w + gap;
        }
    }

    fn header_bottom(&self) -> f32 {
        let d = self.dpi;
        self.chips
            .first()
            .map(|c| c.rect.bottom + 14.0 * d)
            .unwrap_or_else(|| self.search_rect().bottom + 24.0 * d)
    }

    fn grid_metrics(&self) -> (D2D_RECT_F, usize, f32, f32, f32, f32) {
        let d = self.dpi;
        let side_pad = if self.mode == LaunchpadMode::Fullscreen {
            ((self.width as f32) * 0.08).clamp(40.0 * d, 140.0 * d)
        } else {
            28.0 * d
        };
        let top = self.header_bottom();
        let bottom = self.height as f32 - 18.0 * d;
        let has_index = self.filtered.len() >= 12;
        let right = self.width as f32 - side_pad - if has_index { 28.0 * d } else { 0.0 };
        let grid_rect = D2D_RECT_F {
            left: side_pad,
            top,
            right: right.max(side_pad + 200.0 * d),
            bottom: bottom.max(top + 120.0 * d),
        };
        let avail_w = grid_rect.right - grid_rect.left;
        let cell_w = (self.icon_sz + 56.0 * d).clamp(108.0 * d, 210.0 * d);
        let cell_h = self.icon_sz + self.label_sz * 2.8 + 28.0 * d;
        let cols = (avail_w / cell_w).floor().max(2.0) as usize;
        let total_grid_w = cols as f32 * cell_w;
        let origin_x = grid_rect.left + ((avail_w - total_grid_w) * 0.5).max(0.0);
        let rows = self.filtered.len().div_ceil(cols);
        let content_h = (rows as f32) * cell_h + 16.0 * d;
        let view_h = grid_rect.bottom - grid_rect.top;
        let max_scroll = (content_h - view_h).max(0.0);
        (grid_rect, cols, cell_w, cell_h, origin_x, max_scroll)
    }

    fn index_bar_rect(&self) -> Option<D2D_RECT_F> {
        if self.filtered.len() < 12 {
            return None;
        }
        let d = self.dpi;
        let (grid, ..) = self.grid_metrics();
        Some(D2D_RECT_F {
            left: self.width as f32 - 34.0 * d,
            top: grid.top + 8.0 * d,
            right: self.width as f32 - 10.0 * d,
            bottom: grid.bottom - 8.0 * d,
        })
    }

    fn ensure_card_visible(&mut self, idx: usize) {
        let (grid, cols, _, cell_h, _, max_scroll) = self.grid_metrics();
        let row = idx / cols;
        let y_top = (row as f32) * cell_h;
        let y_bot = y_top + cell_h;
        let view_h = grid.bottom - grid.top;
        if y_top < self.scroll_y {
            self.scroll_y = y_top.clamp(0.0, max_scroll);
        } else if y_bot > self.scroll_y + view_h {
            self.scroll_y = (y_bot - view_h).clamp(0.0, max_scroll);
        }
    }

    fn rebuild_filter(&mut self) {
        let q = self.query.trim().to_ascii_lowercase();
        let cat = self.active_cat.and_then(|i| self.categories.get(i));
        self.filtered = self
            .all_apps
            .iter()
            .filter(|app| {
                if let Some(c) = cat {
                    if !app_matches_category(app, c) {
                        return false;
                    }
                }
                q.is_empty() || app.name.to_ascii_lowercase().contains(&q)
            })
            .cloned()
            .collect();
        self.scroll_y = 0.0;
        self.hovered_card = None;
        self.selected_card = if self.filtered.is_empty() {
            None
        } else {
            Some(0)
        };
        if !self.dock_hwnd.0.is_null() {
            unsafe {
                let _ = PostMessageW(
                    Some(self.dock_hwnd),
                    WM_APP_LAUNCHPAD_ICON,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
        let _ = self.render();
    }

    fn jump_to_letter(&mut self, letter: char) {
        let (grid, cols, _, cell_h, _, max_scroll) = self.grid_metrics();
        let target_idx = self.filtered.iter().position(|app| {
            let first = app
                .name
                .chars()
                .next()
                .map(|c| c.to_ascii_uppercase())
                .unwrap_or('#');
            if letter == '#' {
                !first.is_ascii_alphabetic()
            } else {
                first == letter
            }
        });
        if let Some(idx) = target_idx {
            let row = idx / cols;
            let _ = grid;
            self.scroll_y = ((row as f32) * cell_h).clamp(0.0, max_scroll);
            if !self.dock_hwnd.0.is_null() {
                unsafe {
                    let _ = PostMessageW(
                        Some(self.dock_hwnd),
                        WM_APP_LAUNCHPAD_ICON,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            }
            let _ = self.render();
        }
    }

    fn card_at(&self, x: f32, y: f32) -> Option<usize> {
        let (grid, cols, cell_w, cell_h, origin_x, _) = self.grid_metrics();
        if x < grid.left || x > grid.right || y < grid.top || y > grid.bottom {
            return None;
        }
        let col = ((x - origin_x) / cell_w).floor() as isize;
        let row = ((y - grid.top + self.scroll_y) / cell_h).floor() as isize;
        if col < 0 || col >= cols as isize || row < 0 {
            return None;
        }
        let idx = (row as usize) * cols + (col as usize);
        if idx < self.filtered.len() {
            Some(idx)
        } else {
            None
        }
    }

    fn collect_missing_keys(
        &self,
        bitmaps: &HashMap<String, ID2D1Bitmap1>,
        failed: &HashSet<String>,
        pending: &HashSet<String>,
    ) -> Vec<(String, String, String)> {
        let (grid, cols, _cell_w, cell_h, _origin_x, _) = self.grid_metrics();
        let mut out = Vec::new();
        for (idx, app) in self.filtered.iter().enumerate() {
            let row = idx / cols;
            let y1 = grid.top + (row as f32) * cell_h - self.scroll_y;
            let y2 = y1 + cell_h;
            if y2 < grid.top - cell_h || y1 > grid.bottom + cell_h {
                continue;
            }
            let key = app_icon_key(&app.target, &app.args);
            if !bitmaps.contains_key(&key) && !failed.contains(&key) && !pending.contains(&key) {
                out.push((key, app.target.clone(), app.args.clone()));
                if out.len() >= 40 {
                    break;
                }
            }
        }
        out
    }

    fn launch_idx(&mut self, idx: usize, run_as_admin: bool) {
        let Some(app) = self.filtered.get(idx).cloned() else {
            return;
        };
        let mut noop = |_m: &str| {};
        let verb = if run_as_admin { "runas" } else { "open" };
        let _ = shell_exec(verb, &app.target, &app.args, &app.name, &mut noop);
        self.request_close();
    }

    fn open_card_menu(&mut self, idx: usize, pt: POINT) {
        let Some(app) = self.filtered.get(idx).cloned() else {
            return;
        };
        let already = Config::load(&self.config_path)
            .map(|c| app_in_dock(&c, &app.target, &app.args))
            .unwrap_or(false);
        let can_open_loc = !app.args.to_ascii_lowercase().starts_with("shell:")
            && !app.target.to_ascii_lowercase().starts_with("shell:");

        let mut entries = vec![
            MenuEntry::action(1, "Abrir"),
            MenuEntry::action(2, "Ejecutar como administrador"),
        ];
        if can_open_loc {
            entries.push(MenuEntry::action(3, "Abrir ubicación del archivo"));
        }
        entries.push(MenuEntry::separator());
        entries.push(MenuEntry::checked(
            4,
            if already {
                "Ya está en la Dockbar"
            } else {
                "Agregar a la Dockbar"
            },
            already,
        ));

        self.in_context_menu = true;
        let picked = unsafe { show_context_menu(&*self.gfx, self.hwnd, pt, &entries, 0.86) };
        self.in_context_menu = false;
        unsafe {
            let _ = SetForegroundWindow(self.hwnd);
            let _ = SetFocus(Some(self.hwnd));
        }

        let mut noop = |_m: &str| {};
        match picked {
            Some(1) => self.launch_idx(idx, false),
            Some(2) => self.launch_idx(idx, true),
            Some(3) => {
                open_file_location(&app.target, &mut noop);
                self.request_close();
            }
            Some(4) if !already => {
                let _ = add_app_to_dock(
                    &self.config_path,
                    &app.name,
                    &app.target,
                    &app.args,
                    &app.icon_src,
                    self.dock_hwnd,
                );
            }
            _ => {}
        }
    }

    fn request_close(&self) {
        if !self.dock_hwnd.0.is_null() {
            unsafe {
                let _ = PostMessageW(
                    Some(self.dock_hwnd),
                    WM_APP_LAUNCHPAD_CLOSE,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }

    fn render(&self) -> Result<(), String> {
        self.surface.begin_draw();
        let ctx = &self.surface.d2d_ctx;
        let w = self.width as f32;
        let h = self.height as f32;
        let d = self.dpi;
        let bg_alpha = (self.opacity * 255.0).round().clamp(90.0, 250.0) as u8;

        match self.mode {
            LaunchpadMode::Fullscreen => {
                set_rgba(&self.brush, 10, 14, 24, bg_alpha);
                let full = D2D_RECT_F {
                    left: 0.0,
                    top: 0.0,
                    right: w,
                    bottom: h,
                };
                unsafe {
                    ctx.FillRectangle(&full, &self.brush);
                }
            }
            LaunchpadMode::Drawer => {
                let panel = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: 1.0,
                        top: 1.0,
                        right: w - 1.0,
                        bottom: h - 1.0,
                    },
                    radiusX: 24.0 * d,
                    radiusY: 24.0 * d,
                };
                set_rgba(&self.brush, 16, 20, 32, bg_alpha);
                unsafe {
                    ctx.FillRoundedRectangle(&panel, &self.brush);
                }
                set_rgba(&self.brush, 255, 255, 255, 48);
                unsafe {
                    ctx.DrawRoundedRectangle(&panel, &self.brush, 1.0 * d, Some(&self.stroke));
                }
            }
        }

        // Zona 1: Barra de búsqueda y chips
        let sr = self.search_rect();
        let search_pill = D2D1_ROUNDED_RECT {
            rect: sr,
            radiusX: 21.0 * d,
            radiusY: 21.0 * d,
        };
        set_rgba(&self.brush, 255, 255, 255, 22);
        unsafe {
            ctx.FillRoundedRectangle(&search_pill, &self.brush);
        }
        set_rgba(&self.brush, 255, 255, 255, 48);
        unsafe {
            ctx.DrawRoundedRectangle(&search_pill, &self.brush, 1.0 * d, None);
        }

        let lx = sr.left + 20.0 * d;
        let ly = (sr.top + sr.bottom) * 0.5;
        set_rgba(&self.brush, 148, 163, 184, 220);
        unsafe {
            ctx.DrawEllipse(
                &D2D1_ELLIPSE {
                    point: Vector2 {
                        x: lx - 1.5 * d,
                        y: ly - 1.5 * d,
                    },
                    radiusX: 6.0 * d,
                    radiusY: 6.0 * d,
                },
                &self.brush,
                1.8 * d,
                None,
            );
            ctx.DrawLine(
                Vector2 {
                    x: lx + 3.0 * d,
                    y: ly + 3.0 * d,
                },
                Vector2 {
                    x: lx + 7.5 * d,
                    y: ly + 7.5 * d,
                },
                &self.brush,
                2.0 * d,
                Some(&self.stroke),
            );
        }

        let s_text_rect = D2D_RECT_F {
            left: sr.left + 38.0 * d,
            top: sr.top,
            right: sr.right - 16.0 * d,
            bottom: sr.bottom,
        };
        if self.query.is_empty() {
            set_rgba(&self.brush, 148, 163, 184, 175);
            let ph: Vec<u16> = "Buscar aplicaciones...".encode_utf16().collect();
            unsafe {
                ctx.DrawText(
                    &ph,
                    &self.search_fmt,
                    &s_text_rect,
                    &self.brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        } else {
            set_rgba(&self.brush, 248, 250, 252, 245);
            let txt = if self.caret_visible {
                format!("{}|", self.query)
            } else {
                self.query.clone()
            };
            let u16s: Vec<u16> = txt.encode_utf16().collect();
            unsafe {
                ctx.DrawText(
                    &u16s,
                    &self.search_fmt,
                    &s_text_rect,
                    &self.brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }

        // Botón cerrar ×
        let cr = self.close_rect();
        if self.hover_close {
            set_rgba(&self.brush, 255, 255, 255, 34);
            let pill = D2D1_ROUNDED_RECT {
                rect: cr,
                radiusX: 12.0 * d,
                radiusY: 12.0 * d,
            };
            unsafe {
                ctx.FillRoundedRectangle(&pill, &self.brush);
            }
        }
        set_rgba(&self.brush, 226, 232, 240, 220);
        let x_txt: Vec<u16> = "✕".encode_utf16().collect();
        unsafe {
            ctx.DrawText(
                &x_txt,
                &self.chip_fmt,
                &cr,
                &self.brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }

        // Chips de categoría
        for (i, chip) in self.chips.iter().enumerate() {
            let active = self.active_cat == chip.cat_index;
            let hovered = self.hovered_chip == Some(i);
            let pill = D2D1_ROUNDED_RECT {
                rect: chip.rect,
                radiusX: 14.0 * d,
                radiusY: 14.0 * d,
            };
            let (r, g, b) = chip.color_rgb;
            if active {
                set_rgba(&self.brush, r, g, b, 175);
                unsafe {
                    ctx.FillRoundedRectangle(&pill, &self.brush);
                }
                set_rgba(&self.brush, 255, 255, 255, 140);
                unsafe {
                    ctx.DrawRoundedRectangle(&pill, &self.brush, 1.0 * d, None);
                }
            } else {
                set_rgba(&self.brush, 255, 255, 255, if hovered { 34 } else { 18 });
                unsafe {
                    ctx.FillRoundedRectangle(&pill, &self.brush);
                }
            }
            set_rgba(&self.brush, 248, 250, 252, if active { 255 } else { 215 });
            let u16s: Vec<u16> = chip.label.encode_utf16().collect();
            unsafe {
                ctx.DrawText(
                    &u16s,
                    &self.chip_fmt,
                    &chip.rect,
                    &self.brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }

        // Zona 2: Cuadrícula con clip estricto
        let (grid, cols, cell_w, cell_h, origin_x, _) = self.grid_metrics();
        unsafe {
            ctx.PushAxisAlignedClip(&grid, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        }
        for (idx, app) in self.filtered.iter().enumerate() {
            let col = idx % cols;
            let row = idx / cols;
            let x1 = origin_x + (col as f32) * cell_w;
            let y1 = grid.top + (row as f32) * cell_h - self.scroll_y;
            let y2 = y1 + cell_h;
            if y2 < grid.top || y1 > grid.bottom {
                continue;
            }
            let card_rect = D2D_RECT_F {
                left: x1 + 6.0 * d,
                top: y1 + 4.0 * d,
                right: x1 + cell_w - 6.0 * d,
                bottom: y2 - 4.0 * d,
            };
            let is_selected = self.selected_card == Some(idx);
            if self.hovered_card == Some(idx) || is_selected {
                let rr = D2D1_ROUNDED_RECT {
                    rect: card_rect,
                    radiusX: 16.0 * d,
                    radiusY: 16.0 * d,
                };
                set_rgba(
                    &self.brush,
                    255,
                    255,
                    255,
                    if is_selected { 36 } else { 26 },
                );
                unsafe {
                    ctx.FillRoundedRectangle(&rr, &self.brush);
                }
                set_rgba(
                    &self.brush,
                    96,
                    165,
                    250,
                    if is_selected { 175 } else { 115 },
                );
                unsafe {
                    ctx.DrawRoundedRectangle(&rr, &self.brush, 1.2 * d, None);
                }
            }

            let icon_left = x1 + (cell_w - self.icon_sz) * 0.5;
            let icon_top = y1 + 12.0 * d;
            let icon_rect = D2D_RECT_F {
                left: icon_left,
                top: icon_top,
                right: icon_left + self.icon_sz,
                bottom: icon_top + self.icon_sz,
            };
            let key = app_icon_key(&app.target, &app.args);
            if let Some(bmp) = self.bitmaps.get(&key) {
                unsafe {
                    ctx.DrawBitmap(
                        bmp,
                        Some(&icon_rect),
                        1.0,
                        D2D1_INTERPOLATION_MODE_MULTI_SAMPLE_LINEAR,
                        None,
                        None,
                    );
                }
            } else {
                let rr = D2D1_ROUNDED_RECT {
                    rect: icon_rect,
                    radiusX: 16.0 * d,
                    radiusY: 16.0 * d,
                };
                set_rgba(&self.brush, 51, 65, 85, 195);
                unsafe {
                    ctx.FillRoundedRectangle(&rr, &self.brush);
                }
                let ch = app
                    .name
                    .chars()
                    .next()
                    .unwrap_or('A')
                    .to_uppercase()
                    .to_string();
                set_rgba(&self.brush, 241, 245, 249, 235);
                let u16s: Vec<u16> = ch.encode_utf16().collect();
                unsafe {
                    ctx.DrawText(
                        &u16s,
                        &self.badge_fmt,
                        &icon_rect,
                        &self.brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }

            let lbl_rect = D2D_RECT_F {
                left: x1 + 8.0 * d,
                top: icon_rect.bottom + 8.0 * d,
                right: x1 + cell_w - 8.0 * d,
                bottom: y2 - 6.0 * d,
            };
            let (lr, lg, lb) = self.label_rgb;
            set_rgba(&self.brush, lr, lg, lb, 240);
            let lbl_u16: Vec<u16> = app.name.encode_utf16().collect();
            unsafe {
                ctx.DrawText(
                    &lbl_u16,
                    &self.label_fmt,
                    &lbl_rect,
                    &self.brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }
        unsafe {
            ctx.PopAxisAlignedClip();
        }

        // Zona 3: Barra alfabética A-Z
        if let Some(ir) = self.index_bar_rect() {
            let count = INDEX_LETTERS.len() as f32;
            let step = (ir.bottom - ir.top) / count;
            set_rgba(&self.brush, 148, 163, 184, 190);
            for (i, ch) in INDEX_LETTERS.chars().enumerate() {
                let r = D2D_RECT_F {
                    left: ir.left,
                    top: ir.top + (i as f32) * step,
                    right: ir.right,
                    bottom: ir.top + ((i + 1) as f32) * step,
                };
                let s = ch.to_string();
                let u16s: Vec<u16> = s.encode_utf16().collect();
                unsafe {
                    ctx.DrawText(
                        &u16s,
                        &self.index_fmt,
                        &r,
                        &self.brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }
        }

        let _ = self.surface.end_draw_and_present()?;
        Ok(())
    }
}

fn ensure_launchpad_class() -> Result<(), String> {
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
                lpfnWndProc: Some(launchpad_wndproc),
                hInstance: hinst.into(),
                hIcon: HICON::default(),
                hCursor: cursor,
                lpszClassName: LAUNCHPAD_CLASS,
                ..Default::default()
            };
            let atom = unsafe { RegisterClassExW(&wc) };
            if atom == 0 {
                return Err("RegisterClassExW(AliothLaunchpadWnd) falló".to_string());
            }
            Ok(())
        })
        .clone()
}

fn pt_in_rect(x: f32, y: f32, r: D2D_RECT_F) -> bool {
    x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
}

unsafe extern "system" fn launchpad_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut LaunchpadPopup;
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let st = unsafe { &mut *ptr };

    match msg {
        WM_PAINT => {
            let _ = unsafe { ValidateRect(Some(hwnd), None) };
            let _ = st.render();
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_CARET_ID {
                st.caret_visible = !st.caret_visible;
                let _ = st.render();
            }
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
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let hov_close = pt_in_rect(x, y, st.close_rect());
            let hov_chip = st.chips.iter().position(|c| pt_in_rect(x, y, c.rect));
            let hov_card = st.card_at(x, y);
            if hov_close != st.hover_close
                || hov_chip != st.hovered_chip
                || hov_card != st.hovered_card
            {
                st.hover_close = hov_close;
                st.hovered_chip = hov_chip;
                st.hovered_card = hov_card;
                let _ = st.render();
            }
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_MOUSELEAVE => {
            if st.hover_close || st.hovered_chip.is_some() || st.hovered_card.is_some() {
                st.hover_close = false;
                st.hovered_chip = None;
                st.hovered_card = None;
                let _ = st.render();
            }
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) as u16) as i16 as f32;
            let (_, _, _, _, _, max_scroll) = st.grid_metrics();
            let new_scroll =
                (st.scroll_y - (delta / 120.0) * (76.0 * st.dpi)).clamp(0.0, max_scroll);
            if (new_scroll - st.scroll_y).abs() > 0.5 {
                st.scroll_y = new_scroll;
                if !st.dock_hwnd.0.is_null() {
                    unsafe {
                        let _ = PostMessageW(
                            Some(st.dock_hwnd),
                            WM_APP_LAUNCHPAD_ICON,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                }
                let _ = st.render();
            }
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            if pt_in_rect(x, y, st.close_rect()) {
                st.request_close();
                return windows::Win32::Foundation::LRESULT(0);
            }
            if let Some(ci) = st.chips.iter().position(|c| pt_in_rect(x, y, c.rect)) {
                st.active_cat = st.chips[ci].cat_index;
                st.rebuild_filter();
                return windows::Win32::Foundation::LRESULT(0);
            }
            if let Some(ir) = st.index_bar_rect() {
                if pt_in_rect(x, y, ir) {
                    let count = INDEX_LETTERS.len() as f32;
                    let idx = (((y - ir.top) / (ir.bottom - ir.top)) * count)
                        .floor()
                        .clamp(0.0, count - 1.0) as usize;
                    if let Some(ch) = INDEX_LETTERS.chars().nth(idx) {
                        st.jump_to_letter(ch);
                    }
                    return windows::Win32::Foundation::LRESULT(0);
                }
            }
            if let Some(idx) = st.card_at(x, y) {
                st.launch_idx(idx, false);
                return windows::Win32::Foundation::LRESULT(0);
            }
            if !pt_in_rect(x, y, st.search_rect()) && st.mode == LaunchpadMode::Fullscreen {
                st.request_close();
            }
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_RBUTTONUP => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            if let Some(idx) = st.card_at(x, y) {
                let mut pt = POINT::default();
                let _ = unsafe { GetCursorPos(&mut pt) };
                st.open_card_menu(idx, pt);
            }
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            let ctrl = unsafe { GetKeyState(i32::from(VK_CONTROL.0)) } < 0;
            if vk == VK_ESCAPE.0 {
                st.request_close();
            } else if vk == VK_RETURN.0 {
                if !st.filtered.is_empty() {
                    let target_idx = st
                        .selected_card
                        .filter(|&i| i < st.filtered.len())
                        .unwrap_or(0);
                    st.launch_idx(target_idx, false);
                }
            } else if matches!(vk, x if x == VK_LEFT.0 || x == VK_RIGHT.0 || x == VK_UP.0 || x == VK_DOWN.0)
            {
                if !st.filtered.is_empty() {
                    let (_, cols, ..) = st.grid_metrics();
                    let len = st.filtered.len();
                    let cur = st.selected_card.unwrap_or(0).min(len - 1);
                    let next = if vk == VK_RIGHT.0 {
                        (cur + 1).min(len - 1)
                    } else if vk == VK_LEFT.0 {
                        cur.saturating_sub(1)
                    } else if vk == VK_DOWN.0 {
                        (cur + cols).min(len - 1)
                    } else {
                        cur.saturating_sub(cols)
                    };
                    st.selected_card = Some(next);
                    st.ensure_card_visible(next);
                    if !st.dock_hwnd.0.is_null() {
                        unsafe {
                            let _ = PostMessageW(
                                Some(st.dock_hwnd),
                                WM_APP_LAUNCHPAD_ICON,
                                WPARAM(0),
                                LPARAM(0),
                            );
                        }
                    }
                    let _ = st.render();
                }
            } else if vk == VK_BACK.0 {
                if ctrl {
                    st.query.clear();
                } else {
                    st.query.pop();
                }
                st.rebuild_filter();
            } else if vk == VK_DELETE.0 || (ctrl && vk == b'A' as u16) {
                st.query.clear();
                st.rebuild_filter();
            } else if ctrl && vk == VK_V.0 {
                if let Some(clip) = paste_text_from_clipboard() {
                    let clean = clip.replace(['\r', '\n'], " ");
                    st.query.push_str(clean.trim());
                    st.rebuild_filter();
                }
            }
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_CHAR => {
            let code = wparam.0 as u32;
            if let Some(ch) = char::from_u32(code) {
                if ch >= ' ' && code != 0x7F {
                    st.query.push(ch);
                    st.rebuild_filter();
                }
            }
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) == 0 && !st.in_context_menu {
                st.request_close();
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
