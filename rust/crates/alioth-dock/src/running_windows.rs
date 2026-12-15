use crate::effects::set_rgba;
use crate::gfx::{load_bitmap_from_bgra_ctx, parse_hex_rgb};
use crate::icon_extract;
use crate::icons::{DockItemEntry, GroupChildEntry};
use crate::layout::{ItemKind, LayoutItem};
use alioth_core::paths::app_dir;
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::path::Path;
use windows::core::{BOOL, GUID, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, PROPERTYKEY};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap1, ID2D1DeviceContext, ID2D1SolidColorBrush, D2D1_ELLIPSE, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PropVariantToStringAlloc};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, BringWindowToTop, EnumWindows, FindWindowExW, GetClassNameW,
    GetWindow, GetWindowLongW, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId,
    IsIconic, IsWindow, IsWindowVisible, SetForegroundWindow, ShowWindow, ASFW_ANY, GWL_EXSTYLE,
    GW_OWNER, SW_RESTORE, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
};
use windows_numerics::Vector2;

const PKEY_AUMID: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0x9F4C2855_9F79_4B39_A8D0_E1D42DE1D5F3),
    pid: 5,
};

const IGNORE_CLASSES: &[&str] = &[
    "Progman",
    "WorkerW",
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "Windows.UI.Core.CoreWindow",
    "TaskListThumbnailWnd",
    "NotifyIconOverflowWindow",
    "TopLevelWindowForOverflowXamlIsland",
    "Xaml_WindowedPopupClass",
    "ForegroundStaging",
    "EdgeUiInputTopWndClass",
    "MultitaskingViewFrame",
];

const IGNORE_EXES: &[&str] = &[
    "searchhost.exe",
    "startmenuexperiencehost.exe",
    "shellexperiencehost.exe",
    "textinputhost.exe",
    "lockapp.exe",
    "explorer.exe",
];

#[derive(Debug, Clone)]
pub struct WindowRecord {
    pub hwnd_raw: isize,
    pub exe_base: String,
    pub exe_path: String,
    pub title: String,
    pub title_l: String,
    pub cls_l: String,
    pub aumid: String,
    pub aumid_l: String,
    pub iconic: bool,
    pub tabs_l: Vec<String>,
}

#[derive(Clone)]
struct CachedHwndMeta {
    pid: u32,
    cls_name: String,
    exe_path: String,
    exe_base: String,
    cls_l: String,
    aumid: String,
    aumid_l: String,
}

#[derive(Clone)]
pub struct DynamicOpenSpec {
    pub id: String,
    pub name: String,
    pub target: String,
    pub aumid: String,
    pub dyn_key: String,
    pub icon_path: String,
    pub hwnd_raw: isize,
}

pub struct RunningWindowsScanner {
    meta_cache: HashMap<isize, CachedHwndMeta>,
    dyn_bitmap_cache: HashMap<String, ID2D1Bitmap1>,
    pub records: Vec<WindowRecord>,
}

impl RunningWindowsScanner {
    pub fn new() -> Self {
        Self {
            meta_cache: HashMap::new(),
            dyn_bitmap_cache: HashMap::new(),
            records: Vec::new(),
        }
    }

    pub fn scan(&mut self, own_pid: u32) -> &[WindowRecord] {
        struct EnumCtx<'a> {
            own_pid: u32,
            meta_cache: &'a mut HashMap<isize, CachedHwndMeta>,
            live_hwnds: HashSet<isize>,
            records: Vec<WindowRecord>,
        }

        unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
            let ctx = &mut *(lparam.0 as *mut EnumCtx<'_>);
            if !IsWindowVisible(hwnd).as_bool() {
                return BOOL(1);
            }
            let title_len = GetWindowTextLengthW(hwnd);
            if title_len <= 0 {
                return BOOL(1);
            }
            let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            if (ex_style & WS_EX_TOOLWINDOW.0) != 0 {
                return BOOL(1);
            }
            let mut cls_buf = [0u16; 64];
            let cls_len = GetClassNameW(hwnd, &mut cls_buf);
            if cls_len <= 0 {
                return BOOL(1);
            }
            let cls_name = String::from_utf16_lossy(&cls_buf[..cls_len as usize]);
            if IGNORE_CLASSES.iter().any(|c| *c == cls_name) {
                return BOOL(1);
            }
            if GetWindow(hwnd, GW_OWNER).is_ok_and(|o| !o.0.is_null())
                && (ex_style & WS_EX_APPWINDOW.0) == 0
            {
                return BOOL(1);
            }
            let mut cloaked: i32 = 0;
            let cloak_res = DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                (&mut cloaked as *mut i32).cast::<c_void>(),
                std::mem::size_of::<i32>() as u32,
            );
            if cloak_res.is_ok() && cloaked != 0 {
                return BOOL(1);
            }

            let mut pid = 0u32;
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == 0 || pid == ctx.own_pid {
                return BOOL(1);
            }

            let hwnd_raw = hwnd.0 as isize;
            ctx.live_hwnds.insert(hwnd_raw);

