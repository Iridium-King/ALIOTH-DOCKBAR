use crate::icon_extract;
use crate::settings_server::WM_APP_RELOAD_CONFIG;
use alioth_core::config::Config;
use alioth_core::paths::data_dir;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use windows::core::PWSTR;
use windows::Win32::Foundation::{HANDLE, HGLOBAL, HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{
    CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::UI::Shell::{
    BHID_EnumItems, FOLDERID_AppsFolder, IEnumShellItems, IShellItem, SHGetKnownFolderItem,
    KF_FLAG_DEFAULT, SIGDN_DESKTOPABSOLUTEPARSING, SIGDN_NORMALDISPLAY,
};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

const CF_UNICODETEXT: u32 = 13;

#[derive(Clone, Debug)]
pub struct CatalogApp {
    pub name: String,
    pub target: String,
    pub args: String,
    pub icon_src: String,
    pub subtitle: String,
    #[allow(dead_code)]
    pub is_file: bool,
    pub score_hint: i32,
}

#[derive(Clone, Debug)]
pub struct LaunchpadCategory {
    #[allow(dead_code)]
    pub id: String,
    pub label: String,
    pub color: String,
    #[allow(dead_code)]
    pub enabled: bool,
    pub keywords: Vec<String>,
    pub apps: Vec<String>,
}

static CATALOG_CACHE: OnceLock<Mutex<Option<Vec<CatalogApp>>>> = OnceLock::new();

fn catalog_mutex() -> &'static Mutex<Option<Vec<CatalogApp>>> {
    CATALOG_CACHE.get_or_init(|| Mutex::new(None))
}

fn should_skip_shortcut(name_low: &str, target_low: &str) -> bool {
    const BAD_TOKENS: [&str; 11] = [
        "uninstall",
        "desinstalar",
        "readme",
        "léeme",
        "leeme",
        "release notes",
        "changelog",
        "license",
        "licencia",
        "manual",
        "ayuda",
    ];
    if BAD_TOKENS.iter().any(|t| name_low.contains(t)) {
        return true;
    }
    target_low.ends_with(".txt") || target_low.ends_with(".chm") || target_low.ends_with(".html")
}

fn normalize_app_key(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for ch in name.trim().to_ascii_lowercase().chars() {
        if ch.is_alphanumeric() {
            out.push(ch);
        } else if (ch == ' ' || ch == '-' || ch == '_') && !out.ends_with(' ') {
            out.push(' ');
        }
    }
    let clean = out.trim();
    clean
        .strip_suffix(" desktop")
        .or_else(|| clean.strip_suffix(" app"))
        .unwrap_or(clean)
        .trim()
        .to_string()
}

fn take_pwstr(pw: PWSTR) -> String {
    if pw.0.is_null() {
        return String::new();
    }
    let s = unsafe { pw.to_string() }.unwrap_or_default();
    unsafe {
        CoTaskMemFree(Some(pw.0.cast()));
    }
    s
}

fn scan_apps_folder(out: &mut Vec<CatalogApp>) {
    let com_hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let root: Result<IShellItem, _> =
        unsafe { SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None) };
    if let Ok(folder) = root {
        let enum_res: Result<IEnumShellItems, _> =
            unsafe { folder.BindToHandler(None, &BHID_EnumItems) };
        if let Ok(enumerator) = enum_res {
            loop {
                let mut items: [Option<IShellItem>; 1] = [None];
                let mut fetched = 0u32;
                let hr = unsafe { enumerator.Next(&mut items, Some(&mut fetched)) };
                if hr.is_err() || fetched == 0 {
                    break;
                }
                let Some(item) = items[0].take() else {
                    break;
                };
                let name = unsafe { item.GetDisplayName(SIGDN_NORMALDISPLAY) }
                    .map(take_pwstr)
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                let parsing = unsafe { item.GetDisplayName(SIGDN_DESKTOPABSOLUTEPARSING) }
                    .map(take_pwstr)
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                if name.is_empty() || parsing.is_empty() {
                    continue;
                }
                if should_skip_shortcut(&name.to_ascii_lowercase(), &parsing.to_ascii_lowercase()) {
                    continue;
                }
                let (target, args, subtitle, score_hint) =
                    if parsing.contains('\\') || parsing.to_ascii_lowercase().ends_with(".exe") {
                        let sub = Path::new(&parsing)
                            .parent()
                            .and_then(|p| p.file_name())
                            .and_then(|s| s.to_str())
                            .unwrap_or("Aplicación")
                            .to_string();
                        (parsing, String::new(), sub, 2)
                    } else {
                        let shell_arg = if parsing.to_ascii_lowercase().starts_with("shell:") {
                            parsing
                        } else {
                            format!("shell:AppsFolder\\{parsing}")
                        };
                        (
                            "explorer.exe".to_string(),
                            shell_arg,
                            "Aplicación de Windows".to_string(),
                            1,
                        )
                    };
                out.push(CatalogApp {
                    name,
                    target,
                    args,
                    icon_src: String::new(),
                    subtitle,
                    is_file: false,
                    score_hint,
                });
            }
        }
    }
    if com_hr.is_ok() {
        unsafe {
            CoUninitialize();
        }
    }
}

