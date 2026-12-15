use crate::effects::set_rgba;
use crate::gfx::{compute_alpha_trim_ratio, load_bitmap_from_bgra_ctx, parse_hex_rgb};
use crate::icon_extract;
use crate::layout::{clock_aspect, ItemKind, LayoutItem};
use alioth_core::config::Config;
use alioth_core::paths::{app_dir, data_dir, resource_dir};
use std::collections::HashMap;
use std::f64::consts::PI;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::GENERIC_READ;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap1, ID2D1DeviceContext, ID2D1SolidColorBrush, ID2D1StrokeStyle,
    D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_ELLIPSE, D2D1_INTERPOLATION_MODE_MULTI_SAMPLE_LINEAR,
    D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{IDWriteTextFormat, DWRITE_MEASURING_MODE_NATURAL};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom,
    WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows_numerics::Vector2;

#[derive(Clone)]
pub struct GroupChildEntry {
    pub id: String,
    pub kind: ItemKind,
    pub name: String,
    pub target: String,
    pub args: String,
    pub action_type: String,
    pub run_as_admin: bool,
    pub icon_scale: f64,
    pub trim_scale: f32,
    pub icon_path: String,
    pub cached_px: u32,
    pub bitmap: Option<ID2D1Bitmap1>,
}

pub struct DockItemEntry {
    pub id: String,
    pub layout: LayoutItem,
    pub name: String,
    pub target: String,
    pub args: String,
    pub action_type: String,
    pub run_as_admin: bool,
    pub icon_scale: f64,
    pub normalize_icon: bool,
    pub trim_scale: f32,
    pub icon_path: String,
    pub cached_px: u32,
    pub bitmap: Option<ID2D1Bitmap1>,
    pub children: Vec<GroupChildEntry>,
    pub is_dynamic: bool,
    pub hwnd_raw: isize,
    pub aumid: String,
    pub dyn_key: String,
}

#[derive(Clone, Copy)]
pub struct BatteryInfo {
    pub has_battery: bool,
    pub percent: u8,
    pub charging: bool,
}

pub struct BatteryCache {
    last: Option<(Instant, BatteryInfo)>,
}

impl BatteryCache {
    pub fn new() -> Self {
        Self { last: None }
    }

    pub fn get(&mut self) -> BatteryInfo {
        let now = Instant::now();
        if let Some((ts, info)) = self.last {
            if now.duration_since(ts) < Duration::from_secs(4) {
                return info;
            }
        }
        let info = query_battery_status();
        self.last = Some((now, info));
        info
    }
}

pub fn query_battery_status() -> BatteryInfo {
    let mut st = SYSTEM_POWER_STATUS::default();
    if unsafe { GetSystemPowerStatus(&mut st) }.is_ok() {
        let has_battery = (st.BatteryFlag & 128) == 0 && st.BatteryLifePercent != 255;
        let percent = if has_battery {
            st.BatteryLifePercent.min(100)
        } else {
            100
        };
        let charging = st.ACLineStatus == 1 || (st.BatteryFlag & 8) != 0;
        BatteryInfo {
            has_battery,
            percent,
            charging,
        }
    } else {
        BatteryInfo {
            has_battery: false,
            percent: 100,
            charging: true,
        }
    }
}

pub fn load_dock_items(
    cfg: &Config,
    d2d_ctx: &ID2D1DeviceContext,
    base_size: f64,
    max_zoom: f64,
    log: &mut dyn FnMut(&str),
) -> Vec<DockItemEntry> {
    sync_dock_items(cfg, d2d_ctx, base_size, max_zoom, Vec::new(), log)
}