            let meta = if let Some(cached) = ctx.meta_cache.get(&hwnd_raw) {
                if cached.pid == pid && cached.cls_name == cls_name {
                    cached.clone()
                } else {
                    match build_meta(hwnd, pid, cls_name) {
                        Some(m) => {
                            ctx.meta_cache.insert(hwnd_raw, m.clone());
                            m
                        }
                        None => return BOOL(1),
                    }
                }
            } else {
                match build_meta(hwnd, pid, cls_name) {
                    Some(m) => {
                        ctx.meta_cache.insert(hwnd_raw, m.clone());
                        m
                    }
                    None => return BOOL(1),
                }
            };

            let mut tbuf = vec![0u16; (title_len as usize) + 2];
            let got_t = GetWindowTextW(hwnd, &mut tbuf);
            let title = if got_t > 0 {
                String::from_utf16_lossy(&tbuf[..got_t as usize])
                    .trim()
                    .to_string()
            } else {
                String::new()
            };
            if title.starts_with("Configuración - Alioth Dockbar") {
                return BOOL(1);
            }

            let mut tabs_l = Vec::new();
            if meta.exe_base == "explorer.exe" && meta.cls_l == "cabinetwclass" {
                let mut child = HWND::default();
                let tab_cls = HSTRING::from("ShellTabWindowClass");
                for _ in 0..20 {
                    let Ok(nxt) = FindWindowExW(
                        Some(hwnd),
                        Some(child),
                        PCWSTR(tab_cls.as_ptr()),
                        PCWSTR::null(),
                    ) else {
                        break;
                    };
                    if nxt.0.is_null() {
                        break;
                    }
                    child = nxt;
                    let clen = GetWindowTextLengthW(child);
                    if clen > 0 {
                        let mut cbuf = vec![0u16; (clen as usize) + 2];
                        let cg = GetWindowTextW(child, &mut cbuf);
                        if cg > 0 {
                            let ct = String::from_utf16_lossy(&cbuf[..cg as usize])
                                .trim()
                                .to_ascii_lowercase();
                            if !ct.is_empty() {
                                tabs_l.push(ct);
                            }
                        }
                    }
                }
            }

            let fallback_title = Path::new(&meta.exe_base)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(&meta.exe_base)
                .to_string();
            let final_title = if title.is_empty() {
                fallback_title
            } else {
                title
            };
            let title_l = final_title.to_ascii_lowercase();

