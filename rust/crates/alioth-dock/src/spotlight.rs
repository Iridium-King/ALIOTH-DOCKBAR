use crate::app_catalog::{
    add_app_to_dock, app_in_dock, copy_text_to_clipboard, eval_quick_calc,
    paste_text_from_clipboard, search_catalog, CatalogApp,
};
use crate::effects::set_rgba;
use crate::gfx::{GfxContext, WindowSurface};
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
use std::time::Instant;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap1, ID2D1SolidColorBrush, ID2D1StrokeStyle, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_INTERPOLATION_MODE_MULTI_SAMPLE_LINEAR, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteTextFormat, DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, ValidateRect, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::Graphics::Imaging::{CLSID_WICImagingFactory, IWICImagingFactory};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, SetFocus, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_BACK, VK_CONTROL,
    VK_DELETE, VK_DOWN, VK_ESCAPE, VK_RETURN, VK_UP, VK_V,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos, GetWindowLongPtrW, KillTimer,
    LoadCursorW, PostMessageW, RegisterClassExW, SetForegroundWindow, SetTimer, SetWindowLongPtrW,
    SetWindowPos, ShowWindow, CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, HICON, IDC_ARROW, SWP_NOMOVE,
    SWP_NOZORDER, SW_SHOW, WM_ACTIVATE, WM_APP, WM_CHAR, WM_KEYDOWN, WM_LBUTTONDOWN, WM_MOUSEMOVE,
    WM_PAINT, WM_RBUTTONUP, WM_TIMER, WNDCLASSEXW, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};
use windows_numerics::Vector2;

pub const WM_APP_SPOTLIGHT_CLOSE: u32 = WM_APP + 30;
pub const WM_APP_SPOTLIGHT_ICON: u32 = WM_APP + 31;

const SPOTLIGHT_CLASS: PCWSTR = w!("AliothSpotlightWnd");
const WM_MOUSELEAVE: u32 = 0x02A3;
const TIMER_CARET_ID: usize = 81;
const HEADER_H: f32 = 60.0;
const MAX_RESULTS: usize = 8;

#[derive(Clone)]
enum SpotlightRow {
    Calc { result: String, expr: String },
    App(CatalogApp),
}

fn app_icon_key(target: &str, args: &str) -> String {
    format!("{}|{}", target.trim().to_ascii_lowercase(), args.trim())
}

pub struct SpotlightController {
    popup: Option<Box<SpotlightPopup>>,
    bitmaps: HashMap<String, ID2D1Bitmap1>,
    failed_keys: HashSet<String>,
    pending_keys: HashSet<String>,
    queue: Arc<Mutex<Vec<(String, String, String)>>>,
    worker_running: Arc<AtomicBool>,
    active: Arc<AtomicBool>,
    rx: mpsc::Receiver<(String, Option<PathBuf>)>,
    tx: mpsc::Sender<(String, Option<PathBuf>)>,
}

impl Default for SpotlightController {
    fn default() -> Self {
        Self::new()
    }
}

impl SpotlightController {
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

    pub fn toggle(
        &mut self,
        gfx: &GfxContext,
        cfg: &Config,
        dock_hwnd: HWND,
        config_path: PathBuf,
        y_offset: i32,
        log: &mut dyn FnMut(&str),
    ) {
        if self.is_open() {
            self.dismiss();
        } else {
            self.open(gfx, cfg, dock_hwnd, config_path, y_offset, log);
        }
    }

