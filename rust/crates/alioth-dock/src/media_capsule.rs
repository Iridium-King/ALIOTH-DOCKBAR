use crate::effects::set_rgba;
use crate::gfx::{parse_hex_rgb, GfxContext, WindowSurface};
use crate::layout::DockPosition;
use alioth_core::config::Config;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::Duration;
use windows::core::{w, PCWSTR};
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSessionManager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus,
};
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{
    ID2D1SolidColorBrush, ID2D1StrokeStyle, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteTextFormat, DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
    DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, ValidateRect, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{eMultimedia, eRender, IMMDeviceEnumerator, MMDeviceEnumerator};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, TrackMouseEvent, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
    TME_LEAVE, TRACKMOUSEEVENT, VIRTUAL_KEY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetWindowLongPtrW, LoadCursorW, PostMessageW,
    RegisterClassExW, SetWindowLongPtrW, SetWindowPos, ShowWindow, CS_HREDRAW, CS_VREDRAW,
    GWLP_USERDATA, HICON, IDC_ARROW, SWP_NOACTIVATE, SW_HIDE, SW_SHOWNOACTIVATE, WM_APP,
    WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WNDCLASSEXW, WS_EX_NOACTIVATE,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

pub const WM_APP_MEDIA_UPDATE: u32 = WM_APP + 6;
const MEDIA_CLASS: PCWSTR = w!("AliothMediaCapsuleWnd");
const WM_MOUSELEAVE: u32 = 0x02A3;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MediaSnapshot {
    pub has_session: bool,
    pub playing: bool,
    pub title: String,
    pub artist: String,
    pub position_sec: f64,
    pub duration_sec: f64,
    pub volume: f32,
    pub muted: bool,
}

impl MediaSnapshot {
    fn meaningfully_differs(&self, other: &Self) -> bool {
        if self.has_session != other.has_session
            || self.playing != other.playing
            || self.title != other.title
            || self.artist != other.artist
            || self.muted != other.muted
        {
            return true;
        }
        if (self.volume - other.volume).abs() > 0.01 {
            return true;
        }
        if (self.duration_sec - other.duration_sec).abs() > 0.5 {
            return true;
        }
        if self.duration_sec > 0.0 && self.position_sec.floor() != other.position_sec.floor() {
            return true;
        }
        false
    }
}

#[derive(Clone, Copy, Debug)]
enum MediaCmd {
    PlayPause,
    Prev,
    Next,
    Seek(f64),
    ToggleMute,
    AdjustVolume(f32),
}

#[derive(Clone, Debug, PartialEq)]
pub struct MediaCapsuleConfig {
    pub enabled: bool,
    pub auto_hide_idle: bool,
    pub style: String,
    pub btn_pos: String,
    pub btn_style: String,
    pub btn_scale: f32,
    pub scale: f32,
    pub width: i32,
    pub opacity: f32,
    pub offset_y: i32,
    pub bg_color: String,
    pub title_color: String,
    pub font_family: String,
    pub font_size: f32,
}

impl MediaCapsuleConfig {
    pub fn from_config(cfg: &Config) -> Self {
        Self {
            enabled: cfg.get_bool("general", "media_capsule_enabled", false),
            auto_hide_idle: cfg.get_bool("general", "media_capsule_auto_hide_idle", true),
            style: cfg
                .get_str("general", "media_capsule_style", "cristal")
                .trim()
                .to_ascii_lowercase(),
            btn_pos: cfg
                .get_str("general", "media_capsule_btn_pos", "right")
                .trim()
                .to_ascii_lowercase(),
            btn_style: cfg
                .get_str("general", "media_capsule_btn_style", "clasico")
                .trim()
                .to_ascii_lowercase(),
            btn_scale: cfg
                .get_f64("general", "media_capsule_btn_scale", 1.0)
                .clamp(0.6, 1.8) as f32,
            scale: cfg
                .get_f64("general", "media_capsule_scale", 1.0)
                .clamp(0.7, 1.6) as f32,
            width: cfg
                .get_i64("general", "media_capsule_width", 360)
                .clamp(240, 560) as i32,
            opacity: cfg
                .get_f64("general", "media_capsule_opacity", 0.90)
                .clamp(0.35, 1.0) as f32,
            offset_y: cfg
                .get_i64("general", "media_capsule_offset_y", 10)
                .clamp(-40, 80) as i32,
            bg_color: cfg
                .get_str("general", "media_capsule_bg_color", "")
                .trim()
                .to_string(),
            title_color: cfg
                .get_str("general", "media_capsule_title_color", "#f8fafc")
                .trim()
                .to_string(),
            font_family: cfg
                .get_str("general", "media_capsule_font_family", "Segoe UI")
                .trim()
                .to_string(),
            font_size: cfg
                .get_f64("general", "media_capsule_font_size", 11.0)
                .clamp(8.0, 20.0) as f32,
        }
    }
}

struct WorkerHandle {
    stop: Arc<AtomicBool>,
    cmd_tx: Option<mpsc::Sender<MediaCmd>>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for WorkerHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.cmd_tx.take();
        if let Some(h) = self.thread.take() {
            let _ = h.join();
        }
    }
}