/// Recarga los ítems desde `cfg` reutilizando los bitmaps D2D existentes cuando `(icon_path, target_px)` no cambiaron.
pub fn sync_dock_items(
    cfg: &Config,
    d2d_ctx: &ID2D1DeviceContext,
    base_size: f64,
    max_zoom: f64,
    prev_items: Vec<DockItemEntry>,
    log: &mut dyn FnMut(&str),
) -> Vec<DockItemEntry> {
    let mut reused: HashMap<(String, u32), (ID2D1Bitmap1, f32)> = HashMap::new();
    for entry in prev_items {
        if let Some(bmp) = entry.bitmap {
            if !entry.icon_path.is_empty() && entry.cached_px > 0 {
                reused.insert((entry.icon_path, entry.cached_px), (bmp, entry.trim_scale));
            }
        }
        for ch in entry.children {
            if let Some(bmp) = ch.bitmap {
                if !ch.icon_path.is_empty() && ch.cached_px > 0 {
                    reused.insert((ch.icon_path, ch.cached_px), (bmp, ch.trim_scale));
                }
            }
        }
    }
    let cache_dir = app_dir().join("cache").join("icons");

    let folder_icon_px = (cfg
        .get_f64("appearance", "folder_icon_size", 56.0)
        .clamp(32.0, 96.0)
        * 1.15)
        .round()
        .clamp(32.0, 128.0) as u32;

    let clock_aspect_key = cfg.get_str("appearance", "dock_clock_aspect", "");
    let clock_style = cfg.get_str("appearance", "dock_clock_style", "cristal");
    let clock_scale = cfg.get_f64("appearance", "dock_clock_scale", 1.0);
    let resolved_clock_aspect = clock_aspect(clock_aspect_key, clock_style, clock_scale);

    let mut wic: Option<IWICImagingFactory> = None;
    let mut out = Vec::new();
    for raw in cfg.items() {
        let obj = match raw.as_object() {
            Some(o) => o,
            None => continue,
        };
        let ty = obj
            .get("type")
            .and_then(|v| v.as_str())
            .unwrap_or("app")
            .to_ascii_lowercase();
        let kind = match ty.as_str() {
            "app" => ItemKind::App,
            "action" => ItemKind::Action,
            "group" => ItemKind::Group,
            "clock" => ItemKind::Clock,
            "battery" => ItemKind::Battery,
            "separator" => ItemKind::Separator,
            _ => continue,
        };

        let aspect = if kind == ItemKind::Clock {
            resolved_clock_aspect
        } else {
            1.0
        };
        let id = obj
            .get("id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let name = obj
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let target = obj
            .get("target")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let args = obj
            .get("args")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let action_type = obj
            .get("action_type")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let run_as_admin = obj
            .get("run_as_admin")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let icon_scale = obj
            .get("icon_scale")
            .and_then(|v| v.as_f64())
            .unwrap_or(1.0)
            .clamp(0.5, 2.0);
        let normalize_icon = obj
            .get("normalize_icon")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let mut icon_path = obj
            .get("icon_path")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();

        if kind == ItemKind::App
            && !target.trim().is_empty()
            && resolve_icon_file(&icon_path).is_none()
        {
            if let Some(ext) = icon_extract::extract_icon_to_png(&target, &args, &cache_dir, 128) {
                icon_path = ext.to_string_lossy().into_owned();
            }
        }

        let target_px = (base_size * max_zoom * icon_scale)
            .round()
            .clamp(16.0, 512.0) as u32;

        let (bitmap, trim_scale) =
            if kind != ItemKind::Clock && kind != ItemKind::Separator && !icon_path.is_empty() {
                resolve_or_load_bitmap(&reused, &mut wic, d2d_ctx, &icon_path, target_px, log)
            } else {
                (None, 1.0)
            };

        let mut children = Vec::new();
        if kind == ItemKind::Group {
            if let Some(arr) = obj
                .get("items")
                .or_else(|| obj.get("children"))
                .and_then(|v| v.as_array())
            {
                for raw_ch in arr {
                    let Some(cobj) = raw_ch.as_object() else {
                        continue;
                    };
                    let c_ty = cobj
                        .get("type")
                        .and_then(|v| v.as_str())
                        .unwrap_or("app")
                        .to_ascii_lowercase();
                    let c_kind = match c_ty.as_str() {
                        "action" => ItemKind::Action,
                        _ => ItemKind::App,
                    };
                    let c_target = cobj
                        .get("target")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let c_args = cobj
                        .get("args")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let mut c_icon_path = cobj
                        .get("icon_path")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    if c_kind == ItemKind::App
                        && !c_target.trim().is_empty()
                        && resolve_icon_file(&c_icon_path).is_none()
                    {
                        if let Some(ext) =
                            icon_extract::extract_icon_to_png(&c_target, &c_args, &cache_dir, 128)
                        {
                            c_icon_path = ext.to_string_lossy().into_owned();
                        }
                    }
                    let c_scale = cobj
                        .get("icon_scale")
                        .and_then(|v| v.as_f64())
                        .unwrap_or(1.0)
                        .clamp(0.5, 2.0);
                    let c_px = ((f64::from(folder_icon_px)) * c_scale)
                        .round()
                        .clamp(24.0, 256.0) as u32;
                    let (c_bmp, c_trim) = if !c_icon_path.is_empty() {
                        resolve_or_load_bitmap(&reused, &mut wic, d2d_ctx, &c_icon_path, c_px, log)
                    } else {
                        (None, 1.0)
                    };
                    children.push(GroupChildEntry {
                        id: cobj
                            .get("id")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string(),
                        kind: c_kind,
                        name: cobj
                            .get("name")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string(),
                        target: c_target,
                        args: c_args,
                        action_type: cobj
                            .get("action_type")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string(),
                        run_as_admin: cobj
                            .get("run_as_admin")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false),
                        icon_scale: c_scale,
                        trim_scale: c_trim,
                        icon_path: c_icon_path,
                        cached_px: c_px,
                        bitmap: c_bmp,
                    });
                }
            }
        }

        out.push(DockItemEntry {
            id,
            layout: LayoutItem { kind, aspect },
            name,
            target,
            args,
            action_type,
            run_as_admin,
            icon_scale,
            normalize_icon,
            trim_scale,
            icon_path,
            cached_px: target_px,
            bitmap,
            children,
            is_dynamic: false,
            hwnd_raw: 0,
            aumid: String::new(),
            dyn_key: String::new(),
        });
    }
    out
}

