use crate::effects::set_rgba;
use crate::gfx::GfxContext;
use crate::layout::RectF;
use std::collections::HashMap;
use std::f32::consts::PI;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{
    ID2D1DeviceContext, ID2D1SolidColorBrush, ID2D1StrokeStyle, D2D1_DRAW_TEXT_OPTIONS_NONE,
    D2D1_ELLIPSE, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteTextFormat, DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows_numerics::Vector2;

pub struct ClockStyleSpec<'a> {
    pub style_name: &'a str,
    pub clock_24h: bool,
    pub show_seconds: bool,
    pub show_date: bool,
    pub color_rgb: (u8, u8, u8),
    pub font_family: &'a str,
    pub font_scale: f32,
    pub font_bold: bool,
    pub font_italic: bool,
}

pub fn normalize_clock_style(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "wide_5_3" | "digital" | "cristal" => "cristal",
        "glass_split" => "glass_split",
        "flip_wide" | "flip" => "flip",
        "neon" => "neon",
        "minimal" => "minimal",
        "pill" => "pill",
        "led" => "led",
        "analog" => "analog",
        "analog_light" => "analog_light",
        "analog_gold" => "analog_gold",
        "analog_minimal" => "analog_minimal",
        "neon_ring" => "neon_ring",
        _ => "cristal",
    }
}

pub fn is_analog_style(raw: &str) -> bool {
    matches!(
        normalize_clock_style(raw),
        "analog" | "analog_light" | "analog_gold" | "analog_minimal" | "neon_ring"
    )
}

#[allow(clippy::too_many_arguments)]
pub fn draw_dock_clock(
    gfx: &GfxContext,
    brush: &ID2D1SolidColorBrush,
    round_stroke: &ID2D1StrokeStyle,
    fmt_cache: &mut HashMap<(u32, bool), IDWriteTextFormat>,
    spec: &ClockStyleSpec<'_>,
    r: RectF,
) {
    draw_clock_in_ctx(&gfx.d2d_ctx, gfx, brush, round_stroke, fmt_cache, spec, r);
}