pub struct MediaCapsuleController {
    cfg: MediaCapsuleConfig,
    snapshot: Arc<Mutex<MediaSnapshot>>,
    worker: Option<WorkerHandle>,
    window: Option<Box<MediaCapsuleWindow>>,
    dismissed_title: Option<String>,
    cmd_tx_cache: Option<mpsc::Sender<MediaCmd>>,
}

impl Default for MediaCapsuleController {
    fn default() -> Self {
        Self::new()
    }
}

impl MediaCapsuleController {
    pub fn new() -> Self {
        Self {
            cfg: MediaCapsuleConfig {
                enabled: false,
                auto_hide_idle: true,
                style: "cristal".into(),
                btn_pos: "right".into(),
                btn_style: "clasico".into(),
                btn_scale: 1.0,
                scale: 1.0,
                width: 360,
                opacity: 0.90,
                offset_y: 10,
                bg_color: String::new(),
                title_color: "#f8fafc".into(),
                font_family: "Segoe UI".into(),
                font_size: 11.0,
            },
            snapshot: Arc::new(Mutex::new(MediaSnapshot::default())),
            worker: None,
            window: None,
            dismissed_title: None,
            cmd_tx_cache: None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn sync(
        &mut self,
        gfx: &GfxContext,
        cfg: &Config,
        dock_hwnd: HWND,
        dock_rect: RECT,
        dock_pos: DockPosition,
        y_offset: i32,
        log: &mut dyn FnMut(&str),
    ) {
        let next_cfg = MediaCapsuleConfig::from_config(cfg);
        let toggled_on = !self.cfg.enabled && next_cfg.enabled;
        let style_changed = self.cfg != next_cfg;
        self.cfg = next_cfg;
        if toggled_on {
            self.dismissed_title = None;
        }

        if !self.cfg.enabled {
            self.window = None;
            self.worker = None;
            self.cmd_tx_cache = None;
            return;
        }

        if self.worker.is_none() {
            self.start_worker(dock_hwnd, log);
        }

        let snap = self
            .snapshot
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        self.apply_snapshot_and_layout(
            gfx,
            dock_rect,
            dock_pos,
            y_offset,
            &snap,
            style_changed,
            log,
        );
    }

    pub fn on_worker_update(
        &mut self,
        gfx: &GfxContext,
        dock_rect: RECT,
        dock_pos: DockPosition,
        y_offset: i32,
        log: &mut dyn FnMut(&str),
    ) {
        if !self.cfg.enabled {
            return;
        }
        let snap = self
            .snapshot
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        if let Some(ref dismissed) = self.dismissed_title {
            if snap.has_session && !snap.title.is_empty() && *dismissed != snap.title {
                self.dismissed_title = None;
            }
        }
        self.apply_snapshot_and_layout(gfx, dock_rect, dock_pos, y_offset, &snap, false, log);
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_snapshot_and_layout(
        &mut self,
        gfx: &GfxContext,
        dock_rect: RECT,
        dock_pos: DockPosition,
        y_offset: i32,
        snap: &MediaSnapshot,
        recreate: bool,
        log: &mut dyn FnMut(&str),
    ) {
        let is_dismissed = self
            .dismissed_title
            .as_ref()
            .map(|d| d == &snap.title || (!snap.has_session && d == "__idle__"))
            .unwrap_or(false);
        let should_show =
            self.cfg.enabled && !is_dismissed && (!self.cfg.auto_hide_idle || snap.has_session);

        if !should_show {
            if let Some(w) = self.window.as_mut() {
                w.hide();
            }
            return;
        }

        if recreate {
            self.window = None;
        }

        let (x, y, w, h) = compute_capsule_rect(&self.cfg, dock_rect, dock_pos, y_offset);
        if self.window.is_none() {
            if let Some(tx) = self.cmd_tx_cache.clone() {
                match MediaCapsuleWindow::create(
                    gfx,
                    self.cfg.clone(),
                    snap.clone(),
                    tx,
                    x,
                    y,
                    w,
                    h,
                ) {
                    Ok(win) => self.window = Some(win),
                    Err(e) => {
                        log(&format!("[MEDIA] Error creando cápsula: {e}"));
                        return;
                    }
                }
            }
        }

        if let Some(win) = self.window.as_mut() {
            win.update_bounds_and_snapshot(gfx, &self.cfg, snap, x, y, w, h);
            if win.consume_dismiss() {
                self.dismissed_title = Some(if snap.has_session && !snap.title.is_empty() {
                    snap.title.clone()
                } else {
                    "__idle__".to_string()
                });
                win.hide();
            }
        }
    }

    fn start_worker(&mut self, dock_hwnd: HWND, log: &mut dyn FnMut(&str)) {
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel::<MediaCmd>();
        self.cmd_tx_cache = Some(tx.clone());
        let snapshot_arc = Arc::clone(&self.snapshot);
        let stop_flag = Arc::clone(&stop);
        let hwnd_val = dock_hwnd.0 as usize;

        let handle = std::thread::spawn(move || {
            let com_hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            let mut smtc_mgr: Option<GlobalSystemMediaTransportControlsSessionManager> = None;
            let mut prev = MediaSnapshot::default();

            while !stop_flag.load(Ordering::Acquire) {
                if smtc_mgr.is_none() {
                    if let Ok(op) = GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
                    {
                        if let Ok(mgr) = op.join() {
                            smtc_mgr = Some(mgr);
                        }
                    }
                }

                // Procesar comandos pendientes del usuario inmediatamente
                while let Ok(cmd) = rx.try_recv() {
                    handle_media_cmd(smtc_mgr.as_ref(), cmd);
                }

                let cur = poll_snapshot(smtc_mgr.as_ref());
                let changed = cur.meaningfully_differs(&prev);
                if changed {
                    prev = cur.clone();
                    if let Ok(mut guard) = snapshot_arc.lock() {
                        *guard = cur;
                    }
                    if hwnd_val != 0 {
                        unsafe {
                            let _ = PostMessageW(
                                Some(HWND(hwnd_val as *mut c_void)),
                                WM_APP_MEDIA_UPDATE,
                                WPARAM(0),
                                LPARAM(0),
                            );
                        }
                    }
                }

                match rx.recv_timeout(Duration::from_millis(650)) {
                    Ok(cmd) => {
                        handle_media_cmd(smtc_mgr.as_ref(), cmd);
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }

            if com_hr.is_ok() {
                unsafe {
                    CoUninitialize();
                }
            }
        });

        log("[MEDIA] Worker WinRT SMTC/CoreAudio iniciado");
        self.worker = Some(WorkerHandle {
            stop,
            cmd_tx: Some(tx),
            thread: Some(handle),
        });
    }
}

fn send_media_vk(vk: u16) {
    let inputs = [
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(vk),
                    wScan: 0,
                    dwFlags: Default::default(),
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        },
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(vk),
                    wScan: 0,
                    dwFlags: KEYEVENTF_KEYUP,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        },
    ];
    unsafe {
        let _ = SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
    }
}

fn get_endpoint_volume() -> Option<IAudioEndpointVolume> {
    let enumerator: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.ok()?;
    let device = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia) }.ok()?;
    unsafe { device.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None) }.ok()
}