            ctx.records.push(WindowRecord {
                hwnd_raw,
                exe_base: meta.exe_base,
                exe_path: meta.exe_path,
                title: final_title,
                title_l,
                cls_l: meta.cls_l,
                aumid: meta.aumid,
                aumid_l: meta.aumid_l,
                iconic: IsIconic(hwnd).as_bool(),
                tabs_l,
            });
            BOOL(1)
        }

        let mut enum_ctx = EnumCtx {
            own_pid,
            meta_cache: &mut self.meta_cache,
            live_hwnds: HashSet::new(),
            records: Vec::new(),
        };
        unsafe {
            let _ = EnumWindows(
                Some(enum_proc),
                LPARAM((&mut enum_ctx as *mut EnumCtx<'_>) as isize),
            );
        }
        let live = enum_ctx.live_hwnds;
        let records = enum_ctx.records;
        self.meta_cache.retain(|k, _| live.contains(k));
        self.records = records;
        &self.records
    }

    pub fn build_dynamic_items(
        &mut self,
        pinned_items: &[DockItemEntry],
        d2d_ctx: &ID2D1DeviceContext,
        base_size: f64,
        max_zoom: f64,
        log: &mut dyn FnMut(&str),
    ) -> Vec<DockItemEntry> {
        let mut top_pinned_hwnds = HashSet::<isize>::new();
        let mut folder_child_by_hwnd: HashMap<isize, &GroupChildEntry> = HashMap::new();

        for pit in pinned_items {
            if pit.layout.kind == ItemKind::App {
                for w in match_item_windows(pit, &self.records) {
                    top_pinned_hwnds.insert(w.hwnd_raw);
                }
            } else if pit.layout.kind == ItemKind::Group {
                for sub in &pit.children {
                    for w in match_child_windows(sub, &self.records) {
                        folder_child_by_hwnd.entry(w.hwnd_raw).or_insert(sub);
                    }
                }
            }
        }

        let mut seen_keys = HashSet::<String>::new();
        let mut specs = Vec::<DynamicOpenSpec>::new();
        let browser_suffixes = [
            " - Google Chrome",
            " - Microsoft Edge",
            " - Microsoft\u{200b} Edge",
            " - Brave",
            " - Chromium",
        ];

        for w in &self.records {
            if specs.len() >= 14 {
                break;
            }
            if top_pinned_hwnds.contains(&w.hwnd_raw) {
                continue;
            }
            let is_explorer_folder = w.exe_base == "explorer.exe" && w.cls_l == "cabinetwclass";
            if IGNORE_EXES.contains(&w.exe_base.as_str()) && !is_explorer_folder {
                continue;
            }
            let is_pwa = is_browser_pwa_window(w);
            if w.exe_base == "applicationframehost.exe"
                && w.aumid_l.is_empty()
                && w.title.is_empty()
            {
                continue;
            }

            let matched_sub = folder_child_by_hwnd.get(&w.hwnd_raw).copied();
            let dyn_key = if let Some(sub) = matched_sub.filter(|s| !s.id.is_empty()) {
                format!("sub:{}", sub.id)
            } else if is_explorer_folder {
                format!("folder:{}", w.hwnd_raw)
            } else if is_pwa || w.exe_base == "applicationframehost.exe" {
                let tail = if w.aumid_l.is_empty() {
                    &w.title_l
                } else {
                    &w.aumid_l
                };
                format!("pwa:{tail}")
            } else {
                format!("exe:{}", w.exe_path.to_ascii_lowercase())
            };

            if !seen_keys.insert(dyn_key.clone()) {
                continue;
            }

            let (short_name, pref_icon) = if let Some(sub) =
                matched_sub.filter(|s| !s.name.is_empty())
            {
                (sub.name.clone(), sub.icon_path.clone())
            } else {
                let mut disp = w.title.clone();
                if is_explorer_folder {
                    for esfx in [
                        " - Explorador de archivos",
                        " - File Explorer",
                        " y 1 pestaña más - Explorador de archivos",
                    ] {
                        if let Some(prefix) = disp.strip_suffix(esfx) {
                            if !prefix.trim().is_empty() {
                                disp = prefix.trim().to_string();
                            }
                        }
                    }
                    if let Some((head, _)) = disp.split_once(" - Explorador de archivos") {
                        disp = head.trim().to_string();
                    } else if let Some((head, _)) = disp.split_once(" - File Explorer") {
                        disp = head.trim().to_string();
                    }
                } else {
                    for sfx in browser_suffixes {
                        if let Some(prefix) = disp.strip_suffix(sfx) {
                            if !prefix.trim().is_empty() {
                                disp = prefix.trim().to_string();
                            }
                        }
                    }
                    if !is_pwa && w.exe_base != "whatsapp.root.exe" && w.exe_base != "whatsapp.exe"
                    {
                        if let Some((_, tail)) = disp.rsplit_once(" - ") {
                            let tail = tail.trim();
                            if tail.chars().count() >= 3 {
                                disp = tail.to_string();
                            }
                        }
                    }
                }
                let truncated = if disp.chars().count() > 27 {
                    let s: String = disp.chars().take(25).collect();
                    format!("{s}…")
                } else {
                    disp
                };
                (truncated, String::new())
            };

            let dyn_id = format!("dyn_{:06x}", fnv1a_32(&dyn_key));
            specs.push(DynamicOpenSpec {
                id: dyn_id,
                name: short_name,
                target: w.exe_path.clone(),
                aumid: w.aumid.clone(),
                dyn_key,
                icon_path: pref_icon,
                hwnd_raw: w.hwnd_raw,
            });
        }

        let cache_keys: HashSet<String> = specs
            .iter()
            .map(|s| format!("{}|{}", s.dyn_key, s.icon_path))
            .collect();
        self.dyn_bitmap_cache.retain(|k, _| cache_keys.contains(k));

        let ic_px = (base_size * max_zoom).round().clamp(32.0, 256.0) as u32;
        let cache_dir = app_dir().join("cache").join("icons");
        let mut out = Vec::with_capacity(specs.len());

        for spec in specs {
            let ck = format!("{}|{}", spec.dyn_key, spec.icon_path);
            let bmp = if let Some(existing) = self.dyn_bitmap_cache.get(&ck).cloned() {
                Some(existing)
            } else {
                let mut loaded = None;
                if !spec.icon_path.is_empty() && Path::new(&spec.icon_path).exists() {
                    // Carga rápida desde PNG si el ítem pertenece a una carpeta
                    if let Some((w, h, bgra)) = icon_extract::extract_window_icon_bgra(
                        HWND(spec.hwnd_raw as *mut c_void),
                        &spec.icon_path,
                        &spec.aumid,
                        ic_px,
                    ) {
                        loaded = load_bitmap_from_bgra_ctx(d2d_ctx, w, h, &bgra).ok();
                    }
                }
                if loaded.is_none() {
                    if let Some((w, h, bgra)) = icon_extract::extract_window_icon_bgra(
                        HWND(spec.hwnd_raw as *mut c_void),
                        &spec.target,
                        &spec.aumid,
                        ic_px,
                    ) {
                        match load_bitmap_from_bgra_ctx(d2d_ctx, w, h, &bgra) {
                            Ok(b) => loaded = Some(b),
                            Err(e) => log(&format!("[DynIcon] {e}")),
                        }
                    } else if let Some(png) =
                        icon_extract::extract_icon_to_png(&spec.target, "", &cache_dir, ic_px)
                    {
                        if let Some((w, h, bgra)) = icon_extract::extract_window_icon_bgra(
                            HWND::default(),
                            &png.to_string_lossy(),
                            "",
                            ic_px,
                        ) {
                            loaded = load_bitmap_from_bgra_ctx(d2d_ctx, w, h, &bgra).ok();
                        }
                    }
                }
                if let Some(b) = loaded.as_ref() {
                    if self.dyn_bitmap_cache.len() >= 36 {
                        self.dyn_bitmap_cache.clear();
                    }
                    self.dyn_bitmap_cache.insert(ck, b.clone());
                }
                loaded
            };

            out.push(DockItemEntry {
                id: spec.id,
                layout: LayoutItem {
                    kind: ItemKind::RunningWin,
                    aspect: 1.0,
                },
                name: spec.name,
                target: spec.target,
                args: String::new(),
                action_type: String::new(),
                run_as_admin: false,
                icon_scale: 1.0,
                normalize_icon: false,
                trim_scale: 1.0,
                icon_path: spec.icon_path,
                cached_px: ic_px,
                bitmap: bmp,
                children: Vec::new(),
                is_dynamic: true,
                hwnd_raw: spec.hwnd_raw,
                aumid: spec.aumid,
                dyn_key: spec.dyn_key,
            });
        }
        out
    }
}

