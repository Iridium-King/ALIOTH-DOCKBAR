use crate::effects::set_rgba;
use crate::gfx::{parse_hex_rgb, GfxContext, WindowSurface};
use crate::layout::DockPosition;
use crate::surface::{paint_surface_d2d, set_native_blur, surface_style_spec, system_dpi_scale};
use alioth_core::config::Config;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::core::{w, PCWSTR};
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSessionManager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus,
};
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{
    ID2D1DeviceContext, ID2D1SolidColorBrush, ID2D1StrokeStyle, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_ELLIPSE, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteTextFormat, DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_WORD_WRAPPING_NO_WRAP,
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
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetWindowLongPtrW, KillTimer, LoadCursorW,
    PostMessageW, RegisterClassExW, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, HICON, IDC_ARROW, SWP_NOACTIVATE, SW_HIDE,
    SW_SHOWNOACTIVATE, WM_APP, WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WM_TIMER,
    WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_POPUP,
};
use windows_numerics::Vector2;

pub const WM_APP_MEDIA_UPDATE: u32 = WM_APP + 6;
const MEDIA_CLASS: PCWSTR = w!("AliothMediaCapsuleWnd");
const WM_MOUSELEAVE: u32 = 0x02A3;
const TIMER_EQ_ID: usize = 96;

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
    pub keep_audio_on_blur: bool,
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
    pub artist_color: String,
    pub accent_color: String,
    pub font_family: String,
    pub font_size: f32,
}

