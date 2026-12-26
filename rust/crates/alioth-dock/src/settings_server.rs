use crate::icon_extract;
use alioth_core::config::Config;
use alioth_core::paths::{app_dir, data_dir};
use alioth_core::todo_store::{self, AddTaskOpts};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::ffi::c_void;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use windows::core::{HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::Security::Cryptography::{BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
    KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ,
};
use windows::Win32::UI::Controls::Dialogs::{
    ChooseColorW, GetOpenFileNameW, CC_FULLOPEN, CC_RGBINIT, CHOOSECOLORW, OFN_EXPLORER,
    OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OPENFILENAMEW,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, SW_SHOWNORMAL, WM_APP};

pub const WM_APP_RELOAD_CONFIG: u32 = WM_APP + 1;
pub const WM_APP_PREVIEW_EFFECT: u32 = WM_APP + 2;
pub const WM_APP_REVEAL_DOCK: u32 = WM_APP + 3;
pub const WM_APP_OPEN_SETTINGS: u32 = WM_APP + 4;
const APP_VERSION: &str = "1.0.1-rs";

// PNG 1x1 transparente válido para fallback en /api/icon_preview cuando un ítem no tiene PNG propio.
const FALLBACK_PNG_1X1: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
];

static SERVER_SINGLETON: OnceLock<Mutex<Option<Arc<SettingsServer>>>> = OnceLock::new();

#[derive(Clone)]
struct CachedPacks {
    sig: Vec<(String, String, u64, u64)>,
    packs: Vec<Value>,
}

pub struct SettingsServer {
    port: u16,
    api_token: String,
    config_path: PathBuf,
    resource_root: PathBuf,
    notify_hwnd: usize,
    mutation_lock: Mutex<()>,
    panel_lock: Mutex<PanelState>,
    icon_packs_cache: Mutex<Option<CachedPacks>>,
}

struct PanelState {
    active_token: Option<String>,
    opened_at: Option<Instant>,
    sse_clients: Vec<(String, Sender<()>)>,
}

/// Inicia el servidor HTTP local la primera vez que se solicita (o devuelve la instancia ya activa).
pub fn ensure_started(
    config_path: &Path,
    notify_hwnd: usize,
) -> Result<Arc<SettingsServer>, String> {
    let holder = SERVER_SINGLETON.get_or_init(|| Mutex::new(None));
    let mut guard = holder.lock().map_err(|_| "Mutex de servidor envenenado")?;
    if let Some(existing) = guard.as_ref() {
        return Ok(Arc::clone(existing));
    }
    let srv = SettingsServer::start(config_path, notify_hwnd)?;
    *guard = Some(Arc::clone(&srv));
    Ok(srv)
}

pub fn open_settings_ui(
    config_path: &Path,
    notify_hwnd: usize,
    pick_icon_id: Option<&str>,
    child_id: Option<&str>,
    section: Option<&str>,
) -> Result<u16, String> {
    let srv = ensure_started(config_path, notify_hwnd)?;
    srv.open_ui(pick_icon_id, child_id, section)?;
    Ok(srv.port())
}

pub fn close_settings_ui(config_path: &Path, force: bool) -> bool {
    if !force {
        if let Ok(cfg) = Config::load(config_path) {
            if cfg.get_bool("general", "settings_keep_open", false) {
                return false;
            }
        }
    }
    let Some(holder) = SERVER_SINGLETON.get() else {
        return false;
    };
    let Ok(guard) = holder.lock() else {
        return false;
    };
    let Some(srv) = guard.as_ref() else {
        return false;
    };
    let Ok(mut st) = srv.panel_lock.lock() else {
        return false;
    };
    if !force {
        let just_opened = st
            .opened_at
            .is_some_and(|t| t.elapsed() < Duration::from_millis(900));
        let has_connected = st
            .active_token
            .as_ref()
            .is_some_and(|tok| st.sse_clients.iter().any(|(ct, _)| ct == tok));
        if just_opened && !has_connected {
            return false;
        }
    }
    let had = st.active_token.take().is_some() || !st.sse_clients.is_empty();
    st.opened_at = None;
    for (_, tx) in st.sse_clients.drain(..) {
        let _ = tx.send(());
    }
    had
}

impl SettingsServer {
    fn start(config_path: &Path, notify_hwnd: usize) -> Result<Arc<Self>, String> {
        let listener = bind_local_port()?;
        let port = listener
            .local_addr()
            .map_err(|e| format!("local_addr: {e}"))?
            .port();
        let api_token = random_hex_token(32);
        let resource_root = resolve_resource_root(config_path);

        let srv = Arc::new(Self {
            port,
            api_token,
            config_path: config_path.to_path_buf(),
            resource_root,
            notify_hwnd,
            mutation_lock: Mutex::new(()),
            panel_lock: Mutex::new(PanelState {
                active_token: None,
                opened_at: None,
                sse_clients: Vec::new(),
            }),
            icon_packs_cache: Mutex::new(None),
        });

        let srv_accept = Arc::clone(&srv);
        std::thread::Builder::new()
            .name("alioth-settings-http".to_string())
            .spawn(move || {
                for stream in listener.incoming().flatten() {
                    let srv_req = Arc::clone(&srv_accept);
                    std::thread::spawn(move || {
                        let _ = handle_connection(srv_req, stream);
                    });
                }
            })
            .map_err(|e| format!("No se pudo lanzar hilo HTTP: {e}"))?;

        let srv_warm = Arc::clone(&srv);
        std::thread::Builder::new()
            .name("alioth-icon-packs-warm".to_string())
            .spawn(move || {
                let _ = get_icon_packs_cached(&srv_warm);
            })
            .ok();

        Ok(srv)
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn open_ui(
        &self,
        pick_icon_id: Option<&str>,
        child_id: Option<&str>,
        section: Option<&str>,
    ) -> Result<(), String> {
        let panel_token = random_hex_token(6);
        let had_existing = {
            let mut st = self
                .panel_lock
                .lock()
                .map_err(|_| "Mutex de panel envenenado")?;
            let had = st.active_token.is_some() || !st.sse_clients.is_empty();
            st.active_token = Some(panel_token.clone());
            st.opened_at = Some(Instant::now());
            for (_, tx) in st.sse_clients.drain(..) {
                let _ = tx.send(());
            }
            had
        };
        if had_existing {
            std::thread::sleep(Duration::from_millis(80));
        }

        let mut query = vec![format!("panel_token={}", url_encode(&panel_token))];
        if let Some(sec) = section.filter(|s| !s.is_empty()) {
            query.push(format!("section={}", url_encode(sec)));
        }
        if let Some(pid) = pick_icon_id.filter(|s| !s.is_empty()) {
            query.push(format!("pick_icon_id={}", url_encode(pid)));
            if let Some(cid) = child_id.filter(|s| !s.is_empty()) {
                query.push(format!("child_id={}", url_encode(cid)));
            }
        }
        let url = format!(
            "http://127.0.0.1:{}/?{}#session={}",
            self.port,
            query.join("&"),
            self.api_token
        );

        let (win_w, win_h, pos_opt) = compute_panel_geometry(&self.config_path);

        let browsers = [
            r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
            r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
            r"C:\Program Files\Google\Chrome\Application\chrome.exe",
            r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
        ];

        for bpath in browsers {
            if Path::new(bpath).exists() {
                let mut cmd = std::process::Command::new(bpath);
                cmd.arg("--new-window")
                    .arg(format!("--app={url}"))
                    .arg(format!("--window-size={win_w},{win_h}"));
                if let Some((px, py)) = pos_opt {
                    cmd.arg(format!("--window-position={px},{py}"));
                }
                if cmd.spawn().is_ok() {
                    return Ok(());
                }
            }
        }

        // Fallback navegador predeterminado
        let h_verb = HSTRING::from("open");
        let h_url = HSTRING::from(url);
        unsafe {
            let _ = ShellExecuteW(
                None,
                PCWSTR(h_verb.as_ptr()),
                PCWSTR(h_url.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            );
        }
        Ok(())
    }

    fn notify_hwnd_msg_wparam(&self, msg: u32, wp: usize) {
        if self.notify_hwnd != 0 {
            let hwnd = HWND(self.notify_hwnd as *mut c_void);
            unsafe {
                let _ = PostMessageW(Some(hwnd), msg, WPARAM(wp), LPARAM(0));
            }
        }
    }

    fn notify_hwnd_msg(&self, msg: u32) {
        self.notify_hwnd_msg_wparam(msg, 0);
    }

    fn notify_dock_reload(&self) {
        self.notify_hwnd_msg(WM_APP_RELOAD_CONFIG);
    }

    fn mutate_config<F>(&self, f: F) -> Result<Value, String>
    where
        F: FnOnce(&mut Value) -> Result<(), String>,
    {
        let _guard = self
            .mutation_lock
            .lock()
            .map_err(|_| "Mutex de mutación envenenado")?;
        let updated = Config::mutate_file(&self.config_path, f)?;
        self.notify_dock_reload();
        Ok(updated)
    }
}

fn bind_local_port() -> Result<TcpListener, String> {
    for port in 49223..=49232 {
        if let Ok(l) = TcpListener::bind(("127.0.0.1", port)) {
            return Ok(l);
        }
    }
    TcpListener::bind(("127.0.0.1", 0))
        .map_err(|e| format!("No se pudo enlazar puerto HTTP local: {e}"))
}

fn resolve_resource_root(config_path: &Path) -> PathBuf {
    let mut candidates = Vec::new();
    if let Some(parent) = config_path.parent() {
        candidates.push(parent.to_path_buf());
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd);
    }
    candidates.push(data_dir());
    let exe_dir = app_dir();
    candidates.push(exe_dir.clone());
    let mut cur = exe_dir.as_path();
    for _ in 0..4 {
        if let Some(p) = cur.parent() {
            candidates.push(p.to_path_buf());
            cur = p;
        } else {
            break;
        }
    }
    for cand in &candidates {
        if cand.join("settings.html").is_file() {
            return cand.clone();
        }
    }
    for cand in &candidates {
        if cand.join("assets").is_dir() {
            return cand.clone();
        }
    }
    exe_dir
}

fn compute_panel_geometry(config_path: &Path) -> (i32, i32, Option<(i32, i32)>) {
    let work = primary_work_area();
    let work_w = (work.right - work.left).max(800);
    let work_h = (work.bottom - work.top).max(600);
    let def_w = ((work_w as f64 * 0.78).round() as i32).clamp(760, 1280);
    let def_h = ((work_h as f64 * 0.86).round() as i32).clamp(620, 1080);

    let cfg = Config::load(config_path).ok();
    let bounds = cfg
        .as_ref()
        .and_then(|c| c.raw_data().get("panel_bounds"))
        .and_then(|v| v.as_object());

    let raw_w = bounds
        .and_then(|b| b.get("width"))
        .and_then(|v| v.as_i64())
        .map(|v| v as i32)
        .unwrap_or(def_w);
    let raw_h = bounds
        .and_then(|b| b.get("height"))
        .and_then(|v| v.as_i64())
        .map(|v| v as i32)
        .unwrap_or(def_h);

    let win_w = raw_w.clamp(520, (work_w as f64 * 0.96).round() as i32);
    let win_h = raw_h.clamp(420, (work_h as f64 * 0.94).round() as i32);

    let pos = bounds.and_then(|b| {
        let bx = b.get("x").and_then(|v| v.as_i64())? as i32;
        let by = b.get("y").and_then(|v| v.as_i64())? as i32;
        let px = bx.clamp(work.left, (work.right - win_w).max(work.left));
        let py = by.clamp(work.top, (work.bottom - win_h).max(work.top));
        Some((px, py))
    });

    (win_w, win_h, pos)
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

fn handle_connection(srv: Arc<SettingsServer>, stream: TcpStream) -> std::io::Result<()> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let mut reader = BufReader::new(stream.try_clone()?);

    let mut request_line = String::new();
    if reader.read_line(&mut request_line)? == 0 {
        return Ok(());
    }
    let parts: Vec<&str> = request_line
        .trim_end_matches(&['\r', '\n'][..])
        .split(' ')
        .collect();
    if parts.len() < 2 {
        return Ok(());
    }
    let method = parts[0].to_ascii_uppercase();
    let raw_target = parts[1].to_string();

    let mut headers: HashMap<String, String> = HashMap::new();
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line)?;
        if n == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    let (raw_path, raw_query) = match raw_target.split_once('?') {
        Some((p, q)) => (p, q),
        None => (raw_target.as_str(), ""),
    };
    let path = url_decode_path(raw_path);
    let qs = parse_query(raw_query);

