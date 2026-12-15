use std::f64::consts::PI;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemKind {
    App,
    Action,
    Group,
    Clock,
    Battery,
    Separator,
}

#[derive(Debug, Clone)]
pub struct LayoutItem {
    pub kind: ItemKind,
    pub aspect: f64,
}

#[derive(Debug, Clone)]
pub struct LayoutConfig {
    pub base_icon_size: f64,
    pub max_zoom: f64,
    pub wave_radius: f64,
    pub icon_spacing: f64,
    pub pad_x: f64,
    pub pad_y: f64,
    pub bg_scale: f64,
    pub bg_tilt: f64,
    pub corner_radius: f64,
    pub top_dock: bool,
}

impl Default for LayoutConfig {
    fn default() -> Self {
        Self {
            base_icon_size: 96.0,
            max_zoom: 1.85,
            wave_radius: 140.0,
            icon_spacing: 15.0,
            pad_x: 16.0,
            pad_y: 8.0,
            bg_scale: 1.0,
            bg_tilt: 0.0,
            corner_radius: 24.0,
            top_dock: false,
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct RectF {
    pub x1: f64,
    pub y1: f64,
    pub x2: f64,
    pub y2: f64,
}

impl RectF {
    pub fn width(self) -> f64 {
        (self.x2 - self.x1).max(0.0)
    }

    pub fn height(self) -> f64 {
        (self.y2 - self.y1).max(0.0)
    }

    pub fn center_x(self) -> f64 {
        0.5 * (self.x1 + self.x2)
    }
}

#[derive(Debug, Clone)]
pub struct FrameLayout {
    pub pill: RectF,
    pub item_rects: Vec<RectF>,
}

/// Equivalente a `_get_dock_clock_aspect_val` * `_get_dock_clock_scale` de `dock_window.py`.
pub fn clock_aspect(aspect_key: &str, clock_style: &str, clock_scale: f64) -> f64 {
    let resolved_key = match aspect_key.trim().to_ascii_lowercase().as_str() {
        "1_1" | "4_3" | "5_3" | "2_1" => aspect_key.trim().to_ascii_lowercase(),
        _ => match clock_style.trim().to_ascii_lowercase().as_str() {
            "wide_5_3" | "flip_wide" | "glass_split" | "cristal" | "digital" => "5_3".to_string(),
            _ => "1_1".to_string(),
        },
    };
    let aspect_val = match resolved_key.as_str() {
        "1_1" => 1.0,
        "4_3" => 4.0 / 3.0,
        "5_3" => 5.0 / 3.0,
        "2_1" => 2.0,
        _ => 5.0 / 3.0,
    };
    let scale = clock_scale.clamp(0.75, 1.35);
    aspect_val * scale
}

/// Equivalente a `_wave_item_max_zoom` de `dock_window.py`.
pub fn wave_item_max_zoom(item: &LayoutItem, max_zoom: f64) -> f64 {
    if item.kind == ItemKind::Clock {
        let aspect = item.aspect.max(1.0);
        1.0 + (max_zoom - 1.0).max(0.0) / aspect
    } else {
        max_zoom
    }
}

/// Radio efectivo armónico usado por la ola coseno en `dock_window.py`.
pub fn effective_wave_radius(cfg: &LayoutConfig) -> f64 {
    let base_size = cfg.base_icon_size;
    let spacing = cfg.icon_spacing;
    let wave_radius = cfg.wave_radius.max(24.0);
    let pitch = (base_size + spacing).max(24.0);
    let harmonic = (wave_radius / pitch).round().max(1.0);
    harmonic * pitch
}

/// Equivalente exacto a `_calculate_wave` de `dock_window.py`.
#[allow(clippy::too_many_arguments)]
pub fn calculate_wave(
    items: &[LayoutItem],
    cfg: &LayoutConfig,
    win_w: f64,
    cursor_x: Option<f64>,
    hover_blend: f64,
    mouse_inside: bool,
    prev_item_rects: &[RectF],
    target_sizes: &mut Vec<f64>,
) -> Option<usize> {
    let n = items.len();
    if n == 0 {
        target_sizes.clear();
        return None;
    }

    let base_size = cfg.base_icon_size;
    if target_sizes.len() != n {
        target_sizes.resize(n, base_size);
    }

    let blend = hover_blend.clamp(0.0, 1.0);
    let Some(cx) = cursor_x.filter(|_| blend > 0.001) else {
        target_sizes.fill(base_size);
        return None;
    };

    let spacing = cfg.icon_spacing;
    let rest_widths: Vec<f64> = items.iter().map(|it| base_size * it.aspect).collect();
    let rest_total_w: f64 =
        rest_widths.iter().sum::<f64>() + spacing * (n.saturating_sub(1) as f64);
    let mut rest_x = (win_w - rest_total_w) * 0.5;
    let eff_radius = effective_wave_radius(cfg);

    let mut closest_idx: Option<usize> = None;
    let mut min_dist = f64::INFINITY;

    for (i, item) in items.iter().enumerate() {
        let rw = rest_widths[i];
        let rest_cx = rest_x + rw * 0.5;
        rest_x += rw + spacing;

        let dist = (cx - rest_cx).abs();
        if dist < eff_radius {
            let u = dist / eff_radius;
            let factor = 0.5 * (1.0 + (PI * u).cos());
            let it_zoom = wave_item_max_zoom(item, cfg.max_zoom);
            target_sizes[i] = base_size * (1.0 + (it_zoom - 1.0) * factor * blend);
        } else {
            target_sizes[i] = base_size;
        }

        let hit_cx = prev_item_rects
            .get(i)
            .map(|r| r.center_x())
            .unwrap_or(rest_cx);
        let hit_dist = (cx - hit_cx).abs();
        if hit_dist < min_dist {
            min_dist = hit_dist;
            closest_idx = Some(i);
        }
    }

    if mouse_inside && blend > 0.05 {
        if let Some(idx) = closest_idx {
            let closest_w = rest_widths[idx];
            if min_dist < (closest_w * cfg.max_zoom * 0.65) {
                return Some(idx);
            }
        }
    }
    None
}

/// Estado de animación de la dockbar (equivalente a `_tick_animation`).
#[derive(Debug, Clone)]
pub struct WaveAnimator {
    pub current_sizes: Vec<f64>,
    pub target_sizes: Vec<f64>,
    pub wave_hover_blend: f64,
    pub pill_hover_blend: f64,
    pub wave_cursor_x: Option<f64>,
    pub hovered_index: Option<usize>,
    pub last_rects: Vec<RectF>,
}

impl WaveAnimator {
    pub fn new(item_count: usize, base_size: f64) -> Self {
        Self {
            current_sizes: vec![base_size; item_count],
            target_sizes: vec![base_size; item_count],
            wave_hover_blend: 0.0,
            pill_hover_blend: 0.0,
            wave_cursor_x: None,
            hovered_index: None,
            last_rects: Vec::new(),
        }
    }

    /// Avanza la física independiente de FPS (`dt` en segundos).
    /// Devuelve `(needs_redraw, is_animating)`.
    #[allow(clippy::too_many_arguments)]
    pub fn step(
        &mut self,
        items: &[LayoutItem],
        cfg: &LayoutConfig,
        win_w: f64,
        dt_raw: f64,
        mouse_inside: bool,
        cursor_local_x: Option<f64>,
        pill_hovered: bool,
    ) -> (bool, bool) {
        let dt = dt_raw.clamp(0.004, 0.04);
        let n = items.len();
        let base_size = cfg.base_icon_size;

        let mut needs_redraw = false;
        if self.current_sizes.len() != n {
            self.current_sizes.resize(n, base_size);
            needs_redraw = true;
        }
        if self.target_sizes.len() != n {
            self.target_sizes.resize(n, base_size);
            needs_redraw = true;
        }

        let prev_pill_blend = self.pill_hover_blend;
        let pill_target = if pill_hovered { 1.0 } else { 0.0 };
        let pill_rate = if pill_target > 0.5 { 12.5 } else { 11.0 };
        let pill_alpha = 1.0 - (-pill_rate * dt).exp();
        self.pill_hover_blend += (pill_target - self.pill_hover_blend) * pill_alpha;
        if (pill_target - self.pill_hover_blend).abs() < 0.002 {
            self.pill_hover_blend = pill_target;
        }

        let prev_blend = self.wave_hover_blend;
        if mouse_inside {
            if let Some(raw_cx) = cursor_local_x {
                match self.wave_cursor_x {
                    None => self.wave_cursor_x = Some(raw_cx),
                    Some(prev_cx) if (raw_cx - prev_cx).abs() > 0.35 => {
                        let alpha_cur = 1.0 - (-20.0 * dt).exp();
                        self.wave_cursor_x = Some(prev_cx + (raw_cx - prev_cx) * alpha_cur);
                    }
                    _ => {}
                }
            }
            let alpha_in = 1.0 - (-12.5 * dt).exp();
            self.wave_hover_blend += (1.0 - self.wave_hover_blend) * alpha_in;
            if self.wave_hover_blend > 0.998 {
                self.wave_hover_blend = 1.0;
            }
        } else {
            let alpha_out = 1.0 - (-11.0 * dt).exp();
            self.wave_hover_blend += (0.0 - self.wave_hover_blend) * alpha_out;
            if self.wave_hover_blend < 0.002 {
                self.wave_hover_blend = 0.0;
                self.wave_cursor_x = None;
            }
        }

        let prev_hovered = self.hovered_index;
        self.hovered_index = calculate_wave(
            items,
            cfg,
            win_w,
            self.wave_cursor_x,
            self.wave_hover_blend,
            mouse_inside,
            &self.last_rects,
            &mut self.target_sizes,
        );

        let alpha_ease = 1.0 - (-16.0 * dt).exp();
        if (self.wave_hover_blend - prev_blend).abs() > 0.002
            || (self.pill_hover_blend - prev_pill_blend).abs() > 1e-6
            || self.hovered_index != prev_hovered
        {
            needs_redraw = true;
        }

        let mut sizes_moving = false;
        for i in 0..n {
            let diff = self.target_sizes[i] - self.current_sizes[i];
            if diff.abs() > 0.1 {
                self.current_sizes[i] += diff * alpha_ease;
                needs_redraw = true;
                sizes_moving = true;
            } else if (self.current_sizes[i] - self.target_sizes[i]).abs() > 0.0 {
                self.current_sizes[i] = self.target_sizes[i];
                needs_redraw = true;
            }
        }

        let blends_moving = (self.wave_hover_blend > 0.0 && self.wave_hover_blend < 1.0)
            || (self.pill_hover_blend > 0.0 && self.pill_hover_blend < 1.0);
        let cursor_settling = mouse_inside
            && cursor_local_x
                .zip(self.wave_cursor_x)
                .map(|(r, c)| (r - c).abs() > 0.35)
                .unwrap_or(false);

        let is_animating = sizes_moving || blends_moving || cursor_settling;
        (needs_redraw, is_animating)
    }

    /// Calcula los rectángulos de la píldora y de cada icono para el frame actual.
    pub fn compute_frame(
        &mut self,
        items: &[LayoutItem],
        cfg: &LayoutConfig,
        win_w: f64,
        win_h: f64,
    ) -> FrameLayout {
        let n = items.len();
        if n == 0 {
            return FrameLayout {
                pill: RectF::default(),
                item_rects: Vec::new(),
            };
        }

        let base_size = cfg.base_icon_size;
        let spacing = cfg.icon_spacing;
        let bg_scale = cfg.bg_scale.clamp(0.4, 1.5);
        let bg_tilt = cfg.bg_tilt.clamp(0.0, 40.0);
        let eff_pad_x = (cfg.pad_x * (0.75 + 0.25 * bg_scale)).floor().max(8.0);

        let f_widths: Vec<f64> = (0..n)
            .map(|i| {
                let sz = self.current_sizes.get(i).copied().unwrap_or(base_size);
                sz * items[i].aspect
            })
            .collect();
        let total_content_w: f64 =
            f_widths.iter().sum::<f64>() + spacing * (n.saturating_sub(1) as f64);

        let rest_widths: Vec<f64> = items.iter().map(|it| base_size * it.aspect).collect();
        let rest_content_w: f64 =
            rest_widths.iter().sum::<f64>() + spacing * (n.saturating_sub(1) as f64);

        let mut rest_centers = Vec::with_capacity(n);
        let mut rx = 0.0;
        for &w in &rest_widths {
            rest_centers.push(rx + w * 0.5);
            rx += w + spacing;
        }

        let eff_radius = effective_wave_radius(cfg);
        let mut sample_pts = rest_centers.clone();
        for k in 0..rest_centers.len().saturating_sub(1) {
            sample_pts.push(0.5 * (rest_centers[k] + rest_centers[k + 1]));
        }

        let mut wave_extra = 0.0_f64;
        for &center in &sample_pts {
            let mut extra = 0.0;
            for (i, &item_center) in rest_centers.iter().enumerate() {
                let dist = (center - item_center).abs();
                if dist < eff_radius {
                    let factor = 0.5 * (1.0 + (PI * (dist / eff_radius)).cos());
                    let it_zoom = wave_item_max_zoom(&items[i], cfg.max_zoom);
                    extra += rest_widths[i] * (it_zoom - 1.0) * factor;
                }
            }
            if extra > wave_extra {
                wave_extra = extra;
            }
        }

        let pill_content_w = rest_content_w + wave_extra * self.pill_hover_blend;
        let dock_pill_h = ((base_size + cfg.pad_y * 2.0) * bg_scale).round().max(18.0);
        let tilt_inset = if bg_tilt > 0.0 {
            ((dock_pill_h * 0.72).min(pill_content_w * 0.16) * (bg_tilt / 40.0)).round()
        } else {
            0.0
        };
        let dock_pill_w = (pill_content_w + eff_pad_x * 2.0 + tilt_inset * 2.0).round();

        let pill_x1 = ((win_w - dock_pill_w) * 0.5).round();
        let pill_x2 = pill_x1 + dock_pill_w;
        let (pill_y1, pill_y2) = if cfg.top_dock {
            (0.0, dock_pill_h)
        } else {
            (win_h - dock_pill_h, win_h)
        };

        let pill_left_x = (win_w - pill_content_w) * 0.5;
        let slack = pill_content_w - total_content_w;
        let mut f_cur_x = if let Some(wave_cx) = self
            .wave_cursor_x
            .filter(|_| self.wave_hover_blend > 0.001 && slack > 0.0)
        {
            let rest_start = (win_w - rest_content_w) * 0.5;
            let rest_end = rest_start + rest_content_w;
            let left_missing = ((rest_start + eff_radius) - wave_cx).max(0.0);
            let right_missing = (wave_cx - (rest_end - eff_radius)).max(0.0);
            let tot_missing = left_missing + right_missing;
            let left_frac = if tot_missing > 1e-3 {
                left_missing / tot_missing
            } else {
                0.5
            };
            pill_left_x + slack * left_frac
        } else {
            (win_w - total_content_w) * 0.5
        };

        let rest_pad_v = ((dock_pill_h - base_size) * 0.5).floor().max(4.0);
        let baseline_bottom = pill_y2 - rest_pad_v;
        let baseline_top = pill_y1 + rest_pad_v;

        let mut item_rects = Vec::with_capacity(n);

        for (i, item) in items.iter().enumerate() {
            let mut f_size = self.current_sizes.get(i).copied().unwrap_or(base_size);
            if (f_size - base_size).abs() < 0.25 {
                f_size = base_size;
            }
            let f_item_w = f_widths[i];
            if item.kind == ItemKind::Separator {
                item_rects.push(RectF {
                    x1: f_cur_x,
                    y1: pill_y1,
                    x2: f_cur_x + f_item_w,
                    y2: pill_y2,
                });
            } else {
                let item_y = if cfg.top_dock {
                    baseline_top.min((win_h - f_size - 2.0).max(0.0))
                } else {
                    (baseline_bottom - f_size).max(2.0)
                };
                item_rects.push(RectF {
                    x1: f_cur_x,
                    y1: item_y,
                    x2: f_cur_x + f_item_w,
                    y2: item_y + f_size,
                });
            }
            f_cur_x += f_item_w + spacing;
        }

        self.last_rects = item_rects.clone();
        FrameLayout {
            pill: RectF {
                x1: pill_x1,
                y1: pill_y1,
                x2: pill_x2,
                y2: pill_y2,
            },
            item_rects,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_items() -> Vec<LayoutItem> {
        vec![
            LayoutItem {
                kind: ItemKind::App,
                aspect: 1.0,
            };
            5
        ]
    }

    #[test]
    fn cursor_at_center_reaches_max_zoom() {
        let items = sample_items();
        let cfg = LayoutConfig::default();
        let win_w = 1600.0;
        let center_x = win_w * 0.5; // centro del ítem 2 (índice medio de 5 ítems simétricos)
        let mut targets = Vec::new();
        let hovered = calculate_wave(
            &items,
            &cfg,
            win_w,
            Some(center_x),
            1.0,
            true,
            &[],
            &mut targets,
        );
        assert_eq!(hovered, Some(2));
        let expected = cfg.base_icon_size * cfg.max_zoom;
        assert!((targets[2] - expected).abs() < 1e-6);
    }

    #[test]
    fn cursor_far_away_stays_at_base_size() {
        let items = sample_items();
        let cfg = LayoutConfig::default();
        let win_w = 1600.0;
        let mut targets = Vec::new();
        let hovered = calculate_wave(
            &items,
            &cfg,
            win_w,
            Some(10.0),
            1.0,
            true,
            &[],
            &mut targets,
        );
        assert_eq!(hovered, None);
        for sz in targets {
            assert!((sz - cfg.base_icon_size).abs() < 1e-6);
        }
    }

    #[test]
    fn wave_is_symmetric_for_uniform_items() {
        let items = sample_items();
        let cfg = LayoutConfig::default();
        let win_w = 1600.0;
        let mut targets = Vec::new();
        calculate_wave(
            &items,
            &cfg,
            win_w,
            Some(win_w * 0.5),
            1.0,
            true,
            &[],
            &mut targets,
        );
        assert!((targets[0] - targets[4]).abs() < 1e-6);
        assert!((targets[1] - targets[3]).abs() < 1e-6);
        assert!(targets[2] > targets[1]);
        assert!(targets[1] >= targets[0]);
    }

    #[test]
    fn clock_zoom_scales_with_aspect() {
        let aspect = clock_aspect("5_3", "cristal", 1.15);
        let clock = LayoutItem {
            kind: ItemKind::Clock,
            aspect,
        };
        let z = wave_item_max_zoom(&clock, 1.85);
        let expected = 1.0 + (1.85 - 1.0) / aspect;
        assert!((z - expected).abs() < 1e-6);
        assert!(z < 1.85);
    }

    #[test]
    fn pill_expands_when_hover_blend_increases() {
        let items = sample_items();
        let cfg = LayoutConfig::default();
        let mut anim = WaveAnimator::new(items.len(), cfg.base_icon_size);
        let f_rest = anim.compute_frame(&items, &cfg, 1600.0, 260.0);
        anim.pill_hover_blend = 1.0;
        let f_hover = anim.compute_frame(&items, &cfg, 1600.0, 260.0);
        assert!(f_hover.pill.width() > f_rest.pill.width());
    }
}