impl MediaCapsuleConfig {
    pub fn from_config(cfg: &Config) -> Self {
        Self {
            enabled: cfg.get_bool("general", "media_capsule_enabled", false),
            auto_hide_idle: cfg.get_bool("general", "media_capsule_auto_hide_idle", true),
            keep_audio_on_blur: cfg.get_bool("general", "media_capsule_keep_audio_on_blur", false),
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
                .clamp(0.25, 1.0) as f32,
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
            artist_color: cfg
                .get_str("general", "media_capsule_artist_color", "#94a3b8")
                .trim()
                .to_string(),
            accent_color: cfg
                .get_str("general", "media_capsule_accent_color", "#60a5fa")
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
    last_active_snap: Option<(MediaSnapshot, Instant)>,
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
                keep_audio_on_blur: false,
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
                artist_color: "#94a3b8".into(),
                accent_color: "#60a5fa".into(),
                font_family: "Segoe UI".into(),
                font_size: 11.0,
            },
            snapshot: Arc::new(Mutex::new(MediaSnapshot::default())),
            last_active_snap: None,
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
        let effective_snap = if snap.has_session {
            self.last_active_snap = Some((snap.clone(), Instant::now()));
            snap.clone()
        } else if self.cfg.keep_audio_on_blur {
            if let Some((ref prev, at)) = self.last_active_snap {
                if at.elapsed() < Duration::from_secs(8) {
                    let mut held = prev.clone();
                    held.playing = false;
                    held.volume = snap.volume;
                    held.muted = snap.muted;
                    held
                } else {
                    snap.clone()
                }
            } else {
                snap.clone()
            }
        } else {
            snap.clone()
        };

        let is_dismissed = self
            .dismissed_title
            .as_ref()
            .map(|d| d == &effective_snap.title || (!effective_snap.has_session && d == "__idle__"))
            .unwrap_or(false);
        let should_show = self.cfg.enabled
            && !is_dismissed
            && (!self.cfg.auto_hide_idle || effective_snap.has_session);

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
                    effective_snap.clone(),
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
            win.update_bounds_and_snapshot(gfx, &self.cfg, &effective_snap, x, y, w, h);
            if win.consume_dismiss() {
                self.dismissed_title = Some(
                    if effective_snap.has_session && !effective_snap.title.is_empty() {
                        effective_snap.title.clone()
                    } else {
                        "__idle__".to_string()
                    },
                );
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
    let dpi = system_dpi_scale();
    let w = ((cfg.width as f32) * cfg.scale * dpi)
        .round()
        .clamp(220.0 * dpi, 760.0 * dpi) as i32;
    let base_h = if cfg.btn_pos == "bottom" || cfg.btn_pos == "center" {
        92.0
    } else {
        70.0
    };
    let h = (base_h * cfg.scale * dpi)
        .round()
        .clamp(56.0 * dpi, 148.0 * dpi) as i32;
    let off_y = ((cfg.offset_y as f32) * dpi).round() as i32;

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
        DockPosition::Bottom => (dock_cx - w / 2, dock_rect.top - h - off_y),
        DockPosition::Top => (dock_cx - w / 2, dock_rect.bottom + off_y),
        DockPosition::Left => (dock_rect.right + off_y, dock_cy - h / 2),
        DockPosition::Right => (dock_rect.left - w - off_y, dock_cy - h / 2),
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
    cfg: MediaCapsuleConfig,
    snap: MediaSnapshot,
    cmd_tx: mpsc::Sender<MediaCmd>,
    dpi: f32,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    visible: bool,
    hovered: Option<CapsuleHit>,
    dismiss_requested: bool,
    eq_phase: u32,
    eq_timer_on: bool,
}

impl Drop for MediaCapsuleWindow {
    fn drop(&mut self) {
        if !self.hwnd.0.is_null() {
            unsafe {
                if self.eq_timer_on {
                    let _ = KillTimer(Some(self.hwnd), TIMER_EQ_ID);
                }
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
        let dpi = system_dpi_scale();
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
            (cfg.font_size * cfg.scale * dpi).clamp(10.0 * dpi, 24.0 * dpi),
            true,
            false,
        )?;
        let sub_fmt = gfx.create_text_format(
            &cfg.font_family,
            ((cfg.font_size - 1.5) * cfg.scale * dpi).clamp(9.0 * dpi, 20.0 * dpi),
            false,
            false,
        )?;

        let align = if cfg.btn_pos == "center" || cfg.btn_pos == "bottom" || cfg.btn_pos == "split"
        {
            DWRITE_TEXT_ALIGNMENT_CENTER
        } else {
            DWRITE_TEXT_ALIGNMENT_LEADING
        };
        unsafe {
            for fmt in [&title_fmt, &sub_fmt] {
                let _ = fmt.SetTextAlignment(align);
                let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            }
        }

        let mut win = Box::new(Self {
            hwnd,
            surface,
            brush,
            stroke,
            title_fmt,
            sub_fmt,
            cfg,
            snap,
            cmd_tx,
            dpi,
            x,
            y,
            w,
            h,
            visible: true,
            hovered: None,
            dismiss_requested: false,
            eq_phase: 0,
            eq_timer_on: false,
        });
        let ptr = (&mut *win as *mut Self) as isize;
        win.apply_blur();
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr);
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        win.sync_eq_timer();
        let _ = win.render();
        Ok(win)
    }

    fn apply_blur(&self) {
        let spec = surface_style_spec(&self.cfg.style, false);
        let enable = spec.wants_blur && self.cfg.opacity > 0.02;
        let rad = (spec.radius * self.dpi).round() as i32;
        set_native_blur(self.hwnd, enable, Some((self.w, self.h, rad)));
    }

    fn sync_eq_timer(&mut self) {
        let want = self.visible && self.snap.playing;
        if want && !self.eq_timer_on {
            unsafe {
                let _ = SetTimer(Some(self.hwnd), TIMER_EQ_ID, 180, None);
            }
            self.eq_timer_on = true;
        } else if !want && self.eq_timer_on {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_EQ_ID);
            }
            self.eq_timer_on = false;
        }
    }