#[allow(clippy::too_many_arguments)]
pub fn draw_clock_in_ctx(
    ctx: &ID2D1DeviceContext,
    gfx: &GfxContext,
    brush: &ID2D1SolidColorBrush,
    round_stroke: &ID2D1StrokeStyle,
    fmt_cache: &mut HashMap<(u32, bool), IDWriteTextFormat>,
    spec: &ClockStyleSpec<'_>,
    r: RectF,
) {
    let norm = normalize_clock_style(spec.style_name);
    let st = unsafe { GetLocalTime() };

    if is_analog_style(norm) {
        draw_analog_clock(ctx, brush, round_stroke, fmt_cache, gfx, spec, norm, r, &st);
        return;
    }

    let (hr_val, ampm) = if spec.clock_24h {
        (st.wHour, "")
    } else {
        let h12 = match st.wHour % 12 {
            0 => 12,
            v => v,
        };
        (h12, if st.wHour >= 12 { " PM" } else { " AM" })
    };

    let hh_str = if spec.clock_24h {
        format!("{:02}", hr_val)
    } else {
        format!("{hr_val}")
    };
    let mm_str = format!("{:02}", st.wMinute);
    let time_str = if spec.show_seconds {
        format!("{hh_str}:{mm_str}:{:02}{ampm}", st.wSecond)
    } else {
        format!("{hh_str}:{mm_str}{ampm}")
    };

    let dias = ["Dom", "Lun", "Mar", "Mié", "Jue", "Vie", "Sáb"];
    let meses = [
        "Ene", "Feb", "Mar", "Abr", "May", "Jun", "Jul", "Ago", "Sep", "Oct", "Nov", "Dic",
    ];
    let dia = dias.get(st.wDayOfWeek as usize).copied().unwrap_or("");
    let mes = meses
        .get((st.wMonth as usize).saturating_sub(1))
        .copied()
        .unwrap_or("");
    let date_str = format!("{dia} {} {mes}", st.wDay);

    let (fr, fg, fb) = spec.color_rgb;
    let left = r.x1 as f32;
    let top = r.y1 as f32;
    let right = r.x2 as f32;
    let bottom = r.y2 as f32;
    let rw = (right - left).max(16.0);
    let rh = (bottom - top).max(16.0);
    let rad = match norm {
        "pill" => (rh * 0.48).min(rw * 0.45),
        "flip" => rh * 0.18,
        _ => rh * 0.22,
    };

    let card_rect = D2D_RECT_F {
        left,
        top,
        right,
        bottom,
    };
    let rr = D2D1_ROUNDED_RECT {
        rect: card_rect,
        radiusX: rad,
        radiusY: rad,
    };

    match norm {
        "minimal" => {
            // Fondo casi invisible con brillo muy tenue
            set_rgba(brush, 15, 23, 42, 42);
            unsafe {
                ctx.FillRoundedRectangle(&rr, brush);
            }
        }
        "neon" => {
            set_rgba(brush, 10, 14, 24, 215);
            unsafe {
                ctx.FillRoundedRectangle(&rr, brush);
            }
            set_rgba(brush, fr, fg, fb, 75);
            unsafe {
                ctx.DrawRoundedRectangle(&rr, brush, 4.0, None);
            }
            set_rgba(brush, fr, fg, fb, 235);
            unsafe {
                ctx.DrawRoundedRectangle(&rr, brush, 1.4, None);
            }
        }
        "led" => {
            set_rgba(brush, 8, 12, 16, 240);
            unsafe {
                ctx.FillRoundedRectangle(&rr, brush);
            }
            set_rgba(brush, fr, fg, fb, 110);
            unsafe {
                ctx.DrawRoundedRectangle(&rr, brush, 1.2, None);
            }
        }
        "glass_split" | "flip" => {
            let is_flip = norm == "flip";
            let gap = (rw * 0.045).max(3.0);
            let tile_w = (rw - gap) * 0.5;
            let t_rad = (rh * 0.16).max(4.0);
            let t1 = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left,
                    top,
                    right: left + tile_w,
                    bottom,
                },
                radiusX: t_rad,
                radiusY: t_rad,
            };
            let t2 = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: left + tile_w + gap,
                    top,
                    right,
                    bottom,
                },
                radiusX: t_rad,
                radiusY: t_rad,
            };
            if is_flip {
                set_rgba(brush, 24, 27, 36, 238);
            } else {
                set_rgba(brush, 26, 33, 48, 190);
            }
            unsafe {
                ctx.FillRoundedRectangle(&t1, brush);
                ctx.FillRoundedRectangle(&t2, brush);
            }
            set_rgba(brush, 255, 255, 255, if is_flip { 45 } else { 70 });
            unsafe {
                ctx.DrawRoundedRectangle(&t1, brush, 1.0, None);
                ctx.DrawRoundedRectangle(&t2, brush, 1.0, None);
            }
            if is_flip {
                let mid_y = 0.5 * (top + bottom);
                set_rgba(brush, 0, 0, 0, 155);
                unsafe {
                    ctx.DrawLine(
                        Vector2 {
                            x: left + 2.0,
                            y: mid_y,
                        },
                        Vector2 {
                            x: right - 2.0,
                            y: mid_y,
                        },
                        brush,
                        1.4,
                        None,
                    );
                }
            }

            let time_px = (rh * if spec.show_date { 0.34 } else { 0.42 } * spec.font_scale)
                .round()
                .clamp(10.0, 56.0) as u32;
            let fmt = get_fmt(gfx, fmt_cache, spec, norm, time_px, true);
            let h16: Vec<u16> = hh_str.encode_utf16().collect();
            let m16: Vec<u16> = mm_str.encode_utf16().collect();
            let shift_up = if spec.show_date { rh * 0.13 } else { 0.0 };
            let r1 = D2D_RECT_F {
                top: t1.rect.top - shift_up,
                bottom: t1.rect.bottom - shift_up,
                ..t1.rect
            };
            let r2 = D2D_RECT_F {
                top: t2.rect.top - shift_up,
                bottom: t2.rect.bottom - shift_up,
                ..t2.rect
            };
            set_rgba(brush, fr, fg, fb, 255);
            if let Some(f) = fmt.as_ref() {
                unsafe {
                    ctx.DrawText(
                        &h16,
                        f,
                        &r1,
                        brush,
                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                    ctx.DrawText(
                        &m16,
                        f,
                        &r2,
                        brush,
                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }
            if spec.show_date {
                let sub_px = (rh * 0.16 * spec.font_scale).round().clamp(8.0, 20.0) as u32;
                if let Some(sf) = get_fmt(gfx, fmt_cache, spec, norm, sub_px, false) {
                    let dr = D2D_RECT_F {
                        left,
                        top: top + rh * 0.65,
                        right,
                        bottom: bottom - 2.0,
                    };
                    set_rgba(brush, 186, 200, 220, 215);
                    let d16: Vec<u16> = date_str.encode_utf16().collect();
                    unsafe {
                        ctx.DrawText(
                            &d16,
                            &sf,
                            &dr,
                            brush,
                            D2D1_DRAW_TEXT_OPTIONS_NONE,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
                    }
                }
            }
            return;
        }
        "pill" => {
            set_rgba(brush, 22, 27, 40, 215);
            unsafe {
                ctx.FillRoundedRectangle(&rr, brush);
            }
            set_rgba(brush, fr, fg, fb, 115);
            unsafe {
                ctx.DrawRoundedRectangle(&rr, brush, 1.3, None);
            }
        }
        _ => {
            // "cristal" por defecto
            set_rgba(brush, 20, 25, 38, 185);
            unsafe {
                ctx.FillRoundedRectangle(&rr, brush);
            }
            set_rgba(brush, 255, 255, 255, 58);
            unsafe {
                ctx.DrawRoundedRectangle(&rr, brush, 1.2, None);
            }
        }
    }

    let len_factor = if spec.show_seconds { 0.80 } else { 1.0 };
    let time_px = (rh * if spec.show_date { 0.31 } else { 0.36 } * spec.font_scale * len_factor)
        .round()
        .clamp(9.0, 56.0) as u32;

    let main_rect = if spec.show_date {
        D2D_RECT_F {
            left,
            top: top + rh * 0.08,
            right,
            bottom: top + rh * 0.68,
        }
    } else {
        card_rect
    };

    if let Some(fmt) = get_fmt(gfx, fmt_cache, spec, norm, time_px, norm == "led") {
        set_rgba(brush, fr, fg, fb, 255);
        let t16: Vec<u16> = time_str.encode_utf16().collect();
        unsafe {
            ctx.DrawText(
                &t16,
                &fmt,
                &main_rect,
                brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }

    if spec.show_date {
        let sub_px = (rh * 0.16 * spec.font_scale).round().clamp(8.0, 20.0) as u32;
        if let Some(sf) = get_fmt(gfx, fmt_cache, spec, norm, sub_px, false) {
            let dr = D2D_RECT_F {
                left,
                top: top + rh * 0.62,
                right,
                bottom: bottom - rh * 0.06,
            };
            set_rgba(brush, 195, 210, 230, 220);
            let d16: Vec<u16> = date_str.encode_utf16().collect();
            unsafe {
                ctx.DrawText(
                    &d16,
                    &sf,
                    &dr,
                    brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_analog_clock(
    ctx: &ID2D1DeviceContext,
    brush: &ID2D1SolidColorBrush,
    round_stroke: &ID2D1StrokeStyle,
    fmt_cache: &mut HashMap<(u32, bool), IDWriteTextFormat>,
    gfx: &GfxContext,
    spec: &ClockStyleSpec<'_>,
    norm: &str,
    r: RectF,
    st: &windows::Win32::Foundation::SYSTEMTIME,
) {
    let s = (r.width().min(r.height()) as f32).max(16.0);
    let cx = r.center_x() as f32;
    let cy = r.center_y() as f32;
    let rad = s * 0.44;

    let (bg_rgb, rim_rgb, hand_rgb, sec_rgb) = match norm {
        "analog_light" => (
            (245, 247, 250),
            (148, 163, 184),
            (24, 30, 44),
            (220, 38, 38),
        ),
        "analog_gold" => (
            (26, 22, 18),
            (217, 173, 74),
            (250, 220, 140),
            (245, 158, 11),
        ),
        "analog_minimal" => (
            (18, 22, 32),
            (255, 255, 255),
            (241, 245, 249),
            (96, 165, 250),
        ),
        "neon_ring" => (
            (10, 14, 24),
            spec.color_rgb,
            (240, 249, 255),
            spec.color_rgb,
        ),
        _ => (
            (20, 24, 34),
            (148, 163, 184),
            (241, 245, 249),
            (56, 189, 248),
        ),
    };

    let dial = D2D1_ELLIPSE {
        point: Vector2 { x: cx, y: cy },
        radiusX: rad,
        radiusY: rad,
    };
    set_rgba(brush, bg_rgb.0, bg_rgb.1, bg_rgb.2, 232);
    unsafe {
        ctx.FillEllipse(&dial, brush);
    }

    if norm == "neon_ring" {
        set_rgba(brush, rim_rgb.0, rim_rgb.1, rim_rgb.2, 75);
        unsafe {
            ctx.DrawEllipse(&dial, brush, (s * 0.08).max(3.5), None);
        }
        set_rgba(brush, rim_rgb.0, rim_rgb.1, rim_rgb.2, 245);
        unsafe {
            ctx.DrawEllipse(&dial, brush, (s * 0.035).max(1.8), None);
        }
    } else {
        set_rgba(brush, rim_rgb.0, rim_rgb.1, rim_rgb.2, 175);
        unsafe {
            ctx.DrawEllipse(&dial, brush, (s * 0.03).max(1.5), None);
        }
    }

    // Marcas de las 12 horas
    if norm != "analog_minimal" {
        for h in 0..12 {
            let ang = (h as f32) * (PI / 6.0) - PI * 0.5;
            let major = h % 3 == 0;
            let r_in = rad * if major { 0.74 } else { 0.84 };
            let r_out = rad * 0.92;
            let p1 = Vector2 {
                x: cx + ang.cos() * r_in,
                y: cy + ang.sin() * r_in,
            };
            let p2 = Vector2 {
                x: cx + ang.cos() * r_out,
                y: cy + ang.sin() * r_out,
            };
            set_rgba(
                brush,
                hand_rgb.0,
                hand_rgb.1,
                hand_rgb.2,
                if major { 215 } else { 115 },
            );
            unsafe {
                ctx.DrawLine(
                    p1,
                    p2,
                    brush,
                    if major {
                        (s * 0.032).max(1.6)
                    } else {
                        (s * 0.018).max(1.0)
                    },
                    Some(round_stroke),
                );
            }
        }
    }

    let sec = f32::from(st.wSecond);
    let min = f32::from(st.wMinute) + sec / 60.0;
    let hr = f32::from(st.wHour % 12) + min / 60.0;

    let hr_ang = hr * (PI / 6.0) - PI * 0.5;
    let min_ang = min * (PI / 30.0) - PI * 0.5;
    let sec_ang = sec * (PI / 30.0) - PI * 0.5;

    // Manecilla hora
    set_rgba(brush, hand_rgb.0, hand_rgb.1, hand_rgb.2, 245);
    unsafe {
        ctx.DrawLine(
            Vector2 { x: cx, y: cy },
            Vector2 {
                x: cx + hr_ang.cos() * (rad * 0.52),
                y: cy + hr_ang.sin() * (rad * 0.52),
            },
            brush,
            (s * 0.055).max(2.2),
            Some(round_stroke),
        );
        // Manecilla minuto
        ctx.DrawLine(
            Vector2 { x: cx, y: cy },
            Vector2 {
                x: cx + min_ang.cos() * (rad * 0.74),
                y: cy + min_ang.sin() * (rad * 0.74),
            },
            brush,
            (s * 0.038).max(1.6),
            Some(round_stroke),
        );
    }

    // Segundero si está activado o en estilos analógicos clásicos
    if spec.show_seconds || norm != "analog_minimal" {
        set_rgba(brush, sec_rgb.0, sec_rgb.1, sec_rgb.2, 245);
        unsafe {
            ctx.DrawLine(
                Vector2 {
                    x: cx - sec_ang.cos() * (rad * 0.16),
                    y: cy - sec_ang.sin() * (rad * 0.16),
                },
                Vector2 {
                    x: cx + sec_ang.cos() * (rad * 0.80),
                    y: cy + sec_ang.sin() * (rad * 0.80),
                },
                brush,
                (s * 0.022).max(1.1),
                Some(round_stroke),
            );
        }
    }

    if spec.show_date {
        let day_px = (s * 0.16).round().clamp(8.0, 18.0) as u32;
        if let Some(df) = get_fmt(gfx, fmt_cache, spec, norm, day_px, false) {
            let dr = D2D_RECT_F {
                left: cx - rad * 0.55,
                top: cy + rad * 0.18,
                right: cx + rad * 0.55,
                bottom: cy + rad * 0.56,
            };
            set_rgba(brush, hand_rgb.0, hand_rgb.1, hand_rgb.2, 200);
            let d16: Vec<u16> = format!("{}", st.wDay).encode_utf16().collect();
            unsafe {
                ctx.DrawText(
                    &d16,
                    &df,
                    &dr,
                    brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }
    }

    // Eje central
    let pin = D2D1_ELLIPSE {
        point: Vector2 { x: cx, y: cy },
        radiusX: (s * 0.045).max(2.0),
        radiusY: (s * 0.045).max(2.0),
    };
    set_rgba(brush, sec_rgb.0, sec_rgb.1, sec_rgb.2, 255);
    unsafe {
        ctx.FillEllipse(&pin, brush);
    }
}

fn get_fmt(
    gfx: &GfxContext,
    cache: &mut HashMap<(u32, bool), IDWriteTextFormat>,
    spec: &ClockStyleSpec<'_>,
    norm: &str,
    size_px: u32,
    force_mono: bool,
) -> Option<IDWriteTextFormat> {
    let mono = force_mono || norm == "led";
    let key = (size_px, mono);
    if !cache.contains_key(&key) {
        if cache.len() >= 64 {
            cache.clear();
        }
        let fam = if mono && spec.font_family.eq_ignore_ascii_case("Segoe UI") {
            "Consolas"
        } else {
            spec.font_family
        };
        if let Ok(fmt) =
            gfx.create_text_format(fam, size_px as f32, spec.font_bold, spec.font_italic)
        {
            unsafe {
                let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
                let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            }
            cache.insert(key, fmt);
        }
    }
    cache.get(&key).cloned()
}