fn scan_start_menu_dir(dir: &Path, out: &mut Vec<CatalogApp>) {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(cur) = stack.pop() {
        let Ok(rd) = fs::read_dir(&cur) else {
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
                .trim()
                .to_string();
            if name.is_empty() {
                continue;
            }
            let full = path.to_string_lossy().to_string();
            if should_skip_shortcut(&name.to_ascii_lowercase(), &full.to_ascii_lowercase()) {
                continue;
            }
            let sub = path
                .parent()
                .and_then(|p| p.file_name())
                .and_then(|s| s.to_str())
                .unwrap_or("Menú Inicio")
                .to_string();
            out.push(CatalogApp {
                name,
                target: full,
                args: String::new(),
                icon_src: String::new(),
                subtitle: sub,
                is_file: false,
                score_hint: if ext == "lnk" { 4 } else { 3 },
            });
        }
    }
}

fn build_installed_catalog() -> Vec<CatalogApp> {
    let mut raw = Vec::new();
    if let Ok(appdata) = std::env::var("APPDATA") {
        scan_start_menu_dir(
            &PathBuf::from(appdata).join(r"Microsoft\Windows\Start Menu\Programs"),
            &mut raw,
        );
    }
    if let Ok(progdata) = std::env::var("ProgramData") {
        scan_start_menu_dir(
            &PathBuf::from(progdata).join(r"Microsoft\Windows\Start Menu\Programs"),
            &mut raw,
        );
    }
    scan_apps_folder(&mut raw);

    let mut dedup: HashMap<String, CatalogApp> = HashMap::new();
    for app in raw {
        let key = normalize_app_key(&app.name);
        if key.is_empty() {
            continue;
        }
        match dedup.get(&key) {
            Some(existing) if existing.score_hint >= app.score_hint => {}
            _ => {
                dedup.insert(key, app);
            }
        }
    }

    let mut items: Vec<CatalogApp> = dedup.into_values().collect();
    items.sort_by_key(|a| a.name.to_ascii_lowercase());
    items
}

pub fn load_installed_apps(force_refresh: bool) -> Vec<CatalogApp> {
    let mut guard = catalog_mutex().lock().unwrap_or_else(|p| p.into_inner());
    if force_refresh || guard.is_none() {
        *guard = Some(build_installed_catalog());
    }
    guard.clone().unwrap_or_default()
}