fn handle_media_cmd(mgr: Option<&GlobalSystemMediaTransportControlsSessionManager>, cmd: MediaCmd) {
    match cmd {
        MediaCmd::PlayPause => {
            if let Some(session) = mgr.and_then(|m| m.GetCurrentSession().ok()) {
                if let Ok(op) = session.TryTogglePlayPauseAsync() {
                    let _ = op.join();
                    return;
                }
            }
            send_media_vk(0xB3); // VK_MEDIA_PLAY_PAUSE
        }
        MediaCmd::Next => {
            if let Some(session) = mgr.and_then(|m| m.GetCurrentSession().ok()) {
                if let Ok(op) = session.TrySkipNextAsync() {
                    let _ = op.join();
                    return;
                }
            }
            send_media_vk(0xB0); // VK_MEDIA_NEXT_TRACK
        }
        MediaCmd::Prev => {
            if let Some(session) = mgr.and_then(|m| m.GetCurrentSession().ok()) {
                if let Ok(op) = session.TrySkipPreviousAsync() {
                    let _ = op.join();
                    return;
                }
            }
            send_media_vk(0xB1); // VK_MEDIA_PREV_TRACK
        }
        MediaCmd::Seek(sec) => {
            if let Some(session) = mgr.and_then(|m| m.GetCurrentSession().ok()) {
                let ticks = (sec.max(0.0) * 10_000_000.0).round() as i64;
                if let Ok(op) = session.TryChangePlaybackPositionAsync(ticks) {
                    let _ = op.join();
                }
            }
        }
        MediaCmd::ToggleMute => {
            if let Some(vol) = get_endpoint_volume() {
                if let Ok(cur) = unsafe { vol.GetMute() } {
                    let _ = unsafe { vol.SetMute(!cur.as_bool(), std::ptr::null()) };
                }
            }
        }
        MediaCmd::AdjustVolume(delta) => {
            if let Some(vol) = get_endpoint_volume() {
                if let Ok(cur) = unsafe { vol.GetMasterVolumeLevelScalar() } {
                    let next = (cur + delta).clamp(0.0, 1.0);
                    let _ = unsafe { vol.SetMasterVolumeLevelScalar(next, std::ptr::null()) };
                }
            }
        }
    }
}