    fn hide(&mut self) {
        if self.visible {
            self.visible = false;
            self.sync_eq_timer();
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
        self.apply_blur();
        if !self.visible {
            self.visible = true;
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            }
        }
        self.sync_eq_timer();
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
        let s = self.cfg.scale * self.dpi;
        let bs = (26.0 * s * self.cfg.btn_scale).clamp(20.0 * self.dpi, 42.0 * self.dpi);
        let gap = 6.0 * s;

        let close_r = D2D_RECT_F {
            left: w - 22.0 * s,
            top: 6.0 * s,
            right: w - 6.0 * s,
            bottom: 22.0 * s,
        };
        let seek_r = D2D_RECT_F {
            left: 14.0 * s,
            top: h - 10.0 * s,
            right: w - 14.0 * s,
            bottom: h - 5.0 * s,
        };

        if self.cfg.btn_pos == "split" {
            let by = (h - bs) * 0.5 - 3.0 * s;
            let prev_r = D2D_RECT_F {
                left: 12.0 * s,
                top: by,
                right: 12.0 * s + bs,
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
                left: close_r.left - gap - bs * 0.9,
                top: by,
                right: close_r.left - gap,
                bottom: by + bs,
            };
            return (prev_r, play_r, next_r, mute_r, close_r, seek_r);
        }

        let (bx_start, by) = if self.cfg.btn_pos == "left" {
            (12.0 * s, (h - bs) * 0.5 - 3.0 * s)
        } else if self.cfg.btn_pos == "bottom" || self.cfg.btn_pos == "center" {
            let total = bs * 3.0 + gap * 3.0 + bs * 0.88;
            ((w - total) * 0.5, h - bs - 13.0 * s)
        } else {
            let total = bs * 3.0 + gap * 3.0 + bs * 0.88;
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
        } else if y >= seek_r.top - 5.0 * self.dpi
            && y <= seek_r.bottom + 5.0 * self.dpi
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
        let d = self.dpi;
        let s = self.cfg.scale * d;

        let panel_rect = D2D_RECT_F {
            left: 1.0,
            top: 1.0,
            right: w - 1.0,
            bottom: h - 1.0,
        };
        paint_surface_d2d(
            ctx,
            &self.brush,
            &self.stroke,
            panel_rect,
            &self.cfg.style,
            self.cfg.opacity,
            &self.cfg.bg_color,
            None,
            0.0,
            false,
            d,
        );

        let (ar, ag, ab) = parse_hex_rgb(&self.cfg.accent_color);
        let (prev_r, play_r, next_r, mute_r, close_r, seek_r) = self.button_rects();

        // Insignia animada de ecualizador 3 barras (o nota musical en pausa) cuando hay espacio a la izq.
        let show_eq_badge = self.cfg.btn_pos == "right";
        let eq_w = if show_eq_badge { 32.0 * s } else { 0.0 };
        if show_eq_badge {
            let b_sz = 28.0 * s;
            let bx = 12.0 * s;
            let by = (h - b_sz) * 0.5 - 3.0 * s;
            let badge = D2D_RECT_F {
                left: bx,
                top: by,
                right: bx + b_sz,
                bottom: by + b_sz,
            };
            set_rgba(
                &self.brush,
                ar,
                ag,
                ab,
                if self.snap.playing { 52 } else { 26 },
            );
            unsafe {
                ctx.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: badge,
                        radiusX: 8.0 * s,
                        radiusY: 8.0 * s,
                    },
                    &self.brush,
                );
            }
            let bar_w = 3.2 * s;
            let bar_gap = 3.0 * s;
            let total_bw = bar_w * 3.0 + bar_gap * 2.0;
            let ox = bx + (b_sz - total_bw) * 0.5;
            let base_y = badge.bottom - 6.0 * s;
            let max_bh = b_sz - 12.0 * s;
            let p = self.eq_phase;
            let heights = if self.snap.playing {
                [
                    0.35 + 0.55 * (((p as f32) * 0.9).sin() * 0.5 + 0.5),
                    0.35 + 0.62 * (((p as f32) * 1.3 + 1.4).sin() * 0.5 + 0.5),
                    0.30 + 0.58 * (((p as f32) * 1.1 + 2.7).sin() * 0.5 + 0.5),
                ]
            } else {
                [0.32, 0.55, 0.38]
            };
            set_rgba(&self.brush, ar, ag, ab, 240);
            for (i, hf) in heights.iter().enumerate() {
                let bh = (max_bh * hf).max(3.0 * s);
                let x1 = ox + (i as f32) * (bar_w + bar_gap);
                unsafe {
                    ctx.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: x1,
                                top: base_y - bh,
                                right: x1 + bar_w,
                                bottom: base_y,
                            },
                            radiusX: 1.5 * s,
                            radiusY: 1.5 * s,
                        },
                        &self.brush,
                    );
                }
            }
        }

        // Área de texto título / artista según btn_pos (right, left, center/bottom, split)
        let (tx_left, tx_right, tx_top, tx_mid, tx_bot) = match self.cfg.btn_pos.as_str() {
            "left" => (
                mute_r.right + 10.0 * s,
                close_r.left - 4.0 * s,
                9.0 * s,
                32.0 * s,
                h - 14.0 * s,
            ),
            "bottom" | "center" => (
                14.0 * s,
                close_r.left - 4.0 * s,
                8.0 * s,
                28.0 * s,
                46.0 * s,
            ),
            "split" => (
                next_r.right + 8.0 * s,
                mute_r.left - 8.0 * s,
                9.0 * s,
                32.0 * s,
                h - 14.0 * s,
            ),
            _ => (
                14.0 * s + eq_w,
                prev_r.left - 8.0 * s,
                9.0 * s,
                32.0 * s,
                h - 14.0 * s,
            ),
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
        set_rgba(&self.brush, tr, tg, tb, 248);
        let t_u16: Vec<u16> = title.encode_utf16().collect();
        unsafe {
            ctx.DrawText(
                &t_u16,
                &self.title_fmt,
                &D2D_RECT_F {
                    left: tx_left,
                    top: tx_top,
                    right: tx_right.max(tx_left + 20.0 * d),
                    bottom: tx_mid,
                },
                &self.brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }

        let (sr, sg, sb) = parse_hex_rgb(&self.cfg.artist_color);
        set_rgba(&self.brush, sr, sg, sb, 220);
        let s_u16: Vec<u16> = sub.encode_utf16().collect();
        unsafe {
            ctx.DrawText(
                &s_u16,
                &self.sub_fmt,
                &D2D_RECT_F {
                    left: tx_left,
                    top: tx_mid - 2.0 * d,
                    right: tx_right.max(tx_left + 20.0 * d),
                    bottom: tx_bot.max(tx_mid + 12.0 * d),
                },
                &self.brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }

        // 6 estilos de botón con iconos 100% vectoriales Direct2D
        for (hit, rect) in [
            (CapsuleHit::Prev, prev_r),
            (CapsuleHit::PlayPause, play_r),
            (CapsuleHit::Next, next_r),
            (CapsuleHit::Mute, mute_r),
        ] {
            let hov = self.hovered == Some(hit);
            let is_play = hit == CapsuleHit::PlayPause;
            draw_styled_media_btn_bg(
                ctx,
                &self.brush,
                &self.stroke,
                rect,
                &self.cfg.btn_style,
                (ar, ag, ab),
                is_play,
                hov,
                d,
            );
            draw_vector_media_icon(
                ctx,
                &self.brush,
                &self.stroke,
                hit,
                rect,
                self.snap.playing,
                self.snap.muted,
                d,
            );
        }

        // Botón cerrar vectorial ×
        if self.hovered == Some(CapsuleHit::Close) {
            set_rgba(&self.brush, 255, 255, 255, 36);
            unsafe {
                ctx.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: close_r,
                        radiusX: (close_r.right - close_r.left) * 0.5,
                        radiusY: (close_r.bottom - close_r.top) * 0.5,
                    },
                    &self.brush,
                );
            }
        }
        let ccx = (close_r.left + close_r.right) * 0.5;
        let ccy = (close_r.top + close_r.bottom) * 0.5;
        let cr = 3.5 * d;
        set_rgba(&self.brush, 203, 213, 225, 225);
        unsafe {
            ctx.DrawLine(
                Vector2 {
                    x: ccx - cr,
                    y: ccy - cr,
                },
                Vector2 {
                    x: ccx + cr,
                    y: ccy + cr,
                },
                &self.brush,
                1.5 * d,
                Some(&self.stroke),
            );
            ctx.DrawLine(
                Vector2 {
                    x: ccx + cr,
                    y: ccy - cr,
                },
                Vector2 {
                    x: ccx - cr,
                    y: ccy + cr,
                },
                &self.brush,
                1.5 * d,
                Some(&self.stroke),
            );
        }

        // Barra de progreso / seek con color accent
        let track_r = 2.5 * d;
        let track = D2D1_ROUNDED_RECT {
            rect: seek_r,
            radiusX: track_r,
            radiusY: track_r,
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
                radiusX: track_r,
                radiusY: track_r,
            };
            set_rgba(&self.brush, ar, ag, ab, 238);
            unsafe {
                ctx.FillRoundedRectangle(&fill, &self.brush);
            }
        }

        let _ = self.surface.end_draw_and_present()?;
        Ok(())
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_styled_media_btn_bg(
    ctx: &ID2D1DeviceContext,
    brush: &ID2D1SolidColorBrush,
    stroke: &ID2D1StrokeStyle,
    rect: D2D_RECT_F,
    style: &str,
    accent: (u8, u8, u8),
    is_play: bool,
    hov: bool,
    dpi: f32,
) {
    let bw = rect.right - rect.left;
    let rad = match style {
        "cuadrado" | "square" => 6.0 * dpi,
        _ => bw * 0.5,
    };
    let rr = D2D1_ROUNDED_RECT {
        rect,
        radiusX: rad,
        radiusY: rad,
    };
    let (ar, ag, ab) = accent;
    match style {
        "outline" => {
            if hov {
                set_rgba(brush, ar, ag, ab, 45);
                unsafe {
                    ctx.FillRoundedRectangle(&rr, brush);
                }
            }
            if is_play {
                set_rgba(brush, ar, ag, ab, 235);
            } else {
                set_rgba(brush, 255, 255, 255, if hov { 180 } else { 95 });
            }
            unsafe {
                ctx.DrawRoundedRectangle(&rr, brush, 1.4 * dpi, Some(stroke));
            }
        }
        "vidrio" | "glass" => {
            if is_play {
                set_rgba(brush, ar, ag, ab, if hov { 155 } else { 115 });
            } else {
                set_rgba(brush, 255, 255, 255, if hov { 52 } else { 26 });
            }
            unsafe {
                ctx.FillRoundedRectangle(&rr, brush);
            }
            set_rgba(brush, 255, 255, 255, 90);
            unsafe {
                ctx.DrawRoundedRectangle(&rr, brush, 1.0 * dpi, None);
            }
        }
        "neon" => {
            if is_play || hov {
                set_rgba(brush, ar, ag, ab, 55);
                unsafe {
                    ctx.FillRoundedRectangle(&rr, brush);
                }
                set_rgba(brush, ar, ag, ab, 235);
                unsafe {
                    ctx.DrawRoundedRectangle(&rr, brush, 1.8 * dpi, Some(stroke));
                }
            } else {
                set_rgba(brush, ar, ag, ab, 110);
                unsafe {
                    ctx.DrawRoundedRectangle(&rr, brush, 1.1 * dpi, Some(stroke));
                }
            }
        }
        "minimal" => {
            if hov || is_play {
                set_rgba(
                    brush,
                    if is_play { ar } else { 255 },
                    if is_play { ag } else { 255 },
                    if is_play { ab } else { 255 },
                    if is_play { 165 } else { 32 },
                );
                unsafe {
                    ctx.FillRoundedRectangle(&rr, brush);
                }
            }
        }
        _ => {
            // "clasico", "cuadrado" y fallback
            if is_play {
                set_rgba(brush, ar, ag, ab, if hov { 238 } else { 205 });
            } else {
                set_rgba(brush, 255, 255, 255, if hov { 48 } else { 22 });
            }
            unsafe {
                ctx.FillRoundedRectangle(&rr, brush);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_vector_media_icon(
    ctx: &ID2D1DeviceContext,
    brush: &ID2D1SolidColorBrush,
    stroke: &ID2D1StrokeStyle,
    hit: CapsuleHit,
    rect: D2D_RECT_F,
    playing: bool,
    muted: bool,
    dpi: f32,
) {
    let cx = (rect.left + rect.right) * 0.5;
    let cy = (rect.top + rect.bottom) * 0.5;
    let r = ((rect.right - rect.left).min(rect.bottom - rect.top) * 0.24).max(3.5 * dpi);
    let sw = (1.9 * dpi).max(1.4);
    set_rgba(brush, 248, 250, 252, 248);

    match hit {
        CapsuleHit::PlayPause => {
            if playing {
                let bw = (r * 0.42).max(2.0 * dpi);
                let bh = r * 1.85;
                let gap = r * 0.36;
                unsafe {
                    ctx.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: cx - gap - bw,
                                top: cy - bh * 0.5,
                                right: cx - gap,
                                bottom: cy + bh * 0.5,
                            },
                            radiusX: 1.0 * dpi,
                            radiusY: 1.0 * dpi,
                        },
                        brush,
                    );
                    ctx.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: cx + gap,
                                top: cy - bh * 0.5,
                                right: cx + gap + bw,
                                bottom: cy + bh * 0.5,
                            },
                            radiusX: 1.0 * dpi,
                            radiusY: 1.0 * dpi,
                        },
                        brush,
                    );
                }
            } else {
                // Triángulo Play sólido por líneas horizontales + contorno nítido
                let x0 = cx - r * 0.65;
                let x1 = cx + r * 0.95;
                let y0 = cy - r * 0.95;
                let y1 = cy + r * 0.95;
                let steps = ((y1 - y0).ceil() as i32).clamp(4, 32);
                for i in 0..=steps {
                    let t = (i as f32) / (steps as f32);
                    let y = y0 + (y1 - y0) * t;
                    let w_frac = 1.0 - (2.0 * t - 1.0).abs();
                    unsafe {
                        ctx.DrawLine(
                            Vector2 { x: x0, y },
                            Vector2 {
                                x: x0 + (x1 - x0) * w_frac,
                                y,
                            },
                            brush,
                            1.2,
                            None,
                        );
                    }
                }
            }
        }
        CapsuleHit::Prev => {
            let bx = cx - r * 0.85;
            unsafe {
                ctx.DrawLine(
                    Vector2 {
                        x: bx,
                        y: cy - r * 0.85,
                    },
                    Vector2 {
                        x: bx,
                        y: cy + r * 0.85,
                    },
                    brush,
                    sw,
                    Some(stroke),
                );
                // Flecha apuntando izquierda
                ctx.DrawLine(
                    Vector2 {
                        x: cx + r * 0.75,
                        y: cy - r * 0.78,
                    },
                    Vector2 {
                        x: bx + r * 0.35,
                        y: cy,
                    },
                    brush,
                    sw,
                    Some(stroke),
                );
                ctx.DrawLine(
                    Vector2 {
                        x: bx + r * 0.35,
                        y: cy,
                    },
                    Vector2 {
                        x: cx + r * 0.75,
                        y: cy + r * 0.78,
                    },
                    brush,
                    sw,
                    Some(stroke),
                );
            }
        }
        CapsuleHit::Next => {
            let bx = cx + r * 0.85;
            unsafe {
                ctx.DrawLine(
                    Vector2 {
                        x: bx,
                        y: cy - r * 0.85,
                    },
                    Vector2 {
                        x: bx,
                        y: cy + r * 0.85,
                    },
                    brush,
                    sw,
                    Some(stroke),
                );
                // Flecha apuntando derecha
                ctx.DrawLine(
                    Vector2 {
                        x: cx - r * 0.75,
                        y: cy - r * 0.78,
                    },
                    Vector2 {
                        x: bx - r * 0.35,
                        y: cy,
                    },
                    brush,
                    sw,
                    Some(stroke),
                );
                ctx.DrawLine(
                    Vector2 {
                        x: bx - r * 0.35,
                        y: cy,
                    },
                    Vector2 {
                        x: cx - r * 0.75,
                        y: cy + r * 0.78,
                    },
                    brush,
                    sw,
                    Some(stroke),
                );
            }
        }
        CapsuleHit::Mute => {
            // Altavoz vectorial + ondas o X si está silenciado
            let box_r = D2D_RECT_F {
                left: cx - r * 0.95,
                top: cy - r * 0.42,
                right: cx - r * 0.25,
                bottom: cy + r * 0.42,
            };
            unsafe {
                ctx.FillRectangle(&box_r, brush);
                ctx.DrawLine(
                    Vector2 {
                        x: box_r.right,
                        y: box_r.top,
                    },
                    Vector2 {
                        x: cx + r * 0.15,
                        y: cy - r * 0.85,
                    },
                    brush,
                    sw,
                    Some(stroke),
                );
                ctx.DrawLine(
                    Vector2 {
                        x: cx + r * 0.15,
                        y: cy - r * 0.85,
                    },
                    Vector2 {
                        x: cx + r * 0.15,
                        y: cy + r * 0.85,
                    },
                    brush,
                    sw,
                    Some(stroke),
                );
                ctx.DrawLine(
                    Vector2 {
                        x: box_r.right,
                        y: box_r.bottom,
                    },
                    Vector2 {
                        x: cx + r * 0.15,
                        y: cy + r * 0.85,
                    },
                    brush,
                    sw,
                    Some(stroke),
                );
            }
            if muted {
                set_rgba(brush, 248, 113, 113, 245);
                unsafe {
                    ctx.DrawLine(
                        Vector2 {
                            x: cx + r * 0.45,
                            y: cy - r * 0.45,
                        },
                        Vector2 {
                            x: cx + r * 1.05,
                            y: cy + r * 0.45,
                        },
                        brush,
                        sw,
                        Some(stroke),
                    );
                    ctx.DrawLine(
                        Vector2 {
                            x: cx + r * 1.05,
                            y: cy - r * 0.45,
                        },
                        Vector2 {
                            x: cx + r * 0.45,
                            y: cy + r * 0.45,
                        },
                        brush,
                        sw,
                        Some(stroke),
                    );
                }
            } else {
                unsafe {
                    ctx.DrawEllipse(
                        &D2D1_ELLIPSE {
                            point: Vector2 {
                                x: cx + r * 0.65,
                                y: cy,
                            },
                            radiusX: r * 0.25,
                            radiusY: r * 0.48,
                        },
                        brush,
                        1.4 * dpi,
                        None,
                    );
                }
            }
        }
        _ => {}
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
        WM_TIMER => {
            if wparam.0 == TIMER_EQ_ID {
                st.eq_phase = st.eq_phase.wrapping_add(1);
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