fn fnv1a_32(s: &str) -> u32 {
    let mut h: u32 = 0x811c9dc5;
    for b in s.as_bytes() {
        h ^= u32::from(*b);
        h = h.wrapping_mul(0x01000193);
    }
    h & 0x00FF_FFFF
}

fn build_meta(hwnd: HWND, pid: u32, cls_name: String) -> Option<CachedHwndMeta> {
    let hproc = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut path_buf = [0u16; 1024];
    let mut path_len = path_buf.len() as u32;
    let ok = unsafe {
        QueryFullProcessImageNameW(
            hproc,
            PROCESS_NAME_WIN32,
            windows::core::PWSTR(path_buf.as_mut_ptr()),
            &mut path_len,
        )
    };
    unsafe {
        let _ = windows::Win32::Foundation::CloseHandle(hproc);
    }
    if ok.is_err() || path_len == 0 {
        return None;
    }
    let exe_path = String::from_utf16_lossy(&path_buf[..path_len as usize]);
    let exe_base = Path::new(&exe_path)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let cls_l = cls_name.to_ascii_lowercase();

    let need_aumid = cls_l.starts_with("chrome_widgetwin")
        || matches!(
            exe_base.as_str(),
            "chrome.exe"
                | "msedge.exe"
                | "brave.exe"
                | "applicationframehost.exe"
                | "whatsapp.root.exe"
                | "whatsapp.exe"
                | "ms-teams.exe"
                | "claude.exe"
                | "codex.exe"
                | "electron.exe"
        );
    let aumid = if need_aumid {
        query_window_aumid(hwnd)
    } else {
        String::new()
    };
    let aumid_l = aumid.to_ascii_lowercase();

    Some(CachedHwndMeta {
        pid,
        cls_name,
        exe_path,
        exe_base,
        cls_l,
        aumid,
        aumid_l,
    })
}

fn query_window_aumid(hwnd: HWND) -> String {
    let Ok(store) = (unsafe { SHGetPropertyStoreForWindow::<IPropertyStore>(hwnd) }) else {
        return String::new();
    };
    let Ok(mut pv) = (unsafe { store.GetValue(&PKEY_AUMID) }) else {
        return String::new();
    };
    let out = match unsafe { PropVariantToStringAlloc(&pv) } {
        Ok(pw) if !pw.is_null() => {
            let s = unsafe { pw.to_string() }.unwrap_or_default();
            unsafe { CoTaskMemFree(Some(pw.0.cast::<c_void>())) };
            s
        }
        _ => String::new(),
    };
    unsafe {
        let _ = PropVariantClear(&mut pv);
    }
    out
}

pub fn is_browser_pwa_window(w: &WindowRecord) -> bool {
    let aum = w.aumid_l.trim();
    if w.title_l.starts_with("configuración - alioth dockbar") {
        return false;
    }
    if aum.contains("_crx_")
        || aum.starts_with("apps.")
        || aum.starts_with("chrome._crx_")
        || aum.starts_with("msedge._crx_")
        || aum.starts_with("microsoft.msedge._crx_")
    {
        return true;
    }
    if w.cls_l.starts_with("chrome_widgetwin")
        && matches!(
            w.exe_base.as_str(),
            "chrome.exe" | "msedge.exe" | "brave.exe"
        )
    {
        let browser_suffixes = [
            " - google chrome",
            " - microsoft edge",
            " - microsoft\u{200b} edge",
            " - brave",
            " - chromium",
        ];
        if !browser_suffixes.iter().any(|sfx| w.title_l.ends_with(sfx)) {
            return true;
        }
    }
    false
}

pub fn match_item_windows<'a>(
    item: &DockItemEntry,
    records: &'a [WindowRecord],
) -> Vec<&'a WindowRecord> {
    if item.layout.kind == ItemKind::RunningWin {
        let aum_l = item.aumid.trim().to_ascii_lowercase();
        if !aum_l.is_empty() {
            let m: Vec<&WindowRecord> = records.iter().filter(|w| w.aumid_l == aum_l).collect();
            if !m.is_empty() {
                return m;
            }
        }
        let m: Vec<&WindowRecord> = records
            .iter()
            .filter(|w| w.hwnd_raw == item.hwnd_raw)
            .collect();
        if !m.is_empty() {
            return m;
        }
        let t_exe = Path::new(item.target.trim())
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if !t_exe.is_empty() && t_exe != "explorer.exe" {
            return records
                .iter()
                .filter(|w| w.exe_base == t_exe && !is_browser_pwa_window(w))
                .collect();
        }
        return Vec::new();
    }

    if item.layout.kind == ItemKind::Group {
        let mut seen = HashSet::<isize>::new();
        let mut out = Vec::new();
        for ch in &item.children {
            for w in match_child_windows(ch, records) {
                if seen.insert(w.hwnd_raw) {
                    out.push(w);
                }
            }
        }
        return out;
    }

    if item.layout.kind != ItemKind::App {
        return Vec::new();
    }

    match_app_fields(&item.name, &item.target, &item.args, records)
}

