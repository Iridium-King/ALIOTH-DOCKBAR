use alioth_core::config::Config;
use std::collections::HashMap;
use std::f64::consts::PI;
use std::time::Instant;
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    ID2D1DeviceContext, ID2D1SolidColorBrush, ID2D1StrokeStyle, D2D1_ELLIPSE, D2D1_ROUNDED_RECT,
};
use windows_numerics::Vector2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchEffectKind {
    None,
    GotaEnergia,
    GotaRebote,
    Rebote,
    PulsoNeon,
    Levitacion,
    PopElastico,
}

impl LaunchEffectKind {
    pub fn from_config(cfg: &Config) -> Self {
        let app = cfg.raw_data().get("appearance").and_then(|v| v.as_object());
        let raw_eff = app
            .and_then(|m| m.get("launch_effect"))
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_ascii_lowercase());
        match raw_eff.as_deref() {
            Some("gota_energia") => Self::GotaEnergia,
            Some("gota_rebote") => Self::GotaRebote,
            Some("rebote") => Self::Rebote,
            Some("pulso_neon") => Self::PulsoNeon,
            Some("levitacion") => Self::Levitacion,
            Some("pop_elastico") => Self::PopElastico,
            Some("ninguno") => Self::None,
            Some(_) => Self::GotaEnergia,
            Option::None => {
                if cfg.get_bool("appearance", "bounce_on_launch", true) {
                    Self::GotaEnergia
                } else {
                    Self::None
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ItemEffectPose {
    pub kind: LaunchEffectKind,
    pub p_eff: f64,
    pub decay: f64,
    pub eff_scale: f64,
    pub bounce_dy: f64,
}

pub struct EffectManager {
    active: HashMap<String, (Option<Instant>, LaunchEffectKind)>,
}

impl EffectManager {
    pub fn new() -> Self {
        Self {
            active: HashMap::new(),
        }
    }

    pub fn is_active(&self) -> bool {
        !self.active.is_empty()
    }

    pub fn has_item(&self, item_id: &str) -> bool {
        self.active.contains_key(item_id)
    }

    pub fn trigger(&mut self, item_id: &str, cfg: &Config, force: bool) -> bool {
        if item_id.is_empty() {
            return false;
        }
        let mut eff = LaunchEffectKind::from_config(cfg);
        if eff == LaunchEffectKind::None {
            if force {
                eff = LaunchEffectKind::GotaEnergia;
            } else {
                return false;
            }
        }
        self.active.insert(item_id.to_string(), (Option::None, eff));
        true
    }

    pub fn eval_item(
        &mut self,
        item_id: &str,
        now: Instant,
        dur_secs: f64,
        base_size: f64,
    ) -> Option<ItemEffectPose> {
        let (start_opt, kind) = self.active.get_mut(item_id)?;
        let start = *start_opt.get_or_insert(now);
        let eff_dur = dur_secs.max(0.12);
        let p_eff = now.duration_since(start).as_secs_f64() / eff_dur;
        if !(0.0..1.0).contains(&p_eff) || *kind == LaunchEffectKind::None {
            self.active.remove(item_id);
            return Option::None;
        }

        Some(compute_pose(*kind, p_eff, base_size))
    }
}

pub fn launch_effect_duration(cfg: &Config) -> f64 {
    let speed = cfg
        .get_f64("appearance", "launch_effect_speed", 1.0)
        .clamp(0.35, 3.0);
    1.38 / speed
}

pub fn compute_pose(kind: LaunchEffectKind, p_eff: f64, base_size: f64) -> ItemEffectPose {
    let decay = (1.0 - p_eff).max(0.0);
    let mut eff_scale = 1.0;
    let mut bounce_dy = 0.0;

    match kind {
        LaunchEffectKind::Rebote => {
            bounce_dy = -(p_eff * PI * 3.0).sin().abs() * (base_size * 0.44) * decay.powf(1.15);
            eff_scale = 1.0 + 0.08 * (p_eff * PI * 6.0).cos() * decay;
        }
        LaunchEffectKind::GotaEnergia => {
            if p_eff >= 0.22 {
                let sp = (p_eff - 0.22) / 0.78;
                bounce_dy = (sp * PI * 2.0).sin() * (base_size * 0.10) * (1.0 - sp).powf(1.2);
                eff_scale = 1.0 + 0.09 * (sp * PI * 2.5).sin() * (1.0 - sp);
            }
        }
        LaunchEffectKind::GotaRebote => {
            if p_eff >= 0.20 {
                let sp = (p_eff - 0.20) / 0.80;
                bounce_dy =
                    -(sp * PI * 3.0).sin().abs() * (base_size * 0.42) * (1.0 - sp).powf(1.1);
                eff_scale = 1.0 + 0.08 * (sp * PI * 3.0).sin() * (1.0 - sp);
            }
        }
        LaunchEffectKind::PulsoNeon => {
            eff_scale = 1.0 + 0.16 * (p_eff * PI * 2.0).sin() * decay;
            bounce_dy = -(p_eff * PI).sin() * (base_size * 0.14);
        }
        LaunchEffectKind::Levitacion => {
            bounce_dy = -(p_eff * PI).sin() * (base_size * 0.36);
        }
        LaunchEffectKind::PopElastico => {
            eff_scale = 1.0 + 0.24 * (p_eff * PI * 2.2).sin() * decay.powf(1.1);
            bounce_dy = -(p_eff * PI).sin() * (base_size * 0.16) * decay;
        }
        LaunchEffectKind::None => {}
    }

    ItemEffectPose {
        kind,
        p_eff,
        decay,
        eff_scale,
        bounce_dy,
    }
}

#[inline]
pub fn set_rgba(brush: &ID2D1SolidColorBrush, r: u8, g: u8, b: u8, a: u8) {
    let color = D2D1_COLOR_F {
        r: f32::from(r) / 255.0,
        g: f32::from(g) / 255.0,
        b: f32::from(b) / 255.0,
        a: f32::from(a) / 255.0,
    };
    unsafe {
        brush.SetColor(&color);
    }
}

#[allow(clippy::too_many_arguments)]
fn fill_ellipse(
    ctx: &ID2D1DeviceContext,
    brush: &ID2D1SolidColorBrush,
    cx: f32,
    cy: f32,
    rx: f32,
    ry: f32,
    rgba: (u8, u8, u8, u8),
) {
    if rgba.3 <= 2 || rx < 0.5 || ry < 0.5 {
        return;
    }
    set_rgba(brush, rgba.0, rgba.1, rgba.2, rgba.3);
    let el = D2D1_ELLIPSE {
        point: Vector2 { x: cx, y: cy },
        radiusX: rx,
        radiusY: ry,
    };
    unsafe {
        ctx.FillEllipse(&el, brush);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_ellipse(
    ctx: &ID2D1DeviceContext,
    brush: &ID2D1SolidColorBrush,
    cx: f32,
    cy: f32,
    rx: f32,
    ry: f32,
    rgba: (u8, u8, u8, u8),
    width: f32,
) {
    if rgba.3 <= 2 || rx < 0.5 || ry < 0.5 {
        return;
    }
    set_rgba(brush, rgba.0, rgba.1, rgba.2, rgba.3);
    let el = D2D1_ELLIPSE {
        point: Vector2 { x: cx, y: cy },
        radiusX: rx,
        radiusY: ry,
    };
    unsafe {
        ctx.DrawEllipse(&el, brush, width, Option::None);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_arc_poly(
    ctx: &ID2D1DeviceContext,
    brush: &ID2D1SolidColorBrush,
    stroke: &ID2D1StrokeStyle,
    cx: f32,
    cy: f32,
    rx: f32,
    ry: f32,
    start_deg: f64,
    end_deg: f64,
    rgba: (u8, u8, u8, u8),
    width: f32,
) {
    if rgba.3 <= 2 || rx < 1.0 || ry < 1.0 {
        return;
    }
    set_rgba(brush, rgba.0, rgba.1, rgba.2, rgba.3);
    const SEGS: usize = 16;
    let a0 = start_deg.to_radians();
    let a1 = end_deg.to_radians();
    let mut prev = Vector2 {
        x: cx + rx * (a0.cos() as f32),
        y: cy + ry * (a0.sin() as f32),
    };
    for s in 1..=SEGS {
        let t = (s as f64) / (SEGS as f64);
        let a = a0 + (a1 - a0) * t;
        let cur = Vector2 {
            x: cx + rx * (a.cos() as f32),
            y: cy + ry * (a.sin() as f32),
        };
        unsafe {
            ctx.DrawLine(prev, cur, brush, width, stroke);
        }
        prev = cur;
    }
}

#[allow(clippy::too_many_arguments)]
pub fn draw_under_icon(
    ctx: &ID2D1DeviceContext,
    brush: &ID2D1SolidColorBrush,
    stroke: &ID2D1StrokeStyle,
    pose: ItemEffectPose,
    icx: f64,
    icy: f64,
    size: f64,
    base_size: f64,
    floor_y: f64,
    base_rgb: (u8, u8, u8),
    hi_rgb: (u8, u8, u8),
) {
    let (er, eg, eb) = base_rgb;
    let (er_hi, eg_hi, _) = hi_rgb;
    let p_eff = pose.p_eff;
    let decay = pose.decay;
    let cx = icx as f32;
    let cy = icy as f32;
    let fy = floor_y as f32;

    match pose.kind {
        LaunchEffectKind::GotaEnergia | LaunchEffectKind::GotaRebote => {
            if p_eff < 0.20 {
                return;
            }
            let sp_t = ((p_eff - 0.20) / 0.80).min(1.0);
            let sp_dec = (1.0 - sp_t).powf(1.15);

            for (bloom_m, bloom_a) in [(1.05, 42.0), (0.78, 74.0), (0.54, 115.0)] {
                let br = (size * (0.42 + 0.32 * (sp_t * PI).sin()) * bloom_m) as f32;
                fill_ellipse(
                    ctx,
                    brush,
                    cx,
                    cy,
                    br,
                    br,
                    (er, eg, eb, (bloom_a * sp_dec) as u8),
                );
            }

            for (rw_i, dly) in [(0usize, 0.0), (1, 0.14), (2, 0.29)] {
                if sp_t >= dly {
                    let lp = ((sp_t - dly) / (1.0 - dly).max(0.1)).min(1.0);
                    let l_ease = 1.0 - (1.0 - lp).powf(2.6);
                    let ld = (1.0 - lp).powf(1.05);
                    let rx_f = (size * (0.32 + 1.52 * l_ease)) as f32;
                    let ry_f = (rx_f * 0.27).max(6.0);
                    let ra_glow = ((145.0 - (rw_i as f64) * 22.0) * ld) as u8;
                    let ra_mid = ((238.0 - (rw_i as f64) * 28.0) * ld) as u8;
                    let ra_hi = ((255.0 - (rw_i as f64) * 30.0) * ld) as u8;
                    if ra_mid > 8 {
                        draw_ellipse(
                            ctx,
                            brush,
                            cx,
                            fy,
                            rx_f,
                            ry_f,
                            (er, eg, eb, ra_glow),
                            if rw_i == 0 { 10.0 } else { 7.0 },
                        );
                        if rw_i == 0 {
                            fill_ellipse(
                                ctx,
                                brush,
                                cx,
                                fy,
                                rx_f,
                                ry_f,
                                (er, eg, eb, (46.0 * ld) as u8),
                            );
                        }
                        draw_ellipse(
                            ctx,
                            brush,
                            cx,
                            fy,
                            rx_f,
                            ry_f,
                            (er, eg, eb, ra_mid),
                            if rw_i == 0 { 5.0 } else { 4.0 },
                        );
                        draw_ellipse(
                            ctx,
                            brush,
                            cx,
                            fy,
                            (rx_f - 2.0).max(1.0),
                            (ry_f - 1.0).max(1.0),
                            (er_hi, eg_hi, 255, ra_hi),
                            2.0,
                        );
                    }
                }
            }

            if sp_t < 0.78 {
                let dome_p = sp_t / 0.78;
                let dome_rise = (dome_p * PI).sin();
                let dome_a = 200.0 * (1.0 - dome_p * 0.72);
                for (lobe_x, lobe_r_m, lobe_h_m) in [
                    (-0.46, 0.24, 0.36),
                    (-0.24, 0.28, 0.46),
                    (0.0, 0.30, 0.42),
                    (0.24, 0.28, 0.46),
                    (0.46, 0.24, 0.36),
                ] {
                    let lx = (icx + lobe_x * size * (0.8 + 0.55 * dome_p)) as f32;
                    let ly = (floor_y - size * lobe_h_m * dome_rise) as f32;
                    let lr = (size * lobe_r_m * (0.65 + 0.45 * dome_rise)).max(4.0) as f32;
                    fill_ellipse(
                        ctx,
                        brush,
                        lx,
                        ly,
                        lr,
                        lr,
                        (er, eg, eb, (dome_a * 0.58) as u8),
                    );
                    draw_ellipse(
                        ctx,
                        brush,
                        lx,
                        ly,
                        lr,
                        lr,
                        (er_hi, eg_hi, 255, (dome_a * 0.92) as u8),
                        2.0,
                    );
                }
            }
        }
        LaunchEffectKind::PulsoNeon => {
            let pulse = (p_eff * PI).sin();
            let e_out = 1.0 - (1.0 - p_eff).powf(2.4);
            for (r_m, a_m) in [(0.96, 46.0), (0.72, 82.0), (0.50, 120.0)] {
                let rr = (size * (r_m + 0.26 * pulse)) as f32;
                fill_ellipse(
                    ctx,
                    brush,
                    cx,
                    cy,
                    rr,
                    rr,
                    (er, eg, eb, (a_m * decay) as u8),
                );
            }
            let ang_s = (e_out * 480.0) % 360.0;
            let r_orb = (size * (0.58 + 0.28 * e_out)) as f32;
            draw_arc_poly(
                ctx,
                brush,
                stroke,
                cx,
                cy,
                r_orb,
                r_orb,
                ang_s,
                ang_s + 135.0,
                (er, eg, eb, (190.0 * decay) as u8),
                7.0,
            );
            draw_arc_poly(
                ctx,
                brush,
                stroke,
                cx,
                cy,
                r_orb,
                r_orb,
                ang_s + 6.0,
                ang_s + 128.0,
                (er_hi, eg_hi, 255, (245.0 * decay) as u8),
                3.0,
            );
            draw_arc_poly(
                ctx,
                brush,
                stroke,
                cx,
                cy,
                r_orb,
                r_orb,
                ang_s + 180.0,
                ang_s + 315.0,
                (er, eg, eb, (170.0 * decay) as u8),
                6.0,
            );
            draw_arc_poly(
                ctx,
                brush,
                stroke,
                cx,
                cy,
                r_orb,
                r_orb,
                ang_s + 186.0,
                ang_s + 308.0,
                (255, 255, 255, (225.0 * decay) as u8),
                2.0,
            );
        }
        LaunchEffectKind::Levitacion => {
            let lift_s = (p_eff * PI).sin();
            let pad_rx = (size * (0.52 + 0.22 * lift_s)) as f32;
            let pad_ry = (size * 0.15).max(5.0) as f32;
            let beam_w = (size * 0.36 * lift_s).max(9.0) as f32;
            let top_b = cy.min(fy);
            let bot_b = cy.max(fy);
            if bot_b - top_b > 4.0 {
                set_rgba(brush, er, eg, eb, (42.0 * lift_s) as u8);
                let r_outer = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: cx - beam_w - 4.0,
                        top: top_b,
                        right: cx + beam_w + 4.0,
                        bottom: bot_b,
                    },
                    radiusX: beam_w + 4.0,
                    radiusY: beam_w + 4.0,
                };
                unsafe {
                    ctx.FillRoundedRectangle(&r_outer, brush);
                }

                set_rgba(brush, er_hi, eg_hi, 255, (68.0 * lift_s) as u8);
                let r_inner = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: cx - beam_w,
                        top: top_b,
                        right: cx + beam_w,
                        bottom: bot_b,
                    },
                    radiusX: beam_w,
                    radiusY: beam_w,
                };
                unsafe {
                    ctx.FillRoundedRectangle(&r_inner, brush);
                }

                for ring_off in [0.0, 0.5] {
                    let ry_l = bot_b - (bot_b - top_b) * (((p_eff * 1.8 + ring_off) % 1.0) as f32);
                    draw_ellipse(
                        ctx,
                        brush,
                        cx,
                        ry_l,
                        beam_w + 5.0,
                        4.0,
                        (er_hi, eg_hi, 255, (215.0 * lift_s) as u8),
                        3.0,
                    );
                }
            }
            fill_ellipse(
                ctx,
                brush,
                cx,
                fy,
                pad_rx,
                pad_ry,
                (er, eg, eb, (155.0 * lift_s) as u8),
            );
            draw_ellipse(
                ctx,
                brush,
                cx,
                fy,
                pad_rx,
                pad_ry,
                (er_hi, eg_hi, 255, (235.0 * lift_s) as u8),
                3.0,
            );
        }
        LaunchEffectKind::PopElastico => {
            let e_out = 1.0 - (1.0 - p_eff).powf(2.6);
            let r_fl = (size * (0.52 + 0.36 * e_out)) as f32;
            fill_ellipse(
                ctx,
                brush,
                cx,
                cy,
                r_fl,
                r_fl,
                (er, eg, eb, (92.0 * decay) as u8),
            );
            let r_sw = (size * (0.36 + 1.05 * e_out)) as f32;
            draw_ellipse(
                ctx,
                brush,
                cx,
                cy,
                r_sw,
                r_sw,
                (er, eg, eb, (195.0 * decay) as u8),
                6.0,
            );
            draw_ellipse(
                ctx,
                brush,
                cx,
                cy,
                (r_sw - 2.0).max(1.0),
                (r_sw - 2.0).max(1.0),
                (er_hi, eg_hi, 255, (235.0 * decay) as u8),
                2.0,
            );
        }
        LaunchEffectKind::Rebote => {
            let sh_rx = (size
                * (0.42 - 0.16 * (pose.bounce_dy.abs() / (base_size * 0.4).max(1.0)).min(1.0)))
            .max(7.0) as f32;
            fill_ellipse(
                ctx,
                brush,
                cx,
                fy,
                sh_rx,
                4.0,
                (0, 0, 0, (125.0 * decay) as u8),
            );
        }
        LaunchEffectKind::None => {}
    }
}

#[allow(clippy::too_many_arguments)]
pub fn draw_over_icon(
    ctx: &ID2D1DeviceContext,
    brush: &ID2D1SolidColorBrush,
    stroke: &ID2D1StrokeStyle,
    pose: ItemEffectPose,
    icx: f64,
    icy: f64,
    item_y: f64,
    size: f64,
    floor_y: f64,
    base_rgb: (u8, u8, u8),
    hi_rgb: (u8, u8, u8),
) {
    let (er, eg, eb) = base_rgb;
    let (er_hi, eg_hi, _) = hi_rgb;
    let p_eff = pose.p_eff;
    let decay = pose.decay;
    let cx = icx as f32;
    let fy = floor_y as f32;

    match pose.kind {
        LaunchEffectKind::GotaEnergia | LaunchEffectKind::GotaRebote => {
            if p_eff < 0.29 {
                let dp1 = (p_eff / 0.26).min(1.0);
                let fall_ease = dp1.powf(2.1);
                let end_y = icy + size * 0.06;
                let start_y = (item_y - size * 0.95)
                    .max((size * 0.44).ceil())
                    .max(12.0)
                    .min(end_y);
                let drop_cy = start_y + (end_y - start_y) * fall_ease;
                let squash = if dp1 < 0.85 {
                    1.0 + 0.18 * dp1
                } else {
                    (1.18 - (dp1 - 0.85) * 3.0).max(0.65)
                };
                let drop_rx = (size * 0.23 / squash.sqrt()).max(7.0) as f32;
                let drop_ry = (size * 0.32 * squash).max(9.0) as f32;
                let fade1 = if dp1 < 0.88 {
                    250.0
                } else {
                    250.0 * ((0.29 - p_eff) / 0.06).max(0.0)
                };
                draw_liquid_droplet(
                    ctx,
                    brush,
                    cx,
                    drop_cy as f32,
                    drop_rx,
                    drop_ry,
                    base_rgb,
                    hi_rgb,
                    fade1 as u8,
                );
                if dp1 > 0.12 && dp1 < 0.86 {
                    let tr_y = (drop_cy as f32 - drop_ry * 1.45).max(6.0);
                    draw_rounded_orb(
                        ctx,
                        brush,
                        cx,
                        tr_y,
                        (drop_rx * 0.42).max(3.0),
                        base_rgb,
                        hi_rgb,
                        (fade1 * 0.72) as u8,
                    );
                }
            }

            if p_eff >= 0.20 {
                let sp_t = ((p_eff - 0.20) / 0.80).min(1.0);
                let sp_ease = 1.0 - (1.0 - sp_t).powf(2.4);
                let sp_dec = (1.0 - sp_t).powf(1.15);

                let cr_rx = (size * (0.56 + 0.34 * sp_ease)) as f32;
                let cr_ry = (size * (0.24 + 0.20 * (sp_t * PI).sin())) as f32;
                let crown_a = (245.0 * sp_dec) as u8;
                if crown_a > 8 {
                    let arc_cy = fy - cr_ry + 2.0;
                    draw_arc_poly(
                        ctx,
                        brush,
                        stroke,
                        cx,
                        arc_cy,
                        cr_rx,
                        cr_ry,
                        10.0,
                        170.0,
                        (er, eg, eb, ((f64::from(crown_a)) * 0.78) as u8),
                        9.0,
                    );
                    draw_arc_poly(
                        ctx,
                        brush,
                        stroke,
                        cx,
                        arc_cy,
                        (cr_rx - 2.0).max(2.0),
                        (cr_ry - 1.0).max(2.0),
                        14.0,
                        166.0,
                        (er_hi, eg_hi, 255, crown_a),
                        4.0,
                    );
                    draw_arc_poly(
                        ctx,
                        brush,
                        stroke,
                        cx,
                        arc_cy,
                        (cr_rx - 4.0).max(2.0),
                        (cr_ry - 2.0).max(2.0),
                        24.0,
                        156.0,
                        (245, 253, 255, ((f64::from(crown_a)) * 0.85) as u8),
                        2.0,
                    );
                }

                let orb_specs: [(f64, f64, f64, f64); 10] = [
                    (-156.0, 1.05, 5.2, 0.00),
                    (-140.0, 1.28, 6.8, 0.02),
                    (-120.0, 1.46, 7.6, 0.00),
                    (-102.0, 1.38, 6.4, 0.04),
                    (-78.0, 1.40, 6.4, 0.03),
                    (-60.0, 1.48, 7.6, 0.00),
                    (-40.0, 1.28, 6.8, 0.02),
                    (-24.0, 1.05, 5.2, 0.00),
                    (-130.0, 0.92, 4.4, 0.10),
                    (-50.0, 0.92, 4.4, 0.10),
                ];
                for (ang_deg, spd_m, o_rad, o_dly) in orb_specs {
                    if sp_t < o_dly {
                        continue;
                    }
                    let op = ((sp_t - o_dly) / (0.92 - o_dly).max(0.15)).min(1.0);
                    let ang_r = ang_deg.to_radians();
                    let dist_o = size * spd_m * (1.0 - (1.0 - op).powf(2.0));
                    let grav_o = (size * 0.72) * op.powf(2.0);
                    let ox = (icx + ang_r.cos() * dist_o) as f32;
                    let oy = (icy + ang_r.sin() * dist_o + grav_o).max(6.0) as f32;
                    let oa = (250.0 * (1.0 - op.powf(1.45))) as u8;
                    let cur_r = (o_rad * (1.0 - op * 0.36)) as f32;
                    draw_rounded_orb(ctx, brush, ox, oy, cur_r, base_rgb, hi_rgb, oa);
                }
            }
        }
        LaunchEffectKind::PopElastico => {
            let e_out = 1.0 - (1.0 - p_eff).powf(2.2);
            for k_ang in 0..10 {
                let ang = ((k_ang as f64) * PI / 5.0) + (p_eff * 0.38);
                let dist_p = size * (0.42 + 0.76 * e_out);
                let px = (icx + ang.cos() * dist_p) as f32;
                let py = (icy + ang.sin() * dist_p).max(5.0) as f32;
                let rad = (5.5 * decay).max(2.5) as f32;
                draw_rounded_orb(
                    ctx,
                    brush,
                    px,
                    py,
                    rad,
                    base_rgb,
                    hi_rgb,
                    (245.0 * decay) as u8,
                );
            }
        }
        _ => {}
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_liquid_droplet(
    ctx: &ID2D1DeviceContext,
    brush: &ID2D1SolidColorBrush,
    cx: f32,
    cy: f32,
    rx: f32,
    ry: f32,
    base_rgb: (u8, u8, u8),
    hi_rgb: (u8, u8, u8),
    alpha: u8,
) {
    if alpha <= 6 || rx < 2.0 || ry < 2.0 {
        return;
    }
    let (er, eg, eb) = base_rgb;
    let (hr, hg, _) = hi_rgb;
    let a_f = f32::from(alpha);
    fill_ellipse(
        ctx,
        brush,
        cx,
        cy + ry * 0.05,
        rx * 1.45,
        ry * 1.20,
        (er, eg, eb, (a_f * 0.34) as u8),
    );
    let bulb_cy = cy + ry * 0.24;
    fill_ellipse(
        ctx,
        brush,
        cx,
        bulb_cy,
        rx,
        rx,
        (er, eg, eb, (a_f * 0.94) as u8),
    );
    for step_k in 1..=6 {
        let frac = (step_k as f32) / 6.0;
        let nr = (rx * (1.0 - frac * 0.78).powf(0.85)).max(2.0);
        let ny = bulb_cy - ry * 1.18 * frac;
        fill_ellipse(ctx, brush, cx, ny, nr, nr, (er, eg, eb, (a_f * 0.94) as u8));
    }
    fill_ellipse(
        ctx,
        brush,
        cx,
        bulb_cy,
        rx * 0.68,
        rx * 0.68,
        (hr, hg, 255, (a_f * 0.78) as u8),
    );
    let sp_r = (rx * 0.30).max(2.0);
    fill_ellipse(
        ctx,
        brush,
        cx - rx * 0.45,
        bulb_cy - rx * 0.22,
        sp_r,
        sp_r,
        (245, 252, 255, (a_f * 0.96).min(255.0) as u8),
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_rounded_orb(
    ctx: &ID2D1DeviceContext,
    brush: &ID2D1SolidColorBrush,
    cx: f32,
    cy: f32,
    r: f32,
    base_rgb: (u8, u8, u8),
    hi_rgb: (u8, u8, u8),
    alpha: u8,
) {
    if alpha <= 6 || r < 1.5 {
        return;
    }
    let (er, eg, eb) = base_rgb;
    let (hr, hg, _) = hi_rgb;
    let a_f = f32::from(alpha);
    fill_ellipse(
        ctx,
        brush,
        cx,
        cy,
        r + 3.0,
        r + 3.0,
        (er, eg, eb, (a_f * 0.42) as u8),
    );
    fill_ellipse(ctx, brush, cx, cy, r, r, (er, eg, eb, (a_f * 0.92) as u8));
    draw_ellipse(ctx, brush, cx, cy, r, r, (hr, hg, 255, alpha), 1.0);
    let inner_r = (r * 0.52).max(1.0);
    fill_ellipse(
        ctx,
        brush,
        cx,
        cy,
        inner_r,
        inner_r,
        (hr, hg, 255, (a_f * 0.85) as u8),
    );
    let sp = (r * 0.32).max(1.0);
    fill_ellipse(
        ctx,
        brush,
        cx - r * 0.35,
        cy - r * 0.35,
        sp,
        sp,
        (250, 254, 255, (a_f * 0.95).min(255.0) as u8),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::path::Path;

    #[test]
    fn launch_effect_from_config_reads_mode_and_fallback() {
        let mut c = Config::from_value(
            Path::new("dummy.json").to_path_buf(),
            json!({"appearance": {"launch_effect": "gota_rebote"}}),
        );
        assert_eq!(
            LaunchEffectKind::from_config(&c),
            LaunchEffectKind::GotaRebote
        );

        *c.raw_data_mut() = json!({"appearance": {"bounce_on_launch": false}});
        assert_eq!(LaunchEffectKind::from_config(&c), LaunchEffectKind::None);
    }

    #[test]
    fn effect_duration_respects_speed_clamp() {
        let c = Config::from_value(
            Path::new("dummy.json").to_path_buf(),
            json!({"appearance": {"launch_effect_speed": 2.0}}),
        );
        assert!((launch_effect_duration(&c) - 0.69).abs() < 1e-6);
    }

    #[test]
    fn effect_manager_computes_all_curves_and_expires() {
        let cfg = Config::from_value(
            Path::new("dummy.json").to_path_buf(),
            json!({"appearance": {"launch_effect": "pulso_neon"}}),
        );
        let mut mgr = EffectManager::new();
        assert!(mgr.trigger("id1", &cfg, false));
        let t0 = Instant::now();
        let p0 = mgr
            .eval_item("id1", t0, 1.0, 96.0)
            .expect("initial pose active");
        assert_eq!(p0.kind, LaunchEffectKind::PulsoNeon);

        let p_mid = mgr
            .eval_item("id1", t0 + std::time::Duration::from_millis(250), 1.0, 96.0)
            .expect("mid pose active");
        assert!(p_mid.eff_scale > 1.05);
        assert!(p_mid.bounce_dy < 0.0);

        let p_end = mgr.eval_item(
            "id1",
            t0 + std::time::Duration::from_millis(1200),
            1.0,
            96.0,
        );
        assert!(p_end.is_none());
        assert!(!mgr.is_active());
    }
}