fn poll_snapshot(mgr: Option<&GlobalSystemMediaTransportControlsSessionManager>) -> MediaSnapshot {
    let mut snap = MediaSnapshot::default();
    if let Some(vol) = get_endpoint_volume() {
        if let Ok(v) = unsafe { vol.GetMasterVolumeLevelScalar() } {
            snap.volume = v.clamp(0.0, 1.0);
        }
        if let Ok(m) = unsafe { vol.GetMute() } {
            snap.muted = m.as_bool();
        }
    }

    if let Some(session) = mgr.and_then(|m| m.GetCurrentSession().ok()) {
        if let Ok(info) = session.GetPlaybackInfo() {
            if let Ok(status) = info.PlaybackStatus() {
                snap.playing =
                    status == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing;
            }
        }
        if let Ok(op) = session.TryGetMediaPropertiesAsync() {
            if let Ok(props) = op.join() {
                snap.title = props
                    .Title()
                    .map(|h| h.to_string_lossy())
                    .unwrap_or_default();
                snap.artist = props
                    .Artist()
                    .map(|h| h.to_string_lossy())
                    .unwrap_or_default();
            }
        }
        if let Ok(tl) = session.GetTimelineProperties() {
            let pos = tl
                .Position()
                .map(|t| (t.duration as f64) / 10_000_000.0)
                .unwrap_or(0.0);
            let end = tl
                .EndTime()
                .map(|t| (t.duration as f64) / 10_000_000.0)
                .unwrap_or(0.0);
            snap.position_sec = pos.max(0.0);
            snap.duration_sec = end.max(0.0);
        }
        snap.has_session =
            snap.playing || !snap.title.trim().is_empty() || !snap.artist.trim().is_empty();
    }
    snap
}

