use crate::effects::set_rgba;
use crate::gfx::parse_hex_rgb;
use std::ffi::c_void;
use windows::core::{s, w, Interface};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D1_GRADIENT_STOP, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap1, ID2D1DeviceContext, ID2D1RenderTarget, ID2D1SolidColorBrush, ID2D1StrokeStyle,
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_BRUSH_PROPERTIES, D2D1_ELLIPSE, D2D1_EXTEND_MODE_CLAMP,
    D2D1_GAMMA_2_2, D2D1_INTERPOLATION_MODE_MULTI_SAMPLE_LINEAR,
    D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::Gdi::{CreateRoundRectRgn, SetWindowRgn};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows_numerics::{Matrix3x2, Vector2};

/// Factor de escala DPI del sistema (`1.0` a 96 DPI, `2.0` a 192 DPI / 200%).
pub fn system_dpi_scale() -> f32 {
    let dpi = unsafe { GetDpiForSystem() };
    let scale = (dpi as f32) / 96.0;
    if scale.is_finite() && scale >= 1.0 {
        scale.clamp(1.0, 3.0)
    } else {
        1.0
    }
}

#[repr(C)]
struct AccentPolicy {
    state: i32,
    flags: i32,
    color: u32,
    animation: i32,
}

#[repr(C)]
struct WindowCompositionAttribData {
    attribute: i32,
    data: *mut c_void,
    size: usize,
}

type SetWindowCompositionAttributeFn =
    unsafe extern "system" fn(HWND, *mut WindowCompositionAttribData) -> i32;

/// Aplica o desactiva el desenfoque nativo de Windows (`SetWindowCompositionAttribute`,
/// `ACCENT_ENABLE_BLURBEHIND = 3`), recortando opcionalmente la región redondeada para evitar
/// halos rectangulares fuera de las esquinas.
pub fn set_native_blur(hwnd: HWND, enabled: bool, clip_round_rect: Option<(i32, i32, i32)>) {
    let bx = clip_round_rect.map(|(w, h, r)| (0, 0, w, h, r));
    set_native_blur_box(hwnd, enabled, bx);
}