pub fn match_child_windows<'a>(
    child: &GroupChildEntry,
    records: &'a [WindowRecord],
) -> Vec<&'a WindowRecord> {
    if child.kind != ItemKind::App {
        return Vec::new();
    }
    match_app_fields(&child.name, &child.target, &child.args, records)
}

fn strip_parens_lower(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut depth = 0i32;
    for ch in s.trim().chars() {
        match ch {
            '(' => depth += 1,
            ')' => {
                if depth > 0 {
                    depth -= 1;
                }
            }
            _ if depth == 0 => out.push(ch),
            _ => {}
        }
    }
    out.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

fn match_app_fields<'a>(
    name: &str,
    target_raw: &str,
    args_raw: &str,
    records: &'a [WindowRecord],
) -> Vec<&'a WindowRecord> {
    let target = target_raw.trim().trim_matches('"');
    let target_l = target.to_ascii_lowercase();
    let target_exe = Path::new(target)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let target_ext = Path::new(&target_exe)
        .extension()
        .and_then(|s| s.to_str())
        .map(|e| format!(".{e}"))
        .unwrap_or_default();
    let args_l = args_raw.trim().to_ascii_lowercase();
    let clean_name = strip_parens_lower(name);

    let is_shell_app =
        args_l.contains("shell:appsfolder\\") || target_l.starts_with("shell:appsfolder\\");
    let is_browser_proxy = target_exe == "chrome_proxy.exe"
        || target_exe == "msedge_proxy.exe"
        || args_l.contains("--app-id=")
        || args_l.contains("--app=");

    // Caso A: Carpeta del sistema de archivos fijada
    let is_folder_path = !target.is_empty()
        && target_exe != "explorer.exe"
        && !is_shell_app
        && !target_l.starts_with("http://")
        && !target_l.starts_with("https://")
        && !target_l.starts_with("shell:")
        && args_l.is_empty()
        && ((target_ext.is_empty() && (target.contains('\\') || target.contains('/')))
            || Path::new(target).is_dir());

    if is_folder_path {
        let folder_base = Path::new(target.trim_end_matches(['\\', '/']))
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if folder_base.is_empty() {
            return Vec::new();
        }
        let prefix_dash = format!("{folder_base} - ");
        let suffix_bs = format!("\\{folder_base}");
        return records
            .iter()
            .filter(|w| {
                w.exe_base == "explorer.exe"
                    && w.cls_l == "cabinetwclass"
                    && std::iter::once(&w.title_l).chain(w.tabs_l.iter()).any(|c| {
                        c == &folder_base || c.starts_with(&prefix_dash) || c.ends_with(&suffix_bs)
                    })
            })
            .collect();
    }

    // Caso B: UWP / Store / Shell:AppsFolder o PWA Edge/Chrome
    if is_shell_app || is_browser_proxy {
        if let Some(rest) = args_l.split("--app-id=").nth(1) {
            let app_id = rest.split([' ', '"', '\'']).next().unwrap_or("").trim();
            if !app_id.is_empty() {
                let m: Vec<&WindowRecord> = records
                    .iter()
                    .filter(|w| w.aumid_l.contains(app_id))
                    .collect();
                if !m.is_empty() {
                    return m;
                }
            }
        }

        let shell_src = if args_l.contains("shell:appsfolder\\") {
            &args_l
        } else {
            &target_l
        };
        if let Some(rest) = shell_src.split("shell:appsfolder\\").nth(1) {
            let expected_aumid = rest.split('"').next().unwrap_or("").trim();
            if !expected_aumid.is_empty() {
                let pkg_prefix = expected_aumid
                    .split_once('!')
                    .map(|(p, _)| p)
                    .unwrap_or(expected_aumid);
                let m: Vec<&WindowRecord> = records
                    .iter()
                    .filter(|w| {
                        w.aumid_l == expected_aumid
                            || (pkg_prefix.len() >= 6 && w.aumid_l.contains(pkg_prefix))
                    })
                    .collect();
                if !m.is_empty() {
                    return m;
                }
            }
        }

        let combined_src = format!("{target_l} {args_l}");
        if combined_src.contains("whatsapp") {
            return records
                .iter()
                .filter(|w| {
                    matches!(w.exe_base.as_str(), "whatsapp.exe" | "whatsapp.root.exe")
                        || (w.exe_base == "applicationframehost.exe"
                            && w.title_l.contains("whatsapp"))
                })
                .collect();
        }
        if combined_src.contains("msteams") {
            return records
                .iter()
                .filter(|w| {
                    matches!(w.exe_base.as_str(), "ms-teams.exe" | "teams.exe")
                        || (w.exe_base == "applicationframehost.exe" && w.title_l.contains("teams"))
                })
                .collect();
        }
        if combined_src.contains("anthropicclaude") {
            return records
                .iter()
                .filter(|w| {
                    w.exe_base == "claude.exe"
                        || (matches!(
                            w.exe_base.as_str(),
                            "claude.exe" | "electron.exe" | "applicationframehost.exe"
                        ) && w.title_l.contains("claude"))
                })
                .collect();
        }
        if combined_src.contains("openai.codex") {
            return records
                .iter()
                .filter(|w| {
                    w.exe_base == "codex.exe"
                        || (matches!(
                            w.exe_base.as_str(),
                            "codex.exe" | "electron.exe" | "applicationframehost.exe"
                        ) && w.title_l.contains("codex"))
                })
                .collect();
        }

        let mut tokens = Vec::<String>::new();
        if clean_name.chars().count() >= 3 {
            tokens.push(clean_name.clone());
            for sep in [" - ", " · ", " | "] {
                if clean_name.contains(sep) {
                    for part in clean_name.split(sep) {
                        let pt = part.trim();
                        if pt.chars().count() >= 4 && !tokens.iter().any(|t| t == pt) {
                            tokens.push(pt.to_string());
                        }
                    }
                }
            }
        }
        for kw in ["chatgpt", "powerapps", "keep.google", "claude", "gemini"] {
            if args_l.contains(kw) && !tokens.iter().any(|t| t == kw) {
                tokens.push(kw.to_string());
            }
        }
        if tokens.is_empty() {
            return Vec::new();
        }
        let browser_suffixes = [
            " - google chrome",
            " - microsoft edge",
            " - microsoft\u{200b} edge",
            " - chromium",
        ];
        return records
            .iter()
            .filter(|w| {
                let standalone_pwa = w.aumid_l.starts_with("chrome._crx_")
                    || w.aumid_l.starts_with("msedge._crx_")
                    || (w.cls_l.starts_with("chrome_widgetwin")
                        && !browser_suffixes.iter().any(|s| w.title_l.ends_with(s)))
                    || w.exe_base == "applicationframehost.exe";
                standalone_pwa && tokens.iter().any(|t| w.title_l.contains(t))
            })
            .collect();
    }

    // Caso C: Explorador normal
    if target_exe == "explorer.exe" {
        return records
            .iter()
            .filter(|w| w.exe_base == "explorer.exe" && w.cls_l == "cabinetwclass")
            .collect();
    }

    // Caso D: Scripts
    if matches!(target_ext.as_str(), ".bat" | ".cmd" | ".ps1" | ".vbs") {
        let stem = Path::new(&target_exe)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        let mut kws = Vec::<String>::new();
        if !matches!(stem, "iniciar" | "start" | "run" | "main" | "launch") && stem.len() >= 4 {
            kws.push(stem.to_string());
        }
        if clean_name.len() >= 4 && !kws.iter().any(|k| k == &clean_name) {
            kws.push(clean_name);
        }
        return records
            .iter()
            .filter(|w| {
                matches!(
                    w.exe_base.as_str(),
                    "cmd.exe"
                        | "powershell.exe"
                        | "pwsh.exe"
                        | "windowsterminal.exe"
                        | "conhost.exe"
                        | "python.exe"
                        | "pythonw.exe"
                ) && kws.iter().any(|k| w.title_l.contains(k))
            })
            .collect();
    }

    // Caso E: Documentos
    if matches!(
        target_ext.as_str(),
        ".xlsm" | ".xlsx" | ".xls" | ".docx" | ".doc" | ".pptx" | ".ppt" | ".pdf" | ".txt" | ".csv"
    ) {
        let doc_stem = Path::new(&target_exe)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        if doc_stem.len() < 4 {
            return Vec::new();
        }
        return records
            .iter()
            .filter(|w| w.title_l.contains(doc_stem))
            .collect();
    }

    // Caso F: Ejecutable estándar de escritorio (excluye PWAs cuando el icono es Chrome/Edge/Brave)
    if target_exe.is_empty() {
        return Vec::new();
    }
    if matches!(
        target_exe.as_str(),
        "chrome.exe" | "msedge.exe" | "brave.exe"
    ) {
        records
            .iter()
            .filter(|w| w.exe_base == target_exe && !is_browser_pwa_window(w))
            .collect()
    } else {
        records
            .iter()
            .filter(|w| w.exe_base == target_exe)
            .collect()
    }
}