fn compute_capsule_rect(
    cfg: &MediaCapsuleConfig,
    dock_rect: RECT,
    dock_pos: DockPosition,
    y_offset: i32,
) -> (i32, i32, i32, i32) {
    let w = ((cfg.width as f32) * cfg.scale).round().clamp(220.0, 680.0) as i32;
    let base_h = if cfg.btn_pos == "bottom" { 88.0 } else { 68.0 };
    let h = (base_h * cfg.scale).round().clamp(54.0, 128.0) as i32;

    let dock_cx = (dock_rect.left + dock_rect.right) / 2;
    let dock_cy = (dock_rect.top + dock_rect.bottom) / 2;
    let hmon = unsafe {
        MonitorFromPoint(
            windows::Win32::Foundation::POINT {
                x: dock_cx,
                y: (dock_cy - y_offset).max(0),
            },
            MONITOR_DEFAULTTONEAREST,
        )
    };
    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let _ = unsafe { GetMonitorInfoW(hmon, &mut mi) };
    let work = mi.rcWork;

    let (mut x, mut y) = match dock_pos {
        DockPosition::Bottom => (dock_cx - w / 2, dock_rect.top - h - cfg.offset_y),
        DockPosition::Top => (dock_cx - w / 2, dock_rect.bottom + cfg.offset_y),
        DockPosition::Left => (dock_rect.right + cfg.offset_y, dock_cy - h / 2),
        DockPosition::Right => (dock_rect.left - w - cfg.offset_y, dock_cy - h / 2),
    };

    x = x.clamp(work.left + 8, (work.right - w - 8).max(work.left + 8));
    if y_offset < 1500 {
        y = y.clamp(work.top + 8, (work.bottom - h - 8).max(work.top + 8));
    }
    (x, y, w, h)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CapsuleHit {
    Prev,
    PlayPause,
    Next,
    Mute,
    Close,
    Seek,
}

struct MediaCapsuleWindow {
    hwnd: HWND,
    surface: WindowSurface,
    brush: ID2D1SolidColorBrush,
    stroke: ID2D1StrokeStyle,
    title_fmt: IDWriteTextFormat,
    sub_fmt: IDWriteTextFormat,
    icon_fmt: IDWriteTextFormat,
    cfg: MediaCapsuleConfig,
    snap: MediaSnapshot,
    cmd_tx: mpsc::Sender<MediaCmd>,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    visible: bool,
    hovered: Option<CapsuleHit>,
    dismiss_requested: bool,
}

impl Drop for MediaCapsuleWindow {
    fn drop(&mut self) {
        if !self.hwnd.0.is_null() {
            unsafe {
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

impl MediaCapsuleWindow {
    #[allow(clippy::too_many_arguments)]
    fn create(
        gfx: &GfxContext,
        cfg: MediaCapsuleConfig,
        snap: MediaSnapshot,
        cmd_tx: mpsc::Sender<MediaCmd>,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
    ) -> Result<Box<Self>, String> {
        ensure_media_class()?;
        let hinst =
            unsafe { GetModuleHandleW(None) }.map_err(|e| format!("GetModuleHandleW: {e}"))?;
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP,
                MEDIA_CLASS,
                w!("Alioth Media Capsule"),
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
        .map_err(|e| format!("CreateWindowExW(media): {e}"))?;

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
        .map_err(|e| format!("CreateSolidColorBrush(media): {e}"))?;
        let stroke = gfx.create_round_stroke_style()?;
        let title_fmt = gfx.create_text_format(
            &cfg.font_family,
            (cfg.font_size * cfg.scale).clamp(10.0, 22.0),
            true,
            false,
        )?;
        let sub_fmt = gfx.create_text_format(
            &cfg.font_family,
            ((cfg.font_size - 1.5) * cfg.scale).clamp(9.0, 18.0),
            false,
            false,
        )?;
        let icon_fmt = gfx.create_text_format(
            "Segoe UI Symbol",
            (13.0 * cfg.scale * cfg.btn_scale).clamp(10.0, 24.0),
            true,
            false,
        )?;

        unsafe {
            for fmt in [&title_fmt, &sub_fmt] {
                let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
                let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            }
            let _ = icon_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = icon_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        }

        let mut win = Box::new(Self {
            hwnd,
            surface,
            brush,
            stroke,
            title_fmt,
            sub_fmt,
            icon_fmt,
            cfg,
            snap,
            cmd_tx,
            x,
            y,
            w,
            h,
            visible: true,
            hovered: None,
            dismiss_requested: false,
        });
        let ptr = (&mut *win as *mut Self) as isize;
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr);
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        let _ = win.render();
        Ok(win)
    }

    fn hide(&mut self) {
        if self.visible {
            self.visible = false;
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
        }
    }

    fn consume_dismiss(&mut self) -> bool {
        let d = self.dismiss_requested;
        self.dismiss_requested = false;
        d
    }

    #[allow(clippy::too_many_arguments)]
    fn update_bounds_and_snapshot(
        &mut self,
        gfx: &GfxContext,
        cfg: &MediaCapsuleConfig,
        snap: &MediaSnapshot,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
    ) {
        let bounds_changed = x != self.x || y != self.y || w != self.w || h != self.h;
        let size_changed = w != self.w || h != self.h;
        self.cfg = cfg.clone();
        self.snap = snap.clone();
        self.x = x;
        self.y = y;
        self.w = w;
        self.h = h;
        if bounds_changed {
            unsafe {
                let _ = SetWindowPos(self.hwnd, None, x, y, w, h, SWP_NOACTIVATE);
            }
        }
        if size_changed {
            let _ = gfx.resize_surface(&self.surface, w as u32, h as u32);
        }
        if !self.visible {
            self.visible = true;
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            }
        }
        let _ = self.render();
    }

    fn button_rects(
        &self,
    ) -> (
        D2D_RECT_F,
        D2D_RECT_F,
        D2D_RECT_F,
        D2D_RECT_F,
        D2D_RECT_F,
        D2D_RECT_F,
    ) {
        let w = self.w as f32;
        let h = self.h as f32;
        let s = self.cfg.scale;
        let bs = (26.0 * s * self.cfg.btn_scale).clamp(20.0, 38.0);
        let gap = 6.0 * s;

        let close_r = D2D_RECT_F {
            left: w - 24.0 * s,
            top: 6.0 * s,
            right: w - 6.0 * s,
            bottom: 24.0 * s,
        };

        let (bx_start, by) = if self.cfg.btn_pos == "left" {
            (12.0 * s, (h - bs) * 0.5 - 3.0 * s)
        } else if self.cfg.btn_pos == "bottom" {
            let total = bs * 3.0 + gap * 2.0 + 26.0 * s;
            ((w - total) * 0.5, h - bs - 12.0 * s)
        } else {
            let total = bs * 3.0 + gap * 2.0 + 30.0 * s;
            (w - total - 24.0 * s, (h - bs) * 0.5 - 2.0 * s)
        };

        let prev_r = D2D_RECT_F {
            left: bx_start,
            top: by,
            right: bx_start + bs,
            bottom: by + bs,
        };
        let play_r = D2D_RECT_F {
            left: prev_r.right + gap,
            top: by,
            right: prev_r.right + gap + bs,
            bottom: by + bs,
        };
        let next_r = D2D_RECT_F {
            left: play_r.right + gap,
            top: by,
            right: play_r.right + gap + bs,
            bottom: by + bs,
        };
        let mute_r = D2D_RECT_F {
            left: next_r.right + gap,
            top: by,
            right: next_r.right + gap + bs * 0.88,
            bottom: by + bs,
        };
        let seek_r = D2D_RECT_F {
            left: 14.0 * s,
            top: h - 10.0 * s,
            right: w - 14.0 * s,
            bottom: h - 5.0 * s,
        };
        (prev_r, play_r, next_r, mute_r, close_r, seek_r)
    }

    fn hit_test(&self, x: f32, y: f32) -> Option<CapsuleHit> {
        let (prev_r, play_r, next_r, mute_r, close_r, seek_r) = self.button_rects();
        if pt_in(x, y, close_r) {
            Some(CapsuleHit::Close)
        } else if pt_in(x, y, prev_r) {
            Some(CapsuleHit::Prev)
        } else if pt_in(x, y, play_r) {
            Some(CapsuleHit::PlayPause)
        } else if pt_in(x, y, next_r) {
            Some(CapsuleHit::Next)
        } else if pt_in(x, y, mute_r) {
            Some(CapsuleHit::Mute)
        } else if y >= seek_r.top - 5.0
            && y <= seek_r.bottom + 5.0
            && x >= seek_r.left
            && x <= seek_r.right
        {
            Some(CapsuleHit::Seek)
        } else {
            None
        }
    }

    fn render(&self) -> Result<(), String> {
        self.surface.begin_draw();
        let ctx = &self.surface.d2d_ctx;
        let w = self.w as f32;
        let h = self.h as f32;
        let s = self.cfg.scale;
        let alpha = (self.cfg.opacity * 255.0).round().clamp(90.0, 252.0) as u8;

        let (br, bg, bb) = if !self.cfg.bg_color.is_empty() {
            parse_hex_rgb(&self.cfg.bg_color)
        } else {
            match self.cfg.style.as_str() {
                "solido" => (22, 25, 34),
                "neon" => (14, 18, 30),
                "minimal" => (18, 20, 26),
                _ => (24, 28, 38),
            }
        };

        let panel = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: 1.0,
                top: 1.0,
                right: w - 1.0,
                bottom: h - 1.0,
            },
            radiusX: 16.0 * s,
            radiusY: 16.0 * s,
        };
        set_rgba(&self.brush, br, bg, bb, alpha);
        unsafe {
            ctx.FillRoundedRectangle(&panel, &self.brush);
        }

        if self.cfg.style == "neon" {
            set_rgba(&self.brush, 56, 189, 248, 175);
            unsafe {
                ctx.DrawRoundedRectangle(&panel, &self.brush, 1.4, Some(&self.stroke));
            }
        } else if self.cfg.style != "minimal" {
            set_rgba(&self.brush, 255, 255, 255, 42);
            unsafe {
                ctx.DrawRoundedRectangle(&panel, &self.brush, 1.0, Some(&self.stroke));
            }
        }

        let (prev_r, play_r, next_r, mute_r, close_r, seek_r) = self.button_rects();

        // Área de texto título / artista
        let (tx_left, tx_right, tx_top, tx_mid, tx_bot) = if self.cfg.btn_pos == "left" {
            (
                mute_r.right + 10.0 * s,
                close_r.left - 4.0 * s,
                10.0 * s,
                32.0 * s,
                h - 14.0 * s,
            )
        } else if self.cfg.btn_pos == "bottom" {
            (
                14.0 * s,
                close_r.left - 4.0 * s,
                8.0 * s,
                28.0 * s,
                46.0 * s,
            )
        } else {
            (
                14.0 * s,
                prev_r.left - 8.0 * s,
                10.0 * s,
                32.0 * s,
                h - 14.0 * s,
            )
        };

        let title = if self.snap.title.trim().is_empty() {
            "Sin reproducción activa"
        } else {
            self.snap.title.trim()
        };
        let sub = if !self.snap.artist.trim().is_empty() {
            format!(
                "{} · Vol {}%",
                self.snap.artist.trim(),
                (self.snap.volume * 100.0).round() as i32
            )
        } else {
            format!("Volumen {}%", (self.snap.volume * 100.0).round() as i32)
        };

        let (tr, tg, tb) = parse_hex_rgb(&self.cfg.title_color);
        set_rgba(&self.brush, tr, tg, tb, 245);
        let t_u16: Vec<u16> = title.encode_utf16().collect();
        unsafe {
            ctx.DrawText(
                &t_u16,
                &self.title_fmt,
                &D2D_RECT_F {
                    left: tx_left,
                    top: tx_top,
                    right: tx_right.max(tx_left + 20.0),
                    bottom: tx_mid,
                },
                &self.brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }

        set_rgba(&self.brush, 148, 163, 184, 215);
        let s_u16: Vec<u16> = sub.encode_utf16().collect();
        unsafe {
            ctx.DrawText(
                &s_u16,
                &self.sub_fmt,
                &D2D_RECT_F {
                    left: tx_left,
                    top: tx_mid - 2.0,
                    right: tx_right.max(tx_left + 20.0),
                    bottom: tx_bot.max(tx_mid + 12.0),
                },
                &self.brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }

        // Botones multimedia
        let buttons = [
            (CapsuleHit::Prev, prev_r, "⏮"),
            (
                CapsuleHit::PlayPause,
                play_r,
                if self.snap.playing { "⏸" } else { "▶" },
            ),
            (CapsuleHit::Next, next_r, "⏭"),
            (
                CapsuleHit::Mute,
                mute_r,
                if self.snap.muted { "🔇" } else { "🔊" },
            ),
        ];
        for (hit, rect, glyph) in buttons {
            let hov = self.hovered == Some(hit);
            let is_play = hit == CapsuleHit::PlayPause;
            if self.cfg.btn_style != "minimal" || hov || is_play {
                let rad = if self.cfg.btn_style == "pill" || is_play {
                    (rect.right - rect.left) * 0.5
                } else {
                    8.0 * s
                };
                let rr = D2D1_ROUNDED_RECT {
                    rect,
                    radiusX: rad,
                    radiusY: rad,
                };
                if is_play {
                    set_rgba(&self.brush, 59, 130, 246, if hov { 225 } else { 185 });
                } else {
                    set_rgba(&self.brush, 255, 255, 255, if hov { 45 } else { 20 });
                }
                unsafe {
                    ctx.FillRoundedRectangle(&rr, &self.brush);
                }
            }
            set_rgba(&self.brush, 248, 250, 252, 245);
            let g_u16: Vec<u16> = glyph.encode_utf16().collect();
            unsafe {
                ctx.DrawText(
                    &g_u16,
                    &self.icon_fmt,
                    &rect,
                    &self.brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }

        // Botón cerrar ×
        if self.hovered == Some(CapsuleHit::Close) {
            set_rgba(&self.brush, 255, 255, 255, 36);
            unsafe {
                ctx.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: close_r,
                        radiusX: 9.0 * s,
                        radiusY: 9.0 * s,
                    },
                    &self.brush,
                );
            }
        }
        set_rgba(&self.brush, 203, 213, 225, 210);
        let close_u16: Vec<u16> = "×".encode_utf16().collect();
        unsafe {
            ctx.DrawText(
                &close_u16,
                &self.icon_fmt,
                &close_r,
                &self.brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }

        // Barra de progreso / seek
        let track = D2D1_ROUNDED_RECT {
            rect: seek_r,
            radiusX: 2.5,
            radiusY: 2.5,
        };
        set_rgba(&self.brush, 255, 255, 255, 30);
        unsafe {
            ctx.FillRoundedRectangle(&track, &self.brush);
        }
        let ratio = if self.snap.duration_sec > 0.5 {
            (self.snap.position_sec / self.snap.duration_sec).clamp(0.0, 1.0) as f32
        } else {
            0.0
        };
        if ratio > 0.01 {
            let fill_w = (seek_r.right - seek_r.left) * ratio;
            let fill = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: seek_r.left,
                    top: seek_r.top,
                    right: seek_r.left + fill_w,
                    bottom: seek_r.bottom,
                },
                radiusX: 2.5,
                radiusY: 2.5,
            };
            set_rgba(&self.brush, 96, 165, 250, 230);
            unsafe {
                ctx.FillRoundedRectangle(&fill, &self.brush);
            }
        }

        // Mantener unused alignment constant lint-free
        let _ = DWRITE_TEXT_ALIGNMENT_TRAILING;
        let _ = DWRITE_TEXT_ALIGNMENT_CENTER;
        let _ = self.surface.end_draw_and_present()?;
        Ok(())
    }
}

fn pt_in(x: f32, y: f32, r: D2D_RECT_F) -> bool {
    x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
}

fn ensure_media_class() -> Result<(), String> {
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
                lpfnWndProc: Some(media_wndproc),
                hInstance: hinst.into(),
                hIcon: HICON::default(),
                hCursor: cursor,
                lpszClassName: MEDIA_CLASS,
                ..Default::default()
            };
            let atom = unsafe { RegisterClassExW(&wc) };
            if atom == 0 {
                return Err("RegisterClassExW(AliothMediaCapsuleWnd) falló".to_string());
            }
            Ok(())
        })
        .clone()
}