fn resolve_or_load_bitmap(
    reused: &HashMap<(String, u32), (ID2D1Bitmap1, f32)>,
    wic: &mut Option<IWICImagingFactory>,
    d2d_ctx: &ID2D1DeviceContext,
    icon_path: &str,
    target_px: u32,
    log: &mut dyn FnMut(&str),
) -> (Option<ID2D1Bitmap1>, f32) {
    if let Some((existing, trim)) = reused.get(&(icon_path.to_string(), target_px)).cloned() {
        return (Some(existing), trim);
    }
    if wic.is_none() {
        *wic = unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
            .map_err(|e| log(&format!("[WIC] Error creando WICImagingFactory: {e}")))
            .ok();
    }
    match wic.as_ref() {
        Some(factory) => load_png_bitmap(factory, d2d_ctx, icon_path, target_px, log),
        None => (None, 1.0),
    }
}

pub fn reload_bitmaps(
    items: &mut [DockItemEntry],
    d2d_ctx: &ID2D1DeviceContext,
    base_size: f64,
    max_zoom: f64,
    log: &mut dyn FnMut(&str),
) {
    let wic: Option<IWICImagingFactory> =
        unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
            .map_err(|e| log(&format!("[WIC] Error creando WICImagingFactory: {e}")))
            .ok();
    for item in items {
        item.bitmap = None;
        if item.layout.kind != ItemKind::Clock
            && item.layout.kind != ItemKind::Separator
            && !item.icon_path.is_empty()
        {
            if let Some(factory) = wic.as_ref() {
                let target_px = (base_size * max_zoom * item.icon_scale)
                    .round()
                    .clamp(16.0, 512.0) as u32;
                item.cached_px = target_px;
                let (bmp, trim) =
                    load_png_bitmap(factory, d2d_ctx, &item.icon_path, target_px, log);
                item.bitmap = bmp;
                item.trim_scale = trim;
            }
        }
        for ch in &mut item.children {
            ch.bitmap = None;
            if !ch.icon_path.is_empty() {
                if let Some(factory) = wic.as_ref() {
                    let (bmp, trim) =
                        load_png_bitmap(factory, d2d_ctx, &ch.icon_path, ch.cached_px.max(32), log);
                    ch.bitmap = bmp;
                    ch.trim_scale = trim;
                }
            }
        }
    }
}