fn search_user_files(query_low: &str, limit: usize) -> Vec<CatalogApp> {
    let Ok(profile) = std::env::var("USERPROFILE") else {
        return Vec::new();
    };
    let root = PathBuf::from(profile);
    let folders = [
        ("Escritorio", root.join("Desktop")),
        ("Documentos", root.join("Documents")),
        ("Descargas", root.join("Downloads")),
    ];
    let mut found = Vec::new();
    let mut seen = HashSet::new();
    for (label, base) in folders {
        if !base.is_dir() {
            continue;
        }
        let mut queue = vec![(base, 0usize)];
        while let Some((dir, depth)) = queue.pop() {
            let Ok(rd) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in rd.flatten() {
                let path = entry.path();
                let fname = entry.file_name().to_string_lossy().to_string();
                if fname.starts_with('.') || fname.eq_ignore_ascii_case("desktop.ini") {
                    continue;
                }
                let is_dir = path.is_dir();
                if fname.to_ascii_lowercase().contains(query_low) {
                    let full = path.to_string_lossy().to_string();
                    if seen.insert(full.to_ascii_lowercase()) {
                        found.push(CatalogApp {
                            name: fname,
                            target: full,
                            args: String::new(),
                            icon_src: String::new(),
                            subtitle: if is_dir {
                                format!("Carpeta · {label}")
                            } else {
                                format!("Archivo · {label}")
                            },
                            is_file: true,
                            score_hint: 0,
                        });
                        if found.len() >= limit {
                            return found;
                        }
                    }
                }
                if is_dir && depth < 1 {
                    queue.push((path, depth + 1));
                }
            }
        }
    }
    found
}

pub fn search_catalog(query: &str, include_user_files: bool, limit: usize) -> Vec<CatalogApp> {
    let q = query.trim().to_ascii_lowercase();
    let apps = load_installed_apps(false);
    if q.is_empty() {
        return apps.into_iter().take(limit).collect();
    }

    let mut scored: Vec<(i32, CatalogApp)> = Vec::new();
    for app in apps {
        let low = app.name.to_ascii_lowercase();
        let score = if low == q {
            1000
        } else if low.starts_with(&q) {
            800
        } else if low.split([' ', '-', '_']).any(|w| w.starts_with(&q)) {
            600
        } else if low.contains(&q) {
            400
        } else if app.subtitle.to_ascii_lowercase().contains(&q) {
            200
        } else {
            continue;
        };
        scored.push((score + app.score_hint, app));
    }

    if include_user_files && q.chars().count() >= 2 {
        for file in search_user_files(&q, 12) {
            let low = file.name.to_ascii_lowercase();
            let base = if low.starts_with(&q) { 350 } else { 250 };
            scored.push((base, file));
        }
    }

    scored.sort_by(|a, b| {
        b.0.cmp(&a.0).then_with(|| {
            a.1.name
                .to_ascii_lowercase()
                .cmp(&b.1.name.to_ascii_lowercase())
        })
    });
    scored.into_iter().take(limit).map(|(_, a)| a).collect()
}