unsafe extern "system" fn media_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut MediaCapsuleWindow;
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
            let hit = st.hit_test(x, y);
            if hit != st.hovered {
                st.hovered = hit;
                let _ = st.render();
            }
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_MOUSELEAVE => {
            if st.hovered.is_some() {
                st.hovered = None;
                let _ = st.render();
            }
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) as u16) as i16;
            let step = if delta > 0 { 0.05 } else { -0.05 };
            let _ = st.cmd_tx.send(MediaCmd::AdjustVolume(step));
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            match st.hit_test(x, y) {
                Some(CapsuleHit::Prev) => {
                    let _ = st.cmd_tx.send(MediaCmd::Prev);
                }
                Some(CapsuleHit::PlayPause) => {
                    let _ = st.cmd_tx.send(MediaCmd::PlayPause);
                }
                Some(CapsuleHit::Next) => {
                    let _ = st.cmd_tx.send(MediaCmd::Next);
                }
                Some(CapsuleHit::Mute) => {
                    let _ = st.cmd_tx.send(MediaCmd::ToggleMute);
                }
                Some(CapsuleHit::Close) => {
                    st.dismiss_requested = true;
                    st.hide();
                }
                Some(CapsuleHit::Seek) => {
                    let (_, _, _, _, _, seek_r) = st.button_rects();
                    if st.snap.duration_sec > 0.5 && seek_r.right > seek_r.left {
                        let ratio = ((x - seek_r.left) / (seek_r.right - seek_r.left))
                            .clamp(0.0, 1.0) as f64;
                        let _ = st.cmd_tx.send(MediaCmd::Seek(ratio * st.snap.duration_sec));
                    }
                }
                None => {}
            }
            windows::Win32::Foundation::LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