pub fn resolve_icon_file(raw: &str) -> Option<PathBuf> {
    let clean = raw.trim().trim_matches('"');
    if clean.is_empty() {
        return None;
    }
    let direct = Path::new(clean);
    if direct.is_file() {
        return Some(direct.to_path_buf());
    }
    let rel = clean
        .trim_start_matches(['/', '\\'])
        .replace(['/', '\\'], std::path::MAIN_SEPARATOR_STR);
    for base in [resource_dir(), app_dir(), data_dir()] {
        let cand = base.join(&rel);
        if cand.is_file() {
            return Some(cand);
        }
    }
    let norm_slash = clean.replace('\\', "/");
    let lower = norm_slash.to_ascii_lowercase();
    if let Some(idx) = lower.rfind("/assets/") {
        let suffix =
            norm_slash[idx + "/assets/".len()..].replace('/', std::path::MAIN_SEPARATOR_STR);
        for base in [resource_dir(), app_dir(), data_dir()] {
            let cand = base.join("assets").join(&suffix);
            if cand.is_file() {
                return Some(cand);
            }
        }
    } else if let Some(rest) = lower.strip_prefix("assets/") {
        let _ = rest;
        let suffix = norm_slash["assets/".len()..].replace('/', std::path::MAIN_SEPARATOR_STR);
        for base in [resource_dir(), app_dir(), data_dir()] {
            let cand = base.join("assets").join(&suffix);
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

pub fn load_png_bitmap(
    wic: &IWICImagingFactory,
    d2d_ctx: &ID2D1DeviceContext,
    path: &str,
    max_px: u32,
    log: &mut dyn FnMut(&str),
) -> (Option<ID2D1Bitmap1>, f32) {
    let Some((bmp, trim)) = load_png_bitmap_inner(wic, d2d_ctx, path, max_px, log) else {
        return (None, 1.0);
    };
    (Some(bmp), trim)
}

fn load_png_bitmap_inner(
    wic: &IWICImagingFactory,
    d2d_ctx: &ID2D1DeviceContext,
    path: &str,
    max_px: u32,
    log: &mut dyn FnMut(&str),
) -> Option<(ID2D1Bitmap1, f32)> {
    let resolved = resolve_icon_file(path)?;
    let resolved_str = resolved.to_string_lossy();
    let h_path = HSTRING::from(resolved_str.as_ref());
    let decoder = unsafe {
        wic.CreateDecoderFromFilename(
            PCWSTR(h_path.as_ptr()),
            None,
            GENERIC_READ,
            WICDecodeMetadataCacheOnDemand,
        )
    }
    .map_err(|e| {
        log(&format!(
            "[WIC] No se pudo decodificar '{resolved_str}': {e}"
        ))
    })
    .ok()?;

    let frame_count = unsafe { decoder.GetFrameCount() }.unwrap_or(1).max(1);
    let mut best_frame = None;
    let mut best_area = 0u64;
    let mut src_w = 0u32;
    let mut src_h = 0u32;
    for idx in 0..frame_count {
        if let Ok(fr) = unsafe { decoder.GetFrame(idx) } {
            let (mut fw, mut fh) = (0u32, 0u32);
            if unsafe { fr.GetSize(&mut fw, &mut fh) }.is_ok() && fw > 0 && fh > 0 {
                let area = u64::from(fw) * u64::from(fh);
                if area >= best_area {
                    best_area = area;
                    src_w = fw;
                    src_h = fh;
                    best_frame = Some(fr);
                }
            }
        }
    }
    let frame = best_frame
        .or_else(|| unsafe { decoder.GetFrame(0) }.ok())
        .or_else(|| {
            log(&format!("[WIC] GetFrame '{resolved_str}' vacío"));
            None
        })?;
    if src_w == 0 || src_h == 0 {
        unsafe { frame.GetSize(&mut src_w, &mut src_h) }.ok()?;
    }
    if src_w == 0 || src_h == 0 {
        return None;
    }

    let (dst_w, dst_h) = if src_w >= src_h {
        let h = ((u64::from(src_h) * u64::from(max_px)) / u64::from(src_w)).max(1) as u32;
        (max_px, h)
    } else {
        let w = ((u64::from(src_w) * u64::from(max_px)) / u64::from(src_h)).max(1) as u32;
        (w, max_px)
    };

    let scaler = unsafe { wic.CreateBitmapScaler() }.ok()?;
    unsafe { scaler.Initialize(&frame, dst_w, dst_h, WICBitmapInterpolationModeFant) }
        .map_err(|e| log(&format!("[WIC] Scaler '{path}': {e}")))
        .ok()?;

    let converter = unsafe { wic.CreateFormatConverter() }.ok()?;
    unsafe {
        converter.Initialize(
            &scaler,
            &GUID_WICPixelFormat32bppPBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )
    }
    .map_err(|e| log(&format!("[WIC] FormatConverter '{path}': {e}")))
    .ok()?;

    let stride = dst_w.saturating_mul(4);
    let mut buf = vec![0u8; (stride as usize).saturating_mul(dst_h as usize)];
    if unsafe { converter.CopyPixels(std::ptr::null(), stride, &mut buf) }.is_ok() {
        let trim = compute_alpha_trim_ratio(&buf, dst_w, dst_h);
        if let Ok(bmp) = load_bitmap_from_bgra_ctx(d2d_ctx, dst_w, dst_h, &buf) {
            return Some((bmp, trim));
        }
    }

    let bmp = unsafe { d2d_ctx.CreateBitmapFromWicBitmap(&converter, None) }
        .map_err(|e| log(&format!("[D2D] CreateBitmapFromWicBitmap '{path}': {e}")))
        .ok()?;

    Some((bmp, 1.0))
}

#[allow(clippy::too_many_arguments)]
pub fn draw_battery_icon(
    ctx: &ID2D1DeviceContext,
    brush: &ID2D1SolidColorBrush,
    stroke: &ID2D1StrokeStyle,
    fmt: Option<&IDWriteTextFormat>,
    rect: D2D_RECT_F,
    info: BatteryInfo,
    style: &str,
) {
    let s = (rect.right - rect.left).min(rect.bottom - rect.top);
    if s < 8.0 {
        return;
    }
    let pct = if info.has_battery { info.percent } else { 100 };
    let acc = if pct <= 15 && !info.charging {
        (239u8, 68u8, 68u8)
    } else if pct <= 30 && !info.charging {
        (245, 158, 11)
    } else if info.charging {
        (56, 189, 248)
    } else {
        (34, 197, 94)
    };

    let pad = (s * 0.032).max(2.0);
    let rad = s * 0.24;
    let card = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: rect.left + pad,
            top: rect.top + pad,
            right: rect.right - pad,
            bottom: rect.bottom - pad,
        },
        radiusX: rad,
        radiusY: rad,
    };
    set_rgba(brush, 18, 25, 42, 232);
    unsafe {
        ctx.FillRoundedRectangle(&card, brush);
    }
    set_rgba(brush, 255, 255, 255, 78);
    unsafe {
        ctx.DrawRoundedRectangle(&card, brush, (s * 0.018).max(1.2), None);
    }

    let cx = (rect.left + rect.right) * 0.5;
    let cy = (rect.top + rect.bottom) * 0.5;
    let glass = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: card.rect.left + 2.0,
            top: card.rect.top + 1.5,
            right: card.rect.right - 2.0,
            bottom: cy,
        },
        radiusX: (rad - 3.0).max(3.0),
        radiusY: (rad - 3.0).max(3.0),
    };
    set_rgba(brush, 255, 255, 255, 14);
    unsafe {
        ctx.FillRoundedRectangle(&glass, brush);
    }

    let st = style.trim().to_ascii_lowercase();
    let label = if info.has_battery {
        format!("{pct}%")
    } else {
        "AC".to_string()
    };

    match st.as_str() {
        "bar" => {
            let bx1 = rect.left + s * 0.14;
            let bx2 = rect.left + s * 0.80;
            let by1 = rect.top + s * 0.28;
            let by2 = rect.top + s * 0.62;
            let br = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: bx1,
                    top: by1,
                    right: bx2,
                    bottom: by2,
                },
                radiusX: (s * 0.05).max(3.0),
                radiusY: (s * 0.05).max(3.0),
            };
            set_rgba(brush, 255, 255, 255, 28);
            unsafe {
                ctx.FillRoundedRectangle(&br, brush);
            }
            set_rgba(brush, 226, 232, 240, 215);
            unsafe {
                ctx.DrawRoundedRectangle(&br, brush, (s * 0.022).max(1.5), None);
            }
            let fw = ((bx2 - bx1 - 6.0) * (f32::from(pct) / 100.0)).max(3.0);
            let fill_r = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: bx1 + 3.0,
                    top: by1 + 3.0,
                    right: bx1 + 3.0 + fw,
                    bottom: by2 - 3.0,
                },
                radiusX: 2.0,
                radiusY: 2.0,
            };
            set_rgba(brush, acc.0, acc.1, acc.2, 245);
            unsafe {
                ctx.FillRoundedRectangle(&fill_r, brush);
            }
            if let Some(tf) = fmt {
                set_rgba(brush, 248, 250, 252, 255);
                let txt_r = D2D_RECT_F {
                    left: rect.left,
                    top: rect.top + s * 0.64,
                    right: rect.right,
                    bottom: rect.bottom - pad,
                };
                let utf16: Vec<u16> = label.encode_utf16().collect();
                unsafe {
                    ctx.DrawText(
                        &utf16,
                        tf,
                        &txt_r,
                        brush,
                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }
        }
        "pill" => {
            let pr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: rect.left + s * 0.11,
                    top: rect.top + s * 0.24,
                    right: rect.left + s * 0.89,
                    bottom: rect.top + s * 0.76,
                },
                radiusX: s * 0.26,
                radiusY: s * 0.26,
            };
            set_rgba(brush, acc.0, acc.1, acc.2, 60);
            unsafe {
                ctx.FillRoundedRectangle(&pr, brush);
            }
            set_rgba(brush, acc.0, acc.1, acc.2, 235);
            unsafe {
                ctx.DrawRoundedRectangle(&pr, brush, (s * 0.028).max(2.0), None);
            }
            if let Some(tf) = fmt {
                set_rgba(brush, 248, 250, 252, 255);
                let utf16: Vec<u16> = label.encode_utf16().collect();
                unsafe {
                    ctx.DrawText(
                        &utf16,
                        tf,
                        &rect,
                        brush,
                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }
        }
        "minimal" => {
            if let Some(tf) = fmt {
                set_rgba(brush, acc.0, acc.1, acc.2, 255);
                let txt_r = D2D_RECT_F {
                    left: rect.left,
                    top: rect.top + s * 0.14,
                    right: rect.right,
                    bottom: rect.top + s * 0.66,
                };
                let utf16: Vec<u16> = label.encode_utf16().collect();
                unsafe {
                    ctx.DrawText(
                        &utf16,
                        tf,
                        &txt_r,
                        brush,
                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }
            let bar_w = s * 0.66;
            let bx1 = cx - bar_w * 0.5;
            let track = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: bx1,
                    top: rect.top + s * 0.72,
                    right: bx1 + bar_w,
                    bottom: rect.top + s * 0.80,
                },
                radiusX: 2.5,
                radiusY: 2.5,
            };
            set_rgba(brush, 255, 255, 255, 48);
            unsafe {
                ctx.FillRoundedRectangle(&track, brush);
            }
            let fill_b = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: bx1,
                    top: track.rect.top,
                    right: bx1 + (bar_w * (f32::from(pct) / 100.0)).max(3.0),
                    bottom: track.rect.bottom,
                },
                radiusX: 2.5,
                radiusY: 2.5,
            };
            set_rgba(brush, acc.0, acc.1, acc.2, 248);
            unsafe {
                ctx.FillRoundedRectangle(&fill_b, brush);
            }
        }
        _ => {
            // "ring" (por defecto)
            let r_in = s * 0.35;
            let th = (s * 0.085).max(3.0);
            let bg_el = D2D1_ELLIPSE {
                point: Vector2 { x: cx, y: cy },
                radiusX: r_in,
                radiusY: r_in,
            };
            set_rgba(brush, 255, 255, 255, 42);
            unsafe {
                ctx.DrawEllipse(&bg_el, brush, th, None);
            }
            if pct > 0 {
                let segs = 28usize;
                let span_deg = 360.0 * (f64::from(pct) / 100.0);
                let active_segs = ((segs as f64) * (f64::from(pct) / 100.0)).ceil() as usize;
                set_rgba(brush, acc.0, acc.1, acc.2, 252);
                let mut prev = Vector2 {
                    x: cx,
                    y: cy - r_in,
                };
                for i in 1..=active_segs.max(1) {
                    let frac = (i as f64) / (active_segs.max(1) as f64);
                    let ang = (-90.0 + span_deg * frac).to_radians();
                    let cur = Vector2 {
                        x: cx + r_in * (ang.cos() as f32),
                        y: cy + r_in * (ang.sin() as f32),
                    };
                    unsafe {
                        ctx.DrawLine(prev, cur, brush, th, stroke);
                    }
                    prev = cur;
                }
            }
            if let Some(tf) = fmt {
                set_rgba(brush, 248, 250, 252, 255);
                let utf16: Vec<u16> = label.encode_utf16().collect();
                unsafe {
                    ctx.DrawText(
                        &utf16,
                        tf,
                        &rect,
                        brush,
                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }
        }
    }

    if info.charging {
        let bx = rect.left + s * 0.82;
        let by = rect.top + s * 0.19;
        let sc = s / 74.0;
        set_rgba(brush, 250, 204, 21, 255);
        unsafe {
            ctx.DrawLine(
                Vector2 {
                    x: bx + 1.5 * sc,
                    y: by - 4.5 * sc,
                },
                Vector2 {
                    x: bx - 3.0 * sc,
                    y: by + 0.5 * sc,
                },
                brush,
                (1.8 * sc).max(1.4),
                stroke,
            );
            ctx.DrawLine(
                Vector2 {
                    x: bx - 3.0 * sc,
                    y: by + 0.5 * sc,
                },
                Vector2 {
                    x: bx + 2.5 * sc,
                    y: by + 0.5 * sc,
                },
                brush,
                (1.8 * sc).max(1.4),
                stroke,
            );
            ctx.DrawLine(
                Vector2 {
                    x: bx + 2.5 * sc,
                    y: by + 0.5 * sc,
                },
                Vector2 {
                    x: bx - 1.5 * sc,
                    y: by + 5.0 * sc,
                },
                brush,
                (1.8 * sc).max(1.4),
                stroke,
            );
        }
    }
}