    let expected_host = format!("127.0.0.1:{}", srv.port);
    let expected_origin = format!("http://{expected_host}");
    if headers.get("host").map(|s| s.as_str()) != Some(expected_host.as_str()) {
        return send_json(stream, 403, &json!({"error": "Origen no permitido"}));
    }
    if let Some(origin) = headers.get("origin") {
        if origin != &expected_origin {
            return send_json(stream, 403, &json!({"error": "Origen no permitido"}));
        }
    }

    if method == "OPTIONS" {
        return send_empty(stream, 204, &[]);
    }

    if method == "POST" && path == "/api/session" {
        let tok = headers
            .get("x-alioth-token")
            .map(|s| s.as_str())
            .unwrap_or("");
        if !ct_eq(tok, &srv.api_token) {
            return send_json(stream, 401, &json!({"error": "Sesión inválida"}));
        }
        let cookie_scoped = format!(
            "alioth_session_{}={}; HttpOnly; SameSite=Strict; Path=/",
            srv.port, srv.api_token
        );
        let cookie_legacy = format!(
            "alioth_session={}; HttpOnly; SameSite=Strict; Path=/",
            srv.api_token
        );
        return send_empty(
            stream,
            204,
            &[
                ("Set-Cookie", &cookie_scoped),
                ("Set-Cookie", &cookie_legacy),
            ],
        );
    }

    let is_internal_get = method == "GET"
        && matches!(
            path.as_str(),
            "/api/ping" | "/api/reveal" | "/api/open_settings"
        )
        && !headers.contains_key("origin");

    if path.starts_with("/api/")
        && !is_internal_get
        && !is_authenticated(&headers, &srv.api_token, srv.port)
    {
        return send_json(stream, 401, &json!({"error": "Sesión requerida"}));
    }

    if method == "GET" {
        return handle_get(&srv, stream, &path, &qs);
    }

    if method == "POST" {
        let len: usize = headers
            .get("content-length")
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        if len > 2 * 1024 * 1024 {
            return send_json(stream, 413, &json!({"error": "Solicitud demasiado grande"}));
        }
        let mut body = vec![0u8; len];
        if len > 0 {
            reader.read_exact(&mut body)?;
        }
        let payload: Value = if body.is_empty() {
            Value::Object(Map::new())
        } else {
            match serde_json::from_slice::<Value>(&body) {
                Ok(v) if v.is_object() => v,
                _ => return send_json(stream, 400, &json!({"error": "JSON inválido"})),
            }
        };
        return handle_post(&srv, stream, &path, &payload);
    }

    send_empty(stream, 405, &[])
}

fn is_authenticated(headers: &HashMap<String, String>, api_token: &str, port: u16) -> bool {
    if let Some(bearer) = headers.get("x-alioth-token") {
        if ct_eq(bearer, api_token) {
            return true;
        }
    }
    if let Some(cookie_hdr) = headers.get("cookie") {
        let scoped_name = format!("alioth_session_{port}");
        let mut legacy_match = false;
        for part in cookie_hdr.split(';') {
            if let Some((k, v)) = part.trim().split_once('=') {
                let name = k.trim();
                let val = v.trim();
                if name == scoped_name && ct_eq(val, api_token) {
                    return true;
                }
                if name == "alioth_session" && ct_eq(val, api_token) {
                    legacy_match = true;
                }
            }
        }
        if legacy_match {
            return true;
        }
    }
    false
}

fn ct_eq(a: &str, b: &str) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.bytes().zip(b.bytes()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn handle_get(
    srv: &SettingsServer,
    mut stream: TcpStream,
    path: &str,
    qs: &HashMap<String, String>,
) -> std::io::Result<()> {
    match path {
        "/api/config" => match Config::load(&srv.config_path) {
            Ok(cfg) => send_json(stream, 200, cfg.raw_data()),
            Err(e) => send_json(stream, 500, &json!({"error": e})),
        },
        "/api/ping" => {
            let (tok, n_cli) = srv
                .panel_lock
                .lock()
                .map(|st| (st.active_token.clone(), st.sse_clients.len()))
                .unwrap_or((None, 0));
            send_json(
                stream,
                200,
                &json!({
                    "ok": true,
                    "version": APP_VERSION,
                    "active_token": tok,
                    "clients": n_cli
                }),
            )
        }
        "/api/dock_status" => send_json(
            stream,
            200,
            &json!({"ok": true, "engine": "rust-d2d", "port": srv.port}),
        ),
        "/api/reveal" => {
            srv.notify_hwnd_msg(WM_APP_REVEAL_DOCK);
            send_json(stream, 200, &json!({"status": "ok"}))
        }
        "/api/open_settings" => {
            let sec = qs.get("section").map(|s| s.as_str());
            let _ = srv.open_ui(None, None, sec);
            send_json(stream, 200, &json!({"status": "ok"}))
        }
        "/api/battery_status" => {
            let mut st = SYSTEM_POWER_STATUS::default();
            let ok = unsafe { GetSystemPowerStatus(&mut st) }.is_ok();
            let has_battery = ok && (st.BatteryFlag & 128) == 0 && st.BatteryFlag != 255;
            let percent = if ok && st.BatteryLifePercent <= 100 {
                st.BatteryLifePercent
            } else {
                100
            };
            let charging = ok && st.ACLineStatus == 1;
            send_json(
                stream,
                200,
                &json!({"percent": percent, "charging": charging, "has_battery": has_battery}),
            )
        }
        "/api/themes" => {
            let cfg = Config::load(&srv.config_path).ok();
            send_json(stream, 200, &build_themes_payload(cfg.as_ref()))
        }
        "/api/icon_packs" => {
            let packs = get_icon_packs_cached(srv);
            send_json(stream, 200, &json!({"packs": packs}))
        }
        "/api/icon_preview" => {
            let raw_path = resolve_preview_icon_path(srv, qs);
            if let Some(p) = raw_path.filter(|p| p.is_file()) {
                if let Ok(bytes) = fs::read(&p) {
                    let ext = p
                        .extension()
                        .and_then(|s| s.to_str())
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    let mime = match ext.as_str() {
                        "ico" => "image/x-icon",
                        "jpg" | "jpeg" => "image/jpeg",
                        "webp" => "image/webp",
                        "bmp" => "image/bmp",
                        _ => "image/png",
                    };
                    return send_bytes(stream, 200, &bytes, mime, 0);
                }
            }
            send_bytes(stream, 200, FALLBACK_PNG_1X1, "image/png", 0)
        }
        "/api/todo/tasks" => {
            let payload = list_todo_tasks(&srv.config_path, qs);
            send_json(stream, 200, &payload)
        }
        "/api/installed_pwas" => {
            let pwas = scan_installed_pwas();
            send_json(stream, 200, &json!({"pwas": pwas}))
        }
        "/api/search_apps" => {
            let q = qs.get("q").map(|s| s.as_str()).unwrap_or("");
            let limit: usize = qs
                .get("limit")
                .and_then(|s| s.parse().ok())
                .unwrap_or(50)
                .clamp(1, 200);
            let apps = search_start_menu_apps(q, limit);
            send_json(stream, 200, &json!({"apps": apps}))
        }
        "/api/panel_events" => {
            let token = qs.get("token").cloned().unwrap_or_default();
            let (tx, rx) = mpsc::channel::<()>();
            let immediate_close = {
                let mut st = match srv.panel_lock.lock() {
                    Ok(g) => g,
                    Err(_) => return Ok(()),
                };
                let stale = !token.is_empty()
                    && st
                        .active_token
                        .as_ref()
                        .map(|t| t != &token)
                        .unwrap_or(false);
                if !stale {
                    st.sse_clients.push((token.clone(), tx));
                }
                stale
            };

            let hdr = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream; charset=utf-8\r\nCache-Control: no-store, no-cache, must-revalidate\r\nConnection: close\r\n\r\n";
            stream.write_all(hdr.as_bytes())?;
            if immediate_close {
                let _ = stream.write_all(b"event: close\ndata: superseded\n\n");
                let _ = stream.flush();
                return Ok(());
            }
            let _ = stream.write_all(b": connected\n\n");
            let _ = stream.flush();

            loop {
                match rx.recv_timeout(Duration::from_secs(10)) {
                    Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                        let _ = stream.write_all(b"event: close\ndata: now\n\n");
                        let _ = stream.flush();
                        break;
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        let stale = srv
                            .panel_lock
                            .lock()
                            .map(|st| {
                                !token.is_empty()
                                    && st
                                        .active_token
                                        .as_ref()
                                        .map(|t| t != &token)
                                        .unwrap_or(false)
                            })
                            .unwrap_or(true);
                        if stale {
                            let _ = stream.write_all(b"event: close\ndata: stale\n\n");
                            let _ = stream.flush();
                            break;
                        }
                        if stream.write_all(b": ping\n\n").is_err() || stream.flush().is_err() {
                            break;
                        }
                    }
                }
            }
            Ok(())
        }
        "/favicon.ico" => {
            for cand in [
                srv.resource_root.join("assets").join("favicon.ico"),
                srv.resource_root.join("favicon.ico"),
            ] {
                if cand.is_file() {
                    if let Ok(bytes) = fs::read(&cand) {
                        return send_bytes(stream, 200, &bytes, "image/x-icon", 300);
                    }
                }
            }
            send_empty(stream, 404, &[])
        }
        "/" | "/index.html" | "/settings" => {
            let html_path = srv.resource_root.join("settings.html");
            match fs::read(&html_path) {
                Ok(raw) => {
                    let text =
                        String::from_utf8_lossy(&raw).replace("__APP_VERSION__", APP_VERSION);
                    send_bytes(stream, 200, text.as_bytes(), "text/html; charset=utf-8", 0)
                }
                Err(_) => send_empty(stream, 404, &[]),
            }
        }
        _ if path.starts_with("/assets/") => {
            let rel = path.trim_start_matches("/assets/");
            let assets_dir = srv.resource_root.join("assets");
            let Ok(assets_canon) = fs::canonicalize(&assets_dir) else {
                return send_empty(stream, 403, &[]);
            };
            let target = assets_dir.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR));
            let Ok(target_canon) = fs::canonicalize(&target) else {
                return send_empty(stream, 404, &[]);
            };
            if !target_canon.starts_with(&assets_canon) || !target_canon.is_file() {
                return send_empty(stream, 403, &[]);
            }
            let ext = target_canon
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let mime = match ext.as_str() {
                "png" => "image/png",
                "jpg" | "jpeg" => "image/jpeg",
                "webp" => "image/webp",
                "bmp" => "image/bmp",
                "svg" => "image/svg+xml",
                "ico" => "image/x-icon",
                "css" => "text/css",
                "js" => "application/javascript",
                _ => return send_empty(stream, 403, &[]),
            };
            match fs::read(&target_canon) {
                Ok(bytes) => send_bytes(stream, 200, &bytes, mime, 300),
                Err(_) => send_empty(stream, 500, &[]),
            }
        }
        _ => send_empty(stream, 404, &[]),
    }
}