pub fn set_native_blur_box(hwnd: HWND, enabled: bool, clip_box: Option<(i32, i32, i32, i32, i32)>) {
    if hwnd.0.is_null() {
        return;
    }
    unsafe {
        if let Ok(hmod) = GetModuleHandleW(w!("user32.dll")) {
            if let Some(proc_addr) = GetProcAddress(hmod, s!("SetWindowCompositionAttribute")) {
                let func: SetWindowCompositionAttributeFn = std::mem::transmute(proc_addr);
                let mut policy = AccentPolicy {
                    state: if enabled { 3 } else { 0 },
                    flags: 0,
                    color: 0,
                    animation: 0,
                };
                let mut data = WindowCompositionAttribData {
                    attribute: 19,
                    data: (&mut policy as *mut AccentPolicy).cast::<c_void>(),
                    size: std::mem::size_of::<AccentPolicy>(),
                };
                let _ = func(hwnd, &mut data);
            }
        }
        if enabled {
            if let Some((x1, y1, x2, y2, rad)) = clip_box {
                let r = (rad.max(0)) * 2;
                let hrgn = CreateRoundRectRgn(x1, y1, x2.max(x1 + 1) + 1, y2.max(y1 + 1) + 1, r, r);
                if !hrgn.0.is_null() {
                    let _ = SetWindowRgn(hwnd, Some(hrgn), true);
                }
            }
        } else if clip_box.is_some() {
            let _ = SetWindowRgn(hwnd, None, true);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SurfaceSpec {
    pub top: (u8, u8, u8),
    pub bottom: Option<(u8, u8, u8)>,
    pub radius: f32,
    pub accent_bar: Option<(u8, u8, u8)>,
    pub is_liquid_glass: bool,
    pub wants_blur: bool,
}

pub fn normalize_surface_style(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "moderno" | "cristal" => "cristal",
        "minimal" => "minimal",
        "oled" => "oled",
        "neon" => "neon",
        "acrilico" | "acrílico" | "acrylic" => "acrilico",
        "editorial" | "clasico" | "clásico" => "editorial",
        "grafito" => "grafito",
        "aurora" => "aurora",
        "liquid_glass" => "liquid_glass",
        _ => "cristal",
    }
}

/// Paleta exacta de los 9 estilos de `widget_appearance.py::SURFACE_STYLES`.
pub fn surface_style_spec(raw: &str, panel: bool) -> SurfaceSpec {
    let norm = normalize_surface_style(raw);
    let (w_top, w_bot, p_top, p_bot, radius, accent_bar, is_lg, wants_blur) = match norm {
        "minimal" => (
            (43, 48, 56),
            None,
            (23, 27, 33),
            None,
            10.0,
            None,
            false,
            false,
        ),
        "oled" => ((0, 0, 0), None, (7, 7, 9), None, 16.0, None, false, false),
        "neon" => (
            (44, 15, 65),
            Some((12, 28, 48)),
            (22, 8, 37),
            Some((7, 17, 31)),
            18.0,
            Some((167, 139, 250)),
            false,
            false,
        ),
        "acrilico" => (
            (29, 66, 94),
            Some((15, 38, 63)),
            (13, 34, 55),
            Some((8, 22, 40)),
            18.0,
            None,
            false,
            true,
        ),
        "editorial" => (
            (61, 46, 32),
            Some((40, 30, 23)),
            (30, 24, 19),
            None,
            10.0,
            Some((212, 175, 95)),
            false,
            false,
        ),
        "grafito" => (
            (73, 71, 72),
            Some((46, 45, 48)),
            (34, 33, 37),
            Some((24, 24, 28)),
            14.0,
            None,
            false,
            false,
        ),
        "aurora" => (
            (52, 35, 80),
            Some((15, 65, 74)),
            (24, 19, 43),
            Some((8, 35, 43)),
            20.0,
            Some((45, 212, 191)),
            false,
            false,
        ),
        "liquid_glass" => (
            (75, 91, 112),
            Some((31, 45, 65)),
            (34, 49, 69),
            Some((13, 22, 36)),
            24.0,
            None,
            true,
            true,
        ),
        _ => (
            (30, 39, 54),
            Some((17, 24, 37)),
            (14, 20, 31),
            Some((9, 14, 23)),
            18.0,
            None,
            false,
            false,
        ),
    };
    SurfaceSpec {
        top: if panel { p_top } else { w_top },
        bottom: if panel { p_bot } else { w_bot },
        radius,
        accent_bar: if panel { None } else { accent_bar },
        is_liquid_glass: is_lg,
        wants_blur,
    }
}

#[allow(clippy::too_many_arguments)]
pub fn paint_surface_d2d(
    ctx: &ID2D1DeviceContext,
    brush: &ID2D1SolidColorBrush,
    stroke: &ID2D1StrokeStyle,
    rect: D2D_RECT_F,
    style_name: &str,
    opacity: f32,
    custom_bg_hex: &str,
    bg_image: Option<&ID2D1Bitmap1>,
    bg_image_dim: f32,
    panel: bool,
    dpi: f32,
) -> f32 {
    let spec = surface_style_spec(style_name, panel);
    let w = (rect.right - rect.left).max(1.0);
    let h = (rect.bottom - rect.top).max(1.0);
    let radius = (spec.radius * dpi).min(w * 0.45).min(h * 0.45);
    let eff_op = opacity.clamp(0.12, 1.0);
    let alpha_u8 = (eff_op * 255.0).round() as u8;

    let (top_rgb, bot_rgb) = if !custom_bg_hex.trim().is_empty() {
        let c = parse_hex_rgb(custom_bg_hex);
        if spec.is_liquid_glass {
            let t = (
                (f32::from(c.0) * 0.88 + 255.0 * 0.12).round().min(255.0) as u8,
                (f32::from(c.1) * 0.88 + 255.0 * 0.12).round().min(255.0) as u8,
                (f32::from(c.2) * 0.88 + 255.0 * 0.12).round().min(255.0) as u8,
            );
            let b = (
                (f32::from(c.0) * 0.72).round() as u8,
                (f32::from(c.1) * 0.72).round() as u8,
                (f32::from(c.2) * 0.72).round() as u8,
            );
            (t, Some(b))
        } else {
            (c, None)
        }
    } else {
        (spec.top, spec.bottom)
    };

    let card = D2D1_ROUNDED_RECT {
        rect,
        radiusX: radius,
        radiusY: radius,
    };

    let mut filled_grad = false;
    if let Some(b_rgb) = bot_rgb {
        let stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: D2D1_COLOR_F {
                    r: f32::from(top_rgb.0) / 255.0,
                    g: f32::from(top_rgb.1) / 255.0,
                    b: f32::from(top_rgb.2) / 255.0,
                    a: eff_op,
                },
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: D2D1_COLOR_F {
                    r: f32::from(b_rgb.0) / 255.0,
                    g: f32::from(b_rgb.1) / 255.0,
                    b: f32::from(b_rgb.2) / 255.0,
                    a: eff_op,
                },
            },
        ];
        if let Ok(rt) = ctx.cast::<ID2D1RenderTarget>() {
            if let Ok(col) = unsafe {
                rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
            } {
                let gp = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                    startPoint: Vector2 {
                        x: rect.left,
                        y: rect.top,
                    },
                    endPoint: Vector2 {
                        x: rect.left,
                        y: rect.bottom,
                    },
                };
                let bp = D2D1_BRUSH_PROPERTIES {
                    opacity: 1.0,
                    transform: Matrix3x2::identity(),
                };
                if let Ok(grad) = unsafe { rt.CreateLinearGradientBrush(&gp, Some(&bp), &col) } {
                    unsafe {
                        ctx.FillRoundedRectangle(&card, &grad);
                    }
                    filled_grad = true;
                }
            }
        }
    }
    if !filled_grad {
        set_rgba(brush, top_rgb.0, top_rgb.1, top_rgb.2, alpha_u8);
        unsafe {
            ctx.FillRoundedRectangle(&card, brush);
        }
    }

    // Imagen de fondo personalizada con recorte y velo oscuro
    if let Some(bmp) = bg_image {
        unsafe {
            ctx.PushAxisAlignedClip(&rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            let bsz = bmp.GetSize();
            let bw = bsz.width.max(1.0);
            let bh = bsz.height.max(1.0);
            let scale = (w / bw).max(h / bh);
            let dw = bw * scale;
            let dh = bh * scale;
            let dest = D2D_RECT_F {
                left: rect.left + (w - dw) * 0.5,
                top: rect.top + (h - dh) * 0.5,
                right: rect.left + (w + dw) * 0.5,
                bottom: rect.top + (h + dh) * 0.5,
            };
            ctx.DrawBitmap(
                bmp,
                Some(&dest),
                eff_op,
                D2D1_INTERPOLATION_MODE_MULTI_SAMPLE_LINEAR,
                None,
                None,
            );
            if bg_image_dim > 0.01 {
                set_rgba(
                    brush,
                    0,
                    0,
                    0,
                    (bg_image_dim.clamp(0.0, 0.9) * eff_op * 255.0).round() as u8,
                );
                ctx.FillRoundedRectangle(&card, brush);
            }
            ctx.PopAxisAlignedClip();
        }
    }

    // Reflejos especulares de Liquid Glass
    if spec.is_liquid_glass {
        unsafe {
            ctx.PushAxisAlignedClip(&rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            set_rgba(brush, 222, 237, 255, (eff_op * 34.0).round() as u8);
            ctx.FillEllipse(
                &D2D1_ELLIPSE {
                    point: Vector2 {
                        x: rect.left + w * 0.25,
                        y: rect.top - h * 0.1,
                    },
                    radiusX: w * 0.65,
                    radiusY: h * 0.55,
                },
                brush,
            );
            set_rgba(brush, 168, 213, 255, (eff_op * 20.0).round() as u8);
            ctx.FillEllipse(
                &D2D1_ELLIPSE {
                    point: Vector2 {
                        x: rect.left + w * 0.85,
                        y: rect.bottom + h * 0.05,
                    },
                    radiusX: w * 0.55,
                    radiusY: h * 0.45,
                },
                brush,
            );
            ctx.PopAxisAlignedClip();
        }
    }

    // Barra vertical de acento para neon / aurora / editorial (no en panel)
    if let Some((ar, ag, ab)) = spec.accent_bar {
        if h > 2.0 * radius + 16.0 * dpi {
            set_rgba(brush, ar, ag, ab, alpha_u8);
            let bar = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: rect.left + 6.0 * dpi,
                    top: rect.top + radius,
                    right: rect.left + 8.5 * dpi,
                    bottom: rect.bottom - radius,
                },
                radiusX: 1.5 * dpi,
                radiusY: 1.5 * dpi,
            };
            unsafe {
                ctx.FillRoundedRectangle(&bar, brush);
            }
        }
    }

    // Borde sutil cristalino (idéntico al acabado suave de Python)
    let border_alpha = if spec.is_liquid_glass {
        56
    } else if spec.wants_blur {
        34
    } else {
        18
    };
    set_rgba(brush, 255, 255, 255, border_alpha);
    unsafe {
        ctx.DrawRoundedRectangle(&card, brush, (0.75 * dpi).max(1.0), Some(stroke));
    }

    radius
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn surface_style_aliases_and_palettes_match_python() {
        assert_eq!(normalize_surface_style("moderno"), "cristal");
        assert_eq!(normalize_surface_style("clasico"), "editorial");
        let lg = surface_style_spec("liquid_glass", false);
        assert!(lg.is_liquid_glass);
        assert!(lg.wants_blur);
        assert_eq!(lg.radius, 24.0);

        let neon = surface_style_spec("neon", false);
        assert_eq!(neon.accent_bar, Some((167, 139, 250)));
        let neon_panel = surface_style_spec("neon", true);
        assert_eq!(neon_panel.accent_bar, None);

        let oled = surface_style_spec("oled", false);
        assert_eq!(oled.top, (0, 0, 0));
        assert_eq!(oled.bottom, None);
    }
}