pub fn draw_action_vector_icon(
    ctx: &ID2D1DeviceContext,
    brush: &ID2D1SolidColorBrush,
    stroke: &ID2D1StrokeStyle,
    rect: D2D_RECT_F,
    action_type: &str,
) {
    let s = (rect.right - rect.left).min(rect.bottom - rect.top);
    if s < 8.0 {
        return;
    }
    let at = action_type.trim().to_ascii_lowercase();
    let (bg_rgb, acc_rgb) = match at.as_str() {
        "shutdown_pc" => ((48u8, 16u8, 22u8), (248u8, 113u8, 113u8)),
        "restart_pc" => ((46, 30, 14), (251, 191, 36)),
        "logoff_pc" => ((32, 26, 56), (167, 139, 250)),
        "lock_pc" => ((22, 34, 58), (96, 165, 250)),
        "show_desktop" => ((16, 38, 48), (56, 189, 248)),
        "snipping_tool" => ((36, 24, 52), (192, 132, 252)),
        "taskmgr" => ((14, 40, 32), (52, 211, 153)),
        "recycle_bin" => ((30, 36, 48), (148, 163, 184)),
        _ => ((24, 34, 54), (96, 165, 250)),
    };

    let pad = (s * 0.04).max(2.0);
    let rad = s * 0.24;
    let card = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: rect.left + pad,
            top: rect.top + pad,
            right: rect.right - pad,
            bottom: rect.bottom - pad,
        },
        radiusX: rad,
        radiusY: rad,
    };
    set_rgba(brush, bg_rgb.0, bg_rgb.1, bg_rgb.2, 236);
    unsafe {
        ctx.FillRoundedRectangle(&card, brush);
    }
    set_rgba(brush, acc_rgb.0, acc_rgb.1, acc_rgb.2, 175);
    unsafe {
        ctx.DrawRoundedRectangle(&card, brush, (s * 0.022).max(1.2), None);
    }

    let cx = (rect.left + rect.right) * 0.5;
    let cy = (rect.top + rect.bottom) * 0.5;
    let lw = (s * 0.072).max(2.0);
    set_rgba(brush, acc_rgb.0, acc_rgb.1, acc_rgb.2, 255);

    match at.as_str() {
        "shutdown_pc" => {
            let r = s * 0.23;
            let mut prev = Vector2 {
                x: cx + r * (-55.0f64.to_radians().cos() as f32),
                y: cy + r * (-55.0f64.to_radians().sin() as f32),
            };
            for k in 1..=16 {
                let a = (-55.0 + 290.0 * (k as f64) / 16.0).to_radians();
                let cur = Vector2 {
                    x: cx + r * (a.cos() as f32),
                    y: cy + r * (a.sin() as f32),
                };
                unsafe {
                    ctx.DrawLine(prev, cur, brush, lw, stroke);
                }
                prev = cur;
            }
            unsafe {
                ctx.DrawLine(
                    Vector2 {
                        x: cx,
                        y: cy - s * 0.29,
                    },
                    Vector2 {
                        x: cx,
                        y: cy - s * 0.04,
                    },
                    brush,
                    lw,
                    stroke,
                );
            }
        }
        "restart_pc" => {
            let r = s * 0.23;
            let mut prev = Vector2 {
                x: cx + r * (-25.0f64.to_radians().cos() as f32),
                y: cy + r * (-25.0f64.to_radians().sin() as f32),
            };
            for k in 1..=16 {
                let a = (-25.0 + 275.0 * (k as f64) / 16.0).to_radians();
                let cur = Vector2 {
                    x: cx + r * (a.cos() as f32),
                    y: cy + r * (a.sin() as f32),
                };
                unsafe {
                    ctx.DrawLine(prev, cur, brush, lw, stroke);
                }
                prev = cur;
            }
            let tip_a = (-25.0f64).to_radians();
            let tip = Vector2 {
                x: cx + r * (tip_a.cos() as f32),
                y: cy + r * (tip_a.sin() as f32),
            };
            unsafe {
                ctx.DrawLine(
                    tip,
                    Vector2 {
                        x: tip.x - s * 0.11,
                        y: tip.y - s * 0.03,
                    },
                    brush,
                    lw,
                    stroke,
                );
                ctx.DrawLine(
                    tip,
                    Vector2 {
                        x: tip.x + s * 0.02,
                        y: tip.y - s * 0.12,
                    },
                    brush,
                    lw,
                    stroke,
                );
            }
        }
        "lock_pc" => {
            let body = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: cx - s * 0.20,
                    top: cy - s * 0.04,
                    right: cx + s * 0.20,
                    bottom: cy + s * 0.25,
                },
                radiusX: s * 0.06,
                radiusY: s * 0.06,
            };
            unsafe {
                ctx.FillRoundedRectangle(&body, brush);
            }
            let sr = s * 0.12;
            let mut prev = Vector2 {
                x: cx - sr,
                y: cy - s * 0.04,
            };
            for k in 1..=10 {
                let a = (180.0 + 180.0 * (k as f64) / 10.0).to_radians();
                let cur = Vector2 {
                    x: cx + sr * (a.cos() as f32),
                    y: (cy - s * 0.06) + sr * (a.sin() as f32),
                };
                unsafe {
                    ctx.DrawLine(prev, cur, brush, lw * 0.85, stroke);
                }
                prev = cur;
            }
        }
        "logoff_pc" => {
            let door = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: cx - s * 0.21,
                    top: cy - s * 0.21,
                    right: cx + s * 0.04,
                    bottom: cy + s * 0.21,
                },
                radiusX: s * 0.04,
                radiusY: s * 0.04,
            };
            unsafe {
                ctx.DrawRoundedRectangle(&door, brush, lw * 0.8, None);
                ctx.DrawLine(
                    Vector2 {
                        x: cx - s * 0.04,
                        y: cy,
                    },
                    Vector2 {
                        x: cx + s * 0.24,
                        y: cy,
                    },
                    brush,
                    lw,
                    stroke,
                );
                ctx.DrawLine(
                    Vector2 {
                        x: cx + s * 0.14,
                        y: cy - s * 0.09,
                    },
                    Vector2 {
                        x: cx + s * 0.24,
                        y: cy,
                    },
                    brush,
                    lw,
                    stroke,
                );
                ctx.DrawLine(
                    Vector2 {
                        x: cx + s * 0.14,
                        y: cy + s * 0.09,
                    },
                    Vector2 {
                        x: cx + s * 0.24,
                        y: cy,
                    },
                    brush,
                    lw,
                    stroke,
                );
            }
        }
        _ => {
            let el = D2D1_ELLIPSE {
                point: Vector2 { x: cx, y: cy },
                radiusX: s * 0.19,
                radiusY: s * 0.19,
            };
            unsafe {
                ctx.DrawEllipse(&el, brush, lw, None);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn draw_group_fallback_icon(
    ctx: &ID2D1DeviceContext,
    brush: &ID2D1SolidColorBrush,
    stroke: &ID2D1StrokeStyle,
    rect: D2D_RECT_F,
    children: &[GroupChildEntry],
    cfg: &Config,
) {
    let s = (rect.right - rect.left).min(rect.bottom - rect.top);
    if s < 8.0 {
        return;
    }
    let style_raw = cfg
        .get_str("appearance", "folder_group_style", "classic")
        .trim()
        .to_ascii_lowercase();
    let hex = cfg.get_str("appearance", "folder_group_color", "#202736");
    let (r, g, b) = parse_hex_rgb(hex);
    let default_op = match style_raw.as_str() {
        "outline" => 0.04,
        "glass" => 0.25,
        "acrylic" => 0.65,
        _ => 0.91,
    };
    let opacity = cfg
        .get_f64("appearance", "folder_group_opacity", default_op)
        .clamp(0.02, 1.0);
    let outline_on = cfg.get_bool("appearance", "folder_group_outline_enabled", true);
    let outline_hex = cfg.get_str("appearance", "folder_group_outline_color", "#ffffff");
    let (or, og, ob) = parse_hex_rgb(outline_hex);
    let outline_w = cfg
        .get_f64("appearance", "folder_group_outline_width", 1.5)
        .clamp(0.5, 4.0) as f32;

    let pad = (s * 0.04).max(2.0);
    let rad = if style_raw == "circle" {
        (s - pad * 2.0) * 0.5
    } else {
        s * 0.24
    };
    let card = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: rect.left + pad,
            top: rect.top + pad,
            right: rect.right - pad,
            bottom: rect.bottom - pad,
        },
        radiusX: rad,
        radiusY: rad,
    };
    set_rgba(brush, r, g, b, (opacity * 255.0).round() as u8);
    unsafe {
        ctx.FillRoundedRectangle(&card, brush);
    }
    if matches!(style_raw.as_str(), "glass" | "acrylic") {
        let sheen = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: card.rect.left + 1.5,
                top: card.rect.top + 1.5,
                right: card.rect.right - 1.5,
                bottom: card.rect.top + (card.rect.bottom - card.rect.top) * 0.48,
            },
            radiusX: (rad - 1.5).max(2.0),
            radiusY: (rad - 1.5).max(2.0),
        };
        let sheen_a = if style_raw == "glass" { 48 } else { 28 };
        set_rgba(brush, 255, 255, 255, sheen_a);
        unsafe {
            ctx.FillRoundedRectangle(&sheen, brush);
        }
    }
    if outline_on || style_raw == "outline" {
        let oa = if style_raw == "outline" { 215 } else { 145 };
        set_rgba(brush, or, og, ob, oa);
        unsafe {
            ctx.DrawRoundedRectangle(&card, brush, outline_w, None);
        }
    }

    let inner_pad = s * 0.16;
    let gap = s * 0.07;
    let cell = (s - inner_pad * 2.0 - gap) * 0.5;
    if cell <= 4.0 {
        return;
    }
    for (idx, ch) in children.iter().take(4).enumerate() {
        let row = (idx / 2) as f32;
        let col = (idx % 2) as f32;
        let x1 = rect.left + inner_pad + col * (cell + gap);
        let y1 = rect.top + inner_pad + row * (cell + gap);
        let sub_r = D2D_RECT_F {
            left: x1,
            top: y1,
            right: x1 + cell,
            bottom: y1 + cell,
        };
        if let Some(bmp) = ch.bitmap.as_ref() {
            unsafe {
                ctx.DrawBitmap(
                    bmp,
                    Some(&sub_r),
                    1.0,
                    D2D1_INTERPOLATION_MODE_MULTI_SAMPLE_LINEAR,
                    None,
                    None,
                );
            }
        } else if ch.kind == ItemKind::Action {
            draw_action_vector_icon(ctx, brush, stroke, sub_r, &ch.action_type);
        } else {
            let dot_rr = D2D1_ROUNDED_RECT {
                rect: sub_r,
                radiusX: cell * 0.24,
                radiusY: cell * 0.24,
            };
            set_rgba(brush, 148, 163, 184, 150);
            unsafe {
                ctx.FillRoundedRectangle(&dot_rr, brush);
            }
        }
    }
    let _ = PI;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_icon_file_finds_assets_and_moved_roots() {
        let logo_rel = "assets/logo.png";
        let resolved = resolve_icon_file(logo_rel);
        assert!(
            resolved.as_ref().is_some_and(|p| p.is_file()),
            "Debe resolver assets/logo.png desde resource_dir()"
        );

        let moved_abs = r"C:\Portable\OldDock\assets\logo.png";
        let resolved_moved = resolve_icon_file(moved_abs);
        assert!(
            resolved_moved.as_ref().is_some_and(|p| p.is_file()),
            "Debe reubicar rutas movidas que contengan /assets/"
        );
    }
}