    pub fn open(
        &mut self,
        gfx: &GfxContext,
        cfg: &Config,
        dock_hwnd: HWND,
        config_path: PathBuf,
        y_offset: i32,
        log: &mut dyn FnMut(&str),
    ) {
        self.dismiss();
        self.active.store(true, Ordering::Release);
        let dpi = crate::surface::system_dpi_scale();
        let raw_w = cfg
            .get_i64("appearance", "spotlight_width", 660)
            .clamp(500, 1280) as f32;
        let item_h = (cfg
            .get_i64("appearance", "spotlight_item_height", 56)
            .clamp(42, 120) as f32)
            * dpi;
        let icon_sz = (cfg
            .get_i64("appearance", "spotlight_icon_size", 34)
            .clamp(22, 88) as f32)
            * dpi;
        let font_sz = (cfg
            .get_i64("appearance", "spotlight_font_size", 13)
            .clamp(10, 28) as f32)
            * dpi;

        let mut pt = POINT::default();
        let _ = unsafe { GetCursorPos(&mut pt) };
        let hmon = unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST) };
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let _ = unsafe { GetMonitorInfoW(hmon, &mut mi) };
        let work = mi.rcWork;
        let mon_w = (work.right - work.left).max(800);
        let mon_h = (work.bottom - work.top).max(600);
        let width = ((raw_w * dpi).round() as i32).min((mon_w - 48).max(480));
        let x = work.left + (mon_w - width) / 2;
        let y = work.top + ((mon_h as f32) * 0.18).round() as i32 + y_offset;

        let initial_rows = build_rows("", 0);
        let win_h = calc_window_height(initial_rows.len(), item_h, dpi);

        let Ok(popup) = SpotlightPopup::create(
            gfx,
            dock_hwnd,
            config_path,
            x,
            y,
            width,
            win_h,
            dpi,
            item_h,
            icon_sz,
            font_sz,
            initial_rows,
            &self.bitmaps,
        ) else {
            log("[SPOTLIGHT] No se pudo crear ventana Spotlight");
            return;
        };

        self.popup = Some(popup);
        self.request_missing_icons(dock_hwnd, icon_sz as u32);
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
                    let (bmp, _trim) = icons::load_png_bitmap(factory, &gfx.d2d_ctx, &s, 96, log);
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
                p.icon_sz as u32,
            )
        });
        if let Some((need, dock_hwnd, sz)) = missing {
            if !need.is_empty() {
                self.enqueue_icon_batch(need, dock_hwnd, sz);
            }
        }
        if updated {
            if let Some(popup) = self.popup.as_mut() {
                popup.sync_bitmaps(&self.bitmaps);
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
            let sz = size_px.clamp(48, 128);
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
                                WM_APP_SPOTLIGHT_ICON,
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

fn calc_window_height(row_count: usize, item_h: f32, dpi: f32) -> i32 {
    let hdr = HEADER_H * dpi;
    if row_count == 0 {
        hdr.round() as i32
    } else {
        (hdr + 10.0 * dpi + (row_count as f32) * item_h + 10.0 * dpi).round() as i32
    }
}

fn build_rows(query: &str, max_items: usize) -> Vec<SpotlightRow> {
    let limit = if max_items == 0 {
        MAX_RESULTS
    } else {
        max_items
    };
    let mut rows = Vec::new();
    if let Some((result, expr)) = eval_quick_calc(query) {
        rows.push(SpotlightRow::Calc { result, expr });
    }
    let q_trim = query.trim();
    if q_trim.is_empty() {
        for app in search_catalog("", false, limit.min(6)) {
            rows.push(SpotlightRow::App(app));
        }
    } else {
        let remain = limit.saturating_sub(rows.len());
        for app in search_catalog(q_trim, true, remain) {
            rows.push(SpotlightRow::App(app));
        }
    }
    rows
}

struct SpotlightPopup {
    hwnd: HWND,
    dock_hwnd: HWND,
    gfx: *const GfxContext,
    config_path: PathBuf,
    surface: WindowSurface,
    brush: ID2D1SolidColorBrush,
    stroke: ID2D1StrokeStyle,
    query_fmt: IDWriteTextFormat,
    name_fmt: IDWriteTextFormat,
    sub_fmt: IDWriteTextFormat,
    badge_fmt: IDWriteTextFormat,
    width: i32,
    height: i32,
    dpi: f32,
    item_h: f32,
    icon_sz: f32,
    query: String,
    rows: Vec<SpotlightRow>,
    selected: usize,
    hovered: Option<usize>,
    hover_clear: bool,
    caret_visible: bool,
    copied_until: Option<Instant>,
    in_context_menu: bool,
    bitmaps: HashMap<String, ID2D1Bitmap1>,
}

impl Drop for SpotlightPopup {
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

impl SpotlightPopup {
    #[allow(clippy::too_many_arguments)]
    fn create(
        gfx: &GfxContext,
        dock_hwnd: HWND,
        config_path: PathBuf,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        dpi: f32,
        item_h: f32,
        icon_sz: f32,
        font_sz: f32,
        rows: Vec<SpotlightRow>,
        bitmaps: &HashMap<String, ID2D1Bitmap1>,
    ) -> Result<Box<Self>, String> {
        ensure_spotlight_class()?;
        let hinst =
            unsafe { GetModuleHandleW(None) }.map_err(|e| format!("GetModuleHandleW: {e}"))?;
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP,
                SPOTLIGHT_CLASS,
                w!("Alioth Spotlight"),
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
        .map_err(|e| format!("CreateWindowExW(spotlight): {e}"))?;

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
        .map_err(|e| format!("CreateSolidColorBrush(spotlight): {e}"))?;
        let stroke = gfx.create_round_stroke_style()?;
        let query_fmt = gfx.create_text_format(
            "Segoe UI",
            (font_sz + 4.0 * dpi).clamp(15.0 * dpi, 32.0 * dpi),
            false,
            false,
        )?;
        let name_fmt = gfx.create_text_format("Segoe UI", font_sz, true, false)?;
        let sub_fmt = gfx.create_text_format(
            "Segoe UI",
            (font_sz - 2.0 * dpi).max(9.0 * dpi),
            false,
            false,
        )?;
        let badge_fmt = gfx.create_text_format("Segoe UI", font_sz + 3.0 * dpi, true, false)?;
        unsafe {
            for fmt in [&query_fmt, &name_fmt, &sub_fmt] {
                let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
                let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            }
            let _ = badge_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = badge_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        }

        let mut popup = Box::new(Self {
            hwnd,
            dock_hwnd,
            gfx: gfx as *const GfxContext,
            config_path,
            surface,
            brush,
            stroke,
            query_fmt,
            name_fmt,
            sub_fmt,
            badge_fmt,
            width,
            height,
            dpi,
            item_h,
            icon_sz,
            query: String::new(),
            rows,
            selected: 0,
            hovered: None,
            hover_clear: false,
            caret_visible: true,
            copied_until: None,
            in_context_menu: false,
            bitmaps: bitmaps.clone(),
        });

        let ptr = (&mut *popup as *mut Self) as isize;
        let rad_px = (18.0 * dpi).round() as i32;
        crate::surface::set_native_blur(hwnd, true, Some((width, height, rad_px)));
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr);
            let _ = SetTimer(Some(hwnd), TIMER_CARET_ID, 530, None);
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
            let _ = SetFocus(Some(hwnd));
        }
        Ok(popup)
    }

    fn collect_missing_keys(
        &self,
        bitmaps: &HashMap<String, ID2D1Bitmap1>,
        failed: &HashSet<String>,
        pending: &HashSet<String>,
    ) -> Vec<(String, String, String)> {
        let mut out = Vec::new();
        for r in &self.rows {
            if let SpotlightRow::App(app) = r {
                let key = app_icon_key(&app.target, &app.args);
                if !bitmaps.contains_key(&key) && !failed.contains(&key) && !pending.contains(&key)
                {
                    out.push((key, app.target.clone(), app.args.clone()));
                }
            }
        }
        out
    }

    fn sync_bitmaps(&mut self, bitmaps: &HashMap<String, ID2D1Bitmap1>) {
        self.bitmaps = bitmaps.clone();
    }

    fn refresh_query(&mut self) {
        self.rows = build_rows(&self.query, MAX_RESULTS);
        if self.rows.is_empty() || self.selected >= self.rows.len() {
            self.selected = 0;
        }
        self.hovered = None;
        self.caret_visible = true;
        let new_h = calc_window_height(self.rows.len(), self.item_h, self.dpi);
        if new_h != self.height {
            self.height = new_h;
            unsafe {
                let _ = SetWindowPos(
                    self.hwnd,
                    None,
                    0,
                    0,
                    self.width,
                    self.height,
                    SWP_NOMOVE | SWP_NOZORDER,
                );
                let gfx = &*self.gfx;
                let _ = gfx.resize_surface(&self.surface, self.width as u32, self.height as u32);
            }
            let rad_px = (18.0 * self.dpi).round() as i32;
            crate::surface::set_native_blur(
                self.hwnd,
                true,
                Some((self.width, self.height, rad_px)),
            );
        }
        if !self.dock_hwnd.0.is_null() {
            unsafe {
                let _ = PostMessageW(
                    Some(self.dock_hwnd),
                    WM_APP_SPOTLIGHT_ICON,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
        let _ = self.render();
    }

    fn execute_selected(&mut self, run_as_admin: bool) {
        let Some(row) = self.rows.get(self.selected).cloned() else {
            return;
        };
        match row {
            SpotlightRow::Calc { result, .. } => {
                if copy_text_to_clipboard(&result) {
                    self.copied_until =
                        Some(Instant::now() + std::time::Duration::from_millis(1200));
                    let _ = self.render();
                }
            }
            SpotlightRow::App(app) => {
                let mut noop = |_m: &str| {};
                let verb = if run_as_admin { "runas" } else { "open" };
                let _ = shell_exec(verb, &app.target, &app.args, &app.name, &mut noop);
                self.request_close();
            }
        }
    }

    fn request_close(&self) {
        if !self.dock_hwnd.0.is_null() {
            unsafe {
                let _ = PostMessageW(
                    Some(self.dock_hwnd),
                    WM_APP_SPOTLIGHT_CLOSE,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }

    fn header_h(&self) -> f32 {
        HEADER_H * self.dpi
    }

    fn clear_rect(&self) -> D2D_RECT_F {
        let d = self.dpi;
        D2D_RECT_F {
            left: self.width as f32 - 44.0 * d,
            top: 16.0 * d,
            right: self.width as f32 - 16.0 * d,
            bottom: 44.0 * d,
        }
    }

    fn row_at(&self, x: i32, y: i32) -> Option<usize> {
        let pad_x = (10.0 * self.dpi).round() as i32;
        if x < pad_x || x > self.width - pad_x {
            return None;
        }
        let top = self.header_h() + 6.0 * self.dpi;
        let fy = y as f32;
        if fy < top {
            return None;
        }
        let idx = ((fy - top) / self.item_h).floor() as usize;
        if idx < self.rows.len() {
            Some(idx)
        } else {
            None
        }
    }

    fn open_row_context_menu(&mut self, idx: usize, pt: POINT) {
        let Some(SpotlightRow::App(app)) = self.rows.get(idx).cloned() else {
            return;
        };
        self.selected = idx;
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
            Some(1) => self.execute_selected(false),
            Some(2) => self.execute_selected(true),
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

    fn render(&self) -> Result<(), String> {
        self.surface.begin_draw();
        let ctx = &self.surface.d2d_ctx;
        let w = self.width as f32;
        let h = self.height as f32;
        let d = self.dpi;
        let hdr_h = self.header_h();

        let panel = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: 1.0,
                top: 1.0,
                right: w - 1.0,
                bottom: h - 1.0,
            },
            radiusX: 18.0 * d,
            radiusY: 18.0 * d,
        };
        set_rgba(&self.brush, 26, 28, 35, 226);
        unsafe {
            ctx.FillRoundedRectangle(&panel, &self.brush);
        }
        set_rgba(&self.brush, 255, 255, 255, 48);
        unsafe {
            ctx.DrawRoundedRectangle(&panel, &self.brush, 1.0 * d, Some(&self.stroke));
        }

        // Lupa vectorial a la izquierda
        let cx = 32.0 * d;
        let cy = hdr_h * 0.5;
        set_rgba(&self.brush, 148, 163, 184, 230);
        let lens = windows::Win32::Graphics::Direct2D::D2D1_ELLIPSE {
            point: Vector2 {
                x: cx - 2.0 * d,
                y: cy - 2.0 * d,
            },
            radiusX: 7.5 * d,
            radiusY: 7.5 * d,
        };
        unsafe {
            ctx.DrawEllipse(&lens, &self.brush, 2.0 * d, None);
            ctx.DrawLine(
                Vector2 {
                    x: cx + 3.5 * d,
                    y: cy + 3.5 * d,
                },
                Vector2 {
                    x: cx + 9.0 * d,
                    y: cy + 9.0 * d,
                },
                &self.brush,
                2.2 * d,
                Some(&self.stroke),
            );
        }

        // Texto de búsqueda / placeholder
        let right_pad = if self.query.is_empty() {
            20.0 * d
        } else {
            52.0 * d
        };
        let text_rect = D2D_RECT_F {
            left: 54.0 * d,
            top: 8.0 * d,
            right: w - right_pad,
            bottom: hdr_h - 8.0 * d,
        };
        if self.query.is_empty() {
            set_rgba(&self.brush, 148, 163, 184, 155);
            let ph: Vec<u16> = "Buscar apps, archivos o calcular (ej. 24*8)..."
                .encode_utf16()
                .collect();
            unsafe {
                ctx.DrawText(
                    &ph,
                    &self.query_fmt,
                    &text_rect,
                    &self.brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        } else {
            set_rgba(&self.brush, 248, 250, 252, 250);
            let disp = if self.caret_visible {
                format!("{}|", self.query)
            } else {
                self.query.clone()
            };
            let u16s: Vec<u16> = disp.encode_utf16().collect();
            unsafe {
                ctx.DrawText(
                    &u16s,
                    &self.query_fmt,
                    &text_rect,
                    &self.brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
            // Botón limpiar ×
            let cr = self.clear_rect();
            if self.hover_clear {
                set_rgba(&self.brush, 255, 255, 255, 32);
                let pill = D2D1_ROUNDED_RECT {
                    rect: cr,
                    radiusX: 14.0 * d,
                    radiusY: 14.0 * d,
                };
                unsafe {
                    ctx.FillRoundedRectangle(&pill, &self.brush);
                }
            }
            set_rgba(&self.brush, 203, 213, 225, 220);
            let x_txt: Vec<u16> = "×".encode_utf16().collect();
            unsafe {
                ctx.DrawText(
                    &x_txt,
                    &self.badge_fmt,
                    &cr,
                    &self.brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }

        if !self.rows.is_empty() {
            set_rgba(&self.brush, 255, 255, 255, 22);
            unsafe {
                ctx.DrawLine(
                    Vector2 {
                        x: 16.0 * d,
                        y: hdr_h,
                    },
                    Vector2 {
                        x: w - 16.0 * d,
                        y: hdr_h,
                    },
                    &self.brush,
                    1.0 * d,
                    None,
                );
            }
        }

        let copied_active = self
            .copied_until
            .map(|t| Instant::now() < t)
            .unwrap_or(false);

        for (idx, row) in self.rows.iter().enumerate() {
            let y1 = hdr_h + 6.0 * d + (idx as f32) * self.item_h;
            let y2 = y1 + self.item_h;
            let is_sel = idx == self.selected;
            let is_hov = self.hovered == Some(idx);

            if is_sel || is_hov {
                let rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: 10.0 * d,
                        top: y1 + 2.0 * d,
                        right: w - 10.0 * d,
                        bottom: y2 - 2.0 * d,
                    },
                    radiusX: 11.0 * d,
                    radiusY: 11.0 * d,
                };
                if is_sel {
                    set_rgba(&self.brush, 59, 130, 246, 56);
                } else {
                    set_rgba(&self.brush, 255, 255, 255, 20);
                }
                unsafe {
                    ctx.FillRoundedRectangle(&rr, &self.brush);
                }
                if is_sel {
                    set_rgba(&self.brush, 96, 165, 250, 120);
                    unsafe {
                        ctx.DrawRoundedRectangle(&rr, &self.brush, 1.0 * d, None);
                    }
                }
            }

            let icon_left = 20.0 * d;
            let icon_top = y1 + (self.item_h - self.icon_sz) * 0.5;
            let icon_rect = D2D_RECT_F {
                left: icon_left,
                top: icon_top,
                right: icon_left + self.icon_sz,
                bottom: icon_top + self.icon_sz,
            };

            let (title, subtitle) = match row {
                SpotlightRow::Calc { result, expr } => {
                    let badge = D2D1_ROUNDED_RECT {
                        rect: icon_rect,
                        radiusX: 9.0 * d,
                        radiusY: 9.0 * d,
                    };
                    set_rgba(&self.brush, 59, 130, 246, 210);
                    unsafe {
                        ctx.FillRoundedRectangle(&badge, &self.brush);
                    }
                    set_rgba(&self.brush, 255, 255, 255, 250);
                    let eq: Vec<u16> = "=".encode_utf16().collect();
                    unsafe {
                        ctx.DrawText(
                            &eq,
                            &self.badge_fmt,
                            &icon_rect,
                            &self.brush,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
                    }
                    let sub = if copied_active {
                        "¡Copiado al portapapeles!".to_string()
                    } else {
                        format!("Calculadora rápida · {expr} (Enter para copiar)")
                    };
                    (format!("= {result}"), sub)
                }
                SpotlightRow::App(app) => {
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
                        let badge = D2D1_ROUNDED_RECT {
                            rect: icon_rect,
                            radiusX: 8.0 * d,
                            radiusY: 8.0 * d,
                        };
                        set_rgba(&self.brush, 71, 85, 105, 180);
                        unsafe {
                            ctx.FillRoundedRectangle(&badge, &self.brush);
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
                    (app.name.clone(), app.subtitle.clone())
                }
            };

            let tx_left = icon_left + self.icon_sz + 14.0 * d;
            let title_rect = D2D_RECT_F {
                left: tx_left,
                top: y1 + 4.0 * d,
                right: w - 24.0 * d,
                bottom: y1 + self.item_h * 0.56,
            };
            let sub_rect = D2D_RECT_F {
                left: tx_left,
                top: y1 + self.item_h * 0.48,
                right: w - 24.0 * d,
                bottom: y2 - 4.0 * d,
            };

            set_rgba(&self.brush, 248, 250, 252, 245);
            let t_u16: Vec<u16> = title.encode_utf16().collect();
            unsafe {
                ctx.DrawText(
                    &t_u16,
                    &self.name_fmt,
                    &title_rect,
                    &self.brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
            set_rgba(&self.brush, 148, 163, 184, 210);
            let s_u16: Vec<u16> = subtitle.encode_utf16().collect();
            unsafe {
                ctx.DrawText(
                    &s_u16,
                    &self.sub_fmt,
                    &sub_rect,
                    &self.brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }

        let _ = self.surface.end_draw_and_present()?;
        Ok(())
    }
}

fn ensure_spotlight_class() -> Result<(), String> {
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
                lpfnWndProc: Some(spotlight_wndproc),
                hInstance: hinst.into(),
                hIcon: HICON::default(),
                hCursor: cursor,
                lpszClassName: SPOTLIGHT_CLASS,
                ..Default::default()
            };
            let atom = unsafe { RegisterClassExW(&wc) };
            if atom == 0 {
                return Err("RegisterClassExW(AliothSpotlightWnd) falló".to_string());
            }
            Ok(())
        })
        .clone()
}

unsafe extern "system" fn spotlight_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut SpotlightPopup;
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
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let cr = st.clear_rect();
            let hov_clear = !st.query.is_empty()
                && (x as f32) >= cr.left
                && (x as f32) <= cr.right
                && (y as f32) >= cr.top
                && (y as f32) <= cr.bottom;
            let hov = st.row_at(x, y);
            if hov != st.hovered || hov_clear != st.hover_clear {
                st.hovered = hov;
                st.hover_clear = hov_clear;
                if let Some(i) = hov {
                    st.selected = i;
                }
                let _ = st.render();
            }
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_MOUSELEAVE => {
            if st.hovered.is_some() || st.hover_clear {
                st.hovered = None;
                st.hover_clear = false;
                let _ = st.render();
            }
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let cr = st.clear_rect();
            if !st.query.is_empty()
                && (x as f32) >= cr.left
                && (x as f32) <= cr.right
                && (y as f32) >= cr.top
                && (y as f32) <= cr.bottom
            {
                st.query.clear();
                st.refresh_query();
                return windows::Win32::Foundation::LRESULT(0);
            }
            if let Some(idx) = st.row_at(x, y) {
                st.selected = idx;
                st.execute_selected(false);
            }
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_RBUTTONUP => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            if let Some(idx) = st.row_at(x, y) {
                let mut pt = POINT::default();
                let _ = unsafe { GetCursorPos(&mut pt) };
                st.open_row_context_menu(idx, pt);
            }
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            let ctrl = unsafe { GetKeyState(i32::from(VK_CONTROL.0)) } < 0;
            if vk == VK_ESCAPE.0 {
                st.request_close();
            } else if vk == VK_DOWN.0 {
                if !st.rows.is_empty() {
                    st.selected = (st.selected + 1) % st.rows.len();
                    let _ = st.render();
                }
            } else if vk == VK_UP.0 {
                if !st.rows.is_empty() {
                    st.selected = if st.selected == 0 {
                        st.rows.len() - 1
                    } else {
                        st.selected - 1
                    };
                    let _ = st.render();
                }
            } else if vk == VK_RETURN.0 {
                st.execute_selected(false);
            } else if vk == VK_BACK.0 {
                if ctrl {
                    st.query.clear();
                } else {
                    st.query.pop();
                }
                st.refresh_query();
            } else if vk == VK_DELETE.0 {
                st.query.clear();
                st.refresh_query();
            } else if ctrl && vk == VK_V.0 {
                if let Some(clip) = paste_text_from_clipboard() {
                    let clean = clip.replace(['\r', '\n'], " ");
                    st.query.push_str(clean.trim());
                    st.refresh_query();
                }
            } else if ctrl && vk == b'A' as u16 {
                st.query.clear();
                st.refresh_query();
            }
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_CHAR => {
            let code = wparam.0 as u32;
            if let Some(ch) = char::from_u32(code) {
                if ch >= ' ' && code != 0x7F {
                    st.query.push(ch);
                    st.refresh_query();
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