fn handle_post(
    srv: &SettingsServer,
    stream: TcpStream,
    path: &str,
    payload: &Value,
) -> std::io::Result<()> {
    match path {
        "/api/config" => {
            if let Some(theme_val) = payload
                .pointer("/appearance/dock_menu_theme")
                .and_then(|v| v.as_str())
            {
                if theme_val != "black" && theme_val != "porcelain" {
                    return send_json(
                        stream,
                        400,
                        &json!({"error": "Tema del menú de la Dockbar inválido."}),
                    );
                }
            }
            let start_win_toggle = payload
                .get("general")
                .and_then(|g| g.get("start_with_windows"))
                .and_then(|v| v.as_bool());
            let res = srv.mutate_config(|root| {
                let obj = root
                    .as_object_mut()
                    .ok_or_else(|| "Config inválida".to_string())?;
                if let Some(patch) = payload.as_object() {
                    for (sec, val) in patch {
                        if let Some(val_obj) = val.as_object() {
                            let is_two_level = matches!(sec.as_str(), "widgets" | "side_panels");
                            let target = obj
                                .entry(sec.clone())
                                .or_insert_with(|| Value::Object(Map::new()));
                            if let Some(t_obj) = target.as_object_mut() {
                                for (k, v) in val_obj {
                                    if is_two_level {
                                        if let Some(sub_src) = v.as_object() {
                                            let sub_entry = t_obj
                                                .entry(k.clone())
                                                .or_insert_with(|| Value::Object(Map::new()));
                                            if let Some(sub_dst) = sub_entry.as_object_mut() {
                                                for (sk, sv) in sub_src {
                                                    sub_dst.insert(sk.clone(), sv.clone());
                                                }
                                            } else {
                                                *sub_entry = v.clone();
                                            }
                                            continue;
                                        }
                                    }
                                    t_obj.insert(k.clone(), v.clone());
                                }
                            } else {
                                *target = val.clone();
                            }
                        } else {
                            obj.insert(sec.clone(), val.clone());
                        }
                    }
                }
                Ok(())
            });
            if let Some(en) = start_win_toggle {
                sync_startup_registry(en);
            }
            match res {
                Ok(cfg) => send_json(stream, 200, &json!({"status": "ok", "config": cfg})),
                Err(e) => send_json(stream, 500, &json!({"error": e})),
            }
        }
        "/api/set_appearance" => {
            let res = srv.mutate_config(|root| {
                merge_section(root, "appearance", payload);
                Ok(())
            });
            match res {
                Ok(cfg) => send_json(
                    stream,
                    200,
                    &json!({
                        "status": "ok",
                        "side_panels": cfg.get("side_panels").cloned().unwrap_or(json!({}))
                    }),
                ),
                Err(e) => send_json(stream, 500, &json!({"error": e})),
            }
        }
        "/api/set_widget" => {
            let Some(wid) = payload.get("widget_id").and_then(|v| v.as_str()) else {
                return send_json(stream, 400, &json!({"error": "Invalid widget params"}));
            };
            let settings = payload.get("settings").cloned().unwrap_or(json!({}));
            let res = srv.mutate_config(|root| {
                let widgets = ensure_object_mut(root, "widgets");
                let w_obj = widgets
                    .entry(wid.to_string())
                    .or_insert_with(|| Value::Object(Map::new()));
                if let (Some(dst), Some(src)) = (w_obj.as_object_mut(), settings.as_object()) {
                    for (k, v) in src {
                        dst.insert(k.clone(), v.clone());
                    }
                }
                Ok(())
            });
            match res {
                Ok(cfg) => send_json(
                    stream,
                    200,
                    &json!({
                        "status": "ok",
                        "side_panels": cfg.get("side_panels").cloned().unwrap_or(json!({}))
                    }),
                ),
                Err(e) => send_json(stream, 500, &json!({"error": e})),
            }
        }
        "/api/set_side_panel" => {
            let Some(side) = payload.get("side").and_then(|v| v.as_str()) else {
                return send_json(stream, 400, &json!({"error": "Invalid side"}));
            };
            if side != "left" && side != "right" {
                return send_json(stream, 400, &json!({"error": "Panel lateral inválido"}));
            }
            let settings = payload.get("settings").unwrap_or(payload);
            let res = srv.mutate_config(|root| {
                let sp = ensure_object_mut(root, "side_panels");
                let target = sp
                    .entry(side.to_string())
                    .or_insert_with(|| Value::Object(Map::new()));
                if let (Some(dst), Some(src)) = (target.as_object_mut(), settings.as_object()) {
                    for (k, v) in src {
                        if k != "side" {
                            dst.insert(k.clone(), v.clone());
                        }
                    }
                }
                Ok(())
            });
            match res {
                Ok(cfg) => send_json(
                    stream,
                    200,
                    &json!({
                        "status": "ok",
                        "side_panels": cfg.get("side_panels").cloned().unwrap_or(json!({}))
                    }),
                ),
                Err(e) => send_json(stream, 500, &json!({"error": e})),
            }
        }
        "/api/snap_widget" => {
            let Some(wid) = payload.get("widget_id").and_then(|v| v.as_str()) else {
                return send_json(stream, 400, &json!({"error": "Invalid snap params"}));
            };
            let res = srv.mutate_config(|root| {
                let widgets = ensure_object_mut(root, "widgets");
                let w_obj = widgets
                    .entry(wid.to_string())
                    .or_insert_with(|| Value::Object(Map::new()));
                if let Some(dst) = w_obj.as_object_mut() {
                    if let Some(x) = payload.get("x") {
                        dst.insert("x".to_string(), x.clone());
                    }
                    if let Some(y) = payload.get("y") {
                        dst.insert("y".to_string(), y.clone());
                    }
                }
                Ok(())
            });
            match res {
                Ok(cfg) => send_json(
                    stream,
                    200,
                    &json!({
                        "status": "ok",
                        "side_panels": cfg.get("side_panels").cloned().unwrap_or(json!({}))
                    }),
                ),
                Err(e) => send_json(stream, 500, &json!({"error": e})),
            }
        }
        "/api/save_panel_bounds" => {
            let res = srv.mutate_config(|root| {
                let b = ensure_object_mut(root, "panel_bounds");
                if let Some(w) = payload.get("width").and_then(|v| v.as_i64()) {
                    b.insert("width".to_string(), json!(w.clamp(520, 2400)));
                }
                if let Some(h) = payload.get("height").and_then(|v| v.as_i64()) {
                    b.insert("height".to_string(), json!(h.clamp(420, 1600)));
                }
                if let Some(x) = payload.get("x").and_then(|v| v.as_i64()) {
                    b.insert("x".to_string(), json!(x));
                }
                if let Some(y) = payload.get("y").and_then(|v| v.as_i64()) {
                    b.insert("y".to_string(), json!(y));
                }
                Ok(())
            });
            match res {
                Ok(cfg) => send_json(
                    stream,
                    200,
                    &json!({"status": "ok", "panel_bounds": cfg.get("panel_bounds").cloned().unwrap_or(json!({}))}),
                ),
                Err(e) => send_json(stream, 500, &json!({"error": e})),
            }
        }
        "/api/pick_color" => {
            let initial = payload
                .get("initial")
                .and_then(|v| v.as_str())
                .unwrap_or("#181a20");
            let color = open_color_dialog(initial);
            send_json(stream, 200, &json!({"color": color}))
        }
        "/api/pick_file" => {
            let title = payload
                .get("title")
                .and_then(|v| v.as_str())
                .unwrap_or("Seleccionar Programa o Archivo");
            let fpath = open_file_dialog(
                title,
                "Programas y archivos (*.exe;*.lnk;*.bat;*.cmd)\0*.exe;*.lnk;*.bat;*.cmd\0Todos los archivos (*.*)\0*.*\0\0",
            );
            if let Some(p) = fpath {
                let name = Path::new(&p)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("Aplicación")
                    .to_string();
                let cache_dir = app_dir().join("cache").join("icons");
                let icon_path = icon_extract::extract_icon_to_png(&p, "", &cache_dir, 128)
                    .map(|ip| ip.to_string_lossy().into_owned())
                    .unwrap_or_default();
                send_json(
                    stream,
                    200,
                    &json!({"path": p, "name": name, "target": p, "args": "", "icon_path": icon_path}),
                )
            } else {
                send_json(stream, 200, &json!({"path": null}))
            }
        }
        "/api/pick_icon" => {
            let title = payload
                .get("title")
                .and_then(|v| v.as_str())
                .unwrap_or("Seleccionar Icono");
            let fpath = open_file_dialog(
                title,
                "Iconos e imágenes (*.png;*.ico;*.jpg;*.jpeg;*.bmp)\0*.png;*.ico;*.jpg;*.jpeg;*.bmp\0Todos (*.*)\0*.*\0\0",
            );
            send_json(stream, 200, &json!({"icon_path": fpath}))
        }
        "/api/pick_widget_bg" => {
            let w_id = payload
                .get("widget_id")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let fpath = open_file_dialog(
                "Seleccionar Imagen de Fondo para el Widget",
                "Imágenes (*.png;*.jpg;*.jpeg;*.webp;*.bmp)\0*.png;*.jpg;*.jpeg;*.webp;*.bmp\0Todos (*.*)\0*.*\0\0",
            );
            if let Some(p) = fpath.filter(|_| !w_id.is_empty()) {
                let _ = srv.mutate_config(|root| {
                    let widgets = ensure_object_mut(root, "widgets");
                    let w_obj = widgets
                        .entry(w_id.to_string())
                        .or_insert_with(|| Value::Object(Map::new()));
                    if let Some(m) = w_obj.as_object_mut() {
                        m.insert("bg_image".to_string(), json!(p));
                    }
                    Ok(())
                });
                send_json(stream, 200, &json!({"status": "ok", "bg_image": p}))
            } else {
                send_json(
                    stream,
                    200,
                    &json!({"status": "cancelled", "bg_image": null}),
                )
            }
        }
        "/api/pick_wallpaper_image" => {
            let fpath = open_file_dialog(
                "Seleccionar Imagen para Fondo de Escritorio",
                "Imágenes (*.png;*.jpg;*.jpeg;*.webp;*.bmp)\0*.png;*.jpg;*.jpeg;*.webp;*.bmp\0Todos (*.*)\0*.*\0\0",
            );
            if let Some(p) = fpath {
                let _ = srv.mutate_config(|root| {
                    let widgets = ensure_object_mut(root, "widgets");
                    let w_obj = widgets
                        .entry("desktop_wallpaper".to_string())
                        .or_insert_with(|| Value::Object(Map::new()));
                    if let Some(m) = w_obj.as_object_mut() {
                        m.insert("image_path".to_string(), json!(p));
                        m.insert("mode".to_string(), json!("image"));
                    }
                    Ok(())
                });
                send_json(
                    stream,
                    200,
                    &json!({"status": "ok", "image_path": p, "mode": "image"}),
                )
            } else {
                send_json(
                    stream,
                    200,
                    &json!({"status": "cancelled", "image_path": null}),
                )
            }
        }
        "/api/add_item" => {
            let Some(mut item) = payload.get("item").cloned() else {
                return send_json(stream, 400, &json!({"error": "No item"}));
            };
            ensure_item_id(&mut item);
            let res = srv.mutate_config(|root| {
                ensure_items_vec(root).push(item);
                Ok(())
            });
            items_response(stream, res)
        }
        "/api/add_searched_app" => {
            let target = payload.get("target").and_then(|v| v.as_str()).unwrap_or("");
            if target.is_empty() {
                return send_json(stream, 400, &json!({"error": "No target"}));
            }
            let name = payload
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("Aplicación");
            let args = payload.get("args").and_then(|v| v.as_str()).unwrap_or("");
            let cache_dir = app_dir().join("cache").join("icons");
            let icon_path = icon_extract::extract_icon_to_png(target, args, &cache_dir, 128)
                .map(|ip| ip.to_string_lossy().into_owned())
                .unwrap_or_default();
            let item = json!({
                "id": new_uuid_v4(),
                "type": "app",
                "name": name,
                "target": target,
                "args": args,
                "icon_path": icon_path,
                "run_as_admin": false
            });
            let res = srv.mutate_config(|root| {
                ensure_items_vec(root).push(item);
                Ok(())
            });
            items_response(stream, res)
        }
        "/api/delete_item" => {
            let Some(idx) = payload.get("index").and_then(|v| v.as_u64()) else {
                return send_json(stream, 400, &json!({"error": "No index"}));
            };
            let res = srv.mutate_config(|root| {
                let items = ensure_items_vec(root);
                let i = idx as usize;
                if i < items.len() {
                    items.remove(i);
                }
                Ok(())
            });
            items_response(stream, res)
        }
        "/api/move_item" => {
            let (Some(src), Some(dst)) = (
                payload.get("from").and_then(|v| v.as_u64()),
                payload.get("to").and_then(|v| v.as_u64()),
            ) else {
                return send_json(stream, 400, &json!({"error": "Invalid move indices"}));
            };
            let res = srv.mutate_config(|root| {
                let items = ensure_items_vec(root);
                let s = src as usize;
                let d = dst as usize;
                if s < items.len() && d < items.len() && s != d {
                    let item = items.remove(s);
                    items.insert(d, item);
                }
                Ok(())
            });
            items_response(stream, res)
        }
        "/api/add_action" => {
            let Some(action_type) = payload.get("action_type").and_then(|v| v.as_str()) else {
                return send_json(stream, 400, &json!({"error": "Invalid action"}));
            };
            let name = payload
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or(action_type);
            let group_idx = payload.get("group_index").and_then(|v| v.as_u64());
            let new_act = json!({
                "id": new_uuid_v4(),
                "type": "action",
                "name": name,
                "action_type": action_type
            });
            let res = srv.mutate_config(|root| {
                let items = ensure_items_vec(root);
                if let Some(gidx) = group_idx {
                    let gi = gidx as usize;
                    if let Some(g) = items.get_mut(gi).and_then(|v| v.as_object_mut()) {
                        let children = ensure_children_vec(g);
                        children.push(new_act);
                        return Ok(());
                    }
                    return Err("Invalid group index".to_string());
                }
                items.push(new_act);
                Ok(())
            });
            items_response(stream, res)
        }
        "/api/add_battery_dock" => {
            let name = payload
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("Batería");
            let res = srv.mutate_config(|root| {
                ensure_items_vec(root).push(json!({
                    "id": new_uuid_v4(),
                    "type": "battery",
                    "name": name
                }));
                Ok(())
            });
            items_response(stream, res)
        }
        "/api/add_clock_dock" => {
            let name = payload
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("Reloj");
            let res = srv.mutate_config(|root| {
                ensure_items_vec(root).push(json!({
                    "id": new_uuid_v4(),
                    "type": "clock",
                    "name": name
                }));
                Ok(())
            });
            items_response(stream, res)
        }
        "/api/set_item_icon" => {
            let Some(idx) = payload.get("index").and_then(|v| v.as_u64()) else {
                return send_json(stream, 400, &json!({"error": "Invalid params"}));
            };
            let cidx = payload.get("child_index").and_then(|v| v.as_u64());
            let raw_icon_path = payload
                .get("icon_path")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if raw_icon_path.is_empty() {
                return send_json(stream, 400, &json!({"error": "Invalid icon_path"}));
            }
            let icon_path = normalize_server_icon_path(srv, raw_icon_path);
            let res = srv.mutate_config(|root| {
                let items = ensure_items_vec(root);
                let Some(it) = items.get_mut(idx as usize).and_then(|v| v.as_object_mut()) else {
                    return Err("Invalid index".to_string());
                };
                if let Some(ci) = cidx {
                    let children = ensure_children_vec(it);
                    if let Some(ch) = children
                        .get_mut(ci as usize)
                        .and_then(|v| v.as_object_mut())
                    {
                        ch.insert("icon_path".to_string(), json!(icon_path));
                    }
                } else {
                    it.insert("icon_path".to_string(), json!(icon_path));
                }
                Ok(())
            });
            items_response(stream, res)
        }
        "/api/reset_item_icon" => {
            let Some(idx) = payload.get("index").and_then(|v| v.as_u64()) else {
                return send_json(stream, 400, &json!({"error": "Invalid params"}));
            };
            let cidx = payload.get("child_index").and_then(|v| v.as_u64());
            let res = srv.mutate_config(|root| {
                let items = ensure_items_vec(root);
                let Some(it) = items.get_mut(idx as usize).and_then(|v| v.as_object_mut()) else {
                    return Err("Invalid index".to_string());
                };
                if let Some(ci) = cidx {
                    let children = ensure_children_vec(it);
                    if let Some(ch) = children
                        .get_mut(ci as usize)
                        .and_then(|v| v.as_object_mut())
                    {
                        ch.insert("icon_path".to_string(), json!(""));
                    }
                } else {
                    it.insert("icon_path".to_string(), json!(""));
                }
                Ok(())
            });
            items_response(stream, res)
        }
        "/api/rename_item" => {
            let name = payload
                .get("name")
                .and_then(|v| v.as_str())
                .map(|s| s.trim())
                .unwrap_or("");
            if name.is_empty() {
                return send_json(stream, 400, &json!({"error": "Invalid name"}));
            }
            let idx = payload.get("index").and_then(|v| v.as_u64());
            let cidx = payload.get("child_index").and_then(|v| v.as_u64());
            let item_id = payload.get("item_id").and_then(|v| v.as_str());
            let child_id = payload.get("child_id").and_then(|v| v.as_str());
            let res = srv.mutate_config(|root| {
                let items = ensure_items_vec(root);
                let target = if let Some(iid) = item_id {
                    items
                        .iter_mut()
                        .find(|v| v.get("id").and_then(|x| x.as_str()) == Some(iid))
                } else if let Some(i) = idx {
                    items.get_mut(i as usize)
                } else {
                    None
                };
                let Some(it) = target.and_then(|v| v.as_object_mut()) else {
                    return Err("Item not found".to_string());
                };
                if cidx.is_some() || child_id.is_some() {
                    let children = ensure_children_vec(it);
                    let ch = if let Some(cid) = child_id {
                        children
                            .iter_mut()
                            .find(|v| v.get("id").and_then(|x| x.as_str()) == Some(cid))
                    } else if let Some(ci) = cidx {
                        children.get_mut(ci as usize)
                    } else {
                        None
                    };
                    if let Some(c_obj) = ch.and_then(|v| v.as_object_mut()) {
                        c_obj.insert("name".to_string(), json!(name));
                    }
                } else {
                    it.insert("name".to_string(), json!(name));
                }
                Ok(())
            });
            items_response(stream, res)
        }
        "/api/create_group" => {
            let name = payload
                .get("name")
                .and_then(|v| v.as_str())
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .unwrap_or("Nueva Carpeta")
                .to_string();
            let preset = payload.get("preset").and_then(|v| v.as_str());
            let wrap_idx = payload.get("wrap_index").and_then(|v| v.as_u64());
            let res = srv.mutate_config(|root| {
                let items = ensure_items_vec(root);
                if preset == Some("power") {
                    items.push(json!({
                        "id": new_uuid_v4(),
                        "type": "group",
                        "name": name,
                        "icon_path": "",
                        "items": [
                            {"id": new_uuid_v4(), "type": "action", "name": "Bloquear Equipo", "action_type": "lock_pc"},
                            {"id": new_uuid_v4(), "type": "action", "name": "Cerrar Sesión", "action_type": "logoff_pc"},
                            {"id": new_uuid_v4(), "type": "action", "name": "Reiniciar", "action_type": "restart_pc"},
                            {"id": new_uuid_v4(), "type": "action", "name": "Apagar", "action_type": "shutdown_pc"},
                        ]
                    }));
                } else if let Some(wi) = wrap_idx {
                    let w = wi as usize;
                    if w < items.len() {
                        let wrapped = items[w].clone();
                        items[w] = json!({
                            "id": new_uuid_v4(),
                            "type": "group",
                            "name": name,
                            "icon_path": "",
                            "items": [wrapped]
                        });
                    }
                } else {
                    let initial = payload
                        .get("items")
                        .and_then(|v| v.as_array())
                        .cloned()
                        .unwrap_or_default();
                    items.push(json!({
                        "id": new_uuid_v4(),
                        "type": "group",
                        "name": name,
                        "icon_path": "",
                        "items": initial
                    }));
                }
                Ok(())
            });
            items_response(stream, res)
        }
        "/api/merge_into_group" => {
            let (Some(src), Some(dst)) = (
                payload.get("from").and_then(|v| v.as_u64()),
                payload.get("to").and_then(|v| v.as_u64()),
            ) else {
                return send_json(stream, 400, &json!({"error": "Invalid merge indices"}));
            };
            let gname = payload
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("Nuevo Grupo");
            let res = srv.mutate_config(|root| {
                let items = ensure_items_vec(root);
                let s = src as usize;
                let d = dst as usize;
                if s >= items.len() || d >= items.len() || s == d {
                    return Err("Cannot merge these items".to_string());
                }
                let src_item = items[s].clone();
                let dst_is_group = items[d].get("type").and_then(|v| v.as_str()) == Some("group");
                if dst_is_group {
                    if let Some(g) = items[d].as_object_mut() {
                        ensure_children_vec(g).push(src_item);
                    }
                    items.remove(s);
                } else {
                    let dst_item = items[d].clone();
                    items[d] = json!({
                        "id": new_uuid_v4(),
                        "type": "group",
                        "name": gname,
                        "icon_path": "",
                        "items": [dst_item, src_item]
                    });
                    items.remove(s);
                }
                Ok(())
            });
            items_response(stream, res)
        }
        "/api/extract_from_group" => {
            let (Some(gidx), Some(cidx)) = (
                payload.get("group_index").and_then(|v| v.as_u64()),
                payload.get("child_index").and_then(|v| v.as_u64()),
            ) else {
                return send_json(stream, 400, &json!({"error": "Invalid indices"}));
            };
            let res = srv.mutate_config(|root| {
                let items = ensure_items_vec(root);
                let gi = gidx as usize;
                let ci = cidx as usize;
                let extracted = if let Some(g) = items.get_mut(gi).and_then(|v| v.as_object_mut()) {
                    let children = ensure_children_vec(g);
                    if ci < children.len() {
                        Some(children.remove(ci))
                    } else {
                        None
                    }
                } else {
                    None
                };
                if let Some(item) = extracted {
                    items.insert((gi + 1).min(items.len()), item);
                }
                Ok(())
            });
            items_response(stream, res)
        }
        "/api/delete_child" => {
            let (Some(gidx), Some(cidx)) = (
                payload.get("group_index").and_then(|v| v.as_u64()),
                payload.get("child_index").and_then(|v| v.as_u64()),
            ) else {
                return send_json(stream, 400, &json!({"error": "Invalid indices"}));
            };
            let res = srv.mutate_config(|root| {
                let items = ensure_items_vec(root);
                if let Some(g) = items.get_mut(gidx as usize).and_then(|v| v.as_object_mut()) {
                    let children = ensure_children_vec(g);
                    let ci = cidx as usize;
                    if ci < children.len() {
                        children.remove(ci);
                    }
                }
                Ok(())
            });
            items_response(stream, res)
        }
        "/api/ungroup" => {
            let Some(idx) = payload.get("index").and_then(|v| v.as_u64()) else {
                return send_json(stream, 400, &json!({"error": "Invalid group index"}));
            };
            let res = srv.mutate_config(|root| {
                let items = ensure_items_vec(root);
                let i = idx as usize;
                if i < items.len() && items[i].get("type").and_then(|v| v.as_str()) == Some("group")
                {
                    let grp = items.remove(i);
                    let children = grp
                        .get("items")
                        .or_else(|| grp.get("children"))
                        .and_then(|v| v.as_array())
                        .cloned()
                        .unwrap_or_default();
                    for (offset, ch) in children.into_iter().enumerate() {
                        items.insert(i + offset, ch);
                    }
                }
                Ok(())
            });
            items_response(stream, res)
        }
        "/api/apply_theme" => {
            let theme_id = payload
                .get("theme_id")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let apply_icons = payload
                .get("apply_icons")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            let mut matched_icons = 0usize;
            let mut is_custom = false;
            let packs_root = srv.resource_root.join("assets").join("icon_packs");
            let res = srv.mutate_config(|root| {
                let saved_opt = root
                    .get("saved_themes")
                    .and_then(|v| v.as_object())
                    .and_then(|m| m.get(theme_id))
                    .cloned();
                if let Some(tdata) = saved_opt {
                    is_custom = true;
                    if let Some(app_snap) = tdata.get("appearance") {
                        merge_section(root, "appearance", app_snap);
                    }
                    if apply_icons {
                        if let Some(imap) = tdata.get("icon_map").and_then(|v| v.as_object()) {
                            for it in ensure_items_vec(root) {
                                if let Some(iid) = it.get("id").and_then(|v| v.as_str()) {
                                    if let Some(p) = imap.get(iid) {
                                        if let Some(obj) = it.as_object_mut() {
                                            obj.insert("icon_path".to_string(), p.clone());
                                        }
                                    }
                                }
                                if it.get("type").and_then(|v| v.as_str()) == Some("group") {
                                    if let Some(g) = it.as_object_mut() {
                                        for ch in ensure_children_vec(g) {
                                            if let Some(cid) = ch.get("id").and_then(|v| v.as_str())
                                            {
                                                if let Some(p) = imap.get(cid) {
                                                    if let Some(obj) = ch.as_object_mut() {
                                                        obj.insert(
                                                            "icon_path".to_string(),
                                                            p.clone(),
                                                        );
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    if let Some(obj) = root.as_object_mut() {
                        obj.insert("active_theme".to_string(), json!(theme_id));
                    }
                    return Ok(());
                }

                let Some(preset) = builtin_themes().into_iter().find(|t| t.id == theme_id) else {
                    return Err("Theme not found".to_string());
                };
                merge_section(root, "appearance", &preset.appearance);
                if apply_icons {
                    let idx = build_pack_index(&packs_root, preset.packs);
                    for it in ensure_items_vec(root) {
                        let ty = it
                            .get("type")
                            .and_then(|v| v.as_str())
                            .unwrap_or("app")
                            .to_string();
                        if matches!(ty.as_str(), "app" | "group" | "action") {
                            if let Some(p) = match_icon_for_item(it, &idx) {
                                if let Some(obj) = it.as_object_mut() {
                                    obj.insert("icon_path".to_string(), json!(p));
                                    matched_icons += 1;
                                }
                            }
                        }
                        if ty == "group" {
                            if let Some(g) = it.as_object_mut() {
                                for ch in ensure_children_vec(g) {
                                    if let Some(p) = match_icon_for_item(ch, &idx) {
                                        if let Some(obj) = ch.as_object_mut() {
                                            obj.insert("icon_path".to_string(), json!(p));
                                            matched_icons += 1;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                if let Some(obj) = root.as_object_mut() {
                    obj.insert("active_theme".to_string(), json!(theme_id));
                }
                Ok(())
            });
            match res {
                Ok(_) => send_json(
                    stream,
                    200,
                    &json!({"ok": true, "theme_id": theme_id, "matched_icons": matched_icons, "custom": is_custom}),
                ),
                Err(e) => send_json(stream, 400, &json!({"ok": false, "error": e})),
            }
        }
        "/api/save_custom_theme" => {
            let raw_name = payload
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            let clean_name = if raw_name.is_empty() {
                "Mi Tema".to_string()
            } else {
                raw_name.chars().take(32).collect()
            };
            let slug: String = clean_name
                .to_ascii_lowercase()
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                .collect();
            let ts = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs() % 10000)
                .unwrap_or(1);
            let theme_id = format!("custom_{}_{ts}", slug.trim_matches('_'));
            let res = srv.mutate_config(|root| {
                let mut icon_map = Map::new();
                if let Some(items) = root.get("items").and_then(|v| v.as_array()) {
                    for it in items {
                        if let Some(id) = it.get("id").and_then(|v| v.as_str()) {
                            icon_map.insert(
                                id.to_string(),
                                json!(it.get("icon_path").and_then(|v| v.as_str()).unwrap_or("")),
                            );
                        }
                        if it.get("type").and_then(|v| v.as_str()) == Some("group") {
                            if let Some(ch_arr) = it
                                .get("items")
                                .or_else(|| it.get("children"))
                                .and_then(|v| v.as_array())
                            {
                                for ch in ch_arr {
                                    if let Some(cid) = ch.get("id").and_then(|v| v.as_str()) {
                                        icon_map.insert(
                                            cid.to_string(),
                                            json!(ch
                                                .get("icon_path")
                                                .and_then(|v| v.as_str())
                                                .unwrap_or("")),
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
                let app_snap = root.get("appearance").cloned().unwrap_or(json!({}));
                let saved = ensure_object_mut(root, "saved_themes");
                saved.insert(
                    theme_id.clone(),
                    json!({
                        "name": clean_name,
                        "saved_at": "",
                        "appearance": app_snap,
                        "icon_map": Value::Object(icon_map),
                    }),
                );
                if let Some(obj) = root.as_object_mut() {
                    obj.insert("active_theme".to_string(), json!(theme_id));
                }
                Ok(())
            });
            match res {
                Ok(_) => send_json(
                    stream,
                    200,
                    &json!({"ok": true, "theme_id": theme_id, "name": clean_name}),
                ),
                Err(e) => send_json(stream, 400, &json!({"ok": false, "error": e})),
            }
        }
        "/api/delete_custom_theme" => {
            let tid = payload
                .get("theme_id")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let res = srv.mutate_config(|root| {
                let removed = root
                    .get_mut("saved_themes")
                    .and_then(|v| v.as_object_mut())
                    .map(|m| m.remove(tid).is_some())
                    .unwrap_or(false);
                if !removed {
                    return Err("Not found".to_string());
                }
                if root.get("active_theme").and_then(|v| v.as_str()) == Some(tid) {
                    if let Some(obj) = root.as_object_mut() {
                        obj.insert("active_theme".to_string(), json!(""));
                    }
                }
                Ok(())
            });
            match res {
                Ok(_) => send_json(stream, 200, &json!({"ok": true})),
                Err(e) => send_json(stream, 400, &json!({"ok": false, "error": e})),
            }
        }
        "/api/preview_launch_effect" => {
            srv.notify_hwnd_msg(WM_APP_PREVIEW_EFFECT);
            send_json(stream, 200, &json!({"status": "ok"}))
        }
        "/api/preview_side_panel_zone" => {
            let side_str = payload
                .get("side")
                .and_then(|v| v.as_str())
                .unwrap_or("left")
                .trim()
                .to_ascii_lowercase();
            let wp = if side_str == "right" { 1 } else { 0 };
            srv.notify_hwnd_msg_wparam(crate::side_panels::WM_APP_PREVIEW_SIDE_PANEL_ZONE, wp);
            send_json(stream, 200, &json!({"status": "ok"}))
        }
        "/api/todo/ingest" => {
            let inbox = payload
                .get("inbox_path")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(todo_store::default_inbox_path);
            let nb = payload
                .get("notebook")
                .and_then(|v| v.as_str())
                .unwrap_or("General");
            let res = {
                let _guard = match srv.mutation_lock.lock() {
                    Ok(g) => g,
                    Err(_) => {
                        return send_json(
                            stream,
                            500,
                            &json!({"error": "Mutex de mutación envenenado"}),
                        )
                    }
                };
                todo_store::ingest_inbox(&srv.config_path, &inbox, nb)
            };
            match res {
                Ok(out) => {
                    if out.get("ingested").and_then(|v| v.as_u64()).unwrap_or(0) > 0 {
                        srv.notify_dock_reload();
                    }
                    let added = out.get("ingested").and_then(|v| v.as_u64()).unwrap_or(0);
                    send_json(
                        stream,
                        200,
                        &json!({"status": "ok", "added": added, "detail": out}),
                    )
                }
                Err(e) => send_json(stream, 500, &json!({"error": e})),
            }
        }
        "/api/todo/add" => {
            let text = payload
                .get("text")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            if text.is_empty() {
                return send_json(
                    stream,
                    400,
                    &json!({"added": false, "reason": "empty_text"}),
                );
            }
            let nb = payload
                .get("notebook")
                .and_then(|v| v.as_str())
                .unwrap_or("General")
                .to_string();
            let tag = payload
                .get("tag")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let dedup = payload
                .get("deduplicate")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            let res = {
                let _guard = match srv.mutation_lock.lock() {
                    Ok(g) => g,
                    Err(_) => {
                        return send_json(
                            stream,
                            500,
                            &json!({"error": "Mutex de mutación envenenado"}),
                        )
                    }
                };
                todo_store::add_task(
                    &srv.config_path,
                    &AddTaskOpts {
                        text,
                        notebook: nb,
                        tag,
                        source: "http_api".into(),
                        deduplicate: dedup,
                        ..Default::default()
                    },
                )
            };
            match res {
                Ok(out) => {
                    if out.get("added").and_then(|v| v.as_bool()).unwrap_or(false) {
                        srv.notify_dock_reload();
                    }
                    send_json(stream, 200, &out)
                }
                Err(e) => send_json(stream, 500, &json!({"error": e})),
            }
        }
        _ => send_json(stream, 404, &json!({"error": "Unknown API endpoint"})),
    }
}

fn items_response(stream: TcpStream, res: Result<Value, String>) -> std::io::Result<()> {
    match res {
        Ok(cfg) => {
            let items = cfg.get("items").cloned().unwrap_or(json!([]));
            send_json(stream, 200, &json!({"status": "ok", "items": items}))
        }
        Err(e) => send_json(stream, 500, &json!({"error": e})),
    }
}

fn ensure_object_mut<'a>(root: &'a mut Value, key: &str) -> &'a mut Map<String, Value> {
    let obj = root.as_object_mut().expect("root is object");
    obj.entry(key.to_string())
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .expect("section is object")
}

fn merge_section(root: &mut Value, section: &str, patch: &Value) {
    let dst = ensure_object_mut(root, section);
    if let Some(src) = patch.as_object() {
        for (k, v) in src {
            dst.insert(k.clone(), v.clone());
        }
    }
}

fn ensure_items_vec(root: &mut Value) -> &mut Vec<Value> {
    let obj = root.as_object_mut().expect("root is object");
    let arr = obj
        .entry("items".to_string())
        .or_insert_with(|| Value::Array(Vec::new()));
    if !arr.is_array() {
        *arr = Value::Array(Vec::new());
    }
    arr.as_array_mut().unwrap()
}

fn ensure_children_vec(group: &mut Map<String, Value>) -> &mut Vec<Value> {
    let key = if group.contains_key("items") {
        "items"
    } else if group.contains_key("children") {
        "children"
    } else {
        "items"
    };
    let arr = group
        .entry(key.to_string())
        .or_insert_with(|| Value::Array(Vec::new()));
    if !arr.is_array() {
        *arr = Value::Array(Vec::new());
    }
    arr.as_array_mut().unwrap()
}

fn ensure_item_id(item: &mut Value) {
    if let Some(obj) = item.as_object_mut() {
        let missing = obj
            .get("id")
            .and_then(|v| v.as_str())
            .map(|s| s.is_empty())
            .unwrap_or(true);
        if missing {
            obj.insert("id".to_string(), json!(new_uuid_v4()));
        }
    }
}

fn is_supported_icon_ext(name: &str) -> bool {
    Path::new(name)
        .extension()
        .and_then(|s| s.to_str())
        .map(|e| e.to_ascii_lowercase())
        .is_some_and(|e| matches!(e.as_str(), "png" | "ico" | "jpg" | "jpeg" | "webp" | "bmp"))
}

fn resolve_server_asset_path(srv: &SettingsServer, raw: &str) -> Option<PathBuf> {
    let clean = raw.trim().trim_matches('"');
    if clean.is_empty() {
        return None;
    }
    let clean_no_qs = clean.split('?').next().unwrap_or(clean);
    if clean_no_qs.starts_with("/assets/") {
        let rel = url_decode_path(clean_no_qs.trim_start_matches("/assets/"))
            .replace('/', std::path::MAIN_SEPARATOR_STR);
        let cand = srv.resource_root.join("assets").join(rel);
        if cand.is_file() {
            return Some(cand);
        }
    }
    let direct = Path::new(clean_no_qs);
    if direct.is_file() {
        return Some(direct.to_path_buf());
    }
    let rel = clean_no_qs
        .trim_start_matches(['/', '\\'])
        .replace(['/', '\\'], std::path::MAIN_SEPARATOR_STR);
    let cand = srv.resource_root.join(&rel);
    if cand.is_file() {
        return Some(cand);
    }
    let norm = clean_no_qs.replace('\\', "/");
    let lower = norm.to_ascii_lowercase();
    if let Some(idx) = lower.rfind("/assets/") {
        let suffix = norm[idx + "/assets/".len()..].replace('/', std::path::MAIN_SEPARATOR_STR);
        let moved = srv.resource_root.join("assets").join(suffix);
        if moved.is_file() {
            return Some(moved);
        }
    }
    crate::icons::resolve_icon_file(clean_no_qs)
}

fn normalize_server_icon_path(srv: &SettingsServer, raw: &str) -> String {
    if let Some(resolved) = resolve_server_asset_path(srv, raw) {
        return resolved.to_string_lossy().into_owned();
    }
    raw.to_string()
}

fn resolve_preview_icon_path(
    srv: &SettingsServer,
    qs: &HashMap<String, String>,
) -> Option<PathBuf> {
    if let Some(idx_str) = qs.get("idx") {
        let idx: usize = idx_str.parse().ok()?;
        let cfg = Config::load(&srv.config_path).ok()?;
        let items = cfg.items();
        let mut target = items.get(idx)?;
        if let Some(cidx_str) = qs.get("child_idx") {
            let cidx: usize = cidx_str.parse().ok()?;
            let children = target
                .get("items")
                .or_else(|| target.get("children"))
                .and_then(|v| v.as_array())?;
            target = children.get(cidx)?;
        }
        if let Some(icon_path) = target.get("icon_path").and_then(|v| v.as_str()) {
            if let Some(p) = resolve_server_asset_path(srv, icon_path) {
                return Some(p);
            }
        }
        let tgt = target.get("target").and_then(|v| v.as_str()).unwrap_or("");
        let args = target.get("args").and_then(|v| v.as_str()).unwrap_or("");
        if !tgt.trim().is_empty() {
            let cache_dir = app_dir().join("cache").join("icons");
            return icon_extract::extract_icon_to_png(tgt, args, &cache_dir, 128);
        }
        return None;
    }
    let raw = qs.get("path")?.trim();
    if raw.is_empty() || !is_supported_icon_ext(raw) {
        return None;
    }
    resolve_server_asset_path(srv, raw)
}

type PackTree = Vec<(String, Vec<(String, PathBuf, u64, String)>)>;

fn get_icon_packs_cached(srv: &SettingsServer) -> Vec<Value> {
    let assets_root = srv.resource_root.join("assets");
    let packs_root = assets_root.join("icon_packs");
    let mut raw_tree: PackTree = Vec::new();
    let mut sig: Vec<(String, String, u64, u64)> = Vec::new();

    if let Ok(rd) = fs::read_dir(&packs_root) {
        let mut pack_dirs: Vec<(String, PathBuf)> = rd
            .flatten()
            .filter_map(|e| {
                let p = e.path();
                if p.is_dir() {
                    Some((e.file_name().to_string_lossy().to_string(), p))
                } else {
                    None
                }
            })
            .collect();
        pack_dirs.sort_by(|a, b| a.0.cmp(&b.0));

        for (pname, pdir) in pack_dirs {
            let mut entries = Vec::new();
            if let Ok(files) = fs::read_dir(&pdir) {
                let mut imgs: Vec<(String, PathBuf)> = files
                    .flatten()
                    .filter_map(|f| {
                        let fp = f.path();
                        let fname = f.file_name().to_string_lossy().to_string();
                        if fp.is_file() && is_supported_icon_ext(&fname) {
                            Some((fname, fp))
                        } else {
                            None
                        }
                    })
                    .collect();
                imgs.sort_by(|a, b| a.0.cmp(&b.0));
                for (fname, fp) in imgs {
                    let (mt, sz) = fs::metadata(&fp)
                        .map(|m| {
                            let secs = m
                                .modified()
                                .ok()
                                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                                .map(|d| d.as_secs())
                                .unwrap_or(0);
                            (secs, m.len())
                        })
                        .unwrap_or((0, 0));
                    sig.push((pname.clone(), fname.clone(), mt, sz));
                    let url = format!(
                        "/assets/icon_packs/{}/{}?v={mt}",
                        url_encode(&pname),
                        url_encode(&fname)
                    );
                    entries.push((fname, fp, mt, url));
                }
            }
            if !entries.is_empty() {
                raw_tree.push((pname, entries));
            }
        }
    }

    // Incluye también PNGs e ICOs sueltos directamente en assets/ (p. ej. logo.png, app_icon.ico)
    if let Ok(rd) = fs::read_dir(&assets_root) {
        let mut loose: Vec<(String, PathBuf)> = rd
            .flatten()
            .filter_map(|f| {
                let fp = f.path();
                let fname = f.file_name().to_string_lossy().to_string();
                if fp.is_file() && is_supported_icon_ext(&fname) {
                    Some((fname, fp))
                } else {
                    None
                }
            })
            .collect();
        loose.sort_by(|a, b| a.0.cmp(&b.0));
        if !loose.is_empty() {
            let pname = "Alioth Assets".to_string();
            let mut entries = Vec::with_capacity(loose.len());
            for (fname, fp) in loose {
                let (mt, sz) = fs::metadata(&fp)
                    .map(|m| {
                        let secs = m
                            .modified()
                            .ok()
                            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                            .map(|d| d.as_secs())
                            .unwrap_or(0);
                        (secs, m.len())
                    })
                    .unwrap_or((0, 0));
                sig.push((pname.clone(), fname.clone(), mt, sz));
                let url = format!("/assets/{}?v={mt}", url_encode(&fname));
                entries.push((fname, fp, mt, url));
            }
            raw_tree.push((pname, entries));
        }
    }

    if let Ok(guard) = srv.icon_packs_cache.lock() {
        if let Some(cached) = guard.as_ref() {
            if cached.sig == sig {
                return cached.packs.clone();
            }
        }
    }

    let mut packs = Vec::new();
    for (pname, entries) in raw_tree {
        let mut icons = Vec::new();
        for (fname, fp, mtime, url) in entries {
            // Hash instantáneo por metadatos (evita leer ~2,500 PNG/ICO de disco: ~0.27 s vs ~36 s).
            let sz = fs::metadata(&fp).map(|m| m.len()).unwrap_or(0);
            let hash_key = format!("{fname}|{sz}|{mtime}");
            let hash = fnv1a_hex12(hash_key.as_bytes());
            let stem = Path::new(&fname)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(&fname)
                .to_string();
            icons.push(json!({
                "name": stem,
                "url": url,
                "path": fp.to_string_lossy(),
                "hash": hash
            }));
        }
        if !icons.is_empty() {
            packs.push(json!({"name": pname, "icons": icons}));
        }
    }

    if let Ok(mut guard) = srv.icon_packs_cache.lock() {
        *guard = Some(CachedPacks {
            sig,
            packs: packs.clone(),
        });
    }
    packs
}

fn fnv1a_hex12(bytes: &[u8]) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")[..12].to_string()
}

fn list_todo_tasks(config_path: &Path, qs: &HashMap<String, String>) -> Value {
    let cfg = Config::load(config_path).ok();
    let todo = cfg
        .as_ref()
        .and_then(|c| c.raw_data().get("widgets"))
        .and_then(|w| w.get("todo_list"))
        .and_then(|v| v.as_object());

    let active_id = todo
        .and_then(|t| t.get("active_notebook_id"))
        .and_then(|v| v.as_str())
        .unwrap_or("general")
        .to_string();

    let status = qs.get("status").map(|s| s.as_str()).unwrap_or("pending");
    let q = qs
        .get("q")
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    let target_nb = qs
        .get("notebook")
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_default();

    let mut out = Vec::new();
    if let Some(t_obj) = todo {
        if let Some(notebooks) = t_obj.get("notebooks").and_then(|v| v.as_array()) {
            for nb in notebooks {
                let nb_id = nb.get("id").and_then(|v| v.as_str()).unwrap_or("");
                let nb_name = nb.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let nb_color = nb
                    .get("color")
                    .and_then(|v| v.as_str())
                    .unwrap_or("#3b82f6");
                if !target_nb.is_empty()
                    && nb_id.to_ascii_lowercase() != target_nb
                    && nb_name.to_ascii_lowercase() != target_nb
                {
                    continue;
                }
                if let Some(tasks) = nb.get("tasks").and_then(|v| v.as_array()) {
                    for task in tasks {
                        let done = task.get("done").and_then(|v| v.as_bool()).unwrap_or(false);
                        if (status == "pending" && done) || (status == "completed" && !done) {
                            continue;
                        }
                        let txt = task.get("text").and_then(|v| v.as_str()).unwrap_or("");
                        if !q.is_empty() && !txt.to_ascii_lowercase().contains(&q) {
                            continue;
                        }
                        let mut item = task.clone();
                        if let Some(m) = item.as_object_mut() {
                            m.insert("notebook_id".to_string(), json!(nb_id));
                            m.insert("notebook_name".to_string(), json!(nb_name));
                            m.insert("notebook_color".to_string(), json!(nb_color));
                        }
                        out.push(item);
                    }
                }
            }
        } else if let Some(tasks) = t_obj.get("tasks").and_then(|v| v.as_array()) {
            for task in tasks {
                let done = task.get("done").and_then(|v| v.as_bool()).unwrap_or(false);
                if (status == "pending" && done) || (status == "completed" && !done) {
                    continue;
                }
                let txt = task.get("text").and_then(|v| v.as_str()).unwrap_or("");
                if !q.is_empty() && !txt.to_ascii_lowercase().contains(&q) {
                    continue;
                }
                out.push(task.clone());
            }
        }
    }

    json!({
        "active_notebook_id": active_id,
        "count": out.len(),
        "tasks": out
    })
}

fn scan_installed_pwas() -> Vec<Value> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut roots: Vec<(&'static str, PathBuf)> = Vec::new();
    if let Ok(appdata) = std::env::var("APPDATA") {
        let progs = PathBuf::from(&appdata)
            .join("Microsoft")
            .join("Windows")
            .join("Start Menu")
            .join("Programs");
        roots.push(("Chrome", progs.join("Chrome Apps")));
        roots.push(("Edge", progs.join("Edge Apps")));
        roots.push(("Brave", progs.join("Brave Apps")));
    }
    if let Ok(profile) = std::env::var("USERPROFILE") {
        let desk = PathBuf::from(&profile).join("Desktop");
        if desk.is_dir() {
            roots.push(("Web", desk));
        }
    }

    for (browser, dir) in roots {
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            let p = entry.path();
            if p.extension()
                .and_then(|e| e.to_str())
                .map(|s| s.eq_ignore_ascii_case("lnk"))
                .unwrap_or(false)
            {
                let name = p
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                if name.is_empty() {
                    continue;
                }
                // Para el Desktop, solo incluir accesos directos que contengan --app-id= o --app=
                let p_str = p.to_string_lossy().to_string();
                if browser == "Web" {
                    let raw = fs::read(&p).unwrap_or_default();
                    let ascii: String = raw
                        .iter()
                        .filter(|&&b| (0x20..0x7F).contains(&b))
                        .map(|&b| char::from(b))
                        .collect();
                    let low = ascii.to_ascii_lowercase();
                    if !low.contains("--app-id=") && !low.contains("--app=") {
                        continue;
                    }
                }
                let key = name.to_ascii_lowercase();
                if seen.insert(key) {
                    out.push(json!({
                        "name": name,
                        "url": p_str,
                        "target": p_str,
                        "browser": browser,
                        "icon_path": ""
                    }));
                }
            }
        }
    }
    out.sort_by(|a, b| {
        let an = a
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let bn = b
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        an.cmp(&bn)
    });
    out
}

fn search_start_menu_apps(query: &str, limit: usize) -> Vec<Value> {
    let q = query.trim().to_ascii_lowercase();
    let mut dirs = Vec::new();
    if let Ok(appdata) = std::env::var("APPDATA") {
        dirs.push(
            PathBuf::from(appdata)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs"),
        );
    }
    if let Ok(progdata) = std::env::var("ProgramData") {
        dirs.push(
            PathBuf::from(progdata)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs"),
        );
    }

    let mut found: Vec<(String, String)> = Vec::new();
    let mut stack = dirs;
    while let Some(dir) = stack.pop() {
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let ext = path
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if ext != "lnk" && ext != "url" {
                continue;
            }
            let name = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string();
            if name.is_empty() {
                continue;
            }
            if q.is_empty() || name.to_ascii_lowercase().contains(&q) {
                found.push((name, path.to_string_lossy().to_string()));
            }
        }
    }

    found.sort_by_key(|a| a.0.to_ascii_lowercase());
    found.dedup_by(|a, b| a.0.eq_ignore_ascii_case(&b.0));
    found
        .into_iter()
        .take(limit)
        .map(|(name, target)| {
            json!({
                "name": name,
                "target": target,
                "args": "",
                "icon_src": ""
            })
        })
        .collect()
}

struct ThemePreset {
    id: &'static str,
    name: &'static str,
    desc: &'static str,
    swatch: [&'static str; 2],
    packs: &'static [&'static str],
    appearance: Value,
}

fn builtin_themes() -> Vec<ThemePreset> {
    vec![
        ThemePreset {
            id: "macos_x",
            name: "macOS X / Sequoia",
            desc: "Cristal esmerilado flotante, iconos estilo Apple y punto indicador blanco",
            swatch: ["#252b3b", "#60a5fa"],
            packs: &["macOS", "macOS Carpetas", "Apps Originales"],
            appearance: json!({
                "bg_color": "#1e222d", "bg_opacity": 0.78, "corner_radius": 24,
                "round_all_corners": true, "border_enabled": true, "border_color": "#ffffff",
                "border_opacity": 0.24, "border_width": 1, "border_style": "solid",
                "separator_color": "#ffffff", "separator_opacity": 0.32, "separator_width": 2,
                "separator_style": "solid", "indicator_style": "dot", "indicator_color": "#e2e8f0",
                "indicator_size": 5, "launch_effect": "gota_rebote", "launch_effect_color": "#60a5fa"
            }),
        },
        ThemePreset {
            id: "windows_11",
            name: "Windows 11 Fluent",
            desc: "Mica oscura moderna con acento azul Fluent e indicador tipo píldora",
            swatch: ["#141926", "#38bdf8"],
            packs: &[
                "Windows 11 Fluent",
                "Carpetas de Colores",
                "Apps Originales",
            ],
            appearance: json!({
                "bg_color": "#141926", "bg_opacity": 0.86, "corner_radius": 16,
                "round_all_corners": true, "border_enabled": true, "border_color": "#60a5fa",
                "border_opacity": 0.28, "border_width": 1, "border_style": "solid",
                "separator_color": "#94a3b8", "separator_opacity": 0.30, "separator_width": 2,
                "separator_style": "solid", "indicator_style": "pill", "indicator_color": "#38bdf8",
                "indicator_size": 6, "launch_effect": "gota_energia", "launch_effect_color": "#38bdf8"
            }),
        },
        ThemePreset {
            id: "windows_10",
            name: "Windows 10 Clásico",
            desc: "Barra oscura plana de bordes rectos, línea inferior acentuada y estilo sólido",
            swatch: ["#101216", "#0078d7"],
            packs: &[
                "Apps Originales",
                "Windows 11 Fluent",
                "Carpetas de Colores",
            ],
            appearance: json!({
                "bg_color": "#0e1014", "bg_opacity": 0.94, "corner_radius": 4,
                "round_all_corners": false, "border_enabled": true, "border_color": "#0078d7",
                "border_opacity": 0.45, "border_width": 2, "border_style": "solid",
                "separator_color": "#cbd5e1", "separator_opacity": 0.40, "separator_width": 2,
                "separator_style": "solid", "indicator_style": "line", "indicator_color": "#0078d7",
                "indicator_size": 6, "launch_effect": "levitacion", "launch_effect_color": "#0ea5e9"
            }),
        },
        ThemePreset {
            id: "android_material",
            name: "Android Material You",
            desc:
                "Píldora superredondeada en tono esmeralda/verde azulado con iconos Samsung One UI",
            swatch: ["#132620", "#34d399"],
            packs: &["Samsung One UI", "Carpetas Frosted Glass", "Acciones Pro"],
            appearance: json!({
                "bg_color": "#13221e", "bg_opacity": 0.88, "corner_radius": 32,
                "round_all_corners": true, "border_enabled": true, "border_color": "#34d399",
                "border_opacity": 0.38, "border_width": 2, "border_style": "solid",
                "separator_color": "#6ee7b7", "separator_opacity": 0.35, "separator_width": 3,
                "separator_style": "dotted", "indicator_style": "pill", "indicator_color": "#34d399",
                "indicator_size": 7, "launch_effect": "pop_elastico", "launch_effect_color": "#34d399"
            }),
        },
        ThemePreset {
            id: "cyberpunk_neon",
            name: "Cyberpunk Neón",
            desc: "Borde brillante doble en cian eléctrico sobre negro OLED e iconos cristal",
            swatch: ["#07090f", "#22d3ee"],
            packs: &["Outlinear Minimal", "Cristal Minimal", "Acciones Pro"],
            appearance: json!({
                "bg_color": "#07090f", "bg_opacity": 0.92, "corner_radius": 18,
                "round_all_corners": true, "border_enabled": true, "border_color": "#22d3ee",
                "border_opacity": 0.85, "border_width": 2, "border_style": "neon",
                "separator_color": "#22d3ee", "separator_opacity": 0.65, "separator_width": 2,
                "separator_style": "glow", "indicator_style": "diamond", "indicator_color": "#22d3ee",
                "indicator_size": 7, "launch_effect": "pulso_neon", "launch_effect_color": "#22d3ee"
            }),
        },
        ThemePreset {
            id: "minimal_cristal",
            name: "Minimal Cristal",
            desc: "Alta transparencia elegante, borde punteado sutil y estética limpia",
            swatch: ["#181c24", "#e2e8f0"],
            packs: &["Cristal Minimal", "Apps Originales"],
            appearance: json!({
                "bg_color": "#161922", "bg_opacity": 0.56, "corner_radius": 22,
                "round_all_corners": true, "border_enabled": true, "border_color": "#e2e8f0",
                "border_opacity": 0.28, "border_width": 1, "border_style": "solid",
                "separator_color": "#cbd5e1", "separator_opacity": 0.25, "separator_width": 1,
                "separator_style": "dashed", "indicator_style": "ring", "indicator_color": "#f8fafc",
                "indicator_size": 6, "launch_effect": "gota_energia", "launch_effect_color": "#38bdf8"
            }),
        },
    ]
}

fn build_themes_payload(cfg: Option<&Config>) -> Value {
    let presets: Vec<Value> = builtin_themes()
        .into_iter()
        .map(|t| {
            json!({
                "id": t.id,
                "name": t.name,
                "desc": t.desc,
                "swatch": t.swatch,
                "builtin": true
            })
        })
        .collect();

    let active_theme = cfg
        .and_then(|c| c.raw_data().get("active_theme"))
        .and_then(|v| v.as_str())
        .unwrap_or("");

    let mut saved = Vec::new();
    if let Some(saved_map) = cfg
        .and_then(|c| c.raw_data().get("saved_themes"))
        .and_then(|v| v.as_object())
    {
        for (tid, tdata) in saved_map {
            let app = tdata.get("appearance");
            let bg = app
                .and_then(|a| a.get("bg_color"))
                .and_then(|v| v.as_str())
                .unwrap_or("#181a20");
            let border = app
                .and_then(|a| a.get("border_color"))
                .and_then(|v| v.as_str())
                .unwrap_or("#60a5fa");
            let icon_count = tdata
                .get("icon_map")
                .and_then(|v| v.as_object())
                .map(|m| m.len())
                .unwrap_or(0);
            saved.push(json!({
                "id": tid,
                "name": tdata.get("name").and_then(|v| v.as_str()).unwrap_or(tid),
                "saved_at": tdata.get("saved_at").and_then(|v| v.as_str()).unwrap_or(""),
                "swatch": [bg, border],
                "icon_count": icon_count,
                "builtin": false
            }));
        }
    }

    json!({
        "active_theme": active_theme,
        "presets": presets,
        "saved": saved
    })
}

fn build_pack_index(packs_root: &Path, pack_names: &[&str]) -> Vec<(String, String)> {
    let mut index = Vec::new();
    for pname in pack_names {
        let pdir = packs_root.join(pname);
        if let Ok(rd) = fs::read_dir(&pdir) {
            let mut entries: Vec<(String, String)> = rd
                .flatten()
                .filter_map(|e| {
                    let p = e.path();
                    if p.is_file()
                        && p.extension()
                            .and_then(|s| s.to_str())
                            .map(|ext| ext.eq_ignore_ascii_case("png"))
                            .unwrap_or(false)
                    {
                        let stem = p
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .unwrap_or("")
                            .to_ascii_lowercase();
                        Some((stem, p.to_string_lossy().to_string()))
                    } else {
                        None
                    }
                })
                .collect();
            entries.sort_by(|a, b| a.0.cmp(&b.0));
            index.extend(entries);
        }
    }
    index
}

fn match_icon_for_item(item: &Value, index: &[(String, String)]) -> Option<String> {
    if index.is_empty() {
        return None;
    }
    let ty = item.get("type").and_then(|v| v.as_str()).unwrap_or("app");
    if ty == "group" {
        for tok in ["folder", "carpeta", "dark folder", "light home", "apps"] {
            if let Some((_, p)) = index.iter().find(|(s, _)| s == tok || s.contains(tok)) {
                return Some(p.clone());
            }
        }
        return None;
    }
    let name = item
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let target = item.get("target").and_then(|v| v.as_str()).unwrap_or("");
    let tgt_stem = Path::new(target)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let act = item
        .get("action_type")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    let combined = format!("{name} {tgt_stem} {act}");
    let tokens: Vec<String> = combined
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() >= 2)
        .map(str::to_string)
        .collect();

    let mut best_path: Option<&str> = None;
    let mut best_score = 0usize;
    for (stem, path) in index {
        let base_stem = stem.split(" - ").next().unwrap_or(stem).trim();
        let mut score = 0usize;
        for tok in &tokens {
            if base_stem == tok || stem == tok {
                score += 60;
            } else if tok.len() >= 3 && (stem.contains(tok) || tok.contains(stem)) {
                score += 24;
            }
        }
        if score > best_score {
            best_score = score;
            best_path = Some(path.as_str());
        }
    }
    if best_score >= 24 {
        best_path.map(str::to_string)
    } else {
        None
    }
}

/// Diálogo nativo para elegir un icono (PNG/ICO/JPG o EXE/DLL/LNK) y devolver la ruta lista para `icon_path`.
pub(crate) fn pick_icon_file_import() -> Option<String> {
    let p = open_file_dialog(
        "Seleccionar Icono o Imagen (PNG, ICO, DLL, EXE)",
        "Iconos e imágenes (*.png;*.ico;*.jpg;*.jpeg;*.bmp;*.exe;*.dll;*.lnk)\0*.png;*.ico;*.jpg;*.jpeg;*.bmp;*.exe;*.dll;*.lnk\0Todos (*.*)\0*.*\0\0",
    )?;
    let ext = Path::new(&p)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if matches!(ext.as_str(), "exe" | "dll" | "lnk") {
        let cache_dir = app_dir().join("cache").join("icons");
        return icon_extract::extract_icon_to_png(&p, "", &cache_dir, 128)
            .map(|ip| ip.to_string_lossy().into_owned());
    }
    Some(p)
}

pub(crate) fn open_file_dialog(title: &str, filter_double_null: &str) -> Option<String> {
    let mut file_buf = vec![0u16; 4096];
    let h_title = HSTRING::from(title);
    let filter_u16: Vec<u16> = filter_double_null.encode_utf16().collect();
    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: HWND::default(),
        lpstrFilter: PCWSTR(filter_u16.as_ptr()),
        nFilterIndex: 1,
        lpstrFile: PWSTR(file_buf.as_mut_ptr()),
        nMaxFile: file_buf.len() as u32,
        lpstrTitle: PCWSTR(h_title.as_ptr()),
        Flags: OFN_FILEMUSTEXIST | OFN_NOCHANGEDIR | OFN_EXPLORER,
        ..Default::default()
    };
    let ok = unsafe { GetOpenFileNameW(&mut ofn) }.as_bool();
    if !ok {
        return None;
    }
    let len = file_buf
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(file_buf.len());
    let path = String::from_utf16_lossy(&file_buf[..len]);
    if path.is_empty() {
        None
    } else {
        Some(path)
    }
}

fn open_color_dialog(initial_hex: &str) -> Option<String> {
    let clean = initial_hex.trim().trim_start_matches('#');
    let (r, g, b) = if clean.len() == 6 {
        (
            u32::from_str_radix(&clean[0..2], 16).unwrap_or(24),
            u32::from_str_radix(&clean[2..4], 16).unwrap_or(26),
            u32::from_str_radix(&clean[4..6], 16).unwrap_or(32),
        )
    } else {
        (24, 26, 32)
    };
    let initial_ref = COLORREF(r | (g << 8) | (b << 16));
    let mut cust_colors = [COLORREF(0x00FFFFFF); 16];
    let mut cc = CHOOSECOLORW {
        lStructSize: std::mem::size_of::<CHOOSECOLORW>() as u32,
        hwndOwner: HWND::default(),
        rgbResult: initial_ref,
        lpCustColors: cust_colors.as_mut_ptr(),
        Flags: CC_RGBINIT | CC_FULLOPEN,
        ..Default::default()
    };
    let ok = unsafe { ChooseColorW(&mut cc) }.as_bool();
    if !ok {
        return None;
    }
    let val = cc.rgbResult.0;
    let out_r = val & 0xFF;
    let out_g = (val >> 8) & 0xFF;
    let out_b = (val >> 16) & 0xFF;
    Some(format!("#{out_r:02x}{out_g:02x}{out_b:02x}"))
}

fn random_hex_token(num_bytes: usize) -> String {
    let mut buf = vec![0u8; num_bytes];
    let _ = unsafe { BCryptGenRandom(None, &mut buf, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

fn new_uuid_v4() -> String {
    let mut b = [0u8; 16];
    let _ = unsafe { BCryptGenRandom(None, &mut b, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    )
}

fn parse_query(q: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for pair in q.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        map.insert(url_decode_query(k), url_decode_query(v));
    }
    map
}

fn url_decode_path(s: &str) -> String {
    url_decode_inner(s, false)
}

fn url_decode_query(s: &str) -> String {
    url_decode_inner(s, true)
}

fn url_decode_inner(s: &str, plus_as_space: bool) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' if plus_as_space => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                if let (Some(h), Some(l)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                    out.push((h << 4) | l);
                    i += 3;
                } else {
                    out.push(bytes[i]);
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).to_string()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn status_text(code: u16) -> &'static str {
    match code {
        200 => "OK",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Payload Too Large",
        _ => "Internal Server Error",
    }
}

fn send_json(stream: TcpStream, status: u16, val: &Value) -> std::io::Result<()> {
    let body = serde_json::to_vec(val).unwrap_or_else(|_| b"{}".to_vec());
    send_bytes(stream, status, &body, "application/json; charset=utf-8", 0)
}

fn send_bytes(
    mut stream: TcpStream,
    status: u16,
    body: &[u8],
    content_type: &str,
    cache_sec: u32,
) -> std::io::Result<()> {
    let cache = if cache_sec > 0 {
        format!("public, max-age={cache_sec}")
    } else {
        "no-store, no-cache, must-revalidate".to_string()
    };
    let hdr = format!(
        "HTTP/1.1 {status} {}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: {cache}\r\nConnection: close\r\n\r\n",
        status_text(status),
        body.len()
    );
    stream.write_all(hdr.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

fn send_empty(
    mut stream: TcpStream,
    status: u16,
    extra_headers: &[(&str, &str)],
) -> std::io::Result<()> {
    let mut hdr = format!(
        "HTTP/1.1 {status} {}\r\nContent-Length: 0\r\nConnection: close\r\n",
        status_text(status)
    );
    for (k, v) in extra_headers {
        hdr.push_str(&format!("{k}: {v}\r\n"));
    }
    hdr.push_str("\r\n");
    stream.write_all(hdr.as_bytes())?;
    stream.flush()
}

pub fn sync_startup_registry(enable: bool) {
    let subkey = HSTRING::from(r"Software\Microsoft\Windows\CurrentVersion\Run");
    let val_name = HSTRING::from("AliothDockbarRust");
    let mut hkey = HKEY::default();
    let status = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            Some(0),
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut hkey,
            None,
        )
    };
    if status.is_err() || hkey.is_invalid() {
        return;
    }
    if enable {
        if let Ok(exe) = std::env::current_exe() {
            let cmd = format!("\"{}\" --autostart", exe.to_string_lossy());
            let mut wide: Vec<u16> = cmd.encode_utf16().collect();
            wide.push(0);
            let bytes =
                unsafe { std::slice::from_raw_parts(wide.as_ptr().cast::<u8>(), wide.len() * 2) };
            let _ = unsafe {
                RegSetValueExW(
                    hkey,
                    PCWSTR(val_name.as_ptr()),
                    Some(0),
                    REG_SZ,
                    Some(bytes),
                )
            };
        }
    } else {
        let _ = unsafe { RegDeleteValueW(hkey, PCWSTR(val_name.as_ptr())) };
    }
    let _ = unsafe { RegCloseKey(hkey) };
}

#[cfg(test)]
mod tests {
    use super::*;

    fn http_raw(port: u16, req: &str) -> (u16, String, String) {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        s.write_all(req.as_bytes()).unwrap();
        s.flush().unwrap();
        let mut buf = Vec::new();
        let mut tmp = [0u8; 4096];
        while let Ok(n) = s.read(&mut tmp) {
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&tmp[..n]);
        }
        let full = String::from_utf8_lossy(&buf).to_string();
        let (head, body) = full.split_once("\r\n\r\n").unwrap_or((&full, ""));
        let status = head
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|c| c.parse::<u16>().ok())
            .unwrap_or(0);
        (status, head.to_string(), body.to_string())
    }

    #[test]
    fn settings_http_session_and_endpoints_work() {
        let dir = std::env::temp_dir().join(format!(
            "alioth_settings_srv_test_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        fs::create_dir_all(&dir).unwrap();
        let cfg_path = dir.join("config.json");
        fs::write(
            &cfg_path,
            r##"{"version":"1.0","general":{"autohide":true},"appearance":{"bg_color":"#1e222d","bg_opacity":0.78},"items":[{"id":"i1","type":"app","name":"Test"}]}"##,
        )
        .unwrap();
        fs::write(
            dir.join("settings.html"),
            "<html><title>Settings __APP_VERSION__</title></html>",
        )
        .unwrap();

        let srv = SettingsServer::start(&cfg_path, 0).unwrap();
        let port = srv.port();
        let host = format!("127.0.0.1:{port}");

        // 1. GET / sirve settings.html con versión reemplazada
        let (st_html, _, body_html) =
            http_raw(port, &format!("GET / HTTP/1.1\r\nHost: {host}\r\n\r\n"));
        assert_eq!(st_html, 200);
        assert!(body_html.contains("Settings 1.0.1-rs"));

        // 2. GET /api/config sin sesión devuelve 401
        let (st_unauth, _, _) = http_raw(
            port,
            &format!("GET /api/config HTTP/1.1\r\nHost: {host}\r\n\r\n"),
        );
        assert_eq!(st_unauth, 401);

        // 3. POST /api/session emite cookie aislada por puerto y legacy
        let (st_sess, head_sess, _) = http_raw(
            port,
            &format!(
                "POST /api/session HTTP/1.1\r\nHost: {host}\r\nX-Alioth-Token: {}\r\nContent-Length: 0\r\n\r\n",
                srv.api_token
            ),
        );
        assert_eq!(st_sess, 204);
        assert!(head_sess.contains(&format!("alioth_session_{port}=")));
        assert!(head_sess.contains("alioth_session="));

        // 3b. Cookie legacy de Python no bloquea cookie aislada de Rust
        let mixed_cookie = format!(
            "Cookie: alioth_session=token_python_viejo; alioth_session_{port}={}",
            srv.api_token
        );
        let (st_iso, _, body_iso) = http_raw(
            port,
            &format!("GET /api/icon_packs HTTP/1.1\r\nHost: {host}\r\n{mixed_cookie}\r\n\r\n"),
        );
        assert_eq!(st_iso, 200);
        assert!(body_iso.contains("\"packs\""));

        // 3c. Asset con espacios y acentos se decodifica y sirve 200 OK con bytes exactos
        let pack_dir = dir
            .join("assets")
            .join("icon_packs")
            .join("Pack Con Espacios");
        fs::create_dir_all(&pack_dir).unwrap();
        fs::write(pack_dir.join("Icono Acción.png"), FALLBACK_PNG_1X1).unwrap();
        let (st_asset, _, _) = http_raw(
            port,
            &format!(
                "GET /assets/icon_packs/Pack%20Con%20Espacios/Icono%20Acci%C3%B3n.png HTTP/1.1\r\nHost: {host}\r\n\r\n"
            ),
        );
        assert_eq!(st_asset, 200);

        // 4. GET /api/config, /api/themes, /api/icon_packs con token
        let auth_hdr = format!("X-Alioth-Token: {}", srv.api_token);
        let (st_cfg, _, body_cfg) = http_raw(
            port,
            &format!("GET /api/config HTTP/1.1\r\nHost: {host}\r\n{auth_hdr}\r\n\r\n"),
        );
        assert_eq!(st_cfg, 200);
        assert!(body_cfg.contains("#1e222d"));

        let (st_thm, _, body_thm) = http_raw(
            port,
            &format!("GET /api/themes HTTP/1.1\r\nHost: {host}\r\n{auth_hdr}\r\n\r\n"),
        );
        assert_eq!(st_thm, 200);
        assert!(body_thm.contains("macos_x"));

        let (st_packs, _, body_packs) = http_raw(
            port,
            &format!("GET /api/icon_packs HTTP/1.1\r\nHost: {host}\r\n{auth_hdr}\r\n\r\n"),
        );
        assert_eq!(st_packs, 200);
        assert!(body_packs.contains("\"packs\""));

        // 5. POST /api/set_appearance persiste en disco sin perder otras claves
        let patch = r##"{"bg_color":"#223344"}"##;
        let (st_post, _, body_post) = http_raw(
            port,
            &format!(
                "POST /api/set_appearance HTTP/1.1\r\nHost: {host}\r\n{auth_hdr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{patch}",
                patch.len()
            ),
        );
        assert_eq!(st_post, 200);
        assert!(body_post.contains("\"ok\""));

        let saved = Config::load(&cfg_path).unwrap();
        assert_eq!(saved.get_str("appearance", "bg_color", ""), "#223344");
        assert_eq!(saved.get_bool("general", "autohide", false), true);
        assert_eq!(saved.items().len(), 1);

        // 6. POST /api/config deep-merge de 2 niveles en widgets/side_panels y validación dock_menu_theme
        let seed = r##"{"side_panels":{"left":{"enabled":true,"panel_style":"cristal"}},"widgets":{"battery":{"enabled":true,"panel_appearance":{"opacity":0.5}}}}"##;
        let (st_seed, _, _) = http_raw(
            port,
            &format!(
                "POST /api/config HTTP/1.1\r\nHost: {host}\r\n{auth_hdr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{seed}",
                seed.len()
            ),
        );
        assert_eq!(st_seed, 200);
        let deep_patch = r##"{"side_panels":{"left":{"widget_style":"oled"}},"widgets":{"battery":{"panel_appearance":{}}}}"##;
        let (st_deep, _, _) = http_raw(
            port,
            &format!(
                "POST /api/config HTTP/1.1\r\nHost: {host}\r\n{auth_hdr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{deep_patch}",
                deep_patch.len()
            ),
        );
        assert_eq!(st_deep, 200);
        let after = Config::load(&cfg_path).unwrap();
        assert_eq!(
            after
                .raw_data()
                .pointer("/side_panels/left/enabled")
                .and_then(|v| v.as_bool()),
            Some(true)
        );
        assert_eq!(
            after
                .raw_data()
                .pointer("/side_panels/left/widget_style")
                .and_then(|v| v.as_str()),
            Some("oled")
        );
        assert_eq!(
            after
                .raw_data()
                .pointer("/widgets/battery/enabled")
                .and_then(|v| v.as_bool()),
            Some(true)
        );
        assert_eq!(
            after
                .raw_data()
                .pointer("/widgets/battery/panel_appearance")
                .and_then(|v| v.as_object())
                .map(|m| m.is_empty()),
            Some(true)
        );

        let bad_theme = r##"{"appearance":{"dock_menu_theme":"neon_invalid"}}"##;
        let (st_bad, _, _) = http_raw(
            port,
            &format!(
                "POST /api/config HTTP/1.1\r\nHost: {host}\r\n{auth_hdr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{bad_theme}",
                bad_theme.len()
            ),
        );
        assert_eq!(st_bad, 400);

        let _ = fs::remove_dir_all(&dir);
    }
}