pub fn activate_window(hwnd_raw: isize) -> bool {
    let hwnd = HWND(hwnd_raw as *mut c_void);
    if hwnd.0.is_null() || !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        return false;
    }
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        let _ = BringWindowToTop(hwnd);
        let _ = SetForegroundWindow(hwnd);
    }
    true
}

/// Mezcla ítems fijados con las ventanas abiertas dinámicas (`show_open_windows`)
/// según `open_windows_position` (`left`, `center`, `right`).
pub fn combine_pinned_and_dynamic(
    mut pinned: Vec<DockItemEntry>,
    dynamic_items: Vec<DockItemEntry>,
    show_open: bool,
    open_windows_pos: &str,
) -> (Vec<DockItemEntry>, Vec<Option<usize>>) {
    if !show_open || dynamic_items.is_empty() {
        let map = (0..pinned.len()).map(Some).collect();
        return (pinned, map);
    }

    let make_dyn_sep = |sep_id: &str| DockItemEntry {
        id: sep_id.to_string(),
        layout: LayoutItem {
            kind: ItemKind::Separator,
            aspect: 1.0,
        },
        name: String::new(),
        target: String::new(),
        args: String::new(),
        action_type: String::new(),
        run_as_admin: false,
        icon_scale: 1.0,
        normalize_icon: false,
        trim_scale: 1.0,
        icon_path: String::new(),
        cached_px: 0,
        bitmap: None,
        children: Vec::new(),
        is_dynamic: true,
        hwnd_raw: 0,
        aumid: String::new(),
        dyn_key: String::new(),
    };

    let mut combined = Vec::with_capacity(pinned.len() + dynamic_items.len() + 2);
    let mut disp_to_pinned = Vec::with_capacity(pinned.len() + dynamic_items.len() + 2);

    let pos = open_windows_pos.trim().to_ascii_lowercase();
    if pos == "left" {
        let had_pinned = !pinned.is_empty();
        let first_is_sep = pinned
            .first()
            .is_some_and(|p| p.layout.kind == ItemKind::Separator);
        for d in dynamic_items {
            combined.push(d);
            disp_to_pinned.push(None);
        }
        if had_pinned && !first_is_sep {
            combined.push(make_dyn_sep("__dyn_sep_r__"));
            disp_to_pinned.push(None);
        }
        for (i, p) in pinned.into_iter().enumerate() {
            combined.push(p);
            disp_to_pinned.push(Some(i));
        }
    } else if pos == "center" && !pinned.is_empty() {
        let mid = pinned.len().div_ceil(2);
        let tail = pinned.split_off(mid);
        let need_left_sep = pinned
            .last()
            .is_some_and(|p| p.layout.kind != ItemKind::Separator);
        let need_right_sep = tail
            .first()
            .is_some_and(|p| p.layout.kind != ItemKind::Separator);

        for (i, p) in pinned.into_iter().enumerate() {
            combined.push(p);
            disp_to_pinned.push(Some(i));
        }
        if need_left_sep {
            combined.push(make_dyn_sep("__dyn_sep_l__"));
            disp_to_pinned.push(None);
        }
        for d in dynamic_items {
            combined.push(d);
            disp_to_pinned.push(None);
        }
        if need_right_sep {
            combined.push(make_dyn_sep("__dyn_sep_r__"));
            disp_to_pinned.push(None);
        }
        for (j, p) in tail.into_iter().enumerate() {
            combined.push(p);
            disp_to_pinned.push(Some(mid + j));
        }
    } else {
        let need_sep = pinned
            .last()
            .is_some_and(|p| p.layout.kind != ItemKind::Separator);
        for (i, p) in pinned.into_iter().enumerate() {
            combined.push(p);
            disp_to_pinned.push(Some(i));
        }
        if need_sep {
            combined.push(make_dyn_sep("__dyn_sep__"));
            disp_to_pinned.push(None);
        }
        for d in dynamic_items {
            combined.push(d);
            disp_to_pinned.push(None);
        }
    }

    (combined, disp_to_pinned)
}

