use crate::layout::{clock_aspect, ItemKind, LayoutItem};
use alioth_core::config::Config;
use std::collections::HashMap;
use std::path::Path;
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::GENERIC_READ;
use windows::Win32::Graphics::Direct2D::{ID2D1Bitmap1, ID2D1DeviceContext};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom,
    WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};

pub struct DockItemEntry {
    pub id: String,
    pub layout: LayoutItem,
    pub name: String,
    pub target: String,
    pub args: String,
    pub action_type: String,
    pub run_as_admin: bool,
    pub icon_scale: f64,
    pub icon_path: String,
    pub cached_px: u32,
    pub bitmap: Option<ID2D1Bitmap1>,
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
    let mut reused: HashMap<(String, u32), ID2D1Bitmap1> = HashMap::new();
    for entry in prev_items {
        if let Some(bmp) = entry.bitmap {
            if !entry.icon_path.is_empty() && entry.cached_px > 0 {
                reused.insert((entry.icon_path, entry.cached_px), bmp);
            }
        }
    }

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
        let icon_path = obj
            .get("icon_path")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();

        let target_px = (base_size * max_zoom * icon_scale)
            .round()
            .clamp(16.0, 512.0) as u32;

        let bitmap =
            if kind != ItemKind::Clock && kind != ItemKind::Separator && !icon_path.is_empty() {
                if let Some(existing) = reused.get(&(icon_path.clone(), target_px)).cloned() {
                    Some(existing)
                } else {
                    if wic.is_none() {
                        wic = unsafe {
                            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
                        }
                        .map_err(|e| log(&format!("[WIC] Error creando WICImagingFactory: {e}")))
                        .ok();
                    }
                    wic.as_ref().and_then(|factory| {
                        load_png_bitmap(factory, d2d_ctx, &icon_path, target_px, log)
                    })
                }
            } else {
                None
            };

        out.push(DockItemEntry {
            id,
            layout: LayoutItem { kind, aspect },
            name,
            target,
            args,
            action_type,
            run_as_admin,
            icon_scale,
            icon_path,
            cached_px: target_px,
            bitmap,
        });
    }
    out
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
                item.bitmap = load_png_bitmap(factory, d2d_ctx, &item.icon_path, target_px, log);
            }
        }
    }
}

fn load_png_bitmap(
    wic: &IWICImagingFactory,
    d2d_ctx: &ID2D1DeviceContext,
    path: &str,
    max_px: u32,
    log: &mut dyn FnMut(&str),
) -> Option<ID2D1Bitmap1> {
    if !Path::new(path).exists() {
        return None;
    }
    let h_path = HSTRING::from(path);
    let decoder = unsafe {
        wic.CreateDecoderFromFilename(
            PCWSTR(h_path.as_ptr()),
            None,
            GENERIC_READ,
            WICDecodeMetadataCacheOnDemand,
        )
    }
    .map_err(|e| log(&format!("[WIC] No se pudo decodificar '{path}': {e}")))
    .ok()?;

    let frame = unsafe { decoder.GetFrame(0) }
        .map_err(|e| log(&format!("[WIC] GetFrame(0) '{path}': {e}")))
        .ok()?;

    let (mut src_w, mut src_h) = (0u32, 0u32);
    unsafe { frame.GetSize(&mut src_w, &mut src_h) }.ok()?;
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

    let bmp = unsafe { d2d_ctx.CreateBitmapFromWicBitmap(&converter, None) }
        .map_err(|e| log(&format!("[D2D] CreateBitmapFromWicBitmap '{path}': {e}")))
        .ok()?;

    Some(bmp)
}