pub fn load_launchpad_categories(cfg: &Config) -> Vec<LaunchpadCategory> {
    let mut out = Vec::new();
    if let Some(arr) = cfg
        .raw_data()
        .get("general")
        .and_then(|g| g.get("launchpad_categories"))
        .and_then(|v| v.as_array())
    {
        for cat in arr {
            let id = cat
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let label = cat
                .get("label")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            if id.is_empty() || label.is_empty() {
                continue;
            }
            let color = cat
                .get("color")
                .and_then(|v| v.as_str())
                .unwrap_or("#60a5fa")
                .to_string();
            let enabled = cat.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true);
            if !enabled {
                continue;
            }
            let keywords = cat
                .get("keywords")
                .and_then(|v| v.as_array())
                .map(|ks| {
                    ks.iter()
                        .filter_map(|x| x.as_str())
                        .map(|s| s.trim().to_ascii_lowercase())
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let apps = cat
                .get("apps")
                .and_then(|v| v.as_array())
                .map(|ks| {
                    ks.iter()
                        .filter_map(|x| x.as_str())
                        .map(|s| s.trim().to_ascii_lowercase())
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            out.push(LaunchpadCategory {
                id,
                label,
                color,
                enabled,
                keywords,
                apps,
            });
        }
    }
    if out.is_empty() {
        out.push(LaunchpadCategory {
            id: "ia".to_string(),
            label: "Inteligencia Artificial".to_string(),
            color: "#a855f7".to_string(),
            enabled: true,
            keywords: vec![
                "chatgpt".into(),
                "claude".into(),
                "copilot".into(),
                "gemini".into(),
                "cursor".into(),
                "antigravity".into(),
            ],
            apps: Vec::new(),
        });
        out.push(LaunchpadCategory {
            id: "oficina".to_string(),
            label: "Oficina".to_string(),
            color: "#10b981".to_string(),
            enabled: true,
            keywords: vec![
                "word".into(),
                "excel".into(),
                "powerpoint".into(),
                "outlook".into(),
                "teams".into(),
                "pdf".into(),
            ],
            apps: Vec::new(),
        });
        out.push(LaunchpadCategory {
            id: "navegadores".to_string(),
            label: "Navegación".to_string(),
            color: "#3b82f6".to_string(),
            enabled: true,
            keywords: vec![
                "chrome".into(),
                "edge".into(),
                "firefox".into(),
                "brave".into(),
                "opera".into(),
            ],
            apps: Vec::new(),
        });
    }
    out
}

pub fn app_matches_category(app: &CatalogApp, cat: &LaunchpadCategory) -> bool {
    let low_name = app.name.to_ascii_lowercase();
    let low_target = app.target.to_ascii_lowercase();
    let low_args = app.args.to_ascii_lowercase();
    if cat
        .apps
        .iter()
        .any(|a| a == &low_name || a == &low_target || (!low_args.is_empty() && a == &low_args))
    {
        return true;
    }
    cat.keywords
        .iter()
        .any(|k| low_name.contains(k) || low_target.contains(k) || low_args.contains(k))
}

pub fn app_in_dock(cfg: &Config, target: &str, args: &str) -> bool {
    app_in_dock_value(cfg.raw_data(), target, args)
}

fn app_in_dock_value(root: &serde_json::Value, target: &str, args: &str) -> bool {
    let t_low = target.trim().trim_matches('"').to_ascii_lowercase();
    let a_low = args.trim().trim_matches('"').to_ascii_lowercase();
    let items = root
        .get("items")
        .and_then(|v| v.as_array())
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    for item in items {
        let it_t = item
            .get("target")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .trim_matches('"')
            .to_ascii_lowercase();
        let it_a = item
            .get("args")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .trim_matches('"')
            .to_ascii_lowercase();
        if !a_low.is_empty() && a_low.starts_with("shell:") {
            if it_a == a_low || it_t == a_low {
                return true;
            }
        } else if !t_low.is_empty() && it_t == t_low && it_a == a_low {
            return true;
        }
        if let Some(children) = item.get("children").and_then(|v| v.as_array()) {
            for ch in children {
                let ct = ch
                    .get("target")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .trim_matches('"')
                    .to_ascii_lowercase();
                let ca = ch
                    .get("args")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .trim_matches('"')
                    .to_ascii_lowercase();
                if !a_low.is_empty() && a_low.starts_with("shell:") {
                    if ca == a_low || ct == a_low {
                        return true;
                    }
                } else if !t_low.is_empty() && ct == t_low && ca == a_low {
                    return true;
                }
            }
        }
    }
    false
}

pub fn add_app_to_dock(
    config_path: &Path,
    name: &str,
    target: &str,
    args: &str,
    existing_icon: &str,
    dock_hwnd: HWND,
) -> bool {
    if let Ok(cfg) = Config::load(config_path) {
        if app_in_dock(&cfg, target, args) {
            return false;
        }
    }
    let icon_path = if !existing_icon.trim().is_empty() && Path::new(existing_icon).is_file() {
        existing_icon.to_string()
    } else {
        let dir = data_dir().join("cache").join("icons");
        icon_extract::extract_icon_to_png(target, args, &dir, 128)
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default()
    };

    let id = format!(
        "rs_{:x}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    );
    let mut added = false;
    let res = Config::mutate_file(config_path, |root| {
        if app_in_dock_value(root, target, args) {
            return Ok(());
        }
        let new_item = serde_json::json!({
            "id": id,
            "type": "app",
            "name": name,
            "target": target,
            "args": args,
            "icon_path": icon_path,
            "run_as_admin": false
        });
        if let Some(items) = root.get_mut("items").and_then(|v| v.as_array_mut()) {
            items.push(new_item);
        } else {
            root["items"] = serde_json::Value::Array(vec![new_item]);
        }
        added = true;
        Ok(())
    });
    if res.is_ok() && added {
        if !dock_hwnd.0.is_null() {
            unsafe {
                let _ = PostMessageW(Some(dock_hwnd), WM_APP_RELOAD_CONFIG, WPARAM(0), LPARAM(0));
            }
        }
        return true;
    }
    false
}

/// Evalúa expresiones matemáticas seguras (`+`, `-`, `*`, `/`, `%`, `^`, paréntesis) para Spotlight.
/// Devuelve `(resultado_formateado, expresion_limpia)` si contiene al menos una operación.
pub fn eval_quick_calc(raw: &str) -> Option<(String, String)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 80 {
        return None;
    }
    let expr = trimmed.strip_prefix('=').unwrap_or(trimmed).trim();
    if expr.is_empty() {
        return None;
    }
    let has_op = expr
        .chars()
        .any(|c| matches!(c, '+' | '-' | '*' | '/' | '%' | '^'));
    if !has_op {
        return None;
    }
    let mut parser = CalcParser::new(expr);
    let val = parser.parse_expr()?;
    parser.skip_ws();
    if !parser.is_eof() || !val.is_finite() {
        return None;
    }
    Some((format_calc_number(val), expr.to_string()))
}

fn format_calc_number(val: f64) -> String {
    let normalized = if val.abs() < 1e-12 { 0.0 } else { val };
    if (normalized - normalized.round()).abs() < 1e-10 && normalized.abs() < 1e15 {
        return format!("{}", normalized.round() as i64);
    }
    let s = format!("{normalized:.8}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

struct CalcParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> CalcParser<'a> {
    fn new(s: &'a str) -> Self {
        Self {
            bytes: s.as_bytes(),
            pos: 0,
        }
    }

    fn is_eof(&self) -> bool {
        self.pos >= self.bytes.len()
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.skip_ws();
        self.bytes.get(self.pos).copied()
    }

    fn parse_expr(&mut self) -> Option<f64> {
        let mut lhs = self.parse_term()?;
        while let Some(op) = self.peek() {
            match op {
                b'+' => {
                    self.pos += 1;
                    lhs += self.parse_term()?;
                }
                b'-' => {
                    self.pos += 1;
                    lhs -= self.parse_term()?;
                }
                _ => break,
            }
        }
        Some(lhs)
    }

    fn parse_term(&mut self) -> Option<f64> {
        let mut lhs = self.parse_power()?;
        while let Some(op) = self.peek() {
            match op {
                b'*' => {
                    self.pos += 1;
                    lhs *= self.parse_power()?;
                }
                b'/' => {
                    self.pos += 1;
                    let rhs = self.parse_power()?;
                    if rhs.abs() < 1e-15 {
                        return None;
                    }
                    lhs /= rhs;
                }
                b'%' => {
                    self.pos += 1;
                    let rhs = self.parse_power()?;
                    if rhs.abs() < 1e-15 {
                        return None;
                    }
                    lhs %= rhs;
                }
                _ => break,
            }
        }
        Some(lhs)
    }

    fn parse_power(&mut self) -> Option<f64> {
        let base = self.parse_unary()?;
        if self.peek() == Some(b'^') {
            self.pos += 1;
            let exp = self.parse_power()?;
            let v = base.powf(exp);
            if v.is_finite() {
                Some(v)
            } else {
                None
            }
        } else {
            Some(base)
        }
    }

    fn parse_unary(&mut self) -> Option<f64> {
        match self.peek() {
            Some(b'+') => {
                self.pos += 1;
                self.parse_unary()
            }
            Some(b'-') => {
                self.pos += 1;
                Some(-self.parse_unary()?)
            }
            _ => self.parse_primary(),
        }
    }

    fn parse_primary(&mut self) -> Option<f64> {
        if self.peek() == Some(b'(') {
            self.pos += 1;
            let val = self.parse_expr()?;
            if self.peek() != Some(b')') {
                return None;
            }
            self.pos += 1;
            return Some(val);
        }
        self.skip_ws();
        let start = self.pos;
        let mut saw_digit = false;
        let mut saw_dot = false;
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b.is_ascii_digit() {
                saw_digit = true;
                self.pos += 1;
            } else if b == b'.' && !saw_dot {
                saw_dot = true;
                self.pos += 1;
            } else {
                break;
            }
        }
        if !saw_digit {
            return None;
        }
        let slice = std::str::from_utf8(&self.bytes[start..self.pos]).ok()?;
        slice.parse::<f64>().ok()
    }
}

pub fn copy_text_to_clipboard(text: &str) -> bool {
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    wide.push(0);
    let byte_len = wide.len() * std::mem::size_of::<u16>();

    unsafe {
        if OpenClipboard(None).is_err() {
            return false;
        }
        let _ = EmptyClipboard();
        let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, byte_len) else {
            let _ = CloseClipboard();
            return false;
        };
        let ptr = GlobalLock(hmem);
        if ptr.is_null() {
            let _ = CloseClipboard();
            return false;
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr().cast::<u8>(), ptr.cast::<u8>(), byte_len);
        let _ = GlobalUnlock(hmem);
        let ok = SetClipboardData(CF_UNICODETEXT, Some(HANDLE(hmem.0))).is_ok();
        let _ = CloseClipboard();
        ok
    }
}

pub fn paste_text_from_clipboard() -> Option<String> {
    unsafe {
        if OpenClipboard(None).is_err() {
            return None;
        }
        let handle = match GetClipboardData(CF_UNICODETEXT) {
            Ok(h) => h,
            Err(_) => {
                let _ = CloseClipboard();
                return None;
            }
        };
        let hglobal = HGLOBAL(handle.0);
        let ptr = GlobalLock(hglobal);
        if ptr.is_null() {
            let _ = CloseClipboard();
            return None;
        }
        let wide_ptr = ptr.cast::<u16>();
        let mut len = 0usize;
        while *wide_ptr.add(len) != 0 && len < 1024 {
            len += 1;
        }
        let slice = std::slice::from_raw_parts(wide_ptr, len);
        let s = String::from_utf16_lossy(slice);
        let _ = GlobalUnlock(hglobal);
        let _ = CloseClipboard();
        Some(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_calc_handles_precedence_and_parentheses() {
        assert_eq!(
            eval_quick_calc("2 + 3 * 4"),
            Some(("14".into(), "2 + 3 * 4".into()))
        );
        assert_eq!(
            eval_quick_calc("(2 + 3) * 4"),
            Some(("20".into(), "(2 + 3) * 4".into()))
        );
        assert_eq!(
            eval_quick_calc("= 10 / 4"),
            Some(("2.5".into(), "10 / 4".into()))
        );
        assert_eq!(
            eval_quick_calc("2^10"),
            Some(("1024".into(), "2^10".into()))
        );
        assert_eq!(
            eval_quick_calc("-5 + 12"),
            Some(("7".into(), "-5 + 12".into()))
        );
    }

    #[test]
    fn quick_calc_rejects_plain_numbers_and_div_zero() {
        assert_eq!(eval_quick_calc("2026"), None);
        assert_eq!(eval_quick_calc("10 / 0"), None);
        assert_eq!(eval_quick_calc("notepad"), None);
    }

    #[test]
    fn normalize_app_key_dedups_variants() {
        assert_eq!(normalize_app_key("WhatsApp Desktop"), "whatsapp");
        assert_eq!(normalize_app_key("  WhatsApp  "), "whatsapp");
    }
}