/// Dibuja el indicador de app en ejecución (`dot`, `pill`, `line`, `ring`, `diamond`) en los 4 bordes.
#[allow(clippy::too_many_arguments)]
pub fn draw_running_indicator(
    ctx: &ID2D1DeviceContext,
    brush: &ID2D1SolidColorBrush,
    indicator_style: &str,
    indicator_hex: &str,
    indicator_size: f32,
    center: (f32, f32),
    vertical: bool,
    item_extent: f32,
) {
    let (r, g, b) = parse_hex_rgb(indicator_hex);
    let sz = indicator_size.clamp(3.0, 12.0);
    let (cx, cy) = center;
    let st = indicator_style.trim().to_ascii_lowercase();

    match st.as_str() {
        "pill" => {
            let half_long = (sz * 1.8).max(6.0);
            let half_short = (sz * 0.45).max(2.0);
            let (hx, hy) = if vertical {
                (half_short, half_long)
            } else {
                (half_long, half_short)
            };
            let rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: cx - hx,
                    top: cy - hy,
                    right: cx + hx,
                    bottom: cy + hy,
                },
                radiusX: half_short,
                radiusY: half_short,
            };
            set_rgba(brush, r, g, b, 245);
            unsafe {
                ctx.FillRoundedRectangle(&rr, brush);
            }
            set_rgba(brush, 255, 255, 255, 175);
            unsafe {
                ctx.DrawRoundedRectangle(&rr, brush, 1.0, None);
            }
        }
        "line" => {
            let half_long = (item_extent * 0.24 + sz * 1.4).max(10.0);
            let half_short = (sz * 0.35 + 0.8).max(1.5);
            let (hx, hy) = if vertical {
                (half_short, half_long)
            } else {
                (half_long, half_short)
            };
            set_rgba(brush, r, g, b, 95);
            unsafe {
                if vertical {
                    ctx.DrawLine(
                        Vector2 {
                            x: cx,
                            y: cy - half_long,
                        },
                        Vector2 {
                            x: cx,
                            y: cy + half_long,
                        },
                        brush,
                        half_short * 3.0,
                        None,
                    );
                } else {
                    ctx.DrawLine(
                        Vector2 {
                            x: cx - half_long,
                            y: cy,
                        },
                        Vector2 {
                            x: cx + half_long,
                            y: cy,
                        },
                        brush,
                        half_short * 3.0,
                        None,
                    );
                }
            }
            let rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: cx - hx,
                    top: cy - hy,
                    right: cx + hx,
                    bottom: cy + hy,
                },
                radiusX: half_short,
                radiusY: half_short,
            };
            set_rgba(brush, r, g, b, 255);
            unsafe {
                ctx.FillRoundedRectangle(&rr, brush);
            }
        }
        "ring" => {
            let rad = (sz * 0.5 + 1.0).max(3.0);
            let el = D2D1_ELLIPSE {
                point: Vector2 { x: cx, y: cy },
                radiusX: rad,
                radiusY: rad,
            };
            set_rgba(brush, r, g, b, 255);
            unsafe {
                ctx.DrawEllipse(&el, brush, 1.8, None);
            }
        }
        "diamond" => {
            let rad = (sz * 0.55 + 1.0).max(3.2);
            let old = unsafe {
                let mut m = windows_numerics::Matrix3x2::identity();
                ctx.GetTransform(&mut m);
                m
            };
            let rot = windows_numerics::Matrix3x2 {
                m11: std::f32::consts::FRAC_1_SQRT_2,
                m12: std::f32::consts::FRAC_1_SQRT_2,
                m21: -std::f32::consts::FRAC_1_SQRT_2,
                m22: std::f32::consts::FRAC_1_SQRT_2,
                m31: cx - cx * std::f32::consts::FRAC_1_SQRT_2
                    + cy * std::f32::consts::FRAC_1_SQRT_2,
                m32: cy
                    - cx * std::f32::consts::FRAC_1_SQRT_2
                    - cy * std::f32::consts::FRAC_1_SQRT_2,
            };
            let d = rad * std::f32::consts::FRAC_1_SQRT_2;
            let sq = D2D_RECT_F {
                left: cx - d,
                top: cy - d,
                right: cx + d,
                bottom: cy + d,
            };
            unsafe {
                ctx.SetTransform(&rot);
                set_rgba(brush, r, g, b, 245);
                ctx.FillRectangle(&sq, brush);
                set_rgba(brush, 255, 255, 255, 190);
                ctx.DrawRectangle(&sq, brush, 1.0, None);
                ctx.SetTransform(&old);
            }
        }
        _ => {
            let rad = (sz * 0.5 + 0.5).max(2.5);
            let el = D2D1_ELLIPSE {
                point: Vector2 { x: cx, y: cy },
                radiusX: rad,
                radiusY: rad,
            };
            set_rgba(brush, r, g, b, 245);
            unsafe {
                ctx.FillEllipse(&el, brush);
            }
            set_rgba(brush, 255, 255, 255, 185);
            unsafe {
                ctx.DrawEllipse(&el, brush, 1.0, None);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_rec(hwnd: isize, exe: &str, title: &str, cls: &str, aumid: &str) -> WindowRecord {
        WindowRecord {
            hwnd_raw: hwnd,
            exe_base: exe.to_ascii_lowercase(),
            exe_path: format!(r"C:\Apps\{exe}"),
            title: title.to_string(),
            title_l: title.to_ascii_lowercase(),
            cls_l: cls.to_ascii_lowercase(),
            aumid: aumid.to_string(),
            aumid_l: aumid.to_ascii_lowercase(),
            iconic: false,
            tabs_l: Vec::new(),
        }
    }

    #[test]
    fn standard_browser_does_not_match_pwa_windows() {
        let recs = vec![
            mk_rec(
                10,
                "msedge.exe",
                "Trabajo - Microsoft Edge",
                "Chrome_WidgetWin_1",
                "MSEdge",
            ),
            mk_rec(
                11,
                "msedge.exe",
                "ChatGPT",
                "Chrome_WidgetWin_1",
                "msedge._crx_cadlkienfkclaiaibeoongdcgmdikeeg",
            ),
        ];

        let edge_m = match_app_fields("Edge", r"C:\Program Files\Edge\msedge.exe", "", &recs);
        assert_eq!(edge_m.len(), 1);
        assert_eq!(edge_m[0].hwnd_raw, 10);

        let pwa_m = match_app_fields(
            "ChatGPT",
            r"C:\Program Files\Edge\msedge_proxy.exe",
            "--app-id=cadlkienfkclaiaibeoongdcgmdikeeg",
            &recs,
        );
        assert_eq!(pwa_m.len(), 1);
        assert_eq!(pwa_m[0].hwnd_raw, 11);
    }

    #[test]
    fn explorer_folder_matches_title_and_tabs() {
        let mut r = mk_rec(
            20,
            "explorer.exe",
            "Descargas - Explorador de archivos",
            "CabinetWClass",
            "",
        );
        r.tabs_l.push("alioth-dockbar".to_string());
        let recs = vec![r];

        let m_folder = match_app_fields("Lab", r"E:\ALIOTH ADHD LABS\ALIOTH-DOCKBAR", "", &recs);
        assert_eq!(m_folder.len(), 1);
        assert_eq!(m_folder[0].hwnd_raw, 20);
    }
}
